#!/usr/bin/env bash
set -eu -o pipefail

# Record the transitions Git logs for HEAD, including switches that do not
# change the object ID. The alias exercises a loose symref to a packed ref.
git init -q
git commit -q --allow-empty -m first
git branch old
git commit -q --allow-empty -m second
git branch peer
git pack-refs --all
git symbolic-ref refs/heads/alias refs/heads/old
rm .git/logs/HEAD

git symbolic-ref -m switch HEAD refs/heads/alias
git update-ref --no-deref -m detach HEAD refs/heads/old
git symbolic-ref -m attach HEAD refs/heads/old
git symbolic-ref -m advance HEAD refs/heads/peer
git symbolic-ref -m same-tip HEAD refs/heads/main
git symbolic-ref -m unborn HEAD refs/heads/missing
git symbolic-ref -m restore HEAD refs/heads/main

# Leave HEAD pointing to main as it did at the start of the sequence.
mv .git/logs/HEAD expected-head-log
