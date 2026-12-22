use std::{io::Read, path::Path};

use bstr::ByteSlice;
use gix_filter::{eol, pipeline::CrlfRoundTripCheck};

use crate::{
    driver::{apply::driver_with_process, driver_path},
    pipeline::pipeline,
};

#[test]
fn no_driver_but_filter_with_autocrlf() -> gix_testtools::TestResult {
    let (_cache, mut pipe) = pipeline("no-filter", || {
        (
            vec![],
            Vec::new(),
            CrlfRoundTripCheck::Fail,
            eol::Configuration {
                auto_crlf: eol::AutoCrlf::Enabled,
                eol: None,
            },
        )
    })?;

    let mut out = pipe.convert_to_git(
        "hi\r\n".as_bytes(),
        Path::new("any.txt"),
        &mut |_path, _attrs| {},
        &mut no_object_in_index,
    )?;

    assert_eq!(
        out.as_bytes().expect("read converted to buffer").as_bstr(),
        "hi\n",
        "the read is read into memory if there is no driver"
    );
    let mut buf = Vec::new();
    out.read_to_end(&mut buf)?;
    assert_eq!(buf.as_bstr(), "hi\n", "we can consume the output");
    Ok(())
}

#[test]
fn crlf_round_trip_override_applies_to_one_conversion() -> gix_testtools::TestResult {
    let (_cache, mut pipe) = pipeline("no-filter", || {
        (
            vec![],
            Vec::new(),
            CrlfRoundTripCheck::Fail,
            eol::Configuration {
                auto_crlf: eol::AutoCrlf::Input,
                eol: None,
            },
        )
    })?;
    let input = b"hi\r\n".as_slice();
    let path = Path::new("any.txt");
    let out = pipe.convert_to_git_with_crlf_check(
        input,
        path,
        &mut |_, _| {},
        &mut no_object_in_index,
        CrlfRoundTripCheck::Skip,
    )?;
    assert_eq!(
        out.as_bytes(),
        Some(b"hi\n".as_slice()),
        "the override allows normalization"
    );
    drop(out);
    assert!(
        pipe.convert_to_git(input, path, &mut |_, _| {}, &mut no_object_in_index)
            .is_err(),
        "the next conversion still rejects CRLF that checkout would not restore"
    );
    Ok(())
}

#[test]
fn all_stages_mean_streaming_is_impossible() -> gix_testtools::TestResult {
    let (mut cache, mut pipe) = pipeline("all-filters", || {
        (
            vec![driver_with_process()],
            Vec::new(),
            CrlfRoundTripCheck::Fail,
            Default::default(),
        )
    })?;

    let source_hash = match gix_testtools::object_hash() {
        gix_hash::Kind::Sha1 => "2188d1cdee2b93a80084b61af431a49d21bc7cc0",
        gix_hash::Kind::Sha256 => "66b8b3bf4f18bcb5f74e09b24ac62e10934e9453a1de9793edb9390dc2ab1d6b",
        _ => unimplemented!(),
    };
    let src = format!("➡a\r\n➡b\r\n➡$Id: {source_hash}$");
    let mut out = pipe.convert_to_git(
        src.as_bytes(),
        Path::new("any.txt"),
        &mut |path, attrs| {
            cache
                .at_entry(path, None, &gix_object::find::Never)
                .expect("cannot fail")
                .matching_attributes(attrs);
        },
        &mut no_object_in_index,
    )?;
    assert!(out.is_changed(), "filters were applied");
    assert!(out.as_read().is_none(), "non-driver filters operate in-memory");
    let buf = out.as_bytes().expect("in-memory operation");
    assert_eq!(buf.as_bstr(), "a\nb\n$Id$", "filters were successfully reversed");
    Ok(())
}

#[test]
fn only_driver_means_streaming_is_possible() -> gix_testtools::TestResult {
    let (mut cache, mut pipe) = pipeline("driver-only", || {
        (
            vec![driver_with_process()],
            Vec::new(),
            CrlfRoundTripCheck::Skip,
            Default::default(),
        )
    })?;

    let source_hash = match gix_testtools::object_hash() {
        gix_hash::Kind::Sha1 => "2188d1cdee2b93a80084b61af431a49d21bc7cc0",
        gix_hash::Kind::Sha256 => "66b8b3bf4f18bcb5f74e09b24ac62e10934e9453a1de9793edb9390dc2ab1d6b",
        _ => unimplemented!(),
    };
    let src = format!("➡a\r\n➡b\r\n➡$Id: {source_hash}$");
    let mut out = pipe.convert_to_git(
        src.as_bytes(),
        Path::new("subdir/doesnot/matter/any.txt"),
        &mut |path, attrs| {
            cache
                .at_entry(path, None, &gix_object::find::Never)
                .expect("cannot fail")
                .matching_attributes(attrs);
        },
        &mut no_object_in_index,
    )?;
    assert!(out.is_changed(), "filters were applied");
    assert!(out.as_read().is_some(), "filter-only can be streamed");
    let mut buf = Vec::new();
    out.read_to_end(&mut buf)?;
    assert_eq!(
        buf.as_bstr(),
        format!("a\r\nb\r\n$Id: {source_hash}$"),
        "one filter was reversed"
    );
    Ok(())
}

#[test]
fn process_without_clean_is_inactive_even_in_strict_mode() -> gix_testtools::TestResult {
    use bstr::{BStr, ByteVec};
    use gix_filter::Driver;

    let (mut cache, mut pipe) = pipeline("driver-only", || {
        let mut process = driver_path();
        process.push_str(" process smudge-only");
        let driver = Driver {
            name: "arrow".into(),
            clean: None,
            smudge: None,
            process: Some(process),
            required: false,
        };
        (vec![driver], Vec::new(), CrlfRoundTripCheck::Skip, Default::default())
    })?;
    let mut attributes = |path: &BStr, attrs: &mut gix_attributes::search::Outcome| {
        cache
            .at_entry(path, None, &gix_object::find::Never)
            .expect("fixture attributes can be read")
            .matching_attributes(attrs);
    };
    let path = Path::new("sample");
    let input = b"worktree bytes\n".as_slice();
    for strict in [true, false] {
        pipe.set_fail_on_clean_filter_error(strict);
        let mut actual = Vec::new();
        pipe.convert_to_git(input, path, &mut attributes, &mut no_call)?
            .read_to_end(&mut actual)?;
        assert_eq!(actual, input, "strict={strict}: no clean capability was advertised");
    }
    Ok(())
}

#[test]
fn strict_clean_filter_reports_an_aborted_capability_on_subsequent_paths() -> gix_testtools::TestResult {
    use gix_filter::driver::apply::CleanFilterError;

    let (mut cache, mut pipe) = pipeline("driver-only", || {
        (
            vec![driver_with_process()],
            Vec::new(),
            CrlfRoundTripCheck::Skip,
            Default::default(),
        )
    })?;
    pipe.set_fail_on_clean_filter_error(true);
    for path in ["abort-clean", "sample"] {
        let err = pipe
            .convert_to_git(
                b"worktree bytes\n".as_slice(),
                Path::new(path),
                &mut |path, attrs| {
                    cache
                        .at_entry(path, None, &gix_object::find::Never)
                        .expect("fixture attributes can be read")
                        .matching_attributes(attrs);
                },
                &mut no_call,
            )
            .err()
            .expect("an aborted clean operation must not fall back to the input");
        assert_eq!(
            err.downcast_any_ref::<CleanFilterError>().map(|err| err.name.as_bstr()),
            Some(bstr::BStr::new("arrow")),
            "{path}: the clean error identifies the process that aborted cleaning"
        );
    }
    Ok(())
}

#[test]
fn no_filter_means_reader_is_returned_unchanged() -> gix_testtools::TestResult {
    let (mut cache, mut pipe) = pipeline("no-filters", || {
        (vec![], Vec::new(), CrlfRoundTripCheck::Fail, Default::default())
    })?;

    let source_hash = match gix_testtools::object_hash() {
        gix_hash::Kind::Sha1 => "2188d1cdee2b93a80084b61af431a49d21bc7cc0",
        gix_hash::Kind::Sha256 => "66b8b3bf4f18bcb5f74e09b24ac62e10934e9453a1de9793edb9390dc2ab1d6b",
        _ => unimplemented!(),
    };
    let input = format!("➡a\r\n➡b\r\n➡$Id: {source_hash}$");
    let mut out = pipe.convert_to_git(
        input.as_bytes(),
        Path::new("other.txt"),
        &mut |path, attrs| {
            cache
                .at_entry(path, None, &gix_object::find::Never)
                .expect("cannot fail")
                .matching_attributes(attrs);
        },
        &mut no_call,
    )?;
    assert!(!out.is_changed(), "no filter was applied");
    let actual = out
        .as_read()
        .expect("input is unchanged, we get the original stream back");
    let mut buf = Vec::new();
    actual.read_to_end(&mut buf)?;
    assert_eq!(buf.as_bstr(), input, "input is unchanged");
    Ok(())
}

#[test]
fn absent_clean_commands_are_skipped_but_unresolved_drivers_fail_in_strict_mode() -> gix_testtools::TestResult {
    use bstr::{BStr, ByteVec};
    use gix_filter::{Driver, driver::apply::CleanFilterError};

    let mut smudge = driver_path();
    smudge.push_str(" smudge");
    let smudge_only = Driver {
        name: "arrow".into(),
        clean: None,
        smudge: Some(smudge),
        process: None,
        required: false,
    };
    let required_smudge_only = Driver {
        required: true,
        ..smudge_only.clone()
    };
    let without_commands = Driver {
        smudge: None,
        ..smudge_only.clone()
    };
    for (case, drivers, must_clean) in [
        ("undefined driver", vec![], true),
        ("optional smudge-only driver", vec![smudge_only], false),
        ("required smudge-only driver", vec![required_smudge_only], false),
        ("driver without commands", vec![without_commands], false),
    ] {
        let (mut cache, mut pipe) = pipeline("driver-only", || {
            (drivers, Vec::new(), CrlfRoundTripCheck::Skip, Default::default())
        })?;
        let mut attributes = |path: &BStr, attrs: &mut gix_attributes::search::Outcome| {
            cache
                .at_entry(path, None, &gix_object::find::Never)
                .expect("fixture attributes can be read")
                .matching_attributes(attrs);
        };
        let path = "sample";
        let input = b"worktree bytes\n".as_slice();
        assert!(
            !pipe.must_apply_clean_filter(|_| unreachable!("default mode does not load attributes"))?,
            "{case}: cleaning is optional by default"
        );
        let mut actual = Vec::new();
        pipe.convert_to_git(input, Path::new(path), &mut attributes, &mut no_call)?
            .read_to_end(&mut actual)?;
        assert_eq!(actual, input, "{case}: default conversion preserves the input");

        pipe.set_fail_on_clean_filter_error(true);
        assert_eq!(
            pipe.must_apply_clean_filter(|attrs| {
                attributes(path.into(), attrs);
                Ok(())
            })?,
            must_clean,
            "{case}: a configured driver without a clean command or process can skip cleaning"
        );
        let result = pipe.convert_to_git(input, Path::new(path), &mut attributes, &mut no_call);
        if must_clean {
            let err = result
                .err()
                .expect("strict conversion rejects an unresolved driver before returning a reader");
            assert_eq!(
                err.downcast_any_ref::<CleanFilterError>().map(|err| err.name.as_bstr()),
                Some(BStr::new("arrow")),
                "{case}: the error identifies the selected driver"
            );
        } else {
            actual.clear();
            result?.read_to_end(&mut actual)?;
            assert_eq!(actual, input, "{case}: strict conversion preserves worktree bytes");
        }
    }
    Ok(())
}

#[test]
fn strict_clean_filter_can_close_stdin_early_on_success() -> gix_testtools::TestResult {
    let (mut cache, mut pipe) = pipeline("driver-only", || {
        use bstr::ByteVec;

        let mut clean = driver_path();
        clean.push_str(" take-one");
        let driver = gix_filter::Driver {
            name: "arrow".into(),
            clean: Some(clean),
            smudge: None,
            process: None,
            required: false,
        };
        (vec![driver], Vec::new(), CrlfRoundTripCheck::Skip, Default::default())
    })?;
    pipe.set_fail_on_clean_filter_error(true);

    let input = vec![b'a'; 1024 * 1024];
    for required in [false, true] {
        pipe.options_mut().drivers[0].required = required;
        let mut out = Vec::new();
        pipe.convert_to_git(
            input.as_slice(),
            Path::new("sample"),
            &mut |path, attrs| {
                cache
                    .at_entry(path, None, &gix_object::find::Never)
                    .expect("fixture attributes can be read")
                    .matching_attributes(attrs);
            },
            &mut no_object_in_index,
        )?
        .read_to_end(&mut out)?;
        assert_eq!(
            out, b"a",
            "a successful filter may consume only part of its input (required={required})"
        );
    }
    Ok(())
}

fn no_call(_buf: &mut Vec<u8>) -> gix_error::Result<Option<()>> {
    unreachable!("index function will not be called")
}

fn no_object_in_index(_buf: &mut Vec<u8>) -> gix_error::Result<Option<()>> {
    Ok(None)
}
