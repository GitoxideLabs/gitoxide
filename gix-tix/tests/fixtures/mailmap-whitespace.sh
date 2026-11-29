#!/bin/sh
set -eu

# Both mailmap entries require a no-break space in the original identity.
space=$(printf '\302\240')
git init -q -b main .
printf 'Mapped Author <mapped@example.com> Old Author%s <old@example.com>\n' "$space" >.mailmap
printf 'Mapped Coauthor <mapped-co@example.com> Old Coauthor%s <old-co@example.com>\n' "$space" >>.mailmap
git commit -q --allow-empty --author="Old Author${space} <old@example.com>" -m subject \
  -m "Co-authored-by: Old Coauthor${space}   <old-co@example.com>"

git log -1 --format='%aN' >expected-author
