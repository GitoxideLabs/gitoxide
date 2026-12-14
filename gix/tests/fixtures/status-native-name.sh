#!/usr/bin/env bash
set -eu -o pipefail

git init -q
echo baseline >tracked
git add tracked && git commit -qm baseline
echo longer >>tracked
mkdir dir
echo sibling >dir/sibling

# The Rust postprocessor creates dir/a<unpaired surrogate>.txt through the native API.
# Probe Git before and after creating a real file with the replacement spelling.
cat >.git/probe.sh <<'BASH'
set -eu -o pipefail
git -c core.fscache=false --no-optional-locks status --porcelain -z -uall >.git/status-z
export GIT_INDEX_FILE=.git/probe-index
cp .git/index "$GIT_INDEX_FILE"
status=0
git -c core.fscache=false add . 2>.git/add-error || status=$?
echo "$status" >.git/add-status
printf 'real replacement\n' >dir/a�.txt
git -c core.fscache=false add .
git show ':dir/a�.txt' >.git/staged-replacement
BASH
