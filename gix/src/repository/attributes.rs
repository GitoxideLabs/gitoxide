//! exclude information

use crate::{AttributeStack, Repository, Result};

impl Repository {
    /// Return selected global attribute file paths in increasing precedence order: Git installation, system,
    /// then `core.attributesFile` or the default user attribute file.
    ///
    /// Selection respects repository permissions and configuration path interpolation. Selected paths are included
    /// even if the files do not exist. Per-directory `.gitattributes` and `$GIT_COMMON_DIR/info/attributes` are excluded;
    /// obtain the latter by joining `info/attributes` to [`common_dir()`][Self::common_dir].
    /// Relative paths, including the fallback from a relative `$XDG_CONFIG_HOME`, are resolved against the worktree root
    /// if there is one, or against the [current directory][Self::current_dir()] otherwise.
    #[cfg(feature = "attributes")]
    pub fn attribute_global_paths(&self) -> Result<Vec<std::path::PathBuf>> {
        let base = self.pattern_file_base();
        Ok(self
            .config
            .attribute_global_paths(self.options.permissions.attributes, base, &mut |_| {})?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Configure a file-system cache for accessing git attributes *and* excludes on a per-path basis.
    ///
    /// Use `attribute_source` to specify where to read attributes from. Also note that exclude information will
    /// always try to read `.gitignore` files from disk before trying to read it from the `index`,
    /// configurable via `ignore_source`.
    ///
    /// Note that no worktree is required for this to work, even though access to in-tree `.gitattributes` and `.gitignore` files
    /// would require a non-empty `index` that represents a git tree.
    ///
    /// This takes into consideration all the usual repository configuration, namely:
    ///
    /// * `$XDG_CONFIG_HOME/…/ignore|attributes` if `core.excludesFile|attributesFile` is *not* set, otherwise use the configured file.
    ///   Like Git, a relative configured path is resolved against the worktree root, or the current directory in bare repositories.
    /// * `$GIT_COMMON_DIR/info/exclude|attributes` if present.
    #[cfg(feature = "attributes")]
    pub fn attributes(
        &self,
        index: &gix_index::State,
        attributes_source: gix_worktree::stack::state::attributes::Source,
        ignore_source: gix_worktree::stack::state::ignore::Source,
        exclude_overrides: Option<gix_ignore::Search>,
    ) -> Result<AttributeStack<'_>> {
        let case = if self.config.ignore_case {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };
        let (attributes, mut buf) = self.config.assemble_attribute_globals(
            self.common_dir(),
            self.pattern_file_base(),
            attributes_source,
            self.options.permissions.attributes,
        )?;
        let ignore = self.config.assemble_exclude_globals(
            self.common_dir(),
            self.pattern_file_base(),
            exclude_overrides,
            ignore_source,
            &mut buf,
        )?;
        let state = gix_worktree::stack::State::AttributesAndIgnoreStack { attributes, ignore };
        let attribute_list = state.id_mappings_from_index(index, index.path_backing(), case);
        Ok(self.pattern_stack(gix_worktree::Stack::new(
            self.pattern_stack_root(),
            state,
            case,
            buf,
            attribute_list,
        )))
    }

    /// Like [attributes()][Self::attributes()], but without access to exclude/ignore information.
    #[cfg(feature = "attributes")]
    pub fn attributes_only(
        &self,
        index: &gix_index::State,
        attributes_source: gix_worktree::stack::state::attributes::Source,
    ) -> Result<AttributeStack<'_>> {
        self.attributes_only_with_base(index, attributes_source, None, self.pattern_file_base())
    }

    /// Like [`attributes_only()`](Self::attributes_only()), with an explicit root for attribute-file lookups.
    ///
    /// This supports virtual or alternate worktrees, including a working directory associated with a bare
    /// object repository. Repository configuration and `info/attributes` still come from this repository;
    /// per-directory attribute files are read below `worktree_root` according to `attributes_source`.
    /// This does not change the repository's own worktree or the supplied index mappings.
    /// Use `index` to resolve tracked attribute files when the source requires it.
    #[cfg(feature = "attributes")]
    pub fn attributes_only_with_root(
        &self,
        index: &gix_index::State,
        attributes_source: gix_worktree::stack::state::attributes::Source,
        worktree_root: impl Into<std::path::PathBuf>,
    ) -> Result<AttributeStack<'_>> {
        self.attributes_only_with_base(
            index,
            attributes_source,
            Some(worktree_root.into()),
            self.pattern_file_base(),
        )
    }

    #[cfg(feature = "attributes")]
    pub(crate) fn attributes_only_with_base(
        &self,
        index: &gix_index::State,
        attributes_source: gix_worktree::stack::state::attributes::Source,
        worktree_root: Option<std::path::PathBuf>,
        base_dir: &std::path::Path,
    ) -> Result<AttributeStack<'_>> {
        let case = if self.config.ignore_case {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };
        let (attributes, buf) = self.config.assemble_attribute_globals(
            self.common_dir(),
            base_dir,
            attributes_source,
            self.options.permissions.attributes,
        )?;
        let state = gix_worktree::stack::State::AttributesStack(attributes);
        let attribute_list = state.id_mappings_from_index(index, index.path_backing(), case);
        let stack = |root| gix_worktree::Stack::new(root, state, case, buf, attribute_list);
        Ok(match worktree_root {
            Some(root) => AttributeStack::new(stack(root), self),
            None => self.pattern_stack(stack(self.pattern_stack_root().to_owned())),
        })
    }

    /// Configure a file-system cache checking if files below the repository are excluded, reading `.gitignore` files from
    /// the specified `source`.
    ///
    /// Note that no worktree is required for this to work, even though access to in-tree `.gitignore` files would require
    /// a non-empty `index` that represents a tree with `.gitignore` files.
    ///
    /// This takes into consideration all the usual repository configuration, namely:
    ///
    /// * `$XDG_CONFIG_HOME/…/ignore` if `core.excludesFile` is *not* set, otherwise use the configured file.
    ///   Like Git, a relative configured path is resolved against the worktree root, or the current directory in bare repositories.
    /// * `$GIT_COMMON_DIR/info/exclude` if present.
    ///
    /// When only excludes are desired, this is the most efficient way to obtain them. Otherwise use
    /// [`Repository::attributes()`] for accessing both attributes and excludes.
    #[doc(alias = "is_path_ignored", alias = "git2")]
    #[cfg(feature = "excludes")]
    pub fn excludes(
        &self,
        index: &gix_index::State,
        overrides: Option<gix_ignore::Search>,
        source: gix_worktree::stack::state::ignore::Source,
    ) -> Result<AttributeStack<'_>> {
        Ok(self.pattern_stack(self.exclude_stack(self.pattern_stack_root(), index, overrides, source)?))
    }

    fn pattern_stack_root(&self) -> &std::path::Path {
        // Bare repositories use a virtual worktree for these read-only queries.
        self.workdir().unwrap_or_else(|| self.git_dir())
    }

    fn pattern_stack(&self, stack: gix_worktree::Stack) -> AttributeStack<'_> {
        let source_root = self.workdir_original().unwrap_or_else(|| self.git_dir_original());
        AttributeStack::new(stack.with_pattern_source_root(source_root), self)
    }

    pub(crate) fn exclude_stack(
        &self,
        root: &std::path::Path,
        index: &gix_index::State,
        overrides: Option<gix_ignore::Search>,
        source: gix_worktree::stack::state::ignore::Source,
    ) -> Result<gix_worktree::Stack> {
        let case = if self.config.ignore_case {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };
        let mut buf = Vec::with_capacity(512);
        let ignore = self.config.assemble_exclude_globals(
            self.common_dir(),
            self.pattern_file_base(),
            overrides,
            source,
            &mut buf,
        )?;
        let state = gix_worktree::stack::State::IgnoreStack(ignore);
        let attribute_list = state.id_mappings_from_index(index, index.path_backing(), case);
        Ok(gix_worktree::Stack::new(root, state, case, buf, attribute_list))
    }

    /// Return the directory that relative global pattern files, like `core.excludesFile` and `core.attributesFile`,
    /// are resolved against.
    ///
    /// For worktree-oriented operations, use the worktree root if present, following Git's usual
    /// setup. Otherwise, use the [current directory][Self::current_dir()].
    pub(crate) fn pattern_file_base(&self) -> &std::path::Path {
        self.workdir().unwrap_or_else(|| self.current_dir())
    }
}
