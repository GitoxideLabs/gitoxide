use gix_refspec::RefSpec;

use crate::{
    Remote, Repository, Result,
    remote::{self, Direction, url::Location},
};

/// Initialization
impl<'repo> Remote<'repo> {
    /// Create a configured remote from already parsed locations and refspecs.
    ///
    /// Set `fetch_url_from_subsection` when the fetch URL was inferred from the subsection name,
    /// so saving the remote does not write it as an explicit `url` entry.
    ///
    /// If `should_rewrite_urls` is set, apply the rules to the retained URL spellings. Malformed
    /// `insteadOf` results for fetch or explicit push URLs are errors; malformed `pushInsteadOf`
    /// results are ignored.
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn from_preparsed_config(
        name: remote::ConfiguredName,
        urls: Vec<Location>,
        fetch_url_from_subsection: bool,
        push_urls: Vec<Location>,
        fetch_specs: Vec<RefSpec>,
        push_specs: Vec<RefSpec>,
        should_rewrite_urls: bool,
        fetch_tags: remote::fetch::Tags,
        repo: &'repo Repository,
    ) -> Result<Self> {
        let mut remote = Remote {
            name: Some(name),
            urls,
            fetch_url_from_subsection,
            url_push_aliases: Vec::new(),
            push_urls,
            fetch_specs,
            push_specs,
            fetch_tags,
            command_environment: Vec::new(),
            working_dir: None,
            repo,
        };
        if should_rewrite_urls {
            remote.apply_rewrites(false)?;
        }
        Ok(remote)
    }

    /// Create an anonymous remote with one fetch URL, no explicit push URL, and no refspecs.
    ///
    /// If `should_rewrite_urls` is set, match `insteadOf` and `pushInsteadOf` against the spelling
    /// retained by `url`. A malformed `insteadOf` result is an error. If `pushInsteadOf` does not
    /// yield a usable URL, use the effective fetch URL for pushing.
    pub(crate) fn from_fetch_url(url: Location, should_rewrite_urls: bool, repo: &'repo Repository) -> Result<Self> {
        let mut remote = Remote {
            name: None,
            urls: vec![url],
            fetch_url_from_subsection: false,
            url_push_aliases: Vec::new(),
            push_urls: Vec::new(),
            fetch_specs: Vec::new(),
            push_specs: Vec::new(),
            fetch_tags: Default::default(),
            command_environment: Vec::new(),
            working_dir: None,
            repo,
        };
        if should_rewrite_urls {
            remote.apply_rewrites(false)?;
        }
        Ok(remote)
    }
}

impl Remote<'_> {
    pub(crate) fn apply_rewrites(&mut self, report_push_fallback_error: bool) -> Result<()> {
        let rules = self.repo.config.url_rewrite();
        let mut first_error = None;
        for url in &mut self.urls {
            if let Err(err) = url.rewrite(rules, Direction::Fetch) {
                first_error.get_or_insert(err);
            }
        }
        if let Err(err) = self.update_push_fallbacks()
            && report_push_fallback_error
        {
            first_error.get_or_insert(err);
        }
        for url in &mut self.push_urls {
            if let Err(err) = url.rewrite(rules, Direction::Push) {
                first_error.get_or_insert(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub(crate) fn update_push_fallbacks(&mut self) -> Result<()> {
        self.url_push_aliases.clear();
        let mut first_error = None;
        if self.push_urls.is_empty() {
            let rules = self.repo.config.url_rewrite();
            for url in &self.urls {
                match rules.apply(url.original.as_ref(), Direction::Push, Direction::Push) {
                    Ok(Some(alias)) => self.url_push_aliases.push(alias),
                    Ok(None) => {}
                    Err(err) => {
                        first_error.get_or_insert(err);
                    }
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}
