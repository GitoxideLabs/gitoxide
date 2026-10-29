use gix_error::{OptionExt, Result, bail, message};

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Follow,
    RejectConfiguredHeaders,
    #[default]
    Stop,
}

impl Action {
    pub(crate) fn from_request(may_follow_redirects: bool, has_configured_request_headers: bool) -> Self {
        match (may_follow_redirects, has_configured_request_headers) {
            (true, false) => Action::Follow,
            (true, true) => Action::RejectConfiguredHeaders,
            (false, _) => Action::Stop,
        }
    }
}

fn parse_two_urls(a: &str, b: &str) -> Option<(gix_url::Url, gix_url::Url)> {
    let a = gix_url::parse(a).ok()?;
    let b = gix_url::parse(b).ok()?;
    Some((a, b))
}

pub(crate) fn scheme_is_safe(redirect_url: &str, original_url: &str) -> bool {
    let Some((redirect_url, original_url)) = parse_two_urls(redirect_url, original_url) else {
        return false;
    };

    if !matches!(redirect_url.scheme, gix_url::Scheme::Http | gix_url::Scheme::Https) {
        return false;
    }

    if redirect_url.scheme == original_url.scheme {
        return true;
    }

    original_url.scheme == gix_url::Scheme::Http && redirect_url.scheme == gix_url::Scheme::Https
}

pub(crate) fn can_reuse_credentials(redirect_url: &str, original_url: &str) -> bool {
    let Some((redirect_url, original_url)) = parse_two_urls(redirect_url, original_url) else {
        return false;
    };

    if redirect_url.host != original_url.host {
        return false;
    }

    if redirect_url.scheme == original_url.scheme {
        return redirect_url.port_or_default() == original_url.port_or_default();
    }

    if original_url.scheme == gix_url::Scheme::Http && redirect_url.scheme == gix_url::Scheme::Https {
        let original_port = original_url.port_or_default();
        let redirect_port = redirect_url.port_or_default();
        return original_port == redirect_port || matches!((original_port, redirect_port), (Some(80), Some(443)));
    }

    false
}

pub(crate) fn base_url(redirect_url: &str, base_url: &str, url: String) -> Result<String> {
    let tail = url
        .strip_prefix(base_url)
        .expect("BUG: caller assures `base_url` is subset of `url`");
    if !scheme_is_safe(redirect_url, base_url) {
        bail!("Redirect URL has an insecure or unsupported scheme");
    }
    redirect_url
        .strip_suffix(tail)
        .ok_or_raise(|| message("Redirect URL does not end with the expected request suffix"))
        .map(ToOwned::to_owned)
}

#[cfg(any(feature = "http-client-reqwest", test))]
pub(crate) fn swap_tails(effective_base_url: Option<&str>, base_url: &str, mut url: String) -> String {
    match effective_base_url {
        Some(effective_base) => {
            url.replace_range(..base_url.len(), effective_base);
            url
        }
        None => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_redirects_keep_url_passwords_private() {
        for target in [
            "http://user:redirect-sentinel@example.com/repository/info/refs",
            "https://user:redirect-sentinel@example.com/different-suffix",
        ] {
            let error = base_url(
                target,
                "https://user:original-sentinel@example.com/repository",
                "https://user:original-sentinel@example.com/repository/info/refs".into(),
            )
            .expect_err("insecure schemes and mismatched suffixes are rejected");
            for diagnostic in [format!("{error}"), format!("{error:?}")] {
                assert!(
                    !diagnostic.contains("sentinel"),
                    "redirect errors must not expose either password: {diagnostic}"
                );
            }
        }
    }

    #[test]
    fn base_url_complete() {
        assert_eq!(
            base_url(
                "https://original/b/info/refs?hi",
                "https://original/a",
                "https://original/a/info/refs?hi".into()
            )
            .unwrap(),
            "https://original/b"
        );
    }

    #[test]
    fn base_url_allows_same_host_scheme_upgrade() {
        assert_eq!(
            base_url(
                "https://original/b/info/refs?hi",
                "http://original/a",
                "http://original/a/info/refs?hi".into()
            )
            .unwrap(),
            "https://original/b"
        );
    }

    #[test]
    fn base_url_allows_cross_authority_redirects_if_the_tail_matches() {
        assert_eq!(
            base_url(
                "https://redirected.org/b/info/refs?hi",
                "https://original/a",
                "https://original/a/info/refs?hi".into()
            )
            .unwrap(),
            "https://redirected.org/b"
        );
    }

    #[test]
    fn base_url_rejects_authority_changes() {
        assert!(
            base_url(
                "http://original/b/info/refs?hi",
                "https://original/a",
                "https://original/a/info/refs?hi".into()
            )
            .is_err(),
            "downgrading from https to http must be rejected"
        );
    }

    #[test]
    fn rejected_redirects_remain_unclassified() {
        for redirect in [
            "http://original/b/info/refs?hi",
            "ftp://original/b/info/refs?hi",
            "https://original/b/other",
        ] {
            let original = "https://original/a/info/refs?hi";
            let err = base_url(redirect, "https://original/a", original.into())
                .expect_err("the redirect downgrades the scheme, uses another protocol, or changes the suffix");
            assert!(
                err.classify().next().is_none(),
                "rejecting a redirect by policy does not make it corrupt or invalid caller input"
            );
            assert_eq!(
                err.to_string(),
                if redirect.ends_with("/other") {
                    "Redirect URL does not end with the expected request suffix"
                } else {
                    "Redirect URL has an insecure or unsupported scheme"
                },
                "the redirect diagnostic identifies the rejected property"
            );
        }
    }

    #[test]
    fn can_reuse_credentials_complete() {
        assert!(
            can_reuse_credentials("https://original/b", "https://original/a"),
            "keeping the same https authority must be allowed"
        );
        assert!(
            can_reuse_credentials("https://original/b", "http://original/a"),
            "upgrading from http to https on the same host must be allowed"
        );
        assert!(
            can_reuse_credentials("https://original:8080/b", "http://original:8080/a"),
            "upgrading from http to https on the same host and port must be allowed"
        );
        assert!(
            !can_reuse_credentials("http://original/b", "https://original/a"),
            "downgrading from https to http must be rejected"
        );
        assert!(
            !can_reuse_credentials("https://redirected.org/b", "https://original/a"),
            "changing the host must be rejected"
        );
        assert!(
            !can_reuse_credentials("https://original:444/b", "https://original/a"),
            "changing the port on https must be rejected"
        );
        assert!(
            !can_reuse_credentials("https://original:444/b", "http://original/a"),
            "upgrading the scheme does not allow changing the port"
        );
        for delimiter in ['?', '#'] {
            assert!(
                !can_reuse_credentials(
                    &format!("https://redirected.org{delimiter}@original/b"),
                    "https://original/a"
                ),
                "an authority terminated by {delimiter} must not reuse another host's credentials"
            );
        }
    }

    #[test]
    fn swap_tails_complete() {
        assert_eq!(
            swap_tails(None, "not interesting", "used".into()),
            "used",
            "without effective base url, it passes url, no redirect happened yet"
        );
        assert_eq!(
            swap_tails(
                Some("https://redirected.org/b"),
                "https://original/a",
                "https://original/a/info/refs?something".into()
            ),
            "https://redirected.org/b/info/refs?something",
            "the tail stays the same if redirection happened"
        );
    }
}
