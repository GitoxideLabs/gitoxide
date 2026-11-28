#!/usr/bin/env bash
set -eu -o pipefail

# The first path ends in another multi-path include. The remaining paths are
# relative to the root, not to the last file inserted from sub/.
mkdir sub
printf '[include]\npath=sub/nested\npath=empty\npath=missing\npath=note\npath=last\n[remote "origin"]\nurl=here\n' >config
printf '[includeIf "hasconfig:remote.*.url:here"]\npath=one\npath=two\n' >sub/nested
printf '[core]\nvalue=one\n' >sub/one
printf '[core]\nvalue=two\n' >sub/two
: >empty
printf '# note' >note
printf '# last\n[core]\nvalue=last\n' >last
