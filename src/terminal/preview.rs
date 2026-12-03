//! `rdd presentation --preview`: each instrument and composition, played
//! with the current presentation preferences. The decisions are fixed
//! examples on made-up candidates, composed exactly as `rdd watch` composes
//! recorded ones. Nothing is drawn, started, or recorded.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use serde_json::json;

use super::scene::Scene;
use super::view::{Frame, Palette, clip, glyphs};
use super::{Exhibit, Layout, Speed};
use crate::interrupt::Interrupts;
use crate::journal::Record;

/// The examples, each with the caption shown while it plays.
pub fn examples() -> Vec<(&'static str, Exhibit)> {
    let record = |value: serde_json::Value| -> Record {
        serde_json::from_value(value).expect("the examples are valid records")
    };
    let base = |dimensions: serde_json::Value, selection: serde_json::Value| {
        json!({
            "v": 1, "time_ms": 0, "host": "preview", "event": "request",
            "state": "requested", "instrument": "reels",
            "dimensions": dimensions, "selection": selection,
        })
    };
    let efforts = json!(["Low", "Medium", "High", "Max"]);
    let strategies = json!([
        "Direct", "Explore", "Minimal", "Rethink", "Creative", "Careful"
    ]);
    let models = json!(["Kestrel", "Lark", "Merlin"]);
    let examples = [
        (
            "REELS",
            base(
                json!([
                    {"name": "model", "labels": models, "selected": 2},
                    {"name": "effort", "labels": efforts, "selected": 1},
                    {"name": "strategy", "labels": strategies, "selected": 3},
                ]),
                json!({"model": "Merlin", "effort": "Medium", "strategy": "Rethink"}),
            ),
        ),
        (
            "MODEL POOL",
            base(
                json!([
                    {"name": "model", "labels": models, "selected": 0,
                     "weights": [2, 2, 1], "capsules": [3, 2, 1], "total": 6},
                    {"name": "effort", "labels": efforts, "selected": 2, "path": "RRL"},
                    {"name": "strategy", "labels": strategies, "selected": 1},
                ]),
                json!({"model": "Kestrel", "effort": "High", "strategy": "Explore"}),
            ),
        ),
        (
            "WEIGHTED MODEL",
            base(
                json!([
                    {"name": "model", "labels": models, "selected": 1,
                     "weights": [3, 2, 1], "total": 6},
                    {"name": "effort", "labels": efforts, "selected": 0},
                ]),
                json!({"model": "Lark", "effort": "Low"}),
            ),
        ),
        (
            "HELD MODEL",
            base(
                json!([{"name": "effort", "labels": efforts, "selected": 2, "path": "LRR"}]),
                json!({"model": "Merlin", "effort": "High"}),
            ),
        ),
        (
            "EFFORT WALK",
            base(
                json!([
                    {"name": "effort", "labels": efforts, "selected": 2, "path": "R", "from": 1},
                    {"name": "strategy", "labels": strategies, "selected": 0},
                ]),
                json!({"model": "Merlin", "effort": "High", "strategy": "Direct"}),
            ),
        ),
        (
            "RENEWAL",
            base(
                json!([
                    {"name": "renewal", "labels": ["keep", "redraw"], "selected": 1,
                     "weights": [75, 25], "roll": 18},
                    {"name": "model", "labels": models, "selected": 0},
                    {"name": "effort", "labels": efforts, "selected": 1, "path": "L", "from": 2},
                ]),
                json!({"model": "Kestrel", "effort": "Medium"}),
            ),
        ),
        (
            "DECK",
            base(
                json!([
                    {"name": "model", "labels": models, "selected": 1},
                    {"name": "effort", "labels": efforts, "selected": 3},
                    {"name": "deck", "labels": ["Direct", "Minimal", "Careful"],
                     "selected": 2, "total": 6},
                ]),
                json!({"model": "Lark", "effort": "Max", "strategy": "Careful"}),
            ),
        ),
        (
            "STRATEGY POOL",
            base(
                json!([
                    {"name": "pool", "labels": ["Test first", "Sketch", "Pair"], "selected": 1,
                     "weights": [2, 2, 1], "capsules": [3, 2, 1], "total": 6},
                ]),
                json!({"model": "Kestrel", "effort": "Medium", "strategy": "Sketch"}),
            ),
        ),
        (
            "WALK TRACK",
            base(
                json!([{"name":"effort","labels":["Low","Mid","High","Max"],"selected":2,
                        "path":"R","from":1}]),
                json!({"model":"Merlin","effort":"High"}),
            ),
        ),
        (
            "LAST CARD",
            base(
                json!([{"name":"deck", "labels":["Test First"], "selected":0,"total":6}]),
                json!({"model":"Merlin","effort":"Low","strategy":"Test First"}),
            ),
        ),
        (
            "FULL DECK",
            base(
                json!([{"name":"deck", "labels":strategies, "selected":4,"total":6}]),
                json!({"model":"Merlin","effort":"Low","strategy":"Creative"}),
            ),
        ),
        (
            "BOUNDARY STAY",
            base(
                json!([{"name":"effort","labels":efforts,"selected":3,"path":"R","from":3}]),
                json!({"model":"Merlin","effort":"Max"}),
            ),
        ),
        (
            "RENEWAL KEEP",
            base(
                json!([{"name":"renewal","labels":["keep","redraw"],"selected":0,
                        "weights":[75,25],"roll":72}]),
                json!({"model":"Merlin","effort":"Max"}),
            ),
        ),
        (
            "RENEWAL WALK AND DECK",
            base(
                json!([
                    {"name":"renewal","labels":["keep","redraw"],"selected":1,
                     "weights":[75,25],"roll":18},
                    {"name":"model","labels":models,"selected":2},
                    {"name":"effort","labels":efforts,"selected":2,"path":"L","from":3},
                    {"name":"deck","labels":["Minimal","Careful"],"selected":0,"total":6},
                ]),
                json!({"model":"Merlin","effort":"High","strategy":"Minimal"}),
            ),
        ),
        (
            "RECOVERY",
            json!({
                "v": 1, "time_ms": 0, "host": "preview", "event": "recovery",
                "state": "advised", "instrument": "wheel",
                "roll": {"faces": 100, "values": [37], "threshold": 50},
                "dimensions": [{"name": "recovery",
                    "labels": ["Isolate", "Trace", "Reconsider", "Continue"],
                    "selected": 1, "weights": [4, 3, 2, 1]}],
                "selection": {"outcome": "Trace"},
            }),
        ),
        (
            "DICE",
            json!({
                "v": 1, "time_ms": 0, "host": "preview", "event": "request",
                "state": "configured", "instrument": "dice",
                "roll": {"faces": 6, "values": [2, 5]}
            }),
        ),
    ];
    examples
        .into_iter()
        .map(|(title, value)| (title, super::watch::exhibit(&record(value))))
        .collect()
}

/// Open the interactive gallery, or play it through once in tour mode.
pub fn play(tour: bool, example: Option<&str>) -> io::Result<i32> {
    let examples = examples();
    let names: Vec<String> = examples
        .iter()
        .map(|(title, _)| title.replace(' ', "-").to_lowercase())
        .collect();
    let mut index = match example {
        Some(name) => names
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                crate::agent::invalid(format!(
                    "unknown preview example {name:?}; choose one of {}",
                    names.join(", ")
                ))
            })?,
        None => 0,
    };
    if !super::available() {
        return Err(crate::agent::invalid(
            "rdd presentation --preview needs an interactive terminal",
        ));
    }
    let preferences = super::Preferences::load()?;
    let speed = preferences.speed.factor();
    let animated = preferences.speed != Speed::Off;
    let dwell = preferences
        .settle_ms
        .map_or(1.2, |ms| f64::from(ms) / 1000.0)
        .max(0.6);
    let interrupts = Interrupts::new()?;
    let mut screen = super::Screen::enter(preferences.prepare())?;
    interrupts.exit_when_stuck(Duration::from_millis(500));

    let gallery: Vec<_> = examples
        .into_iter()
        .map(|(title, exhibit)| (title, Scene::observed(exhibit)))
        .collect();
    let mut start = Instant::now();
    let mut skipped = false;
    let mut settle_at = None;
    loop {
        if let Some(status) = interrupts.status() {
            return Ok(i32::from(status));
        }
        let (title, scene) = &gallery[index];
        let elapsed = start.elapsed().as_secs_f64() * speed;
        let settled = !animated || skipped || elapsed >= scene.stop();
        let time = if settled { scene.stop() } else { elapsed };
        if settled {
            let since = settle_at.get_or_insert_with(Instant::now);
            if tour && since.elapsed().as_secs_f64() >= dwell {
                index += 1;
                if index == gallery.len() {
                    return Ok(0);
                }
                start = Instant::now();
                skipped = false;
                settle_at = None;
                continue;
            }
        }
        screen.render(gallery_frame(
            screen.size,
            scene,
            time,
            (title, index, gallery.len()),
            (settled, animated),
            screen.palette,
        ))?;
        let interval = if settled {
            super::IDLE_POLL
        } else {
            super::FRAME_INTERVAL
        };
        match event::poll(interval) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        match event::read()? {
            Event::Resize(_, _) => screen.resize()?,
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => return Ok(0),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(130);
                    }
                    KeyCode::Left | KeyCode::Up => {
                        index = (index + gallery.len() - 1) % gallery.len()
                    }
                    KeyCode::Right | KeyCode::Down => index = (index + 1) % gallery.len(),
                    KeyCode::Char('g') if std::ptr::eq(glyphs(), &super::view::UNICODE) => {
                        screen.palette.subcells = !screen.palette.subcells;
                        continue;
                    }
                    KeyCode::Enter | KeyCode::Char(' ') if animated && !settled => {
                        skipped = true;
                        continue;
                    }
                    KeyCode::Enter | KeyCode::Char(' ') if animated => {}
                    _ => continue,
                }
                start = Instant::now();
                skipped = false;
                settle_at = None;
            }
            _ => {}
        }
    }
}

fn gallery_frame(
    (columns, rows): (u16, u16),
    scene: &Scene,
    time: f64,
    (title, index, count): (&str, usize, usize),
    (settled, animated): (bool, bool),
    palette: Palette,
) -> Frame {
    let width = usize::from(columns.saturating_sub(1));
    let mut lines = vec![String::new(); usize::from(rows)];
    if rows > 0 {
        lines[0] = palette.bold(&clip(&format!("{} / {count}   {title}", index + 1), width));
    }
    let footer = rows >= 5 && palette.hints;
    let frame = scene.frame(
        (columns, rows.saturating_sub(1 + u16::from(footer))),
        Some(time),
        title,
        Layout::Auto,
        palette,
    );
    let pad = " ".repeat(usize::from(frame.left));
    for (line, text) in lines
        .iter_mut()
        .skip(1 + usize::from(frame.top))
        .zip(frame.lines)
    {
        *line = format!("{pad}{text}");
    }
    if footer {
        let separator = glyphs().separator;
        let hint = if animated {
            let action = if settled { "replay" } else { "settle" };
            format!("Arrows browse{separator}Enter {action}{separator}q quit")
        } else {
            format!("Arrows browse{separator}q quit")
        };
        let graphics = format!("{hint}{separator}g graphics");
        let hint = if std::ptr::eq(glyphs(), &super::view::UNICODE)
            && super::view::columns(&graphics) <= width
        {
            graphics
        } else if super::view::columns(&hint) <= width {
            hint
        } else if animated {
            let action = if settled { "replay" } else { "settle" };
            format!("Arrows  Enter {action}  q")
        } else {
            "Arrows browse  q quit".to_owned()
        };
        *lines.last_mut().unwrap() = palette.dim(&clip(&hint, width));
    }
    Frame {
        left: 0,
        top: 0,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::super::view::Palette;
    use super::*;

    #[test]
    fn a_renewed_composition_keeps_the_gate_result_with_the_landed_card() {
        let (_, example) = examples()
            .into_iter()
            .find(|(name, _)| *name == "RENEWAL WALK AND DECK")
            .unwrap();
        let scene = Scene::observed(example);
        let frame = scene.frame(
            (60, 15),
            Some(scene.stop()),
            "",
            Layout::Auto,
            Palette::plain(),
        );
        assert!(frame.lines[0].contains("18") && frame.lines[0].contains("redraws"));
        assert!(frame.lines.iter().any(|line| line.contains("Minimal")));
    }

    #[test]
    fn every_example_composes_and_settles_in_small_and_large_panes() {
        for (title, exhibit) in examples() {
            let scene = Scene::new(exhibit);
            assert!(scene.len() > 0, "{title}");
            for size in [(120, 30), (80, 24), (40, 12)] {
                for time in [None, Some(0.4), Some(scene.stop())] {
                    let frame = scene.frame(
                        size,
                        time,
                        title,
                        super::super::Layout::Auto,
                        Palette::plain(),
                    );
                    assert!(frame.lines.len() <= usize::from(size.1), "{title} {size:?}");
                }
            }
        }
    }
}
