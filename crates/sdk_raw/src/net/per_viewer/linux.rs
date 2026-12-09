//! Resolution in retail TF2's 64-bit Linux `engine_srv.so`, through the
//! mangled symbols of an unstripped build. `SV_WriteEnterPVS` is inlined into
//! `CBaseServer::WriteDeltaEntities` there, and `SV_WritePropsFromPackedEntity`
//! into `SV_DetermineUpdateType`, so the calls are found in those.

use super::EngineSites;
use crate::util::elf::LoadedElf;
use crate::util::{relative, word_at};

/// `SendTable_CalcDelta`.
const CALC_DELTA: &[u8] = b"_Z19SendTable_CalcDeltaPK9SendTablePKviS3_iPiii";

/// `SV_DetermineUpdateType`, a static function.
const DETERMINE_UPDATE_TYPE: &[u8] = b"_ZL22SV_DetermineUpdateTypeR16CEntityWriteInfo";

/// `CGameServer`'s vtable.
const GAME_SERVER_VTABLE: &[u8] = b"_ZTV11CGameServer";

/// `g_PropTypeFns`.
const PROP_TYPE_FNS: &[u8] = b"g_PropTypeFns";

/// The bytes of `g_PropTypeFns`: `DPT_NUMSendPropTypes` entries.
const PROP_TYPE_FNS_LEN: usize = 7 * 72;

/// The bytes before an Itanium vtable's first entry: the offset to the top
/// and the type information.
const VTABLE_HEADER: usize = 16;

/// `SendTable_WriteAllDeltaProps`.
const WRITE_ALL_DELTA_PROPS: &[u8] =
	b"_Z28SendTable_WriteAllDeltaPropsPK9SendTablePKviS3_iiP8bf_write";

/// `CBaseServer::WriteDeltaEntities`.
const WRITE_DELTA_ENTITIES: &[u8] =
	b"_ZN11CBaseServer18WriteDeltaEntitiesEP11CBaseClientP12CClientFrameS3_R8bf_write";

/// The index of `WriteDeltaEntities` among `CGameServer`'s virtual functions,
/// counting the Itanium ABI's two destructors.
const WRITE_DELTA_ENTITIES_SLOT: usize = 40;

/// `SendTable_WritePropList`.
const WRITE_PROP_LIST: &[u8] = b"_Z23SendTable_WritePropListPK9SendTablePKviP8bf_writeiPKii";

/// Resolves the sites in the module containing `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded, with its image mappings
/// unchanged, throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<EngineSites> {
	// SAFETY: As the caller promises.
	let elf = unsafe { LoadedElf::at(address) }.ok()?;

	let write_prop_list = elf.function_address(WRITE_PROP_LIST)?;
	let calc_delta = elf.function_address(CALC_DELTA)?;
	let write_all_delta_props = elf.function_address(WRITE_ALL_DELTA_PROPS)?;

	let (determine, body) = elf.resolve(DETERMINE_UPDATE_TYPE)?;
	let update_call = unique_call(determine, body, write_prop_list)?;

	let (write_delta_entities, body) = elf.resolve(WRITE_DELTA_ENTITIES)?;
	let enter_call = unique_call(write_delta_entities, body, write_all_delta_props)?;

	let (prop_type_fns, size) = elf.resolve_data(PROP_TYPE_FNS)?;

	if size < PROP_TYPE_FNS_LEN {
		return None;
	}

	let (vtable, size) = elf.resolve_data(GAME_SERVER_VTABLE)?;
	let entry = VTABLE_HEADER + WRITE_DELTA_ENTITIES_SLOT * size_of::<usize>();

	if entry + size_of::<usize>() > size {
		return None;
	}

	let delta_entities_entry = vtable + entry;
	let current = word_at(&elf.read(delta_entities_entry, size_of::<usize>())?, 0)?;

	(current == write_delta_entities).then_some(EngineSites {
		write_prop_list,
		calc_delta,
		write_all_delta_props,
		write_delta_entities,
		prop_type_fns,
		update_call,
		enter_call,
		delta_entities_entry,
	})
}

/// The one `call rel32` of `target` in the function at `address` whose body
/// is `body`, or `None` if there is none, or more than one.
fn unique_call(address: usize, body: &[u8], target: usize) -> Option<usize> {
	let mut calls = (0..body.len().saturating_sub(4))
		.filter(|&offset| {
			body[offset] == 0xe8 && relative(address, body, offset + 1) == Some(target)
		})
		.map(|offset| address + offset);

	let call = calls.next()?;

	calls.next().is_none().then_some(call)
}
