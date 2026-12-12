use std::{
    io,
    io::{Read, Write},
    sync::{
        Arc,
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::Duration,
};

use bstr::ByteSlice;
use curl::easy::{Auth, Easy2};
use gix_error::{ClassificationMarker, Error, ErrorExt, OptionExt, Result, ResultExt, message};
use gix_utils::io::pipe;
use parking_lot::Mutex;

use crate::client::blocking_io::http::{
    self,
    curl::curl_is_retryable,
    options::{FollowRedirects, HttpVersion, ProxyAuthMethod, SslVersion},
    redirect::{self, Action as RedirectAction},
    traits::PostBodyDataKind,
};

fn classify_curl(err: curl::Error) -> Error {
    if curl_is_retryable(&err) {
        Error::from_error(ClassificationMarker::with_source(gix_error::Class::Retryable, err))
    } else {
        Error::from_error(err)
    }
}

macro_rules! curl {
    ($expr:expr) => {
        $expr
            .map_err(classify_curl)
            .or_raise(|| message("Curl operation failed"))?
    };
}

enum StreamOrBuffer {
    Stream(pipe::Reader),
    Buffer(std::io::Cursor<Vec<u8>>),
}

/// Shared output for the redirected base URL of the active request.
///
/// Before request setup calls `track_redirects()`, this points to a private `None` value created by `Default`.
/// During a request it points to the worker-shared output, allowing redirect headers observed by curl callbacks to
/// update the transport-visible base URL before `perform()` returns.
type SharedRedirectedBaseUrl = Arc<Mutex<Option<String>>>;

struct ProxyAuthFailure {
    error: io::Error,
    rewind_allowed: bool,
}

#[derive(Default)]
struct Handler {
    /// Sends response headers to the consumer until the request finishes or an error is reported.
    send_header: Option<pipe::Writer>,
    /// Sends response body chunks to the consumer until the request finishes or an error is reported.
    send_data: Option<pipe::Writer>,
    /// Provides the optional upload body to curl, either streamed from the caller or buffered for known-size uploads.
    receive_body: Option<StreamOrBuffer>,
    /// The I/O failure that made a callback abort the active transfer.
    io_error: Option<io::Error>,
    /// `true` once the status line of the current response header block was parsed.
    checked_status: bool,
    /// Status code of the current response header block, used to associate following headers with redirects.
    current_status: Option<usize>,
    /// Challenges from the current 401 response, sent together with its error after all headers arrive.
    authentication: crate::client::AuthenticationRequired,
    /// Whether the previous header was an authentication challenge, so an obsolete folded header line,
    /// one beginning with a space or tab to continue the previous header's value, can be appended to it.
    continuing_authentication_header: bool,
    /// Last non-success status reported to the caller, or `200` for a successful transfer.
    last_status: usize,
    /// The error for the current 407 response, which curl may still answer by retrying with proxy credentials.
    proxy_auth_failure: Option<ProxyAuthFailure>,
    /// After a 407, candidate headers stay here until curl delivers their body or succeeds.
    /// This keeps successful CONNECT headers out of the origin response following them.
    retried_headers: Option<Vec<u8>>,
    /// Rewinding can never authorize an upload after a redirect, even if its trailers resemble another response.
    saw_redirect: bool,
    /// Redirect policy configured for the current request sequence.
    follow: FollowRedirects,
    /// Per-request redirect behavior.
    redirect_action: RedirectAction,
    /// URL curl is currently requested to fetch, including any previously published redirect target.
    request_url: String,
    /// Caller-provided base URL used to derive the transport-visible base URL after redirects.
    base_url: String,
    redirected_base_url: SharedRedirectedBaseUrl,
}

impl Handler {
    fn reset(&mut self) {
        self.io_error = None;
        self.checked_status = false;
        self.current_status = None;
        self.authentication.www_authenticate.clear();
        self.continuing_authentication_header = false;
        self.last_status = 0;
        self.proxy_auth_failure = None;
        self.retried_headers = None;
        self.saw_redirect = false;
        self.follow = FollowRedirects::default();
        self.redirect_action = RedirectAction::Stop;
    }

    fn transfer_error(&mut self, err: curl::Error) -> io::Error {
        match self.io_error.take() {
            Some(source) => io::Error::new(source.kind(), source.and_raise(err)),
            None => io::Error::new(
                if curl_is_retryable(&err) {
                    io::ErrorKind::ConnectionReset
                } else {
                    io::ErrorKind::Other
                },
                err,
            ),
        }
    }

    /// Report a pending 407 once curl delivers its body or finishes, as curl skips the body of a response it retries.
    fn report_proxy_auth_failure(&mut self) {
        if let Some((failure, writer)) = self.proxy_auth_failure.take().zip(self.send_header.as_mut()) {
            writer.channel.send(Err(failure.error)).ok();
        }
    }

    fn forward_header(&mut self, data: &[u8]) -> bool {
        if let Some(headers) = self.retried_headers.as_mut() {
            // Match libcurl's total header limit, including when linked against an older version.
            const MAX_HEADER_BYTES: usize = 300 * 1024;
            if data.len() > MAX_HEADER_BYTES.saturating_sub(headers.len()) {
                self.io_error = Some(io::Error::new(io::ErrorKind::InvalidData, "too many HTTP header bytes"));
                return false;
            }
            headers.extend_from_slice(data);
        } else if let Some(writer) = self.send_header.as_mut() {
            writer.write_all(data).ok();
        }
        true
    }

    fn finish_retried_headers(&mut self) {
        if let Some((headers, writer)) = self.retried_headers.take().zip(self.send_header.as_mut()) {
            writer.write_all(&headers).ok();
        }
    }

    fn track_redirects(
        &mut self,
        request_url: String,
        base_url: String,
        redirected_base_url: SharedRedirectedBaseUrl,
        redirect_action: RedirectAction,
    ) {
        self.request_url = request_url;
        self.base_url = base_url;
        self.redirected_base_url = redirected_base_url;
        self.redirect_action = redirect_action;
    }

    fn parse_status_inner(data: &[u8]) -> Result<usize> {
        let mut fields = data
            .trim_ascii()
            .split(|b| matches!(b, b' ' | b'\t'))
            .filter(|field| !field.is_empty());
        if !matches!(fields.next(), Some(b"HTTP/1.0" | b"HTTP/1.1" | b"HTTP/2" | b"HTTP/3")) {
            return Err(message("Expected HTTP/<VERSION> STATUS").raise());
        }
        let code = fields
            .next()
            .ok_or_raise(|| message("Expected HTTP/<VERSION> STATUS"))?;
        // Libcurl accepts an HTTP/1.x status code with no space before the reason phrase.
        let code = code
            .get(..3)
            .filter(|prefix| prefix.iter().all(u8::is_ascii_digit))
            .unwrap_or(code);
        let code = std::str::from_utf8(code).or_error()?;
        code.parse::<usize>().or_error()
    }
    fn parse_status(data: &[u8], follow: FollowRedirects) -> Option<(usize, Error)> {
        let valid_end = match follow {
            FollowRedirects::Initial | FollowRedirects::All => 308,
            FollowRedirects::None => 299,
        };
        match Self::parse_status_inner(data) {
            Ok(status) if !(200..=valid_end).contains(&status) => {
                let failure = message!("Received HTTP status {status}");
                let failure = match status {
                    403 => failure.permission_denied_error(),
                    409 => failure.conflict_error(),
                    501 => failure.unsupported_error(),
                    _ => failure.raise(),
                };
                Some((status, failure))
            }
            Ok(_) => None,
            Err(err) => Some((500, err)),
        }
    }

    fn collect_authentication_header(&mut self, data: &[u8]) {
        if matches!(data.first(), Some(b' ' | b'\t')) {
            if self.continuing_authentication_header
                && let Some(value) = self.authentication.www_authenticate.last_mut()
            {
                let continuation = data.trim_ascii();
                if !continuation.is_empty() {
                    if !value.is_empty() {
                        value.push(b' ');
                    }
                    value.extend_from_slice(continuation);
                }
            }
            return;
        }
        self.continuing_authentication_header = false;
        if let Some(colon) = data.find_byte(b':')
            && data[..colon].eq_ignore_ascii_case(b"www-authenticate")
        {
            self.authentication
                .www_authenticate
                .push(data[colon + 1..].trim_ascii().into());
            self.continuing_authentication_header = true;
        }
    }

    /// Record a redirected base URL while curl is still reporting response headers.
    ///
    /// Curl provides the normalized final URL through `effective_url()` only after `perform()` finishes
    /// successfully. Redirected authentication failures need the new base before returning the 401 error so the retry
    /// targets the redirected URL, which means we have to inspect and resolve the raw `Location` header here.
    fn publish_redirect_location(&self, data: &[u8]) {
        if self.redirect_action != RedirectAction::Follow || !self.current_status.is_some_and(is_redirect_status) {
            return;
        }

        let Some((name, value)) = std::str::from_utf8(data).ok().and_then(|line| line.split_once(':')) else {
            return;
        };
        if !name.eq_ignore_ascii_case("location") {
            return;
        }

        let Some(location) = absolute_location(&self.request_url, value.trim()) else {
            return;
        };

        let Ok(new_base_url) = redirect::base_url(&location, &self.base_url, self.request_url.clone()) else {
            return;
        };
        *self.redirected_base_url.lock() = Some(new_base_url);
    }
}

/// Convert a raw `Location` header into the absolute URL curl would eventually follow.
///
/// Unlike reqwest's error path, the curl header callback only gives us the server-provided value. Absolute and
/// scheme-relative locations can be completed directly, while path-only locations must be resolved against the current
/// request URL.
fn absolute_location(request_url: &str, location: &str) -> Option<String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Some(location.to_owned());
    }

    let request_url = gix_url::parse(request_url).ok()?;
    let mut out = format!("{}://", request_url.scheme.as_str());
    if location.starts_with("//") {
        out.push_str(location.trim_start_matches('/'));
        return Some(out);
    }
    out.push_str(request_url.host()?);
    if let Some(port) = request_url.port {
        out.push(':');
        out.push_str(&port.to_string());
    }
    let request_path = request_url.original_path().to_str().ok()?;
    out.push_str(&resolve_location_path(request_path, location));
    Some(out)
}

/// Resolve a path-only `Location` value in `location` against the current `request_path`.
///
/// This mirrors URL redirect resolution for the subset curl does not expose during header processing: root-relative
/// paths, relative paths, and query/fragment-only updates, including normalization of `.` and `..` path segments.
fn resolve_location_path(request_path: &str, location: &str) -> String {
    let (path, suffix) = split_url_path_suffix(location);
    if path.starts_with('/') {
        let mut out = normalize_url_path(path);
        out.push_str(suffix);
        return out;
    }

    let (request_path, _) = split_url_path_suffix(request_path);
    if path.is_empty() {
        let mut out = request_path.to_owned();
        out.push_str(suffix);
        return out;
    }

    let base_dir = request_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut merged = String::new();
    merged.push_str(base_dir);
    merged.push('/');
    merged.push_str(path);
    let mut out = normalize_url_path(&merged);
    out.push_str(suffix);
    out
}

fn split_url_path_suffix(input: &str) -> (&str, &str) {
    input
        .find(['?', '#'])
        .map_or((input, ""), |suffix| input.split_at(suffix))
}

/// Normalize URL path segments while preserving absolute and trailing-slash shape.
fn normalize_url_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing_slash = path.ends_with('/');
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }

    let mut out = String::new();
    if absolute {
        out.push('/');
    }
    out.push_str(&segments.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

impl curl::easy::Handler for Handler {
    fn write(&mut self, data: &[u8]) -> std::result::Result<usize, curl::easy::WriteError> {
        self.report_proxy_auth_failure();
        self.finish_retried_headers();
        drop(self.send_header.take()); // signal header readers to stop trying
        match self.send_data.as_mut() {
            Some(writer) => writer.write_all(data).map(|_| data.len()).or_else(|err| {
                self.io_error = Some(err);
                Ok(0)
            }),
            None => Ok(0), // nothing more to receive, reader is done
        }
    }
    fn read(&mut self, data: &mut [u8]) -> std::result::Result<usize, curl::easy::ReadError> {
        match self.receive_body.as_mut() {
            Some(StreamOrBuffer::Stream(reader)) => reader.read(data),
            Some(StreamOrBuffer::Buffer(cursor)) => cursor.read(data),
            None => Ok(0), // nothing more to read/writer depleted
        }
        .map_err(|err| {
            self.io_error = Some(err);
            curl::easy::ReadError::Abort
        })
    }

    /// Allow one rewind to the start of a buffered upload for each forward-proxy challenge.
    fn seek(&mut self, whence: io::SeekFrom) -> curl::easy::SeekResult {
        let Some(StreamOrBuffer::Buffer(cursor)) = self.receive_body.as_mut() else {
            return curl::easy::SeekResult::CantSeek;
        };
        if whence != io::SeekFrom::Start(0)
            || self.checked_status
            || self.saw_redirect
            // A CONNECT challenge comes before the upload. A 407 inside the tunnel is from the origin.
            || !self.request_url.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
            || !self
                .proxy_auth_failure
                .as_mut()
                .is_some_and(|failure| std::mem::take(&mut failure.rewind_allowed))
        {
            return curl::easy::SeekResult::Fail;
        }
        cursor.set_position(0);
        curl::easy::SeekResult::Ok
    }

    fn header(&mut self, data: &[u8]) -> bool {
        if self.send_header.is_none() {
            return true;
        }
        let header_block_is_done = matches!(data, b"\r\n" | b"\n");
        if header_block_is_done {
            if self.current_status == Some(401)
                && let Some(writer) = self.send_header.as_mut()
            {
                writer
                    .channel
                    .send(Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        std::mem::take(&mut self.authentication),
                    )))
                    .ok();
            }
            self.checked_status = false;
            self.current_status = None;
            self.continuing_authentication_header = false;
            return self.proxy_auth_failure.is_some() || self.forward_header(data);
        }
        if self.checked_status {
            if let Some(failure) = self.proxy_auth_failure.as_mut() {
                if let Some(colon) = data.find_byte(b':')
                    && data[..colon].eq_ignore_ascii_case(b"proxy-authenticate")
                    && !data[colon + 1..].trim_ascii().is_empty()
                {
                    failure.rewind_allowed = true;
                }
                return true;
            }
            self.publish_redirect_location(data);
            if self.current_status == Some(401) {
                self.collect_authentication_header(data);
            } else {
                return self.forward_header(data);
            }
        } else {
            let status = Handler::parse_status_inner(data).ok();
            if let Some(headers) = self.retried_headers.as_mut() {
                // Curl also calls this callback for trailers. Only a status line starts a new response.
                if status.is_none() {
                    return true;
                }
                headers.clear();
            }
            self.checked_status = true;
            self.last_status = 200;
            self.proxy_auth_failure = None;
            self.current_status = status;
            self.authentication.www_authenticate.clear();
            self.continuing_authentication_header = false;
            let err = self.current_status.and_then(|status| {
                self.saw_redirect |= (300..400).contains(&status);
                if self.redirect_action == RedirectAction::RejectConfiguredHeaders && is_redirect_status(status) {
                    Some((
                        status,
                        message("refusing to follow redirect after request headers were configured").raise(),
                    ))
                } else {
                    Handler::parse_status(data, self.follow)
                }
            });
            if let Some((status, err)) = err {
                self.last_status = status;
                let err = io::Error::new(
                    if (500..600).contains(&status) && status != 501 {
                        io::ErrorKind::ConnectionAborted
                    } else {
                        io::ErrorKind::Other
                    },
                    err,
                );
                match status {
                    // A 401 needs its headers before the caller can ask a credential helper for credentials.
                    401 => {}
                    // Curl may retry with proxy credentials, so report 407 only if no new response follows.
                    407 => {
                        self.retried_headers.get_or_insert_with(Vec::new);
                        self.proxy_auth_failure = Some(ProxyAuthFailure {
                            error: err,
                            rewind_allowed: false,
                        });
                    }
                    _ => {
                        if let Some(writer) = self.send_header.as_mut() {
                            writer.channel.send(Err(err)).ok();
                        }
                    }
                }
            }
        }
        true
    }
}

pub struct Request {
    pub url: String,
    pub base_url: String,
    pub headers: curl::easy::List,
    pub upload_body_kind: Option<PostBodyDataKind>,
    pub config: http::Options,
}

pub struct Response {
    pub headers: pipe::Reader,
    pub body: pipe::Reader,
    pub upload_body: pipe::Writer,
}

type Worker = (
    thread::JoinHandle<Result>,
    SyncSender<Request>,
    Receiver<Response>,
    SharedRedirectedBaseUrl,
);

pub fn new() -> Worker {
    let redirected_base_url_shared = Arc::new(Mutex::new(None));
    let redirected_base_url_shared_out = redirected_base_url_shared.clone();
    let (req_send, req_recv) = sync_channel(0);
    let (res_send, res_recv) = sync_channel(0);
    let handle = std::thread::spawn(gix_trace::in_thread(move || -> Result {
        let mut handle = Easy2::new(Handler::default());
        let mut follow = None;

        for Request {
            url,
            base_url,
            mut headers,
            upload_body_kind,
            config:
                http::Options {
                    extra_headers,
                    follow_redirects,
                    low_speed_limit_bytes_per_second,
                    low_speed_time_seconds,
                    connect_timeout,
                    proxy,
                    no_proxy,
                    proxy_fallback,
                    proxy_auth_method,
                    user_agent,
                    proxy_authenticate,
                    verbose,
                    ssl_ca_info,
                    ssl_version,
                    ssl_verify,
                    http_version,
                    backend,
                },
        } in req_recv
        {
            // Clear options from the previous transfer (including proxy credentials) without dropping live connections.
            handle.reset();
            // Don't wait for the possibility of pipelining to become clear; curl still tries to reuse connections.
            curl!(handle.pipewait(false));

            let redirected_base_url = redirected_base_url_shared.lock().clone();
            let effective_url = redirect::swap_tails(redirected_base_url.as_deref(), &base_url, url.clone());
            curl!(handle.url(&effective_url));

            curl!(handle.post(upload_body_kind.is_some()));
            let has_extra_headers = !extra_headers.is_empty();
            for header in extra_headers {
                curl!(headers.append(&header));
            }
            // needed to avoid sending Expect: 100-continue, which adds another response and only CURL wants that
            curl!(headers.append("Expect:"));
            curl!(handle.verbose(verbose));

            let mut ssl_options = curl::easy::SslOpt::new();
            let mut set_ssl_options = false;
            // The static libcurl that `curl-sys` builds has no default CA bundle, so it needs the platform's store.
            // That store takes precedence over `cainfo`, so request it only when no bundle is configured.
            // `libcurl` doesn't use `cainfo` for HTTPS proxies, so always request the platform's store for them.
            if cfg!(feature = "http-client-curl-rust-tls") {
                curl!(handle.proxy_ssl_options(curl::easy::SslOpt::new().native_ca(true)));
                if ssl_ca_info.is_none() {
                    ssl_options.native_ca(true);
                    set_ssl_options = true;
                }
            }
            if let Some(ca_info) = ssl_ca_info {
                curl!(handle.cainfo(ca_info));
            }

            if let Some(ref mut curl_options) = backend.as_ref().and_then(|backend| backend.lock().ok())
                && let Some(opts) = curl_options.downcast_mut::<super::Options>()
                && let Some(enabled) = opts.schannel_check_revoke
            {
                ssl_options.no_revoke(!enabled);
                set_ssl_options = true;
            }
            if set_ssl_options {
                curl!(handle.ssl_options(&ssl_options));
            }

            if let Some(ssl_version) = ssl_version {
                let (min, max) = ssl_version.min_max();
                if min == max {
                    curl!(handle.ssl_version(to_curl_ssl_version(min)));
                } else {
                    curl!(handle.ssl_min_max_version(to_curl_ssl_version(min), to_curl_ssl_version(max)));
                }
            }

            curl!(handle.ssl_verify_peer(ssl_verify));
            curl!(handle.ssl_verify_host(ssl_verify));

            if let Some(http_version) = http_version {
                let version = match http_version {
                    HttpVersion::V1_1 => curl::easy::HttpVersion::V11,
                    HttpVersion::V2 => curl::easy::HttpVersion::V2,
                };
                // Failing to set the version isn't critical, and may indeed fail depending on the version
                // of libcurl we are built against.
                // Furthermore, `git` itself doesn't actually check for errors when configuring curl at all,
                // treating all or most flags as non-critical.
                handle.http_version(version).ok();
            }

            let mut proxy_auth_action = None;
            let proxy_type = if let Some(mut proxy) = proxy {
                let proxy_authenticate = proxy_authenticate.filter(|_| !proxy.is_empty());
                if proxy_authenticate.is_some() {
                    if !proxy.contains("://") {
                        proxy.insert_str(0, "http://");
                    }
                    let mut proxy_url =
                        gix_url::parse(proxy.as_str()).or_raise(|| message("Could not parse proxy URL"))?;
                    // Libcurl gives URL credentials precedence over the helper's username/password options.
                    proxy_url.user = None;
                    proxy_url.password = None;
                    proxy = proxy_url.to_bstring().to_string();
                }
                curl!(handle.proxy(&proxy));
                let proxy_type = if proxy.starts_with("socks5h") {
                    curl::easy::ProxyType::Socks5Hostname
                } else if proxy.starts_with("socks5") {
                    curl::easy::ProxyType::Socks5
                } else if proxy.starts_with("socks4a") {
                    curl::easy::ProxyType::Socks4a
                } else if proxy.starts_with("socks") {
                    curl::easy::ProxyType::Socks4
                } else {
                    curl::easy::ProxyType::Http
                };
                curl!(handle.proxy_type(proxy_type));

                if let Some((obtain_creds_action, authenticate)) = proxy_authenticate {
                    let creds = authenticate.lock().expect("no panics in other threads")(obtain_creds_action)
                        .or_raise(|| message("Could not obtain proxy credentials"))?
                        .expect("action to fetch credentials");
                    match &creds.credentials {
                        gix_sec::identity::Credentials::UsernamePassword { username, password, .. } => {
                            curl!(handle.proxy_username(username));
                            curl!(handle.proxy_password(password));
                        }
                        gix_sec::identity::Credentials::Encoded { .. } => {
                            return Err(
                                message("Pre-encoded credentials are not supported for proxy authentication")
                                    .unsupported_error(),
                            );
                        }
                    }
                    proxy_auth_action = Some((creds.next, authenticate));
                }
                Some(proxy_type)
            } else {
                let scheme = effective_url.split_once("://").map_or("", |(scheme, _)| scheme);
                // Set the proxy even when empty so curl does not consult the environment.
                curl!(handle.proxy(proxy_fallback.for_scheme(scheme).unwrap_or_default()));
                None
            };
            // Likewise, an empty bypass list must override any environment settings.
            let no_proxy = no_proxy.or(proxy_fallback.no_proxy).unwrap_or_default();
            curl!(handle.noproxy(&no_proxy));
            if let Some(user_agent) = user_agent {
                curl!(handle.useragent(&user_agent));
            }
            curl!(handle.transfer_encoding(false));
            if let Some(timeout) = connect_timeout {
                curl!(handle.connect_timeout(timeout));
            }
            {
                let mut auth = Auth::new();
                match proxy_auth_method {
                    ProxyAuthMethod::AnyAuth => auth
                        .basic(true)
                        .digest(true)
                        .digest_ie(true)
                        .gssnegotiate(true)
                        .ntlm(true)
                        .aws_sigv4(true),
                    ProxyAuthMethod::Basic => auth.basic(true),
                    ProxyAuthMethod::Digest => auth.digest(true),
                    ProxyAuthMethod::Negotiate => auth.gssnegotiate(true),
                    ProxyAuthMethod::Ntlm => auth.ntlm(true),
                };
                // This can fail if `libcurl` lacks the method. Then allow none, so requests that use no proxy
                // still work. Git ignores the failure and keeps `libcurl`'s default, Basic.
                if handle.proxy_auth(&auth).is_err() {
                    curl!(handle.proxy_auth(&Auth::new()));
                    if matches!(proxy_type, Some(curl::easy::ProxyType::Http)) {
                        // No HTTP proxy credentials will be used. SOCKS authentication is separate.
                        proxy_auth_action = None;
                    }
                }
            }
            curl!(handle.tcp_keepalive(true));

            if low_speed_time_seconds > 0 && low_speed_limit_bytes_per_second > 0 {
                curl!(handle.low_speed_limit(low_speed_limit_bytes_per_second));
                curl!(handle.low_speed_time(Duration::from_secs(low_speed_time_seconds)));
            }
            let (receive_data, receive_headers, send_body, mut receive_body) = {
                let handler = handle.get_mut();
                let (send, receive_data) = pipe::unidirectional(1);
                handler.send_data = Some(send);
                let (send, receive_headers) = pipe::unidirectional(1);
                handler.send_header = Some(send);
                let (send_body, receive_body) = pipe::unidirectional(0);
                (receive_data, receive_headers, send_body, receive_body)
            };

            let follow = follow.get_or_insert(follow_redirects);
            let may_follow_redirects = matches!(*follow, FollowRedirects::Initial | FollowRedirects::All);
            let redirect_action = RedirectAction::from_request(may_follow_redirects, has_extra_headers);
            {
                let handler = handle.get_mut();
                handler.follow = *follow;
                handler.track_redirects(
                    effective_url.clone(),
                    base_url.clone(),
                    redirected_base_url_shared.clone(),
                    redirect_action,
                );
            }
            curl!(handle.follow_location(redirect_action == RedirectAction::Follow));

            if *follow == FollowRedirects::Initial {
                *follow = FollowRedirects::None;
            }

            if res_send
                .send(Response {
                    headers: receive_headers,
                    body: receive_data,
                    upload_body: send_body,
                })
                .is_err()
            {
                break;
            }

            handle.get_mut().receive_body = Some(match upload_body_kind {
                Some(PostBodyDataKind::Unbounded) | None => StreamOrBuffer::Stream(receive_body),
                Some(PostBodyDataKind::BoundedAndFitsIntoMemory) => {
                    let mut buf = Vec::<u8>::with_capacity(512);
                    receive_body
                        .read_to_end(&mut buf)
                        .or_raise(|| message("Could not finish reading all data to post to the remote"))?;
                    curl!(handle.post_field_size(buf.len() as u64));
                    drop(receive_body);
                    StreamOrBuffer::Buffer(std::io::Cursor::new(buf))
                }
            });
            curl!(handle.http_headers(headers));

            let result = handle.perform();
            let response_code = handle.response_code().ok();
            let final_proxy_failure = response_code == Some(407)
                || (result.is_err() && response_code == Some(0) && handle.http_connectcode().ok() == Some(407));
            let handler = handle.get_mut();
            if final_proxy_failure {
                // With no body, a malformed trailer can resemble a status line to the header callback.
                // Curl's own status is authoritative when the transfer has ended.
                *redirected_base_url_shared.lock() = redirected_base_url;
                handler.last_status = 407;
                handler.retried_headers = None;
                if handler.send_header.is_some() && handler.proxy_auth_failure.is_none() {
                    handler.proxy_auth_failure = Some(ProxyAuthFailure {
                        error: io::Error::other(message("Received HTTP status 407").raise()),
                        rewind_allowed: false,
                    });
                }
            }
            handler.report_proxy_auth_failure();
            if let Err(err) = result {
                let handler = handle.get_mut();
                let err = Err(handler.transfer_error(err));
                handler.reset();

                if let Some((action, authenticate)) = proxy_auth_action {
                    authenticate.lock().expect("no panics in other threads")(action.erase()).ok();
                }
                handler.receive_body.take();
                match (handler.send_header.take(), handler.send_data.take()) {
                    (Some(header), mut data) => {
                        if let Err(TrySendError::Disconnected(err) | TrySendError::Full(err)) =
                            header.channel.try_send(err)
                            && let Some(body) = data.take()
                        {
                            body.channel.try_send(err).ok();
                        }
                    }
                    (None, Some(body)) => {
                        body.channel.try_send(err).ok();
                    }
                    (None, None) => {}
                }
            } else {
                let actual_url = curl!(handle.effective_url()).expect("effective url is present and valid UTF-8");
                if actual_url != effective_url {
                    let new_base_url = redirect::base_url(actual_url, &base_url, url)?;
                    *redirected_base_url_shared.lock() = Some(new_base_url);
                }

                let handler = handle.get_mut();
                handler.finish_retried_headers();
                if let Some((action, authenticate)) = proxy_auth_action {
                    authenticate.lock().expect("no panics in other threads")(if handler.last_status == 200 {
                        action.store()
                    } else {
                        action.erase()
                    })
                    .or_raise(|| message("Could not update proxy credentials"))?;
                }
                handler.reset();
                handler.receive_body.take();
                handler.send_header.take();
                handler.send_data.take();
            }
        }
        Ok(())
    }));
    (handle, req_send, res_recv, redirected_base_url_shared_out)
}

fn to_curl_ssl_version(vers: SslVersion) -> curl::easy::SslVersion {
    use curl::easy::SslVersion::*;
    match vers {
        SslVersion::Default => Default,
        SslVersion::TlsV1 => Tlsv1,
        SslVersion::SslV2 => Sslv2,
        SslVersion::SslV3 => Sslv3,
        SslVersion::TlsV1_0 => Tlsv10,
        SslVersion::TlsV1_1 => Tlsv11,
        SslVersion::TlsV1_2 => Tlsv12,
        SslVersion::TlsV1_3 => Tlsv13,
    }
}

fn is_redirect_status(status: usize) -> bool {
    (300..=308).contains(&status)
}

#[cfg(test)]
mod authentication_tests {
    use curl::easy::Handler as _;
    use std::io::Read;

    #[test]
    fn http_statuses_are_classified_conservatively() {
        use gix_error::Class;
        for (status, expected) in [
            (403, Some(Class::PermissionDenied)),
            (409, Some(Class::Conflict)),
            (501, Some(Class::Unsupported)),
            (400, None),
        ] {
            let response = format!("HTTP/1.1 {status} Response\r\n");
            let (_, err) = super::Handler::parse_status(response.as_bytes(), super::FollowRedirects::None)
                .expect("the status reports a failure");
            assert_eq!(
                err.classify().map(|class| class.class()).collect::<Vec<_>>(),
                expected.into_iter().collect::<Vec<_>>(),
                "known HTTP statuses guide recovery; unknown failures remain unclassified"
            );
        }
    }

    #[test]
    fn only_current_challenges_are_collected_and_continuations_are_unfolded() {
        let (writer, mut reader) = gix_utils::io::pipe::unidirectional(16);
        let mut handler = super::Handler {
            send_header: Some(writer),
            ..Default::default()
        };
        for line in [
            b"HTTP/1.1 200 Connection established\r\n".as_slice(),
            b"WWW-Authenticate: ignored\r\n",
            b"\r\n",
            b"HTTP/1.1 401 Unauthorized\r\n",
            b"wWw-AuThEnTiCaTe: Basic\r\n",
            b"\t realm=\"example\" \r\n",
            b" \t\r\n",
            b"X-Unrelated: ignored\r\n",
            b" continuation-of-unrelated-header\r\n",
            b"WWW-Authenticate: Bearer realm=\"\xff\"\r\n",
            b"\r\n",
        ] {
            assert!(
                handler.header(line),
                "headers are consumed without aborting the transfer"
            );
        }
        let error = reader
            .read_to_end(&mut Vec::new())
            .expect_err("401 is reported after all challenges have arrived");
        let details = error
            .get_ref()
            .and_then(|err| err.downcast_ref::<crate::client::AuthenticationRequired>())
            .expect("the authentication error retains byte-oriented header values");
        assert_eq!(
            details.www_authenticate,
            vec![
                bstr::BString::from(r#"Basic realm="example""#),
                bstr::BString::from(b"Bearer realm=\"\xff\"".as_slice()),
            ],
            "folding only extends its own challenge and earlier header blocks do not contribute hints"
        );
    }
}

#[cfg(test)]
mod absolute_location_tests {
    use super::absolute_location;

    const REQUEST_URL: &str = "http://example.com:8080/original/repo/info/refs?service=git-upload-pack";

    #[test]
    fn keeps_absolute_locations() {
        assert_eq!(
            absolute_location(
                REQUEST_URL,
                "https://redirected.example/repo/info/refs?service=git-upload-pack"
            ),
            Some("https://redirected.example/repo/info/refs?service=git-upload-pack".to_owned()),
            "absolute Location values already contain the authority curl would follow"
        );
    }

    #[test]
    fn uses_request_scheme_for_scheme_relative_locations() {
        assert_eq!(
            absolute_location(
                REQUEST_URL,
                "//redirected.example/repo/info/refs?service=git-upload-pack"
            ),
            Some("http://redirected.example/repo/info/refs?service=git-upload-pack".to_owned()),
            "scheme-relative Location values inherit the scheme of the request URL"
        );
    }

    #[test]
    fn resolves_root_relative_locations() {
        assert_eq!(
            absolute_location(
                REQUEST_URL,
                "/redirected/./repo/../repo/info/refs?service=git-upload-pack"
            ),
            Some("http://example.com:8080/redirected/repo/info/refs?service=git-upload-pack".to_owned()),
            "root-relative Location values keep the request authority and normalize path segments"
        );
    }

    #[test]
    fn resolves_relative_locations_from_the_request_directory() {
        assert_eq!(
            absolute_location(
                REQUEST_URL,
                "../../../redirected/repo/info/refs?service=git-upload-pack"
            ),
            Some("http://example.com:8080/redirected/repo/info/refs?service=git-upload-pack".to_owned()),
            "relative Location values are resolved from the current request directory before normalization"
        );
    }

    #[test]
    fn resolves_query_only_locations_against_the_request_path() {
        assert_eq!(
            absolute_location(REQUEST_URL, "?service=git-receive-pack"),
            Some("http://example.com:8080/original/repo/info/refs?service=git-receive-pack".to_owned()),
            "query-only Location values replace the query while preserving the current request path"
        );
    }

    #[test]
    fn keeps_percent_encoded_separators_in_relative_locations() {
        assert_eq!(
            absolute_location(
                "http://example.com/a%2Fb/info/refs?service=git-upload-pack",
                "../objects/info/packs"
            ),
            Some("http://example.com/a%2Fb/objects/info/packs".to_owned()),
            "relative redirects resolve against the encoded request path"
        );
    }

    #[test]
    fn keeps_percent_encoded_non_separators_in_relative_locations() {
        assert_eq!(
            absolute_location(
                "http://example.com/a%20b/info/refs?service=git-upload-pack",
                "../objects/info/packs"
            ),
            Some("http://example.com/a%20b/objects/info/packs".to_owned()),
            "relative redirects use the original encoded request path"
        );
    }
}

#[cfg(test)]
mod resolve_location_path_tests {
    use super::resolve_location_path;

    const REQUEST_PATH: &str = "/original/repo/info/refs?service=git-upload-pack";

    #[test]
    fn keeps_root_relative_locations_rooted_and_normalized() {
        assert_eq!(
            resolve_location_path(
                REQUEST_PATH,
                "/redirected/./repo/../repo/info/refs?service=git-upload-pack"
            ),
            "/redirected/repo/info/refs?service=git-upload-pack",
            "root-relative Location paths should ignore the request path and normalize their own segments"
        );
    }

    #[test]
    fn resolves_relative_locations_from_the_request_directory() {
        assert_eq!(
            resolve_location_path(
                REQUEST_PATH,
                "../../../redirected/repo/info/refs?service=git-upload-pack"
            ),
            "/redirected/repo/info/refs?service=git-upload-pack",
            "relative Location paths should resolve from the directory containing the current request path"
        );
    }

    #[test]
    fn replaces_query_only_locations_on_the_request_path() {
        assert_eq!(
            resolve_location_path(REQUEST_PATH, "?service=git-receive-pack"),
            "/original/repo/info/refs?service=git-receive-pack",
            "query-only Location values should preserve the current path and replace only the query"
        );
    }

    #[test]
    fn replaces_fragment_only_locations_on_the_request_path() {
        assert_eq!(
            resolve_location_path(REQUEST_PATH, "#advertisement"),
            "/original/repo/info/refs#advertisement",
            "fragment-only Location values should preserve the current path and replace the query with the fragment"
        );
    }

    #[test]
    fn strips_request_query_before_resolving_relative_locations() {
        assert_eq!(
            resolve_location_path(REQUEST_PATH, "../objects/info/packs"),
            "/original/repo/objects/info/packs",
            "relative Location paths should resolve against the request path without its existing query"
        );
    }
}

#[cfg(test)]
mod tests {
    use curl::easy::Handler as _;

    use super::{FollowRedirects, Handler, StreamOrBuffer, io, pipe};

    #[test]
    fn malformed_statuses_preserve_native_errors() {
        let (utf8_status, utf8_error) =
            Handler::parse_status(b"HTTP/1.1 \xff", FollowRedirects::None).expect("a non-UTF-8 status is rejected");
        let (number_status, number_error) =
            Handler::parse_status(b"HTTP/1.1 invalid", FollowRedirects::None).expect("a nonnumeric status is rejected");
        assert!(
            utf8_error.downcast_any_ref::<std::str::Utf8Error>().is_some(),
            "status decoding retains its native UTF-8 error"
        );
        assert!(
            number_error.downcast_any_ref::<std::num::ParseIntError>().is_some(),
            "status parsing retains its native numeric error"
        );
        for (status, err) in [(utf8_status, utf8_error), (number_status, number_error)] {
            assert_eq!(status, 500, "malformed statuses use the existing server-error fallback");
            let sources: Vec<_> = err.iter_errors_with_locations().collect();
            assert_eq!(sources.len(), 1, "propagation adds no diagnostic frames");
            assert_eq!(
                sources[0].location().expect("the parser error was raised").file(),
                file!(),
                "native parser errors capture their caller before propagation"
            );
        }
    }

    #[test]
    fn recognizes_status_lines_with_or_without_a_reason_phrase() -> gix_testtools::TestResult {
        for line in [b"HTTP/1.1 307\r\n".as_slice(), b"HTTP/1.1 307Redirect\r\n"] {
            assert_eq!(
                Handler::parse_status_inner(line)?,
                307,
                "recognize redirects libcurl accepts without a space after the status code"
            );
        }
        Ok(())
    }

    #[test]
    fn aborted_uploads_preserve_the_callback_error() -> gix_testtools::TestResult {
        let (writer, reader) = pipe::unidirectional(1);
        writer
            .channel
            .send(Err(io::Error::other(gix_error::ClassificationMarker::with_source(
                gix_error::Class::Retryable,
                gix_error::not_found("custom upload source is unavailable"),
            ))))?;
        let mut handler = Handler {
            receive_body: Some(StreamOrBuffer::Stream(reader)),
            ..Default::default()
        };
        assert!(handler.read(&mut [0]).is_err(), "the callback aborts the transfer");
        // CURLE_ABORTED_BY_CALLBACK is the error curl returns after ReadError::Abort.
        let err = gix_error::Error::from_error(handler.transfer_error(curl::Error::new(42)));
        insta::assert_debug_snapshot!(err, "the custom upload source retains its retry policy", @"
        Custom {
            kind: Other,
            error: [42] Operation was aborted by an application callback
            
            Caused by:
                0: I/O error (Other)
                1: custom upload source is unavailable,
        }
        ");
        assert!(err.can_retry(), "the custom upload source retains its retry policy");
        assert!(err.is_not_found(), "other callback classifications survive too");
        assert!(err.downcast_any_ref::<curl::Error>().is_some());
        assert!(handler.io_error.is_none(), "a later request cannot reuse this failure");
        Ok(())
    }

    #[test]
    fn failed_download_writes_preserve_the_pipe_error() {
        let (writer, reader) = pipe::unidirectional(1);
        drop(reader);
        let mut handler = Handler {
            send_data: Some(writer),
            ..Default::default()
        };
        assert_eq!(handler.write(b"response").expect("short writes abort curl"), 0);
        // CURLE_WRITE_ERROR is the error curl returns after a short callback write.
        let err = handler.transfer_error(curl::Error::new(23));
        insta::assert_debug_snapshot!(err, "failed download writes preserve the pipe error", @"
        Custom {
            kind: BrokenPipe,
            error: [23] Failed writing received data to disk/application
            
            Caused by:
                0: I/O error (BrokenPipe)
                1: sending on a closed channel,
        }
        ");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert!(gix_error::classify(&err).can_retry_lenient());
    }
}
