#!/usr/bin/env bash
set -eu -o pipefail

git init -q

# Use nearly identical blobs at the same path in two commits. Excluding the parent lets Git
# encode the new blob as a delta against the parent's blob without including that base.
commit_with_blob() {
  local tree
  tree=$(printf '100644 blob %s\tfile\n' "$1" | git mktree)
  shift
  git commit-tree "$tree" "$@"
}
printf 'common line %04d\n' {1..128} >base
base_blob=$(git hash-object -w base)
resolved_blob=$({ cat base; printf 'appended line\n'; } | git hash-object -w --stdin)
base_commit=$(commit_with_blob "$base_blob" -m base)
tip_commit=$(commit_with_blob "$resolved_blob" -p "$base_commit" -m tip)

printf '%s\n' "$tip_commit" "^$base_commit" | git pack-objects --stdout --revs --thin >thin.pack

# Keep Git's verified index as the baseline, along with the thin pack and external base.
git index-pack --stdin --fix-thin completed.pack <thin.pack
git verify-pack completed.idx
rm -rf .git completed.pack
