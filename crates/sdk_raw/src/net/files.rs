//! Hand-written layout of the engine's clients as the handlers of their
//! channels' file transfers.
//!
//! A net channel tells its handler of each file its other side sent, and of
//! each it refused to send, through `INetChannelHandler::FileReceived` and
//! `FileDenied`, each a [`FileTransferFn`]. A client's channel tells the
//! client: `IClient` derives from `INetChannelHandler` alone, so the handler
//! is the client's `IClient` base, whose vtable holds both methods. The
//! game server's clients are `CGameClient`s, with that base where
//! [`incoming`](super::incoming) describes, which [`confirm_client`] checks
//! through the clients' run-time type information. SourceTV's spectators,
//! the clients of SourceTV's own server, are `CHLTVClient`s, which share
//! that layout, and [`confirm_spectator`] checks.

#[cfg(test)]
#[path = "../tests/net/files.rs"]
mod tests;

use super::incoming::{CLIENT_OFFSET, ClientLayoutError, GAME_CLIENT};
use crate::util::rtti;
use crate::vtable_slot;
use std::ffi::{c_char, c_uint};
use std::ptr::NonNull;

/// `void INetChannelHandler::FileReceived(const char *fileName, unsigned int
/// transferID)`, and `FileDenied`, which has its signature, as an `IClient`
/// inherits them.
#[doc(alias("FileReceived", "FileDenied"))]
pub type FileTransferFn =
	unsafe extern "C" fn(this: *mut sys::IClient, file_name: *const c_char, transfer_id: c_uint);

/// The vtable slot of `INetChannelHandler::FileDenied` in an `IClient`.
pub const FILE_DENIED_SLOT: usize = vtable_slot!(sys::IClient__bindgen_vtable, IClient_FileDenied);

/// The vtable slot of `INetChannelHandler::FileReceived` in an `IClient`.
pub const FILE_RECEIVED_SLOT: usize =
	vtable_slot!(sys::IClient__bindgen_vtable, IClient_FileReceived);

/// The class of SourceTV's spectators, which are clients of SourceTV's own
/// server.
#[doc(alias("CHLTVClient"))]
const SPECTATOR: &str = "CHLTVClient";

/// Checks through run-time type information that `client` is the `IClient`
/// base of a `class`, at the offset where the engine's clients have it.
///
/// # Safety
///
/// As for [`confirm_client`].
unsafe fn confirm_class(
	client: NonNull<sys::IClient>,
	class: &str,
) -> Result<(), ClientLayoutError> {
	let client = client.as_ptr().cast_const();

	// SAFETY: As the caller promises.
	let offset = unsafe { rtti::subobject_offset(client.cast(), class) };

	match offset.and_then(|offset| usize::try_from(offset).ok()) == Some(CLIENT_OFFSET) {
		true => Ok(()),
		false => Err(ClientLayoutError),
	}
}

/// Checks through run-time type information that `client` is the `IClient`
/// base of a `CGameClient`, where the engine's clients have it, so that its
/// vtable is the one all of them share.
///
/// # Safety
///
/// `client` must point to the `IClient` base of a live client the engine
/// made, a polymorphic subobject whose vtable the engine's module emitted with
/// run-time type information, and which stays loaded for the call.
#[doc(alias("CGameClient"))]
pub unsafe fn confirm_client(client: NonNull<sys::IClient>) -> Result<(), ClientLayoutError> {
	// SAFETY: As the caller promises.
	unsafe { confirm_class(client, GAME_CLIENT) }
}

/// Checks through run-time type information that `client` is the `IClient`
/// base of a `CHLTVClient`, a spectator of SourceTV's own server, where the
/// engine's clients have it, so that its vtable is the one all of SourceTV's
/// spectators share.
///
/// # Safety
///
/// As for [`confirm_client`].
#[doc(alias("CHLTVClient"))]
pub unsafe fn confirm_spectator(client: NonNull<sys::IClient>) -> Result<(), ClientLayoutError> {
	// SAFETY: As the caller promises.
	unsafe { confirm_class(client, SPECTATOR) }
}
