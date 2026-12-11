//! TF2's vote controllers, the global one and each team's, and what a plugin
//! may change of them beyond their issues: the cooldowns that stop a player
//! calling a vote, and the vote under way, which it may fail.
//!
//! Behavior follows Valve's `game/server/vote_controller.cpp`: the `callvote`
//! command refuses a caller whose last call was within
//! `sv_vote_creation_timer` (`CVoteController::CanEntityCallVote`), and an
//! issue refuses a call while it is on cooldown, or while the same details
//! failed within `sv_vote_failure_timer` (`CBaseIssue::RequestCallVote`).

#[cfg(test)]
#[path = "../tests/tf2/vote_controllers.rs"]
mod tests;

use crate::entities::Entity;
use crate::server::InterfaceError;
use crate::{Game, Server};

use sdk_raw::tf2::custom_votes::{
	ACTIVE_ISSUE_INDEX_OFFSET, POTENTIAL_ISSUES_OFFSET, VOTE_INDEX_OFFSET, potential_issues,
};

use sdk_raw::tf2::voting::{
	ACCEPTING_VOTES_TIMER_OFFSET, INVALID_ISSUE, MAX_VOTE_OPTIONS, NO_NODE, ONLY_TEAM_OFFSET,
	VOTE_CALLERS_OFFSET, VOTE_COUNTS_OFFSET, VoteCallerNode, VoteCallers,
};

use std::ffi::{CStr, CString, c_int};
use std::marker::PhantomData;
use std::mem::offset_of;
use std::ptr::NonNull;

const _: () = assert!(POTENTIAL_ISSUES_OFFSET < VOTE_CALLERS_OFFSET);
const _: () = assert!(offset_of!(sys::CountdownTimer, m_timestamp) > 0);

/// The cooldowns of a controller's issues, lifted by
/// [`VoteController::lift_cooldowns`] until this drops, when they are put
/// back as they were.
#[derive(Debug)]
#[must_use = "dropping the guard puts the cooldowns back at once"]
pub struct LiftedCooldowns<'s> {
	next_call_times: Vec<(NonNull<f32>, f32)>,
	failures: Vec<(NonNull<f32>, f32)>,
	_server: PhantomData<Server<'s>>,
}

impl Drop for LiftedCooldowns<'_> {
	fn drop(&mut self) {
		for &(time, was) in self.next_call_times.iter().chain(&self.failures) {
			// SAFETY: The issues and their failures are live for the callback
			// the guard borrows the server for: only a level's end frees them.
			unsafe { time.as_ptr().write(was) };
		}
	}
}

/// One of the level's vote controllers: the global one, or a team's, which
/// holds team votes such as a kick.
#[derive(Debug, Clone, Copy)]
pub struct VoteController<'s> {
	raw: NonNull<sys::CVoteController>,
	server: Server<'s>,
}

impl<'s> VoteController<'s> {
	/// The level's vote controllers, each checked to be laid out as the
	/// generated binding describes it.
	pub fn all(server: Server<'s>) -> Result<Vec<Self>, VoteControllerError> {
		if server.game() != Game::TeamFortress2 {
			return Err(VoteControllerError::WrongGame);
		}

		let tools = server.server_tools()?;
		let dll = server.server_game_dll()?;

		tools
			.entities_by_class(c"vote_controller")
			.map(|entity: Entity<'_>| {
				let class = entity
					.server_class()
					.ok_or(VoteControllerError::LayoutMismatch)?;

				for (name, offset) in [
					(c"m_iActiveIssueIndex", ACTIVE_ISSUE_INDEX_OFFSET),
					(c"m_iOnlyTeamToVote", ONLY_TEAM_OFFSET),
					(c"m_nVoteIdx", VOTE_INDEX_OFFSET),
				] {
					let prop = dll
						.net_prop(class, name)
						.map_err(|_| VoteControllerError::LayoutMismatch)?;

					if prop.offset() != offset {
						return Err(VoteControllerError::LayoutMismatch);
					}
				}

				let raw = NonNull::new(entity.as_ptr().cast::<sys::CVoteController>())
					.ok_or(VoteControllerError::LayoutMismatch)?;

				Ok(Self { raw, server })
			})
			.collect()
	}

	fn active_index(&self) -> Option<usize> {
		// SAFETY: As for `active_issue`.
		let index = unsafe { self.field::<c_int>(ACTIVE_ISSUE_INDEX_OFFSET).read() };

		(index != INVALID_ISSUE)
			.then_some(index)
			.and_then(|index| usize::try_from(index).ok())
	}

	/// The type string of the issue whose vote is under way, such as `Kick`,
	/// if one is.
	pub fn active_issue(&self) -> Option<CString> {
		// SAFETY: `all` checked the controller's layout, and it is live for the
		// callback the server is borrowed for.
		let issue = unsafe { self.active_issue_raw() }?;

		// SAFETY: The active issue is one of the controller's live issues.
		Some(unsafe { type_string(issue) })
	}

	/// # Safety
	///
	/// The controller must be live, and laid out as the binding describes.
	unsafe fn active_issue_raw(&self) -> Option<NonNull<sys::CBaseIssue>> {
		let index = self.active_index()?;

		// SAFETY: As the caller promises.
		unsafe { self.issues() }.get(index).copied()
	}

	/// Fails the vote under way as the controller next thinks, within half a
	/// second, as if nobody voted yes: TF2 tells everyone it failed, and the
	/// issue's `OnVoteFailed` locks its details out as for any failed vote.
	/// Returns whether a vote was under way.
	///
	/// A vote cast before then counts again, and a yes can still pass it,
	/// so refuse `vote` commands for the vote's ID until it ends. The counts
	/// clients show are not sent again, as the poll closes.
	pub fn fail_vote(&self) -> bool {
		if self.active_index().is_none() {
			return false;
		}

		let Some(now) = now(self.server) else {
			return false;
		};

		// SAFETY: As for `active_issue`. The counts are `MAX_VOTE_OPTIONS`
		// ints, and the timer a `CountdownTimer`, whose timestamp the game
		// reads only on the main thread.
		unsafe {
			self.field::<[c_int; MAX_VOTE_OPTIONS]>(VOTE_COUNTS_OFFSET)
				.cast::<c_int>()
				.write(0);

			let timer = self.field::<sys::CountdownTimer>(ACCEPTING_VOTES_TIMER_OFFSET);

			(&raw mut (*timer).m_timestamp).write(now);
		}

		true
	}

	/// # Safety
	///
	/// `offset` must be the offset of a `T` in the controller.
	unsafe fn field<T>(&self, offset: usize) -> *mut T {
		// SAFETY: As the caller promises.
		unsafe { self.raw.as_ptr().byte_add(offset).cast() }
	}

	/// Sets the expiry of `steam_id`'s last call to zero, so that TF2's next
	/// check finds it elapsed and forgets it.
	///
	/// # Safety
	///
	/// As for [`Self::active_issue_raw`].
	unsafe fn forgive_caller(&self, steam_id: u64) {
		// SAFETY: As the caller promises.
		let callers = unsafe { self.field::<VoteCallers>(VOTE_CALLERS_OFFSET).read() };
		let nodes = callers.nodes;
		let allocated = usize::try_from(callers.allocated).unwrap_or(0);

		if nodes.is_null() {
			return;
		}

		// SAFETY: The map's memory holds `allocated` nodes, which the game
		// only changes on the main thread.
		let nodes = unsafe { std::slice::from_raw_parts_mut(nodes, allocated) };

		if let Some(node) = find_caller(nodes, callers.root, steam_id) {
			nodes[node].expiry = 0.0;
		}
	}

	/// # Safety
	///
	/// As for [`Self::active_issue_raw`].
	unsafe fn issues(&self) -> Vec<NonNull<sys::CBaseIssue>> {
		// SAFETY: As the caller promises.
		let (memory, size, capacity) = unsafe {
			let list = potential_issues(self.raw.as_ptr());

			(
				(&raw const (*list).m_Memory.m_pMemory).read(),
				(&raw const (*list).m_Size).read(),
				(&raw const (*list).m_Memory.m_nAllocationCount).read(),
			)
		};

		if memory.is_null() || size <= 0 || size > capacity {
			return Vec::new();
		}

		(0..size as usize)
			// SAFETY: The list's first `size` elements are its issues.
			.filter_map(|index| NonNull::new(unsafe { memory.add(index).read() }))
			.collect()
	}

	/// Lifts every cooldown that keeps the player with SteamID64 `steam_id`
	/// from calling a vote on this controller: their own, which TF2 forgets
	/// for good, and the cooldowns of the controller's issues, until the
	/// returned guard drops, when they are put back. Hold the guard over the
	/// player's `callvote` only, as the issues' cooldowns are everyone's.
	///
	/// Custom votes keep cooldowns of their own, which
	/// [`custom_votes::lift_lockouts`](super::custom_votes::lift_lockouts)
	/// lifts.
	pub fn lift_cooldowns(&self, steam_id: u64) -> LiftedCooldowns<'s> {
		// SAFETY: As for `active_issue`.
		unsafe {
			self.forgive_caller(steam_id);
			self.lift_issue_cooldowns()
		}
	}

	/// # Safety
	///
	/// As for [`Self::active_issue_raw`].
	unsafe fn lift_issue_cooldowns(&self) -> LiftedCooldowns<'s> {
		let mut lifted = LiftedCooldowns {
			next_call_times: Vec::new(),
			failures: Vec::new(),
			_server: PhantomData,
		};

		// SAFETY: As the caller promises.
		for issue in unsafe { self.issues() } {
			let issue = issue.as_ptr();

			// SAFETY: The issue is live; its fields are read and written
			// without forming references. The game never frees a failure
			// before the issue, which outlives the guard's callback.
			unsafe {
				let next = &raw mut (*issue).m_flNextCallTime;

				lifted
					.next_call_times
					.push((NonNull::new_unchecked(next), next.read()));
				next.write(-1.0);

				let failures = &raw const (*issue).m_FailedVotes;
				let memory = (&raw const (*failures).m_Memory.m_pMemory).read();
				let size = (&raw const (*failures).m_Size).read();

				if memory.is_null() || size <= 0 {
					continue;
				}

				for index in 0..size as usize {
					let Some(failure) = NonNull::new(memory.add(index).read()) else {
						continue;
					};
					let time = &raw mut (*failure.as_ptr()).flLockoutTime;

					lifted
						.failures
						.push((NonNull::new_unchecked(time), time.read()));
					time.write(0.0);
				}
			}
		}

		lifted
	}

	/// The ID of the vote under way, which `vote` commands name, if one is.
	pub fn vote_id(&self) -> Option<c_int> {
		self.active_index()?;

		// SAFETY: As for `active_issue`.
		Some(unsafe { self.field::<c_int>(VOTE_INDEX_OFFSET).read() })
	}

	/// The team whose players alone vote in the vote under way, or 0 for
	/// everyone (`m_iOnlyTeamToVote`).
	pub fn voting_team(&self) -> c_int {
		// SAFETY: As for `active_issue`.
		unsafe { self.field::<c_int>(ONLY_TEAM_OFFSET).read() }
	}
}

/// Why the level's vote controllers cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum VoteControllerError {
	/// An interface the controllers need is missing.
	#[error(transparent)]
	Interface(#[from] InterfaceError),

	/// The live vote controllers are not laid out as the generated bindings
	/// describe them.
	#[error("the vote controller's layout differs from the generated one")]
	LayoutMismatch,

	/// The server does not run TF2.
	#[error("vote controllers require Team Fortress 2")]
	WrongGame,
}

/// The node of `nodes`, the tree of [`VoteCallers`] from `root`, whose key is
/// `steam_id`, if any. The tree orders its keys with `DefLessFunc`, `<`. A
/// walk that takes more steps than there are nodes went round a broken tree,
/// and finds none.
fn find_caller(nodes: &[VoteCallerNode], root: u16, steam_id: u64) -> Option<usize> {
	let mut node = root;

	for _ in 0..=nodes.len() {
		let entry = nodes.get(usize::from(node)).filter(|_| node != NO_NODE)?;

		node = match steam_id.cmp(&entry.steam_id) {
			std::cmp::Ordering::Less => entry.left,
			std::cmp::Ordering::Greater => entry.right,
			std::cmp::Ordering::Equal => return Some(usize::from(node)),
		};
	}

	None
}

/// The game time, if the engine's globals can be read.
fn now(server: Server<'_>) -> Option<f32> {
	Some(
		server
			.player_info_manager()
			.ok()?
			.global_vars()?
			.current_time(),
	)
}

/// # Safety
///
/// `issue` must be live.
unsafe fn type_string(issue: NonNull<sys::CBaseIssue>) -> CString {
	// SAFETY: As the caller promises.
	let bytes = unsafe { (&raw const (*issue.as_ptr()).m_szTypeString).read() };
	let bytes = bytes.map(|byte| byte as u8);

	CStr::from_bytes_until_nul(&bytes)
		.map(CStr::to_owned)
		.unwrap_or_default()
}
