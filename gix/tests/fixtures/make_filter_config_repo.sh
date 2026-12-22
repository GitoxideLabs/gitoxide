#!/usr/bin/env bash
set -eu -o pipefail

# Compare how Git applies core.safecrlf when staging, diffing, and merging.
git init -q
printf 'hi\r\n' >file
case "$1" in
    safecrlf-status)
        git config core.autocrlf input
        git config core.safecrlf false
        printf 'original\r\n' >file
        cp file same
        git add file same
        git commit -qm initial
        printf '[core]\n  safecrlf = true\n' >>.git/config
        # Keep the staged sizes and change the timestamps to force content comparison.
        printf 'modified\r\n' >file
        touch -t 200001010000 file same
        git --no-optional-locks status --porcelain -- file >git-status
        git --no-optional-locks status --porcelain -- same >git-status-same
        git diff -- file >git-diff
        exit 0
        ;;
    *) exit 1 ;;
esac
