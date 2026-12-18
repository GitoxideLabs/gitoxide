use std::{borrow::Cow, path::Path};

use bstr::{BStr, BString, ByteSlice};
use gix_error::Result;

use crate::{MagicSignature, Pattern, Search};

/// Describes a matching pathspec.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
pub struct Match<'a> {
    /// The matching search specification, which contains the pathspec as well.
    pub pattern: &'a Pattern,
    /// The number of the sequence the matching pathspec was in, or the line of pathspec file it was read from if [Search::source] is not `None`.
    pub sequence_number: usize,
    /// How the pattern matched.
    pub kind: MatchKind,
}

/// Describe how a pathspec pattern matched.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub enum MatchKind {
    /// The match happened because there wasn't any pattern, which matches all, or because there was a nil pattern or one with an empty path.
    /// Thus this is not a match by merit.
    Always,
    /// The first part of a pathspec matches, like `dir/` that matches `dir/a`.
    Prefix,
    /// The whole pathspec matched and used a wildcard match, like `a/*` matching `a/file`.
    WildcardMatch,
    /// The entire pathspec matched, letter by letter, e.g. `a/file` matching `a/file`.
    Verbatim,
}

/// The pathspec's decision for an ordinary directory.
#[derive(Debug, Default)]
pub struct DirectoryMatch<'a> {
    /// The first matching exclusion, or the first matching inclusion, for the slash-terminated path.
    pub matched: Option<Match<'a>>,
    /// An attribute-free, slash-terminated wildcard selects this directory. A walk can use
    /// this to summarize its immediate files, subject to any exclusions on those files.
    pub matched_directory_glob: bool,
}

mod init;

impl Match<'_> {
    /// Return `true` if the pathspec that matched was negative, which excludes this item from the set.
    pub fn is_excluded(&self) -> bool {
        self.pattern.is_excluded()
    }
}

/// Access
impl Search {
    /// Return an iterator over the patterns that participate in the search.
    pub fn patterns(&self) -> impl ExactSizeIterator<Item = &Pattern> + '_ {
        self.patterns.iter().map(|m| &m.value.pattern)
    }

    /// Return whether exclusions use the spelling emitted by the directory walk.
    pub fn matches_exclusions_as_results(&self) -> bool {
        self.match_exclusions_as_results
    }

    /// Return the portion of the prefix among all of the pathspecs involved in this search, or an empty string if
    /// there is none. It doesn't have to end at a directory boundary though, nor does it denote a directory.
    ///
    /// Note that the common_prefix is always matched case-sensitively, and it is useful to skip large portions of input.
    /// Further, excluded pathspecs don't participate which makes this common prefix inclusive. To work correctly though,
    /// one will have to additionally match paths that have the common prefix with that pathspec itself to assure it is
    /// not excluded.
    pub fn common_prefix(&self) -> &BStr {
        self.patterns
            .iter()
            .find(|p| !p.value.pattern.is_excluded())
            .map_or("".into(), |m| m.value.pattern.path[..self.common_prefix_len].as_bstr())
    }

    /// Returns the repository-relative working directory prefix of the first inclusive pathspec.
    /// The prefix comes from [normalization](crate::Pattern::normalize) and may differ between pathspecs.
    ///
    /// See also: [`longest_common_directory()`](Self::longest_common_directory).
    /// Returns an error if the directory cannot be represented as a platform path.
    pub fn prefix_directory(&self) -> Result<Cow<'_, Path>> {
        gix_path::from_bstr(
            self.patterns
                .iter()
                .find(|p| !p.value.pattern.is_excluded())
                .map_or("".into(), |m| m.value.pattern.prefix_directory()),
        )
    }

    /// Return the longest possible common directory that is shared across all non-exclusive pathspecs.
    /// It must be tested for existence by joining it with a suitable root before being able to use it.
    ///
    /// Returns `None` if the returned directory would be empty, or if all pathspecs are exclusive.
    /// Returns an error if the directory cannot be represented as a platform path.
    pub fn longest_common_directory(&self) -> Result<Option<Cow<'_, Path>>> {
        let prefix = self.common_prefix();
        if prefix.is_empty() {
            return Ok(None);
        }
        if !prefix.ends_with(b"/")
            && self
                .patterns
                .iter()
                .filter(|m| !m.value.pattern.is_excluded())
                .all(|m| {
                    let pattern = &m.value.pattern;
                    match pattern.path.get(prefix.len()) {
                        Some(b'/') => true,
                        None => pattern.signature.contains(MagicSignature::MUST_BE_DIR),
                        _ => false,
                    }
                })
        {
            return gix_path::from_bstr(prefix).map(Some);
        }
        prefix
            .rfind_byte(b'/')
            .map(|slash| gix_path::from_bstr(prefix[..=slash].as_bstr()))
            .transpose()
    }
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Spec {
    pub pattern: Pattern,
    /// Byte offset of the first wildcard in the match path, counting the literal working-directory prefix.
    /// For example, `*.tmp` from `project[1]/` normalizes to `project[1]/*.tmp`. The `*` is at byte `11`;
    /// the `[` in the prefix is literal.
    pub wildcard_pos: Option<usize>,
    pub attrs_match: Option<gix_attributes::search::Outcome>,
    /// A copy of the compiled glob with a trailing `/` appended, stored only for directory-only wildcard pathspecs.
    /// Used for files and directory paths that already end in `/`.
    pub slash_terminated_glob: Option<gix_glob::Pattern>,
    /// Relative top pathspec spelling when normalization changed it for worktree traversal.
    pub original_top_path: Option<BString>,
}

impl Spec {
    fn match_path(&self) -> &BStr {
        self.original_top_path.as_ref().unwrap_or(&self.pattern.path).as_bstr()
    }

    fn case_sensitive_prefix_len(&self) -> usize {
        if self.pattern.always_matches() || self.original_top_path.is_some() {
            0
        } else if self.pattern.signature.contains(MagicSignature::ICASE) {
            self.pattern.prefix_len
        } else {
            self.wildcard_pos.unwrap_or(self.pattern.path.len())
        }
    }
}

mod matching;
