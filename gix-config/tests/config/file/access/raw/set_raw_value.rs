use crate::TestResult;

fn file(input: &str) -> gix_config::File {
    input.parse().unwrap()
}

fn assert_set_value(value: &str) {
    let mut file = file("[a]\nk=c\nk=d");
    file.set_raw_value_by("a", None, "k", value).unwrap();
    assert_eq!(file.raw_value("a.k").unwrap(), value);

    let file: gix_config::File = file.to_string().parse().unwrap();
    assert_eq!(
        file.raw_value("a.k").unwrap(),
        value,
        "{file} didn't have expected value {value}"
    );
}

#[test]
fn single_line() {
    assert_set_value("hello world");
}

#[test]
fn starts_with_whitespace() {
    assert_set_value("\ta");
    assert_set_value(" a");
}

#[test]
fn ends_with_whitespace() {
    assert_set_value("a\t");
    assert_set_value("a ");
}

#[test]
fn quotes_and_backslashes() {
    assert_set_value(r#""hello"\"there"\\\b\x"#);
}

#[test]
fn multi_line() {
    assert_set_value("a\nb   \n\t   c");
}

#[test]
fn comment_included() {
    assert_set_value(";hello ");
    assert_set_value(" # hello");
}

#[test]
fn non_existing_values_cannot_be_set() -> TestResult {
    let mut file = gix_config::File::default();
    file.set_raw_value_by("new", None, "key", "value")?;
    file.set_raw_value_by("new", "subsection", "key", "subsection-value")?;

    assert_eq!(file.string("new.key").expect("present"), "value");
    assert_eq!(
        file.string_by("new", Some("subsection".into()), "key")
            .expect("present"),
        "subsection-value"
    );
    Ok(())
}

#[test]
fn accepts_short_lived_keys() -> TestResult {
    let mut file = gix_config::File::default();
    let key = String::from("new.key");

    file.set_raw_value(key.as_str(), "value")?;

    assert_eq!(file.string("new.key").expect("present"), "value");
    Ok(())
}

#[test]
fn invalid_value_names_fail_without_creating_a_section() {
    let mut file = gix_config::File::default();
    let err = file.set_raw_value_by("new", None, "not.valid", "value").unwrap_err();
    assert!(err.is_validation());
    insta::assert_debug_snapshot!(err, "invalid value names fail without creating a section", @r#"Valid value names consist of alphanumeric characters or dashes, starting with an alphabetic character., input="not.valid""#);
    assert_eq!(file.sections().count(), 0, "validation precedes section creation");
}

#[test]
fn setting_an_implicit_value_makes_it_explicit() -> TestResult {
    for (key, value) in [("FileMode", "false"), ("FileMode  ", "")] {
        let mut config = file(&format!(
            "[core]
             {key}\r\n"
        ));
        assert_eq!(
            config.set_raw_value("core.filemode", value)?,
            Some("".into()),
            "{key:?} set to {value:?}: the previous value of a bare key is empty"
        );
        assert_eq!(
            config.string_implicit("core.filemode"),
            Some(Some(value.into())),
            "{key:?} set to {value:?}: the value is explicit now"
        );
        let output = config.to_string();
        assert!(
            output.ends_with(&format!("FileMode={value}\r\n")),
            "{key:?} set to {value:?}: a separator follows the key and the line ending stays, got {output:?}"
        );
        let parsed: gix_config::File = output.parse()?;
        assert_eq!(
            parsed.string_implicit("core.filemode"),
            Some(Some(value.into())),
            "{key:?} set to {value:?}: the written file reads back the same value"
        );
    }
    Ok(())
}
