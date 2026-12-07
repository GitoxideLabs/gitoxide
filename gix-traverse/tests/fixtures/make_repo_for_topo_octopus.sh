#!/usr/bin/env bash
set -eu -o pipefail

# Octopus merges inside and outside of a commit-graph that only covers the older half of the
# history, with commit times that don't follow the topology:
#
#   r0    <- a1, b1, c1, d1
#   octo3 = merge(a1, b1, c1)             the graph keeps b1 and c1 in its extra-edge list
#   m1    = merge(b1, d1)
#   e1    <- c1
#   ---- the commit-graph is written here, everything below is only in the object database ----
#   top_a <- octo3, top_b <- m1, top_c <- d1, top_d <- e1
#   octo4 = merge(top_a, top_b, top_c, top_d)
#   tip1  <- octo4
#   tip2  <- top_c                        newer than tip1
#   dup   = merge(tip1, tip1)             written by hand as `git commit-tree` drops duplicate parents
#
# Walks thus find parents by their position in the graph, by looking up their id in the graph,
# and by reading them from the object database.
#
# The `corrupt` variant adds two competing tips. Rust post-processing later redirects its first
# extra edge (the second parent of `octo3`) to a commit position that doesn't exist.
for name in partial corrupt; do
  git init -q "$name"
  (
    cd "$name"
    empty_tree_id=$(git hash-object -w -t tree --stdin </dev/null)
    commit_at() {
      local commit_name=${1:?} commit_time=${2:?}
      shift 2
      local commit_id
      commit_id=$(GIT_AUTHOR_DATE="$commit_time +0000" GIT_COMMITTER_DATE="$commit_time +0000" git commit-tree "$empty_tree_id" -m "$commit_name" "$@")
      git update-ref "refs/heads/$commit_name" "$commit_id"
    }
    commit_at r0 1700000000
    commit_at a1 1700000300 -p r0
    commit_at b1 1700000100 -p r0
    commit_at c1 1700000500 -p r0
    commit_at d1 1700000200 -p r0
    commit_at octo3 1700000600 -p a1 -p b1 -p c1
    commit_at m1 1700000450 -p b1 -p d1
    commit_at e1 1700000550 -p c1
    if test "$name" = corrupt; then
      # Walking left first discovers the bad side edge of octo3 while d1 on the right still has
      # a cached generation. Their common root must wait until d1 has been yielded as well.
      commit_at left 1700001500 -p octo3
      commit_at mid 1700001300 -p d1
      commit_at right 1700001400 -p mid
      git rev-list --topo-order left right >late-fallback.baseline
    fi
    git commit-graph write --no-progress --reachable

    commit_at top_a 1700000700 -p octo3
    commit_at top_b 1700000900 -p m1
    commit_at top_c 1700000750 -p d1
    commit_at top_d 1700000850 -p e1
    commit_at octo4 1700000950 -p top_a -p top_b -p top_c -p top_d
    commit_at tip1 1700001000 -p octo4
    commit_at tip2 1700001200 -p top_c
    tip1_commit_id=$(git rev-parse tip1)
    dup_commit_id=$(printf 'tree %s\nparent %s\nparent %s\nauthor a <a@example.com> %s\ncommitter c <c@example.com> %s\n\ndup\n' \
      "$empty_tree_id" "$tip1_commit_id" "$tip1_commit_id" '1700001300 +0000' '1700001300 +0000' | git hash-object -w -t commit --stdin)
    git update-ref refs/heads/dup "$dup_commit_id"

    git log --all --format='%H %s' >commit-names.baseline
    for order in topo-order date-order; do
      for parents in do-walk first-parent; do
        git rev-list "--$order" "--$parents" octo3 >"$order-$parents-octo3.baseline"
        git rev-list "--$order" "--$parents" tip1 >"$order-$parents-tip1.baseline"
        git rev-list "--$order" "--$parents" tip1 tip2 >"$order-$parents-tips.baseline"
        git rev-list "--$order" "--$parents" tip1 tip2 ^octo3 >"$order-$parents-hidden-octo3.baseline"
        git rev-list "--$order" "--$parents" tip1 top_b ^top_b >"$order-$parents-hidden-tip.baseline"
        git rev-list "--$order" "--$parents" dup >"$order-$parents-dup.baseline"
      done
    done
  )
done
