//! Tests of the scan for the Windows engine's `host_timescale` gate.

use super::*;
use crate::util::Section;

const BASE: usize = 0x180000000;
const CHEATS: usize = BASE + 0x2100;

/// The sign test of TF2's 64-bit Windows engine of 9 December 2026:
/// `mov rcx, [rip+timescale]; movss xmm0, [rcx+0x54]; comiss xmm0, xmm6;
/// jbe reject`.
const DECEMBER: &[u8] = &[
	0x48, 0x8b, 0x0d, 0, 0, 0, 0, 0xf3, 0x0f, 0x10, 0x41, 0x54, 0x0f, 0x2f, 0xc6, 0x0f, 0x86, 0, 0,
	0, 0,
];

const DEMO: usize = BASE + 0x2200;

/// The sign test of TF2's 64-bit Windows engine until December 2026:
/// `mov rcx, [rip+timescale]; comiss xmm6, [rcx+0x54]; jae reject`.
const NOVEMBER: &[u8] = &[
	0x48, 0x8b, 0x0d, 0, 0, 0, 0, 0x0f, 0x2f, 0x71, 0x54, 0x0f, 0x83, 0, 0, 0, 0,
];

/// Where both rejection branches go, from the start of a fixture's section.
const REJECT: usize = 0xc0;

const TIMESCALE: usize = BASE + 0x2000;

#[test]
fn both_builds_sign_tests_lead_to_the_gate() {
	for lead in [NOVEMBER, DECEMBER] {
		assert_eq!(
			find(vec![section(0x100, lead)]).unwrap(),
			found(0x100, lead)
		);
	}
}

#[test]
fn branches_and_the_sign_test_are_checked() {
	let check = DECEMBER.len();
	// Either rejection elsewhere, or out of the section.
	for (at, reject) in [
		(check - 4, REJECT + 1),
		(check + 30, REJECT + 1),
		(check + 30, 0x1000),
	] {
		let mut code = section(0x100, DECEMBER);
		put_relative(&mut code.bytes, at, code.address + reject, code.address);
		assert!(matches!(
			find(vec![code]),
			Err(GateError::UnsupportedEngine)
		));
	}
	for (at, byte) in [
		// The gate past the time scale's load.
		(check + GATE + 1, 0x1d),
		// The time scale's load from another register.
		(check + APPLY + 3, 0x70),
		// The sign test reading another field, and not ending in a jcc.
		(11, 0x58),
		(check - 6, 0x90),
	] {
		let mut code = section(0x100, DECEMBER);
		code.bytes[at] = byte;
		assert!(matches!(
			find(vec![code]),
			Err(GateError::UnsupportedEngine)
		));
	}
}

#[test]
fn every_candidate_is_validated_and_two_are_ambiguous() {
	assert!(matches!(
		find(vec![section(0x100, DECEMBER), section(0x500, NOVEMBER)]),
		Err(GateError::AmbiguousGate)
	));

	// A match with the wrong variable must not hide the valid one or make it
	// ambiguous.
	let mut wrong = section(0x100, DECEMBER);
	put_relative(
		&mut wrong.bytes,
		DECEMBER.len() + 3,
		TIMESCALE,
		wrong.address,
	);
	assert_eq!(
		find(vec![wrong, section(0x500, NOVEMBER)]).unwrap(),
		found(0x500, NOVEMBER)
	);
}

/// Finds the gate among `code` sections, in an image whose only data
/// section holds `CHEATS`, `DEMO`, and `TIMESCALE`.
fn find(mut sections: Vec<Section>) -> Result<Found, GateError> {
	sections.push(Section {
		address: BASE + 0x2000,
		bytes: vec![0; 0x1000],
		executable: false,
		writable: true,
	});

	find_gate(
		&Image {
			base: BASE,
			sections,
		},
		TIMESCALE,
		CHEATS,
	)
}

/// What [`find`] should find in a fixture at `offset` with the sign test
/// `lead`.
fn found(offset: usize, lead: &[u8]) -> Found {
	Found {
		start: BASE + offset,
		len: lead.len() + CHECK_LEN,
		offset: lead.len() + GATE,
	}
}

#[test]
fn parents_must_be_in_data_sections() {
	let image = Image {
		base: BASE,
		sections: vec![section(0x100, DECEMBER)],
	};
	assert!(matches!(
		find_gate(&image, TIMESCALE, CHEATS),
		Err(GateError::UnsupportedEngine)
	));
	let code = BASE + 0x100;
	assert!(matches!(
		find_gate(&image, code, code),
		Err(GateError::UnsupportedEngine)
	));
}

/// Points the rel32 operand at `at`, in an instruction ending after it,
/// of code at `address`, to `target`.
fn put_relative(bytes: &mut [u8], at: usize, target: usize, address: usize) {
	let end = address + at + 4;
	let delta = i32::try_from(target as i128 - end as i128).unwrap();
	bytes[at..at + 4].copy_from_slice(&delta.to_le_bytes());
}

#[test]
fn references_must_be_the_registered_variables() {
	let check = DECEMBER.len();
	for (at, wrong) in [
		(3, CHEATS),
		(check + 3, TIMESCALE),
		(check + 37, CHEATS),
		(check + 16, BASE + 0x100),
	] {
		let mut code = section(0x100, DECEMBER);
		put_relative(&mut code.bytes, at, wrong, code.address);
		assert!(matches!(
			find(vec![code]),
			Err(GateError::UnsupportedEngine)
		));
	}
}

/// A 256-byte code section at `offset` from the image base, starting with
/// the sign test `lead` and the check after it.
fn section(offset: usize, lead: &[u8]) -> Section {
	let address = BASE + offset;
	let mut bytes = lead.to_vec();
	bytes.extend(CHECK.iter().map(|input| match input {
		SignaturePattern::Exact(byte) => *byte,
		SignaturePattern::Any => 0,
	}));
	// jnz +0x1c, and movss xmm6, [rcx+0x54], as TF2 has them.
	bytes[lead.len() + GATE] = ORIGINAL;
	bytes[lead.len() + GATE + 1] = 0x1c;
	bytes[lead.len() + APPLY + 3] = 0x71;
	bytes.resize(256, 0x90);
	let check = lead.len();
	put_relative(&mut bytes, 3, TIMESCALE, address);
	put_relative(&mut bytes, check - 4, address + REJECT, address);
	put_relative(&mut bytes, check + 3, CHEATS, address);
	put_relative(&mut bytes, check + 16, DEMO, address);
	put_relative(&mut bytes, check + 30, address + REJECT, address);
	put_relative(&mut bytes, check + 37, TIMESCALE, address);
	Section {
		address,
		bytes,
		executable: true,
		writable: false,
	}
}

#[test]
fn truncated_or_bypassed_code_is_refused_and_a_bypass_is_told_apart() {
	let mut code = section(0x100, DECEMBER);
	code.bytes.truncate(DECEMBER.len() + CHECK_LEN - 1);
	assert!(matches!(
		find(vec![code]),
		Err(GateError::UnsupportedEngine)
	));

	let mut code = section(0x100, DECEMBER);
	code.bytes[DECEMBER.len() + GATE] = REPLACEMENT;
	assert!(matches!(
		find(vec![code.clone()]),
		Err(GateError::AlreadyBypassed)
	));
	// A bypassed copy beside an intact one leaves it unclear which is real.
	assert!(matches!(
		find(vec![code, section(0x500, NOVEMBER)]),
		Err(GateError::AmbiguousGate)
	));

	let mut code = section(0x100, DECEMBER);
	code.bytes[DECEMBER.len() + GATE] = 0x74;
	assert!(matches!(
		find(vec![code]),
		Err(GateError::UnsupportedEngine)
	));
}
