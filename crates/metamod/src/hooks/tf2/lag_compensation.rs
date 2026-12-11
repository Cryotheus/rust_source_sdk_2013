//! TF2 lag compensation hooks: a call as the game starts compensating for a
//! player's latency, with the tick that player saw the others at, and another
//! as it finishes.
//!
//! [`MetamodApi::hook_lag_compensation`] runs a callback after the game's
//! `StartLagCompensation` and before its `FinishLagCompensation`, through the
//! `ILagCompensationManager` vtable of its one manager, which
//! [`source_sdk_2013::raw::tf2::lag_compensation`] describes. Between the two,
//! the game runs the player's attack, its guns' bullets or its melee swing,
//! with the other players moved back to where the player saw them. The game
//! compensates only players, so a plugin with entities of its own that players
//! shoot, as NPCs, can move them back too in the first call, and forward again
//! in the second.
//!
//! The callback is told of a start only once the game decided to compensate
//! for the player: not for a player who turned it off (`cl_lagcompensation
//! 0`), a bot or an observer, on a server of one player slot, or with
//! `sv_unlag 0`. Each start it is told of is followed by a finish for the same
//! player, unless the game never finishes it. As with other Metamod hooks, the
//! callback stops running while the plugin is paused.

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::entities::Entity;
use source_sdk_2013::math::QAngle;
use source_sdk_2013::net::Flow;

use source_sdk_2013::raw::tf2::lag_compensation::{
	FINISH_LAG_COMPENSATION_SLOT, FinishLagCompensationFn as FinishLagCompensation,
	IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT, IsCurrentlyDoingLagCompensationFn,
	LagCompensationManager, START_LAG_COMPENSATION_SLOT,
	StartLagCompensationFn as StartLagCompensation, target_tick,
};

use source_sdk_2013::sys::CBasePlayer;
use source_sdk_2013::{Game, Server, ServerBinding};
use std::cell::Cell;
use std::ffi::c_int;

/// A callback-scoped server and what the game's lag compensation does. A panic
/// is contained by the hook dispatcher.
pub type LagCompensationFn = for<'s> fn(Server<'s>, LagCompensation<'s>);

/// `FinishLagCompensation` in the interface's vtable.
const FINISH: VirtualFunction<FinishLagCompensation> =
	VirtualFunction::new(FINISH_LAG_COMPENSATION_SLOT);

/// `StartLagCompensation` in the interface's vtable.
const START: VirtualFunction<StartLagCompensation> =
	VirtualFunction::new(START_LAG_COMPENSATION_SLOT);

static ROUTE: LagCompensationRoute = LagCompensationRoute {
	state: Cell::new(None),
	compensating: Cell::new(None),
};

/// What the game's lag compensation does, as the callback of
/// [`MetamodApi::hook_lag_compensation`] is told.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LagCompensation<'s> {
	/// It moved the other players back to where `player` saw them, at
	/// `target_tick`, as
	/// [`target_tick`](source_sdk_2013::raw::tf2::lag_compensation::target_tick)
	/// works it out, and will run their attack, looking along `view_angles`,
	/// their command's (`viewangles`), as the game culls the players it moves
	/// by them.
	Started {
		player: Entity<'s>,
		target_tick: c_int,
		view_angles: QAngle,
	},

	/// It is about to move the other players forward again, done with
	/// `player`'s attack.
	Finished { player: Entity<'s> },
}

/// Why lag compensation hooks could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum LagCompensationHookError {
	/// The server does not run TF2.
	#[error("the server does not run Team Fortress 2")]
	UnsupportedGame,

	/// The game's lag compensation manager was not found.
	#[error("the game's lag compensation manager could not be found")]
	Unresolved,

	/// Metamod refused a hook. [`HookError::AlreadyInstalled`] means they are
	/// installed, which callers installing more than once can ignore.
	#[error(transparent)]
	Hook(#[from] HookError),
}

/// The hooks [`MetamodApi::hook_lag_compensation`] installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LagCompensationHooks {
	/// The hook after `StartLagCompensation`.
	pub start: HookId,

	/// The hook before `FinishLagCompensation`.
	pub finish: HookId,
}

struct LagCompensationRoute {
	state: Cell<Option<Routed>>,
	/// The player the callback was last told the game started compensating
	/// for, until it is told the game finished.
	compensating: Cell<Option<*mut CBasePlayer>>,
}

impl Handler<FinishLagCompensation> for LagCompensationRoute {
	fn call(&self, call: &HookCall<'_, FinishLagCompensation>) -> HookAction<()> {
		let Some(route) = self.state.get() else {
			return HookAction::Ignore;
		};

		let (player,) = call.args();

		// Only the player the callback was told of, whose start it acted on.
		if player.is_null() || self.compensating.get() != Some(player) {
			return HookAction::Ignore;
		}

		self.compensating.set(None);

		let scope = ();

		// SAFETY: As for the start's hook.
		let server = unsafe { route.binding.server(&scope) };

		if let Some(entity) = find_player(server, player) {
			(route.callback)(server, LagCompensation::Finished { player: entity });
		}

		HookAction::Ignore
	}
}

impl Handler<StartLagCompensation> for LagCompensationRoute {
	fn call(&self, call: &HookCall<'_, StartLagCompensation>) -> HookAction<()> {
		let Some(route) = self.state.get() else {
			return HookAction::Ignore;
		};

		let (player, command) = call.args();
		let this = call.this();

		if player.is_null() || command.is_null() || this.is_null() {
			return HookAction::Ignore;
		}

		// SAFETY: The game calls the method on its manager's interface, whose
		// vtable holds `IsCurrentlyDoingLagCompensation` at its slot, a const
		// getter of a flag the method just set or left.
		let compensating = unsafe {
			let table = this
				.cast::<*const IsCurrentlyDoingLagCompensationFn>()
				.read();
			let getter = table.add(IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT).read();

			getter(this.cast_const())
		};

		if !compensating {
			return HookAction::Ignore;
		}

		let scope = ();

		// SAFETY: The hook dispatcher runs on the main thread during one live
		// engine invocation. Binding was supplied during plugin integration.
		let server = unsafe { route.binding.server(&scope) };

		let Some(entity) = find_player(server, player) else {
			return HookAction::Ignore;
		};

		// SAFETY: The game passes the command it runs, which it keeps live and
		// unchanged through the call.
		let (command_tick, view_angles) = unsafe { ((*command).tick_count, (*command).viewangles) };

		let Some(target_tick) = target(server, entity, command_tick) else {
			return HookAction::Ignore;
		};

		self.compensating.set(Some(player));
		(route.callback)(
			server,
			LagCompensation::Started {
				player: entity,
				target_tick,
				view_angles: view_angles.into(),
			},
		);
		HookAction::Ignore
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread. Cell borrows are never held over calls.
unsafe impl Sync for LagCompensationRoute {}

#[derive(Clone, Copy)]
struct Routed {
	binding: ServerBinding,
	callback: LagCompensationFn,
	hooks: LagCompensationHooks,
}

impl MetamodApi<'_> {
	/// Runs `callback` after each time the game starts compensating for a
	/// player's latency, and before it finishes; see the [module
	/// documentation](crate::hooks::tf2::lag_compensation).
	///
	/// Finds the game's lag compensation manager in the game server module of
	/// `server`, which `binding` must describe. Installing again while the
	/// hooks are installed returns [`HookError::AlreadyInstalled`]. The
	/// callback runs for every attack of every player, so it should be cheap,
	/// and must not delete entities immediately, as [`Server::new`] requires.
	/// Whatever it moves as the game starts, it must put back as it finishes,
	/// before the game's own `FinishLagCompensation` moves the players forward.
	///
	/// With Metamod 2.0, KHook can queue the hooks' activation on its worker,
	/// so returned IDs mean registration was accepted, not that the next
	/// attack will be seen; it can see a finish without its start, which is
	/// ignored.
	pub fn hook_lag_compensation(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: LagCompensationFn,
	) -> Result<LagCompensationHooks, LagCompensationHookError> {
		if ROUTE.state.get().is_some_and(|state| {
			self.has_hook(state.hooks.start) || self.has_hook(state.hooks.finish)
		}) {
			return Err(HookError::AlreadyInstalled.into());
		}

		if server.game() != Game::TeamFortress2 {
			return Err(LagCompensationHookError::UnsupportedGame);
		}

		// SAFETY: `Server::new` guarantees that the game server module, whose
		// factory this is, stays loaded through the callback, and Source never
		// unloads it while plugins are loaded.
		let manager =
			unsafe { LagCompensationManager::cached(server.game_server_factory().as_raw()) }
				.map_err(|_| LagCompensationHookError::Unresolved)?;
		let table = manager.vtable();

		// SAFETY: The table is the manager's `ILagCompensationManager` vtable,
		// which holds its methods at their slots, in the game module, which stays
		// loaded until Metamod unloads the plugin.
		let start =
			unsafe { self.add_hook(START, HookTarget::vtable(table), HookTiming::Post, &ROUTE) }?;

		// SAFETY: As for the start's hook.
		let finish = match unsafe {
			self.add_hook(FINISH, HookTarget::vtable(table), HookTiming::Pre, &ROUTE)
		} {
			Ok(finish) => finish,

			Err(error) => {
				self.remove_hook(start);
				return Err(error.into());
			}
		};

		let hooks = LagCompensationHooks { start, finish };

		ROUTE.compensating.set(None);
		ROUTE.state.set(Some(Routed {
			binding,
			callback,
			hooks,
		}));
		Ok(hooks)
	}
}

/// The player at `player`, found by address among the server's players.
fn find_player<'s>(server: Server<'s>, player: *mut CBasePlayer) -> Option<Entity<'s>> {
	let tools = server.server_tools().ok()?;
	let max_clients = server
		.player_info_manager()
		.ok()?
		.global_vars()
		.map_or(0, |globals| globals.max_clients());

	(1..=max_clients)
		.filter_map(|index| tools.entity_by_index(index))
		.find(|entity| entity.as_ptr().cast() == player)
}

/// The tick the game takes `player` to have seen the others at, for their
/// command made at `command_tick`, from what `StartLagCompensation` reads.
fn target(server: Server<'_>, player: Entity<'_>, command_tick: c_int) -> Option<c_int> {
	let globals = server.player_info_manager().ok()?.global_vars()?;
	let latency = player
		.edict()
		.and_then(|edict| server.valve_engine().ok()?.net_channel(edict))
		.map_or(0.0, |channel| channel.latency(Flow::Outgoing));
	let lerp_time = player.data_field::<f32>(c"m_fLerpTime").ok()?;
	let max_unlag = server
		.cvar()
		.ok()?
		.find_var(c"sv_maxunlag")
		.map_or(1.0, |variable| variable.float());

	Some(target_tick(
		globals.tick_count(),
		globals.interval_per_tick(),
		command_tick,
		latency,
		lerp_time,
		max_unlag,
	))
}
