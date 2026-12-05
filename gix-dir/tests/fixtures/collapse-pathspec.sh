#!/usr/bin/env bash
set -eu

git init -q
# A file glob can select every visible file under single/ while still selecting
# files individually. tree/ mixes matching and nonmatching files at two depths.
mkdir -p single tree/empty tree/nested part/nested empty
touch single/report.log tree/debug.log tree/keep.txt tree/nested/trace.log part/keep.txt part/nested/deeper.txt

record() {
  local case_name="$1"
  shift
  git status --porcelain -unormal -- "$@" > ".git/status-${case_name}"
  git clean -nd -- "$@" > ".git/clean-${case_name}"
}

record extension '*.log'
record directory 'tree/'
record recursive ':(glob)tree/**'
record exclude-empty 'tree/empty/' ':(exclude)tree/empty'
record nonrecursive ':(glob)part*' ':(glob)part/keep*'
record exclude-directories ':(exclude,glob)*/'
record exclude-name ':(exclude,glob)*'
record exclude-directory-only ':(exclude,glob)single/*/'
record immediate ':(glob)part/*'
record selected-ancestor ':(glob)part/*' ':(glob)part/nested/*.txt'
