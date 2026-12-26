use std::path::Path;

use gix::{
    clone::destination_from_url,
    create::Kind::{Bare, WithWorktree},
};
use gix_testtools::TestResult;

use crate::{remote, util::restricted};

#[cfg(all(feature = "worktree-mutation", feature = "blocking-network-client"))]
mod blocking_io {
    use gix_testtools::{Result, TestResult};
    use std::{borrow::Cow, path::Path, sync::atomic::AtomicBool};

    use crate::{
        remote,
        util::{hex_to_id, restricted},
    };
    use gix::{
        bstr::{BStr, BString},
        config::tree::{Clone, Core, Init, Key},
        refs::transaction::PreviousValue,
        remote::{
            Direction,
            fetch::{Shallow, refmap::SpecIndex},
        },
    };
    use gix_object::bstr::ByteSlice;
    use gix_ref::TargetRef;
    use gix_refspec::parse::Operation;

    const EXISTING_CONTENT: &[u8] = b"Pre-existing user content.\n";
    const EXISTING_HEAD_CONTENT: &[u8] = b"ref: refs/heads/pre-existing\n";

    #[test]
    fn native_local_clone_matches_git_without_git_executable() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix::path::realpath(gix_testtools::scripted_fixture_read_only(
            "make_native_local_fetch_repo.sh",
        )?)?;
        let root = gix_testtools::tempfile::tempdir()?;
        for (name, bare, depth, source) in [
            ("worktree", false, None, "source"),
            ("bare", true, None, "source"),
            ("shallow", false, Some(2), "source"),
            ("empty", false, None, "empty"),
        ] {
            let expected_path = root.path().join(format!("git-{name}")).join("nested");
            let native_path = root.path().join(name).join("native");
            let mut command = gix_testtools::git_command(root.path());
            command.args(["clone", "--no-local", "--origin=upstream"]);
            if bare {
                command.arg("--bare");
            }
            if let Some(depth) = depth {
                command.arg(format!("--depth={depth}"));
            }
            let output = command.arg(fixture.join(source)).arg(&expected_path).output()?;
            assert!(output.status.success(), "{name}: {}", output.stderr.as_bstr());
            let native = {
                let _environment = gix_testtools::Env::new()
                    .set("PATH", root.path().to_string_lossy())
                    .set("GIT_EXEC_PATH", root.path().to_string_lossy());
                let mut prepare = gix::clone::PrepareFetch::new(
                    gix::path::into_bstr(fixture.join(source))?,
                    &native_path,
                    if bare {
                        gix::create::Kind::Bare
                    } else {
                        gix::create::Kind::WithWorktree
                    },
                    Default::default(),
                    gix::open::Options::isolated(),
                )?
                .with_remote_name("upstream")?;
                if let Some(depth) = depth {
                    prepare = prepare.with_shallow(Shallow::DepthAtRemote(depth.try_into()?));
                }
                if bare {
                    prepare.fetch_only(gix::progress::Discard, &|| false)?.0
                } else {
                    prepare
                        .fetch_then_checkout(gix::progress::Discard, &|| false)?
                        .0
                        .main_worktree(gix::progress::Discard, &|| false)?
                        .0
                }
            };
            let expected = gix::open_opts(&expected_path, gix::open::Options::isolated())?;
            assert_eq!(
                std::fs::read(native.git_dir().join("HEAD"))?,
                std::fs::read(expected.git_dir().join("HEAD"))?,
                "{name}: clone selects the same HEAD"
            );
            let references = |repo: &gix::Repository| -> TestResult<Vec<(String, gix_ref::Target)>> {
                let mut refs = repo
                    .references()?
                    .all()?
                    .map(|reference| {
                        let reference = reference?;
                        Ok((reference.name().as_bstr().to_string(), reference.target().into_owned()))
                    })
                    .collect::<gix::Result<Vec<_>>>()?;
                refs.sort_by(|left, right| left.0.cmp(&right.0));
                Ok(refs)
            };
            assert_eq!(
                references(&native)?,
                references(&expected)?,
                "{name}: branch, tag and remote HEAD layout"
            );
            assert_eq!(
                std::fs::read(native.git_dir().join("shallow")).ok(),
                std::fs::read(expected.git_dir().join("shallow")).ok(),
                "{name}: shallow boundaries"
            );
            if !bare {
                assert_eq!(
                    std::fs::read(native_path.join("file")).ok(),
                    std::fs::read(expected_path.join("file")).ok()
                );
            }
            gix_testtools::git(native.git_dir(), "fsck --strict --no-reflogs")?;
        }
        Ok(())
    }

    #[test]
    fn checkout_filters_receive_operation_environment() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix::path::realpath(gix_testtools::scripted_fixture_read_only(
            "make_native_local_fetch_repo.sh",
        )?)?;
        let root = gix_testtools::tempfile::tempdir()?;
        let attributes = root.path().join("attributes");
        std::fs::write(&attributes, "file filter=environment\n")?;
        let destination = root.path().join("clone");
        let _environment = gix_testtools::Env::new().set("PATH", root.path().to_string_lossy());
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(fixture.join("source"))?,
            &destination,
            gix::create::Kind::WithWorktree,
            Default::default(),
            gix::open::Options::isolated().config_overrides([
                format!("core.attributesFile={}", attributes.display()),
                "filter.environment.smudge=printf '%s' \"$GIX_CLONE_FILTER_VALUE\"".into(),
                "filter.environment.required=true".into(),
            ]),
        )?;
        let (checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (_, outcome) = checkout
            .with_command_environment([("GIX_CLONE_FILTER_VALUE".into(), "from child environment".into())])
            .main_worktree(gix::progress::Discard, &|| false)?;
        assert!(
            outcome.errors.is_empty() && outcome.collisions.is_empty(),
            "checkout succeeded"
        );
        assert_eq!(
            std::fs::read(destination.join("file"))?,
            b"from child environment",
            "clone passes its literal operation environment to smudge filters"
        );
        assert!(
            std::env::var_os("GIX_CLONE_FILTER_VALUE").is_none(),
            "parent environment is unchanged"
        );
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn inherited_core_symlinks_false_is_respected() -> TestResult {
        let _environment = gix_testtools::isolate_git_environment()?;
        use gix_sec::Permission;

        let fixture = gix_testtools::scripted_fixture_read_only("make_clone_with_symlink.sh")?;
        let destination = gix_testtools::tempfile::TempDir::new()?;
        let global = destination.path().join("global.config");
        std::fs::write(
            &global,
            "[core]
                symlinks = false",
        )?;
        let _environment = _environment.set("GIT_CONFIG_GLOBAL", global.display().to_string());

        let mut permissions = gix::open::Permissions::isolated();
        permissions.config.user = true;
        permissions.env.git_prefix = Permission::Allow;
        let mut capabilities = gix_fs::Capabilities {
            symlink: true,
            ..Default::default()
        };
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(fixture.join("source.git"))?,
            destination.path().join("clone"),
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                fs_capabilities: Some(capabilities),
                ..Default::default()
            },
            gix::open::Options::isolated().permissions(permissions),
        )?;
        let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        let link = repo.workdir().expect("worktree repository").join("link");
        assert!(
            !std::fs::symlink_metadata(&link)?.file_type().is_symlink(),
            "inherited core.symlinks=false must disable symlink checkout even if the probe supports them"
        );
        assert_eq!(
            std::fs::read(link)?,
            b"target",
            "the link target is written as a plain file"
        );
        assert_eq!(
            gix::open_opts(repo.git_dir(), gix::open::Options::isolated())?
                .config_snapshot()
                .boolean(gix::config::tree::Core::SYMLINKS),
            None,
            "a successful probe must not persist core.symlinks=true and mask inherited configuration"
        );

        capabilities.symlink = false;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(fixture.join("source.git"))?,
            destination.path().join("probe-disables-symlinks"),
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                fs_capabilities: Some(capabilities),
                ..Default::default()
            },
            gix::open::Options::isolated()
                .permissions(permissions)
                .config_overrides(["core.symlinks=true"]),
        )?;
        let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;
        assert!(
            !std::fs::symlink_metadata(repo.workdir().expect("worktree repository").join("link"))?
                .file_type()
                .is_symlink(),
            "a failed symlink probe must override configuration that enables symlinks"
        );
        assert_eq!(
            gix::open_opts(repo.git_dir(), gix::open::Options::isolated())?
                .config_snapshot()
                .boolean(gix::config::tree::Core::SYMLINKS),
            Some(false),
            "a failed probe is persisted like Git"
        );
        Ok(())
    }

    #[test]
    fn clone_rewrites_the_spelling_it_saves() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_read_only("make_remote_repos.sh")?;
        let _cwd = gix_testtools::set_current_dir(&fixture)?;
        let cwd = std::env::current_dir()?;
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let replacement = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(cwd.join("base"))?);
        let expected_url = std::fs::read_to_string(cwd.join("expected-clone-url"))?;
        let absolute_local_path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(cwd.join("./clone"))?);

        for (name, source, expected) in [
            (
                "url",
                "https://MiXeD.example:443/repo",
                BStr::new(expected_url.trim_end()),
            ),
            ("path", "./clone", absolute_local_path.as_ref()),
        ] {
            let expected_path = replacement.clone();
            let (repo, _) = gix::clone::PrepareFetch::new(
                source,
                tmp.path().join(name),
                gix::create::Kind::Bare,
                Default::default(),
                restricted().config_overrides([
                    "protocol.https.allow=never".into(),
                    format!("url.{replacement}.insteadOf={expected}"),
                ]),
            )?
            .configure_remote(move |remote| {
                assert_eq!(
                    remote.url(Direction::Fetch).expect("clone has a source").path.as_bstr(),
                    expected_path.as_ref(),
                    "clone matches the rewrite before choosing its transport destination"
                );
                Ok(remote)
            })
            .fetch_only(gix::progress::Discard, &|| false)?;
            let reopened = gix::open_opts(repo.git_dir(), restricted())?;
            assert_eq!(
                reopened
                    .config_snapshot()
                    .string("remote.origin.url")
                    .expect("clone saved its origin URL")
                    .as_bstr(),
                expected,
                "clone saves the spelling used for matching, not the parsed or rewritten URL"
            );
        }
        Ok(())
    }

    fn shallow_ids(repo: &gix::Repository, expected: &'static str) -> Result<Vec<gix::ObjectId>> {
        let commits = repo.shallow_commits()?.expect(expected);
        // `gix_shallow::read` returns these sorted by id; the expected side is sorted via `sorted(...)`.
        Ok(std::iter::once(commits.head)
            .chain(commits.tail.iter().copied())
            .collect())
    }

    fn sorted(ids: impl IntoIterator<Item = gix::ObjectId>) -> Vec<gix::ObjectId> {
        let mut ids: Vec<_> = ids.into_iter().collect();
        ids.sort();
        ids
    }

    #[test]
    fn fetch_shallow_no_checkout_then_unshallow() -> TestResult {
        // Local Git transport children read ambient config independently of repository options.
        // Process isolation keeps the shallow fetch and unshallow I/O off the shared serial lock.
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let called_configure_remote = std::sync::Arc::new(AtomicBool::default());
        let remote_name = "special";
        let desired_fetch_tags = gix::remote::fetch::Tags::Included;
        let mut prepare = gix::prepare_clone(gix::path::into_bstr(remote::repo("base").path())?, tmp.path())?
            .with_remote_name(remote_name)?
            .configure_remote({
                move |r| {
                    called_configure_remote.store(true, std::sync::atomic::Ordering::Relaxed);
                    let mut r = r.with_fetch_tags(desired_fetch_tags);
                    r.replace_refspecs(
                        [
                            BString::from(format!("refs/heads/main:refs/remotes/{remote_name}/main")),
                            "+refs/tags/b-tag:refs/tags/b-tag".to_owned().into(),
                        ],
                        Direction::Fetch,
                    )?;
                    Ok(r)
                }
            })
            .with_shallow(Shallow::DepthAtRemote(2.try_into()?));
        let (repo, _out) = prepare.fetch_only(gix::progress::Discard, &|| false)?;
        drop(prepare);

        assert_eq!(
            shallow_ids(&repo, "shallow")?,
            sorted([
                hex_to_id("27e71576a6335294aa6073ab767f8b36bdba81d0"),
                hex_to_id("2d9d136fb0765f2e24c44a0f91984318d580d03b"),
                hex_to_id("82024b2ef7858273337471cbd1ca1cedbdfd5616"),
                hex_to_id("b5152869aedeb21e55696bb81de71ea1bb880c85")
            ]),
            "shallow information is written"
        );

        let shallow_commit_count = repo.head_id()?.ancestors().all()?.count();
        let remote = repo.head()?.into_remote(Direction::Fetch).expect("present")?;

        remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .with_shallow(Shallow::undo())
            .receive(gix::progress::Discard, &|| false)?;

        assert!(repo.shallow_commits()?.is_none(), "the repo isn't shallow anymore");
        assert!(
            !repo.is_shallow()?,
            "both methods agree - if there are no shallow commits, it shouldn't think the repo is shallow"
        );
        assert!(
            !repo.shallow_file()?.exists(),
            "when the repo is not shallow anymore, there is no need for a shallow file"
        );
        assert!(
            repo.head_id()?.ancestors().all()?.count() > shallow_commit_count,
            "there are more commits now as the history is complete"
        );

        Ok(())
    }

    #[test]
    fn shallow_clone_uses_single_branch_refspec() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let (repo, _out) = gix::prepare_clone(gix::path::into_bstr(remote::repo("base").path())?, tmp.path())?
            .with_shallow(Shallow::DepthAtRemote(1.try_into()?))
            .fetch_only(gix::progress::Discard, &|| false)?;

        assert!(repo.is_shallow()?, "repository should be shallow");

        // Verify that only a single-branch refspec was configured
        let remote = repo.find_remote("origin")?;
        let refspecs: Vec<_> = remote
            .refspecs(Direction::Fetch)
            .iter()
            .map(|spec| spec.to_ref().to_bstring())
            .collect();

        assert_eq!(refspecs.len(), 1, "shallow clone should have only one fetch refspec");

        // The refspec should be for a single branch (main), not a wildcard
        let refspec_str = refspecs[0].to_str()?;
        assert_eq!(
            refspec_str, "+refs/heads/main:refs/remotes/origin/main",
            "shallow clone refspec should not use wildcard and should be the main branch: {refspec_str}"
        );
        assert_remote_default_branch(&repo, "origin", "refs/remotes/origin/main", "refs/heads/main")?;

        Ok(())
    }

    #[test]
    fn shallow_clone_with_ambiguous_branch_and_tag_name_prefers_branch() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("make_remote_repos.sh")?;
        let remote_repo = gix::open_opts(fixture.path().join("base"), restricted())?;
        let branch_name = "b";
        remote_repo.tag_reference(
            branch_name,
            remote_repo.find_reference("refs/heads/main")?.id(),
            PreviousValue::MustNotExist,
        )?;

        let destination = gix_testtools::tempfile::TempDir::new()?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            destination.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .with_ref_name(Some(branch_name))?
        .with_shallow(Shallow::DepthAtRemote(1.try_into()?));

        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        let checked_out_ref = repo.head_ref()?.expect("head points to ref");
        assert_eq!(
            checked_out_ref, "refs/heads/b",
            "branches win over same-named tags, matching git clone --branch"
        );
        assert_eq!(
            checked_out_ref
                .remote_ref_name(gix::remote::Direction::Fetch)
                .transpose()?
                .unwrap(),
            "refs/heads/b",
            "branch merge configuration records the chosen branch"
        );

        let remote = repo.find_remote("origin")?;
        let refspecs: Vec<_> = remote
            .refspecs(Direction::Fetch)
            .iter()
            .map(|spec| spec.to_ref().to_bstring().to_str().expect("valid utf8").to_owned())
            .collect();
        assert_eq!(
            refspecs,
            vec!["+refs/heads/b:refs/remotes/origin/b"],
            "the shallow clone follows only the chosen branch"
        );
        assert_eq!(
            remote.default_branch()?,
            None,
            "the remote default main cannot be recorded symbolically when only b is tracked"
        );
        assert!(
            repo.try_find_reference("refs/remotes/origin/HEAD")?.is_none(),
            "Git creates no tracking HEAD when its source is excluded"
        );

        Ok(())
    }

    #[test]
    fn from_shallow_prohibited_with_option() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let err = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base.shallow").path())?,
            tmp.path(),
            gix::create::Kind::Bare,
            Default::default(),
            gix::open::Options::isolated().config_overrides([Clone::REJECT_SHALLOW.validated_assignment_fmt(&true)?]),
        )?
        .fetch_only(gix::progress::Discard, &|| false)
        .unwrap_err();
        insta::assert_debug_snapshot!(err, "the configured rejection is a validation failure", @"Receiving objects from shallow remotes is prohibited due to the value of `clone.rejectShallow`");
        assert!(err.is_validation(), "the configured rejection is a validation failure");
        assert!(
            err.classify()
                .filter(|classification| classification.class() == gix_error::Class::Validation)
                .any(|classification| classification.error().is::<gix_error::Message>()),
            "the rejected shallow clone retains its typed validation cause"
        );
        Ok(())
    }

    #[test]
    fn from_shallow_allowed_by_default() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let (repo, _change) =
            gix::prepare_clone(gix::path::into_bstr(remote::repo("base.shallow").path())?, tmp.path())?
                .with_in_memory_config_overrides(Some("my.marker=1"))
                .fetch_only(gix::progress::Discard, &|| false)?;
        assert_eq!(
            shallow_ids(&repo, "present")?,
            sorted([
                hex_to_id("2d9d136fb0765f2e24c44a0f91984318d580d03b"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552"),
            ])
        );
        assert_eq!(
            repo.config_snapshot().boolean("my.marker"),
            Some(true),
            "configuration overrides are set in time"
        );
        assert_eq!(
            gix::open_opts(repo.git_dir(), gix::open::Options::isolated())?
                .config_snapshot()
                .boolean("my.marker"),
            None,
            "these options are not persisted"
        );
        Ok(())
    }

    #[test]
    fn pack_entry_limit_set_at_open_applies_to_initial_fetch() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let destination = gix_testtools::tempfile::TempDir::new()?;
        let err = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            destination.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted().config_overrides(["gitoxide.objects.maxPackEntryBytes=1"]),
        )?
        .fetch_only(gix::progress::Discard, &|| false)
        .expect_err("the initial pack contains entries larger than one inflated byte");
        assert!(
            err.is_resource_exhausted(),
            "fetch reports the configured entry limit: {err}"
        );
        Ok(())
    }

    #[test]
    fn from_non_shallow_then_deepen_then_deepen_since_to_unshallow() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let (repo, _change) = gix::prepare_clone(gix::path::into_bstr(remote::repo("base").path())?, tmp.path())?
            .with_shallow(Shallow::DepthAtRemote(2.try_into()?))
            .configure_remote(|mut r| {
                r.replace_refspecs(Some("refs/heads/main:refs/remotes/origin/main"), Direction::Fetch)?;
                Ok(r)
            })
            .fetch_only(gix::progress::Discard, &|| false)?;

        assert!(repo.is_shallow()?);
        assert_eq!(
            shallow_ids(&repo, "present")?,
            sorted([
                hex_to_id("2d9d136fb0765f2e24c44a0f91984318d580d03b"),
                hex_to_id("dfd0954dabef3b64f458321ef15571cc1a46d552"),
            ])
        );

        let shallow_commit_count = repo.head_id()?.ancestors().all()?.count();

        let remote = repo.head()?.into_remote(Direction::Fetch).expect("present")?;
        remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .with_shallow(Shallow::Deepen(1))
            .receive(gix::progress::Discard, &|| false)?;

        assert_eq!(
            shallow_ids(&repo, "present")?,
            sorted([
                hex_to_id("27e71576a6335294aa6073ab767f8b36bdba81d0"),
                hex_to_id("82024b2ef7858273337471cbd1ca1cedbdfd5616"),
                hex_to_id("b5152869aedeb21e55696bb81de71ea1bb880c85"),
            ]),
            "the shallow boundary was changed"
        );
        assert!(
            repo.head_id()?.ancestors().all()?.count() > shallow_commit_count,
            "there are more commits now as the history was deepened"
        );

        let shallow_commit_count = repo.head_id()?.ancestors().all()?.count();
        remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .with_shallow(Shallow::Since {
                cutoff: gix::date::Time::new(1112354053, 0),
            })
            .receive(gix::progress::Discard, &|| false)?;

        assert!(
            !repo.is_shallow()?,
            "the cutoff date is before the first commit, effectively unshallowing"
        );
        assert!(
            repo.head_id()?.ancestors().all()?.count() > shallow_commit_count,
            "there is even more commits than previously"
        );
        Ok(())
    }

    #[test]
    fn from_non_shallow_by_deepen_exclude_then_deepen_to_unshallow() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let excluded_leaf_refs = ["g", "h", "j"];

        let (repo, _change) = gix::prepare_clone(gix::path::into_bstr(remote::repo("base").path())?, tmp.path())?
            .with_fetch_options(gix::remote::ref_map::Options {
                extra_refspecs: vec![
                    gix::refspec::parse("refs/heads/*:refs/remotes/origin/*".into(), Operation::Fetch)?.into(),
                ],
                ..Default::default()
            })
            .with_shallow(Shallow::Exclude {
                remote_refs: excluded_leaf_refs
                    .into_iter()
                    .map(|n| n.try_into().expect("valid"))
                    .collect(),
                since_cutoff: None,
            })
            .fetch_only(gix::progress::Discard, &|| false)?;

        assert!(repo.is_shallow()?);
        assert_eq!(
            shallow_ids(&repo, "present")?,
            sorted([
                hex_to_id("27e71576a6335294aa6073ab767f8b36bdba81d0"),
                hex_to_id("82024b2ef7858273337471cbd1ca1cedbdfd5616"),
            ])
        );

        let remote = repo.head()?.into_remote(Direction::Fetch).expect("present")?;
        remote
            .connect(Direction::Fetch)?
            .prepare_fetch(gix::progress::Discard, Default::default())?
            .with_shallow(Shallow::Deepen(2))
            .receive(gix::progress::Discard, &|| false)?;

        assert!(!repo.is_shallow()?, "one is just enough to unshallow it");
        Ok(())
    }

    #[test]
    fn fetch_only_with_configuration() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let called_configure_remote = std::sync::Arc::new(AtomicBool::default());
        let remote_name = "special";
        let desired_fetch_tags = gix::remote::fetch::Tags::Included;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            gix::open::Options::isolated().config_overrides([
                Init::DEFAULT_BRANCH.validated_assignment_fmt(&"unused-as-overridden-by-remote")?,
                Core::LOG_ALL_REF_UPDATES.logical_name().into(),
                // missing user and email is acceptable in this special case, i.e. `git` also doesn't mind filling it in.
            ]),
        )?
        .with_remote_name(remote_name)?
        .configure_remote({
            let called_configure_remote = called_configure_remote.clone();
            move |r| {
                called_configure_remote.store(true, std::sync::atomic::Ordering::Relaxed);
                let r = r
                    .with_refspecs(Some("+refs/tags/b-tag:refs/tags/b-tag"), gix::remote::Direction::Fetch)?
                    .with_fetch_tags(desired_fetch_tags);
                Ok(r)
            }
        });
        let (repo, out) = prepare.fetch_only(gix::progress::Discard, &|| false)?;
        drop(prepare);

        assert!(
            called_configure_remote.load(std::sync::atomic::Ordering::Relaxed),
            "custom remote configuration is called"
        );
        assert_eq!(repo.remote_names().len(), 1, "only ever one remote");
        let remote = repo.find_remote(remote_name)?;
        let num_refspecs = remote.refspecs(gix::remote::Direction::Fetch).len();
        assert_eq!(
            num_refspecs, 2,
            "our added spec was stored as well, but no implied specs due to the `Tags::All` setting"
        );
        assert_remote_default_branch(&repo, remote_name, "refs/remotes/special/main", "refs/heads/main")?;
        assert_eq!(
            remote.fetch_tags(),
            desired_fetch_tags,
            "fetch-tags are persisted via the 'tagOpt` key"
        );
        assert!(
            gix::path::from_bstr(Cow::Borrowed(
                remote
                    .url(gix::remote::Direction::Fetch)
                    .expect("present")
                    .path
                    .as_ref()
            ))?
            .is_absolute(),
            "file urls can't be relative paths"
        );

        let (explicit_max_idx, implicit_max_index) =
            out.ref_map
                .mappings
                .iter()
                .map(|m| m.spec_index)
                .fold((0, 0), |(a, b), i| match i {
                    SpecIndex::ExplicitInRemote(idx) => (idx.max(a), b),
                    SpecIndex::Implicit(idx) => (a, idx.max(b)),
                });
        assert_eq!(
            explicit_max_idx,
            num_refspecs - 1,
            "mappings don't refer to non-existing explicit refspecs"
        );
        assert_eq!(
            implicit_max_index,
            &out.ref_map.extra_refspecs.len() - 1,
            "mappings don't refer to non-existing implicit refspecs"
        );
        let packed_refs = repo
            .refs
            .cached_packed_buffer()?
            .expect("packed refs should be present");
        assert_eq!(
            repo.refs.loose_iter()?.count(),
            2,
            "HEAD and the remote HEAD are loose symbolic refs; other born remote symrefs are stored peeled"
        );
        assert_eq!(
            packed_refs.iter()?.count(),
            13,
            "all non-symbolic refs should be stored, if reachable from our refs"
        );
        let sig = repo
            .head()?
            .log_iter()
            .all()?
            .expect("present")
            .next()
            .expect("one line")?
            .signature
            .to_owned()?;
        assert_eq!(sig.name, "no name configured");
        assert_eq!(sig.email, "noEmailAvailable@example.com");

        match out.status {
            gix::remote::fetch::Status::Change { update_refs, .. } => {
                for edit in &update_refs.edits {
                    use gix_object::Exists;
                    match edit.change.new_value().expect("always set/no deletion") {
                        TargetRef::Symbolic(referent) => {
                            assert!(
                                repo.find_reference(referent).is_ok(),
                                "if we set up a symref, the target should exist by now"
                            );
                        }
                        TargetRef::Object(id) => {
                            assert!(repo.objects.exists(id)?, "part of the fetched pack");
                        }
                    }
                    let r = repo
                        .find_reference(edit.name.as_ref())
                        .unwrap_or_else(|_| panic!("didn't find created reference: {edit:?}"));
                    if r.name().category().expect("known") != gix_ref::Category::Tag {
                        assert!(
                            r.name()
                                .category_and_short_name()
                                .expect("computable")
                                .1
                                .starts_with_str(remote_name)
                        );
                        assert!(
                            r.log_iter().all()?.is_none(),
                            "Git clone writes initial packed refs without reflogs"
                        );
                    }
                }
                let mut out_of_graph_tags = Vec::new();
                for mapping in update_refs
                    .updates
                    .iter()
                    .enumerate()
                    .filter(|(_, update)| {
                        matches!(
                            update.mode,
                            gix::remote::fetch::refs::update::Mode::ImplicitTagNotSentByRemote
                        )
                    })
                    .map(|(idx, _)| &out.ref_map.mappings[idx])
                {
                    out_of_graph_tags.push(mapping.remote.as_name().expect("tag always has a path").to_str()?);
                }
                assert_eq!(
                    out_of_graph_tags,
                    &[
                        "refs/tags/annotated-detached-tag",
                        "refs/tags/annotated-future-tag",
                        "refs/tags/detached-tag",
                        "refs/tags/future-tag"
                    ]
                );
            }
            _ => unreachable!("clones are always causing changes and dry-runs aren't possible"),
        }

        let remote_repo = remote::repo("base");
        let mut remote_head = repo.find_reference(&format!("refs/remotes/{remote_name}/HEAD"))?;
        assert_eq!(
            remote_head.peel_to_id()?,
            remote_repo.head_id()?,
            "the symbolic remote HEAD resolves to the object advertised by the remote"
        );

        let head = repo.head()?;
        {
            let mut logs = head.log_iter();
            assert_reflog(logs.all())?;
        }

        let referent = head.try_into_referent().expect("symbolic ref is present");
        assert!(
            referent.id().object().is_ok(),
            "the object pointed to by HEAD was fetched as well"
        );
        assert_eq!(
            referent,
            remote_repo.head_name()?.expect("symbolic"),
            "local clone always adopts the name of the remote"
        );

        let ref_name = referent.name();
        assert_eq!(
            referent
                .remote_name(gix::remote::Direction::Fetch)
                .expect("remote is set"),
            remote_name,
            "the remote branch information is fully configured"
        );
        assert_eq!(
            repo.branch_remote_ref_name(ref_name, gix::remote::Direction::Fetch)
                .expect("present")?,
            "refs/heads/main"
        );

        {
            let mut logs = referent.log_iter();
            assert_reflog(logs.all())?;
        }
        Ok(())
    }

    fn assert_remote_default_branch(
        repo: &gix::Repository,
        remote_name: &str,
        tracking_branch: &str,
        default_branch: &str,
    ) -> TestResult {
        let remote_head = repo.find_reference(&format!("refs/remotes/{remote_name}/HEAD"))?;
        assert_eq!(
            remote_head.target().try_name().map(gix::refs::FullNameRef::as_bstr),
            Some(tracking_branch.as_bytes().as_bstr()),
            "cloning records remote HEAD as a symbolic reference to its mapped tracking branch"
        );
        assert_eq!(
            repo.find_remote(remote_name)?
                .default_branch()?
                .as_ref()
                .map(gix::refs::FullName::as_bstr),
            Some(default_branch.as_bytes().as_bstr()),
            "the remote's default branch can be determined offline after cloning"
        );
        Ok(())
    }

    fn assert_reflog(log: std::io::Result<Option<gix_ref::file::log::iter::Forward<'_>>>) -> Result {
        let lines = log?.expect("log present").collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(lines.len(), 1, "just created");
        let line = &lines[0];
        assert!(
            line.message.starts_with(b"clone: from "),
            "{:?} unexpected",
            line.message
        );
        let path = gix_path::from_bstr(line.message.rsplit(|b| *b == b' ').next().expect("path").as_bstr())?;
        assert!(path.is_absolute(), "\"{}\" must be absolute", path.display());
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn fetch_and_checkout_honors_shared_repository_permissions() -> TestResult {
        for umask in [0o022, 0o077] {
            if gix_testtools::run_with_umask(umask)? {
                check_clone_permissions(umask)?;
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    fn check_clone_permissions(umask: u32) -> TestResult {
        use std::{fs, os::unix::fs::PermissionsExt};

        let source_path = gix_testtools::scripted_fixture_read_only_with_args(
            "make_shared_repository_clones.sh",
            [format!("{umask:04o}")],
        )?;
        let destinations = gix_testtools::tempfile::Builder::new()
            .prefix("clone's destinations")
            .tempdir()?;
        let mode = |path: &Path| -> std::io::Result<u32> { Ok(fs::metadata(path)?.permissions().mode() & 0o7777) };
        for shared in ["group", "0640", "false"] {
            let git_path = source_path.join(format!("git-{shared}"));
            let destination = destinations.path().join(format!("gix-{shared}"));
            let mut prepare = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(source_path.as_path())?,
                &destination,
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted().config_overrides([format!("core.sharedRepository={shared}")]),
            )?;
            let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
            let (created, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;
            for name in [
                "",
                "config",
                "HEAD",
                "logs",
                "logs/HEAD",
                "refs/heads/main",
                "packed-refs",
                "index",
            ] {
                assert_eq!(
                    mode(&created.git_dir().join(name))?,
                    mode(&git_path.join(".git").join(name))?,
                    "shared={shared}: cloned {name} follows Git's metadata policy"
                );
            }
            assert_eq!(
                mode(&destination.join("this"))?,
                mode(&git_path.join("this"))?,
                "cloned worktree files retain Git's umask-based permissions"
            );
        }
        Ok(())
    }

    #[test]
    fn fetch_and_checkout() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?;
        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        assert_remote_default_branch(&repo, "origin", "refs/remotes/origin/main", "refs/heads/main")?;
        let index = repo.index()?;
        assert_eq!(index.entries().len(), 1, "All entries are known as per HEAD tree");

        assure_index_entries_on_disk(&index, repo.workdir().expect("non-bare"))?;
        Ok(())
    }

    #[test]
    #[cfg(all(unix, feature = "sha1", feature = "sha256"))]
    fn adopting_sha256_preserves_in_memory_sharing_for_clone_writes() -> TestResult {
        use std::os::unix::fs::PermissionsExt;

        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let remote = gix_testtools::scripted_fixture_read_only("make_sha256_remote.sh")?.join("remote");
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote)?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                object_hash: Some(gix::hash::Kind::Sha1),
                ..Default::default()
            },
            restricted(),
        )?
        .with_in_memory_config_overrides(["core.sharedRepository=0640"]);
        let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        assert_eq!(
            repo.object_hash(),
            gix::hash::Kind::Sha256,
            "the clone adopted the remote format"
        );
        assert_eq!(
            repo.refs.shared_repository_permissions,
            gix::fs::SharedPermissions::Explicit(0o640),
            "the ref store inherits the restored override"
        );
        for name in ["packed-refs", "logs/HEAD", "index"] {
            assert_eq!(
                repo.git_dir().join(name).metadata()?.permissions().mode() & 0o777,
                0o640,
                "{name} honors the in-memory sharing override after the object format changes"
            );
        }
        Ok(())
    }

    #[test]
    fn interrupted_checkout_returns_a_partial_outcome_and_keeps_the_repository() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        use crate::util::InterruptCheckout;
        use std::sync::{Arc, atomic::Ordering};

        for initially_interrupted in [false, true] {
            let tmp = gix_testtools::tempfile::TempDir::new()?;
            let destination = tmp.path().join("clone");
            let mut prepare = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote::repo("base").path())?,
                &destination,
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted(),
            )?;
            let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
            let commit_id = checkout.repo().head_id()?.detach();
            let should_interrupt = Arc::new(AtomicBool::new(initially_interrupted));
            let result = if initially_interrupted {
                checkout.main_worktree(gix::progress::Discard, &|| should_interrupt.load(Ordering::Relaxed))
            } else {
                checkout.main_worktree(InterruptCheckout(should_interrupt.clone()), &|| {
                    should_interrupt.load(Ordering::Relaxed)
                })
            };
            let (repo, outcome) = result?;
            assert!(
                should_interrupt.load(Ordering::Relaxed),
                "callers must inspect the flag to recognize an interrupted checkout"
            );
            assert_eq!(outcome.files_updated, 0, "interruption skips checkout entries");
            assert!(outcome.errors.is_empty(), "interruption is not a checkout error");
            assert!(
                repo.index_path().is_file(),
                "the index is persisted even for an interrupted checkout"
            );
            assert_eq!(repo.index()?.entries().len(), 1, "the index contains the HEAD tree");
            assert!(!destination.join("file").exists(), "the worktree remains incomplete");
            drop(repo);
            drop(checkout);
            assert!(
                destination.join(".git").is_dir(),
                "interruption retains the fetched repository instead of repeating the clone"
            );
            let repo = gix::open_opts(&destination, restricted())?;
            assert_eq!(repo.head_id()?, commit_id, "the fetched HEAD is retained");
            repo.find_commit(commit_id)?;
            assert!(repo.index_path().is_file(), "dropping retains the index");
        }
        Ok(())
    }

    #[test]
    fn failed_checkout_still_cleans_up_an_initially_empty_destination() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let destination = tmp.path().join("clone");
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            &destination,
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?;
        let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        std::fs::create_dir(checkout.repo().index_path())?;
        let err = checkout
            .main_worktree(gix::progress::Discard, &|| false)
            .expect_err("an index directory prevents writing the checkout index");
        assert!(!err.is_cancelled(), "an index-write error is not cancellation");
        drop(checkout);
        assert!(
            !destination.exists(),
            "ordinary checkout failures still clean up an initially empty destination"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn fetch_and_checkout_does_not_follow_delayed_symlink_prefixes() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        use std::os::unix::fs::PermissionsExt;

        let fixture = gix_testtools::scripted_fixture_read_only("make_symlink_prefix_reuse_advisory.sh")?;
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(fixture.join("malicious.git"))?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?;

        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        let git_dir = repo.git_dir();
        let hook_path = git_dir.join("hooks").join("post-checkout");
        assert!(
            !hook_path.is_symlink(),
            "checkout must not write attacker-controlled hooks through a symlink prefix"
        );

        let worktree = repo.workdir().expect("non-bare");
        let payload = worktree.join("payload");
        assert!(payload.is_file(), "payload itself is checked out");
        assert_ne!(
            payload.metadata()?.permissions().mode() & 0o111,
            0,
            "payload keeps its executable bits"
        );
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_into_non_empty_directory() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("make_clone_destinations.sh")?;
        let destination = fixture.path().join("non-empty");
        let existing_path = destination.join("existing.txt");

        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            &destination,
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                destination_must_be_empty: Some(false),
                ..Default::default()
            },
            restricted(),
        )?;
        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        let index = repo.index()?;
        assert_eq!(index.entries().len(), 1, "All entries are known as per HEAD tree");
        assure_index_entries_on_disk(&index, repo.workdir().expect("non-bare"))?;

        assert_eq!(std::fs::read(&existing_path)?, EXISTING_CONTENT);
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_into_non_empty_directory_does_not_overwrite_pre_existing_tracked_file() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("make_clone_destinations.sh")?;
        let destination = fixture.path().join("non-empty-with-conflicting-file");
        let existing_path = destination.join("file");
        let remote_file_content = std::fs::read(remote::repo("base").workdir().expect("non-bare").join("file"))?;
        assert_ne!(
            EXISTING_CONTENT, remote_file_content,
            "the fixture must differ from the file that checkout would write"
        );

        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            &destination,
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                destination_must_be_empty: Some(false),
                ..Default::default()
            },
            restricted(),
        )?;
        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, outcome) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        assert_eq!(
            std::fs::read(&existing_path)?,
            EXISTING_CONTENT,
            "checkout must not overwrite the pre-existing tracked path"
        );
        assert_eq!(repo.index()?.entries().len(), 1, "the index is still written");
        assert_eq!(
            outcome.collisions,
            [gix_worktree_state::checkout::Collision {
                path: BString::from("file"),
                error_kind: std::io::ErrorKind::AlreadyExists
            }],
            "the pre-existing tracked path is reported as a normal checkout collision"
        );
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_into_non_empty_directory_with_existing_dot_git_is_rejected() -> TestResult {
        let fixture = gix_testtools::scripted_fixture_writable("make_clone_destinations.sh")?;
        let destination = fixture.path().join("non-empty-with-dot-git");
        let existing_path = destination.join("existing.txt");
        let dot_git = destination.join(".git");
        let head_path = dot_git.join("HEAD");

        let err = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            &destination,
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                destination_must_be_empty: Some(false),
                ..Default::default()
            },
            restricted(),
        )
        .map(drop)
        .expect_err("an existing .git directory must not be reused for clone");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(fixture.path()).to_string_lossy(), "<fixture>")]), "fetch and checkout into non empty directory with existing dot git is rejected", @r#"Refusing to initialize an existing directory, input="<fixture>/non-empty-with-dot-git/.git""#);

        assert!(matches!(
            err.classify().filter(|classification| classification.class() == gix_error::Class::Validation)
                .find_map(|classification| classification.error().downcast_ref::<gix_error::Message>()),
            Some(gix_error::Message { values, .. })
                if values.get("input") == Some(&gix_error::MetadataValue::Bytes(dot_git.to_string_lossy().as_bytes().into()))
        ));
        assert_eq!(std::fs::read(&existing_path)?, EXISTING_CONTENT);
        assert_eq!(std::fs::read(&head_path)?, EXISTING_HEAD_CONTENT);
        Ok(())
    }

    #[test]
    fn drop_after_failed_fetch_into_non_empty_directory_preserves_destination() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let fixture = gix_testtools::scripted_fixture_writable("make_clone_destinations.sh")?;
        let destination = fixture.path().join("non-empty");
        let existing_path = destination.join("existing.txt");

        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            &destination,
            gix::create::Kind::WithWorktree,
            gix::create::Options {
                destination_must_be_empty: Some(false),
                ..Default::default()
            },
            restricted(),
        )?
        .with_ref_name(Some("does-not-exist"))?;

        prepare
            .fetch_then_checkout(gix::progress::Discard, &|| false)
            .expect_err("non-existing ref must fail");
        drop(prepare);

        assert_eq!(
            std::fs::read(&existing_path)?,
            EXISTING_CONTENT,
            "pre-existing user files must survive a failed clone+drop"
        );
        assert!(
            destination.join(".git").is_dir(),
            "the .git directory we created should remain for user cleanup"
        );
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_specific_ref() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        let ref_to_checkout = "a";
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .with_ref_name(Some(ref_to_checkout))?;
        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;

        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

        assert_eq!(
            repo.references()?.all()?.count() - 2,
            remote_repo.references()?.all()?.count(),
            "all references have been cloned, + remote HEAD + remote main (not listed in remote_repo)"
        );
        let checked_out_ref = repo.head_ref()?.expect("head points to ref");
        let remote_ref_name = format!("refs/heads/{ref_to_checkout}");
        assert_eq!(
            checked_out_ref, remote_ref_name,
            "it's possible to checkout anything with that name, but here we have an ordinary branch"
        );

        assert_eq!(
            checked_out_ref
                .remote_ref_name(gix::remote::Direction::Fetch)
                .transpose()?
                .unwrap(),
            remote_ref_name,
            "the merge configuration is using the given name"
        );
        assert_remote_default_branch(&repo, "origin", "refs/remotes/origin/main", "refs/heads/main")?;

        let index = repo.index()?;
        assert_eq!(index.entries().len(), 1, "All entries are known as per HEAD tree");

        assure_index_entries_on_disk(&index, repo.workdir().expect("non-bare"))?;
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_specific_revision() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        let branch_id = remote_repo.find_reference("refs/heads/a")?.peel_to_id()?.detach();
        let tag_id = remote_repo
            .find_reference("refs/tags/annotated-detached-tag")?
            .peel_to_commit()?
            .id;
        let head_id = remote_repo.head_id()?.detach();
        for (name, revision, expected) in [
            ("branch", "refs/heads/a".to_owned(), branch_id),
            ("tag", "refs/tags/annotated-detached-tag".to_owned(), tag_id),
            ("head", "HEAD".to_owned(), head_id),
            ("object-id", branch_id.to_string(), branch_id),
        ] {
            let mut prepare = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote_repo.path())?,
                tmp.path().join(name),
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted(),
            )?
            .with_revision(Some(revision))?;

            let (mut checkout, _) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
            let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

            assert_eq!(repo.head_id()?, expected, "HEAD points at the requested revision");
            assert!(repo.head_ref()?.is_none(), "HEAD is detached");
            assert_eq!(
                repo.references()?.all()?.count(),
                0,
                "single-revision clones create no ordinary references"
            );
            let remote = repo.find_remote("origin")?;
            assert!(
                remote.refspecs(Direction::Fetch).is_empty(),
                "single-revision clones persist no fetch refspec"
            );
            assert_eq!(
                remote.fetch_tags(),
                gix::remote::fetch::Tags::Included,
                "revision clones persist no tag option, like Git"
            );
        }
        Ok(())
    }

    #[test]
    fn fetch_specific_revision_bare_and_shallow() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        let revision = "refs/heads/a";
        let expected = remote_repo.find_reference(revision)?.peel_to_id()?;

        let mut bare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path().join("bare"),
            gix::create::Kind::Bare,
            Default::default(),
            restricted(),
        )?
        .with_revision(Some(revision))?;
        let (repo, _) = bare.fetch_only(gix::progress::Discard, &|| false)?;
        assert_eq!(repo.head_id()?, expected, "bare clones retain a detached HEAD");
        assert_eq!(
            repo.references()?.all()?.count(),
            0,
            "bare clones create no ordinary references"
        );

        let mut shallow = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path().join("shallow"),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .with_revision(Some(revision))?
        .with_shallow(Shallow::DepthAtRemote(1.try_into()?));
        let (mut checkout, _) = shallow.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;
        assert!(repo.is_shallow()?, "depth applies to a single-revision clone");
        assert_eq!(repo.head_id()?, expected, "the requested revision is checked out");
        assert_eq!(
            repo.references()?.all()?.count(),
            0,
            "shallow clones also create no ordinary references"
        );
        Ok(())
    }

    #[test]
    fn invalid_specific_revisions_are_rejected() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        for invalid in ["main", "deadbeef", "refs/heads/main^"] {
            let result = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote_repo.path())?,
                tmp.path().join(invalid.replace('/', "_")),
                gix::create::Kind::Bare,
                Default::default(),
                restricted(),
            )?
            .with_revision(Some(invalid));
            assert!(result.is_err(), "{invalid} is not a full revision");
        }

        let mut missing = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path().join("missing"),
            gix::create::Kind::Bare,
            Default::default(),
            restricted(),
        )?
        .with_revision(Some("refs/heads/does-not-exist"))?;
        let err = missing
            .fetch_only(gix::progress::Discard, &|| false)
            .expect_err("missing full references fail");
        insta::assert_debug_snapshot!(err, "the missing revision is reported directly", @r#"
        The remote didn't have the requested revision "refs/heads/does-not-exist"
        "#);
        assert!(err.is_not_found(), "the missing revision is reported directly: {err}");

        let tree_id = remote_repo
            .find_reference("refs/heads/a")?
            .peel_to_commit()?
            .tree_id()?;
        let mut tree = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path().join("tree"),
            gix::create::Kind::Bare,
            Default::default(),
            restricted(),
        )?
        .with_revision(Some(tree_id.to_string()))?;
        let err = tree
            .fetch_only(gix::progress::Discard, &|| false)
            .expect_err("tree revisions cannot become HEAD");
        insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&err, &[(&tree_id.to_string()[..7], "<tree-id>")]), "non-commit revisions cannot become HEAD", @"
        The requested revision did not peel to a commit

        Caused by:
            0: Last encountered object <tree-id> was tree while trying to peel to commit
        ");
        assert!(err.is_validation(), "non-commit revisions are rejected: {err}");
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_specific_non_existing() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        let ref_to_checkout = "does-not-exist";
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .with_ref_name(Some(ref_to_checkout))?;

        let err = prepare
            .fetch_then_checkout(gix::progress::Discard, &|| false)
            .unwrap_err();
        insta::assert_debug_snapshot!(err, "we don't test this, but it's important that it determines this before receiving a pack", @r#"
        The remote didn't have any ref that matched 'does-not-exist'
        "#);
        Ok(())
    }

    #[test]
    fn remote_head_overwrites_a_branch_named_head() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("head-ref");
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote_repo.path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?;

        let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
        let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;
        assert!(
            repo.head().is_ok(),
            "the clone succeeds when a branch named HEAD is overwritten"
        );
        assert_remote_default_branch(&repo, "origin", "refs/remotes/origin/main", "refs/heads/main")?;
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_specific_annotated_tag() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let remote_repo = remote::repo("base");
        let ref_to_checkout = "annotated-detached-tag";
        for shallow in [false, true] {
            let destination = tmp.path().join(if shallow { "shallow" } else { "full" });
            let mut prepare = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote_repo.path())?,
                destination,
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted(),
            )?;
            if shallow {
                prepare = prepare.with_shallow(Shallow::DepthAtRemote(1.try_into()?));
            }
            let mut prepare = prepare.with_ref_name(Some(ref_to_checkout))?;
            let (mut checkout, _out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;

            let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

            assert_eq!(repo.is_shallow()?, shallow);
            let remote_ref_name = format!("refs/tags/{ref_to_checkout}");
            if shallow {
                let remote = repo.find_remote("origin")?;
                let refspecs: Vec<_> = remote
                    .refspecs(Direction::Fetch)
                    .iter()
                    .map(|spec| spec.to_ref().to_bstring().to_str().expect("valid utf8").to_owned())
                    .collect();
                assert_eq!(
                    refspecs,
                    vec![format!("+{remote_ref_name}:{remote_ref_name}")],
                    "shallow clones of tags use a tag refspec"
                );
            } else {
                assert_eq!(
                    repo.references()?.all()?.count() - 1,
                    remote_repo.references()?.all()?.count(),
                    "all references have been cloned, + remote HEAD (not listed in remote_repo)"
                );
            }

            assert!(repo.head_ref()?.is_none(), "tag clones detach HEAD, like Git");
            assert_eq!(
                repo.head_id()?,
                remote_repo
                    .find_reference(remote_ref_name.as_str())?
                    .peel_to_commit()?
                    .id,
                "HEAD points at the tag's peeled commit"
            );
        }
        Ok(())
    }

    fn assure_index_entries_on_disk(index: &gix::worktree::Index, work_dir: &Path) -> Result {
        for entry in index.entries() {
            let entry_path = work_dir.join(gix_path::from_bstr(entry.path(index))?);
            assert!(entry_path.is_file(), "\"{}\" not found on disk", entry_path.display());
        }
        Ok(())
    }

    #[test]
    fn fetch_and_checkout_empty_remote_repo() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        for version in [
            gix::protocol::transport::Protocol::V0,
            gix::protocol::transport::Protocol::V2,
        ] {
            let tmp = gix_testtools::tempfile::TempDir::new()?;
            let mut prepare = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(gix_testtools::scripted_fixture_read_only("make_empty_repo.sh")?)?,
                tmp.path(),
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted().config_overrides(Some(format!("protocol.version={}", version as u8))),
            )?
            // Exercise the protocol's unborn-ref capability, including V0's absence of it.
            .configure_connection(|_| Ok(()));
            let (mut checkout, out) = prepare.fetch_then_checkout(gix::progress::Discard, &|| false)?;
            let (repo, _) = checkout.main_worktree(gix::progress::Discard, &|| false)?;

            assert!(!repo.index_path().is_file(), "newly initialized repos have no index");
            let head = repo.head()?;
            assert!(head.is_unborn());
            assert_eq!(repo.head_tree_id_or_empty()?, repo.empty_tree().id());

            assert!(
                head.log_iter().all()?.is_none(),
                "no reflog for unborn heads (as it needs non-null destination hash)"
            );

            let supports_unborn = out
                .handshake
                .capabilities
                .capability("ls-refs")
                .is_some_and(|cap| cap.supports("unborn").unwrap_or(false));
            if supports_unborn {
                assert_eq!(
                    head.referent_name().expect("present"),
                    "refs/heads/special",
                    "we pick up the name as present on the server, not the one we default to"
                );
            } else {
                assert_eq!(
                    head.referent_name().expect("present"),
                    "refs/heads/main",
                    "we simply keep our own post-init HEAD which defaults to the branch name we configured locally"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn fetch_only_with_custom_tracking_branch() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let (repo, _) = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .with_remote_name("team/origin")?
        .configure_remote(|mut remote| {
            remote.replace_refspecs(
                Some("+refs/heads/main:refs/tracking/default"),
                gix::remote::Direction::Fetch,
            )?;
            Ok(remote)
        })
        .fetch_only(gix::progress::Discard, &|| false)?;
        assert_remote_default_branch(&repo, "team/origin", "refs/tracking/default", "refs/heads/main")?;
        let persisted = gix::open_opts(repo.git_dir(), restricted())?;
        assert_remote_default_branch(&persisted, "team/origin", "refs/tracking/default", "refs/heads/main")?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn clone_preserves_the_remote_name_in_config_and_tracking_refs() -> TestResult {
        use gix::bstr::ByteSlice;
        use gix::remote::{Direction::Fetch, Name};

        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        // macOS filesystems can reject invalid UTF-8 in loose ref paths, even though Git config accepts it.
        let (name, namespace) = if cfg!(target_os = "macos") {
            ("team/遠隔".as_bytes(), "refs/remotes/team/遠隔/".as_bytes())
        } else {
            (&b"team/\xff"[..], &b"refs/remotes/team/\xff/"[..])
        };
        let name = name.as_bstr();
        let qualified = |suffix: &[u8]| [namespace, suffix].concat();
        let (repo, _) = gix::prepare_clone(gix::path::into_bstr(remote::repo("base").path())?, tmp.path())?
            .with_remote_name(name.to_owned())?
            .fetch_only(gix::progress::Discard, &|| false)?;
        let repo = gix::open_opts(repo.git_dir(), restricted())?;
        let remote = repo.find_remote(name)?;
        assert_eq!(remote.name().map(Name::as_bstr), Some(name));
        assert!(
            matches!(remote.configured_name(), Some(gix::remote::ConfiguredName::Symbolic(configured)) if configured.as_bstr() == name),
            "the clone saves a validated symbolic subsection name"
        );
        let [spec] = remote.refspecs(Fetch) else {
            panic!("clone should persist one default fetch refspec");
        };
        assert_eq!(spec.to_ref().destination(), Some(qualified(b"*").as_bstr()));
        let tracking_head = repo.find_reference(qualified(b"HEAD").as_bstr())?;
        assert_eq!(
            tracking_head.target().try_name().map(gix::refs::FullNameRef::as_bstr),
            Some(qualified(b"main").as_bstr()),
            "the symbolic HEAD and fetched branch share the original remote namespace"
        );
        assert_eq!(
            remote.default_branch()?.expect("tracking HEAD maps back to a branch"),
            "refs/heads/main"
        );
        Ok(())
    }

    #[test]
    fn remote_head_uses_the_first_peer_before_local_head_updates() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let remote_repo = remote::repo("base");
        assert_ne!(
            remote_repo.head_id()?,
            remote_repo.find_reference("refs/heads/b")?.peel_to_id()?,
            "the requested branch must differ from the remote default for the collision to be observable"
        );
        for additional_mapping in [false, true] {
            let tmp = gix_testtools::tempfile::TempDir::new()?;
            let (repo, _) = gix::clone::PrepareFetch::new(
                gix::path::into_bstr(remote_repo.path())?,
                tmp.path(),
                gix::create::Kind::WithWorktree,
                Default::default(),
                restricted(),
            )?
            .with_ref_name(Some("b"))?
            .configure_remote(move |mut remote| {
                let mut refspecs = vec!["+refs/heads/main:refs/heads/b"];
                if additional_mapping {
                    refspecs.push("+refs/heads/main:refs/remotes/origin/main");
                }
                remote.replace_refspecs(refspecs, gix::remote::Direction::Fetch)?;
                Ok(remote)
            })
            .fetch_only(gix::progress::Discard, &|| false)?;
            assert_eq!(
                repo.head_id()?,
                remote_repo.find_reference("refs/heads/b")?.peel_to_id()?,
                "the requested local branch overwrites the custom destination for remote main"
            );
            assert_remote_default_branch(&repo, "origin", "refs/heads/b", "refs/heads/main")?;
            assert_eq!(
                repo.find_reference("refs/remotes/origin/HEAD")?.peel_to_id()?,
                repo.head_id()?,
                "Git keeps the first mapped peer even after local HEAD overwrites it"
            );
        }
        Ok(())
    }

    #[test]
    fn fetch_only_without_configuration() -> TestResult {
        if gix_testtools::run_in_isolated_process()? {
            return Ok(());
        }
        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let (repo, out) = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote::repo("base").path())?,
            tmp.path(),
            gix::create::Kind::WithWorktree,
            Default::default(),
            restricted(),
        )?
        .fetch_only(gix::progress::Discard, &|| false)?;
        assert!(repo.find_remote("origin").is_ok(), "default remote name is 'origin'");
        assert_remote_default_branch(&repo, "origin", "refs/remotes/origin/main", "refs/heads/main")?;
        match out.status {
            gix::remote::fetch::Status::Change { write_pack_bundle, .. } => {
                assert!(
                    write_pack_bundle.keep_path.is_none(),
                    "keep files aren't kept if refs are written"
                );
            }
            _ => unreachable!("a clone always carries a change"),
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "sha256")]
    fn fetch_only_adopts_remote_sha256_object_format() -> TestResult {
        let remote = gix_testtools::scripted_fixture_read_only("make_sha256_remote.sh")?.join("remote");
        assert_eq!(
            gix::open_opts(&remote, gix::open::Options::isolated())?.object_hash(),
            gix::hash::Kind::Sha256,
            "precondition: the fixture remote uses SHA-256 regardless of GIX_TEST_FIXTURE_HASH"
        );

        let tmp = gix_testtools::tempfile::TempDir::new()?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix::path::into_bstr(remote)?,
            tmp.path(),
            gix::create::Kind::Bare,
            Default::default(),
            restricted().config_overrides(["core.sharedRepository=group"]),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(tmp.path().join("config"), std::fs::Permissions::from_mode(0o600))?;
        }
        let (repo, out) = prepare.fetch_only(gix::progress::Discard, &|| false)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                repo.git_dir().join("config").metadata()?.permissions().mode() & 0o777,
                0o600,
                "adopting the remote object format preserves the existing configuration's mode"
            );
        }

        assert_eq!(
            repo.object_hash(),
            gix::hash::Kind::Sha256,
            "the freshly initialized SHA-1 repository adopted the remote's SHA-256 object format"
        );
        assert!(
            matches!(out.status, gix::remote::fetch::Status::Change { .. }),
            "the SHA-256 pack was fetched, so a clone always carries a change"
        );
        let persisted = gix::open_opts(repo.git_dir(), gix::open::Options::isolated())?;
        assert_eq!(
            persisted.object_hash(),
            gix::hash::Kind::Sha256,
            "the adopted object format is persisted on disk, not just in memory"
        );
        assert!(
            persisted.try_find_reference("refs/remotes/origin/HEAD")?.is_none(),
            "bare clones have no tracking HEAD"
        );
        assert_eq!(
            persisted.head_name()?.as_ref().map(gix::refs::FullName::as_bstr),
            Some("refs/heads/main".into()),
            "a detached remote HEAD matching main selects that branch, like Git"
        );
        let config = persisted.config_snapshot();
        let origin_remotes = config.plumbing().sections_by_name("remote").map_or(0, |sections| {
            sections
                .filter(|section| section.header().subsection_name() == Some("origin".into()))
                .count()
        });
        assert_eq!(
            origin_remotes, 1,
            "exactly one `origin` remote is written despite the adoption retry"
        );
        Ok(())
    }
}

#[test]
fn clone_ignores_repository_paths_and_keeps_preferences() -> TestResult {
    if gix_testtools::run_in_isolated_process()? {
        return Ok(());
    }
    let caller = gix_testtools::tempfile::TempDir::new()?;
    let destination = caller.path().join("clone");
    let _environment = gix_testtools::Env::new()
        .set("GIT_WORK_TREE", caller.path().display().to_string())
        .set("GIT_INDEX_FILE", caller.path().join("index").display().to_string())
        .set("GIT_EDITOR", "git-editor")
        .set("GIT_NOTES_REF", "refs/notes/custom");
    let repo = gix::clone::PrepareFetch::new(
        "https://example.invalid/repo",
        &destination,
        gix::create::Kind::WithWorktree,
        Default::default(),
        crate::util::restricted_and_git(),
    )?
    .persist();

    assert_eq!(
        std::fs::canonicalize(repo.workdir().expect("non-bare"))?,
        std::fs::canonicalize(&destination)?,
        "the clone uses its destination as worktree"
    );
    assert_eq!(
        repo.index_path(),
        repo.git_dir().join("index"),
        "the clone keeps its index in its own git directory"
    );
    assert_eq!(
        repo.editor()?,
        Some("git-editor".into()),
        "the clone honors the caller's editor preference"
    );
    assert_eq!(
        repo.config_snapshot().string(gix::config::tree::Core::NOTES_REF),
        Some("refs/notes/custom".into()),
        "the clone honors the caller's notes reference preference"
    );
    Ok(())
}

#[test]
fn clone_and_early_persist_without_receive() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let repo = gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        tmp.path(),
        gix::create::Kind::Bare,
        Default::default(),
        restricted(),
    )?
    .persist();
    assert!(repo.is_bare(), "repo is now ours and remains");
    assert_eq!(repo.kind(), gix::repository::Kind::Common);
    Ok(())
}

#[test]
fn clone_ignores_default_object_format() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let repo = gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        tmp.path(),
        gix::create::Kind::Bare,
        Default::default(),
        restricted().config_overrides(["init.defaultObjectFormat=invalid-will-not-be-read"]),
    )?
    .persist();
    assert_eq!(
        repo.object_hash(),
        gix::hash::Kind::default(),
        "clones adopt the remote's object format later, so the default for new repositories doesn't apply"
    );
    Ok(())
}

#[test]
fn clone_and_destination_must_be_empty() -> TestResult {
    let mut error_snapshots = Vec::new();
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    std::fs::write(tmp.path().join("file"), b"hello")?;
    match gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        tmp.path(),
        gix::create::Kind::Bare,
        Default::default(),
        restricted(),
    ) {
        Ok(_) => unreachable!("this should fail as the directory isn't empty"),
        Err(err) => {
            error_snapshots.push(gix_testtools::redact_debug_snapshot(
                &(err),
                &[(&(tmp.path()).to_string_lossy(), "<destination>")],
            ));
            assert!(err.is_validation());
            let validation = err
                .classify()
                .filter(|classification| classification.class() == gix_error::Class::Validation)
                .find_map(|classification| classification.error().downcast_ref::<gix::error::Message>())
                .expect("the non-empty destination remains a classified validation failure");
            assert!(
                validation.values.contains_key("input"),
                "the rejected destination is retained"
            );
        }
    }
    insta::assert_debug_snapshot!(error_snapshots, "clone and destination must be empty", @r#"
    [
        Refusing to initialize the non-empty directory as, input="<destination>",
    ]
    "#);
    Ok(())
}

#[test]
fn clone_with_worktree_and_destination_must_be_empty() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_writable("make_clone_destinations.sh")?;
    let destination = fixture.path().join("non-empty");
    let err = gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        &destination,
        gix::create::Kind::WithWorktree,
        Default::default(),
        restricted(),
    )
    .map(drop)
    .expect_err("this should fail as the directory isn't empty");
    insta::assert_debug_snapshot!(gix_testtools::redact_debug_snapshot(&(err), &[(&(fixture.path()).to_string_lossy(), "<fixture>")]), "clone with worktree and destination must be empty", @r#"Refusing to initialize the non-empty directory as, input="<fixture>/non-empty""#);
    assert!(err.is_validation());
    let validation = err
        .classify()
        .filter(|classification| classification.class() == gix_error::Class::Validation)
        .find_map(|classification| classification.error().downcast_ref::<gix::error::Message>())
        .expect("the non-empty destination remains a classified validation failure");
    assert!(
        validation.values.contains_key("input"),
        "the rejected destination is retained"
    );
    Ok(())
}

#[test]
fn clone_bare_into_empty_directory_and_early_drop() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    // this breaks isolation, but shouldn't be affecting the test. If so, use isolation options for opening the repo.
    let prep = gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        tmp.path(),
        gix::create::Kind::Bare,
        Default::default(),
        restricted(),
    )?;
    let head = tmp.path().join("HEAD");
    assert!(head.is_file(), "now a bare basic repo is present");
    drop(prep);

    assert!(!head.is_file(), "we cleanup if the clone isn't followed through");
    Ok(())
}

#[test]
fn clone_into_empty_directory_and_early_drop() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    let prep = gix::clone::PrepareFetch::new(
        gix::path::into_bstr(remote::repo("base").path())?,
        tmp.path(),
        gix::create::Kind::WithWorktree,
        Default::default(),
        restricted(),
    )?;
    let head = tmp.path().join(".git").join("HEAD");
    assert!(head.is_file(), "now a basic repo is present");
    drop(prep);

    assert!(!head.is_file(), "we cleanup if the clone isn't followed through");
    Ok(())
}

#[test]
fn clone_destination_from_url() -> TestResult {
    for (source, kind, expected) in [
        ("https://example.com/org/repo.git/", WithWorktree, "repo"),
        ("https://example.com/org/repo/.git/", WithWorktree, "repo"),
        ("https://example.com/org/repo/.git", Bare, "repo.git"),
        ("https://example.com/org/repo", Bare, "repo.git"),
        ("https://example.com/org/repo.git", Bare, "repo.git"),
        ("https://example.com/.git.git", Bare, ".git.git"),
        ("https://example.com/org/my%20repo.git", WithWorktree, "my%20repo"),
        ("file:///tmp/myrepo/.git", WithWorktree, "myrepo"),
        ("git@example.com:team/repo/.git", WithWorktree, "repo"),
        ("git@example.com:team/123", WithWorktree, "123"),
        ("ssh://git@example.com/org/name:2222.git", WithWorktree, "2222"),
        ("ssh://git@example.com/org/ two\t names .git", Bare, "two names .git"),
        ("ssh://git@example.com/org/repo.bundle", WithWorktree, "repo.bundle"),
    ] {
        assert_eq!(
            destination_from_url(source, kind)?,
            Path::new(expected),
            "{source:?} ({kind:?}) has the same default destination as Git"
        );
    }
    Ok(())
}

#[test]
fn clone_destination_from_url_preserves_http_suffixes() -> TestResult {
    for (source, expected) in [
        (
            "https://example.com/org/repo.git?ref=main#topic",
            "repo.git?ref=main#topic",
        ),
        ("https://example.com/repo?ref=main", "repo?ref=main"),
    ] {
        let destination = destination_from_url(source, WithWorktree);
        if cfg!(windows) {
            assert!(
                destination
                    .expect_err("the original spelling contains a character Windows forbids")
                    .is_validation(),
                "{source}: an unusable inferred name must report a validation error"
            );
        } else {
            assert_eq!(
                destination?,
                Path::new(expected),
                "{source}: the HTTP query and fragment are retained in the default destination as in Git"
            );
        }
    }
    Ok(())
}

#[test]
fn clone_from_a_host_only_url_requires_an_explicit_destination() -> TestResult {
    let source = "https://example.com:443";
    for kind in [WithWorktree, Bare] {
        let err = destination_from_url(source, kind).expect_err("the host is not a repository name");
        assert!(err.is_validation(), "{kind:?}: {err:#}");
    }
    Ok(())
}

#[test]
fn clone_destination_from_url_rejects_empty_and_unsafe_names() {
    for (source, kind) in [
        ("https://example.com/.git", WithWorktree),
        ("https://user@example.com?ref=main#topic", WithWorktree),
        ("https://example.com#topic", Bare),
        ("git@example.com:123", WithWorktree),
        ("file:///.git", WithWorktree),
        ("file:///.git", Bare),
        ("https://example.com/org/.git.git", WithWorktree),
        ("https://example.com/org/.GIT.git", WithWorktree),
        ("https://example.com/org/git~1.git", WithWorktree),
        ("https://example.com/org/.git..git", WithWorktree),
        ("https://example.com/org/.\u{200c}git.git", WithWorktree),
        ("..", WithWorktree),
    ] {
        let result = destination_from_url(source, kind);
        assert!(
            matches!(&result, Err(err) if err.is_validation()),
            "{source:?} ({kind:?}) should reject the inferred name, got {result:#?}"
        );
    }
}

#[test]
fn clone_with_worktree_accepts_explicit_destination_names() -> TestResult {
    let tmp = gix_testtools::tempfile::TempDir::new()?;
    for name in [
        ".git",
        #[cfg(unix)]
        "release.",
    ] {
        let destination = tmp.path().join(name);
        let prepare = gix::clone::PrepareFetch::new(
            "https://example.com/repo.git",
            &destination,
            WithWorktree,
            Default::default(),
            restricted(),
        )?;
        assert!(
            destination.join(".git").join("HEAD").is_file(),
            "{name}: explicit destinations need not be valid inferred names"
        );
        drop(prepare);
    }
    Ok(())
}
