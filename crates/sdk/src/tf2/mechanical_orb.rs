//! Resolves the actual Short Circuit zap method from witnessed native code.
use crate::{
	Server,
	raw::util::{Image, SignaturePattern, pattern, sig},
};

use std::{ffi::c_void, ptr::NonNull};

/// A native `void CheckForPlayers(int)` address in the current game module.
#[derive(Debug, Clone, Copy)]
pub struct MechanicalOrbZap {
	address: NonNull<c_void>,
}

impl MechanicalOrbZap {
	/// Validates independently inspected reader/call/writer code once at load.
	/// Unknown or patched builds fail closed; no private field is guessed.
	pub fn load(server: Server<'_>) -> Result<Self, OrbError> {
		// SAFETY: The callback keeps the factory's game module loaded.
		let image = unsafe { Image::load(server.game_server_factory().as_raw() as usize) }
			.map_err(|_| OrbError::Snapshot)?;
		let (reader, writer, call_offset, writer_offset): (_, &[SignaturePattern], _, _) = if cfg!(
			target_os = "windows"
		) {
			(
				image.unique(&sig![0x40 0x53 0x48 0x83 0xec 0x20 0x48 0x8b 0x05 ? ? ? ? 0x48 0x8b 0xd9 0xf3 0x0f 0x10 0x81 0x78 0x06 0 0 0x0f 0x2f 0x40 0x0c 0x77 0x0a 0xba 0x02 0 0 0 0xe8 0x48 0xf5 0xff 0xff], 1).ok_or(OrbError::Reader)?,
				&sig![0x48 0x8b 0x05 ? ? ? ? 0x4c 0x8b 0xb4 0x24 0x88 0x01 0 0 0x4c 0x8b 0xac 0x24 0x90 0x01 0 0 0x48 0x8b 0xb4 0x24 0x98 0x01 0 0 0xf3 0x0f 0x10 0x40 0x0c 0xf3 0x0f 0x58 0x05 ? ? ? ? 0xf3 0x0f 0x11 0x87 0x78 0x06 0 0],
				35,
				0x488,
			)
		} else {
			// Both builds call CheckForPlayers(2) from OrbThink + 0x65.
			// The entry identifies the matching location of the gate write.
			let call = image
				.unique(&sig![0xbe 0x02 0 0 0 0xe8 0xb6 0xf0 0xff 0xff 0xeb ?], 1)
				.ok_or(OrbError::Reader)?;
			let entry = call.checked_sub(0x60).ok_or(OrbError::Reader)?;
			let head = image.read(entry, 35).ok_or(OrbError::Reader)?;
			let writer_offset = if pattern(
				head,
				&sig![0x55 0x48 0x89 0xe5 0x41 0x54 0x4c 0x8d 0x25 ? ? ? ? 0x53 0x48 0x89 0xfb 0x49 0x8b 0x04 0x24 0xf3 0x0f 0x10 0x40 0x0c 0x0f 0x2f 0x87 0xa8 0x06 0 0 0x73 0x3d],
			) {
				0x3b1
			} else if pattern(
				head,
				&sig![0x55 0x48 0x89 0xe5 0x41 0x54 0x49 0x89 0xfc 0x53 0x48 0x8d 0x1d ? ? ? ? 0x48 0x8b 0x03 0xf3 0x0f 0x10 0x40 0x0c 0x0f 0x2f 0x87 0xa8 0x06 0 0 0x73 0x3e],
			) {
				0x52a
			} else {
				return Err(OrbError::Reader);
			};
			(
				call,
				&sig![0x48 0x8d 0x05 ? ? ? ? 0xf3 0x0f 0x10 0x05 ? ? ? ? 0x48 0x8b 0 0xf3 0x0f 0x58 0x40 0x0c 0xf3 0x0f 0x11 0x83 0xa8 0x06 0 0],
				5,
				writer_offset,
			)
		};
		let address = resolve(&image, reader, writer, call_offset, writer_offset)?;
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
	#[error("could not snapshot the current native orb module")]
	Snapshot,
	#[error("native orb reader witness is absent or ambiguous in executable code")]
	Reader,
	#[error("native orb writer witness is absent or ambiguous in executable code")]
	Writer,
	#[error("native orb reader does not call an executable zap method")]
	Call,
	#[error("native orb writer does not belong to the witnessed zap method")]
	Relation,
}

fn resolve(
	image: &Image,
	reader: usize,
	writer: &[SignaturePattern],
	call_offset: usize,
	writer_offset: usize,
) -> Result<usize, OrbError> {
	let writer = image.unique(writer, 1).ok_or(OrbError::Writer)?;
	let address = image
		.call(reader.checked_add(call_offset).ok_or(OrbError::Call)?)
		.ok_or(OrbError::Call)?;
	if address.checked_add(writer_offset) != Some(writer) {
		return Err(OrbError::Relation);
	}
	Ok(address)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::raw::util::Section;

	#[test]
	fn native_call_and_writer_must_agree_in_code_even_when_data_contains_the_same_witness() {
		let reader = [0x90, 0xe8, 0x1a, 0, 0, 0];
		let mut code = vec![0xcc; 0x80];
		code[..reader.len()].copy_from_slice(&reader);
		code[0x40..0x42].copy_from_slice(&[0x12, 0x34]);
		let mut image = Image {
			base: 0x1000,
			sections: vec![
				Section {
					address: 0x1000,
					bytes: code,
					executable: true,
					writable: false,
				},
				Section {
					address: 0x2000,
					bytes: reader.to_vec(),
					executable: false,
					writable: false,
				},
			],
		};
		// Reproduces the incorrect scanner choice: it returns only the data copy.
		assert_eq!(image.matches(&reader, 1), [0x2000]);
		let resolve_witness = |image: &Image, writer_offset| {
			let address = image
				.unique(&sig![0x90 0xe8 0x1a 0 0 0], 1)
				.ok_or(OrbError::Reader)?;
			resolve(image, address, &sig![0x12 0x34], 1, writer_offset)
		};
		assert_eq!(resolve_witness(&image, 0x20), Ok(0x1020));
		assert_eq!(resolve_witness(&image, 0x21), Err(OrbError::Relation));
		image.sections[0].bytes[0x50..0x56].copy_from_slice(&reader);
		assert_eq!(resolve_witness(&image, 0x20), Err(OrbError::Reader));
	}
}
