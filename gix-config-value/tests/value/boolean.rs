use gix_config_value::Boolean;
use gix_testtools::TestResult;

#[test]
fn from_utf8_str() -> TestResult {
    assert_eq!(
        Boolean::try_from("yes")?,
        Boolean(true),
        "UTF-8 strings use the same boolean parser as byte strings"
    );
    Ok(())
}

#[test]
fn from_str_false() -> TestResult {
    assert!(!Boolean::try_from("no")?.0);
    assert!(!Boolean::try_from("off")?.0);
    assert!(!Boolean::try_from("false")?.0);
    assert!(!Boolean::try_from("0")?.0);
    assert!(!Boolean::try_from("")?.0);
    Ok(())
}

#[test]
fn from_str_true() -> TestResult {
    assert!(Boolean::try_from("yes")?.0);
    assert!(Boolean::try_from("on")?.0);
    assert!(Boolean::try_from("true")?.0);
    assert!(Boolean::try_from("1")?.0);
    assert!(Boolean::try_from("+10")?.0);
    assert!(Boolean::try_from("-1")?.0);
    Ok(())
}

#[test]
fn ignores_case() -> gix_testtools::TestResult {
    // Random subset
    for word in &["no", "yes", "on", "off", "true", "false"] {
        let first: bool = Boolean::try_from(*word)?.into();
        let second: bool = Boolean::try_from(word.to_uppercase().as_str())?.into();
        assert_eq!(first, second);
    }
    Ok(())
}

#[test]
fn from_text_only_accepts_boolean_words_and_empty_input() {
    for (input, expected) in [
        ("YES", true),
        ("oN", true),
        ("true", true),
        ("nO", false),
        ("off", false),
        ("FALSE", false),
        ("", false),
    ] {
        assert_eq!(
            Boolean::from_text(input),
            Some(Boolean(expected)),
            "{input:?} is a textual boolean"
        );
    }
    for input in ["0", "1", "0k", "auto", " ", " true", "false\x0b"] {
        assert_eq!(Boolean::from_text(input), None, "{input:?} is not a textual boolean");
    }
}

#[test]
fn numbers_are_parsed_as_integers() -> TestResult {
    // Use the same bases, suffixes, and full `i64` range as `Integer`.
    for (input, expected) in [
        ("0x10", true),
        ("0X1F", true),
        ("-0x10", true),
        ("0x0", false),
        ("010", true),
        ("017", true),
        ("1k", true),
        ("2m", true),
        ("0k", false),
        ("\x0b0k", false),
        ("\x0c1", true),
        ("-0", false),
        ("2147483647", true),  // i32::MAX
        ("-2147483648", true), // i32::MIN
        ("2147483648", true),
        ("-2147483649", true),
        ("4294967296", true),
        ("2g", true),
        ("9223372036854775807", true),  // i64::MAX
        ("-9223372036854775808", true), // i64::MIN
        ("0x7fffffffffffffff", true),
        ("-0x8000000000000000", true),
        ("-8589934592g", true), // i64::MIN after applying the suffix
    ] {
        assert_eq!(
            Boolean::try_from(input)?.0,
            expected,
            "{input:?}: zero integers are false and nonzero integers are true"
        );
    }
    Ok(())
}

#[test]
fn numbers_outside_i64_are_rejected() {
    for input in [
        "9223372036854775808",
        "-9223372036854775809",
        "0x8000000000000000",
        "-0x8000000000000001",
        "8589934592g",
        "-8589934593g",
    ] {
        assert!(
            Boolean::try_from(input).is_err(),
            "{input:?}: integers must fit in `i64` after applying any suffix"
        );
    }
}

#[test]
fn from_str_err() {
    assert!(Boolean::try_from("yesn't").is_err());
    assert!(Boolean::try_from("yesno").is_err());
    assert!(
        Boolean::try_from("08").is_err(),
        "`08` is not a valid octal number, and `git` refuses it too"
    );
}
