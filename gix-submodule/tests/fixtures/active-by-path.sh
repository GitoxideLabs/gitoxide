#!/usr/bin/env bash
# Submodules whose names differ from their paths, as with `git submodule add --name` or after `git mv`.
#
# `submodule.active` pathspecs select submodules by path, so the names are chosen to give the opposite result if
# they were matched instead. Without arguments, `git submodule init` registers the URL of active submodules only,
# which makes the names it registered in `baseline.git` the ones that Git considers active.
set -eu -o pipefail

git init -q source
(cd source
  git commit -q --allow-empty -m upstream
)

git init -q super
(cd super
  git submodule --quiet add --name docs ../source libs/one
  git submodule --quiet add --name libs/two ../source docs/two
  git submodule --quiet add --name libs/three ../source libs/excluded
  git submodule --quiet add --name excluded ../source libs/four
  git commit -q -m "add submodules"
)

git clone -q super clone
(cd clone
  git config --add submodule.active libs
  git config --add submodule.active ':(exclude)libs/excluded'
  cp .git/config config
  git submodule --quiet init
  git config --name-only --get-regexp '^submodule\..*\.url$' > baseline.git
)
