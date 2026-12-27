//! The recording light, on cells of 2 px at 96 dpi.

use crate::{
    overlay::{fill, scale_preview},
    palette,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, RECT},
    Graphics::Gdi::HDC,
};

const CELL: i32 = 2;
/// The display, and the light with its glow, are this tall.
pub(super) const TALL: i32 = 18;
/// How far the largest glow reaches past the light, on every side.
pub(super) const GLOW: i32 = 4;

/// Paints blocks given in 96-dpi pixels from `(left, top)`. Neighbours always
/// meet, at every scale.
struct Grid {
    dc: HDC,
    left: i32,
    top: i32,
    dpi: i32,
}

impl Grid {
    fn block(&self, x: i32, y: i32, width: i32, height: i32, ink: COLORREF) {
        let at = |value| scale_preview(value, self.dpi);
        let area = RECT {
            left: self.left + at(x),
            top: self.top + at(y),
            right: self.left + at(x + width),
            bottom: self.top + at(y + height),
        };
        fill(self.dc, area, ink);
    }
}

/// A small light, for a state in Settings.
pub(super) const DOT: i32 = 10;

pub(super) fn draw_dot(dc: HDC, left: i32, top: i32, dpi: i32, ink: COLORREF) {
    let grid = Grid { dc, left, top, dpi };
    grid.block(CELL, 0, DOT - 2 * CELL, DOT, ink);
    grid.block(0, CELL, DOT, DOT - 2 * CELL, ink);
}

/// The recording light with a glow that grows with `level`, from 0 to 1.
pub(super) fn draw_light(
    dc: HDC,
    left: i32,
    top: i32,
    dpi: i32,
    ink: COLORREF,
    ground: COLORREF,
    level: f32,
) {
    let grid = Grid { dc, left, top, dpi };
    let halo = palette::blend(ground, ink, (38.0 * level).round() as u32);
    for row in 0..9 {
        for column in 0..9 {
            let distance = f32::hypot((column - 4) as f32, (row - 4) as f32);
            let ink = if distance < 2.5 {
                ink
            } else if distance < 2.5 + 2.0 * level {
                halo
            } else {
                continue;
            };
            grid.block(column * CELL, row * CELL, CELL, CELL, ink);
        }
    }
}
