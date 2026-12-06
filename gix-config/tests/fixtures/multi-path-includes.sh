#!/usr/bin/env bash
set -eu -o pipefail

# The first path ends in another multi-path include. The remaining paths are
# relative to the root, not to the last file inserted from sub/.
mkdir sub
printf '[include]
path=sub/nested
path=empty
path=missing
path=note
path=last
[remote "origin"]
url=here
' >config
printf '[includeIf "hasconfig:remote.*.url:here"]
path=one
path=two
' >sub/nested
printf '[core]
value=one
' >sub/one
printf '[core]
value=two
' >sub/two
: >empty
printf '# note' >note
printf '# last
[core]
value=last
' >last
