#!/usr/bin/env bash
set -eu

layout=${1:?Specify a discard fixture layout}
git init -q

case "$layout" in
  blocked-restore)
    # The CRLF rule is available only from the index during restoration.
    printf '%s\n' 'file text eol=crlf' > .gitattributes
    printf 'indexed\n' > file
    printf 'indexed' > blocked
    git add -- .gitattributes file blocked
    rm .gitattributes blocked

    # A directory with untracked content obstructs the second restore.
    printf 'edited' > file
    mkdir blocked
    printf 'untracked' > blocked/keep
    ;;
  blocked-removal)
    mkdir dir
    printf 'staged' > dir/added
    git add -- dir/added
    rm dir/added
    rmdir dir
    printf 'local file' > dir
    ;;
  resolve-undo)
    printf 'indexed' > selected
    git add -- selected
    for stage in 1 2 3; do
      blob=$(printf 'stage %s\n' "$stage" | git hash-object -w --stdin)
      printf '100644 %s %s\tconflict\n' "$blob" "$stage"
    done | git update-index --index-info
    printf 'resolved\n' > conflict
    git add -- conflict
    git ls-files --resolve-undo -- conflict > .git/conflict-stages
    printf 'edited' > selected
    ;;
  worktree-attributes)
    printf '*.txt text eol=lf\n' > .gitattributes
    printf 'head\n' > from-index.txt
    printf 'head\n' > from-head.txt
    git add -- .gitattributes from-index.txt from-head.txt
    git commit -qm initial
    printf 'staged\n' > from-index.txt
    printf 'staged\n' > from-head.txt
    git add -- from-index.txt from-head.txt
    printf '*.txt text eol=crlf\n' > .gitattributes
    printf 'edited' > from-index.txt
    printf 'edited' > from-head.txt

    # Use a copy of the index to record Git's worktree and HEAD restore output.
    cp .git/index .git/reference-index
    GIT_INDEX_FILE=.git/reference-index git restore -- from-index.txt
    GIT_INDEX_FILE=.git/reference-index git restore --source=HEAD --staged --worktree -- from-head.txt
    mv from-index.txt .git/from-index
    mv from-head.txt .git/from-head
    rm .git/reference-index
    printf 'edited' > from-index.txt
    printf 'edited' > from-head.txt
    ;;
  untracked-attributes)
    # Cleanup will remove the root attribute file and keep the ignored one.
    git config core.autocrlf false
    mkdir ignored
    printf 'ignored/.gitattributes\n' > .gitignore
    printf 'indexed\n' > tracked.txt
    cp tracked.txt ignored/tracked.txt
    git add -- .gitignore tracked.txt ignored/tracked.txt
    printf '*.txt text eol=crlf\n' > .gitattributes
    cp .gitattributes ignored/.gitattributes
    printf 'edited' > tracked.txt
    printf 'edited' > ignored/tracked.txt
    ;;
  literal-untracked)
    # The literal bracketed paths are selected, but their glob matches and nested repos are not.
    printf 'selected' > 'file[1]'
    printf 'unrelated' > file1
    mkdir 'dir[1]'
    git init -q 'dir[1]/nested'
    printf 'nested checkout' > 'dir[1]/nested/keep'
    printf 'selected' > 'dir[1]/remove'
    ;;
  restored-ignore-rules)
    # Restoring the indexed ignore rule changes whether the untracked file can be removed.
    printf 'untracked\n' > .gitignore
    git add -- .gitignore
    : > .gitignore
    printf 'local data' > untracked
    ;;
  alternate-index)
    # The alternate index and its lock sit beside an unrelated untracked file.
    mkdir -p scratch/metadata
    printf 'indexed' > tracked
    printf 'staged' > keep
    git add -- tracked keep
    mv .git/index scratch/metadata/alternate.index
    git config gitoxide.core.indexFile ../scratch/metadata/alternate.index
    printf 'edited' > tracked
    printf 'untracked' > scratch/metadata/drop
    ;;
  racy-index)
    # Fix the times and compare only mtime seconds and size to reproduce matching stat data without a race in the test.
    export TZ=UTC0
    git config core.trustctime false
    git config core.checkStat minimal
    printf 'indexed' > selected
    printf 'old' > unselected
    printf 'full' > truncated
    touch -t 200001010000.01 unselected truncated
    git add -- selected unselected truncated
    printf 'edited' > selected
    printf 'new' > unselected
    : > truncated
    touch -t 200001010000.01 unselected truncated
    touch -t 200001010000.00 .git/index

    # Git reports the unselected edit when it compares against the old index timestamp.
    git diff-files --name-only -- truncated unselected > .git/discard-diff-files
    ;;
  sparse-index)
    mkdir -p included outside/{visible,omitted,café}
    printf 'included' > included/file
    printf 'restore from index' > included/from-index
    printf 'restore deleted file' > included/deleted
    printf 'original' > included/keep
    printf 'visible' > outside/visible/file
    printf 'committed' > outside/omitted/file
    printf 'committed' > outside/café/file
    git add -- included outside
    git commit -qm initial
    git sparse-checkout set --cone --sparse-index included outside/visible

    # Build Git's expected tree from a copy of the staged index. Keep the unrelated staged edit.
    printf 'staged edit' > included/file
    printf 'unrelated staged edit' > included/keep
    printf 'staged addition' > included/added
    rm included/deleted
    git add -A -- included
    git write-tree > /dev/null
    cp .git/index .git/expected-index
    GIT_INDEX_FILE=.git/expected-index git restore --staged --source=HEAD -- included/file included/added included/deleted
    GIT_INDEX_FILE=.git/expected-index git write-tree > .git/discard-tree
    rm .git/expected-index

    # Recreate a tracked file after its index entry has been folded into outside/omitted/.
    mkdir outside/omitted included/loose
    printf 'local data' > outside/omitted/file
    printf 'included edit' > included/file
    printf 'unstaged edit' > included/from-index
    printf 'untracked' > included/loose/file
    printf 'similar prefix' > outside/omitted-sibling
    ;;
  *)
    printf 'Unknown discard fixture layout: %s\n' "$layout" >&2
    exit 1
    ;;
esac
