//! TF2's numbers for its buildings (`CBaseObject`): their types, modes,
//! states and object flags from `game/shared/tf/tf_shareddefs.h`, and the
//! spawn flags, solidity values and teleporter types of
//! `game/server/tf/tf_obj*.h`. Also the signatures and vtable slots of the
//! `CBaseObject` methods that run as a building dies, finishes being built,
//! starts upgrading, is hit by a wrench, is repaired, and finds its most
//! health at its level, which `metamod_source`'s building hooks hook.
//!
//! [`objects`](super::objects) holds the ABI of where buildings may be
//! placed, and the search for building classes' vtables.

use crate::vtable_slot;
use std::ffi::{c_char, c_int};
use std::mem::offset_of;

/// The signature of `CBaseObject::CanBeUpgraded`, `bool (CTFPlayer *)`, with
/// the building as its receiver, which tells whether the player's wrench hit
/// may put upgrade metal into the building. TF2 refuses while it upgrades, for
/// mini-buildings and disposable sentries, for a player whose class cannot
/// build its kind, and at `OBJ_MAX_UPGRADE_LEVEL` (3), whatever the
/// building's own `GetMaxUpgradeLevel` says. A refused hit still repairs and
/// refills the building, and spends no metal on upgrading it.
///
/// `player` is the player's entity. The class also declares a `const`
/// overload without a player, in another slot.
#[doc(alias("CanBeUpgraded"))]
pub type CanBeUpgradedFn =
	unsafe extern "C" fn(this: *mut sys::CBaseEntity, player: *mut sys::CBaseEntity) -> bool;

/// The signature of `CBaseObject::Command_Repair`,
/// `int (CTFPlayer *, float, float, float, bool)`, with the building as its
/// receiver, which repairs the building for the player's metal and returns
/// the health it repaired.
///
/// `player` is the player's entity, who pays. `amount` times `modifier` is
/// the most health to repair, and `metal_ratio` the health a metal repairs:
/// 3 for a wrench's hit, 4 for a Rescue Ranger's bolt. TF2 rounds the cost up
/// and lowers it to the player's metal, then repairs the cost times the ratio,
/// held under the building's max health. `send_event` fires
/// `building_healed` for the repair. The teleporter overrides it: it repairs
/// 5 health a metal, whatever the ratio passed, and repairs its matching
/// teleporter by as much, or that one alone when it needs no repair itself.
#[doc(alias("Command_Repair"))]
pub type CommandRepairFn = unsafe extern "C" fn(
	this: *mut sys::CBaseEntity,
	player: *mut sys::CBaseEntity,
	amount: f32,
	modifier: f32,
	metal_ratio: f32,
	send_event: bool,
) -> c_int;

/// The signature of `CBaseObject::FinishedBuilding`, `void ()`, with the
/// building as its receiver, which the game calls as a building finishes
/// being built, or redeployed after being carried.
///
/// The generated method takes a `CBaseObject` receiver. It is the building's
/// primary base, `CBaseEntity`, at the same address, as
/// [`entities::health`](crate::entities::health) asserts, so the method can
/// be called and hooked with an entity receiver. The same goes for the other
/// methods of this module.
#[doc(alias("FinishedBuilding"))]
pub type FinishedBuildingFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity);

/// The no-argument `CBaseObject::GetConstructionMultiplier` virtual.
///
/// TF2 returns -1 for reverse construction; otherwise it adds active
/// constructor values and the builder's per-object build-rate term to 1.
/// Both construction work and assembly animation read this same value.
#[doc(alias("GetConstructionMultiplier"))]
pub type GetConstructionMultiplierFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity) -> f32;

/// The signature of `CBaseObject::GetMaxHealthForCurrentLevel`, `int ()`,
/// with the building as its receiver, which answers the most health the
/// building has at its level: its kind's base health (150 for a sentry or a
/// dispenser, 100 for a mini-sentry), times the builder's
/// `mult_engy_building_health` unless it is disposable, then for a building
/// that is no mini-building, times 1.2 for each level past the first. The
/// sentry overrides it, and takes two thirds of `CBaseObject`'s for a small
/// sentry (`build_small_sentries`).
///
/// TF2 sets the building's max health (`m_iMaxHealth`) to what it answers as
/// the building spawns, starts each level, becomes a mini-building, is
/// redeployed and reverse-builds, and fills its health to it as it starts a
/// level. Construction raises the health toward the max health it set.
#[doc(alias("GetMaxHealthForCurrentLevel"))]
pub type GetMaxHealthForCurrentLevelFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity) -> c_int;

/// The signature of `CBaseObject::InputWrenchHit`,
/// `bool (CTFPlayer *, CTFWrench *, Vector)`, with the building as its
/// receiver, which runs as an Engineer's wrench hits a building of their team,
/// and returns whether the hit did anything: removed a sapper, sped up
/// construction, repaired, refilled or upgraded the building.
///
/// `player` is the Engineer's entity, and `wrench` their wrench's: TF2's
/// `CTFWrench` derives from `CTFWeaponBase` through its primary bases, which
/// [`weapons`](crate::tf2::weapons) asserts start at the entity. `position`
/// is where the hit landed. `Vector` is trivially copyable, so both ABIs pass
/// it as C passes the `#[repr(C)]` struct.
#[doc(alias("InputWrenchHit"))]
pub type InputWrenchHitFn = unsafe extern "C" fn(
	this: *mut sys::CBaseEntity,
	player: *mut sys::CBaseEntity,
	wrench: *mut sys::CBaseEntity,
	position: sys::Vector,
) -> bool;

/// The signature of `CBaseObject::Killed`, `void (const CTakeDamageInfo &)`,
/// with the building as its receiver, which destroys the building with the
/// damage that killed it: it fires the `object_destroyed` event, or
/// `object_detonated` when the building is its own inflictor, explodes the
/// building into gibs, and removes it.
#[doc(alias("Killed"))]
pub type KilledFn =
	unsafe extern "C" fn(this: *mut sys::CBaseEntity, info: *const sys::CTakeDamageInfo);

/// A player's list of the buildings the game counts as theirs,
/// `CTFPlayer::m_aObjects`, a `CUtlVector<CHandle<CBaseObject>>` that
/// `AddObject` adds to and `RemoveObject` takes from, and that
/// `RemoveAllObjects` walks to remove them as the player changes class or
/// team, or leaves. TF2 neither networks nor saves it.
pub type ObjectList = sys::CUtlVector<sys::CHandle, sys::CUtlMemory<sys::CHandle>>;

/// A building's list of its screens, `m_hScreens`, a
/// `CUtlVector<CHandle<CVGuiScreen>>` of the `vgui_screen` entities its
/// `SpawnControlPanels` made, which `DestroyScreens` removes, as the building
/// is carried or destroyed. TF2 neither networks nor saves it.
pub type ScreenList =
	sys::CUtlVector<sys::CBaseObject_ScreenHandle_t, sys::CUtlMemory<sys::CHandle>>;

/// The signature of `CBaseObject::StartUpgrading`, `void ()`, with the
/// building as its receiver, which raises the building's level by one and
/// starts its upgrade animation. The game also calls it for each level a
/// redeployed building gets back, and for those a map gives its own
/// buildings.
#[doc(alias("StartUpgrading"))]
pub type StartUpgradingFn = unsafe extern "C" fn(this: *mut sys::CBaseEntity);

// The list ends before the variable that follows it, and a screen's handle is
// an entity handle's 32 bits, its index and serial.
const _: () = assert!(
	SCREENS_BEFORE_WAS_MAP_PLACED >= size_of::<ScreenList>()
		&& size_of::<sys::CHandle>() == size_of::<u32>()
);

// The generated methods take the panel's index, and write the name of its
// panel or of its screen's entity class, or leave the pointer alone.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> [unsafe extern "C" fn(*mut sys::CBaseObject, c_int, *mut *const c_char); 2] = |vtable| {
	[
		vtable.CBaseObject_GetControlPanelInfo,
		vtable.CBaseObject_GetControlPanelClassName,
	]
};

// The generated method takes the damage by reference and returns nothing.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CBaseObject, *const sys::CTakeDamageInfo) =
	|vtable| vtable.CBaseObject_Killed;

// The generated method takes the player, the wrench and the hit's position by
// value, and returns a `bool`.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CBaseObject,
	*mut sys::CTFPlayer,
	*mut sys::CTFWrench,
	sys::Vector,
) -> bool = |vtable| vtable.CBaseObject_InputWrenchHit;

// The generated method takes the player, three C++ floats and a `bool`, and
// returns an `int`.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CBaseObject,
	*mut sys::CTFPlayer,
	f32,
	f32,
	f32,
	bool,
) -> c_int = |vtable| vtable.CBaseObject_Command_Repair;

// The generated method takes the player and returns a `bool`.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CBaseObject, *mut sys::CTFPlayer) -> bool =
	|vtable| vtable.CBaseObject_CanBeUpgraded;

// The generated method takes only its receiver and returns an `int`.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CBaseObject) -> c_int =
	|vtable| vtable.CBaseObject_GetMaxHealthForCurrentLevel;

// The generated method takes only its receiver and returns a C++ float.
const _: fn(
	&sys::CBaseObject__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CBaseObject) -> f32 =
	|vtable| vtable.CBaseObject_GetConstructionMultiplier;

// The generated method takes no argument and returns nothing.
const _: fn(&sys::CBaseObject__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CBaseObject) =
	|vtable| vtable.CBaseObject_DetonateObject;

// The generated method takes no argument and returns nothing.
const _: fn(&sys::CBaseObject__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CBaseObject) =
	|vtable| vtable.CBaseObject_FinishedBuilding;

// The generated method takes no argument and returns nothing.
const _: fn(&sys::CBaseObject__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CBaseObject) =
	|vtable| vtable.CBaseObject_StartUpgrading;

/// The slot of `CBaseObject::CanBeUpgraded(CTFPlayer *)` in a TF2 building's
/// primary vtable, from the generated binding, which every building class
/// keeps.
#[doc(alias("CanBeUpgraded"))]
pub const CAN_BE_UPGRADED_SLOT: usize =
	vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_CanBeUpgraded);

/// The slot of `CBaseObject::Command_Repair` in a TF2 building's primary
/// vtable, from the generated binding, which every building class keeps.
#[doc(alias("Command_Repair"))]
pub const COMMAND_REPAIR_SLOT: usize =
	vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_Command_Repair);

/// The slot of `CBaseObject::DetonateObject` in a TF2 building's primary
/// vtable, from the generated binding. It has the signature of
/// [`EntityFn`](crate::tf2::virtuals::EntityFn), `void ()`.
///
/// It destroys the building as if it died by its own hand (`Killed`, with the
/// building as attacker and inflictor), as an Engineer's PDA destroys one,
/// and as the game removes a player's buildings with explosions
/// (`CTFPlayer::RemoveAllObjects(true)`), such as as they change team or
/// leave. The dispenser overrides it, and calls `CBaseObject`'s.
#[doc(alias("DetonateObject"))]
pub const DETONATE_OBJECT_SLOT: usize =
	vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_DetonateObject);

/// `DISPENSER_STATE_IDLE`: a dispenser that is not upgrading.
pub const DISPENSER_STATE_IDLE: c_int = 0;

/// `DISPENSER_STATE_UPGRADING`: a dispenser playing its upgrade animation.
pub const DISPENSER_STATE_UPGRADING: c_int = 1;

/// The slot of `CBaseObject::FinishedBuilding` in a TF2 building's primary
/// vtable, from the generated binding.
#[doc(alias("FinishedBuilding"))]
pub const FINISHED_BUILDING_SLOT: usize = vtable_slot!(
	sys::CBaseObject__bindgen_vtable,
	CBaseObject_FinishedBuilding
);

/// The generated primary-vtable slot of `CBaseObject::GetConstructionMultiplier`.
#[doc(alias("GetConstructionMultiplier"))]
pub const GET_CONSTRUCTION_MULTIPLIER_SLOT: usize = vtable_slot!(
	sys::CBaseObject__bindgen_vtable,
	CBaseObject_GetConstructionMultiplier
);

/// The slot of `CBaseObject::GetMaxHealthForCurrentLevel` in a TF2 building's
/// primary vtable, from the generated binding, which every building class
/// keeps.
#[doc(alias("GetMaxHealthForCurrentLevel"))]
pub const GET_MAX_HEALTH_FOR_CURRENT_LEVEL_SLOT: usize = vtable_slot!(
	sys::CBaseObject__bindgen_vtable,
	CBaseObject_GetMaxHealthForCurrentLevel
);

/// The slot of `CBaseObject::InputWrenchHit` in a TF2 building's primary
/// vtable, from the generated binding.
#[doc(alias("InputWrenchHit"))]
pub const INPUT_WRENCH_HIT_SLOT: usize =
	vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_InputWrenchHit);

/// The slot of `CBaseObject::Killed` in a TF2 building's primary vtable, from
/// the generated binding.
#[doc(alias("Killed"))]
pub const KILLED_SLOT: usize = vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_Killed);

/// `MODE_SAPPER_ANTI_ROBOT`: a sapper of Mann vs. Machine's anti-robot kind,
/// placed on a robot.
pub const MODE_SAPPER_ANTI_ROBOT: c_int = 1;

/// `MODE_SAPPER_ANTI_ROBOT_RADIUS`: an anti-robot sapper that also saps the
/// robots around it.
pub const MODE_SAPPER_ANTI_ROBOT_RADIUS: c_int = 2;

/// `MODE_SAPPER_NORMAL`: a sapper placed on a building.
pub const MODE_SAPPER_NORMAL: c_int = 0;

/// `MODE_SENTRYGUN_DISPOSABLE`: a disposable sentry, which Mann vs. Machine's
/// upgrades let engineers build besides their own.
pub const MODE_SENTRYGUN_DISPOSABLE: c_int = 1;

/// `MODE_SENTRYGUN_NORMAL`: an engineer's sentry, mini-sentries included.
pub const MODE_SENTRYGUN_NORMAL: c_int = 0;

/// `MODE_TELEPORTER_ENTRANCE`: a teleporter entrance.
pub const MODE_TELEPORTER_ENTRANCE: c_int = 0;

/// `MODE_TELEPORTER_EXIT`: a teleporter exit.
pub const MODE_TELEPORTER_EXIT: c_int = 1;

/// `OBJ_ATTACHMENT_SAPPER`: a spy's sapper.
pub const OBJ_ATTACHMENT_SAPPER: c_int = 3;

/// `OBJ_DISPENSER`: a dispenser, payload carts' included.
pub const OBJ_DISPENSER: c_int = 0;

/// `OBJ_LAST`: the number of building types.
pub const OBJ_LAST: c_int = 4;

/// `OBJ_SENTRYGUN`: a sentry gun.
pub const OBJ_SENTRYGUN: c_int = 2;

/// `OBJ_TELEPORTER`: a teleporter entrance or exit.
pub const OBJ_TELEPORTER: c_int = 1;

/// How many bytes a player's [`ObjectList`] lies after their networked
/// `m_flMvMLastDamageTime`, from the generated binding.
pub const OBJECTS_AFTER_MVM_LAST_DAMAGE_TIME: usize =
	offset_of!(sys::CTFPlayer, m_aObjects) - offset_of!(sys::CTFPlayer, m_flMvMLastDamageTime);

/// `OF_ALLOW_REPEAT_PLACEMENT`: an object flag that lets the builder place
/// another of the building from the same blueprint.
pub const OF_ALLOW_REPEAT_PLACEMENT: c_int = 0x01;

/// `OF_DOESNT_HAVE_A_MODEL`: an object flag of buildings without a model,
/// which sentries do not target.
pub const OF_DOESNT_HAVE_A_MODEL: c_int = 0x04;

/// `OF_MUST_BE_BUILT_ON_ATTACHMENT`: an object flag of buildings placed on
/// another, as sappers are.
pub const OF_MUST_BE_BUILT_ON_ATTACHMENT: c_int = 0x02;

/// `OF_PLAYER_DESTRUCTION`: an object flag of buildings Player Destruction's
/// rules destroy as their builder dies.
pub const OF_PLAYER_DESTRUCTION: c_int = 0x08;

/// How many bytes a player's networked `m_PlayerClass` lies before their
/// networked `m_flMvMLastDamageTime`, from the generated binding, which
/// checks the layout before a player's [`ObjectList`].
pub const PLAYER_CLASS_BEFORE_MVM_LAST_DAMAGE_TIME: usize =
	offset_of!(sys::CTFPlayer, m_flMvMLastDamageTime) - offset_of!(sys::CTFPlayer, m_PlayerClass);

/// How many bytes a building's [`ScreenList`] lies before its networked
/// `m_bWasMapPlaced`, the variable that follows it, from the generated
/// binding.
pub const SCREENS_BEFORE_WAS_MAP_PLACED: usize =
	offset_of!(sys::CBaseObject, m_bWasMapPlaced) - offset_of!(sys::CBaseObject, m_hScreens);

/// `SENTRY_STATE_ATTACKING`: a sentry firing at its enemy.
pub const SENTRY_STATE_ATTACKING: c_int = 2;

/// `SENTRY_STATE_INACTIVE`: a sentry being built, carried or disabled.
pub const SENTRY_STATE_INACTIVE: c_int = 0;

/// `SENTRY_STATE_SEARCHING`: a sentry turning, looking for an enemy.
pub const SENTRY_STATE_SEARCHING: c_int = 1;

/// `SENTRY_STATE_UPGRADING`: a sentry playing its upgrade animation.
pub const SENTRY_STATE_UPGRADING: c_int = 3;

/// `SF_BASEOBJ_INVULN`: the spawn flag of map-placed buildings that take no
/// damage.
pub const SF_BASEOBJ_INVULN: c_int = 1 << 1;

/// `SF_DISPENSER_DONT_HEAL_DISGUISED_SPIES`: the spawn flag of map-placed
/// dispensers that do not heal the other team's disguised spies.
pub const SF_DISPENSER_DONT_HEAL_DISGUISED_SPIES: c_int = SF_BASEOBJ_INVULN << 2;

/// `SF_DISPENSER_IGNORE_LOS`: the spawn flag of map-placed dispensers that
/// heal players they cannot see.
pub const SF_DISPENSER_IGNORE_LOS: c_int = SF_BASEOBJ_INVULN << 1;

/// `SF_SENTRY_INFINITE_AMMO`: the spawn flag of map-placed sentries that
/// never run out of ammunition.
pub const SF_SENTRY_INFINITE_AMMO: c_int = SF_BASEOBJ_INVULN << 2;

/// `SF_SENTRY_UPGRADEABLE`: the spawn flag of map-placed sentries engineers
/// may upgrade.
pub const SF_SENTRY_UPGRADEABLE: c_int = SF_BASEOBJ_INVULN << 1;

/// `SOLID_TO_PLAYER_NO`: a building that blocks the movement of the other
/// team's players only, as the `SolidToPlayer` key and input number it.
pub const SOLID_TO_PLAYER_NO: c_int = 2;

/// `SOLID_TO_PLAYER_USE_DEFAULT`: a building as solid to players as its
/// kind's defaults in `scripts/objects.txt` make it.
pub const SOLID_TO_PLAYER_USE_DEFAULT: c_int = 0;

/// `SOLID_TO_PLAYER_YES`: a building that blocks the movement of every
/// player.
pub const SOLID_TO_PLAYER_YES: c_int = 1;

/// The slot of `CBaseObject::StartUpgrading` in a TF2 building's primary
/// vtable, from the generated binding.
#[doc(alias("StartUpgrading"))]
pub const START_UPGRADING_SLOT: usize =
	vtable_slot!(sys::CBaseObject__bindgen_vtable, CBaseObject_StartUpgrading);

/// `TELEPORTER_STATE_BUILDING`: a teleporter being built.
pub const TELEPORTER_STATE_BUILDING: c_int = 0;

/// `TELEPORTER_STATE_IDLE`: a teleporter without its other end.
pub const TELEPORTER_STATE_IDLE: c_int = 1;

/// `TELEPORTER_STATE_READY`: a teleporter whose ends are both built, and
/// charged.
pub const TELEPORTER_STATE_READY: c_int = 2;

/// `TELEPORTER_STATE_RECEIVING`: an exit about to receive a player.
pub const TELEPORTER_STATE_RECEIVING: c_int = 4;

/// `TELEPORTER_STATE_RECEIVING_RELEASE`: an exit releasing the player it
/// received.
pub const TELEPORTER_STATE_RECEIVING_RELEASE: c_int = 5;

/// `TELEPORTER_STATE_RECHARGING`: a teleporter recharging after a teleport.
pub const TELEPORTER_STATE_RECHARGING: c_int = 6;

/// `TELEPORTER_STATE_SENDING`: an entrance teleporting a player away.
pub const TELEPORTER_STATE_SENDING: c_int = 3;

/// `TELEPORTER_STATE_UPGRADING`: a teleporter playing its upgrade animation.
pub const TELEPORTER_STATE_UPGRADING: c_int = 7;

/// `TTYPE_ENTRANCE`: the `teleporterType` key value of a teleporter entrance
/// a map places.
pub const TTYPE_ENTRANCE: c_int = 1;

/// `TTYPE_EXIT`: the `teleporterType` key value of a teleporter exit a map
/// places.
pub const TTYPE_EXIT: c_int = 2;

/// The handles in a player's [`ObjectList`], which lies `offset` bytes into
/// the player, as raw entity handles. `None` if its count is negative or past
/// the room its memory has.
///
/// # Safety
///
/// `player` points to a live `CTFPlayer` whose list lies at `offset`, read on
/// the main thread, which alone changes it.
pub unsafe fn objects(player: *const sys::CBaseEntity, offset: usize) -> Option<Vec<u32>> {
	// SAFETY: The caller guarantees the list is there. Its memory holds its
	// count of handles, each a 32-bit entity handle.
	unsafe {
		let list = player.byte_add(offset).cast::<ObjectList>();
		let elements = (&raw const (*list).m_Memory.m_pMemory).read_unaligned();
		let room = (&raw const (*list).m_Memory.m_nAllocationCount).read_unaligned();
		let len = usize::try_from((&raw const (*list).m_Size).read_unaligned()).ok()?;

		if len > usize::try_from(room).ok()? || (elements.is_null() && len > 0) {
			return None;
		}

		Some(
			(0..len)
				.map(|index| elements.add(index).cast::<u32>().read_unaligned())
				.collect(),
		)
	}
}

/// Takes the entry at `index` out of a player's [`ObjectList`], which lies
/// `offset` bytes into the player, as `CTFPlayer::RemoveObject` does
/// (`FastRemove`): the last entry takes its place, and the count drops by
/// one. The list's memory stays as it is.
///
/// # Safety
///
/// As for [`objects`], which found the list sound, and `index` is less than
/// its count.
pub unsafe fn remove_object(player: *mut sys::CBaseEntity, offset: usize, index: usize) {
	// SAFETY: As for `objects`; the caller guarantees the entry exists, so the
	// count is at least one and the last entry is within the list's memory.
	unsafe {
		let list = player.byte_add(offset).cast::<ObjectList>();
		let elements = (&raw const (*list).m_Memory.m_pMemory).read_unaligned();
		let size = &raw mut (*list).m_Size;
		let last = usize::try_from(size.read_unaligned()).unwrap_or(0) - 1;

		if index != last {
			let moved = elements.add(last).cast::<u32>().read_unaligned();
			elements.add(index).cast::<u32>().write_unaligned(moved);
		}

		size.write_unaligned(size.read_unaligned() - 1);
	}
}

/// The handles of the screens in a building's [`ScreenList`], which lies
/// `offset` bytes into the building, as raw entity handles.
///
/// # Safety
///
/// `building` points to a live `CBaseObject` whose screen list lies at
/// `offset`, read on the main thread, which alone changes it.
pub unsafe fn screens(building: *const sys::CBaseEntity, offset: usize) -> Vec<u32> {
	// SAFETY: The caller guarantees the list is there. Its memory holds its
	// count of handles, each a 32-bit entity handle.
	unsafe {
		let list = building.byte_add(offset).cast::<ScreenList>();
		let elements = (&raw const (*list).m_Memory.m_pMemory).read_unaligned();
		let len = usize::try_from((&raw const (*list).m_Size).read_unaligned()).unwrap_or(0);

		if elements.is_null() {
			return Vec::new();
		}

		(0..len)
			.map(|index| elements.add(index).cast::<u32>().read_unaligned())
			.collect()
	}
}

/// Replaces the screen at `index` of a building's [`ScreenList`], which lies
/// `offset` bytes into the building, with the raw entity handle `screen`.
///
/// # Safety
///
/// As for [`screens`], and `index` is less than the list's count.
pub unsafe fn set_screen(
	building: *mut sys::CBaseEntity,
	offset: usize,
	index: usize,
	screen: u32,
) {
	// SAFETY: As for `screens`; the caller guarantees the element exists.
	unsafe {
		let list = building.byte_add(offset).cast::<ScreenList>();
		let elements = (&raw const (*list).m_Memory.m_pMemory).read_unaligned();
		elements.add(index).cast::<u32>().write_unaligned(screen);
	}
}
