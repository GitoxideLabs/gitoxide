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

# The second link is relative to object_source's objects directory, not the primary one.
# Each detour fits on its own, but carrying both forward exceeds macOS's 1024-byte PATH_MAX.
detour=$(printf 'pack/../%.0s' {1..64})
printf '%s../../object_source/.git/objects\n' "$detour" > .git/objects/info/alternates
printf '%s../../nested_source/objects\n' "$detour" > object_source/.git/objects/info/alternates

printf 'only in the nested alternate\n' |
  git --git-dir=object_source/nested_source hash-object -w --stdin > nested-blob-id
git cat-file blob "$(cat nested-blob-id)" > nested-blob.git
