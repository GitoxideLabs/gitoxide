#!/usr/bin/env bash
set -eu -o pipefail

# The first path ends in another multi-path include. The remaining paths are
# relative to the root, not to the last file inserted from sub/.
mkdir sub
printf '[include]
marker=before
path=sub/nested # inline comment from the root
# standalone comment from the root
path=empty
path=missing
path=note
path=last
marker=after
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
[include]
marker=nested
path=missing-at-nested-level
' >sub/two
: >empty
printf '# note' >note
printf '# last
[core]
value=last
[include]
marker=last
' >last

# The next source's leading comment must follow the entire preceding expansion,
# even when that expansion ends in an unterminated comment of its own.
printf '[include]\npath=child\n' >first
printf '# child\n[include]\npath=note\n' >child
printf '# second source\n[core]\nvalue=second\n' >second

for key in core.value include.path include.marker; do
  git config --file config --includes --get-all "$key" >"$key"
done
git config --file config --includes --get core.value >expected-winner
