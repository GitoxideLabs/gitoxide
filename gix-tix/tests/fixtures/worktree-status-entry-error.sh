#!/usr/bin/env bash
set -eu -o pipefail

# An unconfigured filter makes one tracked entry unavailable to strict status.
git init -q
printf '%s\n' 'bad filter=missing' >.gitattributes
echo original >bad
echo original >sibling
git add .
git commit -qm baseline
echo changed >bad
if [[ ${1:-} != only-error ]]; then
    echo changed >sibling
fi
touch -t 200001010000 bad sibling
