//! A capsule pool. Each row holds one outcome's capsules; a draw stirs the
//! capsules still in the pool and lifts out the recorded one, which stays out
//! until the pool refills. The pool shown is the recorded state.

use super::view::{Frame, Palette, center, clean_label, clip, columns, glyphs, place};

pub struct Pool {
    pub labels: Vec<String>,
    /// Capsules of each outcome in a full pool.
    pub capsules: Vec<u32>,
    /// Capsules of each outcome left before the first draw shown.
    pub left: Vec<u32>,
    /// The outcomes drawn, in order.
    pub draws: Vec<usize>,
    /// The settings the drawn outcome joins, shown above the pool.
    pub context: Option<String>,
}

impl Pool {
    /// The capsules left before each draw, refilling an empty pool.
    fn states(&self) -> Vec<Vec<u32>> {
        let mut left = self.left.clone();
        let mut states = Vec::new();
        for &drawn in &self.draws {
            if left.iter().all(|&count| count == 0) {
                left.clone_from(&self.capsules);
            }
            states.push(left.clone());
            if let Some(left) = left.get_mut(drawn) {
                *left = left.saturating_sub(1);
            }
        }
        states
    }

    /// Whether every draw takes a capsule that was in the pool.
    pub fn consistent(&self) -> bool {
        self.labels.len() == self.capsules.len()
            && self.left.len() == self.capsules.len()
            && !self.draws.is_empty()
            && self
                .left
                .iter()
                .zip(&self.capsules)
                .all(|(left, full)| left <= full)
            && self
                .states()
                .iter()
                .zip(&self.draws)
                .all(|(state, &drawn)| drawn < state.len() && state[drawn] > 0)
    }
}

/// Stirring before each capsule lifts out, and the pause after it.
const STIR: f64 = 0.59;
const LIFT: f64 = 0.38;
const PAUSE: f64 = 0.25;

pub struct View {
    pool: Pool,
    states: Vec<Vec<u32>>,
    delay: f64,
}

impl View {
    pub fn new(mut pool: Pool, delay: f64) -> Self {
        for label in &mut pool.labels {
            *label = clean_label(label);
        }
        let states = pool.states();
        Self {
            pool,
            states,
            delay,
        }
    }

    fn step(&self) -> f64 {
        STIR + LIFT + PAUSE
    }

    pub fn stop(&self) -> f64 {
        self.delay + self.step() * self.pool.draws.len() as f64 - PAUSE
    }

    pub fn delay(&self) -> f64 {
        self.delay
    }

    pub fn selected_label(&self) -> String {
        self.pool
            .draws
            .iter()
            .map(|&drawn| self.pool.labels[drawn].as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The exact chance of the recorded sequence: each capsule among those
    /// left at its draw.
    fn chance(&self) -> (u128, u128) {
        let (mut ways, mut total) = (1u128, 1u128);
        for (state, &drawn) in self.states.iter().zip(&self.pool.draws) {
            ways *= u128::from(state[drawn]);
            total *= u128::from(state.iter().sum::<u32>());
        }
        crate::dice::reduce((ways, total))
    }

    /// The caption: the pool's count during the draw `index`, or the result.
    fn outcome(&self, settled: bool, index: usize, out: bool) -> String {
        let separator = glyphs().separator;
        let full: u32 = self.pool.capsules.iter().sum();
        let first = &self.states[0];
        if !settled {
            let left = self.states[index].iter().sum::<u32>() - u32::from(out);
            return format!("{left} of {full} capsules in the pool");
        }
        if let [drawn] = self.pool.draws[..] {
            let left = first.iter().sum::<u32>();
            return format!(
                "{}{separator}{} of {left} capsules ({:.2}%)",
                self.pool.labels[drawn],
                first[drawn],
                f64::from(first[drawn]) / f64::from(left) * 100.0
            );
        }
        let (ways, total) = self.chance();
        format!(
            "{}{separator}{ways} in {total} for this order",
            self.selected_label()
        )
    }

    pub fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        palette: Palette,
        observing: bool,
    ) -> Frame {
        let glyph = glyphs();
        let available = usize::from(size.0.saturating_sub(1));
        let time = elapsed.map_or(0.0, |time| time - self.delay);
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let step = self.step();
        // The draw under way, and how far it has gone.
        let index = if elapsed.is_some() && time > 0.0 {
            ((time / step) as usize).min(self.pool.draws.len() - 1)
        } else {
            0
        };
        let within = time - index as f64 * step;
        let lifted = elapsed.is_some() && within >= STIR;
        let out = settled || elapsed.is_some() && within >= STIR + LIFT;
        let state = &self.states[index];
        let drawn = self.pool.draws[index];
        let hint = if observing || settled {
            ""
        } else if elapsed.is_some() {
            palette.hint("Enter / Space  Skip     Esc  Cancel")
        } else {
            palette.hint("Enter / Space  Draw     Esc  Cancel")
        };

        let name_width = self
            .pool
            .labels
            .iter()
            .map(|label| columns(label))
            .max()
            .unwrap_or(0)
            .min(24);
        let most = *self.pool.capsules.iter().max().unwrap_or(&1) as usize;
        let outlet = most * 2 + 2;
        let row_width = name_width + 2 + outlet + 1;
        let refilled = index > 0 && self.states[index - 1].iter().sum::<u32>() == 1;
        let outcome = if refilled && within < STIR / 2.0 {
            format!(
                "Pool refilled{}{} capsules",
                glyph.separator,
                state.iter().sum::<u32>()
            )
        } else {
            self.outcome(settled, index, out)
        };
        if available < row_width.max(20) || usize::from(size.1) < self.pool.labels.len() + 4 {
            let width = available.min(60);
            let line = if out || settled {
                format!("{} {}", glyph.ball, self.pool.labels[drawn])
            } else {
                format!("{} {}", glyph.ball, state.iter().sum::<u32>())
            };
            let mut lines = vec![palette.bold(&clip(&line, width))];
            if size.1 >= 2 {
                let text = clip(&outcome, width);
                lines.push(if settled {
                    palette.result(&text)
                } else {
                    palette.dim(&text)
                });
            }
            return place(size, width, lines);
        }

        // Stirring lights one capsule in the pool at a time. It is a display
        // effect derived from time; the draw is already recorded.
        let progress = (within / STIR).clamp(0.0, 1.0);
        let stir = (12.0 * (1.0 - (1.0 - progress).powi(2))) as usize;
        let in_pool: Vec<(usize, usize)> = state
            .iter()
            .enumerate()
            .flat_map(|(row, &count)| (0..count as usize).map(move |slot| (row, slot)))
            .collect();
        let lit = (!lifted && elapsed.is_some() && !in_pool.is_empty())
            .then(|| in_pool[stir.wrapping_mul(7919) % in_pool.len()]);

        let width = available.min(row_width.max(columns(&outcome)).max(columns(hint)).max(24));
        let mut lines = Vec::new();
        if let Some(context) = &self.pool.context {
            lines.push(palette.dim(&clip(context, width)));
        }
        for (row, label) in self.pool.labels.iter().enumerate() {
            let full = self.pool.capsules[row] as usize;
            let left = state[row] as usize;
            let extraction = (row == drawn && lifted).then(|| {
                let origin = (left - 1) * 2;
                let progress = ((within - STIR) / LIFT).clamp(0.0, 1.0);
                let ease = progress * progress * (3.0 - 2.0 * progress);
                origin + ((outlet - origin) as f64 * ease).round() as usize
            });
            let mut track = String::new();
            for col in 0..=outlet {
                let slot = col / 2;
                let dot = if extraction == Some(col) {
                    palette.result(&glyph.ball.to_string())
                } else if col % 2 != 0 || slot >= full {
                    " ".to_owned()
                } else if slot >= left || extraction.is_some() && slot + 1 == left {
                    palette.dim(&glyph.hollow.to_string())
                } else if lit == Some((row, slot)) {
                    palette.bold(&glyph.ball.to_string())
                } else {
                    glyph.ball.to_string()
                };
                track.push_str(&dot);
            }
            let name = clip(label, name_width);
            let padding = " ".repeat(name_width - columns(&name));
            let name = format!("{name}{padding}");
            let name = if row == drawn && settled {
                palette.result(&name)
            } else if row == drawn && out {
                palette.bold(&name)
            } else {
                palette.dim(&name)
            };
            lines.push(format!("{name}  {}", track.trim_end()));
        }
        lines.push(String::new());
        let outcome = center(&outcome, width);
        lines.push(if settled {
            palette.result(&outcome)
        } else {
            palette.dim(&outcome)
        });
        if !hint.is_empty() {
            lines.push(palette.dim(&center(hint, width)));
        }
        place(size, width, lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(draws: Vec<usize>, left: Vec<u32>) -> Pool {
        Pool {
            labels: ["A", "B", "C"].map(String::from).into(),
            capsules: vec![3, 2, 1],
            left,
            draws,
            context: None,
        }
    }

    #[test]
    fn wide_and_combining_labels_begin_their_rows_at_the_same_socket() {
        super::super::view::use_style(false, true);
        let mut pool = pool(vec![1], vec![3, 2, 1]);
        pool.labels = ["漢字", "한·e\u{301}", "A"].map(String::from).into();
        let view = View::new(pool, 0.0);
        let frame = view.frame((50, 16), Some(0.1), Palette::plain(), true);
        let starts: Vec<_> = frame
            .lines
            .iter()
            .filter(|line| {
                ["漢字", "한", "A"]
                    .iter()
                    .any(|name| line.starts_with(name))
            })
            .filter_map(|line| {
                line.split_once(glyphs().ball)
                    .map(|(label, _)| columns(label))
            })
            .collect();
        assert_eq!(starts.len(), 3);
        assert!(
            starts.windows(2).all(|pair| pair[0] == pair[1]),
            "{starts:?}"
        );
    }

    #[test]
    fn a_pool_replays_only_draws_its_capsules_allow() {
        assert!(pool(vec![0, 0, 2], vec![3, 2, 1]).consistent());
        // C has one capsule; a second C needs the pool to refill first.
        assert!(!pool(vec![2, 2], vec![3, 2, 1]).consistent());
        assert!(pool(vec![2, 2], vec![0, 0, 1]).consistent());
        assert!(!pool(vec![1], vec![3, 0, 1]).consistent());
        assert!(!pool(vec![0], vec![4, 2, 1]).consistent());
    }

    #[test]
    fn the_settled_pool_states_the_exact_chance() {
        let one = View::new(pool(vec![0], vec![3, 2, 1]), 0.0);
        let text = one
            .frame((80, 20), Some(one.stop()), Palette::plain(), true)
            .lines
            .join("\n");
        assert!(text.contains("A · 3 of 6 capsules (50.00%)"), "{text}");
        // A, A, C: 3/6 · 2/5 · 1/4 = 1/20.
        let three = View::new(pool(vec![0, 0, 2], vec![3, 2, 1]), 0.0);
        let text = three
            .frame((80, 20), Some(three.stop()), Palette::plain(), true)
            .lines
            .join("\n");
        assert!(text.contains("A, A, C · 1 in 20 for this order"), "{text}");
        for size in [(80, 20), (30, 8), (12, 3)] {
            for time in [None, Some(0.3), Some(1.0), Some(three.stop())] {
                let frame = three.frame(size, time, Palette::plain(), false);
                assert!(frame.lines.len() <= usize::from(size.1));
                for line in &frame.lines {
                    assert!(
                        usize::from(frame.left) + super::super::view::visible(line)
                            < usize::from(size.0)
                    );
                }
            }
        }
    }
}
