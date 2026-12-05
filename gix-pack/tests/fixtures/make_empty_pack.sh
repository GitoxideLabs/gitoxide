#!/usr/bin/env bash
set -eu -o pipefail

git init -q
# No object names on stdin: a valid pack containing only the header and checksum.
git pack-objects --stdout </dev/null >empty.pack
git index-pack --index-version="$1" empty.pack
