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

# Counter order matters even when the same environment key appears again.
GIT_CONFIG_COUNT=3 \
  GIT_CONFIG_KEY_0=include.path GIT_CONFIG_VALUE_0="$PWD/selected" \
  GIT_CONFIG_KEY_1=test.marker GIT_CONFIG_VALUE_1=from-environment \
  GIT_CONFIG_KEY_2=INCLUDE.PATH GIT_CONFIG_VALUE_2="$PWD/selected" \
  git -C repo config --get-all test.marker >expected-env

# Even a hasconfig branch that cannot match must not contribute remote URLs.
printf '[includeIf "hasconfig:remote.*.url:missing"]\npath = with-url\n' >invalid
printf '[include]\npath = repo/.git/remotes\n' >with-url
status=0
git config --file invalid --includes --list >/dev/null 2>/dev/null || status=$?
printf '%s\n' "$status" >invalid.status
