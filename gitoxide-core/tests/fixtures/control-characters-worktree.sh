#!/usr/bin/env bash
set -eu -o pipefail

# Untracked and ignored files with an ANSI escape sequence in their name, which can't exist on Windows.
git init -q
echo 'ignored-*' >.gitignore
touch "$(printf 'ignored-\033[31m')" "$(printf 'untracked-\033[31m')"
