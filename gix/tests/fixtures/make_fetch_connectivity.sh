#!/usr/bin/env bash
set -eu

# The client has a dangling tip with a missing nested blob. A ref-only fetch
# must validate that tip even when negotiation finds no objects to request.
git init remote
mkdir remote/sub
echo one >remote/sub/file
git -C remote add .
git -C remote commit -m base
echo two >remote/sub/file
git -C remote commit -am tip
# A tag of a tree exercises both kinds of non-commit tips.
git -C remote tag -a snapshot -m snapshot 'HEAD^{tree}'
git init client
cp -R remote/.git/objects/. client/.git/objects/
git -C client update-ref refs/heads/base "$(git -C remote rev-parse HEAD^)"
# This variant knows the tip but lacks its parent entirely.
cp -R client orphan
git -C orphan update-ref -d refs/heads/base
parent=$(git -C remote rev-parse HEAD^)
echo "$parent" >orphan/missing
rm "orphan/.git/objects/${parent:0:2}/${parent:2}"

blob=$(git -C remote rev-parse HEAD:sub/file)
echo "$blob" >client/missing
rm "client/.git/objects/${blob:0:2}/${blob:2}"

# Deepening from the same tip sends the history below it, leaving the
# missing tip blob unavailable. The old shallow boundary must survive.
cp -R client shallow
git -C remote rev-parse HEAD >shallow/.git/shallow
git -C shallow update-ref refs/heads/tip "$(git -C remote rev-parse HEAD)"
git -C shallow update-ref -d refs/heads/base
rm "shallow/.git/objects/${parent:0:2}/${parent:2}"
