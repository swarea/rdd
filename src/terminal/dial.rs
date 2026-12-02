use std::f64::consts::TAU;

use super::view::{Frame, Palette, center, clean_label, clip, glyphs, place};

pub struct Dial {
    pub title: &'static str,
    pub key: Option<u8>,
    pub held: bool,
    pub labels: Vec<String>,
    pub weights: Vec<u32>,
    pub selected: usize,
}

pub struct View {
    dial: Dial,
    boundaries: Vec<f64>,
    delay: f64,
    travel: f64,
}

const SPIN: f64 = 1.75;

impl View {
    pub fn new(mut dial: Dial, delay: f64) -> Self {
        dial.labels = dial.labels.iter().map(|label| clean_label(label)).collect();
        let total: f64 = dial.weights.iter().map(|&weight| f64::from(weight)).sum();
        let mut sum = 0.0;
        let boundaries: Vec<_> = dial
            .weights
            .iter()
            .map(|&weight| {
                sum += f64::from(weight);
                sum / total * TAU
            })
            .collect();
        let left = if dial.selected == 0 {
            0.0
        } else {
            boundaries[dial.selected - 1]
        };
        let center = (left + boundaries[dial.selected]) / 2.0;
        let travel = TAU * 2.0 + (-center).rem_euclid(TAU);
        Self {
            dial,
            boundaries,
            delay,
            travel,
        }
    }

    pub fn key(&self) -> Option<u8> {
        self.dial.key
    }
    pub fn held(&self) -> bool {
        self.dial.held
    }
    pub fn title(&self) -> &'static str {
        self.dial.title
    }
    pub fn selected_label(&self) -> &str {
        &self.dial.labels[self.dial.selected]
    }
    pub fn delay(&self) -> f64 {
        self.delay
    }
    pub fn stop(&self) -> f64 {
        self.delay + if self.dial.held { 0.0 } else { SPIN }
    }

    fn position(&self, elapsed: f64) -> f64 {
        if elapsed >= self.stop() {
            return self.travel;
        }
        let fraction = ((elapsed - self.delay) / SPIN).clamp(0.0, 1.0);
        // Integrate a smooth bell-shaped velocity for a settled stop.
        let ease = fraction * fraction * fraction * (10.0 + fraction * (-15.0 + 6.0 * fraction));
        self.travel * ease
    }

    fn sector(&self, angle: f64, position: f64) -> usize {
        let local = (angle - position).rem_euclid(TAU);
        self.boundaries
            .partition_point(|&edge| edge <= local)
            .min(self.boundaries.len() - 1)
    }

    fn start(&self, sector: usize) -> f64 {
        if sector == 0 {
            0.0
        } else {
            self.boundaries[sector - 1]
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
        let width = available.min(56);
        let position = self.position(elapsed.unwrap_or(self.delay));
        let active = self.sector(0.0, position);
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let hint = if observing {
            ""
        } else if settled {
            "Draw complete"
        } else if elapsed.is_some() {
            palette.hint("Enter / Space  Skip     Esc  Cancel")
        } else {
            palette.hint("Enter / Space  Spin     Esc  Cancel")
        };
        let glyph = glyphs();
        let mut lines = vec![palette.dim(&clip(self.dial.title, width))];
        if width >= 42 && size.1 >= if observing { 13 } else { 14 } {
            let marks = self
                .boundaries
                .iter()
                .enumerate()
                .map(|(i, &edge)| {
                    let mid = (self.start(i) + edge) / 2.0 + position;
                    (
                        (8.8 * mid.sin()).round() as i32,
                        (-4.4 * mid.cos()).round() as i32,
                    )
                })
                .collect::<Vec<_>>();
            lines.push(format!("          {}", glyph.pointer));
            for y in -5_i32..=5 {
                let mut ring = String::new();
                for x in -10_i32..=10 {
                    let dx = f64::from(x) / 2.0;
                    let dy = f64::from(y);
                    let radius = dx.hypot(dy);
                    if (3.6..=5.2).contains(&radius) {
                        let angle = dx.atan2(-dy);
                        let sector = self.sector(angle, position);
                        let local = (angle - position).rem_euclid(TAU);
                        let mark = if marks[sector] == (x, y) {
                            (b'1' + sector as u8) as char
                        } else if (local - self.start(sector)).min(self.boundaries[sector] - local)
                            < 0.075
                        {
                            ' '
                        } else if sector == active {
                            glyph.lit
                        } else {
                            glyph.track
                        };
                        let mark = mark.to_string();
                        ring.push_str(&if sector == active {
                            palette.aperture(&mark, settled, true)
                        } else {
                            palette.dim(&mark)
                        });
                    } else {
                        ring.push(if x == 0 && y == 0 { glyph.hub } else { ' ' });
                    }
                }
                let index = (y + 4) as usize;
                let entry = self
                    .dial
                    .labels
                    .get(index)
                    .map_or_else(String::new, |label| {
                        let marker = if index == active && elapsed.is_some() {
                            glyph.marker
                        } else {
                            ' '
                        };
                        let text = clip(
                            &format!(
                                "{marker}{} {label}{}{}",
                                index + 1,
                                glyph.separator,
                                self.dial.weights[index]
                            ),
                            width - 25,
                        );
                        if index == active && settled {
                            palette.result(&text)
                        } else if index == active {
                            palette.bold(&text)
                        } else {
                            palette.dim(&text)
                        }
                    });
                lines.push(format!("{ring}    {entry}"));
            }
        } else {
            if size.1 >= 4 {
                lines.push(center(glyph.pointer, width));
            }
            let value = if elapsed.is_some() {
                &self.dial.labels[active]
            } else {
                ""
            };
            lines.push(palette.aperture(&center(value, width.min(26)), settled, elapsed.is_some()));
        }
        if !hint.is_empty() {
            lines.push(palette.dim(&clip(hint, width)));
        }
        place(size, width, lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_weighted_sector_stops_below_the_pointer() {
        for selected in 0..4 {
            let view = View::new(
                Dial {
                    title: "RECOVERY",
                    key: None,
                    held: false,
                    labels: vec!["A".into(), "B".into(), "C".into(), "D".into()],
                    weights: vec![7, 2, 1, 19],
                    selected,
                },
                0.88,
            );
            assert_eq!(view.sector(0.0, view.position(view.stop())), selected);
            assert_eq!(view.position(view.stop() + 1.0), view.travel);
        }
    }
}
