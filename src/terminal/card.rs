//! A deck instrument: a card leaves the remaining deck and turns face up.
//!
//! The deck expresses sampling without replacement. Its face-down stack
//! shows how many cards remained for this draw, and the settled card
//! reports what is left before the deck is reshuffled.

use super::view::{Frame, Palette, center, clean_label, clip, columns, glyphs, place};

pub struct Card {
    /// Cards that were still in the deck for this draw.
    pub labels: Vec<String>,
    pub selected: usize,
    /// Cards in the full deck.
    pub total: usize,
    /// The other selections of the same decision, settled before the card.
    pub context: Option<String>,
}

const SHUFFLE: f64 = 0.75;
const SLIDE: f64 = 0.3;
const FLIP: f64 = 0.4;
const SLIDE_COLUMNS: usize = 4;

pub struct View {
    card: Card,
    inner: usize,
    delay: f64,
}

impl View {
    pub fn new(mut card: Card, delay: f64) -> Self {
        card.labels = card.labels.iter().map(|label| clean_label(label)).collect();
        let inner = card
            .labels
            .iter()
            .map(|label| columns(label))
            .max()
            .unwrap_or(0)
            .clamp(10, 22)
            + 4;
        Self { card, inner, delay }
    }

    pub fn delay(&self) -> f64 {
        self.delay
    }

    pub fn stop(&self) -> f64 {
        self.delay + SHUFFLE + SLIDE + FLIP
    }

    pub fn selected_label(&self) -> &str {
        &self.card.labels[self.card.selected]
    }

    fn left_after(&self) -> String {
        match self.card.labels.len() - 1 {
            0 => "Last card. The deck reshuffles next".to_owned(),
            1 => format!("1 card left of {}", self.card.total),
            left => format!("{left} cards left of {}", self.card.total),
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
        let time = elapsed.map_or(0.0, |time| (time - self.delay).max(0.0));
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let hint = match (observing, settled, elapsed.is_some()) {
            (true, _, _) => "",
            (false, true, _) => "Draw complete",
            (false, false, true) => "Enter / Space  Skip     Esc  Cancel",
            (false, false, false) => "Enter / Space  Deal     Esc  Cancel",
        };
        let status = if settled {
            self.left_after()
        } else {
            format!(
                "{} of {} cards in the deck",
                self.card.labels.len(),
                self.card.total
            )
        };
        let full = self.inner + 2 + SLIDE_COLUMNS + 3;
        if available < full || size.1 < 8 {
            // Compact: the drawn name appears once the card turns.
            let width = available.min(48);
            let turned = settled || time >= SHUFFLE + SLIDE + FLIP / 2.0;
            let label = if turned {
                format!(" {} ", self.selected_label())
            } else {
                glyphs().card_back.repeat(self.inner)
            };
            let label = clip(&label, width.saturating_sub(5));
            let face = if turned {
                palette.aperture(&label, settled, true)
            } else {
                palette.dim(&label)
            };
            let mut lines = vec![if width < 5 {
                palette.bold(&clip("DECK", width))
            } else {
                format!("{} {face}", palette.bold("DECK"))
            }];
            if size.1 >= 2 {
                lines.push(palette.dim(&clip(&status, width)));
            }
            return place(size, width, lines);
        }

        let width = available.min(full.max(40));
        let mut lines = Vec::new();
        if let Some(text) = &self.card.context {
            lines.push(palette.dim(&clip(text, width)));
        }
        // Phase positions: shuffle, slide the top card out, then turn it.
        let slide = ((time - SHUFFLE) / SLIDE).clamp(0.0, 1.0);
        let turn = ((time - SHUFFLE - SLIDE) / FLIP).clamp(0.0, 1.0);
        let offset = (slide * SLIDE_COLUMNS as f64).round() as usize;
        let face_up = settled || turn >= 0.5;
        let span = if settled {
            self.inner
        } else {
            ((self.inner as f64) * (1.0 - 2.0 * turn).abs())
                .round()
                .max(1.0) as usize
        };
        let indent = (self.inner - span) / 2;
        let depth = self.card.labels.len().saturating_sub(1).min(3);
        let phase = (time * 18.0) as usize;
        let glyph = glyphs();
        let [top_left, top_right, bottom_left, bottom_right] = glyph.corners;
        let back = |row: usize| -> String {
            (0..span)
                .map(|column| {
                    if (column + row + if time < SHUFFLE { phase } else { 0 }).is_multiple_of(2) {
                        glyph.hatch
                    } else {
                        ' '
                    }
                })
                .collect()
        };
        for row in 0..5 {
            let inside = match row {
                0 => format!("{top_left}{}{top_right}", glyph.rule.repeat(span)),
                4 => format!("{bottom_left}{}{bottom_right}", glyph.rule.repeat(span)),
                2 if face_up => {
                    let label = clip(self.selected_label(), span);
                    let text = center(&label, span);
                    let text = if settled { palette.result(&text) } else { text };
                    format!("{}{text}{}", glyph.side, glyph.side)
                }
                _ if face_up => format!("{}{}{}", glyph.side, " ".repeat(span), glyph.side),
                _ => format!("{}{}{}", glyph.side, palette.dim(&back(row)), glyph.side),
            };
            // Before the deal, the rest of the deck sits behind the top card.
            // Once the card slides out, the remaining stack stays at its origin.
            let edge = |count: usize| match row {
                0 => top_left.repeat(count),
                4 => bottom_left.repeat(count),
                _ => glyph.side.repeat(count),
            };
            let line = if offset == 0 {
                let behind = match row {
                    0 => top_right.repeat(depth),
                    4 => bottom_right.repeat(depth),
                    _ => glyph.side.repeat(depth),
                };
                format!("{}{inside}{behind}", " ".repeat(indent))
            } else {
                let rest = palette.dim(&edge(depth));
                format!("{rest}{}{inside}", " ".repeat(offset + indent))
            };
            lines.push(line);
        }
        lines.push(String::new());
        lines.push(palette.dim(&clip(&status, width)));
        if !hint.is_empty() {
            lines.push(palette.dim(&clip(hint, width)));
        }
        place(size, width, lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(labels: &[&str], selected: usize) -> View {
        View::new(
            Card {
                labels: labels.iter().map(|label| label.to_string()).collect(),
                selected,
                total: 6,
                context: Some("gamma · low".into()),
            },
            0.5,
        )
    }

    #[test]
    fn deck_frames_fit_and_settle_face_up_on_the_drawn_card() {
        let palette = Palette::plain();
        for labels in [
            &["Minimal"][..],
            &["Direct", "Explore", "A much longer custom card"][..],
        ] {
            let view = view(labels, labels.len() - 1);
            for columns in 1..80 {
                for rows in 1..20 {
                    for time in [None, Some(0.6), Some(1.4), Some(1.7), Some(9.0)] {
                        let frame = view.frame((columns, rows), time, palette, true);
                        assert!(frame.top as usize + frame.lines.len() <= rows as usize);
                        for line in &frame.lines {
                            assert!(
                                frame.left as usize + super::super::view::visible(line)
                                    < columns as usize,
                                "{line}"
                            );
                        }
                    }
                }
            }
            let settled = view.frame((80, 20), Some(9.0), palette, true);
            let text = settled.lines.join("\n");
            assert!(text.contains(labels[labels.len() - 1]));
            assert!(text.contains(&view.left_after()));
        }
        assert!(view(&["Minimal"], 0).left_after().contains("reshuffles"));
        assert_eq!(view(&["A", "B", "C"], 0).left_after(), "2 cards left of 6");
    }
}
