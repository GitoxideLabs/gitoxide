#!/usr/bin/env bash
set -eu

git init -q
# The untracked directory contains a file excluded from ordinary cleanup.
mkdir -p build/sub/cache
touch build/output build/sub/keep build/sub/cache/keep build/sub/cache/remove
cat > .gitignore <<'IGNORE'
/build/sub/keep
/build/sub/cache/
/hidden/
IGNORE
git add .gitignore
git init -q hidden
touch hidden/keep hidden/remove
git clean -nd -- build/ > .git/clean
git clean -ndx -- build/ > .git/clean-ignored
