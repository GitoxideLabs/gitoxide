//! Repository components and methods selected by `core.fsync` and `core.fsyncMethod`.

use gix_error::{OptionExt, bail};

use crate::{
    Result,
    bstr::{BStr, ByteSlice},
    config::{self, tree::Core},
};

bitflags::bitflags! {
    /// A set of repository components selected for synchronization.
    #[derive(Debug, Clone, Copy, Eq, PartialEq)]
    pub struct Components: u8 {
        /// Loose objects.
        const LOOSE_OBJECT = 1 << 0;
        /// Packfiles.
        const PACK = 1 << 1;
        /// Pack indexes and bitmaps.
        const PACK_METADATA = 1 << 2;
        /// The commit graph.
        const COMMIT_GRAPH = 1 << 3;
        /// The index.
        const INDEX = 1 << 4;
        /// References.
        const REFERENCE = 1 << 5;
        /// Configuration files, a Gitoxide extension.
        const CONFIG = 1 << 6;
        /// Loose objects and packs.
        const OBJECTS = Self::LOOSE_OBJECT.bits() | Self::PACK.bits();
        /// Pack metadata and the commit graph.
        const DERIVED_METADATA = Self::PACK_METADATA.bits() | Self::COMMIT_GRAPH.bits();
        /// Objects and references.
        const COMMITTED = Self::OBJECTS.bits() | Self::REFERENCE.bits();
        /// Committed data and the index.
        const ADDED = Self::COMMITTED.bits() | Self::INDEX.bits();
    }
}

impl config::tree::core::FsyncMethod {
    /// Parse the `value` of `core.fsyncMethod` as a filesystem synchronization method.
    pub fn try_into_method(&'static self, value: impl gix_utils::AsBStr) -> Result<gix_fs::FsyncMethod> {
        let value = value.as_bstr();
        Ok(match value.as_bytes() {
            b"fsync" => gix_fs::FsyncMethod::Fsync,
            b"writeout-only" => gix_fs::FsyncMethod::WriteoutOnly,
            b"batch" => gix_fs::FsyncMethod::Batch,
            _ => bail!(config::key::error_with_value(self, "Unknown fsync method", value)),
        })
    }
}

impl Default for Components {
    /// Match Git's platform defaults. Windows also syncs loose objects.
    fn default() -> Self {
        let mut components = Self::PACK | Self::DERIVED_METADATA;
        components.set(Self::LOOSE_OBJECT, cfg!(windows));
        components
    }
}

impl config::tree::core::Fsync {
    /// Parse the comma-separated `value` of `core.fsync`, rejecting unknown components.
    /// Git component names accept prefixes, but the `config` extension must be spelled out.
    /// A leading `+` extends the previous selection, which for a single `value` is the platform default.
    /// A final `none` clears the starting set. Remove components prefixed with `-` before applying additions.
    pub fn try_into_components(&'static self, value: impl gix_utils::AsBStr) -> Result<Components> {
        self.parse_components([Some(value)], false)
    }

    fn parse_components(
        &'static self,
        values: impl IntoIterator<Item = Option<impl gix_utils::AsBStr>>,
        lenient: bool,
    ) -> Result<Components> {
        let mut components = Components::default();
        for value in values {
            match value {
                Some(value) => components = self.apply_value(value.as_bstr(), components, lenient)?,
                None if lenient => gix_trace::warn!("Ignoring bare core.fsync key"),
                None => bail!(config::key::error(self, "Expected a value for core.fsync")),
            }
        }
        Ok(components)
    }

    fn apply_value(&'static self, value: &BStr, previous: Components, lenient: bool) -> Result<Components> {
        const NAMES: &[(&[u8], Components)] = &[
            (b"loose-object", Components::LOOSE_OBJECT),
            (b"pack", Components::PACK),
            (b"pack-metadata", Components::PACK_METADATA),
            (b"commit-graph", Components::COMMIT_GRAPH),
            (b"index", Components::INDEX),
            (b"reference", Components::REFERENCE),
            (b"objects", Components::OBJECTS),
            (b"derived-metadata", Components::DERIVED_METADATA),
            (b"committed", Components::COMMITTED),
            (b"added", Components::ADDED),
            (b"all", Components::all()),
        ];
        let is_space = |c| matches!(c, ' ' | '\t' | '\n' | '\r');
        let list = value.trim_start_with(is_space);
        let (mut current, list) = match list.strip_prefix(b"+") {
            Some(rest) => (previous, rest),
            None => (Components::default(), list),
        };
        let mut added = Components::empty();
        let mut removed = Components::empty();
        let mut tokens = list.split_str(",").peekable();
        while let Some(token) = tokens.next() {
            let token = token.trim_start_with(is_space);
            if token.is_empty() {
                continue;
            }
            if token == b"none" && tokens.peek().is_none() {
                current = Components::empty();
                break;
            }
            let (name, components) = match token.strip_prefix(b"-") {
                Some(name) => (name, &mut removed),
                None => (token, &mut added),
            };
            if name == b"config" {
                *components |= Components::CONFIG;
                continue;
            }
            let matches = NAMES
                .iter()
                .filter(|(candidate, _)| !name.is_empty() && candidate.starts_with(name))
                .fold(Components::empty(), |found, (_, component)| found | *component);
            if matches.is_empty() {
                if !lenient {
                    bail!(config::key::error_with_value(self, "Unknown fsync component", value));
                }
                gix_trace::warn!("Ignoring unknown core.fsync component {:?}", BStr::new(token));
                if name.is_empty() {
                    break;
                }
            }
            *components |= matches;
        }
        Ok((current - removed) | added)
    }
}

/// Select a method for syncing configuration files from resolved `config` using sections accepted by `filter`.
/// In `lenient` mode, ignore invalid values and keep the earlier choices.
pub(crate) fn config_file_method(
    config: &gix_config::File,
    lenient: bool,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<Option<gix_fs::FsyncMethod>> {
    let values = config.strings_implicit_filter(Core::FSYNC, filter);
    let components = Core::FSYNC.parse_components(values.into_iter().flatten(), lenient)?;
    if !components.contains(Components::CONFIG) {
        return Ok(None);
    }

    method(config, lenient, filter).map(Some)
}

/// Resolve `core.fsyncMethod` from sections of `config` accepted by `filter`, defaulting to the platform method.
/// In `lenient` mode, skip invalid overrides so the last valid assignment still applies, as in Git.
pub(crate) fn method(
    config: &gix_config::File,
    lenient: bool,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<gix_fs::FsyncMethod> {
    let methods = config.strings_implicit_filter(Core::FSYNC_METHOD, filter);
    for value in methods.into_iter().flatten().rev() {
        let method = value
            .ok_or_raise(|| config::key::error(&Core::FSYNC_METHOD, "Expected a value for core.fsyncMethod"))
            .and_then(|value| Core::FSYNC_METHOD.try_into_method(value));
        match method {
            Ok(method) => return Ok(method),
            Err(_err) if lenient => gix_trace::warn!("Ignoring {_err:#?}"),
            Err(err) => return Err(err),
        }
    }
    Ok(gix_fs::FsyncMethod::default())
}

#[cfg(test)]
mod tests {
    use super::{Components, Core};

    #[test]
    fn invalid_fsync_method_override() -> gix_testtools::TestResult {
        let config = gix_config::File::try_from(
            "[core]
                fsyncMethod = fsync
                fsyncMethod = batch
                fsyncMethod = invalid",
        )?;
        assert_eq!(
            super::method(&config, true, |_| true)?,
            gix_fs::FsyncMethod::Batch,
            "lenient lookup keeps the last valid assignment"
        );
        assert!(
            super::method(&config, false, |_| true).is_err(),
            "strict lookup rejects the invalid override"
        );
        Ok(())
    }

    #[test]
    fn repeated_fsync_values_replace_the_selection_unless_prefixed_with_plus() -> gix_testtools::TestResult {
        let defaults = Components::default();
        for (first, second, expected) in [
            ("all", "pack", defaults),
            ("config,none", "index", defaults | Components::INDEX),
            ("config,none", "-config,index", defaults | Components::INDEX),
            (
                "config,none",
                "+index,reference",
                Components::CONFIG | Components::INDEX | Components::REFERENCE,
            ),
            ("none", "+config", Components::CONFIG),
            ("config,none", "+-co", Components::CONFIG),
            ("config,none", "+-config,index", Components::INDEX),
            ("all", "+index,none", Components::INDEX),
            ("all", "none", Components::empty()),
            ("all", "", defaults),
        ] {
            let values = [Some(first), Some(second)];
            assert_eq!(
                Core::FSYNC.parse_components(values, false)?,
                expected,
                "apply {second:?} after {first:?}"
            );
        }
        Ok(())
    }
}
