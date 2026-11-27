#!/usr/bin/env bash
set -eu -o pipefail

# A history with merges of two, three and four parents, and a commit-graph that is a chain of two files.
# Parents of octopus merges are in the commit-graph's list of extra edges, and commits in the second file
# have parents in the first. `tip` is created after writing the commit-graph, so walks start in the
# object database and continue in the commit-graph.
# `a` and `b` are of equal priority for any walk, so they are seen in the order of the parents of the merge
# that is visited first.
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

# Each sample has the same format as in `make_merge_base_repos.sh`: names, resolved IDs,
# ahead/behind counts (pairs only), then merge bases.
function baseline() {
  echo "$@"
  echo $(git rev-parse "$@")
  if [ "$#" -eq 2 ]; then
    git rev-list --left-right --count "$1...$2"
  else
    echo
  fi
  git merge-base --all "$@" || :
  echo
}

commit root
commit a root
time=$((time - 60))
commit b root
commit c root
commit d root
commit two-parents a b
commit four-parents a b c d
commit two-parents-reversed b a
git commit-graph write --no-progress --split=no-merge --reachable

commit e four-parents
commit three-parents e two-parents c
git commit-graph write --no-progress --split=no-merge --reachable

commit tip three-parents

{
  commits=$(git tag)
  for first in $commits; do
    for other in $commits; do
      baseline "$first" "$other"
    done
  done
  baseline tip two-parents d
  baseline two-parents c d e
  baseline a b c d
} >all.baseline

# The test makes it impossible to find commits by their id in the first file of this copy of the commit-graph,
# so their positions are the only way to get to them.
cp -R .git/objects/info info-without-lookup
