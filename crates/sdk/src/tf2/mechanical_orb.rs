//! Resolves the Short Circuit orb's zap,
//! `CTFProjectile_MechanicalArmOrb::CheckForPlayers`, from a live orb.
//!
//! The zap is not virtual and its class declares no data description, so
//! nothing names it. But each orb schedules the two functions that call it as
//! its think contexts as it spawns: `OrbThink`, which zaps with a budget of 2
//! targets (`tf_mecharm_orb_zap_targets`), and `ExplodeAndRemove`, which zaps
//! with 16 as the orb goes off. The zap is the one function both call with
//! those budgets. The search depends neither on where a build of the game puts
//! its code nor on the offsets of private fields, so an update that only moves
//! code leaves it working, where fixed byte patterns broke at every relink.

use crate::Server;
use crate::entities::Entity;
use crate::entities::think::ThinkError;
use crate::raw::util::Image;
use std::{ffi::c_void, ptr::NonNull};

/// The budget `ExplodeAndRemove` zaps with.
const EXPLODE_BUDGET: u32 = 16;

/// The think context in which an orb goes off at the end of its life, zapping
/// as it does.
const EXPLODE_THINK: &std::ffi::CStr = c"ExplodeAndRemoveThink";

/// The most bytes between setting the budget and calling, where the compiler
/// puts other instructions, such as moving `this` into place.
const GAP: usize = 16;

/// The opcode that moves a 32-bit immediate into the register of the zap's
/// second argument, its budget: `mov edx, imm32` under the Microsoft x64
/// convention, `mov esi, imm32` under the System V one.
const MOV_BUDGET: u8 = if cfg!(target_os = "windows") {
	0xba
} else {
	0xbe
};

/// The class name of the Short Circuit's orbs.
const ORB: &std::ffi::CStr = c"tf_projectile_mechanicalarmorb";

/// The think context in which an orb zaps the players around it, every 0.15
/// seconds.
const ORB_THINK: &std::ffi::CStr = c"OrbThink";

/// How many bytes from the start of each think function are searched for its
/// call of the zap, or fewer where its code region ends sooner. `OrbThink`
/// calls it near its start, `ExplodeAndRemove` after a particle effect and a
/// sound.
const SEARCH: usize = 0x400;

/// The budget `OrbThink` zaps with (`tf_mecharm_orb_zap_targets`).
const THINK_BUDGET: u32 = 2;

/// The validated address of `CheckForPlayers` in the current game module.
#[derive(Debug, Clone, Copy)]
pub struct MechanicalOrbZap {
	address: NonNull<c_void>,
}

impl MechanicalOrbZap {
	/// Finds the zap through `orb`, a Short Circuit orb that has spawned, whose
	/// think contexts name `OrbThink` and `ExplodeAndRemove` (see the
	/// [module documentation](self)). Fails closed unless exactly one function
	/// is called with both budgets.
	pub fn from_orb(server: Server<'_>, orb: Entity<'_>) -> Result<Self, OrbError> {
		if orb.class_name() != ORB {
			return Err(OrbError::NotOrb);
		}

		let think = orb
			.think_context_function(ORB_THINK)?
			.ok_or(OrbError::Think)?;
		let explode = orb
			.think_context_function(EXPLODE_THINK)?
			.ok_or(OrbError::Think)?;

		// SAFETY: The callback keeps the factory's game module loaded.
		let image = unsafe { Image::load(server.game_server_factory().as_raw() as usize) }
			.map_err(|_| OrbError::Snapshot)?;

		let address = zap(&image, think.as_ptr() as usize, explode.as_ptr() as usize)?;

		Ok(Self {
			address: NonNull::new(address as *mut c_void).ok_or(OrbError::Call)?,
		})
	}

	/// Address of the validated native method. Its ABI is
	/// `unsafe extern "C" fn(*mut CBaseEntity, c_int)` on supported x64 targets.
	/// It is valid only while this callback's game module remains loaded.
	pub const fn address(self) -> NonNull<c_void> {
		self.address
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OrbError {
	#[error("the entity is not a Short Circuit orb")]
	NotOrb,
	#[error("could not read the orb's think contexts: {0}")]
	Contexts(#[from] ThinkError),
	#[error("the orb has no OrbThink or ExplodeAndRemoveThink function")]
	Think,
	#[error("could not snapshot the current native orb module")]
	Snapshot,
	#[error("no single function is called with both of the orb's zap budgets")]
	Call,
}

/// The targets, in image code, of the `call rel32`s that follow, within
/// [`GAP`] bytes, a move of `budget` into the second argument's register, in
/// the first [`SEARCH`] bytes from `function`, sorted. A byte sequence that
/// only looks like one inside other instructions may add a target, which the
/// other function then does not share.
fn calls_with(image: &Image, function: usize, budget: u32) -> Vec<usize> {
	let Some(code) = executable_from(image, function, SEARCH) else {
		return Vec::new();
	};

	let mut mov = [MOV_BUDGET, 0, 0, 0, 0];
	mov[1..].copy_from_slice(&budget.to_le_bytes());

	let mut targets = Vec::new();

	for (start, window) in code.windows(mov.len()).enumerate() {
		if window != mov {
			continue;
		}

		let after = start + mov.len();

		for call in after..=after + GAP {
			if let Some(target) = function
				.checked_add(call)
				.and_then(|address| image.call(address))
			{
				targets.push(target);
			}
		}
	}

	targets.sort_unstable();
	targets.dedup();
	targets
}

/// Up to `len` bytes from `address`, as far as the executable region holding
/// it goes.
fn executable_from(image: &Image, address: usize, len: usize) -> Option<&[u8]> {
	image
		.sections
		.iter()
		.filter(|section| section.executable)
		.find_map(|section| {
			let offset = address.checked_sub(section.address)?;
			let rest = section.bytes.get(offset..)?;

			(!rest.is_empty()).then(|| &rest[..rest.len().min(len)])
		})
}

/// The function that both `think` and `explode` call, with
/// [`THINK_BUDGET`] and [`EXPLODE_BUDGET`] respectively, if exactly one is.
fn zap(image: &Image, think: usize, explode: usize) -> Result<usize, OrbError> {
	let from_think = calls_with(image, think, THINK_BUDGET);
	let mut both = calls_with(image, explode, EXPLODE_BUDGET);

	both.retain(|target| from_think.contains(target));
	both.dedup();

	match both.as_slice() {
		&[target] => Ok(target),
		_ => Err(OrbError::Call),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::raw::util::Section;

	#[test]
	fn calls_out_of_image_code_or_past_the_gap_are_not_zaps() {
		let (think, explode, zap_at) = (0x1000, 0x1100, 0x1800);
		let mut code = vec![0xcc; 0x1000];

		// A call out of the image's code.
		zap_call(&mut code, 0x1000, 0x20, THINK_BUDGET, 0x9000);
		zap_call(&mut code, 0x1000, 0x180, EXPLODE_BUDGET, 0x9000);
		assert_eq!(
			zap(&image(code.clone()), think, explode),
			Err(OrbError::Call)
		);

		// A call too far after the budget.
		let mut code = vec![0x90; 0x1000];
		zap_call(&mut code, 0x1000, 0x20, THINK_BUDGET, zap_at);
		code[0x20 + 5..0x20 + 13].fill(0x90);
		let next = 0x1000 + 0x20 + 5 + GAP + 1 + 5;
		code[0x20 + 5 + GAP + 1] = 0xe8;
		code[0x20 + 5 + GAP + 2..0x20 + 5 + GAP + 6]
			.copy_from_slice(&((zap_at as isize - next as isize) as i32).to_le_bytes());
		zap_call(&mut code, 0x1000, 0x180, EXPLODE_BUDGET, zap_at);
		assert_eq!(zap(&image(code), think, explode), Err(OrbError::Call));
	}

	fn image(code: Vec<u8>) -> Image {
		Image {
			base: 0x1000,
			sections: vec![Section {
				address: 0x1000,
				bytes: code,
				executable: true,
				writable: false,
			}],
		}
	}

	#[test]
	fn the_zap_is_the_one_function_both_thinks_call_with_their_budgets() {
		let (think, explode, zap_at, decoy) = (0x1000, 0x1100, 0x1800, 0x1900);
		let mut code = vec![0xcc; 0x1000];

		// OrbThink calls a decoy with its budget too, as a byte sequence inside
		// another instruction could seem to.
		zap_call(&mut code, 0x1000, 0x20, THINK_BUDGET, zap_at);
		zap_call(&mut code, 0x1000, 0x40, THINK_BUDGET, decoy);
		// ExplodeAndRemove calls the decoy with another budget.
		zap_call(&mut code, 0x1000, 0x110, 3, decoy);
		zap_call(&mut code, 0x1000, 0x180, EXPLODE_BUDGET, zap_at);

		assert_eq!(zap(&image(code.clone()), think, explode), Ok(zap_at));

		// A second function both call with their budgets is ambiguous.
		zap_call(&mut code, 0x1000, 0x1c0, EXPLODE_BUDGET, decoy);
		assert_eq!(
			zap(&image(code.clone()), think, explode),
			Err(OrbError::Call)
		);

		// So is none.
		let mut code = vec![0xcc; 0x1000];
		zap_call(&mut code, 0x1000, 0x20, THINK_BUDGET, zap_at);
		zap_call(&mut code, 0x1000, 0x180, EXPLODE_BUDGET, decoy);
		assert_eq!(zap(&image(code), think, explode), Err(OrbError::Call));
	}

	/// `mov <budget register>, budget`, then `mov rcx, rbx` or `mov rdi, rbx`,
	/// then a call of the function at `target`, placed at `at`.
	fn zap_call(code: &mut [u8], base: usize, at: usize, budget: u32, target: usize) {
		code[at] = MOV_BUDGET;
		code[at + 1..at + 5].copy_from_slice(&budget.to_le_bytes());
		code[at + 5..at + 8].copy_from_slice(&[0x48, 0x8b, 0xcb]);
		let next = base + at + 13;
		let displacement = (target as isize - next as isize) as i32;
		code[at + 8] = 0xe8;
		code[at + 9..at + 13].copy_from_slice(&displacement.to_le_bytes());
	}
}
