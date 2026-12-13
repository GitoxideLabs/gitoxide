#!/usr/bin/env bash
set -eu -o pipefail

# Both junctions point outside the validation root. Remove one target to
# exercise reparse tag lookup without a resolvable destination.
mkdir root target removed-target
printf contents >target/file
(
  cd root
  cmd //d //c 'mklink /j junction ..\target'
  cmd //d //c 'mklink /j dangling ..\removed-target'
)
rmdir removed-target
