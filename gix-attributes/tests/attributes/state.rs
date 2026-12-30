use gix_attributes::StateRef;

const ILLFORMED_UTF8: &[u8] = b"\xC3\x28\x41";

mod value {
    use gix_attributes::state::ValueRef;

    use crate::state::ILLFORMED_UTF8;

    #[test]
    fn from_bytes() {
        assert_eq!(ValueRef::from_bytes(ILLFORMED_UTF8).as_bstr(), ILLFORMED_UTF8);
        assert_eq!(ValueRef::from_bytes("utf8".as_bytes()).as_bstr(), "utf8");
    }
}

#[test]
fn only_a_bare_attribute_is_set() {
    assert!(StateRef::Set.is_set());
    for state in [
        StateRef::Unset,
        StateRef::Unspecified,
        StateRef::from_bytes(b""),
        StateRef::from_bytes(b"true"),
        StateRef::from_bytes(b"false"),
    ] {
        assert!(!state.is_set(), "{state:?} is distinct from a bare attribute");
    }
}

#[test]
fn boolean_states_and_assigned_values_are_distinct() {
    assert_eq!(StateRef::Set.as_bool(), Some(true));
    assert_eq!(StateRef::Unset.as_bool(), Some(false));
    assert_eq!(StateRef::Unspecified.as_bool(), None);
    for state in [StateRef::Set, StateRef::Unset, StateRef::Unspecified] {
        assert_eq!(state.as_bstr(), None, "{state:?} has no assigned value");
    }
    for value in [b"".as_slice(), b"true", b"false", ILLFORMED_UTF8] {
        assert_eq!(
            StateRef::from_bytes(value).as_bool(),
            None,
            "values are never parsed as booleans"
        );
        let bytes = StateRef::from_bytes(value).as_bstr();
        assert_eq!(
            bytes,
            Some(bstr::BStr::new(value)),
            "the value outlives the temporary state"
        );
    }
}

#[test]
#[expect(invalid_from_utf8)]
fn from_value() {
    assert!(std::str::from_utf8(ILLFORMED_UTF8).is_err());
    assert!(
        matches!(StateRef::from_bytes(ILLFORMED_UTF8), StateRef::Value(v) if v.as_bstr() == ILLFORMED_UTF8),
        "this can round-trip with care"
    );
}
