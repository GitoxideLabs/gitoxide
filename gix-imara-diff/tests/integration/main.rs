use std::fmt::Write;
use std::mem::swap;
use std::path::Path;

use expect_test::expect;
// use git::bstr::BStr;
// use git_repository as git;

use gix_imara_diff::BasicLineDiffPrinter;
use gix_imara_diff::InternedInput;
use gix_imara_diff::sources::words;
use gix_imara_diff::{Algorithm, Diff, UnifiedDiffConfig};

const ALL_ALGORITHMS: [Algorithm; 2] = [Algorithm::Histogram, Algorithm::Myers];

mod fuzzed {
    use std::time::{Duration, Instant};

    use arbitrary::Arbitrary;
    use gix_imara_diff::{Algorithm, Diff, InternedInput};

    #[derive(Debug, Arbitrary)]
    struct ComprehensiveDiffInput<'a> {
        before: &'a [u8],
        before_str: &'a str,
        after: &'a [u8],
        after_str: &'a str,
    }

    fn run_comprehensive_diff_fuzz_case(
        ComprehensiveDiffInput {
            before,
            before_str,
            after,
            after_str,
        }: ComprehensiveDiffInput<'_>,
    ) {
        let mut input = InternedInput::new(before, after);

        for algorithm in [Algorithm::Histogram, Algorithm::Myers, Algorithm::MyersMinimal] {
            // Keep quadratic minimal diffs within the fuzz timeout.
            if algorithm == Algorithm::MyersMinimal {
                input.before.truncate(512);
                input.after.truncate(512);
            }
            let mut diff = Diff::compute(algorithm, &input);

            let _ = diff.count_additions();
            let _ = diff.count_removals();

            for hunk in diff.hunks() {
                let _ = hunk.is_pure_insertion();
                let _ = hunk.is_pure_removal();
                let _ = hunk.invert();
            }

            diff.postprocess_no_heuristic(&input);
            diff.postprocess_lines(&input);
        }

        let input = InternedInput::new(before_str, after_str);
        let mut word_input = InternedInput::default();
        let mut word_diff = Diff::default();

        let diff = Diff::compute(Algorithm::Myers, &input);
        for hunk in diff.hunks() {
            hunk.latin_word_diff(&input, &mut word_input, &mut word_diff);
        }
    }

    #[test]
    fn timeout_regression() {
        let input = ComprehensiveDiffInput::arbitrary(&mut arbitrary::Unstructured::new(include_bytes!(
            "../fixtures/clusterfuzz-testcase-minimized-gix-imara-diff-comprehensive_diff-6497314075377664"
        )))
        .expect("testcase matches the historical fuzz target input layout");

        let start = Instant::now();
        run_comprehensive_diff_fuzz_case(input);
        let elapsed = start.elapsed();

        let expected = Duration::from_secs(3);
        assert!(
            elapsed < expected,
            "clusterfuzz regression took {elapsed:?}, expected less than {expected:?}"
        );
    }
}

#[test]
fn words_tokenizer() {
    let text = "Hello,  imara!\n (foo-bar_baz)";
    let tokens = words(text).collect::<Vec<_>>();
    assert_eq!(
        tokens,
        vec![
            "Hello", ",", "  ", "imara", "!", "\n", " ", "(", "foo", "-", "bar_baz", ")"
        ]
    );
}

#[test]
fn replace() {
    let before = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
    println!("hello world")
}
"#;

    let after = r#"const TEST: i32 = 0;
fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
    println!("hello world");
    println!("hello foo {TEST}");
}

"#;
    let input = InternedInput::new(before, after);
    for algorithm in ALL_ALGORITHMS {
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        expect![[r#"
            @@ -1,5 +1,8 @@
            +const TEST: i32 = 0;
             fn foo() -> Bar{
                 let mut foo = 2.0;
                 foo *= 100 / 2;
            -    println!("hello world")
            +    println!("hello world");
            +    println!("hello foo {TEST}");
             }
            +
        "#]]
        .assert_eq(
            &diff
                .unified_diff(
                    &BasicLineDiffPrinter(&input.interner),
                    UnifiedDiffConfig::default(),
                    &input,
                )
                .to_string(),
        );
    }
}

#[test]
fn identical_files() {
    let file = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
}"#;

    for algorithm in ALL_ALGORITHMS {
        let input = InternedInput::new(file, file);
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        assert_eq!(
            diff.unified_diff(
                &BasicLineDiffPrinter(&input.interner),
                UnifiedDiffConfig::default(),
                &input,
            )
            .to_string(),
            ""
        );
    }
}

#[test]
fn simple_insert() {
    let before = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
}"#;

    let after = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
    println("hello world")
}"#;

    let mut input = InternedInput::new(before, after);
    for algorithm in ALL_ALGORITHMS {
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        expect![[r#"
          @@ -1,4 +1,5 @@
           fn foo() -> Bar{
               let mut foo = 2.0;
               foo *= 100 / 2;
          +    println("hello world")
           }
          "#]]
        .assert_eq(
            &diff
                .unified_diff(
                    &BasicLineDiffPrinter(&input.interner),
                    UnifiedDiffConfig::default(),
                    &input,
                )
                .to_string(),
        );

        swap(&mut input.before, &mut input.after);

        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        expect![[r#"
            @@ -1,5 +1,4 @@
             fn foo() -> Bar{
                 let mut foo = 2.0;
                 foo *= 100 / 2;
            -    println("hello world")
             }
            "#]]
        .assert_eq(
            &diff
                .unified_diff(
                    &BasicLineDiffPrinter(&input.interner),
                    UnifiedDiffConfig::default(),
                    &input,
                )
                .to_string(),
        );
        swap(&mut input.before, &mut input.after);
    }
}

#[test]
fn unified_diff_context_lines_near_input_start_and_end() {
    let before = r#"a
b
c
d
e
f
g
h
i
"#;

    let after = r#"a
b
c
d
edit
f
g
h
i
"#;

    let input = InternedInput::new(before, after);
    for algorithm in ALL_ALGORITHMS {
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        expect![[r#"
          @@ -2,7 +2,7 @@
           b
           c
           d
          -e
          +edit
           f
           g
           h
          "#]]
        .assert_eq(
            &diff
                .unified_diff(
                    &BasicLineDiffPrinter(&input.interner),
                    UnifiedDiffConfig::default(),
                    &input,
                )
                .to_string(),
        );
    }
}

mod latin_word_diff {
    use crate::ALL_ALGORITHMS;

    use gix_imara_diff::sources::words;
    use gix_imara_diff::{Diff, InternedInput, Token};
    use std::mem::swap;
    use std::ops::Range;

    #[test]
    fn pure_insertion_or_removal() {
        let before = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
}"#;
        let after = r#"fn foo() -> Bar{
    let mut foo = 2.0;
    foo *= 100 / 2;
    println("hello world")
}"#;
        let mut input = InternedInput::new(before, after);
        for algorithm in ALL_ALGORITHMS {
            let mut diff_input = InternedInput::default();
            let mut out = Diff::default();

            let mut diff = Diff::compute(algorithm, &input);
            diff.postprocess_lines(&input);

            let mut hunks = diff.hunks();
            let hunk = hunks.next().expect("missing first hunk");
            hunk.latin_word_diff(&input, &mut diff_input, &mut out);
            hunks = out.hunks();

            let first = hunks.next().expect("missing first inner hunk");
            assert!(first.is_pure_insertion());
            assert_eq!(first.before, 0..0);
            assert_eq!(first.after, 0..words("    println(\"hello world\")\n").count() as u32);
            assert_eq!(hunks.next(), None);
            assert_eq!(hunks.next(), None);
            assert_eq!(
                visualise(&diff_input, &first.after, &diff_input.after),
                "    |println|(|\"|hello| |world|\"|)|\n"
            );

            swap(&mut input.before, &mut input.after);

            let mut diff = Diff::compute(algorithm, &input);
            diff.postprocess_lines(&input);

            hunks = diff.hunks();
            let hunk = hunks.next().expect("missing first hunk");
            hunk.latin_word_diff(&input, &mut diff_input, &mut out);
            hunks = out.hunks();

            let first = hunks.next().expect("missing first inner hunk");
            assert!(first.is_pure_removal());
            assert_eq!(first.before, 0..words("    println(\"hello world\")\n").count() as u32);
            assert_eq!(first.after, 0..0);
            assert_eq!(hunks.next(), None);
            assert_eq!(hunks.next(), None);
            assert_eq!(
                visualise(&diff_input, &first.before, &diff_input.before),
                "    |println|(|\"|hello| |world|\"|)|\n"
            );

            swap(&mut input.before, &mut input.after);
        }
    }

    #[test]
    fn modification() {
        let before = r#"fn foo() -> Bar {
    let mut foo = 2.0;
    foo *= 100 / 2;
}"#;
        let after = r#"fn foo() -> Bar {
    let mut foo = 3.0 * 2.0;
    foo += 100 / 2;
}"#;
        let mut input = InternedInput::new(before, after);
        for algorithm in ALL_ALGORITHMS {
            let mut diff_input = InternedInput::default();
            let mut out = Diff::default();

            let mut diff = Diff::compute(algorithm, &input);
            diff.postprocess_lines(&input);

            let mut hunks = diff.hunks();
            let hunk = hunks.next().expect("missing first hunk");
            hunk.latin_word_diff(&input, &mut diff_input, &mut out);
            hunks = out.hunks();

            let first = hunks.next().expect("missing first inner hunk");
            assert!(first.is_pure_insertion());
            let off = words("    let mut foo = ").count() as u32;
            assert_eq!(first.before, off..off);
            let ins = words("3.0 * ").count() as u32;
            assert_eq!(first.after, off..ins + off);
            assert_eq!(visualise(&diff_input, &first.before, &diff_input.before), "");
            assert_eq!(visualise(&diff_input, &first.after, &diff_input.after), "3|.|0| |*| ");

            let second = hunks.next().expect("missing second inner hunk");
            let off = words(
                r#"    let mut foo = 2.0;
    foo "#,
            )
            .count() as u32;
            assert_eq!(second.before, off..1 + off);
            assert_eq!(second.after, ins + off..1 + ins + off);
            assert_eq!(visualise(&diff_input, &second.before, &diff_input.before), "*");
            assert_eq!(visualise(&diff_input, &second.after, &diff_input.after), "+");
            assert_eq!(hunks.next(), None);
            assert_eq!(hunks.next(), None);

            swap(&mut input.before, &mut input.after);

            let mut diff = Diff::compute(algorithm, &input);
            diff.postprocess_lines(&input);

            hunks = diff.hunks();
            let hunk = hunks.next().expect("missing first hunk");

            hunk.latin_word_diff(&input, &mut diff_input, &mut out);
            hunks = out.hunks();

            let first = hunks.next().expect("missing first inner hunk");
            assert!(first.is_pure_removal());
            let off = words("    let mut foo = ").count() as u32;
            let rem = words("3.0 * ").count() as u32;
            assert_eq!(first.before, off..rem + off);
            assert_eq!(first.after, off..off);
            let second = hunks.next().expect("missing second inner hunk");
            let off = words(
                r#"    let mut foo = 2.0;
    foo "#,
            )
            .count() as u32;
            assert_eq!(second.before, rem + off..1 + rem + off);
            assert_eq!(second.after, off..1 + off);
            assert_eq!(hunks.next(), None);
            assert_eq!(hunks.next(), None);

            swap(&mut input.before, &mut input.after);
        }
    }

    fn visualise(diff_input: &InternedInput<&str>, token_ids: &Range<u32>, tokens: &[Token]) -> String {
        token_ids
            .clone()
            .map(|id| {
                let id = id as usize;
                diff_input.interner[tokens[id]]
            })
            .collect::<Vec<_>>()
            .join("|")
    }
}

#[test]
#[cfg(not(miri))]
fn hand_checked_unidiffs() {
    let before = r#"use crate::{
    alpha::Alpha,
    beta::Beta,
    gamma::Gamma,
};

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub struct Engine {
    cache: HashMap<String, usize>,
    steps: Vec<&'static str>,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            steps: vec!["parse", "render"],
        }
    }

    pub fn update(&mut self, path: &Path) {
        let _ = path;
        self.steps.push("scan");
    }
}

fn unchanged_one() {
    println!("one");
}

fn unchanged_two() {
    println!("two");
}

pub enum Error {
    InvalidPath,
    Unknown,
}

pub struct Layer {
    pub depth: usize,
}

impl Layer {
    pub fn parse(&self) -> Result<(), Error> {
        Ok(())
    }
}
"#;
    let after = r#"use crate::{
    alpha::Alpha,
    beta::Beta,
    gamma::Gamma,
};

use std::{
    collections::HashMap,
    mem::replace,
    path::Path,
};

pub struct Engine {
    cache: HashMap<String, usize>,
    steps: Vec<&'static str>,
    dirty: bool,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            steps: vec!["parse", "render"],
            dirty: false,
        }
    }

    pub fn update(&mut self, path: &Path) {
        let _previous = replace(&mut self.dirty, true);
        let _ = path;
        self.steps.push("scan");
    }
}

fn unchanged_one() {
    println!("one");
}

fn unchanged_two() {
    println!("two");
}

pub enum Error {
    InvalidPath,
    InvalidState,
    Unknown,
}

pub struct Layer {
    pub depth: u32,
}

impl Layer {
    pub fn parse(&self) -> Result<(), Error> {
        Ok(())
    }
}
"#;

    for algorithm in ALL_ALGORITHMS {
        println!("{algorithm:?}");
        let input = InternedInput::new(before, after);
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        expect![[r#"
@@ -5,13 +5,15 @@
 };
 
 use std::{
-    collections::{HashMap, HashSet},
+    collections::HashMap,
+    mem::replace,
     path::Path,
 };
 
 pub struct Engine {
     cache: HashMap<String, usize>,
     steps: Vec<&'static str>,
+    dirty: bool,
 }
 
 impl Engine {
@@ -19,10 +21,12 @@
         Self {
             cache: HashMap::new(),
             steps: vec!["parse", "render"],
+            dirty: false,
         }
     }
 
     pub fn update(&mut self, path: &Path) {
+        let _previous = replace(&mut self.dirty, true);
         let _ = path;
         self.steps.push("scan");
     }
@@ -38,11 +42,12 @@
 
 pub enum Error {
     InvalidPath,
+    InvalidState,
     Unknown,
 }
 
 pub struct Layer {
-    pub depth: usize,
+    pub depth: u32,
 }
 
 impl Layer {
"#]]
        .assert_eq(
            &diff
                .unified_diff(
                    &BasicLineDiffPrinter(&input.interner),
                    UnifiedDiffConfig::default(),
                    &input,
                )
                .to_string(),
        );
    }
}

#[test]
fn postprocess() {
    let before = r#"
       /*
        * Stay on the safe side. if read_directory() has run once on
        * "dir", some sticky flag may have been left. Clear them all.
        */
       clear_sticky(dir);

       /*
        * exclude patterns are treated like positive ones in
        * create_simplify. Usually exclude patterns should be a
        * subset of positive ones, which has no impacts on
        * foo
        * bar
        * test
        */
        foo
    "#;
    let after = r#"
       /*
        * exclude patterns are treated like positive ones in
        * create_simplify. Usually exclude patterns should be a
        * subset of positive ones, which has no impacts on
        * foo
        * bar
        * test
        */
        foo
    "#;

    let input = InternedInput::new(before, after);
    for algorithm in [Algorithm::Histogram, Algorithm::Myers] {
        let mut diff = Diff::compute(algorithm, &input);
        diff.postprocess_lines(&input);
        let diff = diff
            .unified_diff(
                &BasicLineDiffPrinter(&input.interner),
                UnifiedDiffConfig::default(),
                &input,
            )
            .to_string();
        expect![[r#"
            @@ -1,10 +1,4 @@
             
            -       /*
            -        * Stay on the safe side. if read_directory() has run once on
            -        * "dir", some sticky flag may have been left. Clear them all.
            -        */
            -       clear_sticky(dir);
            -
                    /*
                     * exclude patterns are treated like positive ones in
                     * create_simplify. Usually exclude patterns should be a
        "#]]
        .assert_eq(&diff);
    }
}

/// Check for parity with Git at frequent-line detection. Even though the line being checked is
/// frequent, it is not discarded because it is bounded by unmatched runs that are short, which
/// is offset by Git counting the line twice. Counting it only once would cause it to be discarded.
#[test]
fn a_frequent_line_between_short_unmatched_runs_is_kept() -> gix_testtools::TestResult {
    fn file(tag: &str) -> gix_testtools::TestResult<String> {
        // The first and last lines differ so that stripping the common prefix and postfix leaves
        // the blank lines in the region, which is what makes an empty line frequent here. The
        // unmatched runs are bounded by non-blank shared lines, so nothing else inside them is.
        let mut out = format!("first line, {tag}\n");
        for i in 0..8 {
            writeln!(out, "shared line {i}\n")?;
        }
        out.push_str("anchor above\n");
        for i in 0..3 {
            writeln!(out, "only in {tag} {i}")?;
        }
        out.push('\n');
        for i in 3..6 {
            writeln!(out, "only in {tag} {i}")?;
        }
        out.push_str("anchor below\n");
        for i in 8..16 {
            writeln!(out, "shared line {i}\n")?;
        }
        writeln!(out, "last line, {tag}")?;
        Ok(out)
    }

    let (before, after) = (file("old")?, file("new")?);
    let input = InternedInput::new(before.as_str(), after.as_str());
    let diff = Diff::compute(Algorithm::Myers, &input);
    let changed = diff.hunks().fold((0, 0), |(removed, inserted), hunk| {
        (removed + hunk.before.len(), inserted + hunk.after.len())
    });
    assert_eq!(
        changed,
        (8, 8),
        "the blank line between the two unmatched runs should still be matched, just like `git diff --no-index --numstat`"
    );
    Ok(())
}

#[test]
fn a_repeated_line_below_gits_frequency_limit_is_kept() {
    // These 19 lines give Git's `xdl_bogosqrt` a frequency limit of 8; rounding
    // down gives 4 and incorrectly treats the four blank lines as frequent.
    // Eight unmatched lines surround the last blank, so it would then be pruned.
    // Different first and last lines prevent common-edge stripping.
    let before = "old start
a

b

c

anchor above
old 0
old 1
old 2
old 3

old 4
old 5
old 6
old 7
anchor below
old end
";
    let after = before.replace("old", "new");
    let input = InternedInput::new(before, after.as_str());
    let diff = Diff::compute(Algorithm::Myers, &input);
    assert_eq!(
        (diff.count_removals(), diff.count_additions()),
        (10, 10),
        "the blank line between the unmatched runs should still be matched, just like `git diff --no-index --numstat`"
    );
}

/// Git counts how often each line occurs in the *whole* of both files before it trims their common
/// prefix and postfix, and derives its frequency limit from their full lengths, too. Only the lines
/// between the trimmed ends are then judged by those numbers.
#[test]
fn line_frequency_is_counted_across_the_common_prefix_and_postfix() -> gix_testtools::TestResult {
    assert_myers_matches_git("whole-file-frequency", Algorithm::Myers, (9, 9))?;
    assert_myers_matches_git("whole-file-frequency", Algorithm::MyersMinimal, (8, 8))
}

/// Once the cost of a split reaches its limit, Git settles for the furthest reaching path.
/// `xdl_split()` numbers the cost from 1 and gives up as soon as it reaches the limit, so a search
/// that numbered it from 0 ran one round longer and picked a different split.
#[test]
fn an_expensive_split_gives_up_after_as_many_rounds_as_git() -> gix_testtools::TestResult {
    assert_myers_matches_git("expensive-split", Algorithm::Myers, (286, 286))
}

#[test]
fn an_expensive_minimal_split_keeps_searching_until_the_optimum_is_found() -> gix_testtools::TestResult {
    assert_myers_matches_git("expensive-minimal-split", Algorithm::MyersMinimal, (271, 271))
}

#[test]
fn trivial_myers_changes_match_git() -> gix_testtools::TestResult {
    for (case, additions) in [
        ("trivial-empty", 0),
        ("trivial-identical", 0),
        ("trivial-empty-file", 2),
        ("trivial-prepend", 1),
        ("trivial-append", 1),
        ("trivial-middle", 2),
        ("trivial-repeated", 1),
        ("trivial-frequent", 9),
        ("trivial-no-final-newline", 1),
    ] {
        for algorithm in [Algorithm::Myers, Algorithm::MyersMinimal] {
            assert_myers_matches_git(case, algorithm, (0, additions))?;
            assert_myers_matches_git(&format!("{case}-reversed"), algorithm, (additions, 0))?;
        }
    }
    Ok(())
}

#[test]
fn near_trivial_myers_changes_still_need_preprocessing() -> gix_testtools::TestResult {
    for algorithm in [Algorithm::Myers, Algorithm::MyersMinimal] {
        for (case, expected) in [
            ("near-miss-newline", (1, 2)),
            ("near-miss-kept-anchor", (0, 6)),
            (
                "near-miss-pruned-anchor",
                if algorithm == Algorithm::Myers { (1, 8) } else { (0, 7) },
            ),
        ] {
            assert_myers_matches_git(case, algorithm, expected)?;
            assert_myers_matches_git(&format!("{case}-reversed"), algorithm, (expected.1, expected.0))?;
        }
    }
    Ok(())
}

fn assert_myers_matches_git(case: &str, algorithm: Algorithm, expected: (u32, u32)) -> gix_testtools::TestResult {
    // Git 2.50 disabled frequency pruning for `--minimal`.
    let Some(root) = gix_testtools::scripted_fixture_read_only_with_git_version("make_myers_baseline.sh", |version| {
        version >= (2, 50, 0)
    })?
    else {
        return Ok(());
    };
    let root = root.join(case);
    let before = std::fs::read_to_string(root.join("old"))?;
    let after = std::fs::read_to_string(root.join("new"))?;
    let baseline = std::fs::read_to_string(root.join(format!("{algorithm:?}.numstat")))?;
    let git_counts = if baseline.is_empty() {
        (0, 0)
    } else {
        let mut fields = baseline.split('\t');
        let additions: u32 = fields.next().expect("Git numstat contains additions").parse()?;
        let removals: u32 = fields.next().expect("Git numstat contains removals").parse()?;
        (removals, additions)
    };
    assert_eq!(
        git_counts, expected,
        "{case}: Git's {algorithm:?} baseline must retain the regression's expected edit counts"
    );

    let git_hunks = std::fs::read_to_string(root.join(format!("{algorithm:?}.hunks")))?
        .lines()
        .map(|line| {
            let (before, after) = line.split_once(' ').expect("Git hunk header contains both ranges");
            Ok(gix_imara_diff::Hunk {
                before: git_hunk_range(before)?,
                after: git_hunk_range(after)?,
            })
        })
        .collect::<gix_testtools::TestResult<Vec<_>>>()?;

    let input = InternedInput::new(before.as_str(), after.as_str());
    // Seed both change arrays so an early return must clear stale flags, including for identical inputs.
    let mut reused = Diff::compute(algorithm, &InternedInput::new("old\nold\n", "new\nnew\n"));
    reused.compute_with(algorithm, &input.before, &input.after, input.interner.num_tokens());
    for (storage, mut diff) in [("fresh", Diff::compute(algorithm, &input)), ("reused", reused)] {
        assert_eq!(
            (diff.count_removals(), diff.count_additions()),
            git_counts,
            "{case}: {algorithm:?} with {storage} storage must match Git's removal and addition counts"
        );
        // Even --no-indent-heuristic compacts changes; compare equivalent postprocessing.
        diff.postprocess_no_heuristic(&input);
        assert_eq!(
            diff.hunks().collect::<Vec<_>>(),
            git_hunks,
            "{case}: {algorithm:?} with {storage} storage must match Git's exact hunk placement"
        );
    }
    Ok(())
}

#[test]
fn histogram_skips_occurrences_up_to_the_end_of_the_match_in_the_old_file() -> gix_testtools::TestResult {
    assert_histogram_matches_git("skip-after-match")
}

#[test]
fn histogram_anchors_on_lines_with_up_to_64_occurrences() -> gix_testtools::TestResult {
    assert_histogram_matches_git("occurrence-limit")
}

#[test]
fn histogram_skips_seeds_with_more_than_65_occurrences() -> gix_testtools::TestResult {
    assert_histogram_matches_git("occurrence-seed-limit")?;
    assert_histogram_matches_git("occurrence-overflow")
}

#[test]
fn histogram_preserves_hunks_before_a_repetitive_tail() -> gix_testtools::TestResult {
    assert_histogram_matches_git("repetitive-tail")?;
    assert_histogram_matches_git("alternating-tail")?;
    assert_histogram_matches_git("mixed-frequency-tail")?;
    assert_histogram_matches_git("paired-tail")
}

#[test]
fn histogram_preserves_hunks_around_a_common_block_before_a_terminal_edit() -> gix_testtools::TestResult {
    assert_histogram_matches_git("shifted-paired-tail")?;
    assert_histogram_matches_git("terminal-anchor")?;
    assert_histogram_matches_git("clipped-block")
}

#[test]
fn histogram_does_not_strip_the_common_prefix_and_suffix() -> gix_testtools::TestResult {
    assert_histogram_matches_git("common-ends")
}

#[test]
fn histogram_diffs_a_shifted_change_group_again() -> gix_testtools::TestResult {
    let case = "rediff-after-slide";
    let Some(root) = gix_testtools::scripted_fixture_read_only_with_args_with_git_version(
        "make_histogram_baseline.sh",
        [case],
        |version| version >= (2, 54, 0),
    )?
    else {
        return Ok(());
    };
    assert_histogram_hunks_match_git(&root, case)
}

fn assert_histogram_matches_git(case: &str) -> gix_testtools::TestResult {
    let root = gix_testtools::scripted_fixture_read_only("make_histogram_baseline.sh")?;
    assert_histogram_hunks_match_git(&root, case)
}

fn assert_histogram_hunks_match_git(root: &Path, case: &str) -> gix_testtools::TestResult {
    for case in [case.to_owned(), format!("{case}-reversed")] {
        let case_root = root.join(&case);
        let before = std::fs::read_to_string(case_root.join("old"))?;
        let after = std::fs::read_to_string(case_root.join("new"))?;
        let input = InternedInput::new(before.as_str(), after.as_str());
        for (baseline, indent_heuristic) in [("NoHeuristic", false), ("IndentHeuristic", true)] {
            let git_hunks = std::fs::read_to_string(case_root.join(format!("{baseline}.hunks")))?
                .lines()
                .map(|line| {
                    let (before, after) = line.split_once(' ').expect("Git hunk header contains both ranges");
                    Ok(gix_imara_diff::Hunk {
                        before: git_hunk_range(before)?,
                        after: git_hunk_range(after)?,
                    })
                })
                .collect::<gix_testtools::TestResult<Vec<_>>>()?;
            let mut diff = Diff::compute(Algorithm::Histogram, &input);
            if indent_heuristic {
                diff.postprocess_lines(&input);
            } else {
                diff.postprocess_no_heuristic(&input);
            }
            assert_eq!(
                diff.hunks().collect::<Vec<_>>(),
                git_hunks,
                "{case}: histogram with {baseline} must match Git's exact hunk placement"
            );
        }
    }
    Ok(())
}

fn git_hunk_range(range: &str) -> gix_testtools::TestResult<std::ops::Range<u32>> {
    let range = &range[1..]; // Strip the '-' or '+' sign.
    let (start, len) = range.split_once(',').unwrap_or((range, "1"));
    let start: u32 = start.parse()?;
    let len: u32 = len.parse()?;
    // Empty Git ranges name the preceding line; nonempty ranges use one-based line numbers.
    let start = start - u32::from(len != 0);
    Ok(start..start + len)
}

mod common_edges {
    use std::{cell::Cell, fmt::Debug, hash::Hash};

    use gix_imara_diff::{
        InternedInput, Interner, Token, TokenSource,
        sources::{bstr_lines, byte_lines, lines},
    };
    use gix_object::bstr::ByteSlice;

    #[test]
    fn of_lines_are_as_long_as_possible_and_never_split_a_line() {
        for (before, after, expected) in [
            ("", "", (0, "", 0)),
            ("a\n", "", (0, "", 0)),
            ("a\nb\n", "a\nb\n", (2, "", 0)),
            ("a\nb", "a\nb", (1, "", 1)),
            ("a\nb", "a\nb\n", (1, "b\n", 0)),
            ("a\nb\nc\n", "a\nx\nc\n", (1, "x\n", 1)),
            ("a\nbb\nc", "a\nxb\nc", (1, "xb\n", 1)),
            ("ab1\ncd\n", "ab2\ncd\n", (0, "ab2\n", 1)),
            ("a\r\nb\r\n", "a\nb\r\n", (0, "a\n", 1)),
            ("b\nc\n", "a\nb\nc\n", (0, "a\n", 2)),
            ("b\nc\n", "ab\nc\n", (0, "ab\n", 1)),
            ("a\nb\n", "a\nb\na\nb\n", (2, "a\nb\n", 0)),
            ("a\n\nb\n", "a\n\n\nb\n", (2, "\n", 1)),
            ("a\nb\n", "c\nd\n", (0, "c\nd\n", 0)),
        ] {
            assert_eq!(
                after.strip_common_edges(&before),
                expected,
                "{before:?} and {after:?} share all lines at their start and end, but nothing else"
            );
        }
    }

    #[test]
    fn shared_lines_spanning_many_chunks_include_an_unterminated_last_line() {
        let (start, end) = ("s\n".repeat(2500), "e\n".repeat(2000) + "end");
        let (before, after) = (format!("{start}before\n{end}"), format!("{start}after\n{end}"));
        assert_eq!(
            after.as_str().strip_common_edges(&before.as_str()),
            (2500, "after\n", 2001),
            "the common edges cover both whole chunks and partial chunks"
        );
    }

    #[test]
    fn of_all_line_sources_yield_the_same_tokens_as_tokenizing_everything() {
        let text = "fn main() {\n    let crab = \"🦀\";\r\n\r\n    println!(\"{crab}\");\n}\n\n// é\n"
            .repeat(3)
            .into_bytes();
        let mut binary = text.clone();
        binary.extend_from_slice(b"\0\xff\n\xfe trailing");
        // Edit every byte, including line terminators and individual bytes of multi-byte characters.
        for before in [text, binary] {
            assert_same_tokens(&before, &before);
            for pos in 0..before.len() {
                let mut replaced = before.clone();
                replaced[pos] = if before[pos] == b'\n' { b'x' } else { b'\n' };
                let mut removed = before.clone();
                removed.remove(pos);
                for after in [replaced, removed, before[..pos].to_vec(), before[pos..].to_vec()] {
                    assert_same_tokens(&before, &after);
                    assert_same_tokens(&after, &before);
                }
            }
        }
    }

    #[test]
    fn sizing_a_local_edit_uses_whole_file_line_lengths() {
        let header = ("h".repeat(128) + "\n").repeat(20);
        let before = format!("{header}old");
        let after = format!("{header}{}{}", "s\n".repeat(20), "x".repeat(32 * 1024));
        let input = InternedInput::new(before.as_str(), after.as_str());
        assert!(
            input.after.capacity() < 1024,
            "sampling only the short inserted lines sizes the entire long line as thousands of tokens"
        );
    }

    #[test]
    fn are_only_tokenized_once() {
        let tokenized = Cell::new(0);
        let source = |text| CountedLines {
            text,
            tokenized: &tokenized,
        };
        let prefix = "a\n".repeat(32);
        let (before, after) = (format!("{prefix}b\nc\nd\nd"), format!("{prefix}x\nd\nd"));
        let input = InternedInput::new(source(&before), source(&after));
        assert_eq!(
            &input.after[32..],
            [5, 3, 4].map(Token).as_slice(),
            "the new token follows all the tokens first seen in `before`"
        );
        assert_eq!(
            tokenized.get(),
            input.before.len() + 1,
            "of `after`, only what differs from `before` is tokenized"
        );
    }

    struct CountedLines<'a> {
        text: &'a str,
        tokenized: &'a Cell<usize>,
    }

    impl<'a> TokenSource for CountedLines<'a> {
        type Token = &'a str;
        type Tokenizer = Box<dyn Iterator<Item = &'a str> + 'a>;

        fn tokenize(&self) -> Self::Tokenizer {
            let count = self.tokenized;
            Box::new(lines(self.text).inspect(move |_| count.set(count.get() + 1)))
        }

        fn estimate_tokens(&self) -> u32 {
            0
        }

        fn strip_common_edges(self, before: &Self) -> (usize, Self, usize) {
            let (prefix, text, suffix) = self.text.strip_common_edges(&before.text);
            (prefix, Self { text, ..self }, suffix)
        }
    }

    fn assert_same_tokens(before: &[u8], after: &[u8]) {
        assert_same_tokens_of(before, after);
        assert_same_tokens_of(byte_lines(before), byte_lines(after));
        assert_same_tokens_of(before.as_bstr(), after.as_bstr());
        assert_same_tokens_of(bstr_lines(before.as_bstr()), bstr_lines(after.as_bstr()));
        if let (Ok(before), Ok(after)) = (std::str::from_utf8(before), std::str::from_utf8(after)) {
            assert_same_tokens_of(before, after);
            assert_same_tokens_of(lines(before), lines(after));
        }
    }

    fn assert_same_tokens_of<S>(before: S, after: S)
    where
        S: TokenSource,
        S::Token: Hash + Eq + Debug,
    {
        let mut expected = InternedInput {
            before: Vec::new(),
            after: Vec::new(),
            interner: Interner::new(0),
        };
        expected.update_before(before.tokenize());
        expected.update_after(after.tokenize());

        let actual = InternedInput::new(before, after);
        assert_eq!(actual.before, expected.before, "the tokens of `before` are unchanged");
        assert_eq!(actual.after, expected.after, "the tokens of `after` are unchanged");
        assert_eq!(
            actual.interner.num_tokens(),
            expected.interner.num_tokens(),
            "no token is interned more than once"
        );
        for token in (0..expected.interner.num_tokens()).map(Token) {
            assert_eq!(
                actual.interner[token], expected.interner[token],
                "tokens are interned in the same order"
            );
        }
    }
}
