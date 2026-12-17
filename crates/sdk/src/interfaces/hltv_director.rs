//! `IHLTVDirector`, the game's SourceTV director, and through it SourceTV's
//! own server, whose clients are SourceTV's spectators.
//!
//! The engine runs SourceTV as a server of its own beside the game server,
//! while `tv_enable` is on. It hands that server to the director as SourceTV
//! starts, and takes it back as SourceTV stops.

#[cfg(test)]
#[path = "../tests/interfaces/hltv_director.rs"]
mod tests;

use super::game_server::GameServer;
use sdk_raw::interfaces::hltv_director::{IHLTVDirector, VERSION};
use sdk_raw::vcall;
use std::ptr::NonNull;

interface! {
	/// The game's SourceTV director (`IHLTVDirector`), which the game server
	/// module exports as `HLTVDirector001`.
	#[doc(alias("IHLTVDirector", "CHLTVDirector"))]
	pub struct HltvDirector(IHLTVDirector) = GameServer VERSION;
}

impl<'s> HltvDirector<'s> {
	/// SourceTV's server, whose clients are SourceTV's spectators, or `None`
	/// while SourceTV does not run.
	///
	/// # Safety
	///
	/// SourceTV's server deletes its clients as SourceTV stops, which a console
	/// command such as `tv_stop` does at once when it runs, as through
	/// [`ValveEngine::server_execute`](crate::interfaces::ValveEngine::server_execute).
	/// No client of the server may be used after anything that may have stopped
	/// SourceTV.
	#[doc(alias("GetHLTVServer", "GetBaseServer"))]
	pub unsafe fn server(self) -> Option<GameServer<'s>> {
		// SAFETY: `Server::new` guarantees the interface is live, its vtable is
		// laid out as `IHLTVDirectorVtable`, and the handle is only used on the
		// server's main thread.
		let hltv = NonNull::new(unsafe { vcall!(self.as_ptr() => get_hltv_server()) })?;

		// SAFETY: The director holds SourceTV's live server while it runs, an
		// `IHLTVServer` whose vtable is laid out as `IHLTVServerVtable`.
		let server = NonNull::new(unsafe { vcall!(hltv.as_ptr() => get_base_server()) })?;

		// SAFETY: The engine keeps SourceTV's server for as long as it runs, and
		// the handle is bound to the server's callback, on its main thread. The
		// caller uses none of its clients once SourceTV may have stopped.
		Some(unsafe { GameServer::from_raw(server) })
	}
}
