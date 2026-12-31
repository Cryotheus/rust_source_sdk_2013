//! Hooks on C++ virtual functions, through the hooking library of whichever
//! Metamod:Source runs the plugin: SourceHook in 1.12 builds 1226 through 1232,
//! and KHook in 2.0 builds 1469 through 1496.
//!
//! A [`VirtualFunction`] names a function by its vtable slot and
//! [`Signature`], like SourceHook's `SH_DECL_MANUALHOOK` and KHook's
//! `Virtual`. [`MetamodApi::add_hook`] runs a [`Handler`] before or after each
//! call of the function that a [`HookTarget`] applies to, and the handler's
//! [`HookAction`] decides what the call does.
//!
//! A [`DetouredFunction`] names a function the game calls directly, by its
//! address and [`Signature`], like KHook's `Function`.
//! [`MetamodApi::add_function_hook`] runs a handler for each call of it, which
//! only KHook can do: with SourceHook it fails with
//! [`HookError::DetourUnsupported`].
//!
//! # Behavior on both libraries
//!
//! - Handlers run only for calls on the server's main thread, the one Metamod
//!   runs the plugin on. Calls from other threads go to the function as if
//!   the plugin had no hooks on it.
//! - Handlers stop running while the plugin is paused, and once it unloads.
//! - Each hooked function has one hook of the library's per timing, which
//!   runs all of the plugin's handlers of that timing. Metamod removes the
//!   hooks left as it unloads the plugin, before unloading the library.
//! - Removing a hook stops its handler at once. Once a vtable slot has no
//!   handler of a timing left, the library's hook of that timing leaves the
//!   slot, and the next handler installs it again. This is done under
//!   SourceHook, and under KHook in Metamod 2.0 builds 1490 through 1496, which
//!   report their build through the `metamod_version` console variable to
//!   plugins built with the `sdk` feature. There, KHook removes the hook from
//!   its own thread shortly after, and keeps a detour on the slot, which costs
//!   far less than the hook. The build is the count of commits Metamod was built from, so a
//!   custom build of the same count is taken for the official one.
//! - Other 2.0 builds keep the library's hook until the plugin unloads: those
//!   before 1490 mishandle a plugin that removed hooks of its own, and later
//!   ones are not known to cope yet. There, each call still goes through the
//!   hook, which finds no handler and calls the function, and that costs a
//!   little on every call of a function the game calls very often.
//! - Putting the library's hook back is not free under KHook. Each time, the
//!   plugin keeps a few bytes for good, and Metamod remembers one more hook
//!   until the plugin unloads. Before build 1493, KHook's worker thread
//!   inserts the hook, and it inserts one waiting hook, of any plugin's, every
//!   5 milliseconds or more, so the new handler misses the calls made until
//!   then. From build 1493, that is so only for a function that is running as
//!   the hook is added, and KHook inserts other hooks at once. A plugin that
//!   often removes the last handler of a function and adds one again should
//!   keep one handler on it instead.
//! - A handler that removes the last hook of its own function's timing leaves
//!   the library's hook in place until the plugin next adds or removes a hook
//!   outside the handlers of that function.
//! - Detoured functions keep their hooks until the plugin removes them all
//!   with [`MetamodApi::remove_function_hooks`].
//! - Of a plugin's handlers on one function, the greatest action decides the
//!   call, with the value of the last one that overrode or superseded it.
//!
//! # Differences
//!
//! - KHook has no [`HookAction::Handled`], and ignores it.
//! - KHook does not report what other plugins' hooks did before the function
//!   runs, so [`HookCall::superseded`] cannot tell there.
//! - Between plugins, SourceHook returns the value of the last hook that
//!   overrode or superseded the call, and KHook that of the first hook with
//!   the greatest action.
//! - SourceHook's hook loop is not safe to run on two threads at once, so on
//!   other threads this library's hooks call the original function without
//!   entering it. Other plugins' SourceHook hooks on the same function are
//!   skipped there too when SourceHook patched the slot with one of this
//!   library's hook functions, and enter the loop as they always do when it
//!   patched it with theirs.

/// An array of `function::<0>` up to `function::<127>`, one per SourceHook hook
/// manager.
macro_rules! hook_managers {
	($($function:tt)*) => {
		[
			$($function)*::<0>, $($function)*::<1>, $($function)*::<2>, $($function)*::<3>,
			$($function)*::<4>, $($function)*::<5>, $($function)*::<6>, $($function)*::<7>,
			$($function)*::<8>, $($function)*::<9>, $($function)*::<10>, $($function)*::<11>,
			$($function)*::<12>, $($function)*::<13>, $($function)*::<14>, $($function)*::<15>,
			$($function)*::<16>, $($function)*::<17>, $($function)*::<18>, $($function)*::<19>,
			$($function)*::<20>, $($function)*::<21>, $($function)*::<22>, $($function)*::<23>,
			$($function)*::<24>, $($function)*::<25>, $($function)*::<26>, $($function)*::<27>,
			$($function)*::<28>, $($function)*::<29>, $($function)*::<30>, $($function)*::<31>,
			$($function)*::<32>, $($function)*::<33>, $($function)*::<34>, $($function)*::<35>,
			$($function)*::<36>, $($function)*::<37>, $($function)*::<38>, $($function)*::<39>,
			$($function)*::<40>, $($function)*::<41>, $($function)*::<42>, $($function)*::<43>,
			$($function)*::<44>, $($function)*::<45>, $($function)*::<46>, $($function)*::<47>,
			$($function)*::<48>, $($function)*::<49>, $($function)*::<50>, $($function)*::<51>,
			$($function)*::<52>, $($function)*::<53>, $($function)*::<54>, $($function)*::<55>,
			$($function)*::<56>, $($function)*::<57>, $($function)*::<58>, $($function)*::<59>,
			$($function)*::<60>, $($function)*::<61>, $($function)*::<62>, $($function)*::<63>,
			$($function)*::<64>, $($function)*::<65>, $($function)*::<66>, $($function)*::<67>,
			$($function)*::<68>, $($function)*::<69>, $($function)*::<70>, $($function)*::<71>,
			$($function)*::<72>, $($function)*::<73>, $($function)*::<74>, $($function)*::<75>,
			$($function)*::<76>, $($function)*::<77>, $($function)*::<78>, $($function)*::<79>,
			$($function)*::<80>, $($function)*::<81>, $($function)*::<82>, $($function)*::<83>,
			$($function)*::<84>, $($function)*::<85>, $($function)*::<86>, $($function)*::<87>,
			$($function)*::<88>, $($function)*::<89>, $($function)*::<90>, $($function)*::<91>,
			$($function)*::<92>, $($function)*::<93>, $($function)*::<94>, $($function)*::<95>,
			$($function)*::<96>, $($function)*::<97>, $($function)*::<98>, $($function)*::<99>,
			$($function)*::<100>, $($function)*::<101>, $($function)*::<102>, $($function)*::<103>,
			$($function)*::<104>, $($function)*::<105>, $($function)*::<106>, $($function)*::<107>,
			$($function)*::<108>, $($function)*::<109>, $($function)*::<110>, $($function)*::<111>,
			$($function)*::<112>, $($function)*::<113>, $($function)*::<114>, $($function)*::<115>,
			$($function)*::<116>, $($function)*::<117>, $($function)*::<118>, $($function)*::<119>,
			$($function)*::<120>, $($function)*::<121>, $($function)*::<122>, $($function)*::<123>,
			$($function)*::<124>, $($function)*::<125>, $($function)*::<126>, $($function)*::<127>,
		]
	};
}

mod khook;
mod signature;
mod site;
mod sourcehook;
pub mod timing;

#[cfg(test)]
#[path = "../tests/hook.rs"]
mod tests;

use crate::MetamodApi;
use crate::sys::sourcehook::{ISourceHook, MetaRes};
use site::Registry;
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::marker::PhantomData;
use std::mem::size_of;
use std::num::NonZeroU64;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

pub use signature::{HookArg, HookReturn, Signature};

/// How a call reached a handler, for its queries.
#[derive(Debug, Clone, Copy)]
enum CallBackend {
	SourceHook(NonNull<ISourceHook>),
	KHook,
}

/// A function the game calls directly rather than through a vtable, by its
/// address and [`Signature`]: like KHook's `Function`.
///
/// Every call of it reaches the handlers, whatever object it is on, except the
/// calls the compiler inlined into other functions. A member function takes its
/// object as [`Signature::This`].
#[derive(Debug, Clone, Copy)]
pub struct DetouredFunction<S: Signature> {
	address: NonNull<c_void>,
	_signature: PhantomData<fn() -> S>,
}

impl<S: Signature> DetouredFunction<S> {
	/// The function whose entry is at `address`.
	///
	/// # Safety
	///
	/// `address` must be the entry of a function of the C++ type `S` stands for,
	/// in a module that stays loaded until Metamod unloads the plugin, and not
	/// one the compiler merged with another.
	pub const unsafe fn new(address: NonNull<c_void>) -> Self {
		Self {
			address,
			_signature: PhantomData,
		}
	}

	pub const fn address(self) -> NonNull<c_void> {
		self.address
	}
}

/// Runs for the calls of a hooked function. Implemented for functions and
/// closures of the same signature as [`Handler::call`].
pub trait Handler<S: Signature>: 'static {
	/// Called for each call on the server's main thread, before or after the
	/// function, as the hook was installed. A panic is caught, and counts as
	/// [`HookAction::Ignore`].
	fn call(&self, call: &HookCall<'_, S>) -> HookAction<S::Output>;

	/// The handler's name in [`timing`]'s times: by default, its type's.
	fn name(&self) -> &'static str {
		std::any::type_name::<Self>()
	}
}

impl<S, F> Handler<S> for F
where
	S: Signature,
	F: Fn(&HookCall<'_, S>) -> HookAction<S::Output> + 'static,
{
	fn call(&self, call: &HookCall<'_, S>) -> HookAction<S::Output> {
		self(call)
	}
}

/// What a handler does with a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookAction<R> {
	/// Takes no action: SourceHook's `MRES_IGNORED`.
	Ignore,

	/// Did something, but lets the call proceed: SourceHook's `MRES_HANDLED`.
	/// KHook takes it as [`Self::Ignore`].
	Handled,

	/// Lets the function run, but returns this value instead.
	Override(R),

	/// Skips the function, if it has not run, and returns this value instead.
	Supersede(R),
}

impl<R> HookAction<R> {
	fn into_parts(self) -> (Level, Option<R>) {
		match self {
			Self::Ignore => (Level::Ignore, None),
			Self::Handled => (Level::Handled, None),
			Self::Override(value) => (Level::Override, Some(value)),
			Self::Supersede(value) => (Level::Supersede, Some(value)),
		}
	}
}

/// A call of a hooked function, as a [`Handler`] sees it.
pub struct HookCall<'call, S: Signature> {
	this: *mut S::This,
	args: S::Args,
	timing: HookTiming,
	backend: CallBackend,
	outcome: Cell<Outcome<S::Output>>,
	_call: PhantomData<&'call ()>,
}

impl<S: Signature> HookCall<'_, S> {
	fn new(this: *mut S::This, args: S::Args, timing: HookTiming, backend: CallBackend) -> Self {
		Self {
			this,
			args,
			timing,
			backend,
			outcome: Cell::new(Outcome::IGNORED),
			_call: PhantomData,
		}
	}

	/// The arguments after `this`.
	pub fn args(&self) -> S::Args {
		self.args
	}

	fn outcome(&self) -> Outcome<S::Output> {
		self.outcome.get()
	}

	fn record(&self, action: HookAction<S::Output>) {
		let mut outcome = self.outcome.get();
		let (level, value) = action.into_parts();

		outcome.level = outcome.level.max(level);

		if value.is_some() {
			outcome.value = value;
		}

		self.outcome.set(outcome);
	}

	/// What the call returns so far: the value an earlier hook overrode it
	/// with, or after the function ran, its own. `None` before either, and in
	/// a pre hook for a function returning nothing.
	pub fn return_value(&self) -> Option<S::Output> {
		let outcome = self.outcome.get();

		if outcome.level >= Level::Override {
			return outcome.value;
		}

		if size_of::<S::Output>() == 0 {
			return (self.timing == HookTiming::Post).then(signature::nothing);
		}

		let value = match self.backend {
			// SAFETY: SourceHook is running a delegate of this call's.
			CallBackend::SourceHook(sourcehook) => unsafe {
				sourcehook::return_value(sourcehook, self.timing)
			},

			// SAFETY: KHook is running a hook of this call's.
			CallBackend::KHook => unsafe { khook::return_value() },
		};

		// SAFETY: Either library keeps the hooked function's return value, of
		// this signature's type, for as long as the call runs.
		NonNull::new(value.cast_mut())
			.map(|value| unsafe { value.cast::<S::Output>().read_unaligned() })
	}

	/// In a pre hook, whether a hook that ran before this one superseded the
	/// call, so that the function will not run. `None` in a post hook, or if
	/// the hooking library cannot tell: KHook reports nothing about other
	/// plugins' hooks.
	pub fn superseded(&self) -> Option<bool> {
		if self.timing == HookTiming::Post {
			return None;
		}

		if self.outcome.get().level == Level::Supersede {
			return Some(true);
		}

		match self.backend {
			// SAFETY: SourceHook is running a delegate of this call's.
			CallBackend::SourceHook(sourcehook) => {
				Some(unsafe { sourcehook::status(sourcehook) } >= MetaRes::SUPERCEDE)
			}

			CallBackend::KHook => None,
		}
	}

	/// The object the function was called on.
	pub fn this(&self) -> *mut S::This {
		self.this
	}

	pub fn timing(&self) -> HookTiming {
		self.timing
	}
}

/// Why a hook could not be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HookError {
	#[error(
		"hooks can only be installed while Metamod runs the plugin, and with a hooking library"
	)]
	NotBound,

	#[error("the hook is already installed")]
	AlreadyInstalled,

	#[error("Metamod's hooking library refused the hook")]
	Refused,

	#[error("the hook was given invalid arguments")]
	InvalidArgument,

	#[error("this Metamod version is not supported")]
	Unsupported,

	#[error("the function is already hooked with another signature")]
	SignatureMismatch,

	#[error("too many virtual functions are hooked")]
	TooManyFunctions,

	#[error("this hooking library hooks only virtual functions")]
	DetourUnsupported,
}

/// Identifies an installed hook, for [`MetamodApi::remove_hook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HookId(NonZeroU64);

impl HookId {
	fn next() -> Self {
		static NEXT: AtomicU64 = AtomicU64::new(1);

		Self(NonZeroU64::new(NEXT.fetch_add(1, Ordering::Relaxed)).expect("hook IDs ran out"))
	}
}

/// The calls a hook applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HookTarget(Target);

impl HookTarget {
	/// Calls on every object sharing `object`'s vtable: objects of its class,
	/// but not of the classes derived from it, which have vtables of their own.
	pub fn class_of<T>(object: NonNull<T>) -> Self {
		Self(Target::ClassOf(object.cast()))
	}

	/// Calls on `object` alone.
	pub fn instance<T>(object: NonNull<T>) -> Self {
		Self(Target::Instance(object.cast()))
	}

	/// Calls through `vtable`: on every object of the class it belongs to.
	pub fn vtable(vtable: NonNull<*mut c_void>) -> Self {
		Self(Target::Vtable(vtable))
	}

	/// The vtable the calls go through, and the object they must be on.
	///
	/// # Safety
	///
	/// For an object target, that object must be live. For a direct vtable
	/// target, the table must be live; no instance is required.
	unsafe fn resolve(self) -> Option<(NonNull<*mut c_void>, Option<NonNull<c_void>>)> {
		// SAFETY: As the caller promises, a polymorphic object starts with its
		// vtable pointer.
		let vtable_of = |object: NonNull<c_void>| unsafe {
			NonNull::new(object.cast::<*mut *mut c_void>().read())
		};

		match self.0 {
			Target::ClassOf(object) => Some((vtable_of(object)?, None)),
			Target::Instance(object) => Some((vtable_of(object)?, Some(object))),
			Target::Vtable(vtable) => Some((vtable, None)),
		}
	}
}

/// When a handler runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookTiming {
	/// Before the function, which it may supersede.
	Pre,

	/// After the function, or after it was superseded.
	Post,
}

/// The greatest of [`HookAction`]'s levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
	Ignore,
	Handled,
	Override,
	Supersede,
}

/// What a site's handlers decided for a call, so far.
#[derive(Debug, Clone, Copy)]
struct Outcome<R> {
	level: Level,
	value: Option<R>,
}

impl<R> Outcome<R> {
	const IGNORED: Self = Self {
		level: Level::Ignore,
		value: None,
	};
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
	ClassOf(NonNull<c_void>),
	Instance(NonNull<c_void>),
	Vtable(NonNull<*mut c_void>),
}

/// A virtual function by its vtable slot and [`Signature`]: like SourceHook's
/// `SH_DECL_MANUALHOOK`, or KHook's `Virtual` by index.
///
/// The slot counts from 0 in the vtable `this` points to. A class's slots can
/// differ between the ABIs: MSVC groups overloads in reverse order, and gives a
/// virtual destructor one slot where the Itanium ABI gives two.
#[derive(Debug, Clone, Copy)]
pub struct VirtualFunction<S: Signature> {
	index: usize,
	_signature: PhantomData<fn() -> S>,
}

impl<S: Signature> VirtualFunction<S> {
	pub const fn new(index: usize) -> Self {
		Self {
			index,
			_signature: PhantomData,
		}
	}

	pub const fn index(self) -> usize {
		self.index
	}
}

impl MetamodApi<'_> {
	/// Runs `handler` for the calls of `function`, before or after each as
	/// `timing` says.
	///
	/// The hook lasts until [removed](Self::remove_hook), or until Metamod
	/// unloads the plugin. It is installed by detouring the function, which
	/// only KHook does: SourceHook fails with [`HookError::DetourUnsupported`].
	/// As for [`Self::add_hook`], KHook adds the hook from a worker thread when
	/// the function is already detoured, so the hook can miss the calls made in
	/// the meantime.
	pub fn add_function_hook<S: Signature>(
		self,
		function: DetouredFunction<S>,
		timing: HookTiming,
		handler: &'static dyn Handler<S>,
	) -> Result<HookId, HookError> {
		let mut registry = Registry::bind(self)?;
		let site = registry.function_site::<S>(function.address())?;

		if !site.installed(timing) {
			// SAFETY: As `DetouredFunction::new` promises, the function is of the
			// site's signature.
			unsafe { registry.install(site, timing) }?;
		}

		let id = HookId::next();

		site.push(id, timing, None, handler);
		registry.release_emptied();
		Ok(id)
	}

	/// Runs `handler` for the calls of `function` that `target` applies to.
	///
	/// The hook lasts until [removed](Self::remove_hook), or until Metamod
	/// unloads the plugin. It is installed on the vtable the target goes
	/// through. When KHook has already detoured the function's slot, for another
	/// plugin, for this plugin's hooks of the other [`HookTiming`], or for an
	/// earlier hook of this plugin's that was removed, it adds the hook from a
	/// worker thread. The worker inserts one waiting hook, of any plugin's,
	/// every 5 milliseconds or more, and puts a hook back in the queue while
	/// the function is being called, so the hook can miss the calls made in the
	/// meantime, for longer when many hooks wait.
	///
	/// # Safety
	///
	/// For an object target, that object must be live. For a direct vtable
	/// target, the table must be live; no instance is required. The table must
	/// hold, at `function`'s slot, a function of the C++ type `S` stands for.
	/// The vtable and function must stay loaded until Metamod unloads the plugin.
	pub unsafe fn add_hook<S: Signature>(
		self,
		function: VirtualFunction<S>,
		target: HookTarget,
		timing: HookTiming,
		handler: &'static dyn Handler<S>,
	) -> Result<HookId, HookError> {
		// SAFETY: As the caller promises.
		let (vtable, instance) = unsafe { target.resolve() }.ok_or(HookError::InvalidArgument)?;
		let mut registry = Registry::bind(self)?;
		let site = registry.site::<S>(vtable, function.index())?;

		if !site.installed(timing) {
			// SAFETY: As the caller promises, the slot holds a function of the
			// site's signature.
			unsafe { registry.install(site, timing) }?;
		}

		let id = HookId::next();

		site.push(id, timing, instance, handler);
		registry.release_emptied();
		Ok(id)
	}

	/// Whether the hook is installed, for this load of the plugin.
	pub fn has_hook(self, id: HookId) -> bool {
		Registry::current(self).is_some_and(|registry| registry.contains(id))
	}

	/// The function `target`'s vtable held at `function`'s slot before any
	/// hook: calling it skips every plugin's hooks.
	///
	/// # Safety
	///
	/// As for [`Self::add_hook`].
	pub unsafe fn original_function<S: Signature>(
		self,
		function: VirtualFunction<S>,
		target: HookTarget,
	) -> Result<S, HookError> {
		// SAFETY: As the caller promises.
		let (vtable, _) = unsafe { target.resolve() }.ok_or(HookError::InvalidArgument)?;
		let index = c_int::try_from(function.index()).map_err(|_| HookError::InvalidArgument)?;
		let registry = Registry::bind(self)?;

		// SAFETY: As the caller promises, the vtable is live and has the slot.
		let original = unsafe { registry.original(vtable, index) };

		NonNull::new(original)
			.map(S::from_address)
			.ok_or(HookError::InvalidArgument)
	}

	/// Removes every hook of a [`DetouredFunction`], and the detours themselves.
	///
	/// Call it in the plugin's `Unload`, before it returns. Metamod 2.0 builds
	/// before 1474 keep no record of the hooks of detoured functions, which would
	/// stay installed and call into the unloaded library, so there the call is
	/// needed. From build 1474, Metamod removes them itself as it unloads the
	/// plugin, and the call is a plugin removing hooks of its own, which only
	/// builds 1490 through 1496 are known to cope with: build 1474 then never
	/// unloads the library, and builds 1475 through 1489 can skip hooks, leave
	/// the library loaded, or crash as they unload it. Does nothing under
	/// SourceHook, which installs none. Hooks added afterwards install new
	/// detours.
	pub fn remove_function_hooks(self) {
		if let Some(mut registry) = Registry::current(self) {
			registry.remove_detours();
		}
	}

	/// Stops the hook's handler. Returns whether the hook was installed, for
	/// this load of the plugin.
	///
	/// When no handler of its timing is left on its vtable slot, the hooking
	/// library's hook leaves the slot where the library allows it, as the
	/// [module](self) describes, with what putting it back costs.
	pub fn remove_hook(self, id: HookId) -> bool {
		Registry::current(self).is_some_and(|registry| registry.remove(id))
	}
}
