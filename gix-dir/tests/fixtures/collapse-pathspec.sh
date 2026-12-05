#!/usr/bin/env bash
set -eu

git init -q
# A file glob can select every visible file under single/ while still selecting
# files individually. tree/ mixes matching and nonmatching files at two depths.
mkdir -p single tree/empty tree/nested part/nested empty
touch single/report.log tree/debug.log tree/keep.txt tree/nested/trace.log part/keep.txt part/nested/deeper.txt
# A hidden empty subtree must not affect normal status.
mkdir -p open/sub/empty
touch open/root.txt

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
record hidden-empty-subtree ':(glob)open/*'
record exact-first 'part/keep.txt' 'part/'
record directory-first 'part/' 'part/keep.txt'
record directory-only '*/'
record glob-directory-only ':(glob)part/*/'
record directory-glob-union ':(glob)part/*' ':(glob)part*/'
record exclude-leading 'part/nested/deeper.txt' ':(exclude,glob)*/'
record exclude-inherited ':(glob)part/*/' ':(exclude)part/nested/deeper.txt'
