#!/usr/bin/env bash
set -eu -o pipefail

git init -q
git checkout -q -b main
# Both sources of combined have a previous revision. For mixed, only the
# second source does, so the addition must not end traversal of its sibling.
printf 'old\nother\n' > left
printf 'other\nold\n' > right
printf 'different\nold\n' > existing
git add .
git commit -qm initial

# Lines 1 and 2 of the merge result will have consecutive source line numbers
# and the same commit, but different source files.
printf 'first\nother\n' > left
printf 'other\nsecond\n' > right
printf 'one\nunused\n' > added
printf 'different\ntwo\n' > existing
printf 'stable\nold\n' > edited
printf 'unchanged\n' > original
git add .
git commit -qm base
git branch side

git mv left combined
git mv added mixed
git commit -qm left
git checkout -q side
git mv right combined
git mv existing mixed
git commit -qm right
git checkout -q main
git merge -q -s ours --no-commit side
printf 'first\nsecond\n' > combined
printf 'one\ntwo\n' > mixed
git rm -q right existing
git commit -qam combine

# Walk past the final rename to compare both an edit and an earlier rename.
printf 'stable\nnew\n' > edited
git mv original intermediate
git commit -qam 'Edit and rename'
git mv edited final-edit
git mv intermediate final-rename
git commit -qm 'Rename both files'

for path in combined mixed; do
    # Each line is its own hunk. Emit a blank line for an addition.
    git blame --line-porcelain HEAD -- "$path" |
        awk '/^previous / { prev = $2 " " $3 } /^filename / { print prev; prev = "" }' > ".git/$path.previous"
done

for path in combined mixed final-edit final-rename; do
    git blame --porcelain HEAD -- "$path" > ".git/$path.baseline"
done
