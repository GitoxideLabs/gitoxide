use std::{
    fs, io,
    path::{Path, PathBuf},
};

use gix_odb::alternate;

mod parse {
    use std::path::PathBuf;

    use gix_odb::alternate;

    #[test]
    fn a_quote_that_is_never_closed_is_used_as_a_literal_path() {
        assert_eq!(
            alternate::parse(br#""unterminated"#).expect("no path conversion issue"),
            vec![PathBuf::from(r#""unterminated"#)],
            "broken quoting falls back to the raw line"
        );
    }

    #[test]
    fn a_properly_quoted_path_is_unquoted() {
        assert_eq!(
            alternate::parse(br#""quoted\tpath""#).expect("no path conversion issue"),
            vec![PathBuf::from("quoted\tpath")]
        );
    }

    #[test]
    fn a_quoted_path_may_contain_the_line_separator() {
        assert_eq!(
            alternate::parse(b"\"quoted\npath\"\nnext").expect("no path conversion issue"),
            vec![PathBuf::from("quoted\npath"), PathBuf::from("next")],
            "Git looks for a closing quote before treating a newline as the next separator"
        );
    }
}
pub fn alternate(
    objects_at: impl Into<PathBuf>,
    objects_to: impl Into<PathBuf>,
) -> std::result::Result<(PathBuf, PathBuf), io::Error> {
    alternate_with(objects_at, objects_to, None)
}

fn alternate_with(
    objects_at: impl Into<PathBuf>,
    objects_to: impl Into<PathBuf>,
    content_before_to: Option<&str>,
) -> std::result::Result<(PathBuf, PathBuf), io::Error> {
    let objects_to = objects_to.into();
    alternate_with_content(
        objects_at,
        objects_to.clone(),
        objects_to.to_str().expect("valid UTF-8").as_bytes().to_owned(),
        content_before_to,
    )
}

fn alternate_with_content(
    objects_at: impl Into<PathBuf>,
    objects_to: impl Into<PathBuf>,
    to_content: Vec<u8>,
    content_before_to: Option<&str>,
) -> std::result::Result<(PathBuf, PathBuf), io::Error> {
    let at = objects_at.into();
    let to = objects_to.into();
    let at_info = at.join("info");
    fs::create_dir_all(&at_info)?;
    fs::create_dir_all(&to)?;
    let contents = if let Some(content) = content_before_to {
        let mut c = vec![b'\n'];
        c.extend(content.as_bytes());
        c.extend(to_content);
        c
    } else {
        to_content
    };
    fs::write(at_info.join("alternates"), contents)?;
    Ok((at, to))
}

#[test]
fn circular_alternates_are_detected_with_relative_paths() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let tmp = tmp.path().join("sub-dir");
    std::fs::create_dir(&tmp)?;
    let (from, _) = alternate(tmp.join("a"), tmp.join("b"))?;
    alternate_with_content(
        tmp.join("b"),
        tmp.join("..").join("a"),
        Path::new("..")
            .join("a")
            .to_str()
            .expect("valid UTF-8")
            .as_bytes()
            .to_owned(),
        None,
    )?;

    let err = alternate::resolve(from, &std::env::current_dir()?)
        .expect_err("the relative alternate points back to its ancestor");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&gix_path::realpath(&tmp)?.to_string_lossy(), "<root>")]), "alternate cycles are malformed configuration", @"Alternates form a cycle -> <root>/a -> <root>/b");
    assert!(err.is_corrupted(), "alternate cycles are malformed configuration");
    assert!(
        err.probable_cause().is::<alternate::Cycle>(),
        "the alternate cycle, not its classification marker, is the probable cause"
    );
    assert_eq!(
        err.downcast_any_ref::<alternate::Cycle>()
            .expect("the discovered cycle is retained")
            .paths
            .iter()
            .map(|path| path.file_name().expect("non-root").to_str().expect("utf8"))
            .collect::<Vec<_>>(),
        ["a", "b"],
        "the cycle retains the ordered directory chain"
    );
    Ok(())
}

#[test]
fn alternates_reachable_on_multiple_paths_are_not_a_cycle() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let tmp = tmp.path();
    let (a, shared) = alternate(tmp.join("a"), tmp.join("shared"))?;
    let (b, _) = alternate(tmp.join("b"), tmp.join("shared"))?;
    let (from, _) = alternate_with_content(
        tmp.join("from"),
        &a,
        [a.to_str().expect("valid UTF-8"), b.to_str().expect("valid UTF-8")]
            .join("\n")
            .into_bytes(),
        None,
    )?;

    let mut alternates = alternate::resolve(from, &std::env::current_dir()?)?;
    alternates.sort();
    assert_eq!(
        alternates,
        [
            gix_path::realpath(a)?,
            gix_path::realpath(b)?,
            gix_path::realpath(shared)?
        ],
        "each object directory is listed once, even though 'shared' is reachable via both 'a' and 'b'"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn nested_rooted_alternates_use_the_current_drive() -> gix_testtools::TestResult {
    let (fixture, ()) = gix_testtools::rust_fixture_read_only("rooted-nested-alternates", 1, |state| {
        if let gix_testtools::FixtureState::Uninitialized(path) = state {
            let (_, nested) =
                alternate_with_content(path.join("primary"), path.join("nested"), b"../nested".to_vec(), None)?;
            let target = path.join("target");
            let rooted_target: PathBuf = target.components().skip(1).collect();
            fs::create_dir_all(nested.join("info"))?;
            fs::create_dir(&target)?;
            fs::write(
                nested.join("info/alternates"),
                gix_path::into_bstr(rooted_target)?.as_ref(),
            )?;
        }
        Ok(())
    })?;
    let primary = fixture.join("primary");
    let nested = gix_path::realpath(fixture.join("nested"))?;
    let target = gix_path::realpath(fixture.join("target"))?;
    // Use a different base drive without mapping one on the test host.
    let other_drive = Path::new(if nested.starts_with(r"X:\") { r"Y:\" } else { r"X:\" });

    assert_eq!(
        alternate::resolve(primary.clone(), &fixture)?,
        [nested.clone(), target],
        "the rooted entry resolves when the target is on the current drive"
    );
    assert_eq!(
        alternate::resolve(primary, other_drive)?,
        [nested],
        "with a different current drive, the rooted entry must not select the target on the listing drive"
    );
    Ok(())
}

#[test]
fn cycles_between_alternates_also_listed_by_the_root_are_detected() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let tmp = tmp.path();
    let (a, b) = alternate(tmp.join("a"), tmp.join("b"))?;
    alternate(&b, &a)?;
    let (from, _) = alternate_with_content(
        tmp.join("from"),
        &a,
        [a.to_str().expect("valid UTF-8"), b.to_str().expect("valid UTF-8")]
            .join("\n")
            .into_bytes(),
        None,
    )?;

    let err = alternate::resolve(from, &std::env::current_dir()?).expect_err("the alternate chain is cyclic");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&gix_path::realpath(tmp)?.to_string_lossy(), "<root>")]), "cycles reached from sibling roots retain the traversed directories", @"Alternates form a cycle -> <root>/a -> <root>/b");
    assert_eq!(
        err.downcast_any_ref::<alternate::Cycle>()
            .expect("the discovered cycle is retained")
            .paths
            .iter()
            .map(|p| p.file_name().expect("non-root").to_str().expect("utf8"))
            .collect::<Vec<_>>(),
        ["a", "b"],
        "the traversed A -> B -> A edges form a cycle even when A and B were first seen as siblings"
    );
    Ok(())
}

#[test]
fn single_link_with_comment_before_path_and_ansi_c_escape() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let non_alternate = tmp.path().join("actual");

    let (from, to) = alternate_with(tmp.path().join("a"), non_alternate, Some("# comment\n"))?;
    let alternates = alternate::resolve(from, &std::env::current_dir()?)?;
    assert_eq!(alternates.len(), 1);
    assert_eq!(
        alternates[0],
        gix_path::realpath(to)?,
        "the alternate path is canonical"
    );
    Ok(())
}

#[test]
fn no_alternate_in_first_objects_dir() -> gix_testtools::TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    assert!(alternate::resolve(tmp.path().to_owned(), &std::env::current_dir()?)?.is_empty());
    Ok(())
}
