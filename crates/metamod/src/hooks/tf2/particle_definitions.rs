//! A say in whether the server drops its particle definitions as a level ends.
//!
//! The game drops them at each level's end without freeing them, and reads them
//! again as the next one starts, which leaves about 11 MiB allocated per level;
//! see [`source_sdk_2013::raw::tf2::particle_definitions`].
//!
//! [`MetamodApi::hook_particle_definitions`] runs a callback before the game
//! drops them, which may keep them instead. Definitions of the same name are
//! still replaced, and freed, as the next level reads them.
//!
//! Kept definitions include those only an earlier level's own files have. The
//! game precaches every definition it holds at each level's start, in the
//! [`PARTICLE_EFFECT_NAMES`](source_sdk_2013::interfaces::network_string_tables::PARTICLE_EFFECT_NAMES)
//! string table, which clients are sent and which is limited, so a callback
//! should let the game drop them before that table runs full.
//!
//! The function is not virtual, so the hook detours it, which only KHook does
//! (Metamod 2.0): with SourceHook the install fails with
//! [`HookError::DetourUnsupported`]. As with other Metamod hooks, the callback
//! stops running while the plugin is paused, and the game then drops the
//! definitions as it always does.

use crate::MetamodApi;
use crate::hook::{DetouredFunction, Handler, HookAction, HookCall, HookError, HookId, HookTiming};

use source_sdk_2013::raw::tf2::particle_definitions::{
	ParticleDefinitions, ParticleDefinitionsError, RecreateDictionaryFn,
};

use source_sdk_2013::{Game, Server, ServerBinding};
use std::cell::Cell;

/// A callback-scoped server, as a level ends, returning whether to keep the
/// particle definitions the game would drop. A panic is contained by the hook
/// dispatcher, and lets the game drop them.
pub type KeepParticleDefinitionsFn = for<'s> fn(Server<'s>) -> bool;

static ROUTE: KeepRoute = KeepRoute {
	state: Cell::new(None),
};

struct KeepRoute {
	state: Cell<Option<Routed>>,
}

impl Handler<RecreateDictionaryFn> for KeepRoute {
	fn call(&self, _call: &HookCall<'_, RecreateDictionaryFn>) -> HookAction<()> {
		let Some(route) = self.state.get() else {
			return HookAction::Ignore;
		};

		let scope = ();

		// SAFETY: The hook dispatcher runs on the main thread during one live
		// engine invocation. Binding was supplied during plugin integration.
		let server = unsafe { route.binding.server(&scope) };

		match (route.callback)(server) {
			true => HookAction::Supersede(()),
			false => HookAction::Ignore,
		}
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread. Cell borrows are never held over calls.
unsafe impl Sync for KeepRoute {}

/// Why a particle-definition hook could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum ParticleDefinitionsHookError {
	/// Metamod refused the hook. [`HookError::AlreadyInstalled`] means it is
	/// installed, which callers installing more than once can ignore.
	#[error(transparent)]
	Hook(#[from] HookError),

	/// The server does not run TF2.
	#[error("particle-definition hooks require a TF2 server")]
	NotTf2,

	/// The game's `RecreateDictionary` was not found.
	#[error(transparent)]
	Unresolved(#[from] ParticleDefinitionsError),
}

#[derive(Clone, Copy)]
struct Routed {
	binding: ServerBinding,
	callback: KeepParticleDefinitionsFn,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Runs `callback` before the game drops its particle definitions as a level
	/// ends, which may keep them instead; see the
	/// [module documentation](crate::hooks::tf2::particle_definitions).
	///
	/// `binding` must describe the same running server as `server`. Finds the
	/// game's `RecreateDictionary`, which inspects the game server module on the
	/// first call: install from a callback where that pause does not matter.
	/// Returns a removable hook ID. Installing again while the hook is installed
	/// returns [`HookError::AlreadyInstalled`]; removing the ID allows
	/// replacement.
	///
	/// The level's entities are gone as the callback runs, and it must not use
	/// any.
	pub fn hook_particle_definitions(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: KeepParticleDefinitionsFn,
	) -> Result<HookId, ParticleDefinitionsHookError> {
		if binding.game() != Game::TeamFortress2 || server.game() != Game::TeamFortress2 {
			return Err(ParticleDefinitionsHookError::NotTf2);
		}

		if ROUTE
			.state
			.get()
			.is_some_and(|state| self.has_hook(state.hook))
		{
			return Err(HookError::AlreadyInstalled.into());
		}

		// SAFETY: `Server::new` guarantees that the game server module, whose
		// factory this is, stays loaded through the callback, and for a cached
		// resolution of the same factory and base, the image is the same one.
		let definitions =
			unsafe { ParticleDefinitions::cached(server.game_server_factory().as_raw()) }?;

		// SAFETY: The resolver verified the entry of `RecreateDictionary` in the
		// module, which stays loaded until Metamod unloads the plugin.
		let function = unsafe {
			DetouredFunction::<RecreateDictionaryFn>::new(definitions.recreate_dictionary())
		};

		let hook = self.add_function_hook(function, HookTiming::Pre, &ROUTE)?;

		ROUTE.state.set(Some(Routed {
			binding,
			callback,
			hook,
		}));
		Ok(hook)
	}
}
