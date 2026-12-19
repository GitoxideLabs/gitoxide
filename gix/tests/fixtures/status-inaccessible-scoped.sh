#!/usr/bin/env bash
set -eu -o pipefail

# A scoped status should skip unreadable rules in a fully ignored directory,
# while still reporting a modified tracked file inside another ignored directory.
git init -q --initial-branch=main
mkdir -p project/generated/rules project/keep
printf 'generated/\nkeep/\n' >.gitignore
echo initial >project/keep/tracked
git add .gitignore
git add -f project/keep/tracked
git commit -qm baseline
echo 'longer modification' >project/keep/tracked
echo untracked >project/visible
echo candidate >project/generated/rules/.gitignore
echo ignored >project/generated/rules/candidate
chmod 000 project/generated/rules/.gitignore
git --no-optional-locks status --porcelain=v1 -- project >.git/status
