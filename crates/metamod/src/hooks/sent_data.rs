//! A hook that decides whether the encoded messages the engine sends through
//! clients' net channels go out: a callback sees each block before the
//! channel takes it, and can drop it, or send another in its place.
//!
//! # How
//!
//! `INetChannel::SendData` appends messages already encoded to one of a
//! channel's streams, such as the data a client gets as it connects, a
//! snapshot sent in full, or what [`NetChannel::send_encoded`] sends. The
//! hook patches the method on the class of the engine's channels, and passes
//! the callback each call's channel, its messages as [`SentBits`], and the
//! stream they are for, before the channel takes them. The callback's
//! [`DataVerdict`] decides the call:
//!
//! - [`DataVerdict::Send`] lets the channel take the messages, and the engine
//!   gets the channel's own answer.
//! - [`DataVerdict::Drop`] skips the channel's function, so nothing is added
//!   to the stream, and tells the engine that the channel took the messages.
//!   The engine disconnects a connecting client whose channel refuses its
//!   data, so a dropped block must not count as refused.
//!
//! Only `SendData` is decided. The engine's message objects, and the packets
//! it sends at once, pass through other methods of the channel, which this
//! hook leaves alone: [`MetamodApi::listen_channel_sends`] observes all three.
//!
//! # Replacing a block
//!
//! While the callback runs, what is sent through any channel's `SendData`
//! goes to that channel without being passed to the callback again. So the
//! callback replaces a block by sending its own from inside the call, such as
//! with [`NetChannel::send_encoded`]. If the channel took the replacement,
//! the callback returns [`DataVerdict::Drop`], and the engine's block never
//! goes out. If the channel refused it, the callback returns
//! [`DataVerdict::Send`], and the engine's block goes out after all.
//!
//! # What the callback is asked
//!
//! The engine's channels all share the class, so the callback is asked about
//! every block sent through every channel: those of SourceTV's spectators
//! too, and on a listen server, the host's, in both directions. That can be
//! many times a frame, so it should return [`DataVerdict::Send`] at once for
//! the channels it does not decide for. It tells clients apart by their
//! channels, which [`ValveEngine::net_channel`] returns.
//!
//! [`SentBits::debug_name`] and [`SentBits::debug_name_is`] tell the engine's
//! blocks apart by the names it gave their buffers. Both follow a pointer in
//! the buffer into another module's memory, so the callback should look at a
//! name only after its own cheaper tests have passed, such as whether the
//! channel is one it decides for at all. The names are the engine's own and
//! may change with it, so a decision must not rest on a name alone.
//!
//! The callback is not asked about:
//!
//! - what it sends itself, as above;
//! - sends to bots and to SourceTV's own client on the game server, which have
//!   no channel;
//! - a send that a hook running before this one superseded, such as another
//!   plugin's; with Metamod 2.0, KHook reports nothing of other plugins'
//!   hooks, so the callback is asked about those too;
//! - as with other Metamod hooks, sends made off the server's main thread,
//!   such as those of the worker threads that send snapshots when
//!   `sv_parallel_sendsnapshot` is set, or while the plugin is paused or
//!   after it unloads. With Metamod 1.12, those threads' sends go straight to
//!   the channel without entering SourceHook's hook loop, which is not safe
//!   to share between threads, so they also skip other plugins' SourceHook
//!   hooks on the method when SourceHook patched it with this library's hook
//!   function.
//!
//! A panic in the callback is caught, and the data is sent, after whatever
//! the callback had sent by then.
//!
//! # Other hooks on the method
//!
//! This hook and those of [`MetamodApi::listen_channel_sends`] are separate
//! handlers on `SendData`, and both can be installed. The listener sees what
//! the callback sends. It may also see a block the callback then drops: it
//! does if its hooks were installed before this one.
//!
//! Other plugins' hooks on the method still run for a dropped block. With
//! Metamod 1.12, SourceHook tells those that run after this one that the call
//! was superseded. With Metamod 2.0, KHook tells the hooks that run before the
//! function nothing of it.
//!
//! Another hook on the method that overrides or supersedes the call, whether
//! this plugin's or another's, can replace what the engine is told of a
//! dropped block, so that it counts as refused after all. The
//! [hook module](crate::hook) says whose value a call returns with each
//! library.
//!
//! # When to install
//!
//! The engine creates a channel for each player as they connect, so install
//! once one has, from that player's channel. The channels' class lasts as long
//! as the engine. The hook stops calling back while the plugin is paused and
//! when it unloads, and Metamod removes it after unloading the plugin. With
//! Metamod 2.0, when `SendData` is already detoured by another plugin, KHook
//! adds the hook from its worker thread, so the sends just after an install
//! can pass undecided.
//!
//! [`ValveEngine::net_channel`]: source_sdk_2013::interfaces::ValveEngine::net_channel

#[cfg(test)]
#[path = "../tests/hooks/sent_data.rs"]
mod tests;

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use crate::hooks::channel::SentBits;
use crate::hooks::server::with_server;
use source_sdk_2013::net::{NetChannel, Reliability};
use source_sdk_2013::raw::net::outgoing::{SEND_DATA_SLOT, SendDataFn as SendData};
use source_sdk_2013::{Server, ServerBinding};
use std::cell::Cell;
use std::ptr::NonNull;

/// Decides whether encoded messages the engine is sending through a client's
/// channel go out, with a callback-scoped server, the channel, the messages,
/// and the stream they are for, before the channel takes them. A panic is
/// caught, and the data is sent.
pub type DecideDataFn =
	for<'s> fn(Server<'s>, NetChannel<'s>, SentBits<'_>, Reliability) -> DataVerdict;

/// `INetChannel::SendData`.
const SEND_DATA: VirtualFunction<SendData> = VirtualFunction::new(SEND_DATA_SLOT);

static ROUTE: SentDataRoute = SentDataRoute::new();

/// What the channel does with encoded messages the engine is sending through
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataVerdict {
	/// The channel takes them, as the engine asked.
	#[default]
	Send,

	/// The channel never sees them. The engine carries on as though the
	/// channel took them.
	Drop,
}

/// Marks the callback as running until dropped, so that a panic cannot leave
/// the mark set, which would let every later send pass undecided.
struct Deciding<'a>(&'a Cell<bool>);

impl<'a> Deciding<'a> {
	fn enter(running: &'a Cell<bool>) -> Self {
		running.set(true);
		Self(running)
	}
}

impl Drop for Deciding<'_> {
	fn drop(&mut self) {
		self.0.set(false);
	}
}

#[derive(Clone, Copy)]
struct RoutedData {
	binding: ServerBinding,
	decide: DecideDataFn,
	hook: SentDataHook,
}

/// The hook [`MetamodApi::decide_channel_data`] installs.
///
/// It stops calling back while the plugin is paused and when it unloads, and
/// Metamod removes it after unloading the plugin. [`Self::remove`] stops it
/// earlier.
#[must_use = "retain the hook to remove it"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SentDataHook {
	/// The hook of `SendData`.
	hook: HookId,
}

impl SentDataHook {
	/// Stops the hook, so no further data reaches the callback.
	pub fn remove(self, api: MetamodApi<'_>) {
		api.remove_hook(self.hook);

		// A hook installed since this one was removed keeps its callback.
		if ROUTE.state.get().is_some_and(|routed| routed.hook == self) {
			ROUTE.state.set(None);
		}
	}
}

/// The callback the hook runs, with the hook, and whether it is running.
struct SentDataRoute {
	state: Cell<Option<RoutedData>>,

	/// Whether the callback runs, sending data that is not passed to it.
	deciding: Cell<bool>,
}

impl SentDataRoute {
	const fn new() -> Self {
		Self {
			state: Cell::new(None),
			deciding: Cell::new(false),
		}
	}

	/// Whether the route's hook is installed, for this load of the plugin.
	fn installed(&self, api: MetamodApi<'_>) -> bool {
		self.state
			.get()
			.is_some_and(|routed| api.has_hook(routed.hook.hook))
	}
}

impl Handler<SendData> for SentDataRoute {
	/// Passes the data to the callback, before the channel appends it to a
	/// stream, and skips the channel's function for data the callback drops.
	fn call(&self, call: &HookCall<'_, SendData>) -> HookAction<bool> {
		// The callback is sending the data itself, or an earlier hook, such as
		// another plugin's, superseded the send.
		if self.deciding.get() || call.superseded() == Some(true) {
			return HookAction::Ignore;
		}

		let (data, reliable) = call.args();

		let (Some(routed), Some(channel), Some(buffer)) = (
			self.state.get(),
			NonNull::new(call.this()),
			NonNull::new(data),
		) else {
			return HookAction::Ignore;
		};

		let reliability = match reliable {
			true => Reliability::Reliable,
			false => Reliability::Unreliable,
		};

		// A callback that panics decides nothing, and the data is sent.
		let mut verdict = DataVerdict::Send;

		{
			let _deciding = Deciding::enter(&self.deciding);

			with_server(routed.binding, |server| {
				// SAFETY: The hook runs before a method of the engine's channel, on the
				// main thread, so the channel is live for the call.
				let channel = unsafe { NetChannel::from_raw(channel) };

				verdict = (routed.decide)(server, channel, SentBits::new(buffer), reliability);
			});
		}

		match verdict {
			DataVerdict::Send => HookAction::Ignore,

			// The engine disconnects a connecting client whose channel refuses its
			// data, so the engine is told that the channel took what was dropped.
			DataVerdict::Drop => HookAction::Supersede(true),
		}
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread. The cells' contents are never borrowed
// over calls.
unsafe impl Sync for SentDataRoute {}

impl MetamodApi<'_> {
	/// Passes the encoded messages the engine sends through each client's
	/// channel to `decide`, before the channel takes them, and drops those it
	/// says to; see the [module documentation](crate::hooks::sent_data).
	///
	/// This hooks `INetChannel::SendData` before the call, on the class of
	/// `channel`, which the engine's channels share, those of SourceTV's
	/// spectators too: the callback tells clients apart by their channels.
	/// Bots have none: pass a player's, such as from
	/// [`ValveEngine::net_channel`]. Installing again while the hook is
	/// installed returns [`HookError::AlreadyInstalled`]; removing it allows
	/// replacement.
	///
	/// [`ValveEngine::net_channel`]: source_sdk_2013::interfaces::ValveEngine::net_channel
	pub fn decide_channel_data(
		self,
		channel: NetChannel<'_>,
		binding: ServerBinding,
		decide: DecideDataFn,
	) -> Result<SentDataHook, HookError> {
		if ROUTE.installed(self) {
			return Err(HookError::AlreadyInstalled);
		}

		let channel = NonNull::new(channel.as_ptr()).ok_or(HookError::InvalidArgument)?;

		ROUTE.state.set(None);

		// SAFETY: A `NetChannel` is a live channel of the engine's, whose class
		// lasts as long as the engine, and whose vtable holds the method at its
		// slot, which the generated binding checks. A `MetamodApi` only exists on
		// the main thread.
		let hook = unsafe {
			self.add_hook(
				SEND_DATA,
				HookTarget::class_of(channel),
				HookTiming::Pre,
				&ROUTE,
			)
		}?;

		let hook = SentDataHook { hook };

		ROUTE.state.set(Some(RoutedData {
			binding,
			decide,
			hook,
		}));

		Ok(hook)
	}
}
