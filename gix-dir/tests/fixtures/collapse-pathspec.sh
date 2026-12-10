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
# Only the candidate is untracked. The directory name and its children match independently.
mkdir tracked
touch tracked/indexed tracked/candidate
# A directory-only glob can collapse over immediate files. Nested directories
# must be covered by the pathspec, including an empty child directory.
mkdir -p build-blocked/cache build-open/nested empty/leaf
touch build-blocked/output build-blocked/cache/stale build-open/output build-open/nested/file
echo /build-blocked/cache/ > .gitignore
git add .gitignore tracked/indexed
git commit -qm 'Track one file'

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
record bare-exact-first 'part/keep.txt' part
record bare-directory-first part 'part/keep.txt'
record bare-with-glob 'part/*.txt' part
record directory-only '*/'
record glob-directory-only ':(glob)part/*/'
record directory-glob-flat ':(glob)singl[e]/'
record directory-glob-unmatched-subtree ':(glob)build-o*/'
record directory-glob-unmatched-empty ':(glob)empt[y]/'
record directory-glob-union ':(glob)part/*' ':(glob)part*/'
record directory-glob-nested-union ':(glob)part/*/' ':(glob)part*/'
record directory-glob-covered-content ':(glob)part*/' ':(glob)part/nested/*.txt'
record directory-glob-blocked 'build*/'
record directory-glob-file 'build*/' build-blocked/output
record exclude-leading 'part/nested/deeper.txt' ':(exclude,glob)*/'
record exclude-tracked-name 'tracked/candidate' ':(exclude,glob)*/'
record exclude-tracked-subtree 'tracked/candidate' ':(exclude)tracked/'
record exclude-inherited ':(glob)part/*/' ':(exclude)part/nested/deeper.txt'
