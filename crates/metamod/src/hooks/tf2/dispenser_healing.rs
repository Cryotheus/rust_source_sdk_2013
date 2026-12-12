//! Keeping a stock dispenser from healing chosen entities at all, before
//! `CObjectDispenser::StartHealing` makes one of its healing targets.
//!
//! A dispenser heals what its touch trigger finds and it could heal: TF2 calls
//! `StartHealing` for each such entity it is not healing yet, from
//! `StartTouch` and every `DispenseThink`. Skipping the call leaves the entity
//! out of the dispenser's healing targets, so clients draw no beam to it and
//! play no healing sound, and TF2 never has the player healed by it
//! (`CTFPlayerShared::Heal`): no health, no healer counted for kill assists
//! or effects. The dispenser still supplies it ammunition and metal, which
//! does not depend on healing, and tries again in its next think, so the
//! callback is called about ten times a second for each entity it skips.
//!
//! Derived cart and robot dispensers are deliberately not registered. A
//! callback panic lets TF2 heal as usual. Hooks last through level changes
//! until removed or the plugin unloads; they are inactive while the plugin is
//! paused, and dropping the handle does not remove them.

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::entities::Entity;
use source_sdk_2013::raw::tf2::dispenser_hooks::{START_HEALING_SLOT, StartHealingFn};
use source_sdk_2013::tf2::buildings::{BuildingClass, BuildingVtableError};
use source_sdk_2013::tf2::class_targets::ClassTargets;
use source_sdk_2013::{Game, Server, ServerBinding};
use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::rc::Rc;

/// A callback-scoped stock dispenser and the entity it would start healing.
pub type DispenserHealingFn =
	for<'s> fn(Server<'s>, DispenserHealingEvent<'s>) -> DispenserHealingAction;

const START_HEALING: VirtualFunction<StartHealingFn> = VirtualFunction::new(START_HEALING_SLOT);

static ROUTE: HealingRoute = HealingRoute {
	state: Cell::new(None),
};

/// Whether a dispenser starts healing an entity.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DispenserHealingAction {
	/// Let TF2 start healing it, as usual.
	#[default]
	Heal,
	/// Skip the call: it never becomes one of the dispenser's healing targets.
	Skip,
}

/// The dispenser and entity of a live `StartHealing` call.
#[derive(Debug, Clone, Copy)]
pub struct DispenserHealingEvent<'s> {
	/// The stock dispenser whose method is about to run.
	pub building: Entity<'s>,
	/// The entity it would start healing, usually a player.
	pub target: Entity<'s>,
}

/// The registered stock-dispenser healing hook.
#[must_use = "retain the hook to support explicitly removing it"]
#[derive(Debug)]
pub struct DispenserHealingHook {
	hook: HookId,
	_not_thread_safe: PhantomData<Rc<()>>,
}

impl DispenserHealingHook {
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

/// Why the dispenser healing hook could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum DispenserHealingHookError {
	/// Metamod refused registration, or this plugin already installed the hook.
	#[error(transparent)]
	Hook(#[from] HookError),
	/// The dispenser class could not be found, or the binding is for another game.
	#[error(transparent)]
	Target(#[from] BuildingVtableError),
}

struct HealingRoute {
	state: Cell<Option<RoutedHealing>>,
}

impl Handler<StartHealingFn> for HealingRoute {
	fn call(&self, call: &HookCall<'_, StartHealingFn>) -> HookAction<()> {
		if call.superseded() == Some(true) {
			return HookAction::Ignore;
		}
		let Some(route) = self.state.get() else {
			return HookAction::Ignore;
		};
		let (target,) = call.args();
		let (Some(building), Some(target)) = (NonNull::new(call.this()), NonNull::new(target))
		else {
			return HookAction::Ignore;
		};
		let scope = ();
		// SAFETY: The hook is invoked during a live stock-dispenser method on
		// the main thread; registration bound it to this server's generation.
		let server = unsafe { route.binding.server(&scope) };
		// SAFETY: The receiver is the live dispenser and the argument the live
		// entity it touches, both in the entity list during the call.
		let event = unsafe {
			DispenserHealingEvent {
				building: Entity::from_live(server, building),
				target: Entity::from_live(server, target),
			}
		};
		match catch_unwind(AssertUnwindSafe(|| (route.callback)(server, event))) {
			Ok(DispenserHealingAction::Skip) => HookAction::Supersede(()),
			Ok(DispenserHealingAction::Heal) | Err(_) => HookAction::Ignore,
		}
	}
}

// SAFETY: Installation and dispatch are restricted to the server's main thread.
// The route is copied before calling user code; no Cell borrow crosses it.
unsafe impl Sync for HealingRoute {}

#[derive(Clone, Copy)]
struct RoutedHealing {
	binding: ServerBinding,
	callback: DispenserHealingFn,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Runs `callback` before a stock dispenser starts healing an entity, which
	/// may keep it from healing that entity at all (see the module).
	///
	/// Install once, such as while loading; an installed hook returns
	/// [`HookError::AlreadyInstalled`]. The callback must defer entity deletion
	/// as [`Server::new`] requires.
	///
	/// # Safety
	///
	/// `targets` and `binding` must describe the same live TF2 module. Its
	/// CObjectDispenser primary vtable must hold
	/// `void StartHealing(CBaseEntity *)` at [`START_HEALING_SLOT`] and remain
	/// loaded until plugin unload. RTTI and the generated signature do not
	/// independently prove binary identity.
	pub unsafe fn hook_dispenser_healing(
		self,
		targets: &ClassTargets<'_>,
		binding: ServerBinding,
		callback: DispenserHealingFn,
	) -> Result<DispenserHealingHook, DispenserHealingHookError> {
		if binding.game() != Game::TeamFortress2 {
			return Err(BuildingVtableError::WrongGame.into());
		}
		if healing_hooked(self) {
			return Err(HookError::AlreadyInstalled.into());
		}
		let vtable = targets
			.find_all(&[BuildingClass::Dispenser.name()], START_HEALING_SLOT)
			.pop()
			.flatten()
			.ok_or(BuildingVtableError::NotFound(BuildingClass::Dispenser))?;
		// SAFETY: The caller supplies the live module and generated ABI above.
		unsafe { self.install_dispenser_healing(vtable.as_ptr(), binding, callback) }
	}

	/// # Safety
	///
	/// The table remains live and holds a [`StartHealingFn`] at its generated
	/// slot, on stock dispenser objects with a primary entity base.
	unsafe fn install_dispenser_healing(
		self,
		vtable: NonNull<*mut c_void>,
		binding: ServerBinding,
		callback: DispenserHealingFn,
	) -> Result<DispenserHealingHook, DispenserHealingHookError> {
		if binding.game() != Game::TeamFortress2 {
			return Err(BuildingVtableError::WrongGame.into());
		}
		if healing_hooked(self) {
			return Err(HookError::AlreadyInstalled.into());
		}
		// SAFETY: As promised by the caller for this exact generated slot.
		let hook = unsafe {
			self.add_hook(
				START_HEALING,
				HookTarget::vtable(vtable),
				HookTiming::Pre,
				&ROUTE,
			)
		}?;
		ROUTE.state.set(Some(RoutedHealing {
			binding,
			callback,
			hook,
		}));
		Ok(DispenserHealingHook {
			hook,
			_not_thread_safe: PhantomData,
		})
	}
}

fn healing_hooked(api: MetamodApi<'_>) -> bool {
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
		static SKIPPED: Cell<usize> = const { Cell::new(0) };
		static PANIC: Cell<bool> = const { Cell::new(false) };
	}

	#[repr(C)]
	struct NativeDispenser {
		vtable: *mut *mut c_void,
		healing: usize,
	}

	impl NativeDispenser {
		fn ptr(&mut self) -> *mut sys::CBaseEntity {
			std::ptr::from_mut(self).cast()
		}
	}

	fn callback(_: Server<'_>, event: DispenserHealingEvent<'_>) -> DispenserHealingAction {
		assert!(!PANIC.get(), "fixture callback panic");
		if event.building.as_ptr().addr() == SKIPPED.get() {
			DispenserHealingAction::Skip
		} else {
			DispenserHealingAction::Heal
		}
	}

	fn install(harness: &Harness, vtable: NonNull<*mut c_void>) -> DispenserHealingHook {
		PANIC.set(false);
		// SAFETY: The leaked mock table holds the generated signature.
		unsafe {
			harness
				.api()
				.install_dispenser_healing(vtable, tf2_binding(no_interfaces), callback)
		}
		.unwrap()
	}

	unsafe extern "C" fn native_start(this: *mut sys::CBaseEntity, _: *mut sys::CBaseEntity) {
		// SAFETY: Fixture receivers are NativeDispenser instances.
		unsafe {
			(*this.cast::<NativeDispenser>()).healing += 1;
		}
	}

	fn start(harness: &Harness, dispenser: &mut NativeDispenser, target: &mut NativeDispenser) {
		harness.call::<StartHealingFn>(dispenser.ptr(), START_HEALING_SLOT, (target.ptr(),));
	}

	fn table() -> NonNull<*mut c_void> {
		let slots = vec![native_start as *mut c_void; START_HEALING_SLOT + 1];
		NonNull::new(Vec::leak(slots).as_mut_ptr()).unwrap()
	}

	#[test]
	fn skipped_dispensers_never_start_healing_and_others_do() {
		on_both(|harness| {
			let vtable = table();
			let hook = install(harness, vtable);
			let mut skipped = NativeDispenser {
				vtable: vtable.as_ptr(),
				healing: 0,
			};
			let mut ordinary = NativeDispenser {
				vtable: vtable.as_ptr(),
				healing: 0,
			};
			let mut target = NativeDispenser {
				vtable: vtable.as_ptr(),
				healing: 0,
			};
			SKIPPED.set(skipped.ptr().addr());
			for _ in 0..3 {
				start(harness, &mut skipped, &mut target);
				start(harness, &mut ordinary, &mut target);
			}
			assert_eq!(skipped.healing, 0);
			assert_eq!(ordinary.healing, 3);

			// A panicking callback lets TF2 heal as usual.
			PANIC.set(true);
			start(harness, &mut skipped, &mut target);
			assert_eq!(skipped.healing, 1);
			PANIC.set(false);

			hook.remove(harness.api());
			start(harness, &mut skipped, &mut target);
			assert_eq!(skipped.healing, 2);
			SKIPPED.set(0);
		});
	}
}
