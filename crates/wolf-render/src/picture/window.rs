//! Window pictures: a 3 x 3 cell image stretched to the window size.

use super::*;

/// Draws `texture` as a window picture of `size` at `(x, y)` (as Game.exe
/// does): cut into 3 x 3 pieces of a cell each, the middle and
/// the edges stretched along their side, the corners drawn last at the size
/// of a cell *even when they overlap*: a window shorter than two cells shows
/// both of its ornaments over each other, not the image squeezed.
///
/// The piece-to-position map is the row-major one, fitted against the native
/// 320 x 30 header of the UTF-8 3.x game's save menu. The edges are stretched, not
/// tiled: the Sample Games' `WindowBase.png` edge pieces carry a gradient
/// that the native frames spread over the whole side.
pub(super) fn draw_window(
    dest: &mut FrameBuffer,
    texture: &Texture,
    at: (i32, i32),
    size: (u32, u32),
    (paint, scale): (Paint, u32),
) {
    let (cw, ch) = (texture.width / 3, texture.height / 3);
    let (w, h) = size;
    if cw == 0 || ch == 0 || w == 0 || h == 0 {
        return;
    }
    let (x, y) = at;
    // A piece's size on the surface: a cell, `scale` times.
    let (dcw, dch) = (cw.saturating_mul(scale), ch.saturating_mul(scale));
    let piece = |column: u32, row: u32| Rect::new(column * cw, row * ch, cw, ch);
    let inner = (w.saturating_sub(2 * dcw), h.saturating_sub(2 * dch));
    let (left, top) = (x.saturating_add(to_i32(dcw)), y.saturating_add(to_i32(dch)));
    let right = x.saturating_add(to_i32(w.saturating_sub(dcw)));
    let bottom = y.saturating_add(to_i32(h.saturating_sub(dch)));
    let mut stretch = |src: Rect, at: (i32, i32), size: (u32, u32)| {
        draw_scaled(dest, texture, src, at.0, at.1, size, paint);
    };
    stretch(piece(1, 1), (left, top), inner);
    stretch(piece(1, 0), (left, y), (inner.0, dch));
    stretch(piece(1, 2), (left, bottom), (inner.0, dch));
    stretch(piece(0, 1), (x, top), (dcw, inner.1));
    stretch(piece(2, 1), (right, top), (dcw, inner.1));
    stretch(piece(0, 0), (x, y), (dcw, dch));
    stretch(piece(2, 0), (right, y), (dcw, dch));
    stretch(piece(0, 2), (x, bottom), (dcw, dch));
    stretch(piece(2, 2), (right, bottom), (dcw, dch));
}

/// Draws the `cell` of `texture` as a window of `size` with its top-left
/// at `(x, y)`, with `opacity` and `blend` (the choice window,
/// [`crate::dialog`]), its corners `scale` times the cell's.
pub(crate) fn draw_window_image(
    dest: &mut FrameBuffer,
    texture: &Texture,
    cell: Rect,
    at: (i32, i32),
    size: (u32, u32),
    (opacity, blend): (u8, BlendMode),
    scale: u32,
) {
    let paint = Paint {
        opacity,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend,
        pma: Pma::Off,
        centre: false,
    };
    draw_window_cell(dest, texture, cell, (at, size), (paint, scale));
}

/// The `cell` of `texture` cut into 3 x 3 equal parts (a third of its width
/// and height each), the corners drawn as they are and the
/// edges and middle stretched to `size` (Game.exe's choice window,
/// nine `DrawExtendGraph` calls). A window smaller than two
/// corners is the whole cell stretched.
pub(super) fn draw_window_cell(
    dest: &mut FrameBuffer,
    texture: &Texture,
    cell: Rect,
    ((x, y), size): ((i32, i32), (u32, u32)),
    (paint, scale): (Paint, u32),
) {
    let (cw, ch) = (cell.width / 3, cell.height / 3);
    // The corners' size on the surface: a cell, `scale` times.
    let (dcw, dch) = (cw.saturating_mul(scale), ch.saturating_mul(scale));
    let (w, h) = size;
    if cw == 0 || ch == 0 || w < 2 * dcw || h < 2 * dch {
        draw_scaled(dest, texture, cell, x, y, size, paint);
        return;
    }
    // Source and destination spans of the three columns and rows.
    let columns = [
        (0, cw, 0, dcw),
        (cw, cw, dcw, w - 2 * dcw),
        (2 * cw, cw, w - dcw, dcw),
    ];
    let rows = [
        (0, ch, 0, dch),
        (ch, ch, dch, h - 2 * dch),
        (2 * ch, ch, h - dch, dch),
    ];
    for &(sy, sh, dy, dh) in &rows {
        for &(sx, sw, dx, dw) in &columns {
            let src = Rect::new(cell.x + sx, cell.y + sy, sw, sh);
            let at = (x.saturating_add(to_i32(dx)), y.saturating_add(to_i32(dy)));
            draw_scaled(dest, texture, src, at.0, at.1, (dw, dh), paint);
        }
    }
}
