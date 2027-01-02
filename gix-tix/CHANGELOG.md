

## 0.8.0 (2027-01-02)

### Changed

- <csr-id-701c70afcb1c0186301e6879c6a17dcffa0c3abe/> Use repository path accessors for Tix operations and shared state
  Resolve mutation locks, undo worktrees, the PR cache and worktree moves
  using the repository's opening directory, not a later process directory.
  Use `ThreadSafeRepository::common_dir()` in the UI instead of reading
  the field directly. Fixtures already provide absolute paths.
  
  Keep these adaptations and their tests together and separate from the
  `gix-path` and `gix` API changes they consume.

### New Features

- <csr-id-387a97b553386ec56a650665932043ec35ec2f3b/> match a linked worktree path to its branch with `wt match`
  Repurposing a checkout used to leave its directory named for the old
  task. Reuse the sibling naming rule from `wt switch` and hand the
  resulting path back to the shell so local work and the index stay in
  place without recreating the checkout.
  
  Accept an optional new branch name. Use `git branch -m` to carry over
  branch configuration and `git worktree move` to update the existing
  registration. Reject occupied destinations up front and attempt to
  restore the branch name if the move fails before the directory moves.
- <csr-id-49e3391afaebb6a3153b201266c7a489b99056ed/> list both travel modes in the command menu
  The history shortcuts exposed both worktree policies, yet searching
  for `travel` in the command menu returned no results. Add separate
  entries for carrying local changes (`@`) and stashing at the departure
  commit (`2`) so the choice is clear before executing either action.
  
  Use the existing travel actions and availability checks. Display their
  single-key bindings alongside the existing prefix sequences.
- <csr-id-e6e95496bd413899aa97eb7f23035719c47783ca/> expose commit deletion on the CLI
  Agents need to remove temporary commits they added while reviewing a
  stack. Let `tix delete` resolve a Git revision or Tix change ID and use
  the same replay, ref updates, and checkout protections as the terminal
  delete action.
  
  A checked-out review leaf can also be cancelled directly, restoring
  its departure checkout. Before releasing the review resources, check
  that the selected commit is the current root and has no descendants.
- <csr-id-65f1eaecf77f2a197acb9813ba1c9b6ddc9e2a6e/> expose review start and finish on the CLI
  Reviewing a stack previously required the terminal UI even when an agent
  already knew which commits to use. Let scripts open the cumulative
  changes in the worktree and finish the review through the same rewrite,
  checkout, approval, and undo operations.
  
  Print both full IDs so callers can keep using the review's change ID
  across rewrites. Report the prepared commit when checkout is blocked,
  and allow an explicit return checkout when the saved one is unavailable.
- <csr-id-43778a28c780c22b92bc46036bd16a4e317196cf/> tint hidden bases with available updates
  The behind count is easy to miss when its base has the same dim style
  as other hidden rows. Use a faint red background when an update is
  available, including on the selected row. Derive the tint and a readable
  foreground from the terminal palette and emphasize the count in bold.
- <csr-id-67cb6d1c63be29d5dd4810c11828ea727fa75f86/> erase commits while preserving descendant trees
  Dropping a commit boundary can be useful even when the later snapshots
  are already correct. Deleting an ancestor replays descendant changes,
  which can change the checked-out tree, conflict, or leave replay pending
  on other branches.
  
  Add `Actions > Erase` to bypass the selected commit while retaining
  ordinary descendant trees and their existing replay status. Pending merges
  keep their recorded replay source and follow their new parent destinations.
  Rebuild ready AutoMerges from their updated subscriptions. Pending
  AutoMerges retain their snapshots and resolve rewritten inputs for later
  replay.
  
  Reuse the removal transaction for ref updates, checkout, and undo.
- <csr-id-1f8ecded109be25567d833b35ee4b570e9090dd5/> prefer staged changes when stashing manually
  A user who has staged part of their work may want to set just that
  part aside and keep working on the rest. Match the default commit
  selection for the CLI and TUI stash actions.
  
  Use Git's staged-only save when the index differs from `HEAD` and
  include tracked and untracked changes when the index is clean.
  Travel saves the complete departure state for checkout and rollback.
  Report the Git stash ID when a failed staged removal leaves a
  recovery entry in the ordinary stash stack.
- <csr-id-b482f619289290ab4ebfe7ed3c25177fa1ce696e/> overlay a large Kitty pin on pinned commits
  A pushpin next to several branch labels can look like it belongs to
  one of the branches. At terminal cell sizes, a miniature pin drawn
  inside the node is also hard to see.
  
  Place a separate two-column RGBA pushpin above the node with its tip
  over the commit disc. Share the image across pins of the same size and
  brightness and reuse the original graph tiles when pins move or are
  removed. Use the existing placement cache and cleanup for both layers.
  
  The renderer gets the pin state from the row's decorations without
  adding per-commit storage. Text history keeps the pushpin character,
  and symbolic pins on visible refs keep their exact label.
- <csr-id-decb1fb9d053d3ba0d61e63368a8f6057f16b2dd/> show aggregate structural diff line counts
  The structural overview showed per-file diffstats and directory totals
  on hover, so judging the size of the full comparison required adding
  up its entries. Put totals beside the changed-files heading in the same
  style as the individual diffstats.
  
  Use the visible file tree to count additions, deletions, and paths without
  line counts, so the totals follow live filters in both views.
- <csr-id-5accfd9660083ffbe15ac9d91c66aefa6a3273ce/> select change pane roots and open whole diffs
  Reviewers could open one path from a changes pane or switch back to
  history to open a commit diff. The worktree pane had no way to review
  its staged and unstaged changes together.
  
  Select the title when focus enters a change list and let navigation
  move between history, the title, and its paths. Open full patch and
  structural comparisons from the titles, retaining path diff behavior
  for file rows. Expand untracked directories for the whole worktree
  review and give staged and unstaged versions separate sections and
  jump targets.
- <csr-id-0e33b7d505beaadf028417fc6aadb7cf6f6b8b90/> support Python structural diffs
  Reviewing Python changes in Tix previously showed file headers without
  an outline. Parse `.py` and `.pyi` with Tree-sitter so reviewers can see
  class and function signatures, decorators, and simple named bindings.
  
  Reuse the existing structural comparison, keeping function bodies and
  assigned values hidden. Apply the production filter to conventional
  Python test filenames and exercise the view through `Shift+Enter`.
  Keep the generated lockfile with its manifest so locked builds work.
- <csr-id-ec7019a83161ecc87a7be58798bd120c109e0619/> hide modifications in structural diffs
  Reviewers looking for declarations or paths that were introduced, removed,
  or renamed had to read through body, signature, and metadata edits to find
  them. Add `v m` to filter those edits from the structural review.
  
  Keep modified files that contain declaration additions, removals, or renames,
  and use their enclosing declarations as context. Rebuild the file trees and
  jump targets from the filtered outline and retain the setting between views.
- <csr-id-156654a80cfe08a543bc411acf999c3ab6d9916d/> soften structural diff colors and emphasize names
  Strong fills drew attention away from the outline text. Restore the
  softer theme-relative tints on declaration rows and changed words,
  keeping word changes more distinct than their surrounding row.
  
  Give declaration names and language keywords bold weight. Apply that
  weight in ANSI fallback and plain mode as well, where declaration rows
  keep their existing foregrounds and plain mode keeps its change markers.
  Exercise contrast and token emphasis across the supported palettes.
- <csr-id-abe3ca07270afbf62e0cfc519868b8d2800095b0/> group structural diff shortcuts under prefixes
  The structural diff footer listed every setting and movement key, so
  hints could be cut off when the file panel was open. Use a single status
  bar with the row position, prefix labels, and a back shortcut, matching
  the compact layout of history.
  
  Put live presentation settings under `v` and navigation help under `?`.
  Reuse history's highlighted shortcut glyphs and wrapping popouts. Keep
  View open for consecutive toggles and retain direct `Tab` access to the
  file tree. Cover the prefix layout and settings persistence with renderer
  and terminal tests.
- <csr-id-d38ed315e04110c2f6677f0ce7de424f9f104076/> toggle stronger structural diff colors
  Use stronger theme tints to make added, removed, and modified declarations easy to spot. Color mode styles raw word fragments and omits structural line markers and word delimiters. Plain mode uses the markers to preserve those distinctions.
  
  Use v to toggle color and retain the choice across views. NO_COLOR starts plain, and an explicit opt-in applies to structural diff draws. Keep named foreground colors as a fallback when terminal theme replies are unavailable.
  
  Verify the marker transition, restored plain text, color contrast, and the native toggle starting from NO_COLOR. The full gix-tix test suite and strict Clippy pass with sha1, sha256, and http-client-curl enabled.
- <csr-id-f220e25bef8709f663b030529a0e98b2d6b1e13e/> focus Rust signatures on changed parameters
  Use compact signatures in structural review. Long parameter lists can obscure a small edit. Collapse unchanged argument runs in paired Rust functions and methods and retain changed arguments, return types, and where clauses.
  
  The structural view regression covers a renamed function with one unchanged parameter and a changed parameter and return type.
- <csr-id-888873cfb0910eb8317e91f89859d9be1f32cca1/> offer compact structural signatures and plain word fragments
  Structural review can focus on a changed function by collapsing runs of
  unchanged Rust parameters. Align complete parsed arguments so nested
  commas, receiver edits, and reordering retain their meaning. Keep return
  and where clauses, attribute redaction, and added or deleted declarations
  intact.
  
  Add internal render settings for compact signatures and word fragments
  without delimiters. Tix can use terminal color to emphasize the original
  fragments directly, while the default rendering retains its format.
  
  Outline regressions exercise nested commas, receiver edits, reordered
  arguments, and unadorned word fragments.
- <csr-id-e73a6f5f5b5d3cce7df52f7b0891cbba8c39b93f/> draw compact file trees with Kitty graphics
  Deep path trees used four columns at each level, taking space away from filenames and their line counts. When the terminal has confirmed Kitty graphics support, reserve one cell per level and reuse the commit graph backend to draw thin connector tiles in the overview and sidebar.
  
  Tag only visible connector cells. Use the rendered tree layout for directory hover and filename clicks, including when the overview is panned. Terminals without confirmed graphics use the text tree.
  
  Exercise both layouts, clipped graphical connectors, click targets and native Kitty placements. The Tix suite and strict Clippy pass with sha1, sha256, and http-client-curl enabled.
- <csr-id-4f5de0a8a5d2382ea975ec213f1f34d439882c46/> show line diffstats in structural file trees
  Structural changes can hide substantial body edits. Show raw text insertions and deletions alongside each filename in the overview and sidebar, and display directory totals in the footer on hover. Count only the visible descendants and report entries without line counts separately.
  
  Reuse the line-count pipeline without text conversion, which keeps the statistics comparable with the normal patch summary. Cache them during preparation and rebuild the directory totals from detached data when filtering. Keep filename click regions independent of the counts.
  
  Compare fixture counts with Git and verify directory totals before and after filtering, sidebar hit testing, and native hover events.
- <csr-id-6393f418bc308cd60cc18ffd68d514c2df781e95/> start structural diffs with zero context
  Open structural review with zero unchanged siblings around changes so readers can focus on modified declarations immediately. Pressing c adds one sibling of context, and the choice persists across views in the same invocation.
  
  Exercise the app default in the structural rendering and native terminal regressions. The full gix-tix suite and strict Clippy pass with sha1, sha256, and http-client-curl enabled.
- <csr-id-6e40d1788b5ba8d8a75dc81867df5ebffde07bd4/> toggle a structural diff file-tree panel
  The continuous structural diff's overview scrolled away while reading file
  changes. Add `Tab` to reopen that tree in a panel on the left without moving
  the main diff vertically; another press hides it and restores the full width.
  The panel starts hidden in each view and reserves a third of the width, capped
  at 48 columns. Ignore repeated, released, or modified Tab events.
  
  Highlight every file section visible on the right, including the file named
  by its frozen header. Automatically bring the current file into view and let
  wheel input over the panel scroll the tree independently. Clicking a filename
  uses its existing jump target and clears diff panning. Adjust main scrolling
  and hit testing to the narrower viewport, and use compact setting labels there.
  
  Reuse cached tree rows and index file targets for bounded viewport rendering
  and lookup. Context, word, declaration-rename, and production toggles refresh
  panel rows and targets without retaining repositories, reading sources,
  reparsing inputs, or copying source text.
  
  Cover visibility and input guards, simultaneous file highlighting, mouse
  coordinates, independent scrolling, follow behavior, live filtering, and narrow
  layouts. A native terminal regression opens the panel after scrolling, jumps
  through it, hides it, and verifies terminal restoration. All 1,056 library tests,
  17 native terminal tests, and other `gix-tix` test targets pass with
  `sha1,sha256,http-client-curl`, along with strict Clippy, formatting, and
  whitespace checks.
- <csr-id-31c1d19db9d942576421d1a3de9e4509fa303910/> toggle structural diff context
  Structural review always showed one unchanged sibling around a change, leaving
  readers unable to remove that context when focusing on the modifications.
  Add `c` to toggle between zero and one at every nesting depth. Preserve the
  existing default of one, show the active value in the footer, and retain the
  setting when opening another structural view in the same invocation.
  
  Use the existing cached-outline renderer and shared options. Reuse the context
  vector and refresh display rows, frozen headers, and file-tree click targets
  without source reads or parsing. Only unmodified key presses toggle context;
  repeats, releases, and modified keys leave it unchanged.
  
  Cover removal and restoration of unchanged declarations, persistence, footer
  display, input guards, and mouse/header correctness after toggles. Extend the
  native terminal test to verify the shortcut and persistence when reopening.
  All 1,053 library tests, 16 native terminal tests, and other `gix-tix` test
  targets pass with `sha1,sha256,http-client-curl`, along with strict Clippy,
  formatting, and whitespace checks.
- <csr-id-16772620f8fa6fa97826f8fa273b3598ca17811b/> navigate built-in diffs with the mouse
  The continuous structural view enabled mouse capture but ignored mouse input,
  so readers could neither scroll naturally nor use its file tree to navigate a
  large review. Handle wheel input in the shared built-in diff loop and let a
  left-button press on a structural file-tree filename jump to its patch header.
  
  Cache file-tree row, display-column range, and destination while rendering the
  detached data. Refresh targets with `p`, `r`, and `w`, account for viewport and
  horizontal offsets, and reset horizontal panning on a jump. Directories, blank
  space, modified clicks, drags, and releases do not activate file links. Ignore
  mouse events while unfocused and scrolling outside the diff, including the
  worktree picker. Reuse the existing wheel actions for both built-in modes.
  
  Allow even a short final file to be aligned at the viewport top while retaining
  the existing final-page behavior of `End` and `G`. Navigation requires no Git
  object reads, source parsing, or additional copies of source text.
  
  Regression coverage checks live settings, file destinations, panning, viewport
  bounds, scrolling beyond 65,535 rows, and real terminal click/wheel handling and
  restoration. All 1,052 library tests and 16 native terminal tests pass, along
  with the other `gix-tix` test targets and strict Clippy using
  `sha1,sha256,http-client-curl`. Formatting and whitespace checks pass.
- <csr-id-5c56fe8bef21ed74d75b435993b173543c8e2ee7/> pin file headers while scrolling built-in diffs
  Long structural and patch diffs previously scrolled their file names out of
  view, leaving readers to scroll back to identify the current changes. Keep
  each file header in normal flow until it passes the viewport top, then freeze
  it above the content until the next file reaches the top. Leave the overview
  unpinned and retain the existing header colors and horizontal panning.
  
  Cache file boundaries alongside detached display rows and refresh them when
  structural settings change. Patch boundaries come from prepared files rather
  than interpreting hunk contents; deleted files retain their old filename.
  Account for the frozen row in paging and end offsets so every change remains
  reachable. A single-row content viewport prioritizes the changes themselves.
  The configured pager receives the same bytes as before.
  
  Validate header transitions, live structural settings, theme backgrounds,
  added/deleted/renamed patch names, panning, viewport sizes, commit aggregation,
  and unchanged pager output. The full `gix-tix` test suite and strict Clippy pass
  with `sha1,sha256,http-client-curl`; formatting and whitespace checks pass.
- <csr-id-2512f79463551ffe1d24eb9d4bfe5ecf692d8906/> toggle production-only structural review
  Reviewing production changes should not require scrolling past tests,
  benchmarks, examples, and fixtures or their file-tree entries. Use `p` in
  the built-in structural view to toggle production-only review, initially
  disabled, and retain the setting for later views in the same invocation.
  
  Filter conventional development directories and Rust test-helper filenames,
  then use the cached structural outlines to remove inline test declarations
  and files changed only by tests. Rebuild the file count and tree from visible
  files, prune empty directories, and omit all hidden per-file sections.
  An entirely filtered comparison says `No production file changes.`
  
  Keep documentation and unclassified files visible. Preserve production
  mode changes and renames, including moves across the production boundary;
  copies into non-production paths remain hidden. Keep declaration rename
  and word settings independent, and expose the production setting in the
  footer. Ignore repeated, released, and modified setting keys.
  
  Redraw detached cached outlines without source reads, parsing, terminal
  queries, or additional source copies. Navigation clamps to the filtered
  row count. Document conventional-path classification and opaque-input
  limits in the behavioral specification.
  
  All 1,048 library tests, binary/diagnostics tests, and 15 native terminal
  tests pass with `sha1,sha256,http-client-curl`; the ignored PTY child entry
  point is intentional. Strict all-target Clippy, Rust formatting, fixture
  syntax, and `git diff --check` pass. Regressions cover thirteen files
  reduced to five, erased screen cells, empty views, production metadata,
  live/reopened settings, and terminal restoration.
  
  On Windows the native test suites saw eleven changes instead of
  thirteen because Git ignored the fixture's `chmod` calls. Stage both
  mode changes explicitly so the tests still distinguish production and
  test-only mode changes. Match the fixture's shebang with an executable
  script for the housekeeping job.
  
  Verified both generated mode changes with `core.filemode=false` in a
  disposable repository.
- <csr-id-d017c6b24c1d6d4d533e3d22dd2db57ed424ecc8/> filter non-production structural declarations
  Structural review needs a production-only view without test declarations,
  context, or parent modules marked modified solely by test edits.
  Filtering rendered rows would retain those false parent changes and could
  not tell callers which files still have production changes.
  
  Add `Options::production_only`, and classify Rust test/benchmark attributes
  and scopes disabled with `test` set to false while parsing. Evaluate nested
  `all`, `any`, and `not` conservatively: unknown platform and feature terms
  keep any declaration that might be enabled in production. Include inner
  attributes and qualified test attributes.
  
  Exclude classified declarations before alignment, rename matching, context,
  and whole-declaration rendering. Compare containers containing tests through
  raw source ranges outside their bodies and their included children. This
  keeps hidden production expressions and attribute values in comparison.
  Retain full hidden-content comparison for other declarations. Store flags
  and body ranges alongside the existing outlines without copying source text
  or reparsing on redraw. Outline tuple fields individually, using their
  filtered positions, so test fields disappear without hiding production fields.
  
  Provide outline queries so the Tix file tree can decide visibility
  without allocating a second rendered diff.
  
  Outline regressions cover nested and whole-file test changes,
  inner attributes, production body/signature/attribute changes, tuple fields,
  cached redraws, and conservative conditional configuration.
- <csr-id-e7c567bc8f4410aecf0588efd8f770932e628577/> color structural diffs with the terminal theme
  The continuous structural view needs the visual cues of `delta` to make
  declarations and changed words easy to scan. Fixed background shades are
  unreadable with some terminal themes, so derive diff colors from the
  terminal's foreground, background, and ANSI palette instead.
  
  Reuse the Kitty OSC 21 palette query and OSC 4 fallback before graphics
  detection, within the existing startup budget. Text-only views receive
  the same palette. Cache colors once, preserve transparent context rows,
  and use named ANSI colors when default-color replies are unavailable.
  
  Add subtle red/green row backgrounds, stronger changed-word backgrounds,
  colored file statuses and header bands, and lexical syntax colors for
  Rust declarations, TOML keys, and Markdown headings. Adjust foregrounds
  to retain at least 4.5:1 contrast against each sampled background.
  Fill changed rows through the viewport's right edge and preserve word
  emphasis over syntax styles.
  
  Color only visible rows using borrowed display text, retaining no syntax
  token strings and preserving Unicode graphemes. Scrolling and live
  rename/word toggles make no terminal queries or source reads. Document
  startup sampling and fallbacks in the behavioral specification.
- <csr-id-41dccd8ee2b733ca0f928ab189ceb03c44b1f40b/> review structural diffs in a continuous TUI view
  Reviewing a stack needs a way to see which files and declarations changed,
  then read all changes without leaving Tix or launching a tool per file.
  `Shift+Enter` opens a built-in structural view for the selected commit or
  branch comparison, or the selected path when a changes pane has focus.
  
  Start with a directory tree of changed files, then show every file's
  `diff --git`, rename/mode, `---`, and `+++` headers and structural outline
  in one continuous view. Reuse the existing diff navigation and add
  `g`/`G` and `Home`/`End` to reach either end. Draw only the visible page so
  scrolling also works past 65,535 rows.
  
  Keep the Tree-sitter grammars and outline engine inside `gix-tix` so the
  review view owns parsing Rust declarations, TOML keys, and Markdown
  headings. Adapt the engine from the `structural-diff` worktree and retain
  its parser and rendering regression tests. Bodies, values, and prose participate in
  comparison while their contents remain hidden. `r` toggles declaration
  rename matching and `w` toggles word changes; both start enabled and
  persist across views. Redraw cached outlines without reparsing or reading
  objects, and always enable file rename detection for tree comparisons.
  Keep empty, mode-only, unsupported, binary, and malformed files in the
  view with their headers and an explicit outline status.
  
  Prepare resources with a fresh bounded repository and preserve the active
  merge parent, branch base, staged blobs, and unstaged/untracked contents.
  Drop idle navigation and line-count repositories before waiting in a diff
  view. Share parsed source text and retain detached display data only.
  
  Keep plain `Enter` patch, external-driver, and trusted pager behavior.
  Prevent worktree
  roots from overriding a staged blob or a missing diff side. Update the
  behavioral specification and retain inspection during selections and
  conflict resolution without accepting edits.
- <csr-id-ce08caec82336df90c6c0453dcf7572c809ba1de/> highlight commits without tree changes
  Empty commits look like ordinary changes in history, making it hard to
  spot intentional empty commits or patches that became empty during a rebase.
  
  Show a bold yellow `[empty]` before the title when the commit's tree
  matches its first parent's tree. Compare roots with the empty tree and
  pending replays with their retained display parent, matching the default
  tree diff. Keep the badge in compact and full-actor views, `tix show`,
  and rebase-todo annotations.
  
  Cache the flag with existing commit metadata. Read only commit headers
  and compare tree IDs, without tree or blob walks or additional lookup maps.
  Do not infer emptiness when a shallow parent is absent.
  
  Validate against Git for empty and nonempty roots, ordinary commits,
  first-parent merges, mode-only changes, and pending replays, including
  SHA-1 and SHA-256 repositories. Cover lazy metadata, cache survival during
  lane computation, shallow history, and badge rendering. The Tix test suite,
  strict Clippy, and formatting checks pass.
- <csr-id-7deccddfa1711dbe2846ba51df31951fb482b45c/> store lane children contiguously
  The Linux lane graph retained a separate child vector for each of its 1.35
  million displayed commits. Most vectors contained one child, so their headers
  and allocation capacities cost much more than the edges themselves.
  
  Store child offsets and indices in contiguous arrays, like the parent
  adjacency. Use the offsets as insertion cursors while transposing the parent
  edges, then restore their starts without allocating a second cursor table.
  Preserve neighbor order, direct slice access, and the existing `usize` limits.
  Keep the parent lookup path intact.
  
  The paired Linux probe reduced child storage from 72.84 to 21.47 MiB and total
  retained heap from 748.71 to 697.34 MiB. Repeated neighbor-query checks preserved
  both checksums and showed no slowdown. Regression coverage includes fanout,
  merges, empty graphs, and unknown indices. All 1,039 target tests passed with
  one ignored; Clippy with denied warnings and the workspace format check passed.
- <csr-id-7ec9e7e231e5e0964fb63a50989f4c10e1cb6f68/> avoid temporary history and lane allocations
  The Linux history still produced high startup memory peaks after the retained
  caches became smaller. Hidden-branch analysis built whole-history collections
  even without hidden rows, and lane construction kept sorting scratch alive
  while rebuilding position indexes.
  
  Skip hidden-target analysis when its outputs must be empty, reuse the reachable
  scope when no tips are hidden, and release sorting scratch before constructing
  lanes. Visual counts use the already-built parent-index adjacency instead of a
  second ID lookup table. Direct row lookup and existing ordering stay intact.
  
  Regression coverage preserves hidden-state clearing and empty/merged scope
  behavior. All 1,028 library tests passed with a fresh isolated fixture cache;
  Clippy for all targets passed with warnings denied.
- <csr-id-f219ad6cb3373e618d94c6389881d59817c20eb0/> reduce retained history memory with indexed caches
  Loading Linux's full history retained more than a GiB of Rust allocations:
  five large ID membership sets accounted for 340 MiB, and display ordering
  duplicated IDs already present in the row cache. This put substantial memory
  pressure on an otherwise read-only Tix invocation.
  
  Store editable scope and completed metadata inspection in existing graph-node
  flags. Use index-addressed bitmaps for descendant and ref-tree membership,
  retaining sparse ID fallbacks for commits that have no cached node or row.
  Preserve membership through cache growth and reset it when its index domain
  changes.
  
  Keep display rows in first-insertion order and remove the separate ID-order
  vector. The ID lookup retains both a direct shared row reference and its stable
  cache position, preserving fast point lookups while allowing direct ordered
  projection. `cached_row()` borrows IDs to preserve the original point-lookup
  cost. The display cache keeps its own positions while background workers
  own or extend the topology graph, avoiding shared-dictionary copies or locks.
  Visible row references remain directly available to navigation and drawing.
  No compressed storage is introduced.
- <csr-id-0f7db8607aa58f278cc62c3360508120f2550d84/> navigate the worktree picker with `Ctrl-n` and `Ctrl-p`
  The worktree picker should support the familiar Control-key navigation that
  Byron uses when selecting worktrees. Previously, `tix wt` recognized `j`/`k`
  and arrow keys in the normal list, while `Ctrl-n`/`Ctrl-p` only worked after
  opening fuzzy search.
  
  Accept `Ctrl-n` to move down and `Ctrl-p` to move up through the existing
  selection path, retaining boundary clamping, key repeat, and history previews.
  Document the bindings in the specification and extend the existing key-handler
  regression to cover movement, list bounds, uppercase keys, repeats, releases,
  and unmodified keys.
- <csr-id-f2a453177880ce6bad818de365c647f4179c414c/> query stored tree check-result messages
  Passing-check results now carry QA coverage and timing details, but those
  messages were only available in the interactive commit view. Scripts and
  terminal users need to inspect the recorded result without opening the TUI
  or accidentally toggling the mark through the enrichment command.
  
  Add `tix enrich tree checks-pass --show [--revision REVSPEC]`, also exposed
  through the shared `gix tix` command platform. Resolve the existing target
  syntax and read its exact tree enrichment. Print the stored message bytes
  to stdout, including the emoji and body, without adding a newline or
  applying the TUI's display formatting. A plain passing mark succeeds with
  empty output; an unmarked tree fails with a diagnostic and no stdout.
  
  Make queries mutually exclusive with replacement messages and `--clear`.
  Return before any enrichment update or undo recording, and synchronize
  `spec.md`. Regression coverage uses a prepared read-only fixture to check
  message preservation, revisions and change IDs, shared-tree results, empty
  marks, absent results, and unchanged repository state.
- <csr-id-39393591a3837f3f15da527e8eeac85c8cb34800/> attach messages to tree check results
  QA callers need to distinguish fast checks from thorough runs without accumulating
  separate flags for the same tree. Keep one optional result, with its message and
  check mark updated and undone together in the worktree-local tree note.
  
  `tix enrich tree checks-pass` toggles the result. A positional message replaces
  it, `""` explicitly sets a plain mark, and `--clear` removes the result and its
  message. Targets move to `--revision` so arbitrary message text remains
  unambiguous. Repeating an identical result leaves the notes and undo history alone.
  
  Show the result's title after the selected enrichment note in black on green,
  and its body before the commit message. Use a leading Unicode emoji grapheme
  as the gutter marker without changing the stored message or column alignment.
  Preserve modifiers, flags, keycaps and joined emoji, using Unicode 17 data.
  
  Validate storage, duplicate keys, CLI parsing, undo/redo, rendering and emoji
  classification. All 1,003 Tix tests, formatting and all-target Clippy passed.
- <csr-id-5c8dee9d0cdd7d991b366232eae00179fc26fa39/> show and pin open GitHub pull requests
  Reviewing incoming work in the ref-tree should not require checking out each
  GitHub PR or keeping every contributor's branches in the regular fetch setup.
  Offer an initially disabled **PRs** overlay under View (`v Shift-P`), with
  explicit refresh (`v r`) and labels containing PR numbers, draft state, and
  sanitized titles.
  
  Use authenticated `gh` GraphQL pagination for metadata and a native Git atomic
  fetch for the open PR heads. Keep the versioned JSON snapshot in the common
  Git directory and the heads under `refs/tix/github/`, shared across worktrees
  and excluded from ordinary history. Preserve the last successful overlay on
  refresh errors and reject heads that change between enumeration and fetch.
  
  Pinning prepares the local branch and tracking configuration used for PR work,
  then creates an ordinary symbolic Tix pin without changing `HEAD` or files.
  Preserve existing local commits and configuration, avoid branch-name collisions,
  and verify both fetch and push destinations before reusing a remote or branch.
  Writable forks use a named remote or GitHub URL; read-only and deleted forks
  track the base PR ref. Keep prepared branches when PRs close or pins are undone.
  
  Push renamed branches to their configured upstream, using the fetched PR head
  as an explicit force-with-lease expectation. Reject pushes to read-only PR refs.
  Document the controls, cache lifecycle, and pin behavior in `README.md` and
  `spec.md`, with isolated fetch, pin, push, pagination, and ref-tree regressions.
  
  Windows native CI opens the main repository using its canonical short path
  and the linked worktree using a long path. Compare canonical existing cache
  files to assert shared physical ownership without requiring identical
  lexical directory spellings. The batch-fetch/cache regression passes locally
  with SHA-1/SHA-256 and locked dependencies.
- <csr-id-3d0408d52b590906b786e4a60bc34446c761be84/> pin fetched refs that descend from visible history
  Fetching in the TUI refreshed reference labels without retaining new remote
  tips as view roots, so fetched history could remain invisible. Capture the
  starting history rows, including displayed base rows, and symbolically pin
  refs created or moved by the fetch when their ancestry intersects that view.
  
  Use the fetch outcome's actual destination refs, including custom refspecs
  and commit tags, and traverse every merge parent. Reuse existing symbolic
  pins while preserving direct pins. Leave unchanged and rejected refs,
  non-commit tags, and refs connected only through hidden ancestry unpinned;
  an up-to-date fetch must not restore an intentionally removed pin.
  
  Add isolated fetch regression coverage for new, fast-forwarded, and forced
  refs, second-parent ancestry, annotated and blob tags, pin reuse, and fetches
  that receive no pack. Keep the TUI specification in sync.
- <csr-id-0b5718e3144aa8c494d4fcee0aaccc2e28084bbe/> associate symbolic pin markers with reference labels
  Pins previously appeared once beside a commit's hash, so several references
  at the same commit gave no indication of which one a symbolic pin followed.
  The ref-tree omitted ordinary pin associations altogether.
  
  Preserve each ordinary symbolic pin's exact target label in detached display
  data and prefix that label with the standard Unicode pushpin (`📌`) in history
  and the ref-tree. Keep the label's text style and checkout or hero marker,
  and collapse duplicate pins of one reference. Symbolic aliases remain
  independent from their referents, and foreign worktree HEAD pins follow their
  labels through external commits and attachment.
  
  The monochrome BLACK PUSHPIN glyph was unavailable in the user's terminal
  font, so use the previously working standard pushpin instead. Ref-tree label
  widths, scrolling, clipping, and mouse hits account for its two display
  columns. Omit partially clipped glyphs to avoid corrupting adjacent text.
  
  Direct pins and pins whose labels are hidden or unavailable retain a single
  commit resource marker in the default text color. ASCII ref-tree output uses
  `[pin]`. Keep internal names hidden, preserve the HEAD pin's star-only behavior
  and protected active review-return pins, and update `spec.md` accordingly.
- <csr-id-dba0cb320fd559b0fd41234064ee42ad5f23b290/> choose Alt-click endpoints by the visible line midpoint
  Alt-click previously selected whichever endpoint was closest in full
  displayed row distance, with ties favoring the successor. When scrolling
  hid an endpoint, most of the visible route could therefore select the same
  commit even though the pointer was near the opposite end of the screen.
  
  Split each route's visible screen-space row span at its midpoint in both
  history and the ref-tree. The successor half selects the successor; the
  other half, including an exact midpoint tie, selects the predecessor.
  Clip endpoint positions to the viewport before comparing distances, using
  half-cell units to preserve marker centers and viewport edges without
  rounding. History retains its fallback to the other eligible endpoint.
  
  Keep route hit testing, hover previews, node/text click priority, and
  compressed-summary selection on their existing paths. Update `spec.md`
  and add text and graphics regressions for full, top-clipped, bottom-clipped,
  both-clipped, and one-row spans in both graph views.
- <csr-id-6b1a43708a6ea7929165d6f739a641320e953657/> adapt graphical colors to the terminal theme
  Graph routes and graphical markers used fixed RGB palettes, so their colors
  could disagree with text or lose contrast in a light terminal theme. Query the
  sixteen ANSI slots at startup and resolve both routes and styled markers through
  those colors, reserving bright cyan for previews and using the default foreground
  for the neutral route.
  
  Prefer Kitty OSC 21 with an OSC 4 fallback within the existing 100 ms color-query
  budget. Keep the existing colors when a complete palette is unavailable. Preserve
  partial ANSI reply state and filter delayed replies before command handling,
  without changing ordinary Escape-key shortcuts. No queries run while drawing or
  scrolling; cached graphics retain their startup colors.
  
  Replace literal orange indicators with theme yellow, derive secondary backgrounds
  from the terminal background, and let Markdown code inherit its surrounding
  colors. Progress uses reverse video so it also follows light and dark themes.
  
  Keep the direct Unix `rustix` dependency and its generated `Cargo.lock` entry together:
  Cargo rejects either half of that dependency change when building with `--locked`.
- <csr-id-97ed6e8fb5772136bc4e3e45743e9bf2a664bbde/> align and style command palette columns
  Command shortcuts previously followed each action label, leaving their positions
  ragged even when the palette had room for a shared column. Measure the available
  catalog in display cells and render groups, labels, and shortcut sequences in
  separate columns, keeping their positions stable while filtering and scrolling.
  
  Use bold cyan for numbers and shortcut keys, dim secondary metadata, and give
  the selected row uniform bold reverse video. In narrow menus, hide groups and
  clip labels before omitting shortcuts. Keep Unicode clipping and the AutoMerge
  input picker on the shared menu renderer.
  
  Cover alignment, filtering, narrow widths, Unicode labels, and selection contrast
  with rendered-buffer regression tests, and update `gix-tix/spec.md`.
- <csr-id-0487c023e86889c24d9e4ac512e1c7264dff22c5/> position selected rows with Vim viewport commands
  Moving a selected commit or path to a useful screen position previously needed
  manual panning. Add `zz`, `zt`, and `zb` to place that row at the viewport center,
  top, or bottom without changing the selection or horizontal scroll. Reuse the
  existing scroll limits, choosing the nearest valid placement at content edges.
  
  Use displayed rows in history, compressed summaries, ref-tree rails, and focused
  changes panes, including separator rows. Apply each request once after drawing
  has established the final pane bounds, so closing prefix help does not skew the
  placement. Cancel requests superseded by navigation or focus changes. Preserve
  compressed summaries and count anchors; fullscreen messages have no selected
  text row and do not offer these commands.
  
  Expose a `z position` footer group with the existing tap and hold behavior, add
  the commands to `?` help and the searchable `p` menu, and support the `z ` query
  scope. Completing `zz` must not rearm a hold, and repeated completing keys must
  not acquire their ordinary meanings after the menu closes. Keep viewport
  commands read-only during tree selection and paused rebase inspection.
  
  Cover positioning with real rendered bounds, compressed rows, change separators,
  edge clamping, one-shot lifecycle, menu discovery, key sequences, and overlapping
  key repeats/releases. Update the specification and README.
  
  Validation includes the `gix-tix` tests with `sha1`, formatting, and Clippy with
  warnings denied. Native terminal interaction was not exercised.
- <csr-id-8e6d76a34fff77fe2a886992cf4859d33bc184fb/> preview and select graph routes with Alt-hover
  Shift previews previously followed the selected row even when the pointer was
  on another graph line. Let Alt (Option on macOS) hovering a line temporarily
  replace those highlights in history and the ref-tree. Alt avoids the terminal's
  Shift-click text-selection override. Keep Shift's keyboard-driven selected-row
  preview independent: leaving the lines or releasing Alt restores it if Shift
  remains held. Alt-clicking a hovered line selects and reveals its nearest
  selectable endpoint by displayed row distance, preferring the child on a tie.
  Keep marker and label clicks unchanged, and select compressed summaries without
  expanding them.
  
  Retain route identity alongside visible geometry rather than deriving it from
  colors or adding it to graphical tile encoding. History hit data captures both
  endpoint commit IDs so a stale rendered frame cannot select replacement rows.
  Ref-tree sidecars follow shared tails and count-boundary splits. Resolve cell
  coordinates using curve or glyph geometry; tightly packed lines sharing a cell
  choose the route nearest its center, with stable crossing priority independent
  of highlights. Mouse reports currently provide no sub-cell position.
  
  Reuse the retained viewport for hit testing and redraw on route changes, without
  recomputing lanes for ordinary motion. Remap stationary pointers after scrolling
  or layout changes. Respect clipped panes, popups, numbered navigation choices,
  focus loss and external-tool handoff. Read modifier state from mouse reports;
  enhanced keyboard events update hover when Alt is pressed or released over a
  stationary pointer. Track left and right modifiers independently and preserve
  ordinary Alt-modified shortcuts. Interactive fallback text retains local
  geometry for hover; non-interactive text sizing still skips it.
  
  Cover geometry and palette-independent route identity, checkpoints, fractional
  strands, selection overrides, nearest endpoints, compressed rows, stale history
  frames, clipping, stationary scrolling, count boundaries, overlays and offscreen
  ref-tree jumps. Cover independent Alt/Shift state, modifier release and lifecycle
  recovery. Synchronize the behavioral specification.
  List both Alt/Option gestures in history and ref-tree keyboard help and the
  README, with rendered-help regressions covering discoverability.
- <csr-id-d39dfdcf198dd6f1074fd4c22680d8db72c23f1a/> use an arrow mouse pointer
  Mouse input selects Tix rows, but Rustty can retain the text-selection I-beam.
  Request the normal arrow using the Kitty pointer-shape protocol whenever Tix
  captures input. Reuse terminal recognition without requiring graphical tiles or
  cell pixel dimensions, and send no pointer commands to unknown or multiplexed
  terminals.
  
  Set the arrow after enabling capture. Reset to text after disabling capture,
  then send Kitty's empty reset to release the override. Ghostty and Rustty accept
  only the literal shape names and ignore the empty reset. Keep these commands in
  the shared input lifecycle so exit, panic cleanup and external-program suspension
  reset the pointer, and resuming input selects the arrow again. Noninteractive
  output does not change the pointer.
  
  Add focused protocol coverage and update the terminal lifecycle specification.
  Validation: all 917 `gix-tix` tests with `sha1`, package formatting, and Clippy
  with warnings denied pass. Live terminal rendering was not exercised.
- <csr-id-8d3b74a4c0e8a0b1846846c6f75d38666a326b6b/> round graphical ref-tree bends
  Ref-tree connectors used cell-local elbows even in Kitty-compatible terminals,
  while history already had sampled curves. Reuse that curve geometry across
  ref-tree rows and ease shared-parent junctions into their vertical stems.
  
  Retain explicit graphical routes when splitting a node and its connector into
  separate rows, keeping straight stems beside the node and starting each connector
  at the next row boundary. Round the complete cached layout before clipping so
  curves remain aligned while panning. Preserve existing node and count-boundary
  positions, labels, route colors, highlights, scroll bounds and mouse targets.
  The text fallback retains its existing cell connectors.
  
  Keep the existing ref-tree layout tests unchanged and add focused coverage for
  curve metadata, shared-parent easing and unchanged layout/fallback paths, both
  with and without reachability boundaries. Update the ref-tree specification.
- <csr-id-13a08a20febc070e8218939c2e9b492a33e9358f/> select visible rows with mouse clicks
  Mouse capture was already enabled, but button presses were ignored. Allow a
  left-button press on history text or a commit marker's cell to select its row.
  Support HEAD markers, review diamonds, compressed-history circles and their
  count labels in both text and Kitty rendering. Select changed-file text and
  focus its pane, and select ref-tree markers or labels without pinning them.
  
  Record clipped hit regions while drawing, using the final lane positions,
  metadata alignment, viewport offsets and text widths. Reuse the history region
  allocation between frames. Cover those targets with inert regions wherever
  panes, dividers, notices or popups are drawn; graph connectors and trailing
  whitespace have no target. Keep the ref-tree's count anchor and panned viewport
  when selecting a visible node.
  
  Route history and file clicks through ordinary selection actions. Capture the
  history row's commit identity as well as its displayed index, so a delayed draw
  after a background refresh cannot redirect the click to another commit. Clear
  ref-tree targets when its layout is invalidated. Respect focus, entry-number
  and numbered-topology prompts, and tree-selection eligibility and stages.
  Allow click navigation during paused rebase sessions, and prevent ref-tree
  clicks from falling through to history targets. Selection never opens a diff,
  expands a summary, checks out a commit or changes a reference.
  
  Regression coverage exercises graphical and text markers, horizontal and
  vertical panning, wide glyph cells, compressed rows, stale history identities,
  file dividers and focus, fullscreen panes, popup occlusion, ref-tree clipping,
  layout invalidation, count anchors and modal choices.
- <csr-id-081299dac0b678ad9fb78f3b78e10d8aa0e6cdc8/> separate graphical routes sharing a commit lane
  Petal's three child connections to `5450d57` collapsed onto the same
  pending-parent rail. Their colors and selection overlapped for several rows,
  hiding the individual connections even when the primary route kept its color.
  Preserve every child-to-parent connection until its actual parent marker.
  
  Assign stable slots from the complete displayed history. The established
  first-parent route keeps the commit-column center; other connections occupy
  slots one third of a terminal cell apart on its right. Size each column from
  its rightmost active slot, leaving at least two thirds of a cell before the
  next column and using a one-cell minimum. Future children do not reserve blank
  gutters. Crowded bundles expand as their strands arrive, without reassigning
  slots or merging connections. Metadata alignment and horizontal scrolling
  include the actual graph width.
  
  Reuse graph edge indices for active-route checkpoints, with colors and slots
  stored separately from logical commit columns. Reconstruct selections by the
  exact child/parent edge, so highlighting one connection does not select its
  neighbors after their source commits scroll away. Keep the compact text and
  ref-tree layouts.
  
  Extend graph tiles with fractional endpoints and explicit arrivals at the
  parent marker. Match neighboring curve directions at exact third-cell
  coordinates, render each strand independently, and retain cells touched by
  fractional stroke coverage. Preserve the existing route palette and mainline
  ownership policy. Teach graphical tagging to include edge-only cells.
  
  Avoid generating the discarded text graph for Kitty frames. Bound chamfer
  updates to each route's cells, reuse the junction table across rows, and skip
  shared-junction easing for strands whose boundary positions are unique.
  
  Regression coverage includes the three-connection Petal topology, twenty
  separate incoming routes, delayed arrivals widening a compact gutter without
  breaking position/color/highlight continuity, selection across checkpoints,
  fractional encoding, explicit arrivals, and tile coverage at several cell
  sizes. Adapt route-color assertions to the fractional slots and closer columns;
  keep the direct-route geometry tests.
- <csr-id-8eb581d73c37cfb10f91466689a7d8d8153b90c7/> round graphical history bends
  Dense history graphs make sharp transitions and shallow branch departures
  conspicuous. Keep commit positions, lane endpoints, and collinear runs intact,
  and soften direction changes with broad quadratic curves sampled into six
  segments.
  
  Match unique incoming and outgoing routes and carry their neighboring slopes
  through graph-tile encoding. Trim adjoining segments by up to one cell width,
  capped at 40% of the row height. Generate shared corners in local coordinates
  so both rows use the same samples. Reduce shallow turns when necessary to keep
  highlighted strokes and antialias coverage inside their existing tiles.
  
  At node departures and multi-route junctions, add vertical end legs and local
  rounded elbows within each edge's row and lane span. Departing legs use half
  of the edge's available height; arriving legs use the bottom quarter of the
  row. This prevents a relocated shared-parent rail from bending into the current
  child's marker, as seen around `f2b42b2` in Petal. Passing rails also leave a
  small marker gap; actual node connections stay continuous. Carry the resulting
  straight-run slopes, including fractional cell slopes, across unique row
  boundaries. Render two context rows on either side of the viewport: a neighboring
  row's opposite junction can change its visible slope.
  
  Average four subpixel stroke samples to avoid the apparent loss of weight on
  diagonal and curved routes. Preserve center-sample color priority so existing
  rails keep their color at joins. Skip the extra samples where center distance
  proves their coverage is uniformly empty or full.
  
  Focused regression tests cover visible rounding, shared samples, node and
  junction tangents, shallow-route clipping, stable stroke weight, encoding,
  colors, and viewport/checkpoint consistency. Existing direct-route inputs stay
  unchamfered, and color checks retain their RGB invariants with the new alpha
  coverage. Update the graphical history specification alongside the rendering.
- <csr-id-4ee7be767732b376fef80d58b3cd472b9229b637/> draw straight graphical history routes
  Merge-heavy histories such as Linux make stepped graph routes hard to follow.
  Draw each history transition directly between its endpoints at the terminal's
  actual cell dimensions, preserving route colors, node styling, and cyan
  navigation previews. Remove bend ranking and detour metadata from graph tiles.
  
  Keep unrelated crossings distinct with consistent direction-based priority for
  equal slopes and clearance along the overpassing stroke, including shallow
  crossings. Text graphs and the ref-tree's connector layout retain their geometry.
  
  Treat the 1,024-image cache size as a reuse target so every visible tile variant
  can stay graphical. Reuse images and placements, evict unused images under
  pressure, and reclaim excess images after draws and clears.
- <csr-id-46836ccc9202296c72c93f4f7332b4e3282d7589/> preview every topological route while holding Shift
  The selected-path preview only appeared after an ambiguous topological move,
  so it did not show available directions before moving or expose a unique
  parent or child route. With enhanced Kitty keyboard reporting, holding Shift
  highlights every available route above and below the current selection in both
  history and the ref-tree when no numbered path choice is active.
  
  Render the union of routes to the existing topological destinations, including
  contracted paths that reconverge and compressed display rows. A numbered choice
  takes priority: highlight only its selected route, including while cycling with
  Shift held. Finishing or cancelling the choice restores all available routes if
  Shift remains held. Releasing Shift leaves the ordinary or pending-choice
  preview. Movement, immediate navigation to a unique destination, choice cycling,
  submission, and cancellation keep their existing behavior.
  
  Track left and right Shift independently, request redraws without treating a
  modifier press as a command, and clear transient state on focus changes or
  before another input loop or external program can consume a release.
  
  Tests cover protocol gating, both Shift keys, focus and release recovery,
  single routes in both directions, reconvergence, dead ends, compression,
  multiple routes across checkpoints, both renderers, numbered-choice priority,
  cycling, and restoring all routes after cancellation. The focused topological
  and held-Shift suites pass at this commit.
- <csr-id-a47e4a69990119b3653fd8de99cbeaec1b8b867e/> preview the selected topological navigation path
  A pending parent or child choice previously showed only a number in the source
  commit marker, making it difficult to see where Enter would move the cursor.
  Highlight the actual chosen route in history and the ref-tree, including
  contracted commits, compressed segments, and reachability boundary connectors.
  
  Keep the candidate traversal's predecessor path and carry selected incoming
  and outgoing edges through lane rendering. Kitty draws the chosen path with a
  thicker cyan stroke above unrelated crossings; text rendering emphasizes its
  glyphs while preserving commit marker colors. Cycling refreshes the preview,
  submission or cancellation clears it, and a display graph rebuild cancels
  stale indexed choices. Ref-tree placement is refreshed when the chosen edge
  changes, including when counts stay anchored elsewhere.
  
  Regression coverage exercises both renderers, parent and child choices,
  contracted and compressed paths, clipping/checkpoints, shared-parent lanes,
  cache invalidation, node colors, crossing priority, and graph changes while a
  choice is pending. Validate with the `gix-tix` test suite and raster previews.
- <csr-id-5ff97de2c42a495b54a8efda3bc66476148d4785/> draw connected commit graphs with Kitty graphics
  Text cells cannot connect adjacent commit discs or distinguish overlapping
  lane shifts reliably. Preserve each visible edge's endpoints and render
  cell-sized curves, circles, review diamonds, and compressed-history rings
  with the Kitty graphics protocol. Keep HEAD and navigation labels as text.
  Rounded ref-tree connectors use the same tile backend.
  
  Cache uploaded tiles per instance and reuse their placements. Redraws remove
  covered placements, pixel-size changes rebuild tiles, and terminal suspension,
  normal exit, errors, and panic restoration delete only owned image numbers.
  Normal-screen exit restores Unicode graph cells before deleting images.
  
  Track per-image placement counts so cache eviction never scans every visible
  placement for each cached image. A Linux scrolling profile attributed 96% of
  main-thread CPU during sustained scrolling to that nested search after the
  1,024-image cache filled. Reject new variants in constant time while every
  cached image is still visible, and release obsolete placements before looking
  up replacements so the same frame can reuse newly free slots. A 200-by-80-cell
  counting-writer benchmark with 1,200 variants improves saturated warm frames
  from 1,423 ms to 2.32 ms with identical output volume; ordinary cached frames
  remain about 2.1 ms.
  
  Recognize Kitty, WezTerm, and Ghostty conservatively and retain text output
  for other terminals, multiplexers, unavailable cell geometry, and diagnostic
  runs. Avoid graphics queries because the current input parser would interpret
  APC replies as key events. Ordinary text cannot opt into internal tile decoding.
  Default terminal colors are queried; indexed colors use xterm RGB values.
  
  Shared memory is not a shared terminal texture cache: Kitty unlinks its POSIX
  shared-memory input after reading. Small cached tiles therefore use portable,
  quiet, chunked direct transfers without new dependencies or retained files.
- <csr-id-1f3266fcf5090f219027ac3d3fb40d74ad223e5c/> return to history before quitting the ref-tree
  The ref-tree previously treated `q` as an immediate application exit,
  so it bypassed the history view's panel-closing sequence introduced in
  8dfa946af097553cb92c64f87e4a947e523566dc. Return to history first so
  subsequent quit actions close the commit message and changes panes before
  exiting.
  
  Route the key through the existing ref-tree action handler and reuse its
  history-return behavior. Close shortcut groups, cancel any pending
  navigation choice, preserve history's panels and the ref-tree selection,
  and ignore quit repeats and releases. Returning also works during a
  background task; the existing normal-exit guard still applies in history.
  Keep `Ctrl-C` as direct force quit and label the footer `q history`.
  
  Synchronize `spec.md` and cover key/action dispatch, panel-closing order,
  background tasks, navigation-choice cancellation, force quit, and the footer.
- <csr-id-cf04efdb4e78f99b87baabc8b1e2d3034df8e47d/> navigate full-screen commit messages with familiar keys
  Full-screen commit messages previously supported full-page scrolling, but
  `j`/`k`, half-page controls, and boundary keys still navigated the hidden
  history. Route these existing actions to the message offset while its pane
  is full-screen, preserving the selected commit even when all content fits.
  
  `j`/`k` and arrow keys scroll one line, `Ctrl-d`/`Ctrl-u` scroll half the
  message viewport, and `g`/`Shift-g` or Home/End jump to its bounds. Clamp
  all movement and advance at least one line for a tiny half-page viewport.
  Keep side-pane navigation unchanged and advertise the new controls only
  when the full-screen message overflows.
  
  Update `gix-tix/spec.md` and tests for offsets, clamping, fitting messages,
  returning to history, key decoding, repeats, releases, and status hints.
- <csr-id-9e6c29a54bec60095fa83decbbf48b397f15119d/> close panels before quitting with `q`
  Previously `q` returned focus from a changes pane to history, while pressing
  it from history exited even with the commit message or changes views open.
  Make it unwind those views in a predictable order: close the commit message,
  disable both changes panes regardless of focus, and only then exit tix.
  
  Reuse the existing panel toggles so closing resets their view state. Detect
  changes-mode transitions in the event loop so closing through `q` also joins
  diff workers and disables worktree monitoring. Panels can close during a
  background task; the existing exit guard still applies once they are closed.
  Ignore quit repeats so one held key cannot dismiss successive panels.
  
  The footer describes the next quit action, and the commit pane advertises
  `m`/`q` close. `Esc` still returns focus from changes to history, and `Ctrl-C`
  still forces exit. Keep the specification and regression tests synchronized.
- <csr-id-2c8129e7ac4bf44441da9a0d74db6a4b166e68b7/> make the commit view expandable to full-screen
  The commit message pane used half the terminal width and showed its status
  only when the message overflowed. That left its viewing controls undiscoverable
  for short messages and provided no way to use the whole screen for reading.
  
  Bind backtick to expand an open commit pane and restore its side-pane layout.
  Reuse the bottom-margin status for the expand/restore and close controls,
  showing page-navigation keys only when the rendered message overflows.
  Closing the pane resets its size for the next opening. Full-screen paging
  stays in the message, and covered changes panes cannot take keyboard focus.
  Keep notices and prefix popups available over the expanded view.
  
  Update `gix-tix/spec.md` and regression coverage for the binding, layout,
  overflow hints, paging focus, and closing/reopening behavior.
- <csr-id-2992e57818f7d428ca3f08e837a8ba7863407171/> condense ref-tree controls into prefix menus
  The ref-tree footer listed tag and count state alongside keyboard, mouse,
  paging, pinning, and return shortcuts. Most controls were clipped at normal
  terminal widths even after Actions gained a prefix popout.
  
  Keep the ordinary footer to `p command`, `v view`, `a actions`, `? help`,
  and quit. View contains tag and count-anchor commands and their current
  state. Help contains top/root selection and return-to-history commands,
  followed by the direct navigation and pinning hints. Preserve the immediate
  child-choice controls in the footer while topological navigation is pending.
  
  Share command bindings, menu balancing and scopes, wrapped popout rendering,
  held-prefix help and single submission with history. Preserve direct keys
  and keep View open for consecutive display changes. Refresh prefix styling
  when a held gesture is cancelled during drawing, so hidden selections do not
  leave a stale highlighted footer label.
  
  Regression coverage verifies the compact footer, moved hints and count state,
  View and Help dispatch, held command submission, menu scope, and independent
  history bindings. The implementation, tests, and `spec.md` form one patch.
- <csr-id-d56f2987b6429879bea84771900f8112342b0b59/> share action prefixes and menus with the ref-tree
  The ref-tree previously used a separate `e edit` sequence and inline hints,
  so its reference operations behaved differently from the history Actions
  prefix. Replace it with `a actions` using the shared command catalog, popout
  renderer, held-prefix gesture handling, and command menu.
  
  Offer `a i` for pinning displayed references, `a d` for eligible local branch
  deletion, and `a r` for uniquely mapped remote reference deletion. Bare `p`
  opens the node's available commands; `<enter>` still pins directly. Preserve
  protected-reference rules and keep tree command identities distinct from
  history operations sharing the same shortcuts.
  
  Taps toggle the group and allow consecutive actions; holding browses the
  rendered commands with contextual help and submits once on release or Enter.
  Navigation, Escape, competing input, and unavailable popouts retain the
  history cancellation rules. Menus share scoped filtering, numbered commands,
  exact-command recall, and redraws from the cached tree background.
  
  Update `spec.md` and cover prefix toggles, deletion eligibility, pinning,
  held selection and submission, shortcut colors, small-terminal cancellation,
  and command-menu filtering, recall, and cached redraws.
- <csr-id-9573961958942819de2a413f41fdd74c57d61ae8/> offer every configured agent trailer value
  Treat `tix.trailer.assistedBy` and `tix.trailer.coAuthoredBy` as
  multi-value settings so switching models does not require replacing the
  previous identity. The commit editors previously used only the last
  configured value, hiding other models declared in the same or earlier
  configuration sources.
  
  Read every value with its containing section and offer all identities in
  configuration order in new-commit and reword editors. Keep each value's
  source comment, validate every configured value, and retain built-in
  defaults only for unset keys. Existing trailer keys still suppress all
  suggestions for that key, and each suggestion remains an explicit opt-in.
  
  Update `gix-tix/spec.md` and cover repeated local values, API overrides,
  repeated identities, source provenance, and invalid earlier values followed
  by valid ones. The new regression failed before the implementation.
- <csr-id-4bbee8d7b19bd4d746a243a50100903af26bbfed/> list and recover saved stashes
  Saved work could become invisible when its associated commit left the Tix
  view. Expose `tix stash list` independently of history decorations, including
  orphaned, malformed, and unreadable associations as well as current-worktree
  review stashes. Print the stash object, original base, state, and full ref.
  
  Add `tix stash restore STASH` to restore a chosen reference or unique object
  prefix at the current checkout. Reject ambiguous selections, apply the
  captured object ID, and consume only the selected unchanged reference after
  successful restoration. Failures return an error and retain all saved state.
  Save and restore feedback goes to stderr; listing remains read-only and works
  while a rebase is paused. Document a visible TODO commit for longer-lived work.
  
  Regression coverage restores staged, unstaged, and untracked state after an
  external Git rewrite, checks orphan discovery and read-only enumeration, and
  verifies ambiguous selections and failed restores preserve recovery refs.
  All 22 stash-related tests and 81 CLI tests pass, as do formatting and Clippy.
- <csr-id-c3e7e5e615ae8d4763a0d7b0b959a0761e95dfbc/> color action shortcuts cyan
  Underlined shortcut characters were easy to overlook, and explicit hints
  such as `p command` and signature verification need the same emphasis.
  Use cyan for action and prefix keys in the footer, prefix popups, and pane
  status lines while retaining their labels and bindings.
  
  Keep the cyan on shortcut glyphs when their containing group reverses its
  colors. Held selections retain their bold styling and inactive toggles
  remain dim. Navigation hints, command-picker shortcut sequences, and
  history badges keep their existing styling.
  
  Update `spec.md` and the existing UI regression assertions for normal,
  reversed, wrapped, and held states, including signature verification and
  pane hints. Validate the UI tests with `sha1` and with
  `sha1,blocking-network-client`, plus the crate's formatting check.
- <csr-id-191e581764dc4aaf492846270856273757a0f6f5/> group worktree conflicts above other changes
  Unresolved paths were mixed into the unstaged group below staged changes,
  which could hide conflicts that needed attention. Order worktree status as
  conflicts, staged changes, then unstaged and untracked changes, retaining raw
  path order within each group and keeping file diffs paired with their paths.
  The shared status conversion applies this order to monitored refreshes too.
  
  Show an `↑ conflicts ↑` divider below conflicts when another group follows,
  with a bright-red rail matching the conflict markers. Keep the existing green
  `↑ index ↑` divider below staged entries and account for both non-selectable
  rows in pane sizing, paging, scrolling, and overflow counts.
  
  Update `spec.md` and regressions for two real merge conflicts alongside staged
  and unstaged paths, monitored status, both divider rows, and path navigation.
- <csr-id-f6f7dce11896972157108e3f19ee03312725ea08/> skip notifications for ignored worktree files
  Avoid invalidating the changes pane when ignored files are written in
  directories that still need native watches. Select the repository monitor's
  `ExcludeIgnoredFiles` mode when Tix starts worktree monitoring or enables it
  again. The monitor preserves tracked paths and signals that may require
  directory reconciliation.
  
  Keep ignore-rule and attribute invalidations for real status dependencies.
  Cover re-enabling subscriptions alongside option preservation and document
  which worktree events reach status.
- <csr-id-a305d40422b787638656ac7e51a75bb258699536/> consume monitored status snapshots
  Tix needs repeated status queries without rebuilding the worktree view
  or recomputing line counts for unaffected files. Consume the status
  monitor's refresh coverage and deltas. Recompute counts for covered
  worktree paths even when their status classification stays the same.
  
  Reuse line counts for unchanged staged blobs while indexed attributes,
  external and `info/attributes` paths and contents, and resolved configuration
  with its source and trust metadata continue to match. Reopen diff workers
  when configuration changes and rebuild their attribute stacks per batch.
  Publish the cache key only after display population succeeds, and recover
  with a full refresh after discarding an update.
  
  Use the same three-worker limit as `gix status` on macOS to reduce system CPU
  use during hunk staging. Preserve the limit when coverage changes. Keep
  filesystem servicing and snapshot deadlines separate while the view is
  hidden, and clear watch warnings after coverage is verified again.
  
  Service project and submodule notifications together between snapshots.
  The changes pane acquires a worktree status handle on demand and releases
  it as soon as the checkout is clean. The project keeps observing its
  submodules, so a submodule-only commit can bring the gitlink back into
  the pane after its cache was released.
  
  Keep the implementation, regressions, and Tix specification together.
  Cover unchanged and changed staged blobs, multiple rows sharing a path,
  and changes to indexed or external attributes and configuration. The
  worker limit and staged line-count reuse adapt `26c9266163` and `8119f511e8`.
  
  The Windows x86_64 and ARM64 test jobs timed out waiting for the gitlink
  after cleaning the checkout. Let native watches settle before committing
  in the submodule so cleanup notifications cannot obscure the event under
  test. A full worktree invalidation also schedules a refresh. Verify the
  changes pane shows the submodule without an explicit invalidation.

### Bug Fixes

- <csr-id-43e8a1f10c525f18e95dd6962d4d046e34daa430/> avoid quadratic cost of long lines in structural diffs
  Opening a structural diff parses changed files from the repository, so a
  commit from someone else can supply the input. Each declaration is
  padded to its source column, by copying everything before it on its line
  with non-whitespace turned into spaces. With many declarations on one
  line, time and memory grew with the square of their number. A 100 KB
  line of 10,000 empty Rust functions took 1.2 GB of memory. Python
  assignments separated by semicolons had the same problem.
  
  The padding has been there since structural diffs were introduced, to
  preserve the indentation of declarations. It also indents fields of
  tuple structs, which are often on one line, so keep it, but limit it to
  256 characters. Keeping only the whitespace at the start of the line
  would change how those fields look, and wouldn't help if there is a lot
  of it.
  
  Finding the start of the line for each declaration also took quadratic
  time. With only the padding limited, 200,000 empty modules on one line
  still took 15 seconds. Use the column that `tree-sitter` already
  provides. If the line starts with a lot of whitespace, checking if each
  closing brace has only whitespace before it was slow as well, so check
  backwards from the brace. Those modules now take 0.8 seconds, and the
  10,000 functions take 17 MB.
  
  In about 80,000 Rust, Python, and TOML files from published crates and
  local Python installations, this changes the outlines of only 50. All
  are generated bindings with lines longer than 256 characters.
  
  Structural diffs aren't in any regular release yet.
- <csr-id-7a3a5ff3bfa9a998dbda2d7f3666438fac3e02e6/> keep files without an outline when hiding modifications
  With modifications hidden in a structural diff, modified files are only
  kept if their outline has additions, deletions, or renames. If a file
  couldn't be outlined, for example because of a syntax error or because
  it is nested too deeply, it was left out without a warning, even if it
  added declarations. If it was the only changed file, the view said "No
  additions, deletions, or renames."
  
  Keep such files, so that the view says that the outline is unavailable
  and why. Files in unsupported languages never have an outline, so keep
  leaving them out. The test that was added with the filter checks that.
- <csr-id-fd39af5d2f86241018f2dfe26ec518c22e04ebd7/> allow some wide whitespace in Python in structural diffs
  Structural diffs report an error for Python files with any run of
  whitespace wider than 256 columns, because enough indentation levels
  crash `tree-sitter-python`. That also rejects harmless files, such as
  ones with 260 spaces in a string.
  
  A few wide runs can't cause the crash, which takes at least 384 levels.
  Each level is at least a column wider than the one around it. So at most
  256 levels fit in 256 columns, and every further level needs a wider run
  of its own. Only report the error if there are more than 100 of those,
  which limits the number of levels to 356.
  
  Checking if a wide run is indentation would be more precise, but that
  depends on strings, comments, and line continuations, and a mistake
  could bring the crash back.
- <csr-id-7a256fac39580a645a72b95f0d016259da528515/> avoid crashes on deeply indented Python in structural diffs
  Opening a structural diff parses changed files from the repository, so a
  commit from someone else can supply the input. The scanner in
  `tree-sitter-python` 0.25.0 saves its open indentation levels in a
  1024-byte buffer. It checks that one byte is left, but then writes two.
  If an odd number of strings is open, it writes one byte past the end,
  and `tree-sitter` aborts the process.
  
  A string inside 511 nested `if` statements is enough. With 255 nested
  f-strings, 384 levels are enough. This has been possible since
  structural diffs gained Python support.
  
  The problem is reported upstream with a one-line fix, in
  https://github.com/tree-sitter/tree-sitter-python/issues/350 and
  https://github.com/tree-sitter/tree-sitter-python/pull/351. But the pull
  request has been open without a maintainer's review since September
  2026, and the latest commit on the default branch is from September
  2025. Structural diffs aren't in any regular release yet, so don't wait
  for that to keep the crash from being released with them.
  
  Instead, report an error for Python files with more than 256 columns of
  consecutive whitespace. Each level is at least one column wider than the
  one around it, so this keeps the number of levels safe without having to
  tokenize Python. It can reject harmless files, but the widest whitespace
  in about 7,800 files from local Python installations is 72 columns. The
  check can be removed once there is a release with the fix.
- <csr-id-eab76a10ed4fbd6de7077a339a9027b5f9be8dbb/> avoid stack overflows on nested code in structural diffs
  Opening a structural diff parses changed files from the repository, so a
  commit from someone else can supply the input. Outlining recurses into
  nested modules, types, and `cfg()` predicates without a limit, as do
  rendering and dropping the outline. Enough nesting overflowed the stack,
  which aborts `tix`. Most of the recursion has been there since
  structural diffs were introduced, and nothing suggests the lack of a
  limit was deliberate.
  
  This runs on the main thread. With the 8 MiB stack that is usual on
  macOS and Linux, a release build aborted on a one-line file with 20,000
  nested modules. With 1 MiB, the default on Windows, about 700 were
  enough.
  
  Measure the depth of the syntax tree without recursion, and report an
  error for that file if it exceeds 256. This limits every outline
  function that recurses into nested Rust or Python code, except for
  `cfg()` attributes inside function bodies, so those functions can stay
  simple. At the limit, nested modules need less than 256 KiB of stack in
  a release build and 768 KiB in a debug build.
  
  Don't count function bodies, as they aren't outlined, and method chains
  in them can be deep: one function in the build script of `curl-sys`
  reaches 339 levels. Without those, the deepest of about 33,700 files
  from published crates and local Python installations has 130 levels.
  Inside function bodies, only `cfg()` attributes are evaluated, so limit
  that recursion separately.
  
  Only check Rust and Python. The TOML outline doesn't look inside values,
  and Markdown can't be nested deeply enough to overflow the stack.
  
  Structural diffs aren't in any regular release yet.
- <csr-id-a4413d461faefcd0963c9abaeac74862541f88b3/> avoid crashes on Markdown in structural diffs
  Opening a structural diff parses changed Markdown files from the
  repository, so a commit from someone else can supply the input. With
  `tree-sitter-md` 0.5.3, a line with 255 nested block quotes, which can
  be just 255 bytes, aborts `tix`. The block scanner copies its open
  blocks into a 1024-byte buffer without checking that they fit, and
  `tree-sitter` only asserts the length after the out-of-bounds write.
  
  Require `tree-sitter-md` 0.5.4, which limits the number of open blocks
  and parses further markers as text. Raise the requirement as well as
  the locked version, so that builds with other lockfiles can't select
  the affected release. `tree-sitter` itself can stay at 0.26.13, because
  the bug is in the Markdown scanner.
  
  The new version also fixes two other problems that repository content
  could trigger, according to its upstream reports:
  
  - On Linux with glibc, a digit followed by a non-ASCII character where
    a list marker can start could cause a segmentation fault.
  - Long runs of `*`, `_`, `` ` ``, or `~` took quadratic time to parse.
  
  Structural diffs aren't in any regular release yet, so this keeps the
  crashes from being released with them.
  
  The regression test aborts the test process with 0.5.3.
- <csr-id-876da30511adb840c5533e4dea68b01527d75656/> honor repository sync policy when writing the index
  Tix can construct an index directly from a conflict plan, rebuild it
  from a tree during rollback, or update selected paths in an existing
  index. All three writes need the same repository policy regardless of
  where their index came from.
  
  Pass the resolved `core.fsync` and `core.fsyncMethod` selection alongside
  sharing permissions to `File::write()` in one place. Exercise conflict
  publication with `core.fsync=index` and verify that the repository held
  across the pause retains the configured method.
- <csr-id-5baf898973e47e99b28b41279be249081de2cb97/> check close before replacing the PR cache
  Publish the cache through `gix_lock::File::commit_closed()` so a deferred
  write error leaves the last successful snapshot in place. Exercise cache
  publication and lockfile cleanup in the existing refresh test.
- <csr-id-45fb0667a8ba9d33fae961985a1114d93a42ea86/> allow pushes above already published pending history
  Tix blocked a fast-forward of `tix-improvements` because a commit far
  behind the destination tip carried an old replay marker. The two
  outgoing commits were final, and replaying the ancestor would rewrite
  history already on the remote.
  
  When the visible-history check finds a pending commit, ask Git for the
  push mapping and destination tip with a dry run. Exclude that tip's
  ancestry from the check and bind the push to the observed tip with an
  explicit lease. Inspect the original commit objects while keeping the
  existing source locks. An initial non-fast-forward rejection still
  requires confirmation, and the force retry validates again.
  
  Cover a mapped remote branch with a published pending ancestor, a
  confirmed force retry, and deletion of the destination both before
  validation and between validation and the actual push.
- <csr-id-91dc2578e43f966495fd292c2919b1581e91b7a9/> scope direct edit checks to affected commits and their parents
  While fixing pushes above already published pending history, Tix also
  refused to amend a finalized commit over 100 commits away from the
  pending replay. An immediate finalized parent already supplies the
  recorded tree for the edit.
  
  Extend the scope used by rewording to direct content edits. Check the
  affected checkout path and the edited commit's immediate parents for
  content changes. Keep the existing handling for pending parents,
  metadata-only edits, reviews, and saved plans.
  
  Test an index amend above a finalized parent and an older pending
  commit, including the resulting tree, parent, and final state.
- <csr-id-60a313fa93dfcdafc338e2966183284531753948/> log causes of worktree status failures
  A failed worktree refresh after a large amend left stale rows visible until
  the retry deadline. The warning showed only the outer status error, so the
  log could not identify the operation that failed.
  
  Record the full error chain, the checkout's private Git directory, the
  requested refresh mode, and the elapsed time of the failed attempt. The
  checkout identifies the affected UI when several instances share a daily
  log. Exercise the warning with a wrapped I/O error.
- <csr-id-2712c1a6b8864da4758b5d7a08f7404c585e1d5a/> allow rewording above untouched pending history
  A plain Tix session in `dua-cli` refused to reword the local `main` tip because two older commits already on `origin/main` carried pending replay markers. Travelling to the tip could not help because it was already final and travel preserves the older ancestry.
  
  Limit the pending-checkout scan for metadata-only edits to the commits the operation can rewrite. A reword keeps the exact ancestor snapshots already used by the finalized tip. Content edits and plans still validate their existing scope.
  
  Exercise the editor path with the pending ancestor visible, and check that the new message preserves the tip's tree, ancestry, and final state.
- <csr-id-51500ee27dc9c27d1e4671316a23f32a1809807d/> reopen changes safely for externally saved rebases
  Saving a rebase conflict from the CLI can reopen Changes in an already
  running TUI. When the panes were hidden, the redraw used a missing
  line-diff pool and exited. Reopening the worktree pane also needs to
  resume filesystem monitoring.
  
  Synchronize the line-diff pool and worktree monitoring in the event loop
  before rendering. This covers changes to pane visibility from rebase
  state discovered on disk as well as key actions.
  
  Exercise the failure in a terminal by applying a conflicting CLI rebase
  while Changes is hidden. Verify that the pause appears and that a later
  worktree edit is reported without manual refresh.
- <csr-id-b2d0a8d8ec5247956b9d2ec78c18dc9f28dc1495/> keep history open when a hidden branch disappears
  The Starship checkout had local exclusions for the default branches of
  two remotes. Deleting one of those branches queued a reference refresh,
  which propagated the missing revision error and ended the Tix session.
  
  Resolve each hidden revision's reference and commit together. Omit
  missing references from the refreshed snapshot so surviving exclusions
  keep applying. Update the history toggle from the current snapshot.
- <csr-id-d352c7a57e8480c571945735d24b1c233225e551/> allow rewording checkout history without pins
  The CLI accepted an unpinned reword only for the tip of an attached
  branch. It rejected ancestors and detached HEAD before the rewrite
  engine could replay or update the checkout.
  
  Check for a path from HEAD to the target within the edit scope when
  checking eligibility, including after the editor returns. A hidden
  gap in that path cannot retain a rewrite that would leave HEAD behind.
  Targets outside the checkout's rewrite path still need a covering pin.
  
  Cover eager replay with an unchanged tree, detached HEAD without a
  branch, and rejection when checkout history cannot retain the target.
- <csr-id-9520e14659a0bf077724aa02fa30b9f040c87fe8/> keep distinct model trailer suggestions
  A commit may already credit one model before another model helps with
  an edit. Hiding every suggestion for an existing trailer key makes the
  new attribution harder to add.
  
  Compare each suggestion with the parsed trailers in the message body.
  Preserve case-insensitive keys and compare values case-sensitively so
  distinct model names remain available even when they share an email.
  Use the same matching for configured new-commit messages.
- <csr-id-609bc4b27c5a5078fe13dc2b83b828251efaf85d/> make red and green structural diff backgrounds clearer
  Green additions could look like yellow modifications in a structural
  diff without an unchanged row for reference. Increase both red and
  green row tints so additions and removals read as distinct changes.
  Increase word-level tints as well so they still stand out within a row.
  
  Keep the shades relative to the terminal palette and verify readable
  foregrounds on light, dark, and unusual themes.
- <csr-id-9239150321a819bd820e93cca109fe4ce8f596bf/> restore change workers for external merge conflicts
  An open Tix session in the `gitoxide.grix` worktree exited when a
  separate rebase checked out a merge replay conflict. The watcher
  reopened hidden changes panes without recreating the line-diff pool,
  so the first redraw returned a fatal error.
  
  Restore the pool and worktree watch coverage when the watcher enters
  conflict resolution, then refresh worktree status. Exercise the external
  checkout in a pseudoterminal, including a later worktree edit.
- <csr-id-677f10c48c0a2732f1ab807e92b49edb1904d88d/> color directory diffstats on hover
  Use the same theme-aware addition and deletion foregrounds for directory totals and per-file diffstats. The totals appear beside the hovered directory on the terminal background in both structural trees.
  
  The structural rendering tests verify both count colors and the background. The native hover tests and strict Clippy pass.
- <csr-id-c55914af2db6078b4415a3902b50066cc2a57145/> fit structural file tree names and diffstats
  Show directory totals on the hovered directory row in the overview and sidebar so the numbers stay next to their label. Keep the entry highlight on the filename and its label spans so line counts retain the terminal background.
  
  Size the sidebar from the widest tree row, including its diffstat or potential hover totals. Recompute that width after filters change and reserve a column for the diff on narrow terminals. Measuring potential totals keeps the split stable on hover.
  
  Verify inline placement, separate highlighting, and long filenames in the rendering tests. The native terminal tests check hover output on the directory row. All gix-tix test targets and strict Clippy pass with sha1, sha256, and http-client-curl.
- <csr-id-02f058101f56ceeec5e85e4f05bbf8e6f89915e2/> distinguish file headers from diff content
  File paths were easy to lose among hunk rows, especially while scrolling. Render filename rows in bold reverse video across the viewport in both built-in diff modes, including when frozen. Use the terminal defaults for the reversed colors so the band follows the active theme.
  
  Use the recorded patch filename positions to avoid styling hunk text as a header. Check the highlight, viewport width, and neighboring hunk styling in the existing frozen-header regressions.
- <csr-id-9bd60790510e9afbbd5fdc484424046a19b04f9b/> persist fatal errors and panic diagnostics
  A long-running Tix invocation for the Zed checkout exited after an external
  rebase, but its daily log contained no error or backtrace. Returned errors
  were formatted after the command's scoped logger had closed, and panic
  output was only sent to the terminal.
  
  Initialize fatal diagnostics at the standalone entry point and retain their
  dispatcher through command teardown. Save the complete error chain and
  captured caller locations before returning the original error. Record
  foreground and worker panics with their message, source location, thread
  name, and a forced backtrace, then call the previous panic hook.
  
  Include the process ID and launch directory so failures from simultaneous
  Tix invocations can be distinguished. Reuse the synchronous daily log and
  retention policy independently of the active tracing subscriber, preserving
  stderr traces, exit status, and terminal cleanup. Unavailable logging must
  not replace the original failure.
  
  Validate discovery failures with normal, forest, and flat tracing, blocked
  log-directory creation, foreground and worker panics with `RUST_BACKTRACE=0`,
  and a real terminal hangup after UI teardown. The full Tix test suite,
  strict Clippy, and workspace formatting checks pass.
- <csr-id-f9f13bd558833c7449c4eea4390977879b548126/> leave the calling shell worktree before removal
  Windows refuses to delete a worktree while the calling shell still holds its
  current-directory handle there. Moving only the child Tix process was
  insufficient, because the generated `wt` wrappers changed the parent shell's
  directory only after removal finished.
  
  Park Bash, Zsh, Fish, and PowerShell at the filesystem root before invoking Tix,
  and pass the original launch directory through `TIX_WORKTRUNK_CWD`. Restore that
  directory before repository discovery so both standalone and embedded Tix keep
  the original repository context and relative arguments. Apply any directory
  handoff even after failure, otherwise restore the launch directory. Preserve
  the previous-directory value in Bash and Zsh. PowerShell moves both its shell
  location and native process directory, and restores inherited handoff variables.
  
  Nushell retains its native launch directory independently of its virtual CWD,
  so document its existing Windows limitation rather than claiming its `cd` can
  release that handle.
- <csr-id-ea7941cbc3dcac1104f44654222474fce2165fcb/> require a graphics reply before hiding the text graph
  Ghostty can disable Kitty graphics with `image-storage-limit=0` while
  retaining its terminal identity. Tix previously trusted that identity and
  replaced its text graph with images that the terminal silently ignored,
  leaving the commit gutter blank. Glowstorm's graphics verification in
  `catnip` demonstrated why an actual protocol acknowledgement is needed.
  
  Reuse the bounded Unix startup palette reader for a one-pixel direct
  graphics query. Require an `OK` reply for the probe's image ID and a
  device-attributes completion marker before enabling graphical history
  and ref-tree rendering. Rejected replies, timeouts, queued input, and
  unavailable query readers keep the existing text graph. Platforms
  without the safe raw reader now use text instead of assuming support.
  
  Probe after default color detection so a graphics timeout retains its
  partial reply state without another color reader consuming its tail.
  Extend the input filter to suppress delayed or fragmented APC replies,
  and keep image uploads quiet during drawing. Update `spec.md` and
  the PTY terminal emulator, including Ghostty's disabled-graphics case
  and the existing terminal-hangup test without a controlling terminal.
- <csr-id-82caf604729f49f7bacbf53bd9bed7d23ea23b82/> finish shutdown when the terminal disconnects
  Use the pinned Crossterm EOF/read-error fixes to leave the event loop when
  terminal input disappears. Cover this with a private PTY that never becomes
  a controlling terminal, so closing its master cannot deliver SIGHUP. Close
  all terminal standard streams and require an error exit within the bounded
  test wait, with the child always killed and reaped on test failure.
  
  The regression exposed a second problem: Ratatui's Terminal Drop retries
  cursor restoration, then uses eprintln! on the disconnected stderr. That
  panics, and the panic hook's ratatui::restore() also prints and panics, causing
  SIGABRT. Attempt cursor restoration explicitly through the Kitty backend and
  prevent the duplicate Drop attempt; retain the first restoration error.
  Use non-panicking restoration and stderr writes during cleanup as well.
  
  Document the dead-input lifecycle and keep existing signal/normal-quit cleanup
  behavior. All existing commits remain unchanged; this is an additive fix.
  
  Validated on macOS: 965 library tests, the binary test, eight PTY lifecycle
  tests, formatting, and all-target Tix Clippy with warnings denied. The full
  suite passes outside the sandbox; sandboxed FSEvents tests cannot start
  streams. Both Tix and Ratatui resolve the same pinned GitHub Crossterm.
- <csr-id-2178efe9661cc374b74bac1585d9b1da8e0c7d4b/> retain force-push leases for URL remotes
  Branches created by `gh pr checkout` can track a fork through its URL without
  adding a named remote or remote-tracking ref. Tix's confirmed retry previously
  used plain `--force-with-lease`, which then expected the destination not to
  exist and rejected rewritten PR history with **stale info**.
  
  For an unconfigured URL remote without a cached PR head, inspect the upstream
  with `git ls-remote --refs` before the initial push. Retain the observed tip
  through the force confirmation and supply an explicit lease on retry. The
  confirmation authorizes replacing that tip, while a later remote change still
  rejects the update. Distinguish a missing branch from an inspection failure and
  leave tracking refs and `FETCH_HEAD` alone.
  
  Carry explicit cached PR leases through the same retry state, so a background
  cache refresh cannot silently change an already prepared expectation. Keep
  Git's ordinary tracking-based lease behavior for named remotes, and retain
  unfinished-history validation and the one-retry limit.
  
  Add isolated regressions for URL-backed branches, renamed upstreams, remote
  changes during confirmation, missing branches, transport errors, and cached
  lease changes. Update `README.md` and `spec.md` with the retry behavior.
- <csr-id-644352c2e0dfd7fcf3d133b05bb2679b7a04e2e7/> retain active reviews when ordinary pins are removed
  Travelling below a detached review could leave its only visible anchor in an
  ordinary pin. Removing that pin hid the review while its resources remained
  active, and review mode deliberately discarded the operation's undo history.
  The user could then neither recover the pin nor reach the review to finish or
  cancel it.
  
  Give each review a protected `refs/worktree/tix/review/roots/N` reference that
  follows rewrites and retains the review commit in history independently of
  ordinary pins. Remove it atomically with the other review resources when
  finishing, cancelling, or dropping the review. The existing travel cleanup can
  now remove redundant pins at the review root. CLI travel recognizes the same
  review roots and their protected departure anchors.
  
  Allow pin-only operations through the review undo queue, since they preserve
  `HEAD`, the index, and the worktree. Other edits during active reviews retain
  their existing undo restrictions. Regression tests cover returning to finish or
  cancel after unpinning, undo/redo after reopening, dirty review data, deletion
  of the last successor, blocked activation, rewrite tracking, and resource
  cleanup. Synchronize `spec.md` with these ownership and undo rules.
- <csr-id-6259116e55dc6d72d67c5e8e8943c53088432137/> exclude textconv output from diff stats
  Textconv can expand a small change into many displayed lines. Whole-commit
  diff summaries counted those converted buffers, inflating their statistics
  relative to the original content and the changes panes. Even Git-form resource
  caches treated binary data as text whenever their driver had a textconv command.
  
  Remove textconv commands from stats-only pipelines while retaining the other
  driver settings, attributes, clean filters, and binary detection. Use these
  pipelines for changes-pane counts, commit-editor stats, and worktree-picker base
  stats. Whole-commit summaries reuse cached raw counts or compute them through
  the same path when uncached. Keep textconv in displayed patches, external diff
  preparation, and pager input; remove the redundant counting of displayed buffers.
  
  The read-only regression fixture includes a converter that doubles text lines,
  a binary-to-text converter, and staged and unstaged changes. Assert parity with
  Git's `--no-textconv --numstat`, cached and uncached commit summaries, preserved
  converted patch content, and worktree-picker base totals. The regression failed
  before the implementation change. Update `spec.md` with the counting policy.
- <csr-id-1e59b02875aa15e590c87ccc1d8544cf1a4446a3/> allow discarding files during conflict resolution
  The Worktree actions menu already offered `a d` for a conflicted path, and
  the discard backend already restored it from `HEAD`. During a materialized
  time-travel conflict or paused todo rebase, however, the event-loop action
  guard rejected the shared delete/discard action before it reached that backend.
  
  Allow that action when a changes pane has focus. Worktree focus discards the
  selected path; Tree focus has no delete action, and history deletion remains
  blocked while resolving conflicts. Reuse the existing literal-path restore
  to replace the path in both the index and worktree with its entry in `HEAD`.
  The pending operation, commit, and unrelated staged paths remain intact.
  Keep discard explicitly blocked while a conflict is still an in-memory preview,
  so accepting checkout remains the boundary for modifying the original worktree.
  
  Extend regression coverage for the event-loop guard, command-menu dispatch
  with and without a saved continuation, and restoration of both Git and Tix
  materialized conflicts. The guard regression failed before the implementation
  change. Keep `spec.md` synchronized with the available resolution action.
- <csr-id-e46cca07b6df12a3d0f300fbfbba36683e897416/> retain patch approval while lazy rebase is pending
  Lazy reparenting retains a commit's patch header and source tree, but the
  display reader rejected every pending rebase before validating that identity.
  An approved patch therefore lost its `✨` marker until travel replayed it,
  even though the diff still showed its original changes.
  
  Validate displayed patch identities against the recorded original parent, or
  the recorded merge source's first parent, and the retained result tree.
  Pending signatures do not change patch identity. Reuse this validation for
  the TUI, `tix show`, and initial and continuation rebase todos, while keeping
  approval mutations restricted to finalized commits. Replay still refreshes
  the identity, so changed patches do not inherit the source's approval.
  
  Keep the normal `✨` glyph and the existing pending commit disk color.
  Monochrome emoji presentation depends on terminal and font support, and no
  additional gutter marker is needed. Update `spec.md` and the todo legend.
  
  Regression coverage includes retained and mismatched source trees, pending
  roots and signatures, ordinary and octopus merge replay through garbage
  collection, all display paths, and blocked approval mutations while pending.
  The lazy-rebase regression failed before the implementation changed.
- <csr-id-9433ee38386b4b32a66e25caa25daf0149dfbcfe/> expose orphaned review-return pins for removal
  The `gitbutler.no-vbtoml` worktree retained
  `refs/worktree/tix/pins/review/1` at `9516e2c` after its review ref was gone.
  The pin kept that hidden commit in history as a base row, yet decorations
  unconditionally suppressed every review-return pin. Unhiding all history
  could not reveal it, and the existing unpin action could not remove it.
  The earlier forkpoint fix corrected rebase eligibility without resolving
  this invisible retained resource.
  
  Share the removable-pin query between decorations and explicit pin removal.
  A numbered review-return pin without a matching active review ref now
  receives the normal blue `📌` marker and can be removed through `a i`,
  including on hidden boundaries. Preserve active review return pins and
  the HEAD pin. Do not automatically discard pins or consume review-return
  pins during ordinary travel.
  
  Update `spec.md` and cover hidden-base rendering, orphan removal as one
  undoable ref change, unchanged HEAD, and protection of active review pins.
  The rebuilt CLI displays `9516e2c quytlxn 📌` in the reported worktree;
  its pin and history were left untouched.
- <csr-id-2a253c97987f7e7eda9b7968056d7f1de71b65c1/> ignore hidden ancestor pins when deriving rebase bases
  The `gitbutler.no-vbtoml` worktree retains a review-return pin at `9516e2c`,
  below its actual stack base `c50a265`. Both commits intentionally appear in
  hidden history, but Tix treated every displayed hidden row as an editable
  fork point. This made `tix rebase todo --update-base` reject a linear stack
  as ambiguous and offered an empty rebase at the unrelated return pin.
  
  Only hidden rows reached directly from editable history qualify as rebase
  bases when visible commits exist. Keep the existing empty-stack behavior
  for hidden-only views, and keep all pinned rows available for inspection.
  The shared eligibility rule applies to both CLI todo discovery and TUI
  rebase actions, including forked stacks with multiple leaves.
  
  Update `spec.md` and add app and disposable-repository regressions for
  hidden ancestor and descendant pins, ordinary todos, update-base targets,
  and preservation of the review return pin. The repository regression fails
  with the prior implementation's multiple-fork-points diagnostic.
- <csr-id-0f2a155c007ed2b82bfb309affc74db9408b280d/> draw graphics without native pixel-size queries
  Tix already streams its graph images with quiet, chunked `t=d` transfers,
  but enables graphics only when `crossterm` can report the cell's pixel size.
  Its Windows backend always returns `Unsupported`, so compatible terminals
  such as Rustty never receive any graph images.
  
  Use a bounded 32x64 raster when the native pixel-size query is unsupported.
  Existing `c=1,r=1` placements let the terminal scale each tile to its actual
  cell dimensions without introducing query replies into keyboard input.
  Reported pixel dimensions still take precedence; invalid dimensions and
  other I/O errors retain the text fallback.
  
  Update `spec.md` and cover fallback streaming, one-cell placement, native
  geometry, and invalid query results. All 23 Kitty backend tests pass. An
  isolated Windows ConPTY check renders eight graph images through Rustty's
  software backend with the release build, where the prior tix emitted none.
- <csr-id-a13a71ae62ae90d5bee8e2e79c322d416bf2c126/> speed up rasterization of crossing gaps
  Mouse hovering in dense graphical history spends most of its CPU time
  rasterizing tiles. Crossing-gap membership repeatedly recalculated segment
  geometry and called `hypot` for every candidate pixel; the supplied profile
  attributed 37% of raster time to those checks.
  
  Prepare each gap's direction, squared length, and squared clearance once per
  tile, then compare squared distances in the pixel loop. Retain the original
  `hypot` comparison within a narrow floating-point boundary interval: squaring
  alone can otherwise erase a visible pixel when the original distance rounds
  exactly onto the clearance. Preserve the existing curve geometry, antialiasing,
  and tile-update policy.
  
  The final implementation produces identical bytes for 31,672 comparison images,
  including a sweep of cell sizes and crossing boundaries. Optimized ARM64
  microbenchmarks reduce dense-tile raster time by 9–19%, with the rounding
  fallback enabled. These measurements cover rasterization, not live hover latency.
- <csr-id-e917e1d45a2c96765739a62baebb28aa2766e66f/> restore the terminal on termination signals
  Direct termination signals previously stopped standalone `tix` without running
  terminal cleanup, while `gix tix` could remain idle despite the host's interrupt
  flag. Both left the interactive frame, raw input, or Kitty graphics behind.
  
  Install the shared `gix` interrupt handler for standalone commands and observe
  it throughout the UI. Bound idle and nested input waits to 250 ms, route signal
  exit through normal pending-reference journaling, and restore terminal modes
  and owned images. Feed shared cancellation into history, graph refresh, status,
  line-count batches, worktree creation, and fetch operations. Recover a removed
  worktree before exit bookkeeping, and preserve private iterator cancellation
  flags whose drop behavior must not alter process-wide interruption.
  
  External programs retain the terminal until they return. Consume their
  foreground `SIGINT` so cancelling an editor or pager returns to the UI, while
  `SIGTERM`, `SIGHUP`, and `SIGQUIT` remain shutdown requests and reject editor
  contents. Stop grouped remote deletions after interruption, and keep signals
  received during pager acknowledgement pending. Repeated signals retain the
  host's forced-termination policy; blocking operations can still delay cleanup.
  
  Include the generated `Cargo.lock` dependency edge with its manifest change
  to keep this commit buildable with `--locked`.
- <csr-id-39ace9b7e16e733a1088132078a7b291417da0bb/> preserve established first-parent route colors
  Petal's graphical history around `f2b42b2` exposes a color ownership problem:
  a side route can reserve an ancestor before the original first-parent chain
  reaches it. Keeping the reserved lane's color then recolors the original trunk,
  which changes color repeatedly even though its ancestry continues unchanged.
  
  Give each new tip and secondary-parent route a priority younger than all active
  routes. First parents inherit their route's priority and color. When first-parent
  routes converge, the older route owns the shared tail even if a younger route
  reserved that ancestor first. Secondary-parent links never displace an existing
  owner. Keep priority independent of lane position and palette reuse, and retain
  it in graph checkpoints so scrolling reconstructs the same ownership.
  
  Incoming branches keep their colors until they meet. Order graphical edges by
  route priority so shared stroke interiors use the owner's color. Treat all pixel
  centers inside a stroke equally for this choice: thin strokes need the same
  ownership rule even when antialiasing never makes them fully opaque. Leave
  stroke coverage unchanged and retain crossing gaps for unrelated routes.
  
  Keep the existing least-used palette allocation and text graph layout. No branch
  name is special: in the normal HEAD view, the original route retains its
  first-parent chain. Update the graphical history specification with this rule.
  
  Regression tests cover an early side-route arrival, an older route on the right
  with a reused smaller palette index on its left, fresh-tip palette reuse, and a
  takeover after a scrolling checkpoint. Pixel checks at four cell sizes preserve
  incoming branch colors and verify shared-tail ownership across the row boundary.
  All three new regressions fail before the change.
- <csr-id-886a665f49a1d4a9c0c7746a2b48d33f88f70244/> reduce graphical scrolling overhead
  Scrolling dense Git history spends time rasterizing rounded routes, managing
  Kitty images, and formatting placement commands into many small stdout writes.
  Releasing displaced placements at the start of a draw also made their images
  eligible for eviction before later cells in that same frame could reuse them.
  
  Cull raster-only segments outside the cell, and skip pixels outside each route's
  stroke and antialias bounds. Keep complete routes for crossing detection and
  preserve route indexes, coverage, colors, and gaps. Delay cache trimming until
  the completed frame has counted every placement, retaining the existing final
  cache bound. Collect placement commands and their cursor save/restore sequence
  into one local buffer and send it with one `write_all`.
  
  The buffer exists only while drawing, preserving cleanup and panic restoration
  ordering. The image cache may temporarily contain old and new frame variants;
  the completed frame still retains at most the larger of 1,024 images and its
  visible variants. Update `spec.md` and cover subpixel bounds, crossing/color
  indexes, within-frame image reuse, and placement-write batching.
- <csr-id-334e8091efff61f361e8e789448b120bc415a76a/> avoid blob diffs for submodule tree changes
  Opening history in a repository such as `grix`, whose latest commit adds
  `vendor/git` as a submodule, failed while counting changed lines with
  `Can only diff blobs and links, not Commit`. Gitlinks refer to commits
  which need not exist in the superproject's object database.
  
  Reuse the staged-status submodule check when constructing tree changes.
  Keep those paths visible without file diffs or line counts, checking both
  sides of modifications and rewrites so type changes remain safe too.
  
  Cover additions, updates, deletions, and both file/submodule type-change
  directions in an isolated fixture with absent gitlink targets. Verify the
  history worker pool, commit-editor line counts, and file-diff diagnostic.
  Synchronize the behavior in `gix-tix/spec.md`.
- <csr-id-50a1c9cc6487e9742a0d84eacf55a4a499a430fd/> reveal changes for actions with hidden diff data
  Hiding the changes panes clears the diff caches used to advertise HEAD
  operations, which made `spill` disappear even for an otherwise editable HEAD.
  Worktree operations could also disappear in Tree-only mode, or consult its
  unwatched status cache.
  
  Treat missing diff data as unknown availability for otherwise eligible
  `amend`, `spill`, `Split`, `sTash`, and `finish-review` actions. Current loaded
  data still hides inapplicable operations, while known conflicts, worktree
  availability, HEAD selection, and existing stash state retain their restrictions.
  
  Invoking these actions, `unsTash`, `new`, or `neW-below` reveals Tree + Worktree
  without changing focus or the operation's path scope. Existing operation
  preflight and no-op handling remain authoritative. Update `spec.md` and cover
  hidden panes, unwatched cached status, clean data, saved stashes, review completion,
  conflicts, bare repositories, and non-HEAD selections in the UI regression test.
- <csr-id-1ceda380eb567103e7d3ec2889dab3d8b851c9f7/> present graphical frames atomically
  Kitty graph redraws wrote image deletions, text changes and replacement
  placements without telling the terminal where a frame ended. Rustty could
  therefore present partially dismantled graphs while navigation was still
  sending the replacement frame, even though it already supports synchronized
  output.
  
  Wrap graphical backend draws in Crossterm's synchronized-update API. Image
  uploads, cache eviction, placement changes and text now share one presentation
  boundary, including redraws after cell-pixel geometry changes. End the update
  on returned drawing errors and reset synchronization in panic restoration
  before releasing process-owned images. Keep unsupported-terminal text output
  on its existing path.
  
  The 16 focused Kitty backend tests pass, including mixed-frame boundaries,
  geometry changes, injected upload failures and isolated panic restoration.
  This change covers backend draws; terminal autoresize clearing before drawing
  retains its existing behavior.
- <csr-id-b463a051047c9c099fca3164a10a78a63f4e8f52/> keep graphical route colors stable across lanes
  Kitty graph edges inherited their screen cell's foreground, so one route
  changed color whenever it crossed columns and unrelated routes shared the
  same color at crossings. Carry palette identities with pending ancestry lanes
  and graph checkpoints instead. First-parent continuations retain their color;
  new tips and side parents use available colors, balancing reuse when all eight
  colors are occupied. Joining branches retain their own color up to the
  junction, where the established route keeps the shared tail.
  
  Encode colors with each graphical edge and primitive so tile caching, ref-tree
  connector rows, and inserted boundary markers preserve route identity. Render
  crossing routes independently while retaining marker/signature foregrounds,
  DIM styling, and the thicker cyan topological previews. Text graph styling and
  navigation behavior are unchanged.
  
  Update `gix-tix/spec.md` and cover lane shifts, first-parent continuity, joins,
  checkpoint restoration, palette exhaustion, ref-tree connectors, color
  encoding, crossings, marker colors, and highlighting. Validation: the full
  `gix-tix` test suite, crate build, formatting, and Clippy with the pre-existing
  `collapsible_if` lint allowed; generated raster previews were also inspected.
- <csr-id-83b0c372f7ea72f401797bb17af7f259b628bf30/> keep graph routes orthogonal and crossings distinct
  Full-row curves made the commit graph look wavy, while coincident paths could
  look like connections between unrelated commits. Route edges along straight
  horizontal and vertical runs and round only the small corners between them.
  
  Assign separate heights to unrelated horizontal runs and use a short detour
  where vertical runs would otherwise coincide, including swapped lanes and
  paths passing the current commit. Give crossings a consistent vertical
  underpass, including incoming node stems, so each edge remains traceable.
  Ref-tree corner tiles use the same local rounding.
  
  Cover straight runs, real lane swaps, crossing gaps, and neighboring tile
  continuity with rendering tests. Validate with the `gix-tix` test suite and
  inspect rasterized examples at terminal-cell dimensions.
- <csr-id-61728cd67d03ddd9ec8779bc4cdf70ea9737395e/> reuse graph placements while scrolling
  Wide commit graphs replaced thousands of cell-sized Kitty placements while
  scrolling, even when those same image placements were needed elsewhere in the
  next draw. This doubled protocol work for terminal emulators and made large
  graphs noticeably slower.
  
  Keep placement IDs independent of screen coordinates and reuse displaced
  placements of the same image at their new cells. Delete only unmatched uses
  and recycle their IDs after deletion. Pending visible uses protect their images
  from cache eviction; evicting an image also releases its queued placement IDs.
  ID exhaustion preserves readable text, and resize/error/exit cleanup still
  releases all images owned by this Tix instance.
  
  The original swap regression fails before this change. All 14 focused Kitty
  backend tests pass, including a 6,400-cell scroll, eviction, overlays, resize,
  ID recycling/exhaustion and an interrupted upload with pending reused images.
  The release CLI also passed paired captures of 150 down keys in an isolated
  Linux-repository mirror: all 151 graph redraws had identical pixels and cell
  positions, while deletion commands fell from 58,848 to 12,049. Placements and
  uploads stayed identical, and captured output fell from 8.39 MB to 6.33 MB.
  These are protocol-volume measurements, not end-to-end latency claims.
- <csr-id-82220093d2fac4dbe59ac39d8f620fc3d4b1f568/> associate stashes with stable change identities
  Commit-hash stash associations become obsolete when an ancestor is rewritten.
  Even with serialized Tix operations, an external reword cannot move those
  references. Name new stash references with the full reverse-hex change ID so
  identity-preserving rewrites leave the association untouched. External rewrites
  retain it when they preserve an existing `change-id` header.
  
  Use the loaded change IDs for stash markers and check the default Tix view for
  duplicate versions only when restoration finds a stash. Ambiguous automatic
  restoration retains the stash and points to explicit recovery. Listing reports
  available, ambiguous, orphaned, and unassociated entries; older hash-named
  references stay recoverable without migration.
  
  Move associations atomically when changes are combined, refusing dropped
  stashed commits, ambiguous destinations, and collisions with other saved state.
  Keep the exact departure commit separate from the stable identity so accepting
  a prepared replay cannot stash changes from a different checkout.
  
  All 804 Tix tests pass with `sha1,sha256`, including external and ancestor
  rewords, ambiguous restoration, squash preservation, and both hash kinds.
  Clippy with warnings denied, formatting, and the debug build pass. The new
  `tix stash list` also exposes the original saved object under its old reference.
- <csr-id-305c36edec554769915c93a55453ba0beb428824/> serialize stash creation with history rewrites
  A stash save could overlap a Tix reword of its parent: the rewrite scanned
  stash references before the save published its association, leaving the
  saved state attached to an obsolete commit hash and invisible in history.
  
  Use a common-directory mutation lock across Tix stash saves and restores,
  rewrite publication, travel checkouts, and undo/rollback. Nested work in one
  operation shares the guard; competing threads and worktrees fail before
  changing state. Release the lock when the operation returns and retain no
  repository in the thread-local bookkeeping.
  
  The regression reproduced stashing despite a competing mutation before the
  fix. It now verifies both worktrees refuse saves and rewrites and keep local
  state intact; a second regression checks nested guard lifetime. All 796 Tix
  library tests pass, including the macOS watcher tests outside the sandbox.
- <csr-id-5564b0abd2f8469c5852ba94901086049e1f4408/> include all commits in rebase todos with ancestor pins
  Ancestor pins add traversal tips, so tied committer timestamps can emit a
  pinned ancestor before its descendants. CLI todo preparation used that raw
  order to discover hidden-base descendants, exporting only the oldest commit
  from otherwise complete stacks and leaving `HEAD` outside the editable scope.
  
  Finalize loaded history with the TUI's existing topological lane computation
  before deriving the scope. This fixes ordinary todos, `--update-base`, and
  the shared `--edit-and-apply` preparation path.
  
  Cover a pinned ancestor with three equal-timestamp commits, asserting the
  complete scope, replay order, and checkout tip for both base modes. Record
  the scope invariant in `spec.md`.
- <csr-id-1e2a058aab693e8e4152d03630cefb845586c339/> preserve other refs when creating on a hidden base
  Creating the first visible commit reused the hidden parent-to-child rewrite map for every mutable ref at that base. This advanced unrelated branches and direct pins, and could reset an unrelated worktree index.
  
  Use explicit ref destinations for hidden-base insertion so only the ref selected by `HEAD` advances, or detached `HEAD` itself. Apply those destinations to AutoMerge inputs and worktree updates as well. Preserve ordinary visible-descendant replay and the existing behavior when creating an unborn branch.
  
  Cover ordinary and empty creation, inferred hidden bases in `tix new`, detached heads, late refs, linked worktree staging, descendant replay, AutoMerge inputs, and undo/redo. Update `spec.md` with the same behavior.
- <csr-id-6d4fe49beb6cd4cc1a844fccbfddb1c94e64eb11/> show worktree changes alongside status warnings
  A tracked path with an unresolved clean filter could hide the whole
  worktree pane, including unrelated edits. Keep successful rows and
  show the number of failed entries and the first diagnostic. An
  incomplete scan cannot establish a clean worktree.
  
  Refresh warnings along with their paths on incremental updates.
  A known change is enough to mark a picker entry dirty. Edits still
  require a complete scan.
- <csr-id-8264ecef2c8b77fbfcfb918854a6ad9743960972/> preserve carriage returns in pager diffs
  A CRLF-only edit needs to reach the configured pager with both line
  endings intact. Splitting the rendered hunk with `ByteSlice::lines()`
  discarded the carriage return before the pager writer added LF.
  
  Remove only the LF separator when storing rendered lines. Exercise an
  index-to-worktree CRLF-to-LF edit through pager preparation and assert
  that the streamed hunk retains the removed carriage return.
- <csr-id-bab4547e5c999360df44ae183b349e0db8fcc855/> preserve indented autosquash markers
  The native `tests@linux-x86_64` job failed
  `fixup_message_modes_preserve_and_replace_raw_bytes` after the commit
  summary began preserving leading indentation for Git-compatible display.
  Tix then copied a whole indented `amend!` message into the target,
  including the marker, instead of using only the replacement body.
  
  Trim leading whitespace in the subject shared by todo generation and
  folding. Keep slicing the replacement body from the original bytes.
  Exercise indented subjects and markers with the existing autosquash
  test, and keep this fix before the summary change so both revisions
  pass independently.
  
  Validated with the 303 Tix edit tests.
- <csr-id-5e1c01c5e5b82ada68057565db1b3e5f3c9aeef5/> avoid symlink probes during incremental status
  The incremental changes pane matches refreshed paths against cached
  rows using `core.ignoreCase`. Looking up all filesystem capabilities
  for this setting can create a temporary symlink, whose removal
  schedules another refresh.
  
  Read the case setting directly in `update_worktree_changes`. The
  regression exercises a scoped refresh under a configuration filter
  and checks that the worktree directory's timestamp does not change.
  
  Port of 3f2e561 from `tix-improvements` to this branch's incremental
  status path.

### Performance

- <csr-id-3cfd54c12ec00922ae1a218787a73bc7bb4690c8/> stop polling the idle Unix terminal
  A macOS profile of an idle Tix session showed that the main loop woke
  every 250 ms even without terminal input or a frame to draw. Most
  samples on the main thread came from resolving the current directory
  and checking the worktree for removal.
  
  On Unix, wait for terminal readiness, resize or shutdown signals,
  repository notifications, or a scheduled deadline. Keep Crossterm
  as the input decoder. Resolve the CWD when the loop wakes and watch
  that path non-recursively so an idle session can recover when its
  working directory is deleted or replaced.
  
  A PTY regression exercises removal and recreation of an ignored
  working directory while Tix waits without terminal input.
  
  The Linux ARM64 `tests` job and local macOS reproduced a PTY hangup
  without `SIGHUP` on released Crossterm. Its Unix event reader retries
  EOF indefinitely. The reactive wait already sees closed or failed TTY
  readiness, so report that as an input error and run normal teardown
  before calling the event decoder again. No Crossterm override is needed
  for the idle hangup regression.
  
  The focused PTY test passed after the change. The macOS terminal
  lifecycle suite passed all 24 active tests.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 154 commits contributed to the release over the course of 40 calendar days.
- 41 days passed between releases.
- 117 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Merge pull request #3486 from GitoxideLabs/dependabot/cargo/cargo-ebce199e3e ([`eb9d228`](https://github.com/GitoxideLabs/gitoxide/commit/eb9d22836f4d6b434042428eaf102faceb452c2c))
  - Merge pull request #3490 from GitoxideLabs/remove-tix-test ([`70bd19e`](https://github.com/GitoxideLabs/gitoxide/commit/70bd19e70470cec81542c6597349ead1257401ad))
  - Replace flaky Tix graphics probe test ([`f4b4df5`](https://github.com/GitoxideLabs/gitoxide/commit/f4b4df55287e904f52102040266133455fe4f46f))
  - Merge pull request #3488 from EliahKagan/claude/run-ci/structural-diff-long-lines ([`a1bc86f`](https://github.com/GitoxideLabs/gitoxide/commit/a1bc86ff30f49adfd1379a5da78ec02143e2fb55))
  - Merge pull request #3485 from EliahKagan/claude/tix-unique-editor-filenames ([`e79c120`](https://github.com/GitoxideLabs/gitoxide/commit/e79c12028e65969d2832fb31c71cba3897f62bbe))
  - Document the `source` parameter of `indentation()` in `gix-tix` ([`e6927b8`](https://github.com/GitoxideLabs/gitoxide/commit/e6927b870f64b79590c3da0eea7b8a648f47f4e9))
  - Avoid quadratic cost of long lines in structural diffs ([`43e8a1f`](https://github.com/GitoxideLabs/gitoxide/commit/43e8a1f10c525f18e95dd6962d4d046e34daa430))
  - Give each `tix` editor document its own file name ([`cafb1a3`](https://github.com/GitoxideLabs/gitoxide/commit/cafb1a353a4ce42c350daabf596ee0ee3f424403))
  - Merge pull request #3484 from EliahKagan/claude/run-ci/structural-diff-refused-files ([`a41966e`](https://github.com/GitoxideLabs/gitoxide/commit/a41966e76e58afdb9b849099ab586d902203ffa5))
  - Bump the cargo group across 1 directory with 35 updates ([`d2651ef`](https://github.com/GitoxideLabs/gitoxide/commit/d2651ef1ee58d8fc71094d53be8a6db44c47a7a6))
  - Keep files without an outline when hiding modifications ([`7a3a5ff`](https://github.com/GitoxideLabs/gitoxide/commit/7a3a5ff3bfa9a998dbda2d7f3666438fac3e02e6))
  - Allow some wide whitespace in Python in structural diffs ([`fd39af5`](https://github.com/GitoxideLabs/gitoxide/commit/fd39af5d2f86241018f2dfe26ec518c22e04ebd7))
  - Merge pull request #3480 from EliahKagan/claude/run-ci/structural-diff-nesting-crashes ([`f14e8ba`](https://github.com/GitoxideLabs/gitoxide/commit/f14e8bad87e6369b624d79be8a269a9bb0b3ce7d))
  - Avoid crashes on deeply indented Python in structural diffs ([`7a256fa`](https://github.com/GitoxideLabs/gitoxide/commit/7a256fac39580a645a72b95f0d016259da528515))
  - Avoid stack overflows on nested code in structural diffs ([`eab76a1`](https://github.com/GitoxideLabs/gitoxide/commit/eab76a10ed4fbd6de7077a339a9027b5f9be8dbb))
  - Merge pull request #3478 from EliahKagan/claude/run-ci/tree-sitter-md-nested-markdown ([`3709845`](https://github.com/GitoxideLabs/gitoxide/commit/37098451378702ad8bc7853a34ee4a0816fc1c96))
  - Avoid crashes on Markdown in structural diffs ([`a4413d4`](https://github.com/GitoxideLabs/gitoxide/commit/a4413d461faefcd0963c9abaeac74862541f88b3))
  - Merge pull request #3391 from GitoxideLabs/include-order ([`4f32397`](https://github.com/GitoxideLabs/gitoxide/commit/4f323975695616ac9639da4fb3a72ddc87d6c4a8))
  - Use repository path accessors for Tix operations and shared state ([`701c70a`](https://github.com/GitoxideLabs/gitoxide/commit/701c70afcb1c0186301e6879c6a17dcffa0c3abe))
  - Merge pull request #3449 from GitoxideLabs/fix-curl-redirect ([`2df43bb`](https://github.com/GitoxideLabs/gitoxide/commit/2df43bb25904906a7a691a028e069637e41b1e26))
  - Define `tix` through its workflow and lasting guarantees ([`bb5f0df`](https://github.com/GitoxideLabs/gitoxide/commit/bb5f0dfc87be6d94f056554b08a18daf49d0431f))
  - Exercise terminal hangup in the built-in diff ([`001d059`](https://github.com/GitoxideLabs/gitoxide/commit/001d059acade59e7c2830893f0f242b627673023))
  - Merge pull request #3441 from GitoxideLabs/sync-followup ([`5ead4fa`](https://github.com/GitoxideLabs/gitoxide/commit/5ead4faade3c943e502dd6b61a30fb5b1c90949d))
  - Honor repository sync policy when writing the index ([`876da30`](https://github.com/GitoxideLabs/gitoxide/commit/876da30511adb840c5533e4dea68b01527d75656))
  - Merge pull request #3436 from krlvi/fix-config-flush ([`08d70db`](https://github.com/GitoxideLabs/gitoxide/commit/08d70db7730e3424fed44ea52744a446133bd4d5))
  - Check close before replacing the PR cache ([`5baf898`](https://github.com/GitoxideLabs/gitoxide/commit/5baf898973e47e99b28b41279be249081de2cb97))
  - Merge pull request #3410 from yuxino/fix-rustdoc-redundant-monitor-links ([`4ef6b6f`](https://github.com/GitoxideLabs/gitoxide/commit/4ef6b6f18fa2210e5474b60625531c6784b1557a))
  - Fix Clippy warnings from Rust 1.101 ([`53fba1b`](https://github.com/GitoxideLabs/gitoxide/commit/53fba1b0584364155257042b97630be2542e0111))
  - Merge pull request #3400 from GitoxideLabs/worktree-notification-batching ([`20e23e8`](https://github.com/GitoxideLabs/gitoxide/commit/20e23e8a7f85d604fd43f307c2907e7e6c2d1846))
  - Merge pull request #3376 from GitoxideLabs/ein-organise-fix ([`5bfba9e`](https://github.com/GitoxideLabs/gitoxide/commit/5bfba9e7ba5f4436f4b269a409d5a7187c02884f))
  - Match a linked worktree path to its branch with `wt match` ([`387a97b`](https://github.com/GitoxideLabs/gitoxide/commit/387a97b553386ec56a650665932043ec35ec2f3b))
  - Merge pull request #3041 from GitoxideLabs/tix-improvements ([`dae14be`](https://github.com/GitoxideLabs/gitoxide/commit/dae14be98aa55c9df3c15faa99087fc93490cbf5))
  - Allow pushes above already published pending history ([`45fb066`](https://github.com/GitoxideLabs/gitoxide/commit/45fb0667a8ba9d33fae961985a1114d93a42ea86))
  - Scope direct edit checks to affected commits and their parents ([`91dc257`](https://github.com/GitoxideLabs/gitoxide/commit/91dc2578e43f966495fd292c2919b1581e91b7a9))
  - Stop polling the idle Unix terminal ([`3cfd54c`](https://github.com/GitoxideLabs/gitoxide/commit/3cfd54c12ec00922ae1a218787a73bc7bb4690c8))
  - Log causes of worktree status failures ([`60a313f`](https://github.com/GitoxideLabs/gitoxide/commit/60a313fa93dfcdafc338e2966183284531753948))
  - Allow rewording above untouched pending history ([`2712c1a`](https://github.com/GitoxideLabs/gitoxide/commit/2712c1a6b8864da4758b5d7a08f7404c585e1d5a))
  - Reopen changes safely for externally saved rebases ([`51500ee`](https://github.com/GitoxideLabs/gitoxide/commit/51500ee27dc9c27d1e4671316a23f32a1809807d))
  - List both travel modes in the command menu ([`49e3391`](https://github.com/GitoxideLabs/gitoxide/commit/49e3391afaebb6a3153b201266c7a489b99056ed))
  - Expose commit deletion on the CLI ([`e6e9549`](https://github.com/GitoxideLabs/gitoxide/commit/e6e95496bd413899aa97eb7f23035719c47783ca))
  - Expose review start and finish on the CLI ([`65f1eae`](https://github.com/GitoxideLabs/gitoxide/commit/65f1eaecf77f2a197acb9813ba1c9b6ddc9e2a6e))
  - Keep history open when a hidden branch disappears ([`b2d0a8d`](https://github.com/GitoxideLabs/gitoxide/commit/b2d0a8d8ec5247956b9d2ec78c18dc9f28dc1495))
  - Tint hidden bases with available updates ([`43778a2`](https://github.com/GitoxideLabs/gitoxide/commit/43778a28c780c22b92bc46036bd16a4e317196cf))
  - Erase commits while preserving descendant trees ([`67cb6d1`](https://github.com/GitoxideLabs/gitoxide/commit/67cb6d1c63be29d5dd4810c11828ea727fa75f86))
  - Allow rewording checkout history without pins ([`d352c7a`](https://github.com/GitoxideLabs/gitoxide/commit/d352c7a57e8480c571945735d24b1c233225e551))
  - Prefer staged changes when stashing manually ([`1f8ecde`](https://github.com/GitoxideLabs/gitoxide/commit/1f8ecded109be25567d833b35ee4b570e9090dd5))
  - Overlay a large Kitty pin on pinned commits ([`b482f61`](https://github.com/GitoxideLabs/gitoxide/commit/b482f619289290ab4ebfe7ed3c25177fa1ce696e))
  - Keep distinct model trailer suggestions ([`9520e14`](https://github.com/GitoxideLabs/gitoxide/commit/9520e14659a0bf077724aa02fa30b9f040c87fe8))
  - Make red and green structural diff backgrounds clearer ([`609bc4b`](https://github.com/GitoxideLabs/gitoxide/commit/609bc4b27c5a5078fe13dc2b83b828251efaf85d))
  - Show aggregate structural diff line counts ([`decb1fb`](https://github.com/GitoxideLabs/gitoxide/commit/decb1fb9d053d3ba0d61e63368a8f6057f16b2dd))
  - Select change pane roots and open whole diffs ([`5accfd9`](https://github.com/GitoxideLabs/gitoxide/commit/5accfd9660083ffbe15ac9d91c66aefa6a3273ce))
  - Support Python structural diffs ([`0e33b7d`](https://github.com/GitoxideLabs/gitoxide/commit/0e33b7d505beaadf028417fc6aadb7cf6f6b8b90))
  - Restore change workers for external merge conflicts ([`9239150`](https://github.com/GitoxideLabs/gitoxide/commit/9239150321a819bd820e93cca109fe4ce8f596bf))
  - Hide modifications in structural diffs ([`ec7019a`](https://github.com/GitoxideLabs/gitoxide/commit/ec7019a83161ecc87a7be58798bd120c109e0619))
  - Soften structural diff colors and emphasize names ([`156654a`](https://github.com/GitoxideLabs/gitoxide/commit/156654a80cfe08a543bc411acf999c3ab6d9916d))
  - Group structural diff shortcuts under prefixes ([`abe3ca0`](https://github.com/GitoxideLabs/gitoxide/commit/abe3ca07270afbf62e0cfc519868b8d2800095b0))
  - Toggle stronger structural diff colors ([`d38ed31`](https://github.com/GitoxideLabs/gitoxide/commit/d38ed315e04110c2f6677f0ce7de424f9f104076))
  - Focus Rust signatures on changed parameters ([`f220e25`](https://github.com/GitoxideLabs/gitoxide/commit/f220e25bef8709f663b030529a0e98b2d6b1e13e))
  - Offer compact structural signatures and plain word fragments ([`888873c`](https://github.com/GitoxideLabs/gitoxide/commit/888873cfb0910eb8317e91f89859d9be1f32cca1))
  - Color directory diffstats on hover ([`677f10c`](https://github.com/GitoxideLabs/gitoxide/commit/677f10c48c0a2732f1ab807e92b49edb1904d88d))
  - Fit structural file tree names and diffstats ([`c55914a`](https://github.com/GitoxideLabs/gitoxide/commit/c55914af2db6078b4415a3902b50066cc2a57145))
  - Draw compact file trees with Kitty graphics ([`e73a6f5`](https://github.com/GitoxideLabs/gitoxide/commit/e73a6f5f5b5d3cce7df52f7b0891cbba8c39b93f))
  - Show line diffstats in structural file trees ([`4f5de0a`](https://github.com/GitoxideLabs/gitoxide/commit/4f5de0a8a5d2382ea975ec213f1f34d439882c46))
  - Start structural diffs with zero context ([`6393f41`](https://github.com/GitoxideLabs/gitoxide/commit/6393f418bc308cd60cc18ffd68d514c2df781e95))
  - Distinguish file headers from diff content ([`02f0581`](https://github.com/GitoxideLabs/gitoxide/commit/02f058101f56ceeec5e85e4f05bbf8e6f89915e2))
  - Toggle a structural diff file-tree panel ([`6e40d17`](https://github.com/GitoxideLabs/gitoxide/commit/6e40d1788b5ba8d8a75dc81867df5ebffde07bd4))
  - Toggle structural diff context ([`31c1d19`](https://github.com/GitoxideLabs/gitoxide/commit/31c1d19db9d942576421d1a3de9e4509fa303910))
  - Navigate built-in diffs with the mouse ([`1677262`](https://github.com/GitoxideLabs/gitoxide/commit/16772620f8fa6fa97826f8fa273b3598ca17811b))
  - Pin file headers while scrolling built-in diffs ([`5c56fe8`](https://github.com/GitoxideLabs/gitoxide/commit/5c56fe8bef21ed74d75b435993b173543c8e2ee7))
  - Toggle production-only structural review ([`2512f79`](https://github.com/GitoxideLabs/gitoxide/commit/2512f79463551ffe1d24eb9d4bfe5ecf692d8906))
  - Filter non-production structural declarations ([`d017c6b`](https://github.com/GitoxideLabs/gitoxide/commit/d017c6b24c1d6d4d533e3d22dd2db57ed424ecc8))
  - Color structural diffs with the terminal theme ([`e7c567b`](https://github.com/GitoxideLabs/gitoxide/commit/e7c567bc8f4410aecf0588efd8f770932e628577))
  - Review structural diffs in a continuous TUI view ([`41dccd8`](https://github.com/GitoxideLabs/gitoxide/commit/41dccd8ee2b733ca0f928ab189ceb03c44b1f40b))
  - Persist fatal errors and panic diagnostics ([`9bd6079`](https://github.com/GitoxideLabs/gitoxide/commit/9bd60790510e9afbbd5fdc484424046a19b04f9b))
  - Highlight commits without tree changes ([`ce08cae`](https://github.com/GitoxideLabs/gitoxide/commit/ce08caec82336df90c6c0453dcf7572c809ba1de))
  - Store lane children contiguously ([`7deccdd`](https://github.com/GitoxideLabs/gitoxide/commit/7deccddfa1711dbe2846ba51df31951fb482b45c))
  - Avoid temporary history and lane allocations ([`7ec9e7e`](https://github.com/GitoxideLabs/gitoxide/commit/7ec9e7e231e5e0964fb63a50989f4c10e1cb6f68))
  - Reduce retained history memory with indexed caches ([`f219ad6`](https://github.com/GitoxideLabs/gitoxide/commit/f219ad6cb3373e618d94c6389881d59817c20eb0))
  - Navigate the worktree picker with `Ctrl-n` and `Ctrl-p` ([`0f7db86`](https://github.com/GitoxideLabs/gitoxide/commit/0f7db8607aa58f278cc62c3360508120f2550d84))
  - Leave the calling shell worktree before removal ([`f9f13bd`](https://github.com/GitoxideLabs/gitoxide/commit/f9f13bd558833c7449c4eea4390977879b548126))
  - Require a graphics reply before hiding the text graph ([`ea7941c`](https://github.com/GitoxideLabs/gitoxide/commit/ea7941cbc3dcac1104f44654222474fce2165fcb))
  - Finish shutdown when the terminal disconnects ([`82caf60`](https://github.com/GitoxideLabs/gitoxide/commit/82caf604729f49f7bacbf53bd9bed7d23ea23b82))
  - Document reused status data and pattern-file loading ([`c7cad40`](https://github.com/GitoxideLabs/gitoxide/commit/c7cad40de95040b1fd61c11536afc2240522db55))
  - Query stored tree check-result messages ([`f2a4531`](https://github.com/GitoxideLabs/gitoxide/commit/f2a453177880ce6bad818de365c647f4179c414c))
  - Attach messages to tree check results ([`3939359`](https://github.com/GitoxideLabs/gitoxide/commit/39393591a3837f3f15da527e8eeac85c8cb34800))
  - Keep fixture metadata out of Tix assertion diagnostics ([`eb4d94f`](https://github.com/GitoxideLabs/gitoxide/commit/eb4d94f3012cb6a3785bf2e3cafbb2346d4575f1))
  - Retain force-push leases for URL remotes ([`2178efe`](https://github.com/GitoxideLabs/gitoxide/commit/2178efe9661cc374b74bac1585d9b1da8e0c7d4b))
  - Show and pin open GitHub pull requests ([`5c8dee9`](https://github.com/GitoxideLabs/gitoxide/commit/5c8dee9d0cdd7d991b366232eae00179fc26fa39))
  - Retain active reviews when ordinary pins are removed ([`644352c`](https://github.com/GitoxideLabs/gitoxide/commit/644352c2e0dfd7fcf3d133b05bb2679b7a04e2e7))
  - Exclude textconv output from diff stats ([`6259116`](https://github.com/GitoxideLabs/gitoxide/commit/6259116e55dc6d72d67c5e8e8943c53088432137))
  - Allow discarding files during conflict resolution ([`1e59b02`](https://github.com/GitoxideLabs/gitoxide/commit/1e59b02875aa15e590c87ccc1d8544cf1a4446a3))
  - Retain patch approval while lazy rebase is pending ([`e46cca0`](https://github.com/GitoxideLabs/gitoxide/commit/e46cca07b6df12a3d0f300fbfbba36683e897416))
  - Pin fetched refs that descend from visible history ([`3d0408d`](https://github.com/GitoxideLabs/gitoxide/commit/3d0408d52b590906b786e4a60bc34446c761be84))
  - Associate symbolic pin markers with reference labels ([`0b5718e`](https://github.com/GitoxideLabs/gitoxide/commit/0b5718e3144aa8c494d4fcee0aaccc2e28084bbe))
  - Expose orphaned review-return pins for removal ([`9433ee3`](https://github.com/GitoxideLabs/gitoxide/commit/9433ee38386b4b32a66e25caa25daf0149dfbcfe))
  - Choose Alt-click endpoints by the visible line midpoint ([`dba0cb3`](https://github.com/GitoxideLabs/gitoxide/commit/dba0cb320fd559b0fd41234064ee42ad5f23b290))
  - Ignore hidden ancestor pins when deriving rebase bases ([`2a253c9`](https://github.com/GitoxideLabs/gitoxide/commit/2a253c97987f7e7eda9b7968056d7f1de71b65c1))
  - Draw graphics without native pixel-size queries ([`0f2a155`](https://github.com/GitoxideLabs/gitoxide/commit/0f2a155c007ed2b82bfb309affc74db9408b280d))
  - Speed up rasterization of crossing gaps ([`a13a71a`](https://github.com/GitoxideLabs/gitoxide/commit/a13a71ae62ae90d5bee8e2e79c322d416bf2c126))
  - Restore the terminal on termination signals ([`e917e1d`](https://github.com/GitoxideLabs/gitoxide/commit/e917e1d45a2c96765739a62baebb28aa2766e66f))
  - Adapt graphical colors to the terminal theme ([`6b1a437`](https://github.com/GitoxideLabs/gitoxide/commit/6b1a43708a6ea7929165d6f739a641320e953657))
  - Align and style command palette columns ([`97ed6e8`](https://github.com/GitoxideLabs/gitoxide/commit/97ed6e8fb5772136bc4e3e45743e9bf2a664bbde))
  - Position selected rows with Vim viewport commands ([`0487c02`](https://github.com/GitoxideLabs/gitoxide/commit/0487c023e86889c24d9e4ac512e1c7264dff22c5))
  - Preview and select graph routes with Alt-hover ([`8e6d76a`](https://github.com/GitoxideLabs/gitoxide/commit/8e6d76a34fff77fe2a886992cf4859d33bc184fb))
  - Use an arrow mouse pointer ([`d39dfdc`](https://github.com/GitoxideLabs/gitoxide/commit/d39dfdcf198dd6f1074fd4c22680d8db72c23f1a))
  - Round graphical ref-tree bends ([`8d3b74a`](https://github.com/GitoxideLabs/gitoxide/commit/8d3b74a4c0e8a0b1846846c6f75d38666a326b6b))
  - Select visible rows with mouse clicks ([`13a08a2`](https://github.com/GitoxideLabs/gitoxide/commit/13a08a20febc070e8218939c2e9b492a33e9358f))
  - Separate graphical routes sharing a commit lane ([`081299d`](https://github.com/GitoxideLabs/gitoxide/commit/081299dac0b678ad9fb78f3b78e10d8aa0e6cdc8))
  - Preserve established first-parent route colors ([`39ace9b`](https://github.com/GitoxideLabs/gitoxide/commit/39ace9b7e16e733a1088132078a7b291417da0bb))
  - Reduce graphical scrolling overhead ([`886a665`](https://github.com/GitoxideLabs/gitoxide/commit/886a665f49a1d4a9c0c7746a2b48d33f88f70244))
  - Round graphical history bends ([`8eb581d`](https://github.com/GitoxideLabs/gitoxide/commit/8eb581d73c37cfb10f91466689a7d8d8153b90c7))
  - Avoid blob diffs for submodule tree changes ([`334e809`](https://github.com/GitoxideLabs/gitoxide/commit/334e8091efff61f361e8e789448b120bc415a76a))
  - Reveal changes for actions with hidden diff data ([`50a1c9c`](https://github.com/GitoxideLabs/gitoxide/commit/50a1c9cc6487e9742a0d84eacf55a4a499a430fd))
  - Present graphical frames atomically ([`1ceda38`](https://github.com/GitoxideLabs/gitoxide/commit/1ceda380eb567103e7d3ec2889dab3d8b851c9f7))
  - Draw straight graphical history routes ([`4ee7be7`](https://github.com/GitoxideLabs/gitoxide/commit/4ee7be767732b376fef80d58b3cd472b9229b637))
  - Stabilize the Windows console editor regression test ([`7514167`](https://github.com/GitoxideLabs/gitoxide/commit/7514167b4fc4a48607117d00045e4ee88f26fdf6))
  - Keep graphical route colors stable across lanes ([`b463a05`](https://github.com/GitoxideLabs/gitoxide/commit/b463a051047c9c099fca3164a10a78a63f4e8f52))
  - Preview every topological route while holding Shift ([`46836cc`](https://github.com/GitoxideLabs/gitoxide/commit/46836ccc9202296c72c93f4f7332b4e3282d7589))
  - Preview the selected topological navigation path ([`a47e4a6`](https://github.com/GitoxideLabs/gitoxide/commit/a47e4a69990119b3653fd8de99cbeaec1b8b867e))
  - Keep graph routes orthogonal and crossings distinct ([`83b0c37`](https://github.com/GitoxideLabs/gitoxide/commit/83b0c372f7ea72f401797bb17af7f259b628bf30))
  - Reuse graph placements while scrolling ([`61728cd`](https://github.com/GitoxideLabs/gitoxide/commit/61728cd67d03ddd9ec8779bc4cdf70ea9737395e))
  - Draw connected commit graphs with Kitty graphics ([`5ff97de`](https://github.com/GitoxideLabs/gitoxide/commit/5ff97de2c42a495b54a8efda3bc66476148d4785))
  - Return to history before quitting the ref-tree ([`1f3266f`](https://github.com/GitoxideLabs/gitoxide/commit/1f3266fcf5090f219027ac3d3fb40d74ad223e5c))
  - Navigate full-screen commit messages with familiar keys ([`cf04efd`](https://github.com/GitoxideLabs/gitoxide/commit/cf04efdb4e78f99b87baabc8b1e2d3034df8e47d))
  - Close panels before quitting with `q` ([`9e6c29a`](https://github.com/GitoxideLabs/gitoxide/commit/9e6c29a54bec60095fa83decbbf48b397f15119d))
  - Make the commit view expandable to full-screen ([`2c8129e`](https://github.com/GitoxideLabs/gitoxide/commit/2c8129e7ac4bf44441da9a0d74db6a4b166e68b7))
  - Condense ref-tree controls into prefix menus ([`2992e57`](https://github.com/GitoxideLabs/gitoxide/commit/2992e57818f7d428ca3f08e837a8ba7863407171))
  - Share action prefixes and menus with the ref-tree ([`d56f298`](https://github.com/GitoxideLabs/gitoxide/commit/d56f2987b6429879bea84771900f8112342b0b59))
  - Offer every configured agent trailer value ([`9573961`](https://github.com/GitoxideLabs/gitoxide/commit/9573961958942819de2a413f41fdd74c57d61ae8))
  - Associate stashes with stable change identities ([`8222009`](https://github.com/GitoxideLabs/gitoxide/commit/82220093d2fac4dbe59ac39d8f620fc3d4b1f568))
  - List and recover saved stashes ([`4bbee8d`](https://github.com/GitoxideLabs/gitoxide/commit/4bbee8d7b19bd4d746a243a50100903af26bbfed))
  - Serialize stash creation with history rewrites ([`305c36e`](https://github.com/GitoxideLabs/gitoxide/commit/305c36edec554769915c93a55453ba0beb428824))
  - Color action shortcuts cyan ([`c3e7e5e`](https://github.com/GitoxideLabs/gitoxide/commit/c3e7e5e615ae8d4763a0d7b0b959a0761e95dfbc))
  - Group worktree conflicts above other changes ([`191e581`](https://github.com/GitoxideLabs/gitoxide/commit/191e581764dc4aaf492846270856273757a0f6f5))
  - Include all commits in rebase todos with ancestor pins ([`5564b0a`](https://github.com/GitoxideLabs/gitoxide/commit/5564b0abd2f8469c5852ba94901086049e1f4408))
  - Preserve other refs when creating on a hidden base ([`1e2a058`](https://github.com/GitoxideLabs/gitoxide/commit/1e2a058aab693e8e4152d03630cefb845586c339))
  - Skip notifications for ignored worktree files ([`f6f7dce`](https://github.com/GitoxideLabs/gitoxide/commit/f6f7dce11896972157108e3f19ee03312725ea08))
  - Merge pull request #3212 from GitoxideLabs/status-streaming ([`ce69d0e`](https://github.com/GitoxideLabs/gitoxide/commit/ce69d0ef3d62955012c820bcc4f0399ce70df8b1))
  - Consume monitored status snapshots ([`a305d40`](https://github.com/GitoxideLabs/gitoxide/commit/a305d40422b787638656ac7e51a75bb258699536))
  - Merge pull request #3365 from GitoxideLabs/pathspec-improvements ([`3a268c2`](https://github.com/GitoxideLabs/gitoxide/commit/3a268c29b2bf0e9abb56322522b383a3524dbfb1))
  - Show worktree changes alongside status warnings ([`6d4fe49`](https://github.com/GitoxideLabs/gitoxide/commit/6d4fe49beb6cd4cc1a844fccbfddb1c94e64eb11))
  - Merge pull request #3314 from GitoxideLabs/supersede-3287 ([`d66464e`](https://github.com/GitoxideLabs/gitoxide/commit/d66464e8fd8a7d53b361622e1e810b41b990fcd6))
  - Merge pull request #3289 from GitoxideLabs/supersede-3287 ([`d13f759`](https://github.com/GitoxideLabs/gitoxide/commit/d13f759fae7a1d3ecf8bb7c1956940d036c54a74))
  - Merge pull request #2853 from GitoxideLabs/odb-parallelism ([`9fd2e0d`](https://github.com/GitoxideLabs/gitoxide/commit/9fd2e0d934d4e38eb26c27fc2b14f18768aa7be8))
  - Merge pull request #3270 from pengzh1/fix/imara-diff-keep-line-endings ([`242ca24`](https://github.com/GitoxideLabs/gitoxide/commit/242ca244642a5501b1bbc284be36c1bdc855d567))
  - Preserve carriage returns in pager diffs ([`8264ece`](https://github.com/GitoxideLabs/gitoxide/commit/8264ecef2c8b77fbfcfb918854a6ad9743960972))
  - Merge pull request #3253 from pengzh1/fix/mailmap-keep-non-ascii-whitespace ([`9615ec5`](https://github.com/GitoxideLabs/gitoxide/commit/9615ec504d7295719961fd16918637f55c84e5a1))
  - Preserve indented autosquash markers ([`bab4547`](https://github.com/GitoxideLabs/gitoxide/commit/bab4547e5c999360df44ae183b349e0db8fcc855))
  - Review ([`5fe76ed`](https://github.com/GitoxideLabs/gitoxide/commit/5fe76ed0fcd58ddb2edb2719d189de1989b83249))
  - Merge pull request #3242 from bharathvbcr/fix/status-iter-interrupt ([`883fd8b`](https://github.com/GitoxideLabs/gitoxide/commit/883fd8b89a43e947bc1f9f9ee513d86286ad7209))
  - Pass cancellation predicates through Tix's background work ([`140006f`](https://github.com/GitoxideLabs/gitoxide/commit/140006f7bb4a00d504899c1528c631694b7f0371))
  - Merge pull request #3234 from GitoxideLabs/reintegrate-git ([`d26fc7e`](https://github.com/GitoxideLabs/gitoxide/commit/d26fc7e4d8c79114737952eb71154e854030d525))
  - Avoid symlink probes during incremental status ([`5e1c01c`](https://github.com/GitoxideLabs/gitoxide/commit/5e1c01c5e5b82ada68057565db1b3e5f3c9aeef5))
  - Merge pull request #3151 from GitoxideLabs/report ([`2f9654e`](https://github.com/GitoxideLabs/gitoxide/commit/2f9654ef6058482fa8ad17da4a86bcb998ba02ad))

</details>

## 0.7.0 (2026-11-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 20 commits contributed to the release.
- 31 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 14 crates ([`541b4db`](https://github.com/GitoxideLabs/gitoxide/commit/541b4db0a59644b617a8b706b83af23e0b17f7f3))
  - Release gix-error v0.5.3, gix-macros v0.2.2, gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 44 crates ([`df27410`](https://github.com/GitoxideLabs/gitoxide/commit/df27410adf06a49413eb84b9d6bc0a633ff94b78))
  - Merge pull request #3230 from GitoxideLabs/allocation-free-ref-iteration ([`732cc15`](https://github.com/GitoxideLabs/gitoxide/commit/732cc157a1481fe9180fa30d926ad2dcf0a8d5d6))
  - Merge pull request #3028 from GitoxideLabs/repo-sharing-permissions ([`a77e8d4`](https://github.com/GitoxideLabs/gitoxide/commit/a77e8d4170486d8c098faa58ab0774b1eb2a2e85))
  - Merge pull request #3207 from GitoxideLabs/fix/gix-merge-0.23-correctness ([`3e89f3b`](https://github.com/GitoxideLabs/gitoxide/commit/3e89f3b56f88f7080d0b42e9619ae4b843ba8b5d))
  - Merge pull request #3191 from GitoxideLabs/notify-and-more ([`ab7c5dc`](https://github.com/GitoxideLabs/gitoxide/commit/ab7c5dc0596943b42fe9294813a8cdc0383c403a))
  - Merge pull request #3211 from GitoxideLabs/jiff-upgrade ([`12eff45`](https://github.com/GitoxideLabs/gitoxide/commit/12eff45f0e16fa7a9f75086034ccb0198f55b9f3))
  - Merge pull request #3198 from GitoxideLabs/fix-long-paths ([`c2c487c`](https://github.com/GitoxideLabs/gitoxide/commit/c2c487c550f3e0a7a07fb1a37f9039fef2869dbf))
  - Keep Windows QA free of platform-specific warnings ([`9f331f0`](https://github.com/GitoxideLabs/gitoxide/commit/9f331f084ded92bb6e9dcf1d2dc677edc9f1cfa0))
  - Merge pull request #3162 from GitoxideLabs/nullid-is-option-id ([`8050181`](https://github.com/GitoxideLabs/gitoxide/commit/8050181d59102772e3f1148f28e140e1986d05ee))
  - Merge pull request #3143 from GitoxideLabs/fast-ci ([`c4a28f8`](https://github.com/GitoxideLabs/gitoxide/commit/c4a28f8c9331603ee2e2928974ee587a23026c49))
  - Test `gix-tix` diagnostics with platform-neutral caller paths ([`432095e`](https://github.com/GitoxideLabs/gitoxide/commit/432095e01cd18cbd45fdc74fb91201103065f205))
  - Merge pull request #3061 from GitoxideLabs/stable-gix ([`5c88568`](https://github.com/GitoxideLabs/gitoxide/commit/5c88568c5ad8ab85ef4d60d64b4ab48958dc3226))
  - Merge pull request #3125 from wleeaf/config-legacy-subsection-lower-case ([`8d90449`](https://github.com/GitoxideLabs/gitoxide/commit/8d904499951179c591b102338497385026b04d1b))
  - Merge pull request #3092 from GitoxideLabs/brace-brace ([`15b71a3`](https://github.com/GitoxideLabs/gitoxide/commit/15b71a3a0bfbab5e1667d26f2259805f4fecb216))
  - Refresh the Tix history fixture archive for CI ([`9baee02`](https://github.com/GitoxideLabs/gitoxide/commit/9baee0270027a7d7a09afdc448a10461897976fb))
  - Merge pull request #3122 from EliahKagan/claude/run-ci/console-editor-test-timeout ([`500cdc5`](https://github.com/GitoxideLabs/gitoxide/commit/500cdc55daa6640e7d05f5e4a1bdd35a823591ea))
  - Give the Windows console editor test 2 minutes instead of 30 seconds ([`6565802`](https://github.com/GitoxideLabs/gitoxide/commit/65658025a0baddc8cd4341e215d311dd0a84bf30))
  - Write the console editor test's time limit only once ([`a89441e`](https://github.com/GitoxideLabs/gitoxide/commit/a89441ef1d7769186bc2b6c1fe8fe73e960a76bc))
  - Merge pull request #3083 from GitoxideLabs/report-october ([`e87b6ee`](https://github.com/GitoxideLabs/gitoxide/commit/e87b6eefbcaa77156ddee85576c847e395ec0586))

</details>

## 0.6.0 (2026-10-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 4 commits contributed to the release over the course of 14 calendar days.
- 14 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.2, gix-date v0.18.1, gix-actor v0.44.1, gix-trace v0.3.1, gix-validate v0.13.1, gix-path v0.14.1, gix-quote v0.10.1, gix-command v0.12.1, gix-hash v0.28.1, gix-fs v0.24.1, gix-tempfile v26.0.1, gix-object v0.66.1, gix-glob v0.29.1, gix-attributes v0.37.1, gix-packetline v0.24.1, gix-filter v0.36.1, gix-chunk v0.10.1, gix-commitgraph v0.42.0, gix-revwalk v0.38.0, gix-traverse v0.64.0, gix-worktree-stream v0.39.0, gix-archive v0.39.0, gix-bitmap v0.6.1, gix-lock v26.0.1, gix-index v0.58.0, gix-config-value v0.21.1, gix-pathspec v0.22.1, gix-worktree v0.59.0, gix-imara-diff v0.3.2, gix-diff v0.70.0, gix-blame v0.20.0, gix-ref v0.69.1, gix-config v0.62.1, gix-prompt v0.19.1, gix-url v0.40.1, gix-credentials v0.42.1, gix-discover v0.57.1, gix-dir v0.32.0, gix-mailmap v0.36.1, gix-revision v0.52.0, gix-merge v0.23.0, gix-negotiate v0.38.0, gix-note v0.3.1, gix-zlib v0.4.0, gix-pack v0.77.0, gix-odb v0.87.0, gix-refspec v0.47.1, gix-shallow v0.15.1, gix-transport v0.62.0, gix-protocol v0.68.0, gix-status v0.37.0, gix-submodule v0.36.1, gix-worktree-state v0.37.0, gix v0.90.0, gix-fsck v0.27.1, gitoxide-core v0.64.0, gix-tix v0.6.0, gitoxide v0.61.0, safety bump 21 crates ([`dd39fb6`](https://github.com/GitoxideLabs/gitoxide/commit/dd39fb66e3b1551c9fe849043e39b357a9799ca1))
  - Merge pull request #3037 from ameyypawar/gix-remote-default-branch ([`ad0202e`](https://github.com/GitoxideLabs/gitoxide/commit/ad0202e3ab396d752a56664001c134f48d834177))
  - Merge pull request #3052 from GitoxideLabs/various-improvements ([`2711f6a`](https://github.com/GitoxideLabs/gitoxide/commit/2711f6a36ad1fb93da171cb5efd51c39f745e6a2))
  - Merge pull request #3048 from GitoxideLabs/new-release ([`5fccccf`](https://github.com/GitoxideLabs/gitoxide/commit/5fccccfdedd17f7d4b0cc57039d118a3496aa8aa))

</details>

## 0.5.0 (2026-10-08)

### New Features

- <csr-id-d5966e54a38af378806464d2ba9f633b29f55231/> toggle changes panes with `Shift-C`
  The `? e` information shortcut cycles through Tree + Worktree, Tree only,
  and hidden, so hiding both panes requires several keys. Add `Shift-C` as a
  direct visibility toggle while preserving the existing cycle.
  
  One press hides either visible mode and returns focus to history. The next
  shows both panes, or Tree alone in a bare repository. Reuse the existing
  pane reset, diff-worker cleanup, and worktree-watcher refresh paths. Keep
  the toggle available during tree selection and rebase inspection, accept
  both terminal encodings of shifted letters, and advertise it in the
  information popup and keyboard documentation.
  
  The new regression failed before the binding existed. All 791 Tix tests
  pass with `sha1`, including focus, bare-repository, keyboard, and rendered
  help coverage. Run the full suite outside the sandbox for native filesystem
  notifications. Crate formatting and Clippy with `-D warnings` pass; Clippy
  retains the workspace's existing removed-lint warning.
- <csr-id-796bf583ad97aee11a8ccc1858d5d76895fc6e17/> make initial commit messages configurable
  The new-commit editor always started with a `what` title and a `why` body,
  so users could not choose a reusable initial message for their workflow.
  
  Read literal multiline text from `tix.new.message` through Git's existing
  configuration resolution. Keep the original text when unset and allow an
  empty value to start with a blank message area. Shared preparation applies
  the setting to ordinary, empty, root, below-HEAD, CLI, and split creation.
  Use the configured message when detecting existing attribution trailers,
  and keep appended editor comments on separate lines.
  
  Show the source of `tix.new.message` alongside the existing `tix.trailer.*`
  editor hints so users can discover the key and the winning configuration.
  Share their formatter for configuration files, non-file overrides, and the
  built-in default. Show the hint for blank messages and messages that already
  include both attribution trailers.
  
  Explicit messages still override the initial text, and leaving the editor
  unchanged still creates nothing. Document the setting and global/local
  configuration examples beside the existing Tix configuration documentation.
  Extend isolated tests for defaults, multiline text, missing final newlines,
  blank messages, configuration sources, trailer suggestions, explicit inputs,
  and cancellation.
- <csr-id-51c98e51112b1a7ad7f2e765a229de5497659912/> include remote-tracking branches in the ref-tree
  The interactive ref-tree previously expanded the loaded history only with
  worktree tips. A remote-tracking branch outside that history could therefore
  be absent even though its reference existed and `tix ref-tree` displayed it.
  
  Expand the overview's cached graph with commit tips under `refs/remotes/`
  when entering it and whenever references refresh while it remains open.
  Reuse the graph's extra expansion inputs so ordinary history, hidden
  boundaries, and editing scope remain unchanged. Ignore stale symbolic
  references and non-commit targets using the existing reference iteration
  and peeling behavior.
  
  Cover remote branches from multiple remotes, moved tips, optional invalid
  references, rendered labels, and preserved history scope in a regression
  test. Keep the behavior documented in `spec.md`.
- <csr-id-0ea5e28722a54c987d1160074bc4741005e76912/> collapse untracked directories in worktree changes
  Large untracked build trees expanded into individual worktree rows and file
  diffs. Use `UntrackedFiles::Collapsed` for the display so directories such as
  `target/` occupy one added row without reading every file for line counts.
  
  Refresh untracked child events from their top-level scope so cached directory
  rows match a full status, including newly created and removed directories.
  Keep precise scopes for tracked files and explicit file enumeration for
  commit creation, whole-commit amend, and split so directory contents are retained.
  
  Represent directory diffs as unavailable. Discard validates the collapsed row
  and uses Git's existing literal-path cleanup, preserving ignored contents.
  Single-path amend requires staging the directory's files first; hide that
  action for directory rows and reject it before changing repository state.
  
  Update `spec.md` and cover Git-compatible collapsing, incremental refresh,
  directory actions, and retained commit contents. All 759 library tests pass,
  along with binary and documentation test targets, crate formatting, and
  Clippy for all targets with `sha1`. Tests use `GIX_TEST_IGNORE_ARCHIVES=1`;
  the native macOS reference-watcher test runs outside the sandbox.
- <csr-id-37dda8417135258022dbd35d4942ea718f5a241b/> create commits below HEAD without changing worktree files
  Local edits sometimes belong before the current commit. Creating a child and
  moving it afterward requires extra history operations and can encounter a
  conflict only after the new commit has already been published.
  
  Add `a Shift-W` (`neW-below`) using the usual staged-first, tracked-worktree
  fallback. Prepare the local patch against HEAD's parent and replay HEAD above
  it entirely in memory, requiring the combined tree to match the selected
  candidate. Conflicts and editor cancellation leave the checkout unchanged.
  Keep HEAD's identity and notes on the rewritten upper commit and select the
  new lower commit, leaving siblings untouched and descendants lazily rebased.
  
  Consume the selected changes through the active index without checking out
  worktree files. Other affected worktrees retain their normal checkout safety
  and staged changes. Support ordinary commits and roots, reject unfinished
  HEAD or immediate parents, and preserve older pending ancestry.
  
  The Linux `test-fast` jobs passed their tests but failed the generated-archive
  cleanliness check because `create_below.tar` had not been committed. Include the
  archive produced by the existing fixture helper. Regenerated it from a fresh
  cache and validated all seven `new_below` tests.
  
  The full CI job also requires fixture scripts with a shebang to be executable.
  Track `create_below.sh` as mode `100755`; the repository mode check passes with
  this correction staged.
- <csr-id-a357fe77ef2a802abb0dde8d161d57a1587e2f14/> mark finished reviews as `refackiewed`
  Finishing a review should record the approval that the operation represents.
  Automatically add the sparkle enrichment to the resulting review commit's
  current patch, including an empty patch. Target that commit even when the
  recorded return checkout selects one of its descendants.
  
  Prepare approval alongside review completion so history, review resources,
  and enrichment publish in the same ref/worktree transaction. Cancelling a
  suspended finish publishes no approval; accepting a conflicting return
  checkout still approves the completed review. Finalize its replay markers
  and patch identity before preparing the enrichment.
- <csr-id-c2b031dd57544642e2933e29acabef65dafca768/> browse commands while holding a prefix key
  The prefix popups expose shortcuts but require knowing what a verb does before
  running it. Make `a`, `v`, `n`, and `?` useful for exploration: a 300 ms hold
  selects the first displayed command and shows contextual help. Navigate the
  wrapped popup with `hjkl` or arrows, release the prefix or press Enter to run
  the selection once, and press Escape to cancel. Taps and fast shortcuts retain
  their existing behavior; terminals without key-release reporting keep toggles.
  
  Reuse the command catalog, actual popup geometry, and normal action validation.
  Cancel browsing when focus, input ownership, or the visible command changes.
  Handle shifted question-mark releases and native Windows repeated key-downs,
  read queued taps before promoting a hold, and clear held keys before handing
  input to editors or diff viewers. Keep contextual help separate from notices.
- <csr-id-20fdcd6efcc440b1fce075935e7a57511fc4ef30/> accept explicit messages for enrichment notes
  Agents currently have to configure a shell editor just to copy a file into a
  Tix note. Let both `tix enrich commit note` and `tix enrich commit git-note`
  accept repeated `-m/--message` paragraphs and `-f/--file`, including `-` for
  standard input, using the same input reader as `tix reword` and `tix new`.
  This supports `tix enrich commit note "$fixup_change" --file "$note_file"`
  without editor configuration.
  
  Keep the editor as the default when no explicit source is provided. Both
  paths use the existing note cleanup, preserve comment-looking lines and
  non-UTF-8 bytes, clear empty notes, and leave identical notes and undo history
  alone. Preserve other enrichments and the configured ordinary Git notes ref.
  Message and file options are mutually exclusive; note commands do not expose
  commit-author options.
  
  Document the inputs in `spec.md` and cover option parsing, replacement,
  clearing, no-op behavior, change-ID targeting, file errors, and both note
  namespaces. Validation in an isolated source snapshot: all 67 command tests,
  crate Clippy, workspace formatting, and the SHA-1 binary build pass. A CLI
  smoke test also verifies stdin input and clearing in an independent temporary
  repository with the editor disabled.
- <csr-id-4106b3bbdb2574732d1c62a33c2deae034a446c1/> transplant merge trees and freeze copied AutoMerges
  Allow tree selections rooted at ordinary single-parent commits to include
  ordinary merges and finalized AutoMerges. Follow every eligible
  path to each selected endpoint, retain ordered parent slots and fixed
  outside-selection parents, and reconnect excluded descendants independently
  along each moved parent edge. Use the shared merge replay to preserve manual
  resolutions and merge-only changes across Copy/Move, Fork/Insert, and Above/Below
  placements.
  
  Freeze AutoMerges only when copying, leaving the original occurrences subscribed
  to their inputs. Move keeps AutoMerges live and follows their subscriptions as
  input refs move, using the same maintenance as ordinary rebases. Explain the
  distinction in the mode prompt and CLI help. Require valid, final metadata with
  no muted inputs, replace the copied subject with ordinary merge prose, and
  preserve the original line ending and all body bytes. There is no standalone
  freeze command, action, editor, or shortcut.
  
  Keep frozen copies distinct from live picks of the same source through early
  conflicts, saved continuation, notes, change identity, and undo. Finalize
  metadata-only freezing when parent IDs are unchanged. Keep selection roots
  single-parent and reject Below at merge destinations, including pending merges
  whose destination parent slots deduplicate to one Git parent. Cache only the
  detached metadata needed to make those UI decisions.
  
  When live maintenance collapses a moved AutoMerge after an earlier conflict,
  continue through its surviving result once. Remap refs, checkout, selection, and
  eager steps to that result, including unchanged or advanced external inputs,
  instead of saving duplicate picks or stale merge parent slots. Consuming a
  continuation releases its complete group of retained sources, including
  collapsed external inputs omitted from the remaining todo commands.
- <csr-id-91b9f2abff94084274a9729c60c35be4855b2c34/> preserve ordinary merges during rebase
  Replay each changed merge parent against the recorded merge tree, then combine
  its independent candidate with the accumulated result. This preserves manual
  resolutions and merge-only edits, handles common updates once, and exposes
  contradictory parent changes as conflicts instead of silently overwriting them.
  
  Carry ordered parent slots through plans and the version-3 rebase todo, with
  explicit `merge` commands for ordinary merges. Continue maintaining live
  AutoMerges through their existing recipes. Preserve lazy replay and the fast
  path for unchanged corresponding parent content. Fixed recorded parents may
  remain pending; rewritten parent IDs must be final before replay completes.
  
  Retain interrupted merge checkpoints and saved continuation sources through
  private transactional refs. Resume both conflict phases through Tix amend,
  external Git amend, and todo continuation; finalize signatures and patch
  identity only after all stages finish. Keep resources across restart and Git
  GC, distinguish overlapping continuations, and include publication and cleanup
  in rollback and undo without retaining repositories while idle.
  
  Time travel finishes pending side histories beneath finalized ordinary merges
  and their descendants, and refreshes every required AutoMerge input in one
  transaction. Share the required-ancestry boundary checks with replay so reviews,
  hidden history, shallow boundaries, and collapse onto fixed hidden inputs remain
  untouched.
- <csr-id-98e465916f66ebdeb9e1279d8b59cc7eedd51d86/> add optional auto-stashing to time travel
  Travelling while a checkout contains unfinished work currently carries those
  changes to the destination or refuses the checkout when they overlap. Allow
  leaving the work behind so it can be restored with its original staging when
  returning to the departure commit.
  
  Use bare `2` to stash and travel in the TUI, retain `@` and `Shift-2` for travel
  with the worktree, and add opt-in `tix travel --stash`. Reuse commit-associated
  stashes and retain automatic review-tree stashing at review boundaries.
  
  Defer saving until replay preparation succeeds or a conflict is accepted, then
  save before publishing changes to checked-out commits. Preserve stash
  associations through rewrites, restore departures after failed travel, and
  restore local work before waiting on a later conflict. Keep recovery state when
  restoration cannot complete and keep consumed stash references out of undo
  records.
  
  Update `spec.md`, CLI and TUI regressions, and stash/replay/rollback coverage.
  Validate with the complete SHA-1 `gix-tix` test suite, crate Clippy, and formatting
  checks. Native filesystem-watcher coverage runs outside the macOS sandbox.
- <csr-id-db6a066cb06a9ba869e3dab5a852c739c26932d9/> transplant selected commit trees
  Replace the separate interactive copy-, move-, and stack-insert actions with
  one tree selection workflow. Space fixes the inclusive root and adds paths;
  Shift-Space or the palette selects its eligible subtree. Remembered leaf
  endpoints allow partial branches, with persistent source, preview, and
  destination markers through Copy/Move, Fork/Insert, placement, and confirmation.
  
  Share the planner with `tix transplant` and bracketed paste. Remove the old
  `copy-insert` CLI command and fresh-fork editor action while retaining paste's
  checkout behavior and ordinary new/new-empty commits. Moves reconnect excluded
  descendants around the complete selection; insertion below a destination changes
  only that edge. Hidden boundaries, conflict placeholders, and unsupported merges
  remain barriers.
  
  Keep logical `HEAD` independent from the transplanted result selected by the UI
  and CLI. Advance applicable destination-tip refs, pin unreferenced result leaves,
  and eagerly replay selected commits and required pending destination ancestry.
  Preserve ordinary lazy replay, notes, enrichments, signing, and undo behavior.
  
  Keep idle selection state detached and cache candidate paths and membership.
  Use linear descendant traversal, revalidate references before applying, and run
  loading, planning, and replay in the existing progress worker. Escape aborts the
  whole flow and held confirmation keys cannot skip stages.
  
  Persist eager replay, result selection, and unaffected checkout identity through
  edited conflict continuations using produced commit IDs. Use the resolved index
  as the current worktree baseline when completing a conflict, and keep the plan's
  base outside rewritten scope so linked-worktree staging survives.
- <csr-id-f6b56c6277d0196a76e82285d9c8839b51b0fabf/> pin detached worktrees from the ref-tree
  The reference tree listed detached worktrees at their physical HEADs, but
  Enter and `p` ignored those labels. Experiments discovered in the overview
  could not be retained in the current worktree's history through that action.
  
  Include foreign detached worktrees in the existing reference-pin action.
  Worktree snapshots retain their qualified physical HEAD reference separately
  from the displayed or remembered branch. Fresh discovery matches the selected
  commit, then the existing symbolic pin, undo, and history-refresh paths handle
  the action. Pins follow later commits and branch checkouts outside Tix.
  
  Main and linked worktrees retain distinct identities, including linked
  worktrees named `main` or sharing the same commit. Repeated pinning reuses
  each target. Existing attached-branch and current-detached-marker behavior
  is unchanged, and stale selections cannot pin a worktree that moved away.
  
  Cover keyboard dispatch, physical versus remembered HEAD, source pin privacy,
  external changes, pin reuse, and qualified identities. Update the behavioral
  specification with the new reference-tree action.
- <csr-id-b987b5f36bbce3e17ed62eb48fbb4e31913f431b/> explain and group AutoMerge input symbols
  AutoMerge titles could leave conflict markers visually detached from their
  inputs, especially when several pins appeared as identical symbols. Group each
  status with its input label, such as `[✔️ A] [💥 📌] [✔️ 📌]`, and generate an
  ordered bullet list explaining every contribution in the commit body.
  
  The legend names full references and change IDs, including each pin's identity
  and symbolic target. Muted inputs explain that conflicts or pending replay
  exclude their entire contribution. Stable identities and the existing reference
  snapshots avoid message churn after input rewords and add no display-time reads.
  
  Eager rebuilds replace the generated legend while preserving other body text;
  lazy rebuilds retain their message until replay. Keep unchanged remerges
  idempotent and preserve legacy custom prose that uses the same section heading.
  
  Update the behavioral specification and cover grouped conflict symbols, real
  worktree HEAD pins, converged pin targets, full change identities, body
  preservation, and legend updates when inputs change or disappear.
- <csr-id-f1fcbb776bfd815f4d9e3d1d4d6918c0ee3e974e/> highlight autosquash markers in history
  Pending `fixup!`, `squash!`, and `amend!` commits will be folded during
  explicit rebases, but their titles previously looked like ordinary text.
  Show distinct bold, underlined light-magenta symbols before the target
  title so these commits stand out beyond conventional commit types.
  
  Reuse the rebase marker parser, including nested-prefix handling, and
  retain conventional formatting and Markdown within the target. Keep
  badges when history titles are shortened and preserve existing HEAD,
  selection, and hidden-boundary styling. Plain output and message panes
  retain the original titles.
- <csr-id-47bb8a3de115ca56828d15f704c596ae30d0584c/> autosquash marked commits during explicit rebases
  Explicit history rebases previously left Git `fixup!`, `squash!`, and
  `amend!` commits as ordinary picks. Manually squashing a correction also
  retained its commentary, so fixups could not preserve or replace the
  target message.
  
  Recognize markers during initial CLI and TUI todo preparation, using
  Git subject/name/prefix matching and linked fold ordering within editable
  first-parent ancestry. Preserve intervening commits, fork topology, tip
  references, and checkout when moving corrections beside their targets.
  Generated actions remain editable, and accepting an unchanged autosquash
  todo applies it without changing implicit edit or travel replays.
  
  Carry append, discard, and replace modes through replay and continuation.
  Keep Tix squash messages and authorship conventions, support `fixup` and
  `fixup -C`, and preserve target identity and notes. Remove consumed review
  resources even when a fold conflicts, and omit those deleted resources
  from continuation expectations.
  
  Document the behavior and intentional Git differences in `spec.md` and
  todo help. Add Git-oracle, matching, ordering, topology, message, identity,
  and conflict-continuation regressions using the existing fixtures.
- <csr-id-f28ab60b98eec93e1babb98782b6d8a4106fc7cd/> track refackiewed patches with stable patch IDs
  Tree-based review marks disappear when an ancestor changes unrelated content.
  Attach explicit refactor/review approval to a version of a Tix change's patch,
  so the same edits retain their approval across rewording and replay even when
  context, line numbers, or hunk grouping change.
  
  Store a versioned `patch-id` commit header with a `ghij`-encoded fingerprint
  and its base/result tree witnesses. Hash raw changed paths, modes, and bytes
  with a fixed Histogram diff; preserve whitespace and newline distinctions.
  Reuse matching tree witnesses or changed-leaf records before reading blobs.
  Lazy rewrites keep stale IDs without computing patches. Conflict placeholders
  remain unavailable until explicit resolution, including when retained as
  muted AutoMerge inputs.
  
  Store `refackiewed` notes per change ID and patch version under the worktree's
  `refs/worktree/tix/enrich-patch`. Add `n r` and
  `tix enrich patch refackiewed [--clear] [REVSPEC]`, and display `✨` alongside
  the existing enrichments in the TUI, `show`, and rebase todos. Legacy marking
  publishes its header, approval, and descendant ref rewrites atomically with
  one undo operation, preserving staging and worktree bytes. Existing identities
  need only a notes update. Keep tree checks independent.
  
  Browsing reads existing metadata only. Explicit fingerprinting uses the
  existing mutation worker and progress display. Preserve unchanged AutoMerge
  header order so no-op remerges retain commit IDs, and seed identities on new
  AutoMerges even when their first-parent delta is empty. Document the identity,
  eligibility, lifecycle, and performance rules in `spec.md` and `README.md`.
- <csr-id-4a7437b093b4b53db418407b71cf5c503748ec93/> toggle hidden history directly with `Shift-H`
  Showing configured hidden ancestry required the `v h` sequence or the
  command menu. Route `Shift-H` through the existing hidden-history action
  from history and both changes panes, including with a shortcut group open.
  Ordinary `h` and Shift-Left retain horizontal navigation; modal pickers keep
  consuming shortcut letters as input.
  
  Document the direct hidden-history and push shortcuts in `?` help and a
  README keyboard section linked to the full specification. Embed the capital
  shortcut letters in the displayed verbs, following the existing action style.
  Cover terminal key encodings, both toggle directions, focused panes, prefix
  groups, command-menu input, and rendered help. All 612 Tix tests pass.
- <csr-id-4e3d5fe97e6214b9bfefb07a3c96da502381a510/> create detached worktrees with source pins
  Spinning off an experiment previously required a local branch. Add
  `tix wt switch --detach [COMMIT]` (`-d`) to create a linked worktree at
  the current physical `HEAD` or a supplied commit revision. Keep the
  existing `--path` override and shell handoff, and choose numbered sibling
  paths when multiple experiments start at the same commit.
  
  When the source worktree already has valid Tix pins, create an ordinary
  symbolic pin there targeting `worktrees/<id>/HEAD`. Reuse the shared pin
  helper so external commits and checkouts stay visible in the source's
  history. The source pin is the entire parent/offspring relationship; the
  new worktree starts unpinned and no branch is created.
  
  Document the command and cover creation, protected destinations, invalid
  and unborn targets, physical versus remembered HEAD, and pin privacy and
  following from both main and linked source worktrees. Validate with all
  611 Tix tests, scoped Clippy, formatting, and CLI smoke checks in SHA-1 and
  SHA-256 repositories, including shell handoff and bare-repository creation.
- <csr-id-b2ef61af8ff44d212931b29810d65bcd95c85c12/> discard selected worktree changes
  Worktree paths could be amended, but discarding an unwanted edit required
  leaving `tix`. Add `Actions discard` to the command picker and reuse `a d` for
  the focused Worktree path. History keeps `forget`. Share action visibility
  between the picker, popup, and footer so discard also works when the selected
  history entry cannot be amended.
  
  Use Git with literal pathspecs to restore unstaged edits from the index and
  reset staged or conflicted paths in both the index and worktree to `HEAD`.
  Remove untracked and intent-to-add files, restore rename sources, and support
  an unborn `HEAD`. Revalidate the selected change before acting, reject
  unsupported submodules, and preserve unrelated paths and history. Close the
  actions group after discard so a repeated key cannot discard the next path.
  
  Update `spec.md` and cover menu routing, rendering, staged and unstaged edits,
  additions, renames, conflicts, literal filenames, stale selections, and index
  locks. All 602 tests pass with `sha1,sha256`, and all 607 pass with
  `blocking-network-client` as well. Formatting and scoped Clippy checks pass.
- <csr-id-dd9ef94492d6fcd5e915a249c1a7a9507c501419/> track unnamed AutoMerge inputs by change ID
  AutoMerge previously required a named input and an unambiguous branch or pin
  at HEAD. Allow selected commits outside HEAD's ancestry to be merged into
  HEAD, preferring local branches and ordinary pins through the existing fuzzy
  picker and falling back to effective change IDs. An unnamed or ambiguously
  named HEAD uses the same fallback. Merge parents retain unnamed inputs
  without creating tracking refs or pins.
  
  Track logical rewrites separately from ref movement so change inputs follow
  retained commits through edits and todos without following inserted children
  or copies. Dropped inputs and inputs squashed into a different identity lose
  their subscription. Exact edits take precedence during both dependency
  discovery and replay, including inputs outside the lookup projection.
  
  Resolve change IDs lazily within the active history only when hidden tips
  bound it. Keep missing or ambiguous inputs at their recorded version, report
  ambiguity, and never choose a version by timestamp. Preserve this boundary
  when expanding replay graphs, and carry diagnostics through UI and CLI
  completion paths with CLI notices on stderr.
  
  Reuse AutoMerge's metadata, removal picker, muting, nested replay, checkout,
  signing, and undo machinery. Update `gix-tix/spec.md` and cover selection,
  metadata, bounded resolution, exact placements, insert/split/copy/drop/squash,
  nested conflicts, multiple memberships, and undo.
- <csr-id-5dadfe1ec2db1cfaaa6da730511d22d8c5f78b6a/> add automatic merges of named tips
  Keep a checkout composed from named branches and pins without turning their
  merge into an obstacle to editing or rebasing its inputs. Store ordered ref
  subscriptions in `tix-auto-merge` commit headers and resolve them again when
  inputs change, on travel, or through an explicit remerge. Initial creation
  preserves source refs and checks out the derived commit detached.
  
  Merge inputs in order, retaining a conflicting tip as a parent while muting
  its entire tree contribution. Exclude muted inputs from intermediate merge
  ancestry so later inputs can still contribute. Generate titles such as
  `✔️ A 💥 B ✔️ 📌`, prune disappeared refs, preserve distinct subscriptions
  when tips converge, and collapse a single remaining subscription to its tip.
  
  Reuse the command popup's fuzzy picker for `aM` and input removal. Prefer local
  branches, then pins, remote branches, and commit tags. `aU` refreshes the
  selected AutoMerge HEAD; `ax` removes a selected input and disambiguates its
  memberships; `aX` chooses an input from the selected AutoMerge. Preserve input
  refs, including subscribed pins which checkout cleanup would otherwise consume.
  
  Maintain derived commits throughout the current editable projection using the
  existing transactional edit and lazy replay machinery. Pending inputs replay
  independently; conflicting optional replays retain their original patch and
  stay muted. Rebase todos use ordinary `pick` lines and resolve subscriptions
  from final ref placements across fork sections. Review finishing and branch
  attachment also update dependent merges. Keep generated trees and titles out
  of direct editing while allowing ordinary descendants and enrichments.
  
  Group ref changes and checkout in undo, verify input refs at publication, and
  retain only detached AutoMerge metadata while the UI is idle. Watchers remain
  read-only. Document the behavior in `gix-tix/spec.md` and cover conflict muting,
  replay, external resets, pruning, nested dependencies, todo continuation,
  review finishing, attachment, concurrent changes, picker actions, and undo.
- <csr-id-3b1e725284e3db802384541cd612af07fae5166d/> pin related history from the view menu
  History reports hidden branches at their shared base and upstream
  relationships at local branch tips, but those indicators did not provide a
  way to bring the related history into the view.
  
  Add View → show related history (`v o`) to collect all matching hidden
  branches or unnamed tips and the selected branches' configured upstreams.
  Resolve upstream names through fetch refspecs and deduplicate by reference
  identity so distinct branches remain selectable. Pin immediately for one
  target; reuse the command menu's searchable picker and Escape handling for
  multiple targets. Report when there are no related targets.
  
  Create or reuse ordinary pins and select the target after refresh. References
  remain symbolic and are resolved again when chosen; unnamed commits use fixed
  pins. Pinning hidden history now shows the commits connecting the tip to the
  shared base with the existing dim, read-only boundary styling. The shared
  visibility calculation handles both cached refreshes and initial loading,
  while older shared ancestry remains hidden, including across merge parents.
  Only moved reference decorations may redirect refresh selection, so an
  unchanged branch cannot override the chosen pin target.
  
  The normal pin undo log and persistence apply. Derive visibility from current
  view tips so restarting preserves the revealed range and unpinning hides any
  rows no remaining tip needs. The checkout stays unchanged, and there is no
  separate state specific to the related-history action.
- <csr-id-855622bb4b34475b6622bccd5854e0226153e65e/> use one branch color in history
  Local branch labels were less prominent than remote-tracking labels in the
  history view. The different colors also made branch kinds visually compete
  when their shared role as branch names was more useful.
  
  Render local, remote-tracking, checked-out, and remembered branch labels in
  the existing remote-branch yellow. Apply the override where history labels
  are rendered so the reference tree keeps its own palette. Retain tag colors
  and annotated-tag emphasis, detached-worktree colors, and branch markers.
  
  Update `spec.md` and the existing rendering checks for branch colors,
  worktree labels, and both tag styles.
- <csr-id-63ff45ae57fcd253d9b97d16184d56d8bb11d914/> show diff statistics in reword editors
  Existing commit-message editors showed the message and identities without
  any summary of the underlying patch. New-commit editors already provided
  per-path churn, signed net line counts, and aggregate totals.
  
  Reuse that summary writer for both the TUI and command-line reword documents.
  Compare the selected commit's tree with its first parent, or the empty tree
  for a root. Pending rebases retain their recorded comparison parent so the
  summary describes the original patch independently of the current checkout.
  
  Keep the summary in comments that are stripped from the saved message, using
  the display formatter to keep filenames containing line breaks on one line.
  Update `spec.md` and cover committed line counts, root and merge comparisons,
  pending rebases, and message preservation in regression tests.
  
  Windows CI rejected the diff-stat fixture's newline filename in the tree editor
  with `WindowsIllegalCharacter`. This fixture only stores a Git tree and never
  checks the unusual filename out. Write a sorted tree object directly so the
  cross-platform test retains its newline-sanitization coverage without invoking
  filesystem-name validation. The targeted test and workspace formatting pass.
- <csr-id-adb47530963f22eda962cc522e239cca2002012f/> confirm undo and redo with a second key press
  A stray `u` or `U` previously applied an undo queue entry immediately. Require
  `uu` for undo and `UU` for redo, showing an informational prompt after the first
  press. Each operation consumes its confirmation, and changing direction arms
  the new direction instead of changing history.
  
  Keep confirmation in `App` and cancel it on intervening input, new feedback,
  or conflicts. Handle Escape locally before pane or worktree navigation, and
  cancel input that bypasses `App::update`, including command menus, mouse input,
  paste, and focus loss. Ignore reported key repeats and releases so holding a
  key cannot confirm or repeat an operation. Preserve undo progress, conflict and
  review restrictions, `a u`, and `Ctrl-u`.
  
  Update `spec.md` and add regressions for confirmation, cancellation, keyboard
  event kinds, and blocked operations. All 556 tests, formatting, and Clippy pass.
  A live terminal check against a disposable two-entry queue verified the prompts,
  unchanged references after single presses, and one-step undo/redo after confirming.
- <csr-id-122185f45330a39ebd2eaccc7080130f39777922/> compact conventional prefixes in history
  Conventional types and scopes consumed space needed for commit subjects,
  while narrow history discarded the entire prefix, including breaking-change
  markers. Render known types as bold colored symbols, scopes in italic cyan,
  and breaking changes with a bright red `!`. Let the existing adaptive layout
  drop scopes before hiding metadata, using the displayed widths.
  
  Keep this presentation within interactive history. Plain `tix show`, rebase
  todos, commit-message panes, and enrichment notes retain their prefixes.
  Preserve Markdown paragraph context so leading subject text such as
  `# heading` and `---` stays literal.
  
  Extend regression coverage for prefix grammar, custom types, non-UTF-8 text,
  Markdown, selection and hidden-row styling, and narrow layouts. Synchronize
  `gix-tix/spec.md` with the symbol mapping and display rules.
- <csr-id-5924d82de7e3e44dc0134db54b16c9d6bab4d903/> highlight the configured author
  History rendered every actor in similar green text, making the active Git
  identity difficult to distinguish from other authors and attribution actors.
  Raw identity matching also missed older names that the mailmap displays as
  the configured person, such as `Sebastian Thiel` appearing as `Byron`.
  
  Retain Git's configured author as detached UI state and refresh it with
  repository context changes. Resolve both the configured identity and each
  actor through the borrowed mailmap lookup used for labels, then compare
  canonical names and emails independently of the mailmap display toggle.
  
  Render matching authors and attribution actors in bold bright cyan while
  other actors remain regular green. Preserve selection, copy feedback, bot
  labels, and GitHub noreply italics.
  
  Keep `spec.md` and rendering regressions together with the implementation.
  Cover canonical identities, configured aliases, historical names and emails,
  same-name nonmatches, agents, and trailers. A live terminal check verifies
  that both forms of the human identity stand out from `[Codex]`.
- <csr-id-b0b2b108cb26278593a938a0fa0d913b9e244c8e/> make agent trailer suggestions configurable
  Read `tix.trailer.assistedBy` and `tix.trailer.coAuthoredBy` from Git configuration while preserving the existing defaults. Editor comments identify either the effective configuration source or the key that can override a default, without separating the suggested trailer lines.
  
  The Windows fixture CI failed the configured-trailer source assertion because
  joining `.git/config` preserved a forward slash inside a native Windows path.
  Join each component separately to match the configuration reader's path spelling.
  The targeted trailer-source test and workspace formatting pass locally.
- <csr-id-aac712154a3582c8538c3fd1b416ffa9abf1c74c/> offer the configured author while rewording
  Older commits can carry an author identity that differs from the one currently configured in Git, and re-entering the configured identity in the reword editor is unnecessary friction.
  
  Show a commented `ConfiguredAuthor` beside a differing `Author`. Uncommenting it makes that identity authoritative while preserving `AuthorDate`; matching or unavailable configured identities remain omitted, and other commit editors stay unchanged.
- <csr-id-8341aa06ede3ec7621a5e3d1d4c4d8d2c8c34592/> expose HTTP client features
  Forward curl and reqwest transport selection to gix while enabling Tix blocking network support. This makes fetch available in standalone tix builds with either HTTP backend.
- <csr-id-166606a5e772397ac599f8793c7277df5bcfbb6e/> navigate worktrunk search with ctrl-p and ctrl-n
  Reuse the existing arrow-key navigation behavior for Ctrl-P and Ctrl-N while the worktrunk search is active.
- <csr-id-6f82c8d2845860db5a35935049b51beeb8a2ea8d/> retry rejected pushes with force-with-lease
  A rewritten active branch previously left users with only a failed background push and no in-interface recovery path.
  
  Run pushes in porcelain mode so local force-related rejections can be identified reliably. Keep the rejected request as a modal prompt, retry it once with force-with-lease on Enter, and let Escape cancel. Forced retries and unrelated failures remain final errors, with both porcelain and stderr diagnostics preserved.
  
  Cover detached tix/HEAD pushes, successful guarded rewrites, stale leases, rejection classification, prompt reporting, and retry input, and document the behavior.
- <csr-id-85d2539b0a542ae65c8859d56d4656909332bb12/> add repeatable trace output
  Give the standalone `tix` binary a bounded `-t`/`--trace` counter with forest INFO, forest DEBUG, flat DEBUG, and flat TRACE modes. Keep the option outside the shared subcommand platform so `gix tix` can inherit tracing from `gix` without exposing a duplicate flag.
  
  Buffer explicit traces independently until command and terminal-UI teardown. Use the local `gix-trace` forest instead of adding `tracing-forest`, and include completed spans in flat modes so `-ttt` and `-tttt` expose the work performed rather than events alone.
  
  Carry the spawning span and subscriber into push, fetch, worktree-removal, and worktree-picker metadata workers with `in_thread()`, matching the existing workers. Forest regression coverage checks scoped-subscriber propagation, nested worker output, deferred root completion, filtering, and the latest values of fields recorded after span creation.
- <csr-id-613416d3541132fc589665429681f9cae11d7fa1/> show worktree table non-interactively
  Add `tix wt show` for scripts and quick inspection without entering the picker. It reuses the picker table renderer and parallel dirty-state workers while carrying one incremental history graph across all worktrees, then emits complete, unclipped plain output only after every row has loaded. A failed row aborts instead of presenting partial data as complete.
- <csr-id-4369eb7d291ec94c3adad5a4ab78ff561ee15238/> remove worktrees from CLI and switcher
  Add Git-style force levels to `tix wt remove`, hand the invoking shell back to the main worktree, and safely clean up merged associated branches with guarded reference deletion. Expose double-key removal in the picker through its existing background-task slot, with phased progress, non-interruptible worker lifetime, and post-removal reinventory.
- <csr-id-e1650c07ed3a64db2f9abbd6240d2b97b77385ec/> create branches while switching worktrunks
  Add --new-branch NAME as a branch-only alternative to the positional switch target. Create a missing local branch at the logical Tix HEAD, including the remembered branch while physically detached, then reuse the existing worktree resolution and creation path.
  
  Existing branches are never moved, already-claimed branches reuse their worktree, and --path remains available for either switch form.
- <csr-id-6fbeec7e4aad7918e94044e7dd6e7516a65538ba/> filter worktrunks by name
  Open an inline fuzzy search from the worktrunk picker so large worktree inventories can be narrowed without leaving the combined history view. Reuse the command menu Unicode-safe editing and fuzzy matching, map filtered positions back to stable inventory rows, and defer each preview rebind until the selected row has painted.
  
  Arrow and page keys navigate matches, Enter promotes the match, and Escape restores the selection that opened the search. Page movement uses the visible table body rather than counting its header.
- <csr-id-204e2c28f7b9065481664aa5c6f00504611899d9/> present worktrunks as a compact table
  Replace the unstructured worktree rows with aligned worktree, status, base-diff, and commit-relation columns so streamed state remains scannable beside history. Keep the distinguishing end of long worktree names visible with display-width-aware left truncation, and distinguish current, main, and linked worktrees in the gutter.
- <csr-id-83abf98207bf71c61238754f424ab73fc736fcfe/> compact history beside stacked changes
  Use the existing stacked-changes layout as the compact-history trigger. Keep gutters and graph through each commit node, then render only a Conventional Commit prefix-free title while preserving review and selection highlights.
- <csr-id-358832da84112e4dc21bdc08bb830b71b6bf4f1f/> add a worktree switcher
  Add a native worktree picker that streams dirty state, Tix-aware ahead/behind counts, and base diffstats while embedding the existing interactive history in at least half of the terminal.
  
  Allow explicit local branches to reuse or create linked worktrees, and generate caller-directory wrappers for Bash, Zsh, Fish, Nushell, and PowerShell. Keep repository handles out of idle picker state, bound concurrent inspection, and leave forge integration and remote-branch creation out of scope.
  
  # f0509d425e fix: dispatch repository-free gix tix commands before discovery
- <csr-id-4dab28e5b113c0bfc3a5a2c10d6bc95f072b7b0c/> fetch a configured remote with progress
  Add a general fetch action under the actions prefix using gix, including configured remote and refspec selection with phase-weighted progress in the message row.
  
  Share the existing background network slot with push so only one operation can run at a time. Prefer the active branch fetch remote, then origin or the sole remote, including from detached review checkouts. Keep network actions behind the blocking client feature.
- <csr-id-e1fa0c27ad622818e617f3f6f32860a301550d79/> push the tix/HEAD branch in the background
  Expose aP when the worktree HEAD pin names a local branch and resolve the push remote using Git configuration precedence. Run git push with the remote and branch as explicit arguments without blocking the TUI.
  
  Show the active task in the footer, report completion with severity-aware notices, refresh references after success, and prevent normal exit while the task is running.
- <csr-id-c742cb383d4280f520e518f78b8c8622095928d7/> add commit command aliases
  Let command-menu users search by the selected object instead of remembering each verb. Treat every available action and enrichment, plus commit message and changes information, as a commit search match while preserving existing group scopes.
- <csr-id-38893d304e209ef11db07e2b00743b58a997b723/> highlight checked-out reviews
  Shade a checked-out review from its first visible history gutter through its metadata with a purple background, leaving one normal cell before the title.
  
  Apply the review band after ordinary selection styling so it remains stable while the selection continues to show everywhere outside it.
- <csr-id-68dfb05413d0eb1f421e5173f3733989f06657b2/> render review commits as graph diamonds
  Replace the ordinary commit disc with the review diamond directly in full and compressed history graphs. HEAD and pending topological choices still override the diamond.
  
  Remove the duplicate metadata marker while preserving pin and stash spacing, and style non-HEAD review diamonds like existing review decorations.
- <csr-id-72cafd90e5dcbe2d2749d9ff46dfde4b9e1412d9/> copy-insert active reviews
  Make copy-insert available whenever move-insert is available, including when HEAD is an active review commit.
  
  Strip review identity and return ownership from the copied occurrence so the retained source remains the sole owner of its review resources. Reuse the same identity removal when finishing reviews.
- <csr-id-2d9dd49f3bc991b0fbf2f766feedcb53fd7acd17/> add view selection by entry number
  Add a View Select command and v c shortcut that collect a displayed #N through the existing notice area. Resolve the number relative to the selected row's visual root so duplicate entry numbers in disconnected history trees cannot move the cursor across trees.
  
  Keep invalid input editable, support pasted entry numbers, and document and test the interaction.

### Bug Fixes

- <csr-id-2ac7bd84b572c1b7f32548792ebb2985c4dea58b/> retain caller locations in standalone diagnostics
  `gix` now makes caller-location printing opt-in independently of error
  representation. Standalone `tix` should continue showing captured locations
  when `main()` returns an error, including custom builds with default features
  disabled. Enable `gix/error-print-location` on its existing dependency.
  
  Document the diagnostic contract in `spec.md` and add a binary regression
  check that ordinary Debug includes the caller file while alternate Debug
  continues to omit it.
- <csr-id-e7593a8b51de4b49fb335b36f9e8d1b3b0af2664/> quote terminal controls in history and rebase metadata
  Repository-derived commit titles and authors reached plain history and rebase
  todo output with terminal control sequences intact. A cloned
  commit or mailmap could therefore overwrite output or manipulate the terminal.
  
  Use `gix::quote::for_display()` after rendering plain metadata, including
  mailmapped authors and rebase anchor titles. Keep todo commands and
  machine-readable reference state intact, and document the display behavior in
  the Tix specification.
  
  Regressions cover ESC, BEL and Unicode control sequences in metadata and anchor
  titles. Todo parsing continues to accept quoted informational metadata.
  
  Git baseline: `pager.c::setup_pager()` at `d38352cd43ab` routes terminal output
  through a pager; Tix's plain stdout paths instead need explicit quoting.
  
  The tree after this commit matches the previously validated sanitizer fix,
  whose complete 461-test Tix suite passed with isolated Git configuration.
  The two terminal-control regressions also pass independently with
  `cargo test -p gix-tix --lib --features gix/sha1 terminal_controls`.
- <csr-id-7a87bba26a5879d4d1774c73f04e4e13bc23ee0f/> reject checkout branch names that look like options
  A cloned repository may contain a local branch named `-f`. Returning through
  its symbolic Tix pin passed that name to `git checkout` as an option, forcing
  away uncommitted work while reporting a successful branch return.
  
  Reject leading-dash branch operands in `checkout_branch()` and route symbolic
  pin checkouts through that same guard. Existing checkout failure handling
  preserves the departure and return pin. A `--` separator would instead change
  the operand into a pathspec and would not perform the intended branch checkout.
  
  An isolated regression starts from `refs/heads/-f`, travels to an ancestor,
  changes a tracked file, and returns through the HEAD pin. Before the fix it
  reports success; afterwards it refuses the option and preserves the file,
  detached HEAD and pin. Explicit branch checkout shares the validation.
  
  Git reference: `refs.c::check_branch_ref()` at `d38352cd43ab` rejects leading
  `-` in porcelain branch names, although plumbing can still create such refs.
  Validation: all 21 time-travel tests pass with SHA-1 enabled.
- <csr-id-185e304751edf8fe08f4d9ff786bae578982dd85/> validate undo changes before updating rebase references
  A trusted rebase document can intentionally describe reference edits beyond
  those shown by its generated body. Exposed that edits to the
  undo queue itself were rejected only after those refs and other refs had
  already changed, destroying the very history needed to recover.
  
  Validate the undo change set before applying the checked, non-dereferencing
  reference transaction, then record its actual applied changes. Keep the complete document trusted:
  tag and remote-reference edits remain possible and are recorded for undo.
  Only unrecordable changes fail before any reference is written.
  
  Regression coverage applies edited state anchors to both queue refs and
  verifies that the queue and other refs survive. A companion test applies
  explicit tag/remote deletions and restores them through undo. The prior
  implementation fails the reference-preservation assertion.
  
  Git reference: `Documentation/git-update-ref.adoc` at `d38352cd43ab` describes
  checked reference updates; the Tix undo queue is an additional local invariant.
  Review correction: a `MustNotExist` update can succeed as a no-op if the ref
  already points at the requested target. The regression now models creation
  while editing the document and verifies undo does not delete the existing ref.
  Validation: all 134 edit tests pass with SHA-1 enabled.
- <csr-id-39277cc102f8430ce8e6706d64955bd3e6ca9a8b/> keep travel descendants attached to rewritten commits
  Restricting travel to its destination route also removed later descendants
  from the rewrite graph. Visiting a pending middle commit finalized it while
  the branch above it still reached its old pending version, leaving two
  versions of the same change visible in the TUI.
  
  Keep the loaded edit graph for descendant rewrites and pass the original
  travel route separately to the replay engine. Only the destination route
  and its eligible AutoMerge inputs replay content. Affected descendants
  follow rewritten parents lazily, retaining their trees and original replay
  bases; their references and notes move in the same existing transaction.
  Pending commits whose parents did not change remain untouched.
  
  Remap the replay route independently across subsequent passes so AutoMerge
  collapse cannot widen it. Shared ancestry and unpinned history outside the
  loaded view retain their previous boundaries.
  
  Add a regression for a pending middle commit, its retained descendant, and
  onward travel. Update the sibling, merge, and backward-travel assertions to
  require connected parent links while preserving content replay boundaries.
- <csr-id-28a32b5420a2c0594c35447958aa2fd206b285b8/> keep Windows editors attached to the console
  `gix-command` prepares background helpers with `CREATE_NO_WINDOW`. Even with
  inherited standard streams, that flag gives Windows editors a separate hidden
  console. Vim and Nano can exit unsuccessfully, while Helix can wait invisibly
  for input that never reaches it.
  
  Clear the creation flags when launching Tix's configured editor so both direct
  commands and shell commands share Tix's console. The common launch path covers
  editing from the TUI and command-line operations without changing editor
  selection or the handling of the edited document.
  
  Add an isolated Windows regression that runs in a hidden test console and
  checks that the editor shares its caller's console before editing the file.
  Checking console process membership matters: opening `CONIN$` alone also works
  in the separate hidden console. Document the console-inheritance guarantee in
  `spec.md`.
  
  Verified interactive launches with Vim, Nano, and Helix, including returning
  from Vim and Helix to the TUI. The regression fails before the fix and passes
  afterward. The combined editor and command checks pass 75 tests; the remaining
  bare-clone test fails identically with the original implementation on Windows.
- <csr-id-ee55cb2bcd0adbb814c4cfdbecdea91c746de54f/> confine travel replay to its destination path
  Branch and Git-hash travel loaded history without the normal hidden boundary.
  Old pending markers in merged ancestry could replay hundreds of commits,
  changing identities and metadata even when their file contents stayed intact.
  The shared replay engine also reparented siblings and later descendants that
  were unrelated to the requested checkout.
  
  Limit travel to editable commits in `HEAD..destination`, plus the destination
  itself. This permits refreshing a pending `HEAD` or backward destination while
  preserving older shared ancestry, siblings, and commits beyond the destination.
  The limit applies even without hidden history and when an explicit view omits
  HEAD. Branch and hash resolution now infer the usual hidden boundary, and
  hidden or shallow destinations remain exact checkouts.
  
  Keep AutoMerge dependency replay inside the original route, preserving the
  bounded change-ID lookup window and treating outside inputs as snapshots.
  Collapsing a merge cannot widen later replay passes. Pending boundary parents
  remain unchanged, including when accepting and resolving a travel conflict.
  
  Cover CLI resolution, endpoint replay, omitted HEAD, shallow boundaries, both
  ordinary merge sides, off-path identities, AutoMerge collapse, local changes,
  and conflict recovery in disposable repository regressions.
- <csr-id-cc9111f89f68f8dbac78ef699c8188feae45c0c1/> make finishing reviews undoable
  Finishing explicitly cleared undo history, and accepted review-return conflicts
  suppressed recording through resolution. Even recording a successful finish
  was insufficient for redo: undo restored an active review, whose blanket guard
  hid the queue again.
  
  Record the complete finish transaction using the normal undo machinery,
  including its checkout, review resources, return pin, and patch approval.
  Recognize review-ending entries by the review-reference deletion they already
  contain, so they remain reversible across active reviews without a new queue
  format. Remove the UI veto and the special conflict-recording suppression.
  
  Keep ordinary edits during active reviews unrecorded and discard stale redo
  after those edits. Empty transactions, including cancelled unpublished previews,
  leave the queue alone. Cover attached and detached returns, repository reopens,
  another active review, edit-and-retry, and grouped return-conflict resolution.
  Update the review specification with the undo and redo contract.
- <csr-id-f907ec16aed66d6a72c6e857b9f210d4ef3fa4e9/> preserve commits below a finished review
  Finishing a review replaced its parent with the reviewed tip and transplanted
  only the review and its descendants. Independent commits inserted below the
  review disappeared from the resulting history, even though the review's exact
  tree retained their changes.
  
  Find the ordinary ancestor chain exclusive to the review and replay each patch
  onto the reviewed tip before attaching the finished review. Preserve change IDs,
  authors, messages, Git notes, and references, and reparent affected side history.
  The review keeps its exact tree and remains the only newly approved patch.
  
  Reject hidden, pending, nonlinear, or conflicting additions without publishing
  changes. A shared merge base remains valid. Cover single and multiple inserted
  parents, review and original successors, notes, distinct patches, and atomic
  failure, and document the completion behavior.
- <csr-id-3932d1d352f729848e9c554c6b5be7c547c86ba4/> keep command palette input responsive
  Every palette keystroke marked the full view dirty, formatting and measuring
  all changed paths even when only the query and matching commands changed.
  Large dirty worktrees therefore made ordinary typing noticeably slow.
  
  Retain one terminal-sized background buffer while a command or AutoMerge input
  menu is open and reuse it for menu-only redraws. Process these redraws after
  normal repository lifecycle and watcher handling. Pending background changes,
  resizes, and menu dismissal still redraw the full view, and menu input leaves
  the background frame deadline intact so it cannot postpone streaming updates.
  
  Regression coverage compares cached and complete frames across filtering,
  expansion, cursor placement, resizing, and updated worktree contents. In a debug
  build, eight palette edits over 20,000 changed paths dropped from about 350 ms
  to 10 ms. Update `spec.md` with the redraw and detached-buffer lifetime rules.
- <csr-id-5d89748b2e6c856ee2bbc7d4b0289bd2241c6318/> recover when worktree removal interrupts the UI
  An external remover can delete a linked worktree's `HEAD`, `commondir`, or
  `gitdir` before its checkout and administration directories disappear. The
  lifecycle check only noticed missing directories, so reference refreshes and
  view loads could exit while reopening that incomplete repository.
  
  Treat missing administration files as worktree loss and enter the normalized
  common repository. Explicitly clear its in-memory worktree path: overriding
  `core.bare` alone could retain the main checkout. Recovery leaves that
  checkout's `HEAD` and index untouched.
  
  Retry interrupted renders and snapshots through the existing lifecycle
  boundary. Keep refresh graphs and distinguish worker requests made before
  recovery so late failures reload the surviving history. A disappearing picker
  preview becomes unavailable instead of closing the UI. Requests against the
  recovered repository still propagate errors normally.
- <csr-id-566ce68a19ffd04331dac62fa0f2ab9b87fc9289/> show background progress in the message area
  Push displayed a separate line above the footer before putting a force-push
  prompt in the ordinary message area. Use that same message area for push,
  fetch, and worktree-removal progress so their status has a consistent place
  and does not reserve an extra row beside foreground feedback.
  
  Keep background task state independent from notices. Held-command help takes
  priority, followed by prompts and ordinary notices; the latest progress
  resumes when they clear. Preserve the completion fill, wrap long progress
  text, and move it above prefix popups like other messages.
- <csr-id-71510276f0277dd8f2a9ea54548040d7a62d7e2f/> simplify travel hints for clean worktrees
  When there are no local changes, advertising both `2 stash & travel` and
  `@ with worktree` suggests a distinction that does not affect the checkout.
  Show only `@ travel` for a current clean worktree status, or `@ return` at a
  pinned destination. Preserve both hints for dirty or unknown status, including
  untracked-only changes and unwatched or failed status snapshots. Key bindings
  remain unchanged.
  
  Build the travel shortcut spans once and reuse their width for prefix-popup
  positioning so the Information popup remains attached after the footer shrinks.
  Extend the existing rendering regression for clean, dirty, and unknown status,
  return destinations, shortcut underlining, and popup alignment.
- <csr-id-4d549fe0d6416a0e779059ad9f5782013c837d79/> validate only the new commit parent
  Creating a commit reused checkout-ancestry validation, so a finalized parent
  could be rejected because an older visible ancestor still needed replay. With
  no hidden tip, the error directed users to time-travel through that history
  even though creating a child did not require changing it. A pending selected
  parent on another branch could also escape the checkout-based check.
  
  Validate the actual insertion parent before any objects or refs are persisted.
  Keep the existing pending-state predicate and AutoMerge exemption, but do not
  scan older ancestry for insertion. AutoMerge maintenance and validation of other
  edit operations retain their existing behavior.
  
  Cover every CLI content source and shared TUI normal/empty creation, including
  ordinary merges and selections away from HEAD. Check that older ancestry stays
  intact and that rejection preserves refs, undo state, index bytes, worktree
  files, and the object database.
- <csr-id-3fbd9486aab1f162b9299f9c5d9332249dd75b5d/> preserve staged changes when rewording
  Rewording a checked-out commit used the shared rebase engine's mixed index
  reset because reword retains lazy-replay metadata. That discarded staged
  versions even though the commit tree was unchanged, including contents no
  longer present in the worktree. The editor and explicit-message paths were
  both affected, as were linked checkouts and empty rewritten descendants.
  
  Recognize replacements that change only commit metadata and omit index resets
  for their unchanged output trees. Keep explicit path updates and pending HEAD
  finalization consuming the selected staging as requested. Split and insertion
  also retain their existing index behavior, even when their resulting tree is
  unchanged. Document index preservation in `spec.md`.
  
  The regression exercises TUI and CLI entry points against ordinary and empty
  HEAD commits, linked targets, and empty linked descendants. It verifies exact
  index bytes and worktree contents, including staged data absent from disk. A
  second regression keeps an unchanged-tree pending path amendment updating its
  selected index entry while retaining unrelated staging.
- <csr-id-4b5ca4e0222443b8e8b059bcca05d429fbc0be41/> Isolate Tix tests from the invoking worktree and environment
  Tests must keep Git subprocesses and repository reopens inside disposable
  fixtures even when the invoking shell exports repository selectors, signing
  configuration, or a shell-handoff destination.
  
  Route fixture Git commands through `gix-testtools` and share their isolation
  with production subprocess paths in test builds. Use deterministic isolated
  options for repository reopens under test. Run the worktree-removal command test
  in a child with its inherited shell-handoff destination removed.
  
  Skip default file logging in test builds and isolate the fetch transport test,
  so command tests cannot write user logs or pass user configuration to Git.
  
  A destructive discard regression checks that inherited selectors cannot change
  another disposable repository or its index.
  
  The regression fails against the prior code by changing the other fixture.
  All 726 Tix tests pass with SHA-1 and blocking network support from an isolated
  source copy. Existing snapshots are unchanged. Workspace formatting and Clippy
  for all affected packages and targets pass.
  
  Windows fixture CI reported `hostname contains invalid characters` in the bare
  clone tests: `std::fs::canonicalize()` added a verbatim device prefix that Git
  parsed as an SSH source. Use `gix::path::realpath()` to make fixture paths absolute
  without introducing that prefix. Both bare-clone regression tests and workspace
  formatting pass locally.
- <csr-id-a10fe50e505ba5af9281770f82306217d063709a/> refuse to push unfinished visible history
  A branch can contain lazy rebases or unresolved replay state beneath an
  otherwise finalized tip. Publishing it exposes temporary commit trees. Check
  the branch selected for push through every merge parent before both the initial
  push and a force-with-lease retry, reporting the blocking commit without replaying
  or changing local history.
  
  Limit validation to the active view's hidden boundary: exclude every hidden tip
  and all of its ancestors, including ancestry shared through other merge parents.
  Hidden history may retain unfinished markers that should not prevent publishing
  the visible work. Disable the check completely, including source locks, when no
  hidden tips are known or hidden history is shown. Carry the active hidden tips
  with the push request so a force retry keeps the same scope.
  
  Reuse the existing pending-state predicate for lazy parents, merge replay
  continuations, unavailable patch identities, and unfinished signatures.
  AutoMerges count as finalized regardless of their state; their visible Git
  parents are still checked. Validate the original objects that Git transfers
  and its actual local source ref, ignoring replacement objects and namespaces.
  
  When validation is active, hold standard ref locks on the source and each
  symbolic referent until Git finishes, so a concurrent rewrite cannot replace the
  validated history. Handle shared refs from linked worktrees and release locks
  on every return path. Join the push worker during shutdown so exiting Tix does
  not abandon its locks. Keep native Git's destination mapping and
  `--force-with-lease` behavior intact.
  
  Document the behavior in `spec.md`. Regression coverage includes every pending
  marker, visible ordinary and AutoMerge ancestry, hidden tips and shared ancestors,
  unbounded views with a pre-existing source lock, namespace and replacement
  disguises, muted AutoMerge inputs, and concurrent source rewrites from a linked
  worktree with packed and symbolic refs.
- <csr-id-49697d83c363d4b03dac3b1fbc926be5022d1937/> always copy the commit hash before its change ID
  Copying a history row currently switches between a commit hash and a change
  ID as identifier display changes, including when siblings reveal change IDs
  automatically. This makes the clipboard value unpredictable and can identify
  multiple occurrences of a change.
  
  Make `y` always copy the full commit hash first. When change IDs are displayed, append
  one space and the full change ID. Keep copied pairs usable by bracketed paste,
  which resolves their commit hash and checks the accompanying change ID.
  
  Cover explicit and automatic identifier modes, sibling selection, and pasted
  pairs in regression tests, and document the clipboard format in `spec.md`.
- <csr-id-80041fce0fb02df28b1878aa3d0915c84cf389d7/> track detached offspring from unpinned sources
  Detached worktree creation only installed a source pin when the source
  already had valid Tix pins. An ordinary attached source could therefore
  create an experiment whose later commits disappeared from its history.
  
  Always create the source-local symbolic pin when a source worktree exists.
  The existing `worktrees/<id>/HEAD` target follows external commits and
  branch checkouts without additional reference or watcher machinery. Bare
  sources remain unpinned, and newly created worktrees receive no pins.
  
  Extend the existing regressions to cover main and linked sources with
  attached or detached HEADs, with and without prior pins, and child branch
  checkouts. Verify that children starting at the same commit have distinct
  tracking targets, and update the README and behavioral specification.
- <csr-id-8fb9982a4d30ab96ce1e62df20895240f1801856/> delete AutoMerge commits without moving an unrelated HEAD
  The UI rejected every merge commit before the existing deletion machinery
  could handle AutoMerges. Allow generated merges through the same command while
  retaining the restrictions on ordinary merges and their descendants.
  
  Deleting an AutoMerge returns to its first parent only when it is checked out.
  When `HEAD` is already below the merge, keep its symbolic state, index and
  worktree untouched without a checkout-target prompt. Preserve input branches
  and reparent descendants with their existing lazy replay behavior.
  
  Cover command availability, deletion at and above `HEAD`, staged and unstaged
  content, and descendant reparenting. Update the behavioral specification.
- <csr-id-fcdf1522bbee6b6e58aa7e0fb0bdd4a4801efa7a/> keep metadata-only descendants fully replayed
  Rewording an ancestor used to mark off-checkout descendants for lazy replay
  even when neither their tree nor their parent trees changed. Besides making
  time travel do unnecessary work, that made content-derived metadata appear
  stale after edits that only changed commit headers.
  
  Share the final-state decision across ordinary edits, review completion, todo
  replay, and AutoMerge. A previously final commit can be reparented and signed
  immediately when its result and ordered parent trees are unchanged and its
  new parents are final. AutoMerge also preserves its ordered recipe and muted
  inputs. Existing pending commits and conflict-dependent writes remain lazy.
  
  Add regressions for off-checkout descendants, configured signatures, nested
  AutoMerges, and undo/redo. Adapt replay tests to use actual content changes
  when pending history is required, and synchronize `gix-tix/spec.md`.
- <csr-id-c9787369225dc8985e58d2617bf83b5bf88898be/> retain stashes when restoration fails
  A failed `git stash apply --index` previously deleted the Tix reference
  unconditionally. A conflict in `Cargo.lock` could stop Git before other
  files were restored, leaving the saved index, worktree, and untracked
  state unreachable through Tix.
  
  Delete the reference only after Git succeeds, retaining the existing
  expected-target check. Report that the complete stash remains available
  on any failed apply. This shared path protects both manual commit
  stashes and review auto-stashes, including restoration during time
  travel. Partial index and worktree changes remain available for
  inspection or conflict resolution.
  
  Match `git stash pop`, which retains its entry when application fails.
  Add a regression for an early index conflict followed by a successful
  retry of all staged, unstaged, and untracked files. Update the review
  regression to retain saved state after merge conflicts and index-lock
  failures, and synchronize `spec.md`.
- <csr-id-8b9287aad622fa31a3d17ce6ecf99b5a0d436b39/> leave the date separator uncolored
  Selected history rows invert their field colors, so the blue date background
  previously ran straight into the author background. Render the date's existing
  trailing space with the row's default colors to preserve the margin without
  moving any metadata columns.
  
  Update the selected-row buffer and palette expectations and document the
  spacing in `spec.md`.
- <csr-id-276673f2e51d9ff0027703d04dff629a5edf2b9f/> keep the command-menu hint in keyboard help
  The status line repeated the `p command` hint already available under `?`.
  Remove that duplicate to leave more room for contextual status and shortcuts.
  Adjust the shared prefix-popup anchor calculation so the expanded groups
  remain attached to their labels on the shorter footer.
  
  Keep `p command` in the information popup. Update the footer render fixtures
  and specification; the existing help and popup-alignment checks cover both
  its continued discoverability and the new layout.
- <csr-id-496b0cac8d1a24ed6679775bb8f785ec60144089/> keep pinned hidden tips visible
  A reference-tree pin could be created successfully yet disappear on return to history: hidden view tips were retained only when the entire view was empty. The same filter lost existing pins on startup.
  
  Keep each hidden view tip as a selectable boundary alongside visible stacks, without exposing its ancestry. Apply the rule to initial loading and the shared display/edit scope, and cover pin refresh selection and reloading symbolic pins.
- <csr-id-2dd4d83358f73ee4f23f114d282ddc9318313df7/> allow pushing without the actions prefix
  Outside the actions prefix, `Shift-P` decoded as comparison-parent cycling,
  which did nothing in history. Make it push the active branch directly from
  history or the Worktree pane, regardless of the open prefix menu. Accept both
  uppercase `P` and terminals reporting lowercase `p` with Shift.
  
  Keep comparison-parent cycling local to the focused Tree pane, where
  `a Shift-P` still explicitly pushes. The command popup continues to consume
  `p` and `Shift-P` as query text, even when a push is available.
  
  Update `spec.md` and regression coverage for prefix-independent pushing,
  Tree's local shortcut, and command-popup input. All 557 tests, formatting,
  and Clippy pass, and the debug executable builds successfully.
- <csr-id-25e30cf6a9e5720c139ee79fb67d8be4b1c0e949/> preserve history columns when overlays close
  Closing or shrinking changes panes could shift newly exposed history rows
  right by one cell. Ratatui 0.30 emits an extra trailing-cell blank when a wide
  emoji containing `U+FE0F` replaces text. Crossterm writes that blank after the
  two-column glyph, so subsequent cells drift even though the internal frame
  still records the correct coordinates.
  
  Before presenting each completed frame, use Ratatui's `ForcedWidth` option
  with the emoji's measured width to suppress writes inside its covered cells.
  Apply this to every presentation path, including history, command popups,
  worktree and ref-tree views, time travel, progress, and file diffs.
  
  The earlier gutter fix (`c326831070`), viewport alignment fix (`11719eb`), and
  repeat-layout fix (`9e7b9e4`) address layout geometry. This regression captures
  actual Crossterm output after pane text is replaced by `✔️`, `👯‍♂️`, or `⚠️`,
  covering the cursor movement that coordinate-based test backends conceal.
  Document the invariant in `gix-tix/spec.md`.
- <csr-id-8137c9ca506397d6b767291d09a439fc57dded3e/> preserve pending ancestry when rewording
  Rewording an already lazy-rebased commit removed its `tix-rebase-parent` even though its tree remained unchanged. Full diffs then used the physical parent, and later travel replayed carried ancestor content.
  
  Preserve the existing marker for ordinary pending-root rewrites while retaining explicit pending-HEAD finalization. Cover spill, stash, reword, diff, and travel end to end.
- <csr-id-c022346e93d833689e5de0cdd72707304da99e51/> keep enrichment notes visible on selected `HEAD` commits
  Selected rows use reverse video, which inverted the enrichment note black-on-yellow styling at `HEAD`. Preserve that note style while retaining reverse video for the rest of the selected row.
- <csr-id-2c7a4ffe961c0b5139de08db2529b00440ea3811/> preserve hidden refs after worktree switch
  `tix wt switch` previewed each worktree with inferred hidden refs, but promotion launched a fresh history view without that filter and exposed the full history.
  
  Carry the resolved hidden revisions into the promoted view and keep the full-screen session in the worktrunk process. The shell wrapper now only applies the final directory handoff, avoiding a second unfiltered Tix launch.
- <csr-id-b3af30d3c15dd7ac1a804d66e4ec14517aa97b7c/> let `tix amend` finish conflict resolution
  A resolved, materialized rebase conflict leaves its checkout commit marked pending. The default command-line amend used the strict edit path and therefore refused the commit even after the index was conflict-free.
  
  Reuse the existing checked-out pending-commit finalization path for `tix amend`. It still rejects unresolved index entries and pending commits below `HEAD`, while removing the marker from the resolved commit. Cover the materialized time-travel conflict flow and document the behavior.
- <csr-id-8d363784e94aebe096a0835ef51512215aa31339/> keep push status out of the footer
  Push alone placed its running label in the shared navigation footer, while fetch and worktree removal used the dedicated background row. This made identical background-task ownership look inconsistent and crowded the footer.
  
  Use background progress as the single task state and render every running task in the existing row above the footer. Push remains a static status there, while fetch and removal continue updating progress; remove the footer-only rendering and anchor adjustment.
- <csr-id-0bd498f4b610295063c40933b2577fffe1d2e182/> keep top-level shortcut prefixes global
  Opened shortcut groups could shadow top-level entry points: Actions interpreted `n` as `new-empty` and `p` as `split`, while the ref-tree used `p` for pinning. This made keyboard behavior depend on the currently open view.
  
  Reserve `p`, `v`, `a`, `n`, and `?` ahead of scoped shortcuts. Move `new-empty` and `split` to `a Shift-N` and `a Shift-S`, retain ref-tree pinning on `<enter>`, and route command-palette opening ahead of ref-tree input.
  
  # e500df145d fix(gix-tix): keep reference-tree pinning local
  
  fix(gix-tix): keep reference-tree pinning local
  
  Making bare `p` global routed reference-tree input to the history command menu despite the reference-tree footer promising a pin action.
  
  Restore `p` alongside Enter for pinning every displayed reference at the selected node and returning to history. Keep the command-menu opener out of the active reference tree, with coverage for routing and synthetic nodes. History shortcuts and typing inside the command popup retain their existing behavior.
- <csr-id-173d9ccefdeb84a324dcfbda5f06514bd9b2f4ad/> load resized history rows before drawing
  The metadata fill used Ratatui’s cached frame dimensions, then autoresized immediately before painting. Growing the terminal could therefore expose deferred commit skeletons as empty rows dated at the Unix epoch.
  
  Refresh the terminal dimensions before selecting visible rows and paint that same frame size. Apply the ordering to time-travel animation too, document the invariant, and cover stale-frame growth with a regression test.
- <csr-id-ee8a5e17aea74116ccbdd41f3286f108dc9763fa/> paste unique change IDs
  The history view copies full reverse-hex change IDs, but paste previously accepted only object hashes. Resolve pasted change IDs against the current Tix view so unique changes can be copy-inserted directly.
  
  When a change ID has multiple siblings, show commit hashes, select the closest match, and direct the user to cycle siblings with x before copying the desired hash.
- <csr-id-f525e433e38d43e8f6bca4e3875f8e583f4623da/> keep conflict cancellation in the TUI
  Cancelling a conflicted rebase must return to usable history. Escape could
  be intercepted by the worktree picker, and fixing input routing alone
  still left another exit: discarding a todo conflict dropped its in-memory
  objects while their preview rows remained visible until an asynchronous
  refresh. The next frame failed while loading changed paths or a commit
  message from those missing objects.
  
  Let history prompts take priority over picker input and only treat Escape
  presses as picker transitions. Restore persisted history from the existing
  display cache and recompute its lanes before repository-backed panes
  resume loading, both on cancellation and failed materialization. Discarding
  a preview leaves repository objects, refs, the index, and the worktree
  unchanged.
  
  Cover prompt routing and Escape repeats, then exercise a real conflicting
  rebase, drop its object memory, and immediately load changes and the commit
  message before any async refresh. Verify restoration of the original
  history and hidden boundary as well as unchanged repository state.
- <csr-id-ffa8977d6f124f5177f36998f937a9c6299b26f3/> allow insertion at hidden boundaries
  Treat displayed hidden commits as immutable insertion anchors for copy, paste, move, and stack operations. Plans add the inserted commits as new children without replaying the target history or moving refs attached to that history.
  
  When copying onto the checked-out hidden boundary, advance only the branch attached to HEAD and keep HEAD attached. Reject moves whose immutable target descends from the moved stack, since preserving that target would create a cycle.
- <csr-id-ab3e601e0208a03e960e90e95c26ba53cad6d525/> finalize path-scoped spills
  Path-scoped spills invalidated an existing signature whenever unselected changes remained, making the directly edited HEAD appear pending even though neither its parent nor its remaining tree required replay.
  
  Re-sign every non-review HEAD edit immediately while retaining lazy replay for rewritten descendants. Cover a signed two-file spill and prove that a follow-up edit succeeds.
- <csr-id-c8e27b6733d8c5b67b7a973d159fec87ee939f44/> ignore non-checkout symbolic pins
  Ref-tree pinning can create symbolic ordinary pins for remote, tag, or review references. Destination selection treated every symbolic pin as a local branch and failed time travel. Restrict checkout selection to direct pins and refs/heads targets so other pins remain retention-only.
- <csr-id-6541984fcab45cc45cb420c45226bd498f8f9dca/> show HEAD in plain history
  The plain history renderer suppressed the textual HEAD decoration without replacing the graph node as the TUI does, which left detached HEAD invisible. Render HEAD as @ for ordinary rows and base separators while preserving existing branch labels.
- <csr-id-b04e3cf35be9edeb6680660a4ceca723b9cda563/> replay diagnostics through worktree picker
  Route --quit-on-finish input through the focused worktree picker while preserving its read-only guarantee, and wait for each requested preview before replaying the next key. Keep graph-only metadata traversal from marking commits as delivered so later previews emit their history rows and keep the selected commit aligned with its change panes.
- <csr-id-cf4b42de007905ee700d492ef57a49a0e0eb4a6c/> batch worktree picker metadata
  Load graph-derived data for every worktree in one background pass using the same shared graph path as `wt show`, instead of coupling that work to serial preview warming. Keep selected previews responsive, skip invisible warming in diagnostic mode, and poll active row workers at frame cadence so completion is not delayed by a coarse timer.
  
  Capture the spawning span and subscriber with `gix::trace::in_thread()` in the metadata worker so its spans remain in the caller's forest, including with a scoped subscriber. The trace-output regression covers worker parentage and late field values.
- <csr-id-c765b4c080db3aa843903175d8a0cefe078ab658/> support worktree picker diagnostics
  Permit --quit-on-finish on the target-less worktrunk picker forms and carry it into the shared history event loop. Wait for every worktree status and graph-metadata update before retaining the final diagnostic frame, making the mode useful for deterministic inspection and performance measurement.
- <csr-id-ca9b0bb55ffea2f1df065980fce13536292ab71a/> preserve detail before dropping metadata
  A single wide visible prefix, such as paired local and tracking refs, could push the shared title column far enough right to minimize every history row even when natural per-row spacing had ample room.
  
  Fall back to natural spacing before shortening titles or hiding metadata, and keep hidden boundary rows out of both aligned and natural width decisions.
- <csr-id-5450d5214157f06431e45fe23668a939e21413b1/> avoid redundant worktrunk metadata work
  The worktrunk table only needs ancestry for relation and diffstat calculations. Resolve and deduplicate every worktree head first, populate one shared graph without decorations, linked-worktree snapshots, or commit-row payloads, then reuse it for each row.
  
  Keep a broken-tag regression fixture so unused decoration loading cannot creep back in.
- <csr-id-5a7aa162d455ee491c8dbf365ab15f2f4caec9e1/> put worktrunk status below its list
  Render the contextual status and search row after the worktree table so it separates the picker from the embedded history.
- <csr-id-2560ab9d63c964ee69f1e0e45421d12f8bba0d01/> preserve the graph in compact history
  Adaptive compact rendering truncated every lane at its commit disc, hiding topology in merge-heavy histories.
  
  Keep the complete trimmed graph and place the shortened title directly after it.
- <csr-id-2626f4d0d0cb56ad5779d5d4fb590593278e0ff6/> align only visible history rows
  History alignment included rows covered by change panes and hidden boundary metadata, leaving large gaps in otherwise compact rows.
  
  Limit alignment inputs to the unobscured viewport and render visible hidden boundaries with their natural unaligned spacing.
- <csr-id-ca5e52a1f6f43e6bfc111965a63a84bc10ba8f34/> adapt history detail to available width
  History detail previously followed the changes-pane layout and retained trailing graph padding, wasting horizontal space and making rapid navigation flip layouts.\n\nMeasure the drawable history width against visible title widths instead. Shorten conventional prefixes first, then reduce aligned rows to graph and title when needed, while preserving the horizontally scrollable unaligned view.
- <csr-id-1389ede96edd620cd7d901c10117bf4816ad002f/> preserve compact history during key repeats
  Keep using the persisted stacked changes layout while repeat navigation suppresses the change panes. This prevents history rows from briefly expanding until key release and protects the behavior with a rendering regression test.
- <csr-id-ab155a4cd5b5137258ad5f67004d81d9e9c9b939/> compile edit handling on Rust 1.88
  Rust 1.88 rejects binding the whole edit effect around this or-pattern while also binding its object ID. Determine amend versus spill from the existing match scrutinee instead, preserving behavior at the crate’s declared MSRV.
- <csr-id-5c69b9f2a085e825cc679d75078058990ebd80f6/> make worktrunk previews incremental
  Reuse one append-only history graph across worktree previews so selecting another worktree only traverses ancestry that is not already cached. Derive ahead/behind and base diffstats from that shared graph instead of repeating independent walks.
  
  Keep picker input responsive while graph and lane work runs, activate only the latest selected preview, and leave the previous history visible but read-only until then. Preview mode avoids filesystem watchers and refreshes worktree-specific diff state on activation.
  
  Render ahead/addition counts in green and behind/removal counts in light red. Preserve graph and selection correctness across hidden-frontier changes, stale completions, invalidation, and failed refresh retries.
- <csr-id-c7301697c5c4fb47ced6d8fcec1cf12300af2e72/> show worktrunk selection before rebind
  Changing the highlighted worktree previously returned from the event loop immediately, so rebuilding the history hid the cursor move until repository loading finished. Queue the rebind until the urgent frame has painted the new selection, then restart the history against that worktree.
- <csr-id-8f3ccce3c984346693165695d5ddc3f6a2fc1d72/> prioritize the active review tree
  Resolve the nearest active review root for the current worktree HEAD and prefer that root and all of its descendants whenever topological ordering has a choice.
  
  Keep the existing order for unrelated ambiguous review roots and share the nearest-root rule with time travel.
- <csr-id-aa425204b32427c034daa3fbb9a93a571855239e/> preserve contrast on review highlights
  Use a uniform black foreground across the purple checked-out-review band so colored metadata remains legible. Keep the title margin and ordinary selection styling unchanged.
- <csr-id-fd514d628e4e8dc36c798333db7a3807dee4e3d3/> rebase reviewed sibling stacks
  An active review can add a sibling stack at the same editable base as the reviewed branch. Updating that base rendered its mutable reference once per sibling section, so the parser rejected the unchanged generated todo as a duplicate placement.
  
  Track external reference destinations while formatting and emit their reference line only for the first section. Cover the reported topology with a real active review and its symbolic return pin.
- <csr-id-8d3ff82fc6a37fef45e01eb0e196cb189231bd9e/> amend review worktree changes
  Let active review commits use the same index-first, worktree-fallback amend behavior as ordinary HEAD commits. This makes a freshly started review amendable without requiring the reviewed delta to be staged first, including from a focused unstaged path.
  
  Keep review identity, return ownership, pending-boundary handling, and index-only CLI behavior intact.
- <csr-id-c54d091936fd2d2c28596edfb755ef623358b847/> retain reviews when checkout is blocked
  Prepare the review reference, return pin, and synthetic commit before attempting to activate the review checkout. Dirty worktrees can now proceed when Git accepts them, while a blocked checkout leaves the prepared review intact and reports its full commit ID.
  
  Avoid forced rollback after checkout failures so local worktree changes cannot be discarded. Keep the finish-time cleanliness check and cover the partial-success path with a regression test.
- <csr-id-5c03ea849ec52351004c47a4f4bf04afe4689964/> choose ambiguous topology paths
  Make J/K traverse every displayed parent and child edge. When a node has multiple destinations, keep the cursor at the source and let h/l choose the numbered destination before Enter confirms it or Escape cancels.
  
  Use the same temporary choice interaction in the ref-tree, remove persistent child memory and lane emphasis, and discard choices whenever asynchronous lane computation replaces their indexed graph.
- <csr-id-c1c2cc2c7358a34e4873912d28443c2e32b1c17f/> centralize edit scope policy
  Pending checkout validation derived its boundary from commits cached or rendered in a HistoryGraph, while commands selected inconsistent graph loaders. This could reject edits because of hidden pending ancestry or skip checks for frozen rebase plans.
  
  Track the active edit scope explicitly, share visible-boundary calculation with the UI, validate plans against their declared scope, and model pending HEAD finalization as an explicit policy.
- <csr-id-bf7da8f2e4db9d706330435005d651bcca691549/> ignore pending ancestry outside the view
  Checkout-path validation followed raw first-parent ancestry beyond the hidden base, so historical tix-rebase-parent markers could block edits in an otherwise final visible stack.
  
  Limit pending validation to commits stored in the active history graph and give command-line HEAD edits the same inferred hidden base as the history view. Cover both reword and index-only amend against pending history below that boundary.
- <csr-id-f3f50a0c57ce2d2c6d532dc2b15e934d6c52d151/> allow amending active reviews
  Pending-rebase validation followed the parent of a checked-out review commit and mistook the review’s lazy base for a pending checkout path. Stop validation at the edited review boundary so staged changes can amend the active review while preserving ordinary pending-path protection.
  
  Add regression coverage for a review commit whose parent carries tix-rebase-parent, and document the boundary behavior.
- <csr-id-9d8fdc3aa1daed186f32515334df3f0f175f2b02/> allow pins on displayed hidden bases
  Ordinary pins at attached HEAD were filtered out together with the inactive HEAD return pin. When HEAD was displayed as an otherwise-empty hidden boundary, the missing decoration made the action menu call an existing pin "pin" instead of offering "unpin".
  
  Keep ordinary pins applicable at attached HEAD while continuing to exclude the special HEAD pin. The existing tip deduplication prevents any traversal change, and a regression covers the hidden-boundary decoration that drives the unpin action.
- <csr-id-78af79a034269a1d7b278c97d993eb7eaabd3f04/> preserve review return pins during rewrites
  Review departure pins were indistinguishable from ordinary user pins. When a rewrite moved one onto a later checkout destination, normal time travel could consume it before the review finished and force detached fallback selection.
  
  Give each review an explicitly owned pins/review/N return ref, keep generic travel and pin actions away from those refs, and consume the exact ref only when finishing or cancelling its review. Cover the squash-and-finish lifecycle and document the ownership contract.
- <csr-id-2e64a0d38680049ec866fb90225c95f3870adadd/> copy the displayed identifier
  The history copy action always emitted the selected commit's object ID, even while the view showed its change ID.
  
  Choose the clipboard effect from the effective ID display mode. Hidden and commit-ID modes retain object hashes, while change-ID mode writes the full reverse-hex change ID.
- <csr-id-bdaeed9dccf7fbdc422b1417fd7a7dbbb6969db5/> keep a base visible without stack commits
  History previously used the absence of view tips as a proxy for empty visible
  history. A newly created branch at, or behind, a hidden branch still has a view
  tip, so traversal and projection discarded every row and left no selection for
  creating the first stack commit or opening a rebase.
  
  Keep current view tips as hidden boundaries when exclusion removes all visible
  commits, while retaining the hidden-tip fallback for unborn HEAD. Treat a
  boundary with zero visible descendants as an editable empty stack, and carry
  refs from the old base into an empty rebase-update so saving the unchanged todo
  advances the branch.

### Changed (BREAKING)

- <csr-id-138686189a09a5f08260f3b6e37e8134983aac47/> select insert sources before targets
  Make copy-insert and move-insert follow one source-first interaction: choose the commit, invoke the action, then choose its destination. Copy-insert now accepts any visible single-parent commit, while move-insert remains limited to HEAD.
  
  Reuse the existing target-selection mask for navigation, cancellation, compressed history, and refresh invalidation. This removes the ambiguity that previously made a selected commit act as the target while an implicit HEAD acted as the source.

### New Features (BREAKING)

- <csr-id-ffd8cc94efd3d44379d38751d72e81e3f9bb708d/> auto-hide default-branch history at startup
  Interactive history already inferred local default branches from remote
  HEADs, but required `Shift+H` to hide their history after launch. Add `-X` /
  `--auto-hide` to `tix` and `gix tix` so the initial traversal applies those
  exclusions.
  
  Combine inferred exclusions with explicit `-x` revisions and retain the
  existing history toggle and revision diagnostics. Plain `tix` still opens
  with full history, and `-x` alone keeps its explicit-only scope. Reject the
  new history-view option alongside subcommands so it cannot be ignored.
  
  The public `gix_tix::Options` struct gains the default-false `auto_hide`
  field. Exhaustive initializers must supply it or use `..Options::default()`.
- <csr-id-7f2111b3b71084cbc333faac7be3bd0adb632a6e/> retain paused rebases across CLI and TUI sessions
  Accepted rebase and transplant conflicts previously kept their continuation
  in an exported todo or in TUI memory. Restarting Tix or changing interfaces
  lost the operation context, and the TUI could not identify a CLI-created
  pause. Save accepted pauses in worktree-local Git metadata using the existing
  todo and undo formats, retaining their required objects through Git GC.
  
  Add `tix rebase status [--porcelain]`, `continue`, and `stop`. Continuation
  consumes the staged index without launching an editor or staging files.
  Initial and later conflicts require explicit acceptance; refusal preserves
  the prior state. Plain `rebase todo` exports the saved plan, and matching
  edited-file application remains supported. Bare `--materialize-conflicts`
  now saves internally; exporting requires `=FILE` or `=-` for stdout. Optional
  filenames never consume a positional todo.
  
  Restore the TUI's persistent `REBASE PAUSED` notice on startup and refresh,
  including operation, remaining work, readiness, and blocked-state guidance.
  Enter continues, subsequent conflicts require acceptance, Escape stops at a
  saved pause, and quitting preserves it. Inspection and resolution amendments
  remain available while unrelated mutations are blocked.
  
  Check captured HEAD identity and reference expectations before continuing.
  Publish session transitions with checked history updates, serialize checkout
  and stop, and restore staged resolutions on failed publication. Completion
  or stop records one grouped undo entry without resurrecting session metadata
  on undo. Stop preserves partial commits, index, and worktree contents.
  Ordinary lazy replay, travel conflicts, and native Git rebases stay outside
  this continuation workflow.
- <csr-id-e66b916bc01b51b459f65a814b64445afec1c052/> expose operation history through `tix op`
  Undo and redo were available only in the terminal UI even though CLI edits
  already recorded the same worktree-local operation queue. Expose one-step
  undo and redo alongside a plain operation log, with bare `tix op` showing
  the log and marking the current position among applied and undone entries.
  
  Move `tix admin clear-undo` to `tix op clear` so all queue operations share
  one command family. Keep history data on stdout and recovery feedback on
  stderr. Reuse checked reference and worktree updates, and reject unresolved
  index conflicts before applying an undo or redo.

### Bug Fixes (BREAKING)

- <csr-id-d9bf9f7db1be6900300ff0f73867897d616c1639/> hand worktree switches back to the shell
  Picker selections opened another Tix session before the shell wrapper could
  apply its directory handoff. The terminal emulator therefore kept reporting
  the source directory while the selected worktree's history was open.
  
  Return picker selections through the same path handoff as explicit switch
  targets. The wrapper can change directory and run the shell's normal CWD
  hooks before the user opens Tix again. Without shell integration, print the
  selected path and exit.
  
  When Tix starts without `-x`, infer integration branches through the remote
  `HEAD` mappings already used by `tix show`. Start with full history and offer
  one reversible display control: `hide unrelated history` applies those
  exclusions, and `show related history` restores the full ancestry of the same
  view tips. Both directions use `Shift-H` or `v h`. Explicit filters apply
  immediately and are not broadened by inference.
  
  Remove the separate related-target picker, its pinning action, and its `v o`
  shortcut. Showing or hiding history now only changes the view, preserving
  existing pins and undo history. Ordinary explicit pinning remains available.
  
  Update `spec.md`, the README, and regression coverage for inferred, explicit,
  missing, and invalid filters and the single contextual history command. All
  608 Tix tests pass with `sha1,blocking-network-client`. Pseudo-terminal checks
  cover picker selection and cancellation, path output, the shell's CWD hook,
  both live toggle directions, existing pins, and unavailable inference.
- <csr-id-95427b9e54a3fdb543024bb1281ef4ae5b38a113/> embed action shortcuts in their verbs
  Several Actions labels repeated their shortcut before the verb, while others
  used letters absent from the verb. Make every action underline its key inside
  the verb, using the key's case in labels such as `New-empty`, `Split`, `Fetch`,
  `Push`, and `AutoMerge`. The command picker shares these labels and retains
  case-insensitive search.
  
  Rename `forget` to `delete` throughout the action, notices, undo descriptions,
  and editing module. Describe AutoMerge input removal as `exclude from
  AutoMerge` and `eXclude input` so its existing `x` and `X` keys are embedded.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 141 commits contributed to the release over the course of 13 calendar days.
- 13 days passed between releases.
- 120 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.0, gix-date v0.18.0, gix-actor v0.44.0, gix-trace v0.3.0, gix-validate v0.13.0, gix-path v0.14.0, gix-utils v0.5.0, gix-quote v0.10.0, gix-command v0.12.0, gix-hash v0.28.0, gix-hashtable v0.18.0, gix-parallel v0.50.0, gix-fs v0.24.0, gix-tempfile v26.0.0, gix-object v0.66.0, gix-glob v0.29.0, gix-attributes v0.37.0, gix-packetline v0.24.0, gix-filter v0.36.0, gix-chunk v0.10.0, gix-commitgraph v0.41.0, gix-revwalk v0.37.0, gix-traverse v0.63.0, gix-worktree-stream v0.38.0, gix-archive v0.38.0, gix-bitmap v0.6.0, gix-lock v26.0.0, gix-index v0.57.0, gix-config-value v0.21.0, gix-pathspec v0.22.0, gix-ignore v0.24.0, gix-worktree v0.58.0, gix-imara-diff v0.3.1, gix-diff v0.69.0, gix-blame v0.19.0, gix-ref v0.69.0, gix-sec v0.16.0, gix-config v0.62.0, gix-prompt v0.19.0, gix-url v0.40.0, gix-credentials v0.42.0, gix-discover v0.57.0, gix-dir v0.31.0, gix-mailmap v0.36.0, gix-revision v0.51.0, gix-merge v0.22.0, gix-negotiate v0.37.0, gix-note v0.3.0, gix-zlib v0.3.0, gix-pack v0.76.0, gix-odb v0.86.0, gix-refspec v0.47.0, gix-shallow v0.15.0, gix-transport v0.61.0, gix-protocol v0.67.0, gix-status v0.36.0, gix-submodule v0.36.0, gix-worktree-state v0.36.0, gix v0.89.0, gix-fsck v0.27.0, gitoxide-core v0.63.0, gix-tix v0.5.0, gitoxide v0.60.0, safety bump 62 crates ([`0115e90`](https://github.com/GitoxideLabs/gitoxide/commit/0115e902fd0334b8f370766993eb17babed3157f))
  - Prepare changelogs prior to release ([`794eeef`](https://github.com/GitoxideLabs/gitoxide/commit/794eeef835f8dde0fc8f4fd1d215f304d28d7f77))
  - Merge pull request #3032 from GitoxideLabs/sec-audit ([`1d7bac7`](https://github.com/GitoxideLabs/gitoxide/commit/1d7bac742f70b72ddda0c7294f4a97566b8db596))
  - Retain caller locations in standalone diagnostics ([`2ac7bd8`](https://github.com/GitoxideLabs/gitoxide/commit/2ac7bd84b572c1b7f32548792ebb2985c4dea58b))
  - Use `bstr` helpers for byte substring searches ([`21b210a`](https://github.com/GitoxideLabs/gitoxide/commit/21b210aab99b30c660d0de497bf2045aefa2fa09))
  - Quote terminal controls in history and rebase metadata ([`e7593a8`](https://github.com/GitoxideLabs/gitoxide/commit/e7593a8b51de4b49fb335b36f9e8d1b3b0af2664))
  - Reject checkout branch names that look like options ([`7a87bba`](https://github.com/GitoxideLabs/gitoxide/commit/7a87bba26a5879d4d1774c73f04e4e13bc23ee0f))
  - Validate undo changes before updating rebase references ([`185e304`](https://github.com/GitoxideLabs/gitoxide/commit/185e304751edf8fe08f4d9ff786bae578982dd85))
  - Merge pull request #2938 from GitoxideLabs/tix-improvements ([`ac6e89f`](https://github.com/GitoxideLabs/gitoxide/commit/ac6e89ffb1eb7ab1b50aaf710107256f6fcd977b))
  - Use the isolated Git program in reset metadata assertions ([`a03cfab`](https://github.com/GitoxideLabs/gitoxide/commit/a03cfaba44167088a6c52b7c673005ea849c967d))
  - Fix the Windows invalid-message regression test ([`d963061`](https://github.com/GitoxideLabs/gitoxide/commit/d9630616970c8e9094a79b68a0c2d9258e2e67b7))
  - Don't let `gix-tix` add tar files ([`7bd1337`](https://github.com/GitoxideLabs/gitoxide/commit/7bd1337ab8ad69056ff8896efbfb01d2b3a703b0))
  - Cover nested ignores in Tix filesystem status refreshes ([`d349cd3`](https://github.com/GitoxideLabs/gitoxide/commit/d349cd345f644a73a433b59cd764aa835a8b3a6a))
  - Toggle changes panes with `Shift-C` ([`d5966e5`](https://github.com/GitoxideLabs/gitoxide/commit/d5966e54a38af378806464d2ba9f633b29f55231))
  - Make initial commit messages configurable ([`796bf58`](https://github.com/GitoxideLabs/gitoxide/commit/796bf583ad97aee11a8ccc1858d5d76895fc6e17))
  - Keep travel descendants attached to rewritten commits ([`39277cc`](https://github.com/GitoxideLabs/gitoxide/commit/39277cc102f8430ce8e6706d64955bd3e6ca9a8b))
  - Keep Windows editors attached to the console ([`28a32b5`](https://github.com/GitoxideLabs/gitoxide/commit/28a32b5420a2c0594c35447958aa2fd206b285b8))
  - Include remote-tracking branches in the ref-tree ([`51c98e5`](https://github.com/GitoxideLabs/gitoxide/commit/51c98e51112b1a7ad7f2e765a229de5497659912))
  - Auto-hide default-branch history at startup ([`ffd8cc9`](https://github.com/GitoxideLabs/gitoxide/commit/ffd8cc94efd3d44379d38751d72e81e3f9bb708d))
  - Retain paused rebases across CLI and TUI sessions ([`7f2111b`](https://github.com/GitoxideLabs/gitoxide/commit/7f2111b3b71084cbc333faac7be3bd0adb632a6e))
  - Confine travel replay to its destination path ([`ee55cb2`](https://github.com/GitoxideLabs/gitoxide/commit/ee55cb2bcd0adbb814c4cfdbecdea91c746de54f))
  - Expose operation history through `tix op` ([`e66b916`](https://github.com/GitoxideLabs/gitoxide/commit/e66b916bc01b51b459f65a814b64445afec1c052))
  - Make finishing reviews undoable ([`cc9111f`](https://github.com/GitoxideLabs/gitoxide/commit/cc9111f89f68f8dbac78ef699c8188feae45c0c1))
  - Preserve commits below a finished review ([`f907ec1`](https://github.com/GitoxideLabs/gitoxide/commit/f907ec16aed66d6a72c6e857b9f210d4ef3fa4e9))
  - Collapse untracked directories in worktree changes ([`0ea5e28`](https://github.com/GitoxideLabs/gitoxide/commit/0ea5e28722a54c987d1160074bc4741005e76912))
  - Keep command palette input responsive ([`3932d1d`](https://github.com/GitoxideLabs/gitoxide/commit/3932d1d352f729848e9c554c6b5be7c547c86ba4))
  - Create commits below HEAD without changing worktree files ([`37dda84`](https://github.com/GitoxideLabs/gitoxide/commit/37dda8417135258022dbd35d4942ea718f5a241b))
  - Mark finished reviews as `refackiewed` ([`a357fe7`](https://github.com/GitoxideLabs/gitoxide/commit/a357fe77ef2a802abb0dde8d161d57a1587e2f14))
  - Recover when worktree removal interrupts the UI ([`5d89748`](https://github.com/GitoxideLabs/gitoxide/commit/5d89748b2e6c856ee2bbc7d4b0289bd2241c6318))
  - Show background progress in the message area ([`566ce68`](https://github.com/GitoxideLabs/gitoxide/commit/566ce68a19ffd04331dac62fa0f2ab9b87fc9289))
  - Simplify travel hints for clean worktrees ([`7151027`](https://github.com/GitoxideLabs/gitoxide/commit/71510276f0277dd8f2a9ea54548040d7a62d7e2f))
  - Browse commands while holding a prefix key ([`c2b031d`](https://github.com/GitoxideLabs/gitoxide/commit/c2b031dd57544642e2933e29acabef65dafca768))
  - Validate only the new commit parent ([`4d549fe`](https://github.com/GitoxideLabs/gitoxide/commit/4d549fe0d6416a0e779059ad9f5782013c837d79))
  - Preserve staged changes when rewording ([`3fbd948`](https://github.com/GitoxideLabs/gitoxide/commit/3fbd9486aab1f162b9299f9c5d9332249dd75b5d))
  - Isolate Tix tests from the invoking worktree and environment ([`4b5ca4e`](https://github.com/GitoxideLabs/gitoxide/commit/4b5ca4e0222443b8e8b059bcca05d429fbc0be41))
  - Refuse to push unfinished visible history ([`a10fe50`](https://github.com/GitoxideLabs/gitoxide/commit/a10fe50e505ba5af9281770f82306217d063709a))
  - Accept explicit messages for enrichment notes ([`20fdcd6`](https://github.com/GitoxideLabs/gitoxide/commit/20fdcd6efcc440b1fce075935e7a57511fc4ef30))
  - Transplant merge trees and freeze copied AutoMerges ([`4106b3b`](https://github.com/GitoxideLabs/gitoxide/commit/4106b3bbdb2574732d1c62a33c2deae034a446c1))
  - Preserve ordinary merges during rebase ([`91b9f2a`](https://github.com/GitoxideLabs/gitoxide/commit/91b9f2abff94084274a9729c60c35be4855b2c34))
  - Always copy the commit hash before its change ID ([`49697d8`](https://github.com/GitoxideLabs/gitoxide/commit/49697d83c363d4b03dac3b1fbc926be5022d1937))
  - Add optional auto-stashing to time travel ([`98e4659`](https://github.com/GitoxideLabs/gitoxide/commit/98e465916f66ebdeb9e1279d8b59cc7eedd51d86))
  - Transplant selected commit trees ([`db6a066`](https://github.com/GitoxideLabs/gitoxide/commit/db6a066cb06a9ba869e3dab5a852c739c26932d9))
  - Pin detached worktrees from the ref-tree ([`f6b56c6`](https://github.com/GitoxideLabs/gitoxide/commit/f6b56c6277d0196a76e82285d9c8839b51b0fabf))
  - Track detached offspring from unpinned sources ([`80041fc`](https://github.com/GitoxideLabs/gitoxide/commit/80041fce0fb02df28b1878aa3d0915c84cf389d7))
  - Explain and group AutoMerge input symbols ([`b987b5f`](https://github.com/GitoxideLabs/gitoxide/commit/b987b5f36bbce3e17ed62eb48fbb4e31913f431b))
  - Delete AutoMerge commits without moving an unrelated HEAD ([`8fb9982`](https://github.com/GitoxideLabs/gitoxide/commit/8fb9982a4d30ab96ce1e62df20895240f1801856))
  - Highlight autosquash markers in history ([`f1fcbb7`](https://github.com/GitoxideLabs/gitoxide/commit/f1fcbb776bfd815f4d9e3d1d4d6918c0ee3e974e))
  - Autosquash marked commits during explicit rebases ([`47bb8a3`](https://github.com/GitoxideLabs/gitoxide/commit/47bb8a3de115ca56828d15f704c596ae30d0584c))
  - Track refackiewed patches with stable patch IDs ([`f28ab60`](https://github.com/GitoxideLabs/gitoxide/commit/f28ab60b98eec93e1babb98782b6d8a4106fc7cd))
  - Keep metadata-only descendants fully replayed ([`fcdf152`](https://github.com/GitoxideLabs/gitoxide/commit/fcdf1522bbee6b6e58aa7e0fb0bdd4a4801efa7a))
  - Retain stashes when restoration fails ([`c978736`](https://github.com/GitoxideLabs/gitoxide/commit/c9787369225dc8985e58d2617bf83b5bf88898be))
  - Leave the date separator uncolored ([`8b9287a`](https://github.com/GitoxideLabs/gitoxide/commit/8b9287aad622fa31a3d17ce6ecf99b5a0d436b39))
  - Hand worktree switches back to the shell ([`d9bf9f7`](https://github.com/GitoxideLabs/gitoxide/commit/d9bf9f7db1be6900300ff0f73867897d616c1639))
  - Keep the command-menu hint in keyboard help ([`276673f`](https://github.com/GitoxideLabs/gitoxide/commit/276673f2e51d9ff0027703d04dff629a5edf2b9f))
  - Toggle hidden history directly with `Shift-H` ([`4a7437b`](https://github.com/GitoxideLabs/gitoxide/commit/4a7437b093b4b53db418407b71cf5c503748ec93))
  - Create detached worktrees with source pins ([`4e3d5fe`](https://github.com/GitoxideLabs/gitoxide/commit/4e3d5fe97e6214b9bfefb07a3c96da502381a510))
  - Embed action shortcuts in their verbs ([`95427b9`](https://github.com/GitoxideLabs/gitoxide/commit/95427b9e54a3fdb543024bb1281ef4ae5b38a113))
  - Discard selected worktree changes ([`b2ef61a`](https://github.com/GitoxideLabs/gitoxide/commit/b2ef61af8ff44d212931b29810d65bcd95c85c12))
  - Track unnamed AutoMerge inputs by change ID ([`dd9ef94`](https://github.com/GitoxideLabs/gitoxide/commit/dd9ef94492d6fcd5e915a249c1a7a9507c501419))
  - Derive grouped shortcuts from the command catalog ([`986e4ff`](https://github.com/GitoxideLabs/gitoxide/commit/986e4ffc2724b3386e06a49495c0f19c690bca47))
  - Use snapshots for AutoMerge inputs ([`39162dd`](https://github.com/GitoxideLabs/gitoxide/commit/39162dd09c79aa03f046a2811cd0299a1ae2385f))
  - Complete rewrites and checkout within one operation ([`1595e7d`](https://github.com/GitoxideLabs/gitoxide/commit/1595e7da0e9cb3d9b8ae640ee4bedb9e5c45a4fc))
  - Distinguish unloaded graph frontiers from root commits ([`ffa07d8`](https://github.com/GitoxideLabs/gitoxide/commit/ffa07d8e7d323d61c06133ccbcc4cfd98d023316))
  - Share commit replay and finalization across rewrite paths ([`b6ccaaa`](https://github.com/GitoxideLabs/gitoxide/commit/b6ccaaa433d2e12df72bb91803f37576188a1436))
  - Make planned reference destinations explicit ([`26bc38b`](https://github.com/GitoxideLabs/gitoxide/commit/26bc38ba9c8148e83728319cdcfa653431679959))
  - Add automatic merges of named tips ([`5dadfe1`](https://github.com/GitoxideLabs/gitoxide/commit/5dadfe1ec2db1cfaaa6da730511d22d8c5f78b6a))
  - Pin related history from the view menu ([`3b1e725`](https://github.com/GitoxideLabs/gitoxide/commit/3b1e725284e3db802384541cd612af07fae5166d))
  - Keep pinned hidden tips visible ([`496b0ca`](https://github.com/GitoxideLabs/gitoxide/commit/496b0cac8d1a24ed6679775bb8f785ec60144089))
  - Use one branch color in history ([`855622b`](https://github.com/GitoxideLabs/gitoxide/commit/855622bb4b34475b6622bccd5854e0226153e65e))
  - Show diff statistics in reword editors ([`63ff45a`](https://github.com/GitoxideLabs/gitoxide/commit/63ff45ae57fcd253d9b97d16184d56d8bb11d914))
  - Allow pushing without the actions prefix ([`2dd4d83`](https://github.com/GitoxideLabs/gitoxide/commit/2dd4d83358f73ee4f23f114d282ddc9318313df7))
  - Confirm undo and redo with a second key press ([`adb4753`](https://github.com/GitoxideLabs/gitoxide/commit/adb47530963f22eda962cc522e239cca2002012f))
  - Preserve history columns when overlays close ([`25e30cf`](https://github.com/GitoxideLabs/gitoxide/commit/25e30cf6a9e5720c139ee79fb67d8be4b1c0e949))
  - Compact conventional prefixes in history ([`122185f`](https://github.com/GitoxideLabs/gitoxide/commit/122185f45330a39ebd2eaccc7080130f39777922))
  - Preserve pending ancestry when rewording ([`8137c9c`](https://github.com/GitoxideLabs/gitoxide/commit/8137c9ca506397d6b767291d09a439fc57dded3e))
  - Highlight the configured author ([`5924d82`](https://github.com/GitoxideLabs/gitoxide/commit/5924d82de7e3e44dc0134db54b16c9d6bab4d903))
  - Clarify `--no-alt-screen` as a debugging option ([`5d529ed`](https://github.com/GitoxideLabs/gitoxide/commit/5d529ed8b925e8fdfd9171ebd03d626af685d2bf))
  - Make agent trailer suggestions configurable ([`b0b2b10`](https://github.com/GitoxideLabs/gitoxide/commit/b0b2b108cb26278593a938a0fa0d913b9e244c8e))
  - Keep enrichment notes visible on selected `HEAD` commits ([`c022346`](https://github.com/GitoxideLabs/gitoxide/commit/c022346e93d833689e5de0cdd72707304da99e51))
  - Preserve hidden refs after worktree switch ([`2c7a4ff`](https://github.com/GitoxideLabs/gitoxide/commit/2c7a4ffe961c0b5139de08db2529b00440ea3811))
  - Let `tix amend` finish conflict resolution ([`b3af30d`](https://github.com/GitoxideLabs/gitoxide/commit/b3af30d3c15dd7ac1a804d66e4ec14517aa97b7c))
  - Keep push status out of the footer ([`8d36378`](https://github.com/GitoxideLabs/gitoxide/commit/8d363784e94aebe096a0835ef51512215aa31339))
  - Offer the configured author while rewording ([`aac7121`](https://github.com/GitoxideLabs/gitoxide/commit/aac712154a3582c8538c3fd1b416ffa9abf1c74c))
  - Keep top-level shortcut prefixes global ([`0bd498f`](https://github.com/GitoxideLabs/gitoxide/commit/0bd498f4b610295063c40933b2577fffe1d2e182))
  - Load resized history rows before drawing ([`173d9cc`](https://github.com/GitoxideLabs/gitoxide/commit/173d9ccefdeb84a324dcfbda5f06514bd9b2f4ad))
  - Paste unique change IDs ([`ee8a5e1`](https://github.com/GitoxideLabs/gitoxide/commit/ee8a5e17aea74116ccbdd41f3286f108dc9763fa))
  - Keep conflict cancellation in the TUI ([`f525e43`](https://github.com/GitoxideLabs/gitoxide/commit/f525e433e38d43e8f6bca4e3875f8e583f4623da))
  - Allow insertion at hidden boundaries ([`ffa8977`](https://github.com/GitoxideLabs/gitoxide/commit/ffa8977d6f124f5177f36998f937a9c6299b26f3))
  - Finalize path-scoped spills ([`ab3e601`](https://github.com/GitoxideLabs/gitoxide/commit/ab3e601e0208a03e960e90e95c26ba53cad6d525))
  - Ignore non-checkout symbolic pins ([`c8e27b6`](https://github.com/GitoxideLabs/gitoxide/commit/c8e27b6733d8c5b67b7a973d159fec87ee939f44))
  - Show HEAD in plain history ([`6541984`](https://github.com/GitoxideLabs/gitoxide/commit/6541984fcab45cc45cb420c45226bd498f8f9dca))
  - Expose HTTP client features ([`8341aa0`](https://github.com/GitoxideLabs/gitoxide/commit/8341aa06ede3ec7621a5e3d1d4c4d8d2c8c34592))
  - Replay diagnostics through worktree picker ([`b04e3cf`](https://github.com/GitoxideLabs/gitoxide/commit/b04e3cf35be9edeb6680660a4ceca723b9cda563))
  - Batch worktree picker metadata ([`cf4b42d`](https://github.com/GitoxideLabs/gitoxide/commit/cf4b42de007905ee700d492ef57a49a0e0eb4a6c))
  - Support worktree picker diagnostics ([`c765b4c`](https://github.com/GitoxideLabs/gitoxide/commit/c765b4c080db3aa843903175d8a0cefe078ab658))
  - Preserve detail before dropping metadata ([`ca9b0bb`](https://github.com/GitoxideLabs/gitoxide/commit/ca9b0bb55ffea2f1df065980fce13536292ab71a))
  - Avoid redundant worktrunk metadata work ([`5450d52`](https://github.com/GitoxideLabs/gitoxide/commit/5450d5214157f06431e45fe23668a939e21413b1))
  - Put worktrunk status below its list ([`5a7aa16`](https://github.com/GitoxideLabs/gitoxide/commit/5a7aa162d455ee491c8dbf365ab15f2f4caec9e1))
  - Navigate worktrunk search with ctrl-p and ctrl-n ([`166606a`](https://github.com/GitoxideLabs/gitoxide/commit/166606a5e772397ac599f8793c7277df5bcfbb6e))
  - Preserve the graph in compact history ([`2560ab9`](https://github.com/GitoxideLabs/gitoxide/commit/2560ab9d63c964ee69f1e0e45421d12f8bba0d01))
  - Align only visible history rows ([`2626f4d`](https://github.com/GitoxideLabs/gitoxide/commit/2626f4d0d0cb56ad5779d5d4fb590593278e0ff6))
  - Adapt history detail to available width ([`ca5e52a`](https://github.com/GitoxideLabs/gitoxide/commit/ca5e52a1f6f43e6bfc111965a63a84bc10ba8f34))
  - Retry rejected pushes with force-with-lease ([`6f82c8d`](https://github.com/GitoxideLabs/gitoxide/commit/6f82c8d2845860db5a35935049b51beeb8a2ea8d))
  - Fixup! feat(gix-tix): add repeatable trace output ([`6c3f258`](https://github.com/GitoxideLabs/gitoxide/commit/6c3f2589854b2a9f61ea9bb06f42b37248dad9c4))
  - Add repeatable trace output ([`85d2539`](https://github.com/GitoxideLabs/gitoxide/commit/85d2539b0a542ae65c8859d56d4656909332bb12))
  - Preserve compact history during key repeats ([`1389ede`](https://github.com/GitoxideLabs/gitoxide/commit/1389ede96edd620cd7d901c10117bf4816ad002f))
  - Show worktree table non-interactively ([`613416d`](https://github.com/GitoxideLabs/gitoxide/commit/613416d3541132fc589665429681f9cae11d7fa1))
  - Remove worktrees from CLI and switcher ([`4369eb7`](https://github.com/GitoxideLabs/gitoxide/commit/4369eb7d291ec94c3adad5a4ab78ff561ee15238))
  - Compile edit handling on Rust 1.88 ([`ab155a4`](https://github.com/GitoxideLabs/gitoxide/commit/ab155a4cd5b5137258ad5f67004d81d9e9c9b939))
  - Make worktrunk previews incremental ([`5c69b9f`](https://github.com/GitoxideLabs/gitoxide/commit/5c69b9f2a085e825cc679d75078058990ebd80f6))
  - Create branches while switching worktrunks ([`e1650c0`](https://github.com/GitoxideLabs/gitoxide/commit/e1650c07ed3a64db2f9abbd6240d2b97b77385ec))
  - Filter worktrunks by name ([`6fbeec7`](https://github.com/GitoxideLabs/gitoxide/commit/6fbeec7e4aad7918e94044e7dd6e7516a65538ba))
  - Present worktrunks as a compact table ([`204e2c2`](https://github.com/GitoxideLabs/gitoxide/commit/204e2c28f7b9065481664aa5c6f00504611899d9))
  - Show worktrunk selection before rebind ([`c730169`](https://github.com/GitoxideLabs/gitoxide/commit/c7301697c5c4fb47ced6d8fcec1cf12300af2e72))
  - Compact history beside stacked changes ([`83abf98`](https://github.com/GitoxideLabs/gitoxide/commit/83abf98207bf71c61238754f424ab73fc736fcfe))
  - Add a worktree switcher ([`358832d`](https://github.com/GitoxideLabs/gitoxide/commit/358832da84112e4dc21bdc08bb830b71b6bf4f1f))
  - Document review ownership for out-of-scope changes ([`b57b590`](https://github.com/GitoxideLabs/gitoxide/commit/b57b590733ca21e9db27492a4600d747620d6bab))
  - Prioritize the active review tree ([`8f3ccce`](https://github.com/GitoxideLabs/gitoxide/commit/8f3ccce3c984346693165695d5ddc3f6a2fc1d72))
  - Fetch a configured remote with progress ([`4dab28e`](https://github.com/GitoxideLabs/gitoxide/commit/4dab28e5b113c0bfc3a5a2c10d6bc95f072b7b0c))
  - Push the tix/HEAD branch in the background ([`e1fa0c2`](https://github.com/GitoxideLabs/gitoxide/commit/e1fa0c27ad622818e617f3f6f32860a301550d79))
  - Add commit command aliases ([`c742cb3`](https://github.com/GitoxideLabs/gitoxide/commit/c742cb383d4280f520e518f78b8c8622095928d7))
  - Preserve contrast on review highlights ([`aa42520`](https://github.com/GitoxideLabs/gitoxide/commit/aa425204b32427c034daa3fbb9a93a571855239e))
  - Highlight checked-out reviews ([`38893d3`](https://github.com/GitoxideLabs/gitoxide/commit/38893d304e209ef11db07e2b00743b58a997b723))
  - Render review commits as graph diamonds ([`68dfb05`](https://github.com/GitoxideLabs/gitoxide/commit/68dfb05413d0eb1f421e5173f3733989f06657b2))
  - Select insert sources before targets ([`1386861`](https://github.com/GitoxideLabs/gitoxide/commit/138686189a09a5f08260f3b6e37e8134983aac47))
  - Rebase reviewed sibling stacks ([`fd514d6`](https://github.com/GitoxideLabs/gitoxide/commit/fd514d628e4e8dc36c798333db7a3807dee4e3d3))
  - Copy-insert active reviews ([`72cafd9`](https://github.com/GitoxideLabs/gitoxide/commit/72cafd90e5dcbe2d2749d9ff46dfde4b9e1412d9))
  - Amend review worktree changes ([`8d3ff82`](https://github.com/GitoxideLabs/gitoxide/commit/8d3ff82fc6a37fef45e01eb0e196cb189231bd9e))
  - Retain reviews when checkout is blocked ([`c54d091`](https://github.com/GitoxideLabs/gitoxide/commit/c54d091936fd2d2c28596edfb755ef623358b847))
  - Choose ambiguous topology paths ([`5c03ea8`](https://github.com/GitoxideLabs/gitoxide/commit/5c03ea849ec52351004c47a4f4bf04afe4689964))
  - Centralize edit scope policy ([`c1c2cc2`](https://github.com/GitoxideLabs/gitoxide/commit/c1c2cc2c7358a34e4873912d28443c2e32b1c17f))
  - Ignore pending ancestry outside the view ([`bf7da8f`](https://github.com/GitoxideLabs/gitoxide/commit/bf7da8f2e4db9d706330435005d651bcca691549))
  - Allow amending active reviews ([`f3f50a0`](https://github.com/GitoxideLabs/gitoxide/commit/f3f50a0c57ce2d2c6d532dc2b15e934d6c52d151))
  - Allow pins on displayed hidden bases ([`9d8fdc3`](https://github.com/GitoxideLabs/gitoxide/commit/9d8fdc3aa1daed186f32515334df3f0f175f2b02))
  - Add view selection by entry number ([`2d9dd49`](https://github.com/GitoxideLabs/gitoxide/commit/2d9dd49f3bc991b0fbf2f766feedcb53fd7acd17))
  - Preserve review return pins during rewrites ([`78af79a`](https://github.com/GitoxideLabs/gitoxide/commit/78af79a034269a1d7b278c97d993eb7eaabd3f04))
  - Copy the displayed identifier ([`2e64a0d`](https://github.com/GitoxideLabs/gitoxide/commit/2e64a0d38680049ec866fb90225c95f3870adadd))
  - Keep a base visible without stack commits ([`bdaeed9`](https://github.com/GitoxideLabs/gitoxide/commit/bdaeed9dccf7fbdc422b1417fd7a7dbbb6969db5))
  - Merge pull request #3033 from GitoxideLabs/gix-cli-progress-cleanup ([`80f4b03`](https://github.com/GitoxideLabs/gitoxide/commit/80f4b03257da9a664468e7b75247023187565a34))
  - Merge pull request #3022 from GitoxideLabs/release-testtools ([`f819565`](https://github.com/GitoxideLabs/gitoxide/commit/f819565c2c4c56619c4888acef6cf3b8144cbccb))
  - Merge pull request #3020 from GitoxideLabs/report-september ([`5fb3dcf`](https://github.com/GitoxideLabs/gitoxide/commit/5fb3dcf6a86ac0c403776c8820bf5d23f187f7e1))

</details>

## 0.4.0 (2026-09-25)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 10 commits contributed to the release over the course of 31 calendar days.
- 32 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.4.0, gix-date v0.17.0, gix-actor v0.43.0, gix-trace v0.2.0, gix-validate v0.12.0, gix-path v0.13.0, gix-utils v0.4.0, gix-quote v0.9.0, gix-command v0.11.0, gix-features v0.50.0, gix-hash v0.27.0, gix-hashtable v0.17.0, gix-fs v0.23.0, gix-tempfile v25.0.0, gix-object v0.65.0, gix-glob v0.28.0, gix-attributes v0.36.0, gix-packetline v0.23.0, gix-filter v0.35.0, gix-chunk v0.9.0, gix-commitgraph v0.40.0, gix-revwalk v0.36.0, gix-traverse v0.62.0, gix-worktree-stream v0.37.0, gix-archive v0.37.0, gix-bitmap v0.5.0, gix-lock v25.0.0, gix-index v0.56.0, gix-config-value v0.20.0, gix-pathspec v0.21.0, gix-ignore v0.23.0, gix-worktree v0.57.0, gix-imara-diff v0.3.0, gix-diff v0.68.0, gix-blame v0.18.0, gix-ref v0.68.0, gix-sec v0.15.0, gix-config v0.61.0, gix-prompt v0.18.0, gix-url v0.39.0, gix-credentials v0.41.0, gix-discover v0.56.0, gix-dir v0.30.0, gix-mailmap v0.35.0, gix-revision v0.50.0, gix-merge v0.21.0, gix-negotiate v0.36.0, gix-note v0.2.0, gix-zlib v0.2.0, gix-pack v0.75.0, gix-odb v0.85.0, gix-macros v0.2.0, gix-refspec v0.46.0, gix-shallow v0.14.0, gix-transport v0.60.0, gix-protocol v0.66.0, gix-status v0.35.0, gix-submodule v0.35.0, gix-worktree-state v0.35.0, gix v0.88.0, gix-fsck v0.26.0, gitoxide-core v0.62.0, gix-tix v0.4.0, gitoxide v0.59.0, safety bump 60 crates ([`37860b3`](https://github.com/GitoxideLabs/gitoxide/commit/37860b34db26096c8187ef55bdf4b76705142733))
  - Merge pull request #2847 from GitoxideLabs/gix-error-completion ([`6356013`](https://github.com/GitoxideLabs/gitoxide/commit/6356013bca0987c6c97ad7ba9d5347271979b51e))
  - Merge pull request #2989 from GitoxideLabs/error-conversion-review ([`4b9ff51`](https://github.com/GitoxideLabs/gitoxide/commit/4b9ff511a49f7963e97a669ca82c6f6e833d8ea2))
  - Merge pull request #2971 from GitoxideLabs/diff-nullid-fix ([`d7551f1`](https://github.com/GitoxideLabs/gitoxide/commit/d7551f1593ad1e5897ab637a930f0d185310238b))
  - Merge pull request #2963 from GitoxideLabs/gix-notes-perf ([`4a870be`](https://github.com/GitoxideLabs/gitoxide/commit/4a870be7db38a3fde68db3774fa7d7f2000c3d68))
  - Merge pull request #2949 from GitoxideLabs/error-conversion-review ([`a095334`](https://github.com/GitoxideLabs/gitoxide/commit/a0953348e4d27f59222c1782119d2539a778cd4d))
  - Merge pull request #2944 from GitoxideLabs/error-conversion-review ([`e3a6fa1`](https://github.com/GitoxideLabs/gitoxide/commit/e3a6fa1516481ec69ab00cddcca081ecdc52b4ca))
  - Only `gix-tix` should auto-commit, with intermediate WIP commits ([`a6ca49f`](https://github.com/GitoxideLabs/gitoxide/commit/a6ca49fba89d37ba97481e7b5cf3325dc7eedb98))
  - Merge pull request #2942 from GitoxideLabs/error-conversion-review ([`a1d5a55`](https://github.com/GitoxideLabs/gitoxide/commit/a1d5a5520d597bdc33c1cf84c1d061b5bc1e382e))
  - Merge pull request #2940 from GitoxideLabs/vendor-bisync ([`dda600d`](https://github.com/GitoxideLabs/gitoxide/commit/dda600d7ee29a6bda4cf1047d0d1782e76b16f98))

</details>

## 0.3.0 (2026-08-24)

### Changed

- <csr-id-58fb29b52f187e6e7075b34ae3394f02c3dc0546/> remove WIP author choices from commit editors
  Todo and Message enrichment headers supersede the commented provisional-author choice. Remove the option from the shared document writer and parser so new, fork, and split editors expose only their configured author, and update the specification and regression coverage accordingly.
- <csr-id-30b4948e06722b96d87d8149dbf7402ce43b9566/> show raw display metadata in tix todos
  Todo metadata is informational, but Markdown escaping made subjects and anchor labels harder to compare with the history view and added noise to otherwise editable lines.
  
  Emit commit metadata, continuation and squash titles, and annotated fork labels verbatim. Command parsing still stops at the command span, so raw Markdown punctuation remains display-only.
- <csr-id-24996c6525a4374dcb0d1520cdf61e15ba0238f6/> widen the default tix commit panel
  Reserve eighty content columns for commit messages on sufficiently wide terminals, in addition to the panel border and horizontal margins. This prevents conventionally wrapped commit text from orphaning its final word.
- <csr-id-342e18218965bab400575763182e2350d56a01b1/> brighten red UI elements and omit zero diff counts
  Use the terminal bright-red color for deletions, unstaged changes, failed signatures, errors, behind counts, and graph rails so red remains legible against dark backgrounds.
  
  Render insertion and removal counts only when non-zero in history selection information, changes summaries, and selected changed paths. Keep clean worktree blocks visible by their title.

### New Features

- <csr-id-b72684362014c96b0b6f57a94a1436de1476736e/> peel commits from collapsed history
  Topological navigation previously treated compressed summaries as indivisible nodes. Peel one boundary commit per Shift-j/k step so movement toward a summary exposes and selects the connected commit, while movement from a selected summary progressively opens it without selecting the peeled commit. Preserve target-picker eligibility and document the behavior.
- <csr-id-480fb0adf6241af320b2060eac11280f77fffddd/> spill individual paths from the CLI
  Accept zero or more literal paths on tix spill, preserving whole-commit behavior when none are given. Resolve and validate all paths against the first-parent tree diff before applying them through one atomic history edit and undo entry.
- <csr-id-560d81fe2a1e6d05484606bef5e4a8243ead538a/> add a fuzzy command menu
  Add a reusable text-input picker opened with p and populate it from the same contextual command catalog as the existing shortcut popups. Filter commands by ordered subsequence across labels and displayed prefix-group names, support prefix-key-and-space group scopes with fuzzy suffixes, interleave groups on the initial page, and recall only the exact previously submitted command while it remains available.
  
  Keep paste input inside the picker, clamp selection to rendered rows, and prevent closing-key repeats or asynchronous ref-tree entry from leaking stale modal state. Move comparison-parent cycling to Shift-P and retain p as the ref-tree pin shortcut.
  
  Render shortcut-prefix popouts by spilling complete items across as many rows as fit while preserving their logical sections and protected pane and notice layout. Split the information help into action and keyboard sections, advertise the command menu there, and omit mouse-input documentation.
- <csr-id-42c89992cf7313f910ef275eeff0909e81f44b20/> copy-insert pasted commits
- <csr-id-b7abf00018181166d603685d9a59d0c711c535bc/> show progress during stack edits
  Stack edits below HEAD now eagerly replay the checked-out path, so operations such as rewording can spend noticeable time cherry-picking and signing descendants.
  
  Run every interactive stack rewrite through the existing delayed rebase-progress modal, and extend ordinary edit rebases to report commit, cherry-pick, and signature progress.
- <csr-id-0a0cef8d1e807452d0a3adf8d95d8fa47844816a/> add no-alt-screen diagnostics
  Render the interactive UI in a full-height inline viewport when requested so its frame and panic output remain visible. Restore terminal input modes, cursor state, and raw mode on normal, error, and panic paths.
- <csr-id-502423b1542440793da481bd0645f74dc219977a/> add momentary topological navigation
  Use Shift-modified directions for first-parent traversal and remembered branch choices in history and ref-tree views. Keep mouse and page input viewport-only by default, with Shift moving the cursor, and show fork choices without persistent motion modes.
  
  Always invert selected ref-tree node markers.
- <csr-id-2b338883a2daf48cf391db10abc6bfee847e0041/> restore paged time-travel animation
  Animate completed pending rebases through fixed history viewports, jumping by a full page when the selection reaches the top.
  
  Temporarily expand compressed history, keep cached panes tied to the animation origin, and preserve completed mutations if frame rendering fails.
- <csr-id-b6096cf525412640b0d54272be2dfb4e464f3e9c/> replay diagnostic navigation inputs
  Accept an optional keyboard-input string on --quit-on-finish and replay read-only actions after completed lanes have established the final layout. Keep the retained frame diagnostic safe by ignoring repository-changing, external-program, copy, and quit actions.
- <csr-id-f50bba83ace8dcc1c84c1168751d85ce626cdfad/> add copy-insert command
- <csr-id-9ad195fa7166c607395c0bc23d3cb17d363291c7/> add tix admin clear-undo
  Expose the existing atomic undo-reference cleanup for recovery when the worktree-local queue should be discarded without replaying it.
  
  Delete only this worktree’s tip and cursor refs. Repeated calls are no-ops; recorded refs and other worktrees remain untouched.
- <csr-id-0579a7b0337cbbb128682e72e841433c73598e2a/> add ref-backed undo and redo
  Store per-worktree operation history as config-serialized commits, restore refs and affected worktrees with checked transactions, and expose undo/redo through the TUI.
  
  Show the current queue position as two-tone progress in the transient message line, while keeping internal queue refs out of history and revision selection.
- <csr-id-abb9ce7180664c1d77792c2f426fadea685b6c1f/> make compressed Tix history interactive
  Retain graph endpoints, junctions, and hidden boundaries as selectable commits. Let synthetic linear segments participate in navigation and expand in place while preserving modal target eligibility and refresh state.
- <csr-id-ec71813dfeb5fad1f965e51e1cdb8b3adb60f8a9/> add a compressed Tix history view
  Collapse non-tip history segments into nonselectable ring rows while preserving visible tips, selection, and graph topology.
  
  Keep rewrite and conflict selection workflows on the full history.
- <csr-id-8636739abeff3ff1ecd29936e3756d46bc443859/> add relative tix travel destinations
  Add first, parent, child, and tip destinations resolved within HEAD's visible default-view component. Report ambiguous endpoints with directly usable commit and change IDs while preserving the existing travel pipeline.
- <csr-id-8a900927885081fb504550bc957c18abe0ca107e/> highlight foreign worktree heads in tix
  Shade titles at attached and detached foreign worktree HEADs while keeping the current HEAD and selection more prominent. Preserve both attached-checkout and remembered-branch decorations when they share a branch.
- <csr-id-acc25697211ff829cc71f6a4a47e868b08d6a2a9/> show dirty HEAD with 🫟
  Replace the ASCII dirty-worktree marker with the requested two-column glyph while preserving the existing status gutter, selection styling, and conflict-marker precedence.
  
  Update the rendering regression and behavioral specification so deletion statistics continue to use D independently.
- <csr-id-f7b4ae0f1f3ae37a91080da2602fd2ed72f37757/> add copy-insert to tix
  Add copy-insert beside the renamed move-insert and stack-insert actions, using a dedicated copied plan step so the destination receives HEAD’s change without consuming the source occurrence or its resources.
  
  Select the new copy as detached HEAD, retain source refs and notes, carry copy conflicts through the existing continuation flow, reject review-source duplication, and expose the actions as a c, a m, and a t.
- <csr-id-b05b54762c7e4fdb5ce14be9690ef68bb1d98578/> add cherry-move-stack to tix
  Move rebase commands into the actions prefix and allow a selected linear HEAD ancestry to move as one stack while preserving refs, checkout state, and cycle safety.\n\nAdapt the rebased signing API and fixture snapshots needed by the feature tests.
- <csr-id-3f3d5c30058a00d534f105a3990e87e7a8dda41c/> show prefix actions in floating menus
  Keep prefix labels compact in the footer and render active choices in a connected one-line overlay above it. Clamp the overlay to the terminal, draw it above other content, and preserve the existing interaction behavior.
- <csr-id-7fc36ab141b848a26941915300601d9ff321f8b5/> add enrich subcommands
  Expose commit todo, Tix note, Git note, and tree checks-pass enrichments through nested CLI commands. Targets default to HEAD, accept change IDs, and boolean commands support idempotent --clear updates.
- <csr-id-b32ffbc8512e349945b07c41493166d84ee94b49/> add checks-pass tree enrichments
  Store checks-pass metadata as worktree-local Git notes keyed by tree ID. Show the marker in the TUI and plain status output, and expose it through the enrich shortcut group.
- <csr-id-628481ac7af57d45bfd50d4f3525669ce18c9b33/> add status as an alias of tix show
  The non-interactive history projection is useful as a repository status view, but was only discoverable under the show command. Advertise status as a visible Clap alias and route it through the exact same parser and implementation.
- <csr-id-0ce4d8ed4129486b411d58895def3cf7adaed8ab/> round history graph connections
  The regular history graph used square box-drawing corners while the ref-tree rounded the same lane transitions afterward. Render the four unambiguous turns as rounded corners in the shared lane primitive so TUI history, tix show, and the ref-tree remain visually consistent.
  
  Merge tees and crossings stay orthogonal because they represent three- or four-way junctions and have no rounded Unicode equivalent. This preserves the existing one-commit-per-row layout, paging, and alignment while removing the ref-tree conversion pass.
- <csr-id-c7c183c7305dda32e41d4b4a64996755caa27c37/> add a TUI cherry-move action
  The actions prefix can now move the current HEAD change directly above any visible selected commit instead of requiring an ancestral squash target. The planner removes HEAD from its former position, reconnects both sides of the edit, and reparents every target child so forks retain their shape.
  
  Run the operation through the existing history-todo engine so attached and detached checkouts, mutable refs, pins, notes, enrichments, review state, lazy descendants, and materialized conflict continuation keep their established transactional behavior. Root sources, current-position no-ops, and moves that would rewrite merges are rejected.
- <csr-id-9e4763c88ef4ae917e58b0a461d7fa904e22bfc0/> add a ref-only TUI forkpoint action
  Forkpoint replaces the former attached-travel shortcut as the only TUI action that moves the remembered branch while attaching HEAD. The actions prefix establishes the current detached HEAD as that forkpoint without checking out files.
  
  Move the remembered branch and attach HEAD atomically while preserving the index and worktree, including dirty state. Keep the symbolic HEAD pin to identify the remembered branch, retain an otherwise-unreachable former tip with an ordinary pin, and reject branches owned by another worktree.
- <csr-id-37ee0b895ad8addf3af77241ba2bf07de5e1dd6e/> add two-step TUI squash
  Add an edit shortcut that selects an eligible ancestor and folds the current commit into it through the existing rebase-plan machinery. Preserve intermediate forks and attached branches, and reuse materialized conflict continuation.
- <csr-id-0dd8c28c0b324796cde1b07389b33b2670d90260/> add attached TUI time travel
- <csr-id-d6584ce234f999382eb906dd4763669fbb587223/> toggle pins from the TUI edit menu
  Make e i create a direct current-worktree pin for an unpinned selection and remove every ordinary pin when the selection is already pinned. Preserve the special HEAD pin, retain selection across refresh, and report the operation through the existing TUI notices.
  
  The edit menu now always exposes the context-sensitive pin or unpin action, making pinned comparison histories available without leaving the TUI.
- <csr-id-482270ffbf6908f569eac92fe71b82f9fca079dc/> print change IDs with tix commit hashes
  Make primary command output identify commits by both their abbreviated object ID and equally sized reverse-hex change ID. This covers mutation results, rewritten refs, pins, notices, raw ref-tree tips, and CLI rebase documents while leaving diagnostics, serialized todo state, and TUI editor output unchanged.
- <csr-id-eed98fdcf935ff1d51aac2529517e9c3d63f66fe/> edit and preserve Git notes in tix
  Expose the configured default Git note in the enrichment menu for every selected commit, including immutable history boundaries. Empty editor content removes the note and unchanged content leaves the repository untouched.
  
  Record only actual predecessor-to-successor rewrites so notes follow rewritten commits without leaking through synthetic insert or drop mappings. Concatenate converging squash notes, keep split notes on the lower identity, and update the notes ref atomically with the existing rebase transaction and rollback.
- <csr-id-97e262c8223c0851d22d32b17b48dd555c7dcdf1/> add --todo to tix new and split
  Command-line commit creation previously required editing the Todo header manually, and split had no option for marking its new upper commit.
  
  Seed the existing editable enrichment header from --todo for both commands. Explicit new messages apply it directly, while editor users can still comment it out; split keeps pre-existing source enrichments on the rewritten lower identity.
- <csr-id-ee156520a37145505efb4b245d523a5ab253b4e7/> cycle through duplicate commits in history
  Show a next-duplicate action for commits sharing an effective change ID and move selection through the group with wraparound.
- <csr-id-bb064d688b601afd83a9f3c300cb4aa677ebe3f9/> make history counts relative to visible bases
  Start each visible commit tree at zero and count descendants by their displayed row distance, choosing the nearest root for merges. Render visible roots as centered metadata-bearing base separators in tix show.
- <csr-id-ad229980ff3fc1179f4bbeb61c674dd04e1cbb20/> mark ambiguous change IDs without hiding them
  Keep colliding short change IDs visible in tix show and mark affected rows with a bomb gutter. Mark duplicate TUI change IDs with a twin gutter while retaining the full short change ID. Replace the worktree conflict C with a bomb gutter so selection and dirty markers remain visible.
- <csr-id-db5c2af45e1bc4d7e5c396450e660242d263659a/> let edited rebase todos materialize conflicts
  Allow tix rebase todo --edit-and-apply to opt into the same conflict materialization and continuation-document workflow already available through tix rebase apply. Require immediate editing when the option is present and retain the existing safe default of leaving conflicts unmaterialized.
- <csr-id-4763b8ec4dcf9e04eef4c525f3125c9fd5f9125c/> add tix rebase todo --update-base
  Expose the TUI rebase-update behavior through command-line todo generation. Reuse the same hidden local branch update calculation for the uniquely derived fork point, label the selected target as updated-base, and keep unchanged plans actionable while rejecting explicit --onto combinations or missing update targets.
- <csr-id-dacf744022f8e70e654dc049a872abb4f66260a2/> show and resolve abbreviated change IDs
  Expose unambiguous seven-character change IDs beside commit hashes in plain history output and accept reverse-hex prefixes in travel and reword commands. Resolve Git syntax first and scope change-ID fallback to the default Tix view so unrelated repository history cannot silently broaden mutation targets.
- <csr-id-14e18ed857b7d2262038d70549b795306ff347d9/> report rewritten refs after tix mutations
  A mutation can print the commit it edited before lazy descendant replay has moved the final branch tip, leaving scripts and users without the resulting ref target.
  
  Capture old-to-new commit targets from the successful shared ref transaction and propagate them through command-line amend, spill, split, reword, new, rebase, and pending time-travel replay. Existing primary output remains first, followed by deterministic full ref names and abbreviated commit mappings. TUI edits continue to consume selections without printing command output.
- <csr-id-f361fa63b1dff4676d1e8c63a5e5d28c3f1313ab/> include untracked files in tix new
- <csr-id-ea5ba54a2b38102b35465e765dea68ac2a4946d1/> add tix new command
- <csr-id-c544a7527161e3e0281d698cab38f72e6ab6b2f5/> edit tix enrichments with commit messages
- <csr-id-89bc8532ba50fc0a1adf20c465d2451c8c252ea4/> improve tix travel, stash, and scrolling
  Animate TUI time-travel by following rebased commits at up to 60 fps, add the command-line stash operation, and make title-aligned history rows horizontally scrollable.
- <csr-id-9c72c9a7fb3280d62be672ec466a118c05a28576/> italicize attached tix HEAD markers
  Attached and detached HEAD rows previously used the same graph marker styling, leaving attachment visible only through reference labels.
  
  Use the existing current-worktree branch decoration to italicize only an attached graph @. Preserve signature colors, selection reversal, descendant emphasis, and upright detached markers.
- <csr-id-7324aa4de97f9ce557aefe99a12626235a967f3b/> align visible tix history columns
  History alignment previously fixed the entire metadata stream after the graph, making dates and authors align even when only commit messages needed a stable starting point.
  
  Make the bracket shortcut cycle title, full-column, and unaligned modes using widths from the current viewport. Full-column rows scroll as one padded line so clipped metadata remains reachable, while flat command and todo output stays unchanged.
- <csr-id-e0ad9c084e5f56ebc904153fb9047b16b76710a0/> separate staged and unstaged tix changes
  Worktree paths previously relied on color and summary counts to distinguish index entries from unstaged changes, leaving the boundary unclear when both groups were visible.
  
  Insert a centered, scrolling index divider between the groups. Treat it as a non-selectable display row so cursor actions retain path indices, page movement skips the divider, and overflow counts include only hidden paths.
- <csr-id-f7b6b5a736697ce861683a5e9378f5173b1ddff9/> add per-worktree commit enrichments
  Store human-readable todo and note metadata in refs/worktree/tix/enrich, keyed by effective change IDs so enrichments survive rewrites while remaining private to each worktree.
  
  Expose independent 🚧 todo and 📝 note controls under the enrich prefix. Render history titles, commit messages, enrichment notes, and Git notes as Markdown while keeping trailers structured and the commit-panel background uniform.
  
  Pad the commit view and inset transient notices so enrichment content and application feedback remain readable without reducing the normal content width.
- <csr-id-9aee7b1f656b01735f82fdb840ac4e8576ea5911/> show progress while time travel signs commits
  Interactive time travel previously blocked the terminal while pending commits were replayed and signed. Reuse the todo-application worker and delayed modal, with shared replay progress that aggregates commit, cherry-pick, signature, and timing counters across discovered batches.
- <csr-id-5ebe4eb643db542243105461d23901c538c66ec3/> show application notices above changes
  Operation feedback previously replaced the main footer, hiding status and controls while also truncating longer messages. Render shared severity-colored notices in reserved wrapped space aligned with worktree changes, and use the same surface for persistent confirmations in history and ref-tree views.
- <csr-id-79d046a6b2cb3273972d4f28485b2285c53505d0/> stabilize tix history with change IDs
  Hide history IDs by default and add v i to cycle commit IDs, change IDs, and automatic display. Scan complete scenes in the background so duplicate identities use mixed change/commit prefixes without affecting cursor rendering.
  
  Persist canonical change-id headers only when commits are rewritten, preserving identity across descendants, squashes, reviews, and splits. Keep CLI show, rebase todos, and copy operations commit-ID based.
- <csr-id-d7c421f27463eb5a028436dd892313a8b197b813/> infer hidden branches from remote HEADs
  Reverse-map symbolic remote HEAD targets through their fetch refspecs for tix show and tix rebase todo. Add --no-auto-hide while leaving interactive history and ref-tree hiding explicit.
- <csr-id-c8f4337276347ceb23a1c2161a2964af0d4e6a3d/> add non-interactive history display
  Add tix show with a mandatory hidden boundary and optional tips. Reuse the TUI history traversal, lanes, decorations, pins, mailmap, and default metadata while emitting complete plain-text output.
- <csr-id-da6d0e80cd9b89735bdb73127cdfefb819554c3c/> add index-only command-line amend
  The default amend command intentionally falls back to tracked worktree changes when the index matches HEAD, but scripts sometimes need to guarantee that only explicitly staged content is consumed.
  
  Add tix amend --index as a command-line-only strict mode. It uses staged content when present and reports the existing no-op result when the index is unchanged, leaving worktree-only changes untouched; TUI and default amend behavior remain unchanged.
- <csr-id-34df4a2988376606edb20f4488ad9a56a88cfa72/> recover reviews with missing return pins
  Older reviews can retain a return-pin name after another review has consumed the shared pin. Finishing previously stopped at an unrecoverable missing-reference error even though the reviewed history remained valid.
  
  Treat only an absent recorded return ref as a request for recovery. Constrain history navigation to visible non-review descendants of the reviewed tip, then let Enter finish onto the selected commit with detached checkout semantics; Escape leaves the review untouched.
- <csr-id-5f20c48f7f4c26e2999cd7a79ed3ee90bcf8c00d/> show saved review state in history
  Active review auto-stashes were deliberately kept out of traversal, but that also hid whether a review leaf had worktree state waiting to be restored.
  
  Resolve each internal review stash commit to its first parent and render the existing stash marker on that saved leaf. The internal reference name and stash commit remain absent from history topology.
- <csr-id-b78ba47c8ee992aaabaf81d80c071251d00e6d74/> color ref-tree nodes by history visibility
  Track the completed history projection separately from the expanded ref-tree graph. Referenced commits already present in history use the current-history cyan, while linked-worktree nodes outside history use dark green.
  
  Update the cached color state only when lane computation finishes so cursor drawing remains allocation-free, and cover the visibility precedence in the interactive renderer test.
- <csr-id-e6cdd8e4d2f3849a2e3e02932ec1f15812ea9bcd/> distinguish ref-tree counts with bullets
  Append U+2022 BULLET to exact commit counts in the interactive ref-tree, producing compact labels such as `500•`. Keep U+25CF BLACK CIRCLE exclusively for actual topology nodes so the two visual roles remain distinct.
  
  Update the rendering assertions and behavioral specification to record the count-unit convention.
- <csr-id-b14f003d79496d18a7a26d7ca1e99c49d1963746/> show author dates by default
  Retain the author timestamp while decoding commit metadata and make it the history row default. The view date action now cycles author date, committer date, and no date, preserving the prior ability to hide the column while exposing both Git timestamps.
  
  The footer identifies the active date source, deferred metadata carries both timestamps, and rendering tests use distinct dates to protect the cycle.
- <csr-id-c7815ec4708e6f5f17dfa10786320ca674f16f7a/> pin selected ref-tree references into history
  Make Enter on a reference-backed ref-tree node create or reuse symbolic current-worktree pins for every displayed local, remote, tag, or review reference. Synthetic topology nodes and detached worktree labels remain inert.
  
  Symbolic pins now augment attached history regardless of topology, unlike direct preservation pins which remain limited to descendants. Returning from the ref-tree refreshes history and selects the pinned commit, so unrelated worktree branches can be brought into the editable view deliberately.
- <csr-id-1afaf20c6835afd5d12cc58ad4107ce19608d674/> show foreign detached worktrees in the ref-tree
  Keep each worktree checkout name separate from its symbolic branch label. With --worktrees, retain both the actual HEAD and the valid symbolic HEAD-pin target as traversal tips, and track the target branch so later movement refreshes the view.
  
  Render a detached foreign checkout as directory@ at its actual HEAD and its remembered branch as a star-prefixed label at the branch tip in both history and ref-tree. Reserve the pin marker for a detached current worktree, and fall back to the worktree administration name when no directory basename is available.
- <csr-id-3ef6807527962a530c07ef238d91d15942ecc155/> move remote tree deletion to e r
  Keep remote-reference deletion inside the tree node edit prefix alongside local branch deletion. After e resolves uniquely reverse-mapped remote references, r immediately submits the grouped remote deletions and the footer advertises that action.
  
  Remove the Shift-D shortcut instead of retaining a compatibility alias, and update the behavioral specification and key-path regression test to match.
- <csr-id-0bf7b83fa147a73002efcf85b6562086a1e804b2/> visualize worktrees in the tix tree
  Read each worktree's symbolic HEAD or private HEAD pin so remembered branch labels stay at the branch's actual tip while detached checkout commits receive their own marker. Attached and fallback labels retain the history view's current- and linked-worktree forms.
  
  Remove tree pin creation and removal along with ordinary pin anchors. The tree and its ASCII diagnostics now reserve the pin marker for detached worktrees, making detached checkout state visible without exposing internal pin references.
- <csr-id-4c5be5241669347e92642438ced86aa58b6c34a2/> delete remote references from the tix tree
  Resolve selected remote-tracking references through their configured fetch mappings before offering deletion. Shift-D pushes exact deletion refspecs per remote with an interactive terminal, continues across failures, and refreshes successful removals without disturbing the existing local delete action.
- <csr-id-5065f5926148f82f21123d37e9b0851fd6f09e2a/> manage pins and count anchors in the tix tree
  Make Space toggle an explicit reachability-count anchor so cursor navigation can reuse its overlay and placement instead of recomputing counts on every move. Preserve a visible anchor across refreshes and clear or relocate it when topology changes, including tag filtering.
  
  Render ordinary pins as one marker without exposing their internal names, and let `p` remove pins or create one at a visible reference or raw tip. Unique visible references produce symbolic pins while ambiguous targets remain fixed; selection falls to the nearest surviving tree node when pin or branch removal eliminates the current node.
- <csr-id-827c1d126a541743d00c269fb5990f2ec4263749/> delete local branches from the tix tree
  Add an edit prefix to tree nodes that gathers every eligible local branch at the selected commit and submits one multi-reference `Repository::delete_local_branches()` operation immediately with `e d`. Checked-out worktree branches and the branch remembered by the HEAD pin remain protected, and deletion deliberately performs no merged-state check.
  
  Keep the tree interactive around the operation: Escape cancels only the armed edit prefix, success schedules a refresh, and cleanup failures also refresh when references may already have changed. Status and footer messages name the affected branches without exposing full ref paths.
- <csr-id-78dde41fc198926db7f9d976c4a220b2e6287fd7/> add a reference tree and broaden rebase ref editing
  Add a rounded first-parent reference projection over the already loaded history graph. It contracts linear runs while retaining references, forks, roots, boundaries, and raw tips, uses all-parent reachability for selection counts, and provides independent spatial or topological navigation plus complete ASCII and Unicode `tix tree` diagnostics.
  
  Reuse the loaded graph and reference snapshot for tree toggling and tag, hidden-history, and worktree filtering so cursor movement never reopens the repository or traverses commits. Extend rebase todo editing to import existing direct refs outside the generated stack and permit attaching HEAD to an imported local branch under the existing compare-and-swap and worktree preflight rules.
- <csr-id-94ffd843b8800abe0c19f6c5a47c790cee6e03d7/> remember detached HEAD branches with a HEAD pin
  Record the local branch tix detaches from in a singleton worktree-local symbolic pin. Keep it as a reachability tip without exposing ordinary return, reuse, or unpin behavior, and reattach HEAD automatically when travel reaches the branch tip.
  
  Render the remembered branch as ★branch, retain the pin when reattachment fails, and cover moving branch targets, repeated travel, explicit attachment, ordinary pin isolation, fork travel, and failure recovery.
- <csr-id-33e6c66753cf34737c611753bc822db6fa9a3c18/> offer a WIP author in commit editors
  Show a commented 🚧WIP🚧 author directly below the configured author in new, empty, fork, and split commit editor documents. Uncommenting that single line now overrides the configured author while leaving the existing author date intact.
  
  Keep reword documents unchanged, document the opt-in, and cover both the default and selected-author behavior along with the shared new-commit and split templates.
- <csr-id-639865115e042b41d4cbf88fe835f0e046c4aeb1/> finish reviews from checked-out successors
  Review-side commits may be created above the dedicated review commit while inspecting and organizing changes. Finishing was nevertheless offered only when HEAD pointed directly at the review root, forcing users to travel backward before integrating work that was already part of the same review line.
  
  Recognize the selected review as finishable when the completed in-memory history shows it in HEAD's ancestry and the worktree is clean. Revalidate the relationship against the edit operation's HistoryGraph, then reuse the existing finish machinery so review successors, the recorded return checkout, and resource cleanup retain their established behavior.
- <csr-id-6bf8b38e3eb246ec203e100556e1ab32166b9c02/> let tix reword set the author actor
  The non-interactive reword command could replace a message but offered no equivalent way to change the author identity. Agents and scripts therefore had to launch and modify the full editor document even when the desired actor was already known.
  
  Add --author with the same Name <email> validation used by the reword document. Preserve the original author date, continue using the current repository committer, and combine the override with -m or -f without opening an editor. When no explicit message is supplied, prefill the ordinary Markdown document and apply the requested identity even if the editor makes no additional change.
  
  Cover clap parsing, editor-prefill behavior, explicit-message operation, identity validation, and preservation of the message and author date. Document the new command form in the tix specification.
- <csr-id-e2c45d0256161d19c96d21a54db729a6e3b29fad/> start unambiguous reviews immediately
  Review setup previously entered base-selection mode even when the selected commit had only one selectable strict ancestor. In a two-commit range this required an extra navigation and confirmation step despite there being no decision to make.
  
  Detect that sole candidate from the same reachable and selectable rows used by review navigation, then start the review directly. Preserve the guided selection flow whenever multiple bases remain possible, and document the distinction in the tix behavior specification.
- <csr-id-152ee6bb5909352ad50e21cf243e2991bbf95b9d/> emphasize active tix shortcut prefixes
  Expanded shortcut groups previously differed from their collapsed form primarily through parentheses and an underlined key. That cue was easy to miss in the dense history footer, particularly when deciding whether the next key would invoke a direct action or a prefixed one.
  
  Reverse every cell belonging to the open view, edit, or information group while preserving its existing colors, dimmed toggles, and underlines. Keep separators and neighboring top-level actions outside the reversed range so the active mode has a strong, theme-independent boundary.
- <csr-id-2bd9185b8cd15a9f19615425e0d64e08aad29018/> reword commits without opening an editor
  Command-line rewording previously always opened Git's configured editor, even when an agent or script already had the complete replacement message. That made otherwise automatable history edits depend on terminal editor setup and temporary files.
  
  Add mutually exclusive -m/--message and -f/--file inputs. Repeated messages form paragraphs, while -f - consumes standard input. Explicit messages bypass editor discovery and suggested trailers, retain comment-looking content, and reuse the existing signing, lazy-rebase, mutable-reference, pin, and worktree-safety path.
  
  Normalize explicit messages with the same whitespace rules as editor input, but without editor-only comment stripping. Avoid rewriting an unchanged message so its committer timestamp and identity remain stable, and document and test file, stdin, repeated-message, no-op, and validation behavior.
- <csr-id-5cf72b5e86eb17122853f621877e6fbf03661a56/> reword pinned history from the tix command line
  The TUI can reword any safely scoped commit, but command-line users and agents could edit only HEAD-oriented operations. Rewording an arbitrary revision without a visible descendant scope would risk leaving required forks behind or broadening the rewrite through unrelated refs.
  
  Add tix reword REVSPEC with eligibility checks before editor launch. An attached HEAD may edit itself directly; every other target needs a current-worktree pin at that commit or a descendant. Load HEAD and all pin tips into the edit graph, then reuse the existing Markdown editor, signing, lazy-rebase, ref transaction, and worktree preflight paths so covered forks move together.
- <csr-id-092b3af20bd6dabfd622b406b6f90b47317b61fc/> add safe command-line time travel to tix
  Tix time travel was available only from the interactive history, even though scripts and agents need the same pending-rebase replay, stash handling, and pin-safe checkout behavior for a resolved revision. Calling git checkout directly would bypass those invariants and could lose sight of detached descendants.
  
  Add tix travel REVSPEC as a thin wrapper around the shared time-travel primitive. Attached departures use normal symbolic pins, while detached past or sideways travel requires an existing pin at the source lineage; forward travel and same-HEAD no-ops remain frictionless. Replay conflicts stay unobservable unless --materialize-conflicts explicitly accepts the standard conflicting checkout and index.
- <csr-id-4ffedacf8b1f2f580b56fd46aa0a761ec5f51845/> make @ the direct tix time-travel shortcut
  Time travel had become an edit-prefix action even though it is navigation, and removing Shift tracking left no direct key that matched the HEAD marker shown in history.
  
  Handle `@` independently of shortcut prefixes, remove the old edit-group binding, and place the contextual travel or return hint between edit and copy. An expanded edit group remains open so direct navigation does not unexpectedly change modes.
- <csr-id-dad687747f836a6bcb029929db2c7fc671da2995/> restore tix commit stashes in place
  Commit-associated worktree state was restored automatically only after travelling away and back. A user who chose to remain at the commit had no symmetric way to recover that state, particularly after deciding not to travel.
  
  Offer `unstash` on the selected `@` whenever a commit stash exists, even alongside unrelated worktree changes. Restore through the same indexed apply path used by time travel, consume the companion ref, retain unrelated changes, and refresh cached status.
- <csr-id-ff55875c479d6112dc270045b95b5c85b3f49777/> stash worktree changes at tix commits
  Time travel and review need a way to preserve staged, unstaged, and untracked work without surrendering the index layout or disturbing the ordinary Git stash stack.
  
  Offer `stash` only from cached, unconflicted status at the selected `@`. Save through Git with untracked files, associate the result with the full commit ID, expose a persistent gift marker, and restore and consume that state when time travel returns, including when apply leaves conflicts for normal resolution.
- <csr-id-cd6af74283d976734eb25c158466957788770659/> group tix navigation hints under help
  Pane switching and navigation hints occupied the footer continuously even though they describe stable, discoverable behavior. On narrower terminals they crowded out stateful actions that mattered more.
  
  Move switch, move, pan, and diff hints behind the `?` information prefix and reveal them only while that group is expanded. Keep quit outside the group and show transient focus feedback there only when the information menu is visible.
- <csr-id-1fe3709af46880c31274e2159a72e0ebaf6978b9/> show pinned tix commits with a pushpin
  Generated pin suffixes are implementation details and consumed valuable horizontal space without explaining why the commit mattered. Multiple pins at one commit made that noise worse.
  
  Represent pin presence with one blue pushpin in history metadata, regardless of how many pins point there, and omit their internal names. The row communicates retained history while leaving exact pin identities to rebase todos and ref plumbing.
- <csr-id-e1fc093498a0956b5d3a75b22a40695aa2fa641a/> follow references pinned by tix
  A direct pin created from a branch name became stale as soon as another process advanced that branch. Conversely, derived revisions such as `main~1` must continue to identify the commit resolved at creation time.
  
  Retain the parsed revspec reference and create a symbolic pin only when the argument directly names the peeled commit. Keep expressions and object IDs as direct pins, deduplicate by target semantics, and verify that symbolic pins follow later branch updates.
- <csr-id-fa709da3ad45098d200dfa70639845aac88d187d/> pin arbitrary commits from the tix CLI
  History edits and detached travel sometimes need an explicit durable tip, but pin creation was available only through interactive TUI flows. Scripts and agents could not prepare the same safety boundary before invoking edit commands.
  
  Add `tix pin` for one or more revspecs, resolving the complete request before writing so an invalid argument leaves no partial pins. Preserve first-seen order, deduplicate commit IDs, reuse matching direct pins without collapsing distinct symbolic ones, and print each label with its repository-shortened ID.
- <csr-id-c39f936bb4f9df0198b649c34ec9b9143f3ef4ec/> remove pins from selected tix commits
  Pins deliberately keep otherwise unreachable leaves visible, but repeated reviews and time travel can leave several pins at the same commit. Without an in-app cleanup action, users had to locate and delete implementation refs manually.
  
  Offer `unpin` in the edit menu for a pinned row and delete every matching pin in the current worktree through one reference transaction. Preserve unrelated pins, retain the selected commit across refresh, and report whether zero, one, or multiple pins were removed.
- <csr-id-f973000ede925f6109426572edd0bee50f352f7d/> restore the reviewed branch after finishing
  Store the branch checked out at review start as the symbolic target of the review ref when it points to the reviewed commit. The ref naturally follows rewrites, and finishing reattaches HEAD after verifying that it reached the finished review commit.
  
  Keep direct review refs for detached HEAD or reviews started away from the checked-out branch, and delete symbolic review resources without dereferencing them during setup rollback.
- <csr-id-88ed4f09692ff76244ca03cd56d6836d35c6b4a7/> edit references in tix rebase todos
  Render mutable local references as standalone todo lines so rebases can move, create, detach, or delete them explicitly. Keep the commit checkout marker alongside an attached branch marker and require both to agree.
  
  Apply checked-out reference moves through the existing worktree transition path, reject deletion from linked worktrees, and defer deleting the current branch until checkout succeeds. Preserve these semantics across suspended conflict continuations and document the todo contract.
- <csr-id-4f8124822738d3878b096b509ac036fbb629a36d/> continue tix rebase todos through conflicts
  Keep todo conflicts fully in memory by default, while allowing the TUI and an explicit CLI flag to materialize the partial result with an ordinary unmerged index.
  
  Serialize the remaining editable operation as a self-contained continuation todo, retain unapplied squash sources, move only final references, and resume from the resolved index without hidden sequencer state.
- <csr-id-2fbe08f29abf19a99ca39df715f6b890693eadee/> show progress while applying tix rebase todos
- <csr-id-e66aa54120cbcc19d9c878c8d45bf3ebb774ca80/> squash commits in tix rebase todos
- <csr-id-166fa19a5a3d46f78386a79c361694620c85fd3f/> add self-contained rebase todo commands
- <csr-id-aa3e6ef2c552dc42aa110d0da58fc2f756932895/> add a top-level tix split command
  Run the existing transactional split flow outside the TUI by sharing its commit-message editor routine. The command amends worktree changes into HEAD and creates the new top commit from staged index changes.
  
  Document the behavior in clap short help and the tix specification, with command-level coverage for the resulting trees and clean index.
- <csr-id-2944880fa8212a94e925d0e78d5d09e8ce93ef3a/> group tix view status behind question mark
  Replace the history footer actions after the reference toggle with a compact
  question-mark group. Expanding it reveals signature verification state,
  alignment, commit-message visibility, and changes visibility while leaving
  movement, focus, diff, and quit guidance at the top level.
  
  Keep the existing action keys direct so this is only an information-density
  change. The group remains open across those actions, closes on navigation or
  unrelated commands, and is mutually exclusive with the view and edit groups.
  
  Cover collapsed and expanded rendering, colored signature success and failure
  states, prefix lifecycle, and direct question-mark input, and record the new
  footer contract in the tix specification.
- <csr-id-c1b0d8ef45fd3a055c80f3c6c33a9f6738ab0eee/> amend selected worktree paths in tix
  Offer amend from the edit prefix while a worktree-change path is selected.
  Use the selected staged or unstaged version of that path to rewrite HEAD,
  while leaving every unrelated path out of the commit.
  
  Synchronize only the amended destination and any renamed source back into
  the index after the ref transaction. This retains unrelated staged changes,
  keeps the worktree untouched, and participates in the existing rollback if
  the index cannot be locked or written.
  
  Keep review commits restricted to staged path amendments and reject scoped
  amend while the index contains unresolved conflicts. Cover staged and
  unstaged content as well as additions, deletions, renames, copies, and index
  rollback, and document the behavior in the tix specification.
- <csr-id-97208f653f8659e05abf9e55287417e40acaab5e/> label external anchors in tix rebase todos
  Fork headings previously made the selected hidden boundary look identical to a
  fork created within the editable history, while rebase-update identified its
  unfamiliar target only through an unlabelled title.
  
  Render the selected boundary as `(base)` and a rebase-update target as
  `(updated-base)`, followed by the same marker-aware title shown in history.
  Keep descendant fork headings terse and rely on the existing display-only tail
  syntax so the annotations cannot change the parsed plan.
  
  Document both external anchors in the generated Markdown help and behavioral
  specification, and test their escaped titles, labels, and parsing semantics.
- <csr-id-d00c3291140f5e39edc987b0a084b20b0b28cb9f/> distinguish the current symbolic branch in tix
  The commit marker identifies the current checkout, but a plain local branch
  decoration cannot show whether HEAD is attached to that branch or merely
  detached at the same commit.
  
  Classify the current worktree's exact symbolic target from the existing
  worktree snapshot and render it as @branch in the normal local-reference color.
  Keep branches checked out in other worktrees as branch@, and leave coincident
  branch decorations unchanged while the current HEAD is detached.
  
  Preserve reference visibility and upstream lookup semantics, and document and
  test attached, detached, current, and linked-worktree labels.
- <csr-id-5d4fe474d556fc251a219bda044ac5dfe0c0c84d/> preserve review changes across time travel
  Treat each active review commit and its descendants as one review tree. Keep
  ordinary checkout behavior while moving inside that tree, but use Git's stash
  machinery when time travel crosses its boundary so staged, unstaged, and
  untracked review work can safely follow the reviewer back to the review.
  
  Store the stash under a review-specific companion ref without disturbing an
  existing refs/stash entry. Restore the index with the worktree, consume the
  companion ref after Git returns even when applying reports conflicts, and let
  the existing conflict workflow present any unresolved index.
  
  Keep saved review state internal to history traversal and decorations. Remove
  it together with the review ref when a review finishes, is forgotten, or is
  dropped by a rebase todo.
  
  Document the review-tree boundary behavior and cover same-tree travel,
  boundary crossings, nested reviews, pre-existing stashes, apply conflicts,
  fatal apply results, history visibility, and resource cleanup.
- <csr-id-f9152fe0f9952f1b54f2eb27b95729cbea206735/> add tix review workflows
  Let a review expose the difference between a selected commit and an ancestor as worktree changes backed by an ordinary review commit and a worktree-local refs/worktree/tix/review/N reference.
  
  Offer ancestor selection through the edit prefix, preserve hidden fork points as selectable review bases, mark review commits with a stable star, and show review decorations independently of ordinary ref visibility. Review commits amend staged changes only and can finish only from a clean worktree.
  
  Finish reviews by moving the reviewed tree onto its original tip, preserving exact trees for review-side descendants, and lazily reparenting natural descendants without unnecessary cherry-picks. Keep fork topology intact and delete review references atomically when finishing, forgetting, or dropping review commits from a rebase todo.
  
  Document the lifecycle and cover start, finish, navigation, rendering, and resource cleanup.
- <csr-id-80bedc35342f180e81394b19360174d65f9d7341/> make tix rebase todos self-documenting
  Put a brief help pointer on the first line of every history-rebase todo and move complete editing guidance below the plan. Keep every instruction inside Markdown comments so help remains visible to editors without participating in parsing.
  
  Document picking, dropping, reordering, forking, joining, empty commits, checkout selection, lazy replay, reference updates, pins, and conflict behavior alongside the editable plan.
- <csr-id-92fc1e807c4a64c6ca73d272e0bae2590df80d28/> create explicit empty commits in tix
  Distinguish commits created from tracked index or worktree changes from deliberately empty commits. Advertise both choices from cached worktree status without opening a repository merely to expand the edit menu, while retaining authoritative validation when no cache is available.
  
  Keep untracked paths out of implicit new commits, preserve the complete index and worktree when creating an explicit empty commit, and reject either operation while the index is conflicted. Document the resulting edit semantics in the tix specification.
- <csr-id-12902f2f34e53a34624d292725110baa09ef7461/> rebase tix history onto updated hidden branches
  Offer rebase-update when a hidden local branch has advanced beyond the selected fork point. Seed the existing history rebase editor with that current branch tip while preserving the visible stacks, transaction rules, lazy replay, conflict handling, and the hidden reference itself.
  
  Retain the hidden tip alongside the displayed behind count and label its otherwise unfamiliar fork heading with the title shown in history.
- <csr-id-2fd1600e2759e56ce243a095a9e884f4c258b513/> fork commits from any tix history entry
  Allow hidden boundaries, merges, and ordinary commits to become parents of an independent commit without rewriting their descendants. Reuse new-commit preparation and signing, retain the new leaf with a temporary tix pin, and automatically time-travel to it.
  
  Centralize HEAD movement and pin reconciliation so ordinary time travel, post-rebase checkout, fork checkout, and conflict acceptance preserve departures, consume destination pins, and clean up redundant pins consistently.
- <csr-id-abe38b7e9e17b214036a05fb7d1791a2ba649319/> edit forked history from hidden bases
  Offer a Markdown rebase todo when a selectable hidden boundary anchors merge-free visible descendants. Preserve forks while allowing picks to be reordered or dropped, new forks and empty commits to be added, and the worktree checkout marker to move.
  
  Replay only the ancestry ending at the checkout marker eagerly. Keep other stacks lazy, retain unreferenced leaves with tix pins, and update the pre-editor mutable-reference snapshot atomically so concurrent ref changes remain authoritative.
- <csr-id-3e2a260669be84d2361012c922520452a49c9b8d/> inspect hidden branch bases in tix
  Make hidden ancestry boundaries selectable for read-only inspection. Reuse the cached history graph to identify boundaries with one visible descendant leaf, then use the existing tree-diff pipeline for base-to-tip stats, changed paths, and full diffs.
  
  Keep ambiguous multi-leaf boundaries on their ordinary commit diff and continue excluding hidden rows from editing, signature verification, time travel, and Shift reachability navigation.
- <csr-id-a422c769f3809d558050ea746ab6913094def6ea/> order tix history status actions
- <csr-id-5681a6940697327d71d740a4c1a7b771522b524e/> resume conflicting lazy rebases in tix
  Keep all history edits lazy and suspend unresolved time-travel cherry-picks in memory. Let the user materialize the prepared conflict for normal index-based resolution, while preventing further time travel until the index is resolved.
- <csr-id-360d096b3da4c4a3b6b4f7546c33ffcecb05ae75/> streamline tix history actions
  Make the history footer read in action order: view and edit prefixes, copy, focus and display actions, reference and signature controls, navigation, then quit.
  
  Use m for the commit-message view, shorten the changes label, and render the Tab key consistently. Add a plain r reference-visibility toggle that restores the exact display mode it hid while leaving v r as the independent mode cycle.
  
  Update the behavioral specification and focused UI and input tests.
- <csr-id-931ed71a5b6b2ec2fc9d0698dd037618691c2de1/> mark reword rebases for lazy replay
  Use Tree::LeaveAsIsAndMark when rewording so the changed commit and its linear descendants retain their trees while carrying the pending rebase marker. Time travel can then replay the marked region with normal cherry-picking and signing.
- <csr-id-9fae9998afaf84cfc7dd2ceb4149de57dc41e119/> split staged and unstaged HEAD changes
  Offer e p only at the current worktree HEAD when staged and unstaged changes coexist. Amend the unstaged delta into the source commit, then cherry-pick the staged delta into a newly edited upper commit.
  
  Prepare both tree applications in memory before opening the editor, and reuse the rebase transaction for signature handling, mutable-ref updates, and index reset without touching worktree files.
- <csr-id-a81651e5d4379057c4bd88de388255ab379f662b/> expose hidden branch divergence in tix
  Use named hidden local refs and the persistent history graph to find their best common bases with the visible view. Render the view-relative missing count as a right-aligned behind marker with stable margins, retain normal reference display, and tolerate unavailable hidden revisions when another requested hidden revision resolves.
- <csr-id-abda17ec079a35f6280ec2359379391b7761a23e/> spill selected tree paths
  Keep the history edit prefix available while the tree-changes block has
  focus and scope spill to its selected path. Restore that path from the
  currently displayed parent while retaining every other tree change, then
  reuse the existing lazy rebase transaction to preserve worktree files,
  reset the index, invalidate signatures, and update mutable refs.
  
  Leave the command-line edit interface unchanged so tix edit spill continues
  to spill the complete commit.
- <csr-id-483f248a3926ce07e713983f77e29c5821358778/> amend and spill commits with lazy rebases
  Add edit actions and CLI commands for amending HEAD from the index or
  worktree and spilling its tree delta back into the worktree. Preserve
  worktree files, reset the affected index, and atomically retarget mutable
  references through the shared rebase transaction.
  
  Mark cheaply reparented commits as pending with their original parent so
  time travel can cherry-pick the complete deferred region correctly. Show
  pending commits in cyan, invalidate stale signatures, and redo configured
  signatures when the deferred rebase is completed.
- <csr-id-52340bfa84fe2d5fbf7da709c74d25559dedabf5/> trace tix edit durations
  Instrument reword, create, forget, rebase, editor, and time-travel operations at both the user-action and internal phase boundaries. Exclude repositories, graphs, terminals, and message buffers from span fields while retaining commit and mode context.
  
  Emit span close events through the existing diagnostic logger so each completed phase records tracing-subscriber busy and idle timing.
- <csr-id-2df159a2dd59eca8b13509840ed8465125bb1283/> rebase linear descendants for tix history edits
  Allow reword, commit insertion, and forgetting from arbitrary points in a linear history instead of limiting edits to the newest commit.
  
  Introduce one transactional edit::rebase primitive that prepares all rewritten commits and cherry-picked trees in object memory, preserves forks, rejects descendant merges, and aborts the complete operation on conflicts. Mutable local references across the rewritten set move in one compare-and-swap transaction; tags and remote-tracking refs remain immutable.
  
  Model tree handling explicitly with LeaveAsIs, LeaveAsIsAndMark, and CherryPick. The marker form writes tix-rebase: pending, and Repeat resumes from a marked base, cherry-picks the marked range, and clears the markers. Model signatures with RedoIfNeeded and InvalidateExisting, respecting repository signing configuration while applying one current committer identity and timestamp to automatically rebased descendants.
  
  Preflight every affected accessible worktree through Git before refs move. Apply checkout transitions only after all preparation succeeds, and roll back already-updated worktrees and refs if a later checkout fails. Commit insertion preserves worktree bytes while updating affected indexes to the new committed tree. Stale unrelated linked worktrees are ignored.
  
  Route reword, create, and forget through this primitive and remove the former parallel MutableRefs implementation. Permit edits with linear descendants while retaining merge safety, and update the behavioral specification.
  
  Add scenario fixtures and snapshots for middle-stack rewrites, removal with tree transplanting, deferred rebase replay, and conflict atomicity.
- <csr-id-6588c60621accee918d6163817d624e6793f0c9f/> streamline tix status shortcuts
  Replace redundant prefix-key-plus-verb labels with compact action labels whose shortcut characters are underlined. Apply the convention consistently to the history footer, expanded view and edit groups, changes blocks, and commit-message status, while keeping navigation chords and other keys explicit when they cannot be embedded naturally.
  
  Order the history footer as position, display and edit groups, top-level viewport actions, and finally navigation. Name the commit-message viewport toggle open message or close message so it cannot be confused with creating a commit in the edit group.
  
  Show active prefix choices directly in parentheses, making the former active suffix unnecessary. Render the Enter key consistently as <enter> throughout history, changes, and diff status bars. Update the behavioral specification and terminal-buffer assertions to cover the labels, styling, ordering, and disabled state.
- <csr-id-95e22e1146d2ab20f8b8774b1b28b39c28d77a3f/> prioritize tix prefixes in history status
  Place the view prefix immediately after the history position and the edit prefix immediately after it, before navigation and other direct shortcuts. Keep active prefix groups in the same priority position so their available commands remain visible on narrow terminals.
  
  Do not advertise the edit prefix while the view prefix is active because `e` then toggles email display. Preserve all key handling and contextual availability semantics.
  
  Update the behavioral specification and footer regressions for inactive, active, deferred-progress, and narrow-history layouts.
- <csr-id-f3ddb9412e5069e5ea3af4dc08ad15288418045a/> standardize transient tix messages
  Make App own the single path for global user feedback instead of allowing event-loop and rendering code to write its footer notice storage directly. Global command results and worktree-disappearance recovery now use `leave_message()`, while pane-specific errors stay with their panes and the next recognized action clears the message centrally.
  
  Explain an unchanged new-commit editor with `no commit created: no input was provided` instead of silently returning to history. Preserve empty edited messages as errors because those represent invalid supplied input.
  
  Document the transient-message lifetime and cover footer replacement, the no-input text, and clearing on the next action.
- <csr-id-77ff0f941b372149f790e9ee172e76a4bce449f9/> clarify active tix shortcut prefixes
  Make the main footer show when the display or edit prefix is active instead of replacing the prefix label with an unbounded run of shortcuts. Enclose the applicable commands in a bold `v active (...)` or `e active (...)` group so direct shortcuts remain visibly outside it.
  
  Keep display-toggle state dimming, omit edit operations that cannot act on the current selection, and show `no actions` when an edit prefix has no applicable command. Document the footer contract and cover grouping, emphasis, contextual edit actions, hidden-history availability, and the empty state.
- <csr-id-dadaa554ec39206bab5152962453d58a60d79263/> show net lines in tix diffstats
  Keep Git-compatible per-file churn totals and scaled insertion/deletion bars, then append a right-aligned signed net line count computed as additions minus deletions. Color positive deltas green, negative deltas bright red, and zero neutrally; retain binary rows as Bin without inventing line information.
  
  Use the shared summary renderer so whole-commit built-in views, pager input, external-diff summaries, and commented new-commit editor diffstats agree. Preserve parent and aggregate insertion/deletion summaries.
  
  Cover positive, negative, zero, differently sized bars, binary files, streamed pager bytes, and the commit-editor template. Update the tix behavioral specification.
- <csr-id-adb4eccf9836a17dd712b87903b073b4a1840c1f/> forget top commits from tix
  Offer `e d d` only for a completed, selected non-merge commit with no known descendants. Make the first `d` arm an explicit status-line confirmation, and cancel it on navigation, refresh, cancellation, selection changes, or another command.
  
  Reuse the shared all-mutable-ref transaction used by reword and create. Retarget local branches, custom refs, direct pins, and detached HEAD to the sole parent; delete matching refs for a root while excluding tags and remote-tracking refs. Preserve attached HEAD, reject affected branches checked out in another worktree, support ref-only operation without a worktree, and leave an attached root branch unborn.
  
  When the selected commit is current worktree HEAD, use a temporary-index `git read-tree` preflight and a two-tree update to discard only the tracked delta introduced by the commit. Reject overlapping tracked, staged, index, or untracked conflicts while preserving unrelated untracked files; roll references back if checkout application fails. Refresh cached history and retain the parent selection.
  
  Add full-state scenarios for ordinary tips, conflict isolation, root-to-unborn behavior, bare repositories, detached-root rejection, multi-ref retargeting, and immutable tags/remotes. Update the tix specification and shortcut coverage.
- <csr-id-cd7e0434c361e54d6eae8dd70116693eb7cdc095/> create commits from tix
  Restrict rewording and commit creation to commits without descendants in the completed in-memory history graph. Offer `e n` for a live worktree, including unborn repositories, without retaining a repository in the UI.
  
  Resolve identities, signing configuration, every mutable direct ref, linked-worktree safety, index conflicts, filters, the candidate tree, and its per-path diffstat before opening the editor. Keep provisional objects in object memory so cancellation and preflight failures leave refs, index, object storage, and worktree untouched.
  
  Let a changed index win over unstaged files; otherwise snapshot worktree changes only when HEAD is based on the selected parent, falling back to the parent or empty tree. Present a Markdown what/why template with optional attribution trailers and a commented Git-style diffstat.
  
  After editing, revalidate all destinations, sign when configured, persist prepared objects, and atomically advance every mutable direct ref pointing at the parent, including local branches, custom refs, direct pins, and detached HEAD. Preserve attached HEAD and unrelated worktrees, exclude tags and remote-tracking refs, reject branches checked out elsewhere, and align the current checkout without running hooks. Add scenario coverage for staged precedence, worktree snapshots, unborn roots, multi-ref updates, and repository-state isolation.
- <csr-id-ff8a7ac919ea634604e139a4e12b657d26f2093c/> focus and flag non-tip HEAD in tix
  Select the current worktree HEAD as soon as its history row becomes available during startup, while allowing user navigation to cancel the pending jump and retaining the normal fallback when HEAD is outside the view.
  
  Warn when the current HEAD has visible descendants by underlining its unselected history row and bolding the @ marker without changing signature, selection, or other row colors.
- <csr-id-797d6ddc2c01b00b532dcf425c7da19579020fc2/> group tix editing shortcuts
  Put commit rewording and time-travel checkouts behind an e prefix, matching the existing view shortcut group's toggle and dismissal behavior. Keep the overlapping e, r, and t display commands unchanged while the view group is active, and remove the former direct mutation shortcuts.
  
  Advertise the edit group in the history footer, expand it to only the actions available for the current selection, and document and test the key-routing and group-state contract.
- <csr-id-ff25141fa396d5179425cc6058e57e1be39ca780/> show other worktree checkouts in tix
  Decorate commits checked out by other main or linked worktrees with light-blue name@ labels, replacing the ordinary branch label. Keep the checkout from which tix was opened represented by the graph @ marker and its ordinary local reference, and use directory basenames for other detached worktrees. Keep other-worktree labels visible on the selected row when references are hidden.
  
  Add -w/--worktrees to include every successfully resolved worktree HEAD, including the current checkout, alongside implicit or explicit traversal tips without weakening hidden-revision exclusions. Discover worktrees from their private Git metadata so stale checkout directories remain useful, while malformed, unborn, or inaccessible entries are logged and skipped.
  
  Watch linked HEAD and worktree membership changes so decorations and optional tips stay current, while ignoring unrelated linked indexes, logs, and metadata. Document the behavior and cover current, attached, detached, stale, malformed, hidden-reference, CLI, and watcher cases.
- <csr-id-74898b5bc23d54422e568d1fe2e09f1b4fea868d/> add time-travel checkouts to tix
  Let t detach HEAD at the selected commit through git checkout while preserving descendants that would otherwise disappear behind namespaced refs/tix/pins references.
  
  Discover applicable pins for detached HEAD even with explicit revisions, follow symbolic branch targets as they advance, and return through a selected pin by restoring its branch or detached commit before removing it. Use the cached history graph to decide whether the old tip needs protection and discard provisional pins when existing view tips already retain it.
  
  Keep malformed, dangling, and non-commit pins out of history, surface checkout failures without forcing local changes, refresh history and worktree state after success, and document the lifecycle and UI contract.
- <csr-id-8aa8235dbea4c5b55c0e6d8a46adb349190a94ef/> use a Markdown buffer for tix rewording
  Give the temporary commit-edit document an .md suffix so editors can select Markdown syntax highlighting while retaining automatic cleanup and the existing Git-selected editor flow.
  
  Record the filename contract in the tix specification.
- <csr-id-b7cdebc331b29d217fa5d55fa8ec5e5e8e8d1862/> mark HEAD and dirty worktrees in tix
  Replace the HEAD commit disk with @ while retaining signature-state and selection coloring, so its position remains visible independently of reference label settings.
  
  When displayed worktree changes are non-empty, place D in the left marker column on HEAD. Keep > on a separately selected commit and restore the normal marker when the worktree pane is not rendered.
- <csr-id-834ffff798f728de9a70f029d4185095e42076d7/> reword the newest commit in tix
  Allow r to edit the top-most selectable commit using the Git-selected editor and a structured author, committer, date, comment-prefix, and message document. Offer missing GPT 5.6 Assisted-by and Co-authored-by trailers as semicolon-prefixed comments that users may opt into by removing the prefix, without repeating trailer keys already present regardless of their values.
  
  Apply Git-compatible comment and whitespace cleanup after editing, with a configurable non-empty line prefix that defaults to a semicolon and only matches at column zero.
  
  Recreate the commit with configured signing when enabled, then atomically retarget direct references that still point at the old commit while excluding tags and remote-tracking references. A detached HEAD is updated as well.
  
  Keep repositories short-lived around editor invocation so tix retains no object database handles while idle.
- <csr-id-b3e49b50a2d1341745cf860c0b43d41c16ffed1a/> shade the tix commit panel
  Replace the commit message panel border with a subtle background derived from the terminal theme. Query the terminal background once at startup, shift it by one sixteenth toward the opposite luminance extreme, and retain the default background when detection is unavailable.
- <csr-id-94147bbad023ca9ebed0ce9e64a5341af2884a71/> highlight unseen filesystem redraws in tix
  Replace the main status separators with prominent orange commit-style discs when a filesystem-attributed frame is presented while the terminal is unfocused. Keep the indication across later redraws and restore the normal separators immediately when terminal focus returns.
- <csr-id-c0baddade03ebbba1d3a5614f05e9d995594a913/> open whole-commit diffs from tix history
  Make Enter on a history row display the selected commit against its active comparison parent. Reuse the existing file-diff preparation so attributes, binary handling, external diff commands, configured pagers, and the built-in viewer behave consistently with changed-path diffs.
  
  Prefix whole-commit output with the selected row identity and a Git-style diffstat in tree order. Show each changed path with its line total and a scaled additions/deletions graph, followed by the comparison parent, per-kind file totals, and aggregate line counts. Mirror the history mailmap and email display, and derive all line counts from the diff already being prepared.
  
  Show the summary and internal patch before per-path external diff drivers. Allow Enter to continue into those drivers while q or Escape returns directly to history.
- <csr-id-47e949735556738cecd83713dd449d010d8a173b/> correlate tix filesystem responses in diagnostics
  Assign a monotonically increasing response ID when the first actionable reference or relevant worktree notification arrives. Coalesce subsequent events under that ID until the existing debounce expires, and record batch counts, event-kind counts, rescans, and semantic triggers for HEAD, index, packed refs, loose refs, Git metadata, and worktree paths.
  
  Include up to sixteen deduplicated trigger paths and report how many additional unique paths were omitted. Recognize transaction lock files as the corresponding HEAD, index, or packed-refs trigger so the initiating Git operation remains clear.
  
  Carry response IDs through worktree invalidation, reference comparison, history refresh, lane computation, delayed status display, and history emphasis. Attribute every filesystem-caused presentation to all accumulated reasons, allowing multiple responses and phases to identify a single coalesced frame.
  
  Finish each response with its elapsed time, presentation count, and outcome, including superseded or interrupted emphasis and watcher failures. Keep keyboard and mouse redraws out of the trace except when they terminate an active filesystem emphasis.
  
  Preserve existing refresh and redraw behavior so diagnostics expose the current cause-and-effect chain without changing it. Cover trigger classification, batch coalescing, bounded path collection, rescans, new response IDs after debounce, and overlapping causes in one frame.
- <csr-id-4e60df723118f72b792791f7e7e917aef52f7f81/> emphasize tix filesystem history changes
  Present completed filesystem refreshes immediately instead of interpolating between terminal buffers. Briefly bold only new or replaced visible history rows, then settle to the ordinary target after 180ms.
  
  Match rows by commit ID first and tree ID second so amended messages and authors retain their visual identity while a new object ID is emphasized. Keep duplicate-tree matches in display order, and load tree IDs only for changed visible commit sequences through a fresh cacheless repository.
  
  Leave removals and unrelated branch replacements immediate because neither has a useful on-screen anchor. Make show-hidden, hide-hidden, manual refresh, worktree-only updates, navigation, and pane changes immediate as well.
  
  Do not block refreshes, redraws, or input while emphasis is active. Any interaction clears the temporary styling, and a subsequent filesystem refresh replaces it from the last logical target.
  
  Snapshot every distinct frame for reword and new-top-commit changes with insta. Omit unchanged hold ticks and document the cargo-insta review workflow.
- <csr-id-c193fdc52a318ee18d3446e9ec64decf2192a5e6/> persist tix diagnostics to OS log storage
  Write daily, non-ANSI tracing logs to the platform-standard application log directory so watcher and refresh failures can be diagnosed after the terminal UI exits. Keep seven days of logs and install the subscriber only for the calling thread so embedding tix cannot replace an application-wide tracing subscriber.
  
  Logging is best-effort: initialization failures are reported before terminal setup and do not prevent tix from starting.
- <csr-id-27a0a3c293bca62f59a9f5690289b0903d8eb0fd/> copy selected changed paths in tix
  Make the existing y shortcut copy the selected path when either changes block has focus. Preserve raw Git path bytes and retain commit-id copying when history has focus.
- <csr-id-bd3a6d0edde5c8701fe789dfc2bceaebf8b83a1a/> group tix history display shortcuts
  Collapse history presentation controls behind a `v view` prefix to keep the
  main status concise. Expand date, actor, mailmap, trailer, reference, and hidden
  history controls on demand while leaving alignment and overlay panes direct.
  
  Keep the display group open for consecutive presentation changes and collapse
  it after navigation or any other recognized command.
- <csr-id-2b2afd13d0274ed1b97d4d66bf615454c2dc247d/> coordinate tix overlay pane layout
  Lay out the commit message and change blocks within a shared overlay region so
  they no longer paint over each other. Reserve the commit message width first
  and let tree and worktree changes adapt within the remaining space.
  
  Delineate the commit message with a left border and move its title onto the
  first pane row while retaining its padding and scrolling status.
- <csr-id-cd79529ac0b0ffff1059efa17b5062b8a27d482c/> show the selected history row in tix
  Keep the live commit count in the history status bar while traversal, cancellation, and lane computation are active. Once the completed graph is displayed, replace it with a reverse row number for the current selection.
  
  Number displayed rows from the bottom so the oldest row is #1 and the top-most row is the total number of commits. Retain the commit count for empty histories where no row can be selected.
- <csr-id-be77515141960c7f2cbf0f17d80f45423e33efda/> navigate tix history with mouse scrolling
  Capture terminal mouse input while tix is active and restore it across screen transitions and exit. Map vertical wheel and trackpad events to history movement and horizontal events to the existing pan actions.
  
  Treat vertical scrolling over the history like repeated keyboard navigation: hide the changes blocks, retain the temporary fill repository, and restore both after the existing 75 ms idle window. Keep scrolling within a focused changes block visible, and ignore clicks, drags, and pointer movement.
  
  Apply every scroll event faithfully while rate-limiting redraws to the existing frame interval. This lets fast wheel bursts drain from the terminal queue without rendering and refilling the selected view after every event.
- <csr-id-5a7ed55d9c11fc1c69b1b1b487c0038b75afa7d8/> show tree and worktree changes together
  Show Tree and Worktree changes together by default and cycle c from Both to
  Tree to Hidden. Collect staged, unstaged, untracked, and conflicted paths with
  the cancellable status iterator, preserve Git-like ordering and colors, and
  reuse computed per-path line counts for summaries, selected rows, and the
  existing external or built-in diff pipeline.
  
  Watch the worktree and index only while needed, debounce updates for 75ms, and
  retain independent caches, selection, scrolling, and errors for both sources.
  Represent conflicts, submodules, unavailable diffs, and an enabled clean
  worktree without launching inappropriate pagers.
  
  Render both blocks over the full-height history, side by side when their
  condensed summaries fit and stacked otherwise. Join unequal borders, cap their
  height, keep history visible beside shorter blocks, and bound navigation above
  the top-most block so advancing scrolls history while the selected row stays
  fixed. Cycle focus in visual order and keep merge-parent controls on Tree.
- <csr-id-191c4a501ae9a1cc26cec39dbbcce2d1185e2b47/> show contextual information beside the tix selection
  Reserve space before the history selection tail for compact information about
  the selected commit. Reuse bright tree-change line counts, and for commits
  pointed to by refs show one deterministic upstream ahead/behind relation or a
  visible-ancestry count when hidden history exists.
  
  Resolve fetch tracking branches through gix, use commit-graph-aware counts,
  cache results by commit and upstream targets, invalidate them with reference
  or projected-history changes, and reuse the navigation repository and object
  cache during repeated movement.
  
  Keep blank margins around contextual information and the right-hand selection
  marker even when clipped. Clear the marker cell before applying inversion so
  row text is never inverted accidentally.
- <csr-id-b0d36b6a7c81b9f006388d32dae45eee995cb4f7/> refresh tix history when input references move
  Watch the repository reference stores with native filesystem notifications and extract every direct or symbolic reference used by the view and hidden revspecs. Re-evaluate notifications lazily: traversal-tip changes refresh history, while unrelated reference changes are ignored and visible decoration changes update without retraversal. Defer tip refreshes until the active traversal and lane computation finish, and retain Shift-R only as a fallback when a watcher cannot be established.
  
  Keep an append-only cache of discovered commit rows and their complete parent topology. Incremental walks stop at cached commits, decode only newly encountered ODB commits, and derive the current visible and hidden-boundary projection in memory without pruning commits that leave the view. Recompute lanes off-thread and atomically replace the rendered graph so the old frame and selection remain stable until the refreshed graph is ready.
  
  Reopen isolated repositories with a small object cache for incremental traversal, preserve notes refresh behavior for manual view toggles, and re-evaluate inline versus alternate-screen sizing after the projected history changes. Treat refs that disappear between filesystem enumeration and reading as transient, while continuing to report malformed or inaccessible refs. Add coverage for symbolic reference discovery, missing-ref races, and cached fast-forward, rewind, and restoration.
- <csr-id-f259b6017b0a158948ccb1208f542013fe334fdc/> enrich commit details in tix
  Show Git notes in history with a bright-purple [N] marker and render their
  contents before trailers in the commit view. Load notes lazily for visible
  commits through the repository notes platform and refresh them with the view.
  
  Make overflowing commit messages page-scrollable with PgUp/PgDn and Ctrl-b/
  Ctrl-f, clamp offsets when content changes, and show pane-specific navigation
  status only while scrolling is possible and the pane is focused. Give pane
  status bars a distinct background without changing the main status line.
- <csr-id-f6c1d5e006d6936c7ee3220d8e02c5da3ac14f09/> inspect tree changes in tix
  Add a default-open, focusable bottom panel for changed paths in the selected
  commit. Preserve diff order, summarize color-coded change kinds and line
  counts, support merge-parent cycling and path navigation, cap the panel at
  half the screen, and hide it during repeated history navigation. Distinguish
  inactive panels and history, expose focus feedback, and return with q/Escape.
  
  Compute line statistics in a temporary available-parallelism worker pool and
  use a short-lived cached repository for tree changes. Highlight compared
  parents, reuse computed line counts, and open selected file diffs through the
  built-in viewer or Git-compatible external diff and core.pager pipeline,
  preserving output from immediately closing pagers.
  
  Keep aligned metadata stable while panning and resizing panels. Avoid letting
  the default changes view force inline startup into the alternate screen, and
  delay empty loading frames to prevent scrollback residue and startup flashes.
  On exit, retain only the left selection marker in static frames, including
  when leaving an alternate screen, and let Ctrl-C terminate from any focus.
- <csr-id-2f50f983681ebced61140a1deb3f73115bb24f80/> clarify filtered history in tix
  Retain the selected commit when toggling hidden history, falling back to the
  top only when the commit is no longer present. Hide references together with
  ancestry so filtered rows remain visually aligned.
  
  Retain excluded parents directly connected to visible commits as dimmed,
  terminal-colored boundary rows that show where graph lanes terminate without
  restoring full hidden ancestry. Keep these rows outside selection, paging,
  Shift navigation, signature verification, and selection restoration.
- <csr-id-1d14fce933c500d0931a08a34e3535f092ddb404/> navigate merge ancestry with Shift in tix
- <csr-id-7cc4c195739151cb683e7628d93b7e28b965cf93/> present commit authorship in tix
  Improve attribution display while retaining access to complete actor identities.
  Treat every Assisted-by trailer value as an agent, toggle full actors and
  emails while hiding attribution comments, omit classified agent emails,
  italicize GitHub noreply actors, and group attribution keys whose displayed
  values are identical.
  
  Detect agent markers in commit messages and prefix generated commit titles
  with a bright-purple [A] marker shared with the Git notes marker.
- <csr-id-71273251c11aadb8dfef523eaa96f44362c1b885/> verify visible commit signatures in tix

### Bug Fixes

- <csr-id-75dca4fbe01cfbfa31625d41cd30be6548644576/> make tests portable to Windows
  Windows runners exposed platform-specific snapshot metadata and filenames, and could not let external editors replace open temporary files. Use portable snapshots and paths, close editor tempfiles before invoking PowerShell-backed replacement editors, and mark shell fixtures executable.
  
  Keep exact-byte and index tests deterministic by disabling automatic line-ending conversion only in their temporary repositories, removing the override before configuration snapshots. Identify the current linked worktree by its canonical per-worktree Git directory so undo and redo update its index when worktree paths have different representations.
- <csr-id-a7214c49209b9b22fe1892d19505e7bfff55bb71/> keep history position when changes shrink
  Allow a changes pane to push the selected history row upward without pulling it back down when a later pane needs less space. Keep explicit viewport panning bounded and cover the tall-to-short transition.
- <csr-id-b07cf5ee175c621e037de6e428551ab04d98043a/> keep linked worktrees clean across undo
  Recognize the current linked worktree through repository identity instead of lexical git-dir paths, so direct HEAD undo/redo transitions also update its index and files.
- <csr-id-8c25e9322e5b8c016c55d8666d25118abd558ea2/> show hidden bases for unborn branches
- <csr-id-4a4e718d0e8ed68082dcba3b50a32e70b2361bdf/> keep history paging on the cursor
  Restore cursor movement for plain page and Ctrl-page navigation in the history view. Reserve the Shift variants for panning the viewport without changing the selection.
- <csr-id-2d876ccf7f267a28c4d2b34a7e45fc23fdd992bf/> keep first travel inside visible history
  Infer the default hidden base for relative travel targets and exclude its boundary ancestry from navigation. This makes --to first select the oldest displayed commit above the base.
- <csr-id-e87b250a7d01702555b104889fe88610919cef9e/> keep time-travel animation on its path
  Animate only commits on the completed destination ancestry while still rewriting lazy sibling stacks. Defer time travel during lane computation so stale refresh results cannot displace the selection.
- <csr-id-884b6141cffbc58752bbc9f37efdd9779a8abf59/> make ref-tree paging move the cursor
  Make unshifted Page and Ctrl-page input move the ref-tree selection, while Shift variants pan the viewport without moving it. Keep mouse and history navigation unchanged, and update the ref-tree hints and specification.
- <csr-id-68abfcdb4b86feec6563ef30afbdaf63053b57a3/> retain history selection after time travel
  Restore the animation origin and its viewport row, and retain the mapped time-travel destination through refreshes.
  
  When a refresh no longer contains the selected object ID, match the displayed entry number within its visual base, then keep the nearest prior row before falling back to the top. Schedule refreshes when lazy finalization changes refs without producing a checkout notice.
- <csr-id-f49faf1998d91eb83faccc237fbc53200446c838/> avoid pins during rebase continuation
  Record externally amended conflict resolutions in the rewrite mapping and preserve that mapping across intermediate materialization. Use it for final continuation checkout so superseded resolution commits are recognized as rewritten instead of pinned as departures.
- <csr-id-2f7bde8628ae32fb05f1c2b97173d63a7c976598/> keep singleton history rows uncompressed
  Emit ordinary commit rows for one-member linear groups so compressed mode always saves vertical space.
  
  Keep multi-segment expansion and reset coverage with longer fixtures, and document the minimum segment size.
- <csr-id-0e8c249f051ccd8eb6806517f88e3cecae0ee17b/> finalize amended commits immediately
  Re-sign direct amend roots immediately so signed checked-out commits are never left pending. Keep reparented descendants lazy and cover the signed worktree fallback.
- <csr-id-1e6ed75804d01f9ab8dc2f6503fc3101daa1ee38/> align side-by-side change panes
  Give tree and worktree panes a shared maximum height so the shorter pane covers history rows beneath it instead of exposing title fragments during alignment changes.
- <csr-id-980ce79f458a5c874b51d3d15161d314598dfc06/> retain metadata and the final diagnostic frame
  Preserve every asynchronously loaded metadata field when lane computation replaces provisional rows, avoiding epoch dates and lost review state. Render --quit-on-finish inline on the normal screen after the completed frame so its result remains inspectable.
- <csr-id-3912b9e811d88b17aceb308a7b343b16cf9322a6/> preserve unaffected commits and invert selected rows
  Skip commit writing for final descendants whose effective parents did not change while retaining eager conflict detection for affected checkout history.
  
  Render every selected history row as one inversion through its title and remove the obsolete selection-tail state.
- <csr-id-c00b72c1c0cc6f667b8bdae784e0d69693a12021/> eagerly finalize empty rebased commits
  Finalize zero-delta commits as soon as their rewritten parent is final, and keep linked worktree indexes synchronized without touching worktree bytes.
- <csr-id-e4a4dd2eed64a1cf09220944ec234a4822fff7ff/> defer tree changes while scrolling
  Temporarily hide enabled changes panes during repeated history navigation and restore them after the existing idle deadline. Keep this debounce independent from the removed frame animation machinery.
- <csr-id-b7ad89079cf118379f5bdfafa6c5429c29690739/> distinguish off-worktree selections
  Keep the compact selection treatment for the current worktree, while reversing an off-worktree selection from the row start through its non-title metadata. Preserve an uninverted separator and title.
- <csr-id-a991892021d6638aa078f32787ef74c9e0befa1e/> keep commit titles beside selected notes
  Prefix the selected commit title with its highlighted note title and an unstyled separator instead of replacing the commit title.
- <csr-id-6c1eccc228cabfc384fe929a5ddb40becc0754c3/> resolve rewritten checkout conflicts eagerly
  Replay the affected checkout ancestry before committing history edits so forget, reword, insertion, review completion, and todo rebases surface conflicts immediately while unrelated branches remain lazy.
  
  Keep suspended conflicts transactional, recognize valid external conflict amendments, preserve undo bookkeeping, and leave normal history quit available during resolution.
- <csr-id-2ee1a55dfe28dbe73c2fc0a4f42035168b73b9a5/> call empty tree changes empty
- <csr-id-7fe620548af77e845d3421d56f3b40c8120c757c/> stop writing after leaving the alternate screen
- <csr-id-b73b40425fb1f2c07b991b2b07cd6ec8724282b5/> remove Tix UI animations
  Present history refreshes and time travel as complete frames so viewport-dependent alignment is not redrawn through intermediate layouts.
  
  Keep changes panes visible during navigation and make conflict markers steady, leaving Ratatui responsible for normal buffer diffing.
- <csr-id-32eb3ebdbf47ee93e60e5faaaa37fdbafb94ab8a/> avoid duplicate checkout when returning from Tix travel
  Reuse an available symbolic HEAD pin as the checkout target when returning to its branch, avoiding an intermediate detached checkout and its extra worktree traversal.
  
  Complete pending rebases using only the affected rewritten path so unrelated history cannot delay or block time travel.
- <csr-id-c9875ff71e1ba766604c7d503fae1e54b7cba20b/> keep Tix edits within the current history view
  Exclude obsolete commits retained by the append-only history cache from descendant and merge queries used by edits. Preserve the ordinary history scope across ref-tree refreshes that temporarily load foreign worktree tips.
- <csr-id-c326831070561f151554d27c64b2839e26baea7c/> stabilize Tix history gutter layout
- <csr-id-0d7b860866a71b5d987d10558527dc2f2bd1b29c/> preserve reword edits across concurrent amends
  Reload the active view after an editor returns and relocate the target by its full change ID. This preserves concurrent tree amendments while failing safely if the identity disappeared or became ambiguous.
- <csr-id-41c4e3332fce09b1c223eb5e9ff69d61c3906a67/> make Tix prefix menus switchable
  Reserve top-level prefix keys across every submenu, move stash into actions, and underline stack-insert at its actual shortcut.
- <csr-id-b6351386fac12089017b131ae51bcc520bef8edd/> preserve Tix history position across compression
  Preserve the selected entry viewport row while cycling between canonical and compressed projections, clamping only when the new history cannot keep it. Cover entering on a commit and leaving from a compressed segment.
- <csr-id-5e148e57172d6c5e0a9bf5224ee4da1c4d721a9a/> keep Tix history lanes stable across refreshes
  Rank refreshed first-parent descendants by their current displayed branch before lane computation, so advancing a tip does not swap independent lanes. Cover successive refreshes and compressed history.
- <csr-id-f75f93caadc42147cc33d3b175d81269c7719ef3/> keep ref-tree pins symbolic and connected
  Preserve selected symbolic ref names before peeling, and continue incremental refresh through cached ancestry when a pin makes it visible.
- <csr-id-8f11c13315f600138fe71f00c4dfc429a3a3b44b/> resolve tix change IDs only in visible history
  Exclude tracking-only graph nodes from reverse-hex change-ID resolution so command selectors match rendered history rows. Cover the duplicated-upstream case that made tix travel report false ambiguity.
- <csr-id-ee6fc7556594ba91e0ded5e823a9c3bfe824e631/> keep change panes behind prefix popups
  Keep pane content above the floating popup while extending each cleared overlay to its original bottom, so no history row shows through.
- <csr-id-ee62e414949a876677d211bbfd83f3641349e553/> keep tix popouts clear of messages
  Shift notices and pane status rows above visible prefix popouts, suppressing a popout only when a protected row has no space to move. Reverse only the title of an unselected HEAD row.
- <csr-id-5db2e5e416512833706fb81078ab7241f477fde9/> keep tix rebase editors complete
  Keep conflict previews armed while users navigate, center the conflicting row, require Enter or Escape, and absorb the resolved index before continuing.\n\nLoad metadata for the full editable todo scope and render commit/tree enrichment markers before signature state.
- <csr-id-271353a85935941bbeb5f5aac894c678dfc2b27b/> hide non-visible references from tix ref-tree
  The diagnostic ref-tree accepted hidden revisions while also adding every normal reference as a visible tip, so hiding a branch could leave the output unchanged. Filter hidden reference tips and labels in the diagnostic renderer, while retaining visible aliases that share their commit.
  
  Infer hidden local defaults from remote HEADs like tix show and rebase todo, with --no-auto-hide as the explicit opt-out. Interactive ref-tree behavior remains unchanged.
- <csr-id-ad9aeb49ef55742d83ce2955b876f21f85c6a2f6/> update history change IDs atomically
  Scan change IDs after lane computation and before publishing replacement rows. Keep the current projection metadata visible during refresh, then install rows and duplicate markers together.
- <csr-id-127d20a43d9b4ec9aa924f386f3a3cdfab5329fb/> distinguish lazy-rebased commits with grey markers
  Pending lazy-rebase commits previously used bright cyan, which could be confused with the blue unsigned state. Render them grey and document the palette distinction.
- <csr-id-363bbc303210aebf06aa65eaa1188b40e9bb246a/> limit change ID scans to filtered history views
  Lane completion previously started a full change-ID scan even for unrestricted histories, keeping large repositories busy after their graph was ready.
  
  Start the worker only when hidden tips are currently excluded, cancel it immediately on reload, and keep expanded or otherwise unrestricted views scan-free.
- <csr-id-4c81533baf90085cac84342b922c6e3ebb834ae7/> release startup repository before the TUI event loop
  Hidden-revision validation previously left its repository alive for the entire interactive session even though only detached revision and warning data were needed afterward.
  
  Confine validation to a helper whose return type cannot retain repository state, and document the startup lifetime boundary.
- <csr-id-7111ee31992fbc0e787812123ed136bce63d2296/> avoid redundant pins during conflict continuation
  Skip provisional departure pins when the destination already retains the mapped departure. Exercise two successive materialized conflicts and verify that continuation leaves no pins.
- <csr-id-7ad2b0ab349d1c361f899dcd537fe189e0fe1408/> persist rebase objects before writing continuation todos
  Flush candidate replay objects to the repository before formatting a conflict continuation, so generated short IDs resolve through the persistent ODB. Keep an empty object-memory transaction active until conflict materialization finishes.
- <csr-id-3b574c455943a060074fcfe16c1db4808a9ebfcf/> move the ref-tree cursor page-wise
  Full- and half-page keys previously panned only the ref-tree viewport, unlike the same navigation in history where selection advances.
  
  Choose the nearest selectable node at the requested vertical viewport distance and keep it visible. Page and Ctrl aliases share the behavior, while mouse scrolling and explicit Shift-direction panning remain cursor-independent.
- <csr-id-7cbddf6d717858a576790ebddf62298309028d59/> ignore unavailable tix diagnostic logs
  Diagnostic logging is optional, but command-line mutations previously failed when their platform log destination could not be opened. Interactive startup also emitted a warning for the same best-effort facility.
  
  Treat initialization failure as diagnostics being disabled. Both command-line and interactive operation now continue silently while successful initialization retains the existing daily tracing behavior.
- <csr-id-90ead856bf871ae2cd1c02fce9f66c980d57aa66/> align tix index divider with change kinds
  The staged-content divider was centered across the changes pane, which disconnected its index marker from the file-status rows it separates.
  
  Start the dimmed index label in the same column as path-kind letters and fill only the remaining width with the green rail. Clip the label in panes too narrow to show it completely.
- <csr-id-708abd263ede7aec489630c2053df5e9e696686b/> remove the tix enrichment gutter margin
  Enrichment markers included a trailing space in their shared text representation, separating them from the selection status in the TUI and from graph lanes in plain history output.
  
  Remove that embedded margin while retaining fixed-width gutter alignment for rows without markers, and assert direct adjacency for combined, note-only, and plain-output cases.
- <csr-id-901e69ee401dc5f8fe494860fb5ea1715ba1e00a/> keep empty tree changes visible
  Tree changes disappeared when their loaded diff had no parent, range, or paths, unlike the clean worktree block. Separate pane rendering from focusability so an available empty Tree block remains visible, reports clean, and stays out of Tab navigation.
- <csr-id-389492d6402a86693dd9ac362fd8b896e4f53bd9/> give reviews independent return pins
  Review startup reused any existing pin with the same target. Multiple reviews could therefore record one return ref, and finishing either review consumed the shared resource.
  
  Split out an always-create pin path and use it for review departures only. Ordinary time travel retains pin reuse, while each review now owns a return pin with an independent lifetime.
- <csr-id-9eabb28da88073489f5cc9b55b0dc042ac53120c/> retain direct pins while HEAD is attached
  Treat every ordinary worktree-local pin away from the current attached HEAD as a history tip. Previously, unrelated direct pins were filtered out until HEAD detached, which made a stashed review tree disappear after travelling back to its branch even though its departure pin still existed.
  
  Extend the review-boundary test through a fresh attached-HEAD snapshot and verify that returning consumes the retained pin and restores review state.
- <csr-id-088b825ba99fdb174bec729fd0136e7aa1b477a2/> omit redundant detached-worktree labels
  Suppress the current detached worktree’s textual `@directory` decoration in history rows because the graph marker already identifies HEAD with `@`.
  
  Keep foreign detached worktree labels, detached-worktree discovery, dirty-state display, and ref-tree decorations unchanged.
- <csr-id-3fe20e4036cbca2388b12d8717a44fd122d651bd/> keep selected ref-tree disks uninverted
  Preserve the selected reference label’s reverse-video emphasis while leaving its disk marker unchanged. This keeps the rounded rail visually stable and avoids turning ordinary referenced commit disks into filled selection blocks.
  
  Synthetic topology nodes have no reference label to carry that emphasis, so their selected disk remains inverted. Rendering assertions cover both styles and the ref-tree specification documents the distinction.
- <csr-id-77869c386e9f6c436b81a954dfd1e5560762b2bc/> keep materialized rebases visibly paused
  A todo rebase continuation previously lived only in the event loop after its conflict was checked out. Its instruction was a transient message, so filesystem redraws and navigation could hide the required Enter action while ordinary edits remained available to invalidate the retained plan.
  
  Mirror the continuation in application state and give it a persistent high-contrast footer that distinguishes unresolved and resolved indexes. Reserve history Enter for continuing and Escape for explicitly stopping without rollback, allow read-only inspection in the meantime, and reject repository-changing actions until the continuation is consumed.
- <csr-id-3527ceb1b64f72f95c33d02cd1694cf5184f3248/> keep the HEAD marker on review commits
  Review commits previously replaced the graph disc with a diamond before HEAD rendering was considered. This made a checked-out review look unlike every other checked-out commit and obscured the repository position.
  
  Keep graph markers solely responsible for signature and HEAD state. Render the review diamond as the first resource marker after the hash, ahead of pin and stash markers, so review identity remains prominent without competing with @.
- <csr-id-0b408dd2bd36cd61e41fe1c018c987042928580f/> let pins alone retain review history
  Review references served two unrelated purposes: they identified the commit being reviewed and also acted as unconditional traversal tips. Once review setup learned to preserve the departure through normal pins, the second role made review resources retain history independently of the standard pin lifecycle.
  
  Always create or reuse a departure pin, including when attached HEAD points directly at the reviewed commit, and store that pin in tix-review-return-to. Remove review refs from history tip and watched reference-chain construction while retaining their review decorations and lifecycle role.
  
  Capture symbolic return targets before peeling their pins so finishing and cancelling exact-tip reviews reliably reattach the original branch. Cover the separation between review resources and traversal tips and document pins as the sole retention mechanism.
- <csr-id-1e8c6f477d57ebeef893485f42e6f520745d42ab/> make deleting a review return to its departure
  Deleting a review commit removed its resource refs but left HEAD at the review base with the review checkout still present. In a narrow view this could leave no useful history visible and provided no complete cancellation path.
  
  Capture the recorded return action before the review resources are deleted, discard the tracked review checkout, and return through the same branch-and-pin machinery used by time travel. Detached reviews now preserve an exact-tip departure as a direct pin as well, so cancellation restores both attached and detached starting states and consumes the temporary pin.
  
  Cover both forms with a repository-state regression and document deletion of a review leaf as review cancellation.
- <csr-id-ccc48a488d11e46f3e4caadad3c7b6a8df4f5bc6/> return to the original checkout after reviews
  A review ref cannot simultaneously anchor a commit below the checked-out tip and remember the branch that should be restored. Using it symbolically worked only when the branch pointed directly at the reviewed commit, leaving descendant reviews detached after completion.
  
  Record the intended action as tix-review-return-to while keeping new review refs direct. Map that destination through review insertion, return through the standard time-travel checkout path, and remove the metadata from the finished commit. This also consumes the departure pin and keeps HEAD, index, and worktree synchronized with the rewritten branch tip.
  
  Continue accepting symbolic review refs created by older tix versions, and distinguish a completed review whose return checkout failed from an unapplied review.
- <csr-id-3f747ca40cb0da97f21f55f7607806117d92f2e3/> preserve the history tip when starting reviews
  Starting a review performed a private detached checkout instead of preserving the position being left. When the reviewed commit was below the checked-out tip and that tip was not otherwise part of the requested view, refreshing from the review ref made the descendant history disappear.
  
  Create or reuse the same worktree-local pins used by time travel before leaving HEAD. Attached departures use symbolic pins so they continue following their branch, detached departures use direct pins, and failed review setup removes only a pin created by that attempt.
  
  Keep the regression's descendant tip visible and document that review setup retains the departure independently of the review anchor.
- <csr-id-1a7f93398983d93343e06db57c718184e84fd6aa/> use the current committer for rewritten commits
  Rewording previously retained the selected commit's old or editor-provided committer while only some descendant rewrite paths installed the repository identity. Inserted, split, and review-related paths also depended on their callers remembering to update the actor before signing.
  
  Make the configured operation committer a required argument of the shared commit writer and assign it before signature handling. This gives every newly written rewrite the same current identity and date, ensures signatures cover those final fields, and leaves truly untouched objects alone. Reword templates still expose committer fields for context, but initialize them from repository configuration and cannot use them to override the write-time identity.
- <csr-id-25732f32471d4c3d4eb7f63484940d25ac247ffb/> accept Shift-2 for tix time travel
  Enhanced keyboard reporting is not consistent across terminals when the user types an at sign. Some report the resulting '@' character, while others preserve the physical '2' key and attach the Shift modifier. Tix previously recognized only the first form, making the documented shortcut inert in the latter terminals.
  
  Recognize Shift-2 alongside the direct at-sign event without restoring any global Shift tracking. Keep plain 2 and standalone Shift inert, and document both terminal encodings under the same @ action.
- <csr-id-5a7d01392831227f81fb77c914825b9e967086b9/> avoid pinning superseded tix checkout commits
  Todo checkout considered the pre-rewrite detached HEAD when preserving the departure. If that commit was rewritten into the selected successor, tix retained an obsolete pin beside the commit it actually checked out.
  
  Carry complete and conflicted rebase mappings into the shared checkout path and map the departure before deciding whether it needs a pin. Skip preservation when it maps to the destination, and otherwise retain only the rewritten identity that still anchors visible history.
- <csr-id-d0d6d321fd0e4e5cc551a62d77a54a1d327a6d2f/> preserve clean prefixes in tix rebases
  Applying a todo eagerly recreated every commit through `@`, even when the early picks and their parentage were unchanged. Large clean prefixes were needlessly re-signed, changed identity, and inflated rebase time.
  
  Map an unchanged, non-pending pick without squashes to itself when its planned parent is still its actual parent. Eager replay now starts at the first pending or structurally changed commit, while descendants and other stacks retain the established lazy-rebase behavior.
- <csr-id-cefb6d775d3e4548f891804f3c2e070d4b0b1a5c/> retain tix stashes across commit rewrites
  A commit stash is associated through the commit ID embedded in its ref name. Rewording or rebasing that commit otherwise orphaned the saved state under an ID that history no longer displayed.
  
  Prepare stash-ref moves from the rewrite map and include their forward and rollback edits in the same reference transaction as the history update. Reject drops, converging associations, malformed IDs, and occupied destinations before prepared objects or refs become observable.
- <csr-id-7f1788f3a886403a257e1a04b28b065f9f150c0a/> keep tix resource markers visible in history
  The pushpin was rendered as an ordinary reference decoration, so hiding refs also hid the evidence that a commit was preserving history. Resource state should not depend on the chosen ref-detail mode.
  
  Render pin state immediately after the hash, outside the ordinary decoration list, while continuing to collapse multiple pins and hide their internal names. The marker now remains visible in every reference mode and has a stable position beside other commit resources.
- <csr-id-6ad55212e444c4ee1790303cf5db2e2cc8d0bfce/> detect repeated tix character navigation
  The terminal enhancement requested repeat events, but printable `j` and `k` could still arrive through legacy character input without event types. Holding those keys therefore looked like isolated presses and recomputed the changes pane for every row.
  
  Request escape-code reporting for all keys together with event types and disambiguation. Printable navigation now participates in the existing repeat suppression path, matching page keys and restoring responsive held-key scrolling.
- <csr-id-e248933fdde76090a1857d45bd0e2b3e0e363686/> don't replay clean checkout ancestry in tix todos
  An unchanged todo became actionable when any visible fork contained a pending commit. A pending sibling could therefore force the clean `@` ancestry through needless cherry-picking and signing.
  
  Inspect only the first-parent path ending at the checkout marker when deciding whether the history editor must apply an unchanged document. Pending work on other forks remains visible and lazy, while explicit command-line apply keeps its intentional always-apply semantics.
- <csr-id-c9312dfc2034bcf75acd7f4c1de81bb251e42d4a/> center the initial HEAD selection in tix
  Startup selected the current worktree HEAD as soon as it appeared, but merely kept it visible at the viewport edge. When HEAD had descendants, the first frame concealed the surrounding history and made the detached position look like a tip.
  
  Retain the pending initial selection until the real viewport height is known, then center it with normal boundary clamping. Continue following HEAD while history streams unless the user navigates first, so startup reveals useful context without overriding interaction.
- <csr-id-c80117f289e2b1c259b815e746d83466a0ecbc9e/> show refs only once in tix rebase todos
  References had become first-class editable lines in rebase todos, but the display metadata copied from history still repeated the same decorations beside each commit. The duplicate presentation obscured which representation actually controlled ref movement.
  
  Format todo commit metadata without reference decorations in both TUI and CLI preparation. Standalone ref lines remain the sole editable source of ref placement, while dates, authors, attributions, and subjects retain the familiar history presentation.
- <csr-id-02561319a9309e487b19a723493dcb7b03d89aba/> explain when unchanged rebase todos apply
  Saving an unchanged rebase document can mean a true no-op, replay pending commits, update the base, or continue a materialized conflict. The generic opening comment gave no indication whether leaving the document untouched would mutate history.
  
  Generate a mode-specific first Markdown comment for every combination of base update and pending work, and a distinct continuation notice. Each explains the unchanged behavior and the common cancellation rule of emptying the file or removing the versioned state comment.
- <csr-id-5911366863499baf035f929946740ba29c63e868/> keep conflict-marker trees out of rebased commits
  Record the cherry-pick ours tree in suspended conflict commits while retaining the synthetic merge-result tree solely for materializing conflict markers and unmerged index stages. Reuse the existing two-tree worktree transition and roll it back if the final index write fails.
- <csr-id-a33c0749fb335df47c3aaa18fbdd0732ee77f04b/> emphasize tix review commits
  Replace the undersized star marker with a filled diamond whose visual weight matches ordinary commit discs while remaining distinct and one cell wide.
- <csr-id-de86482cdf1d0752dedf853405971803b74f0299/> keep in-memory rebase conflicts drawable
  Hide repository-backed changes and defer notes or message loading while a suspended conflict exists only in the rebase operation's object memory. Restore overlays as soon as the user accepts or cancels the preview.
- <csr-id-7069acc29fdeac2a43a50a63e119fef4f896c299/> make the tix information menu reachable
  Stop requesting and interpreting standalone Shift events, removing the held-Shift ancestry and author-preview mode that could intercept Shift-/ before it became ?. Accept both enhanced-keyboard encodings of that shortcut while preserving ordinary shifted commands.
  
  Keep all status actions following ? inside its expanded group through commit diff navigation, with quit alone outside the group. Update the behavioral specification and cover collapsed and expanded footer layouts.
- <csr-id-472d81e78ae7c84fef14b8b7158dfacaba84dfce/> place tix rebase state after todo help
- <csr-id-0f3eb475f6f68e159516e33048c14a6db194f1fa/> keep tix references at rewritten tips
- <csr-id-7ff44c80957261b602e9b46b3f209710e42be284/> time-travel through mixed pending tix history
- <csr-id-6cb2f3c4b4360b701ec403aa1956973d41279995/> keep pending tix rebases unsigned
- <csr-id-562fa1493cf58beaf5c9b2091fcba5b43435b2df/> keep rebased tix descendants visible
- <csr-id-43084549db74fd48b238d9a6d3891420810afd16/> materialize only selected pending ancestry in tix
  Treat empty signature fields as pending without attaching an original-parent marker to commits whose tree and parent are already final.
  
  Replay and sign only the ancestry through the time-travel destination while reparenting later descendants as lazy commits. Cover signed spill traversal, conflict handling, and the resulting history state.
- <csr-id-ac19c036d3168b1a9abc08ad7d1b648fa4aa6d65/> scope tix command edits to the visible history
  Build the amend and spill graph from the same default HEAD, pin, and review tips as the history view. Keep the all-reference graph for rebase primitives that intentionally rewrite multiple mutable lines, while preventing unrelated descendant merges from blocking HEAD-only command edits.
- <csr-id-41b3cbfb9afaae4f1dc684114934b8781a616005/> apply tix rebase updates from hidden anchors
  Resolve rebase todo anchor titles from the freshly opened repository instead
  of requiring the updated hidden tip to have a visible history row. This keeps
  the `(updated-base)` heading available for tips outside the displayed view and
  retains the same agent, notes, and subject markers as history titles.
  
  Treat `base != onto` as an actionable unchanged todo, just like pending lazy
  rebases. Rebase-update now applies when the user saves the generated document
  without editing its picks, because moving the fork point is itself the edit.
  
  Extend the update regression to use an unlisted, annotated hidden anchor, save
  the todo unchanged, execute the plan, and assert that the first rewritten
  commit is parented onto the new hidden tip. Update the tix specification to
  record this behavior.
- <csr-id-e20cd28bdf89cd1a454b4b981bd8faca5942ea1d/> replay pending commits from unchanged tix rebase todos
  Saving an unchanged rebase todo previously returned before planning, even when
  the listed commits carried deferred tree work. This left pending rebases in
  place despite an explicit request to replay the stack.
  
  Treat an unchanged todo as actionable when its scope contains pending commits,
  then run it through the ordinary todo plan so only the checked-out ancestry is
  eagerly cherry-picked and other forks remain lazy.
  
  Use tix-rebase-parent as the sole pending marker, including a hash-kind-specific
  null object ID for roots, and preserve the originally recorded parent across
  additional lazy rewrites so later replay applies the intended delta.
  
  Document and test unchanged replay, pending roots, marker-driven display, and
  the resulting conflict snapshot.
- <csr-id-a619ba6c6941b6740c20d1b6f1ebf530c5f6b073/> preserve and expose suspended tix conflicts
  Enhanced keyboard reporting emits a release event after the key press that
  starts time travel. A pending lazy rebase can suspend on a cherry-pick
  conflict, but the release was treated as the next user action and immediately
  discarded that state. The red conflict marker and its checkout instruction
  therefore disappeared before the user could respond.
  
  Distinguish actionable key presses and repeats from key releases so conflicts
  remain visible until Enter accepts them or another key explicitly cancels.
  Emit a prominent warning when a rebase suspends and record acceptance,
  cancellation, or checkout failure to make the conflict lifecycle clear in
  diagnostic logs.
  
  Document the input and diagnostic boundary and cover press, repeat, and release
  events.
- <csr-id-31cafb87606a7a34c6cd89d40ff967a8d1009607/> keep tix review tips private to their worktree
  Store time-travel pins under the Git worktree-private refs namespace and include every valid private pin while HEAD is detached. This keeps sibling review forks visible without leaking pins between tix instances in other worktrees.
  
  Leave legacy shared pins untouched and ignored, and teach reference watching and regression coverage about private pin isolation.
- <csr-id-46c243fd075e0a9d7a9167c7308c938ce04618db/> retain tix selection across commit rewrites
  Carry the successor ID returned by reword, create, split, amend, spill, and time-travel operations through the asynchronous history refresh instead of selecting the newest row.
  
  Follow external rewrites when the selected commit is HEAD or a stable reference such as a StGit patch ref moves to its successor. Preserve the prior commit ID for ordinary refreshes and fall back only when no successor remains visible.
  
  Document the selection identity rules and cover edit, HEAD, and reference-based successor tracking.
- <csr-id-07f62618cac73bf7758727120b3bc064e0aba4de/> ignore non-commit refs when editing HEAD
  Build the edit rebase graph only from refs whose direct targets are commits. This keeps tree refs such as Codex checkpoints from being passed to the commit traversal while preserving normal branches, patch refs, pins, and detached HEAD.
- <csr-id-3659d06a1ead201e26da29981a2a2e4eda841f43/> retain history selection across filesystem refreshes
  Preserve the selected commit by object ID when reference notifications refresh the visible history. Fall back to the first selectable row only when that commit is no longer visible, while keeping explicit edit operations free to request their new top commit.
- <csr-id-018a20337eeee11aade6c986b6dbcb2e805baae4/> recover tix before processing filesystem events
  Treat the event-loop head as the repository-lifecycle boundary because the linked worktree and process working directory may disappear while terminal or filesystem input is pending. Recover to the lexically normalized common repository before watcher handling, cache invalidation, or redraw can open a short-lived fill repository.
  
  Switch the surviving common repository to bare mode, discard worktree-only watchers, caches and diff workers, rebuild reference watching, and schedule history refresh from the surviving graph. If a repository vanishes in the narrow interval before reference inspection, return to the boundary instead of aborting.
  
  Document the lifecycle invariant for future event-loop work and extend the isolated recovery regression to cover disappearance during event processing.
- <csr-id-df4bef9915a2c894aba443aed47d0988698ae5fe/> ignore incomplete Git lock notifications in tix
  Ignore filesystem batches that only create, write, or remove Git lock files. Keep completed rename notifications actionable even when a backend reports only the lock path, and keep events naming the actual index, HEAD, or reference target, so atomic updates still refresh reliably without read-only Git commands causing needless history and status work.
  
  Label an empty worktree changes block as clean in green so its otherwise empty status remains explicit.
- <csr-id-f9d9990452f4fa3519828f62c3782193e17a9ed7/> avoid watching ignored tix worktree directories
  Use gix directory walking to register non-recursive watches only for directories that Git status would traverse. This prevents ignored build output such as target/ from repeatedly invalidating and recomputing an unchanged worktree status.
  
  Refresh the directory watch set when directory topology, ignore rules, or the index changes, while retaining only paths and native watcher handles between refreshes.
- <csr-id-965f604546a31ae5849a85e5cacb1dc11b3144df/> refresh tix after reference transactions
  Wait for a short quiet period after filesystem notifications before reading traversal tips, so multi-step ref updates are observed after their final rename instead of at the temporary lock-file event. This makes newly created or pushed commits appear automatically. Keep Shift+R available as an unconditional explicit refresh, and cover loose-ref notification delivery with a real watcher test.
- <csr-id-bb01e9a7fa3a771abd67ad2475f6c685cc14b9c4/> delay background refresh status
  Keep the completed history footer stable for the first 500 ms of filesystem-triggered and manual refreshes. Reveal loading or computing state only when the combined traversal and lane work remains active beyond that threshold.
  
  Initial history loading keeps its immediate progress behavior, and the existing event-loop deadline mechanism provides the delayed redraw without polling.
- <csr-id-e33c30061cb99ff34497edec8957bd9dc8e93699/> retain history selection for worktree-only changes
  Decide whether a filesystem-triggered history refresh selects the top row only after comparing the watched traversal refs. Index and worktree notifications may still invalidate status data, but no longer move the history selection when the view and hidden refs are unchanged.
  
  Also avoid marking an already-running refresh for top selection before the pending notification has been classified.
- <csr-id-a638caacc44fedfe09fb7b372517f570ef1a4a30/> keep mouse navigation responsive in large tix histories
  Avoid scanning every history row when no failed signature state needs resetting, and coalesce queued vertical mouse-scroll events into a single bounded selection move. This keeps terminal momentum from monopolizing the event loop on million-commit histories while preserving the total requested movement.
- <csr-id-8b0a4583105ecbb6b4cf92aa62b7230d4537da73/> keep tix ancestry comparisons in its cached graph
  Replace the main history rev-walk with a traversal that retains detached parent, generation, and commit-time data while streaming visible rows. Reverse-index local branches and, when their visible target is encountered, resolve configured upstreams and schedule both sides of each tracking relationship as internal-only traversal tips.
  
  Computing both sides through hidden frontiers ensures ahead/behind painting always sees complete ancestry. Compute ahead/behind and hidden-history counts with a bounded two-color paint over this in-memory graph instead of opening a repository and traversing object history whenever the selection changes. Cache completed relationships and preserve shallow, hidden-boundary, commit-graph, and deferred-metadata behavior.
  
  Move the graph through filesystem refresh workers and stop new walks at any complete cached ancestry, including upstream-only history. Give explicit hidden-history expansion its own traversal state so topology-only cached commits become display rows until already-materialized ancestry is reached, without adding commits reachable only from a hidden tip.
  
  This lets ref changes append to the existing graph without retraversing known commits, makes show-hidden restore the original view, and still drops every repository and commit-graph handle when its worker finishes.
- <csr-id-637f7a705cab6c945fa28dc0d8a0a3068da1a0aa/> release idle tix repository handles
  Remove the long-lived view repository and notes platform from the event loop because both retained object database pack handles while tix was idle. Open repositories only for bounded view population and watcher setup, then retain detached mailmap, note, and reference data.
  
  Document repository lifetime as a local gix-tix invariant so future panes and platforms do not accidentally reintroduce persistent repository ownership.
- <csr-id-a58a2e5e764a2b646e2685f355dc1612931d2e28/> retain changed-path selection across refreshes
  Preserve the selected path and its relative viewport position when filesystem notifications reload tree or worktree changes. Fall back to the previous numeric position, clamped by layout, only when the selected path disappeared.
- <csr-id-3bc22e4908239a6591161969ac22cf382fe4f13a/> reliably refresh tix after repository changes
  Start worktree observation whenever the default combined changes view is active, including at startup, so edits made before cycling the panel are not missed. Treat ref events as potential worktree-status changes as well, which covers checked-out branch movement changing both HEAD and the index/worktree comparison.
  
  Bound notification batches and use a fixed 75ms coalescing window so event storms cannot starve terminal input. Honor backend rescan requests, retain the native event-driven design, and retry failed ref or worktree watchers every five seconds while they are needed.
  
  Add diagnostic tracing around watcher roots, event decisions, cache invalidation, snapshot comparisons, refresh workers, retries, and worktree-removal recovery.
- <csr-id-5dfc82cbd0128c8be17acb0cc306d1dd22d9793e/> select the newest tix row after watched refs change
  Filesystem-driven reference updates can insert or replace traversal tips, so a
  preserved selection may leave the refreshed view positioned in stale context.
  Track the refresh origin through asynchronous traversal and lane computation,
  then select the first selectable row only for watched-reference refreshes.
  Manual and visibility reloads continue preserving their selection.
- <csr-id-2c2ed16582fab47bb376b16bb7f13af567d1f18e/> keep tix open after its worktree is removed
  A deleted linked worktree invalidates the per-worktree Git directory watched by tix, even on systems where the process current directory still resolves. Normalize the common repository path lexically at startup so it no longer traverses the removable .git/worktrees/<name> directory.
  
  Recover through the common repository both when a running view observes removal and when the worktree is already gone between repository discovery and the initial history metadata open. In the startup case, replace the stale traversal repository before any frame is retained, so the view starts directly from the common repository without attempting an animation from unavailable state.
  
  Move into the common directory and reopen it with core.bare enabled, then restart reference watching there so history remains live. Drop worktree-derived state during runtime recovery and keep the changes view limited to tree changes. Temporary repositories and diff workers retain the bare mode, and the line-diff pool avoids creating worktree resources even when gix still retains an inferred main-worktree path internally.
  
  Show successful recovery in the main status line until the next user action. If changing into or opening the common repository fails, restore the terminal and return the contextual error instead of silently quitting.

### Performance

- <csr-id-cad0ae874d55e0590115cd8509af36d6c95dcd4a/> refresh worktree state incrementally
- <csr-id-56b1bbf4de376632a4836228b7456c4d2449c379/> avoid status refreshes for unrelated refs
  Keep cached worktree status when a reference event leaves the logical HEAD referent and target unchanged. Let the worktree watcher exclusively handle index events so they don't also trigger history work.
- <csr-id-fdd92c920780e3d610786ff35775ae6c1ed865ca/> retire idle line-diff workers
  Open one repository per lazily activated worker set and share it among thread-local worker handles. Retain the workers for ten seconds after a completed batch, then wake the event loop to join the pool and release its repository resources. Rebuild diff platforms for each batch so retained repositories do not preserve stale diff state.
- <csr-id-5ebfbc413bd38cd8f7be35a6a649359526374ca8/> cache recently viewed tree changes
  Keep a bounded MRU of immutable commit and merge-parent diff results while the changes view is open. Reuse changed paths, detached diff resources, and computed line counts when revisiting history without retaining unbounded data.
  
  Worktree changes remain separately cached and invalidated by filesystem notifications.
- <csr-id-c8c38721c75dd523b92a439f5aa99b9f0bbba442/> compact tix history storage
  Store persistent ancestry once as index-addressed commits with flat u32 parent edges instead of repeating object IDs in cached parent lists. Use compact vector walk state for refresh and ahead/behind calculations, and share immutable display rows between the active view, append-only cache, and lane worker.
  
  Keep lane-local parent pruning out of the append-only cache so later view projections retain off-screen ancestry needed for expansion.
  
  This preserves fast incremental refreshes and navigation while reducing peak memory on the 1.35-million-commit Linux history from 1.45 GB to 796 MB, with startup changing from 3.35s to 3.49s.

### Changed (BREAKING)

- <csr-id-17ce36794d2e19d6b12382caded2c34a0a114e74/> forget commits without confirmation
  Execute the forget action immediately when the selected commit is eligible. Remove the obsolete confirmation state and prompt, and update the behavioral specification.
- <csr-id-9941554c92aca5e360353ae74a90002a280c7a0d/> merge commit shortcuts into actions
  Replace the separate commit prefix with a two-line actions menu. Keep general action keys stable and move new-empty and spill to a n and a l.
- <csr-id-cfe26ba3a0362a48002439897dbc4474fa8429bd/> replace tix forkpoint with attach and fork
  Rename the ref-only forkpoint action to attach at a h. Restore a f as an independent commit fork that reuses new-commit preparation, preserves enrichments, pins the new leaf atomically, and travels to it without rewriting the source stack.
- <csr-id-dbef92a6135e353f1ec84503440c0dd489ef9c77/> reorganize TUI commit and action prefixes
  Use c for commit-producing and commit-editing operations, and move review and squash into a separate a actions group. Scope the changes toggle to the information prefix and remove the obsolete independent fork-commit action and its unused implementation.
- <csr-id-b17e3139d5e798508544d74fb4e6ee38de33b107/> restore standard help flags
  Tix previously reserved -h for --hide and manually restored only long help on selected parsers. Leaf commands such as reword consequently treated --help as their required revision instead of displaying usage.
  
  Let Clap provide -h/--help for every standalone command, and move the repeatable hide option to -x/--hide consistently. Remove the custom help fields and cover every command path with parser tests.
- <csr-id-af062fab60816d0905f7297dd6bbd03d40ced45b/> orient tix rebase todos bottom-to-top
  History grows upward from older commits, while rebase todos previously presented and interpreted stacks in the opposite direction. This made visual comparison and editing unnecessarily disorienting.
  
  Render the complete editable plan in reverse and parse it bottom-to-top, including squash and reference placement. Replace fork headings with centered content-width separators, and advance the embedded state marker to v2 so saved v1 documents cannot be misinterpreted.
- <csr-id-b83758dec85c5dbce45f6e8b7a97906d2bdf1415/> always include worktrees in ref-tree traversal
  Remove the opt-in worktree flags from both the interactive and diagnostic commands. Entering the interactive ref-tree now expands the persistent graph with every known worktree HEAD and remembered branch tip, while projecting the history rows from their original tips so the history view remains scoped.
  
  The standalone ref-tree uses the same automatic worktree traversal. Existing cached commits and refresh workers are reused so expansion stays asynchronous and does not introduce a second graph.
- <csr-id-5e5c227b5296b6dba0ac858e6b67981c6f254f2c/> make existing HEAD attachment implicit in tix todos
  Generated todos marked the currently attached branch with `@`, making unchanged checkout state look like an explicit ref edit. Removing or moving that marker also overloaded detachment, deletion, and checkout selection in ways that were difficult to reason about.
  
  Record the attached local branch in versioned todo state and render it as an ordinary ref. Preserve attachment automatically while that ref remains at the `@` command; reserve an explicit `@ref` for requesting or enforcing attachment, and validate that it is one editable local branch at the selected result.
- <csr-id-ab03c098a8f4908c7c5dd6bebbbcb212f570b027/> promote tix head edits to top-level commands
  Replace the standalone manual parser with one Clap-derived command platform. Keep bare tix launching the history view, expose amend and spill directly, retain literal command-name revisions after --, and document that the experimental interface does not carry compatibility shims.
- <csr-id-ef93be6d4e938b500cfb22cd468a19187ab9d8da/> remove gix tix screen selection
  Remove the plumbing CLI screen-mode option now that the interactive history always owns the alternate screen. The automatic and half-screen modes depended on inline rendering behavior that is being retired from gix-tix.
  
  Stop accepting --screen for gix tix and its aliases, and remove the mode validation and translation into gix-tix. Construct the reduced gix-tix options directly from the remaining quit and hidden-revision arguments. Keep a command-line regression assertion so the removed option cannot silently return as an ignored argument.
- <csr-id-0b7c1e900460868b42e6e5c83b3dd2f681478ac3/> always run tix in the alternate screen
  Make the alternate screen the only terminal lifecycle for tix. Retain the legacy Screen option temporarily as an ignored compatibility field so workspace consumers continue to compile; the following change removes the public selection API and adapts them.
  
  Delete the preliminary screen-size revision walk, inline height prediction, half-screen sizing, runtime transitions between terminal surfaces, inline resize handling, and the reduced static exit frame. Keep the existing alternate-screen rendering, external pager suspension, input setup, refresh animation, and terminal restoration paths unchanged.

### Other (BREAKING)

- <csr-id-307b7fa7485738525436a26d7a40fa7d8be9b385/> call the tix reference view ref-tree
  Rename the experimental reference projection to ref-tree across the command line, terminal UI, specification, module, actions, helpers, and tests. The diagnostic command is now tix ref-tree, while plain tree remains reserved for Git tree objects and diffs.
  
  Do not retain a command alias: the old word is parsed only as an ordinary revision, preserving the existing ability to inspect a branch named tree.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 286 commits contributed to the release over the course of 1 calendar day.
- 2 days passed between releases.
- 266 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-packetline v0.22.2, gix-worktree-stream v0.36.1, gix-archive v0.36.1, gix-diff v0.67.1, gix-blame v0.17.1, gix-dir v0.29.1, gix-mailmap v0.34.1, gix-revision v0.49.1, gix-merge v0.20.1, gix-negotiate v0.35.1, gix-note v0.1.1, gix-pack v0.74.2, gix-macros v0.1.6, gix-refspec v0.45.1, gix-transport v0.59.1, gix-protocol v0.65.1, gix-status v0.34.1, gix-worktree-state v0.34.1, gix v0.87.1, gix-fsck v0.25.1, gitoxide-core v0.61.1, gix-tix v0.3.0, gitoxide v0.58.0, safety bump gitoxide v0.58.0 ([`3ebca8b`](https://github.com/GitoxideLabs/gitoxide/commit/3ebca8b66017ab2dd02a38f75f78f485bee1ded8))
  - Merge pull request #2842 from GitoxideLabs/tix-improvements ([`fbebed7`](https://github.com/GitoxideLabs/gitoxide/commit/fbebed746e296be64d5607e0a75b5a4e08cf4413))
  - Make tests portable to Windows ([`75dca4f`](https://github.com/GitoxideLabs/gitoxide/commit/75dca4fbe01cfbfa31625d41cd30be6548644576))
  - Peel commits from collapsed history ([`b726843`](https://github.com/GitoxideLabs/gitoxide/commit/b72684362014c96b0b6f57a94a1436de1476736e))
  - Document provisional agent commits ([`bfd395d`](https://github.com/GitoxideLabs/gitoxide/commit/bfd395dcd09150f7f7ac0edf6ebde168f30d748b))
  - Off-changelog rename `note::Platform::add_to_ref()` to `::replace_at_ref()` ([`2c8ddd4`](https://github.com/GitoxideLabs/gitoxide/commit/2c8ddd405bf9b3ca44743900972c99a4ddfe87c5))
  - Spill individual paths from the CLI ([`480fb0a`](https://github.com/GitoxideLabs/gitoxide/commit/480fb0adf6241af320b2060eac11280f77fffddd))
  - Use direct fundamental-type comparisons in tests ([`83d3896`](https://github.com/GitoxideLabs/gitoxide/commit/83d3896d88f6378bc255c72ae233fe8f6d7b1b91))
  - Keep history position when changes shrink ([`a7214c4`](https://github.com/GitoxideLabs/gitoxide/commit/a7214c49209b9b22fe1892d19505e7bfff55bb71))
  - Forget commits without confirmation ([`17ce367`](https://github.com/GitoxideLabs/gitoxide/commit/17ce36794d2e19d6b12382caded2c34a0a114e74))
  - Add a fuzzy command menu ([`560d81f`](https://github.com/GitoxideLabs/gitoxide/commit/560d81fe2a1e6d05484606bef5e4a8243ead538a))
  - Keep linked worktrees clean across undo ([`b07cf5e`](https://github.com/GitoxideLabs/gitoxide/commit/b07cf5ee175c621e037de6e428551ab04d98043a))
  - Refresh worktree state incrementally ([`cad0ae8`](https://github.com/GitoxideLabs/gitoxide/commit/cad0ae874d55e0590115cd8509af36d6c95dcd4a))
  - Avoid status refreshes for unrelated refs ([`56b1bbf`](https://github.com/GitoxideLabs/gitoxide/commit/56b1bbf4de376632a4836228b7456c4d2449c379))
  - Show hidden bases for unborn branches ([`8c25e93`](https://github.com/GitoxideLabs/gitoxide/commit/8c25e9322e5b8c016c55d8666d25118abd558ea2))
  - Copy-insert pasted commits ([`42c8999`](https://github.com/GitoxideLabs/gitoxide/commit/42c89992cf7313f910ef275eeff0909e81f44b20))
  - Merge commit shortcuts into actions ([`9941554`](https://github.com/GitoxideLabs/gitoxide/commit/9941554c92aca5e360353ae74a90002a280c7a0d))
  - Show progress during stack edits ([`b7abf00`](https://github.com/GitoxideLabs/gitoxide/commit/b7abf00018181166d603685d9a59d0c711c535bc))
  - Keep history paging on the cursor ([`4a4e718`](https://github.com/GitoxideLabs/gitoxide/commit/4a4e718d0e8ed68082dcba3b50a32e70b2361bdf))
  - Keep first travel inside visible history ([`2d876cc`](https://github.com/GitoxideLabs/gitoxide/commit/2d876ccf7f267a28c4d2b34a7e45fc23fdd992bf))
  - Keep time-travel animation on its path ([`e87b250`](https://github.com/GitoxideLabs/gitoxide/commit/e87b250a7d01702555b104889fe88610919cef9e))
  - Make ref-tree paging move the cursor ([`884b614`](https://github.com/GitoxideLabs/gitoxide/commit/884b6141cffbc58752bbc9f37efdd9779a8abf59))
  - Retain history selection after time travel ([`68abfcd`](https://github.com/GitoxideLabs/gitoxide/commit/68abfcdb4b86feec6563ef30afbdaf63053b57a3))
  - Avoid pins during rebase continuation ([`f49faf1`](https://github.com/GitoxideLabs/gitoxide/commit/f49faf1998d91eb83faccc237fbc53200446c838))
  - Retire idle line-diff workers ([`fdd92c9`](https://github.com/GitoxideLabs/gitoxide/commit/fdd92c920780e3d610786ff35775ae6c1ed865ca))
  - Add no-alt-screen diagnostics ([`0a0cef8`](https://github.com/GitoxideLabs/gitoxide/commit/0a0cef8d1e807452d0a3adf8d95d8fa47844816a))
  - Add momentary topological navigation ([`502423b`](https://github.com/GitoxideLabs/gitoxide/commit/502423b1542440793da481bd0645f74dc219977a))
  - Keep singleton history rows uncompressed ([`2f7bde8`](https://github.com/GitoxideLabs/gitoxide/commit/2f7bde8628ae32fb05f1c2b97173d63a7c976598))
  - Restore paged time-travel animation ([`2b33888`](https://github.com/GitoxideLabs/gitoxide/commit/2b338883a2daf48cf391db10abc6bfee847e0041))
  - Finalize amended commits immediately ([`0e8c249`](https://github.com/GitoxideLabs/gitoxide/commit/0e8c249f051ccd8eb6806517f88e3cecae0ee17b))
  - Align side-by-side change panes ([`1e6ed75`](https://github.com/GitoxideLabs/gitoxide/commit/1e6ed75804d01f9ab8dc2f6503fc3101daa1ee38))
  - Replay diagnostic navigation inputs ([`b6096cf`](https://github.com/GitoxideLabs/gitoxide/commit/b6096cf525412640b0d54272be2dfb4e464f3e9c))
  - Retain metadata and the final diagnostic frame ([`980ce79`](https://github.com/GitoxideLabs/gitoxide/commit/980ce79f458a5c874b51d3d15161d314598dfc06))
  - Preserve unaffected commits and invert selected rows ([`3912b9e`](https://github.com/GitoxideLabs/gitoxide/commit/3912b9e811d88b17aceb308a7b343b16cf9322a6))
  - Eagerly finalize empty rebased commits ([`c00b72c`](https://github.com/GitoxideLabs/gitoxide/commit/c00b72c1c0cc6f667b8bdae784e0d69693a12021))
  - Defer tree changes while scrolling ([`e4a4dd2`](https://github.com/GitoxideLabs/gitoxide/commit/e4a4dd2eed64a1cf09220944ec234a4822fff7ff))
  - Distinguish off-worktree selections ([`b7ad890`](https://github.com/GitoxideLabs/gitoxide/commit/b7ad89079cf118379f5bdfafa6c5429c29690739))
  - Keep commit titles beside selected notes ([`a991892`](https://github.com/GitoxideLabs/gitoxide/commit/a991892021d6638aa078f32787ef74c9e0befa1e))
  - Resolve rewritten checkout conflicts eagerly ([`6c1eccc`](https://github.com/GitoxideLabs/gitoxide/commit/6c1eccc228cabfc384fe929a5ddb40becc0754c3))
  - Call empty tree changes empty ([`2ee1a55`](https://github.com/GitoxideLabs/gitoxide/commit/2ee1a55dfe28dbe73c2fc0a4f42035168b73b9a5))
  - Stop writing after leaving the alternate screen ([`7fe6205`](https://github.com/GitoxideLabs/gitoxide/commit/7fe620548af77e845d3421d56f3b40c8120c757c))
  - Add copy-insert command ([`f50bba8`](https://github.com/GitoxideLabs/gitoxide/commit/f50bba83ace8dcc1c84c1168751d85ce626cdfad))
  - Add tix admin clear-undo ([`9ad195f`](https://github.com/GitoxideLabs/gitoxide/commit/9ad195fa7166c607395c0bc23d3cb17d363291c7))
  - Remove Tix UI animations ([`b73b404`](https://github.com/GitoxideLabs/gitoxide/commit/b73b40425fb1f2c07b991b2b07cd6ec8724282b5))
  - Avoid duplicate checkout when returning from Tix travel ([`32eb3eb`](https://github.com/GitoxideLabs/gitoxide/commit/32eb3ebdbf47ee93e60e5faaaa37fdbafb94ab8a))
  - Keep Tix edits within the current history view ([`c9875ff`](https://github.com/GitoxideLabs/gitoxide/commit/c9875ff71e1ba766604c7d503fae1e54b7cba20b))
  - Stabilize Tix history gutter layout ([`c326831`](https://github.com/GitoxideLabs/gitoxide/commit/c326831070561f151554d27c64b2839e26baea7c))
  - Preserve reword edits across concurrent amends ([`0d7b860`](https://github.com/GitoxideLabs/gitoxide/commit/0d7b860866a71b5d987d10558527dc2f2bd1b29c))
  - Make Tix prefix menus switchable ([`41c4e33`](https://github.com/GitoxideLabs/gitoxide/commit/41c4e3332fce09b1c223eb5e9ff69d61c3906a67))
  - Add ref-backed undo and redo ([`0579a7b`](https://github.com/GitoxideLabs/gitoxide/commit/0579a7b0337cbbb128682e72e841433c73598e2a))
  - Preserve Tix history position across compression ([`b635138`](https://github.com/GitoxideLabs/gitoxide/commit/b6351386fac12089017b131ae51bcc520bef8edd))
  - Keep Tix history lanes stable across refreshes ([`5e148e5`](https://github.com/GitoxideLabs/gitoxide/commit/5e148e57172d6c5e0a9bf5224ee4da1c4d721a9a))
  - Make compressed Tix history interactive ([`abb9ce7`](https://github.com/GitoxideLabs/gitoxide/commit/abb9ce7180664c1d77792c2f426fadea685b6c1f))
  - Keep ref-tree pins symbolic and connected ([`f75f93c`](https://github.com/GitoxideLabs/gitoxide/commit/f75f93caadc42147cc33d3b175d81269c7719ef3))
  - Add a compressed Tix history view ([`ec71813`](https://github.com/GitoxideLabs/gitoxide/commit/ec71813dfeb5fad1f965e51e1cdb8b3adb60f8a9))
  - Resolve tix change IDs only in visible history ([`8f11c13`](https://github.com/GitoxideLabs/gitoxide/commit/8f11c13315f600138fe71f00c4dfc429a3a3b44b))
  - Keep change panes behind prefix popups ([`ee6fc75`](https://github.com/GitoxideLabs/gitoxide/commit/ee6fc7556594ba91e0ded5e823a9c3bfe824e631))
  - Add relative tix travel destinations ([`8636739`](https://github.com/GitoxideLabs/gitoxide/commit/8636739abeff3ff1ecd29936e3756d46bc443859))
  - Highlight foreign worktree heads in tix ([`8a90092`](https://github.com/GitoxideLabs/gitoxide/commit/8a900927885081fb504550bc957c18abe0ca107e))
  - Replace tix forkpoint with attach and fork ([`cfe26ba`](https://github.com/GitoxideLabs/gitoxide/commit/cfe26ba3a0362a48002439897dbc4474fa8429bd))
  - Show dirty HEAD with 🫟 ([`acc2569`](https://github.com/GitoxideLabs/gitoxide/commit/acc25697211ff829cc71f6a4a47e868b08d6a2a9))
  - Add copy-insert to tix ([`f7b4ae0`](https://github.com/GitoxideLabs/gitoxide/commit/f7b4ae0f1f3ae37a91080da2602fd2ed72f37757))
  - Keep tix popouts clear of messages ([`ee62e41`](https://github.com/GitoxideLabs/gitoxide/commit/ee62e414949a876677d211bbfd83f3641349e553))
  - Keep tix rebase editors complete ([`5db2e5e`](https://github.com/GitoxideLabs/gitoxide/commit/5db2e5e416512833706fb81078ab7241f477fde9))
  - Add cherry-move-stack to tix ([`b05b547`](https://github.com/GitoxideLabs/gitoxide/commit/b05b54762c7e4fdb5ce14be9690ef68bb1d98578))
  - Show prefix actions in floating menus ([`3f3d5c3`](https://github.com/GitoxideLabs/gitoxide/commit/3f3d5c30058a00d534f105a3990e87e7a8dda41c))
  - Add enrich subcommands ([`7fc36ab`](https://github.com/GitoxideLabs/gitoxide/commit/7fc36ab141b848a26941915300601d9ff321f8b5))
  - Add checks-pass tree enrichments ([`b32ffbc`](https://github.com/GitoxideLabs/gitoxide/commit/b32ffbc8512e349945b07c41493166d84ee94b49))
  - Clarify tix stash help ([`254f935`](https://github.com/GitoxideLabs/gitoxide/commit/254f935878fa90ab5c8e46eaf7e287dc21e501d5))
  - Add status as an alias of tix show ([`628481a`](https://github.com/GitoxideLabs/gitoxide/commit/628481ac7af57d45bfd50d4f3525669ce18c9b33))
  - Hide non-visible references from tix ref-tree ([`271353a`](https://github.com/GitoxideLabs/gitoxide/commit/271353a85935941bbeb5f5aac894c678dfc2b27b))
  - Round history graph connections ([`0ce4d8e`](https://github.com/GitoxideLabs/gitoxide/commit/0ce4d8ed4129486b411d58895def3cf7adaed8ab))
  - Add a TUI cherry-move action ([`c7c183c`](https://github.com/GitoxideLabs/gitoxide/commit/c7c183c7305dda32e41d4b4a64996755caa27c37))
  - Add a ref-only TUI forkpoint action ([`9e4763c`](https://github.com/GitoxideLabs/gitoxide/commit/9e4763c88ef4ae917e58b0a461d7fa904e22bfc0))
  - Reorganize TUI commit and action prefixes ([`dbef92a`](https://github.com/GitoxideLabs/gitoxide/commit/dbef92a6135e353f1ec84503440c0dd489ef9c77))
  - Update history change IDs atomically ([`ad9aeb4`](https://github.com/GitoxideLabs/gitoxide/commit/ad9aeb49ef55742d83ce2955b876f21f85c6a2f6))
  - Add two-step TUI squash ([`37ee0b8`](https://github.com/GitoxideLabs/gitoxide/commit/37ee0b895ad8addf3af77241ba2bf07de5e1dd6e))
  - Add attached TUI time travel ([`0dd8c28`](https://github.com/GitoxideLabs/gitoxide/commit/0dd8c28c0b324796cde1b07389b33b2670d90260))
  - Toggle pins from the TUI edit menu ([`d6584ce`](https://github.com/GitoxideLabs/gitoxide/commit/d6584ce234f999382eb906dd4763669fbb587223))
  - Distinguish lazy-rebased commits with grey markers ([`127d20a`](https://github.com/GitoxideLabs/gitoxide/commit/127d20a43d9b4ec9aa924f386f3a3cdfab5329fb))
  - Print change IDs with tix commit hashes ([`482270f`](https://github.com/GitoxideLabs/gitoxide/commit/482270ffbf6908f569eac92fe71b82f9fca079dc))
  - Avoid parallel editor collisions in the --todo test ([`c7f9c6f`](https://github.com/GitoxideLabs/gitoxide/commit/c7f9c6fb78820a5be2680babc13baad068b81703))
  - Edit and preserve Git notes in tix ([`eed98fd`](https://github.com/GitoxideLabs/gitoxide/commit/eed98fdcf935ff1d51aac2529517e9c3d63f66fe))
  - Add --todo to tix new and split ([`97e262c`](https://github.com/GitoxideLabs/gitoxide/commit/97e262c8223c0851d22d32b17b48dd555c7dcdf1))
  - Limit change ID scans to filtered history views ([`363bbc3`](https://github.com/GitoxideLabs/gitoxide/commit/363bbc303210aebf06aa65eaa1188b40e9bb246a))
  - Release startup repository before the TUI event loop ([`4c81533`](https://github.com/GitoxideLabs/gitoxide/commit/4c81533baf90085cac84342b922c6e3ebb834ae7))
  - Cycle through duplicate commits in history ([`ee15652`](https://github.com/GitoxideLabs/gitoxide/commit/ee156520a37145505efb4b245d523a5ab253b4e7))
  - Make history counts relative to visible bases ([`bb064d6`](https://github.com/GitoxideLabs/gitoxide/commit/bb064d688b601afd83a9f3c300cb4aa677ebe3f9))
  - Avoid redundant pins during conflict continuation ([`7111ee3`](https://github.com/GitoxideLabs/gitoxide/commit/7111ee31992fbc0e787812123ed136bce63d2296))
  - Mark ambiguous change IDs without hiding them ([`ad22998`](https://github.com/GitoxideLabs/gitoxide/commit/ad229980ff3fc1179f4bbeb61c674dd04e1cbb20))
  - Persist rebase objects before writing continuation todos ([`7ad2b0a`](https://github.com/GitoxideLabs/gitoxide/commit/7ad2b0ab349d1c361f899dcd537fe189e0fe1408))
  - Let edited rebase todos materialize conflicts ([`db5c2af`](https://github.com/GitoxideLabs/gitoxide/commit/db5c2af45e1bc4d7e5c396450e660242d263659a))
  - Add tix rebase todo --update-base ([`4763b8e`](https://github.com/GitoxideLabs/gitoxide/commit/4763b8ec4dcf9e04eef4c525f3125c9fd5f9125c))
  - Show and resolve abbreviated change IDs ([`dacf744`](https://github.com/GitoxideLabs/gitoxide/commit/dacf744022f8e70e654dc049a872abb4f66260a2))
  - Remove WIP author choices from commit editors ([`58fb29b`](https://github.com/GitoxideLabs/gitoxide/commit/58fb29b52f187e6e7075b34ae3394f02c3dc0546))
  - Move the ref-tree cursor page-wise ([`3b574c4`](https://github.com/GitoxideLabs/gitoxide/commit/3b574c455943a060074fcfe16c1db4808a9ebfcf))
  - Report rewritten refs after tix mutations ([`14e18ed`](https://github.com/GitoxideLabs/gitoxide/commit/14e18ed857b7d2262038d70549b795306ff347d9))
  - Ignore unavailable tix diagnostic logs ([`7cbddf6`](https://github.com/GitoxideLabs/gitoxide/commit/7cbddf6d717858a576790ebddf62298309028d59))
  - Include untracked files in tix new ([`f361fa6`](https://github.com/GitoxideLabs/gitoxide/commit/f361fa63b1dff4676d1e8c63a5e5d28c3f1313ab))
  - Add tix new command ([`ea5ba54`](https://github.com/GitoxideLabs/gitoxide/commit/ea5ba54a2b38102b35465e765dea68ac2a4946d1))
  - Edit tix enrichments with commit messages ([`c544a75`](https://github.com/GitoxideLabs/gitoxide/commit/c544a7527161e3e0281d698cab38f72e6ab6b2f5))
  - Improve tix travel, stash, and scrolling ([`89bc853`](https://github.com/GitoxideLabs/gitoxide/commit/89bc8532ba50fc0a1adf20c465d2451c8c252ea4))
  - Italicize attached tix HEAD markers ([`9c72c9a`](https://github.com/GitoxideLabs/gitoxide/commit/9c72c9a7fb3280d62be672ec466a118c05a28576))
  - Align visible tix history columns ([`7324aa4`](https://github.com/GitoxideLabs/gitoxide/commit/7324aa4de97f9ce557aefe99a12626235a967f3b))
  - Align tix index divider with change kinds ([`90ead85`](https://github.com/GitoxideLabs/gitoxide/commit/90ead856bf871ae2cd1c02fce9f66c980d57aa66))
  - Separate staged and unstaged tix changes ([`e0ad9c0`](https://github.com/GitoxideLabs/gitoxide/commit/e0ad9c084e5f56ebc904153fb9047b16b76710a0))
  - Remove the tix enrichment gutter margin ([`708abd2`](https://github.com/GitoxideLabs/gitoxide/commit/708abd263ede7aec489630c2053df5e9e696686b))
  - Restore standard help flags ([`b17e313`](https://github.com/GitoxideLabs/gitoxide/commit/b17e3139d5e798508544d74fb4e6ee38de33b107))
  - Add per-worktree commit enrichments ([`f7b6b5a`](https://github.com/GitoxideLabs/gitoxide/commit/f7b6b5a736697ce861683a5e9378f5173b1ddff9))
  - Show progress while time travel signs commits ([`9aee7b1`](https://github.com/GitoxideLabs/gitoxide/commit/9aee7b1f656b01735f82fdb840ac4e8576ea5911))
  - Keep empty tree changes visible ([`901e69e`](https://github.com/GitoxideLabs/gitoxide/commit/901e69ee401dc5f8fe494860fb5ea1715ba1e00a))
  - Show application notices above changes ([`5ebe4eb`](https://github.com/GitoxideLabs/gitoxide/commit/5ebe4eb643db542243105461d23901c538c66ec3))
  - Stabilize tix history with change IDs ([`79d046a`](https://github.com/GitoxideLabs/gitoxide/commit/79d046a6b2cb3273972d4f28485b2285c53505d0))
  - Infer hidden branches from remote HEADs ([`d7c421f`](https://github.com/GitoxideLabs/gitoxide/commit/d7c421f27463eb5a028436dd892313a8b197b813))
  - Add non-interactive history display ([`c8f4337`](https://github.com/GitoxideLabs/gitoxide/commit/c8f4337276347ceb23a1c2161a2964af0d4e6a3d))
  - Add index-only command-line amend ([`da6d0e8`](https://github.com/GitoxideLabs/gitoxide/commit/da6d0e80cd9b89735bdb73127cdfefb819554c3c))
  - Show raw display metadata in tix todos ([`30b4948`](https://github.com/GitoxideLabs/gitoxide/commit/30b4948e06722b96d87d8149dbf7402ce43b9566))
  - Orient tix rebase todos bottom-to-top ([`af062fa`](https://github.com/GitoxideLabs/gitoxide/commit/af062fab60816d0905f7297dd6bbd03d40ced45b))
  - Recover reviews with missing return pins ([`34df4a2`](https://github.com/GitoxideLabs/gitoxide/commit/34df4a2988376606edb20f4488ad9a56a88cfa72))
  - Give reviews independent return pins ([`389492d`](https://github.com/GitoxideLabs/gitoxide/commit/389492d6402a86693dd9ac362fd8b896e4f53bd9))
  - Show saved review state in history ([`5f20c48`](https://github.com/GitoxideLabs/gitoxide/commit/5f20c48f7f4c26e2999cd7a79ed3ee90bcf8c00d))
  - Retain direct pins while HEAD is attached ([`9eabb28`](https://github.com/GitoxideLabs/gitoxide/commit/9eabb28da88073489f5cc9b55b0dc042ac53120c))
  - Omit redundant detached-worktree labels ([`088b825`](https://github.com/GitoxideLabs/gitoxide/commit/088b825ba99fdb174bec729fd0136e7aa1b477a2))
  - Color ref-tree nodes by history visibility ([`b78ba47`](https://github.com/GitoxideLabs/gitoxide/commit/b78ba47c8ee992aaabaf81d80c071251d00e6d74))
  - Distinguish ref-tree counts with bullets ([`e6cdd8e`](https://github.com/GitoxideLabs/gitoxide/commit/e6cdd8e4d2f3849a2e3e02932ec1f15812ea9bcd))
  - Document stderr for tix diagnostics ([`db31fdc`](https://github.com/GitoxideLabs/gitoxide/commit/db31fdc8fc4aecff2d079ab10526b21d01f5c9c1))
  - Keep selected ref-tree disks uninverted ([`3fe20e4`](https://github.com/GitoxideLabs/gitoxide/commit/3fe20e4036cbca2388b12d8717a44fd122d651bd))
  - Show author dates by default ([`b14f003`](https://github.com/GitoxideLabs/gitoxide/commit/b14f003d79496d18a7a26d7ca1e99c49d1963746))
  - Pin selected ref-tree references into history ([`c7815ec`](https://github.com/GitoxideLabs/gitoxide/commit/c7815ec4708e6f5f17dfa10786320ca674f16f7a))
  - Always include worktrees in ref-tree traversal ([`b83758d`](https://github.com/GitoxideLabs/gitoxide/commit/b83758dec85c5dbce45f6e8b7a97906d2bdf1415))
  - Show foreign detached worktrees in the ref-tree ([`1afaf20`](https://github.com/GitoxideLabs/gitoxide/commit/1afaf20c6835afd5d12cc58ad4107ce19608d674))
  - Call the tix reference view ref-tree ([`307b7fa`](https://github.com/GitoxideLabs/gitoxide/commit/307b7fa7485738525436a26d7a40fa7d8be9b385))
  - Move remote tree deletion to e r ([`3ef6807`](https://github.com/GitoxideLabs/gitoxide/commit/3ef6807527962a530c07ef238d91d15942ecc155))
  - Visualize worktrees in the tix tree ([`0bf7b83`](https://github.com/GitoxideLabs/gitoxide/commit/0bf7b83fa147a73002efcf85b6562086a1e804b2))
  - Delete remote references from the tix tree ([`4c5be52`](https://github.com/GitoxideLabs/gitoxide/commit/4c5be5241669347e92642438ced86aa58b6c34a2))
  - Manage pins and count anchors in the tix tree ([`5065f59`](https://github.com/GitoxideLabs/gitoxide/commit/5065f5926148f82f21123d37e9b0851fd6f09e2a))
  - Delete local branches from the tix tree ([`827c1d1`](https://github.com/GitoxideLabs/gitoxide/commit/827c1d126a541743d00c269fb5990f2ec4263749))
  - Add a reference tree and broaden rebase ref editing ([`78dde41`](https://github.com/GitoxideLabs/gitoxide/commit/78dde41fc198926db7f9d976c4a220b2e6287fd7))
  - Remember detached HEAD branches with a HEAD pin ([`94ffd84`](https://github.com/GitoxideLabs/gitoxide/commit/94ffd843b8800abe0c19f6c5a47c790cee6e03d7))
  - Offer a WIP author in commit editors ([`33e6c66`](https://github.com/GitoxideLabs/gitoxide/commit/33e6c66753cf34737c611753bc822db6fa9a3c18))
  - Change reword shortcut to e o ([`6d721af`](https://github.com/GitoxideLabs/gitoxide/commit/6d721af1b23514f9255652045b2c42e4354e0ba5))
  - Keep materialized rebases visibly paused ([`77869c3`](https://github.com/GitoxideLabs/gitoxide/commit/77869c386e9f6c436b81a954dfd1e5560762b2bc))
  - Finish reviews from checked-out successors ([`6398651`](https://github.com/GitoxideLabs/gitoxide/commit/639865115e042b41d4cbf88fe835f0e046c4aeb1))
  - Keep the HEAD marker on review commits ([`3527ceb`](https://github.com/GitoxideLabs/gitoxide/commit/3527ceb1b64f72f95c33d02cd1694cf5184f3248))
  - Require agents to author commits as themselves ([`ac761b0`](https://github.com/GitoxideLabs/gitoxide/commit/ac761b0b56dfab479bba271ecc940938d1cb6691))
  - Let tix reword set the author actor ([`6bf8b38`](https://github.com/GitoxideLabs/gitoxide/commit/6bf8b38e3eb246ec203e100556e1ab32166b9c02))
  - Let pins alone retain review history ([`0b408dd`](https://github.com/GitoxideLabs/gitoxide/commit/0b408dd2bd36cd61e41fe1c018c987042928580f))
  - Make deleting a review return to its departure ([`1e8c6f4`](https://github.com/GitoxideLabs/gitoxide/commit/1e8c6f477d57ebeef893485f42e6f520745d42ab))
  - Return to the original checkout after reviews ([`ccc48a4`](https://github.com/GitoxideLabs/gitoxide/commit/ccc48a488d11e46f3e4caadad3c7b6a8df4f5bc6))
  - Preserve the history tip when starting reviews ([`3f747ca`](https://github.com/GitoxideLabs/gitoxide/commit/3f747ca40cb0da97f21f55f7607806117d92f2e3))
  - Start unambiguous reviews immediately ([`e2c45d0`](https://github.com/GitoxideLabs/gitoxide/commit/e2c45d0256161d19c96d21a54db729a6e3b29fad))
  - Centralize isolated tix test repositories ([`1140bd6`](https://github.com/GitoxideLabs/gitoxide/commit/1140bd6ebad9d2b0c3ed488369c30e81e0cecd56))
  - Cover review splicing below existing successors ([`8ab9eb9`](https://github.com/GitoxideLabs/gitoxide/commit/8ab9eb90cae8200c799d256b896d224bd9af7a8d))
  - Emphasize active tix shortcut prefixes ([`152ee6b`](https://github.com/GitoxideLabs/gitoxide/commit/152ee6bb5909352ad50e21cf243e2991bbf95b9d))
  - Use the current committer for rewritten commits ([`1a7f933`](https://github.com/GitoxideLabs/gitoxide/commit/1a7f93398983d93343e06db57c718184e84fd6aa))
  - Reword commits without opening an editor ([`2bd9185`](https://github.com/GitoxideLabs/gitoxide/commit/2bd9185b8cd15a9f19615425e0d64e08aad29018))
  - Reword pinned history from the tix command line ([`5cf72b5`](https://github.com/GitoxideLabs/gitoxide/commit/5cf72b5e86eb17122853f621877e6fbf03661a56))
  - Add safe command-line time travel to tix ([`092b3af`](https://github.com/GitoxideLabs/gitoxide/commit/092b3af20bd6dabfd622b406b6f90b47317b61fc))
  - Accept Shift-2 for tix time travel ([`25732f3`](https://github.com/GitoxideLabs/gitoxide/commit/25732f32471d4c3d4eb7f63484940d25ac247ffb))
  - Document contextual tix commit messages ([`00600a7`](https://github.com/GitoxideLabs/gitoxide/commit/00600a7939c248fef6be0e6a239c80e144a70b26))
  - Make @ the direct tix time-travel shortcut ([`4ffedac`](https://github.com/GitoxideLabs/gitoxide/commit/4ffedacf8b1f2f580b56fd46aa0a761ec5f51845))
  - Avoid pinning superseded tix checkout commits ([`5a7d013`](https://github.com/GitoxideLabs/gitoxide/commit/5a7d01392831227f81fb77c914825b9e967086b9))
  - Preserve clean prefixes in tix rebases ([`d0d6d32`](https://github.com/GitoxideLabs/gitoxide/commit/d0d6d321fd0e4e5cc551a62d77a54a1d327a6d2f))
  - Restore tix commit stashes in place ([`dad6877`](https://github.com/GitoxideLabs/gitoxide/commit/dad687747f836a6bcb029929db2c7fc671da2995))
  - Retain tix stashes across commit rewrites ([`cefb6d7`](https://github.com/GitoxideLabs/gitoxide/commit/cefb6d775d3e4548f891804f3c2e070d4b0b1a5c))
  - Stash worktree changes at tix commits ([`ff55875`](https://github.com/GitoxideLabs/gitoxide/commit/ff55875c479d6112dc270045b95b5c85b3f49777))
  - Keep tix resource markers visible in history ([`7f1788f`](https://github.com/GitoxideLabs/gitoxide/commit/7f1788f3a886403a257e1a04b28b065f9f150c0a))
  - Share tix stash plumbing across edit workflows ([`c9622d3`](https://github.com/GitoxideLabs/gitoxide/commit/c9622d3ae528482698c6455aa43dab1e6ce995e5))
  - Detect repeated tix character navigation ([`6ad5521`](https://github.com/GitoxideLabs/gitoxide/commit/6ad55212e444c4ee1790303cf5db2e2cc8d0bfce))
  - Group tix navigation hints under help ([`cd6af74`](https://github.com/GitoxideLabs/gitoxide/commit/cd6af74283d976734eb25c158466957788770659))
  - Show pinned tix commits with a pushpin ([`1fe3709`](https://github.com/GitoxideLabs/gitoxide/commit/1fe3709af46880c31274e2159a72e0ebaf6978b9))
  - Don't replay clean checkout ancestry in tix todos ([`e248933`](https://github.com/GitoxideLabs/gitoxide/commit/e248933fdde76090a1857d45bd0e2b3e0e363686))
  - Follow references pinned by tix ([`e1fc093`](https://github.com/GitoxideLabs/gitoxide/commit/e1fc093498a0956b5d3a75b22a40695aa2fa641a))
  - Center the initial HEAD selection in tix ([`c9312df`](https://github.com/GitoxideLabs/gitoxide/commit/c9312dfc2034bcf75acd7f4c1de81bb251e42d4a))
  - Pin arbitrary commits from the tix CLI ([`fa709da`](https://github.com/GitoxideLabs/gitoxide/commit/fa709da3ad45098d200dfa70639845aac88d187d))
  - Show refs only once in tix rebase todos ([`c80117f`](https://github.com/GitoxideLabs/gitoxide/commit/c80117f289e2b1c259b815e746d83466a0ecbc9e))
  - Make existing HEAD attachment implicit in tix todos ([`5e5c227`](https://github.com/GitoxideLabs/gitoxide/commit/5e5c227b5296b6dba0ac858e6b67981c6f254f2c))
  - Remove obsolete shared-pin compatibility coverage ([`fb74a1a`](https://github.com/GitoxideLabs/gitoxide/commit/fb74a1ac2aaec372d087e3021b26adc88578d727))
  - Remove pins from selected tix commits ([`c39f936`](https://github.com/GitoxideLabs/gitoxide/commit/c39f936bb4f9df0198b649c34ec9b9143f3ef4ec))
  - Explain when unchanged rebase todos apply ([`0256131`](https://github.com/GitoxideLabs/gitoxide/commit/02561319a9309e487b19a723493dcb7b03d89aba))
  - Document semantic commit boundaries for gix-tix agents ([`1b3f965`](https://github.com/GitoxideLabs/gitoxide/commit/1b3f965a7902dc52280895ba737255f9cf8f1c09))
  - Keep conflict-marker trees out of rebased commits ([`5911366`](https://github.com/GitoxideLabs/gitoxide/commit/5911366863499baf035f929946740ba29c63e868))
  - Restore the reviewed branch after finishing ([`f973000`](https://github.com/GitoxideLabs/gitoxide/commit/f973000ede925f6109426572edd0bee50f352f7d))
  - Emphasize tix review commits ([`a33c074`](https://github.com/GitoxideLabs/gitoxide/commit/a33c0749fb335df47c3aaa18fbdd0732ee77f04b))
  - Keep in-memory rebase conflicts drawable ([`de86482`](https://github.com/GitoxideLabs/gitoxide/commit/de86482cdf1d0752dedf853405971803b74f0299))
  - Edit references in tix rebase todos ([`88ed4f0`](https://github.com/GitoxideLabs/gitoxide/commit/88ed4f09692ff76244ca03cd56d6836d35c6b4a7))
  - Make the tix information menu reachable ([`7069acc`](https://github.com/GitoxideLabs/gitoxide/commit/7069acc29fdeac2a43a50a63e119fef4f896c299))
  - Continue tix rebase todos through conflicts ([`4f81248`](https://github.com/GitoxideLabs/gitoxide/commit/4f8124822738d3878b096b509ac036fbb629a36d))
  - Show progress while applying tix rebase todos ([`2fbe08f`](https://github.com/GitoxideLabs/gitoxide/commit/2fbe08f29abf19a99ca39df715f6b890693eadee))
  - Place tix rebase state after todo help ([`472d81e`](https://github.com/GitoxideLabs/gitoxide/commit/472d81e78ae7c84fef14b8b7158dfacaba84dfce))
  - Squash commits in tix rebase todos ([`e66aa54`](https://github.com/GitoxideLabs/gitoxide/commit/e66aa54120cbcc19d9c878c8d45bf3ebb774ca80))
  - Add self-contained rebase todo commands ([`166fa19`](https://github.com/GitoxideLabs/gitoxide/commit/166fa19a5a3d46f78386a79c361694620c85fd3f))
  - Keep tix references at rewritten tips ([`0f3eb47`](https://github.com/GitoxideLabs/gitoxide/commit/0f3eb475f6f68e159516e33048c14a6db194f1fa))
  - Time-travel through mixed pending tix history ([`7ff44c8`](https://github.com/GitoxideLabs/gitoxide/commit/7ff44c80957261b602e9b46b3f209710e42be284))
  - Keep pending tix rebases unsigned ([`6cb2f3c`](https://github.com/GitoxideLabs/gitoxide/commit/6cb2f3c4b4360b701ec403aa1956973d41279995))
  - Keep rebased tix descendants visible ([`562fa14`](https://github.com/GitoxideLabs/gitoxide/commit/562fa1493cf58beaf5c9b2091fcba5b43435b2df))
  - Add a top-level tix split command ([`aa3e6ef`](https://github.com/GitoxideLabs/gitoxide/commit/aa3e6ef2c552dc42aa110d0da58fc2f756932895))
  - Materialize only selected pending ancestry in tix ([`4308454`](https://github.com/GitoxideLabs/gitoxide/commit/43084549db74fd48b238d9a6d3891420810afd16))
  - Scope tix command edits to the visible history ([`ac19c03`](https://github.com/GitoxideLabs/gitoxide/commit/ac19c036d3168b1a9abc08ad7d1b648fa4aa6d65))
  - Promote tix head edits to top-level commands ([`ab03c09`](https://github.com/GitoxideLabs/gitoxide/commit/ab03c098a8f4908c7c5dd6bebbbcb212f570b027))
  - Apply tix rebase updates from hidden anchors ([`41b3cbf`](https://github.com/GitoxideLabs/gitoxide/commit/41b3cbfb9afaae4f1dc684114934b8781a616005))
  - Group tix view status behind question mark ([`2944880`](https://github.com/GitoxideLabs/gitoxide/commit/2944880fa8212a94e925d0e78d5d09e8ce93ef3a))
  - Amend selected worktree paths in tix ([`c1b0d8e`](https://github.com/GitoxideLabs/gitoxide/commit/c1b0d8ef45fd3a055c80f3c6c33a9f6738ab0eee))
  - Label external anchors in tix rebase todos ([`97208f6`](https://github.com/GitoxideLabs/gitoxide/commit/97208f653f8659e05abf9e55287417e40acaab5e))
  - Distinguish the current symbolic branch in tix ([`d00c329`](https://github.com/GitoxideLabs/gitoxide/commit/d00c3291140f5e39edc987b0a084b20b0b28cb9f))
  - Replay pending commits from unchanged tix rebase todos ([`e20cd28`](https://github.com/GitoxideLabs/gitoxide/commit/e20cd28bdf89cd1a454b4b981bd8faca5942ea1d))
  - Preserve and expose suspended tix conflicts ([`a619ba6`](https://github.com/GitoxideLabs/gitoxide/commit/a619ba6c6941b6740c20d1b6f1ebf530c5f6b073))
  - Preserve review changes across time travel ([`5d4fe47`](https://github.com/GitoxideLabs/gitoxide/commit/5d4fe474d556fc251a219bda044ac5dfe0c0c84d))
  - Add tix review workflows ([`f9152fe`](https://github.com/GitoxideLabs/gitoxide/commit/f9152fe0f9952f1b54f2eb27b95729cbea206735))
  - Make tix rebase todos self-documenting ([`80bedc3`](https://github.com/GitoxideLabs/gitoxide/commit/80bedc35342f180e81394b19360174d65f9d7341))
  - Create explicit empty commits in tix ([`92fc1e8`](https://github.com/GitoxideLabs/gitoxide/commit/92fc1e807c4a64c6ca73d272e0bae2590df80d28))
  - Rebase tix history onto updated hidden branches ([`12902f2`](https://github.com/GitoxideLabs/gitoxide/commit/12902f2f34e53a34624d292725110baa09ef7461))
  - Keep tix review tips private to their worktree ([`31cafb8`](https://github.com/GitoxideLabs/gitoxide/commit/31cafb87606a7a34c6cd89d40ff967a8d1009607))
  - Fork commits from any tix history entry ([`2fd1600`](https://github.com/GitoxideLabs/gitoxide/commit/2fd1600e2759e56ce243a095a9e884f4c258b513))
  - Edit forked history from hidden bases ([`abe38b7`](https://github.com/GitoxideLabs/gitoxide/commit/abe38b7e9e17b214036a05fb7d1791a2ba649319))
  - Inspect hidden branch bases in tix ([`3e2a260`](https://github.com/GitoxideLabs/gitoxide/commit/3e2a260669be84d2361012c922520452a49c9b8d))
  - Order tix history status actions ([`a422c76`](https://github.com/GitoxideLabs/gitoxide/commit/a422c769f3809d558050ea746ab6913094def6ea))
  - Resume conflicting lazy rebases in tix ([`5681a69`](https://github.com/GitoxideLabs/gitoxide/commit/5681a6940697327d71d740a4c1a7b771522b524e))
  - Retain tix selection across commit rewrites ([`46c243f`](https://github.com/GitoxideLabs/gitoxide/commit/46c243fd075e0a9d7a9167c7308c938ce04618db))
  - Streamline tix history actions ([`360d096`](https://github.com/GitoxideLabs/gitoxide/commit/360d096b3da4c4a3b6b4f7546c33ffcecb05ae75))
  - Mark reword rebases for lazy replay ([`931ed71`](https://github.com/GitoxideLabs/gitoxide/commit/931ed71a5b6b2ec2fc9d0698dd037618691c2de1))
  - Ignore non-commit refs when editing HEAD ([`07f6261`](https://github.com/GitoxideLabs/gitoxide/commit/07f62618cac73bf7758727120b3bc064e0aba4de))
  - Retain history selection across filesystem refreshes ([`3659d06`](https://github.com/GitoxideLabs/gitoxide/commit/3659d06a1ead201e26da29981a2a2e4eda841f43))
  - Split staged and unstaged HEAD changes ([`9fae999`](https://github.com/GitoxideLabs/gitoxide/commit/9fae9998afaf84cfc7dd2ceb4149de57dc41e119))
  - Expose hidden branch divergence in tix ([`a81651e`](https://github.com/GitoxideLabs/gitoxide/commit/a81651e5d4379057c4bd88de388255ab379f662b))
  - Spill selected tree paths ([`abda17e`](https://github.com/GitoxideLabs/gitoxide/commit/abda17ec079a35f6280ec2359379391b7761a23e))
  - Amend and spill commits with lazy rebases ([`483f248`](https://github.com/GitoxideLabs/gitoxide/commit/483f248a3926ce07e713983f77e29c5821358778))
  - Trace tix edit durations ([`52340bf`](https://github.com/GitoxideLabs/gitoxide/commit/52340bfa84fe2d5fbf7da709c74d25559dedabf5))
  - Rebase linear descendants for tix history edits ([`2df159a`](https://github.com/GitoxideLabs/gitoxide/commit/2df159a2dd59eca8b13509840ed8465125bb1283))
  - Streamline tix status shortcuts ([`6588c60`](https://github.com/GitoxideLabs/gitoxide/commit/6588c60621accee918d6163817d624e6793f0c9f))
  - Prioritize tix prefixes in history status ([`95e22e1`](https://github.com/GitoxideLabs/gitoxide/commit/95e22e1146d2ab20f8b8774b1b28b39c28d77a3f))
  - Standardize transient tix messages ([`f3ddb94`](https://github.com/GitoxideLabs/gitoxide/commit/f3ddb9412e5069e5ea3af4dc08ad15288418045a))
  - Clarify active tix shortcut prefixes ([`77ff0f9`](https://github.com/GitoxideLabs/gitoxide/commit/77ff0f941b372149f790e9ee172e76a4bce449f9))
  - Recover tix before processing filesystem events ([`018a203`](https://github.com/GitoxideLabs/gitoxide/commit/018a20337eeee11aade6c986b6dbcb2e805baae4))
  - Show net lines in tix diffstats ([`dadaa55`](https://github.com/GitoxideLabs/gitoxide/commit/dadaa554ec39206bab5152962453d58a60d79263))
  - Forget top commits from tix ([`adb4ecc`](https://github.com/GitoxideLabs/gitoxide/commit/adb4eccf9836a17dd712b87903b073b4a1840c1f))
  - Create commits from tix ([`cd7e043`](https://github.com/GitoxideLabs/gitoxide/commit/cd7e0434c361e54d6eae8dd70116693eb7cdc095))
  - Move tix editing into a dedicated module ([`2f15cc9`](https://github.com/GitoxideLabs/gitoxide/commit/2f15cc93ecd64546d8d9e07725bdf2d27395521f))
  - Focus and flag non-tip HEAD in tix ([`ff8a7ac`](https://github.com/GitoxideLabs/gitoxide/commit/ff8a7ac919ea634604e139a4e12b657d26f2093c))
  - Group tix editing shortcuts ([`797d6dd`](https://github.com/GitoxideLabs/gitoxide/commit/797d6ddc2c01b00b532dcf425c7da19579020fc2))
  - Show other worktree checkouts in tix ([`ff25141`](https://github.com/GitoxideLabs/gitoxide/commit/ff25141fa396d5179425cc6058e57e1be39ca780))
  - Add time-travel checkouts to tix ([`74898b5`](https://github.com/GitoxideLabs/gitoxide/commit/74898b5bc23d54422e568d1fe2e09f1b4fea868d))
  - Use a Markdown buffer for tix rewording ([`8aa8235`](https://github.com/GitoxideLabs/gitoxide/commit/8aa8235dbea4c5b55c0e6d8a46adb349190a94ef))
  - Document the gix-tix behavioral contract ([`61d946b`](https://github.com/GitoxideLabs/gitoxide/commit/61d946b80ab5a45b7e233462fb0a222d7e9062bf))
  - Mark HEAD and dirty worktrees in tix ([`b7cdebc`](https://github.com/GitoxideLabs/gitoxide/commit/b7cdebc331b29d217fa5d55fa8ec5e5e8e8d1862))
  - Reword the newest commit in tix ([`834ffff`](https://github.com/GitoxideLabs/gitoxide/commit/834ffff798f728de9a70f029d4185095e42076d7))
  - Shade the tix commit panel ([`b3e49b5`](https://github.com/GitoxideLabs/gitoxide/commit/b3e49b50a2d1341745cf860c0b43d41c16ffed1a))
  - Highlight unseen filesystem redraws in tix ([`94147bb`](https://github.com/GitoxideLabs/gitoxide/commit/94147bbad023ca9ebed0ce9e64a5341af2884a71))
  - Open whole-commit diffs from tix history ([`c0badda`](https://github.com/GitoxideLabs/gitoxide/commit/c0baddade03ebbba1d3a5614f05e9d995594a913))
  - Ignore incomplete Git lock notifications in tix ([`df4bef9`](https://github.com/GitoxideLabs/gitoxide/commit/df4bef9915a2c894aba443aed47d0988698ae5fe))
  - Avoid watching ignored tix worktree directories ([`f9d9990`](https://github.com/GitoxideLabs/gitoxide/commit/f9d9990452f4fa3519828f62c3782193e17a9ed7))
  - Correlate tix filesystem responses in diagnostics ([`47e9497`](https://github.com/GitoxideLabs/gitoxide/commit/47e949735556738cecd83713dd449d010d8a173b))
  - Emphasize tix filesystem history changes ([`4e60df7`](https://github.com/GitoxideLabs/gitoxide/commit/4e60df723118f72b792791f7e7e917aef52f7f81))
  - Refresh tix after reference transactions ([`965f604`](https://github.com/GitoxideLabs/gitoxide/commit/965f604546a31ae5849a85e5cacb1dc11b3144df))
  - Remove gix tix screen selection ([`ef93be6`](https://github.com/GitoxideLabs/gitoxide/commit/ef93be6d4e938b500cfb22cd468a19187ab9d8da))
  - Always run tix in the alternate screen ([`0b7c1e9`](https://github.com/GitoxideLabs/gitoxide/commit/0b7c1e900460868b42e6e5c83b3dd2f681478ac3))
  - Delay background refresh status ([`bb01e9a`](https://github.com/GitoxideLabs/gitoxide/commit/bb01e9a7fa3a771abd67ad2475f6c685cc14b9c4))
  - Retain history selection for worktree-only changes ([`e33c300`](https://github.com/GitoxideLabs/gitoxide/commit/e33c30061cb99ff34497edec8957bd9dc8e93699))
  - Cache recently viewed tree changes ([`5ebfbc4`](https://github.com/GitoxideLabs/gitoxide/commit/5ebfbc413bd38cd8f7be35a6a649359526374ca8))
  - Compact tix history storage ([`c8c3872`](https://github.com/GitoxideLabs/gitoxide/commit/c8c38721c75dd523b92a439f5aa99b9f0bbba442))
  - Keep mouse navigation responsive in large tix histories ([`a638caa`](https://github.com/GitoxideLabs/gitoxide/commit/a638caacc44fedfe09fb7b372517f570ef1a4a30))
  - Keep tix ancestry comparisons in its cached graph ([`8b0a458`](https://github.com/GitoxideLabs/gitoxide/commit/8b0a4583105ecbb6b4cf92aa62b7230d4537da73))
  - Document agent authorship for tix changes ([`bd0f8f8`](https://github.com/GitoxideLabs/gitoxide/commit/bd0f8f892db1bc85a3cc7e0750809648e5382c7a))
  - Release idle tix repository handles ([`637f7a7`](https://github.com/GitoxideLabs/gitoxide/commit/637f7a705cab6c945fa28dc0d8a0a3068da1a0aa))
  - Retain changed-path selection across refreshes ([`a58a2e5`](https://github.com/GitoxideLabs/gitoxide/commit/a58a2e5e764a2b646e2685f355dc1612931d2e28))
  - Reliably refresh tix after repository changes ([`3bc22e4`](https://github.com/GitoxideLabs/gitoxide/commit/3bc22e4908239a6591161969ac22cf382fe4f13a))
  - Persist tix diagnostics to OS log storage ([`c193fdc`](https://github.com/GitoxideLabs/gitoxide/commit/c193fdc52a318ee18d3446e9ec64decf2192a5e6))
  - Widen the default tix commit panel ([`24996c6`](https://github.com/GitoxideLabs/gitoxide/commit/24996c6525a4374dcb0d1520cdf61e15ba0238f6))
  - Copy selected changed paths in tix ([`27a0a3c`](https://github.com/GitoxideLabs/gitoxide/commit/27a0a3c293bca62f59a9f5690289b0903d8eb0fd))
  - Brighten red UI elements and omit zero diff counts ([`342e182`](https://github.com/GitoxideLabs/gitoxide/commit/342e18218965bab400575763182e2350d56a01b1))
  - Group tix history display shortcuts ([`bd3a6d0`](https://github.com/GitoxideLabs/gitoxide/commit/bd3a6d0edde5c8701fe789dfc2bceaebf8b83a1a))
  - Select the newest tix row after watched refs change ([`5dfc82c`](https://github.com/GitoxideLabs/gitoxide/commit/5dfc82cbd0128c8be17acb0cc306d1dd22d9793e))
  - Coordinate tix overlay pane layout ([`2b2afd1`](https://github.com/GitoxideLabs/gitoxide/commit/2b2afd13d0274ed1b97d4d66bf615454c2dc247d))
  - Keep tix open after its worktree is removed ([`2c2ed16`](https://github.com/GitoxideLabs/gitoxide/commit/2c2ed16582fab47bb376b16bb7f13af567d1f18e))
  - Show the selected history row in tix ([`cd79529`](https://github.com/GitoxideLabs/gitoxide/commit/cd79529ac0b0ffff1059efa17b5062b8a27d482c))
  - Navigate tix history with mouse scrolling ([`be77515`](https://github.com/GitoxideLabs/gitoxide/commit/be77515141960c7f2cbf0f17d80f45423e33efda))
  - Show tree and worktree changes together ([`5a7ed55`](https://github.com/GitoxideLabs/gitoxide/commit/5a7ed55d9c11fc1c69b1b1b487c0038b75afa7d8))
  - Show contextual information beside the tix selection ([`191c4a5`](https://github.com/GitoxideLabs/gitoxide/commit/191c4a501ae9a1cc26cec39dbbcce2d1185e2b47))
  - Refresh tix history when input references move ([`b0d36b6`](https://github.com/GitoxideLabs/gitoxide/commit/b0d36b6a7c81b9f006388d32dae45eee995cb4f7))
  - Enrich commit details in tix ([`f259b60`](https://github.com/GitoxideLabs/gitoxide/commit/f259b6017b0a158948ccb1208f542013fe334fdc))
  - Inspect tree changes in tix ([`f6c1d5e`](https://github.com/GitoxideLabs/gitoxide/commit/f6c1d5e006d6936c7ee3220d8e02c5da3ac14f09))
  - Clarify filtered history in tix ([`2f50f98`](https://github.com/GitoxideLabs/gitoxide/commit/2f50f983681ebced61140a1deb3f73115bb24f80))
  - Navigate merge ancestry with Shift in tix ([`1d14fce`](https://github.com/GitoxideLabs/gitoxide/commit/1d14fce933c500d0931a08a34e3535f092ddb404))
  - Present commit authorship in tix ([`7cc4c19`](https://github.com/GitoxideLabs/gitoxide/commit/7cc4c195739151cb683e7628d93b7e28b965cf93))
  - Verify visible commit signatures in tix ([`7127325`](https://github.com/GitoxideLabs/gitoxide/commit/71273251c11aadb8dfef523eaa96f44362c1b885))
  - Merge pull request #2933 from GitoxideLabs/report-august ([`b8914ff`](https://github.com/GitoxideLabs/gitoxide/commit/b8914ffda5bc8f6ea851aaf1f720140acfe96dbb))

</details>

## 0.2.0 (2026-08-22)

### Chore

- <csr-id-bf68622e2883a1559bdb64bb5c91f695e0c273aa/> add `gix-tix` archive ignore; make mtime sensitive test always work.

### New Features

- <csr-id-fae66224013bee9c7c108cb9f45e8d30ff03dfe9/> separate the inline history status with a spacer
- <csr-id-ad5d5277d21665181b1118ecb22bb29f61dd032f/> reuse the history-view repository during sustained scrolling
- <csr-id-5c7cf3e715464955974cf5c1c8415d6544c8e1a7/> lazily load commit metadata from commit graphs
- <csr-id-3e14d256ae0dfbafca1f410ddb6645094c048842/> open the tix commit pane with o
  Accept `o` as the conventional commit-pane toggle alongside `]`, and advertise the easier binding in the footer.
- <csr-id-c4f62d95366b81d71fa17c9360b7d2848c71bdbc/> abbreviate matching tix attributions
  Render an attribution as `*` when its parsed identity is identical to the primary author, avoiding repetition while preserving distinct and merely mailmapped identities.
- <csr-id-f380f8f0fc2303572cf225a233dc3e5a1e9ba876/> show Assisted-by agents in tix
  Classify Assisted-by identities from commit trailers and render them as a distinct As attribution group, so agent assistance is visible without assigning co-authorship.
- <csr-id-6c033fd328ae07859d9e57464a3b57419685f5a5/> style tix commit message metadata
- <csr-id-f7cd04c856b5e1329a5d380b54168e195b5b8d55/> group tix commit message trailers
- <csr-id-200dc704c6cd9c18e16b3b47fc6c8be908ca7329/> show tix copy feedback
- <csr-id-f71e3ebcd524add5d1a526ebbdaa21b432591832/> align tix commit message trailers
- <csr-id-4c05d6cfb6bf162d770cc46fdf12aa87e5e510bb/> copy tix commit authors with Y
- <csr-id-124dd4e2ff90063ba7ff7ee20d3223d6ddc95ac9/> use alternate screen for the tix commit pane
- <csr-id-425bbbb038e0613333e1ab36b5c6c5ec451110e0/> cycle tix author names with n
- <csr-id-2c2bd9cd58bb5b8bdc84a926af0fd875488cb2de/> keep tix graph browsing memory-efficient on large histories
- <csr-id-f4c8f0a2c088f3df5356cf05560ff00c0c26d91b/> choose which references tix displays
- <csr-id-4e16ae61acdbb4d1235a3a6e272832b626a91d6b/> estimate graph width before lanes are ready
- <csr-id-28fa84d280ec89fc8da48e43051db9a1ed57d018/> toggle align mode with a single key
- <csr-id-ba30a934d1655010f760a9320efccd5013e7c854/> mark the selected line at its right edge
- <csr-id-ba8163a0cd9580481fc8eb5f9f9df4ab53f7c374/> clear the inline status line on exit

### Bug Fixes

- <csr-id-53fdba1a28dabd107d1f654e74030d8f73811543/> recognise GPT as an assisting agent
- <csr-id-64b29d1371c1a744cb338a3e306d936d635c3db3/> hide the trailing selection marker on exit
- <csr-id-1d86733b9c44299caff9be2615c76653cf991b1e/> avoid a lane-width shift when graph rendering completes
- <csr-id-f20701a7962208eb88d025e34f3d525cc8dcce30/> switch screens after hidden history reloads
- <csr-id-b1f6624ca0d4806cf111d069054328da9c1e9af3/> restore Shift-G navigation to the first commit
- <csr-id-b2f8783b06e2eb04fadcae3050f22cb2064ca559/> skip the inert tix name mode
  When visible commits have no trailer attributions, switching from all names to author-only changes nothing on screen. Skip directly to hidden names so each press of `n` has an observable effect.
- <csr-id-f6ee2381ca883846ea4ec8287fbb03306e7a8585/> copy parsed tix authors without re-validation
  History parsing accepts author names containing `>` and emails containing `<`, but IdentityRef serialization rejects them and made the TUI exit when copying. Assemble the displayed identity directly from its already-parsed bytes.
- <csr-id-581ea82a0562ea08633cad3d529c3ae3c62e3a6c/> apply mailmap to trailer attributions
  The mailmap toggle resolved only the primary commit author, leaving stale
  aliases in Co-authored-by, Reviewed-by, and the other supported attribution
  trailers. Route both primary and trailer authors through the same name resolver
  so the toggle consistently controls every displayed identity.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 42 commits contributed to the release over the course of 30 calendar days.
- 30 days passed between releases.
- 28 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Update manifests prior to release ([`ebe9095`](https://github.com/GitoxideLabs/gitoxide/commit/ebe9095f2888d3c12447ea5eed9d0afdb0fd5aeb))
  - Merge pull request #2839 from GitoxideLabs/tix-improvements ([`4b3bf5a`](https://github.com/GitoxideLabs/gitoxide/commit/4b3bf5a12ea3fcaeb15e5ac22f8f4c2188699327))
  - Recognise GPT as an assisting agent ([`53fdba1`](https://github.com/GitoxideLabs/gitoxide/commit/53fdba1a28dabd107d1f654e74030d8f73811543))
  - Hide the trailing selection marker on exit ([`64b29d1`](https://github.com/GitoxideLabs/gitoxide/commit/64b29d1371c1a744cb338a3e306d936d635c3db3))
  - Avoid a lane-width shift when graph rendering completes ([`1d86733`](https://github.com/GitoxideLabs/gitoxide/commit/1d86733b9c44299caff9be2615c76653cf991b1e))
  - Switch screens after hidden history reloads ([`f20701a`](https://github.com/GitoxideLabs/gitoxide/commit/f20701a7962208eb88d025e34f3d525cc8dcce30))
  - Separate the inline history status with a spacer ([`fae6622`](https://github.com/GitoxideLabs/gitoxide/commit/fae66224013bee9c7c108cb9f45e8d30ff03dfe9))
  - Reuse the history-view repository during sustained scrolling ([`ad5d527`](https://github.com/GitoxideLabs/gitoxide/commit/ad5d5277d21665181b1118ecb22bb29f61dd032f))
  - Restore Shift-G navigation to the first commit ([`b1f6624`](https://github.com/GitoxideLabs/gitoxide/commit/b1f6624ca0d4806cf111d069054328da9c1e9af3))
  - Lazily load commit metadata from commit graphs ([`5c7cf3e`](https://github.com/GitoxideLabs/gitoxide/commit/5c7cf3e715464955974cf5c1c8415d6544c8e1a7))
  - Merge pull request #2830 from GitoxideLabs/fix-jj-test-on-windows ([`82711e1`](https://github.com/GitoxideLabs/gitoxide/commit/82711e17b5529fe9d0cb52c9c211127900e83c15))
  - Add `gix-tix` archive ignore; make mtime sensitive test always work. ([`bf68622`](https://github.com/GitoxideLabs/gitoxide/commit/bf68622e2883a1559bdb64bb5c91f695e0c273aa))
  - Merge pull request #2834 from GitoxideLabs/tix-improvements ([`2fadbc7`](https://github.com/GitoxideLabs/gitoxide/commit/2fadbc79986d84520ffb7f4ef85dabd0a7469d16))
  - Open the tix commit pane with o ([`3e14d25`](https://github.com/GitoxideLabs/gitoxide/commit/3e14d256ae0dfbafca1f410ddb6645094c048842))
  - Abbreviate matching tix attributions ([`c4f62d9`](https://github.com/GitoxideLabs/gitoxide/commit/c4f62d95366b81d71fa17c9360b7d2848c71bdbc))
  - Show Assisted-by agents in tix ([`f380f8f`](https://github.com/GitoxideLabs/gitoxide/commit/f380f8f0fc2303572cf225a233dc3e5a1e9ba876))
  - Skip the inert tix name mode ([`b2f8783`](https://github.com/GitoxideLabs/gitoxide/commit/b2f8783b06e2eb04fadcae3050f22cb2064ca559))
  - Copy parsed tix authors without re-validation ([`f6ee238`](https://github.com/GitoxideLabs/gitoxide/commit/f6ee2381ca883846ea4ec8287fbb03306e7a8585))
  - Style tix commit message metadata ([`6c033fd`](https://github.com/GitoxideLabs/gitoxide/commit/6c033fd328ae07859d9e57464a3b57419685f5a5))
  - Group tix commit message trailers ([`f7cd04c`](https://github.com/GitoxideLabs/gitoxide/commit/f7cd04c856b5e1329a5d380b54168e195b5b8d55))
  - Show tix copy feedback ([`200dc70`](https://github.com/GitoxideLabs/gitoxide/commit/200dc704c6cd9c18e16b3b47fc6c8be908ca7329))
  - Align tix commit message trailers ([`f71e3eb`](https://github.com/GitoxideLabs/gitoxide/commit/f71e3ebcd524add5d1a526ebbdaa21b432591832))
  - Copy tix commit authors with Y ([`4c05d6c`](https://github.com/GitoxideLabs/gitoxide/commit/4c05d6cfb6bf162d770cc46fdf12aa87e5e510bb))
  - Use alternate screen for the tix commit pane ([`124dd4e`](https://github.com/GitoxideLabs/gitoxide/commit/124dd4e2ff90063ba7ff7ee20d3223d6ddc95ac9))
  - Cycle tix author names with n ([`425bbbb`](https://github.com/GitoxideLabs/gitoxide/commit/425bbbb038e0613333e1ab36b5c6c5ec451110e0))
  - Merge pull request #2831 from GitoxideLabs/tix-improvements ([`9a9a166`](https://github.com/GitoxideLabs/gitoxide/commit/9a9a166f551b187ef953b788538870496d7f6a56))
  - Keep tix graph browsing memory-efficient on large histories ([`2c2bd9c`](https://github.com/GitoxideLabs/gitoxide/commit/2c2bd9cd58bb5b8bdc84a926af0fd875488cb2de))
  - Lower peak memory while completing tix histories ([`fe1de43`](https://github.com/GitoxideLabs/gitoxide/commit/fe1de43f1202bd29646e3f08b03c0c35050dd140))
  - Reduce tix memory use on large histories ([`f878906`](https://github.com/GitoxideLabs/gitoxide/commit/f878906bd1d2ecc85681fb033f9b7a68faf43cd4))
  - Keep tix history loading from caching one-shot objects ([`aec3c35`](https://github.com/GitoxideLabs/gitoxide/commit/aec3c354e65c4f763c72774d8c4def6400ecac33))
  - Show on-demand commit messages in a tix side pane ([`e1daced`](https://github.com/GitoxideLabs/gitoxide/commit/e1daced17b08ff54a8918ced9e4a999375285ec0))
  - Keep tix responsive while computing graph lanes ([`5a8a94b`](https://github.com/GitoxideLabs/gitoxide/commit/5a8a94b651d86eb2ad88bc7b7175823940db56e9))
  - Hide redundant tix status labels ([`e6e56e3`](https://github.com/GitoxideLabs/gitoxide/commit/e6e56e35cbb4a761411402e84529d7deb866720e))
  - Make agent attribution blend with authors in tix ([`2ca0d95`](https://github.com/GitoxideLabs/gitoxide/commit/2ca0d95d3c973b3f54aabf05e85bc7f8306de39a))
  - Choose which references tix displays ([`f4c8f0a`](https://github.com/GitoxideLabs/gitoxide/commit/f4c8f0a2c088f3df5356cf05560ff00c0c26d91b))
  - Merge pull request #2829 from GitoxideLabs/tix-improvements ([`530a399`](https://github.com/GitoxideLabs/gitoxide/commit/530a39900f2fcd760fef275ab40ab84b7c4884d5))
  - Estimate graph width before lanes are ready ([`4e16ae6`](https://github.com/GitoxideLabs/gitoxide/commit/4e16ae61acdbb4d1235a3a6e272832b626a91d6b))
  - Toggle align mode with a single key ([`28fa84d`](https://github.com/GitoxideLabs/gitoxide/commit/28fa84d280ec89fc8da48e43051db9a1ed57d018))
  - Mark the selected line at its right edge ([`ba30a93`](https://github.com/GitoxideLabs/gitoxide/commit/ba30a934d1655010f760a9320efccd5013e7c854))
  - Clear the inline status line on exit ([`ba8163a`](https://github.com/GitoxideLabs/gitoxide/commit/ba8163a0cd9580481fc8eb5f9f9df4ab53f7c374))
  - Merge pull request #2812 from GitoxideLabs/report-july ([`ae8845a`](https://github.com/GitoxideLabs/gitoxide/commit/ae8845a47c4c87e0996a119822106cf09036340b))
  - Apply mailmap to trailer attributions ([`581ea82`](https://github.com/GitoxideLabs/gitoxide/commit/581ea82a0562ea08633cad3d529c3ae3c62e3a6c))

</details>

## 0.1.0 (2026-07-23)

### New Features (BREAKING)

- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `git-features` and `git-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.

### Chore

- <csr-id-3e05ca352597ef5966fa4dc4f52456c2424cddad/> add package.include directives to control which files are packaged.
- <csr-id-17835bccb066bbc47cc137e8ec5d9fe7d5665af0/> bump `rust-version` to 1.70
  That way clippy will allow to use the fantastic `Option::is_some_and()`
  and friends.
- <csr-id-3bd09ef120945a9669321ea856db4079a5dab930/> change `rust-version` manifest field back to 1.65.
  They didn't actually need to be higher to work, and changing them
  unecessarily can break downstream CI.
  
  Let's keep this value as low as possible, and only increase it when
  more recent features are actually used.
- <csr-id-aea89c3ad52f1a800abb620e9a4701bdf904ff7d/> upgrade MSRV to v1.70
  Our MSRV follows the one of `helix`, which in turn follows Firefox.
- <csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/> uniformize deny attributes
- <csr-id-533e887e80c5f7ede8392884562e1c5ba56fb9a8/> remove default link to cargo doc everywhere

### Documentation

- <csr-id-64ff0a77062d35add1a2dd422bb61075647d1a36/> Update gitoxide repository URLs
  This updates `Byron/gitoxide` URLs to `GitoxideLabs/gitoxide` in:
  
  - Markdown documentation, except changelogs and other such files
  where such changes should not be made.
  
  - Documentation comments (in .rs files).
  
  - Manifest (.toml) files, for the value of the `repository` key.
  
  - The comments appearing at the top of a sample hook that contains
  a repository URL as an example.
  
  When making these changes, I also allowed my editor to remove
  trailing whitespace in any lines in files already being edited
  (since, in this case, there was no disadvantage to allowing this).
  
  The gitoxide repository URL changed when the repository was moved
  into the recently created GitHub organization `GitoxideLabs`, as
  detailed in #1406. Please note that, although I believe updating
  the URLs to their new canonical values is useful, this is not
  needed to fix any broken links, since `Byron/gitoxide` URLs
  redirect (and hopefully will always redirect) to the coresponding
  `GitoxideLabs/gitoxide` URLs.
  
  While this change should not break any URLs, some affected URLs
  were already broken. This updates them, but they are still broken.
  They will be fixed in a subsequent commit.
  
  This also does not update `Byron/gitoxide` URLs in test fixtures
  or test cases, nor in the `Makefile`. (It may make sense to change
  some of those too, but it is not really a documentation change.)

### New Features

- <csr-id-21401427be1873e72dce7a802587571543e529e7/> add configurable terminal screen modes.
- <csr-id-e8a9649f01f6d99d2fff5d11885d32b5eabb7727/> limit commit selection highlighting.
- <csr-id-7118a844ff07f6be2396fa7b85943551a7ebc6d0/> mailmap support with 'm' toggle.
  Additionally, dim disabled toggles.
- <csr-id-cdbe465db8828a412164873242db8214f5b43baa/> show bots and commit attributions in tix
  Highlight authors identified by the Codex and Claude email addresses, and expose recognized contribution trailers alongside the primary author. Group actors by trailer kind and keep trailer metadata enabled by default behind a dedicated toggle.
  
  The regression fixture covers bot authors, bot co-authors, mixed-case trailer tokens, all recognized attribution kinds, repeated kinds, and malformed actor values. UI coverage verifies grouping, colors, bracketed bot names, and both metadata toggles.
  
  Validated with:
  - GIX_TEST_IGNORE_ARCHIVES=1 cargo test -p gix-tix --features sha1
  - cargo check -p gix-tix --no-default-features --features sha256
  - cargo clippy -p gix-tix --all-targets --features sha1 --no-deps
  - cargo fmt --all -- --check
- <csr-id-fed0051609450abf49c6aeebdfa36e191f4292c7/> hide revision ancestry in tix
- <csr-id-6e8f282c0e79dad8f759af04cd82d861bf62cc0d/> keep tix available as a standalone binary
- <csr-id-31a94aa8e268fb9e3442ce786788624938fce275/> add tix to the gix CLI
- <csr-id-da73da10fd22581be22c890a130bfded6a781376/> use tig colors in tix
- <csr-id-dcfe626bf13245aeb5bc3b5e82cbca187075cc87/> add horizontal paging to tix
- <csr-id-f9482d5dadcdd5abd57a1d8ab445ce1cf04a98dc/> toggle special references in tix
- <csr-id-e63ffb7fe68829f0534e8d3706e358cf70b6f53a/> show commit dates and author names in tix
- <csr-id-74784783c2557450d48578cd7472fe5f9ad28e8d/> draw commit graph lanes in tix
- <csr-id-1cec12b3192445c53e2fe7716d71c262139f764c/> add Vim-style page scrolling to tix
- <csr-id-5deecf27c4f6fe2d7e6479f5ab3ea39251157109/> let tix quit when history loading completes
- <csr-id-5704260ee85a6ede0326ebb18fbaf34dfd361a8b/> add the Ratatui tix binary
  Turn gix-tix into the installed tix executable and render its streaming history with Ratatui. The terminal loop accepts multiple revision tips, defaults to HEAD, keeps input responsive with bounded event draining, supports paging/tail navigation and cancellation, and copies full object IDs through OSC52.
  
  Use the latest Rust version requested for this binary. Ratatui TestBackend verifies row, decoration, selection, and footer rendering; key mapping and model/history tests cover the remaining behavior.
  
  Post-implementation Linux checkout observations: first paint and quit completed within 0.11s; the history walker visited 1,352,640 commits in 7.24s with 1,148,321,792 bytes maximum RSS. For reference, git rev-list --count took 0.61s and git log --oneline --decorate took 14.55s. These are observations only, with no optimization threshold.
  
  Validated with cargo test -p gix-tix, cargo clippy -p gix-tix --all-targets -- -D warnings, cargo check -p gix-tix, and cargo build --release -p gix-tix.

### Bug Fixes

- <csr-id-b5e7a45a4b86ba00670ec3b1fdf8905a9eb6ad00/> better memory handling (use less)
- <csr-id-3502897677d75a5900f88595c9e47f7a8c313cf3/> ignore broken references in tix decorations
- <csr-id-ceabbbccf7850c89767ea3b41378f36ddf470967/> require explicit hash selection for gix-tix
- <csr-id-77876668e5b3944d55cdd2d90a69382443eed3bf/> keep tix metadata visible on wide graphs

### Performance

- <csr-id-40e105647b970e312dff92b677f3f77be14d2bdc/> render tix reactively at most 60 fps
- <csr-id-48c925ad849911ac21cad2e569899e397cca4216/> intern author names in tix
- <csr-id-def11571c40b3c94472e9fc88db46fa8dab3f611/> store commit titles in an arena
- <csr-id-640af5d456b7b834365fc06328e62a80c6666edb/> speed up tix on million-commit histories
- <csr-id-db9b2a1ce4a4c844c193fe2732c32e80c27610be/> avoid waiting and formatting hidden tix rows

### Commit Statistics

<csr-read-only-do-not-edit/>

- 72 commits contributed to the release.
- 32 commits were understood as [conventional](https://www.conventionalcommits.org).
- 2 unique issues were worked on: [#325](https://github.com/GitoxideLabs/gitoxide/issues/325), [#691](https://github.com/GitoxideLabs/gitoxide/issues/691)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#325](https://github.com/GitoxideLabs/gitoxide/issues/325)**
  - Add the tix history and application model ([`774f856`](https://github.com/GitoxideLabs/gitoxide/commit/774f856f32d626506deda2917a974191ec69f32e))
  - Update changelog ([`7882203`](https://github.com/GitoxideLabs/gitoxide/commit/7882203f558c98b18a381ec763ff1242c396046e))
  - Empty crate for 'tix' tool ([`2efed08`](https://github.com/GitoxideLabs/gitoxide/commit/2efed088c572380a152f75dc7200f13fe3b055ad))
- **[#691](https://github.com/GitoxideLabs/gitoxide/issues/691)**
  - Set `rust-version` to 1.64 ([`55066ce`](https://github.com/GitoxideLabs/gitoxide/commit/55066ce5fd71209abb5d84da2998b903504584bb))
- **Uncategorized**
  - Update changelogs prior to release ([`cb6ec7d`](https://github.com/GitoxideLabs/gitoxide/commit/cb6ec7dce283943d811b1600b577f586d7a13e1f))
  - Release gix-trace v0.1.21, gix-validate v0.11.3, gix-path v0.12.3, gix-utils v0.3.5, gix-config-value v0.19.0, gix-prompt v0.16.0, gix-sec v0.14.2, gix-url v0.37.0, gix-credentials v0.39.0, safety bump 18 crates ([`f0ec710`](https://github.com/GitoxideLabs/gitoxide/commit/f0ec71076aa1cef3181b77946ee556a89c651b8e))
  - Add configurable terminal screen modes. ([`2140142`](https://github.com/GitoxideLabs/gitoxide/commit/21401427be1873e72dce7a802587571543e529e7))
  - Limit commit selection highlighting. ([`e8a9649`](https://github.com/GitoxideLabs/gitoxide/commit/e8a9649f01f6d99d2fff5d11885d32b5eabb7727))
  - Better memory handling (use less) ([`b5e7a45`](https://github.com/GitoxideLabs/gitoxide/commit/b5e7a45a4b86ba00670ec3b1fdf8905a9eb6ad00))
  - Mailmap support with 'm' toggle. ([`7118a84`](https://github.com/GitoxideLabs/gitoxide/commit/7118a844ff07f6be2396fa7b85943551a7ebc6d0))
  - Merge pull request #2813 from GitoxideLabs/tix-authors ([`dbe7bb6`](https://github.com/GitoxideLabs/gitoxide/commit/dbe7bb6ff0ac53a3056f81cc181411d0d3bfbc3f))
  - Show bots and commit attributions in tix ([`cdbe465`](https://github.com/GitoxideLabs/gitoxide/commit/cdbe465db8828a412164873242db8214f5b43baa))
  - Merge pull request #2809 from GitoxideLabs/gix-tix-mvp ([`443b401`](https://github.com/GitoxideLabs/gitoxide/commit/443b401730e91503666192f502556f334049fbc0))
  - Explain `gix tix` and that it's an experiment ([`b9c0c80`](https://github.com/GitoxideLabs/gitoxide/commit/b9c0c80976da1ec5dd36c7f385d45146eb068947))
  - Ignore broken references in tix decorations ([`3502897`](https://github.com/GitoxideLabs/gitoxide/commit/3502897677d75a5900f88595c9e47f7a8c313cf3))
  - Require explicit hash selection for gix-tix ([`ceabbbc`](https://github.com/GitoxideLabs/gitoxide/commit/ceabbbccf7850c89767ea3b41378f36ddf470967))
  - Hide revision ancestry in tix ([`fed0051`](https://github.com/GitoxideLabs/gitoxide/commit/fed0051609450abf49c6aeebdfa36e191f4292c7))
  - Render tix reactively at most 60 fps ([`40e1056`](https://github.com/GitoxideLabs/gitoxide/commit/40e105647b970e312dff92b677f3f77be14d2bdc))
  - Intern author names in tix ([`48c925a`](https://github.com/GitoxideLabs/gitoxide/commit/48c925ad849911ac21cad2e569899e397cca4216))
  - Keep tix available as a standalone binary ([`6e8f282`](https://github.com/GitoxideLabs/gitoxide/commit/6e8f282c0e79dad8f759af04cd82d861bf62cc0d))
  - Store commit titles in an arena ([`def1157`](https://github.com/GitoxideLabs/gitoxide/commit/def11571c40b3c94472e9fc88db46fa8dab3f611))
  - Add tix to the gix CLI ([`31a94aa`](https://github.com/GitoxideLabs/gitoxide/commit/31a94aa8e268fb9e3442ce786788624938fce275))
  - Use tig colors in tix ([`da73da1`](https://github.com/GitoxideLabs/gitoxide/commit/da73da10fd22581be22c890a130bfded6a781376))
  - Add horizontal paging to tix ([`dcfe626`](https://github.com/GitoxideLabs/gitoxide/commit/dcfe626bf13245aeb5bc3b5e82cbca187075cc87))
  - Toggle special references in tix ([`f9482d5`](https://github.com/GitoxideLabs/gitoxide/commit/f9482d5dadcdd5abd57a1d8ab445ce1cf04a98dc))
  - Keep tix metadata visible on wide graphs ([`7787666`](https://github.com/GitoxideLabs/gitoxide/commit/77876668e5b3944d55cdd2d90a69382443eed3bf))
  - Show commit dates and author names in tix ([`e63ffb7`](https://github.com/GitoxideLabs/gitoxide/commit/e63ffb7fe68829f0534e8d3706e358cf70b6f53a))
  - Speed up tix on million-commit histories ([`640af5d`](https://github.com/GitoxideLabs/gitoxide/commit/640af5d456b7b834365fc06328e62a80c6666edb))
  - Avoid waiting and formatting hidden tix rows ([`db9b2a1`](https://github.com/GitoxideLabs/gitoxide/commit/db9b2a1ce4a4c844c193fe2732c32e80c27610be))
  - Draw commit graph lanes in tix ([`7478478`](https://github.com/GitoxideLabs/gitoxide/commit/74784783c2557450d48578cd7472fe5f9ad28e8d))
  - Add Vim-style page scrolling to tix ([`1cec12b`](https://github.com/GitoxideLabs/gitoxide/commit/1cec12b3192445c53e2fe7716d71c262139f764c))
  - Let tix quit when history loading completes ([`5deecf2`](https://github.com/GitoxideLabs/gitoxide/commit/5deecf27c4f6fe2d7e6479f5ab3ea39251157109))
  - Apply repository formatting to tix ([`d928f86`](https://github.com/GitoxideLabs/gitoxide/commit/d928f8673784ac0b756680ed27bbbd7830b6f60e))
  - Add the Ratatui tix binary ([`5704260`](https://github.com/GitoxideLabs/gitoxide/commit/5704260ee85a6ede0326ebb18fbaf34dfd361a8b))
  - Merge pull request #2568 from GitoxideLabs/dependabot/cargo/cargo-56d6b174d8 ([`ab2fee1`](https://github.com/GitoxideLabs/gitoxide/commit/ab2fee14651202fcb7b3d8178932090c73492014))
  - Update crates to Rust 2024 edition ([`2cb17b2`](https://github.com/GitoxideLabs/gitoxide/commit/2cb17b2e7f6009693a55af907614f705a29d8c29))
  - Remove rust_2018_idioms lint declarations ([`e10d5f6`](https://github.com/GitoxideLabs/gitoxide/commit/e10d5f662df2ee05f973a3167ad215a330ee74e1))
  - Raise MSRV for hash dependency updates ([`3675a8d`](https://github.com/GitoxideLabs/gitoxide/commit/3675a8d61b17845a783bc27912a3f52ac273a4af))
  - Merge pull request #2518 from GitoxideLabs/improvements ([`444a92b`](https://github.com/GitoxideLabs/gitoxide/commit/444a92b0fa1df406cf2f36f8dbe82c2859e04e0b))
  - Add package.include directives to control which files are packaged. ([`3e05ca3`](https://github.com/GitoxideLabs/gitoxide/commit/3e05ca352597ef5966fa4dc4f52456c2424cddad))
  - Merge pull request #2217 from GitoxideLabs/copilot/update-msrv-to-rust-1-82 ([`4da2927`](https://github.com/GitoxideLabs/gitoxide/commit/4da2927629c7ec95b96d62a387c61097e3fc71fa))
  - Update MSRV to 1.82 and replace once_cell with std equivalents ([`6cc8464`](https://github.com/GitoxideLabs/gitoxide/commit/6cc84641cb7be6f70468a90efaafcf142a6b8c4b))
  - Merge pull request #1762 from GitoxideLabs/fix-1759 ([`7ec21bb`](https://github.com/GitoxideLabs/gitoxide/commit/7ec21bb96ce05b29dde74b2efdf22b6e43189aab))
  - Bump `rust-version` to 1.70 ([`17835bc`](https://github.com/GitoxideLabs/gitoxide/commit/17835bccb066bbc47cc137e8ec5d9fe7d5665af0))
  - Merge pull request #1624 from EliahKagan/update-repo-url ([`795962b`](https://github.com/GitoxideLabs/gitoxide/commit/795962b107d86f58b1f7c75006da256d19cc80ad))
  - Update gitoxide repository URLs ([`64ff0a7`](https://github.com/GitoxideLabs/gitoxide/commit/64ff0a77062d35add1a2dd422bb61075647d1a36))
  - Merge branch 'global-lints' ([`37ba461`](https://github.com/GitoxideLabs/gitoxide/commit/37ba4619396974ec9cc41d1e882ac5efaf3816db))
  - Workspace Clippy lint management ([`2e0ce50`](https://github.com/GitoxideLabs/gitoxide/commit/2e0ce506968c112b215ca0056bd2742e7235df48))
  - Merge branch 'msrv' ([`8c492d7`](https://github.com/GitoxideLabs/gitoxide/commit/8c492d7b7e6e5d520b1e3ffeb489eeb88266aa75))
  - Change `rust-version` manifest field back to 1.65. ([`3bd09ef`](https://github.com/GitoxideLabs/gitoxide/commit/3bd09ef120945a9669321ea856db4079a5dab930))
  - Merge branch 'maintenance' ([`4454c9d`](https://github.com/GitoxideLabs/gitoxide/commit/4454c9d66c32a1de75a66639016c73edbda3bd34))
  - Upgrade MSRV to v1.70 ([`aea89c3`](https://github.com/GitoxideLabs/gitoxide/commit/aea89c3ad52f1a800abb620e9a4701bdf904ff7d))
  - Release gix-tix v0.0.0, gix-note v0.0.0, gix-lfs v0.0.0, gix-fetchhead v0.0.0, gix-sequencer v0.0.0, gix-rebase v0.0.0 ([`0199927`](https://github.com/GitoxideLabs/gitoxide/commit/019992765d3cfc2627cf57e82771c006726c8fbc))
  - Update license field following SPDX 2.1 license expression standard ([`9064ea3`](https://github.com/GitoxideLabs/gitoxide/commit/9064ea31fae4dc59a56bdd3a06c0ddc990ee689e))
  - Merge branch 'corpus' ([`aa16c8c`](https://github.com/GitoxideLabs/gitoxide/commit/aa16c8ce91452a3e3063cf1cf0240b6014c4743f))
  - Change MSRV to 1.65 ([`4f635fc`](https://github.com/GitoxideLabs/gitoxide/commit/4f635fc4429350bae2582d25de86429969d28f30))
  - Merge branch 'main' into auto-clippy ([`3ef5c90`](https://github.com/GitoxideLabs/gitoxide/commit/3ef5c90aebce23385815f1df674c1d28d58b4b0d))
  - Merge branch 'blinxen/main' ([`9375cd7`](https://github.com/GitoxideLabs/gitoxide/commit/9375cd75b01aa22a0e2eed6305fe45fabfd6c1ac))
  - Include license files in all crates ([`facaaf6`](https://github.com/GitoxideLabs/gitoxide/commit/facaaf633f01c857dcf2572c6dbe0a92b7105c1c))
  - Merge branch 'rename-crates' into inform-about-gix-rename ([`c9275b9`](https://github.com/GitoxideLabs/gitoxide/commit/c9275b99ea43949306d93775d9d78c98fb86cfb1))
  - Adjust to renaming of `git-tix` to `gix-tix` ([`531003b`](https://github.com/GitoxideLabs/gitoxide/commit/531003bb03dd83e8870643bbf114008a367c6599))
  - Rename `git-tix` to `gix-tix` ([`5cd02dc`](https://github.com/GitoxideLabs/gitoxide/commit/5cd02dcc56eda79888f1d1344031744457fc04fa))
  - Merge branch 'main' into http-config ([`bcd9654`](https://github.com/GitoxideLabs/gitoxide/commit/bcd9654e56169799eb706646da6ee1f4ef2021a9))
  - Merge branch 'version2021' ([`0e4462d`](https://github.com/GitoxideLabs/gitoxide/commit/0e4462df7a5166fe85c23a779462cdca8ee013e8))
  - Upgrade edition to 2021 in most crates. ([`3d8fa8f`](https://github.com/GitoxideLabs/gitoxide/commit/3d8fa8fef9800b1576beab8a5bc39b821157a5ed))
  - Merge branch 'main' into index-from-tree ([`bc64b96`](https://github.com/GitoxideLabs/gitoxide/commit/bc64b96a2ec781c72d1d4daad38aa7fb8b74f99b))
  - Merge branch 'main' into remote-ls-refs ([`e2ee3de`](https://github.com/GitoxideLabs/gitoxide/commit/e2ee3ded97e5c449933712883535b30d151c7c78))
  - Merge branch 'docsrs-show-features' ([`31c2351`](https://github.com/GitoxideLabs/gitoxide/commit/31c235140cad212d16a56195763fbddd971d87ce))
  - Uniformize deny attributes ([`f7f136d`](https://github.com/GitoxideLabs/gitoxide/commit/f7f136dbe4f86e7dee1d54835c420ec07c96cd78))
  - Remove default link to cargo doc everywhere ([`533e887`](https://github.com/GitoxideLabs/gitoxide/commit/533e887e80c5f7ede8392884562e1c5ba56fb9a8))
  - Merge branch 'main' into repo-status ([`4086335`](https://github.com/GitoxideLabs/gitoxide/commit/40863353a739ec971b49410fbc2ba048b2762732))
  - Release git-tix v0.0.0 ([`31d1882`](https://github.com/GitoxideLabs/gitoxide/commit/31d18826514c65e281f13986123df7c58b3f88b4))

</details>

## v0.0.0 (2023-08-17)

### Chore

- <csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/> uniformize deny attributes
- <csr-id-533e887e80c5f7ede8392884562e1c5ba56fb9a8/> remove default link to cargo doc everywhere

### New Features (BREAKING)

- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `git-features` and `git-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.
