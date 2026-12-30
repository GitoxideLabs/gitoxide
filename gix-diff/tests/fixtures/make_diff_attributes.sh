#!/usr/bin/env bash
set -eu -o pipefail

# Identical NUL-containing files distinguish forced text from automatic binary detection.
# A configured default applies to unknown names, not to built-in drivers like rust.
git init -q
cat >.gitattributes <<EOF
bare diff
unset -diff
empty diff=
unknown diff=missing
builtin diff=rust
named diff=custom
EOF

for path in bare unset empty unknown builtin named unspecified; do
  printf 'a\0b\n' >"$path"
  git add "$path"
done
git -c diff.custom.binary=true diff --cached --numstat >auto
git -c diff.custom.binary=true -c diff.default.binary=false diff --cached --numstat >default
