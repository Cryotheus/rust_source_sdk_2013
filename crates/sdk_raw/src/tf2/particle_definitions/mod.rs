//! The reset of the server's particle definitions at a level's end:
//! `CParticleSystemMgr::RecreateDictionary` (`particles/particles.cpp`).
//!
//! `CServerGameDLL::LevelShutdown` calls it as each level ends. It starts an
//! empty dictionary of particle definitions and drops the old one without
//! freeing the definitions, which `LevelInit` reads again from the game's
//! files: some 9,600 of them in TF2, so each level leaves about 11 MiB
//! allocated for as long as the server runs. Reading a definition into a
//! dictionary that already has one of its name frees the old one, so a server
//! that skips the reset reads the same definitions and leaves nothing behind.
//! It then also keeps the definitions of its earlier levels' own files, whose
//! names each later level precaches too, in a table of limited size
//! (`ParticleEffectNames`).
//!
//! The function is not virtual, and the game does not export it, so
//! [`ParticleDefinitions::resolve`] finds it in the game server module through
//! its mangled symbol on Linux, which needs an unstripped `server_srv.so`, and
//! through a signature of its code on Windows. A stripped symbol, a file that
//! differs from the loaded module, and a signature that no function matches, or
//! more than one, fail closed.
//!
//! `RecreateDictionary` is a member function with no arguments that returns
//! nothing, called as `extern "C"` with the manager as its first argument, the
//! calling convention on both supported x86-64 targets.
//!
//! # Caching
//!
//! [`ParticleDefinitions::cached`] keeps the last successful resolution for the
//! rest of the process in a [`ModuleCache`], as
//! [`SentryTargets::cached`](crate::tf2::sentry_targets::SentryTargets::cached)
//! does. Failures are not kept.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

use crate::interfaces::CreateInterfaceFn;
use crate::util::{ModuleCache, ModuleKey};
use std::ffi::c_void;
use std::ptr::{self, NonNull};

/// The signature of `CParticleSystemMgr::RecreateDictionary`, `void ()`, with
/// the particle system manager as its receiver.
#[doc(alias("RecreateDictionary"))]
pub type RecreateDictionaryFn = unsafe extern "C" fn(this: *mut c_void);

/// The last resolution [`ParticleDefinitions::cached`] kept, with the module it
/// was resolved in.
static CACHE: ModuleCache<usize> = ModuleCache::new();

/// `CParticleSystemMgr::RecreateDictionary`, resolved in a game server module.
///
/// It is a plain function address the resolver verified, so it is `Copy`,
/// `Send`, and `Sync`. Holding one does not keep that module loaded: the
/// function may only be hooked or called while the module it was resolved in
/// stays loaded.
#[doc(alias("RecreateDictionary"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParticleDefinitions {
	recreate: NonNull<c_void>,
}

impl ParticleDefinitions {
	/// Finds `RecreateDictionary` in the module whose `CreateInterface` export
	/// is `factory`, as [`Self::resolve`] does, but inspects each module only
	/// once, as the [module documentation](self#caching) describes.
	///
	/// # Safety
	///
	/// As for
	/// [`SentryTargets::cached`](crate::tf2::sentry_targets::SentryTargets::cached).
	pub unsafe fn cached(factory: CreateInterfaceFn) -> Result<Self, ParticleDefinitionsError> {
		let factory = factory as usize;

		// SAFETY: The caller keeps the factory's module loaded for this call.
		let key =
			unsafe { ModuleKey::of(factory) }.map_err(|_| ParticleDefinitionsError::Unresolved)?;

		let address = CACHE.get_or_resolve(key, || {
			// SAFETY: The caller keeps the factory's module loaded, with its image
			// mappings unchanged, for this call.
			unsafe { platform::resolve(factory) }.ok_or(ParticleDefinitionsError::Unresolved)
		})?;

		Self::from_address(address)
	}

	fn from_address(address: usize) -> Result<Self, ParticleDefinitionsError> {
		NonNull::new(ptr::with_exposed_provenance_mut(address))
			.map(|recreate| Self { recreate })
			.ok_or(ParticleDefinitionsError::Unresolved)
	}

	/// The entry of `RecreateDictionary`, a [`RecreateDictionaryFn`], in the
	/// module it was resolved in.
	pub const fn recreate_dictionary(self) -> NonNull<c_void> {
		self.recreate
	}

	/// Finds `RecreateDictionary` in the module whose `CreateInterface` export
	/// is `factory`. Nothing is cached.
	///
	/// # Safety
	///
	/// `factory` must be the `CreateInterface` export of a module that stays
	/// loaded, with its image mappings unchanged, for the whole call.
	pub unsafe fn resolve(factory: CreateInterfaceFn) -> Result<Self, ParticleDefinitionsError> {
		// SAFETY: The caller keeps the factory's module loaded, with its image
		// mappings unchanged, for this call.
		let address = unsafe { platform::resolve(factory as usize) }
			.ok_or(ParticleDefinitionsError::Unresolved)?;

		Self::from_address(address)
	}
}

// SAFETY: A plain function address, which nothing here dereferences.
unsafe impl Send for ParticleDefinitions {}

// SAFETY: As above.
unsafe impl Sync for ParticleDefinitions {}

/// Why `CParticleSystemMgr::RecreateDictionary` could not be found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ParticleDefinitionsError {
	/// The game server module's `RecreateDictionary` was not found, or did not
	/// match retail TF2's, as the [module documentation](self) describes.
	#[error("the game's CParticleSystemMgr::RecreateDictionary could not be found")]
	Unresolved,
}
