#!/usr/bin/env bash
set -eu -o pipefail

# A clean filter must strip the worktree prefix before status can compare the
# tracked file or match the untracked candidate to its deleted source.
git init -q
echo '*.filtered filter=demo' >.gitattributes
echo stored >tracked.filtered
echo candidate >source
echo before >sibling
git add .
git commit -qm baseline

echo worktree:stored >tracked.filtered
echo worktree:candidate >candidate.filtered
rm source
echo after >sibling
