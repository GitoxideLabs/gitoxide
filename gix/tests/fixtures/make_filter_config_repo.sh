#!/usr/bin/env bash
set -eu -o pipefail

# Preserve the difference between a bare key and an explicitly empty value.
git init -q
printf 'hi\r\n' >file
case "$1" in
    invalid-autocrlf-before-implicit)
        printf '[core]\n  autocrlf = invalid\n[core]\n  autocrlf\n' >>.git/config
        status=0
        git hash-object file >/dev/null 2>&1 || status=$?
        printf '%s\n' "$status" >git-status
        exit 0
        ;;
    implicit-autocrlf)
        printf '[core]\n  autocrlf\n' >>.git/config
        ;;
    implicit-autocrlf-overrides-false)
        printf '[core]\n  autocrlf = false\n[core]\n  autocrlf\n' >>.git/config
        ;;
    empty-autocrlf-overrides-implicit)
        printf '[core]\n  autocrlf\n  autocrlf =\n' >>.git/config
        ;;
    mixed-case-input-before-false)
        printf '[core]\n  autocrlf = InPuT\n  autocrlf = false\n' >>.git/config
        ;;
    implicit-autocrlf-and-safecrlf)
        printf '[core]\n  autocrlf\n  safecrlf\n' >>.git/config
        printf 'hi\r\nthere\n' >file
        status=0
        git add file >/dev/null 2>&1 || status=$?
        printf '%s\n' "$status" >git-status
        exit 0
        ;;
    implicit-safecrlf|mixed-case-safecrlf|invalid-safecrlf-before-implicit)
        # With input mode, normalization would lose the worktree's CRLF.
        printf '[core]\n  autocrlf = input\n  safecrlf = false\n[core]\n' >>.git/config
        case "$1" in
            implicit-safecrlf) printf '  safecrlf\n' ;;
            mixed-case-safecrlf) printf '  safecrlf = WaRn\n' ;;
            invalid-safecrlf-before-implicit) printf '  safecrlf = invalid\n[core]\n  safecrlf\n' ;;
        esac >>.git/config
        status=0
        git add file >/dev/null 2>&1 || status=$?
        printf '%s\n' "$status" >git-status
        exit 0
        ;;
    safecrlf-status)
        git config core.autocrlf input
        git config core.safecrlf false
        printf 'original\r\n' >file
        cp file same
        git add file same
        git commit -qm initial
        printf '[core]\n  safecrlf\n' >>.git/config
        # Keep the staged sizes and change the timestamps to force content comparison.
        printf 'modified\r\n' >file
        touch -t 200001010000 file same
        git --no-optional-locks status --porcelain -- file >git-status
        git --no-optional-locks status --porcelain -- same >git-status-same
        git diff -- file >git-diff
        git blame --porcelain --contents same -- same >git-blame
        exit 0
        ;;
    safecrlf-merge)
        git config core.autocrlf false
        printf 'first\r\nmiddle\r\nlast\r\n' >file
        git add file
        git commit -qm base
        git branch other
        printf 'ours\r\nmiddle\r\nlast\r\n' >file
        git commit -qam ours
        git branch ours
        git checkout -q other
        printf 'first\r\nmiddle\r\ntheirs\r\n' >file
        git commit -qam theirs
        printf '[core]\n  autocrlf = input\n  safecrlf\n[merge]\n  renormalize = true\n' >>.git/config
        git merge-tree --write-tree HEAD ours >git-tree
        exit 0
        ;;
    *-checkout)
        # The text attribute makes the configured checkout mode observable.
        printf 'file text\n' >.gitattributes
        case "$1" in
            mixed-case-autocrlf-checkout) printf '[core]\n  autocrlf = InPuT\n' ;;
            mixed-case-eol-checkout) printf '[core]\n  eol = CrLf\n' ;;
            nul-in-eol-checkout) printf '[core]\n  eol = CrLf\000suffix\n' ;;
            implicit-after-lf-checkout) printf '[core]\n  eol = lf\n[core]\n  eol\n' ;;
            implicit-after-crlf-checkout) printf '[core]\n  eol = crlf\n[core]\n  eol\n' ;;
            unknown-after-lf-checkout) printf '[core]\n  eol = lf\n  eol = unknown\n' ;;
            unknown-after-crlf-checkout) printf '[core]\n  eol = crlf\n  eol = unknown\n' ;;
            *) exit 1 ;;
        esac >>.git/config
        blob=$(printf 'hi\n' | git hash-object -w --stdin)
        git cat-file --filters --path=file "$blob" >git-worktree
        exit 0
        ;;
    *-round-trip-encoding)
        printf '[core]\n  checkRoundtripEncoding = UTF-16\n[core]\n' >>.git/config
        case "$1" in
            implicit-round-trip-encoding) printf '  checkRoundtripEncoding\n' ;;
            overridden-round-trip-encoding) printf '  checkRoundtripEncoding\n  checkRoundtripEncoding = UTF-8\n' ;;
            empty-round-trip-encoding) printf '  checkRoundtripEncoding =\n' ;;
            *) exit 1 ;;
        esac >>.git/config
        status=0
        git hash-object file >/dev/null 2>&1 || status=$?
        printf '%s\n' "$status" >git-status
        exit 0
        ;;
    *) exit 1 ;;
esac
git cat-file blob "$(git hash-object -w file)" >git-clean
