#!/usr/bin/env bash
set -eu -o pipefail

# The diff algorithm decides if these sides conflict: histogram, the default of Git's `ort` strategy,
# merges them cleanly, and myers doesn't. This uses `git merge` as `git merge-tree` ignores `diff.algorithm`.
git init
git checkout -b main
cat >file <<'EOF'
c
a
a
EOF
git add file
git commit -m base
git checkout -b A
cat >file <<'EOF'
a
c
a
EOF
git commit -am ours
git checkout -b B main
cat >file <<'EOF'
c
X
a
a
EOF
git commit -am theirs
git rev-parse 'main^{tree}' 'A^{tree}' 'B^{tree}' >trees

# Write the tree that `git merge` leaves in the worktree to `<name>.tree`, with conflict markers if it conflicts.
function baseline() {
  local name=$1 expected_status=$2 status=0
  shift 2
  git checkout --detach A
  git "$@" merge --no-edit B || status=$?
  test "$status" -eq "$expected_status"
  git add file
  git write-tree >"$name.tree"
  git reset --hard
}
baseline default 0
baseline histogram 0 -c diff.algorithm=histogram
baseline myers 1 -c diff.algorithm=myers
git checkout main
