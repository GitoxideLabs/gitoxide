# Must be sourced into the main journey test

title plumbing "${kind}"
snapshot="$snapshot/plumbing"

if test "$kind" != "small"; then
title "gix tracing"
(with "buffered traces on stderr"
  sandbox
  unset CLICOLOR CLICOLOR_FORCE FORCE_COLOR NO_COLOR

  # Pipe stderr to exercise terminal detection, keeping command output separate.
  # pipefail preserves the command's failure status through the capture pipeline.
  function capture-trace() (
    set -o pipefail
    "$exe_plumbing" "$@" 2>&1 >trace-out | cat >trace-err
  )

  expect_run $SUCCESSFULLY capture-trace env
  cp trace-out expected-out
  for trace in -t -tt -ttt -tttt; do
    case "$trace" in
      -t|-tt) span_marker='run [' ;;
      *) span_marker='run:' ;;
    esac
    it "$trace preserves stdout and emits plain spans without progress" && {
      expect_run $SUCCESSFULLY capture-trace "$trace" --no-verbose env
      expect_run $SUCCESSFULLY cmp expected-out trace-out
      expect_run $SUCCESSFULLY grep -Fq "$span_marker" trace-err
      expect_run $WITH_FAILURE grep -Fq $'\033' trace-err
    }
  done

  it "traces independently of verbose progress" && {
    expect_run $SUCCESSFULLY capture-trace -t --verbose env
    expect_run $SUCCESSFULLY cmp expected-out trace-out
    expect_run $SUCCESSFULLY grep -Fq 'run [' trace-err
  }

  it "flushes completed spans when a command fails" && {
    expect_run $WITH_FAILURE capture-trace -t --format json env
    expect_run $SUCCESSFULLY test ! -s trace-out
    expect_run $SUCCESSFULLY grep -Fq 'run [' trace-err
    expect_run $SUCCESSFULLY grep -Fq "JSON output isn't supported" trace-err
    expect_run $WITH_FAILURE grep -Fq $'\033' trace-err
  }

  it "traces completion generation without changing the generated script" && {
    expect_run $SUCCESSFULLY capture-trace completions --shell bash
    cp trace-out expected-completions
    expect_run $SUCCESSFULLY capture-trace -t completions --shell bash
    expect_run $SUCCESSFULLY cmp expected-completions trace-out
    expect_run $SUCCESSFULLY grep -Fq 'run [' trace-err
  }

  if test "$kind" = "max" || test "$kind" = "async"; then
    # Empty bare repos keep OPNR cheap; fresh databases give each case run IDs 1 and 2.
    mkdir corpus
    git init --bare -q corpus/one.git
    git init --bare -q corpus/two.git

    for threads in 1 2; do
      it "keeps corpus runs silent without tracing ($threads threads)" && {
        expect_run $SUCCESSFULLY capture-trace --no-verbose --threads "$threads" \
          corpus --db "corpus-$threads-off.db" --path corpus run --include-task OPNR
        expect_run $SUCCESSFULLY test ! -s trace-out
        expect_run $SUCCESSFULLY test ! -s trace-err
      }

      for trace in -t -tt -ttt -tttt; do
        it "$trace flushes both corpus run traces ($threads threads)" && {
          expect_run $SUCCESSFULLY capture-trace "$trace" --no-verbose --threads "$threads" \
            corpus --db "corpus-$threads$trace.db" --path corpus run --include-task OPNR
          expect_run $SUCCESSFULLY test ! -s trace-out
          for run_id in 1 2; do
            case "$trace" in
              -t|-tt) span_pattern="run \[.*run_id: $run_id$" ;;
              *) span_pattern="run\{run_id=$run_id\}:.*close" ;;
            esac
            expect_run $SUCCESSFULLY grep -Eq "$span_pattern" trace-err
          done
          expect_run $WITH_FAILURE grep -Fq $'\033' trace-err
        }
      done
    done
  fi
  
  it "keeps status worker spans under the command's root span" && {
    git init -q status-repo
    printf 'tracked\n' >status-repo/tracked
    git -C status-repo add tracked
    git -C status-repo commit -qm initial
    expect_run $SUCCESSFULLY capture-trace -tt --no-verbose -r status-repo status
    for span in gix::tree_index_status gix::index_worktree_status gix_status::index_as_worktree walk; do
      expect_run $SUCCESSFULLY grep -Fq "$span [" trace-err
    done
    expect_run $SUCCESSFULLY test "$(grep -Ec '^(INFO|DEBUG) +[[:alnum:]_].* \[' trace-err)" = 1
  }
)
fi

if test "$kind" != "small"; then
title "worktree cleanup"
(with "gix clean"
  sandbox
  git init -q repo
  git init -q repo/nested
  printf '/ignored\n/ignored-tree/\n' >repo/.gitignore
  touch repo/{tracked,untracked,ignored,nested/local}
  git -C repo add .gitignore tracked
  mkdir -p repo/{build,ignored-tree}
  touch repo/build/{drop,keep} repo/ignored-tree/drop

  it "previews cleanup and explains which paths are skipped" && {
    (cd repo && "$exe_plumbing" --no-verbose clean --debug) >preview 2>diagnostics
    expect_run $SUCCESSFULLY grep -Eq '^WOULD remove untracked[[:space:]]*$' preview
    expect_run $SUCCESSFULLY grep -Fq 'DBG: skipped repository at "nested"' diagnostics
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 directory - show with -d' diagnostics
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 repository - show with -r' diagnostics
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 expendable entry - show with -x' diagnostics
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 expendable directory - show with -x -d' diagnostics
    expect_exists repo/untracked
    expect_exists repo/build/drop
  }

  it "lists the remaining directory flag after ignored files are enabled" && {
    (cd repo && "$exe_plumbing" --no-verbose clean -x) >preview 2>diagnostics
    expect_run $SUCCESSFULLY grep -Eq '^WOULD remove ignored[[:space:]]' preview
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 2 directories - show with -d' diagnostics
    expect_exists repo/ignored-tree/drop
  }

  it "prints cleanup walk statistics last on stderr and keeps the preview on stdout" && {
    (cd repo && "$exe_plumbing" --no-verbose clean) >preview 2>diagnostics
    (cd repo && "$exe_plumbing" --no-verbose clean --statistics) >preview-with-stats 2>statistics
    expect_run $SUCCESSFULLY cmp preview preview-with-stats
    expect_run $SUCCESSFULLY grep -Fq 'Planned 1 removal in' statistics
    expect_run $SUCCESSFULLY grep -Eq 'read_dir_calls: [1-9]' statistics
    expect_run $SUCCESSFULLY grep -Fq 'traversal_root:' statistics
    expect_run $SUCCESSFULLY grep -Fq 'tried_pattern_files:' statistics
    (cd repo && "$exe_plumbing" --no-verbose clean --statistics) >combined 2>&1
    expect_run $SUCCESSFULLY awk '
      /^WOULD remove / { preview = NR }
      /^Skipped / { summary = NR }
      /^Planned / { stats = NR }
      END { exit !(preview && summary && preview < stats && summary < stats) }
    ' combined
  }

  it "executes the selected cleanup and preserves tracked and excluded paths" && {
    "$exe_plumbing" --no-verbose -r repo clean --execute -- untracked build/ ':(exclude)build/keep' >removed
    expect_run $SUCCESSFULLY grep -Eq '^removing build[/\\]drop[[:space:]]*$' removed
    expect_run $SUCCESSFULLY grep -Eq '^removing untracked[[:space:]]*$' removed
    expect_run $SUCCESSFULLY test ! -e repo/build/drop
    expect_run $SUCCESSFULLY test ! -e repo/untracked
    expect_exists repo/build/keep
    expect_exists repo/tracked
    expect_exists repo/ignored
    expect_exists repo/nested/local
  }

  it "reports flags for retained entries after execution" && {
    (cd repo && "$exe_plumbing" --no-verbose clean --execute) >removed 2>diagnostics
    expect_run $SUCCESSFULLY test ! -s removed
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 directory - show with -d' diagnostics
    expect_run $SUCCESSFULLY grep -Fq 'Skipped 1 expendable directory - show with -x -d' diagnostics
    expect_exists repo/build/keep
    expect_exists repo/ignored-tree/drop
  }
)
fi

title "gix-tempfile crate"
(when "testing 'gix-tempfile'"
  snapshot="$snapshot/gix-tempfile"
  sandbox
  manifest="$root/../gix-tempfile/Cargo.toml"
  ABORTED=143

  (when "running the example program to raise a signal with a tempfile present"
    it "fails as the process aborts" && {
      expect_run $ABORTED cargo run --manifest-path "$manifest" --features signals --example delete-tempfiles-on-sigterm
    }
    TEMPFILE="$(cargo run --manifest-path "$manifest" --features signals --example delete-tempfiles-on-sigterm 2>/dev/null || true)"
    it "outputs a tempfile with an expected name" && {
      expect_run $SUCCESSFULLY test "$TEMPFILE" = "tempfile.ext"
    }
    it "cleans up the tempfile '$TEMPFILE' it created" && {
      expect_run $WITH_FAILURE test -e "$TEMPFILE"
    }
  )

  (when "running the example program to help assure there cannot be deadlocks"
    ABORTED=134
    it "succeeds as it won't deadlock" && {
      expect_run $ABORTED cargo run --manifest-path "$manifest" --release --features signals --example try-deadlock-on-cleanup -- 1
    }
  )
)

title '`gix` crate'
(when "testing 'gix'"
  snapshot="$snapshot/gix"
  sandbox
  manifest="$root/../gix/Cargo.toml"
  ABORTED=143

  (when "running the example program to check order of signal handlers"
    it "fails as the process aborts" && {
      expect_run $ABORTED cargo run --manifest-path "$manifest" --no-default-features --features interrupt --example interrupt-handler-allows-graceful-shutdown
    }
    it "cleans up the tempfile it created" && {
      expect_run $WITH_FAILURE test -e "example-file.tmp"
    }
  )
  (when "running the example program to check reversibility of signal handlers"
    it "fails as the process aborts" && {
      expect_run $ABORTED cargo run --manifest-path "$manifest" --no-default-features --features interrupt --example reversible-interrupt-handlers
    }
  )
)

title "gix (with repository)"
(with "a git repository"
  snapshot="$snapshot/repository"

  title "gix editor"
  (sandbox
    git init -q
    touch first second
    printf '%s\n' '#!/bin/sh' \
      'test "$#" = 2 && test "$1" = first && test "$2" = second' >check-editor
    cp check-editor "check editor"
    chmod +x "check editor"

    it "launches the configured editor with all paths" && {
      expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c "core.editor=sh check-editor" editor first second
    }
    it "preserves shell execution for editor command strings" && {
      expect_run $SUCCESSFULLY env GIT_EDITOR='exec true' "$exe_plumbing" --no-verbose editor first second
    }
    it "launches an existing editor path with spaces directly" && {
      expect_run $SUCCESSFULLY env GIT_EDITOR="$PWD/check editor" "$exe_plumbing" --no-verbose editor first second
    }
    it "launches a trusted relative editor path from the repository directly" && {
      expect_run $SUCCESSFULLY env GIT_EDITOR='./check editor' "$exe_plumbing" --no-verbose editor first second
    }
    it "rejects an explicitly empty editor" && {
      expect_run $WITH_FAILURE env GIT_EDITOR= "$exe_plumbing" --no-verbose editor
    }
    it "honors the whitespace-padded no-op editor" && {
      expect_run $SUCCESSFULLY env 'GIT_EDITOR=: ' "$exe_plumbing" --no-verbose editor first second
    }
  )

  title "gix index"
  (with "the 'entries' sub-command"
    snapshot="$snapshot/index/entries"
    (sandbox
      git init -q

      # Keep the hostile names in the index only so this regression also works on
      # filesystems that reject terminal control characters in paths.
      empty_blob="$(git hash-object -w --stdin </dev/null)"
      ansi_path="$(printf 'ansi-\033[31mred\033[0m')"
      newline_path="$(printf 'line\nbreak')"
      git update-index --add --cacheinfo "100644,$empty_blob,$ansi_path"
      git update-index --add --cacheinfo "100644,$empty_blob,$newline_path"

      it "escapes repository-controlled paths in simple output" && {
        WITH_SNAPSHOT="$snapshot/control-characters-simple" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose index entries --no-attributes
      }
      it "escapes repository-controlled paths in rich output" && {
        WITH_SNAPSHOT="$snapshot/control-characters-rich" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose index entries --no-attributes --format rich
      }
    )
  )

  title "gix reset"
  (with "a repository with commits and changes"
    snapshot="$snapshot/reset"
    (sandbox
      git init -q
      git config user.email author@example.com
      git config user.name author
      echo one >file
      git add file
      git commit -q -m "first commit"
      echo two >file
      git add file
      git commit -q -m "second commit"
      echo three >file
      git add file
      echo four >file
      touch untracked

      it "resets the index to the target commit without touching the worktree (mixed)" && {
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset HEAD~1
        expect_equals "$(cat file)" "four"
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose is-changed
        expect_exists .git/ORIG_HEAD
      }
      it "resets index and worktree to the target commit (hard)" && {
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode hard HEAD
        expect_equals "$(cat file)" "one"
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose is-clean
        expect_run $SUCCESSFULLY test -e untracked
      }
      it "moves HEAD only, keeping index and worktree (soft)" && {
        echo three >file
        git add file
        git commit -q -m "third commit"
        echo four >file
        git add file
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode soft HEAD~1
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose is-changed
        expect_equals "$(cat file)" "four"
      }
      it "refuses a soft reset in the middle of a merge" && {
        git commit -q -am "third commit" || true
        git checkout -q -b side HEAD~1
        echo other >file
        git commit -q -am "side commit"
        git checkout -q -
        echo main >file
        git commit -q -am "main commit"
        git merge side >/dev/null 2>&1 || true
        expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose reset --mode soft HEAD
      }
      it "clears merge state with a hard reset" && {
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode hard HEAD
        expect_run $WITH_FAILURE test -e .git/MERGE_HEAD
        expect_run $WITH_FAILURE test -e .git/MERGE_MSG
        expect_run $WITH_FAILURE test -e .git/AUTO_MERGE
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose is-clean
      }
      it "refuses to reset while the index is locked, leaving the worktree alone" && {
        echo interrupted >file
        touch .git/index.lock
        expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose reset --mode hard HEAD
        expect_equals "$(cat file)" "interrupted"
        rm .git/index.lock
      }
      it "never deletes files through a symlinked directory" && {
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode hard HEAD
        mkdir sub
        echo gone >sub/file
        git add sub
        git commit -q -m "sub commit"
        rm -rf sub
        mkdir external
        echo precious >external/file
        ln -s external sub
        expect_run $SUCCESSFULLY test -f sub/file
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode hard HEAD~1
        expect_equals "$(cat external/file)" "precious"
      }
      it "refuses a soft reset on an unmerged cherry-pick and a hard reset clears it" && {
        git checkout -q -b picked
        echo picked >file
        git commit -q -am "picked commit"
        git checkout -q -
        echo ours >file
        git commit -q -am "ours commit"
        git cherry-pick picked >/dev/null 2>&1 || true
        expect_exists .git/CHERRY_PICK_HEAD
        expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose reset --mode soft HEAD
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose reset --mode hard HEAD
        expect_run $WITH_FAILURE test -e .git/CHERRY_PICK_HEAD
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose is-clean
      }
    )
  )

  title "gix exclude"
  (with "the 'query' sub-command"
    snapshot="$snapshot/exclude/query"
    (sandbox
      git init -q

      # An ignored directory with an indexed file must still expose untracked ignored children.
      mkdir -p src/bin other/bin
      printf 'bin/\nbuild/\n' >.gitignore
      printf 'fn main() {}\n' >src/bin/stub_gen.rs
      git add -f .gitignore src/bin/stub_gen.rs
      printf 'extra\n' >src/bin/extra.txt
      printf 'other\n' >other/bin/file.txt
      printf '%s\n' \
        src/bin \
        src/bin/ \
        src/bin/stub_gen.rs \
        src/bin/extra.txt \
        other/bin \
        other/bin/file.txt >paths

      it "handles tracked paths below ignored directories" && {
        WITH_SNAPSHOT="$snapshot/tracked-paths-below-ignored-directories" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query \
          src/bin src/bin/ src/bin/stub_gen.rs src/bin/extra.txt other/bin other/bin/file.txt
      }
      it "produces the same output for paths read from stdin" && {
        WITH_SNAPSHOT="$snapshot/same-paths-from-stdin" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query <paths
      }
      it "resolves stdin paths relative to the current directory" && {
        (
          cd src &&
          WITH_SNAPSHOT="$snapshot/stdin-paths-relative-to-cwd" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query \
            < <(printf 'bin/stub_gen.rs\nbin/extra.txt\n')
        )
      }
      it "doesn't show ignore patterns for tracked paths" && {
        WITH_SNAPSHOT="$snapshot/tracked-path-with-ignore-patterns" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query --show-ignore-patterns src/bin/stub_gen.rs
      }
      it "keeps positional output in input order" && {
        WITH_SNAPSHOT="$snapshot/positional-output-order" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query src/bin/stub_gen.rs other/bin/file.txt
      }
      it "preserves directory intent for missing paths" && {
        WITH_SNAPSHOT="$snapshot/missing-directory" \
        expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose exclude query build/
      }
    )
  )

  (small-repo-in-sandbox
    (with "the 'verify' sub-command"
      snapshot="$snapshot/verify"
      (with 'human output format'
        it "generates correct output" && {
          WITH_SNAPSHOT="$snapshot/success-format-human" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format human verify -s
        }
      )
      if test "$kind" = "max" || test "$kind" = "max-pure"; then
      (with "--format json"
        it "generates the correct output in JSON format" && {
          WITH_SNAPSHOT="$snapshot/success-format-json" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json verify --statistics
        }
      )
      fi
    )
  )

  title "gix diff"
  (with "the 'diff' sub-command"
    snapshot="$snapshot/diff"
    (small-repo-in-sandbox
      (with "'file', an index revspec, and an on-disk path"
        it "diffs the blob in the index against the file on disk" && {
          echo "an addition" >> b &&
          WITH_SNAPSHOT="$snapshot/file-index-vs-worktree" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose diff file :b b
        }
      )
    )
  )

  title "gix remote"
  (when "running 'remote'"
    snapshot="$snapshot/remote"
    title "gix remote refs"
    (with "the 'refs' subcommand"
      snapshot="$snapshot/refs"
      (small-repo-in-sandbox
        if [[ "$kind" != "small" ]]; then

        if [[ "$kind" != "async" ]]; then
        (with "file:// protocol"
          (with "version 1"
            it "generates the correct output" && {
              WITH_SNAPSHOT="$snapshot/file-v-any" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c protocol.version=1 remote -n .git refs
            }
          )
          (with "version 2"
            it "generates the correct output" && {
              WITH_SNAPSHOT="$snapshot/file-v-any" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c protocol.version=2  remote -n "$PWD" refs
            }
          )
          if test "$kind" = "max" || test "$kind" = "max-pure"; then
          (with "--format json"
            it "generates the correct output in JSON format" && {
              WITH_SNAPSHOT="$snapshot/file-v-any-json" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json remote -n . refs
            }
          )
          fi
        )
        fi

        # Use a wrapper to bind to an ephemeral port and only continue once the
        # daemon can serve a real Git request.
        (with "git:// protocol"
          launch-git-daemon
          (with "version 1"
            it "generates the correct output" && {
              WITH_SNAPSHOT="$snapshot/file-v-any" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --config protocol.version=1 remote --name "$git_daemon_url" refs
            }
          )
          (with "version 2"
            it "generates the correct output" && {
              WITH_SNAPSHOT="$snapshot/file-v-any" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c protocol.version=2 remote -n "$git_daemon_url" refs
            }
            if [[ "$kind" == "async" ]]; then
            it "keeps async progress alive while tracing" && {
              expect_run $SUCCESSFULLY bash -c \
                '"$1" -t -c protocol.version=2 remote -n "$2" refs >remote-out 2>remote-err' \
                -- "$exe_plumbing" "$git_daemon_url"
              expect_run $SUCCESSFULLY test -s remote-out
              expect_run $SUCCESSFULLY grep -Fq 'Connecting to' remote-err
              expect_run $SUCCESSFULLY grep -Fq 'run [' remote-err
            }
            fi
          )
        )
        if [[ "$kind" == "small" ]]; then
        (with "https:// protocol (in small builds)"
          it "fails as http is not compiled in" && {
            WITH_SNAPSHOT="$snapshot/fail-http-in-small" \
            expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose -c protocol.version=1 remote -n https://github.com/byron/gitoxide refs
          }
        )
        fi
        (on_ci
          if test "$kind" = "max" || test "$kind" = "max-pure"; then
          (with "https:// protocol"
            (with "version 1"
              it "generates the correct output" && {
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c protocol.version=1 remote -n https://github.com/byron/gitoxide refs
              }
            )
            (with "version 2"
              it "generates the correct output" && {
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose -c protocol.version=2 remote -n https://github.com/byron/gitoxide refs
              }
            )
          )
          fi
        )
        else
          it "fails as the CLI doesn't include networking in 'small' mode" && {
            WITH_SNAPSHOT="$snapshot/remote ref-list-no-networking-in-small-failure" \
            expect_run 2 "$exe_plumbing" --no-verbose -c protocol.version=1 remote -n .git refs
          }
        fi
      )
    )
  )
  if test "$kind" = "max" || test "$kind" = "max-pure"; then
  title "gix fetch"
  (when "running 'fetch'"
    snapshot="$snapshot/fetch"
    (with "a SHA-256 repository"
      (sandbox
        git init --object-format=sha256 -q remote
        (
          cd remote
          git checkout -q -b main
          echo first >file
          git add file
          git commit -q -m "first"
        )
        git clone -q "$PWD/remote" clone
        (
          cd remote
          echo second >file
          git commit -q -am "second"
        )

        it "fetches from origin" && {
          expect_run_sh $SUCCESSFULLY "cd clone && \"$exe_plumbing\" --no-verbose fetch"
        }
        it "updates the remote-tracking branch" && {
          expect_run_sh $SUCCESSFULLY 'test "$(git -C clone rev-parse refs/remotes/origin/main)" = "$(git -C remote rev-parse refs/heads/main)"'
        }
      )
    )
  )
  fi
)

title "gix attributes"
(with "gix attributes"
  (with "the 'validate-baseline' sub-command"
    (sandbox
      git init -q
      # Cover attribute inheritance, overrides, binary files, and ignore rules in a disposable repository.
      printf '%s\n' '*.txt text' '*.bin binary' 'nested/** custom=root' >.gitattributes
      printf '%s\n' '*.ignored' >.gitignore
      mkdir nested
      printf '%s\n' '*.txt -text custom=nested' >nested/.gitattributes
      printf 'text\n' >file.txt
      printf '\0binary\n' >file.bin
      printf 'nested\n' >nested/file.txt
      touch file.ignored
      git add .gitattributes .gitignore file.txt file.bin nested

      it "agrees with Git for fixture attributes and ignore rules" && {
        expect_run_sh_no_pipefail $SUCCESSFULLY "find . -path ./.git -prune -o -type f -print | sed 's|^./||' | $exe_plumbing --no-verbose attributes validate-baseline"
      }
    )
  )
)

title "gix commit-graph"
(when "running 'commit-graph'"
  snapshot="$snapshot/commit-graph"
  title "gix commit-graph verify"
  (with "the 'verify' sub-command"
    snapshot="$snapshot/verify"

    (small-repo-in-sandbox
      (with "a valid and complete commit-graph file"
        git commit-graph write --reachable
        (with "statistics"
          it "generates the correct output" && {
            WITH_SNAPSHOT="$snapshot/statistics-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose commit-graph verify -s
          }
        )
        if test "$kind" = "max" || test "$kind" = "max-pure"; then
        (with "statistics --format json"
          it "generates the correct output" && {
            WITH_SNAPSHOT="$snapshot/statistics-json-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json commit-graph verify -s
          }
        )
        fi
      )
    )
  )
)

(with "gix free"
  snapshot="$snapshot/no-repo"
  title "gix free commit-graph verify"
  (when "verifying standalone commit-graphs"
    for object_format in sha1 sha256; do
      (sandbox
        # Copy both graph layouts out of the repository so verification cannot infer its object format from it.
        git init --object-format="$object_format" -q repo
        (
          cd repo
          git -c commit.gpgsign=false commit --allow-empty -q -m "first"
          git commit-graph write --reachable
          cp -R .git/objects/info ../graph-info
          rm -f .git/objects/info/commit-graph
          git commit-graph write --reachable --split
          git -c commit.gpgsign=false commit --allow-empty -q -m "second"
          git commit-graph write --reachable --split=no-merge
          cp -R .git/objects/info ../split-graph-info
        )

        if test "$object_format" = sha1; then
          mismatched_format=sha256
        else
          mismatched_format=sha1
        fi
        for graph_path in graph-info graph-info/commit-graph split-graph-info split-graph-info/commit-graphs; do
          it "verifies $object_format at $graph_path with an explicit object format" && {
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --object-hash "$object_format" free commit-graph verify "$graph_path"
          }
          it "rejects $object_format at $graph_path when $mismatched_format is requested" && {
            expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose --object-hash "$mismatched_format" free commit-graph verify "$graph_path"
          }
        done

        it "does not hide a corrupt $object_format monolithic graph behind a valid split graph" && {
          printf 'invalid graph\n' >split-graph-info/commit-graph
          expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose --object-hash "$object_format" free commit-graph verify split-graph-info
        }
      )
    done
  )

  title "gix free pack"
  (when "running 'pack'"
    snapshot="$snapshot/pack"

    title "gix free pack receive"
    (with "the 'receive' sub-command"
      snapshot="$snapshot/receive"
      (small-repo-in-sandbox
        if [[ "$kind" != 'small' ]]; then

        if [[ "$kind" != 'async' ]]; then
        (with "file:// protocol"
          (with "version 1"
            (with "NO output directory"
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-no-output" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 .git
              }
            )
            (with "output directory"
              mkdir out
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-with-output" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 .git out/
              }
              it "creates an index and a pack in the output directory" && {
                WITH_SNAPSHOT="$snapshot/ls-in-output-dir" \
                expect_run $SUCCESSFULLY ls out/
              }
              (with "--write-refs set"
                it "generates the correct output" && {
                  WITH_SNAPSHOT="$snapshot/file-v-any-with-output" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 --refs-directory out/all-refs .git out/
                }
                it "writes references into the refs folder of the output directory" && {
                  expect_snapshot "$snapshot/repo-refs" out/all-refs
                }
              )
              rm -Rf out
            )
            if test "$kind" = "max" || test "$kind" = "max-pure"; then
            (with "--format json"
              it "generates the correct output in JSON format" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-no-output-json" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json free pack receive --protocol 1 .git
              }
            )
            fi
          )
          (with "version 2"
            (with "NO output directory"
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-no-output-p2" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 2 .git
              }
            )
            (with "output directory"
              mkdir out/
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-with-output-p2" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive .git out/
              }
              it "creates an index and a pack in the output directory" && {
                WITH_SNAPSHOT="$snapshot/ls-in-output-dir" \
                expect_run $SUCCESSFULLY ls out/
              }
              rm -Rf out
            )
            if test "$kind" = "max" || test "$kind" = "max-pure"; then
            (with "--format json"
              it "generates the correct output in JSON format" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-no-output-json-p2" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json free pack receive --protocol 2 .git
              }
            )
            fi
          )
        )
        fi
        (with "git:// protocol"
          launch-git-daemon
          (with "version 1"
            (with "NO output directory"
              (with "no wanted refs"
                it "generates the correct output" && {
                  WITH_SNAPSHOT="$snapshot/file-v-any-no-output" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 "$git_daemon_url"
                }
              )
              (with "wanted refs"
                it "generates the correct output" && {
                  WITH_SNAPSHOT="$snapshot/file-v-any-no-output-wanted-ref-p1" \
                  expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose free pack receive -p 1 "$git_daemon_url" -r =refs/heads/main
                }
              )
            )
            (with "output directory"
              mkdir out
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-with-output" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 "$git_daemon_url" out/
              }
            )
          )
          (with "version 2"
            (with "NO output directory"
              (with "NO wanted refs"
                it "generates the correct output" && {
                  WITH_SNAPSHOT="$snapshot/file-v-any-no-output-p2" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 2 "$git_daemon_url"
                }
              )
              (with "wanted refs"
                it "generates the correct output" && {
                  WITH_SNAPSHOT="$snapshot/file-v-any-no-output-single-ref" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 2 "$git_daemon_url" -r refs/heads/main
                }
                (when "ref does not exist"
                  it "fails with a detailed error message including what the server said" && {
                    WITH_SNAPSHOT="$snapshot/file-v-any-no-output-non-existing-single-ref" \
                    expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose free pack receive -p 2 "$git_daemon_url" -r refs/heads/does-not-exist
                  }
                )
              )
            )
            (with "output directory"
              it "generates the correct output" && {
                WITH_SNAPSHOT="$snapshot/file-v-any-with-output-p2" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive "$git_daemon_url" out/
              }
            )
          )
        )
        (on_ci
          if test "$kind" = "max" || test "$kind" = "max-pure"; then
          (with "https:// protocol"
            (with "version 1"
              it "works" && {
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 1 https://github.com/byron/gitoxide
              }
            )
            (with "version 2"
              it "works" && {
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack receive -p 2 https://github.com/byron/gitoxide
              }
            )
          )
          (with "an ambiguous ssh username which could be mistaken for an argument"
            snapshot="$snapshot/fail-ambiguous-username"
            (with "explicit ssh (true url with scheme)"
              it "fails without trying to pass it to command-line programs" && {
                WITH_SNAPSHOT="$snapshot/explicit-ssh" \
                expect_run $WITH_FAILURE "$exe_plumbing" free pack receive 'ssh://-Fconfigfile@foo/bar'
              }
            )
            (with "implicit ssh (special syntax with no scheme)"
              it "fails without trying to pass it to command-line programs" && {
                WITH_SNAPSHOT="$snapshot/implicit-ssh" \
                expect_run $WITH_FAILURE "$exe_plumbing" free pack receive -- '-Fconfigfile@foo:bar/baz'
              }
            )
          )
          (with "an ambiguous ssh host which could be mistaken for an argument"
              it "fails without trying to pass it to command-line programs" && {
                WITH_SNAPSHOT="$snapshot/fail-ambiguous-host" \
                expect_run $WITH_FAILURE "$exe_plumbing" free pack receive 'ssh://-oProxyCommand=open$IFS-aCalculator/foo'
              }
          )
          (with "an ambiguous ssh path which could be mistaken for an argument"
              it "fails without trying to pass it to command-line programs" && {
                WITH_SNAPSHOT="$snapshot/fail-ambiguous-path" \
                expect_run $WITH_FAILURE "$exe_plumbing" free pack receive 'git@foo:-oProxyCommand=open$IFS-aCalculator/bar'
              }
          )
          fi
        )
        elif [[ "$kind" = "small" ]]; then
          it "fails as the CLI doesn't have networking in 'small' mode" && {
            WITH_SNAPSHOT="$snapshot/pack receive-no-networking-in-small-failure" \
            expect_run 2 "$exe_plumbing" --no-verbose free pack receive -p 1 .git
          }
        fi
      )
    )
    if test "$kind" = "max" || test "$kind" = "max-pure"; then
    (with "the 'clone' sub-command"
        snapshot="$snapshot/clone"
        (with "a SHA-256 remote"
          (sandbox
            git init --object-format=sha256 -q remote
            (
              cd remote
              git checkout -q -b main
              echo first >file
              git add file
              git commit -q -m "first"
            )

            it "adopts the remote object format" && {
              expect_run $SUCCESSFULLY "$exe_plumbing" clone "$PWD/remote" clone
            }
            it "persists the adopted object format" && {
              expect_run_sh $SUCCESSFULLY 'test "$(git -C clone config --get extensions.objectformat)" = sha256'
            }
            it "persists the origin remote" && {
              expect_run_sh $SUCCESSFULLY 'test -n "$(git -C clone config --get remote.origin.url)"'
            }
            it "records the remote default as a symbolic tracking reference" && {
              expect_run_sh $SUCCESSFULLY 'test "$(git -C clone symbolic-ref refs/remotes/origin/HEAD)" = refs/remotes/origin/main'
              expect_run_sh $SUCCESSFULLY 'test "$(git -C clone rev-parse refs/remotes/origin/HEAD)" = "$(git -C remote rev-parse HEAD)"'
            }
            it "prints the initial bare mapping without persisting it" && {
              function clone-bare() {
                "$exe_plumbing" --no-verbose clone --bare "$PWD/remote" bare >bare-output
              }
              expect_run $SUCCESSFULLY clone-bare
              expect_run $SUCCESSFULLY grep -Fq '+refs/heads/*:refs/heads/*' bare-output
              expect_run_sh $SUCCESSFULLY 'test "$(git -C bare rev-parse refs/heads/main)" = "$(git -C remote rev-parse HEAD)"'
              expect_run_sh $SUCCESSFULLY 'test "$(git -C bare for-each-ref --format="%(refname)" refs/remotes)" = ""'
              expect_run_sh $SUCCESSFULLY 'test "$(git -C bare config --get-all remote.origin.fetch)" = ""'
              expect_run_sh $SUCCESSFULLY 'test "$(git -C bare config --get branch.main.remote)" = ""'
            }
          )
        )
        (with "an ambiguous ssh username which could be mistaken for an argument"
          snapshot="$snapshot/fail-ambiguous-username"
          (with "explicit ssh (true url with scheme)"
            it "fails without trying to pass it to command-line programs" && {
              WITH_SNAPSHOT="$snapshot/explicit-ssh" \
              expect_run $WITH_FAILURE "$exe_plumbing" clone 'ssh://-Fconfigfile@foo/bar'
            }
          )
          (with "implicit ssh (special syntax with no scheme)"
            it "fails without trying to pass it to command-line programs" && {
              WITH_SNAPSHOT="$snapshot/implicit-ssh" \
              expect_run $WITH_FAILURE "$exe_plumbing" clone -- '-Fconfigfile@foo:bar/baz'
            }
          )
        )
        (with "an ambiguous ssh host which could be mistaken for an argument"
            it "fails without trying to pass it to command-line programs" && {
              WITH_SNAPSHOT="$snapshot/fail-ambiguous-host" \
              expect_run $WITH_FAILURE "$exe_plumbing" clone 'ssh://-oProxyCommand=open$IFS-aCalculator/foo'
            }
        )
        (with "an ambiguous ssh path which could be mistaken for an argument"
            it "fails without trying to pass it to command-line programs" && {
              WITH_SNAPSHOT="$snapshot/fail-ambiguous-path" \
              expect_run $WITH_FAILURE "$exe_plumbing" clone 'git@foo:-oProxyCommand=open$IFS-aCalculator/bar'
            }
        )
    )
    fi
    (with "the 'index' sub-command"
      snapshot="$snapshot/index"
      title "gix free pack index create"
      (with "the 'create' sub-command"
        snapshot="$snapshot/create"
        PACK_FILE="$fixtures/packs/pack-11fdfa9e156ab73caae3b6da867192221f2089c2.pack"
        (with "a valid and complete pack file"
          (with "NO output directory specified"
            (with "pack file passed as file"
              it "generates an index into a sink and outputs pack and index information" && {
                WITH_SNAPSHOT="$snapshot/no-output-dir-success" \
                expect_run $SUCCESSFULLY "$exe_plumbing" free pack index create -p "$PACK_FILE"
              }
            )
            (with "pack file passed from stdin"
              it "generates an index into a sink and outputs pack and index information" && {
                WITH_SNAPSHOT="$snapshot/no-output-dir-success" \
                expect_run $SUCCESSFULLY "$exe_plumbing" free pack index create < "$PACK_FILE"
              }
              if test "$kind" = "max" || test "$kind" = "max-pure"; then
              (with "--format json"
                it "generates the index into a sink and outputs information as JSON" && {
                  WITH_SNAPSHOT="$snapshot/no-output-dir-as-json-success" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --format json free pack index create < "$PACK_FILE"
                }
              )
              fi
            )
          )
          (sandbox
            (with "with an output directory specified"
              it "generates an index and outputs information" && {
                WITH_SNAPSHOT="$snapshot/output-dir-success" \
                expect_run $SUCCESSFULLY "$exe_plumbing" free pack index create -p "$PACK_FILE" "$PWD"
              }
              it "writes the index and pack into the directory (they have the same names, different suffixes)" && {
                WITH_SNAPSHOT="$snapshot/output-dir-content" \
                expect_run $SUCCESSFULLY ls
              }
            )
          )
        )
        (with "'restore' iteration mode"
          (sandbox
            cp "${PACK_FILE}" .
            PACK_FILE="${PACK_FILE##*/}"
            "$jtt" mess-in-the-middle "${PACK_FILE}"

            it "generates an index and outputs information (instead of failing)" && {
              WITH_SNAPSHOT="$snapshot/output-dir-restore-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" free pack index create -i restore -p "$PACK_FILE" "$PWD"
            }

            if test "$kind" = "max" || test "$kind" = "max-pure"; then
            (with "--format json and the very same output directory"
              it "generates the index, overwriting existing files, and outputs information as JSON" && {
                WITH_SNAPSHOT="$snapshot/output-dir-restore-as-json-success" \
                SNAPSHOT_FILTER=remove-paths \
                expect_run $SUCCESSFULLY "$exe_plumbing" --format json free pack index create -i restore $PWD < "$PACK_FILE"
              }
            )
            fi
          )
        )
      )
    )

    title "gix free pack multi-index"
    (with "the 'multi-index' sub-command"
        snapshot="$snapshot/multi-index"
        title "gix free pack multi-index create"
        (with "the 'create' sub-command"
            snapshot="$snapshot/create"
            (with 'multiple pack indices'
              (sandbox
                it "creates a multi-index successfully" && {
                  expect_run $SUCCESSFULLY "$exe_plumbing" free pack multi-index -i multi-pack-index create $fixtures/packs/pack-*.idx
                }
              )
            )
        )
    )

    title "gix free pack explode"
    (with "the 'explode' sub-command"
      snapshot="$snapshot/explode"
      PACK_FILE="$fixtures/packs/pack-11fdfa9e156ab73caae3b6da867192221f2089c2"
      (with "no objects directory specified"
        it "explodes the pack successfully and with desired output" && {
          WITH_SNAPSHOT="$snapshot/to-sink-success" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose no-repo pack explode "${PACK_FILE}.idx"
        }

        (when "using the --delete-pack flag"
          (sandbox
            (with "a valid pack"
              cp "${PACK_FILE}".idx "${PACK_FILE}".pack .
              PACK_FILE="${PACK_FILE##*/}"
              it "explodes the pack successfully and deletes the original pack and index" && {
                WITH_SNAPSHOT="$snapshot/to-sink-delete-pack-success" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack explode --check skip-file-checksum --delete-pack "${PACK_FILE}.pack"
              }
              it "removes the original files" && {
                expect_run $WITH_FAILURE test -e "${PACK_FILE}".pack
                expect_run $WITH_FAILURE test -e "${PACK_FILE}".idx
              }
            )
            (with "a pack file that is invalid somewhere"
              cp ${PACK_FILE}.idx ${PACK_FILE}.pack .
              PACK_FILE="${PACK_FILE##*/}"
              "$jtt" mess-in-the-middle "${PACK_FILE}".pack

              (with "and all safety checks"
                it "does not explode the file at all" && {
                  WITH_SNAPSHOT="$snapshot/broken-delete-pack-to-sink-failure" \
                  expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose free pack explode --sink-compress --check all --delete-pack "${PACK_FILE}.pack"
                }

                it "did not touch index or pack file" && {
                  expect_exists "${PACK_FILE}".pack
                  expect_exists "${PACK_FILE}".idx
                }
              )

              (with "and no safety checks at all (and an output directory)"
                it "does explode the file" && {
                  WITH_SNAPSHOT="$snapshot/broken-delete-pack-to-sink-skip-checks-success" \
                  expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack explode --verify --check skip-file-and-object-checksum-and-no-abort-on-decode \
                                            --delete-pack "${PACK_FILE}.pack" .
                }

                it "removes the original files" && {
                  expect_run $WITH_FAILURE test -e "${PACK_FILE}".pack
                  expect_run $WITH_FAILURE test -e "${PACK_FILE}".idx
                }

                it "creates all pack objects, but the broken ones" && {
                  WITH_SNAPSHOT="$snapshot/broken-with-objects-dir-skip-checks-success-tree" \
                  expect_run_sh $SUCCESSFULLY 'find . -type f | sort'
                }
              )
            )
          )
        )
      )
      (with "a non-existing directory specified"
        it "fails with a helpful error message" && {
          WITH_SNAPSHOT="$snapshot/missing-objects-dir-fail" \
          expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose free pack explode -c skip-file-and-object-checksum "${PACK_FILE}.idx" does-not-exist
        }
      )
      (with "an existing directory specified"
        (sandbox
          it "succeeds" && {
            WITH_SNAPSHOT="$snapshot/with-objects-dir-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack explode -c skip-file-and-object-checksum-and-no-abort-on-decode \
                                                     "${PACK_FILE}.pack" .
          }

          it "creates all pack objects" && {
            WITH_SNAPSHOT="$snapshot/with-objects-dir-success-tree" \
            expect_run_sh $SUCCESSFULLY 'find . -type f | sort'
          }
        )
      )
    )

    title "gix free pack verify"
    (with "the 'verify' sub-command"
      snapshot="$snapshot/verify"
      (with "a valid pack file"
        PACK_FILE="$fixtures/packs/pack-11fdfa9e156ab73caae3b6da867192221f2089c2.pack"
        it "verifies the pack successfully and with desired output" && {
          WITH_SNAPSHOT="$snapshot/success" \
          expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify "$PACK_FILE"
        }
      )
      (with "a valid pack INDEX file"
        MULTI_PACK_INDEX="$fixtures/packs/pack-11fdfa9e156ab73caae3b6da867192221f2089c2.idx"
        (with "no statistics"
          it "verifies the pack index successfully and with desired output" && {
            WITH_SNAPSHOT="$snapshot/index-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify "$MULTI_PACK_INDEX"
          }
        )
        (with "statistics"
          it "verifies the pack index successfully and with desired output" && {
            WITH_SNAPSHOT="$snapshot/index-with-statistics-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --statistics "$MULTI_PACK_INDEX"
          }

          (with "and the less-memory algorithm"
            it "verifies the pack index successfully and with desired output" && {
              WITH_SNAPSHOT="$snapshot/index-with-statistics-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --algorithm less-memory --statistics "$MULTI_PACK_INDEX"
            }
          )
        )
        (with "decode"
          it "verifies the pack index successfully and with desired output, and decodes all objects" && {
            WITH_SNAPSHOT="$snapshot/index-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose  free pack verify --algorithm less-memory --decode "$MULTI_PACK_INDEX"
          }
        )
        (with "re-encode"
          it "verifies the pack index successfully and with desired output, and re-encodes all objects" && {
            WITH_SNAPSHOT="$snapshot/index-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --algorithm less-time --re-encode "$MULTI_PACK_INDEX"
          }
        )
        if test "$kind" = "max" || test "$kind" = "max-pure"; then
        (with "statistics (JSON)"
          it "verifies the pack index successfully and with desired output" && {
            WITH_SNAPSHOT="$snapshot/index-with-statistics-json-success" \
            expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json --threads 1 free pack verify --statistics "$MULTI_PACK_INDEX"
          }
        )
        fi
      )
      (with "a valid multi-pack index"
        snapshot="$snapshot/multi-index"
        (sandbox
          MULTI_PACK_INDEX=multi-pack-index
          cp $fixtures/packs/pack-* .
          $exe_plumbing free pack multi-index -i $MULTI_PACK_INDEX create *.idx

          (when "using fast validation via 'pack multi-index verify'"
            it "verifies the pack index successfully and with desired output" && {
              WITH_SNAPSHOT="$snapshot/fast-index-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack multi-index -i "$MULTI_PACK_INDEX" verify
            }
          )

          (with "no statistics"
            it "verifies the pack index successfully and with desired output" && {
              WITH_SNAPSHOT="$snapshot/index-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify "$MULTI_PACK_INDEX"
            }
          )
          (with "statistics"
            it "verifies the pack index successfully and with desired output" && {
              WITH_SNAPSHOT="$snapshot/index-with-statistics-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --statistics "$MULTI_PACK_INDEX"
            }

            (with "and the less-memory algorithm"
              it "verifies the pack index successfully and with desired output" && {
                WITH_SNAPSHOT="$snapshot/index-with-statistics-success" \
                expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --algorithm less-memory --statistics "$MULTI_PACK_INDEX"
              }
            )
          )
          (with "decode"
            it "verifies the pack index successfully and with desired output, and decodes all objects" && {
              WITH_SNAPSHOT="$snapshot/index-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --algorithm less-memory --decode "$MULTI_PACK_INDEX"
            }
          )
          (with "re-encode"
            it "verifies the pack index successfully and with desired output, and re-encodes all objects" && {
              WITH_SNAPSHOT="$snapshot/index-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose free pack verify --algorithm less-time --re-encode "$MULTI_PACK_INDEX"
            }
          )
          if test "$kind" = "max" || test "$kind" = "max-pure"; then
          (with "statistics (JSON)"
            it "verifies the pack index successfully and with desired output" && {
              WITH_SNAPSHOT="$snapshot/index-with-statistics-json-success" \
              expect_run $SUCCESSFULLY "$exe_plumbing" --no-verbose --format json --threads 1 free pack verify --statistics "$MULTI_PACK_INDEX"
            }
          )
          fi
        )
      )
      (sandbox
        (with "an INvalid pack INDEX file"
          MULTI_PACK_INDEX="$fixtures/packs/pack-11fdfa9e156ab73caae3b6da867192221f2089c2.idx"
          cp $MULTI_PACK_INDEX index.idx
          echo $'\0' >> index.idx
          it "fails to verify the pack index and with desired output" && {
            WITH_SNAPSHOT="$snapshot/index-failure" \
            expect_run $WITH_FAILURE "$exe_plumbing" --no-verbose free pack verify index.idx
          }
        )
      )
    )
  )
)
