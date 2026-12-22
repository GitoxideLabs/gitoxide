use std::{cmp::Reverse, ops::Range};

use gix_diff::blob::TokenSource;
use gix_hash::ObjectId;
use gix_object::bstr::BStr;

use super::{Change, Either, Offset, UnblamedHunk, function::tokens_for_diffing};

pub(super) struct LineMatch {
    after: Range<u32>,
    before_start: u32,
}

/// Match changed lines by counting shared adjacent byte pairs, favoring the projected line in the parent hunk.
pub(super) fn matches(before: &[u8], after: &[u8], changes: &[Change]) -> Vec<LineMatch> {
    if !changes
        .iter()
        .any(|change| matches!(change, Change::AddedOrReplaced(..)))
    {
        return Vec::new();
    }
    let before: Vec<_> = tokens_for_diffing(before).tokenize().map(fingerprint).collect();
    let after: Vec<_> = tokens_for_diffing(after).tokenize().collect();
    let mut offset = Offset::Added(0);
    let mut matches: Vec<LineMatch> = Vec::new();
    for change in changes {
        match change {
            Change::Unchanged(_) => {}
            Change::Deleted(_, removed) => offset -= *removed,
            Change::AddedOrReplaced(changed, removed) => {
                let before_start = offset.shifted_range(changed).start as usize;
                let before_end = before_start + *removed as usize;
                for line_index in changed.clone() {
                    let line = fingerprint(after[line_index as usize]);
                    if line.is_empty() {
                        continue;
                    }
                    let projected = u64::from(line_index - changed.start) * u64::from(*removed)
                        / u64::from(changed.end - changed.start);
                    let nearest = before_start + projected as usize;
                    let local =
                        before_start.max(nearest.saturating_sub(10))..before_end.min(nearest.saturating_add(11));
                    let matched = best_match(&line, &before, local, nearest, 1).or_else(|| {
                        // shortcut: bound the fallback search to nearby context, widen it when distant moves need attribution.
                        let nearby = nearest.saturating_sub(64)..before.len().min(nearest.saturating_add(65));
                        best_match(&line, &before, nearby, nearest, 10)
                    });
                    let Some(matched) = matched else { continue };
                    if let Some(last) = matches.last_mut()
                        && last.after.end == line_index
                        && last.before_start + (last.after.end - last.after.start) == matched
                    {
                        last.after.end += 1;
                    } else {
                        matches.push(LineMatch {
                            after: line_index..line_index + 1,
                            before_start: matched,
                        });
                    }
                }
                offset += changed.end - changed.start;
                offset -= *removed;
            }
        }
    }
    matches
}

fn fingerprint(line: &[u8]) -> Vec<[u8; 2]> {
    let mut pairs = Vec::new();
    let mut left = 0;
    for right in line
        .iter()
        .map(|byte| {
            if byte.is_ascii_whitespace() {
                0
            } else {
                byte.to_ascii_lowercase()
            }
        })
        .chain(std::iter::once(0))
    {
        if left != 0 || right != 0 {
            pairs.push([left, right]);
        }
        left = right;
    }
    pairs.sort_unstable();
    pairs
}

fn best_match(
    line: &[[u8; 2]],
    parent: &[Vec<[u8; 2]>],
    candidates: Range<usize>,
    nearest: usize,
    minimum_score: usize,
) -> Option<u32> {
    candidates
        .filter_map(|index| {
            let mut candidate = parent[index].iter().peekable();
            let score = line
                .iter()
                .filter(|pair| {
                    while candidate.next_if(|next| next < pair).is_some() {}
                    candidate.next_if_eq(pair).is_some()
                })
                .count();
            (score >= minimum_score).then_some((index, score))
        })
        .min_by_key(|&(index, score)| (Reverse(score), index.abs_diff(nearest)))
        .map(|(index, _)| index as u32)
}

pub(super) fn pass_blame(
    hunks: Vec<UnblamedHunk>,
    suspect: ObjectId,
    parent: ObjectId,
    parent_path: Option<&BStr>,
    matches: &[LineMatch],
) -> Vec<UnblamedHunk> {
    let mut out = Vec::with_capacity(hunks.len());
    for hunk in hunks {
        let [(id, range)] = hunk.suspects.as_slice() else {
            out.push(hunk);
            continue;
        };
        if *id != suspect {
            out.push(hunk);
            continue;
        }
        let start = matches.partition_point(|line_match| line_match.after.end <= range.start);
        let end = range.end;
        let mut hunk = Some(hunk);
        for line_match in matches[start..]
            .iter()
            .take_while(|line_match| line_match.after.start < end)
        {
            let Some(pending) = hunk.take() else { break };
            let pending = match pending.split_at(suspect, line_match.after.start) {
                Either::Left(whole) => whole,
                Either::Right((before, rest)) => {
                    out.push(before);
                    rest
                }
            };
            let mut matched = match pending.split_at(suspect, line_match.after.end) {
                Either::Left(whole) => whole,
                Either::Right((matched, rest)) => {
                    hunk = Some(rest);
                    matched
                }
            };
            let range = &matched.suspects[0].1;
            let before_start = line_match.before_start + (range.start - line_match.after.start);
            matched.suspects[0] = (parent, before_start..before_start + (range.end - range.start));
            if let Some(path) = parent_path {
                matched.source_file_name = Some(path.to_owned());
            }
            out.push(matched);
        }
        out.extend(hunk);
    }
    out
}
