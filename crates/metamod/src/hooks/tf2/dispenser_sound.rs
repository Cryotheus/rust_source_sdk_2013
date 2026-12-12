//! Silencing a stock dispenser's idle hum, before
//! `CObjectDispenser::PlayActiveSound` starts it.
//!
//! TF2 starts the looping hum (`Building_Dispenser.Idle`) from `OnGoActive`
//! each time a dispenser goes active: as it finishes building, an upgrade or
//! a redeploy. Skipping the call leaves that dispenser silent until it next
//! goes active. Its other sounds, such as refilling its metal
//! (`Building_Dispenser.GenerateMetal`) and handing out ammunition, play as
//! usual.
//!
//! Derived cart and robot dispensers are deliberately not registered. A
//! callback panic lets the hum play. Hooks last through level changes until
//! removed or the plugin unloads; they are inactive while the plugin is
//! paused, and dropping the handle does not remove them.

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::entities::Entity;
use source_sdk_2013::raw::tf2::dispenser_hooks::{PLAY_ACTIVE_SOUND_SLOT, PlayActiveSoundFn};
use source_sdk_2013::tf2::buildings::{BuildingClass, BuildingVtableError};
use source_sdk_2013::tf2::class_targets::ClassTargets;
use source_sdk_2013::{Game, Server, ServerBinding};
use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::rc::Rc;

/// A callback-scoped stock dispenser about to start its idle hum.
pub type DispenserHumFn = for<'s> fn(Server<'s>, Entity<'s>) -> DispenserHumAction;

const PLAY_ACTIVE_SOUND: VirtualFunction<PlayActiveSoundFn> =
	VirtualFunction::new(PLAY_ACTIVE_SOUND_SLOT);

static ROUTE: HumRoute = HumRoute {
	state: Cell::new(None),
};

/// Whether a dispenser starts its idle hum.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DispenserHumAction {
	/// Let TF2 start it, as usual.
	#[default]
	Play,
	/// Skip the call: the dispenser stays silent until it next goes active.
	Silence,
}

/// The registered stock-dispenser idle hum hook.
#[must_use = "retain the hook to support explicitly removing it"]
#[derive(Debug)]
pub struct DispenserHumHook {
	hook: HookId,
	_not_thread_safe: PhantomData<Rc<()>>,
}

impl DispenserHumHook {
	/// Removes this generation's hook, without clearing a newer route.
	pub fn remove(self, api: MetamodApi<'_>) {
		api.remove_hook(self.hook);
		if ROUTE
			.state
			.get()
			.is_some_and(|route| route.hook == self.hook)
		{
			ROUTE.state.set(None);
		}
	}
}

/// Why the dispenser idle hum hook could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum DispenserHumHookError {
	/// Metamod refused registration, or this plugin already installed the hook.
	#[error(transparent)]
	Hook(#[from] HookError),
	/// The dispenser class could not be found, or the binding is for another game.
	#[error(transparent)]
	Target(#[from] BuildingVtableError),
}

struct HumRoute {
	state: Cell<Option<RoutedHum>>,
}

impl Handler<PlayActiveSoundFn> for HumRoute {
	fn call(&self, call: &HookCall<'_, PlayActiveSoundFn>) -> HookAction<()> {
		if call.superseded() == Some(true) {
			return HookAction::Ignore;
		}
		let Some(route) = self.state.get() else {
			return HookAction::Ignore;
		};
		let Some(building) = NonNull::new(call.this()) else {
			return HookAction::Ignore;
		};
		let scope = ();
		// SAFETY: The hook is invoked during a live stock-dispenser method on
		// the main thread; registration bound it to this server's generation.
		let server = unsafe { route.binding.server(&scope) };
		// SAFETY: The native method's receiver is the live stock dispenser.
		let building = unsafe { Entity::from_live(server, building) };
		match catch_unwind(AssertUnwindSafe(|| (route.callback)(server, building))) {
			Ok(DispenserHumAction::Silence) => HookAction::Supersede(()),
			Ok(DispenserHumAction::Play) | Err(_) => HookAction::Ignore,
		}
	}
}

// SAFETY: Installation and dispatch are restricted to the server's main thread.
// The route is copied before calling user code; no Cell borrow crosses it.
unsafe impl Sync for HumRoute {}

#[derive(Clone, Copy)]
struct RoutedHum {
	binding: ServerBinding,
	callback: DispenserHumFn,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Runs `callback` before a stock dispenser starts its idle hum, which may
	/// keep it silent (see the module).
	///
	/// Install once, such as while loading; an installed hook returns
	/// [`HookError::AlreadyInstalled`]. The callback must defer entity deletion
	/// as [`Server::new`] requires.
	///
	/// # Safety
	///
	/// `targets` and `binding` must describe the same live TF2 module. Its
	/// CObjectDispenser primary vtable must hold `void PlayActiveSound()` at
	/// [`PLAY_ACTIVE_SOUND_SLOT`] and remain loaded until plugin unload. RTTI
	/// and the generated signature do not independently prove binary identity.
	pub unsafe fn hook_dispenser_hum(
		self,
		targets: &ClassTargets<'_>,
		binding: ServerBinding,
		callback: DispenserHumFn,
	) -> Result<DispenserHumHook, DispenserHumHookError> {
		if binding.game() != Game::TeamFortress2 {
			return Err(BuildingVtableError::WrongGame.into());
		}
		if hum_hooked(self) {
			return Err(HookError::AlreadyInstalled.into());
		}
		let vtable = targets
			.find_all(&[BuildingClass::Dispenser.name()], PLAY_ACTIVE_SOUND_SLOT)
			.pop()
			.flatten()
			.ok_or(BuildingVtableError::NotFound(BuildingClass::Dispenser))?;
		// SAFETY: The caller supplies the live module and generated ABI above.
		unsafe { self.install_dispenser_hum(vtable.as_ptr(), binding, callback) }
	}

	/// # Safety
	///
	/// The table remains live and holds a [`PlayActiveSoundFn`] at its
	/// generated slot, on stock dispenser objects with a primary entity base.
	unsafe fn install_dispenser_hum(
		self,
		vtable: NonNull<*mut c_void>,
		binding: ServerBinding,
		callback: DispenserHumFn,
	) -> Result<DispenserHumHook, DispenserHumHookError> {
		if binding.game() != Game::TeamFortress2 {
			return Err(BuildingVtableError::WrongGame.into());
		}
		if hum_hooked(self) {
			return Err(HookError::AlreadyInstalled.into());
		}
		// SAFETY: As promised by the caller for this exact generated slot.
		let hook = unsafe {
			self.add_hook(
				PLAY_ACTIVE_SOUND,
				HookTarget::vtable(vtable),
				HookTiming::Pre,
				&ROUTE,
			)
		}?;
		ROUTE.state.set(Some(RoutedHum {
			binding,
			callback,
			hook,
		}));
		Ok(DispenserHumHook {
			hook,
			_not_thread_safe: PhantomData,
		})
	}
}

fn hum_hooked(api: MetamodApi<'_>) -> bool {
	ROUTE
		.state
		.get()
		.is_some_and(|route| api.has_hook(route.hook))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::test_support::harness::{Harness, on_both};
	use crate::test_support::server::{no_interfaces, tf2_binding};
	use source_sdk_2013::sys;

	thread_local! {
		static SILENCED: Cell<usize> = const { Cell::new(0) };
		static PANIC: Cell<bool> = const { Cell::new(false) };
	}

	#[repr(C)]
	struct NativeDispenser {
		vtable: *mut *mut c_void,
		hums: usize,
	}

	impl NativeDispenser {
		fn new(vtable: NonNull<*mut c_void>) -> Self {
			Self {
				vtable: vtable.as_ptr(),
				hums: 0,
			}
		}

		fn ptr(&mut self) -> *mut sys::CBaseEntity {
			std::ptr::from_mut(self).cast()
		}
	}

	fn callback(_: Server<'_>, building: Entity<'_>) -> DispenserHumAction {
		assert!(!PANIC.get(), "fixture callback panic");
		if building.as_ptr().addr() == SILENCED.get() {
			DispenserHumAction::Silence
		} else {
			DispenserHumAction::Play
		}
	}

	fn install(harness: &Harness, vtable: NonNull<*mut c_void>) -> DispenserHumHook {
		PANIC.set(false);
		// SAFETY: The leaked mock table holds the generated signature.
		unsafe {
			harness
				.api()
				.install_dispenser_hum(vtable, tf2_binding(no_interfaces), callback)
		}
		.unwrap()
	}

	unsafe extern "C" fn native_hum(this: *mut sys::CBaseEntity) {
		// SAFETY: Fixture receivers are NativeDispenser instances.
		unsafe {
			(*this.cast::<NativeDispenser>()).hums += 1;
		}
	}

	fn hum(harness: &Harness, dispenser: &mut NativeDispenser) {
		harness.call::<PlayActiveSoundFn>(dispenser.ptr(), PLAY_ACTIVE_SOUND_SLOT, ());
	}

	fn table() -> NonNull<*mut c_void> {
		let slots = vec![native_hum as *mut c_void; PLAY_ACTIVE_SOUND_SLOT + 1];
		NonNull::new(Vec::leak(slots).as_mut_ptr()).unwrap()
	}

	#[test]
	fn silenced_dispensers_never_hum_and_others_do() {
		on_both(|harness| {
			let vtable = table();
			let hook = install(harness, vtable);
			let mut silenced = NativeDispenser::new(vtable);
			let mut ordinary = NativeDispenser::new(vtable);
			SILENCED.set(silenced.ptr().addr());
			for _ in 0..3 {
				hum(harness, &mut silenced);
				hum(harness, &mut ordinary);
			}
			assert_eq!(silenced.hums, 0);
			assert_eq!(ordinary.hums, 3);

			// A panicking callback lets the hum play.
			PANIC.set(true);
			hum(harness, &mut silenced);
			assert_eq!(silenced.hums, 1);
			PANIC.set(false);

			hook.remove(harness.api());
			hum(harness, &mut silenced);
			assert_eq!(silenced.hums, 2);
			SILENCED.set(0);
		});
	}
}
