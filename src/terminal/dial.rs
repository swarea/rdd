use std::f64::consts::TAU;

use super::raster::{Ink, Marker, Raster};
use super::view::{Frame, Palette, center, clean_label, clip, columns, glyphs, place};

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

const SPIN: f64 = 1.45;
const WHEEL_COLUMNS: usize = 21;
const WHEEL_ROWS: usize = 11;
const SECTOR_MARKS: [char; 9] = ['1', '2', '3', '4', '5', '6', '7', '8', '9'];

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
        // A short impulse sets the wheel in motion, then a steady drag
        // slows it down. The speed joins continuously at the handoff.
        let impulse = 0.18;
        let distance = if fraction < impulse {
            fraction * fraction / impulse
        } else {
            1.0 - (1.0 - fraction).powi(2) / (1.0 - impulse)
        };
        self.travel * distance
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

    fn subcell_ring(
        &self,
        position: f64,
        active: usize,
        settled: bool,
        palette: Palette,
    ) -> Vec<String> {
        let center_x = WHEEL_COLUMNS as f64 / 2.0;
        let center_y = WHEEL_ROWS as f64;
        let selected = if settled { Ink::Result } else { Ink::Motion };
        let mut raster = Raster::sample(WHEEL_COLUMNS, WHEEL_ROWS, Marker::Braille, |x, y| {
            let dx = x - center_x;
            let dy = y - center_y;
            let radius = dx.hypot(dy);
            if radius > 10.35 {
                return Ink::Empty;
            }
            if !(1.35..=9.85).contains(&radius) {
                return Ink::Surface;
            }
            if radius < 3.1 {
                return if radius > 2.6 { Ink::Dim } else { Ink::Empty };
            }
            let angle = dx.atan2(-dy);
            let sector = self.sector(angle, position);
            let angle = (angle - position).rem_euclid(TAU);
            let edge_distance = (angle - self.start(sector)).min(self.boundaries[sector] - angle);
            if self.boundaries.len() > 1 && edge_distance < 0.26 / radius {
                Ink::Surface
            } else if sector == active && radius > 7.8 && radius < 9.35 {
                selected
            } else if (8.6..9.1).contains(&radius) {
                Ink::Dim
            } else {
                Ink::Empty
            }
        });
        // Place a sector number only when its whole-cell anchor still lands
        // inside that sector. Fine sectors retain their analytical readout.
        for (sector, &end) in self.boundaries.iter().enumerate().take(9) {
            let angle = (self.start(sector) + end) / 2.0 + position;
            let column = (center_x + 6.0 * angle.sin()).floor() as usize;
            let row = ((center_y - 6.0 * angle.cos()) / 2.0).floor() as usize;
            let dx = column as f64 + 0.5 - center_x;
            let dy = 2.0 * row as f64 + 1.0 - center_y;
            if self.sector(dx.atan2(-dy), position) == sector {
                raster.label(
                    column,
                    row,
                    SECTOR_MARKS[sector],
                    if sector == active { selected } else { Ink::Dim },
                );
            }
        }
        raster.lines(palette)
    }

    pub fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        palette: Palette,
        observing: bool,
    ) -> Frame {
        let available = usize::from(size.0.saturating_sub(1));
        let glyph = glyphs();
        let total: u64 = self
            .dial
            .weights
            .iter()
            .map(|&weight| u64::from(weight))
            .sum();
        let full = available >= 42 && size.1 >= if observing { 13 } else { 14 };
        let width = if full {
            let legend = self
                .dial
                .labels
                .iter()
                .zip(&self.dial.weights)
                .map(|(label, weight)| {
                    3 + columns(label)
                        + columns(glyph.separator)
                        + weight.to_string().len()
                        + 1
                        + total.to_string().len()
                })
                .max()
                .unwrap_or(0);
            available.min((25 + legend).clamp(42, 56))
        } else {
            available.min(40)
        };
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
        let mut lines = vec![palette.dim(&clip(self.dial.title, width))];
        if full {
            let subcells = palette
                .subcells()
                .then(|| self.subcell_ring(position, active, settled, palette));
            let marks = subcells.is_none().then(|| {
                self.boundaries
                    .iter()
                    .enumerate()
                    .take(SECTOR_MARKS.len())
                    .map(|(i, &edge)| {
                        let mid = (self.start(i) + edge) / 2.0 + position;
                        (
                            (8.8 * mid.sin()).round() as i32,
                            (-4.4 * mid.cos()).round() as i32,
                        )
                    })
                    .collect::<Vec<_>>()
            });
            let pointer = if settled {
                palette.result(glyph.pointer)
            } else {
                glyph.pointer.to_owned()
            };
            lines.push(format!("          {pointer}"));
            let legend_start = active
                .saturating_sub(5)
                .min(self.dial.labels.len().saturating_sub(WHEEL_ROWS));
            for y in -5_i32..=5 {
                let mut ring = String::new();
                if let Some(rendered) = &subcells {
                    ring.push_str(&rendered[(y + 5) as usize]);
                } else {
                    for x in -10_i32..=10 {
                        let dx = f64::from(x) / 2.0;
                        let dy = f64::from(y);
                        let radius = dx.hypot(dy);
                        if (3.6..=5.2).contains(&radius) {
                            let angle = dx.atan2(-dy);
                            let sector = self.sector(angle, position);
                            let local = (angle - position).rem_euclid(TAU);
                            let mark = if marks.as_ref().and_then(|marks| marks.get(sector))
                                == Some(&(x, y))
                            {
                                SECTOR_MARKS[sector]
                            } else if (local - self.start(sector))
                                .min(self.boundaries[sector] - local)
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
                }
                let index = if self.dial.labels.len() > 9 {
                    legend_start + (y + 5) as usize
                } else {
                    (y + 4) as usize
                };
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
                        let name = format!("{marker}{} {label}", index + 1);
                        let odds =
                            format!("{}{}/{total}", glyph.separator, self.dial.weights[index]);
                        let room = width - 25;
                        let text = if columns(&odds) + 5 <= room {
                            format!("{}{odds}", clip(&name, room - columns(&odds)))
                        } else {
                            clip(&name, room)
                        };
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
            let track_width = (width.min(33).saturating_sub(1)) | 1;
            if track_width >= 9 && usize::from(size.1) >= 3 + usize::from(!hint.is_empty()) {
                let middle = track_width / 2;
                // Unroll the same weighted sectors around the fixed pointer.
                // The display samples the circumference; the exact sector
                // under the pointer and its weight stay in the readout.
                let sectors: Vec<_> = (0..track_width)
                    .map(|cell| {
                        let angle = (cell as f64 - middle as f64) * TAU / track_width as f64;
                        self.sector(angle, position)
                    })
                    .collect();
                let mut track = " ".repeat((width - track_width) / 2);
                let mut cell = 0;
                while cell < track_width {
                    let sector = sectors[cell];
                    let end = cell
                        + sectors[cell..]
                            .iter()
                            .take_while(|&&item| item == sector)
                            .count();
                    for index in cell..end {
                        let mark = if index == middle {
                            palette.aperture(glyph.pointer, settled, elapsed.is_some())
                        } else if index == (cell + end - 1) / 2
                            && sector != active
                            && let Some(mark) = SECTOR_MARKS.get(sector)
                        {
                            palette.dim(&mark.to_string())
                        } else if sector == active && elapsed.is_some() {
                            palette.bold(&glyph.lit.to_string())
                        } else {
                            palette.dim(&glyph.track.to_string())
                        };
                        track.push_str(&mark);
                    }
                    cell = end;
                }
                lines.push(track);
            }
            let value = elapsed.map_or_else(String::new, |_| {
                let odds = format!("{}{}/{}", glyph.separator, self.dial.weights[active], total);
                let label = format!("{} {}", active + 1, self.dial.labels[active]);
                if columns(&odds) + 6 <= width {
                    format!("{}{}", clip(&label, width - columns(&odds)), odds)
                } else {
                    self.dial.labels[active].clone()
                }
            });
            lines.push(palette.aperture(&center(&value, width), settled, elapsed.is_some()));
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
    fn compact_wheel_shows_the_landed_sector_and_exact_weight() {
        let view = View::new(
            Dial {
                title: "MODEL",
                key: None,
                held: false,
                labels: vec!["Alpha".into(), "Beta".into()],
                weights: vec![3, 1],
                selected: 1,
            },
            0.0,
        );
        let render = |time| view.frame((26, 6), Some(time), Palette::plain(), true);
        let landed = render(view.stop());
        let (before, after) = landed.lines[1].split_once(glyphs().pointer).unwrap();
        assert!(before.ends_with(glyphs().lit) && after.starts_with(glyphs().lit));
        assert!(landed.lines[2].contains("2 Beta") && landed.lines[2].contains("1/4"));
        assert_ne!(render(0.0).lines[1], landed.lines[1]);
    }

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

    #[test]
    fn large_catalogs_keep_the_landed_sector_in_the_legend() {
        let view = View::new(
            Dial {
                title: "MODEL",
                key: None,
                held: false,
                labels: (1..=256).map(|index| format!("m{index}")).collect(),
                weights: vec![1; 256],
                selected: 247,
            },
            0.0,
        );
        for subcells in [false, true] {
            let palette = Palette {
                subcells,
                ..Palette::plain()
            };
            for size in [(58, 16), (27, 7)] {
                let frame = view.frame(size, Some(view.stop()), palette, true);
                let text = frame.lines.join("\n");
                assert!(
                    text.contains("248 m248") && text.contains("1/256"),
                    "{text}"
                );
            }
        }
    }
}
