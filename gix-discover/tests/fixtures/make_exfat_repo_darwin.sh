#!/usr/bin/env bash
set -eu -o pipefail

[[ $(uname) == Darwin ]] || exit 1

dmg_file=exfat_repo.dmg
hdiutil create -size 10m -fs exfat -volname "test" $dmg_file

mount=exfat_mount
mkdir $mount
attached=$(hdiutil attach $dmg_file -nobrowse -mountpoint $mount)
device=${attached%%[[:space:]]*} # The whole disk, e.g. `/dev/disk4`, is listed first.

(cd $mount
  git init -q
  git checkout -b main
  touch this
  git add this
  git commit -q -m c1
)

# macOS can briefly keep the disk busy after Git exits (EBUSY, status 16).
# Detach by device, as a failed attempt may already have unmounted the volume,
# after which the mount point no longer identifies the disk to a retry.
# Don't add `-force`: it doesn't help if ejecting fails because the disk is
# busy, and it would detach even a volume that has files open.
for attempt in 1 2 3 4 5; do
  if hdiutil detach "$device"; then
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
