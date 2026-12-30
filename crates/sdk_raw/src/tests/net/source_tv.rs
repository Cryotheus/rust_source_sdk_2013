//! Tests of finding the event listener of a mock of SourceTV's server, which
//! carries the run-time type information of the engine's own.

use super::*;
use crate::test_support::net::mock_game_client;

/// A listener's `FireGameEvent` that no test calls.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	_event: *mut sys::IGameEvent,
) {
}

/// A mock whose bases lie as those of SourceTV's server do, of the C++ class
/// `class`, as its `IServer` base. Nothing calls the base's methods.
fn mock_server(class: &str) -> NonNull<sys::IServer> {
	mock_game_client(class, fire_game_event).cast()
}

#[test]
fn only_source_tvs_server_has_a_listener() {
	let server = mock_server("CHLTVServer");

	// SAFETY: The mocks are leaked, with the type information of servers.
	unsafe {
		let listener = listener_of_server(server).unwrap();

		assert_eq!(listener.addr().get() + SERVER_OFFSET, server.addr().get());
		assert_eq!(
			listener_of_server(mock_server("CGameServer")),
			Err(ServerLayoutError)
		);
	}
}
