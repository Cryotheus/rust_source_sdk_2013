//! The engine's server and its clients (`IServer` and `IClient`).

use crate::NotThreadSafe;
use crate::interfaces::ValveEngine;
use crate::net::NetChannel;
use crate::players::UserId;
use sdk_raw::util::cstr::copy_cstr;
use sdk_raw::vcall;
use std::ffi::{CStr, CString, c_int};
use std::marker::PhantomData;
use std::ptr::NonNull;

/// The engine's object for one player slot (`IClient`), whether a player
/// uses it or not.
#[doc(alias("IClient"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameClient<'s> {
	raw: NonNull<sys::IClient>,
	_scope: PhantomData<&'s ()>,
	_not_thread_safe: NotThreadSafe,
}

impl<'s> GameClient<'s> {
	/// # Safety
	///
	/// `raw` must be one of the engine's clients, which stays allocated for
	/// `'s`.
	pub(crate) const unsafe fn from_raw(raw: NonNull<sys::IClient>) -> Self {
		Self {
			raw,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		}
	}

	const fn as_const(self) -> *const sys::IClient {
		self.raw.as_ptr().cast_const()
	}

	/// Returns the native pointer for low-level interop.
	pub const fn as_ptr(self) -> *mut sys::IClient {
		self.raw.as_ptr()
	}

	/// Disconnects the client, showing it `reason`.
	///
	/// # Safety
	///
	/// The engine frees the client's channel and its player entity at once, so
	/// nothing may use either during the rest of `'s`, and no other code may be
	/// using them while this runs.
	#[doc(alias("Disconnect"))]
	pub unsafe fn disconnect(self, reason: &CStr) {
		// SAFETY: As for `print`, and the caller vouches for the rest.
		unsafe { vcall!(self.as_ptr() => IClient_Disconnect(c"%s".as_ptr(), reason.as_ptr())) };
	}

	/// The entity index of the client's player, which is its slot plus 1.
	pub fn entity_index(self) -> c_int {
		self.slot() + 1
	}

	/// Runs a command as though the client sent it, through the engine's own
	/// commands and then the game's. Returns whether a command handled it.
	///
	/// The command does not pass through the client's message handler, so hooks
	/// on the messages the client sends do not see it, as they see the client's
	/// own commands. [`Self::process_string_command`] passes it there first.
	///
	/// # Safety
	///
	/// The command must not disconnect the client or free entities
	/// immediately, as `disconnect` and some game commands do, nor change the
	/// navigation mesh, as the nav editor's commands do for a listen server's
	/// host.
	#[doc(alias("ExecuteStringCommand"))]
	pub unsafe fn execute_string_command(self, command: &CStr) -> bool {
		// SAFETY: As for `slot`, and the caller vouches for the command.
		unsafe { vcall!(self.as_ptr() => IClient_ExecuteStringCommand(command.as_ptr())) }
	}

	/// Whether the player is fully in the game.
	#[doc(alias("IsActive"))]
	pub fn is_active(self) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsActive()) }
	}

	/// Whether a player has connected to the slot, even if not yet spawned.
	#[doc(alias("IsConnected"))]
	pub fn is_connected(self) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsConnected()) }
	}

	/// Whether the player is a bot or proxy rather than a remote client.
	#[doc(alias("IsFakeClient"))]
	pub fn is_fake(self) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsFakeClient()) }
	}

	/// Whether the client hears the voice of the player in `speaker`'s slot.
	#[doc(alias("IsHearingClient"))]
	pub fn is_hearing(self, speaker: GameClient<'_>) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsHearingClient(speaker.slot())) }
	}

	/// Whether the client is SourceTV.
	#[doc(alias("IsHLTV"))]
	pub fn is_hltv(self) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsHLTV()) }
	}

	/// Whether the player has spawned.
	#[doc(alias("IsSpawned"))]
	pub fn is_spawned(self) -> bool {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_IsSpawned()) }
	}

	/// The player's name, or `None` if the engine returns null.
	#[doc(alias("GetClientName"))]
	pub fn name(self) -> Option<CString> {
		// SAFETY: As for `slot`, and the name is copied at once.
		unsafe { copy_cstr(vcall!(self.as_const() => IClient_GetClientName())) }
	}

	/// The client's channel, or `None` for fake clients and empty slots.
	#[doc(alias("GetNetChannel"))]
	pub fn net_channel(self) -> Option<NetChannel<'s>> {
		// SAFETY: As for `slot`.
		let channel = NonNull::new(unsafe { vcall!(self.as_ptr() => IClient_GetNetChannel()) })?;

		// SAFETY: A client's channel is freed only when it disconnects, which
		// nothing safe causes during `'s`.
		Some(unsafe { NetChannel::from_raw(channel) })
	}

	/// The player's network ID, such as a rendered Steam ID or `BOT`, or `None`
	/// if the engine returns null.
	#[doc(alias("GetNetworkIDString"))]
	pub fn network_id(self) -> Option<CString> {
		// SAFETY: As for `name`.
		unsafe { copy_cstr(vcall!(self.as_const() => IClient_GetNetworkIDString())) }
	}

	/// Prints a line to the client's console.
	#[doc(alias("ClientPrintf"))]
	pub fn print(self, message: &CStr) {
		// SAFETY: As for `slot`, with a format that prints its one argument.
		unsafe { vcall!(self.as_ptr() => IClient_ClientPrintf(c"%s".as_ptr(), message.as_ptr())) };
	}

	/// The rate, in bytes per second, the client asked to receive at most.
	#[doc(alias("GetRate"))]
	pub fn rate(self) -> c_int {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_GetRate()) }
	}

	/// Has the client sign on again from the start, as the engine has every
	/// client do when a level changes. Returns whether the engine was asked:
	/// `false`, with nothing done, for a client without a channel, such as a
	/// bot, SourceTV's own client, or a slot whose connection is gone. The
	/// engine's function uses the client's channel without checking that there
	/// is one, and crashes the server on such a client.
	///
	/// The engine calls the game's `ClientDisconnect` for a client that had got
	/// its server info, which has no effect while the client's player entity
	/// does not exist yet, and frees the entity in the client's edict. It
	/// discards everything the client's channel has queued, file transfers
	/// included, puts the client back in its connected state, and tells the
	/// client's game to start signing on again. The client answers as it did
	/// when it first connected, and the engine sends it the server info anew.
	///
	/// The client stays the one it was: its user ID, slot and edict are kept,
	/// none of its game event listeners is removed, and no `player_disconnect`
	/// event is raised.
	///
	/// The engine does this itself from inside its handling of a client's
	/// sign-on message, so a hook on that message may do it as well. The rest of
	/// the client's packet is then not processed.
	///
	/// # Safety
	///
	/// This must be called on the server's main thread, for a connected client
	/// of the game server, never for a client of SourceTV's server. Nothing may
	/// hold the client's player entity, or a reference into it, across the call.
	/// The game's and every plugin's client-disconnect callbacks run inside the
	/// call, so the caller must hold no borrow or lock that they take. In a hook
	/// on one of the client's incoming messages, the message's bytes are gone
	/// when this returns, as the engine frees the channel's receive buffers, so
	/// the caller must read nothing of the message afterwards.
	#[doc(alias("Reconnect"))]
	pub unsafe fn reconnect(self) -> bool {
		if self.net_channel().is_none() {
			return false;
		}

		// SAFETY: As for `slot`, and the client has the channel the engine's
		// function uses. The caller vouches for the rest.
		unsafe { vcall!(self.as_ptr() => IClient_Reconnect()) };
		true
	}

	/// The client's player slot, from 0.
	#[doc(alias("GetPlayerSlot"))]
	pub fn slot(self) -> c_int {
		// SAFETY: The client is live for `'s`.
		unsafe { vcall!(self.as_const() => IClient_GetPlayerSlot()) }
	}

	/// The snapshots per second the client asked for.
	#[doc(alias("GetUpdateRate"))]
	pub fn update_rate(self) -> c_int {
		// SAFETY: As for `slot`.
		unsafe { vcall!(self.as_const() => IClient_GetUpdateRate()) }
	}

	/// The player's user ID, or `None` for an empty slot.
	#[doc(alias("GetUserID"))]
	pub fn user_id(self) -> Option<UserId> {
		// SAFETY: As for `slot`.
		UserId::from_raw(unsafe { vcall!(self.as_const() => IClient_GetUserID()) }).ok()
	}

	/// The value the client reported for one of its user settings, the
	/// console variables marked `FCVAR_USERINFO`. Unknown settings are empty.
	///
	/// Returns `None` if the engine returns null.
	#[doc(alias("GetUserSetting"))]
	pub fn user_setting(self, name: &CStr) -> Option<CString> {
		// SAFETY: As for `name`.
		unsafe { copy_cstr(vcall!(self.as_const() => IClient_GetUserSetting(name.as_ptr()))) }
	}
}

/// One of the engine's servers (`IServer`): its game server
/// ([`ValveEngine::game_server`]), which owns a client object for every player
/// slot, or SourceTV's, whose clients are SourceTV's spectators
/// ([`HltvDirector::server`]).
///
/// The engine keeps the game server for as long as it runs, and its clients
/// until the player limit changes, which only happens between levels. It keeps
/// SourceTV's server as well, and its clients until SourceTV stops.
///
/// [`ValveEngine::game_server`]: crate::interfaces::ValveEngine::game_server
/// [`HltvDirector::server`]: crate::interfaces::HltvDirector::server
#[doc(alias("IServer"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameServer<'s> {
	raw: NonNull<sys::IServer>,
	_scope: PhantomData<&'s ()>,
	_not_thread_safe: NotThreadSafe,
}

impl<'s> GameServer<'s> {
	/// Wraps one of the engine's servers.
	///
	/// # Safety
	///
	/// `raw` must be a live server of the engine's, which it keeps for `'s`,
	/// and every call must happen on the server's main thread.
	pub(crate) const unsafe fn from_raw(raw: NonNull<sys::IServer>) -> Self {
		Self {
			raw,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		}
	}

	const fn as_const(self) -> *const sys::IServer {
		self.raw.as_ptr().cast_const()
	}

	/// Returns the native pointer for low-level interop.
	pub const fn as_ptr(self) -> *mut sys::IServer {
		self.raw.as_ptr()
	}

	/// The client in a player slot, from 0, whether anyone uses it or not.
	///
	/// Returns `None` if `slot` is negative or not below
	/// [`Self::client_count`], or if the engine returns null.
	#[doc(alias("GetClient"))]
	pub fn client(self, slot: c_int) -> Option<GameClient<'s>> {
		if !(0..self.client_count()).contains(&slot) {
			return None;
		}

		// SAFETY: The engine's server lives as long as it runs, and the slot is
		// one of its clients.
		let raw = NonNull::new(unsafe { vcall!(self.as_ptr() => IServer_GetClient(slot)) })?;

		// SAFETY: The engine keeps the game server's clients until the player limit
		// changes, between levels, and SourceTV's until SourceTV stops, after which
		// the callers of `HltvDirector::server` use none.
		Some(unsafe { GameClient::from_raw(raw) })
	}

	/// The number of client objects, one per player slot.
	#[doc(alias("GetClientCount"))]
	pub fn client_count(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_ptr() => IServer_GetClientCount()) }
	}

	/// Every client, one per player slot.
	pub fn clients(self) -> impl Iterator<Item = GameClient<'s>> {
		(0..self.client_count()).filter_map(move |slot| self.client(slot))
	}

	/// The number of connected clients, including fake ones.
	#[doc(alias("GetNumClients"))]
	pub fn connected_clients(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetNumClients()) }
	}

	/// The number of fake clients, such as bots.
	#[doc(alias("GetNumFakeClients"))]
	pub fn fake_clients(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetNumFakeClients()) }
	}

	/// Whether a level is running.
	#[doc(alias("IsActive"))]
	pub fn is_active(self) -> bool {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_IsActive()) }
	}

	/// Whether the server is a dedicated server rather than a listen server.
	#[doc(alias("IsDedicated"))]
	pub fn is_dedicated(self) -> bool {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_IsDedicated()) }
	}

	/// Whether a level is loading.
	#[doc(alias("IsLoading"))]
	pub fn is_loading(self) -> bool {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_IsLoading()) }
	}

	/// Whether the server is paused.
	#[doc(alias("IsPaused"))]
	pub fn is_paused(self) -> bool {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_IsPaused()) }
	}

	/// The name of the current map, or `None` if the engine returns null.
	#[doc(alias("GetMapName"))]
	pub fn map_name(self) -> Option<CString> {
		// SAFETY: As for `name`.
		unsafe { copy_cstr(vcall!(self.as_const() => IServer_GetMapName())) }
	}

	/// The most players the server takes.
	#[doc(alias("GetMaxClients"))]
	pub fn max_clients(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetMaxClients()) }
	}

	/// The server's name, as `hostname` sets it, or `None` if the engine
	/// returns null.
	#[doc(alias("GetName"))]
	pub fn name(self) -> Option<CString> {
		// SAFETY: As for `client`, and the name is copied at once.
		unsafe { copy_cstr(vcall!(self.as_const() => IServer_GetName())) }
	}

	/// The number of SourceTV and replay proxies.
	#[doc(alias("GetNumProxies"))]
	pub fn proxies(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetNumProxies()) }
	}

	/// The number of levels the server has loaded since it started.
	#[doc(alias("GetSpawnCount"))]
	pub fn spawn_count(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetSpawnCount()) }
	}

	/// The server's current tick.
	#[doc(alias("GetTick"))]
	pub fn tick(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetTick()) }
	}

	/// The server's time, in seconds.
	#[doc(alias("GetTime"))]
	pub fn time(self) -> f32 {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetTime()) }
	}

	/// The UDP port the server listens on.
	#[doc(alias("GetLocalUDPPort"))]
	pub fn udp_port(self) -> c_int {
		// SAFETY: As for `client`.
		unsafe { vcall!(self.as_const() => IServer_GetLocalUDPPort()) }
	}
}

impl<'s> ValveEngine<'s> {
	/// The engine's game server, or `None` if the engine returns null.
	#[doc(alias("GetIServer"))]
	pub fn game_server(self) -> Option<GameServer<'s>> {
		// SAFETY: `Server::new` guarantees the interface is live.
		let raw = NonNull::new(unsafe { vcall!(self.as_ptr() => IVEngineServer_GetIServer()) })?;

		// SAFETY: The engine keeps its game server for as long as it runs.
		Some(unsafe { GameServer::from_raw(raw) })
	}
}
