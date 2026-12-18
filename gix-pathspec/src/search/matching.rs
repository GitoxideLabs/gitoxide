use bstr::{BStr, ByteSlice};
use gix_error::Result;
use gix_glob::{pattern::Case, wildmatch::Mode};

use crate::{
    MagicSignature, Search, SearchMode,
    search::{DirectoryMatch, Match, MatchKind, MatchKind::*, Spec},
};

enum Subject {
    /// An ordinary entry.
    Entry { is_dir: bool },
    /// A submodule's index entry, spelled without a trailing slash.
    Gitlink,
    /// An ordinary directory encountered during a walk. Match with a trailing `/` except for
    /// result-style exclusions, and record whether a directory glob allows summarizing its immediate files.
    Directory,
    /// A file or symlink directly inside a directory being considered for collapse. Check exclusions
    /// even without a matching inclusion, so an excluded entry can veto the directory summary.
    FileForCollapse,
}

impl Search {
    /// Return the first [`Match`] of `relative_path`, or `None`.
    /// `is_dir` is `true` if `relative_path` is a directory, or assumed `false` if `None`.
    /// For a directory, a trailing slash in `relative_path` participates in wildcard matching.
    /// When a path matches a pattern with an attribute filter, `attributes(relative_path, case, is_dir, outcome)`
    /// must initialize `outcome` with the attributes for that path and return any lookup error.
    /// A missing attribute satisfies an unspecified (`!name`) requirement. A lookup failure is
    /// returned when the remaining operands leave selection undecided.
    ///
    /// Note that `relative_path` is expected to be starting at the same root as is assumed for this pattern, see
    /// [`crate::Pattern::normalize()`].
    /// Further, empty searches match everything, as if `:` was provided.
    pub fn pattern_matching_relative_path(
        &mut self,
        relative_path: &BStr,
        is_dir: Option<bool>,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<Option<Match<'_>>> {
        self.match_entry(
            relative_path,
            Subject::Entry {
                is_dir: is_dir.unwrap_or(false),
            },
            attributes,
        )
    }

    /// Match a repository-relative `path` from the index. A gitlink can match a literal directory
    /// pathspec. Wildcards and attribute rules use the slashless spelling stored in the index.
    pub fn pattern_matching_index_entry(
        &mut self,
        path: &BStr,
        is_gitlink: bool,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<Option<Match<'_>>> {
        let subject = if is_gitlink {
            Subject::Gitlink
        } else {
            Subject::Entry { is_dir: false }
        };
        self.match_entry(path, subject, attributes)
    }

    fn match_entry(
        &mut self,
        path: &BStr,
        subject: Subject,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<Option<Match<'_>>> {
        if self.common_prefix_len != 0 && !path.is_empty() && !path.starts_with(self.common_prefix()) {
            return Ok(None);
        }
        self.match_path(path, subject, attributes).map(|result| result.matched)
    }

    /// Match an ordinary directory with a trailing slash. Pass `relative_path` without the slash,
    /// as it is also the path used for attribute lookups.
    /// A search from [Self::exclusions_for_result_traversal()] uses the original path for exclusions.
    ///
    /// A match applies to the directory itself. Match its descendants independently, and use
    /// [Self::can_match_relative_path()] to decide whether an unmatched directory may lead to a match.
    pub fn match_directory(
        &mut self,
        relative_path: &BStr,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<DirectoryMatch<'_>> {
        debug_assert!(
            !relative_path.ends_with(b"/"),
            "directory paths must not end with a slash"
        );
        self.match_path(relative_path, Subject::Directory, attributes)
    }

    /// Match a direct file or symlink in a directory selected for collapse. An exclusion can
    /// veto the directory summary even if the file has no positive match of its own.
    pub fn match_file_for_collapse(
        &mut self,
        relative_path: &BStr,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<Option<Match<'_>>> {
        self.match_path(relative_path, Subject::FileForCollapse, attributes)
            .map(|result| result.matched)
    }

    // Each caller supplies a known subject, so the compiler can specialize the matching loop.
    #[inline(always)]
    fn match_path(
        &mut self,
        relative_path: &BStr,
        subject: Subject,
        attributes: &mut dyn FnMut(&BStr, Case, bool, &mut gix_attributes::search::Outcome) -> Result<()>,
    ) -> Result<DirectoryMatch<'_>> {
        if relative_path.is_empty() || self.patterns.is_empty() {
            return Ok(DirectoryMatch {
                matched: Some(Match {
                    pattern: &self.match_all,
                    sequence_number: 0,
                    kind: Always,
                }),
                ..Default::default()
            });
        }
        let directory = matches!(subject, Subject::Directory);
        let exclusion_applies_independently = matches!(subject, Subject::Directory | Subject::FileForCollapse);
        let is_gitlink = matches!(subject, Subject::Gitlink);
        let is_dir = matches!(subject, Subject::Directory | Subject::Entry { is_dir: true });
        let spelled_path = if directory {
            self.traversal_path.clear();
            self.traversal_path.extend_from_slice(relative_path);
            self.traversal_path.push(b'/');
            self.traversal_path.as_bstr()
        } else {
            relative_path
        };

        let within_common_prefix = !exclusion_applies_independently
            || self.common_prefix_len == 0
            || spelled_path.starts_with(self.common_prefix());

        let patterns_len = self.patterns.len();
        let mut result = DirectoryMatch::default();
        let mut exclusion_error = None;
        let mut inclusion_error = None;
        for mapping in &mut self.patterns {
            let spec = &mut mapping.value;
            let excluded = spec.pattern.is_excluded();
            let directory_glob = directory
                && spec.attrs_match.is_none()
                && spec.wildcard_pos.is_some()
                && spec.pattern.signature.contains(MagicSignature::MUST_BE_DIR);
            // Once the directory matches, only another operand that can cover its files matters.
            if !excluded && (!within_common_prefix || result.matched.is_some() && !directory_glob) {
                continue;
            }
            let match_path = if excluded && self.match_exclusions_as_results {
                relative_path
            } else {
                spelled_path
            };
            let Some(kind) = spec.match_lexically(&mapping.pattern, match_path, is_dir, is_gitlink) else {
                continue;
            };
            if let Some(attrs) = spec.attrs_match.as_mut() {
                if let Err(err) = attributes(relative_path, Case::Sensitive, is_dir, attrs) {
                    // A later match on this side can settle the decision.
                    if excluded {
                        exclusion_error.get_or_insert(err);
                    } else {
                        inclusion_error.get_or_insert(err);
                    }
                    continue;
                }
                if !attrs.iter_selected().map(|actual| actual.assignment).eq(spec
                    .pattern
                    .attributes
                    .iter()
                    .map(gix_attributes::Assignment::as_ref))
                {
                    continue;
                }
            }
            let matched = Match {
                pattern: &spec.pattern,
                sequence_number: mapping.sequence_number,
                kind,
            };
            if excluded {
                result.matched = Some(matched);
                return Ok(result);
            }
            result.matched.get_or_insert(matched);
            result.matched_directory_glob = kind == WildcardMatch && directory_glob;
            if !directory || result.matched_directory_glob {
                break;
            }
        }

        if result.matched.is_none() && self.all_patterns_are_excluded {
            result.matched = Some(Match {
                pattern: &self.match_all,
                sequence_number: patterns_len,
                kind: Always,
            });
        }
        if (exclusion_applies_independently || result.matched.is_some() || inclusion_error.is_some())
            && let Some(err) = exclusion_error
        {
            return Err(err);
        }
        if result.matched.is_none()
            && let Some(err) = inclusion_error
        {
            return Err(err);
        }
        Ok(result)
    }

    /// Prove that every path at or below `directory` is selected. A literal prefix with
    /// no attribute requirements and no overlapping exclusions suffices.
    ///
    /// `directory` is repository-relative and has no trailing slash. A `false` result is
    /// inconclusive. Callers can check the actual contents to decide whether to select a whole subtree.
    pub fn covers_directory(&self, directory: &BStr) -> bool {
        !self.could_exclude_in_directory(directory)
            && (self.all_patterns_are_excluded
                || self.patterns.iter().any(|mapping| {
                    let spec = &mapping.value;
                    !spec.pattern.is_excluded()
                        && spec.attrs_match.is_none()
                        && spec.wildcard_pos.is_none()
                        && spec.match_lexically(&mapping.pattern, directory, true, false).is_some()
                }))
    }

    /// Consider whether any exclusion could affect `directory` or a path below it.
    /// `directory` is repository-relative and has no trailing slash. Wildcards and attributes
    /// are treated conservatively once the literal portion of a pattern intersects the directory.
    pub fn could_exclude_in_directory(&self, directory: &BStr) -> bool {
        self.patterns
            .iter()
            .take_while(|mapping| mapping.value.pattern.is_excluded())
            .any(|mapping| mapping.value.could_match_path(directory, Some(true)))
    }

    /// As opposed to [`Self::pattern_matching_relative_path()`], this method will return `true` for a possibly partial `relative_path`
    /// if any inclusive pattern could match it or a path below it.
    ///
    /// Pass `relative_path` without a trailing slash, and use `is_dir` to distinguish known files from
    /// possible directories. Wildcards and attributes are treated conservatively.
    pub fn can_match_relative_path(&self, relative_path: &BStr, is_dir: Option<bool>) -> bool {
        if relative_path.is_empty() || self.patterns.is_empty() {
            return true;
        }
        let (exclusions, inclusions) = self
            .patterns
            .split_at(self.patterns.partition_point(|m| m.value.pattern.is_excluded()));
        if let Some(first) = inclusions.first() {
            let len = self.common_prefix_len.min(relative_path.len());
            if relative_path[..len] != first.value.pattern.path[..len] {
                return false;
            }
        }
        if exclusions
            .iter()
            .any(|m| m.value.pattern.always_matches() && m.value.pattern.attributes.is_empty())
        {
            return false;
        }
        inclusions.is_empty()
            || inclusions
                .iter()
                .any(|m| m.value.could_match_path(relative_path, is_dir))
    }
}

impl Spec {
    fn match_lexically(
        &self,
        glob: &gix_glob::Pattern,
        path: &BStr,
        is_dir: bool,
        is_gitlink: bool,
    ) -> Option<MatchKind> {
        let ignore_case = self.pattern.signature.contains(MagicSignature::ICASE);
        let prefix = self.pattern.prefix_directory();
        let always = self.pattern.always_matches();
        if (ignore_case || !always) && !prefix.is_empty() {
            // Git compares the working-directory prefix of an icase pathspec with its slash.
            let at_boundary = path
                .get(prefix.len())
                .map_or(is_dir || is_gitlink && !ignore_case, |b| *b == b'/');
            if !at_boundary || !path.starts_with(prefix) {
                return None;
            }
        }
        if always {
            return Some(Always);
        }

        let matches_literal = |pattern: &[u8], value: &[u8]| {
            if ignore_case {
                pattern.eq_ignore_ascii_case(value)
            } else {
                pattern == value
            }
        };
        let must_be_dir = self.pattern.signature.contains(MagicSignature::MUST_BE_DIR);
        let pattern_path = self.match_path();
        if let Some(pos) = self.wildcard_pos
            && let Some((head, suffix)) = path.split_at_checked(pos)
        {
            let mut mode = Mode::empty();
            mode.set(
                Mode::NO_MATCH_SLASH_LITERAL,
                self.pattern.search_mode == SearchMode::PathAwareGlob,
            );
            mode.set(Mode::IGNORE_CASE, ignore_case);
            // For a file, keep the pattern's slash. A path-aware `**/` can match it without consuming a slash.
            let glob = if !is_dir || path.ends_with(b"/") {
                self.slash_terminated_glob.as_ref().unwrap_or(glob)
            } else {
                glob
            };
            let start = prefix.len() + usize::from(!prefix.is_empty());
            if matches_literal(&pattern_path[start..pos], &head[start..]) && glob.matches(suffix.as_bstr(), mode) {
                return Some(WildcardMatch);
            }
        }

        let (head, rest) = path.split_at_checked(pattern_path.len())?;
        if !matches_literal(pattern_path, head) {
            return None;
        }
        match rest.first() {
            Some(b'/') => Some(Prefix),
            None if is_dir || is_gitlink || !must_be_dir => Some(Verbatim),
            _ => None,
        }
    }

    fn could_match_path(&self, path: &BStr, is_dir: Option<bool>) -> bool {
        if path.is_empty() || self.pattern.always_matches() {
            return true;
        }
        let pattern = &self.pattern;
        let pattern_path = self.match_path();
        let prefix_len = self.wildcard_pos.unwrap_or(pattern_path.len());
        let len = prefix_len.min(path.len());
        let same_prefix = if pattern.signature.contains(MagicSignature::ICASE) {
            let fixed_len = len.min(pattern.prefix_len);
            path[..fixed_len] == pattern_path[..fixed_len]
                && path[fixed_len..len].eq_ignore_ascii_case(&pattern_path[fixed_len..len])
        } else {
            path[..len] == pattern_path[..len]
        };
        if !same_prefix {
            return false;
        }
        if len < prefix_len {
            return is_dir != Some(false) && pattern_path[len] == b'/';
        }
        if self.wildcard_pos.is_some() {
            return true;
        }
        match path.get(len) {
            Some(b'/') => true,
            None => is_dir != Some(false) || !pattern.signature.contains(MagicSignature::MUST_BE_DIR),
            _ => false,
        }
    }
}
