//! ABI of `CObjectDispenser::DispenseAmmo`, which gives a player primary
//! and secondary ammunition, then calls `DispenseMetal`. Hooking only the
//! latter cannot replace or charge for the ammunition supplied first. Also
//! the ABI of the inherited disable-state updater, of the heal rate and
//! radius getters, of `StartHealing`, and of `PlayActiveSound`.

use crate::vtable_slot;
use std::mem::offset_of;

/// `bool CObjectDispenser::DispenseAmmo(CTFPlayer *)`, with the dispenser
/// as its receiver. The return value tells the dispenser's think whether
/// ammunition was accepted, determining its next resupply interval.
///
/// Both classes start with `CBaseEntity` through their primary bases; the
/// generated layouts assert the dispenser base here, and the player's in
/// [`super`]. These pointers therefore need no receiver adjustment.
#[doc(alias("DispenseAmmo"))]
pub type DispenseAmmoFn =
	unsafe extern "C" fn(this: *mut sys::CBaseEntity, player: *mut sys::CBaseEntity) -> bool;

/// `float CObjectDispenser::GetHealRate() const` and
/// `float CObjectDispenser::GetDispenserRadius()`, with the dispenser as their
/// receiver. `StartHealing` passes the first to `CTFPlayerShared::Heal` as the
/// health a second it heals a player it starts healing; `OnGoActive` sizes the
/// touch trigger, which finds whom it serves, by the second, and
/// `DispenseThink` sizes it again whenever it changes.
#[doc(alias("GetHealRate", "GetDispenserRadius"))]
pub type DispenserFloatFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity) -> f32;

/// `void CObjectDispenser::StartHealing(CBaseEntity *)`, with the dispenser
/// as its receiver. It adds the entity to the dispenser's healing targets,
/// which clients draw its beams and play its healing sound for, and has a
/// player healed by it (`CTFPlayerShared::Heal`). `StartTouch` and
/// `DispenseThink` call it for each entity in reach it could heal that it is
/// not healing yet; supplying ammunition does not depend on it.
#[doc(alias("StartHealing"))]
pub type StartHealingFn =
	unsafe extern "C" fn(this: *mut sys::CBaseEntity, other: *mut sys::CBaseEntity);

/// `void CObjectDispenser::PlayActiveSound()`, with the dispenser as its
/// receiver. `OnGoActive` calls it each time the dispenser goes active, as it
/// finishes building, an upgrade or a redeploy, to start its looping idle hum
/// (`Building_Dispenser.Idle`), which plays until it is destroyed, carried or
/// built anew.
#[doc(alias("PlayActiveSound"))]
pub type PlayActiveSoundFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity);

/// `void CBaseObject::UpdateDisabledState()`, inherited by a stock
/// CObjectDispenser. Native sapper/plasma and Show/Enable transitions call it
/// before consulting the disabled flag or attempting to activate the building.
pub type UpdateDisabledStateFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity);

const _: () = assert!(offset_of!(sys::CObjectDispenser, _base) == 0);

// Keep the heal rate getter's signature tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*const sys::CObjectDispenser) -> f32 =
	|vtable| vtable.CObjectDispenser_GetHealRate;

// Keep the typed hook contract tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CObjectDispenser, *mut sys::CTFPlayer) -> bool =
	|vtable| vtable.CObjectDispenser_DispenseAmmo;

// Keep the radius getter's signature tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CObjectDispenser) -> f32 =
	|vtable| vtable.CObjectDispenser_GetDispenserRadius;

// Keep the healing starter's signature tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CObjectDispenser, *mut sys::CBaseEntity) =
	|vtable| vtable.CObjectDispenser_StartHealing;

// Keep the idle sound starter's signature tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CObjectDispenser) =
	|vtable| vtable.CObjectDispenser_PlayActiveSound;

// Keep the no-argument, no-result signature tied to the generated declaration.
const _: fn(
	&sys::CObjectDispenser__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CObjectDispenser) =
	|vtable| vtable.CObjectDispenser_UpdateDisabledState;

/// The slot of `CObjectDispenser::DispenseAmmo` in a dispenser's primary
/// vtable, derived from the generated ABI. This slot is not a building-wide
/// slot: sentries, teleporters and sappers do not have this method.
#[doc(alias("DispenseAmmo"))]
pub const DISPENSE_AMMO_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_DispenseAmmo
);

/// The slot of `CObjectDispenser::GetDispenserRadius` in a dispenser's
/// primary vtable, derived from the generated ABI.
#[doc(alias("GetDispenserRadius"))]
pub const GET_DISPENSER_RADIUS_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_GetDispenserRadius
);

/// The slot of `CObjectDispenser::GetHealRate` in a dispenser's primary
/// vtable, derived from the generated ABI.
#[doc(alias("GetHealRate"))]
pub const GET_HEAL_RATE_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_GetHealRate
);

/// The slot of `CObjectDispenser::PlayActiveSound` in a dispenser's primary
/// vtable, derived from the generated ABI.
#[doc(alias("PlayActiveSound"))]
pub const PLAY_ACTIVE_SOUND_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_PlayActiveSound
);

/// The slot of `CObjectDispenser::StartHealing` in a dispenser's primary
/// vtable, derived from the generated ABI.
#[doc(alias("StartHealing"))]
pub const START_HEALING_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_StartHealing
);

/// The generated stock-dispenser slot of the inherited disable-state updater.
pub const UPDATE_DISABLED_STATE_SLOT: usize = vtable_slot!(
	sys::CObjectDispenser__bindgen_vtable,
	CObjectDispenser_UpdateDisabledState
);
