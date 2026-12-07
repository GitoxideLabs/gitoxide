#!/usr/bin/env bash
set -eu -o pipefail

# A long mainline of old commits, with a short side branch of recent commits that forks off its root.
#
#   m0 - m1 - ... - m19 - merge - top - skewed - uncached
#     \                  /            /
#      s0 - s1 - s2 ----+- future - past
#        \
#         alt
#
# The topological generations of the side branch are low, so a walk limited by them has to go far down
# the mainline once it sees the side branch. Its corrected commit dates are high though, which keeps the
# walk at the top of the history.
# `past` is older than all other commits, but its parent `future` raises its corrected commit date so much
# that the offset to its own date needs the overflow chunk of the commit-graph.
# `uncached` is created after writing the commit-graphs, so it's never part of them.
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
commit 1010 alt s0
commit 2000 merge m19 s2
commit 2001 top merge
commit 3000000000 future s2
commit -500 past future
commit 2002 skewed top past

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

commit 2003 uncached skewed

git log --all --format='%H %s' >commit-names.baseline
# Simple's hidden paint can reach `future` from `past` without expanding the older mainline in v2 order.
git rev-list past ^future ^m19 >rev-list-past-without-future-m19.baseline
for order in topo-order date-order; do
  for parents in do-walk first-parent; do
    git rev-list "--$order" "--$parents" uncached >"$order-$parents-uncached.baseline"
    git rev-list "--$order" "--$parents" uncached alt >"$order-$parents-all.baseline"
    git rev-list "--$order" "--$parents" top ^m10 >"$order-$parents-top-without-m10.baseline"
    git rev-list "--$order" "--$parents" uncached ^s1 >"$order-$parents-uncached-without-s1.baseline"
    git rev-list "--$order" "--$parents" skewed alt ^merge >"$order-$parents-skewed-alt-without-merge.baseline"
  done
done
