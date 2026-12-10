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
  cleanup-scope)
    # Each directory has an untracked file and one or both kinds of ignored files.
    mkdir -p cleanup-scope/{both,expendable,precious}
    printf '%s\n' cache '$saved' > cleanup-scope/.gitignore
    git add cleanup-scope/.gitignore
    touch cleanup-scope/{both,expendable,precious}/new cleanup-scope/{both,expendable}/cache cleanup-scope/{both,precious}/saved
    ;;
  repository-ignored-descendants)
    # Repository cleanup must respect ignore rules in the outer worktree and inside the candidate.
    mkdir artifacts
    git init -q --bare artifacts/artifact
    git init -q --bare artifacts/cache
    git init -q --bare artifacts/ignored
    mkdir -p artifacts/ignored/deep
    cat > .gitignore <<'IGNORE'
$/artifacts/artifact/keep.txt
/artifacts/cache/cache.txt
/artifacts/ignored/
IGNORE
    git add .gitignore
    printf '$keep.txt\n' > artifacts/ignored/deep/.gitignore
    touch artifacts/artifact/keep.txt artifacts/cache/cache.txt artifacts/ignored/deep/keep.txt
    ;;
  ignored-ancestors)
    # A nested ignore rule can strengthen protection, but cannot demote a precious subtree.
    mkdir -p {precious,ignored}-ancestor/child
    printf '%s\n' '$/precious-ancestor/' /ignored-ancestor/ > .gitignore
    git add .gitignore
    printf 'child/\n' > precious-ancestor/.gitignore
    printf '$child/\n' > ignored-ancestor/.gitignore
    touch {precious,ignored}-ancestor/child/keep ignored-ancestor/trash
    ;;
  ignored-mix)
    # An opaque ignored directory can contain both kinds of ignored files.
    mkdir ignored-mix
    echo /ignored-mix/ > .gitignore
    git add .gitignore
    printf '$keep\n' > ignored-mix/.gitignore
    touch ignored-mix/{keep,trash}
    ;;
  ignored-repositories)
    cat > .gitignore <<'IGNORE'
/cache/
/mixed/
$/mixed/keep
/protected/
/registered/
IGNORE
    git add .gitignore
    git commit -qm initial

    # A directory may contain both kinds of nested repository, and a precious path
    # in another ignored directory must still prevent that directory from collapsing.
    mkdir cache mixed protected registered
    git init -q cache/project
    git init -q --bare cache/bare
    git init -q mixed/project
    touch cache/{file,project/keep} mixed/{file,keep}
    touch protected/{drop,keep} registered/drop
    git add -f protected/keep
    git worktree add -qb other registered/checkout HEAD
    git clean -ndxff -- cache/ > .git/clean-cache
    ;;
  linked-worktree)
    # The outer repository owns a linked checkout inside an otherwise opaque repository.
    git commit --allow-empty -qm 'Create a branch for the linked checkout'
    git init -q enclosing-repository
    git worktree add -qb protected-worktree enclosing-repository/linked
    ;;
  linked-worktree-alias)
    git commit --allow-empty -qm 'Create a branch for the linked checkout'
    git init -q original
    git worktree add -qb linked-checkout original/linked

    # Move the enclosing repository while keeping the registered path valid through a symlink.
    mv original enclosing-repository
    ln -s enclosing-repository original
    git -C original/linked rev-parse --is-inside-work-tree > .git/linked-alias-baseline
    ;;
  nested-main-worktree)
    # The linked checkout contains the main checkout, but neither contains the shared Git directory.
    git commit --allow-empty -qm 'Create a commit for the linked checkout'
    git worktree add -q --detach linked
    mkdir linked/main
    printf 'gitdir: ../../.git\n' > linked/main/.git
    git config extensions.worktreeConfig true
    git config --worktree core.worktree ../linked/main

    # Keep the fixture usable if copied or unpacked elsewhere.
    printf 'gitdir: ../.git/worktrees/linked\n' > linked/.git
    printf '../../../linked/.git\n' > .git/worktrees/linked/gitdir
    touch linked/main/keep linked/trash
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
