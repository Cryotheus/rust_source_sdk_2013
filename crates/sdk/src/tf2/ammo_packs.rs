//! The ammo packs TF2 drops (`tf_ammo_pack`, `CTFAmmoPack`): by a player as
//! they die, or by a building as it falls apart.
//!
//! On a Halloween map, a death's pack is sometimes a pumpkin that grants
//! critical hits, and at Christmas a gift: the game picks the pack's
//! [kind](AmmoPackKind) as it drops it, giving it the holiday's model and
//! flying it by gravity instead of physics. [`AmmoPack::set_kind`] changes
//! only the kind, which decides what a pickup grants beside the ammo.
//!
//! A pack keeps the ammo it grants by type ([`AmmoPack::ammo`]): a death's
//! pack a share of the victim's weapons' and metal, a building's gib the metal
//! the building's parts drop ([`AmmoPack::is_building_gib`]). Unless a plugin
//! cancels it, the game removes a pack 30 seconds after it was dropped
//! ([`AmmoPack::creation_time`]).

use crate::datatables::{NetProp, NetPropError};
use crate::entities::Entity;
use crate::tf2::ammo::AmmoType;
use crate::{Game, InterfaceError, Server};
use sdk_raw::tf2::ammo_packs as raw;
use std::ffi::{CStr, c_int};

const AMMO_PACK: &CStr = c"CTFAmmoPack";

/// A dropped ammo pack (`CTFAmmoPack`, `tf_ammo_pack`).
#[derive(Debug, Clone, Copy)]
pub struct AmmoPack<'s> {
	entity: Entity<'s>,

	/// The pack's networked initial velocity, which its kind precedes.
	initial_velocity: NetProp<'s>,
}

impl<'s> AmmoPack<'s> {
	/// Wraps a dropped ammo pack. Fails with [`AmmoPackError::WrongGame`]
	/// unless the server runs TF2, and with [`AmmoPackError::NotAmmoPack`]
	/// unless `entity`'s data descriptions include `CTFAmmoPack`'s, as they do
	/// still once a plugin renamed its class.
	pub fn new(server: Server<'s>, entity: Entity<'s>) -> Result<Self, AmmoPackError> {
		if server.game() != Game::TeamFortress2 {
			return Err(AmmoPackError::WrongGame);
		}

		if !entity.has_data_map_class(AMMO_PACK) {
			return Err(AmmoPackError::NotAmmoPack);
		}

		let initial_velocity = server
			.server_game_dll()?
			.entity_net_prop(entity, c"m_vecInitialVelocity")?;

		if initial_velocity.offset() < raw::OBJ_GIB_BEFORE_INITIAL_VELOCITY {
			return Err(AmmoPackError::NotAmmoPack);
		}

		Ok(Self {
			entity,
			initial_velocity,
		})
	}

	/// The ammo of `ammo_type` the pack grants as it is picked up
	/// (`m_iAmmo`): metal for [`AmmoType::Metal`]. A pickup gives each
	/// player as much of it as they have room for, and ignores what the
	/// pack keeps of types their class has no use for.
	#[doc(alias("m_iAmmo"))]
	pub fn ammo(self, ammo_type: AmmoType) -> c_int {
		// SAFETY: As for `set_ammo`, only reading.
		unsafe { self.ammo_ptr(ammo_type).read_unaligned() }
	}

	fn ammo_ptr(self, ammo_type: AmmoType) -> *mut c_int {
		// UNWRAP: An ammo type's index is from 1 to 6, within the 7 types.
		let index = usize::try_from(ammo_type.to_raw()).unwrap();

		self.field(raw::AMMO_BEFORE_INITIAL_VELOCITY)
			.cast::<c_int>()
			.wrapping_add(index)
	}

	/// The game time the pack was dropped at (`m_flCreationTime`).
	#[doc(alias("m_flCreationTime"))]
	pub fn creation_time(self) -> f32 {
		// SAFETY: The pack is a live `CTFAmmoPack` during `'s` on the main
		// thread, whose class declares its creation time 20 bytes before its
		// networked initial velocity, as `new` checked lies within it.
		unsafe {
			self.field(raw::CREATION_TIME_BEFORE_INITIAL_VELOCITY)
				.cast::<f32>()
				.read_unaligned()
		}
	}

	/// The pack's entity.
	pub fn entity(self) -> Entity<'s> {
		self.entity
	}

	/// The field `before` bytes before the pack's networked initial velocity.
	fn field(self, before: usize) -> *mut u8 {
		// SAFETY: `new` checked the offset is past every field's, inside the
		// pack.
		unsafe {
			self.entity
				.as_ptr()
				.cast::<u8>()
				.add(self.initial_velocity.offset() - before)
		}
	}

	/// Whether a building dropped the pack as it fell apart (`m_bObjGib`),
	/// which then grants only metal, and players pick up even while its
	/// building's builder could not.
	#[doc(alias("m_bObjGib"))]
	pub fn is_building_gib(self) -> bool {
		// SAFETY: The pack is a live `CTFAmmoPack` during `'s` on the main
		// thread, whose class declares this `bool` 52 bytes before its
		// networked initial velocity, as `new` checked lies within it.
		unsafe { self.field(raw::OBJ_GIB_BEFORE_INITIAL_VELOCITY).read() != 0 }
	}

	/// What the pack grants beside its ammo (`m_PackType`). Fails with
	/// [`AmmoPackError::UnknownKind`] if the field holds a number the game
	/// does not use, as it would if the game's layout changed.
	#[doc(alias("m_PackType"))]
	pub fn kind(self) -> Result<AmmoPackKind, AmmoPackError> {
		let raw = self.read_kind();

		AmmoPackKind::from_raw(raw).ok_or(AmmoPackError::UnknownKind(raw))
	}

	fn kind_ptr(self) -> *mut c_int {
		self.field(raw::PACK_TYPE_BEFORE_INITIAL_VELOCITY)
			.cast::<c_int>()
	}

	fn read_kind(self) -> c_int {
		// SAFETY: As for `set_kind`, only reading.
		unsafe { self.kind_ptr().read_unaligned() }
	}

	/// Sets the ammo of `ammo_type` the pack grants as it is picked up
	/// (`m_iAmmo`), which clients never see. The game reads it only as the
	/// pack is touched.
	#[doc(alias("m_iAmmo"))]
	pub fn set_ammo(self, ammo_type: AmmoType, count: c_int) {
		// SAFETY: The pack is a live `CTFAmmoPack` during `'s` on the main
		// thread, whose class declares an `int` for each of the 7 ammo types
		// 48 bytes before its networked initial velocity, as `new` checked
		// lies within it, and any count is valid.
		unsafe { self.ammo_ptr(ammo_type).write_unaligned(count) }
	}

	/// Sets what the pack grants beside its ammo (`m_PackType`), which clients
	/// never see. The model, the sound and the flight the game gave a holiday
	/// pack stay. Fails as [`Self::kind`] does, before writing anything.
	#[doc(alias("m_PackType"))]
	pub fn set_kind(self, kind: AmmoPackKind) -> Result<(), AmmoPackError> {
		self.kind()?;

		// SAFETY: The pack is a live `CTFAmmoPack` during `'s` on the main
		// thread, whose class declares its 4-byte kind right before the
		// networked initial velocity, and that kind held a known value.
		unsafe { self.kind_ptr().write_unaligned(kind.to_raw()) };
		Ok(())
	}
}

/// Why an [`AmmoPack`] operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AmmoPackError {
	/// A required engine interface is unavailable.
	#[error(transparent)]
	Interface(#[from] InterfaceError),

	/// The pack's networked variables could not be found.
	#[error(transparent)]
	NetProp(#[from] NetPropError),

	/// The entity is not a dropped ammo pack.
	#[error("the entity is not a dropped ammo pack")]
	NotAmmoPack,

	/// The pack's kind holds a number the game does not use.
	#[error("the ammo pack's kind reads {0}, which TF2 does not use")]
	UnknownKind(c_int),

	/// The server does not run Team Fortress 2.
	#[error("ammo pack operations require Team Fortress 2")]
	WrongGame,
}

/// What an [`AmmoPack`] grants beside its ammo (`AmmoPackType_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias("AmmoPackType_t", "m_PackType"))]
pub enum AmmoPackKind {
	/// Ammo only (`AP_NORMAL`).
	Normal,

	/// A pumpkin (`AP_HALLOWEEN`): the first player to pick it up is also
	/// critically boosted for a few seconds (`TF_COND_CRITBOOSTED_PUMPKIN`).
	/// It turns [`Normal`](Self::Normal) once picked up.
	Halloween,

	/// A gift (`AP_CHRISTMAS`), which also counts toward an achievement. It
	/// turns [`Normal`](Self::Normal) once picked up.
	Christmas,
}

impl AmmoPackKind {
	/// The kind of `raw`, or `None` for a number the game does not use.
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		match raw {
			raw::AP_NORMAL => Some(Self::Normal),
			raw::AP_HALLOWEEN => Some(Self::Halloween),
			raw::AP_CHRISTMAS => Some(Self::Christmas),
			_ => None,
		}
	}

	/// The game's number for the kind.
	pub const fn to_raw(self) -> c_int {
		match self {
			Self::Normal => raw::AP_NORMAL,
			Self::Halloween => raw::AP_HALLOWEEN,
			Self::Christmas => raw::AP_CHRISTMAS,
		}
	}
}
