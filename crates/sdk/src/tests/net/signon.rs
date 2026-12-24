//! Tests of reading and writing the two sign-on messages, against messages
//! built by hand from their layouts.

use super::*;
use crate::net::outgoing::{Details, rewrite, walk};

/// A `svc_CreateStringTable` of 345 bits: `modelprecache`, of 4096 entries at
/// most with 2 bits of the user data's byte, holding an empty string with a
/// user data of 0 and `maps/itemtest.bsp` with one of 3.
const MODEL_TABLE: &str =
	"4cdb1b59191b9c5cd958d8185a1900008400200d18006200595b18dcdc4b1a5d591b5dd91c9d8bd81c1cc001";

/// A `svc_ServerInfo` of 529 bits, with the fields of [`server_info`].
const SERVER_INFO: &str = concat!(
	"0806c001000080ffffffff6b01000102030405060708090a0b0c0d0e0f02188fc2753c",
	"6c7466006974656d7465737400736b795f64617930315f303100546573740000",
);

/// A `net_SignonState` of 46 bits: state 3, at a spawn count of 7.
const SIGNON_STATE: &str = "c6c001000000";

#[test]
fn a_block_rewritten_for_another_level_keeps_its_other_messages() {
	let [info, tick, created, state] = block();
	let mut sent = BitWriter::new();

	for message in [&info, &tick, &created, &state] {
		sent.write_bits(message);
	}

	let rewritten = rewrite(sent.reader(), |message, mut at| {
		let mut out = BitWriter::new();

		at.skip(MESSAGE_TYPE_BITS as usize).ok()?;

		match message.id {
			MessageId::SERVER_INFO => {
				let mut info = ServerInfo::read(&mut at).ok()?;

				info.map_name = c"cp_another_one".to_owned();
				info.write(&mut out);
			}

			MessageId::CREATE_STRING_TABLE => {
				let table = CreateStringTable::read(&mut at).ok()?;

				table
					.with_entries(&[entry(Some(&[0]))])
					.ok()?
					.write(&mut out)
					.ok()?;
			}

			_ => return None,
		}

		Some(out)
	})
	.unwrap();

	let found: Vec<_> = walk(rewritten.reader())
		.map(|message| (message.id, message.bits))
		.collect();

	// The name grew by 6 bytes. The table lost an entry of 150 bits, and a
	// byte of the length of its data.
	assert_eq!(
		found,
		[
			(MessageId::SERVER_INFO, info.len() + 8 * 6),
			(MessageId::TICK, tick.len()),
			(MessageId::CREATE_STRING_TABLE, created.len() - 158),
			(MessageId::SIGNON_STATE, state.len()),
		]
	);

	// The tick and the state are the bits they were, where they now are.
	assert_eq!(part(&rewritten, found[0].1, tick.len()), tick);

	assert_eq!(
		part(&rewritten, rewritten.len() - state.len(), state.len()),
		state
	);
}

#[test]
fn a_server_info_reads_as_its_fields_and_writes_the_same_bits() {
	let message = bits(SERVER_INFO, 529);
	let mut reader = message.reader();

	assert_eq!(
		reader.read_ubits(MESSAGE_TYPE_BITS),
		Ok(MessageId::SERVER_INFO.get().into())
	);

	let info = ServerInfo::read(&mut reader).unwrap();

	assert_eq!(reader.remaining(), 0);
	assert_eq!(info, server_info());

	let mut again = BitWriter::new();

	info.write(&mut again);
	assert_eq!(again, message);
}

#[test]
fn a_shared_start_counts_from_the_oldest_of_the_last_32_strings() {
	let mut data = BitWriter::new();

	// One string more than are kept, so the first is forgotten.
	for index in 0..33 {
		let text = CString::new(format!("sound{index:02}.wav")).unwrap();

		write_whole(&mut data, &text);
	}

	// Seven bytes of the oldest string kept, which is the second sent.
	data.write_bit(true);
	data.write_bit(true);
	data.write_bit(true);
	data.write_ubits(0, 5);
	data.write_ubits(7, 5);
	data.write_cstr(c".mp3");
	data.write_bit(false);

	let entries = table(34, 64, &data).read_entries().unwrap();

	assert_eq!(entries[32], sent(32, Some(c"sound32.wav"), None));
	assert_eq!(entries[33], sent(33, Some(c"sound01.mp3"), None));
}

#[test]
fn a_table_of_one_entry_at_most_counts_its_entries_in_one_bit() {
	let mut data = BitWriter::new();

	// An entry that names its index, which takes no bits in such a table.
	data.write_bit(false);
	data.write_bit(true);
	data.write_bit(false);
	data.write_cstr(c"tf_gamerules");
	data.write_bit(true);
	data.write_ubits(3, 14);
	data.write_bytes(&[1, 2, 3]);

	let mut message = BitWriter::new();

	message.write_ubits(
		MessageId::CREATE_STRING_TABLE.get().into(),
		MESSAGE_TYPE_BITS,
	);

	message.write_cstr(c"GameRulesCreation");
	message.write_u16(1);
	message.write_ubits(1, 1);
	message.write_var_u32(data.len() as u32);
	message.write_bit(false);
	message.write_bit(false);
	message.write_bits(&data);

	let read = read_table(&message);

	assert_eq!(
		read,
		CreateStringTable {
			name: c"GameRulesCreation".to_owned(),
			..table(1, 1, &data)
		}
	);

	assert_eq!(written(&read), message);

	assert_eq!(
		read.read_entries(),
		Some(vec![sent(0, Some(c"tf_gamerules"), Some(&[1, 2, 3]))])
	);
}

#[test]
fn a_table_with_other_entries_is_written_bit_for_bit_and_read_back() {
	// A table whose own entries are compressed, and are left behind.
	let mut real = model_table();

	real.entries = 900;
	real.compressed = true;
	real.data.write_bytes(&[0x5a; 40]);

	let made = real
		.with_entries(&[
			StringTableEntry {
				text: c"",
				user_data: Some(&[0]),
			},
			StringTableEntry {
				text: c"maps/itemtest.bsp",
				user_data: Some(&[3]),
			},
		])
		.unwrap();

	let message = bits(MODEL_TABLE, 345);

	assert_eq!(written(&made), message);
	assert_eq!(read_table(&message), made);
	assert_eq!((made.entries, made.data.len()), (2, 164));

	assert_eq!(
		made.read_entries(),
		Some(vec![
			sent(0, Some(c""), Some(&[0])),
			sent(1, Some(c"maps/itemtest.bsp"), Some(&[3])),
		])
	);

	// Only the 2 bits the table fixes are sent of a byte of user data.
	let masked = real.with_entries(&[
		StringTableEntry {
			text: c"",
			user_data: Some(&[0xfc]),
		},
		StringTableEntry {
			text: c"maps/itemtest.bsp",
			user_data: Some(&[0xab]),
		},
	]);

	assert_eq!(masked, Ok(made));
}

#[test]
fn another_level_changes_only_its_name_and_checksum_in_a_server_info() {
	let first = bits(SERVER_INFO, 529);

	let info = ServerInfo {
		map_md5: [0xa5; 16],
		map_name: c"cp_another_one".to_owned(),
		..server_info()
	};

	let mut changed = BitWriter::new();

	info.write(&mut changed);

	// Eight bits for each of the 6 bytes the name grew by.
	assert_eq!(changed.len(), first.len() + 8 * 6);

	// The fields before the checksum, and from the slot to the game's
	// directory.
	assert_eq!(part(&changed, 0, 104), part(&first, 0, 104));
	assert_eq!(part(&changed, 232, 80), part(&first, 232, 80));

	// The sky's and host's names and the replay bit, after either name.
	assert_eq!(
		part(&changed, 312 + 8 * 15, 145),
		part(&first, 312 + 8 * 9, 145)
	);

	assert_eq!(part(&changed, 104, 128).to_bytes(), [0xa5; 16]);
	assert_eq!(part(&changed, 312, 8 * 15).to_bytes(), b"cp_another_one\0");
}

/// The first `len` bits of the bytes `hex` spells.
fn bits(hex: &str, len: usize) -> BitWriter {
	let bytes: Vec<u8> = (0..hex.len())
		.step_by(2)
		.map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
		.collect();

	let mut all = BitWriter::new();

	all.write_bytes(&bytes);
	all.reader().read_bits(len).unwrap()
}

/// The messages of a block a client signs on with, each on its own: the
/// server's details, a tick, [`MODEL_TABLE`] and the state that ends the
/// block.
fn block() -> [BitWriter; 4] {
	let mut info = BitWriter::new();
	let mut tick = BitWriter::new();

	server_info().write(&mut info);
	tick.write_ubits(MessageId::TICK.get().into(), MESSAGE_TYPE_BITS);
	tick.write_i32(1200);
	tick.write_u16(1500);
	tick.write_u16(20);

	[
		info,
		tick,
		written(&read_table(&bits(MODEL_TABLE, 345))),
		bits(SIGNON_STATE, 46),
	]
}

#[test]
fn compressed_data_is_kept_and_written_as_sent() {
	// What stands for compressed data: bits that are no entries.
	let mut data = BitWriter::new();

	for index in 0..301 {
		data.write_bit(index % 3 == 0);
	}

	let mut message = BitWriter::new();

	message.write_ubits(
		MessageId::CREATE_STRING_TABLE.get().into(),
		MESSAGE_TYPE_BITS,
	);

	message.write_cstr(c"instancebaseline");
	message.write_u16(4096);
	message.write_ubits(700, 13);
	message.write_var_u32(301);
	message.write_bit(false);
	message.write_bit(true);
	message.write_bits(&data);

	let read = read_table(&message);

	assert_eq!(
		read,
		CreateStringTable {
			name: c"instancebaseline".to_owned(),
			max_entries: 4096,
			entries: 700,
			fixed_user_data: None,
			compressed: true,
			data,
		}
	);

	assert_eq!(written(&read), message);
	assert_eq!(read.read_entries(), None);
}

#[test]
fn data_that_is_not_exactly_its_entries_is_not_read() {
	let mut two = BitWriter::new();

	write_whole(&mut two, c"a");
	write_whole(&mut two, c"b");
	assert!(table(2, 64, &two).read_entries().is_some());

	// A bit after the last entry, an entry fewer than counted, and a third
	// entry in a table of two at most.
	let mut longer = two.clone();

	longer.write_bit(false);
	assert_eq!(table(2, 64, &longer).read_entries(), None);
	assert_eq!(table(3, 64, &two).read_entries(), None);

	let mut three = two.clone();

	write_whole(&mut three, c"c");
	assert_eq!(table(3, 2, &three).read_entries(), None);

	// A start shared with a string that was not sent, and more of one than
	// it has.
	for (place, copied) in [(1, 1), (0, 2)] {
		let mut shared = BitWriter::new();

		write_whole(&mut shared, c"a");
		shared.write_bit(true);
		shared.write_bit(true);
		shared.write_bit(true);
		shared.write_ubits(place, 5);
		shared.write_ubits(copied, 5);
		shared.write_cstr(c"b");
		shared.write_bit(false);
		assert_eq!(table(2, 64, &shared).read_entries(), None);
	}

	// A start shared after an entry without a string.
	let mut unknown = BitWriter::new();

	write_whole(&mut unknown, c"a");
	unknown.write_bit(true);
	unknown.write_bit(false);
	unknown.write_bit(false);
	unknown.write_bit(true);
	unknown.write_bit(true);
	unknown.write_bit(true);
	unknown.write_ubits(0, 5);
	unknown.write_ubits(1, 5);
	unknown.write_cstr(c"b");
	unknown.write_bit(false);
	assert_eq!(table(3, 64, &unknown).read_entries(), None);
}

#[test]
fn entries_a_table_has_no_room_for_are_refused() {
	let fixed = CreateStringTable {
		max_entries: 2,
		..model_table()
	};

	assert_eq!(
		fixed.with_entries(&[entry(None); 3]),
		Err(EncodeError::OutOfRange {
			field: "entry count",
			value: 3,
			max: 2,
		})
	);

	// User data longer than the byte the table fixes, and shorter than the 2
	// bits it sends.
	assert_eq!(
		fixed.with_entries(&[entry(Some(&[3, 0]))]),
		Err(EncodeError::TooLong {
			field: "user data",
			len: 2,
			max: 1,
		})
	);

	assert_eq!(
		fixed.with_entries(&[entry(Some(&[]))]),
		Err(EncodeError::OutOfRange {
			field: "user data size in bits",
			value: 2,
			max: 0,
		})
	);

	// User data whose length its 14 bits do not hold.
	let free = CreateStringTable {
		fixed_user_data: None,
		..fixed.clone()
	};

	assert_eq!(
		free.with_entries(&[entry(Some(&[0; 16384]))]),
		Err(EncodeError::TooLong {
			field: "user data",
			len: 16384,
			max: 16383,
		})
	);

	// A number of entries that the 2 bits of a table of 2 at most do not
	// hold.
	let crowded = CreateStringTable {
		entries: 4,
		..fixed
	};

	let mut out = BitWriter::new();

	assert_eq!(
		crowded.write(&mut out),
		Err(EncodeError::OutOfRange {
			field: "entry count",
			value: 4,
			max: 3,
		})
	);

	assert!(out.is_empty());
}

#[test]
fn entries_are_read_in_every_form_they_are_sent_in() {
	let mut data = BitWriter::new();

	write_whole(&mut data, c"models/player/scout.mdl");

	// The next entry, which shares 14 bytes with the oldest of the last
	// strings, and has two bytes of user data.
	data.write_bit(true);
	data.write_bit(true);
	data.write_bit(true);
	data.write_ubits(0, 5);
	data.write_ubits(14, 5);
	data.write_cstr(c"heavy.mdl");
	data.write_bit(true);
	data.write_ubits(2, 14);
	data.write_bytes(&[7, 9]);

	// An entry that names its index, 9 in 6 bits, and shares 20 bytes with
	// the second string.
	data.write_bit(false);
	data.write_ubits(9, 6);
	data.write_bit(true);
	data.write_bit(true);
	data.write_ubits(1, 5);
	data.write_ubits(20, 5);
	data.write_cstr(c"vvd");
	data.write_bit(false);

	// The entry after that one, without a string, with user data of no bytes.
	data.write_bit(true);
	data.write_bit(false);
	data.write_bit(true);
	data.write_ubits(0, 14);

	assert_eq!(
		table(4, 64, &data).read_entries(),
		Some(vec![
			sent(0, Some(c"models/player/scout.mdl"), None),
			sent(1, Some(c"models/player/heavy.mdl"), Some(&[7, 9])),
			sent(9, Some(c"models/player/heavy.vvd"), None),
			sent(10, None, Some(&[])),
		])
	);
}

/// An entry with an empty string to encode.
fn entry(user_data: Option<&[u8]>) -> StringTableEntry<'_> {
	StringTableEntry {
		text: c"",
		user_data,
	}
}

/// `modelprecache` as the engine creates it, without entries.
fn model_table() -> CreateStringTable {
	CreateStringTable {
		name: c"modelprecache".to_owned(),
		max_entries: 4096,
		entries: 0,
		fixed_user_data: Some(FixedUserData { bytes: 1, bits: 2 }),
		compressed: false,
		data: BitWriter::new(),
	}
}

/// `len` bits of `bits`, from the bit at `start`.
fn part(bits: &BitWriter, start: usize, len: usize) -> BitWriter {
	let mut reader = bits.reader();

	reader.skip(start).unwrap();
	reader.read_bits(len).unwrap()
}

/// The table `message` creates, which is all `message` holds.
fn read_table(message: &BitWriter) -> CreateStringTable {
	let mut reader = message.reader();

	assert_eq!(
		reader.read_ubits(MESSAGE_TYPE_BITS),
		Ok(MessageId::CREATE_STRING_TABLE.get().into())
	);

	let table = CreateStringTable::read(&mut reader).unwrap();

	assert_eq!(reader.remaining(), 0);
	table
}

/// An entry as read.
fn sent(index: u16, text: Option<&CStr>, user_data: Option<&[u8]>) -> SentEntry {
	SentEntry {
		index,
		text: text.map(CStr::to_owned),
		user_data: user_data.map(<[u8]>::to_vec),
	}
}

/// The fields [`SERVER_INFO`] holds.
fn server_info() -> ServerInfo {
	ServerInfo {
		protocol: 24,
		server_count: 7,
		source_tv: false,
		dedicated: true,
		client_crc: u32::MAX,
		max_classes: 363,
		map_md5: std::array::from_fn(|index| index as u8),
		player_slot: 2,
		max_clients: 24,
		tick_interval: 0.015,
		platform: b'l',
		game_directory: c"tf".to_owned(),
		map_name: c"itemtest".to_owned(),
		sky_name: c"sky_day01_01".to_owned(),
		host_name: c"Test".to_owned(),
		replay: false,
	}
}

/// An uncompressed table of `entries` entries, `max_entries` at most, with
/// `data` and no fixed size of user data.
fn table(entries: u16, max_entries: u16, data: &BitWriter) -> CreateStringTable {
	CreateStringTable {
		name: c"downloadables".to_owned(),
		max_entries,
		entries,
		fixed_user_data: None,
		compressed: false,
		data: data.clone(),
	}
}

#[test]
fn the_walk_sizes_sign_on_messages_as_they_are_written() {
	let [info, tick, created, state] = block();
	let mut sent = BitWriter::new();

	for message in [&info, &tick, &created, &state] {
		sent.write_bits(message);
	}

	let mut messages = walk(sent.reader());

	let found: Vec<_> = messages
		.by_ref()
		.map(|message| (message.id, message.bits, message.details))
		.collect();

	assert_eq!(
		found,
		[
			(MessageId::SERVER_INFO, info.len(), Details::Other),
			(MessageId::TICK, tick.len(), Details::Tick { tick: 1200 }),
			(
				MessageId::CREATE_STRING_TABLE,
				created.len(),
				Details::Other
			),
			(MessageId::SIGNON_STATE, state.len(), Details::Other),
		]
	);

	assert_eq!(messages.remaining(), 0);
}

#[test]
fn unusual_values_of_a_server_info_are_written_as_read() {
	// A tick interval that is no number, and a name longer than a client
	// keeps, of bytes that are no text.
	let info = ServerInfo {
		protocol: 0,
		tick_interval: f32::from_bits(0x7fa0_0001),
		platform: 0,
		map_name: c"".to_owned(),
		host_name: CString::new(vec![0xff; 300]).unwrap(),
		..server_info()
	};

	let mut message = BitWriter::new();

	info.write(&mut message);

	let mut reader = message.reader();

	reader.skip(MESSAGE_TYPE_BITS as usize).unwrap();

	let read = ServerInfo::read(&mut reader).unwrap();
	let mut again = BitWriter::new();

	read.write(&mut again);
	assert_eq!(read.tick_interval.to_bits(), 0x7fa0_0001);
	assert_eq!(read.host_name, info.host_name);
	assert_eq!(again, message);
}

/// Writes an entry that follows the one before it, with its whole string and
/// no user data.
fn write_whole(data: &mut BitWriter, text: &CStr) {
	data.write_bit(true);
	data.write_bit(true);
	data.write_bit(false);
	data.write_cstr(text);
	data.write_bit(false);
}

/// The whole message that creates `table`.
fn written(table: &CreateStringTable) -> BitWriter {
	let mut out = BitWriter::new();

	table.write(&mut out).unwrap();
	out
}
