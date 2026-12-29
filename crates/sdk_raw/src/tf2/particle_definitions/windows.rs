//! Resolution in retail TF2's 64-bit Windows `server.dll`, through the code of
//! `CParticleSystemMgr::RecreateDictionary`.
//!
//! The function deletes the manager's dictionary (at `0xe0`), allocates another
//! of `0x98` bytes, and stores it in its place: the signature covers all of
//! that, with the addresses of the three calls left open. Found in the
//! server.dll of 2026-12-23 (IDA, through `CServerGameDLL::LevelShutdown`, its
//! only caller).

#[cfg(test)]
#[path = "../../tests/tf2/particle_definitions/windows.rs"]
mod tests;

use crate::sig;
use crate::util::{Image, SignaturePattern, detoured};

/// How many bytes a detour's 5-byte jump overwrites at the start of
/// [`RECREATE_DICTIONARY`]: exactly its first instruction,
/// `mov [rsp+10h], rbx`.
const DETOUR_PATCH: usize = 5;

/// The alignment of function entries in the module.
const FUNCTION_ALIGNMENT: usize = 16;

/// `RecreateDictionary` up to the store of the new dictionary: the old one's
/// deletion, the allocation, and the inlined construction of the new one.
const RECREATE_DICTIONARY: &[SignaturePattern] = &sig![0x48 0x89 0x5c 0x24 0x10 0x56 0x48 0x83 0xec 0x20 0x48 0x8b 0xf1 0x48 0x8b 0x89 0xe0 0 0 0 0x48 0x85 0xc9 0x74 0x0a 0xba 0x01 0 0 0 0xe8 ? ? ? ? 0xb9 0x98 0 0 0 0x48 0x89 0x7c 0x24 0x30 0xe8 ? ? ? ? 0x33 0xff 0x48 0x8b 0xd8 0x48 0x85 0xc0 0x74 0x53 0x48 0x89 0x38 0x48 0x8d 0x48 0x20 0x48 0x89 0x78 0x08 0x44 0x8d 0x47 0x20 0x41 0xb1 0x01 0x89 0x78 0x10 0x33 0xd2 0x48 0x89 0x78 0x18 0xe8 ? ? ? ? 0x48 0x89 0x7b 0x78 0x48 0x89 0xbb 0x80 0 0 0 0x48 0x8b 0x43 0x78 0x48 0x89 0x83 0x90 0 0 0 0x89 0xbb 0x88 0 0 0 0x48 0x89 0x9e 0xe0 0 0 0];

/// Resolves `RecreateDictionary` in the module containing `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<usize> {
	// SAFETY: The caller keeps the module loaded throughout this call.
	let image = unsafe { Image::load(address) }.ok()?;

	resolve_image(&image)
}

/// Resolves `RecreateDictionary` in a snapshot of the module: the one function
/// the signature matches, or, failing that, the one it matches as a detour left
/// it (see [`detoured`]).
fn resolve_image(image: &Image) -> Option<usize> {
	image
		.unique(RECREATE_DICTIONARY, FUNCTION_ALIGNMENT)
		.or_else(|| {
			image.unique(
				&detoured(RECREATE_DICTIONARY, DETOUR_PATCH),
				FUNCTION_ALIGNMENT,
			)
		})
}
