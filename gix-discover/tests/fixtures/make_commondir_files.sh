#!/usr/bin/env bash
set -eu -o pipefail

# In a commondir file, spaces (including NBSP) are path bytes, not line endings.
# The targets need not exist to test path parsing, even on filesystems that reject trailing spaces.
mkdir empty crlf-only trailing-space trailing-nbsp space-only
: > empty/commondir
printf '\r\n\r' > crlf-only/commondir
printf 'relative/space \r\n\r' > trailing-space/commondir
printf 'relative/nbsp\302\240\r\n' > trailing-nbsp/commondir
printf ' \n' > space-only/commondir
