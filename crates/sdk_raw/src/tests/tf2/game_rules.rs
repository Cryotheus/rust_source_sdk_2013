//! Checks the ABI of the game rules against a retail TF2 server image.

use super::*;
#[cfg(target_os = "linux")]
use crate::util::elf::Elf;

#[cfg(target_os = "linux")]
#[test]
#[ignore = "set TF2_SERVER_IMAGE to an authorized unstripped retail server_srv.so for binary validation"]
fn retail_game_rules_slots() {
	let bytes =
		std::fs::read(std::env::var_os("TF2_SERVER_IMAGE").expect("TF2_SERVER_IMAGE")).unwrap();
	let elf = Elf::new(&bytes).unwrap();
	let (table, _) = elf.data_symbol(b"_ZTV12CTFGameRules").unwrap();

	let methods: [(usize, &[u8]); 4] = [
		(
			NETPROP_DATA_MAP_SLOT,
			b"_ZN12CTFGameRules17GetNetPropDataMapEv",
		),
		(
			CAN_HAVE_AMMO_SLOT,
			b"_ZN12CTFGameRules11CanHaveAmmoEP20CBaseCombatCharacteri",
		),
		(
			SHOULD_CREATE_ENTITY_SLOT,
			b"_ZN12CTFGameRules18ShouldCreateEntityEPKc",
		),
		(CLEAN_UP_MAP_SLOT, CLEAN_UP_MAP_SYMBOL),
	];

	for (slot, name) in methods {
		// The Itanium address point follows the offset-to-top and RTTI words.
		let entry = table + (slot + 2) * size_of::<usize>();
		let expected = elf.symbol(name).unwrap().0;
		assert_eq!(
			elf.relative_relocation(entry),
			Some(expected),
			"slot {slot}"
		);
	}
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "set TF2_SERVER_IMAGE to an authorized retail server.dll for binary validation"]
fn retail_game_rules_layout() {
	let bytes =
		std::fs::read(std::env::var_os("TF2_SERVER_IMAGE").expect("TF2_SERVER_IMAGE")).unwrap();
	let image = crate::util::pe::from_file(&bytes).unwrap();
	let table = image
		.primary_vtable(GAME_RULES_CLASS, CLEAN_UP_MAP_SLOT)
		.unwrap();

	assert!(windows_netprop_data_map(&image, table).is_some());
	assert!(windows_netprop_data_map(&image, table + size_of::<usize>()).is_none());
}
