//! Invalidating the bones the game keeps for an animating entity, which
//! [`sdk_raw::tf2::bone_cache`] describes: after moving an entity without
//! advancing its animation, so that traces testing its hitboxes, such as
//! bullets', find them where it is.

use crate::entities::Entity;
use crate::{Game, Server};
use sdk_raw::tf2::bone_cache as raw;
use std::ffi::CStr;
use std::ptr::NonNull;

/// The data map of every animating entity.
const ANIMATING_CLASS: &CStr = c"CBaseAnimating";

/// Why an entity's bones could not be invalidated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BoneCacheError {
	/// The entity is marked for deletion.
	#[error("the entity is marked for deletion")]
	MarkedForDeletion,

	/// The entity is not a `CBaseAnimating`.
	#[error("the entity is not an animating entity")]
	NotAnimating,

	/// `InvalidateBoneCache` was not found in the game server module.
	#[error("the game's InvalidateBoneCache could not be found")]
	Unresolved,

	/// The server does not run TF2.
	#[error("the server does not run Team Fortress 2")]
	UnsupportedGame,
}

/// TF2's `CBaseAnimating::InvalidateBoneCache`, within the current engine
/// callback.
#[doc(alias("InvalidateBoneCache"))]
#[derive(Debug, Clone, Copy)]
pub struct BoneCaches<'s> {
	raw: raw::BoneCaches,
	_server: Server<'s>,
}

impl<'s> BoneCaches<'s> {
	/// Finds `InvalidateBoneCache` in the game server module. Fails with
	/// [`BoneCacheError::UnsupportedGame`] outside TF2, and with
	/// [`BoneCacheError::Unresolved`] if it is not found.
	///
	/// Once a call has found it, later calls reuse it without inspecting the
	/// module again, as
	/// [`BoneCaches::cached`](sdk_raw::tf2::bone_cache::BoneCaches::cached)
	/// describes. The first call inspects the whole module, which on Windows
	/// means scanning its code, so make it from a callback where that pause
	/// does not matter, such as the plugin's load or a level start.
	pub fn new(server: Server<'s>) -> Result<Self, BoneCacheError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BoneCacheError::UnsupportedGame);
		}

		// SAFETY: `Server::new` guarantees that the game server module, whose
		// factory this is, stays loaded through the callback. A cached resolution
		// for the same factory and module base was made in this same image: Source
		// never unloads the game server module while plugins are loaded.
		let raw = unsafe { raw::BoneCaches::cached(server.game_server_factory().as_raw()) }
			.map_err(|_| BoneCacheError::Unresolved)?;

		Ok(Self {
			raw,
			_server: server,
		})
	}

	/// Makes the game set `animating`'s bones up again the next time it needs
	/// them, as it does once its animation advances.
	///
	/// Fails with [`BoneCacheError::MarkedForDeletion`] for an entity marked
	/// for deletion, and with [`BoneCacheError::NotAnimating`] for one whose
	/// data maps lack `CBaseAnimating`'s.
	#[doc(alias("InvalidateBoneCache"))]
	pub fn invalidate(self, animating: Entity<'s>) -> Result<(), BoneCacheError> {
		if animating.is_marked_for_deletion() {
			return Err(BoneCacheError::MarkedForDeletion);
		}

		if !animating.is_a(ANIMATING_CLASS) {
			return Err(BoneCacheError::NotAnimating);
		}

		let pointer = NonNull::new(animating.as_ptr().cast::<sys::CBaseAnimating>())
			.ok_or(BoneCacheError::NotAnimating)?;

		// SAFETY: This runs on the main thread, within the callback the server
		// scope belongs to, during which the game server module stays loaded and
		// the entity is live. Its data maps show it is a `CBaseAnimating`, whose
		// entity pointer is its `CBaseAnimating` pointer, its primary base.
		unsafe { self.raw.invalidate(pointer) };
		Ok(())
	}
}
