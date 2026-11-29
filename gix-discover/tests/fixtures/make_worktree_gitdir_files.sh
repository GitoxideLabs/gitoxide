#!/usr/bin/env bash
set -eu -o pipefail

git init -q repo
git -C repo commit -q --allow-empty -m initial
git -C repo worktree add -q --detach ../linked HEAD
backlink=repo/.git/worktrees/linked/gitdir
IFS= read -r checkout_gitfile <"$backlink"

# Record which bytes Git trims when it reads the reverse link to a checkout.
record() {
    local case_dir=$1
    mkdir "$case_dir"
    printf "%s%b" "$checkout_gitfile" "$2" >"$backlink"
    cp "$backlink" "$case_dir/gitdir"
    git -C repo worktree list --porcelain -z >"$case_dir/worktree-list"
}

record git-whitespace ' \t\r\n'
record form-feed '\x0c \t\r\n'
record non-breaking-space '\xc2\xa0 \t\r\n'
