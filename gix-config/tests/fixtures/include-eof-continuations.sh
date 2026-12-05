#!/usr/bin/env bash
set -eu -o pipefail

# Git ends continuations at each included file's EOF, including before a sibling section.
printf '[include]
path=bare
path=lf
path=crlf
path=last
' >config
printf '[bare]\nvalue=one\\' >bare
printf '[lf]\nvalue=two\\\n' >lf
printf '[crlf]\r\nvalue=three\\\r\n' >crlf
printf '[last]
value=four
' >last
git config --file config --includes --get-regexp '\.value$' >expected
