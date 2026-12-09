//! Values of networked variables that differ by the client receiving them.
//!
//! The engine packs each changed entity once per snapshot, for every client,
//! through its properties' send proxies, so a proxy cannot tell which client
//! it sends to (see [`send_proxies`](crate::send_proxies)). It then writes
//! each client's update on its own, in `CBaseServer::WriteDeltaEntities`
//! (`engine/sv_main.cpp`, `engine/baseserver.cpp`): for an entity the client
//! has, the properties that changed since the client's last snapshot, through
//! `SendTable_WritePropList`; for one entering the client's view, every
//! property that differs from the entity's baseline, through
//! `SendTable_WriteAllDeltaProps`. This module changes those writes:
//!
//! - The game server's `WriteDeltaEntities`, reached through `CGameServer`'s
//!   vtable, records which client it writes for, in a thread-local, since the
//!   engine may write several clients' updates at once on its worker threads
//!   while `sv_parallel_sendsnapshot` is on.
//! - The call of `SendTable_WritePropList` that writes an update of an entity
//!   the client has, and the call of `SendTable_WriteAllDeltaProps` that
//!   writes an entity entering its view, are patched to call this module
//!   through a jump stub near the engine's code.
//! - For an entity a [handler](ViewerHandler) covers, the property is always
//!   written, and the handler may give the value to write in place of the
//!   packed one, which this module encodes through the engine's encoder of the
//!   property's type and splices into a copy of the packed state.
//!
//! Every other write, of SourceTV and the replay system, demos, temporary
//! entities and baselines, is left as it is, or runs the handlers with no
//! viewer.
//!
//! # Sending anew
//!
//! The engine writes nothing for an entity whose packed state did not change
//! since the client's last snapshot. When what a handler gives a client
//! changes while the variable does not, as when the client changes team,
//! change the packed state, such as by sending another value through the
//! property's send proxy.
//!
//! # Threads
//!
//! Handlers run while the engine writes snapshots, on its main thread or its
//! worker threads, so they are [`Send`] and [`Sync`]. Installing, adding and
//! removing happen on the main thread, which never runs while the engine
//! writes snapshots on other threads.

mod state;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

use crate::bitbuf::{BfRead, BfWrite};
use crate::edicts::MAX_EDICTS;
use crate::interfaces::CreateInterfaceFn;
use crate::util::patch::{BytesPatch, BytesPatchError};
use crate::util::stub::JumpStub;
use std::any::Any;
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::io;
use std::mem::{self, offset_of};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// `SendTable_CalcDelta`, which lists the properties that differ between
/// two packed states, and returns how many.
type CalcDeltaFn = unsafe extern "C" fn(
	table: *const sys::SendTable,
	from: *const c_void,
	from_bits: c_int,
	to: *const c_void,
	to_bits: c_int,
	props: *mut c_int,
	max: c_int,
	object_id: c_int,
) -> c_int;

/// The encoder of a property type (`PropTypeFns::Encode`), which writes the
/// value of `variant`.
type EncodeFn = unsafe extern "C" fn(
	object: *const u8,
	variant: *mut sys::DVariant,
	prop: *const sys::SendProp,
	out: *mut sys::bf_write,
	object_id: c_int,
);

/// The skipper of a property type (`PropTypeFns::SkipProp`), which reads past
/// an encoded value.
type SkipPropFn = unsafe extern "C" fn(prop: *const sys::SendProp, input: *mut sys::bf_read);

/// What runs for each write of the property to a client, for an entity the
/// slot covers, on whichever thread the engine writes it. It returns whether
/// it wrote a value to [`ViewerCall::value`] to send in place of the packed
/// one.
///
/// A panic is caught, and sends the packed value.
pub type ViewerHandler = dyn Fn(ViewerCall) -> bool + Send + Sync;

/// `SendTable_WriteAllDeltaProps`, which writes the properties that differ
/// between two packed states, and returns how many.
type WriteAllDeltaPropsFn = unsafe extern "C" fn(
	table: *const sys::SendTable,
	from: *const c_void,
	from_bits: c_int,
	to: *const c_void,
	to_bits: c_int,
	object_id: c_int,
	out: *mut sys::bf_write,
) -> c_int;

/// `CBaseServer::WriteDeltaEntities`, which writes a client's update of the
/// entities.
type WriteDeltaEntitiesFn = unsafe extern "C" fn(
	this: *mut c_void,
	client: *mut c_void,
	to: *mut c_void,
	from: *mut c_void,
	out: *mut sys::bf_write,
);

/// `SendTable_WritePropList`, which writes the properties `check_props`
/// lists from a packed state.
type WritePropListFn = unsafe extern "C" fn(
	table: *const sys::SendTable,
	state: *const c_void,
	bits: c_int,
	out: *mut sys::bf_write,
	object_id: c_int,
	check_props: *const c_int,
	count: c_int,
);

const _: () = {
	assert!(offset_of!(sys::SendTable, m_pPrecalc) == 24);
	assert!(offset_of!(sys::SendProp, m_Type) == 16);
	assert!(size_of::<PropTypeFns>() == 72);
};

/// [`TableIndex::index`] for a table that does not send the property.
const ABSENT: u32 = u32::MAX - 1;

/// The offset of `CBaseClient::m_nEntityIndex`, the entity index of the
/// client's player, after the class's three vtable pointers and
/// `m_nClientSlot`, which both supported engines read
/// `CEntityWriteInfo::m_nClientEntity` from.
const CLIENT_ENTITY_INDEX: usize = 28;

/// The words of the buffer a property's value is encoded into: room for the
/// longest string the engine sends (`DT_MAX_STRING_BUFFERSIZE`, 512 bytes)
/// and its length.
const ENCODE_WORDS: usize = 136;

/// The edicts a slot covers, one bit each.
const ENTITY_WORDS: usize = MAX_EDICTS as usize / 64;

/// The most properties this module can give per-client values to at once.
pub const MAX_PER_VIEWER_PROPS: usize = 8;

/// The offset of the number of flattened properties, the size of the vector
/// at [`PRECALC_PROPS`], after its `CUtlMemory`.
const PRECALC_PROP_COUNT: usize = PRECALC_PROPS + 16;

/// The offset of the flattened properties (`m_Props`, a `CUtlVector` of
/// `const SendProp *`) in `CSendTablePrecalc`, after its vtable pointer and
/// two other vectors: the vector's elements come first.
const PRECALC_PROPS: usize = 72;

/// How many tables each slot remembers the flattened index of its property
/// in.
const TABLE_CACHE: usize = 32;

/// [`TableIndex::index`] while the index is being found.
const UNSET: u32 = u32::MAX;

/// The engine's functions this module calls, stored before any patch is
/// made, and read on any thread.
static CALC_DELTA: AtomicUsize = AtomicUsize::new(0);

/// The patches, while installed.
static INSTALLED: Mutex<Option<Installed>> = Mutex::new(None);

static PROP_TYPE_FNS: AtomicUsize = AtomicUsize::new(0);
static SLOTS: [Slot; MAX_PER_VIEWER_PROPS] = [const { Slot::new() }; MAX_PER_VIEWER_PROPS];
static WRITE_ALL_DELTA_PROPS: AtomicUsize = AtomicUsize::new(0);
static WRITE_DELTA_ENTITIES: AtomicUsize = AtomicUsize::new(0);
static WRITE_PROP_LIST: AtomicUsize = AtomicUsize::new(0);

/// Why a property could not get per-client values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum AddError {
	/// The property is not a single value of a type the engine encodes alone,
	/// such as an array or a nested table.
	#[error("the property is not a single value")]
	NotAValue,

	/// A slot already holds the property.
	#[error("the property already has per-client values")]
	AlreadyAdded,

	/// Every slot is taken.
	#[error("{MAX_PER_VIEWER_PROPS} properties already have per-client values")]
	Full,
}

/// Where the engine's functions and the code patched lie, in a loaded engine
/// module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EngineSites {
	/// `SendTable_WritePropList`.
	pub write_prop_list: usize,

	/// `SendTable_CalcDelta`.
	pub calc_delta: usize,

	/// `SendTable_WriteAllDeltaProps`.
	pub write_all_delta_props: usize,

	/// `CBaseServer::WriteDeltaEntities`.
	pub write_delta_entities: usize,

	/// `g_PropTypeFns`.
	pub prop_type_fns: usize,

	/// The `call` of `SendTable_WritePropList` that writes an update of an
	/// entity a client has, in `SV_WritePropsFromPackedEntity`.
	pub update_call: usize,

	/// The `call` of `SendTable_WriteAllDeltaProps` that writes an entity
	/// entering a client's view, in `SV_WriteEnterPVS`.
	pub enter_call: usize,

	/// The entry of `CGameServer`'s vtable holding `WriteDeltaEntities`.
	pub delta_entities_entry: usize,
}

/// Why the engine's writes could not be changed.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
	/// The engine module is not one whose code this module knows.
	#[error("the engine's entity writes could not be found")]
	Unresolved,

	/// No jump stub could be allocated near the engine's code.
	#[error("no jump stub near the engine's code: {0}")]
	Stub(#[source] io::Error),

	/// The engine's code could not be patched.
	#[error(transparent)]
	Patch(#[from] BytesPatchError),
}

/// The patches [`install`] made, with the stubs they call through, which are
/// pointed back at the engine's functions before the patches are undone.
struct Installed {
	patches: [(BytesPatch, JumpStub, usize); 3],
}

/// `PropTypeFns` from `engine/dt_encode.h`: the functions of one property
/// type, in `g_PropTypeFns`, an array indexed by `SendPropType`.
#[repr(C)]
struct PropTypeFns {
	encode: EncodeFn,

	/// `Decode`, `CompareDeltas`, `FastCopy`, `GetTypeNameString`, `IsZero`,
	/// `DecodeZero` and `IsEncodedZero`.
	others: [*const c_void; 7],

	skip_prop: SkipPropFn,
}

/// A state with a property's value spliced in, and the properties to write.
struct Rewritten {
	/// The spliced state's words and bits, or `None` to write the packed one.
	state: Option<(Vec<u32>, usize)>,

	/// The properties to write, sorted.
	props: Vec<c_int>,
}

/// A property with per-client values, the handler giving them, and the
/// entities it covers.
struct Slot {
	/// The property, or null while the slot is free.
	prop: AtomicPtr<sys::SendProp>,

	/// A leaked `Box<Box<ViewerHandler>>`, or null.
	handler: AtomicPtr<Box<ViewerHandler>>,

	/// How many times the slot was taken.
	generation: AtomicUsize,

	/// The edicts covered, one bit each.
	entities: [AtomicU64; ENTITY_WORDS],

	/// The tables whose flattened index of the property is known.
	tables: [TableIndex; TABLE_CACHE],
}

/// A slot [`add`] took, for [`remove`] and [`set_entity`]. A slot removed and
/// taken again has another ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotId {
	index: usize,
	generation: usize,
}

/// The flattened index of a slot's property in one table.
struct TableIndex {
	table: AtomicPtr<sys::SendTable>,

	/// The index, [`UNSET`] while it is found, or [`ABSENT`].
	index: AtomicU32,
}

/// One write of a covered entity's property to a client.
#[derive(Debug, Clone, Copy)]
pub struct ViewerCall {
	/// The property written.
	pub prop: *const sys::SendProp,

	/// The entity index of the player of the client written to, or 0 for a
	/// write that is no game client's, such as SourceTV's or a demo's.
	pub viewer: c_int,

	/// The edict index of the entity whose property is written.
	pub object_id: c_int,

	/// Where the handler writes the value to send, as the member of the
	/// `DVariant` that matches the property's type: zeroed, with `m_Type` set.
	pub value: *mut sys::DVariant,

	/// Whether the entity enters the client's view with this write, which
	/// carries every property that differs from the entity's baseline: the
	/// client creates the entity, or takes it up again after it lay dormant.
	pub entering: bool,

	/// The table written, whose flattened properties [`Self::written`]
	/// indexes.
	pub table: *const sys::SendTable,

	/// The flattened indices of the properties the engine writes, sorted,
	/// [`Self::written_count`] of them: those that changed since the client's
	/// last update, or differ from the baseline as the entity enters its view.
	/// The slots' own properties are added to them after.
	pub written: *const c_int,

	/// How many indices [`Self::written`] holds.
	pub written_count: c_int,
}

thread_local! {
	/// The entity index of the player of the client whose update this thread
	/// writes, or 0.
	static VIEWER: Cell<c_int> = const { Cell::new(0) };
}

impl Slot {
	const fn new() -> Self {
		Self {
			prop: AtomicPtr::new(ptr::null_mut()),
			handler: AtomicPtr::new(ptr::null_mut()),
			generation: AtomicUsize::new(0),
			entities: [const { AtomicU64::new(0) }; ENTITY_WORDS],
			tables: [const { TableIndex::new() }; TABLE_CACHE],
		}
	}

	/// Whether the slot covers the entity at an edict index.
	fn covers(&self, index: usize) -> bool {
		self.entities
			.get(index / 64)
			.is_some_and(|word| word.load(Ordering::Relaxed) & (1 << (index % 64)) != 0)
	}

	/// The flattened index of `prop` in `table`, remembered after the first
	/// search.
	///
	/// # Safety
	///
	/// `table` must be a live table the engine precalculated.
	unsafe fn flat_index(
		&self,
		table: *const sys::SendTable,
		prop: *const sys::SendProp,
	) -> Option<u32> {
		let table_mut = table.cast_mut();

		for entry in &self.tables {
			let current = entry.table.load(Ordering::Acquire);

			if current == table_mut {
				match entry.index.load(Ordering::Acquire) {
					UNSET => break,
					ABSENT => return None,
					index => return Some(index),
				}
			}

			if current.is_null() {
				if entry
					.table
					.compare_exchange(
						ptr::null_mut(),
						table_mut,
						Ordering::AcqRel,
						Ordering::Acquire,
					)
					.is_err()
				{
					// Another thread took the entry; search without remembering.
					break;
				}

				// SAFETY: As the caller promises.
				let index = unsafe { search_flat_index(table, prop) };

				entry
					.index
					.store(index.unwrap_or(ABSENT), Ordering::Release);
				return index;
			}
		}

		// SAFETY: As the caller promises.
		unsafe { search_flat_index(table, prop) }
	}

	/// Forgets the tables searched.
	fn forget_tables(&self) {
		for entry in &self.tables {
			entry.index.store(UNSET, Ordering::Release);
			entry.table.store(ptr::null_mut(), Ordering::Release);
		}
	}

	/// Whether the slot holds `id`'s property.
	fn holds(&self, id: SlotId) -> bool {
		!self.prop.load(Ordering::Acquire).is_null()
			&& self.generation.load(Ordering::Acquire) == id.generation
	}
}

impl SlotId {
	/// The slot's index, below [`MAX_PER_VIEWER_PROPS`].
	pub const fn index(self) -> usize {
		self.index
	}
}

impl TableIndex {
	const fn new() -> Self {
		Self {
			table: AtomicPtr::new(ptr::null_mut()),
			index: AtomicU32::new(UNSET),
		}
	}
}

impl ViewerCall {
	/// The properties the engine writes, as [`Self::written`] lists them.
	///
	/// # Safety
	///
	/// The call must be the one a handler was given, and the iterator used
	/// only while the handler runs.
	pub unsafe fn written_props(&self) -> impl Iterator<Item = *const sys::SendProp> + '_ {
		let count = usize::try_from(self.written_count).unwrap_or(0);

		let list = if self.written.is_null() || count == 0 {
			&[][..]
		} else {
			// SAFETY: As the caller promises, the engine's list of `count`
			// indices lives while the handler runs.
			unsafe { slice::from_raw_parts(self.written, count) }
		};

		list.iter().filter_map(move |&index| {
			let index = u32::try_from(index).ok()?;

			// SAFETY: The engine writes a precalculated table, which lives
			// while the handler runs.
			unsafe { flat_prop(self.table, index) }
		})
	}
}

/// Gives `prop` per-client values: for each write of it to a client, for an
/// entity the slot covers ([`set_entity`]), the property is written, and
/// `handler` may give the value to send.
///
/// # Safety
///
/// - `prop` must point to a live `SendProp` of the loaded game DLL, which
///   stays allocated until the slot is removed.
/// - The call must be made on the server's main thread, while the engine
///   writes no snapshot.
/// - `handler` must only write to [`ViewerCall::value`] a value of the
///   property's type, which the engine can encode, such as a string that lives
///   until the write is done.
pub unsafe fn add(
	prop: NonNull<sys::SendProp>,
	handler: Box<ViewerHandler>,
) -> Result<SlotId, AddError> {
	let prop = prop.as_ptr();

	// SAFETY: The property is live, and its field read without a reference.
	let kind = unsafe { (&raw const (*prop).m_Type).read() };

	if !matches!(
		kind,
		sys::SendPropType_DPT_Int
			| sys::SendPropType_DPT_Float
			| sys::SendPropType_DPT_Vector
			| sys::SendPropType_DPT_VectorXY
			| sys::SendPropType_DPT_String
	) {
		return Err(AddError::NotAValue);
	}

	if SLOTS
		.iter()
		.any(|slot| slot.prop.load(Ordering::Acquire) == prop)
	{
		return Err(AddError::AlreadyAdded);
	}

	let (index, slot) = SLOTS
		.iter()
		.enumerate()
		.find(|(_, slot)| slot.prop.load(Ordering::Acquire).is_null())
		.ok_or(AddError::Full)?;

	for word in &slot.entities {
		word.store(0, Ordering::Relaxed);
	}

	slot.forget_tables();

	let generation = slot.generation.fetch_add(1, Ordering::AcqRel) + 1;

	slot.handler
		.store(Box::into_raw(Box::new(handler)), Ordering::Release);
	slot.prop.store(prop, Ordering::Release);

	Ok(SlotId { index, generation })
}

/// Whether any slot holds a property.
pub fn any_added() -> bool {
	SLOTS
		.iter()
		.any(|slot| !slot.prop.load(Ordering::Acquire).is_null())
}

/// Makes a patch of the `call` at `site`, of `original`, to call `hook`
/// through a stub near it.
///
/// # Safety
///
/// `site` must be a `call rel32` of the loaded engine, which stays loaded
/// while the patch exists, and which no thread runs meanwhile.
unsafe fn call_patch(
	site: usize,
	original: usize,
	hook: usize,
) -> Result<(BytesPatch, JumpStub, usize), InstallError> {
	let address = NonNull::new(ptr::with_exposed_provenance_mut::<u8>(site))
		.ok_or(InstallError::Unresolved)?;

	// SAFETY: As the caller promises, the five bytes are live code.
	let current: [u8; 5] = unsafe { address.as_ptr().cast::<[u8; 5]>().read_unaligned() };
	let target = crate::util::relative(site, &current, 1);

	if current[0] != 0xe8 || target != Some(original) {
		return Err(InstallError::Unresolved);
	}

	let hook =
		NonNull::new(ptr::with_exposed_provenance_mut(hook)).expect("a function is never null");
	let stub = JumpStub::near(hook, site).map_err(InstallError::Stub)?;

	let displacement = (stub.entry().as_ptr().addr() as i64)
		.checked_sub(site as i64 + 5)
		.and_then(|displacement| i32::try_from(displacement).ok())
		.ok_or_else(|| InstallError::Stub(io::ErrorKind::OutOfMemory.into()))?;

	let mut replacement = current;
	replacement[1..].copy_from_slice(&displacement.to_le_bytes());

	// SAFETY: As the caller promises.
	let patch = unsafe { BytesPatch::new(address, Box::new(current), Box::new(replacement)) }
		.ok_or(InstallError::Unresolved)?;

	Ok((patch, stub, original))
}

/// Whether the slot `id` names covers the entity at an edict index.
pub fn covers(id: SlotId, index: usize) -> bool {
	SLOTS
		.get(id.index)
		.is_some_and(|slot| slot.holds(id) && slot.covers(index))
}

/// Drops a panic's payload, whose own drop may panic too.
fn drop_payload(payload: Box<dyn Any + Send>) {
	if let Err(nested) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
		mem::forget(nested);
	}
}

/// Encodes `value`, of `prop`'s type, as the engine does, into its words and
/// bits, or `None` if it does not fit.
///
/// # Safety
///
/// `prop` must be a live property of a single value, and `value` hold a value
/// of its type the engine can encode.
unsafe fn encode(
	prop: *const sys::SendProp,
	value: &mut sys::DVariant,
	object_id: c_int,
) -> Option<(Vec<u32>, usize)> {
	// SAFETY: As the caller promises.
	let fns = prop_type_fns(unsafe { (&raw const (*prop).m_Type).read() })?;

	let mut words = [0_u32; ENCODE_WORDS];
	let mut writer = BfWrite::empty(&mut words);

	// SAFETY: The encoders of single values read only the variant and the
	// property, and write to the buffer within its bytes.
	unsafe { (fns.encode)(ptr::null(), value, prop, writer.as_raw(), object_id) };

	let bits = usize::try_from(writer.cur_bit).ok()?;

	(writer.overflow == 0).then(|| (words[..bits.div_ceil(32)].to_vec(), bits))
}

/// Makes a patch of the vtable entry at `entry`, holding `original`, to
/// hold a stub that jumps to `hook`.
///
/// # Safety
///
/// `entry` must be a vtable entry of the loaded engine, which stays loaded
/// while the patch exists, and which no thread reads meanwhile.
unsafe fn entry_patch(
	entry: usize,
	original: usize,
	hook: usize,
) -> Result<(BytesPatch, JumpStub, usize), InstallError> {
	let address = NonNull::new(ptr::with_exposed_provenance_mut::<u8>(entry))
		.ok_or(InstallError::Unresolved)?;

	// SAFETY: As the caller promises, the entry is live.
	let current = unsafe { address.as_ptr().cast::<usize>().read_unaligned() };

	if current != original {
		return Err(InstallError::Unresolved);
	}

	let hook =
		NonNull::new(ptr::with_exposed_provenance_mut(hook)).expect("a function is never null");
	let stub = JumpStub::new(hook).map_err(InstallError::Stub)?;

	// SAFETY: As the caller promises.
	let patch = unsafe {
		BytesPatch::new(
			address,
			Box::new(current.to_le_bytes()),
			Box::new(stub.entry().as_ptr().addr().to_le_bytes()),
		)
	}
	.ok_or(InstallError::Unresolved)?;

	Ok((patch, stub, original))
}

/// The flattened property at `index` of `table`.
///
/// # Safety
///
/// `table` must be a live table the engine precalculated.
unsafe fn flat_prop(table: *const sys::SendTable, index: u32) -> Option<*const sys::SendProp> {
	// SAFETY: As the caller promises; the fields are read without references.
	unsafe {
		let precalc = (&raw const (*table).m_pPrecalc).read().cast::<u8>();

		if precalc.is_null() {
			return None;
		}

		let props = precalc
			.add(PRECALC_PROPS)
			.cast::<*const *const sys::SendProp>()
			.read();
		let count = precalc.add(PRECALC_PROP_COUNT).cast::<c_int>().read();

		(!props.is_null() && (index as i64) < i64::from(count))
			.then(|| props.add(index as usize).read())
	}
}

/// The engine's function stored in `address`, as `F`.
///
/// # Safety
///
/// `address` must hold the address of a function of type `F`.
unsafe fn function<F: Copy>(address: &AtomicUsize) -> F {
	let address = address.load(Ordering::Acquire);

	assert!(
		address != 0,
		"the engine's function is stored before any patch"
	);

	// SAFETY: As the caller promises; `F` is a function pointer.
	unsafe { mem::transmute_copy::<usize, F>(&address) }
}

/// Patches the engine module whose `CreateInterface` export is `factory`, so
/// that its writes of entities to clients go through this module. Does
/// nothing if already installed.
///
/// # Safety
///
/// - `factory` must be the engine module's `CreateInterface` export, which
///   stays loaded until [`uninstall`].
/// - The call must be made on the server's main thread, while the engine
///   writes no snapshot.
/// - [`uninstall`] must run before this library unloads.
pub unsafe fn install(factory: CreateInterfaceFn) -> Result<(), InstallError> {
	let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);

	if installed.is_some() {
		return Ok(());
	}

	// SAFETY: As the caller promises.
	let sites = unsafe { resolve(factory) }.ok_or(InstallError::Unresolved)?;

	CALC_DELTA.store(sites.calc_delta, Ordering::Release);
	PROP_TYPE_FNS.store(sites.prop_type_fns, Ordering::Release);
	WRITE_ALL_DELTA_PROPS.store(sites.write_all_delta_props, Ordering::Release);
	WRITE_DELTA_ENTITIES.store(sites.write_delta_entities, Ordering::Release);
	WRITE_PROP_LIST.store(sites.write_prop_list, Ordering::Release);

	// SAFETY: The sites were resolved in the loaded engine, which the caller
	// keeps loaded, and no thread runs them meanwhile.
	let mut patches = unsafe {
		[
			call_patch(
				sites.update_call,
				sites.write_prop_list,
				write_prop_list as *const () as usize,
			)?,
			call_patch(
				sites.enter_call,
				sites.write_all_delta_props,
				write_all_delta_props as *const () as usize,
			)?,
			entry_patch(
				sites.delta_entities_entry,
				sites.write_delta_entities,
				write_delta_entities as *const () as usize,
			)?,
		]
	};

	for (patch, _, _) in &mut patches {
		// SAFETY: As above. A failure drops the patches, which undoes those
		// made.
		unsafe { patch.enable() }?;
	}

	*installed = Some(Installed { patches });
	Ok(())
}

/// Whether the slot `id` names holds a property.
pub fn is_added(id: SlotId) -> bool {
	SLOTS.get(id.index).is_some_and(|slot| slot.holds(id))
}

/// Whether [`install`] patched the engine, and [`uninstall`] has not undone
/// it since.
pub fn is_installed() -> bool {
	INSTALLED
		.lock()
		.unwrap_or_else(PoisonError::into_inner)
		.is_some()
}

/// The functions of property type `kind`, or `None` for a type that has no
/// single encoded value.
fn prop_type_fns(kind: sys::SendPropType) -> Option<&'static PropTypeFns> {
	let fns = PROP_TYPE_FNS.load(Ordering::Acquire);

	if fns == 0 || !(sys::SendPropType_DPT_Int..sys::SendPropType_DPT_DataTable).contains(&kind) {
		return None;
	}

	// SAFETY: `g_PropTypeFns` is an array of `DPT_NUMSendPropTypes` entries in
	// the loaded engine, which never change.
	Some(unsafe { &*ptr::with_exposed_provenance::<PropTypeFns>(fns).add(kind as usize) })
}

/// Frees the slot `id` names and its handler. Does nothing to a slot removed
/// since, even if taken again.
///
/// # Safety
///
/// The call must be made on the server's main thread, while the engine
/// writes no snapshot.
pub unsafe fn remove(id: SlotId) {
	let Some(slot) = SLOTS.get(id.index).filter(|slot| slot.holds(id)) else {
		return;
	};

	slot.prop.store(ptr::null_mut(), Ordering::Release);

	for word in &slot.entities {
		word.store(0, Ordering::Relaxed);
	}

	let handler = slot.handler.swap(ptr::null_mut(), Ordering::AcqRel);

	if !handler.is_null() {
		// SAFETY: `add` leaked the box, and the swap took it out of the slot,
		// so it is dropped once, while no write runs it, as the caller
		// promises.
		let handler = unsafe { Box::from_raw(handler) };

		if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(handler))) {
			drop_payload(payload);
		}
	}
}

/// Finds where the engine's functions and the code to patch lie in the
/// engine module whose `CreateInterface` export is `factory`, or `None` if
/// it is not one whose code this module knows.
///
/// # Safety
///
/// `factory` must be the `CreateInterface` export of a module that stays
/// loaded, with its image mappings unchanged, for the whole call.
pub unsafe fn resolve(factory: CreateInterfaceFn) -> Option<EngineSites> {
	// SAFETY: As the caller promises.
	unsafe { platform::resolve(factory as usize) }
}

/// The state and properties to write for a covered entity, or `None` to
/// write what the engine gave.
///
/// # Safety
///
/// The arguments but `entering` must be those the engine passed to
/// `SendTable_WritePropList`.
unsafe fn rewrite(
	table: *const sys::SendTable,
	state: *const c_void,
	bits: c_int,
	object_id: c_int,
	props: *const c_int,
	count: c_int,
	entering: bool,
) -> Option<Rewritten> {
	let entity = usize::try_from(object_id).ok()?;

	if table.is_null() || state.is_null() || !SLOTS.iter().any(|slot| slot.covers(entity)) {
		return None;
	}

	let bits = usize::try_from(bits).ok()?;
	let count = usize::try_from(count).ok()?;

	// SAFETY: The engine's packed state holds its bits, padded to whole words,
	// and its list holds `count` indices.
	let (packed, list) = unsafe {
		(
			slice::from_raw_parts(state.cast::<u8>(), bits.div_ceil(32) * 4),
			if count == 0 {
				&[][..]
			} else {
				slice::from_raw_parts(props, count)
			},
		)
	};

	let viewer = VIEWER.get();
	let mut spliced: Option<(Vec<u32>, usize)> = None;
	let mut written: Option<Vec<c_int>> = None;

	for slot in SLOTS.iter().filter(|slot| slot.covers(entity)) {
		let prop = slot.prop.load(Ordering::Acquire);
		let handler = slot.handler.load(Ordering::Acquire);

		if prop.is_null() || handler.is_null() {
			continue;
		}

		// SAFETY: The engine writes a precalculated table.
		let Some(flat) = (unsafe { slot.flat_index(table, prop) }) else {
			continue;
		};

		let words;
		let (data, data_bits) = match &spliced {
			Some((spliced, spliced_bits)) => {
				// SAFETY: A slice of `u32` is readable as its bytes.
				words = unsafe {
					slice::from_raw_parts(spliced.as_ptr().cast::<u8>(), size_of_val(&spliced[..]))
				};
				(words, *spliced_bits)
			}

			None => (packed, bits),
		};

		// SAFETY: The table is precalculated, and the data padded to words.
		let Some(range) = state::find_value(data, data_bits, flat, |index, position| unsafe {
			skip_value(table, index, data, data_bits, position)
		}) else {
			continue;
		};

		written = Some(state::with_index(
			written.as_deref().unwrap_or(list),
			flat as c_int,
		));

		// SAFETY: A `DVariant` of zeros is a valid value of every member.
		let mut value: sys::DVariant = unsafe { mem::zeroed() };

		// SAFETY: The property is live.
		value.m_Type = unsafe { (&raw const (*prop).m_Type).read() };

		let call = ViewerCall {
			prop,
			viewer,
			object_id,
			value: &raw mut value,
			entering,
			table,
			written: list.as_ptr(),
			written_count: list.len() as c_int,
		};

		// SAFETY: `add` leaked the box, which `remove` frees only while no
		// write runs.
		let replace = catch_unwind(AssertUnwindSafe(|| unsafe { (*handler)(call) }));

		let replace = match replace {
			Ok(replace) => replace,

			Err(payload) => {
				drop_payload(payload);
				false
			}
		};

		if !replace {
			continue;
		}

		// SAFETY: The handler wrote a value of the property's type, as `add`'s
		// caller promised.
		let Some((value_words, value_bits)) = (unsafe { encode(prop, &mut value, object_id) })
		else {
			continue;
		};

		let out = state::splice(data, data_bits, range, &value_words, value_bits);
		let out_bits = out.len();

		spliced = Some((out.into_padded_words(), out_bits));
	}

	written.map(|props| Rewritten {
		state: spliced,
		props,
	})
}

/// Searches `table`'s flattened properties for `prop`.
///
/// # Safety
///
/// `table` must be a live table the engine precalculated.
unsafe fn search_flat_index(
	table: *const sys::SendTable,
	prop: *const sys::SendProp,
) -> Option<u32> {
	// SAFETY: As the caller promises; the fields are read without references.
	unsafe {
		let precalc = (&raw const (*table).m_pPrecalc).read().cast::<u8>();

		if precalc.is_null() {
			return None;
		}

		let props = precalc
			.add(PRECALC_PROPS)
			.cast::<*const *const sys::SendProp>()
			.read();
		let count = usize::try_from(precalc.add(PRECALC_PROP_COUNT).cast::<c_int>().read()).ok()?;

		if props.is_null() || count > state::MAX_PROPS as usize {
			return None;
		}

		slice::from_raw_parts(props, count)
			.iter()
			.position(|&flat| flat == prop)
			.map(|index| index as u32)
	}
}

/// Covers or uncovers the entity at an edict index, and returns whether that
/// changed it. Does nothing for a slot removed since, or an index past the
/// edict table.
pub fn set_entity(id: SlotId, index: usize, covered: bool) -> bool {
	let Some(word) = SLOTS
		.get(id.index)
		.filter(|slot| slot.holds(id))
		.and_then(|slot| slot.entities.get(index / 64))
	else {
		return false;
	};

	let bit = 1 << (index % 64);

	let previous = if covered {
		word.fetch_or(bit, Ordering::Relaxed)
	} else {
		word.fetch_and(!bit, Ordering::Relaxed)
	};

	(previous & bit != 0) != covered
}

/// Skips the value of the property at flattened `index` of `table`, which
/// starts at `position` in the first `bits` bits of `data`, through the
/// engine's skipper of its type, and returns where it ends.
///
/// # Safety
///
/// `table` must be a live table the engine precalculated, and `data` padded
/// for the engine's reads, which read whole 32-bit words.
unsafe fn skip_value(
	table: *const sys::SendTable,
	index: u32,
	data: &[u8],
	bits: usize,
	position: usize,
) -> Option<usize> {
	// SAFETY: As the caller promises.
	let prop = unsafe { flat_prop(table, index) }?;

	// SAFETY: The engine's flattened properties are live statics.
	let fns = prop_type_fns(unsafe { (&raw const (*prop).m_Type).read() })?;

	let mut reader = BfRead {
		data: data.as_ptr(),
		data_bytes: c_int::try_from(data.len()).ok()?,
		data_bits: c_int::try_from(bits).ok()?,
		cur_bit: c_int::try_from(position).ok()?,
		overflow: 0,
		assert_on_overflow: 0,
		debug_name: BfWrite::DEBUG_NAME.as_ptr(),
	};

	// SAFETY: The skipper reads the buffer within its bytes, as the caller
	// promises they are readable.
	unsafe { (fns.skip_prop)(prop, reader.as_raw()) };

	(reader.overflow == 0)
		.then(|| usize::try_from(reader.cur_bit).ok())
		.flatten()
}

/// Undoes [`install`]'s patches, and frees every slot. A stub whose patch
/// another component changed since is left in place, jumping to the
/// engine's function, and the first such failure is returned.
///
/// # Safety
///
/// The call must be made on the server's main thread, while the engine
/// writes no snapshot.
pub unsafe fn uninstall() -> Result<(), BytesPatchError> {
	let Some(Installed { patches }) = INSTALLED
		.lock()
		.unwrap_or_else(PoisonError::into_inner)
		.take()
	else {
		return Ok(());
	};

	let mut result = Ok(());

	for (mut patch, stub, original) in patches {
		if let Some(original) = NonNull::new(ptr::with_exposed_provenance_mut(original)) {
			stub.retarget(original);
		}

		// SAFETY: As the caller promises, no thread runs the patched code.
		if let Err(error) = unsafe { patch.restore() } {
			result = result.and(Err(error));
		}
	}

	for (index, slot) in SLOTS.iter().enumerate() {
		let id = SlotId {
			index,
			generation: slot.generation.load(Ordering::Acquire),
		};

		// SAFETY: As the caller promises.
		unsafe { remove(id) };
	}

	result
}

/// Called in place of `SendTable_WriteAllDeltaProps` where the engine writes
/// an entity entering a client's view: lists the properties that differ from
/// the baseline, as the engine's does, and writes them through
/// [`write_prop_list`] for a covered entity.
unsafe extern "C" fn write_all_delta_props(
	table: *const sys::SendTable,
	from: *const c_void,
	from_bits: c_int,
	to: *const c_void,
	to_bits: c_int,
	object_id: c_int,
	out: *mut sys::bf_write,
) -> c_int {
	let covered =
		usize::try_from(object_id).is_ok_and(|entity| SLOTS.iter().any(|slot| slot.covers(entity)));

	if !covered {
		// SAFETY: `install` stored `SendTable_WriteAllDeltaProps`, and the
		// arguments are the engine's.
		return unsafe {
			function::<WriteAllDeltaPropsFn>(&WRITE_ALL_DELTA_PROPS)(
				table, from, from_bits, to, to_bits, object_id, out,
			)
		};
	}

	let mut props = [0 as c_int; state::MAX_PROPS as usize];

	// SAFETY: `install` stored `SendTable_CalcDelta`, and the arguments are the
	// engine's, with room for every property.
	let count = unsafe {
		function::<CalcDeltaFn>(&CALC_DELTA)(
			table,
			from,
			from_bits,
			to,
			to_bits,
			props.as_mut_ptr(),
			props.len() as c_int,
			object_id,
		)
	};

	// SAFETY: As the engine's own function calls it.
	unsafe {
		write_props(
			table,
			to,
			to_bits,
			out,
			object_id,
			props.as_ptr(),
			count,
			true,
		)
	};

	count
}

/// Called in place of the game server's `CBaseServer::WriteDeltaEntities`:
/// records the client written to for this thread's writes.
unsafe extern "C" fn write_delta_entities(
	this: *mut c_void,
	client: *mut c_void,
	to: *mut c_void,
	from: *mut c_void,
	out: *mut sys::bf_write,
) {
	let viewer = if client.is_null() {
		0
	} else {
		// SAFETY: The engine passes a live `CBaseClient`.
		unsafe { client.byte_add(CLIENT_ENTITY_INDEX).cast::<c_int>().read() }
	};

	let previous = VIEWER.replace(viewer);

	// SAFETY: `install` stored `WriteDeltaEntities`, and the arguments are the
	// engine's.
	unsafe { function::<WriteDeltaEntitiesFn>(&WRITE_DELTA_ENTITIES)(this, client, to, from, out) };

	VIEWER.set(previous);
}

/// Called in place of `SendTable_WritePropList` where the engine writes an
/// update of an entity a client has: writes it through [`write_props`].
unsafe extern "C" fn write_prop_list(
	table: *const sys::SendTable,
	state: *const c_void,
	bits: c_int,
	out: *mut sys::bf_write,
	object_id: c_int,
	props: *const c_int,
	count: c_int,
) {
	// SAFETY: The arguments are the engine's.
	unsafe { write_props(table, state, bits, out, object_id, props, count, false) };
}

/// Writes the properties `props` lists of an entity, as
/// `SendTable_WritePropList` does: through [`rewrite`], or as the engine gave
/// them. `entering` tells whether the entity enters the client's view.
///
/// # Safety
///
/// The arguments but `entering` must be those the engine passes to
/// `SendTable_WritePropList`.
#[expect(clippy::too_many_arguments, reason = "the engine's arguments")]
unsafe fn write_props(
	table: *const sys::SendTable,
	state: *const c_void,
	bits: c_int,
	out: *mut sys::bf_write,
	object_id: c_int,
	props: *const c_int,
	count: c_int,
	entering: bool,
) {
	// SAFETY: `install` stored `SendTable_WritePropList`.
	let original: WritePropListFn = unsafe { function(&WRITE_PROP_LIST) };

	// SAFETY: As the caller promises.
	let rewritten = catch_unwind(AssertUnwindSafe(|| unsafe {
		rewrite(table, state, bits, object_id, props, count, entering)
	}));

	let rewritten = match rewritten {
		Ok(rewritten) => rewritten,

		Err(payload) => {
			drop_payload(payload);
			None
		}
	};

	let Some(Rewritten {
		state: spliced,
		props: written,
	}) = rewritten
	else {
		// SAFETY: The arguments are the engine's.
		return unsafe { original(table, state, bits, out, object_id, props, count) };
	};

	let (state, bits) = match &spliced {
		Some((words, spliced_bits)) => (words.as_ptr().cast::<c_void>(), *spliced_bits as c_int),
		None => (state, bits),
	};

	// SAFETY: The state is the engine's or a spliced copy padded to words, and
	// the list holds indices of the table's flattened properties, sorted.
	unsafe {
		original(
			table,
			state,
			bits,
			out,
			object_id,
			written.as_ptr(),
			written.len() as c_int,
		);
	}
}
