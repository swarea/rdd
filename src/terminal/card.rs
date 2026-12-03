//! A deal moves the recorded top card away from the remaining deck.
//! The screen stack encodes depth and the caption gives the exact count.

use super::view::{Frame, Palette, center, clean_label, columns, glyphs, place};

pub struct Card {
    /// Cards that were still in the deck for this draw.
    pub labels: Vec<String>,
    pub selected: usize,
    /// Cards in the full deck.
    pub total: usize,
    /// The other selections of the same decision, settled before the card.
    pub context: Option<String>,
}

const PAUSE: f64 = 0.12;
const DEAL: f64 = 0.48;
const TURN: f64 = 0.38;
const HEIGHT: usize = 5;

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
            .unwrap_or(0);
        Self { card, inner, delay }
    }

    pub fn delay(&self) -> f64 {
        self.delay
    }

    pub fn stop(&self) -> f64 {
        self.delay + PAUSE + DEAL + TURN
    }

    pub fn selected_label(&self) -> &str {
        &self.card.labels[self.card.selected]
    }

    fn remaining(&self, dealt: bool) -> String {
        let total = self.card.total;
        let left = self.card.labels.len() - usize::from(dealt);
        match (left, dealt) {
            (0, _) => format!("Deck empty{}refills next draw", glyphs().separator),
            (1, false) => format!("Last card of {total}"),
            (_, false) if left == total => {
                format!("Full deck{}{total} cards", glyphs().separator)
            }
            (_, _) => format!("{left} of {total} left"),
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
        let slide = ((time - PAUSE) / DEAL).clamp(0.0, 1.0);
        let turn = ((time - PAUSE - DEAL) / TURN).clamp(0.0, 1.0);
        let face_up = turn > 0.5 || settled;
        let remaining = self.remaining(slide >= 1.0);
        let hint = if observing || settled {
            ""
        } else if elapsed.is_some() {
            palette.hint("Enter skip  Esc cancel")
        } else {
            palette.hint("Enter deal  Esc cancel")
        };
        let rows = usize::from(size.1);
        if available < 22 || rows < 8 {
            let width = available.min(40);
            let face = if face_up {
                self.selected_label()
            } else {
                "Face down"
            };
            let mut lines = Vec::new();
            if rows >= 5 && width >= 11 {
                let face_width = (self.inner + 6).clamp(11, 24).min(width);
                let label = face_up.then_some(face);
                let padding = width - face_width;
                for row in [0, 2, 4] {
                    lines.push(format!(
                        "{}{}{}",
                        " ".repeat(padding / 2),
                        styled_row(row, face_width, label, settled, palette),
                        " ".repeat(padding - padding / 2)
                    ));
                }
            } else {
                lines.push(palette.aperture(&center(face, width), settled, face_up));
            }
            if rows > lines.len() {
                let status =
                    if slide >= 1.0 && self.card.labels.len() == 1 && width < columns(&remaining) {
                        "Empty; refill next"
                    } else {
                        &remaining
                    };
                lines.push(palette.dim(&center(status, width)));
            }
            if rows > lines.len()
                && let Some(context) = &self.card.context
            {
                lines.insert(0, palette.dim(&center(context, width)));
            }
            if rows > lines.len() && !hint.is_empty() {
                lines.push(palette.dim(&center(hint, width)));
            }
            return place(size, width, lines);
        }

        let inner = (self.inner + 4).clamp(12, 22);
        // The deck and dealt card can stand apart on a wide table. A narrow
        // one deals down and across, leaving the stack's corner in view.
        let apart = available >= 2 * (inner + 2) + 7;
        let inner = if apart {
            inner
        } else {
            inner.min(available - 12)
        };
        let card_width = inner + 2;
        let layers = (self.card.labels.len() - 1)
            .min(3)
            .min(rows - HEIGHT - usize::from(!apart));
        let deck_top = layers.saturating_sub(1);
        let deck_left = 2 * deck_top;
        let (destination_x, destination_y) = if apart {
            (card_width + 2 * deck_top + 5, deck_top)
        } else {
            ((deck_left + 9).min(available - card_width), deck_top + 1)
        };
        let width = destination_x + card_width;
        let ease = slide * slide * (3.0 - 2.0 * slide);
        let x = deck_left + ((destination_x - deck_left) as f64 * ease).round() as usize;
        let y = deck_top + ((destination_y - deck_top) as f64 * ease).round() as usize;
        // Turn about the center of the card, moving through a single edge.
        let face_width = (card_width as f64 * (std::f64::consts::PI * turn).cos().abs())
            .round()
            .max(1.0) as usize;
        let x = x + (card_width - face_width) / 2;

        let mut table = vec![vec![' '; width]; destination_y + HEIGHT];
        for layer in 0..layers {
            for row in 0..HEIGHT {
                let line = card_row(row, card_width, None);
                for (cell, mark) in table[layer + row][2 * layer..].iter_mut().zip(line.chars()) {
                    *cell = mark;
                }
            }
        }
        let mut lines = Vec::new();
        let has_context = rows >= table.len() + 2 && self.card.context.is_some();
        if has_context {
            lines.push(palette.dim(&center(self.card.context.as_deref().unwrap(), width)));
        }
        for (row, cells) in table.iter().enumerate() {
            let under = |cells: &[char]| palette.dim(cells.iter().collect::<String>().trim_end());
            let Some(card_y) = row.checked_sub(y).filter(|&row| row < HEIGHT) else {
                lines.push(under(cells));
                continue;
            };
            let left: String = cells[..x].iter().collect();
            let right = &cells[x + face_width..];
            let label = face_up.then_some(self.selected_label());
            let card = styled_row(card_y, face_width, label, settled, palette);
            lines.push(format!("{}{card}{}", palette.dim(&left), under(right)));
        }
        if lines.len() < rows {
            lines.push(palette.dim(&center(&remaining, width)));
        }
        if lines.len() < rows && !hint.is_empty() {
            lines.push(palette.dim(&center(hint, width)));
        }
        place(size, width, lines)
    }
}

/// A card row in bold. Once the card settles, only its printed face takes
/// the result style, so the outline stays one continuous color.
fn styled_row(
    row: usize,
    width: usize,
    label: Option<&str>,
    settled: bool,
    palette: Palette,
) -> String {
    let card = card_row(row, width, label);
    let side = glyphs().side;
    match card
        .strip_prefix(side)
        .and_then(|rest| rest.strip_suffix(side))
    {
        Some(face) if settled && row == 2 => format!(
            "{}{}{}",
            palette.bold(side),
            palette.result(face),
            palette.bold(side)
        ),
        _ => palette.bold(&card),
    }
}

/// Each structural glyph in the chosen alphabet occupies one cell. Card
/// faces use display-cell clipping and padding for the printed label.
fn card_row(row: usize, width: usize, label: Option<&str>) -> String {
    let g = glyphs();
    if width == 1 {
        return g.side.to_owned();
    }
    let inside = width - 2;
    match row {
        0 => format!("{}{}{}", g.corners[0], g.rule.repeat(inside), g.corners[1]),
        4 => format!("{}{}{}", g.corners[2], g.rule.repeat(inside), g.corners[3]),
        _ => {
            let content = match (label, row) {
                (Some(label), 2) => center(label, inside),
                (Some(_), _) => " ".repeat(inside),
                (None, 2) => center(&format!("{}{}{}", g.hatch, g.hub, g.hatch), inside),
                (None, _) if inside >= 6 => {
                    center(&g.rule.repeat(inside.saturating_sub(6)), inside)
                }
                _ => " ".repeat(inside),
            };
            format!("{}{content}{}", g.side, g.side)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::{Color, visible};
    use super::*;

    fn deck(labels: &[&str]) -> View {
        View::new(
            Card {
                labels: labels.iter().map(|&label| label.to_owned()).collect(),
                selected: labels.len() - 1,
                total: 6,
                context: Some("Merlin · Low".into()),
            },
            0.0,
        )
    }

    #[test]
    fn card_turn_and_deck_occlusion_fit_at_each_size() {
        let view = deck(&["Direct", "Explore", "確認・e\u{301} Plan"]);
        for size in [(80, 20), (30, 10), (22, 7), (18, 3), (1, 1)] {
            for tick in 0..=40 {
                let frame = view.frame(size, Some(tick as f64 / 40.0), Palette::plain(), true);
                assert!(usize::from(frame.top) + frame.lines.len() <= usize::from(size.1));
                for line in &frame.lines {
                    assert!(
                        usize::from(frame.left) + visible(line) < usize::from(size.0),
                        "{size:?} {line}"
                    );
                }
            }
        }

        let wide = view.frame((70, 20), Some(view.stop()), Palette::plain(), true);
        let text = wide.lines.join("\n");
        assert!(text.contains("確認・e\u{301} Plan") && text.contains("2 of 6 left"));
        assert!(text.contains("◉"));
        assert!(wide.lines.iter().any(|line| line.matches("┌").count() >= 2));
        let last = deck(&["Minimal"]);
        assert_eq!(last.remaining(false), "Last card of 6");
        assert_eq!(last.remaining(true), "Deck empty · refills next draw");
    }

    #[test]
    fn settled_card_keeps_one_outline_color() {
        let palette = Palette {
            subcells: true,
            accent: Some(Color::Theme(36)),
            motion: None,
            held: None,
            warning: None,
            attributes: true,
            hints: true,
            headings: None,
        };
        let side = palette.bold(glyphs().side);
        let face = styled_row(2, 14, Some("Careful"), true, palette);
        assert!(face.starts_with(&side) && face.ends_with(&side), "{face:?}");
        assert!(face.contains(&palette.result(&center("Careful", 12))));
        let edge = styled_row(0, 14, Some("Careful"), true, palette);
        assert_eq!(edge, palette.bold(&card_row(0, 14, Some("Careful"))));
    }
}
