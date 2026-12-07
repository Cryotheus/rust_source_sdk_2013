//! A hook that takes over the user messages of chosen types: the game's
//! message is never sent, and a callback sends what replaces it, such as a
//! copy for each player in their language.
//!
//! # How
//!
//! The game sends a user message through `IVEngineServer` in three steps:
//! `UserMessageBegin` takes the recipient filter and the message's type and
//! returns a buffer, the game writes the payload to that buffer, and
//! `MessageEnd` sends it. A hook before `UserMessageBegin` takes a message of
//! a chosen type: it skips the engine's function and gives the game a buffer
//! of its own, so the engine never begins the message. A hook before
//! `MessageEnd` skips that function too, and passes the callback the message,
//! as a [`SentUserMessage`]. The engine has no message open then, so the
//! callback may send others, such as with
//! [`user_messages::send`](source_sdk_2013::user_messages::send). The
//! messages it sends are not taken again; those of other types, begun in the
//! callback or elsewhere, pass as usual.
//!
//! The game sends some user messages during VPhysics' simulation, so the
//! callback runs within a [`PhysicsCallbackScope`], as the listeners of
//! [`sent_message`](crate::hooks::sent_message) do.
//!
//! # What is not taken
//!
//! - Init messages, which the engine adds to the level's signon data rather
//!   than sending.
//! - A message whose `UserMessageBegin` a hook running before this one, such
//!   as another plugin's, already skipped, as far as the hooking library
//!   tells: KHook, of Metamod 2.0, reports nothing of other plugins' hooks.
//! - As with other Metamod hooks, messages sent off the server's main thread,
//!   or while the plugin is paused or after it unloads.
//!
//! A payload longer than [`MAX_PAYLOAD_BYTES`] overflows the hook's buffer,
//! as it would the engine's, and the message is dropped: the callback does
//! not run. A panic in the callback is caught, and whatever it did not send
//! is not sent.
//!
//! [`MetamodApi::listen_sent_messages`]' listener sees the messages the
//! callback sends. It may also see the taken message itself, with the
//! payload the game wrote, depending on the order the hooking library runs
//! the two hooks before `MessageEnd` in.
//!
//! # When to install
//!
//! The engine's interface lives as long as the engine, so install while
//! loading. Metamod disables the hooks while the plugin is paused, and removes
//! them before it unloads. With Metamod 2.0, when one of the functions is
//! already detoured, such as by SourceMod, KHook adds the hook from its worker
//! thread, so the messages just after an install can pass untaken. The hook
//! that ends messages is installed first, so that no taken message misses its
//! end.

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use crate::hooks::sent_message::SentUserMessage;
use crate::hooks::server::with_server;
use source_sdk_2013::bitbuf::BitWriter;
use source_sdk_2013::entities::movement::PhysicsCallbackScope;
use source_sdk_2013::raw::bitbuf::BfWrite;

use source_sdk_2013::raw::interfaces::valve_engine::{
	MESSAGE_END_SLOT, MessageEndFn as MessageEnd, USER_MESSAGE_BEGIN_SLOT,
	UserMessageBeginFn as UserMessageBegin,
};

use source_sdk_2013::raw::vcall;
use source_sdk_2013::{Server, ServerBinding, sys};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::ffi::{CStr, c_int};
use std::ptr::NonNull;

/// Sends what replaces a taken user message, with a callback-scoped server.
/// The game's message is never sent. A panic is caught.
pub type ReplaceUserMessageFn = for<'s> fn(Server<'s>, &SentUserMessage<'_>);

/// The longest payload a taken message may have, in bytes: more than the 255
/// bytes the engine sends of a user message.
pub const MAX_PAYLOAD_BYTES: usize = 1024;

/// `IVEngineServer::MessageEnd`.
const MESSAGE_END: VirtualFunction<MessageEnd> = VirtualFunction::new(MESSAGE_END_SLOT);

/// `IVEngineServer::UserMessageBegin`.
const USER_MESSAGE_BEGIN: VirtualFunction<UserMessageBegin> =
	VirtualFunction::new(USER_MESSAGE_BEGIN_SLOT);

static ROUTE: ReplacedRoute = ReplacedRoute::new();

/// The hooks [`MetamodApi::replace_user_messages`] installs.
///
/// Metamod disables them while the plugin is paused, and removes them before
/// it unloads. [`Self::remove`] stops them earlier.
#[must_use = "retain the hooks to remove them"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacedMessageHooks {
	/// The hooks of `MessageEnd` and `UserMessageBegin`, in that order.
	hooks: [HookId; 2],
}

impl ReplacedMessageHooks {
	/// Stops the hooks, so no further message is taken.
	pub fn remove(self, api: MetamodApi<'_>) {
		for hook in self.hooks {
			api.remove_hook(hook);
		}

		// Hooks installed since these were removed keep their callback.
		if ROUTE.state.get().is_some_and(|routed| routed.hooks == self) {
			ROUTE.state.set(None);
			ROUTE.types.borrow_mut().clear();
			ROUTE.open.take();
		}
	}
}

/// The callback, the types taken, the message taken, and the buffer the game
/// writes its payload to.
struct ReplacedRoute {
	state: Cell<Option<Routed>>,

	/// The types of the messages taken, as the game registered them.
	types: RefCell<Vec<c_int>>,

	open: Cell<Option<TakenMessage>>,

	/// Whether the callback runs, sending messages that are not taken.
	replacing: Cell<bool>,

	/// The buffer given to the game, which points into `words`.
	buffer: UnsafeCell<BfWrite>,

	words: UnsafeCell<[u32; MAX_PAYLOAD_BYTES / 4]>,
}

impl ReplacedRoute {
	const fn new() -> Self {
		Self {
			state: Cell::new(None),
			types: RefCell::new(Vec::new()),
			open: Cell::new(None),
			replacing: Cell::new(false),
			buffer: UnsafeCell::new(BfWrite {
				data: std::ptr::null_mut(),
				data_bytes: 0,
				data_bits: 0,
				cur_bit: 0,
				overflow: 0,
				assert_on_overflow: 0,
				debug_name: std::ptr::null(),
			}),
			words: UnsafeCell::new([0; MAX_PAYLOAD_BYTES / 4]),
		}
	}

	/// Whether the route's hooks are installed, for this load of the plugin.
	fn installed(&self, api: MetamodApi<'_>) -> bool {
		self.state.get().is_some_and(|routed| {
			routed
				.hooks
				.hooks
				.into_iter()
				.any(|hook| api.has_hook(hook))
		})
	}
}

impl Handler<MessageEnd> for ReplacedRoute {
	/// Skips the end of a taken message, which the engine never began, and
	/// passes it to the callback.
	fn call(&self, _call: &HookCall<'_, MessageEnd>) -> HookAction<()> {
		let Some(taken) = self.open.take() else {
			return HookAction::Ignore;
		};

		let Some(routed) = self.state.get() else {
			return HookAction::Supersede(());
		};

		// SAFETY: The buffer points into `words`, which the route owns, and the
		// game is done writing to it, as it ends the message. Nothing else
		// writes to it during the call. An overflowed payload reads as `None`.
		let Some(bits) = (unsafe { BfWrite::read_back(NonNull::new_unchecked(self.buffer.get())) })
		else {
			return HookAction::Supersede(());
		};

		let data = BitWriter::from(bits);
		let bytes = data.to_bytes();

		self.replacing.set(true);

		with_server(routed.binding, |server| {
			let _physics = PhysicsCallbackScope::enter();

			let name = usize::try_from(taken.id)
				.ok()
				.and_then(|index| server.server_game_dll().ok()?.user_message(index))
				.map(|registered| registered.name);

			(routed.replace)(
				server,
				&SentUserMessage::new(
					taken.id,
					name.as_deref(),
					&taken.recipients,
					(taken.reliable, false),
					&data,
					&bytes,
				),
			);
		});

		self.replacing.set(false);
		HookAction::Supersede(())
	}
}

impl Handler<UserMessageBegin> for ReplacedRoute {
	/// Takes a message of a chosen type, giving the game the route's buffer
	/// instead of beginning it.
	fn call(&self, call: &HookCall<'_, UserMessageBegin>) -> HookAction<*mut sys::bf_write> {
		let (filter, id) = call.args();

		if self.replacing.get()
			|| call.superseded() == Some(true)
			|| self.state.get().is_none()
			|| !self.types.borrow().contains(&id)
		{
			return HookAction::Ignore;
		}

		let Some(filter) = NonNull::new(filter) else {
			return HookAction::Ignore;
		};

		let filter = filter.as_ptr().cast_const();

		// SAFETY: The hook runs before `UserMessageBegin`, on the main thread,
		// with the game's live filter. The slots read are below the count.
		let (recipients, reliable, init) = unsafe {
			let count = vcall!(filter => IRecipientFilter_GetRecipientCount());

			(
				(0..count)
					.map(|slot| vcall!(filter => IRecipientFilter_GetRecipientIndex(slot)))
					.collect(),
				vcall!(filter => IRecipientFilter_IsReliable()),
				vcall!(filter => IRecipientFilter_IsInitMessage()),
			)
		};

		if init {
			return HookAction::Ignore;
		}

		self.open.set(Some(TakenMessage {
			id,
			recipients,
			reliable,
		}));

		// SAFETY: On the main thread, between messages: neither the game nor the
		// `MessageEnd` hook holds the buffer or its words now.
		unsafe {
			let words = &mut *self.words.get();

			self.buffer.get().write(BfWrite::empty(words));
		}

		HookAction::Supersede(self.buffer.get().cast())
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread. The cells' contents are never borrowed
// over calls, and the buffer is only written between messages.
unsafe impl Sync for ReplacedRoute {}

#[derive(Clone, Copy)]
struct Routed {
	binding: ServerBinding,
	hooks: ReplacedMessageHooks,
	replace: ReplaceUserMessageFn,
}

/// The message taken, from its `UserMessageBegin` until its `MessageEnd`.
struct TakenMessage {
	id: c_int,

	/// The entity index of each client the filter listed.
	recipients: Vec<c_int>,

	/// Whether the filter sends reliably.
	reliable: bool,
}

impl MetamodApi<'_> {
	/// Takes over the user messages of the types `types` sent through `engine`.
	///
	/// # Safety
	///
	/// `engine` must be live, its vtable must hold functions of the signatures
	/// [`MessageEnd`] and [`UserMessageBegin`] at their slots, and they must stay
	/// loaded until Metamod unloads the plugin.
	pub(crate) unsafe fn install_replaced_messages(
		self,
		engine: NonNull<sys::IVEngineServer>,
		binding: ServerBinding,
		types: Vec<c_int>,
		replace: ReplaceUserMessageFn,
	) -> Result<ReplacedMessageHooks, HookError> {
		if ROUTE.installed(self) {
			return Err(HookError::AlreadyInstalled);
		}

		let target = HookTarget::instance(engine);

		ROUTE.state.set(None);
		ROUTE.open.take();
		*ROUTE.types.borrow_mut() = types;

		// The hook that ends messages comes first: KHook can add hooks late, from
		// its worker, and a taken message must not miss its end.
		//
		// SAFETY: As the caller promises.
		let end = unsafe { self.add_hook(MESSAGE_END, target, HookTiming::Pre, &ROUTE) }?;

		// SAFETY: As above.
		let begin =
			match unsafe { self.add_hook(USER_MESSAGE_BEGIN, target, HookTiming::Pre, &ROUTE) } {
				Ok(begin) => begin,

				Err(error) => {
					self.remove_hook(end);
					return Err(error);
				}
			};

		let hooks = ReplacedMessageHooks {
			hooks: [end, begin],
		};

		ROUTE.state.set(Some(Routed {
			binding,
			hooks,
			replace,
		}));
		Ok(hooks)
	}

	/// Takes over the user messages named `names` that the server sends, so
	/// that the game's are never sent, and `replace` sends what replaces each;
	/// see the [module documentation](crate::hooks::replaced_message).
	///
	/// This hooks `IVEngineServer::MessageEnd` and `UserMessageBegin` before
	/// the calls. Fails with [`HookError::InvalidArgument`] if the server's
	/// engine or game is missing, or the game registered no message by one of
	/// the names. Installing again while the hooks are installed returns
	/// [`HookError::AlreadyInstalled`]; removing them allows replacement.
	pub fn replace_user_messages(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		names: &[&CStr],
		replace: ReplaceUserMessageFn,
	) -> Result<ReplacedMessageHooks, HookError> {
		let engine = server
			.valve_engine()
			.map_err(|_| HookError::InvalidArgument)?;
		let engine = NonNull::new(engine.as_ptr()).ok_or(HookError::InvalidArgument)?;
		let game = server
			.server_game_dll()
			.map_err(|_| HookError::InvalidArgument)?;
		let mut types = Vec::with_capacity(names.len());

		for &name in names {
			let registered = game
				.user_messages()
				.find(|registered| registered.name.as_c_str() == name)
				.ok_or(HookError::InvalidArgument)?;

			types.push(c_int::try_from(registered.index).map_err(|_| HookError::InvalidArgument)?);
		}

		// SAFETY: The engine's interface lives as long as the engine, which
		// outlives the plugin, and its vtable holds the two functions at their
		// slots, which the generated binding checks.
		unsafe { self.install_replaced_messages(engine, binding, types, replace) }
	}
}
