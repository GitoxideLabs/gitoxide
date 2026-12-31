#!/usr/bin/env bash
set -eu -o pipefail

git init -q repo

# The first condition needs a URL from a nested include in a later source.
# A deeply nested condition must see the same URLs as the root condition.
cat >global <<'EOF'
[includeIf "hasconfig:remote.*.url:example"]
  path = selected
[include]
  path = outer
[includeIf "hasconfig:remote.*.url:nameless"]
  path = selected
EOF
printf '[test]\nmarker = selected\n' >selected
printf '[include]\npath = inner\n' >outer
printf '[includeIf "hasconfig:remote.*.url:example"]\npath = selected\n' >inner
printf '[include]\npath = remotes\n' >>repo/.git/config
printf '[remote "origin"]\nurl = example\n[remote]\nurl = nameless\n' >repo/.git/remotes
GIT_CONFIG_GLOBAL="$PWD/global" git -C repo config --get-all test.marker >expected

# The URL scan follows every hasconfig branch and rejects URLs in conditional files.
printf '[includeIf "hasconfig:remote.*.url:missing"]\npath = with-url\n' >inactive-hasconfig
printf '[includeIf "hasconfig:remote.*.url:missing"]\npath = selected\n[includeIf "gitdir:repo/.git"]\npath = with-url\n' >active-gitdir
printf '[include]\npath = repo/.git/remotes\n' >with-url
for config in inactive-hasconfig active-gitdir; do
  status=0
  git -C repo config --file "../$config" --includes --list >/dev/null 2>/dev/null || status=$?
  printf '%s\n' "$status" >"$config.status"
done
