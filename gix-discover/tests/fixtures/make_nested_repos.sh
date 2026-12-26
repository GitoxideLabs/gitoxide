#!/usr/bin/env bash
set -eu -o pipefail

# Dot-dot normalization must skip the inner repository and discover the outer one.
# Both repositories are fixtures, not the potentially foreign-owned source checkout.
git init -q .
git init -q inner
mkdir -p inner/some/very/deeply/nested/subdir

# A fixture cache path may contain Git's path-list separator. Measure the
# exclusive ceiling in a temporary repository outside the cache.
(
  baseline_repo=$(mktemp -d /tmp/gitoxide-ceiling.XXXXXX)
  trap 'rm -rf -- "$baseline_repo"' EXIT
  git -C "$baseline_repo" init -q
  mkdir "$baseline_repo/some"
  ceiling=$(git -C "$baseline_repo" rev-parse --show-toplevel)
  status=0
  GIT_CEILING_DIRECTORIES="$ceiling" git -C "$baseline_repo/some" rev-parse --show-toplevel >/dev/null 2>&1 || status=$?
  echo "$status"
) >ceiling-at-inner.exit
