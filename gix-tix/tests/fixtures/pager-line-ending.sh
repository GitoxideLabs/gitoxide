#!/usr/bin/env bash
set -eu -o pipefail

# Keep CRLF in the index so the worktree change is only the removed carriage return.
git init -q
git config core.autocrlf false
printf 'b\r\n' > file
git add file
git commit -qm before
printf 'b\n' > file
