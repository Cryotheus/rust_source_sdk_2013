//! Checked, owned structural partitions from a Source BSP file.
//!
//! Accepts little-endian BSP 19 and 20 with version-zero planes, nodes and
//! models, and leaf versions zero and one. Required lumps may be raw or Source
//! LZMA. Unsupported layouts and malformed compressed streams are errors.
//! [`entity_lump_bytes`] reads the version-zero entity payload, borrowing raw data.
//! [`checksummed_lumps`] yields the stored bytes the engine's map checksum covers.
//! No Source NAV file, native interface or engine context is used.
//!
//! A leaf is a structural partition, not a collision-free room. Brush details,
//! displacements, props, portals, semantic roles and body clearance are not
//! decoded. Unused record fields and other lump contents are not validated.
//! All data here can be owned by an asynchronous worker.

pub mod brush_space;
pub mod brushes;
pub mod collision;
mod decode;
pub mod entities;
pub mod lighting;
mod lumps;
mod partitions;
pub mod props;
pub mod visibility;

#[cfg(test)]
mod tests;

use sdk_raw::bsp as raw;
use std::borrow::Cow;
use thiserror::Error as ThisError;

pub use partitions::{HalfSpace, Partition, Side, WorldPartitions};

/// Bounds recorded for culling, not an exact free-space boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
	/// Componentwise minimum.
	pub min: [f32; 3],
	/// Componentwise maximum.
	pub max: [f32; 3],
}

/// An immutable, owned structural BSP snapshot.
///
/// Accessors expose immutable arrays. Record copies may be freely inspected or
/// changed by callers without modifying the validated snapshot.
#[derive(Debug, Clone)]
pub struct Bsp {
	version: i32,
	revision: i32,
	planes: Vec<Plane>,
	nodes: Vec<Node>,
	leaves: Vec<Leaf>,
	models: Vec<Model>,
	world_depth: usize,
	limits: Limits,
}

impl Bsp {
	/// Decodes the qualified subset, validating byte ranges and tree indices.
	///
	/// Every node is checked for cycles, including nodes outside model zero.
	/// Shared nodes and leaves are accepted; later world-partition enumeration
	/// unfolds each occurrence with its own constraints under explicit budgets.
	pub fn decode(bytes: &[u8], limits: Limits) -> Result<Self, Error> {
		decode::decode(bytes, limits)
	}

	/// The limited geometry this snapshot describes.
	pub fn coverage(&self) -> Coverage {
		Coverage::PartitionConstraints
	}

	/// The world leaf holding `point`, found down the world model's tree as
	/// Source finds it: a point on a splitting plane goes to its front.
	pub fn leaf_at(&self, point: [f32; 3]) -> usize {
		// The tree was checked for cycles, so the walk ends at a leaf.
		let mut child = self.models[0].head;
		loop {
			match child {
				Child::Leaf(leaf) => return leaf,

				Child::Node(node) => {
					let node = self.nodes[node];
					let behind = self.planes[node.plane].signed_distance(point) < 0.0;
					child = node.children[usize::from(behind)];
				}
			}
		}
	}

	/// Source leaves. Multiple unfolded partitions can refer to one leaf.
	pub fn leaves(&self) -> &[Leaf] {
		&self.leaves
	}

	/// Models, beginning with the world.
	pub fn models(&self) -> &[Model] {
		&self.models
	}

	/// Checked splitting nodes.
	pub fn nodes(&self) -> &[Node] {
		&self.nodes
	}

	/// Splitting planes.
	pub fn planes(&self) -> &[Plane] {
		&self.planes
	}

	/// Opaque map revision from the header.
	pub fn revision(&self) -> i32 {
		self.revision
	}

	/// File version.
	pub fn version(&self) -> i32 {
		self.version
	}
}

/// A checked reference to another node or a source leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Child {
	/// Index in this BSP's node array.
	Node(usize),
	/// Index in this BSP's leaf array.
	Leaf(usize),
}

/// Why a selected Source LZMA representation is malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ThisError)]
pub enum Compression {
	/// A signed expanded-size field is negative.
	#[error("negative expanded size")]
	ExpandedSize,
	/// The complete 17-byte Source header is missing.
	#[error("incomplete Source LZMA header")]
	Header,
	/// The directory and Source header disagree on expanded size.
	#[error("inconsistent expanded size")]
	SizeMismatch,
	/// The stored bytes do not exactly contain the declared encoded payload.
	#[error("inconsistent encoded payload length")]
	PayloadLength,
	/// Invalid LZMA properties or nonzero initial range-code byte.
	#[error("invalid LZMA properties or range initialization")]
	Properties,
	/// The codec rejected the stream, including truncation or an invalid tail.
	#[error("invalid or incomplete LZMA stream")]
	Stream,
	/// The decoded bytes differ in length from the declared output.
	#[error("decoded length differs from the declared output")]
	OutputLength,
	/// The codec did not consume the complete declared payload.
	#[error("unconsumed LZMA payload")]
	TrailingData,
}

/// Structural geometry supplied by this decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
	/// Plane-tree constraints only; not complete collision, enclosed rooms,
	/// adjacency, semantic classification or traversability.
	PartitionConstraints,
}

/// A decoder or bounded query failure.
#[derive(Debug, Clone, PartialEq, Eq, ThisError)]
pub enum Error {
	/// This file layout has not been qualified.
	#[error("BSP version {0} is unsupported; versions 19 and 20 are qualified")]
	UnsupportedVersion(i32),
	/// This required lump layout has not been qualified.
	#[error("lump {lump} version {version} is unsupported")]
	UnsupportedLumpVersion {
		/// Required lump.
		lump: usize,
		/// Version recorded in its directory entry.
		version: i32,
	},
	/// A selected compressed lump does not use the supported Source LZMA framing.
	#[error("compressed lump {lump} is unsupported")]
	UnsupportedCompression {
		/// Required lump.
		lump: usize,
	},
	/// Malformed input or an invalid query.
	#[error(transparent)]
	Invalid(#[from] Invalid),
	/// A caller-selected resource bound was exceeded.
	#[error("BSP {resource:?} budget {limit} was exceeded")]
	Budget {
		/// Resource being consumed.
		resource: Resource,
		/// Configured maximum.
		limit: usize,
	},
	/// This module's fallible reservation of bounded owned storage failed.
	/// The LZMA dependency's internal allocation failures are not recoverable here.
	#[error("allocation for BSP {resource:?} failed")]
	Allocation {
		/// Kind of data being allocated.
		resource: Resource,
	},
}

/// An invalid field or structural relationship in the decoded subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ThisError)]
pub enum Invalid {
	/// A selected Source LZMA lump has malformed framing, parameters or data.
	#[error("lump {lump} has invalid compression: {reason}")]
	Compression {
		/// Selected lump.
		lump: usize,
		/// Failure in its compressed representation.
		reason: Compression,
	},
	/// The fixed header is incomplete.
	#[error("the BSP header is incomplete")]
	Header,
	/// The identifier is not VBSP.
	#[error("the BSP identifier is not VBSP")]
	Identifier,
	/// A directory entry is negative, overlaps the header or exceeds the input.
	#[error("lump {lump} has an invalid byte range")]
	LumpRange {
		/// Directory entry.
		lump: usize,
	},
	/// A required lump is not a whole number of records.
	#[error("lump {lump} has an incomplete record")]
	RecordSize {
		/// Required lump.
		lump: usize,
	},
	/// A plane has a non-finite coefficient or a zero normal.
	#[error("plane {record} is not finite or has a zero normal")]
	Plane {
		/// Plane index.
		record: usize,
	},
	/// Bounds are reversed or contain a non-finite value.
	#[error("record {record} in lump {lump} has invalid bounds or origin")]
	Bounds {
		/// Required lump.
		lump: usize,
		/// Record index.
		record: usize,
	},
	/// A decoded tree index is invalid.
	#[error("record {record} in lump {lump} refers outside the decoded arrays")]
	Reference {
		/// Required lump.
		lump: usize,
		/// Record index.
		record: usize,
	},
	/// The mandatory world model or leaf array is empty.
	#[error("the BSP has no world model or leaves")]
	MissingWorld,
	/// A directed node cycle prevents finite tree traversal.
	#[error("node {node} is part of a cycle")]
	Cycle {
		/// Node reached while it was still on the validation path.
		node: usize,
	},
	/// A query position is not finite.
	#[error("the query point is not finite")]
	Point,
	/// A supplied constraint's plane is absent from this BSP.
	#[error("constraint plane {plane} is outside this BSP")]
	Constraint {
		/// Plane index.
		plane: usize,
	},
}

/// Structural leaf facts, which do not include detailed collision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leaf {
	/// Native contents bits; not a body-specific collision decision.
	pub contents: u32,
	/// Native visibility cluster, including its negative sentinels.
	pub cluster: i16,
	/// BSP area, not a semantic room or connectivity certificate.
	pub area: u16,
	/// Native leaf flags, separate from semantic skybox membership.
	pub flags: u16,
	/// Stored culling bounds.
	pub bounds: Bounds,
}

/// Resource limits applied independently to decoding and each later query.
///
/// Counts bound logical storage and work, not exact process RSS or elapsed time.
/// This module reports failures of its fallible reservations. The LZMA dependency
/// allocates its bounded decoder state infallibly, so not every process allocation
/// failure can become an error. The caller already owns the input allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
	/// Maximum input file size in bytes.
	pub input_bytes: usize,
	/// Sum of expanded bytes of all selected lumps, including raw lumps.
	pub expanded_bytes: usize,
	/// Maximum effective dictionary size of each compressed lump.
	pub dictionary_bytes: usize,
	/// Maximum bytes in each LZMA literal-probability table, excluding fixed state.
	pub probability_bytes: usize,
	/// Twice the sum of compressed payload bytes, declared output and one bounded
	/// dictionary chunk of output lookahead, reserving both possible codec passes.
	/// Bounds input/output work, not individual bit operations. Raw lumps consume none.
	pub codec_bytes: usize,
	/// Total decoded plane, node, leaf and model records.
	pub records: usize,
	/// Maximum number of nodes along a path in any decoded model tree.
	pub tree_depth: usize,
	/// Elementary directory, record, tree-event or constraint operations per call.
	/// Codec work has its separate byte bound.
	pub work: usize,
	/// Maximum unfolded world-tree leaf occurrences.
	pub partitions: usize,
	/// Maximum total half-space constraints in the unfolded output.
	pub constraints: usize,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			input_bytes: 64 * 1024 * 1024,
			expanded_bytes: 64 * 1024 * 1024,
			dictionary_bytes: 64 * 1024 * 1024,
			probability_bytes: 1024 * 1024,
			codec_bytes: 192 * 1024 * 1024,
			records: 262_144,
			tree_depth: 1_024,
			work: 2_000_000,
			partitions: 131_072,
			constraints: 1_000_000,
		}
	}
}

/// The decoded structural subset of a world or brush model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
	/// Stored model bounds.
	pub bounds: Bounds,
	/// Stored origin; no runtime entity transform is applied.
	pub origin: [f32; 3],
	/// Checked tree root. Model zero is the world.
	pub head: Child,
}

/// One splitting node. Child zero is front; child one is back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
	/// Index in this BSP's plane array.
	pub plane: usize,
	/// Front and back destinations.
	pub children: [Child; 2],
	/// Stored culling bounds.
	pub bounds: Bounds,
}

/// A serialized splitting plane.
///
/// Query evaluation uses these coefficients without normalization. The unused
/// native plane-type hint is not decoded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
	/// Finite, nonzero plane normal.
	pub normal: [f32; 3],
	/// Finite plane distance from the origin.
	pub distance: f32,
}

impl Plane {
	fn signed_distance(self, point: [f32; 3]) -> f64 {
		let [x, y, z] = self.normal.map(f64::from);
		let [px, py, pz] = point.map(f64::from);
		((x * px + y * py) + z * pz) - f64::from(self.distance)
	}
}

/// The bounded resource an operation needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
	/// Input file bytes.
	InputBytes,
	/// Sum of expanded selected lump bytes.
	ExpandedBytes,
	/// Effective LZMA dictionary bytes.
	DictionaryBytes,
	/// LZMA literal-probability table bytes.
	ProbabilityBytes,
	/// Compressed input, output and bounded lookahead bytes.
	CodecBytes,
	/// Decoded records and their validation storage.
	Records,
	/// Nodes on a tree path.
	TreeDepth,
	/// Per-call elementary work.
	Work,
	/// Unfolded leaf occurrences.
	Partitions,
	/// Stored path constraints.
	Constraints,
}

struct Work {
	remaining: usize,
	limit: usize,
}

impl Work {
	fn new(limit: usize) -> Self {
		Self {
			remaining: limit,
			limit,
		}
	}

	fn spend(&mut self, amount: usize) -> Result<(), Error> {
		self.remaining = self.remaining.checked_sub(amount).ok_or(Error::Budget {
			resource: Resource::Work,
			limit: self.limit,
		})?;
		Ok(())
	}
}

fn bound(value: usize, limit: usize, resource: Resource) -> Result<(), Error> {
	if value > limit {
		return Err(Error::Budget { resource, limit });
	}
	Ok(())
}

/// The bytes of a map file that the engine's map checksum covers: the stored
/// bytes of lumps 1 to 63, a lump at a time in the order of their indices.
/// Lumps without bytes are left out.
///
/// The engine tells a client which map a level runs on by an MD5 over these
/// bytes, in `svc_ServerInfo`, and the client compares it with the same sum
/// over its own file before it loads the level. The header and lump 0, the
/// entities, are not covered, so that a server may change a map's entities.
/// A compressed lump is yielded as the file stores it, not expanded. The
/// caller does the hashing.
///
/// Shares the decoder's header and directory checks: anything but a BSP 19 or
/// 20 within `limits` is an error, and so is a lump whose range lies outside
/// the file, an [`Invalid::LumpRange`]. Every entry of the directory is
/// checked, so the entity lump and a lump without bytes are errors too when
/// their entries point outside the file, though the engine reads neither for
/// its sum.
///
/// Of `limits`, only [`Limits::input_bytes`] and 64 units of [`Limits::work`]
/// are used. The default of the first, 64 MiB, refuses some of TF2's own maps,
/// which the engine sums like any other: a caller that wants the sum of
/// whatever map a level runs on raises it, to the length of `bytes` for one.
/// Nothing is copied or expanded here, so a larger input costs no more memory.
pub fn checksummed_lumps(
	bytes: &[u8],
	limits: Limits,
) -> Result<impl Iterator<Item = &[u8]>, Error> {
	let mut work = Work::new(limits.work);
	let directory = lumps::Directory::read(bytes, limits, &mut work)?;
	Ok((raw::LUMP_ENTITIES + 1..raw::LUMP_COUNT)
		.map(move |id| directory.stored(id))
		.filter(|stored| !stored.is_empty()))
}

/// Returns an owned copy of [`entity_lump_bytes`] that can outlive the BSP.
///
/// Compressed lumps reuse the decoder's buffer. The copy of a raw lump
/// reports allocation failure through [`Error::Allocation`].
pub fn entity_lump(bytes: &[u8], limits: Limits) -> Result<Vec<u8>, Error> {
	match entity_lump_bytes(bytes, limits)? {
		Cow::Owned(bytes) => Ok(bytes),

		Cow::Borrowed(bytes) => {
			let mut output = Vec::new();
			reserve(&mut output, bytes.len(), Resource::ExpandedBytes)?;
			output.extend_from_slice(bytes);
			Ok(output)
		}
	}
}

/// Reads the version-zero entity lump of a qualified BSP 19 or 20 file.
///
/// Raw lumps borrow directly from `bytes`, including empty lumps. Source LZMA
/// lumps own their decompressed bytes. Prefer this to [`entity_lump`] when
/// parsing entities while the map is still in memory.
///
/// Shares the geometry decoder's directory, Source LZMA and resource checks.
/// Preserves arbitrary bytes and terminal NULs without validating UTF-8,
/// KeyValues syntax, entity references or semantics. Other lump contents
/// and geometry are not decoded.
pub fn entity_lump_bytes(bytes: &[u8], limits: Limits) -> Result<Cow<'_, [u8]>, Error> {
	let mut work = Work::new(limits.work);
	let directory = lumps::Directory::read(bytes, limits, &mut work)?;
	let mut budget = lumps::Budget::new(limits);
	let lump = directory.prepare(raw::LUMP_ENTITIES, &[0], &mut budget, &mut work)?;
	lump.decode()
}

fn finite(point: [f32; 3]) -> bool {
	point.into_iter().all(f32::is_finite)
}

fn reserve<T>(values: &mut Vec<T>, additional: usize, resource: Resource) -> Result<(), Error> {
	values
		.try_reserve(additional)
		.map_err(|_| Error::Allocation { resource })
}
