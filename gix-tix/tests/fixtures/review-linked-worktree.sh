#!/usr/bin/env bash
set -eu

# Both branches point to the reviewed tip. Only the linked worktree has an overlapping edit.
git init -q -b main repo
cd repo
printf 'base\n' >file
git add file
git commit -q -m base
printf 'tip\n' >file
git commit -qam tip
git worktree add -qb linked ../linked
printf 'linked edit\n' >../linked/file
