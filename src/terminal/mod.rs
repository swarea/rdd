mod platform;
mod view;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::interrupt::Interrupts;
use crate::sample::Selection;
use view::{Frame, Palette, Reel};

const FRAME_INTERVAL: Duration = Duration::from_millis(25);
const IDLE_POLL: Duration = Duration::from_millis(100);
const LATCH_HOLD: Duration = Duration::from_millis(125);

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

pub fn show(
    selections: &[Selection<'_>],
    catalog: &str,
    manual: bool,
    animated: bool,
    interrupts: &Interrupts,
) -> io::Result<Option<u8>> {
    let mut screen = match Screen::enter() {
        Ok(screen) => screen,
        // An automatic draw can still succeed on a terminal without VT support.
        Err(_) if !manual => return Ok(interrupts.status()),
        Err(error) => return Err(error),
    };
    let result = play(
        selections,
        catalog,
        manual,
        animated,
        &mut screen,
        interrupts,
    );
    drop(screen);
    result.map(|status| interrupts.status().or(status))
}

fn play(
    selections: &[Selection<'_>],
    catalog: &str,
    manual: bool,
    animated: bool,
    screen: &mut Screen,
    interrupts: &Interrupts,
) -> io::Result<Option<u8>> {
    let mut reels: Vec<Reel> = Vec::with_capacity(selections.len());
    for (index, selection) in selections.iter().enumerate() {
        let opens_after = reels
            .iter()
            .rev()
            .find(|previous| selection.dimension.depends_on(previous.dimension))
            .map(|previous| previous.motion.stop());
        reels.push(Reel::new(selection, index, opens_after));
    }
    let mut start = if manual { None } else { Some(Instant::now()) };
    let mut latched = None;

    loop {
        if let Some(status) = interrupts.status() {
            return Ok(Some(status));
        }
        let elapsed = start.map(|time| time.elapsed().as_secs_f64());
        if elapsed.is_some_and(|time| reels.iter().all(|reel| reel.motion.stopped(time))) {
            let since = latched.get_or_insert_with(Instant::now);
            if since.elapsed() >= LATCH_HOLD {
                return Ok(None);
            }
        }
        screen.render(&reels, elapsed, catalog)?;

        let interval = if start.is_some() {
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
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc => return Ok(Some(130)),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Some(130));
                }
                KeyCode::Char('q') if key.modifiers.is_empty() => return Ok(Some(130)),
                KeyCode::Enter | KeyCode::Char(' ') if key.modifiers.is_empty() => {
                    // In manual mode the first press starts the spin. The next
                    // press reveals the same draw immediately.
                    if start.is_some() || !animated {
                        return Ok(None);
                    }
                    start = Some(Instant::now());
                }
                _ => {}
            },
            _ => {}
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
    fn enter() -> io::Result<Self> {
        let size = platform::size()?;
        let color = env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
        let mut screen = Self {
            output: io::stderr().lock(),
            size,
            palette: Palette { color },
            previous: None,
            _mode: platform::Mode::enter()?,
        };
        screen.output.write_all(b"\x1b[?1049h\x1b[?25l")?;
        screen.output.flush()?;
        Ok(screen)
    }

    fn resize(&mut self) -> io::Result<()> {
        self.size = platform::size()?;
        self.previous = None;
        Ok(())
    }

    fn render(&mut self, reels: &[Reel], elapsed: Option<f64>, catalog: &str) -> io::Result<()> {
        let frame = view::frame(self.size, reels, elapsed, catalog, self.palette);
        if self.previous.as_ref() == Some(&frame) {
            return Ok(());
        }
        // Group writes into a single frame on terminals with synchronized output.
        let mut buffer = Vec::new();
        buffer.extend_from_slice(b"\x1b[?2026h");
        if self.previous.is_none() {
            buffer.extend_from_slice(b"\x1b[2J");
        }
        for (index, line) in frame.lines.iter().enumerate() {
            if self
                .previous
                .as_ref()
                .is_some_and(|old| old.lines.get(index) == Some(line))
            {
                continue;
            }
            write!(
                buffer,
                "\x1b[{};{}H{line}\x1b[K",
                usize::from(frame.top) + index + 1,
                frame.left + 1
            )?;
        }
        buffer.extend_from_slice(b"\x1b[?2026l");
        self.output.write_all(&buffer)?;
        self.output.flush()?;
        self.previous = Some(frame);
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.output.write_all(b"\x1b[?2026l\x1b[?1049l\x1b[?25h");
        let _ = self.output.flush();
    }
}
