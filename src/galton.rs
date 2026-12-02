//! A Galton board: one ball falls through rows of pegs.
//!
//! Each peg sends the ball left or right with equal chance, so after `n`
//! rows it lands in bin `k`, the number of rightward bounces, with
//! probability C(n, k) / 2^n. Every path is equally likely, but the bins
//! are not: the middle collects the most paths. Over an ordered set of
//! choices, the board favors the middle and rarely reaches either end.

use std::io;

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::agent::invalid;

pub const MAX_ROWS: u8 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Board {
    pub rows: u8,
}

impl Board {
    pub fn new(rows: u8) -> io::Result<Self> {
        if (1..=MAX_ROWS).contains(&rows) {
            Ok(Self { rows })
        } else {
            Err(invalid(format!(
                "a Galton board has 1 to {MAX_ROWS} rows of pegs"
            )))
        }
    }

    /// The bounces of one ball: `true` sends it right.
    pub fn drop(self, seed: u64) -> Vec<bool> {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        (0..self.rows).map(|_| rng.random::<bool>()).collect()
    }

    pub fn bins(self) -> usize {
        usize::from(self.rows) + 1
    }

    /// Paths that end in `bin` and the number of equally likely paths.
    pub fn counts(self, bin: usize) -> (u128, u128) {
        let rows = u128::from(self.rows);
        let bin = bin as u128;
        if bin > rows {
            return (0, 1 << rows);
        }
        // C(n, k) built up as an exact running product.
        let ways = (0..bin).fold(1u128, |ways, i| ways * (rows - i) / (i + 1));
        (ways, 1 << rows)
    }
}

/// The bin a path lands in.
pub fn bin(path: &[bool]) -> usize {
    path.iter().filter(|&&right| right).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_follow_the_binomial_distribution_exactly() {
        for rows in 1..=MAX_ROWS {
            let board = Board::new(rows).unwrap();
            // Every path, enumerated, lands where the counts say.
            let mut landed = vec![0u128; board.bins()];
            for path in 0..1u32 << rows {
                let bounces: Vec<bool> = (0..rows).map(|row| path >> row & 1 == 1).collect();
                landed[bin(&bounces)] += 1;
            }
            for (k, &paths) in landed.iter().enumerate() {
                assert_eq!(board.counts(k), (paths, 1 << rows), "{rows} rows, bin {k}");
            }
            assert_eq!(board.counts(board.bins()).0, 0);
        }
        assert_eq!(Board::new(2).unwrap().counts(1), (2, 4));
        assert_eq!(Board::new(6).unwrap().counts(3), (20, 64));
        assert!(Board::new(0).is_err() && Board::new(MAX_ROWS + 1).is_err());
    }

    #[test]
    fn seeds_keep_their_paths() {
        let board = Board::new(6).unwrap();
        let path = board.drop(42);
        assert_eq!(path.len(), 6);
        assert_eq!(path, board.drop(42));
        // Pinned, so a saved seed keeps replaying the same fall.
        let pinned: Vec<usize> = (1..=6).map(|seed| bin(&board.drop(seed))).collect();
        assert_eq!(pinned, PINNED);
    }

    const PINNED: [usize; 6] = [3, 4, 3, 4, 2, 1];
}
