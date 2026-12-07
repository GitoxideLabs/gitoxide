#!/usr/bin/env bash
set -eu -o pipefail

git init -q
git checkout -q -b main
# Lines 1 and 2 of the merge result will have consecutive source line numbers
# and the same commit, but different source files.
printf 'first\nother\n' > left
printf 'other\nsecond\n' > right
printf 'stable\nold\n' > edited
printf 'unchanged\n' > original
git add .
git commit -qm base
git branch side

git mv left combined
git commit -qm left
git checkout -q side
git mv right combined
git commit -qm right
git checkout -q main
git merge -q -s ours --no-commit side
printf 'first\nsecond\n' > combined
git rm -q right
git commit -qam combine

# Walk past the final rename to compare both an edit and an earlier rename.
printf 'stable\nnew\n' > edited
git mv original intermediate
git commit -qam 'Edit and rename'
git mv edited final-edit
git mv intermediate final-rename
git commit -qm 'Rename both files'

for path in combined final-edit final-rename; do
    git blame --porcelain HEAD -- "$path" > ".git/$path.baseline"
done
