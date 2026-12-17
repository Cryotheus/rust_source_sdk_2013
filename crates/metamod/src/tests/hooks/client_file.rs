//! Tests of `crate::hooks::client_file`: hooks of `FileReceived` and
//! `FileDenied` on a mock client of the engine's, through the mock SourceHook
//! and KHook.

use super::*;
use crate::test_support::harness::{Harness, on_both};
use crate::test_support::server::{no_interfaces, tf2_binding};
use source_sdk_2013::raw::test_support::net::{mock_game_client, set_client_method};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_uint};
use std::ptr;

thread_local! {
	/// What happened during the calls since the last [`answer`], in order.
	static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// Something the client or the callback noticed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
	/// The callback got this answer about the file of this path, to the
	/// request of this number, for the client whose `IClient` base is at this
	/// address, which is a spectator of SourceTV's or not.
	Callback(usize, FileAnswer, CString, u32, bool),

	/// The own method of the client at this address ran, which says this, for
	/// the request of this number.
	Client(usize, FileAnswer, u32),
}

/// Calls the method at `slot` of the mock client's hooked vtable, as its
/// channel would with an answer to the request of the number `request`, and
/// returns what happened.
fn answer(
	harness: &Harness,
	client: NonNull<sys::IClient>,
	slot: usize,
	path: Option<&CStr>,
	request: c_uint,
) -> Vec<Seen> {
	SEEN.take();

	harness.call::<FileTransfer>(
		client.as_ptr(),
		slot,
		(path.map_or(ptr::null(), CStr::as_ptr), request),
	);

	SEEN.take()
}

#[test]
fn answers_reach_the_callback_after_the_clients_own_method() {
	on_both(|harness| {
		let api = harness.api();
		let client = mock_client("CGameClient");
		let address = client.addr().get();

		// SAFETY: The mock client is leaked with its vtables, whose `IClient`'s
		// has both methods at their slots.
		unsafe {
			api.install_client_files(&PLAYER_ROUTES, client, tf2_binding(no_interfaces), on_file)
		}
		.unwrap();

		// A second hook is refused, so that each answer is reported once.
		assert!(matches!(
			// SAFETY: As above.
			unsafe {
				api.install_client_files(
					&PLAYER_ROUTES,
					client,
					tf2_binding(no_interfaces),
					on_file,
				)
			},
			Err(HookError::AlreadyInstalled)
		));

		let scope = ();

		// SAFETY: The binding's server is only asked whether the hook is
		// installed, which reaches no interface.
		let server = unsafe { tf2_binding(no_interfaces).server(&scope) };

		// So is one through the engine, before it looks for the clients.
		assert!(matches!(
			api.hook_client_files(server, tf2_binding(no_interfaces), on_file),
			Err(ClientFileHookError::Hook(HookError::AlreadyInstalled))
		));

		assert_eq!(
			answer(harness, client, FILE_RECEIVED_SLOT, Some(c"maps/a.txt"), 7),
			vec![
				Seen::Client(address, FileAnswer::Received, 7),
				Seen::Callback(
					address,
					FileAnswer::Received,
					c"maps/a.txt".to_owned(),
					7,
					false
				)
			]
		);

		assert_eq!(
			answer(harness, client, FILE_DENIED_SLOT, Some(c"maps/b.txt"), 8),
			vec![
				Seen::Client(address, FileAnswer::Denied, 8),
				Seen::Callback(
					address,
					FileAnswer::Denied,
					c"maps/b.txt".to_owned(),
					8,
					false
				)
			]
		);

		// An answer without a path reaches the client only.
		assert_eq!(
			answer(harness, client, FILE_DENIED_SLOT, None, 9),
			vec![Seen::Client(address, FileAnswer::Denied, 9)]
		);
	});
}

/// The mock client's own `FileDenied`, which notes the call.
unsafe extern "C" fn client_file_denied(
	this: *mut sys::IClient,
	_file_name: *const c_char,
	transfer_id: c_uint,
) {
	SEEN.with_borrow_mut(|seen| {
		seen.push(Seen::Client(this.addr(), FileAnswer::Denied, transfer_id));
	});
}

/// The mock client's own `FileReceived`, which notes the call.
unsafe extern "C" fn client_file_received(
	this: *mut sys::IClient,
	_file_name: *const c_char,
	transfer_id: c_uint,
) {
	SEEN.with_borrow_mut(|seen| {
		seen.push(Seen::Client(this.addr(), FileAnswer::Received, transfer_id));
	});
}

/// A listener's `FireGameEvent` that no test calls.
unsafe extern "C" fn fire_game_event(
	_this: *mut sys::IGameEventListener2,
	_event: *mut sys::IGameEvent,
) {
}

/// A new mock client of the engine's `class`, with both methods of its own.
fn mock_client(class: &str) -> NonNull<sys::IClient> {
	let client = mock_game_client(class, fire_game_event);

	// SAFETY: The mock is new, and each function has its slot's type.
	unsafe {
		set_client_method(client, FILE_DENIED_SLOT, client_file_denied as *const ());
		set_client_method(
			client,
			FILE_RECEIVED_SLOT,
			client_file_received as *const (),
		);
	}

	client
}

/// The callback, which notes what it got.
fn on_file(_server: Server<'_>, file: ClientFile<'_, '_>) {
	let seen = Seen::Callback(
		file.client.as_ptr().addr(),
		file.answer,
		file.path.to_owned(),
		file.request,
		file.spectator,
	);

	SEEN.with_borrow_mut(|all| all.push(seen));
}

#[test]
fn spectators_answers_reach_the_callback_by_a_hook_of_their_own() {
	on_both(|harness| {
		let api = harness.api();
		let player = mock_client("CGameClient");
		let spectator = mock_client("CHLTVClient");
		let (player_address, spectator_address) = (player.addr().get(), spectator.addr().get());

		// SAFETY: The mock clients are leaked with their vtables, whose
		// `IClient`'s have both methods at their slots.
		unsafe {
			api.install_client_files(
				&SPECTATOR_ROUTES,
				spectator,
				tf2_binding(no_interfaces),
				on_file,
			)
			.unwrap();

			api.install_client_files(&PLAYER_ROUTES, player, tf2_binding(no_interfaces), on_file)
				.unwrap();
		}

		// Each class is hooked once.
		assert!(matches!(
			// SAFETY: As above.
			unsafe {
				api.install_client_files(
					&SPECTATOR_ROUTES,
					spectator,
					tf2_binding(no_interfaces),
					on_file,
				)
			},
			Err(HookError::AlreadyInstalled)
		));

		let scope = ();

		// SAFETY: The binding's server is only asked whether the hook is
		// installed, which reaches no interface.
		let server = unsafe { tf2_binding(no_interfaces).server(&scope) };

		assert!(matches!(
			api.hook_spectator_files(server, tf2_binding(no_interfaces), on_file),
			Err(ClientFileHookError::Hook(HookError::AlreadyInstalled))
		));

		assert_eq!(
			answer(
				harness,
				spectator,
				FILE_RECEIVED_SLOT,
				Some(c"maps/a.txt"),
				0
			),
			vec![
				Seen::Client(spectator_address, FileAnswer::Received, 0),
				Seen::Callback(
					spectator_address,
					FileAnswer::Received,
					c"maps/a.txt".to_owned(),
					0,
					true
				)
			]
		);

		assert_eq!(
			answer(harness, player, FILE_DENIED_SLOT, Some(c"maps/b.txt"), 3),
			vec![
				Seen::Client(player_address, FileAnswer::Denied, 3),
				Seen::Callback(
					player_address,
					FileAnswer::Denied,
					c"maps/b.txt".to_owned(),
					3,
					false
				)
			]
		);
	});
}
