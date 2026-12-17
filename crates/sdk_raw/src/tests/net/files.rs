//! Tests of confirming mock clients, which carry the run-time type
//! information of the engine's own.

use super::*;
use crate::test_support::net::mock_game_client;

#[test]
fn each_class_of_clients_is_confirmed_as_itself() {
	let game = mock_game_client("CGameClient", fire_game_event);
	let hltv = mock_game_client("CHLTVClient", fire_game_event);

	// SAFETY: The mocks are leaked, with the type information of clients.
	unsafe {
		assert_eq!(confirm_client(game), Ok(()));
		assert_eq!(confirm_client(hltv), Err(ClientLayoutError));
		assert_eq!(confirm_spectator(hltv), Ok(()));
		assert_eq!(confirm_spectator(game), Err(ClientLayoutError));
	}
}

/// A listener's `FireGameEvent` that no test calls.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	_event: *mut sys::IGameEvent,
) {
}
