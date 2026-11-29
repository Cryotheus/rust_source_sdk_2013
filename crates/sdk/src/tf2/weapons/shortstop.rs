//! Shortstop's native delayed shove scheduling. The private deadline is not
//! networked or datamapped; accepting its layout requires a native-binary witness.
use super::Weapon;

use crate::raw::{
	tf2::virtuals::ITEM_POST_FRAME_SLOT,
	util::{Image, SignaturePattern, sig},
};

use crate::{Server, entities::Entity, sys};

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

	/// Validates the class RTTI and a unique native method witness before
	/// accepting its private field. A previously installed virtual hook may
	/// remain in the slot; the original code must still match exactly.
	/// Unknown builds fail closed. Call once while loading.
	pub fn load(server: Server<'_>) -> Result<Self, ShortstopError> {
		// SAFETY: The callback keeps the module containing the server factory
		// loaded while its executable/readable sections are copied.
		let image = unsafe { Image::load(server.game_server_factory().as_raw() as usize) }
			.map_err(|_| ShortstopError::Snapshot)?;
		image
			.primary_vtable("CTFPistol_ScoutPrimary", ITEM_POST_FRAME_SLOT)
			.ok_or(ShortstopError::Class)?;
		let (prefix, native_offset): (&[SignaturePattern], _) = if cfg!(target_os = "windows") {
			(
				&sig![0x40 0x53 0x48 0x83 0xec 0x20 0xf3 0x0f 0x10 0x81 0xe0 0x09 0 0 0x48 0x8b 0xd9 0x0f 0x2f 0x05 ? ? ? ? 0x76 0x1c 0x48 0x8b 0x05 ? ? ? ? 0x0f 0x2f 0x40 0x0c 0x73 0x0f 0xe8 0x94 0 0 0 0xc7 0x83 0xe0 0x09 0 0 0 0 0x80 0xbf],
				0x9e0,
			)
		} else {
			// Both builds load the deadline and reset it to -1 after Push.
			// The compiler changed the intervening time comparison and branch
			// instructions without moving the reset block at +0x30.
			(
				&sig![0xf3 0x0f 0x10 0x87 0x08 0x0a 0 0 0x0f 0x2f 0x05 ? ? ? ? 0x76 ? 0x48 0x8d 0x05 ? ? ? ? 0x48 0x8b 0 ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? 0x55 0x48 0x89 0xe5 0x48 0x83 0xec 0x10 0x48 0x89 0x7d 0xf8 0xe8 0x6f 0xf6 0xff 0xff 0x48 0x8b 0x7d 0xf8 0xc7 0x87 0x08 0x0a 0 0 0 0 0x80 0xbf],
				0xa08,
			)
		};
		Self::witness(&image, prefix, native_offset)
	}

	fn witness(
		image: &Image,
		signature: &[SignaturePattern],
		native_offset: usize,
	) -> Result<Self, ShortstopError> {
		// KHook retains virtual dispatchers after removing their callbacks.
		// Inspect the unique original executable code even when the slot has
		// been interposed.
		// Class RTTI validation above still requires an executable slot entry.
		if image.unique(signature, 1).is_none() {
			return Err(ShortstopError::Witness);
		}
		if native_offset != Self::generated_offset() {
			return Err(ShortstopError::Layout);
		}
		Ok(Self {
			offset: native_offset,
		})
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

#[cfg(test)]
mod tests {
	use super::*;
	use crate::raw::util::Section;

	#[test]
	fn interposed_slot_preserves_native_layout_proof_but_unknown_or_ambiguous_code_does_not() {
		let native = [0xf3, 0x0f, 0x10, 0x87, 0x08, 0x0a, 0, 0];
		let mut image = Image {
			base: 0x1000,
			sections: vec![
				Section {
					address: 0x1000,
					bytes: native.to_vec(),
					executable: true,
					writable: false,
				},
				// A virtual slot now points at an executable hook dispatcher.
				Section {
					address: 0x2000,
					bytes: 0x3000usize.to_ne_bytes().to_vec(),
					executable: false,
					writable: false,
				},
				Section {
					address: 0x3000,
					bytes: vec![0xcc; 16],
					executable: true,
					writable: false,
				},
			],
		};
		assert_ne!(image.read(0x3000, native.len()), Some(native.as_slice()));
		let offset = ShortstopLayout::generated_offset();
		let signature = sig![0xf3 0x0f 0x10 0x87 0x08 0x0a 0 0];
		assert!(ShortstopLayout::witness(&image, &signature, offset).is_ok());
		assert!(ShortstopLayout::witness(&image, &signature, offset + 4).is_err());
		image.sections[0].bytes[0] = 0x90;
		assert!(ShortstopLayout::witness(&image, &signature, offset).is_err());
		image.sections[0].bytes = native.repeat(2);
		assert!(ShortstopLayout::witness(&image, &signature, offset).is_err());
	}
}
