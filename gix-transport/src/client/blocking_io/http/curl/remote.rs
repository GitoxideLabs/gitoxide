use std::{
    io,
    io::{Read, Write},
    sync::{
        Arc,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::Duration,
};

use bstr::ByteSlice;
use curl::{
    easy::{Auth, Easy2},
    multi::{Easy2Handle, Multi},
};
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

type SharedRedirectedBaseUrl = Arc<Mutex<Option<String>>>;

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
    /// Redirect policy configured for the current request sequence.
    follow: FollowRedirects,
    /// Per-request redirect behavior.
    redirect_action: RedirectAction,
    /// The first body chunk is waiting for the worker to publish curl's effective URL.
    paused: bool,
}

impl Handler {
    fn reset(&mut self) {
        self.io_error = None;
        self.checked_status = false;
        self.current_status = None;
        self.authentication.www_authenticate.clear();
        self.continuing_authentication_header = false;
        self.last_status = 0;
        self.follow = FollowRedirects::default();
        self.redirect_action = RedirectAction::Stop;
        self.paused = false;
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

    fn parse_status_inner(data: &[u8]) -> Result<usize> {
        let code = data
            .split(|b| *b == b' ')
            .nth(1)
            .ok_or_raise(|| message("Expected HTTP/<VERSION> STATUS"))?;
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

    fn finish_headers(&mut self) {
        if let Some(writer) = self.send_header.take()
            && self.last_status == 401
        {
            writer
                .channel
                .send(Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    std::mem::take(&mut self.authentication),
                )))
                .ok();
        }
    }
}

impl curl::easy::Handler for Handler {
    fn write(&mut self, data: &[u8]) -> std::result::Result<usize, curl::easy::WriteError> {
        if self.send_header.is_some() {
            self.paused = true;
            return Err(curl::easy::WriteError::Pause);
        }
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

    fn header(&mut self, data: &[u8]) -> bool {
        if self.send_header.is_none() {
            return true;
        }
        let header_block_is_done = matches!(data, b"\r\n" | b"\n");
        if header_block_is_done {
            if self.current_status != Some(401)
                && let Some(writer) = self.send_header.as_mut()
            {
                writer.write_all(data).ok();
            }
            self.checked_status = false;
            self.current_status = None;
            self.continuing_authentication_header = false;
            return true;
        }
        if self.checked_status {
            if self.current_status == Some(401) {
                self.collect_authentication_header(data);
            } else if let Some(writer) = self.send_header.as_mut() {
                writer.write_all(data).ok();
            }
        } else if data
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"HTTP/"))
        {
            // Curl also delivers trailers here. Only a new response supersedes completed challenges.
            self.checked_status = true;
            self.last_status = 200;
            self.current_status = Handler::parse_status_inner(data).ok();
            self.authentication.www_authenticate.clear();
            self.continuing_authentication_header = false;
            let err = self.current_status.and_then(|status| {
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
                // A 401 needs its headers before the caller can ask a credential helper for credentials.
                if status != 401
                    && let Some(writer) = self.send_header.as_mut()
                {
                    writer
                        .channel
                        .send(Err(io::Error::new(
                            if (500..600).contains(&status) && status != 501 {
                                io::ErrorKind::ConnectionAborted
                            } else {
                                io::ErrorKind::Other
                            },
                            err,
                        )))
                        .ok();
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
        let multi = Multi::new();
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

            // The caller selected headers for this exact URL. A previous transfer must never retarget it.
            *redirected_base_url_shared.lock() = None;
            curl!(handle.url(&url));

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
                let scheme = url.split_once("://").map_or("", |(scheme, _)| scheme);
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
                handler.redirect_action = redirect_action;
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

            let mut transfer = multi.add2(handle).or_error()?;
            let result = perform(&multi, &mut transfer, &url, &base_url, &redirected_base_url_shared);
            handle = multi.remove2(transfer).or_error()?;
            if let Err(err) = result {
                let handler = handle.get_mut();
                handler.reset();

                if let Some((action, authenticate)) = proxy_auth_action {
                    authenticate.lock().expect("no panics in other threads")(action.erase()).ok();
                }
                handler.receive_body.take();
                // Queue the failure after any pending bytes so a full pipe cannot turn it into clean EOF.
                let pending = match handler.send_header.take() {
                    Some(header) => header.channel.send(Err(err)).err().map(|err| err.0),
                    None => Some(Err(err)),
                };
                if let (Some(err), Some(body)) = (pending, handler.send_data.take()) {
                    body.channel.send(err).ok();
                }
            } else {
                let handler = handle.get_mut();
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
                handler.send_data.take();
            }
        }
        Ok(())
    }));
    (handle, req_send, res_recv, redirected_base_url_shared_out)
}

// The multi API lets us read the effective URL between callbacks without buffering the response body.
fn perform(
    multi: &Multi,
    transfer: &mut Easy2Handle<Handler>,
    url: &str,
    base_url: &str,
    redirected_base_url: &SharedRedirectedBaseUrl,
) -> io::Result<()> {
    loop {
        let done = multi.perform().map_err(io::Error::other)? == 0;
        let mut result = None;
        if done {
            multi.messages(|msg| result = msg.result_for2(transfer));
        }

        let handler = transfer.get_ref();
        // A body failure does not invalidate completed final headers. An intermediate redirect isn't final.
        let final_headers = !handler.checked_status
            && (handler.last_status == 401
                || (done && matches!(transfer.response_code().map_err(io::Error::other)?, 200..=299 | 400..=599)));
        if handler.send_header.is_some() && (handler.paused || final_headers || matches!(result, Some(Ok(())))) {
            let actual_url = transfer
                .effective_url()
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("Missing effective URL"))?;
            if actual_url != url {
                let base = redirect::base_url(actual_url, base_url, url.to_owned()).map_err(io::Error::other)?;
                *redirected_base_url.lock() = Some(base);
            }
            // Both header EOF and a 401 can cause the caller to select credentials for the next request.
            let handler = transfer.get_mut();
            handler.finish_headers();
            // A stream reset can complete the transfer in the same call that paused the first write.
            if handler.paused && !done {
                transfer
                    .unpause_write()
                    .map_err(|err| transfer.get_mut().transfer_error(err))?;
                continue;
            }
        }
        if done {
            return result
                .expect("one completion message for the only active transfer")
                .map_err(|err| transfer.get_mut().transfer_error(err));
        }
        if multi.wait(&mut [], Duration::from_secs(1)).map_err(io::Error::other)? == 0 {
            // With no sockets (e.g. during DNS resolution), curl_multi_wait can return immediately.
            let backoff = Duration::from_millis(10);
            let timeout = multi.get_timeout().map_err(io::Error::other)?.unwrap_or(backoff);
            thread::sleep(timeout.min(backoff));
        }
    }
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
        handler.finish_headers();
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
    fn a_paused_body_does_not_mask_the_completion_error() -> gix_error::TestResult {
        let (writer, _headers) = pipe::unidirectional(1);
        let mut handler = Handler {
            send_header: Some(writer),
            ..Default::default()
        };
        // Model the first body callback and completion in one multi.perform() without racing an HTTP/2 reset.
        assert!(
            matches!(handler.write(b"body"), Err(curl::easy::WriteError::Pause)),
            "the first body write waits for header publication"
        );
        let mut handle = curl::easy::Easy2::new(handler);
        let url = "unsupported://localhost/";
        handle.url(url)?;
        let multi = curl::multi::Multi::new();
        let mut transfer = multi.add2(handle)?;
        let err = super::perform(&multi, &mut transfer, url, url, &Default::default())
            .expect_err("the unsupported scheme completes immediately");
        assert!(
            transfer.get_ref().send_header.is_none(),
            "completed headers are published"
        );
        assert!(
            err.get_ref()
                .and_then(|err| err.downcast_ref::<curl::Error>())
                .is_some_and(curl::Error::is_unsupported_protocol),
            "the completion error survives instead of an unpause error: {err}"
        );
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
