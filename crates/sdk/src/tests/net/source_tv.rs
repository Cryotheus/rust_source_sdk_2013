//! Tests of routing the commands of a mock spectator, and the events streamed
//! to it.

use super::*;
use crate::test_support::server::mock_binding;
use sdk_raw::test_support::net::mock_game_client;

#[test]
fn a_panicking_callback_changes_nothing() {
	let client = mock_spectator();
	let command = NonNull::from(c"say hi").cast();

	// SAFETY: As a hook would: the client is a spectator, the command a string
	// that outlasts the call, and nothing reads the event.
	unsafe {
		let verdict = route_command(&mock_binding(), client, command, |_, _, _| {
			panic!("the callback failed")
		});
		let delivery = route_event(&mock_binding(), NonNull::dangling(), |_, _| {
			panic!("the callback failed")
		});

		assert_eq!(verdict, Verdict::Continue);
		assert_eq!(delivery, Delivery::Deliver);
	}
}

#[test]
fn commands_reach_the_callback_with_their_spectator() {
	let client = mock_spectator();
	let command = NonNull::from(c"say hi").cast();
	let mut seen = None;

	// SAFETY: As above.
	let verdict = unsafe {
		route_command(&mock_binding(), client, command, |_, client, command| {
			seen = Some((client.as_ptr(), command.to_owned()));
			Verdict::Block
		})
	};

	assert_eq!(verdict, Verdict::Block);
	assert_eq!(seen, Some((client.as_ptr(), c"say hi".to_owned())));
}

/// A listener's `FireGameEvent` that no test calls.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	_event: *mut sys::IGameEvent,
) {
}

/// A new mock client, of the class of SourceTV's spectators.
fn mock_spectator() -> NonNull<sys::IClient> {
	mock_game_client("CHLTVClient", fire_game_event)
}
