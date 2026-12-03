//! A Galton board. The ball follows its recorded path peg by peg into a
//! bin. Beneath the pegs, the exact distribution over bins stands as a
//! histogram, so the landing can be read against its chance.

use super::raster::{Ink, Marker, Raster};
use super::view::{Frame, Palette, center, center_lines, clip, columns, glyphs, place};

pub struct Fall {
    /// The dimension this board decides and its hold key, for an effort.
    pub title: Option<&'static str>,
    pub key: Option<u8>,
    pub held: bool,
    /// Each bounce, `true` to the right.
    pub path: Vec<bool>,
    /// One label per bin, or none for numbered bins.
    pub labels: Vec<String>,
    /// Paths into each bin, and the number of paths.
    pub counts: Vec<(u128, u128)>,
    /// For a redraw: `Some(Some(bin))` when only that bin was excluded, so the
    /// chance is conditional; `Some(None)` when the chance shown is the base.
    pub condition: Option<Option<usize>>,
    /// The settings this board's outcome joins, shown above it.
    pub context: Option<String>,
}

/// Columns between neighboring pegs of a row.
const SPACING: i32 = 4;
const HISTOGRAM: usize = 4;
/// How long the landed ball stays heavy before the result settles.
const LANDING: f64 = 0.2;

pub struct View {
    fall: Fall,
    delay: f64,
}

impl Fall {
    /// A board deciding an ordered dimension from its recorded path.
    pub fn ordered(
        title: &'static str,
        key: Option<u8>,
        held: bool,
        labels: Vec<String>,
        path: Vec<bool>,
    ) -> Self {
        let board = crate::galton::Board {
            rows: path.len() as u8,
        };
        Self {
            title: Some(title),
            key,
            held,
            counts: (0..board.bins()).map(|bin| board.counts(bin)).collect(),
            labels,
            path,
            condition: None,
            context: None,
        }
    }
}

impl View {
    pub fn new(fall: Fall, delay: f64) -> Self {
        Self { fall, delay }
    }

    fn rows(&self) -> usize {
        self.fall.path.len()
    }

    fn bin(&self) -> usize {
        crate::galton::bin(&self.fall.path)
    }

    fn falling(&self) -> f64 {
        0.3 + 0.16 * self.rows() as f64
    }

    pub fn stop(&self) -> f64 {
        self.delay + self.falling() + LANDING
    }

    pub fn delay(&self) -> f64 {
        self.delay
    }

    pub fn key(&self) -> Option<u8> {
        self.fall.key
    }

    pub fn title(&self) -> &'static str {
        self.fall.title.unwrap_or("BOARD")
    }

    pub fn held(&self) -> bool {
        self.fall.held
    }

    pub fn selected_label(&self) -> String {
        let bin = self.bin();
        self.fall
            .labels
            .get(bin)
            .cloned()
            .unwrap_or_else(|| format!("Bin {bin}"))
    }

    /// Half-row steps the ball has taken: `2r` sits on peg row `r`, `2r + 1`
    /// has just left it, and `2n` has dropped below the last row. The fall
    /// starts slowly and gathers speed.
    fn step(&self, time: f64) -> usize {
        let progress = ((time - self.delay) / self.falling()).clamp(0.0, 1.0);
        let steps = 2 * self.rows();
        ((steps as f64 + 0.999) * (0.45 * progress + 0.55 * progress * progress)) as usize
    }

    /// Horizontal offset from the center at a step.
    fn offset(&self, step: usize) -> i32 {
        let row = (step / 2).min(self.rows());
        let rights = crate::galton::bin(&self.fall.path[..row]) as i32;
        let base = (2 * rights - row as i32) * SPACING / 2;
        if step % 2 == 1 && row < self.rows() {
            base + if self.fall.path[row] { 1 } else { -1 }
        } else {
            base
        }
    }

    fn ball_position(&self, time: f64) -> (f64, f64) {
        let fall = self.falling();
        let t = ((time - self.delay) / fall).clamp(0.0, 1.0);
        let progress = self.rows() as f64 * (0.45 * t + 0.55 * t * t);
        let row = progress.floor() as usize;
        let x = f64::from(self.offset(2 * row));
        if row == self.rows() {
            let land = ((time - self.delay - fall) / LANDING).clamp(0.0, 1.0);
            let rebound = 0.8 * (std::f64::consts::PI * land).sin() * (1.0 - land);
            return (x, 2.0 * progress + 0.75 - rebound);
        }
        // The peg redirects the ball sideways. It accelerates down toward
        // the next peg. Both positions are fixed by the recorded path.
        let u = progress.fract();
        let direction = if self.fall.path[row] { 1.0 } else { -1.0 };
        let dx = f64::from(SPACING) / 2.0 * u * (2.0 - u);
        (
            x + direction * dx,
            2.0 * (row as f64 + u * (0.45 + 0.55 * u)) + 0.75,
        )
    }

    fn subcell_pegs(
        &self,
        width: usize,
        elapsed: Option<f64>,
        settled: bool,
        palette: Palette,
    ) -> Vec<String> {
        let ball = elapsed.map(|time| self.ball_position(time));
        let midpoint = width as f64 / 2.0;
        let radius = 0.81;
        Raster::sample(width, self.rows() + 1, Marker::Braille, |x, y| {
            let x = x - midpoint;
            if ball.is_some_and(|(bx, by)| (x - bx).powi(2) + (y - by).powi(2) < radius * radius) {
                return if settled { Ink::Result } else { Ink::Motion };
            }
            let row = (y / 2.0).floor();
            if row >= self.rows() as f64 {
                return Ink::Empty;
            }
            let spacing = f64::from(SPACING);
            let origin = -row * spacing / 2.0;
            let peg = ((x - origin) / spacing).round().clamp(0.0, row);
            let dx = x - (origin + peg * spacing + 0.25);
            let dy = y - (row * 2.0 + 1.75);
            if dx * dx + dy * dy < 0.23 * 0.23 {
                Ink::Surface
            } else {
                Ink::Empty
            }
        })
        .lines(palette)
    }

    fn outcome(&self, settled: bool) -> String {
        let separator = glyphs().separator;
        if !settled {
            let rows = self.rows();
            let plural = if rows == 1 { "" } else { "s" };
            return format!("{rows} row{plural}{separator}left or right at each peg");
        }
        let (ways, total) = self.fall.counts[self.bin()];
        let label = self.selected_label();
        match self.fall.condition {
            // Paths into the excluded bin no longer count.
            Some(Some(excluded)) => {
                let left = total - self.fall.counts[excluded].0;
                format!(
                    "{label}{separator}{ways} of {left} remaining paths ({:.2}%)",
                    ways as f64 / left as f64 * 100.0
                )
            }
            Some(None) => format!("{label}{separator}{ways} of {total} paths before the redraw"),
            None => format!(
                "{label}{separator}{ways} of {total} paths ({:.2}%)",
                ways as f64 / total as f64 * 100.0
            ),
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
        let time = elapsed.unwrap_or(0.0);
        let settled = elapsed.is_some_and(|time| time >= self.stop());
        let step = if elapsed.is_some() {
            self.step(time)
        } else {
            0
        };
        let hint = if observing || settled {
            ""
        } else if elapsed.is_some() {
            palette.hint("Enter / Space  Skip     Esc  Cancel")
        } else {
            palette.hint("Enter / Space  Drop     Esc  Cancel")
        };
        let rows = self.rows();
        let half = rows as i32 * SPACING / 2;
        let board = (2 * half + 3) as usize;
        let tall = rows + HISTOGRAM + 5;
        if available < board.max(24) || usize::from(size.1) < tall {
            let width = available.min(60);
            let path = self
                .fall
                .path
                .iter()
                .take(step.div_ceil(2))
                .map(|&right| if right { "R" } else { "L" })
                .collect::<Vec<_>>()
                .join(" ");
            let mut lines = Vec::new();
            if let Some(context) = self.fall.context.as_deref().filter(|_| size.1 >= 3) {
                lines.push(palette.dim(&clip(context, width)));
            }
            lines.push(clip(&format!("{} {path}", glyph.ball), width));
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

        let column = |offset: i32| (offset + half + 1) as usize;
        let ball = elapsed.is_some().then(|| (step, column(self.offset(step))));
        let mut lines = Vec::new();
        if let Some(context) = &self.fall.context {
            // Centered on the board, as the result below it is.
            lines.push(palette.dim(&center(context, board.min(available))));
        }
        if palette.subcells() {
            lines.extend(self.subcell_pegs(board, elapsed, settled, palette));
        } else {
            for row in 0..=rows {
                let mut cells = vec![String::from(" "); board];
                if row < rows {
                    for peg in 0..=row as i32 {
                        cells[column((2 * peg - row as i32) * SPACING / 2)] =
                            palette.dim(&glyph.peg.to_string());
                    }
                }
                if let Some((step, at)) = ball
                    && step / 2 == row
                {
                    let mark = glyph.ball.to_string();
                    cells[at] = if settled {
                        palette.result(&mark)
                    } else {
                        palette.bold(&mark)
                    };
                }
                lines.push(cells.concat());
            }
        }
        let peak = self
            .fall
            .counts
            .iter()
            .map(|count| count.0)
            .max()
            .unwrap_or(1);
        for level in (0..HISTOGRAM).rev() {
            let mut cells = vec![String::from(" "); board];
            for (bin, &(ways, _)) in self.fall.counts.iter().enumerate() {
                // A redraw that excluded this bin cannot land in it.
                if self.fall.condition == Some(Some(bin)) {
                    continue;
                }
                // Eighths of the histogram's height this bin reaches.
                let eighths = (ways * (HISTOGRAM as u128) * 8).div_ceil(peak) as usize;
                let fill = eighths.saturating_sub(level * 8).min(8);
                if fill == 0 {
                    continue;
                }
                let bar = glyph.bars[fill - 1].repeat(3);
                let at = column((2 * bin as i32 - rows as i32) * SPACING / 2);
                let styled = if settled && bin == self.bin() {
                    palette.result(&bar)
                } else {
                    palette.dim(&bar)
                };
                cells[at - 1] = styled;
                cells[at] = String::new();
                cells[at + 1] = String::new();
            }
            lines.push(cells.concat());
        }
        let mut numbers = vec![String::from(" "); board];
        for bin in 0..self.fall.counts.len() {
            let at = column((2 * bin as i32 - rows as i32) * SPACING / 2);
            let text = center(&bin.to_string(), 3);
            numbers[at - 1] = if settled && bin == self.bin() {
                palette.bold(&text)
            } else {
                palette.dim(&text)
            };
            numbers[at] = String::new();
            numbers[at + 1] = String::new();
        }
        lines.push(numbers.concat());

        // Named bins are listed beside the board, with their exact chance.
        let legend = available.saturating_sub(board + 4);
        let width = if !self.fall.labels.is_empty() && legend >= 16 {
            let first = lines.len().saturating_sub(self.fall.labels.len()) / 2;
            for (bin, label) in self.fall.labels.iter().enumerate() {
                let (ways, total) = self.fall.counts[bin];
                let marker = if settled && bin == self.bin() {
                    glyph.marker
                } else {
                    ' '
                };
                let text = clip(
                    &if self.fall.condition == Some(Some(bin)) {
                        format!("{marker}{bin} {label}{}excluded", glyph.separator)
                    } else {
                        format!("{marker}{bin} {label}{}{ways}/{total}", glyph.separator)
                    },
                    legend.min(40),
                );
                let text = if settled && bin == self.bin() {
                    palette.result(&text)
                } else {
                    palette.dim(&text)
                };
                lines[first + bin].push_str(&format!("    {text}"));
            }
            available.min(board + 4 + legend.min(40))
        } else {
            board
        };
        let outcome = self.outcome(settled);
        let width = width
            .max(board)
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
    use crate::galton::Board;

    fn view(rows: u8, seed: u64, labels: Vec<String>) -> View {
        let board = Board::new(rows).unwrap();
        View::new(
            Fall {
                title: None,
                key: None,
                held: false,
                path: board.drop(seed),
                labels,
                counts: (0..board.bins()).map(|bin| board.counts(bin)).collect(),
                condition: None,
                context: None,
            },
            0.0,
        )
    }

    #[test]
    fn the_ball_follows_its_path_into_the_recorded_bin() {
        for seed in 0..20 {
            let board = view(6, seed, Vec::new());
            // Each half-row moves the ball one column toward its next peg.
            for step in 1..=12 {
                let delta = board.offset(step) - board.offset(step - 1);
                assert_eq!(delta.abs(), 1, "seed {seed}, step {step}");
                let row = (step - 1) / 2;
                assert_eq!(delta > 0, board.fall.path[row]);
            }
            let bin = board.bin() as i32;
            assert_eq!(board.offset(12), (2 * bin - 6) * SPACING / 2);
            assert_eq!(board.step(board.stop()), 12);
            assert_eq!(board.step(0.0), 0);
            let time_at = |row: f64| {
                let p = row / 6.0;
                board.falling() * ((0.45_f64.powi(2) + 2.2 * p).sqrt() - 0.45) / 1.1
            };
            for row in 0..6 {
                let time = time_at(row as f64 + 0.5);
                let (x, y) = board.ball_position(time);
                let start = f64::from(board.offset(2 * row));
                let end = f64::from(board.offset(2 * row + 2));
                assert!(x > start.min(end) && x < start.max(end));
                assert!(y > 2.0 * row as f64 + 0.75 && y < 2.0 * (row + 1) as f64 + 0.75);
            }
            assert_eq!(
                board.ball_position(board.stop()).0,
                f64::from(board.offset(12))
            );
        }
    }

    #[test]
    fn a_redraw_states_the_chance_it_actually_had() {
        let labels: Vec<String> = ["low", "medium", "high"].map(String::from).into();
        let mut fall = Fall::ordered("EFFORT", None, false, labels, vec![true, true]);
        fall.condition = Some(Some(1));
        let view = View::new(fall, 0.0);
        let settled = view.frame((100, 30), Some(view.stop()), Palette::plain(), true);
        let text = settled.lines.join("\n");
        assert!(
            text.contains("high · 1 of 2 remaining paths (50.00%)"),
            "{text}"
        );
        let mut base = Fall::ordered(
            "EFFORT",
            None,
            false,
            vec!["a".into(), "b".into(), "c".into()],
            vec![true, false],
        );
        base.condition = Some(None);
        let view = View::new(base, 0.0);
        let text = view
            .frame((100, 30), Some(view.stop()), Palette::plain(), true)
            .lines
            .join("\n");
        assert!(
            text.contains("b · 2 of 4 paths before the redraw"),
            "{text}"
        );
        // A board too tall for the pane falls back to its compact line.
        let tall = Fall::ordered(
            "EFFORT",
            None,
            false,
            (0..20).map(|i| format!("e{i}")).collect(),
            vec![true; 19],
        );
        let view = View::new(tall, 0.0);
        let compact = view.frame((80, 24), Some(view.stop()), Palette::plain(), true);
        assert!(compact.lines.len() <= 2 && compact.lines.join("").contains("e19"));
    }

    #[test]
    fn board_frames_fit_and_settle_on_the_bin() {
        let palette = Palette::plain();
        let labels: Vec<String> = ["low", "medium", "high"].map(String::from).into();
        for (rows, labels) in [(12, Vec::new()), (2, labels)] {
            let board = view(rows, 3, labels);
            for size in [(80, 24), (30, 22), (20, 3), (120, 40)] {
                for time in [None, Some(0.2), Some(board.stop())] {
                    let frame = board.frame(size, time, palette, false);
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
            let settled = board
                .frame((100, 30), Some(board.stop()), palette, false)
                .lines
                .join("\n");
            let (ways, total) = board.fall.counts[board.bin()];
            assert!(settled.contains(&format!("{ways} of {total} paths")));
            assert!(settled.contains(&board.selected_label()));
        }
    }
}
