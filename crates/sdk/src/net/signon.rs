//! Two of the messages a client signs on with, read from encoded bits and
//! encoded again: `svc_ServerInfo`, which names the level and its checksum,
//! and `svc_CreateStringTable`, which creates a string table with its entries.
//!
//! The engine sends both in the block of encoded messages a client gets
//! through `SendData` as it starts to sign on. [`ServerInfo`] and
//! [`CreateStringTable`] are for code that changes such a block on its way to
//! the client, as [`rewrite`](super::outgoing::rewrite) lets it: each reads a
//! message's fields, and writes the whole message again. What the engine wrote
//! comes out of `write` bit for bit, so a caller that compares the two knows
//! that a message was understood before it changes a field.
//!
//! Neither type is a [`NetMessage`](super::NetMessage), so neither can be sent
//! on its own, and [`messages`](super::messages) has no type for these
//! messages either: they keep a client's state, and one sent out of turn
//! desynchronizes the client. The types only stand in for messages the engine
//! itself is sending.
//!
//! # Encodings
//!
//! The fields of both messages are those the
//! [walk](super::outgoing#encodings) lists, as TF2's engine writes them for
//! its protocol 24, and the walk reads the two messages with these types.
//!
//! A table's data holds its entries one after another. An entry starts with a
//! bit that is set when its index follows that of the entry before it, the
//! first being 0, and is otherwise followed by its index, in as many bits as
//! the base-2 logarithm of the table's most entries. A bit then flags the
//! entry's string. A string starts with a bit for sharing its start with one
//! of the last 32 strings sent: when set, 5 bits name that string, the oldest
//! being 0, and 5 more the number of bytes to copy from its first 31, before
//! the rest of the string follows. A last bit flags the entry's user data: as
//! many bits as the table fixes, or the data's length in bytes in 14 bits and
//! then the bytes.
//!
//! [`CreateStringTable::with_entries`] writes entries in order, each with its
//! whole string, which clients read as they read the engine's.
//! [`CreateStringTable::read_entries`] reads the other forms too, except a
//! shared start after an entry without a string, since it is not known here
//! what such an entry leaves among the last strings. The engine compresses
//! the data of its large tables, which is opaque here: it is kept and written
//! as it was sent, and its entries are not read.

#[cfg(test)]
#[path = "../tests/net/signon.rs"]
mod tests;

use super::{EncodeError, MESSAGE_TYPE_BITS, MessageId};
use crate::bitbuf::{BitReader, BitWriter, Overflow};
use std::collections::VecDeque;
use std::ffi::{CStr, CString};

/// Bits in the size, in bits, of a table's fixed user data.
const FIXED_BIT_SIZE_BITS: u32 = 4;

/// Bits in the size, in bytes, of a table's fixed user data.
const FIXED_BYTE_SIZE_BITS: u32 = 12;

/// Bits in each number of a shared start: the place of the earlier string
/// among the last sent, and the bytes copied from it.
const HISTORY_BITS: u32 = 5;

/// The strings a later one may share its start with: the last 32 sent.
const HISTORY_LEN: usize = 1 << HISTORY_BITS;

/// The bytes kept of each of the last strings sent, the most a later one may
/// copy.
const HISTORY_STRING_LEN: usize = (1 << HISTORY_BITS) - 1;

/// The most bytes of user data an entry carries in a table that fixes no
/// size.
const MAX_USER_DATA_LEN: usize = (1 << USER_DATA_LENGTH_BITS) - 1;

/// Bits in the length, in bytes, of an entry's user data in a table that
/// fixes no size.
const USER_DATA_LENGTH_BITS: u32 = 14;

/// Creates a string table on the client, with its entries
/// (`svc_CreateStringTable`).
///
/// The engine sends one for each of its tables as a client signs on. A table's
/// ID, which `svc_UpdateStringTable` names it by, is its place among them.
#[doc(alias("SVC_CreateStringTable"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateStringTable {
	/// The table's name, as sent, such as `modelprecache`.
	pub name: CString,

	/// The most entries the table holds, which sizes the number of entries
	/// and their indices in the message.
	pub max_entries: u16,

	/// The number of entries the data holds.
	pub entries: u16,

	/// The size of each entry's user data, if the table fixes one.
	pub fixed_user_data: Option<FixedUserData>,

	/// Whether the data is compressed, which leaves it opaque here.
	pub compressed: bool,

	/// The entries as sent. The message states its length in bits.
	pub data: BitWriter,
}

impl CreateStringTable {
	/// Reads a message's fields, which follow its type.
	///
	/// The data is copied as sent, compressed or not. After a failure the
	/// reader is past the fields read before it, as [`Overflow`] describes.
	pub fn read(reader: &mut BitReader<'_>) -> Result<Self, Overflow> {
		let name = reader.read_cstring()?;
		let max_entries = reader.read_u16()?;
		let entries = reader.read_ubits(count_bits(max_entries))? as u16;
		let length = reader.read_var_u32()?;

		let fixed_user_data = match reader.read_bit()? {
			true => Some(FixedUserData {
				bytes: reader.read_ubits(FIXED_BYTE_SIZE_BITS)? as u16,
				bits: reader.read_ubits(FIXED_BIT_SIZE_BITS)? as u8,
			}),

			false => None,
		};

		let compressed = reader.read_bit()?;
		let data = reader.read_bits(length as usize)?;

		Ok(Self {
			name,
			max_entries,
			entries,
			fixed_user_data,
			compressed,
			data,
		})
	}

	/// The data's length in bits, as the message states it, or an error if
	/// its 32 bits do not hold it.
	fn data_bits(&self) -> Result<u32, EncodeError> {
		u32::try_from(self.data.len()).map_err(|_| EncodeError::OutOfRange {
			field: "table data length in bits",
			value: self.data.len() as u64,
			max: u32::MAX.into(),
		})
	}

	/// The entries the data holds, in its order, or `None` if the data is
	/// compressed or does not read as the number of entries the message
	/// states, in exactly its length.
	///
	/// The engine writes a new table's entries in order from index 0, each
	/// with its string. The other forms an entry takes are read too, as they
	/// are sent: one that names its index, one without a string, and a string
	/// that shares its start with one of the last 32.
	///
	/// Nothing is guessed. `None` is also returned for an index the table has
	/// no room for, for a shared start with a string that is not among the last
	/// sent or is shorter than the bytes to copy, and for a shared start after
	/// an entry without a string, since it is not known here what such an entry
	/// leaves among the last strings.
	pub fn read_entries(&self) -> Option<Vec<SentEntry>> {
		if self.compressed {
			return None;
		}

		if let Some(fixed) = self.fixed_user_data {
			fixed.check().ok()?;
		}

		let mut reader = self.data.reader();
		let mut entries = Vec::new();
		let mut next = 0;

		// The last strings sent, until an entry without one.
		let mut history = Some(VecDeque::with_capacity(HISTORY_LEN));

		for _ in 0..self.entries {
			let index = match reader.read_bit().ok()? {
				true => next,
				false => reader.read_ubits(self.max_entries.checked_ilog2()?).ok()?,
			};

			if index >= u32::from(self.max_entries) {
				return None;
			}

			next = index + 1;

			let text = match reader.read_bit().ok()? {
				true => {
					let text = read_text(&mut reader, history.as_ref())?;

					if let Some(history) = &mut history {
						let bytes = text.as_bytes();

						if history.len() == HISTORY_LEN {
							history.pop_front();
						}

						history.push_back(bytes[..bytes.len().min(HISTORY_STRING_LEN)].to_vec());
					}

					Some(text)
				}

				false => {
					history = None;
					None
				}
			};

			let user_data = match reader.read_bit().ok()? {
				true => Some(match self.fixed_user_data {
					Some(fixed) => {
						let bits = u32::from(fixed.bits);
						let value = reader.read_ubits(bits).ok()?;

						value.to_le_bytes()[..bits.div_ceil(8) as usize].to_vec()
					}

					None => {
						let len = reader.read_ubits(USER_DATA_LENGTH_BITS).ok()?;

						reader.read_bytes(len as usize).ok()?
					}
				}),

				false => None,
			};

			entries.push(SentEntry {
				index: index as u16,
				text,
				user_data,
			});
		}

		(reader.remaining() == 0).then_some(entries)
	}

	/// A table of this one's name, most entries and size of user data that
	/// holds `entries` instead, uncompressed.
	///
	/// The entries are written in order from index 0, each with its whole
	/// string: none shares its start with an earlier one, as the strings of
	/// the engine's own tables do, which a client reads the same.
	///
	/// In a table that fixes the size of user data, an entry's user data is
	/// at most the bytes the table fixes, and only the bits it fixes are sent
	/// of it, from the lowest of its first byte, so it must hold that many.
	/// Otherwise it is sent whole, and is at most 16383 bytes long.
	///
	/// Fails if there are more entries than the table holds at most, if an
	/// entry's user data does not fit, if the table's size of user data does
	/// not fit the message, or if 32 bits do not hold the length of the data
	/// in bits.
	pub fn with_entries(&self, entries: &[StringTableEntry<'_>]) -> Result<Self, EncodeError> {
		let count = u16::try_from(entries.len())
			.ok()
			.filter(|&count| count <= self.max_entries)
			.ok_or(EncodeError::OutOfRange {
				field: "entry count",
				value: entries.len() as u64,
				max: self.max_entries.into(),
			})?;

		if let Some(fixed) = self.fixed_user_data {
			fixed.check()?;
		}

		let mut data = BitWriter::new();

		for entry in entries {
			// The entry follows the one before it, and has its whole string.
			data.write_bit(true);
			data.write_bit(true);
			data.write_bit(false);
			data.write_cstr(entry.text);

			let Some(user_data) = entry.user_data else {
				data.write_bit(false);
				continue;
			};

			data.write_bit(true);

			match self.fixed_user_data {
				Some(fixed) => {
					let bits = u32::from(fixed.bits);

					EncodeError::check_len("user data", user_data.len(), fixed.bytes.into())?;

					if user_data.len() * 8 < bits as usize {
						return Err(EncodeError::OutOfRange {
							field: "user data size in bits",
							value: bits.into(),
							max: user_data.len() as u64 * 8,
						});
					}

					data.write_ubits(leading_bits(user_data, bits), bits);
				}

				None => {
					EncodeError::check_len("user data", user_data.len(), MAX_USER_DATA_LEN)?;
					data.write_ubits(user_data.len() as u32, USER_DATA_LENGTH_BITS);
					data.write_bytes(user_data);
				}
			}
		}

		let table = Self {
			name: self.name.clone(),
			max_entries: self.max_entries,
			entries: count,
			fixed_user_data: self.fixed_user_data,
			compressed: false,
			data,
		};

		table.data_bits()?;
		Ok(table)
	}

	/// Appends the whole message to `out`: its type, then its fields.
	///
	/// What [`read`](Self::read) took from a message the engine wrote comes
	/// out bit for bit, whatever its fields hold, with the data's length in as
	/// few bytes as hold it, as the engine writes it.
	///
	/// Fails, writing nothing, only where the message has no bits for a
	/// field: for a number of entries past what the most entries give it bits
	/// for, for a fixed size of user data of 4096 bytes or 16 bits or more,
	/// and for data whose length in bits 32 bits do not hold.
	pub fn write(&self, out: &mut BitWriter) -> Result<(), EncodeError> {
		let count_bits = count_bits(self.max_entries);

		EncodeError::check_bits("entry count", self.entries.into(), count_bits)?;

		if let Some(fixed) = self.fixed_user_data {
			fixed.check()?;
		}

		let length = self.data_bits()?;

		out.write_ubits(
			MessageId::CREATE_STRING_TABLE.get().into(),
			MESSAGE_TYPE_BITS,
		);

		out.write_cstr(&self.name);
		out.write_u16(self.max_entries);
		out.write_ubits(self.entries.into(), count_bits);
		out.write_var_u32(length);

		match self.fixed_user_data {
			Some(fixed) => {
				out.write_bit(true);
				out.write_ubits(fixed.bytes.into(), FIXED_BYTE_SIZE_BITS);
				out.write_ubits(fixed.bits.into(), FIXED_BIT_SIZE_BITS);
			}

			None => out.write_bit(false),
		}

		out.write_bit(self.compressed);
		out.write_bits(&self.data);
		Ok(())
	}
}

/// The size every entry's user data has in a table that fixes one, as
/// `modelprecache` fixes a byte of which 2 bits are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedUserData {
	/// The size in bytes, below 4096.
	pub bytes: u16,

	/// The size in bits, below 16: the bits of an entry's user data that the
	/// message carries.
	pub bits: u8,
}

impl FixedUserData {
	/// Checks that both sizes fit their bits in the message.
	fn check(self) -> Result<(), EncodeError> {
		EncodeError::check_bits(
			"user data size in bytes",
			self.bytes.into(),
			FIXED_BYTE_SIZE_BITS,
		)?;

		EncodeError::check_bits(
			"user data size in bits",
			self.bits.into(),
			FIXED_BIT_SIZE_BITS,
		)
	}
}

/// An entry as a table's data holds it, which
/// [`CreateStringTable::read_entries`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentEntry {
	/// The entry's index in the table, below the table's most entries.
	pub index: u16,

	/// The entry's string, or `None` for an entry sent without one.
	pub text: Option<CString>,

	/// The entry's user data, or `None` for an entry sent without any. In a
	/// table that fixes its size, these are the bits sent, in as few bytes as
	/// hold them, the first bit being the lowest of the first byte.
	pub user_data: Option<Vec<u8>>,
}

/// The server's and the level's details (`svc_ServerInfo`), which start a
/// client's sign-on: the client loads the level it names.
#[doc(alias("SVC_ServerInfo"))]
#[derive(Debug, Clone, PartialEq)]
pub struct ServerInfo {
	/// The version of the protocol, 24 for TF2.
	pub protocol: u16,

	/// The server's spawn count: the number of levels it has loaded since it
	/// started, which the client returns with each step of its sign-on.
	pub server_count: i32,

	/// Whether the server is SourceTV's, whose clients are its spectators.
	pub source_tv: bool,

	/// Whether the server is a dedicated server rather than a listen server.
	pub dedicated: bool,

	/// The client library's CRC, which TF2's servers send as `0xffffffff`.
	pub client_crc: u32,

	/// The number of the server's classes.
	pub max_classes: u16,

	/// The MD5 of the level's map file, less its header and entities, which
	/// the client compares with that of its own file before it loads the
	/// level. [`checksummed_lumps`](crate::bsp::checksummed_lumps) yields the
	/// bytes it covers.
	pub map_md5: [u8; 16],

	/// The client's player slot, from 0.
	pub player_slot: u8,

	/// The most players the server takes.
	pub max_clients: u8,

	/// The seconds a tick lasts. Its bits are kept as read, whatever number
	/// they make.
	pub tick_interval: f32,

	/// The server's platform: `b'l'` for Linux, `b'w'` for Windows.
	pub platform: u8,

	/// The game's directory, such as `tf`.
	pub game_directory: CString,

	/// The level's name, without directory or extension, such as
	/// `cp_badlands`, which names the map file the client loads.
	pub map_name: CString,

	/// The sky's name, such as `sky_day01_01`.
	pub sky_name: CString,

	/// The server's name, as `hostname` sets it, in whatever bytes it holds.
	pub host_name: CString,

	/// Whether the server is a replay server.
	pub replay: bool,
}

impl ServerInfo {
	/// Reads a message's fields, which follow its type.
	///
	/// After a failure the reader is past the fields read before it, as
	/// [`Overflow`] describes.
	pub fn read(reader: &mut BitReader<'_>) -> Result<Self, Overflow> {
		let protocol = reader.read_u16()?;
		let server_count = reader.read_i32()?;
		let source_tv = reader.read_bit()?;
		let dedicated = reader.read_bit()?;
		let client_crc = reader.read_u32()?;
		let max_classes = reader.read_u16()?;
		let mut map_md5 = [0; 16];

		for byte in &mut map_md5 {
			*byte = reader.read_u8()?;
		}

		Ok(Self {
			protocol,
			server_count,
			source_tv,
			dedicated,
			client_crc,
			max_classes,
			map_md5,
			player_slot: reader.read_u8()?,
			max_clients: reader.read_u8()?,
			tick_interval: reader.read_f32()?,
			platform: reader.read_u8()?,
			game_directory: reader.read_cstring()?,
			map_name: reader.read_cstring()?,
			sky_name: reader.read_cstring()?,
			host_name: reader.read_cstring()?,
			replay: reader.read_bit()?,
		})
	}

	/// Appends the whole message to `out`: its type, then its fields.
	///
	/// What [`read`](Self::read) took from a message comes out bit for bit.
	/// No value is refused: every field has its bits whatever it holds, and a
	/// string takes the bytes it has, even where it is longer than a client
	/// keeps.
	pub fn write(&self, out: &mut BitWriter) {
		out.write_ubits(MessageId::SERVER_INFO.get().into(), MESSAGE_TYPE_BITS);
		out.write_u16(self.protocol);
		out.write_i32(self.server_count);
		out.write_bit(self.source_tv);
		out.write_bit(self.dedicated);
		out.write_u32(self.client_crc);
		out.write_u16(self.max_classes);
		out.write_bytes(&self.map_md5);
		out.write_u8(self.player_slot);
		out.write_u8(self.max_clients);
		out.write_f32(self.tick_interval);
		out.write_u8(self.platform);
		out.write_cstr(&self.game_directory);
		out.write_cstr(&self.map_name);
		out.write_cstr(&self.sky_name);
		out.write_cstr(&self.host_name);
		out.write_bit(self.replay);
	}
}

/// An entry for [`CreateStringTable::with_entries`] to encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StringTableEntry<'a> {
	/// The entry's string.
	pub text: &'a CStr,

	/// The entry's user data, or `None` for an entry without any, which the
	/// message tells apart from user data of zeros.
	pub user_data: Option<&'a [u8]>,
}

/// The bits a table's number of entries takes: one more than the base-2
/// logarithm of its most entries, the logarithm of 0 counting as 0.
const fn count_bits(max_entries: u16) -> u32 {
	match max_entries.checked_ilog2() {
		Some(log) => log + 1,
		None => 1,
	}
}

/// The first `bits` bits of `bytes` as a number, from the lowest bit of the
/// first byte. `bits` is below 16, and `bytes` holds at least as many.
fn leading_bits(bytes: &[u8], bits: u32) -> u32 {
	let low = bytes.first().copied().unwrap_or(0);
	let high = bytes.get(1).copied().unwrap_or(0);

	u32::from(u16::from_le_bytes([low, high])) & ((1 << bits) - 1)
}

/// Reads an entry's string: whole, or as the bytes it shares with one of the
/// strings of `history` and the rest. Returns `None` if the string does not
/// fit the bits left, if `history` is not known, or if it does not hold the
/// string or the bytes named.
fn read_text(reader: &mut BitReader<'_>, history: Option<&VecDeque<Vec<u8>>>) -> Option<CString> {
	if !reader.read_bit().ok()? {
		return reader.read_cstring().ok();
	}

	let earlier = history?.get(reader.read_ubits(HISTORY_BITS).ok()? as usize)?;
	let shared = earlier.get(..reader.read_ubits(HISTORY_BITS).ok()? as usize)?;
	let rest = reader.read_cstring().ok()?;

	CString::new([shared, rest.as_bytes()].concat()).ok()
}
