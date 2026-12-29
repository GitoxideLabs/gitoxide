pub(crate) const MAX_SCORE: u16 = super::Similarity::MAX_SCORE;

/// Prime modulus used by Git's `diffcore-delta.c` span hash (`107_927 < 2^17`).
const HASH_MOD: u32 = 107_927;
/// Multiplier for the high 32-bit accumulator when reducing to `HASH_MOD`.
const HASH_HIGH_MUL: u32 = 0x61;
/// Maximum counted bytes in a single span before emitting.
const SPAN_MAX_LEN: usize = 64;
/// Bit width reserved for span length `1..=64` in packed `(hash << 7) | len` entries.
/// Since `HASH_MOD < 2^17`, packed entries fit cleanly in 24 bits (`< 2^24`).
const PACK_LEN_BITS: u32 = 7;
const PACK_LEN_MASK: u32 = (1 << PACK_LEN_BITS) - 1;
/// Low radix pass width (`512` buckets); the high pass needs `ceil(107_927 / 512) = 211 <= 256` buckets.
const RADIX_LOW_BITS: u32 = 9;
const RADIX_LOW_BUCKETS: usize = 1 << RADIX_LOW_BITS;
const RADIX_LOW_MASK: usize = RADIX_LOW_BUCKETS - 1;
const RADIX_HIGH_SHIFT: u32 = PACK_LEN_BITS + RADIX_LOW_BITS;
const RADIX_HIGH_BUCKETS: usize = 256;
/// Switch from `sort_unstable` to 2-pass LSB radix sort once a batch reaches this many spans.
const RADIX_THRESHOLD: usize = 512;
/// Inline buffer capacity (`256` bytes on the stack) so small files avoid transient heap allocation.
const STACK_CAP: usize = 64;
/// Cap pending raw spans (~512 KiB) before coalescing so worst-case memory stays `O(k)` distinct hashes.
const FLUSH_LIMIT: usize = 131_072;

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
/// For `n` input bytes and `k` distinct hashes, construction takes `O(n + k log k)` time (`O(n + k)`
/// above the radix-sort threshold) and `O(k)` space. Comparing signatures takes linear time in their
/// combined number of distinct hashes.
#[derive(Debug)]
pub(crate) struct Signature {
    size: usize,
    spans: Vec<(u32, usize)>,
}

/// Find the offset of the first `b'\n'` byte in `bytes`, scanning 8 bytes at a time with SWAR.
#[inline]
fn find_nl_swar(bytes: &[u8]) -> Option<usize> {
    const LF_MASK: u64 = 0x0a0a_0a0a_0a0a_0a0a;
    const LO_ONES: u64 = 0x0101_0101_0101_0101;
    const HI_BITS: u64 = 0x8080_8080_8080_8080;

    let (chunks, tail) = bytes.as_chunks::<8>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let x = u64::from_le_bytes(*chunk) ^ LF_MASK;
        let has_zero = x.wrapping_sub(LO_ONES) & !x & HI_BITS;
        if has_zero != 0 {
            return Some(idx * 8 + (has_zero.trailing_zeros() >> 3) as usize);
        }
    }
    let base = chunks.len() * 8;
    for (offset, &byte) in tail.iter().enumerate() {
        if byte == b'\n' {
            return Some(base + offset);
        }
    }
    None
}

/// Advance the packed `(second << 32) | first` rolling-hash state by one `byte`.
///
/// `acc.rotate_left(7)` computes both cross-32-bit shifts in one instruction; masking the upper
/// 32 bits before ORing the 32-bit wrapping sum suppresses carry from bit 31 into bit 32 so the
/// result matches Git's independent 32-bit `first`/`second` accumulators for all inputs.
#[inline]
fn step_u64rot(acc: u64, byte: u8) -> u64 {
    let rot = acc.rotate_left(7);
    let lo = (rot as u32).wrapping_add(u32::from(byte));
    (rot & 0xffff_ffff_0000_0000) | u64::from(lo)
}

#[inline]
fn finalize_u64rot(acc: u64) -> u32 {
    let first = acc as u32;
    let second = (acc >> 32) as u32;
    first.wrapping_add(second.wrapping_mul(HASH_HIGH_MUL)) % HASH_MOD
}

/// Compute the exact rolling-hash state after the first 4 bytes of `prefix` starting from `(0, 0)`.
///
/// Because `0xff * (2^21 + 2^14 + 2^7 + 1) < 2^29`, the first 4 steps cannot overflow `u32` or
/// shift bits into `second`.
#[inline]
fn prefix4_acc(prefix: [u8; 4]) -> u64 {
    let f4 = (u32::from(prefix[0]) << 21)
        + (u32::from(prefix[1]) << 14)
        + (u32::from(prefix[2]) << 7)
        + u32::from(prefix[3]);
    u64::from(f4)
}

#[inline]
fn hash_slice_acc(bytes: &[u8]) -> u64 {
    let (mut acc, rest) = match bytes.split_first_chunk::<4>() {
        Some((&prefix, rest)) => (prefix4_acc(prefix), rest),
        None => (0, bytes),
    };
    for &byte in rest {
        acc = step_u64rot(acc, byte);
    }
    acc
}

#[inline]
fn hash_slice(bytes: &[u8]) -> u32 {
    finalize_u64rot(hash_slice_acc(bytes))
}

#[inline]
fn hash_slice_plus_lf(bytes: &[u8]) -> u32 {
    finalize_u64rot(step_u64rot(hash_slice_acc(bytes), b'\n'))
}

/// Hash four consecutive 64-byte spans in `chunk` in parallel to hide serial rotate-add latency.
#[inline]
fn hash_4x64(chunk: &[u8; 256]) -> [u32; 4] {
    let mut a0 = prefix4_acc([chunk[0], chunk[1], chunk[2], chunk[3]]);
    let mut a1 = prefix4_acc([chunk[64], chunk[65], chunk[66], chunk[67]]);
    let mut a2 = prefix4_acc([chunk[128], chunk[129], chunk[130], chunk[131]]);
    let mut a3 = prefix4_acc([chunk[192], chunk[193], chunk[194], chunk[195]]);
    for i in 4..SPAN_MAX_LEN {
        a0 = step_u64rot(a0, chunk[i]);
        a1 = step_u64rot(a1, chunk[64 + i]);
        a2 = step_u64rot(a2, chunk[128 + i]);
        a3 = step_u64rot(a3, chunk[192 + i]);
    }
    [
        finalize_u64rot(a0),
        finalize_u64rot(a1),
        finalize_u64rot(a2),
        finalize_u64rot(a3),
    ]
}

struct SpanCollector {
    stack: [u32; STACK_CAP],
    stack_len: usize,
    heap: Vec<u32>,
    merged: Vec<(u32, usize)>,
    spilled: bool,
}

impl SpanCollector {
    #[inline]
    fn new() -> Self {
        Self {
            stack: [0; STACK_CAP],
            stack_len: 0,
            heap: Vec::new(),
            merged: Vec::new(),
            spilled: false,
        }
    }

    #[inline]
    fn pack(hash: u32, len: usize) -> u32 {
        debug_assert!(hash < HASH_MOD);
        debug_assert!((1..=SPAN_MAX_LEN).contains(&len));
        (hash << PACK_LEN_BITS) | (len as u32)
    }

    #[inline]
    fn push(&mut self, hash: u32, len: usize) {
        let packed = Self::pack(hash, len);
        if !self.spilled && self.stack_len < STACK_CAP {
            self.stack[self.stack_len] = packed;
            self.stack_len += 1;
        } else {
            self.push_heap(packed);
        }
    }

    #[inline]
    fn push_4x64(&mut self, hashes: [u32; 4]) {
        // Let `push_heap()` flush a batch that reaches or crosses the limit.
        if self.spilled && self.heap.len() + 4 < FLUSH_LIMIT {
            self.heap.extend_from_slice(&[
                Self::pack(hashes[0], SPAN_MAX_LEN),
                Self::pack(hashes[1], SPAN_MAX_LEN),
                Self::pack(hashes[2], SPAN_MAX_LEN),
                Self::pack(hashes[3], SPAN_MAX_LEN),
            ]);
        } else {
            for hash in hashes {
                self.push(hash, SPAN_MAX_LEN);
            }
        }
    }

    #[inline(never)]
    fn push_heap(&mut self, packed: u32) {
        if !self.spilled {
            self.heap.reserve(STACK_CAP * 2);
            self.heap.extend_from_slice(&self.stack[..self.stack_len]);
            self.spilled = true;
        }
        self.heap.push(packed);
        if self.heap.len() >= FLUSH_LIMIT {
            self.flush_pending();
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_pending(&mut self) {
        let batch = sort_and_coalesce(&mut self.heap);
        self.heap.clear();
        if self.merged.is_empty() {
            self.merged = batch;
        } else {
            self.merged = merge_sorted_spans(&self.merged, &batch);
        }
    }

    fn finish(mut self) -> Vec<(u32, usize)> {
        if !self.spilled {
            sort_and_coalesce(&mut self.stack[..self.stack_len])
        } else if self.merged.is_empty() {
            sort_and_coalesce(&mut self.heap)
        } else if self.heap.is_empty() {
            self.merged
        } else {
            let batch = sort_and_coalesce(&mut self.heap);
            merge_sorted_spans(&self.merged, &batch)
        }
    }
}

/// 2-pass LSB radix sort on the 17-bit hash stored in bits `7..24` of `entries`.
#[inline(never)]
fn radix_sort_packed(entries: &mut [u32]) {
    debug_assert!(entries.len() <= FLUSH_LIMIT);
    let mut count0 = [0u32; RADIX_LOW_BUCKETS];
    let mut count1 = [0u32; RADIX_HIGH_BUCKETS];
    for &entry in entries.iter() {
        let low = ((entry >> PACK_LEN_BITS) as usize) & RADIX_LOW_MASK;
        let high = (entry >> RADIX_HIGH_SHIFT) as usize;
        count0[low] += 1;
        count1[high] += 1;
    }

    let mut offset0 = 0u32;
    for slot in &mut count0 {
        let count = *slot;
        *slot = offset0;
        offset0 += count;
    }
    let mut offset1 = 0u32;
    for slot in &mut count1 {
        let count = *slot;
        *slot = offset1;
        offset1 += count;
    }

    let mut scratch = vec![0u32; entries.len()];
    for &entry in entries.iter() {
        let bucket = ((entry >> PACK_LEN_BITS) as usize) & RADIX_LOW_MASK;
        let dst = count0[bucket] as usize;
        scratch[dst] = entry;
        count0[bucket] = (dst + 1) as u32;
    }
    for &entry in &scratch {
        let bucket = (entry >> RADIX_HIGH_SHIFT) as usize;
        let dst = count1[bucket] as usize;
        entries[dst] = entry;
        count1[bucket] = (dst + 1) as u32;
    }
}

/// Sort packed `(hash << 7) | len` `entries` by hash and coalesce duplicate hashes into an
/// exact-capacity `Vec<(u32, usize)>`.
fn sort_and_coalesce(entries: &mut [u32]) -> Vec<(u32, usize)> {
    if entries.is_empty() {
        return Vec::new();
    }
    if entries.len() >= RADIX_THRESHOLD {
        radix_sort_packed(entries);
    } else {
        entries.sort_unstable();
    }

    let mut distinct = 1usize;
    let mut prev_hash = entries[0] >> PACK_LEN_BITS;
    for &entry in &entries[1..] {
        let hash = entry >> PACK_LEN_BITS;
        if hash != prev_hash {
            distinct += 1;
            prev_hash = hash;
        }
    }

    let mut spans = Vec::with_capacity(distinct);
    let mut cur_hash = entries[0] >> PACK_LEN_BITS;
    let mut cur_len = (entries[0] & PACK_LEN_MASK) as usize;
    for &entry in &entries[1..] {
        let hash = entry >> PACK_LEN_BITS;
        let len = (entry & PACK_LEN_MASK) as usize;
        if hash == cur_hash {
            cur_len += len;
        } else {
            spans.push((cur_hash, cur_len));
            cur_hash = hash;
            cur_len = len;
        }
    }
    spans.push((cur_hash, cur_len));
    spans
}

#[cold]
#[inline(never)]
fn merge_sorted_spans(a: &[(u32, usize)], b: &[(u32, usize)]) -> Vec<(u32, usize)> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (ah, ac) = a[i];
        let (bh, bc) = b[j];
        match ah.cmp(&bh) {
            std::cmp::Ordering::Less => {
                out.push((ah, ac));
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push((bh, bc));
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push((ah, ac + bc));
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// Emit all full 64-byte chunks of `bytes` (which contains no `b'\n'`) into `collector` and
/// return the trailing slice of `< 64` bytes.
#[inline]
fn emit_full_64_chunks<'a>(bytes: &'a [u8], collector: &mut SpanCollector) -> &'a [u8] {
    let (blocks4, rest) = bytes.as_chunks::<256>();
    for block in blocks4 {
        collector.push_4x64(hash_4x64(block));
    }
    let (blocks1, tail) = rest.as_chunks::<SPAN_MAX_LEN>();
    for block in blocks1 {
        collector.push(hash_slice(block), SPAN_MAX_LEN);
    }
    tail
}

impl Signature {
    pub(crate) fn new(data: &[u8], is_binary: bool) -> Self {
        let mut collector = SpanCollector::new();
        let mut rest = data;

        if is_binary {
            while !rest.is_empty() {
                if let Some(nl) = find_nl_swar(rest) {
                    let tail = emit_full_64_chunks(&rest[..nl], &mut collector);
                    let tail_with_nl = &rest[nl - tail.len()..=nl];
                    collector.push(hash_slice(tail_with_nl), tail_with_nl.len());
                    rest = &rest[nl + 1..];
                } else {
                    let tail = emit_full_64_chunks(rest, &mut collector);
                    if !tail.is_empty() {
                        collector.push(hash_slice(tail), tail.len());
                    }
                    break;
                }
            }
        } else {
            while !rest.is_empty() {
                if let Some(nl) = find_nl_swar(rest) {
                    let has_cr = nl > 0 && rest[nl - 1] == b'\r';
                    let body = if has_cr { &rest[..nl - 1] } else { &rest[..nl] };
                    let tail = emit_full_64_chunks(body, &mut collector);
                    if has_cr {
                        collector.push(hash_slice_plus_lf(tail), tail.len() + 1);
                    } else {
                        let tail_with_nl = &rest[nl - tail.len()..=nl];
                        collector.push(hash_slice(tail_with_nl), tail_with_nl.len());
                    }
                    rest = &rest[nl + 1..];
                } else {
                    let tail = emit_full_64_chunks(rest, &mut collector);
                    if !tail.is_empty() {
                        collector.push(hash_slice(tail), tail.len());
                    }
                    break;
                }
            }
        }

        Signature {
            size: data.len(),
            spans: collector.finish(),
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
        match (copied as u64).checked_mul(u64::from(MAX_SCORE)) {
            Some(scaled) => (scaled / max_size as u64) as u16,
            None => ((copied as u128 * u128::from(MAX_SCORE)) / max_size as u128) as u16,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SCORE, Signature};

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
    fn bit31_carry_is_suppressed_between_rolling_hash_accumulators() -> gix_error::TestResult {
        // After four 0x7f bytes, `first << 7` is `0xffff_ff80`; adding `0x80` overflows 32 bits
        // and must NOT carry into `second`. Ten `0x7f` bytes trigger the same bit-31 carry using
        // only 7-bit ASCII once `second >> 25` becomes non-zero.
        let five_bytes = [0x7f, 0x7f, 0x7f, 0x7f, 0x80];
        assert_eq!(Signature::new(&five_bytes, true).spans, [(679, 5)]);
        assert_eq!(Signature::new(&[0x7f; 10], false).spans, [(12_296, 10)]);
        assert_eq!(
            Signature::new(&[0x7f; 256], true).spans,
            reference_spans(&[0x7f; 256], true)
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
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn large_counts_keep_integer_precision_and_do_not_overflow() -> gix_error::TestResult {
        let boundary = usize::MAX / usize::from(MAX_SCORE);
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
            }
        }
        Ok(())
    }

    fn reference_spans(data: &[u8], is_binary: bool) -> Vec<(u32, usize)> {
        let mut counts = std::collections::BTreeMap::<u32, usize>::new();
        let (mut first, mut second) = (0u32, 0u32);
        let mut len = 0usize;
        for (idx, &byte) in data.iter().enumerate() {
            if !is_binary && byte == b'\r' && data.get(idx + 1) == Some(&b'\n') {
                continue;
            }
            let previous = first;
            first = ((first << 7) ^ (second >> 25)).wrapping_add(u32::from(byte));
            second = (second << 7) ^ (previous >> 25);
            len += 1;
            if len == 64 || byte == b'\n' {
                let hash = first.wrapping_add(second.wrapping_mul(0x61)) % 107_927;
                *counts.entry(hash).or_default() += len;
                len = 0;
                first = 0;
                second = 0;
            }
        }
        if len != 0 {
            let hash = first.wrapping_add(second.wrapping_mul(0x61)) % 107_927;
            *counts.entry(hash).or_default() += len;
        }
        counts.into_iter().collect()
    }

    #[test]
    fn crlf_swar_and_4x64_boundaries_match_reference() -> gix_error::TestResult {
        let fixed_cases: &[&[u8]] = &[
            b"",
            b"\n",
            b"\r",
            b"\r\n",
            b"\r\r\n",
            b"\n\r",
            b"\r\r\r",
            b"\r\n\r\n\r\n\r\n",
            b"a\rb\r\nc\rd\r",
        ];
        for &case in fixed_cases {
            for is_binary in [false, true] {
                let sig = Signature::new(case, is_binary);
                assert_eq!(sig.size(), case.len());
                assert_eq!(sig.spans, reference_spans(case, is_binary));
            }
        }

        let lengths = [
            0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 62, 63, 64, 65, 127, 128, 129, 254, 255, 256, 257, 320,
        ];
        let suffixes: &[&[u8]] = &[b"", b"\n", b"\r\n", b"\r\r\n", b"\r"];
        for &body_len in &lengths {
            for fill in [b'a', 0xff] {
                for &suffix in suffixes {
                    let mut buf = Vec::with_capacity(body_len + suffix.len());
                    for i in 0..body_len {
                        let byte = if fill == 0xff { 0xff } else { b'a' + (i % 26) as u8 };
                        buf.push(byte);
                    }
                    buf.extend_from_slice(suffix);
                    for is_binary in [false, true] {
                        let sig = Signature::new(&buf, is_binary);
                        assert_eq!(sig.size(), buf.len());
                        assert_eq!(
                            sig.spans,
                            reference_spans(&buf, is_binary),
                            "mismatch for body_len={body_len} fill={fill:#x} suffix={suffix:?} is_binary={is_binary}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn collector_stack_spill_radix_and_flush_paths_match_reference() -> gix_error::TestResult {
        for span_count in [
            super::STACK_CAP,
            super::STACK_CAP + 1,
            super::RADIX_THRESHOLD - 1,
            super::RADIX_THRESHOLD,
            super::RADIX_THRESHOLD + 128,
        ] {
            let mut data = Vec::with_capacity(span_count * 12);
            for i in 0..span_count {
                let tag = (i as u32).wrapping_mul(2_654_435_761);
                let line = format!("{tag:08x}\r\n");
                data.extend_from_slice(line.as_bytes());
            }
            for is_binary in [false, true] {
                let sig = Signature::new(&data, is_binary);
                assert_eq!(
                    sig.spans,
                    reference_spans(&data, is_binary),
                    "mismatch for span_count={span_count} is_binary={is_binary}"
                );
            }
        }

        // Exercise single-flush and multi-flush (`merge_sorted_spans`) paths with compact 2-byte lines.
        for extra_flushes in [1usize, 2] {
            let line_count = super::FLUSH_LIMIT * extra_flushes + 512;
            let mut data = Vec::with_capacity(line_count * 2);
            for i in 0..line_count {
                let byte = b'!' + (i % 90) as u8;
                data.push(byte);
                data.push(b'\n');
            }
            let sig = Signature::new(&data, false);
            assert_eq!(sig.size(), data.len());
            assert_eq!(
                sig.spans,
                reference_spans(&data, false),
                "mismatch across {extra_flushes} collector flushes"
            );
        }
        Ok(())
    }

    #[test]
    fn four_span_batches_flush_at_the_limit() -> gix_error::TestResult {
        let mut collector = super::SpanCollector::new();
        for _ in 0..super::FLUSH_LIMIT / 4 {
            collector.push_4x64([1; 4]);
        }
        assert!(collector.heap.is_empty(), "the last batch must flush the full buffer");
        assert_eq!(collector.merged, [(1, super::FLUSH_LIMIT * super::SPAN_MAX_LEN)]);
        Ok(())
    }

    #[test]
    fn four_span_batches_followed_by_a_partial_span_match_reference() -> gix_error::TestResult {
        let data = vec![b'x'; super::FLUSH_LIMIT * super::SPAN_MAX_LEN + 1];
        for is_binary in [false, true] {
            let sig = Signature::new(&data, is_binary);
            assert_eq!(
                sig.spans,
                reference_spans(&data, is_binary),
                "the byte after a full buffer starts a new batch for is_binary={is_binary}"
            );
        }
        Ok(())
    }

    #[test]
    fn randomized_inputs_match_reference() -> gix_error::TestResult {
        let mut state: u64 = 0x517c_c1b7_2722_0a95;
        let mut next_u64 = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        for case_idx in 0..200 {
            let len = (next_u64() as usize) % 2048;
            let mode = case_idx % 4;
            let mut buf = Vec::with_capacity(len);
            for _ in 0..len {
                let r = next_u64();
                let byte = match mode {
                    0 => match r % 16 {
                        0..=2 => b'\r',
                        3..=5 => b'\n',
                        _ => (r >> 8) as u8,
                    },
                    1 => match r % 8 {
                        0 => b'\r',
                        1 => b'\n',
                        _ => b'a' + ((r >> 8) % 26) as u8,
                    },
                    2 => 0x80 | ((r >> 8) as u8),
                    _ => (r >> 8) as u8,
                };
                buf.push(byte);
            }
            for is_binary in [false, true] {
                let sig = Signature::new(&buf, is_binary);
                assert_eq!(sig.size(), buf.len());
                assert_eq!(
                    sig.spans,
                    reference_spans(&buf, is_binary),
                    "fuzz mismatch at case={case_idx} len={len} is_binary={is_binary}"
                );
            }
        }
        Ok(())
    }
}
