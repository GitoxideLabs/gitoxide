#!/usr/bin/env bash
set -eu -o pipefail

# The nested checkout must move independently without carrying its sibling along.
git init -q main
git -C main commit -q --allow-empty -m initial
git -C main worktree add -q --detach nested
git -C main worktree add -q --detach ../sibling
