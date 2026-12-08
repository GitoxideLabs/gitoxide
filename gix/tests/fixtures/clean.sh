#!/usr/bin/env bash
set -eu

scenario=${1:?Specify a clean fixture scenario}
if [[ "$scenario" == bare ]]; then
  git init -q --bare
  exit 0
fi

git init -q

case "$scenario" in
  directory-scope)
    # An ignored sibling prevents collapse of this untracked directory.
    mkdir untracked tracked
    touch untracked/candidate untracked/keep tracked/indexed tracked/candidate standalone
    echo /untracked/keep > .gitignore
    git add .gitignore tracked/indexed
    git clean -n > .git/clean
    git -C tracked clean -n > .git/clean-tracked
    git -C untracked clean -n > .git/clean-untracked
    # An explicit nil pathspec enables directory traversal and keeps the current-directory scope.
    git -C untracked clean -n -- : > .git/clean-untracked-colon

    # Record what directory-only globs select when the index blocks a directory summary.
    git clean -n -- ':(glob)tracked*/' > .git/clean-directory-glob
    ;;
  selected-directory)
    # A pathspec can protect a descendant without protecting its sibling.
    mkdir -p selected/sub
    touch selected/file selected/sub/keep
    ;;
  nested-repository)
    git init -q nested
    touch nested/file nested/keep
    # These pathspecs cover the contents of the nested repository.
    git clean -nffd -- 'nested*' > .git/clean-nested-shell-glob
    git clean -nffd -- ':(glob)nested/**' > .git/clean-nested-globstar
    ;;
  nested-bare)
    # A bare repository within the worktree is an opaque cleanup candidate.
    git init -q --bare bare
    ;;
  attribute-case)
    # Attribute-qualified pathspecs still use the repository's case rules.
    mkdir attribute-case
    printf 'attribute-case/kept keep\n' > .gitattributes
    git add .gitattributes
    touch attribute-case/{KEPT,discarded}
    git -c core.ignoreCase=true clean -n -- attribute-case/KEPT attribute-case/discarded \
      ':(exclude,attr:keep)attribute-case/*' > .git/clean-attribute-case
    ;;
  pathspec-prefix)
    git config core.ignoreCase false

    # The literal prefix of the glob exists, but other directories can match it too.
    mkdir foo foobar tracked
    touch foo/file foobar/file tracked/indexed tracked/local standalone
    git add tracked/indexed
    git clean -n -- 'foo*/' > .git/clean-glob

    # A top-level pathspec can select paths outside the current directory.
    git -C tracked clean -n -- local ':(top)standalone' > .git/clean-from-subdirectory

    # Brackets in the working-directory name are literal, even when the pathspec is a glob.
    mkdir 'project[1]' project1
    touch 'project[1]/local.tmp' project1/local.tmp
    git -C 'project[1]' clean -n -- '*.tmp' > .git/clean-literal-prefix

    # Wildcards in an absolute operand still match directories inside the worktree.
    mkdir build-one
    touch build-one/{indexed,keep.tmp,remove.tmp}
    git add build-one/indexed
    git clean -nd -- build-one/ ":(exclude)$(git rev-parse --show-toplevel)/build-*/keep.tmp" > .git/clean-absolute-exclusion
    ;;
  missing-attributes)
    mkdir dir
    touch dir/indexed dir/file
    # A directory-only pathspec can reach this file through the summary.
    mkdir summary
    touch summary/file

    # Force attribute lookup through the index, where the rules are unavailable.
    printf '%s\n' 'candidate protect' 'dir tag' > .gitattributes
    git add .gitattributes dir/indexed
    blob=$(git rev-parse :.gitattributes)
    rm .gitattributes ".git/objects/${blob:0:2}/${blob:2}"
    touch candidate

    # The glob matches the directory and file without relying on the attribute-qualified inclusion.
    git clean -nd -- ':(glob)dir/*' ':(attr:tag)dir' > .git/clean-redundant-attributes
    ;;
  special)
    mkdir dir ignored
    echo /ignored/ > .gitignore
    git add .gitignore
    touch dir/file ignored/file
    mkfifo dir/pipe ignored/pipe
    # An opaque repository can contain a special file as well.
    git init -q --bare ignored/repo
    mkfifo ignored/repo/pipe
    ;;
  execute)
    # Keep tracked, ignored, precious, untracked and nested repository paths side by side.
    printf '%s\n' /ignored '$/precious' >.gitignore
    touch tracked ignored precious a-candidate z-candidate
    git add .gitignore tracked
    git commit -qm 'Track cleanup fixture files'

    mkdir -p empty loose/sub selected
    touch loose/sub/file selected/drop selected/keep
    git init -q nested
    touch nested/local
    ;;
  *)
    printf 'Unknown clean fixture: %s\n' "$scenario" >&2
    exit 1
    ;;
esac
