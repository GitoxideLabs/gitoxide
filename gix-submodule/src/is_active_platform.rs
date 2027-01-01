use bstr::BStr;
use gix_error::Result;

use crate::{File, IsActivePlatform};

impl IsActivePlatform {
    /// Returns `true` if the submodule named `name` is active or `false` otherwise.
    /// `modules` is the originating [modules file](crate::File), used to look up the path configured for `name`.
    /// `config` is the configuration that was passed to `modules`.
    /// `attributes(relative_path, case, is_dir, outcome)` provides a way to resolve the attributes mentioned
    /// in `submodule.active` pathspecs that are evaluated in the platforms git configuration.
    ///
    /// A submodule's active state is determined in the following order
    ///
    /// * it's `submodule.<name>.active` is set in `config`
    /// * its path matches a `submodule.active` pathspec either positively or negatively via `:!<spec>`
    /// * it's active if it has any `url` set in `config`
    ///
    /// If `submodule.active` is set, submodules without a path are inactive, and invalid paths cause an error
    /// as described in [`File::try_path()`].
    pub fn is_active(
        &mut self,
        modules: &File,
        config: &gix_config::File,
        name: &BStr,
        attributes: &mut dyn FnMut(
            &BStr,
            gix_pathspec::attributes::glob::pattern::Case,
            bool,
            &mut gix_pathspec::attributes::search::Outcome,
        ) -> Result<()>,
    ) -> Result<bool> {
        if let Some(val) = config.boolean_by("submodule", Some(name), "active")? {
            return Ok(val);
        }
        if let Some(search) = self.search.as_mut() {
            let Some(path) = modules.try_path(name)? else {
                return Ok(false);
            };
            let matched = search.pattern_matching_relative_path(path.as_ref(), Some(true), attributes)?;
            return Ok(matched.is_some_and(|m| !m.is_excluded()));
        }
        Ok(config.string_by("submodule", Some(name), "url").is_some())
    }
}
