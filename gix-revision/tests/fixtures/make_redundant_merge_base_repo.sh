#!/usr/bin/env bash
set -eu -o pipefail

git init
tree_id=$(git mktree </dev/null)
mode=$1
commit () {
  local name=$1 time=$2
  shift 2
  if [[ $mode == equal ]]; then time=0; fi
  local date="$((400403349 + time)) +0000"
  local commit_id
  commit_id=$(GIT_AUTHOR_DATE="$date" GIT_COMMITTER_DATE="$date" git commit-tree "$tree_id" -m "$name" "$@")
  git update-ref "refs/tags/$name" "$commit_id"
}

if [[ $mode == criss-cross ]]; then
  # G and H merge A and B in opposite parent order. The bases meet at SHARED,
  # so checking whether either base reaches the other can skip SIDE_ROOT.
  commit MAIN 0
  commit SIDE_ROOT 0
  commit SIDE 1 -p SIDE_ROOT
  commit SHARED 2 -p MAIN -p SIDE
  commit A 3 -p SHARED
  commit B 4 -p SHARED
  commit G 5 -p A -p B
  commit H 6 -p B -p A
  # Leave both candidates outside the corrected-date commit-graph.
  git rev-parse SHARED | git -c commitGraph.generationVersion=2 commit-graph write --stdin-commits
  git merge-base --all G H >merge-bases
  exit 0
fi

# G and H share B, but can reach E before either walk gets to B's ancestor D.
# The only path from B to E goes through D's second (or third) parent.
commit X 0
commit E 5
if [[ $mode == equal ]]; then
  commit Y 0
  commit D 4 -p X -p Y -p E
else
  commit D 4 -p X -p E
fi
commit F 6 -p E
commit C 3 -p D
commit B 2 -p C
commit A 1 -p B
commit G 7 -p B -p E
commit H 8 -p A -p F

git merge-base --all G H >merge-bases
test "$(cat merge-bases)" = "$(git rev-parse B)"
