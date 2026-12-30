use std::ffi::OsString;

use crate::error::{bail, validation};
use gix_parallel::OwnShared;

use crate::{
    Repository, Result,
    bstr::{BString, ByteSlice},
    config::{CommitAutoRollback, Snapshot, SnapshotMut},
};

/// Access configuration values, frozen in time, using a `key` which is a `.` separated string of up to
/// three tokens, namely `section_name.[subsection_name.]value_name`, like `core.bare` or `remote.origin.url`.
///
/// Note that single-value methods always return the last value found, which is the one set most recently in the
/// hierarchy of configuration files, aka 'last one wins'.
impl<'repo> Snapshot<'repo> {
    /// Return the boolean at `key`, or `None` if there is no such value or if the value can't be interpreted as
    /// boolean.
    ///
    /// For a non-degenerating version, use [`try_boolean(…)`][Self::try_boolean()].
    ///
    /// Note that this method takes the most recent value at `key` even if it is from a file with reduced trust.
    pub fn boolean(&self, key: impl gix_config::AsKey) -> Option<bool> {
        self.try_boolean(key).ok().flatten()
    }

    /// Like [`boolean()`][Self::boolean()], but it will report an error if the value couldn't be interpreted as boolean.
    pub fn try_boolean(&self, key: impl gix_config::AsKey) -> Result<Option<bool>> {
        self.repo.config.resolved.boolean(key)
    }

    /// Return the resolved integer at `key`, or `None` if there is no such value or if the value can't be interpreted as
    /// integer or exceeded the value range.
    ///
    /// For a non-degenerating version, use [`try_integer(…)`][Self::try_integer()].
    ///
    /// Note that this method takes the most recent value at `key` even if it is from a file with reduced trust.
    pub fn integer(&self, key: impl gix_config::AsKey) -> Option<i64> {
        self.try_integer(key).ok().flatten()
    }

    /// Like [`integer()`][Self::integer()], but it will report an error if the value couldn't be interpreted as boolean.
    pub fn try_integer(&self, key: impl gix_config::AsKey) -> Result<Option<i64>> {
        self.repo.config.resolved.integer(key)
    }

    /// Return the string at `key`, or `None` if there is no such value.
    ///
    /// To include values without an `=` separator, use [`string_implicit()`](Self::string_implicit()).
    /// Note that this method takes the most recent value at `key` even if it is from a file with reduced trust.
    pub fn string(&self, key: impl gix_config::AsKey) -> Option<BString> {
        self.repo.config.resolved.string(key)
    }

    /// Return the last string at `key`, including implicit values without an `=` separator.
    ///
    /// Returns `None` if the key is absent or invalid, `Some(None)` if the last occurrence is implicit,
    /// and `Some(Some(value))` if it is explicit, including an empty string.
    /// As with [`string()`](Self::string()), values from files with reduced trust are included.
    /// Use [`string_implicit_filter()`](Self::string_implicit_filter()) to select sections by metadata.
    pub fn string_implicit(&self, key: impl gix_config::AsKey) -> Option<Option<BString>> {
        self.repo.config.resolved.string_implicit(key)
    }

    /// Like [`string_implicit()`](Self::string_implicit()), using only sections that pass `filter`.
    pub fn string_implicit_filter(
        &self,
        key: impl gix_config::AsKey,
        filter: impl gix_config::file::SectionFilter,
    ) -> Option<Option<BString>> {
        self.repo.config.resolved.string_implicit_filter(key, filter)
    }

    /// Return all strings at `key` in order of occurrence, including implicit values without an `=` separator.
    ///
    /// Returns `None` if the key is absent or invalid. In the returned vector, `None` represents an
    /// implicit value, and `Some(value)` an explicit value, including an empty string.
    /// As with [`string()`](Self::string()), values from files with reduced trust are included.
    /// Use [`strings_implicit_filter()`](Self::strings_implicit_filter()) to select sections by metadata.
    pub fn strings_implicit(&self, key: impl gix_config::AsKey) -> Option<Vec<Option<BString>>> {
        self.repo.config.resolved.strings_implicit(key)
    }

    /// Like [`strings_implicit()`](Self::strings_implicit()), using only sections that pass `filter`.
    pub fn strings_implicit_filter(
        &self,
        key: impl gix_config::AsKey,
        filter: impl gix_config::file::SectionFilter,
    ) -> Option<Vec<Option<BString>>> {
        self.repo.config.resolved.strings_implicit_filter(key, filter)
    }

    /// Return the interpolated path at `key` from trusted configuration, or `None` if unset, untrusted,
    /// or empty in lenient mode. Interpolation errors are reported here, but no file is probed.
    ///
    /// Even a missing `:(optional)` path is returned. Resolve it with [`crate::config::TrustedPath::to_absolute_path()`]
    /// or [`crate::config::TrustedPath::to_absolute_path_with_bases()`] to check it in the appropriate directory.
    /// For direct access without either step, see [`crate::config::TrustedPath::as_path()`].
    pub fn trusted_path(&self, key: impl gix_config::AsKey) -> Result<Option<crate::config::TrustedPath<'repo>>> {
        let config = &self.repo.config;
        let Some((value, is_optional)) = crate::config::cache::access::trusted_path(
            &config.resolved,
            key,
            config.filter_config_section,
            config.lenient_config,
            config.environment,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(crate::config::TrustedPath {
            value,
            is_optional,
            current_dir: self.repo.current_dir(),
        }))
    }

    /// Return the trusted string at `key` for launching using [command::prepare()](gix_command::prepare()),
    /// or `Ok(None)` if there is no such value or if no value was found in a trusted file.
    /// Return an error if the selected value cannot be represented as a native program name.
    pub fn trusted_program(&self, key: impl gix_config::AsKey) -> Result<Option<OsString>> {
        let value = self
            .repo
            .config
            .resolved
            .string_filter(key, self.repo.config.filter_config_section);
        value
            .map(|value| Ok(gix_path::from_bstr(value)?.into_owned().into_os_string()))
            .transpose()
    }
}

/// Utilities and additional access
impl<'repo> Snapshot<'repo> {
    /// Return the owning repository.
    pub fn repo(&self) -> &'repo Repository {
        self.repo
    }

    /// Returns the underlying configuration implementation for a complete API, despite being a little less convenient.
    ///
    /// It's expected that more functionality will move up depending on demand.
    pub fn plumbing(&self) -> &gix_config::File {
        &self.repo.config.resolved
    }
}

/// Utilities
impl<'repo> SnapshotMut<'repo> {
    /// Append configuration values of the form `core.abbrev=5` or `remote.origin.url = foo` or `core.bool-implicit-true`
    /// to the end of the repository configuration, with each section marked with the given `source`.
    ///
    /// Note that doing so applies the configuration at the very end, so it will always override what came before it
    /// even though the `source` is of lower priority as what's there.
    pub fn append_config(
        &mut self,
        values: impl IntoIterator<Item = impl gix_utils::AsBStr>,
        source: gix_config::Source,
    ) -> Result<&mut Self> {
        crate::config::overrides::append(&mut self.config, values, source, |v| Some(format!("-c {v}").into()))?;
        Ok(self)
    }
    /// Apply all changes made to this instance.
    ///
    /// Note that this would also happen once this instance is dropped, but using this method may be more intuitive and won't squelch errors
    /// in case the new configuration is partially invalid.
    pub fn commit(mut self) -> Result<&'repo mut crate::Repository> {
        let repo = self.repo.take().expect("always present here");
        self.commit_inner(repo)
    }

    /// Set the value at `key` to `new_value`, possibly creating the section if it doesn't exist yet, or overriding the most recent existing
    /// value, which will be returned.
    pub fn set_value(
        &mut self,
        key: &'static dyn crate::config::tree::Key,
        new_value: impl gix_utils::AsBStr,
    ) -> Result<Option<BString>> {
        if let Some(crate::config::tree::SubSectionRequirement::Parameter(_)) = key.subsection_requirement() {
            bail!(validation("The key needs a subsection parameter to be valid."));
        }
        let value = new_value.as_bstr();
        key.validate(value)?;
        let section = key.section();
        let current = match section.parent() {
            Some(parent) => self
                .config
                .set_raw_value_by(parent.name(), section.name(), key.name(), value)?,
            None => self.config.set_raw_value_by(section.name(), None, key.name(), value)?,
        };
        Ok(current)
    }

    /// Set the value at `key` to `new_value` in the given `subsection`, possibly creating the section and sub-section if it doesn't exist yet,
    /// or overriding the most recent existing value, which will be returned.
    pub fn set_subsection_value(
        &mut self,
        key: &'static dyn crate::config::tree::Key,
        subsection: impl gix_utils::AsBStr,
        new_value: impl gix_utils::AsBStr,
    ) -> Result<Option<BString>> {
        if let Some(crate::config::tree::SubSectionRequirement::Never) = key.subsection_requirement() {
            bail!(validation("The key must not be used with a subsection"));
        }
        let value = new_value.as_bstr();
        key.validate(value)?;

        let name = key
            .full_name(Some(subsection.as_bstr()))
            .expect("we know it needs a subsection");
        let key = gix_config::KeyRef::parse_unvalidated((**name).as_bstr())
            .expect("statically known keys can always be parsed");
        let current = self
            .config
            .set_raw_value_by(key.section_name, key.subsection_name, key.value_name, value)?;
        Ok(current)
    }

    pub(crate) fn commit_inner(&mut self, repo: &'repo mut crate::Repository) -> Result<&'repo mut crate::Repository> {
        repo.reread_values_and_clear_caches_replacing_config(std::mem::take(&mut self.config).into())?;
        Ok(repo)
    }

    /// Create a structure the temporarily commits the changes, but rolls them back when dropped.
    pub fn commit_auto_rollback(mut self) -> Result<CommitAutoRollback<'repo>> {
        let repo = self.repo.take().expect("this only runs once on consumption");
        let prev_config = OwnShared::clone(&repo.config.resolved);

        Ok(CommitAutoRollback {
            repo: self.commit_inner(repo)?.into(),
            prev_config,
        })
    }

    /// Don't apply any of the changes after consuming this instance, effectively forgetting them, returning the changed configuration.
    pub fn forget(mut self) -> gix_config::File {
        self.repo.take();
        std::mem::take(&mut self.config)
    }
}

/// Utilities
impl<'repo> CommitAutoRollback<'repo> {
    /// Rollback the changes previously applied and all values before the change.
    pub fn rollback(mut self) -> Result<&'repo mut crate::Repository> {
        let repo = self.repo.take().expect("still present, consumed only once");
        self.rollback_inner(repo)
    }

    pub(crate) fn rollback_inner(
        &mut self,
        repo: &'repo mut crate::Repository,
    ) -> Result<&'repo mut crate::Repository> {
        repo.reread_values_and_clear_caches_replacing_config(OwnShared::clone(&self.prev_config))?;
        Ok(repo)
    }
}
