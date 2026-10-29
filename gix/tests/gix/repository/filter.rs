use gix_testtools::{Result, TestResult};
use std::{path::Path, sync::atomic::AtomicBool};

#[test]
fn encoding_feature_groups() -> TestResult {
    use gix::filter::plumbing::worktree::{self, encode_to_git::RoundTripCheck};

    for (label, text, expected) in [
        ("ASCII", "A", b"A".as_slice()),
        ("UTF-8", "é", b"\xc3\xa9".as_slice()),
        ("UTF-16BE", "é", b"\0\xe9".as_slice()),
        ("UTF-32BE", "é", b"\0\0\0\xe9".as_slice()),
        ("ISO-8859-1", "é", b"\xe9".as_slice()),
        #[cfg(feature = "encoding-western")]
        ("WINDOWS-1252", "€", b"\x80".as_slice()),
        #[cfg(feature = "encoding-western")]
        ("ISO-8859-15", "€", b"\xa4".as_slice()),
        #[cfg(feature = "encoding-legacy")]
        ("WINDOWS-1251", "Ж", b"\xc6".as_slice()),
        #[cfg(feature = "encoding-asian")]
        ("SHIFT-JIS", "あ", b"\x82\xa0".as_slice()),
        #[cfg(feature = "encoding-asian")]
        ("EUC-KR", "가", b"\xb0\xa1".as_slice()),
        #[cfg(feature = "encoding-asian")]
        ("GBK", "中", b"\xd6\xd0".as_slice()),
    ] {
        let encoding = worktree::encoding::for_label(label)?;
        let mut encoded = Vec::new();
        worktree::encode_to_worktree(text.as_bytes(), encoding, &mut encoded)?;
        assert_eq!(encoded, expected, "{label} produces the expected worktree bytes");

        let mut decoded = Vec::new();
        worktree::encode_to_git(&encoded, encoding, &mut decoded, RoundTripCheck::Fail)?;
        assert_eq!(decoded, text.as_bytes(), "{label} round-trips through UTF-8");
    }
    Ok(())
}

#[test]
fn pipeline_in_nonbare_repo_without_index() -> TestResult {
    let repo = named_subrepo_opts("make_basic_repo.sh", "all-untracked", Default::default())?;
    let _ = repo.filter_pipeline(None)?;
    Ok(())
}

use gix::bstr::ByteSlice;
use gix_filter::pipeline::convert::to_worktree;

use crate::util::{named_repo, named_subrepo_opts};

#[test]
fn pipeline_in_repo_without_special_options() -> TestResult {
    let repo = named_repo("make_basic_repo.sh")?;
    let (mut pipe, index) = repo.filter_pipeline(None)?;

    let input = "hi\n";
    {
        let out = pipe.convert_to_git(input.as_bytes(), Path::new("file"), &index)?;
        assert!(!out.is_changed(), "no filtering is configured, nothing changes");
    }

    {
        let out = pipe.convert_to_worktree(input.as_bytes(), "file".into(), to_worktree::Options::default())?;
        assert!(!out.is_changed(), "no filtering is configured, nothing changes");
    }

    Ok(())
}

#[test]
fn repo_local_filter_driver_configuration_overrides_global_configuration() -> TestResult {
    let mut repo = named_repo("make_basic_repo.sh")?;
    repo.config_snapshot_mut()
        .append_config(
            ["filter.lfs.clean=global-clean", "filter.lfs.smudge=global-smudge"],
            gix_config::Source::User,
        )?
        .append_config(["filter.lfs.clean=local-clean"], gix_config::Source::Local)?;

    let drivers = gix::filter::Pipeline::options(&repo)?.drivers;
    assert_eq!(drivers.len(), 1, "configuration for the same driver is merged");
    assert_eq!(
        drivers[0].clean.as_deref().map(Vec::as_slice),
        Some(b"local-clean".as_slice()),
        "repository-local properties take precedence"
    );
    assert_eq!(
        drivers[0].smudge.as_deref().map(Vec::as_slice),
        Some(b"global-smudge".as_slice()),
        "properties not overridden locally are inherited"
    );
    Ok(())
}

#[test]
fn conversion_safety_respects_configuration_trust() -> TestResult {
    use gix_filter::pipeline::CrlfRoundTripCheck;
    use gix_sec::Trust;

    for (trust, options, use_config) in [
        (Trust::Reduced, crate::restricted(), false),
        (Trust::Full, crate::restricted(), true),
        (
            Trust::Full,
            crate::restricted().filter_config_section(|meta| meta.source != gix_config::Source::Local),
            false,
        ),
        (
            Trust::Reduced,
            crate::restricted().filter_config_section(|_| true),
            true,
        ),
    ] {
        let mut repo = crate::util::repo_opts("make_basic_repo.sh", options.strict_config(true))?.to_thread_local();
        repo.config_snapshot_mut().append_config(
            [
                "core.safecrlf=true",
                "core.autocrlf=true",
                "core.checkRoundtripEncoding=UTF-16",
            ],
            gix_config::Source::User,
        )?;
        repo.config_snapshot_mut()
            .append(gix_config::File::from_bytes_no_includes(
                b"[core]
                    safecrlf = false
                    checkRoundtripEncoding =
                ",
                gix_config::file::Metadata::from(gix_config::Source::Local).with(trust),
                Default::default(),
            )?)?;

        let options = gix::filter::Pipeline::options(&repo)?;
        assert_eq!(
            options.crlf_roundtrip_check,
            if use_config {
                CrlfRoundTripCheck::Skip
            } else {
                CrlfRoundTripCheck::Fail
            },
            "only eligible configuration can disable CRLF safety"
        );
        assert_eq!(
            options.encodings_with_roundtrip_check,
            if use_config {
                Vec::new()
            } else {
                vec![gix::bstr::BString::from("UTF-16")]
            },
            "only eligible configuration can remove encoding round-trip checks"
        );
        let (mut pipeline, index) = repo.filter_pipeline(None)?;
        assert_eq!(
            pipeline
                .convert_to_git(b"mixed\nend\r\n".as_slice(), Path::new("mixed"), &index)
                .is_err(),
            !use_config,
            "untrusted configuration must not permit irreversible line-ending conversion"
        );
        drop(pipeline);

        repo.config_snapshot_mut()
            .append(gix_config::File::from_bytes_no_includes(
                b"[core]
                    safecrlf = invalid
                ",
                gix_config::file::Metadata::from(gix_config::Source::Local).with(trust),
                Default::default(),
            )?)?;
        assert_eq!(
            gix::filter::Pipeline::options(&repo).is_err(),
            use_config,
            "ineligible safety configuration is ignored before parsing"
        );
    }
    Ok(())
}

#[test]
#[cfg(all(feature = "blob-diff", feature = "merge"))]
fn legacy_driver_names_are_canonical() -> TestResult {
    let repo = named_repo("make_legacy_config_consumers.sh")?;
    let filters = gix::filter::Pipeline::options(&repo)?.drivers;
    assert_eq!(
        filters.len(),
        2,
        r#"[filter.Legacy] folds to legacy and merges with quoted "legacy"; quoted "Legacy" stays distinct"#
    );
    let filter = filters
        .iter()
        .find(|driver| driver.name == "legacy")
        .expect(r#"[filter.Legacy] and [filter "legacy"] both identify the lowercase legacy filter"#);
    assert_eq!(
        filter.clean.as_deref().map(Vec::as_slice),
        Some(b"legacy-clean".as_slice()),
        r#"[filter.Legacy] supplies clean for legacy; quoted "Legacy" is distinct and cannot override it"#
    );
    assert_eq!(
        filter.smudge.as_deref().map(Vec::as_slice),
        Some(b"quoted-smudge".as_slice()),
        r#"[filter "legacy"] supplies smudge for the same driver as the lowercased [filter.Legacy]"#
    );

    let diff = repo.diff_resource_cache(Default::default(), Default::default())?;
    let diffs = diff.filter.drivers();
    assert_eq!(
        diffs.len(),
        2,
        r#"[diff.Legacy] folds to legacy and merges with quoted "legacy"; quoted "Legacy" stays distinct"#
    );
    let diff = diffs
        .iter()
        .find(|driver| driver.name == "legacy")
        .expect(r#"[diff.Legacy] and [diff "legacy"] both identify the lowercase legacy diff driver"#);
    assert_eq!(
        diff.command.as_ref().map(|value| value.as_bstr()),
        Some("legacy-diff".into()),
        r#"[diff.Legacy] supplies command for legacy; quoted "Legacy" configures a separate driver"#
    );
    assert_eq!(
        diff.binary_to_text_command.as_ref().map(|value| value.as_bstr()),
        Some("quoted-textconv".into()),
        r#"[diff "legacy"] supplies textconv for the same driver as the lowercased [diff.Legacy]"#
    );

    let merge = repo.merge_resource_cache(Default::default())?;
    let merges = merge.drivers();
    assert_eq!(
        merges.len(),
        2,
        r#"[merge.Legacy] folds to legacy and merges with quoted "legacy"; quoted "Legacy" stays distinct"#
    );
    let merge = merges
        .iter()
        .find(|driver| driver.name == "legacy")
        .expect(r#"[merge.Legacy] and [merge "legacy"] both identify the lowercase legacy merge driver"#);
    assert_eq!(
        merge.command, "legacy-merge",
        r#"[merge.Legacy] supplies driver for legacy; quoted "Legacy" is distinct and cannot override it"#
    );
    assert_eq!(
        merge.recursive.as_ref().map(|value| value.as_bstr()),
        Some("binary".into()),
        r#"[merge "legacy"] supplies recursive for the same driver as the lowercased [merge.Legacy]"#
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn pipeline_worktree_file_to_object() -> TestResult {
    use super::blob_id;

    let repo = named_repo("repo_with_untracked_files.sh")?.with_object_memory();
    let work_dir = repo.workdir().expect("non-bare");
    let (mut pipe, index) = repo.filter_pipeline(None)?;
    fn take_two<A, B, C>(t: Option<(A, B, C)>) -> Option<(A, B)> {
        t.map(|t| (t.0, t.1))
    }

    let submodule_id = gix::open_opts(work_dir.join("embedded-repository"), gix::open::Options::isolated())?
        .head_id()?
        .detach();
    assert_eq!(
        take_two(pipe.worktree_file_to_object("embedded-repository".into(), &index)?),
        Some((submodule_id, gix::object::tree::EntryKind::Commit))
    );
    for path in ["submodule", "submodule/", "submodule/.", "empty-dir/../submodule"] {
        assert_eq!(
            take_two(pipe.worktree_file_to_object(path.into(), &index)?),
            Some((submodule_id, gix::object::tree::EntryKind::Commit)),
            "directory validation preserves safe path spellings: {path}"
        );
    }
    assert_eq!(
        take_two(pipe.worktree_file_to_object("uninitialized-embedded-repository".into(), &index)?),
        None,
        "repositories that don't have HEAD pointing to an ID yet are ignored"
    );
    assert!(work_dir.join("empty-dir").is_dir());
    assert_eq!(
        take_two(pipe.worktree_file_to_object("empty-dir".into(), &index)?),
        None,
        "directories that aren't even repos are also ignored"
    );
    assert_eq!(
        take_two(pipe.worktree_file_to_object("file".into(), &index)?),
        Some((blob_id(&repo, b"content\n"), gix::object::tree::EntryKind::Blob))
    );
    assert_eq!(
        take_two(pipe.worktree_file_to_object("link".into(), &index)?),
        Some((blob_id(&repo, b"file"), gix::object::tree::EntryKind::Link))
    );
    assert_eq!(
        take_two(pipe.worktree_file_to_object("exe".into(), &index)?),
        Some((
            blob_id(&repo, b"binary\n"),
            gix::object::tree::EntryKind::BlobExecutable
        ))
    );
    assert_eq!(
        take_two(pipe.worktree_file_to_object("missing".into(), &index)?),
        None,
        "Missing files are specifically typed and no error"
    );
    assert!(work_dir.join("fifo").exists(), "there is a fifo");
    assert_eq!(
        take_two(pipe.worktree_file_to_object("fifo".into(), &index)?),
        None,
        "untrackable entries are just ignored as if they didn't exist"
    );
    for path in [
        "directory-link/embedded-repository",
        "directory-link/submodule",
        "directory-link/file",
        "directory-link/link",
        "directory-link/",
        "directory-link/.",
        "empty-dir/../directory-link/",
        "empty-dir/../directory-link/.",
        "directory-link/../file",
        "../file",
    ] {
        let err = pipe
            .worktree_file_to_object(path.into(), &index)
            .expect_err("object creation must not traverse a symlink");
        assert!(err.is_validation(), "the unsafe path is rejected: {path}: {err:?}");
        assert!(
            pipe.worktree_file_to_id(path.into(), &index, &AtomicBool::new(false))
                .expect_err("hashing must preserve the writer's path validation")
                .is_validation(),
            "hashing rejects the unsafe path: {path}"
        );
    }
    for path in ["", ".", "..", "empty-dir/.."] {
        let err = pipe
            .worktree_file_to_object(path.into(), &index)
            .expect_err("a path without a file name must not be added, even if it has a parent");
        assert!(err.is_validation(), "the path without a file name is rejected: {path}");
        assert!(
            pipe.worktree_file_to_id(path.into(), &index, &AtomicBool::new(false))
                .expect_err("hashing requires a file name too")
                .is_validation(),
            "hashing rejects the path without a file name: {path}"
        );
        assert_eq!(
            err.metadata().next().expect("the validation error retains its input")["input"],
            gix_error::MetadataValue::from(path.as_bytes()),
            "the original path bytes remain available in the validation error"
        );
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn worktree_file_to_object_recomputes_submodule_trust() -> TestResult {
    fn check_submodule_trust(meta: &gix_config::file::Metadata) -> bool {
        if meta
            .path
            .as_ref()
            .is_some_and(|path| path.ends_with(Path::new("modules/submodule/config")))
        {
            assert_eq!(
                meta.trust,
                gix_sec::Trust::Full,
                "the fixture submodule is owned by this user, regardless of the parent's forced trust"
            );
        }
        true
    }
    let repo = named_subrepo_opts(
        "repo_with_untracked_files.sh",
        ".",
        gix::open::Options::isolated()
            .with_trust(gix_sec::Trust::Reduced)
            .filter_config_section(check_submodule_trust),
    )?;
    assert_eq!(repo.git_dir_trust(), gix_sec::Trust::Reduced, "parent trust is forced");
    let (mut pipe, index) = repo.filter_pipeline(None)?;
    assert!(
        pipe.worktree_file_to_object("submodule".into(), &index)?.is_some(),
        "opening the submodule consults its local core.worktree configuration"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn worktree_file_to_object_rejects_parent_symlinks() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_writable_with_args(
        "make_worktree_file_ids.sh",
        ["sha1"],
        gix_testtools::Creation::Execute,
    )?;
    let repo = gix::open_opts(fixture.path().join("repo"), crate::restricted())?;
    let (mut pipe, index) = repo.filter_pipeline(None)?;
    assert!(
        pipe.worktree_file_to_object("parent-link/file".into(), &index).is_err(),
        "reading a worktree entry must not follow a parent symlink outside the worktree"
    );
    Ok(())
}

#[test]
fn worktree_file_to_id_matches_git_without_writing_objects() -> TestResult {
    for hash in gix::hash::Kind::all() {
        let fixture =
            gix_testtools::scripted_fixture_read_only_with_args("make_worktree_file_ids.sh", [hash.to_string()])?;
        let repo = gix::open_opts(fixture.join("repo"), crate::restricted())?;
        let (mut pipe, index) = repo.filter_pipeline(None)?;
        for record in std::fs::read(fixture.join("expected-entries"))?.split(|byte| *byte == 0) {
            if record.is_empty() {
                continue;
            }
            let (header, path) = record.split_once_str(b"\t").expect("Git separates metadata from paths");
            let mut header = header.split(|byte| *byte == b' ');
            let expected_kind = gix::objs::tree::EntryMode::from_bytes(header.next().expect("mode"))
                .expect("Git emits a valid mode")
                .kind();
            let expected_id = gix::ObjectId::from_hex(header.next().expect("object ID"))?;
            assert!(
                !repo.has_object(expected_id),
                "the fixture keeps oracle objects separate"
            );
            let (actual_id, actual_kind, metadata) = pipe
                .worktree_file_to_id(path.as_bstr(), &index, &AtomicBool::new(false))?
                .expect("the fixture entry is trackable");
            assert_eq!(
                (actual_id, actual_kind),
                (expected_id, expected_kind),
                "Git agrees for {path:?}"
            );
            assert_eq!(
                metadata.len(),
                repo.workdir()
                    .expect("non-bare")
                    .join(gix::path::from_bstr(path.as_bstr())?)
                    .symlink_metadata()?
                    .len(),
                "returned metadata describes the worktree representation"
            );
            assert!(!repo.has_object(actual_id), "hashing does not persist objects");
        }
    }
    Ok(())
}

#[test]
fn worktree_file_to_id_preserves_missing_paths_filters_and_cancellation() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_worktree_file_ids.sh", ["sha1"])?;
    let repo = gix::open_opts(fixture.join("repo"), crate::restricted())?;
    let (mut pipe, index) = repo.filter_pipeline(None)?;
    let interrupt = AtomicBool::new(false);
    for path in ["missing", "absent/parent/file", "plain/child/grandchild"] {
        assert!(
            pipe.worktree_file_to_id(path.into(), &index, &interrupt)?.is_none(),
            "missing entries and blocked paths retain the object-writing API's absent outcome"
        );
    }
    assert!(
        pipe.worktree_file_to_id("failure".into(), &index, &interrupt).is_err(),
        "required filter failures remain errors"
    );
    assert!(
        pipe.worktree_file_to_id("../outside/file".into(), &index, &interrupt)
            .is_err(),
        "paths cannot escape the worktree root"
    );
    #[cfg(unix)]
    assert!(
        pipe.worktree_file_to_id("parent-link/file".into(), &index, &interrupt)
            .is_err(),
        "hashing shares the writer's parent-symlink check"
    );
    assert!(
        pipe.worktree_file_to_id("missing".into(), &index, &AtomicBool::new(true))
            .expect_err("interruption precedes path reads")
            .is_cancelled(),
        "the caller can distinguish interruption from a missing path"
    );
    Ok(())
}

#[test]
#[cfg(unix)]
fn worktree_file_to_object_opens_submodules_after_path_options_were_consumed() -> TestResult {
    use gix_testtools::Result;

    let repo = named_repo("repo_with_untracked_files.sh")?;
    let submodule = gix::open_opts(
        repo.workdir().expect("non-bare").join("submodule"),
        gix::open::Options::isolated(),
    )?;
    let checked_out_head = submodule.head_id()?;
    let mut repo = gix::open_opts(repo.git_dir(), gix::open::Options::isolated().open_path_as_is(true))?;

    fn submodule_entry(repo: &gix::Repository) -> Result<Option<(gix::ObjectId, gix::object::tree::EntryKind)>> {
        let (mut pipe, index) = repo.filter_pipeline(None)?;
        Ok(pipe
            .worktree_file_to_object("submodule".into(), &index)?
            .map(|(id, kind, _)| (id, kind)))
    }

    let (id, kind) = submodule_entry(&repo)?.expect("the submodule can be opened");
    assert_eq!(
        id, checked_out_head,
        "the ID comes from the opened submodule's HEAD, not the superproject's index"
    );
    assert_eq!(
        kind,
        gix::object::tree::EntryKind::Commit,
        "an option used to open the parent repository must not affect opening its submodule"
    );

    repo.reload()?;
    let (id, kind) = submodule_entry(&repo)?.expect("the submodule can still be opened after reload");
    assert_eq!(
        id, checked_out_head,
        "reload-only options must not prevent reading the opened submodule's HEAD"
    );
    assert_eq!(
        kind,
        gix::object::tree::EntryKind::Commit,
        "reload-only options must not affect opening a submodule afterward"
    );
    Ok(())
}

#[test]
fn pipeline_with_autocrlf() -> TestResult {
    let repo = named_repo("make_config_repo.sh")?;
    let (mut pipe, index) = repo.filter_pipeline(None)?;

    let input = "hi\r\n";
    {
        let out = pipe.convert_to_git(input.as_bytes(), Path::new("file"), &index)?;
        assert!(out.is_changed(), "filtering is configured so a change should happen");
        assert_eq!(
            out.as_bytes()
                .expect("a buffer is needed for eol conversions")
                .as_bstr(),
            "hi\n"
        );
    }

    {
        let out = pipe.convert_to_worktree("hi\n".as_bytes(), "file".into(), to_worktree::Options::default())?;
        assert_eq!(
            out.as_bytes()
                .expect("a buffer is needed for eol conversions")
                .as_bstr(),
            input,
            "autocrlf converts text LF to CRLF in the worktree"
        );
    }
    Ok(())
}

#[test]
fn pipeline_validates_overridden_autocrlf() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args(
        "make_filter_config_repo.sh",
        ["invalid-autocrlf-before-implicit"],
    )?;
    let strict = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
    let git_succeeded = std::fs::read_to_string(fixture.join("git-status"))?.trim() == "0";
    assert_eq!(
        gix::filter::Pipeline::options(&strict).is_ok(),
        git_succeeded,
        "an invalid earlier core.autocrlf value is an error in strict mode"
    );
    let lenient = gix::open_opts(&fixture, crate::restricted().strict_config(false))?;
    assert_eq!(
        gix::filter::Pipeline::options(&lenient)?.eol_config.auto_crlf,
        gix_filter::eol::AutoCrlf::Enabled,
        "lenient mode uses the last value even after an earlier error"
    );
    Ok(())
}

#[test]
fn pipeline_with_implicit_autocrlf() -> TestResult {
    use std::io::Read;

    for case in [
        "implicit-autocrlf",
        "implicit-autocrlf-overrides-false",
        "empty-autocrlf-overrides-implicit",
        "mixed-case-input-before-false",
    ] {
        let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_filter_config_repo.sh", [case])?;
        let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
        let (mut pipe, index) = repo.filter_pipeline(None)?;
        let input = std::fs::File::open(fixture.join("file"))?;
        let mut actual = Vec::new();
        pipe.convert_to_git(input, Path::new("file"), &index)?
            .read_to_end(&mut actual)?;
        assert_eq!(
            actual,
            std::fs::read(fixture.join("git-clean"))?,
            "the last core.autocrlf value determines whether Git normalizes CRLF in {case}"
        );
    }
    Ok(())
}

#[test]
fn pipeline_with_safecrlf_modes() -> TestResult {
    use gix_filter::pipeline::CrlfRoundTripCheck;

    for (case, mode) in [
        ("implicit-safecrlf", CrlfRoundTripCheck::Fail),
        ("implicit-autocrlf-and-safecrlf", CrlfRoundTripCheck::Fail),
        ("mixed-case-safecrlf", CrlfRoundTripCheck::Warn),
    ] {
        let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_filter_config_repo.sh", [case])?;
        let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
        let (mut pipe, index) = repo.filter_pipeline(None)?;
        let input = std::fs::File::open(fixture.join("file"))?;
        let git_succeeded = std::fs::read_to_string(fixture.join("git-status"))?.trim() == "0";
        assert_eq!(
            pipe.convert_to_git(input, Path::new("file"), &index).is_ok(),
            git_succeeded,
            "safecrlf accepts or rejects a lossy conversion as Git does in {case}"
        );
        assert_eq!(
            gix::filter::Pipeline::options(&repo)?.crlf_roundtrip_check,
            mode,
            "safecrlf selects the requested round-trip mode in {case}"
        );
    }
    Ok(())
}

#[test]
fn pipeline_validates_overridden_safecrlf() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args(
        "make_filter_config_repo.sh",
        ["invalid-safecrlf-before-implicit"],
    )?;
    let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
    let git_succeeded = std::fs::read_to_string(fixture.join("git-status"))?.trim() == "0";
    assert_eq!(
        gix::filter::Pipeline::options(&repo).is_ok(),
        git_succeeded,
        "an invalid earlier core.safecrlf value is an error in strict mode"
    );
    Ok(())
}

#[test]
#[cfg(feature = "status")]
fn safecrlf_does_not_prevent_status_or_diff() -> TestResult {
    use gix::diff::blob::{ResourceKind, pipeline::WorktreeRoots};

    let fixture =
        gix_testtools::scripted_fixture_read_only_with_args("make_filter_config_repo.sh", ["safecrlf-status"])?;
    let repo = gix::open_opts(&fixture, crate::restricted())?;
    let git_reports_changes = !std::fs::read(fixture.join("git-status"))?.is_empty();
    assert_eq!(
        repo.is_dirty()?,
        git_reports_changes,
        "status reports a modified CRLF file"
    );
    let git_reports_same = !std::fs::read(fixture.join("git-status-same"))?.is_empty();
    assert!(
        !git_reports_same,
        "the CRLF worktree form matches the staged LF contents"
    );
    let mut status = repo.status(gix::progress::Discard)?.into_iter(["same".into()])?;
    assert_eq!(
        status.next().transpose()?.is_some(),
        git_reports_same,
        "status compares the normalized contents of the CRLF file"
    );

    let mut diff = repo.diff_resource_cache(
        gix::diff::blob::pipeline::Mode::ToGit,
        WorktreeRoots {
            old_root: None,
            new_root: Some(fixture.clone()),
        },
    )?;
    let kind = ResourceKind::NewOrDestination;
    diff.set_resource(
        None,
        gix::object::tree::EntryKind::Blob,
        "file".into(),
        kind,
        &repo.objects,
    )?;
    let git_diff = std::fs::read(fixture.join("git-diff"))?;
    let git_added_line = git_diff
        .lines_with_terminator()
        .find(|line| line.starts_with(b"+modified"))
        .and_then(|line| line.strip_prefix(b"+"))
        .expect("Git diffs the edited line despite the lossy conversion");
    let data = diff.resource(kind).expect("the worktree file is diffable").data;
    assert_eq!(
        data.as_slice(),
        Some(git_added_line),
        "diff sees the same normalized form of the edited CRLF file as Git"
    );
    Ok(())
}

#[test]
#[cfg(feature = "blame")]
fn blame_can_normalize_an_unsaved_crlf_buffer() -> TestResult {
    use std::io::Read;

    let fixture =
        gix_testtools::scripted_fixture_read_only_with_args("make_filter_config_repo.sh", ["safecrlf-status"])?;
    let repo = gix::open_opts(&fixture, crate::restricted())?;
    let (mut pipe, index) = repo.filter_pipeline(None)?;
    pipe.options_mut().crlf_roundtrip_check = gix_filter::pipeline::CrlfRoundTripCheck::Skip;
    let mut contents = Vec::new();
    pipe.convert_to_git(b"original\r\n".as_slice(), Path::new("same"), &index)?
        .read_to_end(&mut contents)?;
    let blame = repo.blame_file(
        "same".into(),
        gix::blame::Start::Contents {
            first_suspect: repo.head_id()?.detach(),
            contents: contents.into(),
        },
        Default::default(),
    )?;
    let git_blame = std::fs::read(fixture.join("git-blame"))?;
    let git_commit_id = git_blame
        .split(|byte| *byte == b' ')
        .next()
        .expect("Git reports a commit");
    assert_eq!(
        blame
            .entries
            .first()
            .expect("blame reports the buffer's line")
            .commit_id,
        gix::ObjectId::from_hex(git_commit_id)?,
        "both blame the same commit for the normalized CRLF content"
    );
    Ok(())
}

#[test]
fn pipeline_does_not_truncate_core_eol_at_nul() -> TestResult {
    let fixture = gix_testtools::scripted_fixture_read_only_with_args(
        "make_filter_config_repo.sh",
        ["nul-in-eol-checkout", std::env::consts::FAMILY],
    )?;
    let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
    assert_eq!(
        std::fs::read(fixture.join("git-worktree"))?,
        b"hi\r\n",
        "Git recognizes the CRLF prefix before the NUL"
    );
    assert_eq!(
        gix::filter::Pipeline::options(&repo)?.eol_config.eol,
        None,
        "gix considers the entire value unrecognized and falls back to native line endings"
    );
    Ok(())
}

#[test]
fn pipeline_with_checkout_eol_modes() -> TestResult {
    use std::io::Read;

    for case in [
        "mixed-case-autocrlf-checkout",
        "mixed-case-eol-checkout",
        "implicit-after-lf-checkout",
        "implicit-after-crlf-checkout",
        "unknown-after-lf-checkout",
        "unknown-after-crlf-checkout",
    ] {
        let fixture = gix_testtools::scripted_fixture_read_only_with_args(
            "make_filter_config_repo.sh",
            [case, std::env::consts::FAMILY],
        )?;
        let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
        let (mut pipe, _) = repo.filter_pipeline(None)?;
        let mut actual = Vec::new();
        pipe.convert_to_worktree(b"hi\n", "file".into(), to_worktree::Options::default())?
            .read_to_end(&mut actual)?;
        assert_eq!(
            actual,
            std::fs::read(fixture.join("git-worktree"))?,
            "the configured checkout line endings match Git in {case}"
        );
    }
    Ok(())
}

#[test]
fn pipeline_requires_an_explicit_round_trip_encoding_list() -> TestResult {
    for (case, lenient_encodings) in [
        ("implicit-round-trip-encoding", &["UTF-16"][..]),
        ("overridden-round-trip-encoding", &["UTF-8"][..]),
        ("empty-round-trip-encoding", &[][..]),
    ] {
        let fixture = gix_testtools::scripted_fixture_read_only_with_args("make_filter_config_repo.sh", [case])?;
        let repo = gix::open_opts(&fixture, crate::restricted().strict_config(true))?;
        let git_succeeded = std::fs::read_to_string(fixture.join("git-status"))?.trim() == "0";
        let options = gix::filter::Pipeline::options(&repo);
        assert_eq!(
            options.is_ok(),
            git_succeeded,
            "Git and gix accept the same values in {case}"
        );
        if git_succeeded {
            assert!(
                options?.encodings_with_roundtrip_check.is_empty(),
                "an empty list disables checks"
            );
        } else {
            let err = options.err().expect("the implicit value is rejected");
            assert!(err.is_validation(), "a missing required value is invalid");
            assert_eq!(
                err.metadata_merged().get("key"),
                Some(&"core.checkRoundTripEncoding".into()),
                "the error identifies the configuration key"
            );
        }
        let lenient = gix::open_opts(&fixture, crate::restricted().strict_config(false))?;
        assert_eq!(
            gix::filter::Pipeline::options(&lenient)?.encodings_with_roundtrip_check,
            lenient_encodings,
            "lenient configuration uses the last explicit encoding list in {case}"
        );
    }
    Ok(())
}
