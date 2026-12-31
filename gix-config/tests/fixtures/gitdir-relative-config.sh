#!/usr/bin/env bash
set -eu -o pipefail
gix_testtools_require_symlinks

# A relative pattern is anchored at the real config file's parent, which
# is literal even when it spells a valid glob. The include target itself
# is relative to the filename through which the config was read.
mkdir link
git init -q '[d]/repo'
git init -q 'd/repo'
printf '[includeIf "gitdir:./repo/.git"]\npath = marker\n' >'[d]/root'
printf '[test]\nmarker = direct\n' >'[d]/marker'
printf '[test]\nmarker = through-link\n' >link/marker
ln -s '../[d]/root' link/root
if [[ "$OSTYPE" != msys* && "$OSTYPE" != cygwin* ]]; then
  ln -s "/..$(pwd -P)/[d]/root" link/parent-of-root
fi

for source in '[d]' link; do
  for repo in '[d]' d; do
    git -C "$repo/repo" config --file "../../$source/root" --includes --get test.marker \
      >"$source/expected-$repo" || test "$?" -eq 1
  done
done
if [[ -L link/parent-of-root ]]; then
  git -C '[d]/repo' config --file ../../link/parent-of-root --includes --get test.marker >link/expected-parent-of-root
fi
