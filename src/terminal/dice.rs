//! A dice instrument. Each die tumbles and settles in turn on its recorded
//! value. The faces shown while tumbling are a display effect derived from
//! time, not draws.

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
    fn face(&self, index: usize, time: f64) -> String {
        if time >= self.settles(index) {
            return self.roll.values[index].to_string();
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
            (value % self.roll.faces + 1).to_string()
        } else {
            face.to_string()
        }
    }

    fn outcome(&self, settled: bool) -> String {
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
        if available < row.max(24) || size.1 < 7 {
            let width = available.min(60);
            let faces = (0..count)
                .map(|index| self.face(index, time))
                .collect::<Vec<_>>()
                .join(glyphs().separator);
            let mut lines = vec![if width < 6 {
                palette.bold(&clip(&faces, width))
            } else {
                format!("{} {}", palette.bold("DICE"), clip(&faces, width - 5))
            }];
            if size.1 >= 2 {
                lines.push(palette.dim(&clip(&outcome, width)));
            }
            lines.truncate(usize::from(size.1));
            let width = center_lines(&mut lines, width);
            return place(size, width, lines);
        }

        let width = available.min(row.max(44));
        let mut lines = Vec::new();
        if !self.roll.title.is_empty() {
            lines.push(palette.dim(&clip(self.roll.title, width)));
        }
        let mut top = Vec::new();
        let mut middle = Vec::new();
        let mut bottom = Vec::new();
        for index in 0..count {
            let face = center(&self.face(index, time), self.width);
            let done = elapsed.is_some() && time >= self.settles(index);
            let landing = done && time < self.settles(index) + LANDING;
            let glyph = glyphs();
            let (corners, edge, side) = if landing {
                (glyph.heavy_corners, glyph.heavy_rule, glyph.heavy_side)
            } else {
                (glyph.corners, glyph.rule, glyph.side)
            };
            top.push(format!(
                "{}{}{}",
                corners[0],
                edge.repeat(self.width),
                corners[1]
            ));
            middle.push(format!(
                "{side}{}{side}",
                if done {
                    palette.bold(&face)
                } else {
                    palette.dim(&face)
                }
            ));
            bottom.push(format!(
                "{}{}{}",
                corners[2],
                edge.repeat(self.width),
                corners[3]
            ));
        }
        lines.push(top.join(" "));
        lines.push(middle.join(" "));
        lines.push(bottom.join(" "));
        lines.push(String::new());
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

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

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
