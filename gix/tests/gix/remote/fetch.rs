mod shallow {
    use gix::remote::fetch::Shallow;

    #[test]
    fn undo() {
        assert_eq!(
            Shallow::undo(),
            Shallow::DepthAtRemote(2147483647u32.try_into().expect("known at compile time"))
        );
    }
}

#[cfg(any(feature = "blocking-network-client", feature = "async-network-client-async-std"))]
mod blocking_and_async_io {
    use gix_testtools::{Result, TestResult};

    use gix::{
        config::tree::Protocol,
        remote::{Direction::Fetch, fetch, fetch::Status},
    };

    use gix_protocol::bisync;
    use gix_testtools::tempfile::TempDir;
    use gix_utils::progress;

    use crate::{
        remote,
        remote::{into_daemon_remote_if_async, spawn_git_daemon_if_async},
        util::hex_to_id,
    };

    /// The objects `clone-as-base-with-changes` sends on top of what the client already has:
    /// the new commit, its tree, and the empty blob it adds.
    const PACK_OBJECTS_WITHOUT_TAG: &[&str] = &[
        "17f2f33324841332c4f6156b36ecde6e44d1bb23",
        "4d979abcde5cea47b079c38850828956c9382a56",
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    ];

    /// As above, plus the annotated tag object included when tags are fetched.
    const PACK_OBJECTS_WITH_TAG: &[&str] = &[
        "17f2f33324841332c4f6156b36ecde6e44d1bb23",
        "4d979abcde5cea47b079c38850828956c9382a56",
        "978f927e6397113757dfec6332e7d9c7e356ac25",
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    ];

    fn expected_pack_object_ids(sha1_hexes: &[&str]) -> Vec<gix::ObjectId> {
        let mut ids: Vec<_> = sha1_hexes.iter().copied().map(hex_to_id).collect();
        ids.sort();
        ids
    }

    /// Return the sorted object ids of the pack whose index was written to `index_path`.
    ///
    /// Prefer this over asserting the pack's `data_hash`/`index_hash`: those cover the *compressed*
    /// bytes, which differ between zlib implementations — a `zlib-ng`-linked `git` deflates some
    /// objects a byte smaller than stock zlib — while object ids hash uncompressed content and are
    /// therefore identical on every host.
    fn pack_object_ids(index_path: Option<&std::path::Path>, hash: gix::hash::Kind) -> Vec<gix::ObjectId> {
        let index = gix::odb::pack::index::File::at(index_path.expect("pack index was written"), hash)
            .expect("written index can be read back");
        let mut ids: Vec<_> = index
            .iter()
            .map(|e| e.expect("written index entry is valid").oid)
            .collect();
        ids.sort();
        ids
    }

    pub(crate) fn base_repo_path() -> String {
        gix::path::realpath(
            gix_testtools::scripted_fixture_read_only("make_remote_repos.sh")
                .expect("remote fixture is available")
                .join("base"),
        )
        .expect("the base repository path resolves")
        .to_string_lossy()
        .into_owned()
    }

    pub(crate) fn repo_path(name: &str) -> std::path::PathBuf {
        let dir =
            gix_testtools::scripted_fixture_read_only_with_args("make_fetch_repos.sh", [base_repo_path()]).unwrap();
        dir.join(name)
    }

    pub(crate) fn try_repo_rw(
        name: &str,
    ) -> std::result::Result<(gix::Repository, gix_testtools::tempfile::TempDir), gix_error::Error> {
        try_repo_rw_args(name, Vec::<String>::new(), Mode::FastClone)
    }

    pub(crate) enum Mode {
        FastClone,
        CloneWithShallowSupport,
    }

    pub(crate) fn try_repo_rw_args<S: Into<String>>(
        name: &str,
        args: impl IntoIterator<Item = S>,
        mode: Mode,
    ) -> std::result::Result<(gix::Repository, gix_testtools::tempfile::TempDir), gix_error::Error> {
        let dir = gix_testtools::scripted_fixture_writable_with_args_single_archive(
            "make_fetch_repos.sh",
            [{
                let mut url = base_repo_path();
                if matches!(mode, Mode::CloneWithShallowSupport) {
                    url.insert_str(0, "file://");
                }
                url
            }]
            .into_iter()
            .chain(args.into_iter().map(Into::into)),
            gix_testtools::Creation::Execute,
        )
        .unwrap();
        let repo = gix::open_opts(dir.path().join(name), crate::restricted())?;
        Ok((repo, dir))
    }

    pub(crate) fn repo_rw(name: &str) -> (gix::Repository, gix_testtools::tempfile::TempDir) {
        try_repo_rw(name).unwrap()
    }

    fn commit_empty(repo: &gix::Repository, message: &str) -> Result<gix::ObjectId> {
        Ok(repo
            .commit(
                "HEAD",
                message,
                gix::hash::ObjectId::empty_tree(repo.object_hash()),
                gix::commit::NO_PARENT_IDS,
            )?
            .detach())
    }

    fn init_repo(path: &std::path::Path) -> Result<gix::Repository> {
        Ok(gix::ThreadSafeRepository::init_opts(
            path,
            gix::create::Kind::WithWorktree,
            gix::create::Options::default(),
            crate::restricted(),
        )?
        .to_thread_local())
    }

    fn shallow_ids(repo: &gix::Repository, expected: &'static str) -> Result<Vec<gix::ObjectId>> {
        let commits = repo.shallow_commits()?.expect(expected);
        Ok(std::iter::once(commits.head)
            .chain(commits.tail.iter().copied())
            .collect())
    }

    #[test]
    #[cfg(feature = "blocking-network-client")]
    fn fetch_more_packs_than_can_be_handled() -> TestResult {
        // Isolated repository options don't sanitize the ambient Git config inherited by local `upload-pack`.
        // Use a child to keep clone/fetch I/O parallel without changing the parent environment.
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        use gix::{config::tree::User, error::MetadataValue, interrupt::is_triggered};
        use gix_odb::store::init::Slots;
        use gix_testtools::tempfile;
        fn create_empty_commit(repo: &gix::Repository) -> TestResult {
            let name = repo.head_name()?.expect("no detached head");
            repo.commit(
                name.as_bstr(),
                "empty",
                gix::hash::ObjectId::empty_tree(repo.object_hash()),
                repo.try_find_reference(name.as_ref())?.map(|r| r.id()),
            )?;
            Ok(())
        }
        fn check_fetch_output(
            repo: &gix::Repository,
            out: gix::remote::fetch::Outcome,
            expected_count: usize,
        ) -> gix_testtools::Result {
            for local_tracking_branch_name in out.ref_map.mappings.into_iter().filter_map(|m| m.local) {
                let r = repo.find_reference(&local_tracking_branch_name)?;
                r.id()
                    .object()
                    .expect("object should be present after fetching, triggering pack refreshes works");
                repo.head_ref()?.unwrap().set_target_id(r.id(), "post fetch")?;
            }
            check_odb_accessibility(repo, expected_count)?;
            Ok(())
        }
        fn check_odb_accessibility(repo: &gix::Repository, expected_count: usize) -> gix_testtools::Result {
            let mut count_unique = 0;
            // TODO: somehow there is a lot of duplication when receiving objects.
            let mut seen = gix_hashtable::HashSet::default();
            for id in repo.objects.iter()? {
                let id = id?;
                if !seen.insert(id) {
                    continue;
                }
                let _obj = repo.find_object(id)?;
                count_unique += 1;
            }
            assert_eq!(
                count_unique, expected_count,
                "Each round we receive exactly one commit, effectively"
            );
            Ok(())
        }
        for max_packs in 1..=3 {
            let remote_dir = tempfile::tempdir()?;
            let mut remote_repo =
                crate::init_repo_isolated(remote_dir.path(), gix::create::Kind::Bare)?.to_thread_local();
            {
                let mut config = remote_repo.config_snapshot_mut();
                config.set_value(&User::NAME, "author")?;
                config.set_value(&User::EMAIL, "email@example.com")?;
            }
            create_empty_commit(&remote_repo)?;

            let local_dir = tempfile::tempdir()?;
            let (local_repo, _) = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote_repo.path())?,
                local_dir.path(),
                gix::create::Kind::WithWorktree,
                Default::default(),
                gix::open::Options::isolated().object_store_slots(Slots::Limit(max_packs)),
            )?
            .fetch_only(gix::progress::Discard, &is_triggered)?;

            let remote_head_name = "refs/remotes/origin/HEAD";
            let default_branch = remote_repo.head_name()?.expect("the remote has a branch");
            assert_eq!(
                local_repo.find_remote("origin")?.default_branch()?,
                Some(default_branch),
                "the clone records the default branch without contacting the remote again"
            );
            assert!(
                local_repo
                    .find_reference(remote_head_name)?
                    .target()
                    .try_name()
                    .is_some(),
                "remote HEAD tracks the default symbolically so it follows subsequent fetches"
            );
            let remote = local_repo
                .branch_remote(
                    local_repo.head_ref()?.expect("branch available").name().shorten(),
                    Fetch,
                )
                .expect("remote is configured after clone")?;
            let minimum_slots = 5;
            let slots = Slots::AsNeededByDiskState {
                multiplier: 1.1,
                minimum: minimum_slots,
            };
            let one_more_than_minimum = minimum_slots + 1;
            for round_to_create_pack in 1..one_more_than_minimum {
                let expected_object_count = round_to_create_pack + 1 + 1 /* first commit + tree */;
                create_empty_commit(&remote_repo)?;
                match remote
                    .connect(Fetch)?
                    .prepare_fetch(gix::progress::Discard, Default::default())?
                    .receive(gix::progress::Discard, &is_triggered)
                {
                    Ok(out) => {
                        check_fetch_output(&local_repo, out, expected_object_count)?;
                        assert_eq!(
                            local_repo.find_reference(remote_head_name)?.peel_to_id()?,
                            remote_repo.head_id()?,
                            "remote HEAD follows the default tracking branch after fetching its new tip"
                        );
                    }
                    Err(err) => {
                        let context = err.metadata().next().expect("index capacity details");
                        assert_eq!(
                            (&context["current"], &context["needed"]),
                            (
                                &MetadataValue::from(max_packs),
                                &MetadataValue::from(round_to_create_pack + 1 - usize::from(max_packs))
                            ),
                            "each fetch adds one pack beyond the configured capacity"
                        );
                        // Open with automatic sizing to read the packs beyond the fixed limit.
                        let local_repo = gix::open_opts(
                            local_repo.path(),
                            gix::open::Options::isolated().object_store_slots(slots),
                        )?;
                        check_odb_accessibility(&local_repo, expected_object_count)?;
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "blocking-network-client")]
    fn collate_fetch_error() -> std::result::Result<(), gix_error::Error> {
        use gix::error::ResultExt;

        let (repo, _tmp) = try_repo_rw("two-origins")?;
        let remote = repo
            .head()?
            .into_remote(Fetch)
            .expect("present")?
            .with_fetch_tags(fetch::Tags::Included);

        remote
            .connect(Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .receive(gix::progress::Discard, &|| false)?;

        assert!(
            repo.path().join("HEAD").metadata().or_error()?.is_file(),
            "just to show off the 'Other' error type"
        );
        Ok(())
    }

    #[test]
    #[cfg(feature = "blocking-network-client")]
    fn fetch_uses_alternate_tips_only_for_canonical_objects_directories() -> TestResult {
        use gix::error::ResultExt;

        // Isolated repository options don't sanitize the ambient Git config inherited by local `upload-pack`.
        // Use a child to keep this clone parallel with other tests without changing the parent environment.
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_fetch_alternates.sh",
            None::<String>,
            gix_testtools::Creation::Execute,
        )?;
        let root = fixture.path();
        if !gix_testtools::fixture_has_symlinks(root)? {
            return Ok(());
        }
        assert!(
            std::fs::symlink_metadata(root.join("links/objects"))?.is_symlink(),
            "the entry named objects must be a symlink to the pool"
        );
        let alternates = root.join("git-client.git/objects/info/alternates");
        let (repo, out) = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(root.join("server"))?,
            root.join("gix-client.git"),
            gix::create::Kind::Bare,
            Default::default(),
            gix::open::Options::isolated(),
        )?
        // Exercise protocol negotiation, which native local clone does not perform.
        .configure_connection(|_| Ok(()))
        .configure_remote(move |r| {
            std::fs::copy(&alternates, r.repo().common_dir().join("objects/info/alternates")).or_erased()?;
            Ok(r)
        })
        .fetch_only(gix::progress::Discard, &|| false)?;

        assert_eq!(
            repo.head_id()?,
            gix::ObjectId::from_hex(std::fs::read(root.join("fetched-tip.git"))?.trim_ascii())?,
            "the malformed ref beside the object pool does not prevent fetching the same tip as Git"
        );
        let Status::Change { negotiate, .. } = out.status else {
            panic!("the remote has a new commit that requires receiving a pack");
        };
        let alternate_commit_id = gix::ObjectId::from_hex(std::fs::read(root.join("alternate-tip"))?.trim_ascii())?;
        assert!(
            negotiate
                .graph
                .get(&alternate_commit_id)
                .is_some_and(|commit| commit.data.flags.contains(gix::negotiate::Flags::COMPLETE)),
            "the parent repository of the canonical objects directory supplied its tip to negotiation"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn local_transport_fetches_head_against_remote_refs() -> TestResult {
        // Blocking local transport spawns `upload-pack`, which inherits ambient Git configuration.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let remote_dir = TempDir::new()?;
        let remote_repo = init_repo(remote_dir.path())?;
        let remote_main = commit_empty(&remote_repo, "remote-main")?;

        let local_dir = TempDir::new()?;
        let local_repo = init_repo(local_dir.path())?;
        let local_main = commit_empty(&local_repo, "local-main")?;
        assert_ne!(
            remote_main, local_main,
            "the regression requires matching refnames to resolve to different objects locally and remotely"
        );

        let daemon = spawn_git_daemon_if_async(remote_repo.workdir().expect("non-bare"))?;
        let mut remote = into_daemon_remote_if_async(
            local_repo
                .remote_at(gix::path::into_bstr(remote_repo.workdir().expect("non-bare"))?)?
                .with_fetch_tags(fetch::Tags::None),
            daemon.as_ref(),
            None,
        );
        remote.replace_refspecs(Some("+HEAD:refs/test/repo"), Fetch)?;

        let outcome = remote
            .connect(Fetch)
            .await?
            .prepare_fetch(gix::progress::Discard, Default::default())
            .await?
            .receive(gix::progress::Discard, &|| false)
            .await?;

        assert!(
            matches!(outcome.status, Status::Change { .. }),
            "the remote object is missing locally and must be fetched"
        );
        let fetched = local_repo.find_reference("refs/test/repo")?;
        assert_eq!(
            fetched.target().try_id(),
            Some(remote_main.as_ref()),
            "HEAD must resolve through the remote's symbolic target, not through the local ref with the same name"
        );
        assert_eq!(
            local_repo.find_reference("refs/heads/main")?.id(),
            local_main,
            "the local HEAD branch remains distinct from the fetched remote HEAD"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_ignores_dangling_symbolic_refs_during_negotiation() -> TestResult {
        // Blocking local transport spawns `upload-pack`, which inherits ambient Git configuration.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let remote_dir = TempDir::new()?;
        let remote_repo = init_repo(remote_dir.path())?;
        let remote_main = commit_empty(&remote_repo, "remote-main")?;

        let local_dir = TempDir::new()?;
        let local_repo = init_repo(local_dir.path())?;
        commit_empty(&local_repo, "local-main")?;
        std::fs::write(
            local_repo.common_dir().join("refs/heads").join("dangling-symbolic"),
            b"ref: refs/heads/missing\n",
        )?;

        let daemon = spawn_git_daemon_if_async(remote_repo.workdir().expect("non-bare"))?;
        let mut remote = into_daemon_remote_if_async(
            local_repo
                .remote_at(gix::path::into_bstr(remote_repo.workdir().expect("non-bare"))?)?
                .with_fetch_tags(fetch::Tags::None),
            daemon.as_ref(),
            None,
        );
        remote.replace_refspecs(Some("+HEAD:refs/remotes/origin/main"), Fetch)?;

        remote
            .connect(Fetch)
            .await?
            .prepare_fetch(gix::progress::Discard, Default::default())
            .await?
            .receive(gix::progress::Discard, &|| false)
            .await?;

        assert_eq!(
            local_repo.find_reference("refs/remotes/origin/main")?.id(),
            remote_main,
            "fetch negotiation ignores the dangling symbolic ref and updates the requested ref"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_with_multi_round_negotiation() -> TestResult {
        // Blocking local clone/fetch spawns `upload-pack`, which inherits ambient Git configuration.
        // Use a child to keep negotiation I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for (algorithm, expected_negotiation_rounds) in [
            (gix::negotiate::Algorithm::Consecutive, 4),
            (gix::negotiate::Algorithm::Skipping, 2),
        ] {
            for version in [
                gix::protocol::transport::Protocol::V1,
                gix::protocol::transport::Protocol::V2,
            ] {
                let (mut client_repo, _tmp) = {
                    let client_repo = remote::repo("multi_round/client");
                    let daemon = spawn_git_daemon_if_async(client_repo.workdir().expect("non-bare"))?;
                    let tmp = TempDir::new()?;
                    let source = if let Some(daemon) = &daemon {
                        format!("{}/", daemon.url).into()
                    } else {
                        gix::path::into_bstr(client_repo.git_dir())?.into_owned()
                    };
                    let repo = gix::prepare_clone(source, tmp.path())?
                        .fetch_only(gix::progress::Discard, &|| false)
                        .await?
                        .0;
                    assert_eq!(
                        repo.find_reference("refs/remotes/origin/HEAD")?
                            .target()
                            .try_name()
                            .map(gix::refs::FullNameRef::as_bstr),
                        Some(gix::bstr::BStr::new("refs/remotes/origin/b8")),
                        "cloning records the advertised default as a symbolic tracking reference"
                    );
                    assert_eq!(
                        repo.find_remote("origin")?
                            .default_branch()?
                            .as_ref()
                            .map(gix::refs::FullName::as_bstr),
                        Some(gix::bstr::BStr::new("refs/heads/b8")),
                        "the default branch is available offline in blocking and async clones"
                    );
                    (repo, tmp)
                };

                {
                    let mut config = client_repo.config_snapshot_mut();
                    config.set_value(
                        &gix::config::tree::Protocol::VERSION,
                        (version as u8).to_string().as_str(),
                    )?;
                    config.set_value(
                        &gix::config::tree::Fetch::NEGOTIATION_ALGORITHM,
                        algorithm.to_string().as_str(),
                    )?;
                }
                let server_repo = remote::repo("multi_round/server");
                let daemon = spawn_git_daemon_if_async(server_repo.workdir().expect("non-bare"))?;
                let remote = into_daemon_remote_if_async(
                    client_repo.remote_at(gix::path::into_bstr(server_repo.workdir().expect("non-bare"))?)?,
                    daemon.as_ref(),
                    None,
                );
                let changes = remote
                    .with_refspecs(Some("refs/heads/*:refs/remotes/origin/*"), Fetch)?
                    .connect(Fetch)
                    .await?
                    .prepare_fetch(gix::progress::Discard, Default::default())
                    .await?
                    .receive(gix::progress::Discard, &|| false)
                    .await?;

                match changes.status {
                    Status::Change {
                        write_pack_bundle,
                        negotiate,
                        ..
                    } => {
                        assert_eq!(
                            negotiate.rounds.len(),
                            expected_negotiation_rounds,
                            "we need multiple rounds"
                        );
                        // the server only has our `b1` and an extra commit or two.
                        assert_eq!(
                            write_pack_bundle.index.num_objects, 7,
                            "this is the number git gets as well, we are quite perfectly aligned :)"
                        );
                    }
                    _ => unreachable!("We expect a pack for sure"),
                }
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(all(unix, feature = "blocking-network-client"))]
    fn shallow_file_sharing_matches_git() -> TestResult {
        use std::{fs, os::unix::fs::PermissionsExt, path::Path};

        let mode = |path: &Path| -> std::io::Result<u32> { Ok(fs::metadata(path)?.permissions().mode() & 0o777) };
        for umask in [0o022, 0o077] {
            if !gix_testtools::run_with_umask(umask)? {
                continue;
            }
            let fixture = gix_testtools::scripted_fixture_read_only_with_args(
                "make_shared_repository_shallow_clones.sh",
                [format!("{umask:04o}")],
            )?;
            let temp = TempDir::new()?;
            for shared in ["group", "0640", "false"] {
                // Cover the requested-depth lock and the lock acquired for unsolicited shallow boundaries.
                for (source_name, request_depth) in [("base", true), ("base.shallow", false)] {
                    let source = fixture.join(source_name);
                    let git_path = fixture.join(format!("git-{shared}-{source_name}"));
                    let mut prepare = gix::clone::PrepareFetch::new(
                        gix::path::into_bstr(source)?,
                        temp.path().join(format!("gix-{shared}-{source_name}")),
                        gix::create::Kind::Bare,
                        Default::default(),
                        crate::restricted().config_overrides([format!("core.sharedRepository={shared}")]),
                    )?;
                    if request_depth {
                        prepare = prepare.with_shallow(fetch::Shallow::DepthAtRemote(2.try_into()?));
                    }
                    let (repo, _) = prepare.fetch_only(progress::Discard, &|| false)?;
                    let initial = if request_depth { "shallow.initial" } else { "shallow" };
                    assert_eq!(
                        mode(&repo.shallow_file()?)?,
                        mode(&git_path.join(initial))?,
                        "{source_name}: sharing={shared}, umask={umask:o} follows Git for initial boundaries"
                    );
                    if request_depth {
                        repo.head()?
                            .into_remote(Fetch)
                            .expect("clone configures its origin")?
                            .with_refspecs(Some("HEAD"), Fetch)?
                            .connect(Fetch)?
                            .prepare_fetch(progress::Discard, Default::default())?
                            .with_shallow(fetch::Shallow::Deepen(1))
                            .receive(progress::Discard, &|| false)?;
                        assert_eq!(
                            mode(&repo.shallow_file()?)?,
                            mode(&git_path.join("shallow"))?,
                            "sharing={shared}, umask={umask:o}: updated shallow boundaries retain Git's sharing policy"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn ordinary_fetch_rejects_a_shallow_file_override() -> TestResult {
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let daemon = spawn_git_daemon_if_async(repo_path("clone-as-base-with-changes"))?;
        let (mut repo, _tmp) = try_repo_rw("two-origins")?;
        for path in [
            "alternate-shallow",
            #[cfg(unix)]
            "/dev/null",
        ] {
            repo.config_snapshot_mut()
                .set_value(&gix::config::tree::gitoxide::Core::SHALLOW_FILE, path)?;
            let err = into_daemon_remote_if_async(repo.find_remote("changes-on-top-of-origin")?, daemon.as_ref(), None)
                .connect(Fetch)
                .await?
                .prepare_fetch(progress::Discard, Default::default())
                .await?
                .receive(progress::Discard, &|| false)
                .await
                .map(|_| ())
                .expect_err("even a fetch that doesn't request a shallow change rejects the override");
            assert!(err.is_unsupported(), "{path}: an override is unsupported in fetch");
            assert_eq!(
                err.to_string(),
                "Fetching with a shallow-file override is not supported; unset GIT_SHALLOW_FILE or gitoxide.core.shallowFile",
                "{path}: the error explains how to proceed"
            );
        }
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn ordinary_fetch_requires_local_history_at_remote_shallow_boundaries() -> TestResult {
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_fetch_from_shallow_remote.sh")?;
        let shallow_tip_commit_id = gix::open_opts(fixture.join("shallow"), crate::restricted())?
            .head_id()?
            .detach();
        let daemon = spawn_git_daemon_if_async(&fixture)?;
        let temp = TempDir::new()?;
        for version in ["1", "2"] {
            let mut repo = gix::ThreadSafeRepository::init_opts(
                temp.path().join(version),
                gix::create::Kind::WithWorktree,
                gix::create::Options {
                    object_hash: Some(shallow_tip_commit_id.kind()),
                    ..Default::default()
                },
                crate::restricted(),
            )?
            .to_thread_local();
            repo.config_snapshot_mut().set_value(&Protocol::VERSION, version)?;
            let remote = |name| -> Result<_> {
                Ok(into_daemon_remote_if_async(
                    repo.remote_at(gix::path::into_bstr(fixture.join(name))?)?
                        .with_refspecs(Some("HEAD:refs/remotes/origin/main"), Fetch)?
                        .with_fetch_tags(fetch::Tags::None),
                    daemon.as_ref(),
                    Some(name),
                ))
            };
            let result = remote("shallow")?
                .connect(Fetch)
                .await?
                .prepare_fetch(progress::Discard, Default::default())
                .await?
                .receive(progress::Discard, &|| false)
                .await;
            let err = result.expect_err("an ordinary fetch cannot establish a shallow boundary");
            assert!(err.is_validation(), "protocol v{version}: {err:#}");
            assert_eq!(
                err.to_string(),
                "The remote requires changing shallow boundaries, but no change was requested",
                "protocol v{version} fails because a different boundary would be needed"
            );
            assert!(
                !repo.is_shallow()?,
                "protocol v{version} leaves the repository complete"
            );
            assert!(
                repo.try_find_reference("refs/remotes/origin/main")?.is_none(),
                "protocol v{version} leaves refs that require a new boundary untouched"
            );

            for source in ["full", "shallow"] {
                remote(source)?
                    .connect(Fetch)
                    .await?
                    .prepare_fetch(progress::Discard, Default::default())
                    .await?
                    .receive(progress::Discard, &|| false)
                    .await?;
            }
            assert_eq!(
                repo.find_reference("refs/remotes/origin/main")?.id(),
                shallow_tip_commit_id,
                "protocol v{version} fetches new commits once their ancestry is present locally"
            );
            assert!(!repo.is_shallow()?, "protocol v{version} keeps the full local history");
        }
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_shallow_deepen_zero_does_not_fail() -> TestResult {
        // Even without deepening, blocking local transport spawns `upload-pack` with ambient Git config.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (repo, tmp) = try_repo_rw_args("two-origins", ["--depth=2"], Mode::CloneWithShallowSupport)?;
        let daemon = spawn_git_daemon_if_async(tmp.path().join("base"))?;
        let remote = into_daemon_remote_if_async(
            repo.head()?
                .into_remote(Fetch)
                .expect("present")?
                .with_fetch_tags(fetch::Tags::Included),
            daemon.as_ref(),
            None,
        );

        let prev_commits = repo.head_id()?.ancestors().all()?.count();

        let changes = remote
            .connect(Fetch)
            .await?
            .prepare_fetch(gix::progress::Discard, Default::default())
            .await?
            .with_shallow(fetch::Shallow::Deepen(0))
            .receive(gix::progress::Discard, &|| false)
            .await?;

        assert!(
            matches!(changes.status, Status::NoPackReceived { .. }),
            "we didn't negotiate at all, but ran all other ref updates"
        );
        assert_eq!(
            repo.head_id()?.ancestors().all()?.count(),
            prev_commits,
            "no more commits are available - we didn't fetch anything and there would be nothing to fetch"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_shallow_deepen_not_possible() -> TestResult {
        // Blocking local transport spawns `upload-pack`, which inherits ambient Git configuration.
        // Isolate it in a child to keep shallow-fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (repo, tmp) = try_repo_rw_args("two-origins", ["--depth=2"], Mode::CloneWithShallowSupport)?;
        let daemon = spawn_git_daemon_if_async(tmp.path().join("base"))?;
        let remote = into_daemon_remote_if_async(
            repo.head()?
                .into_remote(Fetch)
                .expect("present")?
                .with_fetch_tags(fetch::Tags::Included),
            daemon.as_ref(),
            None,
        );

        assert_eq!(
            shallow_ids(&repo, "shallow clone")?,
            [
                hex_to_id("2d9d136fb0765f2e24c44a0f91984318d580d03b"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552")
            ]
        );
        let prev_commits = repo.head_id()?.ancestors().all()?.count();
        let changes = remote
            .connect(Fetch)
            .await?
            .prepare_fetch(gix::progress::Discard, Default::default())
            .await?
            .with_shallow(fetch::Shallow::Deepen(1))
            .receive(gix::progress::Discard, &|| false)
            .await?;

        assert!(
            matches!(changes.status, Status::Change {write_pack_bundle, ..} if write_pack_bundle.index.num_objects == 0),
            "we get an empty pack as there is nothing to do"
        );

        assert_eq!(
            shallow_ids(&repo, "shallow clone")?,
            [
                hex_to_id("2d9d136fb0765f2e24c44a0f91984318d580d03b"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552")
            ],
            "the base is shallow, and so is the clone, and we can't extend further"
        );
        assert_eq!(
            repo.head_id()?.ancestors().all()?.count(),
            prev_commits,
            "no more commits are available - there simply isn't more information"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_empty_pack() -> TestResult {
        // Even without receiving a pack, blocking local transport spawns `upload-pack` with ambient Git config.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for version in [
            gix::protocol::transport::Protocol::V1,
            gix::protocol::transport::Protocol::V2,
        ] {
            for (shallow_args, expected) in [(None, [1, 7, 7]), (Some("--depth=2"), [1, 2, 2])] {
                if version == gix::protocol::transport::Protocol::V1 && shallow_args.is_some() {
                    // TODO: We cannot yet handle shallow mode for V1 as it will send shallow-info as part of the handshake :/.
                    //       It's probably not the most important thing to be able to clone from a shallow remote anyway.
                    continue;
                }
                for (fetch_tags, expected_ref_count) in [fetch::Tags::None, fetch::Tags::Included, fetch::Tags::All]
                    .into_iter()
                    .zip(expected)
                {
                    let (mut repo, _tmp) = try_repo_rw_args(
                        "two-origins",
                        shallow_args,
                        if shallow_args.is_some() {
                            Mode::CloneWithShallowSupport
                        } else {
                            Mode::FastClone
                        },
                    )?;
                    let daemon = spawn_git_daemon_if_async(
                        repo.workdir()
                            .expect("non-bare")
                            .ancestors()
                            .nth(1)
                            .expect("parent")
                            .join("base"),
                    )?;
                    repo.config_snapshot_mut().set_value(
                        &gix::config::tree::Protocol::VERSION,
                        (version as u8).to_string().as_str(),
                    )?;
                    let mut remote = into_daemon_remote_if_async(
                        repo.head()?
                            .into_remote(Fetch)
                            .expect("present")?
                            .with_fetch_tags(fetch_tags),
                        daemon.as_ref(),
                        None,
                    );
                    remote.replace_refspecs(Some("HEAD:refs/remotes/origin/does-not-yet-exist"), Fetch)?;

                    let res = remote
                        .connect(Fetch)
                        .await?
                        .prepare_fetch(gix::progress::Discard, Default::default())
                        .await?
                        .receive(gix::progress::Discard, &|| false)
                        .await?;

                    match res.status {
                        fetch::Status::NoPackReceived {
                            update_refs,
                            negotiate: _,
                            dry_run,
                        } => {
                            assert_eq!(
                                update_refs.edits.len(),
                                expected_ref_count,
                                "{shallow_args:?}|{fetch_tags:?}"
                            );
                            assert!(!dry_run, "we actually perform the operation");
                        }
                        _ => unreachable!(
                            "{shallow_args:?}|{fetch_tags:?}: default negotiation is able to realize nothing is required and doesn't get to receiving a pack"
                        ),
                    }
                }
            }
        }
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_pack_without_local_destination() -> TestResult {
        // Blocking local transport spawns `upload-pack`, which inherits ambient Git configuration.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let daemon = spawn_git_daemon_if_async(repo_path("clone-as-base-with-changes"))?;
        for (fetch_tags, expected_pack_objects, expected_ref_edits) in [
            (gix::remote::fetch::Tags::None, PACK_OBJECTS_WITHOUT_TAG, 0),
            (gix::remote::fetch::Tags::Included, PACK_OBJECTS_WITH_TAG, 7),
            (gix::remote::fetch::Tags::All, PACK_OBJECTS_WITH_TAG, 7),
        ] {
            let (repo, _tmp) = repo_rw("two-origins");
            let mut remote = into_daemon_remote_if_async(
                repo.find_remote("changes-on-top-of-origin")?
                    .with_fetch_tags(fetch_tags),
                daemon.as_ref(),
                None,
            );
            remote.replace_refspecs(Some("HEAD"), Fetch)?;

            let res: gix::remote::fetch::Outcome = remote
                .connect(Fetch)
                .await?
                .prepare_fetch(gix::progress::Discard, Default::default())
                .await?
                .receive(gix::progress::Discard, &|| false)
                .await?;

            match res.status {
                gix::remote::fetch::Status::Change {
                    write_pack_bundle,
                    update_refs,
                    negotiate,
                } => {
                    assert_eq!(negotiate.rounds.len(), 1);
                    assert_eq!(
                        pack_object_ids(write_pack_bundle.index_path.as_deref(), repo.object_hash()),
                        expected_pack_object_ids(expected_pack_objects),
                        "{fetch_tags:?}: the pack contains exactly the expected objects"
                    );
                    assert!(
                        write_pack_bundle
                            .data_path
                            .as_deref()
                            .is_some_and(std::path::Path::is_file)
                    );
                    assert!(
                        write_pack_bundle
                            .index_path
                            .as_deref()
                            .is_some_and(std::path::Path::is_file)
                    );
                    assert_eq!(update_refs.edits.len(), expected_ref_edits, "{fetch_tags:?}");
                    assert_eq!(
                        write_pack_bundle
                            .keep_path
                            .as_deref()
                            .is_some_and(std::path::Path::is_file),
                        update_refs.edits.is_empty(),
                        ".keep are kept if there was no edit to prevent `git gc` from clearing out the pack as it's not referred to necessarily"
                    );
                }
                _ => unreachable!(
                    "Naive negotiation sends the same have and wants, resulting in an empty pack (technically no change, but we don't detect it) - empty packs are fine"
                ),
            }
        }
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetching_a_missing_explicit_ref_fails_even_if_ls_refs_returns_nothing() -> TestResult {
        // Blocking local ref discovery spawns `upload-pack` with ambient Git config, even for a missing ref.
        // Isolate it in a child to keep Git I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let daemon = spawn_git_daemon_if_async({
            let mut p = repo_path("base");
            p.pop();
            p
        })?;
        let (repo, _tmp) = repo_rw("two-origins");
        let mut remote = into_daemon_remote_if_async(
            repo.find_remote("origin")?.with_fetch_tags(fetch::Tags::None),
            daemon.as_ref(),
            "base",
        );
        remote.replace_refspecs(Some("refs/heads/does-not-exist"), Fetch)?;

        let err = remote
            .connect(Fetch)
            .await?
            .prepare_fetch(gix::progress::Discard, Default::default())
            .await?
            .receive(gix::progress::Discard, &|| false)
            .await
            .unwrap_err();

        assert!(
            err.is_not_found(),
            "a missing source can be classified without parsing diagnostics"
        );
        assert_eq!(
            err.metadata_merged().get("ref"),
            Some(&gix::error::MetadataValue::from(
                b"refs/heads/does-not-exist".as_slice()
            )),
            "the failure identifies the requested source"
        );
        Ok(())
    }

    #[bisync::bisync]
    #[cfg_attr(feature = "blocking-network-client", test)]
    #[cfg_attr(feature = "async-network-client-async-std", async_std::test)]
    async fn fetch_pack() -> TestResult {
        // Blocking local transport spawns `upload-pack`, which inherits ambient Git configuration.
        // Isolate it in a child to keep fetch I/O parallel without changing the parent environment.
        #[cfg(feature = "blocking-network-client")]
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let daemon = spawn_git_daemon_if_async({
            let mut p = repo_path("base");
            p.pop();
            p
        })?;
        for version in [
            None,
            Some(gix::protocol::transport::Protocol::V2),
            Some(gix::protocol::transport::Protocol::V1),
        ] {
            let (mut repo, _tmp) = repo_rw("two-origins");
            if let Some(version) = version {
                repo.config_snapshot_mut()
                    .set_raw_value(Protocol::VERSION, (version as u8).to_string().as_str())?;
            }

            // No updates
            {
                let remote = into_daemon_remote_if_async(repo.find_remote("origin")?, daemon.as_ref(), "base");
                {
                    remote
                        .connect(Fetch)
                        .await?
                        .prepare_fetch(progress::Discard, Default::default())
                        .await?;
                    // early drops are fine and won't block.
                }
                let outcome = remote
                    .connect(Fetch)
                    .await?
                    .prepare_fetch(progress::Discard, Default::default())
                    .await?
                    .receive(progress::Discard, &|| false)
                    .await?;
                assert!(matches!(
                    outcome.status,
                    gix::remote::fetch::Status::NoPackReceived { .. }
                ));
            }

            // Some updates to be fetched
            for dry_run in [true, false] {
                let remote = into_daemon_remote_if_async(
                    repo.find_remote("changes-on-top-of-origin")?
                        .with_fetch_tags(gix::remote::fetch::Tags::None),
                    daemon.as_ref(),
                    "clone-as-base-with-changes",
                );
                let outcome: gix::remote::fetch::Outcome = remote
                    .connect(Fetch)
                    .await?
                    .prepare_fetch(progress::Discard, Default::default())
                    .await?
                    .with_dry_run(dry_run)
                    .receive(progress::Discard, &|| false)
                    .await?;
                let refs = match outcome.status {
                    fetch::Status::Change {
                        write_pack_bundle,
                        update_refs,
                        negotiate,
                    } => {
                        assert_eq!(negotiate.rounds.len(), 1);
                        assert_eq!(write_pack_bundle.pack_version, gix::odb::pack::data::Version::V2);
                        assert_eq!(write_pack_bundle.object_hash, repo.object_hash());
                        assert_eq!(
                            write_pack_bundle.index.index_version,
                            gix::odb::pack::index::Version::V2
                        );
                        assert_eq!(
                            pack_object_ids(write_pack_bundle.index_path.as_deref(), repo.object_hash()),
                            expected_pack_object_ids(PACK_OBJECTS_WITH_TAG),
                            "{dry_run}: these 4 objects are what git sends with 'consecutive' negotiation style; \
                             a completely naive negotiation would send 33"
                        );
                        assert!(write_pack_bundle.data_path.is_some_and(|f| f.is_file()));
                        assert!(write_pack_bundle.index_path.is_some_and(|f| f.is_file()));
                        assert_eq!(update_refs.edits.len(), 2);

                        let edit = &update_refs.edits[0];
                        assert_eq!(edit.name, "refs/remotes/changes-on-top-of-origin/main");
                        assert!(
                            edit.change.new_value().expect("no deletion").try_id().is_some(),
                            "a simple peeled ref"
                        );
                        let edit = &update_refs.edits[1];
                        assert_eq!(edit.name, "refs/remotes/changes-on-top-of-origin/symbolic");
                        match version.unwrap_or_default() {
                            gix::protocol::transport::Protocol::V2 => {
                                assert!(
                                    edit.change.new_value().expect("no deletion").try_name().is_none(),
                                    "{version:?} on the remote this is a symbolic ref to a tag, but we don't pull tags, hence we point to the tag object itself (instead of the refname)"
                                );
                            }
                            gix::protocol::transport::Protocol::V1 => {
                                assert!(
                                    edit.change.new_value().expect("no deletion").try_id().is_some(),
                                    "on the remote this is a symbolic ref, but in V1 symrefs are never visible"
                                );
                            }
                            gix::protocol::transport::Protocol::V0 => {
                                unreachable!("we don't test this here as there is no need")
                            }
                        }

                        assert!(
                            !write_pack_bundle.keep_path.is_some_and(|f| f.is_file()),
                            ".keep files are deleted if there is one edit"
                        );

                        update_refs
                    }
                    fetch::Status::NoPackReceived {
                        dry_run,
                        update_refs,
                        negotiate: _,
                    } => {
                        assert!(
                            dry_run,
                            "the only reason we receive no pack is if we are in dry-run mode"
                        );
                        update_refs
                    }
                };

                assert_eq!(
                    refs.updates,
                    vec![
                        fetch::refs::Update {
                            mode: fetch::refs::update::Mode::New,
                            type_change: None,
                            edit_index: Some(0),
                        },
                        fetch::refs::Update {
                            mode: fetch::refs::update::Mode::New,
                            type_change: None,
                            edit_index: Some(1),
                        }
                    ]
                );
                for (_update, mapping, _spec, edit) in refs.iter_mapping_updates(
                    &outcome.ref_map.mappings,
                    remote.refspecs(Fetch),
                    &outcome.ref_map.extra_refspecs,
                ) {
                    let edit = edit.expect("refedit present even if it's a no-op");
                    if dry_run {
                        match edit.change.new_value().expect("no deletions") {
                            gix_ref::TargetRef::Object(id) => {
                                assert_eq!(id, mapping.remote.as_id().expect("no unborn"));
                            }
                            gix_ref::TargetRef::Symbolic(target) => {
                                assert_eq!(target, mapping.remote.as_target().expect("no direct ref"));
                            }
                        }
                        assert!(
                            repo.try_find_reference(edit.name.as_ref())?.is_none(),
                            "no ref created in dry-run mode"
                        );
                    } else {
                        let r = repo.find_reference(edit.name.as_ref()).unwrap();
                        match r.target() {
                            gix_ref::TargetRef::Object(id) => {
                                assert_eq!(
                                    id,
                                    mapping.remote.as_id().expect("no unborn"),
                                    "local reference should point to remote id"
                                );
                            }
                            gix_ref::TargetRef::Symbolic(target) => {
                                assert_eq!(target, mapping.remote.as_target().expect("no direct ref"));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(feature = "blocking-network-client")]
mod prune {
    use gix::remote::{Direction, fetch};
    use gix_testtools::TestResult;

    fn fixture() -> gix_testtools::Result<(gix_testtools::tempfile::TempDir, gix::Repository)> {
        let fixture = gix_testtools::scripted_fixture_writable_with_args(
            "make_fetch_prune_repo.sh",
            std::iter::empty::<String>(),
            gix_testtools::Creation::Execute,
        )?;
        let repo = gix::open_opts(fixture.path().join("client"), crate::restricted())?;
        Ok((fixture, repo))
    }

    fn ref_map(repo: &gix::Repository) -> gix::Result<fetch::RefMap> {
        let remote = repo.find_remote("origin")?.with_fetch_tags(fetch::Tags::All);
        let (map, _) = remote
            .connect(Direction::Fetch)?
            .ref_map(gix::progress::Discard, Default::default())?;
        Ok(map)
    }

    #[test]
    fn prune_fetch_refs_matches_git_and_honors_dry_run() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for use_git in [true, false] {
            let (_fixture, repo) = fixture()?;
            let ref_map = ref_map(&repo)?;
            if use_git {
                gix_testtools::git(
                    repo.workdir().expect("non-bare fixture"),
                    "remote prune --dry-run origin",
                )?;
            } else {
                let edits = repo.prune_fetch_refs(&ref_map, fetch::prune::Options { dry_run: true })?;
                assert_eq!(edits.len(), 1, "only the stale tracking branch is eligible");
                assert_eq!(edits[0].name.as_bstr(), "refs/remotes/origin/stale");
            }
            assert!(
                repo.try_find_reference("refs/remotes/origin/stale")?.is_some(),
                "dry-run preserves the stale branch"
            );
            if use_git {
                gix_testtools::git(repo.workdir().expect("non-bare fixture"), "remote prune origin")?;
            } else {
                let edits = repo.prune_fetch_refs(&ref_map, Default::default())?;
                assert_eq!(edits.len(), 1);
                assert!(
                    repo.prune_fetch_refs(&ref_map, Default::default())?.is_empty(),
                    "pruning is repeatable"
                );
            }
            assert!(
                repo.try_find_reference("refs/remotes/origin/stale")?.is_none(),
                "stale tracking branches are removed"
            );
            for name in [
                "refs/remotes/origin/keep",
                "refs/remotes/origin/shared",
                "refs/remotes/origin/excluded",
                "refs/remotes/origin/symbolic",
                "refs/tags/stale-tag",
            ] {
                assert!(repo.try_find_reference(name)?.is_some(), "{name} is retained");
            }
        }
        Ok(())
    }

    #[test]
    fn prune_fetch_refs_can_prune_explicitly_mapped_tags() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for use_git in [true, false] {
            let (_fixture, repo) = fixture()?;
            gix_testtools::git(
                repo.workdir().expect("non-bare fixture"),
                "config --add remote.origin.fetch +refs/tags/*:refs/tags/*",
            )?;
            let repo = gix::open_opts(repo.workdir().expect("non-bare fixture"), crate::restricted())?;
            if use_git {
                gix_testtools::git(repo.workdir().expect("non-bare fixture"), "remote prune origin")?;
            } else {
                let edits = repo.prune_fetch_refs(&ref_map(&repo)?, Default::default())?;
                assert_eq!(edits.len(), 2, "explicit tag mappings participate in pruning");
            }
            assert!(
                repo.try_find_reference("refs/tags/stale-tag")?.is_none(),
                "the explicitly mapped stale tag is removed"
            );
        }
        Ok(())
    }

    #[test]
    fn prune_fetch_refs_preserves_checked_out_branches_and_rolls_back_lock_failures() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (_fixture, repo) = fixture()?;
        let ref_map = ref_map(&repo)?;
        let lock = repo.git_dir().join("refs/remotes/origin/stale.lock");
        std::fs::write(&lock, b"another writer")?;
        repo.prune_fetch_refs(&ref_map, Default::default())
            .expect_err("an existing lock blocks pruning");
        assert!(
            repo.try_find_reference("refs/remotes/origin/stale")?.is_some(),
            "failed pruning preserves the stale reference"
        );
        std::fs::remove_file(lock)?;
        let mut remote = repo.find_remote("origin")?;
        remote.replace_refspecs(["refs/heads/missing:refs/heads/main"], Direction::Fetch)?;
        let (map, _) = remote
            .connect(Direction::Fetch)?
            .ref_map(gix::progress::Discard, Default::default())?;
        repo.prune_fetch_refs(&map, Default::default())
            .expect_err("a checked-out branch cannot be pruned");
        assert!(
            repo.find_reference("refs/heads/main").is_ok(),
            "the checked-out branch is retained"
        );
        Ok(())
    }

    #[test]
    fn fetching_with_pruning_handles_reference_directory_collisions_like_git() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for use_git in [true, false] {
            let (fixture, repo) = fixture()?;
            gix_testtools::git(fixture.path().join("server"), "branch stale/child main")?;
            let workdir = repo.workdir().expect("non-bare fixture");
            gix_testtools::git(workdir, "config --unset-all remote.origin.fetch")?;
            gix_testtools::git(
                workdir,
                "config remote.origin.fetch +refs/heads/*:refs/remotes/origin/*",
            )?;
            let repo = gix::open_opts(workdir, crate::restricted())?;
            for dry_run in [true, false] {
                if use_git {
                    gix_testtools::git(
                        workdir,
                        if dry_run {
                            "fetch --prune --dry-run --no-tags origin"
                        } else {
                            "fetch --prune --no-tags origin"
                        },
                    )?;
                } else {
                    let remote = repo.find_remote("origin")?.with_fetch_tags(fetch::Tags::None);
                    let outcome = remote
                        .connect(Direction::Fetch)?
                        .prepare_fetch(gix::progress::Discard, Default::default())?
                        .with_prune(true)
                        .with_dry_run(dry_run)
                        .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())?;
                    assert!(
                        outcome
                            .pruned
                            .iter()
                            .any(|edit| edit.name.as_bstr() == "refs/remotes/origin/stale"),
                        "the outcome reports the stale ref"
                    );
                }
                assert_eq!(
                    repo.try_find_reference("refs/remotes/origin/stale")?.is_some(),
                    dry_run,
                    "the old flat reference is retained only for dry-run"
                );
                assert_eq!(
                    repo.try_find_reference("refs/remotes/origin/stale/child")?.is_some(),
                    !dry_run,
                    "the new nested reference is created after pruning"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn fetching_can_ignore_missing_explicit_refspecs_and_prune_their_destinations() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let (_fixture, repo) = fixture()?;
        let mut remote = repo.find_remote("origin")?.with_fetch_tags(fetch::Tags::None);
        remote.replace_refspecs(["refs/heads/absent:refs/remotes/origin/stale"], Direction::Fetch)?;
        remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())
            .expect_err("missing exact refs fail by default");
        let outcome = remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .with_prune(true)
            .with_missing_refs_allowed(true)
            .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())?;
        assert_eq!(outcome.pruned.len(), 1, "the missing ref's stale destination is pruned");
        assert!(repo.try_find_reference("refs/remotes/origin/stale")?.is_none());
        assert!(
            matches!(outcome.status, fetch::Status::NoPackReceived { .. }),
            "an empty selection receives no objects"
        );
        Ok(())
    }
}

#[cfg(feature = "blocking-network-client")]
#[test]
fn forced_updates_respect_the_shallow_boundary() -> gix_testtools::TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    let expected = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    gix_testtools::git(
        expected.path().join("client"),
        "fetch --depth=1 --no-tags ../source +refs/heads/other:refs/remotes/origin/main",
    )?;
    let local = gix::open_opts(fixture.path().join("client"), gix::open::Options::isolated())?;
    let mut remote = local
        .remote_at(gix::path::into_bstr(fixture.path().join("source"))?)?
        .with_fetch_tags(gix::remote::fetch::Tags::None);
    remote.replace_refspecs(
        ["+refs/heads/other:refs/remotes/origin/main"],
        gix::remote::Direction::Fetch,
    )?;
    let outcome = remote
        .connect(gix::remote::Direction::Fetch)?
        .prepare_fetch(gix::progress::Discard, Default::default())?
        .with_shallow(gix::remote::fetch::Shallow::DepthAtRemote(1.try_into()?))
        .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())?;
    let updates = match outcome.status {
        gix::remote::fetch::Status::Change { update_refs, .. }
        | gix::remote::fetch::Status::NoPackReceived { update_refs, .. } => update_refs,
    };
    assert_eq!(updates.updates[0].mode, gix::remote::fetch::refs::update::Mode::Forced);
    assert_eq!(
        gix_testtools::git(local.git_dir(), "rev-parse refs/remotes/origin/main")?,
        gix_testtools::git(expected.path().join("client"), "rev-parse refs/remotes/origin/main")?
    );
    Ok(())
}

#[cfg(feature = "blocking-network-client")]
#[test]
fn fetch_does_not_walk_through_present_parents_of_a_shallow_commit() -> gix_testtools::TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    let expected = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    let output = gix_testtools::git_command(expected.path().join("client"))
        .args([
            "fetch",
            "--depth=1",
            "--no-tags",
            "../source",
            "refs/heads/main:refs/heads/selected",
        ])
        .output()?;
    assert!(
        !output.status.success(),
        "Git rejects the update because the advertised tip is shallow"
    );
    let local = gix::open_opts(fixture.path().join("client"), gix::open::Options::isolated())?;
    let mut remote = local
        .remote_at(gix::path::into_bstr(fixture.path().join("source"))?)?
        .with_fetch_tags(gix::remote::fetch::Tags::None);
    remote.replace_refspecs(["refs/heads/main:refs/heads/selected"], gix::remote::Direction::Fetch)?;
    let outcome = remote
        .connect(gix::remote::Direction::Fetch)?
        .prepare_fetch(gix::progress::Discard, Default::default())?
        .with_shallow(gix::remote::fetch::Shallow::DepthAtRemote(1.try_into()?))
        .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())?;
    let updates = match outcome.status {
        gix::remote::fetch::Status::Change { update_refs, .. }
        | gix::remote::fetch::Status::NoPackReceived { update_refs, .. } => update_refs,
    };
    assert_eq!(
        updates.updates[0].mode,
        gix::remote::fetch::refs::update::Mode::RejectedNonFastForward
    );
    assert_eq!(
        gix_testtools::git(local.git_dir(), "rev-parse refs/heads/selected")?,
        gix_testtools::git(expected.path().join("client"), "rev-parse refs/heads/selected")?
    );
    Ok(())
}

#[cfg(feature = "blocking-network-client")]
#[test]
fn fetch_fast_forward_checks_do_not_assume_monotonic_commit_times() -> gix_testtools::TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    let expected = gix_testtools::scripted_fixture_writable("make_shallow_forced_fetch_repo.sh")?;
    gix_testtools::git(
        expected.path().join("client-skew"),
        "fetch --no-tags ../source refs/heads/skew:refs/heads/selected",
    )?;
    let local = gix::open_opts(fixture.path().join("client-skew"), gix::open::Options::isolated())?;
    let mut remote = local
        .remote_at(gix::path::into_bstr(fixture.path().join("source"))?)?
        .with_fetch_tags(gix::remote::fetch::Tags::None);
    remote.replace_refspecs(["refs/heads/skew:refs/heads/selected"], gix::remote::Direction::Fetch)?;
    let outcome = remote
        .connect(gix::remote::Direction::Fetch)?
        .prepare_fetch(gix::progress::Discard, Default::default())?
        .receive(gix::progress::Discard, &std::sync::atomic::AtomicBool::default())?;
    let updates = match outcome.status {
        gix::remote::fetch::Status::Change { update_refs, .. }
        | gix::remote::fetch::Status::NoPackReceived { update_refs, .. } => update_refs,
    };
    assert_eq!(
        updates.updates[0].mode,
        gix::remote::fetch::refs::update::Mode::FastForward
    );
    assert_eq!(
        gix_testtools::git(local.git_dir(), "rev-parse refs/heads/selected")?,
        gix_testtools::git(expected.path().join("client-skew"), "rev-parse refs/heads/selected")?
    );
    Ok(())
}
