//! Sizing a rocket launcher rocket's blast, rocket by rocket.
//! `CTFBaseRocket::GetRadius` takes TF2's reach, a rocket's 146 units
//! (`TF_ROCKET_RADIUS`) times its launcher's `mult_explosion_radius`; a post
//! hook hands the callback the rocket and the reach TF2 found, and returns
//! what it answers instead. TF2 reads it as the rocket explodes, for the
//! radius damage it deals, so the answer can depend on whatever fired the
//! rocket rather than on the weapon it names its launcher.
//!
//! Only `tf_projectile_rocket`'s table (`CTFProjectile_Rocket`) is hooked:
//! other rockets, such as a sentry's or the Cow Mangler's, keep TF2's reach.
//! Dropping the handle does not remove the hook; pausing or unloading the
//! plugin stops its routing.

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::entities::Entity;
use source_sdk_2013::raw::tf2::projectiles::{ROCKET_GET_RADIUS_SLOT, RocketRadiusFn};
use source_sdk_2013::tf2::class_targets::ClassTargets;
use source_sdk_2013::{Game, Server, ServerBinding};
use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::rc::Rc;

/// Answers how far a rocket's blast reaches, given the rocket and the reach
/// TF2 found. Answering the given reach leaves it as it is.
pub type RocketRadiusTuningFn = for<'s> fn(Server<'s>, Entity<'s>, f32) -> f32;

const GET_RADIUS: VirtualFunction<RocketRadiusFn> = VirtualFunction::new(ROCKET_GET_RADIUS_SLOT);

/// The rocket launcher rocket's class, whose table is hooked.
const ROCKET_CLASS: &str = "CTFProjectile_Rocket";

static ROUTE: RadiusRoute = RadiusRoute {
	state: Cell::new(None),
};

struct RadiusRoute {
	state: Cell<Option<Routed>>,
}

impl Handler<RocketRadiusFn> for RadiusRoute {
	fn call(&self, call: &HookCall<'_, RocketRadiusFn>) -> HookAction<f32> {
		let (Some(route), Some(rocket), Some(native)) = (
			self.state.get(),
			NonNull::new(call.this()),
			call.return_value(),
		) else {
			return HookAction::Ignore;
		};
		let scope = ();
		// SAFETY: The hook runs during a live rocket method on the main thread;
		// registration bound it to this server's generation.
		let server = unsafe { route.binding.server(&scope) };
		// SAFETY: The native method's receiver is the live rocket.
		let rocket = unsafe { Entity::from_live(server, rocket) };

		match catch_unwind(AssertUnwindSafe(|| {
			(route.callback)(server, rocket, native)
		})) {
			Ok(tuned)
				if tuned.is_finite() && tuned >= 0.0 && tuned.to_bits() != native.to_bits() =>
			{
				HookAction::Override(tuned)
			}

			Ok(_) | Err(_) => HookAction::Ignore,
		}
	}
}

// SAFETY: Installation and dispatch are restricted to the server's main thread.
// The route is copied before calling user code; no Cell borrow crosses it.
unsafe impl Sync for RadiusRoute {}

/// The registered rocket radius hook.
#[must_use = "retain the hook to support explicitly removing it"]
#[derive(Debug)]
pub struct RocketRadiusHook {
	hook: HookId,
	_not_thread_safe: PhantomData<Rc<()>>,
}

impl RocketRadiusHook {
	/// Removes this generation's hook, without clearing a newer route.
	pub fn remove(self, api: MetamodApi<'_>) {
		api.remove_hook(self.hook);

		if ROUTE
			.state
			.get()
			.is_some_and(|routed| routed.hook == self.hook)
		{
			ROUTE.state.set(None);
		}
	}
}

/// Why the rocket radius hook could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum RocketRadiusHookError {
	/// Metamod refused the hook. [`HookError::AlreadyInstalled`] means the
	/// rockets are already hooked.
	#[error(transparent)]
	Hook(#[from] HookError),

	/// The game module has no `CTFProjectile_Rocket` vtable.
	#[error("the game has no `{ROCKET_CLASS}`")]
	NotFound,

	/// The server is not Team Fortress 2's.
	#[error("the server is not Team Fortress 2's")]
	WrongGame,
}

#[derive(Clone, Copy)]
struct Routed {
	binding: ServerBinding,
	callback: RocketRadiusTuningFn,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Hooks rocket launcher rockets' blast radius getter after TF2's own, so
	/// that `callback` answers how far each rocket's blast reaches. A callback
	/// that panics, or answers no finite, nonnegative number, leaves TF2's
	/// reach.
	///
	/// # Safety
	///
	/// `targets` and `binding` must describe the same live TF2 module. Its
	/// `CTFProjectile_Rocket` primary vtable must have the generated
	/// no-argument float `GetRadius` method at its slot, called on rockets,
	/// and remain loaded until plugin unload. RTTI and the generated signature
	/// do not independently prove binary identity. Callbacks must defer entity
	/// deletion as `Server::new` requires.
	pub unsafe fn hook_rocket_radius(
		self,
		targets: &ClassTargets<'_>,
		binding: ServerBinding,
		callback: RocketRadiusTuningFn,
	) -> Result<RocketRadiusHook, RocketRadiusHookError> {
		let vtable = targets
			.find_all(&[ROCKET_CLASS], ROCKET_GET_RADIUS_SLOT)
			.pop()
			.flatten()
			.ok_or(RocketRadiusHookError::NotFound)?;

		// SAFETY: The caller supplies the live module and generated ABI above.
		unsafe { self.install_rocket_radius(vtable.as_ptr(), binding, callback) }
	}

	/// # Safety
	///
	/// The table remains live and contains [`RocketRadiusFn`] at its generated
	/// slot, on rockets with a primary entity base.
	unsafe fn install_rocket_radius(
		self,
		vtable: NonNull<*mut c_void>,
		binding: ServerBinding,
		callback: RocketRadiusTuningFn,
	) -> Result<RocketRadiusHook, RocketRadiusHookError> {
		if binding.game() != Game::TeamFortress2 {
			return Err(RocketRadiusHookError::WrongGame);
		}

		if ROUTE
			.state
			.get()
			.is_some_and(|routed| self.has_hook(routed.hook))
		{
			return Err(HookError::AlreadyInstalled.into());
		}

		// SAFETY: As promised by the caller for this exact generated slot.
		let hook = unsafe {
			self.add_hook(
				GET_RADIUS,
				HookTarget::vtable(vtable),
				HookTiming::Post,
				&ROUTE,
			)
		}?;

		ROUTE.state.set(Some(Routed {
			binding,
			callback,
			hook,
		}));

		Ok(RocketRadiusHook {
			hook,
			_not_thread_safe: PhantomData,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::test_support::harness::{Harness, on_both};
	use crate::test_support::server::{no_interfaces, tf2_binding};
	use source_sdk_2013::sys;

	thread_local! {
		static TUNED: Cell<usize> = const { Cell::new(0) };
		static ANSWER: Cell<f32> = const { Cell::new(43.8) };
		static PANIC: Cell<bool> = const { Cell::new(false) };
	}

	#[repr(C)]
	struct NativeRocket {
		vtable: *mut *mut c_void,
	}

	impl NativeRocket {
		fn ptr(&mut self) -> *mut sys::CBaseEntity {
			std::ptr::from_mut(self).cast()
		}
	}

	fn callback(_: Server<'_>, rocket: Entity<'_>, native: f32) -> f32 {
		assert!(!PANIC.get(), "fixture callback panic");

		if rocket.as_ptr().addr() == TUNED.get() {
			ANSWER.get()
		} else {
			native
		}
	}

	unsafe extern "C" fn native_radius(_: *mut sys::CBaseEntity) -> f32 {
		146.0
	}

	#[test]
	fn only_the_tuned_rocket_changes_and_a_bad_answer_keeps_tf2s_reach() {
		on_both(|harness| {
			let vtable = table();
			// SAFETY: The leaked mock table holds the generated float signature at the slot.
			let hook = unsafe {
				harness
					.api()
					.install_rocket_radius(vtable, tf2_binding(no_interfaces), callback)
			}
			.unwrap();
			let mut tuned = NativeRocket {
				vtable: vtable.as_ptr(),
			};
			let mut stock = NativeRocket {
				vtable: vtable.as_ptr(),
			};

			TUNED.set(tuned.ptr().addr());
			ANSWER.set(43.8);
			PANIC.set(false);

			assert_eq!(radius(harness, &mut tuned), 43.8);
			assert_eq!(radius(harness, &mut stock), 146.0);

			for answer in [f32::NAN, f32::INFINITY, -1.0] {
				ANSWER.set(answer);
				assert_eq!(radius(harness, &mut tuned), 146.0);
			}

			ANSWER.set(43.8);
			PANIC.set(true);
			assert_eq!(radius(harness, &mut tuned), 146.0);
			PANIC.set(false);

			hook.remove(harness.api());
			assert_eq!(radius(harness, &mut tuned), 146.0);
		});
	}

	fn radius(harness: &Harness, rocket: &mut NativeRocket) -> f32 {
		harness.call::<RocketRadiusFn>(rocket.ptr(), ROCKET_GET_RADIUS_SLOT, ())
	}

	fn table() -> NonNull<*mut c_void> {
		let slots = vec![native_radius as *mut c_void; ROCKET_GET_RADIUS_SLOT + 1];

		NonNull::new(Vec::leak(slots).as_mut_ptr()).unwrap()
	}
}
