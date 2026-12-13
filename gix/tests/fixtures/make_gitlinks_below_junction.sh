#!/usr/bin/env bash
set -eu -o pipefail

git init -q parent
(
  cd parent
  for module in configured unconfigured; do
    git init -q "modules/$module"
    echo initial >"modules/$module/file"
    git -C "modules/$module" add file
    git -C "modules/$module" commit -qm initial
  done
  git config -f .gitmodules submodule.configured.path modules/configured
  git config -f .gitmodules submodule.configured.url ../source
  git -c advice.addEmbeddedRepo=false add .gitmodules modules/configured modules/unconfigured
  git commit -qm 'record both gitlinks'

  # Old-form submodules keep their Git directories when the common parent moves.
  # The junction points outside the superproject to exercise lookup across the worktree boundary.
  mv modules ../target
  cmd //d //c 'mklink /j modules ..\target'
  echo changed >>../target/configured/file
  git -C ../target/unconfigured commit -q --allow-empty -m changed

  git status --porcelain=v1 --untracked-files=no --ignore-submodules=none >.git/status.git
)
