use super::Layout;
use super::capsules::{self, Pool};
use super::card::{self, Card};
use super::dial::{Dial, View};
use super::dice::{self, Roll};
use super::galton::{self, Fall};
use super::view::{Frame, Palette, Reel, clean_label, clip, place, visible};
use super::walk::{self, Step};

/// How long settled dice stay visible before the instrument they enable.
const DICE_HOLD: f64 = 0.8;
/// How long a landed ball stays in view before a following instrument.
const BOARD_HOLD: f64 = 0.6;
/// How long a settled leading instrument stays before what depends on it.
const LEAD_HOLD: f64 = 0.6;

/// An instrument that decides a dimension the others depend on, such as
/// the model before its effort: it moves first, alone.
pub enum Lead {
    /// A finite pool, whose capsules deplete.
    Pool(Pool),
    /// An independent weighted draw, with sectors in proportion.
    Dial(Dial),
}

enum LeadView {
    Pool(capsules::View),
    Dial(View),
}

impl LeadView {
    fn stop(&self) -> f64 {
        match self {
            Self::Pool(pool) => pool.stop(),
            Self::Dial(dial) => dial.stop(),
        }
    }

    fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        palette: Palette,
        observing: bool,
    ) -> Frame {
        match self {
            Self::Pool(pool) => pool.frame(size, elapsed, palette, observing),
            Self::Dial(dial) => dial.frame(size, elapsed, palette, observing),
        }
    }

    fn choice(&self) -> String {
        match self {
            Self::Pool(pool) => format_choice(None, "MODEL", &pool.selected_label(), false),
            Self::Dial(dial) => {
                format_choice(dial.key(), dial.title(), dial.selected_label(), dial.held())
            }
        }
    }
}

/// An instrument that decides an ordered dimension after the reels, from a
/// recorded path: a Galton board or a walk step.
enum Board {
    Galton(galton::View),
    Walk(walk::View),
}

impl Board {
    fn stop(&self) -> f64 {
        match self {
            Self::Galton(board) => board.stop(),
            Self::Walk(walk) => walk.stop(),
        }
    }

    fn delay(&self) -> f64 {
        match self {
            Self::Galton(board) => board.delay(),
            Self::Walk(walk) => walk.delay(),
        }
    }

    fn key(&self) -> Option<u8> {
        match self {
            Self::Galton(board) => board.key(),
            Self::Walk(walk) => walk.key(),
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Galton(board) => board.title(),
            Self::Walk(walk) => walk.title(),
        }
    }

    fn held(&self) -> bool {
        match self {
            Self::Galton(board) => board.held(),
            Self::Walk(walk) => walk.held(),
        }
    }

    fn selected_label(&self) -> String {
        match self {
            Self::Galton(board) => board.selected_label(),
            Self::Walk(walk) => walk.selected_label(),
        }
    }

    fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        palette: Palette,
        observing: bool,
    ) -> Frame {
        match self {
            Self::Galton(board) => board.frame(size, elapsed, palette, observing),
            Self::Walk(walk) => walk.frame(size, elapsed, palette, observing),
        }
    }
}

pub struct Strip {
    pub key: u8,
    pub title: &'static str,
    pub labels: Vec<String>,
    pub selected: usize,
    pub follows: Option<usize>,
    pub held: bool,
}

#[derive(Default)]
pub struct Exhibit {
    pub strips: Vec<Strip>,
    pub dial: Option<Dial>,
    pub card: Option<Card>,
    /// Dice settle first; a wheel or card that depends on them follows.
    pub dice: Option<Roll>,
    /// A Galton board, presented on its own.
    pub board: Option<Fall>,
    /// A walk step, presented in a board's place.
    pub walk: Option<Step>,
    /// A capsule pool, in place of a card for a pooled strategy.
    pub pool: Option<Pool>,
    /// An instrument that settles before everything else starts.
    pub lead: Option<Lead>,
    /// A renewal gate: whether a held draw is kept or redrawn. It settles
    /// before the lead, and alone when the draw was kept.
    pub gate: Option<Roll>,
}

pub struct Scene {
    gate: Option<dice::View>,
    /// When the settled gate gives way to the rest.
    gate_end: f64,
    lead: Option<LeadView>,
    /// When the settled lead gives way to the rest.
    lead_end: f64,
    reels: Vec<Reel>,
    dial: Option<View>,
    card: Option<card::View>,
    pool: Option<capsules::View>,
    dice: Option<dice::View>,
    board: Option<Board>,
    strategy_reel: Option<Reel>,
    observing: bool,
}

impl Scene {
    pub fn new(mut exhibit: Exhibit) -> Self {
        let lead = exhibit.lead.map(|lead| match lead {
            Lead::Pool(pool) => LeadView::Pool(capsules::View::new(pool, 0.0)),
            Lead::Dial(dial) => LeadView::Dial(View::new(dial, 0.0)),
        });
        // Everything else depends on the lead, so it starts once the lead
        // has settled and been seen, on its own clock from then.
        let lead_end = lead.as_ref().map_or(0.0, |lead| lead.stop() + LEAD_HOLD);
        // Give a strategy reel its own stage after the board so it stays
        // visible through its full motion even in a narrow pane.
        let strategy = if (exhibit.board.is_some() || exhibit.walk.is_some())
            && exhibit
                .strips
                .last()
                .is_some_and(|strip| strip.title == "STRATEGY")
        {
            exhibit.strips.pop()
        } else {
            None
        };
        let mut reels: Vec<Reel> = Vec::with_capacity(exhibit.strips.len());
        for (index, strip) in exhibit.strips.into_iter().enumerate() {
            let opens_after = strip.follows.map(|prior| reels[prior].motion.stop());
            reels.push(Reel::new(strip, index, opens_after));
        }
        let dice = exhibit.dice.map(|roll| dice::View::new(roll, 0.0));
        let delay = reels
            .iter()
            .map(|reel| reel.motion.stop())
            // The next instrument starts when the settled dice give way to it,
            // so it never turns unseen.
            .chain(dice.as_ref().map(|dice| dice.stop() + DICE_HOLD))
            .fold(0.0, f64::max);
        // A board decides a dimension that depends on the reels, so its ball
        // drops once they settle, and what follows waits for its landing.
        let board = exhibit
            .board
            .map(|fall| Board::Galton(galton::View::new(fall, delay)))
            .or_else(|| {
                exhibit
                    .walk
                    .map(|step| Board::Walk(walk::View::new(step, delay)))
            });
        let delay = board
            .as_ref()
            .map_or(delay, |board| board.stop() + BOARD_HOLD);
        let dial = exhibit.dial.map(|dial| View::new(dial, delay));
        let card = exhibit.card.map(|card| card::View::new(card, delay));
        let pool = exhibit.pool.map(|pool| capsules::View::new(pool, delay));
        let strategy_reel = strategy.map(|strip| Reel::new(strip, 0, None));
        let gate = exhibit.gate.map(|roll| dice::View::new(roll, 0.0));
        let gate_end = gate.as_ref().map_or(0.0, |gate| gate.stop() + DICE_HOLD);
        Self {
            gate,
            gate_end,
            lead,
            lead_end,
            reels,
            dial,
            card,
            pool,
            dice,
            board,
            strategy_reel,
            observing: false,
        }
    }

    /// Present an outcome that was already committed elsewhere.
    pub fn observed(exhibit: Exhibit) -> Self {
        Self {
            observing: true,
            ..Self::new(exhibit)
        }
    }

    pub fn stop(&self) -> f64 {
        match &self.gate {
            Some(gate) if self.len() == 1 => gate.stop(),
            Some(_) => self.gate_end + self.stop_after_gate(),
            None => self.stop_after_gate(),
        }
    }

    /// Instruments other than the gate.
    fn rest(&self) -> usize {
        self.len() - usize::from(self.gate.is_some())
    }

    fn stop_after_gate(&self) -> f64 {
        let rest = self.stop_after_lead();
        match &self.lead {
            Some(lead) if self.rest() == 1 => lead.stop(),
            Some(_) => self.lead_end + rest,
            None => rest,
        }
    }

    fn stop_after_lead(&self) -> f64 {
        if let Some(reel) = &self.strategy_reel {
            return self.board_handoff() + reel.motion.stop();
        }
        if let Some(pool) = &self.pool {
            return pool.stop();
        }
        if let Some(card) = &self.card {
            return card.stop();
        }
        if self.dial.is_none()
            && let Some(board) = &self.board
        {
            return board.stop();
        }
        if self.dial.is_none()
            && let Some(dice) = &self.dice
        {
            return dice.stop();
        }
        self.dial.as_ref().map_or_else(
            || {
                self.reels
                    .iter()
                    .map(|reel| reel.motion.stop())
                    .fold(0.0, f64::max)
            },
            View::stop,
        )
    }

    pub fn selects(&self, key: u8) -> bool {
        self.reels.iter().any(|reel| reel.key == key)
            || self
                .strategy_reel
                .as_ref()
                .is_some_and(|reel| reel.key == key)
            || self.dial.as_ref().and_then(|dial| dial.key()) == Some(key)
            || self.board.as_ref().and_then(|board| board.key()) == Some(key)
    }

    pub fn len(&self) -> usize {
        usize::from(self.gate.is_some())
            + usize::from(self.lead.is_some())
            + self.reels.len()
            + usize::from(self.dial.is_some())
            + usize::from(self.card.is_some())
            + usize::from(self.pool.is_some())
            + usize::from(self.dice.is_some())
            + usize::from(self.board.is_some())
            + usize::from(self.strategy_reel.is_some())
    }

    pub fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        title: &str,
        layout: Layout,
        palette: Palette,
    ) -> Frame {
        if let Some(gate) = &self.gate
            && (self.len() == 1 || elapsed.is_none_or(|time| time < self.gate_end))
        {
            return gate.frame(size, elapsed, palette, self.observing);
        }
        let elapsed = elapsed.map(|time| time - self.gate_end);
        let receipt = self.gate.as_ref().filter(|_| size.1 >= 13);
        if let Some(receipt) = receipt {
            return context_frame(size, &receipt.outcome(true), palette, |size| {
                self.after_gate(size, elapsed, title, layout, palette)
            });
        }
        self.after_gate(size, elapsed, title, layout, palette)
    }

    fn after_gate(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        title: &str,
        layout: Layout,
        palette: Palette,
    ) -> Frame {
        if let Some(lead) = &self.lead
            && (self.rest() == 1 || elapsed.is_none_or(|time| time < self.lead_end))
        {
            return lead.frame(size, elapsed, palette, self.observing);
        }
        let elapsed = elapsed.map(|time| time - self.lead_end);
        if layout == Layout::Auto
            && size.0 >= 104
            && size.1 >= 12
            && !self.reels.is_empty()
            && self.dice.is_none()
            && (self.card.is_some()
                || self.pool.is_some()
                || self.dial.is_some()
                || self.board.is_some())
        {
            let left_width = size.0 / 2;
            let rows = size.1 - u16::from(!self.observing);
            let right_size = (size.0 - left_width, rows);
            let reels = super::view::frame(
                (left_width, rows),
                &self.reels,
                elapsed,
                title,
                layout,
                palette,
                true,
            );
            let time = elapsed.filter(|time| *time >= self.follow_delay());
            let successor = time.and_then(|time| {
                let follower = self.successor_delay();
                match &self.board {
                    Some(board) if follower.is_none_or(|start| time < start) => {
                        Some(board.frame(right_size, Some(time), palette, true))
                    }
                    board => {
                        // A landed board keeps its result above what follows it.
                        let kept = board.as_ref().map(|board| {
                            board.frame((right_size.0, 2), Some(board.stop()), palette, true)
                        });
                        let reserved = if kept.is_some() { 3 } else { 0 };
                        let size = (right_size.0, right_size.1.saturating_sub(reserved));
                        let follower = self.successor_frame(size, time, palette, true);
                        match (kept, follower) {
                            (Some(kept), Some(follower)) => Some(stacked(kept, 3, follower)),
                            (_, follower) => follower,
                        }
                    }
                }
            });
            let mut composed = side_by_side(rows, left_width, reels, successor);
            if !self.observing {
                let hint = match elapsed {
                    None => palette.hint("Enter / Space  Spin     Esc  Cancel"),
                    Some(time) if time < self.stop_after_lead() => {
                        palette.hint("Enter / Space  Skip     Esc  Cancel")
                    }
                    Some(_) => "Draw complete",
                };
                composed
                    .lines
                    .push(palette.dim(&super::view::center(hint, usize::from(size.0 - 1))));
            }
            return composed;
        }
        if let Some(board) = &self.board {
            let showing =
                self.reels.is_empty() || elapsed.is_some_and(|time| time >= board.delay());
            if showing {
                if let Some(time) = elapsed
                    && self.successor_delay().is_some_and(|start| time >= start)
                {
                    if self.strategy_reel.is_some() && size.1 >= 10 {
                        let kept = board.frame((size.0, 2), Some(board.stop()), palette, true);
                        let reel = self
                            .successor_frame((size.0, size.1 - 3), time, palette, self.observing)
                            .expect("strategy reel");
                        return stacked(kept, 3, reel);
                    }
                    if let Some(frame) = self.successor_frame(size, time, palette, self.observing) {
                        return frame;
                    }
                }
                return board.frame(size, elapsed, palette, self.observing);
            }
        }
        if let Some(dice) = &self.dice
            && self.reels.is_empty()
            && (self.dial.is_none() && self.card.is_none()
                || elapsed.is_none_or(|time| time < dice.stop() + DICE_HOLD))
        {
            return dice.frame(size, elapsed, palette, self.observing);
        }
        if let Some(card) = &self.card
            && (self.reels.is_empty() || elapsed.is_some_and(|time| time >= card.delay()))
        {
            return card.frame(size, elapsed, palette, self.observing);
        }
        if let Some(pool) = &self.pool
            && (self.reels.is_empty() || elapsed.is_some_and(|time| time >= pool.delay()))
        {
            return pool.frame(size, elapsed, palette, self.observing);
        }
        if let Some(dial) = &self.dial
            && (self.reels.is_empty() || elapsed.is_some_and(|time| time >= dial.delay()))
        {
            if let Some(die) = &self.dice
                && size.1 >= 15
                && elapsed.is_some_and(|time| time >= die.stop())
            {
                return context_frame(size, &die.outcome(true), palette, |size| {
                    dial.frame(size, elapsed, palette, self.observing)
                });
            }
            return dial.frame(size, elapsed, palette, self.observing);
        }
        super::view::frame(
            size,
            &self.reels,
            elapsed,
            title,
            layout,
            palette,
            self.observing,
        )
    }

    fn follow_delay(&self) -> f64 {
        self.board
            .as_ref()
            .map(Board::delay)
            .or_else(|| self.successor_delay())
            .unwrap_or(0.0)
    }

    fn successor_delay(&self) -> Option<f64> {
        self.card
            .as_ref()
            .map(card::View::delay)
            .or_else(|| self.pool.as_ref().map(capsules::View::delay))
            .or_else(|| self.dial.as_ref().map(View::delay))
            .or_else(|| self.strategy_reel.as_ref().map(|_| self.board_handoff()))
    }

    fn board_handoff(&self) -> f64 {
        self.board
            .as_ref()
            .map_or(0.0, |board| board.stop() + BOARD_HOLD)
    }

    fn successor_frame(
        &self,
        size: (u16, u16),
        time: f64,
        palette: Palette,
        observing: bool,
    ) -> Option<Frame> {
        let elapsed = Some(time);
        if let Some(card) = &self.card {
            Some(card.frame(size, elapsed, palette, observing))
        } else if let Some(pool) = &self.pool {
            Some(pool.frame(size, elapsed, palette, observing))
        } else if let Some(dial) = &self.dial {
            Some(dial.frame(size, elapsed, palette, observing))
        } else {
            self.strategy_reel.as_ref().map(|reel| {
                super::view::frame(
                    size,
                    std::slice::from_ref(reel),
                    Some(time - self.board_handoff()),
                    "",
                    Layout::Auto,
                    palette,
                    observing,
                )
            })
        }
    }

    pub fn review(
        &self,
        size: (u16, u16),
        attempt: u8,
        limit: u8,
        scroll: usize,
        notice: &str,
        palette: Palette,
    ) -> Frame {
        let width = usize::from(size.0.saturating_sub(1)).min(53);
        let mut choices = self
            .lead
            .iter()
            .map(LeadView::choice)
            .chain(
                self.reels
                    .iter()
                    .map(|r| format_choice(Some(r.key), r.title, r.selected_label(), r.held)),
            )
            .collect::<Vec<_>>();
        if let Some(dial) = &self.dial {
            choices.push(format_choice(
                dial.key(),
                dial.title(),
                dial.selected_label(),
                dial.held(),
            ));
        }
        if let Some(card) = &self.card {
            choices.push(format_choice(None, "DECK", card.selected_label(), false));
        }
        if let Some(dice) = &self.dice {
            choices.push(format_choice(None, "DICE", &dice.selected_label(), false));
        }
        if let Some(pool) = &self.pool {
            choices.push(format_choice(None, "POOL", &pool.selected_label(), false));
        }
        if let Some(board) = &self.board {
            choices.push(format_choice(
                board.key(),
                board.title(),
                &board.selected_label(),
                board.held(),
            ));
        }
        if let Some(reel) = &self.strategy_reel {
            choices.push(format_choice(
                Some(reel.key),
                reel.title,
                reel.selected_label(),
                reel.held,
            ));
        }
        let visible = usize::from(size.1)
            .saturating_sub(4)
            .max(1)
            .min(choices.len());
        let start = scroll.min(choices.len().saturating_sub(visible));
        let past_limit = attempt == limit;
        let heading = format!("RDD / PROPOSAL  {attempt}/{limit}");
        let note = if notice.is_empty() {
            if past_limit {
                "Draw limit reached"
            } else if visible < choices.len() {
                "Up/Down  Review choices"
            } else {
                ""
            }
        } else {
            notice
        };
        let hints = if width >= 45 {
            "A Accept  R Redraw  P Replay  B Bypass"
        } else if width >= 24 {
            "A Accept  R/P/B  Esc"
        } else {
            "A Accept"
        };
        if size.1 <= 1 {
            return place(size, width, vec![clip(hints, width)]);
        }
        let mut lines = Vec::new();
        if size.1 >= 3 {
            lines.push(palette.bold(&clip(&heading, width)));
        }
        lines.extend(
            choices
                .into_iter()
                .skip(start)
                .take(visible)
                .map(|line| clip(&line, width)),
        );
        lines.push(palette.dim(&clip(hints, width)));
        if size.1 >= 4 && !note.is_empty() {
            lines.push(palette.dim(&clip(note, width)));
        }
        if size.1 >= 5 && (0..4).any(|key| self.selects(key)) {
            lines.push(palette.dim(&clip("Number Hold  * Held  Esc Cancel", width)));
        }
        place(size, width, lines)
    }
}

/// One frame above another, the lower starting `offset` rows down.
/// One frame above another, `offset` rows lower. The result keeps their
/// common left edge and top, so what is laid out around it, such as a lane's
/// caption, stays aligned with the instruments.
/// Keep the first result visible across a handoff when the pane has room.
fn context_frame(
    (cols, rows): (u16, u16),
    context: &str,
    palette: Palette,
    render: impl FnOnce((u16, u16)) -> Frame,
) -> Frame {
    let frame = render((cols, rows - 1));
    let width = usize::from(cols.saturating_sub(1));
    let mut lines = vec![palette.dim(&super::view::center(context, width))];
    lines.resize(1 + usize::from(frame.top), String::new());
    let pad = " ".repeat(usize::from(frame.left));
    lines.extend(frame.lines.into_iter().map(|line| format!("{pad}{line}")));
    Frame {
        left: 0,
        top: 0,
        lines,
    }
}

fn stacked(upper: Frame, offset: u16, lower: Frame) -> Frame {
    let left = upper.left.min(lower.left);
    let top = upper.top.min(offset + lower.top);
    let mut lines = Vec::new();
    let mut place = |at: usize, indent: u16, text: String| {
        lines.resize(lines.len().max(at + 1), String::new());
        lines[at] = format!("{}{text}", " ".repeat(indent.into()));
    };
    for (row, text) in upper.lines.into_iter().enumerate() {
        place(usize::from(upper.top - top) + row, upper.left - left, text);
    }
    for (row, text) in lower.lines.into_iter().enumerate() {
        place(
            usize::from(offset + lower.top - top) + row,
            lower.left - left,
            text,
        );
    }
    Frame { left, top, lines }
}

fn side_by_side(rows: u16, right_at: u16, left: Frame, right: Option<Frame>) -> Frame {
    let mut lines = vec![String::new(); usize::from(rows)];
    for (row, text) in left.lines.into_iter().enumerate() {
        if !text.is_empty() {
            lines[usize::from(left.top) + row] = format!("{}{text}", " ".repeat(left.left.into()));
        }
    }
    if let Some(right) = right {
        let column = usize::from(right_at + right.left);
        for (row, text) in right.lines.into_iter().enumerate() {
            if !text.is_empty() {
                let line = &mut lines[usize::from(right.top) + row];
                line.push_str(&" ".repeat(column.saturating_sub(visible(line))));
                line.push_str(&text);
            }
        }
    }
    Frame {
        left: 0,
        top: 0,
        lines,
    }
}

fn format_choice(key: Option<u8>, title: &str, label: &str, held: bool) -> String {
    let number = key.map_or(String::from(" "), |key| (key + 1).to_string());
    let mark = if held { '*' } else { ' ' };
    format!("{number} {title:8} {mark} {}", clean_label(label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::Palette;

    #[test]
    fn a_board_hands_off_to_the_strategy_reel_at_every_width() {
        let scene = Scene::observed(Exhibit {
            strips: vec![
                Strip {
                    key: 0,
                    title: "MODEL",
                    labels: vec!["Alpha".into()],
                    selected: 0,
                    follows: None,
                    held: true,
                },
                Strip {
                    key: 2,
                    title: "STRATEGY",
                    labels: vec!["Trace".into(), "Explore".into()],
                    selected: 1,
                    follows: None,
                    held: false,
                },
            ],
            board: Some(Fall::ordered(
                "EFFORT",
                Some(1),
                false,
                vec!["Low".into(), "High".into()],
                vec![true],
            )),
            ..Exhibit::default()
        });
        let handoff = scene.board_handoff();
        assert!(scene.selects(2));
        assert!(scene.stop() > handoff);
        for size in [(40, 7), (48, 15), (108, 15)] {
            let frame = |at| scene.frame(size, Some(at), "", Layout::Auto, Palette::plain());
            assert!(frame(handoff - 0.01).lines.join("\n").contains("High"));
            let moving = frame(handoff + 0.2);
            let stopped = frame(scene.stop());
            assert!(moving.lines.join("\n").contains("STRATEGY"));
            assert!(stopped.lines.join("\n").contains("Explore"));
            assert!(usize::from(stopped.top) + stopped.lines.len() <= usize::from(size.1));
            assert!(
                stopped
                    .lines
                    .iter()
                    .all(|line| visible(line) < usize::from(size.0))
            );
        }
    }

    #[test]
    fn wide_composition_keeps_the_settled_reel_next_to_the_wheel() {
        let scene = Scene::new(Exhibit {
            strips: vec![Strip {
                key: 0,
                title: "MODEL",
                labels: vec!["A".into(), "B".into()],
                selected: 1,
                follows: None,
                held: false,
            }],
            dial: Some(Dial {
                title: "STRATEGY",
                key: Some(1),
                held: false,
                labels: vec!["Trace".into(), "Explore".into()],
                weights: vec![1, 1],
                selected: 1,
            }),
            ..Exhibit::default()
        });
        for (columns, wide) in [(104, true), (70, false)] {
            let frame = scene.frame(
                (columns, 20),
                Some(scene.stop()),
                "",
                Layout::Auto,
                Palette::plain(),
            );
            let text = frame.lines.join("\n");
            assert!(text.contains("Explore"));
            assert_eq!(text.contains("MODEL"), wide);
            assert!(
                frame
                    .lines
                    .iter()
                    .all(|line| visible(line) < usize::from(columns))
            );
        }
    }

    #[test]
    fn a_following_wheel_starts_turning_when_it_first_appears() {
        let scene = Scene::new(Exhibit {
            dice: Some(Roll {
                context: None,
                verbs: None,
                title: "RECOVERY",
                faces: 100,
                values: vec![12],
                threshold: Some(40),
                probability: None,
                next: None,
            }),
            dial: Some(Dial {
                title: "RECOVERY",
                key: None,
                held: false,
                labels: vec!["A".into(), "B".into(), "C".into()],
                weights: vec![1, 1, 1],
                selected: 2,
            }),
            ..Exhibit::default()
        });
        let dice = scene.dice.as_ref().unwrap();
        let dial = scene.dial.as_ref().unwrap();
        let handoff = dice.stop() + DICE_HOLD;
        assert_eq!(dial.delay(), handoff);
        let palette = Palette::plain();
        let frame = |time: f64| {
            scene
                .frame((80, 24), Some(time), "", Layout::Auto, palette)
                .lines
                .join("\n")
        };
        assert!(frame(handoff - 0.01).contains("12 ≤ 40 · activates"));
        assert!(frame(handoff + 0.01).contains('▼'));
        assert_eq!(scene.stop(), dial.stop());
    }
}
