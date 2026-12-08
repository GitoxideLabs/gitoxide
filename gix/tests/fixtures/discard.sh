#!/usr/bin/env bash
set -eu

layout=${1:?Specify a discard fixture layout}
git init -q

case "$layout" in
  blocked-restore)
    # The CRLF rule is available only from the index during restoration.
    printf '%s\n' 'file text eol=crlf' > .gitattributes
    printf 'indexed\n' > file
    printf 'indexed' > blocked
    git add -- .gitattributes file blocked
    rm .gitattributes blocked

    # A directory with untracked content obstructs the second restore.
    printf 'edited' > file
    mkdir blocked
    printf 'untracked' > blocked/keep
    ;;
  literal-untracked)
    # The literal bracketed paths are selected, but their glob matches and nested repos are not.
    printf 'selected' > 'file[1]'
    printf 'unrelated' > file1
    mkdir 'dir[1]'
    git init -q 'dir[1]/nested'
    printf 'nested checkout' > 'dir[1]/nested/keep'
    printf 'selected' > 'dir[1]/remove'
    ;;
  restored-ignore-rules)
    # Restoring the indexed ignore rule changes whether the untracked file can be removed.
    printf 'untracked\n' > .gitignore
    git add -- .gitignore
    : > .gitignore
    printf 'local data' > untracked
    ;;
  *)
    printf 'Unknown discard fixture layout: %s\n' "$layout" >&2
    exit 1
    ;;
esac
