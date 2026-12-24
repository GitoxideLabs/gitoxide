#!/usr/bin/env bash
set -eu -o pipefail

# Prepare the state seen by the first refresh. Tests apply subsequent changes
# only after the monitor has captured its baseline.
initialize() (
  git init -q --initial-branch=main "$1"
  cd "$1"
  echo initial >tracked
  git add tracked
  if [[ $2 != unborn ]]; then
    git commit -qm initial
  fi
)

# Embedded repositories keep their own .git directories until absorbed.
register() {
  git config -f .gitmodules "submodule.$1.path" "$1"
  git config -f .gitmodules "submodule.$1.url" ./unused
  git add .gitmodules
  git update-index --add --cacheinfo "160000,$(git -C "$1" rev-parse HEAD),$1"
}

child() {
  initialize "$1" clean
  register "$1"
  git commit -qm "add $1"
}

initialize . "$1"
case "$1" in
  clean|unborn) ;;
  modified) echo 'change one' >tracked ;;
  untracked)
    mkdir -p new/deep
    echo new >new/deep/file
    ;;
  ignored)
    # The nested negation cannot re-include a file below an ignored directory.
    echo 'target/' >.gitignore
    mkdir -p project/fuzz/target/deep/out
    echo '!out/' >project/.gitignore
    git add .gitignore project/.gitignore
    git commit -qm 'ignore targets'
    ;;
  literal)
    echo old >'literal[glob]'
    git add 'literal[glob]'
    git commit -qm literal
    ;;
  child) child child ;;
  absorbed)
    child child
    git submodule absorbgitdirs child
    ;;
  nested)
    child child
    (cd child && child grandchild)
    git commit -qam 'update child'
    ;;
  siblings)
    for ((i = 0; i < $2; i++)); do
      child "child-$i"
    done
    ;;
  add-child)
    # Keep the second checkout out of the initial worktree until the test
    # installs the commit adding it to the watched topology.
    child a
    child b
    git branch with-b
    git reset -q --hard HEAD~
    mv b .git/b
    ;;
  alias)
    child child
    ln -s child alias
    register alias
    ;;
  unicode)
    # Keep the configured name composed but expose a decomposed checkout.
    child Café
    mv Café temporary-child
    mv temporary-child $'Cafe\xcc\x81'
    ;;
  *) exit 1 ;;
esac
