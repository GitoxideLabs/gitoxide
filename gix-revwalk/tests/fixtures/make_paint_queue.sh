#!/usr/bin/env bash
set -eu -o pipefail

# Two roots have equal topological levels, but corrected dates put the newer one first.
git init -q
GIT_COMMITTER_DATE="@1000000000 +0000" git commit -q --allow-empty -m older
git checkout -q --orphan newer
GIT_COMMITTER_DATE="@1000000001 +0000" git commit -q --allow-empty -m newer
git -c commitGraph.generationVersion=2 commit-graph write --reachable
