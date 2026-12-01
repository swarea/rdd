use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

use crate::agent::invalid;
use crate::entropy;
use std::io;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sector {
    pub id: String,
    pub label: String,
    #[serde(default = "unit_weight")]
    pub weight: u32,
}

fn unit_weight() -> u32 {
    1
}

pub struct Wheel {
    sectors: Vec<Sector>,
    total: u64,
    recovery: bool,
}

#[derive(Clone)]
pub struct Draw<'a> {
    pub wheel: &'a Wheel,
    pub selected: usize,
    pub seed: u64,
    pub attempt: u8,
}

const RECOVERY: [(&str, &str, u32, &str); 4] = [
    (
        "isolate",
        "Isolate",
        4,
        "Reproduce the failure with the smallest relevant test or input before editing.",
    ),
    (
        "trace",
        "Trace",
        3,
        "Follow the first actionable error to its source before changing the implementation.",
    ),
    (
        "rethink",
        "Reconsider",
        2,
        "Compare the current approach with one plausible alternative using the failure as evidence.",
    ),
    ("continue", "Continue", 1, "Continue ordinary diagnosis."),
];

impl Wheel {
    pub fn recovery() -> Self {
        let mut wheel = Self::new(
            RECOVERY
                .iter()
                .map(|&(id, label, weight, _)| Sector {
                    id: id.to_owned(),
                    label: label.to_owned(),
                    weight,
                })
                .collect(),
        )
        .unwrap();
        wheel.recovery = true;
        wheel
    }

    pub fn new(sectors: Vec<Sector>) -> io::Result<Self> {
        if !(2..=9).contains(&sectors.len()) {
            return Err(invalid("a wheel needs 2 to 9 sectors"));
        }
        let mut ids = std::collections::HashSet::new();
        for sector in &sectors {
            if sector.weight == 0
                || !crate::agent::valid_id(&sector.id)
                || sector.label.trim().is_empty()
                || sector.label.len() > 160
                || sector.label.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                || !ids.insert(&sector.id)
            {
                return Err(invalid(
                    "wheel sectors need distinct IDs, short labels, and positive weights",
                ));
            }
        }
        let total = sectors.iter().map(|sector| u64::from(sector.weight)).sum();
        Ok(Self {
            sectors,
            total,
            recovery: false,
        })
    }

    pub fn sectors(&self) -> &[Sector] {
        &self.sectors
    }

    pub fn sample(&self, seed: u64) -> Draw<'_> {
        Draw {
            wheel: self,
            selected: self.pick(seed, None),
            seed,
            attempt: 1,
        }
    }

    pub fn fingerprint(&self) -> String {
        let sectors = serde_json::to_vec(&self.sectors).unwrap();
        let guidance = if self.recovery {
            serde_json::to_vec(&RECOVERY).unwrap()
        } else {
            Vec::new()
        };
        format!(
            "sha256:{}",
            entropy::hex(&entropy::digest(b"wheel-v1", &[&sectors, &guidance]))
        )
    }

    fn pick(&self, seed: u64, excluded: Option<usize>) -> usize {
        let excluded_weight = excluded.map_or(0, |index| u64::from(self.sectors[index].weight));
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        self.sector_for(rng.random_range(0..self.total - excluded_weight), excluded)
    }

    /// The sector a uniform ticket lands in, skipping an excluded sector.
    fn sector_for(&self, mut ticket: u64, excluded: Option<usize>) -> usize {
        for (index, sector) in self.sectors.iter().enumerate() {
            if Some(index) == excluded {
                continue;
            }
            let weight = u64::from(sector.weight);
            if ticket < weight {
                return index;
            }
            ticket -= weight;
        }
        unreachable!("ticket falls within the sector weights")
    }
}

impl<'a> Draw<'a> {
    pub fn redraw(&self) -> Self {
        let seed = entropy::seed(
            b"wheel-redraw-v1",
            &[&self.seed.to_le_bytes(), &[self.attempt]],
        );
        Self {
            selected: self.wheel.pick(seed, Some(self.selected)),
            attempt: self.attempt + 1,
            ..*self
        }
    }

    pub fn sector(&self) -> &'a Sector {
        &self.wheel.sectors[self.selected]
    }

    pub fn guidance(&self) -> Option<&'static str> {
        if !self.wheel.recovery {
            return None;
        }
        RECOVERY
            .iter()
            .find(|(id, _, _, _)| *id == self.sector().id)
            .map(|(_, _, _, guidance)| *guidance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ticket_lands_in_proportion_to_the_weights() {
        let wheel = Wheel::recovery();
        let weights = wheel
            .sectors()
            .iter()
            .map(|sector| u64::from(sector.weight));
        let weights = weights.collect::<Vec<_>>();
        for excluded in std::iter::once(None).chain((0..weights.len()).map(Some)) {
            let total = wheel.total - excluded.map_or(0, |index| weights[index]);
            let mut counts = vec![0u64; weights.len()];
            for ticket in 0..total {
                counts[wheel.sector_for(ticket, excluded)] += 1;
            }
            for (index, &count) in counts.iter().enumerate() {
                let expected = if Some(index) == excluded {
                    0
                } else {
                    weights[index]
                };
                assert_eq!(count, expected, "excluding {excluded:?}");
            }
        }
        // Seeds keep their outcomes, so saved draws replay.
        let ids = (1..=3)
            .map(|seed| wheel.sample(seed).sector().id.clone())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["trace", "rethink", "trace"]);
    }

    #[test]
    fn redraw_excludes_even_a_dominant_sector() {
        let wheel = Wheel::new(vec![
            Sector {
                id: "a".into(),
                label: "A".into(),
                weight: u32::MAX,
            },
            Sector {
                id: "b".into(),
                label: "B".into(),
                weight: 1,
            },
        ])
        .unwrap();
        let draw = wheel.sample(42);
        assert_eq!(draw.selected, 0);
        assert_eq!(draw.redraw().selected, 1);
        assert_eq!(draw.redraw().redraw().selected, 0);
    }
}
