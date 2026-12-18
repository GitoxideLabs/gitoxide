//! Pathspec plumbing and abstractions
pub use gix_pathspec::*;

use crate::{AttributeStack, Pathspec, PathspecDetached, Repository, Result, bstr::BStr};
use gix_error::ResultExt;

/// Settings for creating a repository-backed [`Pathspec`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    /// Limit the implicit inclusion from empty, nil (`:`), and exclusion-only pathspecs to the
    /// [repository prefix](Repository::prefix). By default, implicit inclusion covers the whole repository,
    /// from the top.
    pub empty_patterns_match_prefix: bool,
    /// Also enable case-insensitive matching by default if `core.ignoreCase` is `true`.
    /// Leave this disabled (the default) when matching index or tree entries.
    /// Either way, explicit case-insensitive patterns and pathspec configuration are respected.
    pub inherit_ignore_case: bool,
}

/// Lifecycle
impl<'repo> Pathspec<'repo> {
    /// Parse `patterns` into a pathspec search attached to `repo`.
    /// `make_attributes` is called only if one of the patterns requires attribute matching, such as `:(attr:a)`.
    /// Use it to control where attributes are loaded from.
    ///
    /// ### Deviation
    ///
    /// Pathspecs can declare to be case-insensitive as part of their elements, which is a setting that is now respected for attribute
    /// queries as well.
    pub fn new(
        repo: &'repo Repository,
        patterns: impl IntoIterator<Item = impl AsRef<BStr>>,
        make_attributes: impl FnOnce() -> Result<gix_worktree::Stack>,
        options: Options,
    ) -> Result<Self> {
        let Options {
            empty_patterns_match_prefix,
            inherit_ignore_case,
        } = options;
        let defaults = repo.pathspec_defaults_inherit_ignore_case(inherit_ignore_case)?;
        let mut patterns = patterns
            .into_iter()
            .map(move |p| parse(p.as_ref(), defaults))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        patterns.retain(|pattern| !pattern.is_nil());
        let needs_cache = patterns.iter().any(|p| !p.attributes.is_empty());
        let prefix = if patterns.is_empty() && !empty_patterns_match_prefix {
            None
        } else {
            repo.prefix()?
        };
        // An exclusion-only search defaults to the whole worktree. Add the same prefix include
        // as for an empty pathspec: the empty directory pattern normalizes to the prefix,
        // so a command like `clean` run from a subdirectory stays scoped to it.
        if empty_patterns_match_prefix
            && prefix.is_some_and(|prefix| !prefix.as_os_str().is_empty())
            && patterns.iter().all(Pattern::is_excluded)
        {
            patterns.push(Pattern::from_literal(&[], MagicSignature::MUST_BE_DIR));
        }
        let search = Search::from_specs(
            patterns,
            prefix,
            &gix_path::realpath_opts(
                repo.workdir().unwrap_or_else(|| repo.git_dir()),
                repo.options.current_dir_or_empty(),
                gix_path::realpath::MAX_SYMLINKS,
            )?,
        )
        .or_raise(|| {
            gix_error::message(
                "Could not obtain the repository prefix as the relative path of the CWD as seen from the working tree",
            )
        })?;
        let cache = needs_cache.then(make_attributes).transpose()?;

        gix_trace::debug!(
            longest_prefix = ?search.longest_common_directory(),
            prefix_dir = ?search.prefix_directory(),
            patterns = ?search.patterns().map(gix_pathspec::Pattern::path).collect::<Vec<_>>()
        );

        Ok(Self {
            repo,
            search,
            stack: cache,
        })
    }
    /// Turn ourselves into the functional parts for direct usage.
    /// Note that the [`cache`](AttributeStack) is only set if one of the [`search` patterns](Search)
    /// is specifying attributes to match for.
    pub fn into_parts(self) -> (Search, Option<AttributeStack<'repo>>) {
        (
            self.search,
            self.stack.map(|stack| AttributeStack::new(stack, self.repo)),
        )
    }

    /// Turn ourselves into an implementation that works without a repository instance and that is rather minimal.
    pub fn detach(self) -> Result<PathspecDetached> {
        Ok(PathspecDetached {
            search: self.search,
            stack: self.stack,
            odb: self.repo.objects.clone().into_arc().or_error()?,
        })
    }
}

/// Access
impl<'repo> Pathspec<'repo> {
    /// Return the owning repository.
    pub fn repo(&self) -> &'repo Repository {
        self.repo
    }
    /// Return the attributes cache which is used when matching attributes in pathspecs, or `None` if none of the pathspecs require that.
    pub fn attributes(&self) -> Option<&gix_worktree::Stack> {
        self.stack.as_ref()
    }

    /// Return the search itself which can be used for matching paths or accessing the actual patterns that will be used.
    pub fn search(&self) -> &gix_pathspec::Search {
        &self.search
    }

    /// Return the first [`Match`](search::Match) of `relative_path`, or `None`.
    /// Note that the match might [be excluded](search::Match::is_excluded()).
    /// `is_dir` is true if `relative_path` is a directory.
    /// Returns an error if the attributes needed to evaluate a pathspec could not be loaded.
    #[doc(
        alias = "match_diff",
        alias = "match_tree",
        alias = "match_index",
        alias = "match_workdir",
        alias = "matches_path",
        alias = "git2"
    )]
    pub fn pattern_matching_relative_path<'a>(
        &mut self,
        relative_path: impl Into<&'a BStr>,
        is_dir: Option<bool>,
    ) -> Result<Option<gix_pathspec::search::Match<'_>>> {
        self.search.pattern_matching_relative_path(
            relative_path.into(),
            is_dir,
            &mut |relative_path, _, is_dir, out| {
                let stack = self.stack.as_mut().expect("initialized in advance");
                stack.collect_attributes(relative_path, is_dir, &self.repo.objects, out)
            },
        )
    }

    /// The simplified version of [`pattern_matching_relative_path()`](Self::pattern_matching_relative_path()) which returns
    /// `true` if `relative_path` is included in the set of positive pathspecs, while not being excluded.
    pub fn is_included<'a>(&mut self, relative_path: impl Into<&'a BStr>, is_dir: Option<bool>) -> Result<bool> {
        Ok(self
            .pattern_matching_relative_path(relative_path, is_dir)?
            .is_some_and(|m| !m.is_excluded()))
    }

    /// Return an iterator over all entries along with their path if the path matches the pathspec, or `None` if the pathspec is
    /// known to match no entry.
    /// Literal directory pathspecs can select gitlinks.
    /// An item can be an error if attributes for that entry could not be loaded.
    pub fn index_entries_with_paths<'s: 'repo, 'a: 'repo>(
        &'s mut self,
        index: &'a gix_index::State,
    ) -> Option<impl Iterator<Item = Result<(&'a BStr, &'a gix_index::Entry)>> + 'repo + 's> {
        index.prefixed_entries(self.search.common_prefix()).map(|entries| {
            entries.iter().filter_map(move |entry| {
                let path = entry.path(index);
                self.search
                    .pattern_matching_index_entry(path, entry.mode.is_submodule(), &mut |path, _, is_dir, out| {
                        let stack = self.stack.as_mut().expect("initialized in advance");
                        stack.collect_attributes(path, is_dir, &self.repo.objects, out)
                    })
                    .map(|matched| matched.is_some_and(|m| !m.is_excluded()).then_some((path, entry)))
                    .transpose()
            })
        })
    }
}

/// Access
impl PathspecDetached {
    /// Return the first [`Match`](search::Match) of `relative_path`, or `None`.
    /// Note that the match might [be excluded](search::Match::is_excluded()).
    /// `is_dir` is true if `relative_path` is a directory.
    /// Returns an error if the attributes needed to evaluate a pathspec could not be loaded.
    #[doc(
        alias = "match_diff",
        alias = "match_tree",
        alias = "match_index",
        alias = "match_workdir",
        alias = "matches_path",
        alias = "git2"
    )]
    pub fn pattern_matching_relative_path<'a>(
        &mut self,
        relative_path: impl Into<&'a BStr>,
        is_dir: Option<bool>,
    ) -> Result<Option<gix_pathspec::search::Match<'_>>> {
        self.search.pattern_matching_relative_path(
            relative_path.into(),
            is_dir,
            &mut |relative_path, _, is_dir, out| {
                let stack = self.stack.as_mut().expect("initialized in advance");
                stack.collect_attributes(relative_path, is_dir, &self.odb, out)
            },
        )
    }

    /// The simplified version of [`pattern_matching_relative_path()`](Self::pattern_matching_relative_path()) which returns
    /// `true` if `relative_path` is included in the set of positive pathspecs, while not being excluded.
    pub fn is_included<'a>(&mut self, relative_path: impl Into<&'a BStr>, is_dir: Option<bool>) -> Result<bool> {
        Ok(self
            .pattern_matching_relative_path(relative_path, is_dir)?
            .is_some_and(|m| !m.is_excluded()))
    }
}
