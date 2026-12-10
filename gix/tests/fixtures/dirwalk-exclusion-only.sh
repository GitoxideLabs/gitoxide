#!/usr/bin/env bash
set -eu

git init -q
# An exclusion-only cleanup should still offer untracked files next to the ignored cache.
mkdir -p cache sub/cache
printf 'cache/\n' > .gitignore
touch keep remove cache/temp sub/keep sub/remove sub/cache/temp sub/tracked
git add .gitignore sub/tracked
git clean -nd -- ':(exclude)keep' > .git/clean-root
git -C sub clean -nd -- ':(exclude)keep' > .git/clean-sub
# A lone colon is equivalent to omitting the pathspec from the subdirectory.
git -C sub clean -nd -- : > .git/clean-sub-nil
git -C sub clean -nd -- : ':!keep' > .git/clean-sub-mixed-nil
git -C sub clean -nd -- . > .git/clean-sub-dot
