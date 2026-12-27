#!/usr/bin/env bash

# Creates a 2 identical repositories, one using a split index, the other
# using a regular index

set -eu -o pipefail

export GIT_INDEX_VERSION=2
git init split -q
git init regular -q

function initialize() {
    echo "a" > a
    echo "b" > b
    echo "c" > c
    echo "w" > w
    echo "x" > x
    echo "y" > y
    echo "z" > z

    git add .
    git commit -m initial
}

function finish() {
    rm a x
    echo "b changed" > b
    echo "d new" > d
    mv c e

    git add .
    git commit -m second

    # Replace a shared entry's mode without changing its blob or relying on filesystem permissions.
    git update-index --chmod=+x y
    # Change only the flags on w, leaving z untouched.
    git update-index --assume-unchanged w
}

(cd split
    initialize

    # create shared index from current index
    git update-index --split-index

    # never write changes to shared index
    git config splitIndex.maxPercentChange 100

    finish
)

(cd regular
    initialize && finish
)
