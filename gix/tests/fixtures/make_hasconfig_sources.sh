#!/usr/bin/env bash
set -eu -o pipefail

# Git scans both file and command-scope URLs before deciding which includes to follow.
git init -q --bare
git config --file config remote.origin.url local
git config --file config 'includeIf.hasconfig:remote.*.url:env.path' file-match
for name in file-match environment-include environment-local environment-env; do
  git config --file "$name" test.marker "$name"
done
GIT_CONFIG_COUNT=4 \
GIT_CONFIG_KEY_0=include.path GIT_CONFIG_VALUE_0="$PWD/environment-include" \
GIT_CONFIG_KEY_1=includeIf.hasconfig:remote.*.url:local.path GIT_CONFIG_VALUE_1="$PWD/environment-local" \
GIT_CONFIG_KEY_2=includeIf.hasconfig:remote.*.url:env.path GIT_CONFIG_VALUE_2="$PWD/environment-env" \
GIT_CONFIG_KEY_3=remote.origin.url GIT_CONFIG_VALUE_3=env \
git config --get-all test.marker >expected
