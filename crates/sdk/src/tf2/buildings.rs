//! TF2's buildings: the sentry guns, dispensers and teleporters engineers
//! build, the sappers spies place on them, and the dispensers payload carts
//! and game modes place, all of whose classes derive from `CBaseObject`.
//!
//! [`Building`] reads what every building networks, such as its builder, its
//! level and whether it is sapped, and acts on it: it detonates or removes
//! it, and sends it the inputs maps send. [`Sentry`], [`Dispenser`] and
//! [`Teleporter`] read what their kinds add. [`PlayerBuildings`] finds a
//! player's buildings and the one an engineer carries, and removes them.
//! [`BuildingSpawn`] creates buildings as maps place them, owned by no one
//! until [`Building::set_builder`] gives them to a player, or as engineers
//! build them, for a player. [`Building::clear_builder`] leaves one to no
//! one again, as its builder leaves.
//!
//! A building's health is an entity's: [`Entity::health`] reads it, and
//! [`ServerTools::send_health_input`] sends the `SetHealth`, `AddHealth` and
//! `RemoveHealth` inputs buildings declare.
//!
//! [`sdk_raw::tf2::buildings`] holds TF2's numbers for buildings. Where
//! buildings may be placed is [`objects`](super::objects)'. [`BuildingClass`]
//! names the buildings' C++ classes, whose vtables [`building_vtables`] finds
//! for `metamod_source`'s building hooks.
//!
//! # Blueprints
//!
//! While an engineer or spy places a building, it exists as a blueprint,
//! which the builder's weapon keeps track of: [`Building::is_placing`] is
//! true for it. Blueprints are not detonated or removed, which the weapon
//! does itself as the builder puts it away.
//!
//! [`Entity::health`]: crate::entities::Entity::health
//! [`ServerTools::send_health_input`]: crate::interfaces::ServerTools::send_health_input

#[cfg(test)]
#[path = "../tests/tf2/buildings.rs"]
mod tests;

use crate::datatables::{NetProp, NetPropError, NetVar};
use crate::entities::fields::FieldError;
use crate::entities::hierarchy::ParentError;
use crate::entities::{Entity, EntityHandle, ProtectedEntity, TeleportError};
use crate::entities::spawn::{EntitySpawn, SpawnError};
use crate::inputs::{InputError, InputValue};
use crate::math::{QAngle, Vector};
use crate::tf2::objects::ObjectKind;
use crate::tf2::script_binding::{self as binding, BindingError};
use crate::tf2::teams::Team;
use crate::{Game, InterfaceError, Server};
use sdk_raw::tf2::buildings as raw;
use sdk_raw::tf2::script_binding::{BOOL, boolean};
use sdk_raw::vcall;
use std::ffi::{CStr, CString, c_char, c_int};
use std::num::NonZeroU16;

/// The classes of buildings, as patterns
/// [`ServerTools::find_by_class_name`](crate::interfaces::ServerTools::find_by_class_name)
/// matches: those engineers and spies build start with `obj_`, and the others
/// are payload carts', Player Destruction's and Robot Destruction's
/// dispensers.
const CLASSES: [&CStr; 4] = [
	c"obj_*",
	c"mapobj_cart_dispenser",
	c"pd_dispenser",
	c"rd_robot_dispenser",
];

/// The class of sappers, and of their blueprints.
const SAPPER_CLASS: &CStr = c"obj_attachment_sapper";

/// Why a building operation failed.
#[derive(Debug, thiserror::Error)]
pub enum BuildingError {
	/// A VScript method could not be called.
	#[error(transparent)]
	Binding(#[from] BindingError),

	/// The building is a blueprint its builder is placing.
	#[error("the building is a blueprint its builder is placing")]
	Blueprint,

	/// The building is carried, or packed away, already.
	#[error("the building is carried already")]
	Carried,

	/// The player carries a building already.
	#[error("the player carries a building already")]
	CarrierBusy,

	/// The building is being destroyed: the game is running its death, which
	/// removes it.
	#[error("the building is being destroyed")]
	Dying,

	/// The building already has a builder, which the game gives it to no one
	/// else from.
	#[error("the building already has a builder")]
	HasBuilder,

	/// An input could not be sent.
	#[error(transparent)]
	Input(#[from] InputError),

	/// A required engine interface is unavailable.
	#[error(transparent)]
	Interface(#[from] InterfaceError),

	/// Construction work must be finite and nonnegative.
	#[error("construction health must be finite and nonnegative")]
	InvalidHealth,

	/// A sentry cannot hold a negative amount of ammunition.
	#[error("sentry ammunition must be nonnegative, not {0}")]
	InvalidAmmo(c_int),

	/// A dispenser cannot hold a negative amount of metal.
	#[error("dispenser metal must be nonnegative, not {0}")]
	InvalidMetal(c_int),

	/// A server time must be finite.
	#[error("a server time must be finite, not {0}")]
	InvalidTime(f32),

	/// A sentry's range is not a positive finite number.
	#[error("the sentry's range is {0}, not a positive finite number")]
	InvalidRange(f32),

	/// The level asked for is not one of 1 to 3, those of TF2's buildings.
	#[error("buildings have levels 1 to 3, not {0}")]
	InvalidLevel(u8),

	/// A sentry's shield level is not one of TF2's (`SHIELD_NONE`,
	/// `SHIELD_NORMAL` and `SHIELD_MAX`: 0 to 2).
	#[error("sentry shield levels are 0 to 2, not {0}")]
	InvalidShield(c_int),

	/// The metal a building's next level takes, or that is put into it, is 0
	/// to 511, the most clients receive.
	#[error("upgrade metal must be 0 to 511, not {0}")]
	InvalidUpgradeMetal(c_int),

	/// The building, or player, is already marked for deletion.
	#[error("the entity is marked for deletion")]
	MarkedForDeletion,

	/// A networked variable could not be read.
	#[error(transparent)]
	NetProp(#[from] NetPropError),

	/// The entity is not a TF2 building.
	#[error("the entity is not a TF2 building")]
	NotBuilding,

	/// The building is not the player's: they did not build it.
	#[error("the building is not the player's")]
	NotBuilder,

	/// The building is not carried, or packed away, so it cannot be
	/// redeployed.
	#[error("the building is not carried")]
	NotCarried,

	/// Only a dispenser, sentry or teleporter is packed away and redeployed.
	#[error("a {0:?} cannot be packed away, only a dispenser, sentry or teleporter")]
	NotPackable(BuildingKind),

	/// The building is not of the kind the view requires.
	#[error("the building is not a {0:?}")]
	NotKind(BuildingKind),

	/// The operation needs a stock dispenser, not a derived cart dispenser.
	#[error("the entity is not an obj_dispenser")]
	NotStockDispenser,

	/// The entity is not a TF2 player.
	#[error("the entity is not a TF2 player")]
	NotTfPlayer,

	/// The entity is not a TF2 weapon.
	#[error("the entity is not a TF2 weapon")]
	NotTfWeapon,

	/// The building could not be created.
	#[error(transparent)]
	Spawn(#[from] SpawnError),

	/// The player's list of buildings is not where the SDK expects it, or not
	/// as it would be: the game DLL does not match the SDK.
	#[error("the player's list of buildings is not where the SDK expects it")]
	UnsupportedObjectList,

	/// The building's `m_iObjectType` is not one of TF2's building types.
	#[error("the building's type {0} is not one of TF2's")]
	UnknownKind(c_int),

	/// The building's `m_iState` is not one of its kind's states.
	#[error("the building's state {0} is not one of its kind's")]
	UnknownState(c_int),

	/// The building's screens could not be made again.
	#[error(transparent)]
	Screen(#[from] ScreenError),

	/// The server does not run Team Fortress 2.
	#[error("building operations require Team Fortress 2")]
	WrongGame,
}

/// Why [`Building::respawn_screens`] could not make a building's screens
/// again.
#[derive(Debug, thiserror::Error)]
pub enum ScreenError {
	/// A member of a screen could not be read or written.
	#[error(transparent)]
	Field(#[from] FieldError),

	/// The game refused an input to a screen.
	#[error(transparent)]
	Input(#[from] InputError),

	/// The building names no panel or class for one of its screens.
	#[error("the building names no panel for its screen {0}")]
	NoPanel(usize),

	/// The game could not create a screen of the class the building names.
	#[error("the game could not create a {0:?} screen")]
	NotCreated(CString),

	/// A new screen could not be parented where the old one was.
	#[error(transparent)]
	Parent(#[from] ParentError),

	/// The old screen could not be removed.
	#[error(transparent)]
	Protected(#[from] ProtectedEntity),

	/// A new screen could not be moved where the old one was.
	#[error(transparent)]
	Teleport(#[from] TeleportError),

	/// The building's list of screens is not where the generated binding has
	/// it, or holds something other than live screens moving with the
	/// building, so the game DLL does not match the SDK.
	#[error("the building's list of screens is not where the SDK expects it")]
	UnsupportedLayout,
}

/// What a building is (`m_iObjectType`), as TF2 numbers them
/// (`ObjectType_t`).
#[doc(alias("ObjectType_t", "GetType", "m_iObjectType"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildingKind {
	/// A dispenser: an engineer's, or one a payload cart or game mode places.
	#[doc(alias("OBJ_DISPENSER", "CObjectDispenser", "obj_dispenser"))]
	Dispenser,

	/// A spy's sapper, on a building or, in Mann vs. Machine, a robot.
	#[doc(alias("OBJ_ATTACHMENT_SAPPER", "CObjectSapper", "obj_attachment_sapper"))]
	Sapper,

	/// A sentry gun, mini-sentries included.
	#[doc(alias("OBJ_SENTRYGUN", "CObjectSentrygun", "obj_sentrygun"))]
	Sentry,

	/// A teleporter entrance or exit.
	#[doc(alias("OBJ_TELEPORTER", "CObjectTeleporter", "obj_teleporter"))]
	Teleporter,
}

impl BuildingKind {
	/// Every kind, in the order TF2 numbers them.
	pub const ALL: [Self; 4] = [
		Self::Dispenser,
		Self::Teleporter,
		Self::Sentry,
		Self::Sapper,
	];

	/// The kind TF2 numbers `raw`, or `None` if it numbers none so.
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		Some(match raw {
			raw::OBJ_DISPENSER => Self::Dispenser,
			raw::OBJ_TELEPORTER => Self::Teleporter,
			raw::OBJ_SENTRYGUN => Self::Sentry,
			raw::OBJ_ATTACHMENT_SAPPER => Self::Sapper,
			_ => return None,
		})
	}

	/// The kind as one of the buildings engineers place from a blueprint, or
	/// `None` for a sapper.
	pub const fn object_kind(self) -> Option<ObjectKind> {
		match self {
			Self::Dispenser => Some(ObjectKind::Dispenser),
			Self::Sentry => Some(ObjectKind::Sentry),
			Self::Teleporter => Some(ObjectKind::Teleporter),
			Self::Sapper => None,
		}
	}

	/// TF2's number for the kind.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Dispenser => raw::OBJ_DISPENSER,
			Self::Teleporter => raw::OBJ_TELEPORTER,
			Self::Sentry => raw::OBJ_SENTRYGUN,
			Self::Sapper => raw::OBJ_ATTACHMENT_SAPPER,
		}
	}
}

impl From<ObjectKind> for BuildingKind {
	fn from(kind: ObjectKind) -> Self {
		match kind {
			ObjectKind::Dispenser => Self::Dispenser,
			ObjectKind::Sentry => Self::Sentry,
			ObjectKind::Teleporter => Self::Teleporter,
		}
	}
}

bitflags::bitflags! {
	/// A building's object flags (`m_fObjectFlags`, `OF_*`). Unknown bits are
	/// preserved.
	#[doc(alias("m_fObjectFlags", "GetObjectFlags"))]
	#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
	pub struct ObjectFlags: c_int {
		/// Lets the builder place another of the building from the same
		/// blueprint, as spies place sappers.
		#[doc(alias("OF_ALLOW_REPEAT_PLACEMENT"))]
		const ALLOW_REPEAT_PLACEMENT = raw::OF_ALLOW_REPEAT_PLACEMENT;

		/// The building is placed on another, as sappers are.
		#[doc(alias("OF_MUST_BE_BUILT_ON_ATTACHMENT"))]
		const BUILT_ON_ATTACHMENT = raw::OF_MUST_BE_BUILT_ON_ATTACHMENT;

		/// The building has no model, as the dispensers Player Destruction and
		/// Robot Destruction attach to players and robots, and sentries do not
		/// target it.
		#[doc(alias("OF_DOESNT_HAVE_A_MODEL"))]
		const NO_MODEL = raw::OF_DOESNT_HAVE_A_MODEL;

		/// One of the dispensers Player Destruction attaches to its team
		/// leaders.
		#[doc(alias("OF_PLAYER_DESTRUCTION"))]
		const PLAYER_DESTRUCTION = raw::OF_PLAYER_DESTRUCTION;

		const _ = !0;
	}
}

use crate::tf2::class_targets::{ClassTarget, ClassTargetError, ClassTargets};
use sdk_raw::util;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::NonNull;

/// The most metal clients read of a building's next level
/// (`m_iUpgradeMetalRequired`), which TF2 sends in 10 signed bits.
const MAX_NETWORKED_UPGRADE_METAL: c_int = (1 << 9) - 1;

/// The most rockets a level 3 sentry holds (`SENTRYGUN_MAX_ROCKETS`).
const MAX_ROCKETS: c_int = 20;

/// The most shells a level 1 sentry or a mini-sentry holds
/// (`SENTRYGUN_MAX_SHELLS_1`).
const MAX_SHELLS: c_int = 150;

/// The most shells a level 2 or 3 sentry holds (`SENTRYGUN_MAX_SHELLS_2` and
/// `_3`).
const MAX_SHELLS_UPGRADED: c_int = 200;

/// A TF2 building, scoped to one engine callback.
#[doc(alias("CBaseObject"))]
#[derive(Debug, Clone, Copy)]
pub struct Building<'s> {
	server: Server<'s>,
	entity: Entity<'s>,
}

impl<'s> Building<'s> {
	/// Wraps a building, or fails with [`BuildingError::WrongGame`] unless the
	/// server runs TF2, and [`BuildingError::NotBuilding`] unless `entity`'s
	/// datamaps include `CBaseObject`.
	pub fn new(server: Server<'s>, entity: Entity<'s>) -> Result<Self, BuildingError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BuildingError::WrongGame);
		}

		if !entity.has_data_map_class(c"CBaseObject") {
			return Err(BuildingError::NotBuilding);
		}

		Ok(Self { server, entity })
	}

	/// Every building on the server, sappers and blueprints included, but not
	/// those already marked for deletion, which the game has stopped keeping
	/// track of.
	pub fn all(server: Server<'s>) -> Result<impl Iterator<Item = Self>, BuildingError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BuildingError::WrongGame);
		}

		let tools = server.server_tools()?;

		Ok(CLASSES
			.into_iter()
			.flat_map(move |class| {
				std::iter::successors(tools.find_by_class_name(None, class), move |&entity| {
					tools.find_by_class_name(Some(entity), class)
				})
			})
			.filter(|entity| !entity.is_marked_for_deletion())
			.filter_map(move |entity| Self::new(server, entity).ok()))
	}

	/// Reads one of the building's `bool` networked variables.
	fn bool(self, name: &CStr) -> Result<bool, BuildingError> {
		self.get(name)
	}

	/// The player who built the building (`m_hBuilder`), or `None` for a
	/// building without one, such as one a map placed, or if they no longer
	/// exist.
	#[doc(alias("m_hBuilder", "GetBuilder"))]
	pub fn builder(self) -> Result<Option<Entity<'s>>, BuildingError> {
		self.handle(c"m_hBuilder")
	}

	/// The building a sapper is placed on (`m_hBuiltOnEntity`), or `None` for
	/// a building on none, or if it no longer exists.
	#[doc(alias("m_hBuiltOnEntity", "GetParentObject"))]
	pub fn built_on(self) -> Result<Option<Entity<'s>>, BuildingError> {
		self.handle(c"m_hBuiltOnEntity")
	}

	/// Whether TF2 repairs the building (`CBaseObject::CanBeRepaired`): every
	/// building but a disposable sentry. A wrench's hit and a Rescue Ranger's
	/// bolt repair only one that can be.
	#[doc(alias("CanBeRepaired"))]
	pub fn can_be_repaired(self) -> bool {
		let building = self.entity.as_ptr();

		// SAFETY: As for `destroy`. `CanBeRepaired` only reads the building.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_CanBeRepaired())
		}
	}

	/// Whether a wrench's hit by `player` may put upgrade metal into the
	/// building (`CBaseObject::CanBeUpgraded`), as the game asks before it does:
	/// through the building's vtable, so that hooks of the method decide too.
	/// TF2 refuses while the building upgrades, for mini-buildings and
	/// disposable sentries, for a player whose class cannot build its kind, at
	/// level 3, and for a sentry a map placed without its upgradable flag.
	///
	/// Fails unless `player` is a TF2 player, and as [`Self::destroy`] does for
	/// a building that is a blueprint or being removed.
	#[doc(alias("CanBeUpgraded"))]
	pub fn can_be_upgraded(self, player: Entity<'s>) -> Result<bool, BuildingError> {
		self.check_removable()?;

		if !player.has_data_map_class(c"CTFPlayer") || player.is_marked_for_deletion() {
			return Err(BuildingError::NotTfPlayer);
		}

		let building = self.entity.as_ptr();

		// SAFETY: As for `wrench_hit`: the player is a live `CTFPlayer`, whose
		// entity starts it. `CanBeUpgraded` only reads the building, the player
		// and the player's class.
		Ok(unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_CanBeUpgraded(player.as_ptr().cast()))
		})
	}

	/// Fails with [`BuildingError::NotPackable`] unless the building is a
	/// dispenser, sentry or teleporter, which [`Self::pack_away`] packs away.
	fn check_packable(self) -> Result<(), BuildingError> {
		match self.kind()? {
			BuildingKind::Dispenser | BuildingKind::Sentry | BuildingKind::Teleporter => Ok(()),
			kind => Err(BuildingError::NotPackable(kind)),
		}
	}

	/// Fails unless the building may be detonated or removed: one that is
	/// neither marked for deletion, dying, nor a blueprint.
	fn check_removable(self) -> Result<(), BuildingError> {
		if self.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.is_dying() {
			return Err(BuildingError::Dying);
		}

		if self.is_placing()? {
			return Err(BuildingError::Blueprint);
		}

		Ok(())
	}

	/// Leaves the building to no one, as a map places one: its builder
	/// (`m_hBuilder`) becomes the empty handle, so the game and its clients find
	/// it none, whatever later takes the builder's slot in the entity list. TF2's
	/// sentries and dispensers work without one, a sentry then shooting as its
	/// own attacker, and none of the builder's attributes apply to it any more.
	/// It keeps its team, level, health, ammunition and stored metal.
	///
	/// The game still counts it among the buildings of the player who built it,
	/// whose own removal of their buildings, such as as they change class, still
	/// reaches it: this is for a builder about to leave the server, whose player
	/// and list go with them, such as after their buildings were kept from the
	/// detonations of `ClientDisconnect`. A teleporter left to no one neither
	/// pairs nor teleports anyone (`CObjectTeleporter::FindMatch`).
	///
	/// Fails with [`BuildingError::MarkedForDeletion`] or
	/// [`BuildingError::Dying`] for a building being removed.
	#[doc(alias("m_hBuilder", "SetBuilder"))]
	pub fn clear_builder(self) -> Result<(), BuildingError> {
		if self.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.is_dying() {
			return Err(BuildingError::Dying);
		}

		let engine = self.server.valve_engine()?;

		// SAFETY: The empty handle is the game's own builder of a building without
		// one, such as one a map placed (`CBaseObject::SetBuilder(NULL)`), which
		// every reader of it checks for.
		unsafe {
			self.net_prop(c"m_hBuilder")?
				.set_handle(engine, self.entity, EntityHandle::INVALID)
		}?;

		Ok(())
	}

	/// Applies native construction work (`CBaseObject::Construct`).
	/// `health` is a nonnegative finite health increment before the game's
	/// construction multiplier. During construction it also advances stored
	/// build time and may invoke `FinishedBuilding`; its bool means complete
	/// construction/full health, not whether this call did useful work.
	///
	/// This is not an unscaled repair API: active construction workers, builder
	/// attributes and reverse-build state affect the result. Finished repairs
	/// should use `ServerTools::send_health_input` with `HealthInput::Add`.
	/// It never explicitly upgrades a building. Blueprints and dying/deleted
	/// buildings are refused before calling native code.
	#[doc(alias("Construct"))]
	pub fn construct(self, health: f32) -> Result<bool, BuildingError> {
		if !health.is_finite() || health < 0.0 {
			return Err(BuildingError::InvalidHealth);
		}
		self.check_removable()?;
		let this = self.entity.as_ptr();
		// SAFETY: Building::new checked the CBaseObject primary base. The
		// generated virtual is bool(this, float) on both supported platforms;
		// native completion removes entities only through deferred deletion.
		Ok(unsafe {
			sdk_raw::vcall!(this as sys::CBaseObject__bindgen_vtable => CBaseObject_Construct(health))
		})
	}

	/// How much of the building is built (`m_flPercentageConstructed`), from 0
	/// to 1.
	#[doc(alias("m_flPercentageConstructed", "GetPercentageConstructed"))]
	pub fn construction_progress(self) -> Result<f32, BuildingError> {
		self.get(c"m_flPercentageConstructed")
	}

	/// Removes the building silently, as its builder's leaving the game does
	/// (`CBaseObject::DestroyObject`): without exploding or gibs, an
	/// `object_detonated` or `object_destroyed` event, or its `OnDestroyed`
	/// output. An engineer carrying it puts it away, and switches to their
	/// last weapon. One [packed away](Self::pack_away) is removed without its
	/// builder letting go of it.
	///
	/// Fails with [`BuildingError::MarkedForDeletion`],
	/// [`BuildingError::Dying`] or [`BuildingError::Blueprint`] for a
	/// building being removed already, or that is a blueprint.
	#[doc(alias("DestroyObject"))]
	pub fn destroy(self) -> Result<(), BuildingError> {
		self.check_removable()?;
		self.unmark_packed()?;

		let building = self.entity.as_ptr();

		// SAFETY: `new` found `CBaseObject` in the building's datamaps, so it is
		// one, whose entity base `sdk_raw::entities::health` asserts is at offset
		// zero. The building is live during `'s`, on the main thread, and neither
		// marked for deletion nor dying. `DestroyObject` removes it through the
		// engine's deferred deletion, as it does the screens it shows.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_DestroyObject())
		};

		Ok(())
	}

	/// Destroys the building as its builder's PDA does
	/// (`CBaseObject::DetonateObject`): it explodes into gibs, which drop
	/// metal, fires its `OnDestroyed` output and an `object_detonated` event,
	/// and is removed. An engineer carrying it loses it. One
	/// [packed away](Self::pack_away) is removed without its builder letting
	/// go of it.
	///
	/// Fails as [`Self::destroy`] does.
	#[doc(alias("DetonateObject"))]
	pub fn detonate(self) -> Result<(), BuildingError> {
		self.check_removable()?;
		self.unmark_packed()?;

		let building = self.entity.as_ptr();

		// SAFETY: As for `destroy`. `DetonateObject` kills the building, as the
		// game does, which runs map outputs and other plugins' hooks, spawns
		// gibs, and removes it through the engine's deferred deletion.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_DetonateObject())
		};

		Ok(())
	}

	/// Disables the building, as its `Disable` input does: it stops working
	/// as a sapper makes it, until the game updates its disabled state again,
	/// as it does when a sapper on it is removed, or its `Enable` input.
	#[doc(alias("Disable", "InputDisable"))]
	pub fn disable(self) -> Result<(), BuildingError> {
		self.input(c"Disable", InputValue::Void)
	}

	/// Enables a disabled building, as its `Enable` input does, unless it is
	/// sapped, or disabled by the Cow Mangler, or its team lost the round.
	#[doc(alias("Enable", "InputEnable"))]
	pub fn enable(self) -> Result<(), BuildingError> {
		self.input(c"Enable", InputValue::Void)
	}

	/// The building.
	pub const fn entity(self) -> Entity<'s> {
		self.entity
	}

	/// The building's object flags (`m_fObjectFlags`).
	#[doc(alias("m_fObjectFlags", "GetObjectFlags"))]
	pub fn flags(self) -> Result<ObjectFlags, BuildingError> {
		Ok(ObjectFlags::from_bits_retain(self.int(c"m_fObjectFlags")?))
	}

	/// Reads one of the building's networked variables.
	fn get<T: NetVar>(self, name: &CStr) -> Result<T, BuildingError> {
		Ok(self.net_prop(name)?.get(self.entity)?)
	}

	/// Resolves one of the building's networked entity handles.
	fn handle(self, name: &CStr) -> Result<Option<Entity<'s>>, BuildingError> {
		let handle = self.net_prop(name)?.get_handle(self.entity)?;

		Ok(self.server.server_tools()?.entity_by_handle(handle))
	}

	/// Hides the building and disables it, as its `Hide` input does, until
	/// its `Show` input.
	#[doc(alias("Hide", "InputHide"))]
	pub fn hide(self) -> Result<(), BuildingError> {
		self.input(c"Hide", InputValue::Void)
	}

	/// The highest level the building reached (`m_iHighestUpgradeLevel`),
	/// which a building redeployed after being carried builds up to.
	#[doc(alias("m_iHighestUpgradeLevel", "GetHighestUpgradeLevel"))]
	pub fn highest_level(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iHighestUpgradeLevel")
	}

	/// Sends one of `CBaseObject`'s inputs, with the building as its activator
	/// and caller, which none of them reads.
	fn input(self, name: &CStr, value: InputValue<'_>) -> Result<(), BuildingError> {
		Ok(self.server.server_tools()?.accept_input(
			self.entity,
			name,
			value,
			self.entity,
			self.entity,
		)?)
	}

	/// Reads one of the building's `int` networked variables.
	fn int(self, name: &CStr) -> Result<c_int, BuildingError> {
		self.get(name)
	}

	/// Whether an engineer carries the building (`m_bCarried`), or it is
	/// [packed away](Self::pack_away).
	#[doc(alias("m_bCarried", "IsCarried"))]
	pub fn is_carried(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bCarried")
	}

	/// Whether the building is being built (`m_bBuilding`), as a blueprint
	/// placed, and a carried building redeployed, are.
	#[doc(alias("m_bBuilding", "IsBuilding"))]
	pub fn is_constructing(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bBuilding")
	}

	/// Whether the building is disabled (`m_bDisabled`), as sapping, the Cow
	/// Mangler, its `Disable` input, and the end of a round its team lost
	/// make it.
	#[doc(alias("m_bDisabled", "IsDisabled"))]
	pub fn is_disabled(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bDisabled")
	}

	/// Whether the building is one of the disposable sentries Mann vs.
	/// Machine's upgrades let engineers build (`m_bDisposableBuilding`).
	#[doc(alias("m_bDisposableBuilding", "IsDisposableBuilding"))]
	pub fn is_disposable(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bDisposableBuilding")
	}

	/// Whether the game is running the building's death
	/// (`CBaseObject::IsDying`), which removes it.
	#[doc(alias("IsDying", "m_bDying"))]
	pub fn is_dying(self) -> bool {
		let building = self.entity.as_ptr();

		// SAFETY: As for `destroy`. `IsDying` only reads the building.
		unsafe { vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_IsDying()) }
	}

	/// Whether the building is a mini-building (`m_bMiniBuilding`), as the
	/// Gunslinger's sentries are.
	#[doc(alias("m_bMiniBuilding", "IsMiniBuilding"))]
	pub fn is_mini(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bMiniBuilding")
	}

	/// Whether the building is a blueprint its builder is placing
	/// (`m_bPlacing`).
	#[doc(alias("m_bPlacing", "IsPlacing"))]
	pub fn is_placing(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bPlacing")
	}

	/// Whether the Cow Mangler's charged shot disabled the building
	/// (`m_bPlasmaDisable`), for a few seconds.
	#[doc(alias("m_bPlasmaDisable", "IsPlasmaDisabled"))]
	pub fn is_plasma_disabled(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bPlasmaDisable")
	}

	/// Whether an engineer is redeploying the building after carrying it
	/// (`m_bCarryDeploy`), which builds it faster.
	#[doc(alias("m_bCarryDeploy", "IsRedeploying"))]
	pub fn is_redeploying(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bCarryDeploy")
	}

	/// Whether a sapper is on the building (`m_bHasSapper`).
	#[doc(alias("m_bHasSapper", "HasSapper"))]
	pub fn is_sapped(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bHasSapper")
	}

	/// Whether the building is going up a level (`CBaseObject::IsUpgrading`),
	/// in its upgrade state, during which a wrench's hit puts in no upgrade
	/// metal and refills no sentry.
	#[doc(alias("IsUpgrading"))]
	pub fn is_upgrading(self) -> bool {
		let building = self.entity.as_ptr();

		// SAFETY: As for `destroy`. `IsUpgrading` only reads the building.
		unsafe { vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_IsUpgrading()) }
	}

	/// What the building is (`m_iObjectType`).
	#[doc(alias("m_iObjectType", "GetType", "ObjectType"))]
	pub fn kind(self) -> Result<BuildingKind, BuildingError> {
		let raw = self.int(c"m_iObjectType")?;

		BuildingKind::from_raw(raw).ok_or(BuildingError::UnknownKind(raw))
	}

	/// The building's level (`m_iUpgradeLevel`), from 1.
	#[doc(alias("m_iUpgradeLevel", "GetUpgradeLevel"))]
	pub fn level(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iUpgradeLevel")
	}

	/// The highest level the building may be upgraded to
	/// (`CBaseObject::GetMaxUpgradeLevel`): 1 for mini-sentries and
	/// disposable sentries, and 3 for other buildings.
	#[doc(alias("GetMaxUpgradeLevel"))]
	pub fn max_level(self) -> c_int {
		let building = self.entity.as_ptr();

		// SAFETY: As for `destroy`. `GetMaxUpgradeLevel` only reads the building.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_GetMaxUpgradeLevel())
		}
	}

	/// The building's mode (`m_iObjectMode`), which tells apart the variants
	/// of some kinds, as TF2 numbers them: `MODE_TELEPORTER_*`,
	/// `MODE_SENTRYGUN_*` or `MODE_SAPPER_*` in [`sdk_raw::tf2::buildings`].
	/// [`Teleporter::end`] reads a teleporter's.
	#[doc(alias("m_iObjectMode", "GetObjectMode"))]
	pub fn mode(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iObjectMode")
	}

	/// Resolves one of the building's networked variables.
	fn net_prop(self, name: &CStr) -> Result<NetProp<'s>, BuildingError> {
		Ok(self
			.server
			.server_game_dll()?
			.entity_net_prop(self.entity, name)?)
	}

	/// Packs the building away as a player picking it up does
	/// (`CBaseObject::MakeCarriedObject`), and has `carrier` let go of it at
	/// once (`DropCarriedObject`), so that no player is left carrying it. It
	/// keeps its level, upgrade metal and, a dispenser, its stored metal, and
	/// remembers its health for [`Self::redeploy`] (`m_iHealthOnPickup`). It
	/// loses its screens, and a dispenser its touch trigger, the players it
	/// heals and its idle sound. It stays marked carried (`m_bCarried`) until
	/// it is redeployed, which keeps TF2 from operating it: a dispenser neither
	/// refills, dispenses nor heals. [`Self::destroy`] and [`Self::detonate`]
	/// remove it meanwhile as any other. A removal TF2 makes itself, as when its
	/// builder changes class or team, has its builder let go of it again
	/// (`CBaseObject::DestroyObject`): that clears the building an engineer
	/// builder carries, and switches a builder with a builder weapon, such as a
	/// spy's sapper, to their last weapon.
	///
	/// TF2 mounts the building on `carrier` and lets go of it where `carrier`
	/// stands, so it is left there, solid, unparented and drawn: the caller
	/// moves and hides it. Their carrying is set and cleared again, which fires
	/// `player_carryobject` for the server's listeners and recalculates their
	/// speed.
	///
	/// Dispensers, sentries and teleporters are packed away; a sentry keeps its
	/// shells and rockets for [`Self::redeploy`] (`m_iOldAmmoShells`), and
	/// loses the Wrangler's shield. The rest of TF2's
	/// refusals are the caller's (`CTFPlayer::CanPickupBuilding`): it lets no
	/// one pick up a building that is being built or upgraded, sapped,
	/// disabled by the Cow Mangler, or below the highest level it reached, nor
	/// one parented to another entity, such as a cart's dispenser. While an
	/// engineer's building is packed away, TF2 takes it for one they carry
	/// (`CTFPlayer::CanBuild`), and lets them build another of its kind past
	/// their limit and their metal, so pack away only buildings whose builder
	/// does not build their kind.
	///
	/// Fails with [`BuildingError::NotPackable`] for a sapper, with
	/// [`BuildingError::NotTfPlayer`] unless `carrier` is a TF2 player, with
	/// [`BuildingError::Carried`] for a building carried already, with
	/// [`BuildingError::CarrierBusy`] if `carrier` carries one, and as
	/// [`Self::destroy`] does for a building that is a blueprint or being
	/// removed.
	#[doc(alias(
		"MakeCarriedObject",
		"DropCarriedObject",
		"m_iHealthOnPickup",
		"TryToPickupBuilding"
	))]
	pub fn pack_away(self, carrier: Entity<'s>) -> Result<(), BuildingError> {
		self.check_removable()?;
		self.check_packable()?;

		if !carrier.has_data_map_class(c"CTFPlayer") || carrier.is_marked_for_deletion() {
			return Err(BuildingError::NotTfPlayer);
		}

		if self.is_carried()? {
			return Err(BuildingError::Carried);
		}

		if PlayerBuildings::new(self.server, carrier)?
			.carried()?
			.is_some()
		{
			return Err(BuildingError::CarrierBusy);
		}

		let engine = self.server.valve_engine()?;
		let carried = self.net_prop(c"m_bCarried")?;
		let building = self.entity.as_ptr();
		let player = carrier.as_ptr().cast();

		// SAFETY: `new` found `CBaseObject` in the building's datamaps, so it is
		// one, whose entity base `sdk_raw::entities::health` asserts is at offset
		// zero, as a player's entity base is at the start of `CTFPlayer`. Both are
		// live during `'s`, on the main thread, and neither is being removed.
		// `MakeCarriedObject` removes the building's screens, and a dispenser's
		// touch trigger, through the engine's deferred deletion (a sentry's also
		// keeps its ammunition and drops its shield), and sets the
		// carrier's carrying, which `DropCarriedObject` clears, as it detaches the
		// building from them.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_MakeCarriedObject(player));
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_DropCarriedObject(player));
		}

		// SAFETY: `m_bCarried` is the building's networked bool, which
		// `DropCarriedObject` cleared, and `MakeCarriedObject` sets; the checked
		// property validates its storage and marks it changed.
		unsafe { carried.set(engine, self.entity, true) }?;

		Ok(())
	}

	/// Redeploys a building [`Self::pack_away`] packed away where it now
	/// stands, as an engineer placing the building they carry does
	/// (`CBaseObject::StartPlacement`, then `StartBuilding` with
	/// `m_bCarryDeploy` set): it builds again from the health it was packed
	/// away with, at the speed TF2 redeploys buildings at
	/// (`GetObjectBuildSpeedMultiplier` of its builder), without costing metal.
	/// It recreates its screens as it starts, and a dispenser its touch trigger
	/// as it finishes. A sentry gets back the shells and rockets it was packed
	/// away with.
	///
	/// As an engineer's builder weapon does (`CTFWeaponBuilder::StartPlacement`),
	/// it first spawns the building again while it is still marked carried
	/// (`Spawn`, without what it does only once): that sets it back to level 1,
	/// from which TF2 upgrades it back up to the highest level it reached once
	/// built, puts its placement model on until it starts building, lets it
	/// take damage unless it is invulnerable, and clears its sapper flag.
	///
	/// A dispenser or teleporter is given no builder, so it keeps its builder
	/// and team. A sentry's `StartPlacement` asks its builder whether it should
	/// be a mini or disposable sentry, so its builder, which it must have, is
	/// given to that, as TF2 gives the engineer carrying it: it keeps them as
	/// its builder, and joins their team. The game makes it disposable only in
	/// Mann vs. Machine, for an engineer who builds disposable sentries and has
	/// another. No one says a line about it, and neither `player_builtobject`
	/// nor the `BuiltObject` user message is sent; `player_dropobject` fires
	/// with no user. The caller shows the building again, if it hid it, and
	/// moves it first.
	///
	/// Fails with [`BuildingError::NotPackable`] for a sapper,
	/// [`BuildingError::NotCarried`] for a building not packed away,
	/// [`BuildingError::NotTfPlayer`] for a sentry whose builder is not a TF2
	/// player, or has none, and as [`Self::destroy`] does for a building that
	/// is a blueprint or being removed.
	#[doc(alias(
		"StartPlacement",
		"StartBuilding",
		"m_bCarryDeploy",
		"CTFWeaponBuilder"
	))]
	pub fn redeploy(self) -> Result<(), BuildingError> {
		self.check_removable()?;
		self.check_packable()?;

		if !self.is_carried()? {
			return Err(BuildingError::NotCarried);
		}

		// Only a sentry's placement reads a player, which it does not check for.
		let placer = match self.kind()? {
			BuildingKind::Sentry => {
				let builder = self
					.builder()?
					.filter(|builder| {
						builder.has_data_map_class(c"CTFPlayer")
							&& !builder.is_marked_for_deletion()
					})
					.ok_or(BuildingError::NotTfPlayer)?;

				builder.as_ptr().cast()
			}

			_ => std::ptr::null_mut(),
		};

		let engine = self.server.valve_engine()?;
		let carried = self.net_prop(c"m_bCarried")?;
		let deploying = self.net_prop(c"m_bCarryDeploy")?;
		let building = self.entity.as_ptr();

		// SAFETY: As for `pack_away`. While the building is marked carried,
		// `Spawn` skips its first spawn, which would create its physics and
		// thinks again, and only resets the building's own state and model.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_Spawn());
		}

		// SAFETY: Both are the building's networked bools, which the checked
		// properties validate and mark changed. `StartBuilding` takes a building
		// whose `m_bCarryDeploy` is set as one redeployed, as its own carried
		// branch leaves it when given a builder.
		unsafe {
			carried.set(engine, self.entity, false)?;
			deploying.set(engine, self.entity, true)?;
		}

		// SAFETY: As for `pack_away`. A dispenser's and a teleporter's
		// `StartPlacement` and `StartBuilding`, and `CBaseObject`'s, check for a
		// player before every use of one, so they are given none. A sentry's
		// `StartPlacement` reads the player it is given without checking, and its
		// `StartBuilding` its builder, so it is given its builder, a live TF2
		// player on the main thread, whom `CBaseObject::StartPlacement` only makes
		// its builder again and whose team it joins. With no player given,
		// `StartBuilding` takes no metal from anyone, which is the only way it can
		// fail and remove the building; it creates the building's screens.
		let started = unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_StartPlacement(placer));
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_StartBuilding(std::ptr::null_mut()))
		};

		if !started || self.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		Ok(())
	}

	/// Replaces each of the building's screens, the `vgui_screen`s of a
	/// dispenser's control panels, with a new entity that shows the panel the
	/// building now names for itself (`GetControlPanelInfo`), and returns how
	/// many it replaced.
	///
	/// TF2 names a dispenser's panels by team (`screen_obj_dispenser_red` and
	/// `_blue`), and makes them only as the building starts being built
	/// (`SpawnControlPanels`). Clients only show a screen's new panel when they
	/// make the screen: a screen whose panel name changes in place keeps
	/// showing its old panel, so a building whose team changed shows its old
	/// team's screens until it is redeployed. Each new screen is made as
	/// `CreateVGuiScreen` makes one, on the same entity and attachment, with
	/// the old one's size, flags, overlay, owner, player owner and team, and
	/// takes its place in the building's list (`m_hScreens`), which
	/// `DestroyScreens` removes as the building is carried or destroyed. The
	/// old one is removed.
	///
	/// The list is read where the generated binding has it, just before the
	/// networked `m_bWasMapPlaced`, and only if every entry is a live screen
	/// that moves with the building or the entity it is built on. Fails with
	/// [`ScreenError::UnsupportedLayout`] otherwise, changing nothing, and as
	/// [`Self::destroy`] does for a building that is a blueprint or being
	/// removed. Should a later screen fail, those before it stay replaced.
	#[doc(alias(
		"SpawnControlPanels",
		"CreateVGuiScreen",
		"m_hScreens",
		"GetControlPanelInfo"
	))]
	pub fn respawn_screens(self) -> Result<usize, BuildingError> {
		/// More screens than any building makes.
		const MAX_SCREENS: usize = 8;

		/// How many panel indexes are tried for the names of the screens.
		const MAX_PANELS: c_int = 16;

		self.check_removable()?;

		let tools = self.server.server_tools()?;
		let engine = self.server.valve_engine()?;
		let anchor = self.net_prop(c"m_bWasMapPlaced")?.offset();
		let offset = anchor
			.checked_sub(raw::SCREENS_BEFORE_WAS_MAP_PLACED)
			.ok_or(ScreenError::UnsupportedLayout)?;

		// SAFETY: `new` found `CBaseObject` in the building's datamaps; its
		// screen list lies the binding's distance before `m_bWasMapPlaced`,
		// whose offset the live send table gives, and is read on the main
		// thread. The entries are checked before anything is written.
		let handles = unsafe { raw::screens(self.entity.as_ptr(), offset) };
		let built_on = self.built_on()?.map(Entity::handle);
		let mut screens = Vec::with_capacity(handles.len());

		if handles.len() > MAX_SCREENS {
			return Err(ScreenError::UnsupportedLayout.into());
		}

		for &raw_handle in &handles {
			let screen = tools
				.entity_by_handle(EntityHandle::from_raw(raw_handle))
				.filter(|screen| {
					!screen.is_marked_for_deletion() && screen.has_data_map_class(c"CVGuiScreen")
				})
				.ok_or(ScreenError::UnsupportedLayout)?;
			let parent = screen.move_parent().map_err(ScreenError::from)?;

			if parent != Some(self.entity.handle()) && (parent.is_none() || parent != built_on) {
				return Err(ScreenError::UnsupportedLayout.into());
			}

			screens.push(screen);
		}

		let object = self.entity.as_ptr().cast::<sys::CBaseObject>();
		let mut panels = Vec::with_capacity(screens.len());

		for panel in 0..MAX_PANELS {
			if panels.len() == screens.len() {
				break;
			}

			let mut name: *const c_char = std::ptr::null();
			let mut class: *const c_char = std::ptr::null();

			// SAFETY: The building is a live `CBaseObject`, at its entity's
			// address, on the main thread. Both methods only write the static
			// name of the panel `panel` and of its screen's class, or leave the
			// pointer null, as `SpawnControlPanels` calls them.
			unsafe {
				vcall!(object as sys::CBaseObject__bindgen_vtable => CBaseObject_GetControlPanelInfo(panel, &raw mut name));
				vcall!(object as sys::CBaseObject__bindgen_vtable => CBaseObject_GetControlPanelClassName(panel, &raw mut class));
			}

			if name.is_null() || class.is_null() {
				continue;
			}

			// SAFETY: Both are the game's NUL-terminated static strings.
			panels.push(unsafe {
				(
					CStr::from_ptr(name).to_owned(),
					CStr::from_ptr(class).to_owned(),
				)
			});
		}

		let team = self.team()?;

		for (index, (old, (panel, class))) in screens.into_iter().zip(panels.iter()).enumerate() {
			let parent = old
				.move_parent()
				.map_err(ScreenError::from)?
				.and_then(|parent| tools.entity_by_handle(parent))
				.ok_or(ScreenError::UnsupportedLayout)?;

			let width: f32 = old.data_field(c"m_flWidth").map_err(ScreenError::from)?;
			let height: f32 = old.data_field(c"m_flHeight").map_err(ScreenError::from)?;
			let attachment: c_int = old
				.data_field(c"m_nAttachmentIndex")
				.map_err(ScreenError::from)?;
			let flags: c_int = old
				.data_field(c"m_fScreenFlags")
				.map_err(ScreenError::from)?;
			let player_owner: EntityHandle = old
				.data_field(c"m_hPlayerOwner")
				.map_err(ScreenError::from)?;
			let overlay_prop = self
				.server
				.server_game_dll()?
				.entity_net_prop(old, c"m_nOverlayMaterial")?;
			let overlay: c_int = overlay_prop.get(old)?;
			let effects = old.effects().map_err(ScreenError::from)?;
			let owner = old
				.owner()
				.ok()
				.flatten()
				.and_then(|owner| tools.entity_by_handle(owner));
			let origin = old.position();
			let angles = old.abs_angles().map_err(ScreenError::from)?;

			// SAFETY: `CVGuiScreen`'s constructor frees nothing.
			let screen = unsafe { tools.create_entity_by_name(class) }
				.ok_or_else(|| ScreenError::NotCreated(class.clone()))?;

			tools.set_key_value(screen, c"panelname", panel);
			tools.set_key_value(
				screen,
				c"width",
				&CString::new(width.to_string()).unwrap_or_default(),
			);
			tools.set_key_value(
				screen,
				c"height",
				&CString::new(height.to_string()).unwrap_or_default(),
			);

			// SAFETY: The screen was just created. `CVGuiScreen::Spawn` sizes it,
			// makes it active and not solid, and frees nothing.
			unsafe { tools.dispatch_spawn(screen) };

			let configured = (|| -> Result<(), BuildingError> {
				tools
					.teleport(screen, origin, angles, None)
					.map_err(ScreenError::from)?;
				tools
					.set_parent(screen, parent)
					.map_err(ScreenError::from)?;
				screen.set_owner(owner);
				screen
					.set_effects(engine, effects)
					.map_err(ScreenError::from)?;
				screen
					.set_data_field(engine, c"m_nAttachmentIndex", attachment)
					.map_err(ScreenError::from)?;
				screen
					.set_data_field(engine, c"m_fScreenFlags", flags)
					.map_err(ScreenError::from)?;
				screen
					.set_data_field(engine, c"m_hPlayerOwner", player_owner)
					.map_err(ScreenError::from)?;

				// SAFETY: The index is the old screen's, a material the game
				// precached for screens, or its invalid index.
				unsafe { overlay_prop.set(engine, screen, overlay) }?;

				tools
					.accept_input(screen, c"SetTeam", InputValue::Int(team), screen, screen)
					.map_err(ScreenError::from)?;

				Ok(())
			})();

			if let Err(error) = configured {
				let _ = tools.remove(screen);
				return Err(error);
			}

			// SAFETY: As for the read above; `index` is less than the count
			// read, which nothing changed since.
			unsafe {
				raw::set_screen(
					self.entity.as_ptr(),
					offset,
					index,
					screen.handle().to_raw(),
				)
			};
			tools.remove(old).map_err(ScreenError::from)?;
		}

		if panels.len() < handles.len() {
			return Err(ScreenError::NoPanel(panels.len()).into());
		}

		Ok(handles.len())
	}

	/// Makes `player` the building's builder (`m_hBuilder`) again after
	/// [`Self::clear_builder`] left it to no one for a moment: unlike
	/// [`Self::set_builder`], it sets the handle alone, so neither the
	/// building's team nor the player's list of buildings changes. For a
	/// building that a moment's work, such as its builder's movement, must
	/// find no longer theirs, whose list still holds it.
	///
	/// Fails with [`BuildingError::NotTfPlayer`] unless `player`'s datamaps
	/// include `CTFPlayer`, with [`BuildingError::HasBuilder`] for a building
	/// that has a builder, and with [`BuildingError::MarkedForDeletion`] or
	/// [`BuildingError::Dying`] for a building, or player, being removed.
	#[doc(alias("m_hBuilder"))]
	pub fn restore_builder(self, player: Entity<'s>) -> Result<(), BuildingError> {
		if !player.has_data_map_class(c"CTFPlayer") {
			return Err(BuildingError::NotTfPlayer);
		}

		if self.entity.is_marked_for_deletion() || player.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.is_dying() {
			return Err(BuildingError::Dying);
		}

		if self.builder()?.is_some() {
			return Err(BuildingError::HasBuilder);
		}

		let engine = self.server.valve_engine()?;

		// SAFETY: A player's handle is what the game sets as a building's
		// builder (`CBaseObject::SetBuilder`), and `player` is a live player.
		unsafe {
			self.net_prop(c"m_hBuilder")?
				.set_handle(engine, self.entity, player.handle())
		}?;

		Ok(())
	}

	/// The sapper on the building, or `None` if none is. A sapper's blueprint
	/// is on no building, and a sapper marked for deletion is skipped.
	#[doc(alias("GetSapper", "GetObjectOfTypeOnMe"))]
	pub fn sapper(self) -> Result<Option<Self>, BuildingError> {
		let tools = self.server.server_tools()?;
		let handle = self.entity.handle();
		let mut found = tools.find_by_class_name(None, SAPPER_CLASS);

		while let Some(entity) = found {
			if !entity.is_marked_for_deletion()
				&& let Ok(sapper) = Self::new(self.server, entity)
				&& sapper.net_prop(c"m_hBuiltOnEntity")?.get_handle(entity)? == handle
			{
				return Ok(Some(sapper));
			}

			found = tools.find_by_class_name(Some(entity), SAPPER_CLASS);
		}

		Ok(None)
	}

	/// Gives a building without a builder, such as one a map placed or
	/// [`BuildingSpawn`] created, to `player`, as its `SetBuilder` input does
	/// with the player as its activator: the building joins the player's
	/// team, whichever it is, and counts among their buildings, which the game
	/// removes as they leave or change team or class, as it does those they
	/// built. A teleporter pairs with the other end the player has.
	///
	/// Fails with [`BuildingError::NotTfPlayer`] unless `player`'s datamaps
	/// include `CTFPlayer`, with [`BuildingError::HasBuilder`] for a building
	/// that already has a builder, which the input would ignore, and with
	/// [`BuildingError::MarkedForDeletion`] or [`BuildingError::Dying`] for a
	/// building, or player, being removed.
	#[doc(alias("SetBuilder", "InputSetBuilder", "AddObject"))]
	pub fn set_builder(self, player: Entity<'s>) -> Result<(), BuildingError> {
		if !player.has_data_map_class(c"CTFPlayer") {
			return Err(BuildingError::NotTfPlayer);
		}

		if self.entity.is_marked_for_deletion() || player.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.is_dying() {
			return Err(BuildingError::Dying);
		}

		if self.builder()?.is_some() {
			return Err(BuildingError::HasBuilder);
		}

		Ok(self.server.server_tools()?.accept_input(
			self.entity,
			c"SetBuilder",
			InputValue::Void,
			player,
			self.entity,
		)?)
	}

	/// Sets how solid the building is to players, as its `SetSolidToPlayer`
	/// input does, which moves it into the collision group that makes it so.
	#[doc(alias("SetSolidToPlayer", "InputSetSolidToPlayer", "SetSolidToPlayers"))]
	pub fn set_solid_to_players(self, solid: SolidToPlayers) -> Result<(), BuildingError> {
		self.input(c"SetSolidToPlayer", InputValue::Int(solid.to_raw()))
	}

	/// Sets when the building's current upgrade ends (see
	/// [`Self::upgrade_complete_time`]), lengthening or shortening it; the
	/// upgrade animation plays on at its own rate. Fails with
	/// [`BuildingError::InvalidTime`] for a time that is not finite.
	#[doc(alias("m_flUpgradeCompleteTime"))]
	pub fn set_upgrade_complete_time(self, time: f32) -> Result<(), BuildingError> {
		if !time.is_finite() {
			return Err(BuildingError::InvalidTime(time));
		}

		self.check_removable()?;

		// SAFETY: As for `upgrade_complete_time`. The member is not networked, and
		// only the building's upgrade think and its sapper's reverse build read
		// it.
		unsafe {
			self.entity
				.as_ptr()
				.cast::<u8>()
				.add(core::mem::offset_of!(
					sys::CBaseObject,
					m_flUpgradeCompleteTime
				))
				.cast::<f32>()
				.write_unaligned(time);
		}

		Ok(())
	}

	/// Sets the metal put into the building's next level (`m_iUpgradeMetal`),
	/// and records the change for clients, whose building panels show it
	/// against [`upgrade_metal_required`](Self::upgrade_metal_required). The
	/// building upgrades only on a wrench hit that brings it up to that, not as
	/// it is set.
	///
	/// Clients receive it in 10 signed bits, as the metal required. Fails with
	/// [`BuildingError::InvalidUpgradeMetal`] for an amount outside 0 to 511.
	#[doc(alias("m_iUpgradeMetal"))]
	pub fn set_upgrade_metal(self, metal: c_int) -> Result<(), BuildingError> {
		if !(0..=MAX_NETWORKED_UPGRADE_METAL).contains(&metal) {
			return Err(BuildingError::InvalidUpgradeMetal(metal));
		}

		if self.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let engine = self.server.valve_engine()?;

		// SAFETY: The game stores the metal put in as a networked `int`, which it
		// compares with the metal required, and writes and networks the same way.
		unsafe {
			self.net_prop(c"m_iUpgradeMetal")?
				.set(engine, self.entity, metal)
		}?;

		Ok(())
	}

	/// Sets the metal the building's next level takes
	/// (`m_iUpgradeMetalRequired`), and records the change for clients, whose
	/// building panels show the metal put in against it. The game sets it as the
	/// building spawns, from its object's `UpgradeCost`, 200 for each level of
	/// TF2's buildings, and again each time an engineer's building is redeployed,
	/// so a caller that changes it sets it again after. A wrench hit puts in no
	/// more than this, and the building upgrades on the hit that brings the metal
	/// put in up to it.
	///
	/// Clients receive it in 10 signed bits, so they read no more than 511 of it.
	/// Fails with [`BuildingError::InvalidUpgradeMetal`] for an amount outside 0
	/// to 511.
	#[doc(alias("m_iUpgradeMetalRequired"))]
	pub fn set_upgrade_metal_required(self, metal: c_int) -> Result<(), BuildingError> {
		if !(0..=MAX_NETWORKED_UPGRADE_METAL).contains(&metal) {
			return Err(BuildingError::InvalidUpgradeMetal(metal));
		}

		if self.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let engine = self.server.valve_engine()?;

		// SAFETY: The game stores the metal as a networked `int`, which it compares
		// with the metal put in, and writes and networks the same way.
		unsafe {
			self.net_prop(c"m_iUpgradeMetalRequired")?
				.set(engine, self.entity, metal)
		}?;

		Ok(())
	}

	/// Shows a hidden building through its `Show` input and recalculates its
	/// disabled flag from native conditions. Unlike [`Self::enable`], this does
	/// not call `OnGoActive` or reinitialize a dispenser's model and inventory.
	#[doc(alias("Show", "InputShow"))]
	pub fn show(self) -> Result<(), BuildingError> {
		self.input(c"Show", InputValue::Void)
	}

	/// Starts building a building that spawned without being activated, as an
	/// engineer's blueprint is placed and then built
	/// (`CBaseObject::StartPlacement`, then `StartBuilding`), for `builder`, and
	/// returns whether it started. No builder is passed to `StartBuilding`, so
	/// it takes no metal from anyone, which is the only way for it to fail.
	///
	/// # Safety
	///
	/// The building must have spawned without being activated, and not been
	/// placed or built since. `builder` must be a live TF2 player. Both methods
	/// must free entities only through Source's deferred deletion (condition 4
	/// of [`Server::new`]).
	#[doc(alias("StartPlacement", "StartBuilding"))]
	unsafe fn start_construction(self, builder: Entity<'s>) -> bool {
		let building = self.entity.as_ptr();

		// SAFETY: `new` found `CBaseObject` in the building's datamaps, so it is
		// one, whose entity base `sdk_raw::entities::health` asserts is at offset
		// zero, as a player's entity base is at the start of `CTFPlayer`. The
		// building is live during `'s`, on the main thread, and the caller vouches
		// for the rest.
		unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_StartPlacement(builder.as_ptr().cast()));
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_StartBuilding(std::ptr::null_mut()))
		}
	}

	/// The building's team (`m_iTeamNum`), which is its builder's.
	#[doc(alias("m_iTeamNum", "GetTeamNumber"))]
	pub fn team(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iTeamNum")
	}

	/// The seconds the building takes to be built from nothing, without
	/// wrenches (`CBaseObject::GetTotalTime`): its kind's build time, as its
	/// builder's attributes change it, shortened by `tf_fastbuild` and quick
	/// build times. TF2 builds it by its most health, less its starting 0.1,
	/// over this time, each tenth of a second (`CBaseObject::BuildingThink`).
	/// Blueprints and dying/deleted buildings are refused before calling native
	/// code.
	#[doc(alias("GetTotalTime"))]
	pub fn total_build_time(self) -> Result<f32, BuildingError> {
		self.check_removable()?;
		let this = self.entity.as_ptr();
		// SAFETY: Building::new checked the CBaseObject primary base. The
		// generated virtual is float(this) on both supported platforms, and
		// only reads the object's info, its builder's attributes and convars.
		Ok(unsafe {
			sdk_raw::vcall!(this as sys::CBaseObject__bindgen_vtable => CBaseObject_GetTotalTime())
		})
	}

	/// Clears `m_bCarried` of a building [`Self::pack_away`] packed away, which
	/// no player carries, so that removing it leaves its builder alone:
	/// `CBaseObject::DestroyObject` has the builder of a building marked carried
	/// let go of it, which clears what an engineer builder really carries, and
	/// switches a builder with a builder weapon to their last weapon.
	fn unmark_packed(self) -> Result<(), BuildingError> {
		if !self.is_carried()? {
			return Ok(());
		}

		if let Some(builder) = self.builder()?
			&& builder.has_data_map_class(c"CTFPlayer")
			&& PlayerBuildings::new(self.server, builder)?
				.carried()?
				.is_some_and(|carried| carried.entity.handle() == self.entity.handle())
		{
			return Ok(());
		}

		let carried = self.net_prop(c"m_bCarried")?;

		// SAFETY: `m_bCarried` is the building's networked bool, which the
		// checked property validates and marks changed. No player carries the
		// building, which `DropCarriedObject` detached as it was packed away.
		unsafe { carried.set(self.server.valve_engine()?, self.entity, false) }?;

		Ok(())
	}

	/// When the building's current upgrade ends, in server time
	/// (`m_flUpgradeCompleteTime`): its upgrade think finishes it on the first
	/// think after this. Starting an upgrade sets it to the kind's upgrade
	/// duration ahead (`CBaseObject::StartUpgrading`); a quick build sets it to
	/// the current time. It means nothing while the building is not upgrading.
	#[doc(alias("m_flUpgradeCompleteTime"))]
	pub fn upgrade_complete_time(self) -> Result<f32, BuildingError> {
		self.check_removable()?;

		// SAFETY: Building::new checked the CBaseObject primary base, laid out as
		// the generated class says, and the member is an `f32` of it.
		Ok(unsafe {
			self.entity
				.as_ptr()
				.cast::<u8>()
				.add(core::mem::offset_of!(
					sys::CBaseObject,
					m_flUpgradeCompleteTime
				))
				.cast::<f32>()
				.read_unaligned()
		})
	}

	/// The metal put into the building's next level (`m_iUpgradeMetal`).
	#[doc(alias("m_iUpgradeMetal"))]
	pub fn upgrade_metal(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iUpgradeMetal")
	}

	/// The metal the building's next level takes (`m_iUpgradeMetalRequired`).
	#[doc(alias("m_iUpgradeMetalRequired", "GetUpgradeMetalRequired"))]
	pub fn upgrade_metal_required(self) -> Result<c_int, BuildingError> {
		self.int(c"m_iUpgradeMetalRequired")
	}

	/// Whether the map placed the building (`m_bWasMapPlaced`), rather than
	/// a player.
	#[doc(alias("m_bWasMapPlaced"))]
	pub fn was_map_placed(self) -> Result<bool, BuildingError> {
		self.bool(c"m_bWasMapPlaced")
	}

	/// Works the building as a hit of `player`'s wrench `weapon` at `position`
	/// does (`CBaseObject::InputWrenchHit`), and returns whether the hit did
	/// anything. TF2 damages a sapper on the building; speeds up a building
	/// going up, as a constructor for a second; and otherwise repairs it, adds
	/// upgrade metal once it is fully repaired, and refills a sentry's shells
	/// and rockets, all paid with the player's metal. It shows the hit's
	/// particles at `position`, and fires `player_upgradedobject` as the
	/// building starts its next level. Sounds are left to the caller, as
	/// `CTFWrench` plays them itself.
	///
	/// TF2 checks neither the teams nor that `weapon` is a wrench: it reads
	/// the repair and construction values of the weapon's attributes, and of
	/// its owner's primary weapon, through the attribute hooks every TF2
	/// weapon has. Only players whose class builds the building's kind add
	/// upgrade metal (`CBaseObject::CanBeUpgraded`).
	///
	/// Fails unless `player` is a TF2 player and `weapon` a TF2 weapon, and as
	/// [`Self::destroy`] does for a building that is a blueprint or being
	/// removed.
	#[doc(alias("InputWrenchHit", "OnWrenchHit"))]
	pub fn wrench_hit(
		self,
		player: Entity<'s>,
		weapon: Entity<'s>,
		position: Vector,
	) -> Result<bool, BuildingError> {
		self.check_removable()?;

		if !player.has_data_map_class(c"CTFPlayer") || player.is_marked_for_deletion() {
			return Err(BuildingError::NotTfPlayer);
		}

		if !weapon.has_data_map_class(c"CTFWeaponBase") || weapon.is_marked_for_deletion() {
			return Err(BuildingError::NotTfWeapon);
		}

		let building = self.entity.as_ptr();
		let position = sys::Vector::from(position);

		// SAFETY: `new` found `CBaseObject` in the building's datamaps, whose
		// entity base is at offset zero, as for `construct`; the player and the
		// weapon are live entities of the classes TF2 reads them as, which
		// `sdk_raw::tf2::buildings` and `sdk_raw::tf2::weapons` assert start at
		// their entities. The generated signature passes the trivially copyable
		// `Vector` as each ABI's C++ does. TF2 removes nothing at once: a sapper
		// it destroys goes through the engine's deferred deletion.
		Ok(unsafe {
			vcall!(building as sys::CBaseObject__bindgen_vtable => CBaseObject_InputWrenchHit(
				player.as_ptr().cast(),
				weapon.as_ptr().cast(),
				position,
			))
		})
	}
}

/// A C++ class of TF2's buildings. Each has a vtable of its own, which hooks
/// of the buildings' methods patch: [`building_vtables`] finds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildingClass {
	/// A payload cart's dispenser.
	#[doc(alias("CObjectCartDispenser", "mapobj_cart_dispenser"))]
	CartDispenser,

	/// An engineer's dispenser.
	#[doc(alias("CObjectDispenser", "obj_dispenser"))]
	Dispenser,

	/// The dispenser Player Destruction's team leaders carry.
	#[doc(alias("CPlayerDestructionDispenser", "pd_dispenser"))]
	PlayerDestructionDispenser,

	/// The dispenser of a Robot Destruction robot.
	#[doc(alias("CRobotDispenser", "rd_robot_dispenser"))]
	RobotDispenser,

	/// A spy's sapper.
	#[doc(alias("CObjectSapper", "obj_attachment_sapper"))]
	Sapper,

	/// A sentry gun, mini-sentries and disposable sentries included.
	#[doc(alias("CObjectSentrygun", "obj_sentrygun"))]
	Sentry,

	/// A teleporter entrance or exit.
	#[doc(alias("CObjectTeleporter", "obj_teleporter"))]
	Teleporter,
}

impl BuildingClass {
	/// Every building class, in the order [`BuildingVtables::all`] gives their
	/// vtables.
	pub const ALL: [Self; 7] = [
		Self::CartDispenser,
		Self::Dispenser,
		Self::PlayerDestructionDispenser,
		Self::RobotDispenser,
		Self::Sapper,
		Self::Sentry,
		Self::Teleporter,
	];

	/// The kind of building the class's are.
	pub const fn kind(self) -> BuildingKind {
		match self {
			Self::CartDispenser
			| Self::Dispenser
			| Self::PlayerDestructionDispenser
			| Self::RobotDispenser => BuildingKind::Dispenser,

			Self::Sapper => BuildingKind::Sapper,
			Self::Sentry => BuildingKind::Sentry,
			Self::Teleporter => BuildingKind::Teleporter,
		}
	}

	/// The class's undecorated C++ name, by which its run-time type
	/// information is found.
	pub const fn name(self) -> &'static str {
		match self {
			Self::CartDispenser => "CObjectCartDispenser",
			Self::Dispenser => "CObjectDispenser",
			Self::PlayerDestructionDispenser => "CPlayerDestructionDispenser",
			Self::RobotDispenser => "CRobotDispenser",
			Self::Sapper => "CObjectSapper",
			Self::Sentry => "CObjectSentrygun",
			Self::Teleporter => "CObjectTeleporter",
		}
	}
}

/// A building to create as a map places one, with [`Self::spawn`]: built at
/// once, at the level it is given, and owned by no one until
/// [`Building::set_builder`] gives it to a player. [`Self::build`] creates it
/// as an engineer builds one instead, for a player, over its build time.
///
/// ```no_run
/// # use source_sdk_2013::Server;
/// # use source_sdk_2013::entities::Entity;
/// # use source_sdk_2013::math::Vector;
/// # use source_sdk_2013::tf2::buildings::{BuildingError, BuildingSpawn};
/// # use source_sdk_2013::tf2::objects::ObjectKind;
/// # use source_sdk_2013::tf2::teams::Team;
/// # fn example(server: Server<'_>, engineer: Entity<'_>) -> Result<(), BuildingError> {
/// let spawn = BuildingSpawn::new(ObjectKind::Sentry)
///     .origin(Vector::new(0.0, 0.0, 64.0))
///     .team(Team::Blue)
///     .level(3);
///
/// // SAFETY: Neither a sentry's constructor, nor its `Spawn` or `Activate`,
/// // frees entities other than through deferred deletion.
/// let sentry = unsafe { spawn.spawn(server) }?;
///
/// sentry.set_builder(engineer)?;
/// # Ok(())
/// # }
/// ```
///
/// A map's buildings differ from built ones in a few ways the game decides:
/// they are built and upgraded at once, without metal, and a sentry cannot
/// be upgraded further unless [`Self::upgradable`] says so. A teleporter
/// finds its other end among its builder's buildings, so an entrance and an
/// exit given to the same player pair as built ones do.
#[doc(alias("obj_sentrygun", "obj_dispenser", "obj_teleporter"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildingSpawn {
	flags: c_int,
	kind: ObjectKind,
	level: Option<u8>,
	spawn: EntitySpawn,
}

impl BuildingSpawn {
	/// A building of the kind, with the key values of none, which a map's
	/// buildings start with.
	pub fn new(kind: ObjectKind) -> Self {
		let class = match kind {
			ObjectKind::Dispenser => c"obj_dispenser",
			ObjectKind::Sentry => c"obj_sentrygun",
			ObjectKind::Teleporter => c"obj_teleporter",
		};

		Self {
			flags: 0,
			kind,
			level: None,
			spawn: EntitySpawn::new(class),
		}
	}

	/// Its angles, as [`EntitySpawn::angles`] sets them.
	pub fn angles(self, angles: QAngle) -> Self {
		Self {
			spawn: self.spawn.angles(angles),
			..self
		}
	}

	/// Creates the building as an engineer builds theirs, for `builder`: it is
	/// theirs as [`Building::set_builder`] makes a building, on their team
	/// whatever [`Self::team`] says, and starts out being built, as a blueprint
	/// they placed does (`StartPlacement`, then `StartBuilding`). It plays its
	/// building animation, starting with little health, and is built over its
	/// kind's build time, which the builder's attributes change and wrenches
	/// shorten; then it upgrades at once to [`Self::level`].
	///
	/// Unlike [`Self::spawn`]'s, the building is not activated, so it is no
	/// map's building ([`Building::was_map_placed`]). Its health ignores the
	/// builder's attributes until it upgrades, as it spawns before it is
	/// theirs. Building it takes no metal from the builder, and fires no
	/// `player_builtobject` event.
	///
	/// Fails with [`BuildingError::WrongGame`] unless the server runs TF2, with
	/// [`BuildingError::NotTfPlayer`] unless `builder`'s datamaps include
	/// `CTFPlayer`, with [`BuildingError::MarkedForDeletion`] for a builder
	/// being removed, and with [`BuildingError::InvalidLevel`] for a level other
	/// than 1 to 3, without creating anything; with [`BuildingError::Spawn`] as
	/// [`EntitySpawn::spawn`] fails, or if the building removed itself as it
	/// started being built; and as [`Building::set_builder`] fails, after
	/// removing the building.
	///
	/// # Safety
	///
	/// As for [`EntitySpawn::spawn`], without `Activate`: the building's
	/// constructor, `Spawn`, `StartPlacement` and `StartBuilding` must free
	/// entities only through Source's deferred deletion (condition 4 of
	/// [`Server::new`]).
	#[doc(alias("StartPlacement", "StartBuilding", "CTFWeaponBuilder"))]
	pub unsafe fn build<'s>(
		&self,
		server: Server<'s>,
		builder: Entity<'s>,
	) -> Result<Building<'s>, BuildingError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BuildingError::WrongGame);
		}

		if !builder.has_data_map_class(c"CTFPlayer") {
			return Err(BuildingError::NotTfPlayer);
		}

		if builder.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let spawn = self.entity_spawn()?.activate(false);
		let tools = server.server_tools()?;

		// SAFETY: The caller vouches for the building's constructor and `Spawn`.
		let entity = unsafe { spawn.spawn(tools) }?;

		let given = Building::new(server, entity)
			.and_then(|building| building.set_builder(builder).map(|()| building));

		let building = match given {
			Ok(building) => building,

			Err(error) => {
				// No protected entity is a building that has just spawned.
				let _ = tools.remove(entity);
				return Err(error);
			}
		};

		// SAFETY: The building has just spawned without being activated, and
		// `builder` is a live TF2 player. The caller vouches for the methods.
		let started = unsafe { building.start_construction(builder) };

		if !started || entity.is_marked_for_deletion() {
			return Err(BuildingError::Spawn(SpawnError::RemovedItself));
		}

		Ok(building)
	}

	/// The entity to create, with the level and spawn flags as key values, or
	/// [`BuildingError::InvalidLevel`] for a level other than 1 to 3.
	fn entity_spawn(&self) -> Result<EntitySpawn, BuildingError> {
		let mut spawn = self.spawn.clone();

		if let Some(level) = self.level {
			if !(1..=3).contains(&level) {
				return Err(BuildingError::InvalidLevel(level));
			}

			spawn = spawn.key(c"defaultupgrade", number(c_int::from(level) - 1).as_c_str());
		}

		if self.flags != 0 {
			spawn = spawn.key(c"spawnflags", number(self.flags).as_c_str());
		}

		Ok(spawn)
	}

	/// Sets or clears one of its spawn flags.
	fn flag(self, flag: c_int, set: bool) -> Self {
		Self {
			flags: if set {
				self.flags | flag
			} else {
				self.flags & !flag
			},
			..self
		}
	}

	/// Whether a sentry has unlimited shells and rockets
	/// (`SF_SENTRY_INFINITE_AMMO`). Off by default, and ignored for other
	/// kinds.
	#[doc(alias("SF_SENTRY_INFINITE_AMMO"))]
	pub fn infinite_ammo(self, infinite: bool) -> Self {
		if self.kind == ObjectKind::Sentry {
			self.flag(raw::SF_SENTRY_INFINITE_AMMO, infinite)
		} else {
			self
		}
	}

	/// Whether it ignores damage (`SF_BASEOBJ_INVULN`). Off by default.
	#[doc(alias("SF_BASEOBJ_INVULN"))]
	pub fn invulnerable(self, invulnerable: bool) -> Self {
		self.flag(raw::SF_BASEOBJ_INVULN, invulnerable)
	}

	/// The kind of building.
	pub const fn kind(&self) -> ObjectKind {
		self.kind
	}

	/// The level it starts at, from 1 to 3 (the `defaultupgrade` key value,
	/// one less). The game upgrades it to that level as it activates. Level 1
	/// by default.
	#[doc(alias("defaultupgrade", "m_nDefaultUpgradeLevel"))]
	pub fn level(self, level: u8) -> Self {
		Self {
			level: Some(level),
			..self
		}
	}

	/// Its name (the `targetname` key value), as [`EntitySpawn::name`] sets
	/// it, by which a map's inputs and outputs find it.
	pub fn name(self, name: &CStr) -> Self {
		Self {
			spawn: self.spawn.name(name),
			..self
		}
	}

	/// Its origin, as [`EntitySpawn::origin`] sets it.
	pub fn origin(self, origin: Vector) -> Self {
		Self {
			spawn: self.spawn.origin(origin),
			..self
		}
	}

	/// How solid it is to players' movement (the `SolidToPlayer` key value).
	/// [`SolidToPlayers::Default`] by default.
	#[doc(alias("SolidToPlayer"))]
	pub fn solid_to_players(self, solid: SolidToPlayers) -> Self {
		Self {
			spawn: self
				.spawn
				.key(c"SolidToPlayer", number(solid.to_raw()).as_c_str()),
			..self
		}
	}

	/// Creates the building, as [`EntitySpawn::spawn`] does.
	///
	/// Fails with [`BuildingError::WrongGame`] unless the server runs TF2,
	/// and with [`BuildingError::InvalidLevel`] for a level other than 1 to 3,
	/// without creating anything; and with [`BuildingError::Spawn`] as
	/// [`EntitySpawn::spawn`] fails.
	///
	/// # Safety
	///
	/// As for [`EntitySpawn::spawn`]: the building's constructor, `Spawn` and
	/// `Activate`, which builds and upgrades it, must free entities only
	/// through Source's deferred deletion (condition 4 of [`Server::new`]).
	pub unsafe fn spawn<'s>(&self, server: Server<'s>) -> Result<Building<'s>, BuildingError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BuildingError::WrongGame);
		}

		let spawn = self.entity_spawn()?;

		// SAFETY: The caller vouches for the building's constructor, `Spawn` and
		// `Activate`.
		let entity = unsafe { spawn.spawn(server.server_tools()?) }?;

		Building::new(server, entity)
	}

	/// The team it is on (the `TeamNum` key value), which it joins as it
	/// activates. [`Team::Unassigned`] by default, as a map's buildings
	/// without the key are.
	#[doc(alias("TeamNum"))]
	pub fn team(self, team: Team) -> Self {
		Self {
			spawn: self.spawn.key(c"TeamNum", number(team.to_raw()).as_c_str()),
			..self
		}
	}

	/// Which end of a teleporter it is (the `teleporterType` key value).
	/// Ignored for other kinds. An exit by default.
	#[doc(alias("teleporterType", "TTYPE_ENTRANCE", "TTYPE_EXIT"))]
	pub fn teleporter_end(self, end: TeleporterEnd) -> Self {
		if self.kind != ObjectKind::Teleporter {
			return self;
		}

		let value = match end {
			TeleporterEnd::Entrance => raw::TTYPE_ENTRANCE,
			TeleporterEnd::Exit => raw::TTYPE_EXIT,
		};

		Self {
			spawn: self.spawn.key(c"teleporterType", number(value).as_c_str()),
			..self
		}
	}

	/// Whether a sentry can be upgraded (`SF_SENTRY_UPGRADEABLE`), which a
	/// map's sentries cannot unless it says so. Off by default, and ignored
	/// for other kinds, which can be upgraded anyway.
	#[doc(alias("SF_SENTRY_UPGRADEABLE"))]
	pub fn upgradable(self, upgradable: bool) -> Self {
		if self.kind == ObjectKind::Sentry {
			self.flag(raw::SF_SENTRY_UPGRADEABLE, upgradable)
		} else {
			self
		}
	}
}

/// Why the building classes' vtables could not all be found.
#[derive(Debug, thiserror::Error)]
pub enum BuildingVtableError {
	/// The game module could not be read.
	#[error("the game module could not be inspected")]
	Image(#[from] std::io::Error),

	/// The game module is not an executable image the vtable search supports.
	#[error("the game module has an unsupported executable image")]
	InvalidImage,

	/// The class has no unique primary vtable in the game module.
	#[error("no unique primary vtable found for TF2's building class `{}`", .0.name())]
	NotFound(BuildingClass),

	/// The server does not run Team Fortress 2.
	#[error("building hooks require Team Fortress 2")]
	WrongGame,
}

impl From<util::Error> for BuildingVtableError {
	fn from(error: util::Error) -> Self {
		match error {
			util::Error::InvalidImage => Self::InvalidImage,
			util::Error::Io(error) => Self::Image(error),
		}
	}
}

/// The primary vtables of every building class in this server's game module.
/// Intended for the Metamod adapter; no building is retained.
#[derive(Debug, Clone, Copy)]
pub struct BuildingVtables<'s> {
	vtables: [NonNull<*mut c_void>; 7],
	_scope: PhantomData<&'s Server<'s>>,
}

impl<'s> BuildingVtables<'s> {
	/// Finds the primary vtable of every building class in `targets`, a
	/// snapshot of the game module other searches can share, as
	/// [`building_vtables`] finds them in a snapshot of its own.
	pub fn find(targets: &ClassTargets<'s>) -> Result<Self, BuildingVtableError> {
		let objects = targets.objects().map_err(vtable_error)?;

		Ok(Self {
			vtables: objects.map(ClassTarget::as_ptr),
			_scope: PhantomData,
		})
	}

	/// The vtables of the classes of [`BuildingClass::ALL`], in its order.
	pub const fn all(self) -> [NonNull<*mut c_void>; 7] {
		self.vtables
	}

	/// The vtable of `class`.
	pub const fn get(self, class: BuildingClass) -> NonNull<*mut c_void> {
		self.vtables[class as usize]
	}
}

/// A dispenser: an engineer's, or one a payload cart, Player Destruction or
/// Robot Destruction places.
#[doc(alias("CObjectDispenser"))]
#[derive(Debug, Clone, Copy)]
pub struct Dispenser<'s>(Building<'s>);

impl<'s> Dispenser<'s> {
	/// Wraps a dispenser, or fails with [`BuildingError::NotKind`] unless
	/// `building`'s datamaps include `CObjectDispenser`.
	pub fn new(building: Building<'s>) -> Result<Self, BuildingError> {
		if !building.entity.has_data_map_class(c"CObjectDispenser") {
			return Err(BuildingError::NotKind(BuildingKind::Dispenser));
		}

		Ok(Self(building))
	}

	/// The dispenser as a building.
	pub const fn building(self) -> Building<'s> {
		self.0
	}

	/// A pointer to the dispenser's member at `offset`, of type `T`.
	///
	/// # Safety
	///
	/// `offset` is that of a `T` member of the generated `CObjectDispenser`.
	unsafe fn field<T>(self, offset: usize) -> *mut T {
		// SAFETY: `new` found `CObjectDispenser` in the building's datamaps, so
		// the entity is one, and the caller vouches for the member.
		unsafe { self.0.entity.as_ptr().cast::<u8>().add(offset).cast::<T>() }
	}

	/// Whether the dispenser plays TF2's generate sound
	/// (`Building_Dispenser.GenerateMetal`) as its refill think adds metal
	/// (`m_bUseGenerateMetalSound`, set as it spawns). The refill itself is
	/// unchanged.
	#[doc(alias("m_bUseGenerateMetalSound"))]
	pub fn generate_metal_sound(self) -> bool {
		// SAFETY: `new` found `CObjectDispenser` in the building's datamaps, so
		// the entity is one, with this bool member.
		unsafe {
			self.field::<bool>(core::mem::offset_of!(
				sys::CObjectDispenser,
				m_bUseGenerateMetalSound
			))
			.read()
		}
	}

	/// Whether a payload cart carries the dispenser (`mapobj_cart_dispenser`).
	#[doc(alias("CObjectCartDispenser", "mapobj_cart_dispenser"))]
	pub fn is_cart(self) -> bool {
		self.0.entity.has_data_map_class(c"CObjectCartDispenser")
	}

	/// The metal the dispenser holds (`m_iAmmoMetal`), which it gives players.
	#[doc(alias("m_iAmmoMetal"))]
	pub fn metal(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iAmmoMetal")
	}

	/// Sets whether the dispenser plays TF2's generate sound as its refill
	/// think adds metal. The flag is the server's alone; nothing is networked.
	#[doc(alias("m_bUseGenerateMetalSound"))]
	pub fn set_generate_metal_sound(self, play: bool) -> Result<(), BuildingError> {
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: `new` found `CObjectDispenser` in the building's datamaps, so
		// the entity is one, with this bool member, read only on the main thread.
		unsafe {
			self.field::<bool>(core::mem::offset_of!(
				sys::CObjectDispenser,
				m_bUseGenerateMetalSound
			))
			.write(play)
		};
		Ok(())
	}

	/// Sets the dispenser's real stored metal (`m_iAmmoMetal`) and records
	/// the change for clients, as native dispensing/regeneration does.
	/// Any nonnegative stock is accepted; TF2 normally caps regenerated stock
	/// at 400. This is inventory accounting, not giving a player metal.
	/// Payload carts normally retain their native infinite supply semantics.
	#[doc(alias("m_iAmmoMetal"))]
	pub fn set_metal(self, metal: c_int) -> Result<(), BuildingError> {
		if metal < 0 {
			return Err(BuildingError::InvalidMetal(metal));
		}
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}
		let engine = self.0.server.valve_engine()?;
		// SAFETY: Native dispensing and regeneration store nonnegative inventory
		// in m_iAmmoMetal, independently of a player's own metal reserve.
		unsafe {
			self.0
				.net_prop(c"m_iAmmoMetal")?
				.set(engine, self.0.entity, metal)
		}?;
		Ok(())
	}

	/// Changes a stock dispenser's service-disabled flag without running its
	/// activation inputs. Native dispense and refill thinks observe the flag;
	/// existing healing ends on the next dispense think (normally within 0.1 s).
	///
	/// This is restricted to `obj_dispenser`: `CObjectDispenser` inherits empty
	/// `OnStartDisabled`/`OnEndDisabled` hooks. Derived cart dispensers are refused.
	/// Unlike `Enable`, clearing this flag does not call `OnGoActive`, which can
	/// replace the finished model and seed the metal inventory. It does not change
	/// construction, upgrade level, metal, body groups, or think schedules.
	///
	/// The caller owns this temporary suspension and must preserve any previous
	/// disabled state and native sapper, plasma, or losing-round disable reasons
	/// before clearing it. Native disabled-state updates may change the flag; an
	/// uninterrupted suspension also needs a guard at `UpdateDisabledState`. A
	/// per-frame write alone does not prevent service later in the same frame.
	pub fn set_service_disabled(self, disabled: bool) -> Result<(), BuildingError> {
		if self.0.entity.class_name() != c"obj_dispenser" {
			return Err(BuildingError::NotStockDispenser);
		}
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}
		let engine = self.0.server.valve_engine()?;
		// SAFETY: CBaseObject::SetDisabled writes this bool after hooks that are
		// empty for CObjectDispenser. The checked sendprop validates its storage
		// and records the update without rerunning dispenser activation.
		unsafe {
			self.0
				.net_prop(c"m_bDisabled")?
				.set(engine, self.0.entity, disabled)
		}?;
		Ok(())
	}

	/// What the dispenser is doing (`m_iState`).
	#[doc(alias("m_iState"))]
	pub fn state(self) -> Result<DispenserState, BuildingError> {
		let raw = self.0.int(c"m_iState")?;

		DispenserState::from_raw(raw).ok_or(BuildingError::UnknownState(raw))
	}
}

/// What a dispenser is doing (`m_iState`), as TF2 numbers it
/// (`DISPENSER_STATE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DispenserState {
	/// Built, or being built.
	#[doc(alias("DISPENSER_STATE_IDLE"))]
	Idle,

	/// Playing its upgrade animation.
	#[doc(alias("DISPENSER_STATE_UPGRADING"))]
	Upgrading,
}

impl DispenserState {
	/// The state TF2 numbers `raw`, or `None` if it numbers none so.
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		Some(match raw {
			raw::DISPENSER_STATE_IDLE => Self::Idle,
			raw::DISPENSER_STATE_UPGRADING => Self::Upgrading,
			_ => return None,
		})
	}

	/// TF2's number for the state.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Idle => raw::DISPENSER_STATE_IDLE,
			Self::Upgrading => raw::DISPENSER_STATE_UPGRADING,
		}
	}
}

/// A TF2 player's buildings, scoped to one engine callback.
#[derive(Debug, Clone, Copy)]
pub struct PlayerBuildings<'s> {
	server: Server<'s>,
	player: Entity<'s>,
}

impl<'s> PlayerBuildings<'s> {
	/// Wraps a player's buildings, or fails with [`BuildingError::WrongGame`]
	/// unless the server runs TF2, and [`BuildingError::NotTfPlayer`] unless
	/// `player`'s datamaps include `CTFPlayer`.
	pub fn new(server: Server<'s>, player: Entity<'s>) -> Result<Self, BuildingError> {
		if server.game() != Game::TeamFortress2 {
			return Err(BuildingError::WrongGame);
		}

		if !player.has_data_map_class(c"CTFPlayer") {
			return Err(BuildingError::NotTfPlayer);
		}

		Ok(Self { server, player })
	}

	/// The buildings the player built (`m_hBuilder`), sappers and blueprints
	/// included, as [`Building::all`] finds them.
	pub fn all(self) -> Result<impl Iterator<Item = Building<'s>>, BuildingError> {
		let player = self.player.handle();

		Ok(Building::all(self.server)?.filter(move |building| {
			building
				.net_prop(c"m_hBuilder")
				.ok()
				.and_then(|builder| builder.get_handle(building.entity).ok())
				== Some(player)
		}))
	}

	/// Calls one of `CTFPlayer`'s VScript methods on the player.
	///
	/// # Safety
	///
	/// As for [`binding::call`].
	unsafe fn call(
		self,
		method: &CStr,
		arguments: &mut [sys::ScriptVariant_t],
		result: sys::ScriptDataType_t,
	) -> Result<sys::ScriptVariant_t, BuildingError> {
		if self.player.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: The caller vouches for the method.
		Ok(unsafe { binding::call(self.player, c"CTFPlayer", method, arguments, result) }?)
	}

	/// The building the player, an engineer, carries (`m_hCarriedObject`), or
	/// `None` if they carry none.
	#[doc(alias("m_hCarriedObject", "GetCarriedObject", "m_bCarryingObject"))]
	pub fn carried(self) -> Result<Option<Building<'s>>, BuildingError> {
		let handle = self
			.server
			.server_game_dll()?
			.entity_net_prop(self.player, c"m_hCarriedObject")?
			.get_handle(self.player)?;

		let Some(entity) = self.server.server_tools()?.entity_by_handle(handle) else {
			return Ok(None);
		};

		Building::new(self.server, entity).map(Some)
	}

	/// Has the player carry `building`, one of theirs, as TF2 makes an
	/// engineer carry the building they pick up, once it allowed the pickup
	/// (`CBaseObject::MakeCarriedObject`): it is marked carried, follows the
	/// player, loses its screens, remembers its health for its redeploy, and
	/// fires `player_carryobject` for the server's listeners. A building packed
	/// away, or one that stayed marked carried after its carrier let go of it,
	/// is taken up again.
	///
	/// None of TF2's checks for a pickup are made, and the player's weapon is
	/// left as it is: an engineer places it with their builder weapon, which
	/// the caller switches them to, as TF2 does.
	///
	/// Fails with [`BuildingError::NotPackable`] for a sapper,
	/// [`BuildingError::NotBuilder`] for another player's building,
	/// [`BuildingError::CarrierBusy`] if the player carries one, and as
	/// [`Building::destroy`] does for a building that is a blueprint (one
	/// carried already is not) or being removed, or a player being removed.
	#[doc(alias("MakeCarriedObject", "TryToPickupBuilding"))]
	pub fn carry(self, building: Building<'s>) -> Result<(), BuildingError> {
		// A building carried already is placing while the builder weapon is out.
		if building.is_carried()? {
			if building.entity.is_marked_for_deletion() {
				return Err(BuildingError::MarkedForDeletion);
			}

			if building.is_dying() {
				return Err(BuildingError::Dying);
			}
		} else {
			building.check_removable()?;
		}

		building.check_packable()?;

		if self.player.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if building.builder()?.map(|builder| builder.handle()) != Some(self.player.handle()) {
			return Err(BuildingError::NotBuilder);
		}

		if self.carried()?.is_some() {
			return Err(BuildingError::CarrierBusy);
		}

		let object = building.entity.as_ptr();
		let player = self.player.as_ptr().cast();

		// SAFETY: As for `Building::pack_away`: both are live during `'s`, on the
		// main thread, and neither is being removed. `MakeCarriedObject` removes
		// the building's screens through the engine's deferred deletion, and sets
		// the player's carrying, its own carried state and its parent.
		unsafe {
			vcall!(object as sys::CBaseObject__bindgen_vtable => CBaseObject_MakeCarriedObject(player));
		}

		Ok(())
	}

	/// Whether the player, a spy, placed a sapper in the last 3 seconds
	/// (`CTFPlayer::IsPlacingSapper`).
	#[doc(alias("IsPlacingSapper"))]
	pub fn is_placing_sapper(self) -> Result<bool, BuildingError> {
		// SAFETY: `IsPlacingSapper` only reads the player.
		let result = unsafe { self.call(c"IsPlacingSapper", &mut [], BOOL) }?;

		// SAFETY: The checked return type selects the bool union member.
		Ok(unsafe { result.__bindgen_anon_1.m_bool })
	}

	/// Whether a sapper the player, a spy, placed is sapping a building
	/// (`CTFPlayer::IsSapping`).
	#[doc(alias("IsSapping"))]
	pub fn is_sapping(self) -> Result<bool, BuildingError> {
		// SAFETY: `IsSapping` only reads the player.
		let result = unsafe { self.call(c"IsSapping", &mut [], BOOL) }?;

		// SAFETY: As for `is_placing_sapper`.
		Ok(unsafe { result.__bindgen_anon_1.m_bool })
	}

	/// Picks up the building the player, an engineer, looks at, as their
	/// alternate attack with the Wrench does
	/// (`CTFPlayer::TryToPickupBuilding`). Returns whether they picked one
	/// up: they do not while they carry one, taunt or cannot pick buildings
	/// up, or if none of theirs is in front of them.
	#[doc(alias("TryToPickupBuilding"))]
	pub fn pick_up(self) -> Result<bool, BuildingError> {
		// SAFETY: `TryToPickupBuilding` checks the player itself, as VScript
		// calls it, and carrying a building removes nothing.
		let result = unsafe { self.call(c"TryToPickupBuilding", &mut [], BOOL) }?;

		// SAFETY: As for `is_placing_sapper`.
		Ok(unsafe { result.__bindgen_anon_1.m_bool })
	}

	/// The player.
	pub const fn player(self) -> Entity<'s> {
		self.player
	}

	/// Removes the buildings the game counts as the player's, as it does when
	/// they change class (`CTFPlayer::RemoveAllObjects`), firing an
	/// `object_removed` event for each. With `explode`, each is detonated, as
	/// [`Building::detonate`] does, and otherwise removed silently.
	#[doc(alias("RemoveAllObjects"))]
	pub fn remove_all(self, explode: bool) -> Result<(), BuildingError> {
		// SAFETY: `RemoveAllObjects` removes the buildings, and their gibs'
		// spawning, through the engine's deferred deletion, as VScript calls it.
		unsafe { self.call(c"RemoveAllObjects", &mut [boolean(explode)], binding::VOID) }?;

		Ok(())
	}

	/// Takes `building`, one of theirs, off the list of buildings the game
	/// counts as the player's (`CTFPlayer::m_aObjects`), as
	/// `CTFPlayer::RemoveObject` does, while it stays theirs otherwise: its
	/// builder is still the player, and it stands, fights and serves on as it
	/// did. The game's own removals of a player's buildings walk that list, so
	/// none reaches it any more: as they change class
	/// (`CTFPlayer::ForceRespawn`, which removes them silently), or team, or
	/// leave the server ([`Self::remove_all`]). Nor do its counts of their
	/// buildings, such as an engineer's limit of one of each kind.
	///
	/// [`Building::clear_builder`] and then [`Building::set_builder`] give it
	/// back to the player, listed again, as the `SetBuilder` input does.
	///
	/// Returns whether the list held it. The list is read where the generated
	/// binding has it, past the networked `m_flMvMLastDamageTime`, once the
	/// networked `m_PlayerClass` lies where the binding has it before that, and
	/// only if its count is within its room and every entry is a building or
	/// a handle of an entity since removed, which the game leaves until its
	/// next removal. Fails with [`BuildingError::UnsupportedObjectList`]
	/// otherwise, changing nothing, with [`BuildingError::NotBuilder`] for
	/// another player's building, and with [`BuildingError::MarkedForDeletion`]
	/// for a building, or player, being removed.
	#[doc(alias("m_aObjects", "RemoveObject"))]
	pub fn unlist(self, building: Building<'s>) -> Result<bool, BuildingError> {
		/// More buildings than any player has.
		const MAX_LISTED: usize = 256;

		if building.entity.is_marked_for_deletion() || self.player.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if building.builder()?.map(|builder| builder.handle()) != Some(self.player.handle()) {
			return Err(BuildingError::NotBuilder);
		}

		let dll = self.server.server_game_dll()?;
		let class = dll.entity_net_prop(self.player, c"m_PlayerClass")?.offset();
		let anchor = dll
			.entity_net_prop(self.player, c"m_flMvMLastDamageTime")?
			.offset();

		if anchor.checked_sub(class) != Some(raw::PLAYER_CLASS_BEFORE_MVM_LAST_DAMAGE_TIME) {
			return Err(BuildingError::UnsupportedObjectList);
		}

		let offset = anchor + raw::OBJECTS_AFTER_MVM_LAST_DAMAGE_TIME;

		// SAFETY: `new` found `CTFPlayer` in the player's datamaps; its list of
		// buildings lies the binding's distance past `m_flMvMLastDamageTime`,
		// whose offset the live send table gives, as checked against the
		// networked `m_PlayerClass` before it, and is read on the main thread.
		// The entries are checked before anything is written.
		let handles = unsafe { raw::objects(self.player.as_ptr(), offset) }
			.ok_or(BuildingError::UnsupportedObjectList)?;

		if handles.len() > MAX_LISTED {
			return Err(BuildingError::UnsupportedObjectList);
		}

		let tools = self.server.server_tools()?;
		let sound = handles.iter().all(|&handle| {
			let handle = EntityHandle::from_raw(handle);

			!handle.is_valid()
				|| tools
					.entity_by_handle(handle)
					.is_none_or(|entity| entity.has_data_map_class(c"CBaseObject"))
		});

		if !sound {
			return Err(BuildingError::UnsupportedObjectList);
		}

		let wanted = building.entity.handle().to_raw();
		let Some(index) = handles.iter().position(|&handle| handle == wanted) else {
			return Ok(false);
		};

		// SAFETY: As for `objects`, which found the list sound; `index` is one of
		// its entries.
		unsafe { raw::remove_object(self.player.as_ptr(), offset, index) };

		Ok(true)
	}
}

/// A sentry gun, mini-sentries and disposable sentries included.
#[doc(alias("CObjectSentrygun"))]
#[derive(Debug, Clone, Copy)]
pub struct Sentry<'s>(Building<'s>);

impl<'s> Sentry<'s> {
	/// Wraps a sentry, or fails with [`BuildingError::NotKind`] unless
	/// `building`'s datamaps include `CObjectSentrygun`.
	pub fn new(building: Building<'s>) -> Result<Self, BuildingError> {
		if !building.entity.has_data_map_class(c"CObjectSentrygun") {
			return Err(BuildingError::NotKind(BuildingKind::Sentry));
		}

		Ok(Self(building))
	}

	/// Makes the sentry attack `target`, as `FoundTarget` does when the
	/// sentry's search picks one: its `m_hEnemy` becomes `target`, networked,
	/// and its state attacking. Nothing else of `FoundTarget` runs: it plays no
	/// alert sound and leaves the sentry's next attack times as they are, so
	/// the sentry fires on its next think. Does nothing to a sentry already
	/// attacking `target`.
	///
	/// This is for the search's own hook, which keeps the target by returning
	/// that the sentry has one, as the game's `Attack` otherwise clears
	/// `m_hEnemy` and returns to searching. The game aims at what it finds
	/// with the target's `WorldSpaceCenter`, and its bullets and rockets hit
	/// what is solid there.
	///
	/// Fails with [`BuildingError::MarkedForDeletion`] if the sentry or
	/// `target` is marked for deletion, and with [`BuildingError::Dying`] if
	/// the sentry is being destroyed.
	#[doc(alias("FoundTarget", "m_hEnemy"))]
	pub fn acquire(self, target: Entity<'s>) -> Result<(), BuildingError> {
		if self.0.entity.is_marked_for_deletion() || target.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.0.is_dying() {
			return Err(BuildingError::Dying);
		}

		let handle = self.0.net_prop(c"m_hEnemy")?.get_handle(self.0.entity)?;

		if handle == target.handle() && self.state()? == SentryState::Attacking {
			return Ok(());
		}

		let engine = self.0.server.valve_engine()?;

		// SAFETY: `FoundTarget` stores any entity in `m_hEnemy`, and the state
		// is one of the sentry's own, which the next think acts on.
		unsafe {
			self.0
				.net_prop(c"m_hEnemy")?
				.set_handle(engine, self.0.entity, target.handle())?;

			self.0.net_prop(c"m_iState")?.set(
				engine,
				self.0.entity,
				SentryState::Attacking.to_raw(),
			)?;
		}

		Ok(())
	}

	/// Has the sentry go on searching (`m_iState`), keeping `m_hEnemy` as it
	/// is, for the search's own hook to have the sentry pass over what the
	/// game's search found, which `FoundTarget` just made its enemy. The hook
	/// then returns that the sentry has no target: while it searches, the
	/// sentry turns on looking, and while it attacks, the game's `Attack`
	/// clears `m_hEnemy` and returns to searching itself. Keeping `m_hEnemy`
	/// spares the sentry `FoundTarget`'s alert sound, which plays as the
	/// search finds an entity other than `m_hEnemy`, each time it searches
	/// again and finds the same one. Does nothing to a sentry not attacking.
	///
	/// Fails with [`BuildingError::MarkedForDeletion`] if the sentry is
	/// marked for deletion.
	#[doc(alias("m_iState", "SENTRY_STATE_SEARCHING"))]
	pub fn search(self) -> Result<(), BuildingError> {
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		if self.state()? != SentryState::Attacking {
			return Ok(());
		}

		let engine = self.0.server.valve_engine()?;

		// SAFETY: The state is one of the sentry's own, which the next think
		// acts on; a searching sentry reads `m_hEnemy` only to compare it.
		unsafe {
			self.0.net_prop(c"m_iState")?.set(
				engine,
				self.0.entity,
				SentryState::Searching.to_raw(),
			)?;
		}

		Ok(())
	}

	/// Counts a kill for the sentry (`m_iKills`), as the game's own
	/// `IncrementKills` does for the players it kills, and records the change for
	/// clients: its builder's building status panel shows the count. For the
	/// kills of what the game does not count, such as entities a plugin moves.
	///
	/// Fails with [`BuildingError::MarkedForDeletion`] if the sentry is marked
	/// for deletion.
	#[doc(alias("m_iKills", "IncrementKills"))]
	pub fn add_kill(self) -> Result<(), BuildingError> {
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let kills = self.kills()?.saturating_add(1);
		let engine = self.0.server.valve_engine()?;

		// SAFETY: The game counts the sentry's kills in an `int` member, which it
		// raises and networks the same way.
		unsafe {
			self.0
				.net_prop(c"m_iKills")?
				.set(engine, self.0.entity, kills)
		}?;

		Ok(())
	}

	/// Where the sentry's guns point (`m_vecCurAngles`), as world pitch and yaw
	/// in degrees, with no roll: its think turns them toward
	/// [`Self::goal_aim`] at its turn rate (`MoveTurret`). Pitch is TF2's, down
	/// positive, kept within 50 degrees either way.
	#[doc(alias("m_vecCurAngles", "MoveTurret"))]
	pub fn aim(self) -> QAngle {
		// SAFETY: The member is a `QAngle` (three `f32`s) of the generated class.
		let [pitch, yaw, roll] = unsafe {
			self.field::<[f32; 3]>(core::mem::offset_of!(sys::CObjectSentrygun, m_vecCurAngles))
				.read_unaligned()
		};

		QAngle { pitch, yaw, roll }
	}

	/// The kills the sentry assisted in (`m_iAssists`).
	#[doc(alias("m_iAssists"))]
	pub fn assists(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iAssists")
	}

	/// How fast the sentry turns (`m_iBaseTurnRate`), in the game's own unit:
	/// 6 for every sentry, which the game scales for mini-sentries and while
	/// its builder aims it with the Wrangler (`GetBaseTurnRate`).
	#[doc(alias("m_iBaseTurnRate", "GetBaseTurnRate"))]
	pub fn base_turn_rate(self) -> c_int {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, so
		// the entity is one, laid out as the generated class says.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iBaseTurnRate
			))
			.read_unaligned()
		}
	}

	/// The sentry as a building.
	pub const fn building(self) -> Building<'s> {
		self.0
	}

	/// The entity the sentry targets (`m_hEnemy`), or `None` if none.
	#[doc(alias("m_hEnemy", "GetEnemy"))]
	pub fn enemy(self) -> Result<Option<Entity<'s>>, BuildingError> {
		self.0.handle(c"m_hEnemy")
	}

	/// A pointer to the sentry's member at `offset`, of type `T`.
	///
	/// # Safety
	///
	/// `offset` is that of a `T` member of the generated `CObjectSentrygun`.
	unsafe fn field<T>(self, offset: usize) -> *mut T {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, so
		// the entity is one, and the caller vouches for the member.
		unsafe { self.0.entity.as_ptr().cast::<u8>().add(offset).cast::<T>() }
	}

	/// Where the sentry turns its guns toward (`m_vecGoalAngles`), as
	/// [`Self::aim`] gives them: while it attacks, toward its enemy's aim point.
	/// `CObjectSentrygun::Attack` fires once the two are within 10 degrees, as
	/// the length of their difference.
	#[doc(alias("m_vecGoalAngles"))]
	pub fn goal_aim(self) -> QAngle {
		// SAFETY: The member is a `QAngle` (three `f32`s) of the generated class.
		let [pitch, yaw, roll] = unsafe {
			self.field::<[f32; 3]>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_vecGoalAngles
			))
			.read_unaligned()
		};

		QAngle { pitch, yaw, roll }
	}

	/// Whether the sentry looks for targets on its own, as its `FindTarget`
	/// does only while it is active and enabled: searching or attacking, not
	/// carried, disabled, or aimed by its builder's Wrangler or still shielded
	/// by it.
	pub fn is_hunting(self) -> Result<bool, BuildingError> {
		let active = matches!(
			self.state()?,
			SentryState::Searching | SentryState::Attacking
		);

		Ok(active
			&& !self.is_wrangled()?
			&& self.shield_level()? == 0
			&& !self.0.is_disabled()?
			&& !self.0.is_carried()?)
	}

	/// Whether the sentry's builder aims it with the Wrangler
	/// (`m_bPlayerControlled`).
	#[doc(alias("m_bPlayerControlled", "IsPlayerControlled"))]
	pub fn is_wrangled(self) -> Result<bool, BuildingError> {
		self.0.bool(c"m_bPlayerControlled")
	}

	/// The players the sentry killed (`m_iKills`).
	#[doc(alias("m_iKills"))]
	pub fn kills(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iKills")
	}

	/// The model attachment the sentry last chose to fire from
	/// (`m_iLastMuzzleAttachmentFired`), numbered from 1 as
	/// [`lookup_attachment`](crate::tf2::animating::lookup_attachment) numbers
	/// them, or 0 before it first chose one. The sentry chooses it with
	/// `GetFireAttachment`: a level 1 sentry always from its `muzzle`, and a
	/// level 2 or 3 sentry alternately from its `muzzle_l` and `muzzle_r`. The
	/// game also chooses one for a shot that a wall then stops, and for the
	/// Wrangler's auto-aim check, so a change does not prove a shot.
	#[doc(alias("m_iLastMuzzleAttachmentFired", "GetFireAttachment"))]
	pub fn last_fire_attachment(self) -> c_int {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, and the
		// member is a `c_int` of the generated class.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iLastMuzzleAttachmentFired
			))
			.read_unaligned()
		}
	}

	/// The most rockets the sentry holds, which only level 3 sentries have
	/// (`SENTRYGUN_MAX_ROCKETS`, 20).
	pub fn max_rockets(self) -> Result<c_int, BuildingError> {
		Ok(if self.0.level()? >= 3 && !self.0.is_mini()? {
			MAX_ROCKETS
		} else {
			0
		})
	}

	/// The most shells the sentry holds, by its level (`SENTRYGUN_MAX_SHELLS_1`
	/// to `_3`: 150, 200 and 200), and the 150 of a mini-sentry.
	pub fn max_shells(self) -> Result<c_int, BuildingError> {
		Ok(if self.0.level()? >= 2 && !self.0.is_mini()? {
			MAX_SHELLS_UPGRADED
		} else {
			MAX_SHELLS
		})
	}

	/// When the sentry may next fire, in server time (`m_flNextAttack`): it
	/// fires on a target only once this has passed and it aims within 10
	/// degrees of it, and each shot sets it ahead by the time between its shots.
	/// Its rockets are launched only as it fires (`CObjectSentrygun::Fire`), so a
	/// sentry kept from firing launches none either.
	#[doc(alias("m_flNextAttack"))]
	pub fn next_attack(self) -> f32 {
		// SAFETY: The member is an `f32` of the generated class.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(sys::CObjectSentrygun, m_flNextAttack))
				.read_unaligned()
		}
	}

	/// When the sentry may next fire rockets, in server time
	/// (`m_flNextRocketAttack`). Firing a salvo sets it 3 seconds ahead, or
	/// 2.25 seconds while its builder aims it with the Wrangler.
	#[doc(alias("m_flNextRocketAttack"))]
	pub fn next_rocket_attack(self) -> f32 {
		// SAFETY: The member is an `f32` of the generated class.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_flNextRocketAttack
			))
			.read_unaligned()
		}
	}

	/// How far the sentry sees targets, in units (`m_flSentryRange`): 1100,
	/// scaled by its builder's range attributes.
	///
	/// Fails with [`BuildingError::InvalidRange`] for a value that is not a
	/// positive finite number.
	#[doc(alias("m_flSentryRange", "SENTRY_MAX_RANGE"))]
	pub fn range(self) -> Result<f32, BuildingError> {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, so the
		// entity is one, laid out as the generated class says.
		let range = unsafe {
			self.0
				.entity
				.as_ptr()
				.cast::<u8>()
				.add(core::mem::offset_of!(
					sys::CObjectSentrygun,
					m_flSentryRange
				))
				.cast::<f32>()
				.read_unaligned()
		};

		if range.is_finite() && range > 0.0 {
			Ok(range)
		} else {
			Err(BuildingError::InvalidRange(range))
		}
	}

	/// The most rockets the sentry takes on (`m_iMaxAmmoRockets`), which its
	/// spawn sets to 20 (`SENTRYGUN_MAX_ROCKETS`), scaled by its builder's `mvm_sentry_ammo`
	/// attributes, at every level. Only a level 3 sentry holds rockets: TF2
	/// fills them as it upgrades to level 3, whatever this says, and a wrench's
	/// resupply spends metal on them up to this.
	#[doc(alias("m_iMaxAmmoRockets"))]
	pub fn rocket_capacity(self) -> c_int {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, so the
		// entity is one, laid out as the generated class says; the member's network
		// variable holds a `c_int` first.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iMaxAmmoRockets
			))
			.read_unaligned()
		}
	}

	/// The rockets the sentry holds (`m_iAmmoRockets`), which only level 3
	/// sentries fire.
	#[doc(alias("m_iAmmoRockets"))]
	pub fn rockets(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iAmmoRockets")
	}

	/// Writes one of the sentry's networked ammunition counts.
	fn set_ammo(self, name: &CStr, count: c_int) -> Result<(), BuildingError> {
		if count < 0 {
			return Err(BuildingError::InvalidAmmo(count));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let engine = self.0.server.valve_engine()?;

		// SAFETY: The game stores the sentry's ammunition as nonnegative
		// `int` members, which it writes and networks the same way.
		unsafe { self.0.net_prop(name)?.set(engine, self.0.entity, count) }?;

		Ok(())
	}

	/// Sets how fast the sentry turns (see [`Self::base_turn_rate`]). The game
	/// never changes it, so a caller that raises it puts it back.
	#[doc(alias("m_iBaseTurnRate"))]
	pub fn set_base_turn_rate(self, rate: NonZeroU16) -> Result<(), BuildingError> {
		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: The member is a `c_int` of the generated class, which only the
		// sentry's own turning reads; it is not networked.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iBaseTurnRate
			))
			.write_unaligned(c_int::from(rate.get()));
		}

		Ok(())
	}

	/// Sets when the sentry may next fire (see [`Self::next_attack`]). A caller
	/// that keeps the sentry from firing moves it ahead as time passes, as the
	/// sentry sets it itself as it finds a new target. Fails with
	/// [`BuildingError::InvalidTime`] for a time that is not finite.
	#[doc(alias("m_flNextAttack"))]
	pub fn set_next_attack(self, time: f32) -> Result<(), BuildingError> {
		if !time.is_finite() {
			return Err(BuildingError::InvalidTime(time));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: The member is an `f32` of the generated class, which only the
		// sentry's own attacks read and write; it is not networked.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(sys::CObjectSentrygun, m_flNextAttack))
				.write_unaligned(time);
		}

		Ok(())
	}

	/// Sets when the sentry may next fire rockets (see
	/// [`Self::next_rocket_attack`]). Fails with [`BuildingError::InvalidTime`]
	/// for a time that is not finite.
	#[doc(alias("m_flNextRocketAttack"))]
	pub fn set_next_rocket_attack(self, time: f32) -> Result<(), BuildingError> {
		if !time.is_finite() {
			return Err(BuildingError::InvalidTime(time));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: The member is an `f32` of the generated class, which only the
		// sentry's own attacks read; it is not networked.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_flNextRocketAttack
			))
			.write_unaligned(time);
		}

		Ok(())
	}

	/// Sets the most rockets the sentry takes on (see [`Self::rocket_capacity`]),
	/// which its spawn sets again, as an engineer's sentry is redeployed, so a
	/// caller that changes it sets it again after. With 0, a wrench spends no
	/// metal on rockets; the rockets it holds stay, for [`Self::set_rockets`].
	///
	/// Fails with [`BuildingError::InvalidAmmo`] for a negative capacity.
	#[doc(alias("m_iMaxAmmoRockets"))]
	pub fn set_rocket_capacity(self, capacity: c_int) -> Result<(), BuildingError> {
		if capacity < 0 {
			return Err(BuildingError::InvalidAmmo(capacity));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: As for `rocket_capacity`. The member is a network variable of the
		// class that no send table lists, so nothing networks it; only the
		// sentry's own spawn, upgrades and resupply read it.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iMaxAmmoRockets
			))
			.write_unaligned(capacity);
		}

		Ok(())
	}

	/// Sets the rockets the sentry holds (`m_iAmmoRockets`) and records the
	/// change for clients, as its own firing and resupplying do. This is
	/// inventory accounting: not limited to [`Self::max_rockets`], which a
	/// caller resupplying a sentry keeps to.
	#[doc(alias("m_iAmmoRockets"))]
	pub fn set_rockets(self, rockets: c_int) -> Result<(), BuildingError> {
		self.set_ammo(c"m_iAmmoRockets", rockets)
	}

	/// Sets the most shells the sentry takes on (see [`Self::shell_capacity`]),
	/// which its spawn and each upgrade set again, so a caller that changes it
	/// sets it again after. With 0, a wrench spends no metal on shells; the
	/// shells it holds stay, for [`Self::set_shells`]. A sentry that finishes
	/// building, other than one redeployed, is given this many shells, so a
	/// caller keeps it as the game set it until then.
	///
	/// Fails with [`BuildingError::InvalidAmmo`] for a negative capacity.
	#[doc(alias("m_iMaxAmmoShells"))]
	pub fn set_shell_capacity(self, capacity: c_int) -> Result<(), BuildingError> {
		if capacity < 0 {
			return Err(BuildingError::InvalidAmmo(capacity));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: As for `shell_capacity`. The member is a network variable of the
		// class that no send table lists, so nothing networks it; only the
		// sentry's own spawn, activation, upgrades and resupply read it.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iMaxAmmoShells
			))
			.write_unaligned(capacity);
		}

		Ok(())
	}

	/// Sets the shells the sentry holds (`m_iAmmoShells`) and records the
	/// change for clients, as [`Self::set_rockets`] does for rockets.
	#[doc(alias("m_iAmmoShells"))]
	pub fn set_shells(self, shells: c_int) -> Result<(), BuildingError> {
		self.set_ammo(c"m_iAmmoShells", shells)
	}

	/// Sets when the sentry's shield fades (see [`Self::shield_fade_time`]). A
	/// caller keeping a shield on moves it ahead while it does, and one taking
	/// it off sets a time past, which the sentry's next think acts on.
	///
	/// Fails with [`BuildingError::InvalidTime`] for a time that is not finite.
	#[doc(alias("m_flShieldFadeTime"))]
	pub fn set_shield_fade_time(self, time: f32) -> Result<(), BuildingError> {
		if !time.is_finite() {
			return Err(BuildingError::InvalidTime(time));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		// SAFETY: The member is an `f32` of the generated class, which only the
		// sentry's own think and target search read; it is not networked.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_flShieldFadeTime
			))
			.write_unaligned(time);
		}

		Ok(())
	}

	/// Shields the sentry (`m_nShieldLevel`), as its builder's Wrangler does while
	/// aiming it, and records the change for clients, which draw the shield
	/// themselves: 0 takes it away, 1 is the Wrangler's (`SHIELD_NORMAL`), and 2
	/// the stronger one a Mann vs. Machine canteen gives (`SHIELD_MAX`).
	///
	/// Shielded, the sentry takes a third of the damage at level 1
	/// (`SHIELD_NORMAL_VALUE`), or a tenth at level 2, unless sapped, disabled by
	/// the Cow Mangler, or hit by a weapon that pierces resistances. With the
	/// Wrangler's level, as with the Wrangler, a wrench also repairs and refills it
	/// a third as much, and it looks for no targets of its own, its search
	/// drooping it as it droops a disabled sentry. Its think takes the shield away
	/// once its fade time has passed (see [`Self::set_shield_fade_time`]), which
	/// the Wrangler moves ahead while it aims the sentry.
	///
	/// Fails with [`BuildingError::InvalidShield`] for a level outside 0 to 2.
	#[doc(alias("m_nShieldLevel", "SHIELD_NORMAL"))]
	pub fn set_shield_level(self, level: c_int) -> Result<(), BuildingError> {
		if !(0..=2).contains(&level) {
			return Err(BuildingError::InvalidShield(level));
		}

		if self.0.entity.is_marked_for_deletion() {
			return Err(BuildingError::MarkedForDeletion);
		}

		let engine = self.0.server.valve_engine()?;

		// SAFETY: The game stores the shield level as a networked unsigned `int`,
		// which it compares with its three levels, and writes and networks the
		// same way; 0 to 2 are those levels.
		unsafe {
			self.0
				.net_prop(c"m_nShieldLevel")?
				.set(engine, self.0.entity, level)
		}?;

		Ok(())
	}

	/// The most shells the sentry takes on (`m_iMaxAmmoShells`), which its spawn
	/// and upgrades set by its level (see [`Self::max_shells`]), scaled by its
	/// builder's `mvm_sentry_ammo` attributes. A wrench's resupply spends metal
	/// on shells up to this, and a sentry that finishes building or upgrading,
	/// other than one redeployed, is filled to it.
	#[doc(alias("m_iMaxAmmoShells"))]
	pub fn shell_capacity(self) -> c_int {
		// SAFETY: `new` found `CObjectSentrygun` in the building's datamaps, so the
		// entity is one, laid out as the generated class says; the member's network
		// variable holds a `c_int` first.
		unsafe {
			self.field::<c_int>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_iMaxAmmoShells
			))
			.read_unaligned()
		}
	}

	/// The shells the sentry holds (`m_iAmmoShells`).
	#[doc(alias("m_iAmmoShells"))]
	pub fn shells(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iAmmoShells")
	}

	/// When the sentry's shield fades (`m_flShieldFadeTime`), in server time:
	/// once it has passed, the sentry's think takes the shield away and levels
	/// its aim. The Wrangler moves it 3 seconds ahead while it aims the sentry
	/// (`WRANGLER_DISABLE_TIME`).
	#[doc(alias("m_flShieldFadeTime"))]
	pub fn shield_fade_time(self) -> f32 {
		// SAFETY: The member is an `f32` of the generated class.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(
				sys::CObjectSentrygun,
				m_flShieldFadeTime
			))
			.read_unaligned()
		}
	}

	/// The shield the Wrangler gives the sentry while it aims it
	/// (`m_nShieldLevel`), which reduces the damage it takes: 0 without one.
	#[doc(alias("m_nShieldLevel", "GetShieldLevel"))]
	pub fn shield_level(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_nShieldLevel")
	}

	/// What the sentry is doing (`m_iState`).
	#[doc(alias("m_iState"))]
	pub fn state(self) -> Result<SentryState, BuildingError> {
		let raw = self.0.int(c"m_iState")?;

		SentryState::from_raw(raw).ok_or(BuildingError::UnknownState(raw))
	}

	/// How fast the sentry turns its guns side to side (`m_flTurnRate`), in
	/// degrees a second. `CObjectSentrygun::MoveTurret` works from its base
	/// rate, [`Self::base_turn_rate`], 100 times that while its builder aims it
	/// with the Wrangler, and then 1.35 times that for a mini-sentry, kept whole.
	/// Each think while its guns are more than 30 degrees off where they turn
	/// toward, it speeds the rate up by 3 times that base while it attacks, if
	/// slower than 30 times the base, and by the base while it searches, if
	/// slower than 10 times it; as it searches within those 30 degrees, it slows
	/// the rate down by the base if faster than 5 times it; and it sets the rate
	/// to 5 times the base after a think its guns did not move, or that left the
	/// rate 0 or less, as it is before they first turn. It is kept as the sentry
	/// turns from one enemy to the next.
	#[doc(alias("m_flTurnRate", "MoveTurret"))]
	pub fn turn_rate(self) -> f32 {
		// SAFETY: The member is an `f32` of the generated class.
		unsafe {
			self.field::<f32>(core::mem::offset_of!(sys::CObjectSentrygun, m_flTurnRate))
				.read_unaligned()
		}
	}
}

/// What a sentry is doing (`m_iState`), as TF2 numbers it
/// (`SENTRY_STATE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SentryState {
	/// Firing at its enemy.
	#[doc(alias("SENTRY_STATE_ATTACKING"))]
	Attacking,

	/// Being built, carried, or disabled.
	#[doc(alias("SENTRY_STATE_INACTIVE"))]
	Inactive,

	/// Turning, looking for an enemy.
	#[doc(alias("SENTRY_STATE_SEARCHING"))]
	Searching,

	/// Playing its upgrade animation.
	#[doc(alias("SENTRY_STATE_UPGRADING"))]
	Upgrading,
}

impl SentryState {
	/// The state TF2 numbers `raw`, or `None` if it numbers none so.
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		Some(match raw {
			raw::SENTRY_STATE_INACTIVE => Self::Inactive,
			raw::SENTRY_STATE_SEARCHING => Self::Searching,
			raw::SENTRY_STATE_ATTACKING => Self::Attacking,
			raw::SENTRY_STATE_UPGRADING => Self::Upgrading,
			_ => return None,
		})
	}

	/// TF2's number for the state.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Inactive => raw::SENTRY_STATE_INACTIVE,
			Self::Searching => raw::SENTRY_STATE_SEARCHING,
			Self::Attacking => raw::SENTRY_STATE_ATTACKING,
			Self::Upgrading => raw::SENTRY_STATE_UPGRADING,
		}
	}
}

/// How solid a building is to players' movement, as the `SolidToPlayer` key
/// value and input number it (`OBJSOLIDTYPE`). Every building blocks the
/// other team's players.
#[doc(alias("OBJSOLIDTYPE", "SolidToPlayer"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SolidToPlayers {
	/// As solid as the `SolidToPlayerMovement` of the building's kind in
	/// `scripts/objects.txt` makes it, or as [`Self::No`] if that is 0 or
	/// missing.
	#[doc(alias("SOLID_TO_PLAYER_USE_DEFAULT"))]
	Default,

	/// Its own team's players pass through it, pushed away from its center
	/// ([`TfCollisionGroup::Object`](super::collision::TfCollisionGroup::Object)).
	#[doc(alias("SOLID_TO_PLAYER_NO"))]
	No,

	/// Blocks every player
	/// ([`TfCollisionGroup::ObjectSolidToPlayerMovement`](super::collision::TfCollisionGroup::ObjectSolidToPlayerMovement)).
	#[doc(alias("SOLID_TO_PLAYER_YES"))]
	Yes,
}

impl SolidToPlayers {
	/// TF2's number for the solidity.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Default => raw::SOLID_TO_PLAYER_USE_DEFAULT,
			Self::Yes => raw::SOLID_TO_PLAYER_YES,
			Self::No => raw::SOLID_TO_PLAYER_NO,
		}
	}
}

/// A teleporter entrance or exit.
#[doc(alias("CObjectTeleporter"))]
#[derive(Debug, Clone, Copy)]
pub struct Teleporter<'s>(Building<'s>);

impl<'s> Teleporter<'s> {
	/// Wraps a teleporter, or fails with [`BuildingError::NotKind`] unless
	/// `building`'s datamaps include `CObjectTeleporter`.
	pub fn new(building: Building<'s>) -> Result<Self, BuildingError> {
		if !building.entity.has_data_map_class(c"CObjectTeleporter") {
			return Err(BuildingError::NotKind(BuildingKind::Teleporter));
		}

		Ok(Self(building))
	}

	/// The teleporter as a building.
	pub const fn building(self) -> Building<'s> {
		self.0
	}

	/// Which end the teleporter is (`m_iObjectMode`).
	#[doc(alias("m_iObjectMode", "IsEntrance", "IsExit"))]
	pub fn end(self) -> Result<TeleporterEnd, BuildingError> {
		Ok(match self.0.mode()? {
			raw::MODE_TELEPORTER_ENTRANCE => TeleporterEnd::Entrance,
			_ => TeleporterEnd::Exit,
		})
	}

	/// How long the teleporter's current recharge lasts, in seconds
	/// (`m_flCurrentRechargeDuration`), which its level decides.
	#[doc(alias("m_flCurrentRechargeDuration"))]
	pub fn recharge_duration(self) -> Result<f32, BuildingError> {
		self.0.get(c"m_flCurrentRechargeDuration")
	}

	/// The game time at which the teleporter is recharged
	/// (`m_flRechargeTime`), or a past one if it is.
	#[doc(alias("m_flRechargeTime"))]
	pub fn recharge_time(self) -> Result<f32, BuildingError> {
		self.0.get(c"m_flRechargeTime")
	}

	/// What the teleporter is doing (`m_iState`).
	#[doc(alias("m_iState"))]
	pub fn state(self) -> Result<TeleporterState, BuildingError> {
		let raw = self.0.int(c"m_iState")?;

		TeleporterState::from_raw(raw).ok_or(BuildingError::UnknownState(raw))
	}

	/// The players the teleporter teleported (`m_iTimesUsed`).
	#[doc(alias("m_iTimesUsed"))]
	pub fn times_used(self) -> Result<c_int, BuildingError> {
		self.0.int(c"m_iTimesUsed")
	}

	/// The yaw, in degrees, from an entrance towards its exit
	/// (`m_flYawToExit`), at which it draws its direction arrow.
	#[doc(alias("m_flYawToExit"))]
	pub fn yaw_to_exit(self) -> Result<f32, BuildingError> {
		self.0.get(c"m_flYawToExit")
	}
}

/// Which end of a teleporter a teleporter is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TeleporterEnd {
	/// The entrance, which teleports players away.
	#[doc(alias("MODE_TELEPORTER_ENTRANCE", "TTYPE_ENTRANCE"))]
	Entrance,

	/// The exit, at which players arrive.
	#[doc(alias("MODE_TELEPORTER_EXIT", "TTYPE_EXIT"))]
	Exit,
}

/// What a teleporter is doing (`m_iState`), as TF2 numbers it
/// (`TELEPORTER_STATE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TeleporterState {
	/// Being built.
	#[doc(alias("TELEPORTER_STATE_BUILDING"))]
	Building,

	/// Built, without its other end.
	#[doc(alias("TELEPORTER_STATE_IDLE"))]
	Idle,

	/// Built with its other end, and charged.
	#[doc(alias("TELEPORTER_STATE_READY"))]
	Ready,

	/// An exit about to receive a player.
	#[doc(alias("TELEPORTER_STATE_RECEIVING"))]
	Receiving,

	/// An exit releasing the player it received.
	#[doc(alias("TELEPORTER_STATE_RECEIVING_RELEASE"))]
	ReceivingRelease,

	/// Recharging after a teleport.
	#[doc(alias("TELEPORTER_STATE_RECHARGING"))]
	Recharging,

	/// An entrance teleporting a player away.
	#[doc(alias("TELEPORTER_STATE_SENDING"))]
	Sending,

	/// Playing its upgrade animation.
	#[doc(alias("TELEPORTER_STATE_UPGRADING"))]
	Upgrading,
}

impl TeleporterState {
	/// The state TF2 numbers `raw`, or `None` if it numbers none so.
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		Some(match raw {
			raw::TELEPORTER_STATE_BUILDING => Self::Building,
			raw::TELEPORTER_STATE_IDLE => Self::Idle,
			raw::TELEPORTER_STATE_READY => Self::Ready,
			raw::TELEPORTER_STATE_SENDING => Self::Sending,
			raw::TELEPORTER_STATE_RECEIVING => Self::Receiving,
			raw::TELEPORTER_STATE_RECEIVING_RELEASE => Self::ReceivingRelease,
			raw::TELEPORTER_STATE_RECHARGING => Self::Recharging,
			raw::TELEPORTER_STATE_UPGRADING => Self::Upgrading,
			_ => return None,
		})
	}

	/// TF2's number for the state.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Building => raw::TELEPORTER_STATE_BUILDING,
			Self::Idle => raw::TELEPORTER_STATE_IDLE,
			Self::Ready => raw::TELEPORTER_STATE_READY,
			Self::Sending => raw::TELEPORTER_STATE_SENDING,
			Self::Receiving => raw::TELEPORTER_STATE_RECEIVING,
			Self::ReceivingRelease => raw::TELEPORTER_STATE_RECEIVING_RELEASE,
			Self::Recharging => raw::TELEPORTER_STATE_RECHARGING,
			Self::Upgrading => raw::TELEPORTER_STATE_UPGRADING,
		}
	}
}

/// Finds the primary vtable of every building class in the game server
/// module, before any hook is installed, from the classes' run-time type
/// information. Missing or ambiguous information is an error: no class is
/// left out. Call once, such as while loading: it snapshots the whole module,
/// and reads it a few times, however many classes there are.
/// [`BuildingVtables::find`] finds them in a snapshot other searches share.
///
/// The search only checks that each vtable holds code at the last slot of
/// `CBaseObject`'s vtable, which every building class has.
pub fn building_vtables(server: Server<'_>) -> Result<BuildingVtables<'_>, BuildingVtableError> {
	let targets = ClassTargets::load(server).map_err(vtable_error)?;

	BuildingVtables::find(&targets)
}

/// A number as a key value.
fn number(number: c_int) -> CString {
	CString::new(number.to_string()).expect("numbers have no NUL")
}

/// The error of a search for the building classes, which can only miss
/// [`BuildingClass::ALL`]'s.
fn vtable_error(error: ClassTargetError) -> BuildingVtableError {
	match error {
		ClassTargetError::Image(error) => BuildingVtableError::Image(error),
		ClassTargetError::InvalidImage => BuildingVtableError::InvalidImage,

		ClassTargetError::NotFound(name) => BuildingVtableError::NotFound(
			BuildingClass::ALL
				.into_iter()
				.find(|class| class.name() == name)
				.expect("the SDK's object classes are the building classes"),
		),

		ClassTargetError::WrongGame => BuildingVtableError::WrongGame,
	}
}
