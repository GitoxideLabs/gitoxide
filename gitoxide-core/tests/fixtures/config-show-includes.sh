#!/usr/bin/env bash
set -eu -o pipefail

git init -q
# Sections share a name, further keys follow, and the included section lacks a final newline.
printf '# Included comment\n[include]\nmarker = included' >.git/note
printf '   ' >.git/spaces
printf '[include]\npath = note\nmarker = first\npath = spaces\nmarker = after\n' >>.git/config
git config --get include.path >expected-path
git config --get include.marker >expected-marker
