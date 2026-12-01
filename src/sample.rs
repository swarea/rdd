use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Serialize;

struct Model {
    label: &'static str,
    efforts: &'static [usize],
}

const MODELS: [Model; 4] = [
    Model {
        label: "Lark",
        efforts: &[0, 1],
    },
    Model {
        label: "Kestrel",
        efforts: &[0, 1, 2],
    },
    Model {
        label: "Merlin",
        efforts: &[1, 2, 3],
    },
    Model {
        label: "Osprey",
        efforts: &[0, 1, 2],
    },
];

const EFFORTS: [&str; 4] = ["Low", "Medium", "High", "Extra high"];

const STRATEGIES: [(&str, &str); 6] = [
    (
        "Direct",
        "Use the most straightforward implementation path.",
    ),
    (
        "Explore",
        "Trace the surrounding code and conventions before choosing an approach.",
    ),
    (
        "Minimal",
        "Make the smallest change that satisfies the task.",
    ),
    (
        "Rethink",
        "Compare two approaches before committing to one.",
    ),
    ("Creative", "Try an unconventional approach and verify it."),
    (
        "Careful",
        "Check edge cases and failure paths before finishing.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    seed: u64,
    model: usize,
    effort: usize,
    strategy: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ResultRecord {
    pub catalog: &'static str,
    pub seed: String,
    pub model: &'static str,
    pub effort: &'static str,
    pub strategy: &'static str,
    pub guidance: &'static str,
    pub applied: bool,
}

impl Draw {
    pub fn sample(seed: u64) -> Self {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let model = rng.random_range(0..MODELS.len());
        let efforts = MODELS[model].efforts;
        Self {
            seed,
            model,
            effort: efforts[rng.random_range(0..efforts.len())],
            strategy: rng.random_range(0..STRATEGIES.len()),
        }
    }

    pub fn record(self) -> ResultRecord {
        let (strategy, guidance) = STRATEGIES[self.strategy];
        ResultRecord {
            catalog: "demo",
            seed: self.seed.to_string(),
            model: MODELS[self.model].label,
            effort: EFFORTS[self.effort],
            strategy,
            guidance,
            applied: false,
        }
    }

    pub fn reels(self) -> [Reel; 3] {
        [
            Reel {
                labels: MODELS.iter().map(|model| model.label).collect(),
                target: self.model,
            },
            Reel {
                labels: MODELS[self.model]
                    .efforts
                    .iter()
                    .map(|&effort| EFFORTS[effort])
                    .collect(),
                target: MODELS[self.model]
                    .efforts
                    .iter()
                    .position(|&effort| effort == self.effort)
                    .expect("the draw uses the selected model's effort set"),
            },
            Reel {
                labels: STRATEGIES.iter().map(|&(label, _)| label).collect(),
                target: self.strategy,
            },
        ]
    }
}

pub struct Reel {
    pub labels: Vec<&'static str>,
    pub target: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_only_compatible_efforts_and_reaches_every_candidate() {
        let mut pairs = std::collections::HashSet::new();
        let mut strategies = std::collections::HashSet::new();
        for seed in 0..4096 {
            let draw = Draw::sample(seed);
            assert!(MODELS[draw.model].efforts.contains(&draw.effort));
            let [model, effort, strategy] = draw.reels().map(|reel| reel.labels[reel.target]);
            let record = draw.record();
            assert_eq!(
                (model, effort, strategy),
                (record.model, record.effort, record.strategy)
            );
            pairs.insert((draw.model, draw.effort));
            strategies.insert(draw.strategy);
        }
        assert_eq!(
            pairs.len(),
            MODELS
                .iter()
                .map(|model| model.efforts.len())
                .sum::<usize>()
        );
        assert_eq!(strategies.len(), STRATEGIES.len());
    }

    #[test]
    fn fixed_seed_keeps_the_same_result() {
        let record = Draw::sample(42).record();
        assert_eq!(record, Draw::sample(42).record());
        assert_eq!(record.seed, "42");
        assert_ne!(
            Draw::sample(42).reels().map(|reel| reel.target),
            Draw::sample(43).reels().map(|reel| reel.target)
        );
    }
}
