use crate::eol::{AttributesDigest, AutoCrlf, Configuration, Mode, Stats};

impl Default for Mode {
    fn default() -> Self {
        if cfg!(windows) { Mode::CrLf } else { Mode::Lf }
    }
}

impl AttributesDigest {
    /// Return the end-of-line mode this digest would require, or `None` if no conversion would be performed.
    pub fn to_eol(&self, config: Configuration) -> Option<Mode> {
        Some(match self {
            AttributesDigest::Binary => return None,
            AttributesDigest::TextInput | AttributesDigest::TextAutoInput => Mode::Lf,
            AttributesDigest::TextCrlf | AttributesDigest::TextAutoCrlf => Mode::CrLf,
            AttributesDigest::Text | AttributesDigest::TextAuto => config.to_eol(),
        })
    }

    /// Return true if this digest allows for auto-determination of CRLF text conversion.
    pub fn is_auto_text(&self) -> bool {
        matches!(
            self,
            AttributesDigest::TextAuto | AttributesDigest::TextAutoCrlf | AttributesDigest::TextAutoInput
        )
    }
}

impl Configuration {
    /// Return the line-ending mode that is configured here.
    pub fn to_eol(&self) -> Mode {
        match self.auto_crlf {
            AutoCrlf::Enabled => Mode::CrLf,
            AutoCrlf::Input => Mode::Lf,
            AutoCrlf::Disabled => self.eol.unwrap_or_default(),
        }
    }
}

impl Stats {
    /// Gather statistics from the given `bytes`.
    ///
    /// Note that the entire buffer will be scanned.
    ///
    /// A trailing DOS end-of-file marker (`0x1a`) doesn't count towards [`non_printable`](Self::non_printable).
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let [cr, lf, crlf, control, tab, delete] = count(bytes, |byte, next| {
            [
                byte == b'\r',
                byte == b'\n',
                byte == b'\r' && next == b'\n',
                byte < 32,
                byte == b'\t',
                byte == 127,
            ]
        });
        // Text typically has no other control characters, which saves another pass.
        let [null, backspace, form_feed, escape] = if control == cr + lf + tab {
            [0; 4]
        } else {
            count(bytes, |byte, _| [byte == 0, byte == 8, byte == 12, byte == 27])
        };
        // Line endings are neither, and BS, HT, FF and ESC are the control characters that Git considers printable.
        let mut non_printable = control + delete - cr - lf - tab - backspace - form_feed - escape;
        let printable = bytes.len() - cr - lf - non_printable;
        if bytes.last() == Some(&0x1a) {
            non_printable -= 1;
        }

        Self {
            null,
            lone_cr: cr - crlf,
            lone_lf: lf - crlf,
            crlf,
            printable,
            non_printable,
        }
    }

    /// Returns `true` if these statistics are typical for a binary file.
    pub fn is_binary(&self) -> bool {
        self.lone_cr > 0 || self.null > 0 || (self.printable >> 7) < self.non_printable
    }

    /// Return `true` if we would convert the buffer from which these stats are derived, knowing only the digest
    pub fn will_convert_lf_to_crlf(&self, digest: AttributesDigest, config: Configuration) -> bool {
        if digest.to_eol(config) != Some(Mode::CrLf) {
            return false;
        }

        // nothing to do?
        if self.lone_lf == 0 {
            return false;
        }

        if digest.is_auto_text() {
            if self.is_binary() {
                return false;
            }
            // Lone `\r` or mixed LF and CRLF isn't safe as it won't round-trip, and in auto-mode we don't touch it.
            if self.lone_cr > 0 || self.crlf > 0 {
                return false;
            }
        }
        true
    }
}

/// Count how many of the `bytes` meet each of the `N` `conditions(byte, next_byte)`,
/// with `next_byte` being `0` for the last byte.
///
/// Counting is free of branches and uses one `u8` per lane, which compilers turn into vector instructions.
fn count<const N: usize>(bytes: &[u8], conditions: impl Fn(u8, u8) -> [bool; N]) -> [usize; N] {
    // Less than that and compilers may not consider vectorization worthwhile.
    const LANES: usize = 32;
    let (blocks, _) = bytes.as_chunks::<LANES>();
    // These start one byte later to provide the next bytes, which leaves the last bytes without such a block.
    let (next_blocks, _) = bytes.get(1..).unwrap_or_default().as_chunks::<LANES>();

    let mut totals = [0; N];
    // Each block adds at most one per lane, so this many of them can't overflow it.
    for (blocks, next_blocks) in blocks.chunks(u8::MAX.into()).zip(next_blocks.chunks(u8::MAX.into())) {
        let mut lanes = [[0u8; LANES]; N];
        for (block, next_block) in blocks.iter().zip(next_blocks) {
            for idx in 0..LANES {
                for (lane, is_met) in lanes.iter_mut().zip(conditions(block[idx], next_block[idx])) {
                    lane[idx] += u8::from(is_met);
                }
            }
        }
        for (total, lane) in totals.iter_mut().zip(lanes) {
            *total += lane.into_iter().map(usize::from).sum::<usize>();
        }
    }

    for (idx, &byte) in bytes.iter().enumerate().skip(next_blocks.len() * LANES) {
        let next = bytes.get(idx + 1).copied().unwrap_or_default();
        for (total, is_met) in totals.iter_mut().zip(conditions(byte, next)) {
            *total += usize::from(is_met);
        }
    }
    totals
}
