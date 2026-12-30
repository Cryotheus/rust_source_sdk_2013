//! Hand-written layout of SourceTV's own server and of the commands its
//! spectators send it.
//!
//! SourceTV's server is the engine's `CHLTVServer`, which listens to the
//! game's events and streams them to its spectators. Its
//! `IGameEventListener2` base starts the object, with its `IServer` base
//! right after it, as the engine's clients have theirs, and
//! [`listener_of_server`] confirms that through the server's run-time type
//! information. Its spectators are `CHLTVClient`s, which
//! [`confirm_spectator`](super::files::confirm_spectator) checks, and which
//! the engine passes each command they send through
//! `IClient::ExecuteStringCommand`, an [`ExecuteStringCommandFn`].

#[cfg(test)]
#[path = "../tests/net/source_tv.rs"]
mod tests;

use crate::util::rtti;
use crate::vtable_slot;
use std::ffi::c_char;
use std::ptr::NonNull;

/// `bool IClient::ExecuteStringCommand(const char *s)`, which runs a console
/// command a client sent, and returns whether anything handled it.
#[doc(alias("ExecuteStringCommand"))]
pub type ExecuteStringCommandFn =
	unsafe extern "C" fn(this: *mut sys::IClient, command: *const c_char) -> bool;

const _: fn(&sys::IClient__bindgen_vtable) -> ExecuteStringCommandFn =
	|vtable| vtable.IClient_ExecuteStringCommand;

/// The vtable slot of `IClient::ExecuteStringCommand`.
#[doc(alias("ExecuteStringCommand"))]
pub const EXECUTE_STRING_COMMAND_SLOT: usize =
	vtable_slot!(sys::IClient__bindgen_vtable, IClient_ExecuteStringCommand);

/// The class of SourceTV's own server.
#[doc(alias("CHLTVServer"))]
const SOURCE_TV: &str = "CHLTVServer";

/// Where a `CHLTVServer`'s `IServer` base lies: after its
/// `IGameEventListener2` base, which is only a vtable pointer.
const SERVER_OFFSET: usize = size_of::<sys::IGameEventListener2>();

/// SourceTV's server is not laid out as this module expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("SourceTV's server is not laid out as expected")]
pub struct ServerLayoutError;

/// Finds the `IGameEventListener2` base of SourceTV's server, which the game
/// event manager passes the events SourceTV streams, after checking through
/// run-time type information that the server is a `CHLTVServer`, with its
/// bases where this module expects.
///
/// # Safety
///
/// `server` must point to the `IServer` base of a live server the engine
/// made, a polymorphic subobject whose vtable the engine's module emitted with
/// run-time type information, and which stays loaded for the call.
#[doc(alias("CHLTVServer"))]
pub unsafe fn listener_of_server(
	server: NonNull<sys::IServer>,
) -> Result<NonNull<sys::IGameEventListener2>, ServerLayoutError> {
	let server = server.as_ptr().cast_const();

	// SAFETY: As the caller promises.
	let server_offset = unsafe { rtti::subobject_offset(server.cast(), SOURCE_TV) };

	if server_offset.and_then(|offset| usize::try_from(offset).ok()) != Some(SERVER_OFFSET) {
		return Err(ServerLayoutError);
	}

	// SAFETY: The complete object is a `CHLTVServer`, confirmed above with its
	// `IServer` base at `SERVER_OFFSET`, so this is the start of the object,
	// where a polymorphic class has a vtable pointer.
	let listener = unsafe { server.byte_sub(SERVER_OFFSET) };

	// SAFETY: As above. `CHLTVServer` declares `IGameEventListener2`, a
	// polymorphic base of one vtable pointer, first; this run-time type read
	// confirms that the object starts with a base before it is relied on.
	let listener_offset = unsafe { rtti::subobject_offset(listener.cast(), SOURCE_TV) };

	if listener_offset != Some(0) {
		return Err(ServerLayoutError);
	}

	NonNull::new(listener.cast::<sys::IGameEventListener2>().cast_mut()).ok_or(ServerLayoutError)
}
