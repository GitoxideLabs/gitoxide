#!/usr/bin/env bash
set -eu -o pipefail

if [[ ${1:-} == pins ]]; then
    git init -q
    mkdir -p .github/workflows tools/build
    sha1=0123456789abcdef0123456789abcdef01234567
    sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
    # Vary the length of the org/tools pin here while keeping the parallel step at 40 digits.
    tools_pin=$sha1
    if [[ ${2:-} == mixed-lengths ]]; then
        tools_pin=$sha256
    fi
    cat >.github/workflows/cifuzz.yml <<EOF
jobs:
  build:
    steps:
      - uses: google/oss-fuzz/infra/cifuzz/actions/build_fuzzers@master
      - uses: docker://alpine:3
      - uses: ./
      - parallel:
          - uses: Org/Tools/build@$sha1
  shared:
    uses: Other/Workflows/.github/workflows/check.yml@$sha256
EOF
    cat >tools/build/action.yml <<EOF
runs:
  using: composite
  steps:
    - uses: org/tools@$tools_pin
    - uses: tools/nested@$sha256
EOF
    exit 0
fi

if [[ ${1:-} == links ]]; then
    gix_testtools_require_symlinks
    git init -q replaced
    mkdir replaced/tools outside
    echo 'runs: {using: composite, steps: []}' >replaced/tools/action.yml
    git -C replaced add tools
    # Stale index entries must not lead QA through a replaced directory.
    mv replaced/tools original
    echo 'invalid: [' >outside/action.yml
    ln -s ../outside replaced/tools

    # Check each link separately so one failure cannot mask the other.
    git init -q linked-file
    ln -s ../outside/action.yml linked-file/action.yml
    git init -q linked-directory
    ln -s ../outside linked-directory/action.yml
    exit 0
fi

# Local actions can be checked even without a workflow directory.
git init -q valid
mkdir -p valid/tools/build valid/ignored
echo 'runs: {using: composite, steps: [{uses: ./tools/build}]}' >valid/action.yml
echo 'runs: {using: composite, steps: [{uses: Actions/Checkout@0123456789abcdef0123456789abcdef01234567, with: {persist-credentials: false}}]}' >valid/tools/build/action.yaml
echo 'ignored/' >valid/.gitignore
echo 'invalid: [' >valid/ignored/action.yml
echo 'invalid: [' >valid/other-action.yml

# Until the replacement is staged, the index still lists the old manifest.
mkdir valid/examples
cp valid/action.yml valid/examples/action.yml
git -C valid add examples/action.yml
rm valid/examples/action.yml
mkdir valid/examples/action.yml
touch valid/examples/action.yml/manifest.txt

# Runners with case-insensitive filesystems also see this as an action manifest.
git init -q malformed
echo 'invalid: [' >malformed/Action.YAML

# The root manifest is untracked. The nested manifest is tracked even though
# its directory now matches an ignore rule.
git init -q root
# The workflow check should pass even though the action check fails.
mkdir -p root/.github/workflows
echo 'jobs: {build: {steps: [{uses: ./}]}}' >root/.github/workflows/build.yml
echo 'runs: {using: composite, steps: [{uses: actions/checkout@0123456789abcdef0123456789abcdef01234567}]}' >root/action.yml
git init -q nested
mkdir -p nested/tools/build
cp valid/action.yml nested/action.yml
cp root/action.yml nested/tools/build/action.yaml
git -C nested add tools
echo 'tools/' >nested/.gitignore

# Exercise case-insensitive discovery for the shorter extension too.
git init -q mixed
cp root/action.yml mixed/Action.YML
