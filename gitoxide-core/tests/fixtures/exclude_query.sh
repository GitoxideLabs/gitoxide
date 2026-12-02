#!/usr/bin/env bash
set -eu -o pipefail

# A minimal repository for comparing `gix exclude query` output and match status with
# `git check-ignore -v`: one ignored path, one not-ignored untracked path, one tracked
# path that matches a pattern, and one ignored plus one not-ignored path below a
# non-ASCII directory. The command only reads, so the fixture stays read-only.
git init -q repo
(
  cd repo
  printf 'ignored.txt\ntracked.txt\n*.log\n' >.gitignore
  printf 'content' >ignored.txt
  printf 'content' >untracked.txt
  printf 'content' >tracked.txt
  # Matches a pattern, so only a forced add brings it into the index.
  git add -f tracked.txt
  mkdir 'ünïcode-dir'
  printf 'content' >'ünïcode-dir/ünï file name.txt'
  printf 'content' >'ünïcode-dir/debug.log'
)

# Record what real Git answers for every scenario the tests exercise, next to the
# repository: byte-exact stdout in *.baseline, and the exit status in *.status, which
# is part of the baseline because `git check-ignore` exits 1 when nothing matched.
# `core.quotePath=false` keeps non-ASCII paths unquoted, which is the form
# `gix exclude query` prints them in.
record_baseline() {
  scenario=$1
  shift
  status=0
  # `git check-ignore` exits 1 to mean "nothing matched", which must not abort the script.
  git -C repo -c core.quotePath=false check-ignore --verbose -- "$@" \
    >"check-ignore-$scenario.baseline" 2>/dev/null || status=$?
  printf '%s\n' "$status" >"check-ignore-$scenario.status"
}
record_baseline mixed ignored.txt untracked.txt 'ünïcode-dir/ünï file name.txt' tracked.txt
record_baseline no-match untracked.txt 'ünïcode-dir/ünï file name.txt'
record_baseline non-ascii 'ünïcode-dir/ünï file name.txt' 'ünïcode-dir/debug.log'
