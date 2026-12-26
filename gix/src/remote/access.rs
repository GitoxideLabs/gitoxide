use gix_error::{ResultExt, bail};
use gix_ref::{FullName, FullNameRef};
use gix_refspec::{MatchGroup, RefSpec, match_group};

#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
use crate::types::RemoteDetached;
use crate::{
    Remote, Result,
    bstr::{BStr, BString, ByteVec},
    remote,
};

/// Access
impl<'repo> Remote<'repo> {
    /// Return the [symbolic name](remote::Name), or `None` if this remote is anonymous or its
    /// [configured name](Self::configured_name) is not symbolic.
    pub fn name(&self) -> Option<&remote::Name> {
        self.configured_name().and_then(remote::ConfiguredName::as_name)
    }

    /// Return the exact `[remote "…"]` subsection name, or `None` for anonymous remotes.
    pub fn configured_name(&self) -> Option<&remote::ConfiguredName> {
        self.name.as_ref()
    }

    /// Return our repository reference.
    pub fn repo(&self) -> &'repo crate::Repository {
        self.repo
    }

    /// Return the set of ref-specs used for `direction`, which may be empty, in order of occurrence in the configuration.
    pub fn refspecs(&self, direction: remote::Direction) -> &[RefSpec] {
        match direction {
            remote::Direction::Fetch => &self.fetch_specs,
            remote::Direction::Push => &self.push_specs,
        }
    }

    /// Return how we handle tags when fetching the remote.
    pub fn fetch_tags(&self) -> remote::fetch::Tags {
        self.fetch_tags
    }

    /// Return the name of the default branch on the remote, like `refs/heads/main`, as recorded locally,
    /// or `None` if it isn't known.
    ///
    /// The record is the symbolic reference `refs/remotes/<name>/HEAD`. Cloning with `git` or `gix`, and `git remote set-head`,
    /// point it to the remote-tracking branch of the default branch, like `refs/remotes/origin/main`,
    /// and since Git 2.48, `git fetch` creates it if it's missing. The fetch refspecs of this remote then
    /// map this remote-tracking branch back to the branch on the remote, and it's an error if they map
    /// more than one remote reference to it.
    ///
    /// `None` is returned if this remote has no symbolic name, if `refs/remotes/<name>/HEAD` doesn't exist or isn't symbolic,
    /// or if no fetch refspec maps a remote reference to its target. The source must identify a branch in `refs/heads/`
    /// (also accepting exact names like `heads/main`); sources like `HEAD`, object IDs, tags, or unqualified names like
    /// `main` return `None` as their branch cannot be determined offline.
    ///
    /// As the remote isn't contacted, it may have changed its default branch since, and the returned branch
    /// may not exist anymore. `git2::Remote::default_branch()`, on the other hand, asks the connected remote
    /// for its current `HEAD`.
    #[doc(alias = "git2")]
    pub fn default_branch(&self) -> Result<Option<FullName>> {
        let Some(name) = self.name().map(remote::Name::as_bstr) else {
            return Ok(None);
        };
        let head_name = FullName::try_from(remote::remote_tracking_ref(name, b"HEAD")).or_error()?;
        let Some(head) = self.repo.try_find_reference(head_name.as_bstr())? else {
            return Ok(None);
        };
        let target = head.target();
        let Some(tracking_branch) = target.try_name() else {
            return Ok(None);
        };

        let outcome = self.reverse_map_tracking_ref(tracking_branch);
        let num_mappings = outcome.mappings.len();
        let mut mappings = outcome.mappings.into_iter();
        let Some(mapping) = mappings.next() else {
            return Ok(None);
        };
        if let Some(other_mapping) = mappings.next() {
            bail!(gix_error::validation(format!(
                "Found {num_mappings} mappings to '{}', including '{}' and '{}', so the default branch is ambiguous",
                tracking_branch.as_bstr(),
                mapping.lhs,
                other_mapping.lhs
            )));
        }
        let match_group::SourceRef::FullName(remote_branch) = mapping.lhs else {
            return Ok(None);
        };
        let remote_branch = if remote_branch.starts_with(b"refs/heads/") {
            remote_branch.into_owned()
        } else if remote_branch.starts_with(b"heads/")
            && outcome.group.specs.iter().any(|spec| {
                spec.source() == Some(remote_branch.as_ref()) && spec.destination() == Some(tracking_branch.as_bstr())
            })
        {
            // Git expands exact sources, not globs. Check all specs as identical mappings are deduplicated.
            let mut full_name = BString::from("refs/");
            full_name.push_str(remote_branch.as_ref());
            full_name
        } else {
            return Ok(None);
        };
        FullName::try_from(remote_branch)
            .map(Some)
            .or_raise(|| gix_error::validation("The remote reference that the remote HEAD maps to has an invalid name"))
    }

    /// Reverse-map a local tracking reference through this remote's fetch refspecs by name only.
    pub(crate) fn reverse_map_tracking_ref<'spec, 'name>(
        &'spec self,
        tracking_ref: &'name FullNameRef,
    ) -> match_group::match_rhs::Outcome<'spec, 'name> {
        MatchGroup::from_fetch_specs(self.fetch_specs.iter().map(RefSpec::to_ref)).match_rhs(std::iter::once(
            match_group::Item {
                full_ref_name: tracking_ref.as_bstr(),
                target: None,
                object: None,
            },
        ))
    }

    /// Return the first url used for the given `direction` with rewrites from `url.<base>.insteadOf|pushInsteadOf`, unless the instance
    /// was created with one of the `_without_url_rewrite()` methods.
    /// See [`urls()`](Self::urls()) for how rewrite rules differ between fetch URLs, explicit push URLs, and push fallbacks.
    /// For pushing, this is the first explicit push URL, the first URL generated by `pushInsteadOf`, or the first fetch
    /// URL, in that order. For fetching it's the first `remote.<name>.url`. Unlike `git remote get-url`, a missing fetch
    /// URL doesn't fall back to a symbolic remote name, but a URL-shaped remote name may itself be used as the fallback URL.
    /// Note that it's possible to only have the push url set, in which case there will be no way to fetch from the remote as
    /// the push-url isn't used for that.
    pub fn url(&self, direction: remote::Direction) -> Option<&gix_url::Url> {
        self.urls(direction).next()
    }

    /// Return all urls used for the given `direction` with rewrites from `url.<base>.insteadOf|pushInsteadOf`, unless the
    /// instance was created with one of the `_without_url_rewrite()` methods.
    ///
    /// Fetch URLs and explicit `remote.<name>.pushUrl` values are rewritten with `url.<base>.insteadOf`. Without an
    /// explicit push URL, `pushInsteadOf` is tried on the original fetch URLs. If it produces any usable URLs, only those
    /// are used for pushing. Otherwise, the effective fetch URLs are used.
    ///
    /// Each rewrite applies the longest case-sensitive prefix once, without URL normalization. Equal-length matches
    /// favor the first registered replacement base for that rule kind. Values are returned in configuration order.
    pub fn urls(&self, direction: remote::Direction) -> impl Iterator<Item = &gix_url::Url> + '_ {
        let (locations, generated) = match direction {
            remote::Direction::Fetch => (&self.urls[..], &[][..]),
            remote::Direction::Push if !self.push_urls.is_empty() => (&self.push_urls[..], &[][..]),
            remote::Direction::Push if !self.url_push_aliases.is_empty() => (&[][..], &self.url_push_aliases[..]),
            remote::Direction::Push => (&self.urls[..], &[][..]),
        };
        locations.iter().map(remote::url::Location::effective).chain(generated)
    }

    /// Return a clone of this remote without its repository reference.
    #[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
    pub(crate) fn detached(&self) -> RemoteDetached {
        self.clone().into()
    }
}

/// Access
#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
impl RemoteDetached {
    /// Attach the fetch configuration to `repo`, preserving transient clone settings.
    #[cfg(feature = "blocking-network-client")]
    pub(crate) fn attach_for_fetch(self, repo: &crate::Repository) -> Remote<'_> {
        Remote {
            name: self.name,
            urls: self.urls,
            fetch_url_from_subsection: false,
            url_push_aliases: Vec::new(),
            push_urls: Vec::new(),
            push_specs: Vec::new(),
            fetch_specs: self.fetch_specs,
            fetch_tags: self.fetch_tags,
            command_environment: self.command_environment,
            working_dir: self.working_dir,
            repo,
        }
    }

    pub(crate) fn configured_name(&self) -> Option<&remote::ConfiguredName> {
        self.name.as_ref()
    }

    /// Return the set of ref-specs used for fetching, which may be empty, in order of occurrence in the configuration.
    pub(crate) fn fetch_refspecs(&self) -> &[RefSpec] {
        &self.fetch_specs
    }
}

/// Modification
impl Remote<'_> {
    /// Re-read `url.<base>.insteadOf|pushInsteadOf` and recompute the effective URLs returned by [`url()`](Self::url()) and
    /// [`urls()`](Self::urls()). This may be called repeatedly to refresh rewrite rules after configuration changes.
    ///
    /// Every URL is attempted non-destructively: successful rewrites remain effective if another rewritten URL is malformed.
    /// Fetch and explicit push entries keep their original URLs on failure, and malformed `pushInsteadOf` results are omitted.
    /// The first error is returned in fetch, push-fallback, explicit-push order.
    /// See [`urls()`](Self::urls()) for which rules apply to each category.
    pub fn rewrite_urls(&mut self) -> Result<&mut Self> {
        self.apply_rewrites(true)?;
        Ok(self)
    }

    /// Replace all currently set refspecs, typically from configuration, with the given `specs` for `direction`,
    /// or `None` if one of the input specs could not be parsed.
    pub fn replace_refspecs<Spec>(
        &mut self,
        specs: impl IntoIterator<Item = Spec>,
        direction: remote::Direction,
    ) -> Result
    where
        Spec: AsRef<BStr>,
    {
        use remote::Direction::*;
        let specs: Vec<_> = specs
            .into_iter()
            .map(|spec| {
                gix_refspec::parse(
                    spec.as_ref(),
                    match direction {
                        Push => gix_refspec::parse::Operation::Push,
                        Fetch => gix_refspec::parse::Operation::Fetch,
                    },
                )
                .map(|url| url.to_owned())
            })
            .collect::<std::result::Result<_, _>>()?;
        let dst = match direction {
            Push => &mut self.push_specs,
            Fetch => &mut self.fetch_specs,
        };
        *dst = specs;
        Ok(())
    }
}

#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
impl From<Remote<'_>> for RemoteDetached {
    fn from(
        Remote {
            name,
            urls,
            fetch_url_from_subsection: _,
            url_push_aliases: _,
            fetch_specs,
            fetch_tags,
            command_environment,
            working_dir,
            push_urls: _,
            push_specs: _,
            repo: _,
        }: Remote<'_>,
    ) -> Self {
        RemoteDetached {
            name,
            urls,
            fetch_specs,
            fetch_tags,
            command_environment,
            working_dir,
        }
    }
}
