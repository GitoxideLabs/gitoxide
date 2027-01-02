# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## v0.2.0 (2027-01-02)

### Documentation

- <csr-id-9af618d7f60db48e1eb1b50cb919455f223eece7/> give `daemon` and `asynchronous` one summary each
  `rustdoc` joins documentation from where a module is declared with
  documentation in its own file, without a paragraph break. The pages of
  `daemon` and `server::asynchronous` therefore opened with two
  overlapping summaries. Combine them in each module's own file, with
  details in separate paragraphs.

### Bug Fixes

- <csr-id-fbf0e0e8a4ba33cde50ce27248ad1a9751932f9a/> use event scope for recursive worktree notifications
  <!-- agent -->
  Git interprets directory candidates as subtree invalidations. Avoid sending
  them for redundant directory metadata changes when the monitor already receives
  child events. Preserve file candidates of unknown type and coarse parent hints,
  including polling at the root.
- <csr-id-f4b66dfbfbb9c6513a5ada1046729fde25556137/> recognize busy Windows daemons without waiting
  <!-- agent -->
  Starship probes the daemon before choosing a prompt status deadline. A
  client occupying the daemon's single named-pipe instance caused that
  probe to wait up to five seconds or report a running daemon as absent.
  
  Try the Windows connection once and treat a busy pipe as an active
  daemon. Cover the case with a client holding the only instance open.
- <csr-id-cab1c1fb1758ad371347fe1994ce2e363a028ac5/> avoid duplicate module doc on `server`
  `gix-fsmonitor/src/lib.rs` had an outer `///` doc comment on
  `pub mod server;` alongside inner `//!` docs inside `server/mod.rs`.
  Concatenating them duplicated the module summary on `docs.rs` and caused
  ``[`Handle`](crate::server::Handle)`` to fail
  `rustdoc::redundant-explicit-links` on nightly while bare ``[`Handle`]``
  failed to resolve on stable.
  
  Drop the duplicate outer doc comment on `pub mod server;` and simplify
  the intra-doc link in `server/mod.rs` to ``[`Handle`]``.
- <csr-id-fe35dfc7d02bc4453d04185ae0c253caee47ab13/> declare Rust 1.95 as the minimum supported version
  `gix-fsmonitor` declared `rust-version = "1.88"`, but it needs Rust
  1.95, even with default features. Its `gix-packetline` 0.24.2
  dependency requires 1.95, as does `faster-hex` 2.1.0, which
  `gix-packetline` pulls in. With Rust 1.88,
  `cargo check --locked -p gix-fsmonitor` fails before compiling
  anything, naming those two packages. With `--all-features` the list
  grows to include `gix-notify`, `gix-parallel`, `gix-lock`, `gix-fs`,
  `gix-tempfile` and `parking_lot`. With Rust 1.95.0 it succeeds with
  default features and with `server`, `daemon` and `--all-features`.
  
  `gix-fsmonitor-daemon` declared 1.88 too, and needs 1.95 through `gix`
  and many of its plumbing dependencies. It is raised here as well. It
  has not yet been released, so only `gix-fsmonitor` gets a changelog
  entry.
  
  Both crates were added with 1.88 in 9a84a31eb6 and 2a13881fd3 (#3191),
  on top of 945b52aa30 (#3211), which had already raised
  `gix-packetline` to 1.95. `gix-notify` came from the same PR with the
  same mismatch, fixed in a842ab96ca (#3350).
  
  The mismatch shipped: `gix-fsmonitor` 0.1.0 was released in 541b4db0a5
  with `rust-version = "1.88"`, alongside `gix-packetline` 0.24.2, which
  requires 1.95.
  
  No check caught this because neither crate has a `qa.msrv`
  declaration. Builds through `gix`, which declares 1.95, were never
  affected.
- <csr-id-36f9ef04b6a65eec23b35cca62444ab5d038692f/> isolate Windows I/O between async IPC connections
  <!-- agent -->
  The async frontend timed out querying its ready endpoint immediately
  after a connect-and-close probe. The reused Tokio server pipe carried
  the previous client's EOF and disconnected-read state into the new
  exchange. The native interoperability test reproduced the timeout on
  each of five consecutive Windows runs.
  
  Use the existing native server loop for both Windows frontends. Its
  single pipe instance completes or cancels each overlapped operation
  before accepting the next client. Await worker readiness and completion
  through Tokio and keep the native join off the executor. Bound Windows
  synchronization by the remaining exchange deadline. Git's Windows
  Simple IPC listener also disconnects the client after each exchange;
  the endpoint name, framing and access policy remain compatible.
  
  Exercise probes around real queries, keep the reactor running during
  blocking test teardown, and verify the public async server with a
  restricted native client. Both crates' all-feature suites passed on
  Windows, including under coverage instrumentation, and on WSL Linux.
- <csr-id-1b343c1d94068e332bf1a2b78b6905e11b044d74/> skip delivery fences for full-scan replies
  <!-- agent -->
  A stalled delivery fence could make each queued client wait a full fence
  timeout even when their tokens already required a full scan. Check whether
  the journal retains the requested token before fencing. The client's full
  scan follows the reply, so pending notifications can be recorded after
  the returned token. A timed-out or busy fence invalidates earlier tokens
  and keeps healthy watches available for a query with a fresh token.
  
  On macOS, `FSEventStreamFlushSync()` could run past the deadline even
  after the callback had delivered the marker. Wait for normal callback
  delivery and reject expired requests before creating a marker.
- <csr-id-83774b70f2bf207299b5195e45120c19009a2714/> a cancelled Unix startup never binds the endpoint after its lock frees
  A timed-out spawn drops its Handle, which sets the stop flag, but the
  blocking bind worker kept retrying the startup lock without reading it.
  When a replacement bound and shut down between retries, the cancelled
  worker took the lock and bound the vacant socket, so an endpoint stayed
  owned after both servers were gone. The worker now checks cancellation
  under the startup lock, before probing or binding, and returns
  Interrupted, releasing the lock.

### Changed (BREAKING)

- <csr-id-372b0e69b3a77c5b5d90a8a83d639fd2c16ab748/> require absolute paths for native monitor operations
  <!-- agent -->
  Resolving an endpoint relative to the process working directory can select
  a different socket after a directory change. Share physical roots within
  the monitor context and never follow the socket leaf.
  
  Anchor relative notification arguments once at the CLI boundary. Reuse
  native spellings within each watch registration, but revalidate them on
  replacement so retargeted links are observed.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 31 commits contributed to the release over the course of 40 calendar days.
- 41 days passed between releases.
- 9 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Merge pull request #3469 from krlvi/windows-notify-neighbours ([`c9f18db`](https://github.com/GitoxideLabs/gitoxide/commit/c9f18dbd4e92c8c867b7eeb2cd2889b12caba4ad))
  - Use event scope for recursive worktree notifications ([`fbf0e0e`](https://github.com/GitoxideLabs/gitoxide/commit/fbf0e0e8a4ba33cde50ce27248ad1a9751932f9a))
  - Merge pull request #3391 from GitoxideLabs/include-order ([`4f32397`](https://github.com/GitoxideLabs/gitoxide/commit/4f323975695616ac9639da4fb3a72ddc87d6c4a8))
  - Require absolute paths for native monitor operations ([`372b0e6`](https://github.com/GitoxideLabs/gitoxide/commit/372b0e69b3a77c5b5d90a8a83d639fd2c16ab748))
  - Merge pull request #3422 from EliahKagan/claude/undoubled-module-docs ([`47eca4e`](https://github.com/GitoxideLabs/gitoxide/commit/47eca4ec75fb346c06549b38ba644ff312f7c5ea))
  - Give `daemon` and `asynchronous` one summary each ([`9af618d`](https://github.com/GitoxideLabs/gitoxide/commit/9af618d7f60db48e1eb1b50cb919455f223eece7))
  - Merge pull request #3375 from GitoxideLabs/tmp/zed-blame-status-streaming ([`cac542e`](https://github.com/GitoxideLabs/gitoxide/commit/cac542efa4845b47c3c72d5d725eec069eb840e8))
  - Recognize busy Windows daemons without waiting ([`f4b66df`](https://github.com/GitoxideLabs/gitoxide/commit/f4b66dfbfbb9c6513a5ada1046729fde25556137))
  - Accept macOS peer-close errors in the fsmonitor timeout test ([`f4eb59b`](https://github.com/GitoxideLabs/gitoxide/commit/f4eb59b3eb7b41900cebe1dddcf262de665aeb83))
  - Merge pull request #3378 from EliahKagan/copilot/run-ci/ci-document-features-docs ([`1eaf16a`](https://github.com/GitoxideLabs/gitoxide/commit/1eaf16a318cb300cbbea6d510b08510ed938d721))
  - Avoid duplicate module doc on `server` ([`cab1c1f`](https://github.com/GitoxideLabs/gitoxide/commit/cab1c1fb1758ad371347fe1994ce2e363a028ac5))
  - Merge pull request #3212 from GitoxideLabs/status-streaming ([`ce69d0e`](https://github.com/GitoxideLabs/gitoxide/commit/ce69d0ef3d62955012c820bcc4f0399ce70df8b1))
  - Run missing feature-gated tests in QA ([`aae0af8`](https://github.com/GitoxideLabs/gitoxide/commit/aae0af872873d9a4d0fad910b5ef734a16e67828))
  - Merge pull request #3358 from EliahKagan/claude/fix-gix-fsmonitor-rust-version ([`e3659d8`](https://github.com/GitoxideLabs/gitoxide/commit/e3659d8bf5e0091dd5afd9005de211427417d12f))
  - Declare Rust 1.95 as the minimum supported version ([`fe35dfc`](https://github.com/GitoxideLabs/gitoxide/commit/fe35dfc7d02bc4453d04185ae0c253caee47ab13))
  - Merge pull request #3357 from GitoxideLabs/flaky-ci-fix ([`86fdd7e`](https://github.com/GitoxideLabs/gitoxide/commit/86fdd7e03275acacbb5b2ded4622cee0608b640c))
  - Accept macOS peer closure in the fsmonitor timeout test ([`7f70f1d`](https://github.com/GitoxideLabs/gitoxide/commit/7f70f1d56ada1ecd6ae2f8d9f14fdd9981b52d7c))
  - Wait for incremental fsmonitor replies after startup ([`0fd947a`](https://github.com/GitoxideLabs/gitoxide/commit/0fd947aa5be7473324fdab396f3069b61227b392))
  - Merge pull request #3347 from GitoxideLabs/stabilize-notify ([`0805ff2`](https://github.com/GitoxideLabs/gitoxide/commit/0805ff2d74a89ab207106cbfbd483e2445c46d6d))
  - Stabilize fsmonitor idle timeout integration tests ([`7eafd93`](https://github.com/GitoxideLabs/gitoxide/commit/7eafd932817efddb85c0abdf752169f294d4765d))
  - Isolate Windows I/O between async IPC connections ([`36f9ef0`](https://github.com/GitoxideLabs/gitoxide/commit/36f9ef04b6a65eec23b35cca62444ab5d038692f))
  - Merge pull request #3339 from GitoxideLabs/update-deps ([`f00f26c`](https://github.com/GitoxideLabs/gitoxide/commit/f00f26c252b1d2fd34e05c6b64cda9011e185e37))
  - Upgrade Windows-specific dependencies ([`ecd4606`](https://github.com/GitoxideLabs/gitoxide/commit/ecd4606e82d904c63c466e90fbec627be76cd4ce))
  - Merge pull request #3332 from GitoxideLabs/windows-junctions ([`eb52b2c`](https://github.com/GitoxideLabs/gitoxide/commit/eb52b2c9ee9a8ac1ecaa567e5ed3e2991b9d90ac))
  - Make the injected fsmonitor lifecycle test deterministic ([`e3a561c`](https://github.com/GitoxideLabs/gitoxide/commit/e3a561cc66e8a4229e93a97afb68e4656ea0dd06))
  - Merge pull request #3257 from Mbd06b/fsmonitor-startup-and-fence-races ([`6fc47a4`](https://github.com/GitoxideLabs/gitoxide/commit/6fc47a467408950c3531aed3744138ed609da0a2))
  - Review ([`5442e56`](https://github.com/GitoxideLabs/gitoxide/commit/5442e5645fe8b2053553f22b441c65ca79c10027))
  - Skip delivery fences for full-scan replies ([`1b343c1`](https://github.com/GitoxideLabs/gitoxide/commit/1b343c1d94068e332bf1a2b78b6905e11b044d74))
  - A cancelled Unix startup never binds the endpoint after its lock frees ([`83774b7`](https://github.com/GitoxideLabs/gitoxide/commit/83774b70f2bf207299b5195e45120c19009a2714))
  - Merge pull request #3242 from bharathvbcr/fix/status-iter-interrupt ([`883fd8b`](https://github.com/GitoxideLabs/gitoxide/commit/883fd8b89a43e947bc1f9f9ee513d86286ad7209))
  - Merge pull request #3151 from GitoxideLabs/report ([`2f9654e`](https://github.com/GitoxideLabs/gitoxide/commit/2f9654ef6058482fa8ad17da4a86bcb998ba02ad))

</details>

## v0.1.0 (2026-11-22)

### New Features

- <csr-id-9a84a31eb6265c80257e9f60a01972a6f0274b49/> add clients and an embeddable filesystem monitor server
  All docs changed to mention their parameters in the doc string.
  Client and hook APIs were altered a bit to make it more flexible. It's interesting
  that Git doesn't allow overriding the daemon, as it's only executing hooks, i.e.
  the user cannot control the server start command which is a bit of a miss. Our client-API
  allows overriding it though.
  
  The server is pretty straightforward, and I mildly improved the IPC function to make clear
  what it can actually do.
  
  Rubber-stamped all tests after perusing them.
  
  <!-- agent -->
  Git clients and long-running applications need filesystem-monitor protocol
  support independently of repository discovery and process management. Add
  `gix-fsmonitor` with hook v1/v2 clients, native daemon clients, and an optional
  application-owned server behind the `server` feature.
  
  Serve bounded token history over Git's Simple IPC protocol using Unix sockets
  or Windows named pipes. Register complete raw worktree coverage before
  readiness, synchronize queries with native fences or ordered Windows cookies,
  and require full verification after loss or expired tokens. Each worktree
  owns its endpoint and watch lifetime; owned shutdown and optional idle expiry
  release the service. Keep coverage independent of a client's index and ignores.
  
  The server accepts injected event sources and defaults to `gix-notify`.
  Drain ready Windows completions atomically before exposing synchronization
  cookies, bounding completion count, bytes, and elapsed time so incomplete
  bursts cannot certify incremental results. Cover native path aliases and
  fences alongside protocol, client, journal, recovery, and ownership tests.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release over the course of 6 calendar days.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 14 crates ([`541b4db`](https://github.com/GitoxideLabs/gitoxide/commit/541b4db0a59644b617a8b706b83af23e0b17f7f3))
  - Release gix-error v0.5.3, gix-macros v0.2.2, gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 44 crates ([`df27410`](https://github.com/GitoxideLabs/gitoxide/commit/df27410adf06a49413eb84b9d6bc0a633ff94b78))
  - Merge pull request #3028 from GitoxideLabs/repo-sharing-permissions ([`a77e8d4`](https://github.com/GitoxideLabs/gitoxide/commit/a77e8d4170486d8c098faa58ab0774b1eb2a2e85))
  - Merge pull request #3191 from GitoxideLabs/notify-and-more ([`ab7c5dc`](https://github.com/GitoxideLabs/gitoxide/commit/ab7c5dc0596943b42fe9294813a8cdc0383c403a))
  - Add clients and an embeddable filesystem monitor server ([`9a84a31`](https://github.com/GitoxideLabs/gitoxide/commit/9a84a31eb6265c80257e9f60a01972a6f0274b49))

</details>
