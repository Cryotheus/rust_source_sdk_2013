//! The server's copy of a TF2 player's item server inventory: the items they
//! own and what they equipped for each class, as the game reads it to hand
//! out their loadout.
//!
//! The game fills it as the player connects, from the item server's cache of
//! their items, so it is empty for bots and for players the item server has
//! not answered for. Nothing networks it, and no function the game exports
//! hands it out, so [`PlayerInventory`] reads it at the offsets of the
//! generated layouts (see [`sdk_raw::tf2::inventory`]). As no item a shipped
//! game fixes is in every inventory, it checks the items it reads instead:
//! each must read as the game keeps an item it initialized, and all must be
//! one account's.

use crate::entities::Entity;
use crate::tf2::PlayerClass;
use crate::tf2::item_schema::LoadoutPosition;
use crate::tf2::weapons::ItemDefinitionIndex;
use crate::{Game, Server};
use sdk_raw::tf2::inventory as raw;
use std::ptr::NonNull;

/// Why a player's inventory could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InventoryError {
	/// The server does not run TF2, or the entity is not a TF2 player.
	#[error("the entity is not a TF2 player")]
	NotTfPlayer,

	/// The inventory does not read as the game keeps one, as after a game
	/// update that moved its fields.
	#[error("the player's inventory does not read as TF2 keeps one")]
	UnsupportedLayout,
}

/// One item of a player's inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InventoryItem {
	/// The item's ID on the item server (`m_iItemID`).
	pub id: u64,

	/// The item's definition (`m_iItemDefinitionIndex`).
	pub definition: ItemDefinitionIndex,
}

/// A TF2 player's inventory (`CTFPlayer::m_Inventory`), scoped to one engine
/// callback.
#[derive(Debug, Clone, Copy)]
#[doc(alias("CTFPlayerInventory", "m_Inventory"))]
pub struct PlayerInventory<'s> {
	player: Entity<'s>,
}

impl<'s> PlayerInventory<'s> {
	/// Wraps a player's inventory, or returns [`InventoryError::NotTfPlayer`]
	/// unless the server runs TF2 and `player`'s datamaps include `CTFPlayer`.
	pub fn new(server: Server<'s>, player: Entity<'s>) -> Result<Self, InventoryError> {
		if server.game() != Game::TeamFortress2 || !player.has_data_map_class(c"CTFPlayer") {
			return Err(InventoryError::NotTfPlayer);
		}

		Ok(Self { player })
	}

	/// Whether TF2 has marked the player's loadout for `class` as changed
	/// since it last cleared the change flags. Reading it leaves the flag set.
	///
	/// Fails with [`InventoryError::UnsupportedLayout`] if the flag does not
	/// read as a boolean.
	#[doc(alias("ClassLoadoutHasChanged", "m_bLoadoutChanged"))]
	pub fn class_loadout_changed(self, class: PlayerClass) -> Result<bool, InventoryError> {
		let class =
			usize::try_from(class.to_raw()).map_err(|_| InventoryError::UnsupportedLayout)?;

		// SAFETY: The wrapper checked for a live CTFPlayer. The inventory
		// cannot change during this main-thread read, which makes no game calls.
		unsafe { raw::class_loadout_changed(self.raw(), class) }
			.ok_or(InventoryError::UnsupportedLayout)
	}

	/// The item the player equipped for `class` in `position`, or `None` if
	/// they equipped none of their own there, so that the class's stock item
	/// goes there, or the inventory lacks the item they equipped, as an
	/// inventory the item server has not filled does.
	///
	/// Unlike `CTFPlayerInventory::GetItemInLoadout`, it does not check that
	/// the item's definition fits the position: a caller that cares compares
	/// the definition's own positions.
	///
	/// Fails with [`InventoryError::UnsupportedLayout`] if the inventory does
	/// not read as the game keeps one (see the [module docs](self)).
	#[doc(alias("GetItemInLoadout", "m_LoadoutItems"))]
	pub fn equipped(
		self,
		class: PlayerClass,
		position: LoadoutPosition,
	) -> Result<Option<InventoryItem>, InventoryError> {
		let player = self.raw();
		let class =
			usize::try_from(class.to_raw()).map_err(|_| InventoryError::UnsupportedLayout)?;
		let position =
			usize::try_from(position.to_raw()).map_err(|_| InventoryError::UnsupportedLayout)?;

		// SAFETY: The wrapper checked the entity is a live `CTFPlayer`, and the
		// game does not change its inventory during a callback of ours.
		let Some(id) = (unsafe { raw::loadout_item_id(player, class, position) }) else {
			return Ok(None);
		};

		if id == raw::USE_BASE_ITEM {
			return Ok(None);
		}

		let items = self.items()?;

		Ok(items.into_iter().find(|item| item.id == id))
	}

	/// The items of the player's inventory, as the game lists them.
	///
	/// Fails with [`InventoryError::UnsupportedLayout`] if the inventory does
	/// not read as the game keeps one (see the [module docs](self)).
	#[doc(alias("m_aInventoryItems"))]
	pub fn items(self) -> Result<Vec<InventoryItem>, InventoryError> {
		// SAFETY: As in `equipped`.
		let items = unsafe { raw::items(self.raw()) }.ok_or(InventoryError::UnsupportedLayout)?;
		let account = items.first().map(|item| item.account);

		items
			.into_iter()
			.map(|item| {
				let definition = ItemDefinitionIndex::new(item.definition)
					.filter(|_| item.is_consistent() && Some(item.account) == account);

				definition
					.map(|definition| InventoryItem {
						id: item.id,
						definition,
					})
					.ok_or(InventoryError::UnsupportedLayout)
			})
			.collect()
	}

	/// The player, as the raw pointer the inventory is read from.
	fn raw(self) -> NonNull<crate::sys::CBaseEntity> {
		// SAFETY: An entity wraps a live, non-null pointer.
		unsafe { NonNull::new_unchecked(self.player.as_ptr()) }
	}
}
