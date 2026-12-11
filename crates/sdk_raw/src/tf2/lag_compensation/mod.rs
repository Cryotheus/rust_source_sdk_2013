//! TF2's lag compensation: the game's one `CLagCompensationManager`
//! (`game/server/player_lagcompensation.cpp`), which moves the other players
//! back to where a player saw them while the game runs that player's attack,
//! and back again once it is done.
//!
//! The game reaches the manager only through its `ILagCompensationManager`
//! interface, the global `lagcompensation`
//! (`game/server/ilagcompensationmanager.h`), whose three virtual methods
//! [`START_LAG_COMPENSATION_SLOT`], [`FINISH_LAG_COMPENSATION_SLOT`] and
//! [`IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT`] name. The interface is the
//! manager's second base, after `CAutoGameSystemPerFrame`, so its methods are
//! in a vtable of the manager's other than its primary one.
//! [`LagCompensationManager::cached`] finds that table in the game server
//! module: on Windows through the manager's run-time type information, as the
//! one vtable of the class past its start, and on Linux through the global's
//! symbol, which needs an unstripped `server_srv.so`, and the type information
//! of the table it points to. In retail TF2's Windows `server.dll` every
//! caller loads the global and calls through the table: nothing calls the
//! methods directly, so a hook of the table sees every call.
//!
//! TF2 starts lag compensation as a player's guns fire their bullets
//! (`FX_FireBullets`), as a melee weapon swings and as a few other weapons
//! trace their attacks, each time with the command the game runs, and finishes
//! it before that command's run returns. `StartLagCompensation` returns at
//! once, compensating nothing, for a player who turned it off
//! (`cl_lagcompensation 0`), a bot or an observer, on a server of one player
//! slot, and with `sv_unlag 0`; otherwise it marks the manager as compensating,
//! which `IsCurrentlyDoingLagCompensation` reports until
//! `FinishLagCompensation`.
//!
//! [`target_tick`] works out the tick a player saw the others at, as
//! `StartLagCompensation` does, in which retail TF2's Windows `server.dll`
//! matches the SDK's source.
//!
//! # Caching
//!
//! [`LagCompensationManager::cached`] keeps the last successful resolution
//! for the rest of the process in a [`ModuleCache`], keyed as
//! [`ServerRagdolls::cached`](crate::tf2::ragdolls::ServerRagdolls::cached)
//! is, under the same assumption. Failures are not kept.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

#[cfg(test)]
#[path = "../../tests/tf2/lag_compensation.rs"]
mod tests;

use crate::interfaces::CreateInterfaceFn;
use crate::util::{ModuleCache, ModuleKey};
use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

/// The signature of `ILagCompensationManager::FinishLagCompensation`,
/// `void (CBasePlayer *player)`, with the interface as its receiver: puts back
/// what the compensation for `player` moved.
#[doc(alias("FinishLagCompensation"))]
pub type FinishLagCompensationFn =
	unsafe extern "C" fn(this: *mut c_void, player: *mut sys::CBasePlayer);

/// The signature of `ILagCompensationManager::IsCurrentlyDoingLagCompensation`,
/// `bool () const`, with the interface as its receiver.
#[doc(alias("IsCurrentlyDoingLagCompensation"))]
pub type IsCurrentlyDoingLagCompensationFn = unsafe extern "C" fn(this: *const c_void) -> bool;

/// The signature of `ILagCompensationManager::StartLagCompensation`,
/// `void (CBasePlayer *player, CUserCmd *cmd)`, with the interface as its
/// receiver: compensates for `player`, whose command `cmd` the game runs.
#[doc(alias("StartLagCompensation"))]
pub type StartLagCompensationFn =
	unsafe extern "C" fn(this: *mut c_void, player: *mut sys::CBasePlayer, cmd: *mut sys::CUserCmd);

/// The slot of `FinishLagCompensation` in the interface's vtable.
#[doc(alias("FinishLagCompensation"))]
pub const FINISH_LAG_COMPENSATION_SLOT: usize = 1;

/// The slot of `IsCurrentlyDoingLagCompensation` in the interface's vtable.
#[doc(alias("IsCurrentlyDoingLagCompensation"))]
pub const IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT: usize = 2;

/// The undecorated name of the manager's class, by which its run-time type
/// information is found.
pub const MANAGER_CLASS: &str = "CLagCompensationManager";

/// The farthest apart, in seconds, the tick a player's command names and the
/// tick their latency points to may be before [`target_tick`] goes by their
/// latency alone, as `StartLagCompensation` does.
pub const MAX_COMMAND_TIME_ERROR: f32 = 0.2;

/// The slot of `StartLagCompensation` in the interface's vtable. The
/// interface has no base and no virtual destructor, and declares
/// `StartLagCompensation`, `FinishLagCompensation` and
/// `IsCurrentlyDoingLagCompensation`, in that order.
#[doc(alias("StartLagCompensation"))]
pub const START_LAG_COMPENSATION_SLOT: usize = 0;

/// The last resolution [`LagCompensationManager::cached`] kept: the address of
/// the interface's vtable.
static CACHE: ModuleCache<usize> = ModuleCache::new();

/// Why the lag compensation manager could not be found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LagCompensationError {
	/// The game server module's lag compensation manager was not found, or
	/// was not laid out as retail TF2's, as the [module documentation](self)
	/// describes.
	#[error("the game's lag compensation manager could not be found")]
	Unresolved,
}

/// The `ILagCompensationManager` vtable of TF2's lag compensation manager,
/// resolved in a game server module, whose slots a hook can take.
///
/// It is a plain address the resolver verified, so it is `Copy`, `Send` and
/// `Sync`. Holding one does not keep that module loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LagCompensationManager {
	vtable: NonNull<*mut c_void>,
}

impl LagCompensationManager {
	/// Finds the interface's vtable in the module whose `CreateInterface`
	/// export is `factory`, as the [module documentation](self) describes,
	/// inspecting each module only once, as the [caching](self#caching)
	/// section describes.
	///
	/// Fails with [`LagCompensationError::Unresolved`] if no loaded module
	/// contains `factory`, or if resolution fails. A failure is not kept.
	///
	/// # Safety
	///
	/// - `factory` must be the `CreateInterface` export of a module that stays
	///   loaded, with its image mappings unchanged, for the whole call.
	/// - If an earlier call resolved a module mapped at the same base, with its
	///   `CreateInterface` at the same address, the module containing `factory`
	///   must be that same image, since a cache hit returns that call's table
	///   without inspecting the module. This holds under the assumption
	///   [`ModuleCache`] describes.
	pub unsafe fn cached(factory: CreateInterfaceFn) -> Result<Self, LagCompensationError> {
		let factory = factory as usize;

		// SAFETY: The caller keeps the factory's module loaded for this call.
		let key =
			unsafe { ModuleKey::of(factory) }.map_err(|_| LagCompensationError::Unresolved)?;

		let vtable = CACHE.get_or_resolve(key, || {
			// SAFETY: The caller keeps the factory's module loaded, with its image
			// mappings unchanged, for this call.
			unsafe { platform::resolve(factory) }.ok_or(LagCompensationError::Unresolved)
		})?;

		NonNull::new(ptr::with_exposed_provenance_mut(vtable))
			.map(|vtable| Self { vtable })
			.ok_or(LagCompensationError::Unresolved)
	}

	/// The address of the interface's vtable, which holds the methods at the
	/// `*_SLOT` constants' slots.
	pub const fn vtable(self) -> NonNull<*mut c_void> {
		self.vtable
	}
}

// SAFETY: The table is read-only data of the game server module, whose
// address alone this holds.
unsafe impl Send for LagCompensationManager {}

// SAFETY: As for `Send`.
unsafe impl Sync for LagCompensationManager {}

/// The tick at which `StartLagCompensation` takes a player to have seen the
/// other players, for a command of theirs made at `command_tick`, run at
/// `tick` with `interval` seconds a tick.
///
/// The player's game shows others `lerp_time` seconds in the past (their
/// `m_fLerpTime`, from `cl_interp` and `cl_interp_ratio`), counted in whole
/// ticks, so the command's tick less those ticks is when they saw them. That
/// is trusted while it is within [`MAX_COMMAND_TIME_ERROR`] of what their
/// `latency` (`GetLatency(FLOW_OUTGOING)`, 0 without a channel) and those
/// ticks point to, capped at `max_unlag` seconds (`sv_maxunlag`); otherwise
/// the tick is worked out from those alone.
#[doc(alias("StartLagCompensation"))]
pub fn target_tick(
	tick: c_int,
	interval: f32,
	command_tick: c_int,
	latency: f32,
	lerp_time: f32,
	max_unlag: f32,
) -> c_int {
	let to_ticks = |time: f32| (0.5 + time / interval) as c_int;
	let lerp_ticks = to_ticks(lerp_time);
	let correct = (latency + lerp_ticks as f32 * interval)
		.max(0.0)
		.min(max_unlag);
	let target = command_tick.wrapping_sub(lerp_ticks);
	let error = correct - tick.wrapping_sub(target) as f32 * interval;

	if error.abs() > MAX_COMMAND_TIME_ERROR {
		tick.wrapping_sub(to_ticks(correct))
	} else {
		target
	}
}
