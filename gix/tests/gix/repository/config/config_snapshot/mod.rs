use gix::config::tree::{Branch, Core, Key, Pack, gitoxide};
use gix_testtools::TestResult;

use crate::{named_repo, repo_rw, repo_rw_opts};

#[cfg(feature = "credentials")]
mod credential_helpers;

#[test]
fn gitdir_includes_use_the_current_worktrees_git_dir() -> TestResult {
    let dir = gix_testtools::scripted_fixture_read_only("gitdir-include-worktree.sh")?;
    for checkout in ["main", "linked"] {
        let checkout = dir.join(checkout);
        let repo = gix::open_opts(&checkout, options_with_includes())?;
        let expected = std::fs::read_to_string(checkout.join("expected"))?;
        assert_eq!(
            repo.config_snapshot()
                .string("test.from")
                .expect("one condition matches"),
            expected.trim_end(),
            "the Git directory for {} matches Git's selection",
            checkout.display()
        );
    }
    Ok(())
}

#[test]
fn commit_auto_rollback() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    let default_abbrev = repo.head_id()?.to_string()[..7].to_owned();
    let short_abbrev = repo.head_id()?.to_string()[..4].to_owned();
    assert_eq!(repo.head_id()?.shorten()?.to_string(), default_abbrev);

    {
        let mut config = repo.config_snapshot_mut();
        config.set_raw_value(Core::ABBREV, "4")?;
        let repo = config.commit_auto_rollback()?;
        assert_eq!(repo.head_id()?.shorten()?.to_string(), short_abbrev);
    }

    assert_eq!(repo.head_id()?.shorten()?.to_string(), default_abbrev);

    let repo = {
        let mut config = repo.config_snapshot_mut();
        config.set_raw_value(Core::ABBREV, "4")?;
        let mut repo = config.commit_auto_rollback()?;
        assert_eq!(repo.head_id()?.shorten()?.to_string(), short_abbrev);
        // access to the mutable repo underneath
        repo.object_cache_size_if_unset(16 * 1024);
        repo.rollback()?
    };
    assert_eq!(repo.head_id()?.shorten()?.to_string(), default_abbrev);

    Ok(())
}

mod interpolate_path {
    use std::path::PathBuf;

    use gix_testtools::TestResult;

    #[test]
    fn strings_and_config_paths() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let repo = crate::named_repo("make_basic_repo.sh")?;
        assert_eq!(
            repo.interpolate_path("relative/sockets")?,
            PathBuf::from("relative/sockets"),
            "ordinary paths remain relative without filesystem checks"
        );
        assert_eq!(
            repo.interpolate_path("%(prefix)/sockets")?,
            repo.install_dir()?.join("sockets"),
            "the prefix is the directory containing the running executable"
        );
        assert_eq!(
            repo.interpolate_path(gix::config::Path::from(":(optional)does-not-exist"))?,
            PathBuf::from("does-not-exist"),
            "interpolation strips the optional marker without checking existence"
        );
        assert!(repo.interpolate_path("").is_err(), "empty paths cannot be interpolated");
        Ok(())
    }

    #[test]
    fn home_directory_respects_permissions() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let home = gix_testtools::tempfile::TempDir::new()?;
        let _environment = gix_testtools::isolate_git_environment()?.set("HOME", home.path().display().to_string());
        let repo = crate::named_repo("make_basic_repo.sh")?;
        assert!(
            repo.interpolate_path("~/sockets").is_err(),
            "isolated repository permissions deny use of the home directory"
        );

        let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
        let mut permissions = gix::open::Permissions::isolated();
        permissions.env.home = gix_sec::Permission::Allow;
        let mut repo = gix::open_opts(fixture, crate::util::restricted().permissions(permissions))?;
        assert_eq!(
            repo.interpolate_path("~")?,
            home.path(),
            "a bare tilde selects the home directory"
        );
        assert_eq!(
            repo.interpolate_path("~/sockets")?,
            home.path().join("sockets"),
            "permitted home-directory expansion uses the isolated environment"
        );
        repo.config_snapshot_mut()
            .set_value(&gix::config::tree::FsMonitor::SOCKET_DIR, "~/sockets")?;
        let path = repo
            .config_snapshot()
            .trusted_path(gix::config::tree::FsMonitor::SOCKET_DIR)?
            .expect("the socket directory is configured");
        assert_eq!(
            path.as_path(),
            home.path().join("sockets"),
            "direct access includes home-directory expansion"
        );
        let resolved = path.to_absolute_path_with_bases(std::iter::empty::<&str>())?;
        assert!(
            matches!(resolved, Some(std::borrow::Cow::Borrowed(_))),
            "an interpolated absolute path is borrowed and needs no base"
        );
        assert_eq!(
            resolved.as_deref(),
            Some(repo.interpolate_path("~/sockets")?.as_path()),
            "trusted configuration paths share the same interpolation context"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn byte_paths() -> TestResult {
        use std::os::unix::ffi::OsStrExt;

        use gix::bstr::ByteSlice;

        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let repo = crate::named_repo("make_basic_repo.sh")?;
        let input = b"sockets-\xff".as_bstr();
        assert_eq!(
            repo.interpolate_path(input)?.as_os_str().as_bytes(),
            input.as_bytes(),
            "native Unix paths retain non-UTF-8 bytes"
        );
        Ok(())
    }
}

#[test]
#[cfg(feature = "fsmonitor-daemon")]
fn fsmonitor_daemon_options_from_config() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    for (overrides, allow_remote, start_timeout) in [
        (&[][..], false, 60),
        (
            &["fsmonitor.allowRemote=true", "fsmonitor.startTimeout=12"][..],
            true,
            12,
        ),
        (
            &["fsmonitor.allowRemote=false", "fsmonitor.startTimeout=0"][..],
            false,
            0,
        ),
        (&["fsmonitor.startTimeout=1k"][..], false, 1024),
    ] {
        let mut repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated().config_overrides(overrides.iter().copied()),
        )?;
        let options = repo.fsmonitor_daemon_options()?;
        assert_eq!(options.allow_remote, allow_remote, "remote monitoring is opt-in");
        assert_eq!(
            options.start_timeout,
            std::time::Duration::from_secs(start_timeout),
            "startup uses configured seconds, including zero and Git's integer suffixes"
        );
        repo.config_snapshot_mut()
            .set_raw_value("fsmonitor.startTimeout", "27")?;
        assert_eq!(
            repo.fsmonitor_daemon_options()?.start_timeout,
            std::time::Duration::from_secs(27),
            "in-memory configuration overrides are resolved before daemon startup"
        );
    }
    Ok(())
}

#[test]
#[cfg(feature = "fsmonitor-daemon")]
fn fsmonitor_daemon_options_respect_the_configuration_filter() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let repo = gix::open_opts(
        &fixture,
        gix::open::Options::isolated()
            .config_overrides(["fsmonitor.allowRemote=true", "fsmonitor.startTimeout=-1"])
            .filter_config_section(|_| false),
    )?;
    let options = repo.fsmonitor_daemon_options()?;
    assert!(
        !options.allow_remote,
        "rejected configuration cannot enable remote monitoring"
    );
    assert_eq!(
        options.start_timeout,
        std::time::Duration::from_secs(60),
        "rejected startup settings cannot replace the default or cause validation errors"
    );
    Ok(())
}

mod trusted_path {
    use gix_testtools::TestResult;

    #[test]
    fn relative_paths_use_the_opening_directory_and_search_bases_in_order() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
        let _cwd = gix_testtools::set_current_dir(&fixture)?;
        let repo = gix::open_opts(
            "unborn",
            gix::open::Options::isolated().config_overrides(["my.path=HEAD", "my.optional=:(optional)HEAD"]),
        )?;
        let cwd = repo.current_dir();
        let _moved = gix_testtools::set_current_dir(cwd.join("all-untracked"))?;
        let config = repo.config_snapshot();
        let bases = ["unborn", "bare.git", ".git"];
        let path: gix::config::TrustedPath<'_> = config.trusted_path("my.path")?.expect("configured");
        assert!(!path.is_optional(), "ordinary paths do not require an existing file");
        assert_eq!(
            path.to_absolute_path()?.as_deref(),
            Some(cwd.join("HEAD").as_path()),
            "the default base is the opening directory, not the worktree or the new CWD"
        );
        assert_eq!(
            path.to_absolute_path_with_bases(bases)?.as_deref(),
            Some(cwd.join("unborn/HEAD").as_path()),
            "ordinary paths use the first base even when the file is missing"
        );
        assert!(
            path.to_absolute_path_with_bases(std::iter::empty::<&str>()).is_err(),
            "a relative path requires a base"
        );

        let optional = config
            .trusted_path("my.optional")?
            .expect("lookup defers existence checks");
        assert!(optional.is_optional(), "the optional marker survives interpolation");
        assert_eq!(
            optional.as_path(),
            std::path::Path::new("HEAD"),
            "direct access preserves a missing relative path without the optional marker"
        );
        let borrowed: &std::path::Path = &optional;
        assert_eq!(
            borrowed,
            optional.as_path(),
            "dereferencing does not resolve or probe the path"
        );
        assert_eq!(optional.to_absolute_path()?, None, "HEAD is absent at the fixture root");
        assert_eq!(
            optional.to_absolute_path_with_bases(bases)?.as_deref(),
            Some(cwd.join("bare.git/HEAD").as_path()),
            "relative bases use the opening directory and the first existing HEAD wins"
        );
        Ok(())
    }
}

#[test]
fn snapshot_mut_commit_and_forget() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    let repo = {
        let mut repo = repo.config_snapshot_mut();
        repo.set_value(&Core::ABBREV, "4")?;
        repo.commit()?
    };
    assert_eq!(repo.config_snapshot().integer("core.abbrev").expect("set"), 4);
    {
        let mut repo = repo.config_snapshot_mut();
        repo.set_raw_value(Core::ABBREV, "8")?;
        repo.forget();
    }
    assert_eq!(repo.config_snapshot().integer("core.abbrev"), Some(4));
    Ok(())
}

#[test]
fn changing_decode_limits_requires_reloading() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    let mut repo = gix::open_opts(
        fixture,
        crate::restricted().with_enforced_trust(gix::sec::Trust::Reduced),
    )?;
    let commit_id = repo.head_id()?.detach();
    let original_limits = repo.objects.store_ref().decode_limits();
    let overrides = [
        "gitoxide.objects.maxDecodeWorkspaceBytes=1",
        "gitoxide.objects.maxPackEntryBytes=0",
    ];

    let mut config = repo.config_snapshot_mut();
    config.append_config(overrides, gix::config::Source::Api)?;
    config.commit()?;
    assert_eq!(
        repo.config_snapshot()
            .integer(gitoxide::Objects::MAX_DECODE_WORKSPACE_BYTES),
        Some(1),
        "the snapshot reflects the new configuration"
    );
    assert_eq!(
        repo.objects.store_ref().decode_limits(),
        original_limits,
        "snapshot edits do not change the active limits"
    );
    assert!(
        repo.find_object(commit_id)?.data.len() > 1,
        "the old limit still applies"
    );

    repo.reload_with(|options| options.config_overrides(overrides))?;
    assert_eq!(
        repo.objects.store_ref().decode_limits(),
        gix_pack::data::DecodeLimits {
            max_entry_bytes: None,
            max_decode_workspace_bytes: Some(1),
        },
        "reloading applies the overrides to the object database"
    );
    let err = repo
        .find_object(commit_id)
        .expect_err("the new limit rejects the loose commit");
    assert!(
        err.is_resource_exhausted(),
        "the configured workspace limit applies: {err}"
    );
    Ok(())
}

#[test]
fn committing_loose_compression_requires_reopening_the_object_store() -> TestResult {
    use gix::objs::Write;

    fn loose_object_size(repo: &gix::Repository, id: gix::ObjectId) -> std::io::Result<u64> {
        let hex = id.to_string();
        std::fs::metadata(repo.git_dir().join("objects").join(&hex[..2]).join(&hex[2..])).map(|meta| meta.len())
    }

    let (mut repo, _tmp) = repo_rw("make_basic_repo.sh")?;
    let mut data = vec![b'a'; 128 * 1024];
    let compressed = repo.objects.write_buf(gix::objs::Kind::Blob, &data)?;
    let compressed_size = loose_object_size(&repo, compressed)?;

    let mut config = repo.config_snapshot_mut();
    config.set_value(&Core::LOOSE_COMPRESSION, "0")?;
    config.commit()?;

    data[0] = b'b';
    let still_compressed = repo.objects.write_buf(gix::objs::Kind::Blob, &data)?;
    let still_compressed_size = loose_object_size(&repo, still_compressed)?;

    repo.reload_with(|options| options.config_overrides(["core.looseCompression=0"]))?;

    data[1] = b'b';
    let uncompressed = repo.write_blob(&data)?;
    let uncompressed_size = loose_object_size(&repo, uncompressed.detach())?;
    assert!(
        uncompressed_size > compressed_size * 10 && uncompressed_size > still_compressed_size * 10,
        "the override should take effect after reopening the object store: {compressed_size}, {still_compressed_size} vs {uncompressed_size}"
    );
    Ok(())
}

#[test]
fn compression_levels() -> TestResult {
    use gix::zlib::Compression;

    let mut repo = named_repo("make_basic_repo.sh")?;
    assert_eq!(repo.loose_compression(), Compression::BEST_SPEED);
    assert_eq!(repo.pack_compression()?, Compression::DEFAULT);

    let mut config = repo.config_snapshot_mut();
    config.set_value(&Core::COMPRESSION, "4")?;
    config.commit()?;
    assert_eq!(repo.loose_compression(), Compression::new(4).expect("valid level"));
    assert_eq!(repo.pack_compression()?, Compression::new(4).expect("valid level"));

    let mut config = repo.config_snapshot_mut();
    config.set_value(&Core::LOOSE_COMPRESSION, "2")?;
    config.set_value(&Pack::COMPRESSION, "8")?;
    config.commit()?;
    assert_eq!(repo.loose_compression(), Compression::new(2).expect("valid level"));
    assert_eq!(repo.pack_compression()?, Compression::new(8).expect("valid level"));

    Ok(())
}

#[test]
fn values_are_set_in_memory_only() {
    let mut repo = named_repo("make_config_repo.sh").unwrap();
    let repo_clone = repo.clone();
    let key = "hallo.welt";
    let key_subsection = "branch.main.merge";
    assert_eq!(repo.config_snapshot().boolean(key), None, "no value there just yet");
    assert_eq!(repo.config_snapshot().string(key_subsection), None);

    {
        let mut config = repo.config_snapshot_mut();
        config.set_raw_value("hallo.welt", "true").unwrap();
        config
            .set_subsection_value(&Branch::MERGE, "main", "refs/heads/foo")
            .unwrap();
    }

    assert_eq!(
        repo.config_snapshot().boolean(key),
        Some(true),
        "value was set and applied"
    );
    assert_eq!(
        repo.config_snapshot()
            .string(key_subsection)
            .expect("value was just set"),
        "refs/heads/foo"
    );

    assert_eq!(
        repo_clone.config_snapshot().boolean(key),
        None,
        "values are not written back automatically nor are they shared between clones"
    );
    assert_eq!(repo_clone.config_snapshot().string(key_subsection), None);
}

#[test]
fn set_value_in_subsection() {
    let mut repo = named_repo("make_config_repo.sh").unwrap();
    {
        let mut config = repo.config_snapshot_mut();
        config
            .set_value(&gitoxide::Credentials::TERMINAL_PROMPT, "yes")
            .unwrap();
        assert_eq!(
            config
                .string(&*gitoxide::Credentials::TERMINAL_PROMPT.logical_name())
                .expect("just set"),
            "yes"
        );
    }
}

#[test]
fn apply_cli_overrides() -> TestResult {
    use gix::{bstr::BString, config::Snapshot};
    use gix_config::Source;

    let mut repo = named_repo("make_config_repo.sh").unwrap();
    let mut overrides = repo.config_snapshot_mut();
    overrides.append_config(["implicit.repeat=api"], Source::Api)?;
    overrides.append_config(
        [
            "a.b=c",
            "remote.origin.url=url",
            "implicit.bool-true",
            "implicit.bool-false=",
            "implicit.repeat=first",
            "implicit.repeat=",
            "implicit.repeat",
        ],
        Source::Cli,
    )?;
    overrides.commit()?;

    let config = repo.config_snapshot();
    assert_eq!(config.string("a.b").expect("present"), "c");
    assert_eq!(config.string("remote.origin.url").expect("present"), "url");
    assert_eq!(
        config.string("implicit.bool-true"),
        None,
        "no keysep is interpreted as 'not present' as we don't make up values"
    );
    assert_eq!(
        config.string("implicit.bool-false").expect("present"),
        "",
        "empty values are fine"
    );
    assert_eq!(
        config.boolean("implicit.bool-false"),
        Some(false),
        "empty values are boolean true"
    );
    assert_eq!(
        config.boolean("implicit.bool-true"),
        Some(true),
        "values without key-sep are true"
    );
    assert_eq!(
        Snapshot::string_implicit(&config, "implicit.repeat"),
        Some(None),
        "the most recent implicit occurrence wins over explicit values"
    );
    assert_eq!(
        config.strings_implicit("implicit.repeat"),
        Some(vec![
            Some(BString::from("api")),
            Some(BString::from("first")),
            Some(BString::default()),
            None,
        ]),
        "all occurrences are returned in order, distinguishing explicit empty strings from implicit values"
    );
    assert_eq!(
        Snapshot::string_implicit_filter(&config, "implicit.repeat", |meta| meta.source == Source::Api),
        Some(Some(BString::from("api"))),
        "the last accepted occurrence wins even when CLI overrides follow it"
    );
    assert_eq!(
        Snapshot::strings_implicit_filter(&config, "implicit.repeat", |meta| meta.source == Source::Cli),
        Some(vec![Some(BString::from("first")), Some(BString::default()), None]),
        "plural lookups preserve accepted explicit, empty, and implicit CLI values in order"
    );
    let reparsed = gix_config::File::from_bytes_no_includes(
        &config.plumbing().to_bstring(),
        gix_config::file::Metadata::default(),
        Default::default(),
    )?;
    assert_eq!(
        reparsed.boolean("implicit.bool-true")?,
        Some(true),
        "commented CLI overrides remain valid config when serialized"
    );

    Ok(())
}

#[test]
fn reload_reloads_on_disk_changes() -> TestResult {
    let (mut repo, _tmp) = repo_rw("make_config_repo.sh")?;
    assert_eq!(repo.config_snapshot().integer("core.abbrev"), None);
    let original_index = repo.index_path();
    let changed_index = repo.git_dir().join("changed-index");

    let config_path = repo.git_dir().join("config");
    let mut config = gix_config::File::from_path_no_includes(config_path.clone(), gix_config::Source::Local)?;
    config.set_raw_value("core.abbrev", "4")?;
    config.set_raw_value("gitoxide.core.indexFile", gix_path::into_bstr(&changed_index)?.as_ref())?;
    std::fs::write(config_path, config.to_bstring())?;

    assert_eq!(repo.config_snapshot().integer("core.abbrev"), None);
    assert_eq!(repo.index_path(), original_index, "repository locations remain cached");

    repo.reload()?;

    assert_eq!(repo.config_snapshot().integer("core.abbrev"), Some(4));
    assert_eq!(
        repo.index_path(),
        changed_index,
        "reload reapplies repository locations"
    );
    Ok(())
}

#[test]
fn reload_discards_in_memory_only_changes() -> TestResult {
    let mut repo = named_repo("make_config_repo.sh")?;

    repo.config_snapshot_mut().set_raw_value(Core::ABBREV, "4")?;
    assert_eq!(repo.config_snapshot().integer("core.abbrev"), Some(4));

    repo.reload()?;
    assert_eq!(repo.config_snapshot().integer("core.abbrev"), None);
    Ok(())
}

#[test]
fn reload_rebuilds_includes_even_when_the_file_was_empty_or_missing() -> TestResult {
    let (mut repo, _tmp) = repo_rw_opts("make_config_repo.sh", options_with_includes())?;
    let included_path = repo.workdir().expect("worktree repository").join("a.config");

    std::fs::write(&included_path, b"# no sections yet\n")?;
    repo.reload()?;
    assert_eq!(
        repo.config_snapshot()
            .string("a.local-override")
            .expect("root value remains"),
        "base"
    );

    std::fs::write(&included_path, b"[fresh]\nvalue = populated\n")?;
    repo.reload()?;
    assert_eq!(
        repo.config_snapshot().string("fresh.value").expect("new include value"),
        "populated"
    );

    std::fs::remove_file(&included_path)?;
    repo.reload()?;
    assert!(
        repo.config_snapshot().string("fresh.value").is_none(),
        "a missing include contributes no values"
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn reload_reapplies_per_file_safe_directory_trust() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let fixture = gix_testtools::scripted_fixture_writable("make_config_repo.sh")?;
    let included_path = fixture.path().join("a.config");
    let mut included = gix_config::File::from_path_no_includes(included_path.clone(), gix_config::Source::Local)?;
    included.set_raw_value(Core::SSH_COMMAND, "trusted-ssh")?;
    std::fs::write(&included_path, included.to_bstring())?;

    let global_path = fixture.path().join("global.config");
    let mut global = gix_config::File::new(gix_config::file::Metadata::from(gix_config::Source::User));
    global.set_raw_value(
        "safe.directory",
        gix_path::into_bstr(&std::fs::canonicalize(&included_path)?)?.as_ref(),
    )?;
    std::fs::write(&global_path, global.to_bstring())?;
    let _environment = _environment.set("GIT_CONFIG_GLOBAL", global_path.display().to_string());
    let mut permissions = gix::open::Permissions::isolated();
    permissions.config.user = true;
    permissions.config.includes = true;
    permissions.env.git_prefix = gix_sec::Permission::Allow;
    let mut repo = gix::open_opts(
        fixture.path(),
        gix::open::Options::isolated()
            .permissions(permissions)
            .with_trust(gix_sec::Trust::Reduced),
    )?;
    assert_eq!(
        repo.config_snapshot().trusted_program(Core::SSH_COMMAND)?,
        Some("trusted-ssh".into())
    );

    repo.reload()?;
    assert_eq!(
        repo.config_snapshot().trusted_program(Core::SSH_COMMAND)?,
        Some("trusted-ssh".into()),
        "reopening repeats per-file trust promotion"
    );
    Ok(())
}

#[test]
fn reload_resolves_onbranch_includes_from_unnamespaced_head() -> TestResult {
    use std::io::Write;

    let (mut repo, _tmp) = repo_rw_opts("make_config_repo.sh", options_with_includes())?;
    let current_branch = repo
        .head_name()?
        .expect("the fixture has a symbolic HEAD")
        .shorten()
        .to_string();
    let config_path = repo.git_dir().join("config");
    let worktree = repo.workdir().expect("worktree repository");
    std::fs::write(worktree.join("current-branch.config"), b"[refresh]\nbranch = current\n")?;
    std::fs::write(worktree.join("other-branch.config"), b"[refresh]\nbranch = other\n")?;

    let mut disk = gix_config::File::from_path_no_includes(config_path.clone(), gix_config::Source::Local)?;
    disk.set_raw_value("gitoxide.core.refsNamespace", "config-refresh")?;
    std::fs::write(&config_path, disk.to_bstring())?;
    std::fs::OpenOptions::new().append(true).open(&config_path)?.write_all(
        format!(
            "\n[includeIf \"onbranch:{current_branch}\"]\n  path = ../current-branch.config\n\
             [includeIf \"onbranch:config-refresh-other\"]\n  path = ../other-branch.config\n"
        )
        .as_bytes(),
    )?;
    repo.reload()?;
    assert!(repo.namespace().is_some(), "the reopened repository uses a namespace");
    assert_eq!(
        repo.config_snapshot()
            .string("refresh.branch")
            .expect("current include"),
        "current"
    );

    std::fs::write(repo.git_dir().join("HEAD"), b"ref: refs/heads/config-refresh-other\n")?;
    repo.reload()?;
    assert_eq!(
        repo.config_snapshot().string("refresh.branch").expect("new include"),
        "other",
        "HEAD conditions are resolved without the configured reference namespace"
    );
    Ok(())
}

#[test]
#[cfg(all(feature = "sha1", feature = "sha256"))]
fn reload_rebuilds_object_stores_for_a_new_object_format() -> TestResult {
    let (mut repo, _tmp) = repo_rw("make_config_repo.sh")?;
    let new_object_hash = match repo.object_hash() {
        gix::hash::Kind::Sha1 => gix::hash::Kind::Sha256,
        gix::hash::Kind::Sha256 => gix::hash::Kind::Sha1,
        _ => unreachable!("this test only enables SHA-1 and SHA-256"),
    };
    let config_path = repo.git_dir().join("config");
    let mut disk = gix_config::File::from_path_no_includes(config_path.clone(), gix_config::Source::Local)?;
    disk.set_raw_value("core.repositoryFormatVersion", "1")?;
    disk.set_raw_value("extensions.objectFormat", new_object_hash.to_string())?;
    std::fs::write(config_path, disk.to_bstring())?;

    repo.reload()?;
    assert_eq!(repo.object_hash(), new_object_hash);
    assert_eq!(repo.write_blob(b"new object format")?.kind(), new_object_hash);
    Ok(())
}

#[test]
fn reload_keeps_opening_overrides_and_discards_runtime_edits() -> TestResult {
    let options = options_with_includes().config_overrides(["refresh.open=from-options"]);
    let (mut repo, _tmp) = repo_rw_opts("make_config_repo.sh", options)?;
    repo.config_snapshot_mut()
        .append_config(["refresh.runtime=from-api"], gix_config::Source::Api)?;
    assert_eq!(
        repo.config_snapshot().string("refresh.runtime").expect("runtime value"),
        "from-api"
    );

    repo.reload()?;
    assert_eq!(
        repo.config_snapshot().string("refresh.open").expect("opening override"),
        "from-options"
    );
    assert!(
        repo.config_snapshot().string("refresh.runtime").is_none(),
        "reload discards transient API sections"
    );
    Ok(())
}

#[test]
fn thread_safe_object_store_retains_configuration_overrides() -> TestResult {
    use std::time::Duration;

    use gix::{fs::SharedPermissions, odb::store::RefreshMode, zlib::Compression};

    let mut repo = named_repo("make_packed_and_loose.sh")?;
    let packed_commit_id = repo
        .head_commit()?
        .parent_ids()
        .next()
        .expect("the head has a packed parent");
    repo.find_commit(packed_commit_id)?;
    let original = repo.objects.store();
    assert!(
        original.metrics().open_reachable_packs > 0,
        "the store has a loaded pack"
    );

    let mut config = repo.config_snapshot_mut();
    config.set_raw_value(Core::LOOSE_COMPRESSION, "4")?;
    config.set_raw_value(Core::SHARED_REPOSITORY, "group")?;
    config.set_raw_value(gitoxide::Objects::REFRESH_AFTER, "42")?;
    config.commit()?;

    let thread_safe = repo.into_sync();
    let handle = thread_safe.objects.to_handle();
    assert_eq!(
        handle.loose_compression,
        Compression::new(4).expect("valid compression level"),
        "new handles use the overridden loose compression"
    );
    assert_eq!(
        handle.shared_repository_permissions,
        SharedPermissions::Group,
        "new handles use the overridden sharing policy"
    );
    assert_eq!(
        handle.refresh,
        RefreshMode::AfterDuration(Duration::from_millis(42)),
        "new handles use the overridden refresh interval"
    );
    assert_eq!(
        thread_safe.objects.metrics(),
        original.metrics(),
        "both stores share the loaded packs and count the same live handles"
    );
    assert_eq!(
        original.to_handle().shared_repository_permissions,
        SharedPermissions::Umask,
        "the original store keeps its own defaults"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn shared_object_permissions_follow_configuration_and_repository_handles() -> crate::Result {
    use std::os::unix::fs::PermissionsExt;

    let (mut repo, _tmp) = repo_rw("make_config_repo.sh")?;
    let write = |repo: &gix::Repository, contents: &str, expected| -> crate::Result {
        let blob_id = repo.write_blob(contents)?.to_string();
        let path = repo.objects.store_ref().path().join(&blob_id[..2]).join(&blob_id[2..]);
        assert_eq!(
            path.metadata()?.permissions().mode() & 0o777,
            expected,
            "{contents}: object writes use this repository handle's current sharing policy"
        );
        Ok(())
    };
    repo.config_snapshot_mut()
        .set_raw_value("core.sharedRepository", "0640")?;
    write(&repo, "original policy", 0o440)?;

    let mut cloned = repo.clone();
    cloned
        .config_snapshot_mut()
        .set_raw_value("core.sharedRepository", "0600")?;
    write(&cloned, "clone with private policy", 0o400)?;
    write(&repo, "original retains shared policy", 0o440)?;
    write(
        &repo.clone().into_sync().to_thread_local(),
        "thread-safe roundtrip",
        0o440,
    )?;

    let mut config = repo.config_file_mut(repo.common_dir().join("config"))?;
    config.set_raw_value("core.sharedRepository", "0600")?;
    config.commit()?;
    repo.reload()?;
    write(&repo, "reloaded disk policy", 0o400)?;
    Ok(())
}

pub(crate) fn options_with_includes() -> gix::open::Options {
    let mut permissions = gix::open::Permissions::isolated();
    permissions.config.includes = true;
    gix::open::Options::isolated().permissions(permissions)
}

#[test]
fn overrides_preserve_value_bytes_like_git() -> TestResult {
    // Git reference: t0030-stripspace.sh case 21 and config.c at 6de20f6092dcf9bdb1c8efe03db4b70c82b423dd.
    let directory = gix_testtools::tempfile::tempdir()?;
    for value in ["\n", " \t value \r\n", "", "a=b", "\"quoted\""] {
        let assignment = format!("test.value={value}");
        let reference = gix_testtools::git_command(directory.path())
            .args(["-c", &assignment, "config", "--get", "test.value"])
            .output()?;
        assert!(reference.status.success(), "Git accepts the override");
        for options in [
            gix::open::Options::isolated().cli_overrides([assignment.as_str()]),
            gix::open::Options::isolated().config_overrides([assignment.as_str()]),
        ] {
            let config = gix::config(None, &options)?;
            let mut actual = config.string("test.value").expect("override is present").to_vec();
            actual.push(b'\n');
            assert_eq!(actual, reference.stdout, "override bytes survive unchanged: {value:?}");
        }
    }
    Ok(())
}
