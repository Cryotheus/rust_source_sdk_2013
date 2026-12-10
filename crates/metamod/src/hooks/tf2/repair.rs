//! TF2 building repair hooks, which run before and after the game's
//! `CBaseObject::Command_Repair` for the buildings of the classes they cover.
//!
//! TF2 repairs a building for a player's metal through `Command_Repair`: as an
//! Engineer's wrench hits a building of their team that lacks health
//! (`CBaseObject::OnWrenchHit`, and the sentry gun's), and as a Rescue
//! Ranger's bolt hits one. It takes the most health to repair and how much
//! health a metal repairs, rounds the cost up, lowers it to the metal the
//! player holds, takes it from them, and raises the building's health by the
//! cost times that ratio, held under its max health. A wrench repairs 3
//! health a metal, a bolt 4, and the teleporter overrides the method to repair
//! 5 a metal whatever it is passed, and its matching teleporter as much. A
//! building redeploying after being carried gets no health past what it had
//! as it was picked up, and costs nothing then.
//!
//! The hooks run around the whole of the method, the teleporter's included:
//! a callback before it can change what the player holds, which the method
//! spends from, and one after it sees what it repaired and spent. The hooks
//! cover classes as [`crate::hooks::tf2::class`] describes, such as those of
//! [`ClassTargets::objects`](source_sdk_2013::tf2::class_targets::ClassTargets::objects):
//! cover each building class to hook every repair, as the teleporter's method
//! differs from the others'. Under SourceHook, `Command_Repair` takes a hook
//! manager, which every handle shares.

use crate::MetamodApi;
use crate::hook::{HookAction, HookTiming, VirtualFunction};
use crate::hooks::tf2::class::ClassHooks;
use source_sdk_2013::entities::Entity;
use source_sdk_2013::raw::tf2::buildings::{COMMAND_REPAIR_SLOT, CommandRepairFn};
use source_sdk_2013::tf2::class_targets::BaseObject;
use source_sdk_2013::{Server, ServerBinding};
use std::ffi::c_int;
use std::ptr::NonNull;

/// A callback-scoped server, whether the game's repair is about to run or
/// ran, and the repair. A panic is contained by the hook dispatcher.
pub type RepairFn = for<'s> fn(Server<'s>, HookTiming, Repair<'s>);

/// Before the game's method, then after it.
const AROUND: &[HookTiming] = &[HookTiming::Post, HookTiming::Pre];

/// `Command_Repair` in a building's primary vtable.
const COMMAND_REPAIR: VirtualFunction<CommandRepairFn> = VirtualFunction::new(COMMAND_REPAIR_SLOT);

/// A player repairing a building for their metal.
#[derive(Debug, Clone, Copy)]
pub struct Repair<'s> {
	/// The most health to repair, before [`Self::modifier`].
	pub amount: f32,

	/// The building.
	pub building: Entity<'s>,

	/// How much health a metal repairs, as passed: the teleporter repairs 5
	/// a metal whatever it is.
	pub metal_ratio: f32,

	/// What [`Self::amount`] is multiplied by.
	pub modifier: f32,

	/// The player who pays.
	pub player: Entity<'s>,

	/// After the game's method, the health it reports repairing, or what a
	/// hook made it return instead. `None` before it.
	pub repaired: Option<c_int>,
}

impl MetamodApi<'_> {
	/// Runs `callback` before and after each `CBaseObject::Command_Repair` of
	/// the buildings of the classes the returned hooks cover, which are none
	/// until [`ClassHooks::cover`] covers them; see the [module
	/// documentation](crate::hooks::tf2::repair).
	///
	/// `binding` must describe the running server. The callback must not
	/// delete entities immediately, as [`Server::new`] requires.
	pub fn hook_repairs(
		self,
		binding: ServerBinding,
		callback: RepairFn,
	) -> ClassHooks<BaseObject> {
		ClassHooks::new(
			binding,
			callback,
			COMMAND_REPAIR,
			AROUND,
			|server, callback, building, call| {
				let (player, amount, modifier, metal_ratio, _) = call.args();

				let Some(player) = NonNull::new(player) else {
					return HookAction::Ignore;
				};

				// SAFETY: The game passes the live player who repairs the
				// building, who stays in the entity list through the call.
				let player = unsafe { Entity::from_live(server, player) };

				let repaired = match call.timing() {
					HookTiming::Pre => None,
					HookTiming::Post => call.return_value(),
				};

				let repair = Repair {
					amount,
					building,
					metal_ratio,
					modifier,
					player,
					repaired,
				};

				callback(server, call.timing(), repair);
				HookAction::Ignore
			},
		)
	}
}
