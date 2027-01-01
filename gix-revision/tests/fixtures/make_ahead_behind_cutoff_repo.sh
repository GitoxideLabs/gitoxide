#!/usr/bin/env bash
set -eu -o pipefail

git init -q
tree_id=$(git mktree </dev/null)

commit_at() {
  local seconds=$((1700000000 + $1))
  shift
  GIT_AUTHOR_DATE="@$seconds +0000" GIT_COMMITTER_DATE="@$seconds +0000" \
    git commit-tree "$tree_id" -m "$seconds" "$@"
}

# Each tip adds exactly one commit to its base. A second parent, if present,
# is already reachable from the base but its future date makes it sort first.
record() {
  local scenario=$1 base=$2 tip
  shift 2
  tip=$(commit_at 300 -p "$base" "$@")
  git tag "$scenario-base" "$base"
  git tag "$scenario-tip" "$tip"
  GIT_TEST_COMMIT_GRAPH=0 git -c core.commitGraph=false rev-list --left-right --count "$tip...$base" >"$scenario.count"
  # gix-traverse hides the base directly, without first computing merge bases.
  GIT_TEST_COMMIT_GRAPH=0 git -c core.commitGraph=false rev-list "$tip" "^$base" >"$scenario.baseline"
}

# Keep a long shared tail to check that neither walk needs to load it all.
for scenario in ordered skewed; do
  root_date=0
  if [[ $scenario == skewed ]]; then root_date=900; fi
  root=$(commit_at "$root_date")
  parent=$(commit_at 100 -p "$root")
  git tag "$scenario-old" "$parent"
  for ((i=101; i<=111; i++)); do
    parent=$(commit_at "$i" -p "$parent")
  done
  if [[ $scenario == ordered ]]; then
    record ordered "$(commit_at 200 -p "$parent")"
  else
    record skewed "$(commit_at 200 -p "$parent")" -p "$root"
  fi
done

# Six edges from base to root: the fifth shared pop loads a commit whose
# parent is the already-seen root. At seven edges Git misses that connection,
# unless the base itself sorts before the tip and doesn't spend a lookahead step.
root=$(commit_at 900)
parent=$root
for ((i=100; i<=104; i++)); do
  parent=$(commit_at "$i" -p "$parent")
done
record six "$(commit_at 200 -p "$parent")" -p "$root"
parent=$(commit_at 105 -p "$parent")
record seven "$(commit_at 200 -p "$parent")" -p "$root"
record backdated "$(commit_at 500 -p "$parent")" -p "$root"

# Only the fourth of five equally dated parents leads to the root. After the
# base, Git visits just four parents, in insertion order, before stopping.
parents=()
for i in 1 2 3; do
  parents+=(-p "$(commit_at 100 -m "parent $i")")
done
fourth=$(commit_at 100 -p "$(commit_at 50 -p "$root")")
fifth=$(commit_at 100 -m 'parent 5')
record tied "$(commit_at 200 "${parents[@]}" -p "$fourth" -p "$fifth")" -p "$root"

# The backdated tip exposes the root only after the base's six parents were
# queued. The sixth parent is never popped but its edge to the root matters.
parents+=(-p "$(commit_at 100 -m 'parent 4')" -p "$fifth" -p "$(commit_at 100 -p "$root")")
record late "$(commit_at 500 "${parents[@]}")" -p "$root"

# Use topological levels: older Git versions can preload the root's entire
# ancestry path during merge-base discovery with corrected commit dates.
# Git's revision walk still applies its date cutoff with a commit-graph.
git -c core.commitGraph=true -c commitGraph.generationVersion=1 commit-graph write --reachable
git -c core.commitGraph=true rev-list --left-right --count seven-tip...seven-base >seven.graph.count
git -c core.commitGraph=true rev-list seven-tip ^seven-base >seven.graph.baseline
