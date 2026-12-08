#!/usr/bin/env bash
set -eu -o pipefail

git init -q

# Restore must use attributes from the index without restoring .gitattributes itself.
printf 'indexed\n' > restore
printf 'indexed neighbor\n' > keep
printf 'restore text eol=crlf\n' > .gitattributes
git add -- .gitattributes restore keep
rm .gitattributes
printf 'edited' > restore
printf 'untouched edit' > keep

# Removal paths are literal: drop[1] is selected, while the glob match drop1 is not.
printf 'discard me' > 'drop[1]'
printf 'glob match' > drop1

# An unmerged path has an index entry but no stage-zero entry.
printf '100644 %s 1\tconflicted\n' "$(git rev-parse :restore)" | git update-index --index-info
printf 'unmerged content' > conflicted
mkdir directory
printf 'directory content' > directory/keep
