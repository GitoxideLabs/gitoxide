use gix_ref::{Category, FullName};

use crate::{
    Reference, Result,
    bstr::{BStr, ByteSlice},
    remote,
};

/// Remotes
impl<'repo> Reference<'repo> {
    /// Find the symbolic name of the remote associated with this reference.
    ///
    /// For a local branch, this uses the configured [remote selector](crate::Repository::branch_remote_name())
    /// for `direction`. It returns `None` for direct URLs or paths, `.`, and subsections that fail
    /// [symbolic name validation](remote::Name::symbol). Use [`Self::remote()`] to look up the remote itself.
    ///
    /// For a remote-tracking branch, this takes the remote prefix from the ref, consulting configured remote names
    /// if the prefix is ambiguous. `direction` is ignored in this case.
    pub fn remote_name(&self, direction: remote::Direction) -> Option<remote::Name> {
        let (category, shortname) = self.name().category_and_short_name()?;
        match category {
            Category::RemoteBranch => {
                let mut remotes = None;
                remote_name_from_tracking_branch(shortname, |candidate| {
                    remotes
                        .get_or_insert_with(|| self.repo.remote_names())
                        .contains(candidate)
                })
                .and_then(|name| remote::Name::symbol(name).ok())
            }
            Category::LocalBranch => {
                let name = self.repo.branch_remote_name(shortname, direction)?;
                if name.contains(&b'/') && !self.repo.has_trusted_remote_subsection(name.as_bstr()) {
                    return None;
                }
                remote::Name::try_from(name).ok()
            }
            _ => None,
        }
    }

    /// Find the remote along with all configuration associated with it suitable for handling this reference.
    ///
    /// See also [`Repository::branch_remote()`](crate::Repository::branch_remote()) for more details.
    pub fn remote(&self, direction: remote::Direction) -> Option<Result<crate::Remote<'repo>>> {
        self.repo.branch_remote(self.name().shorten(), direction)
    }

    /// Return the name of this reference on the remote side.
    ///
    /// See [`Repository::branch_remote_ref_name()`](crate::Repository::branch_remote_ref_name()) for details.
    #[doc(alias = "upstream", alias = "git2")]
    pub fn remote_ref_name(&self, direction: remote::Direction) -> Option<Result<FullName>> {
        self.repo.branch_remote_ref_name(self.name(), direction)
    }

    /// Return the name of the reference that tracks this reference on the remote side.
    ///
    /// See [`Repository::branch_remote_tracking_ref_name()`](crate::Repository::branch_remote_tracking_ref_name()) for details.
    #[doc(alias = "upstream", alias = "git2")]
    pub fn remote_tracking_ref_name(&self, direction: remote::Direction) -> Option<Result<FullName>> {
        self.repo.branch_remote_tracking_ref_name(self.name(), direction)
    }

    /// Count commits unique to this local branch (`ahead`) and to its upstream (`behind`).
    /// Use `options` to control accuracy without a commit-graph as in [`crate::Repository::ahead_behind_counts()`].
    ///
    /// Return `None` for references other than local branches, or if the upstream is unconfigured, unmapped, or missing.
    /// Invalid tracking configuration and failures reading refs or history are errors.
    ///
    /// This query uses local refs, objects, and [fetch tracking metadata](Self::remote_tracking_ref_name())
    /// allowed by the repository's [configuration section filter](crate::open::Options::filter_config_section()).
    /// If an upstream reference is found, this peels the branch in place as in [`peel_to_id()`](Self::peel_to_id()).
    #[cfg(feature = "revision")]
    pub fn ahead_behind_counts(
        &mut self,
        options: gix_revision::ahead_behind_counts::Options,
    ) -> Result<Option<gix_revision::ahead_behind_counts::Outcome>> {
        if self.name().category() != Some(Category::LocalBranch) {
            return Ok(None);
        }
        let Some(upstream_name) = self.remote_tracking_ref_name(remote::Direction::Fetch).transpose()? else {
            return Ok(None);
        };
        let Some(mut upstream) = self.repo.try_find_reference(upstream_name.as_ref())? else {
            return Ok(None);
        };
        let tip_commit_id = self.peel_to_id()?;
        self.repo
            .ahead_behind_counts(tip_commit_id, upstream.peel_to_id()?, options)
            .map(Some)
    }
}

/// Infer the remote name from a remote-tracking branch name without its `refs/remotes/` prefix.
///
/// A name with exactly one slash, like `origin/main`, is unambiguous and yields `origin` even if that remote is not
/// configured. With multiple slashes, both remote and branch names may contain slashes, so configured remote names are
/// considered from longest to shortest: for `team/origin/topic`, `team/origin` wins over `team` when both exist.
/// A name without a slash, or a multi-slash name without a matching configured remote prefix, yields `None`.
/// `is_configured_remote` is only called for multi-slash names, for which configuration is needed to disambiguate.
pub(crate) fn remote_name_from_tracking_branch(
    shortname: &BStr,
    mut is_configured_remote: impl FnMut(&BStr) -> bool,
) -> Option<&BStr> {
    if shortname.find_iter("/").take(2).count() == 1 {
        let slash_pos = shortname.find_byte(b'/').expect("it was just found");
        return Some(shortname[..slash_pos].as_bstr());
    }
    shortname
        .rfind_iter("/")
        .map(|slash_pos| shortname[..slash_pos].as_bstr())
        .find(|candidate| is_configured_remote(candidate))
}
