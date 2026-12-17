//! Hand-written ABI of `IHLTVDirector` and `IHLTVServer`, which the generated
//! bindings do not describe: the game's SourceTV director, which the game
//! server module exports, and SourceTV's server, which the director hands
//! out while SourceTV runs, from `public/ihltvdirector.h` and
//! `public/ihltv.h`.
//!
//! Both classes' virtual destructors come first in their vtables: one slot
//! under MSVC and two under the Itanium ABI. Their methods follow in the
//! order the headers declare them.

use crate::abi::CppDestructors;
use crate::vtable_slot;
use std::ffi::{CStr, c_void};

/// `IServer *IHLTVServer::GetBaseServer()`, which returns SourceTV's server
/// as an `IServer`, the class of the engine's servers.
#[doc(alias("GetBaseServer"))]
pub type GetBaseServerFn = unsafe extern "C" fn(this: *mut IHLTVServer) -> *mut sys::IServer;

/// `IHLTVServer *IHLTVDirector::GetHLTVServer()`, which returns SourceTV's
/// server while SourceTV runs, and null otherwise.
#[doc(alias("GetHLTVServer"))]
pub type GetHltvServerFn = unsafe extern "C" fn(this: *mut IHLTVDirector) -> *mut IHLTVServer;

const _: () = assert!(vtable_slot!(IHLTVDirectorVtable, get_hltv_server) == GET_HLTV_SERVER_SLOT);
const _: () = assert!(vtable_slot!(IHLTVServerVtable, get_base_server) == GET_BASE_SERVER_SLOT);

/// The vtable slot of `IHLTVServer::GetBaseServer`: its first method, after
/// the destructor slots.
#[doc(alias("GetBaseServer"))]
pub const GET_BASE_SERVER_SLOT: usize = CppDestructors::VTABLE_SLOTS;

/// The vtable slot of `IHLTVDirector::GetHLTVServer`: its third method, after
/// the destructor slots.
#[doc(alias("GetHLTVServer"))]
pub const GET_HLTV_SERVER_SLOT: usize = CppDestructors::VTABLE_SLOTS + 2;

/// The version string the game server module exports `IHLTVDirector` under,
/// which the engine requests it by.
///
/// This is `INTERFACEVERSION_HLTVDIRECTOR` from `public/ihltvdirector.h`.
#[doc(alias("INTERFACEVERSION_HLTVDIRECTOR"))]
pub const VERSION: &CStr = c"HLTVDirector001";

/// `IHLTVDirector`, the game's SourceTV director, which picks what SourceTV
/// shows and knows SourceTV's server.
#[doc(alias("CHLTVDirector"))]
#[repr(C)]
pub struct IHLTVDirector {
	/// The pointer to the object's vtable.
	pub vtable_: *const IHLTVDirectorVtable,
}

/// The vtable of `IHLTVDirector`, up to the last method this crate calls.
/// Only the methods this crate calls have their signatures; the others are
/// opaque.
#[repr(C)]
pub struct IHLTVDirectorVtable {
	/// The virtual destructor.
	pub destructors: [*const c_void; CppDestructors::VTABLE_SLOTS],

	/// `IsActive`.
	pub is_active: *const c_void,

	/// `SetHLTVServer`.
	pub set_hltv_server: *const c_void,

	/// `GetHLTVServer`.
	pub get_hltv_server: GetHltvServerFn,
}

/// `IHLTVServer`, SourceTV's server as the engine hands it to the director:
/// a base of the engine's `CHLTVServer`, whose server for SourceTV's
/// spectators [`GetBaseServerFn`] returns.
#[doc(alias("CHLTVServer"))]
#[repr(C)]
pub struct IHLTVServer {
	/// The pointer to the object's vtable.
	pub vtable_: *const IHLTVServerVtable,
}

/// The vtable of `IHLTVServer`, up to the last method this crate calls.
#[repr(C)]
pub struct IHLTVServerVtable {
	/// `IBaseInterface`'s virtual destructor.
	pub destructors: [*const c_void; CppDestructors::VTABLE_SLOTS],

	/// `GetBaseServer`.
	pub get_base_server: GetBaseServerFn,
}
