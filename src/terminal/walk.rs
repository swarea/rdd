//! A walk step. A coin spins above the effort the walk last stood on and
//! lands on one level down or up; the marker then moves along the ordered
//! efforts, and a step past either end bumps against it and stays.

use super::view::{Frame, Palette, center, center_lines, clip, columns, glyphs, place};

pub struct Step {
    /// The dimension this walk decides, for an effort.
    pub title: &'static str,
    pub key: Option<u8>,
    pub held: bool,
    /// The candidates in their order, from least to most.
    pub labels: Vec<String>,
    /// Where the walk stood before this step.
    pub from: usize,
    /// The coin's face: `true` one level up.
    pub up: bool,
    /// The settings this step's outcome joins, shown above it.
    pub context: Option<String>,
}

/// How long the coin spins, the marker moves, and the result settles.
const TOSS: f64 = 0.9;
const MOVE: f64 = 0.45;
const SETTLE: f64 = 0.2;
/// Faces the coin turns through before it lands.
const FLIPS: usize = 7;

pub struct View {
    step: Step,
    delay: f64,
}

impl View {
    pub fn new(step: Step, delay: f64) -> Self {
        Self { step, delay }
    }

    pub fn stop(&self) -> f64 {
        self.delay + TOSS + MOVE + SETTLE
    }

    pub fn delay(&self) -> f64 {
        self.delay
    }

    pub fn key(&self) -> Option<u8> {
        self.step.key
    }

    pub fn title(&self) -> &'static str {
        self.step.title
    }

    pub fn held(&self) -> bool {
        self.step.held
    }

    fn count(&self) -> usize {
        self.step.labels.len()
    }

    fn selected(&self) -> usize {
        crate::sample::step(self.step.from, self.step.up, self.count())
    }

    fn blocked(&self) -> bool {
        self.selected() == self.step.from
    }

    pub fn selected_label(&self) -> String {
        self.step.labels[self.selected()].clone()
    }

    /// The face the coin shows: turning, ever more slowly, until it lands
    /// on the recorded face, which it shows from then on.
    fn face(&self, time: f64) -> bool {
        let spun = time - self.delay;
        let turned = (1..=FLIPS)
            .filter(|&flip| TOSS * (flip as f64 / FLIPS as f64).powf(1.6) <= spun)
            .count();
        self.step.up ^ ((FLIPS - turned) % 2 == 1)
    }

    /// The marker's position, in cells from the first candidate, at a time.
    fn position(&self, time: f64) -> f64 {
        let from = self.step.from as f64;
        let progress = ((time - self.delay - TOSS) / MOVE).clamp(0.0, 1.0);
        // Ease out: quick to leave, gentle to arrive.
        let eased = 1.0 - (1.0 - progress).powi(3);
        let toward = if self.step.up { 1.0 } else { -1.0 };
        if self.blocked() {
            // Out toward the end it cannot pass, and back.
            from + toward * 0.35 * (std::f64::consts::PI * progress).sin()
        } else {
            from + toward * eased
        }
    }

    fn outcome(&self, settled: bool) -> String {
        let separator = glyphs().separator;
        if !settled {
            return format!("one level down or up{separator}1/2 each");
        }
        let label = self.selected_label();
        let from = &self.step.labels[self.step.from];
        if self.blocked() {
            let end = if self.step.up { "top" } else { "bottom" };
            format!("{label}{separator}stays at the {end}{separator}1/2")
        } else {
            let way = if self.step.up { "up" } else { "down" };
            format!("{label}{separator}{way} from {from}{separator}1/2")
        }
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
        let time = elapsed.unwrap_or(self.delay);
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let landed = elapsed.is_some_and(|time| time >= self.delay + TOSS);
        let hint = if observing || settled {
            ""
        } else if elapsed.is_some() {
            palette.hint("Enter / Space  Skip     Esc  Cancel")
        } else {
            palette.hint("Enter / Space  Step     Esc  Cancel")
        };
        let arrow = |up: bool| glyph.steps[usize::from(up)];
        let cell = self
            .step
            .labels
            .iter()
            .map(|label| columns(label))
            .max()
            .unwrap_or(1)
            .max(3)
            + 3;
        // One cell per candidate, with room beside each end for a bump.
        let track = cell * self.count() + 2;
        let tall = usize::from(self.step.context.is_some()) + 6;
        if available < track || usize::from(size.1) < tall {
            let width = available.min(60);
            let from = &self.step.labels[self.step.from];
            let step = if elapsed.is_some() {
                arrow(self.face(time))
            } else {
                " "
            };
            let to = if settled {
                self.selected_label()
            } else {
                String::new()
            };
            let mut lines = Vec::new();
            if let Some(context) = self.step.context.as_deref().filter(|_| size.1 >= 3) {
                lines.push(palette.dim(&clip(context, width)));
            }
            lines.push(clip(&format!("{from} {step} {to}"), width));
            if size.1 >= 2 {
                let outcome = clip(&self.outcome(settled), width);
                lines.push(if settled {
                    palette.result(&outcome)
                } else {
                    palette.dim(&outcome)
                });
            }
            lines.truncate(usize::from(size.1));
            let width = center_lines(&mut lines, width);
            return place(size, width, lines);
        }

        let column =
            |position: f64| 1 + (position * cell as f64 + cell as f64 / 2.0).round() as usize;
        let mut lines = Vec::new();
        if let Some(context) = &self.step.context {
            // Centered on the track, as the result below it is.
            lines.push(palette.dim(&center(context, track.min(available))));
        }
        // The coin sits above the effort the walk stood on.
        let mut coin = vec![String::from(" "); track];
        if elapsed.is_some() {
            let face = arrow(self.face(time)).to_owned();
            coin[column(self.step.from as f64)] = if settled {
                palette.result(&face)
            } else if landed {
                palette.bold(&face)
            } else {
                palette.dim(&face)
            };
        }
        lines.push(coin.concat());
        let first = column(0.0);
        let last = column(self.count() as f64 - 1.0);
        let mut line: Vec<String> = (0..track)
            .map(|at| {
                if (first..=last).contains(&at) {
                    palette.dim(glyph.rule)
                } else {
                    String::from(" ")
                }
            })
            .collect();
        for node in 0..self.count() {
            line[column(node as f64)] = palette.dim(&glyph.hollow.to_string());
        }
        let marker = column(if elapsed.is_some() {
            self.position(time)
        } else {
            self.step.from as f64
        })
        .min(track - 1);
        let ball = glyph.ball.to_string();
        line[marker] = if settled {
            palette.result(&ball)
        } else {
            palette.bold(&ball)
        };
        lines.push(line.concat());
        let mut names = String::from(" ");
        for (index, label) in self.step.labels.iter().enumerate() {
            let text = center(label, cell);
            names.push_str(&if settled && index == self.selected() {
                palette.result(&text)
            } else if index == self.step.from {
                palette.bold(&text)
            } else {
                palette.dim(&text)
            });
        }
        lines.push(names);
        let outcome = self.outcome(settled);
        let width = track
            .max(columns(&outcome))
            .max(columns(hint))
            .min(available);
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

    fn view(from: usize, up: bool) -> View {
        View::new(
            Step {
                title: "EFFORT",
                key: None,
                held: false,
                labels: ["low", "medium", "high", "xhigh"].map(String::from).into(),
                from,
                up,
                context: None,
            },
            0.0,
        )
    }

    #[test]
    fn the_coin_lands_on_its_recorded_face_and_the_marker_on_the_step() {
        for (from, up) in [(1, true), (1, false), (0, false), (3, true)] {
            let walk = view(from, up);
            assert_eq!(walk.face(TOSS), up);
            assert_eq!(walk.face(walk.stop()), up);
            // The coin turns while it spins.
            let faces: std::collections::BTreeSet<bool> = (0..9)
                .map(|tenth| walk.face(0.1 * f64::from(tenth)))
                .collect();
            assert_eq!(faces.len(), 2);
            assert_eq!(walk.position(0.0), from as f64);
            let end = walk.position(walk.stop());
            assert!((end - crate::sample::step(from, up, 4) as f64).abs() < 1e-9);
            // A blocked step leaves the end and returns, never past half a cell.
            if walk.blocked() {
                let peak = walk.position(TOSS + MOVE / 2.0);
                assert!((peak - from as f64).abs() > 0.2 && (peak - from as f64).abs() < 0.5);
            }
        }
    }

    #[test]
    fn walk_frames_fit_and_state_the_step_and_its_chance() {
        let palette = Palette::plain();
        for (from, up, text) in [
            (1, true, "high · up from medium · 1/2"),
            (1, false, "low · down from medium · 1/2"),
            (0, false, "low · stays at the bottom · 1/2"),
            (3, true, "xhigh · stays at the top · 1/2"),
        ] {
            let walk = view(from, up);
            for size in [(80, 24), (30, 12), (20, 3), (120, 40)] {
                for time in [None, Some(0.3), Some(walk.stop())] {
                    let frame = walk.frame(size, time, palette, false);
                    assert!(frame.lines.len() <= usize::from(size.1));
                    for line in &frame.lines {
                        assert!(
                            usize::from(frame.left) + super::super::view::visible(line)
                                < usize::from(size.0),
                            "{size:?} {line:?}"
                        );
                    }
                }
            }
            let settled = walk.frame((80, 24), Some(walk.stop()), palette, true);
            assert!(
                settled.lines.join("\n").contains(text),
                "{:?}",
                settled.lines
            );
        }
    }
}
