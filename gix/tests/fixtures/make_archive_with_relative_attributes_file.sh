#!/usr/bin/env bash
set -eu -o pipefail

git init -q repo
git -C repo config core.attributesFile attributes
mkdir repo/sub
touch repo/sub/{ignored-by-invocation,ignored-by-worktree}
git -C repo add sub
git -C repo commit -qm initial

# The relative path selects a different file depending on where Git sets up archive.
printf 'ignored-by-invocation export-ignore\n' >attributes
printf 'ignored-by-worktree export-ignore\n' >repo/attributes
git --git-dir=repo/.git --work-tree=repo archive HEAD | tar -tf - >outside.baseline

# Git archives just the subtree when invoked from sub/. Restore the path prefix for comparison.
(cd repo/sub && git archive --prefix=sub/ HEAD | tar -tf -) >inside.baseline
