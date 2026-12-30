//! What SourceTV's spectators send the server, and what SourceTV streams to
//! them.
//!
//! SourceTV runs a server of its own beside the game server
//! ([`HltvDirector::server`]), whose clients are SourceTV's spectators. The
//! hooks of the game server's clients cover neither, so a Metamod plugin hooks
//! SourceTV's own classes.
//!
//! # Spectators' commands
//!
//! A console command a spectator sends, chat included, never reaches the
//! game: SourceTV runs the few it knows, such as `say`, which shows the
//! spectator's chat to the other spectators alone, and ignores the rest. The
//! plugin hooks `IClient::ExecuteStringCommand` on the spectators' class,
//! which [`spectator_hook_target`] finds, and passes each call to
//! [`route_command`], whose callback may take the command over.
//!
//! # The events SourceTV streams
//!
//! SourceTV listens to the game's events as each client does, and writes
//! those its `hltvevents.res` lists to its stream, which the spectators see
//! `tv_delay` seconds later. The plugin hooks
//! `IGameEventListener2::FireGameEvent` on SourceTV's server, which
//! [`event_hook_target`] finds, and passes each call to [`route_event`], whose
//! callback may keep the event out of the stream. Events for a player's client
//! go through [`events`](super::events) instead.
//!
//! [`HltvDirector::server`]: crate::interfaces::HltvDirector::server
//! [`spectator_hook_target`]: super::files::spectator_hook_target

#[cfg(test)]
#[path = "../tests/net/source_tv.rs"]
mod tests;

use crate::interfaces::game_event::GameEvent;
use crate::interfaces::game_server::GameClient;
use crate::net::events::Delivery;
use crate::net::incoming::{HookTargetError, Verdict};
use crate::server::{Server, ServerBinding};
use sdk_raw::net::source_tv as raw;
use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

impl From<raw::ServerLayoutError> for HookTargetError {
	fn from(_: raw::ServerLayoutError) -> Self {
		Self::UnexpectedLayout
	}
}

/// Finds SourceTV's server as the listener of the events it streams, to hook,
/// after checking its class and bases through the engine's run-time type
/// information.
///
/// This fails with [`HookTargetError::NotReady`] while SourceTV does not run.
/// The server's class lasts as long as the engine.
pub fn event_hook_target(
	server: Server<'_>,
) -> Result<NonNull<sys::IGameEventListener2>, HookTargetError> {
	let director = server.hltv_director()?;

	// SAFETY: None of SourceTV's clients is used here.
	let hltv = unsafe { director.server() }.ok_or(HookTargetError::NotReady)?;
	let hltv = NonNull::new(hltv.as_ptr()).ok_or(HookTargetError::NotReady)?;

	// SAFETY: The director holds SourceTV's live server, which the engine built
	// with run-time type information. The engine's module stays loaded during
	// the server's callback.
	Ok(unsafe { raw::listener_of_server(hltv) }?)
}

/// Passes a console command one of SourceTV's spectators sent to `callback`,
/// returning what it decided: [`Verdict::Block`] takes the command over, so
/// that SourceTV must not run it.
///
/// The spectator is a client of SourceTV's own server, which numbers its user
/// IDs and slots apart from the game server's, so what looks up the game
/// server's players by them finds another client, or none. The engine does not
/// check who a spectator is as it does a player, so neither its name nor its
/// [`network_id`](GameClient::network_id) proves anything.
///
/// # Safety
///
/// Call it from a hook on `ExecuteStringCommand` of the vtable
/// [`spectator_hook_target`](super::files::spectator_hook_target) found,
/// before the method runs, on the server's main thread: `this` is the client
/// the engine called, and `command` its argument. Panics are caught, and let
/// SourceTV run the command.
pub unsafe fn route_command(
	binding: &ServerBinding,
	this: NonNull<sys::IClient>,
	command: NonNull<c_char>,
	callback: impl for<'s> FnOnce(Server<'s>, GameClient<'s>, &CStr) -> Verdict,
) -> Verdict {
	let scope = ();

	// SAFETY: The hook runs during the engine's call into the client, on the
	// main thread.
	let server = unsafe { binding.server(&scope) };

	// SAFETY: SourceTV keeps its clients while it runs their commands.
	let client = unsafe { GameClient::from_raw(this) };

	// SAFETY: The engine passes the command as a NUL-terminated string, which
	// lasts for the call.
	let command = unsafe { CStr::from_ptr(command.as_ptr()) };

	catch_unwind(AssertUnwindSafe(|| callback(server, client, command))).unwrap_or_default()
}

/// Passes an event SourceTV is about to write to its stream to `callback`,
/// returning what it decided.
///
/// # Safety
///
/// Call it from a hook on `FireGameEvent` of the vtable [`event_hook_target`]
/// found, before the method runs, on the server's main thread, with its
/// argument. Panics are caught, and deliver the event.
pub unsafe fn route_event(
	binding: &ServerBinding,
	event: NonNull<sys::IGameEvent>,
	callback: impl for<'s> FnOnce(Server<'s>, GameEvent<'s>) -> Delivery,
) -> Delivery {
	let scope = ();

	// SAFETY: The hook runs during the engine's call into SourceTV's server, on
	// the main thread.
	let server = unsafe { binding.server(&scope) };

	// SAFETY: The manager keeps the event it fires until each of its listeners
	// has had it.
	let event = unsafe { GameEvent::from_raw(event) };

	catch_unwind(AssertUnwindSafe(|| callback(server, event))).unwrap_or_default()
}
