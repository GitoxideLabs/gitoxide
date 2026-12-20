#!/usr/bin/env bash
set -eu -o pipefail

gix_testtools_require_symlinks

git init -q -b main server
git -C server commit --allow-empty -qm base
git clone -q --bare server alternate.git
git -C alternate.git rev-parse refs/heads/main > alternate-tip
# This unrelated repository must not supply refs for alternate.git/objects.
git init -q --bare alternate.git/.git
git -C server commit --allow-empty -qm tip

git init -q --bare other.git
mkdir other.git/pool links
printf 'malformed ref\n' > other.git/refs/heads/broken

# Only the canonical basename says whether an alternate's parent can supply refs.
ln -s ../alternate.git/objects links/alternate
ln -s ../other.git/pool links/objects

git init -q --bare git-client.git
printf '%s\n' ../../links/alternate ../../links/objects > git-client.git/objects/info/alternates
git -C git-client.git fetch ../server refs/heads/main:refs/heads/main
git -C git-client.git rev-parse refs/heads/main > fetched-tip.git
