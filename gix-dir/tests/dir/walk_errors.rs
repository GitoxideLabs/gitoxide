#![cfg(unix)]

use std::{
    io,
    path::{Path, PathBuf},
};

use gix_dir::{EntryRef, entry, walk};
use gix_error::{Result, TestResult, bail, message};

use crate::walk_utils::{entry, try_collect_filtered_opts};

#[derive(Default)]
struct CollectErrors {
    entries: walk::delegate::Collect,
    errors: Vec<(PathBuf, walk::Operation, gix_error::Error)>,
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

    fn visit_error(&mut self, path: &Path, operation: walk::Operation, error: gix_error::Error) -> Result<()> {
        self.errors.push((path.to_owned(), operation, error));
        if self.reject {
            bail!(message("the delegate declined to skip a failure"));
        }
        Ok(())
    }
}

#[test]
fn delegates_control_recovery_from_walk_errors_except_during_deletion() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("walk-errors.sh")?;
    match std::fs::File::open(fixture.join("classification/parent/rules/.gitignore")) {
        Ok(_) => return Ok(()), // Privileged users can read mode-000 files.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {}
        Err(err) => return Err(err.into()),
    }

    for (repo, operation, failed_paths) in [
        ("listing", walk::Operation::ReadDirectory, &["parent/blocked"][..]),
        (
            "classification",
            walk::Operation::ClassifyEntry,
            &["parent/rules/.gitignore", "parent/rules/candidate"][..],
        ),
    ] {
        let root = fixture.join(repo);
        let run = |delegate: &mut dyn walk::Delegate, for_deletion| {
            try_collect_filtered_opts(
                &root,
                None,
                None,
                None,
                |delegate, context| {
                    gix_dir::walk(
                        &root,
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
        };

        let default = run(&mut walk::delegate::Collect::default(), None);
        if operation == walk::Operation::ReadDirectory {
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
            .map(|(path, actual, err)| {
                assert_eq!(actual, operation, "the callback distinguishes the failed operations");
                assert!(
                    err.downcast_any_ref::<io::Error>().is_some_and(|err| {
                        err.kind() == io::ErrorKind::PermissionDenied && err.raw_os_error().is_some()
                    }),
                    "the callback retains the native permission error: {err:#}"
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
