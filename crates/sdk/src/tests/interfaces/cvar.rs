//! Tests of `ConVar::quietly`: the flag it clears while its closure runs, and
//! sets back after, on a variable of a mock registry.

use super::*;
use crate::server::Module;
use crate::test_support::interfaces::cvar::{mock_cvar, mock_var};
use crate::test_support::server::{export, mock_server};
use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::ptr::null_mut;

#[test]
fn a_variable_goes_unannounced_only_while_quietly_runs() {
	let scope = ();
	let (var, _) = gravity(&scope, CommandFlags::NOTIFY | CommandFlags::REPLICATED);

	let inside = var.quietly(|| var.flags());

	assert!(!inside.contains(CommandFlags::NOTIFY));
	assert!(inside.contains(CommandFlags::REPLICATED));
	assert!(
		var.flags()
			.contains(CommandFlags::NOTIFY | CommandFlags::REPLICATED)
	);
}

/// `sv_gravity`, marked `flags`, as the registry of a mock server finds it,
/// with the variable itself.
fn gravity(scope: &(), flags: CommandFlags) -> (ConVar<'_>, *mut sys::ConVar) {
	let raw = mock_var(c"sv_gravity", c"800", c"800", flags, null_mut());

	export(
		Module::Engine,
		sdk_raw::interfaces::cvar::VERSION,
		mock_cvar(raw.cast(), vec![raw]),
	);

	let var = mock_server(scope)
		.cvar()
		.unwrap()
		.find_var(c"sv_gravity")
		.unwrap();

	(var, raw)
}

#[test]
fn quietly_keeps_the_flags_added_and_leaves_an_unannounced_variable_so() {
	let scope = ();
	let (var, raw) = gravity(&scope, CommandFlags::REPLICATED);

	// As a change callback adding a flag would.
	let returned = var.quietly(|| {
		// SAFETY: The variable is leaked, and nothing else reads its flags
		// meanwhile.
		unsafe { (*raw)._base.m_nFlags |= CommandFlags::CHEAT.bits() };
		7
	});

	assert_eq!(returned, 7);
	assert_eq!(var.flags(), CommandFlags::REPLICATED | CommandFlags::CHEAT);
}

#[test]
fn quietly_sets_the_flag_back_after_a_panic() {
	let scope = ();
	let (var, _) = gravity(&scope, CommandFlags::NOTIFY);

	let panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
		var.quietly(|| panic!("the closure panics"));
	}));

	assert!(panicked.is_err());
	assert_eq!(var.flags(), CommandFlags::NOTIFY);
}

#[test]
fn a_variable_is_kept_only_if_it_lies_in_the_modules_of_the_factories() {
	/// A variable in this test binary, which holds the mock factories too, as
	/// the engine and the game hold theirs.
	struct Declared(UnsafeCell<MaybeUninit<sys::ConVar>>);

	// SAFETY: Only this test's thread touches it.
	unsafe impl Sync for Declared {}

	static DECLARED: Declared = Declared(UnsafeCell::new(MaybeUninit::uninit()));

	let scope = ();
	let heap = mock_var(c"sv_heap", c"1", c"1", CommandFlags::empty(), null_mut());
	let declared = DECLARED.0.get().cast::<sys::ConVar>();

	// SAFETY: Both are valid for a whole variable, whose only reference to
	// itself is its parent, set to the copy.
	unsafe {
		declared.copy_from_nonoverlapping(
			mock_var(
				c"sv_gravity",
				c"800",
				c"800",
				CommandFlags::empty(),
				null_mut(),
			),
			1,
		);
		(&raw mut (*declared).m_pParent).write(declared);
	}

	export(
		Module::Engine,
		sdk_raw::interfaces::cvar::VERSION,
		mock_cvar(null_mut(), vec![declared, heap]),
	);

	for (name, var, kept) in [
		(c"sv_gravity", declared, declared),
		(c"sv_heap", heap, null_mut()),
		(c"sv_missing", null_mut(), null_mut()),
	] {
		let stock = StockConVar::new(name);

		// The second time, from what was kept.
		for _ in 0..2 {
			let found = stock
				.find(mock_server(&scope))
				.map_or(null_mut(), ConVar::as_ptr);

			assert_eq!(found, var, "{name:?}");
			assert_eq!(stock.kept.load(Ordering::Relaxed), kept, "{name:?}");
		}
	}
}
