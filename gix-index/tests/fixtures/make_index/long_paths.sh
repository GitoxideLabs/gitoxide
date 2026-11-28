#!/usr/bin/env bash
set -eu -o pipefail

# Feed names through the index, not the filesystem. Each length appears both
# with and without extended flags in V3; the shared prefixes compress in V4.
git init -q
blob=$(git hash-object -w --stdin </dev/null)
for len in {4094..4106} 20002; do
  printf -v suffix '%0*d' "$((len - 1))" 0
  printf '100644 %s\ta%s\n100644 %s\tb%s\n' "$blob" "$suffix" "$blob" "$suffix"
  printf 'b%s\n' "$suffix" >>skip-paths
done | git update-index --index-version=2 --index-info
cp .git/index v2-no-tree
git write-tree >/dev/null
cp .git/index v2
git update-index --index-version=4
cp .git/index v4-plain

git update-index --index-version=3 --skip-worktree --stdin <skip-paths
git write-tree >/dev/null
cp .git/index v3
git update-index --index-version=4
cp .git/index v4-extended
