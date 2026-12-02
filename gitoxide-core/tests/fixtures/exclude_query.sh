#!/usr/bin/env bash
set -eu -o pipefail

# A minimal repository for comparing `gix exclude query` output and match status with
# `git check-ignore -v`: one ignored path, one not-ignored untracked path, one tracked
# path that matches a pattern, and one ignored plus one not-ignored path below a
# non-ASCII directory. The command only reads, so the fixture stays read-only.
git init -q repo
cd repo
printf 'ignored.txt\ntracked.txt\n*.log\n' >.gitignore
printf 'content' >ignored.txt
printf 'content' >untracked.txt
printf 'content' >tracked.txt
# Matches a pattern, so only a forced add brings it into the index.
git add -f tracked.txt
mkdir 'ünïcode-dir'
printf 'content' >'ünïcode-dir/ünï file name.txt'
printf 'content' >'ünïcode-dir/debug.log'
