//! A live surface for decisions that integrations have already committed.
//!
//! The observer never samples. It replays each recorded outcome through
//! the instrument that presents it. Each session gets its own lane, so
//! concurrent sessions animate side by side, and a session's backlog
//! collapses to its newest draw because agents never wait for this display.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use super::preferences::{Preferences, Speed};
use super::scene::Scene;
use super::view::{Frame, Glyphs, Palette, clip, columns as text_width, glyphs, visible};
use super::{
    Card, Dial, Exhibit, FRAME_INTERVAL, Fall, IDLE_POLL, Layout, Lead, Pool, Roll, Screen, Step,
    Strip,
};
use crate::interrupt::Interrupts;
use crate::journal::{Follower, Instrument, Record, State};
use crate::sample::Dimension;

const HISTORY: usize = 200;
// Leave a settled outcome readable before the next replay replaces it.
const DWELL: f64 = 1.5;
const LANES: usize = 4;
const LANE_WIDTH: usize = 46;

struct Showing {
    record: Record,
    scene: Scene,
    title: String,
    start: Instant,
    settled: bool,
    speed: f64,
    dwell: f64,
}

impl Showing {
    fn new(record: Record, settled: bool, preferences: Preferences) -> Self {
        Self {
            scene: Scene::observed(exhibit(&record)),
            title: held_model(&record).unwrap_or_else(|| {
                format!(
                    "{} {}",
                    record.host.to_uppercase(),
                    record.event.label().to_uppercase()
                )
            }),
            record,
            start: Instant::now(),
            settled,
            speed: preferences.speed.factor(),
            dwell: preferences
                .settle_ms
                .map_or(DWELL, |ms| f64::from(ms) / 1000.0),
        }
    }

    fn elapsed(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * self.speed
            + if self.settled { self.scene.stop() } else { 0.0 }
    }

    fn moving(&self) -> bool {
        self.elapsed() < self.scene.stop()
    }

    fn dwelling(&self) -> bool {
        self.elapsed() < self.scene.stop() + self.dwell * self.speed
    }

    fn skip(&mut self) {
        if self.moving() {
            self.start = Instant::now();
            self.settled = true;
        }
    }
}

/// One session's instrument and the newest draw waiting behind it.
struct Lane {
    host: String,
    session: Option<String>,
    showing: Showing,
    next: Option<Record>,
}

impl Lane {
    fn holds(&self, record: &Record) -> bool {
        self.host == record.host && self.session == record.session
    }
}

#[derive(Default)]
struct Stage {
    lanes: Vec<Lane>,
    replay: Option<Showing>,
    /// The lane keys act on, by host and session, so retiring lanes does
    /// not move it.
    focused: Option<(String, Option<String>)>,
    /// Show only the newest lane, at full width.
    focus: bool,
    no_animation: bool,
    preferences: Preferences,
    latest: VecDeque<(String, Option<String>, u64)>,
}

/// What the observer shows.
#[derive(Default)]
pub struct Watch {
    pub focus: bool,
    pub no_animation: bool,
    /// Only decisions from this host.
    pub host: Option<String>,
}

impl Watch {
    pub fn shows(&self, record: &Record) -> bool {
        self.host.as_ref().is_none_or(|host| host == &record.host)
    }
}

impl Stage {
    fn observe(&mut self, record: &Record) {
        let previous = self
            .latest
            .iter()
            .position(|(host, session, _)| host == &record.host && session == &record.session);
        if let Some(index) = previous {
            if self.latest[index].2 > record.time_ms {
                return;
            }
            self.latest.remove(index);
        }
        self.latest
            .push_front((record.host.clone(), record.session.clone(), record.time_ms));
        self.latest.truncate(HISTORY);
        if presentable(record) {
            self.offer(record.clone());
        } else if matches!(
            record.state,
            State::Unmanaged | State::Overridden | State::Native
        ) {
            self.lanes.retain(|lane| !lane.holds(record));
        }
    }

    /// Queue a fresh draw behind its session's lane, or open a lane for it.
    fn offer(&mut self, record: Record) {
        if let Some(lane) = self.lanes.iter_mut().find(|lane| lane.holds(&record)) {
            if self.no_animation {
                lane.showing = Showing::new(record, true, self.preferences);
            } else {
                lane.next = Some(record);
            }
            return;
        }
        if self.lanes.len() == LANES {
            // Retire the lane that settled longest ago, else the oldest.
            let index = self
                .lanes
                .iter()
                .position(|lane| !lane.showing.dwelling() && lane.next.is_none())
                .unwrap_or(0);
            self.lanes.remove(index);
        }
        self.lanes.push(Lane {
            host: record.host.clone(),
            session: record.session.clone(),
            showing: Showing::new(record, self.no_animation, self.preferences),
            next: None,
        });
    }

    /// Inspect an earlier decision while live lanes keep advancing.
    fn replay(&mut self, record: Record) {
        self.replay = Some(Showing::new(record, self.no_animation, self.preferences));
    }

    fn advance(&mut self) {
        for lane in &mut self.lanes {
            if !lane.showing.dwelling()
                && let Some(record) = lane.next.take()
            {
                lane.showing = Showing::new(record, self.no_animation, self.preferences);
            }
        }
    }

    fn moving(&self) -> bool {
        self.replay.as_ref().map_or_else(
            || self.lanes.iter().any(|lane| lane.showing.moving()),
            Showing::moving,
        )
    }

    fn focused_index(&self) -> Option<usize> {
        let (host, session) = self.focused.as_ref()?;
        self.lanes
            .iter()
            .position(|lane| &lane.host == host && &lane.session == session)
    }

    /// Move the focus to the next or previous lane.
    fn cycle(&mut self, forward: bool) {
        if self.lanes.is_empty() {
            return;
        }
        let count = self.lanes.len();
        let next = match self.focused_index() {
            Some(index) if forward => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
            None => count - 1,
        };
        let lane = &self.lanes[next];
        self.focused = Some((lane.host.clone(), lane.session.clone()));
    }

    /// The lanes that fit, keeping the focused one in view.
    fn shown(&self, fit: usize) -> Vec<&Lane> {
        let start = self.lanes.len().saturating_sub(fit);
        let mut shown = self.lanes[start..].iter().collect::<Vec<_>>();
        if let Some(index) = self.focused_index()
            && index < start
            && !shown.is_empty()
        {
            shown[0] = &self.lanes[index];
        }
        shown
    }
}

pub fn watch(interrupts: &Interrupts, view: &Watch) -> io::Result<i32> {
    let (mut follower, recent) = Follower::open(HISTORY);
    let mut history = recent
        .into_iter()
        .rev()
        .filter(|record| view.shows(record))
        .collect::<VecDeque<_>>();
    let preferences = Preferences::load()?;
    let mut screen = Screen::enter(preferences.prepare())?;
    interrupts.exit_when_stuck(Duration::from_millis(500));
    let mut stage = Stage {
        focus: view.focus,
        no_animation: view.no_animation || preferences.speed == Speed::Off,
        preferences,
        ..Stage::default()
    };
    let mut cursor: Option<usize> = None;
    loop {
        // A closed pane hangs up the terminal. Stop before polling its input.
        if interrupts.status().is_some() || super::platform::size().is_err() {
            return Ok(0);
        }
        for record in follower
            .poll()
            .into_iter()
            .filter(|record| view.shows(record))
        {
            stage.observe(&record);
            history.push_front(record);
            history.truncate(HISTORY);
            cursor = cursor.map(|index| (index + 1).min(HISTORY - 1));
        }
        stage.advance();

        screen.render(compose(
            screen.size,
            screen.palette,
            &stage,
            &history,
            cursor,
        ))?;

        let interval = if stage.moving() {
            FRAME_INTERVAL
        } else {
            IDLE_POLL
        };
        let ready = match event::poll(interval) {
            Ok(ready) => ready,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if !ready {
            continue;
        }
        match event::read()? {
            Event::Resize(_, _) => screen.resize()?,
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc if stage.replay.is_some() || cursor.is_some() => {
                    stage.replay = None;
                    cursor = None;
                }
                KeyCode::Esc | KeyCode::Char('q') => return Ok(0),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(0);
                }
                KeyCode::Up => {
                    cursor = match cursor {
                        None if !history.is_empty() => Some(0),
                        Some(index) => Some((index + 1).min(history.len().saturating_sub(1))),
                        None => None,
                    };
                }
                KeyCode::Down => cursor = cursor.and_then(|index| index.checked_sub(1)),
                KeyCode::Tab | KeyCode::BackTab => {
                    stage.replay = None;
                    cursor = None;
                    stage.cycle(key.code == KeyCode::Tab);
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(record) = cursor.and_then(|index| history.get(index)) {
                        stage.replay(record.clone());
                        cursor = None;
                    } else if let Some(replay) = &mut stage.replay {
                        replay.skip();
                    } else if let Some(index) = stage.focused_index() {
                        stage.lanes[index].showing.skip();
                    } else {
                        for lane in &mut stage.lanes {
                            lane.showing.skip();
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Only fresh stochastic outcomes animate. Held and overridden settings did
/// not come from a new draw; a held record animates only the renewal gate
/// that decided to keep it.
fn presentable(record: &Record) -> bool {
    let gated = record.dimensions.iter().any(|item| item.gate().is_some());
    (record.state.drawn() || record.state == State::Held && gated)
        && (!record.dimensions.is_empty() || record.roll.is_some())
}

/// The model a record kept rather than drew, to head its instruments.
fn held_model(record: &Record) -> Option<String> {
    let drawn = record
        .dimensions
        .iter()
        .any(|item| matches!(item.name.as_str(), "model" | "agent"));
    (!drawn).then(|| record.selection.model.clone()).flatten()
}

fn title(name: &str) -> &'static str {
    match name {
        "agent" => "AGENT",
        "model" => "MODEL",
        "effort" => "EFFORT",
        "strategy" => "STRATEGY",
        "recovery" => "RECOVERY",
        _ => "CHOICE",
    }
}

fn dimension(name: &str) -> Option<Dimension> {
    match name {
        "agent" => Some(Dimension::Agent),
        "model" => Some(Dimension::Model),
        "effort" => Some(Dimension::Effort),
        "strategy" => Some(Dimension::Strategy),
        _ => None,
    }
}

pub fn exhibit(record: &Record) -> Exhibit {
    let mut exhibit = arrange(record);
    // A roll comes first: in recovery it decides whether the wheel turns.
    exhibit.dice = record.roll.as_ref().map(|roll| Roll {
        context: None,
        verbs: None,
        title: if record.event == crate::journal::Event::Recovery {
            "RECOVERY"
        } else {
            ""
        },
        faces: roll.faces,
        values: roll.values.clone(),
        threshold: roll.threshold,
        probability: None,
        next: match record.state {
            crate::journal::State::Limited => Some("Held back by the session's cooldown or limit"),
            crate::journal::State::Declined if record.instrument == Instrument::Dice => {
                Some("No intervention")
            }
            _ => (record.instrument == Instrument::Wheel).then_some("Recovery wheel next"),
        },
    });
    exhibit
}

fn arrange(record: &Record) -> Exhibit {
    match record.instrument {
        Instrument::Dice => Exhibit::default(),
        Instrument::Wheel => {
            let wheel = &record.dimensions[0];
            Exhibit {
                gate: None,
                lead: None,
                strips: Vec::new(),
                card: None,
                dice: None,
                board: None,
                walk: None,
                pool: None,
                dial: Some(Dial {
                    title: title(&wheel.name),
                    key: None,
                    held: false,
                    labels: wheel.labels.clone(),
                    weights: wheel
                        .weights
                        .clone()
                        .unwrap_or_else(|| vec![1; wheel.labels.len()]),
                    selected: wheel.selected,
                }),
            }
        }
        Instrument::Reels => {
            // A deck dimension becomes a card dealt after the reels settle,
            // and a dimension with a consistent recorded path a Galton board.
            // A renewal gate comes first, as a percentile die; one that does
            // not add up is left as the plain reel it was.
            // A gate that kept the draw names the settings it kept.
            let kept = record.dimensions.len() == 1
                && record.dimensions[0]
                    .gate()
                    .is_some_and(|(face, chance)| u16::from(chance) < face);
            let kept = kept.then(|| {
                [&record.selection.model, &record.selection.effort]
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(glyphs().separator)
            });
            let gate = record.dimensions.iter().find_map(|item| {
                let (face, chance) = item.gate()?;
                Some(Roll {
                    title: "RENEWAL",
                    faces: 100,
                    values: vec![face],
                    threshold: Some(u32::from(chance)),
                    probability: None,
                    next: None,
                    verbs: Some(["redraws", "keeps"]),
                    context: kept.clone().filter(|text| !text.is_empty()),
                })
            });
            let (decks, reels): (Vec<_>, Vec<_>) = record
                .dimensions
                .iter()
                .filter(|item| item.gate().is_none())
                .partition(|item| item.name == "deck");
            // A weighted or pooled model draw leads: the effort depends on it.
            // A pool replays only a draw its recorded capsules allow; a pool
            // that does not add up is shown as the plain draw it was.
            let lead_of = |item: &crate::journal::Dimension| -> Option<Lead> {
                let weights = item.weights.clone()?;
                if item.name != "model"
                    || weights.len() != item.labels.len()
                    || weights.get(item.selected).is_none_or(|&weight| weight == 0)
                {
                    return None;
                }
                match &item.capsules {
                    Some(full) => Some(Pool {
                        labels: item.labels.clone(),
                        capsules: full.clone(),
                        left: weights,
                        draws: vec![item.selected],
                        context: None,
                    })
                    .filter(Pool::consistent)
                    .map(Lead::Pool),
                    None => Some(Lead::Dial(Dial {
                        title: title(&item.name),
                        key: None,
                        held: false,
                        labels: item.labels.clone(),
                        weights,
                        selected: item.selected,
                    })),
                }
            };
            let (leads, reels): (Vec<_>, Vec<_>) =
                reels.into_iter().partition(|item| lead_of(item).is_some());
            let lead = leads.first().and_then(|item| lead_of(item));
            // Strategies drawn independently by weight turn on a wheel.
            let weighted_strategy = |item: &crate::journal::Dimension| {
                item.name == "strategy"
                    && item.weights.as_ref().is_some_and(|weights| {
                        weights.len() == item.labels.len()
                            && weights.get(item.selected).is_some_and(|&weight| weight > 0)
                    })
            };
            let (wheels, reels): (Vec<_>, Vec<_>) =
                reels.into_iter().partition(|item| weighted_strategy(item));
            let strategy_dial = wheels.first().map(|item| Dial {
                title: title(&item.name),
                key: None,
                held: false,
                labels: item.labels.clone(),
                weights: item.weights.clone().unwrap_or_default(),
                selected: item.selected,
            });
            let (boards, reels): (Vec<_>, Vec<_>) =
                reels.into_iter().partition(|item| item.fall().is_some());
            // A recorded walk step replays only when it leads from where the
            // walk stood to the selection; otherwise it is a plain reel.
            let (walks, reels): (Vec<_>, Vec<_>) =
                reels.into_iter().partition(|item| item.walk().is_some());
            // A capsule pool replays only a draw its recorded capsules allow.
            let capsule = |item: &crate::journal::Dimension| {
                let left = item.weights.clone()?;
                Some(Pool {
                    labels: item.labels.clone(),
                    capsules: item.capsules.clone().unwrap_or_else(|| left.clone()),
                    left,
                    draws: vec![item.selected],
                    context: None,
                })
                .filter(|pool| item.name == "pool" && pool.consistent())
            };
            let (pools, reels): (Vec<_>, Vec<_>) =
                reels.into_iter().partition(|item| capsule(item).is_some());
            let walk = walks.first().and_then(|item| {
                let (from, up) = item.walk()?;
                Some(Step {
                    title: title(&item.name),
                    key: None,
                    held: false,
                    labels: item.labels.clone(),
                    from,
                    up,
                    context: None,
                })
            });
            let boards: Vec<_> = boards.into_iter().chain(walks).collect();
            let board = boards
                .iter()
                .find(|item| item.fall().is_some())
                .map(|item| {
                    Fall::ordered(
                        title(&item.name),
                        None,
                        false,
                        item.labels.clone(),
                        item.fall().unwrap_or_default(),
                    )
                });
            let kinds = reels
                .iter()
                .map(|item| dimension(&item.name))
                .collect::<Vec<_>>();
            let mut strips: Vec<Strip> = reels
                .iter()
                .enumerate()
                .map(|(index, item)| Strip {
                    key: index as u8,
                    title: title(&item.name),
                    labels: item.labels.clone(),
                    selected: item.selected,
                    follows: kinds[index].and_then(|kind| {
                        kinds[..index]
                            .iter()
                            .rposition(|prior| prior.is_some_and(|prior| kind.depends_on(prior)))
                    }),
                    held: false,
                })
                .collect();
            // Once the lead settles, its model stays in view, still, beside
            // the settings drawn after it; it is never drawn again.
            let decided = leads.first().filter(|_| lead.is_some());
            if let Some(item) = decided
                && !(strips.is_empty() && boards.is_empty())
            {
                for strip in &mut strips {
                    strip.key += 1;
                    strip.follows = strip.follows.map(|prior| prior + 1);
                }
                strips.insert(
                    0,
                    Strip {
                        key: 0,
                        title: title(&item.name),
                        labels: item.labels.clone(),
                        selected: item.selected,
                        follows: None,
                        held: true,
                    },
                );
            }
            let mut context = decided
                .into_iter()
                .chain(&reels)
                .chain(&boards)
                .map(|item| item.labels[item.selected].as_str())
                .collect::<Vec<_>>()
                .join(glyphs().separator);
            // A card dealt while the model and effort stay names the settings
            // it joins, which are not drawn again; a held model leads.
            if let Some(model) = held_model(record)
                && !(reels.is_empty() && boards.is_empty())
            {
                context = format!("{model}{}{context}", glyphs().separator);
            }
            if reels.is_empty() && boards.is_empty() {
                let held = [&record.selection.model, &record.selection.effort]
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(glyphs().separator);
                if !held.is_empty() {
                    context = held;
                }
            }
            let card_context = (!context.is_empty()).then_some(context);
            // An effort drawn for a held model names the model it joins.
            // A board alone in a narrow pane still names the model it joins:
            // a held one, or the one a leading instrument chose.
            let joins = decided
                .map(|item| item.labels[item.selected].clone())
                .or_else(|| record.selection.model.clone());
            let board = board.map(|mut fall| {
                fall.context.clone_from(&joins);
                fall
            });
            let walk = walk.map(|mut step| {
                step.context = joins;
                step
            });
            let card = decks.first().map(|deck| Card {
                labels: deck.labels.clone(),
                selected: deck.selected,
                total: deck.total.unwrap_or(deck.labels.len()),
                context: card_context.clone(),
            });
            Exhibit {
                gate,
                lead,
                strips,
                dial: strategy_dial,
                pool: pools
                    .first()
                    .and_then(|item| capsule(item))
                    .map(|mut pool| {
                        pool.context.clone_from(&card_context);
                        pool
                    }),
                card,
                dice: None,
                board,
                walk,
            }
        }
    }
}

/// One line describing a decision for history and plain output.
fn selection_parts(record: &Record, qualified: bool) -> [Option<String>; 6] {
    let selection = &record.selection;
    let model = match (&selection.provider, &selection.model) {
        (Some(provider), Some(model)) => {
            let prefix = format!("{provider}/");
            match (qualified, model.strip_prefix(&prefix)) {
                (true, None) => Some(format!("{prefix}{model}")),
                (false, Some(short)) => Some(short.to_owned()),
                _ => Some(model.clone()),
            }
        }
        (_, model) => model.clone(),
    };
    let roll = record.roll.as_ref().map(|roll| {
        let values = roll
            .values
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join("+");
        format!("{}d{} {values}", roll.values.len(), roll.faces)
    });
    [
        roll,
        selection.agent.clone(),
        model,
        selection.effort.clone(),
        selection.strategy.clone(),
        selection.outcome.clone(),
    ]
}

pub fn summary(record: &Record) -> String {
    let text = selection_parts(record, true)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(glyphs().separator);
    if text.is_empty() {
        "native settings".to_owned()
    } else {
        text
    }
}

fn host(record: &Record) -> &str {
    match record.host.as_str() {
        "pi" => "Pi",
        "claude" => "Claude",
        "opencode" => "OpenCode",
        "codex" => "Codex",
        host => host,
    }
}

fn age(record: &Record, now: u64) -> String {
    let seconds = now.saturating_sub(record.time_ms) / 1000;
    match seconds {
        0..5 => "now".to_owned(),
        5..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

fn session(record: &Record) -> String {
    let id = record.session.as_deref().unwrap_or("-");
    let short = id.chars().take(8).collect::<String>();
    if record.parent.is_some() {
        format!("{}{short}", glyphs().child)
    } else {
        short
    }
}

pub fn line(record: &Record, now: u64) -> String {
    format!(
        "{:>4}  {:<8} {:<10} {:<9} {}  {}",
        age(record, now),
        clip(&record.host, 8),
        record.event.label(),
        session(record),
        summary(record),
        record.state.label(),
    )
}

fn caption(record: &Record, width: usize) -> String {
    let base = format!("{} {}", host(record), record.state.label());
    let full = format!("{base}{}{}", glyphs().separator, session(record));
    if record.session.is_some() && text_width(&full) <= width {
        full
    } else {
        clip(&base, width)
    }
}

/// Keep the effort and strategy readable when a long model fills a narrow
/// history row. Use the provider-qualified name when all fields fit.
fn fit_summary(record: &Record, width: usize) -> String {
    let full = summary(record);
    if text_width(&full) <= width {
        return full;
    }
    let separator = glyphs().separator;
    let parts = selection_parts(record, false);
    let simple = || {
        parts
            .iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(separator)
    };
    let [None, None, Some(model), effort, strategy, None] = &parts else {
        return clip(&full, width);
    };
    let suffix = [effort, strategy]
        .into_iter()
        .flatten()
        .map(|value| format!("{separator}{value}"))
        .collect::<String>();
    let space = width.saturating_sub(text_width(&suffix));
    if space >= 4 {
        let model = if record.host == "claude" && text_width(model) > space {
            model.strip_prefix("claude-").unwrap_or(model)
        } else {
            model
        };
        format!("{}{suffix}", clip(model, space))
    } else {
        clip(&simple(), width)
    }
}

fn history_text(record: &Record, now: u64, width: usize) -> String {
    let detailed = line(record, now);
    if text_width(&detailed) <= width {
        return detailed;
    }
    let state = match record.state {
        State::Requested => "sent",
        State::Configured => "set",
        state => state.label(),
    };
    let context = format!("{} {state}  ", host(record));
    if width > text_width(&context) {
        format!(
            "{context}{}",
            fit_summary(record, width - text_width(&context))
        )
    } else {
        fit_summary(record, width)
    }
}

fn center_note(lines: &mut [String], width: usize, palette: Palette, note: &[String]) {
    let start = lines.len().saturating_sub(note.len()) / 2;
    for (index, (line, text)) in lines.iter_mut().skip(start).zip(note).enumerate() {
        let text = super::view::center(text, width);
        *line = if index == 0 {
            palette.bold(&text)
        } else {
            palette.dim(&text)
        };
    }
}

/// How many lanes fit side by side.
fn capacity(columns: u16, stage: usize) -> usize {
    if stage < 8 {
        1
    } else {
        (usize::from(columns.saturating_sub(1)) / LANE_WIDTH).clamp(1, LANES)
    }
}

fn compose(
    (columns, rows): (u16, u16),
    palette: Palette,
    stage: &Stage,
    history: &VecDeque<Record>,
    cursor: Option<usize>,
) -> Frame {
    let width = usize::from(columns.saturating_sub(1));
    let rows = usize::from(rows);
    let mut lines = vec![String::new(); rows];
    if rows == 0 {
        return Frame {
            left: 0,
            top: 0,
            lines,
        };
    }
    let history_rows = if history.is_empty() {
        0
    } else if rows >= 10 {
        (rows / 4).max(3)
    } else {
        usize::from(rows >= 3 && cursor.is_some())
    };
    let shown = history.len().min(history_rows);
    let empty_hint = history.is_empty() && palette.hints && rows >= 4 && width >= 6;
    let height =
        rows.saturating_sub(1 + usize::from(history_rows > 0 || empty_hint) + history_rows);
    // The newest lanes fit first. Each lane renders into its own column.
    let fit = if stage.focus {
        1
    } else {
        capacity(columns, height)
    };
    let visible_lanes = stage.shown(fit);
    let focused = stage.focused_index().map(|index| &stage.lanes[index]);
    let hidden = stage.lanes.len() - visible_lanes.len();
    let count = if hidden > 0 {
        format!(
            "+{hidden} lanes{}{} recent",
            glyphs().separator,
            history.len()
        )
    } else {
        format!("{} recent", history.len())
    };
    // The heading names the tool; the count stays, as it says what the
    // history holds.
    let inspection = stage
        .replay
        .as_ref()
        .filter(|view| !presentable(&view.record));
    let heading = if inspection.is_some() {
        "HISTORY  Esc live"
    } else if stage.replay.is_some() {
        "REPLAY  Esc live"
    } else if palette.heading(rows, 12) {
        "RDD / WATCH"
    } else {
        ""
    };
    lines[0] = if width >= text_width(heading) + text_width(&count) + 2 {
        format!(
            "{}{}{}",
            palette.bold(heading),
            " ".repeat(width - text_width(heading) - text_width(&count)),
            palette.dim(&count)
        )
    } else {
        palette.bold(&clip(heading, width))
    };

    let live = visible_lanes.iter().map(|lane| {
        let selected = focused.is_some_and(|focus| std::ptr::eq(focus, *lane));
        (&lane.showing, selected)
    });
    let instruments: Vec<_> = match &stage.replay {
        Some(replay) => vec![(replay, false)],
        None => live.collect(),
    };
    if let Some(inspection) = inspection {
        let record = &inspection.record;
        let mut note = vec![caption(record, width)];
        let labels = ["", "Agent ", "Model ", "Effort ", "Strategy ", ""];
        note.extend(
            labels
                .into_iter()
                .zip(selection_parts(record, true))
                .filter_map(|(label, value)| value.map(|value| format!("{label}{value}"))),
        );
        if note.len() == 1 {
            note.push(summary(record));
        }
        center_note(&mut lines[1..1 + height], width, palette, &note);
    } else if instruments.is_empty() {
        let note = match history.front() {
            None => vec![
                "Waiting for decisions".into(),
                "Use an RDD-enabled agent".into(),
            ],
            Some(record) if shown == 0 => vec![
                "Waiting for the next draw".into(),
                history_text(record, crate::journal::now_ms(), width),
            ],
            Some(_) => vec!["Waiting for the next draw".into()],
        };
        center_note(&mut lines[1..1 + height], width, palette, &note);
    } else if height > 0 {
        let slots = instruments.len();
        let slot = (width + 1) / slots;
        for (index, (current, selected)) in instruments.into_iter().enumerate() {
            let frame = current.scene.frame(
                (slot as u16, (height - 1) as u16),
                Some(current.elapsed()),
                &current.title,
                Layout::Auto,
                palette,
            );
            let mut column = vec![String::new(); height];
            let marker = if selected { glyphs().focus } else { "" };
            let caption = super::view::center(
                &format!(
                    "{marker}{}",
                    caption(&current.record, slot.saturating_sub(1 + text_width(marker))),
                ),
                slot.saturating_sub(1),
            );
            column[0] = match current.record.state {
                State::Held => palette.held(&caption),
                State::Overridden | State::Unmanaged => palette.warning(&caption),
                _ if selected => palette.bold(&caption),
                _ => palette.dim(&caption),
            };

            let pad = " ".repeat(usize::from(frame.left));
            for (line, text) in column
                .iter_mut()
                .skip(1 + usize::from(frame.top))
                .zip(frame.lines)
            {
                *line = format!("{pad}{text}");
            }
            for (line, text) in lines.iter_mut().skip(1).zip(column) {
                line.push_str(&text);
                if index + 1 < slots {
                    let fill = slot.saturating_sub(visible(&text));
                    line.push_str(&" ".repeat(fill));
                }
            }
        }
    }

    if empty_hint {
        lines[rows - 1] = palette.dim("q quit");
    } else if history_rows > 0 {
        let start = rows - history_rows;
        let Glyphs {
            rule, separator, ..
        } = glyphs();
        let hints = format!(
            " {} history{separator}Enter inspect{separator}Tab lane{separator}q quit ",
            glyphs().history_keys
        );
        let keys = glyphs().history_keys;
        let narrow_hint = format!(" {keys} history  Enter inspect ");
        let hint = if width >= text_width(&hints) + 4 {
            hints.as_str()
        } else {
            narrow_hint.as_str()
        };
        let rule = if palette.hints && width >= text_width(hint) + 2 {
            format!("{rule}{hint}{}", rule.repeat(width - text_width(hint) - 1))
        } else {
            rule.repeat(width)
        };
        lines[start - 1] = palette.dim(&rule);
        let now = crate::journal::now_ms();
        let offset = cursor.map_or(0, |index| index.saturating_sub(shown - 1));
        for (row, (index, record)) in history
            .iter()
            .enumerate()
            .skip(offset)
            .take(shown)
            .enumerate()
        {
            let text = history_text(record, now, width);
            lines[start + row] = if cursor == Some(index) {
                palette.aperture(&text, false, true)
            } else if presentable(record) {
                text
            } else {
                palette.dim(&text)
            };
        }
    }
    Frame {
        left: 0,
        top: 0,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Dimension as Reel, Event, State};
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn narrow_history_leaves_cells_for_the_recorded_selection() {
        let mut record = Record::new(
            "claude",
            Event::Request,
            State::Requested,
            Instrument::Reels,
        );
        record.selection.model = Some("claude-sonnet-4-6".into());
        record.selection.effort = Some("low".into());
        record.selection.strategy = Some("A".into());
        let text = history_text(&record, record.time_ms, 33);
        assert_eq!(text, "Claude sent  sonnet-4-6 · low · A");

        record.selection.model = Some("界界界 界界界 e\u{301}界界界".into());
        let text = history_text(&record, record.time_ms, 33);
        assert!(text.ends_with("· low · A"), "{text}");
        assert!(text_width(&text) <= 33);
    }

    #[test]
    fn a_plain_hold_has_an_inspection_view_without_motion() {
        let mut record = Record::new("pi", Event::Request, State::Held, Instrument::Reels);
        record.selection.model = Some("fixture/alpha".into());
        record.selection.effort = Some("off".into());
        record.selection.strategy = Some("Read".into());
        let history = VecDeque::from([record.clone()]);
        let mut stage = Stage::default();
        stage.replay(record);
        let frame = compose((40, 13), Palette::plain(), &stage, &history, None);
        let lines = frame.lines.join("\n");
        assert!(!stage.moving());
        for part in [
            "HISTORY",
            "Model fixture/alpha",
            "Effort off",
            "Strategy Read",
        ] {
            assert!(lines.contains(part), "{lines}");
        }
    }

    #[test]
    fn a_renewal_gate_rolls_first_and_alone_when_it_keeps_the_draw() {
        // A gate that kept the draw is recorded as held, and still shown.
        let mut record = Record::new("pi", Event::Request, State::Held, Instrument::Reels);
        record.selection.model = Some("fixture/alpha".into());
        record.selection.effort = Some("low".into());
        assert!(presentable(&record) || record.dimensions.is_empty());
        record.dimensions.push(Reel {
            name: "renewal".into(),
            labels: vec!["keep".into(), "redraw".into()],
            selected: 0,
            weights: Some(vec![75, 25]),
            roll: Some(63),
            ..Reel::default()
        });
        let shown = exhibit(&record);
        assert!(shown.gate.is_some() && shown.strips.is_empty());
        let scene = Scene::observed(shown);
        assert_eq!(scene.len(), 1);
        let settled = scene
            .frame(
                (100, 30),
                Some(scene.stop()),
                "",
                Layout::Auto,
                Palette::plain(),
            )
            .lines
            .join("\n");
        assert!(settled.contains("63 > 25 · keeps"), "{settled}");
        assert!(settled.contains("fixture/alpha · low"), "{settled}");
        // A held record without a gate is not a draw to animate.
        let mut plain = record.clone();
        plain.dimensions.clear();
        assert!(!presentable(&plain));
        // A face that does not decide the recorded outcome is a plain reel.
        record.dimensions[0].roll = Some(10);
        let shown = exhibit(&record);
        assert!(shown.gate.is_none() && shown.strips.len() == 1);
    }

    #[test]
    fn a_recorded_walk_step_is_shown_only_when_it_led_to_the_selection() {
        let mut record = Record::new("pi", Event::Request, State::Requested, Instrument::Reels);
        record.selection.model = Some("fixture/m1".into());
        record.dimensions.push(Reel {
            name: "effort".into(),
            labels: ["low", "medium", "high", "xhigh"].map(String::from).into(),
            selected: 2,
            path: Some("R".into()),
            from: Some(1),
            ..Reel::default()
        });
        let shown = exhibit(&record);
        assert!(shown.board.is_none() && shown.strips.is_empty());
        let step = shown.walk.as_ref().unwrap();
        assert_eq!((step.from, step.up), (1, true));
        // Alone in the pane, it names the model it joins.
        assert_eq!(step.context.as_deref(), Some("fixture/m1"));
        let scene = Scene::observed(shown);
        let settled = scene
            .frame(
                (100, 30),
                Some(scene.stop()),
                "",
                Layout::Auto,
                Palette::plain(),
            )
            .lines
            .join("\n");
        assert!(settled.contains("high · up from medium · 1/2"), "{settled}");
        // A step that does not lead to the selection is the plain draw.
        for (path, from) in [
            ("L", Some(1)),
            ("R", Some(3)),
            ("RR", Some(1)),
            ("R", Some(9)),
        ] {
            record.dimensions[0].path = Some(path.into());
            record.dimensions[0].from = from;
            let shown = exhibit(&record);
            assert!(
                shown.walk.is_none() && shown.board.is_none(),
                "{path} {from:?}"
            );
            assert_eq!(shown.strips.len(), 1);
        }
        // A blocked step at an end stays, and says so.
        record.dimensions[0].selected = 3;
        record.dimensions[0].path = Some("R".into());
        record.dimensions[0].from = Some(3);
        let scene = Scene::observed(exhibit(&record));
        let settled = scene
            .frame(
                (100, 30),
                Some(scene.stop()),
                "",
                Layout::Auto,
                Palette::plain(),
            )
            .lines
            .join("\n");
        assert!(
            settled.contains("xhigh · stays at the top · 1/2"),
            "{settled}"
        );
    }

    #[test]
    fn a_recorded_galton_path_is_shown_only_when_it_decided_the_selection() {
        let mut record = Record::new("codex", Event::Request, State::Requested, Instrument::Reels);
        record.dimensions.push(Reel {
            roll: None,
            name: "effort".into(),
            labels: ["low", "medium", "high", "xhigh"].map(String::from).into(),
            selected: 2,
            weights: None,
            total: None,
            path: Some("RLR".into()),
            from: None,
            capsules: None,
        });
        let shown = exhibit(&record);
        let board = shown.board.as_ref().unwrap();
        assert_eq!(board.path, [true, false, true]);
        assert!(shown.strips.is_empty());
        let scene = Scene::observed(shown);
        let settled = scene
            .frame(
                (100, 30),
                Some(scene.stop()),
                "",
                Layout::Auto,
                Palette::plain(),
            )
            .lines
            .join("\n");
        assert!(settled.contains("high") && settled.contains("3 of 8 paths"));
        // A path that does not land on the selection is not presented as one.
        for path in ["RRR", "RL", "RXR"] {
            record.dimensions[0].path = Some(path.into());
            let shown = exhibit(&record);
            assert!(shown.board.is_none(), "{path}");
            assert_eq!(shown.strips.len(), 1);
        }
    }

    #[test]
    fn a_model_pool_leads_and_stays_in_view_without_drawing_again() {
        let mut record = Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
        let model = |weights: Option<Vec<u32>>, capsules: Option<Vec<u32>>| Reel {
            roll: None,
            name: "model".into(),
            labels: ["A", "B", "C"].map(String::from).into(),
            selected: 1,
            weights,
            total: Some(6),
            path: None,
            from: None,
            capsules,
        };
        record
            .dimensions
            .push(model(Some(vec![3, 1, 1]), Some(vec![3, 2, 1])));
        record.dimensions.push(Reel {
            roll: None,
            name: "effort".into(),
            labels: ["low", "high"].map(String::from).into(),
            selected: 0,
            weights: None,
            total: None,
            path: None,
            from: None,
            capsules: None,
        });
        let shown = exhibit(&record);
        assert!(matches!(&shown.lead, Some(Lead::Pool(pool)) if pool.left == [3, 1, 1]));
        // The model stays still beside the effort that depends on it.
        assert!(shown.strips[0].held && shown.strips[0].title == "MODEL");
        assert!(!shown.strips[1].held && shown.strips[1].follows.is_none());
        let scene = Scene::observed(shown);
        let at = |time: f64| {
            scene
                .frame((100, 30), Some(time), "", Layout::Auto, Palette::plain())
                .lines
                .join("\n")
        };
        assert!(at(0.2).contains("5 of 6 capsules") || at(0.2).contains("in the pool"));
        assert!(at(scene.stop()).contains("EFFORT"));
        // Weights alone are an independent draw, on a wheel.
        record.dimensions[0] = model(Some(vec![3, 2, 1]), None);
        assert!(matches!(exhibit(&record).lead, Some(Lead::Dial(_))));
        // A pool whose counts do not allow the draw is shown as the plain draw.
        for (left, full) in [
            (vec![3, 0, 1], vec![3, 2, 1]),
            (vec![4, 1, 1], vec![3, 2, 1]),
        ] {
            record.dimensions[0] = model(Some(left), Some(full));
            let shown = exhibit(&record);
            assert!(shown.lead.is_none());
            assert_eq!(shown.strips.len(), 2);
            assert!(!shown.strips[0].held);
        }
    }

    #[test]
    fn lanes_that_arrive_animate_and_leave_leave_no_stale_cells() {
        use super::super::vt::Terminal;
        let record = |session: &str, selected: usize, time_ms: u64| {
            let mut record =
                Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
            record.time_ms = time_ms;
            record.session = Some(session.into());
            record.selection.model = Some(format!("fixture/model-{selected}"));
            record.dimensions = vec![
                Reel {
                    name: "model".into(),
                    labels: vec!["alpha".into(), "a much longer model name 界".into()],
                    selected,
                    ..Reel::default()
                },
                Reel {
                    name: "effort".into(),
                    labels: ["low", "medium", "high"].map(String::from).into(),
                    selected: 1 + selected % 2,
                    path: Some(if selected % 2 == 0 { "R" } else { "L" }.into()),
                    from: Some(if selected % 2 == 0 { 0 } else { 2 }),
                    ..Reel::default()
                },
            ];
            record
        };
        for size in [(100, 24), (44, 12), (30, 10)] {
            for wide in [false, true] {
                let mut stage = Stage::default();
                let mut vt = Terminal::new(size.0, size.1);
                vt.ambiguous_wide = wide;
                vt.feed(super::super::ENTER);
                let mut previous: Option<Frame> = None;
                for tick in 0..60u64 {
                    // Sessions arrive, decide again, and one is overridden.
                    match tick {
                        0 => stage.observe(&record("one", 0, 1)),
                        8 => stage.observe(&record("two", 1, 2)),
                        16 => stage.observe(&record("three", 0, 3)),
                        30 => stage.observe(&record("one", 1, 4)),
                        44 => {
                            let mut over = record("two", 1, 5);
                            over.state = State::Overridden;
                            stage.observe(&over);
                        }
                        _ => {}
                    }
                    stage.advance();
                    let frame = compose(size, Palette::plain(), &stage, &VecDeque::new(), None);
                    vt.feed(&super::super::paint(previous.as_ref(), &frame));
                    let mut clean = Terminal::new(size.0, size.1);
                    clean.ambiguous_wide = wide;
                    clean.feed(super::super::ENTER);
                    clean.feed(&super::super::paint(None, &frame));
                    assert_eq!(vt.text(), clean.text(), "{size:?} wide={wide} tick {tick}");
                    previous = Some(frame);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn replay_keeps_live_decisions_and_labels_history_in_short_panes() {
        let mut stage = Stage::default();
        let mut record = Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
        record.session = Some("fixture".into());
        record.dimensions.push(Reel {
            name: "model".into(),
            labels: vec!["first".into(), "second".into()],
            selected: 0,
            ..Reel::default()
        });
        stage.offer(record.clone());
        stage.replay(record.clone());
        record.dimensions[0].selected = 1;
        stage.offer(record.clone());
        assert_eq!(
            stage.lanes[0].next.as_ref().unwrap().dimensions[0].selected,
            1
        );

        let frame = compose(
            (44, 8),
            Palette::plain(),
            &stage,
            &VecDeque::from([record]),
            Some(0),
        );
        assert!(frame.lines[0].contains("REPLAY"));
        assert!(frame.lines[1].contains("fixture"));
        assert!(frame.lines[7].contains("Pi set"));
        assert_eq!(
            stage.replay.as_ref().unwrap().record.dimensions[0].selected,
            0
        );
    }

    #[test]
    fn immediate_lanes_settle_the_latest_draw_and_clear_on_override() {
        let mut stage = Stage {
            no_animation: true,
            ..Stage::default()
        };
        let mut first = Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
        first.time_ms = 99;
        first.session = Some("one".into());
        first.dimensions.push(Reel {
            roll: None,
            name: "model".into(),
            labels: vec!["A".into(), "B".into()],
            selected: 0,
            weights: None,
            total: None,
            path: None,
            from: None,
            capsules: None,
        });
        stage.observe(&first);
        assert!(!stage.moving());
        first.dimensions[0].selected = 1;
        stage.observe(&first);
        assert!(stage.lanes[0].next.is_none());
        assert_eq!(stage.lanes[0].showing.record.dimensions[0].selected, 1);
        first.state = State::Overridden;
        first.time_ms = 100;
        stage.observe(&first);
        assert!(stage.lanes.is_empty());
        first.state = State::Configured;
        first.time_ms = 99;
        stage.observe(&first);
        assert!(stage.lanes.is_empty());
    }

    #[test]
    fn observer_frames_fit_narrow_panes_and_replay_the_recorded_index() {
        let mut reels = Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
        reels.session = Some("01a2301a-f070-769e-8218-9ad69b88b3fd".into());
        reels.selection.model = Some("provider/a-very-long-model-identifier-界".into());
        reels.dimensions = vec![
            Reel {
                roll: None,
                name: "model".into(),
                labels: vec!["alpha".into(), "a-very-long-model-identifier-界".into()],
                selected: 1,
                weights: None,
                total: None,
                path: None,
                from: None,
                capsules: None,
            },
            Reel {
                roll: None,
                name: "effort".into(),
                labels: vec!["low".into(), "high".into()],
                selected: 0,
                weights: None,
                total: None,
                path: None,
                from: None,
                capsules: None,
            },
        ];
        let mut wheel = Record::new("claude", Event::Recovery, State::Advised, Instrument::Wheel);
        wheel.dimensions = vec![Reel {
            roll: None,
            name: "recovery".into(),
            labels: vec!["Continue".into(), "Isolate".into(), "Rethink".into()],
            selected: 2,
            weights: Some(vec![3, 1, 1]),
            total: None,
            path: None,
            from: None,
            capsules: None,
        }];
        let exhibit = exhibit(&reels);
        assert_eq!(exhibit.strips[1].follows, Some(0));
        assert_eq!(exhibit.strips[0].selected, 1);

        let history = VecDeque::from(vec![reels.clone(), wheel.clone()]);
        let palette = Palette::plain();
        for lanes in 1..=LANES {
            let mut stage = Stage::default();
            for index in 0..lanes {
                let mut record = if index % 2 == 0 {
                    reels.clone()
                } else {
                    wheel.clone()
                };
                record.session = Some(format!("session-{index}"));
                stage.offer(record);
            }
            assert_eq!(stage.lanes.len(), lanes);
            for settled in [false, true] {
                if settled {
                    for lane in &mut stage.lanes {
                        lane.showing.start = Instant::now() - Duration::from_secs(30);
                    }
                }
                for columns in (1..200).step_by(if lanes == 1 { 1 } else { 7 }) {
                    for rows in 1..32 {
                        for cursor in [None, Some(1)] {
                            let frame = compose((columns, rows), palette, &stage, &history, cursor);
                            assert_eq!(frame.lines.len(), usize::from(rows));
                            for line in &frame.lines {
                                assert!(line.width() < usize::from(columns).max(1), "{line}");
                            }
                        }
                    }
                }
            }
        }

        // A session's newer draw waits behind its lane, and a full stage
        // retires the lane that settled longest ago.
        let mut stage = Stage::default();
        for index in 0..LANES {
            let mut record = reels.clone();
            record.session = Some(format!("s{index}"));
            stage.offer(record);
        }
        let mut again = reels.clone();
        again.session = Some("s2".into());
        stage.offer(again);
        assert_eq!(stage.lanes.len(), LANES);
        assert!(stage.lanes[2].next.is_some());
        stage.lanes[1].showing.start = Instant::now() - Duration::from_secs(30);
        let mut fresh = wheel.clone();
        fresh.session = Some("new".into());
        stage.offer(fresh);
        let sessions = stage
            .lanes
            .iter()
            .map(|lane| lane.session.clone().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(sessions, ["s0", "s2", "s3", "new"]);

        // Focus moves by lane and keeps its lane in view when space is short.
        stage.cycle(true);
        assert_eq!(stage.focused_index(), Some(3));
        stage.cycle(true);
        assert_eq!(stage.focused_index(), Some(0));
        let shown = stage.shown(2);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].session.as_deref(), Some("s0"));
        assert_eq!(shown[1].session.as_deref(), Some("new"));
        stage.cycle(false);
        assert_eq!(stage.focused_index(), Some(3));
    }
}
