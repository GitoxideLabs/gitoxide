// Modified for gitoxide from the upstream imara-diff crate.
// Upstream source: git cat-file -p 32d1e45d3df061e6ccba6db7fdce92db29e345d8:src/myers/middle_snake.rs

use crate::myers::slice::FileSlice;
use crate::util::{common_postfix, common_prefix};

/// Minimum snake length to be considered a "good" snake for heuristics.
const SNAKE_CNT: u32 = 20;
/// Heuristic multiplier used to evaluate snake quality.
const K_HEUR: u32 = 4;

/// Performs forward or backward search for the middle snake in Myers' algorithm.
///
/// The `BACK` const generic parameter determines the search direction:
/// `false` for forward search, `true` for backward search.
#[derive(Debug)]
pub struct MiddleSnakeSearch<'a, const BACK: bool> {
    /// The furthest positions reached on the diagonals from `dmin - 1` to `dmax + 1`, in that order.
    kvec: &'a mut [i32],
    /// Minimum k-diagonal currently being searched.
    kmin: i32,
    /// Maximum k-diagonal currently being searched.
    kmax: i32,
    /// Minimum possible k-diagonal value.
    dmin: i32,
    /// Maximum possible k-diagonal value.
    dmax: i32,
}

impl<'a, const BACK: bool> MiddleSnakeSearch<'a, BACK> {
    /// Search `file1` and `file2` using the part of `kvec` which holds the diagonals from `-file2.len() - 1`
    /// to `file1.len() + 1`, with `origin` being the position of diagonal 0 in `kvec`.
    pub fn new(kvec: &'a mut [i32], origin: usize, file1: &FileSlice, file2: &FileSlice) -> Self {
        let dmin = -(file2.len() as i32);
        let dmax = file1.len() as i32;
        let kmid = if BACK { dmin + dmax } else { 0 };
        let mut res = Self {
            kvec: &mut kvec[origin - file2.len() as usize - 1..origin + file1.len() as usize + 2],
            kmin: kmid,
            kmax: kmid,
            dmin,
            dmax,
        };
        let init = if BACK { file1.len() as i32 } else { 0 };
        res.write_xpos_at_diagonal(kmid, init);
        res
    }

    pub fn contains(&self, k: i32) -> bool {
        (self.kmin..=self.kmax).contains(&k)
    }

    /// Return the position of `diagonal` in the k-vector.
    ///
    /// Both files may have nearly `i32::MAX` tokens, so the distance between two diagonals may not fit into an `i32`.
    fn index(&self, diagonal: i32) -> usize {
        (i64::from(diagonal) - i64::from(self.dmin) + 1) as usize
    }

    fn write_xpos_at_diagonal(&mut self, k: i32, token_idx1: i32) {
        self.kvec[self.index(k)] = token_idx1;
    }

    pub fn x_pos_at_diagonal(&self, diagonal: i32) -> i32 {
        self.kvec[self.index(diagonal)]
    }

    pub fn pos_at_diagonal(&self, diagonal: i32) -> (i32, i32) {
        let token_idx1 = self.x_pos_at_diagonal(diagonal);
        let token_idx2 = token_idx1 - diagonal;
        (token_idx1, token_idx2)
    }

    /// We need to extend the diagonal "domain" by one. If the next
    /// values exits the box boundaries we need to change it in the
    /// opposite direction because (max - min) must be a power of
    /// two.
    ///
    /// Also we initialize the external K value to -1 so that we can
    /// avoid extra conditions in the check inside the core loop.
    pub fn next_d(&mut self) {
        let init_val = if BACK {
            // value should always be larger then bounds
            i32::MAX
        } else {
            // value should always be smaller then bounds
            i32::MIN
        };

        if self.kmin > self.dmin {
            self.kmin -= 1;
            self.write_xpos_at_diagonal(self.kmin - 1, init_val);
        } else {
            self.kmin += 1;
        }

        if self.kmax < self.dmax {
            self.kmax += 1;
            self.write_xpos_at_diagonal(self.kmax + 1, init_val);
        } else {
            self.kmax -= 1;
        }
    }

    pub fn run(
        &mut self,
        file1: &FileSlice,
        file2: &FileSlice,
        mut f: impl FnMut(i32, i32) -> bool,
    ) -> Option<SearchResult> {
        let mut res = None;
        let mut k = self.kmax;
        let row = self.index(self.kmin - 1)..=self.index(self.kmax + 1);
        // Split off the diagonal above `kmax` to be left with one pair of `k - 1` and `k` per iteration.
        let (above, pairs) = self.kvec[row]
            .split_last_mut()
            .expect("the diagonals next to `kmin` and `kmax` are always included");
        let mut above = *above;
        for pair in pairs.rchunks_exact_mut(2) {
            #[cfg(test)]
            cov_mark::hit!(SPLIT_SEARCH_ITER);
            let below = pair[0];
            let mut token_idx1 = if BACK {
                if below < above { below } else { above - 1 }
            } else if below >= above {
                below + 1
            } else {
                above
            };
            above = below;

            let mut token_idx2 = token_idx1 - k;
            let off = if BACK {
                if token_idx1 > 0 && token_idx2 > 0 {
                    let tokens1 = &file1.tokens[..token_idx1 as usize];
                    let tokens2 = &file2.tokens[..token_idx2 as usize];
                    common_postfix(tokens1, tokens2)
                } else {
                    0
                }
            } else if token_idx1 < file1.len() as i32 && token_idx2 < file2.len() as i32 {
                let tokens1 = &file1.tokens[token_idx1 as usize..];
                let tokens2 = &file2.tokens[token_idx2 as usize..];
                common_prefix(tokens1, tokens2)
            } else {
                0
            };

            if off > SNAKE_CNT {
                res = Some(SearchResult::Snake);
            }

            if BACK {
                token_idx1 -= off as i32;
                token_idx2 -= off as i32;
            } else {
                token_idx1 += off as i32;
                token_idx2 += off as i32;
            }
            pair[1] = token_idx1;

            if f(k, token_idx1) {
                return Some(SearchResult::Found { token_idx1, token_idx2 });
            }

            k -= 2;
        }

        res
    }

    pub fn best_position(&self, file1: &FileSlice, file2: &FileSlice) -> (isize, i32) {
        let mut best_distance: isize = if BACK { isize::MAX } else { -1 };
        let mut best_token_idx1 = if BACK { i32::MAX } else { -1 };
        let mut k = self.kmax;
        while k >= self.kmin {
            let mut token_idx1 = self.x_pos_at_diagonal(k);
            if BACK {
                token_idx1 = token_idx1.max(0);
            } else {
                token_idx1 = token_idx1.min(file1.len() as i32);
            }
            let mut token_idx2 = token_idx1 - k;
            if BACK {
                if token_idx2 < 0 {
                    token_idx1 = k;
                    token_idx2 = 0;
                }
            } else if token_idx2 > file2.len() as i32 {
                token_idx1 = file2.len() as i32 + k;
                token_idx2 = file2.len() as i32;
            }

            let distance = token_idx1 as isize + token_idx2 as isize;
            if BACK && distance < best_distance || !BACK && distance > best_distance {
                best_distance = distance;
                best_token_idx1 = token_idx1;
            }

            k -= 2;
        }
        (best_distance, best_token_idx1)
    }

    pub fn found_snake(&self, ec: u32, file1: &FileSlice, file2: &FileSlice) -> Option<(i32, i32)> {
        let mut best_score = 0;
        let mut best_token_idx1 = 0;
        let mut best_token_idx2 = 0;
        let mut k = self.kmax;
        while k >= self.kmin {
            let (token_idx1, token_idx2) = self.pos_at_diagonal(k);
            if BACK {
                if !(0..file1.len() as i32 - SNAKE_CNT as i32).contains(&token_idx1) {
                    k -= 2;
                    continue;
                }
                if !(0..file2.len() as i32 - SNAKE_CNT as i32).contains(&token_idx2) {
                    k -= 2;
                    continue;
                }
            } else {
                if !(SNAKE_CNT as i32..file1.len() as i32).contains(&token_idx1) {
                    k -= 2;
                    continue;
                }
                if !(SNAKE_CNT as i32..file2.len() as i32).contains(&token_idx2) {
                    k -= 2;
                    continue;
                }
            }

            let main_diagonal_distance = k.unsigned_abs() as usize;
            let distance = if BACK {
                (file1.len() - token_idx1 as u32) + (file2.len() - token_idx2 as u32)
            } else {
                token_idx1 as u32 + token_idx2 as u32
            };
            let score = distance as usize + main_diagonal_distance;
            if score > (K_HEUR * ec) as usize && score > best_score {
                let is_snake = if BACK {
                    file1.tokens[token_idx1 as usize..]
                        .iter()
                        .zip(&file2.tokens[token_idx2 as usize..])
                        .take(SNAKE_CNT as usize)
                        .all(|(token1, token2)| token1 == token2)
                } else {
                    file1.tokens[..token_idx1 as usize]
                        .iter()
                        .zip(&file2.tokens[..token_idx2 as usize])
                        .rev()
                        .take(SNAKE_CNT as usize)
                        .all(|(token1, token2)| token1 == token2)
                };
                if is_snake {
                    best_token_idx1 = token_idx1;
                    best_token_idx2 = token_idx2;
                    best_score = score;
                }
            }

            k -= 2;
        }

        (best_score > 0).then_some((best_token_idx1, best_token_idx2))
    }
}

/// The result of a middle snake search iteration.
#[derive(Debug)]
pub enum SearchResult {
    /// A good snake was found but not necessarily the middle snake.
    Snake,
    /// The middle snake was found at the specified token positions.
    Found {
        /// Token index in the first sequence.
        token_idx1: i32,
        /// Token index in the second sequence.
        token_idx2: i32,
    },
}

#[cfg(test)]
mod tests {
    use super::MiddleSnakeSearch;

    #[test]
    fn index_of_diagonals_further_apart_than_i32_max() {
        let (dmin, dmax) = (-(i32::MAX - 1), i32::MAX - 1);
        let search = MiddleSnakeSearch::<true> {
            kvec: &mut [],
            kmin: 0,
            kmax: 0,
            dmin,
            dmax,
        };
        assert_eq!(search.index(dmin - 1), 0, "the first diagonal is the one below `dmin`");
        assert_eq!(
            search.index(dmax + 1) as u64,
            2 * (i32::MAX as u64),
            "the last diagonal is the one above `dmax`, for the longest files which can be compared"
        );
    }
}
