//! Files the server's clients send it, or refuse to send.
//!
//! [`NetChannel::request_file`] asks a client's game for one of its files.
//! The game answers through the channel. It sends the file, which the engine
//! writes under the server's `download` search path and then reports to the
//! client's object, through `INetChannelHandler::FileReceived`. Or it
//! refuses, for a file it lacks and while its `cl_allowupload` is off, which
//! the engine reports through `FileDenied`. A Metamod plugin hooks both
//! methods on the clients' class, which [`hook_target`] finds and checks,
//! and passes each call to [`route_file`], whose callback gets the answer
//! with its client.
//!
//! # What a client can make up
//!
//! An answer's path and request number are the client's own words. A
//! modified game can send a file nobody asked for, name any request, and
//! refuse requests never made, and the engine itself reports a refusal when
//! a client asks the server for a file of a path it does not transfer. So
//! match each answer against a request made of that client before acting on
//! it. Of a received file the engine has only checked the path and that the
//! `download` path held no file of that path: its contents are whatever the
//! client sent.
//!
//! # Answers that never come
//!
//! A request can go unanswered. A client's game says nothing about a path
//! its own rules keep from transfers. The server's engine drops a file it
//! was sent, with a console message alone, while `sv_allowupload` is off and
//! when the `download` path already holds a file of that path, so a
//! received file is in the way of the next until something deletes it.
//!
//! # SourceTV's spectators
//!
//! SourceTV runs a server of its own beside the game server, whose clients,
//! SourceTV's spectators, are of another class with a vtable of its own,
//! which [`spectator_hook_target`] finds. Their channels write the files they
//! send into the same `download` path, under the same `sv_allowupload`.
//! SourceTV itself asks its spectators for no file.
//!
//! [`NetChannel::request_file`]: crate::net::NetChannel::request_file

#[cfg(test)]
#[path = "../tests/net/files.rs"]
mod tests;

use crate::interfaces::game_server::GameClient;
use crate::net::incoming::HookTargetError;
use crate::server::{Server, ServerBinding};
use sdk_raw::net::files as raw;
use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

/// A client's answer about a file, as [`route_file`] passes it on.
#[derive(Debug, Clone, Copy)]
pub struct ClientFile<'a, 's> {
	/// What the client did.
	pub answer: FileAnswer,

	/// The client whose channel got the answer. One of SourceTV's spectators
	/// ([`spectator`](Self::spectator)) is a client of SourceTV's server, which
	/// numbers its user IDs and slots apart from the game server's, so what looks
	/// up the game server's players by them, such as [`GameClient::kick`] and
	/// [`GameClient::entity_index`], finds another client there, or none.
	pub client: GameClient<'s>,

	/// The file's path as the client gave it. The engine wrote a received file
	/// under the server's `download` search path, where its filesystem may spell
	/// the path with forward slashes, and in lower case where file names tell case
	/// apart.
	pub path: &'a CStr,

	/// The number of the request the client says it answers, which
	/// [`NetChannel::request_file`](crate::net::NetChannel::request_file)
	/// returned if the server made it.
	pub request: u32,

	/// Whether the client is one of SourceTV's spectators, a client of
	/// SourceTV's own server ([`spectator_hook_target`]), rather than of the
	/// game server. SourceTV's server counts its clients' user IDs apart from
	/// the game server's, so a spectator can have a player's.
	pub spectator: bool,
}

/// What a client did about a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileAnswer {
	/// The client refused to send the file.
	#[doc(alias("FileDenied"))]
	Denied,

	/// The client sent the file, which the engine wrote under the server's
	/// `download` search path.
	#[doc(alias("FileReceived"))]
	Received,
}

/// Finds one of the engine's clients to hook, after checking its class and
/// place through the engine's run-time type information. Every client shares
/// its vtable.
pub fn hook_target(server: Server<'_>) -> Result<NonNull<sys::IClient>, HookTargetError> {
	let client = server
		.valve_engine()?
		.game_server()
		.ok_or(HookTargetError::NoServer)?
		.client(0)
		.ok_or(HookTargetError::NotReady)?;

	let client = NonNull::new(client.as_ptr()).ok_or(HookTargetError::NotReady)?;

	// SAFETY: The client is one of the engine's live clients, which the engine
	// built with run-time type information. The engine's module stays loaded
	// during the server's callback.
	unsafe { raw::confirm_client(client) }?;
	Ok(client)
}

/// Passes a client's answer about a file to `callback`.
///
/// # Safety
///
/// Call it from a hook on `FileReceived` or `FileDenied` of the vtable
/// [`hook_target`] found, with `spectator` false, or of the one
/// [`spectator_hook_target`] found, with `spectator` true, on the server's
/// main thread: `this` is the client the engine called, `path` and `request`
/// are the call's arguments, and `answer` names the method. Panics are
/// caught.
pub unsafe fn route_file(
	binding: &ServerBinding,
	this: NonNull<sys::IClient>,
	path: NonNull<c_char>,
	request: u32,
	answer: FileAnswer,
	spectator: bool,
	callback: impl for<'a, 's> FnOnce(Server<'s>, ClientFile<'a, 's>),
) {
	let scope = ();

	// SAFETY: The hook runs during the engine's call into the client, on the
	// main thread.
	let server = unsafe { binding.server(&scope) };

	// SAFETY: The engine keeps its clients while it reads their channels.
	let client = unsafe { GameClient::from_raw(this) };

	// SAFETY: The engine passes the path as a NUL-terminated string, which
	// lasts for the call.
	let path = unsafe { CStr::from_ptr(path.as_ptr()) };

	let file = ClientFile {
		answer,
		client,
		path,
		request,
		spectator,
	};

	let _ = catch_unwind(AssertUnwindSafe(|| callback(server, file)));
}

/// Finds one of SourceTV's spectators to hook, a client of SourceTV's own
/// server, after checking its class and place through the engine's run-time
/// type information. Every spectator shares its vtable, which is not the game
/// server's clients' ([`hook_target`]).
///
/// SourceTV's server makes its first client object as the first spectator
/// connects, so this fails with [`HookTargetError::NotReady`] while SourceTV
/// does not run, and until someone has watched it since it last started.
pub fn spectator_hook_target(server: Server<'_>) -> Result<NonNull<sys::IClient>, HookTargetError> {
	let director = server.hltv_director()?;

	// SAFETY: Nothing here runs a console command, so SourceTV keeps its client
	// while this looks at it.
	let client = unsafe { director.server() }
		.and_then(|hltv| hltv.client(0))
		.ok_or(HookTargetError::NotReady)?;

	let client = NonNull::new(client.as_ptr()).ok_or(HookTargetError::NotReady)?;

	// SAFETY: The client is one of SourceTV's live clients, which the engine
	// built with run-time type information. The engine's module stays loaded
	// during the server's callback.
	unsafe { raw::confirm_spectator(client) }?;
	Ok(client)
}
