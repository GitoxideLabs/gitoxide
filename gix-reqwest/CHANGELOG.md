# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

# v0.1.0 (2027-01-02)

Initial release: http://seanmonstar.com/post/153221119046/introducing-reqwest

## Changed (BREAKING)

- <csr-id-d0e5a138ae6434683d4ddf9e8186bd1ce3da9ef6/> require Rust 1.88 for WASM streaming
  <!-- agent -->
  The maintained fork inherited older optional WASM and test dependency
  ranges from `reqwest`. Byron requested bringing its direct dependencies up
  to their latest stable releases. Update those ranges and the selected
  lockfile entries, removing duplicate older compression and logging packages.
  
  The resulting direct versions are:
  
  - `rustls-pki-types` `1.16.0`
  - `wasm-streams` `0.7.1`
  - `flate2` `1.1.11`
  - `zstd` `0.14.4`
  - `env_logger` `0.11.11`
  - `brotli` `9.1.3`
  
  WASM `stream` support now requires Rust `1.88`, as declared by
  `wasm-streams`. Keep the declared crate baseline at Rust `1.85` and document
  the new optional-feature requirement. Existing dependency selections can
  already require newer Rust. No caller adaptation is needed for the APIs
  used by this fork.
  
  Expanded Clippy validation with JSON and multipart enabled exposed three
  existing upstream style idioms. Record them alongside the fork's existing
  explicit style exceptions, keeping imported implementation code unchanged.
- <csr-id-3569cf66baad9868066c090450285f26c20246de/> borrow response URLs through `ResponseExt`
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  The response URL accessor now borrows the URL without removing it. Bring
  forward the native-only test guard and scoped import from `aabf7af` and
  `3d24179` so this new test also compiles in the WASM configuration.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.

## Performance

- <csr-id-164948c982a53cd7b0a9934eec5984c830e24430/> copy only missing multi-value default headers
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-3910ea253a302c7804ef5e5b7e3b74cc4c583fb7/> avoid another copy when decoding response text
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-b614e4446b5d09fdeb8a32cfcd3341b8b7e2843b/> reparse only redirected response URLs
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-84f32061854ccf381f6d81f3c18d767f130052f9/> send blocking request bodies in 64 KiB chunks
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.

## Other

- <csr-id-bd63c9f8458174b3ff21f33164a3a11890806451/> bump ws
  Bumps the npm_and_yarn group with 1 update in the /gix-reqwest/examples/wasm_github_fetch directory: [ws](https://github.com/websockets/ws).
  
  
  Updates `ws` from 8.23.1 to 8.23.4
  - [Release notes](https://github.com/websockets/ws/releases)
  - [Commits](https://github.com/websockets/ws/compare/8.23.1...8.23.4)
  
  ---
  updated-dependencies:
  - dependency-name: ws
    dependency-version: 8.23.4
    dependency-type: indirect
    dependency-group: npm_and_yarn
  ...
- <csr-id-ae70457d75d0b0c1e2d50d2b542c57018bf65001/> bump uuid
  Bumps the npm_and_yarn group with 1 update in the /gix-reqwest/examples/wasm_github_fetch directory: [uuid](https://github.com/uuidjs/uuid).
  
  
  Removes `uuid`
  
  ---
  updated-dependencies:
  - dependency-name: uuid
    dependency-version:
    dependency-type: indirect
    dependency-group: npm_and_yarn
  ...
- <csr-id-fb7e60dfc5553f225b8b20135ab6ebfafa9728fe/> bump the npm_and_yarn group across 1 directory with 28 updates
  Bumps the npm_and_yarn group with 28 updates in the /gix-reqwest/examples/wasm_github_fetch directory:
  
  | Package | From | To |
  | --- | --- | --- |
  | [webpack-dev-server](https://github.com/webpack/webpack-dev-server) | `3.9.0` | `5.2.6` |
  | [body-parser](https://github.com/expressjs/body-parser) | `1.19.0` | `1.20.9` |
  | [brace-expansion](https://github.com/juliangruber/brace-expansion) | `1.1.11` | `1.1.22` |
  | [browserify-sign](https://github.com/crypto-browserify/browserify-sign) | `4.0.4` | `4.2.6` |
  | [cipher-base](https://github.com/crypto-browserify/cipher-base) | `1.0.4` | `1.0.7` |
  | [compression](https://github.com/expressjs/compression) | `1.7.4` | `1.8.2` |
  | [cookie](https://github.com/jshttp/cookie) | `0.4.0` | `0.7.2` |
  | [cross-spawn](https://github.com/moxystudio/node-cross-spawn) | `6.0.5` | `6.0.10` |
  | [elliptic](https://github.com/indutny/elliptic) | `6.5.4` | `6.6.1` |
  | [express](https://github.com/expressjs/express) | `4.17.1` | `4.22.3` |
  | [follow-redirects](https://github.com/follow-redirects/follow-redirects) | `1.9.0` | `1.16.3` |
  | [minimatch](https://github.com/isaacs/minimatch) | `3.0.4` | `3.1.5` |
  | [minimist](https://github.com/minimistjs/minimist) | `1.2.0` | `1.2.8` |
  | [http-proxy-middleware](https://github.com/chimurai/http-proxy-middleware) | `0.19.1` | `2.0.12` |
  | [json5](https://github.com/json5/json5) | `1.0.1` | `1.0.2` |
  | [loader-utils](https://github.com/webpack/loader-utils) | `0.2.17` | `1.2.3` |
  | [lodash](https://github.com/lodash/lodash) | `4.17.21` | `4.18.1` |
  | [on-headers](https://github.com/jshttp/on-headers) | `1.0.2` | `1.1.0` |
  | [proxy-addr](https://github.com/jshttp/proxy-addr) | `2.0.5` | `2.0.8` |
  | [qs](https://github.com/ljharb/qs) | `6.7.0` | `6.16.2` |
  | [send](https://github.com/pillarjs/send) | `0.17.1` | `0.19.2` |
  | [serialize-javascript](https://github.com/yahoo/serialize-javascript) | `1.9.1` | `removed` |
  | [serve-static](https://github.com/expressjs/serve-static) | `1.14.1` | `1.16.3` |
  | [terser](https://github.com/terser/terser) | `4.3.9` | `5.51.4` |
  | [uuid](https://github.com/uuidjs/uuid) | `3.3.3` | `8.3.2` |
  | [webpack-dev-middleware](https://github.com/webpack/webpack-dev-middleware) | `3.7.2` | `7.4.6` |
  | [websocket-driver](https://github.com/faye/websocket-driver-node) | `0.7.3` | `0.7.5` |
  | [ws](https://github.com/websockets/ws) | `6.2.1` | `8.23.1` |
  
  
  
  Updates `webpack-dev-server` from 3.9.0 to 5.2.6
  - [Release notes](https://github.com/webpack/webpack-dev-server/releases)
  - [Changelog](https://github.com/webpack/webpack-dev-server/blob/v5.2.6/CHANGELOG.md)
  - [Commits](https://github.com/webpack/webpack-dev-server/compare/v3.9.0...v5.2.6)
  
  Updates `body-parser` from 1.19.0 to 1.20.9
  - [Release notes](https://github.com/expressjs/body-parser/releases)
  - [Changelog](https://github.com/expressjs/body-parser/blob/1.20.9/HISTORY.md)
  - [Commits](https://github.com/expressjs/body-parser/compare/1.19.0...1.20.9)
  
  Updates `brace-expansion` from 1.1.11 to 1.1.22
  - [Release notes](https://github.com/juliangruber/brace-expansion/releases)
  - [Commits](https://github.com/juliangruber/brace-expansion/compare/1.1.11...v1.1.22)
  
  Updates `browserify-sign` from 4.0.4 to 4.2.6
  - [Changelog](https://github.com/browserify/browserify-sign/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/crypto-browserify/browserify-sign/compare/v4.0.4...v4.2.6)
  
  Updates `cipher-base` from 1.0.4 to 1.0.7
  - [Changelog](https://github.com/browserify/cipher-base/blob/master/CHANGELOG.md)
  - [Commits](https://github.com/crypto-browserify/cipher-base/compare/v1.0.4...v1.0.7)
  
  Updates `compression` from 1.7.4 to 1.8.2
  - [Release notes](https://github.com/expressjs/compression/releases)
  - [Changelog](https://github.com/expressjs/compression/blob/master/HISTORY.md)
  - [Commits](https://github.com/expressjs/compression/compare/1.7.4...v1.8.2)
  
  Updates `cookie` from 0.4.0 to 0.7.2
  - [Release notes](https://github.com/jshttp/cookie/releases)
  - [Commits](https://github.com/jshttp/cookie/compare/v0.4.0...v0.7.2)
  
  Updates `cross-spawn` from 6.0.5 to 6.0.10
  - [Release notes](https://github.com/moxystudio/node-cross-spawn/releases)
  - [Changelog](https://github.com/moxystudio/node-cross-spawn/blob/v6.0.10/CHANGELOG.md)
  - [Commits](https://github.com/moxystudio/node-cross-spawn/compare/v6.0.5...v6.0.10)
  
  Updates `elliptic` from 6.5.4 to 6.6.1
  - [Commits](https://github.com/indutny/elliptic/compare/v6.5.4...v6.6.1)
  
  Updates `express` from 4.17.1 to 4.22.3
  - [Release notes](https://github.com/expressjs/express/releases)
  - [Changelog](https://github.com/expressjs/express/blob/v4.22.3/History.md)
  - [Commits](https://github.com/expressjs/express/compare/4.17.1...v4.22.3)
  
  Updates `follow-redirects` from 1.9.0 to 1.16.3
  - [Release notes](https://github.com/follow-redirects/follow-redirects/releases)
  - [Commits](https://github.com/follow-redirects/follow-redirects/compare/v1.9.0...v1.16.3)
  
  Updates `minimatch` from 3.0.4 to 3.1.5
  - [Release notes](https://github.com/isaacs/minimatch/releases)
  - [Changelog](https://github.com/isaacs/minimatch/blob/main/changelog.md)
  - [Commits](https://github.com/isaacs/minimatch/compare/v3.0.4...v3.1.5)
  
  Updates `minimist` from 1.2.0 to 1.2.8
  - [Changelog](https://github.com/minimistjs/minimist/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/minimistjs/minimist/compare/v1.2.0...v1.2.8)
  
  Updates `http-proxy-middleware` from 0.19.1 to 2.0.12
  - [Release notes](https://github.com/chimurai/http-proxy-middleware/releases)
  - [Changelog](https://github.com/chimurai/http-proxy-middleware/blob/v2.0.12/CHANGELOG.md)
  - [Commits](https://github.com/chimurai/http-proxy-middleware/compare/v0.19.1...v2.0.12)
  
  Updates `json5` from 1.0.1 to 1.0.2
  - [Release notes](https://github.com/json5/json5/releases)
  - [Changelog](https://github.com/json5/json5/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/json5/json5/compare/v1.0.1...v1.0.2)
  
  Updates `loader-utils` from 0.2.17 to 1.2.3
  - [Release notes](https://github.com/webpack/loader-utils/releases)
  - [Changelog](https://github.com/webpack/loader-utils/blob/master/CHANGELOG.md)
  - [Commits](https://github.com/webpack/loader-utils/compare/v0.2.17...v1.2.3)
  
  Updates `lodash` from 4.17.21 to 4.18.1
  - [Release notes](https://github.com/lodash/lodash/releases)
  - [Commits](https://github.com/lodash/lodash/compare/4.17.21...4.18.1)
  
  Updates `on-headers` from 1.0.2 to 1.1.0
  - [Release notes](https://github.com/jshttp/on-headers/releases)
  - [Changelog](https://github.com/jshttp/on-headers/blob/master/HISTORY.md)
  - [Commits](https://github.com/jshttp/on-headers/compare/v1.0.2...v1.1.0)
  
  Updates `proxy-addr` from 2.0.5 to 2.0.8
  - [Release notes](https://github.com/jshttp/proxy-addr/releases)
  - [Changelog](https://github.com/jshttp/proxy-addr/blob/master/HISTORY.md)
  - [Commits](https://github.com/jshttp/proxy-addr/compare/v2.0.5...v2.0.8)
  
  Updates `qs` from 6.7.0 to 6.16.2
  - [Changelog](https://github.com/ljharb/qs/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/ljharb/qs/compare/v6.7.0...v6.16.2)
  
  Updates `send` from 0.17.1 to 0.19.2
  - [Release notes](https://github.com/pillarjs/send/releases)
  - [Changelog](https://github.com/pillarjs/send/blob/master/HISTORY.md)
  - [Commits](https://github.com/pillarjs/send/compare/0.17.1...0.19.2)
  
  Removes `serialize-javascript`
  
  Updates `serve-static` from 1.14.1 to 1.16.3
  - [Release notes](https://github.com/expressjs/serve-static/releases)
  - [Changelog](https://github.com/expressjs/serve-static/blob/master/HISTORY.md)
  - [Commits](https://github.com/expressjs/serve-static/compare/v1.14.1...v1.16.3)
  
  Updates `terser` from 4.3.9 to 5.51.4
  - [Changelog](https://github.com/terser/terser/blob/master/CHANGELOG.md)
  - [Commits](https://github.com/terser/terser/compare/v4.3.9...v5.51.4)
  
  Updates `uuid` from 3.3.3 to 8.3.2
  - [Release notes](https://github.com/uuidjs/uuid/releases)
  - [Changelog](https://github.com/uuidjs/uuid/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/uuidjs/uuid/compare/v3.3.3...v8.3.2)
  
  Updates `webpack-dev-middleware` from 3.7.2 to 7.4.6
  - [Release notes](https://github.com/webpack/webpack-dev-middleware/releases)
  - [Changelog](https://github.com/webpack/webpack-dev-middleware/blob/v7.4.6/CHANGELOG.md)
  - [Commits](https://github.com/webpack/webpack-dev-middleware/compare/v3.7.2...v7.4.6)
  
  Updates `websocket-driver` from 0.7.3 to 0.7.5
  - [Changelog](https://github.com/faye/websocket-driver-node/blob/main/CHANGELOG.md)
  - [Commits](https://github.com/faye/websocket-driver-node/compare/0.7.3...0.7.5)
  
  Updates `ws` from 6.2.1 to 8.23.1
  - [Release notes](https://github.com/websockets/ws/releases)
  - [Commits](https://github.com/websockets/ws/compare/6.2.1...8.23.1)
  
  ---
  updated-dependencies:
  - dependency-name: webpack-dev-server
    dependency-version: 5.2.6
    dependency-type: direct:development
    dependency-group: npm_and_yarn
  - dependency-name: body-parser
    dependency-version: 1.20.9
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: brace-expansion
    dependency-version: 1.1.22
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: browserify-sign
    dependency-version: 4.2.6
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: cipher-base
    dependency-version: 1.0.7
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: compression
    dependency-version: 1.8.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: cookie
    dependency-version: 0.7.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: cross-spawn
    dependency-version: 6.0.10
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: elliptic
    dependency-version: 6.6.1
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: express
    dependency-version: 4.22.3
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: follow-redirects
    dependency-version: 1.16.3
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: minimatch
    dependency-version: 3.1.5
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: minimist
    dependency-version: 1.2.8
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: http-proxy-middleware
    dependency-version: 2.0.12
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: json5
    dependency-version: 1.0.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: loader-utils
    dependency-version: 1.2.3
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: lodash
    dependency-version: 4.18.1
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: on-headers
    dependency-version: 1.1.0
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: proxy-addr
    dependency-version: 2.0.8
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: qs
    dependency-version: 6.16.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: send
    dependency-version: 0.19.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: serialize-javascript
    dependency-version:
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: serve-static
    dependency-version: 1.16.3
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: terser
    dependency-version: 5.51.4
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: uuid
    dependency-version: 8.3.2
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: webpack-dev-middleware
    dependency-version: 7.4.6
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: websocket-driver
    dependency-version: 0.7.5
    dependency-type: indirect
    dependency-group: npm_and_yarn
  - dependency-name: ws
    dependency-version: 8.23.1
    dependency-type: indirect
    dependency-group: npm_and_yarn
  ...
- <csr-id-c0fb228255da9e341c704c99c075c5ab8b2af0c1/> bump pbkdf2 in /gix-reqwest/examples/wasm_github_fetch
  Bumps [pbkdf2](https://github.com/browserify/pbkdf2) from 3.0.17 to 3.1.7.
  - [Changelog](https://github.com/browserify/pbkdf2/blob/master/CHANGELOG.md)
  - [Commits](https://github.com/browserify/pbkdf2/compare/v3.0.17...v3.1.7)
  
  ---
  updated-dependencies:
  - dependency-name: pbkdf2
    dependency-version: 3.1.7
    dependency-type: indirect
  ...

## Bug Fixes

- <csr-id-f932c42627097f0336d4d19e6e9b26dc2d7bf613/> verify releases with supported features
  The first `gix-reqwest` release rehearsal failed at tarball
  verification. `just release` mirrors the docs.rs feature selection,
  so `all-features` selected `http3` even though the compiler flag it
  requires was only passed to rustdoc.
  
  List the supported API features explicitly for docs.rs and package
  verification. The dedicated HTTP/3 CI job exercises the gated
  configuration. A local registry rehearsal verified and uploaded `gix-reqwest 0.1.0`.
- <csr-id-06b275dcd67c5891ce57737c62ba1c438243480d/> gate `UnixSocketProvider` docs re-export on `unix`
  `gix-reqwest/src/lib.rs` re-exported `connect::uds::UnixSocketProvider`
  under `#[cfg(docsrs)]`, but `connect::uds` is gated on `#[cfg(unix)]`.
  Building `gix-reqwest` docs with `--cfg docsrs` on non-Unix hosts such
  as Windows therefore fails with an unresolved `connect::uds` import.
  
  Gate the re-export on `#[cfg(all(docsrs, unix))]` so `--cfg docsrs`
  builds succeed on Windows while keeping `docs.rs` Linux output
  unchanged.
- <csr-id-7e539ecf608bebb39c07e249e6a8e83e3c074fbf/> require `rustls` 0.23.49 for P-384 classical fallback
  `rustls-ffi` 0.15.8 was released with its `rustls` pin raised from
  `=0.23.46` to `=0.23.49`, unblocking the workspace upgrade that #3312
  had to defer. As noted in #3313, Mozilla reported an undisclosed
  advance in classical cryptanalysis and now treats `X25519` and `P-256`
  as weaker than `P-384`.
  
  `rustls` 0.23.48 unconditionally prefers `X25519MLKEM768` in its AWS-LC
  provider and orders P-384 (`secp384r1`) ahead of `X25519` and `P-256`;
  0.23.49 also changes the AWS-LC provider's default TLS 1.3 `ClientHello`
  key shares from `(X25519MLKEM768, X25519)` to
  `(X25519MLKEM768, SECP384R1)`, so servers without hybrid support can
  negotiate P-384 in one round trip instead of selecting `X25519`.
  
  Update `Cargo.lock` to `rustls` 0.23.49 and `rustls-ffi` 0.15.8, raise
  `gix-reqwest`'s minimum `rustls` version to `0.23.49`, clear the new
  `rustls` deprecation warnings in `gix-reqwest` tests
  (`ServerConfig::builder()` and `ring::default_provider()`), and
  strengthen the key-exchange tests to inspect the client's
  `named_groups` order and verify 1-RTT `SECP384R1` fallback without a
  `HelloRetryRequest`.
- <csr-id-1c0aa9fd81432f8b29850d1c68ac123ddb936a93/> prefer post-quantum key exchange with `rustls`
  `rustls` prefers the hybrid post-quantum `X25519MLKEM768` key exchange
  through its default `prefer-post-quantum` feature. `gix-reqwest`, like
  upstream `reqwest`, uses `rustls` with `default-features = false`,
  which disables that preference, so the AWS-LC provider lists the hybrid
  group after `X25519` and servers can choose classical `X25519` even if
  they support the hybrid group. This affected `gix`'s
  `blocking-http-transport-reqwest-rust-tls*` features, and so the
  `max-pure` release binaries of `gitoxide`. If `X25519` were broken,
  traffic from connections that used only `X25519`, whether live or
  recorded, could be decrypted.
  
  The Rust Foundation's 2026-12-04 post "Rust, Post-Quantum Cryptography,
  and You" found that many dependents of `rustls` lost the preference this
  way. `rustls` 0.23.48 makes it unconditional for that reason, and the
  post recommends upgrading to it. That isn't done here, because
  `rustls-ffi` 0.15.7, used by `curl`'s `rustls` backend, pins `rustls`
  0.23.46. Instead, enable `prefer-post-quantum` only where the AWS-LC
  provider is enabled, since the feature also enables that provider, and
  require `rustls` 0.23.22, the first release with the feature. From
  0.23.48 the feature has no further effect.
  
  `rustls` 0.23.48 also lists P-384 (`secp384r1`) ahead of `X25519`, but
  its first ClientHello to a new server sends key shares only for the
  hybrid group and `X25519`, so a server without hybrid support can still
  choose `X25519`. That choice is left to `rustls`.
  
  The new test checks the group a loopback `rustls` server negotiates, and
  fails with `X25519` without the feature.
- <csr-id-ae56626df6933406437a02e844cfde0358025a96/> connect HTTP through SOCKS without a TLS feature
  <!-- agent -->
  Gitoxide's transport gated SOCKS tests and documentation on TLS because
  upstream `reqwest` rejected these proxies in a plain HTTP build. Owning
  `gix-reqwest` lets us remove that workaround by correcting the raw TCP dial
  in the HTTP backend rather than requiring unrelated TLS functionality.
  
  Enabling the existing no-TLS transport regressions first reproduced three
  failures: `HttpConnector` rejected the SOCKS proxy URI because its scheme
  was not HTTP. Normalize only the proxy TCP dial URI's scheme, retaining
  its authority and port. The original proxy still selects SOCKS4/5, DNS
  mode, and credentials for the handshake.
  
  Keep the plain connector's scheme enforcement and explicitly reject HTTPS
  destinations before SOCKS dialing when TLS is disabled. A loopback
  regression verifies neither direct nor SOCKS HTTPS opens a TCP connection.
  Remove the stale transport documentation and TLS-only test gates; existing
  isolated QA cases now execute the additional no-TLS regressions.
- <csr-id-dbb66369b653fe246c8bfa78d496646f9af73f4e/> scope custom headers to the selected forward proxy
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-9db4827b34220e58602fd48d2124c5b609b0cf60/> report TLS metadata through `CONNECT`
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-29bcd34a459a5cb432c1b081c361e73d8bc6e21b/> report TLS metadata for SOCKS connections
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-d33bf48462b98456c992cefeb2d3d81e290ad327/> preserve blocking request extensions when cloning
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-9156774495696a70935f187452db25297358c5df/> preserve timeout classification in `io::Error`
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-807e6b196a3d48fc49dca3a313a3137c6da0cfca/> preserve all WASM default header values
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-3fe798efafc7e28f041c53ce5f4b92313b7c0298/> redact WASM bearer tokens in debug output
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-6729ef0d4df4991612d9b4937902cde327a6d199/> reject HTTP/3 requests that require a proxy
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-1a1c63ac39e6cd3717dbab4b9db8ff21d7a65cdd/> preserve multi-value default headers and request overrides
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Omit the temporary unused header imports, whose cleanup was originally in
  source commit `e41ec35`, so the test build stays warning-free.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-d36743d5ee09244a1311e71c7c70bfea6482c02c/> load system certificate authorities when needed
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-d5b3a7b2daa06323d1b3dc0ebc59daa7c1f98050/> clear stale `Referer` headers when downgrading HTTPS
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Adapt the new redirect-policy test to the proxy-aware constructor here,
  bringing forward that part of source commit `e41ec35` so this commit builds.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-182121732466798c07e2bd2cf891e4540e1f48ef/> preserve request extensions in HTTP dispatch
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-0680f57550f8c09cedf34fdb811233157e34d406/> interleave IPv4 and IPv6 in the Google DNS fallback
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-984c3a921995448cab1c1ee2872fbed2e15fc6c0/> retain early responses during blocking body uploads
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-a36488b164c621b2d4032fecdd845c21e345aff3/> replace existing `Authorization` when using authentication helpers
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-2c9d39a10df4aff368d2db43b3f102763ef38b6f/> strip IPv6 brackets when constructing TLS server names
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-f47f040f47216f64fc292b4944926f1396b77fac/> parse IPv6 hosts for local SOCKS resolution
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-b5ac5106dbffa5f4413c05b3f153457261bdb1f9/> restore selected forward proxy authentication after redirects
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.

## New Features

- <csr-id-6ed1ddc381c30149fefa26ac11cbe8d9d6841da3/> expose stored URLs on `http::Response`
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-e339066c3b8c8eec8db294aaafd2a663925aa9b6/> preserve response URLs across `http::Response` conversions
  Port the source worktree commit into `gix-reqwest`, retaining its author.
  Retarget Rust crate paths and preserve upstream formatting.
  
  Port validation: library, proxy, redirect, blocking, and client tests pass
  with the stable optional features enabled; external TLS-info tests are
  excluded.
- <csr-id-4b5d3f45a428b172040ea9458167089ba13531e7/> establish the maintained HTTP client fork
  Acknowledged,
  
  <!-- agent -->
  Gitoxide needs to carry HTTP fixes until upstream `reqwest` includes them.
  Give the copied client its own package and Rust crate identity so consumers
  cannot accidentally supply upstream clients or builders to fork APIs.
  Keep the upstream author, add Sebastian Thiel, and preserve the original
  licenses and copyright notices. Document the fork's purpose and the route
  back to an upstream release.
  
  Register `gix-reqwest` as a workspace crate at version `0.1.0`. Retarget
  examples, tests, and documentation to `gix_reqwest`, preserving feature
  names and `reqwest_unstable`. Keep upstream's formatting and explicitly
  allow its existing Clippy style idioms rather than rewriting imported
  implementation code. The workspace QA configurations exercise the local
  HTTP tests, both TLS backends, optional features, and WASM; upstream's live
  Internet tests remain available separately.

## Documentation

- <csr-id-f7a42a9dcccb9a168cf47e8cf2f30e45c1c8ba1e/> update `rustls-no-provider` and `default-tls` docs
  The `rustls-no-provider` module docs in `gix-reqwest/src/tls.rs` still
  recommended `rustls::crypto::ring::default_provider()`, which lacks
  post-quantum key exchange support and has been deprecated in `rustls`
  since 0.23.48. Meanwhile, the `default-tls` warning claimed that feature
  "takes precedence" when enabled by another crate, even though
  `TlsBackend::default()` selects `native-tls` over `rustls` unless
  `http3` is enabled.
  
  Clarify that `rustls-no-provider` omits the built-in fallback provider
  when default features are disabled, switch the example to customizing
  `rustls::crypto::aws_lc_rs::default_provider()` with the required
  `rustls` 0.23 `aws-lc-rs` dependency feature noted, document
  `ring::default_provider()`'s deprecation and lack of post-quantum key
  exchange support, and clarify that Cargo's additive features keep
  `default-tls` enabled rather than giving it backend precedence.

## Commit Statistics

<csr-read-only-do-not-edit/>

- 88 commits contributed to the release over the course of 24 calendar days.
- 37 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

## Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Verify releases with supported features ([`f932c42`](https://github.com/GitoxideLabs/gitoxide/commit/f932c42627097f0336d4d19e6e9b26dc2d7bf613))
  - Merge pull request #3483 from GitoxideLabs/watch-status-interactive ([`ea28c1c`](https://github.com/GitoxideLabs/gitoxide/commit/ea28c1c120593ce6cd0ebab64d0032355814eef4))
  - Harden `gix-reqwest` connector concurrency tests ([`e5f83d2`](https://github.com/GitoxideLabs/gitoxide/commit/e5f83d23db3f237f31b55093cfee306320513592))
  - Merge pull request #3462 from GitoxideLabs/dependabot/npm_and_yarn/gix-reqwest/examples/wasm_github_fetch/npm_and_yarn-ad120d347b ([`34bc794`](https://github.com/GitoxideLabs/gitoxide/commit/34bc7945a033caddb4dd42849b96be0700456e68))
  - Bump ws ([`bd63c9f`](https://github.com/GitoxideLabs/gitoxide/commit/bd63c9f8458174b3ff21f33164a3a11890806451))
  - Merge pull request #3429 from EliahKagan/claude/test-unix-socket-tls ([`c2ade12`](https://github.com/GitoxideLabs/gitoxide/commit/c2ade1276af7558d9e3b06cac29f77518472f1e2))
  - Run the `gix-reqwest` test of TLS over Unix sockets ([`007d8eb`](https://github.com/GitoxideLabs/gitoxide/commit/007d8eb339bb943c66093c234f4aae99709a79aa))
  - Move an ignored `gix-reqwest` Unix socket test to `tls.rs` ([`9ed1668`](https://github.com/GitoxideLabs/gitoxide/commit/9ed16685264e4dfbb3197dddfe86cb5aa3a6da24))
  - Split the TLS exchange out of `get_response` in a `gix-reqwest` test ([`613d201`](https://github.com/GitoxideLabs/gitoxide/commit/613d201fe409fbe4d66ca7536821964cd0158931))
  - Merge pull request #3427 from EliahKagan/claude/test-https-only-redirect ([`d3a7929`](https://github.com/GitoxideLabs/gitoxide/commit/d3a7929b74fd882b169bd5572b6beab701eaa4ca))
  - Run the `gix-reqwest` test of HTTPS-only redirects ([`8f84a7c`](https://github.com/GitoxideLabs/gitoxide/commit/8f84a7ce2bec114d015ef2ae0004f0f69dca729c))
  - Move an ignored `gix-reqwest` redirect test to `tls.rs` ([`ada6e90`](https://github.com/GitoxideLabs/gitoxide/commit/ada6e909bce4bcc45b2fd42280e779555573b5e1))
  - Allow slow loopback TLS tests in `gix-reqwest` more time ([`7db6c25`](https://github.com/GitoxideLabs/gitoxide/commit/7db6c256deff43aa8f37f7c458b056eac91d88a6))
  - Merge pull request #3426 from EliahKagan/claude/wasm-example-static-page ([`ccdd453`](https://github.com/GitoxideLabs/gitoxide/commit/ccdd4538799818a2e0e5209b84a03a6f56f4af6c))
  - Use a static `index.html` in the `wasm_github_fetch` example ([`24dc3be`](https://github.com/GitoxideLabs/gitoxide/commit/24dc3be48005ac306704502fe1890a6398eb7b63))
  - Merge pull request #3425 from EliahKagan/claude/fix-redirect-307-reset ([`4632665`](https://github.com/GitoxideLabs/gitoxide/commit/46326655479a609082e0e7105759834054f9992b))
  - Read the whole request in a `gix-reqwest` redirect test ([`c1c3277`](https://github.com/GitoxideLabs/gitoxide/commit/c1c32777ec38193b2421caca8a7dd6a47db89837))
  - Merge pull request #3421 from EliahKagan/claude/wasm-example-browser-test ([`17a4954`](https://github.com/GitoxideLabs/gitoxide/commit/17a495409d5977ecad0986ecb035924e10817765))
  - Test the `wasm_github_fetch` example in a browser on CI ([`c03a35f`](https://github.com/GitoxideLabs/gitoxide/commit/c03a35f6e344b16d5779b8f67ec94c52e79b01ed))
  - Merge pull request #3414 from EliahKagan/claude/domutils-dependabot-alerts-950475 ([`0680493`](https://github.com/GitoxideLabs/gitoxide/commit/068049301713fd5de01fa610c1076985d9fb8181))
  - Override `renderkid`'s dependencies in the `wasm_github_fetch` example ([`694bec7`](https://github.com/GitoxideLabs/gitoxide/commit/694bec792283868a7f43ca4c81d273df41f4ca89))
  - Merge pull request #3380 from GitoxideLabs/gix-reqwest-test-robustness ([`73b7297`](https://github.com/GitoxideLabs/gitoxide/commit/73b7297c47913aebf8920fcbc09521977ff816e2))
  - Keep `gix-reqwest` connection timeout tests on loopback ([`cbecb4d`](https://github.com/GitoxideLabs/gitoxide/commit/cbecb4da0dbae110d0cb0c4966498d6efbe2e817))
  - Merge pull request #3378 from EliahKagan/copilot/run-ci/ci-document-features-docs ([`1eaf16a`](https://github.com/GitoxideLabs/gitoxide/commit/1eaf16a318cb300cbbea6d510b08510ed938d721))
  - Gate `UnixSocketProvider` docs re-export on `unix` ([`06b275d`](https://github.com/GitoxideLabs/gitoxide/commit/06b275dcd67c5891ce57737c62ba1c438243480d))
  - Merge pull request #3373 from EliahKagan/copilot/run-ci/pqc-tls-docs ([`77da467`](https://github.com/GitoxideLabs/gitoxide/commit/77da46785ab4d727cadd5c4839bf77d88b5c767b))
  - Update `rustls-no-provider` and `default-tls` docs ([`f7a42a9`](https://github.com/GitoxideLabs/gitoxide/commit/f7a42a9dcccb9a168cf47e8cf2f30e45c1c8ba1e))
  - Merge pull request #3371 from EliahKagan/copilot/run-ci/upgrade-rustls-p384-fallback ([`6f20ccc`](https://github.com/GitoxideLabs/gitoxide/commit/6f20ccce88998ce7464fd47ced0f05a73826533f))
  - Require `rustls` 0.23.49 for P-384 classical fallback ([`7e539ec`](https://github.com/GitoxideLabs/gitoxide/commit/7e539ecf608bebb39c07e249e6a8e83e3c074fbf))
  - Merge pull request #3339 from GitoxideLabs/update-deps ([`f00f26c`](https://github.com/GitoxideLabs/gitoxide/commit/f00f26c252b1d2fd34e05c6b64cda9011e185e37))
  - Upgrade `dua-core`, `rusqlite`, and the HTTP/3 dependencies ([`20a1424`](https://github.com/GitoxideLabs/gitoxide/commit/20a1424ef6a6b609fe02ebe2dad6e509f225bd51))
  - Merge pull request #3326 from EliahKagan/claude/wasm-example-css-what-override ([`47a204f`](https://github.com/GitoxideLabs/gitoxide/commit/47a204f3759123cbda483b69f734b76f0fecb8ad))
  - Override `css-what` to 8.1.0 in the `wasm_github_fetch` example ([`7b1bdd1`](https://github.com/GitoxideLabs/gitoxide/commit/7b1bdd11368906ec3b83ae343dc980e126c38dc8))
  - Merge pull request #3316 from EliahKagan/claude/run-ci/gix-reqwest-prefer-pq-kx-next ([`8710595`](https://github.com/GitoxideLabs/gitoxide/commit/87105951727c6ede2aa38d45ca2e501f0528925b))
  - Keep the `gix-reqwest` test dependency on `gix-error` local ([`1c64fb3`](https://github.com/GitoxideLabs/gitoxide/commit/1c64fb38df067211a59bf12fc2440cf5652d3c0e))
  - Use `TestResult` in the `gix-reqwest` key-exchange test ([`4c6e6ad`](https://github.com/GitoxideLabs/gitoxide/commit/4c6e6ad66cd826c49363972f0f2d69d6b5beb6e2))
  - Merge pull request #3312 from EliahKagan/claude/run-ci/gix-reqwest-prefer-pq-kx ([`abc3d4c`](https://github.com/GitoxideLabs/gitoxide/commit/abc3d4ca1f78df246bd00b6a54faa5eaae80e15e))
  - Prefer post-quantum key exchange with `rustls` ([`1c0aa9f`](https://github.com/GitoxideLabs/gitoxide/commit/1c0aa9fd81432f8b29850d1c68ac123ddb936a93))
  - Merge pull request #3289 from GitoxideLabs/supersede-3287 ([`d13f759`](https://github.com/GitoxideLabs/gitoxide/commit/d13f759fae7a1d3ecf8bb7c1956940d036c54a74))
  - Test `gix-reqwest` certificate validation over loopback ([`1ed6092`](https://github.com/GitoxideLabs/gitoxide/commit/1ed6092d10d67ad63f4c47149d8dd81bb4b2043a))
  - Merge pull request #3307 from EliahKagan/claude/fix-wasm-example-webpack-cli ([`e381b6f`](https://github.com/GitoxideLabs/gitoxide/commit/e381b6fb1f8a760a23504ca858f2de08570229e8))
  - Update the `wasm_github_fetch` example's `wasm-pack` webpack plugin ([`212ba7f`](https://github.com/GitoxideLabs/gitoxide/commit/212ba7f6dd023aa41e4c388fc8436febdb552ef7))
  - Update `fsevents` to 1.2.13 in the `wasm_github_fetch` example ([`8a22aaa`](https://github.com/GitoxideLabs/gitoxide/commit/8a22aaad402e15bfab9923416994e8aa5922363b))
  - Make the `wasm_github_fetch` example installable with webpack 5 ([`63508a0`](https://github.com/GitoxideLabs/gitoxide/commit/63508a04b66fd7759d7e1b84ae9e69537a39e641))
  - Merge pull request #3306 from GitoxideLabs/dependabot/npm_and_yarn/gix-reqwest/examples/wasm_github_fetch/npm_and_yarn-29ea09b511 ([`4236362`](https://github.com/GitoxideLabs/gitoxide/commit/4236362454a4d97cc0e668d3515ec7423605c53a))
  - Bump uuid ([`ae70457`](https://github.com/GitoxideLabs/gitoxide/commit/ae70457d75d0b0c1e2d50d2b542c57018bf65001))
  - Merge pull request #3303 from GitoxideLabs/dependabot/npm_and_yarn/gix-reqwest/examples/wasm_github_fetch/npm_and_yarn-b5ac13c78c ([`0876ed5`](https://github.com/GitoxideLabs/gitoxide/commit/0876ed59956f4c2845f03cadc29d920eafa78dab))
  - Bump the npm_and_yarn group across 1 directory with 28 updates ([`fb7e60d`](https://github.com/GitoxideLabs/gitoxide/commit/fb7e60dfc5553f225b8b20135ab6ebfafa9728fe))
  - Merge pull request #3300 from GitoxideLabs/dependabot/npm_and_yarn/gix-reqwest/examples/wasm_github_fetch/pbkdf2-3.1.7 ([`0360705`](https://github.com/GitoxideLabs/gitoxide/commit/03607058c1af004495e2861ee5b9cd6291189de4))
  - Bump pbkdf2 in /gix-reqwest/examples/wasm_github_fetch ([`c0fb228`](https://github.com/GitoxideLabs/gitoxide/commit/c0fb228255da9e341c704c99c075c5ab8b2af0c1))
  - Merge pull request #3017 from GitoxideLabs/http-proxy-reqwest ([`26224bf`](https://github.com/GitoxideLabs/gitoxide/commit/26224bfc095345a1686cab66a679e12e642ae20f))
  - Connect HTTP through SOCKS without a TLS feature ([`ae56626`](https://github.com/GitoxideLabs/gitoxide/commit/ae56626df6933406437a02e844cfde0358025a96))
  - Restore upstream `gix-reqwest` CI coverage ([`8868567`](https://github.com/GitoxideLabs/gitoxide/commit/8868567b25be429e27abacdbc82edce0de2b1d13))
  - Prepare `gix-reqwest` proxy headers below redirect snapshots ([`d190327`](https://github.com/GitoxideLabs/gitoxide/commit/d190327a577c20f75225b88f03022d8545e59b96))
  - Require Rust 1.88 for WASM streaming ([`d0e5a13`](https://github.com/GitoxideLabs/gitoxide/commit/d0e5a138ae6434683d4ddf9e8186bd1ce3da9ef6))
  - Document upstream integration for `gix-reqwest` ([`d338628`](https://github.com/GitoxideLabs/gitoxide/commit/d3386284d91cac2cdb684eff6f0ffcf39b2c8cf1))
  - Scope custom headers to the selected forward proxy ([`dbb6636`](https://github.com/GitoxideLabs/gitoxide/commit/dbb66369b653fe246c8bfa78d496646f9af73f4e))
  - Report TLS metadata through `CONNECT` ([`9db4827`](https://github.com/GitoxideLabs/gitoxide/commit/9db4827b34220e58602fd48d2124c5b609b0cf60))
  - Compile the plain SOCKS fallback only with a TLS backend ([`95d7e88`](https://github.com/GitoxideLabs/gitoxide/commit/95d7e8834a2452908c95eae1c9073344187c49e0))
  - Test request extensions and proxy redirect boundaries ([`2a04284`](https://github.com/GitoxideLabs/gitoxide/commit/2a04284472072ad6185c415ff84e6087ffa43a1a))
  - Report TLS metadata for SOCKS connections ([`29bcd34`](https://github.com/GitoxideLabs/gitoxide/commit/29bcd34a459a5cb432c1b081c361e73d8bc6e21b))
  - Preserve blocking request extensions when cloning ([`d33bf48`](https://github.com/GitoxideLabs/gitoxide/commit/d33bf48462b98456c992cefeb2d3d81e290ad327))
  - Preserve timeout classification in `io::Error` ([`9156774`](https://github.com/GitoxideLabs/gitoxide/commit/9156774495696a70935f187452db25297358c5df))
  - Preserve all WASM default header values ([`807e6b1`](https://github.com/GitoxideLabs/gitoxide/commit/807e6b196a3d48fc49dca3a313a3137c6da0cfca))
  - Copy only missing multi-value default headers ([`164948c`](https://github.com/GitoxideLabs/gitoxide/commit/164948c982a53cd7b0a9934eec5984c830e24430))
  - Test lazy platform certificate verification ([`ee3b62d`](https://github.com/GitoxideLabs/gitoxide/commit/ee3b62d046477db7ac15ae88418595e855a51fec))
  - Test proxy authorization removal on redirects ([`b05cf12`](https://github.com/GitoxideLabs/gitoxide/commit/b05cf121dc052b24e7ffdc3bc34b3bb842aae7f3))
  - Redact WASM bearer tokens in debug output ([`3fe798e`](https://github.com/GitoxideLabs/gitoxide/commit/3fe798efafc7e28f041c53ce5f4b92313b7c0298))
  - Reject HTTP/3 requests that require a proxy ([`6729ef0`](https://github.com/GitoxideLabs/gitoxide/commit/6729ef0d4df4991612d9b4937902cde327a6d199))
  - Avoid another copy when decoding response text ([`3910ea2`](https://github.com/GitoxideLabs/gitoxide/commit/3910ea253a302c7804ef5e5b7e3b74cc4c583fb7))
  - Reparse only redirected response URLs ([`b614e44`](https://github.com/GitoxideLabs/gitoxide/commit/b614e4446b5d09fdeb8a32cfcd3341b8b7e2843b))
  - Send blocking request bodies in 64 KiB chunks ([`84f3206`](https://github.com/GitoxideLabs/gitoxide/commit/84f32061854ccf381f6d81f3c18d767f130052f9))
  - Borrow response URLs through `ResponseExt` ([`3569cf6`](https://github.com/GitoxideLabs/gitoxide/commit/3569cf66baad9868066c090450285f26c20246de))
  - Expose stored URLs on `http::Response` ([`6ed1ddc`](https://github.com/GitoxideLabs/gitoxide/commit/6ed1ddc381c30149fefa26ac11cbe8d9d6841da3))
  - Preserve response URLs across `http::Response` conversions ([`e339066`](https://github.com/GitoxideLabs/gitoxide/commit/e339066c3b8c8eec8db294aaafd2a663925aa9b6))
  - Preserve multi-value default headers and request overrides ([`1a1c63a`](https://github.com/GitoxideLabs/gitoxide/commit/1a1c63ac39e6cd3717dbab4b9db8ff21d7a65cdd))
  - Load system certificate authorities when needed ([`d36743d`](https://github.com/GitoxideLabs/gitoxide/commit/d36743d5ee09244a1311e71c7c70bfea6482c02c))
  - Clear stale `Referer` headers when downgrading HTTPS ([`d5b3a7b`](https://github.com/GitoxideLabs/gitoxide/commit/d5b3a7b2daa06323d1b3dc0ebc59daa7c1f98050))
  - Preserve request extensions in HTTP dispatch ([`1821217`](https://github.com/GitoxideLabs/gitoxide/commit/182121732466798c07e2bd2cf891e4540e1f48ef))
  - Interleave IPv4 and IPv6 in the Google DNS fallback ([`0680f57`](https://github.com/GitoxideLabs/gitoxide/commit/0680f57550f8c09cedf34fdb811233157e34d406))
  - Test early blocking responses with sized and chunked bodies ([`071d7eb`](https://github.com/GitoxideLabs/gitoxide/commit/071d7eb2df165516328f3953c23327fef656be89))
  - Retain early responses during blocking body uploads ([`984c3a9`](https://github.com/GitoxideLabs/gitoxide/commit/984c3a921995448cab1c1ee2872fbed2e15fc6c0))
  - Replace existing `Authorization` when using authentication helpers ([`a36488b`](https://github.com/GitoxideLabs/gitoxide/commit/a36488b164c621b2d4032fecdd845c21e345aff3))
  - Strip IPv6 brackets when constructing TLS server names ([`2c9d39a`](https://github.com/GitoxideLabs/gitoxide/commit/2c9d39a10df4aff368d2db43b3f102763ef38b6f))
  - Parse IPv6 hosts for local SOCKS resolution ([`f47f040`](https://github.com/GitoxideLabs/gitoxide/commit/f47f040f47216f64fc292b4944926f1396b77fac))
  - Restore selected forward proxy authentication after redirects ([`b5ac510`](https://github.com/GitoxideLabs/gitoxide/commit/b5ac5106dbffa5f4413c05b3f153457261bdb1f9))
  - Establish the maintained HTTP client fork ([`4b5d3f4`](https://github.com/GitoxideLabs/gitoxide/commit/4b5d3f45a428b172040ea9458167089ba13531e7))
  - Import the upstream `reqwest` snapshot for `gix-reqwest` ([`a84f3c8`](https://github.com/GitoxideLabs/gitoxide/commit/a84f3c8f380592572f927ddc91e1e13977545aff))

</details>

## v0.13.5

- Add `Error::is_dns()` to identify errors caused by DNS resolution failures.
- Add `ClientBuilder::http1_max_headers(usize)` to configure the maximum number of headers accepted in an HTTP/1 response (default 100).
- Add TLS version to `TlsInfo` extension.
- Fix hickory-dns feature to use `Ipv6AndIpv4` strategy to prefer IPv6.
- Fix sending wrong proxy-auth if multiple proxies intercept a given URL.

## v0.13.4

- Add `ClientBuilder::tls_sslkeylogfile(bool)` option to allow using the related environment variable.
- Add `ClientBuilder::http2_keep_alive_*` options for the `blocking` client.
- Add TLS 1.3 support when using `native-tls` backend.
- Fix redirect handling to strip sensitive headers when the scheme changes.
- Fix HTTP/3 happy-eyeball connection creation.
- Upgrade hickory-resolver to 0.26.

## v0.13.3

- Fix CertificateRevocationList parsing of PEM values.
- Fix logging in resolver to only show host, not full URL.
- Fix hickory-dns to fallback to a default if `/etc/resolv.conf` fails.
- Fix HTTP/3 to handle `STOP_SENDING` as not an error.
- Fix HTTP/3 pool to remove timed out QUIC connections.
- Fix HTTP/3 connection establishment picking IPv4 and IPv6.
- Upgrade rustls-platform-verifier.
- (wasm) Only use wasm-bindgen on unknown-* targets.

## v0.13.2

- Fix HTTP/2 and native-tls ALPN feature combinations.
- Fix HTTP/3 to send h3 ALPN.
- (wasm) fix `RequestBuilder::json()` from override previously set content-type.

## v0.13.1

- Fixes compiling with rustls on Android targets.

## v0.13.0

- **Breaking changes**:
  - `rustls` is now the default TLS backend, instead of `native-tls`.
  - `rustls` crypto provider defaults to aws-lc instead of _ring_. (`rustls-no-provider` exists if you want a different crypto provider)
  - `rustls-tls` has been renamed to `rustls`.
  - rustls roots features removed, `rustls-platform-verifier` is used by default.
    - To use different roots, call `tls_certs_only(your_roots)`.
  - `native-tls` now includes ALPN. To disable, use `native-tls-no-alpn`.
  - `query` and `form` are now crate features, disabled by default.
  - Long-deprecated methods and crate features have been removed (such as `trust-dns`, which was renamed `hickory-dns` a while ago).
- Many TLS-related methods renamed to improve autocompletion and discovery, but previous name left in place with a "soft" deprecation. (just documented, no warnings)
  - For example, prefer `tls_backend_rustls()` over `use_rustls_tls()`.


## v0.12.28

- Fix compiling on Windows if TLS and SOCKS features are not enabled.

## v0.12.27

- Add `ClientBuilder::windows_named_pipe(name)` option that will force all requests over that Windows Named Piper.

## v0.12.26

- Fix sending `Accept-Encoding` header only with values configured with reqwest, regardless of underlying tower-http config.

## v0.12.25

- Add `Error::is_upgrade()` to determine if the error was from an HTTP upgrade.
- Fix sending `Proxy-Authorization` if only username is configured.
- Fix sending `Proxy-Authorization` to HTTPS proxies when the target is HTTP.
- Refactor internal decompression handling to use tower-http.

## v0.12.24

- Refactor cookie handling to an internal middleware.
- Refactor internal random generator.
- Refactor base64 encoding to reduce a copy.
- Documentation updates.

## v0.12.23

- Add `ClientBuilder::unix_socket(path)` option that will force all requests over that Unix Domain Socket.
- Add `ClientBuilder::retry(policy)` and `reqwest::retry::Builder` to configure automatic retries.
- Add `ClientBuilder::dns_resolver2()` with more ergonomic argument bounds, allowing more resolver implementations.
- Add `http3_*` options to `blocking::ClientBuilder`.
- Fix default TCP timeout values to enabled and faster.
- Fix SOCKS proxies to default to port 1080
- (wasm) Add cache methods to `RequestBuilder`.

## v0.12.22

- Fix socks proxies when resolving IPv6 destinations.

## v0.12.21

- Fix socks proxy to use `socks4a://` instead of `socks4h://`.
- Fix `Error::is_timeout()` to check for hyper and IO timeouts too.
- Fix request `Error` to again include URLs when possible.
- Fix socks connect error to include more context.
- (wasm) implement `Default` for `Body`.

## v0.12.20

- Add `ClientBuilder::tcp_user_timeout(Duration)` option to set `TCP_USER_TIMEOUT`.
- Fix proxy headers only using the first matched proxy.
- (wasm) Fix re-adding `Error::is_status()`.

## v0.12.19

- Fix redirect that changes the method to GET should remove payload headers.
- Fix redirect to only check the next scheme if the policy action is to follow.
- (wasm) Fix compilation error if `cookies` feature is enabled (by the way, it's a noop feature in wasm).

## v0.12.18

- Fix compilation when `socks` enabled without TLS.

## v0.12.17

- Fix compilation on macOS.

## v0.12.16

- Add `ClientBuilder::http3_congestion_bbr()` to enable BBR congestion control.
- Add `ClientBuilder::http3_send_grease()` to configure whether to send use QUIC grease.
- Add `ClientBuilder::http3_max_field_section_size()` to configure the maximum response headers.
- Add `ClientBuilder::tcp_keepalive_interval()` to configure TCP probe interval.
- Add `ClientBuilder::tcp_keepalive_retries()` to configure TCP probe count.
- Add `Proxy::headers()` to add extra headers that should be sent to a proxy.
- Fix `redirect::Policy::limit()` which had an off-by-1 error, allowing 1 more redirect than specified.
- Fix HTTP/3 to support streaming request bodies.
- (wasm) Fix null bodies when calling `Response::bytes_stream()`.

## v0.12.15

- Fix Windows to support both `ProxyOverride` and `NO_PROXY`.
- Fix http3 to support streaming response bodies.
- Fix http3 dependency from public API misuse.

## v0.12.14

- Fix missing `fetch_mode_no_cors()`, marking as deprecated when not on WASM.

## v0.12.13

- Add `Form::into_reader()` for blocking `multipart` forms.
- Add `Form::into_stream()` for async `multipart` forms.
- Add support for SOCKS4a proxies.
- Fix decoding responses with multiple zstd frames.
- Fix `RequestBuilder::form()` from overwriting a previously set `Content-Type` header, like the other builder methods.
- Fix cloning of request timeout in `blocking::Request`.
- Fix http3 synchronization of connection creation, reducing unneccesary extra connections.
- Fix Windows system proxy to use `ProxyOverride` as a `NO_PROXY` value.
- Fix blocking read to correctly reserve and zero read buffer.
- (wasm) Add support for request timeouts.
- (wasm) Fix `Error::is_timeout()` to return true when from a request timeout.

## v0.12.12

- (wasm) Fix compilation by not compiler `tokio/time` on WASM.

## v0.12.11

- Fix decompression returning an error when HTTP/2 ends with an empty data frame.

## v0.12.10

- Add `ClientBuilder::connector_layer()` to allow customizing the connector stack.
- Add `ClientBuilder::http2_max_header_list_size()` option.
- Fix propagating body size hint (`content-length`) information when wrapping bodies.
- Fix decompression of chunked bodies so the connections can be reused more often.

## v0.12.9

- Add `tls::CertificateRevocationLists` support.
- Add crate features to enable webpki roots without selecting a rustls provider.
- Fix `connection_verbose()` to output read logs.
- Fix `multipart::Part::file()` to automatically include content-length.
- Fix proxy to internally no longer cache system proxy settings.

## v0.12.8

- Add support for SOCKS4 proxies.
- Add `multipart::Form::file()` method for adding files easily.
- Add `Body::wrap()` to wrap any `http_body::Body` type.
- Fix the pool configuration to use a timer to remove expired connections.


## v0.12.7

- Revert adding `impl Service<http::Request<_>>` for `Client`.

## v0.12.6

- Add support for `danger_accept_invalid_hostnames` for `rustls`.
- Add `impl Service<http::Request<Body>>` for `Client` and `&'_ Client`.
- Add support for `!Sync` bodies in `Body::wrap_stream()`.
- Enable happy eyeballs when `hickory-dns` is used.
- Fix `Proxy` so that `HTTP(S)_PROXY` values take precedence over `ALL_PROXY`.
- Fix `blocking::RequestBuilder::header()` from unsetting `sensitive` on passed header values.

## v0.12.5

- Add `blocking::ClientBuilder::dns_resolver()` method to change DNS resolver in blocking client.
- Add `http3` feature back, still requiring `reqwest_unstable`.
- Add `rustls-tls-no-provider` Cargo feature to use rustls without a crypto provider.
- Fix `Accept-Encoding` header combinations.
- Fix http3 resolving IPv6 addresses.
- Internal: upgrade to rustls 0.23.

## v0.12.4

- Add `zstd` support, enabled with `zstd` Cargo feature.
- Add `ClientBuilder::read_timeout(Duration)`, which applies the duration for each read operation. The timeout resets after a successful read.

## v0.12.3

- Add `FromStr` for `dns::Name`.
- Add `ClientBuilder::built_in_webpki_certs(bool)` to enable them separately.
- Add `ClientBuilder::built_in_native_certs(bool)` to enable them separately.
- Fix sending `content-length: 0` for GET requests.
- Fix response body `content_length()` to return value when timeout is configured.
- Fix `ClientBuilder::resolve()` to use lowercase domain names.

## v0.12.2

- Fix missing ALPN when connecting to socks5 proxy with rustls.
- Fix TLS version limits with rustls.
- Fix not detected ALPN h2 from server with native-tls.

## v0.12.1

- Fix `ClientBuilder::interface()` when no TLS is enabled.
- Fix `TlsInfo::peer_certificate()` being truncated with rustls.
- Fix panic if `http2` feature disabled but TLS negotiated h2 in ALPN.
- Fix `Display` for `Error` to not include its source error.

## v0.12.0

- Upgrade to `hyper`, `http`, and `http-body` v1.
- Add better support for converting to and from `http::Request` and `http::Response`.
- Add `http2` optional cargo feature, default on.
- Add `charset` optional cargo feature, default on.
- Add `macos-system-configuration` cargo feature, default on.
- Change all optional dependencies to no longer be exposed as implicit features.
- Add `ClientBuilder::interface(str)` to specify the local interface to bind to.
- Experimental: disables the `http3` feature temporarily.

## v0.11.27

- Add `hickory-dns` feature, deprecating `trust-dns`.
- (wasm) Fix `Form::text()` to not set octet-stream for plain text fields.

## v0.11.26

- Revert `system-configuration` upgrade, which broke MSRV on macOS.

## v0.11.25

- Fix `Certificate::from_pem_bundle()` parsing.
- Fix Apple linker errors from detecting system proxies.

## v0.11.24

- Add `Certificate::from_pem_bundle()` to add a bundle.
- Add `http3_prior_knowledge()` to blocking client builder.
- Remove `Sync` bounds requirement for `Body::wrap_stream()`.
- Fix HTTP/2 to retry `REFUSED_STREAM` requests.
- Fix instances of converting `Url` to `Uri` that could panic.

## v0.11.23

- Add `Proxy::custom_http_auth(val)` for setting the raw `Proxy-Authorization` header when connecting to proxies.
- Fix redirect to reject locations that are not `http://` or `https://`.
- Fix setting `nodelay` when TLS is enabled but URL is HTTP.
- (wasm) Add `ClientBuilder::user_agent(val)`.
- (wasm) add `multipart::Form::headers(headers)`.

## v0.11.22

- Fix compilation on Windows when `trust-dns` is enabled.

## v0.11.21

- Add automatically detecting macOS proxy settings.
- Add `ClientBuilder::tls_info(bool)`, which will put `tls::TlsInfo` into the response extensions.
- Fix trust-dns resolver from possible hangs.
- Fix connect timeout to be split among multiple IP addresses.

## v0.11.20

- Fix `deflate` decompression back to using zlib, as outlined in the spec.

## v0.11.19

- Add `ClientBuilder::http1_ignore_invalid_headers_in_responses()` option.
- Add `ClientBuilder::http1_allow_spaces_after_header_name_in_responses()` option.
- Add support for `ALL_PROXY` environment variable.
- Add support for `use_preconfigured_tls` when combined with HTTP/3.
- Fix `deflate` decompression from using the zlib decoder.
- Fix `Response::{text, text_with_charset}()` to strip BOM characters.
- Fix a panic when HTTP/3 is used if UDP isn't able to connect.
- Fix some dependencies for HTTP/3.
- Increase MSRV to 1.63.

## v0.11.18

- Fix `RequestBuilder::json()` method from overriding a previously set `content-type` header. An existing value will be left in place.
- Upgrade internal dependencies for rustls and compression.

## v0.11.17

- Upgrade internal dependencies of Experimental HTTP/3 to use quinn v0.9
- (wasm) Fix blob url support

## v0.11.16

- Chore: set MSRV in `Cargo.toml`.
- Docs: fix build on docs.rs

## v0.11.15

- Add `RequestBuilder` methods to split and reconstruct from its parts.
- Add experimental HTTP/3 support.
- Fix `connection_verbose` to log `write_vectored` calls.
- (wasm) Make requests actually cancel if the future is dropped.

## v0.11.14

- Adds `Proxy::no_proxy(url)` that works like the NO_PROXY environment variable.
- Adds `multipart::Part::headers(headers)` method to add custom headers.
- (wasm) Add `Response::bytes_stream()`.
- Perf: several internal optimizations reducing copies and memory allocations.

## v0.11.13

- Add `ClientBuilder::dns_resolver()` option for custom DNS resolvers.
- Add `ClientBuilder::tls_sni(bool)` option to enable or disable TLS Server Name Indication.
- Add `Identity::from_pkcs8_pem()` constructor when using `native-tls`.
- Fix `redirect::Policy::limited(0)` from following any redirects.

## v0.11.12

- Add `ClientBuilder::resolve_to_addrs()` which allows a slice of IP addresses to be specified for a single host.
- Add `Response::upgrade()` to await whether the server agrees to an HTTP upgrade.

## v0.11.11

- Add HTTP/2 keep-alive configuration methods on `ClientBuilder`.
- Add `ClientBuilder::http1_allow_obsolete_multiline_headers_in_responses()`.
- Add `impl Service<Request>` for `Client` and `&'_ Client`.
- (wasm) Add `RequestBuilder::basic_auth()`.
- Fix `RequestBuilder::header` to not override `sensitive` if user explicitly set on a `HeaderValue`.
- Fix rustls parsing of elliptic curve private keys.
- Fix Proxy URL parsing of some invalid targets.

## v0.11.10

- Add `Error::url()` to access the URL of an error.
- Add `Response::extensions()` to access the `http::Extensions` of a response.
- Fix `rustls-native-certs` to log an error instead of panicking when loading an invalid system certificate.
- Fix passing Basic Authorization header to proxies.

## v0.11.9

- Add `ClientBuilder::http09_responses(bool)` option to allow receiving HTTP/0.9 responses.
- Fix HTTP/2 to retry requests interrupted by an HTTP/2 graceful shutdown.
- Fix proxy loading from environment variables to ignore empty values.

## v0.11.8

- Update internal webpki-roots dependency.

## v0.11.7

- Add `blocking::ClientBuilder::resolve()` option, matching the async builder.
- Implement `From<tokio::fs::File>` for `Body`.
- Fix `blocking` request-scoped timeout applying to bodies as well.
- (wasm) Fix request bodies using multipart vs formdata.
- Update internal `rustls` to 0.20.

## v0.11.6

- (wasm) Fix request bodies more.

## v0.11.5

- Add `ClientBuilder::http1_only()` method.
- Add `tls::Version` type, and `ClientBuilder::min_tls_version()` and `ClientBuilder::max_tls_version()` methods.
- Implement `TryFrom<Request>` for `http::Request`.
- Implement `Clone` for `Identity`.
- Fix `NO_PROXY`environment variable parsing to more closely match curl's. Comma-separated entries are now trimmed for whitespace, and `*` is allowed to match everything.
- Fix redirection to respect `https_only` option.
- (wasm) Add `Body::as_bytes()` method.
- (wasm) Fix sometimes wrong conversation of bytes into a `JsValue`.
- (wasm) Avoid dependency on serde-serialize feature.

## v0.11.4

- Add `ClientBuilder::resolve()` option to override DNS resolution for specific domains.
- Add `native-tls-alpn` Cargo feature to use ALPN with the native-tls backend.
- Add `ClientBuilder::deflate()` option and `deflate` Cargo feature to support decoding response bodies using deflate.
- Add `RequestBuilder::version()` to allow setting the HTTP version of a request.
- Fix allowing "invalid" certificates with the `rustls-tls` backend, when the server uses TLS v1.2 or v1.3.
- (wasm) Add `try_clone` to `Request` and `RequestBuilder`

## v0.11.3

- Add `impl From<hyper::Body> for reqwest::Body`.
- (wasm) Add credentials mode methods to `RequestBuilder`.

## v0.11.2

- Add `CookieStore` trait to customize the type that stores and retrieves cookies for a session.
- Add `cookie::Jar` as a default `CookieStore`, easing creating some session cookies before creating the `Client`.
- Add `ClientBuilder::http2_adaptive_window()` option to configure an adaptive HTTP2 flow control behavior.
- Add `ClientBuilder::http2_max_frame_size()` option to adjust the maximum HTTP2 frame size that can be received.
- Implement `IntoUrl` for `String`, making it more convenient to create requests with `format!`.

## v0.11.1

- Add `ClientBuilder::tls_built_in_root_certs()` option to disable built-in root certificates.
- Fix `rustls-tls` glue to more often support ALPN to upgrade to HTTP/2.
- Fix proxy parsing to assume `http://` if no scheme is found.
- Fix connection pool idle reaping by enabling hyper's `runtime` feature.
- (wasm) Add `Request::new()` constructor.

## v0.11.0

- Change `multipart` to be an optional cargo feature.
- Remove deprecated methods.

- Update to Tokio v1.0.
- Update to Bytes v1.0.
- Update to hyper v0.14.

## v0.10.10

- Add `tcp_keepalive` option to `blocking::ClientBuilder`.
- Add `multipart::Part::stream_with_length` constructor, to create a streaming part with a known length.
- Add `ClientBuilder::https_only` option, to allow requiring URLs to be `https`.
- Change default `tcp_keepalive` value to be disabled.

## v0.10.9

- Add `rustls-tls-native-roots`, `rustls-tls-webpki-roots`, and `rustls-tls-manual-roots` Cargo features, to configure which certificate roots to use with rustls.
- Add `ClientBuilder::tcp_keepalive()` method to enable TCP keepalive.
- Add `ClientBuilder::http1_writev()` method to force enable or disable vectored writes.
- Add `Error::is_connect()` method to identify if the error is related to connection-establishment.
- Add `blocking::ClientBuilder::brotli()` method.
- Windows: Update default protocol to HTTP for HTTPS system proxies, when a protocol is not specified.
- (wasm) Add support for Cloudflare workers runtime.
- (wasm) Add `ClientBuilder::default_headers()` method.
- (wasm) Add `RequestBuilder::build()` method.

## v0.10.8

- Add `must_use` to `RequestBuilder` and `ClientBuilder`.
- Fix Windows system proxy detection of Fiddler proxies.
- (wasm) Add `headers` method to `RequestBuilder`.
- (wasm) Add `execute` method to `Client`.
- (wasm) Add `TryFrom<http::Request>` for `Request`.
- (wasm) Fix checking for global `window` to work in non-browser environments.
- (wasm) Fix sending of an empty body when not required.

## v0.10.7

- Add `NO_PROXY` environment variable support.
- Add more `Error::{is_request, is_body, is_decode}` getters.
- Add conversion of `reqwest::ClientBuilder` to `reqwest::blocking::ClientBuilder`.
- Add `headers_mut()` to `reqwest::blocking::Response`.
- (wasm) Add `form()`, `query()`, `multipart` and `bearer_auth()` to `RequestBuilder`.

## v0.10.6

- Changed handling of URLs that don't have `http:` or `https:` schemes, returning an error instead.
- Fixed a potential hyper-rustls feature conflict.

## v0.10.5

- Add `ClientBuilder::pool_idle_timeout` option.
- Add `ClientBuilder::pool_max_idle_per_host` option, deprecate `max_idle_per_host`.
- Add `Response::content_length` for WASM target.
- Enable TCP_NODELAY by default.
- Implement `TryFrom<http::Request>` for `blocking::Request`.
- Implement `TryFrom<http::Request>` for `Request`.
  - Removes `From<http::Request>` for `Request`.
  - This is technically a breaking change, but was a mistake. It was not valid to convert from an `http::Request` to a `reqwest::Request` in an infallible fashion. It would panic if the conversion was not possible. Instead, the implementation has been changed to `TryFrom` to indicate it could fail.

## v0.10.4

- Add `trust-dns` optional feature to change DNS resolver.
- Add `bytes()` method to `reqwest::blocking::Response`.
- Add `buffer()` method to `reqwest::blocking::Body`.
- Implement `From<http::Request>` for `reqwest::Request`.

## v0.10.3

- Upgrade internal `rustls` version.

## v0.10.2

- Add Brotli support, enabled with the optional `brotli` feature.
- Add `Client::use_preconfigured_tls(tls_connector)` allowing manual configuration of TLS options.
- Implement `Default` for blocking `Client`, `ClientBuilder`, and `multipart::Form`.
- (wasm) Add `Response::error_for_status()` method.
- (wasm) Add `Response::json()` method.
- (wasm) Implement `Default` for `Client` and `ClientBuilder`.

## v0.10.1

- Add `socks` optional feature to support SOCKS5 proxies.
- Add `RequestBuilder::timeout()` to configure a timeout for a single request, instead of using the client's timeout.
- Add `ClientBuilder::connection_verbose()` option to enable verbose IO logs.
- (wasm) Add `RequestBuilder::fetch_mode_no_cors()` option.
- (wasm) Add `Response::url()` getter method.

## v0.10.0

- Add `std::future::Future` support.
- Add `wasm32-unknown-unknown` support (with fewer features).
- Add ability to pass async `Response` as the `body` of another `Request`.
- Add `Body::as_bytes()` method.
- Add `Response::bytes_stream()` method to get body as an `impl Stream`.
- Add `Request::try_clone()` method.

- Change default `Client` API to async. The previous blocking client API is available at `reqwest::blocking`.
- Change to no longer send a default `User-Agent` header. Add one via `ClientBuilder::user_agent()`.
- Change to enable system/environment proxy detection by default.
- Change `default-tls` feature to only include `ClientBuilder` options that both `native-tls` and `rustls` support.
- Change default feature set to reduce unnecessary dependencies. Most features are disabled by default:
  - `blocking`: The `reqwest::blocking` (synchronous) client API.
  - `cookies`: Cookie store support.
  - `gzip`: Automatic response body decompression.
  - `json`: Request and response JSON body methods.
  - `stream`: `futures::Stream` support.
- Change `Error` internal design, removing several `Error::is_*` inspector methods.
- Change Redirect API:
  - Renamed types to be part of the `redirect` module (for example, `reqwest::RedirectPolicy` is now `reqwest::redirect::Policy`).
  - Removed `loop_detected` and `too_many_redirect` methods from `redirect::Attempt`, replaced with a generic `error` method.
  - The default policy no longer specifically looks for redirect loops (but they should be caught by the maximum limit).

- Fix checking `HTTP_PROXY` environment variable if it the environment is from a CGI script.
- Fix removal of username/password of parsed proxy URL.

- Update `url` to v2.0.
- Update `hyper` to v0.13.
- Update `http` to v0.2.


## v0.9.19

- Add `ClientBuilder::use_sys_proxy()` to enable automatic detect of HTTP proxies configured on the system.
- Add `ClientBuilder::no_proxy()` to disable system proxies. This is the default for 0.9, but will change to detecting system proxies by default in 0.10.
- Add support for streaming request bodies in the async client.
- Add `async::Response::text()` that returns a `Future` of the full body decoded to a `String`.
- Add `Clone` for `Certificate`.

## v0.9.18

- Fix `Cookie` headers to no longer send as percent-encoded (instead, exactly as sent by the server).

## v0.9.17

- Fix `Cookie` headers to not include attributes from the `Set-Cookie` (like `HttpOnly`, `Secure`, etc.)

## v0.9.16

- Add `Response::text_with_charset()` to allow setting the default charset to decode.
- Add `Error::source()` implementation.
- Add `async::ClientBuilder::timeout()` option, will timeout the connect, request, and response body futures.
- Fix gzip + chunked transfer encoding issue preventing connection reuse.
- Fix `RequestBuilder::query()` to not add just `"?"` if the encoded query is empty.
- Fix including new cookie headers when response is a redirect.

## v0.9.15

- Fix sending of "appended" request headers.

## v0.9.14

- Add optional support for SOCKS5 proxies, by enabling the `socks5` cargo feature.
- Add Cookie Store support to `Client`, automatically handling cookies for a session.
- Add `ClientBuilder::cookie_store(enable: bool)` method to enable a cookie store that persists across requests.
- Add `Response::cookies()` accessor that allows iterating over response cookies.
- Fix `Proxy` to check the URL for a username and password.

## v0.9.13

### Fixes

- Fix panic on some invalid `Location` headers during redirects (error is logged and redirect response is returned instead).
- Fix instance when server notices streaming request body is complete before reqwest does.

## v0.9.12

### Features

- Add `ClientBuilder::tcp_nodelay()` to allow disabling Nagle's algorithm.
- Add `ClientBuilder::max_idle_per_host()` to allow reducing the number of idle pooled connections.
- Add `RequestBuilder::bearer_auth()` method to async builder.

### Fixes

- Fix capitalization error in async `RequestBuilder::basic_auth()`.
- Fix ALPN causing issues when using a Proxy.

## v0.9.11

### Features

- Add `multipart::Form::percent_encode_noop()` to allow for servers which don't support percent encoding of parameters.
- Add `ClientBuilder::http1_title_case_headers()` to force request headers to use Title-Case.
- Add `ClientBuilder::connect_timeout()` to allow setting only a connect timeout.

## v0.9.10

### Features

- Add `ClientBuilder::local_address()` to bind to a local IP address.
- Add `Response::error_for_status_ref()` to return an `Error` while borrowing a `Response`.

### Fixes

- Fix `Identity::from_pem` with `rustls-tls` backend when using RSA private keys.

## v0.9.9

### Features

- Add `ClientBuilder::h2_prior_knowledge()` option to force HTTP2.
- Add `Response::content_length()` to get the content-length of a response.
- Enable ALPN h2 with the rustls-tls backend.

## v0.9.8

### Fixes

- Revert default DNS resolver to `getaddrinfo` in a threadpool. There is now a `trust-dns` optional feature to enable the Trust-DNS resolver.
- Detect `Certificate` and `Identity` errors at construction time.

## v0.9.7

### Fixes

- Fix DNS resolver on Android (reverted back to `getaddrinfo`).
- Fix sending unicode `filename`s in `multipart/form-data` requests.

## v0.9.6

### Features

- Add `Proxy::basic_auth` method to support proxy authorization.
- Add `rustls-tls` optional feature to use rustls instead of native-tls.
- Add `try_clone` method to `Request` and `RequestBuilder`.
- Add `reqwest::async::multipart` support, similar to the synchronous API.
- Adds `default-tls-vendored` optional feature to vendor OpenSSL.

### Fixes

- Fix panic from top-level `reqwest::get` if client builder fails to build.
- Removed timeout waiting for `reqwest::Client` runtime to startup.
- Fix `RequestBuilder::headers` to properly append extra headers of the same name.


### Performance

- Replaced DNS threadpool using `getaddrinfo` with a non-blocking DNS resolver.

## v0.9.5

### Features

- Adds `Response::remote_addr()` method to check the address of the connection used.
- Adds `default-tls` crate feature, enabled by default, which allows users to *disable* TLS.

## v0.9.4

### Features

- Adds `percent_encoding_path_segment` and `percent_encoding_attr_char` configuration to `multipart::Form`.

### Fixes

- Reverts `multipart::Form` default percent encoding format to `path-segment`.

## v0.9.3

### Features

- Adds `multipart::Part::bytes()` to create a part of raw bytes.
- Adds constructors for `Response` to help with testing.

### Fixes

- Properly percent-encoding more illegal characters in multipart filenames.
- Ensure timed out requests cancel the associated async task.

## v0.9.2

### Fixes

- Fix panic when `Location` header has UTF-8 characters.

## v0.9.1

### Fixes

- Fix large request bodies failing because of improper handling of backpressure.
- Remove body-related headers when redirect changes a `POST` into a `GET`.
- Reduce memory size of `Response` and `Error` significantly.

## v0.9.0

### Features

- Upgrade to `tokio` 0.1.
- Upgrade to `hyper` 0.12.
- Upgrade to `native-tls` 0.2.
- Add `ClientBuilder::danger_accept_invalid_certs(bool)` to disable
  certificate verification.
- Add `RequestBuilder::bearer_auth(token)` to ease sending bearer tokens.
- Add `headers()` and `headers_mut()` to `multipart::Part` to allow sending
  extra headers for a specific part.
- Moved `request::unstable::async` to `reqwest::async`.

### Fixes

- Fix panicking when passing a `Url` with a `file://` scheme. Instead, an
  `Error` is returned.

### Breaking Changes

- Changed `ClientBuilder::danger_disable_hostname_verification()`
  to `ClientBuilder::danger_accept_invalid_hostnames(bool)`.
- Changed `ClientBuilder` to be a by-value builder instead of by-ref.

  For single chains of method calls, this shouldn't affect you. For code that
  conditionally uses the builder, this kind of change is needed:

  ```rust
  // Old
  let mut builder = ClientBuilder::new();
  if some_val {
      builder.gzip(false);
  }
  let client = builder.build()?;

  // New
  let mut builder = ClientBuilder::new();
  if some_val {
      builder = builder.gzip(false);
  }
  let client = builder.build()?;
  ```
- Changed `RequestBuilder` to be a by-value builder of by-ref.

  See the previous note about `ClientBuilder` for affected code and
  how to change it.
- Removed the `unstable` cargo-feature, and moved `reqwest::unstable::async`
  to `reqwest::async`.
- Changed `multipart::Part::mime()` to `mime_str()`.

  ```rust
  // Old
  let part = multipart::Part::file(path)?
      .mime(mime::TEXT_PLAIN);

  // New
  let part = multipart::Part::file(path)?
      .mime_str("text/plain")?;
  ```
- The upgrade to `hyper` 0.12 means a temporary removal of the typed headers.

  The `RequestBuilder` has simple methods to set headers using strings, which
  can work in most places.

  ```rust
  // Old
  client
      .get("https://hyper.rs")
      .header(UserAgent::new("hallo"))
      .send()?;

  // New
  client
      .get("https://hyper.rs")
      .header("user-agent", "hallo")
      .send()?;
  ```

  To ease the transition, there is a `hyper-011` cargo-feature that can be
  enabled.

  ```toml
  [dependencies]
  reqwest = { version = "0.9", features = ["hyper-011"] }
  ```

  And then usage:

  ```rust
  client
      .get("https://hyper.rs")
      .header_011(reqwest::hyper_011::header::UserAgent::new("hallo"))
      .send()?;
  ```


## v0.8.8

- Fix docs.rs/reqwest build.

## v0.8.7

### Fixes

- Send an extra CRLF at the end of multipart requests, since some servers expect it.
- Removed internal dependency on `tokio-proto`, which removed unsafe `small-vec`
  dependency.

## v0.8.6

### Features

- Add `RedirectAttempt::status` to check status code that triggered redirect.
- Add `RedirectPolicy::redirect` method publicly, to allow composing policies.

## v0.8.5

### Features

- Try to auto-detect encoding in `Response::text()`.
- Add `Certificate::from_pem` to load PEM encoded client certificates.
- Allow unsized types in `query`, `form`, and `json`.
- Add `unstable::async::RequestBuilder::query`, mirroring the stable builder method.

## v0.8.4

### Features

- Add `RequestBuilder::query` to easily adjust query parameters of requests.

## v0.8.3

### Features

- Upgrades internal log crate usage to v0.4

## v0.8.2

### Fixes

- Enable hyper's `no_proto` config, fixing several bugs in hyper.

## v0.8.1

### Features

- Add `ClientBuilder::default_headers` to set headers used for every request.
- Add `async::ClientBuilder::dns_threads` to set number of threads use for DNS.
- Add `Response::text` as shortcut to read the full body into a `String`.
- Add `Response::copy_to` as shortcut for `std::io::copy`.

## v0.8.0

### Features

- Client TLS Certificates (#43)
- GZIP decoding has been added to the **async** Client (#161)
- `ClientBuilder` and `RequestBuilder` hold their errors till consumed (#189)
- `async::Response::body()` now returns a reference to the body instead of consuming the `Response`
- A default timeout for `reqwest::Client` is used set to 30 seconds (#181)

### Breaking Changes

- `Client::new` no longer returns a `Result`.

  To handle any panics that come from `Client::new`, the builder can be used instead.
- `ClientBuilder` and `RequestBuilder` hold their errors till consumed (#189).

  This means a bunch of `?` will be going away, but means using the builders will be far easier now. Any error encountered inside the builders will now be returned when the builder is consumed.

  To get errors back immediately, the `Request` type can be used directly, by building pieces separately and calling setters.
- `async::Response::body()` now returns a reference to the body instead of consuming the `Response`.
- A default timeout for `reqwest::Client` is used set to 30 seconds (#181)

  For uses where the timeout is too short, it can be changed on the `ClientBuilder`, using the `timeout` method. Passing `None` will disable the timeout, reverting to the pre-0.8 behavior.

## v0.7.3

### Features

- `Proxy::custom(fn)` to allow dynamically picking a proxy URL

### Fixes

- fix occasional panic when program exits while `Client` or `Response` are dropping.

## v0.7.2

### Fixes

- fix a panic when redirecting and a `Authorization<Basic>` header was added (https://github.com/seanmonstar/reqwest/commit/cf246d072badd9b31b487e7a0b00490e4cc9584f)
- fix redirects so that a GET will follow 307/308 responses (https://github.com/seanmonstar/reqwest/commit/2d11a4bd7167e1bf3a35b62f5aeb36d5d294e56e)

## v0.7.1

### Fixes

- fix remove accidental `println`s in the sending of a body
- some documentation improvements

## v0.7.0

### Features

- Proxy support (#30)
- Self-signed TLS certificates (#97)
- Disabling TLS hostname validation (#89)
- A `Request` type that can be used instead of the `RequestBuilder` (#85)
- Add `Response::error_for_status()` to easily convert 400 and 500 status responses into an `Error`  (#98)
- Upgrade hyper to 0.11
  - Synchronous `Client` remains.
  - Timeouts now affect DNS and socket connection.
  - Pool much better at evicting sockets when they die.
  - An `unstable` Cargo feature to enable `reqwest::unstable::async`.
- A huge docs improvement! 

### Fixes

- Publicly exports `RedirectAction` and `RedirectAttempt`
- `Error::get_ref` returns `Error + Send + Sync`

### Breaking Changes

- hyper has been upgraded to 0.11, so `header`, `StatusCode`, and `Method` have breaking changes.
- `mime` has been upgraded to 0.3, with a very different API.
- All configuration methods have been removed from the `Client`, and moved to the `ClientBuilder`.
- The `HttpVersion` type was completely removed.
- `Error::cause()` now returns `Error::get_ref().cause()`.
- All methods on `Client` that start a `RequestBuilder` now return a `Result` immediately, instead of delaying the URL parse error for later.
- The `RequestBuilder` methods all take `&mut self`, instead of moving the builder, and return `&mut Self`. (This shouldn't actually affect most people who are building a request in a single chain.)
- `Response::status()` returns a `StatusCode` instead of `&StatusCode`.

## v0.6.2

### Features

- adds `Client::referer(bool)` option to disable setting the `Referer` header during redirects (https://github.com/seanmonstar/reqwest/commit/bafcd7ae6fc232856dd6ddb8bf5b20dbbbfe0bc9)

### Fixes

- fixes filtering sensitive headers during redirects (https://github.com/seanmonstar/reqwest/issues/10)
- fixes sending of the Referer to an HTTP site when coming from HTTPS, and removes username and fragment explicitly (https://github.com/seanmonstar/reqwest/commit/d8696045b4c6bc4d9e33789cff6a9e1fa75462d7)
- documentation updates

## v0.6.1

### Features

- adds `Error::get_ref` to get the underlying error that may have occurred. Includes a `'static` bounds, which allows for downcasting (as opposed to `Error::cause`).

## v0.6.0

### Features

- Upgraded to serde `1.0`
- Added a `url` [method](https://docs.rs/reqwest/0.6.0/reqwest/struct.Error.html#method.url) to `Error`, which returns a possible associated `Url` that occurred with this error.
- Added `req.basic_auth(user, optional_pass)` [method](https://docs.rs/reqwest/0.6.0/reqwest/struct.RequestBuilder.html#method.basic_auth) to ease using `Basic` authentication.

### Breaking Changes

- The publicly exposed peer dependency serde was upgraded. It is now `serde@1.0`. Mismatched version will give a compiler error that a serde trait is not implemented.
- `Error` is no longer an `enum`, but an opaque struct. Details about it can be checked with `std::error::Error::cause()`, and methods on `reqwest::Error` include `is_http()`, `is_serialization()`, and `is_redirect()`.
- `RedirectPolicy::custom` receives different arguments, and returns different values. See the [docs](https://docs.rs/reqwest/0.6.0/reqwest/struct.RedirectPolicy.html#method.custom) for an example.

## v0.5.2

### Fixes

- fix panic with Gzip decoder on an empty body (https://github.com/seanmonstar/reqwest/issues/82)

## v0.5.1

### Features

- add `Clone` implementation for `Client`

## v0.5.0

### Features

- Automatic GZIP decoding: By default, `Client` will try to decode any responses that appear to be gzip encoded (based on headers). This can be disabled via `client.gzip(false)` (https://github.com/seanmonstar/reqwest/commit/ab5e477a123319efd4b17f3666b41b44ec244bee)
- Specify a timeout for requests using `client.timeout(duration)`. (https://github.com/seanmonstar/reqwest/commit/ec049fefbae7355f6e4ddbbc7ebedcadb30e1e04)
- Request bodies with a known length can be constructed with `Body::sized()` (https://github.com/seanmonstar/reqwest/commit/82f1877d4b6cba2fac432670ec306160aee5c501)
- Add `Client.put`, `Client.patch`, and `Client.delete` convenience methods (https://github.com/seanmonstar/reqwest/commit/c37b8aa0338ac4142763d206c6df79856915056d, https://github.com/seanmonstar/reqwest/commit/4d6582d22b23c27927e481a9c8a83ad08cfd1a2a, https://github.com/seanmonstar/reqwest/commit/a3983f3122b2d1495ea36bb5a8fd019a7605ae56)
- Add `reqwest::mime` (https://github.com/seanmonstar/reqwest/commit/0615c6d65e03ba9cb5364169c9e74f4f2a91554b)

### Breaking Changes

The only breaking change is a behavioral one, all programs should still compile without modification. The automatic GZIP decoding could interfere in cases where a user was expecting the GZIP bytes, either to save to a file or decode themselves. To restore this functionality, set `client.gzip(false)`. 

## v0.4.0

- updated to serde 0.9

## v0.3.0

- updated to hyper 0.10

## v0.2.0

### Features
- add `Response.json()` method (https://github.com/seanmonstar/reqwest/commit/2d10ecc99e2aaed66616294baaf65380b446e1c6)
- add `RedirectPolicy` (https://github.com/seanmonstar/reqwest/commit/e92b3e862a1a94c0b4173a7d49a315bc121da31e)
- set an `Accept: */*` header by default if no `Accept` header is set (https://github.com/seanmonstar/reqwest/commit/559ae8011a2c098f4fe1821ec1d3444a46f4bf5e)
- add support for 307 and 308 redirects (https://github.com/seanmonstar/reqwest/commit/a54447c1d9c75dab639333265f51a91a43e99c2e)
- implement `Sync` for `Client`, and `Send` for `RequestBuilder` and `Response` (https://github.com/seanmonstar/reqwest/commit/d18a53b3fcc81c4a60875755c8e95d777a343319)
- implement `Send` for `Error` (https://github.com/seanmonstar/reqwest/commit/20b161096e67d22c962e69b2656ae9741ac73c25)
- implement `std::fmt::Debug` for all public types (https://github.com/seanmonstar/reqwest/commit/d624b0ef29020c6085ec94651a990f58ccd684e2)

### Breaking Changes
- `Error::Serialize` now has a `Box<StdError + Send + Sync>` instead of `Box<StdError>`
- `RequestBuilder` no longer has an associated lifetime (was `RequestBuilder<'a>`)
