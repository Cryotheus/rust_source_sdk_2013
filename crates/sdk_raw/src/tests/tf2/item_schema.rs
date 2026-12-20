//! Walks of hand-built sorted maps of item definitions.

use super::*;
use std::mem::MaybeUninit;
use std::ptr;

/// The node no definition is in, which is free.
const FREE: c_int = 1;

/// The definitions' indices, by node.
const KEYS: [c_int; 5] = [5, 0, 18, 738, 49];

/// A schema whose sorted map holds 5, 18, 49 and 738, stored out of order
/// with a free node among them:
///
/// ```text
///       18 (2)
///      /      \
///   5 (0)    738 (3)
///            /
///        49 (4)
/// ```
struct Schema {
	default: Box<MaybeUninit<sys::CEconItemDefinition>>,
	definitions: Vec<MaybeUninit<sys::CEconItemDefinition>>,
	nodes: Vec<Node>,
	schema: Box<MaybeUninit<sys::CEconItemSchema>>,

	/// The default definition the schema holds.
	stored_default: *mut sys::CEconItemDefinition,

	tree: Tree,
}

impl Schema {
	fn new() -> Self {
		let links = [
			(INVALID, INVALID, 2),
			(FREE, INVALID, INVALID),
			(0, 3, INVALID),
			(4, INVALID, 2),
			(INVALID, INVALID, 3),
		];

		let mut definitions: Vec<_> = KEYS
			.iter()
			.map(|&key| {
				let mut definition = MaybeUninit::<sys::CEconItemDefinition>::zeroed();

				// SAFETY: The definition is allocated, and its index is plain data.
				unsafe { (&raw mut (*definition.as_mut_ptr()).m_nDefIndex).write(key as u16) };

				definition
			})
			.collect();

		let mut nodes: Vec<_> = links
			.into_iter()
			.zip(&mut definitions)
			.zip(KEYS)
			.map(|(((left, right, parent), definition), key)| Node {
				left,
				right,
				parent,
				tag: 0,
				key,
				definition: definition.as_mut_ptr(),
			})
			.collect();

		// Room the tree allocated without using it.
		nodes.extend([nodes[FREE as usize]; 3]);

		let memory = nodes.as_mut_ptr();
		let mut default = Box::new_zeroed();

		let mut schema = Self {
			stored_default: default.as_mut_ptr(),
			default,
			definitions,
			nodes,
			schema: Box::new_zeroed(),
			tree: Tree {
				less: ptr::null(),
				memory,
				allocation_count: 8,
				grow_size: 0,
				root: 2,
				count: 4,
				first_free: FREE,
				last_alloc: 4,
				elements: memory,
			},
		};

		schema.store();
		schema
	}

	/// The definitions the map holds, by index, in order.
	fn expected(&mut self) -> Vec<(u16, NonNull<sys::CEconItemDefinition>)> {
		[0, 2, 4, 3]
			.into_iter()
			.map(|node| {
				(
					KEYS[node] as u16,
					NonNull::new(self.definitions[node].as_mut_ptr()).unwrap(),
				)
			})
			.collect()
	}

	/// The game's lookup: the definition each key names, as the map holds it.
	fn lookup(&mut self) -> impl Fn(u16) -> Option<NonNull<sys::CEconItemDefinition>> + use<> {
		let found: Vec<_> = KEYS
			.iter()
			.zip(&mut self.definitions)
			.map(|(&key, definition)| (key as u16, NonNull::new(definition.as_mut_ptr()).unwrap()))
			.collect();

		move |index| {
			found
				.iter()
				.find(|&&(key, _)| key == index)
				.map(|&(_, definition)| definition)
		}
	}

	/// Writes the tree and the default definition into the schema.
	fn store(&mut self) {
		let schema = self.schema.as_mut_ptr();

		// SAFETY: The schema is allocated, and both fields are plain data.
		unsafe {
			(&raw mut (*schema).m_mapItemsSorted)
				.cast::<Tree>()
				.write(self.tree);
			(&raw mut (*schema).m_pDefaultItemDefinition).write(self.stored_default);
		}
	}

	fn walk(&mut self) -> Option<Vec<(u16, NonNull<sys::CEconItemDefinition>)>> {
		self.store();

		let lookup = self.lookup();

		// SAFETY: The schema, its nodes and its definitions live in `self`.
		unsafe {
			sorted_definitions(
				NonNull::new(self.schema.as_mut_ptr()).unwrap(),
				NonNull::new(self.default.as_mut_ptr()).unwrap(),
				&lookup,
			)
		}
	}
}

#[test]
fn definitions_are_walked_in_order_of_their_index() {
	let mut schema = Schema::new();
	let expected = schema.expected();

	assert_eq!(schema.walk(), Some(expected));
}

#[test]
fn maps_laid_out_otherwise_are_refused() {
	type Change = fn(&mut Schema);

	let changes: [(&str, Change); 11] = [
		("another default definition", |schema| {
			schema.stored_default = schema.definitions[0].as_mut_ptr();
		}),
		("a debug pointer that differs", |schema| {
			schema.tree.elements = schema.tree.elements.wrapping_add(1);
		}),
		("no nodes", |schema| schema.tree.memory = ptr::null_mut()),
		("more nodes than counted", |schema| schema.tree.count = 3),
		("fewer nodes than counted", |schema| schema.tree.count = 5),
		("a root never allocated", |schema| schema.tree.root = 5),
		("a link to a free node", |schema| {
			schema.nodes[4].left = FREE
		}),
		("a cycle", |schema| schema.nodes[4].right = 3),
		("keys out of order", |schema| {
			schema.nodes[0].key = 20;

			// SAFETY: The definition is allocated, and its index is plain data.
			unsafe { (&raw mut (*schema.definitions[0].as_mut_ptr()).m_nDefIndex).write(20) };
		}),
		("a root the game's lookup disagrees with", |schema| {
			schema.nodes[2].definition = schema.definitions[0].as_mut_ptr();
		}),
		("a key its definition does not hold", |schema| {
			// SAFETY: The definition is allocated, and its index is plain data.
			unsafe { (&raw mut (*schema.definitions[4].as_mut_ptr()).m_nDefIndex).write(48) };
		}),
	];

	for (name, change) in changes {
		let mut schema = Schema::new();

		change(&mut schema);

		assert_eq!(schema.walk(), None, "{name}");
	}
}

#[test]
fn the_default_definition_may_sit_anywhere_after_the_map() {
	let mut schema = Schema::new();
	let expected = schema.expected();
	let moved = std::mem::offset_of!(sys::CEconItemSchema, m_pDefaultItemDefinition) + 3 * 8;

	// The field the bindings name holds another pointer, as when the game's
	// build puts fields between the map and the default.
	schema.stored_default = schema.definitions[0].as_mut_ptr();
	schema.store();

	// SAFETY: The slot lies within the allocated schema, past its map.
	unsafe {
		schema
			.schema
			.as_mut_ptr()
			.cast::<u8>()
			.add(moved)
			.cast::<*mut sys::CEconItemDefinition>()
			.write(schema.default.as_mut_ptr());
	}

	let lookup = schema.lookup();

	// SAFETY: The schema, its nodes and its definitions live in `schema`.
	let walked = unsafe {
		sorted_definitions(
			NonNull::new(schema.schema.as_mut_ptr()).unwrap(),
			NonNull::new(schema.default.as_mut_ptr()).unwrap(),
			&lookup,
		)
	};

	assert_eq!(walked, Some(expected));
}

#[test]
fn the_map_may_sit_later_than_the_bindings_say() {
	let mut schema = Schema::new();
	let expected = schema.expected();
	let map = std::mem::offset_of!(sys::CEconItemSchema, m_mapItemsSorted);
	let moved = map + 2 * 8;
	let default = std::mem::offset_of!(sys::CEconItemSchema, m_pDefaultItemDefinition) + 5 * 8;

	// The bindings' slots hold an empty map, as another field the game's build
	// put first, and the default definition sits further on.
	schema.stored_default = schema.definitions[0].as_mut_ptr();
	schema.store();

	let empty = Tree {
		memory: ptr::null_mut(),
		elements: ptr::null_mut(),
		allocation_count: 0,
		root: INVALID,
		count: 0,
		first_free: INVALID,
		last_alloc: INVALID,
		..schema.tree
	};

	let base = schema.schema.as_mut_ptr().cast::<u8>();

	// SAFETY: Each slot lies within the allocated schema, and holds plain data.
	unsafe {
		base.add(map).cast::<Tree>().write_unaligned(empty);
		base.add(moved).cast::<Tree>().write_unaligned(schema.tree);
		base.add(default)
			.cast::<*mut sys::CEconItemDefinition>()
			.write_unaligned(schema.default.as_mut_ptr());
	}

	let lookup = schema.lookup();

	// SAFETY: The schema, its nodes and its definitions live in `schema`.
	let walked = unsafe {
		sorted_definitions(
			NonNull::new(schema.schema.as_mut_ptr()).unwrap(),
			NonNull::new(schema.default.as_mut_ptr()).unwrap(),
			&lookup,
		)
	};

	assert_eq!(walked, Some(expected));
}
