//! Shortstop's native delayed shove scheduling. The private deadline is not
//! networked or datamapped; accepting its layout requires a native-binary witness.
use super::Weapon;

use crate::raw::{
	tf2::virtuals::ITEM_POST_FRAME_SLOT,
	util::{Image, SignaturePattern, pattern, sig},
};

use crate::{Server, entities::Entity, sys};

/// How far past the end of the witness's load of the deadline its reset may
/// start. Each build seen so far resets within 0x40 bytes.
const WITNESS_WINDOW: usize = 0x50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShortstopError {
	#[error("could not snapshot the current native Shortstop module")]
	Snapshot,
	#[error("native Shortstop class RTTI is absent or ambiguous")]
	Class,
	#[error("native Shortstop shove witness is absent or ambiguous in executable code")]
	Witness,
	#[error("the supplied native shove deadline offset does not match the generated layout")]
	Layout,
	#[error("the entity is not a live Shortstop")]
	NotShortstop,
	#[error("the native shove deadline is not finite")]
	Deadline,
}

/// A checked layout witness for one platform's current game binary.
#[derive(Debug, Clone, Copy)]
pub struct ShortstopLayout {
	offset: usize,
}

impl ShortstopLayout {
	/// The generated header's offset, for comparison with native disassembly.
	pub const fn generated_offset() -> usize {
		std::mem::offset_of!(sys::CTFPistol_ScoutPrimary, m_flPushTime)
	}

	/// Validates the class RTTI and a unique native witness of the private field
	/// before accepting it. A previously installed virtual hook may remain in the
	/// slot, so the original code is searched for in the whole image rather than
	/// read through the slot. Unknown builds fail closed. Call once while loading.
	///
	/// The witness is `ItemPostFrame`'s load of the deadline at the generated
	/// offset, followed closely by its call of `Push` and its reset of the
	/// deadline to -1 at the same offset, as `CTFPistol_ScoutPrimary::ItemPostFrame`
	/// does. Only the offset, the instructions' kinds and their order are
	/// required: TF2's December 2026 builds changed the registers, branches and
	/// call displacements in between, which broke exact byte patterns.
	pub fn load(server: Server<'_>) -> Result<Self, ShortstopError> {
		// SAFETY: The callback keeps the module containing the server factory
		// loaded while its executable/readable sections are copied.
		let image = unsafe { Image::load(server.game_server_factory().as_raw() as usize) }
			.map_err(|_| ShortstopError::Snapshot)?;
		image
			.primary_vtable("CTFPistol_ScoutPrimary", ITEM_POST_FRAME_SLOT)
			.ok_or(ShortstopError::Class)?;
		Self::witness(
			&image,
			Self::generated_offset(),
			cfg!(target_os = "windows"),
		)
	}

	fn witness(image: &Image, offset: usize, windows: bool) -> Result<Self, ShortstopError> {
		let offset_bytes = u32::try_from(offset)
			.map_err(|_| ShortstopError::Layout)?
			.to_le_bytes()
			.map(SignaturePattern::Exact);
		let (head, tail) = witness_patterns(offset_bytes, windows);
		let mut found = 0;
		for section in image.sections.iter().filter(|section| section.executable) {
			let bytes = section.bytes.as_slice();
			for start in 0..bytes.len().saturating_sub(head.len()) {
				if !pattern(&bytes[start..], &head) {
					continue;
				}
				let after = start + head.len();
				let window = &bytes[after..bytes.len().min(after + WITNESS_WINDOW + tail.len())];
				if (0..window.len().saturating_sub(tail.len() - 1))
					.any(|at| pattern(&window[at..], &tail))
				{
					found += 1;
				}
			}
		}
		match found {
			1 => Ok(Self { offset }),
			_ => Err(ShortstopError::Witness),
		}
	}

	/// Reads the native scheduled deadline, including -1 when no shove is due.
	pub fn deadline(self, server: Server<'_>, entity: Entity<'_>) -> Result<f32, ShortstopError> {
		if entity.class_name() != c"tf_weapon_handgun_scout_primary"
			|| Weapon::new(server, entity).is_err()
		{
			return Err(ShortstopError::NotShortstop);
		}
		// SAFETY: The witness independently validated this field in the running
		// binary. The callback-scoped entity is live, and the class and weapon
		// ancestry above reject other entities. No Rust reference is formed.
		let deadline = unsafe { entity.as_ptr().byte_add(self.offset).cast::<f32>().read() };
		if !deadline.is_finite() {
			return Err(ShortstopError::Deadline);
		}
		Ok(deadline)
	}
}

/// The witness's load of the deadline and its reset of the deadline to -1, with
/// `offset`'s little-endian bytes in place of the displacement.
fn witness_patterns(
	offset: [SignaturePattern; 4],
	windows: bool,
) -> (Vec<SignaturePattern>, Vec<SignaturePattern>) {
	// The -1.0 the deadline is reset to.
	let unscheduled = sig![0x00 0x00 0x80 0xbf];
	if windows {
		// push rbx; sub rsp, 0x20; movss xmm?, [rcx + offset]; mov rbx, rcx
		let head = [
			&sig![0x40 0x53 0x48 0x83 0xec 0x20 0xf3 0x0f 0x10 ?][..],
			&offset,
			&sig![0x48 0x8b 0xd9],
		]
		.concat();
		// call Push; mov dword [rbx + offset], -1.0
		let tail = [&sig![0xe8 ? ? ? ? 0xc7 0x83][..], &offset, &unscheduled].concat();
		(head, tail)
	} else {
		// movss xmm0, [rdi + offset]
		let head = [&sig![0xf3 0x0f 0x10 0x87][..], &offset].concat();
		// mov dword [rdi + offset], -1.0
		let tail = [&sig![0xc7 0x87][..], &offset, &unscheduled].concat();
		(head, tail)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::raw::util::Section;

	/// TF2's 64-bit Windows `ItemPostFrame` of 9 December 2026, with the
	/// deadline at 0x9e0.
	const WINDOWS: [u8; 54] = [
		0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0xf3, 0x0f, 0x10, 0x89, 0xe0, 0x09, 0x00, 0x00, 0x48,
		0x8b, 0xd9, 0x0f, 0x2f, 0x0d, 0x58, 0xef, 0x17, 0x00, 0x76, 0x20, 0x48, 0x8b, 0x05, 0x9f,
		0x85, 0x67, 0x00, 0xf3, 0x0f, 0x10, 0x40, 0x0c, 0x0f, 0x2f, 0xc1, 0x76, 0x0f, 0xe8, 0x90,
		0x00, 0x00, 0x00, 0xc7, 0x83, 0xe0, 0x09, 0x00, 0x00,
	];

	#[test]
	fn a_reset_too_far_from_the_load_or_a_second_witness_is_refused() {
		let mut far = windows_code();
		far.splice(0x40 + 17..0x40 + 17, vec![0x90; WITNESS_WINDOW]);
		assert!(ShortstopLayout::witness(&image(far), 0x9e0, true).is_err());

		let mut twice = windows_code();
		twice.extend(windows_code());
		assert!(ShortstopLayout::witness(&image(twice), 0x9e0, true).is_err());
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
	fn the_deadline_is_accepted_only_at_the_offset_the_code_loads_and_resets() {
		let code = windows_code();
		assert!(ShortstopLayout::witness(&image(code.clone()), 0x9e0, true).is_ok());
		assert!(ShortstopLayout::witness(&image(code.clone()), 0x9e4, true).is_err());
		// Linux's instructions are not Windows'.
		assert!(ShortstopLayout::witness(&image(code), 0x9e0, false).is_err());
	}

	#[test]
	fn the_linux_witness_needs_the_load_and_the_reset() {
		let mut code = vec![0xcc; 0x20];
		code.extend_from_slice(&[0xf3, 0x0f, 0x10, 0x87, 0x08, 0x0a, 0x00, 0x00]);
		code.extend(vec![0x90; 0x30]);
		code.extend_from_slice(&[0xc7, 0x87, 0x08, 0x0a, 0x00, 0x00, 0x00, 0x00, 0x80, 0xbf]);
		code.extend(vec![0xcc; 0x20]);
		assert!(ShortstopLayout::witness(&image(code.clone()), 0xa08, false).is_ok());
		code[0x20 + 8 + 0x30 + 9] = 0x3f;
		assert!(ShortstopLayout::witness(&image(code), 0xa08, false).is_err());
	}

	fn windows_code() -> Vec<u8> {
		let mut code = vec![0xcc; 0x40];
		code.extend_from_slice(&WINDOWS);
		code.extend_from_slice(&[0x00, 0x00, 0x80, 0xbf]);
		code.extend(vec![0xcc; 0x40]);
		code
	}
}
