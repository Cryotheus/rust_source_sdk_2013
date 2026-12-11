//! Tests of finding a studio model's attachments in its file.

use super::*;

#[test]
fn finds_attachments_by_name_from_one_ignoring_case() {
	let file = model_file(&["muzzle_l", "muzzle_r", "sentrydamage"]);

	assert_eq!(find_attachment(&file, c"muzzle_l"), Some(1));
	assert_eq!(find_attachment(&file, c"SentryDamage"), Some(3));
	assert_eq!(find_attachment(&file, c"rocket_l"), None);
}

/// A studio model file with a header and the attachments `names`, whose
/// names follow them.
fn model_file(names: &[&str]) -> Vec<u8> {
	let size = size_of::<sys::mstudioattachment_t>();
	let start = size_of::<sys::studiohdr_t>();
	let mut file = vec![0; start + size * names.len()];

	let mut put = |file: &mut Vec<u8>, at: usize, value: usize| {
		file[at..at + 4].copy_from_slice(&c_int::try_from(value).unwrap().to_le_bytes());
	};

	put(
		&mut file,
		offset_of!(sys::studiohdr_t, numlocalattachments),
		names.len(),
	);
	put(
		&mut file,
		offset_of!(sys::studiohdr_t, localattachmentindex),
		start,
	);

	for (number, name) in names.iter().enumerate() {
		let attachment = start + size * number;
		let text = file.len();

		put(
			&mut file,
			attachment + offset_of!(sys::mstudioattachment_t, sznameindex),
			text - attachment,
		);
		file.extend_from_slice(name.as_bytes());
		file.push(0);
	}

	file
}

#[test]
fn refuses_attachments_outside_the_file() {
	let mut file = model_file(&["muzzle_l"]);
	let count = offset_of!(sys::studiohdr_t, numlocalattachments);

	// More attachments than the file holds.
	file[count..count + 4].copy_from_slice(&5_i32.to_le_bytes());
	assert_eq!(find_attachment(&file, c"muzzle_l"), Some(1));
	assert_eq!(find_attachment(&file, c"rocket_l"), None);

	// A name that runs off the end, with no terminator.
	let file = model_file(&["muzzle_l"]);
	assert_eq!(find_attachment(&file[..file.len() - 1], c"muzzle_l"), None);
}
