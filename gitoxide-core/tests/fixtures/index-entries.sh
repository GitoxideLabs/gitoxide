#!/usr/bin/env bash
set -eu -o pipefail

git init -q
touch regular
git add regular
git commit -qm initial

# A gitlink is the directory entry of a submodule, even without a checkout.
git update-index --add --cacheinfo "160000,$(git rev-parse HEAD),module"
git ls-files -- module/ regular/ >.git/expected
git ls-files -- ':(top)module/' >.git/expected-top
git ls-files -- ':(top)module//' >.git/expected-top-extra-slash
git ls-files -- 'mo*/' >.git/expected-wildcard
git ls-files -- ':(exclude)mo*/' >.git/expected-exclusion
mkdir -p .git/info
printf 'module/ tagged\n' >.git/info/attributes
git ls-files -- ':(attr:tagged)module' >.git/expected-attributes
mkdir module
git -C module ls-files --full-name -- './' >.git/expected-prefix
git -C module ls-files --full-name -- ':(icase)./' >.git/expected-icase-prefix
