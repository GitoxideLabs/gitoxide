#!/bin/sh
set -eu

# The hidden base owns the last line. The newer edit shifts two independent
# earlier changes down a line, and should also own an adjacent insertion.
git init -q -b main .
git config user.name author
git config user.email author@example.com
git config core.autocrlf false
git commit -q --allow-empty -m root
printf 'top\n-\none\n-\ntwo\n-\nbase\n' >file
git add file
git commit -qm base
git switch -qc topic
printf 'top\n-\nfirst\n-\nsecond\n-\nbase\n' >file
# The same line changes twice. Group its fix with the nearer insertion.
printf original >other
printf obsolete >obsolete
git add other obsolete
git commit -qam earlier
printf 'new\ntop\n-\nfirst\n-\nsecond\n-\nbase\n' >file
printf replacement >other
git commit -qam nearer
git commit -q --allow-empty -m intervening

printf 'new\nmore\ntop\n-\nFIRST\n-\nSECOND\n-\n%s\n' "$1" >file
printf fixed >other
git rm -q obsolete
git commit -qam corrections
# A descendant must retain its own edit, even to a line changed by the source.
printf 'new\nmore\ntop\n-\nlater\n-\nSECOND\n-\n%s\n' "$1" >file
git commit -qam descendant

# Editing committed hunks must leave local changes untouched.
printf staged >local
git add local
printf unstaged >local
