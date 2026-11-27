#!/usr/bin/env bash
set -eu -o pipefail

# A history with merges of two, three and four parents, and a commit-graph that is a chain of two files.
# This yields all kinds of parent positions in the commit-graph: positions stored with the commit and positions
# in the list of extra edges of octopus merges, both of which refer to the same or to the previous file.
# `tip` is created after writing the commit-graph, so it can only be read from the object database.
git init -q

tree_id=$(git mktree </dev/null)
time=1700000000
function commit() {
  local name=${1:?the first argument is the tag name of the commit, followed by its parents}
  shift
  local parents=
  for parent; do
    parents="$parents -p $parent"
  done
  time=$((time + 60))
  local commit_id
  commit_id=$(GIT_AUTHOR_DATE="$time +0000" GIT_COMMITTER_DATE="$time +0000" git commit-tree $parents -m "$name" "$tree_id")
  git tag "$name" "$commit_id"
}

commit root
commit a root
commit b root
commit c root
commit d root
commit two-parents a b
commit four-parents a b c d
git commit-graph write --no-progress --split=no-merge --reachable

commit e four-parents
commit three-parents e two-parents c
git commit-graph write --no-progress --split=no-merge --reachable

commit tip three-parents

# Git's view on each commit as reference: its id, committer time and parents.
git log --all --format='%H %ct %P' >commits.txt

# The test makes it impossible to find commits by their id in the first file of this copy of the commit-graph,
# so their positions are the only way to get to them.
cp -R .git/objects/info info-without-lookup
