#!/usr/bin/env bash
set -eu -o pipefail

git init -q

git checkout -b main
touch this
git add this
git commit -q -m c1
echo hello >> this
git commit -q -am c2

(git init object_source && cd object_source
  git checkout -b main
  touch this
  git add this
  git commit -q -m alternate-c1
)

git init -q --bare object_source/nested_source
git init -q --bare object_source/unreachable_source

# The nested alternate is relative to object_source's objects directory.
# Each detour fits on its own, but carrying both forward exceeds macOS's 1024-byte PATH_MAX.
detour=$(printf 'pack/../%.0s' {1..64})
printf '%s../../object_source/.git/objects\n' "$detour" > .git/objects/info/alternates
# Git for Windows can resolve the first entry through native path normalization.
# Elsewhere, the missing component prevents traversal even though the normalized destination exists.
printf '%s\n' 'missing/../../../unreachable_source/objects' 'absent' \
  "${detour}../../nested_source/objects" > object_source/.git/objects/info/alternates

printf 'only in the nested alternate\n' |
  git --git-dir=object_source/nested_source hash-object -w --stdin > nested-blob-id
git cat-file blob "$(cat nested-blob-id)" > nested-blob.git

printf 'only in the broken alternate\n' |
  git --git-dir=object_source/unreachable_source hash-object -w --stdin > unreachable-blob-id
status=0
git cat-file -e "$(cat unreachable-blob-id)" 2>/dev/null || status=$?
printf '%s\n' "$status" > unreachable-blob.git-status
