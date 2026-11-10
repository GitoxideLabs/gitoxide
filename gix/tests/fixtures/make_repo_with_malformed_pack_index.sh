#!/usr/bin/env bash
set -eu -o pipefail

source "$(dirname "${BASH_SOURCE[0]}")/make_packed_and_loose.sh"

# Keep the packs in place so lookups fail while loading their indexes.
for index in .git/objects/pack/*.idx; do
    chmod u+w "$index"
    printf 'malformed index' >"$index"
done
