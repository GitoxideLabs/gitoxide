#!/usr/bin/env bash
set -eu -o pipefail

# Dot-dot normalization must skip the inner repository and discover the outer one.
# Both repositories are fixtures, not the potentially foreign-owned source checkout.
git init -q .
git init -q inner
mkdir -p inner/some/very/deeply/nested/subdir

# Git stops before probing the ceiling directory itself.
ceiling=$(git -C inner rev-parse --show-toplevel)
status=0
GIT_CEILING_DIRECTORIES="$ceiling" git -C inner/some rev-parse --show-toplevel >/dev/null 2>&1 || status=$?
echo "$status" >ceiling-at-inner.exit

# On case-insensitive volumes, Git sees the on-disk name Limit when starting in limit/sub.
# On case-sensitive volumes these are distinct directories and Git can reach inner.
mkdir -p inner/Limit/sub inner/limit/sub
status=0
GIT_CEILING_DIRECTORIES="$ceiling/Limit" git -C inner/limit/sub rev-parse --show-toplevel >/dev/null 2>&1 || status=$?
echo "$status" >ceiling-case.exit

# Both candidates are valid. Git checks the child first even inside a directory named .git.
git init -q --bare collision/.git
git init -q --bare collision/.git/.git
git -C collision/.git rev-parse --git-dir >collision/git-dir
