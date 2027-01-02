# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## v0.2.0 (2027-01-02)

### Documentation

- <csr-id-cb9db1e4e96ab2365447a2c3b4e38b4886edb223/> give `asynchronous` a single summary
  `rustdoc` joins documentation from where a module is declared with
  documentation in its own file, without a paragraph break. The page
  therefore opened with two overlapping summaries. Combine them, leaving
  the queue to the later paragraph that already describes it.

### New Features

- <csr-id-841c654247aed4a760f05f76633660b81aab91b8/> batch initial registrations in a shared watch pool
  <!-- agent -->
  Registering repositories one at a time can invalidate the status
  baselines of earlier subscribers each time the pool changes coverage.
  Callers that know the initial set can wait until all monitors have
  registered before reading status.
  
  Use `WatchPool::defer_registrations()` to collect watches through a
  batch's pool handle. Finishing or dropping the batch installs the
  combined watches once per backend. Existing subscriptions stay live.
  New subscribers receive no events while pending, so their first scan
  after installation must cover changes made during registration.
  
  Have `gix watch status --pool shared` register all explicitly selected
  roots before taking their initial snapshots. On a 19-repository macOS
  fixture this reduced full scans from 37 to 19. All 19 subsequent edits
  were reported.
  
  Test independent delivery, deferred wakeups, replaced and dropped
  subscriptions, and a root disappearing before installation.
- <csr-id-68e1922f29e88b6531d08d1f3447bf8d253870db/> watch individual file names across platforms and async runtimes
  <!-- agent -->
  Settings files can be absent at startup and editors can replace them
  on save. GitButler needed its own async bridge to use the macOS vnode
  watcher after directory notifications proved unreliable in CI.
  
  Expose `new_for_files()` and pooled file subscriptions through the
  existing async owner. Keep vnode delivery on macOS and follow the
  nearest existing parents elsewhere. Rebind after topology changes
  and report the original name for edits through symlinks.
  
  Honor `BackendMode` for file watches, including mixed native and
  polled paths. Poll only the requested names so a missing file does
  not require scanning its surrounding directory.
- <csr-id-d9b3a4c15d1878f9eec5da017c9b3604acbf542d/> batch subscription cleanup with `WatchPool::defer_removals()`
  <!-- agent -->
  Re-ignoring a directory full of nested repositories in `gix watch status`
  drops several subscriptions per repository. Each drop rebuilt the union of
  all remaining paths, including path comparisons and filesystem probes. The
  Instruments trace spent 6.72 of 7.09 sampled seconds in `replace_union()`.
  
  Remove routes immediately and let a short-lived guard coalesce physical
  updates across owners, including macOS file subscriptions. Replacements
  still install the current union immediately. The outermost guard flushes
  any outstanding removals and reports registration failures to subscribers.
  
  Exercise nested guards with a surviving polling subscriber and verify that
  the batch advances its generation only once.
- <csr-id-92cb5a43c30e75d6ced01c58d7c1685da14e050d/> update nested inotify watches without restarting the stream
  <!-- agent -->
  Moving one untracked directory out of a WebKit checkout interrupted
  coverage for unrelated paths and forced every subscriber to rebuild
  its baseline. Inotify keeps watching moved inodes, so continuing to
  route their events under the old names could also report stale paths.
  
  Retire the old subtree on the reader thread and observe incoming names
  through their watched parents. Restore explicit shallow registrations
  directly and enumerate incoming trees for recursive watches. Reject
  descriptor reuse because writes racing removal can arrive even after
  `IN_IGNORED`. Keep recovery for gaps in parent coverage, lost roots,
  mount changes and native queue overflow.
  
  Support `Watcher::try_add_subtrees()` and `Watcher::try_remove_subtree()`
  on Linux. Roll back failed additions and retain narrower registrations
  needed by other `WatchPool` subscribers. Leave routing unlocked while
  the worker finishes pending publications.
  
  Share the queue and generation tests with macOS and exercise rapid
  moves, recreation, overlapping subscriptions and delivery fences.
- <csr-id-862e9d3ba2cc13ed7461b996b6951bc5ad7b179e/> maintain nested directory watches incrementally on Windows
  <!-- agent -->
  In large checkouts such as WebKit, creating or renaming one untracked
  directory could force `gix watch status` to scan the entire worktree.
  Replacing the watch set discarded queued events, and a disappearing
  child could trigger recovery before the monitor reconciled its watches.
  
  Arm new reads on the existing completion port before retiring old ones.
  Keep cancelled reads alive until completion and verify the identities of
  covering directories, including those shared by pooled subscribers.
  Use retained parent reads to detect returning children and remember
  immediate directory names to narrow invalidations for vanished paths.
  
  Share the macOS subtree tests with Windows, exercise cancellation and
  registration failures, and compare incremental snapshots with full
  status after moves, replacements and deletions.
- <csr-id-90b8d94a1d9286fc667ab17ddad4c61098302b3b/> update nested watches without restarting FSEvents
  <!-- agent -->
  Moving an untracked directory out of a large checkout and back could
  force a full status scan in `gix watch status`. Replacing the watch set
  discards queued events for unrelated paths, even when the FSEvents
  stream already covers the entire checkout.
  
  Update the filter in place beneath retained roots, including shallow
  watches. After `Watcher::try_add_subtrees()` succeeds, callers need only
  scan the newly covered subtrees. When a `WatchPool` subscriber removes
  a recursive watch, keep any narrower watches that other subscribers
  still need. Both operations preserve the generation and queued events.
  
  Expose `try_add_subtrees()` and `try_remove_subtree()` on every platform.
  If the backend cannot make the change in place, return `false` without
  changing coverage so callers can fall back to `replace()`.
- <csr-id-e76fa5a526fbb0e9612876f3cbfcfb1ac70995b0/> install multiple subscriptions together with `WatchPool::watchers()`
  <!-- agent -->
  Starting a monitor over sibling checkouts used to replace the physical
  watch set for each new subscriber. The earlier subscribers received
  rescans before the caller could establish their initial baselines.
  
  Resolve all requested paths before updating the pool. Install the union
  once with all new subscribers marked as replacing, keeping loss visible
  to existing subscribers. Roll back the group together if registration
  fails. Exercise baseline delivery, event routing and invalid input.
- <csr-id-6986acb18a22ad5bec7b80397b3ef184e92fbabb/> share macOS file watches with `WatchPool::watcher_for_files()`
  <!-- agent -->
  Many checkouts can depend on the same global ignore file. Each standalone
  vnode watcher would allocate another worker and descriptors, even when
  the file does not exist yet.
  
  Share one vnode worker independently of FSEvents. Keep the requested
  names intact so the backend can follow creation and symlink retargeting.
  Route events by exact name and retain separate queues. Test registration
  of absent names, duplicate subscribers and unrelated paths.
- <csr-id-3910ce246ee0e441c82d5dd02fa07539ceb8b288/> share filesystem watches with `WatchPool`
  Went through it extra quickly as the WatchPool is only used
  in Zed right now. The rest of the changes here should be no more
  than refactoring to share some more logic.
  
  <!-- agent -->
  A checkout scanner and a Git monitor can watch overlapping paths. Reuse
  physical coverage between them, with a separate bounded event queue for
  each sync or async subscriber. Route events by path and tell existing
  subscribers to rescan when the physical watch set changes.
  
  On macOS, a subscriber can remove a logical subtree under a retained
  recursive root while keeping the FSEvents stream and queued events.
  
  Exercise routing and coverage reuse with both native and polling
  backends. Modify files created before registration to avoid kqueue
  topology recovery, and backdate them so polling detects the writes.
- <csr-id-68bb142f538deac6f3e151e43c03a9b4448acfb1/> allow native and polling watches to coexist
  <!-- agent -->
  An editor can watch a local checkout and a remote mount through the same
  watcher. In `BackendMode::Auto`, one polling-only root previously switched
  the entire watch set to polling, losing native delivery for unrelated paths.
  
  Select a backend per effective root. If a requested path needs polling, poll
  its covering recursive root and keep disjoint local roots native. Both
  backends publish to the same queue; delivery fences and coverage verification
  remain native-only.
- <csr-id-394ea7aee1d657fdb3f0a2f7b73176dcd609835d/> watch individual file paths on macOS
  <!-- agent -->
  Applications tracking a few files, such as a global Git ignore file,
  can otherwise give FSEvents a recursive native root for the entire
  parent directory. Unrelated activity under that root can trigger a
  rescan even when the application only needs changes to a single name.
  
  Add `Watcher::new_for_files()` for nonrecursive vnode watches. Report
  events at the requested name and reconcile the binding after atomic
  replacement, symlink retargeting, or an ancestor move. For a missing
  path, watch its nearest existing parent shallowly and recheck identities
  periodically. Keep the FSEvents delivery fence on directory watchers.
  
  Retry registration a bounded number of times when a binding changes
  mid-registration. Persistent races and other errors use the existing
  loss path. Cover unrelated nested deletions, missing names, replacement,
  symlinks, and ancestor moves in the native tests.
- <csr-id-c2a0169dff8b8491bc9cf78e9a2488520edcc7b2/> expose watcher readiness in synchronous builds
  <!-- agent -->
  A synchronous status monitor needs to inspect pending notifications to
  schedule work without consuming events, loss or diagnostics. Make
  `Watcher::is_ready()` available without the `async` feature.

### Bug Fixes

- <csr-id-0f9f9f69b062e64356acfb3a49ba993a6d984abc/> use Windows name flags to disambiguate vanished entries
  <!-- agent -->
  A tilde is neither required nor sufficient for a DOS alias. NTFS accepted a
  manually assigned PLAIN.TXT alias, and reports unspecified spellings on rename.
  Request full directory information dynamically, falling back per handle when
  unsupported.
  
  Keep proven names, including those that cannot fit 8.3. Never let a replacement
  resolve a departed name. Widen unresolved aliases to the nearest certain parent
  so watching a long name cannot silently miss the change.
  
  Only trust ordinary directory attributes on modifications: a new symlink can be
  reported before the reparse bit is set. Exercise native and legacy decoding and
  use an unambiguous sibling name in the cross-backend topology test.
- <csr-id-48ee8333107015a5205760769b79f377ed2e5cd0/> report the name of a deleted or renamed entry on Windows
  Windows reports a path with the names that were used to open it, which can be
  8.3 aliases like `LONGNA~1.TXT`. `gix-notify` expands them, but that only works
  while the entry exists. A name that was gone by then might have been an alias,
  so a `Modify` event for its whole parent directory was reported instead. This
  happened for each file that was deleted or renamed. Consumers couldn't tell which
  entry was affected, and had to assume that all of them were.
  
  In GitButler, a database is next to files that it watches with
  `RepositoryMonitor`. Closing the database deletes its `-wal` file, which looked
  like a change to all of the watched files and made the application reload in a
  loop.
  
  The aliases that NTFS generates contain a `~`, so names without one are now
  reported as they are, like on other platforms. Names with a `~` still widen to
  the parent. Other aliases, as set by `fsutil file setshortname`, are no longer
  recognized once the entry is gone. Git's own listener doesn't expand the names of
  deleted entries either.
- <csr-id-09c6d7cd3a365351cb891adfe0f2e0f76b82db3a/> preserve pooled watches when independent roots change
  <!-- agent -->
  Adding or removing one repository in GitButler could make every other
  repository in the pool rescan, even when their paths were unchanged.
  Keep their registrations, queued events and generations intact.
  
  Use one FSEvents stream per outermost directory on a shared worker and
  dispatch queue. Flushing a retiring stream during a handover could miss
  an edit made just before removal. Keep existing inotify descriptors,
  Windows reads and polling snapshots for unaffected roots.
  
  Fall back to replacement when continuity is uncertain. Test in-flight
  edits and recovery when a directory is replaced at the same path.
- <csr-id-899d3e9019e4e99c1bd6b9baadb58e3030c63dcb/> identify non-directory entries in inotify events
  <!-- agent -->
  GitButler counts individual file saves for checkout activity. Reporting every
  named non-directory event as unknown left Linux clients unable to distinguish
  those saves from directory invalidations.
  
  All watches target directories. Inotify marks named directory events, so the
  remaining named entries can carry a file hint without a racy filesystem lookup.
  Keep unnamed events scoped to the watched directory and test writes, renames
  and removals.
- <csr-id-7f2cee18ef72e71edefec0bde33619d628fa7ef5/> remove nested FSEvents watches without restarting the stream
  <!-- agent -->
  A shallow logical watch can require a new baseline on ordinary replacement
  although its native root is still covered by a retained parent. Let callers
  retire a subtree while keeping the physical registration, pending queue and
  delivery fence. Keep ordinary replacement for native roots, aliases and
  coverage loss. Exercise queue and fence continuity in the native tests.
- <csr-id-662bdddb3226a92aec2655a968b7197b91a6150b/> scope FSEvents subtree loss to logical watches
  <!-- agent -->
  FSEvents registers recursive native roots even for shallow logical
  subscriptions. Hierarchical event coalescing in an unwatched subtree
  could therefore invalidate the baseline and force a consumer to rescan.
  Ignore-aware repository monitors already omit coverage for fully ignored
  subtrees that contain no tracked paths.
  
  Use the reported path for a standalone `MustScanSubDirs` flag. Preserve
  coverage when that subtree is provably disjoint from every logical watch,
  including shallow parents and watches below the reported subtree.
  Treat case and ambiguous Unicode spellings conservatively. Stream-wide
  drops, unknown flags and ambiguous scopes still invalidate delivery.
  
  Cover discarded subtree loss, retained stream-wide loss and ordinary
  invalidation paths in a shared native batch.
- <csr-id-2db9dd961dbe71b5ca114318c2b85b88b1316504/> preserve restart requests during watch replacement
  A kqueue root rename can arrive while a caller is adding another
  watch. The retained registration can lose coverage after the reuse
  decision but before `replace()` clears its restart flag. The caller
  then sees a coverage error, but retrying the same set silently keeps
  the old registration and misses changes to the recreated root.
  
  Decide reuse and transition queue state under the same lock. Consume a
  restart request when retiring its registration so callbacks from a
  retained registration can still request recovery. Keep wakeups and
  native operations outside the lock.
- <csr-id-c6e4ff97bff6b43eb52c24deb9761fd3ea99389d/> recover lost kqueue watch roots on iOS
  When `notify`'s kqueue backend handles a native delete or rename
  event for a watched root, it removes the watch for that path.
  On iOS the compatibility backend treats these as ordinary events,
  so retrying the same watch set can leave the new root unwatched.
  
  Track the canonical roots and report a rescan and coverage error
  when an iOS kqueue removal or rename affects one. Test delivery
  after the same-set retry and verify that removing a descendant
  leaves the root coverage intact.
- <csr-id-c79ac410fc9de1ce2b491f63e4212d067645bc3b/> return compatibility watch registration failures
  After the update to `notify` 9 in #3349, kqueue and inotify can report
  descendant watch errors through their event handler while returning
  success from the watch request. This lets `Watcher::replace()` report
  success with an incomplete watch set.
  
  Tag each request with watch user data and return errors reported for
  the active request so the existing rollback drops partial coverage.
  Keep errors from existing watches on the runtime diagnostic path.
  Exercise failure and same-set retry with a symlink cycle both at
  initial registration and when reusing a watcher.
- <csr-id-a842ab96cad9538f8e752d8b0c9d96b72c0377d4/> declare Rust 1.95 as the minimum supported version
  `gix-notify` declared `rust-version = "1.88"`, but it needs Rust 1.95 on
  every platform. It always depends on `gix-parallel` 0.50.2, which
  requires 1.95, as do `parking_lot` 0.13.0, `parking_lot_core` 0.10.0
  and `lock_api` 0.5.0, which `gix-parallel` pulls in. With Rust 1.88,
  `cargo check --locked -p gix-notify` fails before compiling anything,
  naming those four packages. With Rust 1.95.0 it succeeds, natively and
  for `x86_64-unknown-freebsd`, with and without the `async` feature.
  
  The mismatch came from two changes landing close together:
  
  - 945b52aa30 (#3211) upgraded `parking_lot` to 0.13.0 and raised
    `rust-version` to 1.95 in 48 workspace packages, including
    `gix-parallel`. `gix-notify` was not yet in the workspace there.
  - 1ac8fe18d7 (#3191) added `gix-notify` with `rust-version = "1.88"`
    and a `gix-parallel` dependency. Its branch was rebased onto the
    merge of #3211 before being merged, but its `rust-version` was kept.
  
  The mismatch shipped: `gix-notify` 0.1.0 was released in 541b4db0a5
  with `rust-version = "1.88"`, alongside `gix-parallel` 0.50.2, which
  requires 1.95.
  
  No check caught this because `gix-notify` has no `qa.msrv` declaration.
  Builds through `gix`, which declares 1.95, were never affected.
- <csr-id-2062ec85167399e32570d7c47883e6fe8fa86662/> retain Windows events when the worker pauses
  <!-- agent -->
  A finite Windows completion burst could take more than 20 ms to
  process under CI load, causing the worker to discard valid events and
  request a rescan. A regression test reproduces the loss by delaying the
  second completion in a two-event burst.
  
  Drain ready completions up to the existing count and queue limits.
  Preserve atomic publication for fsmonitor cookie processing and keep
  reporting explicit native overflow and decoding loss. Git's Windows
  listener similarly bases loss on the native read result rather than the
  time spent processing it.
  
  The regression fails with the wall-clock limit and passes without it.
  All 47 gix-notify tests passed on Windows across 40 nextest runs with
  retries disabled.

### Performance

- <csr-id-f651a4ab1294fbabe05b0c6164287589d6570c93/> extend pooled directory coverage on Linux and Windows
  <!-- agent -->
  Revealing nested repositories in `gix watch status` rebuilt the union
  for every new project. Inotify also replaced the registration, forcing
  already active projects to scan their worktrees again.
  
  Use the same `try_add_subtrees()` path as FSEvents for new directory
  subscribers. Reduce only the incoming watches and update the sorted
  desired set after native registration succeeds. Fall back to the usual
  union when roots change, polling is involved, removals are pending or
  the worker cannot certify coverage.
  
  Reuse inotify's subtree update. Send just the additions to the Windows
  completion port worker, verify the covering reads and inspect only the
  ranges a recursive addition can displace. Use the existing arm and
  retire sequence to roll back failures and reconcile buffered changes.
  
  Exercise overlapping registrations, queued delivery, independent
  baselines and deferred removal. In three Linux release runs, removing
  `**/generated-do-not-edit/` from a disposable checkout's ignore rules
  registered 100 nested repositories in a median 0.70 s, down from
  4.41 s. Restoring the rule retired all 100 in each run.
- <csr-id-f8d029de4fa7aadff4eec7e2d849c2e5426c96dc/> extend pooled FSEvents filters for new nested subscribers
  <!-- agent -->
  Exposing hundreds of nested repositories to `gix watch status` repeatedly
  rebuilt the union of all watches and checked each path for polling. The
  native stream already covered the directories, but the cost of adding
  each subscriber grew with the pool.
  
  When only adding directory subscribers, validate the additions and
  extend the sorted watch set and callback filter in place. Record at
  stream creation whether registrations match their canonical paths so
  that checking for aliases doesn't itself require scanning every watch.
  Keep full replacement for changes to native roots, pending removals,
  mixed polling and recovery.
  
  On macOS the same 662 nested fixture repositories took about 4 seconds
  to register, down from about 23 seconds after the submodule loop fix.
  Restoring the ignore rule still retired all 662 watches together.
- <csr-id-5fd2927e34fa6f034a3074daec4a043a4be241d2/> narrow mount checks for large inotify watch sets
  <!-- agent -->
  Ignore-aware monitoring installs thousands of shallow watches in a
  large checkout. Checking every watch against every mount makes even
  a small change to that set expensive to verify.
  
  Use the ordering of the watch map to find the first path at or below
  each mount. For watches above the mount, look up only its ancestors
  and retain the distinction between shallow and recursive coverage.
- <csr-id-175ee850c489469fe66f6582841737b19fdb4597/> keep pooled FSEvents subscriptions live when nested watches change
  <!-- agent -->
  Discovering a nested repository under a shallow directory subscription
  used to restart the shared stream and force every subscriber to rescan.
  FSEvents already delivers the subtree to the callback.
  
  Replace its logical filter in place when the same native directories
  still cover the sorted union and their identities are intact. Keep the
  baseline requirement for the changed subscriber and fall back to normal
  registration for changed roots, polling coverage or backend recovery.
  
  Exercise shallow routing, subscription removal and disjoint roots in
  the shared watcher test.

### Changed (BREAKING)

- <csr-id-35a99ca057d04f219eed8aadd08c1d7e34994851/> distinguish `Loss::PoolChanged` from backend rescans
  <!-- agent -->
  Removing and restoring one linked checkout in a GitButler GPUI status
  monitor replaced the shared watch set twice. The surviving subscriptions
  received `Loss::Rescan` both times, so `gix` treated normal subscription
  churn as repeated event loss. The second scan waited for the five-second
  recovery deadline, delaying unrelated edits in the primary checkout.
  
  Report `Loss::PoolChanged` to existing subscribers when the pool replaces
  physical coverage. Consumers matching `Loss` exhaustively should request
  a fresh baseline for this variant. The subscriber changing its own paths
  still receives `Loss::WatchSetChanged`.
  
  Have `RepositoryMonitor` cover the registration gap immediately without
  spending the first recovery for real backend loss. Exercise linked
  worktree selection and snapshot changes across a second subscriber's
  registration and removal, and check that repeated loss is still throttled.
  
  On macOS the standalone GPUI reproducer went from 4.84 s to 13.1 ms
  for a pooled edit to reach the snapshot, alongside 12.9 ms for independent
  watchers. Tests for `gix` and `gix-notify` with `status-monitor` and
  `async-notify` passed, as did Clippy.

### New Features (BREAKING)

- <csr-id-aff75adce7f47461f5d50d523235f24805a77eaa/> expose how far a directory event invalidates watched entries
  <!-- agent -->
  A native Windows parent modification can accompany independent child
  notifications. A polling modification with the same object hint can be
  the only evidence of a replacement. Preserve that distinction in
  `Event::scope` instead of asking subscribers to guess from the host OS.
  
  Use the scope for pooled event routing and Windows topology repair, and
  show it in raw notification diagnostics. Consumers constructing events
  should use `EventScope::Subtree` when child reporting is uncertain.
- <csr-id-5af008142059ab718e7588029d1bbbb6bc9fd25b/> select polling for remote and virtual filesystems
  <!-- agent -->
  Editors need notifications on mounts that cannot publish native changes. Detect
  common polling-only mounts and expose explicit backend and interval overrides.
  Route polled changes through the existing bounded queue and use subsecond
  modification times.
  
  The watcher options now include a backend policy and polling interval.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 63 commits contributed to the release over the course of 40 calendar days.
- 41 days passed between releases.
- 31 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Merge pull request #3469 from krlvi/windows-notify-neighbours ([`c9f18db`](https://github.com/GitoxideLabs/gitoxide/commit/c9f18dbd4e92c8c867b7eeb2cd2889b12caba4ad))
  - Use Windows name flags to disambiguate vanished entries ([`0f9f9f6`](https://github.com/GitoxideLabs/gitoxide/commit/0f9f9f69b062e64356acfb3a49ba993a6d984abc))
  - Expose how far a directory event invalidates watched entries ([`aff75ad`](https://github.com/GitoxideLabs/gitoxide/commit/aff75adce7f47461f5d50d523235f24805a77eaa))
  - Report the name of a deleted or renamed entry on Windows ([`48ee833`](https://github.com/GitoxideLabs/gitoxide/commit/48ee8333107015a5205760769b79f377ed2e5cd0))
  - Merge pull request #3391 from GitoxideLabs/include-order ([`4f32397`](https://github.com/GitoxideLabs/gitoxide/commit/4f323975695616ac9639da4fb3a72ddc87d6c4a8))
  - Merge pull request #3449 from GitoxideLabs/fix-curl-redirect ([`2df43bb`](https://github.com/GitoxideLabs/gitoxide/commit/2df43bb25904906a7a691a028e069637e41b1e26))
  - Stabilize polling subtree deletion in `gix-notify` ([`4b3e0c8`](https://github.com/GitoxideLabs/gitoxide/commit/4b3e0c878d118f577d43f3cad1dd88ae51fe9d1c))
  - Merge pull request #3430 from EliahKagan/claude/fix-notify-queued-event-race ([`928f97a`](https://github.com/GitoxideLabs/gitoxide/commit/928f97ae7d8c5b2741b343a81f822f5ee63b7aa8))
  - Wait for the right event in a `gix-notify` pool test ([`9327d95`](https://github.com/GitoxideLabs/gitoxide/commit/9327d9579f40c61de23fb3f87a111cf01068c487))
  - Merge pull request #3428 from GitoxideLabs/dedup-watches-trials ([`ff7613f`](https://github.com/GitoxideLabs/gitoxide/commit/ff7613fe7af85a2a311e29c888f626cb9114fdee))
  - Preserve pooled watches when independent roots change ([`09c6d7c`](https://github.com/GitoxideLabs/gitoxide/commit/09c6d7cd3a365351cb891adfe0f2e0f76b82db3a))
  - Batch initial registrations in a shared watch pool ([`841c654`](https://github.com/GitoxideLabs/gitoxide/commit/841c654247aed4a760f05f76633660b81aab91b8))
  - Merge pull request #3422 from EliahKagan/claude/undoubled-module-docs ([`47eca4e`](https://github.com/GitoxideLabs/gitoxide/commit/47eca4ec75fb346c06549b38ba644ff312f7c5ea))
  - Give `asynchronous` a single summary ([`cb9db1e`](https://github.com/GitoxideLabs/gitoxide/commit/cb9db1e4e96ab2365447a2c3b4e38b4886edb223))
  - Merge pull request #3420 from GitoxideLabs/better-notifications ([`2630194`](https://github.com/GitoxideLabs/gitoxide/commit/263019498fb70a0624e2ea7d97f0d2e1160fa46f))
  - Identify non-directory entries in inotify events ([`899d3e9`](https://github.com/GitoxideLabs/gitoxide/commit/899d3e9019e4e99c1bd6b9baadb58e3030c63dcb))
  - Merge pull request #3410 from yuxino/fix-rustdoc-redundant-monitor-links ([`4ef6b6f`](https://github.com/GitoxideLabs/gitoxide/commit/4ef6b6f18fa2210e5474b60625531c6784b1557a))
  - Fix Clippy warnings from Rust 1.101 ([`53fba1b`](https://github.com/GitoxideLabs/gitoxide/commit/53fba1b0584364155257042b97630be2542e0111))
  - Merge pull request #3389 from GitoxideLabs/status-config ([`ca495a3`](https://github.com/GitoxideLabs/gitoxide/commit/ca495a31e0f6bfbe76c3c31666058513c972d248))
  - Watch individual file names across platforms and async runtimes ([`68e1922`](https://github.com/GitoxideLabs/gitoxide/commit/68e1922f29e88b6531d08d1f3447bf8d253870db))
  - Merge pull request #3212 from GitoxideLabs/status-streaming ([`ce69d0e`](https://github.com/GitoxideLabs/gitoxide/commit/ce69d0ef3d62955012c820bcc4f0399ce70df8b1))
  - Extend pooled directory coverage on Linux and Windows ([`f651a4a`](https://github.com/GitoxideLabs/gitoxide/commit/f651a4ab1294fbabe05b0c6164287589d6570c93))
  - Extend pooled FSEvents filters for new nested subscribers ([`f8d029d`](https://github.com/GitoxideLabs/gitoxide/commit/f8d029de4fa7aadff4eec7e2d849c2e5426c96dc))
  - Distinguish `Loss::PoolChanged` from backend rescans ([`35a99ca`](https://github.com/GitoxideLabs/gitoxide/commit/35a99ca057d04f219eed8aadd08c1d7e34994851))
  - Batch subscription cleanup with `WatchPool::defer_removals()` ([`d9b3a4c`](https://github.com/GitoxideLabs/gitoxide/commit/d9b3a4c15d1878f9eec5da017c9b3604acbf542d))
  - Update nested inotify watches without restarting the stream ([`92cb5a4`](https://github.com/GitoxideLabs/gitoxide/commit/92cb5a43c30e75d6ced01c58d7c1685da14e050d))
  - Narrow mount checks for large inotify watch sets ([`5fd2927`](https://github.com/GitoxideLabs/gitoxide/commit/5fd2927e34fa6f034a3074daec4a043a4be241d2))
  - Maintain nested directory watches incrementally on Windows ([`862e9d3`](https://github.com/GitoxideLabs/gitoxide/commit/862e9d3ba2cc13ed7461b996b6951bc5ad7b179e))
  - Update nested watches without restarting FSEvents ([`90b8d94`](https://github.com/GitoxideLabs/gitoxide/commit/90b8d94a1d9286fc667ab17ddad4c61098302b3b))
  - Install multiple subscriptions together with `WatchPool::watchers()` ([`e76fa5a`](https://github.com/GitoxideLabs/gitoxide/commit/e76fa5a526fbb0e9612876f3cbfcfb1ac70995b0))
  - Share macOS file watches with `WatchPool::watcher_for_files()` ([`6986acb`](https://github.com/GitoxideLabs/gitoxide/commit/6986acb18a22ad5bec7b80397b3ef184e92fbabb))
  - Keep pooled FSEvents subscriptions live when nested watches change ([`175ee85`](https://github.com/GitoxideLabs/gitoxide/commit/175ee850c489469fe66f6582841737b19fdb4597))
  - Share filesystem watches with `WatchPool` ([`3910ce2`](https://github.com/GitoxideLabs/gitoxide/commit/3910ce246ee0e441c82d5dd02fa07539ceb8b288))
  - Allow native and polling watches to coexist ([`68bb142`](https://github.com/GitoxideLabs/gitoxide/commit/68bb142f538deac6f3e151e43c03a9b4448acfb1))
  - Select polling for remote and virtual filesystems ([`5af0081`](https://github.com/GitoxideLabs/gitoxide/commit/5af008142059ab718e7588029d1bbbb6bc9fd25b))
  - Remove nested FSEvents watches without restarting the stream ([`7f2cee1`](https://github.com/GitoxideLabs/gitoxide/commit/7f2cee18ef72e71edefec0bde33619d628fa7ef5))
  - Scope FSEvents subtree loss to logical watches ([`662bddd`](https://github.com/GitoxideLabs/gitoxide/commit/662bdddb3226a92aec2655a968b7197b91a6150b))
  - Watch individual file paths on macOS ([`394ea7a`](https://github.com/GitoxideLabs/gitoxide/commit/394ea7aee1d657fdb3f0a2f7b73176dcd609835d))
  - Expose watcher readiness in synchronous builds ([`c2a0169`](https://github.com/GitoxideLabs/gitoxide/commit/c2a0169dff8b8491bc9cf78e9a2488520edcc7b2))
  - Merge pull request #3359 from EliahKagan/claude/gix-notify-separate-diagnostic-drains ([`07aefe4`](https://github.com/GitoxideLabs/gitoxide/commit/07aefe4751f3b3946489e6b958fbee68732fedae))
  - Check unrelated compatibility watch errors one at a time ([`6c4012d`](https://github.com/GitoxideLabs/gitoxide/commit/6c4012d76d919026003da1be3bd453b169bb744a))
  - Merge pull request #3355 from EliahKagan/codex/notify-restart-race ([`b2820aa`](https://github.com/GitoxideLabs/gitoxide/commit/b2820aaf12389d180fb318f550d1f949b244433f))
  - Inject watcher loss when the reuse lock is released ([`93447cd`](https://github.com/GitoxideLabs/gitoxide/commit/93447cd657396c1316a64b5341def142e3823ace))
  - Exercise loss at the watcher reuse decision ([`e2db525`](https://github.com/GitoxideLabs/gitoxide/commit/e2db5250da922002029ef354d6bf48d3770a7ea1))
  - Preserve restart requests during watch replacement ([`2db9dd9`](https://github.com/GitoxideLabs/gitoxide/commit/2db9dd961dbe71b5ca114318c2b85b88b1316504))
  - Merge pull request #3354 from EliahKagan/codex/ios-kqueue-root-recovery ([`f1d8c75`](https://github.com/GitoxideLabs/gitoxide/commit/f1d8c75a344e60dfe0798fabb7758ba3e0598d9c))
  - Recover lost kqueue watch roots on iOS ([`c6e4ff9`](https://github.com/GitoxideLabs/gitoxide/commit/c6e4ff97bff6b43eb52c24deb9761fd3ea99389d))
  - Merge pull request #3351 from EliahKagan/claude/gix-notify-kqueue-tests ([`7e99ec7`](https://github.com/GitoxideLabs/gitoxide/commit/7e99ec70d90ced5e1ccd12881875443cc05f1217))
  - Test gix-notify with kqueue in FreeBSD CI ([`8be2415`](https://github.com/GitoxideLabs/gitoxide/commit/8be24151cb392f4ac480cadd0f8f55353d0150a9))
  - Merge pull request #3352 from EliahKagan/codex/fix-notify-partial-registration ([`d7ec2c1`](https://github.com/GitoxideLabs/gitoxide/commit/d7ec2c17e6ef6165d65795005c4e5860b2fca2f2))
  - Merge pull request #3350 from EliahKagan/claude/fix-gix-notify-rust-version ([`0d14aa1`](https://github.com/GitoxideLabs/gitoxide/commit/0d14aa1693d9cac54a1b8088b91e285a669f83e9))
  - Return compatibility watch registration failures ([`c79ac41`](https://github.com/GitoxideLabs/gitoxide/commit/c79ac410fc9de1ce2b491f63e4212d067645bc3b))
  - Declare Rust 1.95 as the minimum supported version ([`a842ab9`](https://github.com/GitoxideLabs/gitoxide/commit/a842ab96cad9538f8e752d8b0c9d96b72c0377d4))
  - Merge pull request #3347 from GitoxideLabs/stabilize-notify ([`0805ff2`](https://github.com/GitoxideLabs/gitoxide/commit/0805ff2d74a89ab207106cbfbd483e2445c46d6d))
  - Merge pull request #3349 from GitoxideLabs/dependabot/cargo/cargo-8ff0b10e7b ([`37f499a`](https://github.com/GitoxideLabs/gitoxide/commit/37f499ad28c7d36fe73ca51f618edf8c31fbe62e))
  - Retain Windows events when the worker pauses ([`2062ec8`](https://github.com/GitoxideLabs/gitoxide/commit/2062ec85167399e32570d7c47883e6fe8fa86662))
  - Bump notify from 8.2.2 to 9.0.0 in the cargo group ([`d184104`](https://github.com/GitoxideLabs/gitoxide/commit/d1841040b2c205fbed82ac3e0690f3de788fc965))
  - Merge pull request #3339 from GitoxideLabs/update-deps ([`f00f26c`](https://github.com/GitoxideLabs/gitoxide/commit/f00f26c252b1d2fd34e05c6b64cda9011e185e37))
  - Upgrade Windows-specific dependencies ([`ecd4606`](https://github.com/GitoxideLabs/gitoxide/commit/ecd4606e82d904c63c466e90fbec627be76cd4ce))
  - Use maintained FSEvents bindings on macOS ([`a82d913`](https://github.com/GitoxideLabs/gitoxide/commit/a82d913316b71226d2fff94bdfaa8b8b363a72c9))
  - Merge pull request #3257 from Mbd06b/fsmonitor-startup-and-fence-races ([`6fc47a4`](https://github.com/GitoxideLabs/gitoxide/commit/6fc47a467408950c3531aed3744138ed609da0a2))
  - Review ([`5442e56`](https://github.com/GitoxideLabs/gitoxide/commit/5442e5645fe8b2053553f22b441c65ca79c10027))
  - Merge pull request #3151 from GitoxideLabs/report ([`2f9654e`](https://github.com/GitoxideLabs/gitoxide/commit/2f9654ef6058482fa8ad17da4a86bcb998ba02ad))

</details>

## v0.1.0 (2026-11-22)

### New Features

- <csr-id-1ac8fe18d7499ecd1463517bad4cf4dca9901f0d/> provide native filesystem notifications
  Knowing how the venerable `notify` crate sometimes doesn't work as one would expect,
  particularly on Linux, it's probably worth it to give it another shot with assistance,
  thinking that todays models can probably do a better job, ultimately.
  
  Walked through the watcher tests (high-level API) and actually tried to understand and
  follow. Many changes were done based on my feedback.
  
  <!-- agent -->
  Long-running applications such as Tix need bounded event intake, explicit
  coverage loss, replaceable subscriptions, and predictable shutdown without
  owning platform notification machinery themselves. Provide these facilities in
  the Git-independent `gix-notify` crate so repository monitoring and other event
  loops can share the same contract.
  
  Bound queued events and diagnostic samples, wake consumers without holding the
  queue lock, and invalidate coverage on overflow, disconnection, or root
  replacement. Canonicalize registrations, preserve native path representations,
  and keep file, nonrecursive-directory, and recursive-directory interests
  separate from the native registrations used to implement them.
  
  Own notification delivery on macOS through FSEvents, on Linux through inotify,
  and on Windows through `ReadDirectoryChangesW` and a completion-port worker.
  macOS and Linux support administrative-marker delivery fences. Windows uses
  bounded asynchronous reads, validates native records, and drains cancelled
  operations before releasing their buffers; delivery synchronization remains
  explicitly unsupported there. Retain an upstream `notify` compatibility backend
  for other platforms.
  
  Include the workspace registration, dependencies, documentation, example, queue
  tests, and native backend tests with the complete crate. Repository-specific
  watch inventories and application integration can build on this independently.

### Bug Fixes

- <csr-id-ad30af9d45f66dac891835035fb0f312e6e758f8/> avoid retaining ancestor descriptors on macOS
  Added application-like test so there is more cross-platform coverage of what
  apps would be expected to do.
  Also made hardcoded 'check-root-interval' value configurable.
  Finally, make use of error classes more consistent.
  
  <!-- agent -->
  Long-running `tix` monitors exposed directory descriptors retained by FSEvents
  `WatchRoot` for every root and ancestor. Sibling roots duplicate their shared
  ancestors even in one stream.
  
  Remove `WatchRoot` and validate reduced native root identities once per second,
  including while idle, and around delivery fences. Drain and release a failed
  stream before reporting one backend error. Consumers can re-register identical
  paths without repeated errors or wakeups. Root checks do not scan directories
  and cannot detect every transient rename and restoration between checks.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 6 calendar days.
- 2 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 14 crates ([`541b4db`](https://github.com/GitoxideLabs/gitoxide/commit/541b4db0a59644b617a8b706b83af23e0b17f7f3))
  - Release gix-error v0.5.3, gix-macros v0.2.2, gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 44 crates ([`df27410`](https://github.com/GitoxideLabs/gitoxide/commit/df27410adf06a49413eb84b9d6bc0a633ff94b78))
  - Merge pull request #3191 from GitoxideLabs/notify-and-more ([`ab7c5dc`](https://github.com/GitoxideLabs/gitoxide/commit/ab7c5dc0596943b42fe9294813a8cdc0383c403a))
  - Exercise `gix-notify` on FreeBSD through the QA scheduler ([`9022bec`](https://github.com/GitoxideLabs/gitoxide/commit/9022bec4f0d1e4ed60550533c332c8a38d8af1ca))
  - Avoid retaining ancestor descriptors on macOS ([`ad30af9`](https://github.com/GitoxideLabs/gitoxide/commit/ad30af9d45f66dac891835035fb0f312e6e758f8))
  - Provide native filesystem notifications ([`1ac8fe1`](https://github.com/GitoxideLabs/gitoxide/commit/1ac8fe18d7499ecd1463517bad4cf4dca9901f0d))

</details>
