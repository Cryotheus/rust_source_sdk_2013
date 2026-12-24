//! Tests of `crate::hooks::sent_data`: a pre hook of `SendData` on a mock
//! channel that records what it takes, through the mock SourceHook and KHook.

use super::*;
use crate::hooks::channel::ChannelSend;
use crate::test_support::harness::{Harness, on_both};
use crate::test_support::server::{no_interfaces, tf2_binding};
use source_sdk_2013::bitbuf::BitWriter;
use source_sdk_2013::net::NetMessage;
use source_sdk_2013::net::messages::Print;
use source_sdk_2013::raw::bitbuf::BfWrite;
use source_sdk_2013::test_support::net::MockChannel;
use std::cell::RefCell;
use std::ffi::CStr;
use std::ptr;

thread_local! {
	/// The harness the test runs on, for the callback to send through.
	static HARNESS: Cell<*const Harness> = const { Cell::new(ptr::null()) };

	/// What the callback does with the data it is asked about.
	static PLAN: Cell<Plan> = const { Cell::new(Plan::Answer(DataVerdict::Send)) };

	/// What the callback and the listener noticed since the last send began,
	/// in order.
	static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// What the tests' callback does with the data it is asked about.
#[derive(Debug, Clone, Copy)]
enum Plan {
	/// Returns the verdict.
	Answer(DataVerdict),

	/// Panics.
	Panic,

	/// Sends a `svc_Print` of `replacement` through the same channel, for the
	/// same stream, and drops the data if the channel took that, as a callback
	/// replacing a block does.
	Replace,
}

/// Something the callback or the listener noticed.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
	/// The callback was asked about data on the channel at this address, which
	/// copied to these bits, for this stream.
	Asked(usize, Option<BitWriter>, Reliability),

	/// The listener of `crate::hooks::channel` saw data, which copied to these
	/// bits.
	Heard(Option<BitWriter>),
}

#[test]
fn a_panicking_callback_lets_the_data_through_and_is_asked_again() {
	on_both(|harness| {
		let api = harness.api();
		let channel = MockChannel::new();
		let address = channel.as_ptr().addr();
		let data = print(c"hello");
		let hook = install(api, &channel).unwrap();

		PLAN.set(Plan::Panic);

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![(data.clone(), true)]
			)
		);

		// The panic did not leave the callback marked as running, which would
		// pass this data on undecided.
		PLAN.set(Plan::Answer(DataVerdict::Drop));

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![]
			)
		);

		hook.remove(api);
	});
}

/// What the callback notes when asked about `data` on the channel at
/// `address`.
fn asked(address: usize, data: &BitWriter, reliability: Reliability) -> Seen {
	Seen::Asked(address, Some(data.clone()), reliability)
}

#[test]
fn data_an_earlier_hook_superseded_is_not_decided() {
	on_both(|harness| {
		let api = harness.api();
		let channel = MockChannel::new();
		let data = print(c"skipped");

		fn supersede(_call: &HookCall<'_, SendData>) -> HookAction<bool> {
			HookAction::Supersede(false)
		}

		// SAFETY: The mock channel's vtable is leaked, and holds `SendData` at its
		// slot.
		unsafe {
			api.add_hook(
				SEND_DATA,
				HookTarget::class_of(NonNull::new(channel.as_ptr()).unwrap()),
				HookTiming::Pre,
				&supersede,
			)
		}
		.unwrap();

		let hook = install(api, &channel).unwrap();

		PLAN.set(Plan::Answer(DataVerdict::Drop));

		assert_eq!(
			send(harness, &channel, &data, true),
			(false, vec![], vec![])
		);

		hook.remove(api);
	});
}

/// The callback, which notes what it is asked about, and does what [`PLAN`]
/// says.
fn decide(
	_server: Server<'_>,
	channel: NetChannel<'_>,
	data: SentBits<'_>,
	reliability: Reliability,
) -> DataVerdict {
	SEEN.with_borrow_mut(|seen| {
		seen.push(Seen::Asked(
			channel.as_ptr().addr(),
			data.copy(),
			reliability,
		));
	});

	match PLAN.get() {
		Plan::Answer(verdict) => verdict,
		Plan::Panic => panic!("the callback failed"),

		Plan::Replace => {
			let replacement = print(c"replacement");
			let mut buffer = BfWrite::written(replacement.as_words(), replacement.len());

			// SAFETY: `send` sets the harness for the call it makes, which this
			// callback runs in.
			let harness = unsafe { &*HARNESS.get() };

			// As `NetChannel::send_encoded` sends, but through the harness, as the
			// mock KHook patches no vtable.
			let taken = harness.call::<SendData>(
				channel.as_ptr(),
				SEND_DATA_SLOT,
				(buffer.as_raw(), reliability == Reliability::Reliable),
			);

			match taken {
				true => DataVerdict::Drop,
				false => DataVerdict::Send,
			}
		}
	}
}

/// A handle to the mock channel, as the engine would return it.
fn handle(channel: &MockChannel) -> NetChannel<'_> {
	// SAFETY: The mock channel is leaked, and its vtable answers `SendData`,
	// the only method the tests call. The handle is made on the test's thread,
	// which stands for the main thread.
	unsafe { NetChannel::from_raw(NonNull::new(channel.as_ptr()).unwrap()) }
}

/// The listener of `crate::hooks::channel`, which notes the data it sees.
fn hear(_server: Server<'_>, _channel: NetChannel<'_>, send: &ChannelSend<'_>) {
	if let ChannelSend::Data { data, .. } = *send {
		SEEN.with_borrow_mut(|seen| seen.push(Seen::Heard(data.copy())));
	}
}

/// Installs the hook on the class of the mock channel, with the tests'
/// callback.
fn install(api: MetamodApi<'_>, channel: &MockChannel) -> Result<SentDataHook, HookError> {
	api.decide_channel_data(handle(channel), tf2_binding(no_interfaces), decide)
}

/// A `svc_Print` of `text`, encoded.
fn print(text: &CStr) -> BitWriter {
	Print { text }.encode().unwrap()
}

/// Has the mock channel send `data`, through its hooked vtable, and returns
/// what `SendData` returned, what the callback and the listener noticed, and
/// what the channel took, each with whether it was for the reliable stream.
fn send(
	harness: &Harness,
	channel: &MockChannel,
	data: &BitWriter,
	reliable: bool,
) -> (bool, Vec<Seen>, Vec<(BitWriter, bool)>) {
	let mut buffer = BfWrite::written(data.as_words(), data.len());

	HARNESS.set(harness);
	SEEN.take();
	channel.take_sent();

	let sent = harness.call::<SendData>(
		channel.as_ptr(),
		SEND_DATA_SLOT,
		(buffer.as_raw(), reliable),
	);

	HARNESS.set(ptr::null());
	(sent, SEEN.take(), channel.take_sent())
}

#[test]
fn the_listener_of_sends_sees_what_the_callback_sends() {
	on_both(|harness| {
		let api = harness.api();
		let channel = MockChannel::new();
		let address = channel.as_ptr().addr();
		let data = print(c"original");
		let replacement = print(c"replacement");

		PLAN.set(Plan::Replace);

		// Installed first, the listener sees each block before the callback is
		// asked about it: the engine's, though it is then dropped, and the
		// replacement.
		let listening = api
			.listen_channel_sends(handle(&channel), tf2_binding(no_interfaces), hear)
			.unwrap();
		let hook = install(api, &channel).unwrap();

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![
					Seen::Heard(Some(data.clone())),
					asked(address, &data, Reliability::Reliable),
					Seen::Heard(Some(replacement.clone())),
				],
				vec![(replacement.clone(), true)]
			)
		);

		hook.remove(api);
		listening.remove(api);

		// Installed second, it sees the replacement, and skips the engine's
		// block, which is superseded by then.
		let hook = install(api, &channel).unwrap();
		let listening = api
			.listen_channel_sends(handle(&channel), tf2_binding(no_interfaces), hear)
			.unwrap();

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![
					asked(address, &data, Reliability::Reliable),
					Seen::Heard(Some(replacement.clone())),
				],
				vec![(replacement.clone(), true)]
			)
		);

		// Both see data that is sent on.
		PLAN.set(Plan::Answer(DataVerdict::Send));

		assert_eq!(
			send(harness, &channel, &data, false),
			(
				true,
				vec![
					asked(address, &data, Reliability::Unreliable),
					Seen::Heard(Some(data.clone())),
				],
				vec![(data.clone(), false)]
			)
		);

		listening.remove(api);
		hook.remove(api);
	});
}

#[test]
fn the_verdict_decides_whether_the_channel_takes_the_data() {
	on_both(|harness| {
		let api = harness.api();
		let channel = MockChannel::new();
		let address = channel.as_ptr().addr();
		let data = print(c"hello");
		let hook = install(api, &channel).unwrap();

		// A second install is refused, so that each block is decided once.
		assert!(matches!(
			install(api, &channel),
			Err(HookError::AlreadyInstalled)
		));

		PLAN.set(Plan::Answer(DataVerdict::Send));

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![(data.clone(), true)]
			)
		);

		PLAN.set(Plan::Answer(DataVerdict::Drop));

		assert_eq!(
			send(harness, &channel, &data, false),
			(
				true,
				vec![asked(address, &data, Reliability::Unreliable)],
				vec![]
			)
		);

		// Data sent on gets the channel's own answer, and dropped data counts as
		// taken even by a channel that would have refused it.
		channel.refuse();
		PLAN.set(Plan::Answer(DataVerdict::Send));

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				false,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![(data.clone(), true)]
			)
		);

		PLAN.set(Plan::Answer(DataVerdict::Drop));

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![]
			)
		);

		// A removed hook passes the data on undecided, and allows a replacement.
		hook.remove(api);

		assert_eq!(
			send(harness, &channel, &data, true),
			(false, vec![], vec![(data.clone(), true)])
		);

		let hook = install(api, &channel).unwrap();

		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![]
			)
		);

		hook.remove(api);
	});
}

#[test]
fn what_the_callback_sends_goes_out_in_place_of_the_data_it_drops() {
	on_both(|harness| {
		let api = harness.api();
		let channel = MockChannel::new();
		let address = channel.as_ptr().addr();
		let data = print(c"original");
		let replacement = print(c"replacement");
		let hook = install(api, &channel).unwrap();

		PLAN.set(Plan::Replace);

		// The callback is not asked about what it sends, which the channel
		// takes, and the engine's data never reaches the channel.
		assert_eq!(
			send(harness, &channel, &data, true),
			(
				true,
				vec![asked(address, &data, Reliability::Reliable)],
				vec![(replacement.clone(), true)]
			)
		);

		// A channel that refuses the replacement is given the engine's data
		// after all, and answers for it.
		channel.refuse();

		assert_eq!(
			send(harness, &channel, &data, false),
			(
				false,
				vec![asked(address, &data, Reliability::Unreliable)],
				vec![(replacement.clone(), false), (data.clone(), false)]
			)
		);

		hook.remove(api);
	});
}
