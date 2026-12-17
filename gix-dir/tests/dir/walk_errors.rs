#![cfg(any(unix, windows))]

#[cfg(unix)]
use std::io;
use std::path::{Path, PathBuf};

use gix_dir::{EntryRef, entry, walk};
use gix_error::{MetadataValue, Result, TestResult, bail, message};

use crate::walk_utils::{entry, try_collect_filtered_opts};

#[derive(Default)]
struct CollectErrors {
    entries: walk::delegate::Collect,
    errors: Vec<(PathBuf, Option<bstr::BString>, &'static str, gix_error::Error)>,
    reject: bool,
}

impl walk::Delegate for CollectErrors {
    fn should_interrupt(&self) -> bool {
        false
    }

    fn emit(&mut self, entry: EntryRef<'_>, dir_status: Option<entry::Status>) -> walk::Action {
        self.entries.emit(entry, dir_status)
    }

    fn can_recurse(&mut self, _: EntryRef<'_>, default: bool) -> bool {
        default
    }

    fn visit_error(&mut self, path: &Path, operation: walk::Operation<'_>, error: gix_error::Error) -> Result<()> {
        self.errors.push((
            path.to_owned(),
            operation.relative_path().map(ToOwned::to_owned),
            operation.as_str(),
            error,
        ));
        if self.reject {
            bail!(message("the delegate declined to skip a failure"));
        }
        Ok(())
    }
}

fn walk_with_collapse(
    root: &Path,
    delegate: &mut dyn walk::Delegate,
    for_deletion: Option<walk::ForDeletionMode>,
) -> Result<walk::Outcome> {
    try_collect_filtered_opts(
        root,
        None,
        None,
        None,
        |delegate, context| {
            gix_dir::walk(
                root,
                context,
                walk::Options {
                    emit_untracked: walk::EmissionMode::CollapseDirectory,
                    emit_empty_directories: true,
                    for_deletion,
                    ..Default::default()
                },
                delegate,
            )
        },
        None::<&str>,
        delegate,
        Default::default(),
    )
    .map(|(out, _)| out)
}

#[cfg(unix)]
#[test]
fn delegates_control_recovery_from_walk_errors_except_during_deletion() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("walk-errors.sh")?;
    match std::fs::File::open(fixture.join("classification/parent/rules/.gitignore")) {
        Ok(_) => return Ok(()), // Privileged users can read mode-000 files.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {}
        Err(err) => return Err(err.into()),
    }

    for (repo, operation, failed_paths) in [
        ("listing", "read the directory", &["parent/blocked"][..]),
        (
            "classification",
            "classify worktree entry",
            &["parent/rules/.gitignore", "parent/rules/candidate"][..],
        ),
    ] {
        let root = fixture.join(repo);
        let run = |delegate: &mut dyn walk::Delegate, for_deletion| walk_with_collapse(&root, delegate, for_deletion);

        let default = run(&mut walk::delegate::Collect::default(), None);
        if repo == "listing" {
            assert_eq!(default?.read_dir_errors, 1, "the default skips a failed directory read");
        } else {
            assert!(
                default
                    .expect_err("the default propagates classification errors")
                    .is_permission_denied(),
                "the default preserves the reason classification failed"
            );
        }

        let mut delegate = CollectErrors::default();
        let out = run(&mut delegate, None)?;
        assert_eq!(
            out.read_dir_errors as usize,
            failed_paths.len(),
            "each skipped failure makes the walk incomplete"
        );
        assert_eq!(
            delegate.entries.into_entries_by_path(),
            [entry("parent/keep", entry::Status::Untracked, entry::Kind::File)],
            "skipping {operation:?} failures keeps the readable sibling and prevents collapse of its parent",
        );
        let mut failures = delegate
            .errors
            .into_iter()
            .map(|(path, relative_path, actual, err)| {
                let relative_path = relative_path.expect("the walker already has a Git path");
                assert_eq!(
                    path,
                    root.join(gix_path::from_byte_slice(&relative_path).expect("Unix path")),
                    "both paths identify the same entry"
                );
                assert_eq!(actual, operation, "the callback distinguishes the failed operations");
                assert!(
                    err.downcast_any_ref::<io::Error>().is_some_and(|err| {
                        err.kind() == io::ErrorKind::PermissionDenied && err.raw_os_error().is_some()
                    }),
                    "the callback retains the native permission error: {err:#}"
                );
                assert_eq!(
                    err.metadata().next().and_then(|values| values.get("path")),
                    Some(&MetadataValue::from(path.as_path())),
                    "the error metadata identifies the same native path as the callback"
                );
                path
            })
            .collect::<Vec<_>>();
        failures.sort();
        assert_eq!(
            failures,
            failed_paths.iter().map(|path| root.join(path)).collect::<Vec<_>>(),
            "the callback receives each failed native path exactly once"
        );

        let mut delegate = CollectErrors {
            reject: true,
            ..Default::default()
        };
        let err = run(&mut delegate, None).expect_err("the walker honors a callback that refuses to skip an error");
        assert_eq!(
            err.to_string(),
            "the delegate declined to skip a failure",
            "the caller receives the delegate's error"
        );
        assert_eq!(delegate.errors.len(), 1, "the walk stops at the first rejected failure");

        let mut delegate = CollectErrors::default();
        let err = run(&mut delegate, Some(walk::ForDeletionMode::default()))
            .expect_err("a deletion walk cannot recover from an incomplete listing");
        assert!(
            err.is_permission_denied(),
            "deletion propagates the original OS failure: {err:#}"
        );
        assert!(
            delegate.errors.is_empty(),
            "deletion never offers the failure to a tolerant delegate"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn unencodable_names_can_be_skipped_without_aliasing_or_collapsing() -> TestResult {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, str::Utf8Error};

    let parent = Path::new("parent/nested");
    let native = parent.join(OsString::from_wide(&[u16::from(b'a'), 0xd800]));
    let (root, ()) = gix_testtools::rust_fixture_read_only("walk-native-name", 1, |state| {
        if let gix_testtools::FixtureState::Uninitialized(path) = state {
            std::fs::create_dir_all(path.join(parent))?;
            std::fs::write(path.join(&native), "unpaired surrogate")?;
            std::fs::write(path.join("parent/nested/a�"), "literal replacement character")?;
            std::fs::write(path.join("parent/nested/sibling"), "readable sibling")?;
        }
        Ok(())
    })?;

    let mut delegate = CollectErrors::default();
    let out = walk_with_collapse(&root, &mut delegate, None)?;
    assert_eq!(out.read_dir_errors, 1, "one skipped name makes the walk incomplete");
    let [(path, None, operation, err)] = delegate.errors.as_slice() else {
        panic!("expected exactly one encoding diagnostic, got {:?}", delegate.errors);
    };
    assert_eq!(
        *operation, "encode worktree name as a Git path",
        "the callback identifies the failed operation"
    );
    assert_eq!(
        path,
        &root.join(&native),
        "the callback retains the exact native spelling"
    );
    assert!(
        err.downcast_any_ref::<Utf8Error>().is_some(),
        "the callback retains the encoding error: {err:#}"
    );
    assert_eq!(
        delegate.entries.into_entries_by_path(),
        [
            entry("parent/nested/a�", entry::Status::Untracked, entry::Kind::File),
            entry("parent/nested/sibling", entry::Status::Untracked, entry::Kind::File),
        ],
        "only the real replacement spelling is emitted, and the incomplete listing prevents ancestor collapse"
    );

    let mut delegate = CollectErrors::default();
    let err = walk_with_collapse(&root, &mut delegate, Some(walk::ForDeletionMode::default()))
        .expect_err("deletion must fail if an entry has no lossless Git path");
    assert!(
        err.downcast_any_ref::<Utf8Error>().is_some(),
        "deletion propagates the encoding error: {err:#}"
    );
    assert_eq!(
        err.metadata().next().and_then(|values| values.get("path")),
        Some(&MetadataValue::Path(root.canonicalize()?.join(&native))),
        "deletion callers can recover the unchanged native spelling without a callback"
    );
    assert!(delegate.errors.is_empty(), "deletion bypasses the recovery callback");
    Ok(())
}
