#[cfg(feature = "blob-word-diff")]
use bstr::BString;
use bstr::ByteSlice;
#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
use gix_diff::blob::Diff;
use gix_diff::blob::{
    Algorithm, InternedInput, Syntax, UnifiedDiff, diff_with_slider_heuristics,
    unified_diff::{ConsumeBinaryHunk, ContextSize, HunkSection},
};

#[cfg(feature = "blob-word-diff")]
pub(super) fn changed_runs(syntax: Syntax, lines: &InternedInput<&[u8]>, diff: &Diff) -> Vec<(u8, BString)> {
    let mut words = InternedInput::default();
    let mut word_diff = Diff::default();
    let mut changes = Vec::new();
    for change in diff.hunks() {
        // Interning loses the original positions. Keep them so a run includes the gaps between
        // its words, just like Git's porcelain and color output, without tokenizing the baseline.
        let mut text = Vec::new();
        let mut spans = Vec::new();
        change.word_diff_with(lines, &mut words, &mut word_diff, |line| {
            let tokens = syntax.words(line).collect::<Vec<_>>();
            for word in &tokens {
                let start = text.len() + (word.as_ptr() as usize - line.as_ptr() as usize);
                spans.push(start..start + word.len());
            }
            text.extend_from_slice(line);
            tokens
        });
        let (old, new) = spans.split_at(words.before.len());
        for hunk in word_diff.hunks() {
            for (prefix, side, range) in [(b'-', old, hunk.before), (b'+', new, hunk.after)] {
                if !range.is_empty() {
                    let run = &text[side[range.start as usize].start..side[range.end as usize - 1].end];
                    changes.extend(run.lines().map(|line| (prefix, line.into())));
                }
            }
        }
    }
    changes
}

#[cfg(feature = "blob-word-diff")]
pub(super) fn porcelain_runs(patch: &[u8]) -> Vec<(u8, BString)> {
    patch
        .lines()
        .skip_while(|line| !line.starts_with(b"@@ "))
        .filter_map(|line| match line.split_first()? {
            (&prefix @ (b'+' | b'-'), run) => Some((prefix, BString::from(run))),
            _ => None,
        })
        .collect()
}

fn syntax(name: &str) -> Syntax {
    Syntax::by_name(name.into()).unwrap_or_else(|| panic!("missing built-in syntax {name:?}"))
}

#[cfg(feature = "blob-hunk-header")]
fn render(diff: &Diff, lines: &InternedInput<&[u8]>, section: HunkSection) -> std::io::Result<Vec<u8>> {
    UnifiedDiff::new(
        diff,
        lines,
        ConsumeBinaryHunk::with_line_terminators(Vec::new()),
        ContextSize::symmetrical(1),
    )
    .with_hunk_section(section)
    .consume()
}

#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
#[test]
fn syntax_baseline_matches_git() -> gix_error::TestResult {
    use std::fs;

    let (major, minor, _) = *gix_testtools::GIT_BASH_VERSION;
    let version = (major, minor);
    // Keep cached output from an older Git's fallback driver out of newer comparisons.
    let root = crate::scripted_fixture_read_only_with_args("make_syntax_baseline.sh", [format!("{major}.{minor}")])?;
    let mut count = 0;
    for entry in fs::read_dir(root.join("before"))? {
        let path = entry?.path();
        let name = path.file_name().expect("syntax name").to_string_lossy();
        let syntax = syntax(&name);
        count += 1;
        // Git silently uses its default patterns for unknown drivers. Bash's word rules changed in 2.50.
        let minimum = match name.as_ref() {
            "swift" => (2, 56),
            "r" => (2, 51),
            "bash" | "ini" => (2, 50),
            _ => (2, 36),
        };
        if version < minimum {
            eprintln!("skipping {name}: requires Git {}.{}", minimum.0, minimum.1);
            continue;
        }
        let before = fs::read(&path)?;
        let after = fs::read(root.join("after").join(name.as_ref()))?;
        let git = fs::read(root.join("porcelain").join(name.as_ref()))?;
        let lines = InternedInput::new(before.as_slice(), after.as_slice());
        let diff = diff_with_slider_heuristics(Algorithm::Myers, &lines);
        #[cfg(feature = "blob-hunk-header")]
        {
            fn headers(patch: &[u8]) -> Vec<&bstr::BStr> {
                patch
                    .lines()
                    .filter(|line| line.starts_with(b"@@ "))
                    .map(ByteSlice::as_bstr)
                    .collect()
            }
            let expected = headers(&git);
            assert!(
                !expected.is_empty() && expected.iter().all(|line| !line.ends_with(b"@@")),
                "{name}: Git should find a heading for each edit"
            );
            let patch = render(&diff, &lines, HunkSection::Syntax(syntax))?;
            pretty_assertions::assert_eq!(headers(&patch), expected, "{name}: hunk headings");
        }
        #[cfg(feature = "blob-word-diff")]
        {
            let expected = porcelain_runs(&git);
            assert!(!expected.is_empty(), "{name}: Git should highlight changed words");
            pretty_assertions::assert_eq!(changed_runs(syntax, &lines, &diff), expected, "{name}: word changes");
        }
    }
    assert_eq!(count, 28, "the fixture must cover every built-in syntax");
    Ok(())
}

#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
mod upstream {
    use std::{fs, path::PathBuf};

    use super::*;

    fn corpus(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("GIX_DIFF_GIT_TESTS").expect("set GIX_DIFF_GIT_TESTS to Git's t/ directory"))
            .join(name)
    }

    #[cfg(feature = "blob-hunk-header")]
    #[test]
    #[ignore = "requires Git's t4018 fixtures; see tests/README.md"]
    fn t4018_hunk_headers() -> gix_error::TestResult {
        let mut checked = 0;
        for entry in fs::read_dir(corpus("t4018"))? {
            let path = entry?.path();
            let name = path.file_name().expect("fixture name").to_string_lossy();
            let section = match name.split('-').next().expect("syntax prefix") {
                "custom1" | "custom2" | "custom3" => continue,
                "README" => HunkSection::GitDefault,
                name => HunkSection::Syntax(syntax(name)),
            };
            // The README is itself the test of Git's default heading rule.
            let before = fs::read(&path)?;
            let after = before.replace(b"ChangeMe", b"IWasChanged");
            let lines = InternedInput::new(before.as_slice(), after.as_slice());
            let diff = diff_with_slider_heuristics(Algorithm::Myers, &lines);
            let patch = render(&diff, &lines, section)?;
            assert!(
                patch
                    .lines()
                    .any(|line| line.starts_with(b"@@ ") && line.contains_str(b"RIGHT")),
                "{name}: {}",
                patch.as_bstr()
            );
            checked += 1;
        }
        assert!(checked > 0, "no t4018 fixtures found");
        Ok(())
    }

    #[cfg(feature = "blob-word-diff")]
    #[test]
    #[ignore = "requires Git's t4034 fixtures; see tests/README.md"]
    fn t4034_word_changes() -> gix_error::TestResult {
        let mut checked = 0;
        for entry in fs::read_dir(corpus("t4034"))? {
            let path = entry?.path();
            let name = path.file_name().expect("syntax name").to_string_lossy();
            let syntax = syntax(&name);
            let before = fs::read(path.join("pre"))?;
            let after = fs::read(path.join("post"))?;
            let expected = fs::read(path.join("expect"))?;
            let lines = InternedInput::new(before.as_slice(), after.as_slice());
            let diff = diff_with_slider_heuristics(Algorithm::Myers, &lines);
            let changes = changed_runs(syntax, &lines, &diff);
            let highlights = expected
                .split_str("<RESET>")
                .filter_map(|run| {
                    [(b'-', "<RED>"), (b'+', "<GREEN>")]
                        .into_iter()
                        .find_map(|(side, color)| {
                            let start = run.find(color)? + color.len();
                            Some((side, BString::from(&run[start..])))
                        })
                })
                .collect::<Vec<_>>();
            assert!(!highlights.is_empty(), "no highlights in {name}");
            pretty_assertions::assert_eq!(changes, highlights, "{name}");
            checked += 1;
        }
        assert!(checked > 0, "no t4034 fixtures found");
        Ok(())
    }
}

#[test]
fn lookup_requires_an_exact_name() {
    assert_eq!(
        syntax("rust").name(),
        "rust",
        "syntax names don't require regex support"
    );
    for name in ["", "Rust", "rustfmt", "go", "unknown"] {
        assert!(Syntax::by_name(name.into()).is_none(), "unexpected syntax {name:?}");
    }
}

#[cfg(feature = "blob-hunk-header")]
#[test]
fn hunk_headers() {
    for (name, line, expected) in [
        ("ada", "  PrOcEdUrE Flush is", "PrOcEdUrE Flush is"),
        ("bash", "\tfunction pack {", "function pack {"),
        ("bibtex", "  @book{orbit, title = {Sky}", "@book{orbit"),
        ("cpp", "::net::Port open() {", "::net::Port open() {"),
        ("csharp", "  public T Read<T>()", "public T Read<T>()"),
        ("css", ".Card:hover {", ".Card:hover {"),
        ("dts", "  &uart2 {", "&uart2 {"),
        ("elixir", "  defp ready?(s) do", "defp ready?(s) do"),
        ("fortran", "  Pure Function Area(r)", "Pure Function Area(r)"),
        ("fountain", "eXt. PIER - DAWN", "eXt. PIER - DAWN"),
        ("golang", "\ttype Sink interface {", "type Sink interface {"),
        ("html", "  <H3 id='net'>Ports</H3>", "<H3 id='net'>Ports</H3>"),
        ("ini", "  [remote] ; mirror", "  [remote]"),
        ("java", "  public record Key(int id) {}", "public record Key(int id) {}"),
        ("kotlin", "  suspend fun drain() {", "suspend fun drain() {"),
        ("markdown", "   ## News  \t\r\n", "   ## News"),
        ("matlab", "  function y = scale(x)", "function y = scale(x)"),
        ("matlab", "## Calibration", "## Calibration"),
        ("objc", "  - (void)reset {", "- (void)reset {"),
        ("pascal", "  TPoint = record", "  TPoint = record"),
        ("perl", "sub ship {\r\n", "sub ship {"),
        ("perl", "sub ship (@) {", "(@)"),
        ("php", "  final class Cart {", "final class Cart {"),
        ("python", "  async def fetch(): \t\n", "async def fetch():"),
        ("r", "  plot.xy <- function(x)", "plot.xy <- function(x)"),
        ("ruby", "  def empty?", "def empty?"),
        ("rust", "  pub(crate) async fn load() {", "pub(crate) async fn load() {"),
        ("scheme", "    (define-syntax bind", "(define-syntax bind"),
        (
            "swift",
            "  @MainActor public func show() {",
            "@MainActor public func show() {",
        ),
        ("tex", r"\subsection*{Proof}", r"\subsection*{Proof}"),
    ] {
        let actual = syntax(name).hunk_header(line.as_bytes()).map(ByteSlice::as_bstr);
        assert_eq!(actual, Some(expected.into()), "{name}: {line:?}");
    }
}

#[cfg(feature = "blob-hunk-header")]
#[test]
fn excluded_and_similar_looking_lines_are_not_headers() {
    for (name, line) in [
        ("ada", "  package Keys IS NEW Map (Id);"),
        ("cpp", "retry: // back off"),
        ("csharp", "  return Decode(data)"),
        ("css", "color: red;  \r\n"),
        ("dts", "  status = \"okay\""),
        ("dts", "  wakeup-source;"),
        ("fortran", "  module procedure combine"),
        ("fortran", "C SUBROUTINE SKIP"),
        ("java", "  return parse(data)"),
        ("markdown", "    ## Code block"),
        ("objc", "  return read(fd)"),
        ("perl", "sub ship; # forward declaration"),
        ("rust", "  fn load();"),
    ] {
        assert_eq!(syntax(name).hunk_header(line.as_bytes()), None, "{name}: {line:?}");
    }
}

#[cfg(feature = "blob-hunk-header")]
#[test]
fn headers_are_limited_to_80_bytes_of_the_capture_before_trimming() {
    let rust = syntax("rust");
    let prefix = format!("fn {}", "a".repeat(76)); // 79 bytes
    let line = format!("    {prefix} () {{");
    assert_eq!(rust.hunk_header(line.as_bytes()), Some(prefix.as_bytes()));

    let line = format!("{prefix}é() {{");
    assert_eq!(rust.hunk_header(line.as_bytes()), Some(&line.as_bytes()[..80]));
}

#[cfg(feature = "blob-hunk-header")]
#[test]
fn rendered_sections_preserve_non_utf8_bytes() -> gix_error::TestResult {
    let before = b"fn f() { // \xff
old
";
    let after = b"fn f() { // \xff
new
";
    let input = InternedInput::new(before.as_slice(), after.as_slice());
    let diff = Diff::compute(Default::default(), &input);
    let rendered = UnifiedDiff::new(
        &diff,
        &input,
        ConsumeBinaryHunk::with_line_terminators(Vec::new()),
        ContextSize::symmetrical(0),
    )
    .with_hunk_section(HunkSection::Syntax(syntax("rust")))
    .consume()?;
    assert_eq!(
        rendered.as_bstr(),
        b"@@ -2,1 +2,1 @@ fn f() { // \xff
-old
+new
"
        .as_bstr()
    );
    Ok(())
}

#[test]
fn hunk_sections_match_git_only_when_enabled() -> gix_error::TestResult {
    let root = crate::scripted_fixture_read_only("make_builtin_diff.sh")?;
    let before = std::fs::read(root.join("headings"))?;
    let after = std::fs::read(root.join("plain"))?;
    let lines = InternedInput::new(before.as_slice(), after.as_slice());
    let diff = diff_with_slider_heuristics(Algorithm::Myers, &lines);
    let render = || {
        UnifiedDiff::new(
            &diff,
            &lines,
            ConsumeBinaryHunk::with_line_terminators(Vec::new()),
            ContextSize::symmetrical(1),
        )
    };
    assert_eq!(HunkSection::default(), HunkSection::Disabled);
    let plain = render().with_hunk_section(HunkSection::GitDefault).consume()?;
    let disabled = render().consume()?;
    #[cfg(feature = "blob-hunk-header")]
    assert_eq!(
        render()
            .with_hunk_section(HunkSection::Syntax(syntax("rust")))
            .consume()?,
        disabled,
        "the Rust matcher finds no headings and must not fall back"
    );
    assert_ne!(plain, disabled, "the default matcher finds non-Rust headings");
    for (actual, file) in [(plain, "default-patch"), (disabled, "rust-patch")] {
        let patch = std::fs::read(root.join(file))?;
        let start = patch.find(b"@@ ").expect("Git emitted a hunk");
        assert_eq!(actual.as_bstr(), patch[start..].as_bstr(), "{file}");
    }
    Ok(())
}

#[cfg(feature = "blob-word-diff")]
#[test]
fn words() {
    let cases: &[(&str, &str, &[&str])] = &[
        ("ada", "N := -16#FF#", &["N", ":=", "-16#FF#"]),
        ("bash", "pack --dry-run && exit", &["pack", "--dry-run", "&&", "exit"]),
        ("bibtex", "year={2026}", &["year", "=", "{", "2026", "}"]),
        ("cpp", "p->*slot <=> 0xffUL", &["p", "->*", "slot", "<=>", "0xffUL"]),
        ("csharp", "bits >>= 0b10", &["bits", ">>=", "0b10"]),
        ("css", "margin-top:-2px", &["margin-top", ":", "-2", "px"]),
        ("dts", "vendor,pin-map = <3>", &["vendor,pin-map", "=", "<", "3", ">"]),
        ("elixir", "@flags |> ready?", &["@flags", "|>", "ready?"]),
        ("fortran", "ok .AnD. .true.", &["ok", ".AnD.", ".true."]),
        ("fountain", "INT. BOX-CAR", &["INT.", "BOX", "-", "CAR"]),
        ("golang", "mask &^= 1", &["mask", "&^=", "1"]),
        ("html", "<a href='x'>", &["<", "a", "href", "=", "'x'", ">"]),
        ("ini", "path=a/b ; note", &["path=a/b", ";", "note"]),
        ("java", "n >>>= 2", &["n", ">>>=", "2"]),
        ("kotlin", "x?.id ?: 0xF_Fu", &["x", "?.", "id", "?:", "0xF_Fu"]),
        ("markdown", "**sum**=a+b", &["**sum**", "=", "a+b"]),
        ("matlab", "x.^2 ~= y", &["x", ".^", "2", "~=", "y"]),
        ("objc", "node->next != nil", &["node", "->", "next", "!=", "nil"]),
        ("pascal", "ok := a <> b", &["ok", ":=", "a", "<>", "b"]),
        ("perl", "7..12", &["7", "..", "12"]),
        ("php", "Cart::ID === 1", &["Cart", "::", "ID", "===", "1"]),
        ("python", "x**=2 // 3", &["x", "**=", "2", "//", "3"]),
        ("r", "a.b <- f(x)", &["a.b", "<-", "f(x)"]),
        ("ruby", "@@key =~ pat", &["@@key", "=~", "pat"]),
        ("rust", "lo..=m::MAX", &["lo", "..=", "m", "::", "MAX"]),
        ("scheme", "(|two words| x)", &["(", "|two words|", "x", ")"]),
        ("swift", "i..<end ?? 0", &["i", "..<", "end", "??", "0"]),
        ("tex", r"\emph{café}\%", &[r"\emph", "{", "café", "}", r"\%"]),
    ];
    for &(name, input, expected) in cases {
        let actual = syntax(name)
            .words(input.as_bytes())
            .map(ByteSlice::as_bstr)
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{name}: {input:?}");
    }
}

#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
#[test]
fn non_utf8_bytes_are_preserved() {
    let python = syntax("python");
    #[cfg(feature = "blob-hunk-header")]
    assert_eq!(
        python.hunk_header(b"  def f(): # \xff\r\n"),
        Some(b"def f(): # \xff".as_slice())
    );
    #[cfg(feature = "blob-word-diff")]
    assert_eq!(
        python.words(b"a\xff\t\xc3\xa9!").collect::<Vec<_>>(),
        [b"a".as_slice(), b"\xff", "é".as_bytes(), b"!"],
        "fallback words preserve invalid bytes and group multibyte characters"
    );
}
