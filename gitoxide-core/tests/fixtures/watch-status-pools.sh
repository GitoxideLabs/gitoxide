#!/usr/bin/env bash
set -eu -o pipefail

# Different local settings expose accidental sharing of a single status I/O pool.
git init -q one
git -C one config gitoxide.core.ioThreads 2
git init -q two
git -C two config gitoxide.core.ioThreads 3
