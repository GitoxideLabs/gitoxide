#!/usr/bin/env bash
# Uneven IEOT blocks and variable-width paths require distinct entry and path ranges.
set -eu -o pipefail
git init -q
git config index.threads 7
blob=$(printf 'content\n' | git hash-object -w --stdin)
for i in {1..137}
do
  printf '100644 %s\tdirectory-%d/%0*d-file\n' "$blob" "$((i / 10))" "$((i % 19 + 1))" "$i"
done | git update-index --index-info
for version in 2 4
do
  git update-index --index-version="$version" --force-write-index
  cp .git/index "v$version"
done
# An extended entry flag forces the V3 format and changes one record's width.
git update-index --index-version=3 --skip-worktree directory-0/01-file
cp .git/index v3
