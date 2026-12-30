//! Values of networked variables that differ by the client receiving them.
//!
//! The engine packs a changed entity once per snapshot, for every client, so
//! a [`SendProxyOverride`](crate::send_proxies::SendProxyOverride) sends every
//! client the same value. A [`PerViewerOverride`] instead changes what the
//! engine writes to each client: for each entity it covers, every update of
//! the entity a client receives carries the property, with the value the
//! callback gives for that client, or the packed one. The server, bots and
//! other plugins keep going by the variable as the game set it.
//!
//! The engine's writes are patched while any override exists, as
//! [`sdk_raw::net::per_viewer`] describes, only in engines whose code it
//! knows: retail TF2's 64-bit Windows `engine.dll`, and its Linux
//! `engine_srv.so` with its symbols.
//!
//! # Threads
//!
//! Callbacks run while the engine writes snapshots, on its main thread or,
//! while `sv_parallel_sendsnapshot` is on, on its worker threads. They are
//! therefore [`Send`] and [`Sync`], and read what they need from atomics,
//! such as an [`EntityValues`](crate::send_proxies::EntityValues) table, which
//! the plugin writes on the main thread.
//!
//! # Sending anew
//!
//! The engine writes nothing of an entity whose packed state did not change
//! since a client's last snapshot. When what the callback gives a client
//! changes while the variable does not, as when the client's player changes
//! team, change the packed state too, such as by sending another value
//! through the property's send proxy for a while.
//!
//! # Triggers
//!
//! The client sets some things up from an entity's state once, such as
//! effects drawn in its team's colours as they start, and keeps them while
//! the property changes after. An override installed
//! [with triggers](PerViewerOverride::install_with_triggers) tells its
//! callback when a write carries any of them, or brings the entity into the
//! client's view, so that it can send the value such setups should see.
//!
//! # SourceTV
//!
//! SourceTV writes the frames it keeps late, by `tv_delay` (30 seconds by
//! default), with no viewer ([`Viewed::viewer`]), while an override covers
//! what an edict holds now: the frame may hold another entity there, which
//! the game freed and gave the edict again meanwhile. An entity covered by
//! [`PerViewerOverride::cover`] is changed only in writes of its class; one
//! covered by [`PerViewerOverride::set_entity`], in writes of any. Within the
//! class, a [key](PerViewerOverride::install_many_keyed), such as the model,
//! tells the callback which entity the frame holds. Values a callback reads
//! from its tables are those of now, not of the frame.
//!
//! # Restoring
//!
//! Dropping the last override undoes the patches. A plugin drops its
//! overrides before it unloads, or calls [`restore_all`].

use crate::NotThreadSafe;
use crate::Server;
use crate::datatables::{PropKind, SendProp};
use crate::entities::Entity;
use crate::send_proxies::SentValue;
use sdk_raw::net::per_viewer::{self as raw, AddError, InstallError, SlotId, ViewerCall};
use std::ffi::c_int;
use std::marker::PhantomData;
use std::num::NonZeroUsize;
use std::ptr::NonNull;

pub use sdk_raw::net::per_viewer::MAX_PER_VIEWER_PROPS;

/// Why a property could not get per-client values.
#[derive(Debug, thiserror::Error)]
pub enum PerViewerError {
	/// The property is neither a single value nor an array of a fixed number
	/// of them, such as a nested table.
	#[error("`{name}` is {kind}, which has no value to send of its own")]
	NotAValue {
		/// The property's name.
		name: String,

		/// The type the property is networked as.
		kind: PropKind,
	},

	/// The property already has per-client values from this plugin, or is
	/// given twice.
	#[error("`{name}` already has per-client values")]
	AlreadyOverridden {
		/// The property's name, or the names of the properties given.
		name: String,
	},

	/// No property was given.
	#[error("no property was given per-client values")]
	NoProps,

	/// The plugin's [`MAX_PER_VIEWER_PROPS`] overrides are all installed.
	#[error("all {MAX_PER_VIEWER_PROPS} per-client overrides are installed")]
	Full,

	/// The engine's writes could not be patched.
	#[error("the engine's entity writes could not be patched: {0}")]
	Install(#[source] InstallError),
}

/// A property with per-client values, until dropped.
///
/// The override covers no entity until [`Self::set_entity`] covers it. It
/// holds no scope, so it can live across callbacks, such as in a `static` or
/// a plugin's state, but it is dropped on the main thread it was installed
/// on.
#[must_use = "dropping the override ends the per-client values at once"]
#[derive(Debug)]
pub struct PerViewerOverride {
	id: SlotId,
	prop: NonNull<sys::SendProp>,
	_not_thread_safe: NotThreadSafe,
}

impl PerViewerOverride {
	/// Gives `prop` per-client values: for each update a client receives of
	/// an entity the override covers, the property is written, with what
	/// `callback` returns for that write, or the packed value for `None`. A
	/// value of another type than the property's is not sent, and neither is
	/// a value after the callback panics.
	///
	/// For a [`PropKind::Array`] property of a fixed number of elements, such as
	/// a ragdoll's `m_ragPos`, the callback gives a value for each element, which
	/// [`Viewed::element`] tells apart, in turn: the array is sent with them only
	/// if it gives each one, and as it was packed once it returns `None`.
	///
	/// The callback runs for every write of a covered entity to every client,
	/// on any thread, as the [module](self) describes, so it should be cheap.
	///
	/// Fails if the property is neither, if this plugin already
	/// gives it per-client values or has installed [`MAX_PER_VIEWER_PROPS`]
	/// overrides, or if the engine's writes cannot be patched.
	pub fn install<F>(
		server: Server<'_>,
		prop: SendProp<'_>,
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		Self::install_with_triggers(server, prop, &[], callback)
	}

	/// Installs as [`Self::install_many`] does, with `triggers` as
	/// [`Self::install_with_triggers`] takes them, and `key` as
	/// [`Self::install_many_keyed`] takes it.
	fn install_any<F>(
		server: Server<'_>,
		props: &[SendProp<'_>],
		triggers: &[SendProp<'_>],
		key: Option<SendProp<'_>>,
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		let mut trigger_props = Vec::new();

		for &trigger in triggers {
			collect_props(trigger, &mut trigger_props);
		}

		trigger_props.sort_unstable();
		trigger_props.dedup();

		let names = || {
			props
				.iter()
				.map(|prop| prop.name().to_string_lossy())
				.collect::<Vec<_>>()
				.join(", ")
		};

		if props.is_empty() {
			return Err(PerViewerError::NoProps);
		}

		if let Some(key) = key
			&& key.kind() != PropKind::Int
		{
			return Err(PerViewerError::NotAValue {
				name: key.name().to_string_lossy().into_owned(),
				kind: key.kind(),
			});
		}

		let mut kinds = Vec::with_capacity(props.len());

		for &prop in props {
			// An array is sent a value for each of its elements.
			let kind = prop
				.array_prop()
				.filter(|_| prop.kind() == PropKind::Array)
				.map_or(prop.kind(), SendProp::kind);

			if !SentValue::sendable(kind) {
				return Err(PerViewerError::NotAValue {
					name: prop.name().to_string_lossy().into_owned(),
					kind,
				});
			}

			kinds.push(kind);
		}

		// SAFETY: The engine factory's module is the loaded engine, which stays
		// loaded while the plugin runs. A `Server` is only made on the main
		// thread, which never runs while the engine writes snapshots. The last
		// override's drop, or `restore_all`, undoes the patches before the
		// plugin unloads.
		unsafe { raw::install(server.engine_factory().as_raw()) }
			.map_err(PerViewerError::Install)?;

		let handler = move |call: ViewerCall| {
			let Ok(entity_index) = usize::try_from(call.object_id) else {
				return false;
			};

			let Some(&kind) = usize::try_from(call.target)
				.ok()
				.and_then(|target| kinds.get(target))
			else {
				return false;
			};

			// SAFETY: This is the call the handler was given, and the iterator
			// is used while it runs.
			let triggered = call.entering
				|| (!trigger_props.is_empty()
					&& unsafe { call.written_props() }
						.any(|written| trigger_props.binary_search(&written.addr()).is_ok()));

			let viewed = Viewed {
				entity_index,
				viewer: usize::try_from(call.viewer)
					.ok()
					.and_then(NonZeroUsize::new),
				entering: call.entering,
				triggered,
				target: usize::try_from(call.target).unwrap_or(0),
				occurrence: usize::try_from(call.occurrence).unwrap_or(0),
				element: usize::try_from(call.element).unwrap_or(0),
				// SAFETY: As above.
				packed_int: unsafe { call.packed_int() },
				key_int: call.key_int,
			};

			match callback(viewed) {
				Some(value) if value.kind() == kind => {
					// SAFETY: The value is of the property's type, or its elements',
					// which the engine encodes from the variant, and a string is `'static`.
					unsafe { value.write(kind, call.value) };
					true
				}

				_ => false,
			}
		};

		let raw_props = props
			.iter()
			.map(|prop| NonNull::new(prop.as_ptr()).expect("a send property is never null"))
			.collect::<Vec<_>>();

		let raw_key =
			key.map(|key| NonNull::new(key.as_ptr()).expect("a send property is never null"));

		// SAFETY: The properties and the key are the game DLL's send tables',
		// which are statics, and this is the main thread, as above. The handler
		// writes only a value of each property's type, and a `'static` string.
		let id = unsafe { raw::add_many_keyed(&raw_props, raw_key, Box::new(handler)) }.map_err(
			|error| {
				if !raw::any_added() {
					// SAFETY: As above.
					let _ = unsafe { raw::uninstall() };
				}

				match error {
					// An array that tells its length as it is sent, as the kinds of
					// the rest were checked above.
					AddError::NotAValue => PerViewerError::NotAValue {
						name: names(),
						kind: PropKind::Array,
					},
					AddError::AlreadyAdded => PerViewerError::AlreadyOverridden { name: names() },
					AddError::Full => PerViewerError::Full,
				}
			},
		)?;

		Ok(Self {
			id,
			prop: raw_props[0],
			_not_thread_safe: PhantomData,
		})
	}

	/// Gives several properties per-client values through one override,
	/// which takes one of the [`MAX_PER_VIEWER_PROPS`] slots: for each update
	/// a client receives of an entity the override covers, every one of
	/// `props` its class sends is written, with what `callback` returns for it,
	/// which [`Viewed::target`] tells apart, or the packed value for `None`.
	///
	/// A property that a class's table nests several times, as the fields of
	/// `DT_Animationlayer` nest once for each of `m_AnimOverlay`'s layers, is
	/// written at each place, which [`Viewed::occurrence`] tells apart, in the
	/// order the engine flattens the table. For an integer,
	/// [`Viewed::packed_int`] gives the value written at that place, so a
	/// callback can map values without knowing the place.
	///
	/// Fails as [`Self::install`] does, for any of the properties, and if
	/// `props` is empty or holds one property twice.
	pub fn install_many<F>(
		server: Server<'_>,
		props: &[SendProp<'_>],
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		Self::install_many_with_triggers(server, props, &[], callback)
	}

	/// Installs as [`Self::install_many`] does, and has [`Viewed::key_int`] tell
	/// the callback the packed value of the integer property `key` in the state
	/// the engine packed of the entity written, such as its model
	/// (`m_nModelIndex`).
	///
	/// SourceTV writes its frames late, by `tv_delay`, when the edict covered may
	/// hold another entity than it did in the frame: the key tells the entity
	/// covered from others of its class there.
	///
	/// Fails as [`Self::install_many`] does, and if `key` is not an integer.
	pub fn install_many_keyed<F>(
		server: Server<'_>,
		props: &[SendProp<'_>],
		key: SendProp<'_>,
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		Self::install_any(server, props, &[], Some(key), callback)
	}

	/// Installs as [`Self::install_many`] does, with `triggers` as
	/// [`Self::install_with_triggers`] takes them.
	pub fn install_many_with_triggers<F>(
		server: Server<'_>,
		props: &[SendProp<'_>],
		triggers: &[SendProp<'_>],
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		Self::install_any(server, props, triggers, None, callback)
	}

	/// Installs as [`Self::install`] does, and has [`Viewed::triggered`] tell
	/// the callback whether a write carries any of `triggers`, of any class,
	/// or brings the entity into the client's view. A trigger that is a
	/// nested table stands for every property in it.
	pub fn install_with_triggers<F>(
		server: Server<'_>,
		prop: SendProp<'_>,
		triggers: &[SendProp<'_>],
		callback: F,
	) -> Result<Self, PerViewerError>
	where
		F: Fn(Viewed) -> Option<SentValue<'static>> + Send + Sync + 'static,
	{
		Self::install_many_with_triggers(server, &[prop], triggers, callback)
	}

	/// Covers `entity` for the writes of its class only, and returns whether that
	/// changed whether the override covers its edict index, or `false` if its
	/// edict or class cannot be read, when it is not covered.
	///
	/// SourceTV writes its frames late, by `tv_delay`, when the edict may hold
	/// another entity than it did in the frame: one of another class there is
	/// written as the engine packed it. Uncover the entity with
	/// [`Self::set_entity`] as it is removed.
	pub fn cover(&self, entity: Entity<'_>) -> bool {
		let Some(index) = entity
			.edict()
			.and_then(|edict| usize::try_from(edict.index()).ok())
		else {
			return false;
		};
		let Some(table) = entity.server_class().and_then(|class| class.table()) else {
			return false;
		};

		raw::cover_class(self.id, index, table.as_ptr())
	}

	/// Covers the entity at an edict index as [`Self::cover`] does, and returns
	/// whether that changed whether the override covers the index, or `false`
	/// if no entity with a class is there, when it is not covered.
	pub fn cover_index(&self, server: Server<'_>, index: usize) -> bool {
		c_int::try_from(index)
			.ok()
			.zip(server.server_tools().ok())
			.and_then(|(index, tools)| tools.entity_by_index(index))
			.is_some_and(|entity| self.cover(entity))
	}

	/// Whether the override covers the entity at an edict index.
	pub fn covers(&self, index: usize) -> bool {
		raw::covers(self.id, index)
	}

	/// Whether the override still holds its property: not since ended by
	/// [`restore_all`].
	pub fn is_installed(&self) -> bool {
		raw::is_added(self.id)
	}

	/// The property, or the first of several, for low-level interop.
	pub const fn prop_ptr(&self) -> *mut sys::SendProp {
		self.prop.as_ptr()
	}

	/// Covers or uncovers the entity at an edict index, and returns whether
	/// that changed it. A slot keeps covering an index when its entity is
	/// removed, so uncover it then, or as the level ends.
	///
	/// Covering this way covers the index for an entity of any class, which
	/// a frame SourceTV writes late may hold there: prefer [`Self::cover`].
	///
	/// A client that received a value from the callback keeps it until the
	/// entity is written to it again, as the [module](self) describes.
	pub fn set_entity(&self, index: usize, covered: bool) -> bool {
		raw::set_entity(self.id, index, covered)
	}
}

impl Drop for PerViewerOverride {
	fn drop(&mut self) {
		// SAFETY: The override was installed on the main thread, which it never
		// leaves, and which never runs while the engine writes snapshots.
		unsafe {
			raw::remove(self.id);

			if !raw::any_added() {
				let _ = raw::uninstall();
			}
		}
	}
}

/// One write of a covered entity's property to a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Viewed {
	entity_index: usize,
	viewer: Option<NonZeroUsize>,
	entering: bool,
	triggered: bool,
	target: usize,
	occurrence: usize,
	element: usize,
	packed_int: Option<i32>,
	key_int: Option<i32>,
}

impl Viewed {
	/// Which element of an array property is asked for, or 0 for a single
	/// value.
	pub const fn element(self) -> usize {
		self.element
	}

	/// Whether the entity enters the client's view with this write: the
	/// client creates it, or takes it up again after it lay dormant, from every
	/// property this write carries.
	pub const fn entering(self) -> bool {
		self.entering
	}

	/// The edict index of the entity whose property is written.
	pub const fn entity_index(self) -> usize {
		self.entity_index
	}

	/// The packed value of the override's key, for an override
	/// [installed with one](PerViewerOverride::install_many_keyed), in the state
	/// the engine packed of the entity written, as the game set it, before any
	/// override changed it. `None` without a key, or for a class or state that
	/// does not send it.
	pub const fn key_int(self) -> Option<i32> {
		self.key_int
	}

	/// How many times the property written came before this place of it in
	/// the class's flattened table, as
	/// [`PerViewerOverride::install_many`] describes: 0 for a property the
	/// table holds once.
	pub const fn occurrence(self) -> usize {
		self.occurrence
	}

	/// The packed value of an integer property, as the game set it and the
	/// engine encoded it: what the client receives for `None`. `None` for
	/// other types.
	pub const fn packed_int(self) -> Option<i32> {
		self.packed_int
	}

	/// Which property is written: its position among those the override was
	/// installed with, 0 for an override of one.
	pub const fn target(self) -> usize {
		self.target
	}

	/// Whether this write carries any of the override's triggers, or brings
	/// the entity into the client's view (see
	/// [`PerViewerOverride::install_with_triggers`]).
	pub const fn triggered(self) -> bool {
		self.triggered
	}

	/// The entity index of the player of the client written to, or `None` for
	/// a write that is no game client's, such as SourceTV's or a demo's.
	pub const fn viewer(self) -> Option<NonZeroUsize> {
		self.viewer
	}
}

/// Adds the address of `prop`, or of every property a nested table holds,
/// to `props`, as the engine's flattened tables list them.
fn collect_props(prop: SendProp<'_>, props: &mut Vec<usize>) {
	match prop.kind() {
		PropKind::DataTable => {
			if let Some(table) = prop.data_table() {
				for nested in table.props() {
					collect_props(nested, props);
				}
			}
		}

		_ => props.push(prop.as_ptr().addr()),
	}
}

/// Undoes the patches of the engine's writes and ends every override, as a
/// plugin must before its library unloads, when it might not have dropped
/// every [`PerViewerOverride`]. The overrides left do nothing as they drop.
pub fn restore_all(_server: Server<'_>) {
	// SAFETY: A `Server` is only made on the main thread, which never runs
	// while the engine writes snapshots.
	let _ = unsafe { raw::uninstall() };
}
