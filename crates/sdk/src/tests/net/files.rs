//! Tests of routing a mock client's answers about files, and of finding the
//! clients to hook.

use super::*;
use crate::test_support::net::cheats::MockEngine;
use crate::test_support::server::mock_binding;
use sdk_raw::test_support::net::mock_game_client;

#[test]
fn a_panicking_callback_is_contained() {
	let client = mock_client();
	let path = NonNull::from(c"maps/a.txt").cast();

	// SAFETY: As a hook would: the client is one of the engine's, and the path
	// a string that outlasts the call.
	unsafe {
		route_file(
			&mock_binding(),
			client,
			path,
			7,
			FileAnswer::Denied,
			false,
			|_, _| panic!("the callback failed"),
		);
	}
}

#[test]
fn answers_reach_the_callback_with_their_client() {
	let client = mock_client();
	let path = NonNull::from(c"maps/a.txt").cast();
	let mut seen = Vec::new();

	for spectator in [false, true] {
		// SAFETY: As above.
		unsafe {
			route_file(
				&mock_binding(),
				client,
				path,
				7,
				FileAnswer::Received,
				spectator,
				|_, file| {
					seen.push((
						file.client.as_ptr(),
						file.path.to_owned(),
						file.request,
						file.answer,
						file.spectator,
					));
				},
			);
		}
	}

	let answer = |spectator| {
		(
			client.as_ptr(),
			c"maps/a.txt".to_owned(),
			7,
			FileAnswer::Received,
			spectator,
		)
	};

	assert_eq!(seen, [answer(false), answer(true)]);
}

/// A listener's `FireGameEvent` that no test calls.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	_event: *mut sys::IGameEvent,
) {
}

/// A new mock client, of the engine's own class.
fn mock_client() -> NonNull<sys::IClient> {
	mock_game_client("CGameClient", fire_game_event)
}

#[test]
fn no_client_can_be_hooked_before_the_server_has_one() {
	let engine = MockEngine::new(&[], c"0", &[]);

	assert!(matches!(
		hook_target(engine.server()),
		Err(HookTargetError::NotReady)
	));
}
