#!/usr/bin/env bash
set -eu -o pipefail

# Each file has one unchanged prefix line followed by an edit that depends on its terminator.
git init -q
git config core.autocrlf false

printf 'keep\nb\r\n' > crlf-to-lf
printf 'keep\nb' > gain-final-lf
printf 'keep\nb\n' > lose-final-lf
printf 'keep\nb' > append-after-unterminated
git add .
git commit -qm before

printf 'keep\nb\n' > crlf-to-lf
printf 'keep\nb\n' > gain-final-lf
printf 'keep\nb' > lose-final-lf
printf 'keep\nb\nc\n' > append-after-unterminated
git commit -qam after

git diff --numstat HEAD^ HEAD > .git/line-endings.numstat
