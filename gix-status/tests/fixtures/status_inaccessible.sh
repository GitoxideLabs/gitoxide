#!/usr/bin/env bash
set -eu -o pipefail

git init -q
mkdir -p c-metadata d-parent/nested
printf 'base\n' >a-content
printf 'old\n' >b-changed
printf 'kept\n' >c-metadata/file
printf 'kept\n' >d-parent/nested/file

git add .

# Put the failed content check before a readable change in index order.
# Keep the content the same size and force a stat mismatch to require opening it.
printf 'edit\n' >a-content
printf 'longer\n' >b-changed
touch -t 200001010000 a-content

# One parent component fails at leaf metadata; two fail during ancestor checks.
chmod 000 a-content c-metadata d-parent
