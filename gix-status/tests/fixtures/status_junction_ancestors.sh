#!/usr/bin/env bash
set -eu -o pipefail

git init -q worktree
(cd worktree
  git config core.autocrlf false
  mkdir tracked
  printf 'unchanged\n' >tracked/clean
  printf 'original\n' >tracked/modified
  git add tracked
  git commit -qm 'Track files below a directory before replacing it with a junction'

  # The target is a sibling of the worktree, so containment checks must reject
  # the junction even if it is traversable for read-only Git status.
  mv tracked ../target
  cmd //d //c 'mklink /j tracked ..\target'
  printf 'new contents\n' >../target/modified
  git status --porcelain=v1 --untracked-files=no >.git/status.baseline
  printf 'untracked contents\n' >../target/untracked
  git status --porcelain=v1 >.git/status-with-untracked.baseline
)
