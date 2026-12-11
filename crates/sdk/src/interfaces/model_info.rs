//! `IVModelInfo`, the server's registry of precached models.

#[cfg(test)]
#[path = "../tests/interfaces/model_info.rs"]
mod tests;

use sdk_raw::util::cstr::copy_cstr;
use sdk_raw::vcall;
use std::ffi::{CStr, CString, c_int};
use std::mem::offset_of;

/// The name in the studio header of the model the engine loads in place of
/// one whose file it cannot find.
const ERROR_MODEL: &[u8] = b"error.mdl";

interface! {
	/// The server's registry of precached models (`IVModelInfo`).
	#[doc(alias("IVModelInfo"))]
	pub struct ModelInfo(sys::IVModelInfo) = Engine sdk_raw::interfaces::model_info::VERSION;
}

impl<'s> ModelInfo<'s> {
	/// Whether the model at an index, including a dynamic model's negative
	/// index, is the engine's stand-in for a model file it could not load
	/// (`error.mdl`). `false` if no model has the index, or it is not a studio
	/// model.
	///
	/// TF2's 64-bit Windows server was observed to have loaded a dynamic model,
	/// an item's per-class model, by the time the item was equipped, and to
	/// load `error.mdl` for one whose file is missing, as for an item worn by a
	/// class it has no model for. The owner's client then drew nothing for
	/// it. Linux servers have not been tested.
	pub fn is_error_model(self, index: c_int) -> bool {
		self.studio_name(index)
			.is_some_and(|name| name.to_bytes().eq_ignore_ascii_case(ERROR_MODEL))
	}

	/// The precache index of a model, such as `models/player/scout.mdl`, or
	/// `None` if the model is not precached. Dynamic models, whose indices are
	/// negative, also give `None`.
	#[doc(alias("GetModelIndex"))]
	pub fn model_index(self, name: &CStr) -> Option<c_int> {
		// SAFETY: `Server::new` guarantees the interface is live.
		let index = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetModelIndex(name.as_ptr())) };

		(index >= 0).then_some(index)
	}

	/// The name of the model at a precache index, or `None` if no model has
	/// that index.
	#[doc(alias("GetModelName"))]
	pub fn model_name(self, index: c_int) -> Option<CString> {
		// SAFETY: As for `model_index`.
		let model = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetModel(index)) };

		if model.is_null() {
			return None;
		}

		// SAFETY: As for `model_index`, and the model is live.
		unsafe { copy_cstr(vcall!(self.as_ptr() => IVModelInfo_GetModelName(model))) }
	}

	/// The number, from 1, of the attachment named `name` among the model's own
	/// (`numlocalattachments` of its studio header), as the game numbers them
	/// for `LookupAttachment` and [`ParticleAttachment::Point`], or `None` if no
	/// model has the index, it is not a studio model, or it has no attachment of
	/// the name. Names are compared without regard to case, as the game does.
	///
	/// Unlike [`lookup_attachment`](crate::tf2::animating::lookup_attachment),
	/// it needs no entity with the model, so it tells what a model clients are
	/// sent in place of the server's has. The attachments of models the model
	/// includes are not read.
	///
	/// [`ParticleAttachment::Point`]: crate::interfaces::temp_entities::ParticleAttachment::Point
	#[doc(alias("GetStudiomodel", "Studio_FindAttachment", "numlocalattachments"))]
	pub fn studio_attachment(self, index: c_int, name: &CStr) -> Option<u8> {
		// SAFETY: As for `model_index`.
		let model = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetModel(index)) };

		if model.is_null() {
			return None;
		}

		// SAFETY: As for `studio_name`.
		let studio = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetStudiomodel(model)) };

		if studio.is_null() {
			return None;
		}

		// SAFETY: As above. The header's length is read in place without forming
		// a reference to the header.
		let length = usize::try_from(unsafe { (&raw const (*studio).length).read() }).ok()?;

		if length < size_of::<sys::studiohdr_t>() {
			return None;
		}

		// SAFETY: The engine loads a studio model's file whole, as one block of
		// the length its header gives, which stays loaded while an entity uses the
		// model, and is only read here, before anything else runs.
		let file = unsafe { std::slice::from_raw_parts(studio.cast::<u8>(), length) };

		find_attachment(file, name)
	}

	/// The name a model's studio header gives, such as
	/// `player\items\scout\bonk_helmet.mdl`, or `None` if no model has the
	/// index or it is not a studio model.
	#[doc(alias("GetStudiomodel"))]
	pub fn studio_name(self, index: c_int) -> Option<CString> {
		// SAFETY: As for `model_index`.
		let model = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetModel(index)) };

		if model.is_null() {
			return None;
		}

		// SAFETY: As for `model_index`, and the model is live. The studio header
		// belongs to the model, which stays loaded while an entity uses it, and
		// its name is copied before anything else runs.
		let studio = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetStudiomodel(model)) };

		if studio.is_null() {
			return None;
		}

		// SAFETY: As above. The name is a fixed buffer within the header, read
		// in place without forming a reference to the header.
		let name = unsafe { (&raw const (*studio).name).read() };
		let bytes = name.map(|byte| byte as u8);
		let len = bytes
			.iter()
			.position(|&byte| byte == 0)
			.unwrap_or(bytes.len());

		CString::new(&bytes[..len]).ok()
	}

	/// The number of solids in the collision model of the model at an index
	/// (`vcollide_t::solidCount`), which the engine loads from the model's
	/// `.phy` file, or `None` if no model has the index or it has no collision
	/// model.
	///
	/// A ragdoll of a studio model has a physics object for each solid, and
	/// the game makes none for a model with more than 24
	/// (`RAGDOLL_MAX_ELEMENTS`).
	#[doc(alias("GetVCollide", "solidCount"))]
	pub fn vcollide_solid_count(self, index: c_int) -> Option<c_int> {
		// SAFETY: As for `model_index`.
		let model = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetModel(index)) };

		if model.is_null() {
			return None;
		}

		// SAFETY: As for `model_index`, and the model is live.
		let collide = unsafe { vcall!(self.as_ptr() => IVModelInfo_GetVCollide(model)) };

		if collide.is_null() {
			return None;
		}

		// SAFETY: The collision model belongs to the model, which stays loaded
		// while the level runs. Its bit-field is read without forming a
		// reference to it.
		Some(c_int::from(unsafe {
			sys::vcollide_t::solidCount_raw(collide)
		}))
	}
}

/// The number, from 1, of the attachment named `name` among the own
/// attachments of the studio model whose whole file, header first, is `file`,
/// as [`ModelInfo::studio_attachment`] gives it. `None` also for counts,
/// offsets or names that lie outside the file.
fn find_attachment(file: &[u8], name: &CStr) -> Option<u8> {
	let count = usize::try_from(read_int(
		file,
		offset_of!(sys::studiohdr_t, numlocalattachments),
	)?)
	.ok()?;
	let start = usize::try_from(read_int(
		file,
		offset_of!(sys::studiohdr_t, localattachmentindex),
	)?)
	.ok()?;
	let size = size_of::<sys::mstudioattachment_t>();

	for number in 0..count {
		let at = start.checked_add(number.checked_mul(size)?)?;
		let relative = isize::try_from(read_int(
			file,
			at + offset_of!(sys::mstudioattachment_t, sznameindex),
		)?)
		.ok()?;
		let text = file.get(at.checked_add_signed(relative)?..)?;
		let found = CStr::from_bytes_until_nul(text).ok()?;

		if found.to_bytes().eq_ignore_ascii_case(name.to_bytes()) {
			return u8::try_from(number + 1).ok();
		}
	}

	None
}

/// The little-endian `int` at byte `at` of `file`, if it lies within it.
fn read_int(file: &[u8], at: usize) -> Option<c_int> {
	let bytes = file.get(at..at.checked_add(4)?)?;

	Some(c_int::from_le_bytes(bytes.try_into().ok()?))
}
