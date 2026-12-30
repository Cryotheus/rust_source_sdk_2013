//! How an entity moves: its flags (`m_fFlags`), move type, velocity, gravity
//! and friction, the entity it moves with, and its VPhysics object
//! ([`PhysicsObject`]).
//!
//! [`ServerTools::set_move_type`] changes how the game moves an entity.

#[cfg(test)]
#[path = "../tests/entities/movement.rs"]
mod tests;

use crate::NotThreadSafe;
use crate::entities::fields::{BaseField, FieldError};
use crate::entities::{Entity, EntityHandle};
use crate::interfaces::{ServerTools, ValveEngine};
use crate::math::{QAngle, Vector};

use sdk_raw::entities::flags::{
	FL_AIMTARGET, FL_ANIMDUCKING, FL_ATCONTROLS, FL_BASEVELOCITY, FL_CLIENT, FL_CONVEYOR,
	FL_DISSOLVING, FL_DONTTOUCH, FL_DUCKING, FL_FAKECLIENT, FL_FLY, FL_FROZEN, FL_GODMODE,
	FL_GRAPHED, FL_GRENADE, FL_INRAIN, FL_INWATER, FL_KILLME, FL_NOTARGET, FL_NPC, FL_OBJECT,
	FL_ONFIRE, FL_ONGROUND, FL_ONTRAIN, FL_PARTIALGROUND, FL_STATICPROP, FL_STEPMOVEMENT, FL_SWIM,
	FL_TRANSRAGDOLL, FL_UNBLOCKABLE_BY_PLAYER, FL_WATERJUMP, FL_WORLDBRUSH,
};

use sdk_raw::entities::{
	EFL_BOT_FROZEN, EFL_CHECK_UNTOUCH, EFL_DIRTY_ABSANGVELOCITY, EFL_DIRTY_ABSTRANSFORM,
	EFL_DIRTY_ABSVELOCITY, EFL_DIRTY_SHADOWUPDATE, EFL_DIRTY_SPATIAL_PARTITION,
	EFL_DIRTY_SURROUNDING_COLLISION_BOUNDS, EFL_DONTBLOCKLOS, EFL_DONTWALKON, EFL_DORMANT,
	EFL_FORCE_ALLOW_MOVEPARENT, EFL_FORCE_CHECK_TRANSMIT, EFL_HAS_PLAYER_CHILD, EFL_IN_SKYBOX,
	EFL_IS_BEING_LIFTED_BY_BARNACLE, EFL_KEEP_ON_RECREATE_ENTITIES, EFL_KILLME,
	EFL_NO_AUTO_EDICT_ATTACH, EFL_NO_DAMAGE_FORCES, EFL_NO_DISSOLVE,
	EFL_NO_GAME_PHYSICS_SIMULATION, EFL_NO_MEGAPHYSCANNON_RAGDOLL, EFL_NO_PHYSCANNON_INTERACTION,
	EFL_NO_ROTORWASH_PUSH, EFL_NO_THINK_FUNCTION, EFL_NO_WATER_VELOCITY_CHANGE, EFL_NOCLIP_ACTIVE,
	EFL_NOTIFY, EFL_SERVER_ONLY, EFL_SETTING_UP_BONES, EFL_TOUCHING_FLUID,
	EFL_USE_PARTITION_WHEN_NOT_SOLID, FVPHYSICS_CONSTRAINT_STATIC, FVPHYSICS_DMG_DISSOLVE,
	FVPHYSICS_DMG_SLICE, FVPHYSICS_HEAVY_OBJECT, FVPHYSICS_MULTIOBJECT_ENTITY,
	FVPHYSICS_NO_IMPACT_DMG, FVPHYSICS_NO_NPC_IMPACT_DMG, FVPHYSICS_NO_PLAYER_PICKUP,
	FVPHYSICS_NO_SELF_COLLISIONS, FVPHYSICS_PART_OF_RAGDOLL, FVPHYSICS_PENETRATING,
	FVPHYSICS_PLAYER_HELD, FVPHYSICS_WAS_THROWN, find_physics_object_field,
};

use sdk_raw::vcall;
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::OnceLock;

/// `m_angAbsRotation`.
static ABS_ANGLES: BaseField<QAngle> =
	BaseField::new(c"m_angAbsRotation", sys::_fieldtypes_FIELD_VECTOR);

/// `m_vecAbsVelocity`.
static ABS_VELOCITY: BaseField<Vector> =
	BaseField::new(c"m_vecAbsVelocity", sys::_fieldtypes_FIELD_VECTOR);

/// `m_iEFlags`.
static ENGINE_FLAGS: BaseField<c_int> =
	BaseField::new(c"m_iEFlags", sys::_fieldtypes_FIELD_INTEGER);

/// `m_fFlags`.
static FLAGS: BaseField<c_int> = BaseField::new(c"m_fFlags", sys::_fieldtypes_FIELD_INTEGER);

/// `m_flFriction`, the `friction` key value.
static FRICTION: BaseField<f32> = BaseField::new(c"m_flFriction", sys::_fieldtypes_FIELD_FLOAT);

/// `m_flGravity`, the `gravity` key value.
static GRAVITY: BaseField<f32> = BaseField::new(c"m_flGravity", sys::_fieldtypes_FIELD_FLOAT);

/// `m_angRotation`, which the `angles` key value sets while the entity has
/// no parent.
static LOCAL_ANGLES: BaseField<QAngle> =
	BaseField::new(c"m_angRotation", sys::_fieldtypes_FIELD_VECTOR);

/// `m_vecAngVelocity`, the `avelocity` key value.
static LOCAL_ANGULAR_VELOCITY: BaseField<QAngle> =
	BaseField::new(c"m_vecAngVelocity", sys::_fieldtypes_FIELD_VECTOR);

/// `m_vecOrigin`, which the `origin` key value sets while the entity has no
/// parent.
static LOCAL_ORIGIN: BaseField<Vector> =
	BaseField::new(c"m_vecOrigin", sys::_fieldtypes_FIELD_VECTOR);

/// `m_vecVelocity`, the `velocity` key value.
static LOCAL_VELOCITY: BaseField<Vector> =
	BaseField::new(c"m_vecVelocity", sys::_fieldtypes_FIELD_VECTOR);

/// `m_MoveCollide`.
static MOVE_COLLIDE: BaseField<u8> =
	BaseField::new(c"m_MoveCollide", sys::_fieldtypes_FIELD_CHARACTER);

/// `m_hMoveParent`.
static MOVE_PARENT: BaseField<EntityHandle> =
	BaseField::new(c"m_hMoveParent", sys::_fieldtypes_FIELD_EHANDLE);

/// `m_MoveType`, the `MoveType` key value.
static MOVE_TYPE: BaseField<u8> = BaseField::new(c"m_MoveType", sys::_fieldtypes_FIELD_CHARACTER);

/// The simulation time in seconds, before the send proxy encodes it in ticks.
static SIMULATION_TIME: BaseField<f32> =
	BaseField::new(c"m_flSimulationTime", sys::_fieldtypes_FIELD_TIME);

bitflags::bitflags! {
	/// An entity's engine flags (`m_iEFlags`), the `EFL_*` values from
	/// `game/shared/shareddefs.h`, which the game keeps of the entity's state
	/// besides its [`EntityFlags`].
	///
	/// `EFL_HAS_PLAYER_CHILD` and `EFL_KEEP_ON_RECREATE_ENTITIES` share a bit,
	/// so both constants here stand for it, and flags read from an entity show
	/// it as [`HAS_PLAYER_CHILD`](Self::HAS_PLAYER_CHILD).
	#[doc(alias("GetEFlags", "m_iEFlags"))]
	#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
	pub struct EngineFlags: c_int {
		/// `EFL_BOT_FROZEN`: the bot is frozen in place.
		#[doc(alias("EFL_BOT_FROZEN"))]
		const BOT_FROZEN = EFL_BOT_FROZEN;

		/// `EFL_CHECK_UNTOUCH`: the game is to check which of the entity's
		/// touches have ended.
		#[doc(alias("EFL_CHECK_UNTOUCH"))]
		const CHECK_UNTOUCH = EFL_CHECK_UNTOUCH;

		/// `EFL_DIRTY_ABSANGVELOCITY`: the entity's angular velocity in the
		/// world is yet to be computed from its move parent's.
		#[doc(alias("EFL_DIRTY_ABSANGVELOCITY"))]
		const DIRTY_ABS_ANG_VELOCITY = EFL_DIRTY_ABSANGVELOCITY;

		/// `EFL_DIRTY_ABSTRANSFORM`: the entity's origin and angles in the
		/// world are yet to be computed from its move parent's.
		#[doc(alias("EFL_DIRTY_ABSTRANSFORM"))]
		const DIRTY_ABS_TRANSFORM = EFL_DIRTY_ABSTRANSFORM;

		/// `EFL_DIRTY_ABSVELOCITY`: the entity's velocity in the world is yet
		/// to be computed from its move parent's.
		#[doc(alias("EFL_DIRTY_ABSVELOCITY"))]
		const DIRTY_ABS_VELOCITY = EFL_DIRTY_ABSVELOCITY;

		/// `EFL_DIRTY_SHADOWUPDATE`: only clients set it, for their shadow
		/// manager to update the entity's shadow.
		#[doc(alias("EFL_DIRTY_SHADOWUPDATE"))]
		const DIRTY_SHADOW_UPDATE = EFL_DIRTY_SHADOWUPDATE;

		/// `EFL_DIRTY_SPATIAL_PARTITION`: the entity's place in the spatial
		/// partition is yet to be updated.
		#[doc(alias("EFL_DIRTY_SPATIAL_PARTITION"))]
		const DIRTY_SPATIAL_PARTITION = EFL_DIRTY_SPATIAL_PARTITION;

		/// `EFL_DIRTY_SURROUNDING_COLLISION_BOUNDS`: the box around the
		/// entity's collision volume is yet to be computed again.
		#[doc(alias("EFL_DIRTY_SURROUNDING_COLLISION_BOUNDS"))]
		const DIRTY_SURROUNDING_COLLISION_BOUNDS = EFL_DIRTY_SURROUNDING_COLLISION_BOUNDS;

		/// `EFL_DONTBLOCKLOS`: the entity does not block NPCs' line of sight.
		#[doc(alias("EFL_DONTBLOCKLOS"))]
		const DONT_BLOCK_LOS = EFL_DONTBLOCKLOS;

		/// `EFL_DONTWALKON`: NPCs do not walk on the entity.
		#[doc(alias("EFL_DONTWALKON"))]
		const DONT_WALK_ON = EFL_DONTWALKON;

		/// `EFL_DORMANT`: the entity is dormant, and sends clients no updates.
		#[doc(alias("EFL_DORMANT"))]
		const DORMANT = EFL_DORMANT;

		/// `EFL_FORCE_ALLOW_MOVEPARENT`: the entity may move with a parent
		/// even without an edict.
		#[doc(alias("EFL_FORCE_ALLOW_MOVEPARENT"))]
		const FORCE_ALLOW_MOVE_PARENT = EFL_FORCE_ALLOW_MOVEPARENT;

		/// `EFL_FORCE_CHECK_TRANSMIT`: the entity is sent to clients even
		/// without a model, as the entities the client draws by itself need.
		#[doc(alias("EFL_FORCE_CHECK_TRANSMIT"))]
		const FORCE_CHECK_TRANSMIT = EFL_FORCE_CHECK_TRANSMIT;

		/// `EFL_HAS_PLAYER_CHILD`: the entity, or an entity moving with it, is
		/// a player. [`KEEP_ON_RECREATE_ENTITIES`](Self::KEEP_ON_RECREATE_ENTITIES)
		/// has the same bit.
		#[doc(alias("EFL_HAS_PLAYER_CHILD"))]
		const HAS_PLAYER_CHILD = EFL_HAS_PLAYER_CHILD;

		/// `EFL_IN_SKYBOX`: the entity is in the 3D skybox, so is sent to
		/// clients as if they could see it.
		#[doc(alias("EFL_IN_SKYBOX"))]
		const IN_SKYBOX = EFL_IN_SKYBOX;

		/// `EFL_IS_BEING_LIFTED_BY_BARNACLE`: a Half-Life 2 barnacle lifts the
		/// entity.
		#[doc(alias("EFL_IS_BEING_LIFTED_BY_BARNACLE"))]
		const IS_BEING_LIFTED_BY_BARNACLE = EFL_IS_BEING_LIFTED_BY_BARNACLE;

		/// `EFL_KEEP_ON_RECREATE_ENTITIES`: the entity, such as the world, is
		/// kept when the game removes and creates again only the map's
		/// entities. [`HAS_PLAYER_CHILD`](Self::HAS_PLAYER_CHILD) has the same
		/// bit.
		#[doc(alias("EFL_KEEP_ON_RECREATE_ENTITIES"))]
		const KEEP_ON_RECREATE_ENTITIES = EFL_KEEP_ON_RECREATE_ENTITIES;

		/// `EFL_KILLME`: the entity is marked for deletion, which the game
		/// does at a safe time.
		#[doc(alias("EFL_KILLME"))]
		const KILL_ME = EFL_KILLME;

		/// `EFL_NO_AUTO_EDICT_ATTACH`: the entity attaches its edict itself,
		/// as players and the world do, rather than as it is created.
		#[doc(alias("EFL_NO_AUTO_EDICT_ATTACH"))]
		const NO_AUTO_EDICT_ATTACH = EFL_NO_AUTO_EDICT_ATTACH;

		/// `EFL_NO_DAMAGE_FORCES`: the entity takes no forces from physics
		/// damage, as its `nodamageforces` key value sets.
		#[doc(alias("EFL_NO_DAMAGE_FORCES"))]
		const NO_DAMAGE_FORCES = EFL_NO_DAMAGE_FORCES;

		/// `EFL_NO_DISSOLVE`: the entity is not dissolved.
		#[doc(alias("EFL_NO_DISSOLVE"))]
		const NO_DISSOLVE = EFL_NO_DISSOLVE;

		/// `EFL_NO_GAME_PHYSICS_SIMULATION`: the game does not simulate the
		/// entity's movement.
		#[doc(alias("EFL_NO_GAME_PHYSICS_SIMULATION"))]
		const NO_GAME_PHYSICS_SIMULATION = EFL_NO_GAME_PHYSICS_SIMULATION;

		/// `EFL_NO_MEGAPHYSCANNON_RAGDOLL`: Half-Life 2's charged gravity gun
		/// cannot turn the entity into a ragdoll.
		#[doc(alias("EFL_NO_MEGAPHYSCANNON_RAGDOLL"))]
		const NO_MEGA_PHYSCANNON_RAGDOLL = EFL_NO_MEGAPHYSCANNON_RAGDOLL;

		/// `EFL_NO_PHYSCANNON_INTERACTION`: Half-Life 2's gravity gun cannot
		/// pick up or punt the entity.
		#[doc(alias("EFL_NO_PHYSCANNON_INTERACTION"))]
		const NO_PHYSCANNON_INTERACTION = EFL_NO_PHYSCANNON_INTERACTION;

		/// `EFL_NO_ROTORWASH_PUSH`: Half-Life 2's helicopters' rotor wash does
		/// not push the entity.
		#[doc(alias("EFL_NO_ROTORWASH_PUSH"))]
		const NO_ROTOR_WASH_PUSH = EFL_NO_ROTORWASH_PUSH;

		/// `EFL_NO_THINK_FUNCTION`: the entity has no think scheduled.
		#[doc(alias("EFL_NO_THINK_FUNCTION"))]
		const NO_THINK_FUNCTION = EFL_NO_THINK_FUNCTION;

		/// `EFL_NO_WATER_VELOCITY_CHANGE`: the game does not change the
		/// entity's velocity as it enters water.
		#[doc(alias("EFL_NO_WATER_VELOCITY_CHANGE"))]
		const NO_WATER_VELOCITY_CHANGE = EFL_NO_WATER_VELOCITY_CHANGE;

		/// `EFL_NOCLIP_ACTIVE`: the `noclip` command is active for the player.
		#[doc(alias("EFL_NOCLIP_ACTIVE"))]
		const NO_CLIP_ACTIVE = EFL_NOCLIP_ACTIVE;

		/// `EFL_NOTIFY`: another entity watches the entity's events, as the
		/// game's teleporting does.
		#[doc(alias("EFL_NOTIFY"))]
		const NOTIFY = EFL_NOTIFY;

		/// `EFL_SERVER_ONLY`: the entity is not networked, so has no edict.
		#[doc(alias("EFL_SERVER_ONLY"))]
		const SERVER_ONLY = EFL_SERVER_ONLY;

		/// `EFL_SETTING_UP_BONES`: the entity's model is setting up its bones.
		#[doc(alias("EFL_SETTING_UP_BONES"))]
		const SETTING_UP_BONES = EFL_SETTING_UP_BONES;

		/// `EFL_TOUCHING_FLUID`: the entity's VPhysics object touches a fluid,
		/// which tells whether it floats.
		#[doc(alias("EFL_TOUCHING_FLUID"))]
		const TOUCHING_FLUID = EFL_TOUCHING_FLUID;

		/// `EFL_USE_PARTITION_WHEN_NOT_SOLID`: the entity stays in the spatial
		/// partition while it is not solid, as triggers need.
		#[doc(alias("EFL_USE_PARTITION_WHEN_NOT_SOLID"))]
		const USE_PARTITION_WHEN_NOT_SOLID = EFL_USE_PARTITION_WHEN_NOT_SOLID;
	}
}

bitflags::bitflags! {
	/// An entity's flags (`m_fFlags`), the `FL_*` values from
	/// `public/const.h`, as multiplayer games define them.
	///
	/// Flags read from an entity keep every bit, including those without a
	/// constant here.
	#[doc(alias("m_fFlags"))]
	#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
	pub struct EntityFlags: c_int {
		/// `FL_AIMTARGET`: aim assistance may aim at the entity.
		#[doc(alias("FL_AIMTARGET"))]
		const AIM_TARGET = FL_AIMTARGET;

		/// `FL_ANIMDUCKING`: the player is crouching or standing up, or fully
		/// crouched along with [`DUCKING`](Self::DUCKING).
		#[doc(alias("FL_ANIMDUCKING"))]
		const ANIM_DUCKING = FL_ANIMDUCKING;

		/// `FL_ATCONTROLS`: the player cannot move, but keeps its inputs, to
		/// control another entity.
		#[doc(alias("FL_ATCONTROLS"))]
		const AT_CONTROLS = FL_ATCONTROLS;

		/// `FL_BASEVELOCITY`: base velocity was applied this frame.
		#[doc(alias("FL_BASEVELOCITY"))]
		const BASE_VELOCITY = FL_BASEVELOCITY;

		/// `FL_CLIENT`: the entity is a player.
		#[doc(alias("FL_CLIENT"))]
		const CLIENT = FL_CLIENT;

		/// `FL_CONVEYOR`: the entity is a conveyor.
		#[doc(alias("FL_CONVEYOR"))]
		const CONVEYOR = FL_CONVEYOR;

		/// `FL_DISSOLVING`: the entity is dissolving.
		#[doc(alias("FL_DISSOLVING"))]
		const DISSOLVING = FL_DISSOLVING;

		/// `FL_DONTTOUCH`: the entity touches nothing.
		#[doc(alias("FL_DONTTOUCH"))]
		const DONT_TOUCH = FL_DONTTOUCH;

		/// `FL_DUCKING`: the player is fully crouched, or standing up from it.
		#[doc(alias("FL_DUCKING"))]
		const DUCKING = FL_DUCKING;

		/// `FL_FAKECLIENT`: the player is a bot.
		#[doc(alias("FL_FAKECLIENT"))]
		const FAKE_CLIENT = FL_FAKECLIENT;

		/// `FL_FLY`: the entity moves without needing to be on the ground.
		#[doc(alias("FL_FLY"))]
		const FLY = FL_FLY;

		/// `FL_FROZEN`: the player cannot move or look around.
		#[doc(alias("FL_FROZEN"))]
		const FROZEN = FL_FROZEN;

		/// `FL_GODMODE`: the player takes no damage.
		#[doc(alias("FL_GODMODE"))]
		const GOD_MODE = FL_GODMODE;

		/// `FL_GRAPHED`: the entity blocks a connection of the navigation
		/// graph.
		#[doc(alias("FL_GRAPHED"))]
		const GRAPHED = FL_GRAPHED;

		/// `FL_GRENADE`: the entity is a grenade.
		#[doc(alias("FL_GRENADE"))]
		const GRENADE = FL_GRENADE;

		/// `FL_INRAIN`: the entity stands in rain.
		#[doc(alias("FL_INRAIN"))]
		const IN_RAIN = FL_INRAIN;

		/// `FL_INWATER`: the entity is in water.
		#[doc(alias("FL_INWATER"))]
		const IN_WATER = FL_INWATER;

		/// `FL_KILLME`: the entity is marked for deletion.
		#[doc(alias("FL_KILLME"))]
		const KILL_ME = FL_KILLME;

		/// `FL_NOTARGET`: enemies do not target the entity.
		#[doc(alias("FL_NOTARGET"))]
		const NO_TARGET = FL_NOTARGET;

		/// `FL_NPC`: the entity is an NPC.
		#[doc(alias("FL_NPC"))]
		const NPC = FL_NPC;

		/// `FL_OBJECT`: NPCs see the entity.
		#[doc(alias("FL_OBJECT"))]
		const OBJECT = FL_OBJECT;

		/// `FL_ONFIRE`: the entity is on fire.
		#[doc(alias("FL_ONFIRE"))]
		const ON_FIRE = FL_ONFIRE;

		/// `FL_ONGROUND`: the entity rests on the ground.
		#[doc(alias("FL_ONGROUND"))]
		const ON_GROUND = FL_ONGROUND;

		/// `FL_ONTRAIN`: the player controls a train.
		#[doc(alias("FL_ONTRAIN"))]
		const ON_TRAIN = FL_ONTRAIN;

		/// `FL_PARTIALGROUND`: not all of the entity's corners are on the
		/// ground.
		#[doc(alias("FL_PARTIALGROUND"))]
		const PARTIAL_GROUND = FL_PARTIALGROUND;

		/// `FL_STATICPROP`: the entity is a static prop.
		#[doc(alias("FL_STATICPROP"))]
		const STATIC_PROP = FL_STATICPROP;

		/// `FL_STEPMOVEMENT`: the entity's step movement does no processing.
		#[doc(alias("FL_STEPMOVEMENT"))]
		const STEP_MOVEMENT = FL_STEPMOVEMENT;

		/// `FL_SWIM`: the entity moves without needing to be on the ground,
		/// but stays in water.
		#[doc(alias("FL_SWIM"))]
		const SWIM = FL_SWIM;

		/// `FL_TRANSRAGDOLL`: the entity is turning into a client-side
		/// ragdoll.
		#[doc(alias("FL_TRANSRAGDOLL"))]
		const TRANS_RAGDOLL = FL_TRANSRAGDOLL;

		/// `FL_UNBLOCKABLE_BY_PLAYER`: players cannot block the entity as it
		/// pushes them.
		#[doc(alias("FL_UNBLOCKABLE_BY_PLAYER"))]
		const UNBLOCKABLE_BY_PLAYER = FL_UNBLOCKABLE_BY_PLAYER;

		/// `FL_WATERJUMP`: the player is jumping out of water.
		#[doc(alias("FL_WATERJUMP"))]
		const WATER_JUMP = FL_WATERJUMP;

		/// `FL_WORLDBRUSH`: the entity is a brush that is part of the world.
		#[doc(alias("FL_WORLDBRUSH"))]
		const WORLD_BRUSH = FL_WORLDBRUSH;

		// Bits without a constant here, which games may set.
		const _ = !0;
	}
}

/// How an entity that flies reacts when it hits something
/// (`MoveCollide_t`).
#[doc(alias("MoveCollide_t", "m_MoveCollide"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MoveCollide {
	/// `MOVECOLLIDE_DEFAULT`: stops, or slides, as its move type does.
	#[doc(alias("MOVECOLLIDE_DEFAULT"))]
	#[default]
	Default,

	/// `MOVECOLLIDE_FLY_BOUNCE`: bounces off, as elastic as the surface, with
	/// friction.
	#[doc(alias("MOVECOLLIDE_FLY_BOUNCE"))]
	FlyBounce,

	/// `MOVECOLLIDE_FLY_CUSTOM`: lets the entity's `Touch` change its velocity.
	#[doc(alias("MOVECOLLIDE_FLY_CUSTOM"))]
	FlyCustom,

	/// `MOVECOLLIDE_FLY_SLIDE`: slides along the surface, with friction.
	#[doc(alias("MOVECOLLIDE_FLY_SLIDE"))]
	FlySlide,
}

impl MoveCollide {
	/// The reaction a `MoveCollide_t` value stands for, or `None` for a value
	/// past `MOVECOLLIDE_FLY_SLIDE`.
	pub const fn from_raw(value: u8) -> Option<Self> {
		Some(match value as sys::MoveCollide_t {
			sys::MoveCollide_t_MOVECOLLIDE_DEFAULT => Self::Default,
			sys::MoveCollide_t_MOVECOLLIDE_FLY_BOUNCE => Self::FlyBounce,
			sys::MoveCollide_t_MOVECOLLIDE_FLY_CUSTOM => Self::FlyCustom,
			sys::MoveCollide_t_MOVECOLLIDE_FLY_SLIDE => Self::FlySlide,
			_ => return None,
		})
	}

	/// The reaction's `MoveCollide_t` value.
	pub const fn to_raw(self) -> u8 {
		(match self {
			Self::Default => sys::MoveCollide_t_MOVECOLLIDE_DEFAULT,
			Self::FlyBounce => sys::MoveCollide_t_MOVECOLLIDE_FLY_BOUNCE,
			Self::FlyCustom => sys::MoveCollide_t_MOVECOLLIDE_FLY_CUSTOM,
			Self::FlySlide => sys::MoveCollide_t_MOVECOLLIDE_FLY_SLIDE,
		}) as u8
	}
}

/// How the game moves an entity (`MoveType_t`).
#[doc(alias("MoveType_t", "m_MoveType"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveType {
	/// `MOVETYPE_NONE`: never moves.
	#[doc(alias("MOVETYPE_NONE"))]
	None,

	/// `MOVETYPE_ISOMETRIC`: an unused player movement.
	#[doc(alias("MOVETYPE_ISOMETRIC"))]
	Isometric,

	/// `MOVETYPE_WALK`: walks on the ground, as players do.
	#[doc(alias("MOVETYPE_WALK"))]
	Walk,

	/// `MOVETYPE_STEP`: steps with gravity, as NPCs do.
	#[doc(alias("MOVETYPE_STEP"))]
	Step,

	/// `MOVETYPE_FLY`: flies without gravity, colliding with what it hits.
	#[doc(alias("MOVETYPE_FLY"))]
	Fly,

	/// `MOVETYPE_FLYGRAVITY`: flies with gravity, as thrown objects do.
	#[doc(alias("MOVETYPE_FLYGRAVITY"))]
	FlyGravity,

	/// `MOVETYPE_VPHYSICS`: simulated by the physics engine.
	#[doc(alias("MOVETYPE_VPHYSICS"))]
	VPhysics,

	/// `MOVETYPE_PUSH`: pushes what it moves into, as doors do, and ignores
	/// the world.
	#[doc(alias("MOVETYPE_PUSH"))]
	Push,

	/// `MOVETYPE_NOCLIP`: flies through everything, as with the `noclip`
	/// command.
	#[doc(alias("MOVETYPE_NOCLIP"))]
	NoClip,

	/// `MOVETYPE_LADDER`: climbs a ladder.
	#[doc(alias("MOVETYPE_LADDER"))]
	Ladder,

	/// `MOVETYPE_OBSERVER`: an observer's movement.
	#[doc(alias("MOVETYPE_OBSERVER"))]
	Observer,

	/// `MOVETYPE_CUSTOM`: the entity's own movement.
	#[doc(alias("MOVETYPE_CUSTOM"))]
	Custom,
}

impl MoveType {
	/// The move type a `MoveType_t` value stands for, or `None` for a value
	/// past `MOVETYPE_CUSTOM`.
	pub const fn from_raw(value: u8) -> Option<Self> {
		Some(match value as sys::MoveType_t {
			sys::MoveType_t_MOVETYPE_NONE => Self::None,
			sys::MoveType_t_MOVETYPE_ISOMETRIC => Self::Isometric,
			sys::MoveType_t_MOVETYPE_WALK => Self::Walk,
			sys::MoveType_t_MOVETYPE_STEP => Self::Step,
			sys::MoveType_t_MOVETYPE_FLY => Self::Fly,
			sys::MoveType_t_MOVETYPE_FLYGRAVITY => Self::FlyGravity,
			sys::MoveType_t_MOVETYPE_VPHYSICS => Self::VPhysics,
			sys::MoveType_t_MOVETYPE_PUSH => Self::Push,
			sys::MoveType_t_MOVETYPE_NOCLIP => Self::NoClip,
			sys::MoveType_t_MOVETYPE_LADDER => Self::Ladder,
			sys::MoveType_t_MOVETYPE_OBSERVER => Self::Observer,
			sys::MoveType_t_MOVETYPE_CUSTOM => Self::Custom,
			_ => return None,
		})
	}

	/// The move type's `MoveType_t` value.
	pub const fn to_raw(self) -> u8 {
		(match self {
			Self::None => sys::MoveType_t_MOVETYPE_NONE,
			Self::Isometric => sys::MoveType_t_MOVETYPE_ISOMETRIC,
			Self::Walk => sys::MoveType_t_MOVETYPE_WALK,
			Self::Step => sys::MoveType_t_MOVETYPE_STEP,
			Self::Fly => sys::MoveType_t_MOVETYPE_FLY,
			Self::FlyGravity => sys::MoveType_t_MOVETYPE_FLYGRAVITY,
			Self::VPhysics => sys::MoveType_t_MOVETYPE_VPHYSICS,
			Self::Push => sys::MoveType_t_MOVETYPE_PUSH,
			Self::NoClip => sys::MoveType_t_MOVETYPE_NOCLIP,
			Self::Ladder => sys::MoveType_t_MOVETYPE_LADDER,
			Self::Observer => sys::MoveType_t_MOVETYPE_OBSERVER,
			Self::Custom => sys::MoveType_t_MOVETYPE_CUSTOM,
		}) as u8
	}
}

/// A VPhysics object (`IPhysicsObject`) an entity holds in one of its
/// members, with the entity, for the scope the entity is borrowed for.
///
/// The physics library owns the object, and the game destroys it as it
/// removes the entity, or as it rebuilds the entity's physics, which can
/// happen during the scope, through what the plugin calls. So the object is
/// only used through its entity: each method first reads the member again,
/// and fails with [`PhysicsObjectError::Gone`] unless the entity still holds
/// this same object there, among the elements it has in use for a member of
/// a list, and with [`PhysicsObjectError::MarkedForDeletion`] once the entity
/// is to be removed. While neither is the case, the object is live, as the
/// game itself relies on whenever it calls an object it finds there.
///
/// Like every handle, it is `!Send` and `!Sync`, and cannot outlive the
/// entity's scope:
///
/// ```compile_fail,E0277
/// use source_sdk_2013::entities::movement::PhysicsObject;
///
/// fn send(object: PhysicsObject<'static>) {
///     std::thread::spawn(move || drop(object));
/// }
/// ```
///
/// ```compile_fail
/// use source_sdk_2013::entities::Entity;
/// use source_sdk_2013::entities::movement::PhysicsObject;
///
/// fn escape<'s>(entity: Entity<'s>) -> PhysicsObject<'static> {
///     entity.physics_object().unwrap().unwrap()
/// }
/// ```
///
/// # VPhysics' simulation
///
/// Enabling or disabling an object's collisions changes what the physics
/// library tests it against, which is only known to be safe while the library
/// is not simulating: not from a hook or callback the game or the library runs
/// during its step, such as one asking whether two objects collide
/// (`ShouldCollide`, `ForceVPhysicsCollide`) or one reporting a collision
/// (`VPhysicsCollision`). Make the change from callbacks the engine makes
/// outside of it, such as a game frame or a think, or put it off until one.
///
/// The bindings include no interface through which the library tells whether
/// it is simulating, so the crate cannot ask it. Instead,
/// [`set_collisions_enabled`](Self::set_collisions_enabled) fails with
/// [`PhysicsObjectError::Simulating`] within a [`PhysicsCallbackScope`],
/// which `metamod_source`'s hook dispatchers enter around the callbacks known
/// to run, or able to run, during the step:
///
/// - `ForceVPhysicsCollide` and `ShouldCollide`, which the step asks;
/// - temporary entities and sounds, as the game plays some and emits some
///   during the step, such as the dust of an impact;
/// - user messages, as the game sends some during the step, such as the
///   screen shake of a heavy object's impact;
/// - entity factories, entity scripts and spawns, as the game may create and
///   spawn entities from its handlers of collisions, and runs an entity's
///   scripts as it spawns it, just before the entity's own `Spawn`.
///
/// The game puts off its own damage, deaths and removals during VPhysics
/// callbacks, and runs them once the collisions of a step are handled, never
/// inside a callback of the library, at a point it treats as safe for changes
/// to physics objects: the hooks on damage and deaths enter no scope, and may
/// change collisions. It also buffers the touches of objects that come into
/// contact. It does not buffer the touches of physics triggers, which it runs
/// during the step, and which no hook of this crate or of `metamod_source`
/// covers. No other callback a plugin is given is known to run during the
/// step, though that is not proven: a hook added later for anything the game
/// may call during the step must enter the scope too. [`Entity::set_owner`],
/// [`Entity::clear_owner`] and `ServerRagdolls::create_server_ragdoll`, which
/// change collision rules or create physics objects, refuse within a scope
/// too, and rely on the same.
#[doc(alias("IPhysicsObject", "VPhysicsGetObject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PhysicsObject<'s> {
	entity: Entity<'s>,
	/// The offset of the member holding the object in the entity.
	member: usize,
	/// For an element of a list, the offset of the `int` that tells how many
	/// elements are in use, and the element's index.
	in_use: Option<(usize, usize)>,
	raw: NonNull<sys::IPhysicsObject>,
}

impl<'s> PhysicsObject<'s> {
	/// Wraps the object `entity` holds in its member at offset `member`, or
	/// returns `None` while it holds none.
	///
	/// With `in_use`, `(count, element)`, the member holds the object of
	/// element `element` of a list, of which the `int` member at offset `count`
	/// tells how many elements are in use: the object is wrapped, and later
	/// used, only while `element` is below that count.
	///
	/// # Safety
	///
	/// The member at offset `member` must hold the entity's `IPhysicsObject *`,
	/// null for none, aligned for the pointer. The datamaps of `entity`'s class
	/// must declare it there, or, with `in_use`, it must be the object of an
	/// element of a list whose other elements' objects those maps declare at
	/// one fixed stride, lying at its element's place at that stride, where the
	/// declared members' names say they are elements of the same array. With
	/// `in_use`, the maps must also declare an `int` member at offset `count`,
	/// aligned for it, telling how many elements of that list, whose element
	/// `element`'s object is the one at `member`, are in use.
	pub(crate) unsafe fn from_member(
		entity: Entity<'s>,
		member: usize,
		in_use: Option<(usize, usize)>,
	) -> Option<Self> {
		let unread = Self {
			entity,
			member,
			in_use,
			raw: NonNull::dangling(),
		};

		Some(Self {
			raw: unread.current()?,
			..unread
		})
	}

	/// Whether the physics library tests the object for collisions with
	/// others (`IsCollisionEnabled`).
	///
	/// Fails as the [type's documentation](Self) says, without reading the
	/// object.
	///
	/// # Panics
	///
	/// As [`Entity::is_marked_for_deletion`] does, if `CBaseEntity`'s datamap
	/// lacks `m_iEFlags`.
	#[doc(alias("IsCollisionEnabled"))]
	pub fn collisions_enabled(self) -> Result<bool, PhysicsObjectError> {
		let object = self.live()?;

		// SAFETY: The object is live, as `live` checked through its entity, on
		// the main thread, and the generated vtable is the target ABI's, with
		// the method's own slot. The method only reads the object.
		Ok(unsafe { vcall!(object.as_ptr().cast_const() => IPhysicsObject_IsCollisionEnabled()) })
	}

	/// The object the entity holds in the member now, if its element is in
	/// use.
	fn current(self) -> Option<NonNull<sys::IPhysicsObject>> {
		if let Some((count, element)) = self.in_use {
			// SAFETY: The entity is live for `'s`, and `from_member`'s caller
			// vouched for an aligned `int` member at the offset, which is read
			// without forming a reference, as the game writes it too, on this,
			// the main thread.
			let count = unsafe { self.entity.as_ptr().byte_add(count).cast::<c_int>().read() };

			if usize::try_from(count)
				.ok()
				.is_none_or(|count| element >= count)
			{
				return None;
			}
		}

		// SAFETY: As for the count, with the pointer member `from_member`'s
		// caller vouched for.
		let object = unsafe {
			self.entity
				.as_ptr()
				.byte_add(self.member)
				.cast::<*mut sys::IPhysicsObject>()
				.read()
		};

		NonNull::new(object)
	}

	/// The entity holding the object.
	pub const fn entity(self) -> Entity<'s> {
		self.entity
	}

	/// The flags the game keeps on the object for its own rules
	/// (`GetGameFlags`).
	///
	/// Fails as the [type's documentation](Self) says, without reading the
	/// object.
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("GetGameFlags"))]
	pub fn game_flags(self) -> Result<PhysicsGameFlags, PhysicsObjectError> {
		let object = self.live()?;

		// SAFETY: As for `collisions_enabled`.
		let flags =
			unsafe { vcall!(object.as_ptr().cast_const() => IPhysicsObject_GetGameFlags()) };

		Ok(PhysicsGameFlags::from_bits_retain(flags))
	}

	/// The object, after checking that its entity is not to be removed and
	/// still holds it, in an element in use for a list's.
	fn live(self) -> Result<NonNull<sys::IPhysicsObject>, PhysicsObjectError> {
		if self.entity.is_marked_for_deletion() {
			return Err(PhysicsObjectError::MarkedForDeletion);
		}

		match self.current() {
			Some(object) if object == self.raw => Ok(object),
			_ => Err(PhysicsObjectError::Gone),
		}
	}

	/// Whether the physics library moves the object (`IsMotionEnabled`), which
	/// a ragdoll's `DisableMotion` input stops for each of its objects.
	///
	/// Fails as the [type's documentation](Self) says, without reading the
	/// object.
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("IsMotionEnabled"))]
	pub fn motion_enabled(self) -> Result<bool, PhysicsObjectError> {
		let object = self.live()?;

		// SAFETY: As for `collisions_enabled`.
		Ok(unsafe { vcall!(object.as_ptr().cast_const() => IPhysicsObject_IsMotionEnabled()) })
	}

	/// Enables or disables the object's collisions with others
	/// (`EnableCollisions`): without them, the physics library tests it
	/// against nothing, the world included, so an object whose motion is
	/// enabled falls through the world, and nothing the library simulates
	/// bumps into it.
	///
	/// Only call this outside of VPhysics' simulation, as the
	/// [type's documentation](Self#vphysics-simulation) says. Fails as it
	/// says too, without changing the object, and with
	/// [`PhysicsObjectError::Simulating`] within a [`PhysicsCallbackScope`].
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("EnableCollisions"))]
	pub fn set_collisions_enabled(self, enabled: bool) -> Result<(), PhysicsObjectError> {
		if PhysicsCallbackScope::is_entered() {
			return Err(PhysicsObjectError::Simulating);
		}

		let object = self.live()?;

		// SAFETY: As for `collisions_enabled`. The physics library changes its
		// own state, so the call must not come while it simulates. It does not
		// come within a `PhysicsCallbackScope`, which the dispatchers of the
		// hooks known to run, or able to run, during the step enter, and no
		// other callback `'s` lies in is known to run during it, as the type's
		// documentation says, which also names what is not proven.
		unsafe { vcall!(object.as_ptr() => IPhysicsObject_EnableCollisions(enabled)) };
		Ok(())
	}

	/// Sets the flags the game keeps on the object for its own rules
	/// (`SetGameFlags`), and has the physics library ask again whether the object
	/// collides with each object near it (`RecheckCollisionFilter`), as the game
	/// decides that by the flags, among others, and the library keeps a pair's
	/// answer while the objects stay near.
	///
	/// Only call this outside of VPhysics' simulation, as the
	/// [type's documentation](Self#vphysics-simulation) says, such as from a game
	/// frame or an entity's `VPhysicsUpdate`. Fails as it says too, without
	/// changing the object, and with [`PhysicsObjectError::Simulating`] within a
	/// [`PhysicsCallbackScope`].
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("SetGameFlags", "RecheckCollisionFilter"))]
	pub fn set_game_flags(self, flags: PhysicsGameFlags) -> Result<(), PhysicsObjectError> {
		if PhysicsCallbackScope::is_entered() {
			return Err(PhysicsObjectError::Simulating);
		}

		let object = self.live()?;

		// SAFETY: As for `set_collisions_enabled`: the flags are the object's own
		// field, and the library rechecks its own pairs, which must not happen
		// while it simulates.
		unsafe {
			vcall!(object.as_ptr() => IPhysicsObject_SetGameFlags(flags.bits()));
			vcall!(object.as_ptr() => IPhysicsObject_RecheckCollisionFilter());
		}

		Ok(())
	}

	/// Puts the object at `position` in the world, turned to `angles`
	/// (`SetPosition`), as a teleport does: without sweeping what lies between,
	/// and, for one whose motion is disabled, without waking it, so the game is
	/// told of no new place, as it is for one the library moves
	/// (`VPhysicsUpdate`). Traces against a ragdoll meet its objects where they
	/// are (`CRagdollProp::TestCollision`), and so meet it there at once.
	///
	/// Only call this outside of VPhysics' simulation, as the
	/// [type's documentation](Self#vphysics-simulation) says. Fails as it says
	/// too, without moving the object, and with
	/// [`PhysicsObjectError::Simulating`] within a [`PhysicsCallbackScope`], and
	/// with [`PhysicsObjectError::NotFinite`] for a position or angles the
	/// library could not place it at.
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("SetPosition"))]
	pub fn set_position(self, position: Vector, angles: QAngle) -> Result<(), PhysicsObjectError> {
		if PhysicsCallbackScope::is_entered() {
			return Err(PhysicsObjectError::Simulating);
		}

		if !position.is_finite()
			|| ![angles.pitch, angles.yaw, angles.roll]
				.into_iter()
				.all(f32::is_finite)
		{
			return Err(PhysicsObjectError::NotFinite);
		}

		let object = self.live()?;
		let position = sys::Vector::from(position);
		let angles = sys::QAngle::from(angles);

		// SAFETY: As for `set_collisions_enabled`, with a readable vector and
		// angles, which the method only reads.
		unsafe {
			vcall!(object.as_ptr() => IPhysicsObject_SetPosition(&raw const position, &raw const angles, true))
		};
		Ok(())
	}

	/// Sets the object's velocity in the world, in units a second, and its
	/// angular velocity, in degrees a second about its own axes
	/// (`SetVelocity`), as the game sets a grenade's as it bounces off a player
	/// (`CTFWeaponBaseGrenadeProj::VPhysicsUpdate`). An object whose motion is
	/// disabled keeps still.
	///
	/// Only call this outside of VPhysics' simulation, as the
	/// [type's documentation](Self#vphysics-simulation) says, such as from an
	/// entity's `VPhysicsUpdate`, which VPhysics calls once the tick's step is
	/// over. Fails as it says too, without changing the object, and with
	/// [`PhysicsObjectError::Simulating`] within a [`PhysicsCallbackScope`].
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("SetVelocity"))]
	pub fn set_velocity(self, velocity: Vector, angular: Vector) -> Result<(), PhysicsObjectError> {
		if PhysicsCallbackScope::is_entered() {
			return Err(PhysicsObjectError::Simulating);
		}

		let object = self.live()?;
		let velocity = sys::Vector::from(velocity);
		let angular = sys::Vector::from(angular);

		// SAFETY: As for `set_collisions_enabled`, with two readable vectors,
		// which the method only reads.
		unsafe {
			vcall!(object.as_ptr() => IPhysicsObject_SetVelocity(&raw const velocity, &raw const angular))
		};
		Ok(())
	}

	/// The object's velocity in the world, in units a second, and its angular
	/// velocity, in degrees a second about its own axes (`GetVelocity`).
	///
	/// Fails as the [type's documentation](Self) says, without reading the
	/// object.
	///
	/// # Panics
	///
	/// As [`collisions_enabled`](Self::collisions_enabled).
	#[doc(alias("GetVelocity"))]
	pub fn velocity(self) -> Result<(Vector, Vector), PhysicsObjectError> {
		let object = self.live()?;
		let mut velocity = sys::Vector {
			x: 0.0,
			y: 0.0,
			z: 0.0,
		};
		let mut angular = sys::Vector {
			x: 0.0,
			y: 0.0,
			z: 0.0,
		};

		// SAFETY: As for `collisions_enabled`, with two writable vectors for the
		// method to fill in, which it only writes.
		unsafe {
			vcall!(object.as_ptr().cast_const() => IPhysicsObject_GetVelocity(&raw mut velocity, &raw mut angular));
		}

		Ok((velocity.into(), angular.into()))
	}
}

/// Why a [`PhysicsObject`] could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum PhysicsObjectError {
	/// The entity no longer holds the object: the game destroyed it, or holds
	/// another one in its place, or the element holding it is no longer in
	/// use.
	#[error("the entity no longer holds the physics object")]
	Gone,

	/// The entity is marked for deletion.
	#[error("the entity holding the physics object is marked for deletion")]
	MarkedForDeletion,

	/// The position or angles given are not finite.
	#[error("the position or angles are not finite")]
	NotFinite,

	/// The call came within a [`PhysicsCallbackScope`], while VPhysics
	/// simulates.
	#[error("collisions cannot change during a VPhysics callback")]
	Simulating,
}

bitflags::bitflags! {
	/// The flags the game keeps on a physics object for its own rules
	/// (`IPhysicsObject::GetGameFlags`), the `FVPHYSICS_*` values from
	/// `game/shared/physics_shared.h`. The game reads them as it decides
	/// whether two objects collide (`CCollisionEvent::ShouldCollide`) and how
	/// much their impacts hurt.
	#[doc(alias("GetGameFlags", "SetGameFlags"))]
	#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
	pub struct PhysicsGameFlags: u16 {
		/// `FVPHYSICS_CONSTRAINT_STATIC`: the object is constrained to the
		/// world, so it behaves like a static one. Two objects that both have
		/// it never collide, and neither deals the other impact damage.
		#[doc(alias("FVPHYSICS_CONSTRAINT_STATIC"))]
		const CONSTRAINT_STATIC = FVPHYSICS_CONSTRAINT_STATIC;

		/// `FVPHYSICS_DMG_DISSOLVE`: its impacts dissolve what they hurt.
		#[doc(alias("FVPHYSICS_DMG_DISSOLVE"))]
		const DMG_DISSOLVE = FVPHYSICS_DMG_DISSOLVE;

		/// `FVPHYSICS_DMG_SLICE`: its impacts slice, not only bludgeon.
		#[doc(alias("FVPHYSICS_DMG_SLICE"))]
		const DMG_SLICE = FVPHYSICS_DMG_SLICE;

		/// `FVPHYSICS_HEAVY_OBJECT`: its impacts deal heavy damage whatever its
		/// mass.
		#[doc(alias("FVPHYSICS_HEAVY_OBJECT"))]
		const HEAVY_OBJECT = FVPHYSICS_HEAVY_OBJECT;

		/// `FVPHYSICS_MULTIOBJECT_ENTITY`: it is one of an entity's several
		/// objects.
		#[doc(alias("FVPHYSICS_MULTIOBJECT_ENTITY"))]
		const MULTIOBJECT_ENTITY = FVPHYSICS_MULTIOBJECT_ENTITY;

		/// `FVPHYSICS_NO_IMPACT_DMG`: its impacts hurt nothing.
		#[doc(alias("FVPHYSICS_NO_IMPACT_DMG"))]
		const NO_IMPACT_DMG = FVPHYSICS_NO_IMPACT_DMG;

		/// `FVPHYSICS_NO_NPC_IMPACT_DMG`: its impacts hurt no NPC.
		#[doc(alias("FVPHYSICS_NO_NPC_IMPACT_DMG"))]
		const NO_NPC_IMPACT_DMG = FVPHYSICS_NO_NPC_IMPACT_DMG;

		/// `FVPHYSICS_NO_PLAYER_PICKUP`: players cannot pick it up.
		#[doc(alias("FVPHYSICS_NO_PLAYER_PICKUP"))]
		const NO_PLAYER_PICKUP = FVPHYSICS_NO_PLAYER_PICKUP;

		/// `FVPHYSICS_NO_SELF_COLLISIONS`: it does not collide with the
		/// entity's other objects.
		#[doc(alias("FVPHYSICS_NO_SELF_COLLISIONS"))]
		const NO_SELF_COLLISIONS = FVPHYSICS_NO_SELF_COLLISIONS;

		/// `FVPHYSICS_PART_OF_RAGDOLL`: it is a part of a ragdoll.
		#[doc(alias("FVPHYSICS_PART_OF_RAGDOLL"))]
		const PART_OF_RAGDOLL = FVPHYSICS_PART_OF_RAGDOLL;

		/// `FVPHYSICS_PENETRATING`: it is stuck inside another object.
		#[doc(alias("FVPHYSICS_PENETRATING"))]
		const PENETRATING = FVPHYSICS_PENETRATING;

		/// `FVPHYSICS_PLAYER_HELD`: a player holds it.
		#[doc(alias("FVPHYSICS_PLAYER_HELD"))]
		const PLAYER_HELD = FVPHYSICS_PLAYER_HELD;

		/// `FVPHYSICS_WAS_THROWN`: a player threw it.
		#[doc(alias("FVPHYSICS_WAS_THROWN"))]
		const WAS_THROWN = FVPHYSICS_WAS_THROWN;
	}
}

impl<'s> Entity<'s> {
	/// The entity's angles in the world, in degrees (`GetAbsAngles`), or `None`
	/// while the game has yet to compute them from the entity's move parent,
	/// which it does as something asks for them.
	#[doc(alias("GetAbsAngles", "m_angAbsRotation"))]
	pub fn abs_angles(self) -> Result<Option<QAngle>, FieldError> {
		if ENGINE_FLAGS.read(self)? & EFL_DIRTY_ABSTRANSFORM == 0 {
			return ABS_ANGLES.read(self).map(Some);
		}

		// Without a parent, the game computes them as the local angles.
		match self.move_parent()? {
			Some(_) => Ok(None),
			None => LOCAL_ANGLES.read(self).map(Some),
		}
	}

	/// The entity's velocity in the world, in units per second
	/// (`GetAbsVelocity`), or `None` while the game has yet to compute it from
	/// the entity's move parent, which it does as something asks for it.
	#[doc(alias("GetAbsVelocity", "m_vecAbsVelocity"))]
	pub fn abs_velocity(self) -> Result<Option<Vector>, FieldError> {
		if ENGINE_FLAGS.read(self)? & EFL_DIRTY_ABSVELOCITY == 0 {
			return ABS_VELOCITY.read(self).map(Some);
		}

		// Without a parent, the game computes it as the local velocity.
		match self.move_parent()? {
			Some(_) => Ok(None),
			None => LOCAL_VELOCITY.read(self).map(Some),
		}
	}

	/// The entity's engine flags (`m_iEFlags`).
	#[doc(alias("GetEFlags", "m_iEFlags"))]
	pub fn engine_flags(self) -> Result<EngineFlags, FieldError> {
		ENGINE_FLAGS.read(self).map(EngineFlags::from_bits_retain)
	}

	/// The entity's flags (`m_fFlags`).
	#[doc(alias("GetFlags", "m_fFlags"))]
	pub fn flags(self) -> Result<EntityFlags, FieldError> {
		FLAGS.read(self).map(EntityFlags::from_bits_retain)
	}

	/// The friction the entity moves with, as a scale of the server's
	/// (`m_flFriction`), the `friction` key value. Only players' movement
	/// uses it.
	#[doc(alias("GetFriction", "m_flFriction"))]
	pub fn friction(self) -> Result<f32, FieldError> {
		FRICTION.read(self)
	}

	/// The gravity the entity moves with, as a scale of the server's
	/// (`m_flGravity`), the `gravity` key value, where 0 also stands for the
	/// server's own.
	#[doc(alias("GetGravity", "m_flGravity"))]
	pub fn gravity(self) -> Result<f32, FieldError> {
		GRAVITY.read(self)
	}

	/// Whether the entity has a VPhysics object (`m_pPhysicsObject`): physics
	/// props have one once spawned, as do the players, brushes and others whose
	/// shadows block what VPhysics simulates.
	///
	/// Fails with [`FieldError::NotFound`] unless `CBaseEntity`'s datamap
	/// declares the object as the game does, at an aligned, plausible offset.
	#[doc(alias("VPhysicsGetObject", "m_pPhysicsObject"))]
	pub fn has_physics_object(self) -> Result<bool, FieldError> {
		let offset = self.physics_object_offset()?;

		// SAFETY: The offset was validated against the entity datamap, which
		// every entity shares through its `CBaseEntity` base, and is aligned for
		// the pointer, which is read without forming a reference, as the game
		// writes it too.
		let object = unsafe {
			self.as_ptr()
				.byte_add(offset)
				.cast::<*const c_void>()
				.read()
		};

		Ok(!object.is_null())
	}

	/// The entity's angles relative to its move parent, or to the attachment it
	/// follows, or in the world without one, in degrees (`m_angRotation`), which
	/// the `angles` key value sets while it has no parent.
	#[doc(alias("GetLocalAngles", "m_angRotation"))]
	pub fn local_angles(self) -> Result<QAngle, FieldError> {
		LOCAL_ANGLES.read(self)
	}

	/// The entity's turning rate relative to its move parent, or in the world
	/// without one, in degrees per second (`m_vecAngVelocity`), which the
	/// `avelocity` key value sets.
	#[doc(alias("GetLocalAngularVelocity", "m_vecAngVelocity"))]
	pub fn local_angular_velocity(self) -> Result<QAngle, FieldError> {
		LOCAL_ANGULAR_VELOCITY.read(self)
	}

	/// The entity's origin relative to its move parent, or to the attachment it
	/// follows, or in the world without one (`m_vecOrigin`), which the `origin`
	/// key value sets while it has no parent.
	#[doc(alias("GetLocalOrigin", "m_vecOrigin"))]
	pub fn local_origin(self) -> Result<Vector, FieldError> {
		LOCAL_ORIGIN.read(self)
	}

	/// The entity's velocity relative to its move parent, or in the world
	/// without one, in units per second (`m_vecVelocity`).
	#[doc(alias("GetLocalVelocity", "m_vecVelocity"))]
	pub fn local_velocity(self) -> Result<Vector, FieldError> {
		LOCAL_VELOCITY.read(self)
	}

	/// How the entity reacts when it flies into something (`m_MoveCollide`), or
	/// `None` for a reaction the SDK does not know.
	#[doc(alias("GetMoveCollide", "m_MoveCollide"))]
	pub fn move_collide(self) -> Result<Option<MoveCollide>, FieldError> {
		MOVE_COLLIDE.read(self).map(MoveCollide::from_raw)
	}

	/// The entity the entity moves with (`m_hMoveParent`), such as the player
	/// wearing an item, or `None` if it moves on its own.
	#[doc(alias("GetMoveParent", "moveparent", "m_hMoveParent"))]
	pub fn move_parent(self) -> Result<Option<EntityHandle>, FieldError> {
		let parent = MOVE_PARENT.read(self)?;

		Ok(parent.is_valid().then_some(parent))
	}

	/// How the game moves the entity (`m_MoveType`), or `None` for a move type
	/// the SDK does not know.
	#[doc(alias("GetMoveType", "m_MoveType"))]
	pub fn move_type(self) -> Result<Option<MoveType>, FieldError> {
		MOVE_TYPE.read(self).map(MoveType::from_raw)
	}

	/// The entity's VPhysics object (`m_pPhysicsObject`), or `None` while it
	/// has none, as [`has_physics_object`](Self::has_physics_object) tells.
	///
	/// A ragdoll has one object for each of its parts, and this is one of them:
	/// the first part's as the ragdoll is made, but the game makes it the
	/// part's that a trace attack, such as a bullet, hits. With the `tf2`
	/// feature, `tf2::ragdolls::RagdollPhysicsObjects` goes over them all,
	/// each once.
	///
	/// Fails as [`has_physics_object`](Self::has_physics_object) does.
	#[doc(alias("VPhysicsGetObject", "m_pPhysicsObject"))]
	pub fn physics_object(self) -> Result<Option<PhysicsObject<'s>>, FieldError> {
		let member = self.physics_object_offset()?;

		// SAFETY: The datamap of every entity's `CBaseEntity` base declares the
		// member as the entity's `IPhysicsObject` pointer, at an offset aligned
		// for it.
		Ok(unsafe { PhysicsObject::from_member(self, member, None) })
	}

	/// The offset of `m_pPhysicsObject`, found once and kept, as every entity
	/// shares it through its `CBaseEntity` base.
	fn physics_object_offset(self) -> Result<usize, FieldError> {
		static OFFSET: OnceLock<usize> = OnceLock::new();

		if let Some(&offset) = OFFSET.get() {
			return Ok(offset);
		}

		let offset =
			find_physics_object_field(self.data_maps()).ok_or_else(|| FieldError::NotFound {
				name: c"m_pPhysicsObject".to_owned(),
			})?;

		Ok(*OFFSET.get_or_init(|| offset))
	}

	/// Sets the entity's flags (`m_fFlags`), as `CBaseEntity::AddFlag` and
	/// `RemoveFlag` do, and records the change for networking.
	///
	/// The game runs no code of its own as flags change, and reads them where it
	/// needs them: [`FROZEN`](EntityFlags::FROZEN) holds a player in place,
	/// [`GOD_MODE`](EntityFlags::GOD_MODE) keeps a player from taking damage, and
	/// [`NO_TARGET`](EntityFlags::NO_TARGET) hides one from sentries. Leave the
	/// flags the game keeps up to date, such as
	/// [`ON_GROUND`](EntityFlags::ON_GROUND) and
	/// [`DUCKING`](EntityFlags::DUCKING), as they were read.
	#[doc(alias("AddFlag", "RemoveFlag", "m_fFlags"))]
	pub fn set_flags(self, engine: ValveEngine<'_>, flags: EntityFlags) -> Result<(), FieldError> {
		FLAGS.write(engine, self, flags.bits())
	}

	/// Sets the friction the entity moves with (`m_flFriction`), as
	/// `CBaseEntity::SetFriction` does.
	#[doc(alias("SetFriction", "m_flFriction"))]
	pub fn set_friction(self, engine: ValveEngine<'_>, friction: f32) -> Result<(), FieldError> {
		FRICTION.write(engine, self, friction)
	}

	/// Sets the gravity the entity moves with (`m_flGravity`), as
	/// `CBaseEntity::SetGravity` does.
	#[doc(alias("SetGravity", "m_flGravity"))]
	pub fn set_gravity(self, engine: ValveEngine<'_>, gravity: f32) -> Result<(), FieldError> {
		GRAVITY.write(engine, self, gravity)
	}

	/// Sets the time in seconds that clients interpolate the entity's movement
	/// from, recording the change for networking. A temporary move can restore
	/// the previous time after putting the entity back.
	#[doc(alias("SetSimulationTime", "m_flSimulationTime"))]
	pub fn set_simulation_time(self, engine: ValveEngine<'_>, time: f32) -> Result<(), FieldError> {
		SIMULATION_TIME.write(engine, self, time)
	}

	/// The entity's simulation time in seconds, which clients use to
	/// interpolate its movements.
	#[doc(alias("GetSimulationTime", "m_flSimulationTime"))]
	pub fn simulation_time(self) -> Result<f32, FieldError> {
		SIMULATION_TIME.read(self)
	}
}

impl<'s> ServerTools<'s> {
	/// Sets how the game moves `entity`, keeping how it reacts when it hits
	/// something, through `CBaseEntity::SetMoveType`, which also updates its
	/// collision rules and how often it is simulated.
	#[doc(alias("SetMoveType", "SetEntityMoveType"))]
	pub fn set_move_type(self, entity: Entity<'_>, move_type: MoveType) {
		// SAFETY: `Server::new` guarantees the interface is live, and the entity
		// is live. The game only sets the entity's members and its collision
		// rules.
		unsafe {
			vcall!(self.as_ptr() => IServerTools_SetMoveType(entity.as_ptr(), c_int::from(move_type.to_raw())))
		};
	}

	/// Sets how the game moves `entity` and how it reacts when it hits
	/// something, as [`Self::set_move_type`] does.
	#[doc(alias("SetMoveType"))]
	pub fn set_move_type_and_collide(
		self,
		entity: Entity<'_>,
		move_type: MoveType,
		collide: MoveCollide,
	) {
		// SAFETY: As for `set_move_type`.
		unsafe {
			vcall!(self.as_ptr() => IServerTools_SetMoveType1(
				entity.as_ptr(),
				c_int::from(move_type.to_raw()),
				c_int::from(collide.to_raw()),
			))
		};
	}
}

thread_local! {
	/// How many [`PhysicsCallbackScope`]s are entered on this thread.
	static PHYSICS_CALLBACKS: Cell<usize> = const { Cell::new(0) };
}

/// The scope of a callback that VPhysics runs during its simulation, such as
/// a hook asking whether two physics objects collide, or that the game may
/// run during it, such as a hook on the temporary entities it plays or the
/// sounds it emits. Hook dispatchers that run such a callback enter one
/// around it, as `metamod_source`'s do, and while one is entered on the
/// thread, [`PhysicsObject::set_collisions_enabled`] fails with
/// [`PhysicsObjectError::Simulating`].
///
/// Entering a scope only makes such calls fail, so it is safe anywhere, and a
/// scope that is never dropped only keeps them failing. A scope ends as its
/// value is dropped, also as a panic unwinds out of the callback, so a
/// dispatcher that contains the panic leaves none entered.
#[must_use = "the scope ends as soon as it is dropped"]
#[derive(Debug)]
pub struct PhysicsCallbackScope {
	_not_thread_safe: NotThreadSafe,
}

impl PhysicsCallbackScope {
	/// Enters the scope on this thread, until the returned value is dropped.
	pub fn enter() -> Self {
		PHYSICS_CALLBACKS.with(|entered| entered.set(entered.get() + 1));

		Self {
			_not_thread_safe: PhantomData,
		}
	}

	/// Whether a scope is entered on this thread.
	pub fn is_entered() -> bool {
		PHYSICS_CALLBACKS.with(|entered| entered.get() != 0)
	}
}

impl Drop for PhysicsCallbackScope {
	fn drop(&mut self) {
		// The scope is `!Send`, so it is dropped on the thread that entered it.
		PHYSICS_CALLBACKS.with(|entered| entered.set(entered.get() - 1));
	}
}
