//! Tests of `HltvDirector`: finding the game's interface, and SourceTV's
//! server through it.

use super::*;
use crate::server::Module;
use crate::test_support::leak;
use crate::test_support::server::{export, mock_server};
use sdk_raw::interfaces::hltv_director::{IHLTVDirectorVtable, IHLTVServer, IHLTVServerVtable};
use sdk_raw::test_support::{mock_vtable, unexpected_call};
use std::cell::Cell;
use std::ptr::null_mut;

thread_local! {
	/// SourceTV's server, as the mock director's `GetHLTVServer` returns it:
	/// null while SourceTV does not run.
	static RUNNING: Cell<*mut IHLTVServer> = const { Cell::new(null_mut()) };
}

/// `IHLTVDirector::GetHLTVServer`, which returns [`RUNNING`].
unsafe extern "C" fn get_hltv_server(_this: *mut IHLTVDirector) -> *mut IHLTVServer {
	RUNNING.get()
}

/// A leaked `IHLTVDirector` whose every slot but `GetHLTVServer` fails the
/// test when called.
fn mock_director() -> *mut IHLTVDirector {
	// SAFETY: The vtable holds only pointer-sized slots, `unexpected_call`
	// aborts whichever slot reaches it, and the patch only writes a slot of the
	// vtable being built.
	let vtable = unsafe {
		mock_vtable::<IHLTVDirectorVtable>(unexpected_call as *const (), |vtable| {
			(&raw mut (*vtable).get_hltv_server).write(get_hltv_server);
		})
	};

	leak(IHLTVDirector {
		vtable_: Box::leak(vtable),
	})
}

/// A leaked `IHLTVServer` whose `GetBaseServer` returns `base`, its only slot
/// a test may call.
fn mock_hltv_server(base: *mut sys::IServer) -> *mut IHLTVServer {
	thread_local! {
		static BASE: Cell<*mut sys::IServer> = const { Cell::new(null_mut()) };
	}

	unsafe extern "C" fn get_base_server(_this: *mut IHLTVServer) -> *mut sys::IServer {
		BASE.get()
	}

	BASE.set(base);

	// SAFETY: As for `mock_director`.
	let vtable = unsafe {
		mock_vtable::<IHLTVServerVtable>(unexpected_call as *const (), |vtable| {
			(&raw mut (*vtable).get_base_server).write(get_base_server);
		})
	};

	leak(IHLTVServer {
		vtable_: Box::leak(vtable),
	})
}

#[test]
fn sourcetvs_server_is_found_through_the_games_director_while_it_runs() {
	let director = mock_director();
	let base = leak(sys::IServer {
		vtable_: std::ptr::null(),
	});

	// The game server module exports the director, not the engine.
	export(Module::Engine, VERSION, director);

	let scope = ();

	assert!(mock_server(&scope).hltv_director().is_err());

	export(Module::GameServer, VERSION, director);

	let found = mock_server(&scope).hltv_director().unwrap();

	assert_eq!(found.as_ptr(), director);
	// SAFETY: No client of the server is used.
	assert!(unsafe { found.server() }.is_none());

	RUNNING.set(mock_hltv_server(base));

	// SAFETY: As above.
	assert_eq!(
		unsafe { found.server() }.map(GameServer::as_ptr),
		Some(base)
	);
}
