//! TF2 building max health hooks, which run after the game's
//! `CBaseObject::GetMaxHealthForCurrentLevel` for the buildings of the classes
//! they cover, and may change the most health it answers.
//!
//! TF2 asks as a building spawns, starts each level, becomes a mini-building,
//! is redeployed after being carried and reverse-builds, and sets the
//! building's max health (`m_iMaxHealth`) to the answer, which clients show,
//! repairs and healing stop at, and construction raises the health toward. As
//! a building starts a level, TF2 fills its health to the answer too. A
//! changed answer so applies from the next time TF2 asks; a building that
//! stands already keeps the max health it has until then.
//!
//! The sentry's and the dispenser's constructors ask too, before the building
//! has an edict, a class name, a type or an owner; spawning asks again, and
//! sets the max health anew. A callback reading more than the entity's
//! pointer should leave the constructors' answer as it is, as for an entity
//! without an [`edict`](Entity::edict).
//!
//! The hooks cover classes as [`crate::hooks::tf2::class`] describes, such as
//! those of [`ClassTargets::objects`](source_sdk_2013::tf2::class_targets::ClassTargets::objects).
//! Under SourceHook, `GetMaxHealthForCurrentLevel` takes a hook manager, which
//! every handle shares.

use crate::MetamodApi;
use crate::hook::{HookAction, HookTiming, VirtualFunction};
use crate::hooks::tf2::class::ClassHooks;
use source_sdk_2013::entities::Entity;

use source_sdk_2013::raw::tf2::buildings::{
	GET_MAX_HEALTH_FOR_CURRENT_LEVEL_SLOT, GetMaxHealthForCurrentLevelFn,
};

use source_sdk_2013::tf2::class_targets::BaseObject;
use source_sdk_2013::{Server, ServerBinding};
use std::ffi::c_int;

/// A callback-scoped server, the building, and the most health the game, or
/// an earlier hook, gives it at its level, returning the most health to give
/// it instead, if that differs. A panic is contained by the hook dispatcher,
/// and keeps the game's answer.
pub type BuildingMaxHealthFn = for<'s> fn(Server<'s>, Entity<'s>, c_int) -> Option<c_int>;

/// `GetMaxHealthForCurrentLevel` in a building's primary vtable.
const GET_MAX_HEALTH_FOR_CURRENT_LEVEL: VirtualFunction<GetMaxHealthForCurrentLevelFn> =
	VirtualFunction::new(GET_MAX_HEALTH_FOR_CURRENT_LEVEL_SLOT);

impl MetamodApi<'_> {
	/// Runs `callback` after each `CBaseObject::GetMaxHealthForCurrentLevel`
	/// of the buildings of the classes the returned hooks cover, which are
	/// none until [`ClassHooks::cover`] covers them, and answers the most
	/// health it returns instead, if any; see the [module
	/// documentation](crate::hooks::tf2::building_health).
	///
	/// `binding` must describe the running server. The callback must not
	/// delete entities immediately, as [`Server::new`] requires.
	pub fn hook_building_max_health(
		self,
		binding: ServerBinding,
		callback: BuildingMaxHealthFn,
	) -> ClassHooks<BaseObject> {
		ClassHooks::new(
			binding,
			callback,
			GET_MAX_HEALTH_FOR_CURRENT_LEVEL,
			&[HookTiming::Post],
			|server, callback, building, call| {
				let most = call.return_value().unwrap_or_default();

				match callback(server, building, most) {
					Some(answer) if answer != most => HookAction::Override(answer),
					_ => HookAction::Ignore,
				}
			},
		)
	}
}
