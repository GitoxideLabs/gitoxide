# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.64.0 (2027-01-02)

### Documentation

- <csr-id-5d3ff36368b54ba1452a18beeff5a3a7d3e8aa50/> clarify PQC preference, fallback, and scope
  Following the `rustls` 0.23.49 upgrade and `curl-rust-tls` fixes in
  #3312, #3313, and #3371, saying `rustls` "offers ... first" left
  classical fallback behavior, process-wide `CryptoProvider` overrides,
  `native-tls`-over-`rustls` precedence in `gix-reqwest`, and the scope of
  hybrid key exchange implicit.
  
  Add one shared `document-features` note covering `X25519MLKEM768`
  preference, classical fallback (`SECP384R1` first), process-wide
  `CryptoProvider::install_default()` overrides, hybrid security
  properties when negotiated, and confidentiality-only scope. Update
  `http-client-curl-rust-tls`, `http-client-reqwest-rust-tls`,
  `http-client-reqwest-rust-tls-trust-dns`, and
  `http-client-reqwest-native-tls` to describe preference, classical
  fallback, and `native-tls` precedence (with `configure_client` and
  `gix-reqwest/http3` exceptions) consistently.
- <csr-id-a8880f888bc2d0d739d2daa9542e8ee6985d41e7/> describe key exchange and proxy auth per backend
  Users choosing between `gix-transport`'s HTTP features can't otherwise
  tell which ones offer hybrid post-quantum key exchange, or that the
  `reqwest` backend supports only Basic proxy authentication.
  
  State only what `gitoxide` itself determines: the `reqwest` backend
  with `rustls` offers `X25519MLKEM768` first by default, and it rejects
  proxy authentication methods other than Basic. For backends that use a
  system `libcurl` or the platform's TLS library, say that those decide,
  rather than describing current platform behavior, which changes outside
  `gitoxide`'s control.

### Bug Fixes

- <csr-id-d1e413a967835377cd8d3bff054df0cd9dcdb9e5/> use curl’s effective URL for HTTP follow-up requests
  <!-- agent -->
  GHSA-73gc-54cj-42w9 prompted a check of how early the transport
  can rely on a redirected repository URL. A local test with chained
  relative redirects saw the wrong repository path while the response
  was still streaming.
  
  Git's `http.c` uses `update_url_from_redirect()` on the effective URL
  before retrying. Let curl resolve the chain and use its multi API to
  validate the result before finishing the headers or reporting a 401.
  This keeps the body streaming and lets the transport prepare each
  follow-up URL and its headers together.
  
  Review caught two issues with truncated bodies. Tests confirmed
  that a transfer failure could mask a completed challenge or disappear
  behind queued data. Deliver the challenge through the headers and
  queue the error after any body bytes. Also respect curl's timer when
  there are no sockets to wait on, to avoid spinning during resolution.
  
  The regression covers 200 and 401 responses. The curl, static curl,
  curl with rustls and reqwest transport tests passed, as did formatting
  and library Clippy. Strict all-target Clippy flagged existing test code.
- <csr-id-e343e671dcf925ea5e4374086ee190c618de9830/> require `rustls` 0.23.49 in curl's `rustls` backend
  `http-client-curl-rust-tls` pulls `rustls` transitively through
  `curl/rustls` -> `curl-sys` -> `rustls-ffi` (`^0.15`), so downstream
  consumers with `rustls-ffi` 0.15.1 through 0.15.7 locked could upgrade
  `gix-transport` and stay on `rustls` 0.23.46 or older, falling back to
  classical `X25519` instead of P-384 (`SECP384R1`) against servers
  without hybrid post-quantum support.
  
  Add an optional `rustls = "0.23.49"` dependency (`default-features =
  false`) enabled by `http-client-curl-rust-tls` via `dep:rustls`. Because
  Cargo unifies `rustls` 0.23.x requirements, this guarantees `rustls`
  0.23.49+ (ruling out `rustls-ffi` 0.15.1 through 0.15.7, which pin older
  `rustls`, while `rustls-ffi` 0.15.0 also accepts `^0.23.25` and
  `Cargo.lock` locks `rustls-ffi` 0.15.8) without depending directly on
  `rustls-ffi` (`links = "rustls_ffi"`) and without exposing a new feature
  name.
  
  Also raise `gix-transport`'s `rustls` dev-dependency to `0.23.49`,
  restrict the loopback test server to TLS 1.3, inspect
  `ClientHello::named_groups()` via `rustls::server::Acceptor` (since
  `rustls` 0.23.49 servers rank groups independently of client order), and
  add a classical-only loopback server test asserting
  `HandshakeKind::Full` so `SECP384R1` negotiates without a
  `HelloRetryRequest`.
- <csr-id-a79c12b2a6b17856224ff8009152a858cc059107/> use `rustls` with `http-client-curl-rust-tls`
  Without `static-curl`, `curl-sys` links a system `libcurl` when it
  finds one, as it always does on macOS, even with `curl`'s `rustls`
  feature enabled. That `libcurl` uses its own TLS library, so `rustls`
  went unused. The macOS 15 system `libcurl` we tested (SecureTransport,
  LibreSSL 3.3.6) negotiated classical `X25519` even with servers that
  support the hybrid post-quantum `X25519MLKEM768`.
  
  Enable `curl/static-curl`. The bundled `libcurl` has no default CA
  bundle, so request the platform's certificate store
  (`CURLSSLOPT_NATIVE_CA`) unless a CA bundle is configured, because once
  requested, that store overrides the configured bundle. Always request it
  for HTTPS proxies, which `libcurl` doesn't verify with that bundle.
  
  Require `curl` 0.4.49. `SslOpt::native_ca` first appeared in 0.4.45,
  and from 0.4.49 the `curl-sys` it requires bundles a `libcurl` whose
  `rustls` backend supports the platform's certificate store.
  
  The bundled `libcurl` is built without HTTP/2 and without NTLM and
  Negotiate (SPNEGO) proxy authentication, which a system `libcurl` may
  provide. Its security fixes arrive through `curl-sys` updates rather
  than operating system updates.
  
  The loopback tests use a CA from `tests/fixtures/tls/generate.sh`. They
  check that a configured CA bundle authenticates the server while
  negotiating `X25519MLKEM768`, and that the platform's certificate store
  rejects the test CA, for servers without a CA bundle and for HTTPS
  proxies even with one. Each test fails on macOS when its part of the
  fix is removed. CI now runs these tests.
  
  Found while checking which of `gitoxide`'s TLS backends prefer
  post-quantum key exchange, following the Rust Foundation's 2026-12-04
  post "Rust, Post-Quantum Cryptography, and You".
- <csr-id-f4418d5697f981c5b81c760174522ae6057c1df5/> preserve unused proxy credentials
  When libcurl lacks the configured HTTP proxy auth method, the request
  can proceed without proxy authentication. Its outcome says nothing
  about the credentials obtained from the helper. Still looking up the
  credentials preserves existing prompt and lookup error behavior, but
  a successful request should not store them and a failure should not
  erase them. SOCKS authentication is configured separately.
- <csr-id-6636a92a79c05dd2978aa43f7fa095aa57e66e5d/> make curl's `negotiate` proxy auth use SPNEGO
  The curl backend mapped `http.proxyAuthMethod = negotiate` to
  `CURLAUTH_DIGEST_IE`, so it never attempted SPNEGO/Kerberos, and
  answered Digest proxy challenges with Digest credentials instead. Only
  `anyauth` could use Negotiate.
  
  Git maps `negotiate` to `CURLAUTH_GSSNEGOTIATE`, and leaves
  `CURLAUTH_DIGEST_IE` out, noting that `curl(1)` has no option for it
  and `CURLAUTH_ANY` does not include it. Use `Auth::gssnegotiate()` to
  match.
  
  The new test uses a proxy that offers only Digest: `digest` must answer
  it and `negotiate` must not. Without the fix, `negotiate` answers with
  `Proxy-Authorization: Digest ...`.
  
  With a `libcurl` that lacks SPNEGO, `negotiate` now allows no proxy
  authentication method.
- <csr-id-ef8411f8cb6e8b40eadb24e41b6daf264524f273/> tolerate proxy auth methods missing from libcurl
  With `http.proxyAuthMethod = ntlm`, the curl backend fails every
  request, even one that uses no proxy, if `libcurl` lacks NTLM. That
  includes the `libcurl` that `curl-sys` bundles. The proxy
  authentication method is set for every request, and a `libcurl`
  without NTLM rejects it with `CURLE_NOT_BUILT_IN`.
  
  Git ignores that error, so `libcurl` keeps its default, Basic.
  Disable HTTP proxy authentication when `libcurl` rejects the configured
  method. This lets requests that need no proxy authentication proceed
  and avoids sending a password via Basic when the user selected
  another method.
  
  The new test checks `negotiate` and `ntlm`: a direct request must
  succeed, and a proxy offering only Basic must not receive Basic
  credentials. Without the fix, it fails only if `libcurl` lacks NTLM,
  such as when built with the `curl/static-curl` feature.
- <csr-id-07f47b781fce37b4643905f6e0e77bc2da908956/> preserve client settings across native redirects
  <!-- agent -->
  Manual redirect replay cannot observe the client's Referer opt-out and
  resets its total timeout for each hop. A private path or query can become
  a Referer, and slow redirect chains can exceed the configured request
  budget. Execute each logical request once so `gix-reqwest` applies these
  settings across the whole chain.
  
  Prepare and validate the selected proxy before each accepted redirect,
  associate credential follow-ups with the selected helper outcome, and
  retire clients after execution errors or proxy-changing chains. Cache
  routing snapshots too, so changed bypass rules cannot reuse stale routes.
  After an authority change, suppress sensitive client defaults on cached
  base requests while preserving explicit target headers.
  
  The preceding `gix-reqwest` imports provide the general HTTP fixes needed
  for native redirects: authentication follows the selected forward proxy,
  and custom proxy headers cannot escape to another proxy or origin. Those
  fixes apply to ordinary HTTP clients too. Git-specific URL suffix checks,
  configuration precedence, and credential-helper routing stay in Gitoxide.
  The fork replaces the former checkout-specific Cargo override.
  
  (cherry picked from commit 9121da70456bf342b6ca2d158a0bdb00021bb7c9)
- <csr-id-149389073a0b060527527aa72197fdb0f2acae12/> honor proxy configuration with `reqwest`
  Looked carefully at the `gix` transport options parts, but admittedly
  skipped through the `gix-transport` changes as they are reqwest specific
  and I am handing this off essentially, as something I never really wanted
  to maintain. Let's see how well that will work, with optimism.
  
  <!-- agent -->
  The blocking `reqwest` backend received `http::Options` but constructed
  its client before seeing them. A configured `http.proxy` was silently
  ignored, allowing direct requests even when only the proxy could reach
  the destination. The regression fails with a direct DNS error against
  `git.invalid` before this change.
  
  Configure the client from the effective proxy and bypass list, preserving
  connection reuse until that configuration or its credentials change.
  Explicit configuration overrides the environment, an empty proxy disables
  proxying, and `no_proxy=*` also bypasses numeric addresses. Preserve the
  configuration when restarting a failed worker so invalid proxy settings
  cannot turn into a direct connection on retry.
  
  Select environment proxies for each actual request URL, after request
  hooks and accepted redirects. Explicit proxy configuration still applies
  to both schemes. Use Git/libcurl's documented port 1080 for HTTP proxies
  without a port, preserving explicit ports and the usual HTTPS default.
  
  For `reqwest`, leave imported environment proxy values out of explicit
  transport overrides so redirects can select the destination scheme. Keep
  `curl`'s existing setup. Prepare credential helpers for the imported proxy
  candidates so username-only environment URLs still obtain the matching
  password, including after a redirect. Preserve explicit empty settings
  while treating empty environment values as absent during fallback.
  
  Validate environment proxies only when their destination scheme is
  actually requested, including redirects and URL-changing request hooks.
  An unused scheme's proxy must not break a valid request, and a configured
  global bypass must ignore disabled proxies entirely.
  
  Reuse `reqwest` for proxy routing, Basic credentials and SOCKS, and use
  the existing credential helper callback to obtain, approve or reject
  proxy credentials. Reject unsupported schemes, Unix socket paths, SOCKS4
  user IDs (which reqwest otherwise silently drops), and
  explicit authentication methods that `reqwest` cannot honor. Document
  its preemptive Basic handling of `anyauth` and its current requirement
  for a TLS feature when using SOCKS.
  
  `reqwest` strips proxy authentication on authority-changing redirects
  without reapplying it. Execute each accepted hop separately, retaining
  the existing redirect safety policy and reapplying proxy authentication
  for that destination. Preserve POST-to-GET conversion, replay buffered
  307/308 bodies, and stop when streamed bodies cannot be replayed. Do not
  carry origin credentials across authorities or proxy headers to bypassed
  origins. Reuse helper credentials while the selected proxy stays the same.
  Preserve explicit `Authorization` headers over credentials embedded in the
  origin URL, matching the previous request-builder precedence.
  
  Use the bypass matcher from `reqwest`'s existing `hyper-util` dependency
  before validating or authenticating a proxy. A bypassed destination must
  not need proxy credentials or store unvalidated ones. This introduces a
  direct dependency but no new packages. Close streamed upload bodies before
  reporting proxy setup errors, so the writer and header reader cannot block
  waiting for each other.
  
  Approve proxy credentials even when the origin returns an error, reject
  them only for a proxy authentication response (407), and leave them alone
  when a connection fails without a response. Regression tests cover the
  redirect, default-port and credential rejection findings from review.
  Include HTTPS CONNECT rejections: `reqwest` hides their status and
  hyper-util does not export its error type, so match the specific source
  message until a typed API becomes available. Test 407, other tunnel
  failures and dropped connections to protect that distinction.
  
  Git reference: `http.c` and `t/t5564-http-proxy.sh` at
  `d38352cd43ab9745686d697872408bc3249a153f`. The recording-proxy regression
  also runs `git ls-remote` with Git 2.54.0 (Apple Git-157) and verifies the
  same absolute request target. Routing, bypass, environment precedence,
  inline authentication and SOCKS tests are shared with the curl backend;
  the credential-helper regression is specific to reqwest because `curl`
  currently loses the helper password when its proxy URL has a username.
  
  Address the credential-isolation findings in the proxy review. Suppress
  client-default sensitive headers across authority changes before executing
  each hop, retaining authentication only for the selected HTTP(S) forward
  proxy. Mark Basic credentials synthesized from origin URLs sensitive.
  Normalize Git's `socks://` alias to SOCKS4 before proxy construction.
  
  Associate proxy credential follow-ups with their own helper in the opaque
  `NextAction` handle instead of remembering the most recent helper. Carry
  an escaped copy of the original payload so identical normalized credentials
  from different helpers cannot collide, and restore every byte before
  `Store` or `Erase`, including binary paths and carriage returns allowed by
  `credential.protectProtocol=false`.
- <csr-id-fff99b82724e728725255c15dd070c4a7e9f2499/> preserve Git SSH argument boundaries
  I changes service program and path to execute to one argument, and quotes it,
  possibly with special git quoting.
  Let's see if this is the solution or causes new problems elsewhere.
  Only on Winodws fortunately.
  
  <!-- agent -->
  On Windows, the MSYS2 runtime can expand an SSH destination before
  OpenSSH checks whether it looks like an option. Use Git-compatible
  Windows quoting for both the SSH feature probe and the connection.
  
  Pass the service and the single-quoted repository path together as one
  remote command, as Git does in `connect.c`. This keeps the path's
  quoting through local argument parsing and into the remote shell.
  Document the caller's quoting responsibility in `gix-url` and escape
  raw arguments at the transport trace sites.

### Changed (BREAKING)

- <csr-id-91455442edca8e4ea5416036254fcb7aea9a1b02/> make HTTP proxy routing configuration-only
  <!-- agent -->
  `gix` already imports proxy variables under the `http_transport`
  permission, but reqwest reread the process environment for every request
  and libcurl could fall back to it when options were unset. This let
  ambient proxy and bypass settings affect repositories that denied HTTP
  environment access. It could also put reqwest routing and credential
  helpers on different snapshots.
  
  Pass the repository snapshot through transport options. Reqwest still
  selects a proxy for each destination, including on redirects, and uses
  the same fallback values that `gix` uses to prepare credential helpers.
  Curl keeps its selected proxy across native redirects but sets both
  proxy and bypass options explicitly to disable environment discovery.
  Reset the curl handle between transfers so removed settings and
  credentials do not survive reconfiguration.
  
  Standalone transports no longer read proxy variables by default. Use
  `ProxyFallback::from_environment()` to populate `http::Options::proxy_fallback`
  or set `connect::Options::use_proxy_environment` to capture them on connect.
  `gix free remote refs` and `gix free pack receive` opt in explicitly.
- <csr-id-f3f91e3cf2e6d025024666ecc93aed68d382a235/> use the vendored `gix-reqwest` HTTP client
  <!-- agent -->
  Gitoxide's native redirects need the proxy authentication and header
  scoping fixes carried by `gix-reqwest`. Depend on that crate through a
  relative workspace path and a publishable version requirement. Remove the
  upstream `reqwest` entry from the lockfile; no checkout-specific override
  is needed.
  
  Configuration hooks now use `gix_reqwest` request and client-builder types.
  Re-export the supported client as `gix_transport::gix_reqwest` so callers
  can obtain compatible types without guessing an external dependency.
  Callers through `gix` can use `gix::protocol::transport::gix_reqwest`.
  Existing HTTP feature names remain available, but explicitly typed hooks
  and callers enabling client features must migrate from `reqwest` to
  `gix-reqwest`. Update the feature documentation and crate status accordingly.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 32 commits contributed to the release over the course of 40 calendar days.
- 41 days passed between releases.
- 13 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#3015](https://github.com/GitoxideLabs/gitoxide/issues/3015)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#3015](https://github.com/GitoxideLabs/gitoxide/issues/3015)**
  - Honor proxy configuration with `reqwest` ([`1493890`](https://github.com/GitoxideLabs/gitoxide/commit/149389073a0b060527527aa72197fdb0f2acae12))
- **Uncategorized**
  - Merge pull request #3449 from GitoxideLabs/fix-curl-redirect ([`2df43bb`](https://github.com/GitoxideLabs/gitoxide/commit/2df43bb25904906a7a691a028e069637e41b1e26))
  - Use curl’s effective URL for HTTP follow-up requests ([`d1e413a`](https://github.com/GitoxideLabs/gitoxide/commit/d1e413a967835377cd8d3bff054df0cd9dcdb9e5))
  - Merge pull request #3212 from GitoxideLabs/status-streaming ([`ce69d0e`](https://github.com/GitoxideLabs/gitoxide/commit/ce69d0ef3d62955012c820bcc4f0399ce70df8b1))
  - Run missing feature-gated tests in QA ([`aae0af8`](https://github.com/GitoxideLabs/gitoxide/commit/aae0af872873d9a4d0fad910b5ef734a16e67828))
  - Merge pull request #3373 from EliahKagan/copilot/run-ci/pqc-tls-docs ([`77da467`](https://github.com/GitoxideLabs/gitoxide/commit/77da46785ab4d727cadd5c4839bf77d88b5c767b))
  - Clarify PQC preference, fallback, and scope ([`5d3ff36`](https://github.com/GitoxideLabs/gitoxide/commit/5d3ff36368b54ba1452a18beeff5a3a7d3e8aa50))
  - Merge pull request #3371 from EliahKagan/copilot/run-ci/upgrade-rustls-p384-fallback ([`6f20ccc`](https://github.com/GitoxideLabs/gitoxide/commit/6f20ccce88998ce7464fd47ced0f05a73826533f))
  - Require `rustls` 0.23.49 in curl's `rustls` backend ([`e343e67`](https://github.com/GitoxideLabs/gitoxide/commit/e343e671dcf925ea5e4374086ee190c618de9830))
  - Merge pull request #3360 from EliahKagan/claude/run-ci/curl-proxy-tests-without-ntlm-spnego ([`110d3ab`](https://github.com/GitoxideLabs/gitoxide/commit/110d3abace8d657e41faa2e832dd62ee2ea96bfe))
  - Test curl proxy auth fallbacks with a `libcurl` lacking NTLM and SPNEGO ([`2aa1036`](https://github.com/GitoxideLabs/gitoxide/commit/2aa1036598bb99a37f88930c71ec45ecaf687b6c))
  - Merge pull request #3324 from gabrielvfonseca/docs/fix-typos ([`537804b`](https://github.com/GitoxideLabs/gitoxide/commit/537804b9f2c6bb67743ddf46e688eb365f597258))
  - Fix typos in documentation and comments, and make `typos` pass cleanly ([`f8d13d2`](https://github.com/GitoxideLabs/gitoxide/commit/f8d13d2eab463852557a186715dfb26c568b9b67))
  - Merge pull request #3313 from EliahKagan/claude/run-ci/curl-rust-tls-static-libcurl ([`aa58158`](https://github.com/GitoxideLabs/gitoxide/commit/aa58158271427730b3fb5d88d476f2f7b5bbe736))
  - Review ([`db6673d`](https://github.com/GitoxideLabs/gitoxide/commit/db6673dabf6eb85ba5f2c3448efe233a9cb73d13))
  - Clarify the platform trust rejection tests ([`d4fb8e5`](https://github.com/GitoxideLabs/gitoxide/commit/d4fb8e5e4d027552d66a79b43f84929da1102eeb))
  - Use `rustls` with `http-client-curl-rust-tls` ([`a79c12b`](https://github.com/GitoxideLabs/gitoxide/commit/a79c12b2a6b17856224ff8009152a858cc059107))
  - Merge pull request #3312 from EliahKagan/claude/run-ci/gix-reqwest-prefer-pq-kx ([`abc3d4c`](https://github.com/GitoxideLabs/gitoxide/commit/abc3d4ca1f78df246bd00b6a54faa5eaae80e15e))
  - Describe key exchange and proxy auth per backend ([`a8880f8`](https://github.com/GitoxideLabs/gitoxide/commit/a8880f888bc2d0d739d2daa9542e8ee6985d41e7))
  - Merge pull request #3310 from EliahKagan/claude/run-ci/fix-negotiate-proxy-auth ([`95369ff`](https://github.com/GitoxideLabs/gitoxide/commit/95369ffe55a4c542e6a137487b466c3bd82a1819))
  - Require the recording proxy to observe the request ([`2977312`](https://github.com/GitoxideLabs/gitoxide/commit/29773127f681b7f5858ae43b0f1966f94fae57ee))
  - Preserve unused proxy credentials ([`f4418d5`](https://github.com/GitoxideLabs/gitoxide/commit/f4418d5697f981c5b81c760174522ae6057c1df5))
  - Make curl's `negotiate` proxy auth use SPNEGO ([`6636a92`](https://github.com/GitoxideLabs/gitoxide/commit/6636a92a79c05dd2978aa43f7fa095aa57e66e5d))
  - Tolerate proxy auth methods missing from libcurl ([`ef8411f`](https://github.com/GitoxideLabs/gitoxide/commit/ef8411f8cb6e8b40eadb24e41b6daf264524f273))
  - Merge pull request #3017 from GitoxideLabs/http-proxy-reqwest ([`26224bf`](https://github.com/GitoxideLabs/gitoxide/commit/26224bfc095345a1686cab66a679e12e642ae20f))
  - Make HTTP proxy routing configuration-only ([`9145544`](https://github.com/GitoxideLabs/gitoxide/commit/91455442edca8e4ea5416036254fcb7aea9a1b02))
  - Preserve client settings across native redirects ([`07f47b7`](https://github.com/GitoxideLabs/gitoxide/commit/07f47b781fce37b4643905f6e0e77bc2da908956))
  - Use the vendored `gix-reqwest` HTTP client ([`f3f91e3`](https://github.com/GitoxideLabs/gitoxide/commit/f3f91e3cf2e6d025024666ecc93aed68d382a235))
  - Merge pull request #3242 from bharathvbcr/fix/status-iter-interrupt ([`883fd8b`](https://github.com/GitoxideLabs/gitoxide/commit/883fd8b89a43e947bc1f9f9ee513d86286ad7209))
  - Merge pull request #3235 from GitoxideLabs/fix-ssh-call ([`27ed3a4`](https://github.com/GitoxideLabs/gitoxide/commit/27ed3a4624a90a98842eec9417c5f6c7383c4baf))
  - Preserve Git SSH argument boundaries ([`fff99b8`](https://github.com/GitoxideLabs/gitoxide/commit/fff99b82724e728725255c15dd070c4a7e9f2499))
  - Merge pull request #3151 from GitoxideLabs/report ([`2f9654e`](https://github.com/GitoxideLabs/gitoxide/commit/2f9654ef6058482fa8ad17da4a86bcb998ba02ad))

</details>

## 0.63.0 (2026-11-22)

### Bug Fixes

- <csr-id-e996a07101b7616f4ba5acca132667c47b280104/> connect to `git://` URLs with an IPv6 address
  `gix-url` keeps the brackets around an IPv6 address in `git://` URLs, so `git://[::1]:9418/repo` has the host `[::1]`. The `git` transport passed that host to `to_socket_addrs()` and `async_std::net::TcpStream::connect()`, which can't resolve a bracketed address, so connecting failed with `Could not resolve git server`.
  
  Resolve the address without its brackets, as Git does when it connects. The virtual host sent to the daemon keeps the brackets, which also matches Git: `host=[::1]:9418`.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 17 commits contributed to the release.
- 31 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 14 crates ([`541b4db`](https://github.com/GitoxideLabs/gitoxide/commit/541b4db0a59644b617a8b706b83af23e0b17f7f3))
  - Release gix-error v0.5.3, gix-macros v0.2.2, gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 44 crates ([`df27410`](https://github.com/GitoxideLabs/gitoxide/commit/df27410adf06a49413eb84b9d6bc0a633ff94b78))
  - Merge pull request #3211 from GitoxideLabs/jiff-upgrade ([`12eff45`](https://github.com/GitoxideLabs/gitoxide/commit/12eff45f0e16fa7a9f75086034ccb0198f55b9f3))
  - Upgrade parsing, archive, database, and test dependencies ([`e70c28a`](https://github.com/GitoxideLabs/gitoxide/commit/e70c28a53b6de99a066741bf0285b62527f0a699))
  - Merge pull request #3165 from GitoxideLabs/encoding ([`1b025f7`](https://github.com/GitoxideLabs/gitoxide/commit/1b025f7cda5411be7f77f01a911881431a6aa737))
  - Remove unused charset conversion from `gix-transport`'s reqwest backend ([`9c492e9`](https://github.com/GitoxideLabs/gitoxide/commit/9c492e9f0f42fe049a5ff1955e8b249620567007))
  - Merge pull request #3145 from GitoxideLabs/supersede-3086 ([`54248f1`](https://github.com/GitoxideLabs/gitoxide/commit/54248f165dbec1955ec59874e67932714466dfb5))
  - Merge pull request #3143 from GitoxideLabs/fast-ci ([`c4a28f8`](https://github.com/GitoxideLabs/gitoxide/commit/c4a28f8c9331603ee2e2928974ee587a23026c49))
  - Discover QA work from manifests and share it between local runs and CI ([`8bf25a2`](https://github.com/GitoxideLabs/gitoxide/commit/8bf25a232d00f71f73b964f39d509ac9ae976efe))
  - Merge pull request #3061 from GitoxideLabs/stable-gix ([`5c88568`](https://github.com/GitoxideLabs/gitoxide/commit/5c88568c5ad8ab85ef4d60d64b4ab48958dc3226))
  - Add stable API release checks to `internal-tools` ([`56e6fa4`](https://github.com/GitoxideLabs/gitoxide/commit/56e6fa4e55edd5665b8f3f8c40ff731bc49e0bf3))
  - Merge pull request #3126 from wleeaf/transport-git-ipv6-address ([`c24e68c`](https://github.com/GitoxideLabs/gitoxide/commit/c24e68c288d80322cca9129f94d2d61628d20e77))
  - Review ([`8585482`](https://github.com/GitoxideLabs/gitoxide/commit/85854825023ea44e50ce38f12fdf65ed1605c730))
  - Connect to `git://` URLs with an IPv6 address ([`e996a07`](https://github.com/GitoxideLabs/gitoxide/commit/e996a07101b7616f4ba5acca132667c47b280104))
  - Merge pull request #3117 from GitoxideLabs/release-testtools ([`8929480`](https://github.com/GitoxideLabs/gitoxide/commit/89294801971c59a8379344ca4404aa36f0305761))
  - Release gix-utils v0.5.2, gix-parallel v0.50.1, gix-hashtable v0.18.1, gix-sec v0.16.1, gix-config v0.62.2, gix-ignore v0.24.1, gix-imara-diff v0.3.3, gix-testtools v0.22.0 ([`584a602`](https://github.com/GitoxideLabs/gitoxide/commit/584a602385dd3ad4dacfdd9fd77a13c193a87dfe))
  - Merge pull request #3083 from GitoxideLabs/report-october ([`e87b6ee`](https://github.com/GitoxideLabs/gitoxide/commit/e87b6eefbcaa77156ddee85576c847e395ec0586))

</details>

## 0.62.0 (2026-10-22)

### New Features (BREAKING)

- <csr-id-7111e305d5023aa91cc345f618b7593ae09de255/> allow configuring the `reqwest` HTTP client
  <!-- agent -->
  Applications need to supply a custom TLS configuration, including an explicit
  cryptographic provider, before `reqwest` builds its HTTP client. The existing
  request callback runs too late to configure that client.
  
  Add `reqwest::Options::configure_client` and build the client lazily when the
  first request makes the HTTP options available. Reuse that client for later
  requests, retaining the configured options if a failed worker is restarted.
  Apply Git's redirect policy after customization so the callback cannot replace
  its safeguards for configured request headers or unsafe redirects.
  
  Adding this public option requires existing complete `Options` literals to
  specify `configure_client` or use `..Default::default()`.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 10 commits contributed to the release over the course of 14 calendar days.
- 14 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.2, gix-date v0.18.1, gix-actor v0.44.1, gix-trace v0.3.1, gix-validate v0.13.1, gix-path v0.14.1, gix-quote v0.10.1, gix-command v0.12.1, gix-hash v0.28.1, gix-fs v0.24.1, gix-tempfile v26.0.1, gix-object v0.66.1, gix-glob v0.29.1, gix-attributes v0.37.1, gix-packetline v0.24.1, gix-filter v0.36.1, gix-chunk v0.10.1, gix-commitgraph v0.42.0, gix-revwalk v0.38.0, gix-traverse v0.64.0, gix-worktree-stream v0.39.0, gix-archive v0.39.0, gix-bitmap v0.6.1, gix-lock v26.0.1, gix-index v0.58.0, gix-config-value v0.21.1, gix-pathspec v0.22.1, gix-worktree v0.59.0, gix-imara-diff v0.3.2, gix-diff v0.70.0, gix-blame v0.20.0, gix-ref v0.69.1, gix-config v0.62.1, gix-prompt v0.19.1, gix-url v0.40.1, gix-credentials v0.42.1, gix-discover v0.57.1, gix-dir v0.32.0, gix-mailmap v0.36.1, gix-revision v0.52.0, gix-merge v0.23.0, gix-negotiate v0.38.0, gix-note v0.3.1, gix-zlib v0.4.0, gix-pack v0.77.0, gix-odb v0.87.0, gix-refspec v0.47.1, gix-shallow v0.15.1, gix-transport v0.62.0, gix-protocol v0.68.0, gix-status v0.37.0, gix-submodule v0.36.1, gix-worktree-state v0.37.0, gix v0.90.0, gix-fsck v0.27.1, gitoxide-core v0.64.0, gix-tix v0.6.0, gitoxide v0.61.0, safety bump 21 crates ([`dd39fb6`](https://github.com/GitoxideLabs/gitoxide/commit/dd39fb66e3b1551c9fe849043e39b357a9799ca1))
  - Merge pull request #3075 from GitoxideLabs/fix-fetch ([`ba55049`](https://github.com/GitoxideLabs/gitoxide/commit/ba55049146f0ef100331c423b820d993156ce934))
  - Merge pull request #3059 from cruessler/run-gix-transport-tests-with-sha-256-2 ([`8dc7afd`](https://github.com/GitoxideLabs/gitoxide/commit/8dc7afdeed215558e89f0c49fd87621d46a98307))
  - Review ([`3b74350`](https://github.com/GitoxideLabs/gitoxide/commit/3b74350e5885ebdb2b531bedfe0af0a52aa3e631))
  - Make next gix-transport test GIX_TEST_FIXTURE_HASH-aware ([`e667ba5`](https://github.com/GitoxideLabs/gitoxide/commit/e667ba5784814a1a4fe3126de3bc8dcef2d34a1e))
  - Merge pull request #3054 from GitoxideLabs/pygix ([`09f85be`](https://github.com/GitoxideLabs/gitoxide/commit/09f85be4e3fda42f3e8fd19c53a63758fdf6fb3d))
  - Allow configuring the `reqwest` HTTP client ([`7111e30`](https://github.com/GitoxideLabs/gitoxide/commit/7111e305d5023aa91cc345f618b7593ae09de255))
  - Merge pull request #3053 from GitoxideLabs/various-improvements ([`2d8dcc4`](https://github.com/GitoxideLabs/gitoxide/commit/2d8dcc466750e474e6c51ac636c24259563a26cf))
  - Release gix-error v0.5.1, gix-utils v0.5.1 ([`6d1b686`](https://github.com/GitoxideLabs/gitoxide/commit/6d1b68632cec55fa5d3f752ca97daca4e5485b6c))
  - Merge pull request #3048 from GitoxideLabs/new-release ([`5fccccf`](https://github.com/GitoxideLabs/gitoxide/commit/5fccccfdedd17f7d4b0cc57039d118a3496aa8aa))

</details>

## 0.61.0 (2026-10-08)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 13 commits contributed to the release over the course of 13 calendar days.
- 13 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.0, gix-date v0.18.0, gix-actor v0.44.0, gix-trace v0.3.0, gix-validate v0.13.0, gix-path v0.14.0, gix-utils v0.5.0, gix-quote v0.10.0, gix-command v0.12.0, gix-hash v0.28.0, gix-hashtable v0.18.0, gix-parallel v0.50.0, gix-fs v0.24.0, gix-tempfile v26.0.0, gix-object v0.66.0, gix-glob v0.29.0, gix-attributes v0.37.0, gix-packetline v0.24.0, gix-filter v0.36.0, gix-chunk v0.10.0, gix-commitgraph v0.41.0, gix-revwalk v0.37.0, gix-traverse v0.63.0, gix-worktree-stream v0.38.0, gix-archive v0.38.0, gix-bitmap v0.6.0, gix-lock v26.0.0, gix-index v0.57.0, gix-config-value v0.21.0, gix-pathspec v0.22.0, gix-ignore v0.24.0, gix-worktree v0.58.0, gix-imara-diff v0.3.1, gix-diff v0.69.0, gix-blame v0.19.0, gix-ref v0.69.0, gix-sec v0.16.0, gix-config v0.62.0, gix-prompt v0.19.0, gix-url v0.40.0, gix-credentials v0.42.0, gix-discover v0.57.0, gix-dir v0.31.0, gix-mailmap v0.36.0, gix-revision v0.51.0, gix-merge v0.22.0, gix-negotiate v0.37.0, gix-note v0.3.0, gix-zlib v0.3.0, gix-pack v0.76.0, gix-odb v0.86.0, gix-refspec v0.47.0, gix-shallow v0.15.0, gix-transport v0.61.0, gix-protocol v0.67.0, gix-status v0.36.0, gix-submodule v0.36.0, gix-worktree-state v0.36.0, gix v0.89.0, gix-fsck v0.27.0, gitoxide-core v0.63.0, gix-tix v0.5.0, gitoxide v0.60.0, safety bump 62 crates ([`0115e90`](https://github.com/GitoxideLabs/gitoxide/commit/0115e902fd0334b8f370766993eb17babed3157f))
  - Prepare changelogs prior to release ([`794eeef`](https://github.com/GitoxideLabs/gitoxide/commit/794eeef835f8dde0fc8f4fd1d215f304d28d7f77))
  - Merge pull request #3043 from cruessler/run-gix-transport-tests-with-sha-256 ([`fd88555`](https://github.com/GitoxideLabs/gitoxide/commit/fd8855589b4f4399f73706a6363a80534d7ca297))
  - Review ([`248186c`](https://github.com/GitoxideLabs/gitoxide/commit/248186c09920dd3bc17bee17f89684e639c7afcb))
  - Make first gix-transport test GIX_TEST_FIXTURE_HASH-aware ([`951b9fc`](https://github.com/GitoxideLabs/gitoxide/commit/951b9fcf4254664b12d4b49d2dcaccc7f3adbf3f))
  - Merge pull request #3032 from GitoxideLabs/sec-audit ([`1d7bac7`](https://github.com/GitoxideLabs/gitoxide/commit/1d7bac742f70b72ddda0c7294f4a97566b8db596))
  - Use `bstr` helpers for byte substring searches ([`21b210a`](https://github.com/GitoxideLabs/gitoxide/commit/21b210aab99b30c660d0de497bf2045aefa2fa09))
  - Merge pull request #3033 from GitoxideLabs/gix-cli-progress-cleanup ([`80f4b03`](https://github.com/GitoxideLabs/gitoxide/commit/80f4b03257da9a664468e7b75247023187565a34))
  - Merge pull request #3035 from any-victor/fix/clone-ignores-caller-repository-env ([`d2d078f`](https://github.com/GitoxideLabs/gitoxide/commit/d2d078f25ec2abb18a28a0e635c21d082ef5a830))
  - Review ([`95043b9`](https://github.com/GitoxideLabs/gitoxide/commit/95043b9895c760fb2cf1f9d7bd8c0d7f84c3e619))
  - Merge pull request #3022 from GitoxideLabs/release-testtools ([`f819565`](https://github.com/GitoxideLabs/gitoxide/commit/f819565c2c4c56619c4888acef6cf3b8144cbccb))
  - Use existing error helpers for guards and conversions ([`1c25831`](https://github.com/GitoxideLabs/gitoxide/commit/1c25831152a4ea5a1a016c9b7670a5d1abe25878))
  - Merge pull request #3020 from GitoxideLabs/report-september ([`5fb3dcf`](https://github.com/GitoxideLabs/gitoxide/commit/5fb3dcf6a86ac0c403776c8820bf5d23f187f7e1))

</details>

## 0.60.0 (2026-09-25)

### New Features

- <csr-id-fdcc9b7a16c9f8cc74b1c0c45e97d52aed9cf170/> retain HTTP authentication challenges
  <!-- agent -->
  Credential lookup needs the final server's authentication hints, but HTTP 401
  responses previously lost their headers when converted to permission-denied
  I/O errors. Attach ordered, byte-oriented `WWW-Authenticate` values through
  `client::AuthenticationRequired` while preserving the existing error kind.
  
  Collect challenges in both curl and reqwest. Curl waits for the complete
  header block and unfolds continuation lines. Regression coverage checks
  repeated and mixed-case headers, non-UTF-8 values, redirects, and stale hints
  from earlier responses.

### Bug Fixes

- <csr-id-1068667fa3d97b595e9ee3f3a41cc0ba31066025/> preserve HTTP callback and port parsing failures
  <!-- Byron -->
  rubber stamp, checked diff
  
  <!-- agent -->
  Curl replaces upload and download callback failures with generic transfer
  errors. Keep the original I/O error alongside curl's diagnostic so custom
  retry policies and other classifications remain inspectable after conversion
  to `gix::Error`. Clear the saved callback failure between transfers.
  
  Also retain the integer parser's cause when a virtual-host port is invalid.
  Both conversions previously discarded their sources in `map_err()`.
- <csr-id-3e7f1857e3ca4710173991c15c13453b5afee130/> reject control bytes in git daemon requests
  Reject NUL, CR, and LF in repository paths and virtual hosts at the shared
  git-daemon request serializer before any bytes are written. This addresses
  GHSA-rc7h-wp5f-w3g5 without changing URL handling for other transports.
  
  The regression exercises both inputs through the shared blocking/async transport
  test and verifies that invalid requests produce an error with no output.
  
  Git baseline: a02ea577174ab8ed18f847cf1693f213e0b9c473 (`git_connect_git():
  forbid newlines in host and path`) validates both components before request
  construction. Rust byte strings can additionally retain NUL, and CR is rejected
  with LF to cover both newline forms.

### Changed (BREAKING)

- <csr-id-2c373b2e1789fa3ffb4140f0978080152028a520/> migrate errors to gix-error
  <!-- Byron -->
  
  rubberstamp, but it needs some more work to not repeat `can_retry()`
- <csr-id-4b42e0ce80ae934cae4f102f44c392581758608f/> raise MSRV to Rust 1.88
  <!-- agent -->
  The newly published `dua-core` 3.3 release used by linked-worktree removal
  requires Rust 1.88, so raise every workspace crate and the advertised badge
  together.
  
  Keep the MSRV checks buildable by selecting the latest `sysinfo` and `rusqlite`
  release lines that support Rust 1.88.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 14 commits contributed to the release over the course of 31 calendar days.
- 32 days passed between releases.
- 5 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#2995](https://github.com/GitoxideLabs/gitoxide/issues/2995)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#2995](https://github.com/GitoxideLabs/gitoxide/issues/2995)**
  - Retain HTTP authentication challenges ([`fdcc9b7`](https://github.com/GitoxideLabs/gitoxide/commit/fdcc9b7a16c9f8cc74b1c0c45e97d52aed9cf170))
- **Uncategorized**
  - Release gix-error v0.4.0, gix-date v0.17.0, gix-actor v0.43.0, gix-trace v0.2.0, gix-validate v0.12.0, gix-path v0.13.0, gix-utils v0.4.0, gix-quote v0.9.0, gix-command v0.11.0, gix-features v0.50.0, gix-hash v0.27.0, gix-hashtable v0.17.0, gix-fs v0.23.0, gix-tempfile v25.0.0, gix-object v0.65.0, gix-glob v0.28.0, gix-attributes v0.36.0, gix-packetline v0.23.0, gix-filter v0.35.0, gix-chunk v0.9.0, gix-commitgraph v0.40.0, gix-revwalk v0.36.0, gix-traverse v0.62.0, gix-worktree-stream v0.37.0, gix-archive v0.37.0, gix-bitmap v0.5.0, gix-lock v25.0.0, gix-index v0.56.0, gix-config-value v0.20.0, gix-pathspec v0.21.0, gix-ignore v0.23.0, gix-worktree v0.57.0, gix-imara-diff v0.3.0, gix-diff v0.68.0, gix-blame v0.18.0, gix-ref v0.68.0, gix-sec v0.15.0, gix-config v0.61.0, gix-prompt v0.18.0, gix-url v0.39.0, gix-credentials v0.41.0, gix-discover v0.56.0, gix-dir v0.30.0, gix-mailmap v0.35.0, gix-revision v0.50.0, gix-merge v0.21.0, gix-negotiate v0.36.0, gix-note v0.2.0, gix-zlib v0.2.0, gix-pack v0.75.0, gix-odb v0.85.0, gix-macros v0.2.0, gix-refspec v0.46.0, gix-shallow v0.14.0, gix-transport v0.60.0, gix-protocol v0.66.0, gix-status v0.35.0, gix-submodule v0.35.0, gix-worktree-state v0.35.0, gix v0.88.0, gix-fsck v0.26.0, gitoxide-core v0.62.0, gix-tix v0.4.0, gitoxide v0.59.0, safety bump 60 crates ([`37860b3`](https://github.com/GitoxideLabs/gitoxide/commit/37860b34db26096c8187ef55bdf4b76705142733))
  - Merge pull request #2847 from GitoxideLabs/gix-error-completion ([`6356013`](https://github.com/GitoxideLabs/gitoxide/commit/6356013bca0987c6c97ad7ba9d5347271979b51e))
  - Preserve HTTP callback and port parsing failures ([`1068667`](https://github.com/GitoxideLabs/gitoxide/commit/1068667fa3d97b595e9ee3f3a41cc0ba31066025))
  - Use borrowed exception retry policies in workspace tests ([`807275e`](https://github.com/GitoxideLabs/gitoxide/commit/807275e17c36341516157949b2404ee66c2d4acb))
  - Migrate errors to gix-error ([`2c373b2`](https://github.com/GitoxideLabs/gitoxide/commit/2c373b2e1789fa3ffb4140f0978080152028a520))
  - Merge pull request #2989 from GitoxideLabs/error-conversion-review ([`4b9ff51`](https://github.com/GitoxideLabs/gitoxide/commit/4b9ff511a49f7963e97a669ca82c6f6e833d8ea2))
  - Merge pull request #2996 from GitoxideLabs/credential-helper-non-interactive ([`2fb9b8a`](https://github.com/GitoxideLabs/gitoxide/commit/2fb9b8a66a629e6a3fe9cc1ee02414c11a441dda))
  - Merge pull request #2949 from GitoxideLabs/error-conversion-review ([`a095334`](https://github.com/GitoxideLabs/gitoxide/commit/a0953348e4d27f59222c1782119d2539a778cd4d))
  - Raise MSRV to Rust 1.88 ([`4b42e0c`](https://github.com/GitoxideLabs/gitoxide/commit/4b42e0ce80ae934cae4f102f44c392581758608f))
  - Merge pull request #2955 from GitoxideLabs/transport-url-encoding ([`7e35849`](https://github.com/GitoxideLabs/gitoxide/commit/7e35849b36646cff9722f6906a4527d64818a374))
  - Release gix-path v0.12.6, gix-error v0.3.2, gix-command v0.10.1, gix-transport v0.59.2 ([`888677a`](https://github.com/GitoxideLabs/gitoxide/commit/888677ad2d63a2e3930a02add2de0b4b667a5581))
  - Reject control bytes in git daemon requests ([`3e7f185`](https://github.com/GitoxideLabs/gitoxide/commit/3e7f1857e3ca4710173991c15c13453b5afee130))
  - Merge pull request #2940 from GitoxideLabs/vendor-bisync ([`dda600d`](https://github.com/GitoxideLabs/gitoxide/commit/dda600d7ee29a6bda4cf1047d0d1782e76b16f98))

</details>

## 0.59.2 (2026-09-01)

### Bug Fixes

- <csr-id-3e7f1857e3ca4710173991c15c13453b5afee130/> reject control bytes in git daemon requests
  Reject NUL, CR, and LF in repository paths and virtual hosts at the shared
  git-daemon request serializer before any bytes are written. This addresses
  GHSA-rc7h-wp5f-w3g5 without changing URL handling for other transports.
  
  The regression exercises both inputs through the shared blocking/async transport
  test and verifies that invalid requests produce an error with no output.
  
  Git baseline: a02ea577174ab8ed18f847cf1693f213e0b9c473 (`git_connect_git():
  forbid newlines in host and path`) validates both components before request
  construction. Rust byte strings can additionally retain NUL, and CR is rejected
  with LF to cover both newline forms.

## 0.59.1 (2026-08-24)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 4 commits contributed to the release over the course of 1 calendar day.
- 2 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-packetline v0.22.2, gix-worktree-stream v0.36.1, gix-archive v0.36.1, gix-diff v0.67.1, gix-blame v0.17.1, gix-dir v0.29.1, gix-mailmap v0.34.1, gix-revision v0.49.1, gix-merge v0.20.1, gix-negotiate v0.35.1, gix-note v0.1.1, gix-pack v0.74.2, gix-macros v0.1.6, gix-refspec v0.45.1, gix-transport v0.59.1, gix-protocol v0.65.1, gix-status v0.34.1, gix-worktree-state v0.34.1, gix v0.87.1, gix-fsck v0.25.1, gitoxide-core v0.61.1, gix-tix v0.3.0, gitoxide v0.58.0, safety bump gitoxide v0.58.0 ([`3ebca8b`](https://github.com/GitoxideLabs/gitoxide/commit/3ebca8b66017ab2dd02a38f75f78f485bee1ded8))
  - Merge pull request #2932 from GitoxideLabs/fundamental-types-comp ([`6704303`](https://github.com/GitoxideLabs/gitoxide/commit/6704303ed5ef3403b129e2b6cc4a9214432ffd03))
  - Release gix-error v0.3.1, gix-hash v0.26.2, gix-object v0.64.1, gix-ref v0.67.1, gix-packetline v0.22.1, gix-pack v0.74.1, gix-testtools v0.20.0 ([`e52fe9d`](https://github.com/GitoxideLabs/gitoxide/commit/e52fe9d03e82437a25bdfb1098e7046ec7e1b558))
  - Merge pull request #2933 from GitoxideLabs/report-august ([`b8914ff`](https://github.com/GitoxideLabs/gitoxide/commit/b8914ffda5bc8f6ea851aaf1f720140acfe96dbb))

</details>

## 0.59.0 (2026-08-22)

### Bug Fixes

- <csr-id-60850df267f902ef6b65e8211e6d40aeb45e1970/> preserve encoded HTTP paths across redirects.
  <!-- agent -->
  Resolve relative curl redirects against the original request URL spelling
  so percent-encoded separators remain data instead of changing path segment
  structure.
- <csr-id-156b53de2b7d93087aceee623965110a19750d37/> terminate URL authorities at query and fragment delimiters.
  <!-- agent -->
  gix-url treated everything before the first slash as the authority, so a
  query or fragment could change the parsed host and make gix-transport retain
  an identity across an actual authority change.
  
  End the authority at slash, query, or fragment delimiters, and cover both the
  parser result and redirect identity decision. This addresses
  GHSA-jrcm-326h-gpp8 without changing how the remainder is stored in the path.
  
  Git baseline: git url-parse at da5fa735905c97b9454542bcaba848bcdeac760d
  reports the host before either delimiter.

### New Features

- <csr-id-b1174b69b60b478be24f0b81787e95ac08564e7e/> support cloning a single revision
  <!-- agent -->
  A full object ID passed through with_ref_name() produced an object-ID refspec
  mapping and panicked while clone assumed every mapping had a name. Branch and
  tag checkout also retained ordinary clone tracking semantics instead of offering
  a single-revision mode.
  
  Add PrepareFetch::with_revision() and gix clone --revision for full refs, HEAD,
  and full object IDs. Revision clones use a one source-only implicit refspec,
  detach HEAD to the fetched commit, create no ordinary refs, persist no fetch
  refspec, and disable tag following. Existing with_ref_name() and --ref behavior
  stays unchanged.
  
  This follows Git commit 337855629f59 (builtin/clone: teach git-clone(1) the
  --revision= option) and its t/t5621-clone-revision.sh behavior.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 10 commits contributed to the release over the course of 30 calendar days.
- 30 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#1930](https://github.com/GitoxideLabs/gitoxide/issues/1930)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#1930](https://github.com/GitoxideLabs/gitoxide/issues/1930)**
  - Support cloning a single revision ([`b1174b6`](https://github.com/GitoxideLabs/gitoxide/commit/b1174b69b60b478be24f0b81787e95ac08564e7e))
- **Uncategorized**
  - Update manifests prior to release ([`ebe9095`](https://github.com/GitoxideLabs/gitoxide/commit/ebe9095f2888d3c12447ea5eed9d0afdb0fd5aeb))
  - Merge pull request #2899 from ameyypawar/url-remote-helper ([`dbd162d`](https://github.com/GitoxideLabs/gitoxide/commit/dbd162d38833106425004a325a3a7852596c16f4))
  - Adapt to changes in `gix-url` ([`2648dc1`](https://github.com/GitoxideLabs/gitoxide/commit/2648dc18a600aa3f1bdd062a8e0feadc68affdca))
  - Merge pull request #2824 from GitoxideLabs/fetch-revision ([`7a34c17`](https://github.com/GitoxideLabs/gitoxide/commit/7a34c175866222ba6ebeb108d2594369a97d5526))
  - Merge pull request #2867 from GitoxideLabs/fix-url-authority-parsing ([`cc3ee80`](https://github.com/GitoxideLabs/gitoxide/commit/cc3ee8060ad7a32ee8d2eb9139854be7f7561b70))
  - Release gix-path v0.12.4, gix-command v0.9.2, gix-config-value v0.19.1, gix-url v0.37.1, gix-credentials v0.39.1, gix-transport v0.58.1 ([`ab4fcb0`](https://github.com/GitoxideLabs/gitoxide/commit/ab4fcb0364ec4d01115595198f383b1ad9c29808))
  - Preserve encoded HTTP paths across redirects. ([`60850df`](https://github.com/GitoxideLabs/gitoxide/commit/60850df267f902ef6b65e8211e6d40aeb45e1970))
  - Terminate URL authorities at query and fragment delimiters. ([`156b53d`](https://github.com/GitoxideLabs/gitoxide/commit/156b53de2b7d93087aceee623965110a19750d37))
  - Merge pull request #2812 from GitoxideLabs/report-july ([`ae8845a`](https://github.com/GitoxideLabs/gitoxide/commit/ae8845a47c4c87e0996a119822106cf09036340b))

</details>

## 0.58.1 (2026-08-03)

### Bug Fixes

- <csr-id-60850df267f902ef6b65e8211e6d40aeb45e1970/> preserve encoded HTTP paths across redirects.
  <!-- agent -->
  Resolve relative curl redirects against the original request URL spelling
  so percent-encoded separators remain data instead of changing path segment
  structure.
- <csr-id-156b53de2b7d93087aceee623965110a19750d37/> terminate URL authorities at query and fragment delimiters.
  <!-- agent -->
  gix-url treated everything before the first slash as the authority, so a
  query or fragment could change the parsed host and make gix-transport retain
  an identity across an actual authority change.
  
  End the authority at slash, query, or fragment delimiters, and cover both the
  parser result and redirect identity decision. This addresses
  GHSA-jrcm-326h-gpp8 without changing how the remainder is stored in the path.
  
  Git baseline: git url-parse at da5fa735905c97b9454542bcaba848bcdeac760d
  reports the host before either delimiter.

## 0.58.0 (2026-07-23)

### New Features

- <csr-id-41e1bd7eab6ba68a13fce128c1c9a630c1c14595/> use `gix_path::env::core_dir_program()` for git-upload-pack
  This way it can be found even if not in path, or through Git.

### Bug Fixes

- <csr-id-ac264913e55fa10b2237820ef5ee61aeb50467c7/> re-authenticate smart HTTP redirects
- <csr-id-1228b872bd6f8d9c057db3c7250c28843e8b05cf/> preserve the underlying error when a reqwest request fails without a status
  When the blocking `reqwest` HTTP backend failed without an HTTP status --
  e.g. a connection or TLS failure, as when `http-client-reqwest` is used
  without a TLS feature against an `https://` URL -- it stringified the
  `reqwest::Error` before wrapping it in an `io::Error`. That dead-ended
  `source()`, so callers only saw "An IO error occurred when talking to the
  server" with no way to reach the real cause.
  
  Keep the `reqwest::Error` as the `io::Error`'s source (via
  `io::Error::other`) so the underlying cause is preserved. The HTTP-status
  branch is unchanged.
  
  Adds a `reqwest`-only regression test that drives a refused connection and
  asserts the error source is retained; it runs under the
  `http-client-reqwest` test configuration, which also adds http test
  coverage for that backend.

### Changed (BREAKING)

- <csr-id-c3f2244541f0b6419d30782fbae825d33bd5fe16/> replace `maybe-async` with `bisync`.
  Replace the globally feature-selected maybe-async dependency with bisync 0.3 and
  re-export the locally selected macro mode from gix-protocol.
  
  Also use it to deduplicate portions which previously couldn't be handled.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 22 commits contributed to the release.
- 31 days passed between releases.
- 4 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#2685](https://github.com/GitoxideLabs/gitoxide/issues/2685)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#2685](https://github.com/GitoxideLabs/gitoxide/issues/2685)**
  - Re-authenticate smart HTTP redirects ([`ac26491`](https://github.com/GitoxideLabs/gitoxide/commit/ac264913e55fa10b2237820ef5ee61aeb50467c7))
- **Uncategorized**
  - Release gix-actor v0.41.2, gix-features v0.49.0, gix-hash v0.26.0, gix-hashtable v0.16.0, gix-object v0.63.0, gix-glob v0.27.0, gix-attributes v0.34.0, gix-packetline v0.22.0, gix-filter v0.33.0, gix-fs v0.22.0, gix-chunk v0.7.3, gix-commitgraph v0.38.0, gix-revwalk v0.34.0, gix-traverse v0.60.0, gix-worktree-stream v0.35.0, gix-archive v0.35.0, gix-bitmap v0.3.3, gix-tempfile v24.0.0, gix-lock v24.0.0, gix-index v0.54.0, gix-pathspec v0.19.0, gix-ignore v0.22.0, gix-worktree v0.55.0, gix-imara-diff v0.2.4, gix-diff v0.66.0, gix-blame v0.16.0, gix-ref v0.66.0, gix-config v0.59.0, gix-discover v0.54.0, gix-dir v0.28.0, gix-mailmap v0.33.2, gix-revision v0.48.0, gix-merge v0.19.0, gix-negotiate v0.34.0, gix-zlib v0.1.0, gix-pack v0.73.0, gix-odb v0.83.0, gix-refspec v0.44.0, gix-shallow v0.13.0, gix-transport v0.58.0, gix-protocol v0.64.0, gix-status v0.33.0, gix-submodule v0.33.0, gix-worktree-state v0.33.0, gix v0.86.0, gix-fsck v0.24.0, gitoxide-core v0.60.0, gix-tix v0.1.0, gitoxide v0.56.0, safety bump 40 crates ([`842bc44`](https://github.com/GitoxideLabs/gitoxide/commit/842bc447e3aeacf5d9d36f7f8a01068eda4b7999))
  - Update changelogs prior to release ([`cb6ec7d`](https://github.com/GitoxideLabs/gitoxide/commit/cb6ec7dce283943d811b1600b577f586d7a13e1f))
  - Release gix-trace v0.1.21, gix-validate v0.11.3, gix-path v0.12.3, gix-utils v0.3.5, gix-config-value v0.19.0, gix-prompt v0.16.0, gix-sec v0.14.2, gix-url v0.37.0, gix-credentials v0.39.0, safety bump 18 crates ([`f0ec710`](https://github.com/GitoxideLabs/gitoxide/commit/f0ec71076aa1cef3181b77946ee556a89c651b8e))
  - Merge pull request #2734 from GitoxideLabs/url-parse-convenience ([`e7af50e`](https://github.com/GitoxideLabs/gitoxide/commit/e7af50ea6c686593ba627fcf79fdb228a1f29193))
  - Adapt to changes in gix-url ([`271454b`](https://github.com/GitoxideLabs/gitoxide/commit/271454b5d544e2af2d17db454e72800dbc87acfe))
  - Merge pull request #2728 from GitoxideLabs/try-bisync ([`adf4b7a`](https://github.com/GitoxideLabs/gitoxide/commit/adf4b7af7eed083c871a6572cb41316dcf6e568e))
  - Deduplicate fetch I/O across async and blocking modes ([`2619919`](https://github.com/GitoxideLabs/gitoxide/commit/2619919a2e70b0690f4af2f47f28ad26bf619b7c))
  - Replace `maybe-async` with `bisync`. ([`c3f2244`](https://github.com/GitoxideLabs/gitoxide/commit/c3f2244541f0b6419d30782fbae825d33bd5fe16))
  - Merge pull request #2722 from GitoxideLabs/reasons ([`c16b5a1`](https://github.com/GitoxideLabs/gitoxide/commit/c16b5a1892704b7c72a253bdd74a6848dd61032a))
  - Replace lint allowances with expectations ([`43ff87a`](https://github.com/GitoxideLabs/gitoxide/commit/43ff87a73897b70313e3a58e7de82231be5b59ad))
  - Merge pull request #2714 from GitoxideLabs/fix-credentials-parsing ([`cf3053a`](https://github.com/GitoxideLabs/gitoxide/commit/cf3053a3c18e2de788cdaa9f41b5bd343bdc0091))
  - Release gix-path v0.12.2, gix-error v0.2.5, gix-utils v0.3.4, gix-date v0.15.6, gix-url v0.36.2, gix-credentials v0.38.2 ([`27aec47`](https://github.com/GitoxideLabs/gitoxide/commit/27aec474c113cc885d44631b329454dc1ad0fed2))
  - Merge pull request #2700 from ameyypawar/fix/2313-upload-pack-fallback ([`9884f48`](https://github.com/GitoxideLabs/gitoxide/commit/9884f48a957b9817b72d962224c80f22c5d0de49))
  - Review ([`151a0af`](https://github.com/GitoxideLabs/gitoxide/commit/151a0af0468f0cf832b4f7e029041bfacf0b03f8))
  - Use `gix_path::env::core_dir_program()` for git-upload-pack ([`41e1bd7`](https://github.com/GitoxideLabs/gitoxide/commit/41e1bd7eab6ba68a13fce128c1c9a630c1c14595))
  - Merge pull request #2686 from GitoxideLabs/try-redirect-re-auth ([`d8aeaac`](https://github.com/GitoxideLabs/gitoxide/commit/d8aeaac02e9e95315bc8b5bd2380e3465826e960))
  - Merge pull request #2681 from GitoxideLabs/lossy-url-conversion ([`b893e01`](https://github.com/GitoxideLabs/gitoxide/commit/b893e014d1c94152d60970caa4b699b2a5dceb11))
  - Pin SSH upload-pack paths for SCP-like URLs ([`e94565e`](https://github.com/GitoxideLabs/gitoxide/commit/e94565e848637dc288e6e9a5fb5c49b89f45e481))
  - Merge pull request #2669 from ameyypawar/fix/2140-reqwest-error-source ([`c8fbf29`](https://github.com/GitoxideLabs/gitoxide/commit/c8fbf295d960fc61b0bd112a6dc2c6a256024ae2))
  - Preserve the underlying error when a reqwest request fails without a status ([`1228b87`](https://github.com/GitoxideLabs/gitoxide/commit/1228b872bd6f8d9c057db3c7250c28843e8b05cf))
  - Merge pull request #2646 from GitoxideLabs/report ([`1b1541e`](https://github.com/GitoxideLabs/gitoxide/commit/1b1541ed7a457afd48385c1ee39113949a9f5263))

</details>

## 0.57.2 (2026-06-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 12 commits contributed to the release over the course of 27 calendar days.
- 27 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.15.5, gix-hashtable v0.15.2, gix-object v0.62.0, gix-attributes v0.33.2, gix-filter v0.32.0, gix-revwalk v0.33.0, gix-traverse v0.59.0, gix-worktree-stream v0.34.0, gix-archive v0.34.0, gix-tempfile v23.0.2, gix-index v0.53.0, gix-worktree v0.54.0, gix-imara-diff v0.2.3, gix-diff v0.65.0, gix-blame v0.15.0, gix-ref v0.65.0, gix-config v0.58.0, gix-discover v0.53.0, gix-dir v0.27.0, gix-revision v0.47.0, gix-merge v0.18.0, gix-negotiate v0.33.0, gix-pack v0.72.0, gix-odb v0.82.0, gix-refspec v0.43.0, gix-transport v0.57.2, gix-protocol v0.63.0, gix-status v0.32.0, gix-submodule v0.32.0, gix-worktree-state v0.32.0, gix v0.85.0, gix-fsck v0.23.0, gitoxide-core v0.59.0, gitoxide v0.55.0, safety bump 28 crates ([`6428edc`](https://github.com/GitoxideLabs/gitoxide/commit/6428edc82fc8a16d5ef34ca2d49aa6fdff3645fe))
  - Merge pull request #2656 from GitoxideLabs/dev/aratiu/sha256-transport-fixtures ([`1ad9639`](https://github.com/GitoxideLabs/gitoxide/commit/1ad963935be3cbc01f0abc99e7f50078e0d20433))
  - Review ([`d056a3f`](https://github.com/GitoxideLabs/gitoxide/commit/d056a3f90e05930e433cd3fe921e2b48d93ef2ba))
  - Pin protocol fixtures as binary to preserve line endings ([`00a11c7`](https://github.com/GitoxideLabs/gitoxide/commit/00a11c788c27d3b91e88a556e18e7bdeb8064869))
  - Test v2 http handshake surfaces sha256 object-format ([`f49907e`](https://github.com/GitoxideLabs/gitoxide/commit/f49907eb2a3ce5740520b329e84d13854b5215d8))
  - Test v2 handshake surfaces sha256 object-format ([`e493ebe`](https://github.com/GitoxideLabs/gitoxide/commit/e493ebea01257c679c26398bba0a3c84adfea418))
  - Test sha256 object-format capability parsing ([`6d897ce`](https://github.com/GitoxideLabs/gitoxide/commit/6d897ce043dc9e257d5e633fd74d7f8bdfb2dab4))
  - Merge pull request #2638 from GitoxideLabs/fix-packetline-panic ([`9edeec9`](https://github.com/GitoxideLabs/gitoxide/commit/9edeec91ab122892829bd39455668082e7f4f84e))
  - Release gix-packetline v0.21.5 ([`98d2433`](https://github.com/GitoxideLabs/gitoxide/commit/98d24338eec68080e463d6622ea0fe5798d460c3))
  - Merge pull request #2635 from GitoxideLabs/dependabot/cargo/cargo-7b971a5e8c ([`155ff6d`](https://github.com/GitoxideLabs/gitoxide/commit/155ff6d345ba49ff72cb25c08a8b9dfae8c41bc7))
  - Bump the cargo group with 40 updates ([`9402adc`](https://github.com/GitoxideLabs/gitoxide/commit/9402adc4c854f72906392a157b848a0ff36900a2))
  - Merge pull request #2618 from GitoxideLabs/report ([`f7d4f33`](https://github.com/GitoxideLabs/gitoxide/commit/f7d4f33b58503996ae90497b69ce4c3a757982ac))

</details>

## 0.57.1 (2026-05-26)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 8 commits contributed to the release over the course of 28 calendar days.
- 28 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.4, gix-date v0.15.4, gix-actor v0.41.1, gix-trace v0.1.20, gix-validate v0.11.2, gix-path v0.12.1, gix-utils v0.3.3, gix-features v0.48.1, gix-hash v0.25.1, gix-hashtable v0.15.1, gix-object v0.61.0, gix-glob v0.26.1, gix-quote v0.7.2, gix-attributes v0.33.1, gix-command v0.9.1, gix-packetline v0.21.4, gix-filter v0.31.0, gix-fs v0.21.2, gix-chunk v0.7.2, gix-commitgraph v0.37.1, gix-revwalk v0.32.0, gix-traverse v0.58.0, gix-worktree-stream v0.33.0, gix-archive v0.33.0, gix-bitmap v0.3.2, gix-tempfile v23.0.1, gix-lock v23.0.1, gix-index v0.52.0, gix-config-value v0.18.1, gix-pathspec v0.18.1, gix-ignore v0.21.1, gix-worktree v0.53.0, gix-imara-diff v0.2.2, gix-diff v0.64.0, gix-blame v0.14.0, gix-ref v0.64.0, gix-sec v0.14.1, gix-config v0.57.0, gix-prompt v0.15.1, gix-url v0.36.1, gix-credentials v0.38.1, gix-discover v0.52.0, gix-dir v0.26.0, gix-mailmap v0.33.1, gix-revision v0.46.0, gix-merge v0.17.0, gix-negotiate v0.32.0, gix-pack v0.71.0, gix-odb v0.81.0, gix-refspec v0.42.0, gix-shallow v0.12.1, gix-transport v0.57.1, gix-protocol v0.62.0, gix-status v0.31.0, gix-submodule v0.31.0, gix-worktree-state v0.31.0, gix v0.84.0, gix-fsck v0.22.0, gitoxide-core v0.58.0, gitoxide v0.54.0, safety bump 27 crates ([`10c58bb`](https://github.com/GitoxideLabs/gitoxide/commit/10c58bb56597d9335611da121aac21f9b09b6e5b))
  - Merge pull request #2573 from cruessler/run-gix-traverse-tests-with-sha-256 ([`278d7ec`](https://github.com/GitoxideLabs/gitoxide/commit/278d7ec395124b3ce00db6f3e029265bfec8ccd1))
  - Cleanup the `justfile` and automate feature tests ([`db7b97b`](https://github.com/GitoxideLabs/gitoxide/commit/db7b97b6e3858c44f1ab8c42af2017e8259c64d7))
  - Merge pull request #2568 from GitoxideLabs/dependabot/cargo/cargo-56d6b174d8 ([`ab2fee1`](https://github.com/GitoxideLabs/gitoxide/commit/ab2fee14651202fcb7b3d8178932090c73492014))
  - Update crates to Rust 2024 edition ([`2cb17b2`](https://github.com/GitoxideLabs/gitoxide/commit/2cb17b2e7f6009693a55af907614f705a29d8c29))
  - Remove rust_2018_idioms lint declarations ([`e10d5f6`](https://github.com/GitoxideLabs/gitoxide/commit/e10d5f662df2ee05f973a3167ad215a330ee74e1))
  - Raise MSRV for hash dependency updates ([`3675a8d`](https://github.com/GitoxideLabs/gitoxide/commit/3675a8d61b17845a783bc27912a3f52ac273a4af))
  - Merge pull request #2546 from GitoxideLabs/fix-2545 ([`adb8328`](https://github.com/GitoxideLabs/gitoxide/commit/adb8328952478c443ead5f5a8c6851928b377b37))

</details>

## 0.57.0 (2026-04-28)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 2 commits contributed to the release over the course of 2 calendar days.
- 4 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.3, gix-date v0.15.3, gix-actor v0.41.0, gix-path v0.12.0, gix-features v0.48.0, gix-hash v0.25.0, gix-hashtable v0.15.0, gix-object v0.60.0, gix-glob v0.26.0, gix-attributes v0.33.0, gix-command v0.9.0, gix-filter v0.30.0, gix-fs v0.21.0, gix-commitgraph v0.37.0, gix-revwalk v0.31.0, gix-traverse v0.57.0, gix-worktree-stream v0.32.0, gix-archive v0.32.0, gix-tempfile v23.0.0, gix-lock v23.0.0, gix-index v0.51.0, gix-config-value v0.18.0, gix-pathspec v0.18.0, gix-ignore v0.21.0, gix-worktree v0.52.0, gix-imara-diff v0.2.1, gix-diff v0.63.0, gix-blame v0.13.0, gix-ref v0.63.0, gix-sec v0.14.0, gix-config v0.56.0, gix-prompt v0.15.0, gix-url v0.36.0, gix-credentials v0.38.0, gix-discover v0.51.0, gix-dir v0.25.0, gix-mailmap v0.33.0, gix-revision v0.45.0, gix-merge v0.16.0, gix-negotiate v0.31.0, gix-pack v0.70.0, gix-odb v0.80.0, gix-refspec v0.41.0, gix-shallow v0.12.0, gix-transport v0.57.0, gix-protocol v0.61.0, gix-status v0.30.0, gix-submodule v0.30.0, gix-worktree-state v0.30.0, gix v0.83.0, gix-fsck v0.21.0, gitoxide-core v0.57.0, gitoxide v0.53.0, safety bump 48 crates ([`53f880c`](https://github.com/GitoxideLabs/gitoxide/commit/53f880c7604232c367870088176e42efd8a5b783))
  - Merge pull request #2540 from GitoxideLabs/reporting ([`4d5ba23`](https://github.com/GitoxideLabs/gitoxide/commit/4d5ba231685e8ff36195603c57193aa1cd21fa8e))

</details>

## 0.56.0 (2026-04-24)

### Bug Fixes

- <csr-id-e5d4374240ffc70be778dc4a0ff7cc71dea979ab/> reject cross-authority redirects before reusing auth
  Tighten smart-HTTP redirect handling so credentials are not carried across redirects that change authority.
  
  - treat redirects as valid only when scheme, host, and effective port stay the same
  - reject redirects to a different host or port when deriving the redirected base URL
  - apply the same authority check in the reqwest redirect policy
  - keep the advisory reproducer backend-neutral so the redirected POST assertion holds for both curl and reqwest
  
  This fixes the credential-leak vector covered by `GHSA-9857-6mw7-fq2m`, where Basic auth from the original remote could be forwarded to a redirected endpoint.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 10 commits contributed to the release over the course of 32 calendar days.
- 33 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Update changelogs prior to release ([`f9fbcba`](https://github.com/GitoxideLabs/gitoxide/commit/f9fbcba28278f3fb2ad7969c2d00ac6765165724))
  - Merge pull request #2530 from GitoxideLabs/advisories ([`63b8419`](https://github.com/GitoxideLabs/gitoxide/commit/63b841907ce30b36bb50da5aae3a9e1a06eadf64))
  - Address auto-review ([`7429b15`](https://github.com/GitoxideLabs/gitoxide/commit/7429b1544363d283a47eda2d5e40eb7b00a6efbc))
  - Add corpus-builder scripts when corpus files are available; auto-run artifacts in test suite ([`e64e3b8`](https://github.com/GitoxideLabs/gitoxide/commit/e64e3b8c3454e1c2da3e349e413397775088387e))
  - Add fuzz tests for 10 more crates, and related fixes ([`0396152`](https://github.com/GitoxideLabs/gitoxide/commit/03961523d0208a12b7b480b14d57793049600283))
  - Reject cross-authority redirects before reusing auth ([`e5d4374`](https://github.com/GitoxideLabs/gitoxide/commit/e5d4374240ffc70be778dc4a0ff7cc71dea979ab))
  - Add reproductions for all known advisories ([`392336f`](https://github.com/GitoxideLabs/gitoxide/commit/392336fb1146cad3e97e0b0826f56324d409cb8a))
  - Merge pull request #2518 from GitoxideLabs/improvements ([`444a92b`](https://github.com/GitoxideLabs/gitoxide/commit/444a92b0fa1df406cf2f36f8dbe82c2859e04e0b))
  - Make `package.include` patterns more specific so they don't match ignored files ([`c2c917f`](https://github.com/GitoxideLabs/gitoxide/commit/c2c917fce56c40a9af0d06bd603b7d1d2e51474f))
  - Merge pull request #2480 from GitoxideLabs/report ([`98bae84`](https://github.com/GitoxideLabs/gitoxide/commit/98bae84fe534879899489c6f2c5e8cfcc863116d))

</details>

## 0.55.1 (2026-03-22)

### Documentation

- <csr-id-f4684914255d73b12d4f19fbc9c7591a1f8bd22d/> fix incorrect feature name references in gix-transport
  - Replace 'blocking-http-transport-reqwest' with correct 'http-client-reqwest'
  - Add note that HTTPS is NOT supported by default with http-client-reqwest
  - Users must enable http-client-reqwest-rust-tls or http-client-reqwest-native-tls

### Commit Statistics

<csr-read-only-do-not-edit/>

- 8 commits contributed to the release.
- 28 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.1, gix-date v0.15.1, gix-path v0.11.2, gix-features v0.46.2, gix-hash v0.23.0, gix-hashtable v0.13.0, gix-object v0.58.0, gix-packetline v0.21.2, gix-filter v0.28.0, gix-fs v0.19.2, gix-commitgraph v0.35.0, gix-revwalk v0.29.0, gix-traverse v0.55.0, gix-worktree-stream v0.30.0, gix-archive v0.30.0, gix-tempfile v21.0.2, gix-lock v21.0.2, gix-index v0.49.0, gix-pathspec v0.16.1, gix-ignore v0.19.1, gix-worktree v0.50.0, gix-diff v0.61.0, gix-blame v0.11.0, gix-ref v0.61.0, gix-sec v0.13.2, gix-config v0.54.0, gix-prompt v0.14.1, gix-credentials v0.37.1, gix-discover v0.49.0, gix-dir v0.23.0, gix-revision v0.43.0, gix-merge v0.14.0, gix-negotiate v0.29.0, gix-pack v0.68.0, gix-odb v0.78.0, gix-refspec v0.39.0, gix-shallow v0.10.0, gix-transport v0.55.1, gix-protocol v0.59.0, gix-status v0.28.0, gix-submodule v0.28.0, gix-worktree-state v0.28.0, gix v0.81.0, gix-fsck v0.19.0, gitoxide-core v0.55.0, gitoxide v0.52.0, safety bump 31 crates ([`c389a2c`](https://github.com/GitoxideLabs/gitoxide/commit/c389a2ccb32b36c1178a1352a2bb3229aef3b016))
  - Merge pull request #2454 from GitoxideLabs/dependabot/cargo/cargo-da044b9bb0 ([`6183fd0`](https://github.com/GitoxideLabs/gitoxide/commit/6183fd092d7acd43763fe15be400ce81e7172775))
  - Bump the cargo group with 68 updates ([`6bdb331`](https://github.com/GitoxideLabs/gitoxide/commit/6bdb33145e8aa81ba0dae5caafc675c591569715))
  - Merge pull request #2441 from cruessler/remove-sha-1-from-default-features ([`e8bf096`](https://github.com/GitoxideLabs/gitoxide/commit/e8bf096c07205a41089a697a9726f075d3515643))
  - Adapt to sha1 not being default feature of `gix-hash` ([`e71c703`](https://github.com/GitoxideLabs/gitoxide/commit/e71c703f0b8ca209f8aa912cbaf5aa26551496ef))
  - Merge pull request #2447 from ArcticLampyrid/fix-docs-gix-transport-features ([`f7b21ba`](https://github.com/GitoxideLabs/gitoxide/commit/f7b21ba3ddb224c93644b489259a5a3737cb23f0))
  - Fix incorrect feature name references in gix-transport ([`f468491`](https://github.com/GitoxideLabs/gitoxide/commit/f4684914255d73b12d4f19fbc9c7591a1f8bd22d))
  - Merge pull request #2442 from GitoxideLabs/report ([`f7277f3`](https://github.com/GitoxideLabs/gitoxide/commit/f7277f3c9e3e5130edb714ff5bd3db06b7f589b3))

</details>

## 0.55.0 (2026-02-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 31 calendar days.
- 31 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.0, gix-date v0.15.0, gix-actor v0.40.0, gix-object v0.57.0, gix-quote v0.7.0, gix-attributes v0.31.0, gix-command v0.8.0, gix-filter v0.27.0, gix-chunk v0.7.0, gix-commitgraph v0.34.0, gix-revwalk v0.28.0, gix-traverse v0.54.0, gix-worktree-stream v0.29.0, gix-archive v0.29.0, gix-bitmap v0.3.0, gix-index v0.48.0, gix-pathspec v0.16.0, gix-worktree v0.49.0, gix-diff v0.60.0, gix-blame v0.10.0, gix-ref v0.60.0, gix-config v0.53.0, gix-prompt v0.14.0, gix-url v0.35.2, gix-credentials v0.37.0, gix-discover v0.48.0, gix-dir v0.22.0, gix-mailmap v0.32.0, gix-revision v0.42.0, gix-merge v0.13.0, gix-negotiate v0.28.0, gix-pack v0.67.0, gix-odb v0.77.0, gix-refspec v0.38.0, gix-shallow v0.9.0, gix-transport v0.55.0, gix-protocol v0.58.0, gix-status v0.27.0, gix-submodule v0.27.0, gix-worktree-state v0.27.0, gix v0.80.0, gix-fsck v0.18.0, gitoxide-core v0.54.0, gitoxide v0.51.0, safety bump 42 crates ([`ecf90fc`](https://github.com/GitoxideLabs/gitoxide/commit/ecf90fccb9d43bff320c17f46fdc3f5832533a52))
  - Merge branch 'release' ([`9327b73`](https://github.com/GitoxideLabs/gitoxide/commit/9327b73785227f1322a327cb48fbb0800e1286ae))
  - Release gix-error v0.1.0, gix-date v0.14.0, gix-actor v0.39.0, gix-trace v0.1.18, gix-path v0.11.1, gix-features v0.46.1, gix-hash v0.22.1, gix-object v0.56.0, gix-quote v0.6.2, gix-attributes v0.30.1, gix-command v0.7.1, gix-packetline v0.21.1, gix-filter v0.26.0, gix-fs v0.19.1, gix-chunk v0.6.0, gix-commitgraph v0.33.0, gix-revwalk v0.27.0, gix-traverse v0.53.0, gix-worktree-stream v0.28.0, gix-archive v0.28.0, gix-bitmap v0.2.16, gix-tempfile v21.0.1, gix-lock v21.0.1, gix-index v0.47.0, gix-config-value v0.17.1, gix-pathspec v0.15.1, gix-worktree v0.48.0, gix-diff v0.59.0, gix-blame v0.9.0, gix-ref v0.59.0, gix-sec v0.13.1, gix-config v0.52.0, gix-prompt v0.13.1, gix-url v0.35.1, gix-credentials v0.36.0, gix-discover v0.47.0, gix-dir v0.21.0, gix-mailmap v0.31.0, gix-revision v0.41.0, gix-merge v0.12.0, gix-negotiate v0.27.0, gix-pack v0.66.0, gix-odb v0.76.0, gix-refspec v0.37.0, gix-shallow v0.8.1, gix-transport v0.54.0, gix-protocol v0.57.0, gix-status v0.26.0, gix-submodule v0.26.0, gix-worktree-state v0.26.0, gix v0.79.0, safety bump 35 crates ([`d66ac10`](https://github.com/GitoxideLabs/gitoxide/commit/d66ac1057a5b7bfb608d4e6be585c69fb692bfee))
  - Merge pull request #2407 from GitoxideLabs/dependabot/cargo/cargo-fb4135702f ([`8bceefb`](https://github.com/GitoxideLabs/gitoxide/commit/8bceefbfc5f897517bfdd24744695a82cfa0d5be))
  - Bump the cargo group with 59 updates ([`7ce3c55`](https://github.com/GitoxideLabs/gitoxide/commit/7ce3c5587aec1ca813039c047783b9cb2a106826))
  - Merge pull request #2393 from GitoxideLabs/report ([`f7d0975`](https://github.com/GitoxideLabs/gitoxide/commit/f7d09758d245aaa89409e39bb6ba1ed6b7118ea5))

</details>

## 0.54.0 (2026-02-10)

## 0.53.0 (2026-01-22)

### New Features (BREAKING)

- <csr-id-5c1bd0387f98eee37265a42ba4b6624c783c9a71/> Use `std::ops::ControlFlow` where possible

### Bug Fixes (BREAKING)

- <csr-id-b2e7137423589def637770258b2979372219699a/> remove `curl` default features, add `http-client-curl-rust-ssl` feature to opt-in
  Instead of always forcing the `openssl` dependencies to be used, expose them using with
  the `http-client-curl-rust-ssl` feature toggle, which now needs to be opted in to.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 14 commits contributed to the release over the course of 21 calendar days.
- 22 days passed between releases.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 2 unique issues were worked on: [#2328](https://github.com/GitoxideLabs/gitoxide/issues/2328), [#2363](https://github.com/GitoxideLabs/gitoxide/issues/2363)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#2328](https://github.com/GitoxideLabs/gitoxide/issues/2328)**
  - Update changelogs prior to `gix-transport` release ([`ae8c9d3`](https://github.com/GitoxideLabs/gitoxide/commit/ae8c9d3ff56a38f2cd92c6f5afa9e93434939fe0))
- **[#2363](https://github.com/GitoxideLabs/gitoxide/issues/2363)**
  - Regenerate all changelogs with a more recent CSR version ([`cbbdef5`](https://github.com/GitoxideLabs/gitoxide/commit/cbbdef5095b894a944a526fb57dfebeb0f3ab5eb))
- **Uncategorized**
  - Release gix-error v0.0.0, gix-date v0.13.0, gix-actor v0.38.0, gix-validate v0.11.0, gix-path v0.11.0, gix-features v0.46.0, gix-hash v0.22.0, gix-hashtable v0.12.0, gix-object v0.55.0, gix-glob v0.24.0, gix-attributes v0.30.0, gix-command v0.7.0, gix-packetline v0.21.0, gix-filter v0.25.0, gix-fs v0.19.0, gix-chunk v0.5.0, gix-commitgraph v0.32.0, gix-revwalk v0.26.0, gix-traverse v0.52.0, gix-worktree-stream v0.27.0, gix-archive v0.27.0, gix-tempfile v21.0.0, gix-lock v21.0.0, gix-index v0.46.0, gix-config-value v0.17.0, gix-pathspec v0.15.0, gix-ignore v0.19.0, gix-worktree v0.47.0, gix-diff v0.58.0, gix-blame v0.8.0, gix-ref v0.58.0, gix-sec v0.13.0, gix-config v0.51.0, gix-prompt v0.13.0, gix-url v0.35.0, gix-credentials v0.35.0, gix-discover v0.46.0, gix-dir v0.20.0, gix-mailmap v0.30.0, gix-revision v0.40.0, gix-merge v0.11.0, gix-negotiate v0.26.0, gix-pack v0.65.0, gix-odb v0.75.0, gix-refspec v0.36.0, gix-shallow v0.8.0, gix-transport v0.53.0, gix-protocol v0.56.0, gix-status v0.25.0, gix-submodule v0.25.0, gix-worktree-state v0.25.0, gix v0.78.0, gix-fsck v0.17.0, gitoxide-core v0.53.0, gitoxide v0.50.0, safety bump 50 crates ([`562e684`](https://github.com/GitoxideLabs/gitoxide/commit/562e684319fa649db6a96c0a22d64bbe3c11e9e6))
  - Use `std::ops::ControlFlow` where possible ([`5c1bd03`](https://github.com/GitoxideLabs/gitoxide/commit/5c1bd0387f98eee37265a42ba4b6624c783c9a71))
  - Remove `curl` default features, add `http-client-curl-rust-ssl` feature to opt-in ([`b2e7137`](https://github.com/GitoxideLabs/gitoxide/commit/b2e7137423589def637770258b2979372219699a))
  - Set default-features to false for curl ([`63df17d`](https://github.com/GitoxideLabs/gitoxide/commit/63df17db7c63d2a02cc03b61ba9df33bf601fcfe))
  - Merge pull request #2364 from GitoxideLabs/changelogs ([`0a333e5`](https://github.com/GitoxideLabs/gitoxide/commit/0a333e5941a0a58727c694fcf7dc48f95d7481db))
  - Merge pull request #2346 from GitoxideLabs/release ([`c663b3f`](https://github.com/GitoxideLabs/gitoxide/commit/c663b3f05791db86d2e0a683e26e149f620bf2e4))
  - Release gix-trace v0.1.17, gix-features v0.45.2, gix-command v0.6.5, gix-hash v0.21.2, gix-date v0.12.1, gix-actor v0.37.1, gix-object v0.54.1, gix-filter v0.24.1, gix-fs v0.18.2, gix-tempfile v20.0.1, gix-lock v20.0.1, gix-traverse v0.51.1, gix-index v0.45.1, gix-diff v0.57.1, gix-pack v0.64.1 ([`7be8f90`](https://github.com/GitoxideLabs/gitoxide/commit/7be8f9068ab875ca4123300ba08df9d32fd63941))
  - Merge pull request #2333 from GitoxideLabs/improvements ([`9e1ba5e`](https://github.com/GitoxideLabs/gitoxide/commit/9e1ba5ee6b7e0e032f682097d48664a68891762d))
  - Release gix-command v0.6.4, gix-credentials v0.34.1, gix-transport v0.52.1 ([`3bc0c47`](https://github.com/GitoxideLabs/gitoxide/commit/3bc0c472a8395e9634dd602839e208501f841c11))
  - Merge pull request #2328 from NobodyXu/patch-1 ([`5de660e`](https://github.com/GitoxideLabs/gitoxide/commit/5de660e0779b51288c443d6d44a5ae89519b499c))
  - Bump reqwest to 0.13.1 ([`c8196c6`](https://github.com/GitoxideLabs/gitoxide/commit/c8196c6f7f55328b2518e94c982a93f620515211))
  - Merge pull request #2322 from GitoxideLabs/report ([`211b4fb`](https://github.com/GitoxideLabs/gitoxide/commit/211b4fb5a31792eda91191789f3656c217960986))

</details>

## 0.52.1 (2026-01-02)

Update to the latest version of `reqwest` for improved dependencies.

## 0.52.0 (2025-12-31)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 2 commits contributed to the release over the course of 9 calendar days.
- 9 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.12.0, gix-actor v0.37.0, gix-features v0.45.1, gix-hash v0.21.1, gix-object v0.54.0, gix-filter v0.24.0, gix-fs v0.18.1, gix-revwalk v0.25.0, gix-traverse v0.51.0, gix-worktree-stream v0.26.0, gix-archive v0.26.0, gix-index v0.45.0, gix-worktree v0.46.0, gix-diff v0.57.0, gix-blame v0.7.0, gix-ref v0.57.0, gix-config v0.50.0, gix-credentials v0.34.0, gix-discover v0.45.0, gix-dir v0.19.0, gix-mailmap v0.29.0, gix-revision v0.39.0, gix-merge v0.10.0, gix-negotiate v0.25.0, gix-pack v0.64.0, gix-odb v0.74.0, gix-refspec v0.35.0, gix-transport v0.52.0, gix-protocol v0.55.0, gix-status v0.24.0, gix-submodule v0.24.0, gix-worktree-state v0.24.0, gix v0.77.0, gix-fsck v0.16.0, gitoxide-core v0.52.0, gitoxide v0.49.0, safety bump 32 crates ([`115e208`](https://github.com/GitoxideLabs/gitoxide/commit/115e208b7bc7a96024e64ea872f2731b5125a6e0))
  - Merge pull request #2299 from GitoxideLabs/report ([`d6c5b9d`](https://github.com/GitoxideLabs/gitoxide/commit/d6c5b9d7843c24663ffcf20bd756ea3eb747ca0a))

</details>

## 0.51.0 (2025-12-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 1 commit contributed to the release.
- 30 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.11.1, gix-actor v0.36.1, gix-trace v0.1.16, gix-features v0.45.0, gix-hash v0.21.0, gix-hashtable v0.11.0, gix-object v0.53.0, gix-glob v0.23.0, gix-attributes v0.29.0, gix-filter v0.23.0, gix-fs v0.18.0, gix-commitgraph v0.31.0, gix-revwalk v0.24.0, gix-traverse v0.50.0, gix-worktree-stream v0.25.0, gix-archive v0.25.0, gix-tempfile v20.0.0, gix-lock v20.0.0, gix-index v0.44.0, gix-config-value v0.16.0, gix-pathspec v0.14.0, gix-ignore v0.18.0, gix-worktree v0.45.0, gix-diff v0.56.0, gix-blame v0.6.0, gix-ref v0.56.0, gix-config v0.49.0, gix-prompt v0.12.0, gix-url v0.34.0, gix-credentials v0.33.0, gix-discover v0.44.0, gix-dir v0.18.0, gix-mailmap v0.28.1, gix-revision v0.38.0, gix-merge v0.9.0, gix-negotiate v0.24.0, gix-pack v0.63.0, gix-odb v0.73.0, gix-refspec v0.34.0, gix-shallow v0.7.0, gix-transport v0.51.0, gix-protocol v0.54.0, gix-status v0.23.0, gix-submodule v0.23.0, gix-worktree-state v0.23.0, gix v0.76.0, gix-fsck v0.15.0, gitoxide-core v0.51.0, gitoxide v0.48.0, safety bump 43 crates ([`21fecdf`](https://github.com/GitoxideLabs/gitoxide/commit/21fecdf928336ac5fa3dd1402f92e8200d8aff62))

</details>

## 0.50.0 (2025-11-22)

### Documentation

- <csr-id-6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b/> Remove `doc_auto_cfg` feature to fix docs.rs documentation.
  It is part of `doc_cfg` feature since https://github.com/rust-lang/rust/pull/138907
  
  This fixes the docs.rs build

### Bug Fixes

- <csr-id-9de190ee76a8f0af2bd7a40d09719c2b09a37a24/> forward serde feature to bstr in gix-transport
- <csr-id-0105b352235287de4e756b975335ebe219639d1b/> silence warning for unused client impl

### New Features (BREAKING)

- <csr-id-bce8468443dd490d3e2955b623aa3e97e6fe7bfd/> large portions of the API for greater ease of use

### Bug Fixes (BREAKING)

- <csr-id-87d5419a35298d6627a5695790f91ead698b6fb0/> enable async I/O code independent of blocking_io
- <csr-id-c2050d0ec74e2c2d1d70b68e57bbb79e196796b9/> make gix-transport I/O mode features additive
- <csr-id-35d64b84615eeff9d57ae070fba7c69e1112cbca/> prefer curl over reqwest connections if both are enabled
- <csr-id-b6d58225f6760db7a4b3c47c8d72e346d6295ec9/> move TransportWithoutIO::request() method to I/O-specific traits
- <csr-id-f2c6a19f676f1de9e0b4e0ff77f4e26d817fac7e/> make `gix-packeline` features additive.
  For good measure, everything that was touched is marked as breaking change.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 23 commits contributed to the release.
- 31 days passed between releases.
- 9 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.11.0, gix-actor v0.36.0, gix-path v0.10.22, gix-object v0.52.0, gix-packetline v0.20.0, gix-filter v0.22.0, gix-revwalk v0.23.0, gix-traverse v0.49.0, gix-worktree-stream v0.24.0, gix-archive v0.24.0, gix-index v0.43.0, gix-worktree v0.44.0, gix-diff v0.55.0, gix-blame v0.5.0, gix-ref v0.55.0, gix-config v0.48.0, gix-url v0.33.2, gix-credentials v0.32.0, gix-discover v0.43.0, gix-dir v0.17.0, gix-mailmap v0.28.0, gix-revision v0.37.0, gix-merge v0.8.0, gix-negotiate v0.23.0, gix-pack v0.62.0, gix-odb v0.72.0, gix-refspec v0.33.0, gix-transport v0.50.0, gix-protocol v0.53.0, gix-status v0.22.0, gix-submodule v0.22.0, gix-worktree-state v0.22.0, gix v0.75.0, gix-fsck v0.14.0, gitoxide-core v0.50.0, gitoxide v0.47.0, safety bump 32 crates ([`82ff92f`](https://github.com/GitoxideLabs/gitoxide/commit/82ff92fa943bad88dc7d5bfa100404de477a3608))
  - Merge pull request #2242 from djc/ls-refs ([`0ac3080`](https://github.com/GitoxideLabs/gitoxide/commit/0ac3080d00d753429845e994c19b6baa9bccae21))
  - Refactor ([`48fdf5d`](https://github.com/GitoxideLabs/gitoxide/commit/48fdf5d9d32f45811eba9600f2a3f154c69ce5a9))
  - Merge pull request #2241 from djc/transport-all ([`7ce40ef`](https://github.com/GitoxideLabs/gitoxide/commit/7ce40ef1b9c5d2fc94c12dfeaf7e5793342769a5))
  - Refactor ([`ae65278`](https://github.com/GitoxideLabs/gitoxide/commit/ae65278263c8d65697acfe33207819a7867ad389))
  - Enable async I/O code independent of blocking_io ([`87d5419`](https://github.com/GitoxideLabs/gitoxide/commit/87d5419a35298d6627a5695790f91ead698b6fb0))
  - Forward serde feature to bstr in gix-transport ([`9de190e`](https://github.com/GitoxideLabs/gitoxide/commit/9de190ee76a8f0af2bd7a40d09719c2b09a37a24))
  - Silence warning for unused client impl ([`0105b35`](https://github.com/GitoxideLabs/gitoxide/commit/0105b352235287de4e756b975335ebe219639d1b))
  - Merge pull request #2236 from djc/additive-transport ([`6e89afa`](https://github.com/GitoxideLabs/gitoxide/commit/6e89afacbf1fc8392ce52d5b87f7e85c9bab17a1))
  - Make gix-transport I/O mode features additive ([`c2050d0`](https://github.com/GitoxideLabs/gitoxide/commit/c2050d0ec74e2c2d1d70b68e57bbb79e196796b9))
  - Merge pull request #2232 from djc/prefer-curl ([`f02f215`](https://github.com/GitoxideLabs/gitoxide/commit/f02f215ce83da051eea02948a95709f735d54901))
  - Merge pull request #2231 from djc/move-request ([`6566ec9`](https://github.com/GitoxideLabs/gitoxide/commit/6566ec9b7a1073fecc3a80a36584977a8129f318))
  - Refactor ([`7ce415e`](https://github.com/GitoxideLabs/gitoxide/commit/7ce415e0f9ee11e02d05b75dfb347dc3bc85ad59))
  - Prefer curl over reqwest connections if both are enabled ([`35d64b8`](https://github.com/GitoxideLabs/gitoxide/commit/35d64b84615eeff9d57ae070fba7c69e1112cbca))
  - Move TransportWithoutIO::request() method to I/O-specific traits ([`b6d5822`](https://github.com/GitoxideLabs/gitoxide/commit/b6d58225f6760db7a4b3c47c8d72e346d6295ec9))
  - Merge pull request #2220 from djc/dedup-packetline ([`cbf7445`](https://github.com/GitoxideLabs/gitoxide/commit/cbf7445055357c7bac8b5946fb6e55b04b1a862a))
  - Refactor ([`7289a04`](https://github.com/GitoxideLabs/gitoxide/commit/7289a040aa1c848e13dff4b15ca6eba9e8dc0a30))
  - Large portions of the API for greater ease of use ([`bce8468`](https://github.com/GitoxideLabs/gitoxide/commit/bce8468443dd490d3e2955b623aa3e97e6fe7bfd))
  - Make `gix-packeline` features additive. ([`f2c6a19`](https://github.com/GitoxideLabs/gitoxide/commit/f2c6a19f676f1de9e0b4e0ff77f4e26d817fac7e))
  - Merge pull request #2230 from yuki0iq/doc_auto_cfg ([`fbf9c39`](https://github.com/GitoxideLabs/gitoxide/commit/fbf9c39c3ccd5e7879a2d7918aa157f7923cb8a5))
  - Release gix-date v0.10.7, gix-actor v0.35.6, gix-trace v0.1.15, gix-features v0.44.1, gix-hash v0.20.1, gix-object v0.51.1, gix-glob v0.22.1, gix-attributes v0.28.1, gix-packetline-blocking v0.19.3, gix-commitgraph v0.30.1, gix-archive v0.23.1, gix-tempfile v19.0.1, gix-index v0.42.1, gix-config-value v0.15.3, gix-ignore v0.17.1, gix-worktree v0.43.1, gix-diff v0.54.1, gix-ref v0.54.1, gix-sec v0.12.2, gix-config v0.47.1, gix-url v0.33.1, gix-credentials v0.31.1, gix-mailmap v0.27.4, gix-revision v0.36.1, gix-pack v0.61.1, gix-odb v0.71.1, gix-packetline v0.19.3, gix-transport v0.49.1, gix-protocol v0.52.1, gix-status v0.21.1, gix v0.74.1 ([`bdcce5f`](https://github.com/GitoxideLabs/gitoxide/commit/bdcce5f2c6723ebe489dbe936a4656859ce1c2a5))
  - Remove `doc_auto_cfg` feature to fix docs.rs documentation. ([`6f469a6`](https://github.com/GitoxideLabs/gitoxide/commit/6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b))
  - Merge pull request #2224 from GitoxideLabs/report ([`3313233`](https://github.com/GitoxideLabs/gitoxide/commit/3313233aa4e7009aed0ddf644f4271fd2a98e8d4))

</details>

## 0.49.1 (2025-10-23)

<csr-id-6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b/>

## 0.49.0 (2025-10-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 12 commits contributed to the release over the course of 99 calendar days.
- 99 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-dir v0.16.0, gix-mailmap v0.27.3, gix-revision v0.36.0, gix-merge v0.7.0, gix-negotiate v0.22.0, gix-pack v0.61.0, gix-odb v0.71.0, gix-refspec v0.32.0, gix-shallow v0.6.0, gix-packetline v0.19.2, gix-transport v0.49.0, gix-protocol v0.52.0, gix-status v0.21.0, gix-submodule v0.21.0, gix-worktree-state v0.21.0, gix v0.74.0, gix-fsck v0.13.0, gitoxide-core v0.49.0, gitoxide v0.46.0 ([`49f8d53`](https://github.com/GitoxideLabs/gitoxide/commit/49f8d5373501c82699fec76809f4d445c3327c5a))
  - Release gix-date v0.10.6, gix-utils v0.3.1, gix-actor v0.35.5, gix-trace v0.1.14, gix-validate v0.10.1, gix-path v0.10.21, gix-features v0.44.0, gix-hash v0.20.0, gix-hashtable v0.10.0, gix-object v0.51.0, gix-glob v0.22.0, gix-quote v0.6.1, gix-attributes v0.28.0, gix-command v0.6.3, gix-packetline-blocking v0.19.2, gix-filter v0.21.0, gix-fs v0.17.0, gix-chunk v0.4.12, gix-commitgraph v0.30.0, gix-revwalk v0.22.0, gix-traverse v0.48.0, gix-worktree-stream v0.23.0, gix-archive v0.23.0, gix-bitmap v0.2.15, gix-tempfile v19.0.0, gix-lock v19.0.0, gix-index v0.42.0, gix-config-value v0.15.2, gix-pathspec v0.13.0, gix-ignore v0.17.0, gix-worktree v0.43.0, gix-diff v0.54.0, gix-blame v0.4.0, gix-ref v0.54.0, gix-sec v0.12.1, gix-config v0.47.0, gix-prompt v0.11.2, gix-url v0.33.0, gix-credentials v0.31.0, gix-discover v0.42.0, gix-dir v0.16.0, gix-mailmap v0.27.3, gix-revision v0.36.0, gix-merge v0.7.0, gix-negotiate v0.22.0, gix-pack v0.61.0, gix-odb v0.71.0, gix-refspec v0.32.0, gix-shallow v0.6.0, gix-packetline v0.19.2, gix-transport v0.49.0, gix-protocol v0.52.0, gix-status v0.21.0, gix-submodule v0.21.0, gix-worktree-state v0.21.0, gix v0.74.0, gix-fsck v0.13.0, gitoxide-core v0.49.0, gitoxide v0.46.0, safety bump 42 crates ([`89fb308`](https://github.com/GitoxideLabs/gitoxide/commit/89fb308f1283b404b55916304f7d161fbf13fe10))
  - Merge pull request #2217 from GitoxideLabs/copilot/update-msrv-to-rust-1-82 ([`4da2927`](https://github.com/GitoxideLabs/gitoxide/commit/4da2927629c7ec95b96d62a387c61097e3fc71fa))
  - Fixup Copilot commits and thank clippy ([`b188a7d`](https://github.com/GitoxideLabs/gitoxide/commit/b188a7d834979eaa940fd94ec269367cd922d16d))
  - Update MSRV to 1.82 and replace once_cell with std equivalents ([`6cc8464`](https://github.com/GitoxideLabs/gitoxide/commit/6cc84641cb7be6f70468a90efaafcf142a6b8c4b))
  - Merge pull request #2202 from GitoxideLabs/dependabot/cargo/cargo-4a7155215a ([`9365cc3`](https://github.com/GitoxideLabs/gitoxide/commit/9365cc3ae8ad92ba2703170ac2f9a1e4df2ac3be))
  - Bump the cargo group across 1 directory with 64 updates ([`838ff95`](https://github.com/GitoxideLabs/gitoxide/commit/838ff95cca60c453bd97bd458ce31b384d00347e))
  - Merge pull request #2100 from GitoxideLabs/release ([`202bc6d`](https://github.com/GitoxideLabs/gitoxide/commit/202bc6da79854d1fb6bb32b9c6bb2a6f882c77f5))
  - Release gix-actor v0.35.3, gix-path v0.10.20, gix-features v0.43.1, gix-object v0.50.1 ([`d64f257`](https://github.com/GitoxideLabs/gitoxide/commit/d64f257951754ea70b0179b83f76de957b712211))
  - Merge pull request #2090 from GitoxideLabs/dependabot/cargo/cargo-f147714000 ([`473fe52`](https://github.com/GitoxideLabs/gitoxide/commit/473fe522e84569f77bf38294a412f0d13fa54d63))
  - Bump the cargo group with 41 updates ([`428412c`](https://github.com/GitoxideLabs/gitoxide/commit/428412c9ff05caabb4f8714d5de769603e18a8f9))
  - Merge pull request #2075 from GitoxideLabs/improvements ([`784c046`](https://github.com/GitoxideLabs/gitoxide/commit/784c0465bf87011fe7dbf71a590d3f9e6c8696a8))

</details>

## 0.48.0 (2025-07-15)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 15 commits contributed to the release over the course of 79 calendar days.
- 80 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.10.3, gix-actor v0.35.2, gix-trace v0.1.13, gix-path v0.10.19, gix-features v0.43.0, gix-hash v0.19.0, gix-hashtable v0.9.0, gix-object v0.50.0, gix-glob v0.21.0, gix-attributes v0.27.0, gix-command v0.6.2, gix-packetline-blocking v0.19.1, gix-filter v0.20.0, gix-fs v0.16.0, gix-commitgraph v0.29.0, gix-revwalk v0.21.0, gix-traverse v0.47.0, gix-worktree-stream v0.22.0, gix-archive v0.22.0, gix-tempfile v18.0.0, gix-lock v18.0.0, gix-index v0.41.0, gix-config-value v0.15.1, gix-pathspec v0.12.0, gix-ignore v0.16.0, gix-worktree v0.42.0, gix-diff v0.53.0, gix-blame v0.3.0, gix-ref v0.53.0, gix-sec v0.12.0, gix-config v0.46.0, gix-prompt v0.11.1, gix-url v0.32.0, gix-credentials v0.30.0, gix-discover v0.41.0, gix-dir v0.15.0, gix-mailmap v0.27.2, gix-revision v0.35.0, gix-merge v0.6.0, gix-negotiate v0.21.0, gix-pack v0.60.0, gix-odb v0.70.0, gix-refspec v0.31.0, gix-shallow v0.5.0, gix-packetline v0.19.1, gix-transport v0.48.0, gix-protocol v0.51.0, gix-status v0.20.0, gix-submodule v0.20.0, gix-worktree-state v0.20.0, gix v0.73.0, gix-fsck v0.12.0, gitoxide-core v0.48.0, gitoxide v0.45.0, safety bump 43 crates ([`5a919c4`](https://github.com/GitoxideLabs/gitoxide/commit/5a919c48393020d47c7034946108577dd213b80a))
  - Update changelogs prior to release ([`65037b5`](https://github.com/GitoxideLabs/gitoxide/commit/65037b56918b90ac07454a815b0ed136df2fca3b))
  - Merge pull request #2070 from GitoxideLabs/dependabot/cargo/cargo-827bceb7eb ([`dab97f7`](https://github.com/GitoxideLabs/gitoxide/commit/dab97f7618f160421b6e31de8f3e2f3d11dc2ef2))
  - Bump the cargo group across 1 directory with 68 updates ([`a9a8ea1`](https://github.com/GitoxideLabs/gitoxide/commit/a9a8ea1472532dde03bce4e0afdfa82924af1f96))
  - Merge pull request #2062 from rickprice/minor_documentation_fixups ([`c2eb0c1`](https://github.com/GitoxideLabs/gitoxide/commit/c2eb0c144dd21cac87fd08829f4a5ca02f85008d))
  - Small documentation fixes ([`bfb1c34`](https://github.com/GitoxideLabs/gitoxide/commit/bfb1c34f75997a603b8f85fca75bf9e1ca310be0))
  - Merge pull request #2033 from GitoxideLabs/dependabot/cargo/cargo-b72232998d ([`f8d7c0a`](https://github.com/GitoxideLabs/gitoxide/commit/f8d7c0ad8fa7745c973c6b87e7eee70831300207))
  - Bump the cargo group with 56 updates ([`151e3a5`](https://github.com/GitoxideLabs/gitoxide/commit/151e3a5cca06444eea4c6a362649e66c831673d6))
  - Merge pull request #2014 from GitoxideLabs/zip ([`648022b`](https://github.com/GitoxideLabs/gitoxide/commit/648022b44e12f597cae55cc45830d0a19b87eb4c))
  - Release gix-glob v0.20.1, gix-attributes v0.26.1, gix-command v0.6.1, gix-filter v0.19.2, gix-worktree-stream v0.21.2, gix-archive v0.21.2 ([`f0ed2cc`](https://github.com/GitoxideLabs/gitoxide/commit/f0ed2cc0046f866e67944bff9aef0579c12d5852))
  - Merge pull request #1999 from GitoxideLabs/credential-helper-protocol-fix ([`8d30ab1`](https://github.com/GitoxideLabs/gitoxide/commit/8d30ab1260fa69468b66d6df3297bb2b43530b93))
  - Adapt to changes in `gix-sec` ([`6880175`](https://github.com/GitoxideLabs/gitoxide/commit/6880175ab1bb70af39d18919cb8bfdc1df32b46f))
  - Merge pull request #1975 from GitoxideLabs/improvements ([`28935a5`](https://github.com/GitoxideLabs/gitoxide/commit/28935a56ff91f1fc2c17a7d23b057cf7119144e9))
  - Thanks clippy ([`dbf65c9`](https://github.com/GitoxideLabs/gitoxide/commit/dbf65c95644e6a134e7f9b75e7871479720b4deb))
  - Merge pull request #1971 from GitoxideLabs/new-release ([`8d4c4d1`](https://github.com/GitoxideLabs/gitoxide/commit/8d4c4d1e09f84c962c29d98a686c64228196ac13))

</details>

## 0.47.0 (2025-04-26)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release.
- 1 day passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.10.1, gix-utils v0.3.0, gix-actor v0.35.1, gix-validate v0.10.0, gix-path v0.10.17, gix-features v0.42.1, gix-hash v0.18.0, gix-hashtable v0.8.1, gix-object v0.49.1, gix-glob v0.20.0, gix-quote v0.6.0, gix-attributes v0.26.0, gix-command v0.6.0, gix-packetline-blocking v0.19.0, gix-filter v0.19.1, gix-fs v0.15.0, gix-commitgraph v0.28.0, gix-revwalk v0.20.1, gix-traverse v0.46.1, gix-worktree-stream v0.21.1, gix-archive v0.21.1, gix-tempfile v17.1.0, gix-lock v17.1.0, gix-index v0.40.0, gix-config-value v0.15.0, gix-pathspec v0.11.0, gix-ignore v0.15.0, gix-worktree v0.41.0, gix-diff v0.52.1, gix-blame v0.2.1, gix-ref v0.52.1, gix-sec v0.11.0, gix-config v0.45.1, gix-prompt v0.11.0, gix-url v0.31.0, gix-credentials v0.29.0, gix-discover v0.40.1, gix-dir v0.14.1, gix-mailmap v0.27.1, gix-revision v0.34.1, gix-merge v0.5.1, gix-negotiate v0.20.1, gix-pack v0.59.1, gix-odb v0.69.1, gix-refspec v0.30.1, gix-shallow v0.4.0, gix-packetline v0.19.0, gix-transport v0.47.0, gix-protocol v0.50.1, gix-status v0.19.1, gix-submodule v0.19.1, gix-worktree-state v0.19.0, gix v0.72.1, gix-fsck v0.11.1, gitoxide-core v0.47.1, gitoxide v0.44.0 ([`e104545`](https://github.com/GitoxideLabs/gitoxide/commit/e104545b78951ca882481d4a58f4425a8bc81c87))
  - Bump all prior pratch levels to majors ([`5f7f805`](https://github.com/GitoxideLabs/gitoxide/commit/5f7f80570e1a5522e76ea58cccbb957249a0dffe))
  - Merge pull request #1969 from GitoxideLabs/new-release ([`631f07a`](https://github.com/GitoxideLabs/gitoxide/commit/631f07ad0c1cb93d9da42cf2c8499584fe91880a))

</details>

## 0.46.1 (2025-04-25)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 15 commits contributed to the release.
- 21 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-path v0.10.16, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.1, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.1, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.1, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.1, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.52.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.1, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.1, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.47.0, gitoxide v0.43.0 ([`cc5b696`](https://github.com/GitoxideLabs/gitoxide/commit/cc5b696b7b73277ddcc3ef246714cf80a092cf76))
  - Update more changelogs ([`614b389`](https://github.com/GitoxideLabs/gitoxide/commit/614b389c9eea58af2e82cc7b9942c4367e7ad461))
  - Adjusting changelogs prior to release of gix-path v0.10.16, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.1, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.1, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.1, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.1, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.52.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.1, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.1, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.47.0, gitoxide v0.43.0, safety bump 7 crates ([`49fa9f3`](https://github.com/GitoxideLabs/gitoxide/commit/49fa9f38110ba975d68f5ac3baefeb55f0a0501b))
  - Release gix-date v0.10.0, gix-utils v0.2.1, gix-actor v0.35.0, gix-validate v0.9.5, gix-path v0.10.15, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.0, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.0, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.0, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.0, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.51.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.0, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.0, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.46.0, gitoxide v0.43.0, safety bump 30 crates ([`db0b095`](https://github.com/GitoxideLabs/gitoxide/commit/db0b0957930e3ebb1b3f05ed8d7e7a557eb384a2))
  - Update changelogs prior to release ([`0bf84db`](https://github.com/GitoxideLabs/gitoxide/commit/0bf84dbc041f59efba06adcf422c60b5d6e350f0))
  - Merge pull request #1935 from pierrechevalier83/fix_1923 ([`3b1bef7`](https://github.com/GitoxideLabs/gitoxide/commit/3b1bef7cc40e16b61bcc117ca90ebae21df7c7b1))
  - J fmt ([`c3c6504`](https://github.com/GitoxideLabs/gitoxide/commit/c3c650448f92bcb27194ce0a51f7d604ce87920d))
  - Merge pull request #1957 from EliahKagan/run-ci/versioning ([`5823b22`](https://github.com/GitoxideLabs/gitoxide/commit/5823b22bfcd30123b6859ec9dc62c62ce0737f72))
  - Adapt `Cargo.toml` files in workspace to `gix-features` bump ([`6315536`](https://github.com/GitoxideLabs/gitoxide/commit/63155368cc5074328314f1b3f565e5813df725cf))
  - Merge pull request #1949 from GitoxideLabs/dependabot/cargo/cargo-6893e2988a ([`b5e9059`](https://github.com/GitoxideLabs/gitoxide/commit/b5e905991155ace32ef21464e69a8369a773f02b))
  - Bump the cargo group with 21 updates ([`68e6b2e`](https://github.com/GitoxideLabs/gitoxide/commit/68e6b2e54613fe788d645ea8c942c71a39c6ede1))
  - Merge pull request #1933 from GitoxideLabs/release-gix-features ([`1612c73`](https://github.com/GitoxideLabs/gitoxide/commit/1612c73a16c8d900e1b6ef35b25bd6b3e3f6652a))
  - Release gix-features v0.41.1 ([`fc5faf2`](https://github.com/GitoxideLabs/gitoxide/commit/fc5faf24dfc6d6e1580308ec5e7c12e96e0ccb41))
  - Merge pull request #1919 from GitoxideLabs/release ([`420e730`](https://github.com/GitoxideLabs/gitoxide/commit/420e730f765b91e1d17daca6bb1f99bdb2e54fda))
  - Merge branch 'main' into release ([`1c4d973`](https://github.com/GitoxideLabs/gitoxide/commit/1c4d973ae46fc841b413c5c31e741030902bbab1))

</details>

## 0.46.0 (2025-04-04)

### Changed

- <csr-id-cc7608527eb581fffff4cfe2bcf442c7a547b26a/> don’t send plaintext credentials even with `debug_assertions`
  This should hopefully not be a breaking change, as the same code could
  produce the same behaviour if compiled with different flags. However,
  it’s possible some downstream test suites could be affected and
  will need to opt in to the feature.

### Bug Fixes

- <csr-id-a445b72fcdbb52e2f2ef0b240e41152fa92292f9/> Honor `disallow_shell` in SSH client feature check
  When running an SSH client, the `disallow_shell` option determines
  whether the client command, before arguments, is to be run directly
  or if it is to be run by a shell.
  
  (One example of when it is run directly is if it comes from the
  `GIT_SSH` environment variable, while one example of when it is run
  by a shell is if it comes from the `GIT_SSH_COMMAND` environment
  variable.)
  
  When invoking the client in the most central and common case of
  actually attempting to connect to a remote server, `disallow_shell`
  was already followed. However, in some cases we are not sure what
  kind of SSH client program we have, and so to find that out (so we
  know how to run it to connect to a server), we run a test command,
  to see if it recognizes `-G` as OpenSSH clients do. Often we can
  tell what kind of client program we have without needing to do
  that. But if we do need to do it, we pre-run the client to check.
  In this use, the `disallow_shell` option was not followed, and
  instead the use of a shell was unconditionally treated as allowed.
  
  This fixes that by setting `prepare.use_shell = false` on a
  constructed `gix_command::Prepare` instance, which seems to be the
  prevailing style for achieving this elsewhere in `gix-transport`.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 21 commits contributed to the release.
- 76 days passed between releases.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 2 times to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-dir v0.13.0, gix-mailmap v0.26.0, gix-revision v0.33.0, gix-merge v0.4.0, gix-negotiate v0.19.0, gix-pack v0.58.0, gix-odb v0.68.0, gix-refspec v0.29.0, gix-shallow v0.3.0, gix-packetline v0.18.4, gix-transport v0.46.0, gix-protocol v0.49.0, gix-status v0.18.0, gix-submodule v0.18.0, gix-worktree-state v0.18.0, gix v0.71.0, gix-fsck v0.10.0, gitoxide-core v0.46.0, gitoxide v0.42.0 ([`d248e3d`](https://github.com/GitoxideLabs/gitoxide/commit/d248e3d87d45ca3983cb9fd7c6143dacbd8301cc))
  - Release gix-sec v0.10.12, gix-config v0.44.0, gix-prompt v0.10.0, gix-url v0.30.0, gix-credentials v0.28.0, gix-discover v0.39.0, gix-dir v0.13.0, gix-mailmap v0.26.0, gix-revision v0.33.0, gix-merge v0.4.0, gix-negotiate v0.19.0, gix-pack v0.58.0, gix-odb v0.68.0, gix-refspec v0.29.0, gix-shallow v0.3.0, gix-packetline v0.18.4, gix-transport v0.46.0, gix-protocol v0.49.0, gix-status v0.18.0, gix-submodule v0.18.0, gix-worktree-state v0.18.0, gix v0.71.0, gix-fsck v0.10.0, gitoxide-core v0.46.0, gitoxide v0.42.0 ([`ada5a94`](https://github.com/GitoxideLabs/gitoxide/commit/ada5a9447dc3c210afbd8866fe939c3f3a024226))
  - Merge pull request #1918 from EliahKagan/fix-clippy ([`4d3946f`](https://github.com/GitoxideLabs/gitoxide/commit/4d3946fcbb86c0dffdd881d94ab93598889f77f5))
  - Release gix-date v0.9.4, gix-utils v0.2.0, gix-actor v0.34.0, gix-features v0.41.0, gix-hash v0.17.0, gix-hashtable v0.8.0, gix-path v0.10.15, gix-validate v0.9.4, gix-object v0.48.0, gix-glob v0.19.0, gix-quote v0.5.0, gix-attributes v0.25.0, gix-command v0.5.0, gix-packetline-blocking v0.18.3, gix-filter v0.18.0, gix-fs v0.14.0, gix-commitgraph v0.27.0, gix-revwalk v0.19.0, gix-traverse v0.45.0, gix-worktree-stream v0.20.0, gix-archive v0.20.0, gix-tempfile v17.0.0, gix-lock v17.0.0, gix-index v0.39.0, gix-config-value v0.14.12, gix-pathspec v0.10.0, gix-ignore v0.14.0, gix-worktree v0.40.0, gix-diff v0.51.0, gix-blame v0.1.0, gix-ref v0.51.0, gix-config v0.44.0, gix-prompt v0.10.0, gix-url v0.30.0, gix-credentials v0.28.0, gix-discover v0.39.0, gix-dir v0.13.0, gix-mailmap v0.26.0, gix-revision v0.33.0, gix-merge v0.4.0, gix-negotiate v0.19.0, gix-pack v0.58.0, gix-odb v0.68.0, gix-refspec v0.29.0, gix-shallow v0.3.0, gix-packetline v0.18.4, gix-transport v0.46.0, gix-protocol v0.49.0, gix-status v0.18.0, gix-submodule v0.18.0, gix-worktree-state v0.18.0, gix v0.71.0, gix-fsck v0.10.0, gitoxide-core v0.46.0, gitoxide v0.42.0, safety bump 48 crates ([`b41312b`](https://github.com/GitoxideLabs/gitoxide/commit/b41312b478b0d19efb330970cf36dba45d0fbfbd))
  - Update changelogs prior to release ([`38dff41`](https://github.com/GitoxideLabs/gitoxide/commit/38dff41d09b6841ff52435464e77cd012dce7645))
  - Fix clippy ([`1370420`](https://github.com/GitoxideLabs/gitoxide/commit/1370420a589800a9a0e0918fb3f147f0175405fa))
  - Merge pull request #1907 from EliahKagan/run-ci/raw ([`7b17da6`](https://github.com/GitoxideLabs/gitoxide/commit/7b17da6ca1dce275de0d32d0b0d6c238621e6ee3))
  - Drop trailing `,` just before `)` on same line in function calls ([`66a5ae1`](https://github.com/GitoxideLabs/gitoxide/commit/66a5ae1b586d583066402c801213a55141e2aad6))
  - Use raw literals for more strings with backslashes ([`01bd76d`](https://github.com/GitoxideLabs/gitoxide/commit/01bd76dcacb69d9c21f2fc6063e273a01aebf94f))
  - Merge pull request #1882 from emilazy/push-ylwwuwymlmwt ([`10e41ee`](https://github.com/GitoxideLabs/gitoxide/commit/10e41ee6d1d3607c3d26a66b488d7d1eabc45c6e))
  - Don’t send plaintext credentials even with `debug_assertions` ([`cc76085`](https://github.com/GitoxideLabs/gitoxide/commit/cc7608527eb581fffff4cfe2bcf442c7a547b26a))
  - Merge pull request #1854 from GitoxideLabs/montly-report ([`16a248b`](https://github.com/GitoxideLabs/gitoxide/commit/16a248beddbfbd21621f2bb57aaa82dca35acb19))
  - Thanks clippy ([`8e96ed3`](https://github.com/GitoxideLabs/gitoxide/commit/8e96ed37db680855d194c10673ba2dab28655d95))
  - Merge pull request #1814 from EliahKagan/run-ci/ssh-kind ([`99c2706`](https://github.com/GitoxideLabs/gitoxide/commit/99c270675d01eaf148c45d0a1239dc6e91964109))
  - Thanks clippy ([`c0cbc19`](https://github.com/GitoxideLabs/gitoxide/commit/c0cbc19f90022c79f137e2631f8b88982827d1ec))
  - Allow `result_large_err` on `connect`'s helpers ([`1dd0230`](https://github.com/GitoxideLabs/gitoxide/commit/1dd023063227f5ee4f7876ec262d9cebe308a6df))
  - Factor client feature check from `connect` to helpers ([`9255ccc`](https://github.com/GitoxideLabs/gitoxide/commit/9255ccc8e043513329f3e78d9b0a2616e807121e))
  - Honor `disallow_shell` in SSH client feature check ([`a445b72`](https://github.com/GitoxideLabs/gitoxide/commit/a445b72fcdbb52e2f2ef0b240e41152fa92292f9))
  - Merge pull request #1800 from GitoxideLabs/improvements ([`cc7b614`](https://github.com/GitoxideLabs/gitoxide/commit/cc7b614e541aa4a485f470f36516589619e2de5e))
  - Adapt to changes in `gix-command` ([`28f712e`](https://github.com/GitoxideLabs/gitoxide/commit/28f712e97ebd805cbcffe184203c9089248b0ca8))
  - Merge pull request #1778 from GitoxideLabs/new-release ([`8df0db2`](https://github.com/GitoxideLabs/gitoxide/commit/8df0db2f8fe1832a5efd86d6aba6fb12c4c855de))

</details>

## 0.45.0 (2025-01-18)

<csr-id-17835bccb066bbc47cc137e8ec5d9fe7d5665af0/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release over the course of 27 calendar days.
- 27 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-utils v0.1.14, gix-actor v0.33.2, gix-hash v0.16.0, gix-trace v0.1.12, gix-features v0.40.0, gix-hashtable v0.7.0, gix-path v0.10.14, gix-validate v0.9.3, gix-object v0.47.0, gix-glob v0.18.0, gix-quote v0.4.15, gix-attributes v0.24.0, gix-command v0.4.1, gix-packetline-blocking v0.18.2, gix-filter v0.17.0, gix-fs v0.13.0, gix-chunk v0.4.11, gix-commitgraph v0.26.0, gix-revwalk v0.18.0, gix-traverse v0.44.0, gix-worktree-stream v0.19.0, gix-archive v0.19.0, gix-bitmap v0.2.14, gix-tempfile v16.0.0, gix-lock v16.0.0, gix-index v0.38.0, gix-config-value v0.14.11, gix-pathspec v0.9.0, gix-ignore v0.13.0, gix-worktree v0.39.0, gix-diff v0.50.0, gix-blame v0.0.0, gix-ref v0.50.0, gix-sec v0.10.11, gix-config v0.43.0, gix-prompt v0.9.1, gix-url v0.29.0, gix-credentials v0.27.0, gix-discover v0.38.0, gix-dir v0.12.0, gix-mailmap v0.25.2, gix-revision v0.32.0, gix-merge v0.3.0, gix-negotiate v0.18.0, gix-pack v0.57.0, gix-odb v0.67.0, gix-refspec v0.28.0, gix-shallow v0.2.0, gix-packetline v0.18.3, gix-transport v0.45.0, gix-protocol v0.48.0, gix-status v0.17.0, gix-submodule v0.17.0, gix-worktree-state v0.17.0, gix v0.70.0, gix-fsck v0.9.0, gitoxide-core v0.45.0, gitoxide v0.41.0, safety bump 42 crates ([`dea106a`](https://github.com/GitoxideLabs/gitoxide/commit/dea106a8c4fecc1f0a8f891a2691ad9c63964d25))
  - Update all changelogs prior to release ([`1f6390c`](https://github.com/GitoxideLabs/gitoxide/commit/1f6390c53ba68ce203ae59eb3545e2631dd8a106))
  - Merge pull request #1762 from GitoxideLabs/fix-1759 ([`7ec21bb`](https://github.com/GitoxideLabs/gitoxide/commit/7ec21bb96ce05b29dde74b2efdf22b6e43189aab))
  - Bump `rust-version` to 1.70 ([`17835bc`](https://github.com/GitoxideLabs/gitoxide/commit/17835bccb066bbc47cc137e8ec5d9fe7d5665af0))
  - Merge pull request #1739 from GitoxideLabs/new-release ([`d22937f`](https://github.com/GitoxideLabs/gitoxide/commit/d22937f91b8ecd0ece0930c4df9d580f3819b2fe))

</details>

## 0.44.0 (2024-12-22)

### Bug Fixes

- <csr-id-d41cc0b4073a08d867ea380d564ec8163e257e3f/> don't panic if the handshake wasn't performed - instead return an error.
  This makes the system more reliable, particularly when certain operations are
  performed on Drop, and can happen prematurely.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 28 calendar days.
- 28 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-dir v0.11.0, gix-revision v0.31.1, gix-merge v0.2.0, gix-pack v0.56.0, gix-odb v0.66.0, gix-shallow v0.1.0, gix-packetline v0.18.2, gix-transport v0.44.0, gix-protocol v0.47.0, gix-status v0.16.0, gix-worktree-state v0.16.0, gix v0.69.0, gitoxide-core v0.44.0, gitoxide v0.40.0 ([`beb0ea8`](https://github.com/GitoxideLabs/gitoxide/commit/beb0ea8c4ff94c64b7773772a9d388ccb403f3c1))
  - Release gix-date v0.9.3, gix-object v0.46.1, gix-command v0.4.0, gix-filter v0.16.0, gix-fs v0.12.1, gix-traverse v0.43.1, gix-worktree-stream v0.18.0, gix-archive v0.18.0, gix-ref v0.49.1, gix-prompt v0.9.0, gix-url v0.28.2, gix-credentials v0.26.0, gix-diff v0.49.0, gix-dir v0.11.0, gix-revision v0.31.1, gix-merge v0.2.0, gix-pack v0.56.0, gix-odb v0.66.0, gix-shallow v0.1.0, gix-packetline v0.18.2, gix-transport v0.44.0, gix-protocol v0.47.0, gix-status v0.16.0, gix-worktree-state v0.16.0, gix v0.69.0, gitoxide-core v0.44.0, gitoxide v0.40.0, safety bump 16 crates ([`c1ba571`](https://github.com/GitoxideLabs/gitoxide/commit/c1ba5719132227410abefeb54e3032b015233e94))
  - Update changelogs prior to release ([`7ea8582`](https://github.com/GitoxideLabs/gitoxide/commit/7ea85821c6999e3e6cf50a2a009904e9c38642a4))
  - Merge pull request #1634 from GitoxideLabs/remove-delegates ([`ddeb97f`](https://github.com/GitoxideLabs/gitoxide/commit/ddeb97f550bb95835648841b476d7647dd7c1dc0))
  - Don't panic if the handshake wasn't performed - instead return an error. ([`d41cc0b`](https://github.com/GitoxideLabs/gitoxide/commit/d41cc0b4073a08d867ea380d564ec8163e257e3f))
  - Merge pull request #1701 from GitoxideLabs/release ([`e8b3b41`](https://github.com/GitoxideLabs/gitoxide/commit/e8b3b41dd79b8f4567670b1f89dd8867b6134e9e))

</details>

## 0.43.1 (2024-11-24)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release.
- 33 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-glob v0.17.1, gix-command v0.3.11, gix-filter v0.15.0, gix-chunk v0.4.10, gix-commitgraph v0.25.1, gix-revwalk v0.17.0, gix-traverse v0.43.0, gix-worktree-stream v0.17.0, gix-archive v0.17.0, gix-config-value v0.14.10, gix-lock v15.0.1, gix-ref v0.49.0, gix-sec v0.10.10, gix-config v0.42.0, gix-prompt v0.8.9, gix-url v0.28.1, gix-credentials v0.25.1, gix-ignore v0.12.1, gix-bitmap v0.2.13, gix-index v0.37.0, gix-worktree v0.38.0, gix-diff v0.48.0, gix-discover v0.37.0, gix-pathspec v0.8.1, gix-dir v0.10.0, gix-mailmap v0.25.1, gix-revision v0.31.0, gix-merge v0.1.0, gix-negotiate v0.17.0, gix-pack v0.55.0, gix-odb v0.65.0, gix-packetline v0.18.1, gix-transport v0.43.1, gix-protocol v0.46.1, gix-refspec v0.27.0, gix-status v0.15.0, gix-submodule v0.16.0, gix-worktree-state v0.15.0, gix v0.68.0, gix-fsck v0.8.0, gitoxide-core v0.43.0, gitoxide v0.39.0 ([`4000197`](https://github.com/GitoxideLabs/gitoxide/commit/4000197ecc8cf1a5d79361620e4c114f86476703))
  - Release gix-date v0.9.2, gix-actor v0.33.1, gix-hash v0.15.1, gix-features v0.39.1, gix-validate v0.9.2, gix-object v0.46.0, gix-path v0.10.13, gix-quote v0.4.14, gix-attributes v0.23.1, gix-packetline-blocking v0.18.1, gix-filter v0.15.0, gix-chunk v0.4.10, gix-commitgraph v0.25.1, gix-revwalk v0.17.0, gix-traverse v0.43.0, gix-worktree-stream v0.17.0, gix-archive v0.17.0, gix-config-value v0.14.10, gix-lock v15.0.1, gix-ref v0.49.0, gix-config v0.42.0, gix-prompt v0.8.9, gix-url v0.28.1, gix-credentials v0.25.1, gix-bitmap v0.2.13, gix-index v0.37.0, gix-worktree v0.38.0, gix-diff v0.48.0, gix-discover v0.37.0, gix-pathspec v0.8.1, gix-dir v0.10.0, gix-mailmap v0.25.1, gix-revision v0.31.0, gix-merge v0.1.0, gix-negotiate v0.17.0, gix-pack v0.55.0, gix-odb v0.65.0, gix-packetline v0.18.1, gix-transport v0.43.1, gix-protocol v0.46.1, gix-refspec v0.27.0, gix-status v0.15.0, gix-submodule v0.16.0, gix-worktree-state v0.15.0, gix v0.68.0, gix-fsck v0.8.0, gitoxide-core v0.43.0, gitoxide v0.39.0, safety bump 25 crates ([`8ce4912`](https://github.com/GitoxideLabs/gitoxide/commit/8ce49129a75e21346ceedf7d5f87fa3a34b024e1))
  - Prepare changelogs prior to release ([`bc9d994`](https://github.com/GitoxideLabs/gitoxide/commit/bc9d9943e8499a76fc47a05b63ac5c684187d1ae))
  - Merge pull request #1662 from paolobarbolini/thiserror-v2 ([`7a40648`](https://github.com/GitoxideLabs/gitoxide/commit/7a406481b072728cec089d7c05364f9dbba335a2))
  - Upgrade thiserror to v2.0.0 ([`0f0e4fe`](https://github.com/GitoxideLabs/gitoxide/commit/0f0e4fe121932a8a6302cf950b3caa4c8608fb61))
  - Merge pull request #1642 from GitoxideLabs/new-release ([`db5c9cf`](https://github.com/GitoxideLabs/gitoxide/commit/db5c9cfce93713b4b3e249cff1f8cc1ef146f470))

</details>

## 0.43.0 (2024-10-22)

<csr-id-64ff0a77062d35add1a2dd422bb61075647d1a36/>

### Bug Fixes (BREAKING)

- <csr-id-17573779688e755a786546d5e42ab533088cd726/> remove all workspace dependencies
  The problem is that with them, we don't notice anymore if the crate changes,
  because a dependency changes. That also means that older versions of the dependency
  may stay even though some other crates might pick up a newer version.
  
  Ultimately, this will lead to drift and subtle incompatibilities.
  
  We declare this breaking to enforce a proper re-release.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 23 commits contributed to the release over the course of 89 calendar days.
- 91 days passed between releases.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-merge v0.0.0, gix-negotiate v0.16.0, gix-pack v0.54.0, gix-odb v0.64.0, gix-packetline v0.18.0, gix-transport v0.43.0, gix-protocol v0.46.0, gix-revision v0.30.0, gix-refspec v0.26.0, gix-status v0.14.0, gix-submodule v0.15.0, gix-worktree-state v0.14.0, gix v0.67.0, gix-fsck v0.7.0, gitoxide-core v0.42.0, gitoxide v0.38.0 ([`f1364dc`](https://github.com/GitoxideLabs/gitoxide/commit/f1364dcb8aa66e3d8730e38445b045c5b63c56e6))
  - Release gix-date v0.9.1, gix-utils v0.1.13, gix-actor v0.33.0, gix-hash v0.15.0, gix-trace v0.1.11, gix-features v0.39.0, gix-hashtable v0.6.0, gix-validate v0.9.1, gix-object v0.45.0, gix-path v0.10.12, gix-glob v0.17.0, gix-quote v0.4.13, gix-attributes v0.23.0, gix-command v0.3.10, gix-packetline-blocking v0.18.0, gix-filter v0.14.0, gix-fs v0.12.0, gix-chunk v0.4.9, gix-commitgraph v0.25.0, gix-revwalk v0.16.0, gix-traverse v0.42.0, gix-worktree-stream v0.16.0, gix-archive v0.16.0, gix-config-value v0.14.9, gix-tempfile v15.0.0, gix-lock v15.0.0, gix-ref v0.48.0, gix-sec v0.10.9, gix-config v0.41.0, gix-prompt v0.8.8, gix-url v0.28.0, gix-credentials v0.25.0, gix-ignore v0.12.0, gix-bitmap v0.2.12, gix-index v0.36.0, gix-worktree v0.37.0, gix-diff v0.47.0, gix-discover v0.36.0, gix-pathspec v0.8.0, gix-dir v0.9.0, gix-mailmap v0.25.0, gix-merge v0.0.0, gix-negotiate v0.16.0, gix-pack v0.54.0, gix-odb v0.64.0, gix-packetline v0.18.0, gix-transport v0.43.0, gix-protocol v0.46.0, gix-revision v0.30.0, gix-refspec v0.26.0, gix-status v0.14.0, gix-submodule v0.15.0, gix-worktree-state v0.14.0, gix v0.67.0, gix-fsck v0.7.0, gitoxide-core v0.42.0, gitoxide v0.38.0, safety bump 41 crates ([`3f7e8ee`](https://github.com/GitoxideLabs/gitoxide/commit/3f7e8ee2c5107aec009eada1a05af7941da9cb4d))
  - Merge pull request #1624 from EliahKagan/update-repo-url ([`795962b`](https://github.com/GitoxideLabs/gitoxide/commit/795962b107d86f58b1f7c75006da256d19cc80ad))
  - Update gitoxide repository URLs ([`64ff0a7`](https://github.com/GitoxideLabs/gitoxide/commit/64ff0a77062d35add1a2dd422bb61075647d1a36))
  - Merge pull request #1612 from Byron/merge ([`37c1e4c`](https://github.com/GitoxideLabs/gitoxide/commit/37c1e4c919382c9d213bd5ca299ed659d63ab45d))
  - Thanks clippy ([`af03832`](https://github.com/GitoxideLabs/gitoxide/commit/af0383254422b70d53f27572c415eea2e4154447))
  - Merge pull request #1587 from jayvdb/typos ([`c2bdda4`](https://github.com/GitoxideLabs/gitoxide/commit/c2bdda4f1ad85ee3705b464d1a951f3c9ec50147))
  - Fix typos ([`b12c7c9`](https://github.com/GitoxideLabs/gitoxide/commit/b12c7c931672203380413a2faa5c21dc311e987e))
  - Merge pull request #1557 from Byron/merge-base ([`649f588`](https://github.com/GitoxideLabs/gitoxide/commit/649f5882cbebadf1133fa5f310e09b4aab77217e))
  - Allow empty-docs ([`beba720`](https://github.com/GitoxideLabs/gitoxide/commit/beba7204a50a84b30e3eb81413d968920599e226))
  - Merge branch 'global-lints' ([`37ba461`](https://github.com/GitoxideLabs/gitoxide/commit/37ba4619396974ec9cc41d1e882ac5efaf3816db))
  - A few more missing semicolons ([`fc45c93`](https://github.com/GitoxideLabs/gitoxide/commit/fc45c931c132ac8b6ea4f2e4c3d5f0d19727f46f))
  - Workspace Clippy lint management ([`2e0ce50`](https://github.com/GitoxideLabs/gitoxide/commit/2e0ce506968c112b215ca0056bd2742e7235df48))
  - Merge pull request #1546 from nyurik/semilocons ([`f992fb7`](https://github.com/GitoxideLabs/gitoxide/commit/f992fb773b443454015bd14658cfaa2f3ac07997))
  - Add missing semicolons ([`ec69c88`](https://github.com/GitoxideLabs/gitoxide/commit/ec69c88fc119f3aa1967a7e7f5fca30e3ce97595))
  - Merge branch 'fixes' ([`46cd1ae`](https://github.com/GitoxideLabs/gitoxide/commit/46cd1aed7815d27cdc818edb87641b20b82ba048))
  - Remove all workspace dependencies ([`1757377`](https://github.com/GitoxideLabs/gitoxide/commit/17573779688e755a786546d5e42ab533088cd726))
  - Release gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0 ([`4fe330e`](https://github.com/GitoxideLabs/gitoxide/commit/4fe330e68d10d51b0a7116a7ef8b9ea3b48a224c))
  - Release gix-attributes v0.22.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-config-value v0.14.8, gix-tempfile v14.0.2, gix-ref v0.46.0, gix-sec v0.10.8, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-pathspec v0.7.7, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0 ([`f2b522d`](https://github.com/GitoxideLabs/gitoxide/commit/f2b522df2ddad07f065f43c2dbad49aa726714dd))
  - Release gix-glob v0.16.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-config-value v0.14.8, gix-tempfile v14.0.2, gix-ref v0.46.0, gix-sec v0.10.8, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-pathspec v0.7.7, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0 ([`a65a17f`](https://github.com/GitoxideLabs/gitoxide/commit/a65a17fc396ef49663b0a75cf7b5502d370db269))
  - Release gix-date v0.9.0, gix-actor v0.31.6, gix-validate v0.9.0, gix-object v0.43.0, gix-path v0.10.10, gix-attributes v0.22.4, gix-command v0.3.9, gix-packetline-blocking v0.17.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-ref v0.46.0, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0, safety bump 25 crates ([`d19af16`](https://github.com/GitoxideLabs/gitoxide/commit/d19af16e1d2031d4f0100e76b6cd410a5d252af1))
  - Prepare changelogs prior to release ([`0f25841`](https://github.com/GitoxideLabs/gitoxide/commit/0f2584178ae88e425f1c629eb85b69f3b4310d9f))
  - Release gix-credentials v0.24.4 ([`f6a4eb9`](https://github.com/GitoxideLabs/gitoxide/commit/f6a4eb98740fe4151e293d53a578233119307a58))

</details>

## 0.42.3 (2024-08-22)

A maintenance release without user-facing changes.

## 0.42.2 (2024-07-23)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 7 commits contributed to the release over the course of 32 calendar days.
- 62 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-actor v0.31.5, gix-filter v0.11.3, gix-fs v0.11.2, gix-commitgraph v0.24.3, gix-revwalk v0.13.2, gix-traverse v0.39.2, gix-worktree-stream v0.13.1, gix-archive v0.13.2, gix-config-value v0.14.7, gix-tempfile v14.0.1, gix-ref v0.45.0, gix-sec v0.10.7, gix-config v0.38.0, gix-prompt v0.8.6, gix-url v0.27.4, gix-credentials v0.24.3, gix-ignore v0.11.3, gix-index v0.33.1, gix-worktree v0.34.1, gix-diff v0.44.1, gix-discover v0.33.0, gix-pathspec v0.7.6, gix-dir v0.6.0, gix-mailmap v0.23.5, gix-negotiate v0.13.2, gix-pack v0.51.1, gix-odb v0.61.1, gix-transport v0.42.2, gix-protocol v0.45.2, gix-revision v0.27.2, gix-refspec v0.23.1, gix-status v0.11.0, gix-submodule v0.12.0, gix-worktree-state v0.11.1, gix v0.64.0, gix-fsck v0.4.1, gitoxide-core v0.39.0, gitoxide v0.37.0 ([`6232824`](https://github.com/GitoxideLabs/gitoxide/commit/6232824301847a9786dea0b926796a3187493587))
  - Release gix-glob v0.16.4, gix-attributes v0.22.3, gix-command v0.3.8, gix-filter v0.11.3, gix-fs v0.11.2, gix-commitgraph v0.24.3, gix-revwalk v0.13.2, gix-traverse v0.39.2, gix-worktree-stream v0.13.1, gix-archive v0.13.2, gix-config-value v0.14.7, gix-tempfile v14.0.1, gix-ref v0.45.0, gix-sec v0.10.7, gix-config v0.38.0, gix-prompt v0.8.6, gix-url v0.27.4, gix-credentials v0.24.3, gix-ignore v0.11.3, gix-index v0.33.1, gix-worktree v0.34.1, gix-diff v0.44.1, gix-discover v0.33.0, gix-pathspec v0.7.6, gix-dir v0.6.0, gix-mailmap v0.23.5, gix-negotiate v0.13.2, gix-pack v0.51.1, gix-odb v0.61.1, gix-transport v0.42.2, gix-protocol v0.45.2, gix-revision v0.27.2, gix-refspec v0.23.1, gix-status v0.11.0, gix-submodule v0.12.0, gix-worktree-state v0.11.1, gix v0.64.0, gix-fsck v0.4.1, gitoxide-core v0.39.0, gitoxide v0.37.0 ([`a1b73a6`](https://github.com/GitoxideLabs/gitoxide/commit/a1b73a67c19d9102a2c5a7f574a7a53a86d0094c))
  - Update manifests (by cargo-smart-release) ([`0470df3`](https://github.com/GitoxideLabs/gitoxide/commit/0470df3b8ebb136b219f0057f1e9a7031975cce5))
  - Prepare changelog prior to release ([`99c00cc`](https://github.com/GitoxideLabs/gitoxide/commit/99c00cc3ae9827555e2e1162328bc57038619d1f))
  - Merge branch 'fixes' ([`b4dba1c`](https://github.com/GitoxideLabs/gitoxide/commit/b4dba1c187baba44ee927daa538783f7f424b2f2))
  - Thanks clippy ([`113cbcc`](https://github.com/GitoxideLabs/gitoxide/commit/113cbcc3028e6c6ed6d15980e11d2bf67d033066))
  - Merge branch 'main' into config-key-take-2 ([`9fa1054`](https://github.com/GitoxideLabs/gitoxide/commit/9fa1054a01071180d7b08c8c2b5bd61e9d0d32da))

</details>

## 0.42.1 (2024-05-22)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 30 calendar days.
- 39 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-features v0.38.2, gix-actor v0.31.2, gix-validate v0.8.5, gix-object v0.42.2, gix-command v0.3.7, gix-filter v0.11.2, gix-fs v0.11.0, gix-revwalk v0.13.1, gix-traverse v0.39.1, gix-worktree-stream v0.13.0, gix-archive v0.13.0, gix-tempfile v14.0.0, gix-lock v14.0.0, gix-ref v0.44.0, gix-config v0.37.0, gix-prompt v0.8.5, gix-index v0.33.0, gix-worktree v0.34.0, gix-diff v0.44.0, gix-discover v0.32.0, gix-pathspec v0.7.5, gix-dir v0.5.0, gix-macros v0.1.5, gix-mailmap v0.23.1, gix-negotiate v0.13.1, gix-pack v0.51.0, gix-odb v0.61.0, gix-transport v0.42.1, gix-protocol v0.45.1, gix-revision v0.27.1, gix-status v0.10.0, gix-submodule v0.11.0, gix-worktree-state v0.11.0, gix v0.63.0, gitoxide-core v0.38.0, gitoxide v0.36.0, safety bump 19 crates ([`4f98e94`](https://github.com/GitoxideLabs/gitoxide/commit/4f98e94e0e8b79ed2899b35bef40f3c30b3025b0))
  - Adjust changelogs prior to release ([`9511416`](https://github.com/GitoxideLabs/gitoxide/commit/9511416a6cd0c571233f958c165329c8705c2498))
  - Merge branch 'various-fixes' ([`d6cd449`](https://github.com/GitoxideLabs/gitoxide/commit/d6cd44930fb204b06e2b70fc6965e7705530c47a))
  - Update dependencies ([`cd4de83`](https://github.com/GitoxideLabs/gitoxide/commit/cd4de8327fc195eb862ab6e138f2315a87374f85))
  - Merge branch 'push-wwxrqxuzmolm' ([`048e43e`](https://github.com/GitoxideLabs/gitoxide/commit/048e43e26908b0572852a75780a451460dc152ff))
  - Refactor - address fix suggested by `cargo check` ([`4faf10e`](https://github.com/GitoxideLabs/gitoxide/commit/4faf10e27a942da3da25e659a43e97eb160e79f2))

</details>

## 0.42.0 (2024-04-13)

### Bug Fixes

- <csr-id-f56ad390a5569d0129b7b16632991d18b9ddb4f7/> Prevent usernames with leading `-` from being passed to SSH
  This detects ambiguous usernames in dangerous cases where they
  would be passed to external commands to form SSH connections, if
  they would be misinterpreted as option arguments.
  
  This change is analogous to b06a0dd, hardening `gix-transport` and
  applications that use it against options smuggled in URLs, but for
  the non-mandatory username portion of a URL, rather than the host
  and path portions that were covered there.
  
  For example, commands like these no longer pass `-F...` options to
  `ssh`:
  
  gix clone 'ssh://-Fconfigfile@example.com/abc'
  gix clone -- '-Fconfigfile@example.com:abc/def'
  
  Instead, they refuse to run `ssh`, producing the error:
  
  Error: Username '-Fconfigfile' could be mistaken for a command-line argument
- <csr-id-98cfbec51276bbd6caa48fd6d8942247df091c94/> forward `curl` rustls feature from `gix-transport` to avoid `curl` in `gix`.
  This removes the `curl` dependency just for configuring it, and removes
  a hazard which became evident with reqwest.

### Bug Fixes (BREAKING)

- <csr-id-e30436982903e82a0c635bec58dfee1fff33fed8/> declare `reqwest` dependency update as breaking
  Related to https://github.com/Byron/gitoxide/pull/1327 .

### Commit Statistics

<csr-read-only-do-not-edit/>

- 32 commits contributed to the release.
- 48 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#1328](https://github.com/GitoxideLabs/gitoxide/issues/1328)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#1328](https://github.com/GitoxideLabs/gitoxide/issues/1328)**
  - Forward `curl` rustls feature from `gix-transport` to avoid `curl` in `gix`. ([`98cfbec`](https://github.com/GitoxideLabs/gitoxide/commit/98cfbec51276bbd6caa48fd6d8942247df091c94))
  - Declare `reqwest` dependency update as breaking ([`e304369`](https://github.com/GitoxideLabs/gitoxide/commit/e30436982903e82a0c635bec58dfee1fff33fed8))
- **Uncategorized**
  - Release gix-trace v0.1.9, gix-utils v0.1.12, gix-packetline-blocking v0.17.4, gix-filter v0.11.1, gix-fs v0.10.2, gix-traverse v0.39.0, gix-worktree-stream v0.12.0, gix-archive v0.12.0, gix-config v0.36.1, gix-url v0.27.3, gix-index v0.32.0, gix-worktree v0.33.0, gix-diff v0.43.0, gix-pathspec v0.7.3, gix-dir v0.4.0, gix-pack v0.50.0, gix-odb v0.60.0, gix-transport v0.42.0, gix-protocol v0.45.0, gix-status v0.9.0, gix-worktree-state v0.10.0, gix v0.62.0, gix-fsck v0.4.0, gitoxide-core v0.37.0, gitoxide v0.35.0, safety bump 14 crates ([`095c673`](https://github.com/GitoxideLabs/gitoxide/commit/095c6739b2722a8b9af90776b435ef2da454c0e6))
  - Prepare changelogs prior to release ([`5755271`](https://github.com/GitoxideLabs/gitoxide/commit/57552717f46f96c35ba4ddc0a64434354ef845e9))
  - Merge branch 'strange-usernames' ([`1272542`](https://github.com/GitoxideLabs/gitoxide/commit/1272542e79c29302ada47324d6bb02101393563d))
  - Refactor `gix-transport` with minor edits to comments ([`996310b`](https://github.com/GitoxideLabs/gitoxide/commit/996310ba1408fe746c6de43cb24dc1e809fd4d57))
  - (Re)add a short, more specific comment about user@ ([`03fb64a`](https://github.com/GitoxideLabs/gitoxide/commit/03fb64ac8fca02bed9786b0e832764c1728e6e0e))
  - Use `Url::host_as_argument()` in `ssh::connect()` ([`cf59f57`](https://github.com/GitoxideLabs/gitoxide/commit/cf59f574f97f9a3ca489c603674d0ec76e498e1e))
  - Test that leading-`-` host names aren't used in `-G` check ([`902367f`](https://github.com/GitoxideLabs/gitoxide/commit/902367fb452787a8fd8305676fa9c5a827646490))
  - Try, so far unsuccessfully, to add missing `-G` test ([`524739b`](https://github.com/GitoxideLabs/gitoxide/commit/524739b9189d007dab2f0dde38ce59dabd20d737))
  - Reallow `user@-arg...` in prepare_invocation ([`2911623`](https://github.com/GitoxideLabs/gitoxide/commit/29116236de3ca0ee97f60f1ad4024f74490bb2cd))
  - Start on using {user,host}_as_argument in prepare_invocation ([`4dda375`](https://github.com/GitoxideLabs/gitoxide/commit/4dda375cb1e2b4c7bc656979ac718f919c391b94))
  - Comment gix_transport::client::blocking_io::ssh::connect ([`2e7517e`](https://github.com/GitoxideLabs/gitoxide/commit/2e7517e964af0a0d74e05049db6bcd2527199cb3))
  - Prevent usernames with leading `-` from being passed to SSH ([`f56ad39`](https://github.com/GitoxideLabs/gitoxide/commit/f56ad390a5569d0129b7b16632991d18b9ddb4f7))
  - Add ambiguous user unit tests, and more for hostname ([`5428609`](https://github.com/GitoxideLabs/gitoxide/commit/54286091ebc6e13a8f27f730fa88127e6334cf13))
  - Merge pull request #1341 from szepeviktor/typos ([`55f379b`](https://github.com/GitoxideLabs/gitoxide/commit/55f379bc47065822d078393d83d30c0835a89782))
  - Fix typos ([`f72ecce`](https://github.com/GitoxideLabs/gitoxide/commit/f72ecce45babcad2a0c9b73c79d01ff502907a57))
  - Merge pull request #1333 from cesfahani/fix_zombie_ssh_procs ([`16dc027`](https://github.com/GitoxideLabs/gitoxide/commit/16dc027508d17a5ffb694328ec9218d4ecdaba51))
  - Fix zombie ssh processes from accumulating ([`ba93ef2`](https://github.com/GitoxideLabs/gitoxide/commit/ba93ef272317c697b3eb3e2202c6d7453ce2e5f8))
  - Merge branch 'patch-1' ([`9e9c653`](https://github.com/GitoxideLabs/gitoxide/commit/9e9c653a83df58f8cdfe3a7adb2d824c8a368e72))
  - Remove dep reqwest from gix ([`e3eedd8`](https://github.com/GitoxideLabs/gitoxide/commit/e3eedd8b5326b8de2e6fe8941e1851bdbad673ab))
  - Release gix-packetline v0.17.5, gix-transport v0.41.3, gix v0.61.1 ([`57579f1`](https://github.com/GitoxideLabs/gitoxide/commit/57579f1ee4ef12c214db36325a2a0b2e8b2b14fd))
  - Prepare changelogs prior to release ([`7018a92`](https://github.com/GitoxideLabs/gitoxide/commit/7018a928a405ba0534442f0b538d58f520145376))
  - Merge branch 'patch-1' ([`8fde62b`](https://github.com/GitoxideLabs/gitoxide/commit/8fde62b2617985f835e2e2fa07c735a5158789cf))
  - Turn`curl` into a workspace package ([`adee500`](https://github.com/GitoxideLabs/gitoxide/commit/adee50016007619495c93580e845ae757377c4f0))
  - Adjust expectations to deal with reqwest Content-Length ([`3b8f39d`](https://github.com/GitoxideLabs/gitoxide/commit/3b8f39d64cdf44952fea9a45dc3d40df550e60ec))
  - Make reqwest a workspace package ([`369cf1b`](https://github.com/GitoxideLabs/gitoxide/commit/369cf1b03735617debe1527b3f23247685181e7d))
  - Bump dep reqwest from 0.11.12 to 0.12.0 ([`cdb128c`](https://github.com/GitoxideLabs/gitoxide/commit/cdb128c95b6d6bf26fa098d7f4495f0c6113319f))
  - Release gix-date v0.8.5, gix-hash v0.14.2, gix-trace v0.1.8, gix-utils v0.1.11, gix-features v0.38.1, gix-actor v0.31.0, gix-validate v0.8.4, gix-object v0.42.0, gix-path v0.10.7, gix-glob v0.16.2, gix-quote v0.4.12, gix-attributes v0.22.2, gix-command v0.3.6, gix-filter v0.11.0, gix-fs v0.10.1, gix-chunk v0.4.8, gix-commitgraph v0.24.2, gix-hashtable v0.5.2, gix-revwalk v0.13.0, gix-traverse v0.38.0, gix-worktree-stream v0.11.0, gix-archive v0.11.0, gix-config-value v0.14.6, gix-tempfile v13.1.1, gix-lock v13.1.1, gix-ref v0.43.0, gix-sec v0.10.6, gix-config v0.36.0, gix-prompt v0.8.4, gix-url v0.27.2, gix-credentials v0.24.2, gix-ignore v0.11.2, gix-bitmap v0.2.11, gix-index v0.31.0, gix-worktree v0.32.0, gix-diff v0.42.0, gix-discover v0.31.0, gix-pathspec v0.7.1, gix-dir v0.2.0, gix-macros v0.1.4, gix-mailmap v0.23.0, gix-negotiate v0.13.0, gix-pack v0.49.0, gix-odb v0.59.0, gix-packetline v0.17.4, gix-transport v0.41.2, gix-protocol v0.44.2, gix-revision v0.27.0, gix-refspec v0.23.0, gix-status v0.7.0, gix-submodule v0.10.0, gix-worktree-state v0.9.0, gix v0.60.0, safety bump 26 crates ([`b050327`](https://github.com/GitoxideLabs/gitoxide/commit/b050327e76f234b19be921b78b7b28e034319fdb))
  - Prepare changelogs prior to release ([`52c3bbd`](https://github.com/GitoxideLabs/gitoxide/commit/52c3bbd36b9e94a0f3a78b4ada84d0c08eba27f6))
  - Merge branch 'status' ([`3e5c974`](https://github.com/GitoxideLabs/gitoxide/commit/3e5c974dd62ac134711c6c2f5a5490187a6ea55e))
  - Fix lints for nightly, and clippy ([`f8ce3d0`](https://github.com/GitoxideLabs/gitoxide/commit/f8ce3d0721b6a53713a9392f2451874f520bc44c))

</details>

## 0.41.3 (2024-03-22)

A maintenance release without user-facing changes, but with a `reqwest` update that uses more recent tls and hyper versions.

YANKED: This version requires that the used `gix` crate is also uses the most recently published `gix v0.61.1`, or else
no HTTPS connection can be established at runtime. However, depending on the dependency tree, this isn't guaranteed to happen.
Further, it will definitely not be working correctly when compiled with `gix v0.60.0`, which would also pull this release
into its dependency tree.

## 0.41.2 (2024-03-14)

A maintenance release without user-facing changes.

## 0.41.1 (2024-02-25)

A maintenance release without user-facing changes.

### Chore

- <csr-id-3bd09ef120945a9669321ea856db4079a5dab930/> change `rust-version` manifest field back to 1.65.
  They didn't actually need to be higher to work, and changing them
  unecessarily can break downstream CI.
  
  Let's keep this value as low as possible, and only increase it when
  more recent features are actually used.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 9 commits contributed to the release over the course of 57 calendar days.
- 58 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.8.4, gix-utils v0.1.10, gix-actor v0.30.1, gix-object v0.41.1, gix-path v0.10.6, gix-glob v0.16.1, gix-quote v0.4.11, gix-attributes v0.22.1, gix-command v0.3.5, gix-filter v0.10.0, gix-commitgraph v0.24.1, gix-worktree-stream v0.10.0, gix-archive v0.10.0, gix-config-value v0.14.5, gix-ref v0.42.0, gix-sec v0.10.5, gix-config v0.35.0, gix-prompt v0.8.3, gix-url v0.27.1, gix-credentials v0.24.1, gix-ignore v0.11.1, gix-index v0.30.0, gix-worktree v0.31.0, gix-diff v0.41.0, gix-discover v0.30.0, gix-pathspec v0.7.0, gix-dir v0.1.0, gix-pack v0.48.0, gix-odb v0.58.0, gix-transport v0.41.1, gix-protocol v0.44.1, gix-revision v0.26.1, gix-refspec v0.22.1, gix-status v0.6.0, gix-submodule v0.9.0, gix-worktree-state v0.8.0, gix v0.59.0, gix-fsck v0.3.0, gitoxide-core v0.36.0, gitoxide v0.34.0, safety bump 10 crates ([`45b4470`](https://github.com/GitoxideLabs/gitoxide/commit/45b447045bc826f252129c300c531acde2652c64))
  - Prepare changelogs prior to release ([`f2e111f`](https://github.com/GitoxideLabs/gitoxide/commit/f2e111f768fc1bc6182355261c20b63610cffec7))
  - Release gix-command v0.3.4 ([`8a62fb5`](https://github.com/GitoxideLabs/gitoxide/commit/8a62fb57f7751d3d57273d9430517487e555f999))
  - Release gix-utils v0.1.9, gix-features v0.38.0, gix-actor v0.30.0, gix-object v0.41.0, gix-path v0.10.4, gix-glob v0.16.0, gix-attributes v0.22.0, gix-command v0.3.3, gix-packetline-blocking v0.17.3, gix-filter v0.9.0, gix-fs v0.10.0, gix-commitgraph v0.24.0, gix-revwalk v0.12.0, gix-traverse v0.37.0, gix-worktree-stream v0.9.0, gix-archive v0.9.0, gix-config-value v0.14.4, gix-tempfile v13.0.0, gix-lock v13.0.0, gix-ref v0.41.0, gix-sec v0.10.4, gix-config v0.34.0, gix-url v0.27.0, gix-credentials v0.24.0, gix-ignore v0.11.0, gix-index v0.29.0, gix-worktree v0.30.0, gix-diff v0.40.0, gix-discover v0.29.0, gix-mailmap v0.22.0, gix-negotiate v0.12.0, gix-pack v0.47.0, gix-odb v0.57.0, gix-pathspec v0.6.0, gix-packetline v0.17.3, gix-transport v0.41.0, gix-protocol v0.44.0, gix-revision v0.26.0, gix-refspec v0.22.0, gix-status v0.5.0, gix-submodule v0.8.0, gix-worktree-state v0.7.0, gix v0.58.0, safety bump 39 crates ([`eb6aa8f`](https://github.com/GitoxideLabs/gitoxide/commit/eb6aa8f502314f886fc4ea3d52ab220763968208))
  - Prepare changelogs prior to release ([`6a2e0be`](https://github.com/GitoxideLabs/gitoxide/commit/6a2e0bebfdf012dc2ed0ff2604086081f2a0f96d))
  - Release gix-trace v0.1.7, gix-features v0.37.2, gix-commitgraph v0.23.2, gix-traverse v0.36.2, gix-index v0.28.2 ([`b6c04c8`](https://github.com/GitoxideLabs/gitoxide/commit/b6c04c87b426bf36a059df8dc52b56d384b27b79))
  - Release gix-date v0.8.3, gix-hash v0.14.1, gix-trace v0.1.6, gix-features v0.37.1, gix-actor v0.29.1, gix-validate v0.8.3, gix-object v0.40.1, gix-path v0.10.3, gix-glob v0.15.1, gix-quote v0.4.10, gix-attributes v0.21.1, gix-command v0.3.2, gix-packetline-blocking v0.17.2, gix-utils v0.1.8, gix-filter v0.8.1, gix-fs v0.9.1, gix-chunk v0.4.7, gix-commitgraph v0.23.1, gix-hashtable v0.5.1, gix-revwalk v0.11.1, gix-traverse v0.36.1, gix-worktree-stream v0.8.1, gix-archive v0.8.1, gix-config-value v0.14.3, gix-tempfile v12.0.1, gix-lock v12.0.1, gix-ref v0.40.1, gix-sec v0.10.3, gix-config v0.33.1, gix-prompt v0.8.2, gix-url v0.26.1, gix-credentials v0.23.1, gix-ignore v0.10.1, gix-bitmap v0.2.10, gix-index v0.28.1, gix-worktree v0.29.1, gix-diff v0.39.1, gix-discover v0.28.1, gix-macros v0.1.3, gix-mailmap v0.21.1, gix-negotiate v0.11.1, gix-pack v0.46.1, gix-odb v0.56.1, gix-pathspec v0.5.1, gix-packetline v0.17.2, gix-transport v0.40.1, gix-protocol v0.43.1, gix-revision v0.25.1, gix-refspec v0.21.1, gix-status v0.4.1, gix-submodule v0.7.1, gix-worktree-state v0.6.1, gix v0.57.1 ([`972241f`](https://github.com/GitoxideLabs/gitoxide/commit/972241f1904944e8b6e84c6aa1649a49be7a85c3))
  - Merge branch 'msrv' ([`8c492d7`](https://github.com/GitoxideLabs/gitoxide/commit/8c492d7b7e6e5d520b1e3ffeb489eeb88266aa75))
  - Change `rust-version` manifest field back to 1.65. ([`3bd09ef`](https://github.com/GitoxideLabs/gitoxide/commit/3bd09ef120945a9669321ea856db4079a5dab930))

</details>

## 0.41.0 (2024-01-20)

A maintenance release without user-facing changes.

## 0.40.1 (2023-12-30)

<csr-id-3bd09ef120945a9669321ea856db4079a5dab930/>

## 0.40.0 (2023-12-29)

<csr-id-aea89c3ad52f1a800abb620e9a4701bdf904ff7d/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 7 commits contributed to the release over the course of 21 calendar days.
- 23 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.8.2, gix-hash v0.14.0, gix-trace v0.1.5, gix-features v0.37.0, gix-actor v0.29.0, gix-validate v0.8.2, gix-object v0.40.0, gix-path v0.10.2, gix-glob v0.15.0, gix-quote v0.4.9, gix-attributes v0.21.0, gix-command v0.3.1, gix-packetline-blocking v0.17.1, gix-utils v0.1.7, gix-filter v0.8.0, gix-fs v0.9.0, gix-chunk v0.4.6, gix-commitgraph v0.23.0, gix-hashtable v0.5.0, gix-revwalk v0.11.0, gix-traverse v0.36.0, gix-worktree-stream v0.8.0, gix-archive v0.8.0, gix-config-value v0.14.2, gix-tempfile v12.0.0, gix-lock v12.0.0, gix-ref v0.40.0, gix-sec v0.10.2, gix-config v0.33.0, gix-prompt v0.8.1, gix-url v0.26.0, gix-credentials v0.23.0, gix-ignore v0.10.0, gix-bitmap v0.2.9, gix-index v0.28.0, gix-worktree v0.29.0, gix-diff v0.39.0, gix-discover v0.28.0, gix-macros v0.1.2, gix-mailmap v0.21.0, gix-negotiate v0.11.0, gix-pack v0.46.0, gix-odb v0.56.0, gix-pathspec v0.5.0, gix-packetline v0.17.1, gix-transport v0.40.0, gix-protocol v0.43.0, gix-revision v0.25.0, gix-refspec v0.21.0, gix-status v0.4.0, gix-submodule v0.7.0, gix-worktree-state v0.6.0, gix v0.57.0, gix-fsck v0.2.0, gitoxide-core v0.35.0, gitoxide v0.33.0, safety bump 40 crates ([`e1aae19`](https://github.com/GitoxideLabs/gitoxide/commit/e1aae191d7421c748913c92e2c5883274331dd20))
  - Prepare changelogs of next release ([`e78a92b`](https://github.com/GitoxideLabs/gitoxide/commit/e78a92bfeda168b2f35bb7ba9a94175cdece12f2))
  - Merge branch 'maintenance' ([`4454c9d`](https://github.com/GitoxideLabs/gitoxide/commit/4454c9d66c32a1de75a66639016c73edbda3bd34))
  - Upgrade MSRV to v1.70 ([`aea89c3`](https://github.com/GitoxideLabs/gitoxide/commit/aea89c3ad52f1a800abb620e9a4701bdf904ff7d))
  - Merge branch 'main' into fix-1183 ([`1691ba6`](https://github.com/GitoxideLabs/gitoxide/commit/1691ba669537f4a39ebb0891747dc509a6aedbef))
  - Merge branch '32bit' ([`ff1542c`](https://github.com/GitoxideLabs/gitoxide/commit/ff1542cedf3072a8c7c493d454aef5cc61de6d4c))
  - Update `prodash` to latest version ([`97f62cb`](https://github.com/GitoxideLabs/gitoxide/commit/97f62cb183cc36d6045c9320697bb0b4755d6f6b))

</details>

## 0.39.0 (2023-12-06)

### New Features

- <csr-id-bc44497606656cddc4f18a0acb272c34b8df4ba8/> trace credential helper invocations.
  This should make it easier to understand what's going on in case
  something isn't working as expected.

### Bug Fixes

- <csr-id-9e6ae011f9dc48fe8a79fe17b90cfaa6c9e1a64c/> `http::Error::InitHttpClient` adds a missing word that makes the message less confusing
  Also validate that a source is present.
- <csr-id-95847091dc7e37ae6cafb07d698c27661953d530/> assure we flush before turning a writer into a reader.
  Otherwise it might be that the write-end still isn't flushed, so
  the receiver didn't get the message it's waiting on, which wouild
  cause us to deadlock while waiting for a response from the remote.

### New Features (BREAKING)

- <csr-id-dfec2813f79cd52727d3e2d8b824b9277b4aae0e/> Add `ssl_verify` field to `client::http::Options`.
  Currently this option only works in the curl backend.
- <csr-id-c3edef1c0c49accbb037bdf086dade3ed0e5e507/> make it possible to trace incoming and outgoing packetlines.
  Due to the way this is (and has to be) setup, unfortunately one
  has to integrate that with two crates, instead of just one.
  
  This changes touches multiple crates, most of which receive a single
  boolean as last argument to indicate whether the tracing should
  happen in the first place.

### Bug Fixes (BREAKING)

- <csr-id-88f8b342ab317696bcab8a0fe75c042e7290a75c/> Remove unsafe transmute of should_interrupt
  Adds a lifetime to the ExtendedBufRead trait to specify how long the
  callback provided must live.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 24 commits contributed to the release.
- 54 days passed between releases.
- 6 commits were understood as [conventional](https://www.conventionalcommits.org).
- 3 unique issues were worked on: [#1061](https://github.com/GitoxideLabs/gitoxide/issues/1061), [#1075](https://github.com/GitoxideLabs/gitoxide/issues/1075), [#1103](https://github.com/GitoxideLabs/gitoxide/issues/1103)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#1061](https://github.com/GitoxideLabs/gitoxide/issues/1061)**
  - Assure we flush before turning a writer into a reader. ([`9584709`](https://github.com/GitoxideLabs/gitoxide/commit/95847091dc7e37ae6cafb07d698c27661953d530))
- **[#1075](https://github.com/GitoxideLabs/gitoxide/issues/1075)**
  - `http::Error::InitHttpClient` adds a missing word that makes the message less confusing ([`9e6ae01`](https://github.com/GitoxideLabs/gitoxide/commit/9e6ae011f9dc48fe8a79fe17b90cfaa6c9e1a64c))
- **[#1103](https://github.com/GitoxideLabs/gitoxide/issues/1103)**
  - Trace credential helper invocations. ([`bc44497`](https://github.com/GitoxideLabs/gitoxide/commit/bc44497606656cddc4f18a0acb272c34b8df4ba8))
- **Uncategorized**
  - Release gix-worktree v0.28.0, gix-diff v0.38.0, gix-discover v0.27.0, gix-macros v0.1.1, gix-mailmap v0.20.1, gix-negotiate v0.10.0, gix-pack v0.45.0, gix-odb v0.55.0, gix-pathspec v0.4.1, gix-packetline v0.17.0, gix-transport v0.39.0, gix-protocol v0.42.0, gix-revision v0.24.0, gix-refspec v0.20.0, gix-status v0.3.0, gix-submodule v0.6.0, gix-worktree-state v0.5.0, gix v0.56.0, gix-fsck v0.1.0, gitoxide-core v0.34.0, gitoxide v0.32.0 ([`d3fd11e`](https://github.com/GitoxideLabs/gitoxide/commit/d3fd11ec3783843d4e49081e1d14359ed9714b5f))
  - Release gix-date v0.8.1, gix-hash v0.13.2, gix-trace v0.1.4, gix-features v0.36.1, gix-actor v0.28.1, gix-validate v0.8.1, gix-object v0.39.0, gix-path v0.10.1, gix-glob v0.14.1, gix-quote v0.4.8, gix-attributes v0.20.1, gix-command v0.3.0, gix-packetline-blocking v0.17.0, gix-utils v0.1.6, gix-filter v0.7.0, gix-fs v0.8.1, gix-chunk v0.4.5, gix-commitgraph v0.22.1, gix-hashtable v0.4.1, gix-revwalk v0.10.0, gix-traverse v0.35.0, gix-worktree-stream v0.7.0, gix-archive v0.7.0, gix-config-value v0.14.1, gix-tempfile v11.0.1, gix-lock v11.0.1, gix-ref v0.39.0, gix-sec v0.10.1, gix-config v0.32.0, gix-prompt v0.8.0, gix-url v0.25.2, gix-credentials v0.22.0, gix-ignore v0.9.1, gix-bitmap v0.2.8, gix-index v0.27.0, gix-worktree v0.28.0, gix-diff v0.38.0, gix-discover v0.27.0, gix-macros v0.1.1, gix-mailmap v0.20.1, gix-negotiate v0.10.0, gix-pack v0.45.0, gix-odb v0.55.0, gix-pathspec v0.4.1, gix-packetline v0.17.0, gix-transport v0.39.0, gix-protocol v0.42.0, gix-revision v0.24.0, gix-refspec v0.20.0, gix-status v0.3.0, gix-submodule v0.6.0, gix-worktree-state v0.5.0, gix v0.56.0, gix-fsck v0.1.0, gitoxide-core v0.34.0, gitoxide v0.32.0, safety bump 27 crates ([`55d386a`](https://github.com/GitoxideLabs/gitoxide/commit/55d386a2448aba1dd22c73fb63b3fd5b3a8401c9))
  - Prepare changelogs prior to release ([`d3dcbe5`](https://github.com/GitoxideLabs/gitoxide/commit/d3dcbe5c4e3a004360d02fbfb74a8fad52f19b5e))
  - Merge branch 'remove-unsafe' ([`d2ba97c`](https://github.com/GitoxideLabs/gitoxide/commit/d2ba97c057de62022d4b8b720750c3a706ac0f9c))
  - Remove unsafe transmute of should_interrupt ([`88f8b34`](https://github.com/GitoxideLabs/gitoxide/commit/88f8b342ab317696bcab8a0fe75c042e7290a75c))
  - J fmt ([`51c7abc`](https://github.com/GitoxideLabs/gitoxide/commit/51c7abc65f368b1b2bd3d82473793d3cd4fcbad5))
  - Merge branch 'support_ssl_verify' ([`5ce9784`](https://github.com/GitoxideLabs/gitoxide/commit/5ce978432231e257ef625fc401895b34f963bf6d))
  - Assure `ssl_verify` is enabled by default, and also affect host verification. ([`ab6e89c`](https://github.com/GitoxideLabs/gitoxide/commit/ab6e89cb65b5ae6bdf7ff4193227c756cc0af644))
  - Add `ssl_verify` field to `client::http::Options`. ([`dfec281`](https://github.com/GitoxideLabs/gitoxide/commit/dfec2813f79cd52727d3e2d8b824b9277b4aae0e))
  - Assure that whitespace can't be used to mask command-line arguments in file:// invocations ([`f291437`](https://github.com/GitoxideLabs/gitoxide/commit/f2914377c1cb26524cee5cc762914e6d5d0ade4a))
  - Merge branch 'check-cfg' ([`5a0d93e`](https://github.com/GitoxideLabs/gitoxide/commit/5a0d93e7522564d126c34ce5d569f9a385698513))
  - Replace all docsrs config by the document-features feature ([`bb3224c`](https://github.com/GitoxideLabs/gitoxide/commit/bb3224c25abf6df50286b3bbdf2cdef01e9eeca1))
  - Merge branch 'error' ([`c372321`](https://github.com/GitoxideLabs/gitoxide/commit/c372321dd6ea66a41c135d28c7319ab05a6d0942))
  - Merge branch 'fix-1096' ([`ff99a18`](https://github.com/GitoxideLabs/gitoxide/commit/ff99a18e9f9388542a9cbf17d61b413f34b1d533))
  - Fix CI failure ([`c36c95f`](https://github.com/GitoxideLabs/gitoxide/commit/c36c95f4b6e9b5b1e2c9e19188999aecd822c3b7))
  - Merge branch 'size-optimization' ([`c0e72fb`](https://github.com/GitoxideLabs/gitoxide/commit/c0e72fbadc0a494f47a110aebb46462d7b9f5664))
  - Remove CHANGELOG.md from all packages ([`b65a80b`](https://github.com/GitoxideLabs/gitoxide/commit/b65a80b05c9372e752e7e67fcc5c073f71da164a))
  - Merge branch 'trace-packetlines' ([`e7de4c7`](https://github.com/GitoxideLabs/gitoxide/commit/e7de4c702a223ad9eb19b407391028dcb08d80c4))
  - Make it possible to trace incoming and outgoing packetlines. ([`c3edef1`](https://github.com/GitoxideLabs/gitoxide/commit/c3edef1c0c49accbb037bdf086dade3ed0e5e507))
  - Merge branch 'fuzz' ([`c5a7e66`](https://github.com/GitoxideLabs/gitoxide/commit/c5a7e66d901868237ef5a4f86534b9878cc397ff))
  - Release gix-url v0.25.1 ([`47a1241`](https://github.com/GitoxideLabs/gitoxide/commit/47a1241484fdb424184ca37f85a8b287d374d2a1))

</details>

## 0.38.0 (2023-10-13)

### Bug Fixes

- <csr-id-8011c73ee401bfca03811a249c46a4dd468af1b8/> bump `gix-transport` version to prevent it from being picked up.
  `gix-transport` v0.37.1 could accidentally be picked up by older, incompatible,
  `gix` versions which now fail to build.
  
  Thus v0.37.1 is now yanked and replaced with v0.38.0 along with a new
  release of `gix` to go with it.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release.
- 1 day passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-transport v0.38.0, gix-protocol v0.41.1, gix v0.55.2, gitoxide-core v0.33.1, gitoxide v0.31.1 ([`1955a57`](https://github.com/GitoxideLabs/gitoxide/commit/1955a57f003f7d731d04e582e70ea86f15e8e7d9))
  - Prepare changelogs prior to release ([`12b5caf`](https://github.com/GitoxideLabs/gitoxide/commit/12b5cafc49baf07d00313de468970a2db33ac1f8))
  - Bump `gix-transport` version to prevent it from being picked up. ([`8011c73`](https://github.com/GitoxideLabs/gitoxide/commit/8011c73ee401bfca03811a249c46a4dd468af1b8))

</details>

## 0.37.1 (2023-10-12)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 4 commits contributed to the release.
- 18 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-transport v0.37.1, gix-protocol v0.41.0, gix-revision v0.23.0, gix-refspec v0.19.0, gix-worktree v0.27.0, gix-status v0.2.0, gix-submodule v0.5.0, gix-worktree-state v0.4.0, gix v0.55.0 ([`14ddbd4`](https://github.com/GitoxideLabs/gitoxide/commit/14ddbd4c15128b1d5631a2388a00e024842b7b83))
  - Prepare another changelog prior to release ([`029dbc1`](https://github.com/GitoxideLabs/gitoxide/commit/029dbc1601a0a9c76261667377a73af41aa41c8f))
  - Release gix-hash v0.13.1, gix-features v0.36.0, gix-actor v0.28.0, gix-object v0.38.0, gix-glob v0.14.0, gix-attributes v0.20.0, gix-command v0.2.10, gix-filter v0.6.0, gix-fs v0.8.0, gix-commitgraph v0.22.0, gix-revwalk v0.9.0, gix-traverse v0.34.0, gix-worktree-stream v0.6.0, gix-archive v0.6.0, gix-tempfile v11.0.0, gix-lock v11.0.0, gix-ref v0.38.0, gix-config v0.31.0, gix-url v0.25.0, gix-credentials v0.21.0, gix-diff v0.37.0, gix-discover v0.26.0, gix-ignore v0.9.0, gix-index v0.26.0, gix-mailmap v0.20.0, gix-negotiate v0.9.0, gix-pack v0.44.0, gix-odb v0.54.0, gix-pathspec v0.4.0, gix-packetline v0.16.7, gix-transport v0.37.0, gix-protocol v0.41.0, gix-revision v0.23.0, gix-refspec v0.19.0, gix-worktree v0.27.0, gix-status v0.2.0, gix-submodule v0.5.0, gix-worktree-state v0.4.0, gix v0.55.0, safety bump 37 crates ([`68e5432`](https://github.com/GitoxideLabs/gitoxide/commit/68e54326e527a55dd5b5079921fc251615833040))
  - Prepare changelogs prior to release ([`1347a54`](https://github.com/GitoxideLabs/gitoxide/commit/1347a54f84599d8f0aa935d6e64b16c2298d25cf))

</details>

## 0.37.0 (2023-09-24)

### Bug Fixes (BREAKING)

- <csr-id-072ee32f693a31161cd6a843da6582d13efbb20b/> use `dyn` trait where possible.
  This reduces compile time due to avoiding duplication.

### Bug Fixes

- <csr-id-b06a0dd781accad317fdec5f86f069df4c21875c/> prevent hosts or paths that look like arguments to be passed to invoked commands.
  See https://secure.phabricator.com/T12961 for more details.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 12 commits contributed to the release over the course of 33 calendar days.
- 33 days passed between releases.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-features v0.35.0, gix-actor v0.27.0, gix-object v0.37.0, gix-glob v0.13.0, gix-attributes v0.19.0, gix-filter v0.5.0, gix-fs v0.7.0, gix-commitgraph v0.21.0, gix-revwalk v0.8.0, gix-traverse v0.33.0, gix-worktree-stream v0.5.0, gix-archive v0.5.0, gix-tempfile v10.0.0, gix-lock v10.0.0, gix-ref v0.37.0, gix-config v0.30.0, gix-url v0.24.0, gix-credentials v0.20.0, gix-diff v0.36.0, gix-discover v0.25.0, gix-ignore v0.8.0, gix-index v0.25.0, gix-mailmap v0.19.0, gix-negotiate v0.8.0, gix-pack v0.43.0, gix-odb v0.53.0, gix-pathspec v0.3.0, gix-transport v0.37.0, gix-protocol v0.40.0, gix-revision v0.22.0, gix-refspec v0.18.0, gix-status v0.1.0, gix-submodule v0.4.0, gix-worktree v0.26.0, gix-worktree-state v0.3.0, gix v0.54.0, gitoxide-core v0.32.0, gitoxide v0.30.0, safety bump 37 crates ([`7891fb1`](https://github.com/GitoxideLabs/gitoxide/commit/7891fb17348ec2f4c997665f9a25be36e2713da4))
  - Prepare changelogs prior to release ([`8a60d5b`](https://github.com/GitoxideLabs/gitoxide/commit/8a60d5b80877c213c3b646d3061e8a33e0e433ec))
  - Merge branch 'fix-exploit' ([`c53bbd2`](https://github.com/GitoxideLabs/gitoxide/commit/c53bbd265005c7eedc316205b217e137e2b9896e))
  - Prevent hosts or paths that look like arguments to be passed to invoked commands. ([`b06a0dd`](https://github.com/GitoxideLabs/gitoxide/commit/b06a0dd781accad317fdec5f86f069df4c21875c))
  - Release gix-transport v0.36.0, gix-protocol v0.39.0, gix-revision v0.21.0, gix-refspec v0.17.0, gix-submodule v0.3.0, gix-worktree v0.25.0, gix-worktree-state v0.2.0, gix v0.53.0 ([`1ff3064`](https://github.com/GitoxideLabs/gitoxide/commit/1ff30641b8724efd6699d8bef5c71d28454e98b9))
  - Release gix-date v0.8.0, gix-hash v0.13.0, gix-features v0.34.0, gix-actor v0.26.0, gix-object v0.36.0, gix-path v0.10.0, gix-glob v0.12.0, gix-attributes v0.18.0, gix-packetline-blocking v0.16.6, gix-filter v0.4.0, gix-fs v0.6.0, gix-commitgraph v0.20.0, gix-hashtable v0.4.0, gix-revwalk v0.7.0, gix-traverse v0.32.0, gix-worktree-stream v0.4.0, gix-archive v0.4.0, gix-config-value v0.14.0, gix-tempfile v9.0.0, gix-lock v9.0.0, gix-ref v0.36.0, gix-sec v0.10.0, gix-config v0.29.0, gix-prompt v0.7.0, gix-url v0.23.0, gix-credentials v0.19.0, gix-diff v0.35.0, gix-discover v0.24.0, gix-ignore v0.7.0, gix-index v0.24.0, gix-macros v0.1.0, gix-mailmap v0.18.0, gix-negotiate v0.7.0, gix-pack v0.42.0, gix-odb v0.52.0, gix-pathspec v0.2.0, gix-packetline v0.16.6, gix-transport v0.36.0, gix-protocol v0.39.0, gix-revision v0.21.0, gix-refspec v0.17.0, gix-submodule v0.3.0, gix-worktree v0.25.0, gix-worktree-state v0.2.0, gix v0.53.0, safety bump 39 crates ([`8bd0456`](https://github.com/GitoxideLabs/gitoxide/commit/8bd045676bb2cdc02624ab93e73ff8518064ca38))
  - Prepare changelogs for release ([`375db06`](https://github.com/GitoxideLabs/gitoxide/commit/375db06a8442378c3f7a922fae38e2a6694d9d04))
  - Merge branch 'optimizations' ([`6135a5e`](https://github.com/GitoxideLabs/gitoxide/commit/6135a5ea8709646f01da62939a59dd3a9750e007))
  - Adapt to changes in features of `gix-pack` ([`6b27ffa`](https://github.com/GitoxideLabs/gitoxide/commit/6b27ffa18f0049321e7c1837acc5467f0966fbb5))
  - Merge branch `dyn`ification ([`f658fcc`](https://github.com/GitoxideLabs/gitoxide/commit/f658fcc52dc2200ae34ca53dc10be97fb9012057))
  - Use `dyn` trait where possible. ([`072ee32`](https://github.com/GitoxideLabs/gitoxide/commit/072ee32f693a31161cd6a843da6582d13efbb20b))
  - Merge branch 'gix-submodule' ([`363ee77`](https://github.com/GitoxideLabs/gitoxide/commit/363ee77400805f473c9ad66eadad9214e7ab66f4))

</details>

## 0.36.0 (2023-09-08)

### Bug Fixes (BREAKING)

- <csr-id-072ee32f693a31161cd6a843da6582d13efbb20b/> use `dyn` trait where possible.
  This reduces compile time due to avoiding duplication.

## 0.35.0 (2023-08-22)

<csr-id-229bd4899213f749a7cc124aa2b82a1368fba40f/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 13 commits contributed to the release over the course of 21 calendar days.
- 31 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#923](https://github.com/GitoxideLabs/gitoxide/issues/923)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#923](https://github.com/GitoxideLabs/gitoxide/issues/923)**
  - Improve reqwest error handling ([`fadec77`](https://github.com/GitoxideLabs/gitoxide/commit/fadec775c5cd0532ab76802f56349cebc4a90d72))
- **Uncategorized**
  - Release gix-url v0.22.0, gix-credentials v0.18.0, gix-diff v0.34.0, gix-discover v0.23.0, gix-ignore v0.6.0, gix-bitmap v0.2.7, gix-index v0.22.0, gix-mailmap v0.17.0, gix-negotiate v0.6.0, gix-pack v0.41.0, gix-odb v0.51.0, gix-pathspec v0.1.0, gix-packetline v0.16.5, gix-transport v0.35.0, gix-protocol v0.38.0, gix-revision v0.20.0, gix-refspec v0.16.0, gix-submodule v0.2.0, gix-worktree v0.24.0, gix-worktree-state v0.1.0, gix v0.52.0, gitoxide-core v0.31.0, gitoxide v0.29.0 ([`6c62e74`](https://github.com/GitoxideLabs/gitoxide/commit/6c62e748240ac0980fc23fdf30f8477dea8b9bc3))
  - Release gix-date v0.7.3, gix-hash v0.12.0, gix-features v0.33.0, gix-actor v0.25.0, gix-object v0.35.0, gix-path v0.9.0, gix-glob v0.11.0, gix-quote v0.4.7, gix-attributes v0.17.0, gix-command v0.2.9, gix-packetline-blocking v0.16.5, gix-filter v0.3.0, gix-fs v0.5.0, gix-commitgraph v0.19.0, gix-hashtable v0.3.0, gix-revwalk v0.6.0, gix-traverse v0.31.0, gix-worktree-stream v0.3.0, gix-archive v0.3.0, gix-config-value v0.13.0, gix-tempfile v8.0.0, gix-lock v8.0.0, gix-ref v0.35.0, gix-sec v0.9.0, gix-config v0.28.0, gix-prompt v0.6.0, gix-url v0.22.0, gix-credentials v0.18.0, gix-diff v0.34.0, gix-discover v0.23.0, gix-ignore v0.6.0, gix-bitmap v0.2.7, gix-index v0.22.0, gix-mailmap v0.17.0, gix-negotiate v0.6.0, gix-pack v0.41.0, gix-odb v0.51.0, gix-pathspec v0.1.0, gix-packetline v0.16.5, gix-transport v0.35.0, gix-protocol v0.38.0, gix-revision v0.20.0, gix-refspec v0.16.0, gix-submodule v0.2.0, gix-worktree v0.24.0, gix-worktree-state v0.1.0, gix v0.52.0, gitoxide-core v0.31.0, gitoxide v0.29.0, safety bump 41 crates ([`30b2761`](https://github.com/GitoxideLabs/gitoxide/commit/30b27615047692d3ced1b2d9c2ac15a80f79fbee))
  - Update changelogs prior to release ([`f23ea88`](https://github.com/GitoxideLabs/gitoxide/commit/f23ea8828f2d9ba7559973daca388c9591bcc5fc))
  - Don't call crate 'WIP' in manifest anymore. ([`229bd48`](https://github.com/GitoxideLabs/gitoxide/commit/229bd4899213f749a7cc124aa2b82a1368fba40f))
  - Merge branch 'fix-redirect' ([`e83c38f`](https://github.com/GitoxideLabs/gitoxide/commit/e83c38fcc32687dff2ea79bbfae154c5b577e07a))
  - Set maximum redirect limit to what curl seems to use by default ([`7663a48`](https://github.com/GitoxideLabs/gitoxide/commit/7663a48b60d18884c04338608d49b0ba62d7cadc))
  - Refactor ([`1bc42e9`](https://github.com/GitoxideLabs/gitoxide/commit/1bc42e9d78f73bf54f8afb1706810814001916fa))
  - Fix `git-transport` reqwest client: Support redirect ([`e642690`](https://github.com/GitoxideLabs/gitoxide/commit/e6426902a0164edb8cdb55a4068891c5ee3e305d))
  - Release gix-actor v0.24.2, gix-object v0.33.2, gix-ref v0.33.3, gix-config v0.26.2, gix-prompt v0.5.5, gix-odb v0.50.2, gix-transport v0.34.2, gix-protocol v0.37.0, gix-worktree v0.23.1, gix v0.51.0, safety bump 3 crates ([`231ac1c`](https://github.com/GitoxideLabs/gitoxide/commit/231ac1c6ad5ca9a84dbeb0dee14bfbf2fef1ae1e))
  - Prepare additional changelogs ([`db63815`](https://github.com/GitoxideLabs/gitoxide/commit/db6381522395a0de047118e81df5cd3cbeb862b9))
  - Prepare changelogs ([`e4d2890`](https://github.com/GitoxideLabs/gitoxide/commit/e4d2890a85bf60e9cdb4016dddfab3c4dccbe75e))
  - Merge branch 'fixes-and-improvements' ([`f8b1f55`](https://github.com/GitoxideLabs/gitoxide/commit/f8b1f553371f25b1bea6bce7cbb2ff1f01194856))

</details>

## 0.34.2 (2023-08-02)

A maintenance release without user-facing changes.

## 0.34.1 (2023-07-22)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 16 commits contributed to the release over the course of 23 calendar days.
- 30 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-diff v0.33.1, gix-discover v0.22.1, gix-ignore v0.5.1, gix-bitmap v0.2.6, gix-index v0.21.1, gix-mailmap v0.16.1, gix-negotiate v0.5.1, gix-pack v0.40.1, gix-odb v0.50.1, gix-packetline v0.16.4, gix-transport v0.34.1, gix-protocol v0.36.1, gix-revision v0.18.1, gix-refspec v0.14.1, gix-worktree v0.23.0, gix v0.50.0 ([`0062971`](https://github.com/GitoxideLabs/gitoxide/commit/00629710dffeb10fda340665530353703cf5d129))
  - Release gix-tempfile v7.0.2, gix-utils v0.1.5, gix-lock v7.0.2, gix-ref v0.33.1, gix-sec v0.8.4, gix-prompt v0.5.4, gix-url v0.21.1, gix-credentials v0.17.1, gix-diff v0.33.1, gix-discover v0.22.1, gix-ignore v0.5.1, gix-bitmap v0.2.6, gix-index v0.21.1, gix-mailmap v0.16.1, gix-negotiate v0.5.1, gix-pack v0.40.1, gix-odb v0.50.1, gix-packetline v0.16.4, gix-transport v0.34.1, gix-protocol v0.36.1, gix-revision v0.18.1, gix-refspec v0.14.1, gix-worktree v0.23.0, gix v0.50.0 ([`107a64e`](https://github.com/GitoxideLabs/gitoxide/commit/107a64e734580ad9e2c4142db96394529d8072df))
  - Release gix-features v0.32.1, gix-actor v0.24.1, gix-validate v0.7.7, gix-object v0.33.1, gix-path v0.8.4, gix-glob v0.10.1, gix-quote v0.4.6, gix-attributes v0.16.0, gix-command v0.2.8, gix-packetline-blocking v0.16.4, gix-filter v0.2.0, gix-fs v0.4.1, gix-chunk v0.4.4, gix-commitgraph v0.18.1, gix-hashtable v0.2.4, gix-revwalk v0.4.1, gix-traverse v0.30.1, gix-worktree-stream v0.2.0, gix-archive v0.2.0, gix-config-value v0.12.5, gix-tempfile v7.0.1, gix-utils v0.1.5, gix-lock v7.0.2, gix-ref v0.33.1, gix-sec v0.8.4, gix-prompt v0.5.4, gix-url v0.21.1, gix-credentials v0.17.1, gix-diff v0.33.1, gix-discover v0.22.1, gix-ignore v0.5.1, gix-bitmap v0.2.6, gix-index v0.21.1, gix-mailmap v0.16.1, gix-negotiate v0.5.1, gix-pack v0.40.1, gix-odb v0.50.1, gix-packetline v0.16.4, gix-transport v0.34.1, gix-protocol v0.36.1, gix-revision v0.18.1, gix-refspec v0.14.1, gix-worktree v0.23.0, gix v0.50.0, safety bump 5 crates ([`16295b5`](https://github.com/GitoxideLabs/gitoxide/commit/16295b58e2581d2e8b8b762816f52baabe871c75))
  - Prepare more changelogs ([`c4cc5f2`](https://github.com/GitoxideLabs/gitoxide/commit/c4cc5f261d29f712a101033a18293a97a9d4ae85))
  - Release gix-date v0.7.1, gix-hash v0.11.4, gix-trace v0.1.3, gix-features v0.32.0, gix-actor v0.24.0, gix-validate v0.7.7, gix-object v0.33.0, gix-path v0.8.4, gix-glob v0.10.0, gix-quote v0.4.6, gix-attributes v0.15.0, gix-command v0.2.7, gix-packetline-blocking v0.16.3, gix-filter v0.1.0, gix-fs v0.4.0, gix-chunk v0.4.4, gix-commitgraph v0.18.0, gix-hashtable v0.2.4, gix-revwalk v0.4.0, gix-traverse v0.30.0, gix-worktree-stream v0.2.0, gix-archive v0.2.0, gix-config-value v0.12.4, gix-tempfile v7.0.1, gix-utils v0.1.5, gix-lock v7.0.2, gix-ref v0.33.0, gix-sec v0.8.4, gix-prompt v0.5.3, gix-url v0.21.0, gix-credentials v0.17.0, gix-diff v0.33.0, gix-discover v0.22.0, gix-ignore v0.5.0, gix-bitmap v0.2.6, gix-index v0.21.0, gix-mailmap v0.16.0, gix-negotiate v0.5.0, gix-pack v0.40.0, gix-odb v0.50.0, gix-packetline v0.16.4, gix-transport v0.34.0, gix-protocol v0.36.0, gix-revision v0.18.0, gix-refspec v0.14.0, gix-worktree v0.22.0, gix v0.49.1 ([`5cb3589`](https://github.com/GitoxideLabs/gitoxide/commit/5cb3589b74fc5376e02cbfe151e71344e1c417fe))
  - Update changelogs prior to release ([`2fc66b5`](https://github.com/GitoxideLabs/gitoxide/commit/2fc66b55097ed494b72d1af939ba5561f71fde97))
  - Update license field following SPDX 2.1 license expression standard ([`9064ea3`](https://github.com/GitoxideLabs/gitoxide/commit/9064ea31fae4dc59a56bdd3a06c0ddc990ee689e))
  - Release gix-filter v0.1.0, gix-ignore v0.5.0, gix-revwalk v0.4.0, gix-traverse v0.30.0, gix-index v0.21.0, gix-mailmap v0.16.0, gix-negotiate v0.5.0, gix-pack v0.40.0, gix-odb v0.50.0, gix-transport v0.34.0, gix-protocol v0.36.0, gix-revision v0.18.0, gix-refspec v0.14.0, gix-worktree v0.22.0, gix v0.49.0 ([`4aca8c2`](https://github.com/GitoxideLabs/gitoxide/commit/4aca8c2ae2ec588fb65ec4faa0c07c19d219569f))
  - Release gix-features v0.32.0, gix-actor v0.24.0, gix-glob v0.10.0, gix-attributes v0.15.0, gix-commitgraph v0.18.0, gix-config-value v0.12.4, gix-fs v0.4.0, gix-object v0.33.0, gix-ref v0.33.0, gix-config v0.26.0, gix-command v0.2.7, gix-url v0.21.0, gix-credentials v0.17.0, gix-diff v0.33.0, gix-discover v0.22.0, gix-filter v0.1.0, gix-ignore v0.5.0, gix-revwalk v0.4.0, gix-traverse v0.30.0, gix-index v0.21.0, gix-mailmap v0.16.0, gix-negotiate v0.5.0, gix-pack v0.40.0, gix-odb v0.50.0, gix-transport v0.34.0, gix-protocol v0.36.0, gix-revision v0.18.0, gix-refspec v0.14.0, gix-worktree v0.22.0, gix v0.49.0 ([`68ae3ff`](https://github.com/GitoxideLabs/gitoxide/commit/68ae3ff9d642ec56f088a6a682a073dc16f4e8ca))
  - Adjust package versions (by cargo-smart-release) ([`c70e54f`](https://github.com/GitoxideLabs/gitoxide/commit/c70e54f163c312c87753a506eeaad462e8579bfb))
  - Prepare changelogs prior to release ([`e4dded0`](https://github.com/GitoxideLabs/gitoxide/commit/e4dded05138562f9737a7dcfb60570c55769486d))
  - Thanks clippy ([`9fbed4b`](https://github.com/GitoxideLabs/gitoxide/commit/9fbed4b97cd31785d11cbc98c44a8332776a847c))
  - Thanks clippy ([`3ef32af`](https://github.com/GitoxideLabs/gitoxide/commit/3ef32af9bf477cbc60d24da8bb3f15d20976e9e0))
  - Release gix-transport v0.33.1, gix v0.48.0 ([`f27ca12`](https://github.com/GitoxideLabs/gitoxide/commit/f27ca128c5f109ad02e4e1a12dc14e93b07bbfcf))
  - Prepare changelogs prior to release ([`4c2fb5f`](https://github.com/GitoxideLabs/gitoxide/commit/4c2fb5f31c15c3510b55e1e8bbc14e9036a88daf))
  - Align `gix-sec` version across all crates ([`7f80ab6`](https://github.com/GitoxideLabs/gitoxide/commit/7f80ab66fb779b7858975b471cae8c592a3c0c67))

</details>

## 0.34.0 (2023-07-19)

A maintenance release without user-facing changes.

## 0.33.1 (2023-06-29)

A maintenance release without user-facing changes.

## 0.33.0 (2023-06-22)

<csr-id-bcad5c22049d56a25ef69d6c7a3344e78f9a1d4d/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 10 calendar days.
- 16 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.6.0, gix-hash v0.11.3, gix-trace v0.1.1, gix-features v0.31.0, gix-actor v0.22.0, gix-path v0.8.2, gix-glob v0.9.0, gix-quote v0.4.5, gix-attributes v0.14.0, gix-chunk v0.4.3, gix-commitgraph v0.17.0, gix-config-value v0.12.2, gix-fs v0.3.0, gix-tempfile v7.0.0, gix-utils v0.1.3, gix-lock v7.0.0, gix-validate v0.7.6, gix-object v0.31.0, gix-ref v0.31.0, gix-sec v0.8.2, gix-config v0.24.0, gix-command v0.2.6, gix-prompt v0.5.2, gix-url v0.20.0, gix-credentials v0.16.0, gix-diff v0.31.0, gix-discover v0.20.0, gix-hashtable v0.2.2, gix-ignore v0.4.0, gix-bitmap v0.2.5, gix-revwalk v0.2.0, gix-traverse v0.28.0, gix-index v0.19.0, gix-mailmap v0.14.0, gix-negotiate v0.3.0, gix-pack v0.38.0, gix-odb v0.48.0, gix-packetline v0.16.3, gix-transport v0.33.0, gix-protocol v0.34.0, gix-revision v0.16.0, gix-refspec v0.12.0, gix-worktree v0.20.0, gix v0.47.0, gitoxide-core v0.29.0, gitoxide v0.27.0, safety bump 30 crates ([`ea9f942`](https://github.com/GitoxideLabs/gitoxide/commit/ea9f9424e777f10da0e33bb9ffbbefd01c4c5a74))
  - Prepare changelogs prior to release ([`18b0a37`](https://github.com/GitoxideLabs/gitoxide/commit/18b0a371941aa2d4d62512437d5daa351ba99ffd))
  - Merge branch 'corpus' ([`aa16c8c`](https://github.com/GitoxideLabs/gitoxide/commit/aa16c8ce91452a3e3063cf1cf0240b6014c4743f))
  - Change MSRV to 1.65 ([`4f635fc`](https://github.com/GitoxideLabs/gitoxide/commit/4f635fc4429350bae2582d25de86429969d28f30))
  - Merge branch 'help-874-redundant-closures' ([`fe59956`](https://github.com/GitoxideLabs/gitoxide/commit/fe59956ad667303a923d7cfd9ffd72283df41d78))
  - Add `clippy::redundant-closure-for-method-calls` lint ([`bcad5c2`](https://github.com/GitoxideLabs/gitoxide/commit/bcad5c22049d56a25ef69d6c7a3344e78f9a1d4d))

</details>

## 0.32.0 (2023-06-06)

### Bug Fixes (BREAKING)

- <csr-id-aa2d0643a212a7a619890f3650c7d7005f8f8fd0/> parse 'handshake' of `file://` based protocol version 0.
  This special protocol kicks in when `git` serves `file://` directly
  and no version number is specified. Then it doesn't advertise capabilities
  at all, but shows 0000 right away.
  Make sure we can parse it, and show it by adding `Version::V0` as well.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 16 commits contributed to the release over the course of 12 calendar days.
- 40 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.5.1, gix-hash v0.11.2, gix-features v0.30.0, gix-actor v0.21.0, gix-path v0.8.1, gix-glob v0.8.0, gix-quote v0.4.4, gix-attributes v0.13.0, gix-chunk v0.4.2, gix-commitgraph v0.16.0, gix-config-value v0.12.1, gix-fs v0.2.0, gix-tempfile v6.0.0, gix-utils v0.1.2, gix-lock v6.0.0, gix-validate v0.7.5, gix-object v0.30.0, gix-ref v0.30.0, gix-sec v0.8.1, gix-config v0.23.0, gix-command v0.2.5, gix-prompt v0.5.1, gix-url v0.19.0, gix-credentials v0.15.0, gix-diff v0.30.0, gix-discover v0.19.0, gix-hashtable v0.2.1, gix-ignore v0.3.0, gix-bitmap v0.2.4, gix-traverse v0.26.0, gix-index v0.17.0, gix-mailmap v0.13.0, gix-revision v0.15.0, gix-negotiate v0.2.0, gix-pack v0.36.0, gix-odb v0.46.0, gix-packetline v0.16.2, gix-transport v0.32.0, gix-protocol v0.33.0, gix-refspec v0.11.0, gix-worktree v0.18.0, gix v0.45.0, safety bump 29 crates ([`9a9fa96`](https://github.com/GitoxideLabs/gitoxide/commit/9a9fa96fa8a722bddc5c3b2270b0edf8f6615141))
  - Prepare changelogs prior to release ([`8f15cec`](https://github.com/GitoxideLabs/gitoxide/commit/8f15cec1ec7d5a9d56bb158f155011ef2bb3539b))
  - Merge branch 'integrate-gix-negotiate' ([`ae845de`](https://github.com/GitoxideLabs/gitoxide/commit/ae845dea6cee6523c88a23d7a14293589cf8092f))
  - Parse 'handshake' of `file://` based protocol version 0. ([`aa2d064`](https://github.com/GitoxideLabs/gitoxide/commit/aa2d0643a212a7a619890f3650c7d7005f8f8fd0))
  - Thanks clippy ([`9525ac8`](https://github.com/GitoxideLabs/gitoxide/commit/9525ac822aa902f5325f17e7b08ffb60b683e0e7))
  - Merge branch 'fix-docs' ([`420553a`](https://github.com/GitoxideLabs/gitoxide/commit/420553a10d780e0b2dc466cac120989298a5f187))
  - Cleaning up documentation ([`2578e57`](https://github.com/GitoxideLabs/gitoxide/commit/2578e576bfa365d194a23a1fb0bf09be230873de))
  - Apply -W clippy::cloned-instead-of-copied ([`150463c`](https://github.com/GitoxideLabs/gitoxide/commit/150463c26f0d2e1c2b5facba731ccba29cf23228))
  - Merge branch 'auto-clippy' ([`dbf8aa1`](https://github.com/GitoxideLabs/gitoxide/commit/dbf8aa19d19109195d0274928eae4b94f248cd88))
  - Disallow non-inlined format args and make respective fixes ([`bd101f2`](https://github.com/GitoxideLabs/gitoxide/commit/bd101f2f3f50d61fecfd6fab4a28a0af744a2bcb))
  - Autofix map-or-unwrap clippy lint (and manual fix what was left) ([`2087032`](https://github.com/GitoxideLabs/gitoxide/commit/2087032b5956dcd82bce6ac57e530e8724b57f17))
  - Release gix-packetline v0.16.1 ([`d70ce9f`](https://github.com/GitoxideLabs/gitoxide/commit/d70ce9f822541fdaebb2eb1815929676e6af8648))
  - Merge branch 'main' into auto-clippy ([`3ef5c90`](https://github.com/GitoxideLabs/gitoxide/commit/3ef5c90aebce23385815f1df674c1d28d58b4b0d))
  - Merge branch 'blinxen/main' ([`9375cd7`](https://github.com/GitoxideLabs/gitoxide/commit/9375cd75b01aa22a0e2eed6305fe45fabfd6c1ac))
  - Include custom clippy settings ([`b057500`](https://github.com/GitoxideLabs/gitoxide/commit/b057500dd3e6b75be3ebcd258cda0b946bedd9e1))
  - Include license files in all crates ([`facaaf6`](https://github.com/GitoxideLabs/gitoxide/commit/facaaf633f01c857dcf2572c6dbe0a92b7105c1c))

</details>

## 0.31.0 (2023-04-27)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release.
- 1 day passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-path v0.8.0, gix-glob v0.7.0, gix-attributes v0.12.0, gix-config-value v0.12.0, gix-ref v0.29.0, gix-sec v0.8.0, gix-config v0.22.0, gix-prompt v0.5.0, gix-url v0.18.0, gix-credentials v0.14.0, gix-discover v0.18.0, gix-ignore v0.2.0, gix-pack v0.35.0, gix-odb v0.45.0, gix-transport v0.31.0, gix-protocol v0.32.0, gix-refspec v0.10.1, gix-worktree v0.17.0, gix v0.44.1 ([`7ebc9f7`](https://github.com/GitoxideLabs/gitoxide/commit/7ebc9f734ec4371dd27daa568c0244185bb49eb5))
  - Prepare changelogs prior to release ([`0135158`](https://github.com/GitoxideLabs/gitoxide/commit/013515897215400539bfd53c25548bd054186ba6))
  - Bump gix-path v0.8.0, safety bump 20 crates (gix set to 0.44.1 manually) ([`43ebaf2`](https://github.com/GitoxideLabs/gitoxide/commit/43ebaf267557218865862538ffc7bdf00558492f))

</details>

## 0.30.0 (2023-04-26)

### Bug Fixes (BREAKING)

- <csr-id-72ec01b6e37e56fda72e8f137c92dc2276bc0791/> add `ReadLineBufRead::readline_str(&mut String)` to get consistent readline behaviour.
  Previously the `async` version of the transport implementation would use the default `read_line` implementation
  which would search for newlines in packetlines. However, these aren't always emitted which could lead to
  multiple packetlines to be concatenated.
  
  Now the we always use our implementation which simply treats one packet line as line, no matter whether
  or not it ends with optional newline.

### Bug Fixes

- <csr-id-397ed90a36c0b86e2c9022b2787656746045c5a3/> Assure `ReadlineBufRead::readline_str()` calls our implementation for `Box<T: ReadlineBufRead>` as well.
  This fixes a bug where the HTTP implementation would incorrectly concatenate packetlines without newlines
  as sent by the server for shallow info lines.

### New Features (BREAKING)

- <csr-id-b83ee366a3c65c717beb587ad809268f1c54b8ad/> Rename `serde1` cargo feature to `serde` and use the weak-deps cargo capability.
  With it it's possible to not automatically declare all optional dependencies externally visible
  features, and thus re-use feature names that oterwise are also a crate name.
  
  Previously I thought that `serde1` is for future-proofing and supporting multiple serde versions
  at the same time. However, it's most definitely a burden I wouldn't want anyway, so using
  `serde` seems to be the way to go into the future.
- <csr-id-7830f1e112ed3c936b08ab53cd20b9eff7feb7d5/> HTTP transport uses url identity if username and password is set.
  Note that this also changes `http::Transport::new(...)` to accept a `gix_url::Url`
  instead of a string as it's typically the input and makes it easier to derive an
  identity.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 35 commits contributed to the release.
- 65 days passed between releases.
- 4 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#814](https://github.com/GitoxideLabs/gitoxide/issues/814)

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#814](https://github.com/GitoxideLabs/gitoxide/issues/814)**
  - Rename `serde1` cargo feature to `serde` and use the weak-deps cargo capability. ([`b83ee36`](https://github.com/GitoxideLabs/gitoxide/commit/b83ee366a3c65c717beb587ad809268f1c54b8ad))
- **Uncategorized**
  - Release gix-index v0.16.0, gix-mailmap v0.12.0, gix-pack v0.34.0, gix-odb v0.44.0, gix-packetline v0.16.0, gix-transport v0.30.0, gix-protocol v0.31.0, gix-revision v0.13.0, gix-refspec v0.10.0, gix-worktree v0.16.0, gix v0.44.0 ([`d7173b2`](https://github.com/GitoxideLabs/gitoxide/commit/d7173b2d2cb79685fdf7f618c31c576db24fa648))
  - Release gix-index v0.16.0, gix-mailmap v0.12.0, gix-pack v0.34.0, gix-odb v0.44.0, gix-packetline v0.16.0, gix-transport v0.30.0, gix-protocol v0.31.0, gix-revision v0.13.0, gix-refspec v0.10.0, gix-worktree v0.16.0, gix v0.44.0 ([`e4df557`](https://github.com/GitoxideLabs/gitoxide/commit/e4df5574c0813a0236319fa6e8b3b41bab179fc8))
  - Release gix-hash v0.11.1, gix-path v0.7.4, gix-glob v0.6.0, gix-attributes v0.11.0, gix-config-value v0.11.0, gix-fs v0.1.1, gix-tempfile v5.0.3, gix-utils v0.1.1, gix-lock v5.0.1, gix-object v0.29.1, gix-ref v0.28.0, gix-sec v0.7.0, gix-config v0.21.0, gix-prompt v0.4.0, gix-url v0.17.0, gix-credentials v0.13.0, gix-diff v0.29.0, gix-discover v0.17.0, gix-hashtable v0.2.0, gix-ignore v0.1.0, gix-bitmap v0.2.3, gix-traverse v0.25.0, gix-index v0.16.0, gix-mailmap v0.12.0, gix-pack v0.34.0, gix-odb v0.44.0, gix-packetline v0.16.0, gix-transport v0.30.0, gix-protocol v0.31.0, gix-revision v0.13.0, gix-refspec v0.10.0, gix-worktree v0.16.0, gix v0.44.0, safety bump 7 crates ([`91134a1`](https://github.com/GitoxideLabs/gitoxide/commit/91134a11c8ba0e942f692488ec9bce9fa1086324))
  - Prepare changelogs prior to release ([`30a1a71`](https://github.com/GitoxideLabs/gitoxide/commit/30a1a71f36f24faac0e0b362ffdfedea7f9cdbf1))
  - Merge branch 'fix-823' ([`6ebd61e`](https://github.com/GitoxideLabs/gitoxide/commit/6ebd61e548a36a04e413ac725a03e607a3588334))
  - Thanks clippy ([`14e64e7`](https://github.com/GitoxideLabs/gitoxide/commit/14e64e74649cfb1f2f99da87015939af98fae5c8))
  - Release gix-utils v0.1.0, gix-hash v0.11.0, gix-date v0.5.0, gix-features v0.29.0, gix-actor v0.20.0, gix-object v0.29.0, gix-archive v0.1.0, gix-fs v0.1.0, safety bump 25 crates ([`8dbd0a6`](https://github.com/GitoxideLabs/gitoxide/commit/8dbd0a60557a85acfa231800a058cbac0271a8cf))
  - Merge branch 'main' into dev ([`cdef398`](https://github.com/GitoxideLabs/gitoxide/commit/cdef398c4a3bd01baf0be2c27a3f77a400172b0d))
  - Rename the serde1 feature to serde ([`19338d9`](https://github.com/GitoxideLabs/gitoxide/commit/19338d934b6712b7d6bd3fa3b2e4189bf7e6c8a1))
  - Release gix-tempfile v5.0.2, gix-validate v0.7.4, gix-config v0.20.0, gix-prompt v0.3.3, gix-diff v0.28.1, gix-discover v0.16.1, gix-pack v0.33.2, gix-transport v0.29.1, gix-protocol v0.30.1, gix-revision v0.12.1, gix-worktree v0.15.1, gix v0.43.0, safety bump gix v0.43.0 ([`5dc1f9f`](https://github.com/GitoxideLabs/gitoxide/commit/5dc1f9f2bcb8b3e147115fcb6f76558e8f48ffef))
  - Prepare changelogs prior to release ([`3016a28`](https://github.com/GitoxideLabs/gitoxide/commit/3016a285f566bdfe7de2774fa6f2254c1b1a2c51))
  - Correct more typos with `typos` tool. ([`2321eb9`](https://github.com/GitoxideLabs/gitoxide/commit/2321eb971c2b89551506e2016a3495fafd15b47d))
  - Release gix-features v0.28.1, gix-tempfile v5.0.1, gix-ref v0.27.1, gix-pack v0.33.1, gix-packetline v0.15.0, gix-transport v0.29.0, gix-protocol v0.30.0, gix v0.42.0, safety bump 3 crates ([`c1f1bfb`](https://github.com/GitoxideLabs/gitoxide/commit/c1f1bfb8dc0e73993678353e4492d0614b642ed1))
  - Prepare changelogs prior to release ([`c66e298`](https://github.com/GitoxideLabs/gitoxide/commit/c66e2982577e4cd9faef63798986b8cf8ece93a2))
  - Make fmt ([`3836cc0`](https://github.com/GitoxideLabs/gitoxide/commit/3836cc0c9c3e1158b56142b924483c8a77217d53))
  - Merge branch 'various-fixes' ([`cc0f506`](https://github.com/GitoxideLabs/gitoxide/commit/cc0f5061fba27d57022dc616c941034b98fd4875))
  - Adjust to changes in `gix-packetline` ([`4f45814`](https://github.com/GitoxideLabs/gitoxide/commit/4f45814eea9c20b449effd9b29d31623943ff853))
  - Merge branch 'shallow-protocol' ([`531dd19`](https://github.com/GitoxideLabs/gitoxide/commit/531dd19502b8b635fb1a60f747eb381fd12e00ca))
  - Merge branch 'fix-cred-helper' ([`01277a6`](https://github.com/GitoxideLabs/gitoxide/commit/01277a681e4997896e04567490c572b5af606f35))
  - Release gix-tempfile v5.0.0, gix-lock v5.0.0, gix-ref v0.27.0, gix-config v0.19.0, gix-url v0.16.0, gix-credentials v0.12.0, gix-discover v0.16.0, gix-index v0.15.0, gix-pack v0.33.0, gix-odb v0.43.0, gix-transport v0.28.0, gix-protocol v0.29.0, gix-worktree v0.15.0, gix v0.41.0, safety bump 12 crates ([`29a0870`](https://github.com/GitoxideLabs/gitoxide/commit/29a087043d1feb2f127b065341c8028d0bd0301e))
  - Prepare changelogs prior to release ([`e06f5f5`](https://github.com/GitoxideLabs/gitoxide/commit/e06f5f523e83f4da390eddbebcb9a2d58674587b))
  - Assure `ReadlineBufRead::readline_str()` calls our implementation for `Box<T: ReadlineBufRead>` as well. ([`397ed90`](https://github.com/GitoxideLabs/gitoxide/commit/397ed90a36c0b86e2c9022b2787656746045c5a3))
  - Add `ReadLineBufRead::readline_str(&mut String)` to get consistent readline behaviour. ([`72ec01b`](https://github.com/GitoxideLabs/gitoxide/commit/72ec01b6e37e56fda72e8f137c92dc2276bc0791))
  - Merge branch 'password-in-urls' ([`85f8b28`](https://github.com/GitoxideLabs/gitoxide/commit/85f8b283a1671e2631cda437ca8da93f9a2a4ebd))
  - HTTP transport uses url identity if username and password is set. ([`7830f1e`](https://github.com/GitoxideLabs/gitoxide/commit/7830f1e112ed3c936b08ab53cd20b9eff7feb7d5))
  - Adjust to changes in `gix-url` ([`66602bb`](https://github.com/GitoxideLabs/gitoxide/commit/66602bbb7fe62f7425c8289902a1d2fce121e87c))
  - Fix ssh helper invocation tests under Rust 1.68 ([`d137a8c`](https://github.com/GitoxideLabs/gitoxide/commit/d137a8cc5c578dc70bb31aef96cad1db99503dbf))
  - Release gix-attributes v0.10.0, gix-ref v0.26.0, gix-config v0.18.0, gix-url v0.15.0, gix-credentials v0.11.0, gix-discover v0.15.0, gix-index v0.14.0, gix-mailmap v0.11.0, gix-odb v0.42.0, gix-transport v0.27.0, gix-protocol v0.28.0, gix-revision v0.12.0, gix-refspec v0.9.0, gix-worktree v0.14.0, gix v0.39.0 ([`93e75fe`](https://github.com/GitoxideLabs/gitoxide/commit/93e75fed454ed8b342231bde4638db90e407ce52))
  - Prepare changelogs prior to release ([`895e482`](https://github.com/GitoxideLabs/gitoxide/commit/895e482badf01e953bb9144001eebd5e1b1c4d84))
  - Release gix-features v0.28.0, gix-actor v0.19.0, gix-object v0.28.0, gix-diff v0.28.0, gix-traverse v0.24.0, gix-pack v0.32.0, safety bump 20 crates ([`0f411e9`](https://github.com/GitoxideLabs/gitoxide/commit/0f411e93ec812592bb9d3a52b751399dd86f76f7))
  - Release gix-tempfile v4.1.0, gix-lock v4.0.0, gix-ref v0.25.0, gix-config v0.17.0, gix-url v0.14.0, gix-credentials v0.10.0, gix-diff v0.27.0, gix-discover v0.14.0, gix-hashtable v0.1.2, gix-bitmap v0.2.2, gix-traverse v0.23.0, gix-index v0.13.0, gix-mailmap v0.10.0, gix-pack v0.31.0, gix-odb v0.41.0, gix-transport v0.26.0, gix-protocol v0.27.0, gix-revision v0.11.0, gix-refspec v0.8.0, gix-worktree v0.13.0, gix v0.38.0, safety bump 6 crates ([`ea9fd1d`](https://github.com/GitoxideLabs/gitoxide/commit/ea9fd1d9b60e1e9e17042e9e37c06525823c40a5))
  - Release gix-features v0.27.0, gix-actor v0.18.0, gix-quote v0.4.3, gix-attributes v0.9.0, gix-object v0.27.0, gix-ref v0.25.0, gix-config v0.17.0, gix-url v0.14.0, gix-credentials v0.10.0, gix-diff v0.27.0, gix-discover v0.14.0, gix-hashtable v0.1.2, gix-bitmap v0.2.2, gix-traverse v0.23.0, gix-index v0.13.0, gix-mailmap v0.10.0, gix-pack v0.31.0, gix-odb v0.41.0, gix-transport v0.26.0, gix-protocol v0.27.0, gix-revision v0.11.0, gix-refspec v0.8.0, gix-worktree v0.13.0, gix v0.38.0 ([`e6cc618`](https://github.com/GitoxideLabs/gitoxide/commit/e6cc6184a7a49dbc2503c1c1bdd3688ca5cec5fe))
  - Adjust manifests prior to release ([`addd789`](https://github.com/GitoxideLabs/gitoxide/commit/addd78958fdd1e54eb702854e96079539d01965a))
  - Prepare changelogs prior to release ([`94c99c7`](https://github.com/GitoxideLabs/gitoxide/commit/94c99c71520f33269cc8dbc26f82a74747cc7e16))

</details>

## 0.29.1 (2023-03-26)

A maintenance release without any user-facing changes.

## 0.29.0 (2023-03-14)

A maintenance release without any user-facing changes.

## 0.28.0 (2023-03-10)

### Bug Fixes (BREAKING)

- <csr-id-72ec01b6e37e56fda72e8f137c92dc2276bc0791/> add `ReadLineBufRead::readline_str(&mut String)` to get consistent readline behaviour.
  Previously the `async` version of the transport implementation would use the default `read_line` implementation
  which would search for newlines in packetlines. However, these aren't always emitted which could lead to
  multiple packetlines to be concatenated.
  
  Now the we always use our implementation which simply treats one packet line as line, no matter whether
  or not it ends with optional newline.

### Bug Fixes

- <csr-id-397ed90a36c0b86e2c9022b2787656746045c5a3/> Assure `ReadlineBufRead::readline_str()` calls our implementation for `Box<T: ReadlineBufRead>` as well.
  This fixes a bug where the HTTP implementation would incorrectly concatenate packetlines without newlines
  as sent by the server for shallow info lines.

### New Features (BREAKING)

- <csr-id-7830f1e112ed3c936b08ab53cd20b9eff7feb7d5/> HTTP transport uses url identity if username and password is set.
  Note that this also changes `http::Transport::new(...)` to accept a `gix_url::Url`
  instead of a string as it's typically the input and makes it easier to derive an
  identity.

## 0.27.0 (2023-03-04)

A maintenance release without user-facing changes.

## 0.26.0 (2023-03-01)

A maintenance release without user-facing changes.

## 0.25.6 (2023-02-20)

### Bug Fixes

- <csr-id-135d317065aae87af302beb6c26bb6ca8e30b6aa/> compatibility with `bstr` v1.3, use `*.as_bytes()` instead of `.as_ref()`.
  `as_ref()` relies on a known target type which isn't always present. However, once
  there is only one implementation, that's no problem, but when that changes compilation
  fails due to ambiguity.
- <csr-id-3ee602d4cddaed69a875b76d8c941f51615b7048/> failure to set the http.version isn't critical.
  Failing to set the version isn't critical, and may indeed fail depending on the version
  of libcurl we are built against.
  Furthermore, `git` itself doesn't actually check for errors when configuring curl at all,
  treating all or most flags as non-critical.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 4 commits contributed to the release over the course of 2 calendar days.
- 3 days passed between releases.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.4.3, gix-hash v0.10.3, gix-features v0.26.5, gix-actor v0.17.2, gix-glob v0.5.5, gix-path v0.7.2, gix-quote v0.4.2, gix-attributes v0.8.3, gix-validate v0.7.3, gix-object v0.26.2, gix-ref v0.24.1, gix-config v0.16.2, gix-command v0.2.4, gix-url v0.13.3, gix-credentials v0.9.2, gix-discover v0.13.1, gix-index v0.12.4, gix-mailmap v0.9.3, gix-pack v0.30.3, gix-packetline v0.14.3, gix-transport v0.25.6, gix-protocol v0.26.4, gix-revision v0.10.4, gix-refspec v0.7.3, gix-worktree v0.12.3, gix v0.36.1 ([`9604783`](https://github.com/GitoxideLabs/gitoxide/commit/96047839a20a657a559376b0b14c65aeab96acbd))
  - Compatibility with `bstr` v1.3, use `*.as_bytes()` instead of `.as_ref()`. ([`135d317`](https://github.com/GitoxideLabs/gitoxide/commit/135d317065aae87af302beb6c26bb6ca8e30b6aa))
  - Release gix-transport v0.25.5 ([`f872ba8`](https://github.com/GitoxideLabs/gitoxide/commit/f872ba8271a5d632acc071e7a857ef19f7cf5610))
  - Failure to set the http.version isn't critical. ([`3ee602d`](https://github.com/GitoxideLabs/gitoxide/commit/3ee602d4cddaed69a875b76d8c941f51615b7048))

</details>

## 0.25.5 (2023-02-17)

### Bug Fixes

- <csr-id-3ee602d4cddaed69a875b76d8c941f51615b7048/> failure to set the http.version isn't critical.
  Failing to set the version isn't critical, and may indeed fail depending on the version
  of libcurl we are built against.
  Furthermore, `git` itself doesn't actually check for errors when configuring curl at all,
  treating all or most flags as non-critical.

## 0.25.4 (2023-02-17)

<csr-id-5bef0a00e8d01110c054a517f6d9696f981a7efc/>
<csr-id-2f3725efcaa439db4e10ade1b9fbeb1258fd93c1/>
<csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/>
<csr-id-533e887e80c5f7ede8392884562e1c5ba56fb9a8/>

### Bug Fixes (BREAKING)

- <csr-id-08dcda254bc942dcc36d432cf7130c2ce4c6d54e/> `Capabiltiies::from_lines()` takes a single buffer.
  That way it doesn't have to convert to `String` as intermediary
  which may fail as illformed UTF8 might be present.
  
  Performance wise, reading all lines ahead of time, it is the same
  as it was before as it would collect all lines beforehand anyway.
  
  We are also seeing only a few lines in V2, and in V1 it was
  fully streaming already.
- <csr-id-4308a209dddcbb461c34d45fb9af8b4621d4600a/> `max-pure` now builds without any C build tooling due to lack of `openssl-sys`.
  To make this work, we leave the `reqwest` configuration to downstream crates.
  Note that this means downstream will have to select their TLS settings
  themselves, so builds may fail after upgrade until this is done.
  
  An example for a `reqwest` configuration can be found in the
  `gitoxide` Cargo.toml in the root of the `gitoxide` repository.

### New Features (BREAKING)

- <csr-id-6fa27642aa57613cae82ae680f02923dad25d474/> ptions for `client::connect()` and support for more than one ssh variant, including permission-denied detection.
  Options can be passed down to `client::ssh::connect()` to further configure it
  similar to what git itself offers. That way, it's possible to use different ssh commands
  and support all of gits configuration options.
  
  Support for multiple ssh variants was added to use them (and their flags) correctly.
  
  Detection of permission-denied errors due to invalid credentials was added so re-authentication
  in upper layers can be implemented.
- <csr-id-041eca547a6629c8540728eba95dbcd636285ba9/> make streaming otional for any reqwest.
  One can now indicate when initiating a reqwest that the transport doesn't
  have to stream the data, even though it will always be provided to an
  `std::io::Write`.
  
  Note that this is at the discretion of the transport implementation and streaming
  might still be done despite it not being requested.
  
  Note that the caller should set this 'streaming' flag if the upper bound of data
  is high for keeping it in memory or can't be estimated. This is generally true
  when sending packs.
- <csr-id-1204bfcaadd31ed198b923df05f19115da3754a4/> Provide support for reading packetlines directly.
  The handshake response itself now provides a `ref` read implementation
  with direct readline support. That way one can avoid having to go
  through `String`.
- <csr-id-8e158c3f4056f59724fe91587157ef0daa517964/> interpret the FollowRedirects option for the curl HTTP backend.
  This comes with changes to the `HTTP` trait which now requires a base-url
  to be provided as well.
- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `git-features` and `git-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.
- <csr-id-78ad3df64f2c016ba17b158bd9ab1d2341aab399/> add `fetch::Transport::configure` to generically configure any transport.
- <csr-id-32dc1829a5661f66396d109c8d0a8eaae6b1f532/> use `git-credentials` in `git-protocol`

### Changed (BREAKING)

- <csr-id-07512db093e62d9b9185368bd3fa561cfcd1d1d2/> `client::TransportWithoutIO::to_url()` returns `Cow<'_, BStr>`.
  That way, it's possible to efficiently return URLs in the right format,
  or return generates ones as needed.
- <csr-id-fe2042bff9ae38bf76b76cef14986f9f76bded7d/> `client::TransportWithoutIO::to_url()` returns `BString`.
  That way it will not be lossy in case the URL represents a path, which
  is relevant for transports that refer to paths.
  
  Note that this doesn't matter when the url actually is a URL, as it's
  specified to be valid unicode (I think).
- <csr-id-759b5d482de048deb24d14043a173079914e7ac8/> `client::TransportV2Ext::invoke()` supports owned `capabilities`.
  That way it's easier to pass custom agent strings when invoking.
- <csr-id-1cf66c4dbc7a0404701efe4335363c2636ce32f8/> `client::http::connect()` returns `Transport<Impl>` directly.
  It' can't fail, so no need to return `Result<_, Infallible>`.
- <csr-id-99905bacace8aed42b16d43f0f04cae996cb971c/> upgrade `bstr` to `1.0.1`
- <csr-id-9509ce4faeca8b4e1527bac625370403495bb03c/> `client::connect()` supports anything that parses into a `git_url::Url`; turn http url back to &str
  The http url is always valid UTF-8 and doesn't contain invalid paths,
  thus we should have the type system reflect that.
- <csr-id-52e8c149ff17ce894cc30d03ead1988f52f0663e/> `client::connect()` now takes a `&BStr` as URL
- <csr-id-71a43d0bc12661efcb9c94697c704f700a3be488/> use `thiserror` instead of `quickerror`
- <csr-id-12589cc6f08e4d7aabae30bcdadaa0c2b4850229/> adapt to changes in `git-url` and use `BString` to represent URLs.
  They can contain paths, which is why `String` can't repsent a URL
  losslessly.
  
  For HTTP urls these are ultimately UTF-8 strings though.

### New Features

<csr-id-0a2b135d19ce1f1b4b0394befaa3949906322c97/>
<csr-id-9a2f7cd55c05f2fdb0ae62f0efca9dfa451694c7/>
<csr-id-5034544b36994177009ccc8d6c07cb000b429174/>
<csr-id-e701e7e9cc571108ca210fc0ca23494d6a1c7208/>
<csr-id-68ed6d7e2cabc3d3bc78a29003863cd4194549fa/>
<csr-id-42acc88bbc63850c0d38db70bc46b1058875e2a0/>
<csr-id-8e17534b0efa7418eabdc36f89bab9f9db7b2c38/>
<csr-id-0fd57c6b491a3c8d0127bc1d1f0eb958437edff9/>
<csr-id-e05c1fefeed23dbedf0420e04a2a408510775380/>
<csr-id-b1c40b0364ef092cd52d03b34f491b254816b18d/>
<csr-id-517677147f1c17304c62cf97a1dd09f232ebf5db/>
<csr-id-f6a6a499f20e12e2bcca734bdf3c8599d37f6a6f/>
<csr-id-39778fd76191cfdb60df87eab8da59e575e48c78/>

- <csr-id-d59d362f12bf617656bae80596120c8bf823b090/> add and implement various new http options for the `curl` backend.
  - `schannel_check_revoke` as `curl`-backend specific configuration.

### Changed

- <csr-id-28615b3bb9acff86d7a5520172513e3cc22aeda1/> `TransportV2Ext::invoke(…,features,…)` can take key-value pairs more flexibly.
  Value can now also be owned, which is useful if the value type is a
  `Cow<'_, String>`.

### Documentation

- <csr-id-39ed9eda62b7718d5109135e5ad406fb1fe2978c/> fix typos

### Bug Fixes

<csr-id-5f2276b63129163096be3cb229864fc589348da8/>
<csr-id-ff0332e815c228cc5cdfe58c3598ad261bb2879e/>
<csr-id-85dcda81d3fec03ad5687b0e0329cefedd925722/>
<csr-id-0d0eb4aa46b265f97ada7b54d8bcc29decc42e50/>
<csr-id-4927adf1a57166b581fc293a33f84ef628af70db/>
<csr-id-7ab7c2409a47fae587531c0c3b203cd646e32984/>
<csr-id-b0083e38c82829b4d8b81542fc8d1025089e2869/>
<csr-id-375051fa97d79f95fa7179b536e616c4aefd88e2/>
<csr-id-4b5d6dfb58f325bba692e1e32636c24ba058022f/>
<csr-id-41b0c19e1aca9406015932862058756af2a26dda/>
<csr-id-6d8b66a9bee901eb8cb869e6e28dbb25988f1fed/>
<csr-id-237682a529dc54e33e4738f34915d872aeb89514/>
<csr-id-5220f9a59fb699e111342b076145a6899d36d433/>

- <csr-id-eff7ad79d8b920ab9d936d6268060cfc8ae1b47a/> make clear in docs that the writer needs to be dropped for good measure.
  Otherwise, some transports might deadlock.
- <csr-id-acb4c170395779d1c34d74951121acd5c5b19c65/> Use single quotes for ssh path arg
  Git uses this method of quoting args for SSH transport too
  Some Git SSH servers require this method to be used (eg. BitBucket)
- <csr-id-85c33825678bddde5a3fe409bbb1ff5cecd3a0fc/> Place port for PuTTY and derivates in separate argument
  All three PuTTY clients require the port to be separated from the "-P"
  argument
- <csr-id-6ba799c9d6b17ed665d3c352c3c4bb35c9f771bb/> `gix clone ssh://...` won't deadlock anymore.
  For `cargo` specifically we now parse stderr to see if permission errors
  occour. This links stderr and stdout and we have to pass information from
  a supervisor thread that parses stderr to stdout and use the information to
  return a custom io error in time.
  Now the algorithm is adjusted to never be able to deadlock, as the problem
  is inherently racy and somewhat hard to implement it properly especially without
  a good test suite built-into `gitoxde` - there are no ssh servers one can easily
  spin up cross-platform.
- <csr-id-ec2f2e31a714334bc0942eab08d306d4e0952933/> file:// command invocation won't spill stderr output.
  This usually doesn't add any benefit to the user as we might see
  events like the git process' failure to flush to a closed channel
  even though this is entirely handled by the Rust side of things.
  
  I can imagine that one day this might become a configurable to help
  with debugging to help making better-behaved clients, but maybe it
  won't ever matter once the default file:// transport is built-in and
  native.
- <csr-id-fed38c90df546c4bfc57ef66c92b4c9312c90586/> improve error message for when an invoked transport program can't be found.
- <csr-id-f0997bfab2ba66fb12b0c9d4d673faeabda9687c/> assure processing thread is up before continuing.
  That way one may hope that we never leave stderr output unprocessed.
- <csr-id-923278b4f245c31245a83f5f4d6e3b7dce8134e2/> port selections for SSH urls are now respected for protocol V1 as well.
- <csr-id-0ff127c62c2cc47b93ef4af108a382c62af1d3fb/> propery adjust `host` argument for `ssh` program to include a user name.
  Otherwise it would not use a user at all which then defaults to the currently logged
  in user, something that typically won't work with servers that demand `git`.
- <csr-id-c62e5c7d415351aefafeb75f0ab926c7c45c6ede/> fixes SSH clone from scp-like/relatives URLs
  - Removes git-upload-pack extra parameters (rejected by both github and gitlab)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 736 commits contributed to the release.
- 61 commits were understood as [conventional](https://www.conventionalcommits.org).
- 14 unique issues were worked on: [#198](https://github.com/GitoxideLabs/gitoxide/issues/198), [#200](https://github.com/GitoxideLabs/gitoxide/issues/200), [#222](https://github.com/GitoxideLabs/gitoxide/issues/222), [#254](https://github.com/GitoxideLabs/gitoxide/issues/254), [#279](https://github.com/GitoxideLabs/gitoxide/issues/279), [#301](https://github.com/GitoxideLabs/gitoxide/issues/301), [#329](https://github.com/GitoxideLabs/gitoxide/issues/329), [#386](https://github.com/GitoxideLabs/gitoxide/issues/386), [#450](https://github.com/GitoxideLabs/gitoxide/issues/450), [#470](https://github.com/GitoxideLabs/gitoxide/issues/470), [#602](https://github.com/GitoxideLabs/gitoxide/issues/602), [#639](https://github.com/GitoxideLabs/gitoxide/issues/639), [#691](https://github.com/GitoxideLabs/gitoxide/issues/691), [#XXX](https://github.com/GitoxideLabs/gitoxide/issues/XXX)

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 26 times to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#198](https://github.com/GitoxideLabs/gitoxide/issues/198)**
  - Adjust all changelogs to fulfil requirements for publishing ([`04b9ca0`](https://github.com/GitoxideLabs/gitoxide/commit/04b9ca025a1667529b2221ab4280bd3c8dae01cf))
  - Deduplicate conventional message ids ([`e695eda`](https://github.com/GitoxideLabs/gitoxide/commit/e695eda8cd183f703d9a3e59b7c3c7fa496ea1d2))
  - Regenerate all changelogs to get links ([`0c81769`](https://github.com/GitoxideLabs/gitoxide/commit/0c817690bd444f52bed2936b2b451cafd87dde92))
  - Mention actual issues that where worked on ([`a517e39`](https://github.com/GitoxideLabs/gitoxide/commit/a517e39a81145b331f6c7a6cc2fc22e25daf42e2))
  - Respect release-wide ignore list to allow removing entire conventional headlines ([`145103d`](https://github.com/GitoxideLabs/gitoxide/commit/145103d4aa715386da9d4953f7f85fadc49fff9a))
  - Rebuild all changelogs to assure properly ordered headlines ([`4a9a05f`](https://github.com/GitoxideLabs/gitoxide/commit/4a9a05f95930bad5938d4ce9c517ebf0e0b990f1))
  - Sort all commits by time, descending… ([`f536bad`](https://github.com/GitoxideLabs/gitoxide/commit/f536bad20ffbac4dc353dfeb1a917bb88becbb78))
  - Greatly reduce changelog size now that the traversal fix is applied ([`a0bc98c`](https://github.com/GitoxideLabs/gitoxide/commit/a0bc98c06c349de2fd6e0d4593606e68b98def72))
  - Fixup remaining changelogs… ([`2f75db2`](https://github.com/GitoxideLabs/gitoxide/commit/2f75db294fcf20c325555822f65629611be52971))
  - Generate changelogs with details ([`e1861ca`](https://github.com/GitoxideLabs/gitoxide/commit/e1861caa435d312953a9fea7ceff6d2e07b03443))
  - Update all changelogs with details ([`58ab2ae`](https://github.com/GitoxideLabs/gitoxide/commit/58ab2aee23ba70a536e9487b44fb04c610374d1a))
  - Update changelogs ([`c857d61`](https://github.com/GitoxideLabs/gitoxide/commit/c857d61ce3ce342012a2c4ba10a8327822aa530e))
  - Avoid adding newlines which make writing unstable ([`6b5c394`](https://github.com/GitoxideLabs/gitoxide/commit/6b5c394f49282a8d09c2a9ffece840e4683572db))
  - Fix section headline level ([`9d6f263`](https://github.com/GitoxideLabs/gitoxide/commit/9d6f263beef289d227dec1acc2d4240087cb9be6))
  - Write first version of changlogs thus far… ([`719b6bd`](https://github.com/GitoxideLabs/gitoxide/commit/719b6bdf543b8269ccafad9ad6b46e0c55efaa38))
  - Parse more user generated section content, adapt existing changelogs to work correctly ([`2f43a54`](https://github.com/GitoxideLabs/gitoxide/commit/2f43a54298e7ecfff2334627df149fe0882b5d1d))
- **[#200](https://github.com/GitoxideLabs/gitoxide/issues/200)**
  - Feat: Lift io::Errors to response::Error::UploadPack(…)… ([`f293b63`](https://github.com/GitoxideLabs/gitoxide/commit/f293b633d16c0f7393d0ede64e12f14e47d0296b))
- **[#222](https://github.com/GitoxideLabs/gitoxide/issues/222)**
  - Update changelogs prior to release ([`9a493d0`](https://github.com/GitoxideLabs/gitoxide/commit/9a493d0651b0b6d71cf230dc510a658be7f8cb19))
- **[#254](https://github.com/GitoxideLabs/gitoxide/issues/254)**
  - Adjust changelogs prior to git-pack release ([`6776a3f`](https://github.com/GitoxideLabs/gitoxide/commit/6776a3ff9fa5a283da06c9ec5723d13023a0b267))
- **[#279](https://github.com/GitoxideLabs/gitoxide/issues/279)**
  - Adjust to changes in git-hash and git-pack ([`0cae25b`](https://github.com/GitoxideLabs/gitoxide/commit/0cae25b1bb3c902ec323f17a1d9743e42fe213d0))
- **[#301](https://github.com/GitoxideLabs/gitoxide/issues/301)**
  - Update changelogs prior to release ([`84cb256`](https://github.com/GitoxideLabs/gitoxide/commit/84cb25614a5fcddff297c1713eba4efbb6ff1596))
- **[#329](https://github.com/GitoxideLabs/gitoxide/issues/329)**
  - In-manifest and in-lib documentation of feature toggles ([`39778fd`](https://github.com/GitoxideLabs/gitoxide/commit/39778fd76191cfdb60df87eab8da59e575e48c78))
  - Document all features related to serde1 ([`72b97f2`](https://github.com/GitoxideLabs/gitoxide/commit/72b97f2ae4dc7642b160f183c6d5df4502dc186f))
- **[#386](https://github.com/GitoxideLabs/gitoxide/issues/386)**
  - Adapt to changes in git-sec ([`c5e2346`](https://github.com/GitoxideLabs/gitoxide/commit/c5e2346cee53019b1b321e45cf080b210e60bb7a))
  - Use `git-credentials` in `git-protocol` ([`32dc182`](https://github.com/GitoxideLabs/gitoxide/commit/32dc1829a5661f66396d109c8d0a8eaae6b1f532))
- **[#450](https://github.com/GitoxideLabs/gitoxide/issues/450)**
  - `client::Capabilities` lifetimes now point to `'a` instead of `'self`. ([`4b5d6df`](https://github.com/GitoxideLabs/gitoxide/commit/4b5d6dfb58f325bba692e1e32636c24ba058022f))
  - Set the protocol version for local git transports as well. ([`41b0c19`](https://github.com/GitoxideLabs/gitoxide/commit/41b0c19e1aca9406015932862058756af2a26dda))
  - Remove `Drop` for `SpawnProcessOnDemand`. ([`6d8b66a`](https://github.com/GitoxideLabs/gitoxide/commit/6d8b66a9bee901eb8cb869e6e28dbb25988f1fed))
  - Allow defaulting `client::Capabilities`. ([`e05c1fe`](https://github.com/GitoxideLabs/gitoxide/commit/e05c1fefeed23dbedf0420e04a2a408510775380))
  - Use `&dyn Any` instead of unspecified serialization format, as it's the right way. ([`779eefe`](https://github.com/GitoxideLabs/gitoxide/commit/779eefed97685300f4cd7b09957d3442c96e5b1f))
  - Add `fetch::Transport::configure` to generically configure any transport. ([`78ad3df`](https://github.com/GitoxideLabs/gitoxide/commit/78ad3df64f2c016ba17b158bd9ab1d2341aab399))
  - `client::http::connect()` returns `Transport<Impl>` directly. ([`1cf66c4`](https://github.com/GitoxideLabs/gitoxide/commit/1cf66c4dbc7a0404701efe4335363c2636ce32f8))
  - Revert "FAIL: try to make the transport configurable after being boxed, but…" ([`fbb96e4`](https://github.com/GitoxideLabs/gitoxide/commit/fbb96e4d55e322243bf5500605f72e93b103e308))
  - Try to make the transport configurable after being boxed, but… ([`5bef0a0`](https://github.com/GitoxideLabs/gitoxide/commit/5bef0a00e8d01110c054a517f6d9696f981a7efc))
  - Option to print server information about the connection ([`4720666`](https://github.com/GitoxideLabs/gitoxide/commit/4720666c8bfdaa3acc5c832b44755d4b4f86e16e))
  - Upgrade `bstr` to `1.0.1` ([`99905ba`](https://github.com/GitoxideLabs/gitoxide/commit/99905bacace8aed42b16d43f0f04cae996cb971c))
  - Adjust to changes in `git-url` ([`bb83843`](https://github.com/GitoxideLabs/gitoxide/commit/bb838430ecbaa18921ef60af04ff684809572ce2))
  - Make async `conenct()` signature compatible with the blocking implementation. ([`5220f9a`](https://github.com/GitoxideLabs/gitoxide/commit/5220f9a59fb699e111342b076145a6899d36d433))
  - Sketch of simple delegate to collect listed refs ([`1c5f561`](https://github.com/GitoxideLabs/gitoxide/commit/1c5f5617940efe818a5e2aca5afe2cbd7f4ad940))
  - Adjust to changes in `git-transport` ([`94a623b`](https://github.com/GitoxideLabs/gitoxide/commit/94a623b57e8fa2876731f74224b406ac56838edc))
  - Fix async `connect()` to match new signature ([`eb15a79`](https://github.com/GitoxideLabs/gitoxide/commit/eb15a7971f864bfe02073a21d545ce9ac3dc58e5))
  - `client::connect()` supports anything that parses into a `git_url::Url`; turn http url back to &str ([`9509ce4`](https://github.com/GitoxideLabs/gitoxide/commit/9509ce4faeca8b4e1527bac625370403495bb03c))
  - `client::connect()` now takes a `&BStr` as URL ([`52e8c14`](https://github.com/GitoxideLabs/gitoxide/commit/52e8c149ff17ce894cc30d03ead1988f52f0663e))
  - `connect()` method is available in when `async-std` feature is set along with `async-client` ([`f6a6a49`](https://github.com/GitoxideLabs/gitoxide/commit/f6a6a499f20e12e2bcca734bdf3c8599d37f6a6f))
  - Use `thiserror` instead of `quickerror` ([`71a43d0`](https://github.com/GitoxideLabs/gitoxide/commit/71a43d0bc12661efcb9c94697c704f700a3be488))
  - Better docs for `git-transport` ([`30b7b67`](https://github.com/GitoxideLabs/gitoxide/commit/30b7b67740f80b9954c7fe77d7007722cb95d673))
  - Adapt to changes in `git-url` ([`9456146`](https://github.com/GitoxideLabs/gitoxide/commit/9456146531226e5efc6e1e4e2e89b03683f8a422))
  - Adapt to changes in `git-url` and use `BString` to represent URLs. ([`12589cc`](https://github.com/GitoxideLabs/gitoxide/commit/12589cc6f08e4d7aabae30bcdadaa0c2b4850229))
- **[#470](https://github.com/GitoxideLabs/gitoxide/issues/470)**
  - Update changelogs prior to release ([`caa7a1b`](https://github.com/GitoxideLabs/gitoxide/commit/caa7a1bdef74d7d3166a7e38127a59f5ab3cfbdd))
- **[#602](https://github.com/GitoxideLabs/gitoxide/issues/602)**
  - Improve compile-time errors if mutually exclusive http-client features are set. ([`b0083e3`](https://github.com/GitoxideLabs/gitoxide/commit/b0083e38c82829b4d8b81542fc8d1025089e2869))
  - `max-pure` now builds without any C build tooling due to lack of `openssl-sys`. ([`4308a20`](https://github.com/GitoxideLabs/gitoxide/commit/4308a209dddcbb461c34d45fb9af8b4621d4600a))
- **[#639](https://github.com/GitoxideLabs/gitoxide/issues/639)**
  - Correctly display what's actual and expected when failing to parse capabilities. ([`7ab7c24`](https://github.com/GitoxideLabs/gitoxide/commit/7ab7c2409a47fae587531c0c3b203cd646e32984))
- **[#691](https://github.com/GitoxideLabs/gitoxide/issues/691)**
  - Set `rust-version` to 1.64 ([`55066ce`](https://github.com/GitoxideLabs/gitoxide/commit/55066ce5fd71209abb5d84da2998b903504584bb))
- **[#XXX](https://github.com/GitoxideLabs/gitoxide/issues/XXX)**
  - Prepare changelogs prior to release ([`8c0bca3`](https://github.com/GitoxideLabs/gitoxide/commit/8c0bca37ff9fbaadbe55561fb2b0d649980c95b1))
- **Uncategorized**
  - Release gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`7fc00f8`](https://github.com/GitoxideLabs/gitoxide/commit/7fc00f87d74aedf631ce4032be1cdfe1804c7e7d))
  - Release gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`59e9fac`](https://github.com/GitoxideLabs/gitoxide/commit/59e9fac67d1b353e124300435b55f6b5468d7deb))
  - Release gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`48f5bd2`](https://github.com/GitoxideLabs/gitoxide/commit/48f5bd2014fa3dda6fbd60d091065c5537f69453))
  - Release gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`a5869e0`](https://github.com/GitoxideLabs/gitoxide/commit/a5869e0b223406820bca836e3e3a7fae2bfd9b04))
  - Release gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`41d57b9`](https://github.com/GitoxideLabs/gitoxide/commit/41d57b98964094fc1528adb09f69ca824229bf25))
  - Release gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`e313112`](https://github.com/GitoxideLabs/gitoxide/commit/e31311257bd138b52042dea5fc40c3abab7f269b))
  - Release gix-features v0.26.4, gix-actor v0.17.1, gix-glob v0.5.3, gix-path v0.7.1, gix-quote v0.4.1, gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`6efd0d3`](https://github.com/GitoxideLabs/gitoxide/commit/6efd0d31fbeca31ab7319aa2ac97bb31dc4ce055))
  - Release gix-date v0.4.2, gix-hash v0.10.2, gix-features v0.26.4, gix-actor v0.17.1, gix-glob v0.5.3, gix-path v0.7.1, gix-quote v0.4.1, gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`6ccc88a`](https://github.com/GitoxideLabs/gitoxide/commit/6ccc88a8e4a56973b1a358cf72dc012ee3c75d56))
  - Merge branch 'rename-crates' into inform-about-gix-rename ([`c9275b9`](https://github.com/GitoxideLabs/gitoxide/commit/c9275b99ea43949306d93775d9d78c98fb86cfb1))
  - Fix git-transport tests ([`1727fe9`](https://github.com/GitoxideLabs/gitoxide/commit/1727fe9e64597a02e231b84fb94a35ed6ed37a50))
  - Rename `git-testtools` to `gix-testtools` ([`b65c33d`](https://github.com/GitoxideLabs/gitoxide/commit/b65c33d256cfed65d11adeff41132e3e58754089))
  - Adjust to renaming of `git-pack` to `gix-pack` ([`1ee81ad`](https://github.com/GitoxideLabs/gitoxide/commit/1ee81ad310285ee4aa118118a2be3810dbace574))
  - Adjust to renaming of `git-odb` to `gix-odb` ([`476e2ad`](https://github.com/GitoxideLabs/gitoxide/commit/476e2ad1a64e9e3f0d7c8651d5bcbee36cd78241))
  - Adjust to renaming of `git-index` to `gix-index` ([`86db5e0`](https://github.com/GitoxideLabs/gitoxide/commit/86db5e09fc58ce66b252dc13b8d7e2c48e4d5062))
  - Adjust to renaming of `git-diff` to `gix-diff` ([`49a163e`](https://github.com/GitoxideLabs/gitoxide/commit/49a163ec8b18f0e5fcd05a315de16d5d8be7650e))
  - Adjust to renaming of `git-commitgraph` to `gix-commitgraph` ([`f1dd0a3`](https://github.com/GitoxideLabs/gitoxide/commit/f1dd0a3366e31259af029da73228e8af2f414244))
  - Adjust to renaming of `git-mailmap` to `gix-mailmap` ([`2e28c56`](https://github.com/GitoxideLabs/gitoxide/commit/2e28c56bb9f70de6f97439818118d3a25859698f))
  - Adjust to renaming of `git-discover` to `gix-discover` ([`53adfe1`](https://github.com/GitoxideLabs/gitoxide/commit/53adfe1c34e9ea3b27067a97b5e7ac80b351c441))
  - Adjust to renaming of `git-chunk` to `gix-chunk` ([`59194e3`](https://github.com/GitoxideLabs/gitoxide/commit/59194e3a07853eae0624ebc4907478d1de4f7599))
  - Adjust to renaming of `git-bitmap` to `gix-bitmap` ([`75f2a07`](https://github.com/GitoxideLabs/gitoxide/commit/75f2a079b17489f62bc43e1f1d932307375c4f9d))
  - Adjust to renaming for `git-protocol` to `gix-protocol` ([`823795a`](https://github.com/GitoxideLabs/gitoxide/commit/823795addea3810243cab7936cd8ec0137cbc224))
  - Adjust to renaming of `git-refspec` to `gix-refspec` ([`c958802`](https://github.com/GitoxideLabs/gitoxide/commit/c9588020561577736faa065e7e5b5bb486ca8fe1))
  - Adjust to renaming of `git-revision` to `gix-revision` ([`ee0ee84`](https://github.com/GitoxideLabs/gitoxide/commit/ee0ee84607c2ffe11ee75f27a31903db68afed02))
  - Adjust to renaming of `git-transport` to `gix-transport` ([`b2ccf71`](https://github.com/GitoxideLabs/gitoxide/commit/b2ccf716dc4425bb96651d4d58806a3cc2da219e))
  - Rename `git-transport` to `gix-transport` ([`8c353ea`](https://github.com/GitoxideLabs/gitoxide/commit/8c353ea00c805604113a567d2f5157be94cc9f28))
  - Adjust to renaming of `git-credentials` to `gix-credentials` ([`6b18abc`](https://github.com/GitoxideLabs/gitoxide/commit/6b18abcf2856f02ab938d535a65e51ac282bf94a))
  - Adjust to renaming of `git-prompt` to `gix-prompt` ([`6a4654e`](https://github.com/GitoxideLabs/gitoxide/commit/6a4654e0d10ab773dd219cb4b731c0fc1471c36d))
  - Adjust to renaming of `git-command` to `gix-command` ([`d26b8e0`](https://github.com/GitoxideLabs/gitoxide/commit/d26b8e046496894ae06b0bbfdba77196976cd975))
  - Adjust to renaming of `git-packetline` to `gix-packetline` ([`5cbd22c`](https://github.com/GitoxideLabs/gitoxide/commit/5cbd22cf42efb760058561c6c3bbcd4dab8c8be1))
  - Adjust to renaming of `git-worktree` to `gix-worktree` ([`73a1282`](https://github.com/GitoxideLabs/gitoxide/commit/73a12821b3d9b66ec1714d07dd27eb7a73e3a544))
  - Adjust to renamining of `git-worktree` to `gix-worktree` ([`108bb1a`](https://github.com/GitoxideLabs/gitoxide/commit/108bb1a634f4828853fb590e9fc125f79441dd38))
  - Adjust to renamining of `git-tui` to `gix-tui` ([`8782262`](https://github.com/GitoxideLabs/gitoxide/commit/878226282500993e755cdf99bf0076f91130e0cd))
  - Adjust to renaming of `git-url` to `gix-url` ([`b50817a`](https://github.com/GitoxideLabs/gitoxide/commit/b50817aadb143e19f61f64e19b19ec1107d980c6))
  - Adjust to renaming of `git-date` to `gix-date` ([`9a79ff2`](https://github.com/GitoxideLabs/gitoxide/commit/9a79ff2d5cc74c1efad9f41e21095ae498cce00b))
  - Adjust to renamining of `git-attributes` to `gix-attributes` ([`4a8b3b8`](https://github.com/GitoxideLabs/gitoxide/commit/4a8b3b812ac26f2a2aee8ce8ca81591273383c84))
  - Adjust to renaminig of `git-quote` to `gix-quote` ([`648025b`](https://github.com/GitoxideLabs/gitoxide/commit/648025b7ca94411fdd0d90c53e5faede5fde6c8d))
  - Adjust to renaming of `git-config` to `gix-config` ([`3a861c8`](https://github.com/GitoxideLabs/gitoxide/commit/3a861c8f049f6502d3bcbdac752659aa1aeda46a))
  - Adjust to renaming of `git-ref` to `gix-ref` ([`1f5f695`](https://github.com/GitoxideLabs/gitoxide/commit/1f5f695407b034377d94b172465ff573562b3fc3))
  - Adjust to renaming of `git-lock` to `gix-lock` ([`2028e78`](https://github.com/GitoxideLabs/gitoxide/commit/2028e7884ae1821edeec81612f501e88e4722b17))
  - Adjust to renaming of `git-tempfile` to `gix-tempfile` ([`b6cc3eb`](https://github.com/GitoxideLabs/gitoxide/commit/b6cc3ebb5137084a6327af16a7d9364d8f092cc9))
  - Adjust to renaming of `git-object` to `gix-object` ([`fc86a1e`](https://github.com/GitoxideLabs/gitoxide/commit/fc86a1e710ad7bf076c25cc6f028ddcf1a5a4311))
  - Adjust to renaming of `git-actor` to `gix-actor` ([`4dc9b44`](https://github.com/GitoxideLabs/gitoxide/commit/4dc9b44dc52f2486ffa2040585c6897c1bf55df4))
  - Adjust to renaming of `git-validate` to `gix-validate` ([`5e40ad0`](https://github.com/GitoxideLabs/gitoxide/commit/5e40ad078af3d08cbc2ca81ce755c0ed8a065b4f))
  - Adjust to renaming of `git-hash` to `gix-hash` ([`4a9d025`](https://github.com/GitoxideLabs/gitoxide/commit/4a9d0257110c3efa61d08c8457c4545b200226d1))
  - Adjust to renaming of `git-features` to `gix-features` ([`e2dd68a`](https://github.com/GitoxideLabs/gitoxide/commit/e2dd68a417aad229e194ff20dbbfd77668096ec6))
  - Adjust to renaming of `git-glob` to `gix-glob` ([`35b2a3a`](https://github.com/GitoxideLabs/gitoxide/commit/35b2a3acbc8f2a03f151bc0a3863163844e0ca86))
  - Adjust to renaming of `git-sec` to `gix-sec` ([`eabbb92`](https://github.com/GitoxideLabs/gitoxide/commit/eabbb923bd5a32fc80fa80f96cfdc2ab7bb2ed17))
  - Adapt to renaming of `git-path` to `gix-path` ([`d3bbcfc`](https://github.com/GitoxideLabs/gitoxide/commit/d3bbcfccad80fc44ea8e7bf819f23adaca06ba2d))
  - Adjust to rename of `git-config-value` to `gix-config-value` ([`622b3e1`](https://github.com/GitoxideLabs/gitoxide/commit/622b3e1d0bffa0f8db73697960f9712024fac430))
  - Release git-features v0.26.4 ([`109f434`](https://github.com/GitoxideLabs/gitoxide/commit/109f434e66559a791d541f86876ded8df10766f1))
  - Release git-features v0.26.3 ([`1ecfb7f`](https://github.com/GitoxideLabs/gitoxide/commit/1ecfb7f8bfb24432690d8f31367488f2e59a642a))
  - Release git-date v0.4.2, git-hash v0.10.2, git-features v0.26.2, git-actor v0.17.1, git-glob v0.5.3, git-path v0.7.1, git-quote v0.4.1, git-attributes v0.8.2, git-config-value v0.10.1, git-tempfile v3.0.2, git-lock v3.0.2, git-validate v0.7.2, git-object v0.26.1, git-ref v0.24.0, git-sec v0.6.2, git-config v0.16.0, git-command v0.2.3, git-prompt v0.3.2, git-url v0.13.2, git-credentials v0.9.1, git-diff v0.26.1, git-discover v0.13.0, git-hashtable v0.1.1, git-bitmap v0.2.1, git-traverse v0.22.1, git-index v0.12.3, git-mailmap v0.9.2, git-chunk v0.4.1, git-pack v0.30.2, git-odb v0.40.2, git-packetline v0.14.2, git-transport v0.25.4, git-protocol v0.26.3, git-revision v0.10.2, git-refspec v0.7.2, git-worktree v0.12.2, git-repository v0.34.0, safety bump 3 crates ([`c196d20`](https://github.com/GitoxideLabs/gitoxide/commit/c196d206d57a310b1ce974a1cf0e7e6d6db5c4d6))
  - Prepare changelogs prior to release ([`7c846d2`](https://github.com/GitoxideLabs/gitoxide/commit/7c846d2102dc767366771925212712ef8cc9bf07))
  - Merge branch 'Lioness100/main' ([`1e544e8`](https://github.com/GitoxideLabs/gitoxide/commit/1e544e82455bf9ecb5e3c2146280eaf7ecd81f16))
  - Fix typos ([`39ed9ed`](https://github.com/GitoxideLabs/gitoxide/commit/39ed9eda62b7718d5109135e5ad406fb1fe2978c))
  - Make clear in docs that the writer needs to be dropped for good measure. ([`eff7ad7`](https://github.com/GitoxideLabs/gitoxide/commit/eff7ad79d8b920ab9d936d6268060cfc8ae1b47a))
  - Thanks clippy ([`bac57dd`](https://github.com/GitoxideLabs/gitoxide/commit/bac57dd05ea2d5a4ee45ef9350fa3f2e19474bc0))
  - Make fmt ([`e22080e`](https://github.com/GitoxideLabs/gitoxide/commit/e22080e4a29d0bad15a99d565a5e3e304a8743ec))
  - Merge branch 'adjustments-for-cargo' ([`7bba270`](https://github.com/GitoxideLabs/gitoxide/commit/7bba2709488b7eb999b8136dbab03af977241678))
  - Improve documentation on http options ([`5bf9547`](https://github.com/GitoxideLabs/gitoxide/commit/5bf954717f5ff7c74783c2e459ebb5134d470583))
  - Merge branch 'ssh-quoting' ([`cc35025`](https://github.com/GitoxideLabs/gitoxide/commit/cc350250d4ee6800c8033891074389455b115072))
  - Refactor ([`deed1f1`](https://github.com/GitoxideLabs/gitoxide/commit/deed1f1a81669c53475a88a504f593884d179363))
  - Use single quotes for ssh path arg ([`acb4c17`](https://github.com/GitoxideLabs/gitoxide/commit/acb4c170395779d1c34d74951121acd5c5b19c65))
  - Merge pull request #712 from exactly-one-kas/putty-port ([`021248c`](https://github.com/GitoxideLabs/gitoxide/commit/021248c8c4784df8f9fa179269f8e6b036d2ddcc))
  - Place port for PuTTY and derivates in separate argument ([`85c3382`](https://github.com/GitoxideLabs/gitoxide/commit/85c33825678bddde5a3fe409bbb1ff5cecd3a0fc))
  - Release git-date v0.4.1, git-features v0.26.1, git-glob v0.5.2, git-attributes v0.8.1, git-tempfile v3.0.1, git-ref v0.23.1, git-sec v0.6.1, git-config v0.15.1, git-prompt v0.3.1, git-url v0.13.1, git-discover v0.12.1, git-index v0.12.2, git-mailmap v0.9.1, git-pack v0.30.1, git-odb v0.40.1, git-transport v0.25.3, git-protocol v0.26.2, git-revision v0.10.1, git-refspec v0.7.1, git-worktree v0.12.1, git-repository v0.33.0 ([`5b5b380`](https://github.com/GitoxideLabs/gitoxide/commit/5b5b3809faa71c658db38b40dfc410224d08a367))
  - Prepare changelogs prior to release ([`93bef97`](https://github.com/GitoxideLabs/gitoxide/commit/93bef97b3c0c75d4bf7119fdd787516e1efc77bf))
  - Merge branch 'patch-1' ([`b93f0c4`](https://github.com/GitoxideLabs/gitoxide/commit/b93f0c49fc677b6c19aea332cbfc1445ce475375))
  - Thanks clippy ([`9e04685`](https://github.com/GitoxideLabs/gitoxide/commit/9e04685dd3f109bfb27663f9dc7c04102e660bf2))
  - Upgrade base64 ([`b5408ba`](https://github.com/GitoxideLabs/gitoxide/commit/b5408baa4798ba12d7e6450f6f0aa0f630983f0c))
  - Export `PostBodyDataKind` ([`7fa757f`](https://github.com/GitoxideLabs/gitoxide/commit/7fa757ff3b9aa620b1e68fb9710da687ff90cd21))
  - Release git-ref v0.23.0, git-config v0.15.0, git-command v0.2.2, git-diff v0.26.0, git-discover v0.12.0, git-mailmap v0.9.0, git-pack v0.30.0, git-odb v0.40.0, git-transport v0.25.2, git-protocol v0.26.1, git-revision v0.10.0, git-refspec v0.7.0, git-worktree v0.12.0, git-repository v0.32.0 ([`ffb5b6a`](https://github.com/GitoxideLabs/gitoxide/commit/ffb5b6a21cb415315db6fd5294940c7c6deb4538))
  - Prepare changelogs prior to release ([`4381a03`](https://github.com/GitoxideLabs/gitoxide/commit/4381a03a34c305f31713cce234c2afbf8ac60f01))
  - Merge branch 'gix-clone-improvements' ([`76c99f3`](https://github.com/GitoxideLabs/gitoxide/commit/76c99f3005f1b0031921b536f5d268715e41f3c8))
  - `gix clone ssh://...` won't deadlock anymore. ([`6ba799c`](https://github.com/GitoxideLabs/gitoxide/commit/6ba799c9d6b17ed665d3c352c3c4bb35c9f771bb))
  - Release git-transport v0.25.1 ([`e0b12fe`](https://github.com/GitoxideLabs/gitoxide/commit/e0b12fe64b50a1b614111924b55ce02f1c39ac00))
  - File:// command invocation won't spill stderr output. ([`ec2f2e3`](https://github.com/GitoxideLabs/gitoxide/commit/ec2f2e31a714334bc0942eab08d306d4e0952933))
  - Release git-features v0.26.0, git-actor v0.16.0, git-attributes v0.8.0, git-object v0.25.0, git-ref v0.22.0, git-config v0.14.0, git-command v0.2.1, git-url v0.13.0, git-credentials v0.9.0, git-diff v0.25.0, git-discover v0.11.0, git-traverse v0.21.0, git-index v0.11.0, git-mailmap v0.8.0, git-pack v0.29.0, git-odb v0.39.0, git-transport v0.25.0, git-protocol v0.26.0, git-revision v0.9.0, git-refspec v0.6.0, git-worktree v0.11.0, git-repository v0.31.0, safety bump 24 crates ([`5ac9fbe`](https://github.com/GitoxideLabs/gitoxide/commit/5ac9fbe265a5b61c533a2a6b3abfed2bdf7f89ad))
  - Prepare changelogs prior to release ([`30d8ca1`](https://github.com/GitoxideLabs/gitoxide/commit/30d8ca19284049dcfbb0de2698cafae1d1a16b0c))
  - Improve error message for when an invoked transport program can't be found. ([`fed38c9`](https://github.com/GitoxideLabs/gitoxide/commit/fed38c90df546c4bfc57ef66c92b4c9312c90586))
  - Assure processing thread is up before continuing. ([`f0997bf`](https://github.com/GitoxideLabs/gitoxide/commit/f0997bfab2ba66fb12b0c9d4d673faeabda9687c))
  - Parse additional ssh messaegs into io-errors. ([`c60c89d`](https://github.com/GitoxideLabs/gitoxide/commit/c60c89dcede9590f55246495a159a614426402d7))
  - Make fmt ([`511ed00`](https://github.com/GitoxideLabs/gitoxide/commit/511ed0000397a5b268530c8f5362e7d25b7c1594))
  - Merge branch 'adjustments-for-cargo' ([`f8c562a`](https://github.com/GitoxideLabs/gitoxide/commit/f8c562a559e6dc3377583cc7200585dad7c3d481))
  - Ptions for `client::connect()` and support for more than one ssh variant, including permission-denied detection. ([`6fa2764`](https://github.com/GitoxideLabs/gitoxide/commit/6fa27642aa57613cae82ae680f02923dad25d474))
  - Port selections for SSH urls are now respected for protocol V1 as well. ([`923278b`](https://github.com/GitoxideLabs/gitoxide/commit/923278b4f245c31245a83f5f4d6e3b7dce8134e2))
  - Propery adjust `host` argument for `ssh` program to include a user name. ([`0ff127c`](https://github.com/GitoxideLabs/gitoxide/commit/0ff127c62c2cc47b93ef4af108a382c62af1d3fb))
  - Release git-features v0.25.1, git-url v0.12.2, git-odb v0.38.1, git-transport v0.24.2, git-repository v0.30.2 ([`bb0a07b`](https://github.com/GitoxideLabs/gitoxide/commit/bb0a07b5edd5f980989d1a92e74df7f183febe87))
  - Merge branch 'adjustments-for-cargo' ([`d821fc5`](https://github.com/GitoxideLabs/gitoxide/commit/d821fc5b4ef4ba606f2b6bb68b66f7260a0205dc))
  - Add and implement various new http options for the `curl` backend. ([`d59d362`](https://github.com/GitoxideLabs/gitoxide/commit/d59d362f12bf617656bae80596120c8bf823b090))
  - Merge branch 'fix/ssh-clone' ([`3678a6a`](https://github.com/GitoxideLabs/gitoxide/commit/3678a6abab6f59ff7008ccfe02bb8d61da47e166))
  - Refactor ([`24070a3`](https://github.com/GitoxideLabs/gitoxide/commit/24070a3b970554d5d4815e87bcbfb6fb5524a006))
  - Fixes SSH clone from scp-like/relatives URLs ([`c62e5c7`](https://github.com/GitoxideLabs/gitoxide/commit/c62e5c7d415351aefafeb75f0ab926c7c45c6ede))
  - Release git-url v0.12.1, git-transport v0.24.1, git-protocol v0.25.1, git-repository v0.30.1, git-commitgraph v0.12.0, gitoxide-core v0.22.0, gitoxide v0.20.0 ([`08ec3a9`](https://github.com/GitoxideLabs/gitoxide/commit/08ec3a93d77a1018439a5c41c23729ffed27c5a5))
  - Prepare changelogs prior to release ([`68ce15d`](https://github.com/GitoxideLabs/gitoxide/commit/68ce15d07b50cfacdac0d1e42fe7f5e6330ba523))
  - Merge branch 'adjustments-for-cargo' ([`5afa7f5`](https://github.com/GitoxideLabs/gitoxide/commit/5afa7f51342deaf0938e7fb2ebe6a578e83ab645))
  - Release git-date v0.3.1, git-features v0.25.0, git-actor v0.15.0, git-glob v0.5.1, git-path v0.7.0, git-attributes v0.7.0, git-config-value v0.10.0, git-lock v3.0.1, git-validate v0.7.1, git-object v0.24.0, git-ref v0.21.0, git-sec v0.6.0, git-config v0.13.0, git-prompt v0.3.0, git-url v0.12.0, git-credentials v0.8.0, git-diff v0.24.0, git-discover v0.10.0, git-traverse v0.20.0, git-index v0.10.0, git-mailmap v0.7.0, git-pack v0.28.0, git-odb v0.38.0, git-packetline v0.14.1, git-transport v0.24.0, git-protocol v0.25.0, git-revision v0.8.0, git-refspec v0.5.0, git-worktree v0.10.0, git-repository v0.30.0, safety bump 26 crates ([`e6b9906`](https://github.com/GitoxideLabs/gitoxide/commit/e6b9906c486b11057936da16ed6e0ec450a0fb83))
  - Prepare chnagelogs prior to git-repository release ([`7114bbb`](https://github.com/GitoxideLabs/gitoxide/commit/7114bbb6732aa8571d4ab74f28ed3e26e9fbe4d0))
  - Make streaming otional for any reqwest. ([`041eca5`](https://github.com/GitoxideLabs/gitoxide/commit/041eca547a6629c8540728eba95dbcd636285ba9))
  - Don't enforce V2 as protocol, but smoothly downgrade like git does. ([`5f2276b`](https://github.com/GitoxideLabs/gitoxide/commit/5f2276b63129163096be3cb229864fc589348da8))
  - Merge branch 'adjustments-for-cargo' ([`94750e1`](https://github.com/GitoxideLabs/gitoxide/commit/94750e15831969059551af35d31c21009462084d))
  - Improve granularity of IO errors for `curl` backends. ([`0a2b135`](https://github.com/GitoxideLabs/gitoxide/commit/0a2b135d19ce1f1b4b0394befaa3949906322c97))
  - Http transports can now reuse a connection. ([`ff0332e`](https://github.com/GitoxideLabs/gitoxide/commit/ff0332e815c228cc5cdfe58c3598ad261bb2879e))
  - Merge branch 'adjustments-for-cargo' ([`70ccbb2`](https://github.com/GitoxideLabs/gitoxide/commit/70ccbb21b1113bdeb20b52d274141a9fdb75f579))
  - Merge branch 'main' into adjustments-for-cargo ([`bb60d3d`](https://github.com/GitoxideLabs/gitoxide/commit/bb60d3d5cb9dbd7abe61accded6d21e320c624db))
  - Adapt to changes in git-repository ([`89230f4`](https://github.com/GitoxideLabs/gitoxide/commit/89230f4e151056abaa2bce39d9d18f6dd1512d59))
  - Merge branch 'paulyoung/scheme-ext' ([`3e27550`](https://github.com/GitoxideLabs/gitoxide/commit/3e27550577ea942427a57c902570f0416f540753))
  - `IsSpuriousError` trait and its implementation. ([`9a2f7cd`](https://github.com/GitoxideLabs/gitoxide/commit/9a2f7cd55c05f2fdb0ae62f0efca9dfa451694c7))
  - Don't pre-configure curl. ([`85dcda8`](https://github.com/GitoxideLabs/gitoxide/commit/85dcda81d3fec03ad5687b0e0329cefedd925722))
  - Ssh connection remove '=' in port argument ([`0d0eb4a`](https://github.com/GitoxideLabs/gitoxide/commit/0d0eb4aa46b265f97ada7b54d8bcc29decc42e50))
  - Merge branch 'fix-638' ([`eb4c5f0`](https://github.com/GitoxideLabs/gitoxide/commit/eb4c5f051ae2a4eb7178289cfc1437417f265608))
  - Make it possible to parse handshakes without newlines in packetlines #(639) ([`4927adf`](https://github.com/GitoxideLabs/gitoxide/commit/4927adf1a57166b581fc293a33f84ef628af70db))
  - Merge branch 'fixture-async' ([`eca6705`](https://github.com/GitoxideLabs/gitoxide/commit/eca670585db212985d653cb2c6ec3636ec560905))
  - Async version of ref-line parsing now reads line by line. ([`dadd896`](https://github.com/GitoxideLabs/gitoxide/commit/dadd8964ec551702908055476df10624b266a79f))
  - Fix hang when reading packetlines lines directly via HTTP ([`2d033ab`](https://github.com/GitoxideLabs/gitoxide/commit/2d033ab7c7915d27c86a1e7dfbe9cf70d7ae3320))
  - Merge branch 'remove-lines-parsing' ([`9d8e32d`](https://github.com/GitoxideLabs/gitoxide/commit/9d8e32d3c276fec34e3fce0feb29de0d24a8d1d2))
  - Provide support for reading packetlines directly. ([`1204bfc`](https://github.com/GitoxideLabs/gitoxide/commit/1204bfcaadd31ed198b923df05f19115da3754a4))
  - `Capabiltiies::from_lines()` takes a single buffer. ([`08dcda2`](https://github.com/GitoxideLabs/gitoxide/commit/08dcda254bc942dcc36d432cf7130c2ce4c6d54e))
  - Make fmt ([`747008d`](https://github.com/GitoxideLabs/gitoxide/commit/747008d9d370844574dda94e5bec1648c4deb57e))
  - Merge branch 'main' into http-config ([`6b9632e`](https://github.com/GitoxideLabs/gitoxide/commit/6b9632e16c416841ffff1b767ee7a6c89b421220))
  - `client::http::Options::no_proxy` to disable a proxy for given hosts. ([`5034544`](https://github.com/GitoxideLabs/gitoxide/commit/5034544b36994177009ccc8d6c07cb000b429174))
  - `client::http::Options::verbose` to see more debug output. ([`e701e7e`](https://github.com/GitoxideLabs/gitoxide/commit/e701e7e9cc571108ca210fc0ca23494d6a1c7208))
  - Release git-features v0.24.1, git-actor v0.14.1, git-index v0.9.1 ([`7893502`](https://github.com/GitoxideLabs/gitoxide/commit/789350208efc9d5fc6f9bc4f113f77f9cb445156))
  - Interpret the FollowRedirects option for the curl HTTP backend. ([`8e158c3`](https://github.com/GitoxideLabs/gitoxide/commit/8e158c3f4056f59724fe91587157ef0daa517964))
  - Merge branch 'http-config' ([`a4ff140`](https://github.com/GitoxideLabs/gitoxide/commit/a4ff140a0d3607cf282c49228c1248bd36d464fd))
  - Merge branch 'main' into http-config ([`bcd9654`](https://github.com/GitoxideLabs/gitoxide/commit/bcd9654e56169799eb706646da6ee1f4ef2021a9))
  - Make fmt ([`0abab7d`](https://github.com/GitoxideLabs/gitoxide/commit/0abab7da2ec1b8560e6c1eb009f534c9fc7814fe))
  - Release git-hash v0.10.0, git-features v0.24.0, git-date v0.3.0, git-actor v0.14.0, git-glob v0.5.0, git-path v0.6.0, git-quote v0.4.0, git-attributes v0.6.0, git-config-value v0.9.0, git-tempfile v3.0.0, git-lock v3.0.0, git-validate v0.7.0, git-object v0.23.0, git-ref v0.20.0, git-sec v0.5.0, git-config v0.12.0, git-command v0.2.0, git-prompt v0.2.0, git-url v0.11.0, git-credentials v0.7.0, git-diff v0.23.0, git-discover v0.9.0, git-bitmap v0.2.0, git-traverse v0.19.0, git-index v0.9.0, git-mailmap v0.6.0, git-chunk v0.4.0, git-pack v0.27.0, git-odb v0.37.0, git-packetline v0.14.0, git-transport v0.23.0, git-protocol v0.24.0, git-revision v0.7.0, git-refspec v0.4.0, git-worktree v0.9.0, git-repository v0.29.0, git-commitgraph v0.11.0, gitoxide-core v0.21.0, gitoxide v0.19.0, safety bump 28 crates ([`b2c301e`](https://github.com/GitoxideLabs/gitoxide/commit/b2c301ef131ffe1871314e19f387cf10a8d2ac16))
  - Prepare changelogs prior to release ([`e4648f8`](https://github.com/GitoxideLabs/gitoxide/commit/e4648f827c97e9d13636d1bbdc83dd63436e6e5c))
  - Merge branch 'max-pure' ([`03ff188`](https://github.com/GitoxideLabs/gitoxide/commit/03ff1882f2982fba38fbbf245eea13ef9df50f33))
  - Thanks clippy ([`c7cba33`](https://github.com/GitoxideLabs/gitoxide/commit/c7cba333dd8654995b367498609b4280fe394402))
  - Merge branch 'version2021' ([`0e4462d`](https://github.com/GitoxideLabs/gitoxide/commit/0e4462df7a5166fe85c23a779462cdca8ee013e8))
  - Upgrade edition to 2021 in most crates. ([`3d8fa8f`](https://github.com/GitoxideLabs/gitoxide/commit/3d8fa8fef9800b1576beab8a5bc39b821157a5ed))
  - Curl can authenticate the proxy now and store or reject credentials. ([`63b9050`](https://github.com/GitoxideLabs/gitoxide/commit/63b9050240b80c5493dab3e8d0b1c675f83d78d6))
  - Support for proxy authentication in http configuration. ([`68ed6d7`](https://github.com/GitoxideLabs/gitoxide/commit/68ed6d7e2cabc3d3bc78a29003863cd4194549fa))
  - Setup curl proxy authentication method ([`c048990`](https://github.com/GitoxideLabs/gitoxide/commit/c0489900f4ec385c9033c585c16934ff54941d65))
  - Support for reading `http.proxyAuthMethod` ([`92f88c9`](https://github.com/GitoxideLabs/gitoxide/commit/92f88c94ff288b5675ca3296c27ffb66e1716c22))
  - Release git-glob v0.4.2, git-config-value v0.8.2, git-lock v2.2.0, git-ref v0.19.0, git-config v0.11.0, git-discover v0.8.0, git-index v0.8.0, git-transport v0.22.0, git-protocol v0.23.0, git-worktree v0.8.0, git-repository v0.28.0, gitoxide-core v0.20.0, gitoxide v0.18.0, safety bump 9 crates ([`0c253b1`](https://github.com/GitoxideLabs/gitoxide/commit/0c253b15143dcedfe4c66d64ab1ea6e097030651))
  - Prepare changelogs prior to release ([`fe5721f`](https://github.com/GitoxideLabs/gitoxide/commit/fe5721f888c64c79fe9a734a9e33b94a282f8d97))
  - Merge branch 'http-config' ([`665b53e`](https://github.com/GitoxideLabs/gitoxide/commit/665b53e1c2e1de65fafa28b669f58977868bbc81))
  - Merge branch 'push-support' ([`42356ab`](https://github.com/GitoxideLabs/gitoxide/commit/42356abf9d08dd86ce464fa48e25bbcc98ceefd4))
  - Add test to see if we can correctly read the server response. ([`4d84a20`](https://github.com/GitoxideLabs/gitoxide/commit/4d84a208e4d0a8bf3dbcfa6912b92ec1bdf4ec05))
  - `client::RequestWriter::into_parts()` to obtain a bare write handled along with a buf reader with packetline capabilties. ([`42acc88`](https://github.com/GitoxideLabs/gitoxide/commit/42acc88bbc63850c0d38db70bc46b1058875e2a0))
  - Add simple push request/response as obtained through HTTP proxying ([`0573107`](https://github.com/GitoxideLabs/gitoxide/commit/05731070a5cfb403bb82d8d8baa360ffe8cc45a9))
  - Avoid hardcoding some arbitrary default for connect timeouts, use curl default instead like git ([`1766568`](https://github.com/GitoxideLabs/gitoxide/commit/17665683efc8e25cbb35737a8c4132b98e5b6b7a))
  - Set TCP keepalive just like `git` does ([`ee0276c`](https://github.com/GitoxideLabs/gitoxide/commit/ee0276c7659122e32851da8ee6a9e663982bcda5))
  - Set curl `proxy-type` similar to how git does it ([`717b09f`](https://github.com/GitoxideLabs/gitoxide/commit/717b09fb3cac024b85a885e253c52e1f37bc0590))
  - Merge branch 'main' into http-config ([`f4ff821`](https://github.com/GitoxideLabs/gitoxide/commit/f4ff821fd4233dd1dc1a449af4d4600becf3b4ac))
  - Merge branch 'async-fetch' ([`0c9c48b`](https://github.com/GitoxideLabs/gitoxide/commit/0c9c48b3b91a1396eb1796f288a2cb10380d1f14))
  - Fix docs ([`0d1a00d`](https://github.com/GitoxideLabs/gitoxide/commit/0d1a00da4f4e84f989f18d16878cc95ace797b68))
  - Add `Debug` to `client::http::Options` ([`375565f`](https://github.com/GitoxideLabs/gitoxide/commit/375565f20906b4ca373978b89573cf711c3637a9))
  - `client::TransportWithoutIO::to_url()` returns `Cow<'_, BStr>`. ([`07512db`](https://github.com/GitoxideLabs/gitoxide/commit/07512db093e62d9b9185368bd3fa561cfcd1d1d2))
  - `client::TransportWithoutIO::to_url()` returns `BString`. ([`fe2042b`](https://github.com/GitoxideLabs/gitoxide/commit/fe2042bff9ae38bf76b76cef14986f9f76bded7d))
  - Add missing `Debug` impl on transport option types ([`7ca4dec`](https://github.com/GitoxideLabs/gitoxide/commit/7ca4dec2df83ce7763383fb93db5ba0001c2cc27))
  - Fix build ([`b9a5eea`](https://github.com/GitoxideLabs/gitoxide/commit/b9a5eeafb8e86d7f8faaa4ce1884487db24e554d))
  - `client::TransportV2Ext::invoke()` supports owned `capabilities`. ([`759b5d4`](https://github.com/GitoxideLabs/gitoxide/commit/759b5d482de048deb24d14043a173079914e7ac8))
  - `TransportV2Ext::invoke(…,features,…)` can take key-value pairs more flexibly. ([`28615b3`](https://github.com/GitoxideLabs/gitoxide/commit/28615b3bb9acff86d7a5520172513e3cc22aeda1))
  - Explain how the `user_agent` option is going to work on the transport layer ([`328c069`](https://github.com/GitoxideLabs/gitoxide/commit/328c0695692ebde5999c941b95c4cd330edb0f04))
  - Implement all straightforward curl options, which includes basic proxy settings. ([`0b60097`](https://github.com/GitoxideLabs/gitoxide/commit/0b60097671fe2d8037fe44271678fe380ecbd543))
  - Add all fields we'd like to implement for the curl transport. ([`cfc1b9c`](https://github.com/GitoxideLabs/gitoxide/commit/cfc1b9ccea32b2f870427014543196f09cbae9ac))
  - A note about the status of the http `reqwest` backend ([`4724604`](https://github.com/GitoxideLabs/gitoxide/commit/47246047dc9c476149511086612411d39b257bc6))
  - Remove double-arc construct in `reqwest` backend ([`c6a474c`](https://github.com/GitoxideLabs/gitoxide/commit/c6a474c9b22e969b040e7ce05f6fba245dc408d0))
  - Sketch of reqwest specific backends can be handled ([`a8b3f96`](https://github.com/GitoxideLabs/gitoxide/commit/a8b3f96110dc9a68c680bad07c52b0204bd539a3))
  - A sketch of passing curl options down to curl… ([`63e24fc`](https://github.com/GitoxideLabs/gitoxide/commit/63e24fcb0ad66a9fd3de1e4e440bbdbc430fc614))
  - Merge branch 'main' into http-config ([`7c5b37d`](https://github.com/GitoxideLabs/gitoxide/commit/7c5b37d28e98f59a6847368a0d0166d2dbb4acc1))
  - Release git-diff v0.22.0, git-index v0.7.1, git-pack v0.26.0, git-odb v0.36.0, git-transport v0.21.2, git-repository v0.27.0, safety bump 6 crates ([`f0cab31`](https://github.com/GitoxideLabs/gitoxide/commit/f0cab317bb0c2799fa80d16f3ae1b89d6aee4284))
  - Prepare changelogs prior to release ([`f5f3a9e`](https://github.com/GitoxideLabs/gitoxide/commit/f5f3a9edd038a89c8c6c4da02054e5439bcc0071))
  - Fix build ([`910d665`](https://github.com/GitoxideLabs/gitoxide/commit/910d665e66d6e737a7bab3598c0c0ebfdda1a9cc))
  - Thanks clippy ([`0dc4c6f`](https://github.com/GitoxideLabs/gitoxide/commit/0dc4c6fb2199514437acd7629ea2a4c6bc0555c5))
  - Move HTTP service checks up to the HTTP layer (blocking & async) ([`3046646`](https://github.com/GitoxideLabs/gitoxide/commit/3046646a2a0b06a0ca5c2f28b99b9a2b10c73368))
  - Fix fixture to work with test setup. ([`cf9a53b`](https://github.com/GitoxideLabs/gitoxide/commit/cf9a53b8bc7265386d3336cff791462011b42d61))
  - Fix error when no service annoucment is sent by the server ([`a1d876f`](https://github.com/GitoxideLabs/gitoxide/commit/a1d876f8474a05aeca2d852ee126f0d0e110c0f9))
  - Release git-features v0.23.1, git-glob v0.4.1, git-config-value v0.8.1, git-tempfile v2.0.6, git-object v0.22.1, git-ref v0.18.0, git-sec v0.4.2, git-config v0.10.0, git-prompt v0.1.1, git-url v0.10.1, git-credentials v0.6.1, git-diff v0.21.0, git-discover v0.7.0, git-index v0.7.0, git-pack v0.25.0, git-odb v0.35.0, git-transport v0.21.1, git-protocol v0.22.0, git-refspec v0.3.1, git-worktree v0.7.0, git-repository v0.26.0, git-commitgraph v0.10.0, gitoxide-core v0.19.0, gitoxide v0.17.0, safety bump 9 crates ([`d071583`](https://github.com/GitoxideLabs/gitoxide/commit/d071583c5576fdf5f7717765ffed5681792aa81f))
  - Prepare changelogs prior to release ([`423af90`](https://github.com/GitoxideLabs/gitoxide/commit/423af90c8202d62dc1ea4a76a0df6421d1f0aa06))
  - Merge branch 'git_protocol_host' ([`d13c590`](https://github.com/GitoxideLabs/gitoxide/commit/d13c59070ae6f1661dd6fee056cef1ff75c89222))
  - Avoid invalid invocations of `git` by removing `GIT_CONFIG_COUNT` ([`aa315b4`](https://github.com/GitoxideLabs/gitoxide/commit/aa315b4a136bec57a1cce4b245c606904adc5c12))
  - Fix connections over the git:// protocol not specifying the host ([`8f985d4`](https://github.com/GitoxideLabs/gitoxide/commit/8f985d44c71a4434c4cf4ae0e360480bc3694a47))
  - Merge branch 'main' into write-sparse-index ([`c4e6849`](https://github.com/GitoxideLabs/gitoxide/commit/c4e68496c368611ebe17c6693d06c8147c28c717))
  - Make fmt ([`ea2136b`](https://github.com/GitoxideLabs/gitoxide/commit/ea2136b065979cecb3a1fdbf7b20ed7514128d9a))
  - Merge branch 'gix-clone' ([`def53b3`](https://github.com/GitoxideLabs/gitoxide/commit/def53b36c3dec26fa78939ab0584fe4ff930909c))
  - Merge branch 'main' into gix-clone ([`fa27570`](https://github.com/GitoxideLabs/gitoxide/commit/fa27570f491388cce6137af44330d76870d07202))
  - Merge branch 'main' into write-sparse-index ([`70963f5`](https://github.com/GitoxideLabs/gitoxide/commit/70963f5d8e3b59ce6fe8bcc1844218ac717f3390))
  - Merge branch 'paulyoung/reqwest-body' ([`c9c1658`](https://github.com/GitoxideLabs/gitoxide/commit/c9c1658d6afa6edca60d8072a23c7f4899891af1))
  - Merge branch 'main' into gix-clone ([`64f81d7`](https://github.com/GitoxideLabs/gitoxide/commit/64f81d78ae75a0e5914f431bbdc385a6d40f8835))
  - Ensure body can be read before configure_request ([`9065a88`](https://github.com/GitoxideLabs/gitoxide/commit/9065a8824ea80891c4c06ea28e0780e5517a353d))
  - Merge branch 'paulyoung/reqwest-configuration' ([`93f2dd8`](https://github.com/GitoxideLabs/gitoxide/commit/93f2dd8f7db87afc04a523458faaa46f9b33f21a))
  - Turn unwrap into an explicit expectation ([`57d9078`](https://github.com/GitoxideLabs/gitoxide/commit/57d90783edbb20f9c7fac782e9cb90943d4941d7))
  - Allow `configure_request` to return an error as well. ([`f5e14c3`](https://github.com/GitoxideLabs/gitoxide/commit/f5e14c3aead5776962c380852e93352364d637e8))
  - Remove unused field ([`8a0a5d6`](https://github.com/GitoxideLabs/gitoxide/commit/8a0a5d6262cc51874fa1d35e40b901333945117c))
  - Configure Request instead of ClientBuilder ([`0885e6e`](https://github.com/GitoxideLabs/gitoxide/commit/0885e6e5882a133a55d43fc453056564752028ad))
  - Resolve issues with configure function ([`9124583`](https://github.com/GitoxideLabs/gitoxide/commit/9124583ebaa650e0344598b277a5b529827776c7))
  - Sketch out configuring a reqwest client builder ([`74573df`](https://github.com/GitoxideLabs/gitoxide/commit/74573dfa0c40e4ad3515e680e5699aa760cac38d))
  - Merge branch 'main' into gix-clone ([`de4fe06`](https://github.com/GitoxideLabs/gitoxide/commit/de4fe06202906ea5c62e667826b42cf7b57b1ff0))
  - Allow `client::connect()` to function with `http-client-reqwest` enabled. ([`375051f`](https://github.com/GitoxideLabs/gitoxide/commit/375051fa97d79f95fa7179b536e616c4aefd88e2))
  - Refactor ([`d3c6ae1`](https://github.com/GitoxideLabs/gitoxide/commit/d3c6ae1fa9e1d6a57f32b5831411707fc4cf962e))
  - Fix formatting ([`a962eb5`](https://github.com/GitoxideLabs/gitoxide/commit/a962eb5c263de3730b464a0e89615a04caac11e4))
  - Fix "http not compiled in" w/ http-client-reqwest ([`dff418d`](https://github.com/GitoxideLabs/gitoxide/commit/dff418dcf2a970929a61c5eea9b4712437582fbc))
  - Release git-hash v0.9.11, git-features v0.23.0, git-actor v0.13.0, git-attributes v0.5.0, git-object v0.22.0, git-ref v0.17.0, git-sec v0.4.1, git-config v0.9.0, git-url v0.10.0, git-credentials v0.6.0, git-diff v0.20.0, git-discover v0.6.0, git-traverse v0.18.0, git-index v0.6.0, git-mailmap v0.5.0, git-pack v0.24.0, git-odb v0.34.0, git-packetline v0.13.1, git-transport v0.21.0, git-protocol v0.21.0, git-revision v0.6.0, git-refspec v0.3.0, git-worktree v0.6.0, git-repository v0.25.0, safety bump 24 crates ([`104d922`](https://github.com/GitoxideLabs/gitoxide/commit/104d922add61ab21c534c24ce8ed37cddf3e275a))
  - Prepare changelogs for release ([`d232567`](https://github.com/GitoxideLabs/gitoxide/commit/d23256701a95284857dc8d1cb37c7c94cada973c))
  - Merge branch 'fix-smart-release' ([`aa80b60`](https://github.com/GitoxideLabs/gitoxide/commit/aa80b606e5570f327660cca42ea81581a6e9d5e3))
  - Make fmt ([`7b9c065`](https://github.com/GitoxideLabs/gitoxide/commit/7b9c06547b75929e3e5bf4240f43c7e9bc7d54e0))
  - `reqwest` as blocking HTTP backend via `http-client-reqwest` feature toggle. ([`8e17534`](https://github.com/GitoxideLabs/gitoxide/commit/8e17534b0efa7418eabdc36f89bab9f9db7b2c38))
  - Re-enable last remaining test for reqwest ([`9ef6a54`](https://github.com/GitoxideLabs/gitoxide/commit/9ef6a546cac78d335bbe60853046bb23becab623))
  - Merge branch 'main' into new-http-impl ([`702a161`](https://github.com/GitoxideLabs/gitoxide/commit/702a161ef11fc959611bf44b70e9ffe04561c7ad))
  - And another previously hanging test works - content-length is critical ([`0b0ba03`](https://github.com/GitoxideLabs/gitoxide/commit/0b0ba03b42a2143787a2d81d287dcc9ca9adb078))
  - Clone_v1 now works in reqwest, because… ([`63d5a01`](https://github.com/GitoxideLabs/gitoxide/commit/63d5a0192ed79f99756930cc9bc9f163119b7a00))
  - Make fmt ([`53acf25`](https://github.com/GitoxideLabs/gitoxide/commit/53acf2565743eff7cead7a42011107b2fc8d7e0e))
  - Merge branch 'fetch-pack' ([`f47c891`](https://github.com/GitoxideLabs/gitoxide/commit/f47c89129732bcb06fe76a4696fe38ab1151fb0c))
  - Merge branch 'fetch-pack' ([`3c49400`](https://github.com/GitoxideLabs/gitoxide/commit/3c49400809c7c2120f4ce704c19a0421545b5acd))
  - Merge branch 'main' into fetch-pack ([`93917cb`](https://github.com/GitoxideLabs/gitoxide/commit/93917cb6ecbb30daf3d20bb5a7c65e12211f084f))
  - Shutdown the stream of the mock server for good measure ([`4e415a8`](https://github.com/GitoxideLabs/gitoxide/commit/4e415a8414ad0ce2d79bfe29d63d46efa3833218))
  - Minor fix to test, but now it hangs. 3 hanging to go… ([`164f5d3`](https://github.com/GitoxideLabs/gitoxide/commit/164f5d3b0c31afe16ad453e5534284a8e6700c84))
  - One more test works - strangely enough this one doesn't hang. ([`c3150dd`](https://github.com/GitoxideLabs/gitoxide/commit/c3150dd05bdc158e24adb21d2e678e4008b07740))
  - Adjust test expectations to pass one part, but now it hangs like clone_v1 ([`4b731ad`](https://github.com/GitoxideLabs/gitoxide/commit/4b731adf523c00c8d3fd8dcbecd3b4df9efccbe8))
  - Refactor ([`569c6f2`](https://github.com/GitoxideLabs/gitoxide/commit/569c6f2cbb0e4c12c1547accae7b3160c80a0caf))
  - Send error on non-success status codes ([`7ccd4ff`](https://github.com/GitoxideLabs/gitoxide/commit/7ccd4ffb32d5686d926640ab483381eceb2211de))
  - Disable all tests failing under reqwest (except for 1); minor fixes to get it to work ([`ee4eb69`](https://github.com/GitoxideLabs/gitoxide/commit/ee4eb6991ba95983627b14332ccd5e1fd7b43e07))
  - Properly integrate reqwest to allow testing (even though none of them works yet) ([`250114a`](https://github.com/GitoxideLabs/gitoxide/commit/250114a856cc9bfeb6f91055a13ca08b6d4b91a7))
  - Revise drop of header writer to prevent remote hang ([`2981c4d`](https://github.com/GitoxideLabs/gitoxide/commit/2981c4d36126f837d15fa6f3cac505a0d7fbb0a6))
  - Revise error handling; better docs to explain the 'protocol' ([`fd9634d`](https://github.com/GitoxideLabs/gitoxide/commit/fd9634d833536e211d89148f4afc1dca49a385dc))
  - In theory, that's what's needed for reqwest to work in blocking mode… ([`ce62f5d`](https://github.com/GitoxideLabs/gitoxide/commit/ce62f5ddcbb454056ec39458e83aa4fb7774c169))
  - Even more safety when dealing with the remote's error state ([`b63d69b`](https://github.com/GitoxideLabs/gitoxide/commit/b63d69bdeb8006c0da34bd4f1be8999744b669ad))
  - Rethink error handling during request creation, completing it ([`1fb0545`](https://github.com/GitoxideLabs/gitoxide/commit/1fb05451785d2b30124937d3ad53b1e05fbee419))
  - Frame for filling in the reqwest implementation ([`943fd15`](https://github.com/GitoxideLabs/gitoxide/commit/943fd153a2daca25c0e716388c528a83ad43be95))
  - Add 'http-client-reqwest' feature toggle ([`2c9b63c`](https://github.com/GitoxideLabs/gitoxide/commit/2c9b63cfcc92d4815ddec53d885b6985739f627e))
  - Compare 'Content-Type' header case-insensitively, as required by the http spec. ([`237682a`](https://github.com/GitoxideLabs/gitoxide/commit/237682a529dc54e33e4738f34915d872aeb89514))
  - Merge branch 'paulyoung/git-transport-http-client' ([`c845c16`](https://github.com/GitoxideLabs/gitoxide/commit/c845c162100ad88f3f7fbc69a5badf80d76d86da))
  - Add `client::http::Transport::new_http()` constructor. ([`0fd57c6`](https://github.com/GitoxideLabs/gitoxide/commit/0fd57c6b491a3c8d0127bc1d1f0eb958437edff9))
  - Introduce http-client feature to decouple from curl ([`31aa2c9`](https://github.com/GitoxideLabs/gitoxide/commit/31aa2c92ae4d87071bdb436c0995883f53fb355d))
  - Make Content-Type header check case-insensitive ([`7aa8ab8`](https://github.com/GitoxideLabs/gitoxide/commit/7aa8ab8b889b278d5f1f49cff570574dfa3146ac))
  - Merge branch 'fix-git-features' ([`82fd251`](https://github.com/GitoxideLabs/gitoxide/commit/82fd251ac80d07bc9da8a4d36e517aa35580d188))
  - Merge branch 'diff' ([`25a7726`](https://github.com/GitoxideLabs/gitoxide/commit/25a7726377fbe400ea3c4927d04e9dec99802b7b))
  - Release git-command v0.1.0, git-prompt v0.1.0, git-url v0.9.0, git-credentials v0.5.0, git-diff v0.19.0, git-mailmap v0.4.0, git-chunk v0.3.2, git-pack v0.23.0, git-odb v0.33.0, git-packetline v0.13.0, git-transport v0.20.0, git-protocol v0.20.0, git-revision v0.5.0, git-refspec v0.2.0, git-repository v0.24.0, git-commitgraph v0.9.0, gitoxide-core v0.18.0, gitoxide v0.16.0 ([`f5c36d8`](https://github.com/GitoxideLabs/gitoxide/commit/f5c36d85755d1f0f503b77d9a565fad6aecf6728))
  - Release git-hash v0.9.10, git-features v0.22.5, git-date v0.2.0, git-actor v0.12.0, git-glob v0.4.0, git-path v0.5.0, git-quote v0.3.0, git-attributes v0.4.0, git-config-value v0.8.0, git-tempfile v2.0.5, git-validate v0.6.0, git-object v0.21.0, git-ref v0.16.0, git-sec v0.4.0, git-config v0.8.0, git-discover v0.5.0, git-traverse v0.17.0, git-index v0.5.0, git-worktree v0.5.0, git-testtools v0.9.0, git-command v0.1.0, git-prompt v0.1.0, git-url v0.9.0, git-credentials v0.5.0, git-diff v0.19.0, git-mailmap v0.4.0, git-chunk v0.3.2, git-pack v0.23.0, git-odb v0.33.0, git-packetline v0.13.0, git-transport v0.20.0, git-protocol v0.20.0, git-revision v0.5.0, git-refspec v0.2.0, git-repository v0.24.0, git-commitgraph v0.9.0, gitoxide-core v0.18.0, gitoxide v0.16.0, safety bump 28 crates ([`29a043b`](https://github.com/GitoxideLabs/gitoxide/commit/29a043be6808a3e9199a9b26bd076fe843afe4f4))
  - Merge branch 'filter-refs' ([`3773b92`](https://github.com/GitoxideLabs/gitoxide/commit/3773b92b8372c9a40a74d281149ca65b057a7da9))
  - Merge branch 'filter-refs' ([`fd14489`](https://github.com/GitoxideLabs/gitoxide/commit/fd14489f729172d615d0fa1e8dbd605e9eacf69d))
  - Release git-features v0.22.6 ([`c9eda72`](https://github.com/GitoxideLabs/gitoxide/commit/c9eda729d8f8bc266c7516c613d38acfb83a4743))
  - Make fmt ([`535e967`](https://github.com/GitoxideLabs/gitoxide/commit/535e967666c6da657ff1b7eff7c64ab27cafb182))
  - Merge branch 'filter-refs-by-spec' ([`5c05198`](https://github.com/GitoxideLabs/gitoxide/commit/5c051986bd89590a9287d85d84c713d83dfab83a))
  - Merge branch 'main' into filter-refs-by-spec ([`9aa1d3d`](https://github.com/GitoxideLabs/gitoxide/commit/9aa1d3dc46d4b1c76af257f573aff3aeef2d3fa8))
  - Release git-features v0.22.4, git-url v0.8.0, safety bump 4 crates ([`1d4600a`](https://github.com/GitoxideLabs/gitoxide/commit/1d4600ae51475c2e225f96c16c41e2c4a2b3f2aa))
  - Merge branch 'main' into index-from-tree ([`bc64b96`](https://github.com/GitoxideLabs/gitoxide/commit/bc64b96a2ec781c72d1d4daad38aa7fb8b74f99b))
  - Merge branch 'main' into filter-refs-by-spec ([`cef0b51`](https://github.com/GitoxideLabs/gitoxide/commit/cef0b51ade2a3301fa09ede7a425aa1fe3527e78))
  - Release git-object v0.20.3, git-ref v0.15.4, git-config v0.7.1, git-diff v0.18.0, git-traverse v0.16.3, git-pack v0.22.0, git-odb v0.32.0, git-url v0.7.3, git-transport v0.19.3, git-protocol v0.19.1, git-refspec v0.1.1, git-repository v0.23.0, safety bump 6 crates ([`85a3bed`](https://github.com/GitoxideLabs/gitoxide/commit/85a3bedd68d2e5f36592a2f691c977dc55298279))
  - Release git-features v0.22.3, git-revision v0.4.4 ([`c2660e2`](https://github.com/GitoxideLabs/gitoxide/commit/c2660e2503323531ba02519eaa51124ee22fec51))
  - Merge branch 'main' into filter-refs-by-spec ([`cfa1440`](https://github.com/GitoxideLabs/gitoxide/commit/cfa144031dbcac2707ab0cec012bc35e78f9c475))
  - Release git-date v0.0.5, git-hash v0.9.8, git-features v0.22.2, git-actor v0.11.3, git-glob v0.3.2, git-quote v0.2.1, git-attributes v0.3.2, git-tempfile v2.0.4, git-lock v2.1.1, git-validate v0.5.5, git-object v0.20.2, git-ref v0.15.2, git-sec v0.3.1, git-config v0.7.0, git-credentials v0.4.0, git-diff v0.17.2, git-discover v0.4.1, git-bitmap v0.1.2, git-index v0.4.2, git-mailmap v0.3.2, git-chunk v0.3.1, git-traverse v0.16.2, git-pack v0.21.2, git-odb v0.31.2, git-packetline v0.12.7, git-url v0.7.2, git-transport v0.19.2, git-protocol v0.19.0, git-revision v0.4.2, git-refspec v0.1.0, git-worktree v0.4.2, git-repository v0.22.0, safety bump 4 crates ([`4974eca`](https://github.com/GitoxideLabs/gitoxide/commit/4974eca96d525d1ee4f8cad79bb713af7a18bf9d))
  - Merge branch 'remote-ls-refs' ([`39d585d`](https://github.com/GitoxideLabs/gitoxide/commit/39d585d9f9ac6f3ecf51359c8e37f0a50e21ed45))
  - Merge branch 'main' into remote-ls-refs ([`e2ee3de`](https://github.com/GitoxideLabs/gitoxide/commit/e2ee3ded97e5c449933712883535b30d151c7c78))
  - Merge branch 'docsrs-show-features' ([`31c2351`](https://github.com/GitoxideLabs/gitoxide/commit/31c235140cad212d16a56195763fbddd971d87ce))
  - Use docsrs feature in code to show what is feature-gated automatically on docs.rs ([`b1c40b0`](https://github.com/GitoxideLabs/gitoxide/commit/b1c40b0364ef092cd52d03b34f491b254816b18d))
  - Uniformize deny attributes ([`f7f136d`](https://github.com/GitoxideLabs/gitoxide/commit/f7f136dbe4f86e7dee1d54835c420ec07c96cd78))
  - Pass --cfg docsrs when compiling for https://docs.rs ([`5176771`](https://github.com/GitoxideLabs/gitoxide/commit/517677147f1c17304c62cf97a1dd09f232ebf5db))
  - Remove default link to cargo doc everywhere ([`533e887`](https://github.com/GitoxideLabs/gitoxide/commit/533e887e80c5f7ede8392884562e1c5ba56fb9a8))
  - Merge branch 'main' into remote-ls-refs ([`bd5f3e8`](https://github.com/GitoxideLabs/gitoxide/commit/bd5f3e8db7e0bb4abfb7b0f79f585ab82c3a14ab))
  - Release git-date v0.0.3, git-actor v0.11.1, git-attributes v0.3.1, git-tempfile v2.0.3, git-object v0.20.1, git-ref v0.15.1, git-config v0.6.1, git-diff v0.17.1, git-discover v0.4.0, git-bitmap v0.1.1, git-index v0.4.1, git-mailmap v0.3.1, git-traverse v0.16.1, git-pack v0.21.1, git-odb v0.31.1, git-packetline v0.12.6, git-url v0.7.1, git-transport v0.19.1, git-protocol v0.18.1, git-revision v0.4.0, git-worktree v0.4.1, git-repository v0.21.0, safety bump 5 crates ([`c96473d`](https://github.com/GitoxideLabs/gitoxide/commit/c96473dce21c3464aacbc0a62d520c1a33172611))
  - Prepare changelogs prior to reelase ([`c06ae1c`](https://github.com/GitoxideLabs/gitoxide/commit/c06ae1c606b6af9c2a12021103d99c2810750d60))
  - Release git-hash v0.9.7, git-features v0.22.1 ([`232784a`](https://github.com/GitoxideLabs/gitoxide/commit/232784a59ded3e8016e4257c7e146ad385cdd64a))
  - Merge pull request #2 from SidneyDouw/main ([`ce885ad`](https://github.com/GitoxideLabs/gitoxide/commit/ce885ad4c3324c09c83751c32e014f246c748766))
  - Merge branch 'Byron:main' into main ([`9b9ea02`](https://github.com/GitoxideLabs/gitoxide/commit/9b9ea0275f8ff5862f24cf5a4ca53bb1cd610709))
  - Merge branch 'main' into rev-parse-delegate ([`6da8250`](https://github.com/GitoxideLabs/gitoxide/commit/6da82507588d3bc849217c11d9a1d398b67f2ed6))
  - Merge branch 'main' into pathspec ([`7b61506`](https://github.com/GitoxideLabs/gitoxide/commit/7b615060712565f515515e35a3e8346278ad770c))
  - Merge branch 'kianmeng-fix-typos' ([`4e7b343`](https://github.com/GitoxideLabs/gitoxide/commit/4e7b34349c0a01ad8686bbb4eb987e9338259d9c))
  - Fix typos ([`e9fcb70`](https://github.com/GitoxideLabs/gitoxide/commit/e9fcb70e429edb2974afa3f58d181f3ef14c3da3))
  - Release git-config v0.6.0, git-credentials v0.3.0, git-diff v0.17.0, git-discover v0.3.0, git-index v0.4.0, git-mailmap v0.3.0, git-traverse v0.16.0, git-pack v0.21.0, git-odb v0.31.0, git-url v0.7.0, git-transport v0.19.0, git-protocol v0.18.0, git-revision v0.3.0, git-worktree v0.4.0, git-repository v0.20.0, git-commitgraph v0.8.0, gitoxide-core v0.15.0, gitoxide v0.13.0 ([`aa639d8`](https://github.com/GitoxideLabs/gitoxide/commit/aa639d8c43f3098cc4a5b50614c5ae94a8156928))
  - Release git-hash v0.9.6, git-features v0.22.0, git-date v0.0.2, git-actor v0.11.0, git-glob v0.3.1, git-path v0.4.0, git-attributes v0.3.0, git-tempfile v2.0.2, git-object v0.20.0, git-ref v0.15.0, git-sec v0.3.0, git-config v0.6.0, git-credentials v0.3.0, git-diff v0.17.0, git-discover v0.3.0, git-index v0.4.0, git-mailmap v0.3.0, git-traverse v0.16.0, git-pack v0.21.0, git-odb v0.31.0, git-url v0.7.0, git-transport v0.19.0, git-protocol v0.18.0, git-revision v0.3.0, git-worktree v0.4.0, git-repository v0.20.0, git-commitgraph v0.8.0, gitoxide-core v0.15.0, gitoxide v0.13.0, safety bump 22 crates ([`4737b1e`](https://github.com/GitoxideLabs/gitoxide/commit/4737b1eea1d4c9a8d5a69fb63ecac5aa5d378ae5))
  - Prepare changelog prior to release ([`3c50625`](https://github.com/GitoxideLabs/gitoxide/commit/3c50625fa51350ec885b0f38ec9e92f9444df0f9))
  - Merge pull request #1 from Byron/main ([`085e76b`](https://github.com/GitoxideLabs/gitoxide/commit/085e76b121291ed9bd324139105d2bd4117bedf8))
  - Merge branch 'main' into pathspec ([`89ea12b`](https://github.com/GitoxideLabs/gitoxide/commit/89ea12b558bcc056b892193ee8fb44b8664b5da4))
  - Merge branch 'main' into cont_include_if ([`daa71c3`](https://github.com/GitoxideLabs/gitoxide/commit/daa71c3b753c6d76a3d652c29237906b3e28728f))
  - Thanks clippy ([`e1003d5`](https://github.com/GitoxideLabs/gitoxide/commit/e1003d5fdee5d4439c0cf0286c67dec9b5e34f53))
  - Merge branch 'main' into cont_include_if ([`41ea8ba`](https://github.com/GitoxideLabs/gitoxide/commit/41ea8ba78e74f5c988148367386a1f4f304cb951))
  - Release git-path v0.3.0, safety bump 14 crates ([`400c9be`](https://github.com/GitoxideLabs/gitoxide/commit/400c9bec49e4ec5351dc9357b246e7677a63ea35))
  - Release git-date v0.0.1, git-hash v0.9.5, git-features v0.21.1, git-actor v0.10.1, git-path v0.2.0, git-attributes v0.2.0, git-ref v0.14.0, git-sec v0.2.0, git-config v0.5.0, git-credentials v0.2.0, git-discover v0.2.0, git-pack v0.20.0, git-odb v0.30.0, git-url v0.6.0, git-transport v0.18.0, git-protocol v0.17.0, git-revision v0.2.1, git-worktree v0.3.0, git-repository v0.19.0, safety bump 13 crates ([`a417177`](https://github.com/GitoxideLabs/gitoxide/commit/a41717712578f590f04a33d27adaa63171f25267))
  - Update changelogs prior to release ([`bb424f5`](https://github.com/GitoxideLabs/gitoxide/commit/bb424f51068b8a8e762696890a55ab48900ab980))
  - Merge branch 'main' into SidneyDouw-pathspec ([`a22b1d8`](https://github.com/GitoxideLabs/gitoxide/commit/a22b1d88a21311d44509018729c3ef1936cf052a))
  - Merge branch 'main' into git_includeif ([`598c853`](https://github.com/GitoxideLabs/gitoxide/commit/598c853087fcf8f77299aa5b9803bcec705c0cd0))
  - Release git-ref v0.13.0, git-discover v0.1.0, git-index v0.3.0, git-mailmap v0.2.0, git-traverse v0.15.0, git-pack v0.19.0, git-odb v0.29.0, git-packetline v0.12.5, git-url v0.5.0, git-transport v0.17.0, git-protocol v0.16.0, git-revision v0.2.0, git-worktree v0.2.0, git-repository v0.17.0 ([`349c590`](https://github.com/GitoxideLabs/gitoxide/commit/349c5904b0dac350838a896759d51576b66880a7))
  - Release git-hash v0.9.4, git-features v0.21.0, git-actor v0.10.0, git-glob v0.3.0, git-path v0.1.1, git-attributes v0.1.0, git-sec v0.1.0, git-config v0.3.0, git-credentials v0.1.0, git-validate v0.5.4, git-object v0.19.0, git-diff v0.16.0, git-lock v2.1.0, git-ref v0.13.0, git-discover v0.1.0, git-index v0.3.0, git-mailmap v0.2.0, git-traverse v0.15.0, git-pack v0.19.0, git-odb v0.29.0, git-packetline v0.12.5, git-url v0.5.0, git-transport v0.17.0, git-protocol v0.16.0, git-revision v0.2.0, git-worktree v0.2.0, git-repository v0.17.0, safety bump 20 crates ([`654cf39`](https://github.com/GitoxideLabs/gitoxide/commit/654cf39c92d5aa4c8d542a6cadf13d4acef6a78e))
  - Merge branch 'main' into git_includeif ([`05eb340`](https://github.com/GitoxideLabs/gitoxide/commit/05eb34023933918c51c03cf2afd774db89cc5a33))
  - Merge branch 'main' into msrv-for-windows ([`7cb1972`](https://github.com/GitoxideLabs/gitoxide/commit/7cb19729133325bdfacedf44cdc0500cbcf36684))
  - Make fmt ([`251b6df`](https://github.com/GitoxideLabs/gitoxide/commit/251b6df5dbdda24b7bdc452085f808f3acef69d8))
  - Merge branch 'main' into repo-status ([`9679d6b`](https://github.com/GitoxideLabs/gitoxide/commit/9679d6b0e68c28438e22cb65c554d0b31dfaf159))
  - Merge branch 'git-sec' ([`cd723b5`](https://github.com/GitoxideLabs/gitoxide/commit/cd723b5ae11148e7e9fd07daf28bc04455d5c46f))
  - Release git-diff v0.14.0, git-bitmap v0.1.0, git-index v0.2.0, git-tempfile v2.0.1, git-lock v2.0.0, git-mailmap v0.1.0, git-traverse v0.13.0, git-pack v0.17.0, git-quote v0.2.0, git-odb v0.27.0, git-packetline v0.12.4, git-url v0.4.0, git-transport v0.16.0, git-protocol v0.15.0, git-ref v0.12.0, git-worktree v0.1.0, git-repository v0.15.0, cargo-smart-release v0.9.0, safety bump 5 crates ([`e58dc30`](https://github.com/GitoxideLabs/gitoxide/commit/e58dc3084cf17a9f618ae3a6554a7323e44428bf))
  - Release git-hash v0.9.3, git-features v0.20.0, git-config v0.2.0, safety bump 12 crates ([`f0cbb24`](https://github.com/GitoxideLabs/gitoxide/commit/f0cbb24b2e3d8f028be0e773f9da530da2656257))
  - Upgrade document-features ([`c35e62e`](https://github.com/GitoxideLabs/gitoxide/commit/c35e62e0da9ac1f7dcb863f5f9c69108c728d32e))
  - Release git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`42ebb53`](https://github.com/GitoxideLabs/gitoxide/commit/42ebb536cd6086f096b8422291776c9720fa0948))
  - Release git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`1b76119`](https://github.com/GitoxideLabs/gitoxide/commit/1b76119259b8168aeb99cbbec233f7ddaa2d7d2c))
  - Release git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`8f57c29`](https://github.com/GitoxideLabs/gitoxide/commit/8f57c297d7d6ed68cf51415ea7ede4bf9263326e))
  - Release git-features v0.19.1, git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`d78aab7`](https://github.com/GitoxideLabs/gitoxide/commit/d78aab7b9c4b431d437ac70a0ef96263acb64e46))
  - Release git-hash v0.9.1, git-features v0.19.1, git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0, safety bump 4 crates ([`373cbc8`](https://github.com/GitoxideLabs/gitoxide/commit/373cbc877f7ad60dac682e57c52a7b90f108ebe3))
  - Prepare changelogs for release ([`674ec73`](https://github.com/GitoxideLabs/gitoxide/commit/674ec73b0816baa2c63b4ef1b40b7a41849c5e95))
  - Prepar changelogs for cargo-smart-release release ([`8900d69`](https://github.com/GitoxideLabs/gitoxide/commit/8900d699226eb0995be70d66249827ce348261df))
  - Release git-bitmap v0.0.1, git-hash v0.9.0, git-features v0.19.0, git-index v0.1.0, safety bump 9 crates ([`4624725`](https://github.com/GitoxideLabs/gitoxide/commit/4624725f54a34dd6b35d3632fb3516965922f60a))
  - Merge branch 'sync-db-draft' ([`7d2e20c`](https://github.com/GitoxideLabs/gitoxide/commit/7d2e20c6fedc2c7e71a307d8d072412fa847a4aa))
  - Thanks clippy ([`4ca9e07`](https://github.com/GitoxideLabs/gitoxide/commit/4ca9e07c7ac062d48d64ad7b516274e32dbc51c6))
  - Release git-actor v0.7.0, git-config v0.1.9, git-object v0.16.0, git-diff v0.12.0, git-traverse v0.11.0, git-pack v0.15.0, git-odb v0.25.0, git-packetline v0.12.2, git-transport v0.14.0, git-protocol v0.13.0, git-ref v0.10.0, git-repository v0.13.0, cargo-smart-release v0.7.0 ([`d3f9227`](https://github.com/GitoxideLabs/gitoxide/commit/d3f922781a81e8fbb81aa47afdbe9afeb06d666b))
  - Release git-features v0.18.0, git-actor v0.7.0, git-config v0.1.9, git-object v0.16.0, git-diff v0.12.0, git-traverse v0.11.0, git-pack v0.15.0, git-odb v0.25.0, git-packetline v0.12.2, git-transport v0.14.0, git-protocol v0.13.0, git-ref v0.10.0, git-repository v0.13.0, cargo-smart-release v0.7.0, safety bump 12 crates ([`acd3737`](https://github.com/GitoxideLabs/gitoxide/commit/acd37371dcd92ebac3d1f039224d02f2b4e9fa0b))
  - Adjust changelogs prior to release ([`ec38950`](https://github.com/GitoxideLabs/gitoxide/commit/ec3895005d141abe79764eaff7c0f04153e38d73))
  - Release git-config v0.1.8, git-object v0.15.1, git-diff v0.11.1, git-traverse v0.10.1, git-pack v0.14.0, git-odb v0.24.0, git-packetline v0.12.1, git-transport v0.13.1, git-protocol v0.12.1, git-ref v0.9.1, git-repository v0.12.0, cargo-smart-release v0.6.0 ([`f606fa9`](https://github.com/GitoxideLabs/gitoxide/commit/f606fa9a0ca338534252df8921cd5e9d3875bf94))
  - Better changelog descriptions. ([`f69b2d6`](https://github.com/GitoxideLabs/gitoxide/commit/f69b2d627099639bc144fd94fde678d84a10d6f7))
  - Adjusting changelogs prior to release of git-config v0.1.8, git-object v0.15.1, git-diff v0.11.1, git-traverse v0.10.1, git-pack v0.14.0, git-odb v0.24.0, git-packetline v0.12.1, git-transport v0.13.1, git-protocol v0.12.1, git-ref v0.9.1, git-repository v0.12.0, cargo-smart-release v0.6.0, safety bump 5 crates ([`39b40c8`](https://github.com/GitoxideLabs/gitoxide/commit/39b40c8c3691029cc146b893fa0d8d25d56d0819))
  - Fix false positive clippy warning. ([`9b8363b`](https://github.com/GitoxideLabs/gitoxide/commit/9b8363bbf559223a424c2544610b4520bbd37aeb))
  - Release git-hash v0.8.0, git-features v0.17.0, git-actor v0.6.0, git-object v0.15.0, git-diff v0.11.0, git-traverse v0.10.0, git-pack v0.13.0, git-odb v0.23.0, git-packetline v0.12.0, git-transport v0.13.0, git-protocol v0.12.0, git-ref v0.9.0, git-repository v0.11.0, git-commitgraph v0.6.0, gitoxide-core v0.12.0, gitoxide v0.10.0, cargo-smart-release v0.5.0, safety bump 16 crates ([`0e02953`](https://github.com/GitoxideLabs/gitoxide/commit/0e029537a7f6242d02ccf7e63d8d92f5246e6c5e))
  - Release git-hash v0.7.0, git-features v0.16.5, git-actor v0.5.3, git-config v0.1.7, git-validate v0.5.3, git-object v0.14.1, git-diff v0.10.0, git-tempfile v1.0.3, git-lock v1.0.1, git-traverse v0.9.0, git-pack v0.12.0, git-odb v0.22.0, git-packetline v0.11.0, git-url v0.3.4, git-transport v0.12.0, git-protocol v0.11.0, git-ref v0.8.0, git-repository v0.10.0, cargo-smart-release v0.4.0 ([`59ffbd9`](https://github.com/GitoxideLabs/gitoxide/commit/59ffbd9f15583c8248b7f48b3f55ec6faffe7cfe))
  - Adjusting changelogs prior to release of git-hash v0.7.0, git-features v0.16.5, git-actor v0.5.3, git-validate v0.5.3, git-object v0.14.1, git-diff v0.10.0, git-tempfile v1.0.3, git-lock v1.0.1, git-traverse v0.9.0, git-pack v0.12.0, git-odb v0.22.0, git-packetline v0.11.0, git-url v0.3.4, git-transport v0.12.0, git-protocol v0.11.0, git-ref v0.8.0, git-repository v0.10.0, cargo-smart-release v0.4.0, safety bump 3 crates ([`a474395`](https://github.com/GitoxideLabs/gitoxide/commit/a47439590e36b1cb8b516b6053fd5cbfc42efed7))
  - Update changelogs just for fun ([`21541b3`](https://github.com/GitoxideLabs/gitoxide/commit/21541b3301de1e053fc0e84373be60d2162fbaae))
  - Merge branch 'changelog-generation' ([`bf0106e`](https://github.com/GitoxideLabs/gitoxide/commit/bf0106ea21734d4e59d190b424c22743c22da966))
  - Merge branch 'main' into changelog-generation ([`c956f33`](https://github.com/GitoxideLabs/gitoxide/commit/c956f3351d766c748faf0460780e32ac8dfe8165))
  - Bump git-traverse v0.9.0, safety bump 8 crates ([`d39fabb`](https://github.com/GitoxideLabs/gitoxide/commit/d39fabb8757369aa19452a457f610fe21dc13a14))
  - Release git-transport v0.11.1 ([`0952976`](https://github.com/GitoxideLabs/gitoxide/commit/0952976eac1dac9b8f351ecc9867746b650377f9))
  - [various #184] configure docs.rs build features ([`cc50249`](https://github.com/GitoxideLabs/gitoxide/commit/cc502492c512293e93e95610ca80a71896076ded))
  - Bump git-transport v0.11.0 ([`1149f1b`](https://github.com/GitoxideLabs/gitoxide/commit/1149f1b716624f8f4fdaed20c803530aebc45599))
  - [transport #174] prepare for release ([`f8bc517`](https://github.com/GitoxideLabs/gitoxide/commit/f8bc51763e96d8d0a97d5f367c943441a98c8e95))
  - Bump git-packetline v0.10.0 ([`b09f391`](https://github.com/GitoxideLabs/gitoxide/commit/b09f3912e0addd7b4b0ef22bc3a24869d5011646))
  - [packetline #178] refactor ([`23438fd`](https://github.com/GitoxideLabs/gitoxide/commit/23438fd4a807376c1d4699732ea6c83c0bde574f))
  - [packetline #178] rename PacketLine to PacketLineRef… ([`d4c16a9`](https://github.com/GitoxideLabs/gitoxide/commit/d4c16a93946244177606b58cc702b81a16424ad4))
  - Release git-transport v0.10.1 ([`dc74d19`](https://github.com/GitoxideLabs/gitoxide/commit/dc74d1946b89fb42fa8644db31b1fe1a52a56f05))
  - Apply nightly rustfmt rules. ([`5e0edba`](https://github.com/GitoxideLabs/gitoxide/commit/5e0edbadb39673d4de640f112fa306349fb11814))
  - Release git-packetline v0.9.0 ([`7ffbd60`](https://github.com/GitoxideLabs/gitoxide/commit/7ffbd602c08605026b0bb97ab85216907badaf09))
  - Remove dev-dependency cycles by removing their version ([`c40faca`](https://github.com/GitoxideLabs/gitoxide/commit/c40faca41632cd2a226daf4ddf5293b65d1fdc82))
  - Release git-diff v0.8.0, git-odb v0.20.0, git-pack v0.8.0, git-traverse v0.7.0 ([`f123f69`](https://github.com/GitoxideLabs/gitoxide/commit/f123f69c7a4f9fd1c98bd2f60ebc953a6739fe04))
  - Release git-diff v0.7.0, git-odb v0.19.0, git-pack v0.7.0, git-traverse v0.6.0 ([`c67291f`](https://github.com/GitoxideLabs/gitoxide/commit/c67291ff9bcdff9a747d87241f6a71015607af05))
  - Bump transport version to 0.10 ([`f26a3d3`](https://github.com/GitoxideLabs/gitoxide/commit/f26a3d3a2745f3eb69d76e0cfd718a90cf74f003))
  - (cargo-release) version 0.8.0 ([`ad6d7f9`](https://github.com/GitoxideLabs/gitoxide/commit/ad6d7f9c2b4f8879d466e758fc9b51ece6879e96))
  - (cargo-release) version 0.6.0 ([`d704bca`](https://github.com/GitoxideLabs/gitoxide/commit/d704bca7de0a6591f35345c842d6418b36ecd206))
  - (cargo-release) version 0.7.0 ([`2ef3106`](https://github.com/GitoxideLabs/gitoxide/commit/2ef3106eb84981e2dabd84f81362b4e44f938ea6))
  - (cargo-release) version 0.5.0 ([`c2f94a5`](https://github.com/GitoxideLabs/gitoxide/commit/c2f94a51bce287be301090450cb00cde57e92f76))
  - (cargo-release) version 0.4.0 ([`d69d0ac`](https://github.com/GitoxideLabs/gitoxide/commit/d69d0ac21989243fdafa514fa41579fd51bc2558))
  - [transport] A much better name for 'is_stateful()` ([`f15f1e8`](https://github.com/GitoxideLabs/gitoxide/commit/f15f1e85fda76eef72c3754d625cf51e3c454eea))
  - (cargo-release) version 0.3.0 ([`0e9c73a`](https://github.com/GitoxideLabs/gitoxide/commit/0e9c73abd17e0dd21952275077ae53ad7e7aa1af))
  - (cargo-release) version 0.16.0 ([`1231dbd`](https://github.com/GitoxideLabs/gitoxide/commit/1231dbd16dacefb39adec8e067c312d313a82e3c))
  - Clippy on tests and thanks clippy ([`a77a71c`](https://github.com/GitoxideLabs/gitoxide/commit/a77a71cf02d328a2a964388928d6b2a235a0aa85))
  - Thanks clippy ([`e1964e4`](https://github.com/GitoxideLabs/gitoxide/commit/e1964e43979b3e32a5d4bfbe377a842d2c0b10ea))
  - Bump async-trait from 0.1.50 to 0.1.51 ([`ce0b81e`](https://github.com/GitoxideLabs/gitoxide/commit/ce0b81e8f5c652d389ff876844bc42bcfa687921))
  - [transport] more convenient check for available capabilities ([`e9ed952`](https://github.com/GitoxideLabs/gitoxide/commit/e9ed952d35fa9ffa142f941d75c385abec3997ef))
  - Bump futures-io from 0.3.15 to 0.3.16 ([`3c23820`](https://github.com/GitoxideLabs/gitoxide/commit/3c23820d3f0d3567f44215cdb0ad13ab675a201f))
  - Remove unnecessary pub(crate) exports ([`3d2456e`](https://github.com/GitoxideLabs/gitoxide/commit/3d2456e11709f0461b37c6df55ecc3861ca4cab5))
  - Bump thiserror from 1.0.25 to 1.0.26 ([`9682590`](https://github.com/GitoxideLabs/gitoxide/commit/9682590095dc3a502b0c84ccd206ca4797635092))
  - [transport] remove Transport::close()… ([`4268a9b`](https://github.com/GitoxideLabs/gitoxide/commit/4268a9bcf733413f7326be7af487a8fcdec1f71c))
  - [transport] implement Transport for &mut T: Transport as well ([`372fb81`](https://github.com/GitoxideLabs/gitoxide/commit/372fb8183aff19bd0f2d17ea74409b2ca3a08511))
  - [transport] tests for extra parameters ([`fffd926`](https://github.com/GitoxideLabs/gitoxide/commit/fffd926a3d5c6abfa732aa2305a4a05fdd06254d))
  - [protocol] extra_parameters are forwarded from delegate to handshake ([`03e3db3`](https://github.com/GitoxideLabs/gitoxide/commit/03e3db3809bd031d7d0c151ada2542214d7e32c0))
  - [transport] allow setting a custom URL in git::Connection ([`f7437e0`](https://github.com/GitoxideLabs/gitoxide/commit/f7437e041b2f3a8d51012972bd443d3c4b0a9252))
  - [transport] async transports support extra params ([`a0d6756`](https://github.com/GitoxideLabs/gitoxide/commit/a0d67569b5c947d8158177e308f0919df2f182a3))
  - [transport] extra_headers for http ([`6026dcc`](https://github.com/GitoxideLabs/gitoxide/commit/6026dcc07674ee9ea79503aab07491dd395e51a4))
  - [transport] extra-parameters for the http protocol ([`d30bcf1`](https://github.com/GitoxideLabs/gitoxide/commit/d30bcf18afda19d89b8cb020e193405bfd2d3787))
  - [transport] git::Connection handles extra-parameters ([`961b6a4`](https://github.com/GitoxideLabs/gitoxide/commit/961b6a40aaa003497abbd17fd53485c6cb2b2857))
  - [transport]  File implementation doesn't need to inherit git::Connection's… ([`951b1e2`](https://github.com/GitoxideLabs/gitoxide/commit/951b1e26a1dca054aa5af6a565fde3c733b43ffd))
  - [transport] unsupported protocol versions now abort the fetch operation ([`812aa3b`](https://github.com/GitoxideLabs/gitoxide/commit/812aa3bc02a823cb9277847db905e76a50ee7413))
  - [transport] flexible version of version support check doesn't actually work :D ([`2b220f0`](https://github.com/GitoxideLabs/gitoxide/commit/2b220f0758cb7a96a66b256552f13a020cdee3fc))
  - [transport] improve docs for `is_stateful()` ([`22f7e67`](https://github.com/GitoxideLabs/gitoxide/commit/22f7e6719d2e3931f8cd4bb4e94c23c1f9f84189))
  - Merge branch 'pubcap' ([`292f8ff`](https://github.com/GitoxideLabs/gitoxide/commit/292f8ff2851dff846eda1b80943de718f08e65be))
  - Add missing docs ([`a6cbbde`](https://github.com/GitoxideLabs/gitoxide/commit/a6cbbdeecbfe459556579a2d991bd546452c04c3))
  - Make capabilities parsing public ([`2f3725e`](https://github.com/GitoxideLabs/gitoxide/commit/2f3725efcaa439db4e10ade1b9fbeb1258fd93c1))
  - Thanks clippy ([`6200ed9`](https://github.com/GitoxideLabs/gitoxide/commit/6200ed9ac5609c74de4254ab663c19cfe3591402))
  - [async-client] unblock the async delegate in the cheapest possible way… ([`a3b5d75`](https://github.com/GitoxideLabs/gitoxide/commit/a3b5d75d387dc5d6c44f695f63df8803613637a2))
  - Revert "[async-client] Try to bring 'Send' back but…" ([`52eb953`](https://github.com/GitoxideLabs/gitoxide/commit/52eb953fcc44cce19604b1df6a600237b8c81392))
  - [async-client] Try to bring 'Send' back but… ([`3a06adb`](https://github.com/GitoxideLabs/gitoxide/commit/3a06adb41f6b2946f78044e4ab1385e6441fc40f))
  - Refactor ([`2a406d6`](https://github.com/GitoxideLabs/gitoxide/commit/2a406d62c02db24c39980f9ae636b87e2d707faf))
  - [async-client] frame for async connect ([`9ada080`](https://github.com/GitoxideLabs/gitoxide/commit/9ada0805fc5896f8ef1a31dc821b789b7f0438a6))
  - Prevent selecting mutually exclusive features ([`7f5da18`](https://github.com/GitoxideLabs/gitoxide/commit/7f5da18c39b84af788ea1366ccca2c8b9d09f755))
  - [git-transport] Fix http build ([`3469e99`](https://github.com/GitoxideLabs/gitoxide/commit/3469e99afeaf354db4020d5a363b05a031894096))
  - [git-protocol] fetch in sync and async… ([`4776039`](https://github.com/GitoxideLabs/gitoxide/commit/47760399bffd030c848e0ef6df52a4765d8fb566))
  - Bump maybe-async from 0.2.4 to 0.2.6 ([`d99a1a8`](https://github.com/GitoxideLabs/gitoxide/commit/d99a1a815809d22c7384c6ecb1275e39fb911d91))
  - Fix docs ([`bca7594`](https://github.com/GitoxideLabs/gitoxide/commit/bca7594713d623e0f0a4b82b658c26ee9a041eaa))
  - [git-protocol] fix build ([`4cce648`](https://github.com/GitoxideLabs/gitoxide/commit/4cce6487d6d514541afee1a9aa92043f186136d3))
  - [git-transport] refactor ([`d09153f`](https://github.com/GitoxideLabs/gitoxide/commit/d09153f34135609224929f77175f3e0ac04ea12e))
  - [git-transport] Properly implement Transport for Boxed types ([`47b10c9`](https://github.com/GitoxideLabs/gitoxide/commit/47b10c9b4ccba5a0928819c92eda472bbfda0c50))
  - [git-transport] refactor ([`3b0baee`](https://github.com/GitoxideLabs/gitoxide/commit/3b0baee6b856b510ea839a1e294e9a99aafaa3ac))
  - Refactor ([`2eefe17`](https://github.com/GitoxideLabs/gitoxide/commit/2eefe1712131a69298be02e94df8b6ba844afcd9))
  - Refactor ([`14c9093`](https://github.com/GitoxideLabs/gitoxide/commit/14c909341d243ca3dcc42d343aeee65d28045b65))
  - [git-protocol] async capabilities and arguments abstractions ([`aa3eacb`](https://github.com/GitoxideLabs/gitoxide/commit/aa3eacbd53665d6b76bd9706d801d1189a970261))
  - [git-transport] see how things can be moved to a different thread… ([`c271d32`](https://github.com/GitoxideLabs/gitoxide/commit/c271d323086486a9d1dbe004b33fdb7d9eec45ed))
  - [git-transport] partial transfer to thread doesn't work in test… ([`4a6dfd4`](https://github.com/GitoxideLabs/gitoxide/commit/4a6dfd40e465226d0f9c7eb02cfb721b55bbff41))
  - [git-transport] allow fetch processing to be offloading to another thread ([`a1302e0`](https://github.com/GitoxideLabs/gitoxide/commit/a1302e0ff549e96362c441d8eecec56f1ef4ca43))
  - Revert "[git-transport] async-executor (Local) hangs…" ([`ec8bcd0`](https://github.com/GitoxideLabs/gitoxide/commit/ec8bcd0f36b46ff319ad6d6da9ffcb80dd5b0429))
  - [git-transport] async-executor (Local) hangs… ([`68ac51b`](https://github.com/GitoxideLabs/gitoxide/commit/68ac51b384cae11f5dca103160bf3d519305364e))
  - Revert "[git-transport] attempt to mix 'blocking' but realize that now things need to be static." ([`e367753`](https://github.com/GitoxideLabs/gitoxide/commit/e3677537d7858a113008849ac8ace136f5d5c4d2))
  - [git-transport] attempt to mix 'blocking' but realize that now things need to be static. ([`3d296fa`](https://github.com/GitoxideLabs/gitoxide/commit/3d296fae08ce0d4c2625008ab1fdcd7ede8dac54))
  - [git-transport] V2 transport tests work on async ([`e04a1c9`](https://github.com/GitoxideLabs/gitoxide/commit/e04a1c98a1ee0ba58fa326c9a68bd36230e229da))
  - [git-transport] first V2 test ([`f9da975`](https://github.com/GitoxideLabs/gitoxide/commit/f9da975ca777d2345e8c2842771b16a17af79cd3))
  - [git-transport] adapt extension trait in blocking code to match async version ([`95eee30`](https://github.com/GitoxideLabs/gitoxide/commit/95eee30191aed9421f69dcd6e1587c0b5a1f2dd2))
  - [git-transport] extension trait working ([`28fbd28`](https://github.com/GitoxideLabs/gitoxide/commit/28fbd284d108d5db3f13c8cede5772e065e5f8fb))
  - [git-transport] a first step towards getting the extension trait to compile ([`b692979`](https://github.com/GitoxideLabs/gitoxide/commit/b6929792c3d2ef9a73eb049eb88b06c8c763d899))
  - [git-transport] no warnings when building without any choice of client ([`3dc568a`](https://github.com/GitoxideLabs/gitoxide/commit/3dc568a3a29dfea6ff311cf965ecce7f7eddbf63))
  - [git-transport] upgrade to futures-lite 1.12 with BufRead support ([`ee01c79`](https://github.com/GitoxideLabs/gitoxide/commit/ee01c79887a892e001787bbefa93f75d9c4f1cfc))
  - [git-transport] Show how to use blocking git-pack code in non-blocking transports ([`de2ba3c`](https://github.com/GitoxideLabs/gitoxide/commit/de2ba3c4919d454894911c54fd4bb0e0a4665723))
  - [git-transport] handshakeV1 tests run in async! ([`d1c0e35`](https://github.com/GitoxideLabs/gitoxide/commit/d1c0e35817d183982a5b1eb7e545bfe83edb141e))
  - [git-transport] And a chance to have V1 working in async ([`2bf93fc`](https://github.com/GitoxideLabs/gitoxide/commit/2bf93fc72b3f9dcb63f8b24c77c95d518072431f))
  - [git-transport] refactor ([`64bb8b3`](https://github.com/GitoxideLabs/gitoxide/commit/64bb8b3937fcf7f14034ccfb6a72a24bf05f0320))
  - [git-transport] improve error handling considerably… ([`7b7d314`](https://github.com/GitoxideLabs/gitoxide/commit/7b7d314851b8db230228c28fb38a5a6541ec865c))
  - [git-transport] Add remaninig git connection method… ([`73fcf38`](https://github.com/GitoxideLabs/gitoxide/commit/73fcf38f9c334813572a6aeb7691758a524cac07))
  - [git-transport] refactor ([`db83600`](https://github.com/GitoxideLabs/gitoxide/commit/db83600179b3f27770b989f5f8ae1dd459749354))
  - [git-transport] the first part of async transport for git connections ([`d94fbf8`](https://github.com/GitoxideLabs/gitoxide/commit/d94fbf83d3e57c54dead3fb849e63b1d37343cb2))
  - [git-transport] Split git connection into shared and blocking parts ([`0bfe693`](https://github.com/GitoxideLabs/gitoxide/commit/0bfe69385932698b99871717d823fe645e4eabb8))
  - [git-transport] refactor ([`2342e8a`](https://github.com/GitoxideLabs/gitoxide/commit/2342e8a6a4ceca12603cb5e2c350edc2d4e71580))
  - [git-transport] refactor ([`957403e`](https://github.com/GitoxideLabs/gitoxide/commit/957403e11e0f7b3c97aa1996b2e936bbdb7ee12c))
  - [git-transport] refactor ([`e580354`](https://github.com/GitoxideLabs/gitoxide/commit/e58035452be10328c3e5e1991bafbab3f71d3353))
  - [git-transport] re-enable `request()` method of main trait… ([`3adbade`](https://github.com/GitoxideLabs/gitoxide/commit/3adbade31afa163a499fc2946f5af5ef3f367387))
  - [git-transport] RequestWriter complete ([`a05fff3`](https://github.com/GitoxideLabs/gitoxide/commit/a05fff3b2d987a5750e11945306bfa3731ed5ca3))
  - [git-transport] refactor ([`03a3aed`](https://github.com/GitoxideLabs/gitoxide/commit/03a3aedf17a91465279800d8028cc7435326534a))
  - [git-transport] ARGH: PIN!!! ([`71379ac`](https://github.com/GitoxideLabs/gitoxide/commit/71379ac25c44bc744ed0e93d2b126d4959bc4469))
  - [git-transport] naive attempt to make Request async… ([`b819546`](https://github.com/GitoxideLabs/gitoxide/commit/b819546b0096a4abfbe5ada25a1ac661a084cfc9))
  - [git-transport] ExtendedBufRead for Async… ([`d4e56c8`](https://github.com/GitoxideLabs/gitoxide/commit/d4e56c8efd586b571445e0085ce518c5efb8f5e6))
  - [git-transport] First stab at ExtendedBufRead, but… ([`13f73d2`](https://github.com/GitoxideLabs/gitoxide/commit/13f73d2f9b65d5ea829185af669532c3797cf90b))
  - [git-transport] put request writer into general spot… ([`af07ebf`](https://github.com/GitoxideLabs/gitoxide/commit/af07ebf44fbb3386cd5176441fd707cc820b71d0))
  - [git-transport] refactor ([`5f98ac1`](https://github.com/GitoxideLabs/gitoxide/commit/5f98ac140f9f3260d3d5a784d1aa1e1ac8c37114))
  - [git-transport] fix docs ([`fbfc827`](https://github.com/GitoxideLabs/gitoxide/commit/fbfc8271431f7c19adbed5e095d7c2ee10dda5e5))
  - [git-transport] refactor ([`011ece0`](https://github.com/GitoxideLabs/gitoxide/commit/011ece04827d75aa6d93e9fcae449aaba4167f80))
  - [git-transport] the first async trait ([`2abac2a`](https://github.com/GitoxideLabs/gitoxide/commit/2abac2a2df8033c6d2578e5afb88bb34aab86988))
  - [git-transport] refactor ([`73df129`](https://github.com/GitoxideLabs/gitoxide/commit/73df12987a9255efc4724e1761f335a072d3bcaf))
  - [git-transport] the first async-only type ([`88109a5`](https://github.com/GitoxideLabs/gitoxide/commit/88109a54ad594df6d18cf6b66a9c89a76fc0cdf5))
  - [git-transport] all non-IO types are now shared ([`209c780`](https://github.com/GitoxideLabs/gitoxide/commit/209c780efff32d63ce7edc8b1f92fac0cd1a396d))
  - [git-transport] feature toggle for async-client; prepare for test ([`95e6801`](https://github.com/GitoxideLabs/gitoxide/commit/95e6801b121a0744908552090b855cb3dbe99e64))
  - [git-transport] refactor ([`592d9ac`](https://github.com/GitoxideLabs/gitoxide/commit/592d9ac03b0d26848435a43480c526a4a0e0efb8))
  - [git-transport] remove maybe_async from dependencies, add async-client feature ([`e57aad3`](https://github.com/GitoxideLabs/gitoxide/commit/e57aad3a19ec89fd0aa4d8670430434f0dc4c826))
  - (cargo-release) version 0.15.0 ([`d69d9fb`](https://github.com/GitoxideLabs/gitoxide/commit/d69d9fb0931f8257cef96ef14a89da9340ad9738))
  - [git-packetline] Use io::(Result|Error) everywhere ([`374f129`](https://github.com/GitoxideLabs/gitoxide/commit/374f129e0d1473db9a2107c408f655da032efe89))
  - [git-packetline] refactor ([`f038ca1`](https://github.com/GitoxideLabs/gitoxide/commit/f038ca1e1c6d99bfcedb0387abc4151b188750c6))
  - [git-packetline] document feature toggle ([`8b8a1aa`](https://github.com/GitoxideLabs/gitoxide/commit/8b8a1aafb04b2e305cf2674c15530b430dad4969))
  - [git-packetline] refactor ([`1328c5b`](https://github.com/GitoxideLabs/gitoxide/commit/1328c5b4001f380936beff73e1f822f14e41e98b))
  - (cargo-release) version 0.6.0 ([`ec5a54e`](https://github.com/GitoxideLabs/gitoxide/commit/ec5a54e9f3543afddc9f972f16135edc6ef6ff5b))
  - [git-packetline] refactor ([`e5769d1`](https://github.com/GitoxideLabs/gitoxide/commit/e5769d1e7668ae54c667d2593c0c22e7723710c0))
  - [git-packetline] refactor ([`fef3c9f`](https://github.com/GitoxideLabs/gitoxide/commit/fef3c9f0aed3f6a509a71e8ff20050c6ea660f56))
  - (cargo-release) version 0.9.0 ([`18f6d01`](https://github.com/GitoxideLabs/gitoxide/commit/18f6d011043203523f1d0dacf657704ed3f9cf89))
  - [git-transport] simplify parsing capabilities from lines ([`401af09`](https://github.com/GitoxideLabs/gitoxide/commit/401af0974742f10c8b9b3c9752e9d30205e96c16))
  - Refactor ([`8ce28e7`](https://github.com/GitoxideLabs/gitoxide/commit/8ce28e74545ded2909417df9091da866fb343710))
  - [git-transport] test capabilities in blocking and async mode ([`66eb2a5`](https://github.com/GitoxideLabs/gitoxide/commit/66eb2a5c803d3365c8d9522f24843a8b73dff76d))
  - Refactor ([`558b208`](https://github.com/GitoxideLabs/gitoxide/commit/558b208f5055ab0562d3704e4fb62693eaab94fe))
  - [git-transport] first round of getting capabilities into 'dual' mode… ([`3af353b`](https://github.com/GitoxideLabs/gitoxide/commit/3af353b8b3ed0ee608cbc96d1cd45a3165907a12))
  - [git-transport] remove default features to force being explicit everywhere ([`d1b39f8`](https://github.com/GitoxideLabs/gitoxide/commit/d1b39f8093c032a172237a584c9208479611a866))
  - [git-transport] A first async test, right now there is nothing to test though ([`9741ae1`](https://github.com/GitoxideLabs/gitoxide/commit/9741ae1ee0fcf65c144d87cd17d8fe547b288b12))
  - Tests follow crate structure closely (again) ([`8d6e46a`](https://github.com/GitoxideLabs/gitoxide/commit/8d6e46a84c41d7f04f2dbbb1a4602159b1a96c8b))
  - Make the blocking client the default… ([`9d62ca3`](https://github.com/GitoxideLabs/gitoxide/commit/9d62ca338927139708246ce0934f1cb317f14784))
  - Revert "Remove maybe-async for now" ([`ebd5701`](https://github.com/GitoxideLabs/gitoxide/commit/ebd57017f80d0c12f6fe9a8d236843323c638311))
  - Refactor ([`84d1509`](https://github.com/GitoxideLabs/gitoxide/commit/84d150952d9cd72a05d83419d4fc013c75d7b2dc))
  - Refactor ([`1412282`](https://github.com/GitoxideLabs/gitoxide/commit/141228219d33e8056489514f91221d803888edd8))
  - Refactor ([`f16d057`](https://github.com/GitoxideLabs/gitoxide/commit/f16d057054ad6fabc664bbcb00f75e5974f05db9))
  - Refactor ([`976da51`](https://github.com/GitoxideLabs/gitoxide/commit/976da51efc5720300dfd3093e377284d1c4ccf3c))
  - Refactor ([`7ac6a05`](https://github.com/GitoxideLabs/gitoxide/commit/7ac6a05442b0d7e97c886f8f57b8695a14761027))
  - Refactor ([`cd02749`](https://github.com/GitoxideLabs/gitoxide/commit/cd027498944abde8339c421b5527abb9c3495de3))
  - Remove maybe-async for now ([`97e96f4`](https://github.com/GitoxideLabs/gitoxide/commit/97e96f49ce9e4ac325faebe112cec9c11cdc715c))
  - Refactor ([`6e6f4ac`](https://github.com/GitoxideLabs/gitoxide/commit/6e6f4acf4b3c704989928347f10f1725e6a866bd))
  - Refactor git-transport test in preparation for async testing ([`42d5bf7`](https://github.com/GitoxideLabs/gitoxide/commit/42d5bf7f5e8f4d88d3f849febec0c6d2678e0d06))
  - (cargo-release) version 0.8.0 ([`411a05e`](https://github.com/GitoxideLabs/gitoxide/commit/411a05ead1546c76fe51f359fbcb961a1140535e))
  - (cargo-release) version 0.5.0 ([`8c4cc3f`](https://github.com/GitoxideLabs/gitoxide/commit/8c4cc3fb5922d1a761463bbbad65e59f91cce4cb))
  - [async-transport] Cargo.toml and traits to be more 'realistic' ([`9a617a5`](https://github.com/GitoxideLabs/gitoxide/commit/9a617a5e68f032dbaba9a902b558666992683701))
  - [async-transport] The very first step ([`b9e5559`](https://github.com/GitoxideLabs/gitoxide/commit/b9e5559afa776dc1a7eecc90cc219da5ff911d79))
  - (cargo-release) version 0.14.0 ([`a760f8c`](https://github.com/GitoxideLabs/gitoxide/commit/a760f8c013e13ba82daa1acf1a4a57e0818a008d))
  - (cargo-release) version 0.13.0 ([`ac2eddb`](https://github.com/GitoxideLabs/gitoxide/commit/ac2eddb06eb3d8a9a3dcdcd796eb54a7e45ab935))
  - (cargo-release) version 0.7.0 ([`334b7e1`](https://github.com/GitoxideLabs/gitoxide/commit/334b7e1b838b5201f2484be42dee3c4d2fd789d7))
  - (cargo-release) version 0.12.0 ([`3b71e7e`](https://github.com/GitoxideLabs/gitoxide/commit/3b71e7e8416e550b47e5aed2259c1181497ac9e8))
  - (cargo-release) version 0.6.0 ([`50fb6f2`](https://github.com/GitoxideLabs/gitoxide/commit/50fb6f25e9afa900ac1c3cfb88d7ca0d5a9a95f7))
  - (cargo-release) version 0.3.0 ([`d5c6643`](https://github.com/GitoxideLabs/gitoxide/commit/d5c6643a41d295eaf7aabb84eab435e42a11dd42))
  - Thanks clippy ([`749ceba`](https://github.com/GitoxideLabs/gitoxide/commit/749ceba246fb8a4cb8d48fa86184619fef500108))
  - Merge pull request #50 from Byron/edward-shen/odb-zlib-ng ([`acb90d7`](https://github.com/GitoxideLabs/gitoxide/commit/acb90d755fb02c37f8a5a431778abcbe143fb5e5))
  - [gix] Add optional zlib feature ([`f1f9665`](https://github.com/GitoxideLabs/gitoxide/commit/f1f96658a6cd6165ba9c9d7acb809fcaf2c46f9c))
  - (cargo-release) version 0.11.0 ([`1aa1f5e`](https://github.com/GitoxideLabs/gitoxide/commit/1aa1f5e84a07427d5d7f3231735fe9c1923f506f))
  - (cargo-release) version 0.2.0 ([`0c39373`](https://github.com/GitoxideLabs/gitoxide/commit/0c39373de5aba0acc4aaa330bf51b6abd4f50474))
  - Support for radicle urls ([`2c5b955`](https://github.com/GitoxideLabs/gitoxide/commit/2c5b955b07073c5ef0e7bbe3ab20f0047770440b))
  - (cargo-release) version 0.5.1 ([`0cf1d06`](https://github.com/GitoxideLabs/gitoxide/commit/0cf1d06f5e289b541a842af03b59229fec833ca7))
  - Silence so far unknown clippy lints ([`b5f2a4b`](https://github.com/GitoxideLabs/gitoxide/commit/b5f2a4b079665daa8b9e0228acc59d1eddd603b2))
  - Thanks clippy ([`343ab9a`](https://github.com/GitoxideLabs/gitoxide/commit/343ab9adb62da1dde495fc209c179137bbe59a10))
  - Complete git-transport docs ([`fa2dc9d`](https://github.com/GitoxideLabs/gitoxide/commit/fa2dc9d65100f0f3f97358746a37dc722bae12c3))
  - Documentation for capabilities in git-transport ([`5ec79fa`](https://github.com/GitoxideLabs/gitoxide/commit/5ec79faaa2568cee9333b4bb0c96e8f0ee5a2433))
  - More docs for git-transport ([`3a867e9`](https://github.com/GitoxideLabs/gitoxide/commit/3a867e945edad05dd65b75111628b99fa955c03f))
  - More git-transport docs ([`6cd69b9`](https://github.com/GitoxideLabs/gitoxide/commit/6cd69b9a6b79ba8f9297cf2bb6e36dd8f63845a2))
  - (cargo-release) version 0.5.0 ([`28df5e9`](https://github.com/GitoxideLabs/gitoxide/commit/28df5e9131aec3efb2b68db204662b92b232b33c))
  - Use git-hash in git-features ([`5b307e0`](https://github.com/GitoxideLabs/gitoxide/commit/5b307e076f6f5975592c8b177c122c91c1d809c6))
  - (cargo-release) version 0.4.0 ([`32aefc0`](https://github.com/GitoxideLabs/gitoxide/commit/32aefc051c7ad9d1a160f77db070df7fa4843dbc))
  - (cargo-release) version 0.4.0 ([`72eaece`](https://github.com/GitoxideLabs/gitoxide/commit/72eaeceed135e4cc5c943685f4c902d03597c4d2))
  - (cargo-release) version 0.9.0 ([`a89fdb9`](https://github.com/GitoxideLabs/gitoxide/commit/a89fdb98f64bb0ca070fa79a1f58f1232bb14090))
  - (cargo-release) version 0.3.0 ([`d19ee35`](https://github.com/GitoxideLabs/gitoxide/commit/d19ee35cc6683c63e0eabd717e4758075faeaa71))
  - (cargo-release) version 0.3.0 ([`eade7d1`](https://github.com/GitoxideLabs/gitoxide/commit/eade7d101e071153055b07d9c6ae3c1452493a21))
  - Thanks clippy ([`ba9b3c2`](https://github.com/GitoxideLabs/gitoxide/commit/ba9b3c2345887353e02fc081be80733f1c5e22d9))
  - Uograde everything else ([`0cd79d0`](https://github.com/GitoxideLabs/gitoxide/commit/0cd79d00bce3f042b5cc849cf48739e29f95fcb0))
  - (cargo-release) version 0.8.0 ([`47c00c2`](https://github.com/GitoxideLabs/gitoxide/commit/47c00c2228cf25c79e1fa3eb4229c7ab24de91e5))
  - Refactor ([`b3a8bb5`](https://github.com/GitoxideLabs/gitoxide/commit/b3a8bb5f7f0c6e80259922546928c2739c24f7b5))
  - Refactor ([`f9e8d29`](https://github.com/GitoxideLabs/gitoxide/commit/f9e8d2932c02c22bf57acd39fb0a9e6d521070bd))
  - Cargo clippy Rust 1.48 ([`475a68c`](https://github.com/GitoxideLabs/gitoxide/commit/475a68ce33b895de911939c51afa159df534f7b8))
  - (cargo-release) version 0.7.0 ([`7fa7bae`](https://github.com/GitoxideLabs/gitoxide/commit/7fa7baeb3e7d008a25e4d714eff908e2516c828b))
  - Remove dash in all repository links ([`98c1360`](https://github.com/GitoxideLabs/gitoxide/commit/98c1360ba4d2fb3443602b7da8775906224feb1d))
  - Merge from main. ([`b59bd5e`](https://github.com/GitoxideLabs/gitoxide/commit/b59bd5e0b0895c7d1d585816cec8be4dea78c278))
  - Refactor ([`ba1d883`](https://github.com/GitoxideLabs/gitoxide/commit/ba1d88364424eb60a0874a5726b62740dc348592))
  - (cargo-release) version 0.2.1 ([`ebf3419`](https://github.com/GitoxideLabs/gitoxide/commit/ebf341936b22e899de88293ef377b438353d1821))
  - (cargo-release) version 0.6.0 ([`9ef184e`](https://github.com/GitoxideLabs/gitoxide/commit/9ef184e35712f938fb4f9f6da7390a8777a9284e))
  - (cargo-release) version 0.2.0 ([`779e9d0`](https://github.com/GitoxideLabs/gitoxide/commit/779e9d0ad67c20fa9cec14359e87774ca2d74ee4))
  - (cargo-release) version 0.2.0 ([`da830de`](https://github.com/GitoxideLabs/gitoxide/commit/da830defc9cfa81ce159f6d908da828227760845))
  - (cargo-release) version 0.5.0 ([`82b7313`](https://github.com/GitoxideLabs/gitoxide/commit/82b73131b79ec3c42a712dad1c0766a72209d737))
  - Thanks clippy ([`e5d80b1`](https://github.com/GitoxideLabs/gitoxide/commit/e5d80b19b83dc03d49606b7ccba20ff0c39bc5d9))
  - [clone] make cloning the linux kernel work ([`e780526`](https://github.com/GitoxideLabs/gitoxide/commit/e78052649c734f16f4d154edcbf54f4cc4484f5e))
  - [clone] Assure we don't hang due to unprocessed headers when peeking lines! ([`d9ced27`](https://github.com/GitoxideLabs/gitoxide/commit/d9ced2711dba702d73b28f0e1b9399cd7eab5183))
  - [clone] none the wiser - it really looks like everything is alright… ([`3b8d613`](https://github.com/GitoxideLabs/gitoxide/commit/3b8d613c6de349defce9af06d56f73ac2c0d0d25))
  - [clone] reassure ourselves that ERR lines are handled, always ([`925370b`](https://github.com/GitoxideLabs/gitoxide/commit/925370b3f1d701d3376bdc80a4876e407b54c400))
  - [clone] Response parsing up to (optional) pack ([`24064c7`](https://github.com/GitoxideLabs/gitoxide/commit/24064c77f2969380fb92ea66109df86e84060324))
  - [clone] properly handle V2 response parsing ([`0d7d768`](https://github.com/GitoxideLabs/gitoxide/commit/0d7d768278234824e03c5e74dacaafca3ee65713))
  - [ref-ls] A way to abort on multiple delimiters; first tests work ([`8d44912`](https://github.com/GitoxideLabs/gitoxide/commit/8d44912e7215b85c6931b7b829bd73ac38584424))
  - Refactor ([`feec5be`](https://github.com/GitoxideLabs/gitoxide/commit/feec5be335a99a4c47ba98f93803863044575838))
  - [ref-ls] Allow multiple delimiters at the same time ([`cfae63a`](https://github.com/GitoxideLabs/gitoxide/commit/cfae63a5f7d2d99560dd857f7220980d70c4c4d8))
  - [ref-ls] It would be practical to simply have access to the line provider… ([`5fba787`](https://github.com/GitoxideLabs/gitoxide/commit/5fba78796d3bcc16f812dc3202d521ee057e86f9))
  - Thanks clippy ([`27f30df`](https://github.com/GitoxideLabs/gitoxide/commit/27f30df9a8046fe4e872837e36dd497096660282))
  - [ref-ls] don't leak the PacketLine error type in Transport interface ([`58ddd29`](https://github.com/GitoxideLabs/gitoxide/commit/58ddd2955a407efb6a46249810b916c6035eb5ff))
  - [ref-ls] support for line peeking in packet line readers ([`0c0c575`](https://github.com/GitoxideLabs/gitoxide/commit/0c0c57522972f2a49ed5261474114da062e6ab15))
  - [ref-ls] don't enforce V1 for local interactions ([`7b33336`](https://github.com/GitoxideLabs/gitoxide/commit/7b333369de1221f9bfbbe03a3a13e9a09bc1c907))
  - [ref-ls] don't do anything on drop ([`9f18d9b`](https://github.com/GitoxideLabs/gitoxide/commit/9f18d9b9062d61d6da6e2bb7564fe5edbb1528c4))
  - [ref-ls] Transport layer knows whether it's stateful or not ([`22c3640`](https://github.com/GitoxideLabs/gitoxide/commit/22c3640b70bb6925d72794eeaeda48b0687f2047))
  - [ref-ls] Always send a flush before closing the connection ([`918f19f`](https://github.com/GitoxideLabs/gitoxide/commit/918f19f0c2dc202ed2014e30b7247e63a0f6a51e))
  - [ref-ls] git protocol now supports user expansion… ([`d88e9da`](https://github.com/GitoxideLabs/gitoxide/commit/d88e9da15068aede3a587cbc857702fcfbdc6c6e))
  - Refactor ([`e07fbd6`](https://github.com/GitoxideLabs/gitoxide/commit/e07fbd63db297cd9f70f8b86b1f1f56b15e270a8))
  - Refactor ([`7b5ce69`](https://github.com/GitoxideLabs/gitoxide/commit/7b5ce695a05630c20ab461c63ff1f9b5fc662958))
  - [ref-ls] allow ssh to work with tildes in paths ([`301ae81`](https://github.com/GitoxideLabs/gitoxide/commit/301ae81d1062fb002b080e8cdbb0bec134dd4de6))
  - [ref-ls] first stab at leaving path resolution to upload pack ([`51dad09`](https://github.com/GitoxideLabs/gitoxide/commit/51dad09221c118884db7e52d1337eb2ab476e744))
  - [ref-ls] verify also ssh works ([`1ef39ae`](https://github.com/GitoxideLabs/gitoxide/commit/1ef39aed71a684157363e27d0ae092a616782d41))
  - [ref-ls] tune request to actually work in all cases, particularly for github ([`6bab2f3`](https://github.com/GitoxideLabs/gitoxide/commit/6bab2f343347dca45288a9f17f1b05fc62611080))
  - [ref-ls] Make credentials helper truly work ([`7f3c3a7`](https://github.com/GitoxideLabs/gitoxide/commit/7f3c3a71db7eeba1d37481ba1b522d5ded654237))
  - [ref-ls] Finally fix http content encoding (and fixtures to go with it) ([`49b7ad9`](https://github.com/GitoxideLabs/gitoxide/commit/49b7ad97075474ced5232345c7afac9d657c72b4))
  - [ref-ls] This actually makes things work in real-life ([`24ebc59`](https://github.com/GitoxideLabs/gitoxide/commit/24ebc59d669dd22c68efa76eb3bcd66b6b59a3dd))
  - [ref-ls] provide blanket impl at least to be less specific ([`0223e7f`](https://github.com/GitoxideLabs/gitoxide/commit/0223e7f4bf3eb5b3d3f3f430d82ce3386a6a566e))
  - [ref-ls] Make things compile ([`b6506a4`](https://github.com/GitoxideLabs/gitoxide/commit/b6506a46ef59d8e25b245fa8caac5b4de4fdaa3d))
  - Refactor ([`b38290e`](https://github.com/GitoxideLabs/gitoxide/commit/b38290e4a8fcabd758f26a15407710ab2abcdc07))
  - Refactor ([`202383a`](https://github.com/GitoxideLabs/gitoxide/commit/202383add69e7667fb2043d55e17f8064bc658c9))
  - Thanks clippy ([`b060f42`](https://github.com/GitoxideLabs/gitoxide/commit/b060f42d097e52b5891e3b774ebd8ea8b076d011))
  - [clone] support automatic downgrade to protocol version 1 ([`4cf3643`](https://github.com/GitoxideLabs/gitoxide/commit/4cf36436f11eb95d420c1147a1ec8adb618ea5fb))
  - [clone] transport provides desired protocol version ([`c39b645`](https://github.com/GitoxideLabs/gitoxide/commit/c39b64598a4119f0cf3c8aaf30e32996632fb51c))
  - [clone] update README, improve delegate docs ([`dc7908f`](https://github.com/GitoxideLabs/gitoxide/commit/dc7908f1546239ade71f4147a389a001769311f5))
  - [clone] features for V1 fetch ([`5b24a55`](https://github.com/GitoxideLabs/gitoxide/commit/5b24a559dfb03c99ee360e9997650c443fd30077))
  - [clone] Support explicitly closing (v2) connections ([`41e4cb2`](https://github.com/GitoxideLabs/gitoxide/commit/41e4cb22de9e06bfc5aa93246f931f483335fa69))
  - Refactor ([`dda62fc`](https://github.com/GitoxideLabs/gitoxide/commit/dda62fc1a170793768ef1791db85a0c3cca0fad1))
  - [clone] Prevent accidental leakage by transforming back to the 'right' type ([`2d469c6`](https://github.com/GitoxideLabs/gitoxide/commit/2d469c66ec47be2e1bc3e0b1f3d17dfea5050970))
  - Refactor ([`88ecda1`](https://github.com/GitoxideLabs/gitoxide/commit/88ecda11dc1d97a7460a449350945dcac2f13752))
  - [clone] support for git-credentials helper ([`a6546da`](https://github.com/GitoxideLabs/gitoxide/commit/a6546dab8d6d0dc4453052b77278cf5bb96aaade))
  - [clone] make URL available in transport layer ([`6778447`](https://github.com/GitoxideLabs/gitoxide/commit/67784478b96f8afd142e52982e2161a1f05d2ec9))
  - [clone] http basic auth support for all kinds of calls ([`572fb54`](https://github.com/GitoxideLabs/gitoxide/commit/572fb54b1445d25d55713ca3d68e19bede2b3cff))
  - [clone] first sketch of basic authentication support for http ([`c5b2d04`](https://github.com/GitoxideLabs/gitoxide/commit/c5b2d046f58a8cd3b66097c48ea9399ac34246d7))
  - [clone] sketch for identity handling ([`b23f470`](https://github.com/GitoxideLabs/gitoxide/commit/b23f47029fba50c7bba23a6ebe135e129ee9392a))
  - Refactor ([`22cb37d`](https://github.com/GitoxideLabs/gitoxide/commit/22cb37d26f18653b81f52e23f58b5797c763f883))
  - [clone] Add (hardcoded) timeout when connecting via TCP ([`02c195b`](https://github.com/GitoxideLabs/gitoxide/commit/02c195ba312b174ada5733321c08a8294f360cdd))
  - Thanks clippy ([`712527f`](https://github.com/GitoxideLabs/gitoxide/commit/712527f2adfad18c2527ee7bf9bb8841897db4e0))
  - [clone] Finish implementing ssh access, which might even work ([`8b843f2`](https://github.com/GitoxideLabs/gitoxide/commit/8b843f2f08c3b070db427a3a8f2c08f4d778914c))
  - [clone] Add support for SSH prefixes in otherwise local service invocations ([`a1db217`](https://github.com/GitoxideLabs/gitoxide/commit/a1db2172dc691765dec907a226e0790c36358c1f))
  - [clone] once again, for SSH we need to delay calling the actual service ([`2c70275`](https://github.com/GitoxideLabs/gitoxide/commit/2c70275e45b487a966d1772cf1e7a90e96cbbaad))
  - [clone] Support for the probably very unnkown VIRTUAL_HOST env var ([`36fe20c`](https://github.com/GitoxideLabs/gitoxide/commit/36fe20cb3a82fe6fa78cc18f7d71d25b9022397c))
  - [clone] Allow connecting via the protocol ([`eb7be2b`](https://github.com/GitoxideLabs/gitoxide/commit/eb7be2bd5f75ac3a04fb1b6afdc9377478f7818e))
  - [clone] be sure to wait on the spawned child on drop to prevent resource depletion ([`768d7f2`](https://github.com/GitoxideLabs/gitoxide/commit/768d7f2b704f569e117a63a690c3b3769a2b1442))
  - Thanks clippy ([`2528c82`](https://github.com/GitoxideLabs/gitoxide/commit/2528c82f4708a0258985d3ebfde6cba10a72c9c6))
  - [clone] implement file based protocol using git-<service> processes ([`be254a9`](https://github.com/GitoxideLabs/gitoxide/commit/be254a9316c08e17702eeb4c65b4dde8e6bb2e6e))
  - [clone] add 'Process' mode for git connection ([`e38c7bf`](https://github.com/GitoxideLabs/gitoxide/commit/e38c7bf1a2a9409762e891b7bb50f509d9b0d03d))
  - Refactor ([`2ecb975`](https://github.com/GitoxideLabs/gitoxide/commit/2ecb9759f6a916c0a887800df625480c123aa5f6))
  - [clone] first steps towards launching git-upload-pack while… ([`41f05f1`](https://github.com/GitoxideLabs/gitoxide/commit/41f05f13a1fac078b694e6f4a9c8f52eeaff4191))
  - [clone] Http fetch test for V2 ([`81618ae`](https://github.com/GitoxideLabs/gitoxide/commit/81618ae8f4e60fbfbb424de6e42bf796dabb47f8))
  - [clone] http test for ls-refs V2 ([`3ef1e47`](https://github.com/GitoxideLabs/gitoxide/commit/3ef1e47d7e3781bdc52daac0d266dcbaa3dfb07a))
  - [clone] finish test for git-based V2 command invocation ([`9384f32`](https://github.com/GitoxideLabs/gitoxide/commit/9384f327e6c9bf5d6fc6f17d5d0ed573213fc5d8))
  - [clone] support for V2 arguments ([`8d56e79`](https://github.com/GitoxideLabs/gitoxide/commit/8d56e7961c7de15197d1127617194fde028cc2aa))
  - Refactor ([`f46c89d`](https://github.com/GitoxideLabs/gitoxide/commit/f46c89d087e387702d2f887946ff0da1fdb19117))
  - Refactor ([`9ed859a`](https://github.com/GitoxideLabs/gitoxide/commit/9ed859a5ebd8f4a1654107c9909f99739c73435d))
  - [clone] Using a normal writer, we can't produce delimiter packets ([`1877b5f`](https://github.com/GitoxideLabs/gitoxide/commit/1877b5f09d65fac6963b75afdf22afa938c7aac8))
  - [clone] first sketch of extension trait to invoke V2 commands ([`90eed9d`](https://github.com/GitoxideLabs/gitoxide/commit/90eed9d5a8a672fe6c899c07b98b51e1e783b656))
  - [clone] Finally, HTTP requests are properly handled, it all works out! ([`a6121d9`](https://github.com/GitoxideLabs/gitoxide/commit/a6121d93eec50406cbd0b1b8a8f1fbbbabec0f53))
  - [clone] Helper now integrates with Http trait, neat ([`b462bc7`](https://github.com/GitoxideLabs/gitoxide/commit/b462bc7abbb8468063d85d08d656b820fdac903e))
  - [clone] first sketch of 'HeaderAndBody' helper ([`226f096`](https://github.com/GitoxideLabs/gitoxide/commit/226f0967b557f1186ce5a1ca6f6e80e6926d3210))
  - Refactor ([`f2ff90d`](https://github.com/GitoxideLabs/gitoxide/commit/f2ff90d65edd91c4f6dc6baaf1242df31ef0ef2e))
  - [clone] a way to change progress handling on the fly ([`c1bcc0a`](https://github.com/GitoxideLabs/gitoxide/commit/c1bcc0adf04a32e9332fae047fba066d4cff6538))
  - [clone] first steps towards more flexible sideband switching ([`3d959e6`](https://github.com/GitoxideLabs/gitoxide/commit/3d959e68f1b4906ac143e26eb14d65bdf03ef62a))
  - [clone] Issue: shoehorning header handling into the body reader ([`4c304f1`](https://github.com/GitoxideLabs/gitoxide/commit/4c304f1520fdc06c03aceb389049154cc53edea9))
  - Thanks clippy ([`bdcaf36`](https://github.com/GitoxideLabs/gitoxide/commit/bdcaf3680a13fde84ff7f9cbe3f49b09c8e55d8f))
  - [clone] Now we get to the point where uploads start, but… ([`8bd6182`](https://github.com/GitoxideLabs/gitoxide/commit/8bd618262c963b23f84ad5214b25efe474abb851))
  - [clone] first steps towards testing posting via http… ([`b6a7e75`](https://github.com/GitoxideLabs/gitoxide/commit/b6a7e752053254a3547c9afcb6254201fd9f69a8))
  - Refactor ([`a810f9f`](https://github.com/GitoxideLabs/gitoxide/commit/a810f9f354a5e532b819d542ed2a2fdf7a42eb17))
  - Refactor ([`5c2bd5f`](https://github.com/GitoxideLabs/gitoxide/commit/5c2bd5f244bacc776be6f5f45dfd79f03b3a3093))
  - [clone] make on-drop messages do the right thing ([`5a39d70`](https://github.com/GitoxideLabs/gitoxide/commit/5a39d70c00dbe04598137f479dca54c1ec2dd98e))
  - [clone] first test for request - ideally we manage to add a lifetime to the closure box… ([`db1a5b8`](https://github.com/GitoxideLabs/gitoxide/commit/db1a5b83338b12a14c3cc53886f5362feef1370f))
  - Thanks clippy ([`913e55d`](https://github.com/GitoxideLabs/gitoxide/commit/913e55de74d3cfecba78345945f1b965b47d407d))
  - Refactor ([`de22323`](https://github.com/GitoxideLabs/gitoxide/commit/de22323c075de5bcb2957418410876101a05c9da))
  - Refactor ([`bad8361`](https://github.com/GitoxideLabs/gitoxide/commit/bad836163c101f74e1eea862698edcbf730a05d5))
  - Refactor ([`466557c`](https://github.com/GitoxideLabs/gitoxide/commit/466557c6c0e4c7b5afe94bee4a4ab07a714089b2))
  - [clone] on-demand line writer, it's cheap ([`8ddd0fa`](https://github.com/GitoxideLabs/gitoxide/commit/8ddd0fa9f74c9ac44e305d7fb0e53fb816bea0b6))
  - [clone] it shows that the packetline writer is better to be owned ([`f2c6e9f`](https://github.com/GitoxideLabs/gitoxide/commit/f2c6e9fa763d10f7c72ad4ff29f273f8a6c6872f))
  - Refactor ([`aceaaed`](https://github.com/GitoxideLabs/gitoxide/commit/aceaaed45be5d523c9b4c1f98444b84619cbc13f))
  - Refactor ([`2cdda7a`](https://github.com/GitoxideLabs/gitoxide/commit/2cdda7af8ae884b5efde8861f13d85b07d643b94))
  - Refactor ([`521516f`](https://github.com/GitoxideLabs/gitoxide/commit/521516f8c5713070ca393bd3b54994cb162d7523))
  - Refactor ([`3738897`](https://github.com/GitoxideLabs/gitoxide/commit/3738897a0347694458717e0abbb052ed79c3546d))
  - Refactor ([`2e68315`](https://github.com/GitoxideLabs/gitoxide/commit/2e68315a7a1e47d2659eb3c047ba6015475bd9bf))
  - [clone] first sketch of http request ([`8b4befb`](https://github.com/GitoxideLabs/gitoxide/commit/8b4befb9ef589d02f9232d72229731b646614fcf))
  - Refactor ([`23af7e1`](https://github.com/GitoxideLabs/gitoxide/commit/23af7e1e7c19d6e0db43540016ef9d851d0a048a))
  - [clone] support writing multiple messages on drop for the 'clone' case ([`9266442`](https://github.com/GitoxideLabs/gitoxide/commit/92664425cb70d3d646dab97a714efc7f7b99b96d))
  - Thanks clippy ([`2ed10de`](https://github.com/GitoxideLabs/gitoxide/commit/2ed10de5f6213ca5ed68f072b9984bff32a5d67c))
  - [clone] Sketch 'request()' implementation for git protocol ([`fd0e0e9`](https://github.com/GitoxideLabs/gitoxide/commit/fd0e0e9e49f5481c14e17a462f9e507663fd5e6a))
  - [clone] Allow progress callback to know if it's an error line ([`0c41844`](https://github.com/GitoxideLabs/gitoxide/commit/0c41844dbad5182ad3ea8d15dcfd0af92263936c))
  - [clone] sketch for generic request/response pattern suitable for clone/fetch ([`e0fd5a6`](https://github.com/GitoxideLabs/gitoxide/commit/e0fd5a60960e0768a68878f38c034be9c44c6039))
  - Thanks clippy (what would I do without you <3) ([`631af04`](https://github.com/GitoxideLabs/gitoxide/commit/631af04c87f0b6b22c3ac1ef0d300a02bbdcd217))
  - [clone] Capabilities now can have multiple values (per command) for V2 ([`44dcea6`](https://github.com/GitoxideLabs/gitoxide/commit/44dcea6ed33549e97cfbdd006f9f8fb3ce2e8597))
  - [clone] First step towards http V2 handshake shows capabilities are… ([`f58a785`](https://github.com/GitoxideLabs/gitoxide/commit/f58a78595658e30cac216c0ddade891cda745eae))
  - [clone] remaining handshake V2 assertions ([`1a58955`](https://github.com/GitoxideLabs/gitoxide/commit/1a58955f70a945e94d9846424c35c341a8661549))
  - [clone] first sketch of git handshake, V2 ([`bf1f05b`](https://github.com/GitoxideLabs/gitoxide/commit/bf1f05bbb229f98cfa636c2b974b687042168d20))
  - [clone] git protocol sends in packet line format, which is now enforced ([`4ce5916`](https://github.com/GitoxideLabs/gitoxide/commit/4ce591646c2c6958bc3cf67a7dc6f792d507c30b))
  - Refactor ([`44b06a7`](https://github.com/GitoxideLabs/gitoxide/commit/44b06a7d4b11494271e59ef3069f0fe326c9eadf))
  - Thanks clippy ([`ee5abfc`](https://github.com/GitoxideLabs/gitoxide/commit/ee5abfcf85889a56495844e4403bc40ebaa01a29))
  - [clone] Configure http timeouts, just so that it is done ([`070855a`](https://github.com/GitoxideLabs/gitoxide/commit/070855a5bda314c5843ea9091351e8f8540d7d05))
  - Refactor ([`8b1dc48`](https://github.com/GitoxideLabs/gitoxide/commit/8b1dc4846c54be78b2df0f3d02c4efa53c7f79a6))
  - [clone] Allow differentiating HTTP permission errors ([`4c9c413`](https://github.com/GitoxideLabs/gitoxide/commit/4c9c413c1cdd24dea59274931b335be3daf3653d))
  - [clone] abort early on HTTP status errors ([`e829c0a`](https://github.com/GitoxideLabs/gitoxide/commit/e829c0ab9923ff38c36196cbe196d158cb3a1ea7))
  - Refactor ([`791c05e`](https://github.com/GitoxideLabs/gitoxide/commit/791c05e08d9c6148fa0f89894c9b2abdadf3f503))
  - [clone] more http test validations ([`e697b8c`](https://github.com/GitoxideLabs/gitoxide/commit/e697b8cbc236783938fca70c0a4b46ccdf10c084))
  - Revert "[clone] FAIL: try to communicate error codes after request" ([`350de7c`](https://github.com/GitoxideLabs/gitoxide/commit/350de7cd517f8b94e263312f5dda1515ae6297a9))
  - [clone] FAIL: try to communicate error codes after request ([`2501ddd`](https://github.com/GitoxideLabs/gitoxide/commit/2501ddd9f377cc869817fb32be213d943a9666a0))
  - [clone] Check for 'smart' protcols ([`2960645`](https://github.com/GitoxideLabs/gitoxide/commit/2960645ffb160745cac82b2e7267dcff10286420))
  - [clone] validate expected http service announcement ([`a224a2c`](https://github.com/GitoxideLabs/gitoxide/commit/a224a2c8190b1d45a61eef4cdef620e7f3bea659))
  - [clone] Keep line reader around in http transport ([`feb2596`](https://github.com/GitoxideLabs/gitoxide/commit/feb259645651309b31df91b18ab247d6955f9a7f))
  - Thanks clippy (I really tried) ([`e8880fb`](https://github.com/GitoxideLabs/gitoxide/commit/e8880fb6e69c15bd44c21edb1ff6de4d8738e036))
  - [clone] unbelievable, but it now seems to work as expected ([`88dbbf5`](https://github.com/GitoxideLabs/gitoxide/commit/88dbbf5294446bfad1534d1c0635e9a5876ef769))
  - [clone] quick hack to finish http set service, but something is seriously wrong… ([`dd93504`](https://github.com/GitoxideLabs/gitoxide/commit/dd93504624f57e16b71119a8aadbe3aa8b971a01))
  - [clone] non-deterministic behaviour when parsing HTML, despite ignoring the encoding ([`bab3ec3`](https://github.com/GitoxideLabs/gitoxide/commit/bab3ec324ddbee50cfddfef76fd7715286fc9caf))
  - [clone] It definitely doesn't want to read the data to the end with 'chunked' ([`49f1aca`](https://github.com/GitoxideLabs/gitoxide/commit/49f1acac1817c02b76014965f0d26cdfaa4f062e))
  - [clone] for good measure: configure posts (more) correctly ([`e491e58`](https://github.com/GitoxideLabs/gitoxide/commit/e491e588eb2d3785ac7cc5a226733836e6552309))
  - [clone] Disabling transfer decoding makes it better, but… ([`3a1b8bc`](https://github.com/GitoxideLabs/gitoxide/commit/3a1b8bcfad37f8f5a0587d7f1a40a499f0c32131))
  - [clone] It looks like curl is stumbling over the 'chunked' header ([`279a386`](https://github.com/GitoxideLabs/gitoxide/commit/279a3868d1d8ac56bfb7db57a8fb9853bf992f7b))
  - [clone] Fix deadlock - classic, and obvious ([`72a165e`](https://github.com/GitoxideLabs/gitoxide/commit/72a165ea23b4ba119eb97bbe30912aa25b7502fe))
  - [clone] possibly correct impl of Handler; still hangs though :D ([`aefd8d4`](https://github.com/GitoxideLabs/gitoxide/commit/aefd8d459030ce3b88c7629894a36ace4ba0fb31))
  - [clone] Fair enough - it locks up somewhere, let's see :D ([`33a1a22`](https://github.com/GitoxideLabs/gitoxide/commit/33a1a2217e27121c8061ef9547c2589fed39e015))
  - [clone] Improve usability of posts… ([`e1b944e`](https://github.com/GitoxideLabs/gitoxide/commit/e1b944ef7d79294f56193431abade939e307c19a))
  - [clone] Actually use that abstraction ([`d0bdbe4`](https://github.com/GitoxideLabs/gitoxide/commit/d0bdbe42ed8a62f23643904f9d2284e31fdbabea))
  - [clone] generalization of get and post ([`e62adc9`](https://github.com/GitoxideLabs/gitoxide/commit/e62adc937d2c0256c15358e5ee6f76fc2cc5318f))
  - [clone] Curl can now use remote to perform operations (get only for now) ([`a82f028`](https://github.com/GitoxideLabs/gitoxide/commit/a82f0280f4240bb29801b1beabc96e6f7fa451d7))
  - [clone] try sending curl error even harder… ([`b450bfc`](https://github.com/GitoxideLabs/gitoxide/commit/b450bfc3d917d13dde9f32427dd905fb35d51063))
  - [clone] first sketch of remote-curl, a way to transform curl into Read/Write ([`22b4b39`](https://github.com/GitoxideLabs/gitoxide/commit/22b4b39a3e009d25bcfb18c33be1ca4dfcd76f2d))
  - [clone] Send headers with BufReaders ([`6a95aaa`](https://github.com/GitoxideLabs/gitoxide/commit/6a95aaab582941c6d1697dde6982c0aa8896c73d))
  - Refactor ([`d427671`](https://github.com/GitoxideLabs/gitoxide/commit/d4276719ac5e54bb70ee5a88c534acbf94e4a817))
  - [clone] Fixed shortcomings of http error handling, with thiserror ([`424e159`](https://github.com/GitoxideLabs/gitoxide/commit/424e1598a2b37f7b67250ad5b7ec62abdfe75f58))
  - [clone] Allow to use specific HttpErrors, at the expense of source ([`b16a8c5`](https://github.com/GitoxideLabs/gitoxide/commit/b16a8c5c153e7368f17c0a7110157f5a545a35ba))
  - [clone] Fix 'small' compile (without http) ([`29ca5e8`](https://github.com/GitoxideLabs/gitoxide/commit/29ca5e8df83beede03f966de2aeae5e30638f6bc))
  - [clone] First step towards 'remote http executor' ([`f1e48d7`](https://github.com/GitoxideLabs/gitoxide/commit/f1e48d7c178b15f0a0b9ba41fb4f94e4c6f0c74a))
  - [clone] things get more complicated…take a step back maybe? ([`f778637`](https://github.com/GitoxideLabs/gitoxide/commit/f77863726a5b7001e47f8f6b48eb0709a1cd0856))
  - [clone] Right before actually performing the http call… ([`5bf9e6a`](https://github.com/GitoxideLabs/gitoxide/commit/5bf9e6a21c1bdab3010e362604e324bcebbb45b0))
  - [clone] better user agent header ([`4396587`](https://github.com/GitoxideLabs/gitoxide/commit/4396587a2d1a0ca50119947048252709cafa277d))
  - [clone] in small steps to getting the http 'interface' right ([`43f2a92`](https://github.com/GitoxideLabs/gitoxide/commit/43f2a92c6f51a097f6f707953fe215c28c95fa04))
  - [clone] A utility to respond with mock replies on a socket ([`1bf7ef7`](https://github.com/GitoxideLabs/gitoxide/commit/1bf7ef739dc4c94b4be8a0748333c4486b6555b7))
  - [clone] improvements to Http trait; prep for curl tests ([`9f69d6a`](https://github.com/GitoxideLabs/gitoxide/commit/9f69d6ab3964b2cd566b5a6c4b739804d7cf3f7f))
  - [clone] a piped iterator ([`5148c85`](https://github.com/GitoxideLabs/gitoxide/commit/5148c85efc70c0ec06be3ebce267ce727c8ee4e1))
  - Thanks clippy ([`c4f570f`](https://github.com/GitoxideLabs/gitoxide/commit/c4f570fcae7e21745a37a4265b05d21e6149157b))
  - [clone] frame for implementing 'pipe' support ([`c555681`](https://github.com/GitoxideLabs/gitoxide/commit/c55568127ff943cc6749dba5054d7b3e93c049eb))
  - Refactor ([`bfda633`](https://github.com/GitoxideLabs/gitoxide/commit/bfda633234fa5661a34a98f9f8071570f6cea10c))
  - [clone] sketch for http infrastructure to get going with curl ([`8351299`](https://github.com/GitoxideLabs/gitoxide/commit/835129968b5414c980f24dc73aa89b43ac39bcaa))
  - [clone] an easy way to get a few HTTP replies for consumption by the client ([`8b082d0`](https://github.com/GitoxideLabs/gitoxide/commit/8b082d068f1adc0224ab5e0c646a91742dffaa5f))
  - Refactor ([`0bbd87e`](https://github.com/GitoxideLabs/gitoxide/commit/0bbd87e023da4e2cf0412e4c017816be11fc4174))
  - Refactor ([`bbce340`](https://github.com/GitoxideLabs/gitoxide/commit/bbce340e89bbc8b53b6632897ba5bf6dbdeafe11))
  - Thanks clippy ([`73a6868`](https://github.com/GitoxideLabs/gitoxide/commit/73a6868963993a3328e7d8fe94e5a6ac5078a944))
  - [clone] Make it optional to abort the packet line reader on 'ERR <e>' ([`abf9c3b`](https://github.com/GitoxideLabs/gitoxide/commit/abf9c3b3c9fe757a7418626cd985960f58718357))
  - [clone] Finally it all works exactly as desired… ([`c5bbb57`](https://github.com/GitoxideLabs/gitoxide/commit/c5bbb57ad7069c839757f72432d23c43de0b61da))
  - [clone] Most of the V1 handshake works, but… ([`318024b`](https://github.com/GitoxideLabs/gitoxide/commit/318024bc14b0bc88e7728bdacaa0c32265618f4d))
  - [clone] YES! Boxes with dyn traits and lifetimes… ([`5e35d0a`](https://github.com/GitoxideLabs/gitoxide/commit/5e35d0acf9efcb787eec0591c6f02735ae417e60))
  - [clone] FAIL: Right, need a box after all ([`6e57927`](https://github.com/GitoxideLabs/gitoxide/commit/6e5792746d164696a1b3bcb64f100328380e19df))
  - [clone] FAIL: can't pass line reader as box ([`633341d`](https://github.com/GitoxideLabs/gitoxide/commit/633341dd5f3fbd7b910c545e203e0bd734b5f989))
  - [clone] sketching how to possibly return Line readers while keeping it sane… ([`4ba123b`](https://github.com/GitoxideLabs/gitoxide/commit/4ba123b8e543a2ef3ba07aaf467b208047db0e1d))
  - Thanks clippy ([`81c0185`](https://github.com/GitoxideLabs/gitoxide/commit/81c0185bdb7f483021db1ab85064863c17f33571))
  - Refactor ([`f8ff1c7`](https://github.com/GitoxideLabs/gitoxide/commit/f8ff1c753300c3af7d328440a3591343cbe5f040))
  - [clone] capability parsing ([`5b019af`](https://github.com/GitoxideLabs/gitoxide/commit/5b019afe49fe1b35f72b91e4919f7a31e87f4f94))
  - Refactor ([`2b40961`](https://github.com/GitoxideLabs/gitoxide/commit/2b40961a2c653d1f5be7d31337e4eed8f08f900a))
  - [clone] a little closer to handling the client handshake ([`1a4f84d`](https://github.com/GitoxideLabs/gitoxide/commit/1a4f84dd698d89b83d251f81797cb4cf8c3ceb34))
  - [clone] first frame for testing transport layer interactions ([`e1100c8`](https://github.com/GitoxideLabs/gitoxide/commit/e1100c817bdf49d960aff7b7bee99302583d599c))
  - Refactor ([`f3c5c05`](https://github.com/GitoxideLabs/gitoxide/commit/f3c5c059169e9cc998ec0c80baf637142eb200ef))
  - Bump git-features to 0.4 to allow publishes after breaking changes ([`9d6b879`](https://github.com/GitoxideLabs/gitoxide/commit/9d6b8790e2edd7fa01b3239adff86a7cd2393f10))
  - [clone] move packet-line code into own crate ([`879af67`](https://github.com/GitoxideLabs/gitoxide/commit/879af671fcde405d3d08ddbc07ea70d0bee23ef1))
  - [clone] http protocol is now optional ([`06c0816`](https://github.com/GitoxideLabs/gitoxide/commit/06c0816bd0ed0ae0f125c1fa93ffe1b89e7e7eb1))
  - [clone] (very) First stab at http protocol connection ([`218a5eb`](https://github.com/GitoxideLabs/gitoxide/commit/218a5ebbd5c7b466406fd488ade6c60bde3f78a6))
  - [clone] Better error handling for generalized `connect(…)` ([`713808c`](https://github.com/GitoxideLabs/gitoxide/commit/713808cd8bd326b632c2b8f0cfbe7f147b1fa0aa))
  - [clone] fix git-transport crate size ([`720f444`](https://github.com/GitoxideLabs/gitoxide/commit/720f4442b06702b9efc1c257d2b54d4a22d3649d))
  - [clone] enable git-transport tests ([`8e07be4`](https://github.com/GitoxideLabs/gitoxide/commit/8e07be44ae38830f4894ed80ea9faab567593256))
  - Refactor ([`104b7fe`](https://github.com/GitoxideLabs/gitoxide/commit/104b7fef720751ba7306cee4010e90a20bd6955d))
  - Thanks clippy ([`c62bfa2`](https://github.com/GitoxideLabs/gitoxide/commit/c62bfa277b854ee21c6774ce88f086a2926dd858))
  - [clone] expand-path should be server-side ([`8a38856`](https://github.com/GitoxideLabs/gitoxide/commit/8a38856a811078d1d453db9c0e0ad7b6baaaed3c))
  - [clone] the return of actually parsing remote progress ([`c465fde`](https://github.com/GitoxideLabs/gitoxide/commit/c465fdecd4840627a3c6943af014999f5c9cc3e1))
  - [clone] move packet-lint into transport layer ([`c0dd831`](https://github.com/GitoxideLabs/gitoxide/commit/c0dd8315089243164d82c444499a459756a0337b))
  - [clone] sample on how SSH connection fits in ([`a562059`](https://github.com/GitoxideLabs/gitoxide/commit/a56205935ead562a8388e86565919081261dea2a))
  - [clone] first sketch of transport layer's connection logic ([`f10cee5`](https://github.com/GitoxideLabs/gitoxide/commit/f10cee5638a220fff629af274baebbcc0f4f0f61))
  - Allow dual-licensing with Apache 2.0 ([`ea353eb`](https://github.com/GitoxideLabs/gitoxide/commit/ea353eb02fd4f75508600cc5676107bc7e627f1e))
  - Add missing license description ([`2b80181`](https://github.com/GitoxideLabs/gitoxide/commit/2b80181ad428a9bf267a9660886f347a850fc76f))
  - Make crates publishable ([`5688a34`](https://github.com/GitoxideLabs/gitoxide/commit/5688a3427ff3673e1422d43106f4d685fa837aed))
  - \#[forbid(unsafe)] for all crates ([`afda803`](https://github.com/GitoxideLabs/gitoxide/commit/afda8039259b7a30cfed5dbcdd9caf4773b4c234))
  - Cleanup - don't build and run tests while there is nothing to test ([`4a153da`](https://github.com/GitoxideLabs/gitoxide/commit/4a153da0d60a30615fc402cfecb977f0d771594a))
  - Prepare git-transport just so that we don't forget to take the name ([`2c3ad7d`](https://github.com/GitoxideLabs/gitoxide/commit/2c3ad7d916ca513cc9dff26ff2150bae0dcb93e1))

</details>

## 0.25.3 (2023-01-10)

A maintenance release without user-facing changes.

## 0.25.2 (2023-01-09)

### Bug Fixes

- <csr-id-6ba799c9d6b17ed665d3c352c3c4bb35c9f771bb/> `gix clone ssh://...` won't deadlock anymore.
  For `cargo` specifically we now parse stderr to see if permission errors
  occour. This links stderr and stdout and we have to pass information from
  a supervisor thread that parses stderr to stdout and use the information to
  return a custom io error in time.
  Now the algorithm is adjusted to never be able to deadlock, as the problem
  is inherently racy and somewhat hard to implement it properly especially without
  a good test suite built-into `gitoxde` - there are no ssh servers one can easily
  spin up cross-platform.

## 0.25.1 (2022-12-31)

### Bug Fixes

- <csr-id-ec2f2e31a714334bc0942eab08d306d4e0952933/> file:// command invocation won't spill stderr output.
  This usually doesn't add any benefit to the user as we might see
  events like the git process' failure to flush to a closed channel
  even though this is entirely handled by the Rust side of things.
  
  I can imagine that one day this might become a configurable to help
  with debugging to help making better-behaved clients, but maybe it
  won't ever matter once the default file:// transport is built-in and
  native.

## 0.25.0 (2022-12-30)

### Bug Fixes

- <csr-id-fed38c90df546c4bfc57ef66c92b4c9312c90586/> improve error message for when an invoked transport program can't be found.
- <csr-id-f0997bfab2ba66fb12b0c9d4d673faeabda9687c/> assure processing thread is up before continuing.
  That way one may hope that we never leave stderr output unprocessed.
- <csr-id-923278b4f245c31245a83f5f4d6e3b7dce8134e2/> port selections for SSH urls are now respected for protocol V1 as well.
- <csr-id-0ff127c62c2cc47b93ef4af108a382c62af1d3fb/> propery adjust `host` argument for `ssh` program to include a user name.
  Otherwise it would not use a user at all which then defaults to the currently logged
  in user, something that typically won't work with servers that demand `git`.

### New Features (BREAKING)

- <csr-id-6fa27642aa57613cae82ae680f02923dad25d474/> ptions for `client::connect()` and support for more than one ssh variant, including permission-denied detection.
  Options can be passed down to `client::ssh::connect()` to further configure it
  similar to what git itself offers. That way, it's possible to use different ssh commands
  and support all of gits configuration options.
  
  Support for multiple ssh variants was added to use them (and their flags) correctly.
  
  Detection of permission-denied errors due to invalid credentials was added so re-authentication
  in upper layers can be implemented.

## 0.24.2 (2022-12-26)

### New Features

- <csr-id-d59d362f12bf617656bae80596120c8bf823b090/> add and implement various new http options for the `curl` backend.
  - `schannel_check_revoke` as `curl`-backend specific configuration.

### Bug Fixes

- <csr-id-c62e5c7d415351aefafeb75f0ab926c7c45c6ede/> fixes SSH clone from scp-like/relatives URLs
  - Removes git-upload-pack extra parameters (rejected by both github and gitlab)

## 0.24.1 (2022-12-22)

A maintenance release without user-facing changes.

## 0.24.0 (2022-12-19)

### New Features

- <csr-id-0a2b135d19ce1f1b4b0394befaa3949906322c97/> improve granularity of IO errors for `curl` backends.
  That way it should be possible to tell if `curl` caused
  an IO error due to someting that can be considered spurious.
- <csr-id-9a2f7cd55c05f2fdb0ae62f0efca9dfa451694c7/> `IsSpuriousError` trait and its implementation.
  That way all transports can tell if the operation failed due to
  an issue that's probably passing, so retrying may be a way to resolve
  the issue.
- <csr-id-5034544b36994177009ccc8d6c07cb000b429174/> `client::http::Options::no_proxy` to disable a proxy for given hosts.
  This is a curl-first option which can reasonably be implemented for other backends
  as well and thus retains its curl-ish roots in full.
- <csr-id-e701e7e9cc571108ca210fc0ca23494d6a1c7208/> `client::http::Options::verbose` to see more debug output.
  This means different things depending on the backend, and for
  `curl` it means a lot of debug-output on stderr.

### Bug Fixes

- <csr-id-ff0332e815c228cc5cdfe58c3598ad261bb2879e/> http transports can now reuse a connection.
  This makes connections more efficient generally and `cargo` relies
  on that behaviour in their tests as well.
- <csr-id-85dcda81d3fec03ad5687b0e0329cefedd925722/> don't pre-configure curl.
  These settings can interact strangly with other users of the curl package
  within the same dependency tree, so it's paramount to only activate features
  we truly need.
- <csr-id-0d0eb4aa46b265f97ada7b54d8bcc29decc42e50/> ssh connection remove '=' in port argument
- <csr-id-4927adf1a57166b581fc293a33f84ef628af70db/> make it possible to parse handshakes without newlines in packetlines #(639)
- <csr-id-7ab7c2409a47fae587531c0c3b203cd646e32984/> correctly display what's actual and expected when failing to parse capabilities.
- <csr-id-b0083e38c82829b4d8b81542fc8d1025089e2869/> improve compile-time errors if mutually exclusive http-client features are set.
- <csr-id-5f2276b63129163096be3cb229864fc589348da8/> don't enforce V2 as protocol, but smoothly downgrade like git does.
  For backward compatibility the shared handshake implementation allows the
  transport to control which protocol versions it wants to support
  to allow optimizing for one special case, namely to prevent it to
  read all V1 refs on old servers but abort instead, closing the connection
  without delay.
  
  Now we leave this feature for custom transports (who usually come with custom
  servers) and instead support fallbacks to other protocols if the server
  demands it.

### New Features (BREAKING)

- <csr-id-1204bfcaadd31ed198b923df05f19115da3754a4/> Provide support for reading packetlines directly.
  The handshake response itself now provides a `ref` read implementation
  with direct readline support. That way one can avoid having to go
  through `String`.
- <csr-id-8e158c3f4056f59724fe91587157ef0daa517964/> interpret the FollowRedirects option for the curl HTTP backend.
  This comes with changes to the `HTTP` trait which now requires a base-url
  to be provided as well.
- <csr-id-041eca547a6629c8540728eba95dbcd636285ba9/> make streaming otional for any reqwest.
  One can now indicate when initiating a reqwest that the transport doesn't
  have to stream the data, even though it will always be provided to an
  `std::io::Write`.
  
  Note that this is at the discretion of the transport implementation and streaming
  might still be done despite it not being requested.
  
  Note that the caller should set this 'streaming' flag if the upper bound of data
  is high for keeping it in memory or can't be estimated. This is generally true
  when sending packs.

### Bug Fixes (BREAKING)

- <csr-id-08dcda254bc942dcc36d432cf7130c2ce4c6d54e/> `Capabiltiies::from_lines()` takes a single buffer.
  That way it doesn't have to convert to `String` as intermediary
  which may fail as illformed UTF8 might be present.
  
  Performance wise, reading all lines ahead of time, it is the same
  as it was before as it would collect all lines beforehand anyway.
  
  We are also seeing only a few lines in V2, and in V1 it was
  fully streaming already.

## 0.23.0 (2022-11-21)

### New Features

- <csr-id-68ed6d7e2cabc3d3bc78a29003863cd4194549fa/> Support for proxy authentication in http configuration.

### New Features (BREAKING)

- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `gix-features` and `gix-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.

### Bug Fixes (BREAKING)

- <csr-id-4308a209dddcbb461c34d45fb9af8b4621d4600a/> `max-pure` now builds without any C build tooling due to lack of `openssl-sys`.
  To make this work, we leave the `reqwest` configuration to downstream crates.
  Note that this means downstream will have to select their TLS settings
  themselves, so builds may fail after upgrade until this is done.
  
  An example for a `reqwest` configuration can be found in the
  `gitoxide` Cargo.toml in the root of the `gitoxide` repository.

## 0.22.0 (2022-11-17)

### Changed

- <csr-id-28615b3bb9acff86d7a5520172513e3cc22aeda1/> `TransportV2Ext::invoke(…,features,…)` can take key-value pairs more flexibly.
  Value can now also be owned, which is useful if the value type is a
  `Cow<'_, String>`.

### New Features

- <csr-id-42acc88bbc63850c0d38db70bc46b1058875e2a0/> `client::RequestWriter::into_parts()` to obtain a bare write handled along with a buf reader with packetline capabilties.
  That way it's possible to perform interactions akin to a V1 puash.

### Changed (BREAKING)

- <csr-id-07512db093e62d9b9185368bd3fa561cfcd1d1d2/> `client::TransportWithoutIO::to_url()` returns `Cow<'_, BStr>`.
  That way, it's possible to efficiently return URLs in the right format,
  or return generates ones as needed.
- <csr-id-fe2042bff9ae38bf76b76cef14986f9f76bded7d/> `client::TransportWithoutIO::to_url()` returns `BString`.
  That way it will not be lossy in case the URL represents a path, which
  is relevant for transports that refer to paths.
  
  Note that this doesn't matter when the url actually is a URL, as it's
  specified to be valid unicode (I think).
- <csr-id-759b5d482de048deb24d14043a173079914e7ac8/> `client::TransportV2Ext::invoke()` supports owned `capabilities`.
  That way it's easier to pass custom agent strings when invoking.

## 0.21.2 (2022-11-08)

### Fixes

- enable clones from `kernel.org` via `https`. This failed as it wouldn't send the service announcement in protocol V2,
  which was thought to be mandatory at least when judging from `github.com`.

## 0.21.1 (2022-11-06)

### Bug Fixes

- <csr-id-375051fa97d79f95fa7179b536e616c4aefd88e2/> Allow `client::connect()` to function with `http-client-reqwest` enabled.
- <csr-id-4b5d6dfb58f325bba692e1e32636c24ba058022f/> `client::Capabilities` lifetimes now point to `'a` instead of `'self`.
  This generally makes returned values longer, and as long as one would
  expect.

## 0.21.0 (2022-10-10)

<csr-id-5bef0a00e8d01110c054a517f6d9696f981a7efc/>

### New Features

- <csr-id-8e17534b0efa7418eabdc36f89bab9f9db7b2c38/> `reqwest` as blocking HTTP backend via `http-client-reqwest` feature toggle.
  Note that despite passing the same tests that `curl` passes, for
  bulletproof HTTP connections to untrusted servers, the `curl` backend
  should be preferred. `reqwest` is known to hang if `content-length:`
  HTTP headers are longer than the actual content, and no timeout is
  kicking in to stop the hanging. `curl` has no trouble with this for
  example.
- <csr-id-0fd57c6b491a3c8d0127bc1d1f0eb958437edff9/> Add `client::http::Transport::new_http()` constructor.
  This goes along with `client::http::connect_http()` to support
  connections to via custom transports which are passed from calling
  crates, without relying on the implementation to be built-in.
- <csr-id-e05c1fefeed23dbedf0420e04a2a408510775380/> Allow defaulting `client::Capabilities`.
  This can be useful in conjunction with `std::mem::take()`, even
  though an empty data structure like that doesn't bear any significance
  beyond that.

### Bug Fixes

- <csr-id-41b0c19e1aca9406015932862058756af2a26dda/> set the protocol version for local git transports as well.
  Previously this was only done for ssh based connections, and requires
  setting an environment variable.
- <csr-id-6d8b66a9bee901eb8cb869e6e28dbb25988f1fed/> remove `Drop` for `SpawnProcessOnDemand`.
  It is well-intended but is likely to hang the calling process
  if for any reason not all process output was consumed.
  
  Even though not waiting for the process leaves it running, it will
  stop naturally once its output pipe breaks once once
  our handles for it are inevitable dropped at the same time.
- <csr-id-237682a529dc54e33e4738f34915d872aeb89514/> compare 'Content-Type' header case-insensitively, as required by the http spec.

### Other

- <csr-id-5bef0a00e8d01110c054a517f6d9696f981a7efc/> try to make the transport configurable after being boxed, but…
  …that would force it to be 'static, which is something we explicitly
  cannot have. We need references to be contained within, if I remember
  correctly.

### Changed (BREAKING)

- <csr-id-1cf66c4dbc7a0404701efe4335363c2636ce32f8/> `client::http::connect()` returns `Transport<Impl>` directly.
  It' can't fail, so no need to return `Result<_, Infallible>`.

### New Features (BREAKING)

- <csr-id-78ad3df64f2c016ba17b158bd9ab1d2341aab399/> add `fetch::Transport::configure` to generically configure any transport.

## 0.20.0 (2022-09-20)

### Changed (BREAKING)

- <csr-id-99905bacace8aed42b16d43f0f04cae996cb971c/> upgrade `bstr` to `1.0.1`

## 0.19.3 (2022-08-28)

Maintenance release without user-facing changes.

## 0.19.2 (2022-08-24)

<csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/>
<csr-id-533e887e80c5f7ede8392884562e1c5ba56fb9a8/>

### Chore

- <csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/> uniformize deny attributes
- <csr-id-533e887e80c5f7ede8392884562e1c5ba56fb9a8/> remove default link to cargo doc everywhere

### New Features

- <csr-id-b1c40b0364ef092cd52d03b34f491b254816b18d/> use docsrs feature in code to show what is feature-gated automatically on docs.rs
- <csr-id-517677147f1c17304c62cf97a1dd09f232ebf5db/> pass --cfg docsrs when compiling for https://docs.rs

### Bug Fixes

- <csr-id-5220f9a59fb699e111342b076145a6899d36d433/> Make async `conenct()` signature compatible with the blocking implementation.

## 0.19.1 (2022-08-17)

A maintenance release without user facing changes.

### Changed (BREAKING)

- <csr-id-9509ce4faeca8b4e1527bac625370403495bb03c/> `client::connect()` supports anything that parses into a `gix_url::Url`; turn http url back to &str
  The http url is always valid UTF-8 and doesn't contain invalid paths,
  thus we should have the type system reflect that.
- <csr-id-52e8c149ff17ce894cc30d03ead1988f52f0663e/> `client::connect()` now takes a `&BStr` as URL
- <csr-id-71a43d0bc12661efcb9c94697c704f700a3be488/> use `thiserror` instead of `quickerror`
- <csr-id-12589cc6f08e4d7aabae30bcdadaa0c2b4850229/> adapt to changes in `gix-url` and use `BString` to represent URLs.
  They can contain paths, which is why `String` can't represent a URL
  losslessly.
  
  For HTTP urls these are ultimately UTF-8 strings though.

### New Features

- <csr-id-f6a6a499f20e12e2bcca734bdf3c8599d37f6a6f/> `connect()` method is available in when `async-std` feature is set along with `async-client`
  This makes some async support available even trough the base crate,
  which otherwise would require establishing a connection (with a runtime
  of choice) by hand.

## 0.19.0 (2022-07-22)

This is a maintenance release with no functional changes.

## 0.18.0 (2022-06-13)

A maintenance release without user-facing changes.

## 0.17.0 (2022-05-18)

### New Features (BREAKING)

- <csr-id-32dc1829a5661f66396d109c8d0a8eaae6b1f532/> use `gix-credentials` in `gix-protocol`

## 0.16.0 (2022-04-03)

### New Features

- <csr-id-39778fd76191cfdb60df87eab8da59e575e48c78/> in-manifest and in-lib documentation of feature toggles

## 0.15.0 (2022-01-23)

A maintenance release with no relevant changes.

## 0.14.0 (2021-11-29)

A maintenance release, triggered by putting too many adjustments into a single commit.

## 0.13.1 (2021-11-16)

A maintenance release triggered by changes to gix-pack and changelog rewrites.

## v0.13.0 (2021-10-19)

A maintenance release due to properly dealing with previously breaking changes in `gix-hash`.

## v0.12.0 (2021-10-15)

### Dependency Upgrade (BREAKING)

* `gix-traverse` saw a breaking change moving to v0.9, which triggered this crate to signal a breaking change, too.

### Improvements

* `gix-packetline` is now publicly re-exported as `packetline`.

  This helps to avoid additional dependencies which in turn may have breaking
  changes. Re-using `packetline` assures it's usable.

## v0.11.1 (2021-08-29)

- instruct docs.rs which features to use for more useful documentation

## v0.11.0 (2021-08-27)

## v0.10.1 (2021-08-17)

## v0.10.0 (2021-08-13)

## v0.9.0 (2021-08-10)

<csr-id-2f3725efcaa439db4e10ade1b9fbeb1258fd93c1/>

### Other

- <csr-id-2f3725efcaa439db4e10ade1b9fbeb1258fd93c1/> make capabilities parsing public

## v0.8.0 (2021-05-09)

## v0.7.0 (2021-04-08)

## v0.6.0 (2021-03-26)

## v0.5.1 (2021-01-05)

## v0.5.0 (2020-12-16)

## v0.4.0 (2020-12-15)

## v0.3.0 (2020-12-15)

## v0.2.1 (2020-09-14)

## v0.2.0 (2020-09-12)

## v0.0.0 (2020-07-12)
