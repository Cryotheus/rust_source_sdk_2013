#[cfg(test)]
#[path = "../tests/util/linux.rs"]
mod tests;

use super::{Error, Image, MAX_IMAGE_BYTES, PinnedModule, Section, u16_at, u32_at, word_at};
use std::ffi::{CStr, CString, OsStr, c_char, c_int, c_void};
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

/// The highest address of user space on x86-64 with 4-level paging.
const HIGHEST_MAPPING: usize = 0x7fff_ffff_f000;

/// The lowest address new pages are placed at, Linux's default
/// `vm.mmap_min_addr`.
const LOWEST_MAPPING: usize = 0x10000;

/// `mmap`'s flag for memory backed by no file.
const MAP_ANONYMOUS: c_int = 0x20;

/// `mmap`'s flag to map exactly at the address given, failing if anything is
/// mapped there (Linux 4.17 and later; earlier kernels take it as a hint).
const MAP_FIXED_NOREPLACE: c_int = 0x100000;

/// `mmap`'s flag for memory no other process shares.
const MAP_PRIVATE: c_int = 2;

/// The size of a page.
const PAGE: usize = 4096;

/// `PROT_EXEC`: pages that may be executed.
const PROT_EXEC: c_int = 4;

/// `PROT_READ`: pages that may be read.
const PROT_READ: c_int = 1;

/// `PROT_WRITE`: pages that may be written.
const PROT_WRITE: c_int = 2;

/// `dlopen`'s flag to resolve symbols as they are first used, which leaves
/// an already loaded library as it was loaded.
const RTLD_LAZY: c_int = 1;

/// `dlopen`'s flag to never unload the library, even once every reference
/// to it is closed.
const RTLD_NODELETE: c_int = 0x1000;

/// `dlopen`'s flag to only find a library that is already loaded.
const RTLD_NOLOAD: c_int = 4;

/// `dlopen`'s flag to resolve every symbol before returning.
const RTLD_NOW: c_int = 2;

#[repr(C)]
struct DlInfo {
	name: *const c_char,
	base: *mut c_void,
	symbol: *const c_char,
	address: *mut c_void,
}

pub(super) struct LoadSegment {
	pub address: usize,
	pub len: usize,
	pub executable: bool,
	pub writable: bool,
}

impl LoadSegment {
	pub fn contains(&self, address: usize, len: usize, executable: bool, writable: bool) -> bool {
		(!executable || self.executable)
			&& (!writable || self.writable)
			&& address >= self.address
			&& address
				.checked_add(len)
				.is_some_and(|end| end <= self.address + self.len)
	}
}

/// Copies process memory through the kernel without creating Rust references
/// to objects owned or mutated by native code.
pub struct MemoryReader {
	memory: File,
}

impl MemoryReader {
	/// A reader of this process's memory, through `/proc/self/mem`.
	pub fn open() -> Result<Self, Error> {
		Ok(Self {
			memory: File::open("/proc/self/mem")?,
		})
	}

	/// Returns an owned, bounded copy. Unmapped addresses produce an I/O error.
	pub fn copy(&self, address: usize, len: usize) -> Result<Vec<u8>, Error> {
		if len > MAX_IMAGE_BYTES || address.checked_add(len).is_none() {
			return Err(Error::InvalidImage);
		}
		let mut bytes = vec![0; len];
		self.memory.read_exact_at(&mut bytes, address as u64)?;
		Ok(bytes)
	}
}

/// Owned identity of a loaded module. This does not pin the module in memory.
pub struct Module {
	base: usize,
	path: PathBuf,
}

impl Module {
	/// Finds the module containing `address` and copies its loader filename.
	///
	/// # Safety
	/// The caller must prevent this module from unloading during this call,
	/// including while the loader-owned filename is copied.
	pub unsafe fn at(address: usize) -> Result<Self, Error> {
		let mut info = std::mem::MaybeUninit::<DlInfo>::uninit();
		// SAFETY: dladdr accepts an arbitrary address and initializes info on
		// success. The caller keeps the module and loader filename alive.
		if unsafe { dladdr(address as *const c_void, info.as_mut_ptr()) } == 0 {
			return Err(Error::InvalidImage);
		}
		// SAFETY: A successful dladdr initialized every field.
		let info = unsafe { info.assume_init() };
		if info.name.is_null() || info.base.is_null() {
			return Err(Error::InvalidImage);
		}
		// SAFETY: dladdr returned a terminated filename which stays live for
		// this copy under the caller's module-lifetime guarantee.
		let name = unsafe { CStr::from_ptr(info.name) };
		Ok(Self {
			base: info.base as usize,
			path: PathBuf::from(OsStr::from_bytes(name.to_bytes())),
		})
	}

	/// The module's load address.
	pub fn base(&self) -> usize {
		self.base
	}

	/// The file the loader mapped the module from.
	pub fn path(&self) -> &Path {
		&self.path
	}
}

unsafe extern "C" {
	fn mmap(
		address: *mut c_void,
		len: usize,
		protection: c_int,
		flags: c_int,
		file: c_int,
		offset: i64,
	) -> *mut c_void;

	fn mprotect(address: *mut c_void, len: usize, protection: c_int) -> c_int;
	fn munmap(address: *mut c_void, len: usize) -> c_int;
}

#[link(name = "dl")]
unsafe extern "C" {
	fn dladdr(address: *const c_void, info: *mut DlInfo) -> c_int;
	fn dlclose(handle: *mut c_void) -> c_int;
	fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
	fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Allocates `len` bytes of fresh pages, readable and writable, which are
/// never freed.
pub(super) fn allocate_pages(len: usize) -> io::Result<NonNull<u8>> {
	// SAFETY: This maps new anonymous pages wherever the system chooses,
	// touching no existing memory.
	let pages = unsafe {
		mmap(
			std::ptr::null_mut(),
			len,
			PROT_READ | PROT_WRITE,
			MAP_PRIVATE | MAP_ANONYMOUS,
			-1,
			0,
		)
	};

	// `MAP_FAILED` is the address -1.
	if pages.addr() == usize::MAX {
		return Err(io::Error::last_os_error());
	}

	NonNull::new(pages.cast()).ok_or_else(io::Error::last_os_error)
}

/// Allocates `len` bytes of fresh pages, readable and writable, which are
/// never freed, whose every byte lies within `reach` bytes of `near`: as close
/// to `near` as a gap between the process's mappings allows.
///
/// Fails with [`io::ErrorKind::OutOfMemory`] if no gap in reach has room, or
/// with the OS's error if the mapping fails.
pub(super) fn allocate_pages_near(
	near: usize,
	len: usize,
	reach: usize,
) -> io::Result<NonNull<u8>> {
	let mut mappings = mappings()?;
	mappings.sort_unstable_by_key(|mapping| mapping.0);

	let low = near.saturating_sub(reach).max(LOWEST_MAPPING);
	let high = near.saturating_add(reach).min(HIGHEST_MAPPING);
	let mut best: Option<usize> = None;
	let mut gap_start = LOWEST_MAPPING;

	let gaps = mappings
		.iter()
		.map(|&(start, end, _)| {
			let gap = (gap_start, start);
			gap_start = gap_start.max(end);
			gap
		})
		.collect::<Vec<_>>();

	for (start, end) in gaps.into_iter().chain([(gap_start, HIGHEST_MAPPING)]) {
		let first = start.max(low).next_multiple_of(PAGE);
		let last = end
			.min(high)
			.checked_sub(len)
			.map(|last| last - last % PAGE);

		if let Some(last) = last.filter(|&last| last >= first) {
			let candidate = near.clamp(first, last);
			let candidate = candidate - candidate % PAGE;

			if best.is_none_or(|best| candidate.abs_diff(near) < best.abs_diff(near)) {
				best = Some(candidate);
			}
		}
	}

	let candidate = best.ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))?;

	// SAFETY: This maps new anonymous pages in a gap, and `MAP_FIXED_NOREPLACE`
	// refuses to replace anything mapped there since.
	let pages = unsafe {
		mmap(
			ptr::with_exposed_provenance_mut(candidate),
			len,
			PROT_READ | PROT_WRITE,
			MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE,
			-1,
			0,
		)
	};

	// `MAP_FAILED` is the address -1.
	if pages.addr() == usize::MAX {
		return Err(io::Error::last_os_error());
	}

	// A kernel older than `MAP_FIXED_NOREPLACE` takes the address as a hint,
	// and may map elsewhere.
	if pages.addr() != candidate {
		// SAFETY: These are the pages just mapped, which nothing uses.
		unsafe { munmap(pages, len) };
		return Err(io::ErrorKind::OutOfMemory.into());
	}

	NonNull::new(pages.cast()).ok_or_else(io::Error::last_os_error)
}

/// Checks current process mapping permissions. The result is a snapshot;
/// callers must separately ensure the address remains live before calling it.
pub fn is_executable(address: usize) -> bool {
	let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
		return false;
	};
	maps.lines().any(|line| {
		let mut fields = line.split_whitespace();
		let (Some(range), Some(permissions)) = (fields.next(), fields.next()) else {
			return false;
		};
		if permissions.as_bytes().get(2) != Some(&b'x') {
			return false;
		}
		let Some((start, end)) = range.split_once('-') else {
			return false;
		};
		let (Ok(start), Ok(end)) = (
			usize::from_str_radix(start, 16),
			usize::from_str_radix(end, 16),
		) else {
			return false;
		};
		(start..end).contains(&address)
	})
}

/// Snapshots all readable PT_LOAD segments of a little-endian x86-64 ET_DYN
/// module, including its executable code. `address` must lie in readable code.
///
/// # Safety
/// The caller must keep the module containing `address` loaded and its image
/// mappings unchanged throughout this call. The returned bytes are owned.
pub unsafe fn load(address: usize) -> Result<Image, Error> {
	// SAFETY: The caller keeps the module and loader filename alive.
	let module = unsafe { Module::at(address) }?;
	let memory = MemoryReader::open()?;
	let header = memory.copy(module.base(), 64)?;
	let programs = program_headers(&memory, module.base(), &header)?;
	let segments = load_segments(module.base(), &programs)?;
	if !segments
		.iter()
		.any(|segment| segment.contains(address, 1, true, false))
	{
		return Err(Error::InvalidImage);
	}
	let sections = segments
		.into_iter()
		.map(|segment| {
			Ok(Section {
				address: segment.address,
				bytes: memory.copy(segment.address, segment.len)?,
				executable: segment.executable,
				writable: segment.writable,
			})
		})
		.collect::<Result<Vec<_>, Error>>()?;
	Ok(Image {
		base: module.base(),
		sections,
	})
}

pub(super) fn load_segments(base: usize, programs: &[u8]) -> Result<Vec<LoadSegment>, Error> {
	if !programs.len().is_multiple_of(56) {
		return Err(Error::InvalidImage);
	}
	let mut segments = Vec::new();
	let mut total = 0_usize;
	for program in programs.as_chunks::<56>().0 {
		let flags = u32_at(program, 4).ok_or(Error::InvalidImage)?;
		if u32_at(program, 0) != Some(1) || flags & 4 == 0 {
			continue;
		}
		let address = base
			.checked_add(word_at(program, 16).ok_or(Error::InvalidImage)?)
			.ok_or(Error::InvalidImage)?;
		let len = word_at(program, 40).ok_or(Error::InvalidImage)?;
		address.checked_add(len).ok_or(Error::InvalidImage)?;
		total = total
			.checked_add(len)
			.filter(|total| *total <= MAX_IMAGE_BYTES)
			.ok_or(Error::InvalidImage)?;
		if len != 0 {
			segments.push(LoadSegment {
				address,
				len,
				executable: flags & 1 != 0,
				writable: flags & 2 != 0,
			});
		}
	}
	Ok(segments)
}

/// The address of the export `name` of the already loaded library `library`,
/// such as `libtier0.so`, or `None` if no library of that name is loaded or
/// it does not export `name`. This never loads a library.
///
/// The library is kept loaded during the lookup only. The address is usable
/// as a native pointer only while the library stays loaded, and only with the
/// type the library exports it with.
pub fn loaded_symbol(library: &CStr, name: &CStr) -> Option<NonNull<c_void>> {
	// SAFETY: `RTLD_NOLOAD` only finds a library that is already loaded, and
	// adds a reference to it that keeps it loaded until it is closed below.
	let handle = NonNull::new(unsafe { dlopen(library.as_ptr(), RTLD_NOW | RTLD_NOLOAD) })?;

	// SAFETY: The handle is live until closed.
	let symbol = unsafe { dlsym(handle.as_ptr(), name.as_ptr()) };

	// SAFETY: This releases only the reference `dlopen` added.
	unsafe { dlclose(handle.as_ptr()) };

	NonNull::new(symbol)
}

/// Makes the `len` bytes of pages at `address` executable and read-only.
/// x86-64 keeps instruction fetches coherent with writes, so nothing needs
/// flushing.
///
/// # Safety
///
/// The pages must be an allocation of [`allocate_pages`], and no code may run
/// from them or write to them during the call.
pub(super) unsafe fn make_executable(address: NonNull<c_void>, len: usize) -> io::Result<()> {
	// SAFETY: As the caller promises.
	if unsafe { mprotect(address.as_ptr(), len, PROT_READ | PROT_EXEC) } != 0 {
		return Err(io::Error::last_os_error());
	}

	Ok(())
}

/// Each mapping of the process, from `/proc/self/maps`: its start, its end,
/// and its protection as `PROT_*` flags.
fn mappings() -> io::Result<Vec<(usize, usize, c_int)>> {
	let maps = std::fs::read_to_string("/proc/self/maps")?;

	Ok(maps
		.lines()
		.filter_map(|line| {
			let mut fields = line.split_whitespace();
			let (start, end) = fields.next()?.split_once('-')?;
			let permissions = fields.next()?.as_bytes();

			let protection = [(b'r', PROT_READ), (b'w', PROT_WRITE), (b'x', PROT_EXEC)]
				.iter()
				.enumerate()
				.filter(|&(index, &(flag, _))| permissions.get(index) == Some(&flag))
				.fold(0, |protection, (_, &(_, bit))| protection | bit);

			Some((
				usize::from_str_radix(start, 16).ok()?,
				usize::from_str_radix(end, 16).ok()?,
				protection,
			))
		})
		.collect())
}

/// The address of the export `name` of the loaded module containing
/// `address`, or `None` if no module contains it or the module does not
/// export `name` itself. This never loads a library.
///
/// The module is found again by the name the loader gave it, and kept loaded
/// during the lookup only. The symbols of its dependencies, which `dlsym`
/// searches too, are not its own. The address is usable as a native pointer
/// only while the module stays loaded, and only with the type the module
/// exports it with.
///
/// # Safety
///
/// The module containing `address` must not unload during the call.
pub unsafe fn module_symbol(address: usize, name: &CStr) -> Option<NonNull<c_void>> {
	// SAFETY: The caller keeps the module loaded during the lookup.
	let module = unsafe { Module::at(address) }.ok()?;
	let path = CString::new(module.path().as_os_str().as_bytes()).ok()?;

	// SAFETY: `RTLD_NOLOAD` only finds the library, which the caller keeps
	// loaded, by the name the loader gave it, and adds a reference to it,
	// closed below.
	let handle = NonNull::new(unsafe { dlopen(path.as_ptr(), RTLD_LAZY | RTLD_NOLOAD) })?;

	// SAFETY: The handle is live until closed.
	let symbol = NonNull::new(unsafe { dlsym(handle.as_ptr(), name.as_ptr()) }).filter(|symbol| {
		// SAFETY: The symbol lies in a library the handle, or the library's own
		// references to its dependencies, keep loaded.
		unsafe { Module::at(symbol.as_ptr() as usize) }
			.is_ok_and(|owner| owner.base() == module.base())
	});

	// SAFETY: This releases only the reference `dlopen` added.
	unsafe { dlclose(handle.as_ptr()) };

	symbol
}

/// Keeps the module containing `address` loaded until the process exits, and
/// returns where it is loaded and the file it was mapped from.
///
/// The module is reopened with `RTLD_NODELETE`, which the loader never
/// unloads, and the reference that adds is never closed, so code and data in
/// it, such as a vtable another library patches, stay mapped for the rest of
/// the process. Pinning is permanent and cannot be undone.
///
/// # Safety
///
/// The module must stay loaded until it is pinned.
pub unsafe fn pin_module(address: usize) -> Result<PinnedModule, Error> {
	// SAFETY: The caller keeps the module loaded during the lookup.
	let module = unsafe { Module::at(address) }?;
	let path =
		CString::new(module.path().as_os_str().as_bytes()).map_err(|_| Error::InvalidImage)?;

	// SAFETY: `RTLD_NOLOAD` only finds the library, which the caller keeps
	// loaded, by the name the loader gave it, and adds a reference to it;
	// `RTLD_NODELETE` marks it never to be unloaded.
	let handle = unsafe { dlopen(path.as_ptr(), RTLD_NOW | RTLD_NOLOAD | RTLD_NODELETE) };

	if handle.is_null() {
		return Err(Error::InvalidImage);
	}

	Ok(PinnedModule {
		base: module.base(),
		path: module.path,
	})
}

pub(super) fn program_headers(
	memory: &MemoryReader,
	base: usize,
	header: &[u8],
) -> Result<Vec<u8>, Error> {
	if header.get(..7) != Some(b"\x7fELF\x02\x01\x01")
		|| u16_at(header, 16) != Some(3)
		|| u16_at(header, 18) != Some(62)
	{
		return Err(Error::InvalidImage);
	}
	let offset = word_at(header, 32).ok_or(Error::InvalidImage)?;
	let entry_size = u16_at(header, 54).ok_or(Error::InvalidImage)? as usize;
	let count = u16_at(header, 56).ok_or(Error::InvalidImage)? as usize;
	if entry_size != 56 || !(1..=128).contains(&count) || offset > 0x100000 {
		return Err(Error::InvalidImage);
	}
	memory.copy(
		base.checked_add(offset).ok_or(Error::InvalidImage)?,
		entry_size * count,
	)
}

/// Writes `bytes` over memory of a loaded module that its protection may
/// forbid writing, such as code or a vtable: makes the pages writable, writes,
/// and puts their protection back. x86-64 keeps instruction fetches coherent
/// with writes, so nothing needs flushing.
///
/// Fails with [`io::ErrorKind::InvalidInput`] unless one mapping holds all the
/// bytes.
///
/// # Safety
///
/// The `bytes.len()` bytes at `address` must belong to a module that stays
/// loaded for the call, and no thread may execute, read or write them during
/// the call, nor anything else on their pages that the change of protection
/// could disturb.
pub(super) unsafe fn write_protected(address: *mut u8, bytes: &[u8]) -> io::Result<()> {
	let start = address.addr();
	let end = start
		.checked_add(bytes.len())
		.ok_or(io::ErrorKind::InvalidInput)?;

	let protection = mappings()?
		.into_iter()
		.find(|&(first, last, _)| first <= start && end <= last)
		.map(|(_, _, protection)| protection)
		.ok_or(io::ErrorKind::InvalidInput)?;

	let pages = start - start % PAGE;
	let pages_len = end.next_multiple_of(PAGE) - pages;
	let pages = address.with_addr(pages).cast::<c_void>();

	// SAFETY: As the caller promises, nothing on the pages runs or is accessed
	// meanwhile.
	if unsafe { mprotect(pages, pages_len, protection | PROT_WRITE) } != 0 {
		return Err(io::Error::last_os_error());
	}

	for (offset, byte) in bytes.iter().enumerate() {
		// SAFETY: The bytes are writable now, and nothing else accesses them.
		unsafe { address.add(offset).write_volatile(*byte) };
	}

	// SAFETY: This puts back the protection the mapping had.
	if unsafe { mprotect(pages, pages_len, protection) } != 0 {
		return Err(io::Error::last_os_error());
	}

	Ok(())
}
