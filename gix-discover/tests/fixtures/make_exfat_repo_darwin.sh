#!/usr/bin/env bash
set -eu -o pipefail

[[ $(uname) == Darwin ]] || exit 1

dmg_file=exfat_repo.dmg
hdiutil create -size 10m -fs exfat -volname "test" $dmg_file

mount=exfat_mount
mkdir $mount
hdiutil attach $dmg_file -nobrowse -mountpoint $mount

(cd $mount
  git init -q
  git checkout -b main
  touch this
  git add this
  git commit -q -m c1
)

# macOS can briefly keep the volume busy after Git exits (EBUSY, status 16).
for attempt in 1 2 3 4 5; do
  if hdiutil detach "$mount"; then
    break
  else
    detach_status=$?
  fi
  if [[ $detach_status != 16 || $attempt == 5 ]]; then
    exit "$detach_status"
  fi
  sleep 1
done
rmdir "$mount"
