use bstr::{BStr, BString, ByteSlice};
use gix_error::{Result, ResultExt, bail, validation};

use crate::Scheme;

/// The syntax used to interpret an input location.
#[derive(Debug, Clone, Copy)]
pub enum UrlKind {
    /// A URL containing a `scheme://` separator.
    Url,
    /// An SCP-like SSH location such as `user@host:path`.
    Scp,
    /// A local filesystem path.
    Local,
}

impl UrlKind {
    fn as_str(&self) -> &'static str {
        match self {
            UrlKind::Url => "URL",
            UrlKind::Scp => "SCP-like target",
            UrlKind::Local => "local path",
        }
    }
}

pub(crate) enum InputScheme {
    Url { protocol_end: usize },
    Scp { colon: Option<usize> },
    Local,
    RemoteHelper { helper_end: usize },
}

/// Return the length of the leading remote-helper name if `input` uses the `<helper>::<address>` syntax
/// of [`gitremote-helpers`](https://git-scm.com/docs/gitremote-helpers).
pub(crate) fn is_valid_remote_helper_name(input: &[u8]) -> bool {
    input.first().is_some_and(u8::is_ascii_alphanumeric)
        && input[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn find_remote_helper_end(input: &BStr) -> Option<usize> {
    let helper_end = input.find("::")?;
    // Unlike Git, empty helper names are not accepted.
    is_valid_remote_helper_name(&input[..helper_end]).then_some(helper_end)
}

pub(crate) fn find_scheme(input: &BStr) -> InputScheme {
    // Git looks for the `<helper>::<address>` form, which happens before the location is examined as a URL.
    // Hence this has to be checked first as well, as the address of a helper may itself contain `://`.
    if let Some(helper_end) = find_remote_helper_end(input) {
        return InputScheme::RemoteHelper { helper_end };
    }

    // TODO: url's may only contain `:/`, we should additionally check if the characters used for
    //       protocol are all valid
    if let Some(protocol_end) = input.find("://") {
        return InputScheme::Url { protocol_end };
    }

    let Some(first_colon) = input.find_byte(b':') else {
        return InputScheme::Local;
    };
    // Git's `url_is_local_not_ssh()` makes this decision before looking for the SCP separator.
    // A slash after the first colon is not enough by itself: `a:b/c@[::1]:repo` is still SSH.
    // A leading `::` is an empty helper name and must not be mistaken for a virtual drive named `:`.
    let before_colon = &input[..first_colon];
    if before_colon.contains(&b'/')
        || cfg!(windows)
            && (before_colon.contains(&b'\\') || first_colon != 0 && gix_path::is_valid_windows_drive_path(input))
    {
        return InputScheme::Local;
    }

    // Like Git's `host_end()`, the first `@[` or a leading `[` opens a bracketed host, and the separator
    // is the first colon after its closing bracket. Brackets elsewhere do not hide the separator.
    let user_bracket = input.find("@[").map(|at| at + 1);
    let host_end = user_bracket
        .or_else(|| input.starts_with(b"[").then_some(0))
        .and_then(|start| input[start..].find_byte(b']').map(|end| start + end + 1));
    let colon = match host_end {
        Some(end) => input[end..].find_byte(b':').map(|pos| end + pos),
        None => Some(first_colon),
    };

    // A user-qualified bracketed host without a separator is an incomplete SCP target,
    // but an unqualified bracketed literal without one still defaults to a local path.
    if colon.is_some() || user_bracket.is_some() {
        InputScheme::Scp { colon }
    } else {
        InputScheme::Local
    }
}

/// Parse remote-helper syntax like `codecommit::eu-central-1://repository`, with `helper_end` pointing at the first
/// colon. This is only for the `<helper>::<address>` form; `<helper>://<address>` is parsed as a URL instead.
pub(crate) fn remote_helper(input: &BStr, helper_end: usize) -> crate::Url {
    let helper = input[..helper_end]
        .to_str()
        .expect("remote helper names consist of ASCII characters only");
    crate::Url {
        serialize_alternative_form: true,
        path_with_percent_escapes: None,
        // `ext` is special because callers need to know that its address is an executable command line.
        scheme: if helper == "ext" {
            Scheme::Ext
        } else {
            Scheme::Helper(helper.to_owned())
        },
        user: None,
        password: None,
        host: None,
        port: None,
        // The address is only meaningful to the helper program, so it's kept verbatim.
        path: input[helper_end + "::".len()..].into(),
    }
}

pub(crate) fn url(input: &BStr, protocol_end: usize) -> Result<crate::Url> {
    const MAX_LEN: usize = 1024;
    let input_after_protocol = &input[protocol_end + "://".len()..];
    let scheme = &input[..protocol_end];
    let is_http = scheme == "http" || scheme == "https";
    let authority_len = crate::simple_url::authority_end(input_after_protocol, is_http);
    if authority_len > MAX_LEN || protocol_end > MAX_LEN {
        let diagnostic = diagnostic_input(input);
        let truncated_url = &diagnostic[..(protocol_end + "://".len() + MAX_LEN).min(diagnostic.len())];
        bail!(
            "The host portion of the URL is too long ({} bytes shown, {} bytes total)"
                .validation()
                .with_input(truncated_url),
            truncated_url.len(),
            input.len(),
        );
    }
    let (input, url) = input_to_utf8_and_url(input, UrlKind::Url)?;
    if url.scheme == "ext" {
        return Ok(crate::Url {
            serialize_alternative_form: true,
            path_with_percent_escapes: None,
            scheme: Scheme::Ext,
            user: None,
            password: None,
            host: None,
            port: None,
            // Git passes the entire URL where git-remote-ext expects its command line. Keeping it verbatim makes
            // `ext::ext://...` serialization preserve that argument while normalizing all uses to `Scheme::Ext`.
            path: input.into(),
        });
    }
    let scheme = Scheme::from(url.scheme.as_str());

    if matches!(scheme, Scheme::Git | Scheme::Ssh) && url.path.is_empty() {
        bail!(
            "{} does not specify a path to a repository"
                .validation()
                .with_input(diagnostic_input(input.as_bytes())),
            UrlKind::Url.as_str()
        );
    }

    // Normalize empty path to "/" for http/https URLs only
    let path: BString = if url.path.is_empty() && matches!(scheme, Scheme::Http | Scheme::Https) {
        "/".into()
    } else if matches!(scheme, Scheme::Ssh | Scheme::Git) && url.path.starts_with("/~") {
        // For SSH and Git protocols, strip leading '/' from paths starting with '~'
        // e.g., "ssh://host/~repo" -> path is "~repo", not "/~repo"
        url.path[1..].into()
    } else {
        url.path.into()
    };

    let port = url.port;

    // SSH ignores an empty port, but retains brackets around the host.
    let host = if scheme == Scheme::Ssh {
        url.host.map(|mut h| {
            if h.starts_with('[') {
                if h.ends_with("]:") {
                    h.pop();
                }
            } else if h.ends_with(':') && h.bytes().filter(|&c| c == b':').take(2).count() == 1 {
                h.pop();
            }
            h
        })
    } else {
        url.host
    };
    let path_with_percent_escapes = url.path_with_percent_escapes.map(Into::into);
    Ok(crate::Url {
        serialize_alternative_form: false,
        path_with_percent_escapes,
        scheme,
        user: url.username,
        password: url.password,
        host,
        port,
        path,
    })
}

pub(crate) fn scp(input: &BStr, colon: Option<usize>) -> Result<crate::Url> {
    let input = input_to_utf8(input, UrlKind::Scp)?;

    let Some(colon) = colon.filter(|&pos| pos + 1 < input.len()) else {
        bail!(
            "{} does not specify a path to a repository"
                .validation()
                .with_input(diagnostic_input(input.as_bytes())),
            UrlKind::Scp.as_str()
        );
    };
    let (host, path) = (&input[..colon], &input[colon + 1..]);

    // The path returned by the parsed url often has the wrong number of leading `/` characters but
    // should never differ in any other way (ssh URLs should not contain a query or fragment part).
    // To avoid the various off-by-one errors caused by the `/` characters, we keep using the path
    // determined above and can therefore skip parsing it here as well.
    // Split at the last `@`, just as OpenSSH does. Feeding the user through URL parsing would mistake `:` for a
    // password delimiter even though SCP-like syntax cannot represent passwords.
    let (user, host) = host
        .rsplit_once('@')
        .map_or((None, host), |(user, host)| (Some(user.to_owned()), host));
    // In SCP-like syntax `%` is literal host data, but the synthesized URL parser treats it as an escape introducer.
    let url_string = format!("ssh://{}", host.replace('%', "%25"));
    let url = crate::simple_url::ParsedUrl::parse(&url_string).or_raise(|| {
        validation(format!("{} can not be parsed as valid URL", UrlKind::Scp.as_str()))
            .with_input(diagnostic_input(input.as_bytes()))
    })?;
    if url.port.is_some() {
        // A slash in malformed bracketed input can make the URL parser interpret part of the host as a port.
        // SCP-like form cannot serialize a port separately, so don't return a URL with an unserializable relative path.
        bail!(validation("SCP-like target cannot specify a port").with_input(diagnostic_input(input.as_bytes())));
    }

    // For SCP-like SSH URLs, strip leading '/' from paths starting with '/~'
    // e.g., "user@host:/~repo" -> path is "~repo", not "/~repo"
    let path = if path.starts_with("/~") { &path[1..] } else { path };

    let port = url.port;

    let host = url.host;

    Ok(crate::Url {
        serialize_alternative_form: true,
        path_with_percent_escapes: None,
        scheme: Scheme::from(url.scheme.as_str()),
        user,
        password: None,
        host,
        port,
        path: path.into(),
    })
}

pub(crate) fn file_url(input: &BStr, protocol_colon: usize) -> Result<crate::Url> {
    let input = input_to_utf8(input, UrlKind::Url)?;
    let input_after_protocol = &input[protocol_colon + "://".len()..];

    let Some(first_slash) = input_after_protocol
        .find('/')
        .or_else(|| cfg!(windows).then(|| input_after_protocol.find('\\')).flatten())
    else {
        bail!(
            "{} does not specify a path to a repository"
                .validation()
                .with_input(diagnostic_input(input.as_bytes())),
            UrlKind::Url.as_str()
        );
    };

    // We cannot use the url crate to parse host and path because it special cases Windows
    // driver letters. With the url crate an input of `file://x:/path/to/git` is parsed as empty
    // host and with `x:/path/to/git` as path. This behavior is wrong for Git which only follows
    // that rule on Windows and parses `x:` as host on Unix platforms. Additionally, the url crate
    // does not account for Windows special UNC path support.

    // TODO: implement UNC path special case
    let windows_special_path = if cfg!(windows) {
        // Inputs created via url::Url::from_file_path contain an additional `/` between the
        // protocol and the absolute path. Make sure we ignore that first slash character to avoid
        // producing invalid paths.
        let input_after_protocol = if first_slash == 0 {
            &input_after_protocol[1..]
        } else {
            input_after_protocol
        };
        // parse `file://x:/path/to/git` as explained above
        if gix_path::windows_drive_prefix(input_after_protocol.as_bytes().as_bstr()).is_some() {
            Some(input_after_protocol)
        } else {
            None
        }
    } else {
        None
    };

    let host = if windows_special_path.is_some() || first_slash == 0 {
        // `file:///path/to/git` or a windows special case was triggered
        None
    } else {
        // `file://host/path/to/git`
        Some(&input_after_protocol[..first_slash])
    };

    // default behavior on Unix platforms and if no Windows special case was triggered
    let path = windows_special_path.unwrap_or(&input_after_protocol[first_slash..]);

    Ok(crate::Url {
        serialize_alternative_form: false,
        host: host.map(Into::into),
        ..local(path.into())?
    })
}

pub(crate) fn local(input: &BStr) -> Result<crate::Url> {
    if input.is_empty() {
        bail!(
            "{} is empty and does not specify a path to a repository"
                .validation()
                .with_input(diagnostic_input(input.as_bytes())),
            UrlKind::Local.as_str(),
        );
    }

    Ok(crate::Url {
        serialize_alternative_form: true,
        path_with_percent_escapes: None,
        scheme: Scheme::File,
        password: None,
        user: None,
        host: None,
        port: None,
        path: input.to_owned(),
    })
}

fn input_to_utf8(input: &BStr, kind: UrlKind) -> Result<&str> {
    let kind = kind.as_str();
    std::str::from_utf8(input)
        .or_raise(|| validation(format!("{kind} is not valid UTF-8")).with_input(diagnostic_input(input.as_bytes())))
}

fn input_to_utf8_and_url(input: &BStr, kind: UrlKind) -> Result<(&str, crate::simple_url::ParsedUrl)> {
    let input = input_to_utf8(input, kind)?;
    crate::simple_url::ParsedUrl::parse(input)
        .map(|url| (input, url))
        .or_raise(|| {
            validation(format!("{} can not be parsed as valid URL", kind.as_str()))
                .with_input(diagnostic_input(input.as_bytes()))
        })
}

/// Malformed URLs cannot reliably be parsed for redaction, so omit inputs that could contain user information.
fn diagnostic_input(input: &[u8]) -> &[u8] {
    if input.find(b"://").is_some() && input.contains(&b'@') {
        b"<redacted URL>"
    } else {
        input
    }
}
