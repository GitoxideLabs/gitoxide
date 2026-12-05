use gix_error::ResultExt;

use crate::{
    Result,
    bstr::{BStr, BString, ByteSlice},
    config,
    remote::Direction,
};

#[derive(Debug, Clone)]
struct Replace {
    base: BString,
    prefixes: Vec<BString>,
}

/// Git's `url.<base>.insteadOf` and `url.<base>.pushInsteadOf` rewrite rules.
///
/// Each rule kind groups prefixes by replacement base in first-seen configuration order.
/// [`Self::apply()`] replaces the longest literal, case-sensitive prefix once, without URL
/// normalization. Equal-length matches favor the first registered base for that rule kind.
///
/// Callers select `insteadOf` for fetch and explicit push URLs, or `pushInsteadOf` to derive
/// push URLs when none are configured.
#[derive(Default, Debug, Clone)]
pub(crate) struct Rewrite {
    url_rewrite: Vec<Replace>,
    push_url_rewrite: Vec<Replace>,
}

/// Init
impl Rewrite {
    pub fn from_config(config: &gix_config::File, mut filter: fn(&gix_config::file::Metadata) -> bool) -> Rewrite {
        config
            .sections_by_name_and_filter("url", &mut filter)
            .map(|sections| {
                let mut url_rewrite = Vec::<Replace>::new();
                let mut push_url_rewrite = Vec::new();
                for section in sections {
                    let Some(base) = section.header().subsection_name() else {
                        continue;
                    };
                    for (rules, key) in [
                        (&mut url_rewrite, &config::tree::Url::INSTEAD_OF),
                        (&mut push_url_rewrite, &config::tree::Url::PUSH_INSTEAD_OF),
                    ] {
                        let prefixes = section.values(key.name);
                        if prefixes.is_empty() {
                            continue;
                        }
                        // Like Git, group by replacement base in first-seen order, independently for each rule kind.
                        if let Some(rule) = rules.iter_mut().find(|rule| rule.base.as_bstr() == base) {
                            rule.prefixes.extend(prefixes);
                        } else {
                            rules.push(Replace {
                                base: base.to_owned(),
                                prefixes,
                            });
                        }
                    }
                }
                Rewrite {
                    url_rewrite,
                    push_url_rewrite,
                }
            })
            .unwrap_or_default()
    }
}

/// Access
impl Rewrite {
    fn replacements_for(&self, direction: Direction) -> &[Replace] {
        match direction {
            Direction::Fetch => &self.url_rewrite,
            Direction::Push => &self.push_url_rewrite,
        }
    }

    /// Apply the longest literal prefix once, breaking ties by replacement-base order as Git does.
    pub fn apply(&self, url: &BStr, direction: Direction, error_kind: Direction) -> Result<Option<gix_url::Url>> {
        let mut best = None;
        for rule in self.replacements_for(direction) {
            for prefix in &rule.prefixes {
                if best.is_none_or(|(len, _)| prefix.len() > len) && url.starts_with(prefix.as_slice()) {
                    best = Some((prefix.len(), rule.base.as_bstr()));
                }
            }
        }
        best.map(|(len, base)| {
            let mut rewritten = Vec::with_capacity(base.len() + url.len() - len);
            rewritten.extend_from_slice(base);
            rewritten.extend_from_slice(&url[len..]);
            gix_url::parse(&rewritten).or_raise(|| {
                let kind = error_kind.as_str();
                let url = rewritten.as_bstr();
                gix_error::message!("The rewritten {kind} url {url:?} failed to parse")
            })
        })
        .transpose()
    }
}
