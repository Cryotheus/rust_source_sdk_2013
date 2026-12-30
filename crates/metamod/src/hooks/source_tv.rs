//! Hooks on the console commands SourceTV's spectators send, and on the game
//! events SourceTV streams to them.
//!
//! SourceTV's spectators are clients of SourceTV's own server, which neither
//! the hooks of clients' messages ([`server`](crate::hooks::server)) nor those
//! of the events sent to clients ([`delivery`](crate::hooks::delivery)) cover.
//! [`source_tv`] says what each hook sees, and what
//! a callback may decide.
//!
//! # When to install
//!
//! The hook of events needs SourceTV's server, and the hook of commands one of
//! its client objects, which it creates as spectators first connect, so
//! installing fails with [`HookTargetError::NotReady`] while SourceTV does not
//! run, and, for the commands, until someone has watched it. Try again, such
//! as each frame, until it succeeds. Both classes last as long as the engine.
//! The hooks stop calling back while the plugin is paused and when it unloads,
//! and Metamod removes them after unloading the plugin.
//!
//! [`source_tv`]: source_sdk_2013::net::source_tv

#[cfg(test)]
#[path = "../tests/hooks/source_tv.rs"]
mod tests;

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::interfaces::GameClient;
use source_sdk_2013::interfaces::game_event::GameEvent;
use source_sdk_2013::net::events::Delivery;
use source_sdk_2013::net::files::spectator_hook_target;
use source_sdk_2013::net::incoming::{HookTargetError, Verdict};
use source_sdk_2013::net::source_tv::{event_hook_target, route_command, route_event};

use source_sdk_2013::raw::interfaces::game_event::{
	FIRE_GAME_EVENT_SLOT, FireGameEventFn as FireGameEvent,
};

use source_sdk_2013::raw::net::source_tv::{
	EXECUTE_STRING_COMMAND_SLOT, ExecuteStringCommandFn as ExecuteStringCommand,
};

use source_sdk_2013::{Server, ServerBinding, sys};
use std::cell::Cell;
use std::ffi::CStr;
use std::ptr::NonNull;

/// Decides whether SourceTV runs a command one of its spectators sent:
/// [`Verdict::Block`] takes it over. A panic is caught, and lets SourceTV run
/// it.
pub type SpectatorCommandFn = for<'s> fn(Server<'s>, GameClient<'s>, &CStr) -> Verdict;

/// Decides whether SourceTV streams an event. A panic is caught, and streams
/// it.
pub type StreamedEventFn = for<'s> fn(Server<'s>, GameEvent<'s>) -> Delivery;

/// `IClient::ExecuteStringCommand`.
const EXECUTE_STRING_COMMAND: VirtualFunction<ExecuteStringCommand> =
	VirtualFunction::new(EXECUTE_STRING_COMMAND_SLOT);

/// `IGameEventListener2::FireGameEvent`.
const FIRE_GAME_EVENT: VirtualFunction<FireGameEvent> = VirtualFunction::new(FIRE_GAME_EVENT_SLOT);

static COMMANDS: CommandRoute = CommandRoute(Cell::new(None));
static EVENTS: EventRoute = EventRoute(Cell::new(None));

/// Why a hook on SourceTV could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum SourceTvHookError {
	/// SourceTV's server or spectators could not be found, or are not laid out
	/// as the hook expects. [`HookTargetError::NotReady`] means they do not
	/// exist yet; see the
	/// [module documentation](crate::hooks::source_tv#when-to-install).
	#[error(transparent)]
	Target(#[from] HookTargetError),

	/// Metamod refused the hook. [`HookError::AlreadyInstalled`] means the class
	/// is already hooked, which callers installing on every level start can
	/// ignore.
	#[error(transparent)]
	Hook(#[from] HookError),
}

/// The callback the hook of spectators' commands runs, with the hook.
struct CommandRoute(Cell<Option<Routed<SpectatorCommandFn>>>);

impl Handler<ExecuteStringCommand> for CommandRoute {
	fn call(&self, call: &HookCall<'_, ExecuteStringCommand>) -> HookAction<bool> {
		// An earlier hook, such as another plugin's, took it over.
		if call.superseded() == Some(true) {
			return HookAction::Ignore;
		}

		let (command,) = call.args();

		let (Some(routed), Some(client), Some(command)) = (
			self.0.get(),
			NonNull::new(call.this()),
			NonNull::new(command.cast_mut()),
		) else {
			return HookAction::Ignore;
		};

		// SAFETY: The hook runs before `ExecuteStringCommand` of the vtable
		// `spectator_hook_target` found, the spectators', on the main thread,
		// with the engine's client and command. Panics are caught inside.
		match unsafe { route_command(&routed.binding, client, command, routed.callback) } {
			Verdict::Continue => HookAction::Ignore,
			Verdict::Block => HookAction::Supersede(true),
		}
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread.
unsafe impl Sync for CommandRoute {}

/// The callback the hook of streamed events runs, with the hook.
struct EventRoute(Cell<Option<Routed<StreamedEventFn>>>);

impl Handler<FireGameEvent> for EventRoute {
	fn call(&self, call: &HookCall<'_, FireGameEvent>) -> HookAction<()> {
		// An earlier hook, such as another plugin's, withheld it.
		if call.superseded() == Some(true) {
			return HookAction::Ignore;
		}

		let (event,) = call.args();

		let (Some(routed), Some(event)) = (self.0.get(), NonNull::new(event)) else {
			return HookAction::Ignore;
		};

		// SAFETY: The hook runs before `FireGameEvent` of the vtable
		// `event_hook_target` found, SourceTV's server's, on the main thread,
		// with the engine's event. Panics are caught inside.
		match unsafe { route_event(&routed.binding, event, routed.callback) } {
			Delivery::Deliver => HookAction::Ignore,
			Delivery::Withhold => HookAction::Supersede(()),
		}
	}
}

// SAFETY: As for `CommandRoute`.
unsafe impl Sync for EventRoute {}

#[derive(Clone, Copy)]
struct Routed<F> {
	binding: ServerBinding,
	callback: F,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Runs `callback` before SourceTV runs each console command one of its
	/// spectators sent, chat included, which may take the command over; see the
	/// [module documentation](crate::hooks::source_tv).
	///
	/// This hooks `IClient::ExecuteStringCommand` before the call, on the class
	/// of SourceTV's spectators, which [`spectator_hook_target`] finds and
	/// checks. It fails with [`HookTargetError::NotReady`] while SourceTV does
	/// not run and until someone has watched it. Installing again while the hook
	/// is installed returns [`HookError::AlreadyInstalled`].
	pub fn hook_spectator_commands(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: SpectatorCommandFn,
	) -> Result<(), SourceTvHookError> {
		if installed(self, &COMMANDS.0) {
			return Err(HookError::AlreadyInstalled.into());
		}

		let client = spectator_hook_target(server)?;

		// SAFETY: `spectator_hook_target` checked that the client is one of
		// SourceTV's spectators, whose class lasts as long as the engine.
		Ok(unsafe { self.install_spectator_commands(client, binding, callback) }?)
	}

	/// Runs `callback` before SourceTV writes each game event to its stream,
	/// which decides whether it does; see the
	/// [module documentation](crate::hooks::source_tv).
	///
	/// This hooks `IGameEventListener2::FireGameEvent` before the call, on
	/// SourceTV's server, which [`event_hook_target`] finds and checks. It fails
	/// with [`HookTargetError::NotReady`] while SourceTV does not run. Installing
	/// again while the hook is installed returns
	/// [`HookError::AlreadyInstalled`].
	pub fn hook_streamed_events(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: StreamedEventFn,
	) -> Result<(), SourceTvHookError> {
		if installed(self, &EVENTS.0) {
			return Err(HookError::AlreadyInstalled.into());
		}

		let listener = event_hook_target(server)?;

		// SAFETY: `event_hook_target` checked that the listener is SourceTV's
		// server, whose class lasts as long as the engine.
		Ok(unsafe { self.install_streamed_events(listener, binding, callback) }?)
	}

	/// Hooks `ExecuteStringCommand` on the class of `client`.
	///
	/// # Safety
	///
	/// `client` must be the `IClient` base of a live client of the engine's,
	/// which [`confirm_spectator`] accepted, and its vtable must hold a function
	/// of the signature [`ExecuteStringCommand`] at
	/// [`EXECUTE_STRING_COMMAND_SLOT`], until Metamod unloads the plugin.
	///
	/// [`confirm_spectator`]: source_sdk_2013::raw::net::files::confirm_spectator
	unsafe fn install_spectator_commands(
		self,
		client: NonNull<sys::IClient>,
		binding: ServerBinding,
		callback: SpectatorCommandFn,
	) -> Result<(), HookError> {
		if installed(self, &COMMANDS.0) {
			return Err(HookError::AlreadyInstalled);
		}

		// SAFETY: As the caller promises; a `MetamodApi` only exists on the main
		// thread.
		let hook = unsafe {
			self.add_hook(
				EXECUTE_STRING_COMMAND,
				HookTarget::class_of(client),
				HookTiming::Pre,
				&COMMANDS,
			)
		}?;

		COMMANDS.0.set(Some(Routed {
			binding,
			callback,
			hook,
		}));
		Ok(())
	}

	/// Hooks `FireGameEvent` on the class of `listener`.
	///
	/// # Safety
	///
	/// `listener` must be the `IGameEventListener2` base of SourceTV's live
	/// server, which [`listener_of_server`] returned, and its vtable must hold a
	/// function of the signature [`FireGameEvent`] at [`FIRE_GAME_EVENT_SLOT`],
	/// until Metamod unloads the plugin.
	///
	/// [`listener_of_server`]: source_sdk_2013::raw::net::source_tv::listener_of_server
	unsafe fn install_streamed_events(
		self,
		listener: NonNull<sys::IGameEventListener2>,
		binding: ServerBinding,
		callback: StreamedEventFn,
	) -> Result<(), HookError> {
		if installed(self, &EVENTS.0) {
			return Err(HookError::AlreadyInstalled);
		}

		// SAFETY: As the caller promises; a `MetamodApi` only exists on the main
		// thread.
		let hook = unsafe {
			self.add_hook(
				FIRE_GAME_EVENT,
				HookTarget::class_of(listener),
				HookTiming::Pre,
				&EVENTS,
			)
		}?;

		EVENTS.0.set(Some(Routed {
			binding,
			callback,
			hook,
		}));
		Ok(())
	}
}

/// Whether the hook of `route` is installed, for this load of the plugin.
fn installed<F: Copy>(api: MetamodApi<'_>, route: &Cell<Option<Routed<F>>>) -> bool {
	route.get().is_some_and(|routed| api.has_hook(routed.hook))
}
