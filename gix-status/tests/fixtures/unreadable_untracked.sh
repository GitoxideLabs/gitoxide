#!/usr/bin/env bash
set -eu -o pipefail

git init
>tracked
git add tracked && git commit -m "init"

>unreadable
chmod 000 unreadable
# Untracked files are only read if a tracked file was deleted, as they could be a rename of it.
rm tracked

git status