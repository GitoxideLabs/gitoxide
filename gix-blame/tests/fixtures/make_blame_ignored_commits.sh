#!/usr/bin/env bash
set -eu -o pipefail

git init -q
echo 'let first = 1;' > sample.txt
git add sample.txt
git commit -qm 'Introduce first line'
echo 'let second = 2;' >> sample.txt
git commit -qam 'Introduce second line'

printf '%s\n' '    let first = 1;' '    let second = 2;' > sample.txt
git commit -qam 'Indent lines'
git tag indent

# Ignore two consecutive edits. The new line has no match in the parent.
printf '%s\n' '    let first = 1 ;' '@@@' '    let second = 2 ;' > sample.txt
git commit -qam 'Space semicolons and insert a line'
git tag spacing

git blame --porcelain --ignore-rev indent --ignore-rev spacing -- sample.txt > .git/sample.baseline
