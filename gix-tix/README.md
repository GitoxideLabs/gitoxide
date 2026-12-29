This is a `tig` inspired completely generated program to do what I used `tig` for, namely:

- show project histories, but allow to trim them to hide given branches
- copy selected hashes
- but be faster and less memory hungry than `tig` when looking at big repositories.

The commits that created it are clearly identified as authored by GPT, without myself as co-author.
After all, I intentionally didn't look at the code.

And from what I can tell, it does what I want it to, and seems to be worth maintaining.

## Keyboard shortcuts

Press `?` for keyboard help or `p` for the searchable command menu. The `v`, `a`,
and `n` groups contain display controls, actions, and enrichment commands.
Press `z` for viewport positioning: `zz` centers the selected row, `zt` puts it
at the top, and `zb` puts it at the bottom. These commands work in history,
the ref-tree, and focused changes panes without moving the selection. Placement
stops at the content boundaries. They also appear under `?` and in `p`'s
searchable command menu (use `z ` to show just viewport commands).
These shortcuts also work directly, without a prefix:

| Key | Action |
| --- | --- |
| `C` (`Shift+C`) | Hide visible changes panes or show Tree + Worktree together. `? e` still cycles both panes, Tree only, and hidden. |
| `H` (`Shift+H`) | Show or hide explicit or inferred integration-branch history from history or a changes pane. |
| `P` (`Shift+P`) | Push the active branch from history or Worktree. In Tree, cycle the comparison parent; `a P` pushes from there. |

In history and the ref-tree, hold **Alt** (**Option** on macOS) and hover a graph
line to preview its route. Alt/Option-click the line to select its nearest commit.
Both gestures are listed in `?` help. Shift independently previews routes from
the selected row.

History starts with author dates and their UTC offsets in lighter blue.
Press `v d` to cycle through author dates with offsets, author dates alone,
committer dates with offsets, committer dates alone, and hidden dates.
Offsets appear as `+2`, `-8`, or `+5.75`. Historical offsets that need more
precision display minutes and, when present, seconds.

Set a shorter author label by adding a `tix.authorAlias` entry.

```sh
git config --add tix.authorAlias 'codex@openai.com=[C]'
git config --add tix.authorAlias 'Codex=[C]'
```

The label replaces the entire displayed name, including any brackets. An
empty label omits the name. Tix matches the recorded email before mailmap,
or the name when a trailer has no email, as in `Assisted-by: Codex`.
Matching ignores ASCII case. The last matching entry wins. Full-email mode
shows the full identity for human authors.

## Undo and redo

`tix op` (or `tix op log`) shows this worktree's operation history, newest first,
with `@` marking the current position. `tix op undo` and `tix op redo` move one
operation at a time without confirmation. `tix op clear` discards this
worktree's history without reversing its operations. These commands also work
under `gix tix`.

## Reviewing from the command line

`tix review start --base BASE [TIP]` opens the cumulative changes from `BASE`
to `TIP` in the worktree. `TIP` defaults to `HEAD`. Inspect the changes, then
stage them with any corrections and use `tix amend --index` to save the review.
With a clean index and worktree, `tix review finish` integrates the review and
returns to the saved checkout. Both commands print the full Git commit ID and
Tix change ID of the review commit on one line.

Use `tix delete REV` to remove a commit by Git revision or Tix change ID.
To discard temporary commits after finishing a review, delete them newest
first. To cancel directly from a review commit with no descendants, delete
that commit to return to the saved checkout.

## Distributing corrections with fixorb

Select a commit in history and press `a f` or choose **fixorb** from the
command menu. In the shell, run `tix fixorb [REV]` with a Git revision or Tix
change ID. The default is `HEAD`.

Tix follows each text hunk back to the closest commit that changed overlapping
lines in the same path. An insertion can match either neighboring line.
The search starts at the selected commit’s parent and stops before the stack
base, including a visible fork, merge, root or hidden boundary. Pending
replays and review commits also stop the search.

Each match goes into one `fixup! <subject>` commit immediately above its
target. Tix replays the intervening commits and keeps only unmatched changes
in the selected commit, including new files, binary changes and mode changes.
If nothing remains, Tix removes that commit. If nothing matches, history stays
as it was. Use `tix op undo` to reverse the entire operation.

## Saving unfinished work

If you have staged changes, `tix stash` saves only those changes. With a clean
index, it saves unstaged changes and untracked files.
The stash follows the current change ID through Tix rewording and rebasing. External
rewrites must preserve an existing `change-id` header to keep this association.
Traveling back restores it when that change has one visible version in the default
Tix view; otherwise, choose the stash explicitly. `tix stash list` shows saved state
even when its associated change is no longer in that view. To recover one explicitly,
use `tix stash restore STASH` with the full reference or a unique stash-object
hash from that list. Restoration consumes the selected stash only after success;
failed restoration retains it, including files Git could not apply.

For longer-lived work, prefer a visible unfinished commit: stage the intended
files and run `tix new --index --todo -m 'Describe the unfinished work'`. Its
place in history and outstanding work remain visible while you edit other commits.

## GitHub pull requests

In the ref-tree (`t`), press `v Shift-P` (**PRs**) to show open GitHub PRs,
including drafts. Install `gh` and authenticate with `gh auth login` first.
PRs load in the background; `v r` refreshes them. The View popout names the
GitHub repository and indicates loading or stale data. This feature also works
in builds without an HTTP transport.

Press Enter on a PR to prepare its local branch with fork tracking and create
a normal Tix pin. Pinning leaves your checkout and files alone. Branch-name
collisions use the head owner's name or `pr-<number>`; existing local work is
preserved. Writable fork branches can be pushed through Tix, including when
the local branch name differs. Read-only and deleted forks remain reviewable.
Branches prepared by `gh pr checkout` with a fork URL also support Tix's
confirmed force-with-lease retry.

Titles and PR identity are cached in
`<common-git-dir>/tix/github/<owner>/<repo>/pulls.json`, shared by all worktrees.
Closing a PR or disabling the overlay keeps prepared local branches and pins.

## GitHub CI

To refresh GitHub Actions tree notes for this worktree, run `tix forge sync`,
select **Forge sync** from the command palette (`p`), or press `a g` in the
Actions menu.
The interactive history view refreshes in the background every two minutes
while the terminal has focus. An in-flight refresh can finish in the background.
Authenticated sessions also refresh when the terminal regains focus and the CI
result is at least 30 seconds old. Set `git config tix.forge.focusFreshness 60`
to keep it fresh for a minute on focus changes. Set
`git config tix.forge.syncInterval 180` to poll every three minutes, or use `0`
for manual sync only. History and the ref-tree show progress during a sync.
The gutter shows ⏳ for active CI, 🟢 for success, 🔴 for failure, and ⚪ for
incomplete runs. Press `v f` to toggle CI status in the history view.
⛔ means GitHub reports merge conflicts that block ordinary `pull_request`
workflows. Resolve the conflicts to let those workflows run. This marker
applies only to the exact PR head and takes precedence over older tree results.
Other triggers, including `push` and `pull_request_target`, can still run.

Sync checks the active branch's remote-tracking tip, falling back to `HEAD`.
It looks for one matching open PR in the upstream repository or, without an
upstream, the fetch repository. It checks up to 100 recently updated PRs,
filtering by the tracked branch when possible. Missing runs, ambiguous matches
and unknown mergeability alone never indicate conflicts.

`tix show` reads the worktree's notes. Commits with the same tree share CI status.
Sync checks the latest 100 runs per repository. If a cached pending workflow
at `HEAD` or the active branch's remote-tracking tip is missing from that
page, Tix also requests runs for that commit.
When the worktree has a GitHub upstream, PR runs from that repository take
precedence over the fork's CI for the same tree. The selected row names that
repository in its CI status.
Interactive Tix also publishes `remote-branch-ci-status` via OSC 1337 for
terminal integrations. It reports `pending`, `failure`, `conflict`, or `success` for the
active branch's remote-tracking tip while that commit is in the history view.
Tix unsets the variable when CI is hidden, the commit leaves the view, or its
status is unavailable.

On macOS, put the token in a generic password item in your login Keychain and
configure its service and account in your user Git config. This example selects
a GitButler OAuth entry for `YOUR_LOGIN`.

```sh
git config --global tix.forge.githubKeychainService com.gitbutler.app-github_oauth_YOUR_LOGIN
git config --global tix.forge.githubKeychainAccount GitButler
tix forge sync
```

Keychain may ask you to allow Tix to read the item. A running Tix session keeps
the authorization header in memory and uses it for background syncs. Restart
Tix after changing the item or its selector. With no selector, sync uses public
access.

## Marking reviewed patches

Press `n r` to mark the selected patch **refackiewed** (refactored and reviewed)
with `✨`, or to clear the mark. The command menu also finds `refackiewed`.
From the shell, use `tix enrich patch refackiewed [REVSPEC]` and add `--clear`
to remove the mark; the target defaults to `HEAD`.

The mark belongs to that version of a Tix change's patch. It survives rewording
and rebasing when the patch's edits stay the same, even when ancestor changes
move lines or alter unrelated files. Changing the patch hides its old mark;
returning to the approved version restores it. The existing `✔️` checks-pass
mark still belongs to one exact tree.

Use `tix enrich tree checks-pass` to toggle a tree's check result. Supplying a
message sets or replaces it, for example `tix enrich tree checks-pass "⚡ Fast QA passed in 42s"`.
The first emoji replaces `✔️` in the gutter. The message's title appears in green
after the selected commit's enrichment note, and its body appears in the commit
pane. Multiline messages work like commit messages, but arbitrary text is accepted.
Use `--revision REVSPEC` to target another commit, `--clear` to remove the whole
result, or an empty message (`""`) to set a plain check mark explicitly.

Tix stores the patch identity in a commit header and the mark in worktree-local
notes. Marking a commit without that header rewrites it and its descendants,
preserving staged changes and worktree files; previously final descendants stay
final. Lazy rebases hide the mark until replay refreshes the identity. Browsing
only reads existing metadata and never calculates patch hashes or backfills old
commits. See the [first principles](spec.md) for how review and checks follow
changes through rewrites.

## Worktrees

`tix worktrunk` (also `tix wt` or `tix worktree`) opens a worktree picker with the selected
worktree's interactive history below it. Install its `wt` shell wrapper by
evaluating `tix worktrunk shell-init bash` or `zsh`, piping the `fish` output to
`source`, or loading the generated `nushell`/`powershell` script from the
corresponding shell profile. The same command below `gix tix` generates a
wrapper which uses `gix tix` throughout.

`wt switch BRANCH` switches to an existing worktree or creates one for an
unchecked-out local branch. `wt switch --new-branch BRANCH` creates a missing
branch at the logical Tix HEAD, or reuses it if it exists. `--path PATH`
overrides the default sibling path.

`wt match` moves the current linked checkout to the default path for its
branch. To repurpose it, use `wt match feature/next`: this renames the
current branch to `feature/next` and moves the checkout beside `repo` as
`repo.feature-next`, keeping the index and local changes. It doesn't switch
to an existing branch or replace an occupied path. The wrapper follows the
move; without it, `tix worktree match` prints the resulting path.

Selecting a worktree in the picker also returns to the shell and changes its
directory. Open `tix -X` (or `tix --auto-hide`) there to immediately hide commits
reachable from the integration branches inferred by `tix show`. Combine it with
`-x REVISION` to hide additional history. The same options work with `gix tix`.
Plain `tix` starts with full history; explicit `-x` filters apply immediately.
Press `Shift+H` (View **hide unrelated history** / **show related history**) to
toggle the combined filter.

`wt switch --detach [COMMIT]` creates a detached worktree at the current HEAD
or a supplied commit. `--path PATH` chooses its directory; otherwise a sibling
directory uses the commit's short hash, adding a number if occupied. The source
worktree gains a symbolic pin following the new worktree's HEAD so its experiment
stays visible in the source's history, even without existing Tix pins.

`wt show` prints the fully populated worktree table without opening the picker.


It's also an experiment to see how long, or if at all, this is maintainable.
