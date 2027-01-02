use gix_date::parse::TimeBuf;
use gix_hash::ObjectId;
use gix_lock::acquire::Fail;
use gix_object::bstr::{BString, ByteSlice};
use gix_ref::{
    Target,
    file::{
        ReferenceExt,
        transaction::{self, PackedRefs},
    },
    store::WriteReflog,
    transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog},
};
use gix_testtools::{Result, TestResult};

use crate::{
    file::{
        EmptyCommit, store_with_packed_refs, store_writable,
        transaction::prepare_and_commit::{
            committer, create_at, create_symbolic_at, delete_at, empty_store, log_line, reflog_lines,
        },
    },
    hex_to_id,
};

mod collisions;

#[test]
fn reflog_messages_preserve_bytes() -> Result {
    let (_keep, store) = empty_store()?;
    for (index, message) in [b"".as_slice(), b"plain text", b"raw \xff\xfe bytes"]
        .into_iter()
        .enumerate()
    {
        let name = format!("refs/heads/message-{index}");
        store
            .transaction()
            .prepare(
                [RefEdit::update(
                    name.as_str().try_into()?,
                    ObjectId::empty_tree(crate::fixture_hash_kind()),
                    PreviousValue::MustNotExist,
                    message,
                )],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;

        let lines = reflog_lines(&store, &name)?;
        assert_eq!(lines.len(), 1, "each update writes one reflog entry");
        assert_eq!(
            lines[0].message, message,
            "writing does not perform a lossy UTF-8 conversion"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn shared_reflogs_can_be_appended_by_another_owner() -> TestResult {
    use std::{
        fs,
        os::unix::{fs::MetadataExt, fs::PermissionsExt, process::CommandExt},
        process::Command,
    };

    const CHILD_FIXTURE: &str = "GIX_REF_TEST_CHILD_FIXTURE";
    const SECOND_USER_ID: u32 = 65534;
    if let Some(path) = std::env::var_os(CHILD_FIXTURE) {
        let path = std::path::PathBuf::from(path);
        let log_path = path.join(".git/logs/HEAD");
        let metadata = fs::metadata(&log_path)?;
        assert_eq!(metadata.uid(), 0, "the first user still owns the reflog");
        assert_eq!(
            metadata.gid(),
            SECOND_USER_ID,
            "the second user can write via the group"
        );
        assert_eq!(
            metadata.mode() & 0o777,
            0o664,
            "the reflog has a different mode from the policy"
        );
        let err = fs::set_permissions(&log_path, fs::Permissions::from_mode(0o660))
            .expect_err("the second user can append but cannot chmod this reflog");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

        // The trust exception is local to this command and this disposable ownership test.
        gix_testtools::git(
            &path,
            "-c safe.directory='*' -c core.sharedRepository=0660 reset --soft HEAD~",
        )?;
        let commit_id = ObjectId::from_hex(
            gix_testtools::git(&path, "-c safe.directory='*' rev-parse 'HEAD@{1}'")?
                .trim()
                .as_bytes(),
        )?;
        let mut store = gix_ref::file::Store::at(path.join(".git"), crate::fixture_hash_kind());
        store.shared_repository_permissions = gix_fs::SharedPermissions::Explicit(0o660);
        let before = reflog_lines(&store, "HEAD")?.len();
        store
            .transaction()
            .prepare(
                [RefEdit::update(
                    "HEAD".try_into()?,
                    commit_id,
                    PreviousValue::MustExist,
                    "gix update",
                )],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;
        assert_eq!(
            reflog_lines(&store, "HEAD")?.len(),
            before + 1,
            "gix appends to the other user's reflog just as Git does"
        );
        let metadata = fs::metadata(log_path)?;
        assert_eq!(metadata.uid(), 0, "appending preserves ownership");
        assert_eq!(
            metadata.mode() & 0o777,
            0o664,
            "appending succeeds without changing the mode"
        );
        return Ok(());
    }

    let dir = gix_testtools::tempfile::TempDir::new()?;
    if fs::metadata(dir.path())?.uid() != 0 {
        eprintln!("skipping second-owner scenario: creating another UID requires root");
        return Ok(());
    }
    drop(dir);
    let dir = gix_testtools::scripted_fixture_writable("make_shared_ref_repository.sh")?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777))?;
    // Copying recreates directories without their shared modes; allow the second user to create ref locks.
    for name in [".git", ".git/refs/heads"] {
        fs::set_permissions(dir.path().join(name), fs::Permissions::from_mode(0o2777))?;
    }
    for name in ["HEAD", "refs/heads/main"] {
        let path = dir.path().join(".git/logs").join(name);
        std::os::unix::fs::chown(&path, None, Some(SECOND_USER_ID))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o664))?;
    }
    let thread = std::thread::current();
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            thread.name().expect("libtest names its test threads"),
            "--nocapture",
        ])
        .env(CHILD_FIXTURE, dir.path())
        .current_dir(dir.path())
        .uid(SECOND_USER_ID)
        .gid(SECOND_USER_ID)
        .output();
    let output = match output {
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("skipping second-owner scenario: changing UID is unavailable: {err}");
            return Ok(());
        }
        output => output?,
    };
    assert!(
        output.status.success(),
        "the second user can update shared references: {}\n{}",
        output.stdout.as_bstr(),
        output.stderr.as_bstr()
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn shared_permissions_cover_refs_reflogs_and_packed_refs() -> TestResult {
    use std::{fs, os::unix::fs::PermissionsExt};

    let (_keep, mut store) = empty_store()?;
    store.shared_repository_permissions = gix_fs::SharedPermissions::Explicit(0o640);
    let commit_id = ObjectId::empty_blob(crate::fixture_hash_kind());
    store
        .transaction()
        .packed_refs(PackedRefs::DeletionsAndNonSymbolicUpdates(Box::new(EmptyCommit)))
        .prepare(
            ["HEAD", "refs/heads/nested/topic", "refs/heads/keep"]
                .into_iter()
                .map(|name| {
                    RefEdit::update(
                        name.try_into().expect("valid test reference name"),
                        commit_id,
                        PreviousValue::MustNotExist,
                        "initial",
                    )
                }),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;
    for name in [
        "HEAD",
        "refs/heads/nested/topic",
        "logs/HEAD",
        "logs/refs/heads/nested/topic",
        "packed-refs",
    ] {
        assert_eq!(
            fs::metadata(store.git_dir().join(name))?.permissions().mode() & 0o777,
            0o640,
            "{name} honors the shared permission policy"
        );
    }
    for name in ["refs/heads/nested", "logs/refs/heads/nested"] {
        assert_eq!(
            fs::metadata(store.git_dir().join(name))?.permissions().mode() & 0o777,
            0o750,
            "new reference and reflog directories provide search access"
        );
    }

    store.shared_repository_permissions = gix_fs::SharedPermissions::Explicit(0o660);
    let next_commit_id = ObjectId::empty_tree(crate::fixture_hash_kind());
    store
        .transaction()
        .prepare(
            [
                RefEdit::update("HEAD".try_into()?, next_commit_id, PreviousValue::MustExist, "update"),
                RefEdit::delete("refs/heads/keep".try_into()?, PreviousValue::MustExist),
            ],
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;
    for name in ["HEAD", "logs/HEAD", "packed-refs"] {
        assert_eq!(
            fs::metadata(store.git_dir().join(name))?.permissions().mode() & 0o777,
            0o660,
            "updates to {name} honor the current policy, including existing packed buffers"
        );
    }
    assert_eq!(
        reflog_lines(&store, "HEAD")?.len(),
        2,
        "permission changes preserve existing reflog entries"
    );
    Ok(())
}

#[test]
fn symbolic_reference_reflogs_match_git() -> TestResult {
    use std::{io::Write as _, process::Stdio};

    let entries = |store: &gix_ref::file::Store| -> Result<Vec<_>> {
        Ok(reflog_lines(store, "HEAD")?
            .into_iter()
            .map(|entry| (entry.previous_oid, entry.new_oid, entry.message))
            .collect())
    };
    for packed in [false, true] {
        let (ours, store) = store_writable("make_multi_hop_ref.sh")?;
        let (theirs, git_store) = store_writable("make_multi_hop_ref.sh")?;
        if packed {
            gix_testtools::git(ours.path(), "pack-refs --all --prune")?;
            gix_testtools::git(theirs.path(), "pack-refs --all --prune")?;
        }
        for (target, message) in [
            ("refs/tags/t1", "same object"),
            ("refs/tags/t1", "same symbolic target"),
            ("refs/tags/t1", ""),
            ("refs/multi-hop2", "tag object through symbolic chain"),
            ("refs/heads/missing", "dangling target"),
            ("refs/heads/main", "return from unborn"),
        ] {
            store
                .transaction()
                .prepare(
                    [RefEdit::update(
                        "HEAD".try_into()?,
                        Target::Symbolic(target.try_into()?),
                        PreviousValue::Any,
                        message,
                    )],
                    Fail::Immediately,
                    Fail::Immediately,
                )?
                .commit(committer().to_ref(&mut TimeBuf::default()))?;
            let mut command = gix_testtools::git_command(theirs.path());
            command.arg("symbolic-ref");
            if !message.is_empty() {
                command.args(["-m", message]);
            }
            let output = command.args(["HEAD", target]).output()?;
            assert!(output.status.success(), "Git accepts the symbolic update: {output:?}");
            assert_eq!(
                entries(&store)?,
                entries(&git_store)?,
                "symbolic reflog IDs and messages match Git for {message}, packed={packed}"
            );
        }
        let old_id = store
            .find("refs/heads/main")?
            .target
            .try_id()
            .expect("main is direct")
            .to_owned();
        store
            .transaction()
            .prepare(
                [RefEdit::update(
                    "HEAD".try_into()?,
                    old_id,
                    PreviousValue::Any,
                    "detach same object",
                )],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;
        gix_testtools::git(
            theirs.path(),
            &format!("update-ref --no-deref -m 'detach same object' HEAD {old_id}"),
        )?;
        assert_eq!(
            entries(&store)?,
            entries(&git_store)?,
            "detaching a symbolic reference logs even when its object stays the same, packed={packed}"
        );

        let next_commit = "commit-tree refs/heads/main^{tree} -p refs/heads/main -m next";
        let new_id = gix_testtools::git(ours.path(), next_commit)?;
        assert_eq!(
            new_id,
            gix_testtools::git(theirs.path(), next_commit)?,
            "both transaction oracles contain the same commit"
        );
        let new_id = ObjectId::from_hex(new_id.trim().as_bytes())?;
        for (case, target_exists, target_first) in [
            ("existing-target-first", true, true),
            ("existing-symref-first", true, false),
            ("missing-target-first", false, true),
            ("missing-symref-first", false, false),
        ] {
            let target = format!("refs/heads/{case}");
            for directory in [ours.path(), theirs.path()] {
                gix_testtools::git(directory, "symbolic-ref -m setup HEAD refs/heads/main")?;
                if target_exists {
                    gix_testtools::git(directory, &format!("update-ref {target} {old_id}"))?;
                }
                if packed {
                    gix_testtools::git(directory, "pack-refs --all --prune")?;
                }
            }
            let mut edits = vec![
                RefEdit::update(target.as_str().try_into()?, new_id, PreviousValue::Any, case),
                RefEdit::update(
                    "HEAD".try_into()?,
                    Target::Symbolic(target.as_str().try_into()?),
                    PreviousValue::Any,
                    case,
                ),
            ];
            let mut commands = [
                format!("update {target} {new_id}"),
                format!("symref-update HEAD {target}"),
            ];
            if !target_first {
                edits.reverse();
                commands.reverse();
            }
            store
                .transaction()
                .prepare(edits, Fail::Immediately, Fail::Immediately)?
                .commit(committer().to_ref(&mut TimeBuf::default()))?;
            let mut child = gix_testtools::git_command(theirs.path())
                .args(["update-ref", "--stdin", "--no-deref", "-m", case])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            child
                .stdin
                .take()
                .expect("stdin is piped")
                .write_all(format!("{}\n", commands.join("\n")).as_bytes())?;
            let output = child.wait_with_output()?;
            assert!(
                output.status.success(),
                "Git accepts the ordered transaction: {output:?}"
            );
            assert_eq!(
                entries(&store)?,
                entries(&git_store)?,
                "symbolic logs resolve target values in commit order for {case}, packed={packed}"
            );
        }
    }
    Ok(())
}

#[test]
fn symbolic_reflogs_resolve_namespaced_targets() -> TestResult {
    for packed in [false, true] {
        let (directory, mut store) = store_writable("make_multi_hop_ref.sh")?;
        let commit_id = store
            .find("refs/heads/main")?
            .target
            .try_id()
            .expect("main is direct")
            .to_owned();
        let tag_id = store
            .find("refs/tags/dt2")?
            .target
            .try_id()
            .expect("the annotated tag is direct")
            .to_owned();
        for (name, object_id) in [
            ("refs/heads/namespaced-only", commit_id),
            ("refs/tags/namespaced-only", tag_id),
        ] {
            gix_testtools::git(
                directory.path(),
                &format!("update-ref refs/namespaces/foo/{name} {object_id}"),
            )?;
        }
        if packed {
            gix_testtools::git(directory.path(), "pack-refs --all --prune")?;
        }
        store.namespace = Some(gix_ref::namespace::expand("foo")?);
        store.write_reflog = WriteReflog::Always;
        for target in ["refs/heads/namespaced-only", "refs/tags/namespaced-only"] {
            store
                .transaction()
                .prepare(
                    [RefEdit::update(
                        "HEAD".try_into()?,
                        Target::Symbolic(target.try_into()?),
                        PreviousValue::Any,
                        "namespaced symbolic update",
                    )],
                    Fail::Immediately,
                    Fail::Immediately,
                )?
                .commit(committer().to_ref(&mut TimeBuf::default()))?;
        }
        let actual: Vec<_> = reflog_lines(&store, "HEAD")?
            .into_iter()
            .map(|entry| (entry.previous_oid, entry.new_oid))
            .collect();
        assert_eq!(
            actual,
            vec![
                (ObjectId::null(crate::fixture_hash_kind()), commit_id),
                (commit_id, tag_id)
            ],
            "namespace lookup resolves old and new symbolic targets without peeling tags, packed={packed}"
        );
    }
    Ok(())
}

#[test]
fn intermediate_directories_are_removed_on_rollback() -> TestResult {
    for explicit_rollback in [false, true] {
        let (dir, store) = empty_store()?;

        let transaction = store.transaction().prepare(
            [create_at("refs/heads/a/b/ref"), create_at("refs/heads/a/c/ref")],
            Fail::Immediately,
            Fail::Immediately,
        )?;

        assert!(
            dir.path().join("refs/heads/a/b").exists(),
            "lock files have been created in their place to avoid concurrent modification"
        );
        assert!(dir.path().join("refs/heads/a/c").exists());

        if explicit_rollback {
            transaction.rollback();
        } else {
            drop(transaction);
        }

        assert!(!dir.path().join("refs/heads").exists());
        assert!(
            dir.path().join("refs").is_dir(),
            "rollback preserves the refs root required for repository discovery"
        );
    }
    Ok(())
}

#[test]
fn rollback_preserves_resolved_reference_roots() -> TestResult {
    for (name, namespace, root) in [
        ("HEAD", None, ""),
        ("refs/heads/a/b/ref", None, "refs"),
        ("main-worktree/refs/bisect/bad", None, "refs"),
        ("worktrees/other/refs/bisect/bad", None, "worktrees/other/refs"),
        ("worktrees/other/HEAD", None, "worktrees/other"),
        ("worktrees/refs/HEAD", None, "worktrees/refs"),
        ("worktrees/refs/refs/bisect/bad", None, "worktrees/refs/refs"),
        ("HEAD", Some("foo/bar"), "refs"),
        ("refs/heads/a/b/ref", Some("foo/bar"), "refs"),
    ] {
        let (dir, mut store) = empty_store()?;
        store.namespace = namespace.map(gix_ref::namespace::expand).transpose()?;
        store
            .transaction()
            .prepare([create_at(name)], Fail::Immediately, Fail::Immediately)?
            .rollback();
        let root = dir.path().join(root);
        assert!(
            root.is_dir(),
            "{name} in {namespace:?}: the resolved root survives rollback"
        );
        assert_eq!(
            std::fs::read_dir(root)?.count(),
            0,
            "{name} in {namespace:?}: locks and empty descendants are removed"
        );
    }
    for name in ["refs/heads/a/b/ref", "refs/bisect/bad"] {
        let dir = gix_testtools::tempfile::TempDir::new()?;
        let git_dir = dir.path().join("worktree");
        let common_dir = dir.path().join("common");
        let store =
            gix_ref::file::Store::for_linked_worktree(git_dir.clone(), common_dir.clone(), crate::fixture_hash_kind());
        store
            .transaction()
            .prepare([create_at(name)], Fail::Immediately, Fail::Immediately)?
            .rollback();
        let root = if name.starts_with("refs/heads/") {
            common_dir
        } else {
            git_dir
        }
        .join("refs");
        assert!(
            root.is_dir(),
            "{name}: linked-worktree routing preserves the correct refs root"
        );
        assert_eq!(
            std::fs::read_dir(root)?.count(),
            0,
            "{name}: empty descendants are removed"
        );
    }
    Ok(())
}

#[test]
fn reference_with_equally_named_empty_or_non_empty_directory_already_in_place_can_potentially_recover() -> TestResult {
    #[cfg(not(windows))]
    let mut error_snapshots = Vec::new();
    for is_empty in &[true, false] {
        let (dir, store) = empty_store()?;
        let head_dir = dir.path().join("HEAD");
        std::fs::create_dir_all(head_dir.join("a").join("b").join("also-empty"))?;
        if !*is_empty {
            std::fs::write(head_dir.join("file.ext"), "".as_bytes())?;
        }

        let mut buf = TimeBuf::default();
        let edits = store
            .transaction()
            .prepare(
                Some(RefEdit::update(
                    "HEAD".try_into()?,
                    Target::Symbolic("refs/heads/main".try_into().unwrap()),
                    PreviousValue::MustNotExist,
                    "",
                )),
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut buf));
        if *is_empty {
            let edits = edits?;
            assert!(
                store.try_find_loose(edits[0].name.as_ref())?.is_some(),
                "HEAD was created despite a directory being in the way"
            );
        } else {
            let err = edits.expect_err("the directory is not empty");
            assert_eq!(
                err.metadata().next().expect("failed reference")["reference"],
                gix_error::MetadataValue::from(b"HEAD".as_slice())
            );
            #[cfg(not(windows))]
            error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
        }
    }
    #[cfg(not(windows))]
    insta::assert_debug_snapshot!(error_snapshots, "reference with equally named empty or non empty directory already in place can potentially recover", @r#"
    [
        Could not commit reference, reference="HEAD"
        
        Caused by:
            0: I/O error (Other)
            1: I/O error (Other)
            2: Directory not empty,
    ]
    "#);
    Ok(())
}

#[test]
fn reference_with_old_value_must_exist_when_creating_it() -> TestResult {
    let (_keep, store) = empty_store()?;

    let new_target = Target::Object(crate::fixture_hash_kind().null());
    let res = store.transaction().prepare(
        Some(RefEdit::update(
            "HEAD".try_into()?,
            new_target.clone(),
            PreviousValue::MustExist,
            "",
        )),
        Fail::Immediately,
        Fail::Immediately,
    );

    let err = res.expect_err("the previous reference must exist");
    insta::assert_debug_snapshot!(err, "reference with old value must exist when creating it", @r#"
    Could not prepare reference edit, reference="HEAD"

    Caused by:
        0: The reference to update must exist
    "#);
    assert!(err.is_not_found());
    assert_eq!(
        err.metadata().next().expect("failed edit")["reference"],
        gix_error::MetadataValue::from(b"HEAD".as_slice())
    );
    Ok(())
}

#[test]
fn target_mismatch_sources_retain_expected_and_actual_content_and_resolved_name() -> TestResult {
    for deref in [false, true] {
        for delete in [false, true] {
            for must_exist in [false, true] {
                let (_keep, store) = empty_store()?;
                let actual = Target::Object(crate::fixture_hash_kind().null());
                let referent = if deref { "refs/heads/main" } else { "HEAD" };
                // Deletion checks the symbolic parent as well as the referent, so let the parent check succeed.
                let expected = if deref && delete {
                    Target::Symbolic(referent.try_into()?)
                } else {
                    Target::Object(ObjectId::empty_blob(crate::fixture_hash_kind()))
                };
                if deref {
                    std::fs::write(store.git_dir().join("HEAD"), b"ref: refs/heads/main\n")?;
                    std::fs::create_dir_all(store.git_dir().join("refs/heads"))?;
                }
                std::fs::write(store.git_dir().join(referent), format!("{actual}\n"))?;
                let previous = if must_exist {
                    PreviousValue::MustExistAndMatch(expected.clone())
                } else {
                    PreviousValue::ExistingMustMatch(expected.clone())
                };
                let edit = if delete {
                    RefEdit::delete("HEAD".try_into()?, previous)
                } else {
                    RefEdit::update("HEAD".try_into()?, expected.clone(), previous, "")
                }
                .with_deref(deref);
                let err = store
                    .transaction()
                    .prepare([edit], Fail::Immediately, Fail::Immediately)
                    .expect_err("the locked reference has a different target");

                let sources = std::iter::successors(Some(&err as &dyn std::error::Error), |error| error.source())
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                assert!(
                    sources
                        .iter()
                        .any(|cause| cause.contains(&format!("Expected reference content {expected}"))),
                    "standard cause traversal retains the expected target: {sources:?}"
                );
                assert!(
                    sources
                        .iter()
                        .any(|cause| cause.contains(&format!("The reference {referent:?} changed to {actual}"))),
                    "standard cause traversal reaches the actual target: {sources:?}"
                );
                let details = err.metadata().next().expect("failed edit identifies its reference");
                assert_eq!(details["reference"], gix_error::MetadataValue::from(b"HEAD".as_slice()));
                assert_eq!(
                    details.get("referent"),
                    deref
                        .then(|| gix_error::MetadataValue::from(referent.as_bytes()))
                        .as_ref(),
                    "the resolved name is recorded only when it differs from the requested name"
                );
                let stale = err
                    .downcast_any_ref::<transaction::prepare::ReferenceOutOfDate>()
                    .expect("the actual target remains available for typed recovery");
                assert_eq!(stale.actual, actual, "typed recovery retains the locked target");
                assert!(
                    err.is_conflict() && !err.can_retry(),
                    "stale targets require reconciliation"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn reference_with_explicit_value_must_match_the_value_on_update() -> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.try_find_loose("HEAD")?.expect("head exists already");
    let target = head.target;

    let res = store.transaction().prepare(
        Some(RefEdit::update(
            "HEAD".try_into()?,
            Target::Object(crate::fixture_hash_kind().null()),
            PreviousValue::MustExistAndMatch(Target::Object(hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242"))),
            "",
        )),
        Fail::Immediately,
        Fail::Immediately,
    );
    let err = res.expect_err("the transaction constraint is violated");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[]), "retrying requires reconciling the current value", @r#"
    Could not prepare reference edit, reference="HEAD"

    Caused by:
        0: Expected reference content Oid(1)
        1: The reference "HEAD" changed to ref: refs/heads/main
    "#);
    let actual = err
        .downcast_any_ref::<transaction::prepare::ReferenceOutOfDate>()
        .expect("typed recovery signal");
    assert_eq!(actual.full_name, "HEAD");
    assert_eq!(actual.actual, target);
    assert!(
        err.is_conflict(),
        "the expected target must be refreshed and reconciled"
    );
    assert!(!err.can_retry(), "retrying requires reconciling the current value");
    Ok(())
}

#[test]
fn the_existing_must_match_constraint_allow_non_existing_references_to_be_created() -> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let expected = PreviousValue::ExistingMustMatch(Target::Object(ObjectId::empty_tree(crate::fixture_hash_kind())));
    let mut buf = TimeBuf::default();
    let edits = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                "refs/heads/new".try_into()?,
                Target::Object(crate::fixture_hash_kind().null()),
                expected.clone(),
                "",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut buf))?;

    assert_eq!(
        edits,
        vec![RefEdit::new(
            "refs/heads/new".try_into()?,
            Change::Update {
                log: LogChange::default(),
                new: Target::Object(crate::fixture_hash_kind().null()),
                expected,
            },
        )]
    );
    Ok(())
}

#[test]
fn the_existing_must_match_constraint_requires_existing_references_to_have_the_given_value_to_cause_failure_on_mismatch()
-> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.try_find_loose("HEAD")?.expect("head exists already");
    let target = head.target;

    let res = store.transaction().prepare(
        Some(RefEdit::update(
            "HEAD".try_into()?,
            Target::Object(crate::fixture_hash_kind().null()),
            PreviousValue::ExistingMustMatch(Target::Object(hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242"))),
            "",
        )),
        Fail::Immediately,
        Fail::Immediately,
    );
    let err = res.expect_err("the transaction constraint is violated");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[]), "retrying requires reconciling the current value", @r#"
    Could not prepare reference edit, reference="HEAD"

    Caused by:
        0: Expected reference content Oid(1)
        1: The reference "HEAD" changed to ref: refs/heads/main
    "#);
    let actual = err
        .downcast_any_ref::<transaction::prepare::ReferenceOutOfDate>()
        .expect("typed recovery signal");
    assert_eq!(actual.full_name, "HEAD");
    assert_eq!(actual.actual, target);
    assert!(
        err.is_conflict(),
        "the existing target must be refreshed and reconciled"
    );
    assert!(!err.can_retry(), "retrying requires reconciling the current value");
    Ok(())
}

#[test]
fn reference_with_must_not_exist_constraint_cannot_be_created_if_it_exists_already() -> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.try_find_loose("HEAD")?.expect("head exists already");
    let target = head.target;

    let res = store
        .transaction()
        .prepare(Some(create_at("HEAD")), Fail::Immediately, Fail::Immediately);
    let err = res.expect_err("the transaction constraint is violated");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[]), "retrying requires reconciling the current value", @r#"
    Could not prepare reference edit, reference="HEAD"

    Caused by:
        0: Expected the reference not to exist when writing Oid(1)
        1: The reference "HEAD" already exists with content ref: refs/heads/main
    "#);
    let actual = err
        .downcast_any_ref::<transaction::prepare::MustNotExist>()
        .expect("typed recovery signal");
    assert_eq!(actual.full_name, "HEAD");
    assert_eq!(actual.actual, target);
    assert!(
        err.is_conflict(),
        "creation must be reconciled with the existing reference"
    );
    assert!(!err.can_retry(), "retrying requires reconciling the current value");
    Ok(())
}

#[test]
fn namespaced_packed_updates_and_deletions_enforce_previous_values() -> TestResult {
    for delete in [false, true] {
        let (_keep, mut store) = store_writable("make_namespaced_packed_ref_repository.sh")?;
        let default_main = store.find("refs/heads/main")?;
        store.namespace = gix_ref::namespace::expand("foo")?.into();
        let name = "refs/remotes/origin/main";
        let previous = store.find(name)?.target;
        let new_target = Target::Object(ObjectId::empty_tree(crate::fixture_hash_kind()));
        let edit = |expected| -> TestResult<RefEdit> {
            Ok(if delete {
                RefEdit::delete(name.try_into()?, expected)
            } else {
                RefEdit::update(name.try_into()?, new_target.clone(), expected, "namespaced update")
            })
        };
        let stale = store.transaction().prepare(
            [edit(PreviousValue::MustExistAndMatch(new_target.clone()))?],
            Fail::Immediately,
            Fail::Immediately,
        );
        assert!(
            stale.is_err(),
            "packed namespaced references enforce stale-value checks"
        );
        drop(stale);

        let requested = edit(PreviousValue::MustExistAndMatch(previous))?;
        let actual = store
            .transaction()
            .prepare([requested.clone()], Fail::Immediately, Fail::Immediately)?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;
        assert_eq!(
            actual,
            [requested],
            "transaction results retain logical reference names"
        );
        if delete {
            assert!(store.try_find(name)?.is_none(), "the packed reference was deleted");
        } else {
            assert_eq!(store.find(name)?.target, new_target);
        }
        store.namespace = None;
        assert_eq!(store.find("refs/heads/main")?, default_main);
        assert!(store.try_find(name)?.is_none(), "the default namespace is untouched");
    }
    Ok(())
}

#[test]
fn namespaced_updates_or_deletions_are_transparent_and_not_observable() -> TestResult {
    let (_keep, mut store) = empty_store()?;
    store.namespace = gix_ref::namespace::expand("foo")?.into();
    let actual = vec![
        delete_at("refs/for/deletion"),
        create_symbolic_at("HEAD", "refs/heads/hello"),
    ];
    let edits = store
        .transaction()
        .prepare(actual.clone(), Fail::Immediately, Fail::Immediately)?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(edits, actual);
    Ok(())
}

#[test]
fn reference_with_must_exist_constraint_must_exist_already_with_any_value() -> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.try_find_loose("HEAD")?.expect("head exists already");
    let target = head.target;
    let previous_reflog_count = reflog_lines(&store, "HEAD")?.len();

    let new_target = Target::Object(ObjectId::empty_tree(crate::fixture_hash_kind()));
    let edits = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                "HEAD".try_into()?,
                new_target.clone(),
                PreviousValue::MustExist,
                "",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(
        edits,
        vec![RefEdit::update(
            "HEAD".try_into()?,
            new_target,
            PreviousValue::MustExistAndMatch(target),
            "",
        )]
    );

    assert_eq!(
        reflog_lines(&store, "HEAD")?.len(),
        previous_reflog_count + 1,
        "a new reflog is added"
    );
    Ok(())
}

#[test]
fn reference_with_must_not_exist_constraint_may_exist_already_if_the_new_value_matches_the_existing_one() -> Result {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.try_find_loose("HEAD")?.expect("head exists already");
    let target = head.target;
    let previous_reflog_count = reflog_lines(&store, "HEAD")?.len();

    let edits = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                "HEAD".try_into()?,
                target.clone(),
                PreviousValue::MustNotExist,
                "",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(
        edits,
        vec![RefEdit::update(
            "HEAD".try_into()?,
            target.clone(),
            PreviousValue::MustExistAndMatch(target),
            "",
        )]
    );

    assert_eq!(
        reflog_lines(&store, "HEAD")?.len(),
        previous_reflog_count,
        "no new reflog is actually added"
    );
    Ok(())
}

#[test]
fn cancellation_after_preparation_leaves_no_change() -> TestResult {
    let (dir, store) = empty_store()?;

    let tx = store.transaction();
    assert_eq!(tx.edits().count(), 0, "unprepared transactions have no edits");

    assert_eq!(
        std::fs::read_dir(dir.path())?.count(),
        0,
        "nothing happens before preparation"
    );

    let tx = tx.prepare(
        Some(create_symbolic_at("HEAD", "refs/heads/main")),
        Fail::Immediately,
        Fail::Immediately,
    )?;
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1, "the lock file was created");
    assert_eq!(
        tx.edits().cloned().collect::<Vec<_>>(),
        vec![create_symbolic_at("HEAD", "refs/heads/main")]
    );

    drop(tx);
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 0, "everything vanished");
    Ok(())
}

#[test]
fn symbolic_reference_preserves_target_bytes() -> TestResult {
    let referent = b"refs/remotes/team/\xff/main".as_bstr();
    let referent_id = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
    for with_packed_target in [false, true] {
        let (_keep, store) = empty_store()?;
        if with_packed_target {
            let mut packed = format!("{referent_id} ").into_bytes();
            packed.extend_from_slice(referent);
            packed.push(b'\n');
            std::fs::write(store.git_dir().join("packed-refs"), packed)?;
        }
        store
            .transaction()
            .prepare(
                [RefEdit::update(
                    "HEAD".try_into()?,
                    Target::Symbolic(referent.try_into()?),
                    PreviousValue::MustNotExist,
                    "",
                )],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;
        assert_eq!(
            std::fs::read(store.git_dir().join("HEAD"))?,
            b"ref: refs/remotes/team/\xff/main\n",
            "the loose symbolic reference stores the exact target bytes"
        );
        if with_packed_target {
            assert_eq!(
                reflog_lines(&store, "HEAD")?,
                [log_line(referent_id.kind().null(), referent_id, "")],
                "the reflog resolves the byte name through packed-refs"
            );
        }
    }
    Ok(())
}

#[test]
fn new_symbolic_head_logs_the_packed_branch_without_updating_it() -> TestResult {
    let (_keep, mut store) = store_writable("make_packed_ref_repository.sh")?;
    let branch = "refs/heads/main";
    let commit_id = store.find(branch)?.target.try_id().expect("direct branch").to_owned();
    let git_dir = store.git_dir().join("worktrees/linked");
    std::fs::create_dir_all(&git_dir)?;
    store.namespace = Some(gix_ref::namespace::expand("other")?);
    store.sync_method = Some(gix_fs::FsyncMethod::default());
    let linked = store.to_linked_worktree(git_dir);
    assert!(linked.namespace.is_none(), "worktree HEAD is never namespaced");
    assert_eq!(
        linked.sync_method, store.sync_method,
        "reference writes inherit the sync policy"
    );
    linked
        .transaction()
        .prepare(
            [create_symbolic_at("HEAD", branch)],
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(
        reflog_lines(&linked, "HEAD")?,
        [log_line(commit_id.kind().null(), commit_id, "")],
        "only the private HEAD is initialized, from null to the shared branch tip"
    );
    assert!(linked.try_find_loose(branch)?.is_none(), "the branch stays packed");
    Ok(())
}

#[test]
fn symbolic_head_transitions_match_git() -> TestResult {
    let (dir, store) = store_writable("make_symref_reflog.sh")?;
    let old = store.find("refs/heads/old")?.target;
    for (message, target) in [
        ("switch", Target::Symbolic("refs/heads/alias".try_into()?)),
        ("detach", old),
        ("attach", Target::Symbolic("refs/heads/old".try_into()?)),
        ("advance", Target::Symbolic("refs/heads/peer".try_into()?)),
        ("same-tip", Target::Symbolic("refs/heads/main".try_into()?)),
        ("unborn", Target::Symbolic("refs/heads/missing".try_into()?)),
        ("restore", Target::Symbolic("refs/heads/main".try_into()?)),
    ] {
        let edit = RefEdit::update("HEAD".try_into()?, target, PreviousValue::Any, message);
        store
            .transaction()
            .prepare([edit], Fail::Immediately, Fail::Immediately)?
            .commit(committer().to_ref(&mut TimeBuf::default()))?;
    }
    let expected = std::fs::read(dir.path().join("expected-head-log"))?;
    let expected = expected
        .lines()
        .map(|bytes| {
            let line = gix_ref::file::log::LineRef::from_bytes(bytes)?;
            Ok(log_line(line.previous_oid(), line.new_oid(), line.message))
        })
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(
        reflog_lines(&store, "HEAD")?,
        expected,
        "old and new IDs and messages match Git"
    );
    Ok(())
}

#[test]
fn symbolic_head_observes_the_old_target_at_prepare_and_the_new_one_at_commit() -> TestResult {
    let (_keep, store) = store_writable("make_symref_reflog.sh")?;
    let main = store.find("refs/heads/main")?;
    let old = store.find("refs/heads/old")?;
    let main_id = main.target.try_id().expect("direct branch").to_owned();
    let switch = RefEdit::update("HEAD".try_into()?, old.name.clone(), PreviousValue::Any, "switch");
    let prepared = store
        .transaction()
        .prepare([switch], Fail::Immediately, Fail::Immediately)?;

    // The HEAD lock doesn't prevent independent updates to either branch.
    store
        .transaction()
        .prepare(
            [
                RefEdit::update(main.name, old.target, PreviousValue::MustExist, "move"),
                RefEdit::update(old.name, main.target, PreviousValue::MustExist, "move"),
            ],
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;
    prepared.commit(committer().to_ref(&mut TimeBuf::default()))?;
    assert_eq!(
        reflog_lines(&store, "HEAD")?,
        [log_line(main_id, main_id, "switch")],
        "the original main tip and the updated old tip are the same commit"
    );
    Ok(())
}

#[test]
fn symbolic_reflogs_neither_expand_target_names_nor_substitute_the_expected_value() -> TestResult {
    let (_keep, store) = empty_store()?;
    store
        .transaction()
        .prepare(
            [create_at("refs/heads/ORIG_HEAD")],
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;
    assert_eq!(
        store.find("ORIG_HEAD")?.name.as_bstr(),
        "refs/heads/ORIG_HEAD",
        "partial lookup finds the branch"
    );

    let alias = "refs/heads/alias";
    let edit = RefEdit::update(
        alias.try_into()?,
        Target::Symbolic("ORIG_HEAD".try_into()?),
        PreviousValue::ExistingMustMatch(Target::Object(ObjectId::empty_tree(crate::fixture_hash_kind()))),
        "dangling",
    );
    for edit in [edit, create_symbolic_at("HEAD", alias)] {
        let name = edit.name.clone();
        store
            .transaction()
            .prepare([edit], Fail::Immediately, Fail::Immediately)?
            .commit(None)?;
        let reference = store.find_loose(&name)?;
        assert_eq!(reference.kind(), gix_ref::Kind::Symbolic);
        assert!(!reference.log_exists(&store)?, "neither hop resolves to an object");
    }
    Ok(())
}

#[test]
fn windows_device_name_is_illegal_with_enabled_windows_protections() -> TestResult {
    let mut error_snapshots = Vec::new();
    let (_keep, mut store) = empty_store()?;
    store.prohibit_windows_device_names = true;
    let log_ignored = LogChange {
        mode: RefLog::AndReference,
        force_create_reflog: false,
        message: "ignored".into(),
    };

    let new = Target::Object(hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242"));
    for invalid_name in ["refs/heads/CON", "refs/CON/still-invalid"] {
        let err = store
            .transaction()
            .prepare(
                Some(RefEdit::update_with_log(
                    invalid_name.try_into()?,
                    new.clone(),
                    PreviousValue::Any,
                    log_ignored.clone(),
                )),
                Fail::Immediately,
                Fail::Immediately,
            )
            .unwrap_err();
        error_snapshots.push(gix_testtools::redact_debug_snapshot(&(err), &[]));
    }

    #[cfg(not(windows))]
    {
        store.prohibit_windows_device_names = false;
        let _prepared_transaction = store.transaction().prepare(
            Some(RefEdit::new(
                "refs/heads/CON".try_into()?,
                Change::Update {
                    log: log_ignored.clone(),
                    new,
                    expected: PreviousValue::Any,
                },
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?;
    }

    insta::assert_debug_snapshot!(error_snapshots, "windows device name is illegal with enabled windows protections", @r#"
    [
        Could not prepare reference edit, reference="refs/heads/CON"
        
        Caused by:
            0: Invalid reference filename
            1: I/O error (Other)
            2: Illegal use of reserved Windows device name in "refs/heads/CON",
        Could not prepare reference edit, reference="refs/CON/still-invalid"
        
        Caused by:
            0: Invalid reference filename
            1: I/O error (Other)
            2: Illegal use of reserved Windows device name in "refs/CON/still-invalid",
    ]
    "#);
    Ok(())
}

/// Regression test for the ordering of validation vs. lock acquisition.
///
/// On Windows, the lock path `refs/heads/CON.lock` is itself a reserved device
/// name, so acquiring it would fail (or accidentally open the device) before
/// the configured device-name validation could run. We can't observe that on
/// non-Windows directly, but we can demonstrate the ordering by pre-creating
/// the would-be lock file: if device-name validation runs first we still get
/// the validation error; if lock acquisition runs first we'd get
/// `LockAcquire(PermanentlyLocked)` instead.
#[cfg(not(windows))]
#[test]
fn windows_device_name_check_runs_before_lock_acquisition() -> TestResult {
    let (keep, mut store) = empty_store()?;
    store.prohibit_windows_device_names = true;

    let refs_heads = keep.path().join("refs").join("heads");
    std::fs::create_dir_all(&refs_heads)?;
    std::fs::write(refs_heads.join("CON.lock"), b"")?;

    let err = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                "refs/heads/CON".try_into()?,
                Target::Object(hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242")),
                PreviousValue::Any,
                "ignored",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )
        .unwrap_err();

    insta::assert_debug_snapshot!(err.downcast_any_ref::<std::io::Error>()
            .expect("original I/O failure"), "device-name validation must short-circuit before lock acquisition; otherwise the \
         pre-existing lock file would surface as `LockAcquire(PermanentlyLocked)`", @r#"
    Custom {
        kind: Other,
        error: "Illegal use of reserved Windows device name in \"refs/heads/CON\"",
    }
    "#);
    Ok(())
}

#[test]
fn lock_failure_on_symbolic_referent_is_reported_for_the_symbolic_ref() -> TestResult {
    let (keep, store) = empty_store()?;
    std::fs::write(keep.path().join("HEAD"), b"ref: refs/heads/main\n")?;
    std::fs::create_dir_all(keep.path().join("refs/heads"))?;
    std::fs::write(keep.path().join("refs/heads/main.lock"), b"")?;

    let err = store
        .transaction()
        .prepare(
            Some(
                RefEdit::update(
                    "HEAD".try_into()?,
                    Target::Object(hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242")),
                    PreviousValue::Any,
                    "",
                )
                .with_deref(true),
            ),
            Fail::Immediately,
            Fail::Immediately,
        )
        .unwrap_err();
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(store.git_dir()).to_string_lossy(), "<git-dir>")]), "the original lock failure is classifiable", @r#"
    Could not prepare reference edit, reference="HEAD", referent="refs/heads/main"

    Caused by:
        0: The lock for resource "<git-dir>/refs/heads/main" could not be obtained immediately after 1 attempt(s). The lockfile at "<git-dir>/refs/heads/main.lock" might need manual deletion.
        1: I/O error (AlreadyExists)
        2: AlreadyExists at path "<git-dir>/refs/heads/main.lock"
    "#);

    assert!(err.can_retry(), "the original lock failure is classifiable");
    let details = err.metadata().next().expect("failed edit");
    assert_eq!(
        details["reference"],
        gix_error::MetadataValue::from(b"HEAD".as_slice()),
        "the failed edit identifies the symbolic reference requested by the caller"
    );
    assert_eq!(
        details["referent"],
        gix_error::MetadataValue::from(b"refs/heads/main".as_slice()),
        "the actual locked referent is retained as well"
    );
    Ok(())
}

#[test]
fn symbolic_head_missing_referent_then_update_referent() -> TestResult {
    for reflog_writemode in &[WriteReflog::Normal, WriteReflog::Disable, WriteReflog::Always] {
        let (_keep, mut store) = empty_store()?;
        store.write_reflog = *reflog_writemode;
        let referent = "refs/heads/alt-main";
        assert!(
            store.try_find_loose(referent)?.is_none(),
            "the reference does not exist"
        );
        let log_ignored = LogChange {
            mode: RefLog::AndReference,
            force_create_reflog: false,
            message: "ignored".into(),
        };
        let new_head_value = Target::Symbolic(referent.try_into().unwrap());
        let mut buf = TimeBuf::default();
        let edits = store
            .transaction()
            .prepare(
                Some(RefEdit::update_with_log(
                    "HEAD".try_into()?,
                    new_head_value.clone(),
                    PreviousValue::MustNotExist,
                    log_ignored.clone(),
                )),
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut buf))?;
        assert_eq!(
            edits,
            vec![RefEdit::update_with_log(
                "HEAD".try_into()?,
                new_head_value.clone(),
                PreviousValue::MustNotExist,
                log_ignored.clone(),
            )],
            "no split was performed"
        );

        let head = store.find_loose(&edits[0].name)?;
        assert_eq!(head, "HEAD");
        assert_eq!(head.kind(), gix_ref::Kind::Symbolic);
        assert_eq!(
            std::fs::read_to_string(store.git_dir().join("HEAD"))?,
            "ref: refs/heads/alt-main\n",
            "note the newline - symbolic refs really want a newline just like git does it, otherwise some tools may break"
        );
        assert_eq!(
            head.target.to_ref().try_name().map(gix_ref::FullNameRef::as_bstr),
            Some(referent.as_bytes().as_bstr())
        );
        assert!(!head.log_exists(&store)?, "an unborn symbolic ref has no object to log");
        assert!(store.try_find_loose(referent)?.is_none(), "referent wasn't created");

        let new_oid = hex_to_id("28ce6a8b26aa170e1de65536fe8abe1832bd3242");
        let new = Target::Object(new_oid);
        let log = LogChange {
            message: "an actual change".into(),
            mode: RefLog::AndReference,
            force_create_reflog: false,
        };
        let edits = store
            .transaction()
            .prepare(
                Some(
                    RefEdit::update_with_log("HEAD".try_into()?, new.clone(), PreviousValue::Any, log.clone())
                        .with_deref(true),
                ),
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(committer().to_ref(&mut buf))?;

        assert_eq!(
            edits,
            vec![
                RefEdit::update_with_log(
                    "HEAD".try_into()?,
                    new.clone(),
                    PreviousValue::MustExistAndMatch(new_head_value.clone()),
                    {
                        let mut l = log.clone();
                        l.mode = RefLog::Only;
                        l
                    },
                ),
                // There is no previous value, so we can't put `MustExistAndMatch` here.
                RefEdit::update_with_log(referent.try_into()?, new.clone(), PreviousValue::Any, log)
            ]
        );

        let head = store.find_loose("HEAD")?;
        assert_eq!(
            head.kind(),
            gix_ref::Kind::Symbolic,
            "head is still symbolic, not detached"
        );
        assert_eq!(
            head.target.to_ref().try_name().map(gix_ref::FullNameRef::as_bstr),
            Some(referent.as_bytes().as_bstr()),
            "it still points to the referent"
        );

        let referent_ref = store.find_loose(referent)?;
        assert_eq!(referent_ref.kind(), gix_ref::Kind::Object, "referent is a peeled ref");
        assert_eq!(
            referent_ref.target.to_ref().try_id(),
            Some(new_oid.as_ref()),
            "referent points to desired hash"
        );

        let mut buf = Vec::new();
        for ref_name in &["HEAD", referent] {
            match reflog_writemode {
                WriteReflog::Normal | WriteReflog::Always => {
                    let expected_line = log_line(crate::fixture_hash_kind().null(), new_oid, "an actual change");
                    assert_eq!(reflog_lines(&store, ref_name)?, vec![expected_line]);
                }
                WriteReflog::Disable => {
                    assert!(
                        store.reflog_iter(*ref_name, &mut buf)?.is_none(),
                        "nothing is ever written if its disabled"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
/// Writing a peeled ref to which head points to doesn't update HEAD on the fly even though that might be what's would
/// be needed to keep the reflog consistent
fn write_reference_to_which_head_points_to_does_not_update_heads_reflog_even_though_it_should() -> TestResult {
    let (_keep, store) = store_writable("make_repo_for_reflog.sh")?;
    let head = store.find_loose("HEAD")?;
    let referent = head.target.to_ref().try_name().expect("symbolic ref").to_owned();
    let previous_head_reflog = reflog_lines(&store, "HEAD")?;

    let new_id = hex_to_id("01dd4e2a978a9f5bd773dae6da7aa4a5ac1cdbbc");
    let edits = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                referent.as_bstr().try_into()?,
                Target::Object(new_id),
                PreviousValue::MustExist,
                "",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(edits.len(), 1, "HEAD wasn't update");
    assert_eq!(
        edits,
        vec![RefEdit::update(
            referent.as_bstr().try_into()?,
            Target::Object(new_id),
            PreviousValue::MustExistAndMatch(Target::Object(hex_to_id("02a7a22d90d7c02fb494ed25551850b868e634f0"))),
            "",
        )]
    );
    assert_eq!(
        reflog_lines(&store, "HEAD")?,
        previous_head_reflog,
        "nothing changed in the heads reflog"
    );

    let expected_line = log_line(hex_to_id("02a7a22d90d7c02fb494ed25551850b868e634f0"), new_id, "");
    assert_eq!(
        reflog_lines(&store, &referent.to_string())?
            .last()
            .expect("at least one line"),
        &expected_line,
        "referent line matches the expected one"
    );
    Ok(())
}

#[test]
fn packed_refs_are_looked_up_when_checking_existing_values() -> TestResult {
    let (_keep, store) = store_writable("make_packed_ref_repository.sh")?;
    assert!(
        store.try_find_loose("main")?.is_none(),
        "no loose main available, it's packed"
    );
    let new_id = hex_to_id("0000000000000000000000000000000000000001");
    let old_id = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    let edits = store
        .transaction()
        .prepare(
            Some(RefEdit::update(
                "refs/heads/main".try_into()?,
                Target::Object(new_id),
                PreviousValue::MustExistAndMatch(Target::Object(old_id)),
                "for pack",
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(edits.len(), 1, "only one edit was performed in the loose refs store");

    let packed = store.open_packed_buffer().unwrap().expect("packed refs is available");
    assert_eq!(
        packed.find("main")?.target(),
        old_id,
        "packed refs aren't rewritten, the change goes into the loose ref instead which shadows packed refs of same name"
    );
    assert_eq!(
        store.find_loose("main")?.target.try_id(),
        Some(new_id.as_ref()),
        "the new id was written to the loose ref"
    );
    assert_eq!(
        std::fs::read_to_string(store.common_dir_resolved().join("refs/heads/main"))?,
        format!("{}\n", new_id.to_hex()),
        "the loose ref is stored on disk as the full OID followed by a newline"
    );
    Ok(())
}

#[test]
fn packed_refs_creation_with_tag_loop_are_not_handled_and_cannot_exist_due_to_object_hashes() {
    // Tag loops cannot exist as you cannot create them thanks to hashing.
}

#[test]
fn packing_the_last_loose_reference_preserves_refs_directory_like_git() -> TestResult {
    for (case, name) in [("flat", "refs/topic"), ("nested", "refs/heads/a/b/topic")] {
        let fixture = crate::scripted_fixture_writable("keep_refs_directory.sh")?;
        let git_dir = fixture.path().join(format!("pack-{case}/.git"));
        let expected_git_dir = fixture.path().join(format!("git-pack-{case}/.git"));
        assert!(
            expected_git_dir.join("refs").is_dir(),
            "{case}: Git preserves the refs root"
        );
        let mut store = gix_ref::file::Store::at(git_dir.clone(), crate::fixture_hash_kind());
        store.write_reflog = WriteReflog::Disable;
        let reference = store.find(name)?;
        store
            .transaction()
            .packed_refs(PackedRefs::DeletionsAndNonSymbolicUpdatesRemoveLooseSourceReference(
                Box::new(crate::file::odb_at(git_dir.join("objects"))?),
            ))
            .prepare(
                [RefEdit::update(
                    reference.name,
                    reference.target,
                    PreviousValue::MustExist,
                    "",
                )],
                Fail::Immediately,
                Fail::Immediately,
            )?
            .commit(None)?;
        assert!(
            store.try_find_loose(name)?.is_none(),
            "{case}: the loose source was pruned"
        );
        assert_eq!(
            std::fs::read(store.packed_refs_path())?,
            std::fs::read(expected_git_dir.join("packed-refs"))?,
            "{case}: packed references agree with Git"
        );
        assert!(
            git_dir.join("refs").is_dir(),
            "{case}: packing must preserve the refs root"
        );
        assert_eq!(
            std::fs::read_dir(git_dir.join("refs"))?.count(),
            0,
            "{case}: no reference, lock, or empty descendant directories remain"
        );
        gix_discover::is_git(&git_dir)?;
    }
    Ok(())
}

#[test]
fn packed_refs_creation_with_packed_refs_mode_prune_removes_original_loose_refs() -> TestResult {
    let (_keep, store) = store_writable("make_ref_repository.sh")?;
    assert!(
        store.open_packed_buffer()?.is_none(),
        "there should be no packed refs to start out with"
    );
    let main_log = reflog_lines(&store, "refs/heads/main")?;
    let odb = crate::file::odb_at(store.git_dir().join("objects"))?;
    let edits = store
        .transaction()
        .packed_refs(PackedRefs::DeletionsAndNonSymbolicUpdatesRemoveLooseSourceReference(
            Box::new(odb),
        ))
        .prepare(
            store
                .loose_iter()?
                .filter_map(|r| r.ok().filter(|r| r.kind() == gix_ref::Kind::Object))
                .map(|r| RefEdit::update(r.name, r.target.clone(), PreviousValue::MustExistAndMatch(r.target), "")),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(
        reflog_lines(&store, "refs/heads/main")?,
        main_log,
        "pruning an unchanged loose ref does not log an update"
    );
    assert_eq!(
        edits.len(),
        11,
        "there are a certain amount of loose refs that are packed"
    );

    assert!(
        store
            .loose_iter()?
            .filter_map(std::result::Result::ok)
            .all(|r| r.kind() == gix_ref::Kind::Symbolic),
        "only symbolic refs are left"
    );

    let other_store = store_with_packed_refs()?;
    let expected_pack_data: BString = std::fs::read(other_store.packed_refs_path())?.into();
    let actual_packed_data: BString = std::fs::read(store.packed_refs_path())?.into();
    assert_eq!(
        actual_packed_data, expected_pack_data,
        "both gitoxide and git must agree on the packed refs file perfectly"
    );
    Ok(())
}

#[test]
fn packed_refs_creation_with_packed_refs_mode_leave_keeps_original_loose_refs() -> TestResult {
    let (_keep, store) = store_writable("make_packed_ref_repository_for_overlay.sh")?;
    let branch = store.find("newer-as-loose")?;
    let packed = store.open_packed_buffer()?.expect("packed-refs");
    assert_ne!(
        packed.find("newer-as-loose")?.target(),
        branch.target.try_id().expect("peeled"),
        "the packed ref is outdated"
    );
    let previous_reflog_entries = branch.log_iter(&store).all()?.expect("log").count();
    let previous_packed_refs = packed.iter()?.filter_map(std::result::Result::ok).count();

    let edits = store
        .loose_iter()?
        .map(|r| r.expect("valid ref"))
        .map(|r| RefEdit::update(r.name, r.target.clone(), PreviousValue::MustExistAndMatch(r.target), ""));

    let edits = store
        .transaction()
        .packed_refs(PackedRefs::DeletionsAndNonSymbolicUpdates(Box::new(EmptyCommit)))
        .prepare(edits, Fail::Immediately, Fail::Immediately)?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;
    assert_eq!(
        edits.len(),
        2,
        "it claims to have performed all desired operations, even though some don't make it into the pack as 'side-car'"
    );

    assert_eq!(
        store.loose_iter()?.filter_map(std::result::Result::ok).count(),
        edits.len(),
        "the amount of loose refs didn't change and having symbolic ones isn't a problem"
    );
    assert_eq!(
        branch.log_iter(&store).all()?.expect("log").count(),
        previous_reflog_entries,
        "reflog isn't adjusted as there is no change"
    );

    let packed = store.open_packed_buffer()?.expect("packed-refs");
    assert_eq!(
        packed.iter()?.filter_map(std::result::Result::ok).count(),
        previous_packed_refs,
        "the amount of packed refs doesn't change"
    );
    assert_eq!(
        packed.find("newer-as-loose")?.target(),
        store.find("newer-as-loose")?.target.into_id(),
        "the packed ref is now up to date and the loose ref definitely still exists"
    );
    Ok(())
}

#[test]
fn packed_refs_deletion_in_deletions_and_updates_mode() -> TestResult {
    let (_keep, store) = store_writable("make_packed_ref_repository.sh")?;
    assert!(
        store.try_find_loose("refs/heads/d1")?.is_none(),
        "no loose d1 available, it's packed"
    );
    let odb = crate::file::odb_at(store.git_dir().join("objects"))?;
    let old_id = hex_to_id("134385f6d781b7e97062102c6a483440bfda2a03");
    let edits = store
        .transaction()
        .packed_refs(PackedRefs::DeletionsAndNonSymbolicUpdates(Box::new(odb)))
        .prepare(
            Some(RefEdit::delete(
                "refs/heads/d1".try_into()?,
                PreviousValue::MustExistAndMatch(Target::Object(old_id)),
            )),
            Fail::Immediately,
            Fail::Immediately,
        )?
        .commit(committer().to_ref(&mut TimeBuf::default()))?;

    assert_eq!(edits.len(), 1, "only one edit was performed in the packed refs store");

    let packed = store.open_packed_buffer().unwrap().expect("packed refs is available");
    assert!(
        packed.try_find("refs/heads/d1")?.is_none(),
        "d1 should be removed from packed refs"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn filesystem_symbolic_references_update_like_git() -> TestResult {
    for name in ["HEAD", "ORIG_HEAD"] {
        for deref in [false, true] {
            let mut results = Vec::new();
            for use_git in [true, false] {
                let tmp = gix_testtools::scripted_fixture_writable_with_args(
                    "make_filesystem_symrefs.sh",
                    None::<String>,
                    gix_testtools::Creation::Execute,
                )?;
                let store = gix_ref::file::Store::at(tmp.path().join(".git"), crate::fixture_hash_kind());
                let desired = if name == "HEAD" { "first" } else { "main" };
                let new_id = store.find(desired)?.target.into_id();
                if use_git {
                    let mut command = gix_testtools::git_command(tmp.path());
                    command.arg("update-ref");
                    if !deref {
                        command.arg("--no-deref");
                    }
                    let output = command
                        .args(["-m", "update symlink", name, &new_id.to_string()])
                        .output()?;
                    assert!(output.status.success(), "Git accepts the update: {output:?}");
                } else {
                    store
                        .transaction()
                        .prepare(
                            [
                                RefEdit::update(name.try_into()?, new_id, PreviousValue::Any, "update symlink")
                                    .with_deref(deref),
                            ],
                            Fail::Immediately,
                            Fail::Immediately,
                        )?
                        .commit(committer().to_ref(&mut TimeBuf::default()))?;
                }
                let path = store.git_dir().join(name);
                assert_eq!(
                    path.is_symlink(),
                    deref,
                    "Git={use_git}: only a direct replacement removes the {name} symlink"
                );
                results.push((
                    store.find(name)?.target,
                    store.find("main")?.target,
                    store.find("first")?.target,
                ));
            }
            assert_eq!(
                results[0], results[1],
                "{name}, deref={deref}: reference updates agree with Git"
            );
        }
    }
    Ok(())
}
