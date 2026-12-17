use gix_error::Result;
use std::path::Path;

use crate::{MagicSignature, Pattern, Search, SearchMode, search::Spec};

/// Create a new specification to support matches from `pathspec`, [normalizing](Pattern::normalize()) it with `prefix` and `root`.
fn mapping_from_pattern(
    mut pathspec: Pattern,
    prefix: &Path,
    root: &Path,
    sequence_number: usize,
) -> Result<gix_glob::search::pattern::Mapping<Spec>> {
    let extra_top_slashes = if pathspec.signature.contains(MagicSignature::TOP) {
        pathspec.path.iter().rev().take_while(|&&byte| byte == b'/').count()
    } else {
        0
    };
    let top_directory = pathspec
        .signature
        .contains(MagicSignature::TOP | MagicSignature::MUST_BE_DIR)
        .then(|| pathspec.path.clone());
    pathspec.normalize(prefix, root)?;
    let suffix = &pathspec.path[pathspec.prefix_len..];
    let suffix = suffix.strip_prefix(b"/").unwrap_or(suffix);
    let mut glob = gix_glob::Pattern::from_bytes_without_negation(suffix).unwrap_or_else(|| gix_glob::Pattern {
        text: suffix.into(),
        mode: gix_glob::pattern::Mode::empty(),
        first_wildcard_pos: None,
    });

    let wildcard_pos = glob
        .first_wildcard_pos
        .filter(|_| pathspec.search_mode != SearchMode::Literal)
        .map(|pos| {
            // Pathspec wildmatch starts at the first wildcard, so a leading `**` can span `/`.
            glob.text.drain(..pos);
            glob.first_wildcard_pos = Some(0);
            pathspec.path.len() - suffix.len() + pos
        });
    let slash_terminated_glob = (wildcard_pos.is_some() && pathspec.signature.contains(MagicSignature::MUST_BE_DIR))
        .then(|| {
            let mut glob = glob.clone();
            // Top magic keeps the original slash spelling, including slashes removed by normalization.
            glob.text.extend(std::iter::repeat_n(b'/', 1 + extra_top_slashes));
            glob
        });
    Ok(gix_glob::search::pattern::Mapping {
        pattern: glob,
        value: Spec {
            wildcard_pos,
            slash_terminated_glob,
            top_directory_spelling_changed: top_directory.is_some_and(|path| path != pathspec.path),
            attrs_match: {
                (!pathspec.attributes.is_empty()).then(|| {
                    let mut out = gix_attributes::search::Outcome::default();
                    out.initialize_with_selection(
                        &Default::default(),
                        pathspec.attributes.iter().map(|a| a.name.as_str()),
                    );
                    out
                })
            },
            pattern: pathspec,
        },
        sequence_number,
    })
}

fn common_prefix_len(patterns: &[gix_glob::search::pattern::Mapping<Spec>]) -> usize {
    let mut count = 0;
    let len = patterns
        .iter()
        .filter(|p| !p.value.pattern.is_excluded())
        .map(|p| {
            count += 1;
            p.value.case_sensitive_prefix_len()
        })
        .min()
        .unwrap_or_default();

    if len == 0 {
        return 0;
    }

    let mut max_len = len;
    if count < 2 {
        return max_len;
    }

    let mut patterns = patterns
        .iter()
        .filter(|p| !p.value.pattern.is_excluded())
        .map(|p| &p.value.pattern.path);
    let base = &patterns.next().expect("at least two patterns");
    for path in patterns {
        for (idx, (a, b)) in base[..max_len].iter().zip(path[..max_len].iter()).enumerate() {
            if *a != *b {
                max_len = idx;
                break;
            }
        }
    }
    max_len
}

/// Lifecycle
impl Search {
    /// Create a search from ready-made `pathspecs`, and [normalize](Pattern::normalize()) them with `prefix` and `root`.
    /// `root` is the absolute path to the worktree root, if available, or the `git_dir` in case of bare repositories.
    /// If `pathspecs` doesn't yield any pattern, we will match everything automatically. If `prefix` is also provided and not empty,
    /// an artificial pattern will be added to yield all.
    pub fn from_specs(
        pathspecs: impl IntoIterator<Item = Pattern>,
        prefix: Option<&std::path::Path>,
        root: &std::path::Path,
    ) -> Result<Self> {
        fn inner(
            pathspecs: &mut dyn Iterator<Item = Pattern>,
            prefix: Option<&std::path::Path>,
            root: &std::path::Path,
        ) -> Result<Search> {
            let prefix = prefix.unwrap_or(std::path::Path::new(""));
            let mut patterns = pathspecs
                .enumerate()
                .map(|(idx, pattern)| mapping_from_pattern(pattern, prefix, root, idx))
                .collect::<std::result::Result<Vec<_>, _>>()?;

            if patterns.is_empty() && !prefix.as_os_str().is_empty() {
                patterns.push(mapping_from_pattern(
                    Pattern::from_literal(&[], MagicSignature::MUST_BE_DIR),
                    prefix,
                    root,
                    0,
                )?);
            }

            // Excludes should always happen first so we know a match is authoritative (otherwise we could find a non-excluding match first).
            patterns.sort_by(|a, b| {
                a.value
                    .pattern
                    .is_excluded()
                    .cmp(&b.value.pattern.is_excluded())
                    .reverse()
            });

            let common_prefix_len = common_prefix_len(&patterns);
            Ok(Search {
                all_patterns_are_excluded: patterns.iter().all(|s| s.value.pattern.is_excluded()),
                patterns,
                match_all: Pattern {
                    nil: true,
                    ..Default::default()
                },
                source: None,
                common_prefix_len,
                match_exclusions_as_results: false,
                traversal_path: Default::default(),
            })
        }
        inner(&mut pathspecs.into_iter(), prefix, root)
    }

    /// Use an implicit include under `prefix` within `root` while positive patterns are applied to walk results.
    /// If no prefix is given, the implicit include covers all of `root`. `root` is the absolute path to
    /// the worktree root, or the Git directory for a bare repository.
    /// Retain the original exclusions and match them against directory names as they appear in results.
    pub fn exclusions_for_result_traversal(&self, prefix: Option<&Path>, root: &Path) -> Result<Self> {
        let mut scope = Self::from_specs([], prefix, root)?;
        scope.match_exclusions_as_results = true;
        scope.patterns.splice(
            ..0,
            self.patterns
                .iter()
                .take_while(|mapping| mapping.value.pattern.is_excluded())
                .cloned(),
        );
        Ok(scope)
    }

    /// Obtain ownership of the normalized pathspec patterns that were used for the search.
    pub fn into_patterns(self) -> impl Iterator<Item = Pattern> {
        self.patterns.into_iter().map(|p| p.value.pattern)
    }
}
