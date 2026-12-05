#!/usr/bin/env bash
set -eu -o pipefail

# Only the worktree has a root .gitattributes; the index-only baseline thus has no root list.
# Compare the same stack across deep paths, empty and populated siblings, and back at the root.
git init -q
mkdir -p sub/leaf sibling empty
cat >user.attributes <<'EOF'
[attr]flavor expanded=global
[attr]cleared obsolete=global
[attr]from-root used=global
* flavor cleared global-only
EOF
cat >.gitattributes <<'EOF'
[attr]flavor expanded=root
[attr]from-root used=root
* winner=root local=root root-only
EOF
cat >sub/.gitattributes <<'EOF'
[attr]flavor expanded=ignored
* winner=sub local=sub sub-only
EOF
printf '* winner=leaf local=leaf enable=no disable=yes clear=yes binary\n' >sub/leaf/.gitattributes
printf '* local=sibling\n' >sibling/.gitattributes
cat >.git/info/attributes <<'EOF'
[attr]flavor expanded=info
[attr]cleared
[attr]binary -diff -merge text
* from-root
sub/leaf/* winner=info enable -disable !clear
EOF
git add sub/leaf/.gitattributes sub/.gitattributes sibling/.gitattributes

record() {
  for path in sub/leaf/a empty/b sibling/c root-file sub/d sub/leaf/e; do
    echo "$path"
    git -c core.attributesFile="$PWD/user.attributes" check-attr "$@" \
      winner local root-only sub-only global-only expanded used obsolete enable disable clear text -- "$path"
    echo
  done
}
# In the unreadable variant, Git must still report attributes from the remaining sources.
if test "${1:-}" = unreadable; then
  chmod 000 .git/info/attributes
fi
record >baseline.worktree
record --cached >baseline.cached
