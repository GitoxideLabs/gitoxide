#!/usr/bin/env bash
set -eu

# The active Git directory lives inside an otherwise untracked directory.
mkdir container
git init -q --separate-git-dir=container/.metadata
printf 'gitdir: container/.metadata\n' > .git
git config core.ignoreCase false
touch container/trash

# A repository offered as one entry must also protect the active Git directory inside it.
mkdir -p opaque/container
git init -q --bare opaque/container
git -C opaque init -q --separate-git-dir=container/.metadata
printf 'gitdir: container/.metadata\n' > opaque/.git

# The checkout can also live below its separate Git directory.
mkdir -p meta/work
git init -q --separate-git-dir=meta meta/work
printf 'gitdir: ..\n' > meta/work/.git
touch meta/work/trash
git -C meta/work clean -n > meta/clean-worktree
