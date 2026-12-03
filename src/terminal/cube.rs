//! The six faces of a die in orthographic projection.

use std::f64::consts::{PI, TAU};

use super::raster::{Ink, Marker, Raster};
use super::view::Palette;

pub const COLUMNS: usize = 13;
pub const ROWS: usize = 7;

struct Face {
    value: u16,
    center: [f64; 2],
    across: [f64; 2],
    down: [f64; 2],
    determinant: f64,
    ink: Ink,
}

impl Face {
    fn sample(&self, x: f64, y: f64, holes: bool) -> Option<Ink> {
        // Solve the projected basis for local coordinates on the square.
        let x = x - self.center[0];
        let y = y - self.center[1];
        let u = (x * self.down[1] - y * self.down[0]) / self.determinant;
        let v = (y * self.across[0] - x * self.across[1]) / self.determinant;
        if u.abs().max(v.abs()) > 1.0 {
            return None;
        }
        let pip = holes
            && pips(self.value).any(|(cx, cy)| (u - cx).powi(2) + (v - cy).powi(2) < 0.20 * 0.20);
        Some(if pip { Ink::Empty } else { self.ink })
    }
}

fn pips(value: u16) -> impl Iterator<Item = (f64, f64)> {
    super::dice::pip_grid(value)
        .filter(|&(_, on)| on)
        .map(|(i, _)| (0.58 * ((i % 3) as f64 - 1.0), 0.58 * ((i / 3) as f64 - 1.0)))
}

fn values(front: u16) -> [[u16; 2]; 3] {
    let mut side = (1..=3).filter(|&value| value != front.min(7 - front));
    let first = side.next().expect("two sides remain");
    let second = side.next().expect("two sides remain");
    [[first, 7 - first], [second, 7 - second], [front, 7 - front]]
}

pub fn draw(value: u16, phase: f64, index: usize, settled: bool, palette: Palette) -> Vec<String> {
    let remaining = (1.0 - phase).powi(2);
    let offset = 0.12 * (index % 2) as f64;
    let (sx, cx) = (-0.29 - TAU * (1.38 + offset) * remaining).sin_cos();
    let (sy, cy) = (-0.32 + TAU * (0.78 + offset) * remaining).sin_cos();
    let (sz, cz) = (-0.06 + TAU * (0.28 + offset) * remaining).sin_cos();
    // Basis vectors after rotation around X, Y, and the screen normal.
    let rotate = |x, y, z| {
        let (y, z) = (cx * y - sx * z, sx * y + cx * z);
        let (x, z) = (cy * x + sy * z, -sy * x + cy * z);
        [cz * x - sz * y, sz * x + cz * y, z]
    };
    let axes = [
        rotate(1.0, 0.0, 0.0),
        rotate(0.0, 1.0, 0.0),
        rotate(0.0, 0.0, 1.0),
    ];
    let values = values(value);
    let faces: Vec<_> = (0..3)
        .filter_map(|axis| {
            let normal = axes[axis];
            if normal[2].abs() < 0.001 {
                return None;
            }
            let sign = normal[2].signum();
            let across = axes[(axis + 1) % 3];
            let down = axes[(axis + 2) % 3];
            Some(Face {
                value: values[axis][usize::from(sign < 0.0)],
                center: [normal[0] * sign, normal[1] * sign],
                across: [across[0], across[1]],
                down: [down[0], down[1]],
                determinant: across[0] * down[1] - across[1] * down[0],
                ink: if settled && axis == 2 {
                    Ink::Result
                } else if normal[2].abs() >= 0.6 {
                    Ink::Surface
                } else {
                    Ink::Dim
                },
            })
        })
        .collect();
    let lift = 1.2 * (PI * (phase * 2.0).fract()).sin() * (1.0 - phase);
    let front = faces
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| left.determinant.abs().total_cmp(&right.determinant.abs()))
        .map_or(0, |(index, _)| index);
    let center_x = COLUMNS as f64 / 2.0;
    let center_y = ROWS as f64 + 0.65 - lift;
    let scale = 3.65;
    let mut raster = Raster::sample(COLUMNS, ROWS, Marker::Quadrant, |x, y| {
        let x = (x - center_x) / scale;
        let y = (y - center_y) / scale;
        faces
            .iter()
            .enumerate()
            .find_map(|(index, face)| face.sample(x, y, front != index))
            .unwrap_or_default()
    });
    // Keep the nearest face's pips crisp even where a 2×2 mask is coarse.
    let face = &faces[front];
    for (u, v) in pips(face.value) {
        let x = face.center[0] + u * face.across[0] + v * face.down[0];
        let y = face.center[1] + u * face.across[1] + v * face.down[1];
        let column = (center_x + scale * x).floor() as usize;
        let row = ((center_y + scale * y) / 2.0).floor() as usize;
        raster.label(
            column,
            row,
            '●',
            if settled { Ink::ResultPip } else { Ink::Pip },
        );
    }
    raster.lines(palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projected_die_keeps_each_value_on_a_distinct_face() {
        for front in 1..=6 {
            let values = values(front);
            assert_eq!(values[2][0], front);
            assert!(values.iter().all(|pair| pair.iter().sum::<u16>() == 7));
            let mut all = values.concat();
            all.sort_unstable();
            assert_eq!(all, [1, 2, 3, 4, 5, 6]);
            let landed = draw(front, 1.0, 0, true, Palette::plain()).join("");
            assert_eq!(landed.matches('●').count(), usize::from(front), "{landed}");
        }
        let shapes = (1..=6)
            .map(|value| draw(value, 1.0, 0, true, Palette::plain()))
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(shapes.len(), 6);
    }
}
