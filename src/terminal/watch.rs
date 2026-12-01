//! A live surface for decisions that integrations have already committed.
//!
//! The observer never samples. It replays each recorded outcome through
//! the instrument that presents it, and a backlog collapses to the newest
//! fresh draw because the agents never wait for this display.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use super::scene::Scene;
use super::view::{Frame, Palette, clip};
use super::{Dial, Exhibit, FRAME_INTERVAL, IDLE_POLL, Layout, Screen, Strip};
use crate::interrupt::Interrupts;
use crate::journal::{Follower, Instrument, Record};
use crate::sample::Dimension;

const HISTORY: usize = 200;
// Leave a settled outcome readable before the next replay replaces it.
const DWELL: f64 = 1.5;

struct Showing {
    record: Record,
    scene: Scene,
    title: String,
    start: Instant,
}

impl Showing {
    fn new(record: Record) -> Self {
        Self {
            scene: Scene::observed(exhibit(&record)),
            title: format!(
                "{} {}",
                record.host.to_uppercase(),
                record.event.label().to_uppercase()
            ),
            record,
            start: Instant::now(),
        }
    }

    fn elapsed(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn moving(&self) -> bool {
        self.elapsed() < self.scene.stop()
    }
}

pub fn watch(interrupts: &Interrupts) -> io::Result<i32> {
    let (mut follower, recent) = Follower::open(HISTORY);
    let mut history = recent.into_iter().rev().collect::<VecDeque<_>>();
    let mut screen = Screen::enter()?;
    interrupts.exit_when_stuck(Duration::from_millis(500));
    let mut showing: Option<Showing> = None;
    let mut pending: Option<Record> = None;
    let mut cursor: Option<usize> = None;
    loop {
        // A closed pane hangs up the terminal. Stop before polling its input.
        if interrupts.status().is_some() || super::platform::size().is_err() {
            return Ok(0);
        }
        for record in follower.poll() {
            if presentable(&record) {
                pending = Some(record.clone());
            }
            history.push_front(record);
            history.truncate(HISTORY);
            cursor = cursor.map(|index| (index + 1).min(HISTORY - 1));
        }
        if showing
            .as_ref()
            .is_none_or(|current| current.elapsed() >= current.scene.stop() + DWELL)
            && let Some(record) = pending.take()
        {
            showing = Some(Showing::new(record));
        }

        screen.render(compose(
            screen.size,
            screen.palette,
            showing.as_ref(),
            &history,
            cursor,
        ))?;

        let moving = showing.as_ref().is_some_and(Showing::moving);
        let ready = match event::poll(if moving { FRAME_INTERVAL } else { IDLE_POLL }) {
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
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(record) = cursor
                        .and_then(|index| history.get(index))
                        .filter(|record| presentable(record))
                    {
                        // Inspect an earlier decision. Replay never draws again.
                        showing = Some(Showing::new(record.clone()));
                        cursor = None;
                    } else if let Some(current) =
                        showing.as_mut().filter(|current| current.moving())
                    {
                        current.start =
                            Instant::now() - Duration::from_secs_f64(current.scene.stop());
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Only fresh stochastic outcomes animate. Held and overridden settings did
/// not come from a new draw.
fn presentable(record: &Record) -> bool {
    record.state.drawn() && !record.dimensions.is_empty()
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
    match record.instrument {
        Instrument::Wheel => {
            let wheel = &record.dimensions[0];
            Exhibit {
                strips: Vec::new(),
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
            let kinds = record
                .dimensions
                .iter()
                .map(|item| dimension(&item.name))
                .collect::<Vec<_>>();
            let strips = record
                .dimensions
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
            Exhibit { strips, dial: None }
        }
    }
}

/// One line describing a decision for history and plain output.
pub fn summary(record: &Record) -> String {
    let selection = &record.selection;
    let model = match (&selection.provider, &selection.model) {
        (Some(provider), Some(model)) if !model.starts_with(&format!("{provider}/")) => {
            Some(format!("{provider}/{model}"))
        }
        (_, model) => model.clone(),
    };
    let parts = [
        selection.agent.clone(),
        model,
        selection.effort.clone(),
        selection.strategy.clone(),
        selection.outcome.clone(),
    ];
    let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    if text.is_empty() {
        "native settings".to_owned()
    } else {
        text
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
        format!("↳{short}")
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

fn compose(
    (columns, rows): (u16, u16),
    palette: Palette,
    showing: Option<&Showing>,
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
    let count = format!("{} recent", history.len());
    let heading = "RDD / WATCH";
    lines[0] = if width >= heading.len() + count.len() + 2 {
        format!(
            "{}{}{}",
            palette.bold(heading),
            " ".repeat(width - heading.len() - count.len()),
            palette.dim(&count)
        )
    } else {
        palette.bold(&clip(heading, width))
    };

    let shown = if rows >= 10 {
        history.len().min((rows / 3).max(3))
    } else {
        0
    };
    let stage = rows.saturating_sub(1 + usize::from(shown > 0) + shown);
    if let Some(current) = showing {
        let frame = current.scene.frame(
            (columns, stage as u16),
            Some(current.elapsed()),
            &current.title,
            Layout::Auto,
            palette,
        );
        let caption = format!(
            "{} · {}",
            session(&current.record),
            current.record.state.label()
        );
        let pad = " ".repeat(usize::from(frame.left));
        let top = 1 + usize::from(frame.top);
        let below = top + frame.lines.len();
        for (index, text) in frame.lines.into_iter().enumerate() {
            lines[top + index] = format!("{pad}{text}");
        }
        // The stage spans rows 1..=stage. Name the session under the instrument.
        if below <= stage {
            lines[below] = format!("{pad}{}", palette.dim(&clip(&caption, width)));
        }
    } else if stage >= 1 {
        let note = if history.is_empty() {
            "Waiting for decisions from integrated agents"
        } else {
            "Waiting for the next draw"
        };
        lines[1 + stage / 2] = palette.dim(&super::view::center(note, width));
    }

    if shown > 0 {
        let start = rows - shown;
        lines[start - 1] = palette.dim(&"─".repeat(width));
        let now = crate::journal::now_ms();
        let offset = cursor.map_or(0, |index| index.saturating_sub(shown - 1));
        for (row, (index, record)) in history
            .iter()
            .enumerate()
            .skip(offset)
            .take(shown)
            .enumerate()
        {
            let text = clip(&line(record, now), width);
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
    fn observer_frames_fit_narrow_panes_and_replay_the_recorded_index() {
        let mut reels = Record::new("pi", Event::Request, State::Configured, Instrument::Reels);
        reels.session = Some("01a2301a-f070-769e-8218-9ad69b88b3fd".into());
        reels.selection.model = Some("provider/a-very-long-model-identifier-界".into());
        reels.dimensions = vec![
            Reel {
                name: "model".into(),
                labels: vec!["alpha".into(), "a-very-long-model-identifier-界".into()],
                selected: 1,
                weights: None,
            },
            Reel {
                name: "effort".into(),
                labels: vec!["low".into(), "high".into()],
                selected: 0,
                weights: None,
            },
        ];
        let mut wheel = Record::new("claude", Event::Recovery, State::Advised, Instrument::Wheel);
        wheel.dimensions = vec![Reel {
            name: "recovery".into(),
            labels: vec!["Continue".into(), "Isolate".into(), "Rethink".into()],
            selected: 2,
            weights: Some(vec![3, 1, 1]),
        }];
        let exhibit = exhibit(&reels);
        assert_eq!(exhibit.strips[1].follows, Some(0));
        assert_eq!(exhibit.strips[0].selected, 1);

        let history = VecDeque::from(vec![reels.clone(), wheel.clone()]);
        let palette = Palette { color: false };
        for record in [reels, wheel] {
            let mut showing = Showing::new(record);
            for settled in [false, true] {
                if settled {
                    showing.start = Instant::now() - Duration::from_secs(30);
                }
                for columns in 1..90 {
                    for rows in 1..32 {
                        for cursor in [None, Some(1)] {
                            let frame =
                                compose((columns, rows), palette, Some(&showing), &history, cursor);
                            assert_eq!(frame.lines.len(), usize::from(rows));
                            for line in &frame.lines {
                                assert!(line.width() < usize::from(columns).max(1), "{line}");
                            }
                        }
                    }
                }
            }
        }
    }
}
