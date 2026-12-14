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
echo candidate-content >removed
git add . && git commit -qm baseline
echo edit >same
if [[ ${1:-} != only-inaccessible ]]; then
    echo new >attrs/file.txt
    echo longer >top
    # Similarity scoring must not reopen a candidate whose content was inaccessible during hashing.
    mv removed candidate
    chmod 000 candidate
fi
echo new >untracked
# No classification is possible for this candidate if its ignore rules cannot be read.
mkdir rules
echo candidate >rules/.gitignore
echo contents >rules/candidate
# Force content checks even on filesystems with coarse timestamps.
touch -t 200001010000 same attrs/.gitattributes attrs/file.txt refresh
chmod 000 secret same attrs/.gitattributes rules/.gitignore
git --no-optional-locks status --porcelain -uall >.git/status 2>.git/warnings
