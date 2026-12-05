//! Match URL-scoped credential configuration against a remote URL.

use bstr::{BStr, BString, ByteSlice, ByteVec};
use gix_error::{Result, ensure, validation};
use gix_url::{Scheme, Url, matching};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

/// Prepare a remote URL for matching `credential.<url>` subsections and track any configured username.
///
/// The normalized lookup uses the original credential fields. A literal fallback, when needed,
/// uses the current fields, which can include a username set by an earlier subsection.
pub struct UrlMatcher {
    fields: Fields,
    normalized: Option<matching::Url>,
    local_path: Option<BString>,
}

impl UrlMatcher {
    /// Prepare a parsed transport URL for matching. Use [`Self::from_url()`] if you have the original
    /// URL bytes: transport parsing can discard spelling that matters to the credential fallback,
    /// such as HTTP host case and explicitly written default ports.
    ///
    /// For local transport paths, also accept literal local path subsections as a Gitoxide extension.
    pub fn new(url: &Url) -> Result<Self> {
        let path = url.original_path();
        let mut fields = Fields {
            protocol: Some(url.scheme.as_str().into()),
            host: url.host().map(|host| {
                let host = match url.port {
                    Some(port) => format!("{host}:{port}").into(),
                    None => BString::from(host),
                };
                if matches!(url.scheme, Scheme::Http | Scheme::Https | Scheme::File) {
                    decode(&host)
                } else {
                    host
                }
            }),
            username: url.user().map(BString::from),
            path: credential_path(path, path != url.path.as_bstr()),
        };
        let local = url.scheme == Scheme::File && url.serialize_alternative_form && url.host().is_none();
        if url.scheme == Scheme::File && !local && fields.host.is_none() {
            fields.host = Some(BString::default());
        }
        ensure!(
            fields.is_valid() && url.password().is_none_or(|password| !password.contains(['\0', '\n'])),
            validation("Invalid credential URL component")
        );
        Ok(Self::from_fields(fields, local.then(|| url.path.clone())))
    }

    /// Prepare a full credential URL in its original spelling, without transport parsing.
    ///
    /// A non-empty `scheme://` is required, but the host can be empty. Invalid escapes are
    /// retained literally, as in Git's credential URL parser. Newlines and NUL bytes are rejected.
    pub fn from_url(url: &BStr) -> Result<Self> {
        let fields = Fields::parse(url, false)?;
        Ok(Self::from_fields(fields, None))
    }

    fn from_fields(fields: Fields, local_path: Option<BString>) -> Self {
        // Git normalizes the URL reconstructed from credential fields, not the transport spelling.
        let normalized = matching::Url::parse(fields.to_url()).ok();
        Self {
            fields,
            normalized,
            local_path,
        }
    }

    /// Return whether the raw subsection `pattern` applies to this credential URL.
    ///
    /// If the pattern cannot be normalized, Git compares its decoded fields literally.
    /// In that fallback, omitted components, such as the host in `https://` or the scheme in
    /// `example.com`, impose no constraint; a specified path must match exactly.
    pub fn matches(&self, pattern: &BStr) -> bool {
        match matching::Pattern::parse(pattern) {
            Ok(pattern) => self.normalized.as_ref().is_some_and(|url| pattern.matches(url)),
            Err(_) => {
                Fields::parse(pattern, true).is_ok_and(|want| want.matches(&self.fields))
                    || self.local_path.as_ref().is_some_and(|path| {
                        fn trim(path: &[u8]) -> &[u8] {
                            if path == b"/" {
                                path
                            } else {
                                path.strip_suffix(b"/").unwrap_or(path)
                            }
                        }
                        gix_url::parse(pattern).is_ok_and(|pattern| {
                            pattern.scheme == Scheme::File
                                && pattern.host().is_none()
                                && trim(&pattern.path) == trim(path)
                        })
                    })
            }
        }
    }

    /// Set a username selected by configuration on the literal lookup fields, without changing the
    /// normalized lookup computed at construction.
    pub fn set_username(&mut self, username: impl Into<BString>) {
        self.fields.username = Some(username.into());
    }
}

struct Fields {
    protocol: Option<BString>,
    host: Option<BString>,
    username: Option<BString>,
    path: Option<BString>,
}

impl Fields {
    fn parse(input: &BStr, partial: bool) -> Result<Self> {
        ensure!(!input.contains(&0), validation("Credential URL contains a NUL byte"));
        let (protocol, remainder) = match input.split_once_str(b"://") {
            Some((protocol, remainder)) => ((!protocol.is_empty()).then(|| protocol.into()), remainder),
            None => (None, input.as_bytes()),
        };
        ensure!(
            partial || protocol.is_some(),
            validation("Credential URL has no scheme")
        );
        let (authority, tail) = remainder.split_at(
            remainder
                .iter()
                .position(|&b| matches!(b, b'/' | b'?' | b'#'))
                .unwrap_or(remainder.len()),
        );
        let (username, host) = match authority.split_once_str(b"@") {
            Some((user_info, host)) => {
                let username = match user_info.split_once_str(b":") {
                    Some((username, password)) => {
                        ensure!(
                            !decode(password).contains(&b'\n'),
                            validation("Credential URL contains a newline")
                        );
                        username
                    }
                    None => user_info,
                };
                (Some(decode(username)), host)
            }
            None => (None, authority),
        };
        let fields = Self {
            protocol,
            host: (!partial || !host.is_empty()).then(|| decode(host)),
            username,
            path: credential_path(tail.as_bstr(), true),
        };
        ensure!(fields.is_valid(), validation("Invalid credential URL component"));
        Ok(fields)
    }

    fn is_valid(&self) -> bool {
        [&self.protocol, &self.host, &self.username, &self.path]
            .into_iter()
            .flatten()
            .all(|field| !field.iter().any(|&b| matches!(b, 0 | b'\n')))
    }

    fn matches(&self, have: &Self) -> bool {
        [
            (&self.protocol, &have.protocol),
            (&self.host, &have.host),
            (&self.username, &have.username),
            (&self.path, &have.path),
        ]
        .into_iter()
        .all(|(wanted, have)| wanted.is_none() || wanted == have)
    }

    fn to_url(&self) -> BString {
        const USER: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
        const PATH: &AsciiSet = &USER.remove(b'/');
        const HOST: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b':')
            .remove(b'[')
            .remove(b']');
        let mut out = self.protocol.clone().unwrap_or_default();
        out.push_str(b"://");
        if let Some(user) = self.username.as_ref().filter(|user| !user.is_empty()) {
            out.extend(percent_encode(user, USER).flat_map(str::bytes));
            out.push(b'@');
        }
        if let Some(host) = &self.host {
            out.extend(percent_encode(host, HOST).flat_map(str::bytes));
        }
        if let Some(path) = &self.path {
            out.push(b'/');
            out.extend(percent_encode(path, PATH).flat_map(str::bytes));
        }
        out
    }
}

fn credential_path(path: &BStr, encoded: bool) -> Option<BString> {
    let path = path.trim_start_with(|b| b == '/');
    if path.is_empty() {
        return None;
    }
    let mut path = if encoded { decode(path) } else { path.into() };
    while path.len() > 1 && path.ends_with(b"/") {
        path.pop();
    }
    Some(path)
}

fn decode(input: &[u8]) -> BString {
    // Git's url_decode_mem() preserves everything before the first colon and leaves %00 literal.
    let (prefix, rest) = input.split_at(input.find_byte(b':').unwrap_or(0));
    let mut out = BString::from(prefix);
    for byte in percent_decode(rest) {
        if byte == 0 {
            out.push_str(b"%00");
        } else {
            out.push(byte);
        }
    }
    out
}
