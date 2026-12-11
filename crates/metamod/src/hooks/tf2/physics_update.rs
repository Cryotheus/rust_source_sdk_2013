//! TF2 physics update hooks, which run before and after the game's
//! `CBaseEntity::VPhysicsUpdate` for the entities of the classes they cover.
//!
//! Once a tick, after VPhysics simulated the tick, the game calls the method
//! of each entity whose physics object moved, and the entity follows its
//! object there. TF2's grenades, which its grenade and stickybomb launchers,
//! its jars, the Loose Cannon, the Sandman, the Wrap Assassin and the Flying
//! Guillotine fire or throw, pass through players and buildings in VPhysics,
//! so they trace ahead in the method, touch what the trace hits, and bounce
//! off it if it is a player or building of a team
//! (`CTFWeaponBaseGrenadeProj::VPhysicsUpdate`). The step is over by then,
//! and the touches of objects in contact are still buffered, so the game sets
//! the grenade's velocity there, and the callback may too. The hooks cover
//! classes as [`crate::hooks::tf2::class`] describes.
//!
//! Under SourceHook, `VPhysicsUpdate` takes a hook manager, which every handle
//! shares.

use crate::MetamodApi;
use crate::hook::{HookAction, HookTiming, VirtualFunction};
use crate::hooks::tf2::class::ClassHooks;
use source_sdk_2013::entities::Entity;
use source_sdk_2013::raw::tf2::virtuals::{VPHYSICS_UPDATE_SLOT, VPhysicsUpdateFn};
use source_sdk_2013::tf2::class_targets::BaseEntity;
use source_sdk_2013::{Server, ServerBinding};

/// A callback-scoped server, whether the game's method is about to run or
/// ran, and the entity whose physics object it updates, which
/// [`Entity::physics_object`] holds. A panic is contained by the hook
/// dispatcher.
pub type PhysicsUpdateFn = for<'s> fn(Server<'s>, HookTiming, Entity<'s>);

/// Before the game's method, then after it.
const AROUND: &[HookTiming] = &[HookTiming::Post, HookTiming::Pre];

/// `VPhysicsUpdate` in an entity's primary vtable.
const VPHYSICS_UPDATE: VirtualFunction<VPhysicsUpdateFn> =
	VirtualFunction::new(VPHYSICS_UPDATE_SLOT);

impl MetamodApi<'_> {
	/// Runs `callback` before and after each `CBaseEntity::VPhysicsUpdate` of
	/// the entities of the classes the returned hooks cover, which are none
	/// until [`ClassHooks::cover`] covers them: once a tick for each entity
	/// whose physics object moved, after VPhysics simulated the tick.
	///
	/// `binding` must describe the running server. The callback must not
	/// delete entities immediately, as [`Server::new`] requires.
	pub fn hook_physics_updates(
		self,
		binding: ServerBinding,
		callback: PhysicsUpdateFn,
	) -> ClassHooks<BaseEntity> {
		ClassHooks::new(
			binding,
			callback,
			VPHYSICS_UPDATE,
			AROUND,
			|server, callback, entity, call| {
				callback(server, call.timing(), entity);
				HookAction::Ignore
			},
		)
	}
}
