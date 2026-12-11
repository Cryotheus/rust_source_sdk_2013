//! Resolution in retail TF2's 64-bit Linux `server_srv.so`, through the symbol
//! of the global `lagcompensation` in an unstripped build.
//!
//! The global points to the manager's `ILagCompensationManager` base, whose
//! vtable must be one of `CLagCompensationManager`'s past the start of the
//! object: the Itanium offset to its top, two slots before its first, is
//! negative, and the `std::type_info` one slot before names the class. The
//! layout is inferred from the SDK's source and the Itanium ABI, not checked
//! against a retail build: a module without the symbol, or whose global points
//! to anything else, is refused.

use super::{
	FINISH_LAG_COMPENSATION_SLOT, IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT,
	START_LAG_COMPENSATION_SLOT,
};

use crate::abi::VTABLE_SLOT_SIZE;
use crate::util::elf::LoadedElf;
use crate::util::{is_executable, word_at};

/// The global interface pointer, whose name the Itanium ABI does not mangle.
const LAG_COMPENSATION: &[u8] = b"lagcompensation";

/// The name the manager's `std::type_info` holds, with its terminator.
const MANAGER_TYPE_NAME: &[u8] = b"23CLagCompensationManager\0";

/// Resolves the interface's vtable from the symbols of the module containing
/// `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded, with its image mappings
/// unchanged, throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<usize> {
	// SAFETY: The caller guarantees the module remains loaded and its image
	// mappings remain valid throughout this snapshot.
	let elf = unsafe { LoadedElf::at(address) }.ok()?;
	let word = |address: usize| {
		elf.read(address, size_of::<usize>())
			.and_then(|bytes| word_at(&bytes, 0))
	};

	let (global, size) = elf.resolve_data(LAG_COMPENSATION)?;

	if size != size_of::<usize>() {
		return None;
	}

	let interface = word(global)?;
	let table = word(interface)?;
	let offset_to_top = word(table.checked_sub(2 * size_of::<usize>())?)? as isize;
	let type_info = word(table.checked_sub(size_of::<usize>())?)?;
	let name = elf.read(
		word(type_info.checked_add(size_of::<usize>())?)?,
		MANAGER_TYPE_NAME.len(),
	)?;

	let code = [
		START_LAG_COMPENSATION_SLOT,
		FINISH_LAG_COMPENSATION_SLOT,
		IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT,
	]
	.into_iter()
	.all(|slot| {
		word(table + slot * VTABLE_SLOT_SIZE).is_some_and(|function| {
			elf.contains(function, 1, true, false) || is_executable(function)
		})
	});

	(offset_to_top < 0 && name == MANAGER_TYPE_NAME && code).then_some(table)
}
