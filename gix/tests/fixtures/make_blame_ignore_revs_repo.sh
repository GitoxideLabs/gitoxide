#!/usr/bin/env bash
set -eu -o pipefail

# The formatting changes line text without changing who originally wrote it.
git init -q worktree
(
  cd worktree
  echo 'let first = 1;' > sample.txt
  git add sample.txt
  git commit -qm 'Introduce first line'
  echo 'let second = 2;' >> sample.txt
  git commit -qam 'Introduce second line'
  printf '%s\n' '    let first = 1;' '    let second = 2;' > sample.txt
  git commit -qam 'Indent both lines'
  git tag formatted

  printf '# Formatting commits\r\n\r\n  %s  # indentation\r\n' "$(git rev-parse HEAD)" > .git-blame-ignore-revs
  git add .git-blame-ignore-revs
  git commit -qm 'Record formatting commit'

  # An explicit list also gives us Git's expected attribution on older releases.
  git blame --line-porcelain --ignore-revs-file .git-blame-ignore-revs formatted -- sample.txt |
    awk '/^[0-9a-f]+ [0-9]+ [0-9]+( |$)/ { print $1 }' > ../ignored
  git -c blame.ignoreRevsFile= blame --line-porcelain formatted -- sample.txt |
    awk '/^[0-9a-f]+ [0-9]+ [0-9]+( |$)/ { print $1 }' > ../raw
)

# A tracked copy removed in the worktree must not be read from HEAD.
git clone -q worktree missing
rm missing/.git-blame-ignore-revs

git clone -q worktree abbreviated
git -C abbreviated rev-parse --short formatted > abbreviated/.git-blame-ignore-revs
status=0
git -C abbreviated blame --ignore-revs-file .git-blame-ignore-revs formatted -- sample.txt > /dev/null 2> /dev/null || status=$?
printf '%s\n' "$status" > abbreviated-status

# The default file is optional. Git ignores a symlink at that path, even if its target is a valid list.
git clone -q worktree symlink
target_blob_id=$(printf '%s' ignore-target | git -C symlink hash-object -w --stdin)
git -C symlink update-index --cacheinfo "120000,$target_blob_id,.git-blame-ignore-revs"
git -C symlink commit -qm 'Record a symlink instead of a list'
git clone -q --bare symlink bare-symlink.git
mv symlink/.git-blame-ignore-revs symlink/ignore-target
git -C symlink checkout-index -- .git-blame-ignore-revs

# The bare clone retains the regular file in HEAD. Leave it untracked in the worktree.
git clone -q --bare worktree bare.git
git -C worktree checkout -q --detach formatted
git -C worktree tag -a -m 'Formatting' formatted-tag formatted
git -C worktree rev-parse formatted-tag 'formatted^{tree}' > worktree/.git-blame-ignore-revs
