use std::{collections::HashSet, fmt::Display, io::Read, path::Path};

use gix_blame::Start;
use gix_fs::FileOrSymlink;

use crate::{
    Blob, ObjectId, Repository, Result,
    bstr::{BStr, ByteSlice},
    error::{ResultExt, bail, message},
    repository::blame_file,
};

const IGNORE_REVS_FILE: &str = ".git-blame-ignore-revs";
const IGNORE_REVS_SIZE_LIMIT: u64 = 100 * 1024 * 1024;

impl Repository {
    /// Blame `file_path` starting from a commit or supplied contents, grouping consecutive
    /// lines introduced by the same commit into [`gix_blame::BlameEntry`] instances.
    ///
    /// By default, read `.git-blame-ignore-revs` from the root of the working tree or from
    /// `HEAD` in a bare repository. Lines changed by a listed commit are attributed to a
    /// similar line in a parent when possible. The file accepts full hexadecimal object IDs,
    /// blank lines and `#` comments. A malformed entry returns an error. To get raw attribution
    /// or bypass a malformed file, set [`blame_file::Options::skip_ignore_revs_file`].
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
        let mut graph = self.revision_graph()?;
        let mut resource_cache = self.diff_resource_cache_for_tree_diff()?;

        let blame_file::Options {
            diff_algorithm,
            ranges,
            since,
            rewrites,
            skip_ignore_revs_file,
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
            ignored_commits: if skip_ignore_revs_file {
                HashSet::new()
            } else {
                self.blame_ignored_commits()?
            },
            ..Default::default()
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

    fn blame_ignored_commits(&self) -> Result<HashSet<ObjectId>> {
        if let Some(root) = self.workdir() {
            let path = root.join(IGNORE_REVS_FILE);
            return match read_ignore_revs_file(&path) {
                Some(contents) => self.parse_ignore_revs(&contents, path.display()),
                None => Ok(HashSet::new()),
            };
        }

        match self.ignore_revs_blob() {
            Some(blob) => self.parse_ignore_revs(&blob.data, format_args!("HEAD:{IGNORE_REVS_FILE}")),
            None => Ok(HashSet::new()),
        }
    }

    fn ignore_revs_blob(&self) -> Option<Blob<'_>> {
        let tree = self.head_commit().ok()?.tree().ok()?;
        let entry = tree.find_entry(IGNORE_REVS_FILE)?;
        if !entry.mode().is_blob() {
            return None;
        }
        let header = self.try_find_header(entry.id()).ok()??;
        if !header.kind().is_blob() || !ignore_revs_size_allowed(header.size(), format_args!("HEAD:{IGNORE_REVS_FILE}"))
        {
            return None;
        }
        self.find_blob(entry.id()).ok()
    }

    fn parse_ignore_revs(&self, contents: &[u8], source: impl Display) -> Result<HashSet<ObjectId>> {
        use gix_object::Kind;

        let mut commits = HashSet::new();
        let hex_len = self.object_hash().len_in_hex();
        for (index, line) in contents.lines().enumerate() {
            let invalid_object_id = || {
                let line_number = index + 1;
                message!("Invalid object ID on line {line_number} of {source}. Expected a full {hex_len}-digit hexadecimal ID")
                    .validation()
            };
            if line.contains(&0) {
                bail!(invalid_object_id());
            }
            let id = line[..line.find_byte(b'#').unwrap_or(line.len())].trim_ascii();
            if id.is_empty() {
                continue;
            }
            if id.len() != hex_len {
                bail!(invalid_object_id());
            }
            let id = ObjectId::from_hex(id).or_raise(invalid_object_id)?;
            match self.try_find_header(id).ok().flatten().map(|header| header.kind()) {
                Some(Kind::Commit) => {
                    commits.insert(id);
                }
                Some(Kind::Tag) => {
                    if let Ok(commit) = self.find_object(id).and_then(crate::Object::peel_to_commit) {
                        commits.insert(commit.id);
                    }
                }
                _ => {}
            }
        }
        Ok(commits)
    }
}

fn read_ignore_revs_file(path: &Path) -> Option<Vec<u8>> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let FileOrSymlink::File(file) = gix_fs::open_read_only_no_follow(path).ok()? else {
        return None;
    };
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || !ignore_revs_size_allowed(metadata.len(), path.display()) {
        return None;
    }
    let mut contents = Vec::new();
    let size = file.take(IGNORE_REVS_SIZE_LIMIT).read_to_end(&mut contents).ok()?;
    ignore_revs_size_allowed(size as u64, path.display()).then_some(contents)
}

fn ignore_revs_size_allowed(size: u64, _source: impl Display) -> bool {
    if size >= IGNORE_REVS_SIZE_LIMIT {
        gix_trace::warn!("Ignoring oversized blame ignore list {_source}");
        return false;
    }
    true
}
