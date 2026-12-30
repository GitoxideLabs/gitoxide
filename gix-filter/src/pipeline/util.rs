use gix_error::{ErrorExt, Result, bail, message};
use std::path::Path;

use bstr::{BStr, BString, ByteSlice};
use smallvec::SmallVec;

use crate::{
    Driver, driver, eol,
    eol::AttributesDigest,
    pipeline::{Context, CrlfRoundTripCheck, FILTER_ATTR, Options},
};

pub(crate) struct Configuration<'a> {
    pub(crate) driver: Option<&'a Driver>,
    /// What attributes say about CRLF handling.
    pub(crate) _attr_digest: Option<eol::AttributesDigest>,
    /// The final digest that includes configuration values
    pub(crate) digest: eol::AttributesDigest,
    pub(crate) encoding: Option<gix_encoding::Encoding>,
    pub(crate) check_roundtrip_encoding: bool,
    /// Whether or not to apply the `ident` filter
    pub(crate) apply_ident_filter: bool,
}

impl<'driver> Configuration<'driver> {
    pub(crate) fn at_path(
        rela_path: &BStr,
        options: &'driver Options,
        attrs: &mut gix_attributes::search::Outcome,
        attributes: &mut dyn FnMut(&BStr, &mut gix_attributes::search::Outcome),
        fail_on_clean_filter_error: bool,
        ignore_unknown_encoding: bool,
        roundtrip_encodings: &[BString],
    ) -> Result<Configuration<'driver>> {
        fn extract_encoding(
            attr: &gix_attributes::search::Match<'_>,
            ignore_unknown: bool,
        ) -> Result<Option<gix_encoding::Encoding>> {
            let state = attr.assignment.state;
            if state.is_set() {
                bail!(gix_error::validation(
                    "Encodings must be names, like UTF-16, and cannot be booleans."
                ));
            }
            // An unset or empty encoding can override a more general pattern.
            let Some(name) = state.as_bstr().filter(|name| !name.is_empty()) else {
                return Ok(None);
            };
            match gix_encoding::Encoding::for_label(name) {
                Some(encoding) => Ok((encoding != gix_encoding::Encoding::Utf8).then_some(encoding)),
                None if ignore_unknown => {
                    gix_trace::warn!(encoding = %name, "Ignoring unavailable worktree encoding");
                    Ok(None)
                }
                None => Err(message!("The encoding named '{name}' isn't available").validation_error()),
            }
        }

        /// This is based on `git_path_check_crlf` in the git codebase.
        fn extract_crlf(attr: &gix_attributes::search::Match<'_>) -> Option<eol::AttributesDigest> {
            let state = attr.assignment.state;
            match state.as_bool() {
                Some(true) => Some(AttributesDigest::Text),
                Some(false) => Some(AttributesDigest::Binary),
                None => match state.as_bstr()?.as_bytes() {
                    b"input" => Some(AttributesDigest::TextInput),
                    b"auto" => Some(AttributesDigest::TextAuto),
                    _ => None,
                },
            }
        }

        fn extract_eol(attr: &gix_attributes::search::Match<'_>) -> Option<eol::Mode> {
            match attr.assignment.state.as_bstr()?.as_bytes() {
                b"lf" => Some(eol::Mode::Lf),
                b"crlf" => Some(eol::Mode::CrLf),
                _ => None,
            }
        }

        attributes(rela_path, attrs);
        let attrs: SmallVec<[_; crate::pipeline::ATTRS.len()]> = attrs.iter_selected().collect();
        let apply_ident_filter = attrs[1].assignment.state.is_set();
        let driver = if let Some(name) = attrs[FILTER_ATTR].assignment.state.as_bstr() {
            let driver = options.drivers.iter().find(|driver| driver.name == name);
            if fail_on_clean_filter_error && driver.is_none() {
                return Err(driver::apply::CleanFilterError { name: name.to_owned() }.raise());
            }
            driver
        } else {
            None
        };
        let encoding = extract_encoding(&attrs[5], ignore_unknown_encoding)?;
        let check_roundtrip_encoding = attrs[5]
            .assignment
            .state
            .as_bstr()
            .is_some_and(|name| roundtrip_encodings.iter().any(|label| name.eq_ignore_ascii_case(label)));

        let config = options.eol_config;
        let mut digest = extract_crlf(&attrs[4]);
        if digest.is_none() {
            digest = extract_crlf(&attrs[0]);
        }

        if digest != Some(AttributesDigest::Binary) {
            let eol = extract_eol(&attrs[3]);
            digest = match digest {
                Some(AttributesDigest::TextAuto) if eol == Some(eol::Mode::Lf) => Some(AttributesDigest::TextAutoInput),
                Some(AttributesDigest::TextAuto) if eol == Some(eol::Mode::CrLf) => {
                    Some(AttributesDigest::TextAutoCrlf)
                }
                _ => match eol {
                    Some(eol::Mode::CrLf) => Some(AttributesDigest::TextCrlf),
                    Some(eol::Mode::Lf) => Some(AttributesDigest::TextInput),
                    _ => digest,
                },
            };
        }

        let attr_digest = digest;
        digest = match digest {
            None => Some(config.auto_crlf.into()),
            Some(AttributesDigest::Text) => Some(config.to_eol().into()),
            _ => digest,
        };

        Ok(Configuration {
            driver,
            _attr_digest: attr_digest,
            digest: digest.expect("always set by now"),
            encoding,
            check_roundtrip_encoding,
            apply_ident_filter,
        })
    }
}

impl Context {
    pub(crate) fn with_path<'a>(&self, rela_path: &'a BStr) -> driver::apply::Context<'a, '_> {
        driver::apply::Context {
            rela_path,
            ref_name: self.ref_name.as_ref().map(AsRef::as_ref),
            treeish: self.treeish,
            blob: self.blob,
        }
    }
}

impl CrlfRoundTripCheck {
    pub(crate) fn to_eol_roundtrip_check(self, rela_path: &Path) -> Option<eol::convert_to_git::RoundTripCheck<'_>> {
        match self {
            CrlfRoundTripCheck::Fail => Some(eol::convert_to_git::RoundTripCheck::Fail { rela_path }),
            CrlfRoundTripCheck::Warn => Some(eol::convert_to_git::RoundTripCheck::Warn { rela_path }),
            CrlfRoundTripCheck::Skip => None,
        }
    }
}
