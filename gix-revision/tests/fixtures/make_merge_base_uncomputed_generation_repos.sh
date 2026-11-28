#!/usr/bin/env bash
set -eu -o pipefail

# One digit per layer: 0 simulates a legacy writer and 1 computes generations
# from its parents' stored values. Rust installs these levels and repairs the checksums.
layers=$1
git init -q -b main
tree_id=$(git mktree </dev/null)
mkdir levels
commit_at() {
  local name=$1 time=$2 generation=1 parent parent_id parent_generation commit_id
  shift 2
  local parents=()
  for parent in "$@"; do
    parent_id=$(<".git/refs/tags/$parent")
    parents+=(-p "$parent_id")
    parent_generation=$(<"levels/$parent_id")
    if (( parent_generation >= generation )); then generation=$((parent_generation + 1)); fi
  done
  commit_id=$(GIT_AUTHOR_DATE="$time +0000" GIT_COMMITTER_DATE="$time +0000" \
    git commit-tree "$tree_id" ${parents[@]+"${parents[@]}"} <<<"$name")
  git update-ref "refs/tags/$name" "$commit_id"
  echo "$((generation * computed))" >"levels/$commit_id"
}
write_layer() {
  git -c commitGraph.generationVersion=1 commit-graph write --reachable --split=no-merge
}

computed=${layers:0:1}
commit_at R 1700000400
commit_at A 1700000300 R
commit_at B 1700000250 A
commit_at M 1700000250 R A
commit_at C 1700000200 M
if [[ $layers != 000 ]]; then write_layer; fi
computed=${layers:1:1}
commit_at Z 1700000100 B
if [[ $layers != 000 ]]; then write_layer; fi
computed=${layers:2:1}
commit_at S 1700000150 Z
commit_at H2 1700000160 S
commit_at H3 1700000170 H2
commit_at Base 1700000180 S
commit_at Tip 1700000200 B S
commit_at X 1700000350 A H2
commit_at Y 1700000360 A H2
commit_at P 1700000350 A C
commit_at Q 1700000360 A C
write_layer
commit_at U 1700000370 H3 # deliberately outside the graph

# With an unseen zero layer, R:S exposes early side exhaustion and A:H3 the
# generation cutoff. X:Y has a redundant candidate A below H2; Tip:Base must
# propagate both colors from S to B. P:Q reaches A via M's second parent in
# the computed base layer, off the zero layer: keep its usual paint order.
pairs=(R:S A:H3 X:Y Tip:Base Z:H3 H3:Z U:Z Z:U)
if [[ ${layers:0:1} == 1 ]]; then pairs+=(P:Q); fi
for pair in "${pairs[@]}"; do
  left=${pair%:*} right=${pair#*:}
  echo "$left $right"
  echo "$(git rev-parse "$left") $(git rev-parse "$right")"
  git -c core.commitGraph=false rev-list --left-right --count "$left...$right"
  git -c core.commitGraph=false merge-base --all "$left" "$right"
  echo
done >pairs.baseline
