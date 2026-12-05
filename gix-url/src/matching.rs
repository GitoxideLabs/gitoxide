//! Git-style matching for URL-scoped configuration such as `http.<url>.*` and `credential.<url>.*`.
//!
//! This normalizes raw URL bytes for comparison, not transport dispatch. In particular, scheme case
//! is insignificant here, and the authority must be checked before decoding any host escapes.
//! Use [crate::parse()] instead to interpret a Git remote location. Config traversal, including
//! deciding whether and how to rank matches or apply fallbacks, is the caller's responsibility.

use bstr::{BString, ByteSlice};
use gix_error::{OptionExt, Result, bail, ensure, validation};
use gix_utils::AsBStr;

/// A URL normalized for comparison against a configuration [pattern][Pattern].
#[derive(Debug, Clone)]
pub struct Url {
    scheme: BString,
    user: Option<BString>,
    host: BString,
    port: Option<u16>,
    path_and_suffix: BString,
}

/// A URL-scoped configuration pattern, normalized for comparison against a [Url].
#[derive(Debug, Clone)]
pub struct Pattern(Url);

/// The specificity of a successful URL pattern match, ordered from least to most specific.
///
/// Git compares the normalized pattern's host length in bytes first (counting each `*` as one
/// byte), then the path match length in bytes (including the final slash, even if implicit),
/// and finally whether the pattern specified a matching username.
///
/// With Git's default configuration selection, prefer the later entry on equal scores.
/// Unscoped entries rank below any successful scoped match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchScore {
    host_len: usize,
    path_match_len: usize,
    user_matched: bool,
}

impl Url {
    /// Normalize `input` for matching. It must contain `://` and a literal, unescaped host
    /// (which may be empty for `file` URLs). This is not a full transport URL validator.
    pub fn parse(input: impl AsBStr) -> Result<Self> {
        normalize(input.as_bstr(), false)
    }
}

impl Pattern {
    /// Normalize `input` for matching, allowing `*` in the host. Only an entire host label of
    /// `*` acts as a wildcard; it matches exactly one label.
    ///
    /// If normalization fails, the caller can decide whether to use a fallback, such as Git's
    /// literal comparison of partial credential URLs.
    pub fn parse(input: impl AsBStr) -> Result<Self> {
        normalize(input.as_bstr(), true).map(Self)
    }

    /// Return whether this pattern matches `url`. See [`Self::match_score()`] for the matching rules.
    pub fn matches(&self, url: &Url) -> bool {
        self.match_score(url).is_some()
    }

    /// Return the [specificity][MatchScore] of this pattern's match against `url`, or `None` if
    /// it does not match. Scheme, host and port must match; if the pattern specifies a username,
    /// it must match exactly. Passwords are not compared. The path must match exactly or be a
    /// prefix ending at a slash boundary, treating a trailing slash as optional. Git includes
    /// query and fragment bytes in this comparison.
    pub fn match_score(&self, url: &Url) -> Option<MatchScore> {
        let pattern = &self.0;
        if pattern.scheme != url.scheme
            || pattern.port != url.port
            || pattern
                .user
                .as_ref()
                .is_some_and(|user| Some(user) != url.user.as_ref())
            || !host_matches(&pattern.host, &url.host)
        {
            return None;
        }

        let prefix = pattern
            .path_and_suffix
            .strip_suffix(b"/")
            .unwrap_or(&pattern.path_and_suffix);
        let rest = url.path_and_suffix.strip_prefix(prefix)?;
        (rest.is_empty() || rest.starts_with(b"/")).then_some(MatchScore {
            host_len: pattern.host.len(),
            path_match_len: prefix.len() + 1,
            user_matched: pattern.user.is_some(),
        })
    }
}

fn host_matches(mut pattern: &[u8], mut host: &[u8]) -> bool {
    fn split_label(host: &[u8]) -> (&[u8], &[u8]) {
        host.split_once_str(b".").unwrap_or((host, b""))
    }

    while !pattern.is_empty() && !host.is_empty() {
        let (label, rest) = split_label(pattern);
        let (host_label, host_rest) = split_label(host);
        if label != b"*" && label != host_label {
            return false;
        }
        pattern = rest;
        host = host_rest;
    }
    pattern.is_empty() && host.is_empty()
}

fn normalize(input: &[u8], allow_wildcards: bool) -> Result<Url> {
    ensure!(!input.contains(&0), validation("URL to match contains a NUL byte"));
    let (scheme, remainder) = input
        .split_once_str(b"://")
        .ok_or_raise(|| validation("URL to match is missing a scheme"))?;
    ensure!(
        scheme.first().is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')),
        validation("URL to match has an invalid scheme")
    );
    let scheme: BString = scheme.to_ascii_lowercase().into();

    let authority_end = remainder
        .iter()
        .position(|b| matches!(b, b'/' | b'?' | b'#'))
        .unwrap_or(remainder.len());
    let (authority, path_and_suffix) = remainder.split_at(authority_end);
    let (user, host_and_port) = match authority.split_once_str(b"@") {
        Some((userinfo, host_and_port)) => {
            let mut normalized = BString::default();
            // Validate escapes throughout userinfo, even though only the username is compared.
            normalize_escapes(userinfo, &mut normalized)?;
            if let Some(colon) = normalized.find_byte(b':') {
                normalized.truncate(colon);
            }
            (Some(normalized), host_and_port)
        }
        None => (None, authority),
    };

    // As in Git's url_normalize(), only a colon after the last closing bracket starts a port.
    let (host, port) = match host_and_port.iter().rposition(|b| matches!(b, b':' | b']')) {
        Some(pos) if host_and_port[pos] == b':' => (&host_and_port[..pos], &host_and_port[pos + 1..]),
        _ => (host_and_port, b"".as_slice()),
    };
    let has_host = !host_and_port.is_empty() && !host_and_port.starts_with(b":");
    ensure!(
        has_host || (scheme == "file" && port.is_empty()),
        validation("URL to match is missing a host")
    );
    ensure!(
        host.iter().all(|&b| b.is_ascii_alphanumeric()
            || matches!(b, b'.' | b'-' | b'_' | b'[' | b':' | b']')
            || (allow_wildcards && b == b'*')),
        validation("URL to match has invalid characters in its host")
    );
    let host = if has_host {
        host.to_ascii_lowercase().into()
    } else {
        BString::default()
    };
    let port = if port.is_empty() {
        None
    } else {
        let port = port
            .iter()
            .try_fold(0u16, |value, &b| {
                b.is_ascii_digit().then_some(())?;
                value.checked_mul(10)?.checked_add(u16::from(b - b'0'))
            })
            .filter(|&port| port != 0)
            .ok_or_raise(|| validation("URL to match has an invalid port"))?;
        (!(scheme == "http" && port == 80 || scheme == "https" && port == 443)).then_some(port)
    };

    let path_end = path_and_suffix
        .iter()
        .position(|b| matches!(b, b'?' | b'#'))
        .unwrap_or(path_and_suffix.len());
    let (path, suffix) = path_and_suffix.split_at(path_end);
    let mut normalized = BString::default();
    for segment in path.strip_prefix(b"/").unwrap_or(path).split(|&b| b == b'/') {
        let start = normalized.len();
        normalized.push(b'/');
        normalize_escapes(segment, &mut normalized)?;
        match &normalized[start + 1..] {
            b"." => normalized.truncate(start),
            b".." => {
                let previous = normalized[..start]
                    .rfind_byte(b'/')
                    .ok_or_raise(|| validation("URL to match has a path that goes above its root"))?;
                normalized.truncate(previous);
            }
            _ => {}
        }
    }
    if normalized.is_empty() {
        normalized.push(b'/');
    }
    normalize_escapes(suffix, &mut normalized)?;

    Ok(Url {
        scheme,
        user,
        host,
        port,
        path_and_suffix: normalized,
    })
}

/// Append the percent-escape normalization of `input` for Git URL matching to `out`.
///
/// Decode escaped unreserved bytes (`%7e` becomes `~`), but keep escaped reserved
/// bytes distinct from their literal forms (`%2f` becomes `%2F`, not `/`).
/// Escape unsafe bytes such as spaces and non-ASCII bytes. All output escapes
/// use uppercase hex, and malformed input escapes are rejected.
fn normalize_escapes(mut input: &[u8], out: &mut BString) -> Result<()> {
    const RESERVED: &[u8] = b":/?#[]@!$&'()*+,;=";
    const UNSAFE: &[u8] = b" <>\"%{}|\\^`";
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    while let Some((&byte, rest)) = input.split_first() {
        let escaped = byte == b'%';
        let byte = if escaped {
            let [high, low, remaining @ ..] = rest else {
                bail!(validation("URL to match has an invalid percent escape"));
            };
            let hex = |b: u8| char::from(b).to_digit(16).map(|digit| digit as u8);
            let byte = hex(*high)
                .zip(hex(*low))
                .map(|(high, low)| high * 16 + low)
                .ok_or_raise(|| validation("URL to match has an invalid percent escape"))?;
            input = remaining;
            byte
        } else {
            input = rest;
            byte
        };

        if !(0x20..0x7f).contains(&byte) || UNSAFE.contains(&byte) || (escaped && RESERVED.contains(&byte)) {
            out.extend_from_slice(&[b'%', HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0xf)]]);
        } else {
            out.push(byte);
        }
    }
    Ok(())
}
