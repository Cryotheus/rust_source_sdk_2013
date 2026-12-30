//! Tests of `crate::hooks::source_tv`: hooks of a mock spectator's
//! `ExecuteStringCommand` and of a mock SourceTV server's `FireGameEvent`,
//! through the mock SourceHook and KHook.

use super::*;
use crate::test_support::harness::on_both;
use crate::test_support::server::{no_interfaces, tf2_binding};
use source_sdk_2013::raw::net::source_tv::listener_of_server;
use source_sdk_2013::raw::test_support::net::{mock_game_client, set_client_method};
use std::cell::RefCell;
use std::ffi::{CString, c_char};
use std::ptr;

/// The address of the event the callback withholds.
const WITHHELD: usize = 0x30;

thread_local! {
	/// The commands the mock spectator ran itself.
	static RAN: RefCell<Vec<CString>> = const { RefCell::new(Vec::new()) };

	/// The addresses of the events the mock server streamed.
	static STREAMED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// The mock spectator's own `ExecuteStringCommand`, which notes the command and
/// handles none.
unsafe extern "C" fn execute_string_command(
	_this: *mut sys::IClient,
	command: *const c_char,
) -> bool {
	// SAFETY: The tests pass strings.
	let command = unsafe { CStr::from_ptr(command) }.to_owned();

	RAN.with_borrow_mut(|ran| ran.push(command));
	false
}

/// The mock server's own `FireGameEvent`, which notes the event.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	event: *mut sys::IGameEvent,
) {
	STREAMED.with_borrow_mut(|streamed| streamed.push(event.addr()));
}

#[test]
fn a_command_the_callback_takes_over_never_reaches_source_tv() {
	fn on_command(_server: Server<'_>, _client: GameClient<'_>, command: &CStr) -> Verdict {
		match command.to_bytes().starts_with(b"say ") {
			true => Verdict::Block,
			false => Verdict::Continue,
		}
	}

	on_both(|harness| {
		let api = harness.api();
		let client = mock_game_client("CHLTVClient", fire_game_event);

		// SAFETY: The mock client is leaked with its vtables, and the function has
		// its slot's type.
		unsafe {
			set_client_method(
				client,
				EXECUTE_STRING_COMMAND_SLOT,
				execute_string_command as *const (),
			);
			api.install_spectator_commands(client, tf2_binding(no_interfaces), on_command)
				.unwrap();

			// A second hook is refused, so that each command is decided once.
			assert!(matches!(
				api.install_spectator_commands(client, tf2_binding(no_interfaces), on_command),
				Err(HookError::AlreadyInstalled)
			));
		}

		let run = |command: &CStr| {
			harness.call::<ExecuteStringCommand>(
				client.as_ptr(),
				EXECUTE_STRING_COMMAND_SLOT,
				(command.as_ptr(),),
			)
		};

		RAN.take();

		// The engine learns that the command it was spared was handled.
		assert!(run(c"say hi"));
		assert!(!run(c"spec_next"));
		assert_eq!(RAN.take(), [c"spec_next".to_owned()]);
	});
}

#[test]
fn withheld_events_stay_out_of_the_stream() {
	fn on_event(_server: Server<'_>, event: GameEvent<'_>) -> Delivery {
		match event.as_ptr().addr() == WITHHELD {
			true => Delivery::Withhold,
			false => Delivery::Deliver,
		}
	}

	on_both(|harness| {
		let api = harness.api();
		let server = mock_game_client("CHLTVServer", fire_game_event).cast();

		// SAFETY: The mock server is leaked, with the type information of
		// SourceTV's and a listener's vtable that has `FireGameEvent` at its slot.
		let listener = unsafe {
			let listener = listener_of_server(server).unwrap();

			api.install_streamed_events(listener, tf2_binding(no_interfaces), on_event)
				.unwrap();
			listener
		};

		STREAMED.take();

		for event in [0x20, WITHHELD, 0x40] {
			harness.call::<FireGameEvent>(
				listener.as_ptr(),
				FIRE_GAME_EVENT_SLOT,
				(ptr::without_provenance_mut(event),),
			);
		}

		assert_eq!(STREAMED.take(), [0x20, 0x40]);
	});
}
