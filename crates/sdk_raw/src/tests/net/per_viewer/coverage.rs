use super::*;

/// A leaked integer property, which a slot can hold.
fn int_prop() -> NonNull<sys::SendProp> {
	// SAFETY: A `SendProp` of zeros is a valid value, whose virtual functions
	// are never called here.
	let mut prop: sys::SendProp = unsafe { mem::zeroed() };
	prop.m_Type = sys::SendPropType_DPT_Int;

	NonNull::from(Box::leak(Box::new(prop)))
}

#[test]
fn an_entity_covered_with_its_class_is_written_only_in_that_class() {
	let ours = ptr::dangling::<sys::SendTable>();
	let other = ours.wrapping_byte_add(8);

	// SAFETY: The property is leaked, and no engine writes snapshots in tests.
	let id = unsafe { add_many(&[int_prop()], Box::new(|_| false)) }.expect("a slot is free");
	let slot = &SLOTS[id.index()];

	assert!(cover_class(id, 5, ours));
	assert!(slot.covers_write(5, ours));
	assert!(!slot.covers_write(5, other), "a late frame's other entity is left alone");

	// Covering again with another class changes the class, not the coverage.
	assert!(!cover_class(id, 5, other));
	assert!(slot.covers_write(5, other) && !slot.covers_write(5, ours));

	assert!(!set_entity(id, 5, true));
	assert!(slot.covers_write(5, ours) && slot.covers_write(5, other));

	assert!(set_entity(id, 5, false));
	assert!(!slot.covers_write(5, ours));

	// Uncovering forgets the class.
	assert!(set_entity(id, 5, true));
	assert!(slot.covers_write(5, other));

	// SAFETY: As above.
	unsafe { remove(id) };
	assert!(!slot.covers_write(5, other));
}

#[test]
fn a_key_must_be_an_integer() {
	let mut key = int_prop();

	// SAFETY: The property is leaked, and nothing else reads it.
	unsafe { key.as_mut().m_Type = sys::SendPropType_DPT_Float };

	// SAFETY: As above.
	let added = unsafe { add_many_keyed(&[int_prop()], Some(key), Box::new(|_| false)) };

	assert_eq!(added.err(), Some(AddError::NotAValue));
}

/// Writes the integer of `variant` in four bits, as an encoder of the
/// engine's writes a value after what the buffer holds.
unsafe extern "C" fn encode_nibble(
	_: *const u8,
	variant: *mut sys::DVariant,
	_: *const sys::SendProp,
	out: *mut sys::bf_write,
	_: c_int,
) {
	// SAFETY: `encode` passes a live variant and buffer, of one word here.
	unsafe {
		let writer = &mut *out.cast::<BfWrite>();
		let value = (&raw const (*variant).__bindgen_anon_1.m_Int).read();

		*writer.data.cast::<u32>() |= value.cast_unsigned() << writer.cur_bit;
		writer.cur_bit += 4;
	}
}

unsafe extern "C" fn skip_nothing(_: *const sys::SendProp, _: *mut sys::bf_read) {}

#[test]
fn an_array_is_encoded_as_its_length_and_its_elements() {
	let fns = Box::leak(Box::new(
		[const {
			PropTypeFns {
				encode: encode_nibble,
				others: [ptr::null(); 7],
				skip_prop: skip_nothing,
			}
		}; 1],
	));

	PROP_TYPE_FNS.store(fns.as_ptr().expose_provenance(), Ordering::Release);

	let element = int_prop();
	let mut array = int_prop();

	// SAFETY: The property is leaked, and nothing else reads it.
	unsafe {
		array.as_mut().m_Type = sys::SendPropType_DPT_Array;
		array.as_mut().m_pArrayProp = element.as_ptr();
		array.as_mut().m_nElements = 5;
	}

	// SAFETY: The properties are leaked.
	let (single, count) = unsafe { elements(array.as_ptr()) }.expect("an array of integers");
	let mut values = [1, 2, 3, 4, 5].map(|value| {
		// SAFETY: A `DVariant` of zeros is a valid value of every member.
		let mut variant: sys::DVariant = unsafe { mem::zeroed() };
		variant.__bindgen_anon_1.m_Int = value;
		variant
	});

	assert_eq!(single, element.as_ptr().cast_const());

	// SAFETY: The property and its encoder are the ones above.
	let encoded = unsafe { encode(single, &mut values, count, 0) };

	PROP_TYPE_FNS.store(0, Ordering::Release);

	// Three bits for a length of up to 5, then the elements in order.
	assert_eq!(encoded, Some((vec![5 | 0x5_4321 << 3], 23)));

	// An array that tells its length as it is sent has no fixed number.
	unsafe extern "C" fn length(_: *const c_void, _: c_int) -> c_int {
		0
	}

	// SAFETY: As above.
	unsafe { array.as_mut().m_ArrayLengthProxy = Some(length) };
	// SAFETY: As above.
	assert!(unsafe { elements(array.as_ptr()) }.is_none());
}
