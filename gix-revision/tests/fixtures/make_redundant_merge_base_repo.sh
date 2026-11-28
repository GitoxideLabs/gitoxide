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

test "$(git merge-base --all G H)" = "$(git rev-parse B)"
