#!/usr/bin/env bash
set -eu -o pipefail

# An untracked file that can't be hashed, as a `working-tree-encoding` without value
# makes its conversion to the Git format fail.
# Its hash is only needed to find the tracked file it was renamed or copied from,
# so status only fails if such a file exists.
git init -q modified
(cd modified
  echo 'untracked working-tree-encoding' >.gitattributes
  echo content >tracked
  git add .gitattributes tracked
  git commit -q -m init

  echo untracked >untracked
  # A modification can be copied from, but it's not the source of a rename.
  echo change >>tracked
)

cp -R modified removed
(cd removed
  # A deletion is the source of a rename.
  rm tracked
)
