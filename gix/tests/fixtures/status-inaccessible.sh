#!/usr/bin/env bash
set -eu -o pipefail

# Exercise metadata, same-size content, and clean-filter attribute reads independently.
git init -q
mkdir secret attrs
echo kept >secret/file
echo same >same
echo '*.txt text' >attrs/.gitattributes
echo old >attrs/file.txt
echo old >top
echo unchanged >refresh
git add . && git commit -qm baseline
echo edit >same
# Force a content check even on filesystems with coarse timestamps.
touch -t 200001010000 same attrs/file.txt refresh
if [[ ${1:-} != only-inaccessible ]]; then
    echo new >attrs/file.txt
    echo longer >top
fi
echo new >untracked
chmod 000 secret same attrs/.gitattributes
git --no-optional-locks status --porcelain -uall >.git/status 2>.git/warnings
