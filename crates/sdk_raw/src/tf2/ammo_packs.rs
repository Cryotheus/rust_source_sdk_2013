//! TF2's facts about the ammo packs players drop (`CTFAmmoPack`, from
//! `game/server/tf/tf_ammo_pack.h`): the kinds of packs (`AmmoPackType_t`),
//! and where a pack keeps its kind, its ammo, its creation time and whether a
//! building dropped it, none of which it networks.
//!
//! The generated bindings leave `CTFAmmoPack` opaque, so each place is given
//! as the bytes from it to the pack's networked initial velocity
//! (`m_vecInitialVelocity`), the last field the class declares:
//!
//! ```text
//! bool m_bObjGib;                 // 52 bytes before, padded to 4
//! int m_iAmmo[TF_AMMO_COUNT];     // 48
//! float m_flCreationTime;         // 20
//! float m_flAmmoRatio;            // 16
//! bool m_bEmptyPack;              // 12, four bools in 4 bytes
//! bool m_bHealthInstead;
//! bool m_bAllowOwnerPickup;
//! bool m_bNoPickup;
//! float m_flBonusScale;           // 8
//! AmmoPackType_t m_PackType;      // 4
//! CNetworkVector(m_vecInitialVelocity);
//! ```
//!
//! Every field from the ammo on is 4 bytes wide and 4-aligned, the bools
//! together, so both ABIs lay them out without padding.

use std::ffi::c_int;

/// The bytes from a pack's ammo (`m_iAmmo`), an `int` for each of the
/// `TF_AMMO_COUNT` ammo types, by the types' indices, to its networked
/// initial velocity.
pub const AMMO_BEFORE_INITIAL_VELOCITY: usize = 48;

/// `AP_CHRISTMAS`: a Christmas gift, which also counts toward a gift
/// achievement.
pub const AP_CHRISTMAS: c_int = 2;

/// `AP_HALLOWEEN`: a Halloween map's pumpkin, which also grants critical hits
/// for a few seconds to the first player to pick it up.
pub const AP_HALLOWEEN: c_int = 1;

/// `AP_NORMAL`: a pack that gives ammo, or health from a Heavy's lunchbox.
pub const AP_NORMAL: c_int = 0;

/// The bytes from a pack's creation time (`m_flCreationTime`), the game time
/// it was dropped at, to its networked initial velocity.
pub const CREATION_TIME_BEFORE_INITIAL_VELOCITY: usize = 20;

/// The bytes from whether a building dropped the pack as it fell apart
/// (`m_bObjGib`) to its networked initial velocity.
pub const OBJ_GIB_BEFORE_INITIAL_VELOCITY: usize = 52;

/// The bytes from a pack's kind (`m_PackType`), an `AmmoPackType_t`, to its
/// networked initial velocity (`m_vecInitialVelocity`), which `CTFAmmoPack`
/// declares right after the kind.
pub const PACK_TYPE_BEFORE_INITIAL_VELOCITY: usize = 4;
