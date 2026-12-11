//! TF2's server-side bone caches: `CBaseAnimating::InvalidateBoneCache`
//! (`game/server/baseanimating.cpp`), which makes the game set an animating
//! entity's bones up again the next time it needs them.
//!
//! The game keeps the bones it last set up for an animating entity, in the
//! world's space, and reuses them for up to a tenth of a second, unless its
//! animation advanced since. Traces that test hitboxes, such as TF2's bullets,
//! and attachment lookups read them. An entity moved without its animation
//! advancing, as lag compensation moves players, keeps bones where it was
//! until they are invalidated, as `CLagCompensationManager::BacktrackPlayer`
//! invalidates them. The function is not virtual and the game exports it from
//! neither of its builds, so [`BoneCaches::cached`] finds it in the game server
//! module: on Windows through its code, and on Linux through its mangled
//! symbol, which needs an unstripped `server_srv.so`. A missing or ambiguous
//! match or a stripped symbol fail closed.
//!
//! `InvalidateBoneCache` is a member function with no arguments that returns
//! nothing, and is called as `extern "C"` with the entity as its first
//! argument, its calling convention on both supported x86-64 targets.
//!
//! # Caching
//!
//! [`BoneCaches::cached`] keeps the last successful resolution for the rest of
//! the process in a [`ModuleCache`], keyed as
//! [`ServerRagdolls::cached`](crate::tf2::ragdolls::ServerRagdolls::cached) is,
//! under the same assumption. Failures are not kept.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

use crate::interfaces::CreateInterfaceFn;
use crate::util::{ModuleCache, ModuleKey};
use std::mem::transmute;
use std::ptr::{self, NonNull};

/// The signature of `CBaseAnimating::InvalidateBoneCache`, `void ()`, with the
/// entity as its receiver.
#[doc(alias("InvalidateBoneCache"))]
pub type InvalidateBoneCacheFn = unsafe extern "C" fn(this: *mut sys::CBaseAnimating);

/// The last resolution [`BoneCaches::cached`] kept.
static CACHE: ModuleCache<usize> = ModuleCache::new();

/// Why `InvalidateBoneCache` could not be found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BoneCacheError {
	/// The game server module's `InvalidateBoneCache` was not found, or did
	/// not match retail TF2's, as the [module documentation](self) describes.
	#[error("the game's InvalidateBoneCache could not be found")]
	Unresolved,
}

/// TF2's `CBaseAnimating::InvalidateBoneCache`, resolved in a game server
/// module.
///
/// It is a plain function address the resolver verified, so it is `Copy`,
/// `Send` and `Sync`: only [`Self::invalidate`], which must be called on the
/// server's main thread, uses it. Holding one does not keep that module loaded.
#[doc(alias("InvalidateBoneCache"))]
#[derive(Debug, Clone, Copy)]
pub struct BoneCaches {
	invalidate_bone_cache: InvalidateBoneCacheFn,
}

impl BoneCaches {
	/// Finds `InvalidateBoneCache` in the module whose `CreateInterface` export
	/// is `factory`, inspecting each module only once, as the
	/// [module documentation](self#caching) describes.
	///
	/// Fails with [`BoneCacheError::Unresolved`] if no loaded module contains
	/// `factory`, or if resolution fails. A failure is not kept.
	///
	/// # Safety
	///
	/// - `factory` must be the `CreateInterface` export of a module that stays
	///   loaded, with its image mappings unchanged, for the whole call.
	/// - If an earlier call resolved a module mapped at the same base, with its
	///   `CreateInterface` at the same address, the module containing `factory`
	///   must be that same image, with the code that call found unchanged. This
	///   holds under the assumption [`ModuleCache`] describes.
	pub unsafe fn cached(factory: CreateInterfaceFn) -> Result<Self, BoneCacheError> {
		let factory = factory as usize;

		// SAFETY: The caller keeps the factory's module loaded for this call.
		let key = unsafe { ModuleKey::of(factory) }.map_err(|_| BoneCacheError::Unresolved)?;

		let address = CACHE.get_or_resolve(key, || {
			// SAFETY: The caller keeps the factory's module loaded, with its image
			// mappings unchanged, for this call.
			unsafe { platform::resolve(factory) }.ok_or(BoneCacheError::Unresolved)
		})?;

		// SAFETY: The resolver verified the address as the entry of
		// `InvalidateBoneCache` in the module's code, in this call or, on a cache
		// hit, in an earlier one for this same image. It lies in a section of the
		// module, so it is not null.
		Ok(unsafe {
			Self {
				invalidate_bone_cache: transmute::<*const (), InvalidateBoneCacheFn>(
					ptr::with_exposed_provenance(address),
				),
			}
		})
	}

	/// Calls `InvalidateBoneCache` on `animating`, so that the game sets its
	/// bones up again the next time it needs them.
	///
	/// # Safety
	///
	/// Must be called on the server's main thread, with `animating` a live
	/// `CBaseAnimating` of the module this was resolved in, which stays loaded
	/// for the call.
	pub unsafe fn invalidate(self, animating: NonNull<sys::CBaseAnimating>) {
		// SAFETY: As the caller promises. The function reads the entity's bone
		// cache handle and marks the cache, if any, as out of date.
		unsafe { (self.invalidate_bone_cache)(animating.as_ptr()) }
	}
}
