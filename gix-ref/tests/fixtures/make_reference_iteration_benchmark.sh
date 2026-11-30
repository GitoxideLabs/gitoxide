#!/usr/bin/env bash
set -eu -o pipefail

# Raw reference iteration only needs well-formed ref values.
object_id=134385f6d781b7e97062102c6a483440bfda2a03
mixed=refs/heads/mixed
mkdir -p "$mixed"
for ((index = 0; index < 10000; index++)); do
  printf -v name 'loose%05d' "$index"
  if ((index % 2 == 0)); then
    printf '%s\n' "$object_id" > "$mixed/$name"
  else
    printf 'ref: %s/loose00000\n' "$mixed" > "$mixed/$name"
  fi
done

# Keep a long packed name pending across the loose scan. The remaining packed refs
# make the file large enough to measure cache reuse and sit outside the mixed prefix.
{
  printf '# pack-refs with: sorted\n'
  printf '%s %s/z%04096d\n' "$object_id" "$mixed" 0
  for ((index = 0; index < 100000; index++)); do
    printf '%s refs/heads/packed/%05d\n' "$object_id" "$index"
  done
} > packed-refs
