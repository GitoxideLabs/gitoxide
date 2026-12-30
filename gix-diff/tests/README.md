## Diff syntax

`make_builtin_diff.sh` tests syntax selection and default headings. `make_syntax_baseline.sh`
checks the patterns themselves against the installed Git, without a Git source checkout.
It compares complete hunk headers and the exact removed and added byte spans from
`git diff -U1 --word-diff=porcelain`. Either feature can be tested alone.

```shell
cargo test -p gix-diff --features blob-hunk-header,blob-word-diff --test diff syntax_baseline -- --nocapture
```

To exercise a pattern, add a `sample` with the syntax name, a heading, a lookalike to skip,
and the text before and after an edit. Repeating a syntax adds another hunk. Git supplies the
expected output. Git 2.36 covers the base set; Bash's revised patterns and INI require 2.50,
R requires 2.51, and Swift requires 2.56 for all 28 syntaxes. `--nocapture` shows skipped cases.

To also run Git's own language fixtures, point `GIX_DIFF_GIT_TESTS` at an absolute path to
Git's `t/` directory (tested with `b8df996a24`):

```shell
GIX_DIFF_GIT_TESTS=/path/to/git/t cargo test -p gix-diff --features blob-hunk-header,blob-word-diff --test diff blob::syntax::upstream -- --ignored
```

These tests only read the fixture files. `t4018` checks for `RIGHT` in hunk headers after replacing
`ChangeMe`, including the default matcher in `README` but excluding the three custom config patterns.
`t4034` compares the exact sequence of removed and added byte spans (including whitespace between
words) with the red and green highlights in each language's `expect` file.

## Rename and copy detection

The built-in rename baseline generates before/after trees in an isolated fixture and compares the public
tracker's event kinds, source/destination paths and integer similarity percentages with `git diff-tree`.
It sorts records, so it checks matching decisions rather than callback order. Private scoring tests cover
the full-precision arithmetic. Cases cover exact-match ranking and its candidate cap, unique basenames,
the four-candidate matrix (including below-threshold candidates that affect tie order), byte-span scoring
for text and binary files, copy sources, thresholds and limits. Separate tree/index Git baselines verify
original copy-source IDs, modes and indices, and that directory inference follows completed file matches.
No developer checkout is used as a test repository.

```shell
GIX_TEST_IGNORE_ARCHIVES=1 cargo test -p gix-diff --test diff rewrites::git_baseline
GIX_TEST_IGNORE_ARCHIVES=1 GIX_TEST_FIXTURE_HASH=sha256 cargo test -p gix-diff
```

Git versions predating its unterminated-span fix skip that one live comparison; the private scoring tests
always check the corrected behavior. Cancellation and separate rename/copy thresholds are tested as
extensions of the tracker API. Directory inference and its cancellation are tested through tree diffs;
the generic tracker accepts only leaves and applies `track_empty` independently of directory membership.

Rewrite events retain optional IDs: unavailable IDs cannot match exactly, but present worktree content can match by similarity.
They report `similarity: Option<rewrites::Similarity>` without computing line diffs. The score
retains Git's integer precision; `percentage()` returns the truncated percentage used by Git. `None` means
an identity match or inferred directory rename, while an inexact match can also score 100%.
Callers that need line counts can request them with `gix`'s `change.diff(&mut cache)?.line_counts()`;
the returned `DiffLineStats` contains line counts only and follows normal blob-diff size limits.

Rewrite benchmarks check exact renames, duplicate content, similarity with and without matching basenames,
binary edits and copy reuse. Tree-diff scenarios cover new and existing destination directories, modifications
with and without rewrite tracking, one directory rename amid unrelated modifications, and many-file directory
rename inference. Modified-directory cases expose metadata overhead, including during rename inference;
disabling rewrite tracking provides a control. Scenarios use 128, 1,024 or 4,096 files or directories,
assert expected matches and callback counts, and exclude fixture construction from timing.

For before/after tree-diff comparisons, keep benchmark sources identical and run on each implementation respectively:

```shell
cargo bench -p gix-diff --bench rewrite-tracker -- tree-diff/ --save-baseline before
cargo bench -p gix-diff --bench rewrite-tracker -- tree-diff/ --baseline before
```

Use `--test` instead of the baseline option to check the scenario assertions without timing them.
Omit `tree-diff/` to include the file-tracker benchmarks too.

## Running the diff-slider tests

The tests compare `gix-diff` with Git using data produced by
[diff-slider-tools](https://github.com/mhagger/diff-slider-tools). The commands below don't create or discover
a corpus: they require a `.sliders` file and its corresponding Git repository.

### Prepare the corpus once

From a [diff-slider-tools](https://github.com/mhagger/diff-slider-tools) checkout:

```shell
repo=gitoxide
echo https://github.com/GitoxideLabs/gitoxide >"corpus/$repo.info"
./get-corpus "$repo"
git -C "corpus/$repo.git" log --min-parents=1 --max-parents=1 --format='%P..%H' HEAD |
  ./enumerate-sliders --repo="$repo" >"corpus/$repo.sliders"

export SLIDERS_FILE="$PWD/corpus/$repo.sliders"
export SLIDER_REPOSITORY="$PWD/corpus/$repo.git"
```

`get-corpus` reads `corpus/gitoxide.info` and creates `corpus/gitoxide.git`. `enumerate-sliders` then reads that
repository and creates `corpus/gitoxide.sliders`.

Optionally, see the complete
[upstream corpus instructions](https://github.com/mhagger/diff-slider-tools/blob/b59ed13d7a2a6cfe14a8f79d434b6221cc8b04dd/README.md?plain=1#L122-L146)
for other repositories or commit ranges.

If the corpus already exists, only set its explicit paths:

```shell
export SLIDERS_FILE=/path/to/diff-slider-tools/corpus/gitoxide.sliders
export SLIDER_REPOSITORY=/path/to/diff-slider-tools/corpus/gitoxide.git
```

Then run these two commands from the `gitoxide` root:

```shell
cargo run --package internal-tools -- create-diff-cases \
  --count 2024 \
  --sliders-file "$SLIDERS_FILE" \
  --worktree-dir "$SLIDER_REPOSITORY" \
  --destination-dir gix-diff/tests/fixtures/

cargo test -p gix-diff slider::baseline -- --nocapture
```

`--count` limits how many slider records are read; lower it for a quicker run. With the current `gitoxide`
corpus, `--count 2024` produces 3,094 cases after duplicate blob pairs are removed.

The default report prints all mismatch categories without failing. Set `GIX_DIFF_SLIDER_STRICT=1` to require a
non-empty external baseline and fail on any mismatch. The small built-in baseline always runs strictly.

### Inspect one case

Copy a primary baseline filename from the report and select it explicitly:

```shell
GIX_DIFF_SLIDER_CASE='<old>-<new>.myers.baseline' \
  cargo test -p gix-diff --test diff blob::slider::baseline -- --exact --nocapture
```

The selector must match the complete filename, including the algorithm and `.baseline` suffix.
Inspection replaces the aggregate report with a `StrComparison` between the two
unified diffs: Gitoxide with slider heuristics on the left and Git with the indent heuristic on the right.
Matching output is reported explicitly. A mismatch doesn't fail inspection; an empty, missing,
or ambiguous selection does.

`GIX_DIFF_SLIDER_CASE` cannot be combined with `GIX_DIFF_SLIDER_STRICT`. Only the selected external case is loaded and
diffed when `GIX_DIFF_SLIDER_CASE` is given.
