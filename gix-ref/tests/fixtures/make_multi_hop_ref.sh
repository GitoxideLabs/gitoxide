#!/usr/bin/env bash
set -eu -o pipefail

git init -q

git checkout -q -b main
git commit -q --allow-empty -m c1

git tag t1
git tag -m "tag object" dt1
git tag -m "tag object indirect" dt2 dt1

echo "ref: refs/tags/dt2" > .git/refs/multi-hop
echo "ref: refs/multi-hop" > .git/refs/multi-hop2

case "${1:-}" in
  packed|replaced) git pack-refs --all --prune ;;
esac

if [ "${1:-}" = "replaced" ] || [ "${1:-}" = "packed-with-replacement" ]; then
  alias_peeled() {
    git "$@" show-ref --dereference multi-hop |
      awk '$2 == "refs/multi-hop^{}" { print $1 }'
  }

  # Pack before or after installing the replacement to record c1 or c2, respectively.
  git commit -q --allow-empty -m c2
  git tag -m "replacement tag" replacement
  git replace dt2 replacement
  if [ "$1" = "packed-with-replacement" ]; then
    git pack-refs --all --prune
  fi
  alias_peeled > replaced-peeled
  alias_peeled --no-replace-objects > original-peeled
  if [ "$1" = "packed-with-replacement" ]; then
    git replace -d dt2
    alias_peeled | cmp original-peeled -
  fi
fi
