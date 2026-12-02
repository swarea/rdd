//! A small virtual terminal for tests: it interprets the control sequences
//! the renderer writes and keeps the characters each cell shows, so a test
//! can compare what an incremental update leaves on screen with a clean
//! render of the same frame.

use unicode_width::UnicodeWidthChar;

pub struct Terminal {
    pub columns: usize,
    pub rows: usize,
    cells: Vec<Vec<String>>,
    row: usize,
    column: usize,
    autowrap: bool,
    /// The cursor sits past the last column, waiting to wrap.
    pending: bool,
    /// Draw East Asian ambiguous characters two cells wide, as consoles in
    /// a CJK locale do.
    pub ambiguous_wide: bool,
}

impl Terminal {
    pub fn new(columns: u16, rows: u16) -> Self {
        let (columns, rows) = (usize::from(columns), usize::from(rows));
        Self {
            columns,
            rows,
            cells: vec![vec![" ".to_owned(); columns]; rows],
            row: 0,
            column: 0,
            autowrap: true,
            pending: false,
            ambiguous_wide: false,
        }
    }

    /// The screen as text, one line per row, trailing spaces kept.
    pub fn text(&self) -> Vec<String> {
        self.cells.iter().map(|row| row.concat()).collect()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                match chars.next() {
                    Some('[') => {
                        let mut sequence = String::new();
                        for c in chars.by_ref() {
                            sequence.push(c);
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                        self.control(&sequence);
                    }
                    // An operating-system command runs to its terminator.
                    Some(']') => {
                        while let Some(c) = chars.next() {
                            if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            match c {
                '\r' => {
                    self.column = 0;
                    self.pending = false;
                }
                '\n' => self.row = (self.row + 1).min(self.rows - 1),
                c if c.is_control() => {}
                c => self.print(c),
            }
        }
    }

    fn print(&mut self, c: char) {
        let width = if self.ambiguous_wide {
            c.width_cjk()
        } else {
            c.width()
        }
        .unwrap_or(0);
        if width == 0 {
            // A combining mark joins the cell before it.
            if self.column > 0 {
                self.cells[self.row][self.column - 1].push(c);
            }
            return;
        }
        if self.pending || self.column + width > self.columns {
            if self.autowrap {
                self.column = 0;
                self.row = (self.row + 1).min(self.rows - 1);
            } else {
                self.column = self.columns - width;
            }
            self.pending = false;
        }
        self.cells[self.row][self.column] = c.to_string();
        if width == 2 {
            self.cells[self.row][self.column + 1] = String::new();
        }
        self.column += width;
        if self.column >= self.columns {
            self.column = self.columns - 1;
            self.pending = true;
        }
    }

    fn control(&mut self, sequence: &str) {
        let (body, last) = sequence.split_at(sequence.len() - 1);
        let numbers = |default: usize| -> Vec<usize> {
            body.trim_start_matches('?')
                .split(';')
                .map(|part| part.parse().unwrap_or(default))
                .collect()
        };
        self.pending = false;
        match last {
            "H" | "f" => {
                let n = numbers(1);
                self.row = n.first().copied().unwrap_or(1).clamp(1, self.rows) - 1;
                self.column = n.get(1).copied().unwrap_or(1).clamp(1, self.columns) - 1;
            }
            "K" => {
                let (from, to) = match numbers(0)[0] {
                    1 => (0, self.column + 1),
                    2 => (0, self.columns),
                    _ => (self.column, self.columns),
                };
                for cell in &mut self.cells[self.row][from..to.min(self.columns)] {
                    *cell = " ".to_owned();
                }
            }
            "J" if numbers(0)[0] == 2 => {
                for row in &mut self.cells {
                    row.fill(" ".to_owned());
                }
            }
            "h" | "l" if body == "?7" => self.autowrap = last == "h",
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_virtual_terminal_wraps_erases_and_keeps_wide_cells() {
        let mut vt = Terminal::new(6, 3);
        vt.feed("\x1b[1;5Habcd\x1b[3;1H가x\x1b[1;2H\x1b[K".as_bytes());
        // "abcd" at column 5 of 6 wraps its last two characters, and the
        // erase from column 2 then clears the first row.
        assert_eq!(vt.text(), ["      ", "cd    ", "가x   "]);
        let mut vt = Terminal::new(6, 2);
        vt.feed("\x1b[?7l\x1b[1;5Habcd".as_bytes());
        assert_eq!(vt.text(), ["    ad", "      "]);
    }
}
