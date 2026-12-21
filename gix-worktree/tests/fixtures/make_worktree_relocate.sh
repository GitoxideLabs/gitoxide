#!/usr/bin/env bash
set -eu -o pipefail

# Relocating main must leave an external checkout usable, but would carry a nested one along.
git init -q main
git -C main commit -q --allow-empty -m initial

case "$1" in
  absolute) git -C main worktree add -q --detach ../linked ;;
  locked) git -C main worktree add -q --detach --lock ../linked ;;
  relative) git -C main worktree add -q --detach --relative-paths ../linked ;;
  nested) git -C main worktree add -q --detach nested; exit 0 ;;
  *) exit 1 ;;
esac

# Moving either checkout to new/moved changes the depth of both relative links.
mkdir new
git -C linked rev-parse HEAD >expected-head
