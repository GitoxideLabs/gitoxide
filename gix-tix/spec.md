# gix-tix specification

This document describes the intended behavior of `tix` on this branch. It is the
behavioral contract for future changes; implementation details belong here only
when they preserve responsiveness, bounded memory, Git compatibility, or resource
lifetime.

## Purpose and invocation

`tix` is a minimal, `tig`-inspired commit-history browser optimized for large
repositories. It must remain useful on histories as large as the Linux kernel
without trading responsiveness for metadata that is not visible.

- `tix [REVISION]...` shows commits reachable from the supplied revisions, or
  from `HEAD` when none are supplied.
- Standalone `tix` opts into `gix/error-print-location`, so errors returned from
  `main()` include captured caller locations. Alternate formatting omits them.
- Standalone `tix` also saves unhandled errors and panics to its daily diagnostic
  log, including discovery failures, errors after command or terminal teardown,
  and worker-thread panics. Errors retain their full cause chain and caller
  locations; panics retain their message, location, thread name, and a backtrace
  even when `RUST_BACKTRACE` is disabled. Fatal records identify the process and
  launch directory, independently of the current tracing subscriber and `--trace`.
  Logging is synchronous and best effort: an unavailable log directory does not
  replace the original failure. Stderr output, exit status, and terminal cleanup
  remain intact.
- Standalone `tix` accepts `-t|--trace` up to four times. One occurrence emits
  forest-formatted info events, two emit forest-formatted debug events, three
  emit flat debug events, and four emit flat trace events. `gix tix` inherits
  the same option from `gix` instead of repeating it after the subcommand.
  Traces are buffered independently of progress and printed to stderr after the
  command and any terminal UI teardown. Forest output uses `gix-trace`, keeps
  worker spans and events in their spawning tracing tree, and retains the latest
  values of fields recorded after a span starts. Flat output includes completed spans.
  Explicit trace setup precedes standalone repository discovery, reports setup
  failure, and emits a start event even for non-interactive commands.
  History-view options cannot be combined with a subcommand; use `--` before a
  revision whose name is also a command.
- `tix worktrunk`, its visible `tix wt` and `tix worktree` aliases, and `tix worktrunk switch`
  open an existing-worktree picker above a fully interactive Tix history. The
  list occupies no more than half the terminal, with its status/search line
  below it as a separator from the history. Moving its cursor immediately paints
  the new selection without changing repository state and requests its history
  preview. If that preview is not ready, the previous history remains
  visible, marked loading, and read-only; completion activates only the latest
  selection. Each activation refreshes its tree and worktree-change diffs.
  `j`/`k`, Down/Up, and `Ctrl-N`/`Ctrl-P` move down/up by one worktree.
  `PageUp` and `PageDown` move by the visible list height. `/` opens a
  case-insensitive fuzzy search over worktree names; edits and navigation paint
  and preview the current match, `Ctrl-P` and `Ctrl-N` move up and down, `Enter`
  selects it immediately, and `Escape` cancels the search and restores its
  starting selection.
  `Tab` focuses history and `Escape` returns from root history to the list.
  `Enter` selects the worktree and exits the picker. Selection hands its path
  to the shell wrapper, or prints it on stdout without shell integration, just
  like an explicit switch target. It does not open another history session.
  `d` twice removes a clean selected linked worktree; `D` twice removes it while
  discarding changes. A different key cancels the confirmation, and `Escape`
  cancels it without closing the picker. The launch and main worktrees cannot be
  removed, and locked worktrees direct the user to the CLI's double-force form.
  Removal uses the sole background-task slot, reports phased progress, and
  immediately selects and previews the surviving row at the same index (or the
  previous final row). A safe removal also deletes its logical local branch when
  exactly one inferred local default exists and the observed branch tip is
  already its ancestor. A concurrent branch move retains the branch and warns;
  configuration cleanup failure warns that the branch was removed but its
  configuration remains.
  Compact `Worktree`, `Status`, `Base ±`, and `Commits ↕` columns distinguish
  the launch, main, and linked worktrees and stream their dirty state, upstream
  ahead/behind counts, and additions and removals against the unambiguous
  inferred hidden base. Additions and ahead counts are green; removals and behind
  counts are light red, while a selected row retains its cyan background. The
  list omits redundant branch and absolute-path columns. Space pressure removes
  the left side of worktree names first while retaining an ellipsis and suffix.
  Detached worktrees use
  their symbolic `refs/worktree/tix/pins/HEAD` branch when present. Without a
  configured upstream, ahead/behind is omitted unless exactly one hidden tip
  identifies the comparison history.
- `tix worktrunk show` prints that table without opening a terminal UI. It waits
  for every worktree's dirty state, ahead/behind relation, and base diffstat,
  then writes every row without colors, selection, or name truncation.
- `tix worktrunk switch TARGET [--path PATH]` and `tix worktrunk switch
  --new-branch NAME [--path PATH]` select without opening the picker. `TARGET`
  is an exact existing worktree path or local branch; an unchecked-out branch
  gets a linked worktree at `PATH`, or beside the main worktree as
  `<repository>.<branch>` with slashes replaced by dashes. Remote-tracking
  branches are never inferred. `--new-branch` creates a missing local branch at
  the logical Tix HEAD, while reusing it unchanged if it already exists.
  Creation returns the canonical path recorded by Git so later selection of the
  same worktree is stable.
- `tix worktrunk switch --detach [COMMIT] [--path PATH]` creates a new linked
  worktree with a detached `HEAD`. `-d` is the short form of `--detach`, and it
  cannot be combined with `--new-branch`. `COMMIT` accepts a full or abbreviated
  commit hash or another Git revision resolving to a commit. Omitting it uses
  the source's actual `HEAD`, even when a symbolic Tix HEAD pin remembers a
  branch at a different commit. The new worktree starts with that commit's
  checked-out tree and index. Without `--path`, the destination is beside the
  main worktree as `<repository>.<seven-digit-commit-hash>`; occupied paths gain
  `-2`, `-3`, and so on, so repeated invocations create separate worktrees.
  Successful creation hands off or prints the canonical destination just like
  branch-based creation. Invalid or non-commit targets and an unborn default
  `HEAD` fail before creating a worktree.
  Creation from a source worktree creates or reuses an ordinary symbolic pin
  there targeting `worktrees/<new-worktree-id>/HEAD`, whether attached or detached
  and regardless of existing pins.
  The pin follows later commits and checkouts in the new worktree, including
  changes made outside Tix, and brings that tip into the source's history.
  The new worktree and bare source repositories receive no pins.
  The relationship consists solely of this pin;
  there is no separate parent/offspring metadata. A failure to create the
  worktree adds no pin; a later pinning failure reports the already-created
  worktree's path.
- `tix worktrunk match [NEW_BRANCH]` matches the current linked checkout to
  the default sibling path used by `switch`. It requires an unlocked worktree
  attached to a local branch, not a detached HEAD with a remembered Tix pin.
  It refuses occupied destinations before renaming. When given a different
  local branch name, it runs `git branch -m` first, preserving branch config
  without replacing another branch. It uses `git worktree move` only if the
  path differs, keeping the index and local changes. Git's restrictions on
  moving worktrees (including submodules) apply. If the move fails with the
  source still in place, Tix attempts to undo the branch rename and reports
  both failures if that also fails. The two operations are not atomic.
  Success hands off or prints the resulting root even when already matched.
  If Git moved the directory before failing, Tix hands off the new location
  and reports failure rather than renaming the branch back.
- `tix worktrunk remove [TARGET] [-f...] [-D|--force-delete]` removes a linked
  worktree with Git's force levels: no `-f` protects changes and submodules, one
  `-f` discards them, and two or more also override a lock. An omitted target
  selects the current linked worktree. It safely deletes an associated
  non-default branch only when it is merged into the one inferred local default;
  `--force-delete` skips the mergedness check but still retains the inferred
  default branch. Branch cleanup failure is a warning after successful worktree
  removal and distinguishes a retained branch from a removed branch whose
  configuration remains. Success hands the shell to the main worktree, or to the
  parent of the common Git directory when no main worktree exists; without shell
  integration that destination is printed on stdout. If removal of the current
  worktree fails after deletion starts, the shell still moves there while
  preserving the failure status.
- `tix worktrunk shell-init SHELL` prints a `wt` wrapper for Bash, Zsh, Fish,
  Nushell, or PowerShell. The wrapper lets a successful selection change the
  calling shell's directory and returns to its prompt, allowing the shell's
  terminal CWD integration to run before the user opens Tix again. Setup output
  never edits shell profiles. `gix tix` emits a wrapper
  which consistently invokes `gix tix` instead. During each invocation, Bash,
  Zsh, Fish, and PowerShell wait at the filesystem root so the calling shell's
  current-directory handle cannot prevent worktree movement or removal on Windows.
  PowerShell moves both its shell location and native process directory.
  `TIX_WORKTRUNK_CWD` preserves the launch directory for repository discovery and
  relative arguments in both `tix` and `gix tix`. A handoff selects the
  final shell directory even after command failure; without a handoff, the
  wrapper restores the launch directory, including on picker cancellation.
  Nushell's virtual directory changes cannot release the native process handle;
  on Windows it must be started outside a worktree that will be removed.
  Handoff rejects non-Unicode
  worktree paths rather than passing a corrupted path to the shell.
- `tix show [-x HIDDEN...] [--no-auto-hide] [TIP...]`, also available through
  the visible `tix status` alias, prints the complete
  history view without opening a terminal UI. Tips default to `HEAD`, and
  applicable pins participate exactly as they do in the history view. Output
  uses the history view's graph lanes and default metadata, without colors,
  selection, clipping, or a footer. The current `HEAD` uses the history view's
  `@` node even when detached; a base separator places it after `base`. Each visible
  root replaces its ordinary row
  with a centered `──── base <metadata> ────` separator; distinct roots therefore
  delineate their trees while retaining the commit's markers and metadata. Each
  seven-character commit hash is followed by its seven-character reverse-hex
  change ID. Colliding or duplicated prefixes remain visible and receive a `💥`
  gutter marker.
- Plain history and rebase-todo metadata quote control characters, quotes,
  and backslashes for display. This includes commit titles,
  author names from commits or mailmap, and todo anchor titles. Quoting does not
  alter the todo's commands or reference state.
- `tix travel [--stash] [--materialize-conflicts] (REVSPEC | --to first|parent|child|tip)`
  performs the same detached checkout, pending-rebase replay, stash handling,
  and pin reconciliation as TUI time travel. Plain travel carries local changes;
  `--stash` saves them at the departure commit before travelling and restores
  them on return. Automatic review-boundary stashing applies in both modes.
  Its target may also be an unambiguous reverse-hex change-ID prefix from the
  default Tix view. Branch and commit-hash targets use the same inferred hidden
  history boundaries as change-ID and relative travel. Hidden ancestry remains
  read-only even when it contains old pending-rebase markers; an explicitly
  selected hidden commit is checked out without replay. Pending work above the
  boundary replays only within the departure-to-destination scope described below.
  `parent` and `child` move one edge from `HEAD`; `first` selects its oldest reachable
  root and `tip` its reachable leaf, considering only commits visible in the
  default view. Multiple direct or terminal candidates are reported with their
  commit and change IDs and must be selected with a direct `tix travel REVSPEC`.
  Stashing travel to the current `HEAD` is a no-op; plain travel may replay or
  refresh that destination itself.
  A detached source may travel to a descendant without a pin, but travelling to
  an ancestor or unrelated commit requires an existing current-worktree pin at
  `HEAD` or a descendant. An attached source is preserved through the singleton
  HEAD-pin rules. A conflicting replay is published only when explicitly
  materialized; earlier completed replay steps retain their updates.
  An accepted conflict writes the checkout and provisional index,
  then exits with an error so resolution cannot be mistaken for completion.
- `tix stash` uses the TUI's staged-first save and associates the stash with
  the `HEAD` commit.
- `tix transplant ROOT [--leaf TIP ... | --subtree] (--copy | --move)
  (--fork | --insert) (--above DEST | --below DEST)
  [--materialize-conflicts[=CONTINUE]]` applies the same tree selection and
  transplant rules as the TUI. Root alone selects one commit; repeated leaves
  select inclusive root-to-leaf paths, and `--subtree` selects every eligible
  descendant. Overlapping paths and duplicate leaves are normalized. Operands
  accept Git revisions or unambiguous reverse-hex change-ID prefixes from the
  default Tix view. The copy/move, fork/insert, and placement choices are required.
  Success prints the transplanted root's commit/change IDs followed by reference
  rewrites. A conflict changes nothing unless explicitly materialized into the
  shared rebase continuation workflow below. Bare `--materialize-conflicts` saves
  the pause internally; `=CONTINUE` additionally exports a todo, and `=-` exports
  to stdout. Optional filenames always require `=`.
- `tix op`, also spelled `tix op log`, prints the current worktree's complete
  retained operation history to stdout, newest first. Each operation has a
  numbered position, `applied` or `undone` status, and its title; `@` marks the
  current position. Position zero always appears as `start of undo history`,
  and an empty queue prints only that marked starting position. Positions
  describe the queue and cannot be used as operation selectors. The log remains
  available when conflicts or active reviews prevent applying an operation.
- `tix op undo` and `tix op redo` immediately cross one eligible operation
  without confirmation or adding a new history entry. They report the crossed
  operation's title and resulting undo/redo counts to stderr. With no eligible
  step they report `nothing to undo` or `nothing to redo` to stderr and succeed;
  failures return an error. A new recorded operation after undo discards the
  remaining redo entries. Undo/redo reject an unresolved current index before
  changing references, queue position, index, or files. A pending commit marker
  alone does not block them once the index is resolved. A saved active rebase
  blocks undo, redo, and clear until it completes or is stopped; its accumulated
  changes become one undo entry at that point.
  Existing checked-reference updates, affected-worktree preflight, rollback,
  and review restrictions apply, including the review-finish exception below.
- `tix op clear` atomically, silently, and idempotently deletes the current
  worktree's undo and redo queue. It does not apply or reverse queued operations,
  change their recorded references, or affect another worktree's queue. These
  operation commands are also available under `gix tix`. They replace
  `tix admin clear-undo` without retaining the `admin` group or compatibility
  aliases.
- `tix enrich commit todo [--clear] [REVSPEC]`, `tix enrich commit note
  [REVSPEC] [-m MESSAGE ... | -f FILE]`, `tix enrich commit git-note
  [REVSPEC] [-m MESSAGE ... | -f FILE]`, `tix enrich tree
  checks-pass [MESSAGE | --clear | --show] [--revision REVSPEC]`, and `tix enrich patch refackiewed [--clear]
  [REVSPEC]` expose the TUI's enrichment actions without opening it.
  Targets default to `HEAD` and accept Git revisions or unambiguous
  reverse-hex change-ID prefixes from the default Tix view. Todo and patch commands
  idempotently set their marker, or clear it with `--clear`. Checks-pass without a
  message toggles the result; a positional string replaces the single result and
  its optional message, and an empty string explicitly sets a plain check mark.
  `--clear` removes both mark and message. Setting the same result again leaves
  notes and undo history unchanged. `--show` prints the full stored checks-pass
  message to stdout, retaining its emoji, body, and exact bytes without adding a
  newline or applying display formatting. A plain check mark succeeds with empty
  output; an unmarked tree fails with a diagnostic on stderr and no stdout.
  Querying cannot also supply a message or `--clear` and never changes notes,
  undo history, HEAD, index, or worktree. Message bytes are retained without requiring
  a commit-message format. Checks-pass uses `--revision` for its target so arbitrary
  text, including a revision name, remains an unambiguous message. Note commands use
  Git's editor by default. Like `tix reword`, repeated `-m/--message` values form
  paragraphs and `-f/--file` reads a complete message from a file, or standard
  input with `-`. Explicit input replaces the note without opening an editor;
  for example, agents can use `tix enrich commit note "$fixup_change" --file "$note_file"`.
  Both input paths use the existing whitespace cleanup, preserve comment-looking
  lines and other enrichments, remove empty notes, and leave unchanged notes and
  undo history alone. Mutation output
  starts with the target's abbreviated commit and change IDs before its status.
  The patch and checks-pass commands write their status to stderr. Marking a legacy patch can
  rewrite its commit to add the identity described below; the status then
  identifies the rewritten commit.
- `tix new [--index | --worktree | --worktree-untracked] [--allow-empty] [--todo]
  [--author "Name <email>"] [-m MESSAGE ... | -f FILE]` creates a child of `HEAD`, or a root commit for
  unborn `HEAD`, with the same signing, editor, enrichment, lazy-rebase, and
  worktree-safety rules as `a w`. By default a changed index wins and tracked
  worktree changes are used only when the index is unchanged. `--index` uses
  only the index delta; `--worktree` applies only unstaged tracked-worktree
  changes to the `HEAD` tree and omits staged-only changes. `--worktree-untracked`
  additionally includes non-ignored untracked files. An unchanged selected tree
  is rejected unless `--allow-empty` is given. Message files,
  repeated messages, standard input, editor bypass, and `--author` follow
  `tix reword`; the author uses the prepared new-commit date. `--todo` enables
  the new commit's editable Todo header.
- `tix reword REVSPEC [--author "Name <email>"] [-m MESSAGE ... | -f FILE]`
  applies the same signing,
  lazy-rebase, mutable-ref, and worktree-safety rules as the TUI. Without either
  message option it opens the standard Markdown reword document. Repeated
  `-m/--message` values form paragraphs; `-f/--file` reads the complete message
  from a file, or from standard input when given `-`. Explicit sources bypass
  the editor and do not add suggested trailers. `--author` replaces the author
  actor while preserving its date. Without an explicit message it prefills the
  normal editor document; with one it is applied non-interactively. A commit
  reachable from `HEAD` within the edit scope can be reworded without a pin,
  including detached `HEAD` itself. Checked-out descendants replay eagerly and
  `HEAD` keeps its attached or detached state. Any other target requires a
  current-worktree Tix pin at that commit or a descendant. As with `tix travel`,
  an unambiguous default-view change-ID prefix may replace the Git revspec;
  every such covering pin participates so retained forks are rewritten together.
  Eligibility is checked before the editor opens, and an unchanged document is
  an explicit no-op. Editor documents also contain commented `Todo` and
  `Message:` enrichment headers. An uncommented bare `Todo` enables the flag;
  commenting or deleting it disables the flag. `Message:` accepts one title
  line. Editing that title preserves an existing message body byte-for-byte,
  while commenting, deleting, or emptying the header removes the whole message.
  Explicit `-m` and `-f` messages preserve enrichments.
- Primary command output follows every displayed abbreviated commit hash with
  its reverse-hex change ID. The two abbreviations have equal widths. This
  applies to mutation results, rewritten-ref mappings, pins, stash and travel
  notices, raw commit labels in `ref-tree`, and visible commit identifiers in
  rebase todos. Diagnostics on stderr and the full object IDs in the hidden
  `tix-rebase-state-v3` block remain unchanged.
- `-x/--hide REVSPEC` excludes the revision and its reachable ancestry. The
  option may be repeated.
- `-h/--help` prints Clap's standard help for `tix` and every subcommand.
- Diagnostics retain underlying causes when adding command or argument context,
  including encoding failures when OS-string conversions fail. Git paths,
  reference names, and configured commands that cannot be represented natively
  produce errors before their associated command is launched.
- `--quit-on-finish[=INPUTS]` exits after traversal, lane computation, and one
  completed frame, for measurement and non-interactive inspection. Optional
  characters are replayed as read-only keyboard input before the retained final
  frame, allowing navigation such as `--quit-on-finish=jjjl`. Inputs that would
  mutate the repository, launch another program, or copy data are ignored. The
  frame is drawn on the normal screen and remains visible after exit. It may be
  combined with the target-less worktrunk picker forms; there inputs use the
  picker bindings and wait for each selected preview, and the final frame waits
  for every worktree's status and graph metadata.
- `--no-alt-screen` runs the interactive UI in a full-height inline viewport on
  the normal screen for debugging only, retaining its frame and panic output.
  Use `tix show` for one-off queries. Input handling otherwise matches the
  default interactive mode.
- `tix rebase todo [-x HIDDEN...] [--no-auto-hide]
  [--onto REV | --update-base] [TIP...]`
  writes a self-contained Markdown history-rebase plan to stdout. Visible tips
  default to `HEAD`, and an ambiguous derived fork point is an error. The editable
  scope includes every visible descendant of that fork point, regardless of
  commit timestamps or pins on ancestor commits. Retained hidden pins without
  visible descendants do not add editable fork points. With `--update-base`, the
  uniquely derived fork point is rebased onto the same newer hidden local branch
  tip offered by TUI `rebase-update`; absence of such a tip
  is an error. The resulting `(updated-base)` plan remains actionable when saved
  unchanged. `--update-base` and an explicit `--onto` are mutually exclusive.
  `--edit-and-apply` opens the same plan with Git's configured editor and applies
  it when the editor exits. It also accepts `--materialize-conflicts[=CONTINUE]`
  to opt into the same saved-conflict workflow as `tix rebase apply`; the option
  requires `--edit-and-apply`. While a rebase is paused, plain `tix rebase todo`
  exports its saved remaining todo without requiring a hidden boundary. Its
  `--edit-and-apply` form edits that continuation. Scope and target options are
  rejected until the active operation is completed or stopped.
- `tix show`, `tix ref-tree`, and `tix rebase todo` automatically infer default
  branches with `gix::Remote::default_branch()`, without contacting remotes.
  It reverse-maps each symbolic `refs/remotes/<remote>/HEAD` target through that
  remote's own fetch refspecs, including custom tracking destinations; mappings
  from other remotes do not affect its result. Only branch sources identified
  in `refs/heads/` (including exact `heads/<name>` sources) qualify, and existing
  local commit branches with those names are added to the explicit hidden
  revisions. Multiple remote defaults are deduplicated; invalid remote
  configurations and stale, direct, ambiguous, unmappable, missing, and
  non-commit results are ignored. At least one explicit or inferred hidden
  revision is required by commands that need a hidden boundary. `--no-auto-hide` disables
  inference for these commands. A directly launched interactive history applies
  explicit `-x` filters immediately. `tix -X` / `tix --auto-hide`, also available
  through `gix tix`, applies the same inferred local defaults at startup and adds
  them to any explicit `-x` exclusions. Without inferred defaults or explicit
  exclusions, history stays visible. Without `-X`, explicit filters are not
  broadened by inference, and invalid explicit filters do not fall back to
  inferred ones. Without either flag, interactive history starts in full and
  makes the inferred local defaults available to `Shift-H` / `v h`.
  The toggle shows or hides all explicit and inferred exclusions together.
  Worktrunk previews start with inferred exclusions applied.
- `tix rebase apply [FILE]` applies such a plan from a file, or from standard
  input when `FILE` is omitted or `-`. Removing its state comment or emptying the
  document cancels successfully; malformed or unsupported state is an error.
- By default, a todo conflict changes nothing. Explicit
  `--materialize-conflicts[=CONTINUE]` accepts the partial result, checks out the
  conflicting commit with its provisional index, and saves an editable continuation
  inside the current worktree's Git metadata. Bare opt-in needs no output file.
  A path-placement conflict can have only stage-zero entries. Its saved operation
  is ready to continue with the provisional placement or with staged changes.
  On Unix, the provisional index is written with the repository's
  `core.sharedRepository` policy.
  `=CONTINUE` additionally creates a new export file; `=-` explicitly writes the
  todo to stdout. Optional filenames require `=` and never consume a positional
  input file. Export errors prevent materialization. Materialization exits
  unsuccessfully so scripts cannot mistake a pause for completion.
- `tix rebase status [--porcelain]` reports the saved operation, conflict commit,
  remaining steps (including the unresolved command and remaining folds), and
  `conflicted`, `ready`, or `blocked` readiness. Inspection never resumes or
  amends a commit. Porcelain output consists of one `key value` per line:
  `state`, `operation`, `remaining`, `conflict`, and an optional `reason` with
  escaped control characters. With no active operation it prints only
  `state none` and succeeds. Human-readable status and todos are primary stdout
  data; mutation guidance and diagnostics go to stderr.
- `tix rebase continue [--materialize-conflicts[=CONTINUE]]` consumes the staged
  resolution and resumes the saved todo without an editor or automatic staging.
  Every subsequent conflict requires fresh materialization opt-in, too. A
  refused conflict leaves the saved record, refs, index, and worktree unchanged.
  Existing edited-file / `tix rebase apply FILE` workflows can continue the same
  active operation. An unrelated todo is rejected until the operation is stopped.
- `tix rebase stop` idempotently forgets remaining work while preserving partial
  commits, the index, and working files. It records the accumulated operation for
  undo and releases the active record; there is no abort/rollback command.
  Unreadable state can also be stopped, with a diagnostic if its undo payload
  cannot be recovered. Inspection and conflict-resolution amendments remain
  available while paused; unrelated Tix mutations are blocked.
- Accepted plan-rebase and transplant pauses use one active record per worktree
  at `refs/worktree/tix/rebase`, pointing to an internal metadata commit. It stores
  the existing continuation todo, operation label, expected HEAD identity, and
  accumulated undo ref changes. Parent edges retain required commit objects
  through Git GC. Metadata refs and commits stay out of selectable history.
  State publication participates in checked history updates and rollback;
  publication failures restore the staged resolution as well as references.
  An unfinished publication remains visibly blocked if its rollback cannot
  finish. Each accepted pause or Tix resolution amendment publishes a checked
  successor record. Completion/stop publish the grouped undo entry and remove
  the record together. Competing continuations are guarded by its expected OID;
  a worktree-local publication lock also excludes stop through checkout and rollback.
  Ordinary lazy replay, travel conflicts, and native Git rebases do not create
  these shared sessions.
- Editor-launching commands honor Git's normal editor selection and
  `GIT_EDITOR` overrides it. Editors inherit the standard streams and, on
  Windows, share Tix's console, including when invoked through a shell.
- Revisions must resolve and peel to commits. Invalid or non-commit visible
  revisions are errors. An unavailable hidden revision emits a warning and is
  ignored when another hidden revision resolves; if none resolve, startup fails.
  During a history refresh, a hidden branch that disappears is skipped, and
  remaining exclusions still apply.
- References that disappear during enumeration are ignored. Other errors while
  reading references are reported.
- The interactive UI owns the alternate screen by default. `--no-alt-screen`
  instead draws interactively on the normal screen for debugging; `tix show` is
  the non-interactive command for one-off queries. Raw mode, focus reporting,
  mouse capture, and enhanced keyboard reporting are restored on every exit path.
  Recognized Kitty-compatible terminals receive an arrow mouse pointer while
  input is captured, independently of graphical tile support. Exiting, panic
  cleanup, and suspending for external programs return to a text-selection
  pointer and release the override where supported; resuming restores the arrow.
  Unknown and multiplexed terminals receive no pointer-shape commands.
  Shutdown leaves the alternate screen without clearing it or writing afterward.
  `--quit-on-finish` draws without input reporting on the normal screen.
- `SIGTERM`, `SIGINT`, and Unix `SIGHUP`/`SIGQUIT` request shutdown through
  `gix`'s shared interrupt flag. The UI exits successfully through normal quit
  bookkeeping and terminal cleanup, including removal of its Kitty images.
  On Unix the main UI wakes on shutdown signals. On other platforms and in the
  built-in diff viewer, input waits check for shutdown at least every 250 ms.
  History loading, graph refresh, line-count batches,
  worktree status, and supported `gix` operations observe shared cancellation;
  standalone commands also install the `gix` signal handler. Existing host
  handlers retain their callback and grace count. A repeated signal can force
  termination without cleanup; `SIGKILL` and `SIGSTOP` cannot be handled.
  An operation without a cancellation checkpoint, an external subprocess, or
  protected worktree removal can delay exit until it finishes.
- Closed terminal input (EOF or a permanent read error) fails promptly even
  without `SIGHUP`, exits through terminal cleanup, and releases process-owned
  descriptors instead of spinning in input reads. A disconnected terminal
  may reject restoration commands; shutdown must still release its handles.
- `Ctrl-C` exits immediately from any normal tix focus without recovery
  bookkeeping. Each deliberate `q` press returns from the ref-tree to history
  first, then closes the commit message, then disables both changes panes
  regardless of focus, then quits. Closing panels also works while a user
  background task is running. With both views closed, `q` quits from history,
  including while a conflict or rebase
  continuation is suspended, except while a user background task is running;
  then it reports that Ctrl-C is required to force exit. Before a normal exit,
  tix journals ordinary materialized reference progress and drops only in-memory
  candidates; saved plan continuations remain active across either exit path.
  Exiting never rolls repository state back. `Escape` in a focused changes
  block returns focus to history without closing it. Quit key repeats and
  releases do not dismiss another panel or exit the application.

## History model

### Traversal and projection

- Traversal streams commits before graph-lane computation finishes. The footer
  reports the number received while loading and switches to the selected row
  number after completion. Every visible root starts at `#0`; descendants use
  their on-screen row distance from that root. A merge reachable from multiple
  visible roots uses the visually closest root, so only one count is shown.
- Commit topology, commit time, and generation are loaded through the same
  commit-graph-or-ODB lookup model as `gix-traverse`. A small object cache avoids
  repeated ODB decoding during a walk.
- Metadata already decoded from ODB is retained. Metadata omitted because a
  commit came from the commit-graph is populated lazily for visible rows.
- The persistent graph is append-only and index-addressed, with one compact copy
  of each commit and flat parent edges. View refreshes project rows from this
  cache and stop walking when complete cached ancestry is reached.
- Editable-scope and inspected-metadata membership live in the cached topology
  nodes. Descendant and ref-tree membership use index-addressed bitmaps instead
  of duplicating commit IDs. IDs without a cached node or display row retain
  sparse fallback membership until they are cached.
- Display rows are cached in first-insertion order; the ID lookup retains both
  a direct shared row reference and its position, so repeated loads replace the
  same slot without adding an indirection to row lookup. The cache retains its
  own positions while background workers own or extend the topology graph.
  Visible rows retain shared references for direct navigation and drawing.
  These representations store no compressed data and preserve constant-time
  membership and ID lookups.
- Views without hidden tips reuse their reachable scope directly and omit
  hidden-branch target analysis. Lane construction releases ordering scratch
  before building the retained layout and computes visual counts from its
  indexed parent edges without a second ID lookup table.
- Lane parent and child adjacency use contiguous offset and index arrays.
  Neighbor order and direct slice access are preserved without allocating a
  separate child vector for every row.
- One persistent graph is shared by every worktrunk preview. Resolving another
  worktree adds only missing ancestry for its visible and hidden tips; selection
  switches the active rev-set without rebuilding or rewalking cached topology.
  Worktree ahead/behind and comparison-base discovery use this graph rather than
  independent ancestry walks. The picker extends the graph for all worktree heads
  in one background metadata pass before idle preview warming, so table completion
  neither serializes one graph refresh per row nor blocks terminal input.
- Local branch targets are reverse-indexed. Configured upstream targets are added
  as internal traversal tips so ahead/behind calculations have complete ancestry
  without a second repository walk.
- Shallow boundaries are honored. Parent topology needed by future projections,
  hidden expansion, and ahead/behind calculations must not be pruned with the
  currently visible lane graph.

### Hidden history

- Hidden ancestry is removed from the selectable view by default. Direct parents
  that connect visible history to hidden history remain as boundary rows. Hidden
  view tips, including pins, reveal their hidden commits down to those shared
  bases, using the same boundary styling and read-only behavior. Older shared
  ancestry stays hidden. The projection follows the current view tips, including
  after restarting Tix; unpinning hides any rows no remaining tip needs. With no
  visible stack, only the applicable hidden tips are shown.
- Boundary rows retain graph styling and are normally dimmed in terminal-default
  colors. A base with a newer hidden branch tip uses a subtle red background with
  readable text, including when selected. Boundary rows can be selected, paged
  to, restored as a selection, copied, and inspected.
  They cannot be reworded, deleted, or signature-verified. During review-base
  selection, only an eligible base boundary remains selectable among hidden rows.
  They may be used for time travel or as the anchor of an independent transplant.
  A boundary with visible descendants offers the history-rebase editor,
  including when those descendants fork into multiple linear stacks. Retained
  hidden pins without visible descendants remain inspectable but do not offer
  rebasing; hidden-only views still support empty-stack rebases.
- If a boundary has exactly one leaf among its visible descendants, selecting it
  uses the boundary-to-leaf tree comparison for the changes block and selection
  diff-stat. Forks which merge back into one leaf qualify; multiple surviving
  leaves retain the boundary commit's ordinary parent diff. Enter opens the same
  complete branch diff, labelled `<base>..<leaf>`.
- Hidden revisions do not change the default reference display mode.
- `Shift-H`, or `v` then `h`, toggles the full hidden projection using explicit
  exclusions, or inferred integration branches when no exclusions were given.
  The direct shortcut works from history and focused changes panes, including while a
  shortcut group is open. An open command popup consumes it as query text.
  Toggling preserves the selected commit when it still exists and otherwise
  selects the newest selectable row.
- When a hidden revspec names a local branch, its best common base with the
  visible tips permanently shows `⇣N` after the commit title when that branch has
  `N` commits not reachable from the view. The terminal edge pushes the marker
  left over a clipped title when necessary. A blank margin remains on each side.
  The cached history graph supplies the base and count; unrelated refs and
  zero-count relations add no marker. If multiple hidden branches share a base,
  the largest count is shown and its tip is retained as the update target; equal
  counts choose a deterministic object ID.

### Row content and visual states

- A row contains graph lanes, a seven-character object ID, optional references,
  author date by default, author and attribution information, markers, and title.
  Simple lane turns use rounded corners in both the TUI and `tix show`; merge
  tees and crossings remain orthogonal so every commit still occupies one row.
- Interactive history and ref-tree views use Kitty graphics in recognized Kitty,
  WezTerm, and Ghostty terminals after verifying protocol support.
  Commit circles connect continuously to their actual parents and children;
  tips and roots have no invented continuation. History routes preserve their
  actual endpoints, using consistent cell proportions to keep
  their angle continuous across cells. Repeated lane shifts form straight
  diagonals instead of horizontal and vertical steps. Direction changes between
  rows use aligned rounded chamfers, trimming each adjoining segment by one cell
  width, capped at 40% of the row height. Shallow turns reduce that distance when
  needed to keep the highlighted stroke and antialiasing inside the adjoining
  routes' tiles. Each corner follows a quadratic curve sampled into six segments,
  tangent to the adjoining straight runs.
  Collinear segments and commit positions retain their geometry. At commit
  departures and multi-route junctions, branches ease out of or into a vertical
  leg with a local quadratic elbow. Departing legs use half of the edge's
  available height; arriving legs use the bottom quarter of the row, keeping
  passing rails below a commit marker when they join its outgoing connection.
  Passing rails have a small gap around markers they do not connect to, while
  actual incoming stems and child departures stay connected. The elbows stay
  within their row and existing lane span. Neighboring rows use the resulting
  straight-run directions so the curves remain aligned. Both rows share every
  sample of a boundary curve, including incoming node stems; two context rows
  above and below the viewport keep the shape independent of scrolling and lane
  checkpoints. At unrelated crossings
  the steeper path has a small underpass gap; equal slopes use a consistent
  direction to choose the underpass, including at cell boundaries and incoming
  node stems. Gaps follow the overpassing stroke so shallow crossings keep
  their colors distinct too. A pending navigation route takes crossing priority and
  uses a thicker cyan stroke while preserving node colors. Signature colors, review
  diamonds, compressed-history rings, HEAD `@`, and navigation labels remain.
  Graphical history keeps each child-to-parent connection separate until the
  actual parent marker. Connections sharing a commit column use adjacent slots
  spaced one third of a terminal cell apart; the established first-parent route
  retains the column center and the other slots sit to its right. Slots are
  reserved from the complete displayed history, including connections whose
  children have not been drawn yet, so scrolling and later arrivals do not
  reassign them. Commit columns are at least one terminal cell apart. Their
  spacing follows the rightmost active strand, retaining at least two thirds
  of a cell before the next column. Future child connections do not reserve
  whitespace; bundles widen only as those connections appear, without reusing
  or reassigning their slots.
  Metadata alignment and horizontal scrolling include the expanded graph width.
  Each strand retains its own color and navigation selection, including after
  its child scrolls beyond a lane checkpoint. The text and ref-tree layouts
  retain their compact shared rails.
  Route colors follow first-parent ancestry through commit and column changes,
  including scrolling and ref-tree connector rows. New tips and side parents
  take distinct available palette slots, reusing the least-used slot when all
  are occupied. Each new route is younger than the active routes, independently
  of its lane or palette index. First parents inherit that age and color; when
  first-parent routes meet, the older route owns the shared tail even if a
  younger side route reached the ancestor first. Secondary-parent links never
  replace an existing route's ownership. Joining branches keep their colors up
  to the junction, where the shared stroke takes its owner's color. Crossing
  routes retain separate colors within a cell, independently of node status
  colors and text graph styling.
  Stroke coverage averages four subpixel samples to keep diagonal and curved
  routes visually as heavy as vertical ones. Color priority at joins remains
  independent of antialias coverage inside overlapping strokes, preserving the
  shared route's color.
  Rasterization skips route segments outside the cell and pixels outside each
  route's stroke and antialias bounds. Crossing detection still uses complete
  routes, so this culling preserves coverage, colors, and overpass gaps.
  Crossing gaps prepare their segment direction, squared length, and squared
  clearance once per tile. Per-pixel gap checks compare squared distances,
  avoiding repeated geometry calculations and square roots except near the
  strict clearance boundary, where the original distance calculation preserves
  floating-point rounding and pixel coverage.
  Unknown terminals, terminal multiplexers, invalid reported pixel dimensions,
  other native query errors, and diagnostic `--quit-on-finish` output use the
  existing text graph. On Unix, startup sends a one-pixel direct graphics query
  before keyboard input starts. Only an `OK` reply matching the query's image ID,
  followed by the device-attributes completion reply, enables graphics. Rejected
  or missing replies, including Ghostty with `image-storage-limit=0`, retain the
  text gutter. Detection has a 100 ms deadline, skips prequeued input, and leaves
  input after the completion reply queued. Late and partially read graphics
  replies are suppressed by built-in input handling. Platforms without a safe
  raw query reader use the text graph. `tix show` remains plain text.
- Graph tiles use reported terminal cell pixel dimensions when available. When
  the native pixel-size query is unsupported, a bounded 32x64
  raster is used instead. Explicit one-cell Kitty placements let the terminal
  scale those tiles to its actual font size without adding input queries.
  Tiles are uploaded lazily using quiet, chunked direct transfers. Graphical
  draws wrap image uploads, deletions, text changes, and placements in one
  synchronized terminal update, so terminals
  present the completed draw without exposing intermediate missing tiles.
  Placement commands and their cursor save/restore sequence share one write
  per frame, avoiding a stdout lock for every formatting fragment. Draw
  errors end synchronization, and panic restoration resumes presentation before
  releasing images. Repeated cells reuse uploaded images, with a
  cache belonging to that Tix instance. Every simultaneously visible variant
  can remain graphical, even when a wide history exceeds the 1,024-image reuse
  target. Unused images are evicted under pressure, and draws and clears reclaim
  unused excess so the cache stays bounded by the larger of that target and
  the visible variants. Per-image placement counts keep cache eligibility
  independent of the number of visible graph cells. Replaced cells and overlays
  release their image-use counts before allocating replacement tiles. Eviction
  waits until all placements in the draw are counted, so early cache misses
  cannot evict images needed later in the same frame. During a draw the cache
  can temporarily retain the previous frame's images alongside new variants;
  the completed draw restores the reuse bound. Within a draw, displaced
  placements of the same image move to their new cells without deletion; only
  unmatched placements are deleted. Released placement IDs are recycled without
  aliasing live uses, and ID exhaustion falls back to text. Reuse pools never
  survive a draw or keep evicted images alive. Resizing rebuilds tiles as needed.
  Suspension for an external program, normal exit, errors, and panic restoration release the
  instance's images before restoring the terminal, without deleting other
  applications' images. Normal-screen exit restores textual graph cells before
  deleting images. Default foreground/background colors follow the detected
  terminal colors. On Unix, interactive views also query the terminal's sixteen
  ANSI palette entries before starting keyboard input, using Kitty OSC 21 with
  an OSC 4 fallback when the terminal does not answer the first query. Palette
  queries share the existing 100 ms startup color-detection budget, run before
  graphics detection, and never run during drawing or scrolling. Text-only
  views use the same palette. The ANSI query skips prequeued input and stops
  reading at its device-attributes reply, leaving following input queued. Late
  color replies, including an ANSI reply partially read before the deadline,
  are filtered out of built-in input handling. Only a complete palette replaces the fallback;
  unsupported platforms, unavailable colors, and failed queries retain the
  existing graphical colors. Named and low indexed marker colors resolve through
  the detected palette, matching text. The eight route slots use theme magenta,
  yellow, blue, green, bright yellow, red, bright magenta, and default foreground;
  previews use bright cyan. Palette slots may have identical RGB values in a
  theme; route identities remain distinct. Higher indexed colors retain the
  standard xterm RGB mapping. Colors are sampled at startup; changing the terminal
  theme while Tix is running does not rebuild the cached images.
  No tile files or shared-memory objects are retained.
  Kitty shared memory is a local transfer mechanism that the terminal unlinks
  after reading; it cannot share the terminal's uploaded tiles between Tix
  instances and offers little benefit for these small, reused tiles.
- The date's trailing space uses the row's default colors, leaving a one-column
  margin before the author even on selected rows.
- When the current worktree HEAD is in an active review tree, its nearest review
  root and all descendants are drawn before other ready branches. Ambiguous
  unrelated review roots retain the ordinary history order.
- The commit marker is blue when unsigned, yellow when signed but unverified or
  being verified, green when verified, and bright red when verification fails.
- The current `HEAD` commit, including a review commit, uses `@` instead of the
  normal commit disc. The marker is italic when HEAD is attached to a branch and
  keeps the same signature and selection coloring. It remains visible when textual
  reference labels are hidden, and textual `HEAD` is never rendered alongside it.
- At startup, the current worktree's `@` row becomes selected as soon as it is
  loaded, unless the user navigates first. Once the viewport is known, the row
  is centered with normal history-boundary clamping so surrounding commits are
  visible. While the row is unselected, its title is shown in reverse video and
  `@` is bold; the selected row's normal inversion replaces that title emphasis
  while keeping `@` bold.
- Branch labels use yellow throughout history, including local, remote-tracking,
  checked-out, and remembered branches. Tags use magenta, with bold text for
  annotated tags.
- Local branches checked out in other worktrees are displayed as `short-name@`.
  The current worktree's symbolic branch is displayed as `@short-name`.
  A detached foreign worktree is shown as `directory@` in light blue at its actual `HEAD`,
  without a pin marker. Its symbolic HEAD pin is shown separately as `★branch`
  at that branch's actual tip. The worktree administration name is used when no
  directory basename is available. A detached current worktree is identified by
  the graph `@` alone and has no redundant `@directory` label. Identical labels
  are deduplicated.
- An unselected commit checked out by any foreign worktree gives only its title
  the background shade derived for the commit pane, or an underline when color
  detection is unavailable, whether that worktree is attached or detached and even
  when reference labels are hidden. The current worktree's reverse-video title
  takes precedence when both point to the same commit; selection clears either
  title emphasis.
- When reference labels are hidden, worktree labels are visible only on the
  selected row. Stale, malformed, unborn, and otherwise unreadable worktree
  entries are skipped without failing history loading.
- The selected row uses `>` at the left. If the displayed worktree block is dirty,
  `🫟` is shown at the `HEAD` row instead; a separately selected row retains `>`.
- A selected row at the current worktree is inverted from its left edge through
  the final displayed title character. Any other selected row is inverted through
  its non-title metadata, leaving the final space and title uninverted. The graph
  background is derived from the commit-marker color. The selected row's
  right-hand tail and contextual information remain separate, have blank margins,
  and never invert an adjacent character.
- A compared merge parent is cyan, including its commit marker, and its hash is
  inverted.
- Rows outside active review-base reachability are dimmed. When a changes block has
  focus, history is dimmed but its contextual selection information and main
  status line remain prominent.

### Metadata and attribution

- Mailmap resolution is enabled by default and is obtained from a non-isolated
  repository. For commit authors and structured attribution trailers, lookup
  preserves significant whitespace before the name separator and inside email
  addresses.
- Recognized attribution trailers are `Co-authored-by`, `Assisted-by`,
  `Reviewed-by`, `Acked-by`, `Tested-by`, and `Signed-off-by`.
- Every displayed `Assisted-by` value is classified as an agent. Agent names are
  bracketed and agent emails are never displayed.
- Attribution keys with identical displayed actor lists are grouped, for example
  `Co, A: [GPT 5.6]`.
- Actors whose email ends in `@users.noreply.github.com` are italicized.
- Actors matching Git's configured author are bold bright cyan, distinct from
  other actors' regular green. Both identities are resolved through the mailmap
  before comparing names and emails, including when raw names are displayed.
- Full-actor mode shows author emails and attribution actors but hides the commit
  title. Classified agent emails remain hidden.
- A commit message containing `--- agent` or `<!-- agent -->` receives a bright
  purple `[A]` before its title.
- A commit with notes in the configured notes ref receives a matching `[N]`.
  Notes are loaded lazily for visible commits.
- A commit whose tree matches its first parent's tree receives a bold yellow
  `[empty]` badge before its title. Roots compare with the empty tree, and pending
  replays use the retained display parent. An unavailable shallow parent doesn't
  receive a badge. The badge remains visible in compact and full-actor modes;
  `tix show` and rebase-todo annotations retain it without color. This flag is
  cached with commit metadata and computed from tree IDs without tree or blob reads.
- `n g` edits the selected commit's note in `core.notesRef`, or
  `refs/notes/commits` when it is unset. The action is available on every
  selected commit, including immutable hidden boundaries. Empty content removes
  the note and unchanged content is a no-op.
- Every operation that actually rewrites a commit copies its default-ref Git
  note to the successor while retaining the predecessor note. Notes that converge
  through a squash are concatenated in source order with a blank line. A split
  copies the source note only to its rewritten lower identity; inserted and
  dropped commits do not propagate notes. The notes ref changes atomically with
  the other rebase refs and participates in rollback.
- Commit enrichments are stored separately as Git notes headed at the worktree-local
  `refs/worktree/tix/enrich` ref. Enrichments are keyed by the commit's effective
  change ID and use human-readable Git config. Independent `[commit]` keys store
  `todo = true` and an optional multiline `note` value.
  Consequently, rewritten commits retain their metadata and commits sharing a
  change ID share it as well. Malformed enrichments are ignored for display and
  diagnosed, while mutation refuses to overwrite them.
- Tree enrichments use the same human-readable Git config format in notes headed
  at `refs/worktree/tix/enrich-tree`. They are keyed directly by tree object ID;
  `[tree] checks-pass = true` and its optional `checks-pass-message` value form
  one result that applies to every commit with that exact tree and naturally
  disappears when a rewrite changes the tree. Replacing the result replaces its
  message; clearing it removes both keys. A message without an enabled mark is
  never displayed.
- Todo, note, checks-pass, and refackiewed enrichments receive leading `🚧`, `📝`,
  `✔️`, and `✨` markers in that order before the graph, with no gap between them
  or the following status field. The dedicated field remains visible alongside
  selection, dirty-worktree, and conflict markers.
  `tix show` emits the same field and aligns unmarked rows when any displayed
  commit has an enrichment. The TUI reserves two cells for each marker so an
  enrichment update never shifts the graph or selection columns. A checks-pass
  message beginning with an emoji uses that entire grapheme instead of `✔️`,
  including modifiers, flags, keycaps and joined sequences. The emoji and following
  whitespace are omitted from the displayed message, while stored text is unchanged.
  Emoji-only messages show just the gutter marker. Rebase todos use the same marker.
- Only the selected history row prefixes its commit title with its note title,
  using black text on a yellow background followed by one unstyled space.
  A checks-pass message title follows the note title in black on green, then the
  commit title. Both use the ordinary infallible commit-message title/body parser.
  The commit pane displays the enrichment note, the checks-pass title and body in
  green, then the commit message, with separators between them. Unselected rows
  and `tix show` retain only the commit title.
- `tix forge sync` refreshes GitHub Actions state for the forge repository
  selected from the active branch's fetch remote, including the remembered
  branch while detached, then the default or sole GitHub fetch remote. It uses
  HTTPS via `gix-reqwest` and makes one request for up to
  100 recent workflow runs. Within each workflow, event and head branch, the
  newest run for a commit supersedes earlier runs. Across workflows, active runs
  take precedence, then failure, incomplete results, and success.
- On macOS, in a trusted Git directory, `tix.forge.githubKeychainService` and
  `tix.forge.githubKeychainAccount` together select a generic password item in the
  login Keychain. Only user Git config supplies the selector. Manual sync and the
  initial foreground configuration of automatic polling resolve the item. The
  background worker uses the resulting sensitive bearer header in memory for
  `https://api.github.com`. Changes to the selector or item take effect in a new
  Tix session. A lookup error pauses automatic polling and leaves the last
  observation available as stale. Sync without a selector is anonymous, as is
  sync on other platforms. An anonymous rate-limit delay gives way to the
  authenticated budget when credentials become available.
- Forge CI observations are cached by full commit SHA under the worktree's Git
  directory at `tix/forge/github/<owner>/<repo>/ci.json`. The TUI and `tix show`
  place `⏳`, `🟢`, `🔴`, or `⚪` beside existing enrichments for queued or running,
  passed, failed, or incomplete CI. A selected row shows its status and identifies
  PR CI, which GitHub can run on a merge result while reporting the PR head SHA.
  A different commit with the same tree has its own CI result.
- The interactive history view synchronizes forge CI in a background worker.
  When a GitHub fetch remote is available for the worktree, the command palette
  (`p`) and Actions menu (`a g`) offer **Forge sync** in history and the ref-tree.
  Manual sync starts a background refresh regardless of the polling interval
  and reports completion or errors in the active view. History and the ref-tree
  use the background progress area while a sync is running.
  An in-flight refresh for the same forge target prevents a duplicate request.
  `tix.forge.syncInterval` sets the interval in seconds and defaults to 120.
  Set it to zero for manual sync only. With automatic sync enabled, regaining
  terminal focus refreshes authenticated CI once the cached observation is at
  least `tix.forge.focusFreshness` seconds old. The setting defaults to 30.
  The same window delays focus retries after a failed sync. GitHub's reported
  rate limit delays all requests. Errors retain the last observation and the TUI
  marks it stale. `tix show` and `--quit-on-finish` read cached results.
- Interactive Tix publishes the OSC 1337 user variable `remote-branch-ci-status`
  on startup and when its value changes. It reads the active branch's configured
  remote-tracking tip for the selected forge when that commit is in the history
  view. Queued or running CI yields `pending`, failed CI yields `failure`, and
  passed CI yields `success`. A tip outside the history view or an unavailable
  result, including incomplete CI, unsets the variable with the name-only
  `SetUserVar=remote-branch-ci-status` payload.
- Commit and selected-note titles render Markdown styling. Block-shaped title
  output is flattened onto the single history row; plain command output retains
  the rendered text without terminal styling. Markdown code preserves the
  surrounding foreground and background with bold emphasis; first-level headings
  use bold, underlined cyan text without imposing a background color.

### Patch identity and enrichment

- A patch identity describes a commit's changes relative to its first parent;
  roots use the empty tree. Merges use their first parent regardless of the
  parent chosen for viewing a diff. Commit messages, actors, timestamps,
  signatures, and unrelated tree content do not identify the patch.
- The identity is stored only in a commit extra header:
  `patch-id v1 <ghij> <base-tree-hex> <result-tree-hex>`. The fingerprint uses the
  repository's object hash algorithm and encodes every hash byte in lowercase
  base four with the alphabet `ghij`: 80 characters for SHA-1 or 128 for SHA-256.
  The two ordinary hexadecimal tree IDs record the
  first-parent and result trees used to calculate it. A conflicted placeholder
  instead carries `patch-id v1 unavailable`.
- Version 1 processes changed leaf entries in byte-path order and includes
  their exact paths, entry modes, and change kind. Renames are conservatively
  represented as a deletion and an addition. Whole-file additions and deletions
  use the content's object ID; mode-only changes need no blob reads. Binary
  changes containing NUL bytes and submodule changes use the old and new object
  IDs, without needing to resolve submodule commits.
- Modified text uses raw repository bytes and a fixed Histogram diff, independent
  of Git diff configuration, attributes, filters, text conversion, or the selected
  UI diff algorithm. Removed and added bytes form separate ordered streams with
  explicit lengths. Line numbers, unchanged context, hunk boundaries, and the
  interleaving of removals with additions are excluded; whitespace, line endings,
  missing final newlines, and each stream's byte order remain significant.
  Moving the same edits through changed context therefore preserves identity
  when those streams stay the same.
- Final commit creation and replay calculate or refresh the header before
  signing. An existing header whose base and result tree IDs still match is
  reused without tree walks, blob reads, or text diffs. Otherwise, matching
  previous and current changed-leaf records allow reuse with updated tree IDs
  and no blob reads; differing records require fingerprinting. Missing old tree objects
  disable this reuse without preventing calculation from the current trees.
  Metadata-only rewrites do not backfill missing identities in legacy commits.
- Lazy rebases retain the old header without calculating a new identity or
  authorizing enrichment changes. Display validates its result tree against the
  retained commit tree and its base tree against the recorded original parent,
  or the recorded merge source's first parent. Pending signatures do not hide
  a matching patch. Existing `✨` approval remains visible with its normal glyph;
  the commit disk's color continues to indicate pending replay without another
  gutter marker. Completed replay refreshes the identity and keeps approval only
  if the resulting patch matches an approved version. Mismatched tree IDs and
  unresolved conflicts have no displayable patch identity. Unresolved optional AutoMerge inputs
  stay pending and muted while other inputs rebuild; staging a resolution does
  not make their placeholder trees replayable before amend or continuation.
  A malformed or duplicate header is
  diagnosed and ignored for display, and can be replaced when a final rewrite
  refreshes it. Missing or mismatched identities show no patch enrichment or separate
  stale-identity highlight.
- Patch enrichments are human-readable Git config notes at the worktree-local
  `refs/worktree/tix/enrich-patch` ref, keyed by the effective Tix change ID.
  Each `[patch "v1:<ghij>"]` section stores `refackiewed = true` for that patch
  version. Explicit marking or finishing a review creates approval. The same
  change and patch share it across rewrites, but an unrelated change with the same patch does
  not. Editing a patch hides its old approval; returning to that approved patch
  restores the marker. Updating or clearing one version preserves other
  versions and unknown fields. Malformed notes are diagnosed and ignored for
  display, and mutations refuse to overwrite them. Tree checks remain keyed
  by the exact tree at `refs/worktree/tix/enrich-tree`.
- `n r` toggles refackiewed and is searchable by that name in the command menu.
  With a current header, it changes only the patch notes and is available even
  on immutable boundaries and AutoMerges. Without a header, marking requires
  an ordinary commit eligible for rewording: it calculates the identity and
  rewrites the commit while preserving its author, message, tree, staged
  changes, and worktree bytes. Final descendants remain final under the
  metadata-only rewrite rule. The header, approval, and dependent ref rewrites
  publish atomically and form one undoable operation. Clearing an unmarked legacy
  commit is a no-op. Stale or unavailable identities must complete replay
  before they can be marked or cleared.
- History display, `tix show`, and rebase-todo rendering only validate existing
  headers against commit metadata and read the corresponding notes. They never
  hash patches, diff trees or blobs for identities, write headers or notes, or
  start patch-hashing workers. Legacy commits are not automatically scanned or
  backfilled. Visible-row enrichment caches hold detached display state and
  follow the ordinary repository-fill lifetime and refresh rules.

### Selection context

- When tree changes are displayed, non-zero insertion and deletion counts for
  the selected commit appear immediately before the right selection tail.
- When a selected commit is pointed to by local refs, display at most one
  deterministic relationship. Prefer a configured-upstream relation as
  `⇡ahead⇣behind`; otherwise, when hidden ancestry exists, show the visible-only
  count as `⇡N`.
- Relationship walks use the in-memory graph, stop once no further distinction
  can be made, and cache completed results. They must never reopen a repository
  merely because selection moved.

### Ref-tree overviews

- After traversal completes, `t` toggles history and a rounded rail ref-tree.
  `Escape` also returns directly to history. The ref-tree cursor and viewport are
  independent of the history selection and panes. The direct ref-tree action
  appears in the `?` information group.
  “Tree” without the `ref-` prefix refers to Git tree objects and tree diffs.
- Entering the overview expands its completed graph with every successfully
  resolved main and linked worktree `HEAD` plus every valid symbolic
  `refs/worktree/tix/pins/HEAD` target and every remote-tracking branch tip under
  `refs/remotes/`, including branches outside the current history. Remote tips
  are resolved again on reference refreshes while the overview is open; stale
  symbolic refs and non-commit targets are ignored. This does not add those
  commits to the history view or change its hidden filters. Special refs are
  excluded. First-parent paths form a forest whose referenced commits, forks,
  roots, shallow boundaries, and raw tips remain as nodes while linear runs
  are contracted. `Shift-T` toggles tags; when hidden, tag labels and tag-only
  anchors are removed before this projection.
- The component containing `HEAD` sorts first. Children sort by their smallest
  reference label and then object ID. Initial selection is `HEAD`, then a raw
  tip, then the first node; refresh and re-entry preserve the ref-tree cursor when
  its commit remains available.
- The selected node shows the exact number of commits reachable
  through all parents. Other reference and raw-tip nodes show the number reachable
  from them but not from the selection as `N•`; multiple labels at one commit
  share one count. Space fixes this count anchor at the selected node or clears it
  when pressed there again, so cursor navigation can reuse reachability and layout
  caches. Selected first-parent ancestry is emphasized, other reachable history is
  dimmed, and exclusive history remains normal. A non-selectable `●` splits a
  contracted edge where it becomes reachable. Exact exclusive counts are computed
  and cached only for reference rows visible in the viewport.
- The ref-tree orders tips above roots and renders one retained or boundary
  node per row. Rounded ancestry lanes precede aligned counts and labels; their
  `●` disk is the node marker, while the smaller `•` is the commit-count unit.
  Referenced or raw-tip nodes whose commits are present in history use the
  current-history cyan; nodes outside that history use dark green.
  Selection inverts both the node disk and its label, including synthetic nodes
  whose disk is otherwise unlabelled.
- Rendering clips lanes and node labels to the viewport.
- Kitty ref-tree lines use the same sampled curves as graphical history,
  smoothing transitions across node and connector rows and easing shared-parent
  joins. Rounding is computed for the complete cached layout before clipping,
  so panning preserves the curves. Node and count-boundary positions, labels,
  route colors, highlighting, and mouse targets retain their existing layout;
  text rendering keeps its cell-based connectors.
- Plain directions choose the nearest node in the requested screen direction.
  `K`/Shift-Up moves toward leaves in the displayed tree and `J`/Shift-Down moves
  toward its root. At a fork, the source disk shows the pending child number
  (`+` beyond nine choices); `h`/`l` cycles, Enter moves, and Escape cancels.
  The route to the pending child is highlighted through connector and count
  boundary rows, with bold cyan text or a thicker cyan graphical stroke.
  Cycling updates the route immediately; submission or cancellation clears it.
  While Shift is held with enhanced Kitty keyboard reporting, every available
  parent and child route is highlighted, including unique routes, unless a
  numbered choice is active. A numbered choice highlights only its selected
  route, even while Shift remains held. Finishing or cancelling the choice
  restores all available routes if Shift is still held. Releasing Shift leaves
  the ordinary or pending-choice preview without moving the cursor.
- `g` selects the top ref-tree node, and `Shift-G` selects the root of the current
  component. Unshifted mouse pans the viewport, while Shift-mouse moves to the
  nearest node. Unshifted full- or half-page Ctrl/Page input moves the cursor by
  the corresponding viewport distance and keeps it visible; shifted Ctrl/Page
  input pans the viewport without moving the cursor.
- A left-button press on a visible node marker or its label selects that node
  without pinning it or changing an anchored count. Panning and clipping apply
  to the clickable cells; connectors, blank space, notices, and popups do not
  select nodes. Numbered topological choices retain control of selection.
- The ordinary ref-tree footer contains only `ref-tree`, `p command`, the
  `v` View, `z` Position, `a` Actions, and `?` Help prefixes, and `q history`. Quit returns
  to history even during a pending topological choice or background task,
  preserving history's panels until subsequent quit actions close them.
  View offers `v t` to toggle tags and `v c` to anchor counts, showing the current
  tag and count state in its popout. Help offers `? g` for the top node, `? G` for the
  component root, and `? t` to return to history, followed by keyboard, mouse,
  paging, direct pinning, and return hints. These groups share history's tap,
  hold, wrapping, coloring, and cancellation rules. View remains open for
  consecutive display changes; navigation closes it. Existing direct keys
  continue to work. A pending topological choice replaces the ordinary footer
  with its child number and immediate cycle, submit, and cancel hints.
- Ref-tree View offers `v Shift-P` (**PRs**) to toggle an initially disabled
  overlay of open GitHub pull requests, including drafts. `v r` refreshes the
  enabled overlay. GitHub Enterprise and other hosts are not supported. A
  configured HTTPS or SSH `github.com` fetch remote identifies the repository:
  prefer the active branch's fetch remote, then the normal fetch default, then a
  unique GitHub repository among the configured remotes. Multiple remaining
  repositories require selecting one through branch configuration. The View
  popout names the repository and shows loading or stale state.
  Enabling PRs displays available cached data while an optional installed and
  authenticated `gh` fetches every API page in a background task. Native Git
  fetches only the returned PR head refs in one atomic batch, without tags,
  submodules, changes to fetch refspec configuration, or `FETCH_HEAD` writes.
  This works without Tix's optional HTTP transport features. A head changed
  between API enumeration and Git fetch rejects that result; `v r` retries it.
  Errors retain the last successful overlay with a stale indicator.
- PR metadata is a versioned JSON snapshot at
  `<common-git-dir>/tix/github/<owner>/<repo>/pulls.json`, shared across worktrees
  and replaced through a file lock. It records PR number, title, URL, draft
  state, head and base repository/branch/commit IDs, modification permission,
  and fetch time. Repository plus PR number supplies identity; titles never
  determine ref or branch names. Detached display data is retained while idle.
  Cached heads live under `refs/tix/github/<owner>/<repo>/pull/<number>/head`
  and remain outside ordinary history, command-line ref-tree output, branch
  deletion, and push actions. The interactive overlay anchors these heads with
  `PR #N [draft] · title` labels; disabling it removes their extra topology.
  A successful refresh removes closed PRs from the overlay. Cached refs and
  objects remain available after closing or disabling PRs.
- Pinning a PR prepares an ordinary local branch without changing worktree
  files or `HEAD`, then creates or reuses the standard symbolic local-branch
  pin. Prefer the PR head branch name; collisions use `<head-owner>/<branch>`,
  then `pr-<number>`, and fail if all are occupied. Existing branches are reused
  only with matching fetch repository, push repository, and upstream ref;
  their existing commits and configuration are preserved. New writable branches
  track the head repository through an existing named remote or its GitHub URL,
  setting `branch.<name>.remote`, `pushRemote`, and `merge`. Read-only or deleted
  forks without a matching remote track the base repository's `refs/pull/N/head`
  instead; Tix refuses to push those refs. A `tixPullRequest` branch setting
  associates newly created branches with their fetched PR ref for explicit
  force-with-lease expectations. Tix pushes renamed local branches to the
  configured upstream name when the push and fetch remotes agree. Refresh PRs
  before another force push if its cached lease is stale. Unpinning or undoing
  the pin keeps the prepared branch and its configuration; closing a PR or
  disabling its overlay keeps the branch and pin too.
- `a` opens the node's Actions prefix, using the history view's compact label,
  cyan shortcut characters, reversed and wrapping popout, tap toggle, and held
  command browsing. Tapped actions keep the group open for consecutive actions.
  Navigation closes it; Escape cancels it before leaving the tree. Prefix repeats
  cannot toggle or execute actions. Held selection, help,
  cancellation, and release or `<enter>` submission follow the history rules.
  The popout offers `a i` to pin the node's displayed references, `a d` to delete
  every eligible local branch immediately, and `a r` only when selected
  remote-tracking references map uniquely through a named remote's fetch
  refspecs; it deletes every resolved
  remote reference, grouped into one Git push per remote. Pushes continue after
  individual failures and run with the terminal suspended for output and authentication.
- `a i` or `<enter>` on a node with visible references or foreign detached-worktree
  labels creates or reuses symbolic current-worktree pins for every displayed
  local branch, tag, remote-tracking reference, review reference, or foreign
  detached worktree at that commit. Detached-worktree pins target
  `main-worktree/HEAD` or `worktrees/<admin-id>/HEAD` and follow that worktree's
  physical `HEAD` through later commits and branch checkouts, including changes
  made outside Tix. Multiple worktrees at one commit retain distinct pins;
  attached worktree branch labels continue to pin their branches.
  The action returns to history and selects the pinned commit in the first
  refreshed frame, with its cached ancestry and hidden merge-base boundary
  already projected. Synthetic nodes, raw tips, the current detached-worktree
  marker itself, and stash associations have no pin action.
- Worktree branch labels keep the history view's `@branch`, `branch@`, and
  `★branch` forms at the branch's actual tip. A detached current worktree is
  additionally shown with one `📌`; a detached foreign worktree uses
  `directory@` at its actual `HEAD`. Ordinary symbolic pins prefix their exact
  target label with `📌`, including foreign detached worktrees; multiple pins of
  the same reference share one marker. Pins do not anchor extra ref-tree nodes,
  expose internal pin names, or reveal hidden reference labels.
  Label spacing, clipping, scrolling, and mouse hits account for the pin's two
  terminal columns; a partially clipped pin is omitted.
- After deleting selected local or remote references, refresh keeps the commit
  when it remains a ref-tree node, otherwise selects the next surviving node row or
  the nearest previous row when nothing below survives.

### Ref-tree diagnostics

- `tix ref-tree` prints the non-hidden reference projection to standard output without
  terminal colors, selection state, counts, or viewport clipping. A detached
  current worktree renders as `[pin]` in ASCII output and `📌` with `--unicode`.
  Symbolically pinned reference labels use the same marker as a prefix.
  It traverses all normal references by default; positional revisions scope
  traversal. Hidden reference labels and traversal tips are omitted, including
  local defaults inferred from remote HEADs unless `--no-auto-hide` is given.
- Worktree traversal is always enabled. `--no-tags` and repeatable
  `-x/--hide <revision>` match the corresponding ref-tree inputs. Output uses
  ASCII lines and `o` nodes by default; `--unicode` uses the interactive
  ref-tree's rounded line and node glyphs.

## Interaction

### Navigation and display controls

| Key | Behavior |
| --- | --- |
| `j`/Down, `k`/Up | Move one selectable row or changed path. `J`/Shift-Down moves to an ancestor and `K`/Shift-Up moves to a child. |
| Mouse/trackpad vertical scroll | Pan history by the coalesced scroll distance without moving its cursor; Shift moves the cursor instead. Mouse input continues to move paths when a changes block is focused. |
| `h`/`l` | Pan history or the focused changes block horizontally; cycle candidate leaves during tree selection or an ambiguous topological destination. |
| Space / Shift-Space | Start or adjust a tree selection / select the eligible subtree; the palette provides Select subtree on terminals without shifted Space. |
| `Ctrl-u`/`Ctrl-d` | Move the cursor half a page; Shift pans the viewport half a page. |
| `Ctrl-b`/`Ctrl-f`, `PageUp`/`PageDown` | Move the cursor a page; Shift pans the viewport a page. Both forms scroll an overflowing commit message when applicable. |
| `g`/Home, `G`/End | Select the newest/top or oldest/bottom selectable item. |
| `z` | Open the viewport-positioning group; Escape cancels. |
| `zz`, `zt`, `zb` | Place the selected row at the center, top, or bottom of history, the ref-tree, or the focused changes pane without changing selection or horizontal position. Clamp at content boundaries. |
| Left mouse button | Select the visible row text or the cell containing its commit marker; clicking a changed-file row also focuses its pane. |
| `?` | Toggle the information key group. |
| `t` | Toggle the rounded ref-tree overview. |
| `[` | Cycle viewport-local title alignment, full-column alignment, no alignment, and compressed history. |
| `v` | Toggle the history-display key group. Pressing `v` again closes it. |
| `v d` | Cycle author dates, committer dates, and no dates. |
| `v i` | Cycle commit IDs, change IDs, and no explicit IDs. |
| `v c` | Prompt for a displayed entry number and select it within the current tree. |
| `v s` | Toggle full actors/emails and titles. |
| `v e` | Cycle all attribution, author only, and no names, skipping inert states. |
| `v t` | Toggle attribution trailers. |
| `v m` | Toggle mailmap resolution. |
| `v r` | Cycle all, normal, and no reference labels. |
| `Shift-H` / `v h` | Show or hide explicit or inferred hidden ancestry from history or a focused changes pane. |
| `r` | Hide reference labels or restore the mode visible when they were hidden. |
| `m`/`]` | Toggle the commit-message view. |
| `p` | Open the command menu from history or a focused changes block. |
| `Shift-P` | Push the active branch from history or Worktree without a prefix; cycle the comparison parent while Tree has focus. |
| `Shift-C` | Hide visible changes panes or show Tree + Worktree together, from history or a focused changes pane. |
| `? e` | Cycle the tree/worktree changes display. |
| `Shift-R` | Rebuild native subscriptions and explicitly refresh the revision view and visible worktree status. |
| `y` | Copy the full selected commit hash first; when change IDs are displayed, including automatically for siblings, append a space and the full change ID. Copy the selected raw path when a changes block is focused. |
| `Shift-y`/`Y` | Copy the selected author as `Name <email>`. |
| `s` | Verify signed, unverified commits currently visible on screen. |
| `2` | Stash local changes at the departure commit, then time-travel to the selected commit or return through its tix pin. |
| `@` / `Shift-2` | Time-travel with local changes to the selected commit, or return through its tix pin. |
| `x` | Select the next visible commit with the same change ID, wrapping at the end. |
| `u u` / `U U` | Undo / redo one operation. The first press shows an informational confirmation prompt; the second matching press performs the operation. |

Mouse selection uses the last rendered cells, including horizontal and vertical
panning, title alignment, wide text, and fractional graphical lanes. Commit
markers include HEAD `@`, review diamonds, and compressed-history circles.
Selecting a compressed summary does not expand it. Graph connectors, empty
gutters, trailing whitespace, pane dividers, and the footer are not targets.
Overlays block clicks on covered rows, and entry-number or topological-choice
prompts keep control of selection. Tree-selection workflows permit clicks only
on eligible rows during source or destination selection. A background history
refresh cannot redirect a stale click to a different commit at the same index.
Clicks select only; they do not open diffs, check out commits, or edit history.

The `?` information group documents the direct changes, hidden-history, and push
shortcuts alongside its other controls. It shows `show Changes` or `hide Changes`
alongside the existing changes cycle, `sHow related history` or
`Hide unrelated history` when explicit or inferred hidden ancestry is available,
and `Push` when available from history or Worktree. The cyan capital
letters work without a prefix.

Each undo or redo requires a new pair of matching key presses. Switching between
`u` and `U` arms the new direction. Escape cancels the confirmation before leaving
the current pane or returning to the worktree picker. Other keys, mouse input,
paste, or losing terminal focus cancel it as well; modifier-only keys and resize
events preserve it. Key repeat and release events never arm or confirm undo/redo.
New feedback or a conflict also cancels a pending confirmation.
Existing conflict and review restrictions still apply, and `a u` remains rebase
update while `Ctrl-u` remains half-page navigation.

Interactive history replaces known conventional-commit types with bold, colored
symbols:

| Type | Symbol | Color |
| --- | --- | --- |
| `feat` | `+` | Green |
| `fix` | `~` | Yellow |
| `change` | `Δ` | Yellow |
| `remove` | `-` | Red |
| `rename` | `→` | Cyan |
| `refactor` | `↔` | Cyan |
| `perf` | `↑` | Magenta |
| `docs` | `§` | Blue |
| `test` | `✓` | Green |
| `style` | `◇` | Magenta |
| `build` | `#` | Yellow |
| `ci` | `↻` | Blue |
| `chore` | `·` | Dark gray |
| `revert` | `↶` | Red |

Scopes follow the symbol in italic cyan without parentheses. Breaking changes
retain a bold, bright red `!`, so `feat(gix-tix)!: subject` appears as
`+ gix-tix! subject`. Unknown types retain their original prefixes. Subject
Markdown remains intact, including literal leading heading or list markers.

History replaces `fixup! `, `squash! `, and `amend! ` with `↪`, `⊕`, and `✎`
respectively. These badges are bold, underlined light magenta and remain present
when titles are abbreviated. Nested autosquash prefixes collapse to the outermost
badge; the target retains conventional-prefix formatting and literal leading
Markdown markers. For example, `fixup! feat(scope)!: subject` appears as
`↪ + scope! subject`. Highlighting recognizes the message syntax even when no
eligible target exists, and its emphasis remains visible on selected and HEAD rows.

Hidden boundary rows retain their usual colorless styling. Plain `tix show`,
rebase todos, commit-message panes, and enrichment notes keep the original
prefixes.

Alignment uses only rows in the current viewport to determine widths and starts
in title mode. Hidden boundary rows remain unaligned and do not participate in
alignment width calculations. Title, full-column, and compressed alignment discard unused
trailing graph cells before placing metadata. If their shared title column
leaves less than 60% of the average rendered width of visible commit titles,
rows first fall back to natural per-row spacing. If that leaves less than 60%,
symbolic prefixes drop their scopes and unknown conventional types become `…`.
Both retain any breaking-change `!` and one space before the subject. If the
shortened titles still fall below 60%, rows retain their gutters
and complete graph, followed by one space and the shortened title; other
metadata is hidden. Widths are terminal display cells and exactly 60% retains
the more detailed form. Explicitly selected unaligned history retains scopes
and metadata and remains horizontally scrollable.

Topological navigation follows every parent and child edge in the displayed
history. A single destination is selected immediately. If there are multiple,
the cursor stays put and its commit disk shows the pending one-based choice
(`+` beyond nine choices); `h`/Left and `l`/Right cycle with wrapping, Enter
moves, and Escape cancels. The pending source-to-destination route is highlighted
through intervening and compressed rows, using bold cyan text or a thicker cyan
graphical stroke. In graphical rendering, crossing edges retain their own styling
and pass underneath the preview; commit markers retain their signature colors.
Cycling updates the preview, and submission or cancellation clears it. Rebuilding
or switching the displayed graph cancels a pending choice.
On terminals with enhanced Kitty keyboard reporting, holding Shift highlights
all routes to available destinations in both directions when no numbered choice
is active, even when each direction has only one destination. The preview includes
all contracted routes to a shared destination. A numbered choice highlights only
its selected route, including while Shift is held; finishing or cancelling the
choice restores all available routes if Shift remains held. Shift alone never
moves the cursor or starts a choice, and releasing it leaves the ordinary or
pending-choice preview. Existing movement, cycling, submission, and cancellation
behavior is unchanged. Losing terminal focus or entering a nested input loop or
external program clears the held preview.
The `z` viewport commands use displayed rows, including compressed summaries,
ref-tree connectors, and changes-pane separators. They leave summaries collapsed
and preserve anchored counts. Positioning uses the final content height after
closing the prefix help and disables history's follow-tail/startup centering.
Subsequent redraws preserve the requested position; ordinary navigation resumes
keeping the selection visible. Empty views and the full-screen commit message,
which has no selected text row, offer no viewport-positioning commands.
The `z` popout, `?` keyboard help, and searchable command menu list all three
commands. A tapped `z` remains open without a sequence timeout, so the next `z`
centers rather than closing the group. Navigation or another command closes it.
While Alt (Option on macOS) is held, hovering a graph line in history or the
ref-tree previews that route, overriding any preview from the selected row.
Both views list the hover-preview and click-to-jump gestures in `?` keyboard help.
Moving off the lines or releasing Alt restores the selection preview if Shift
remains held. Shift alone does not enable mouse hover or line clicks, preserving
the terminal's Shift selection gesture. Alt-clicking the hovered route selects
and reveals its successor when the pointer is above the screen-space midpoint
of the visible line span; otherwise it selects the predecessor, including ties.
The span is clipped to the viewport before finding its midpoint. If the chosen
endpoint is ineligible, the other eligible endpoint is used.
Commit markers and row text retain their ordinary click targets,
and numbered choices retain control.
Compressed history endpoints select their displayed summary without expanding it.
Hover uses the same clipped layout as rendering, respects popups and panes, and
recomputes under a stationary pointer when the layout scrolls or refreshes. Stored
history route identities are checked before selecting a target after a refresh.
Enhanced Kitty keyboard events update hover when Alt is pressed or released under
a stationary pointer. Without these events, mouse reports supply the modifier
state on the next movement or click. Positions have cell precision: crowded lines
sharing a cell are resolved by proximity to its center, using the rendered curve
or fallback glyph. Highlight state does not affect that choice. Hover motion only
redraws when the route changes.
Parents retain commit order, children retain display order, and paths through
ineligible rows are contracted and deduplicated. A viewport panned away with the
mouse or page keys stays detached until movement makes its destination visible.

Compressed history keeps the visible reference, pin, and worktree tips, the
commit selected when compression begins, every graph endpoint or junction, and
every hidden boundary as full, selectable commit rows. Each remaining maximal
linear segment of at least two commits is represented by a selectable hollow
node followed by its exact commit count, such as `○ [12]`; a singleton remains
a full commit row. Pressing Enter on a summary expands that one segment in place;
expansions accumulate until the display is the ordinary title-aligned history.
Topological navigation peels one connected commit from a segment per step.
Moving toward a summary exposes and selects its connected boundary commit.
Starting on a summary instead exposes the boundary in the requested direction
and keeps the remaining summary selected, so repeated steps progressively open
it; when only one member remains, that ordinary commit inherits the selection.
Filtered target selection still exposes ineligible boundary commits one at a
time without selecting them.

Modal review and rewrite-target pickers retain the
compressed projection so its points of interest remain available as targets,
while conflict selection continues to show the full history. Leaving and
re-entering compressed mode through the `[` cycle, or performing a full history
reload, discards accumulated expansions.

After a tap, the display group remains open for consecutive display changes and
closes on navigation or another recognized command. The `?` group similarly remains open
for signature verification, alignment, message, and changes actions. The
footer keeps every prefix compact. Opening one reverses its label and shows its available
items in a reversed popout immediately above and connected to that label. The
actions popout has commit operations in its first logical section and general
actions in its second. The `?` popout likewise has information actions first,
then the command-menu shortcut, pane switching, and keyboard navigation through
`<enter> diff`; other groups use one logical section. The popout has horizontal
padding and shifts left at the terminal edge. Complete items that would cross
the edge spill into additional rows while preserving the declared row order; an
individual item wider than the terminal is clipped. The whole popout is omitted
when its label, the required rows above the footer, or space needed to preserve
a protected message is not visible. It does not reserve history rows and may
cover history, but message and changes panes, their status lines, and transient
notices shift upward to reserve all of its rows and are never occluded.
Direct status actions and quit remain in the footer. The history status starts
with the history position, then the `p` command entry and the `v` and `a`
prefixes when they are addressable. Remaining history-level
actions end at the information prefix while it is closed. An available direct
time-travel action follows the shortcut groups as `2 stash & travel · @ with worktree`,
substituting `return` for `travel` at a pinned destination. When current worktree
status confirms there are no staged, unstaged, or untracked changes, omit the
`2` hint and show just `@ travel` (or `@ return`). Missing, failed, or unwatched
status retains both hints. The shortcuts themselves remain available.
Duplicate cycling follows it when
the selected commit has duplicates, and copy follows these actions; the reference toggle immediately precedes
the `?` group; quit is always last.
Status lines and prefix popouts embed shortcut characters in action labels when
possible; keys that cannot be expressed naturally in the label remain explicit.
Action and prefix shortcut characters use cyan text without underlining, including
explicit hints such as `p command`, signature verification `s`, travel `2`/`@`,
and pane-close `m`. The glyphs stay cyan in reversed groups and held selections;
inactive toggles retain their dimming and held selections their bold emphasis.
Navigation hints retain their plain styling.
The Enter key is written as `<enter>` throughout.
Grouped shortcut keys and actions are declared once in the command catalog and
shared by menus, footer hints, and keyboard dispatch. A base letter with Shift
and its uppercase key event have the same meaning in every group. Control-key
paging retains priority, and undo/redo still ignore key-repeat events.

On terminals that report key releases through the enhanced keyboard protocol,
and with native Windows keyboard events, holding any of `a`, `v`, `n`, `z`, or `?`
for 300 ms enters command browsing. The initial press still toggles its group
immediately; releasing before the hold threshold preserves the ordinary tap
behavior. Terminals without release events retain the tap behavior. Prefix-key
repeats neither toggle the group again nor execute a command.

Holding selects the first displayed, available command in the open group and
shows its short help. The highlight identifies the browsing selection separately
from each command's active toggle state. Help follows the exact command identity
and current focus: Amend describes the selected Worktree path when focused,
Spill describes the selected Tree path and displayed parent, and Discard
describes the selected Worktree path. All catalog commands provide help.

While browsing, `h`/Left and `l`/Right select the adjacent command in the same
rendered row. `j`/Down and `k`/Up move to the nearest horizontal-center command in
the next selectable rendered row, including rows created by wrapping. Movement
clamps at the edges without wrapping. Shifted `H`, `J`, `K`, and `L` also navigate
while holding `?`. Releasing the held prefix or pressing `<enter>` executes the
selected command once and closes the group. Escape cancels without execution.
Other existing shortcuts still execute normally and end the gesture, so a later
prefix release cannot execute a second command. Losing terminal focus, opening
a competing overlay, or losing the displayed selection through availability or
layout changes cancels browsing. The command palette retains its own navigation,
selection, and submission behavior.

### Command menu

- View has one history toggle, available as `Shift-H` or `v h`. While full
  history is shown it offers **hide unrelated history**, which applies the
  explicit or inferred hidden revisions. While filtered it offers
  **show related history**, which restores the full ancestry of the same view tips.
  It is absent when no hidden revisions are available. Toggling changes only the view: it
  creates or removes no pins and adds no undo entry. Existing pins continue to
  define the view tips.
- Bare `p` opens a centered command menu from the main history UI, including
  while a changes block has focus. In the reference tree, `p` opens the same
  menu with the selected node's available Actions, View, Viewport, and Help commands,
  including resolved remote deletion. Tree menus use the same filtering,
  `a `, `v `, `z `, and `? ` scopes, numbered
  submission, exact-command recall, and cached-background redraw rules.
  In history the `p command` hint appears in `?` help; the main status line omits it.
- The menu contains the currently available executable entries from the Actions,
  View, Enrich, Information, and Viewport groups. Each entry retains its exact contextual
  identity, so Stash and Unstash, Review and Finish Review, and Pin and Unpin are
  distinct commands rather than interchangeable labels for one action.
- When time travel is available, `travel` finds two entries under Actions.
  **Travel with local changes** (`@`) carries local changes to the selected
  commit. **Stash and travel** (`2`) saves them at the departure commit first.
- Results align numbers, group names, action labels, and shortcut sequences in
  separate columns. Column widths use the complete available catalog so filtering
  and scrolling keep shortcuts aligned. Numbers and shortcut keys are bold cyan;
  group names and shortcut brackets are dimmed. The selected row uses uniform
  bold reverse video for contrast. Narrow menus hide group names when fewer than
  eight action cells would remain, then clip labels while preserving shortcuts;
  shortcuts are omitted when fewer than eight cells remain after the number.
- A single-line input filters entries by a case-insensitive ordered-subsequence
  match against the command label or displayed prefix-group name. The unscoped
  `commit` query also finds all Actions and Enrich entries plus commit-message
  and changes information. Up and Down move the selection,
  `<enter>` executes it, Escape closes the menu, and pasted text edits the query
  instead of invoking history paste behavior.
- Query edits and menu navigation redraw the overlay from the last rendered
  background, without repeating worktree status, diff, or changed-path rendering.
  Background changes and terminal resizing still refresh the complete view;
  closing or submitting the menu returns to ordinary view drawing. The same
  behavior applies to the AutoMerge input menu.
- A displayed prefix key followed by an ASCII space scopes the menu to that
  group: `v ` selects View, `a ` Actions, `n ` Enrich, `? ` Information, and `z ` Viewport.
  With no suffix every available entry in the group matches; further text
  fuzzy-filters command labels within that group. The literal query remains in
  the input, and an invalid or unavailable scope has no matches.
- The unfiltered catalog interleaves View, Actions, Enrich, Information, and Viewport
  entries while preserving each prefix group's own order, so the first screen
  represents every available group instead of being filled by one prefix.
- At most nine matching entries are visible and numbered `1` through `9`;
  pressing a displayed number executes that entry. The first opening has no
  default selection, so `<enter>` alone does nothing. On later openings, the
  last exact command submitted through this menu is preselected when it is still
  available; an available contextual opposite is not substituted. Typing a query
  replaces that recalled selection with the first matching entry.
- View Select, also available as `v c`, prompts for a `#N` history position.
  `<enter>` moves the cursor to that number in the selected row's current rooted
  tree, Escape cancels, and a number belonging only to another tree is rejected.

### Time-travel

- On a completed, focused history in a worktree repository, `2` on a non-`HEAD`
  row saves local changes before travelling; `@` and terminals reporting
  `Shift-2` carry them through `git checkout --detach <commit>` without forcing
  local changes. Both shortcuts have the same availability and preserve numeric
  input precedence. Stashing travel to the current `HEAD` is a no-op; `@` can
  replay a pending `HEAD` or refresh an AutoMerge there. Travel to an ancestor
  may replay that destination itself but leaves its older ancestry unchanged.
- Stashing travel uses the existing commit-stash namespace and includes staged,
  unstaged, and untracked changes, preserves the ordinary Git stash stack, and
  leaves ignored files in place. Clean departures create no stash; an existing
  departure stash is never overwritten. Destination validation leaves the source
  unchanged; conflict previews leave local changes at the departure. Saving
  happens immediately before checkout or replay persistence. If earlier replay
  steps already completed, their updates remain and saved changes are restored
  at the departure before waiting;
  consumed departure-stash rewrites are removed from the pending undo record.
  Declining a conflict preview leaves changes at the source;
  acceptance saves them before materializing conflicts. Failure restores the
  original references and checkout before applying saved departure changes.
  Failed restoration retains the complete stash and reports its recovery ref.
- Branch checkouts, including returns through symbolic pins, reject local
  branch names beginning with `-` before invoking Git, so repository-derived
  names cannot become checkout options that discard local changes.
- `a h` is available while `HEAD` is detached with a valid symbolic HEAD pin.
  It atomically moves the remembered local branch to the current `HEAD` commit
  and attaches `HEAD` without changing the index or worktree. The symbolic HEAD
  pin remains and follows the moved branch. The branch's previous tip receives
  an ordinary pin only when no other normal view tip still reaches it; an
  ordinary destination pin is consumed normally.
- Attach refuses a remembered branch checked out by another worktree. It is
  unavailable during conflicts or incomplete history, but otherwise permits
  dirty index and worktree state because the operation changes only refs.
- When tix detaches an attached local branch, it records that branch symbolically
  in the singleton `refs/worktree/tix/pins/HEAD` ref. Git stores this HEAD pin
  privately for the current worktree, and later branch advances move its tip.
  Further detached travel preserves the singleton. Landing on an available
  remembered branch tip uses that branch as the checkout target directly,
  reattaches `HEAD` in one checkout, and removes the HEAD pin; explicitly
  attaching another branch also removes it.
  Attach is the exception: it deliberately retains the symbolic HEAD pin
  after attaching its remembered branch.
  A failed automatic reattachment leaves both detached `HEAD` and the HEAD pin
  intact and reports a warning. External Git checkouts do not reconcile it.
- Other departures are provisionally retained with ordinary
  `refs/worktree/tix/pins/<suffix>` refs. An already detached `HEAD` receives a
  direct pin. After a successful checkout tix removes that pin when the old
  `HEAD` remains reachable from another view tip, and retains it otherwise. Pins
  use at least four alphanumeric characters; generated pins start with eight
  hexadecimal characters from the saved commit.
- When a rebase rewrites a detached departure, checkout applies the rebase mapping
  before deciding whether to pin it. A departure rewritten into the selected `@`
  successor is not pinned; a distinct departure preserves its rewritten identity.
- While `HEAD` is detached, every valid pin, including the HEAD pin, from the
  current worktree augments implicit and explicit revision tips. While it is
  attached, every ordinary pin away from `HEAD` does so while the HEAD pin is
  inactive. This lets explicitly pinned references and unrelated retained trees
  remain in history. Pins from other worktrees, dangling,
  malformed, and non-commit pins do not enter the view or its decorations.
  Normal hidden-revision exclusions still apply. An ordinary pin at attached
  `HEAD` remains decorated and can be removed, including when that commit is
  displayed only as a hidden boundary, but does not add another history tip.
- Ordinary symbolic worktree pins prefix their exact reference label with the
  standard Unicode pushpin `📌`, using that label's text style, for example
  `📌topic`, `📌@main`, or `📌★remembered`. An alias is marked independently from
  its referent, and multiple pins of the same reference share one marker.
  Direct pins and symbolic pins whose target label is hidden or unavailable
  share one marker per commit. With Kitty graphics, a transparent pushpin
  image spans two columns and one row above the graph layer, with its tip
  overlapping the commit node. The renderer shares that image across pins of
  the same size and brightness and tracks its placements separately from the
  underlying graph tiles. The visible graph tile gets its pin state from the
  row's existing decorations. Text history shows `📌` immediately
  after the hash in the default text color. Both forms remain visible when
  references are hidden. Internal pin names are omitted from history rows.
  Time travel to a pinned tip uses a local-branch pin to attach or a direct pin
  to detach, then removes that one pin. Symbolic pins for other reference
  namespaces are ignored and retained. Multiple matching checkout pins prefer
  local branches and then lexical ref-name order.
- The HEAD pin instead marks its target branch as `★branch` in the local-branch
  style. It adds no `📌`, is never selected as a return destination, and does not
  offer `unpin`; its branch keeps normal tracking-relation behavior.
- The edit menu offers `pin` on an unpinned row and `unpin` on a pinned row,
  both on `a i`. Pin creates or reuses a direct current-worktree pin for the
  selected commit. Unpin atomically removes every removable pin for that commit;
  both operations retain that row's selection.
  Review-return pins whose numbered review ref no longer exists show the same
  `📌` marker, including on hidden boundary rows, and can be removed with
  `a i`. Return pins owned by active reviews and the HEAD pin remain protected.
- `tix pin <REVSPEC>...` resolves every argument before writing and deduplicates
  pin targets in argument order. A direct reference name creates or reuses a
  symbolic current-worktree pin so it follows later reference updates; derived
  revisions and object IDs remain fixed direct pins. Each unique target prints
  as `pin:<suffix> <short-id>`, and targets at the same commit remain distinct.
- Checkout failures retain the original `HEAD`, remove only a newly created
  source or HEAD pin, and leave destination pins intact. Successful travel
  consumes a destination pin and applies the same source-pin reconciliation for
  ancestor, descendant, and sideways moves. Conflict acceptance, history-rebase
  checkout, and paste checkout use this same primitive. Successful travel
  preserves the selected row, refreshes history directly, and invalidates
  worktree status.
- Active review commits define review trees containing all of their descendants.
  Time travel within one review tree uses the chosen travel mode: `2` or
  `--stash` saves changes at the departure commit, while `@` or plain CLI travel
  carries them through ordinary checkout. Crossing out of a dirty review tree
  always saves tracked, staged, unstaged, and untracked state with Git under
  `refs/worktree/tix/review/stashes/N`; ignored files remain untouched. Crossing
  into any commit in that review tree restores the state with `git stash apply
  --index` and removes the companion ref only after Git succeeds. A conflict or
  other apply failure retains the complete stash and reports that it remains
  available, including when Git stops before restoring all files. Any partially
  restored state remains in the index/worktree for inspection or conflict
  resolution. Leaving a review tree retains its leaf with the normal direct
  departure pin even after returning to attached history; returning through that
  pin consumes it. Nested trees use the nearest review-root ancestor.
- When loaded worktree status shows staged, unstaged, or untracked changes without
  conflicts, the actions menu offers `sTash` (`a Shift-T`) at the selected `@`
  entry. Missing or stale worktree status hides the action instead of performing
  another status query. When the index has staged changes, Git saves just those
  changes with `--staged` and leaves unstaged and untracked changes in place.
  With an unchanged index, Git saves tracked and untracked changes with
  `--include-untracked`, leaving ignored files alone. A successful save preserves
  the ordinary stash stack and records the stash commit at
  `refs/tix/stash/<full-change-id>`, using the canonical reverse-hex change ID.
  If Git fails while removing a staged edit and leaves an entry on its ordinary
  stash stack, Tix reports the error and the new tip of that stack.
  A change can retain only one such stash across the repository's worktrees.
  `tix stash` performs this operation directly at `HEAD` with the same checks.
- `tix stash list` prints all repository-wide commit stashes and the current
  worktree's automatic review stashes to stdout, including entries whose
  change is outside the default Tix view (`orphaned`), has multiple visible
  versions (`ambiguous`), has a malformed association (`unassociated`), or is
  unreadable (`invalid`). Each row includes the stash
  object, its original base, and its complete reference. Listing is read-only
  and remains available during a paused rebase.
  Older hash-named stash references remain listed as `unassociated` and can be
  recovered explicitly; reading or rewriting history does not migrate them.
- `tix stash restore STASH` explicitly applies a listed stash at the current
  `HEAD`, even if its association is orphaned. `STASH` is the full reference or
  an unambiguous stash-object hash prefix of at least four hex digits; multiple
  references retaining that object require a full reference. Restoration uses
  the captured object ID and consumes only the selected, unchanged reference
  after success. Any conflict or failure retains the complete stash and returns
  an error. Save and restore feedback goes to stderr.
- A commit stash is shown as a bright `🎁` beside any standalone `📌`, directly after the
  hash and outside reference visibility, on every visible version of its change.
  Time travel back to a unique version of the change restores it with
  `git stash apply --index` and consumes its companion ref only
  after Git succeeds. Consuming a stash also removes its association rewrites
  from travel's undo record. Conflicts and other apply failures retain the complete
  stash, just as with automatic review stashes. Commit stashes, whether saved
  manually or during travel, use the same plumbing during reviews, while
  automatic review stashes retain their
  review-tree identity and namespace. An active automatic
  review stash likewise shows `🎁` on the review leaf whose worktree state it
  saved, without exposing its internal reference or stash commit to traversal.
  If multiple commits in the default Tix view have that change ID, automatic
  restoration and `unsTash` refuse to choose and retain the stash, directing the
  user to `tix stash restore`. Explicit restoration at `HEAD` is still available.
  Display uses already loaded change IDs; a missing stash requires no additional
  history traversal, and ambiguity is checked only when restoration finds one.
- At a selected `@` with a commit stash, the actions menu offers `unsTash`
  (`a Shift-T`) even when other worktree changes are present. It applies and
  consumes the stash in place only on success, through the same path used when
  time travel returns to that commit.
- Rewrites that preserve change identity leave its stash reference unchanged,
  including an external Git reword that preserves the change-ID header. External
  rewrites without that header may orphan the association; explicit recovery
  remains available. Combining changes into a different change ID atomically moves
  the association alongside other reference updates. Dropping a stashed commit, converging multiple stashes
  onto one result, or overwriting an existing destination stash is rejected before
  prepared objects or references are persisted.
  Automatic saving retains and rechecks the exact departure commit separately
  from its change ID, including after the user accepts a prepared replay conflict.
- Saving and applying stashes, publishing rewrites, travel checkouts, and undo
  share a repository-wide `tix-mutation.lock` in the common Git directory. It
  covers the complete Git stash operation and stash-association scan through
  reference publication, checkout, and rollback, including nested automatic
  stashing during travel. Competing Tix operations in any worktree fail with a
  retry diagnostic before changing state. The lock retains no repository and
  is released when the operation returns, including on error or while waiting
  for the user to accept a prepared conflict. External Git commands do not
  participate in this lock.

## Overlay views

Overlay views paint over history without changing metadata alignment. Selection
is bounded above the top-most changes block: moving down at that boundary scrolls
history so the selected row stays visible. Shrinking a changes block does not
pull history back into the freed rows. The commit view reserves right-side
space first; changes blocks adapt within the remaining history width.
Rows uncovered by a shrinking or dismissed overlay retain their gutter, graph,
and metadata columns. Terminal output preserves each wide emoji's measured
width without separately writing blank cells covered by the glyph. This also
applies when switching between history, the worktree picker, ref-tree, and diff
views.

### Commit message

- `m` or `]` toggles the commit view on the right. It uses at most half the
  terminal and reserves 80 content columns when space permits.
- While the commit view is open, backtick (`` ` ``) toggles it between the
  side pane and full-screen. Closing it restores the side-pane size for the
  next opening. Full-screen covers history and its status; full-page keys
  stay in the commit view even when its message fits.
- In full-screen, `j`/`k` (or Down/Up) scroll one line, `Ctrl-d`/`Ctrl-u`
  scroll half a message viewport, and `g`/`Shift-g` (or Home/End) jump to the
  start/end. These controls preserve history selection even when the message
  fits. Their status hints appear only when the message overflows.
- Its history-status action says `message`, avoiding confusion with the edit
  group's commit-creation action.
- The panel has a minimally shaded background derived from the detected terminal
  background, with the default background as fallback. Its content has two
  columns and one row of margin; its status uses the bottom margin and always
  advertises the full-screen/restore toggle and `m`/`q` close keys.
  Commit and changes pane statuses use the same derived background shade with
  bold text, adding an underline when color detection is unavailable.
- A note renders its bold Markdown title and body first without a separate
  background, followed by a horizontal rule and the commit's bold Markdown title
  and body. Standard Git notes retain their bold purple `Notes`
  prefix and render their content as Markdown. Heading markers and code fences
  are hidden, fenced code uses generic styling without syntax highlighting, and
  commit trailers remain plain and aligned last.
- Overflow is page-scrollable. The pane status advertises `PgUp`/`Ctrl-b` and
  `PgDn`/`Ctrl-f` only when scrolling is possible.

### Tree and worktree changes

- Changes start enabled as `Tree + Worktree`. `? e` cycles `Tree + Worktree` →
  `Tree` → hidden. `Shift-C` hides either visible mode in one press and shows
  `Tree + Worktree` when hidden, without a prefix. It works from history or either
  focused changes pane; hiding changes returns focus to history. Bare repositories
  omit the worktree mode for both controls.
- Each block has a top border carrying its compact summary. Tree summaries show
  the selected short hash; worktree summaries distinguish staged and unstaged
  counts. Kind totals, total files when non-redundant, and non-zero line totals
  are color-coded. Empty enabled Tree and Worktree blocks remain visible, say
  `empty` and `clean` respectively in green, and are not focusable.
- Tree paths preserve tree-diff order. Worktree paths show conflicts first in
  bright red, staged entries next in green, and unstaged/untracked entries last
  in bright red, sorted by raw path within each group. When another group follows,
  a non-selectable `↑ conflicts ↑` divider appears below conflicts, and an
  `↑ index ↑` divider appears below staged entries. Both dividers scroll vertically
  with the paths, stay fixed horizontally, and are skipped by path navigation and
  overflow counts. Their dimmed labels align with the path-kind letters; bright-red
  and green rails, respectively, fill the inset content width to the right.
- Untracked directories collapse using Git's normal status behavior: a directory
  such as `target/` occupies one added row with a trailing slash. Tracked paths
  remain individual entries, and ignored files stay excluded. Collapsed directories
  have no file diff or line counts. Whole-commit operations that include untracked
  changes still enumerate their individual files.
- Path kinds are `A`, `M`, `D`, `R`, `C`, `T`, and `U`. The selected path is
  subtly inverted and appends its already-computed non-zero line counts.
- Submodule paths remain visible in tree and worktree changes without blob
  diffs or line counts, including type changes involving a submodule on either
  side. Gitlink target commits need not exist in the superproject's object database.
- Blocks are side by side when both condensed titles fit, otherwise Worktree is
  stacked above Tree. A shared vertical divider joins side-by-side blocks. Blocks
  size to content but together use no more than half the terminal.
- Stacking changes blocks has no independent effect on history-row detail; only
  the resulting drawable history width participates in adaptive title layout.
- If paths overflow, the final row reports the remaining line count and updates
  while scrolling. A single path is never replaced by overflow text.
- `Tab` cycles focus in visual order through visible changes blocks and history.
  Focus enters each list at its title. A clean Worktree title is skipped.
  `j`/Down moves from the title to the first changed path. `k`/Up moves
  from the first path to the title, then returns focus to history without
  moving the selected commit. Click a title to select it directly.
  Inactive blocks, including paths and borders, are dimmed. Only the focused
  block shows its distinct status line. The history footer describes whether
  `q` will close the message, close changes, or quit.
- A selected Worktree path offers `Actions discard` (`a d`), regardless of the
  selected history entry. Unstaged changes restore that path from the index;
  untracked and intent-to-add files are removed. Discarding a collapsed untracked
  directory uses gitoxide's cleanup and preserves ignored files, nested repositories,
  and registered worktrees.
  Staged or conflicted changes
  reset that path in both the index and worktree to HEAD, including any unstaged
  edits to the same path. An unborn HEAD uses the empty tree. Renames restore
  their source and remove their destination; copies only remove the destination.
  Discard remains available during checked-out conflict resolution, including a
  paused rebase. It resolves the selected path using HEAD's tree while preserving
  the pending operation; history deletion remains blocked during resolution.
  Paths are literal, unrelated paths and history remain unchanged, and stale
  selections, submodule changes, or directory obstructions to a file restore
  report an error. Discard closes the
  actions group, refreshes the changes panes, and reports its result in a notice.
- `Shift-P` cycles the comparison parent while Tree has focus. Merge commits are
  compared to one parent at a time; root commits compare against an empty tree.
- Repeated history keys, including printable `j`/`k` reported through enhanced
  keyboard input, and vertical mouse bursts temporarily hide changes
  overlays without changing the history row layout. They return after 75 ms of
  navigation idle, with the same path selection and viewport where possible.
- Tree diff results, detached diff resources, and line counts use a bounded MRU
  while changes remain enabled. Worktree results are cached separately and
  invalidated by relevant filesystem events.
- Per-file line information is computed once in a lazily activated
  `available_parallelism` worker pool. One repository is opened per activation
  and cheaply cloned into thread-local worker handles; per-batch diff platforms
  are discarded after use. Ten seconds without a completed line-count batch
  joins the workers and releases their repositories. The next uncached diff
  reactivates the pool, while hiding changes drops it immediately.
  If another process checks out a merge replay conflict, Tix reopens the
  changes panes and restores line diffs and worktree monitoring before drawing.

### Diffs

- `Enter` in history or on the Tree title opens the whole comparison against
  the active parent or branch comparison base. On the Worktree title it opens
  staged and unstaged changes, including files inside untracked directories.
  Changes to the same path in both groups have separate sections. Paths without
  file diffs are listed with their reason. `Enter` on a path opens that path.
- `Shift+Enter` opens the same scope in a separate, built-in structural mode.
  One continuous scrollable view starts with a directory tree of all changed,
  added, removed, renamed, and type-changed files. Each file then has Git-style
  `diff --git`, mode/rename, `---`, and `+++` headers followed by its structural
  changes. The file-tree overview precedes every per-file section; scrolling
  traverses all sections from beginning to end. Tree comparisons always detect
  file renames. Worktree comparisons label staged and unstaged entries in the
  overview and at each file header.
  Each tree lists raw text line additions and deletions beside its filenames.
  Binary files and paths without text counts show `n/a`. The
  `Changed files` heading totals the listed files. Hovering a directory name
  shows the totals for its listed descendants. Both use whole-file counts,
  the same addition and deletion colors as file counts, and a count of any
  paths without line counts. Changes to the filters update the totals.
  With confirmed Kitty pixel graphics, both trees use one connector cell per
  nesting level and draw thin lines using the commit graph's tile backend.
  Otherwise the trees use the wider text connectors. Hit regions follow the
  chosen layout, including after scrolling or panning.
  Rust shows modules, structs, named and tuple fields, traits, implementations, and function
  signatures. Modified Rust functions and methods collapse runs of unchanged
  parameters to an ellipsis, keeping changed parameters in order along with
  the return type and any `where` clause. Python (`.py` and `.pyi`) shows
  decorators, class and function signatures, nested class members, and simple
  module and class bindings. Function bodies and assigned values are hidden.
  TOML shows tables and keys. Markdown shows heading hierarchies.
  Hidden body, value, or prose changes mark their owning declaration with `~`;
  executable code and opaque macro token trees remain hidden. Tix parses
  these outlines with Tree-sitter.
- The structural diff status bar shows the current row and total, `v` View,
  `?` Help, and `q` Back. Prefixes reverse their label and show a wrapping
  popout above the status bar, including when the file panel is open.
  `v` opens View settings. `c` toggles colors, `x` toggles context between
  zero and one unchanged sibling on each side at each depth, `p` toggles
  production-only review, `m` toggles modifications, `r` toggles declaration
  renames, and `w` toggles word changes. Context starts at zero, with
  modifications shown and renames and words enabled.
  The popout shows active settings and stays open for consecutive changes.
  Only unmodified presses toggle settings. Setting changes persist across
  views in the same invocation and redraw cached outlines and file indices.
  File rename detection remains enabled. `?` opens navigation help. Arrows,
  `j`/`k`, page keys, and `g`/`G` or `Home`/`End` move through the diff.
  `h`/`l` pans long lines. Press the active prefix again or `Escape` to close
  its popout. Scrolling dismisses it. A mouse press dismisses it before clicks
  can reach the diff. `Enter`, `q`, or `Escape` with the popout closed returns
  to Tix with its selection intact.
- `Tab` shows or hides a file-tree panel to the left of structural review. It
  starts hidden in each view and fits the widest displayed path, including its
  diffstat or potential hover totals. It leaves at least one column for the diff
  when the terminal is too narrow to fit both.
  Keep the main diff's vertical position when toggling and restore its full width
  when hiding. Only unmodified presses toggle the panel; repeats and releases do not.
  Highlight every file section currently visible in the diff, including its
  frozen header, and bring the current file into the panel's viewport. Apply
  the highlight to the entry label while line counts use the terminal background.
  Clicking a visible filename jumps to its header and clears main-diff panning.
  Wheels over the panel scroll its tree independently; moving through the diff
  follows the current file again. Context, word, declaration-rename,
  production, and modification settings refresh both the panel and its click
  targets. Reuse cached rows and file indices without source reads, parsing, or
  source copies.
- Built-in structural and patch views freeze the current file header at the
  top of the diff content after it scrolls out of view. Headers first move in
  normal flow; the next file replaces the frozen header when it reaches the
  top. The overview has no frozen file header. Filename rows use a full-width
  band in bold reverse video, both in flow and frozen, and pan with the diff.
  Scrolling to the end still shows the final change.
  Cache file boundaries with the display data and refresh them with structural
  settings, so scrolling finds the current file without scanning the whole diff.
  A viewport with only one content row shows changes instead of freezing a header.
- Mouse-wheel events over either built-in diff scroll vertically; horizontal
  wheel events pan using the same page width as `h`/`l`. Ignore mouse input while
  unfocused and wheel events outside the diff, including the worktree picker.
  In structural mode, a left-button press on a visible file-tree filename jumps
  to that file's patch header and resets horizontal panning. Filename hit regions
  follow scrolling, horizontal panning, and all live settings. Directory rows,
  indentation, blank space, modified clicks, dragging, and button releases do not
  activate a jump. Renamed-source labels jump to the same file section. Short
  final sections can be placed at the top; `End`/`G` still shows the final page.
  Cache jump targets with the detached rows so clicking requires no source reads
  or parsing.
- `v p` toggles production-only structural review. It starts disabled and remains
  set for later views in the same invocation. Hide tests, benchmarks, examples,
  and fixtures in conventional directories, including their singular names,
  and Rust helper filenames such as `tests.rs`, `test_*.rs`, `*_test.rs`, and
  `*_tests.rs`. Hide Python `test_*.py`, `*_test.py`, and `conftest.py` files.
  Hide Rust test/benchmark attributes and scopes that cannot be
  enabled with `test` false, including nested `all`/`any`/`not` predicates and
  inner attributes. Unknown feature/platform predicates retain any declaration
  that might be production code. Opaque bodies and custom Cargo target paths
  are not independently classified.
  Filter before declaration alignment, context, and comparison: changes only
  to tests do not leave modified parent modules or implementations. Remove
  hidden files from the tree, count, and every per-file section, and prune
  emptied directories. Preserve documentation and unclassified files, and
  mode changes or renames with production declarations. Renames across the
  production boundary remain visible; copies into non-production paths are
  hidden. An entirely filtered diff says `No production file changes.`
  The View popout shows the active setting. Unmodified presses toggle it; repeats,
  releases, and modified keys do not. Filtering redraws cached outlines without
  source reads, parsing, terminal queries, or additional copies of source text.
- `v m` hides modifications in structural review. File additions, deletions,
  and renames remain visible. A modified file stays in both file trees and
  keeps its section only if its outline contains a declaration addition,
  deletion, or rename. Keep enclosing declarations for context without
  highlighting edits to them. The filter works with the production, context,
  and declaration-rename settings. An empty result says
  `No additions, deletions, or renames.`
- Structural mode uses lexical syntax foregrounds, pronounced red and green
  backgrounds for removed and added declarations, and a softer yellow
  background for modified declarations. Names and language keywords are bold,
  including in plain mode. Changed words use stronger red and green
  backgrounds and bold text. In color mode the declaration
  markers and word-change delimiters are omitted. File-tree statuses, line
  counts, and patch metadata use the same terminal palette.
- `v c` toggles structural diff colors and updates the View popout. Plain mode shows
  declaration markers and word-change delimiters. The choice persists for
  later structural views in the same invocation. A nonempty `NO_COLOR` starts
  the view in plain mode. The toggle redraws cached outlines and tree rows.
  Foregrounds retain at least 4.5:1 contrast against their sampled backgrounds,
  including syntax colors and word emphasis. Both light and dark themes use
  the actual terminal foreground/background and its queried ANSI colors.
  Missing default-color replies use named ANSI foregrounds and bold,
  underlined word emphasis without guessing a background. Missing ANSI replies
  use standard ANSI RGB values against the detected default colors.
  Only the visible page is syntax-colored, using borrowed display text;
  cached outlines and rows retain no syntax-token strings. Coloring preserves
  source text and does not expose hidden bodies.
  Colors are sampled at startup; changing the terminal theme requires restarting Tix.
- Structural preparation uses a fresh bounded repository and the selected
  old/new resources, including the active merge parent, branch comparison,
  staged blobs, and current unstaged or untracked contents. The view retains
  detached paths, display rows, and parsed outlines sharing their source text.
  Preparation caches line counts without text conversion. Empty diffs say there
  are no file changes. Empty or mode-only files retain their headers. Unsupported
  languages, binary or oversized data, invalid UTF-8, and malformed syntax
  retain their file-tree entry and headers with an explicit unavailable-outline
  reason. Holding modified Enter does not reopen the view; inspection during
  selection or conflict resolution does not confirm an edit. Synthetic history
  rows expand instead. Terminals must report modified Enter separately.
  Entering a diff view drops the navigation repository and idle line-count
  workers, retaining their completed display data while the user reads.
- An `Enter` whole-commit patch starts with commit identity and a Git-style per-path
  diffstat in diff order. Each textual path retains Git's churn count and bar,
  followed by an aligned signed net `additions - deletions` count. Parent/root,
  kind totals, and aggregate line totals follow before the internal patch and any
  per-path external diff drivers.
- Plain `Enter` diffs honor Git attributes, text conversion, binary detection,
  external diff commands, and the configured `core.pager` pipeline. Structural
  mode honors attributes and text conversion without launching a diff tool or pager.
- Hunks sent to the pager preserve the carriage returns in CRLF lines.
- Only validated text is tokenized for patches and line counts, including counts
  for external diff commands. Additions and deletions compare the existing text
  with an empty side; an existing empty file remains a text resource. Binary
  resources and paths missing on both sides have no line counts. Opening a path
  missing on both sides reports an error directing the user to refresh the changes
  and select an existing file, without launching a pager or external command.
- Per-path and aggregate diff stats in changes panes, whole-commit diffs, commit
  editors, and worktree-picker base stats count Git-form content without textconv.
  Binary files retain binary stats even when textconv provides a textual patch.
  Whole-commit summaries reuse cached counts when available; displayed patches
  still honor textconv.
- Binary, submodule, conflicted, and otherwise unavailable file diffs do not
  launch an inappropriate pager; the changes status line reports the reason.
- The built-in viewer takes over the alternate screen and supports the same
  vertical and horizontal navigation keys. `Enter` advances from a whole-commit
  internal diff to external drivers; `q` or `Escape` returns to tix.
- External programs run with the terminal suspended and restored afterward.
  They retain terminal ownership until they return. A pending termination
  request then exits Tix without accepting edited contents. `SIGINT` received
  while a foreground editor, pager, diff driver, or remote deletion
  runs is consumed on its return so cancelling that program lets the UI resume;
  `SIGTERM`, `SIGHUP`, and `SIGQUIT` remain pending. A signal during the pager's
  acknowledgement prompt exits Tix normally.
  Broken-pipe writes are accepted. If a pager exits within 250 ms, its already
  displayed output is retained until a keypress so short output remains readable.

## Signature verification and editing

### Signatures

- Presence of `gpgsig` or `gpgsig-sha256` marks a commit as signed but
  unverified; history loading does not validate signatures eagerly.
- The `s` hint appears only while the viewport has work to verify and disappears
  after success. Verification uses Git-compatible repository configuration.
- Failures show their count with a bright-red marker. Moving the history
  selection resets failed visible states to unverified so verification can be
  retried.

### Reword

- `e`, then `r`, is available for editable ordinary commits after history completion,
  including ancestors of merge commits.
- The configured Git editor receives a document containing `Author`,
  `AuthorDate`, `Committer`, `CommitterDate`, `CommentChar`, and the complete
  message in a temporary `.md` file for syntax highlighting. Author identity and
  time are retained; the committer fields show the repository's configured
  current committer. When Git's configured author differs from `Author`, a
  commented `ConfiguredAuthor` directly below it can be uncommented to override
  `Author` while retaining `AuthorDate`.
- The document appends the same commented Git-style per-path diffstat as
  new-commit editors, including churn, signed net line counts, and totals. Counts
  compare the selected commit with its first parent, or the empty tree for a
  root. Pending rebases use their recorded original parent.
- `CommentChar` is a non-empty single-line byte prefix, defaults to `;`, and is
  recognized only at column zero. Parsing removes those lines and applies
  Git-style whitespace cleanup.
- Missing `Assisted-by` and `Co-authored-by` trailers are offered as adjacent
  `;`-prefixed opt-ins. Their values come from `tix.trailer.assistedBy` and
  `tix.trailer.coAuthoredBy`. Both keys are multi-value. Suggestions follow
  configuration order, including values from different sources
  and repeated identities, so users can select among different models. An unset
  key defaults to `GPT 5.6` or `GPT 5.6 <codex@openai.com>` respectively.
  Following comments identify each value's configuration file, a non-file
  override source, or the key that can replace a default. Every configured value
  must be non-empty and single-line. An existing trailer anywhere in the message
  body suppresses only suggestions with the same key and value. Keys match
  case-insensitively, and parsed values match case-sensitively.
- An unchanged editor document is a no-op. Otherwise tix recreates the commit,
  signs it when commit-signing configuration is enabled, and rewrites every
  descendant with corrected parentage, preserving its tree when parent content is
  unchanged. Pending descendants retain their original parent or merge replay
  checkpoint for time travel. Rewording an already-pending commit retains that state;
  an edited commit whose tree and parent are already final needs no replay marker.
  Mutable refs follow every rewritten commit; tags and remote-tracking refs remain
  unchanged.
- Rewording preserves staged and unstaged changes. A metadata-only rewrite does
  not reset the index of any worktree whose checked-out tree is unchanged,
  including linked worktrees and empty rewritten descendants. Index entries,
  flags, and staged-only files are retained exactly.
- Every commit object actually rewritten by an edit receives the repository's
  current committer identity and date immediately before signing and writing.
  Edited committer fields cannot override it; untouched commit objects retain
  their existing identity and object ID.
- Command-line message inputs replace only the message, retain
  editor-comment-looking lines as content, and are a no-op when their cleaned
  message already matches the commit.
- Editor, signing, parsing, writing, or reference-update failures are shown in
  the main status line and do not leave a repository retained by the UI.

### New commits

- If excluding hidden history leaves no visible commit, each current view tip is
  shown as a selectable boundary without exposing its ancestry. An unborn
  `HEAD` instead falls back to the configured hidden branch tips. A born base
  supports creating the first stack commit and editing an empty rebase todo;
  rebase-update can advance it to a newer hidden tip without requiring a commit.
  Creating on an unborn base creates the branch there without moving the hidden branch.
- Creating above a hidden base advances only the branch selected by `HEAD`, or
  `HEAD` itself when detached. Other refs at that base, including local branches
  and direct pins, retain their targets; their worktrees retain their index and
  local files. This applies to ordinary and empty creation, including `tix new`.
  Visible descendants retain normal insertion and replay behavior, and AutoMerge
  inputs follow the actual destinations of their named refs.
- `a w` creates a child of the selected commit from tracked changes, or a root
  commit for an unborn `HEAD`. A changed index wins; otherwise, tracked worktree
  changes are used. Untracked files never enter an implicit new commit and remain
  untracked. It is available only with a live worktree, after history completion,
  including when the selected parent has merge descendants.
- `a Shift-N` creates an explicit empty commit which reuses the selected parent's
  tree, or the empty tree for an unborn history. Existing index and worktree
  state is preserved exactly. Both forms reject unresolved index conflicts.
- `a Shift-W` (`neW-below`) commits staged changes, or tracked worktree changes
  when the index matches `HEAD`, immediately below the selected `HEAD` commit.
  It requires an editable ordinary commit, including a root; reviews, AutoMerges,
  merge commits, pending commits, hidden boundaries, and unresolved conflicts
  are ineligible. The worktree-changes cache advertises it alongside `new` only
  at an eligible `HEAD`.
- Insertion below applies the selected delta onto HEAD's parent tree in memory,
  then replays HEAD onto the new commit. Both steps must merge cleanly and their
  final tree must match the selected candidate tree. Conflicts abort before the
  editor opens without materializing a conflict or changing repository state.
  Editor cancellation likewise leaves objects, refs, the index, and worktree
  unchanged. A successful insertion keeps HEAD on the rewritten upper commit,
  selects the new lower commit, and leaves sibling commits untouched. Descendants
  follow normal lazy-rebase rules. The active worktree files are never checked out;
  resetting its index to the rewritten HEAD leaves exactly the uncommitted remainder.
  Other affected worktrees use normal checkout preflight and preserve their local
  staging; conflicting local changes abort the operation.
- Ordinary creation, empty creation, and `tix new` reject a pending selected parent,
  including when it differs from `HEAD`. Insertion below checks both `HEAD` and
  the new commit's immediate parent. These checks use only those commits' own
  states: older pending
  ancestry does not block creation or require replay, whether hidden tips are
  available or not. AutoMerge parents remain eligible and use normal AutoMerge
  dependency maintenance. Unborn root creation has no parent to validate.
- A current worktree-changes cache controls which actions are advertised without
  opening a repository: tracked changes offer `new` and `new-empty`, plus
  `neW-below` at an eligible `HEAD`, while a
  clean or untracked-only worktree offers only `new-empty`. If no current cache is
  available, eligible creation actions are shown and validate their candidate before opening the
  editor, directing an empty candidate to `new-empty`.
- Before launching the editor, tix resolves identities, signing configuration,
  index conflicts, filters,
  candidate tree, per-path diffstat, and a provisional commit entirely through an
  in-memory object database. Cancellation and preflight failure write no object,
  reference, index, or worktree state.
- A changed index supplies the complete commit tree and wins over unstaged
  changes. Otherwise, when the worktree `HEAD` is the selected parent, tracked
  worktree changes are filtered into a tree. A normal `new` rejects a tree equal
  to its parent; `new-empty` deliberately reuses it.
- The Markdown editor buffer contains editable identities and dates, initial
  message text, optional attribution trailers, and a commented Git-style
  per-path diffstat with signed net line counts. Commit hooks are not run.
- `tix.new.message` configures the initial message as literal multiline text.
  When unset, it defaults to a `what` title and a `why` body (`what\n\nwhy\n`).
  An empty value starts with a blank message area while retaining the headers,
  trailer suggestions, and diffstat. Normal Git configuration precedence applies,
  so repository-local values override global values. The setting applies to
  normal, empty, root, and below-HEAD creation, `tix new`, and the new commit
  produced by splitting. The editor still opens, and saving an unchanged document
  creates nothing. Explicit `-m`/`--file` input supplies the final message instead.
  Edited messages retain the usual comment and whitespace cleanup and must be
  non-empty before committing. Existing attribution trailers in the configured
  text suppress suggestions with a matching key and value. A following comment
  identifies the winning configuration file or non-file override for
  `tix.new.message`, or its built-in default, even when no trailer suggestions
  are needed.

  Configure the text globally with the examples below, or omit `--global` to
  configure only the current repository. Removing an override reveals any
  lower-priority value, or the built-in default if none remains.

  ```sh
  # Start with a custom title and body.
  git config --global tix.new.message 'Summary of the change

  Why this change is needed.'

  # Start with a blank message area.
  git config --global tix.new.message ''

  # Remove the global override.
  git config --global --unset tix.new.message
  ```
- After editing, tix revalidates the destination, applies configured signing,
  marks descendants needing tree replay as pending, persists the prepared
  objects, and atomically advances mutable refs throughout the rewritten stack. This includes local
  branches, custom refs, direct tix pins, and a detached `HEAD`, while excluding
  tags and remote-tracking refs. Checked-out affected worktrees are preflighted;
  inaccessible or conflicting affected worktrees abort safely.

### Amend, spill, and split

- `a e` amends the current worktree's `@` commit with the changed index, or
  worktree changes when the index already matches `HEAD`. `a l` spills that
  commit's tree delta into the worktree by replacing its tree with its first
  parent's tree, or the empty tree for a root commit. Clean operations are
  unavailable and report a no-op through `tix amend|spill`.
- Command-line `tix amend --index` disables the worktree fallback. It amends
  staged index content when present and reports `nothing to amend` when the
  index matches `HEAD`, even if tracked worktree changes exist. This option does
  not alter the history-view amend action.
- Command-line `tix amend` finalizes a resolved conflict materialized at a pending
  `HEAD`. Unresolved index conflicts and pending commits below `HEAD` remain
  rejected.
- Command-line edits use the same default HEAD, applicable pin, review tips, and
  inferred hidden base as the history view. Unrelated refs do not broaden their
  descendant rewrite scope, while mutable refs pointing into that scope are
  still retargeted.
- After any command-line amend, spill, split, reword, new, rebase, or pending
  time-travel replay, successfully retargeted commit refs are printed after the
  command's existing result as sorted `full/ref/name: old-id -> new-id` lines.
  IDs use the same seven-character display as other command results. Ref
  creations, deletions, unchanged refs, and unreferenced replayed commits add no
  mapping line.
- With a path selected in the focused tree-changes block, the main `a` prefix
  offers `spill` and `a l` spills only that path against the displayed parent.
  `tix spill PATH...` atomically spills the named paths against the first
  parent; omitting paths keeps the whole-commit behavior.
- With a path selected in the focused worktree-changes block, the main `a`
  prefix offers `amend` and `a e` amends only that path. A staged row uses its
  index version; an unstaged row uses its filtered worktree version. If both
  rows exist for one path, the selected row determines the version. Unresolved
  indexes cannot be amended. Unrelated staged entries retain their index state.
  Collapsed untracked directories do not offer single-path amend; stage their
  files first.
  The CLI intentionally supports only whole-commit amending.
- `a Shift-S` is offered at `@` only when both staged and unstaged changes exist. It
  amends the unstaged changes into the source commit, then creates a new upper
  commit from the staged delta using the standard Markdown editor buffer. Both
  deltas are three-way applied in memory before the editor opens, so overlapping
  changes abort without writing objects or changing refs, the index, or files.
- `tix split [--todo]` performs the same split at `HEAD`: worktree changes are amended
  into the source commit and staged index changes become the new commit on top.
  Its upper-commit editor uses the same enrichment headers as the new-commit
  editor; `--todo` enables its Todo header. Existing source enrichments stay
  with the rewritten lower commit.
- A successful split leaves the worktree bytes untouched and resets the index to
  the new upper commit. The rewritten source retains its message and ancestry;
  the upper commit receives the edited message. Their final trees and ancestry
  need no replay marker; rewritten descendants use the same lazy rebase as amend
  and spill.
- Editing final commits leaves worktree files untouched and cheaply rewrites
  descendants. Resolving a pending merge can update the worktree to the next
  conflict phase or completed merge result. Whole-commit edits reset the affected
  worktree's index to the rewritten commit; selected-path amend synchronizes only
  its destination and renamed source. A directly amended or spilled non-review
  commit already has its final tree and unchanged parent, so it is signed
  immediately when configured and is never pending. A zero-delta commit
  immediately adopts and is signed against its rewritten parent tree whenever
  that parent is final; it remains lazy only behind a pending parent. Previously
  final descendants whose result and ordered parent trees stay unchanged also
  remain final after their parent IDs change. Other reparented descendants carry
  `tix-rebase-parent`, retaining the original parent needed for later replay.
  Pending forms use a grey commit marker so they remain distinct from unsigned
  blue. A final descendant whose effective parents did not change retains its
  exact commit instead of being replayed merely because it is checked out.
- Edit graph discovery follows refs that point to commits and ignores refs whose
  targets are trees, blobs, or other non-commit objects.
- Time travel cherry-picks and signs pending editable commits reachable from its
  destination but not from the departure `HEAD`, plus the destination itself.
  On divergent branches this is
  the destination side after their shared ancestry; ordinary merges include all
  such parent paths, including pending sides beneath finalized merges. Finalized
  review roots, hidden boundaries, and shallow boundaries further limit replay.
  Older shared ancestry and unrelated branches retain their exact commit IDs and
  parent links, even when pending. Rewritten commits lazily reparent affected
  descendants in the loaded edit scope, including sibling branches and commits
  beyond the destination. Their refs and pins move in the same transaction;
  their trees and original replay bases remain available for later travel.
  Pending commits outside the replay scope provide their existing trees without replay.
  A completed final replay does not reload history; another pass loads only the
  remapped edit graph and replay route, never unrelated references.
  A conflict retains the ours tree, exact merge-result
  tree, an owned plan for its final index, prepared commits, and in-memory objects without changing
  the repository. The actual conflicting row is selected and centered with normal
  history-boundary clamping and shows a steady red conflict marker; `<enter>` persists
  the prepared rebase, leaves affected later commits lazy, checks
  out the conflicting commit at the ours tree, then checks out the merge result and constructs the
  provisional index from the retained plan. `Esc` discards the suspended operation; navigation and
  other read-only actions leave the choice armed, while repository-changing actions
  and refresh are blocked. Key-release events are not actions and leave it armed.
  Once an `Esc` press cancels it, repeats from that press cannot return to or close
  the worktrunk picker.
  Diagnostics warn when a conflict suspends the rebase and record whether it is
  accepted, discarded, or fails during checkout.
- A checked-out unresolved index keeps `C` at `@`, overrides dirty `🫟`, and
  disables time travel until all conflict stages are resolved. The worktree
  changes block is shown for resolution.
- Accepting a conflict remembers the materialized commit, HEAD attachment,
  parents, and accumulated reference changes. If the conflict is resolved and
  amended outside tix, refresh recognizes completion only when HEAD remains
  attached the same way, moves to a same-parent replacement, and the
  conflict-free index exactly matches that replacement's tree. Tix then removes
  any pending-rebase marker preserved by Git's amend, appends both reference
  transitions to the same undo operation, and clears the mandatory prompt.
  Staging a resolution without amending remains incomplete. An unrelated HEAD
  move stays blocked with a diagnostic and can still be left with normal `q`.
  Tix's own `<enter>` amend also completes an identical-tree resolution so no
  pending marker can survive merely because the tree did not change.
- A materialized todo conflict keeps a high-contrast `REBASE PAUSED` attention
  notice until its saved continuation completes or is stopped. The TUI loads it
  at startup, worktree activation, and reference/index changes, including pauses
  initiated in the CLI. When the filesystem monitor discovers a pause, the TUI
  reopens the changes panes for resolution and restores their line-diff pool
  and worktree watching before redraw.
  The notice identifies the operation and remaining work, updates readiness
  when the index changes, and explains blocked state. `<enter>` continues and
  `Esc` stops. History and changes-pane navigation, display toggles,
  copying, diffs, refresh, and conflict-resolution amendments stay available;
  unrelated mutations, including ref-tree edits, are blocked. Pane-local
  `<enter>` and `Esc` retain their inspection and focus behavior; `q` closes
  panels before quitting. Quitting,
  including Ctrl-C, preserves an accepted session. Only detached display data is
  kept while idle; each continuation opens a fresh repository. Session inspection
  runs on filesystem/focus events and before mutations, not on history navigation.
  The TUI does not stream another process's live rebase progress.

### AutoMerge

- `a Shift-M` creates an AutoMerge at the selected `HEAD`. Its initial input uses
  the single local branch or ordinary pin naming HEAD, or HEAD's effective
  change ID if no unambiguous name exists. A symbolic pin of the same local
  branch does not count twice. Source refs stay where they are and the result is
  checked out detached. The same action adds inputs to an existing AutoMerge HEAD.
- At HEAD, inputs are chosen with the command popup's fuzzy picker, ordered by
  local branches, ordinary pins, remote branches, then tags which peel to commits.
  Choosing an ancestor of HEAD changes nothing and explains why. Inputs retain
  insertion order; an identity can subscribe only once. An AutoMerge cannot
  subscribe to itself or its descendants, including through a branch attachment.
- On a non-HEAD commit outside HEAD's ancestry, the action is labeled
  `AutoMerge into HEAD`. Descendants of an AutoMerge HEAD are excluded. The
  selected commit's local branches and ordinary pins take priority: one
  canonical source is used directly, and multiple sources open the same fuzzy
  picker with branches first. If none exists, Tix uses the commit's effective change ID.
  An available tag or remote ref alone does not replace change tracking. HEAD
  and ancestry are revalidated when the action executes.
- Each live input remains a Git parent. Inputs are merged in order; a conflict
  mutes that input's entire contribution, including files which merged cleanly,
  and merging continues with later inputs. Muted parents are excluded from the
  intermediate ancestry used to calculate later merge bases. The generated
  title groups each status with its input, for example `[✔️ A] [💥 B] [✔️ 📌]`;
  pins show only their symbol and change inputs show abbreviated change IDs with
  the same included or muted symbols. The commit body's `AutoMerge inputs:`
  section contains one bullet per input, in title order, starting with that
  input's status symbol and label. Each bullet explains inclusion or exclusion
  and identifies the full reference or change ID. Pin bullets name the pin and
  its symbolic target when present, so repeated pin symbols remain distinguishable.
  Muted inputs contribute no content because of conflicts or pending replay.
  Eager rebuilds regenerate the title and this section, preserving other body
  text; lazy rebuilds retain the previous message until content is replayed.
  Message generation uses the operation's existing reference snapshots and
  stable source identities, without extra repository reads during UI display.
  Reword, amend, spill, split, and squash cannot edit generated content. Ordinary
  descendants and separate notes/enrichments remain editable.
- A repeated `tix-auto-merge` commit header stores each input's full ref name or
  change ID, last resolved commit, and included/muted state. This identity survives process
  restarts, signing, and lazy rebases, including when several subscriptions
  converge onto one Git parent. Distinct ref subscriptions never collapse merely
  because their commit IDs coincide. Ref inputs use
  `1 <commit-id> <included|muted> <full-ref>`; change inputs use
  `1 <commit-id> <included|muted> change-id <full-change-id>`. Re-adding a change
  explicitly selects the supplied version of that identity. Unnamed inputs are
  retained by merge parent links; they create no tracking refs or pins.
- Remerging resolves every subscribed ref afresh, following external advances,
  resets, and force rewrites. Deleted refs and their old parents are pruned.
  One surviving subscription collapses the AutoMerge to that tip; zero surviving
  subscriptions retain the previous result with an explanatory notice.
- A change input follows the same logical commit through Tix rewrites and
  retained todo picks, never newly inserted children or copies. Splitting keeps
  the subscription on the lower commit that retains the change ID. Dropping the
  input, or squashing it into a different retained change ID, removes that
  subscription and applies the same collapse rules.
- Exact rewrites and todo placements take precedence over change-ID lookup.
  Otherwise, lookup is enabled only when actual hidden tips bound the active
  history; showing hidden history disables it. The operation builds one lazy
  index over that bounded projection, including offscreen commits. Expanding
  an operation's replay scope does not expand its lookup candidates; restricting
  travel to its departure-to-destination scope also preserves the original
  bounded lookup projection. Stale cached nodes, unrelated histories, reflogs,
  and unreachable objects are not searched.
  One match selects that version; no match retains the stored commit. Multiple
  matches, including the stored version when present, retain the stored commit
  and report ambiguity; timestamps never decide between versions. CLI diagnostics
  go to stderr, including those carried through rebase, reword, creation, and travel.
- Tix edits, rebases, and branch attachment maintain dependent AutoMerges in the
  current history projection, including offscreen commits and inputs outside the
  projection. Unrelated histories belonging to other worktrees are not expanded.
  Generated commits away from the checkout ancestry may remain lazily rebased.
  `a Shift-R` explicitly remerges the selected AutoMerge HEAD. Traveling onto an
  AutoMerge or an ordinary descendant also refreshes changes made outside Tix,
  including required AutoMerges on ordinary merge paths, but only inside the
  original travel scope. Inputs outside that scope are snapshots: their current
  trees may contribute to the merge, but travel never replays them. Affected
  descendants still follow rewritten parents lazily.
  If a refreshed AutoMerge collapses to an input outside the scope, travel checks
  out that exact input, even when pending.
  Watchers only refresh display data and never initiate a remerge.
- Travel replays pending inputs within its original scope independently. An input
  whose replay conflicts keeps its original tree and replay-base metadata and is
  muted; other inputs can still complete. Direct travel to that input offers
  normal conflict resolution when the input is within that travel's scope. If
  every input remains pending, the merge uses their common-base tree, or the empty
  tree when no common base exists.
- `a x` (`exclude from AutoMerge`) removes a selected input tip from an AutoMerge,
  including unnamed inputs.
  Multiple memberships open a picker naming the input ref or abbreviated change
  ID and the AutoMerge, so even converged refs remain distinguishable.
  `a Shift-X` (`eXclude input`) at an AutoMerge selects an input to remove.
  These actions remove subscriptions without deleting input refs. Automatic
  checkout cleanup never consumes a subscribed ordinary pin.
- AutoMerges remain ordinary `pick` lines in rebase todos. Their parents derive
  from refs' planned destinations and change inputs' retained picks across all
  fork sections; deleting a pick drops that AutoMerge. Ordinary merge commands
  preserve their explicit ordered parent slots.
  Derived updates, input replays, notes, signing, ref checks, checkout preflights,
  and undo use the shared edit machinery and one grouped undo operation.
  Input refs are snapshots for each operation. Concurrent changes to inputs that
  Tix does not update are picked up by the next remerge; refs Tix changes retain
  expected-value checks. Unchanged inputs create neither reflog entries nor undo
  changes.
  Edits, review completion, and todos use the same bounded executor for tree
  application, optional-input conflicts, AutoMerge rebuilding, replay markers,
  change-ID inheritance, and signing. Their planning rules remain independent.
- History loading inspects AutoMerge headers throughout the editable projection,
  independently of viewport text loading, and caches both positive and negative
  results by immutable commit ID. Idle application state retains detached recipes,
  selection eligibility, and picker data only. Pin-consuming checkouts may reload
  the current projection to determine which pins must be retained.
  The graph distinguishes an unloaded frontier from a loaded root or shallow
  boundary. Reading an external input's ancestry does not expand the editable
  scope; descendant rewrites remain confined to that scope.

### Reviews

- `a r` starts a review from any eligible non-boundary commit, including ancestors of merges.
  If exactly one selectable strict ancestor can be the review base, review starts
  with it immediately. Otherwise tix limits navigation to the selected commit's
  ancestry; the connected hidden base remains selectable, `<enter>` confirms it,
  and Escape cancels before any repository change.
- Starting does not preflight index or worktree cleanliness; Git's checkout
  decides whether existing changes permit activation. The reviewed tip and base
  must not be pending. After confirmation, tix claims the first numeric identity
  `N` unused by its review, root, and return refs, creates
  `refs/worktree/tix/review/N` at the reviewed tip, and creates an
  unsigned ordinary `review` commit at the base with
  `tix-rebase: onto refs/worktree/tix/review/N`. Starting always creates a
  dedicated review-owned worktree-local tix pin at
  `refs/worktree/tix/pins/review/N` for the departure, symbolic for an attached
  branch and direct for a detached checkout, and names it in the
  `tix-review-return-to` header. Ordinary travel, pin creation, and unpinning do
  not consume or reuse these pins. HEAD is detached at the review commit,
  its base tree fills the index, and the reviewed tip tree remains in the worktree
  as unstaged changes. The internal pin keeps the departure and its ancestry
  visible without appearing as an ordinary pin decoration.
  `refs/worktree/tix/review/roots/N` retains the review commit independently of
  ordinary pins. This protected root ref follows edits and is removed with the
  review resources. It keeps the review visible in every history view after
  travelling below it, removing an ordinary pin, or deleting its last successor,
  so the user can travel back to finish or delete the review root to cancel.
  If checkout is blocked, the prepared review resources remain and tix reports
  the full review commit ID so the user can clean the index and worktree before
  switching to it.
  Reviews never share return pins, even when they depart from the same ref or
  commit, so finishing one cannot consume another review's return path.
  Finishing maps the recorded return target through the rewrite, deletes that
  exact pin with the review resources, and uses normal time-travel checkout
  semantics to restore attached or detached HEAD. The saved checkout can be
  the review base or another ancestor of the reviewed tip. Existing symbolic
  review refs remain readable.
- Reviewed-tip refs are resources, not traversal tips; review-root refs retain
  review history without named or pin decorations. Reviewed-tip refs
  remain visible in every ref mode: one active ref is shown as `review`, while
  multiple refs are shown as `review:N`. Review
  commits replace the normal signature disc with a filled diamond in the graph;
  `@` still takes precedence at `HEAD`. A checked-out review shades the visible
  row prefix purple with contrasting black text up to a one-space margin before
  its title, even while selected. Ordinary
  edits preserve the review header and otherwise keep
  their normal signing and lazy-rebase behavior.
- At a checked-out review commit, amend follows the ordinary index-first,
  worktree-fallback behavior, including worktree-only review deltas. It leaves
  worktree bytes and the review header intact, removes signatures, and marks only
  affected descendants for lazy replay. Pending ancestry below the review
  boundary remains untouched and does not block the amend.
- `a r` finishes a selected review when status is completely clean and the current
  worktree HEAD is the review commit or one of its successors. Ordinary commits
  inserted below the review, up to the first ancestor shared with its reviewed
  tip, are transplanted oldest first onto that tip. Each keeps its own patch,
  author, message, change ID, and notes; mutable refs and affected descendants
  follow the rewrite. Hidden, pending, or non-single-parent additions are rejected,
  and a conflicting transplant leaves the review and checkout unchanged. The
  shared base may itself be a merge. The review commit follows those additions
  (or the reviewed tip when there are none) with its exact tree, review
  header removed, updated committer, and configured signature. Review-side
  descendants retain exact trees and are signed without pending markers. With one
  review-side leaf, the reviewed tip's prior descendants are lazily reparented
  after it; with multiple leaves they branch directly after the finished review.
  AutoMerge boundaries and their descendants rebuild after the input refs settle;
  they do not become insertion points for the reviewed history.
  Finishing checks the update in every affected checkout before moving refs. If
  local changes block the update, it reports the affected worktree's path and
  leaves the review active.
  The resulting review commit's current patch is automatically marked
  `refackiewed` (`✨`), including an empty patch. This marks the finished review
  commit even when checkout returns to a descendant. The approval and review-ref
  deletion share the same atomic ref/worktree transaction; cancelling a suspended
  finish publishes neither.
- Finishing records one undo operation, including the full transplanted history,
  checkout attachment, review and saved-worktree refs, return pin, and patch
  approval. Undo restores the clean review state immediately before finishing;
  redo restores the completed state, including after restarting tix. These
  review-ending operations remain available while another review is active and
  after undo restores the finished review. An accepted return-checkout conflict
  and its resolution share the same undo operation. Cancelling an unpublished
  preview creates no entry and preserves redo. Starting or cancelling a review
  still clears undo history; ordinary edits during active reviews remain
  unrecorded and clear any previous finish's redo history. Ordinary pin-only
  changes are recorded and remain undoable and redoable during a review,
  including with staged or unstaged review changes; they preserve the checkout,
  index, and worktree exactly.
- If the recorded review return ref is missing, finishing leaves the repository
  untouched and limits navigation to visible non-review commits descended from
  the reviewed tip. The reviewed tip is selected initially when visible;
  otherwise the nearest eligible row is selected. `<enter>` finishes the review,
  maps the chosen commit through that rewrite, and checks it out detached, while
  Escape cancels recovery.
  Hidden, unrelated, and review commits are not selectable return targets.
- Delete is unavailable for a review commit with descendants. Deleting a review
  leaf cancels the review: tracked review changes are discarded, its recorded
  return checkout is restored, and the departure pin is consumed. Finishing a
  review or dropping one through a rebase todo also deletes its review and root
  refs and optional saved-worktree ref atomically; reordering or rewriting it preserves the
  headers and resources. Review stash refs are internal: they are not traversal
  tips or named decorations, but their saved review leaf carries a `🎁` marker.

#### Command-line reviews

- `tix review start --base BASE [TIP]` uses the same preparation and checkout as
  `a r`. `TIP` defaults to `HEAD`, and `BASE` names a selectable strict ancestor.
  Accept Git revisions and unambiguous Tix change IDs. If checkout fails after
  preparation, exit nonzero and report the full prepared review commit ID on
  stderr. The review remains available for recovery.
- `tix review finish [REVIEW] [--return-to REV]` uses the same cleanliness checks,
  rewrite, patch approval, and undo entry as `a r`. With no `REVIEW`, require
  exactly one active review root in `HEAD`'s ancestry. `REVIEW` accepts a Git
  revision or Tix change ID. If the saved return target is missing, request
  `--return-to` before applying the rewrite. That option selects a detached
  return checkout at the visible reviewed tip or one of its visible non-review
  descendants. A checkout conflict exits nonzero without materializing it.
- On success, both commands print only the full Git commit ID and full Tix
  change ID of the resulting review commit, separated by a space, on stdout.
  Finishing reports the integrated review commit regardless of the restored checkout.

### Delete commits

- `a d` immediately deletes a selected ordinary or AutoMerge commit after history
  completion, including when it has ordinary merge descendants. Other merge commits
  remain ineligible.
- Deleting does not require a worktree. Descendants are reparented with
  unchanged trees and marked when tree replay is needed; mutable refs throughout the
  rewritten stack move atomically. Tags and remote-tracking refs remain unchanged.
- When the selected commit is the current worktree `HEAD`, Git preflights and
  applies a two-tree index/worktree transition which discards only that commit's
  tracked delta. Conflicting staged, tracked, or untracked state refuses the
  operation; unrelated untracked content survives. Deleting an AutoMerge uses
  its first parent and preserves the input commits and their refs. When `HEAD`
  is outside the deleted commit's descendant history, including an input just
  below an AutoMerge, it stays where it is without a checkout-target prompt;
  the index and worktree are untouched.
- Deleting an attached root deletes the branch and leaves symbolic `HEAD`
  unborn. A selected detached root is rejected because it cannot produce a valid
  unborn `HEAD`. Success refreshes history and selects the parent when present.
- `tix delete REV` resolves a Git revision or Tix change ID and runs the same
  delete operation without opening the UI. Ordinary deletions follow the usual
  undo rules. Checkout conflicts exit nonzero without materializing them. Deletes
  require an existing `HEAD` and an editable target. A reference to an older
  version of a review commit cannot cancel the current review.
- Deleting the checked-out review leaf through `tix delete` uses the same
  cancellation and return checkout as `a d`. After finishing a review, its
  resulting commits can be deleted newest first like other ordinary commits.

### Erase commits

- `a Shift-E` removes the selected commit and reparents its descendants to bypass
  it. Ordinary descendants keep their exact trees. Changes from the erased
  commit that are present in those snapshots become part of the new history at
  those descendants. Pending descendants remain pending with their replay state
  mapped to the new ancestry.
- Affected AutoMerges re-merge from their updated inputs using the usual
  subscription rules. Pending AutoMerges update their inputs and retain their
  recorded trees until replay. Erase does not replay any input commits.
- Erase uses the same commit eligibility, ref updates, undo, and selected-tip
  checkout behavior as Delete. When `HEAD` is a rewritten ordinary descendant,
  its tree, index, and worktree stay intact, including staged and unstaged
  changes. A checked-out AutoMerge follows its rebuilt tree.

### Transactional rebases

- All edits share one in-memory rebase primitive.
  Forks and ordered merge parents are preserved, and all commit/tree
  preparation—including cherry-pick conflict detection—finishes before objects
  become reachable through refs.
- `Tree::LeaveAsIs` rewrites parentage without changing trees;
  `LeaveAsIsAndMark` records the original parent in `tix-rebase-parent` for ordinary
  single-parent commits, or the merge replay state described below, only when later
  replay needs it; and `CherryPick` transplants each tree delta.
  Edits that replay commit trees do so eagerly along the affected path through
  the current worktree's checked-out ancestry before publication. The edited
  root of a direct amend or spill already has its final tree and does not receive
  a redundant worktree transition. Transplants additionally replay every selected
  path and required pending destination ancestry. Other affected descendants on
  unrelated branches and in other worktrees remain lazy unless their delta is empty and their parent is
  final, or the metadata-only rewrite rule below applies. A successful repeated
  rebase clears the marker through its checkout destination.
  On conflict, `tix-rebase-parent` identifies the original base and later descendants
  remain marked instead of being cherry-picked.
- Ordinary merges replay every changed parent against the original recorded merge
  tree. For each parent, Tix merges its old tree, the recorded merge tree, and its
  new tree to obtain a candidate; it then combines that candidate with the
  accumulated result using the recorded merge tree as the base. The recorded
  baseline stays fixed throughout replay. This preserves manual resolutions and
  merge-only edits, incorporates shared updates once, and exposes contradictory
  parent updates as conflicts. Ordinary merges never mute a contribution, and
  changed parent IDs must be final before the merge finishes; an unchanged
  parent can remain pending because its recorded contribution stays fixed. An
  unchanged corresponding parent tree requires no content replay. Parent order
  and slots remain intact through planning; identical resulting IDs are deduplicated only
  when writing the Git commit, while ancestry-redundant edges remain.
- Lazy and conflicting ordinary merges carry `tix-rebase-merge` metadata containing
  the original merge ID, current parent index, parent/combine phase, checkpoint ID,
  and ordered destination parent slots. Their actual Git parents always describe
  the intended destination topology. `refs/tix/replay/<pending-commit-id>` retains
  the checkpoint: either the original merge itself, or a private checkpoint commit
  whose tree is the accumulated result and whose sole parent is that original
  merge. These refs and checkpoint commits are hidden from ordinary history,
  decorations, reference following, and editable todo refs. They are published
  atomically with accepted conflicts or lazy results and participate in rollback
  and undo. Cancelling a preview publishes no replay resources.
- A clean staged index resolves the current merge phase through either `tix amend`
  or todo continuation. A parent-phase resolution becomes a candidate to combine;
  a combine-phase resolution becomes the accumulator for the next parent. Another
  conflict materializes the next phase and preserves pending state. Signatures and
  patch identity are finalized only after every phase finishes. Git amend with
  preserved headers likewise resolves one phase. Amending a merge does not execute
  its surrounding todo; later continuation recognizes its finalized replacement.
  An unchanged lazy merge can be replayed by amend; staged content edits to a lazy
  merge require time travel to HEAD first, so they cannot be mistaken for a
  conflict-phase resolution or lost during replay.
- Accepted todos also retain every continuation source, including later lazy
  commits and remaining fold sources, through `refs/tix/replay/todo-<conflict-id>/<commit-id>`.
  Each conflict owns its retention refs, so overlapping continuations remain
  independent. These hidden refs survive amendments and are released only when the surrounding
  continuation consumes their scope. This keeps saved todos usable after restart,
  clearing undo, and Git garbage collection. Their creation and release are
  transactional and undoable.
- Replay checkpoints survive restart and Git garbage collection independently of
  undo. Copying preserves the source occurrence's resources. An affected old
  resource is retired only after a bounded traversal proves its owner unreachable
  from active saved continuations, final non-replay/non-undo refs, and every
  worktree HEAD, including tags,
  remotes, stashes, and other branches. Incomplete traversal retains it. Undo keeps
  deleted checkpoints reachable and restores their refs; clearing undo leaves
  active replay resources intact. There is no background cleanup or idle
  repository ownership for replay resources.
- A previously final commit remains final when a rewrite changes only metadata:
  its result tree and ordered parent trees are unchanged, and every rewritten
  parent is final. Rewording a message or adding a commit header therefore
  reparents and re-signs affected final descendants without tree replay or
  pending markers, including off-checkout forks, ordinary merges, and qualifying AutoMerges.
  Existing pending commits still require their normal replay; metadata changes
  alone never finalize them. Hidden-boundary, checkout, and
  signature restrictions remain in force.
- Checkout-path validation considers only the current edit scope: visible
  commits and their displayed hidden boundary, or the frozen scope of a
  self-contained rebase plan. Cached commits below that boundary do not block
  edits in the visible stack. Direct edits check the commits they can rewrite
  and, for content edits, the edited commit's immediate parents. Metadata-only
  edits such as rewording use the recorded parent snapshots. Older pending
  history outside these inputs is used as-is, even when visible.
- `Signature::RedoIfNeeded` signs every rewritten commit when signing is
  configured and otherwise removes stale signature headers.
  `InvalidateExisting` empties existing signature values when signing is
  configured, making the empty field a pending-signature signal, or removes them
  when it is not. A pending-rebase commit can only use the invalidation policy,
  so it never carries a usable signature. Automatically rebased descendants
  retain their author and receive one configured current committer identity and
  timestamp for the operation.
- Ordinary edits retarget mutable local refs pointing into the rewritten set.
  History todos instead use their explicit reference lines. Ref changes use
  compare-and-swap transactions. One operation owns publication, requested checkout,
  pin cleanup, deferred branch deletion, and accepted conflict materialization;
  completion returns their combined undo changes. Checkout failure rolls back
  refs and worktrees and restores the original index. A failing post-checkout hook
  after Git has reached the destination reports a warning and retains the completed
  checkout in undo history. Newly written unreachable objects may remain for normal
  Git garbage collection.
- A suspended conflict temporarily owns a cloned repository with object memory
  while awaiting an explicit `<enter>` or `Esc` choice. Dropping it writes nothing;
  accepting it consumes the repository immediately after persisting the commit at
  the ours tree and materializing the retained merge result in the worktree and index.
  The retained index plan owns paths and object IDs without holding a repository handle.
  Delete, reword, commit insertion, review finishing, and other shared-rebase
  callers propagate this same suspended result instead of completing their ref
  transaction first. Thus a checkout-path conflict is reported by the initiating
  edit itself, and `Esc` leaves its repository snapshot unchanged.

### History rebase editor

- Selecting an eligible hidden boundary and pressing `a b` opens a Markdown
  `.md` todo. Its editable plan is read bottom-to-top like the history view:
  newest commands and refs are highest, and each stack ends in a centered
  `──── fork <id> ────` separator below its oldest command.
  IDs are shortened through repository configuration; metadata is loaded across
  the complete todo scope, repeats the full information visible in history, and
  always includes the subject. Base-level
  stacks end with `fork <id> (base) <title>` in the separator, with the title
  quoted for display without Markdown escaping. Fork points within the editable tree
  remain plain `fork <id>` separators. Every separator is centered with at least
  four `─` characters per side, and all span the widest editable line.
- When that boundary shows `⇣N`, `a u` opens the same editor with each base-level
  stack rooted at the corresponding hidden branch tip. Its otherwise unfamiliar
  separator is `fork <id> (updated-base) <title>`, with the display-quoted title
  including `[A]` and `[N]`. The hidden branch
  itself is not moved.
- `merge <source> <side-parent>…` replays an ordinary merge. The surrounding fork
  supplies its first parent; side parents are ordered commit IDs and can refer to
  results in other fork sections. The command preserves the source's parent-slot
  count, including through continuation; the editor cannot create merges or change
  their arity. All parent dependencies participate in cycle checks and replay
  ordering. Ordinary merges and AutoMerges cannot be fold sources or targets.
- Pick lines may be reordered or removed. `squash <id>`, `fixup <id>`, and
  `fixup -C <id>` fold an existing non-merge commit into the following `pick`
  or `empty` below it in the same fork. A fold may carry `@`, and fork
  separators naming any folded ID resolve to
  the combined result. A fork cannot begin with a fold when read bottom-to-top.
  Fork separators may otherwise target a pick below or any existing commit, so
  adding and removing separators creates
  and joins branches. `empty <title>` inserts an empty commit. Markdown code
  spans and equivalent plain commands are accepted; display text after an ID is
  informational and uses display quoting without Markdown escaping.
- Fold groups are materialized eagerly on every fork by applying their source
  deltas in bottom-to-top todo order. The result retains the first member's author, author
  time, encoding, and extra headers, starts with its message, receives the operation's committer,
  and is signed once. For `squash`, before every later full message, a permanent
  `# <short-id> <subject>` line identifies its source. Distinct raw authors of
  later squashed commits are appended in first-seen order as `Co-authored-by` trailers,
  excluding the first author and identities already named by a valid such
  trailer in any source message. Name and email pairs are compared without
  mailmap. All folded IDs and mutable refs map to the one resulting commit;
  resources owned by a later folded review commit are removed.
- `fixup` discards its source message and adds no author trailer. `fixup -C`
  replaces the accumulated message with its source's complete message, or with
  the body after the subject paragraph when the source has an `amend! ` marker.
  Leading indentation is ignored when recognizing the marker, and the
  replacement body keeps its original bytes.
  An empty replacement is allowed. The last replacement wins, including over
  earlier squash messages and generated trailers; subsequent `squash` messages
  append normally. Neither fixup mode changes the first member's author or
  generates a trailer for its source author. No additional message editor opens.
- Initial explicit rebases, including TUI rebase/rebase-update and CLI
  `tix rebase todo`, automatically group commits whose subjects begin with
  `fixup! `, `squash! `, or `amend! ` and mark them as `fixup`, `squash`, or
  `fixup -C`. These are ordinary commits with message conventions, not stored
  target links. Create them with `git commit --fixup=<target>`,
  `--squash=<target>`, or `--fixup=amend:<target>`. Git's
  `--fixup=reword:<target>` creates an `amend!` commit containing only a message
  change and ignores staged changes during creation.
- Autosquash ignores leading indentation when recognizing markers and matches
  original normalized subjects and IDs within each source's
  editable first-parent ancestry. It tries an exact subject, then a commit name
  or hash, then a subject prefix, choosing the earliest matching ancestor.
  Nested markers are stripped for lookup; the outermost marker selects the
  action. Unmatched and out-of-scope targets remain ordinary picks. Ordinary
  merges and AutoMerges cannot be fold sources or targets. Sibling branch
  commits are ineligible, even when displayed earlier in the todo.
- Multiple folds preserve Git's grouping order, including folds targeting an
  earlier fixup by hash. Contributions from separate branches use the original
  generated todo order. Moving a fold reconnects its children through its
  surviving original parent, retaining intervening commits and forks. Branch
  tips and a checkout at a consumed tip stay at the surviving stack tip.
  Shared ancestor targets affect their descendant forks. Moving a patch earlier
  can conflict when it depends on an intervening commit.
- Automatic marking happens only during initial todo generation. Edited
  commands and continuations are applied literally; users can change a generated
  fold to `pick` and reposition it. Internal replays during amend, reword, and
  travel do not automatically fold commits. Unlike Git's opt-in autosquash,
  Tix enables initial marking automatically. Its first-parent restriction,
  automatic squash message composition, and replacement of earlier squash
  messages follow Tix conventions rather than Git's full interactive behavior.
- The first line points to complete self-documenting help after the editable
  todo. All instructions are enclosed in Markdown comments so only separators,
  reference lines, and command lines participate in the editable plan.
- A versioned Markdown state comment makes the document independently
  applicable in a later process. It records full base, target, scope and tip IDs,
  checkout requirements, and compare-and-swap state for mutable refs. Ref names
  use Git-compatible C-style quoting so arbitrary ref bytes round-trip. Missing
  state cancels; present invalid state never reaches repository mutation. The
  state comment follows the complete help at the end of the document. Bottom-up
  todos use `tix-rebase-state-v3`; older state versions are rejected rather than
  interpreted with the opposite command order.
- The complete todo, including its state comment, is trusted input. Explicit
  state edits may change refs omitted from the generated editable plan, and
  those changes participate in undo. Before writing refs, rebase validates the
  complete undo change set; attempts to edit the undo queue itself fail without
  changing any refs or discarding prior undo history. Undo records the applied
  transaction's previous values, so a creation that finds the requested target
  already present cannot cause undo to delete that existing ref.
- Standalone `(ref, ref)` lines place direct mutable refs at the following fork
  separator or command result below them. Multiple consecutive lines share that
  destination. When multiple stacks share a fork destination, its mutable refs
  appear once in the generated document.
  Commit command metadata omits ref decorations because these lines are their
  sole editable representation.
  Existing displayed names may be moved or removed, and new unqualified names
  create local branches; explicit editable `refs/...` names are also accepted.
  Existing editable direct refs outside the generated todo are imported with
  their current target as compare-and-swap state and may be placed the same way.
  Short names follow the history display, ambiguous names expand to full names,
  and Git quoting preserves arbitrary bytes. Tags, remote-tracking refs, general
  symbolic refs, tix pins, stashes, and review resources remain hidden and
  unchanged.
- Pick lines use display-only state symbols documented in the footer: `↻` for a
  lazy rebase, `◌` for an invalidated signature awaiting signing, `◐` for an
  unverified signature, and `○` for an unsigned commit. Applicable states may be
  combined without changing plan semantics. Applicable `🚧`, `📝`, `✔️`, and `✨`
  enrichment gutter symbols appear before the signature-state disk as metadata.
- `@pick`, `@squash`, `@fixup`, `@fixup -C`, or `@empty` chooses the post-rebase
  commit. A generated todo keeps this marker even when `HEAD` is attached, but shows its branch as an
  ordinary ref. Versioned state remembers that attachment while the ref stays
  at the marked result. Moving it elsewhere detaches `HEAD`; adding `@` to one
  editable ref explicitly attaches it and is valid only at the marked result.
  The ref may be imported from outside the generated todo and is moved before
  `HEAD` is made symbolic to it. Removing the name deletes the ref. Checkout
  markers are invalid without a worktree. Todo generation and application
  reject an unborn `HEAD`.
- Within the ancestry ending at `@`, unchanged picks whose original parent is
  still their planned parent retain their IDs. Eager cherry-picking and re-signing
  starts at the first pending or structurally changed commit. Descendants
  above `@` and other resulting stacks retain their trees; those needing tree
  replay receive pending-rebase markers and invalidate old signatures for later
  time travel. Metadata-only rewrites follow the same final-state rule as other
  edits. With no explicit `@`, the current attached branch's resulting destination
  is inferred and its ancestry is replayed eagerly; a detached checkout is not
  inferred. Other ordinary steps needing replay remain lazy while squash groups
  are still materialized.
  Any conflict while applying a history todo first remains entirely in memory.
  The TUI projects the partial result, selects and centers the actual conflicting
  result with normal history-boundary clamping, and marks it with a steady red
  conflict marker; predicted ref decorations remain at their
  repository positions. Repository-backed overlay content is hidden while these
  candidate objects exist only in memory. History and pane navigation and other
  read-only actions leave the preview armed; repository-changing actions and
  refresh are blocked. `<enter>` accepts the partial result,
  moves already-final refs, records the ours tree in the conflicting commit, and
  checks out the retained merge result with its provisional index,
  and saves its continuation for either interface. Only `Esc` discards the
  preview without writes; cancelling a subsequent preview preserves the earlier
  saved pause. Cancellation and failed materialization synchronously restore
  the cached repository history before commit-message and changes panes resume
  loading, so the next frame cannot reference discarded in-memory objects.
  On continuation, `<enter>` stages paths that still have unresolved
  index entries, refuses to proceed if any unresolved stages remain, and amends the
  current conflicting commit from the complete staged index, including any additional
  staged changes. Unrelated unstaged changes remain untouched. Another conflict
  repeats the same explicit choice.
- Command-line apply, including todo `--edit-and-apply`, reports a conflict
  without changes unless `--materialize-conflicts` was explicitly supplied. Its
  continuation document uses the full null object ID for the command whose tree
  must come from the resolved index. Already produced commits use their new IDs,
  completed drops and fold sources disappear, unapplied fold sources retain
  their actions, and the remaining todo stays editable. A conflicting fold's
  message action is already recorded on the partial result and is not applied
  again by continuation. The index tree, including additional staged changes,
  becomes the resolved tree. An active session requires the captured checkout
  and expected refs. An external amendment is accepted only with unchanged HEAD
  attachment, the same change ID and ordered parents, and a resolved index
  matching the replacement tree. Incompatible HEAD/ref changes remain blocked;
  they never silently retarget the saved todo. Read-only status does not finalize
  external amendments. The next accepted continuation includes them in the
  grouped undo operation.
- Every interactive operation that rewrites the stack below `HEAD`, including
  todo application, runs on a scoped worker and shows its modal gauge after
  300 ms. TUI time travel also runs on a scoped worker and follows completed
  pending rebases on the destination ancestry. The history selection traverses
  each fixed viewport from bottom to top; crossing its top jumps the viewport
  by one page and places the selection at the bottom again. Compressed history
  temporarily uses its canonical rows for these frames and is restored afterward.
  The first and latest rows are drawn even for fast operations, with intermediate
  rows coalesced to at most 60 fps. Command-line time travel does not animate.
- Displayed mutable refs follow their explicit locations in the edited todo;
  omission deletes them and newly named refs require nonexistence. Refs checked
  by the transaction retain their observed state separately from their planned
  destination: deletion, an existing commit, or a step result. Automatic
  following is resolved once before replay; an unproduced step is an error,
  never a deleted AutoMerge input. Refs checked
  out by linked worktrees are displayed normally and may move, with their index
  and worktree updated through the same preflighted transition as other rebases,
  but may not be deleted. The current worktree's branch may be deleted only when
  the todo also moves or detaches `HEAD`; deletion is deferred until checkout
  succeeds. All remaining moves use one compare-and-swap transaction. Every
  other resulting leaf gets a direct
  `refs/worktree/tix/pins/*` ref, except the checked-out leaf. When `@` moves below
  a referenced leaf, the existing time-travel checkout detaches `HEAD` there while
  the ref stays at the leaf. Concurrent changes to refs being written make the
  transaction fail; the editor result is not rebuilt against a later graph
  snapshot. Leaving the document unchanged is a no-op unless the ancestry ending
  at `@` contains pending commits, rebase-update selected a newer base, or
  autosquash generated folds. Pending commits on other forks remain lazy and
  do not replay a clean checkout ancestry. Explicit
  `tix rebase apply` always
  applies a valid plan, even when its editable commands are unchanged. The first
  Markdown comment states which of these modes applies and explains that emptying
  the file or removing the `tix-rebase-state-v3` comment cancels. Continuation
  todos likewise state that saving unchanged continues the materialized rebase.

### Tree selection and transplants

- Space fixes an inclusive source root, initially selecting only that commit.
  The root must be an editable ordinary commit with exactly one parent. Selected
  paths can include ordinary merges and eligible AutoMerges. Hidden boundaries
  and unresolved conflict placeholders stop traversal; pending ordinary commits
  remain selectable. Discovery uses the
  complete editable projection, including off-screen commits; it never bridges
  a forbidden node by contracting it out of navigation.
- Shift-Space selects the entire eligible subtree and resets adjusted endpoints
  to its original tips. The command palette also offers **Select subtree**;
  the shifted shortcut is advertised only with enhanced keyboard support.
- Before leaf focus, navigation browses with the root fixed. Space on an
  unselected eligible commit adds every eligible root-to-cursor path using the first
  candidate tip containing it in display order; Space on selected membership
  does nothing. Candidate leaf slots retain their original tip, current
  endpoint, and inclusion state.
- The first `h` or `l` focuses the first candidate leaf; subsequent presses cycle
  all candidate slots, including unselected ones, restoring each remembered
  endpoint. `j`/`k` retain row navigation and `J`/`K` retain topological navigation.
  While leaf-focused, movement stays on that candidate's root-to-original-tip
  paths. Selected slots change membership live; unselected slots change only the
  preview. Space toggles the focused slot. Effective membership is the root plus
  all included paths; effective leaves discard overlapping ancestor endpoints.
- Enter advances through separate source, Copy/Move, Fork/Insert, destination,
  Above/Below, and final confirmation stages. Choices default to Copy, Fork,
  and Above when available. Selections containing AutoMerges offer both Copy
  and Move; the mode prompt explains that Copy freezes them and Move keeps them
  live. Multiple effective leaves permit only Fork. Each
  Enter confirms exactly one stage, and a distinct final Enter applies the
  rebase. Space and confirmation ignore key repeats/releases. Escape aborts
  everything, including nested menus and topological choices. No external todo
  editor is offered for the initial transplant.
- A dedicated selection gutter distinguishes root, selected paths, preview
  paths, numbered endpoints, and destination independently of the ordinary
  cursor and existing graph/status symbols. A persistent summary names the
  root, commit/leaf counts, operation, destination, and placement. Compressed
  history temporarily expands and is restored on exit. Resize and redraw retain
  selection. Topology or reference changes invalidate it with an explanation;
  unrelated mutations and paste cannot bypass it through the command palette.
  Idle state contains detached IDs and cached membership masks; navigation and
  drawing perform no patch hashing or tree replay. Source discovery indexes
  shared paths once; preview-only movement leaves selected membership cached.
  Descendant scope traversal visits each node and edge once per walk.
- Copy creates new occurrences without source refs; Move retains the selected
  internal branches and moves their refs with them. Excluded source descendants
  reconnect independently on every affected parent edge, bypassing selected
  commits along their first-parent chains to the nearest unselected ancestor.
  Selected parent edges map to their copied or moved occurrences; parents outside
  selection stay fixed and do not import unrelated side histories. Parent order
  and correspondence remain intact, including ancestry-redundant edges; identical
  resulting IDs are deduplicated only when writing commits.
  Fork leaves destination children and refs unchanged. Insert requires
  one effective leaf and advances applicable destination-tip refs to that leaf.
- Above makes the destination the source root's parent; Insert reconnects its
  former children above the selected leaf. Below uses the destination's parent;
  Insert reconnects only the destination above the leaf and preserves its
  siblings. Below is unavailable at hidden boundaries, parentless commits, or
  merge destinations. Above a hidden boundary adds independent children while
  preserving hidden history and its refs.
- Destinations inside the selection and resulting cycles are rejected before
  publication. Ancestor and excluded-descendant destinations are valid when the
  final graph is acyclic. An unchanged graph/ref result is a no-op. Live AutoMerge
  dependents continue through the existing automatic maintenance.
- Copy implicitly freezes each included AutoMerge into an ordinary merge using
  its recorded tree and ordered parents. Only the copied occurrence is frozen;
  the original remains subscribed to its inputs. Move keeps included AutoMerges
  live with their subscriptions and uses ordinary AutoMerge maintenance, as do
  ordinary rebases. There is no standalone freeze command, editor, action, or shortcut.
  If maintenance collapses a moved AutoMerge onto another result, conflict
  continuations reuse that commit and retain its ref and checkout destinations.
  Consuming the continuation releases all of its retained source refs, including
  external inputs no longer represented by a todo command.
- Freezing requires valid AutoMerge metadata matching its recorded parent slots,
  no muted inputs, and finalized recorded content. The frozen subject becomes
  prose such as `Merge A and B` or `Merge A, B, and C`, omitting generated icons,
  brackets, and pin entries; no remaining labels produces `Merge`. The original
  subject's line ending and every following byte are retained, including CRLF,
  blank lines, and non-UTF-8 body content. Freezing never resolves live input refs
  to regenerate that content.
- Frozen occurrences become ordinary before dependency expansion, including
  placeholders written after an earlier conflict. A plan may contain the live
  original and its frozen copy simultaneously. Copy preserves identity and notes
  without redirecting source refs or subscriptions. Freezing a copy survives
  conflict continuation and undo.
- All selected commits replay eagerly even when HEAD is elsewhere. Pending
  destination ancestors replay in the same transaction before selected commits;
  unrelated affected descendants remain lazy. A pending read-only anchor is
  rejected. Source refs follow moved originals, unreferenced result leaves are
  pinned, and HEAD stays on its logical original or mapped successor. Attachment
  survives when its branch still points there; otherwise HEAD detaches while
  preserving the advanced branch through existing pin rules. Successful UI/CLI
  selection identifies the transplanted root independently of HEAD.
- Final apply opens a fresh repository and revalidates the frozen references,
  source, destination, and HEAD. Loading, planning, and replay run in the progress
  worker, showing **Preparing rebase** before replay starts. The existing executor prepares changes,
  preflights affected worktree/index transitions, and publishes refs atomically.
  Checkout blockers preserve refs and worktrees. Conflicts use the existing
  materialize-or-abort flow; accepted continuations retain eager replay, result
  selection, and an unaffected existing checkout by produced commit ID so todo
  reordering is safe. Dropped commits stop requiring eager replay; a dropped
  result selection falls back to checkout.

### Commit and action shortcuts

- `a` toggles a two-line shortcut group with commit operations above general
  actions. Each action colors its shortcut letter cyan within its verb, capitalizing
  that letter for Shift bindings, as in `neW-below`, `New-empty`, `Split`, `Fetch`, `Push`,
  `AutoMerge`, `Remerge`, `sTash`, `unsTash`, and `eXclude`. No action label has a
  separate shortcut-letter prefix. The command picker uses the same labels and
  matches them without case sensitivity.
- `a o` rewords, `a w` creates a rebased child, `a Shift-W` inserts below `@`,
  `a Shift-N` creates an empty child, `a e` amends `@`, `a l` spills `@`, `a Shift-S` splits staged from
  unstaged changes, `a d` deletes a commit, and `a Shift-E` erases a commit when
  each action is available.
  With a Worktree path selected, `a d` discards that path's changes instead.
  `a b` rebases an eligible hidden base,
  `a u` rebases it onto the newer hidden branch tip when available, `a r` starts
  or finishes a review, `a s` squashes the selected commit, `a Shift-T` stashes or
  restores changes at `@`, and `a h` attaches the remembered branch at detached `HEAD` when available.
  `a Shift-M` creates or extends AutoMerge at HEAD, or adds a selected nonancestor
  commit to HEAD. `a Shift-R` remerges it, `a x` removes
  the selected input from an AutoMerge, and `a Shift-X` removes an input from the
  selected AutoMerge.
- The active branch for network actions is the attached `HEAD` branch, or the
  branch remembered by `refs/worktree/tix/pins/HEAD` while detached.
- `Shift-P` pushes from history or a focused Worktree block without an actions
  prefix; `a Shift-P` also pushes while Tree has focus. An open command popup
  consumes `Shift-P` as query text. Push is available whenever there is an active
  branch and runs `git push <remote> <branch>` for it. The remote follows
  Git's `branch.<name>.pushRemote`, `remote.pushDefault`, then
  `branch.<name>.remote` precedence, falling back to the sole remote, `origin`,
  or the literal `origin` when none is configured. If Git rejects the initial
  push because it requires force, tix offers `<enter>` to retry once with
  `git push --force-with-lease <remote> <branch>`; Escape cancels, and any
  failure of the guarded retry is final.
- URL-valued push remotes, including fork URLs configured by `gh pr checkout`,
  have no named remote-tracking ref for Git's default lease. Without a cached
  PR head, Tix reads the destination through `git ls-remote --refs` before the
  initial push and retains its commit ID for an explicit force-with-lease retry.
  The confirmation authorizes replacing that observed tip; a subsequent remote
  change rejects the retry. A missing branch gets a must-not-exist lease, and
  an inspection error stops the push. This read does not change tracking refs
  or `FETCH_HEAD`. Explicit leases from cached PR heads are also retained across
  the prompt, so a background cache refresh cannot change their expectation.
- Before each push attempt, including a force-with-lease retry, Tix checks the
  outgoing visible history of the branch through every merge parent,
  independently of the current checkout. When the visible history contains a
  pending commit, Git's dry run identifies the destination and its current tip.
  For a single destination update with a known tip, Tix excludes that tip and
  its ancestors. An explicit lease requires the same tip for the actual push,
  so a remote rewrite or deletion cannot invalidate the check. An initial
  push still requires confirmation if Git rejects it as non-fast-forward.
  The active view's hidden tips and all
  their ancestors are excluded, including hidden boundary commits. Showing
  hidden history or having no known hidden tips disables this check completely,
  including its source locks. A retry retains the original view's hidden tips.
  Validation uses native Git's local source ref and the original objects being
  transferred, ignoring replacement objects and ref namespaces. It refuses
  the push and identifies the blocking commit if an ordinary commit still needs
  lazy replay, conflict resolution, merge continuation, or signature finalization.
  AutoMerges count as finalized in any state, including muted inputs and pending
  metadata, but their visible Git parents are still checked. Refusal does not
  replay or otherwise change the local history. Standard ref locks protect the
  source branch and any symbolic referents from validation until Git exits,
  preventing concurrent rewrites from publishing unchecked history. Every exit
  path releases these locks; leaving Tix waits for an active push to finish.
- In blocking-network builds, `a Shift-F` is available whenever a fetch remote
  can be resolved, including at a detached `HEAD` without a remembered branch.
  It runs a gix fetch using the active branch's fetch remote when available,
  then the sole remote or `origin`. It uses that remote's configured fetch
  refspecs and tag policy and permits credential helpers without terminal
  prompting. Each ref created, fast-forwarded, or force-updated by the fetch
  receives a symbolic pin if its peeled commit or any ancestor occurs in the
  history view captured when fetching starts, including displayed hidden base
  rows. All merge parents participate, and custom refspec destinations and
  commit tags are eligible. Existing symbolic pins are reused; direct pins do
  not replace symbolic pins. Unchanged or rejected refs, non-commit tags, and
  refs sharing only ancestry outside that starting view are not newly pinned.
  The normal completion refresh brings the pinned history into view.
- Push, fetch, and picker worktree removal share one user background-task slot.
  Ordinary foreground actions remain available during push and fetch; worktree
  removal blocks exit and worktree switching until deletion finishes. Every task
  uses the existing message area, with completed work in dark gray and the
  remaining background unchanged. Held-command help takes precedence, followed
  by prompts, errors, and other notices; background progress resumes when those
  messages clear, without reserving a separate row. Progress wraps and moves
  above prefix popups like other messages. Fetch's monotonic phases
  allocate 0–5% to setup, 5–10% to connection and authentication, 10–15% to refs
  and negotiation, 15–30% to remote enumeration, counting, and compression,
  30–75% to pack receipt and indexing, 75–90% to delta resolution, and 90–95%
  to index and ref finalization. Completion clears the slot and refreshes
  references. Success uses a green message and failure a red one. Except for
  the rejected-push retry prompt, neither network operation accepts terminal
  input or suspends the TUI.
  Worktree removal maps validation to 0–5%, checkout scanning to 5%, checkout
  deletion to 10–85%, administration scanning to 85%, and administration
  deletion to 90–100%.
- Squash accepts any visible strict ancestor whose affected descendants contain no merges. With one eligible
  target it applies immediately; otherwise navigation is limited to eligible ancestors, `<enter>` confirms,
  and Escape cancels. A non-adjacent source is folded next to the target while intervening commits and sibling
  forks remain above the combined result. Squash uses the history-todo rebase, conflict, and continuation rules.
- Bracketed paste in history trims whitespace and accepts one uniquely
  resolvable hexadecimal commit-ID prefix or one full reverse-hex change ID in
  the Tix view. A copied `commit-hash change-id` pair resolves by its leading
  commit hash and verifies that the full change ID belongs to that commit, so
  siblings remain unambiguous. It copies that single-parent commit above the
  cursor through the shared transplant planner. A hidden boundary is a read-only anchor: its
  existing descendants and refs stay unchanged. An ambiguous change ID switches
  to commit IDs, selects the closest matching sibling, and offers `x` to cycle
  siblings. Invalid or unavailable operands produce an attention message.
- Paste preserves its checkout policy: the copied commit becomes HEAD. Away
  from current HEAD, checkout detaches and retains the departed branch through
  its ordinary HEAD pin. At attached HEAD, only the attached branch advances to
  the copy, including at a hidden anchor. Other refs at the destination stay
  put. Copies retain Git notes and change enrichment but do not duplicate active
  review resources. Paste uses ordinary progress, conflict, continuation, and
  undo handling, and is blocked while a tree selection is active.
- `2` and `@` invoke their time-travel modes directly, outside the group.
  Invoking either leaves an already expanded actions group open.
- After a tap, commit and action shortcuts keep the actions group open.
  Navigation or another recognized command closes it, matching the `v` display shortcut group.
  Plain `r` does not mutate the repository, and plain `t` has no action.
- The footer colors `a` in `actions` cyan; its expanded commit and action lines
  contain only the operations available for the current selection. An empty
  line says `no actions`.
- Missing diff data does not hide otherwise eligible `amend`, `spill`, `Split`,
  `sTash`, or `finish-review` actions. Hidden panes and the unwatched Worktree
  cache in Tree-only mode leave availability unknown; loaded current data hides
  inapplicable operations. Invoking these actions, `unsTash`, `new`, or
  `neW-below` reveals Tree + Worktree without changing focus or path scope.
  Each operation retains its normal preflight and no-op handling.
- The top-level `p`, `v`, `a`, `n`, and `?` keys are reserved for the command
  palette and their groups.
  Pressing a group key while another group is open switches directly to that
  group, and `p` opens the command palette from any group; `? e` cycles the
  changes panes.
- While the `v` group is open, `d`, `i`, `c`, `s`, `e`, `m`, `t`, `r`, and `h`
  control dates, IDs, entry selection, emails, names, mailmap, trailers,
  references, and hidden commits.
- The `n` in `enrich` toggles its shortcut group. On any commit eligible for rewording,
  `n t` toggles `[commit] todo`, preserving a saved note, and `n o` opens
  `[commit] note` in Git's editor as Markdown. Saving or removing a note preserves
  the todo flag, and toggling todo preserves the note. `n e` toggles
  `[tree] checks-pass` for any selected commit, including immutable boundaries.
  Clearing also removes its message; toggling it back on creates a plain mark.
  `n r` toggles `refackiewed` for the selected patch under the patch-identity
  eligibility rules above, leaving the enrichment group open after a tap.
  `n g` edits the real Git note and remains available when the commit-specific
  Tix actions are not. The group is mutually
  exclusive with the view, commit, actions, and information groups and otherwise follows
  their closing behavior.

## Refresh, focus, and diagnostics

- `gix::notify::RepositoryMonitor` owns project notifications. The changes pane
  requests a `gix::status::WorktreeStatusHandle` when it needs its first snapshot.
  Dirty checkouts keep the handle and reuse its status baseline. A clean snapshot
  releases the handle immediately. The project keeps observing the checkout and
  its discovered submodules, so a commit inside a clean submodule can trigger a
  new snapshot and show the modified gitlink in the changes pane.
  The event loop services the project and any retained status handle together,
  including their earliest deadline while the changes pane is hidden.
  The status handle retains detached data and a compressed index-entry projection.
  The monitor and handle release repositories and open index files while idle.
  Status collection runs synchronously and borrows the repository during refresh.
  Metadata notifications remain enabled to keep index and HEAD comparisons current.
  Metadata coverage is established before the initial history snapshot, with worktree
  coverage selected for the initial view without a redundant reset. It observes
  `HEAD`, loose and packed refs, linked-worktree
  HEAD and membership changes, and the direct or symbolic refs used by view and
  hide revspecs. Linked-worktree membership and each administrative root use
  non-recursive registrations, including directories whose `gitdir` file has
  not been created yet. Foreign private refs, reflogs, and operation state
  receive no recursive coverage; the current worktree's refs and operation
  directories retain it. These are logical subscriptions: native backends such
  as macOS FSEvents can observe registered directories recursively and filter
  events before delivery.
  Subscriptions stay within the worktree and its private and shared Git
  directories. No additional parent directories are subscribed to for detecting
  replacement of an entire root directory.
  Linked indexes, logs, locks, and unrelated metadata do not
  trigger history refreshes. Missing refs during an atomic update are transient;
  malformed or inaccessible ordinary refs remain errors.
- The worktrunk picker starts neither reference nor worktree watchers. Promoting
  a worktree to normal full-screen history restores the ordinary watched
  lifecycle.
- Before deleting the previewed worktree, the picker moves to the common
  repository and drops fill and line-diff repositories so redraws cannot reopen
  the disappearing checkout. Success and failure both re-inventory worktrees,
  discard index-keyed worker results and preview caches, and request the selected
  survivor immediately because Git-compatible removal may partly clean up.
- Ref changes that affect view or hidden tips trigger an incremental history
  refresh. Decoration-only changes avoid traversal. Filesystem-driven traversal
  changes, manual refresh, and display toggles preserve selection by commit ID.
  Edits retain the selection on the successor ID returned by the rewrite. A
  selected worktree HEAD or other moving reference follows its changed target,
  covering external branch and StGit patch rewrites. If none remains visible,
  selection falls back to the first selectable row.
- Worktree subscriptions are enabled only while the combined worktree block is enabled.
  The monitor observes the index when it is within those roots and watches the
  directories that Git status would walk. In watched directories it filters out
  ignored, untracked file events before they can invalidate the status snapshot.
  Tracked paths, directory changes, and ambiguous events still reach status.
  Unrepresentable directory or index paths fail the refresh before updating
  registrations or the saved index projection; partial directory sets are not used.
- Changing worktree coverage replaces the project monitor using a freshly opened,
  non-isolated repository, copying its current snapshot and notification options
  and changing only coverage.
  An unchanged selection neither reopens the repository nor resets the monitor;
  preview mode keeps its monitor slot empty. Reopening happens first, so an open
  failure preserves the existing monitor. Before constructing its replacement,
  tix takes and drops the old monitor, releasing all subscriptions and pending
  notifications, including metadata, without overlapping old and new resources.
  Construction failure leaves the monitor slot empty and propagates the error.
  On success, the next service establishes new baselines. The temporary repository
  is dropped before returning to the event loop.
  Initialized, configured submodules are watched recursively, including their
  metadata and nested worktrees; changes invalidate the enclosing top-level gitlink.
  Initialization, deinitialization, and configuration changes reconcile coverage.
- Read-access-only and incomplete metadata `.lock` activity are ignored; close-write
  notifications remain relevant. Completed atomic
  renames, index/HEAD updates, relevant worktree paths, and backend rescan requests
  invalidate the appropriate cache.
- When status fails for individual paths, the Worktree pane keeps readable
  changes visible and shows the error count and first diagnostic. Scoped
  refreshes match warnings by the Git path reported by status. If status
  supplies only a native path, the next path refresh scans the full worktree.
  A known change establishes dirtiness in the picker. An incomplete scan
  cannot establish a clean worktree or supply the snapshot for an edit.
- Incremental status refreshes untracked child events from their top-level path
  so collapsed directories appear and disappear consistently with a full status.
  Tracked file events retain their precise path scopes. Watcher event-kind and
  object-type hints are advisory; status refresh uses every reported path regardless
  of its hints. Ignored directories stay excluded even when a negated pattern
  matches a descendant, such as `!out/` beneath an ignored build tree.
- The changes pane reads `core.ignoreCase` directly when matching refreshed
  paths against cached rows, keeping symlink probes out of the worktree event stream.
- Index changes refresh only affected worktree paths when possible, while staged
  status is recomputed with configured rename detection. Ignore, attribute, and
  other status dependencies widen coverage when needed for a correct snapshot.
- Monitored status reuses a worker pool sized by `gitoxide.core.ioThreads`,
  matching `gix status`. The default is four workers on macOS and one per
  logical core elsewhere. Zero selects all logical cores.
- Staged status reuses one detached index expanded from the captured `HEAD` tree
  while its tree ID and effective path-protection settings remain unchanged.
  Full, configuration, layout, and status-target invalidations discard it.
  Failed or cancelled refreshes never publish a replacement. The cache retains
  no repository, object database, or open worktree index.
- Status loads attributes for content filters and attribute-constrained
  pathspecs, and ignore rules for directory walking. Ordinary pathspecs do not
  eagerly load either kind of pattern file.
- A successful refresh supplies the exact snapshot, delta and coverage used for
  display, even if the subscription closes before rendering. Incremental updates
  compare snapshots once and replace only changed rows. The monitor's coverage
  uses checkout case rules and directory boundaries to invalidate worktree line
  counts even when the status classification stays unchanged. Staged rows
  reuse counts when their blob IDs, modes, paths, indexed attributes, resolved
  configuration (including source/trust), and external attribute contents are
  unchanged. This detached key retains the configuration, attribute source paths
  and contents, and indexed attribute mappings without retaining a repository.
  Configuration, attribute, layout, and explicit full refreshes invalidate reuse;
  external inputs are compared on every refresh even without their own notification.
  Configuration changes and attribute notifications release line-diff workers so
  the next batch opens current configuration. Unaffected rows retain their cached
  counts, including when only index metadata changes. A full refresh
  rebuilds display rows from the snapshot, even if its delta is empty after a
  previous display failure. When a directory replaces a tracked file, the deleted
  file and untracked directory remain separate rows; deletion line counts do not
  attempt to read the replacement directory. Failed or cancelled
  refreshes retain the previous displayed snapshot and retry after five seconds.
  The status warning logs the full error chain, the checkout's private Git
  directory, whether Tix requested a full refresh, and how long the attempt ran.
  Hidden changes panes, loading history, and the ref-tree overview keep servicing
  notifications without scheduling redraws for status they cannot display.
  Returning to the combined view refreshes accumulated invalidations.
  `Shift-R` clears retry delays for the visible worktree status immediately.
- Worktree updates retain the history selection and restore changed-path
  selection by raw path and relative viewport position. They never select the
  newest commit merely because status changed.
- Native event queues and service batches are bounded by count and bytes. Queue
  overflow and backend coverage loss request a complete refresh. The first recoverable
  loss on each stream is handled immediately; further losses within five seconds
  share one refresh at the end of that interval. Otherwise, worktree events are
  published on the next service call; metadata transactions wait for 100 ms of
  quiet, capped at 250 ms from their first event. Monitoring failures retry after
  five seconds while still needed. Updates follow native notifications and reported
  coverage loss. Initial registration and runtime monitoring failures remain
  visible in the worktree changes pane through successful status reloads and
  navigation. Warnings remain visible during retry backoff and while root and
  child subscriptions await verification. They clear when coverage is verified
  or monitoring is inactive. Degraded coverage prevents travel shortcuts from
  treating the worktree as clean. When information appears stale,
  `Shift-R` rebuilds native subscriptions and refreshes all enabled cache domains,
  including the revision view and visible worktree status.
- Configuration dependencies within those roots, including active includes and
  missing permitted files, repository-local ignore rules, and local attribute
  sources are observed. Their changes refresh both the subscriptions and
  dependent views. Creating a missing parent directory causes subscriptions to
  follow it down to the intended file, staying within those roots. External
  configuration and global ignore or attribute files add no subscriptions;
  reopening repositories reads current configuration naturally.
- Refresh status remains hidden for 500 ms so quick background work does not
  flicker the footer.
  Background progress fills its completed share using reverse video with the
  terminal's default foreground and background.
- A filesystem history refresh is presented immediately as one complete frame,
  without animating or retaining intermediate history layouts.
- While the terminal is unfocused, filesystem-attributed redraws replace footer
  separators with persistent yellow discs. Focus restores normal separators.
- Subprocess errors with program, exit-status, or captured-output metadata keep
  operation context in their prose without repeating those details. Editor
  commands retain their full configured command when it differs from the
  metadata's program (for example, when a shell launches an editor with arguments).
- Spawned workers inherit the active tracing subscriber and parent span so their
  diagnostics remain connected to the operation that started them.
- Filesystem responses receive correlated IDs in daily tracing logs, including
  semantic triggers from repository invalidations, event and rescan counts,
  phases, presentation count, elapsed time,
  and outcome. Logs use the platform application-log directory, retain seven
  days, and are best-effort. Failure to create or open the log is silently
  ignored and never prevents either command-line or interactive operation.
- After every event-loop wait, tix assumes that the original worktree and process
  working directory may have disappeared. Before processing filesystem events or
  redrawing, it resolves the CWD and checks that the worktree is still available.
  The Unix UI watches the actual CWD non-recursively, including when it is an
  ignored directory, the changes pane is closed, or the worktrunk picker is open.
  Failed registration schedules a retry and another recovery check.
  On removal, tix lexically normalizes and enters the common repository, reopens it
  as bare, drops worktree state, keeps tree/history views live, and reports recovery
  in the attention notice. Missing administrative `HEAD`, `commondir`, or `gitdir`
  files count as removal even while the checkout and administration directories
  still exist. Recovery replaces monitoring using the freshly opened common
  repository with worktree coverage disabled, even if coverage was already disabled.
  It preserves the other options and drops the removed repository's monitor before
  constructing the replacement, with the same empty-slot semantics on failure.
  View loads interrupted between boundary checks retry after recovery; late
  history-worker failures return their graph for a refresh from the common repository.
  A worktree that disappears during picker activation is marked unavailable instead of
  closing the application. Errors unrelated to removal,
  including failures from the surviving common repository, still propagate after
  terminal state is restored.

## Resource and responsiveness invariants

- No `gix::Repository`, commit-graph, object platform, notes platform, or other
  repository-owning value may remain in idle application/event-loop state,
  except line-diff worker repositories during their bounded ten-second reuse
  window.
- Hidden-revision startup validation returns only detached revision and warning
  data; its temporary repository is dropped before terminal initialization and
  the event loop.
- View population opens a fresh non-isolated repository so mailmap, notes, diff
  drivers, pagers, signing, and other Git configuration are current. It starts
  without an object cache; bounded diff operations may enable one temporarily and
  disable it again before any navigation reuse. Detached display data is retained.
- One fill repository may be shared by commit, tree, worktree, and metadata loads
  during continuous key-repeat or mouse navigation. It is dropped after the
  75 ms idle boundary.
- Patch-enrichment population reads only commit metadata and notes for visible
  rows. Patch identities are calculated during explicit mutation, never during
  display population or by an idle worker.
- Terminal growth loads metadata for every newly visible history row before that
  frame is painted; unloaded placeholder dates or titles are never shown.
- Traversal and incremental refresh workers may use a bounded object cache and
  must drop their repository when finished. Lane and verification workers exist
  only for active work. Line-diff workers may remain for ten seconds after their
  latest batch, then are joined together and release their shared repository
  resources.
- Worktrunk graph population is serialized, prioritizes the latest selection,
  and may retain useful detached data from obsolete results, but an obsolete
  result must never replace the selected preview or delay further list input.
- Change IDs are scanned only while configured hidden tips are actively excluded.
  Unrestricted and explicitly expanded views perform no scan. A refresh keeps
  the current projection's IDs until it has synchronously scanned the replacement,
  then publishes rows, IDs, duplicate markers, and gutter width together.
- Redraw is reactive and capped at approximately 60 frames per second while
  streaming. Mouse events are drained and coalesced in bounded batches so input
  storms cannot starve the main loop.
- On Unix the interactive UI waits for terminal input, resize or shutdown
  signals, filesystem readiness, or a scheduled application deadline. A terminal
  read-close notification ends the wait with an input error before decoding. Active
  background work can schedule a timed wait. A settled UI has no periodic main
  loop wake to service filesystem notifications. Native watcher identity checks
  can still run while the UI sleeps.
- An open menu retains one terminal-sized background buffer of detached display
  cells. Full redraws replace it, resizing invalidates it, and closing the menu
  releases it. Menu redraws still pass through the event-loop lifecycle boundary
  and do not postpone background redraws or repository idle deadlines.
- Main status remains readable regardless of pane focus. Errors are surfaced in
  the nearest relevant status line; diagnostics never replace user-visible
  errors.
- Global command and recovery feedback uses one transient notice channel in the
  history and ref-tree views. It reserves a wrapped, content-height block above
  worktree changes until the next recognized user action, inset by two columns
  within that pane when visible and otherwise within the main view. It never
  covers the main or pane-local status lines. Green indicates success, yellow
  indicates attention, no-op, recovery, partial success, or an armed prompt, and
  red indicates failure. While undo or redo feedback retains its queue position,
  the notice becomes a two-tone progress bar: the applied share is bright on the
  left and the redo share is dim on the right. A fully applied queue is entirely
  bright, while its start and an empty queue are entirely dim; attention and
  failure notices retain the same progress in their respective hues. Delete,
  review selection and recovery, suspended
  conflicts, and paused rebases retain their notice until resolved; pane-specific
  errors remain in their pane status line.
- Closing the new-commit editor without changing its prepared buffer leaves the
  repository untouched and reports `no commit created: no input was provided`.

## Regression coverage

- Unit tests cover navigation, projections, pane layout, status summaries,
  selection restoration, watcher classification, cached graph walks, diff
  preparation, signatures, rewording, and terminal rendering.
- Behavior changes to this specification require corresponding tests and an
  update to this document in the same semantic patch.
