#!/usr/bin/env bash
set -eu -o pipefail

# Older Git truncates the corrected date of "future" (2^32) when calculating
# the date of "child". The edge crosses a split commit-graph layer boundary.
# With the resulting dates, "root" sorts ahead of "child" as well.
git init -q
commit() {
  GIT_AUTHOR_DATE="@$1 +0000" GIT_COMMITTER_DATE="@$1 +0000" git commit -qm "$2" --allow-empty
  # Older 32-bit Git formats the commit date even when creating a lightweight tag.
  git update-ref "refs/tags/$2" HEAD
}
commit 3100000000 root
commit 4294967296 future
git -c commitGraph.generationVersion=2 commit-graph write --reachable --split=no-merge
commit 3000000000 child
commit 3000000001 tip

# Record Git's answers from the objects before installing the affected graph.
git -c core.commitGraph=false merge-base --is-ancestor future child
printf '%s %s 0 ' "$(git rev-parse child)" "$(git rev-parse future)" >.git/history.baseline
git -c core.commitGraph=false rev-list --left-right --count child...future >>.git/history.baseline
git -c core.commitGraph=false rev-list --topo-order future tip >.git/topo.baseline

git -c commitGraph.generationVersion=2 commit-graph write --reachable --split=no-merge
