use gix_testtools::TestResult;

use gix_sec::Permission;
use gix_testtools::{Env, tempfile};
use serial_test::serial;

use crate::{named_repo, util::named_subrepo_opts};

#[test]
fn custom_committer_fallback_is_only_installed_if_needed() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let repo = crate::init_repo_isolated(tmp.path(), gix::create::Kind::Bare)?;
    let git_dir = repo.git_dir().to_owned();
    drop(repo);

    let mut repo = gix::open_opts(
        &git_dir,
        gix::open::Options::isolated().config_overrides(["user.name=Configured User", "user.email=user@example.com"]),
    )?;
    let committer = repo.committer_or_set_fallback("Fallback", "fallback@example.com")?;
    assert_eq!(committer.name, "Configured User", "configured user name must win");
    assert_eq!(committer.email, "user@example.com", "configured user email must win");
    assert_eq!(
        repo.config_snapshot()
            .string(gix::config::tree::gitoxide::Committer::NAME_FALLBACK),
        None,
        "no fallback should be installed when a complete committer resolves"
    );

    let mut repo = gix::open_opts(git_dir, gix::open::Options::isolated())?;
    assert!(repo.committer().is_none(), "the isolated repository has no identity");
    let committer = repo.committer_or_set_fallback("Fallback", "fallback@example.com")?;
    assert_eq!(committer.name, "Fallback", "the supplied fallback name is used");
    assert_eq!(
        committer.email, "fallback@example.com",
        "the supplied fallback email is used"
    );
    let committer = repo.committer().transpose()?.expect("the fallback remains installed");
    assert_eq!(committer.name, "Fallback", "future lookups use the fallback name");
    assert_eq!(
        committer.email, "fallback@example.com",
        "future lookups use the fallback email"
    );
    Ok(())
}

#[test]
fn configured_identity_fallbacks_follow_user_identity() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let repo = crate::init_repo_isolated(tmp.path(), gix::create::Kind::Bare)?;
    let repo = gix::open_opts(
        repo.git_dir(),
        gix::open::Options::isolated().config_overrides([
            "user.name=Configured User",
            "user.email=user@example.com",
            "gitoxide.committer.nameFallback=Fallback",
            "gitoxide.committer.emailFallback=fallback@example.com",
            "gitoxide.author.nameFallback=Fallback Author",
            "gitoxide.author.emailFallback=fallback-author@example.com",
        ]),
    )?;

    let committer = repo
        .committer()
        .transpose()?
        .expect("the user identity supplies a committer");
    assert_eq!(
        committer.name, "Configured User",
        "user.name precedes the committer fallback"
    );
    assert_eq!(
        committer.email, "user@example.com",
        "user.email precedes the committer fallback"
    );
    let author = repo
        .author()
        .transpose()?
        .expect("the user identity supplies an author");
    assert_eq!(author.name, "Configured User", "user.name precedes the author fallback");
    assert_eq!(
        author.email, "user@example.com",
        "user.email precedes the author fallback"
    );
    Ok(())
}

#[test]
fn identity_configuration_respects_the_section_filter() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only("make_basic_repo.sh")?;
    for (author_name, author_email, committer_name, committer_email) in [
        ("user.name", "user.email", "user.name", "user.email"),
        ("author.name", "author.email", "committer.name", "committer.email"),
        (
            "user.name",
            "gitoxide.user.emailFallback",
            "user.name",
            "gitoxide.user.emailFallback",
        ),
        (
            "gitoxide.author.nameFallback",
            "gitoxide.author.emailFallback",
            "gitoxide.committer.nameFallback",
            "gitoxide.committer.emailFallback",
        ),
    ] {
        let mut repo = gix::open_opts(
            &fixture,
            gix::open::Options::isolated()
                .filter_config_section(|meta| meta.source != gix_config::Source::Local)
                .config_overrides([
                    format!("{author_name}=Trusted Identity"),
                    format!("{author_email}=trusted@example.com"),
                    format!("{committer_name}=Trusted Identity"),
                    format!("{committer_email}=trusted@example.com"),
                    "gitoxide.commit.authorDate=48 +0030".into(),
                    "gitoxide.commit.committerDate=48 +0030".into(),
                ]),
        )?;
        let expected = gix_actor::SignatureRef {
            name: "Trusted Identity".into(),
            email: "trusted@example.com".into(),
            time: "48 +0030",
        };
        assert_eq!(
            repo.author().transpose()?,
            Some(expected),
            "the trusted author is cached"
        );
        assert_eq!(
            repo.committer().transpose()?,
            Some(expected),
            "the trusted committer is cached"
        );
        for date in ["42 +0030", "invalid"] {
            let mut untrusted = gix_config::File::new(gix_config::file::Metadata::from(gix_config::Source::Local));
            for key in [
                "user.name",
                "author.name",
                "committer.name",
                "gitoxide.author.nameFallback",
                "gitoxide.committer.nameFallback",
            ] {
                untrusted.set_raw_value(key, "Untrusted Identity")?;
            }
            for key in [
                "user.email",
                "author.email",
                "committer.email",
                "gitoxide.user.emailFallback",
                "gitoxide.author.emailFallback",
                "gitoxide.committer.emailFallback",
            ] {
                untrusted.set_raw_value(key, "untrusted@example.com")?;
            }
            for key in ["gitoxide.commit.authorDate", "gitoxide.commit.committerDate"] {
                untrusted.set_raw_value(key, date)?;
            }
            let mut config = repo.config_snapshot_mut();
            config.append(untrusted)?;
            config.commit()?;
            assert_eq!(
                repo.author().transpose()?,
                Some(expected),
                "untrusted values cannot override the author, its fallbacks, or its date after a cache refresh"
            );
            assert_eq!(
                repo.committer().transpose()?,
                Some(expected),
                "untrusted values cannot override the committer, its fallbacks, or its date after a cache refresh"
            );
        }
    }
    let mut repo = gix::open_opts(
        fixture,
        gix::open::Options::isolated()
            .filter_config_section(|_| false)
            .config_overrides(["user.name=Ignored Identity", "user.email=ignored@example.com"]),
    )?;
    assert!(
        repo.author().is_none(),
        "rejected configuration cannot supply an author"
    );
    assert!(
        repo.committer().is_none(),
        "rejected configuration cannot supply a committer"
    );
    let err = repo
        .committer_or_set_fallback("Fallback", "fallback@example.com")
        .expect_err("a filter that rejects API configuration also rejects the installed fallback");
    assert_eq!(
        err.to_string(),
        "The configuration section filter rejected the committer fallback",
        "a rejected fallback returns an error instead of panicking"
    );
    assert!(
        err.is_validation(),
        "a filter-rejected fallback is a validation failure"
    );
    Ok(())
}

#[test]
#[serial]
fn author_included_by_hasconfig() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let mut repo = named_subrepo_opts("make_config_repos.sh", "with-hasconfig", gix::open::Options::isolated())?;
    let _environment = _environment
        .set(
            "GIT_CONFIG_SYSTEM",
            repo.git_dir().join("system.config").display().to_string(),
        )
        .unset("GIT_CONFIG_NOSYSTEM")
        .unset("GIT_AUTHOR_NAME")
        .unset("GIT_AUTHOR_EMAIL")
        .unset("GIT_COMMITTER_NAME");
    repo.reload_with(allow_system_options)?;
    let author = repo.author().expect("set in system config via include")?;
    assert_eq!(author.name, "works");
    assert_eq!(author.email, "works@example.com");
    Ok(())
}

#[test]
#[serial]
fn author_and_committer_and_fallback() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    for trust in [gix_sec::Trust::Full, gix_sec::Trust::Reduced] {
        let mut repo = named_repo("make_config_repo.sh")?;
        let work_dir = repo.workdir().expect("present").canonicalize()?;
        let _env = Env::new()
            .set(
                "GIT_CONFIG_SYSTEM",
                work_dir.join("system.config").display().to_string(),
            )
            .unset("GIT_CONFIG_NOSYSTEM")
            .set("GIT_AUTHOR_NAME", "author")
            .set("GIT_AUTHOR_EMAIL", "author@email")
            .set("GIT_AUTHOR_DATE", "Thu, 1 Aug 2022 12:45:06 +0800")
            .set("GIT_COMMITTER_NAME", "committer override")
            .set("GIT_COMMITTER_EMAIL", "committer-override@email")
            .set("GIT_COMMITTER_DATE", "Thu, 1 Aug 2022 12:45:06 -0200")
            .set("EMAIL", "general@email-unused")
            .set("GIT_CONFIG_COUNT", "1")
            .set("GIT_CONFIG_KEY_0", "include.path")
            .set("GIT_CONFIG_VALUE_0", work_dir.join("c.config").display().to_string());
        repo.reload_with(|options| allow_system_options(options.with_trust(trust)))?;

        assert_eq!(
            repo.author().expect("present")?,
            gix_actor::SignatureRef {
                name: "author".into(),
                email: "author@email".into(),
                time: "1659329106 +0800",
            }
        );

        assert_eq!(
            repo.committer().expect("present")?,
            gix_actor::SignatureRef {
                name: "committer override".into(),
                email: "committer-override@email".into(),
                time: "1659365106 -0200",
            }
        );
        let config = repo.config_snapshot();

        assert_eq!(config.boolean("core.bare"), Some(false));
        assert_eq!(config.boolean("a.bad-bool"), None);
        assert_eq!(config.try_boolean("core.bare")?, Some(false));
        assert!(config.try_boolean("a.bad-bool").is_err());

        assert_eq!(config.integer("a.int"), Some(42));
        assert_eq!(config.integer("a.int-overflowing"), None);
        assert_eq!(config.integer("a.int-overflowing"), None);
        assert!(config.try_integer("a.int-overflowing").is_err());

        assert_eq!(config.string("a.single-string").expect("present"), "hello world");

        assert_eq!(config.string("a.local-override").expect("present"), "from-a.config");
        assert_eq!(config.string("a.system").expect("present"), "from-system.config");
        assert_eq!(config.string("a.system-override").expect("present"), "from-b.config");

        assert_eq!(config.string("a.env-override").expect("present"), "from-c.config");

        assert_eq!(config.boolean("core.missing"), None);
        assert_eq!(config.try_boolean("core.missing")?, None);

        let relative_path_key = "a.relative-path";
        if trust == gix_sec::Trust::Full {
            for (key, value) in [(relative_path_key, "./something"), ("a.absolute-path", "/etc/man.conf")] {
                let path = config.trusted_path(key)?.expect("trusted path is configured");
                assert_eq!(
                    path.to_absolute_path()?.as_deref(),
                    Some(repo.current_dir().join(value).as_path()),
                    "{key} resolves against the opening directory, retaining the drive on Windows"
                );
            }
            assert!(
                config.trusted_path("a.bad-user-path").is_err(),
                "interpolation errors are reported at lookup, before resolution"
            );
        } else {
            assert!(
                config.trusted_path(relative_path_key)?.is_none(),
                "trusted path at {relative_path_key} need full trust: {path:?}",
                path = config.string(relative_path_key)
            );
        }
    }
    Ok(())
}

#[test]
#[serial]
fn author_from_different_config_sections() -> TestResult {
    let _environment = gix_testtools::isolate_git_environment()?;
    let mut repo = named_repo("make_signatures_repo.sh")?;
    let work_dir = repo.workdir().unwrap().canonicalize()?;

    let _environment = _environment
        .set("GIT_CONFIG_GLOBAL", work_dir.join("global.config").to_str().unwrap())
        .set("GIT_CONFIG_SYSTEM", work_dir.join("system.config").to_str().unwrap())
        .unset("GIT_CONFIG_NOSYSTEM")
        .set("GIT_AUTHOR_DATE", "42 +0030")
        .unset("GIT_AUTHOR_NAME")
        .unset("GIT_AUTHOR_EMAIL")
        .set("GIT_COMMITTER_DATE", "1980-02-26 18:30:00 +0000")
        .unset("GIT_COMMITTER_NAME")
        .unset("GIT_COMMITTER_EMAIL")
        .set("EMAIL", "general@email-unused");

    repo.reload_with(|options| {
        allow_system_options(options.with_trust(gix_sec::Trust::Full).config_overrides(None::<&str>))
    })?;

    assert_eq!(
        repo.author().transpose()?,
        Some(gix_actor::SignatureRef {
            name: "global name".into(),
            email: "local@example.com".into(),
            time: "42 +0030",
        }),
        "author name comes from global config, \
         but email comes from repository-local config",
    );
    assert_eq!(
        repo.committer().transpose()?,
        Some(gix_actor::SignatureRef {
            name: "local committer".into(),
            email: "global-committer@example.com".into(),
            time: "320437800 +0000",
        }),
        "committer name comes from repository-local config, \
         but committer email comes from global config"
    );

    repo.reload_with(|options| options.with_trust(gix_sec::Trust::Reduced))?;
    assert_eq!(
        repo.author().transpose()?,
        Some(gix_actor::SignatureRef {
            name: "global name".into(),
            email: "global@example.com".into(),
            time: "42 +0030",
        }),
        "an untrusted repository cannot override the globally configured author email"
    );
    assert_eq!(
        repo.committer().transpose()?,
        Some(gix_actor::SignatureRef {
            name: "global name".into(),
            email: "global-committer@example.com".into(),
            time: "320437800 +0000",
        }),
        "an untrusted repository cannot override the globally configured committer name"
    );
    Ok(())
}

fn allow_system_options(opts: gix::open::Options) -> gix::open::Options {
    opts.permissions(gix::open::Permissions {
        env: gix::open::permissions::Environment {
            xdg_config_home: Permission::Deny,
            home: Permission::Deny,
            ..gix::open::permissions::Environment::all()
        },
        ..Default::default()
    })
}
