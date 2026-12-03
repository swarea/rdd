mod capsules;
mod card;
mod cube;
mod dial;
mod dice;
mod galton;
mod platform;
mod preferences;
mod preview;
mod raster;
#[cfg(test)]
mod rendering_tests;
mod scene;
mod view;
#[cfg(test)]
mod vt;
mod walk;
mod watch;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::interrupt::Interrupts;
pub use capsules::Pool;
pub use card::Card;
pub use dial::Dial;
pub use dice::Roll;
pub use galton::Fall;
use preferences::{Preferences, Speed};
pub use preview::play as preview;
use scene::Scene;
pub use scene::{Exhibit, Lead, Strip};
use view::{Frame, Palette};
pub use walk::Step;
pub use watch::{Watch, watch};

const FRAME_INTERVAL: Duration = Duration::from_millis(25);
const IDLE_POLL: Duration = Duration::from_millis(100);
const LATCH_HOLD: Duration = Duration::from_millis(125);

/// Print where presentation preferences come from and what they are.
pub fn presentation() -> io::Result<i32> {
    let source = preferences::Source::find()?;
    let preferences = Preferences::read(&source)?;
    let origin = match &source {
        preferences::Source::Named(path) => format!("{} (RDD_PRESENTATION)", path.display()),
        preferences::Source::User(path) => path.display().to_string(),
        preferences::Source::Defaults(Some(path)) => {
            format!("defaults; no file at {}", path.display())
        }
        preferences::Source::Defaults(None) => "defaults".to_owned(),
    };
    let mut output = io::stdout().lock();
    writeln!(output, "{:<15} {origin}", "file")?;
    for (name, value) in preferences.describe() {
        writeln!(output, "{name:<15} {value}")?;
    }
    Ok(0)
}

pub fn available() -> bool {
    let screen_supported = match env::var("TERM").as_deref() {
        Ok("dumb" | "unknown" | "linux" | "ansi" | "ansi-mono" | "cons25") => false,
        Ok(term) => !term.starts_with("vt"),
        Err(_) => cfg!(windows),
    };
    screen_supported
        && io::stdin().is_terminal()
        && io::stderr().is_terminal()
        && platform::foreground()
}

pub fn guidance_fits(guidance: &str) -> bool {
    platform::size().map_or(true, |(columns, rows)| {
        // Four result lines, one separator, and room for the shell prompt.
        let wrapped_lines = guidance.len().div_ceil(usize::from(columns.max(1)));
        rows as usize >= 6 + wrapped_lines
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Auto,
    Stacked,
    Focused,
}

impl Layout {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "auto" => Some(Self::Auto),
            "stacked" => Some(Self::Stacked),
            "focused" => Some(Self::Focused),
            _ => None,
        }
    }
}

pub struct Presentation {
    pub title: &'static str,
    pub manual: bool,
    pub animated: bool,
    pub attempts: u8,
    pub layout: Layout,
}

pub enum Outcome<T> {
    Accepted(T),
    Bypassed,
    Cancelled(u8),
}

pub fn show<T>(
    proposal: T,
    settings: Presentation,
    interrupts: &Interrupts,
    display: impl Fn(&T, u8) -> Exhibit,
    redraw: impl Fn(&T, u8) -> Option<T>,
) -> io::Result<Outcome<T>> {
    let preferences = Preferences::load()?;
    let animated = settings.animated && preferences.speed != Speed::Off;
    if !animated && !settings.manual {
        return Ok(interrupts
            .status()
            .map_or(Outcome::Accepted(proposal), Outcome::Cancelled));
    }
    let speed = preferences.speed.factor();
    let dwell = preferences
        .settle_ms
        .map_or(LATCH_HOLD, |ms| Duration::from_millis(u64::from(ms)));
    let mut screen = match Screen::enter(preferences.prepare()) {
        Ok(screen) => screen,
        Err(_) if !settings.manual => {
            return Ok(match interrupts.status() {
                Some(status) => Outcome::Cancelled(status),
                None => Outcome::Accepted(proposal),
            });
        }
        Err(error) => return Err(error),
    };

    interrupts.exit_when_stuck(Duration::from_millis(500));
    let mut proposal = proposal;
    let mut held = 0;
    let mut scene = Scene::new(display(&proposal, held));
    let mut attempt = 1;
    let mut notice = "";
    let mut scroll: usize = 0;
    let mut phase = if settings.manual {
        Phase::Ready
    } else {
        Phase::Motion(Instant::now())
    };

    loop {
        if let Some(status) = interrupts.status() {
            return Ok(Outcome::Cancelled(status));
        }
        if let Phase::Motion(start) = phase
            && start.elapsed().as_secs_f64() >= scene.stop() / speed + dwell.as_secs_f64()
        {
            if settings.manual {
                phase = Phase::Review;
            } else {
                return Ok(Outcome::Accepted(proposal));
            }
        }
        let frame = match phase {
            Phase::Review => scene.review(
                screen.size,
                attempt,
                settings.attempts,
                scroll,
                notice,
                screen.palette,
            ),
            Phase::Ready | Phase::Motion(_) => {
                let elapsed = match phase {
                    Phase::Motion(start) => Some(start.elapsed().as_secs_f64() * speed),
                    _ => None,
                };
                scene.frame(
                    screen.size,
                    elapsed,
                    settings.title,
                    settings.layout,
                    screen.palette,
                )
            }
        };
        screen.render(frame)?;

        let interval = if matches!(phase, Phase::Motion(_)) {
            FRAME_INTERVAL
        } else {
            IDLE_POLL
        };
        let ready = match event::poll(interval) {
            Ok(ready) => ready,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if interrupts.status().is_some() || !ready {
            continue;
        }
        match event::read()? {
            Event::Resize(_, _) => screen.resize()?,
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                let code = match key.code {
                    KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                    other => other,
                };
                let plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
                if code == KeyCode::Esc
                    || code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
                    || code == KeyCode::Char('q') && plain
                {
                    return Ok(Outcome::Cancelled(130));
                }
                if !plain {
                    continue;
                }
                if code == KeyCode::Char('b') && settings.manual {
                    return Ok(Outcome::Bypassed);
                }
                match (phase, code) {
                    (Phase::Ready, KeyCode::Enter | KeyCode::Char(' ')) => {
                        phase = Phase::begin(animated);
                    }
                    (Phase::Motion(_), KeyCode::Enter | KeyCode::Char(' ')) => {
                        if !settings.manual {
                            return Ok(Outcome::Accepted(proposal));
                        }
                        phase = Phase::Review;
                    }
                    (Phase::Review, KeyCode::Char('a')) => return Ok(Outcome::Accepted(proposal)),
                    (Phase::Review, KeyCode::Char('p')) => {
                        phase = Phase::begin(animated);
                        notice = "Same proposal";
                    }
                    (Phase::Review, KeyCode::Char('r')) => {
                        if attempt >= settings.attempts {
                            notice = "Draw limit reached";
                        } else if let Some(next) = redraw(&proposal, held) {
                            proposal = next;
                            scene = Scene::new(display(&proposal, held));
                            attempt += 1;
                            phase = Phase::begin(animated);
                            notice = "";
                        } else {
                            notice = "Release a hold to redraw";
                        }
                    }
                    (Phase::Review, KeyCode::Char(digit @ '1'..='4'))
                        if scene.selects(digit as u8 - b'1') =>
                    {
                        held ^= 1 << (digit as u8 - b'1');
                        scene = Scene::new(display(&proposal, held));
                        notice = "";
                    }
                    (Phase::Review, KeyCode::Up) => scroll = scroll.saturating_sub(1),
                    (Phase::Review, KeyCode::Down) => {
                        scroll = (scroll + 1).min(scene.len().saturating_sub(1))
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Ready,
    Motion(Instant),
    Review,
}

impl Phase {
    fn begin(animated: bool) -> Self {
        if animated {
            Self::Motion(Instant::now())
        } else {
            Self::Review
        }
    }
}

struct Screen {
    output: io::StderrLock<'static>,
    size: (u16, u16),
    palette: Palette,
    previous: Option<Frame>,
    _mode: platform::Mode,
}

impl Screen {
    fn enter(palette: Palette) -> io::Result<Self> {
        let size = platform::size()?;
        let mut screen = Self {
            output: io::stderr().lock(),
            size,
            palette,
            previous: None,
            _mode: platform::Mode::enter()?,
        };
        screen.output.write_all(ENTER)?;
        #[cfg(unix)]
        screen.output.write_all(b"\x1b[?2004h")?;
        screen.output.flush()?;
        Ok(screen)
    }

    fn resize(&mut self) -> io::Result<()> {
        self.size = platform::size()?;
        self.previous = None;
        Ok(())
    }

    fn render(&mut self, frame: Frame) -> io::Result<()> {
        if self.previous.as_ref() == Some(&frame) {
            return Ok(());
        }
        self.output
            .write_all(&paint(self.previous.as_ref(), &frame))?;
        self.output.flush()?;
        self.previous = Some(frame);
        Ok(())
    }
}

/// The alternate screen, no cursor, and no autowrap: a line that reaches the
/// last column, or that a terminal draws wider than measured, must not spill
/// into the next row, where an incremental update would leave it behind.
const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?7l";

/// The bytes that turn a screen showing `previous` into one showing `frame`.
///
/// Without a previous frame the screen is cleared. Otherwise only rows that
/// differ are written: a row the new frame no longer uses is erased, and a
/// row whose content or position changed is erased whole before it is
/// written, so nothing of the previous frame survives beside or after it.
/// The whole update is one synchronized frame on terminals that support it.
fn paint(previous: Option<&Frame>, frame: &Frame) -> Vec<u8> {
    use std::fmt::Write as _;
    let rows = |frame: &Frame| {
        let top = usize::from(frame.top);
        top..top + frame.lines.len()
    };
    let mut out = String::from("\x1b[?2026h");
    match previous {
        None => out.push_str("\x1b[H\x1b[2J"),
        Some(old) => {
            for row in rows(old).filter(|row| !rows(frame).contains(row)) {
                let _ = write!(out, "\x1b[{};1H\x1b[2K", row + 1);
            }
        }
    }
    for (index, line) in frame.lines.iter().enumerate() {
        let row = usize::from(frame.top) + index;
        let unchanged = previous.is_some_and(|old| {
            old.left == frame.left
                && rows(old).contains(&row)
                && old.lines.get(row - usize::from(old.top)) == Some(line)
        });
        if unchanged {
            continue;
        }
        let _ = write!(
            out,
            "\x1b[{row};1H\x1b[2K\x1b[{row};{left}H{line}",
            row = row + 1,
            left = usize::from(frame.left) + 1
        );
    }
    out.push_str("\x1b[?2026l");
    out.into_bytes()
}

impl Drop for Screen {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = self.output.write_all(b"\x1b[?2004l");
        let _ = self
            .output
            .write_all(b"\x1b[0m\x1b[?2026l\x1b[?7h\x1b[?1049l\x1b[?25h");
        let _ = self.output.flush();
    }
}
