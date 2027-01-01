#!/usr/bin/env bash
set -eu -o pipefail

# An empty worktree file can have a nonempty blob after a clean filter.
# Status must check the content even when its zero-size stat matches the index.
git init -q
git config filter.nonempty.clean 'cat >/dev/null && printf content'
echo 'empty filter=nonempty' >.gitattributes
: >empty
touch -t 202001010000 .gitattributes empty
git add .
git commit -qm initial
