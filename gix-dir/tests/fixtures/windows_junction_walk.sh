#!/usr/bin/env bash
set -eu -o pipefail

# The junction leads to a sibling of the worktree. The nested directory lets
# a pathspec select a traversal root that has the junction as an ancestor.
git init -q worktree
mkdir -p target/nested
printf contents >target/nested/file
(
  cd worktree
  cmd //d //c 'mklink /j junction ..\target'
  git --no-optional-locks status --porcelain=v1 --untracked-files=all >.git/status.baseline
)
