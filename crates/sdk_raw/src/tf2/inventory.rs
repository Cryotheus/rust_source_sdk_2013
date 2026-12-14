//! Hand-written ABI of the server's copy of a player's inventory: the
//! `CTFPlayerInventory` every `CTFPlayer` holds as `m_Inventory`, which the
//! game fills from the item server's cache of the player's items as they
//! connect. It is read at the offsets of the generated layouts, as nothing
//! networks it and no exported function hands it out.
//!
//! The inventory keeps the player's items as `CEconItemView`s, in
//! `CPlayerInventory::m_aInventoryItems`, and, for each class and loadout
//! position, the ID of the item the player equipped there, in
//! `CTFPlayerInventory::m_LoadoutItems`, or `LOADOUT_SLOT_USE_BASE_ITEM` (0)
//! for the class's stock item. `CTFPlayerInventory::GetItemInLoadout` looks the
//! ID up among the items, as [`loadout_item_id`] and [`items`] let a caller do.
//!
//! Neither field has a value a known item fixes, so a caller checks the items
//! it reads for consistency instead (see [`RawItem::is_consistent`]).

use std::mem::{offset_of, size_of};
use std::ptr::NonNull;

const _: () = {
	assert!(size_of::<sys::itemid_t>() == size_of::<u64>());
	assert!(
		size_of::<[[sys::itemid_t; POSITIONS]; CLASSES]>()
			== size_of::<[[u64; POSITIONS]; CLASSES]>()
	);
};

/// The classes `m_LoadoutItems` has positions for (`LOADOUT_COUNT`), class 0
/// and the account's included.
pub const CLASSES: usize = 11;

/// The offset of `CTFPlayer::m_Inventory` in players.
pub const INVENTORY_OFFSET: usize = offset_of!(sys::CTFPlayer, m_Inventory);

/// The size of one `CEconItemView` in the inventory's list of items.
pub const ITEM_SIZE: usize = size_of::<sys::CEconItemView>();

/// The offset of `CPlayerInventory::m_aInventoryItems` in the inventory, its
/// primary base, which starts it.
pub const ITEMS_OFFSET: usize = offset_of!(sys::CTFPlayerInventory, _base)
	+ offset_of!(sys::CPlayerInventory, m_aInventoryItems);

/// The offset of the per-class flags `CTFPlayerInventory::m_bLoadoutChanged`.
pub const LOADOUT_CHANGED_OFFSET: usize = offset_of!(sys::CTFPlayerInventory, m_bLoadoutChanged);

/// The offset of `CTFPlayerInventory::m_LoadoutItems` in the inventory.
pub const LOADOUT_OFFSET: usize = offset_of!(sys::CTFPlayerInventory, m_LoadoutItems);

/// The most items an inventory is taken to hold, above which its list is
/// taken for something else. TF2's backpacks hold at most 4000.
pub const MOST_ITEMS: usize = 8192;

/// The positions each class has in `m_LoadoutItems`
/// (`CLASS_LOADOUT_POSITION_COUNT`).
pub const POSITIONS: usize = 19;

/// The ID the inventory holds for a position in which the player equipped
/// nothing of their own, so that the class's stock item goes there
/// (`LOADOUT_SLOT_USE_BASE_ITEM`).
pub const USE_BASE_ITEM: u64 = 0;

/// What the inventory says of one of its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawItem {
	/// The item's ID (`m_iItemID`).
	pub id: u64,

	/// The high half of the item's ID, which the game networks
	/// (`m_iItemIDHigh`).
	pub id_high: u32,

	/// The low half of the item's ID (`m_iItemIDLow`).
	pub id_low: u32,

	/// The account of the player who owns the item (`m_iAccountID`).
	pub account: u32,

	/// The item's definition (`m_iItemDefinitionIndex`).
	pub definition: u16,

	/// Whether the game initialized the view (`m_bInitialized`).
	pub initialized: bool,
}

impl RawItem {
	/// Whether the item reads as the game keeps an item it initialized: its ID
	/// matches the halves the game sets with it, and it has a definition. An
	/// item read at offsets other than the game's own would not.
	pub const fn is_consistent(&self) -> bool {
		self.initialized
			&& self.id != 0
			&& self.id == ((self.id_high as u64) << 32 | self.id_low as u64)
			&& self.definition != u16::MAX
	}
}

/// Whether TF2 has marked the loadout of `class` as changed, or `None` for a
/// class out of range or a byte that cannot represent a C++ `bool`.
///
/// # Safety
///
/// `player` is a live `CTFPlayer`, whose inventory nothing changes during the
/// call.
#[doc(alias("ClassLoadoutHasChanged", "m_bLoadoutChanged"))]
pub unsafe fn class_loadout_changed(
	player: NonNull<sys::CBaseEntity>,
	class: usize,
) -> Option<bool> {
	if class >= CLASSES {
		return None;
	}

	// SAFETY: The caller keeps the player live and its inventory unchanged.
	// The generated array has one byte per class. Read it as a byte so any
	// unexpected representation can be rejected before constructing a bool.
	let flag = unsafe {
		player
			.as_ptr()
			.cast::<u8>()
			.byte_add(INVENTORY_OFFSET + LOADOUT_CHANGED_OFFSET + class)
			.read()
	};

	match flag {
		0 => Some(false),
		1 => Some(true),
		_ => None,
	}
}

/// The items of `player`'s inventory, as the game lists them, or `None` if
/// the list does not read as one: its count is negative, over [`MOST_ITEMS`],
/// or it has items but no memory.
///
/// # Safety
///
/// `player` is a live `CTFPlayer`, whose inventory nothing changes during the
/// call.
pub unsafe fn items(player: NonNull<sys::CBaseEntity>) -> Option<Vec<RawItem>> {
	// SAFETY: The caller vouches for the player. The list is a `CUtlVector` at
	// the generated offsets, whose memory holds its count of item views.
	unsafe {
		let list = player
			.as_ptr()
			.cast::<u8>()
			.byte_add(INVENTORY_OFFSET + ITEMS_OFFSET)
			.cast::<sys::CUtlSortVector<
				sys::CUtlVector<sys::CEconItemView, sys::CUtlMemory<sys::CEconItemView>>,
			>>();
		let count = (&raw const (*list)._base.m_Size).read();
		let memory = (&raw const (*list)._base.m_Memory.m_pMemory).read();

		let count = usize::try_from(count)
			.ok()
			.filter(|&count| count <= MOST_ITEMS)?;

		if count > 0 && memory.is_null() {
			return None;
		}

		Some(
			(0..count)
				.map(|index| {
					let item = memory.add(index);

					RawItem {
						id: (&raw const (*item).m_iItemID).read(),
						id_high: (&raw const (*item).m_iItemIDHigh.m_Value).read(),
						id_low: (&raw const (*item).m_iItemIDLow.m_Value).read(),
						account: (&raw const (*item).m_iAccountID.m_Value).read(),
						definition: (&raw const (*item).m_iItemDefinitionIndex.m_Value).read(),
						initialized: (&raw const (*item).m_bInitialized.m_Value)
							.cast::<u8>()
							.read()
							!= 0,
					}
				})
				.collect(),
		)
	}
}

/// The ID of the item `player` equipped for the class numbered `class` in the
/// loadout position numbered `position`, or [`USE_BASE_ITEM`] for the class's
/// stock item, or `None` for a class or position out of range.
///
/// # Safety
///
/// `player` is a live `CTFPlayer`, whose inventory nothing changes during the
/// call.
pub unsafe fn loadout_item_id(
	player: NonNull<sys::CBaseEntity>,
	class: usize,
	position: usize,
) -> Option<u64> {
	if class >= CLASSES || position >= POSITIONS {
		return None;
	}

	// SAFETY: The caller vouches for the player. The loadout is plain data at the
	// generated offsets, and the indices are in range.
	unsafe {
		let loadout = player
			.as_ptr()
			.cast::<u8>()
			.byte_add(INVENTORY_OFFSET + LOADOUT_OFFSET)
			.cast::<[[u64; POSITIONS]; CLASSES]>();

		Some((&raw const (*loadout)[class][position]).read())
	}
}
