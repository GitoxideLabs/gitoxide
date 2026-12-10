#!/usr/bin/env bash
set -eu

# Ignored files and a pruned .git file beside empty descendants exercise
# the same collapse decisions with and without cached directory listings.
# A tracked file prevents collapsing even when its directory has empty children.
git init
mkdir -p parent/empty with-pruned/empty nested/parent/empty only-empty/empty leaf/empty
printf '*.ignored\n' >.gitignore
touch parent/hidden.ignored with-pruned/hidden.ignored nested/parent/hidden.ignored
touch with-pruned/.git leaf/tracked leaf/untracked
git add .gitignore leaf/tracked
git commit -m initial
