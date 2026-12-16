#!/usr/bin/env bash
set -eu -o pipefail

# The worktree spelling only matches the index after running the clean filter.
git init -q
echo '*.filtered filter=demo' >.gitattributes
git config filter.demo.clean 'sed -e s/smudged/cleaned/ -e s/^extra-//'
echo cleaned >tracked.filtered
echo cleaned >resized.filtered
echo before >sibling
echo unchanged >refresh
git add .
git commit -qm baseline
echo smudged >tracked.filtered
echo extra-smudged >resized.filtered
echo smudged >candidate.filtered
echo after >sibling
touch -t 200001010000 tracked.filtered resized.filtered refresh

git --no-optional-locks status --porcelain -uall >.git/status-with-filter
git --no-optional-locks -c filter.demo.clean= status --porcelain -uall >.git/status-without-filter
