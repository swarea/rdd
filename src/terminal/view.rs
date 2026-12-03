use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{Layout, scene::Strip};
use crate::motion::Motion;

const CELL_PITCH: i32 = 2;

pub struct Reel {
    pub key: u8,
    pub title: &'static str,
    pub held: bool,
    selected: usize,
    labels: Vec<String>,
    label_width: usize,
    opens_after: Option<f64>,
    pub motion: Motion,
}

impl Reel {
    pub fn new(strip: Strip, index: usize, opens_after: Option<f64>) -> Self {
        let labels: Vec<_> = strip
            .labels
            .iter()
            .map(|label| clean_label(label))
            .collect();
        let label_width = labels.iter().map(|label| columns(label)).max().unwrap_or(0);
        let motion = if strip.held {
            Motion::fixed(strip.selected)
        } else {
            Motion::new(labels.len(), strip.selected, index, opens_after)
        };
        Self {
            key: strip.key,
            title: strip.title,
            held: strip.held,
            selected: strip.selected,
            labels,
            label_width,
            opens_after,
            motion,
        }
    }

    pub fn selected_label(&self) -> &str {
        &self.labels[self.selected]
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
                .filter(|&time| reel.held || time >= reel.opens_after.unwrap_or(0.0))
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

/// The characters instruments are drawn with.
pub struct Glyphs {
    pub rule: &'static str,
    pub side: &'static str,
    /// Top left, top right, bottom left, bottom right.
    pub corners: [&'static str; 4],
    pub heavy_rule: &'static str,
    pub heavy_side: &'static str,
    pub heavy_corners: [&'static str; 4],
    pub ellipsis: &'static str,
    pub separator: &'static str,
    pub pointer: &'static str,
    pub hub: char,
    pub track: char,
    pub lit: char,
    pub marker: char,
    pub focus: &'static str,
    pub child: &'static str,
    pub at_most: &'static str,
    pub hatch: char,
    pub history_keys: &'static str,
    pub peg: char,
    pub ball: char,
    /// A capsule taken from its pool, or a place on a walk's track.
    pub hollow: char,
    /// A walk's coin: one level down, one level up.
    pub steps: [&'static str; 2],
    /// Bar fills from one eighth to a full cell.
    pub bars: [&'static str; 8],
}

pub static UNICODE: Glyphs = Glyphs {
    rule: "─",
    side: "│",
    corners: ["┌", "┐", "└", "┘"],
    heavy_rule: "━",
    heavy_side: "┃",
    heavy_corners: ["┏", "┓", "┗", "┛"],
    ellipsis: "…",
    separator: " · ",
    pointer: "▼",
    hub: '◉',
    track: '·',
    lit: '▪',
    marker: '›',
    focus: "▸ ",
    child: "↳",
    at_most: "≤",
    hatch: '╱',
    history_keys: "↑↓",
    peg: '·',
    ball: '●',
    hollow: '○',
    steps: ["◀", "▶"],
    bars: ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"],
};

/// For terminals and fonts without box drawing or symbols.
pub static ASCII: Glyphs = Glyphs {
    rule: "-",
    side: "|",
    corners: ["+", "+", "+", "+"],
    heavy_rule: "=",
    heavy_side: "#",
    heavy_corners: ["#", "#", "#", "#"],
    ellipsis: "~",
    separator: " | ",
    pointer: "v",
    hub: '@',
    track: '.',
    lit: '#',
    marker: '>',
    focus: "> ",
    child: "^",
    at_most: "<=",
    hatch: '/',
    history_keys: "Up/Down",
    peg: '.',
    ball: 'o',
    hollow: '.',
    steps: ["<", ">"],
    bars: [".", ".", ".", ":", ":", ":", "#", "#"],
};

thread_local! {
    // Presentation is rendered on the thread that loaded the preferences.
    static STYLE: std::cell::Cell<(&'static Glyphs, bool)> =
        const { std::cell::Cell::new((&UNICODE, false)) };
}

pub fn glyphs() -> &'static Glyphs {
    STYLE.get().0
}

pub fn use_style(ascii: bool, ambiguous_wide: bool) {
    // The instruments use single-cell structural glyphs. On terminals that
    // widen ambiguous characters, use ASCII rails and markers while measuring
    // arbitrary labels with the terminal's wide policy.
    let glyphs = if ascii || ambiguous_wide {
        &ASCII
    } else {
        &UNICODE
    };
    STYLE.set((glyphs, ambiguous_wide));
}

pub fn columns(text: &str) -> usize {
    if STYLE.get().1 {
        text.width_cjk()
    } else {
        text.width()
    }
}

/// An accent as an SGR foreground parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// One of the terminal's eight theme colors, 30 to 37.
    Theme(u8),
    /// An entry of the 256-color table.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Color {
    fn sgr(self) -> String {
        match self {
            Self::Theme(code) => code.to_string(),
            Self::Indexed(index) => format!("38;5;{index}"),
            Self::Rgb(r, g, b) => format!("38;2;{r};{g};{b}"),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// Use subcell graphics where the instrument and glyph policy allow.
    pub subcells: bool,
    /// Accent for a settled result. NO_COLOR clears every color.
    pub accent: Option<Color>,
    /// The aperture of an instrument in motion.
    pub motion: Option<Color>,
    /// Settings kept from an earlier draw.
    pub held: Option<Color>,
    /// Overridden, unmanaged, or mismatched settings.
    pub warning: Option<Color>,
    /// Bold, dim, and reverse video, which mark state and stay without color.
    pub attributes: bool,
    /// Show key legends.
    pub hints: bool,
    /// When to show a heading above an instrument: `None` when there is
    /// room to spare, or always or never.
    pub headings: Option<bool>,
}

impl Palette {
    pub fn subcells(self) -> bool {
        self.subcells && std::ptr::eq(glyphs(), &UNICODE)
    }

    pub fn moving(self, text: &str) -> String {
        match self.motion {
            Some(color) => self.style(&format!("1;{}", color.sgr()), text),
            None => self.bold(text),
        }
    }

    pub fn dim(self, text: &str) -> String {
        self.style("2", text)
    }

    pub fn bold(self, text: &str) -> String {
        self.style("1", text)
    }

    pub fn result(self, text: &str) -> String {
        self.highlight(text, false)
    }

    pub fn aperture(self, text: &str, locked: bool, open: bool) -> String {
        match (locked, open, self.motion) {
            (true, _, _) => self.highlight(text, true),
            (false, true, Some(color)) => self.style(&format!("{};7", color.sgr()), text),
            (false, true, None) => self.style("7", text),
            (false, false, _) => self.style("2", text),
        }
    }

    /// Settings kept from an earlier draw.
    pub fn held(self, text: &str) -> String {
        match self.held {
            Some(color) => self.style(&color.sgr(), text),
            None => self.dim(text),
        }
    }

    /// Something that did not go as drawn.
    pub fn warning(self, text: &str) -> String {
        match self.warning {
            Some(color) => self.style(&format!("1;{}", color.sgr()), text),
            None => self.bold(text),
        }
    }

    fn highlight(self, text: &str, reverse: bool) -> String {
        match (self.accent, reverse) {
            (Some(color), true) => self.style(&format!("1;{};7", color.sgr()), text),
            (Some(color), false) => self.style(&format!("1;{}", color.sgr()), text),
            (None, true) => self.style("1;7", text),
            (None, false) => self.bold(text),
        }
    }

    /// A palette with no escape sequences at all.
    #[cfg(test)]
    pub fn plain() -> Self {
        Self {
            subcells: true,
            accent: None,
            motion: None,
            held: None,
            warning: None,
            attributes: false,
            hints: true,
            headings: None,
        }
    }

    /// Whether a heading fits: always or never by preference, otherwise
    /// when `rows` leave `spare` rows besides what the instrument needs.
    pub fn heading(self, rows: usize, needed: usize) -> bool {
        self.headings.unwrap_or(rows >= needed + 4)
    }

    /// A key legend, or nothing when legends are off.
    pub fn hint(self, text: &'static str) -> &'static str {
        if self.hints { text } else { "" }
    }

    fn style(self, code: &str, text: &str) -> String {
        if !self.attributes || text.is_empty() {
            return text.to_owned();
        }
        format!("\x1b[{code}m{text}\x1b[0m")
    }
}

pub fn frame(
    (columns, rows): (u16, u16),
    reels: &[Reel],
    elapsed: Option<f64>,
    catalog: &str,
    layout: Layout,
    palette: Palette,
    observing: bool,
) -> Frame {
    let views = reels
        .iter()
        .map(|reel| ReelView::at(reel, elapsed))
        .collect::<Vec<_>>();
    let available = usize::from(columns.saturating_sub(1));
    let min_width = (12 * views.len() + 2 * views.len().saturating_sub(1)).max(18);
    let focused;
    let views = if layout == Layout::Focused && !views.is_empty() {
        focused = [*views
            .iter()
            .find(|view| !view.locked)
            .unwrap_or(views.last().unwrap())];
        &focused[..]
    } else {
        &views[..]
    };
    let min_width = if layout == Layout::Focused {
        18
    } else {
        min_width
    };
    let (width, lines) =
        if !views.is_empty() && layout != Layout::Stacked && available >= min_width && rows >= 8 {
            wide(
                available,
                rows >= 12,
                views,
                (elapsed.is_some(), observing),
                catalog,
                palette,
            )
        } else {
            let width = available.min(43);
            (
                width,
                compact(
                    width,
                    rows,
                    views,
                    (elapsed.is_some(), observing),
                    catalog,
                    palette,
                ),
            )
        };
    place((columns, rows), width, lines)
}

pub fn place((columns, rows): (u16, u16), width: usize, mut lines: Vec<String>) -> Frame {
    lines.truncate(usize::from(rows));
    Frame {
        left: ((columns.saturating_sub(1) as usize).saturating_sub(width) / 2) as u16,
        top: rows.saturating_sub(lines.len() as u16) / 2,
        lines,
    }
}

fn wide(
    available: usize,
    tall: bool,
    views: &[ReelView<'_>],
    (started, observing): (bool, bool),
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
        .map(|view| palette.dim(&center(view.reel.title, cell)))
        .collect::<Vec<_>>()
        .join(&gutter);
    let rail = vec![palette.dim(&glyphs().rule.repeat(cell)); views.len()].join(&gutter);
    let mut lines = Vec::new();
    // A tall pane has rows to spare for the heading.
    if !observing && palette.headings.unwrap_or(tall) {
        lines.push(palette.dim(&clip(catalog, width)));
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
    if !observing {
        lines.push(palette.dim(&controls(views, started, observing, width)));
    }
    (width, lines)
}

fn compact(
    width: usize,
    rows: u16,
    views: &[ReelView<'_>],
    (started, observing): (bool, bool),
    catalog: &str,
    palette: Palette,
) -> Vec<String> {
    let hint = palette.dim(&controls(views, started, observing, width));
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
        return if rows < 2 || hint.is_empty() {
            vec![if started { clip(&current, width) } else { hint }]
        } else {
            vec![clip(&current, width), hint]
        };
    }

    let mut lines = Vec::new();
    if !observing
        && usize::from(rows) >= views.len() + 2
        && palette.heading(usize::from(rows), views.len() + 2)
    {
        lines.push(palette.dim(&clip(catalog, width)));
    }
    for view in views {
        let aperture = format!("[{}]", center(view.nearest(), width - 11));
        lines.push(format!(
            "{:8} {}",
            view.reel.title,
            palette.aperture(&aperture, view.locked, view.position.is_some())
        ));
    }
    if !hint.is_empty() {
        lines.push(hint);
    }
    lines
}

fn controls(views: &[ReelView<'_>], started: bool, observing: bool, width: usize) -> String {
    let complete = views.iter().all(|view| view.locked);
    let (wide, compact, short) = if observing {
        ("", "", "")
    } else if !started {
        (
            "Enter / Space  Spin     Esc  Cancel",
            "Enter Spin  Esc Cancel",
            "Enter Spin",
        )
    } else if complete {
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

pub(super) fn visible(text: &str) -> usize {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    columns(&plain)
}

pub fn clean_label(label: &str) -> String {
    label
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

/// Center lines that may carry styles in `width` columns, by their visible
/// width, and return the narrowest width that holds them all.
pub fn center_lines(lines: &mut [String], width: usize) -> usize {
    let width = lines
        .iter()
        .map(|line| visible(line))
        .max()
        .unwrap_or(0)
        .min(width);
    for line in lines.iter_mut() {
        let padding = width.saturating_sub(visible(line));
        *line = format!(
            "{}{line}{}",
            " ".repeat(padding / 2),
            " ".repeat(padding - padding / 2)
        );
    }
    width
}

pub fn center(text: &str, width: usize) -> String {
    let text = clip(text, width);
    let padding = width - columns(&text);
    format!(
        "{}{text}{}",
        " ".repeat(padding / 2),
        " ".repeat(padding - padding / 2)
    )
}

pub fn clip(text: &str, width: usize) -> String {
    if columns(text) <= width {
        return text.to_owned();
    }
    let ellipsis = glyphs().ellipsis;
    if width < 2 {
        return ellipsis.repeat(width);
    }
    let mut used = 0;
    let prefix: String = text
        .graphemes(true)
        .take_while(|part| {
            used += columns(part);
            used < width
        })
        .collect();
    format!("{prefix}{ellipsis}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip() -> Strip {
        Strip {
            key: 1,
            title: "MODEL",
            labels: vec![
                "漢字／推論\x1b[2J".into(),
                "e\u{301}👨‍👩‍👧‍👦 a very long model label".into(),
            ],
            selected: 1,
            follows: None,
            held: false,
        }
    }

    #[test]
    fn dependent_candidates_appear_only_after_the_parent_locks() {
        let reel = Reel::new(strip(), 1, Some(0.88));
        assert_eq!(ReelView::at(&reel, Some(0.87)).nearest(), "");
        assert!(!ReelView::at(&reel, Some(0.90)).locked);
        assert_eq!(
            ReelView::at(&reel, Some(1.30)).label(0),
            reel.selected_label()
        );
    }

    #[test]
    fn no_color_keeps_the_attributes_that_mark_state() {
        let mono = Palette {
            subcells: true,
            accent: None,
            motion: None,
            held: None,
            warning: None,
            attributes: true,
            hints: true,
            headings: None,
        };
        assert_eq!(mono.aperture("x", true, true), "\x1b[1;7mx\x1b[0m");
        assert_eq!(mono.dim("x"), "\x1b[2mx\x1b[0m");
        let color = Palette {
            subcells: true,
            accent: Some(Color::Theme(36)),
            motion: None,
            held: None,
            warning: None,
            attributes: true,
            hints: true,
            headings: None,
        };
        assert_eq!(color.aperture("x", true, true), "\x1b[1;36;7mx\x1b[0m");
        assert_eq!(Palette::plain().bold("x"), "x");
    }

    #[test]
    fn dynamic_frames_fit_across_panes_with_long_unicode_labels() {
        let palette = Palette::plain();
        for size in 1..=4 {
            let reels = (0..size)
                .map(|i| Reel::new(strip(), i, None))
                .collect::<Vec<_>>();
            for columns in 1..74 {
                for rows in 1..16 {
                    for (layout, observing) in [
                        (Layout::Auto, false),
                        (Layout::Stacked, false),
                        (Layout::Focused, false),
                        (Layout::Auto, true),
                    ] {
                        let frame = frame(
                            (columns, rows),
                            &reels,
                            Some(1.1),
                            "AGENT STARTUP",
                            layout,
                            palette,
                            observing,
                        );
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
}
