pub(crate) const MAX_SCORE: u16 = super::Similarity::MAX_SCORE;

/// The number of values a span hash can have.
const NUM_HASHES: usize = 107_927;

/// An order-independent byte-span signature for Git-style rename/copy similarity (`diffcore-delta.c`).
///
/// Unlike the Myers and Histogram algorithms in `gix-imara-diff`, this does not align lines or produce
/// an edit sequence. It estimates how many bytes two files share, even when spans have moved. The
/// rewrite tracker caches each file's signature so it can compare many candidate pairs without
/// repeatedly hashing their contents or computing line diffs.
///
/// # Building a signature
///
/// * Split the input after each newline (including the newline) or after 64 counted bytes, whichever
///   comes first. Include any final partial span. For text, skip a CR immediately before LF, both when
///   hashing and counting bytes; for binary input, keep every byte. Both modes split at newlines.
/// * Hash each span using two 32-bit accumulators mixed with shifts, XORs and wrapping addition.
///   Reduce their final values to `(first + second * 0x61) % 107_927`, with wrapping arithmetic before
///   the reduction, then reset both accumulators for the next span.
/// * For each hash, sum the byte lengths of all spans with that hash, not their number of occurrences.
///   Store these totals sorted by hash, along with the input's original size before CRLF normalization.
///
/// [`similarity()`](Self::similarity) intersects these byte counts to obtain a score. Span order is
/// deliberately discarded: rearranging complete spans can still score 100%. Hash collisions also
/// count as shared bytes without checking the original content, so even 100% is not proof of equality.
/// This byte-count histogram is distinct from the Histogram *diff algorithm*, which finds an ordered
/// sequence of changes.
///
/// For `n` input bytes in `s` spans, construction takes `O(n + s log s)` time. It needs `O(s)` space, yet
/// never more than for twice the number of possible hashes, and keeps one entry per distinct hash.
/// Comparing signatures takes linear time in their combined number of distinct hashes.
#[derive(Debug)]
pub(crate) struct Signature {
    size: usize,
    spans: Vec<(u32, usize)>,
}

impl Signature {
    pub(crate) fn new(data: &[u8], is_binary: bool) -> Self {
        let mut spans = Vec::new();
        let mut add_span = |first: u32, second: u32, len| {
            let hash = first.wrapping_add(second.wrapping_mul(0x61)) % NUM_HASHES as u32;
            spans.push((hash, len));
            // Let the number of hashes bound the memory needed for huge inputs, not their number of spans.
            if spans.len() == 2 * NUM_HASHES {
                merge_equal_hashes(&mut spans);
            }
        };
        let (mut first, mut second) = (0u32, 0u32);
        let mut len = 0;
        for (idx, &byte) in data.iter().enumerate() {
            if !is_binary && byte == b'\r' && data.get(idx + 1) == Some(&b'\n') {
                continue;
            }
            let previous = first;
            first = ((first << 7) ^ (second >> 25)).wrapping_add(u32::from(byte));
            second = (second << 7) ^ (previous >> 25);
            len += 1;
            if len == 64 || byte == b'\n' {
                add_span(first, second, len);
                len = 0;
                first = 0;
                second = 0;
            }
        }
        if len != 0 {
            add_span(first, second, len);
        }
        merge_equal_hashes(&mut spans);
        spans.shrink_to_fit();
        Signature {
            size: data.len(),
            spans,
        }
    }

    /// Return the original input size, including any CR bytes skipped while building the signature.
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// Estimate shared content as a symmetric score in `0..=60_000`.
    ///
    /// Merge-walk the sorted hashes, adding `min(source_bytes, destination_bytes)` for each matching
    /// hash to the estimated number of copied bytes. Taking the minimum prevents repeated spans in
    /// one file from contributing more bytes than the other file contains for that hash.
    ///
    /// The score is `floor(copied_bytes * 60_000 / max(source_size, destination_size))`, using original
    /// input sizes even when CRLF normalization reduced the counted bytes. If either input is empty,
    /// return zero; the rewrite tracker handles the policy for matching two empty files separately.
    pub(crate) fn similarity(&self, other: &Self) -> u16 {
        let max_size = self.size.max(other.size);
        if max_size == 0 {
            return 0;
        }
        let mut destinations = other.spans.iter();
        let mut destination = destinations.next();
        let mut copied = 0;
        for &(src_hash, src_count) in &self.spans {
            while let Some(&(dst_hash, _)) = destination {
                if dst_hash >= src_hash {
                    break;
                }
                destination = destinations.next();
            }
            let Some(&(dst_hash, dst_count)) = destination else {
                break;
            };
            if src_hash == dst_hash {
                copied += src_count.min(dst_count);
                destination = destinations.next();
            }
        }
        score(copied, max_size)
    }
}

/// The byte counts of a [`Signature`] by span hash, to compare that signature to many others.
///
/// Looking up the spans of another signature here is cheaper than walking both sorted span lists with
/// comparisons that are hard to predict. A bitset small enough for the L1 cache tells which `counts`
/// are valid. Thus runs of spans without a counterpart, which are common when comparing unrelated files,
/// don't access `counts` at all, and `counts` never has to be cleared either.
#[derive(Default)]
pub(crate) struct SpanCounts {
    size: usize,
    present: Vec<u64>,
    dirty_words: Vec<usize>,
    counts: Vec<usize>,
}

impl SpanCounts {
    /// Replace the previous counts with those of `signature`.
    pub(crate) fn assign(&mut self, signature: &Signature) {
        self.size = signature.size;
        self.present.resize(NUM_HASHES.div_ceil(64), 0);
        self.counts.resize(NUM_HASHES, 0);
        // Most small inputs set only a handful of words. Don't clear the entire bitset for each one.
        for word in self.dirty_words.drain(..) {
            self.present[word] = 0;
        }
        for &(hash, count) in &signature.spans {
            let word = hash as usize / 64;
            if self.present[word] == 0 {
                self.dirty_words.push(word);
            }
            self.present[word] |= 1 << (hash % 64);
            self.counts[hash as usize] = count;
        }
    }

    /// Return the [similarity](Signature::similarity()) of `other` and the [assigned](Self::assign()) signature.
    pub(crate) fn similarity(&self, other: &Signature) -> u16 {
        let max_size = self.size.max(other.size);
        if max_size == 0 {
            return 0;
        }
        let mut copied = 0;
        for spans in other.spans.chunks(8) {
            // Rule out multiple spans at once, with a single branch that is easy to predict.
            if spans.iter().fold(0, |any, &(hash, _)| any | self.is_present(hash)) == 0 {
                continue;
            }
            for &(hash, count) in spans {
                // The counts of absent hashes are stale, so they must not contribute.
                copied += count.min(self.counts[hash as usize]) * self.is_present(hash) as usize;
            }
        }
        score(copied, max_size)
    }

    fn is_present(&self, hash: u32) -> u64 {
        self.present[hash as usize / 64] >> (hash % 64) & 1
    }
}

/// Sort `spans` by hash and add up the byte counts of those with the same hash.
fn merge_equal_hashes(spans: &mut Vec<(u32, usize)>) {
    spans.sort_unstable_by_key(|&(hash, _)| hash);
    spans.dedup_by(|span, previous| {
        let has_same_hash = span.0 == previous.0;
        if has_same_hash {
            previous.1 += span.1;
        }
        has_same_hash
    });
}

fn score(copied: usize, max_size: usize) -> u16 {
    match (copied as u64).checked_mul(u64::from(MAX_SCORE)) {
        Some(scaled) => (scaled / max_size as u64) as u16,
        None => ((copied as u128 * u128::from(MAX_SCORE)) / max_size as u128) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SCORE, NUM_HASHES, Signature, SpanCounts};

    #[test]
    fn span_order_does_not_affect_similarity() -> gix_error::TestResult {
        let src = Signature::new(
            b"alpha
beta
tail",
            false,
        );
        let dst = Signature::new(
            b"beta
alpha
tail",
            false,
        );
        assert_eq!(
            src.similarity(&dst),
            MAX_SCORE,
            "the final partial span also contributes"
        );
        Ok(())
    }

    #[test]
    fn repeated_spans_only_count_the_bytes_present_in_both_files() -> gix_error::TestResult {
        let src = Signature::new(
            b"same
same
other
",
            false,
        );
        let dst = Signature::new(
            b"same
other
other
",
            false,
        );
        assert_eq!(
            src.similarity(&dst),
            38_823,
            "eleven common bytes out of seventeen, rounded down"
        );
        assert_eq!(dst.similarity(&src), src.similarity(&dst), "similarity is symmetric");
        Ok(())
    }

    #[test]
    fn crlf_is_normalized_only_when_hashing_text() -> gix_error::TestResult {
        let text = Signature::new(b"abc\r\n", false);
        let binary = Signature::new(b"abc\r\n", true);
        let lf = Signature::new(b"abc\n", false);
        assert_eq!(
            text.similarity(&lf),
            48_000,
            "CR is omitted from counts, but the denominator uses raw bytes"
        );
        assert_eq!(binary.similarity(&lf), 0, "binary CRLF remains part of the hashed span");
        assert_eq!(text.size(), 5, "raw size is available for the size-delta precheck");
        Ok(())
    }

    #[test]
    fn long_lines_and_binary_data_are_split_at_64_bytes() -> gix_error::TestResult {
        let mut src = vec![b'x'; 64];
        let mut dst = src.clone();
        src.extend_from_slice(b"old");
        dst.extend_from_slice(b"new");
        assert_eq!(
            Signature::new(&src, true).similarity(&Signature::new(&dst, true)),
            57_313,
            "the unchanged 64-byte span contributes even without a newline"
        );
        assert_eq!(
            Signature::new(&[0xff; 64], true).spans,
            [(12_233, 64)],
            "span hashes use 32-bit wrapping arithmetic"
        );
        Ok(())
    }

    #[test]
    fn hash_collisions_count_as_copied_bytes() -> gix_error::TestResult {
        let src = Signature::new(b"   ", false);
        let dst = Signature::new(b"&k7", false);
        assert_eq!(src.spans, [(96_708, 3)], "Git reduces span hashes modulo 107927");
        assert_eq!(
            src.similarity(&dst),
            MAX_SCORE,
            "Git's similarity estimate intentionally permits hash collisions"
        );
        assert_eq!(
            Signature::new(b"", false).similarity(&src),
            0,
            "empty content cannot provide copied bytes"
        );
        Ok(())
    }

    #[test]
    fn span_subsets_match_a_direct_intersection() -> gix_error::TestResult {
        let signature = |spans: &[(u32, usize)], mask| {
            let spans: Vec<_> = spans
                .iter()
                .enumerate()
                .filter_map(|(idx, &span)| (mask & (1 << idx) != 0).then_some(span))
                .collect();
            Signature {
                size: spans.iter().map(|&(_, count)| count).sum(),
                spans,
            }
        };
        let mut destination_counts = SpanCounts::default();
        for source_mask in 0..16 {
            let source = signature(&[(1, 3), (3, 7), (7, 11), (9, 19)], source_mask);
            for destination_mask in 0..16 {
                let destination = signature(&[(1, 5), (3, 3), (7, 17), (9, 13)], destination_mask);
                let copied: usize = source
                    .spans
                    .iter()
                    .filter_map(|&(hash, count)| {
                        destination
                            .spans
                            .iter()
                            .find(|&&(other, _)| hash == other)
                            .map(|&(_, other_count)| count.min(other_count))
                    })
                    .sum();
                let size = source.size.max(destination.size);
                let expected = if size == 0 {
                    0
                } else {
                    (copied as u128 * u128::from(MAX_SCORE) / size as u128) as u16
                };
                assert_eq!(
                    (source.similarity(&destination), destination.similarity(&source)),
                    (expected, expected),
                    "all empty, equal, interleaved and disjoint subsets agree for {source_mask}/{destination_mask}"
                );
                destination_counts.assign(&destination);
                assert_eq!(
                    destination_counts.similarity(&source),
                    expected,
                    "counts of previously assigned subsets don't affect {source_mask}/{destination_mask}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn span_counts_score_like_signatures() -> gix_error::TestResult {
        let signature = |lines: &mut dyn Iterator<Item = usize>, eol: &str, is_binary| {
            let data = lines
                .map(|line| format!("line {line}{eol}"))
                .collect::<Vec<_>>()
                .concat();
            Signature::new(data.as_bytes(), is_binary)
        };
        let signatures = [
            signature(&mut (0..0), "\n", false),
            signature(&mut (0..1), "\n", false),
            signature(&mut (0..8), "\n", false),
            signature(&mut (0..9), "\n", false),
            signature(&mut (0..40), "\n", false),
            signature(&mut (0..40), "\r\n", false),
            signature(&mut (0..40), "\r\n", true),
            signature(&mut (0..40).step_by(2), "\n", false),
            signature(&mut (1..40).step_by(9), "\n", false),
            signature(&mut (15..17), "\n", false),
            signature(&mut (30..60), "\n", false),
            signature(&mut (0..40).chain(0..40), "\n", false),
            Signature {
                size: 2,
                spans: vec![(0, 1), (NUM_HASHES as u32 - 1, 1)],
            },
        ];
        let mut destination_counts = SpanCounts::default();
        let mut scores = std::collections::BTreeSet::new();
        for destination in &signatures {
            destination_counts.assign(destination);
            for source in &signatures {
                let score = source.similarity(destination);
                assert_eq!(
                    destination_counts.similarity(source),
                    score,
                    "matching spans are found wherever they are among the {} spans of the source",
                    source.spans.len()
                );
                scores.insert(score);
            }
        }
        assert!(
            scores.len() > 20,
            "the signatures overlap in many different ways: {scores:?}"
        );
        Ok(())
    }

    #[test]
    fn spans_of_huge_inputs_are_merged_early() -> gix_error::TestResult {
        let lines = (0..1000).map(|line| format!("{line}\n")).collect::<Vec<_>>().concat();
        let repeats = 2 * NUM_HASHES / 1000 + 10;
        let once = Signature::new(lines.as_bytes(), false);
        let repeated = Signature::new(lines.repeat(repeats).as_bytes(), false);
        assert!(
            once.spans.len() > 900,
            "nearly all lines have their own hash, so merging them is observable"
        );
        assert_eq!(
            repeated.spans,
            once.spans
                .iter()
                .map(|&(hash, count)| (hash, count * repeats))
                .collect::<Vec<_>>(),
            "byte counts are complete even if there are more spans than are kept before merging those with equal hashes"
        );
        Ok(())
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn large_counts_keep_integer_precision_and_do_not_overflow() -> gix_error::TestResult {
        let boundary = usize::MAX / usize::from(MAX_SCORE);
        let mut destination_counts = SpanCounts::default();
        for copied in [1, boundary - 1, boundary, boundary + 1, usize::MAX - 1, usize::MAX] {
            let source = Signature {
                size: copied,
                spans: vec![(1, copied)],
            };
            for size in [copied, copied.saturating_add(1), usize::MAX] {
                let mut destination = Signature {
                    size,
                    spans: vec![(1, copied)],
                };
                if size > copied {
                    destination.spans.push((2, size - copied));
                }
                let expected = (copied as u128 * u128::from(MAX_SCORE) / size as u128) as u16;
                assert_eq!(
                    source.similarity(&destination),
                    expected,
                    "scoring {copied} copied bytes out of {size} uses exact integer arithmetic"
                );
                destination_counts.assign(&destination);
                assert_eq!(
                    destination_counts.similarity(&source),
                    expected,
                    "span counts score {copied} copied bytes out of {size} with the same arithmetic"
                );
            }
        }
        Ok(())
    }
}
