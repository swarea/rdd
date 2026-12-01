//! Dice: discrete numerical outcomes.
//!
//! `NdM` rolls N independent dice with M faces each. Every die is uniform,
//! but their sum is not: two six-sided dice total 7 six times as often as
//! they total 2. The roll keeps each die's value so the sum's probability
//! can be stated exactly.

use std::io;

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::agent::invalid;

pub const MAX_COUNT: u8 = 10;
pub const MAX_FACES: u16 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dice {
    pub count: u8,
    pub faces: u16,
}

impl Dice {
    pub fn parse(text: &str) -> io::Result<Self> {
        let (count, faces) = text.split_once(['d', 'D']).ok_or_else(|| usage(text))?;
        let count = if count.is_empty() {
            1
        } else {
            count.parse().map_err(|_| usage(text))?
        };
        let faces = faces.parse().map_err(|_| usage(text))?;
        if !(1..=MAX_COUNT).contains(&count) || !(2..=MAX_FACES).contains(&faces) {
            return Err(usage(text));
        }
        Ok(Self { count, faces })
    }

    pub fn roll(self, seed: u64) -> Vec<u16> {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        (0..self.count)
            .map(|_| rng.random_range(1..=self.faces))
            .collect()
    }

    /// Ways to reach each sum, indexed from the minimum sum `count`.
    fn ways(self) -> Vec<u128> {
        let faces = usize::from(self.faces);
        let mut ways = vec![1u128; faces];
        for _ in 1..self.count {
            let mut next = vec![0u128; ways.len() + faces - 1];
            let mut window = 0;
            for (index, count) in next.iter_mut().enumerate() {
                if index >= faces {
                    window -= ways[index - faces];
                }
                window += ways.get(index).copied().unwrap_or(0);
                *count = window;
            }
            ways = next;
        }
        ways
    }

    /// The exact probability that the dice total `sum`, as a reduced
    /// fraction: ways to roll it over all equally likely rolls.
    #[cfg(test)]
    pub fn fraction(self, sum: u32) -> (u128, u128) {
        reduce(self.counts(sum))
    }

    /// The number of ways to reach the sum and the size of its sample space.
    pub fn counts(self, sum: u32) -> (u128, u128) {
        let total = u128::from(self.faces).pow(u32::from(self.count));
        let count = sum
            .checked_sub(u32::from(self.count))
            .filter(|&index| index <= u32::from(self.count) * (u32::from(self.faces) - 1))
            .map(|index| self.ways()[index as usize])
            .unwrap_or(0);
        (count, total)
    }

    /// The exact probability that the dice total `sum`.
    #[cfg(test)]
    pub fn probability(self, sum: u32) -> f64 {
        let (count, total) = self.counts(sum);
        count as f64 / total as f64
    }
}

pub fn reduce((count, total): (u128, u128)) -> (u128, u128) {
    let divisor = gcd(count, total);
    (count / divisor, total / divisor)
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn usage(text: &str) -> io::Error {
    invalid(format!(
        "{text:?} is not dice notation. Use NdM with 1 to {MAX_COUNT} dice of 2 to {MAX_FACES} faces, such as 2d6"
    ))
}

impl std::fmt::Display for Dice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}d{}", self.count, self.faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation_and_sum_probabilities_are_exact() {
        assert_eq!(Dice::parse("d6").unwrap(), Dice { count: 1, faces: 6 });
        assert_eq!(
            Dice::parse("2D20").unwrap(),
            Dice {
                count: 2,
                faces: 20
            }
        );
        for bad in ["", "6", "0d6", "11d6", "2d1", "2d1001", "2d", "xd6"] {
            assert!(Dice::parse(bad).is_err(), "{bad}");
        }
        let two = Dice::parse("2d6").unwrap();
        assert!((two.probability(7) - 6.0 / 36.0).abs() < 1e-12);
        assert!((two.probability(2) - 1.0 / 36.0).abs() < 1e-12);
        assert_eq!(two.probability(13), 0.0);
        assert_eq!(two.fraction(9), (1, 9));
        assert_eq!(two.fraction(13), (0, 1));
        assert_eq!(Dice::parse("3d6").unwrap().fraction(11), (1, 8));
        let total: f64 = (3..=18)
            .map(|sum| Dice::parse("3d6").unwrap().probability(sum))
            .sum();
        assert!((total - 1.0).abs() < 1e-12);
        // The largest case stays within u128.
        assert!(Dice::parse("10d1000").unwrap().probability(5005) > 0.0);
        // Seeds keep their outcomes, so saved rolls replay.
        let three = Dice::parse("3d6").unwrap();
        assert_eq!(
            (1..=3).map(|seed| three.roll(seed)).collect::<Vec<_>>(),
            [vec![4, 3, 6], vec![2, 6, 4], vec![1, 4, 4]]
        );
        // Exhaustively, the ways to each total match the 216 rolls of 3d6.
        let mut counts = vec![0u128; 19];
        for a in 1..=6 {
            for b in 1..=6 {
                for c in 1..=6 {
                    counts[a + b + c] += 1;
                }
            }
        }
        for (sum, &count) in counts.iter().enumerate().skip(3) {
            let (ways, total) = three.fraction(sum as u32);
            assert_eq!(ways * 216, count * total, "{sum}");
        }
        let rolls = two.roll(9);
        assert_eq!(rolls, two.roll(9));
        assert!(rolls.iter().all(|&face| (1..=6).contains(&face)));
    }
}
