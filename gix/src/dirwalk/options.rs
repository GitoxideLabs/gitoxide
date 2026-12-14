use gix_dir::walk::{EmissionMode, ForDeletionMode, IgnoredForDeletion};

use crate::dirwalk::Options;

/// Construction
impl Options {
    pub(crate) fn from_fs_caps(caps: gix_fs::Capabilities) -> Self {
        Self {
            precompose_unicode: caps.precompose_unicode,
            ignore_case: caps.ignore_case,
            recurse_repositories: false,
            emit_pruned: false,
            emit_ignored: None,
            for_deletion: None,
            ignored_for_deletion: Default::default(),
            emit_tracked: false,
            emit_untracked: Default::default(),
            emit_empty_directories: false,
            skip_ignored_directory_checks: false,
            classify_untracked_bare_repositories: false,
            emit_collapsed: false,
            empty_patterns_match_prefix: false,
            symlinks_to_directories_are_ignored_like_directories: false,
        }
    }
}

impl From<Options> for gix_dir::walk::Options<'static> {
    fn from(v: Options) -> Self {
        gix_dir::walk::Options {
            precompose_unicode: v.precompose_unicode,
            ignore_case: v.ignore_case,
            recurse_repositories: v.recurse_repositories,
            junctions: gix_fs::symlink::Junctions::Reject,
            emit_pruned: v.emit_pruned,
            emit_ignored: v.emit_ignored,
            for_deletion: v.for_deletion,
            preserve_pathspec_exclusions: false,
            ignored_for_deletion: v.ignored_for_deletion,
            emit_tracked: v.emit_tracked,
            emit_untracked: v.emit_untracked,
            emit_empty_directories: v.emit_empty_directories,
            skip_ignored_directory_checks: v.skip_ignored_directory_checks,
            classify_untracked_bare_repositories: v.classify_untracked_bare_repositories,
            emit_collapsed: v.emit_collapsed,
            symlinks_to_directories_are_ignored_like_directories: v
                .symlinks_to_directories_are_ignored_like_directories,
            worktree_relative_worktree_dirs: None,
            protected_paths: None,
        }
    }
}

/// Builders
impl Options {
    /// If `true`, default `false`, pathspecs and the directory walk itself will be setup to use the [prefix](crate::Repository::prefix)
    /// if patterns are empty, nil (`:`), or consist only of exclusions.
    ///
    /// This means that the directory walk will be limited to only what's inside the [repository prefix](crate::Repository::prefix).
    /// By default, the directory walk will see everything.
    pub fn empty_patterns_match_prefix(mut self, toggle: bool) -> Self {
        self.empty_patterns_match_prefix = toggle;
        self
    }

    /// If `toggle` is `true`, we will stop figuring out if any directory that is a candidate for recursion is also a nested repository,
    /// which saves time but leads to recurse into it. If `false`, nested repositories will not be traversed.
    pub fn recurse_repositories(mut self, toggle: bool) -> Self {
        self.recurse_repositories = toggle;
        self
    }

    /// If `toggle` is `true`, entries that are pruned and whose [Kind](gix_dir::entry::Kind) is known will be emitted.
    pub fn emit_pruned(mut self, toggle: bool) -> Self {
        self.emit_pruned = toggle;
        self
    }

    /// If `value` is `Some(mode)`, entries that are ignored will be emitted according to the given `mode`.
    /// If `None`, ignored entries will not be emitted at all.
    pub fn emit_ignored(mut self, value: Option<EmissionMode>) -> Self {
        self.emit_ignored = value;
        self
    }

    /// Set this when using entries as deletion candidates. In checked modes, directory summaries preserve
    /// unselected paths, repository boundaries, special files, and ignored contents that the caller will keep.
    ///
    /// Prefer [`crate::Repository::clean()`] for worktree cleanup. For a custom deletion walk,
    /// [`crate::Repository::dirwalk()`] supplies the paths needed to protect other checkouts of this
    /// repository nested within the current worktree.
    ///
    /// Directory-open and iteration errors abort deletion walks. Other walks skip unreadable directories and
    /// report incomplete listings through [`gix_dir::walk::Outcome::read_dir_errors`].
    pub fn for_deletion(mut self, value: Option<ForDeletionMode>) -> Self {
        self.for_deletion = value;
        self
    }

    /// Choose which ignored directories a deletion walk inspects before offering them for deletion,
    /// and which ignored entries it can combine with untracked entries into a directory candidate.
    /// Ignored entries must also be [enabled for emission](Self::emit_ignored).
    pub fn ignored_for_deletion(mut self, value: IgnoredForDeletion) -> Self {
        self.ignored_for_deletion = value;
        self
    }

    /// If `toggle` is `true`, we will also emit entries for tracked items. Otherwise these will remain 'hidden',
    /// even if a pathspec directly refers to it.
    pub fn emit_tracked(mut self, toggle: bool) -> Self {
        self.emit_tracked = toggle;
        self
    }

    /// Controls the way untracked files are emitted. By default, this is happening immediately and without any simplification.
    pub fn emit_untracked(mut self, mode: EmissionMode) -> Self {
        self.emit_untracked = mode;
        self
    }

    /// If `toggle` is `true`, also emit directories marked [`EmptyDirectory`](gix_dir::entry::Property::EmptyDirectory).
    /// In non-deletion walks, this includes collapsed untracked directories whose only untracked
    /// contents are empty directories. Those trees can also contain ignored files or directories.
    /// With ignored output set to collapse in a non-deletion walk, `false` also checks ignored
    /// subtrees for contents and suppresses summaries of empty trees.
    /// See [`Self::skip_ignored_directory_checks()`] for the faster reporting mode.
    /// Ignored repositories count as single entries when [`Self::recurse_repositories()`] is disabled.
    pub fn emit_empty_directories(mut self, toggle: bool) -> Self {
        self.emit_empty_directories = toggle;
        self
    }

    /// Assume skipped ignored directories contain entries when ignored output is collapsed and
    /// empty directories are hidden. This avoids opening those directories for a content check,
    /// and empty ignored trees can appear in the result. Defaults to `false`.
    /// Pathspec-driven traversal and the rules for deletion walks still apply.
    ///
    /// If `d/` contains only an empty `d/empty/` and an ignored `d/cache/` with an empty `leaf/`,
    /// a walk with both modes set to collapse and no pathspec suppresses the summary for `d/` by
    /// default. Setting `toggle` to `true` can report `d/` as ignored. This saves a scan of `cache/`,
    /// which would need to visit its entire subtree to establish that it is empty. A `d` pathspec
    /// can still make the walk enter `cache/`.
    pub fn skip_ignored_directory_checks(mut self, toggle: bool) -> Self {
        self.skip_ignored_directory_checks = toggle;
        self
    }

    /// Find bare repositories in untracked directories during ordinary walks. Deletion walks do this automatically.
    pub fn classify_untracked_bare_repositories(mut self, toggle: bool) -> Self {
        self.classify_untracked_bare_repositories = toggle;
        self
    }

    /// If `toggle` is `true`, also emit entries represented by a collapsed directory summary,
    /// subject to the other emission filters. Defaults to `false`.
    ///
    /// To keep only collapsed entries whose status differs from the directory summary, skip entries
    /// whose `collapsed_directory_status` is `Some(entry.status)`.
    ///
    /// When [`Self::emit_empty_directories()`] is set to `false` and suppresses an empty untracked
    /// directory summary, ignored entries requested via [`Self::emit_ignored()`] are emitted as
    /// standalone entries with `collapsed_directory_status` set to `None`.
    pub fn emit_collapsed(mut self, toggle: bool) -> Self {
        self.emit_collapsed = toggle;
        self
    }

    /// This is a `libgit2` compatibility flag, and if enabled, symlinks that point to directories will be considered a directory
    /// when checking for exclusion.
    ///
    /// This is relevant if `src2` points to `src`, and is excluded with `src2/`. If `false`, `src2` will not be excluded,
    /// if `true` it will be excluded as the symlink is considered a directory.
    ///
    /// In other words, for Git compatibility this flag should be `false`, the default, for `git2` compatibility it should be `true`.
    pub fn symlinks_to_directories_are_ignored_like_directories(mut self, toggle: bool) -> Self {
        self.symlinks_to_directories_are_ignored_like_directories = toggle;
        self
    }
}

/// Setters
impl Options {
    /// Like [`empty_patterns_match_prefix()`](Self::empty_patterns_match_prefix), but only requires a mutably borrowed instance.
    pub fn set_empty_patterns_match_prefix(&mut self, toggle: bool) -> &mut Self {
        self.empty_patterns_match_prefix = toggle;
        self
    }

    /// Like [`recurse_repositories()`](Self::recurse_repositories), but only requires a mutably borrowed instance.
    pub fn set_recurse_repositories(&mut self, toggle: bool) -> &mut Self {
        self.recurse_repositories = toggle;
        self
    }

    /// Like [`emit_pruned()`](Self::emit_pruned), but only requires a mutably borrowed instance.
    pub fn set_emit_pruned(&mut self, toggle: bool) -> &mut Self {
        self.emit_pruned = toggle;
        self
    }

    /// Like [`emit_ignored()`](Self::emit_ignored), but only requires a mutably borrowed instance.
    pub fn set_emit_ignored(&mut self, value: Option<EmissionMode>) -> &mut Self {
        self.emit_ignored = value;
        self
    }

    /// Like [`for_deletion()`](Self::for_deletion), but only requires a mutably borrowed instance.
    pub fn set_for_deletion(&mut self, value: Option<ForDeletionMode>) -> &mut Self {
        self.for_deletion = value;
        self
    }

    /// Like [`emit_tracked()`](Self::emit_tracked), but only requires a mutably borrowed instance.
    pub fn set_emit_tracked(&mut self, toggle: bool) -> &mut Self {
        self.emit_tracked = toggle;
        self
    }

    /// Like [`emit_untracked()`](Self::emit_untracked), but only requires a mutably borrowed instance.
    pub fn set_emit_untracked(&mut self, mode: EmissionMode) -> &mut Self {
        self.emit_untracked = mode;
        self
    }

    /// Like [`emit_empty_directories()`](Self::emit_empty_directories), but only requires a mutably borrowed instance.
    pub fn set_emit_empty_directories(&mut self, toggle: bool) -> &mut Self {
        self.emit_empty_directories = toggle;
        self
    }

    /// Like [`skip_ignored_directory_checks()`](Self::skip_ignored_directory_checks), but mutates this instance.
    pub fn set_skip_ignored_directory_checks(&mut self, toggle: bool) -> &mut Self {
        self.skip_ignored_directory_checks = toggle;
        self
    }

    /// Like [`classify_untracked_bare_repositories()`](Self::classify_untracked_bare_repositories), but only requires a mutably borrowed instance.
    pub fn set_classify_untracked_bare_repositories(&mut self, toggle: bool) -> &mut Self {
        self.classify_untracked_bare_repositories = toggle;
        self
    }

    /// Like [`emit_collapsed()`](Self::emit_collapsed), but only requires a mutably borrowed instance.
    pub fn set_emit_collapsed(&mut self, toggle: bool) -> &mut Self {
        self.emit_collapsed = toggle;
        self
    }

    /// Like [`symlinks_to_directories_are_ignored_like_directories()`](Self::symlinks_to_directories_are_ignored_like_directories),
    /// but only requires a mutably borrowed instance.
    pub fn set_symlinks_to_directories_are_ignored_like_directories(&mut self, toggle: bool) -> &mut Self {
        self.symlinks_to_directories_are_ignored_like_directories = toggle;
        self
    }
}
