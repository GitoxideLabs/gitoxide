#!/usr/bin/env bash
set -eu -o pipefail

# Model an incremental checkout: the selected attribute file in restored/ differs
# from its index version, and the one in removed/ is absent from the target index.
# The unselected file also differs so it can distinguish worktree- from index-first lookup.
git init -q
mkdir restored removed unselected
for dir in restored unselected; do
  printf '* source=index\n' > "$dir/.gitattributes"
done
git add -- restored/.gitattributes unselected/.gitattributes
for dir in restored removed unselected; do
  printf '* source=worktree\n' > "$dir/.gitattributes"
done
