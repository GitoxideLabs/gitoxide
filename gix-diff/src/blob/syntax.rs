#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
use std::sync::OnceLock;

use bstr::{BStr, ByteSlice};
#[cfg(feature = "blob-hunk-header")]
use regex_automata::meta::Regex;
#[cfg(feature = "blob-word-diff")]
use regex_automata::{
    Anchored, MatchKind,
    dfa::{Automaton, StartKind, dense},
};
#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
use regex_automata::{Input, util::syntax};

#[cfg(feature = "blob-word-diff")]
use super::InternedInput;

/// The syntax used to identify hunk headings and word boundaries when diffing text.
///
/// A `diff=<name>` attribute can select both a syntax and a configured [`Driver`](super::Driver)
/// of the same name. Syntax names are always recognized. The `blob-hunk-header` and `blob-word-diff`
/// features enable the respective patterns, which are compiled only on first use.
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Syntax(u8);

impl Syntax {
    /// Look up a built-in syntax by its exact, case-sensitive `name`.
    pub fn by_name(name: &BStr) -> Option<Self> {
        SYNTAXES
            .binary_search_by_key(&name.as_bytes(), |patterns| patterns.name)
            .ok()
            .map(|index| Self(index.try_into().expect("fewer than 256 built-in syntaxes")))
    }

    /// Return the syntax name used in the `diff` attribute.
    pub fn name(self) -> &'static BStr {
        SYNTAXES[usize::from(self.0)].name.as_bstr()
    }

    /// Return the section of `line` to show after `@@` if it introduces a function or other heading.
    /// Like Git's xdiff, strip a line terminator and limit the capture to 80 bytes before trimming it.
    #[cfg(feature = "blob-hunk-header")]
    pub fn hunk_header(self, line: &[u8]) -> Option<&[u8]> {
        let patterns = &SYNTAXES[usize::from(self.0)];
        let (reject, header) = patterns.header.get_or_init(|| {
            let compile = |pattern: &str| {
                Regex::builder()
                    .syntax(byte_syntax())
                    .build(pattern)
                    .expect("built-in hunk header patterns are valid")
            };
            (patterns.exclude.map(compile), compile(patterns.include))
        });
        let line = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(line);
        if reject.as_ref().is_some_and(|re| re.is_match(line)) {
            return None;
        }
        // Perl and Scheme have two alternatives with separate captures. Use the participating
        // capture, or the entire match when the matched alternative doesn't capture anything.
        let mut slots = [None; 6];
        header.search_slots(&Input::new(line), &mut slots)?;
        let start = slots[2].or(slots[4]).or(slots[0])?.get();
        let end = slots[3].or(slots[5]).or(slots[1])?.get();
        Some(super::unified_diff::truncate_section(&line[start..end]))
    }

    /// Tokenize `input` into words as for `git diff --word-diff`, ignoring gaps between matches.
    /// A word never crosses a newline. Unmatched non-whitespace characters are individual words.
    #[cfg(feature = "blob-word-diff")]
    pub fn words(self, mut input: &[u8]) -> impl Iterator<Item = &[u8]> {
        let patterns = &SYNTAXES[usize::from(self.0)];
        let words = patterns.words.get_or_init(|| {
            // POSIX word patterns choose the longest match starting here, not the first
            // matching alternative (e.g. `<<=` rather than `<<` or a single `<`).
            dense::Builder::new()
                .configure(
                    dense::Config::new()
                        .start_kind(StartKind::Anchored)
                        .match_kind(MatchKind::All),
                )
                .syntax(byte_syntax())
                .build(&format!(r"{}|[\xc0-\xff][\x80-\xbf]+|\S", patterns.word))
                .expect("built-in word patterns are valid")
        });
        std::iter::from_fn(move || {
            while !input.is_empty() {
                let found = words
                    .try_search_fwd(&Input::new(input).anchored(Anchored::Yes))
                    .expect("the DFA supports anchored searches on arbitrary bytes");
                if let Some(m) = found {
                    let (word, rest) = input.split_at(m.offset());
                    input = rest;
                    return Some(word);
                }
                input = &input[1..];
            }
            None
        })
    }

    /// Intern words from `before` and `after` for [`super::Diff::compute()`].
    /// Pass the removed and added text of a single change. For a line diff, use [`super::Hunk::word_diff_with()`]
    /// with `|line| syntax.words(line)` on each change instead of tokenizing both files as a whole.
    #[cfg(feature = "blob-word-diff")]
    pub fn word_input<'a>(self, before: &'a [u8], after: &'a [u8]) -> InternedInput<&'a [u8]> {
        let mut input = InternedInput::default();
        input.update_before(self.words(before));
        input.update_after(self.words(after));
        input
    }
}

#[cfg(any(feature = "blob-hunk-header", feature = "blob-word-diff"))]
fn byte_syntax() -> syntax::Config {
    syntax::Config::new().unicode(false).utf8(false)
}

struct Patterns {
    name: &'static [u8],
    #[cfg(feature = "blob-hunk-header")]
    include: &'static str,
    #[cfg(feature = "blob-hunk-header")]
    exclude: Option<&'static str>,
    #[cfg(feature = "blob-hunk-header")]
    header: OnceLock<(Option<Regex>, Regex)>,
    #[cfg(feature = "blob-word-diff")]
    word: &'static str,
    #[cfg(feature = "blob-word-diff")]
    words: OnceLock<dense::DFA<Vec<u32>>>,
}

const fn patterns(name: &'static [u8], _include: &'static str, _word: &'static str) -> Patterns {
    Patterns {
        name,
        #[cfg(feature = "blob-hunk-header")]
        include: _include,
        #[cfg(feature = "blob-hunk-header")]
        exclude: None,
        #[cfg(feature = "blob-hunk-header")]
        header: OnceLock::new(),
        #[cfg(feature = "blob-word-diff")]
        word: _word,
        #[cfg(feature = "blob-word-diff")]
        words: OnceLock::new(),
    }
}

impl Patterns {
    #[cfg(not(feature = "blob-hunk-header"))]
    const fn excluding(self, _: &'static str) -> Self {
        self
    }

    #[cfg(feature = "blob-hunk-header")]
    const fn excluding(mut self, pattern: &'static str) -> Self {
        self.exclude = Some(pattern);
        self
    }
}

// Keep sorted by attribute name. These byte patterns model Git's userdiff.c rules.
// Use non-capturing groups except for the text to show in the hunk header. Exclude
// LF explicitly in negated word classes: Git truncates a match at its first LF.
const TAG_WORDS: &str = r"[^<>= \t\n]+";
const PLAIN_WORDS: &str = r"[^ \t\n]+";
const C_FAMILY_WORDS: &str = concat!(
    r"[a-zA-Z_]\w*|[+\d.e-]+[fFlL]?|0[xXbB]?[[:xdigit:]]+[lL]?",
    r"|[+*/<>%&^|=!-]=|--|\+\+|(?:<<|>>)=?|&&|\|\||::|->",
);

static SYNTAXES: [Patterns; 28] = [
    patterns(
        b"ada",
        r"(?i)^[ \t]*((?:procedure|function|task|package|protected)[ \t]+.*)",
        r"[a-zA-Z]\w*|[+-]?\d[\d#_.a-fA-F]*(?:[Ee][+-]?[\d_]+)?|=>|\.\.|\*\*|[:/<>]=|<<|>>|<>",
    )
    .excluding(r"(?i)(?:^|[ \t])(?:is[ \t]+(?:new|separate)|renames)(?:[ \t]|$)"),
    patterns(
        b"bash",
        r"^[ \t]*((?:[a-zA-Z_]\w*[ \t]*\([ \t]*\)|function[ \t]+[a-zA-Z_]\w*(?:[ \t]*\([ \t]*\)|[ \t])).*)",
        r"[\w-]+|\$(?:\w+|\{)|\|\||&&|<<|>>|[=!<>+*/%&|^-]=|:[=+?-]|##|%%|\^\^|,,",
    ),
    patterns(
        b"bibtex",
        r#"@[a-zA-Z]+[ \t]*\{?[ \t]*[^ \t"@',#}{~%]*"#,
        r#"[^={}\t \n"]+"#,
    ),
    patterns(
        b"cpp",
        r"^(?:::\s*)?[a-zA-Z_].*",
        concat!(
            r"[a-zA-Z_]\w*|\d[\d.]*(?:[Ee][+-]?\d+)?[fFlLuU]*|0[xXbB][[:xdigit:]]+[lLuU]*",
            r"|\.\d+(?:[Ee][+-]?\d+)?[fFlL]?",
            r"|[+*/<>%&^|=!-]=|--|\+\+|(?:<<|>>)=?|&&|\|\||::|->\*?|\.\*|<=>",
        ),
    )
    .excluding(r"^[a-zA-Z_]\w*:\s*(?:$|/[/*])"),
    patterns(
        b"csharp",
        concat!(
            r"^[ \t]*((?:[\w@.\[\]]+(?:<[\w@., \t<>\[\]]+>)?)+",
            r"(?:[ \t]+(?:[\w@.\[\]]+(?:<[\w@., \t<>\[\]]+>)?)+)+",
            r"(?:[ \t]*\([^;]*|[^;=:,()]*)|namespace[ \t]+.*|",
            r"(?:(?:static|public|internal|private|protected|new|unsafe|sealed|abstract|partial)[ \t]+)*",
            r"(?:class|struct|enum|interface|record)[ \t]+.*)$"
        ),
        C_FAMILY_WORDS,
    )
    .excluding(concat!(
        r"(?:^|[ \t])(?:do|while|for|foreach|if|else|new|default|return",
        r"|switch|case|throw|catch|using|lock|fixed)(?:[ \t(]|$)",
    )),
    patterns(b"css", r"^[:\[@.#]?\w.*", r"-?[a-zA-Z_][\w-]*|-?\d+|#[[:xdigit:]]+").excluding(r"[:;]\s*$"),
    patterns(
        b"dts",
        r"^[ \t]*((?:/[ \t]*\{|&?[a-zA-Z_]).*)",
        r"[\w,.+?#-]+|>>|<<|&&|\|\|",
    )
    .excluding(r"[;=]"),
    patterns(
        b"elixir",
        r"^[ \t]*((?:def(?:macro|module|impl|protocol|p)?|test)[ \t].*)",
        concat!(
            r"[@:]?[\w@?!]+|[+-]?(?:0[xob][[:xdigit:]]+|\d[\d_.]*(?:[Ee][+-]?[\d_]+)?)",
            r"|:?(?:\+\+|--|\.\.|~~~|<>|\^\^\^|<?\|>|<{2,3}|>{2,3}|<{1,2}~",
            r"|~>{1,2}|<~>|[<>]=|[=!]={1,2}|=~|&{2,3}|\|{2,3}|=>|<-|\\\\",
            r"|->|%[\w.]\{\}?)",
        ),
    ),
    patterns(
        b"fortran",
        concat!(
            r#"(?i)^[ \t]*((?:end[ \t]+)?(?:program|module|block[ \t]+data"#,
            r#"|(?:[^!'" \t]+[ \t]+)*(?:subroutine|function))[ \t]+[a-z].*)"#,
        ),
        concat!(
            r"(?i)[a-z]\w*|\.(?:eq|ne|[gl][te]|true|false|and|or|n?eqv|not)\.",
            r"|[+-]?[\d.]+(?:[aidefltx]s?[+-]?[\d.]*)?(?:_[a-z\d]\w*)?",
            r"|//|\*\*|::|[/<>=]=",
        ),
    )
    .excluding(r"(?i)^(?:[c*]|[ \t]*(?:!|module[ \t]+procedure[ \t]))"),
    patterns(
        b"fountain",
        r"(?i)^(?:\.[^.]|(?:int|ext|est|int\.?/ext|i/e)[. ]).*",
        r"[^ \t\n-]+",
    ),
    patterns(
        b"golang",
        r"^[ \t]*(func.*|type[ \t].*(?:struct|interface)[ \t]*\{?)",
        concat!(
            r"[a-zA-Z_]\w*|[+\d.eE-]+i?|0[xX]?[[:xdigit:]]+i?|[+*/<>%&^|=!:-]=",
            r"|--|\+\+|(?:<<|>>|&\^)=?|&&|\|\||<-|\.{3}",
        ),
    ),
    patterns(b"html", r"^[ \t]*(<[hH][1-6](?:[ \t].*)?>.*)", TAG_WORDS),
    patterns(b"ini", r"^[ \t]*\[[^\]]+\]", PLAIN_WORDS),
    patterns(
        b"java",
        concat!(
            r"^[ \t]*((?:[a-z-]+[ \t]+)*(?:class|enum|interface|record)[ \t]+.*|",
            r"(?:[a-zA-Z_<>&][\w?&<>.,\[\]]*[ \t]+)+[a-zA-Z_]\w*[ \t]*\([^;]*)$"
        ),
        concat!(
            r"[a-zA-Z_]\w*|[+\d.e-]+[fFlL]?|0[xXbB]?[[:xdigit:]]+[lL]?",
            r"|[+*/<>%&^|=!-]=|--|\+\+|(?:<<|>{2,3})=?|&&|\|\|",
        ),
    )
    .excluding(r"^[ \t]*(?:catch|do|for|if|instanceof|new|return|switch|throw|while)"),
    patterns(
        b"kotlin",
        r"^[ \t]*((?:[a-z]+[ \t]+)*(?:fun|class|interface)[ \t]+.*)",
        concat!(
            r"[a-zA-Z_]\w*|0[xXbB][[:xdigit:]_]+[lLuU]*|\d[\d_]*(?:\.[\d_]*)?(?:[Ee][+-]?\d+)?[fFlLuU]*",
            r"|\.\d[\d_]*(?:[Ee][+-]?\d+)?[fFlLuU]?|[+*/<>%&^|=!-]={1,2}",
            r"|--|\+\+|<<=|>>=|&&|\|\||->|\.\*|!!|[?:.][.:]",
        ),
    ),
    patterns(b"markdown", r"^ {0,3}#{1,6}[ \t].*", TAG_WORDS),
    patterns(
        b"matlab",
        r"^\s*((?:classdef|function)\s.*)|^(?:%{2,3}|##)\s.*",
        r"[a-zA-Z_]\w*|[+\d.e-]+|[=~<>]=|\.[*/^']|\|\||&&",
    ),
    patterns(
        b"objc",
        concat!(
            r"^[ \t]*([+-][ \t]*\([ \t]*[a-zA-Z_][\w* \t]*\)[ \t]*[a-zA-Z_].*|",
            r"(?:[a-zA-Z_]\w*[ \t]+)+[a-zA-Z_]\w*[ \t]*\([^;]*)$",
            r"|^@(?:implementation|interface|protocol)[ \t].*",
        ),
        C_FAMILY_WORDS,
    )
    .excluding(r"^[ \t]*(?:do|for|if|else|return|switch|while)"),
    patterns(
        b"pascal",
        concat!(
            r"^(?:(?:class[ \t]+)?(?:procedure|function)|constructor|destructor",
            r"|interface|implementation|initialization|finalization|.*=[ \t]*(?:class|record)).*",
        ),
        r"[a-zA-Z_]\w*|[+\d.e-]+|0[xXbB]?[[:xdigit:]]+|<>|[<>:]=|\.\.",
    ),
    patterns(
        b"perl",
        concat!(
            r"^package .*|^sub [\w':]+[ \t]*(\([^)]*\)[ \t]*)?(?::[^;#]*)?(?:\{[ \t]*)?(?:#.*)?$|",
            r"^(BEGIN|END|INIT|CHECK|UNITCHECK|AUTOLOAD|DESTROY)[ \t]*(?:\{[ \t]*)?(?:#.*)?$|^=head\d .*"
        ),
        concat!(
            r"[a-zA-Z_'][\w']*|0[xb]?[[:xdigit:]_]*|[[:xdigit:]_]+(?:\.[[:xdigit:]_]+)?(?:[Ee][+-]?[\d_]+)?",
            r"|=>|-[rwxoRWXOezsfdlpSugkbctTBMAC>]|~~|::|(?:&&|\|\||//|\*\*)=?",
            r"|\+\+|--|\.{2,3}|[+*/%.^&<>=!|-]=|[=!]~|<<|<>|<=>|>>",
        ),
    ),
    patterns(
        b"php",
        concat!(
            r"^[ \t]*((?:(?:public|protected|private|static|abstract|final)[ \t]+)*function.*",
            r"|(?:(?:final|abstract)[ \t]+)?class.*|(?:enum|interface|trait).*)",
        ),
        concat!(
            r"[a-zA-Z_]\w*|[+\d.e-]+|0[xXbB]?[[:xdigit:]]+|[+*/<>%&^|=!.-]=",
            r"|--|\+\+|(?:<<|>>)=?|===|&&|\|\||::|->",
        ),
    ),
    patterns(
        b"python",
        r"^[ \t]*((?:class|(?:async[ \t]+)?def)[ \t].*)",
        r"[a-zA-Z_]\w*|[+\d.e-]+[jJlL]?|0[xX]?[[:xdigit:]]+[lL]?|[+*/<>%&^|=!-]=|(?://|<<|>>|\*\*)=?",
    ),
    patterns(b"r", r"^[ \t]*([A-z][\w.]*[ \t]*(?:<-|=)[ \t]*function.*)", PLAIN_WORDS),
    patterns(
        b"ruby",
        r"^[ \t]*((?:class|module|def)[ \t].*)",
        concat!(
            r"(?:@@?|\$)?[a-zA-Z_]\w*|[+\d.e-]+|0[xXbB]?[[:xdigit:]]+",
            r"|\?(?:\\C-)?(?:\\M-)?.|(?://|<<|>>)=?|[+*/<>%&^|=!-]=|===",
            r"|\.{1,3}|::|[!=]~",
        ),
    ),
    patterns(
        b"rust",
        concat!(
            r#"^[ \t]*((?:pub(?:\([^)]+\))?[ \t]+)?(?:(?:async|const|unsafe|extern[ \t]+"[^"]+")[ \t]+)?"#,
            r"(?:struct|enum|union|mod|trait|fn|impl|macro_rules!)[< \t]+[^;]*)$"
        ),
        concat!(
            r"[a-zA-Z_]\w*|\d[\d_a-fA-Fiosuxz]*(?:\.(?:\d*[eE][+-]?)?[\d_fF]*)?",
            r"|[+*/<>%&^|=!:-]=|(?:<<|>>)=?|&&|\|\||->|=>|\.\.[.=]|::",
        ),
    ),
    patterns(
        b"scheme",
        concat!(
            r"^\(.*|^[ \t]*(\((?:",
            r"(?:define|def(?:struct|syntax|class|method|rules|record|proto|alias)?)[*/ \t-]|",
            r"(?:library|module|struct|class)[*+ \t]).*)|^ {1,2}(\((?i:def).*)"
        ),
        r"\|(?:[^|\\\n]|\\.)*\||[^\[\](){} \t\n]+",
    ),
    patterns(
        b"swift",
        concat!(
            r"^[ \t]*((?:@[a-zA-Z_]\w*(?:\([^()]*\))?[ \t]+)*(?:[a-z]+[ \t]+)*",
            r"(?:func|init|deinit|subscript|class|struct|enum|protocol|extension|actor)[ \t(?!<].*)"
        ),
        concat!(
            r"[a-zA-Z_]\w*|0[xX][[:xdigit:]_]+|0[oO][0-7_]+|0[bB][01_]+",
            r"|\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?\d+)?|[+*/%<>=!&|^~?-]=",
            r"|&&|\|\||(?:<<|>>)=?|\?\?|\.\.[.<]|->",
        ),
    ),
    patterns(
        b"tex",
        r"^\\(?:(?:sub)*section|chapter|part)\*?\{.*",
        r"\\[a-zA-Z@]+|\\.|[a-zA-Z\d\x00\x80-\xff]+",
    ),
];
