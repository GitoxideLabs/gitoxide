mod snapshot {
    use std::io::Write;

    use bstr::ByteSlice;
    use gix_testtools::repository::{Head, WorktreeEntryKind};

    #[test]
    fn captures_refs_commits_index_tree_and_exact_worktree() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_repository_state.sh")?;
        let state = gix_testtools::repository::snapshot(fixture.path())?;

        assert!(
            matches!(state.head, Head::Symbolic { .. }),
            "HEAD attachment is retained"
        );
        assert_eq!(state.commits.len(), 2, "all commits reachable from refs are captured");
        assert!(
            state
                .references
                .iter()
                .any(|reference| reference.name == "refs/heads/side"),
            "non-HEAD refs are captured"
        );
        assert!(state.index_tree.is_none(), "a conflicted index has no computed tree");
        assert!(
            state
                .index
                .iter()
                .any(|entry| entry.path == "staged" && entry.stage == 0),
            "ordinary staged entries are represented"
        );
        assert_eq!(
            state
                .index
                .iter()
                .filter(|entry| entry.path == "conflicted")
                .map(|entry| entry.stage)
                .collect::<Vec<_>>(),
            [1, 2, 3],
            "all conflict stages are represented"
        );
        assert!(
            state.worktree.iter().any(|entry| {
                entry.path == std::path::Path::new("untracked")
                    && matches!(&entry.kind, WorktreeEntryKind::File(data) if data == b"untracked\n")
            }),
            "untracked worktree contents are captured"
        );
        assert!(
            state.worktree.iter().any(|entry| {
                entry.path == std::path::Path::new("nested/deep/tracked")
                    && matches!(&entry.kind, WorktreeEntryKind::File(data) if data == b"nested\n")
            }),
            "nested worktree contents are captured"
        );

        let again = gix_testtools::repository::snapshot(fixture.path())?;
        assert_eq!(state, again, "taking a snapshot has no observable side effects");

        std::fs::write(fixture.path().join("conflicted"), b"conflict theirs\n")?;
        gix_testtools::git(fixture.path(), "add conflicted")?;
        assert!(
            gix_testtools::repository::snapshot(fixture.path())?
                .index_tree
                .is_some(),
            "a resolved index has a computed tree"
        );
        Ok(())
    }

    #[test]
    fn local_config_paths_are_normalized_and_portable_values_are_stabilized() -> gix_testtools::TestResult {
        let (fixture, ()) =
            gix_testtools::scripted_fixture_read_only_with_post("make_repository_state.sh", 6, |fixture| {
                if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                    let cwd = std::env::current_dir()?;
                    // Keep Windows verbatim prefixes out of the forward-slash config paths.
                    let path = gix_path::realpath(path, None)?;
                    let config_path = path.join(".git/config");
                    let included_config = path.join(".git/included-config");
                    let sibling_source = path
                        .parent()
                        .expect("fixture repositories have a parent directory")
                        .join("source");
                    let outside_repository = cwd.join("absolute-generated-path");
                    std::fs::write(&included_config, b"[included]\n\tvalue = true\n")?;
                    let mut config = std::fs::OpenOptions::new().append(true).open(&config_path)?;
                    let outside_repository_for_config =
                        gix_path::to_unix_separators_on_windows(gix_path::into_bstr(&outside_repository)?);
                    let sibling_source_for_config =
                        gix_path::to_unix_separators_on_windows(gix_path::into_bstr(&sibling_source)?);
                    let included_config_for_config =
                        gix_path::to_unix_separators_on_windows(gix_path::into_bstr(&included_config)?);
                    write!(
                        config,
                        r#"
                        # retained comment
                        [snapshot]
                            stable = keep
                        [core]
                            ignoreCase = true
                            precomposeUnicode = true
                        [remote "unstable"]
                            url = {outside_repository_for_config}
                        [submodule "sibling"]
                            url = {sibling_source_for_config}
                        [include]
                            path = {included_config_for_config}
                        "#
                    )?;
                    write!(
                        config,
                        "
                        [remote.Origin]
                            url = {included_config_for_config}
                        "
                    )?;
                }
                Ok(())
            })?;
        let common_git_dir = gix_path::realpath(fixture.join(".git"), None)?;
        let config_path = common_git_dir.join("config");
        let config_on_disk = std::fs::read(&config_path)?;

        let state = gix_testtools::repository::snapshot(&fixture)?;
        assert_eq!(
            gix_testtools::repository::normalize_config(config_on_disk.as_bstr(), &common_git_dir)?,
            state.config,
            "normalizing raw config uses exactly the ordinary repository snapshot normalization"
        );
        let config = state.config.as_bstr();
        assert!(
            config.contains_str("path = <normalized>/included-config"),
            "ordinary snapshots retain repository-relative path components"
        );
        assert!(
            config.contains_str("url = <normalized>/../source"),
            "sibling locations retain their relationship to the repository"
        );
        assert!(
            config.contains_str("url = <normalized>\n"),
            "locations outside the repository are fully normalized"
        );
        assert_eq!(
            std::fs::read(&config_path)?,
            config_on_disk,
            "normalizing the snapshot doesn't alter the repository config"
        );
        for generated_key in ["ignoreCase", "precomposeUnicode"] {
            assert!(
                !config.contains_str(generated_key),
                "ordinary snapshots omit platform-generated key {generated_key:?}"
            );
        }

        let portable = gix_testtools::repository::snapshot_portable(&fixture)?;
        assert_eq!(
            gix_testtools::repository::snapshot_config(&common_git_dir, "config")?,
            portable.config,
            "file-only snapshots use exactly the portable repository config normalization"
        );
        assert_eq!(
            std::fs::read(&config_path)?,
            config_on_disk,
            "both public config helpers leave the source file unchanged"
        );
        let config = portable.config.as_bstr();
        assert!(config.contains_str("# retained comment"), "comments are retained");
        assert!(
            config.contains_str("stable = keep"),
            "repository-specific values are retained"
        );
        assert!(
            config.contains_str("path = <normalized>/included-config"),
            "portable snapshots retain repository-relative path components"
        );
        assert!(
            config.contains_str("url = <normalized>/../source"),
            "portable snapshots retain sibling repository relationships"
        );
        assert!(
            config.contains_str("url = <normalized>\n"),
            "generated paths are normalized"
        );
        assert!(
            !config.contains_str("absolute-generated-path"),
            "generated paths don't leak"
        );
        for generated_key in [
            "repositoryformatversion",
            "filemode",
            "logallrefupdates",
            "ignoreCase",
            "precomposeUnicode",
        ] {
            assert!(
                !config.contains_str(generated_key),
                "Git- or filesystem-generated key {generated_key:?} is omitted"
            );
        }
        #[cfg(feature = "repo-snapshot")]
        for snapshot in [&state, &portable] {
            let config = gix_config::File::try_from(snapshot.config.as_bstr())?;
            assert_eq!(
                config.string("remote.origin.url").expect("legacy URL is present"),
                "<normalized>/included-config",
                "ordinary and portable snapshots normalize values under canonical legacy names"
            );
        }
        Ok(())
    }

    #[test]
    fn normalize_config_preserves_meaningful_values_sections_and_comments() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_repository_state.sh")?;
        let common_git_dir = fixture.join(".git");
        let mut configs = Vec::new();
        for bare in ["true", "false"] {
            let input = format!(
                r#"
                # retained preamble
                [core]
                    repositoryformatversion = 0
                    filemode = true
                    logallrefupdates = true
                    ignorecase = true
                    precomposeunicode = true
                    symlinks = true
                [extensions]
                    objectformat = sha1
                    compatobjectformat = sha256
                [core]
                    # retained core comment
                    bare = {bare}
                [extensions]
                    worktreeConfig = true
                [branch "Keep"]
                    # retained branch comment
                    description = first
                [branch "keep"]
                    description = distinct quoted case
                [branch "Keep"]
                    ; retained duplicate comment
                    remote = origin
                "#
            );
            let normalized = gix_testtools::repository::normalize_config(input.as_bytes().as_bstr(), &common_git_dir)?;
            configs.push(normalized.to_string());
        }
        insta::assert_snapshot!(configs.join("\n"), "only generated keys and generated-only sections are removed; both core.bare values, comments, section order, duplicate sections, and distinct quoted case survive", @r#"

                # retained preamble
                [core]
                    # retained core comment
                    bare = true
                [extensions]
                    worktreeConfig = true
                [branch "Keep"]
                    # retained branch comment
                    description = first
                [branch "keep"]
                    description = distinct quoted case
                [branch "Keep"]
                    ; retained duplicate comment
                    remote = origin


                # retained preamble
                [core]
                    # retained core comment
                    bare = false
                [extensions]
                    worktreeConfig = true
                [branch "Keep"]
                    # retained branch comment
                    description = first
                [branch "keep"]
                    description = distinct quoted case
                [branch "Keep"]
                    ; retained duplicate comment
                    remote = origin
                "#);
        Ok(())
    }

    #[test]
    fn snapshot_config_reads_arbitrary_files_without_resolving_includes() -> gix_testtools::TestResult {
        let input = br#"[snapshot]
	value = left	right
		 mixed = stable
[include]
	path = included-extra
	path = missing-include
"#;
        let included = br#"[included]
    value = included-only
"#;
        let (fixture, ()) =
            gix_testtools::scripted_fixture_read_only_with_post("make_repository_state.sh", 4, |fixture| {
                if let gix_testtools::FixtureState::Uninitialized(path) = fixture {
                    let common_git_dir = path.join(".git");
                    std::fs::create_dir_all(common_git_dir.join("nested"))?;
                    for config_path in ["snapshot-extra", "nested/snapshot-extra"] {
                        std::fs::write(common_git_dir.join(config_path), input)?;
                    }
                    std::fs::write(common_git_dir.join("included-extra"), included)?;
                }
                Ok(())
            })?;
        let common_git_dir = fixture.join(".git").canonicalize()?;
        let original_common_config = std::fs::read(common_git_dir.join("config"))?;

        let normalized = gix_testtools::repository::normalize_config(input.as_bstr(), &common_git_dir)?;
        assert!(
            normalized.contains_str("\tvalue = left\tright"),
            "byte-only normalization retains indentation and value tabs"
        );
        assert!(
            normalized.contains_str("\t\t mixed = stable"),
            "byte-only normalization retains mixed leading whitespace"
        );
        for config_path in ["snapshot-extra", "nested/snapshot-extra"] {
            let snapshot = gix_testtools::repository::snapshot_config(&common_git_dir, config_path)?;
            insta::allow_duplicates! {
                insta::assert_snapshot!(snapshot, "arbitrary files normalize paths relative to the supplied root and expand only leading tabs; value tabs and both unresolved includes remain", @"
                [snapshot]
                    value = left	right
                         mixed = stable
                [include]
                    path = <normalized>/included-extra
                    path = <normalized>/missing-include
                ");
            }
            assert!(
                snapshot.starts_with(b"[snapshot]\n") && snapshot.ends_with(b"\n"),
                "file snapshots retain first-column headers and the terminating newline, which insta normalizes"
            );
            assert_eq!(
                gix_testtools::repository::snapshot_config(&common_git_dir, common_git_dir.join(config_path))?,
                snapshot,
                "absolute config filenames are accepted too"
            );
            assert_eq!(
                std::fs::read(common_git_dir.join(config_path))?,
                input,
                "snapshotting leaves the arbitrary config file unchanged"
            );
        }
        assert_eq!(
            std::fs::read(common_git_dir.join("included-extra"))?,
            included,
            "included files are neither merged into snapshots nor rewritten"
        );
        assert!(
            !common_git_dir.join("missing-include").exists(),
            "a missing include is neither resolved nor created"
        );
        assert_eq!(
            std::fs::read(common_git_dir.join("config"))?,
            original_common_config,
            "snapshotting arbitrary files leaves the repository's common config unchanged"
        );
        Ok(())
    }

    #[test]
    fn snapshot_config_missing_files_preserve_the_io_error_kind() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_read_only("make_repository_state.sh")?;
        let err = gix_testtools::repository::snapshot_config(fixture.join(".git"), "missing-snapshot-config")
            .expect_err("snapshotting a missing file must report the read failure");
        let mut cause: &(dyn std::error::Error + 'static) = err.as_ref();
        let io_error = loop {
            if let Some(err) = cause.downcast_ref::<std::io::Error>() {
                break err;
            }
            cause = cause.source().expect("the error chain retains the original I/O error");
        };
        assert_eq!(
            io_error.kind(),
            std::io::ErrorKind::NotFound,
            "callers can identify a missing file without parsing diagnostics"
        );
        Ok(())
    }

    #[test]
    fn portable_snapshots_alias_annotated_tags() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_repository_state.sh")?;
        gix_testtools::git(fixture.path(), "tag -a annotated -m annotated")?;
        let tag_id = gix_testtools::git(fixture.path(), "rev-parse refs/tags/annotated")?
            .trim()
            .to_owned();

        let snapshot = gix_testtools::repository::snapshot(fixture.path())?.to_string();
        assert!(
            snapshot.contains("refs/tags/annotated = O0"),
            "otherwise uncategorized ref targets receive a stable alias"
        );
        assert!(
            snapshot.contains(&format!("O0 = {tag_id}")),
            "ordinary snapshots retain the aliased object's ID"
        );

        let portable = gix_testtools::repository::snapshot_portable(fixture.path())?.to_string();
        assert!(
            portable.contains("refs/tags/annotated = O0"),
            "portable snapshots retain the annotated tag through its alias"
        );
        assert!(
            !portable.contains(&tag_id),
            "portable snapshots don't expose the annotated tag's object ID"
        );
        Ok(())
    }

    #[test]
    fn broken_references_are_ignored() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_repository_state.sh")?;
        let refs_dir = fixture.path().join(".git/refs");
        std::fs::write(refs_dir.join("broken"), b"notahexsha\n")?;
        std::fs::write(refs_dir.join("broken-symbolic"), b"ref: refs/broken\n")?;
        std::fs::write(refs_dir.join("broken-cycle-a"), b"ref: refs/broken-cycle-b\n")?;
        std::fs::write(refs_dir.join("broken-cycle-b"), b"ref: refs/broken-cycle-a\n")?;

        let state = gix_testtools::repository::snapshot(fixture.path())?;
        assert!(
            state
                .references
                .iter()
                .all(|reference| !reference.name.starts_with(b"refs/broken")),
            "malformed references, symbolic references resolving through them, and symbolic cycles are omitted"
        );
        Ok(())
    }

    #[test]
    fn repository_variants_are_captured_portably() -> gix_testtools::TestResult {
        // Sparse indexes were introduced in Git 2.34 and are one of the repository forms created by this fixture.
        let Some(fixture) = gix_testtools::scripted_fixture_writable_with_args_with_git_version(
            "make_repository_variants.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
            |version| version >= (2, 34, 0),
        )?
        else {
            return Ok(());
        };
        let main = gix_testtools::repository::snapshot_portable(fixture.path().join("main"))?;
        let linked = gix_testtools::repository::snapshot_portable(fixture.path().join("linked"))?;
        let bare = gix_testtools::repository::snapshot_portable(fixture.path().join("bare.git"))?;
        let unborn = gix_testtools::repository::snapshot_portable(fixture.path().join("unborn"))?;

        let shallow = gix_testtools::repository::snapshot_portable(fixture.path().join("shallow"))?;
        assert_eq!(shallow.commits.len(), 1, "history stops at the shallow boundary");

        let split = gix_testtools::repository::snapshot_portable(fixture.path().join("split.git"))?;
        assert!(
            split
                .worktree
                .iter()
                .any(|entry| entry.path == std::path::Path::new("tracked")),
            "core.worktree is resolved relative to the Git directory"
        );

        let configured = gix_testtools::repository::snapshot_portable(fixture.path().join("configured-original"))?;
        assert!(
            configured
                .worktree
                .iter()
                .any(|entry| entry.path == std::path::Path::new("configured-only")),
            "core.worktree overrides a worktree inferred during discovery"
        );
        let configured_bare = gix_testtools::repository::snapshot_portable(fixture.path().join("configured-bare"))?;
        assert!(
            configured_bare.worktree.is_empty(),
            "core.bare overrides a worktree inferred during discovery"
        );

        let sparse = gix_testtools::repository::snapshot_portable(fixture.path().join("sparse"))?;
        assert!(
            sparse.index.iter().any(|entry| entry.path == "hidden/deep/tracked"),
            "sparse directory entries are expanded to the paths represented by Git"
        );
        assert!(
            sparse.index.iter().all(|entry| entry.mode != 0o040000),
            "the rendered index contains no sparse-directory placeholders"
        );

        let replaced = gix_testtools::repository::snapshot_portable(fixture.path().join("replaced"))?;
        let head_id = match replaced.head {
            Head::Symbolic { id, .. } | Head::Detached(id) => id,
            Head::Unborn(_) => return Err("the replacement-ref fixture unexpectedly has an unborn HEAD".into()),
        };
        assert_eq!(
            replaced.commits.len(),
            2,
            "legacy grafts do not truncate the raw commit graph"
        );
        assert!(
            replaced
                .commits
                .iter()
                .find(|commit| commit.id == head_id)
                .is_some_and(|commit| commit.data.ends_with(b"\ngitlinks\n")),
            "snapshots contain raw commits without applying replacement refs"
        );

        insta::assert_snapshot!(format!("[main]\n{main}\n[linked]\n{linked}\n[bare]\n{bare}\n[unborn]\n{unborn}"), @r#"
        [main]
        HEAD refs/heads/main -> C1

        [config]
        [core]
            bare = false
        [submodule "submodule"]
            url = <normalized>/../source
            active = true

        [refs]
        refs/heads/linked = C1
        refs/heads/main = C1

        [commits]
        C0
          tree T0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          base

        C1
          tree T1
          parent C0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          gitlinks

        [index]
        tree = T1
        100644 B0 stage=0 ".gitmodules"
        160000 S0 stage=0 "embedded"
        160000 S1 stage=0 "submodule"
        100644 B1 stage=0 "tracked"

        [worktree]
        - file ".gitmodules" = "[submodule \"submodule\"]\n\tpath = submodule\n\turl = ../source\n"
        - dir  "embedded"
        - file "embedded/tracked" = "embedded\n"
        - dir  "submodule"
        - file "submodule/tracked" = "submodule-source\n"
        - file "tracked" = "superproject\n"
        - dir  "untracked-repository"
        - file "untracked-repository/tracked" = "untracked-repository\n"

        [linked]
        HEAD refs/heads/linked -> C1

        [config]
        [core]
            bare = false
        [submodule "submodule"]
            url = <normalized>/../source
            active = true

        [refs]
        refs/heads/linked = C1
        refs/heads/main = C1

        [commits]
        C0
          tree T0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          base

        C1
          tree T1
          parent C0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          gitlinks

        [index]
        tree = T1
        100644 B0 stage=0 ".gitmodules"
        160000 S0 stage=0 "embedded"
        160000 S1 stage=0 "submodule"
        100644 B1 stage=0 "tracked"

        [worktree]
        - file ".gitmodules" = "[submodule \"submodule\"]\n\tpath = submodule\n\turl = ../source\n"
        - dir  "embedded"
        - dir  "submodule"
        - file "tracked" = "superproject\n"

        [bare]
        HEAD refs/heads/main -> C1

        [config]
        [core]
            bare = true
        [remote "origin"]
            url = <normalized>/../main

        [refs]
        refs/heads/linked = C1
        refs/heads/main = C1

        [commits]
        C0
          tree T0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          base

        C1
          tree T1
          parent C0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          gitlinks

        [index]
        tree = T2

        [worktree]

        [unborn]
        HEAD unborn refs/heads/main

        [config]
        [core]
            bare = false

        [refs]

        [commits]
        [index]
        tree = T0

        [worktree]
        "#);
        Ok(())
    }

    #[test]
    fn state_is_a_stable_visual_snapshot() -> gix_testtools::TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_repository_state.sh")?;
        #[cfg(unix)]
        {
            let snapshot_name = format!("state_is_a_stable_visual_snapshot_{}", gix_testtools::object_hash());
            insta::assert_snapshot!(snapshot_name, gix_testtools::repository::snapshot(fixture.path())?);
        }
        insta::assert_snapshot!(gix_testtools::repository::snapshot_portable(fixture.path())?, @r#"
        HEAD refs/heads/main -> C0

        [config]
        [core]
            bare = false

        [refs]
        refs/heads/main = C0
        refs/heads/side = C1

        [commits]
        C0
          tree T0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946684800 +0000

          base

        C1
          tree T0
          parent C0
          author author <author@example.com> 946684800 +0000
          committer committer <committer@example.com> 946771200 +0000

          detached

        [index]
        tree = conflicted
        100644 B0 stage=1 "conflicted"
        100644 B1 stage=2 "conflicted"
        100644 B2 stage=3 "conflicted"
        100644 B3 stage=0 "nested/deep/tracked"
        100644 B4 stage=0 "staged"
        100644 B5 stage=0 "tracked"

        [worktree]
        - dir  "nested"
        - dir  "nested/deep"
        - file "nested/deep/tracked" = "nested\n"
        - file "staged" = "staged\n"
        - file "tracked" = "base\n"
        - file "untracked" = "untracked\n"
        "#);
        Ok(())
    }
}
