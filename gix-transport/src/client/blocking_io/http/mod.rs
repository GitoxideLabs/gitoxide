use gix_error::Result;
use std::{
    any::Any,
    borrow::Cow,
    io::{BufRead, Read},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use base64::Engine;
use bstr::BStr;
use gix_error::{ErrorExt, message};
pub use traits::{GetResponse, Http, PostBodyDataKind, PostResponse};

use crate::{
    Protocol, Service,
    client::{
        self, MessageKind,
        blocking_io::{
            self, ExtendedBufRead, HandleProgress, RequestWriter, SetServiceResponse,
            bufread_ext::ReadlineBufRead,
            http::options::{HttpVersion, SslVersionRangeInclusive},
        },
        capabilities::blocking_recv::Handshake,
    },
    packetline::{PacketLineRef, blocking_io::StreamingPeekableIter},
};

#[cfg(feature = "http-client-curl")]
///
pub mod curl;

/// The experimental backend using [`gix-reqwest`][crate::gix_reqwest], Gitoxide's patched reqwest fork.
/// Use the re-exported client types when providing configuration hooks.
///
/// Supports extra headers, redirects, HTTP/HTTPS and SOCKS proxies, proxy bypass lists, and proxy credential helpers.
/// HTTP proxy authentication uses preemptive Basic authentication for both `Basic` and `AnyAuth`; other methods and
/// Unix socket proxy paths and SOCKS4 user IDs are rejected.
/// Other shared HTTP options are not supported yet.
#[cfg(feature = "http-client-reqwest")]
pub mod reqwest;

mod traits;

///
pub mod options {
    use gix_error::Result;
    /// A function to authenticate a URL.
    pub type AuthenticateFn =
        dyn FnMut(gix_credentials::helper::Action) -> Result<Option<gix_credentials::protocol::Outcome>> + Send + Sync;

    /// Possible settings for the `http.followRedirects` configuration option.
    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq)]
    pub enum FollowRedirects {
        /// Follow only the first redirect request, most suitable for typical git requests.
        #[default]
        Initial,
        /// Follow all redirect requests from the server unconditionally
        All,
        /// Follow no redirect request.
        None,
    }

    /// Fallback proxy settings for HTTP and HTTPS, with no proxy or bypass list by default.
    #[derive(Clone, Default, Eq, PartialEq)]
    pub struct ProxyFallback {
        /// The proxy to use for HTTP URLs.
        pub http: Option<String>,
        /// The proxy to use for HTTPS URLs.
        pub https: Option<String>,
        /// The proxy to use when no scheme-specific proxy is set.
        pub all: Option<String>,
        /// A comma-separated list of hosts to bypass the proxy, or `*` to bypass it for all hosts.
        pub no_proxy: Option<String>,
    }

    impl ProxyFallback {
        /// Capture proxy settings from the current process environment.
        ///
        /// Prefer lowercase `http_proxy`, `https_proxy`, `all_proxy`, and `no_proxy`, ignoring empty or non-Unicode
        /// values. Only the last three have uppercase alternatives: `HTTP_PROXY` is not explicitly read because it
        /// can originate from a CGI request header.
        pub fn from_environment() -> Self {
            fn nonempty_var(name: &str) -> Option<String> {
                std::env::var(name).ok().filter(|value| !value.is_empty())
            }

            Self {
                http: nonempty_var("http_proxy"),
                https: nonempty_var("https_proxy").or_else(|| nonempty_var("HTTPS_PROXY")),
                all: nonempty_var("all_proxy").or_else(|| nonempty_var("ALL_PROXY")),
                no_proxy: nonempty_var("no_proxy").or_else(|| nonempty_var("NO_PROXY")),
            }
        }

        #[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
        pub(super) fn for_scheme(&self, scheme: &str) -> Option<&str> {
            if scheme.eq_ignore_ascii_case("https") {
                self.https.as_deref()
            } else {
                self.http.as_deref()
            }
            .or(self.all.as_deref())
        }
    }

    /// The way to configure a proxy for authentication if a username is present in the configured proxy.
    #[derive(Default, Debug, Copy, Clone, PartialEq, Eq)]
    pub enum ProxyAuthMethod {
        /// Automatically pick a suitable authentication method.
        #[default]
        AnyAuth,
        ///HTTP basic authentication.
        Basic,
        /// Http digest authentication to prevent a password to be passed in clear text.
        Digest,
        /// GSS negotiate authentication.
        Negotiate,
        /// NTLM authentication
        Ntlm,
    }

    /// Available SSL version numbers.
    #[derive(Debug, Copy, Clone, PartialEq, Eq, Ord, PartialOrd)]
    #[expect(missing_docs)]
    pub enum SslVersion {
        /// The implementation default, which is unknown to this layer of abstraction.
        Default,
        TlsV1,
        SslV2,
        SslV3,
        TlsV1_0,
        TlsV1_1,
        TlsV1_2,
        TlsV1_3,
    }

    /// Available HTTP version numbers.
    #[derive(Debug, Copy, Clone, PartialEq, Eq, Ord, PartialOrd)]
    pub enum HttpVersion {
        /// Equivalent to HTTP/1.1
        V1_1,
        /// Equivalent to HTTP/2
        V2,
    }

    /// The desired range of acceptable SSL versions, or the single version to allow if both are set to the same value.
    #[derive(Debug, Copy, Clone, PartialEq, Eq)]
    pub struct SslVersionRangeInclusive {
        /// The smallest allowed ssl version to use.
        pub min: SslVersion,
        /// The highest allowed ssl version to use.
        pub max: SslVersion,
    }

    impl SslVersionRangeInclusive {
        /// Return `min` and `max` fields in the right order so `min` is smaller or equal to `max`.
        pub fn min_max(&self) -> (SslVersion, SslVersion) {
            if self.min > self.max {
                (self.max, self.min)
            } else {
                (self.min, self.max)
            }
        }
    }
}

/// Options to configure http requests.
// TODO: testing most of these fields requires a lot of effort, unless special flags to introspect ongoing requests are added.
#[derive(Clone)]
pub struct Options {
    /// Headers to be added to every request.
    /// They are applied unconditionally and are expected to be valid as they occur in an HTTP request, like `header: value`, without newlines.
    ///
    /// Refers to `http.extraHeader` multi-var.
    pub extra_headers: Vec<String>,
    /// How to handle redirects.
    ///
    /// Refers to `http.followRedirects`.
    pub follow_redirects: options::FollowRedirects,
    /// Used in conjunction with `low_speed_time_seconds`, any non-0 value signals the amount of bytes per second at least to avoid
    /// aborting the connection.
    ///
    /// Refers to `http.lowSpeedLimit`.
    pub low_speed_limit_bytes_per_second: u32,
    /// Used in conjunction with `low_speed_bytes_per_second`, any non-0 value signals the amount seconds the minimal amount
    /// of bytes per second isn't reached.
    ///
    /// Refers to `http.lowSpeedTime`.
    pub low_speed_time_seconds: u64,
    /// A curl-style proxy declaration of the form `[protocol://][user[:password]@]proxyhost[:port]`.
    ///
    /// An empty string disables proxying. If unset, the backend selects a proxy from [`Self::proxy_fallback`].
    /// Refers to `http.proxy`.
    pub proxy: Option<String>,
    /// The comma-separated list of hosts to reach directly, or `*` to bypass the proxy for all hosts.
    /// An empty string disables bypasses. If unset, use the bypass list from [`Self::proxy_fallback`].
    pub no_proxy: Option<String>,
    /// Fallback settings for [`Self::proxy`] and [`Self::no_proxy`] when they are unset.
    ///
    /// Defaults to empty. Use [`options::ProxyFallback::from_environment()`] to explicitly capture environment settings.
    /// Reqwest selects a proxy for each redirect hop; curl retains the proxy selected for the initial URL of each
    /// transfer, but re-evaluates bypasses on redirects.
    pub proxy_fallback: options::ProxyFallback,
    /// The way to authenticate against the proxy if the `proxy` field contains a username.
    ///
    /// Refers to `http.proxyAuthMethod`.
    pub proxy_auth_method: options::ProxyAuthMethod,
    /// If authentication is needed for the proxy as its URL contains a username, this method must be set to provide a password
    /// for it before making the request, and to store it if the connection succeeds.
    /// The HTTP backends require a username and password and reject pre-encoded proxy credentials.
    /// When `proxy` is unset, reqwest creates each `Get` action from the selected fallback proxy URL, which can change
    /// on redirects. The callback must select credentials for that URL.
    pub proxy_authenticate: Option<(gix_credentials::helper::Action, Arc<Mutex<options::AuthenticateFn>>)>,
    /// The `HTTP` `USER_AGENT` string presented to an `HTTP` server, notably not the user agent present to the `git` server.
    ///
    /// If not overridden, it defaults to the user agent provided by `curl`, which is a deviation from how `git` handles this.
    /// Thus it's expected from the callers to set it to their application, or use higher-level crates which make it easy to do this
    /// more correctly.
    ///
    /// Using the correct user-agent might affect how the server treats the request.
    ///
    /// Refers to `http.userAgent`.
    pub user_agent: Option<String>,
    /// The amount of time we wait until aborting a connection attempt.
    ///
    /// If `None`, this typically defaults to 2 minutes to 5 minutes.
    /// Refers to `gitoxide.http.connectTimeout`.
    pub connect_timeout: Option<std::time::Duration>,
    /// If enabled, emit additional information about connections and possibly the data received or written.
    pub verbose: bool,
    /// If set, use this path to point to a file with CA certificates to verify peers.
    pub ssl_ca_info: Option<PathBuf>,
    /// The SSL version or version range to use, or `None` to let the TLS backend determine which versions are acceptable.
    pub ssl_version: Option<SslVersionRangeInclusive>,
    /// Controls whether to perform SSL identity verification or not. Turning this off is not recommended and can lead to
    /// various security risks. An example where this may be needed is when an internal git server uses a self-signed
    /// certificate and the user accepts the associated security risks.
    pub ssl_verify: bool,
    /// The HTTP version to enforce. If unset, it is implementation defined.
    pub http_version: Option<HttpVersion>,
    /// Backend specific options, if available.
    pub backend: Option<Arc<Mutex<dyn Any + Send + Sync + 'static>>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            extra_headers: vec![],
            follow_redirects: Default::default(),
            low_speed_limit_bytes_per_second: 0,
            low_speed_time_seconds: 0,
            proxy: None,
            no_proxy: None,
            proxy_fallback: Default::default(),
            proxy_auth_method: Default::default(),
            proxy_authenticate: None,
            user_agent: None,
            connect_timeout: None,
            verbose: false,
            ssl_ca_info: None,
            ssl_version: None,
            ssl_verify: true,
            http_version: None,
            backend: None,
        }
    }
}

/// A transport for supporting arbitrary http clients by abstracting interactions with them into the [Http] trait.
pub struct Transport<H: Http> {
    url: String,
    user_agent_header: &'static str,
    desired_version: Protocol,
    actual_version: Protocol,
    http: H,
    service: Option<Service>,
    line_provider: Option<StreamingPeekableIter<H::ResponseBody>>,
    response_rejected: bool,
    credentials: Option<gix_sec::identity::Credentials>,
    trace: bool,
}

impl<H: Http> Transport<H> {
    /// Create a new instance with `http` as implementation to communicate to `url` using the given `desired_version`.
    /// Note that we will always fallback to other versions as supported by the server.
    /// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
    pub fn new_http(http: H, url: gix_url::Url, desired_version: Protocol, trace: bool) -> Self {
        let credentials =
            url.user()
                .zip(url.password())
                .map(|(user, pass)| gix_sec::identity::Credentials::UsernamePassword {
                    username: user.to_string(),
                    password: pass.to_string(),
                    oauth_refresh_token: None,
                });
        Transport {
            url: url.to_bstring().to_string(),
            user_agent_header: concat!("User-Agent: git/oxide-", env!("CARGO_PKG_VERSION")),
            desired_version,
            actual_version: Default::default(),
            service: None,
            http,
            line_provider: None,
            response_rejected: false,
            credentials,
            trace,
        }
    }
}

impl<H: Http> Transport<H> {
    /// Returns the credentials that the transport uses when connecting to the remote.
    pub fn credentials(&self) -> Option<&gix_sec::identity::Credentials> {
        self.credentials.as_ref()
    }

    fn discard_rejected_response(&mut self) {
        if std::mem::take(&mut self.response_rejected) {
            // Drop the raw HTTP error body to unblock the worker without decoding it as packet lines.
            self.line_provider = None;
        }
    }

    fn sync_redirected_base_url(&mut self) {
        Self::sync_redirected_base_url_from(&self.http, &mut self.url, &mut self.credentials);
    }

    /// Update `url` with the redirect accepted by `http`, clearing `credentials` if the new authority cannot reuse them.
    fn sync_redirected_base_url_from(
        http: &H,
        url: &mut String,
        credentials: &mut Option<gix_sec::identity::Credentials>,
    ) {
        let Some(redirected_url) = http.redirected_base_url() else {
            return;
        };
        if redirected_url == *url {
            return;
        }

        if !redirect::can_reuse_credentials(&redirected_url, url) {
            *credentials = None;
        }
        *url = redirected_url;
    }
}

#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
impl<H: Http + Default> Transport<H> {
    /// Create a new instance to communicate to `url` using the given `desired_version` of the `git` protocol.
    /// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
    ///
    /// Note that the actual implementation depends on feature toggles.
    pub fn new(url: gix_url::Url, desired_version: Protocol, trace: bool) -> Self {
        Self::new_http(H::default(), url, desired_version, trace)
    }
}

impl<H: Http> Transport<H> {
    fn check_content_type(
        service: Service,
        kind: &str,
        headers: <H as Http>::Headers,
    ) -> std::result::Result<(), client::Error> {
        let wanted_content_type = format!("application/x-{}-{}", service.as_str(), kind);
        if !headers
            .lines()
            .collect::<std::result::Result<Vec<_>, _>>()?
            .iter()
            .any(|l| {
                let mut tokens = l.split(':');
                tokens.next().zip(tokens.next()).is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("content-type") && value.trim() == wanted_content_type
                })
            })
        {
            return Err(client::Error::Http(
                message!(
                    "Didn't find '{wanted_content_type}' header to indicate 'smart' protocol, and 'dumb' protocol is not supported."
                )
                .unsupported_error(),
            ));
        }
        Ok(())
    }

    fn add_auth_if_present(&self, headers: &mut Vec<Cow<'_, str>>) -> std::result::Result<(), client::Error> {
        if let Some(credentials) = &self.credentials {
            #[cfg(not(feature = "http-client-insecure-credentials"))]
            if self.url.starts_with("http://") {
                return Err(client::Error::AuthenticationRefused(
                    "Will not send credentials in clear text over http",
                ));
            }
            let authorization = match credentials {
                gix_sec::identity::Credentials::UsernamePassword { username, password, .. } => format!(
                    "Authorization: Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
                ),
                gix_sec::identity::Credentials::Encoded {
                    authtype, credential, ..
                } => {
                    if authtype.is_empty()
                        || !authtype
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
                    {
                        return Err(client::Error::AuthenticationRefused(
                            "Invalid HTTP authentication scheme",
                        ));
                    }
                    if credential.is_empty() || credential.bytes().any(|byte| byte.is_ascii_control()) {
                        return Err(client::Error::AuthenticationRefused(
                            "Invalid HTTP authentication credential",
                        ));
                    }
                    format!("Authorization: {authtype} {credential}")
                }
            };
            headers.push(Cow::Owned(authorization));
        }
        Ok(())
    }
}

fn append_url(base: &str, suffix: &str) -> String {
    let mut buf = base.to_owned();
    if base.as_bytes().last() != Some(&b'/') {
        buf.push('/');
    }
    buf.push_str(suffix);
    buf
}

impl<H: Http> client::TransportWithoutIO for Transport<H> {
    fn set_credentials(
        &mut self,
        credentials: gix_sec::identity::Credentials,
    ) -> std::result::Result<(), client::Error> {
        self.credentials = Some(credentials);
        Ok(())
    }

    fn to_url(&self) -> Cow<'_, BStr> {
        Cow::Borrowed(self.url.as_str().into())
    }

    fn connection_persists_across_multiple_requests(&self) -> bool {
        false
    }

    fn configure(&mut self, config: &dyn Any) -> Result {
        self.http.configure(config)
    }
}

impl<H: Http> blocking_io::Transport for Transport<H> {
    fn handshake<'a>(
        &mut self,
        service: Service,
        extra_parameters: &'a [(&'a str, Option<&'a str>)],
    ) -> std::result::Result<SetServiceResponse<'_>, client::Error> {
        self.discard_rejected_response();
        let url = append_url(self.url.as_ref(), &format!("info/refs?service={}", service.as_str()));
        let static_headers = [Cow::Borrowed(self.user_agent_header)];
        let mut dynamic_headers = Vec::<Cow<'_, str>>::new();
        if self.desired_version != Protocol::V1 || !extra_parameters.is_empty() {
            let mut parameters = if self.desired_version != Protocol::V1 {
                let mut p = format!("version={}", self.desired_version as usize);
                if !extra_parameters.is_empty() {
                    p.push(':');
                }
                p
            } else {
                String::new()
            };
            parameters.push_str(
                &extra_parameters
                    .iter()
                    .map(|(key, value)| match value {
                        Some(value) => format!("{key}={value}"),
                        None => key.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(":"),
            );
            dynamic_headers.push(format!("Git-Protocol: {parameters}").into());
        }
        self.add_auth_if_present(&mut dynamic_headers)?;
        let GetResponse { headers, mut body } = self
            .http
            .get(url.as_ref(), &self.url, static_headers.iter().chain(&dynamic_headers))
            .map_err(|err| {
                self.sync_redirected_base_url();
                client::Error::Http(err)
            })?;
        if let Err(err) = <Transport<H>>::check_content_type(service, "advertisement", headers) {
            const MAX_ERROR_BODY_DRAIN_BYTES: u64 = 1024 * 1024;
            std::io::copy(
                &mut body.by_ref().take(MAX_ERROR_BODY_DRAIN_BYTES),
                &mut std::io::sink(),
            )
            .ok();
            self.sync_redirected_base_url();
            return Err(err);
        }
        self.sync_redirected_base_url();

        let line_reader = self
            .line_provider
            .get_or_insert_with(|| StreamingPeekableIter::new(body, &[PacketLineRef::Flush], self.trace));

        // the service announcement is only sent sometimes depending on the exact server/protocol version/used protocol (http?)
        // eat the announcement when its there to avoid errors later (and check that the correct service was announced).
        // Ignore the announcement otherwise.
        let line_ = line_reader
            .peek_line()
            .ok_or(client::Error::ExpectedLine("capabilities, version or service"))???;
        let line = line_.as_text().ok_or(client::Error::ExpectedLine("text"))?;

        if let Some(announced_service) = line.as_bstr().strip_prefix(b"# service=") {
            if announced_service != service.as_str().as_bytes() {
                return Err(client::Error::Http(
                    message!(
                        "Expected to see service {:?}, but got {:?}",
                        service.as_str(),
                        announced_service
                    )
                    .raise(),
                ));
            }

            line_reader.as_read().read_to_end(&mut Vec::new())?;
        }

        let Handshake {
            capabilities,
            refs,
            protocol: actual_protocol,
        } = Handshake::from_lines_with_version_detection(line_reader)?;
        self.actual_version = actual_protocol;
        self.service = Some(service);
        Ok(SetServiceResponse {
            actual_protocol,
            capabilities,
            refs,
        })
    }

    fn request(
        &mut self,
        write_mode: client::WriteMode,
        on_into_read: MessageKind,
        trace: bool,
    ) -> std::result::Result<RequestWriter<'_>, client::Error> {
        let service = self.service.ok_or(client::Error::MissingHandshake)?;
        self.discard_rejected_response();
        // A worker cannot accept another request while blocked sending the previous response.
        if let Some(previous_response) = self.line_provider.as_mut()
            && !previous_response.inner_mut().fill_buf()?.is_empty()
        {
            return Err(client::Error::Http(
                message("previous HTTP response body was not fully consumed").raise(),
            ));
        }
        // The previous POST reader may have been dropped without reading its headers.
        self.sync_redirected_base_url();
        let url = append_url(&self.url, service.as_str());
        let static_headers = &[
            Cow::Borrowed(self.user_agent_header),
            Cow::Owned(format!("Content-Type: application/x-{}-request", service.as_str())),
            format!("Accept: application/x-{}-result", service.as_str()).into(),
        ];
        let mut dynamic_headers = Vec::new();
        self.add_auth_if_present(&mut dynamic_headers)?;
        if self.actual_version != Protocol::V1 {
            dynamic_headers.push(Cow::Owned(format!(
                "Git-Protocol: version={}",
                self.actual_version as usize
            )));
        }

        let all_headers = static_headers.iter().chain(&dynamic_headers);
        let PostResponse {
            headers,
            body,
            post_body,
        } = self
            .http
            .post(&url, &self.url, all_headers, write_mode.into())
            .map_err(|err| {
                self.sync_redirected_base_url();
                client::Error::Http(err)
            })?;
        let line_provider = match &mut self.line_provider {
            Some(provider) => {
                provider.replace(body);
                provider
            }
            slot @ None => slot.insert(StreamingPeekableIter::new(body, &[PacketLineRef::Flush], self.trace)),
        };
        Ok(RequestWriter::new_from_bufread_with_send(
            post_body,
            Box::new(HeadersThenBody {
                http: &self.http,
                url: &mut self.url,
                credentials: &mut self.credentials,
                response_rejected: &mut self.response_rejected,
                service,
                headers: Some(headers),
                body: line_provider.as_read_without_sidebands(),
            }),
            write_mode,
            on_into_read,
            trace,
        ))
    }
}

struct HeadersThenBody<'a, H: Http, B: Unpin> {
    http: &'a H,
    url: &'a mut String,
    credentials: &'a mut Option<gix_sec::identity::Credentials>,
    response_rejected: &'a mut bool,
    service: Service,
    headers: Option<H::Headers>,
    body: B,
}

impl<H: Http, B: Unpin> HeadersThenBody<'_, H, B> {
    fn handle_headers(&mut self) -> std::io::Result<()> {
        if let Some(headers) = self.headers.take() {
            let result = Transport::<H>::check_content_type(self.service, "result", headers);
            // Even a 401 must identify the redirect target before the caller supplies new credentials.
            Transport::<H>::sync_redirected_base_url_from(self.http, self.url, self.credentials);
            *self.response_rejected = result.is_err();
            result.map_err(std::io::Error::other)?;
        } else if *self.response_rejected {
            return Err(std::io::Error::other("HTTP response headers were rejected"));
        }
        Ok(())
    }
}

impl<H: Http, B: Read + Unpin> Read for HeadersThenBody<'_, H, B> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.handle_headers()?;
        self.body.read(buf)
    }
}

impl<H: Http, B: BufRead + Unpin> BufRead for HeadersThenBody<'_, H, B> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.handle_headers()?;
        self.body.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        self.body.consume(amt);
    }
}

impl<H: Http, B: ReadlineBufRead + Unpin> ReadlineBufRead for HeadersThenBody<'_, H, B> {
    fn readline(&mut self) -> Option<std::io::Result<Result<PacketLineRef<'_>>>> {
        if let Err(err) = self.handle_headers() {
            return Some(Err(err));
        }
        self.body.readline()
    }

    fn readline_str(&mut self, line: &mut String) -> std::io::Result<usize> {
        self.handle_headers()?;
        self.body.readline_str(line)
    }
}

impl<'a, H: Http, B: ExtendedBufRead<'a> + Unpin> ExtendedBufRead<'a> for HeadersThenBody<'_, H, B> {
    fn set_progress_handler(&mut self, handle_progress: Option<HandleProgress<'a>>) {
        self.body.set_progress_handler(handle_progress);
    }

    fn set_progress_handler_raw(&mut self, handle_progress: Option<HandleProgress<'a>>) {
        self.body.set_progress_handler_raw(handle_progress);
    }

    fn peek_data_line(&mut self) -> Option<std::io::Result<std::result::Result<&[u8], client::Error>>> {
        if let Err(err) = self.handle_headers() {
            return Some(Err(err));
        }
        self.body.peek_data_line()
    }

    fn reset(&mut self, version: Protocol) {
        self.body.reset(version);
    }

    fn stopped_at(&self) -> Option<MessageKind> {
        self.body.stopped_at()
    }
}

/// Connect to the given `url` via HTTP/S using the `desired_version` of the `git` protocol, with `http` as implementation.
/// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
#[cfg(all(feature = "http-client", not(feature = "http-client-curl")))]
pub fn connect_http<H: Http>(http: H, url: gix_url::Url, desired_version: Protocol, trace: bool) -> Transport<H> {
    Transport::new_http(http, url, desired_version, trace)
}

/// Connect to the given `url` via HTTP/S using the `desired_version` of the `git` protocol.
/// If `trace` is `true`, all packetlines received or sent will be passed to the facilities of the `gix-trace` crate.
#[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
pub fn connect<H: Http + Default>(url: gix_url::Url, desired_version: Protocol, trace: bool) -> Transport<H> {
    Transport::new(url, desired_version, trace)
}

///
pub mod redirect;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::blocking_io::Transport as _;
    use gix_error::Result;

    struct FailingHttp;

    impl Http for FailingHttp {
        type Headers = std::io::Empty;
        type ResponseBody = std::io::Empty;
        type PostBody = std::io::Sink;

        fn get(
            &mut self,
            _url: &str,
            _base_url: &str,
            _headers: impl IntoIterator<Item = impl AsRef<str>>,
        ) -> Result<GetResponse<Self::Headers, Self::ResponseBody>> {
            Err(gix_error::ClassificationMarker::with_source(
                gix_error::Class::Retryable,
                message("temporary backend failure"),
            )
            .and_raise(message("GET failed")))
        }

        fn post(
            &mut self,
            _url: &str,
            _base_url: &str,
            _headers: impl IntoIterator<Item = impl AsRef<str>>,
            _body: PostBodyDataKind,
        ) -> Result<PostResponse<Self::Headers, Self::ResponseBody, Self::PostBody>> {
            Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused).and_raise(message("POST failed")))
        }

        fn configure(&mut self, _config: &dyn Any) -> Result {
            Ok(())
        }
    }

    #[test]
    #[cfg(not(feature = "http-client-insecure-credentials"))]
    fn authentication_headers_refuse_cleartext() -> gix_error::TestResult {
        for credentials in [
            gix_sec::identity::Credentials::UsernamePassword {
                username: "user".into(),
                password: "secret".into(),
                oauth_refresh_token: None,
            },
            gix_sec::identity::Credentials::Encoded {
                authtype: "Bearer".into(),
                credential: "secret".into(),
                oauth_refresh_token: None,
            },
        ] {
            let mut transport =
                Transport::new_http(FailingHttp, "http://localhost/repo".try_into()?, Protocol::V2, false);
            transport.credentials = Some(credentials);
            let mut headers = Vec::new();
            assert!(
                matches!(
                    transport.add_auth_if_present(&mut headers),
                    Err(client::Error::AuthenticationRefused(_))
                ),
                "Basic passwords and pre-encoded tokens both require HTTPS"
            );
            assert!(headers.is_empty(), "refused credentials never become an HTTP header");
        }
        Ok(())
    }

    #[test]
    fn backend_failures_remain_http_errors() {
        let mut transport = Transport::new_http(
            FailingHttp,
            "http://localhost/repo".try_into().expect("valid URL"),
            Protocol::V2,
            false,
        );
        let get_error = transport
            .handshake(Service::UploadPack, &[])
            .err()
            .expect("GET fails in the backend");
        transport.service = Some(Service::UploadPack);
        let post_error = transport
            .request(client::WriteMode::Binary, MessageKind::Flush, false)
            .err()
            .expect("POST fails in the backend");

        let errors = [get_error, post_error];
        insta::assert_debug_snapshot!(errors, "GET and POST backend failures retain HTTP context and their I/O causes", @"
        [
            Http(
                GET failed
                
                Caused by:
                    0: temporary backend failure,
            ),
            Http(
                POST failed
                
                Caused by:
                    0: connection refused,
            ),
        ]
        ");
        for err in errors {
            assert!(
                matches!(err, client::Error::Http(_)),
                "HTTP backend failures retain their transport error variant: {err:?}"
            );
            assert!(
                gix_error::classify(&err).can_retry_lenient(),
                "retryable backend causes survive conversion: {err:?}"
            );
        }
    }
}
