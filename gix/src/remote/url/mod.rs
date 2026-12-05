use crate::{
    Result,
    bstr::{BStr, BString},
    remote::Direction,
};

mod rewrite;
///
#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
pub mod scheme_permission;
pub(crate) use rewrite::Rewrite;
#[cfg(any(feature = "blocking-network-client", feature = "async-network-client"))]
pub(crate) use scheme_permission::SchemePermission;

/// A remote location retains its spelling for literal prefix matching and saving it back to config.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Location {
    pub(crate) original: BString,
    parsed: gix_url::Url,
    rewritten: Option<gix_url::Url>,
}

impl Location {
    pub(crate) fn new(original: BString, parsed: gix_url::Url) -> Self {
        Self {
            original,
            parsed,
            rewritten: None,
        }
    }

    pub(crate) fn parse(original: &BStr) -> Result<Self> {
        Ok(Self::new(original.to_owned(), gix_url::parse(original)?))
    }

    pub(crate) fn effective(&self) -> &gix_url::Url {
        self.rewritten.as_ref().unwrap_or(&self.parsed)
    }

    pub(crate) fn rewrite(&mut self, rules: &Rewrite, kind: Direction) -> Result<()> {
        self.rewritten = None;
        self.rewritten = rules.apply(self.original.as_ref(), Direction::Fetch, kind)?;
        Ok(())
    }
}

impl From<gix_url::Url> for Location {
    fn from(url: gix_url::Url) -> Self {
        Self::new(url.to_bstring(), url)
    }
}
