//! Hand-written ABI of TF2's vote issues and their vtables: the vote
//! `#define`s of `game/shared/shareddefs.h`, `CBaseIssue::RequestCallVote`'s
//! slot and signature, the search for each issue class's vtable, and the
//! fields of `CVoteController` the generated binding leaves opaque or places
//! only for MSVC.

use crate::tf2::class_targets::SlotVtables;
use crate::tf2::custom_votes::ACTIVE_ISSUE_INDEX_OFFSET;
use crate::vtable_slot;
use std::ffi::{c_char, c_int, c_void};
use std::mem::offset_of;

/// An owned snapshot of TF2's game server module, in which to find the
/// primary vtables of its vote issue classes, such as `CKickIssue`: those
/// whose [`REQUEST_CALL_VOTE_SLOT`] entries are executable.
pub type IssueVtables = SlotVtables<REQUEST_CALL_VOTE_SLOT>;

/// The signature of `CBaseIssue::RequestCallVote`, which decides whether the
/// player with entity index `caller`, or [`DEDICATED_SERVER`], may call a
/// vote on the issue with `details`, writing why not and for how long to
/// `failure` and `time` when it may not.
#[doc(alias("RequestCallVote"))]
pub type RequestCallVoteFn = unsafe extern "C" fn(
	this: *mut sys::CBaseIssue,
	caller: c_int,
	details: *const c_char,
	failure: *mut sys::vote_create_failed_t,
	time: *mut c_int,
) -> bool;

// The MSVC binding describes the controller's fields.
#[cfg(target_os = "windows")]
const _: () = assert!(
	offset_of!(sys::CVoteController, m_nVoteOptionCount) == VOTE_COUNTS_OFFSET
		&& offset_of!(sys::CVoteController, m_iOnlyTeamToVote) == ONLY_TEAM_OFFSET
		&& offset_of!(sys::CVoteController, m_acceptingVotesTimer) == ACCEPTING_VOTES_TIMER_OFFSET
		&& offset_of!(sys::CVoteController, m_VoteCallers) == VOTE_CALLERS_OFFSET
);

// The callers' map is laid out as the binding sizes it.
const _: () = assert!(
	size_of::<VoteCallers>() == size_of::<sys::__BindgenOpaqueArray8<[u8; 40]>>()
		&& size_of::<VoteCallerNode>() == 24
		&& offset_of!(VoteCallerNode, expiry) == 16
);

// The generated method has the signature of `RequestCallVoteFn`.
const _: fn(&sys::CBaseIssue__bindgen_vtable) -> RequestCallVoteFn =
	|vtable| vtable.CBaseIssue_RequestCallVote;

/// The offset of a vote controller's `m_acceptingVotesTimer`, the
/// `CountdownTimer` that ends its vote: 200 bytes before the controller's end
/// on both ABIs, as the padding after `m_bIsYesNoVote` takes up the 4 bytes
/// the Itanium ABI saves before it.
pub const ACCEPTING_VOTES_TIMER_OFFSET: usize = size_of::<sys::CVoteController>() - 200;

/// The caller index TF2 uses for server-initiated and automatic votes, in
/// place of a player's entity index.
pub const DEDICATED_SERVER: c_int = 99;

/// `INVALID_ISSUE`, the active issue index of a controller with no vote under
/// way.
pub const INVALID_ISSUE: c_int = -1;

/// The most options a vote can offer.
pub const MAX_VOTE_OPTIONS: usize = 5;

/// What [`VoteCallers`] links hold for no node.
pub const NO_NODE: u16 = u16::MAX;

/// The offset of a vote controller's `m_iOnlyTeamToVote`, the team of a team
/// vote under way, right after its `m_iActiveIssueIndex`.
pub const ONLY_TEAM_OFFSET: usize = ACTIVE_ISSUE_INDEX_OFFSET + 4;

/// The slot of `CBaseIssue::RequestCallVote` in an issue's primary vtable,
/// from the generated binding.
#[doc(alias("RequestCallVote"))]
pub const REQUEST_CALL_VOTE_SLOT: usize =
	vtable_slot!(sys::CBaseIssue__bindgen_vtable, CBaseIssue_RequestCallVote);

/// The offset of a vote controller's `m_VoteCallers`, its last field: when
/// each player who called a vote may call another, by SteamID64.
pub const VOTE_CALLERS_OFFSET: usize = size_of::<sys::CVoteController>() - 40;

/// The offset of a vote controller's `m_nVoteOptionCount`, the votes cast
/// for each of [`MAX_VOTE_OPTIONS`], right after its `m_iOnlyTeamToVote`.
pub const VOTE_COUNTS_OFFSET: usize = ONLY_TEAM_OFFSET + 4;

/// A node of [`VoteCallers`]: its links, then a caller's SteamID64 and the
/// game time from which they may call another vote.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VoteCallerNode {
	/// The node's left child, or [`NO_NODE`]; a free node links to itself.
	pub left: u16,

	/// The node's right child, or [`NO_NODE`].
	pub right: u16,

	/// The node's parent, or [`NO_NODE`] for the root.
	pub parent: u16,

	/// The node's colour.
	pub tag: u16,

	/// The caller's SteamID64, the key.
	pub steam_id: u64,

	/// The game time until which the caller may not call a vote.
	pub expiry: f32,
}

/// A vote controller's `m_VoteCallers`, `CUtlMap<uint64, float>`: the red-black
/// tree, indexed by `unsigned short`, of [`VoteCallerNode`]s, ordered by
/// SteamID64 with `DefLessFunc`.
#[doc(alias("m_VoteCallers"))]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VoteCallers {
	/// The `less` function that orders the keys.
	pub less: *const c_void,

	/// The `CUtlMemory`'s nodes, live and free.
	pub nodes: *mut VoteCallerNode,

	/// How many nodes [`Self::nodes`] has room for.
	pub allocated: c_int,

	/// How the `CUtlMemory` grows.
	pub grow_size: c_int,

	/// The root node, or [`NO_NODE`].
	pub root: u16,

	/// How many nodes are live.
	pub count: u16,

	/// The first node of the free list, or [`NO_NODE`].
	pub first_free: u16,

	/// The last node ever used, or [`NO_NODE`].
	pub last_alloc: u16,

	/// [`Self::nodes`] again, for debuggers.
	pub elements: *mut VoteCallerNode,
}
