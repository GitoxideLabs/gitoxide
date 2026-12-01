#!/usr/bin/env bash
set -eu -o pipefail

# Reproduce the packed-refs layout that migration from reftable can write:
# a `fully-peeled` header and an annotated tag with no `^` line.
# The copies use a `peeled` header and no header, respectively.

git init -q fully-peeled
(cd fully-peeled
  git checkout -q -b main
  git commit -q --allow-empty -m c1
  git tag -m "annotated" annotated
  git pack-refs --all --prune
  head -n 1 .git/packed-refs | grep -q ' fully-peeled '
  sed '/^\^/d' .git/packed-refs > packed-refs
  mv packed-refs .git/packed-refs
)

cp -R fully-peeled peeled
{ echo '# pack-refs with: peeled sorted '; tail -n +2 fully-peeled/.git/packed-refs; } > peeled/.git/packed-refs

cp -R fully-peeled no-header
tail -n +2 fully-peeled/.git/packed-refs > no-header/.git/packed-refs
