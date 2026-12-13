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
//! # Restoring
//!
//! Dropping the last override undoes the patches. A plugin drops its
//! overrides before it unloads, or calls [`restore_all`].

use crate::NotThreadSafe;
use crate::Server;
use crate::datatables::{PropKind, SendProp};
use crate::send_proxies::SentValue;
use sdk_raw::net::per_viewer::{self as raw, AddError, InstallError, SlotId, ViewerCall};
use std::marker::PhantomData;
use std::num::NonZeroUsize;
use std::ptr::NonNull;

pub use sdk_raw::net::per_viewer::MAX_PER_VIEWER_PROPS;

/// Why a property could not get per-client values.
#[derive(Debug, thiserror::Error)]
pub enum PerViewerError {
	/// The property is not a single value, such as an array or a nested table.
	#[error("`{name}` is {kind}, which has no single value to send")]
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
	/// The callback runs for every write of a covered entity to every client,
	/// on any thread, as the [module](self) describes, so it should be cheap.
	///
	/// Fails if the property is not a single value, if this plugin already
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

		let mut kinds = Vec::with_capacity(props.len());

		for &prop in props {
			let kind = prop.kind();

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
				// SAFETY: As above.
				packed_int: unsafe { call.packed_int() },
			};

			match callback(viewed) {
				Some(value) if value.kind() == kind => {
					// SAFETY: The value is of the property's type, which the
					// engine encodes from the variant, and a string is `'static`.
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

		// SAFETY: The properties are the game DLL's send tables', which are
		// statics, and this is the main thread, as above. The handler writes
		// only a value of each property's type, and a `'static` string.
		let id = unsafe { raw::add_many(&raw_props, Box::new(handler)) }.map_err(|error| {
			if !raw::any_added() {
				// SAFETY: As above.
				let _ = unsafe { raw::uninstall() };
			}

			match error {
				AddError::NotAValue => PerViewerError::NoProps,
				AddError::AlreadyAdded => PerViewerError::AlreadyOverridden { name: names() },
				AddError::Full => PerViewerError::Full,
			}
		})?;

		Ok(Self {
			id,
			prop: raw_props[0],
			_not_thread_safe: PhantomData,
		})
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
	packed_int: Option<i32>,
}

impl Viewed {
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
