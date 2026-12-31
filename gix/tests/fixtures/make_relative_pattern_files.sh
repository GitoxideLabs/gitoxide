#!/usr/bin/env bash
set -eu -o pipefail

# `core.excludesFile` and `core.attributesFile` are relative paths. Git runs from the top of the
# worktree, so it resolves them against the worktree root even when invoked from `sub/`.
git init -q
git config core.excludesFile .my-ignore
git config core.attributesFile .my-attributes
printf 'secret\n' >.my-ignore
printf 'file mine\n' >.my-attributes

# Distinguish worktree sources from the configured global files even though both live at the root.
printf 'local\n' >.gitignore
printf 'local mine\n' >.gitattributes

# `sub/` contains no pattern files, so a lookup from there would not find any.
mkdir sub
touch sub/secret sub/file

# Record what Git reports from within `sub/` for paths relative to the worktree root.
(cd sub && git check-ignore --no-index ../sub/secret) >.git/check-ignore.baseline
(cd sub && git check-attr mine -- ../sub/file) >.git/check-attr.baseline
