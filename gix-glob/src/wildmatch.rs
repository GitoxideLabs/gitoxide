use bitflags::bitflags;
bitflags! {
    /// The match mode employed in [`Pattern::matches()`][crate::Pattern::matches()].
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    #[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
    pub struct Mode: u8 {
        /// Let globs like `*` and `?` not match the slash `/` literal, which is useful when matching paths.
        const NO_MATCH_SLASH_LITERAL = 1 << 0;
        /// Match case insensitively for ascii characters only.
        const IGNORE_CASE = 1 << 1;
    }
}

pub(crate) mod function {
    use bstr::{BStr, ByteSlice};
    use gix_utils::git_is_space;

    use crate::wildmatch::Mode;

    /// Internal control-flow result for recursive wildmatch evaluation.
    #[derive(Eq, PartialEq)]
    enum Result {
        /// The pattern matches the text.
        Match,
        /// Only the current pattern/text alignment failed.
        ///
        /// An enclosing `*` may still advance the text and try again.
        NoMatch,
        /// The current recursive attempt cannot match.
        ///
        /// This mirrors Git's `WM_ABORT_ALL`: advancing an enclosing wildcard cannot make this suffix match, so callers
        /// should stop retrying it.
        AbortAll,
        /// A path-component-local `*` failed because it cannot cross `/`.
        ///
        /// This mirrors Git's `WM_ABORT_TO_STARSTAR`: an enclosing `**` may keep searching across components, but
        /// ordinary `*` frames should stop retrying this component. Keeping this distinct from `NoMatch` avoids
        /// exponential retries for suffixes that have already been proven impossible.
        AbortToStarStar,
        /// The recursion guard was hit before a definitive answer was found.
        RecursionLimitReached,
    }

    const STAR: u8 = b'*';
    const BACKSLASH: u8 = b'\\';
    const SLASH: u8 = b'/';
    const BRACKET_OPEN: u8 = b'[';
    const BRACKET_CLOSE: u8 = b']';
    const COLON: u8 = b':';

    const NEGATE_CLASS: u8 = b'!';
    /// Setting this limit to something reasonable means less compute time spent on unnecessarily complex patterns, or malicious ones.
    const RECURSION_LIMIT: usize = 64;

    fn match_recursive(
        pattern: &BStr,
        text: &BStr,
        mode: Mode,
        depth: usize,
        literal_suffix_len: &mut Option<usize>,
    ) -> Result {
        if depth == RECURSION_LIMIT {
            return RecursionLimitReached;
        }
        use self::Result::*;
        let possibly_lowercase = |c: &u8| {
            if mode.contains(Mode::IGNORE_CASE) {
                c.to_ascii_lowercase()
            } else {
                *c
            }
        };
        let mut p = pattern.iter().map(possibly_lowercase).enumerate().peekable();
        let mut t = text.iter().map(possibly_lowercase).enumerate();

        while let Some((mut p_idx, mut p_ch)) = p.next() {
            let (mut t_idx, mut t_ch) = match t.next() {
                Some(c) => c,
                None if p_ch != STAR => return AbortAll,
                None => (text.len(), 0),
            };

            if p_ch == BACKSLASH {
                match p.next() {
                    Some((_p_idx, p_ch)) => {
                        if p_ch != t_ch {
                            return NoMatch;
                        } else {
                            continue;
                        }
                    }
                    None => return NoMatch,
                };
            }
            match p_ch {
                b'?' => {
                    if mode.contains(Mode::NO_MATCH_SLASH_LITERAL) && t_ch == SLASH {
                        return NoMatch;
                    } else {
                        continue;
                    }
                }
                STAR => {
                    let mut match_slash = !mode.contains(Mode::NO_MATCH_SLASH_LITERAL);
                    match p.next() {
                        Some((next_p_idx, next_p_ch)) => {
                            let next;
                            if next_p_ch == STAR {
                                let leading_slash_idx = p_idx.checked_sub(1);
                                while p.next_if(|(_, c)| *c == STAR).is_some() {}
                                next = p.next();
                                if !mode.contains(Mode::NO_MATCH_SLASH_LITERAL) {
                                    match_slash = true;
                                } else if leading_slash_idx.is_none_or(|idx| pattern[idx] == SLASH)
                                    && next.is_none_or(|(_, c)| {
                                        c == SLASH || (c == BACKSLASH && p.peek().map(|t| t.1) == Some(SLASH))
                                    })
                                {
                                    if let Some((idx, _)) = next {
                                        let rest = pattern[idx + 1..].as_bstr();
                                        let mut text = text[t_idx..].as_bstr();
                                        // Without a slash, `rest` has to match the last path component,
                                        // while `**/` matches everything in front of it.
                                        let is_last_component = !rest.contains(&SLASH);
                                        let rest_matches_slash =
                                            rest.starts_with(b"**") && rest.iter().all(|&b| b == STAR);
                                        if is_last_component && !rest_matches_slash {
                                            text = text.rfind_byte(SLASH).map_or(text, |pos| text[pos + 1..].as_bstr());
                                        }
                                        match match_recursive(rest, text, mode, depth + 1, literal_suffix_len) {
                                            // `rest` may still match once `**/` matches directories.
                                            NoMatch | AbortToStarStar if !is_last_component => {}
                                            NoMatch | AbortToStarStar => return AbortAll,
                                            // It's a match, the recursion limit, or `rest` can't match anywhere in
                                            // `text`. Git tries again in the latter case, which takes exponentially
                                            // longer with each `**/` in a pattern that doesn't match in the end.
                                            res => return res,
                                        }
                                    }
                                    match_slash = true;
                                } else {
                                    match_slash = false;
                                }
                            } else {
                                next = Some((next_p_idx, next_p_ch));
                            }

                            match next {
                                None => {
                                    return if !match_slash && text[t_idx..].contains(&SLASH) {
                                        // A trailing single `*` cannot cross `/` in path mode.
                                        // Seeing a slash in the remaining text proves that this
                                        // `*` can never consume enough to make this branch match.
                                        // Signal the enclosing `**` machinery to stop retrying
                                        // this component instead of treating it as an ordinary
                                        // non-match at only the current text position.
                                        AbortToStarStar
                                    } else {
                                        Match
                                    };
                                }
                                Some((next_p_idx, next_p_ch)) => {
                                    p_idx = next_p_idx;
                                    p_ch = next_p_ch;
                                    if !match_slash && p_ch == SLASH {
                                        match text[t_idx..].find_byte(SLASH) {
                                            Some(distance_to_slash) => {
                                                for _ in t.by_ref().take(distance_to_slash) {}
                                                continue;
                                            }
                                            None => {
                                                // A non-slash-matching `*/` needs a slash to finish
                                                // the directory component. If there is none left,
                                                // advancing outer stars cannot make this suffix
                                                // match, so abort this entire recursive attempt.
                                                return AbortAll;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        None => {
                            return if !match_slash && text[t_idx..].contains(&SLASH) {
                                // Same as the `next == None` case above, but for a `*` that was
                                // itself the last pattern byte. With pathname matching, it is a
                                // component-local wildcard, so a later slash is a definitive
                                // failure for this branch and should prune enclosing retries.
                                AbortToStarStar
                            } else {
                                Match
                            };
                        }
                    }

                    let rest = &pattern[p_idx..];
                    // All recursive pattern slices share the same end. Find the literal suffix once.
                    if !crate::parse::GLOB_CHARACTERS.contains(&p_ch)
                        && rest.len()
                            <= *literal_suffix_len.get_or_insert_with(|| {
                                pattern
                                    .iter()
                                    .rev()
                                    .position(|b| crate::parse::GLOB_CHARACTERS.contains(b))
                                    .unwrap_or(pattern.len())
                            })
                    {
                        // The literal `rest` must be the end of the text, with `*` matching everything in front of it.
                        let text = &text[t_idx..];
                        let Some(star_len) = text.len().checked_sub(rest.len()) else {
                            return AbortAll;
                        };
                        let (star, end) = text.split_at(star_len);
                        let is_match = if mode.contains(Mode::IGNORE_CASE) {
                            rest.eq_ignore_ascii_case(end)
                        } else {
                            rest == end
                        };
                        return if !is_match {
                            // The text ends the same no matter where matching starts.
                            AbortAll
                        } else if !match_slash && star.contains(&SLASH) {
                            // This `*` can't match the slash, but a `**` in front of it may skip it.
                            AbortToStarStar
                        } else {
                            Match
                        };
                    }

                    return loop {
                        if !crate::parse::GLOB_CHARACTERS.contains(&p_ch) {
                            loop {
                                if (!match_slash && t_ch == SLASH) || t_ch == p_ch {
                                    break;
                                }
                                match t.next() {
                                    Some(t) => {
                                        t_idx = t.0;
                                        t_ch = t.1;
                                    }
                                    None => break,
                                }
                            }
                            if t_ch != p_ch {
                                // `match_slash` says whether this `*` frame may consume `/`.
                                // When `*` is followed by a literal byte, all bytes before the
                                // next occurrence of that literal must belong to `*`. If the
                                // literal cannot be found, the suffix has been proven impossible:
                                // with `match_slash` the whole remaining text was searched, while
                                // without it only the current path component was searched. Return
                                // the corresponding Git abort signal so enclosing wildcard frames
                                // do not retry later text positions that cannot change the result.
                                return if match_slash { AbortAll } else { AbortToStarStar };
                            }
                        }
                        let res = match_recursive(
                            pattern[p_idx..].as_bstr(),
                            text[t_idx..].as_bstr(),
                            mode,
                            depth + 1,
                            literal_suffix_len,
                        );
                        if res != NoMatch {
                            if !match_slash || res != AbortToStarStar {
                                return res;
                            }
                        } else if !match_slash && t_ch == SLASH {
                            return AbortToStarStar;
                        }
                        match t.next() {
                            Some(t) => {
                                t_idx = t.0;
                                t_ch = t.1;
                            }
                            None => break AbortAll,
                        }
                    };
                }
                BRACKET_OPEN => {
                    match p.next() {
                        Some(t) => {
                            p_idx = t.0;
                            p_ch = t.1;
                        }
                        None => return AbortAll,
                    }

                    if p_ch == b'^' {
                        p_ch = NEGATE_CLASS;
                    }
                    let negated = p_ch == NEGATE_CLASS;
                    let mut next = if negated { p.next() } else { Some((p_idx, p_ch)) };
                    let mut prev_p_ch = 0;
                    let mut matched = false;
                    loop {
                        let Some((p_idx, mut p_ch)) = next else {
                            return AbortAll;
                        };
                        match p_ch {
                            BACKSLASH => match p.next() {
                                Some((_, p_ch)) => {
                                    prev_p_ch = p_ch;
                                    if p_ch == t_ch {
                                        matched = true;
                                    }
                                }
                                None => return AbortAll,
                            },
                            b'-' if prev_p_ch != 0
                                && p.peek().is_some()
                                && p.peek().map(|t| t.1) != Some(BRACKET_CLOSE) =>
                            {
                                p_ch = p.next().expect("peeked").1;
                                if p_ch == BACKSLASH {
                                    p_ch = match p.next() {
                                        Some(t) => t.1,
                                        None => return AbortAll,
                                    };
                                }
                                if t_ch <= p_ch && t_ch >= prev_p_ch {
                                    matched = true;
                                } else if mode.contains(Mode::IGNORE_CASE) && t_ch.is_ascii_lowercase() {
                                    let t_ch_upper = t_ch.to_ascii_uppercase();
                                    if (t_ch_upper <= p_ch.to_ascii_uppercase()
                                        && t_ch_upper >= prev_p_ch.to_ascii_uppercase())
                                        || (t_ch_upper <= prev_p_ch.to_ascii_uppercase()
                                            && t_ch_upper >= p_ch.to_ascii_uppercase())
                                    {
                                        matched = true;
                                    }
                                }
                                prev_p_ch = 0;
                            }
                            BRACKET_OPEN if matches!(p.peek(), Some((_, COLON))) => {
                                let class_start = p_idx + 2;
                                let Some(closing_bracket_idx) = pattern[class_start..]
                                    .find_byte(BRACKET_CLOSE)
                                    .map(|pos| class_start + pos)
                                else {
                                    return AbortAll;
                                };
                                if closing_bracket_idx == class_start || pattern[closing_bracket_idx - 1] != COLON {
                                    // Without `:]`, Git treats `[` and what follows it as ordinary members of the set.
                                    if t_ch == BRACKET_OPEN {
                                        matched = true;
                                    }
                                } else {
                                    while p.next_if(|(idx, _)| *idx <= closing_bracket_idx).is_some() {}
                                    let class = &pattern.as_bytes()[class_start..closing_bracket_idx - 1];
                                    match class {
                                        b"alnum" => {
                                            if t_ch.is_ascii_alphanumeric() {
                                                matched = true;
                                            }
                                        }
                                        b"alpha" => {
                                            if t_ch.is_ascii_alphabetic() {
                                                matched = true;
                                            }
                                        }
                                        b"blank" => {
                                            if matches!(t_ch, b' ' | b'\t') {
                                                matched = true;
                                            }
                                        }
                                        b"cntrl" => {
                                            if t_ch.is_ascii_control() {
                                                matched = true;
                                            }
                                        }
                                        b"digit" => {
                                            if t_ch.is_ascii_digit() {
                                                matched = true;
                                            }
                                        }

                                        b"graph" => {
                                            if t_ch.is_ascii_graphic() {
                                                matched = true;
                                            }
                                        }
                                        b"lower" => {
                                            if t_ch.is_ascii_lowercase() {
                                                matched = true;
                                            }
                                        }
                                        b"print" => {
                                            if (0x20u8..=0x7e).contains(&t_ch) {
                                                matched = true;
                                            }
                                        }
                                        b"punct" => {
                                            if t_ch.is_ascii_punctuation() {
                                                matched = true;
                                            }
                                        }
                                        b"space" => {
                                            if git_is_space(t_ch) {
                                                matched = true;
                                            }
                                        }
                                        b"upper" => {
                                            if t_ch.is_ascii_uppercase()
                                                || mode.contains(Mode::IGNORE_CASE) && t_ch.is_ascii_lowercase()
                                            {
                                                matched = true;
                                            }
                                        }
                                        b"xdigit" => {
                                            if t_ch.is_ascii_hexdigit() {
                                                matched = true;
                                            }
                                        }
                                        _ => return AbortAll,
                                    }
                                    prev_p_ch = 0;
                                }
                            }
                            _ => {
                                prev_p_ch = p_ch;
                                if p_ch == t_ch {
                                    matched = true;
                                }
                            }
                        }
                        next = p.next();
                        if let Some((_, BRACKET_CLOSE)) = next {
                            break;
                        }
                    }
                    if matched == negated || mode.contains(Mode::NO_MATCH_SLASH_LITERAL) && t_ch == SLASH {
                        return NoMatch;
                    }
                    continue;
                }
                non_glob_ch => {
                    if non_glob_ch != t_ch {
                        return NoMatch;
                    } else {
                        continue;
                    }
                }
            }
        }
        t.next().map_or(Match, |_| NoMatch)
    }

    /// Employ pattern matching to see if `value` matches `pattern`.
    ///
    /// `mode` can be used to adjust the way the matching is performed.
    pub fn wildmatch(pattern: &BStr, value: &BStr, mode: Mode) -> bool {
        let res = match_recursive(pattern, value, mode, 0, &mut None);
        if res == Result::RecursionLimitReached {
            gix_trace::error!("Recursion limit of {} reached for pattern '{pattern}'", RECURSION_LIMIT);
        }
        res == Result::Match
    }
}
