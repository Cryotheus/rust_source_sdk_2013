//! `ITempEntsSystem`, the game's temporary entities: effects sent to clients
//! once, which no entity on the server keeps, such as particle effects.
//!
//! [`TempEntities::dispatch_particle_effect`] plays a particle system on an
//! entity, as the game's `DispatchParticleEffect` does,
//! [`TempEntities::dispatch_particle_effect_at`] plays one at a point, and
//! [`TempEntities::stop_particle_effects`] stops them, as its
//! `StopParticleEffects` does.

pub mod sparks;

#[cfg(test)]
#[path = "../../tests/interfaces/temp_entities.rs"]
mod tests;

use crate::NotThreadSafe;
use crate::edicts::Edict;
use crate::entities::Entity;
use crate::math::QAngle;
use crate::math::Vector;
use crate::players::ABSOLUTE_PLAYER_LIMIT;
use crate::user_messages::Recipients;

use sdk_raw::interfaces::temp_entities::{
	EffectData, MAX_PARTICLE_SYSTEMS, PARTICLE_DISPATCH_FROM_ENTITY,
	PARTICLE_DISPATCH_RESET_PARTICLES, PARTICLE_EFFECT, PARTICLE_EFFECT_STOP, PATTACH_ABSORIGIN,
	PATTACH_ABSORIGIN_FOLLOW, PATTACH_POINT, PATTACH_POINT_FOLLOW, PATTACH_ROOTBONE_FOLLOW,
};

use sdk_raw::vcall;
use std::ffi::{CStr, c_int};
use std::marker::PhantomData;
use std::ops::RangeInclusive;
use std::ptr::NonNull;

/// The model attachments clients receive a particle effect's attachment as:
/// the index is sent in five signed bits, and 0 names no attachment.
const ATTACHMENTS: RangeInclusive<u8> = 1..=15;

/// Where a particle effect played on an entity starts, and whether it moves
/// with the entity (`ParticleAttachment_t`).
#[doc(alias("ParticleAttachment_t"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleAttachment {
	/// At the entity's origin, where it stays (`PATTACH_ABSORIGIN`).
	#[doc(alias("PATTACH_ABSORIGIN"))]
	Origin,

	/// At the entity's origin, following it (`PATTACH_ABSORIGIN_FOLLOW`).
	#[doc(alias("PATTACH_ABSORIGIN_FOLLOW"))]
	OriginFollow,

	/// At the model attachment with the index, from 1 to 15, where it stays
	/// (`PATTACH_POINT`). Attachments are numbered from 1 in the order the
	/// model declares them.
	#[doc(alias("PATTACH_POINT"))]
	Point(u8),

	/// At the model attachment with the index, from 1 to 15, following it
	/// (`PATTACH_POINT_FOLLOW`).
	#[doc(alias("PATTACH_POINT_FOLLOW"))]
	PointFollow(u8),

	/// At the root bone of the entity's model, following it
	/// (`PATTACH_ROOTBONE_FOLLOW`).
	#[doc(alias("PATTACH_ROOTBONE_FOLLOW"))]
	RootBoneFollow,
}

impl ParticleAttachment {
	/// The `PATTACH_*` value clients receive, and the attachment, if any.
	const fn to_raw(self) -> (c_int, Option<u8>) {
		match self {
			Self::Origin => (PATTACH_ABSORIGIN, None),
			Self::OriginFollow => (PATTACH_ABSORIGIN_FOLLOW, None),
			Self::Point(point) => (PATTACH_POINT, Some(point)),
			Self::PointFollow(point) => (PATTACH_POINT_FOLLOW, Some(point)),
			Self::RootBoneFollow => (PATTACH_ROOTBONE_FOLLOW, None),
		}
	}
}

/// A particle system played on an entity, which
/// [`TempEntities::dispatch_particle_effect`] sends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleEffect<'a> {
	/// The particle system, by its index in the
	/// [`PARTICLE_EFFECT_NAMES`](crate::interfaces::network_string_tables::PARTICLE_EFFECT_NAMES)
	/// table, which
	/// [`NetworkStringTables::particle_system_index`](crate::interfaces::NetworkStringTables::particle_system_index)
	/// finds.
	pub system: usize,

	/// The entity it plays on, which must be networked.
	pub entity: Entity<'a>,

	/// Where on the entity it starts.
	pub attachment: ParticleAttachment,

	/// Whether the entity's other particle effects stop emitting first
	/// (`PARTICLE_DISPATCH_RESET_PARTICLES`).
	pub reset: bool,

	/// The value of the effect's second control point, which clients set
	/// after creating it (`m_bControlPoint1`, `m_ControlPoint1.m_vecOffset`),
	/// or `None` to leave it to the particle system. Some systems read it as
	/// data rather than a place, such as TF2's `speech_mediccall`, which takes
	/// the caller's fraction of their health in each component, as the
	/// game's clients set it.
	pub control_point_1: Option<Vector>,
}

impl<'a> ParticleEffect<'a> {
	/// The particle system on `entity`, starting at its origin and following
	/// it, as the game plays effects that cover a body, such as TF2's ash.
	pub const fn new(system: usize, entity: Entity<'a>) -> Self {
		Self {
			system,
			entity,
			attachment: ParticleAttachment::OriginFollow,
			reset: false,
			control_point_1: None,
		}
	}
}

/// Why a particle effect could not be dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ParticleEffectError {
	/// The attachment's index is outside 1 to 15, the indices clients
	/// receive.
	#[error("model attachment {0} is outside the 1 to 15 clients receive")]
	Attachment(u8),

	/// The entity has no edict, so no client knows it.
	#[error("the entity is not networked, so no client knows it")]
	NotNetworked,

	/// The particle system's index is beyond the table's 8192 systems, the
	/// indices clients receive.
	#[error("particle system {0} is beyond the 8192 clients receive")]
	SystemOutOfRange(usize),
}

/// The game's temporary entities (`ITempEntsSystem`), from
/// [`ServerTools::temp_entities`](crate::interfaces::ServerTools::temp_entities).
#[doc(alias("ITempEntsSystem"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TempEntities<'s> {
	raw: NonNull<sys::ITempEntsSystem>,
	_scope: PhantomData<&'s ()>,
	_not_thread_safe: NotThreadSafe,
}

impl<'s> TempEntities<'s> {
	/// Wraps the game's temporary entity system.
	///
	/// # Safety
	///
	/// `raw` must be the game's live `ITempEntsSystem`, alive for `'s`, and
	/// every call must happen on the server's main thread.
	pub(crate) const unsafe fn from_raw(raw: NonNull<sys::ITempEntsSystem>) -> Self {
		Self {
			raw,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		}
	}

	/// Returns the interface pointer, for calls this crate does not wrap.
	pub const fn as_ptr(self) -> *mut sys::ITempEntsSystem {
		self.raw.as_ptr()
	}

	/// Dispatches the client effect `name` with `data` to `recipients`, from
	/// `data`'s origin, with the game's prediction filtering turned off.
	fn dispatch_effect(self, recipients: &Recipients, name: &CStr, data: &EffectData) {
		let filter = recipients.filter();
		let this = self.as_ptr();

		// SAFETY: The temporary entity system is the game's live static, its
		// primary vtable laid out as the generated one, and its prediction
		// state is that of its base, `IPredictionSystem`, which only the main
		// thread touches. Pushing that state makes `SuppressTE` skip its cast
		// of the filter to the game's `CRecipientFilter`, which the Rust filter
		// is not, as `CDisablePredictionFiltering` does, and the pop restores
		// it. `Server::new` binds any code the call reaches, such as other
		// plugins' temporary entity hooks, to free entities only through
		// deferred deletion. The game reads the filter, origin, name, and data
		// during the call, and all of them outlive it.
		unsafe {
			let pushed = &raw mut (*this)._base.m_nStatusPushed;

			pushed.write(pushed.read() + 1);

			vcall!(this as sys::ITempEntsSystem__bindgen_vtable => ITempEntsSystem_DispatchEffect(
				filter.as_raw(),
				0.0,
				&raw const data.origin,
				name.as_ptr(),
				data.as_raw(),
			));

			pushed.write(pushed.read() - 1);
		}
	}

	/// Plays a particle system on an entity for `recipients`, as the game's
	/// `DispatchParticleEffect` does, through the `ParticleEffect` effect.
	///
	/// Each client creates the effect on its own copy of the entity, so an
	/// effect that follows the entity, or spreads over its model's hitboxes,
	/// as TF2's `drg_fiery_death` does, plays on the entity as it would on the
	/// client's own. A client for which the entity is dormant, such as one
	/// outside its PVS, ignores the effect, and a client that connects later
	/// never receives it. The game sends effects that follow their entity to
	/// every client (`CBroadcastRecipientFilter`), and others to the clients
	/// that can hear the entity's origin (`CPASFilter`).
	///
	/// While the game runs a player's command, it leaves that player out of
	/// its effects, since their client predicts them. A plugin's effects are
	/// not predicted, and the game's filtering only works on its own recipient
	/// filters, so the dispatch turns it off for itself, as the game's
	/// `CDisablePredictionFiltering` does, and every recipient receives the
	/// effect.
	///
	/// The particle system must be one the level precached, whose index
	/// [`NetworkStringTables::particle_system_index`] finds; clients play
	/// nothing for an index the table does not hold. Fails if the entity has
	/// no edict, or an index is out of the range clients receive. Once the
	/// effect passes, an empty `recipients` returns `Ok` without dispatching
	/// it.
	///
	/// [`NetworkStringTables::particle_system_index`]: crate::interfaces::NetworkStringTables::particle_system_index
	#[doc(alias("DispatchParticleEffect", "DispatchEffect"))]
	pub fn dispatch_particle_effect(
		self,
		recipients: &Recipients,
		effect: &ParticleEffect<'_>,
	) -> Result<(), ParticleEffectError> {
		let ParticleEffect {
			system,
			entity,
			attachment,
			reset,
			control_point_1,
		} = *effect;

		let hit_box = system_index(system)?;
		let edict = entity.edict().ok_or(ParticleEffectError::NotNetworked)?;
		let (attach_type, point) = attachment.to_raw();

		if let Some(point) = point
			&& !ATTACHMENTS.contains(&point)
		{
			return Err(ParticleEffectError::Attachment(point));
		}

		if recipients.is_empty() {
			return Ok(());
		}

		let mut data = EffectData::new();

		data.origin = entity.position().map_or(data.origin, sys::Vector::from);
		data.flags = PARTICLE_DISPATCH_FROM_ENTITY;
		data.entity_index = edict.index();
		data.attachment_index = c_int::from(point.unwrap_or(0));
		data.damage_type = attach_type;
		data.hit_box = hit_box;

		if reset {
			data.flags |= PARTICLE_DISPATCH_RESET_PARTICLES;
		}

		if let Some(value) = control_point_1 {
			data.control_point_1 = true;
			data.control_point_1_offset = value.into();
		}

		self.dispatch_effect(recipients, PARTICLE_EFFECT, &data);
		Ok(())
	}

	/// Plays the particle system with index `system` at `origin` for
	/// `recipients`, on no entity, as the game's `DispatchParticleEffect` does
	/// with a point, through the `ParticleEffect` effect.
	///
	/// Each client plays it where it is, unrotated, whatever becomes of the
	/// entities there. An effect played on an entity is lost with it, as when
	/// the game removes the entity in the same frame, or when the entity is
	/// dormant for the client; one played at a point is not. The game sends
	/// such effects to the clients that can hear `origin` (`CPASFilter`).
	///
	/// As with [`Self::dispatch_particle_effect`], prediction filtering is
	/// turned off for the dispatch, the particle system must be one the level
	/// precached, and an index out of the range clients receive fails. Once
	/// the effect passes, an empty `recipients` returns `Ok` without
	/// dispatching it.
	#[doc(alias("DispatchParticleEffect", "DispatchEffect"))]
	pub fn dispatch_particle_effect_at(
		self,
		recipients: &Recipients,
		system: usize,
		origin: Vector,
	) -> Result<(), ParticleEffectError> {
		let hit_box = system_index(system)?;

		if recipients.is_empty() {
			return Ok(());
		}

		let mut data = EffectData::new();

		data.origin = origin.into();
		data.hit_box = hit_box;

		self.dispatch_effect(recipients, PARTICLE_EFFECT, &data);
		Ok(())
	}

	/// Plays the particle system with index `system` from `from` to `to` for
	/// `recipients`, on no entity, as the game's `DispatchParticleEffect` does
	/// with two points, through the `ParticleEffect` effect: each client plays
	/// it with its first control point at `from`, facing along the segment, and
	/// its second at `to`, as TF2's particle tracers, such as
	/// `bullet_tracer_raygun_red`, take their start and end
	/// (`ParticleTracerCallback`). A zero-length segment leaves the first point
	/// unrotated.
	///
	/// It is played as [`Self::dispatch_particle_effect_at`] plays one at a
	/// point: where it is, whatever becomes of the entities there, to the
	/// recipients given, with prediction filtering turned off for the dispatch.
	/// The particle system must be one the level precached, and an index out of
	/// the range clients receive fails. Once the effect passes, an empty
	/// `recipients` returns `Ok` without dispatching it.
	#[doc(alias("DispatchParticleEffect", "DispatchEffect", "ParticleTracer"))]
	pub fn dispatch_particle_effect_between(
		self,
		recipients: &Recipients,
		system: usize,
		from: Vector,
		to: Vector,
	) -> Result<(), ParticleEffectError> {
		let hit_box = system_index(system)?;

		if recipients.is_empty() {
			return Ok(());
		}

		let mut data = EffectData::new();
		let along = to.0 - from.0;

		// `VectorAngles`, as `ParticleTracerCallback` orients its tracers.
		if along.length_squared() > 0.0 {
			data.angles = QAngle {
				pitch: (-along.z).atan2(along.truncate().length()).to_degrees(),
				yaw: along.y.atan2(along.x).to_degrees(),
				roll: 0.0,
			}
			.into();
		}

		data.origin = from.into();
		data.start = to.into();
		data.hit_box = hit_box;

		self.dispatch_effect(recipients, PARTICLE_EFFECT, &data);
		Ok(())
	}

	/// Sends a player's spray at a world-space point on a brush, or on the
	/// world itself if `brush` is `None`. Pass the connected player's edict,
	/// as clients look up the logo by player index. The decal is client-side.
	/// Returns false for an empty filter, invalid index or a position outside
	/// the range of Source's coordinate encoding. Dispatch does not guarantee
	/// that clients have enabled sprays or downloaded this logo.
	#[doc(alias("PlayerDecal", "TE_PlayerDecal"))]
	pub fn player_decal(
		self,
		recipients: &Recipients,
		player: Edict<'_>,
		origin: Vector,
		brush: Option<Edict<'_>>,
	) -> bool {
		let player = player.index();
		if recipients.is_empty()
			|| !(1..=ABSOLUTE_PLAYER_LIMIT).contains(&player)
			|| !origin.is_finite()
			|| origin.abs().max_element() > (1 << crate::bitbuf::COORD_INTEGER_BITS) as f32
		{
			return false;
		}

		let entity = brush.map_or(0, Edict::index);
		let position = sys::Vector::from(origin);
		let filter = recipients.filter();
		let this = self.as_ptr();

		// SAFETY: As in dispatch_effect, the live system uses the generated
		// vtable, the filter and position outlive the synchronous call, and
		// pushing prediction state prevents a cast to CRecipientFilter.
		unsafe {
			let pushed = &raw mut (*this)._base.m_nStatusPushed;
			pushed.write(pushed.read() + 1);
			vcall!(this as sys::ITempEntsSystem__bindgen_vtable => ITempEntsSystem_PlayerDecal(
				filter.as_raw(), 0.0, &raw const position, player, entity,
			));
			pushed.write(pushed.read() - 1);
		}
		true
	}

	/// Stops every particle effect on an entity for `recipients`, as the
	/// game's `StopParticleEffects` does, through the `ParticleEffectStop`
	/// effect: each client stops its copy's effects emitting, and lets the
	/// particles already out fade.
	///
	/// A client stops them even while the entity is dormant for it, such as
	/// outside its PVS. The game sends it reliably to every client
	/// (`CReliableBroadcastRecipientFilter`); pass
	/// [`Recipients::reliable`] recipients for the same. Fails if the entity
	/// has no edict. An empty `recipients` returns `Ok` without dispatching
	/// it.
	#[doc(alias("StopParticleEffects"))]
	pub fn stop_particle_effects(
		self,
		recipients: &Recipients,
		entity: Entity<'_>,
	) -> Result<(), ParticleEffectError> {
		let edict = entity.edict().ok_or(ParticleEffectError::NotNetworked)?;

		if recipients.is_empty() {
			return Ok(());
		}

		let mut data = EffectData::new();

		data.entity_index = edict.index();
		self.dispatch_effect(recipients, PARTICLE_EFFECT_STOP, &data);
		Ok(())
	}
}

/// The index clients receive for the particle system with index `system`, in
/// the effect's hitbox (`m_nHitBox`), which fails beyond the
/// [`MAX_PARTICLE_SYSTEMS`] they receive.
fn system_index(system: usize) -> Result<c_int, ParticleEffectError> {
	c_int::try_from(system)
		.ok()
		.filter(|&system| system < MAX_PARTICLE_SYSTEMS)
		.ok_or(ParticleEffectError::SystemOutOfRange(system))
}
