//! Resolution in retail TF2's 64-bit Windows `server.dll`, through the run-time
//! type information of `CLagCompensationManager`.
//!
//! The class has two vtables: its primary one, at the start of the object,
//! for `CAutoGameSystemPerFrame`, and `ILagCompensationManager`'s, 24 bytes
//! into it in the retail build. The interface's is the one table past the
//! start, and each of its three slots must hold code: the module's, or a hook
//! library's trampoline in its place.

use super::{
	FINISH_LAG_COMPENSATION_SLOT, IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT, MANAGER_CLASS,
	START_LAG_COMPENSATION_SLOT,
};

use crate::abi::VTABLE_SLOT_SIZE;
use crate::util::{Image, is_executable, word_at};

/// Resolves the interface's vtable in the module containing `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<usize> {
	// SAFETY: The caller keeps the module loaded throughout this call.
	let image = unsafe { Image::load(address) }.ok()?;

	resolve_image(&image)
}

/// Resolves the interface's vtable in a snapshot of the module.
fn resolve_image(image: &Image) -> Option<usize> {
	let tables = image.vtables(MANAGER_CLASS, IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT);
	let mut past_start = tables.iter().filter(|(offset, _)| *offset != 0);

	let (Some(&(_, table)), None) = (past_start.next(), past_start.next()) else {
		return None;
	};

	[
		START_LAG_COMPENSATION_SLOT,
		FINISH_LAG_COMPENSATION_SLOT,
		IS_CURRENTLY_DOING_LAG_COMPENSATION_SLOT,
	]
	.into_iter()
	.all(|slot| {
		table
			.checked_add(slot * VTABLE_SLOT_SIZE)
			.and_then(|entry| image.read(entry, VTABLE_SLOT_SIZE))
			.and_then(|bytes| word_at(bytes, 0))
			.is_some_and(|function| image.executable(function) || is_executable(function))
	})
	.then_some(table)
}
