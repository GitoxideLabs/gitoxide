#!/usr/bin/env bash
set -eu -o pipefail

# The tracked file keeps its CRLF worktree form. A stale mtime forces Git to compare its normalized contents.
git init -q
git config core.autocrlf input
git config core.safecrlf false
printf 'unchanged\r\n' >tracked
printf '%s\n' 'first shared line' 'second shared line' 'third shared line' 'previous line' >source
git add tracked source
git commit -qm initial

git config core.safecrlf true
touch -m -t 202001010000 tracked
git --no-optional-locks status --porcelain -- tracked >.git/clean-status.baseline

# Git needs intent-to-add for worktree rename detection. Keep the destination untracked in the fixture index.
rm source
printf '%s\r\n' 'first shared line' 'second shared line' 'third shared line' 'current line' >renamed
cp .git/index .git/rename-baseline-index
GIT_INDEX_FILE=.git/rename-baseline-index git -c core.safecrlf=false add --intent-to-add -- renamed
GIT_INDEX_FILE=.git/rename-baseline-index git diff --name-status --find-renames -- source renamed >.git/rename.baseline
