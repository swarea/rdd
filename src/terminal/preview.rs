//! `rdd presentation --preview`: each instrument and composition, played
//! with the current presentation preferences. The decisions are fixed
//! examples on made-up candidates, composed exactly as `rdd watch` composes
//! recorded ones. Nothing is drawn, started, or recorded.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use serde_json::json;

use super::Exhibit;
use super::scene::Scene;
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
            "PREVIEW / REELS",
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
            "PREVIEW / MODEL POOL",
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
            "PREVIEW / WEIGHTED MODEL",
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
            "PREVIEW / HELD MODEL",
            base(
                json!([{"name": "effort", "labels": efforts, "selected": 2, "path": "LRR"}]),
                json!({"model": "Merlin", "effort": "High"}),
            ),
        ),
        (
            "PREVIEW / EFFORT WALK",
            base(
                json!([
                    {"name": "effort", "labels": efforts, "selected": 2, "path": "R", "from": 1},
                    {"name": "strategy", "labels": strategies, "selected": 0},
                ]),
                json!({"model": "Merlin", "effort": "High", "strategy": "Direct"}),
            ),
        ),
        (
            "PREVIEW / RENEWAL",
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
            "PREVIEW / DECK",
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
            "PREVIEW / STRATEGY POOL",
            base(
                json!([
                    {"name": "pool", "labels": ["Test first", "Sketch", "Pair"], "selected": 1,
                     "weights": [2, 2, 1], "capsules": [3, 2, 1], "total": 6},
                ]),
                json!({"model": "Kestrel", "effort": "Medium", "strategy": "Sketch"}),
            ),
        ),
        (
            "PREVIEW / RECOVERY",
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
    ];
    examples
        .into_iter()
        .map(|(title, value)| (title, super::watch::exhibit(&record(value))))
        .collect()
}

/// Play every example in turn on one screen. Enter or Space moves to the
/// next; Esc or q stops.
pub fn play() -> io::Result<i32> {
    if !super::available() {
        return Err(crate::agent::invalid(
            "rdd presentation --preview needs an interactive terminal",
        ));
    }
    let preferences = super::Preferences::load()?;
    let speed = preferences.speed.factor();
    // How long each settled example stays before the next one.
    let dwell = preferences
        .settle_ms
        .map_or(1.2, |ms| f64::from(ms) / 1000.0)
        .max(0.6);
    let interrupts = Interrupts::new()?;
    let mut screen = super::Screen::enter(preferences.prepare())?;
    interrupts.exit_when_stuck(Duration::from_millis(500));
    for (title, exhibit) in examples() {
        let scene = Scene::new(exhibit);
        let start = Instant::now();
        loop {
            if let Some(status) = interrupts.status() {
                return Ok(i32::from(status));
            }
            let elapsed = start.elapsed().as_secs_f64() * speed;
            // With animation off, each example is shown settled.
            let time = if preferences.speed == super::Speed::Off {
                scene.stop()
            } else {
                elapsed.min(scene.stop())
            };
            if elapsed >= scene.stop() + dwell * speed {
                break;
            }
            let frame = scene.frame(
                screen.size,
                Some(time),
                title,
                super::Layout::Auto,
                screen.palette,
            );
            screen.render(frame)?;
            if !event::poll(super::FRAME_INTERVAL)? {
                continue;
            }
            match event::read()? {
                Event::Resize(_, _) => screen.resize()?,
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => return Ok(130),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(130);
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => break,
                    _ => {}
                },
                _ => {}
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::super::view::Palette;
    use super::*;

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
