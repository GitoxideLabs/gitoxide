use gix_ref::bstr;
use gix_testtools::{Result, TestResult};

#[cfg(all(feature = "notify", target_os = "macos"))]
#[test]
fn linked_worktree_removal_notifies_through_shared_metadata() -> TestResult {
    use std::time::{Duration, Instant};

    let (repo, _fixture) = crate::basic_rw_repo()?;
    let destinations = gix_testtools::tempfile::tempdir()?;
    let linked = destinations.path().join("linked");
    let main = repo.workdir().expect("the fixture has a main worktree");
    let output = gix_testtools::git_command(main)
        .args(["worktree", "add", "--detach"])
        .arg(&linked)
        .output()?;
    assert!(
        output.status.success(),
        "the disposable linked worktree is created: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut monitor = repo.monitor(gix::notify::Options {
        worktree_coverage: None,
        ..Default::default()
    })?;
    let opener = || gix::open_opts(main, crate::restricted());
    for _ in 0..2 {
        let outcome = monitor.service(Instant::now(), opener);
        assert!(outcome.errors.is_empty(), "startup succeeds: {:?}", outcome.errors);
    }
    // The removed worktree lies outside the watched roots; its shared metadata must report it.
    let output = gix_testtools::git_command(main)
        .args(["worktree", "remove"])
        .arg(&linked)
        .output()?;
    assert!(
        output.status.success(),
        "Git removes the linked worktree: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut references, mut layout, mut removed) = (false, false, 0);
    loop {
        let outcome = monitor.service(Instant::now(), opener);
        assert!(
            outcome.errors.is_empty(),
            "event-driven reconciliation succeeds: {:?}",
            outcome.errors
        );
        references |= outcome.changes.references;
        layout |= outcome.changes.layout;
        removed += outcome.statistics.removed;
        if references && layout && removed != 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "shared administrative events must invalidate references/layout and remove obsolete subscriptions"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!linked.exists(), "Git also removed the working directory");
    Ok(())
}

#[test]
fn checked_out_branches_includes_main_and_symbolic_referents() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_indirect_head_repos.sh")?;
    for state in ["committed", "packed", "empty", "staged"] {
        let occupied_path = fixture.join(state);
        let mut callers = vec![occupied_path.clone()];
        if matches!(state, "committed" | "packed") {
            callers.push(fixture.join(format!("linked-{state}")));
        }
        for caller in callers {
            let repo = gix::open_opts(caller, crate::restricted())?;
            let branches = repo.checked_out_branches()?;
            for name in ["main", "alias", "topic"] {
                let name = gix::refs::FullName::try_from(format!("refs/heads/{name}"))?;
                let paths = branches.get(&name).expect("every symbolic referent is reserved");
                assert_eq!(paths.len(), 1, "each occupied worktree is reported once");
                assert_eq!(
                    paths[0].canonicalize()?,
                    occupied_path.canonicalize()?,
                    "main and linked callers identify the same occupied worktree, even with an unborn HEAD"
                );
            }
        }
    }
    let repo = gix::open_opts(fixture.join("malformed"), crate::restricted())?;
    assert!(
        repo.checked_out_branches().is_err(),
        "an unreadable symbolic referent cannot be ignored when protecting branches"
    );
    Ok(())
}

#[test]
fn checked_out_branches_reserves_rebase_update_refs() -> TestResult {
    for occupied in ["main", "linked"] {
        let Some(fixture) = gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
            "make_worktree_reserved_branches.sh",
            ["rebase-update-refs", occupied],
            |version| version >= (2, 38, 0),
        )?
        else {
            return Ok(());
        };
        for caller in ["main", "linked"] {
            let repo = gix::open_opts(fixture.join(caller), crate::restricted())?;
            let branches = repo.checked_out_branches()?;
            let name = gix::refs::FullName::try_from("refs/heads/intermediate")?;
            let paths = branches.get(&name).expect("rebase reserves its intermediate branches");
            assert_eq!(paths.len(), 1, "the rebase worktree is reported once");
            assert_eq!(
                paths[0].canonicalize()?,
                fixture.join(occupied).canonicalize()?,
                "both callers locate the rebase's worktree"
            );
        }
    }
    Ok(())
}

#[test]
fn checked_out_branches_rejects_invalid_rebase_update_refs() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_invalid_rebase_update_refs.sh")?;
    for name in [
        "missing-before",
        "missing-after",
        "invalid-before",
        "invalid-after",
        "invalid-ref",
        "wrong-hash",
    ] {
        let repo = gix::open_opts(fixture.join(name), crate::restricted())?;
        assert!(
            repo.checked_out_branches().is_err(),
            "{name}: unreadable reservations must not allow a branch to be overwritten"
        );
    }
    Ok(())
}

#[cfg(feature = "worktree-mutation")]
mod relocate {
    use std::fs;

    use gix_testtools::{TestResult, git, tempfile::tempdir};

    #[test]
    fn moves_main_and_bare_repositories_and_reconnects_linked_checkouts() -> TestResult {
        for bare in [false, true] {
            let fixture = tempdir()?;
            let root = fixture.path();
            git(root, "init main")?;
            git(root.join("main"), "commit --allow-empty -m initial")?;
            let source = if bare {
                git(root, "clone --bare main bare.git")?;
                root.join("bare.git")
            } else {
                root.join("main")
            };
            git(&source, "worktree add --detach ../linked HEAD")?;
            let linked = root.join("linked");
            let destination = root.join("moved");
            let repo = crate::restricted()
                .config_overrides(["core.sharedRepository=0640"])
                .open(&source)?;
            let commit_id = repo.head_id()?.detach();
            let moved = repo.relocate(&destination)?;

            assert!(!source.exists(), "the original directory was renamed");
            assert_eq!(
                moved.workdir().unwrap_or_else(|| moved.git_dir()),
                destination.canonicalize()?
            );
            assert_eq!(
                moved.config_snapshot().string("core.sharedRepository"),
                Some("0640".into()),
                "reopening preserves configuration overrides"
            );
            assert_eq!(moved.is_bare(), bare);
            assert_eq!(moved.head_id()?, commit_id);
            let checkout = gix::open_opts(&linked, crate::restricted())?;
            assert_eq!(checkout.head_id()?, commit_id);
            assert_eq!(
                checkout.common_dir().canonicalize()?,
                moved.common_dir().canonicalize()?
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(linked.join(".git"))?.permissions().mode();
                assert_eq!(mode & 0o777, 0o640, "rewritten links honor core.sharedRepository");
            }
        }
        Ok(())
    }

    #[test]
    fn refuses_occupied_nested_and_missing_parent_destinations() -> TestResult {
        let fixture = tempdir()?;
        let root = fixture.path();
        git(root, "init main")?;
        let source = root.join("main");
        fs::create_dir(root.join("occupied"))?;
        let reject = |name: &str| -> TestResult {
            let repo = gix::open_opts(&source, crate::restricted())?;
            repo.relocate(root.join(name)).expect_err(name);
            assert!(source.join(".git").is_dir(), "{name} leaves the checkout in place");
            Ok(())
        };
        reject("occupied")?;
        reject("main/nested")?;
        reject("missing/child")?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("missing", root.join("dangling"))?;
            reject("dangling")?;
            assert!(root.join("dangling").is_symlink());
            assert!(!root.join("missing").exists());
        }
        Ok(())
    }

    #[test]
    fn moves_a_nested_linked_checkout_but_not_its_parent() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_relocate.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
        )?;
        let sibling = fixture.path().join("sibling");
        let sibling_link = fs::read(sibling.join(".git"))?;
        let main = fixture.path().join("main");
        let linked = main.join("nested");
        let destination = fixture.path().join("moved");
        gix::open_opts(&main, crate::restricted())?
            .relocate(&destination)
            .expect_err("moving the parent would also move its linked checkout");
        assert!(!destination.exists());
        let repo = crate::restricted()
            .with_enforced_trust(gix::sec::Trust::Reduced)
            .open(&linked)?;
        let private_dir = repo.git_dir().canonicalize()?;
        let moved = repo.relocate(&destination)?;
        assert!(!linked.exists());
        assert_eq!(moved.workdir(), Some(destination.canonicalize()?.as_path()));
        assert_eq!(moved.git_dir_trust(), gix::sec::Trust::Reduced);
        assert_eq!(
            moved.git_dir().canonicalize()?,
            private_dir,
            "the registration stays in place"
        );
        assert_eq!(moved.common_dir().canonicalize()?, main.join(".git").canonicalize()?);
        assert_eq!(git(&destination, "rev-parse HEAD")?, git(&main, "rev-parse HEAD")?);
        assert_eq!(fs::read(sibling.join(".git"))?, sibling_link);
        assert!(!git(&main, "worktree list --porcelain")?.contains("prunable"));
        Ok(())
    }

    #[test]
    fn refuses_a_separate_git_directory() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["separate-git-dir"],
            gix_testtools::Creation::Execute,
        )?;
        let main = fixture.path().join("main");
        let repo = gix::open_opts(&main, crate::restricted())?;
        repo.relocate(fixture.path().join("moved"))
            .expect_err("the Git directory would be left behind");
        assert!(main.join(".git").is_file());
        Ok(())
    }
}

#[cfg(feature = "worktree-mutation")]
mod lock {
    use gix::bstr::ByteSlice;

    #[test]
    fn set_lock_through_worktree_and_proxy_interoperates_with_git() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let linked = repo
            .prepare_add_worktree(
                destinations.path().join("linked"),
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| false,
            )?
            .persist()?;
        let worktree = linked.worktree().expect("linked worktree");
        let proxy = repo.worktree_proxy_by_id("linked")?.expect("persisted registration");
        let main = repo.workdir().expect("main checkout");

        worktree.set_lock(Some("external storage".into()))?;
        assert!(proxy.is_locked(), "the proxy sees the worktree's lock");
        assert_eq!(
            proxy.lock_reason()?,
            Some("external storage".into()),
            "proxy reads the reason"
        );
        assert!(
            gix_testtools::git(main, "worktree list --porcelain")?.contains("locked external storage"),
            "Git reads the reason written through the worktree API"
        );
        gix_testtools::git(main, "worktree unlock linked")?;
        assert!(!worktree.is_locked(), "the worktree observes Git unlocking it");

        gix_testtools::git(main, "worktree lock --reason git-reason linked")?;
        let git_contents = std::fs::read(proxy.git_dir().join("locked"))?;
        assert_eq!(
            worktree.lock_reason()?,
            Some("git-reason".into()),
            "worktree reads Git's reason"
        );
        proxy.set_lock(Some("git-reason".into()))?;
        assert_eq!(
            std::fs::read(proxy.git_dir().join("locked"))?,
            git_contents,
            "the setter uses Git's on-disk encoding"
        );
        proxy.set_lock(Some(b"".as_bstr()))?;
        assert!(worktree.is_locked(), "an empty reason still locks the worktree");
        assert_eq!(worktree.lock_reason()?, Some("".into()), "the empty reason is retained");
        proxy.set_lock(None)?;
        worktree.set_lock(None)?;
        assert!(!proxy.is_locked(), "unlocking is idempotent across handles");
        assert!(proxy.lock_reason()?.is_none(), "an absent lock has no reason");

        std::fs::remove_dir_all(proxy.base()?)?;
        proxy.set_lock(Some("offline".into()))?;
        assert!(
            !proxy.is_prunable(),
            "an offline worktree can be protected from pruning"
        );
        proxy.set_lock(None)?;
        assert!(proxy.is_prunable(), "unlocking an offline worktree permits pruning");
        Ok(())
    }

    #[test]
    fn set_lock_rejects_the_main_worktree_without_changing_files() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let worktree = repo.worktree().expect("main worktree");
        let lock_path = repo.git_dir().join("locked");
        for reason in [Some("keep".into()), None] {
            let err = worktree
                .set_lock(reason)
                .expect_err("the main worktree cannot be locked");
            assert!(err.is_validation(), "main-worktree locking is invalid input");
            assert!(!lock_path.exists(), "rejected operations create no lock file");
        }
        std::fs::write(&lock_path, b"unrelated contents")?;
        assert!(
            !worktree.is_locked(),
            "an unrelated locked file does not lock the main worktree"
        );
        assert_eq!(
            worktree.lock_reason()?,
            None,
            "the main worktree has no lock reason, regardless of unrelated files"
        );
        worktree
            .set_lock(None)
            .expect_err("the main worktree cannot be unlocked");
        assert_eq!(
            std::fs::read(lock_path)?,
            b"unrelated contents",
            "rejection preserves files"
        );
        Ok(())
    }
}

#[cfg(feature = "worktree-mutation")]
mod add {
    #[test]
    fn configure_related_repository_skip_rolls_back_worktree_registration() -> gix_testtools::TestResult {
        use gix::{open::RelatedRepositoryKind, worktree::add::Head};
        use std::ops::ControlFlow;

        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("skipped");
        let repo = crate::restricted()
            .configure_related_repository(|related, _| {
                assert_eq!(related.kind, RelatedRepositoryKind::LinkedWorktree);
                Ok(ControlFlow::Break(()))
            })
            .open(repo.git_dir())?;
        let err = repo
            .prepare_add_worktree(&destination, Head::Detached(repo.head_id()?.detach()), &|| false)
            .expect_err("the callback skipped the new worktree");
        assert!(
            err.to_string().contains("Could not open a worktree repository"),
            "{err}"
        );
        assert!(!destination.exists(), "the skipped checkout is rolled back");
        assert!(repo.worktrees()?.is_empty(), "the skipped registration is rolled back");
        Ok(())
    }

    #[test]
    fn registration_preserves_existing_contents_and_git_reads_its_links() -> gix_testtools::TestResult {
        for relative in [false, true] {
            let (mut repo, _fixture) = crate::basic_rw_repo()?;
            repo.config_snapshot_mut()
                .set_raw_value("worktree.useRelativePaths", if relative { "true" } else { "false" })?;
            let work_dir = repo.workdir().expect("main checkout").to_owned();
            for name in ["first", "second"] {
                let destination = work_dir.join(name);
                std::fs::create_dir_all(destination.join("nested"))?;
                std::fs::write(destination.join("nested/keep"), b"existing contents")?;
                let linked = repo.register_worktree(
                    &destination,
                    gix::worktree::add::Head::Unborn("refs/custom/unborn".try_into()?),
                    &|| false,
                )?;
                assert_eq!(
                    std::fs::read(destination.join("nested/keep"))?,
                    b"existing contents",
                    "registration preserves all caller data"
                );
                assert!(
                    !linked.index_path().exists(),
                    "registration performs no checkout or index creation"
                );
                assert_eq!(
                    gix_testtools::git(&destination, "symbolic-ref HEAD")?,
                    "refs/custom/unborn\n",
                    "Git recognizes the unborn worktree"
                );
                assert!(
                    gix_testtools::git(&work_dir, "worktree list --porcelain")?.contains(name),
                    "Git reads the registration backlink"
                );
                assert_eq!(
                    gix_path::realpath(repo.worktree_proxy_by_id(name)?.expect("new registration").base()?)?,
                    gix_path::realpath(&destination)?,
                    "registration points at the caller's populated directory"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn failed_registration_preserves_populated_destination() -> gix_testtools::TestResult {
        let (mut repo, _fixture) = crate::basic_rw_repo()?;
        let destination = repo.workdir().expect("main checkout").join("populated");
        std::fs::create_dir(&destination)?;
        std::fs::write(destination.join("keep"), b"caller data")?;
        repo.config_snapshot_mut()
            .set_raw_value("extensions.worktreeConfig", "true")?;
        std::fs::create_dir(repo.git_dir().join("config.worktree"))?;
        repo.register_worktree(
            &destination,
            gix::worktree::add::Head::Unborn(branch("unborn")),
            &|| false,
        )
        .expect_err("an unreadable worktree config fails after link preparation");
        assert_eq!(
            std::fs::read(destination.join("keep"))?,
            b"caller data",
            "failed initialization preserves caller contents"
        );
        assert!(
            !destination.join(".git").exists(),
            "failed registration removes its own link"
        );
        assert!(
            repo.worktrees()?.is_empty(),
            "failed registration leaves no private administration"
        );
        Ok(())
    }

    #[test]
    fn unborn_heads_match_git_and_do_not_create_a_branch_or_reflog() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let work_dir = repo.workdir().expect("main checkout");
        gix_testtools::git(work_dir, "worktree add --orphan -b git-unborn git-created")?;
        let git_created = gix::open_opts(work_dir.join("git-created"), crate::restricted())?;
        let (created, outcome) = repo.add_worktree(
            work_dir.join("gix-created"),
            gix::worktree::add::Head::Unborn(branch("gix-unborn")),
            gix::progress::Discard,
            &|| false,
        )?;
        assert_eq!(outcome.files_updated, 0, "an unborn HEAD has nothing to check out");
        for (repository, name) in [(&git_created, "git-unborn"), (&created, "gix-unborn")] {
            assert_eq!(
                repository.head_name()?,
                Some(branch(name)),
                "HEAD retains its unborn name"
            );
            assert!(
                repository.head()?.is_unborn(),
                "neither implementation creates a commit"
            );
            assert!(
                repository.try_find_reference(branch(name).as_ref())?.is_none(),
                "the branch does not exist yet"
            );
            assert!(
                !repository.git_dir().join("logs/HEAD").exists(),
                "no initial HEAD reflog exists"
            );
            assert!(
                repository.index()?.entries().is_empty(),
                "orphan creation leaves the index empty"
            );
            assert_eq!(
                gix_testtools::git(repository.workdir().expect("linked checkout"), "status --porcelain")?,
                "",
                "Git reads an empty worktree with no staged changes"
            );
        }
        let prepared = repo.prepare_add_worktree(
            work_dir.join("custom-unborn"),
            gix::worktree::add::Head::Unborn("refs/custom/unborn".try_into()?),
            &|| false,
        )?;
        assert_eq!(
            prepared.repo().head_name()?.expect("symbolic HEAD").as_bstr(),
            "refs/custom/unborn",
            "registration accepts any full symbolic HEAD target beneath refs/"
        );
        assert!(
            !prepared.repo().index_path().exists(),
            "preparation defers index creation"
        );
        let custom = prepared.persist()?;
        custom
            .worktree()
            .expect("linked worktree")
            .checkout(gix::progress::Discard, &|| false)?;
        assert!(
            custom.index()?.entries().is_empty(),
            "deferred checkout also supports unborn HEAD"
        );
        Ok(())
    }

    #[test]
    fn unborn_heads_reject_existing_and_occupied_references() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let work_dir = repo.workdir().expect("main checkout");
        gix_testtools::git(work_dir, "branch existing")?;
        gix_testtools::git(work_dir, "worktree add --orphan -b reserved reserved")?;
        for name in ["existing", "reserved"] {
            if name == "existing" {
                gix_testtools::git(work_dir, &format!("worktree add --orphan -b {name} git-rejected"))
                    .expect_err("Git rejects existing branch names");
            }
            // Git currently allows two worktrees to reserve the same unborn branch. Keep the
            // occupancy invariant here so their first commits cannot unexpectedly share a branch.
            let destination = work_dir.join("gix-rejected");
            let err = repo
                .prepare_add_worktree(
                    &destination,
                    gix::worktree::add::Head::Unborn(branch(name)),
                    &|| false,
                )
                .expect_err("unborn creation must not replace or share a branch");
            assert!(
                err.is_conflict(),
                "reference conflicts are recoverable by selecting another name: {err:?}"
            );
            assert!(!destination.exists(), "reference validation precedes registration");
        }
        Ok(())
    }

    #[test]
    fn returned_repositories_and_preparation_have_absolute_paths() -> gix_testtools::TestResult {
        let (source, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let mut repo = gix::open_opts(
            source.workdir().expect("source checkout"),
            crate::restricted().config_overrides([
                "user.name=gitoxide",
                "user.email=gitoxide@localhost",
                "gitoxide.core.indexFile=selected-index",
            ]),
        )?;
        let commit_id = repo.head_id()?.detach();
        repo.config_snapshot_mut()
            .set_raw_value("worktree.useRelativePaths", "true")?;
        let main = repo.main_repo()?;
        let prepared = repo.prepare_add_worktree(
            destinations.path().join("linked"),
            gix::worktree::add::Head::Detached(commit_id),
            &|| false,
        )?;
        assert!(
            prepared.repo().index_path().is_absolute(),
            "preparation already has an absolute selected index path"
        );
        let linked = prepared.persist()?;
        assert_eq!(
            linked.index_path(),
            linked.git_dir().join("selected-index"),
            "the linked worktree selects its index in its private Git directory, not the common directory"
        );
        assert_ne!(
            linked.index_path(),
            linked.common_dir().join("selected-index"),
            "main and linked worktrees do not share the configured index"
        );
        let (checked_out, _) = repo.add_worktree(
            destinations.path().join("checked-out"),
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        let proxy = repo.worktree_proxy_by_id("linked")?.expect("persisted registration");
        let strict = proxy.clone().into_repo()?;
        std::fs::remove_dir_all(proxy.base()?)?;
        let inaccessible = proxy.into_repo_with_possibly_inaccessible_worktree()?;
        let reopened_main = linked.main_repo()?;
        for returned in [main, linked, checked_out, strict, inaccessible, reopened_main] {
            assert!(
                returned.git_dir().is_absolute()
                    && returned.common_dir().is_absolute()
                    && returned.workdir().is_none_or(std::path::Path::is_absolute)
                    && returned.index_path().is_absolute()
                    && returned.objects.store_ref().path().is_absolute(),
                "every repository returned through worktree APIs has anchored paths"
            );
            assert_eq!(
                returned.index_path(),
                returned.git_dir().join("selected-index"),
                "each selected index uses its repository's private Git directory"
            );
        }
        Ok(())
    }

    #[test]
    fn staged_registration_persists_without_checkout_and_checks_out_later() -> gix_testtools::TestResult {
        for detached in [false, true] {
            for relative in [false, true] {
                let (mut repo, _fixture) = crate::basic_rw_repo()?;
                let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
                config.set_raw_value("worktree.useRelativePaths", if relative { "true" } else { "false" })?;
                config.commit()?;
                repo.reload()?;
                let destinations = gix_testtools::tempfile::TempDir::new()?;
                let path = destinations.path().join("staged");
                let commit_id = repo.head_id()?.detach();
                let head = if detached {
                    gix::worktree::add::Head::Detached(commit_id)
                } else {
                    let topic = branch("staged");
                    repo.reference(
                        topic.clone(),
                        commit_id,
                        PreviousValue::MustNotExist,
                        "create staged branch",
                    )?;
                    gix::worktree::add::Head::Attached(topic)
                };
                let prepared = repo.prepare_add_worktree(&path, head, &|| false)?;
                assert_eq!(
                    prepared.repo().head_id()?.detach(),
                    commit_id,
                    "preparation installs HEAD"
                );
                assert!(
                    !path.join("this").exists() && !prepared.repo().index_path().exists(),
                    "registration does not check out files or write an index"
                );
                assert!(
                    prepared.repo().git_dir().join("locked").exists(),
                    "unfinished registration stays locked"
                );
                let linked = prepared.persist()?;
                assert!(
                    !linked.git_dir().join("locked").exists(),
                    "persistence completes registration"
                );
                let git_supports_registration = !relative || *gix_testtools::GIT_VERSION >= (2, 48, 0);
                if git_supports_registration {
                    assert!(
                        gix_testtools::git(repo.workdir().expect("source checkout"), "worktree list --porcelain")?
                            .contains("staged"),
                        "Git recognizes registration without checkout"
                    );
                }
                std::fs::remove_dir_all(&path)?;
                assert_eq!(
                    linked.head_id()?.detach(),
                    commit_id,
                    "repository data remains accessible without its checkout directory"
                );
                linked
                    .worktree()
                    .expect("persisted linked worktree remains available without its directory")
                    .checkout(gix::progress::Discard, &|| false)?;
                assert!(path.join("this").is_file(), "later checkout restores tracked files");
                assert!(linked.index_path().is_file(), "later checkout writes its index");
                if git_supports_registration {
                    assert_eq!(
                        gix_testtools::git(&path, "status --porcelain")?,
                        "",
                        "later checkout recreates links, files and index"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn staged_drop_and_failed_checkout_clean_unpersisted_roots() -> gix_testtools::TestResult {
        for failure in ["drop", "cancel", "index-write"] {
            let (repo, _fixture) = crate::basic_rw_repo()?;
            let destinations = gix_testtools::tempfile::TempDir::new()?;
            let path = destinations.path().join("unfinished");
            let prepared = repo.prepare_add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| false,
            )?;
            let git_dir = prepared.repo().git_dir().to_owned();
            if failure == "drop" {
                drop(prepared);
            } else {
                if failure == "index-write" {
                    std::fs::create_dir(prepared.repo().index_path())?;
                }
                prepared
                    .checkout(gix::progress::Discard, &|| failure == "cancel")
                    .expect_err("cancellation or an unwritable index fails checkout");
            }
            assert!(
                !path.exists() && !git_dir.exists(),
                "unfinished registration is rolled back"
            );
        }
        Ok(())
    }

    #[test]
    fn interruption_during_checkout_never_writes_an_index() -> gix_testtools::TestResult {
        use crate::util::InterruptCheckout;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        for persisted in [false, true] {
            let (repo, _fixture) = crate::basic_rw_repo()?;
            let destinations = gix_testtools::tempfile::TempDir::new()?;
            let path = destinations.path().join("interrupted");
            let should_interrupt = Arc::new(AtomicBool::default());
            let prepared = repo.prepare_add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| should_interrupt.load(Ordering::Relaxed),
            )?;
            let git_dir = prepared.repo().git_dir().to_owned();
            let index_path = prepared.repo().index_path().to_owned();
            let progress = InterruptCheckout(should_interrupt.clone());
            let result = if persisted {
                prepared
                    .persist()?
                    .worktree()
                    .expect("persisted linked repository has a worktree")
                    .checkout(progress, &|| should_interrupt.load(Ordering::Relaxed))
            } else {
                prepared
                    .checkout(progress, &|| should_interrupt.load(Ordering::Relaxed))
                    .map(|(_, outcome)| outcome)
            };
            let err = result.expect_err("interruption during checkout must be reported");
            assert!(
                matches!(
                    err.downcast_any_ref::<gix::worktree::add::Error>(),
                    Some(gix::worktree::add::Error::Interrupted)
                ),
                "the checkout reports cancellation rather than persisting an incomplete index"
            );
            assert!(!index_path.exists(), "an interrupted checkout never writes its index");
            assert_eq!(
                path.exists(),
                persisted,
                "only unpersisted checkout roots are rolled back"
            );
            assert_eq!(
                git_dir.exists(),
                persisted,
                "persisted registration survives cancellation"
            );
        }
        Ok(())
    }

    #[test]
    fn later_checkout_refuses_existing_data_and_retains_persisted_registration() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let path = destinations.path().join("persisted");
        let linked = repo
            .prepare_add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| false,
            )?
            .persist()?;
        let keep = path.join("keep");
        std::fs::write(&keep, b"user data")?;
        linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| false)
            .expect_err("existing data is not an initial checkout destination");
        assert_eq!(std::fs::read(&keep)?, b"user data", "checkout must preserve user files");
        assert!(
            linked.git_dir().is_dir(),
            "failed persisted checkout keeps administration"
        );
        std::fs::remove_file(keep)?;
        linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| true)
            .expect_err("cancellation retains persistence");
        assert!(
            linked.git_dir().is_dir(),
            "cancelled persisted checkout keeps administration"
        );
        linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| false)?;
        linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| false)
            .expect_err("initial checkout does not overwrite an existing index");
        Ok(())
    }

    #[test]
    fn later_checkout_refuses_the_main_worktree() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let err = repo
            .worktree()
            .expect("source repository has a main worktree")
            .checkout(gix::progress::Discard, &|| false)
            .expect_err("initial checkout is restricted to linked worktrees");
        assert!(
            err.to_string().contains("Initial checkout requires a linked worktree"),
            "the main worktree is rejected before inspecting its index or contents"
        );
        Ok(())
    }

    #[test]
    fn later_checkout_refuses_a_foreign_link() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let path = destinations.path().join("foreign-link");
        let linked = repo
            .prepare_add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| false,
            )?
            .persist()?;
        let foreign = format!("gitdir: {}\n", repo.git_dir().display());
        std::fs::write(path.join(".git"), &foreign)?;
        linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| false)
            .expect_err("a foreign repository link cannot be overwritten");
        assert_eq!(
            std::fs::read_to_string(path.join(".git"))?,
            foreign,
            "foreign link is preserved"
        );
        assert!(!linked.index_path().exists(), "refusal writes no index");
        Ok(())
    }

    #[test]
    fn later_checkout_refuses_a_link_to_an_invalid_git_directory() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let path = destinations.path().join("invalid-git-directory");
        let linked = repo
            .prepare_add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                &|| false,
            )?
            .persist()?;
        let dot_git = path.join(".git");
        let gitfile = std::fs::read(&dot_git)?;
        std::fs::remove_file(linked.git_dir().join("commondir"))?;
        let err = linked
            .worktree()
            .expect("linked repository has a worktree")
            .checkout(gix::progress::Discard, &|| false)
            .expect_err("a link to the expected path is not enough if the Git directory is invalid");
        assert!(
            err.is_not_found(),
            "the private directory lacks the common Git layout: {err:?}"
        );
        assert_eq!(std::fs::read(&dot_git)?, gitfile, "the existing link is left intact");
        assert!(!linked.index_path().exists(), "refusal writes no index");
        assert_eq!(
            std::fs::read_dir(&path)?.count(),
            1,
            "refusal writes nothing into the checkout"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn later_checkout_refuses_symlink_destinations_and_links() -> gix_testtools::TestResult {
        for link_only in [false, true] {
            let (repo, _fixture) = crate::basic_rw_repo()?;
            let destinations = gix_testtools::tempfile::TempDir::new()?;
            let path = destinations.path().join("symlink");
            let linked = repo
                .prepare_add_worktree(
                    &path,
                    gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                    &|| false,
                )?
                .persist()?;
            let target = destinations.path().join("target");
            let symlink = if link_only {
                std::fs::rename(path.join(".git"), &target)?;
                path.join(".git")
            } else {
                std::fs::rename(&path, &target)?;
                path.clone()
            };
            std::os::unix::fs::symlink(&target, &symlink)?;
            linked
                .worktree()
                .expect("linked repository has a worktree")
                .checkout(gix::progress::Discard, &|| false)
                .expect_err("initial checkout cannot follow a destination or link symlink");
            assert_eq!(std::fs::read_link(&symlink)?, target, "symlink is preserved");
            assert!(!linked.index_path().exists(), "refusal writes no index");
        }
        Ok(())
    }

    use gix::bstr::ByteSlice;
    use gix::refs::{FullName, transaction::PreviousValue};
    use gix_path::{into_bstr, to_unix_separators_on_windows};

    #[test]
    #[cfg(unix)]
    fn shared_repository_permissions_match_git_with_shared_linking_files() -> gix_error::TestResult {
        for umask in [0o022, 0o077] {
            if gix_testtools::run_with_umask(umask)? {
                check_shared_repository_permissions()?;
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    fn check_shared_repository_permissions() -> gix_error::TestResult {
        use std::{fs, os::unix::fs::PermissionsExt};

        let mode =
            |path: &std::path::Path| -> std::io::Result<u32> { Ok(fs::metadata(path)?.permissions().mode() & 0o7777) };
        for (shared, worktree_config) in [("group", false), ("0640", false), ("false", false), ("0640", true)] {
            let fixture = gix_testtools::scripted_fixture_writable_with_args(
                "make_shared_repository.sh",
                [shared, if worktree_config { "worktree" } else { "common" }],
                gix_testtools::Creation::CopyFromReadOnly,
            )?;
            let source = gix::open_opts(fixture.path(), crate::restricted())?;
            let work_dir = source.workdir().expect("source checkout").to_owned();
            for attached in [true, false] {
                let suffix = if attached { "attached" } else { "detached" };
                let commit_id = source.head_id()?.detach();
                let head = if attached {
                    let topic = branch("gix-topic");
                    source.reference(topic.clone(), commit_id, PreviousValue::MustNotExist, "create topic")?;
                    gix::worktree::add::Head::Attached(topic)
                } else {
                    gix::worktree::add::Head::Detached(commit_id)
                };
                let parent = work_dir.join(format!("gix-{suffix}"));
                let destination = parent.join("worktree");
                let (created, _) = source.add_worktree(&destination, head, gix::progress::Discard, &|| false)?;
                gix_testtools::git(
                    &work_dir,
                    &format!(
                        "worktree add {} git-{suffix}/worktree HEAD",
                        if attached { "-b git-topic" } else { "--detach" }
                    ),
                )?;
                let git_parent = work_dir.join(format!("git-{suffix}"));
                let git_destination = git_parent.join("worktree");
                let git_repo = gix::open_opts(&git_destination, crate::restricted())?;
                for (actual, expected) in [
                    (source.common_dir().join("worktrees"), git_parent.clone()),
                    (parent, git_parent),
                    (destination.clone(), git_destination.clone()),
                    (created.git_dir().to_owned(), git_repo.git_dir().to_owned()),
                ] {
                    assert_eq!(
                        mode(&actual)?,
                        mode(&expected)?,
                        "shared={shared}: worktree directories follow Git's directory policy"
                    );
                }
                for name in ["HEAD", "logs", "logs/HEAD", "index"] {
                    assert_eq!(
                        mode(&created.git_dir().join(name))?,
                        mode(&git_repo.git_dir().join(name))?,
                        "shared={shared}: {name} follows Git's metadata policy"
                    );
                }
                if worktree_config {
                    assert_eq!(
                        mode(&created.git_dir().join("config.worktree"))?,
                        mode(&git_repo.git_dir().join("config.worktree"))?,
                        "copied worktree configuration uses the source repository's sharing policy"
                    );
                }
                for path in [
                    destination.join(".git"),
                    created.git_dir().join("gitdir"),
                    created.git_dir().join("commondir"),
                ] {
                    assert_eq!(
                        mode(&path)?,
                        mode(&git_repo.git_dir().join("HEAD"))?,
                        "shared={shared}: linking files deliberately use the repository metadata policy"
                    );
                }
                for name in ["this", "some-with-file"] {
                    assert_eq!(
                        mode(&destination.join(name))?,
                        mode(&git_destination.join(name))?,
                        "shared={shared}: checked-out {name} retains Git's ordinary filesystem permissions"
                    );
                }
                assert_eq!(
                    gix_testtools::git(&destination, "status --porcelain")?,
                    "",
                    "permissions do not change checkout contents"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn head_is_initialized_with_source_settings_before_opening_the_worktree() -> gix_testtools::TestResult {
        let (source, _fixture) = crate::basic_rw_repo()?;
        let commit_id = source.head_id()?.detach();
        let source = crate::restricted()
            .config_overrides([
                "core.logAllRefUpdates=true",
                "user.name=source",
                "user.email=source@example.com",
            ])
            .configure_related_repository(|_, options| {
                Ok(std::ops::ControlFlow::Continue(
                    options.config_overrides(["core.logAllRefUpdates=false"]),
                ))
            })
            .open(source.git_dir())?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let prepared = source.prepare_add_worktree(
            destinations.path().join("linked"),
            gix::worktree::add::Head::Detached(commit_id),
            &|| false,
        )?;
        let linked = prepared.repo();
        assert_eq!(
            linked.config_snapshot().boolean("core.logAllRefUpdates"),
            Some(false),
            "the linked worktree disables logging for subsequent updates"
        );
        let log = std::fs::read(linked.git_dir().join("logs/HEAD"))?;
        let initial = gix_ref::file::log::LineRef::from_bytes(&log)?;
        assert_eq!(
            initial.new_oid(),
            commit_id,
            "the initial update used the source policy"
        );
        assert_eq!(initial.signature.name, "source", "the source supplies the committer");
        Ok(())
    }

    #[test]
    fn initial_head_reflog_respects_configuration_like_git() -> gix_testtools::TestResult {
        for (log_all_ref_updates, worktree_config) in [
            (None, false),
            (Some("true"), false),
            (Some("false"), false),
            (Some("always"), false),
            (Some("true"), true),
            (Some("false"), true),
        ] {
            let (mut source, _fixture) = crate::basic_rw_repo()?;
            let work_dir = source.workdir().expect("source checkout").to_owned();
            let commit_id = source.head_id()?.detach();
            let topic = branch("topic");
            source.reference(topic.clone(), commit_id, PreviousValue::MustNotExist, "create topic")?;
            let logging_enabled = log_all_ref_updates != Some("false");
            let mut config = source.config_file_mut(source.common_dir().join("config"))?;
            if worktree_config {
                config.set_raw_value("extensions.worktreeConfig", "true")?;
                config.set_raw_value("core.logAllRefUpdates", if logging_enabled { "false" } else { "true" })?;
                config.commit()?;
                config = source.config_file_mut(source.git_dir().join("config.worktree"))?;
            }
            if let Some(value) = log_all_ref_updates {
                config.set_raw_value("core.logAllRefUpdates", value)?;
            } else {
                config.raw_values_mut("core.logAllRefUpdates")?.delete_all();
            }
            config.commit()?;
            source.reload()?;

            for attached in [true, false] {
                gix_testtools::git(
                    &work_dir,
                    if attached {
                        "worktree add git-created topic"
                    } else {
                        "worktree add --detach git-created HEAD"
                    },
                )?;
                let git_log_path = source.common_dir().join("worktrees/git-created/logs/HEAD");
                assert_eq!(
                    git_log_path.is_file(),
                    logging_enabled,
                    "Git honors core.logAllRefUpdates={log_all_ref_updates:?} with worktreeConfig={worktree_config}"
                );
                let git_log = logging_enabled.then(|| std::fs::read(git_log_path)).transpose()?;
                gix_testtools::git(&work_dir, "worktree remove git-created")?;
                let source_log = std::fs::read(source.git_dir().join("logs/HEAD"))?;
                let branch_log = std::fs::read(source.common_dir().join("logs/refs/heads/topic"))?;
                let destination = work_dir.join(if attached { "gix-attached" } else { "gix-detached" });
                let (created, _) = source.add_worktree(
                    &destination,
                    if attached {
                        gix::worktree::add::Head::Attached(topic.clone())
                    } else {
                        gix::worktree::add::Head::Detached(commit_id)
                    },
                    gix::progress::Discard,
                    &|| false,
                )?;
                assert_eq!(
                    created.head_id()?,
                    commit_id,
                    "initialization preserves the target commit"
                );
                assert_eq!(
                    created.head_name()?,
                    attached.then_some(topic.clone()),
                    "HEAD retains its attachment"
                );
                let head = created.find_reference("HEAD")?;
                assert_eq!(
                    head.log_exists()?,
                    logging_enabled,
                    "new HEAD logging matches Git for attached={attached}, core.logAllRefUpdates={log_all_ref_updates:?}, worktreeConfig={worktree_config}"
                );
                if let Some(git_log) = git_log {
                    let actual_log = std::fs::read(created.git_dir().join("logs/HEAD"))?;
                    let initial = gix_ref::file::log::LineRef::from_bytes(&actual_log)?;
                    let git_initial = gix_ref::file::log::LineRef::from_bytes(&git_log)?;
                    assert_eq!(
                        initial.previous_oid(),
                        source.object_hash().null(),
                        "initial HEAD has no predecessor"
                    );
                    assert_eq!(
                        initial.new_oid(),
                        commit_id,
                        "the initial entry records the checked-out commit"
                    );
                    assert_eq!(
                        (initial.previous_oid, initial.new_oid, initial.message),
                        (git_initial.previous_oid, git_initial.new_oid, git_initial.message),
                        "the initial reflog transition matches Git"
                    );
                    assert_eq!(
                        initial.signature.name, "gitoxide",
                        "the configured committer writes the reflog"
                    );
                    assert_eq!(
                        gix_testtools::git(&destination, "rev-parse --verify 'HEAD@{0}'")?.trim(),
                        commit_id.to_string(),
                        "Git can resolve the newly initialized HEAD reflog"
                    );
                }
                assert_eq!(
                    std::fs::read(source.git_dir().join("logs/HEAD"))?,
                    source_log,
                    "the source HEAD reflog is unchanged"
                );
                assert_eq!(
                    std::fs::read(source.common_dir().join("logs/refs/heads/topic"))?,
                    branch_log,
                    "initializing HEAD does not update the branch reflog"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn bisect_and_rebase_reserve_branches_in_main_and_linked_worktrees() -> gix_testtools::TestResult {
        for operation in ["bisect", "rebase-merge", "rebase-apply", "rebase-interactive"] {
            for occupied in ["main", "linked"] {
                let fixture = gix_testtools::scripted_fixture_writable_with_args(
                    "make_worktree_reserved_branches.sh",
                    [operation, occupied],
                    gix_testtools::Creation::Execute,
                )?;
                let occupied_path = fixture.path().join(occupied);
                let branch_name = if occupied == "main" { "main" } else { "topic" };
                let name = branch(branch_name);
                let occupied_repo = gix::open_opts(&occupied_path, crate::restricted())?;
                assert!(
                    occupied_repo.head()?.is_detached(),
                    "{operation} temporarily detaches HEAD"
                );

                for caller in ["main", "linked"] {
                    let mut repo = gix::open_opts(fixture.path().join(caller), crate::restricted())?;
                    let destination = fixture.path().join("rejected");
                    let git_error = gix_testtools::git(
                        repo.workdir().expect("fixture has a checkout"),
                        &format!("worktree add ../rejected {branch_name}"),
                    )
                    .expect_err("Git reserves the original branch during the operation");
                    assert!(
                        git_error.to_string().contains("already"),
                        "Git rejects branch occupancy: {git_error}"
                    );
                    let err = repo
                        .add_worktree(
                            &destination,
                            gix::worktree::add::Head::Attached(name.clone()),
                            gix::progress::Discard,
                            &|| false,
                        )
                        .expect_err("the operation's original branch remains reserved");
                    match err
                        .downcast_any_ref::<gix::worktree::add::Error>()
                        .expect("occupancy errors retain the branch and worktree paths")
                    {
                        gix::worktree::add::Error::CheckedOut {
                            name: actual,
                            worktree_dirs,
                        } => {
                            assert_eq!(actual, &name);
                            assert_eq!(worktree_dirs.len(), 1, "each occupied worktree is reported once");
                            assert_eq!(
                                worktree_dirs[0].canonicalize()?,
                                occupied_path.canonicalize()?,
                                "the occupied directory is the same even when Windows uses a short path"
                            );
                        }
                        err => panic!("{operation} in {occupied}, called from {caller}: {err:?}"),
                    }
                    assert!(
                        !destination.exists(),
                        "occupancy is checked before creating the destination"
                    );
                    assert!(
                        repo.delete_local_branches([name.clone()])
                            .expect_err("the occupied branch cannot be deleted")
                            .downcast_any_ref::<gix::repository::branch::delete::CheckedOutError>()
                            .is_some(),
                        "the shared occupancy check protects branch deletion as well"
                    );
                }

                let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
                repo.add_worktree(
                    fixture.path().join("allowed"),
                    gix::worktree::add::Head::Attached(branch("available")),
                    gix::progress::Discard,
                    &|| false,
                )?;
            }
        }
        Ok(())
    }

    #[test]
    fn mailbox_application_does_not_reserve_a_rebase_branch() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        std::fs::write(repo.git_dir().join("HEAD"), format!("{}\n", repo.head_id()?))?;
        let state = repo.git_dir().join("rebase-apply");
        std::fs::create_dir(&state)?;
        std::fs::write(state.join("applying"), b"")?;
        std::fs::write(state.join("head-name"), b"refs/heads/main\n")?;

        repo.add_worktree(
            destinations.path().join("allowed"),
            gix::worktree::add::Head::Attached(branch("main")),
            gix::progress::Discard,
            &|| false,
        )?;
        Ok(())
    }

    #[test]
    fn sparse_checkout_directory_patterns_include_gitlinks_on_every_host() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["sparse-gitlink"],
            gix_testtools::Creation::Execute,
        )?;
        let source = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
        let (created, _) = source.add_worktree(
            fixture.path().join("gix-created"),
            gix::worktree::add::Head::Detached(source.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        sparse_checkout_matches_git(&created, &fixture.path().join("git-created"))
    }

    #[test]
    fn sparse_checkout_inherits_main_and_linked_patterns_like_git() -> gix_testtools::TestResult {
        for mode in ["cone", "non-cone"] {
            let fixture = gix_testtools::scripted_fixture_writable_with_args(
                "make_worktree_add_repos.sh",
                ["sparse", mode, "inherit"],
                gix_testtools::Creation::Execute,
            )?;
            for name in ["main", "linked"] {
                let source = gix::open_opts(fixture.path().join(name), crate::restricted())?;
                assert_eq!(
                    source.index()?.is_sparse(),
                    mode == "cone",
                    "cone mode exercises a sparse source index"
                );
                let patterns = std::fs::read(source.git_dir().join("info/sparse-checkout"))?;
                if name == "linked" {
                    assert_ne!(
                        patterns,
                        std::fs::read(source.common_dir().join("info/sparse-checkout"))?,
                        "the linked source selects different paths from the main worktree"
                    );
                }
                let expected = fixture.path().join(format!("git-{name}"));
                let (created, _) = source.add_worktree(
                    fixture.path().join(format!("gix-{name}")),
                    gix::worktree::add::Head::Detached(source.find_reference("target")?.peel_to_commit()?.id),
                    gix::progress::Discard,
                    &|| false,
                )?;
                assert_eq!(
                    std::fs::read(created.git_dir().join("info/sparse-checkout"))?,
                    patterns,
                    "the new worktree inherits the {name} source's patterns"
                );
                sparse_checkout_matches_git(&created, &expected)?;
            }
        }
        Ok(())
    }

    #[test]
    fn sparse_checkout_preparation_copies_patterns_and_deferred_checkout_reads_destination() -> gix_testtools::TestResult
    {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["sparse", "cone", "deferred"],
            gix_testtools::Creation::Execute,
        )?;
        let source = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
        let source_patterns = std::fs::read(source.git_dir().join("info/sparse-checkout"))?;
        let prepared = source.prepare_add_worktree(
            fixture.path().join("deferred"),
            gix::worktree::add::Head::Detached(source.find_reference("target")?.peel_to_commit()?.id),
            &|| false,
        )?;
        assert_eq!(
            std::fs::read(prepared.repo().git_dir().join("info/sparse-checkout"))?,
            source_patterns,
            "preparation copies patterns even without checkout"
        );
        let created = prepared.persist()?;
        assert!(!created.index_path().exists(), "persistence does not create the index");
        let expected = fixture.path().join("git-deferred");
        let expected_repo = gix::open_opts(&expected, crate::restricted())?;
        // Intentionally alter the sparse-checkout patterns to ensure these aren't stale.
        std::fs::copy(
            expected_repo.git_dir().join("info/sparse-checkout"),
            created.git_dir().join("info/sparse-checkout"),
        )?;
        created
            .worktree()
            .expect("persisted registration has a worktree")
            .checkout(gix::progress::Discard, &|| false)?;
        sparse_checkout_matches_git(&created, &expected)?;
        assert_eq!(
            std::fs::read(source.git_dir().join("info/sparse-checkout"))?,
            source_patterns,
            "changing destination patterns leaves the source unchanged"
        );
        Ok(())
    }

    #[test]
    fn sparse_checkout_empty_missing_disabled_and_custom_cone_patterns_match_git() -> gix_testtools::TestResult {
        for (cone, state) in [
            (false, "missing"),
            (true, "missing"),
            (false, "empty"),
            (true, "empty"),
            (false, "disabled"),
            (true, "directory"),
            (true, "invalid-cone"),
        ] {
            let fixture = gix_testtools::scripted_fixture_writable_with_args(
                "make_worktree_add_repos.sh",
                ["sparse", if cone { "cone" } else { "non-cone" }, state],
                gix_testtools::Creation::Execute,
            )?;
            let source = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
            let expected = fixture.path().join("git-created");
            let (created, _) = source.add_worktree(
                fixture.path().join("gix-created"),
                gix::worktree::add::Head::Detached(source.find_reference("target")?.peel_to_commit()?.id),
                gix::progress::Discard,
                &|| false,
            )?;
            assert_eq!(
                created.git_dir().join("info/sparse-checkout").exists(),
                state != "missing" && state != "disabled",
                "only an active, present patterns file is copied (cone={cone}, state={state})"
            );
            sparse_checkout_matches_git(&created, &expected)?;
        }
        Ok(())
    }

    #[test]
    fn sparse_checkout_pattern_copy_errors_roll_back() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["sparse", "non-cone", "unreadable"],
            gix_testtools::Creation::Execute,
        )?;
        let source = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
        let patterns = source.git_dir().join("info/sparse-checkout");
        let destination = fixture.path().join("rejected");
        source
            .prepare_add_worktree(
                &destination,
                gix::worktree::add::Head::Detached(source.head_id()?.detach()),
                &|| false,
            )
            .expect_err("an unreadable active patterns file must fail preparation");
        assert!(!destination.exists(), "copy failure removes the checkout directory");
        assert!(source.worktrees()?.is_empty(), "copy failure removes the registration");
        assert!(patterns.is_dir(), "copy failure leaves the source untouched");
        Ok(())
    }

    fn sparse_checkout_matches_git(created: &gix::Repository, expected: &std::path::Path) -> gix_testtools::TestResult {
        use std::fmt::Write;

        let index = created.index()?;
        assert!(
            !index.is_sparse(),
            "sparse checkout can retain a full index while we can't do better"
        );
        let work_dir = created.workdir().expect("new checkout");
        let mut listing = String::new();
        for entry in index.entries() {
            let skip = entry.flags.contains(gix::index::entry::Flags::SKIP_WORKTREE);
            let path = entry.path(&index);
            writeln!(listing, "{} {}", if skip { 'S' } else { 'H' }, path)?;
            let relative_path = gix_path::from_bstr(path)?;
            assert_eq!(
                work_dir.join(&relative_path).exists(),
                !skip,
                "persisted flags agree with materialized files at {path}"
            );
            assert_eq!(
                work_dir.join(&relative_path).exists(),
                expected.join(&relative_path).exists(),
                "Git and gix materialize the same paths at {path}"
            );
            if !skip && entry.mode.is_submodule() {
                assert!(
                    work_dir.join(&relative_path).is_dir(),
                    "included gitlinks materialize as directories at {path}"
                );
            } else if !skip {
                assert_eq!(
                    std::fs::read(work_dir.join(&relative_path))?,
                    std::fs::read(expected.join(&relative_path))?,
                    "Git and gix write identical contents at {path}"
                );
            }
        }
        assert_eq!(
            listing,
            std::fs::read_to_string(expected.with_extension("ls-files.baseline"))?,
            "persisted skip-worktree flags match Git"
        );
        let items = created
            .status(gix::progress::Discard)?
            .into_iter(None)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(items.is_empty(), "gix recognizes a clean sparse checkout: {items:?}");
        // Git status may rewrite the full index as sparse when index.sparse is enabled.
        assert_eq!(
            gix_testtools::git(work_dir, "status --porcelain")?,
            "",
            "Git recognizes a clean sparse checkout"
        );
        Ok(())
    }

    #[test]
    fn worktree_config_is_inherited_before_checkout() -> gix_testtools::TestResult {
        // MSYS sed's text mode would discard CRLF produced before smudge filtering.
        let sed = if cfg!(windows) { "sed -b" } else { "sed" };
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["config-inheritance"],
            gix_testtools::Creation::CopyFromReadOnly,
        )?;
        let mut source = gix::open_opts(fixture.path(), crate::restricted())?;
        let mut config = source.config_file_mut(source.common_dir().join("config"))?;
        config.set_raw_value("extensions.worktreeConfig", "true")?;
        config.set_raw_value("core.autocrlf", "false")?;
        config.commit()?;

        for (name, autocrlf, expected_eol, expected_filter) in [
            ("main", "true", b"hello\r\n".as_slice(), b"main\r\n".as_slice()),
            ("linked", "false", b"hello\n".as_slice(), b"linked\n".as_slice()),
        ] {
            let work_dir = source.workdir().expect("source checkout").to_owned();
            let config_path = source.git_dir().join("config.worktree");
            let mut config = source.config_file_mut(&config_path)?;
            config.set_raw_value("core.autocrlf", autocrlf)?;
            config.set_raw_value("core.bare", "false")?;
            config.set_raw_value("core.worktree", to_unix_separators_on_windows(into_bstr(&work_dir)?))?;
            config.set_raw_value("filter.inherit.smudge", format!("{sed} s/hello/{name}/"))?;
            config.set_raw_value("filter.inherit.clean", format!("{sed} s/{name}/hello/"))?;
            config.set_raw_value("filter.inherit.required", "true")?;
            config.commit()?;
            source.reload()?;
            let original_config = std::fs::read(&config_path)?;

            gix_testtools::git(&work_dir, "worktree add --detach git-created HEAD")?;
            let (created, _) = source.add_worktree(
                work_dir.join("gix-created"),
                gix::worktree::add::Head::Detached(source.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
            for (file, expected) in [("this", expected_eol), ("filtered", expected_filter)] {
                let git_contents = std::fs::read(work_dir.join("git-created").join(file))?;
                assert_eq!(git_contents, expected, "Git applies {name}'s worktree-local settings");
                assert_eq!(
                    std::fs::read(created.workdir().expect("new checkout").join(file))?,
                    git_contents,
                    "checkout inherits {name}'s line endings and filter commands before writing {file}"
                );
            }
            let copied = gix_config::File::from_path_no_includes(
                created.git_dir().join("config.worktree"),
                gix_config::Source::Worktree,
            )?;
            assert!(
                copied.raw_value("core.worktree").is_err(),
                "the source checkout path is excluded"
            );
            assert_eq!(
                copied.boolean("core.bare")?,
                Some(false),
                "an explicit non-bare setting is retained"
            );
            assert_eq!(
                std::fs::read(&config_path)?,
                original_config,
                "copying configuration leaves the source file unchanged"
            );
            assert_eq!(
                gix_testtools::git(created.workdir().expect("new checkout"), "status --porcelain")?,
                "",
                "Git agrees with the checkout and index after applying inherited filters"
            );
            source = created;
        }
        Ok(())
    }

    #[test]
    fn common_attributes_are_applied_during_checkout() -> gix_testtools::TestResult {
        // Preserve the checkout's line endings when the filter runs under MSYS.
        let sed = if cfg!(windows) { "sed -b" } else { "sed" };
        let (mut source, _fixture) = crate::basic_rw_repo()?;
        let mut config = source.config_file_mut(source.common_dir().join("config"))?;
        config.set_raw_value("core.autocrlf", "false")?;
        config.set_raw_value("filter.shared.smudge", format!("{sed} s/hello/shared/"))?;
        config.set_raw_value("filter.shared.clean", format!("{sed} s/shared/hello/"))?;
        config.set_raw_value("filter.shared.required", "true")?;
        config.commit()?;
        source.reload()?;
        std::fs::create_dir_all(source.common_dir().join("info"))?;
        std::fs::write(
            source.common_dir().join("info/attributes"),
            b"this text eol=crlf filter=shared\n",
        )?;

        for caller in ["main", "linked"] {
            let work_dir = source.workdir().expect("source checkout").to_owned();
            gix_testtools::git(&work_dir, "worktree add --detach git-created HEAD")?;
            let (created, _) = source.add_worktree(
                work_dir.join("gix-created"),
                gix::worktree::add::Head::Detached(source.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
            let git_contents = std::fs::read(work_dir.join("git-created/this"))?;
            assert_eq!(
                git_contents, b"shared\r\n",
                "Git applies the common attributes for CRLF conversion and smudge filtering"
            );
            assert_eq!(
                std::fs::read(created.workdir().expect("new checkout").join("this"))?,
                git_contents,
                "checkout from the {caller} worktree uses the common info/attributes like Git"
            );
            assert_eq!(
                gix_testtools::git(created.workdir().expect("new checkout"), "status --porcelain")?,
                "",
                "Git agrees with the checkout and index after applying the common attributes"
            );
            source = created;
        }
        Ok(())
    }

    #[test]
    fn worktree_config_is_optional_but_copy_errors_roll_back() -> gix_testtools::TestResult {
        let (mut repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let source_config = repo.git_dir().join("config.worktree");
        std::fs::write(&source_config, b"[core]\n\tautocrlf = true\n")?;
        let commit_id = repo.head_id()?.detach();
        let (disabled, _) = repo.add_worktree(
            destinations.path().join("disabled"),
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        assert!(
            !disabled.git_dir().join("config.worktree").exists(),
            "a dormant config.worktree file is not copied"
        );

        let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
        config.set_raw_value("extensions.worktreeConfig", "true")?;
        config.commit()?;
        std::fs::remove_file(source_config)?;
        repo.reload()?;
        let (linked, _) = repo.add_worktree(
            destinations.path().join("missing"),
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        assert!(
            !linked.git_dir().join("config.worktree").exists(),
            "an enabled extension does not require a worktree configuration file"
        );

        std::fs::write(linked.git_dir().join("config.worktree"), b"[invalid\n")?;
        let destination = destinations.path().join("rejected");
        let err = linked
            .add_worktree(
                &destination,
                gix::worktree::add::Head::Detached(commit_id),
                gix::progress::Discard,
                &|| false,
            )
            .expect_err("invalid source configuration must not be silently dropped");
        assert!(
            err.to_string()
                .contains("Could not read the source worktree configuration"),
            "parse failures identify the source worktree configuration"
        );
        assert!(
            !destination.exists(),
            "a copy failure removes the new checkout directory"
        );
        assert_eq!(
            repo.worktrees()?.len(),
            2,
            "a copy failure removes the private Git directory"
        );
        Ok(())
    }

    #[test]
    fn relative_links_survive_moving_the_repository_and_worktrees_together() -> gix_testtools::TestResult {
        use std::fs;

        let (repo, _fixture) = crate::basic_rw_repo()?;
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let group = tmp.path().join("group");
        fs::create_dir(&group)?;
        let main_path = repo.workdir().expect("non-bare fixture").to_owned();
        drop(repo);
        fs::rename(main_path, group.join("main"))?;
        let mut repo = gix::open_opts(group.join("main"), crate::restricted())?;
        let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
        config.set_raw_value("worktree.useRelativePaths", "true")?;
        config.commit()?;
        repo.reload()?;
        let commit_id = repo.head_id()?.detach();
        let (linked, _) = repo.add_worktree(
            group.join("linked"),
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        assert_eq!(
            fs::read_to_string(linked.git_dir().join("gitdir"))?,
            "../../../../linked/.git\n",
            "the backlink is relative to the private Git directory"
        );
        assert_eq!(
            fs::read_to_string(group.join("linked/.git"))?,
            "gitdir: ../main/.git/worktrees/linked\n",
            "the forward link is relative to the worktree"
        );
        assert_eq!(
            linked.config_snapshot().integer("core.repositoryFormatVersion"),
            Some(1)
        );
        assert_eq!(
            linked.config_snapshot().boolean("extensions.relativeWorktrees"),
            Some(true)
        );

        // Adding from a linked worktree must update/use the shared configuration too.
        linked.add_worktree(
            group.join("another"),
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        drop(linked);
        drop(repo);
        let moved = tmp.path().join("moved");
        fs::rename(&group, &moved)?;
        let repo = gix::open_opts(moved.join("main"), crate::restricted())?;
        assert_eq!(
            repo.worktrees()?.len(),
            2,
            "both worktrees remain registered after moving"
        );
        for proxy in repo.worktrees()? {
            assert!(
                !proxy.is_prunable(),
                "relative backlinks still locate the moved worktrees"
            );
            let linked = proxy.into_repo()?;
            assert_eq!(linked.head_id()?.detach(), commit_id);
            assert_eq!(
                gix::open(linked.workdir().expect("linked checkout"))?
                    .head_id()?
                    .detach(),
                commit_id
            );
            // Container CI can have older Git too; always exercise gix above.
            if *gix_testtools::GIT_VERSION >= (2, 48, 0) {
                assert_eq!(
                    gix_testtools::git(linked.workdir().expect("linked checkout"), "status --porcelain")?,
                    "",
                    "Git can use the moved checkout and index without repair"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn relative_worktrees_extension_does_not_enable_relative_links_by_itself() -> gix_testtools::TestResult {
        let (mut repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
        config.set_raw_value("core.repositoryFormatVersion", "1")?;
        config.set_raw_value("extensions.relativeWorktrees", "true")?;
        config.commit()?;
        repo.reload()?;
        for (name, setting) in [("unset", None), ("false", Some("false"))] {
            if let Some(setting) = setting {
                repo.config_snapshot_mut()
                    .set_raw_value("worktree.useRelativePaths", setting)?;
            }
            let (linked, _) = repo.add_worktree(
                destinations.path().join(name),
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
            assert_eq!(
                std::fs::read_to_string(linked.git_dir().join("gitdir"))?,
                format!(
                    "{}\n",
                    to_unix_separators_on_windows(into_bstr(linked.workdir().expect("linked checkout").join(".git"))?)
                ),
                "the extension records compatibility; the worktree setting controls new links"
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_repository_format_versions_reject_relative_worktrees() -> gix_testtools::TestResult {
        use gix::config::tree::Core;
        use gix_error::MetadataValue;

        let (mut repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("rejected");
        let commit_id = repo.head_id()?.detach();
        repo.config_snapshot_mut()
            .set_raw_value("worktree.useRelativePaths", "true")?;
        let config_path = repo.common_dir().join("config");
        for value in ["-1", "2", "bogus"] {
            // Simulate a disk change after opening so `add_worktree()` must validate the version itself.
            let mut config = repo.config_file_mut(&config_path)?;
            config.set_raw_value(Core::REPOSITORY_FORMAT_VERSION, value)?;
            config.commit()?;
            let before = std::fs::read(&config_path)?;
            let err = repo
                .add_worktree(
                    &destination,
                    gix::worktree::add::Head::Detached(commit_id),
                    gix::progress::Discard,
                    &|| false,
                )
                .expect_err("relative worktrees require a supported repository format version");
            assert_eq!(
                err.is_unsupported(),
                value == "2",
                "future formats require another implementation: {err:?}"
            );
            assert_eq!(
                err.is_validation(),
                value != "2",
                "negative or malformed versions are invalid input: {err:?}"
            );
            let metadata = err
                .metadata()
                .find(|metadata| metadata.contains_key("key"))
                .expect("the format-version key provides the validation error");
            assert_eq!(
                metadata.get("key"),
                Some(&MetadataValue::from("core.repositoryFormatVersion")),
                "validation identifies the invalid configuration key"
            );
            assert!(!destination.exists(), "invalid configuration rolls back the worktree");
            assert!(
                repo.worktrees()?.is_empty(),
                "invalid configuration rolls back the private Git directory"
            );
            assert_eq!(
                std::fs::read(&config_path)?,
                before,
                "an unsupported format is not upgraded or otherwise rewritten"
            );
        }
        Ok(())
    }

    #[test]
    fn failed_relative_config_update_rolls_back_worktree_addition() -> gix_testtools::TestResult {
        for (scenario, lock_config) in [
            ("relative-config-lock", true),
            ("relative-config-unknown-extension", false),
        ] {
            let fixture = gix_testtools::scripted_fixture_writable_with_args(
                "make_worktree_add_repos.sh",
                [scenario],
                gix_testtools::Creation::CopyFromReadOnly,
            )?;
            let mut repo = gix::open_opts(fixture.path(), crate::restricted())?;
            let destinations = gix_testtools::tempfile::TempDir::new()?;
            let config_path = repo.common_dir().join("config");
            let before = std::fs::read(&config_path)?;
            repo.config_snapshot_mut()
                .set_raw_value("worktree.useRelativePaths", "true")?;
            repo.config_snapshot_mut()
                .set_raw_value("core.configLockTimeout", "0")?;
            let lock = lock_config.then(|| repo.config_file_mut(&config_path)).transpose()?;
            let destination = destinations.path().join("rejected");
            let err = repo
                .add_worktree(
                    &destination,
                    gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                    gix::progress::Discard,
                    &|| false,
                )
                .expect_err("the shared config cannot safely be updated");
            if lock_config {
                assert!(
                    err.to_string()
                        .contains("Could not enable relative worktrees in the shared configuration"),
                    "the config lock failure is reported: {err:?}"
                );
            } else {
                assert!(
                    err.is_unsupported(),
                    "the format version rejects the extension: {err:?}"
                );
                assert_eq!(
                    err.metadata().find_map(|metadata| metadata.get("extension")),
                    Some(&gix_error::MetadataValue::from("futureExtension")),
                    "the centralized validation identifies the unsupported extension"
                );
            }
            assert!(!destination.exists(), "failed configuration removes the new worktree");
            assert!(
                repo.worktrees()?.is_empty(),
                "failed configuration removes the private Git directory"
            );
            assert_eq!(
                std::fs::read(&config_path)?,
                before,
                "the original config remains intact"
            );
            drop(lock);
        }
        Ok(())
    }

    #[test]
    fn attached_and_detached_worktrees_are_checked_out_and_recognized_by_git() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let commit_id = repo.head_id()?.detach();
        let topic = branch("topic");
        repo.reference(
            topic.clone(),
            commit_id,
            PreviousValue::MustNotExist,
            "create worktree test branch",
        )?;

        let attached_path = destinations.path().join("attached");
        let (attached, attached_outcome) = repo.add_worktree(
            &attached_path,
            gix::worktree::add::Head::Attached(topic.clone()),
            gix::progress::Discard,
            &|| false,
        )?;
        assert_eq!(attached.head_name()?, Some(topic));
        assert_eq!(attached.head_id()?.detach(), commit_id);
        assert!(attached_outcome.files_updated > 0, "the target tree was checked out");
        assert!(attached_path.join("this").is_file(), "tracked files are present");
        assert!(!attached.index()?.entries().is_empty(), "the linked index was written");
        assert_eq!(
            gix_testtools::git(&attached_path, "status --porcelain")?,
            "",
            "the checkout and its index agree"
        );

        let detached_path = destinations.path().join("detached");
        let (detached, _) = repo.add_worktree(
            &detached_path,
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        assert_eq!(detached.head_name()?, None);
        assert_eq!(detached.head_id()?.detach(), commit_id);

        let listing = gix_testtools::git(repo.workdir().expect("non-bare fixture"), "worktree list --porcelain")?;
        for (kind, path) in [("attached", &attached_path), ("detached", &detached_path)] {
            let path = gix_path::realpath(path)?;
            assert!(
                listing.contains(to_unix_separators_on_windows(into_bstr(path)?).to_str()?),
                "Git recognizes the {kind} worktree"
            );
        }
        Ok(())
    }

    #[test]
    fn linked_worktree_cannot_check_out_a_branch_occupied_in_any_worktree() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        assert_eq!(
            repo.worktrees_including_main()?.collect::<gix::Result<Vec<_>>>()?,
            vec![repo.clone()],
            "the main repository is listed even without linked worktrees"
        );
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let topic = branch("topic");
        repo.reference(
            topic.clone(),
            repo.head_id()?,
            PreviousValue::MustNotExist,
            "create worktree test branch",
        )?;
        let (linked, _) = repo.add_worktree(
            destinations.path().join("linked"),
            gix::worktree::add::Head::Attached(topic),
            gix::progress::Discard,
            &|| false,
        )?;
        let linked_dir = linked.workdir().expect("linked checkout");
        let destination = destinations.path().join("rejected");

        for (name, worktree_dir) in [
            ("main", repo.workdir().expect("non-bare fixture")),
            ("topic", linked_dir),
        ] {
            let git_err = gix_testtools::git(linked_dir, &format!("worktree add ../rejected {name}"))
                .expect_err("Git rejects a branch already checked out in either worktree");
            assert!(
                git_err.to_string().contains("already"),
                "Git reports that the branch is occupied: {git_err}"
            );
            let expected_dirs = vec![linked.realpath(worktree_dir)?];
            let name = branch(name);
            let err = linked
                .add_worktree(
                    &destination,
                    gix::worktree::add::Head::Attached(name.clone()),
                    gix::progress::Discard,
                    &|| false,
                )
                .expect_err("branches checked out in the main or linked worktree are protected");
            assert!(
                matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::CheckedOut { name: actual, worktree_dirs })
                    if actual == &name && worktree_dirs == &expected_dirs),
                "the occupied branch and its single checkout are reported: {err:?}"
            );
            let err = linked
                .clone()
                .delete_local_branches([name.clone()])
                .expect_err("branch deletion uses the same complete worktree listing");
            assert!(
                matches!(err.downcast_any_ref::<gix::repository::branch::delete::CheckedOutError>(), Some(gix::repository::branch::delete::CheckedOutError { name: actual, worktree_dirs })
                    if actual == &name && worktree_dirs == &expected_dirs),
                "branch deletion protects the same single checkout: {err:?}"
            );
            assert!(!destination.exists(), "branch validation leaves the destination absent");
        }
        assert_eq!(repo.worktrees()?.len(), 1, "no extra worktree was registered");
        Ok(())
    }

    #[test]
    fn lock_suffix_only_destination_names_match_git() -> gix_testtools::TestResult {
        let (source, _fixture) = crate::basic_rw_repo()?;
        let work_dir = source.workdir().expect("source checkout");
        gix_testtools::git(work_dir, "worktree add --detach git/.lock.lock HEAD")?;
        let git_work_dir = work_dir.join("git/.lock.lock");
        let git_contents = std::fs::read(git_work_dir.join("this"))?;
        let git_repo = gix::open_opts(&git_work_dir, crate::restricted())?;
        assert_eq!(
            git_repo.git_dir().file_name(),
            Some("-lock".as_ref()),
            "Git rewrites the leading dot before stripping repeated lock suffixes"
        );
        drop(git_repo);
        gix_testtools::git(work_dir, "worktree remove git/.lock.lock")?;

        let destination = work_dir.join("gix/.lock.lock");
        let (created, _) = source.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(source.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        assert_eq!(
            created.git_dir().file_name(),
            Some("-lock".as_ref()),
            "the private Git directory uses the same non-empty ID as Git"
        );
        assert_eq!(
            std::fs::read(destination.join("this"))?,
            git_contents,
            "checkout succeeds at the requested destination"
        );
        assert_eq!(
            gix_testtools::git(&destination, "status --porcelain")?,
            "",
            "Git agrees with the checkout and index"
        );
        Ok(())
    }

    #[test]
    fn attached_worktrees_ignore_reference_namespaces_like_git() -> gix_testtools::TestResult {
        for (namespace, from_config) in [("foo", false), ("foo/bar", true)] {
            let (mut source, _fixture) = crate::basic_rw_repo()?;
            let work_dir = source.workdir().expect("source checkout").to_owned();
            let commit_id = source.head_id()?.detach();
            let namespaced_commit_id = source
                .head_commit()?
                .parent_ids()
                .next()
                .expect("the fixture has two commits with different trees")
                .detach();
            let topic = branch("topic");
            source.reference(topic.clone(), commit_id, PreviousValue::MustNotExist, "create topic")?;
            source.set_namespace(namespace)?;
            for name in ["main", "topic", "only-namespaced"] {
                source.reference(
                    branch(name),
                    namespaced_commit_id,
                    PreviousValue::MustNotExist,
                    "create namespaced branch",
                )?;
            }
            if from_config {
                let mut config = source.config_file_mut(source.common_dir().join("config"))?;
                config.set_raw_value("gitoxide.core.refsNamespace", namespace)?;
                config.commit()?;
                source.reload()?;
            }

            gix_testtools::git(
                &work_dir,
                &format!("--namespace={namespace} worktree add git-created topic"),
            )?;
            let git_work_dir = work_dir.join("git-created");
            let git_contents = std::fs::read(git_work_dir.join("this"))?;
            assert_eq!(
                gix_testtools::git(&git_work_dir, "rev-parse HEAD")?.trim(),
                commit_id.to_string(),
                "Git selects the default namespace even when the namespaced branch has another commit"
            );
            gix_testtools::git(&work_dir, "worktree remove git-created")?;

            let (created, _) = source.add_worktree(
                work_dir.join("gix-created"),
                gix::worktree::add::Head::Attached(topic.clone()),
                gix::progress::Discard,
                &|| false,
            )?;
            assert_eq!(
                std::fs::read(created.workdir().expect("new checkout").join("this"))?,
                git_contents,
                "the checkout uses the same default-namespace tree as Git"
            );
            assert!(
                created.namespace().is_none(),
                "the returned repository uses its physical HEAD"
            );
            assert_eq!(created.head_id()?, commit_id, "HEAD agrees with the checked-out tree");
            assert_eq!(
                created.head_name()?,
                Some(topic.clone()),
                "HEAD stays on the default branch"
            );
            assert_eq!(
                gix_testtools::git(created.workdir().expect("new checkout"), "status --porcelain")?,
                "",
                "the new worktree has no staged or unstaged changes"
            );
            assert_eq!(
                source.find_reference(topic.as_ref())?.id(),
                namespaced_commit_id,
                "the source repository retains its namespace"
            );

            for name in ["main", "topic", "only-namespaced"] {
                gix_testtools::git(
                    &work_dir,
                    &format!("--namespace={namespace} worktree add rejected {name}"),
                )
                .expect_err("Git rejects occupied branches and branches that only exist in a namespace");
                let err = source
                    .add_worktree(
                        work_dir.join("rejected"),
                        gix::worktree::add::Head::Attached(branch(name)),
                        gix::progress::Discard,
                        &|| false,
                    )
                    .expect_err("validation uses the default namespace like Git");
                assert!(
                    match name {
                        "only-namespaced" => err.to_string().contains("The local branch could not be found"),
                        _ => matches!(
                            err.downcast_any_ref::<gix::worktree::add::Error>(),
                            Some(gix::worktree::add::Error::CheckedOut { .. })
                        ),
                    },
                    "{name}: the default namespace determines whether a branch is missing or occupied: {err:?}"
                );
                assert!(
                    !work_dir.join("rejected").exists(),
                    "validation leaves the destination absent"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn separate_git_dir_preserves_main_worktree_and_its_occupied_branch() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_add_repos.sh",
            ["separate-git-dir"],
            gix_testtools::Creation::Execute,
        )?;
        let work_dir = gix_path::realpath(fixture.path().join("main"))?;
        let mut repo = gix::open_opts(&work_dir, crate::restricted())?;
        let commit_id = repo.head_id()?.detach();
        let name = branch("main");
        let destination = fixture.path().join("rejected");

        for command in ["worktree add ../rejected main", "branch -D main"] {
            gix_testtools::git(&work_dir, command)
                .expect_err("Git protects the main worktree's branch with a separate Git directory");
        }
        let err = repo
            .add_worktree(
                &destination,
                gix::worktree::add::Head::Attached(name.clone()),
                gix::progress::Discard,
                &|| false,
            )
            .expect_err("the main worktree's branch cannot be checked out twice");
        let expected_dirs = vec![work_dir.clone()];
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::CheckedOut { name: actual, worktree_dirs })
                if actual == &name && worktree_dirs == &expected_dirs),
            "the occupied branch reports its known main worktree: {err:?}"
        );
        let err = repo
            .delete_local_branches([name.clone()])
            .expect_err("the main worktree's checked-out branch cannot be deleted");
        assert!(
            matches!(err.downcast_any_ref::<gix::repository::branch::delete::CheckedOutError>(), Some(gix::repository::branch::delete::CheckedOutError { name: actual, worktree_dirs })
                if actual == &name && worktree_dirs == &expected_dirs),
            "branch deletion protects the same main worktree: {err:?}"
        );
        assert_eq!(repo.head_id()?, commit_id, "the checked-out branch is unchanged");
        assert!(!destination.exists(), "rejection leaves the destination absent");

        let repositories = repo.worktrees_including_main()?.collect::<gix::Result<Vec<_>>>()?;
        assert_eq!(repositories.len(), 1, "only the main repository is registered");
        assert_eq!(
            repositories[0].workdir(),
            Some(work_dir.as_path()),
            "enumeration preserves the worktree known from its .git file"
        );
        assert_eq!(
            repo.main_repo()?.workdir(),
            Some(work_dir.as_path()),
            "requesting the already-open main repository preserves its worktree"
        );
        Ok(())
    }

    #[test]
    fn adds_a_worktree_from_a_bare_parent() -> gix_testtools::TestResult {
        let Some(fixture) = gix_testtools::scripted_fixture_writable_with_args_with_git_version(
            "make_worktree_repo.sh",
            ["bare"],
            gix_testtools::Creation::CopyFromReadOnly,
            |version| version >= (2, 31, 0),
        )?
        else {
            return Ok(());
        };
        let mut repo = gix::open_opts(fixture.path().join("repo.git"), crate::restricted())?;
        assert!(repo.is_bare(), "the parent repository has no main worktree");
        let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
        config.set_raw_value("extensions.worktreeConfig", "true")?;
        // With worktree config enabled, the bare setting belongs only to the main repository's config.worktree.
        config.raw_values_mut("core.bare")?.delete_all();
        config.commit()?;
        let mut config = repo.config_file_mut(repo.git_dir().join("config.worktree"))?;
        config.set_raw_value("core.bare", "true")?;
        config.set_raw_value("core.autocrlf", "true")?;
        config.commit()?;
        repo.reload()?;
        gix_testtools::git(repo.git_dir(), "worktree add --detach ../git-added-from-bare HEAD")?;
        let destination = fixture.path().join("added-from-bare");
        let main = branch("main");

        let (worktree, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Attached(main.clone()),
            gix::progress::Discard,
            &|| false,
        )?;

        assert_eq!(worktree.head_name()?, Some(main));
        assert_eq!(worktree.workdir(), Some(gix_path::realpath(&destination)?.as_path()));
        let copied = gix_config::File::from_path_no_includes(
            worktree.git_dir().join("config.worktree"),
            gix_config::Source::Worktree,
        )?;
        assert_eq!(copied.boolean("core.bare")?, None, "a true bare setting is excluded");
        let git_contents = std::fs::read(fixture.path().join("git-added-from-bare/a"))?;
        assert_eq!(
            git_contents, b"hello\r\n",
            "Git inherits the bare source's line-ending settings"
        );
        assert_eq!(
            std::fs::read(destination.join("a"))?,
            git_contents,
            "checkout from a bare parent applies the same inherited settings as Git"
        );
        assert_eq!(gix_testtools::git(&destination, "status --porcelain")?, "");
        Ok(())
    }

    #[test]
    fn validation_failures_leave_the_destination_absent() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("rejected");
        let main = branch("main");

        let err = repo
            .add_worktree(
                &destination,
                gix::worktree::add::Head::Attached(main.clone()),
                gix::progress::Discard,
                &|| false,
            )
            .expect_err("the main branch is already checked out");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::CheckedOut { name, .. }) if name == &main),
            "the checked-out branch is identified"
        );
        assert!(
            err.is_conflict(),
            "branch occupancy requires reconciling worktree state"
        );
        assert!(!destination.exists(), "validation happens before creating files");

        let err = repo
            .add_worktree(
                &destination,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| true,
            )
            .expect_err("an already-interrupted operation does no work");
        assert!(matches!(
            err.downcast_any_ref::<gix::worktree::add::Error>(),
            Some(gix::worktree::add::Error::Interrupted)
        ));
        assert!(err.is_cancelled(), "observed cancellation tells callers to stop");
        assert!(!destination.exists(), "interruption leaves no destination behind");

        std::fs::create_dir(&destination)?;
        std::fs::write(destination.join("keep"), b"user data")?;
        let err = repo
            .add_worktree(
                &destination,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )
            .expect_err("a non-empty destination is rejected");
        assert!(
            err.to_string().contains("Could not prepare the linked worktree"),
            "non-empty destinations fail during worktree preparation"
        );
        assert_eq!(
            std::fs::read(destination.join("keep"))?,
            b"user data",
            "a failed addition preserves existing destination contents"
        );
        Ok(())
    }

    #[test]
    fn registered_destinations_are_rejected_even_when_missing_or_empty() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("registered");
        let commit_id = repo.head_id()?.detach();
        repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;

        std::fs::remove_dir_all(&destination)?;
        for exists in [false, true] {
            if exists {
                std::fs::create_dir(&destination)?;
            }
            let err = repo
                .add_worktree(
                    &destination,
                    gix::worktree::add::Head::Detached(commit_id),
                    gix::progress::Discard,
                    &|| false,
                )
                .expect_err("registered destinations cannot be reused");
            assert!(
                matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::DestinationRegistered { destination: actual }) if actual == &destination),
                "the registered destination is identified"
            );
        }

        let case_variant = destination.with_file_name("REGISTERED");
        if case_variant.exists() {
            let err = repo
                .add_worktree(
                    &case_variant,
                    gix::worktree::add::Head::Detached(commit_id),
                    gix::progress::Discard,
                    &|| false,
                )
                .expect_err("filesystem-equivalent casing cannot bypass registration");
            assert!(
                matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::DestinationRegistered { destination }) if destination == &case_variant),
                "the caller's case variant is identified"
            );
        }
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn registered_destinations_are_matched_through_symlinked_parents() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let actual_parent = destinations.path().join("actual");
        let linked_parent = destinations.path().join("linked");
        std::fs::create_dir(&actual_parent)?;
        std::os::unix::fs::symlink(&actual_parent, &linked_parent)?;
        let destination = actual_parent.join("registered");
        let commit_id = repo.head_id()?.detach();
        repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(commit_id),
            gix::progress::Discard,
            &|| false,
        )?;
        std::fs::remove_dir_all(&destination)?;

        let alias = linked_parent.join("registered");
        let err = repo
            .add_worktree(
                &alias,
                gix::worktree::add::Head::Detached(commit_id),
                gix::progress::Discard,
                &|| false,
            )
            .expect_err("registered destinations are compared by their real paths");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::add::Error>(), Some(gix::worktree::add::Error::DestinationRegistered { destination }) if destination == &alias),
            "the alias supplied by the caller is identified"
        );
        Ok(())
    }

    fn branch(name: &str) -> FullName {
        format!("refs/heads/{name}").try_into().expect("valid test branch name")
    }
}

#[cfg(feature = "worktree-mutation")]
mod remove {
    #[test]
    fn unlink_preserves_dirty_files_and_other_worktree_registrations() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let work_dir = repo.workdir().expect("main checkout");
        let destination = work_dir.join("unlink-me");
        let (linked, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &AtomicBool::default(),
        )?;
        std::fs::write(destination.join("a"), b"modified tracked content")?;
        std::fs::create_dir(destination.join("nested"))?;
        std::fs::write(destination.join("nested/keep"), b"untracked contents")?;
        let missing = repo.register_worktree(
            work_dir.join("missing"),
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            &AtomicBool::default(),
        )?;
        std::fs::remove_dir_all(missing.workdir().expect("linked checkout"))?;

        repo.unlink_worktree(&destination, gix::worktree::remove::Force::Never)?;
        assert_eq!(
            std::fs::read(destination.join("a"))?,
            b"modified tracked content",
            "unlinking preserves modified tracked files"
        );
        assert_eq!(
            std::fs::read(destination.join("nested/keep"))?,
            b"untracked contents",
            "unlinking preserves untracked directories"
        );
        assert!(
            !destination.join(".git").exists(),
            "only the worktree link is removed from the checkout"
        );
        assert!(
            !linked.git_dir().exists(),
            "the selected private administration is removed"
        );
        assert!(
            missing.git_dir().is_dir(),
            "unlinking never prunes unrelated missing worktrees"
        );
        let listed = gix_testtools::git(work_dir, "worktree list --porcelain")?;
        assert!(
            !listed.contains("unlink-me"),
            "Git no longer lists the unlinked worktree"
        );
        assert!(
            listed.contains("missing"),
            "Git still lists unrelated stale registrations"
        );
        Ok(())
    }

    #[test]
    fn unlink_rejects_foreign_links_and_respects_locks() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destination = repo.workdir().expect("main checkout").join("linked");
        let linked = repo.register_worktree(
            &destination,
            gix::worktree::add::Head::Unborn("refs/custom/unborn".try_into()?),
            &AtomicBool::default(),
        )?;
        let original_link = std::fs::read(destination.join(".git"))?;
        let proxy = repo.worktree_proxy_by_id("linked")?.expect("registered worktree");
        proxy.set_lock(Some("retain registration".into()))?;
        for force in [
            gix::worktree::remove::Force::Never,
            gix::worktree::remove::Force::DiscardChanges,
        ] {
            let err = repo
                .unlink_worktree(&destination, force)
                .expect_err("unlinking respects worktree locks");
            assert!(err.is_conflict(), "the retained lock is reported as a conflict");
        }
        std::fs::write(
            destination.join(".git"),
            format!("gitdir: {}\n", repo.git_dir().display()),
        )?;
        repo.unlink_worktree(&destination, gix::worktree::remove::Force::OverrideLock)
            .expect_err("overriding locks never bypasses link validation");
        assert!(
            linked.git_dir().is_dir(),
            "a foreign link preserves the selected registration"
        );
        std::fs::write(destination.join(".git"), original_link)?;
        proxy.unlink(gix::worktree::remove::Force::OverrideLock)?;
        assert!(
            destination.is_dir(),
            "overriding a lock still retains the checkout directory"
        );
        assert!(!linked.git_dir().exists(), "the selected registration is unlinked");
        Ok(())
    }

    #[test]
    fn unlink_cleans_missing_links_and_rejects_the_main_worktree() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destination = repo.workdir().expect("main checkout").join("linked");
        for missing_directory in [false, true] {
            let linked = repo.register_worktree(
                &destination,
                gix::worktree::add::Head::Unborn("refs/custom/unborn".try_into()?),
                &AtomicBool::default(),
            )?;
            if missing_directory {
                std::fs::remove_dir_all(&destination)?;
            } else {
                std::fs::remove_file(destination.join(".git"))?;
                std::fs::write(destination.join("keep"), b"caller contents")?;
            }
            repo.prepare_remove_worktree(&destination)?
                .unlink(gix::worktree::remove::Force::Never)?;
            assert!(
                !linked.git_dir().exists(),
                "missing checkout links still allow removing stale registration"
            );
            if !missing_directory {
                assert_eq!(
                    std::fs::read(destination.join("keep"))?,
                    b"caller contents",
                    "unlinking preserves the remaining checkout"
                );
            }
        }
        repo.unlink_worktree(
            repo.workdir().expect("main checkout"),
            gix::worktree::remove::Force::OverrideLock,
        )
        .expect_err("the main worktree cannot be unlinked");
        assert!(repo.git_dir().is_dir(), "main Git metadata is retained");
        Ok(())
    }

    /// Writes once after each removal root has been scanned, through its existing progress API.
    struct LateWriter {
        name: String,
        roots: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, std::path::PathBuf>>>,
        discard: gix::progress::Discard,
    }
    impl gix::progress::Count for LateWriter {
        fn set(&self, step: usize) {
            self.discard.set(step);
        }
        fn step(&self) -> usize {
            self.discard.step()
        }
        fn inc_by(&self, step: usize) {
            self.discard.inc_by(step);
        }
        fn counter(&self) -> gix::progress::StepShared {
            self.discard.counter()
        }
    }
    impl gix::progress::Progress for LateWriter {
        fn init(&mut self, _: Option<usize>, _: Option<gix::progress::Unit>) {
            if let Some(root) = self.roots.lock().expect("unpoisoned writer state").remove(&self.name) {
                std::fs::write(root.join("late-write"), b"written after scan").expect("root is present after scan");
            }
        }
        fn set_name(&mut self, name: String) {
            self.name = name;
        }
        fn name(&self) -> Option<String> {
            Some(self.name.clone())
        }
        fn id(&self) -> gix::progress::Id {
            gix::progress::UNKNOWN
        }
        fn message(&self, _: gix::progress::MessageLevel, _: String) {}
    }
    impl gix::progress::NestedProgress for LateWriter {
        type SubProgress = Self;
        fn add_child(&mut self, name: impl Into<String>) -> Self {
            Self {
                name: name.into(),
                roots: self.roots.clone(),
                discard: gix::progress::Discard,
            }
        }
        fn add_child_with_id(&mut self, name: impl Into<String>, _: gix::progress::Id) -> Self {
            self.add_child(name)
        }
    }

    #[test]
    fn late_writes_to_both_roots_require_and_succeed_with_default_retries() -> gix_testtools::TestResult {
        use std::sync::{Arc, Mutex};
        for max_retries in [0, gix::worktree::remove::Options::default().max_retries] {
            let (repo, _fixture) = crate::basic_rw_repo()?;
            let destinations = gix_testtools::tempfile::TempDir::new()?;
            let path = destinations.path().join("late-writes");
            let (linked, _) = repo.add_worktree(
                &path,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
            let git_dir = linked.git_dir().to_owned();
            let roots = Arc::new(Mutex::new(std::collections::HashMap::from([
                ("remove worktree".to_owned(), path.clone()),
                ("remove administration".to_owned(), git_dir.clone()),
            ])));
            let result = repo
                .prepare_remove_worktree(&path)?
                .options(gix::worktree::remove::Options {
                    max_retries,
                    ..Default::default()
                })
                .remove(
                    gix::worktree::remove::Force::DiscardChanges,
                    LateWriter {
                        name: String::new(),
                        roots: roots.clone(),
                        discard: gix::progress::Discard,
                    },
                );
            assert!(
                roots.lock().expect("unpoisoned state").is_empty(),
                "both roots received a late write"
            );
            if max_retries == 0 {
                assert!(
                    result.is_err(),
                    "one-pass removal cannot delete files absent from its scan"
                );
                assert!(
                    path.join("late-write").exists() && git_dir.join("late-write").exists(),
                    "both roots retain late writes without retries"
                );
                std::fs::remove_dir_all(&git_dir)?;
            } else {
                result?;
                assert!(
                    !path.exists() && !git_dir.exists(),
                    "default retries remove both roots after bounded writes"
                );
            }
        }
        Ok(())
    }

    use gix::{
        refs::{FullName, transaction::PreviousValue},
        worktree::remove::Force,
    };

    #[test]
    fn rejects_empty_targets() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let err = repo
            .remove_worktree("", Force::Never, gix::progress::Discard)
            .expect_err("an empty target cannot select a worktree");
        assert!(
            matches!(
                err.downcast_any_ref::<gix::worktree::remove::Error>(),
                Some(gix::worktree::remove::Error::EmptyTarget)
            ),
            "an empty target retains its typed error"
        );
        assert!(err.is_validation(), "an empty target is invalid input");
        Ok(())
    }

    #[test]
    fn removes_worktrees_from_a_repository_opened_with_a_relative_path() -> gix_testtools::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (source, _fixture) = crate::basic_rw_repo()?;
        let elsewhere = gix_testtools::tempfile::TempDir::new()?;
        let _cwd = gix_testtools::set_current_dir(source.workdir().expect("non-bare fixture"))?;
        let mut repo = gix::open_opts(".", crate::restricted())?;
        let destination = repo.current_dir().join("linked");
        for relative_links in [false, true] {
            repo.config_snapshot_mut().set_raw_value(
                "worktree.useRelativePaths",
                if relative_links { "true" } else { "false" },
            )?;
            let commit_id = repo.head_id()?.detach();
            let (linked, _) = {
                let _moved_cwd = gix_testtools::set_current_dir(elsewhere.path())?;
                repo.add_worktree(
                    "linked",
                    gix::worktree::add::Head::Detached(commit_id),
                    gix::progress::Discard,
                    &|| false,
                )?
            };
            assert_eq!(
                linked.realpath(linked.workdir().expect("linked worktree"))?,
                destination,
                "relative destinations use the opening CWD"
            );
            let private_git_dir = linked.git_dir().to_owned();
            drop(linked);
            let proxy = repo.worktrees()?.pop().expect("one linked worktree was registered");
            assert!(
                repo.git_dir_original().is_relative(),
                "the parent repository's private Git directory needs an absolute base"
            );
            assert!(
                proxy.git_dir().is_absolute() && proxy.base()?.is_absolute(),
                "proxies anchor relative paths to the repository CWD"
            );
            std::fs::write(private_git_dir.join("locked"), b"keep this worktree\n")?;
            let _moved_cwd = gix_testtools::set_current_dir(elsewhere.path())?;

            assert_eq!(
                repo.worktree_proxy_by_id(proxy.id()?)?
                    .expect("registration lookup uses the repository CWD")
                    .git_dir(),
                proxy.git_dir(),
                "looking up a proxy before or after changing CWD locates the same registration"
            );
            let err = proxy
                .clone()
                .remove(Force::DiscardChanges, gix::progress::Discard)
                .expect_err("changing CWD cannot bypass a worktree lock");
            assert!(
                matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::Locked { reason: Some(reason), .. }) if reason == "keep this worktree"),
                "the lock and its reason are read relative to the repository CWD: {err:?}"
            );
            std::fs::remove_file(private_git_dir.join("locked"))?;

            proxy.remove(Force::Never, gix::progress::Discard)?;

            assert!(!destination.exists(), "the checkout was removed");
            assert!(!private_git_dir.exists(), "the private Git directory was removed");
        }
        Ok(())
    }

    #[test]
    fn resolves_registered_paths_after_changing_current_directory() -> gix_testtools::TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (source, _fixture) = crate::basic_rw_repo()?;
        let _cwd = gix_testtools::set_current_dir(source.workdir().expect("non-bare fixture"))?;
        let mut repo = gix::open_opts(".", crate::restricted())?;
        repo.config_snapshot_mut()
            .set_raw_value("worktree.useRelativePaths", "true")?;
        let first_path = repo.current_dir().join("one/shared");
        let second_path = repo.current_dir().join("two/shared");
        for destination in [&first_path, &second_path] {
            repo.add_worktree(
                destination,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
        }
        let linked = gix::open_opts("one/shared", crate::restricted())?;
        let _moved_cwd = gix_testtools::set_current_dir(first_path.parent().expect("nested checkout"))?;
        let relative_target = std::path::Path::new("one/../one/shared");

        for repo in [&repo, &linked] {
            for target in [first_path.as_path(), relative_target] {
                let target = repo.prepare_remove_worktree(target)?;
                assert_eq!(
                    target.base().canonicalize()?,
                    first_path.canonicalize()?,
                    "absolute and relative exact paths select the registered checkout after changing CWD"
                );
                assert_eq!(
                    target.repository()?.head_id()?,
                    source.head_id()?,
                    "the selected repository remains inspectable after changing CWD"
                );
            }
            let err = repo
                .prepare_remove_worktree("shared")
                .err()
                .expect("changing the process CWD must not disambiguate a suffix");
            assert!(
                matches!(
                    err.downcast_any_ref::<gix::worktree::remove::Error>(),
                    Some(gix::worktree::remove::Error::Ambiguous { .. })
                ),
                "the process CWD does not break the suffix tie: {err:?}"
            );
            let err = repo
                .remove_worktree(repo.current_dir(), Force::OverrideLock, gix::progress::Discard)
                .expect_err("the main worktree is still recognized after changing CWD");
            assert!(
                matches!(
                    err.downcast_any_ref::<gix::worktree::remove::Error>(),
                    Some(gix::worktree::remove::Error::MainWorktree { .. })
                ),
                "the main worktree path is resolved against the repository CWD: {err:?}"
            );
        }

        repo.remove_worktree(relative_target, Force::Never, gix::progress::Discard)?;
        assert!(
            !first_path.exists(),
            "the exact match from the repository CWD was removed"
        );
        assert!(second_path.exists(), "the other suffix match remains");
        Ok(())
    }

    #[test]
    fn removes_a_clean_worktree_by_suffix_without_deleting_its_branch() -> gix_testtools::TestResult {
        let (mut repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("nested/topic-checkout");
        let topic = branch("remove-topic");
        repo.reference(
            topic.clone(),
            repo.head_id()?.detach(),
            PreviousValue::MustNotExist,
            "create worktree removal test branch",
        )?;
        let (linked, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Attached(topic.clone()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = linked.git_dir().to_owned();
        drop(linked);
        let malformed = repo.common_dir().join("worktrees/malformed");
        std::fs::create_dir(&malformed)?;
        std::fs::write(malformed.join("gitdir"), b"not a gitdir\n")?;
        repo.config_snapshot_mut()
            .set_value(&gix::config::tree::Core::IGNORE_CASE, "true")?;

        let target = repo.prepare_remove_worktree("TOPIC-CHECKOUT")?;
        assert_eq!(target.base().canonicalize()?, destination.canonicalize()?);
        assert_eq!(
            target.repository()?.head_name()?,
            Some(topic.clone()),
            "the resolved worktree can be inspected before removal"
        );
        target.remove(Force::Never, gix::progress::Discard)?;

        assert!(!destination.exists(), "the checkout is removed");
        assert!(!private_git_dir.exists(), "the registration is removed");
        assert!(
            repo.try_find_reference(topic.as_ref())?.is_some(),
            "core worktree removal leaves the attached branch untouched"
        );
        Ok(())
    }

    #[test]
    fn permits_removing_the_current_linked_worktree_but_not_the_main_worktree() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("current");
        let (linked, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = linked.git_dir().to_owned();

        linked.remove_worktree(&destination, Force::Never, gix::progress::Discard)?;
        assert!(!destination.exists(), "the current linked checkout is removed");
        assert!(!private_git_dir.exists(), "its registration is removed");

        let main_path = repo.workdir().expect("non-bare fixture").to_owned();
        let err = repo
            .remove_worktree(&main_path, Force::OverrideLock, gix::progress::Discard)
            .expect_err("the main worktree is never removable");
        assert!(err.is_validation(), "the main worktree is an invalid removal target");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::MainWorktree { path }) if path == &main_path)
        );
        Ok(())
    }

    #[test]
    fn dirty_and_locked_worktrees_require_the_corresponding_force_level() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let dirty_path = gix_path::realpath(destinations.path().join("dirty"))?;
        let (dirty, _) = repo.add_worktree(
            &dirty_path,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        std::fs::write(dirty_path.join("untracked"), b"changes")?;
        drop(dirty);
        let proxy = repo.worktrees()?.pop().expect("the dirty worktree was registered");
        let err = proxy
            .clone()
            .remove(Force::Never, gix::progress::Discard)
            .expect_err("an untracked file makes the worktree dirty");
        assert!(err.is_conflict(), "unforced removal requires reconciling local changes");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::Dirty { path }) if path == &dirty_path),
            "an untracked file is rejected as dirty, got {err:?}"
        );
        proxy.remove(Force::DiscardChanges, gix::progress::Discard)?;

        let locked_path = gix_path::realpath(destinations.path().join("locked"))?;
        let (locked, _) = repo.add_worktree(
            &locked_path,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = locked.git_dir().to_owned();
        let lock_path = private_git_dir.join("locked");
        std::fs::write(&lock_path, b"on external storage\n")?;
        drop(locked);
        let err = repo
            .remove_worktree(&locked_path, Force::DiscardChanges, gix::progress::Discard)
            .expect_err("one force does not override a lock");
        assert!(err.is_conflict(), "a lock requires an explicit override");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::Locked { path, reason: Some(reason) })
                if path == &locked_path && reason == "on external storage"),
            "the lock and its reason are reported"
        );
        std::fs::remove_file(&lock_path)?;
        std::fs::create_dir(&lock_path)?;
        let expected = std::fs::read(&lock_path).expect_err("the lock is a directory, not a readable file");
        let err = repo
            .remove_worktree(&locked_path, Force::DiscardChanges, gix::progress::Discard)
            .expect_err("a lock that cannot be read must still prevent removal");
        let proxy = repo
            .worktree_proxy_by_id("locked")?
            .expect("the worktree is still registered");
        let linked = proxy.clone().into_repo()?;
        for (err, git_dir) in [
            (err, proxy.git_dir()),
            (
                proxy.lock_reason().expect_err("the proxy forwards the lock read error"),
                proxy.git_dir(),
            ),
            (
                linked
                    .worktree()
                    .expect("the linked repository has a worktree")
                    .lock_reason()
                    .expect_err("the worktree forwards the lock read error"),
                linked.git_dir(),
            ),
        ] {
            let io_err = err
                .downcast_any_ref::<std::io::Error>()
                .expect("the lock read error has an I/O source");
            assert_eq!(io_err.kind(), expected.kind(), "the original I/O error is retained");
            let expected_lock_path = git_dir.join("locked");
            assert!(
                err.to_string().contains(expected_lock_path.to_string_lossy().as_ref()),
                "the error identifies the unreadable lock at {}. Got {err}",
                expected_lock_path.display()
            );
        }
        drop(linked);
        assert!(locked_path.exists(), "the worktree is left intact on a lock read error");

        std::fs::write(locked_path.join("untracked"), b"changes")?;
        repo.remove_worktree(&locked_path, Force::OverrideLock, gix::progress::Discard)?;
        assert!(
            !locked_path.exists(),
            "overriding a lock still permits discarding changes"
        );
        assert!(!private_git_dir.exists(), "forced removal unregisters the worktree");
        Ok(())
    }

    #[test]
    fn untracked_files_hidden_by_status_configuration_require_force() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = gix_path::realpath(destinations.path().join("hidden-untracked"))?;
        let (linked, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = linked.git_dir().to_owned();
        let untracked_path = destination.join("untracked");
        std::fs::write(&untracked_path, b"local changes")?;
        drop(linked);

        let main_work_dir = repo.workdir().expect("non-bare fixture");
        gix_testtools::git(main_work_dir, "config --local status.showUntrackedFiles no")?;
        assert_eq!(
            gix_testtools::git(&destination, "status --porcelain")?,
            "",
            "the status display configuration hides the untracked file"
        );
        // Git also honors the display setting during removal, so explicitly enable scanning for this reference check.
        let git_err = gix_testtools::git(
            main_work_dir,
            "-c status.showUntrackedFiles=all worktree remove hidden-untracked",
        )
        .expect_err("Git refuses to remove the checkout when untracked-file scanning is enabled");
        assert!(
            git_err.to_string().contains("modified or untracked files"),
            "Git rejects removal because of the hidden untracked file: {git_err}"
        );

        let err = repo
            .remove_worktree(&destination, Force::Never, gix::progress::Discard)
            .expect_err("status display configuration must not bypass removal safety checks");
        assert!(err.is_conflict(), "hidden untracked files still prevent removal");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::Dirty { path }) if path == &destination),
            "the hidden untracked file is rejected as dirty, got {err:?}"
        );
        assert_eq!(
            std::fs::read(&untracked_path)?,
            b"local changes",
            "rejected removal preserves the untracked contents"
        );
        assert!(private_git_dir.is_dir(), "rejected removal preserves the registration");

        repo.remove_worktree(&destination, Force::DiscardChanges, gix::progress::Discard)?;
        assert!(!destination.exists(), "force permits discarding hidden untracked files");
        assert!(!private_git_dir.exists(), "forced removal unregisters the worktree");
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn submodule_safety_check_does_not_follow_symlinks() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_worktree_with_symlinked_gitlink.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
        )?;
        let repo = gix::open_opts(fixture.path().join("main"), crate::restricted())?;
        let destination = fixture.path().join("linked");
        let private_git_dir = gix::open_opts(&destination, crate::restricted())?.git_dir().to_owned();
        let target = repo.workdir().expect("main worktree");

        let err = repo
            .remove_worktree(&destination, Force::Never, gix::progress::Discard)
            .expect_err("the safety check must not inspect the symlink target");
        assert!(err.is_validation(), "the symlink is rejected: {err:?}");
        assert!(destination.is_dir(), "rejected removal retains the checkout");
        assert!(private_git_dir.is_dir(), "rejected removal retains its registration");
        assert!(target.is_dir(), "the unrelated repository remains intact");
        Ok(())
    }

    #[test]
    fn initialized_submodules_require_force() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("submodules");
        let (linked, _) = repo.add_worktree(
            &destination,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = linked.git_dir().to_owned();
        std::fs::create_dir(private_git_dir.join("modules"))?;
        drop(linked);

        let err = repo
            .remove_worktree(&destination, Force::Never, gix::progress::Discard)
            .expect_err("initialized submodules prevent an unforced removal");
        assert!(err.is_conflict(), "initialized submodules require forced removal");
        assert!(matches!(
            err.downcast_any_ref::<gix::worktree::remove::Error>(),
            Some(gix::worktree::remove::Error::ContainsSubmodule { .. })
        ));

        let err = repo
            .unlink_worktree(&destination, Force::Never)
            .expect_err("unlinking must not discard private submodule metadata without force");
        assert!(matches!(
            err.downcast_any_ref::<gix::worktree::remove::Error>(),
            Some(gix::worktree::remove::Error::ContainsSubmodule { .. })
        ));
        assert!(
            destination.join(".git").is_file(),
            "submodule rejection preserves the worktree link"
        );

        repo.remove_worktree(&destination, Force::DiscardChanges, gix::progress::Discard)?;
        Ok(())
    }

    #[test]
    fn backlink_validation_is_never_forced_and_missing_checkouts_are_unregistered() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let invalid_path = destinations.path().join("invalid-backlink");
        let (invalid, _) = repo.add_worktree(
            &invalid_path,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = invalid.git_dir().to_owned();
        let dot_git = invalid_path.join(".git");
        let original_gitfile = std::fs::read(&dot_git)?;
        std::fs::write(&dot_git, format!("gitdir: {}\n", repo.git_dir().display()))?;
        drop(invalid);
        let err = repo
            .remove_worktree(&invalid_path, Force::OverrideLock, gix::progress::Discard)
            .expect_err("force cannot bypass backlink validation");
        assert!(err.is_corrupted(), "a mismatched backlink is inconsistent metadata");
        assert!(matches!(
            err.downcast_any_ref::<gix::worktree::remove::Error>(),
            Some(gix::worktree::remove::Error::BacklinkMismatch { .. })
        ));
        std::fs::write(&dot_git, original_gitfile)?;
        let wrong_hex_len = if repo.object_hash().len_in_hex() == 40 { 64 } else { 40 };
        for contents in [
            "not a HEAD reference\n".into(),
            format!("{}\n", "a".repeat(wrong_hex_len)),
        ] {
            std::fs::write(private_git_dir.join("HEAD"), &contents)?;
            let err = repo
                .remove_worktree(&invalid_path, Force::OverrideLock, gix::progress::Discard)
                .expect_err("force cannot bypass a corrupt backlink target, even at the expected path");
            assert!(
                err.is_corrupted(),
                "the link target has an invalid HEAD for {}: {contents:?}: {err:?}",
                repo.object_hash()
            );
        }
        std::fs::write(private_git_dir.join("HEAD"), "ref: refs/heads/.invalid\n")?;
        let err = repo
            .remove_worktree(&invalid_path, Force::OverrideLock, gix::progress::Discard)
            .expect_err("Git's reftable marker must not be mistaken for a valid loose HEAD");
        assert!(
            err.is_unsupported(),
            "the ref store detects the unsupported backend: {err:?}"
        );
        assert!(invalid_path.exists(), "an invalid checkout is retained");
        assert!(private_git_dir.exists(), "an invalid registration is retained");

        let missing_path = destinations.path().join("missing");
        let (missing, _) = repo.add_worktree(
            &missing_path,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = missing.git_dir().to_owned();
        drop(missing);
        std::fs::remove_dir_all(&missing_path)?;
        let target = repo.prepare_remove_worktree(&missing_path)?;
        assert_eq!(
            target.repository()?.head_id()?.detach(),
            repo.head_id()?.detach(),
            "private metadata remains inspectable without the checkout"
        );
        target.remove(Force::Never, gix::progress::Discard)?;
        assert!(!private_git_dir.exists(), "a missing checkout is unregistered");

        // Use the registered spelling since strict lookup cannot traverse the file below.
        let blocked_parent = gix_path::realpath(destinations.path().join("non-directory"))?;
        let blocked_path = blocked_parent.join("missing");
        let (blocked, _) = repo.add_worktree(
            &blocked_path,
            gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
            gix::progress::Discard,
            &|| false,
        )?;
        let private_git_dir = blocked.git_dir().to_owned();
        drop(blocked);
        std::fs::remove_dir_all(&blocked_parent)?;
        std::fs::write(&blocked_parent, b"not a directory")?;
        repo.remove_worktree(&blocked_path, Force::Never, gix::progress::Discard)?;
        assert!(
            !private_git_dir.exists(),
            "a checkout hidden behind a non-directory ancestor is unregistered"
        );
        Ok(())
    }

    #[test]
    fn ambiguous_suffixes_can_be_disambiguated_with_an_exact_path() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let first_path = destinations.path().join("one/shared");
        let second_path = destinations.path().join("two/shared");
        let mut gitdir_files = Vec::new();
        for destination in [&first_path, &second_path] {
            let (linked, _) = repo.add_worktree(
                destination,
                gix::worktree::add::Head::Detached(repo.head_id()?.detach()),
                gix::progress::Discard,
                &|| false,
            )?;
            gitdir_files.push(linked.git_dir().join("gitdir"));
        }

        let err = repo
            .remove_worktree("shared", Force::Never, gix::progress::Discard)
            .expect_err("a non-unique suffix is ambiguous");
        assert!(err.is_validation(), "an ambiguous suffix cannot select a worktree");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::Ambiguous { candidates, .. }) if candidates.len() == 2),
            "all suffix matches are reported"
        );
        let unreachable = destinations.path().join("one/missing/shared");
        let err = repo
            .prepare_remove_worktree(&unreachable)
            .err()
            .expect("a path with a missing parent cannot select a worktree");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::NotFound { target }) if target == &unreachable),
            "resolution failure is reported as a missing worktree match: {err:?}"
        );

        std::fs::write(&gitdir_files[1], format!("{}\n", unreachable.join(".git").display()))?;
        repo.remove_worktree(first_path.join("../shared"), Force::Never, gix::progress::Discard)?;
        assert!(!first_path.exists(), "the exact match was removed");
        assert!(second_path.exists(), "the unresolvable registration did not interfere");
        assert!(gitdir_files[1].exists(), "the other registration was not removed");

        let missing = destinations.path().join("does-not-exist");
        let err = repo
            .remove_worktree(&missing, Force::Never, gix::progress::Discard)
            .expect_err("an unknown path is reported as such");
        assert!(err.is_not_found(), "an unknown target has no registered worktree");
        assert!(
            matches!(err.downcast_any_ref::<gix::worktree::remove::Error>(), Some(gix::worktree::remove::Error::NotFound { target }) if target == &missing)
        );
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn canonical_paths_resolve_git_registered_worktrees() -> gix_testtools::TestResult {
        let (repo, _fixture) = crate::basic_rw_repo()?;
        let destinations = gix_testtools::tempfile::TempDir::new()?;
        let destination = destinations.path().join("topic");
        let output = gix_testtools::git_command(repo.workdir().expect("non-bare fixture"))
            .args(["worktree", "add", "--detach"])
            .arg(&destination)
            .output()?;
        assert!(
            output.status.success(),
            "Git registers the disposable worktree: {output:?}"
        );
        let canonical = destination.canonicalize()?;
        let target = repo.prepare_remove_worktree(&canonical)?;
        assert_eq!(
            target.base().canonicalize()?,
            canonical,
            "canonical, verbatim, and short Windows names identify the same registered worktree"
        );
        let detour = destinations.path().join("missing/../topic");
        assert_eq!(
            repo.prepare_remove_worktree(&detour)?.base().canonicalize()?,
            canonical,
            "Windows exact lookup resolves a detour through a missing component"
        );
        target.remove(Force::Never, gix::progress::Discard)?;
        assert!(
            !destination.exists(),
            "the equivalent path removes the intended worktree"
        );
        Ok(())
    }

    fn branch(name: &str) -> FullName {
        format!("refs/heads/{name}").try_into().expect("valid test branch name")
    }
}

#[cfg(feature = "worktree-stream")]
fn expected_buffer_length(repo: &gix::Repository) -> usize {
    /// The buffer length for SHA1 archives.
    #[cfg(target_pointer_width = "64")]
    #[cfg(feature = "worktree-stream")]
    const EXPECTED_BUFFER_LENGTH: usize = 102;
    /// The buffer length for SHA1 archives on 32bit machines.
    #[cfg(target_pointer_width = "32")]
    #[cfg(feature = "worktree-stream")]
    const EXPECTED_BUFFER_LENGTH: usize = 86;

    EXPECTED_BUFFER_LENGTH + repo.object_hash().len_in_hex() - gix::hash::Kind::Sha1.len_in_hex()
}

#[test]
#[cfg(feature = "worktree-stream")]
fn stream() -> TestResult {
    let repo = crate::named_repo("make_packed_and_loose.sh")?;
    let mut stream = repo.worktree_stream(repo.head_commit()?.tree_id()?)?.0.into_read();
    assert_eq!(
        std::io::copy(&mut stream, &mut std::io::sink())?,
        expected_buffer_length(&repo) as u64,
        "there is some content in the stream, it works"
    );
    Ok(())
}

#[test]
#[cfg(feature = "worktree-stream")]
fn stream_resolves_relative_attributes_file_like_git_archive() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let root =
        gix_testtools::scripted_fixture_read_only("make_archive_with_relative_attributes_file.sh")?.canonicalize()?;
    for (cwd, repo_path, baseline, retained_path) in [
        ("", "repo", "outside.baseline", "sub/ignored-by-worktree"),
        ("repo/sub", "..", "inside.baseline", "sub/ignored-by-invocation"),
    ] {
        let _cwd = gix_testtools::set_current_dir(root.join(cwd))?;
        let repo = gix::open_opts(repo_path, crate::restricted())?;
        let (mut stream, _) = repo.worktree_stream(repo.head_commit()?.tree_id()?)?;
        let mut paths = Vec::new();
        while let Some(mut entry) = stream.next_entry()? {
            paths.push(entry.relative_path().to_owned());
            std::io::copy(&mut entry, &mut std::io::sink())?;
        }

        let git_listing = std::fs::read_to_string(root.join(baseline))?;
        let git_paths: Vec<_> = git_listing.lines().filter(|path| !path.ends_with('/')).collect();
        assert_eq!(
            git_paths,
            [retained_path],
            "Git selects the expected attributes file ({baseline})"
        );
        assert_eq!(paths, git_paths, "the stream keeps the same files as Git ({baseline})");
    }
    Ok(())
}

#[test]
#[cfg(feature = "worktree-archive")]
fn archive() -> TestResult {
    let repo = crate::named_repo("make_packed_and_loose.sh")?;
    let (stream, _index) = repo.worktree_stream(repo.head_commit()?.tree_id()?)?;
    let mut buf = Vec::<u8>::new();

    repo.worktree_archive(
        stream,
        std::io::Cursor::new(&mut buf),
        gix_utils::progress::Discard,
        &|| false,
        Default::default(),
    )?;
    assert_eq!(buf.len(), expected_buffer_length(&repo), "default format is internal");
    Ok(())
}

mod with_core_worktree_config {
    use gix_testtools::TestResult;
    use std::io::BufRead;

    #[test]
    #[cfg(feature = "index")]
    fn relative() -> TestResult {
        for (name, is_relative) in [("absolute-worktree", false), ("relative-worktree", true)] {
            let repo = repo(name);

            let original = repo.git_dir().parent().expect("the fixture has a main worktree");
            let expected = original.parent().expect("fixture root").join("worktree");
            if is_relative {
                assert_eq!(
                    repo.workdir().expect("configured worktree"),
                    expected,
                    "{name}|{is_relative}: work_dir is set to core.worktree config value, relative paths are appended to `git_dir() and made absolute`"
                );
            } else {
                assert_eq!(
                    repo.workdir().expect("configured worktree"),
                    repo.realpath(expected)?,
                    "absolute workdirs are left untouched"
                );
            }

            assert_eq!(
                repo.worktree().expect("present").base(),
                repo.workdir().unwrap(),
                "current worktree is based on work-tree dir"
            );

            let baseline = crate::repository::worktree::Baseline::collect(repo.git_dir())?;
            assert_eq!(baseline.len(), 1, "git lists the main worktree");
            assert_eq!(
                baseline[0].root,
                repo.realpath(original)?,
                "git lists the original worktree, to which we have no access anymore"
            );
            assert_eq!(
                repo.worktrees()?.len(),
                0,
                "we only list linked worktrees, and there are none"
            );
            assert_eq!(
                repo.index()?.entries().len(),
                count_deleted(repo.git_dir()),
                "git considers all worktree entries missing as the overridden worktree is an empty dir"
            );
            assert_eq!(repo.index()?.entries().len(), 3, "just to be sure");
        }
        Ok(())
    }

    #[test]
    fn non_existing_relative() -> TestResult {
        let repo = crate::util::named_subrepo_opts(
            "make_core_worktree_repo.sh",
            "relative-nonexisting-worktree",
            crate::restricted().filter_config_section(|_| true),
        )?;
        assert_eq!(
            count_deleted(repo.git_dir()),
            0,
            "git can't chdir into missing worktrees, has no error handling there"
        );

        assert!(
            !repo.workdir().expect("configured").exists(),
            "an eligible relative core.worktree value may resolve to a missing path"
        );
        Ok(())
    }

    #[test]
    fn relative_file() {
        let repo = repo("relative-worktree-file");
        assert_eq!(count_deleted(repo.git_dir()), 0, "git can't chdir into a file");

        assert!(
            repo.workdir().expect("configured").is_file(),
            "non-existing or invalid worktrees (this one is a file) are taken verbatim and \
            may lead to errors later - just like in `git` and we explicitly do not try to be smart about it"
        );
    }

    #[test]
    #[cfg(feature = "index")]
    fn bare_relative() -> TestResult {
        let repo = repo("bare-relative-worktree");

        assert_eq!(
            count_deleted(repo.git_dir()),
            0,
            "git refuses to mix bare with core.worktree"
        );
        assert!(
            repo.workdir().is_none(),
            "we simply don't load core.worktree in bare repos either to match this behaviour"
        );
        assert!(repo.try_index()?.is_none());
        assert!(repo.index_or_empty()?.entries().is_empty());
        Ok(())
    }

    #[test]
    #[cfg(unix)] // symlinks are used here, let's not try our luck on Windows.
    fn relative_configuration_keeps_the_selected_checkout_in_the_callers_namespace() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_core_worktree_repo.sh")?;
        let _cwd = gix_testtools::set_current_dir(&fixture)?;
        let repo = gix::open_opts("relative-worktree", crate::restricted())?;
        assert_eq!(repo.workdir(), Some(repo.current_dir().join("worktree").as_path()));
        assert_eq!(
            repo.workdir_original(),
            Some(std::path::Path::new("worktree")),
            "display the configured checkout, not the inferred checkout"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn relative_through_symlinked_ancestor_keeps_callers_path_namespace() -> TestResult {
        let link = gix_testtools::scripted_fixture_read_only("make_core_worktree_repo.sh")?.join("symlinked-ancestor");

        let repo = gix::open_opts(link.join("relative-worktree"), crate::restricted())?;
        assert_eq!(
            repo.workdir(),
            Some(link.join("worktree").as_path()),
            "if a symlink in an ancestor changes nothing about how the relative worktree resolves, \
             the caller's path namespace is kept instead of jumping to the canonicalized one"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)] // symlinks are used here, let's not try our luck on Windows.
    fn relative_from_symlinked_git_dir() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_core_worktree_repo.sh")?;
        let root = fixture.join("linked-git-dir-detached-worktree");
        let repo = gix::open_opts(root.join("home"), crate::restricted())?;
        let git_worktree = std::fs::read_to_string(root.join("worktree.baseline"))?;

        assert_eq!(
            repo.realpath(repo.workdir().expect("core.worktree is configured"))?,
            gix_path::realpath(git_worktree.trim_end())?,
            "relative core.worktree values from repository config are resolved against the real git dir"
        );
        Ok(())
    }

    fn repo(name: &str) -> gix::Repository {
        let dir = gix_testtools::scripted_fixture_read_only("make_core_worktree_repo.sh").unwrap();
        gix::open_opts(dir.join(name), crate::restricted()).unwrap()
    }

    fn count_deleted(git_dir: &std::path::Path) -> usize {
        std::fs::read(git_dir.join("status.baseline"))
            .unwrap()
            .lines()
            .map_while(std::result::Result::ok)
            .filter(|line| line.contains(" D "))
            .count()
    }
}

struct Baseline<'a> {
    lines: bstr::Lines<'a>,
}

mod baseline {
    use std::{
        borrow::Cow,
        path::{Path, PathBuf},
    };

    use gix::bstr::{BString, ByteSlice};
    use gix_object::bstr::BStr;

    use super::Baseline;

    impl Baseline<'_> {
        pub fn collect(dir: impl AsRef<Path>) -> std::io::Result<Vec<Worktree>> {
            let content = std::fs::read(dir.as_ref().join("worktree-list.baseline"))?;
            Ok(Baseline { lines: content.lines() }.collect())
        }
    }

    pub type Reason = BString;

    #[derive(Debug)]
    pub struct Worktree {
        pub root: PathBuf,
        pub bare: bool,
        pub locked: Option<Reason>,
        pub peeled: gix_hash::ObjectId,
        pub branch: Option<BString>,
        pub prunable: Option<Reason>,
    }

    impl Iterator for Baseline<'_> {
        type Item = Worktree;

        fn next(&mut self) -> Option<Self::Item> {
            let root = gix_path::from_bstr(Cow::Borrowed(fields(self.lines.next()?).1))
                .expect("Git baseline paths can be represented natively")
                .into_owned();
            let mut bare = false;
            let mut branch = None;
            let mut peeled = gix_hash::ObjectId::null(gix_hash::Kind::Sha1);
            let mut locked = None;
            let mut prunable = None;
            for line in self.lines.by_ref() {
                if line.is_empty() {
                    break;
                }
                if line == b"bare" {
                    bare = true;
                    continue;
                } else if line == b"detached" {
                    continue;
                }
                let (field, value) = fields(line);
                match field {
                    f if f == "HEAD" => peeled = gix_hash::ObjectId::from_hex(value).expect("valid hash"),
                    f if f == "branch" => branch = Some(value.to_owned()),
                    f if f == "locked" => {
                        let (reason, _) = gix::quote::ansi_c::undo(value).expect("Git C-quotes lock reasons as needed");
                        locked = Some(reason.into_owned());
                    }
                    f if f == "prunable" => prunable = Some(value.to_owned()),
                    _ => unreachable!("unknown field: {}", field),
                }
            }
            Some(Worktree {
                root,
                bare,
                locked,
                peeled,
                branch,
                prunable,
            })
        }
    }

    fn fields(line: &[u8]) -> (&BStr, &BStr) {
        let (a, b) = line.split_at(line.find_byte(b' ').expect("at least a space"));
        (a.as_bstr(), b[1..].as_bstr())
    }
}

#[test]
fn worktree_listing_errors_preserve_io_errors() -> TestResult {
    let (repo, _fixture) = crate::basic_rw_repo()?;
    std::fs::write(repo.common_dir().join("worktrees"), b"not a directory")?;

    let listings: [gix::Result<()>; 2] = [
        repo.worktrees().map(|_| ()),
        repo.worktrees_including_main().map(|_| ()),
    ];
    for listing in listings {
        let err = listing.expect_err("a file cannot be enumerated as a worktrees directory");
        let io_err = err
            .downcast_any_ref::<std::io::Error>()
            .expect("the public error retains its underlying I/O error");
        assert_eq!(
            io_err.kind(),
            std::io::ErrorKind::NotADirectory,
            "both listing APIs preserve the directory traversal failure"
        );
    }
    Ok(())
}

#[test]
fn configure_related_repository_applies_to_linked_and_main_opens() -> TestResult {
    use std::ops::ControlFlow::{Break, Continue};

    use gix::{
        config::tree::{Core, Key},
        open::RelatedRepositoryKind,
    };

    let Some(dir) = gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_repo.sh", |version| {
        version >= (2, 31, 0)
    })?
    else {
        return Ok(());
    };
    let repo = crate::restricted()
        .config_overrides_by_trust(|_, config| {
            Ok(if config.integer("core.abbrev")? == Some(12) {
                vec![Core::ABBREV.validated_assignment("14".into())?]
            } else {
                Vec::new()
            })
        })
        .configure_related_repository(|related, _| {
            assert!(related.git_dir.is_absolute(), "the target path can be used directly");
            match related.kind {
                RelatedRepositoryKind::LinkedWorktree if related.git_dir.ends_with("wt-a") => Ok(Continue(
                    gix::open::Options::isolated().config_overrides([Core::ABBREV.validated_assignment("12".into())?]),
                )),
                RelatedRepositoryKind::MainRepository => {
                    assert!(
                        related.parent.git_dir().ends_with("wt-a"),
                        "the linked worktree is the parent"
                    );
                    Ok(Break(()))
                }
                _ => Ok(Break(())),
            }
        })
        .open(dir.join("repo"))?;
    let linked = repo.worktree_proxy_by_id("wt-a")?.expect("worktree wt-a").into_repo()?;
    assert_eq!(
        linked.config_snapshot().integer("core.abbrev"),
        Some(14),
        "the linked worktree runs the inherited policy even when it receives replacement options"
    );
    let err = linked
        .main_repo()
        .expect_err("the inherited callback skipped the main repository");
    assert!(err.to_string().contains(&repo.git_dir().display().to_string()), "{err}");
    assert!(
        repo.worktrees_including_main()?.any(|result| result.is_err()),
        "traversal surfaces skips so callers know they did not see all worktrees"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn linked_worktree_callback_includes_checkout_ownership_in_initial_trust() -> TestResult {
    use std::{ops::ControlFlow::Break, path::Path};

    use gix::{open::RelatedRepositoryKind, sec::Trust};

    if Trust::from_path_ownership(Path::new("/"))? == Trust::Full {
        return Ok(());
    }
    let Some(fixture) = gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
        "make_worktree_repo.sh",
        ["foreign-checkout"],
        |version| version >= (2, 31, 0),
    )?
    else {
        return Ok(());
    };
    let main = crate::restricted()
        .with_enforced_trust(Trust::Full)
        .configure_related_repository(|related, _| {
            assert_eq!(
                related.kind,
                RelatedRepositoryKind::LinkedWorktree,
                "the callback opens a linked checkout"
            );
            assert_eq!(
                related.inferred_worktree,
                Some(Path::new("/")),
                "the accessible checkout belongs to another user"
            );
            assert_eq!(
                related.initial_trust,
                Trust::Reduced,
                "the parent trust and ownership of the metadata cannot raise checkout trust"
            );
            Ok(Break(()))
        })
        .open(fixture.join("repo"))?;
    let err = main
        .worktree_proxy_by_id("wt-a")?
        .expect("registered worktree")
        .into_repo()
        .expect_err("the callback skips the linked checkout");
    assert!(err.to_string().contains("skipped by the callback"), "{err}");
    Ok(())
}

#[test]
fn from_bare_parent_repo() -> TestResult {
    let Some(dir) = gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
        "make_worktree_repo.sh",
        ["bare"],
        |version| version >= (2, 31, 0),
    )?
    else {
        return Ok(());
    };
    let repo = gix::open_opts(dir.join("repo.git"), crate::restricted())?;

    Ok(run_assertions(repo, true /* bare */)?)
}

#[test]
fn from_nonbare_parent_repo() -> TestResult {
    let Some(dir) = gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_repo.sh", |version| {
        version >= (2, 31, 0)
    })?
    else {
        return Ok(());
    };
    let repo = gix::open_opts(dir.join("repo"), crate::restricted())?;

    Ok(run_assertions(repo, false /* bare */)?)
}

#[test]
fn linked_worktree_proxy_base_with_relative_linking_files() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let Some(fixture) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_relative_linking.sh", |version| {
            version >= (2, 48, 0)
        })?
    else {
        return Ok(());
    };
    let _cwd = gix_testtools::set_current_dir(&fixture)?;
    let linked = fixture.join("linked");
    let repo = gix::open_opts("main", crate::restricted())?;
    assert!(
        repo.git_dir_original().is_relative(),
        "exercise a relative parent Git directory"
    );
    let private_git_dir = repo.git_dir().join("worktrees/linked");
    let worktrees = repo.worktrees()?;
    assert_eq!(worktrees.len(), 1, "the relative-path fixture has one linked worktree");
    let proxy = worktrees.into_iter().next().expect("one worktree");

    assert_eq!(
        gix_path::realpath(proxy.base()?)?,
        gix_path::realpath(&linked)?,
        "proxy bases resolve relative worktrees/<id>/gitdir paths against the private git dir"
    );
    let linked_repo = proxy.into_repo()?;
    assert_eq!(
        linked_repo.realpath(linked_repo.workdir().expect("linked worktree"))?,
        gix_path::realpath(&linked)?
    );
    assert_eq!(
        linked_repo.git_dir(),
        repo.current_dir().join(private_git_dir),
        "the private Git directory stays anchored when the parent repository was opened with a relative path"
    );

    Ok(())
}

#[test]
#[cfg(unix)]
fn linked_worktree_proxy_base_with_symlinked_main_repo() -> TestResult {
    let Some(fixture) =
        gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_relative_linking.sh", |version| {
            version >= (2, 48, 0)
        })?
    else {
        return Ok(());
    };
    let linked = fixture.join("actual/linked");
    let main_symlink = fixture.join("main-symlink");

    let repo = gix::open_opts(&main_symlink, crate::restricted())?;
    let worktrees = repo.worktrees()?;
    assert_eq!(worktrees.len(), 1, "the relative-path fixture has one linked worktree");
    let proxy = worktrees.into_iter().next().expect("one worktree");

    assert_eq!(
        gix_path::realpath(proxy.base()?)?,
        gix_path::realpath(&linked)?,
        "proxy bases preserve symlink semantics when resolving relative worktrees/<id>/gitdir paths"
    );
    let repo = proxy.into_repo()?;
    assert_eq!(
        repo.realpath(repo.workdir().expect("linked worktree"))?,
        gix_path::realpath(&linked)?
    );

    Ok(())
}

#[test]
fn from_nonbare_parent_repo_set_workdir() -> gix_testtools::TestResult {
    let Some(dir) = gix_testtools::scripted_fixture_read_only_with_git_version("make_worktree_repo.sh", |version| {
        version >= (2, 31, 0)
    })?
    else {
        return Ok(());
    };
    let mut repo = gix::open_opts(dir.join("repo"), crate::restricted())?;

    assert!(repo.worktree().is_some_and(|wt| wt.is_main()), "we have main worktree");

    let worktrees = repo.worktrees()?;
    assert_eq!(worktrees.len(), 6);

    let linked_wt_dir = worktrees.first().unwrap().base()?;
    repo.set_workdir(linked_wt_dir)?;

    assert!(
        repo.worktree().is_some_and(|wt| wt.is_main()),
        "it's still the main worktree as that depends on the git_dir"
    );

    let mut wt_repo = repo.worktrees()?.first().unwrap().clone().into_repo()?;
    assert!(
        wt_repo.worktree().is_some_and(|wt| !wt.is_main()),
        "linked worktrees are never main"
    );

    wt_repo.set_workdir(Some(repo.workdir().unwrap().to_owned()))?;
    assert!(
        wt_repo.worktree().is_some_and(|wt| !wt.is_main()),
        "it's still the linked worktree as that depends on the git_dir"
    );

    Ok(())
}

fn run_assertions(main_repo: gix::Repository, should_be_bare: bool) -> Result {
    assert_eq!(main_repo.is_bare(), should_be_bare);
    assert_eq!(main_repo.kind(), gix::repository::Kind::Common);
    let mut baseline = Baseline::collect(
        main_repo
            .workdir()
            .map_or_else(|| main_repo.git_dir().parent(), std::path::Path::parent)
            .expect("a temp dir as parent"),
    )
    .unwrap();
    let expected_main = baseline.remove(0);
    assert_eq!(expected_main.bare, should_be_bare);

    if should_be_bare {
        assert!(main_repo.worktree().is_none());
    } else {
        assert_eq!(
            main_repo.workdir().expect("non-bare").canonicalize().unwrap(),
            expected_main.root.canonicalize().unwrap()
        );
        assert_eq!(main_repo.head_id().unwrap(), expected_main.peeled);
        assert_eq!(
            main_repo.head_name().unwrap().expect("no detached head"),
            expected_main.branch.unwrap()
        );
        let worktree = main_repo.worktree().expect("not bare");
        assert!(
            worktree.lock_reason()?.is_none(),
            "main worktrees, bare or not, are never locked"
        );
        assert!(!worktree.is_locked());
        assert!(worktree.is_main());
    }
    assert_eq!(main_repo.main_repo().unwrap(), main_repo, "main repo stays main repo");

    let actual = main_repo.worktrees().unwrap();
    assert_eq!(actual.len(), baseline.len());

    let linked_repo = actual
        .first()
        .expect("the fixture has linked worktrees")
        .clone()
        .into_repo()
        .expect("the first linked checkout exists");
    for repo in [&main_repo, &linked_repo] {
        let repositories = repo
            .worktrees_including_main()
            .expect("the fixture's worktrees can be listed")
            .collect::<gix::Result<Vec<_>>>()
            .expect("repositories open even for removed checkouts");
        let (main, linked) = repositories.split_first().expect("the main repository is included");
        assert_eq!(main, &main_repo, "the main repository comes first, even when bare");
        assert_eq!(
            linked.iter().map(gix::Repository::git_dir).collect::<Vec<_>>(),
            actual.iter().map(gix::worktree::Proxy::git_dir).collect::<Vec<_>>(),
            "each linked worktree is listed once in private Git directory order, from either caller"
        );
    }

    for actual in actual {
        let base = actual.base().unwrap();
        let expected = baseline
            .iter()
            .find(|exp| exp.root == base)
            .expect("we get the same root and it matches");
        assert!(
            !expected.bare,
            "only the main worktree can be bare, and we don't see it in this loop"
        );
        let proxy_lock_reason = actual.lock_reason()?;
        assert_eq!(
            proxy_lock_reason, expected.locked,
            "lock reasons trim only the bytes that Git considers whitespace"
        );
        let proxy_is_locked = actual.is_locked();
        assert_eq!(proxy_is_locked, proxy_lock_reason.is_some());
        assert_eq!(
            actual.is_prunable(),
            expected.prunable.is_some(),
            "prunability matches `git worktree list --porcelain`"
        );
        // TODO: check id of expected worktree, but need access to .gitdir from worktree base
        let proxy_id = actual.id()?.to_owned();
        assert_eq!(
            base.is_dir(),
            expected.prunable.is_none(),
            "in our case prunable repos have no worktree base"
        );

        assert_eq!(
            main_repo.worktree_proxy_by_id(actual.id()?)?.expect("exists").git_dir(),
            actual.git_dir(),
            "we can basically get the same proxy by its ID explicitly"
        );

        let repo = if base.is_dir() {
            let repo = actual.clone().into_repo().unwrap();
            assert_eq!(
                &gix::open_opts(base, crate::restricted()).expect("linked worktree repository opens"),
                &repo,
                "repos are considered the same no matter if opened from worktree or from git dir"
            );
            repo
        } else {
            let err = actual.clone().into_repo().expect_err("the worktree base is missing");
            insta::allow_duplicates! {
                insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&base.to_string_lossy(), "<worktree>")]), "opening a worktree reports its inaccessible base", @r#"Worktree at "<worktree>" is inaccessible"#);
            }
            actual.clone().into_repo_with_possibly_inaccessible_worktree().unwrap()
        };
        let worktree = repo.worktree().expect("linked worktrees have at least a base path");
        assert!(!worktree.is_main());
        assert_eq!(worktree.lock_reason()?, proxy_lock_reason);
        assert_eq!(worktree.is_locked(), proxy_is_locked);
        assert_eq!(worktree.id()?, Some(proxy_id.as_ref()));
        assert_eq!(
            repo.main_repo().unwrap(),
            main_repo,
            "main repo from worktree repo is the actual main repo"
        );

        let proxy_by_id = repo
            .worktree_proxy_by_id(actual.id()?)?
            .expect("can get the proxy from a linked repo as well");
        assert_eq!(
            proxy_by_id.git_dir(),
            actual.git_dir(),
            "The git directories are the same"
        );
        assert_eq!(
            gix_path::realpath(proxy_by_id.git_dir()).ok(),
            gix_path::realpath(actual.git_dir()).ok(),
            "the git directories are effectively the same"
        );
    }
    Ok(())
}
