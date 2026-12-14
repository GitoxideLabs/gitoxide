#!/usr/bin/env bash
set -eu -o pipefail

git init -q worktree
(cd worktree
  git init -q module
  git -C module commit -q --allow-empty -m initial
  printf 'tracked\n' >file
  git -c advice.addEmbeddedRepo=false add file module
  git commit -qm 'Track a regular file and an embedded repository'

  # A junction to a plain directory replaces the file. A junction to the
  # moved embedded repository preserves the gitlink's checkout and exposes its new HEAD.
  mkdir ../directory-target
  rm file
  mv module ../module-target
  cmd //d //c 'mklink /j file ..\directory-target'
  cmd //d //c 'mklink /j module ..\module-target'
  git -C ../module-target commit -q --allow-empty -m changed

  git status --porcelain=v1 --untracked-files=no --ignore-submodules=none >.git/status.baseline
)
