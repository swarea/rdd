use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::motion::Motion;
use crate::sample::{Dimension, Selection};

const CELL_PITCH: i32 = 2;

pub struct Reel {
    pub dimension: Dimension,
    labels: Vec<String>,
    label_width: usize,
    opens_after: Option<f64>,
    pub motion: Motion,
}

impl Reel {
    pub fn new(selection: &Selection<'_>, index: usize, opens_after: Option<f64>) -> Self {
        let labels: Vec<_> = selection
            .labels
            .iter()
            .map(|label| clean_label(label))
            .collect();
        let label_width = labels.iter().map(|label| label.width()).max().unwrap_or(0);
        Self {
            dimension: selection.dimension,
            labels,
            label_width,
            opens_after,
            motion: Motion::new(
                selection.labels.len(),
                selection.selected,
                index,
                opens_after,
            ),
        }
    }
}

#[derive(Clone, Copy)]
struct ReelView<'a> {
    reel: &'a Reel,
    position: Option<f64>,
    locked: bool,
}

impl<'a> ReelView<'a> {
    fn at(reel: &'a Reel, elapsed: Option<f64>) -> Self {
        Self {
            reel,
            position: elapsed
                .filter(|&time| time >= reel.opens_after.unwrap_or(0.0))
                .map(|time| reel.motion.position(time)),
            locked: elapsed.is_some_and(|time| reel.motion.stopped(time)),
        }
    }

    fn label(self, row: i32) -> &'a str {
        let Some(position) = self.position else {
            return "";
        };
        let offset = (position * f64::from(CELL_PITCH)).round() as i32 + row;
        if offset.rem_euclid(CELL_PITCH) != 0 {
            return "";
        }
        let index = offset
            .div_euclid(CELL_PITCH)
            .rem_euclid(self.reel.labels.len() as i32);
        &self.reel.labels[index as usize]
    }

    fn nearest(self) -> &'a str {
        self.position.map_or("", |position| {
            &self.reel.labels[position.round() as usize % self.reel.labels.len()]
        })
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

    fn aperture(self, text: &str, locked: bool, open: bool) -> String {
        let code = if locked {
            "1;36;7"
        } else if open {
            "7"
        } else {
            "2"
        };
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
    reels: &[Reel],
    elapsed: Option<f64>,
    catalog: &str,
    palette: Palette,
) -> Frame {
    let views = reels
        .iter()
        .map(|reel| ReelView::at(reel, elapsed))
        .collect::<Vec<_>>();
    let available = usize::from(columns.saturating_sub(1));
    let min_width = (12 * views.len() + 2 * views.len().saturating_sub(1)).max(18);
    let (width, mut lines) = if available >= min_width && rows >= 8 {
        wide(
            available,
            rows >= 12,
            &views,
            elapsed.is_some(),
            catalog,
            palette,
        )
    } else {
        let width = available.min(43);
        (
            width,
            compact(width, rows, &views, elapsed.is_some(), catalog, palette),
        )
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
    views: &[ReelView<'_>],
    started: bool,
    catalog: &str,
    palette: Palette,
) -> (usize, Vec<String>) {
    let gaps = views.len() - 1;
    let gap = if available >= 16 * views.len() + 3 * gaps {
        3
    } else {
        2
    };
    let min_cell = if views.len() == 1 { 22 } else { 16 };
    let max_cell = views
        .iter()
        .map(|view| view.reel.label_width + 2)
        .max()
        .unwrap_or(min_cell)
        .clamp(min_cell, 25);
    let cell = ((available - gap * gaps) / views.len()).min(max_cell);
    let width = cell * views.len() + gap * gaps;
    let gutter = " ".repeat(gap);
    let headings = views
        .iter()
        .map(|view| palette.dim(&center(view.reel.dimension.title(), cell)))
        .collect::<Vec<_>>()
        .join(&gutter);
    let rail = vec![palette.dim(&"─".repeat(cell)); views.len()].join(&gutter);
    let mast = format!(
        "{}{:>space$}",
        palette.bold("RDD"),
        catalog,
        space = width - 3
    );
    let mut lines = vec![mast];
    if tall {
        lines.push(String::new());
    }
    lines.extend([headings, rail.clone()]);
    let radius = if tall { 2 } else { 1 };
    for row in -radius..=radius {
        let line = views
            .iter()
            .map(|view| {
                let text = view.label(row);
                if row == 0 {
                    let aperture = format!("[{}]", center(text, cell - 2));
                    palette.aperture(&aperture, view.locked, view.position.is_some())
                } else {
                    palette.dim(&center(text, cell))
                }
            })
            .collect::<Vec<_>>()
            .join(&gutter);
        lines.push(line);
    }
    lines.push(rail);
    if tall {
        lines.push(String::new());
    }
    lines.push(palette.dim(&controls(views, started, width)));
    (width, lines)
}

fn compact(
    width: usize,
    rows: u16,
    views: &[ReelView<'_>],
    started: bool,
    catalog: &str,
    palette: Palette,
) -> Vec<String> {
    let hint = palette.dim(&controls(views, started, width));
    if usize::from(rows) < views.len() + 1 || width < 13 {
        let current = if started {
            views
                .iter()
                .map(|view| view.nearest())
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        } else {
            "RDD".to_owned()
        };
        return if rows < 2 {
            vec![hint]
        } else {
            vec![clip(&current, width), hint]
        };
    }

    let mut lines = Vec::new();
    if usize::from(rows) >= views.len() + 2 {
        lines.push(palette.bold(&clip(&format!("RDD / {catalog}"), width)));
    }
    for view in views {
        let aperture = format!("[{}]", center(view.nearest(), width - 11));
        lines.push(format!(
            "{:8} {}",
            view.reel.dimension.title(),
            palette.aperture(&aperture, view.locked, view.position.is_some())
        ));
    }
    lines.push(hint);
    lines
}

fn controls(views: &[ReelView<'_>], started: bool, width: usize) -> String {
    let (wide, compact, short) = if !started {
        (
            "Enter / Space  Spin     Esc  Cancel",
            "Enter Spin  Esc Cancel",
            "Enter Spin",
        )
    } else if views.iter().all(|view| view.locked) {
        ("Draw complete", "Draw complete", "Complete")
    } else {
        (
            "Enter / Space  Skip     Esc  Cancel",
            "Enter Skip  Esc Cancel",
            "Enter Skip",
        )
    };
    let hint = if width >= wide.len() {
        wide
    } else if width >= compact.len() {
        compact
    } else {
        short
    };
    clip(hint, width)
}

fn clean_label(label: &str) -> String {
    label
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

fn center(text: &str, width: usize) -> String {
    let text = clip(text, width);
    let padding = width - text.width();
    format!(
        "{}{text}{}",
        " ".repeat(padding / 2),
        " ".repeat(padding - padding / 2)
    )
}

fn clip(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width < 2 {
        return "…".repeat(width);
    }
    let mut used = 0;
    let prefix: String = text
        .graphemes(true)
        .take_while(|part| {
            used += part.width();
            used < width
        })
        .collect();
    format!("{prefix}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependent_candidates_appear_only_after_the_parent_locks() {
        let selection = Selection {
            dimension: Dimension::Effort,
            labels: vec!["Low", "High"],
            selected: 1,
        };
        let reel = Reel::new(&selection, 1, Some(0.88));
        assert_eq!(ReelView::at(&reel, Some(0.87)).nearest(), "");
        assert!(!ReelView::at(&reel, Some(0.90)).locked);
        assert_eq!(ReelView::at(&reel, Some(1.30)).label(0), "High");
    }

    #[test]
    fn dynamic_frames_fit_across_panes_with_long_unicode_labels() {
        let selections = [
            Dimension::Agent,
            Dimension::Model,
            Dimension::Effort,
            Dimension::Strategy,
        ]
        .map(|dimension| Selection {
            dimension,
            labels: vec!["漢字／推論\x1b[2J", "e\u{301}👨‍👩‍👧‍👦 a very long model label"],
            selected: 1,
        });
        let palette = Palette { color: false };
        for size in 1..=4 {
            let reels = selections[..size]
                .iter()
                .enumerate()
                .map(|(i, selection)| Reel::new(selection, i, None))
                .collect::<Vec<_>>();
            for columns in 1..90 {
                for rows in 1..18 {
                    let frame = frame((columns, rows), &reels, Some(1.1), "AGENT STARTUP", palette);
                    assert!(frame.top as usize + frame.lines.len() <= rows as usize);
                    for line in frame.lines {
                        assert!(
                            frame.left as usize + line.width() < columns as usize,
                            "{line}"
                        );
                        assert!(!line.contains('\x1b'));
                        assert!(!line.contains("RDDAGENT"));
                    }
                }
            }
        }
    }
}
