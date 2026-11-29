//! ABI of TF2's game rules (`CTFGameRules`): the vtable slots and signatures of
//! the methods that clean up the map and decide what it keeps, end and set up
//! rounds, and decide whether a player is ready to play, captures, holidays,
//! how the teams are balanced, switched and scrambled, and players' damage,
//! derived from the generated bindings and adjusted for the retail vtable.
//! Also includes the round states of `gamerules_roundstate_t`, the team roles,
//! the stalemate reasons, and the search for the game rules' vtable.

#[cfg(test)]
#[path = "../tests/tf2/game_rules.rs"]
mod tests;

use crate::interfaces::CreateInterfaceFn;
#[cfg(target_os = "windows")]
use crate::util::{relative, word_at};

#[cfg(target_os = "linux")]
use crate::util::elf::LoadedElf;

use crate::util::vtable::vtable_pointer;
use crate::util::{self, Image};
use crate::vtable_slot;
use std::ffi::{c_char, c_int, c_void};
use std::ptr::NonNull;

/// The signature of `CTFGameRules::CanHaveAmmo`,
/// `bool (CBaseCombatCharacter *, int)`, with the game rules as its receiver:
/// whether the player, which TF2 takes for a `CTFPlayer` without checking,
/// holds less of the ammo type than their max.
#[doc(alias("CanHaveAmmo"))]
pub type CanHaveAmmoFn = unsafe extern "C" fn(
	this: *mut c_void,
	player: *mut sys::CBaseCombatCharacter,
	ammo_type: c_int,
) -> bool;

/// The signature of `CTFGameRules::CleanUpMap`, `void ()`, with the game
/// rules as its receiver, which removes every entity a round's restart does
/// not keep, then creates the map's entities anew.
#[doc(alias("CleanUpMap"))]
pub type CleanUpMapFn = unsafe extern "C" fn(this: *mut c_void);

/// The signature of `CTFGameRules::FlagsMayBeCapped`, `bool ()`, with the
/// game rules as its receiver: whether flags may be picked up and captured.
#[doc(alias("FlagsMayBeCapped"))]
pub type FlagsMayBeCappedFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::BHavePlayers`, `bool ()`, with the game
/// rules as its receiver: whether a player is ready to play, which the round's
/// states ask before they leave the game's pre-game and as they fall back to
/// it.
#[doc(alias("BHavePlayers"))]
pub type HavePlayersFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::IsHolidayActive`, `bool (int) const`,
/// with the game rules as its receiver: whether the `EHoliday` is active.
#[doc(alias("IsHolidayActive"))]
pub type IsHolidayActiveFn = unsafe extern "C" fn(this: *mut c_void, holiday: c_int) -> bool;

/// The signature of `CTFGameRules::FPlayerCanTakeDamage`,
/// `bool (CBasePlayer *, CBaseEntity *, const CTakeDamageInfo &)`, with the
/// game rules as its receiver: whether the player takes the damage the
/// attacker deals.
#[doc(alias("FPlayerCanTakeDamage"))]
pub type PlayerCanTakeDamageFn = unsafe extern "C" fn(
	this: *mut c_void,
	player: *mut sys::CBasePlayer,
	attacker: *mut sys::CBaseEntity,
	info: *const sys::CTakeDamageInfo,
) -> bool;

/// The signature of `CTFGameRules::PlayerMayBlockPoint`,
/// `bool (CBasePlayer *, int, char *, int)`, with the game rules as its
/// receiver: the player, the control point's index, and a buffer of the given
/// size for the reason the player may not, or null.
#[doc(alias("PlayerMayBlockPoint"))]
pub type PlayerMayBlockPointFn = unsafe extern "C" fn(
	this: *mut c_void,
	player: *mut sys::CBasePlayer,
	point: c_int,
	reason: *mut c_char,
	reason_size: c_int,
) -> bool;

/// The signature of `CTFGameRules::PlayerMayCapturePoint`,
/// `bool (CBasePlayer *, int, char *, int)`, with the game rules as its
/// receiver: the player, the control point's index, and a buffer of the given
/// size for the reason the player may not, or null.
#[doc(alias("PlayerMayCapturePoint"))]
pub type PlayerMayCapturePointFn = unsafe extern "C" fn(
	this: *mut c_void,
	player: *mut sys::CBasePlayer,
	point: c_int,
	reason: *mut c_char,
	reason_size: c_int,
) -> bool;

/// The signature of `CTFGameRules::PointsMayBeCaptured`, `bool ()`, with the
/// game rules as its receiver: whether any control point may be captured.
#[doc(alias("PointsMayBeCaptured"))]
pub type PointsMayBeCapturedFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::RoundCleanupShouldIgnore`,
/// `bool (CBaseEntity *)`, with the game rules as its receiver: whether the
/// map's cleanup keeps the entity.
#[doc(alias("RoundCleanupShouldIgnore"))]
pub type RoundCleanupShouldIgnoreFn =
	unsafe extern "C" fn(this: *mut c_void, entity: *mut sys::CBaseEntity) -> bool;

/// The signature of `CTFGameRules::SetupOnRoundStart` and
/// `CTFGameRules::SetupOnRoundRunning`, `void ()`, with the game rules as
/// their receiver.
#[doc(alias("SetupOnRoundStart", "SetupOnRoundRunning"))]
pub type RoundSetupFn = unsafe extern "C" fn(this: *mut c_void);

/// The signature of `CTFGameRules::SetStalemate`, `void (int, bool, bool)`,
/// with the game rules as its receiver: the `STALEMATE_` reason, whether to
/// reset the map after it, and whether the teams switch sides.
#[doc(alias("SetStalemate"))]
pub type SetStalemateFn = unsafe extern "C" fn(
	this: *mut c_void,
	reason: c_int,
	force_map_reset: bool,
	switch_teams: bool,
);

/// The signature of `CTFGameRules::SetWinningTeam`,
/// `void (int, int, bool, bool, bool, bool)`, with the game rules as its
/// receiver: the winning team, or `TEAM_UNASSIGNED` for none, the `WINREASON_`
/// reason, whether to reset the map after it, whether the teams switch sides,
/// whether to keep the winners' score, and whether it is the game's final
/// round.
#[doc(alias("SetWinningTeam"))]
pub type SetWinningTeamFn = unsafe extern "C" fn(
	this: *mut c_void,
	team: c_int,
	reason: c_int,
	force_map_reset: bool,
	switch_teams: bool,
	dont_add_score: bool,
	final_round: bool,
);

/// The signature of `CTFGameRules::ShouldBalanceTeams`, `bool ()`, with the
/// game rules as its receiver: whether the game keeps the teams' sizes
/// balanced.
#[doc(alias("ShouldBalanceTeams"))]
pub type ShouldBalanceTeamsFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::ShouldCreateEntity`, `bool (const char *)`,
/// with the game rules as its receiver: whether the map's cleanup creates the
/// map's entities of the class name anew.
#[doc(alias("ShouldCreateEntity"))]
pub type ShouldCreateEntityFn =
	unsafe extern "C" fn(this: *mut c_void, class_name: *const c_char) -> bool;

/// The signature of `CTFGameRules::ShouldScrambleTeams`, `bool ()`, with the
/// game rules as its receiver: whether the teams are scrambled as the round
/// restarts.
#[doc(alias("ShouldScrambleTeams"))]
pub type ShouldScrambleTeamsFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::ShouldSwitchTeams`, `bool ()`, with the
/// game rules as its receiver: whether the teams switch sides as the round
/// restarts.
#[doc(alias("ShouldSwitchTeams"))]
pub type ShouldSwitchTeamsFn = unsafe extern "C" fn(this: *mut c_void) -> bool;

/// The signature of `CTFGameRules::TeamMayCapturePoint`, `bool (int, int)`,
/// with the game rules as its receiver: the team and the control point's
/// index.
#[doc(alias("TeamMayCapturePoint"))]
pub type TeamMayCapturePointFn =
	unsafe extern "C" fn(this: *mut c_void, team: c_int, point: c_int) -> bool;

// Retail TF2 build 11278981 inserted GetNetPropDataMap into CTFGameRules'
// primary vtable. The public headers still describe the earlier layout.
// The Windows RTTI table and the Linux table's relocations show the insertion
// at slots 40 and 41 respectively, ahead of every method used here.
macro_rules! retail_slot {
	($method:ident) => {{
		let header_slot = vtable_slot!(sys::CTFGameRules__bindgen_vtable, $method);
		assert!(header_slot >= NETPROP_DATA_MAP_SLOT);
		header_slot + 1
	}};
}

const _: () = {
	assert!(CAN_HAVE_AMMO_SLOT == 99);
	assert!(
		HAVE_PLAYERS_SLOT
			== cfg_select! {
				target_os = "windows" => 230,
				target_os = "linux" => 232,
			}
	);
	assert!(
		CLEAN_UP_MAP_SLOT
			== cfg_select! {
				target_os = "windows" => 232,
				target_os = "linux" => 234,
			}
	);
	assert!(
		IS_HOLIDAY_ACTIVE_SLOT
			== cfg_select! {
				target_os = "windows" => 140,
				target_os = "linux" => 141,
			}
	);
	assert!(
		retail_slot!(CTFGameRules_RoundRespawn)
			== cfg_select! {
				target_os = "windows" => 231,
				target_os = "linux" => 233,
			}
	);
	assert!(
		SHOULD_CREATE_ENTITY_SLOT
			== cfg_select! {
				target_os = "windows" => 192,
				target_os = "linux" => 194,
			}
	);
};

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*const sys::CTFGameRules, c_int) -> bool =
	|vtable| vtable.CTFGameRules_IsHolidayActive;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules, *const c_char) -> bool =
	|vtable| vtable.CTFGameRules_ShouldCreateEntity;

// The generated methods have the signatures above, with a `CTFGameRules`
// receiver, the object at the game rules' address.
const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CTFGameRules,
	*mut sys::CBaseCombatCharacter,
	c_int,
) -> bool = |vtable| vtable.CTFGameRules_CanHaveAmmo;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules, *mut sys::CBaseEntity) -> bool =
	|vtable| vtable.CTFGameRules_RoundCleanupShouldIgnore;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CTFGameRules,
	*mut sys::CBasePlayer,
	*mut sys::CBaseEntity,
	*const sys::CTakeDamageInfo,
) -> bool = |vtable| vtable.CTFGameRules_FPlayerCanTakeDamage;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CTFGameRules,
	*mut sys::CBasePlayer,
	c_int,
	*mut c_char,
	c_int,
) -> bool = |vtable| vtable.CTFGameRules_PlayerMayBlockPoint;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(
	*mut sys::CTFGameRules,
	*mut sys::CBasePlayer,
	c_int,
	*mut c_char,
	c_int,
) -> bool = |vtable| vtable.CTFGameRules_PlayerMayCapturePoint;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules, c_int, bool, bool) =
	|vtable| vtable.CTFGameRules_SetStalemate;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules, c_int, c_int, bool, bool, bool, bool) =
	|vtable| vtable.CTFGameRules_SetWinningTeam;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules, c_int, c_int) -> bool =
	|vtable| vtable.CTFGameRules_TeamMayCapturePoint;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_BHavePlayers;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_FlagsMayBeCapped;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_PointsMayBeCaptured;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_ShouldBalanceTeams;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_ShouldScrambleTeams;

const _: fn(
	&sys::CTFGameRules__bindgen_vtable,
) -> unsafe extern "C" fn(*mut sys::CTFGameRules) -> bool =
	|vtable| vtable.CTFGameRules_ShouldSwitchTeams;

const _: fn(&sys::CTFGameRules__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CTFGameRules) =
	|vtable| vtable.CTFGameRules_CleanUpMap;

const _: fn(&sys::CTFGameRules__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CTFGameRules) =
	|vtable| vtable.CTFGameRules_SetupOnRoundRunning;

const _: fn(&sys::CTFGameRules__bindgen_vtable) -> unsafe extern "C" fn(*mut sys::CTFGameRules) =
	|vtable| vtable.CTFGameRules_SetupOnRoundStart;

/// The slot of `CanHaveAmmo(CBaseCombatCharacter *, int)` in `CTFGameRules`'
/// primary vtable, from the generated binding, which names the overload
/// taking an ammo name `CanHaveAmmo1`.
#[doc(alias("CanHaveAmmo"))]
pub const CAN_HAVE_AMMO_SLOT: usize = retail_slot!(CTFGameRules_CanHaveAmmo);

/// The slot of `CleanUpMap` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("CleanUpMap"))]
pub const CLEAN_UP_MAP_SLOT: usize = retail_slot!(CTFGameRules_CleanUpMap);

/// The mangled symbol of `CTFGameRules::CleanUpMap()`, whose function
/// [`CLEAN_UP_MAP_SLOT`] must hold on Linux.
#[cfg(target_os = "linux")]
const CLEAN_UP_MAP_SYMBOL: &[u8] = b"_ZN12CTFGameRules10CleanUpMapEv";

/// Where retail TF2 inserted `GetNetPropDataMap` into the game rules' vtable.
const NETPROP_DATA_MAP_SLOT: usize = cfg_select! {
	target_os = "windows" => 40,
	target_os = "linux" => 41,
};

/// The slot of `FlagsMayBeCapped` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("FlagsMayBeCapped"))]
pub const FLAGS_MAY_BE_CAPPED_SLOT: usize = retail_slot!(CTFGameRules_FlagsMayBeCapped);

/// The name of TF2's game rules class in its run-time type information.
pub const GAME_RULES_CLASS: &str = "CTFGameRules";

/// `GR_STATE_BETWEEN_RNDS`: players ready up, between Mann vs. Machine's waves
/// or before a matchmade game (`UsePlayerReadyStatusMode`).
pub const GR_STATE_BETWEEN_RNDS: c_int = 10;

/// `GR_STATE_BONUS`: a bonus round.
pub const GR_STATE_BONUS: c_int = 9;

/// `GR_STATE_GAME_OVER`: the game ended, as the map is about to change.
pub const GR_STATE_GAME_OVER: c_int = 8;

/// `GR_STATE_INIT`: the game rules were just created.
pub const GR_STATE_INIT: c_int = 0;

/// `GR_STATE_PREGAME`: before players are ready, before the game starts.
pub const GR_STATE_PREGAME: c_int = 1;

/// `GR_STATE_PREROUND`: a round was set up, and players wait to move.
pub const GR_STATE_PREROUND: c_int = 3;

/// `GR_STATE_RESTART`: the round is restarting.
pub const GR_STATE_RESTART: c_int = 6;

/// `GR_STATE_RND_RUNNING`: a round is being played.
pub const GR_STATE_RND_RUNNING: c_int = 4;

/// `GR_STATE_STALEMATE`: sudden death, or an arena round.
pub const GR_STATE_STALEMATE: c_int = 7;

/// `GR_STATE_STARTGAME`: players are ready, and the first round is about to
/// be set up, a tick later.
pub const GR_STATE_STARTGAME: c_int = 2;

/// `GR_STATE_TEAM_WIN`: a team won the round.
pub const GR_STATE_TEAM_WIN: c_int = 5;

/// The slot of `BHavePlayers` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("BHavePlayers"))]
pub const HAVE_PLAYERS_SLOT: usize = retail_slot!(CTFGameRules_BHavePlayers);

/// The slot of `IsHolidayActive` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("IsHolidayActive"))]
pub const IS_HOLIDAY_ACTIVE_SLOT: usize = retail_slot!(CTFGameRules_IsHolidayActive);

/// The slot of `FPlayerCanTakeDamage` in `CTFGameRules`' primary vtable,
/// from the generated binding.
#[doc(alias("FPlayerCanTakeDamage"))]
pub const PLAYER_CAN_TAKE_DAMAGE_SLOT: usize = retail_slot!(CTFGameRules_FPlayerCanTakeDamage);

/// The slot of `PlayerMayBlockPoint` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("PlayerMayBlockPoint"))]
pub const PLAYER_MAY_BLOCK_POINT_SLOT: usize = retail_slot!(CTFGameRules_PlayerMayBlockPoint);

/// The slot of `PlayerMayCapturePoint` in `CTFGameRules`' primary vtable,
/// from the generated binding.
#[doc(alias("PlayerMayCapturePoint"))]
pub const PLAYER_MAY_CAPTURE_POINT_SLOT: usize = retail_slot!(CTFGameRules_PlayerMayCapturePoint);

/// The slot of `PointsMayBeCaptured` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("PointsMayBeCaptured"))]
pub const POINTS_MAY_BE_CAPTURED_SLOT: usize = retail_slot!(CTFGameRules_PointsMayBeCaptured);

/// The slot of `RoundCleanupShouldIgnore` in `CTFGameRules`' primary vtable,
/// from the generated binding.
#[doc(alias("RoundCleanupShouldIgnore"))]
pub const ROUND_CLEANUP_SHOULD_IGNORE_SLOT: usize =
	retail_slot!(CTFGameRules_RoundCleanupShouldIgnore);

/// The slot of `SetStalemate` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("SetStalemate"))]
pub const SET_STALEMATE_SLOT: usize = retail_slot!(CTFGameRules_SetStalemate);

/// The slot of `SetWinningTeam` in `CTFGameRules`' primary vtable, from the
/// generated binding.
#[doc(alias("SetWinningTeam"))]
pub const SET_WINNING_TEAM_SLOT: usize = retail_slot!(CTFGameRules_SetWinningTeam);

/// The slot of `SetupOnRoundRunning` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("SetupOnRoundRunning"))]
pub const SETUP_ON_ROUND_RUNNING_SLOT: usize = retail_slot!(CTFGameRules_SetupOnRoundRunning);

/// The slot of `SetupOnRoundStart` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("SetupOnRoundStart"))]
pub const SETUP_ON_ROUND_START_SLOT: usize = retail_slot!(CTFGameRules_SetupOnRoundStart);

/// The slot of `ShouldBalanceTeams` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("ShouldBalanceTeams"))]
pub const SHOULD_BALANCE_TEAMS_SLOT: usize = retail_slot!(CTFGameRules_ShouldBalanceTeams);

/// The slot of `ShouldCreateEntity` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("ShouldCreateEntity"))]
pub const SHOULD_CREATE_ENTITY_SLOT: usize = retail_slot!(CTFGameRules_ShouldCreateEntity);

/// The slot of `ShouldScrambleTeams` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("ShouldScrambleTeams"))]
pub const SHOULD_SCRAMBLE_TEAMS_SLOT: usize = retail_slot!(CTFGameRules_ShouldScrambleTeams);

/// The slot of `ShouldSwitchTeams` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("ShouldSwitchTeams"))]
pub const SHOULD_SWITCH_TEAMS_SLOT: usize = retail_slot!(CTFGameRules_ShouldSwitchTeams);

/// `STALEMATE_JOIN_MID` from `game/shared/teamplayroundbased_gamerules.h`: a
/// stalemate because players joined mid-round.
pub const STALEMATE_JOIN_MID: c_int = 0;

/// `STALEMATE_SERVER_TIMELIMIT`: a stalemate because the map's time limit ran
/// out.
pub const STALEMATE_SERVER_TIMELIMIT: c_int = 2;

/// `STALEMATE_TIMER`: a stalemate because the round timer ran out.
pub const STALEMATE_TIMER: c_int = 1;

/// The slot of `TeamMayCapturePoint` in `CTFGameRules`' primary vtable, from
/// the generated binding.
#[doc(alias("TeamMayCapturePoint"))]
pub const TEAM_MAY_CAPTURE_POINT_SLOT: usize = retail_slot!(CTFGameRules_TeamMayCapturePoint);

/// `TEAM_ROLE_ATTACKERS`: a team attacking the objectives.
pub const TEAM_ROLE_ATTACKERS: c_int = 2;

/// `TEAM_ROLE_DEFENDERS`: a team defending the objectives.
pub const TEAM_ROLE_DEFENDERS: c_int = 1;

/// `TEAM_ROLE_NONE` from `game/shared/tf/tf_shareddefs.h`: a team neither
/// attacking nor defending.
pub const TEAM_ROLE_NONE: c_int = 0;

/// Calls `CTFGameRules::CanHaveAmmo`, which tells whether `player` holds less
/// of the ammo type `ammo_type`, an index of `m_iAmmo`, than their max, as
/// their class and items make it (`CTFPlayer::GetMaxAmmo`).
///
/// The method is called at [`CAN_HAVE_AMMO_SLOT`].
///
/// # Safety
///
/// `rules` must point to live TF2 game rules with the retail vtable layout
/// described by this module, `player` to a live `CTFPlayer`, and the call must
/// be made on the server's main thread.
#[doc(alias("CanHaveAmmo"))]
pub unsafe fn can_have_ammo(
	rules: NonNull<c_void>,
	player: NonNull<sys::CBaseCombatCharacter>,
	ammo_type: c_int,
) -> bool {
	let rules = rules.as_ptr();

	// SAFETY: The caller promises a live CTFGameRules, whose primary vtable
	// holds CanHaveAmmoFn at CAN_HAVE_AMMO_SLOT.
	unsafe {
		let method = vtable_pointer::<CanHaveAmmoFn>(rules)
			.add(CAN_HAVE_AMMO_SLOT)
			.read();
		method(rules, player.as_ptr(), ammo_type)
	}
}

/// Finds the unique primary vtable of `CTFGameRules` whose
/// [`CLEAN_UP_MAP_SLOT`] entry is executable, from the run-time type
/// information of the module whose `CreateInterface` export is `factory`,
/// such as the game server module. On Linux, the entry must also be the
/// function the module's symbols name `CTFGameRules::CleanUpMap`, according
/// to the file's relocation before any hook replaced the live slot.
/// On Windows, the table must have `CTFGameRules::GetNetPropDataMap` at the
/// slot that distinguishes the retail layout from the public headers.
/// Returns `Ok(None)` if there is no such table, or more than one.
///
/// The address is metadata from a snapshot of the module: it does not keep
/// the module loaded, and the table is the class's only while the module
/// stays loaded.
///
/// # Safety
///
/// `factory` must be the `CreateInterface` export of a module that stays
/// loaded throughout this call.
pub unsafe fn find_game_rules_vtable(
	factory: CreateInterfaceFn,
) -> Result<Option<NonNull<*mut c_void>>, util::Error> {
	// SAFETY: The factory is an executable address in its module, which the
	// caller keeps loaded while it is inspected.
	let image = unsafe { Image::load(factory as usize) }?;

	let Some(vtable) = image.primary_vtable(GAME_RULES_CLASS, CLEAN_UP_MAP_SLOT) else {
		return Ok(None);
	};

	#[cfg(target_os = "windows")]
	if windows_netprop_data_map(&image, vtable).is_none() {
		return Ok(None);
	}

	#[cfg(target_os = "linux")]
	{
		let entry = CLEAN_UP_MAP_SLOT
			.checked_mul(size_of::<usize>())
			.and_then(|offset| vtable.checked_add(offset));

		// SAFETY: As for the image above.
		let elf = unsafe { LoadedElf::at(factory as usize) }?;

		let original = entry.and_then(|address| elf.original_function(address));

		if original.is_none() || original != elf.function_address(CLEAN_UP_MAP_SYMBOL) {
			return Ok(None);
		}
	}

	Ok(NonNull::new(vtable as *mut *mut c_void))
}

/// Checks the Windows retail-only slot without examining the bodies of
/// methods that other plugins may already have hooked.
#[cfg(target_os = "windows")]
fn windows_netprop_data_map(image: &Image, vtable: usize) -> Option<()> {
	let entry = vtable.checked_add(NETPROP_DATA_MAP_SLOT * size_of::<usize>())?;
	let getter = word_at(image.read(entry, size_of::<usize>())?, 0)?;
	let code = image.read(getter, 8)?;

	// GetNetPropDataMap is `lea rax, [rip + disp32]; ret` and returns the
	// address of a datamap whose class name is CTFGameRules.
	if !image.executable(getter) || code[..3] != [0x48, 0x8d, 0x05] || code[7] != 0xc3 {
		return None;
	}

	let map = relative(getter, code, 3)?;
	let class = map.checked_add(std::mem::offset_of!(sys::datamap_t, dataClassName))?;
	let name = word_at(image.read(class, size_of::<usize>())?, 0)?;
	let expected = c"CTFGameRules".to_bytes_with_nul();
	(image.read(name, expected.len())? == expected).then_some(())
}

/// Calls `CTFGameRules::IsHolidayActive`, which tells whether the `EHoliday`
/// is active, as `tf_forced_holiday`, the date and the level's holiday make
/// it, and as hooks of the method decide.
///
/// The method is called at [`IS_HOLIDAY_ACTIVE_SLOT`].
///
/// # Safety
///
/// `rules` must point to live TF2 game rules with the retail vtable layout
/// described by this module, and the call must be made on the server's main
/// thread.
#[doc(alias("IsHolidayActive"))]
pub unsafe fn is_holiday_active(rules: NonNull<c_void>, holiday: c_int) -> bool {
	let rules = rules.as_ptr();

	// SAFETY: The caller promises a live CTFGameRules, whose primary vtable
	// holds IsHolidayActiveFn at IS_HOLIDAY_ACTIVE_SLOT.
	unsafe {
		let method = vtable_pointer::<IsHolidayActiveFn>(rules)
			.add(IS_HOLIDAY_ACTIVE_SLOT)
			.read();
		method(rules, holiday)
	}
}

/// Calls `CTFGameRules::SetStalemate`, which starts sudden death for the
/// `STALEMATE_` reason, or ends the round without a winner while
/// `mp_stalemate_enable` is off, unless the round is already a stalemate, or a
/// tournament has not started.
///
/// The method is called at [`SET_STALEMATE_SLOT`].
///
/// # Safety
///
/// - `rules` must point to live TF2 game rules with the retail vtable layout
///   described by this module, and the call must be made on the server's main
///   thread.
/// - Everything the method runs, such as the `teamplay_round_stalemate`
///   event's listeners, must free entities only through deferred deletion.
#[doc(alias("SetStalemate"))]
pub unsafe fn set_stalemate(
	rules: NonNull<c_void>,
	reason: c_int,
	force_map_reset: bool,
	switch_teams: bool,
) {
	let rules = rules.as_ptr();

	// SAFETY: The caller promises a live CTFGameRules, whose primary vtable
	// holds SetStalemateFn at SET_STALEMATE_SLOT, and the rest above.
	unsafe {
		let method = vtable_pointer::<SetStalemateFn>(rules)
			.add(SET_STALEMATE_SLOT)
			.read();
		method(rules, reason, force_map_reset, switch_teams)
	}
}

/// Calls `CTFGameRules::SetWinningTeam`, which ends the round with a win for
/// `team`, or without a winner for `TEAM_UNASSIGNED`, and starts the bonus
/// round, in which the winners are crit boosted, and the losers humiliated.
///
/// TF2's part of the method runs first, and always: it crit boosts the
/// team's living players for the bonus round, and adds King of the Hill's and
/// Payload Race's progress to the teams' statistics. Only then does the base
/// class refuse a team that is neither `TEAM_UNASSIGNED` nor a playing team,
/// a round a team already won, and any win during commentary.
///
/// The method is called at [`SET_WINNING_TEAM_SLOT`].
///
/// # Safety
///
/// - `rules` must point to live TF2 game rules with the retail vtable layout
///   described by this module, and the call must be made on the server's main
///   thread.
/// - On a King of the Hill level, both teams' King of the Hill timers must
///   exist, as the level's `tf_logic_koth` makes them: the method reads them
///   without checking.
/// - Everything the method runs, such as the `teamplay_round_win` event's
///   listeners, must free entities only through deferred deletion.
#[doc(alias("SetWinningTeam"))]
pub unsafe fn set_winning_team(
	rules: NonNull<c_void>,
	team: c_int,
	reason: c_int,
	force_map_reset: bool,
	switch_teams: bool,
	dont_add_score: bool,
	final_round: bool,
) {
	let rules = rules.as_ptr();

	// SAFETY: The caller promises a live CTFGameRules, whose primary vtable
	// holds SetWinningTeamFn at SET_WINNING_TEAM_SLOT, and the rest above.
	unsafe {
		let method = vtable_pointer::<SetWinningTeamFn>(rules)
			.add(SET_WINNING_TEAM_SLOT)
			.read();
		method(
			rules,
			team,
			reason,
			force_map_reset,
			switch_teams,
			dont_add_score,
			final_round,
		)
	}
}
