#!/usr/bin/env bash
set -eu -o pipefail

# Only the executable bit differs from the index. The optional clean command is unavailable after staging.
git init -q
git config core.filemode true
echo 'file -text filter=demo' >.gitattributes
echo content >file
git add .gitattributes file
git commit -qm baseline
chmod +x file
git config filter.demo.clean 'exit 7'
git --no-optional-locks status --porcelain --untracked-files=no >.git/status
