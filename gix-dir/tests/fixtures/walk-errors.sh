#!/usr/bin/env bash
set -eu -o pipefail

# Distinguish a failed directory listing from failed classification of its entries.
# In both cases the readable sibling must stay visible rather than collapse into `parent`.
git init -q listing
mkdir -p listing/parent/blocked
touch listing/parent/keep listing/parent/blocked/hidden
chmod 000 listing/parent/blocked

git init -q classification
mkdir -p classification/parent/rules
touch classification/parent/keep classification/parent/rules/candidate
printf 'candidate\n' >classification/parent/rules/.gitignore
chmod 000 classification/parent/rules/.gitignore
