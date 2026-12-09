//! Callbacks as each client's player is put in the server, enters the game
//! and leaves it, through hooks around the game's `IServerGameClients`
//! methods.

#[cfg(test)]
#[path = "../tests/hooks/client.rs"]
mod tests;

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::edicts::Edict;
use source_sdk_2013::interfaces::ServerGameClients;

use source_sdk_2013::raw::interfaces::server_game_clients::{
	CLIENT_ACTIVE_SLOT, CLIENT_DISCONNECT_SLOT, CLIENT_PUT_IN_SERVER_SLOT,
	ClientActiveFn as ClientActive, ClientDisconnectFn as ClientDisconnect,
	ClientPutInServerFn as ClientPutInServer,
};

use source_sdk_2013::{Server, ServerBinding, sys};
use std::cell::Cell;
use std::ptr::NonNull;

/// A callback-scoped server and the edict of a client's player. A panic is
/// contained by the hook dispatcher.
pub type ClientFn = for<'s> fn(Server<'s>, Edict<'s>);

/// `IServerGameClients::ClientActive`, which has a client's player enter the
/// game.
const CLIENT_ACTIVE: VirtualFunction<ClientActive> = VirtualFunction::new(CLIENT_ACTIVE_SLOT);

/// `IServerGameClients::ClientDisconnect`, which has a client's player leave
/// the game.
const CLIENT_DISCONNECT: VirtualFunction<ClientDisconnect> =
	VirtualFunction::new(CLIENT_DISCONNECT_SLOT);

/// `IServerGameClients::ClientPutInServer`, which creates a client's player.
const CLIENT_PUT_IN_SERVER: VirtualFunction<ClientPutInServer> =
	VirtualFunction::new(CLIENT_PUT_IN_SERVER_SLOT);

static CLIENTS: ClientRoute = ClientRoute(Cell::new(None));

/// The game's notifications about each client's player, after the game handled
/// them, and before and after it lets a player leave.
///
/// The engine notifies the game for every client, bots and SourceTV included,
/// and again for each client still connected after a level change, which
/// reconnects everyone.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientEvents {
	/// Called after `IServerGameClients::ClientPutInServer`. The game created
	/// the client's player entity there, of its final class, and has not
	/// spawned it yet.
	pub put_in_server: Option<ClientFn>,

	/// Called after `IServerGameClients::ClientActive`, once the client finished
	/// connecting and its player entered the game. TF2 spawns the player there,
	/// the first time with its `InitialSpawn`
	/// (`game/server/tf/tf_client.cpp:52-108`), so this runs after that spawn.
	pub active: Option<ClientFn>,

	/// Called before `IServerGameClients::ClientDisconnect`, as a player that
	/// entered the game leaves it, with the player entity as the game had it.
	/// The game then cleans up after the player: TF2 removes their projectiles
	/// and detonates their buildings (`CTFPlayer::TeamFortress_ClientDisconnected`),
	/// takes their weapons and items away, and takes them off their team.
	pub disconnecting: Option<ClientFn>,

	/// Called after `IServerGameClients::ClientDisconnect`, once the game
	/// cleaned up after the leaving player, whose entity the engine removes
	/// next: it is still there, off every team, without weapons.
	pub disconnected: Option<ClientFn>,
}

/// The callbacks and the server they run for, kept for the hooks that run
/// them.
struct ClientRoute(Cell<Option<RoutedClients>>);

impl ClientRoute {
	/// Whether the route's hooks are installed, for this load of the plugin.
	fn installed(&self, api: MetamodApi<'_>) -> bool {
		self.0.get().is_some_and(|routed| {
			routed
				.hooks
				.into_iter()
				.flatten()
				.any(|hook| api.has_hook(hook))
		})
	}
}

impl Handler<ClientActive> for ClientRoute {
	fn call(&self, call: &HookCall<'_, ClientActive>) -> HookAction<()> {
		let (edict, _load_game) = call.args();

		if let Some(routed) = self.0.get()
			&& let Some(callback) = routed.events.active
		{
			// SAFETY: The hook runs after the game's `ClientActive`, on the main
			// thread, with the engine's edict.
			unsafe { dispatch(routed.binding, callback, edict) };
		}

		HookAction::Ignore
	}
}

impl Handler<ClientDisconnect> for ClientRoute {
	fn call(&self, call: &HookCall<'_, ClientDisconnect>) -> HookAction<()> {
		let (edict,) = call.args();

		let callback = self.0.get().and_then(|routed| {
			let callback = match call.timing() {
				HookTiming::Pre => routed.events.disconnecting,
				HookTiming::Post => routed.events.disconnected,
			};

			Some((routed.binding, callback?))
		});

		if let Some((binding, callback)) = callback {
			// SAFETY: The hook runs around the game's `ClientDisconnect`, on the
			// main thread, with the engine's edict, whose player the engine
			// removes only after the call.
			unsafe { dispatch(binding, callback, edict) };
		}

		HookAction::Ignore
	}
}

impl Handler<ClientPutInServer> for ClientRoute {
	fn call(&self, call: &HookCall<'_, ClientPutInServer>) -> HookAction<()> {
		let (edict, _name) = call.args();

		if let Some(routed) = self.0.get()
			&& let Some(callback) = routed.events.put_in_server
		{
			// SAFETY: The hook runs after the game's `ClientPutInServer`, on the
			// main thread, with the engine's edict.
			unsafe { dispatch(routed.binding, callback, edict) };
		}

		HookAction::Ignore
	}
}

// SAFETY: Only the server's main thread reaches it: hooks only run their
// handlers there, and `hook_client_events` takes a `MetamodApi`, which is
// confined to it.
unsafe impl Sync for ClientRoute {}

#[derive(Clone, Copy)]
struct RoutedClients {
	/// The hooks of `ClientPutInServer`, `ClientActive`, and before and after
	/// `ClientDisconnect`, for the callbacks there are.
	hooks: [Option<HookId>; 4],
	binding: ServerBinding,
	events: ClientEvents,
}

impl MetamodApi<'_> {
	/// Passes the game's notifications about each client's player to
	/// `events`: after the game handled a player put in the server or entering
	/// the game, and before and after it lets one leave.
	///
	/// This hooks `IServerGameClients::ClientPutInServer` and `ClientActive`
	/// after the call, and `ClientDisconnect` before and after it, for each
	/// callback `events` has. A hook runs even if another plugin's hook
	/// superseded the call. The hooks stop calling back while the plugin is
	/// paused and when it unloads, and Metamod removes them after unloading the
	/// plugin. Install them while loading. Under Metamod 2.0, when a function is
	/// already detoured, such as by another plugin, KHook adds the hook from a
	/// worker thread, so it may miss the next few calls (see [`crate::hook`]).
	pub fn hook_client_events(
		self,
		clients: ServerGameClients<'_>,
		binding: ServerBinding,
		events: ClientEvents,
	) -> Result<(), HookError> {
		if CLIENTS.installed(self) {
			return Err(HookError::AlreadyInstalled);
		}

		let clients = NonNull::new(clients.as_ptr()).ok_or(HookError::InvalidArgument)?;
		let mut hooks = [None; 4];

		let hooked = (|| -> Result<(), HookError> {
			if events.put_in_server.is_some() {
				// SAFETY: A `MetamodApi` only exists during a callback, on the main
				// thread. `clients` is the game's interface, which outlives the
				// plugin, and has `ClientPutInServer` at the slot.
				hooks[0] = Some(unsafe {
					self.add_hook(
						CLIENT_PUT_IN_SERVER,
						HookTarget::instance(clients),
						HookTiming::Post,
						&CLIENTS,
					)
				}?);
			}

			if events.active.is_some() {
				// SAFETY: As above, with `ClientActive` at its slot.
				hooks[1] = Some(unsafe {
					self.add_hook(
						CLIENT_ACTIVE,
						HookTarget::instance(clients),
						HookTiming::Post,
						&CLIENTS,
					)
				}?);
			}

			for (slot, timing, wanted) in [
				(2, HookTiming::Pre, events.disconnecting.is_some()),
				(3, HookTiming::Post, events.disconnected.is_some()),
			] {
				if wanted {
					// SAFETY: As above, with `ClientDisconnect` at its slot.
					hooks[slot] = Some(unsafe {
						self.add_hook(
							CLIENT_DISCONNECT,
							HookTarget::instance(clients),
							timing,
							&CLIENTS,
						)
					}?);
				}
			}

			Ok(())
		})();

		if let Err(error) = hooked {
			for hook in hooks.into_iter().flatten() {
				self.remove_hook(hook);
			}

			return Err(error);
		}

		CLIENTS.0.set(Some(RoutedClients {
			hooks,
			binding,
			events,
		}));

		Ok(())
	}
}

/// Runs `callback` with a server for the current call from the engine, and the
/// edict `edict` points to, if any.
///
/// # Safety
///
/// The call must come from a hook of the engine's call of an
/// `IServerGameClients` method, on the main thread, with the edict it passed.
unsafe fn dispatch(binding: ServerBinding, callback: ClientFn, edict: *mut sys::edict_t) {
	let Some(edict) = NonNull::new(edict) else {
		return;
	};

	let scope = ();

	// SAFETY: As the caller promises, this runs during a single call from the
	// engine, on the main thread.
	let server = unsafe { binding.server(&scope) };

	// SAFETY: The engine passes a slot of its edict table.
	let edict = unsafe { Edict::from_live(server, edict) };

	callback(server, edict);
}
