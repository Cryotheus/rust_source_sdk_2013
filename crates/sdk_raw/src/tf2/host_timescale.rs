//! The Windows engine's `host_timescale` cheat gate in TF2, and the code patch
//! that bypasses it.
//!
//! TF2's 64-bit Windows `Host_AccumulateTime` applies a positive
//! `host_timescale` only while `sv_cheats` is set or a demo plays. The gate
//! located here is the `jnz` that skips the demo check when `sv_cheats` is
//! set; the patch turns it into a `jmp`, so neither check refuses a positive
//! time scale. Linux has no corresponding gate, so the `Gate` that patches it
//! exists on Windows only.

#[cfg(test)]
#[path = "../tests/tf2/host_timescale.rs"]
mod tests;

#[cfg(target_os = "windows")]
use crate::util::Module;

#[cfg(target_os = "windows")]
use crate::util::patch::{BytePatch, PatchError};

#[cfg(any(target_os = "windows", test))]
use crate::util::{self, Image, SignaturePattern, sig};

#[cfg(target_os = "windows")]
use std::mem::offset_of;

// The check reads `m_pParent`, then its `m_fValue` and `m_nValue`, at these
// offsets.
#[cfg(target_os = "windows")]
const _: () = {
	assert!(offset_of!(sys::ConVar, m_pParent) == 56);
	assert!(offset_of!(sys::ConVar, m_fValue) == 0x54);
	assert!(offset_of!(sys::ConVar, m_nValue) == 0x58);
};

/// Offset of the apply branch's destination, the time scale's load, from the
/// start of [`CHECK`].
#[cfg(any(target_os = "windows", test))]
const APPLY: usize = 41;

// Host_AccumulateTime, TF2 Windows x64: the `sv_cheats` check that lets a
// positive `host_timescale` apply, and the demo check it skips. Relocation-
// dependent displacements are masked, then checked semantically in
// `find_gate`. The gate's opcode is masked too, so that a gate already
// bypassed is told apart. The patch changes the jnz into a jmp with its
// existing destination.
//
//  +0  mov rax, [rip+cheats]          ; sv_cheats's m_pParent
//  +7  cmp dword [rax+0x58], 0        ; m_nValue
// +11  jnz apply (rel8)               ; GATE
// +13  mov rcx, [rip+demo]
// +20  mov rax, [rcx]
// +23  call [rax+0x30]
// +26  test al, al
// +28  jz reject
// +34  mov rcx, [rip+timescale]       ; host_timescale's m_pParent
// +41  apply: movss xmmN, [rcx+0x54]  ; m_fValue
//
// Before it, the routine refuses a time scale that is not positive: it loads
// `host_timescale`'s `m_pParent` into rcx, compares its `m_fValue`, and
// branches to the same `reject` with a `jcc rel32` that ends where the check
// starts. TF2's December 2026 build changed that comparison's instructions.
#[cfg(any(target_os = "windows", test))]
const CHECK: [SignaturePattern; CHECK_LEN] = sig![
	0x48 0x8b 0x05 ? ? ? ?
	0x83 0x78 0x58 0x00
	? ?
	0x48 0x8b 0x0d ? ? ? ?
	0x48 0x8b 0x01
	0xff 0x50 0x30
	0x84 0xc0
	0x0f 0x84 ? ? ? ?
	0x48 0x8b 0x0d ? ? ? ?
	0xf3 0x0f 0x10 ? 0x54
];

/// Length of [`CHECK`].
#[cfg(any(target_os = "windows", test))]
const CHECK_LEN: usize = 46;

/// The name of the module holding the gate.
#[cfg(target_os = "windows")]
const ENGINE: &str = "engine.dll";

/// Offset of the gate's opcode from the start of [`CHECK`].
#[cfg(any(target_os = "windows", test))]
const GATE: usize = 11;

/// How far before [`CHECK`] the time scale's sign test may start.
#[cfg(any(target_os = "windows", test))]
const LEAD: usize = 32;

/// The shortest sign test: the load, a `comiss` from memory, and the `jcc`.
#[cfg(any(target_os = "windows", test))]
const MIN_LEAD: usize = 17;

/// The gate's original `jnz rel8` opcode.
#[cfg(any(target_os = "windows", test))]
const ORIGINAL: u8 = 0x75;

/// The `jmp rel8` opcode that replaces [`ORIGINAL`].
#[cfg(any(target_os = "windows", test))]
const REPLACEMENT: u8 = 0xeb;

/// The gate's verified code block, from the time scale's sign test to the end
/// of [`CHECK`].
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found {
	/// The address of the block's first byte.
	start: usize,

	/// The block's length.
	len: usize,

	/// The offset of the gate's opcode in the block.
	offset: usize,
}

/// The located gate in the loaded `engine.dll`, and the patch that bypasses
/// it.
///
/// The engine module stays loaded while this exists. Dropping it attempts
/// [`Self::restore`], ignoring failures; call that first to observe and
/// handle them.
#[cfg(target_os = "windows")]
#[cfg_attr(docsrs, doc(cfg(target_os = "windows")))]
#[derive(Debug)]
pub struct Gate {
	/// The patch, which is dropped, restoring the gate, before the module is
	/// released.
	patch: BytePatch,

	/// Keeps `engine.dll`, and so the patched code, loaded.
	_module: Module,
}

#[cfg(target_os = "windows")]
impl Gate {
	/// Locates the gate in the loaded `engine.dll`, validating it without
	/// changing any instructions.
	///
	/// The gate is the `sv_cheats` check in TF2's 64-bit Windows
	/// `Host_AccumulateTime`, found by its instructions and what they refer to
	/// rather than by one exact build's bytes (see `find_gate`). Both references
	/// to `host_timescale` and the reference to `sv_cheats` must resolve to the
	/// variables' `m_pParent` fields, at `timescale` and `cheats`, which are not
	/// read. The two rejection branches must lead to the same continuation, and the
	/// replaced branch must lead to the time scale's load. Exactly one match is
	/// required across the engine's readable executable sections.
	///
	/// # Safety
	///
	/// The gate changes the engine's code when enabled, restored, or dropped.
	/// Each of those, and this call, must happen while no thread executes or
	/// modifies `Host_AccumulateTime`, such as on the engine's main thread
	/// outside that routine with no other thread patching it.
	pub unsafe fn locate(
		timescale: *const sys::ConVar,
		cheats: *const sys::ConVar,
	) -> Result<Self, GateError> {
		let module = Module::loaded(ENGINE).map_err(|error| match error {
			util::Error::Io(error) => GateError::ModuleNotLoaded(error),
			util::Error::InvalidImage => GateError::InvalidImage,
		})?;

		let image = Image::from_module(&module).map_err(|_| GateError::InvalidImage)?;
		let parent = |variable: *const sys::ConVar| {
			variable
				.addr()
				.checked_add(offset_of!(sys::ConVar, m_pParent))
				.ok_or(GateError::InvalidImage)
		};

		let gate = find_gate(&image, parent(timescale)?, parent(cheats)?)?;
		let verified = image
			.read(gate.start, gate.len)
			.ok_or(GateError::InvalidImage)?;

		let block = std::ptr::with_exposed_provenance_mut::<u8>(gate.start);
		let block = std::ptr::NonNull::new(block).ok_or(GateError::InvalidImage)?;

		// SAFETY: The block is the verified code in `engine.dll`, which the
		// gate keeps loaded for as long as the patch, which it drops first,
		// exists. The caller excludes execution and modification of the
		// routine whenever the patch is dropped.
		let patch = unsafe { BytePatch::new(block, verified.into(), gate.offset, REPLACEMENT) }
			.ok_or(GateError::InvalidImage)?;

		Ok(Self {
			patch,
			_module: module,
		})
	}

	/// Bypasses the gate, retaining restoration ownership on any error.
	///
	/// If a Windows call fails after writing the byte, the gate still owns
	/// the patch and any pending page-protection or cache cleanup; call
	/// [`Self::restore`] before releasing it. Calling this again after
	/// successful enabling is idempotent while the installed instruction
	/// remains unchanged.
	///
	/// # Safety
	///
	/// No thread may execute or modify `Host_AccumulateTime` during the call.
	pub unsafe fn enable(&mut self) -> Result<(), PatchError> {
		// SAFETY: As the caller promises.
		unsafe { self.patch.enable() }
	}

	/// Whether the gate has an outstanding installed patch.
	pub fn is_active(&self) -> bool {
		self.patch.is_active()
	}

	/// Restores the original instruction, page protection, and instruction
	/// cache.
	///
	/// This is idempotent after successful restoration. If another component
	/// changed the instruction, it is left alone and an error is returned. A
	/// failed Windows call can be retried while the gate remains alive.
	///
	/// # Safety
	///
	/// As for [`Self::enable`].
	pub unsafe fn restore(&mut self) -> Result<(), PatchError> {
		// SAFETY: As the caller promises.
		unsafe { self.patch.restore() }
	}
}

/// Why the gate could not be located.
#[derive(Debug, thiserror::Error)]
pub enum GateError {
	/// More than one candidate passed every check, so none is patched.
	#[error("engine.dll contains more than one verified TF2 time-scale gate")]
	AmbiguousGate,

	/// `engine.dll`'s headers or mapped pages are not the readable 64-bit PE
	/// image the scan expects.
	#[error("engine.dll has an unsupported or inaccessible PE image")]
	InvalidImage,

	/// The only candidate that passed every other check already holds the
	/// replacement `jmp`: something bypassed the gate and did not restore it,
	/// such as another loaded copy of a plugin that patches it, or one that
	/// unloaded without restoring it.
	#[error("engine.dll's time-scale gate is already bypassed by another component")]
	AlreadyBypassed,

	/// Windows could not find a loaded `engine.dll`, and reported this error.
	#[error("engine.dll is not loaded: {0}")]
	ModuleNotLoaded(#[source] std::io::Error),

	/// `host_timescale` or `sv_cheats` is not in `engine.dll`'s data sections,
	/// or no candidate passed every signature and reference check, as with
	/// another engine build.
	#[error("engine.dll does not contain the verified TF2 time-scale gate")]
	UnsupportedEngine,
}

/// Finds the single gate in `image`, as the verified code block around it.
///
/// A [`CHECK`] match must read `sv_cheats` from `cheats_parent` and
/// `host_timescale` from `timescale_parent`, the addresses of the variables'
/// `m_pParent` fields, which must lie in `image`'s readable non-executable
/// sections, and load a pointer from within those. Its gate must branch to its
/// load of the time scale. Within [`LEAD`] bytes before it, the routine must
/// load `host_timescale` from `timescale_parent` into rcx, read its `m_fValue`,
/// and end with a `jcc rel32` to the same rejection the demo check takes,
/// within the match's section. Fails unless exactly one match passes every
/// check. A match that passes every check but already holds [`REPLACEMENT`]
/// at the gate is told apart as [`GateError::AlreadyBypassed`], and counts
/// toward ambiguity.
#[cfg(any(target_os = "windows", test))]
fn find_gate(
	image: &Image,
	timescale_parent: usize,
	cheats_parent: usize,
) -> Result<Found, GateError> {
	if !in_data(image, timescale_parent) || !in_data(image, cheats_parent) {
		return Err(GateError::UnsupportedEngine);
	}

	let mut found = None;

	for section in image.sections.iter().filter(|section| section.executable) {
		let Some(section_end) = section.address.checked_add(section.bytes.len()) else {
			continue;
		};

		for index in util::find_all(&section.bytes, &CHECK) {
			let Some(check) = index
				.checked_add(CHECK_LEN)
				.and_then(|end| section.bytes.get(index..end))
			else {
				continue;
			};
			let Some(address) = section.address.checked_add(index) else {
				continue;
			};
			let Some(reject) = util::relative(address, check, 30)
				.filter(|reject| (section.address..section_end).contains(reject))
			else {
				continue;
			};

			// The gate must branch to the time scale's load, from rcx plus a
			// byte displacement.
			if check[GATE + 1] as usize != APPLY - GATE - 2
				|| check[APPLY + 3] & 0xc7 != 0x41
				|| util::relative(address, check, 3) != Some(cheats_parent)
				|| util::relative(address, check, 37) != Some(timescale_parent)
				|| !util::relative(address, check, 16).is_some_and(|demo| in_data(image, demo))
			{
				continue;
			}

			let Some(lead) = (MIN_LEAD..=LEAD.min(index)).find(|&lead| {
				sign_test(
					&section.bytes[index - lead..index],
					address - lead,
					timescale_parent,
					reject,
				)
			}) else {
				continue;
			};

			let opcode = check[GATE];
			if opcode != ORIGINAL && opcode != REPLACEMENT {
				continue;
			}

			let gate = Found {
				start: address - lead,
				len: lead + CHECK_LEN,
				offset: lead + GATE,
			};
			if found.replace((gate, opcode)).is_some() {
				return Err(GateError::AmbiguousGate);
			}
		}
	}

	match found {
		Some((gate, ORIGINAL)) => Ok(gate),
		Some(_) => Err(GateError::AlreadyBypassed),
		None => Err(GateError::UnsupportedEngine),
	}
}

/// Whether a pointer at `address` lies wholly in one of `image`'s readable
/// non-executable sections.
#[cfg(any(target_os = "windows", test))]
fn in_data(image: &Image, address: usize) -> bool {
	let Some(end) = address.checked_add(size_of::<usize>()) else {
		return false;
	};

	image.sections.iter().any(|section| {
		!section.executable
			&& section.address <= address
			&& section
				.address
				.checked_add(section.bytes.len())
				.is_some_and(|section_end| end <= section_end)
	})
}

/// Whether `code`, at `address`, is the time scale's sign test that ends
/// where [`CHECK`] starts: a `mov rcx, [rip+timescale]` from
/// `timescale_parent`, then a read of `[rcx+0x54]` by `comiss` or `movss`,
/// then anything up to a closing `jcc rel32` to `reject`.
#[cfg(any(target_os = "windows", test))]
fn sign_test(code: &[u8], address: usize, timescale_parent: usize, reject: usize) -> bool {
	let Some(jcc) = code.len().checked_sub(6) else {
		return false;
	};
	if !code.starts_with(&[0x48, 0x8b, 0x0d])
		|| util::relative(address, code, 3) != Some(timescale_parent)
	{
		return false;
	}
	let (modrm, read_end) = match code.get(7..) {
		Some([0x0f, 0x2f, modrm, 0x54, ..]) => (*modrm, 11),
		Some([0xf3, 0x0f, 0x10, modrm, 0x54, ..]) => (*modrm, 12),
		_ => return false,
	};
	modrm & 0xc7 == 0x41
		&& read_end <= jcc
		&& code[jcc] == 0x0f
		&& code[jcc + 1] & 0xf0 == 0x80
		&& util::relative(address, code, jcc + 2) == Some(reject)
}
