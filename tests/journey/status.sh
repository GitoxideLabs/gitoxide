# Must be sourced into the main journey test.
title "gix status"
(with "a staged rename, a conflict, and a dirty submodule"
  sandbox
  git init -q -b main repo
  git init -q child
  printf 'original\n' >child/file
  git -C child add file
  git -C child commit -qm child
  git clone -q child grandchild
  git -C child -c protocol.file.allow=always submodule add -q ../grandchild nested
  git -C child commit -qm 'Add nested submodule'
  git -C repo -c protocol.file.allow=always submodule add -q ../child module
  git -C repo -c protocol.file.allow=always submodule update -q --init --recursive
  (
    cd repo
    printf 'ignored/\n' >.gitignore
    seq 30 >old
    printf 'original\n' >conflict
    printf 'delete from index\n' >staged-delete
    printf 'delete from worktree\n' >unstaged-delete
    mkdir nested
    printf 'original\n' >nested/file
    git add .
    git commit -qm initial
    original=$(git rev-parse HEAD:conflict)

    git mv old 'new name'
    printf 'staged edit\n' >>'new name'
    git add 'new name'
    printf 'unstaged edit\n' >>'new name'
    printf 'staged addition\n' >staged-add
    git add staged-add
    git rm -q staged-delete
    rm unstaged-delete
    printf 'intent\n' >intent
    git add -N intent
    # Create an unmerged path with two distinct sides, leaving a worktree file.
    ours=$(printf 'ours\n' | git hash-object -w --stdin)
    theirs=$(printf 'theirs\n' | git hash-object -w --stdin)
    git update-index --force-remove conflict
    printf '100644 %s 1\tconflict\n100644 %s 2\tconflict\n100644 %s 3\tconflict\n' \
      "$original" "$ours" "$theirs" | git update-index --index-info

    printf 'committed\n' >>module/file
    git -C module commit -qam update
    printf 'tracked edit\n' >>module/file
    printf 'untracked\n' >module/untracked
    printf 'modified\n' >>nested/file
    mkdir -p ignored new-dir
    touch ignored/file new-dir/file 'untracked file' 'café'
  )

  it 'matches Git porcelain records and NUL-delimited paths' && {
    git -C repo --no-optional-locks status --porcelain=v2 --branch --ignored=matching >expected
    git -C repo --no-optional-locks status --porcelain=v2 --branch --ignored=matching -z >expected-z
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 --branch --ignored=matching >actual 2>stderr
    expect_run $SUCCESSFULLY test ! -s stderr
    "$exe_plumbing" --no-verbose -r repo status --no-write --format porcelain-v2 --branch --ignored=matching -z >actual-z
    expect_run $SUCCESSFULLY diff -u expected actual
    expect_run $SUCCESSFULLY cmp expected-z actual-z
  }

  it 'shows Git-like sections and all three submodule flags by default' && {
    "$exe_plumbing" -r repo status --no-write >actual 2>stderr
    expect_run $SUCCESSFULLY test ! -s stderr
    expect_run $WITH_FAILURE grep -Fq $'\033[' actual
    "$exe_plumbing" --no-verbose -r repo status --no-write --format pretty >explicit
    expect_run $SUCCESSFULLY cmp actual explicit
    for line in 'On branch main' 'Changes to be committed:' 'Unmerged paths:' \
      'Changes not staged for commit:' 'Untracked files:' 'module (new commits, modified content, untracked content)'; do
      expect_run $SUCCESSFULLY grep -F -- "$line" actual
    done
  }

  it 'uses the same paths as Git from a subdirectory' && {
    (cd repo/nested && git --no-optional-locks status --porcelain=v2 -- .) >expected
    (cd repo/nested && "$exe_plumbing" --no-verbose status --no-write --format porcelain-v2 -- .) >actual
    expect_run $SUCCESSFULLY diff -u expected actual
    (cd repo/nested && git --no-optional-locks status --porcelain=v2 -z -- .) >expected-z
    (cd repo/nested && "$exe_plumbing" --no-verbose status --no-write -z -- .) >actual-z
    expect_run $SUCCESSFULLY cmp expected-z actual-z
  }

  it 'uses Git status colors when forced and keeps porcelain plain' && {
    git -C repo -c color.status=always --no-optional-locks status --ignored=matching >expected
    "$exe_plumbing" -r repo -c color.status=always status --no-write --ignored=matching >actual
    for fragment in $'\033[32mrenamed:' $'\033[31mboth modified:' $'\033[31mmodified:' \
      $'\033[31muntracked file\033[m' $'\033[31mignored/\033[m'; do
      expect_run $SUCCESSFULLY grep -F -- "$fragment" expected
      expect_run $SUCCESSFULLY grep -F -- "$fragment" actual
    done
    "$exe_plumbing" -r repo -c color.ui=always -c status.color=never status --no-write >actual
    expect_run $WITH_FAILURE grep -Fq $'\033[' actual
    "$exe_plumbing" -r repo -c color.ui=always -c color.status=always status --no-write --format porcelain-v2 >actual
    expect_run $WITH_FAILURE grep -Fq $'\033[' actual
    git -C repo config color.status.changed 'bold #f1b'
    "$exe_plumbing" -r repo -c color.ui=always status --no-write >actual
    expect_run $SUCCESSFULLY grep -Fq $'\033[1;38;2;255;17;187mmodified:' actual
  }

  it 'honors core.quotePath and keeps untracked-only nested changes distinct' && {
    initial_child=$(git -C repo rev-parse HEAD:module)
    git -C repo/module reset --hard -q "$initial_child"
    rm repo/module/untracked
    printf 'untracked\n' >repo/module/nested/untracked
    git -C repo config core.quotePath false
    git -C repo --no-optional-locks status --porcelain=v2 >expected
    expect_run $SUCCESSFULLY grep -F '1 .M S..U ' expected
    "$exe_plumbing" --no-verbose -r repo status --no-write --format porcelain-v2 >actual
    expect_run $SUCCESSFULLY diff -u expected actual
    git -C repo --no-optional-locks status --porcelain=v2 -uno >expected
    "$exe_plumbing" --no-verbose -r repo status --no-write --format porcelain-v2 -u=no >actual
    expect_run $SUCCESSFULLY diff -u expected actual
  }
)

(with 'explicitly ignored submodules'
  sandbox
  git init -q -b main child
  git -C child commit -q --allow-empty -m initial
  git init -q -b main repo
  git -C repo -c protocol.file.allow=always submodule add -q ../child module

  function compare_status() {
    git -C repo --no-optional-locks status --porcelain=v2 --ignore-submodules=all >expected
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 --submodules none >actual
    expect_run $SUCCESSFULLY diff -u expected actual
  }

  it 'shows initial gitlinks and hides subsequent staged commit updates' && {
    compare_status
    git -C repo commit -qm initial
    git -C repo/module commit -q --allow-empty -m update
    git -C repo add module
    compare_status
    "$exe_plumbing" -r repo status --no-write --submodules none >actual
    expect_run $SUCCESSFULLY grep -F 'working tree clean' actual
  }

  it 'hides gitlink removals and shows a staged replacement by a regular file' && {
    mv repo/module checked-out-module
    compare_status
    git -C repo update-index --force-remove module
    compare_status
    printf 'regular file\n' >repo/module
    git -C repo add module
    compare_status
    expect_run $SUCCESSFULLY grep -F '1 T. S... 160000 100644 100644 ' actual
  }
)

(with 'a cone-mode sparse index'
  sandbox
  git init -q -b main repo
  mkdir -p repo/included repo/excluded/nested
  printf 'original\n' >repo/included/file
  printf 'outside the cone\n' >repo/excluded/nested/file
  git -C repo add .
  git -C repo commit -qm initial
  git -C repo sparse-checkout set --cone --sparse-index included
  git -C repo ls-files --sparse >sparse-entries
  expect_run $SUCCESSFULLY grep -Fx 'excluded/' sparse-entries

  function compare_status() {
    git -C repo --no-optional-locks status --porcelain=v2 "$@" >expected
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 "$@" >actual
    expect_run $SUCCESSFULLY diff -u expected actual
  }

  it 'does not report collapsed directory contents as deleted' && {
    compare_status
  }

  it 'compares staged and worktree changes with a sparse index' && {
    printf 'staged\n' >>repo/included/file
    git -C repo add included/file
    printf 'unstaged\n' >>repo/included/file
    touch repo/included/untracked
    compare_status
    compare_status -- excluded
    "$exe_plumbing" -r repo status --format porcelain-v2 >actual
    git -C repo ls-files --sparse >sparse-entries
    expect_run $SUCCESSFULLY grep -Fx 'excluded/' sparse-entries
  }

  it 'distinguishes recreated tracked files from untracked files outside the cone' && {
    git -C repo config advice.sparseIndexExpanded false
    mkdir -p repo/excluded/nested
    touch repo/excluded/nested/untracked
    compare_status
    printf 'modified outside the cone\n' >repo/excluded/nested/file
    compare_status
    compare_status -- excluded/nested/file

    cp repo/.git/index index-before
    "$exe_plumbing" -r repo status --format porcelain-v2 >actual
    expect_run $SUCCESSFULLY cmp index-before repo/.git/index
  }
)

(with 'branch and stash headers in a SHA-256 repository'
  sandbox
  git init -q -b main --object-format=sha256 repo

  function compare_status() {
    git -C repo --no-optional-locks status --porcelain=v2 --branch --show-stash "$@" >expected
    "$exe_plumbing" --no-verbose -r repo status --no-write --format porcelain-v2 --branch --show-stash "$@" >actual
    expect_run $SUCCESSFULLY cmp expected actual
  }

  it 'prints the initial branch and full-width null object IDs' && {
    seq 30 >repo/file
    touch repo/empty
    git -C repo add file empty
    compare_status
    git -C repo commit -qm initial
  }

  it 'prints upstream counts and a stash header' && {
    git -C repo branch upstream
    git -C repo branch --set-upstream-to=upstream main > /dev/null
    git -C repo commit -q --allow-empty -m second
    printf 'stashed\n' >>repo/file
    git -C repo stash push -q
    compare_status
    compare_status -z
  }

  it 'identifies detached HEAD' && {
    git -C repo checkout -q --detach HEAD
    compare_status
  }

  it 'recognizes an empty file renamed to an intent-to-add path' && {
    mv repo/empty repo/empty-renamed
    git -C repo add -N empty-renamed
    compare_status
    expect_run $SUCCESSFULLY grep -F 'R100 empty-renamed' actual
    git -C repo reset -q -- empty-renamed
    mv repo/empty-renamed repo/empty
  }

  it 'reports a worktree rename with its source mode, object ID, and score' && {
    mv repo/file 'repo/new name'
    # Git detects the worktree rename when the destination is marked intent-to-add.
    git -C repo add -N 'new name'
    git -C repo --no-optional-locks status --porcelain=v2 >expected
    expect_run $SUCCESSFULLY grep -F '2 .R ' expected
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 >actual
    expect_run $SUCCESSFULLY cmp expected actual

    printf 'edited after moving\n' >>'repo/new name'
    git -C repo --no-optional-locks status --porcelain=v2 -uno >expected
    expect_run $SUCCESSFULLY grep -E ' R[5-9][0-9] ' expected
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 --untracked=no >actual
    expect_run $SUCCESSFULLY cmp expected actual

    git -C repo -c status.renames=false --no-optional-locks status --porcelain=v2 >expected
    "$exe_plumbing" -r repo -c status.renames=false status --no-write --format porcelain-v2 >actual
    expect_run $SUCCESSFULLY cmp expected actual

    git -C repo --no-optional-locks status --porcelain=v2 >expected
    git -C repo reset -q -- 'new name'
    "$exe_plumbing" -r repo status --no-write --format porcelain-v2 >actual
    expect_run $SUCCESSFULLY grep -F '? new name' actual
    "$exe_plumbing" --no-verbose -r repo status --no-write --format porcelain-v2 --index-worktree-renames >actual
    expect_run $SUCCESSFULLY cmp expected actual
  }
)
