mod remote_at {
    use gix::remote::Direction;
    use gix_testtools::TestResult;

    use crate::remote;

    #[test]
    fn malformed_rewritten_urls_keep_passwords_private() -> TestResult {
        let mut repo = remote::repo("base");
        repo.config_snapshot_mut().set_raw_value(
            "url.https://user:password-sentinel@example.com:invalid/.insteadOf",
            "alias:",
        )?;
        let error = repo
            .remote_at("alias:repository")
            .expect_err("the rewritten port is invalid");
        for diagnostic in [format!("{error}"), format!("{error:?}")] {
            assert!(
                !diagnostic.contains("password-sentinel"),
                "rewritten URL diagnostics must not expose passwords: {diagnostic}"
            );
        }
        assert!(error.is_validation(), "the rewritten URL remains malformed input");
        Ok(())
    }

    #[test]
    fn legacy_url_rewrite_bases_are_canonical() -> TestResult {
        let path = gix_testtools::scripted_fixture_read_only("make_legacy_config_consumers.sh")?;
        let repo = gix::open_opts(&path, gix::open::Options::isolated())?;
        let remote = repo.find_remote("rewrite")?;
        for (direction, baseline) in [
            (Direction::Fetch, "expected-fetch-url"),
            (Direction::Push, "expected-push-url"),
        ] {
            assert_eq!(
                remote.url(direction).expect("configured URL").to_bstring(),
                std::fs::read_to_string(path.join(baseline))?.trim(),
                "legacy rewrite bases match Git while quoted bases retain their case"
            );
        }
        assert_eq!(
            repo.remote_at("push:repository")?
                .url(Direction::Push)
                .expect("push fallback")
                .to_bstring(),
            std::fs::read_to_string(path.join("expected-push-fallback"))?.trim(),
            "pushInsteadOf uses the canonical legacy base too"
        );
        Ok(())
    }

    #[test]
    fn url_and_push_url() -> TestResult {
        let repo = remote::repo("base");
        let fetch_url = "https://github.com/byron/gitoxide";
        let remote = repo.remote_at(fetch_url)?;

        assert_eq!(remote.name(), None);
        assert_eq!(remote.url(Direction::Fetch).unwrap().to_bstring(), fetch_url);
        assert_eq!(remote.url(Direction::Push).unwrap().to_bstring(), fetch_url);

        let mut remote = remote.with_push_url("user@host.xz:./relative")?;
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            "user@host.xz:./relative"
        );
        assert_eq!(remote.url(Direction::Fetch).unwrap().to_bstring(), fetch_url);

        let new_fetch_url = "https://host.xz/byron/gitoxide";
        remote = remote.with_url(new_fetch_url)?;
        assert_eq!(remote.url(Direction::Fetch).unwrap().to_bstring(), new_fetch_url);

        for (spec, direction) in [
            ("refs/heads/push", Direction::Push),
            ("refs/heads/fetch", Direction::Fetch),
        ] {
            assert_eq!(
                remote.refspecs(direction),
                &[],
                "no specs are preset for newly created remotes"
            );
            remote = remote.with_refspecs(Some(spec), direction)?;
            assert_eq!(remote.refspecs(direction).len(), 1, "the new refspec was added");

            remote = remote.with_refspecs(Some(spec), direction)?;
            assert_eq!(remote.refspecs(direction).len(), 1, "duplicates are disallowed");
        }

        Ok(())
    }

    #[test]
    fn url_rewrites_are_respected() -> TestResult {
        let repo = remote::repo("url-rewriting");
        let remote = repo.remote_at("https://github.com/foobar/gitoxide")?;

        assert_eq!(remote.name(), None, "anonymous remotes are unnamed");
        let rewritten_fetch_url = "https://github.com/byron/gitoxide";
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            rewritten_fetch_url,
            "fetch was rewritten"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            rewritten_fetch_url,
            "push is the same as fetch was rewritten"
        );

        let remote = remote.with_url("https://github.com/foobar/gitoxide")?;
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            rewritten_fetch_url,
            "fetch was rewritten"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            rewritten_fetch_url,
            "push is the same as fetch was rewritten"
        );

        let explicit_push_url = "file://dev/null";
        let remote = repo
            .remote_at("https://github.com/foobar/gitoxide".to_owned())?
            .with_push_url(explicit_push_url.to_owned())?;
        assert_eq!(remote.url(Direction::Fetch).unwrap().to_bstring(), rewritten_fetch_url);
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            explicit_push_url,
            "pushInsteadOf does not rewrite explicit push URLs, just like Git"
        );

        let remote = remote.with_push_url("https://github.com/foobar/gitoxide".to_owned())?;
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            rewritten_fetch_url,
            "insteadOf rewrites explicit push URLs, just like Git"
        );
        Ok(())
    }

    #[test]
    fn anonymous_rewrites_and_saving_use_original_url_bytes() -> TestResult {
        let repo = remote::repo("url-rewrite-matching");
        let fetch = "https://MiXeD.example:443/repo";
        let push = "ext://host/repo";
        let mut deferred = repo
            .remote_at_without_url_rewrite(fetch)?
            .with_push_url_without_url_rewrite(push)?;
        deferred.rewrite_urls()?;
        for mut remote in [
            repo.remote_at(fetch)?.with_push_url(push)?,
            repo.find_fetch_remote(Some(fetch.into()))?.with_push_url(push)?,
            repo.remote_at("unused")?.with_url(fetch)?.with_push_url(push)?,
            deferred,
        ] {
            for direction in [Direction::Fetch, Direction::Push] {
                let baseline =
                    std::fs::read_to_string(repo.git_dir().join(format!("explicit.{}", direction.as_str())))?;
                assert_eq!(
                    remote.url(direction).expect("URL is set").to_bstring(),
                    baseline.trim_end(),
                    "an anonymous remote rewrites the same bytes as a configured remote"
                );
            }
            let mut config = gix::config::File::default();
            remote.save_as_to("saved", &mut config)?;
            for (key, original) in [("remote.saved.url", fetch), ("remote.saved.pushUrl", push)] {
                assert_eq!(
                    config.string(key).expect("URL was saved"),
                    original,
                    "saving preserves the input needed to match the same rewrite rules after reopening"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn url_rewrites_can_be_skipped() -> TestResult {
        let repo = remote::repo("url-rewriting");
        let remote = repo.remote_at_without_url_rewrite("https://github.com/foobar/gitoxide")?;

        assert_eq!(remote.name(), None, "anonymous remotes are unnamed");
        let fetch_url = "https://github.com/foobar/gitoxide";
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            fetch_url,
            "fetch was rewritten"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            fetch_url,
            "push is the same as fetch was rewritten"
        );

        let remote = remote.with_url_without_url_rewrite("https://github.com/foobaz/gitoxide")?;
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            "https://github.com/foobaz/gitoxide",
            "fetch was rewritten"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            "https://github.com/foobaz/gitoxide",
            "push is the same as fetch was rewritten"
        );

        let remote = repo
            .remote_at_without_url_rewrite("https://github.com/foobar/gitoxide".to_owned())?
            .with_push_url_without_url_rewrite("file://dev/null".to_owned())?;
        assert_eq!(remote.url(Direction::Fetch).unwrap().to_bstring(), fetch_url);
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            "file://dev/null",
            "push-url rewrite rules are not applied"
        );

        let remote = remote
            .with_url_without_url_rewrite("https://github.com/foobaz/gitoxide".to_owned())?
            .with_push_url_without_url_rewrite("file://dev/null".to_owned())?;
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            "https://github.com/foobaz/gitoxide"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            "file://dev/null",
            "push-url rewrite rules are not applied"
        );
        Ok(())
    }

    #[test]
    fn with_url_ignores_bad_push_fallback_rewrites() -> TestResult {
        let repo = remote::repo("bad-push-fallback-url-rewriting");
        let remote = repo.remote_at("alias:one")?.with_url("alias:two")?;

        assert_eq!(
            remote.url(Direction::Fetch).expect("present").to_bstring(),
            "alias:two",
            "changing the fetch URL should not fail due to a malformed push-only rewrite"
        );
        assert_eq!(
            remote.url(Direction::Push).expect("present").to_bstring(),
            "alias:two",
            "the invalid push fallback rewrite is left unapplied"
        );
        Ok(())
    }
}

mod find_remote {
    use gix_testtools::TestResult;
    use std::io::BufRead;

    use gix::{Repository, remote::Direction};
    use gix_object::bstr::BString;

    use crate::remote;

    #[test]
    fn tags_option() -> TestResult {
        let repo = remote::repo("clone-no-tags");
        for (remote_name, expected) in [
            ("origin", gix::remote::fetch::Tags::None),
            ("myself-no-tags", gix::remote::fetch::Tags::None),
            ("myself-with-tags", gix::remote::fetch::Tags::All),
        ] {
            let remote = repo.find_remote(remote_name)?;
            assert_eq!(remote.fetch_tags(), expected, "specifically set in this repo");
        }
        Ok(())
    }

    #[test]
    fn typical() -> TestResult {
        let repo = remote::repo("clone");
        let mut count = 0;
        let base_dir = base_dir(&repo);
        let expected = [
            (".", "+refs/heads/*:refs/remotes/myself/*"),
            (base_dir.as_str(), "+refs/heads/*:refs/remotes/origin/*"),
        ];
        for (name, (url, refspec)) in repo.remote_names().into_iter().zip(expected) {
            count += 1;
            let remote = repo.find_remote(&name)?;
            assert_eq!(remote.name().expect("set"), name);

            assert_eq!(
                remote.fetch_tags(),
                gix::remote::fetch::Tags::Included,
                "the default value as it's not specified"
            );

            let url = gix::url::parse(url)?;
            assert_eq!(remote.url(Direction::Fetch).expect("present"), &url);

            assert_eq!(
                remote.refspecs(Direction::Fetch),
                &[fetchspec(refspec)],
                "default refspecs are set by git"
            );
            assert_eq!(
                remote.refspecs(Direction::Push),
                &[],
                "push-specs aren't configured by default"
            );
        }
        assert!(count > 0, "should have seen more than one commit");
        let err = repo.find_remote("unknown").unwrap_err();
        assert!(err.is_not_found());
        insta::assert_debug_snapshot!(err, "remote lookup identifies the missing remote name", @r#"
        The remote named "unknown" did not exist
        "#);
        Ok(())
    }

    #[test]
    fn lookup_preserves_the_bytes_of_slash_separated_names() -> TestResult {
        use gix::bstr::ByteSlice;

        let repo = gix::open_opts(
            remote::repo_path("base"),
            gix::open::Options::isolated().config_overrides([
                BString::from(b"remote.team/\xff.url=https://example.com/exact".as_slice()),
                BString::from(b"branch.main.remote=team/\xff".as_slice()),
                BString::from(b"remote.team/\xff.fetch=refs/heads/main:refs/tracking/exact".as_slice()),
                BString::from(b"remote.team/\xff.tagOpt=--no-tags".as_slice()),
                BString::from("remote.team/\u{fffd}.url=https://example.com/lookalike"),
            ]),
        )?;
        let subsection = b"team/\xff".as_bstr();
        let branch = repo.head_ref()?.expect("the repository has a branch");
        let name = branch.remote_name(Direction::Fetch).expect("configured");

        assert_eq!(
            name.as_bstr(),
            subsection,
            "an exact remote subsection identifies a symbolic name even when it contains a slash"
        );
        let remote = repo.find_remote(subsection)?;
        assert_eq!(remote.name().map(gix::remote::Name::as_bstr), Some(subsection));
        assert_eq!(
            remote.configured_name().map(gix::remote::ConfiguredName::as_config_key),
            Some(subsection)
        );
        assert_eq!(
            repo.branch_remote("main", Direction::Fetch).expect("configured")?,
            remote,
            "the branch selects the same configured remote as direct lookup"
        );
        assert_eq!(
            remote.url(Direction::Fetch).expect("configured URL").to_bstring(),
            "https://example.com/exact",
            "the exact subsection takes precedence over both the lookalike and the path"
        );
        assert_eq!(
            remote.refspecs(Direction::Fetch),
            &[fetchspec("refs/heads/main:refs/tracking/exact")]
        );
        assert_eq!(remote.fetch_tags(), gix::remote::fetch::Tags::None);
        Ok(())
    }

    #[test]
    fn url_shaped_subsection_supports_lookup_tracking_and_round_trip() -> TestResult {
        use gix::remote::Direction::{Fetch, Push};

        let subsection = "https://Legacy.example/repo";
        let repo = gix::open_opts(
            remote::repo_path("base"),
            gix::open::Options::isolated().config_overrides([
                "remote.https://LEGACY.example/repo.url=https://example.com/lookalike".to_owned(),
                format!("remote.{subsection}.url=https://example.com/exact"),
                format!("remote.{subsection}.pushurl=ssh://example.com/exact"),
                format!("remote.{subsection}.fetch=refs/heads/main:refs/tracking/exact"),
                format!("remote.{subsection}.push=refs/heads/main:refs/heads/published"),
                format!("branch.main.remote={subsection}"),
                "branch.main.merge=refs/heads/main".to_owned(),
            ]),
        )?;
        let remote = repo.find_remote(subsection)?;
        assert_eq!(remote.name(), None, "a URL cannot be used in a tracking-ref name");
        let configured_name = gix::remote::ConfiguredName::NonSymbolic(subsection.into());
        assert_eq!(
            remote.configured_name(),
            Some(&configured_name),
            "the exact subsection name remains available for config lookup"
        );
        assert_eq!(
            remote.url(Fetch).expect("configured URL").to_bstring(),
            "https://example.com/exact",
            "the exact subsection takes precedence over a case variant or interpreting the selector as a URL"
        );
        assert_eq!(
            remote.refspecs(Fetch),
            &[fetchspec("refs/heads/main:refs/tracking/exact")]
        );
        assert_eq!(
            remote.url(Push).expect("configured push URL").to_bstring(),
            "ssh://example.com/exact"
        );
        assert_eq!(
            remote.refspecs(Push),
            &[pushspec("refs/heads/main:refs/heads/published")]
        );
        assert_eq!(repo.find_fetch_remote(Some(subsection.into()))?, remote);

        assert_eq!(
            repo.branch_remote_name("main", Fetch).expect("configured selector"),
            subsection
        );
        let branch = repo.head_ref()?.expect("the repository has a branch");
        assert_eq!(branch.remote_name(Fetch), None);
        assert_eq!(
            branch
                .remote(Fetch)
                .transpose()?
                .expect("the configured remote resolves"),
            remote,
            "resolution does not require a validated name"
        );
        assert_eq!(
            branch
                .remote_tracking_ref_name(Fetch)
                .transpose()?
                .expect("the upstream is mapped by the fetch refspec")
                .as_bstr(),
            "refs/tracking/exact",
            "the tracking ref comes from the refspec, not the remote subsection name"
        );

        let mut config = gix::config::File::default();
        remote.save_to(&mut config)?;
        let saved = gix_config::File::from_bytes_no_includes(
            &config.to_bstring(),
            gix_config::file::Metadata::from(gix_config::Source::Api),
            Default::default(),
        )?;
        assert_eq!(
            saved.section("remote", subsection)?.header().to_bstring(),
            format!(r#"[remote "{subsection}"]"#).as_str(),
            "saving preserves the original spelling of the subsection"
        );

        let mut reopened = gix::open_opts(remote::repo_path("base"), gix::open::Options::isolated())?;
        let mut config = reopened.config_snapshot_mut();
        config.append(saved)?;
        let reloaded = config.commit()?.find_remote(subsection)?;
        assert_eq!(
            reloaded.configured_name(),
            Some(&configured_name),
            "the subsection is still not usable for constructing tracking refs after round-tripping"
        );
        for direction in [Fetch, Push] {
            assert_eq!(
                reloaded.urls(direction).collect::<Vec<_>>(),
                remote.urls(direction).collect::<Vec<_>>(),
                "the configured {direction:?} URL survives saving"
            );
            assert_eq!(
                reloaded.refspecs(direction),
                remote.refspecs(direction),
                "the configured {direction:?} refspec survives saving"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_fetch_urls_only_fall_back_to_url_shaped_remote_names() -> TestResult {
        let repo = remote::repo("missing-urls");
        for name in ["no-url", "reset-url"] {
            let remote = repo.find_remote(name)?;
            assert_eq!(
                remote.url(Direction::Fetch),
                None,
                "a symbolic remote name must not become a fetch URL"
            );
            assert_eq!(
                remote.url(Direction::Push),
                None,
                "without an explicit push URL there is no fetch URL to fall back to"
            );
        }

        let remote = repo.find_remote("push-only")?;
        assert_eq!(remote.url(Direction::Fetch), None, "there is no fetch URL");
        assert_eq!(
            remote.url(Direction::Push).expect("explicit push URL").to_bstring(),
            "ssh://push.example/repo",
            "an explicit push URL remains available"
        );

        for name in ["https://fallback.example/repo", "relative/path", "example.com:repo"] {
            let remote = repo.find_remote(name)?;
            assert_eq!(
                remote.url(Direction::Fetch).expect("fallback URL").to_bstring(),
                name,
                "a URL-shaped remote name becomes the missing fetch URL"
            );
            assert_eq!(
                remote.url(Direction::Push).expect("fallback URL").to_bstring(),
                name,
                "the fetch URL is also the push fallback"
            );
        }
        Ok(())
    }

    #[test]
    fn push_url_and_push_specs() {
        let repo = remote::repo("push-url");
        let remote = repo.find_remote("origin").expect("present");
        assert_eq!(remote.url(Direction::Push).unwrap().path, ".");
        assert_eq!(remote.url(Direction::Fetch).unwrap().path, base_dir(&repo));
        assert_eq!(remote.refspecs(Direction::Push), &[pushspec("refs/tags/*:refs/tags/*")]);
    }

    #[test]
    fn many_fetchspecs() {
        let repo = remote::repo("many-fetchspecs");
        let remote = repo.find_remote("origin").expect("present");
        assert_eq!(
            remote.refspecs(Direction::Fetch),
            &[
                fetchspec("+refs/heads/*:refs/remotes/origin/*"),
                fetchspec("HEAD"),
                fetchspec("refs/tags/*:refs/tags/*")
            ],
            "specs keep their configured order, and `HEAD` is a duplicate of `@`"
        );
    }

    #[test]
    fn instead_of_url_rewriting() -> TestResult {
        let repo = remote::repo("url-rewriting");

        let baseline = std::fs::read(repo.git_dir().join("baseline.git"))?;
        let mut baseline = baseline.lines().map_while(std::result::Result::ok);
        let expected_fetch_url: BString = baseline.next().expect("fetch").into();
        let expected_push_url: BString = baseline.next().expect("push").into();

        let remote = repo.find_remote("origin")?;
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            expected_fetch_url,
            "the configured fetch URL is rewritten by the normal insteadOf rule, matching Git"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            expected_push_url,
            "explicit pushUrl values use normal insteadOf rewrites; 
            pushInsteadOf only rewrites remote URLs used as a fallback when no pushUrl is configured"
        );

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        let expected_fetch_url_no_rewrite = "https://github.com/foobar/gitoxide";
        assert_ne!(expected_fetch_url_no_rewrite, expected_fetch_url);
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            expected_fetch_url_no_rewrite,
            "without URL rewriting the fetch URL is returned exactly as configured"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            expected_push_url,
            "without URL rewriting the explicit pushUrl is returned exactly as configured"
        );
        remote.rewrite_urls()?;
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            expected_push_url,
            "refreshing rewrites keeps the explicit pushUrl unchanged because
            pushInsteadOf is ignored and no insteadOf rule matches"
        );
        Ok(())
    }

    #[test]
    fn bad_url_rewriting_can_be_handled_much_like_git() -> TestResult {
        let repo = remote::repo("bad-url-rewriting");

        let baseline = std::fs::read(repo.git_dir().join("baseline.git"))?;
        let mut baseline = baseline.lines().map_while(std::result::Result::ok);
        let expected_fetch_url: BString = baseline.next().expect("fetch").into();
        let expected_push_url: BString = baseline.next().expect("push").into();
        assert_eq!(
            expected_push_url, "file://dev/null",
            "git leaves the failed one as is without any indication…"
        );
        assert_eq!(
            expected_fetch_url, "https://github.com/byron/gitoxide",
            "…but is able to replace the fetch url successfully"
        );

        let remote = repo.find_remote("origin")?;
        assert_eq!(
            remote.url(Direction::Fetch).unwrap().to_bstring(),
            expected_fetch_url,
            "the valid fetch insteadOf rewrite succeeds despite the invalid pushInsteadOf rule"
        );
        assert_eq!(
            remote.url(Direction::Push).unwrap().to_bstring(),
            expected_push_url,
            "a bad pushInsteadOf rule is ignored for explicit pushUrl values"
        );

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        for round in 1..=2 {
            if round == 1 {
                assert_eq!(
                    remote.url(Direction::Fetch).unwrap().to_bstring(),
                    "https://github.com/foobar/gitoxide",
                    "no rewrite happened"
                );
            } else {
                assert_eq!(
                    remote.url(Direction::Fetch).unwrap().to_bstring(),
                    expected_fetch_url,
                    "it can rewrite a single url like git can"
                );
            }
            remote.rewrite_urls()?;
            assert_eq!(
                remote.url(Direction::Push).unwrap().to_bstring(),
                expected_push_url,
                "explicit pushUrl values still ignore pushInsteadOf when rewrites are refreshed"
            );
        }
        Ok(())
    }

    #[test]
    fn multiple_urls_are_preserved_in_order_and_single_url_matches_git_first_url() -> TestResult {
        let repo = remote::repo("multiple-urls");

        let baseline = std::fs::read(repo.git_dir().join("baseline.git"))?;
        let mut baseline = baseline.lines().map_while(std::result::Result::ok);
        let expected_fetch_url: BString = baseline.next().expect("single fetch").into();
        let expected_fetch_urls: Vec<BString> = baseline
            .by_ref()
            .take(2 /* multiple expected fetch urls */)
            .map(Into::into)
            .collect();
        let expected_push_url: BString = baseline.next().expect("single push").into();
        let expected_push_urls: Vec<BString> = baseline.map(Into::into).collect();

        let remote = repo.find_remote("origin")?;
        assert_eq!(
            remote.url(Direction::Fetch).expect("present").to_bstring(),
            expected_fetch_url,
            "the single fetch URL matches Git, which returns the first configured URL"
        );
        assert_eq!(
            urls(&remote, Direction::Fetch),
            expected_fetch_urls,
            "all fetch URLs are returned in configuration order"
        );
        assert_eq!(
            remote.url(Direction::Push).expect("present").to_bstring(),
            expected_push_url,
            "the single push URL matches Git, which returns the first configured URL"
        );
        assert_eq!(
            urls(&remote, Direction::Push),
            expected_push_urls,
            "all push URLs are returned in configuration order"
        );

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        assert_eq!(
            urls(&remote, Direction::Fetch),
            ["alias:one", "alias:two"],
            "without URL rewriting the raw fetch URLs are visible"
        );
        assert_eq!(
            urls(&remote, Direction::Push),
            ["alias:one", "alias:two"],
            "without URL rewriting the raw fetch URLs are visible for pushing as there is no pushUrl"
        );
        remote.rewrite_urls()?;
        assert_eq!(
            urls(&remote, Direction::Push),
            expected_push_urls,
            "rewriting can apply pushInsteadOf to every URL"
        );

        Ok(())
    }

    #[test]
    fn url_rewrites_match_git_on_original_spelling_and_rule_order() -> TestResult {
        let repo = remote::repo("url-rewrite-matching");
        for name in ["spelling", "explicit", "mixed-push", "tie"] {
            let remote = repo.find_remote(name)?;
            let mut deferred = repo
                .try_find_remote_without_url_rewrite(name)
                .expect("fixture remote exists")?;
            deferred.rewrite_urls()?;
            for direction in [Direction::Fetch, Direction::Push] {
                let baseline = std::fs::read(repo.git_dir().join(format!("{name}.{}", direction.as_str())))?;
                let expected = baseline.lines().collect::<std::io::Result<Vec<_>>>()?;
                assert_eq!(
                    urls(&remote, direction),
                    expected,
                    "{name}: effective {direction:?} URLs agree with Git"
                );
                assert_eq!(
                    urls(&deferred, direction),
                    expected,
                    "{name}: deferring {direction:?} rewrites doesn't change the result"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn multiple_url_rewriting_preserves_successful_rewrites_when_another_url_fails() -> TestResult {
        let repo = remote::repo("multiple-bad-url-rewriting");

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        insta::assert_debug_snapshot!(remote.rewrite_urls().expect_err("one malformed rewrite is reported"), "one malformed rewrite is reported", @r#"
        The rewritten fetch URL failed to parse

        Caused by:
            0: URL can not be parsed as valid URL, input=":://gitoxide"
            1: relative URL without a base
        "#);
        assert_eq!(
            urls(&remote, Direction::Fetch),
            ["https://github.com/byron/gitoxide", "bad:gitoxide"],
            "valid rewrites are preserved even when another URL fails"
        );

        Ok(())
    }

    #[test]
    fn empty_url_values_reset_earlier_url_lists() -> TestResult {
        let repo = remote::repo("multiple-urls-with-empty-reset");

        let baseline = std::fs::read(repo.git_dir().join("baseline.git"))?;
        let mut baseline = baseline.lines().map_while(std::result::Result::ok);
        let expected_fetch_url: BString = baseline.next().expect("single fetch").into();
        let expected_fetch_urls: Vec<BString> = baseline
            .by_ref()
            .take(1 /* just one fetch ref in the --all variant */)
            .map(Into::into)
            .collect();
        let expected_push_url: BString = baseline.next().expect("single push").into();
        let expected_push_urls: Vec<BString> = baseline.map(Into::into).collect();

        let remote = repo.find_remote("origin")?;
        assert_eq!(
            remote.url(Direction::Fetch).expect("present").to_bstring(),
            expected_fetch_url,
            "the singular fetch URL comes from the post-reset list"
        );
        assert_eq!(
            urls(&remote, Direction::Fetch),
            expected_fetch_urls,
            "empty fetch URL values clear earlier values like Git"
        );
        assert_eq!(
            remote.url(Direction::Push).expect("present").to_bstring(),
            expected_push_url,
            "the singular push URL comes from the post-reset list"
        );
        assert_eq!(
            urls(&remote, Direction::Push),
            expected_push_urls,
            "empty push URL values clear earlier values like Git"
        );

        Ok(())
    }

    #[test]
    fn bad_push_fallback_rewriting_does_not_break_fetch_remote() -> TestResult {
        let repo = remote::repo("bad-push-fallback-url-rewriting");

        let remote = repo.find_remote("origin")?;
        assert_eq!(
            remote.url(Direction::Fetch).expect("present").to_bstring(),
            "alias:repo",
            "a malformed push-only rewrite must not prevent loading the fetch remote"
        );
        assert_eq!(
            remote.url(Direction::Push).expect("present").to_bstring(),
            "alias:repo",
            "the invalid push fallback rewrite is left unapplied during construction"
        );

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        insta::assert_debug_snapshot!(remote.rewrite_urls().expect_err("explicit rewriting still reports the malformed push fallback rewrite"), "explicit rewriting still reports the malformed push fallback rewrite", @r#"
        The rewritten push URL failed to parse

        Caused by:
            0: URL can not be parsed as valid URL, input=":://repo"
            1: relative URL without a base
        "#);
        assert_eq!(
            remote.url(Direction::Fetch).expect("present").to_bstring(),
            "alias:repo",
            "the fetch URL remains usable after a failed push-only rewrite"
        );

        Ok(())
    }

    #[test]
    fn bad_explicit_push_url_rewriting_is_reported_as_push_url() -> TestResult {
        let repo = remote::repo("bad-explicit-push-url-rewriting");

        insta::assert_debug_snapshot!(repo.find_remote("origin")
                .expect_err("rewriting the explicit push URL produces a malformed URL"), "explicit pushUrl values use insteadOf rewriting and report failures as push URL errors", @r#"
        The rewritten push URL failed to parse

        Caused by:
            0: URL can not be parsed as valid URL, input=":://repo"
            1: relative URL without a base
        "#);

        let mut remote = repo.try_find_remote_without_url_rewrite("origin").expect("exists")?;
        insta::assert_debug_snapshot!(remote.rewrite_urls().expect_err("refreshing rewrites also rejects the malformed result of applying insteadOf to an explicit pushUrl"), "refreshing rewrites also rejects the malformed result of applying insteadOf to an explicit pushUrl", @r#"
        The rewritten push URL failed to parse

        Caused by:
            0: URL can not be parsed as valid URL, input=":://repo"
            1: relative URL without a base
        "#);

        Ok(())
    }

    fn urls(remote: &gix::Remote<'_>, direction: Direction) -> Vec<BString> {
        remote.urls(direction).map(gix::Url::to_bstring).collect()
    }

    fn fetchspec(spec: &str) -> gix_refspec::RefSpec {
        gix::refspec::parse(spec.into(), gix::refspec::parse::Operation::Fetch)
            .unwrap()
            .to_owned()
    }

    fn pushspec(spec: &str) -> gix_refspec::RefSpec {
        gix::refspec::parse(spec.into(), gix::refspec::parse::Operation::Push)
            .unwrap()
            .to_owned()
    }

    fn base_dir(repo: &Repository) -> String {
        gix_path::to_unix_separators_on_windows(
            gix::path::into_bstr(
                repo.realpath(repo.workdir().expect("non-bare fixture"))
                    .expect("the worktree path resolves")
                    .parent()
                    .expect("the fixture has a parent directory")
                    .join("base"),
            )
            .expect("fixture paths can be represented as Git bytes"),
        )
        .into_owned()
        .to_string()
    }
}

mod find_fetch_remote {
    use crate::remote;
    use gix_testtools::TestResult;

    #[test]
    fn symbol_name() -> TestResult {
        let repo = remote::repo("clone-no-tags");
        assert_eq!(
            repo.find_fetch_remote(Some("origin".into()))?.name().expect("set"),
            "origin"
        );
        Ok(())
    }

    #[test]
    fn urls() -> TestResult {
        let repo = remote::repo("clone-no-tags");
        for url in [
            "some-path",
            "https://example.com/repo",
            "other/path",
            "ssh://host/ssh-aliased-repo",
        ] {
            let remote = repo.find_fetch_remote(Some(url.into()))?;
            assert_eq!(remote.name(), None, "this remote is anonymous");
            assert_eq!(
                remote
                    .url(gix::remote::Direction::Fetch)
                    .expect("url is set")
                    .to_bstring(),
                url,
                "if it's not a configured remote, we take it as URL"
            );
        }
        Ok(())
    }
}

mod find_default_remote {

    use crate::remote;
    use gix_testtools::TestResult;

    #[test]
    fn works_on_detached_heads() -> TestResult {
        let repo = remote::repo("detached-head");
        assert_eq!(
            repo.find_default_remote(gix::remote::Direction::Fetch)
                .transpose()?
                .expect("present")
                .name()
                .expect("always named"),
            "origin"
        );
        Ok(())
    }
}
