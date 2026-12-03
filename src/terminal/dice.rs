//! A dice instrument. Each die tumbles and settles in turn on its recorded
//! value. The faces shown while tumbling are a display effect derived from
//! time, not draws.

use super::cube;
use super::view::{Frame, Glyphs, Palette, center, center_lines, clip, glyphs, place};

pub struct Roll {
    pub title: &'static str,
    pub faces: u16,
    pub values: Vec<u16>,
    /// Activation: the roll succeeds at or below this value.
    pub threshold: Option<u32>,
    /// The exact probability of the total as a reduced fraction, for
    /// several dice.
    pub probability: Option<(u128, u128)>,
    /// The instrument this roll enables, shown once the dice settle.
    pub next: Option<&'static str>,
    /// What a roll at or below the threshold does, and what one above it
    /// does, when not activation.
    pub verbs: Option<[&'static str; 2]>,
    /// The settings the outcome concerns, shown beneath it once settled.
    pub context: Option<String>,
}

const TUMBLE: f64 = 0.9;
/// Face changes over a die's tumble.
const TURNS: f64 = 14.0;
/// How long a die that just landed keeps a heavy outline.
const LANDING: f64 = 0.25;
const STAGGER: f64 = 0.28;

pub struct View {
    roll: Roll,
    delay: f64,
    width: usize,
}

impl View {
    pub fn new(roll: Roll, delay: f64) -> Self {
        let width = roll.faces.to_string().len() + 4;
        Self { roll, delay, width }
    }

    pub fn stop(&self) -> f64 {
        self.settles(self.roll.values.len().saturating_sub(1))
    }

    fn settles(&self, index: usize) -> f64 {
        self.delay + TUMBLE + STAGGER * index as f64
    }

    fn sum(&self) -> u32 {
        self.roll.values.iter().map(|&value| u32::from(value)).sum()
    }

    pub fn selected_label(&self) -> String {
        match (self.roll.values.len(), self.roll.threshold) {
            (1, _) => self.roll.values[0].to_string(),
            _ => format!("{} (sum {})", self.joined(), self.sum()),
        }
    }

    fn joined(&self) -> String {
        self.roll
            .values
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(glyphs().separator)
    }

    /// The value a die shows at a moment of its tumble.
    fn face(&self, index: usize, time: f64) -> u16 {
        if time >= self.settles(index) {
            return self.roll.values[index];
        }
        // The tumble slows as the die nears its settle time: the phase grows
        // like 1 - (1 - p)^2, so faces change quickly at first, then rarely.
        let progress = ((time - self.delay) / (self.settles(index) - self.delay)).clamp(0.0, 1.0);
        let phase = (TURNS * (1.0 - (1.0 - progress).powi(2))) as u64;
        let mixed = (phase + index as u64 * 7919).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 33;
        let face = (mixed % u64::from(self.roll.faces)) as u16 + 1;
        // The last face before landing differs from the result, so the
        // landing itself is visible.
        let value = self.roll.values[index];
        if face == value && self.roll.faces > 1 {
            value % self.roll.faces + 1
        } else {
            face
        }
    }

    pub fn outcome(&self, settled: bool) -> String {
        let dice = format!("{}d{}", self.roll.values.len(), self.roll.faces);
        let Glyphs {
            separator, at_most, ..
        } = glyphs();
        match self.roll.threshold {
            Some(threshold) if settled => {
                let total = self.sum();
                let [pass, fail] = self
                    .roll
                    .verbs
                    .unwrap_or(["activates", "does not activate"]);
                if total <= threshold {
                    format!("{total} {at_most} {threshold}{separator}{pass}")
                } else {
                    format!("{total} > {threshold}{separator}{fail}")
                }
            }
            Some(threshold) => {
                let [pass, _] = self.roll.verbs.unwrap_or(["activates", ""]);
                format!("{dice}{separator}{pass} at {threshold} or less")
            }
            None if settled && self.roll.values.len() > 1 => match self.roll.probability {
                Some((ways, total)) => format!(
                    "Sum {}{separator}{ways}/{total} of rolls ({:.2}%)",
                    self.sum(),
                    ways as f64 / total as f64 * 100.0
                ),
                None => format!("Sum {}", self.sum()),
            },
            None if settled && self.roll.faces == 6 => format!("{dice}{separator}{}", self.sum()),
            None => dice,
        }
    }

    pub fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        palette: Palette,
        observing: bool,
    ) -> Frame {
        let available = usize::from(size.0.saturating_sub(1));
        let time = elapsed.unwrap_or(0.0);
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let hint = match (observing, settled, elapsed.is_some()) {
            (_, true, _) if self.roll.next.is_some() => self.roll.next.unwrap(),
            (true, _, _) | (false, true, _) => "",
            (false, false, true) => palette.hint("Enter / Space  Skip     Esc  Cancel"),
            (false, false, false) => palette.hint("Enter / Space  Roll     Esc  Cancel"),
        };
        let count = self.roll.values.len();
        let row = count * (self.width + 2) + count.saturating_sub(1);
        let outcome = self.outcome(settled);
        let projected = count * cube::COLUMNS + count.saturating_sub(1);
        if self.roll.faces == 6
            && palette.subcells()
            && available >= projected
            && usize::from(size.1) >= cube::ROWS + 4
        {
            let mut lines = vec![String::new(); cube::ROWS];
            for (index, &value) in self.roll.values.iter().enumerate() {
                let phase =
                    ((time - self.delay) / (self.settles(index) - self.delay)).clamp(0.0, 1.0);
                let visible = if elapsed.is_some() {
                    value
                } else {
                    1 + (index % 6) as u16
                };
                let die = cube::draw(visible, phase, index, phase == 1.0, palette);
                for (line, row) in lines.iter_mut().zip(die) {
                    if index > 0 {
                        line.push(' ');
                    }
                    line.push_str(&row);
                }
            }
            if !self.roll.title.is_empty() {
                lines.insert(0, palette.dim(self.roll.title));
            }
            lines.push(if settled {
                palette.result(&clip(&outcome, available))
            } else {
                palette.dim(&clip(&outcome, available))
            });
            if let Some(context) = self.roll.context.as_deref().filter(|_| settled) {
                lines.push(palette.held(&clip(context, available)));
            }
            if !hint.is_empty() {
                lines.push(palette.dim(&clip(hint, available)));
            }
            let width = center_lines(&mut lines, available);
            return place(size, width, lines);
        }
        if available < row.max(24) || size.1 < 7 {
            let width = available.min(60);
            let faces = (0..count)
                .map(|index| self.face(index, time).to_string())
                .collect::<Vec<_>>()
                .join(glyphs().separator);
            let title = if self.roll.title.is_empty() {
                "DICE"
            } else {
                self.roll.title
            };
            let line = if width <= title.len() + 2 {
                palette.bold(&clip(&faces, width))
            } else {
                format!(
                    "{} {}",
                    palette.dim(title),
                    clip(&faces, width - title.len() - 1)
                )
            };
            let mut lines = vec![line];
            if size.1 >= 2 {
                lines.push(palette.dim(&clip(&outcome, width)));
            }
            if size.1 >= 3 && settled {
                if let Some(context) = &self.roll.context {
                    lines.push(palette.held(&clip(context, width)));
                } else if !hint.is_empty() {
                    lines.push(palette.dim(&clip(hint, width)));
                }
            }
            let width = center_lines(&mut lines, width);
            return place(size, width, lines);
        }

        let width = available.min(row.max(44));
        let mut lines = Vec::new();
        if !self.roll.title.is_empty() {
            lines.push(palette.dim(&clip(self.roll.title, width)));
        }
        let glyph = glyphs();
        let pip_faces = self.roll.faces == 6 && size.1 >= 8;
        let body_rows = if pip_faces { 3 } else { 1 };
        let extra = lines.len()
            + body_rows
            + 3
            + usize::from(!hint.is_empty())
            + usize::from(self.roll.context.is_some());
        let bounce = usize::from(size.1) > extra;
        let mut dice = vec![Vec::with_capacity(count); body_rows + 2 + usize::from(bounce)];
        for index in 0..count {
            let face = self.face(index, time);
            let stop = self.settles(index);
            let done = elapsed.is_some() && time >= stop;
            let landing = done && time < stop + LANDING;
            let (corners, edge, side) = if landing {
                (glyph.heavy_corners, glyph.heavy_rule, glyph.heavy_side)
            } else {
                (glyph.corners, glyph.rule, glyph.side)
            };
            let mut die = vec![format!(
                "{}{}{}",
                corners[0],
                edge.repeat(self.width),
                corners[1]
            )];
            for row in 0..body_rows {
                let face = if pip_faces {
                    pips(face, row, glyph.ball)
                } else {
                    center(&face.to_string(), self.width)
                };
                let face = if done {
                    palette.bold(&face)
                } else {
                    palette.dim(&face)
                };
                die.push(format!("{side}{face}{side}"));
            }
            die.push(format!(
                "{}{}{}",
                corners[2],
                edge.repeat(self.width),
                corners[3]
            ));
            if bounce {
                // The last hop is shorter and slower than the first. All
                // dice share a baseline once they land.
                let progress = ((time - self.delay) / (stop - self.delay)).clamp(0.0, 1.0);
                let lifted = elapsed.is_some()
                    && !done
                    && ((progress * 2.0).fract() * std::f64::consts::PI).sin() * (1.0 - progress)
                        > 0.22;
                let gap = " ".repeat(self.width + 2);
                if lifted {
                    die.push(gap);
                } else {
                    die.insert(0, gap);
                }
            }
            for (row, line) in dice.iter_mut().zip(die) {
                row.push(line);
            }
        }
        lines.extend(dice.into_iter().map(|row| row.join(" ")));
        lines.push(" ".repeat(width));
        lines.push(if settled {
            palette.result(&clip(&outcome, width))
        } else {
            palette.dim(&clip(&outcome, width))
        });
        // What the outcome concerns, such as the settings a gate kept.
        if let Some(context) = self.roll.context.as_deref().filter(|_| settled) {
            lines.push(palette.held(&clip(context, width)));
        }
        lines.push(palette.dim(&clip(hint, width)));
        lines.truncate(usize::from(size.1));
        let width = center_lines(&mut lines, width);
        place(size, width, lines)
    }
}

/// A D6 keeps the diagonal, opposite corners, and center of a physical face.
fn pips(face: u16, row: usize, dot: char) -> String {
    let spot = |present| if present { dot } else { ' ' };
    pip_grid(face)
        .skip(row * 3)
        .take(3)
        .map(|(_, on)| spot(on).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn pip_grid(face: u16) -> impl Iterator<Item = (usize, bool)> {
    [
        face >= 2,
        false,
        face >= 4,
        face == 6,
        face % 2 == 1,
        face == 6,
        face >= 4,
        false,
        face >= 2,
    ]
    .into_iter()
    .enumerate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn every_six_sided_face_has_its_number_of_pips() {
        for value in 1..=6 {
            let face = (0..3).map(|row| pips(value, row, 'o')).collect::<Vec<_>>();
            assert_eq!(face.join("").matches('o').count(), usize::from(value));
        }
    }

    #[test]
    fn dice_frames_fit_and_settle_on_the_recorded_values() {
        let palette = Palette::plain();
        let percentile = View::new(
            Roll {
                context: None,
                verbs: None,
                title: "RECOVERY",
                faces: 100,
                values: vec![37],
                threshold: Some(40),
                probability: None,
                next: None,
            },
            0.0,
        );
        let pair = View::new(
            Roll {
                context: None,
                verbs: None,
                title: "STANDALONE",
                faces: 6,
                values: vec![3, 6],
                threshold: None,
                probability: Some((1, 9)),
                next: None,
            },
            0.0,
        );
        let many = View::new(
            Roll {
                context: None,
                verbs: None,
                title: "STANDALONE",
                faces: 1000,
                values: vec![1000; 10],
                threshold: None,
                probability: None,
                next: None,
            },
            0.0,
        );
        for view in [&percentile, &pair, &many] {
            for columns in 1..140 {
                for rows in 1..16 {
                    for time in [None, Some(0.3), Some(1.0), Some(30.0)] {
                        let frame = view.frame((columns, rows), time, palette, true);
                        assert!(frame.top as usize + frame.lines.len() <= rows as usize);
                        for line in &frame.lines {
                            assert!(
                                frame.left as usize + line.width() < columns as usize,
                                "{line}"
                            );
                        }
                    }
                }
            }
        }
        let settled = percentile
            .frame((80, 20), Some(30.0), palette, true)
            .lines
            .join("\n");
        assert!(settled.contains("37 ≤ 40 · activates"));
        let settled = pair
            .frame((80, 20), Some(30.0), palette, false)
            .lines
            .join("\n");
        assert!(settled.contains("Sum 9 · 1/9 of rolls (11.11%)"));
    }
}
