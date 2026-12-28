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
    /// A lone `best-effort` or `-best-effort` modifier applies to the platform default method.
    pub fn try_into_method(&'static self, value: impl gix_utils::AsBStr) -> Result<gix_fs::FsyncMethod> {
        let value = value.as_bstr();
        if let Some(best_effort) = best_effort_modifier(value) {
            return Ok(gix_fs::FsyncMethod::default().with_best_effort(best_effort));
        }
        Ok(match value.as_bytes() {
            b"fsync" => gix_fs::FsyncMethod::Fsync { best_effort: false },
            b"writeout-only" => gix_fs::FsyncMethod::WriteoutOnly { best_effort: false },
            b"batch" => gix_fs::FsyncMethod::Batch { best_effort: false },
            _ => bail!(config::key::error_with_value(self, "Unknown fsync method", value)),
        })
    }
}

fn best_effort_modifier(value: &BStr) -> Option<bool> {
    match value.as_bytes() {
        b"best-effort" => Some(true),
        b"-best-effort" => Some(false),
        _ => None,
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

/// The resolved policy for syncing file writes.
#[derive(Debug, Default, Clone, Copy)]
pub struct Settings {
    components: Components,
    method: gix_fs::FsyncMethod,
}

impl Settings {
    /// Resolve the policy from `config`, considering only sections accepted by `filter`.
    /// In `lenient` mode, ignore invalid values and keep the earlier choices.
    pub fn from_config(
        config: &gix_config::File,
        lenient: bool,
        filter: fn(&gix_config::file::Metadata) -> bool,
    ) -> Result<Self> {
        let components = components(config, lenient, filter)?;
        let method = if components.is_empty() {
            gix_fs::FsyncMethod::default()
        } else {
            method(config, lenient, filter)?
        };
        Ok(Self { components, method })
    }

    /// Return the method if any of `components` are selected by `core.fsync`.
    pub fn method_for(self, components: Components) -> Option<gix_fs::FsyncMethod> {
        self.components.intersects(components).then_some(self.method)
    }
}

fn components(
    config: &gix_config::File,
    lenient: bool,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<Components> {
    let values = config.strings_implicit_filter(Core::FSYNC, filter);
    Core::FSYNC.parse_components(values.into_iter().flatten(), lenient)
}

/// Select a method for syncing a standalone configuration file.
pub(crate) fn config_file_method(
    config: &gix_config::File,
    lenient: bool,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<Option<gix_fs::FsyncMethod>> {
    if !components(config, lenient, filter)?.contains(Components::CONFIG) {
        return Ok(None);
    }

    method(config, lenient, filter).map(Some)
}

/// Resolve `core.fsyncMethod` from sections of `config` accepted by `filter`, defaulting to the platform method.
/// The last assignment of a method and of a best-effort modifier apply independently.
/// In `lenient` mode, skip invalid method overrides.
fn method(
    config: &gix_config::File,
    lenient: bool,
    filter: fn(&gix_config::file::Metadata) -> bool,
) -> Result<gix_fs::FsyncMethod> {
    let methods = config.strings_implicit_filter(Core::FSYNC_METHOD, filter);
    let mut selected = None;
    let mut best_effort = None;
    for value in methods.into_iter().flatten().rev() {
        if let Some(enabled) = value.as_ref().and_then(|value| best_effort_modifier(value.as_bstr())) {
            best_effort.get_or_insert(enabled);
        } else if selected.is_none() {
            let method = value
                .ok_or_raise(|| config::key::error(&Core::FSYNC_METHOD, "Expected a value for core.fsyncMethod"))
                .and_then(|value| Core::FSYNC_METHOD.try_into_method(value));
            match method {
                Ok(method) => selected = Some(method),
                Err(_err) if lenient => gix_trace::warn!("Ignoring {_err:#?}"),
                Err(err) => return Err(err),
            }
        }
        if selected.is_some() && best_effort.is_some() {
            break;
        }
    }
    Ok(selected
        .unwrap_or_default()
        .with_best_effort(best_effort.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::{Components, Core};

    #[test]
    fn best_effort_is_an_independent_fsync_method_setting() -> gix_testtools::TestResult {
        use gix_fs::FsyncMethod;
        for (input, expected) in [
            (
                "[core]
                    fsyncMethod = batch
                    fsyncMethod = best-effort",
                FsyncMethod::Batch { best_effort: true },
            ),
            (
                "[core]
                    fsyncMethod = best-effort
                    fsyncMethod = fsync
                    fsyncMethod = -best-effort
                    fsyncMethod = writeout-only",
                FsyncMethod::WriteoutOnly { best_effort: false },
            ),
            (
                "[core]
                    fsyncMethod = best-effort
                    fsyncMethod = invalid
                    fsyncMethod = fsync",
                FsyncMethod::Fsync { best_effort: true },
            ),
            (
                "[core]
                    fsyncMethod = -best-effort
                    fsyncMethod = best-effort",
                FsyncMethod::default().with_best_effort(true),
            ),
        ] {
            let config = gix_config::File::try_from(input)?;
            assert_eq!(
                super::method(&config, false, |_| true)?,
                expected,
                "method and modifier resolve independently for {input:?}"
            );
        }
        Ok(())
    }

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
            gix_fs::FsyncMethod::Batch { best_effort: false },
            "lenient lookup keeps the last valid assignment"
        );
        assert!(
            super::Settings::from_config(&config, false, |_| true).is_err(),
            "strict lookup rejects the invalid override when a component is selected"
        );
        let mut config = config;
        config.set_raw_value(Core::FSYNC, "none")?;
        let fsync = super::Settings::from_config(&config, false, |_| true)?;
        assert_eq!(
            fsync.method_for(Components::all()),
            None,
            "an empty selection needs no method"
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
