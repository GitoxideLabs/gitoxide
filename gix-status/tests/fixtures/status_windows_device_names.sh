#!/usr/bin/env bash
set -eu -o pipefail

# Git Bash can create real files whose names Win32 can resolve to DOS devices.
# Keep an empty deletion to catch false matches against the empty NUL stream,
# and a regular rename to check that status still detects it.
git init -q
git config core.autocrlf false
printf 'content for the normal rename\n' >source
: >empty-source
git add source empty-source
git commit -qm baseline
mv source renamed
rm empty-source
mkdir nested
printf 'real worktree content\n' >./nul
printf 'real worktree content\n' >nested/NuL.txt
test -s ./nul
test -s nested/NuL.txt
git status --porcelain=v1 --untracked-files=all >.git/status.baseline
