#!/usr/bin/env bash
set -eu -o pipefail

# A long mainline of old commits, with a short side branch of recent commits that forks off its root.
#
#   m0 - m1 - ... - m19 -+- m20
#     \                  +- merge1 (m19, s1)
#      \                 +- merge  (m19, s3) - top - uncached1 - uncached2
#      s0 - s1 - s2 - s3 +- A (m19, s3), B (s3, m19)
#            \         \
#             alt       future - past
#
# The topological generations of the side branch are low, so walks that are limited or ordered by them have to
# go far down the mainline once they see the side branch. Its corrected commit dates are high though, which
# keeps such walks at the top of the history.
# `m20` continues the old mainline without merging the side branch.
# `merge-m20` merges it with s3, making `m20` the only difference in ancestry between the two merges.
# `past` is older than all other commits, but its parent `future` raises its corrected commit date so much
# that the offset to its own date needs the overflow chunk of the commit-graph.
# The `uncached*` commits are created after writing the commit-graphs, so they are never part of them.
git init -q
empty_tree_id=$(git mktree </dev/null)

# Create a commit named `$2` at `$1` seconds after the mainline began, tag it, and use all other arguments as parents.
function commit () {
  local date="@$((1000000000 + $1)) +0000" name=$2 parents= commit_id
  shift 2
  for parent; do
    parents="$parents -p $parent"
  done
  commit_id=$(GIT_AUTHOR_DATE=$date GIT_COMMITTER_DATE=$date git commit-tree $parents -m "$name" "$empty_tree_id")
  # Older 32-bit Git formats the commit date even when creating a lightweight tag.
  git update-ref "refs/tags/$name" "$commit_id"
}

commit 0 m0
for i in {1..19}; do
  commit "$i" "m$i" "m$((i - 1))"
done
commit 1000 s0 m0
commit 1001 s1 s0
commit 1002 s2 s1
commit 1003 s3 s2
commit 1010 alt s1
commit 20 m20 m19
commit 1500 merge1 m19 s1
commit 2000 merge m19 s3
commit 2001 top merge
commit 2002 merge-m20 m20 s3
commit 2010 A m19 s3
commit 2011 B s3 m19
commit 3000000000 future s3
commit -500 past future

# Keep each kind of commit-graph in its own directory, to be used in place of `.git/objects/info`.
for graph in v1 v2 split-v2 mixed; do
  rm -rf .git/objects/info/commit-graph .git/objects/info/commit-graphs
  case $graph in
    v1) git -c commitGraph.generationVersion=1 commit-graph write --reachable ;;
    v2) git -c commitGraph.generationVersion=2 commit-graph write --reachable ;;
    split-v2|mixed)
      # The mainline is the base layer of the chain. The layer on top of it lacks corrected commit dates
      # in the mixed chain, which makes these unusable as a whole.
      git rev-parse m19 | git -c commitGraph.generationVersion=2 commit-graph write --stdin-commits --split=no-merge
      top_version=2
      if test "$graph" = mixed; then top_version=1; fi
      git -c commitGraph.generationVersion=$top_version commit-graph write --reachable --split=no-merge
      ;;
  esac
  cp -R .git/objects/info "$graph"
done
rm -rf .git/objects/info/commit-graph .git/objects/info/commit-graphs

commit 2020 uncached1 top
commit 2021 uncached2 uncached1

# Record names, resolved IDs, ahead/behind counts and merge bases of a pair of commits,
# in the format of `make_merge_base_repos.sh`.
function baseline () {
  echo "$@"
  echo $(git rev-parse "$@")
  git rev-list --left-right --count "$1...$2"
  git merge-base --all "$@" || :
  echo
}

commits="m0 m19 m20 s1 s3 alt merge1 merge merge-m20 top A B past uncached1 uncached2"
for first in $commits; do
  for second in $commits; do
    baseline "$first" "$second"
  done
done >pairs.baseline
