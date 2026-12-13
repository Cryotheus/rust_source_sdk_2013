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

/// The most bytes a variable-length 32-bit integer takes
/// (`bitbuf::kMaxVarint32Bytes`).
const VAR_INT32_BYTES: usize = 5;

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

/// The integer encoded in the bits of `data` in `range`, as the engine's
/// `Int_Decode` reads it: `width` bits, sign-extended unless `unsigned`, or,
/// for a `varint`, seven bits at a time, low first, each byte flagging
/// whether more follow, zigzag-encoded unless `unsigned`. `None` if the range
/// does not hold exactly such a value.
pub(super) fn decode_int(
	data: &[u8],
	range: Range<usize>,
	width: u32,
	unsigned: bool,
	varint: bool,
) -> Option<i32> {
	if varint {
		let mut value = 0_u32;
		let mut position = range.start;

		for index in 0..VAR_INT32_BYTES {
			let byte = read_bits(data, range.end, position, 8)?;

			value |= (byte & 0x7f) << (7 * index);
			position += 8;

			if byte & 0x80 == 0 {
				break;
			}
		}

		return (position == range.end).then(|| {
			if unsigned {
				value as i32
			} else {
				((value >> 1) as i32) ^ -((value & 1) as i32)
			}
		});
	}

	if !(1..=32).contains(&width) || range.len() != width as usize {
		return None;
	}

	let raw = read_bits(data, range.end, range.start, width)?;

	Some(if unsigned || width == 32 {
		raw as i32
	} else {
		((raw << (32 - width)) as i32) >> (32 - width)
	})
}

/// Where the values of the properties at flattened indices `targets`, in
/// ascending order, lie in the first `bits` bits of `data`, a packed state:
/// one entry for each target, `None` if the state does not send it, or cannot
/// be read up to it. The state is read once.
///
/// `skip` is called with the index of each property up to the last target
/// and the position of its value, and returns the position after the value,
/// or `None` if it cannot be skipped.
pub(super) fn find_values(
	data: &[u8],
	bits: usize,
	targets: &[u32],
	mut skip: impl FnMut(u32, usize) -> Option<usize>,
) -> Vec<Option<Range<usize>>> {
	let mut found = vec![None; targets.len()];

	let Some(&last_target) = targets.last() else {
		return found;
	};

	let mut position = 0;
	let mut last = -1;
	let mut next = 0;

	while let Some(index) = next_index(data, bits, &mut position, last) {
		if index >= MAX_PROPS || index > last_target {
			break;
		}

		let Some(end) = skip(index, position).filter(|&end| (position..=bits).contains(&end))
		else {
			break;
		};

		while targets.get(next).is_some_and(|&target| target < index) {
			next += 1;
		}

		if targets.get(next) == Some(&index) {
			found[next] = Some(position..end);
			next += 1;
		}

		position = end;
		last = index as i32;
	}

	found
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

/// The first `bits` bits of `data` with those in each range of `values`
/// replaced by the first bits of its value: `(range, value, value_bits)`,
/// the ranges in ascending order, apart.
///
/// # Panics
///
/// If a range does not lie in the bits, overlaps the one before, or its value
/// holds fewer bits.
pub(super) fn splice_many(
	data: &[u8],
	bits: usize,
	values: &[(Range<usize>, &[u32], usize)],
) -> BitWriter {
	let added = values
		.iter()
		.map(|(_, _, value_bits)| value_bits)
		.sum::<usize>();
	let mut out = BitWriter::with_capacity(bits + added);
	let mut position = 0;

	for (range, value, value_bits) in values {
		assert!(position <= range.start && range.start <= range.end && range.end <= bits);

		out.copy(data, position..range.start);

		// SAFETY: A slice of `u32` is readable as its bytes.
		let value_bytes =
			unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), size_of_val(*value)) };

		out.copy(value_bytes, 0..*value_bits);
		position = range.end;
	}

	out.copy(data, position..bits);
	out
}

/// `props`, a list of flattened indices in ascending order, with `indices`,
/// also in ascending order, in their places, each once.
pub(super) fn with_indices(props: &[c_int], indices: &[c_int]) -> Vec<c_int> {
	let mut with = Vec::with_capacity(props.len() + indices.len());
	let (mut left, mut right) = (props.iter().peekable(), indices.iter().peekable());

	loop {
		let next = match (left.peek(), right.peek()) {
			(Some(&&a), Some(&&b)) if a < b => left.next(),
			(Some(&&a), Some(&&b)) if b < a => right.next(),

			(Some(_), Some(_)) => {
				right.next();
				left.next()
			}

			(Some(_), None) => left.next(),
			(None, Some(_)) => right.next(),
			(None, None) => break,
		};

		with.extend(next.copied());
	}

	with
}
