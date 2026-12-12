#!/usr/bin/env bash
set -eu

git init -q

# A non-BMP path component must not prevent composing the directory and filename beneath it.
mkdir -p 📹/$'cafe\xcc\x81'
touch 📹/$'cafe\xcc\x81/i\xcc\x81ndex' 📹/$'cafe\xcc\x81/remove'
printf '%s\n' '/📹/*/' > .gitignore
