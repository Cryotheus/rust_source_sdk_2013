//! Resolution in retail TF2's 64-bit Windows `server.dll`, through the code of
//! `CBaseAnimating::InvalidateBoneCache`.
//!
//! The retail function is two instructions: it loads the entity's
//! `m_boneCacheHandle` as the argument of `Studio_InvalidateBoneCache`, and
//! jumps to it. The signature holds the member's offset, which the generated
//! layout gives and the assertion below ties to it, and the jump, whose target
//! must be the module's code. No other function of the retail build starts so.

use crate::sig;
use crate::util::{Image, SignaturePattern, exact_u32, relative};
use std::mem::offset_of;

// The signature's member offset is the one the layout gives.
const _: () = assert!(
	matches!(exact_u32(INVALIDATE_BONE_CACHE, BONE_CACHE_HANDLE), Some(offset) if offset as usize == offset_of!(sys::CBaseAnimating, m_boneCacheHandle))
);

/// Where the displacement of `m_boneCacheHandle` starts in
/// [`INVALIDATE_BONE_CACHE`].
const BONE_CACHE_HANDLE: usize = 3;

/// The alignment of function entries in the module.
const FUNCTION_ALIGNMENT: usize = 16;

/// `mov rcx, [rcx + m_boneCacheHandle]`, then `jmp rel32`.
const INVALIDATE_BONE_CACHE: &[SignaturePattern] = &sig![0x48 0x8b 0x89 0x88 0x05 0 0 0xe9 ? ? ? ?];

/// Where the jump's displacement starts in [`INVALIDATE_BONE_CACHE`].
const JUMP_TARGET: usize = 8;

/// Resolves `InvalidateBoneCache` in the module containing `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<usize> {
	// SAFETY: The caller keeps the module loaded throughout this call.
	let image = unsafe { Image::load(address) }.ok()?;

	resolve_image(&image)
}

/// Resolves `InvalidateBoneCache` in a snapshot of the module: the one
/// function the signature matches, whose jump lands in the module's code.
fn resolve_image(image: &Image) -> Option<usize> {
	let function = image.unique(INVALIDATE_BONE_CACHE, FUNCTION_ALIGNMENT)?;
	let bytes = image.read(function, INVALIDATE_BONE_CACHE.len())?;

	relative(function, bytes, JUMP_TARGET)
		.is_some_and(|target| image.executable(target))
		.then_some(function)
}
