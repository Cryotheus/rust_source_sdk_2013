//! TF2 inventory reads against the generated player layout.

#![cfg(feature = "tf2")]

use source_sdk_2013_raw::tf2::inventory::{CLASSES, class_loadout_changed};
use std::ptr::NonNull;

#[test]
fn loadout_changes_are_per_class_and_require_a_boolean_byte() {
	let mut storage = Box::<sys::CTFPlayer>::new_zeroed();
	let entity = NonNull::from(storage.as_mut()).cast();
	let player = entity.cast::<sys::CTFPlayer>().as_ptr();

	// SAFETY: The zeroed storage has the generated player layout. Only the
	// initialized flag bytes are accessed, including one deliberately invalid
	// byte that must never be read as a Rust bool. No C++ object is created.
	unsafe {
		let flags = &raw mut (*player).m_Inventory.m_bLoadoutChanged;
		flags.cast::<u8>().add(9).write(1);
		flags.cast::<u8>().add(7).write(2);

		assert_eq!(class_loadout_changed(entity, 9), Some(true));
		assert_eq!(class_loadout_changed(entity, 8), Some(false));
		assert_eq!(class_loadout_changed(entity, 7), None);
		assert_eq!(class_loadout_changed(entity, CLASSES), None);
	}
}
