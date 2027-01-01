#!/usr/bin/env bash
set -eu -o pipefail

git init -q -b main primary
cd primary

# A tracked sibling in the same directory lets the status scan widen beyond an edited path.
mkdir dir
echo base >dir/primary.txt
git add dir/primary.txt
git commit -qm base
git worktree add -qb topic ../linked

# Give the linked branch and its upstream one unique commit each.
git commit -q --allow-empty -m upstream
git remote add origin .
git update-ref refs/remotes/origin/main HEAD
git -C ../linked commit -q --allow-empty -m topic
git -C ../linked branch -qu origin/main

# Interactive status displays tracking information for dirty checkouts.
touch ../linked/untracked
