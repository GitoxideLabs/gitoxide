use std::collections::HashMap;

use gix::diff::blob::{Algorithm, Diff, InternedInput, Interner, sources::words};

use super::parse::Item;

/// The share of tokens that two items must have in common to be a rename.
const MIN_SIMILARITY: f64 = 0.6;

/// How much work may still be done to find renames in all files rendered together, so that unusual ones can't block for
/// long.
#[derive(Debug, Clone, Copy)]
pub struct RenameBudget {
    /// The remaining steps of the diff algorithm, or of other work that takes about as long.
    /// The slowest inputs known use up the default in less than two seconds in a release build.
    pub steps: usize,
    /// Whether renames may be missing, as some items needed more steps than there were.
    pub exceeded: bool,
}

impl Default for RenameBudget {
    fn default() -> Self {
        RenameBudget {
            steps: 500_000_000,
            exceeded: false,
        }
    }
}

impl RenameBudget {
    /// Take `steps`, or return `None` and keep what is left for other items if they exceed it.
    fn spend(&mut self, steps: usize) -> Option<()> {
        let left = self.steps.checked_sub(steps);
        self.exceeded |= left.is_none();
        self.steps = left?;
        Some(())
    }
}

/// Pair the indices of items in `before` and `after` that are more similar to each other than to any other item.
/// Take the work this needs from `budget`. If it doesn't suffice, pair nothing, as comparing only some items could make
/// an ambiguous rename look unique.
pub(super) fn candidates(before: &[&Item], after: &[&Item], budget: &mut RenameBudget) -> Vec<(usize, usize)> {
    try_candidates(before, after, budget).unwrap_or_default()
}

fn try_candidates<'a>(
    before: &[&'a Item],
    after: &[&'a Item],
    budget: &mut RenameBudget,
) -> Option<Vec<(usize, usize)>> {
    if before.is_empty() || after.is_empty() {
        return Some(Vec::new());
    }
    let mut interner = Interner::default();
    let mut tokenize = |items: &[&'a Item]| -> Option<Vec<_>> {
        items
            .iter()
            .map(|item| Tokens::new(item, &mut interner, budget))
            .collect()
    };
    let (before_tokens, after_tokens) = (tokenize(before)?, tokenize(after)?);

    // Diffing is slow, so first see how similar each pair could be at most.
    let mut after_by_kind = HashMap::<_, Vec<_>>::new();
    for (right, new) in after_tokens.iter().enumerate() {
        after_by_kind.entry(new.kind).or_default().push((right, new));
    }
    let mut pairs = Vec::new();
    for (left, old) in before_tokens.iter().enumerate() {
        let Some(after) = after_by_kind.get(old.kind) else {
            continue;
        };
        budget.spend(after.len().saturating_mul(4))?;
        for &(right, new) in after {
            let shorter = old.sorted.len().min(new.sorted.len());
            if old.name == new.name || old.share_in_common(new, shorter) < MIN_SIMILARITY {
                continue;
            }
            budget.spend(old.sorted.len() + new.sorted.len())?;
            let bound = old.max_similarity(new);
            if bound >= MIN_SIMILARITY {
                // There can be millions of pairs, so keep them small, and limit them to what fits before doubling to 128 MiB.
                budget.spend(120)?;
                pairs.push((bound, left as u32, right as u32));
            }
        }
    }

    // Diff the most promising pairs first, so that others can be skipped.
    pairs.sort_unstable_by(|(a, ..), (b, ..)| b.total_cmp(a));
    let mut before_best = vec![(None, 0.0); before.len()];
    let mut after_best = vec![(None, 0.0); after.len()];
    for (bound, left, right) in pairs {
        let (left, right) = (left as usize, right as usize);
        // Even a tie changes nothing if the best score is already ambiguous.
        let settled = |(best, score): (Option<usize>, f64)| bound < score || (bound <= score && best.is_none());
        if settled(before_best[left]) && settled(after_best[right]) {
            continue;
        }
        let (old, new) = (&before_tokens[left], &after_tokens[right]);
        let total = old.sorted.len() + new.sorted.len();
        // Each token takes some time, which grows with the number of edits until the diff algorithm limits its search.
        // Make sure that the worst case is affordable, but only pay for what was needed.
        let steps = |edits: usize| total.saturating_mul((32 + edits / 4).min(1024)).saturating_add(1024);
        let unspent = *budget;
        budget.spend(steps(old.max_edits(new)))?;
        let common = old.common(new);
        *budget = unspent;
        budget.spend(steps(total - 2 * common))?;
        let score = old.share_in_common(new, common);
        if score < MIN_SIMILARITY {
            continue;
        }
        for (best, index) in [(&mut before_best[left], right), (&mut after_best[right], left)] {
            match score.total_cmp(&best.1) {
                std::cmp::Ordering::Greater => *best = (Some(index), score),
                std::cmp::Ordering::Equal => best.0 = None,
                std::cmp::Ordering::Less => {}
            }
        }
    }
    let unique = before_best.into_iter().enumerate().filter_map(|(left, (right, _))| {
        right
            .filter(|right| after_best[*right].0 == Some(left))
            .map(|right| (left, right))
    });
    Some(unique.collect())
}

/// The interned tokens of an item, so that comparing them doesn't depend on their length.
struct Tokens {
    kind: &'static str,
    name: u32,
    in_order: Vec<u32>,
    sorted: Vec<u32>,
}

impl Tokens {
    /// Intern the contents of `item` in `interner`, with its own name replaced by `None`.
    /// Return `None` if this exceeds `budget`.
    fn new<'a>(item: &'a Item, interner: &mut Interner<Option<&'a str>>, budget: &mut RenameBudget) -> Option<Self> {
        // Even whitespace, which isn't compared, takes time to split into tokens.
        budget.spend(item.content.len().saturating_mul(2))?;
        // Stop as soon as the budget is used up, as collecting all tokens could take much time and memory.
        let mut tokens = |text: &'a str| -> Option<Vec<_>> {
            words(text)
                .filter(|token| !token.chars().all(char::is_whitespace))
                .map(|token| budget.spend(20).map(|()| interner.intern(Some(token)).0))
                .collect()
        };
        let (content, name) = (tokens(&item.content)?, tokens(&item.name)?);
        // The name may have to be compared at every position.
        budget.spend(content.len().saturating_mul(name.len()))?;
        let mut in_order = Vec::with_capacity(content.len());
        let mut index = 0;
        while index < content.len() {
            if !name.is_empty() && content[index..].starts_with(&name) {
                // Recursive references should not make a function rename look like a body rewrite.
                in_order.push(interner.intern(None).0);
                index += name.len();
            } else {
                in_order.push(content[index]);
                index += 1;
            }
        }
        let mut sorted = in_order.clone();
        sorted.sort_unstable();
        Some(Tokens {
            kind: item.kind,
            name: interner.intern(Some(&item.name)).0,
            in_order,
            sorted,
        })
    }

    /// The number of tokens in common with `other` according to a diff.
    fn common(&self, other: &Self) -> usize {
        let mut input = InternedInput::default();
        input.update_before(self.in_order.iter().copied());
        input.update_after(other.in_order.iter().copied());
        let diff = Diff::compute(Algorithm::Myers, &input);
        self.in_order.len() - diff.count_removals() as usize
    }

    /// The most edits that a diff with `other` can find, which are those between their common start and end.
    fn max_edits(&self, other: &Self) -> usize {
        let (old, new) = (&self.in_order, &other.in_order);
        let same = |(old, new): &(&u32, &u32)| old == new;
        let start = old.iter().zip(new).take_while(same).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev());
        old.len() + new.len() - 2 * (start + end.take_while(same).count())
    }

    /// The share of tokens in common with `other` in any order, which is never less than according to a diff.
    fn max_similarity(&self, other: &Self) -> f64 {
        let (mut left, mut right, mut common) = (0, 0, 0);
        while let (Some(old), Some(new)) = (self.sorted.get(left), other.sorted.get(right)) {
            common += usize::from(old == new);
            left += usize::from(old <= new);
            right += usize::from(new <= old);
        }
        self.share_in_common(other, common)
    }

    fn share_in_common(&self, other: &Self, common: usize) -> f64 {
        2.0 * common as f64 / (self.sorted.len() + other.sorted.len()) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix::diff::blob::Token;
    use gix_testtools::TestResult;

    const UNLIMITED: RenameBudget = RenameBudget {
        steps: usize::MAX,
        exceeded: false,
    };

    fn candidates(before: &[&Item], after: &[&Item]) -> Vec<(usize, usize)> {
        super::candidates(before, after, &mut { UNLIMITED })
    }

    fn normalized(item: &Item) -> Vec<Option<&str>> {
        let mut interner = Interner::default();
        let tokens = Tokens::new(item, &mut interner, &mut { UNLIMITED }).expect("enough budget");
        tokens.in_order.iter().map(|token| interner[Token(*token)]).collect()
    }

    fn item(kind: &'static str, name: &str, content: &str) -> Item {
        Item {
            kind,
            name: name.into(),
            header: String::new(),
            footer: String::new(),
            content: content.into(),
            children: Vec::new(),
            test_only: false,
            contains_tests: false,
            parameters: None,
        }
    }

    #[test]
    fn exact_renames_ignore_whitespace_and_recursive_name_references() -> TestResult {
        let before = item("function", "old", "fn old() { old(); }");
        let after = item(
            "function",
            "new",
            "fn new() {
\tnew();
}",
        );
        assert_eq!(
            candidates(&[&before], &[&after]),
            [(0, 0)],
            "renaming the declaration and recursive calls preserves the function's identity"
        );
        Ok(())
    }

    #[test]
    fn renames_can_include_body_edits() -> TestResult {
        let before = item("function", "old", "fn old(value: u32) -> u32 { value + 1 }");
        let after = item("function", "new", "fn new(value: u32) -> u32 { value + 2 }");
        assert_eq!(
            candidates(&[&before], &[&after]),
            [(0, 0)],
            "a small body edit does not hide an otherwise similar rename"
        );
        Ok(())
    }

    #[test]
    fn equal_candidates_on_either_side_remain_unmatched() -> TestResult {
        let before = item("function", "old", "fn old() {}");
        let after = item("function", "new", "fn new() {}");
        let other = item("function", "other", "fn other() {}");
        assert!(
            candidates(&[&before], &[&after, &other]).is_empty(),
            "one old declaration cannot choose between equally similar replacements"
        );
        assert!(
            candidates(&[&before, &other], &[&after]).is_empty(),
            "a replacement cannot choose between equally similar old declarations"
        );
        Ok(())
    }

    #[test]
    fn exceeding_the_budget_leaves_all_items_unmatched() -> TestResult {
        let before = item("function", "old", "fn old() {}");
        let after = item("function", "new", "fn new() {}");
        let other = item("function", "other", "fn other() { unrelated(); }");
        let steps = |after: &[&Item]| {
            let mut budget = UNLIMITED;
            super::candidates(&[&before], after, &mut budget);
            usize::MAX - budget.steps
        };
        let needed = steps(&[&after, &other]);
        assert!(needed > steps(&[&after]), "each item adds to the work");
        for content in ["a b c d e f", "a"] {
            let different = |kind| item(kind, "different", content);
            assert!(
                steps(&[&different("function"); 1000]) > steps(&[&different("struct"); 1000]) + 3000,
                "pairs that are too different to be diffed take time as well, even if their lengths show it"
            );
        }
        let structure = item("struct", "", "");
        assert_eq!(
            steps(&[&structure; 1000]),
            steps(&[&structure]),
            "items of another kind don't use the budget, as they aren't even looked at"
        );
        let blank = item("function", "blank", &"\n".repeat(100_000));
        assert!(steps(&[&blank]) > 100_000, "splitting whitespace takes time as well");

        let mut budget = RenameBudget {
            steps: needed - 1,
            exceeded: false,
        };
        assert!(
            super::candidates(&[&before], &[&after, &other], &mut budget).is_empty(),
            "nothing is paired if not everything could be compared"
        );
        assert!(budget.exceeded, "the caller can tell that renames may be missing");
        Ok(())
    }

    #[test]
    fn similar_items_use_little_of_the_budget() -> TestResult {
        let all = RenameBudget::default().steps;
        // Diffing them would exceed the budget if they were entirely different.
        let huge = "!".repeat(all / 1024 / 2);
        // This is affordable, but not repeatedly.
        let large = "!".repeat(all / 1024 / 4);
        for (before, after) in [
            (format!("{huge} a {huge}"), format!("{huge} b {huge}")),
            (format!("a {large} b"), format!("c {large} d")),
        ] {
            let (before, after) = (item("function", "old", &before), item("function", "new", &after));
            let mut budget = RenameBudget::default();
            for _ in 0..3 {
                assert_eq!(
                    super::candidates(&[&before], &[&after], &mut budget),
                    [(0, 0)],
                    "only the work that was needed is deducted, and the common start and end never need more"
                );
            }
            assert!(
                all - budget.steps > 3 * 2 * large.len() * 50,
                "each token takes time to collect and to diff, even in similar items"
            );
        }
        Ok(())
    }

    #[test]
    fn items_that_may_exceed_the_budget_leave_it_to_others() -> TestResult {
        let body = "!".repeat(RenameBudget::default().steps / 1024);
        let huge = item("function", "old", &format!("a {body} b"));
        let other = item("function", "new", &format!("c {body} d"));
        let mut budget = RenameBudget::default();
        assert!(
            super::candidates(&[&huge], &[&other], &mut budget).is_empty() && budget.exceeded,
            "items aren't diffed if that could take too long, as it isn't known yet that they are similar"
        );
        assert_eq!(
            super::candidates(
                &[&item("function", "old", "fn old() {}")],
                &[&item("function", "new", "fn new() {}")],
                &mut budget
            ),
            [(0, 0)],
            "renames can still be found elsewhere"
        );
        assert!(budget.exceeded, "renames may still be missing");
        Ok(())
    }

    #[test]
    fn many_small_items_without_similarities_use_little_of_the_budget() -> TestResult {
        let items = |name: &str| -> Vec<_> {
            (0..2500)
                .map(|index| item("function", &format!("{name}{index}"), &format!("{name}_body_{index}")))
                .collect()
        };
        let (before, after) = (items("old"), items("new"));
        let (before, after): (Vec<_>, Vec<_>) = (before.iter().collect(), after.iter().collect());
        let mut budget = RenameBudget::default();
        super::candidates(&before, &after, &mut budget);
        assert!(
            budget.steps > RenameBudget::default().steps / 10 * 9,
            "pairs that are rejected right away aren't kept, so they cost little"
        );

        let large = item("function", "large", &"!".repeat(100_000));
        let steps = |before: &Item| {
            let mut budget = RenameBudget::default();
            super::candidates(&[before], &after, &mut budget);
            RenameBudget::default().steps - budget.steps
        };
        assert!(
            steps(&large) < steps(before[0]) + 100_000 * 30,
            "items of very different lengths can't be similar, so their tokens aren't compared"
        );
        Ok(())
    }

    #[test]
    fn items_with_better_matches_are_not_diffed_with_each_other() -> TestResult {
        let items = |name: &str| -> Vec<_> {
            (0..50)
                .map(|index| {
                    let body = format!("unique_{index}; {}", "shared ".repeat(1000 + 40 * index));
                    item(
                        "function",
                        &format!("{name}{index}"),
                        &format!("fn {name}{index}() {{ {body} }}"),
                    )
                })
                .collect()
        };
        let (before, after) = (items("old"), items("new"));
        let (before, after): (Vec<_>, Vec<_>) = (before.iter().collect(), after.iter().collect());
        // Most of them are similar enough to be renames, and diffing each with each would take several times the budget.
        assert_eq!(
            super::candidates(&before, &after, &mut RenameBudget::default()),
            (0..50).map(|index| (index, index)).collect::<Vec<_>>(),
            "all renames are found within the budget"
        );

        let ambiguous = |name: &str| -> Vec<_> {
            (0..1000)
                .map(|index| {
                    item(
                        "function",
                        &format!("{name}{index}"),
                        &format!("fn {name}{index}() {{ same(); }}"),
                    )
                })
                .chain([item(
                    "function",
                    name,
                    &format!("fn {name}() {{ different(1, 2, 3); }}"),
                )])
                .collect()
        };
        let (before, after) = (ambiguous("old"), ambiguous("new"));
        let (before, after): (Vec<_>, Vec<_>) = (before.iter().collect(), after.iter().collect());
        let mut budget = RenameBudget::default();
        assert_eq!(
            super::candidates(&before, &after, &mut budget),
            [(1000, 1000)],
            "ambiguous items don't use up the budget"
        );
        assert!(
            RenameBudget::default().steps - budget.steps > 1000 * 1000 * 100,
            "each pair that is kept takes memory, which is limited as well"
        );
        Ok(())
    }

    #[test]
    fn skipping_diffs_does_not_change_which_renames_are_found() -> TestResult {
        // The seed is fixed so that failures are reproducible.
        let mut state = 1u32;
        let mut random = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        let mut found = 0;
        for _ in 0..300 {
            // Few different words in short items make ties and ambiguous matches common.
            let mut items = |name: &str| -> Vec<_> {
                (0..5)
                    .map(|index| {
                        let words: Vec<_> = (0..3 + random(6))
                            .map(|_| ["a", "b", "c"][random(3) as usize])
                            .collect();
                        item("function", &format!("{name}{index}"), &words.join(" "))
                    })
                    .collect()
            };
            let (before, after) = (items("old"), items("new"));
            let (before, after): (Vec<_>, Vec<_>) = (before.iter().collect(), after.iter().collect());

            let mut scores = Vec::new();
            for (left, old) in before.iter().enumerate() {
                for (right, new) in after.iter().enumerate() {
                    let mut interner = Interner::default();
                    let [old, new] = [old, new]
                        .map(|item| Tokens::new(item, &mut interner, &mut { UNLIMITED }).expect("enough budget"));
                    scores.push((left, right, old.share_in_common(&new, old.common(&new))));
                }
            }
            let expected: Vec<_> = scores
                .iter()
                .filter(|(left, right, score)| {
                    *score >= MIN_SIMILARITY
                        && scores.iter().all(|(other_left, other_right, other)| {
                            (left == other_left) == (right == other_right) || other < score
                        })
                })
                .map(|(left, right, _)| (*left, *right))
                .collect();
            assert_eq!(candidates(&before, &after), expected, "{before:?} {after:?}");
            found += expected.len();
        }
        assert!(
            found > 100,
            "the items are similar enough for the comparison to be meaningful"
        );
        Ok(())
    }

    #[test]
    fn tokens_are_only_collected_while_the_budget_lasts() -> TestResult {
        let words: Vec<_> = (0..1000).map(|index| format!("word{index}")).collect();
        let content = words.join(" ");
        let item = item("function", "name", &content);
        let mut interner = Interner::default();
        let mut budget = RenameBudget {
            steps: 2 * content.len() + 100,
            exceeded: false,
        };
        assert!(
            Tokens::new(&item, &mut interner, &mut budget).is_none(),
            "the budget only suffices for splitting the content"
        );
        assert!(
            interner.num_tokens() <= 10,
            "no time or memory is spent on tokens that can't be paid for"
        );
        Ok(())
    }

    #[test]
    fn looking_for_long_names_uses_the_budget() -> TestResult {
        let name = "a ".repeat(40_000);
        let mut budget = RenameBudget::default();
        assert!(
            Tokens::new(&item("heading", &name, &name), &mut Interner::default(), &mut budget).is_none(),
            "repetitive names could be compared for too long at every position"
        );
        assert!(budget.exceeded, "the caller can tell that renames may be missing");
        Ok(())
    }

    #[test]
    fn different_kinds_and_unchanged_names_are_not_renames() -> TestResult {
        let before = item("function", "old", "old");
        let after = item("struct", "new", "new");
        assert!(
            candidates(&[&before], &[&after]).is_empty(),
            "matching token sequences cannot rename a function into a struct"
        );
        assert!(
            candidates(&[&before], &[&before]).is_empty(),
            "ordinary matching handles unchanged names"
        );
        Ok(())
    }

    #[test]
    fn unicode_and_multiword_names_are_normalized_without_substring_replacement() -> TestResult {
        let before = item("function", "café", "fn café() { café(); } ");
        let after = item("function", "茶", "fn 茶() { 茶(); }");
        assert_eq!(
            candidates(&[&before], &[&after]),
            [(0, 0)],
            "Unicode names are complete word tokens"
        );
        let heading = item(
            "heading",
            "Old title",
            "# Old title
An Old title appears here.",
        );
        assert_eq!(
            normalized(&heading).iter().filter(|token| token.is_none()).count(),
            2,
            "multiword declaration names are normalized as complete token sequences"
        );
        assert_eq!(
            normalized(&item("function", "old", "oldish old")),
            [Some("oldish"), None],
            "name normalization never rewrites part of another identifier"
        );
        Ok(())
    }
}
