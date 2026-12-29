# Tix first principles

Tix lets users explore and reshape Git history in a terminal. The graph is the
workspace. A user should be able to find a change, understand it in context,
work on it, and get back to where they started, even in a repository the size
of the Linux kernel.

## How people work in Tix

**Find the work.** Start at the current checkout or choose other tips. Follow
parents and children through forks and merges, or step back to an overview of
branches. Hide shared history to see what a topic contributes. Keep the points
where it joins hidden history visible. Pin a tip to keep it in sight while
working elsewhere.

**Inspect without checking out.** Moving the selection answers “what happened
here?” The message, changed paths and diff follow the selected commit and its
comparison base. At a merge, the user can choose which parent to compare
against. The worktree pane answers “what have I changed locally?”
Keep the selection, the checkout and the source of each diff distinguishable.

**Act in context.** The keyboard is enough to navigate and edit. Users can
search for available actions and discover their shortcuts in place. Make the
target clear before acting. For example, a user can reword a selected ancestor
while staying at the tip, but amending from the index acts on the checkout.
Shell commands and the interactive view share the same model, so users can
move between Tix, their editor and Git.

**Revise and return.** Suppose the middle commit of a series needs a fix.
Travel to it, edit and test with ordinary tools, amend it, then travel back
to the branch tip. Tix keeps the later work reachable and replays it as needed.
Show which changes still await replay. If a conflict interrupts the trip,
explain where it stopped and how to proceed.

**Distribute corrections.** A commit can contain fixes for several earlier
patches. Keep each group of fixes reviewable directly above the patch it
corrects. Leave unmatched work in place and preserve the combined result.

**Review a series.** A reviewer can inspect the combined effect of a range
as local changes, make corrections, and finish the review to return to the
saved checkout. Back in history, they can tell which patches they reviewed
and which snapshots passed checks.

## What users can rely on

- **Git remains the source of truth.** Filtering and browsing leave the
  checkout and history alone. Preserve parent order, forks and merges unless
  the requested edit changes them. Reflect external changes and preserve the
  user's place when the selected change can still be identified.
- **Evidence follows what it describes.** A Git commit ID names one version.
  A Tix change ID can follow a logical change through rewrites. Review applies
  to a particular patch of that change. Checks and CI apply to an exact tree.
  Rewording alone invalidates neither. Never imply approval or success for
  content the evidence does not cover.
- **Protect work across interruptions.** Respect staged and unstaged work,
  untracked files and other worktrees. Refuse unsafe overwrites. Make
  destructive intent explicit and keep recovery material when restoration
  fails. Users can inspect, undo and redo recorded operations in their own
  worktree. Distinguish local edits from publishing to a remote.
  A terminal disconnect ends the session promptly, even without a signal.
  Tix releases its terminal handles even if restoration fails.
- **Stay usable at scale.** Show useful history early, prioritize what the
  user can see, and keep input responsive as more data arrives. Bound
  background work and release idle repository resources. A slow or unavailable
  external service must not prevent local inspection.

See the [README](README.md) for examples, in-app help for shortcuts and
`tix --help` for shell commands.
