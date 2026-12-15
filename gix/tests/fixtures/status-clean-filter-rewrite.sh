#!/usr/bin/env bash
set -eu -o pipefail

# The candidate shares most of its contents with the removed file, but needs similarity scoring.
git init -q
echo 'candidate -text filter=retry' >.gitattributes
printf '%s\n' 'first unchanged line' 'second unchanged line' 'before rename' >source
echo before >sibling
git add .
git commit -qm baseline
rm source
printf '%s\n' 'first unchanged line' 'second unchanged line' 'after rename' >candidate
echo changed >sibling
