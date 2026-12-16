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
