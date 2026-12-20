//! TF2's item schema: what an item definition says of the items made from
//! it, read through the game's own lookup, `CEconItemSchema::GetItemDefinition`,
//! which [`ItemGeneration`] finds, and the qualities and levels items are made
//! with.
//!
//! # Layout
//!
//! A definition is read at the offsets of the generated
//! `CEconItemDefinition`, from the Source SDK 2013 headers. TF2's own build
//! can lay it out otherwise, and exports nothing to check the offsets
//! against, so [`ItemSchema::new`] checks them on definitions whose values
//! the shipped schema fixes: each must hold its own index, the Pet
//! Balloonicorn (738) must be filtered for Pyrovision, the first of the
//! Romevision items (30143) for Romevision, and the Football Helmet (49) for
//! none. A layout that passed is not checked again. One that failed is
//! checked again on the next call, so that a check that read wrong once,
//! as one may while the game swaps in a newer schema, does not fail every
//! later call.
//!
//! The definitions' names and item classes are checked apart, on the
//! definitions whose strings the shipped schema fixes: the Rocket Launcher
//! (18), the Football Helmet and the Pet Balloonicorn. Should their strings
//! read wrong, or the schema lack one of them, only
//! [`ItemDefinition::name`], [`ItemDefinition::item_class`] and
//! [`ItemSchema::definition_by_name`] fail. The definitions' classes,
//! loadout positions, quality, levels and holiday restriction are checked
//! apart in the same way, on the Rocket Launcher, the Football Helmet, the
//! Mildly Disturbing Halloween Mask (115) and the Pet Balloonicorn, and only
//! the methods reading them fail with them.
//!
//! Untranslated item-type tokens are checked independently on the Rocket
//! Launcher, Football Helmet and Pet Balloonicorn too. An unavailable or
//! incompatible field makes [`ItemDefinition::item_type_name`] fail without
//! disabling the other string readers.
//!
//! Equip-region and conflict masks are checked independently on the Rocket
//! Launcher, Football Helmet and Pet Balloonicorn. An unavailable or
//! incompatible layout makes [`ItemDefinition::equip_regions`] fail; it is
//! never interpreted as a definition with zero restrictions.
//!
//! [`ItemSchema::definitions`] walks the schema's sorted map of its
//! definitions, whose tree the bindings leave opaque, and checks it on each
//! walk: as [`sdk_raw::tf2::item_schema`] describes, and against the game's
//! own lookup, which must find the first, middle and last of the definitions
//! the walk finds.
//!
//! The schema the server runs can differ from the one it shipped with, as
//! the Game Coordinator can send a newer one, which TF2 applies at the next
//! level change. Should it lack a checked definition, or change its values,
//! [`ItemSchema::new`] fails too.

#[cfg(test)]
#[path = "../tests/tf2/item_schema.rs"]
mod tests;

use crate::key_values::KeyValues;
use crate::tf2::PlayerClass;
use crate::tf2::weapons::{ItemDefinitionIndex, ItemGenerationError};
use crate::{Game, NotThreadSafe, Server};
use sdk_raw::tf2::item_generation::ItemGeneration;
use sdk_raw::tf2::item_schema;
use std::borrow::Cow;
use std::ffi::{CStr, CString, c_char, c_int};
use std::marker::PhantomData;
use std::ops::RangeInclusive;
use std::ptr::NonNull;
use std::sync::OnceLock;

/// The most bytes of a definition [`ItemSchema::definition_words`] reads: the
/// distance between the game's definitions.
const WORDS_LIMIT: usize = 1024;

/// The definitions whose index, and a vision filter flag, the shipped schema
/// fixes, to check the layout with, with the flag. A definition without a flag
/// must have none.
const CHECKED: [(u16, VisionFilter); 3] = [
	(738, VisionFilter::PYRO),
	(30143, VisionFilter::ROME),
	(49, VisionFilter::empty()),
];

/// The definitions whose classes, loadout positions, quality, levels and
/// holiday restriction the shipped schema fixes, to check their layout with.
const CHECKED_DETAILS: [Details; 4] = [
	// The Rocket Launcher.
	Details {
		index: 18,
		class: Some(PlayerClass::Soldier),
		position: LoadoutPosition::Primary,
		quality: ItemQuality::Normal,
		levels: Some((1, 1)),
		holiday: None,
	},
	// The Football Helmet, whose `head` slot the game reads as `misc`.
	Details {
		index: 49,
		class: Some(PlayerClass::Heavy),
		position: LoadoutPosition::Misc,
		quality: ItemQuality::Unique,
		levels: None,
		holiday: None,
	},
	// The Mildly Disturbing Halloween Mask.
	Details {
		index: 115,
		class: None,
		position: LoadoutPosition::Misc,
		quality: ItemQuality::Unique,
		levels: Some((10, 10)),
		holiday: Some(c"halloween_or_fullmoon"),
	},
	// The Pet Balloonicorn.
	Details {
		index: 738,
		class: None,
		position: LoadoutPosition::Misc,
		quality: ItemQuality::Unique,
		levels: Some((20, 20)),
		holiday: None,
	},
];

/// Definitions whose untranslated item-type tokens the shipped schema fixes.
/// Checked independently so an incompatible token layout leaves existing name
/// and item-class readers available.
const CHECKED_ITEM_TYPES: [(u16, &CStr); 3] = [
	(18, c"#TF_Weapon_RocketLauncher"),
	(49, c"#TF_Wearable_Helmet"),
	(738, c"#TF_Wearable_Balloon"),
];

/// The definitions whose name and item class the shipped schema fixes, to
/// check the strings' layout with.
const CHECKED_STRINGS: [(u16, &CStr, &CStr); 3] = [
	(18, c"TF_WEAPON_ROCKETLAUNCHER", c"tf_weapon_rocketlauncher"),
	(49, c"Football Helmet", c"tf_wearable"),
	(738, c"Pet Balloonicorn", c"tf_wearable"),
];

/// The name the schema gives `class` where definitions name classes
/// (`GetClassUsabilityStrings`), such as the keys of `model_player_per_class`.
const fn class_usage(class: PlayerClass) -> &'static CStr {
	match class {
		PlayerClass::Scout => c"scout",
		PlayerClass::Sniper => c"sniper",
		PlayerClass::Soldier => c"soldier",
		PlayerClass::Demoman => c"demoman",
		PlayerClass::Medic => c"medic",
		PlayerClass::Heavy => c"heavy",
		PlayerClass::Pyro => c"pyro",
		PlayerClass::Spy => c"spy",
		PlayerClass::Engineer => c"engineer",
	}
}

/// Definitions whose model on a player of a class the shipped schema fixes, to
/// check the models' layout with: one model for every class, one by a base
/// name for each class, the Demoman's spelled `demo` as the game spells it.
const CHECKED_MODELS: [(u16, PlayerClass, &CStr); 3] = [
	(
		738,
		PlayerClass::Pyro,
		c"models/player/items/all_class/pet_balloonicorn.mdl",
	),
	(
		126,
		PlayerClass::Heavy,
		c"models/player/items/heavy/heavy_bill.mdl",
	),
	(
		126,
		PlayerClass::Demoman,
		c"models/player/items/demo/demo_bill.mdl",
	),
];

/// The item classes the game creates as another class for each player class
/// (`pszWpnEntTranslationList` in `tf_shareddefs.cpp`), each with its class
/// for the Scout, Sniper, Soldier, Demoman, Medic, Heavy, Pyro, Spy and
/// Engineer, in that order, or `None` for a player class it has none for.
#[doc(alias("pszWpnEntTranslationList"))]
const CLASS_ITEM_CLASSES: [(&CStr, [Option<&CStr>; 9]); 8] = [
	(
		c"tf_weapon_shotgun",
		[
			None,
			None,
			Some(c"tf_weapon_shotgun_soldier"),
			None,
			None,
			Some(c"tf_weapon_shotgun_hwg"),
			Some(c"tf_weapon_shotgun_pyro"),
			None,
			Some(c"tf_weapon_shotgun_primary"),
		],
	),
	(
		c"tf_weapon_pistol",
		[
			Some(c"tf_weapon_pistol_scout"),
			None,
			None,
			None,
			None,
			None,
			None,
			None,
			Some(c"tf_weapon_pistol"),
		],
	),
	(
		c"tf_weapon_shovel",
		[
			None,
			None,
			Some(c"tf_weapon_shovel"),
			Some(c"tf_weapon_bottle"),
			None,
			None,
			None,
			None,
			None,
		],
	),
	(
		c"tf_weapon_bottle",
		[
			None,
			None,
			Some(c"tf_weapon_shovel"),
			Some(c"tf_weapon_bottle"),
			None,
			None,
			None,
			None,
			None,
		],
	),
	(
		c"saxxy",
		[
			Some(c"tf_weapon_bat"),
			Some(c"tf_weapon_club"),
			Some(c"tf_weapon_shovel"),
			Some(c"tf_weapon_bottle"),
			Some(c"tf_weapon_bonesaw"),
			Some(c"tf_weapon_fireaxe"),
			Some(c"tf_weapon_fireaxe"),
			Some(c"tf_weapon_knife"),
			Some(c"tf_weapon_wrench"),
		],
	),
	(
		c"tf_weapon_throwable",
		[
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_primary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
			Some(c"tf_weapon_throwable_secondary"),
		],
	),
	(
		c"tf_weapon_parachute",
		[
			None,
			None,
			Some(c"tf_weapon_parachute_secondary"),
			Some(c"tf_weapon_parachute_primary"),
			None,
			None,
			None,
			None,
			None,
		],
	),
	(
		c"tf_weapon_revolver",
		[
			None,
			None,
			None,
			None,
			None,
			None,
			None,
			Some(c"tf_weapon_revolver"),
			Some(c"tf_weapon_revolver_secondary"),
		],
	),
];

/// Whether the layout of the definitions' details passed its checks, once it
/// did or failed them.
static DETAILS: OnceLock<bool> = OnceLock::new();

/// Whether the [checked definitions' models](CHECKED_MODELS) read as the
/// shipped schema has them, once a schema with all of them was read (see
/// [`ItemSchema::player_model`]).
static MODELS: OnceLock<bool> = OnceLock::new();

/// Whether the definition's item-type token layout passed its checks.
static ITEM_TYPES: OnceLock<bool> = OnceLock::new();

/// Whether the layout passed its checks, once it did: a failed check is not
/// remembered.
static LAYOUT: OnceLock<bool> = OnceLock::new();

/// Whether the layout of the definitions' strings passed its checks, once it
/// did or failed them.
static STRINGS: OnceLock<bool> = OnceLock::new();

/// What the shipped schema says of a [checked definition](CHECKED_DETAILS).
struct Details {
	/// The definition's index.
	index: u16,

	/// The one class that uses it, or `None` for all nine.
	class: Option<PlayerClass>,

	/// Its loadout position, for every class that uses it.
	position: LoadoutPosition,

	/// Its quality.
	quality: ItemQuality,

	/// Its lowest and highest levels, unless the schema's defaults.
	levels: Option<(u8, u8)>,

	/// Its holiday restriction.
	holiday: Option<&'static CStr>,
}

/// A weapon as equipped by one class, read from TF2's merged definition.
/// These strings belong to the current game callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeaponDefinition<'s> {
	/// Entity class after TF2's class-specific translations.
	pub item_class: &'s CStr,
	/// The slot used by this class.
	pub position: LoadoutPosition,
	/// Both static_attrs and attributes, by schema name and original text.
	/// This excludes attributes of an individual inventory item.
	pub attributes: Vec<(&'s CStr, &'s CStr)>,
}

fn class_slot<'a>(item: KeyValues<'a>, class: PlayerClass) -> Option<&'a CStr> {
	let usage = item
		.find_key(c"used_by_classes")?
		.find_key(class_usage(class))?
		.string()?;
	let default = item.find_key(c"item_slot")?.string()?;
	Some(slot_name(default, usage))
}

fn slot_name<'a>(default: &'a CStr, usage: &'a CStr) -> &'a CStr {
	if usage.to_bytes().starts_with(b"1") {
		default
	} else {
		usage
	}
}

fn weapon_position(slot: &CStr) -> Option<LoadoutPosition> {
	match slot.to_bytes().to_ascii_lowercase().as_slice() {
		b"primary" => Some(LoadoutPosition::Primary),
		b"secondary" => Some(LoadoutPosition::Secondary),
		b"melee" => Some(LoadoutPosition::Melee),
		b"utility" => Some(LoadoutPosition::Utility),
		b"building" => Some(LoadoutPosition::Building),
		b"pda" => Some(LoadoutPosition::Pda),
		b"pda2" => Some(LoadoutPosition::Pda2),
		_ => None,
	}
}

/// One of the item schema's definitions, scoped to one engine callback: the
/// schema frees its definitions when the game applies a newer one.
#[doc(alias("CEconItemDefinition"))]
#[derive(Debug, Clone, Copy)]
pub struct ItemDefinition<'s> {
	pub(in crate::tf2) raw: NonNull<sys::CEconItemDefinition>,
	_scope: PhantomData<&'s ()>,
	_not_thread_safe: NotThreadSafe,
}

impl<'s> ItemDefinition<'s> {
	/// Wraps one of the schema's definitions.
	pub(in crate::tf2) fn new(raw: NonNull<sys::CEconItemDefinition>) -> Self {
		Self {
			raw,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		}
	}

	/// The fields the definition's details are read from, once their layout
	/// passed its checks.
	fn checked_details(self) -> Result<RawDetails, ItemSchemaError> {
		match DETAILS.get() {
			// SAFETY: The schema keeps its definition through the callback, and the
			// layout of its details was checked.
			Some(true) => Ok(unsafe { self.read_details() }),

			_ => Err(ItemSchemaError::UnsupportedLayout),
		}
	}

	/// The loadout position the definition's items are equipped in
	/// (`m_iDefaultLoadoutSlot`, the `item_slot` of `items_game.txt`), unless a
	/// class equips them elsewhere, or `None` for a definition without one, such
	/// as a tool.
	///
	/// Fails with [`ItemSchemaError::UnsupportedLayout`] unless the definitions'
	/// details passed their check, as the
	/// [module documentation](crate::tf2::item_schema#layout) describes.
	#[doc(alias("m_iDefaultLoadoutSlot", "GetDefaultLoadoutSlot", "item_slot"))]
	pub fn default_loadout_position(self) -> Result<Option<LoadoutPosition>, ItemSchemaError> {
		Ok(LoadoutPosition::from_raw(
			self.checked_details()?.default_position,
		))
	}

	/// The item's occupied equip regions and all regions they exclude
	/// (`m_unEquipRegionMask` and `m_unEquipRegionConflictMask`).
	///
	/// Fails with [`ItemSchemaError::UnsupportedLayout`] unless those fields
	/// passed the shipped-schema checks independently of the other fields.
	/// Zero masks describe an item without equip-region restrictions.
	#[doc(alias(
		"m_unEquipRegionMask",
		"m_unEquipRegionConflictMask",
		"GetEquipRegionMask",
		"GetEquipRegionConflictMask"
	))]
	pub fn equip_regions(self) -> Result<EquipRegions, ItemSchemaError> {
		checked_equip_regions(EQUIP_REGIONS.get().copied(), || {
			// SAFETY: The schema keeps its definition through the callback, and
			// checked_equip_regions runs this only after layout checks succeeded.
			unsafe { self.read_equip_regions() }
		})
	}

	/// The holiday the definition's items are restricted to
	/// (`m_pszHolidayRestriction`), as the schema names it, such as
	/// `halloween_or_fullmoon`, or `None` for items of any day. The game refuses
	/// to equip a restricted item outside its holiday.
	///
	/// Fails as [`Self::default_loadout_position`] does.
	#[doc(alias("m_pszHolidayRestriction", "GetHolidayRestriction"))]
	pub fn holiday_restriction(self) -> Result<Option<&'s CStr>, ItemSchemaError> {
		self.checked_details()?;

		// SAFETY: The schema keeps its definition, and the string, through the
		// callback, and the layout of its details was checked.
		Ok(unsafe { self.read_string(|raw| &raw const (*raw).m_pszHolidayRestriction) })
	}

	/// The definition's index (`m_nDefIndex`).
	#[doc(alias("m_nDefIndex", "GetDefinitionIndex"))]
	pub fn index(self) -> u16 {
		// SAFETY: The schema keeps its definition through the callback, and the
		// layout was checked.
		unsafe { (&raw const (*self.raw.as_ptr()).m_nDefIndex).read() }
	}

	/// Whether `class` can use the definition's items (`m_vbClassUsability`, the
	/// `used_by_classes` of `items_game.txt`).
	///
	/// Fails as [`Self::default_loadout_position`] does.
	#[doc(alias("m_vbClassUsability", "CanBeUsedByClass", "used_by_classes"))]
	pub fn is_used_by(self, class: PlayerClass) -> Result<bool, ItemSchemaError> {
		Ok(self.checked_details()?.classes & 1 << class.to_raw() != 0)
	}

	/// The entity class the game creates the definition's items as
	/// (`m_pszItemClassname`, the `item_class` of `items_game.txt`), such as
	/// `tf_wearable` or `tf_weapon_rocketlauncher`, or `None` for a definition
	/// without one. A weapon shared by several player classes can have a class
	/// the game translates for the player's, such as `tf_weapon_shotgun`.
	///
	/// Fails with [`ItemSchemaError::UnsupportedLayout`] unless the definitions'
	/// strings passed their check, as the
	/// [module documentation](crate::tf2::item_schema#layout) describes.
	#[doc(alias("m_pszItemClassname", "GetItemClass"))]
	pub fn item_class(self) -> Result<Option<&'s CStr>, ItemSchemaError> {
		strings_checked()?;

		// SAFETY: The schema keeps its definition through the callback, and the
		// layout of its strings was checked.
		Ok(unsafe { self.read_string(|raw| &raw const (*raw).m_pszItemClassname) })
	}

	/// The entity class the game creates the definition's items as for a player
	/// of `class`: [`Self::item_class`], translated for the player's class as
	/// the game does when it hands out their loadout
	/// (`TranslateWeaponEntForClass`), such as `tf_weapon_shotgun_soldier` for
	/// a Soldier's `tf_weapon_shotgun`. `None` for a definition without an item
	/// class, or with one the game translates, but not for `class`.
	///
	/// This does not check that `class` uses the definition's items, as
	/// [`Self::is_used_by`] does. Fails as [`Self::item_class`] does.
	#[doc(alias("TranslateWeaponEntForClass"))]
	pub fn item_class_for(self, class: PlayerClass) -> Result<Option<&'s CStr>, ItemSchemaError> {
		Ok(self
			.item_class()?
			.and_then(|item_class| class_item_class(item_class, class)))
	}

	/// The definition's own key values (`m_pKVItem`), as the game merged them
	/// with their prefabs, or `None` if it keeps none or they are not named
	/// for `index`, the definition's index, as its own are. Their pointer is
	/// the first field after the definition's virtual table, which a game
	/// update that moves the definition's other fields leaves in place.
	///
	/// # Safety
	///
	/// The definition is one the schema keeps through the callback, with its
	/// key values.
	unsafe fn key_values(self, index: u16) -> Option<KeyValues<'s>> {
		// SAFETY: The caller vouches for the definition.
		let item = unsafe { (&raw const (*self.raw.as_ptr()).m_pKVItem).read() };
		// SAFETY: The definition's own key values, kept unchanged while the
		// schema lives, if the pointer is where the bindings say; their name is
		// checked before anything else of them is read.
		let item = unsafe { KeyValues::from_raw(NonNull::new(item)?) };

		// Key values named for another definition are no definition's own.
		(item.name()?.to_bytes() == index.to_string().as_bytes()).then_some(item)
	}

	/// Reads the model the definition's items show on a player of `class` (see
	/// [`ItemSchema::player_model`]), or `None` if its key values are not its
	/// own.
	///
	/// # Safety
	///
	/// The schema keeps the definition, with its key values, through the
	/// callback.
	unsafe fn read_player_model(self, index: u16, class: PlayerClass) -> Option<Cow<'s, CStr>> {
		// SAFETY: The caller vouches for the definition.
		let item = unsafe { self.key_values(index) }?;

		let model = |model: Option<&'s CStr>| model.filter(|model| !model.is_empty());

		if let Some(per_class) = item.find_key(c"model_player_per_class") {
			let usage = class_usage(class);

			if let Some(own) = model(per_class.find_key(usage).and_then(KeyValues::string)) {
				return Some(Cow::Borrowed(own));
			}

			// `InitPerClassStringArray` fills each `%s` with the class's name, but
			// the Demoman's with `demo`, as his models are named.
			if let Some(base) = model(per_class.find_key(c"basename").and_then(KeyValues::string)) {
				let name = if class == PlayerClass::Demoman {
					"demo"
				} else {
					usage.to_str().ok()?
				};
				let formatted = base.to_str().ok()?.replace("%s", name);

				return CString::new(formatted).ok().map(Cow::Owned);
			}
		}

		model(item.find_key(c"model_player").and_then(KeyValues::string)).map(Cow::Borrowed)
	}

	/// Reads the models the definition's items carry beside their own (see
	/// [`ItemSchema::attached_models`]), or `None` if its key values are not its
	/// own.
	///
	/// # Safety
	///
	/// The schema keeps the definition, with its key values, through the
	/// callback.
	unsafe fn read_attached_models(self, index: u16, festivized: bool) -> Option<Vec<&'s CStr>> {
		// SAFETY: The caller vouches for the definition.
		let item = unsafe { self.key_values(index) }?;
		let Some(visuals) = item.find_key(c"visuals") else {
			return Some(Vec::new());
		};

		let lists: &[&CStr] = if festivized {
			&[c"attached_models", c"attached_models_festive"]
		} else {
			&[c"attached_models"]
		};

		let models = lists
			.iter()
			.filter_map(|list| visuals.find_key(list))
			.flat_map(KeyValues::sub_keys)
			.filter_map(|attached| attached.find_key(c"model").and_then(KeyValues::string))
			.filter(|model| !model.is_empty())
			.collect();

		Some(models)
	}

	/// The untranslated type token of the definition (`item_type_name`), such
	/// as `#TF_Wearable_TournamentMedal`. This describes the item category;
	/// it is neither the definition's name nor a localized English string.
	///
	/// A null native pointer is `None`; the schema's valid empty token is
	/// `Some(c"")`. Fails with [`ItemSchemaError::UnsupportedLayout`] unless
	/// this field passed its independent shipped-schema checks.
	#[doc(alias("m_pszItemTypeName", "GetItemTypeName"))]
	pub fn item_type_name(self) -> Result<Option<&'s CStr>, ItemSchemaError> {
		checked_item_type(ITEM_TYPES.get().copied(), || {
			// SAFETY: The schema keeps its definition through the callback, and
			// the item-type token field passed its independent layout checks.
			unsafe { self.read_item_type() }
		})
	}

	/// The levels the definition's items can have (`m_unMinItemLevel` and
	/// `m_unMaxItemLevel`), among which the game rolls one when asked for the
	/// definition's own level. The items the SDK gives are at the level they
	/// are given.
	///
	/// Fails as [`Self::default_loadout_position`] does.
	#[doc(alias("m_unMinItemLevel", "m_unMaxItemLevel", "GetMinLevel", "GetMaxLevel"))]
	pub fn levels(self) -> Result<RangeInclusive<u8>, ItemSchemaError> {
		let details = self.checked_details()?;

		Ok(details.min_level..=details.max_level)
	}

	/// The loadout position `class` equips the definition's items in
	/// (`m_iLoadoutSlots`), such as the Engineer's shotgun in
	/// [`LoadoutPosition::Primary`] where other classes have it in
	/// [`LoadoutPosition::Secondary`], or `None` if `class` does not use them.
	///
	/// Fails as [`Self::default_loadout_position`] does.
	#[doc(alias("m_iLoadoutSlots", "GetLoadoutSlot"))]
	pub fn loadout_position(
		self,
		class: PlayerClass,
	) -> Result<Option<LoadoutPosition>, ItemSchemaError> {
		let positions = self.checked_details()?.positions;

		Ok(positions
			.get(class.to_raw() as usize)
			.and_then(|&position| LoadoutPosition::from_raw(position)))
	}

	/// The definition's name (`m_pszDefinitionName`, the `name` of
	/// `items_game.txt`), such as `Pet Balloonicorn` or
	/// `TF_WEAPON_ROCKETLAUNCHER`, which [`ItemSchema::definition_by_name`] finds
	/// it by, or `None` for a definition without one.
	///
	/// Fails as [`Self::item_class`] does.
	#[doc(alias("m_pszDefinitionName", "GetDefinitionName"))]
	pub fn name(self) -> Result<Option<&'s CStr>, ItemSchemaError> {
		strings_checked()?;

		// SAFETY: As for `item_class`.
		Ok(unsafe { self.read_string(|raw| &raw const (*raw).m_pszDefinitionName) })
	}

	/// The quality the schema gives the definition's items (`m_nItemQuality`,
	/// the `item_quality` of `items_game.txt`), such as [`ItemQuality::Normal`]
	/// for the stock weapons, or `None` for a quality [`ItemQuality`] leaves out.
	/// The items the SDK gives have the quality they are given.
	///
	/// Fails as [`Self::default_loadout_position`] does.
	#[doc(alias("m_nItemQuality", "GetQuality", "item_quality"))]
	pub fn quality(self) -> Result<Option<ItemQuality>, ItemSchemaError> {
		Ok(ItemQuality::from_raw(c_int::from(
			self.checked_details()?.quality,
		)))
	}

	/// Reads the fields the definition's details are read from.
	///
	/// # Safety
	///
	/// The schema keeps the definition, a `CTFItemDefinition` as all of TF2's
	/// are, through the callback.
	unsafe fn read_details(self) -> RawDetails {
		let base = self.raw.as_ptr();
		let tf = base.cast::<sys::CTFItemDefinition>();

		// SAFETY: The caller vouches for the definition. The fields are plain data
		// within it.
		unsafe {
			RawDetails {
				classes: (&raw const (*tf).m_vbClassUsability).read(),
				default_position: (&raw const (*tf).m_iDefaultLoadoutSlot).read(),
				max_level: (&raw const (*base).m_unMaxItemLevel).read(),
				min_level: (&raw const (*base).m_unMinItemLevel).read(),
				positions: (&raw const (*tf).m_iLoadoutSlots).read(),
				quality: (&raw const (*base).m_nItemQuality).read(),
			}
		}
	}

	/// Reads the definition's equip masks before their layout is checked.
	///
	/// # Safety
	///
	/// The schema keeps the definition live through this callback.
	unsafe fn read_equip_regions(self) -> EquipRegions {
		let raw = self.raw.as_ptr();

		// SAFETY: The caller vouches for the definition. These are plain copied
		// fields at the target-specific offsets of the generated bindings.
		unsafe {
			EquipRegions::from_masks(
				(&raw const (*raw).m_unEquipRegionMask).read(),
				(&raw const (*raw).m_unEquipRegionConflictMask).read(),
			)
		}
	}

	/// Reads the native item-type token before its layout is checked.
	///
	/// # Safety
	///
	/// The schema keeps the definition and its strings through this callback,
	/// and the caller guarantees the native item-type field's layout.
	unsafe fn read_item_type(self) -> Option<&'s CStr> {
		// SAFETY: The caller vouches for this field and the schema-owned string.
		unsafe { self.read_string(|raw| &raw const (*raw).m_pszItemTypeName) }
	}

	/// Reads the string `field` places in the definition, or `None` if the
	/// definition has none there.
	///
	/// # Safety
	///
	/// `field` places a string pointer within the definition, which the schema
	/// keeps, with its strings, through the callback.
	unsafe fn read_string(
		self,
		field: impl FnOnce(*const sys::CEconItemDefinition) -> *const *const c_char,
	) -> Option<&'s CStr> {
		// SAFETY: The caller vouches for the field and the string it points to,
		// which lives as long as the schema's definition.
		unsafe {
			let string = field(self.raw.as_ptr()).read();

			(!string.is_null()).then(|| CStr::from_ptr(string))
		}
	}

	/// The visions in which clients draw the items of the definition
	/// (`vision_filter_flags`), or none for items every viewer sees. A client
	/// draws an item with any flag only for viewers with one of the visions,
	/// such as a Pyro with Pyrovision goggles.
	#[doc(alias("m_nVisionFilterFlags", "GetVisionFilterFlags", "vision_filter_flags"))]
	pub fn vision_filter(self) -> VisionFilter {
		// SAFETY: As for `index`.
		VisionFilter::from_bits_retain(unsafe {
			(&raw const (*self.raw.as_ptr()).m_nVisionFilterFlags).read()
		})
	}
}

/// An item's level (`m_iEntityLevel`), which clients show in its description,
/// such as "Level 10 Rocket Launcher".
///
/// Clients receive the level as a signed 8-bit number, so it runs from 0 to
/// [`Self::MAX`].
#[doc(alias("m_iEntityLevel"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemLevel(u8);

impl ItemLevel {
	/// Level 1, which the game gives the items it creates for players.
	pub const DEFAULT: Self = Self(1);

	/// The highest level clients receive unchanged: 127.
	pub const MAX: Self = Self(i8::MAX as u8);

	/// The level, or `None` above [`Self::MAX`].
	pub const fn new(level: u8) -> Option<Self> {
		if level <= Self::MAX.0 {
			Some(Self(level))
		} else {
			None
		}
	}

	/// The level as a number.
	pub const fn get(self) -> u8 {
		self.0
	}
}

impl Default for ItemLevel {
	fn default() -> Self {
		Self::DEFAULT
	}
}

/// An item's quality (`EEconItemQuality`), which clients color its name by,
/// and show in it, such as a Strange or Vintage weapon.
///
/// A quality changes only how clients show the item: a Strange item counts
/// nothing without a kill-counting attribute (`kill eater`), and an Unusual
/// one has no effect without an effect attribute.
///
/// Clients receive the quality as a signed 5-bit number, so only the
/// qualities up to [`Self::DecoratedWeapon`] reach them unchanged. The
/// schema's unused qualities and its rarity grades are left out.
#[doc(alias("EEconItemQuality", "entityquality_t", "m_iEntityQuality"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ItemQuality {
	/// Normal (`AE_NORMAL`): the stock items.
	#[doc(alias("AE_NORMAL"))]
	Normal,

	/// Genuine (`AE_RARITY1`), such as items from promotions.
	#[doc(alias("AE_RARITY1"))]
	Genuine,

	/// Vintage (`AE_VINTAGE`), the items found before the Mann-Conomy update.
	#[doc(alias("AE_VINTAGE"))]
	Vintage,

	/// Unusual (`AE_UNUSUAL`).
	#[doc(alias("AE_UNUSUAL"))]
	Unusual,

	/// Unique (`AE_UNIQUE`), which the game gives the items it creates for
	/// players.
	#[doc(alias("AE_UNIQUE"))]
	Unique,

	/// Community (`AE_COMMUNITY`).
	#[doc(alias("AE_COMMUNITY"))]
	Community,

	/// Valve (`AE_DEVELOPER`).
	#[doc(alias("AE_DEVELOPER"))]
	Valve,

	/// Self-Made (`AE_SELFMADE`).
	#[doc(alias("AE_SELFMADE"))]
	SelfMade,

	/// Strange (`AE_STRANGE`).
	#[doc(alias("AE_STRANGE"))]
	Strange,

	/// Haunted (`AE_HAUNTED`).
	#[doc(alias("AE_HAUNTED"))]
	Haunted,

	/// Collector's (`AE_COLLECTORS`).
	#[doc(alias("AE_COLLECTORS"))]
	Collectors,

	/// Decorated Weapon (`AE_PAINTKITWEAPON`).
	#[doc(alias("AE_PAINTKITWEAPON"))]
	DecoratedWeapon,
}

impl ItemQuality {
	/// Every quality, in the game's order.
	pub const ALL: [Self; 12] = [
		Self::Normal,
		Self::Genuine,
		Self::Vintage,
		Self::Unusual,
		Self::Unique,
		Self::Community,
		Self::Valve,
		Self::SelfMade,
		Self::Strange,
		Self::Haunted,
		Self::Collectors,
		Self::DecoratedWeapon,
	];

	/// The quality with this `EEconItemQuality` number, or `None` for one
	/// left out.
	pub const fn from_raw(raw: sys::entityquality_t) -> Option<Self> {
		Some(match raw {
			sys::EEconItemQuality_AE_NORMAL => Self::Normal,
			sys::EEconItemQuality_AE_RARITY1 => Self::Genuine,
			sys::EEconItemQuality_AE_VINTAGE => Self::Vintage,
			sys::EEconItemQuality_AE_UNUSUAL => Self::Unusual,
			sys::EEconItemQuality_AE_UNIQUE => Self::Unique,
			sys::EEconItemQuality_AE_COMMUNITY => Self::Community,
			sys::EEconItemQuality_AE_DEVELOPER => Self::Valve,
			sys::EEconItemQuality_AE_SELFMADE => Self::SelfMade,
			sys::EEconItemQuality_AE_STRANGE => Self::Strange,
			sys::EEconItemQuality_AE_HAUNTED => Self::Haunted,
			sys::EEconItemQuality_AE_COLLECTORS => Self::Collectors,
			sys::EEconItemQuality_AE_PAINTKITWEAPON => Self::DecoratedWeapon,
			_ => return None,
		})
	}

	/// The quality's `EEconItemQuality` number.
	pub const fn to_raw(self) -> sys::entityquality_t {
		match self {
			Self::Normal => sys::EEconItemQuality_AE_NORMAL,
			Self::Genuine => sys::EEconItemQuality_AE_RARITY1,
			Self::Vintage => sys::EEconItemQuality_AE_VINTAGE,
			Self::Unusual => sys::EEconItemQuality_AE_UNUSUAL,
			Self::Unique => sys::EEconItemQuality_AE_UNIQUE,
			Self::Community => sys::EEconItemQuality_AE_COMMUNITY,
			Self::Valve => sys::EEconItemQuality_AE_DEVELOPER,
			Self::SelfMade => sys::EEconItemQuality_AE_SELFMADE,
			Self::Strange => sys::EEconItemQuality_AE_STRANGE,
			Self::Haunted => sys::EEconItemQuality_AE_HAUNTED,
			Self::Collectors => sys::EEconItemQuality_AE_COLLECTORS,
			Self::DecoratedWeapon => sys::EEconItemQuality_AE_PAINTKITWEAPON,
		}
	}
}

/// TF2's item schema, scoped to one engine callback.
#[doc(alias("CEconItemSchema"))]
#[derive(Debug, Clone, Copy)]
pub struct ItemSchema<'s> {
	generation: ItemGeneration,
	_scope: PhantomData<&'s ()>,
	_not_thread_safe: NotThreadSafe,
}

impl<'s> ItemSchema<'s> {
	/// The item schema the server runs.
	///
	/// Fails with [`ItemSchemaError::NotTf2`] on another game, with
	/// [`ItemSchemaError::Generation`] if the game's lookup is not found, or
	/// before the game has a schema, and with
	/// [`ItemSchemaError::UnsupportedLayout`] if the definitions are not laid
	/// out as the generated bindings say, as the
	/// [module documentation](crate::tf2::item_schema#layout) describes.
	pub fn new(server: Server<'s>) -> Result<Self, ItemSchemaError> {
		if server.game() != Game::TeamFortress2 {
			return Err(ItemSchemaError::NotTf2);
		}

		// SAFETY: `Server::new` guarantees that the game server module, whose
		// factory this is, stays loaded through the callback. A cached resolution
		// for the same factory and module base was made in this same image, as
		// for the item generation of `weapons`.
		let generation = unsafe { ItemGeneration::cached(server.game_server_factory().as_raw()) }?;

		let schema = Self {
			generation,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		};

		let checked = match LAYOUT.get() {
			Some(&checked) => checked,

			// Only a layout that passed is remembered. One that failed is checked
			// again on the next call, as a check may read wrong while the game
			// swaps in a schema the Game Coordinator sent, and its reads stay
			// within the definitions, which are far larger than the fields read.
			None => {
				let checked = schema.check_layout()?;

				if checked {
					LAYOUT.set(true).ok();
				}

				checked
			}
		};

		if !checked {
			return Err(ItemSchemaError::UnsupportedLayout);
		}

		// The strings are checked apart, so that a layout placing them otherwise
		// fails only what reads them. As above, only a definition that reads wrong
		// is remembered.
		if STRINGS.get().is_none()
			&& let Ok(Some(checked)) = schema.check_strings()
		{
			STRINGS.set(checked).ok();
		}

		// As are the details.
		if DETAILS.get().is_none()
			&& let Ok(Some(checked)) = schema.check_details()
		{
			DETAILS.set(checked).ok();
		}

		// Item-type tokens have their own field check; a mismatch must not
		// disable the existing definition-name and item-class readers.
		if ITEM_TYPES.get().is_none()
			&& let Ok(Some(checked)) = schema.check_item_types()
		{
			ITEM_TYPES.set(checked).ok();
		}

		// Equip masks are checked apart too: a missing or incompatible mask
		// layout must never turn into an unrestricted item.
		if EQUIP_REGIONS.get().is_none()
			&& let Ok(Some(checked)) = schema.check_equip_regions()
		{
			EQUIP_REGIONS.set(checked).ok();
		}

		Ok(schema)
	}

	fn merged_keys(
		server: Server<'s>,
		index: ItemDefinitionIndex,
	) -> Result<Option<KeyValues<'s>>, ItemSchemaError> {
		let schema = Self::with_checked_models(server)?;
		let Some(definition) = schema.find(index.get())? else {
			return Ok(None);
		};
		// SAFETY: As for player_model, these are the schema's checked keys
		// for this definition, kept through the callback.
		let item = unsafe { definition.key_values(index.get()) }
			.ok_or(ItemSchemaError::UnsupportedLayout)?;
		Ok(Some(item))
	}

	/// Whether the running schema puts this item in this class's action
	/// slot. An absent item or a class that cannot equip it returns false.
	pub fn is_action_item(
		server: Server<'s>,
		index: ItemDefinitionIndex,
		class: PlayerClass,
	) -> Result<bool, ItemSchemaError> {
		Ok(Self::merged_keys(server, index)?
			.and_then(|item| class_slot(item, class))
			.is_some_and(|slot| slot.to_bytes().eq_ignore_ascii_case(b"action")))
	}

	/// Read the running game's prefab-expanded weapon keys. Like
	/// [Self::player_model], this checks the key-value layout independently
	/// of the native catalog, its sorted map and unrelated definition fields.
	/// Returns None for an unknown item or one without a weapon slot for this
	/// class. Never return an incomplete list of gameplay attributes.
	pub fn weapon_definition(
		server: Server<'s>,
		index: ItemDefinitionIndex,
		class: PlayerClass,
	) -> Result<Option<WeaponDefinition<'s>>, ItemSchemaError> {
		let Some(item) = Self::merged_keys(server, index)? else {
			return Ok(None);
		};
		let Some(position) = class_slot(item, class).and_then(weapon_position) else {
			return Ok(None);
		};
		let Some(item_class) = item
			.find_key(c"item_class")
			.and_then(KeyValues::string)
			.filter(|name| !name.is_empty())
			.and_then(|name| class_item_class(name, class))
		else {
			return Ok(None);
		};
		let mut attributes = Vec::new();
		for group in item.sub_keys() {
			let key = group
				.name()
				.ok_or(ItemSchemaError::UnsupportedLayout)?
				.to_bytes();
			let nested = key.eq_ignore_ascii_case(b"attributes");
			if !nested && !key.eq_ignore_ascii_case(b"static_attrs") {
				continue;
			}
			for entry in group.sub_keys() {
				let name = entry.name().ok_or(ItemSchemaError::UnsupportedLayout)?;
				let value = if nested {
					entry.find_key(c"value").and_then(KeyValues::string)
				} else {
					entry.string()
				}
				.ok_or(ItemSchemaError::UnsupportedLayout)?;
				attributes.push((name, value));
			}
		}
		Ok(Some(WeaponDefinition {
			item_class,
			position,
			attributes,
		}))
	}

	/// The model the items of the definition `index` show on a player of
	/// `class`, as the game picks it for an item without a style: the
	/// definition's model for that class (`model_player_per_class`, one the
	/// game formats from a base name formatted alike), or else its model for
	/// every class (`model_player`). `None` for a definition the schema lacks,
	/// or one with neither model, such as one whose models only its styles
	/// name. A style an item has can show another model.
	///
	/// It reads the definition's own key values (`m_pKVItem`), as the game read
	/// them, and so needs none of the layout checks of [`Self::new`]: a game
	/// update that moves the definitions' other fields, as TF2's of 2026-12-09
	/// did, leaves it working.
	///
	/// Fails with [`ItemSchemaError::Generation`] as [`Self::new`] does, and
	/// with [`ItemSchemaError::UnsupportedLayout`] unless the models of a few
	/// definitions the shipped schema fixes read as it has them.
	#[doc(alias(
		"m_pKVItem",
		"m_pszPlayerDisplayModel",
		"GetPlayerDisplayModel",
		"model_player",
		"model_player_per_class"
	))]
	pub fn player_model(
		server: Server<'s>,
		index: ItemDefinitionIndex,
		class: PlayerClass,
	) -> Result<Option<Cow<'s, CStr>>, ItemSchemaError> {
		let schema = Self::with_checked_models(server)?;

		let Some(definition) = schema.find(index.get())? else {
			return Ok(None);
		};

		// SAFETY: The definition is the schema's, live through the callback, and
		// reading its models was checked.
		Ok(unsafe { definition.read_player_model(index.get(), class) })
	}

	/// The models items of the definition `index` carry beside their own model,
	/// as the game's clients attach them to the item (its visuals'
	/// `attached_models`), such as the lights of the Festive Minigun 2011 or the
	/// screen of the Rescue Ranger. With `festivized`, for an item a Festivizer
	/// was applied to (the attribute `is_festivized`), the definition's
	/// `attached_models_festive` follow. The list is empty for a definition that
	/// attaches none, and `None` for an index no definition has.
	///
	/// Only the visuals of every team (`visuals`) are read, not those of one
	/// team (`visuals_red`, `visuals_blu`). Each model is shown both on the
	/// item's world model and its view model, as none of the shipped schema's
	/// entries limits it (`model_display_flags`).
	///
	/// It reads the definition's key values as [`Self::player_model`] does, and
	/// fails as it does.
	#[doc(alias(
		"attached_models_festive",
		"GetAttachedModelData",
		"UpdateAttachmentModels"
	))]
	pub fn attached_models(
		server: Server<'s>,
		index: ItemDefinitionIndex,
		festivized: bool,
	) -> Result<Option<Vec<&'s CStr>>, ItemSchemaError> {
		let schema = Self::with_checked_models(server)?;

		let Some(definition) = schema.find(index.get())? else {
			return Ok(None);
		};

		// SAFETY: The definition is the schema's, live through the callback, and
		// reading its key values was checked.
		Ok(unsafe { definition.read_attached_models(index.get(), festivized) })
	}

	/// The schema, once reading the [checked definitions'](CHECKED_MODELS)
	/// models found them as the shipped schema has them, which vouches for
	/// reading the definitions' key values. Fails with
	/// [`ItemSchemaError::UnsupportedLayout`] otherwise.
	fn with_checked_models(server: Server<'s>) -> Result<Self, ItemSchemaError> {
		let schema = Self::unchecked(server)?;

		let checked = match MODELS.get() {
			Some(&checked) => checked,

			None => match schema.check_models()? {
				// A schema missing a checked definition says nothing yet.
				None => return Err(ItemSchemaError::UnsupportedLayout),

				Some(checked) => {
					MODELS.set(checked).ok();
					checked
				}
			},
		};

		if checked {
			Ok(schema)
		} else {
			Err(ItemSchemaError::UnsupportedLayout)
		}
	}

	/// What reading the models of the definitions [`Self::player_model`]
	/// checks found, for telling why it refuses a schema: for each, whether
	/// the definition and its key values were found, the name of the key
	/// values, and the model read from them when that name is the definition's
	/// index. Its reads are those of the check itself.
	#[doc(hidden)]
	pub fn probe_models(server: Server<'s>) -> Result<Vec<ModelProbe>, ItemSchemaError> {
		let schema = Self::unchecked(server)?;
		let mut probes = Vec::with_capacity(CHECKED_MODELS.len());

		for (index, class, expected) in CHECKED_MODELS {
			let mut probe = ModelProbe {
				index,
				class,
				expected,
				found: false,
				key_values: false,
				name: None,
				model: None,
			};

			if let Some(definition) = schema.find(index)? {
				probe.found = true;

				// SAFETY: The definition is the schema's, live through the
				// callback.
				let item = unsafe { (&raw const (*definition.raw.as_ptr()).m_pKVItem).read() };

				if let Some(item) = NonNull::new(item) {
					probe.key_values = true;

					// SAFETY: As for `ItemDefinition::key_values`, which reads the
					// name before anything else, as this does.
					probe.name = unsafe { KeyValues::from_raw(item) }
						.name()
						.map(CStr::to_owned);

					// SAFETY: As above.
					probe.model =
						unsafe { definition.read_player_model(index, class) }.map(Cow::into_owned);
				}
			}

			probes.push(probe);
		}

		Ok(probes)
	}

	/// The item schema the server runs, for what reads it without the layout
	/// checks of [`Self::new`].
	fn unchecked(server: Server<'s>) -> Result<Self, ItemSchemaError> {
		if server.game() != Game::TeamFortress2 {
			return Err(ItemSchemaError::NotTf2);
		}

		// SAFETY: As for `new`.
		let generation = unsafe { ItemGeneration::cached(server.game_server_factory().as_raw()) }?;

		Ok(Self {
			generation,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		})
	}

	/// Whether the [checked definitions' models](CHECKED_MODELS) read as the
	/// shipped schema has them, or `None` if the schema lacks one of them.
	fn check_models(self) -> Result<Option<bool>, ItemSchemaError> {
		for (index, class, model) in CHECKED_MODELS {
			let Some(definition) = self.find(index)? else {
				return Ok(None);
			};

			// SAFETY: The definition is the schema's, live through the callback.
			if unsafe { definition.read_player_model(index, class) }.as_deref() != Some(model) {
				return Ok(Some(false));
			}
		}

		Ok(Some(true))
	}

	/// Whether the [checked definitions' details](CHECKED_DETAILS) read as the
	/// shipped schema has them, or `None` if the schema lacks one of them.
	fn check_details(self) -> Result<Option<bool>, ItemSchemaError> {
		for details in CHECKED_DETAILS {
			let Some(definition) = self.find(details.index)? else {
				return Ok(None);
			};

			// SAFETY: The definition is the schema's, live through the callback, and
			// a `CTFItemDefinition`, as all of TF2's are.
			let raw = unsafe { definition.read_details() };

			let levels = details
				.levels
				.is_none_or(|levels| levels == (raw.min_level, raw.max_level));

			let mut classes = 0;
			let mut positions = [-1; 11];

			for class in PlayerClass::ALL {
				if details.class.is_none_or(|only| only == class) {
					classes |= 1 << class.to_raw();
					positions[class.to_raw() as usize] = details.position.to_raw();
				}
			}

			let checked = levels
				&& raw.classes == classes
				&& raw.positions == positions
				&& raw.default_position == details.position.to_raw()
				&& raw.quality == details.quality.to_raw() as u8;

			// The holiday restriction is a pointer, so it is read only once the rest
			// placed it.
			//
			// SAFETY: As above, and the definition keeps the string.
			if !checked
				|| unsafe {
					definition.read_string(|raw| &raw const (*raw).m_pszHolidayRestriction)
				} != details.holiday
			{
				return Ok(Some(false));
			}
		}

		Ok(Some(true))
	}

	/// Whether the equip masks read as the shipped schema has them, or
	/// `None` when a sentinel definition is unavailable.
	fn check_equip_regions(self) -> Result<Option<bool>, ItemSchemaError> {
		for (index, expected) in CHECKED_EQUIP_REGIONS {
			let Some(definition) = self.find(index)? else {
				return Ok(None);
			};

			// SAFETY: The lookup returned a definition owned by the live schema,
			// which keeps it through this callback.
			if unsafe { definition.read_equip_regions() } != expected {
				return Ok(Some(false));
			}
		}

		Ok(Some(true))
	}

	/// Whether independently checked item-type tokens match the shipped schema,
	/// or `None` when a sentinel definition is unavailable.
	fn check_item_types(self) -> Result<Option<bool>, ItemSchemaError> {
		for (index, expected) in CHECKED_ITEM_TYPES {
			let Some(definition) = self.find(index)? else {
				return Ok(None);
			};

			// SAFETY: The lookup returned the live schema's definition. Its
			// index and vision filter, on either side of the strings, passed
			// the base layout checks before this independent field check.
			if unsafe { definition.read_item_type() } != Some(expected) {
				return Ok(Some(false));
			}
		}

		Ok(Some(true))
	}

	/// What the layout checks read, as text, for finding out why [`Self::new`]
	/// fails with [`ItemSchemaError::UnsupportedLayout`]: whether each check
	/// passed when it ran, the offsets the bindings read at, and for each checked
	/// definition its index, vision filter and its first 256 bytes as 32-bit
	/// words. It reads the definitions again, which [`Self::new`] does not, and
	/// changes nothing.
	///
	/// Fails like [`Self::new`] before its checks.
	pub fn layout_report(server: Server<'s>) -> Result<String, ItemSchemaError> {
		use std::fmt::Write;

		if server.game() != Game::TeamFortress2 {
			return Err(ItemSchemaError::NotTf2);
		}

		// SAFETY: As for `new`.
		let generation = unsafe { ItemGeneration::cached(server.game_server_factory().as_raw()) }?;

		let schema = Self {
			generation,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		};

		let mut report = String::new();

		let _ = writeln!(
			report,
			"remembered: layout {:?}, strings {:?}, details {:?}; read at offsets index {}, vision filter {}",
			LAYOUT.get(),
			STRINGS.get(),
			DETAILS.get(),
			std::mem::offset_of!(sys::CEconItemDefinition, m_nDefIndex),
			std::mem::offset_of!(sys::CEconItemDefinition, m_nVisionFilterFlags),
		);

		for (index, flag) in CHECKED {
			let Some(definition) = schema.find(index)? else {
				let _ = writeln!(report, "definition {index}: the schema has none");
				continue;
			};

			let _ = write!(
				report,
				"definition {index} (wanted {flag:?}): read index {}, vision filter {:#x}; words:",
				definition.index(),
				definition.vision_filter().bits(),
			);

			// SAFETY: A definition is far larger than the 256 bytes read, and the
			// schema keeps it through the callback.
			let words: [u32; 64] =
				unsafe { definition.raw.as_ptr().cast::<[u32; 64]>().read_unaligned() };

			for (at, word) in words.iter().enumerate() {
				if at % 8 == 0 {
					let _ = write!(report, "\n  +{:#04x}:", at * 4);
				}

				let _ = write!(report, " {word:08x}");
			}

			report.push('\n');
		}

		// SAFETY: As for `definitions`.
		let (map, default) = unsafe {
			(
				schema.generation.schema()?,
				schema.generation.default_definition()?,
			)
		};

		let lookup = |index| {
			schema
				.find(index)
				.ok()
				.flatten()
				.map(|definition| definition.raw)
		};

		// SAFETY: As for `definitions`.
		report.push_str(&unsafe { item_schema::sorted_definitions_report(map, default, &lookup) });

		// SAFETY: As for `definitions`.
		if let Some(sorted) = unsafe { item_schema::sorted_definitions(map, default, &lookup) } {
			let samples = [sorted.first(), sorted.get(sorted.len() / 2), sorted.last()];

			for &(index, raw) in samples.into_iter().flatten() {
				let found = schema.find(index)?.map(|definition| definition.raw);

				let _ = writeln!(
					report,
					"sample {index}: the walk has {raw:p}, the game's lookup {:?}",
					found
				);
			}
		}

		Ok(report)
	}

	/// The first `bytes` of each of the definitions as 32-bit words in hex, eight to a
	/// line with their offsets, with the offsets the bindings read each flag
	/// and the static attributes' header at, for finding those offsets offline
	/// when the layout checks or the catalog scan refuse the game's build. A
	/// definition the schema does not have is named as missing. `bytes` is
	/// rounded down to a multiple of 4 and limited to 1024, the distance between
	/// the game's definitions.
	///
	/// It does not check the layout and changes nothing.
	///
	/// Fails like [`Self::new`] before its checks.
	pub fn definition_words(
		server: Server<'s>,
		indices: &[u16],
		bytes: usize,
	) -> Result<String, ItemSchemaError> {
		use std::fmt::Write;

		if server.game() != Game::TeamFortress2 {
			return Err(ItemSchemaError::NotTf2);
		}

		// SAFETY: As for `new`.
		let generation = unsafe { ItemGeneration::cached(server.game_server_factory().as_raw()) }?;

		let schema = Self {
			generation,
			_scope: PhantomData,
			_not_thread_safe: PhantomData,
		};

		let words = bytes.min(WORDS_LIMIT) / size_of::<u32>();
		let mut report = String::new();

		let _ = writeln!(
			report,
			"offsets the bindings read at: index {}, enabled {}, static attributes {}, tool {}, hidden {}, base item {}, pack bundle {}, vision filter {}",
			std::mem::offset_of!(sys::CEconItemDefinition, m_nDefIndex),
			std::mem::offset_of!(sys::CEconItemDefinition, m_bEnabled),
			std::mem::offset_of!(sys::CEconItemDefinition, m_vecStaticAttributes),
			std::mem::offset_of!(sys::CEconItemDefinition, m_bIsTool),
			std::mem::offset_of!(sys::CEconItemDefinition, m_bHidden),
			std::mem::offset_of!(sys::CEconItemDefinition, m_bBaseItem),
			std::mem::offset_of!(sys::CEconItemDefinition, m_bIsPackBundle),
			std::mem::offset_of!(sys::CEconItemDefinition, m_nVisionFilterFlags),
		);

		for &index in indices {
			let Some(definition) = schema.find(index)? else {
				let _ = writeln!(report, "definition {index}: the schema has none");
				continue;
			};

			let _ = write!(
				report,
				"definition {index} at {:p}, read index {}:",
				definition.raw,
				definition.index(),
			);

			for at in 0..words {
				if at % 8 == 0 {
					let _ = write!(report, "\n  +{:#05x}:", at * size_of::<u32>());
				}

				// SAFETY: The game's definitions are 1024 bytes apart, so a
				// definition's first `WORDS_LIMIT` bytes are in the game's own
				// allocation of it, which the schema keeps through the callback.
				let word = unsafe {
					definition
						.raw
						.as_ptr()
						.cast::<u32>()
						.add(at)
						.read_unaligned()
				};

				let _ = write!(report, " {word:08x}");
			}

			report.push('\n');
		}

		Ok(report)
	}

	/// Whether the [checked definitions](CHECKED) read as the shipped schema
	/// has them.
	fn check_layout(self) -> Result<bool, ItemSchemaError> {
		for (index, flag) in CHECKED {
			let Some(definition) = self.find(index)? else {
				return Err(ItemSchemaError::Generation(
					ItemGenerationError::UnknownDefinition,
				));
			};

			let vision_filter = definition.vision_filter();

			let flagged = if flag.is_empty() {
				vision_filter.is_empty()
			} else {
				vision_filter.contains(flag)
			};

			if definition.index() != index || !flagged {
				return Ok(false);
			}
		}

		Ok(true)
	}

	/// Whether the [checked definitions' strings](CHECKED_STRINGS) read as the
	/// shipped schema has them, or `None` if the schema lacks one of them.
	fn check_strings(self) -> Result<Option<bool>, ItemSchemaError> {
		for (index, name, class) in CHECKED_STRINGS {
			let Some(definition) = self.find(index)? else {
				return Ok(None);
			};

			// SAFETY: The definition is the schema's, live through the callback, and
			// its index and vision filter, on either side of the strings, were
			// checked.
			let strings = unsafe {
				(
					definition.read_string(|raw| &raw const (*raw).m_pszDefinitionName),
					definition.read_string(|raw| &raw const (*raw).m_pszItemClassname),
				)
			};

			if strings != (Some(name), Some(class)) {
				return Ok(Some(false));
			}
		}

		Ok(Some(true))
	}

	/// The schema's definition with the index, or `None` if it has none.
	#[doc(alias("GetItemDefinition"))]
	pub fn definition(
		self,
		index: ItemDefinitionIndex,
	) -> Result<Option<ItemDefinition<'s>>, ItemSchemaError> {
		let definition = self.find(index.get())?;

		// The lookup is by index, so a definition holding another reads past
		// where the layout was checked.
		match definition {
			Some(definition) if definition.index() != index.get() => {
				Err(ItemSchemaError::UnsupportedLayout)
			}

			definition => Ok(definition),
		}
	}

	/// The schema's definition with the name, as [`ItemDefinition::name`] gives
	/// it, compared ignoring ASCII case as the game's own lookup is, or `None` if
	/// it has none. Should several have the name, the one with the lowest index.
	///
	/// It walks every definition, as [`Self::definitions`] does, so a plugin
	/// looking a name up often keeps the index it finds instead. Fails as
	/// [`Self::definitions`] and [`ItemDefinition::name`] do.
	#[doc(alias("GetItemDefinitionByName"))]
	pub fn definition_by_name(
		self,
		name: &CStr,
	) -> Result<Option<ItemDefinition<'s>>, ItemSchemaError> {
		for definition in self.definitions()? {
			let named = definition
				.name()?
				.is_some_and(|own| own.to_bytes().eq_ignore_ascii_case(name.to_bytes()));

			if named {
				return Ok(Some(definition));
			}
		}

		Ok(None)
	}

	/// Every definition of the schema, in order of their index, read from its
	/// sorted map of them (`m_mapItemsSorted`).
	///
	/// The map is checked on each call, as the
	/// [module documentation](crate::tf2::item_schema#layout) describes: this
	/// fails with [`ItemSchemaError::UnsupportedLayout`] if it is not laid out as
	/// the SDK's headers say, and as [`Self::definition`] does otherwise. Each
	/// call reads the whole map, which holds over ten thousand definitions.
	#[doc(alias("m_mapItemsSorted", "GetSortedItemDefinitionMap"))]
	pub fn definitions(self) -> Result<Vec<ItemDefinition<'s>>, ItemSchemaError> {
		// SAFETY: `Server::new` guarantees the game server module stays loaded
		// through the callback this schema is scoped to, on the main thread.
		let (schema, default) = unsafe {
			(
				self.generation.schema()?,
				self.generation.default_definition()?,
			)
		};

		let lookup = |index| {
			self.find(index)
				.ok()
				.flatten()
				.map(|definition| definition.raw)
		};

		// SAFETY: The schema is the game's live one, which only the game changes,
		// when it applies a newer one at a level change. The default definition is
		// the one the game's lookup gives, and the lookup is the game's.
		let sorted = unsafe { item_schema::sorted_definitions(schema, default, &lookup) }
			.ok_or(ItemSchemaError::UnsupportedLayout)?;

		// The game's own lookup, through another map, must find the first, middle
		// and last of them too.
		let samples = [sorted.first(), sorted.get(sorted.len() / 2), sorted.last()];

		for &(index, raw) in samples.into_iter().flatten() {
			if self.find(index)?.map(|definition| definition.raw) != Some(raw) {
				return Err(ItemSchemaError::UnsupportedLayout);
			}
		}

		Ok(sorted
			.into_iter()
			.map(|(_, raw)| ItemDefinition::new(raw))
			.collect())
	}

	/// Looks the definition up, before the layout is known to be checked.
	fn find(self, index: u16) -> Result<Option<ItemDefinition<'s>>, ItemSchemaError> {
		// SAFETY: `Server::new` guarantees the game server module stays loaded
		// through the callback this schema is scoped to, on the main thread.
		match unsafe { self.generation.definition(index) } {
			Ok(raw) => Ok(Some(ItemDefinition::new(raw))),
			Err(ItemGenerationError::UnknownDefinition) => Ok(None),
			Err(error) => Err(error.into()),
		}
	}
}

/// What [`ItemSchema::probe_models`] read of one checked definition.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProbe {
	/// The definition's index.
	pub index: u16,

	/// The class whose model was read.
	pub class: PlayerClass,

	/// The model the shipped schema gives.
	pub expected: &'static CStr,

	/// Whether the schema has the definition.
	pub found: bool,

	/// Whether the definition's key values pointer is set.
	pub key_values: bool,

	/// The name of the key values, which should be the index.
	pub name: Option<CString>,

	/// The model read, if the key values are the definition's own.
	pub model: Option<CString>,
}

/// Why the item schema could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ItemSchemaError {
	/// The game's item schema lookup is not found, or the game has no schema
	/// yet.
	#[error(transparent)]
	Generation(#[from] ItemGenerationError),

	/// The server does not run TF2.
	#[error("the item schema is TF2's")]
	NotTf2,

	/// The definitions are not laid out as the generated bindings say.
	#[error("the item schema's definitions are not laid out as the bindings expect")]
	UnsupportedLayout,
}

/// A position in a player's loadout (`loadout_positions_t`), which an item is
/// equipped in, such as a weapon slot or a cosmetic one.
///
/// Its numbers are those of TF2's loadouts, not of [weapon
/// slots](crate::tf2::weapons::WeaponSlot): the Engineer's construction PDA
/// is in [`Self::Pda`] (5), but in weapon slot 3.
#[doc(alias("loadout_positions_t", "LOADOUT_POSITION"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadoutPosition {
	/// `LOADOUT_POSITION_PRIMARY`: 0.
	#[doc(alias("LOADOUT_POSITION_PRIMARY"))]
	Primary,

	/// `LOADOUT_POSITION_SECONDARY`: 1.
	#[doc(alias("LOADOUT_POSITION_SECONDARY"))]
	Secondary,

	/// `LOADOUT_POSITION_MELEE`: 2.
	#[doc(alias("LOADOUT_POSITION_MELEE"))]
	Melee,

	/// `LOADOUT_POSITION_UTILITY`: 3, the PASS Time gun's.
	#[doc(alias("LOADOUT_POSITION_UTILITY"))]
	Utility,

	/// `LOADOUT_POSITION_BUILDING`: 4, the Engineer's builder and the Spy's
	/// sappers.
	#[doc(alias("LOADOUT_POSITION_BUILDING"))]
	Building,

	/// `LOADOUT_POSITION_PDA`: 5, such as the Engineer's construction PDA or
	/// the Spy's disguise kit.
	#[doc(alias("LOADOUT_POSITION_PDA"))]
	Pda,

	/// `LOADOUT_POSITION_PDA2`: 6, such as the Engineer's destruction PDA or
	/// the Spy's watch.
	#[doc(alias("LOADOUT_POSITION_PDA2"))]
	Pda2,

	/// `LOADOUT_POSITION_HEAD`: 7, which the game no longer gives items: it
	/// reads an item's `head` slot as [`Self::Misc`].
	#[doc(alias("LOADOUT_POSITION_HEAD"))]
	Head,

	/// `LOADOUT_POSITION_MISC`: 8, the cosmetics.
	#[doc(alias("LOADOUT_POSITION_MISC"))]
	Misc,

	/// `LOADOUT_POSITION_ACTION`: 9, such as spellbooks and noise makers.
	#[doc(alias("LOADOUT_POSITION_ACTION"))]
	Action,

	/// `LOADOUT_POSITION_MISC2`: 10.
	#[doc(alias("LOADOUT_POSITION_MISC2"))]
	Misc2,

	/// `LOADOUT_POSITION_TAUNT`: 11, the first taunt.
	#[doc(alias("LOADOUT_POSITION_TAUNT"))]
	Taunt,

	/// `LOADOUT_POSITION_TAUNT2`: 12.
	#[doc(alias("LOADOUT_POSITION_TAUNT2"))]
	Taunt2,

	/// `LOADOUT_POSITION_TAUNT3`: 13.
	#[doc(alias("LOADOUT_POSITION_TAUNT3"))]
	Taunt3,

	/// `LOADOUT_POSITION_TAUNT4`: 14.
	#[doc(alias("LOADOUT_POSITION_TAUNT4"))]
	Taunt4,

	/// `LOADOUT_POSITION_TAUNT5`: 15.
	#[doc(alias("LOADOUT_POSITION_TAUNT5"))]
	Taunt5,

	/// `LOADOUT_POSITION_TAUNT6`: 16.
	#[doc(alias("LOADOUT_POSITION_TAUNT6"))]
	Taunt6,

	/// `LOADOUT_POSITION_TAUNT7`: 17.
	#[doc(alias("LOADOUT_POSITION_TAUNT7"))]
	Taunt7,

	/// `LOADOUT_POSITION_TAUNT8`: 18, the last taunt.
	#[doc(alias("LOADOUT_POSITION_TAUNT8"))]
	Taunt8,
}

impl LoadoutPosition {
	/// Every position, in the game's order.
	pub const ALL: [Self; 19] = [
		Self::Primary,
		Self::Secondary,
		Self::Melee,
		Self::Utility,
		Self::Building,
		Self::Pda,
		Self::Pda2,
		Self::Head,
		Self::Misc,
		Self::Action,
		Self::Misc2,
		Self::Taunt,
		Self::Taunt2,
		Self::Taunt3,
		Self::Taunt4,
		Self::Taunt5,
		Self::Taunt6,
		Self::Taunt7,
		Self::Taunt8,
	];

	/// The position with this `loadout_positions_t` number, or `None` for any
	/// other number, including `LOADOUT_POSITION_INVALID` (-1).
	pub const fn from_raw(raw: c_int) -> Option<Self> {
		if raw >= 0 && raw < Self::ALL.len() as c_int {
			Some(Self::ALL[raw as usize])
		} else {
			None
		}
	}

	/// The position's `loadout_positions_t` number.
	pub const fn to_raw(self) -> c_int {
		self as c_int
	}
}

/// The fields of a definition its details are read from, as they are read,
/// before their layout is known to be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawDetails {
	/// `m_vbClassUsability`, a bit per class number.
	classes: u32,

	/// `m_iDefaultLoadoutSlot`.
	default_position: c_int,

	/// `m_unMaxItemLevel`.
	max_level: u8,

	/// `m_unMinItemLevel`.
	min_level: u8,

	/// `m_iLoadoutSlots`, by class number.
	positions: [c_int; 11],

	/// `m_nItemQuality`.
	quality: u8,
}

/// The class the game creates an item of `item_class` as for a player of
/// `class` (`TranslateWeaponEntForClass`): another class for the
/// [item classes it translates](CLASS_ITEM_CLASSES), compared ignoring ASCII
/// case as the game does, or `item_class` itself for any other. `None` for an
/// item class the game translates, but not for `class`.
#[doc(alias("TranslateWeaponEntForClass"))]
fn class_item_class(item_class: &CStr, class: PlayerClass) -> Option<&CStr> {
	let translated = CLASS_ITEM_CLASSES.iter().find(|(generic, _)| {
		generic
			.to_bytes()
			.eq_ignore_ascii_case(item_class.to_bytes())
	});

	match translated {
		Some((_, classes)) => classes[class.to_raw() as usize - 1],
		None => Some(item_class),
	}
}

bitflags::bitflags! {
	/// The visions in which clients draw an item (`TF_VISION_FILTER_*`).
	/// Unknown bits are preserved.
	#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
	pub struct VisionFilter: c_int {
		/// Pyrovision, such as the Pyro's goggles give.
		#[doc(alias("TF_VISION_FILTER_PYRO"))]
		const PYRO = 1 << 0;

		/// Halloween vision, during the Halloween event.
		#[doc(alias("TF_VISION_FILTER_HALLOWEEN"))]
		const HALLOWEEN = 1 << 1;

		/// Romevision, which dresses Mann vs. Machine's robots as Romans.
		#[doc(alias("TF_VISION_FILTER_ROME"))]
		const ROME = 1 << 2;
	}
}

/// Definitions whose occupied and conflicting equip masks independently check
/// the fields' layout and every shipped bit used by staged bot outfits. The
/// schema names whole_head (0), hat (1), face (2), pants (5), shirt (7),
/// disconnected_floating_item (20), and the class-specific Pyro/Demoman head
/// replacements (shared bit 28). Shared aliases are interpreted by class by
/// callers; bit 28 also names other classes' wings, hair, pipe and legs.
const CHECKED_EQUIP_REGIONS: [(u16, EquipRegions); 9] = [
	(18, EquipRegions::from_masks(0, 0)), // Rocket Launcher.
	(49, EquipRegions::from_masks(1 << 1, (1 << 0) | (1 << 1))), // Football Helmet: hat.
	(
		115,
		EquipRegions::from_masks(1 << 0, (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3)),
	), // Halloween Mask: whole_head.
	(
		315,
		EquipRegions::from_masks(1 << 2, (1 << 0) | (1 << 2) | (1 << 3)),
	), // Blighted Beak: face.
	(335, EquipRegions::from_masks(1 << 28, 1 << 28)), // KF Pyro Mask: pyro_head_replacement.
	(446, EquipRegions::from_masks(1 << 7, 1 << 7)), // Fancy Dress Uniform: shirt.
	(738, EquipRegions::from_masks(1 << 20, 1 << 20)), // Pet Balloonicorn: disconnected_floating_item.
	(755, EquipRegions::from_masks(1 << 5, 1 << 5)),   // Texas Half-Pants: pants.
	(31307, EquipRegions::from_masks(1 << 28, 1 << 28)), // Alcoholic Automaton: demo_head_replacement.
];

/// Whether the layout of the definition's equip masks passed its checks.
static EQUIP_REGIONS: OnceLock<bool> = OnceLock::new();

/// Copied equip-region masks from the item schema.
///
/// `regions` names the regions occupied by an item; `conflicts` includes
/// those regions and any others they exclude. Their bit assignments belong
/// to the running schema, so compare masks from that same schema only.
///
/// Zero masks are valid: a definition without equip-region restrictions.
/// An unavailable or unchecked native layout is an error from
/// [`ItemDefinition::equip_regions`], never replaced with zero masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EquipRegions {
	regions: u32,
	conflicts: u32,
}

impl EquipRegions {
	/// Copied masks, whose bit assignments must come from the same schema as
	/// the other masks they will be compared with.
	pub const fn from_masks(regions: u32, conflicts: u32) -> Self {
		Self { regions, conflicts }
	}

	/// The regions the item excludes.
	pub const fn conflicts(self) -> u32 {
		self.conflicts
	}

	/// Whether neither item's occupied regions intersects the other's
	/// exclusions. Checking both directions also handles asymmetric masks.
	pub const fn is_compatible_with(self, other: Self) -> bool {
		self.regions & other.conflicts == 0 && other.regions & self.conflicts == 0
	}

	/// The regions the item occupies.
	pub const fn regions(self) -> u32 {
		self.regions
	}
}

/// Keeps unavailable native metadata distinct from a schema's valid zero
/// masks, and never evaluates the native read before validation succeeds.
fn checked_equip_regions(
	checked: Option<bool>,
	read: impl FnOnce() -> EquipRegions,
) -> Result<EquipRegions, ItemSchemaError> {
	match checked {
		Some(true) => Ok(read()),
		_ => Err(ItemSchemaError::UnsupportedLayout),
	}
}

/// Refuses unavailable item-type metadata before reading native memory;
/// a checked schema's null or empty token remains a valid result.
fn checked_item_type<'s>(
	checked: Option<bool>,
	read: impl FnOnce() -> Option<&'s CStr>,
) -> Result<Option<&'s CStr>, ItemSchemaError> {
	match checked {
		Some(true) => Ok(read()),
		_ => Err(ItemSchemaError::UnsupportedLayout),
	}
}

/// Fails unless the layout of the definitions' strings passed its checks.
fn strings_checked() -> Result<(), ItemSchemaError> {
	match STRINGS.get() {
		Some(true) => Ok(()),
		_ => Err(ItemSchemaError::UnsupportedLayout),
	}
}
