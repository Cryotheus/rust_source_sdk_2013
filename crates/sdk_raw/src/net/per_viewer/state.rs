//! The bits of an entity's packed state, as the engine encodes it
//! (`engine/dt_encode.cpp`, `CDeltaBitsWriter`): for each property sent, the
//! difference of its index from the previous one, then its value, and a
//! single `0` bit after the last.
//!
//! An index is written as `CDeltaBitsWriter::WritePropIndex` writes it: a `1`
//! bit, two bits telling the width of the difference less one, and that
//! number in 4, 8 or 12 bits, read back as
//! `CDeltaBitsReader::ReadNextPropIndex` reads it. A value's width depends on
//! its property, so the engine skips it through the property's type
//! (`g_PropTypeFns`); this module takes that as a closure.
//!
//! Bits are read and written least significant first in little-endian 32-bit
//! words, as the engine's bit buffers hold them.

#[cfg(test)]
#[path = "../../tests/net/per_viewer/state.rs"]
mod tests;

use std::ffi::c_int;
use std::ops::Range;

/// The widths of a difference after a header's two width bits.
const DELTA_WIDTHS: [u32; 4] = [4, 8, 12, 32];

/// `MAX_DATATABLE_PROPS` from `public/dt_common.h`: the most properties a
/// table flattens to, past which an index ends the list.
pub(super) const MAX_PROPS: u32 = 4096;

/// Bits written least significant first into 32-bit words, as the engine's
/// `bf_write` writes them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct BitWriter {
	words: Vec<u32>,
	len: usize,
}

impl BitWriter {
	/// A writer with room for `bits` bits before it grows.
	pub fn with_capacity(bits: usize) -> Self {
		Self {
			words: Vec::with_capacity(bits.div_ceil(32) + 1),
			len: 0,
		}
	}

	/// Appends the bits of `data` in `range`.
	///
	/// # Panics
	///
	/// If `data` holds fewer bits than the range ends at.
	pub fn copy(&mut self, data: &[u8], range: Range<usize>) {
		let mut position = range.start;

		while position < range.end {
			let width = (range.end - position).min(32) as u32;

			self.push(
				read_bits(data, range.end, position, width).expect("the range lies in the data"),
				width,
			);

			position += width as usize;
		}
	}

	/// The words written, with a trailing word of zeros the engine may read
	/// past the last bit.
	pub fn into_padded_words(mut self) -> Vec<u32> {
		self.words.push(0);
		self.words
	}

	/// How many bits were written.
	pub fn len(&self) -> usize {
		self.len
	}

	/// Appends the `width` low bits of `value`, `width` at most 32.
	pub fn push(&mut self, value: u32, width: u32) {
		debug_assert!(width <= 32);

		if width == 0 {
			return;
		}

		let value = if width == 32 {
			value
		} else {
			value & ((1 << width) - 1)
		};

		let offset = (self.len % 32) as u32;

		if offset == 0 {
			self.words.push(value);
		} else {
			*self.words.last_mut().expect("a partial word was written") |= value << offset;

			if offset + width > 32 {
				self.words.push(value >> (32 - offset));
			}
		}

		self.len += width as usize;
	}
}

/// Where the value of the property at flattened index `target` lies in the
/// first `bits` bits of `data`, a packed state, or `None` if the state does
/// not send it, or cannot be read.
///
/// `skip` is called with the index of each property before the target and
/// the position of its value, and returns the position after the value, or
/// `None` if it cannot be skipped. It is also called for the target, to tell
/// where its value ends.
pub(super) fn find_value(
	data: &[u8],
	bits: usize,
	target: u32,
	mut skip: impl FnMut(u32, usize) -> Option<usize>,
) -> Option<Range<usize>> {
	let mut position = 0;
	let mut last = -1;

	while let Some(index) = next_index(data, bits, &mut position, last) {
		if index >= MAX_PROPS || index > target {
			return None;
		}

		let end = skip(index, position).filter(|&end| (position..=bits).contains(&end))?;

		if index == target {
			return Some(position..end);
		}

		position = end;
		last = index as i32;
	}

	None
}

/// Reads the index of the next property, after `last` (-1 before the first),
/// at `*position` in the first `bits` bits of `data`, and moves the position
/// past it, as `CDeltaBitsReader::ReadNextPropIndex` does. Returns `None` at
/// the end of the list, or if the list is cut short.
pub(super) fn next_index(data: &[u8], bits: usize, position: &mut usize, last: i32) -> Option<u32> {
	let header = read_bits(data, bits, *position, 7)?;

	if header & 1 == 0 {
		return None;
	}

	let encoding = (header >> 1) & 3;

	let delta = if encoding == 0 {
		*position += 7;
		header >> 3
	} else {
		// The difference starts after the three bits telling its width.
		let width = DELTA_WIDTHS[encoding as usize];
		let delta = read_bits(data, bits, *position + 3, width)?;

		*position += 3 + width as usize;
		delta
	};

	u32::try_from(i64::from(last) + 1 + i64::from(delta)).ok()
}

/// The `width` bits of `data` at `position`, `width` at most 32, or `None`
/// if they run past its first `bits` bits or past `data`.
pub(super) fn read_bits(data: &[u8], bits: usize, position: usize, width: u32) -> Option<u32> {
	let end = position.checked_add(width as usize)?;

	if end > bits || end > data.len() * 8 {
		return None;
	}

	let mut value = 0_u64;
	let first = position / 8;
	let last = end.div_ceil(8);

	for (shift, byte) in data[first..last].iter().enumerate() {
		value |= u64::from(*byte) << (shift * 8);
	}

	value >>= position % 8;

	Some((value & ((1_u64 << width) - 1)) as u32)
}

/// The first `bits` bits of `data` with those in `range` replaced by the
/// first `value_bits` bits of `value`.
///
/// # Panics
///
/// If `range` does not lie in the bits, or `value` holds fewer bits.
pub(super) fn splice(
	data: &[u8],
	bits: usize,
	range: Range<usize>,
	value: &[u32],
	value_bits: usize,
) -> BitWriter {
	assert!(range.start <= range.end && range.end <= bits);

	let mut out = BitWriter::with_capacity(bits - range.len() + value_bits);

	out.copy(data, 0..range.start);

	// SAFETY: A slice of `u32` is readable as its bytes.
	let value_bytes =
		unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), size_of_val(value)) };

	out.copy(value_bytes, 0..value_bits);
	out.copy(data, range.end..bits);
	out
}

/// `props`, a list of flattened indices in ascending order, with `index` in
/// its place, unless it holds it already.
pub(super) fn with_index(props: &[c_int], index: c_int) -> Vec<c_int> {
	let mut with = props.to_vec();

	if let Err(at) = with.binary_search(&index) {
		with.insert(at, index);
	}

	with
}
