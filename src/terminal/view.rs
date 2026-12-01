use crate::motion::Motion;
use crate::sample::Reel;

const TITLES: [&str; 3] = ["MODEL", "EFFORT", "STRATEGY"];
const CELL_PITCH: i32 = 2;

#[derive(Clone, Copy)]
pub struct ReelView<'a> {
    pub reel: &'a Reel,
    pub position: f64,
    pub locked: bool,
}

impl<'a> ReelView<'a> {
    pub fn at(reel: &'a Reel, motion: &Motion, elapsed: f64) -> Self {
        Self {
            reel,
            position: motion.position(elapsed),
            locked: motion.stopped(elapsed),
        }
    }

    fn label(self, row: i32) -> &'a str {
        let offset = (self.position * f64::from(CELL_PITCH)).round() as i32 + row;
        if offset.rem_euclid(CELL_PITCH) != 0 {
            return "";
        }
        let index = offset
            .div_euclid(CELL_PITCH)
            .rem_euclid(self.reel.labels.len() as i32);
        self.reel.labels[index as usize]
    }

    fn nearest(self) -> &'a str {
        self.reel.labels[self.position.round() as usize % self.reel.labels.len()]
    }
}

#[derive(PartialEq, Eq)]
pub struct Frame {
    pub left: u16,
    pub top: u16,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub color: bool,
}

impl Palette {
    fn dim(self, text: &str) -> String {
        self.style("2", text)
    }

    fn bold(self, text: &str) -> String {
        self.style("1", text)
    }

    fn aperture(self, text: &str, locked: bool) -> String {
        let code = if locked { "1;36;7" } else { "7" };
        self.style(code, text)
    }

    fn style(self, code: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}

pub fn frame(
    (columns, rows): (u16, u16),
    reels: Option<[ReelView<'_>; 3]>,
    palette: Palette,
) -> Frame {
    // Keep one column free so drawing the last cell never wraps.
    let available = usize::from(columns.saturating_sub(1));
    let (width, mut lines) = if available >= 40 && rows >= 8 {
        wide(available, rows >= 12, reels, palette)
    } else {
        let width = available.min(30);
        (width, compact(width, rows, reels, palette))
    };

    lines.truncate(usize::from(rows));
    Frame {
        left: (available.saturating_sub(width) / 2) as u16,
        top: rows.saturating_sub(lines.len() as u16) / 2,
        lines,
    }
}

fn wide(
    available: usize,
    tall: bool,
    reels: Option<[ReelView<'_>; 3]>,
    palette: Palette,
) -> (usize, Vec<String>) {
    let gap = if available >= 48 { 3 } else { 2 };
    let cell = ((available - 2 * gap) / 3).min(16);
    let width = 3 * cell + 2 * gap;
    let join = |bays: [String; 3]| bays.join(&" ".repeat(gap));

    let mast = format!(
        "{}{:>space$}",
        palette.bold("RDD"),
        "DEMO CATALOG",
        space = width - 3
    );
    let headings = join(TITLES.map(|title| palette.dim(&format!("{title:^cell$}"))));
    let rail = join(std::array::from_fn(|_| palette.dim(&"─".repeat(cell))));
    let mut lines = vec![mast];
    if tall {
        lines.push(String::new());
    }
    lines.extend([headings, rail.clone()]);
    let radius = if tall { 2 } else { 1 };
    for row in -radius..=radius {
        lines.push(join(std::array::from_fn(|idx| {
            let value = reels.map_or("", |views| views[idx].label(row));
            if row == 0 {
                let locked = reels.is_some_and(|views| views[idx].locked);
                let inside = cell - 2;
                let selected = format!("[{value:^inside$}]");
                palette.aperture(&selected, locked)
            } else {
                palette.dim(&format!("{value:^cell$}"))
            }
        })));
    }
    lines.push(rail);
    if tall {
        lines.push(String::new());
    }
    lines.push(palette.dim(&controls(reels, width)));
    (width, lines)
}

fn compact(
    width: usize,
    rows: u16,
    reels: Option<[ReelView<'_>; 3]>,
    palette: Palette,
) -> Vec<String> {
    let hint = palette.dim(&controls(reels, width));
    if rows < 4 || width < 13 {
        let current = reels.map_or("RDD".to_owned(), |views| {
            views.map(ReelView::nearest).join(" / ")
        });
        return if rows < 2 {
            vec![hint]
        } else {
            vec![clip(&current, width), hint]
        };
    }

    let mut lines = Vec::new();
    if rows >= 5 {
        lines.push(palette.bold(&clip("RDD / DEMO CATALOG", width)));
    }
    for (idx, title) in TITLES.into_iter().enumerate() {
        let value = reels.map_or("", |views| views[idx].nearest());
        let locked = reels.is_some_and(|views| views[idx].locked);
        let room = width - 11;
        lines.push(format!(
            "{title:8} {}",
            palette.aperture(&format!("[{:^room$}]", clip(value, room)), locked),
        ));
    }
    lines.push(hint);
    lines
}

fn controls(reels: Option<[ReelView<'_>; 3]>, width: usize) -> String {
    let (wide, short) = match reels {
        None => ("Enter / Space  Spin     Esc  Cancel", "Enter Spin"),
        Some(views) if views.iter().all(|view| view.locked) => ("Draw complete", "Complete"),
        Some(_) => ("Enter / Space  Skip     Esc  Cancel", "Enter Skip"),
    };
    if width >= wide.len() {
        wide.to_owned()
    } else {
        clip(short, width)
    }
}

fn clip(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Draw;

    #[test]
    fn strip_moves_between_cells_and_aligns_when_locked() {
        let reels = Draw::sample(42).reels();
        let reel = &reels[0];
        let motion = Motion::new(reel, 0);
        let view = ReelView {
            reel,
            position: 0.5,
            locked: false,
        };
        assert_eq!(view.label(-1), reel.labels[0]);
        assert_eq!(view.label(0), "");
        assert_eq!(view.label(1), reel.labels[1]);

        let view = ReelView::at(reel, &motion, 2.0);
        assert!(view.locked);
        assert_eq!(view.label(0), reel.labels[reel.target]);
    }

    #[test]
    fn plain_frames_fit_in_every_pane_size() {
        let reels = Draw::sample(42).reels();
        let live = std::array::from_fn(|idx| {
            ReelView::at(&reels[idx], &Motion::new(&reels[idx], idx), 2.0)
        });
        for columns in 1..100 {
            for rows in 1..25 {
                let frame = frame((columns, rows), Some(live), Palette { color: false });
                assert!(frame.top as usize + frame.lines.len() <= rows as usize);
                for line in frame.lines {
                    assert!(frame.left as usize + line.chars().count() < columns as usize);
                }
            }
        }
    }
}
