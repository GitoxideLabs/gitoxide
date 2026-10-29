use gix_blame::Start;

use gix_ref::bstr::BStr;

use crate::{Repository, Result, repository::blame_file};

impl Repository {
    /// Blame `file_path` starting from a commit or supplied contents, grouping consecutive
    /// lines introduced by the same commit into [`gix_blame::BlameEntry`] instances.
    ///
    /// With [`Start::Contents`], blame first compares `contents` with `file_path` at
    /// `first_suspect`. It compares the bytes you supply directly with the committed blob,
    /// so `contents` must be in the form Git would store, not necessarily the form on disk.
    /// For example, if Git normalizes CRLF to LF for this path, passing CRLF bytes directly
    /// can make unchanged lines appear modified.
    ///
    /// For details, see [`gix_blame::file()`].
    ///
    /// # Blaming an unsaved worktree buffer
    ///
    /// Use [`Self::filter_pipeline()`] and [`convert_to_git()`](crate::filter::Pipeline::convert_to_git())
    /// with the same repository-relative path you pass to blame. This applies the clean filters
    /// selected by `.gitattributes` and the repository configuration. Disable the CRLF
    /// round-trip check for this read-only conversion, as `git blame --contents` does.
    /// Skip this step for bytes already in Git form.
    ///
    /// ```no_run
    /// # fn example(repo: &gix::Repository, buffer: &[u8]) -> gix::Result<()> {
    /// use std::{io::Read, path::Path};
    /// use gix::{blame::Start, error::ResultExt, filter::plumbing::pipeline::CrlfRoundTripCheck};
    ///
    /// let path = "src/lib.rs";
    /// let (mut pipeline, index) = repo.filter_pipeline(None)?;
    /// pipeline.options_mut().crlf_roundtrip_check = CrlfRoundTripCheck::Skip;
    /// let mut contents = Vec::new();
    /// pipeline.convert_to_git(buffer, Path::new(path), &index)?
    ///     .read_to_end(&mut contents).or_error()?;
    ///
    /// let start = Start::Contents {
    ///     first_suspect: repo.head_id()?.detach(),
    ///     contents: contents.into(),
    /// };
    /// let outcome = repo.blame_file(path.into(), start, Default::default())?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn blame_file(
        &self,
        file_path: &BStr,
        start: Start<'_>,
        options: blame_file::Options,
    ) -> Result<gix_blame::Outcome> {
        self.blame_file_from(file_path, start, options)
    }

    /// Attribute lines in a commit or in supplied contents to their originating commits.
    ///
    /// [`Start::Contents`] can represent uncommitted worktree changes; its contents must already
    /// have passed through the configured worktree filters and, when enabled, textconv drivers.
    /// Newly introduced lines carry the null id.
    /// By default, revisions in `blame.ignoreRevsFile` are excluded using line similarity.
    /// Relative file names resolve from the repository worktree, or the Git directory for bare
    /// repositories. Empty configuration values clear earlier exclusions. Unavailable objects
    /// and non-commits in these files are skipped; unreadable files and malformed IDs are errors.
    /// [`blame_file::Options::ignored_revisions`] can override the configured files.
    /// No objects or references are written. See [`gix_blame::file()`] for details and errors.
    pub fn blame_file_from(
        &self,
        file_path: &BStr,
        start: Start<'_>,
        options: blame_file::Options,
    ) -> Result<gix_blame::Outcome> {
        let mut graph = self.revision_graph()?;
        let mut resource_cache = if options.textconv {
            let index = self.index_or_load_from_head_or_empty()?;
            let source = if self.workdir().is_some() {
                gix_worktree::stack::state::attributes::Source::WorktreeThenIdMapping
            } else {
                gix_worktree::stack::state::attributes::Source::IdMapping
            };
            crate::diff::resource_cache(
                self,
                gix_diff::blob::pipeline::Mode::ToGitUnlessBinaryToTextIsPresent,
                self.attributes_only(&index, source)?.inner,
                Default::default(),
            )?
        } else {
            self.diff_resource_cache_for_tree_diff()?
        };

        let blame_file::Options {
            diff_algorithm,
            ranges,
            since,
            rewrites,
            contents_mode,
            textconv: _,
            ignored_revisions,
        } = options;
        let diff_algorithm = match diff_algorithm {
            Some(diff_algorithm) => diff_algorithm,
            None => self.diff_algorithm()?,
        };

        let options = gix_blame::Options {
            diff_algorithm,
            ranges,
            since,
            rewrites,
            debug_track_path: false,
            contents_mode,
            ignored_revisions: super::blame_ignore::revisions(self, ignored_revisions)?,
            boundary_commits: self
                .shallow_commits()?
                .map(|commits| commits.iter().copied().collect())
                .unwrap_or_default(),
        };

        let outcome = gix_blame::file(
            &self.objects,
            start,
            &mut graph,
            &mut resource_cache,
            file_path,
            options,
        )?;

        Ok(outcome)
    }
}
