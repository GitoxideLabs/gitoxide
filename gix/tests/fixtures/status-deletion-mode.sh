#!/usr/bin/env bash
set -eu

git init -q
# An ignored sibling prevents collapsing sample in a deletion walk.
mkdir -p keepme sample/cache
touch keepme/remove sample/remove sample/cache/keep
printf '/sample/cache/\n' > .gitignore
git add .gitignore
