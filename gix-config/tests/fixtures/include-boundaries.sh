#!/usr/bin/env bash
set -eu -o pipefail

# Git accepts ten nested files and only counts a further include if it exists.
for kind in at-limit over-limit; do
  mkdir "$kind"
  for depth in {0..10}; do
    printf '[core]\nlevel=%s\n[include]\npath=%s\n' "$depth" "$((depth + 1))" >"$kind/$depth"
  done
done
printf '[core]\nlevel=11\n' >over-limit/11
git config --file at-limit/0 --includes --get core.level >at-limit/expected

# Missing files can be ignored. A path without a value and an existing
# directory both make Git reject the configuration.
printf '[include]\npath\n' >implicit
printf '[include]\npath = directory\n' >directory-include
mkdir directory
# An explicitly empty value resolves to the directory containing the file.
printf '[include]\npath =\n' >directory/empty
printf '[include]\npath = ""\n' >directory/quoted-empty
for config in over-limit/0 implicit directory-include directory/empty directory/quoted-empty; do
  status=0
  git config --file "$config" --includes --list >/dev/null 2>/dev/null || status=$?
  printf '%s\n' "$status" >"$config.status"
done

# A special file that provides no config is harmless.
if [[ -c /dev/null ]]; then
  printf '[include]\npath = /dev/null\n[test]\nmarker = present\n' >null-include
  git config --file null-include --includes --get test.marker >null.expected
fi

(
  gix_testtools_require_symlinks
  ln -s loop loop
  printf '[include]\npath = loop\n[test]\nmarker = present\n' >io-error
)
