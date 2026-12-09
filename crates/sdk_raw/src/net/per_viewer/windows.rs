//! Resolution in retail TF2's 64-bit Windows `engine.dll`, through the code
//! around the two calls patched, which lead to the functions they call.
//!
//! - The call of `SendTable_WritePropList` in `SV_WritePropsFromPackedEntity`
//!   is followed by a test of whether the entity write's properties are culled
//!   (`cmp byte ptr [rbp+...], 0; jnz`).
//! - The call of `SendTable_WriteAllDeltaProps` in `SV_WriteEnterPVS` is
//!   followed by the addition of its result to the client's statistics
//!   (`add [rsi+...], eax`), then a comparison of the frame's entity counts.
//! - `SendTable_WriteAllDeltaProps` calls `SendTable_CalcDelta`, then
//!   `SendTable_WritePropList`, which loads `g_PropTypeFns` into `r15`
//!   before it skips the properties not listed.
//! - `CGameServer`'s vtable, found through its run-time type information,
//!   holds `CBaseServer::WriteDeltaEntities` at index 39.

use super::EngineSites;
use crate::sig;
use crate::util::{Image, SignaturePattern, find_all, pattern, relative, word_at};

/// The prologue of `SendTable_CalcDelta`.
const CALC_DELTA: &[SignaturePattern] =
	&sig![0x48 0x8b 0xc4 0x55 0x41 0x56 0x48 0x8d 0x68 ? 0x48 0x81 0xec 0xb8 0x00 0x00 0x00];

/// The code around the call of `SendTable_WriteAllDeltaProps` in
/// `SV_WriteEnterPVS`, at [`ENTER_CALL_OFFSET`].
const ENTER_CALL: &[SignaturePattern] = &sig![0x89 0x44 0x24 0x28 0x44 0x89 0x44 0x24 0x20 0x44 0x8b 0xc3 0xe8 ? ? ? ? 0x01 0x86 ? ? ? ? 0x8b 0x46 0x24 0x39 0x46 0x28 0x75];

/// Where the call starts in [`ENTER_CALL`].
const ENTER_CALL_OFFSET: usize = 12;

/// The alignment of function entries in the module.
const FUNCTION_ALIGNMENT: usize = 16;

/// The loop of `SendTable_WritePropList` over the listed properties: it
/// compares the next index with the list's (`cmp edi, eax; jnb`), and loads
/// `g_PropTypeFns` (`lea r15, [rip+...]`) at [`PROP_TYPE_FNS_LEA`].
const PROP_TYPE_FNS: &[SignaturePattern] =
	&sig![0x41 0x8b 0x45 0x00 0x3b 0xf8 0x0f 0x83 ? ? ? ? 0x4c 0x8d 0x3d ? ? ? ?];

/// Where the `lea` starts in [`PROP_TYPE_FNS`].
const PROP_TYPE_FNS_LEA: usize = 12;

/// The bytes of `g_PropTypeFns`: `DPT_NUMSendPropTypes` entries.
const PROP_TYPE_FNS_LEN: usize = 7 * 72;

/// The code around the call of `SendTable_WritePropList` in
/// `SV_WritePropsFromPackedEntity`, at [`UPDATE_CALL_OFFSET`].
const UPDATE_CALL: &[SignaturePattern] = &sig![0x4c 0x89 0x6c 0x24 0x28 0x48 0x8b 0xfd 0x4c 0x8b 0x0c 0x2b 0x89 0x44 0x24 0x20 0xe8 ? ? ? ? 0x80 0xbd ? ? ? ? 0x00 0x75];

/// Where the call starts in [`UPDATE_CALL`].
const UPDATE_CALL_OFFSET: usize = 16;

/// The prologue of `SendTable_WriteAllDeltaProps`, which saves registers
/// and probes a stack frame for its 4096 property indices.
const WRITE_ALL_DELTA_PROPS: &[SignaturePattern] = &sig![0x48 0x89 0x5c 0x24 ? 0x48 0x89 0x6c 0x24 ? 0x48 0x89 0x74 0x24 ? 0x48 0x89 0x7c 0x24 ? 0x41 0x56 0xb8 0x40 0x40 0x00 0x00];

/// How many bytes of `SendTable_WriteAllDeltaProps` hold its two calls.
const WRITE_ALL_DELTA_PROPS_LEN: usize = 0xa0;

/// The prologue of `CBaseServer::WriteDeltaEntities`.
const WRITE_DELTA_ENTITIES: &[SignaturePattern] = &sig![0x4c 0x89 0x44 0x24 ? 0x48 0x89 0x54 0x24 ? 0x55 0x53 0x56 0x57 0x41 0x54 0x41 0x55 0x41 0x56 0x41 0x57 0x48 0x8d 0xac 0x24];

/// The index of `WriteDeltaEntities` among `CGameServer`'s virtual functions.
const WRITE_DELTA_ENTITIES_SLOT: usize = 39;

/// How many bytes of `SendTable_WritePropList` are searched for
/// [`PROP_TYPE_FNS`].
const WRITE_PROP_LIST_LEN: usize = 0x580;

/// Resolves the sites in the module containing `address`.
///
/// # Safety
///
/// The module containing `address` stays loaded throughout this call.
pub(super) unsafe fn resolve(address: usize) -> Option<EngineSites> {
	// SAFETY: The caller keeps the module loaded throughout this call.
	let image = unsafe { Image::load(address) }.ok()?;

	resolve_image(&image)
}

/// Resolves the sites in a snapshot of the module.
fn resolve_image(image: &Image) -> Option<EngineSites> {
	let update_call = image.unique(UPDATE_CALL, 1)? + UPDATE_CALL_OFFSET;
	let write_prop_list = image.call(update_call)?;

	let enter_call = image.unique(ENTER_CALL, 1)? + ENTER_CALL_OFFSET;
	let write_all_delta_props = image.call(enter_call)?;

	let body = image.read(write_all_delta_props, WRITE_ALL_DELTA_PROPS_LEN)?;

	if !pattern(body, WRITE_ALL_DELTA_PROPS) {
		return None;
	}

	// `SendTable_WriteAllDeltaProps` calls `SendTable_CalcDelta`, then
	// `SendTable_WritePropList`.
	let calls = (0..body.len().saturating_sub(4))
		.filter(|&offset| body[offset] == 0xe8)
		.filter_map(|offset| relative(write_all_delta_props, body, offset + 1))
		.collect::<Vec<_>>();

	let writes = calls.iter().position(|&call| call == write_prop_list)?;
	let calc_delta = *calls.get(writes.checked_sub(1)?)?;

	if !pattern(image.read(calc_delta, CALC_DELTA.len())?, CALC_DELTA) {
		return None;
	}

	let body = image.read(write_prop_list, WRITE_PROP_LIST_LEN)?;
	let mut loads = find_all(body, PROP_TYPE_FNS);
	let load = loads.next()?;

	if loads.next().is_some() {
		return None;
	}

	let lea = load + PROP_TYPE_FNS_LEA;
	let prop_type_fns = relative(write_prop_list + lea, &body[lea..], 3)?;

	if image.executable(prop_type_fns)
		|| !image.contains(prop_type_fns, PROP_TYPE_FNS_LEN, false, false)
	{
		return None;
	}

	let write_delta_entities = image.unique(WRITE_DELTA_ENTITIES, FUNCTION_ALIGNMENT)?;
	let vtable = image.primary_vtable("CGameServer", WRITE_DELTA_ENTITIES_SLOT)?;
	let delta_entities_entry = vtable + WRITE_DELTA_ENTITIES_SLOT * size_of::<usize>();
	let current = word_at(image.read(delta_entities_entry, size_of::<usize>())?, 0)?;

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
