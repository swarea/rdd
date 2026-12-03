//! Sample geometry in the physical aspect of a terminal cell. One glyph
//! has one foreground, so the highest-priority covered ink owns that cell.
use super::view::Palette;

#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Ink {
    #[default]
    Empty,
    Dim,
    Surface,
    Motion,
    Result,
    Pip,
    ResultPip,
}

impl Ink {
    fn draw(self, palette: Palette, text: &str) -> String {
        match self {
            Self::Empty | Self::Surface => text.to_owned(),
            Self::Dim => palette.dim(text),
            Self::Motion => palette.moving(text),
            Self::Result => palette.result(text),
            Self::Pip => palette.aperture(text, false, true),
            Self::ResultPip => palette.aperture(text, true, true),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Marker {
    Braille,
    Quadrant,
}

impl Marker {
    fn rows(self) -> usize {
        match self {
            Self::Braille => 4,
            Self::Quadrant => 2,
        }
    }

    fn encode(self, mask: u8) -> char {
        if mask == 0 {
            return ' ';
        }
        match self {
            Self::Braille => {
                // Unicode numbers the left column 1,2,3,7 and the right
                // column 4,5,6,8, while the sampler visits rows.
                let bits = [1, 8, 2, 16, 4, 32, 64, 128];
                let code: u32 = bits
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, bit)| (mask & (1 << i) != 0).then_some(bit))
                    .sum();
                char::from_u32(0x2800 + code).expect("a Braille pattern")
            }
            Self::Quadrant => [
                ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
            ][usize::from(mask)],
        }
    }
}

pub struct Raster {
    width: usize,
    cells: Vec<(char, Ink)>,
}

impl Raster {
    pub fn sample(
        width: usize,
        height: usize,
        marker: Marker,
        mut geometry: impl FnMut(f64, f64) -> Ink,
    ) -> Self {
        let samples = marker.rows();
        let mut cells = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let mut mask = 0;
                let mut ink = Ink::Empty;
                for y in 0..samples {
                    for x in 0..2 {
                        let point = geometry(
                            column as f64 + (x as f64 + 0.5) / 2.0,
                            2.0 * (row as f64 + (y as f64 + 0.5) / samples as f64),
                        );
                        if point != Ink::Empty {
                            mask |= 1 << (y * 2 + x);
                            ink = ink.max(point);
                        }
                    }
                }
                cells.push((marker.encode(mask), ink));
            }
        }
        Self { width, cells }
    }

    /// Labels occupy whole cells and keep the terminal font and foreground.
    pub fn label(&mut self, column: usize, row: usize, text: char, ink: Ink) {
        self.cells[row * self.width + column] = (text, ink);
    }

    pub fn lines(&self, palette: Palette) -> Vec<String> {
        self.cells
            .chunks_exact(self.width)
            .map(|row| {
                let mut line = String::new();
                let mut text = String::new();
                for span in row.chunk_by(|left, right| left.1 == right.1) {
                    text.clear();
                    text.extend(span.iter().map(|(mark, _)| mark));
                    line.push_str(&span[0].1.draw(palette, &text));
                }
                line
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::columns;

    #[test]
    fn subcells_encode_orientation_and_collapse_to_one_terminal_column() {
        assert_eq!(Marker::Braille.encode(1 << 0), '⠁');
        assert_eq!(Marker::Braille.encode(1 << 7), '⢀');
        assert_eq!(Marker::Quadrant.encode(0b1100), '▄');
        assert_eq!(Marker::Quadrant.encode(0b1001), '▚');
        for marker in [Marker::Braille, Marker::Quadrant] {
            let raster = Raster::sample(7, 3, marker, |x, y| {
                if x + y < 5.0 {
                    Ink::Surface
                } else {
                    Ink::Empty
                }
            });
            let lines = raster.lines(Palette::plain());
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().all(|line| columns(line) == 7));
        }
    }
}
