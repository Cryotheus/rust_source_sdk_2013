//! Checked patching of code in loaded modules.
//!
//! On Windows, a `BytePatch` replaces one byte of code in place, such as a
//! conditional branch's opcode, only while the code around it still holds the
//! bytes it was verified with, and puts the original back when restored or
//! dropped.
//!
//! On both supported systems, a [`BytesPatch`] replaces a few bytes of a
//! loaded module, such as the displacement of a call or an entry of a vtable,
//! only while they hold what they were verified with, and puts them back when
//! restored or dropped.

use super::platform::write_protected;

#[cfg(target_os = "windows")]
use super::platform::{PAGE_EXECUTE_READWRITE, flush_instruction_cache, protect};

use std::fmt::{self, Display, Formatter};
use std::io;
use std::ptr::NonNull;

/// One byte of code, replaced in place, with the block of code around it
/// that must keep the bytes it was verified with.
///
/// The patch writes nothing until [enabled](Self::enable). Dropping it
/// attempts [`Self::restore`], ignoring failures; call that first to observe
/// and handle them.
///
/// If a Windows call fails after the byte was written, the patch still owns
/// the write and any pending page-protection restore or instruction cache
/// flush, which the next [`Self::enable`] or [`Self::restore`] retries.
#[cfg(target_os = "windows")]
#[cfg_attr(docsrs, doc(cfg(target_os = "windows")))]
#[derive(Debug)]
pub struct BytePatch {
	/// The first byte of the verified block.
	block: NonNull<u8>,

	/// The block as verified, holding the original byte at `offset`.
	verified: Box<[u8]>,

	/// The patched byte's offset in the block.
	offset: usize,

	/// The byte that replaces the original.
	replacement: u8,

	/// Whether `replacement` was written and not yet restored.
	active: bool,

	/// Whether the last write still needs an instruction cache flush.
	cache_dirty: bool,

	/// The page protection to put back after a write, while that is pending.
	protection: Option<u32>,
}

#[cfg(target_os = "windows")]
impl BytePatch {
	/// Prepares to replace the byte at `offset` in the code at `block`, which
	/// held `verified` when it was checked, with `replacement`. Nothing is
	/// written until [`Self::enable`].
	///
	/// Returns `None` if `offset` lies outside `verified`, or the byte there
	/// already is `replacement`.
	///
	/// # Safety
	///
	/// - `block` points to `verified.len()` bytes of code in a module that
	///   stays loaded for as long as the patch exists.
	/// - The patch is dropped, which may restore the original byte, only
	///   while no thread executes or modifies the block.
	pub unsafe fn new(
		block: NonNull<u8>,
		verified: Box<[u8]>,
		offset: usize,
		replacement: u8,
	) -> Option<Self> {
		(*verified.get(offset)? != replacement).then_some(Self {
			block,
			verified,
			offset,
			replacement,
			active: false,
			cache_dirty: false,
			protection: None,
		})
	}

	/// Writes the replacement byte, once the whole block still holds the
	/// verified bytes.
	///
	/// This is idempotent after successful enabling, while the replacement
	/// stays in place, retrying only pending cleanup. If the block changed,
	/// nothing is written and [`PatchError::InstructionChanged`] is returned.
	///
	/// # Safety
	///
	/// No thread may execute or modify the block during the call.
	pub unsafe fn enable(&mut self) -> Result<(), PatchError> {
		let expected = if self.active {
			self.replacement
		} else {
			self.original()
		};

		// SAFETY: The block stays loaded and the caller excludes concurrent
		// execution and modification of it.
		if !unsafe { self.matches_block(expected) } {
			return Err(PatchError::InstructionChanged);
		}

		if self.active {
			self.finish_write()
		} else {
			// SAFETY: As above.
			unsafe { self.replace(self.original(), self.replacement, true) }
		}
	}

	/// Attempts the pending instruction cache flush and protection restore.
	///
	/// A step that fails stays pending for the next call. The flush's error
	/// takes precedence when both fail.
	fn finish_write(&mut self) -> Result<(), PatchError> {
		let location = self.location().cast_const().cast();

		let cache_error = if self.cache_dirty {
			match flush_instruction_cache(location, 1) {
				Ok(()) => {
					self.cache_dirty = false;
					None
				}

				Err(source) => Some(PatchError::Os {
					operation: PatchOperation::FlushInstructionCache,
					source,
				}),
			}
		} else {
			None
		};

		let protection_error = if let Some(protection) = self.protection {
			// SAFETY: This restores the protection Windows reported for the
			// byte's page, in the module that stays loaded, which nothing
			// executes from while the patch is changed.
			match unsafe { protect(location, 1, protection) } {
				Ok(_) => {
					self.protection = None;
					None
				}

				Err(source) => Some(PatchError::Os {
					operation: PatchOperation::Reprotect,
					source,
				}),
			}
		} else {
			None
		};

		match cache_error.or(protection_error) {
			Some(error) => Err(error),
			None => Ok(()),
		}
	}

	/// Whether the replacement was written and not yet restored.
	pub fn is_active(&self) -> bool {
		self.active
	}

	/// The patched byte.
	fn location(&self) -> *mut u8 {
		self.block.as_ptr().wrapping_add(self.offset)
	}

	/// Whether the live block equals the verified one with `byte` at the
	/// patched offset.
	///
	/// # Safety
	///
	/// The block must stay loaded, and nothing may modify it during the call.
	unsafe fn matches_block(&self, byte: u8) -> bool {
		self.verified.iter().enumerate().all(|(index, verified)| {
			let expected = if index == self.offset {
				byte
			} else {
				*verified
			};

			// SAFETY: The block of `verified.len()` bytes is live, as the
			// caller promises, and nothing modifies it.
			(unsafe { self.block.as_ptr().add(index).read_volatile() }) == expected
		})
	}

	/// The byte the block held at the patched offset when it was verified.
	fn original(&self) -> u8 {
		self.verified[self.offset]
	}

	/// Writes `value` over the patched byte, records `active`, and finishes
	/// the write.
	///
	/// Writes nothing and returns [`PatchError::InstructionChanged`] unless
	/// the byte is `expected`.
	///
	/// # Safety
	///
	/// The block must stay loaded, and no thread may execute or modify it
	/// during the call.
	unsafe fn replace(&mut self, expected: u8, value: u8, active: bool) -> Result<(), PatchError> {
		let location = self.location();

		// SAFETY: The byte is live, and nothing else modifies it.
		if unsafe { location.read_volatile() } != expected {
			return Err(PatchError::InstructionChanged);
		}

		// SAFETY: The byte's page belongs to the loaded module, and nothing
		// executes from it while its protection changes.
		let old = unsafe { protect(location.cast_const().cast(), 1, PAGE_EXECUTE_READWRITE) }
			.map_err(|source| PatchError::Os {
				operation: PatchOperation::Unprotect,
				source,
			})?;

		self.protection.get_or_insert(old);

		// SAFETY: The byte is writable, and nothing executes or modifies it.
		unsafe { location.write_volatile(value) };

		self.active = active;
		self.cache_dirty = true;
		self.finish_write()
	}

	/// Restores the original byte if [`Self::enable`] wrote it, with any
	/// pending page-protection restore and instruction cache flush.
	///
	/// This is idempotent after successful restoration. If another component
	/// already put the original byte back, only the pending cleanup runs. If
	/// it changed the block otherwise, the block is left alone and
	/// [`PatchError::InstructionChanged`] is returned. A failed Windows call
	/// can be retried.
	///
	/// # Safety
	///
	/// As for [`Self::enable`].
	pub unsafe fn restore(&mut self) -> Result<(), PatchError> {
		if !self.active {
			return self.finish_write();
		}

		// SAFETY: The block stays loaded and the caller excludes concurrent
		// execution and modification of it.
		if unsafe { self.location().read_volatile() } == self.original() {
			self.active = false;
			return self.finish_write();
		}

		// SAFETY: As above; refuse to change the byte if another component
		// modified the surrounding block.
		if !unsafe { self.matches_block(self.replacement) } {
			return Err(PatchError::InstructionChanged);
		}

		// SAFETY: As above.
		unsafe { self.replace(self.replacement, self.original(), false) }
	}
}

#[cfg(target_os = "windows")]
impl Drop for BytePatch {
	fn drop(&mut self) {
		// SAFETY: The constructor's caller promised that dropping happens
		// while nothing executes or modifies the block, which stays loaded.
		let _ = unsafe { self.restore() };
	}
}

/// Bytes of a loaded module, such as a call's displacement or a vtable entry,
/// replaced in place while they still hold the bytes they were verified with.
///
/// The patch writes nothing until [enabled](Self::enable). Dropping it
/// attempts [`Self::restore`], ignoring failures; call that first to observe
/// and handle them.
#[derive(Debug)]
pub struct BytesPatch {
	/// The first replaced byte.
	address: NonNull<u8>,

	/// The bytes as verified.
	original: Box<[u8]>,

	/// The bytes that replace them, as many.
	replacement: Box<[u8]>,

	/// Whether `replacement` was written and not yet restored.
	active: bool,
}

impl BytesPatch {
	/// Prepares to replace the bytes at `address`, which held `original` when
	/// they were checked, with `replacement`. Nothing is written until
	/// [`Self::enable`].
	///
	/// Returns `None` unless `replacement` is as long as `original`, and
	/// differs from it.
	///
	/// # Safety
	///
	/// - `address` points to `original.len()` bytes of a module that stays
	///   loaded for as long as the patch exists.
	/// - The patch is dropped, which may restore the original bytes, only
	///   while no thread executes, reads or modifies them.
	pub unsafe fn new(
		address: NonNull<u8>,
		original: Box<[u8]>,
		replacement: Box<[u8]>,
	) -> Option<Self> {
		(original.len() == replacement.len() && original != replacement).then_some(Self {
			address,
			original,
			replacement,
			active: false,
		})
	}

	/// The first replaced byte.
	pub fn address(&self) -> NonNull<u8> {
		self.address
	}

	/// Writes the replacement, once the bytes still hold the verified ones.
	///
	/// This is idempotent while the replacement stays in place. If the bytes
	/// changed, nothing is written and [`BytesPatchError::Changed`] is
	/// returned.
	///
	/// # Safety
	///
	/// No thread may execute, read or modify the bytes during the call.
	pub unsafe fn enable(&mut self) -> Result<(), BytesPatchError> {
		// SAFETY: As the caller promises.
		if self.active && unsafe { self.holds(&self.replacement) } {
			return Ok(());
		}

		// SAFETY: As the caller promises.
		if !unsafe { self.holds(&self.original) } {
			return Err(BytesPatchError::Changed);
		}

		// SAFETY: As the caller promises; the bytes belong to the loaded module.
		unsafe { write_protected(self.address.as_ptr(), &self.replacement) }
			.map_err(BytesPatchError::Write)?;

		self.active = true;
		Ok(())
	}

	/// Whether the live bytes equal `expected`.
	///
	/// # Safety
	///
	/// The bytes must stay loaded, and nothing may modify them during the call.
	unsafe fn holds(&self, expected: &[u8]) -> bool {
		expected.iter().enumerate().all(|(offset, &byte)| {
			// SAFETY: The bytes are live, as the caller promises.
			(unsafe { self.address.as_ptr().add(offset).read_volatile() }) == byte
		})
	}

	/// Whether the replacement was written and not yet restored.
	pub fn is_active(&self) -> bool {
		self.active
	}

	/// Restores the original bytes if [`Self::enable`] wrote the replacement.
	///
	/// This is idempotent after successful restoration. If another component
	/// already put the original bytes back, nothing is written. If it changed
	/// them otherwise, they are left alone and [`BytesPatchError::Changed`] is
	/// returned.
	///
	/// # Safety
	///
	/// As for [`Self::enable`].
	pub unsafe fn restore(&mut self) -> Result<(), BytesPatchError> {
		if !self.active {
			return Ok(());
		}

		// SAFETY: As the caller promises.
		if unsafe { self.holds(&self.original) } {
			self.active = false;
			return Ok(());
		}

		// SAFETY: As the caller promises.
		if !unsafe { self.holds(&self.replacement) } {
			return Err(BytesPatchError::Changed);
		}

		// SAFETY: As the caller promises; the bytes belong to the loaded module.
		unsafe { write_protected(self.address.as_ptr(), &self.original) }
			.map_err(BytesPatchError::Write)?;

		self.active = false;
		Ok(())
	}
}

impl Drop for BytesPatch {
	fn drop(&mut self) {
		// SAFETY: The constructor's caller promised that dropping happens while
		// nothing executes, reads or modifies the bytes, which stay loaded.
		let _ = unsafe { self.restore() };
	}
}

// SAFETY: The patch is an address and owned bytes; the contracts of its
// unsafe methods, not the thread they run on, keep its writes sound.
unsafe impl Send for BytesPatch {}

// SAFETY: As above; shared references only read the owned bytes.
unsafe impl Sync for BytesPatch {}

/// Why a [`BytesPatch`] could not be applied or undone.
#[derive(Debug, thiserror::Error)]
pub enum BytesPatchError {
	/// The bytes no longer hold what the patch verified or wrote. They are left
	/// unchanged.
	#[error("the patched bytes no longer hold what was verified")]
	Changed,

	/// Making the bytes' pages writable, writing, or putting their protection
	/// back failed, as the OS reported.
	#[error("writing the patched bytes failed: {0}")]
	Write(#[source] io::Error),
}

/// Why a code patch could not be applied or undone.
#[derive(Debug, thiserror::Error)]
pub enum PatchError {
	/// The code no longer matches what the patch verified or wrote. It is
	/// left unchanged.
	#[error("the patched code no longer holds the verified instructions")]
	InstructionChanged,

	/// An OS call failed. The OS error is both in the message and the error's
	/// [`source`](std::error::Error::source).
	#[error("{operation} failed: {source}")]
	Os {
		/// The call that failed.
		operation: PatchOperation,

		/// The error the OS reported for the call.
		#[source]
		source: io::Error,
	},
}

/// An OS call that patching code makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatchOperation {
	/// Publishing a written byte to instruction fetch, with
	/// `FlushInstructionCache`.
	FlushInstructionCache,

	/// Restoring the original protection of the patched byte's page, with
	/// `VirtualProtect`.
	Reprotect,

	/// Making the patched byte's page writable, with `VirtualProtect`.
	Unprotect,
}

impl Display for PatchOperation {
	/// Names the OS call, and what it was for when that call has several
	/// uses.
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::FlushInstructionCache => "FlushInstructionCache",
			Self::Reprotect => "VirtualProtect (restore)",
			Self::Unprotect => "VirtualProtect (writable)",
		})
	}
}
