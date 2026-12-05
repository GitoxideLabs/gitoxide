#!/usr/bin/env bash
set -eu

git init -q
# An ignored sibling prevents collapse of this untracked directory.
mkdir untracked tracked
touch untracked/candidate untracked/keep tracked/indexed tracked/candidate standalone
echo /untracked/keep > .gitignore
git add .gitignore tracked/indexed
git clean -n > .git/clean
git -C tracked clean -n > .git/clean-tracked
git -C untracked clean -n > .git/clean-untracked
