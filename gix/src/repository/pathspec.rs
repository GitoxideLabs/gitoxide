use crate::error::{ResultExt, message};
use gix_pathspec::MagicSignature;

use crate::{AttributeStack, Pathspec, Repository, Result, bstr::BStr, config::cache::util::ApplyLeniencyDefault};

impl Repository {
    /// Create a new pathspec abstraction that allows to conduct searches using `patterns`.
    /// `index` and `attributes_source` are used to load attributes when `patterns` refer to them via `:(attr:…)` syntax.
    /// Call [`Pathspec::new()`] for direct control over attribute loading.
    #[doc(alias = "Pathspec", alias = "git2")]
    pub fn pathspec(
        &self,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        index: &gix_index::State,
        attributes_source: gix_worktree::stack::state::attributes::Source,
        options: crate::pathspec::Options,
    ) -> Result<Pathspec<'_>> {
        Pathspec::new(
            self,
            patterns,
            || {
                self.attributes_only(index, attributes_source)
                    .map(AttributeStack::detach)
            },
            options,
        )
    }

    /// Return default settings that are required when [parsing pathspecs](gix_pathspec::parse()) by hand.
    ///
    /// These are stemming from environment variables which have been converted to [config settings](crate::config::tree::gitoxide::Pathspec),
    /// which now serve as authority for configuration.
    pub fn pathspec_defaults(&self) -> Result<gix_pathspec::Defaults> {
        self.config.pathspec_defaults()
    }

    /// Similar to [Self::pathspec_defaults()], but will automatically configure the returned defaults to match case-insensitively if the underlying
    /// filesystem is also configured to be case-insensitive according to `core.ignoreCase`, and `inherit_ignore_case` is `true`.
    pub fn pathspec_defaults_inherit_ignore_case(&self, inherit_ignore_case: bool) -> Result<gix_pathspec::Defaults> {
        let mut defaults = self.config.pathspec_defaults()?;
        if inherit_ignore_case
            && self
                .config
                .fs_capabilities(None)
                .with_lenient_default(self.config.lenient_config)
                .or_raise(|| message("Filesystem configuration could not be obtained to learn about case sensitivity"))?
                .ignore_case
        {
            defaults.signature |= MagicSignature::ICASE;
        }
        Ok(defaults)
    }
}
