use super::*;

#[test]
fn a_cut_header_ends_the_list() {
	let (data, bits) = state(&[(3, 7)]);
	let mut position = 0;

	assert_eq!(next_index(&data, 5, &mut position, -1), None);
	assert_eq!(next_index(&data, bits, &mut position, -1), Some(3));
}

/// The bytes of `words`.
fn bytes(words: &[u32]) -> Vec<u8> {
	words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[test]
fn finds_the_value_of_a_sent_property() {
	let (data, bits) = state(&[(1, 9), (40, 21), (300, 33)]);

	let found = find_values(&data, bits, &[0, 40, 41, 300], skip_six);
	let range = found[1].clone().unwrap();

	assert_eq!(range.len(), 6);
	assert_eq!(read_bits(&data, bits, range.start, 6), Some(21));
	assert_eq!(found[0], None);
	assert_eq!(found[2], None);
	assert_eq!(
		read_bits(&data, bits, found[3].clone().unwrap().start, 6),
		Some(33)
	);
	assert!(find_values(&data, bits, &[], skip_six).is_empty());
}

#[test]
fn indices_are_merged_in_order_once() {
	assert_eq!(
		with_indices(&[1, 5, 9], &[0, 5, 6, 12]),
		[0, 1, 5, 6, 9, 12]
	);
	assert_eq!(with_indices(&[1, 5, 9], &[]), [1, 5, 9]);
	assert_eq!(with_indices(&[], &[3, 4]), [3, 4]);
}

#[test]
fn indices_of_every_width_read_back() {
	let props = [(0, 1), (16, 2), (33, 3), (289, 4), (290, 5), (4095, 6)];
	let (data, bits) = state(&props);

	assert_eq!(props_of(&data, bits), props);
}

#[test]
fn integers_decode_as_the_engine_encodes_them() {
	let (data, bits) = raw_bits(&[(0b1111_1110, 8), (0xfff, 12)]);

	assert_eq!(decode_int(&data, 0..8, 8, false, false), Some(-2));
	assert_eq!(decode_int(&data, 0..8, 8, true, false), Some(254));
	assert_eq!(decode_int(&data, 8..20, 12, true, false), Some(4095));
	assert_eq!(decode_int(&data, 8..20, 8, true, false), None);
	assert!(bits >= 20);
}

/// The `(index, value)` pairs of a state of 6-bit values.
fn props_of(data: &[u8], bits: usize) -> Vec<(u32, u32)> {
	let mut props = Vec::new();
	let mut position = 0;
	let mut last = -1;

	while let Some(index) = next_index(data, bits, &mut position, last) {
		props.push((index, read_bits(data, bits, position, 6).unwrap()));
		position += 6;
		last = index as i32;
	}

	assert_eq!(
		position + 1,
		bits,
		"the terminating bit follows the last value"
	);
	props
}

/// The bytes of `values`, each `(value, width)`, written in order.
fn raw_bits(values: &[(u32, u32)]) -> (Vec<u8>, usize) {
	let mut out = BitWriter::default();

	for &(value, width) in values {
		out.push(value, width);
	}

	let bits = out.len();

	(bytes(&out.into_padded_words()), bits)
}

/// Skips a value of 6 bits.
fn skip_six(_: u32, position: usize) -> Option<usize> {
	Some(position + 6)
}

#[test]
fn splicing_a_wider_value_moves_the_rest() {
	let (data, bits) = state(&[(1, 9), (40, 21), (300, 33)]);
	let range = find_values(&data, bits, &[1], skip_six)[0].clone().unwrap();

	// A 38-bit value in place of the first, then 6-bit values again.
	let spliced = splice_many(&data, bits, &[(range, &[0xdead_beef, 0x2a][..], 38)]);
	let spliced_bits = spliced.len();
	let spliced = bytes(&spliced.into_padded_words());

	assert_eq!(spliced_bits, bits + 32);

	let mut position = 0;

	assert_eq!(
		next_index(&spliced, spliced_bits, &mut position, -1),
		Some(1)
	);
	assert_eq!(
		read_bits(&spliced, spliced_bits, position, 32),
		Some(0xdead_beef)
	);
	assert_eq!(
		read_bits(&spliced, spliced_bits, position + 32, 6),
		Some(0x2a)
	);

	position += 38;

	assert_eq!(
		next_index(&spliced, spliced_bits, &mut position, 1),
		Some(40)
	);
	assert_eq!(read_bits(&spliced, spliced_bits, position, 6), Some(21));
}

#[test]
fn splicing_values_keeps_every_other_property() {
	let (data, bits) = state(&[(1, 9), (40, 21), (300, 33)]);
	let found = find_values(&data, bits, &[1, 40], skip_six);
	let (first, second) = (found[0].clone().unwrap(), found[1].clone().unwrap());

	let spliced = splice_many(&data, bits, &[(first, &[7][..], 6), (second, &[2][..], 6)]);
	let spliced_bits = spliced.len();

	assert_eq!(spliced_bits, bits);
	assert_eq!(
		props_of(&bytes(&spliced.into_padded_words()), spliced_bits),
		[(1, 7), (40, 2), (300, 33)]
	);
}

/// A packed state of `(index, value)` pairs, each value 6 bits wide, with
/// its terminating bit.
fn state(props: &[(u32, u32)]) -> (Vec<u8>, usize) {
	let mut out = BitWriter::default();
	let mut last = -1;

	for &(index, value) in props {
		write_index(&mut out, last, index);
		out.push(value, 6);
		last = index as i32;
	}

	out.push(0, 1);

	let bits = out.len();

	(bytes(&out.into_padded_words()), bits)
}

#[test]
fn variable_length_integers_decode_zigzag_unless_unsigned() {
	// 300 is 0b10_0101100: 0xac, then 0x02.
	let (data, _) = raw_bits(&[(0xac, 8), (0x02, 8)]);

	assert_eq!(decode_int(&data, 0..16, 0, true, true), Some(300));
	assert_eq!(decode_int(&data, 0..16, 0, false, true), Some(150));
	assert_eq!(decode_int(&data, 0..8, 0, true, true), None);

	let (odd, _) = raw_bits(&[(3, 8)]);

	assert_eq!(decode_int(&odd, 0..8, 0, false, true), Some(-2));
}

/// Writes the header of property `index` after `last`, as
/// `CDeltaBitsWriter::WritePropIndex` does.
fn write_index(out: &mut BitWriter, last: i32, index: u32) {
	let diff = (i64::from(index) - i64::from(last)) as u32;
	let n = -i32::from(diff < 0x11) - i32::from(diff < 0x101);

	out.push(
		(diff * 8 - 8 + 4).wrapping_add_signed(n * 2) + 1,
		(8 + n * 4 + 4 + 2 + 1) as u32,
	);
}
