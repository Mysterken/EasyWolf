//! Texture blitting: scaled, flipped, rotated and free-transform copies, and the [`Paint`] they apply.

use super::*;
use crate::color::OPAQUE_RUN;
use crate::parallel::{Split, row_strips};
use crate::scratch;
use crate::texture::{BilinearTap, mix_bilinear, with_opacity};

/// Angles (tenths of a degree) that are whole turns take Game.exe's
/// axis-aligned path (the angle is not moving and
/// `angle % 3600 == 0`).
pub(super) const FULL_TURN: i32 = 3600;

/// Radians per tenth of a degree, Game.exe's constant (a little
/// below π / 1800).
pub(super) const RADIANS_PER_TENTH: f64 = 0.001_745_329_251_944_444_6;

/// The `pattern`-th cell (1-based, row by row) of `texture` cut into
/// `divisions`; the first cell for patterns out of range.
pub(super) fn pattern_cell(texture: &Texture, divisions: (u32, u32), pattern: i32) -> Rect {
    let (columns, rows) = (divisions.0.max(1), divisions.1.max(1));
    let (w, h) = (texture.width / columns, texture.height / rows);
    let index = u32::try_from(pattern.saturating_sub(1))
        .ok()
        .filter(|&i| i < columns * rows)
        .unwrap_or(0);
    Rect::new((index % columns) * w, (index / columns) * h, w, h)
}

/// Draws `src` of `texture` scaled to `size` with its top-left at `(x, y)`.
pub(super) fn draw_scaled(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    x: i32,
    y: i32,
    size: (u32, u32),
    paint: Paint,
) {
    draw_scaled_flipped(dest, texture, src, (x, y), size, paint, (false, false));
}

/// [`draw_scaled`] mirrored on the axes `flip` names (width, height): a picture with a negative
/// zoom is drawn back to front on that axis, in the box its magnitude gives.
pub(super) fn draw_scaled_flipped(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    size: (u32, u32),
    paint: Paint,
    flip: (bool, bool),
) {
    let (w, h) = size;
    if w == 0 || h == 0 || src.width == 0 || src.height == 0 || paint.opacity == 0 {
        return;
    }
    if (w, h) == (src.width, src.height) && paint.is_plain() && flip == (false, false) {
        texture.blit_rect_with_opacity(dest, x, y, src, paint.opacity);
        return;
    }
    let prepared = PreparedPaint::from_paint(paint);
    let inside_texture = u64::from(src.x) + u64::from(src.width) <= u64::from(texture.width)
        && u64::from(src.y) + u64::from(src.height) <= u64::from(texture.height);
    if inside_texture {
        draw_scaled_clipped(
            dest,
            texture,
            src,
            (x, y),
            size,
            prepared,
            (flip.0, flip.1, None),
        );
        return;
    }
    let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), (w, h), (dest.width, dest.height)) else {
        return;
    };
    let first_col = u64::try_from(i64::try_from(x0).unwrap_or(0) - i64::from(x)).unwrap_or(0);
    let dest_width = dest.width as usize;
    let columns: Vec<u32> = (0..(x1 - x0))
        .map(|i| {
            let col = first_col + u64::try_from(i).unwrap_or(0);
            let col_index = if flip.0 {
                u64::from(w).saturating_sub(1).saturating_sub(col)
            } else {
                col
            };
            src.x + u32::try_from(col_index * u64::from(src.width) / u64::from(w)).unwrap_or(0)
        })
        .collect();
    for dy in y0..y1 {
        let row = u64::try_from(dy - i64::from(y)).unwrap_or(0);
        let row_index = if flip.1 {
            u64::from(h).saturating_sub(1).saturating_sub(row)
        } else {
            row
        };
        let sy =
            src.y + u32::try_from(row_index * u64::from(src.height) / u64::from(h)).unwrap_or(0);
        let dy = usize::try_from(dy).unwrap_or(0);
        let dst_row = &mut dest.pixels[dy * dest_width + x0..dy * dest_width + x1];
        for (dp, &sx) in dst_row.iter_mut().zip(&columns) {
            prepared.blend_pixel(texture.get_pixel(sx, sy), dp);
        }
    }
}

/// [`draw_scaled_flipped`] with `DxLib`'s bilinear filter: the `src` region is sampled at the
/// destination pixels directly, the same result as drawing `Texture::resampled_bilinear`
/// 1:1 through `paint`, but only the frame-visible pixels are mixed and the transparent margins
/// of the texture are skipped, so no temporary texture is built.
pub(super) fn draw_scaled_bilinear(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    size: (u32, u32),
    paint: Paint,
    flip: (bool, bool),
) {
    let (w, h) = size;
    if w == 0 || h == 0 || src.width == 0 || src.height == 0 || paint.opacity == 0 {
        return;
    }
    if size == (src.width, src.height) {
        draw_scaled_flipped(dest, texture, src, (x, y), size, paint, flip);
        return;
    }
    let inside_texture = u64::from(src.x) + u64::from(src.width) <= u64::from(texture.width)
        && u64::from(src.y) + u64::from(src.height) <= u64::from(texture.height);
    let prepared = PreparedPaint::from_paint(paint);
    if inside_texture {
        draw_scaled_bilinear_clipped(
            dest,
            texture,
            src,
            (x, y),
            size,
            prepared,
            (flip.0, flip.1, None),
        );
        return;
    }
    // A `src` reaching past the texture reads transparent pixels there: sampled per pixel.
    let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), size, (dest.width, dest.height)) else {
        return;
    };
    let dest_width = dest.width as usize;
    scratch::with_vec(&scratch::BILINEAR_TAPS, |columns| {
        bilinear_columns(columns, x0..x1, x, size.0, src.width, flip.0);
        for dy in y0..y1 {
            let row_tap = bilinear_row(dy, y, size.1, src.height, flip.1);
            let dy = usize::try_from(dy).unwrap_or(0);
            let dest_row = &mut dest.pixels[dy * dest_width + x0..dy * dest_width + x1];
            for (column, dp) in columns.iter().zip(dest_row) {
                let at = |tap_x: u32, tap_y: u32| texture.get_pixel(src.x + tap_x, src.y + tap_y);
                let mixed = mix_bilinear(
                    [
                        at(column.first, row_tap.first),
                        at(column.second, row_tap.first),
                        at(column.first, row_tap.second),
                        at(column.second, row_tap.second),
                    ],
                    (column.weight, row_tap.weight),
                );
                prepared.blend_pixel(mixed, dp);
            }
        }
    });
}

/// The horizontal taps of the destination columns `visible` of a box starting at column `origin`
/// and `width` wide over `src_width` source columns, mirrored under `flip`.
fn bilinear_columns(
    columns: &mut Vec<BilinearTap>,
    visible: std::ops::Range<usize>,
    origin: i32,
    width: u32,
    src_width: u32,
    flip: bool,
) {
    columns.extend(visible.map(|dx| {
        let col = u32::try_from(i64::try_from(dx).unwrap_or(0) - i64::from(origin))
            .unwrap_or(0)
            .min(width - 1);
        BilinearTap::new(if flip { width - 1 - col } else { col }, width, src_width)
    }));
}

/// The vertical taps of destination row `dy` of a box starting at row `origin` and `height` high
/// over `src_height` source rows, mirrored under `flip`.
fn bilinear_row(dy: i64, origin: i32, height: u32, src_height: u32, flip: bool) -> BilinearTap {
    let row = u32::try_from(dy - i64::from(origin))
        .unwrap_or(0)
        .min(height - 1);
    BilinearTap::new(
        if flip { height - 1 - row } else { row },
        height,
        src_height,
    )
}

/// [`draw_scaled_bilinear`] when `src` lies inside `texture`. Per destination row the two source
/// rows are sliced, and only the destination columns whose taps can reach a visible pixel of
/// them (by the rows' spans) are mixed: a tap outside the spans is transparent.
pub(super) fn draw_scaled_bilinear_clipped(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    prepared: PreparedPaint,
    (flip_x, flip_y, force): (bool, bool, Option<Split>),
) {
    if texture.content_bounds().is_none() {
        return;
    }
    let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), (w, h), (dest.width, dest.height)) else {
        return;
    };
    scratch::with_vec(&scratch::BILINEAR_TAPS, |columns| {
        bilinear_columns(columns, x0..x1, x, w, src.width, flip_x);
        blend_bilinear_rows(
            dest,
            texture,
            src,
            (x0, (y, h), y0..y1),
            columns,
            prepared,
            (flip_x, flip_y, visible_split(force, (x0, x1), (y0, y1))),
        );
    });
}

/// The rows `rows` of [`draw_scaled_bilinear_clipped`], the visible columns from `x0` having the
/// taps `columns`.
fn blend_bilinear_rows(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x0, (y, h), rows): (usize, (i32, u32), std::ops::Range<i64>),
    columns: &[BilinearTap],
    prepared: PreparedPaint,
    (flip_x, flip_y, split): (bool, bool, Split),
) {
    let texture_width = texture.width as usize;
    let (src_x, src_end) = (src.x, src.x + src.width);
    for_each_dest_row(dest, rows, split, |dy, dest_full| {
        let row_tap = bilinear_row(dy as i64, y, h, src.height, flip_y);
        let (sy0, sy1) = (
            (src.y + row_tap.first) as usize,
            (src.y + row_tap.second) as usize,
        );
        let ((first0, last0), (first1, last1)) = (texture.row_span(sy0), texture.row_span(sy1));
        let (first, last) = match (first0 < last0, first1 < last1) {
            (false, false) => return,
            (true, false) => (first0, last0),
            (false, true) => (first1, last1),
            (true, true) => (first0.min(first1), last0.max(last1)),
        };
        let (first, last) = (first.max(src_x), last.min(src_end));
        if first >= last {
            return;
        }
        let (local_first, local_last) = (first - src_x, last - src_x);
        let (lo, hi) = if flip_x {
            (
                columns.partition_point(|tap| tap.first >= local_last),
                columns.partition_point(|tap| tap.second >= local_first),
            )
        } else {
            (
                columns.partition_point(|tap| tap.second < local_first),
                columns.partition_point(|tap| tap.first < local_last),
            )
        };
        if lo >= hi {
            return;
        }
        let slice_of = |sy: usize| {
            let start = sy * texture_width + src_x as usize;
            &texture.pixels[start..start + src.width as usize]
        };
        prepared.blend_bilinear_row(
            slice_of(sy0),
            slice_of(sy1),
            row_tap.weight,
            &columns[lo..hi],
            &mut dest_full[x0 + lo..x0 + hi],
        );
    });
}

/// Calls `body(dy, row)` with the whole destination row `row` of every row `dy` in `rows`, in
/// strips of rows on rayon's threads as `split` says. Each row is written from its own inputs only,
/// so the strips produce the bytes the sequential pass does.
fn for_each_dest_row(
    dest: &mut FrameBuffer,
    rows: std::ops::Range<i64>,
    split: Split,
    body: impl Fn(usize, &mut [Color]) + Sync + Send,
) {
    let width = dest.width as usize;
    let (first, end) = (
        usize::try_from(rows.start).unwrap_or(0),
        usize::try_from(rows.end).unwrap_or(0),
    );
    row_strips(split, &mut dest.pixels, width, |first_row, strip| {
        for (offset, row) in strip.chunks_exact_mut(width).enumerate() {
            let dy = first_row + offset;
            if (first..end).contains(&dy) {
                body(dy, row);
            }
        }
    });
}

/// The split of a pass over the visible box `(x0, x1)` x `(y0, y1)`, unless `force` names one.
fn visible_split(force: Option<Split>, (x0, x1): (usize, usize), (y0, y1): (i64, i64)) -> Split {
    force.unwrap_or_else(|| {
        let rows = usize::try_from(y1 - y0).unwrap_or(0);
        Split::for_pixels((x1 - x0).saturating_mul(rows))
    })
}

/// Clips `(origin, extent)` to `0..limit`, returning inclusive-exclusive `usize` bounds when non-empty.
pub(super) fn clip_axis(origin: i32, extent: u32, limit: u32) -> Option<(usize, usize)> {
    let start = i64::from(origin).max(0);
    let end = (i64::from(origin) + i64::from(extent)).min(i64::from(limit));
    if start >= end {
        return None;
    }
    Some((
        usize::try_from(start).unwrap_or(0),
        usize::try_from(end).unwrap_or(0),
    ))
}

/// Clips a destination rectangle against `(dest_w, dest_h)`.
pub(super) fn clip_rect(
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    (dest_w, dest_h): (u32, u32),
) -> Option<((usize, usize), (i64, i64))> {
    let x_span = clip_axis(x, w, dest_w)?;
    let y_start = i64::from(y).max(0);
    let y_end = (i64::from(y) + i64::from(h)).min(i64::from(dest_h));
    (y_start < y_end).then_some((x_span, (y_start, y_end)))
}

/// [`draw_scaled_flipped`] when `src` lies inside `texture`: the destination rows and columns the
/// frame clips are never visited, and each row operates on contiguous slices without per-pixel
/// bounds checks or runtime divisions for tinting/1:1 blits.
pub(super) fn draw_scaled_clipped(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    prepared: PreparedPaint,
    (flip_x, flip_y, force): (bool, bool, Option<Split>),
) {
    let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), (w, h), (dest.width, dest.height)) else {
        return;
    };
    let split = visible_split(force, (x0, x1), (y0, y1));
    let texture_width = texture.width as usize;
    let first_col = usize::try_from(i64::try_from(x0).unwrap_or(0) - i64::from(x)).unwrap_or(0);
    let unscaled_unflipped = (w, h) == (src.width, src.height) && !flip_x && !flip_y;
    if unscaled_unflipped {
        let len = x1 - x0;
        let sx0 = src.x as usize + first_col;
        for_each_dest_row(dest, y0..y1, split, |dy, dest_full| {
            let sy = src.y as usize + usize::try_from(dy as i64 - i64::from(y)).unwrap_or(0);
            // Only the span of the row that holds visible pixels is blended: transparent
            // pixels leave `dest` alone in every blend mode.
            let (first, last) = texture.row_span(sy);
            let lo = sx0.max(first as usize);
            let hi = (sx0 + len).min(last as usize);
            if lo >= hi {
                return;
            }
            let s0 = sy * texture_width + lo;
            let src_slice = &texture.pixels[s0..s0 + (hi - lo)];
            let d0 = x0 + (lo - sx0);
            prepared.blend_unscaled_row(src_slice, &mut dest_full[d0..d0 + (hi - lo)]);
        });
        return;
    }
    if src.width == 1 && src.height == 1 {
        // A single texel stretched over the box (a flat dark overlay): the same color on every
        // pixel whatever the flips, so it is prepared once and filled row by row.
        let texel = texture.pixels[src.y as usize * texture_width + src.x as usize];
        for_each_dest_row(dest, y0..y1, split, |_, dest_full| {
            prepared.fill_row(texel, &mut dest_full[x0..x1]);
        });
        return;
    }
    let doubled = !flip_x
        && u64::from(w) == u64::from(src.width) * 2
        && u64::from(h) == u64::from(src.height) * 2;
    // The source column of each visible destination column, walked once for the whole draw
    // (`src.x + col * src.width / w`, the box column mirrored under `flip_x`). The columns only
    // ever rise (or only ever fall under `flip_x`), so the ones a row's visible span covers form
    // one run that two binary searches find.
    scratch::with_vec(&scratch::COLUMNS, |columns| {
        columns.extend(SourceColumns::new(first_col, (w, src.width, src.x), flip_x).take(x1 - x0));
        blend_scaled_rows(
            dest,
            texture,
            src,
            ((x0, first_col), (y, h), y0..y1),
            columns,
            prepared,
            (flip_x, flip_y, doubled, split),
        );
    });
}

/// The rows `rows` of [`draw_scaled_clipped`] stretched, the visible columns from `x0` (column
/// `first_col` of the box) reading the source columns `columns`.
fn blend_scaled_rows(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    ((x0, first_col), (y, h), rows): ((usize, usize), (i32, u32), std::ops::Range<i64>),
    columns: &[usize],
    prepared: PreparedPaint,
    (flip_x, flip_y, doubled, split): (bool, bool, bool, Split),
) {
    let texture_width = texture.width as usize;
    for_each_dest_row(dest, rows, split, |dy, dest_full| {
        let row = u64::try_from(dy as i64 - i64::from(y)).unwrap_or(0);
        let row = if flip_y {
            u64::from(h).saturating_sub(1).saturating_sub(row)
        } else {
            row
        };
        let sy = src.y as usize
            + usize::try_from(row * u64::from(src.height) / u64::from(h)).unwrap_or(0);
        // A source row without visible pixels draws nothing, and only the destination columns
        // whose source column lies in the row's visible span are blended: transparent pixels
        // leave `dest` alone in every blend mode.
        let (first, last) = texture.row_span(sy);
        if first >= last {
            return;
        }
        let (first, last) = (first as usize, last as usize);
        let (lo, hi) = if flip_x {
            (
                columns.partition_point(|&sx| sx >= last),
                columns.partition_point(|&sx| sx >= first),
            )
        } else {
            (
                columns.partition_point(|&sx| sx < first),
                columns.partition_point(|&sx| sx < last),
            )
        };
        if lo >= hi {
            return;
        }
        let source_row = &texture.pixels[sy * texture_width..(sy + 1) * texture_width];
        let dest_row = &mut dest_full[x0 + lo..x0 + hi];
        if doubled {
            prepared.blend_doubled_row(source_row, src.x as usize, first_col + lo, dest_row);
        } else {
            prepared.blend_indexed_row(source_row, columns[lo..hi].iter().copied(), dest_row);
        }
    });
}

/// The source columns a scaled row of a destination of width `w` reads, nearest pixel:
/// destination column `c` (mirrored to `w - 1 - c` when `flip`) reads source column
/// `src_x + c * src_w / w`. Each step is one add and a compare, the quotient and remainder of
/// `c * src_w / w` carried along, so no division runs and no table of columns is allocated.
#[derive(Debug, Clone)]
pub(super) struct SourceColumns {
    base: i64,
    quot: i64,
    rem: i64,
    step_quot: i64,
    step_rem: i64,
    span: i64,
    down: bool,
}

impl SourceColumns {
    /// The walk from destination column `first` (of the box, `0..w`) onward, the box `w` wide
    /// over `src_w` source pixels starting at `src_x`.
    pub(super) fn new(first: usize, (w, src_w, src_x): (u32, u32, u32), flip: bool) -> Self {
        let (w, src_w) = (i64::from(w.max(1)), i64::from(src_w));
        let first = i64::try_from(first).unwrap_or(0);
        let col = if flip { (w - 1 - first).max(0) } else { first };
        Self {
            base: i64::from(src_x),
            quot: col * src_w / w,
            rem: col * src_w % w,
            step_quot: src_w / w,
            step_rem: src_w % w,
            span: w,
            down: flip,
        }
    }
}

impl Iterator for SourceColumns {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        let at = usize::try_from(self.base + self.quot).ok()?;
        if self.down {
            self.rem -= self.step_rem;
            self.quot -= self.step_quot;
            if self.rem < 0 {
                self.rem += self.span;
                self.quot -= 1;
            }
        } else {
            self.rem += self.step_rem;
            self.quot += self.step_quot;
            if self.rem >= self.span {
                self.rem -= self.span;
                self.quot += 1;
            }
        }
        Some(at)
    }
}

/// How a file picture is rotated: the arguments of `DrawRotaGraph3` (`DxLib`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rotation {
    /// Frame point the image's middle pixel `(w / 2, h / 2)` goes to.
    pub(super) pivot: (i32, i32),
    /// Width and height factors (magnitudes).
    pub(super) scale: (f64, f64),
    /// Mirrors the image about its middle pixel on the width and height axes.
    pub(super) flip: (bool, bool),
    /// Tenths of a degree, clockwise on screen.
    pub(super) angle: i32,
}

/// Frame point a rotated file picture turns about: the center of its
/// anchored box (Game.exe's, in two forms, the second
/// for version 2.30 and later), computed in floating point and truncated
/// toward zero. `cell` is the image cell, `zoom` its width and height
/// percentages.
///
/// The centered-top and centered-bottom anchors take a detour: Game.exe
/// first places their box's left edge at `x`, then adds a half size
/// truncated on its own (`(int)(-w / 2)`, `(int)(h / 2)`), so odd sizes
/// round differently from the other anchors.
pub(super) fn rotation_pivot(
    anchor: Anchor,
    (x, y): (i32, i32),
    cell: (u32, u32),
    zoom: (i32, i32),
) -> (i32, i32) {
    // The sign of the zoom stays: a mirrored picture's box is on the other side of the anchor
    // point, as in the unturned draw.
    let half = |size: u32, percent: i32| f64::from(size) * 0.5 * f64::from(percent) / 100.0;
    let (half_w, half_h) = (half(cell.0, zoom.0), half(cell.1, zoom.1));
    let (x, y) = (f64::from(x), f64::from(y));
    let (cx, cy) = match anchor {
        Anchor::TopLeft => (x + half_w, y + half_h),
        Anchor::Center => (x, y),
        Anchor::BottomLeft => (x + half_w, y - half_h),
        Anchor::TopRight => (x - half_w, y + half_h),
        Anchor::BottomRight => (x - half_w, y - half_h),
        Anchor::TopCenter => (x + half_w + (-half_w).trunc(), y + half_h.trunc()),
        Anchor::BottomCenter => (
            x + half_w + (-half_w).trunc(),
            y - 2.0 * half_h + half_h.trunc(),
        ),
    };
    (trunc_to_i32(cx), trunc_to_i32(cy))
}

/// Draws `src` of `texture` turned by `rotation` (`DxLib`'s
/// `DrawRotaGraph3`): the image's pixel `(w / 2, h / 2)` (halves truncated)
/// lands on the pivot, offsets from it are scaled, then turned clockwise.
/// Each frame pixel whose center maps back inside `src` takes the source
/// pixel it lands on (nearest neighbour; provisional, `DxLib`'s rasterizer is
/// not confirmed), clipped to the frame.
pub(super) fn draw_rotated(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    rotation: Rotation,
    paint: Paint,
) {
    let Rotation {
        pivot,
        scale: (scale_x, scale_y),
        flip: (flip_x, flip_y),
        angle,
    } = rotation;
    if src.width == 0 || src.height == 0 || scale_x <= 0.0 || scale_y <= 0.0 || paint.opacity == 0 {
        return;
    }
    // Transparent texels draw nothing: a `src` clear of the content is skipped.
    let Some(bounds) = texture.content_bounds() else {
        return;
    };
    // The part of `src` that holds content, in `src`-local texel units: the geometry below
    // (pivot, scale, turn) stays that of the whole `src`, but a frame pixel that lands on a
    // transparent margin draws nothing, so only the content's span is sampled.
    let local_span = |pos: u32, len: u32, from: u32, extent: u32| {
        let start = from.max(pos);
        let end = from.saturating_add(extent).min(pos.saturating_add(len));
        (start < end).then(|| (f64::from(start - pos), f64::from(end - pos)))
    };
    let (Some(u_span), Some(v_span)) = (
        local_span(src.x, src.width, bounds.x, bounds.width),
        local_span(src.y, src.height, bounds.y, bounds.height),
    ) else {
        return;
    };
    let prepared = PreparedPaint::from_paint(paint);
    let (sin, cos) = (f64::from(angle) * RADIANS_PER_TENTH).sin_cos();
    let origin = (f64::from(src.width / 2), f64::from(src.height / 2));
    let (px, py) = (f64::from(pivot.0), f64::from(pivot.1));
    let (signed_x, signed_y) = (
        if flip_x { -scale_x } else { scale_x },
        if flip_y { -scale_y } else { scale_y },
    );
    let corners = rotated_corners(src, rotation);
    let span = |pick: fn(&(f64, f64)) -> f64, limit: u32| {
        let low = corners.iter().map(pick).fold(f64::INFINITY, f64::min);
        let high = corners.iter().map(pick).fold(f64::NEG_INFINITY, f64::max);
        let low = trunc_to_i32(low.floor()).max(0);
        let high = trunc_to_i32(high.ceil()).min(to_i32(limit));
        low..high
    };
    let rows = span(|corner| corner.1, dest.height);
    let columns = span(|corner| corner.0, dest.width);
    // The inverse turn and scale of a frame pixel's center are affine in the
    // column: `u = u_at_0 + col * du_dx`, `v = v_at_0 + col * dv_dx`.
    let (inv_sx, inv_sy) = (1.0 / signed_x, 1.0 / signed_y);
    let (du_dx, dv_dx) = (cos * inv_sx, -sin * inv_sy);
    let dest_width = dest.width as usize;
    let texture_width = texture.width as usize;
    for row in rows {
        let ry = f64::from(row) + 0.5 - py;
        let Ok(uy) = usize::try_from(row) else {
            continue;
        };
        let Some(dst_row) = dest.pixels.get_mut(uy * dest_width..(uy + 1) * dest_width) else {
            continue;
        };
        let u_at_0 = ((0.5 - px) * cos + ry * sin) * inv_sx + origin.0;
        let v_at_0 = (ry * cos - (0.5 - px) * sin) * inv_sy + origin.1;
        let Some((first, end)) =
            active_columns(&columns, (u_at_0, du_dx, u_span), (v_at_0, dv_dx, v_span))
        else {
            continue;
        };
        let (Ok(from), Ok(to)) = (usize::try_from(first), usize::try_from(end)) else {
            continue;
        };
        let Some(span_row) = dst_row.get_mut(from..to) else {
            continue;
        };
        for (col, dp) in (first..end).zip(span_row) {
            let at = f64::from(col);
            let (u, v) = (u_at_0 + at * du_dx, v_at_0 + at * dv_dx);
            if !(u_span.0..u_span.1).contains(&u) || !(v_span.0..v_span.1).contains(&v) {
                continue;
            }
            let (Ok(sx), Ok(sy)) = (
                u32::try_from(trunc_to_i32(u)),
                u32::try_from(trunc_to_i32(v)),
            ) else {
                continue;
            };
            let index = (src.y + sy.min(src.height - 1)) as usize * texture_width
                + (src.x + sx.min(src.width - 1)) as usize;
            if let Some(&texel) = texture.pixels.get(index) {
                prepared.blend_pixel(texel, dp);
            }
        }
    }
}

/// The frame corners (top-left, top-right, bottom-left, bottom-right) `src` turned by `rotation`
/// lands on ([`draw_rotated`]): `x' = x + dx cos - dy sin`, `y' = y + dx sin + dy cos` with `dx`,
/// `dy` the scaled offsets from the image's middle pixel. A mirrored axis reverses the offset's
/// sign, which is a negative factor.
pub(super) fn rotated_corners(src: Rect, rotation: Rotation) -> [(f64, f64); 4] {
    let Rotation {
        pivot,
        scale: (scale_x, scale_y),
        flip: (flip_x, flip_y),
        angle,
    } = rotation;
    let (sin, cos) = (f64::from(angle) * RADIANS_PER_TENTH).sin_cos();
    let (w, h) = (f64::from(src.width), f64::from(src.height));
    let origin = (f64::from(src.width / 2), f64::from(src.height / 2));
    let (px, py) = (f64::from(pivot.0), f64::from(pivot.1));
    let (signed_x, signed_y) = (
        if flip_x { -scale_x } else { scale_x },
        if flip_y { -scale_y } else { scale_y },
    );
    [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(u, v)| {
        let (dx, dy) = ((u - origin.0) * signed_x, (v - origin.1) * signed_y);
        (px + dx * cos - dy * sin, py + dx * sin + dy * cos)
    })
}

/// The columns of `columns` where `value + col * slope` may lie in `low..high`
/// for both `(value, slope, (low, high))` lines, `None` when there are none: the
/// half-planes of the two coordinates intersected along the scanline. The
/// range is widened by one column each side so rounding at an edge never drops
/// a pixel; the caller still tests every pixel it visits.
fn active_columns(
    columns: &std::ops::Range<i32>,
    (u0, du, u_span): (f64, f64, (f64, f64)),
    (v0, dv, v_span): (f64, f64, (f64, f64)),
) -> Option<(i32, i32)> {
    let (mut first, mut end) = (columns.start, columns.end);
    for (value, slope, (floor, limit)) in [(u0, du, u_span), (v0, dv, v_span)] {
        let (low, high) = if slope == 0.0 {
            // Constant along the row: all of it or none.
            if !(floor..limit).contains(&value) {
                return None;
            }
            continue;
        } else {
            let (a, b) = ((floor - value) / slope, (limit - value) / slope);
            (a.min(b), a.max(b))
        };
        // `col >= low` and `col <= high` (the open end is kept, then tested).
        first = first.max(trunc_to_i32(low.floor()).saturating_sub(1));
        end = end.min(trunc_to_i32(high.ceil()).saturating_add(2));
    }
    (first < end).then_some((first, end))
}

/// Draws `src` of `texture` stretched to the quad `corners` (top-left,
/// top-right, bottom-left, bottom-right in frame pixels), as Game.exe's
/// free-transform pictures (`DxLib`'s `DrawModiGraphF`).
/// The quad is two triangles, top-left / top-right /
/// bottom-right and top-left / bottom-right / bottom-left, each mapping
/// the cell affinely from its corners. Each frame pixel whose center lies
/// in one (edges included, the shared diagonal drawn once) takes the
/// source pixel it maps to (nearest neighbour), clipped to the frame.
///
/// Provisional: `DxLib`'s split diagonal, edge rule and filtering are not
/// confirmed.
pub(super) fn draw_quad(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    corners: Corners,
    paint: Paint,
) {
    if src.width == 0 || src.height == 0 || paint.opacity == 0 {
        return;
    }
    let prepared = PreparedPaint::from_paint(paint);
    let point = corners.map(|(cx, cy)| (f64::from(cx), f64::from(cy)));
    let [top_left, top_right, bottom_left, bottom_right] = point;
    let (w, h) = (f64::from(src.width), f64::from(src.height));
    let triangles = [
        [
            (top_left, (0.0, 0.0)),
            (top_right, (w, 0.0)),
            (bottom_right, (w, h)),
        ],
        [
            (top_left, (0.0, 0.0)),
            (bottom_right, (w, h)),
            (bottom_left, (0.0, h)),
        ],
    ];
    let span = |pick: fn(&(i32, i32)) -> i32, limit: u32| {
        let low = corners.iter().map(pick).min().unwrap_or(0).max(0);
        let high = corners
            .iter()
            .map(pick)
            .max()
            .unwrap_or(0)
            .min(to_i32(limit));
        low..high
    };
    let rows = span(|corner| corner.1, dest.height);
    let columns = span(|corner| corner.0, dest.width);
    let covered = usize::try_from(columns.end.saturating_sub(columns.start)).unwrap_or(0)
        * usize::try_from(rows.end.saturating_sub(rows.start)).unwrap_or(0);
    // Every row reads its own pixels only, so strips of rows on rayon's threads draw the bytes
    // the sequential walk does.
    for_each_dest_row(
        dest,
        i64::from(rows.start)..i64::from(rows.end),
        Split::for_pixels(covered),
        |row, dst_row| {
            let py = f64::from(u32::try_from(row).unwrap_or(0)) + 0.5;
            let Some((first, end)) = quad_row_columns(&triangles, py, &columns) else {
                return;
            };
            for col in first..end {
                let px = f64::from(col) + 0.5;
                let Some((u, v)) = triangles
                    .iter()
                    .find_map(|&triangle| texture_point(triangle, (px, py)))
                else {
                    continue;
                };
                let clamp = |value: f64, size: u32| {
                    u32::try_from(trunc_to_i32(value))
                        .unwrap_or(0)
                        .min(size - 1)
                };
                let texel =
                    texture.get_pixel(src.x + clamp(u, src.width), src.y + clamp(v, src.height));
                if let Ok(ux) = usize::try_from(col)
                    && let Some(dp) = dst_row.get_mut(ux)
                {
                    prepared.blend_pixel(texel, dp);
                }
            }
        },
    );
}

/// The columns (`first..end`, inside `columns`) of the row through height `py` that the two
/// `triangles` of a quad can reach, or `None` when neither crosses it: each triangle's extent on
/// the row (where its edges cross `py`) widened by a pixel each side, so every pixel
/// [`texture_point`] accepts is inside and pixels outside never reach its tests.
fn quad_row_columns(
    triangles: &[Triangle; 2],
    py: f64,
    columns: &std::ops::Range<i32>,
) -> Option<(i32, i32)> {
    let mut reach: Option<(f64, f64)> = None;
    for triangle in triangles {
        for edge in 0..3 {
            let ((ax, ay), (bx, by)) = (triangle[edge].0, triangle[(edge + 1) % 3].0);
            // Corners are whole pixels and `py` is a pixel's middle, so it never meets a corner.
            if (ay < py) != (by < py) {
                let x = ax + (py - ay) * (bx - ax) / (by - ay);
                reach = Some(reach.map_or((x, x), |(low, high)| (low.min(x), high.max(x))));
            }
        }
    }
    let (low, high) = reach?;
    let first = columns
        .start
        .max(trunc_to_i32(low.floor()).saturating_sub(1));
    let end = columns.end.min(trunc_to_i32(high.ceil()).saturating_add(2));
    (first < end).then_some((first, end))
}

/// A triangle of a free-transform quad: three (frame corner, texture corner) pairs.
type Triangle = [((f64, f64), (f64, f64)); 3];

/// Where frame point `p` falls in the texture through `triangle` (frame
/// corner, texture corner): its barycentric weights applied to the texture
/// corners, or `None` outside the triangle (edges included) or for a flat
/// one.
pub(super) fn texture_point(triangle: Triangle, p: (f64, f64)) -> Option<(f64, f64)> {
    // Slack for points on an edge, against rounding.
    const EDGE: f64 = 1e-9;
    let [(a, ta), (b, tb), (c, tc)] = triangle;
    let cross = |o: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        (q.0 - o.0) * (r.1 - o.1) - (q.1 - o.1) * (r.0 - o.0)
    };
    let area = cross(a, b, c);
    if area == 0.0 {
        return None;
    }
    // `p = a + s (b - a) + t (c - a)`.
    let s = cross(a, p, c) / area;
    let t = cross(a, b, p) / area;
    if s < -EDGE || t < -EDGE || s + t > 1.0 + EDGE {
        return None;
    }
    Some((
        ta.0 + s * (tb.0 - ta.0) + t * (tc.0 - ta.0),
        ta.1 + s * (tb.1 - ta.1) + t * (tc.1 - ta.1),
    ))
}

/// `value` truncated toward zero, saturating at `i32`'s bounds (NaN is 0),
/// as Game.exe's `cvttss2si` casts.
pub(super) fn trunc_to_i32(value: f64) -> i32 {
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(clippy::cast_possible_truncation)]
    let truncated = value as i32;
    truncated
}

/// How a picture's pixels reach the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Paint {
    pub(super) opacity: u8,
    /// The picture's red, green and blue percentages ([`FULL_PERCENT`]
    /// unchanged): its base brightness.
    pub(super) color: [i32; 3],
    /// Added to the base brightness (effect tint, `0..=255` scale).
    pub(super) tint: [i32; 3],
    pub(super) blend: BlendMode,
}

impl Paint {
    /// Plain source-over drawing, without tint.
    pub(super) fn is_plain(&self) -> bool {
        self.color == [FULL_PERCENT; 3] && self.tint == [0; 3] && self.blend == BlendMode::Normal
    }

    /// `color` with each channel scaled by the brightness
    /// `color% * 255 / 100 + tint`, clamped to `0..=510`, as `SetDrawBright`
    /// does: a picture of color 0 %
    /// is black until a blink raises it. Brightness above 255 is Game.exe's
    /// second additive pass, which lifts the
    /// texture toward white.
    pub(super) fn tinted(&self, color: Color) -> Color {
        let channel = |value: u8, percent: i32, tint: i32| {
            let base = percent.saturating_mul(255) / 100;
            let bright = u32::try_from(base.saturating_add(tint).clamp(0, 510)).unwrap_or(0);
            u8::try_from((u32::from(value) * bright / 255).min(255)).unwrap_or(u8::MAX)
        };
        Color {
            r: channel(color.r, self.color[0], self.tint[0]),
            g: channel(color.g, self.color[1], self.tint[1]),
            b: channel(color.b, self.color[2], self.tint[2]),
            a: color.a,
        }
    }

    /// Draws source pixel `color` at `(x, y)`: tinted, its alpha scaled by the opacity, then
    /// blended. The reference the tests hold the prepared, batched draws to.
    #[cfg(test)]
    pub(super) fn put(&self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
        PreparedPaint::from_paint(*self).put(dest, x, y, color);
    }
}

/// [`Paint`] with its channel brightness factors computed once per draw call.
#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedPaint {
    opacity: u8,
    bright: [u32; 3],
    untinted: bool,
    pub(super) blend: BlendMode,
}

impl PreparedPaint {
    pub(super) fn from_paint(paint: Paint) -> Self {
        let one = |percent: i32, tint: i32| {
            let base = percent.saturating_mul(255) / 100;
            u32::try_from(base.saturating_add(tint).clamp(0, 510)).unwrap_or(0)
        };
        let bright = [
            one(paint.color[0], paint.tint[0]),
            one(paint.color[1], paint.tint[1]),
            one(paint.color[2], paint.tint[2]),
        ];
        Self {
            opacity: paint.opacity,
            bright,
            untinted: bright == [255, 255, 255],
            blend: paint.blend,
        }
    }

    /// [`Paint::put`] with the brightness factors already worked out, for the callers that draw
    /// many pixels with one paint.
    #[inline]
    pub(super) fn put(self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
        if self.opacity == 0 || color.a == 0 {
            return;
        }
        let (Ok(ux), Ok(uy)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if ux >= dest.width as usize || uy >= dest.height as usize {
            return;
        }
        let dp = &mut dest.pixels[uy * dest.width as usize + ux];
        self.blend_pixel(color, dp);
    }

    #[inline(always)]
    fn apply_tint(self, color: Color) -> Color {
        if self.untinted {
            return color;
        }
        let scale = |value: u8, b: u32| {
            u8::try_from((u32::from(value) * b / 255).min(255)).unwrap_or(u8::MAX)
        };
        Color {
            r: scale(color.r, self.bright[0]),
            g: scale(color.g, self.bright[1]),
            b: scale(color.b, self.bright[2]),
            a: color.a,
        }
    }

    #[inline(always)]
    pub(super) fn prepare_color(self, src: Color) -> Color {
        let tinted = self.apply_tint(src);
        if self.opacity == u8::MAX {
            tinted
        } else {
            with_opacity(tinted, self.opacity)
        }
    }

    #[inline]
    pub(super) fn blend_pixel(self, src: Color, dst: &mut Color) {
        if src.a == 0 {
            return;
        }
        let color = self.prepare_color(src);
        if color.a == 0 {
            return;
        }
        if self.blend == BlendMode::Normal {
            *dst = color.blend_over(*dst);
            return;
        }
        blend_non_normal(color, dst, self.blend);
    }

    /// Blends an unscaled 1:1 row slice (`src.len() == dst.len()`).
    pub(super) fn blend_unscaled_row(self, src: &[Color], dst: &mut [Color]) {
        if self.untinted && self.opacity == u8::MAX {
            match self.blend {
                BlendMode::Add => {
                    blend_opaque_saturating_row::<true>(src, dst);
                    return;
                }
                BlendMode::Subtract => {
                    blend_opaque_saturating_row::<false>(src, dst);
                    return;
                }
                BlendMode::Multiply | BlendMode::Normal => {}
            }
        }
        // Dispatch the blend mode outside the pixel loop so each mode gets a tight loop.
        match self.blend {
            BlendMode::Normal => self.blend_normal_row(src, dst),
            BlendMode::Add => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Add);
            }),
            BlendMode::Subtract => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Subtract);
            }),
            BlendMode::Multiply => self.blend_chunked(src, dst, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Multiply);
            }),
        }
    }

    /// [`Self::blend_pixel`] over a `Normal` 1:1 row. Over runs of `OPAQUE_RUN` opaque
    /// destination pixels (a scene's frame, nearly always) each pixel is prepared and composited
    /// by [`Color::blend_over_opaque`] without a branch, which the compiler vectorizes; a run
    /// whose source is fully transparent is skipped, and any other run is blended pixel by pixel.
    #[inline]
    fn blend_normal_row(self, src: &[Color], dst: &mut [Color]) {
        let (src_runs, src_tail) = src.as_chunks::<OPAQUE_RUN>();
        let (dst_runs, dst_tail) = dst.as_chunks_mut::<OPAQUE_RUN>();
        for (s, d) in src_runs.iter().zip(dst_runs) {
            self.blend_normal_run(s, d);
        }
        for (&sp, dp) in src_tail.iter().zip(dst_tail) {
            self.blend_pixel(sp, dp);
        }
    }

    /// One run of [`Self::blend_normal_row`].
    #[inline(always)]
    fn blend_normal_run(self, src: &[Color; OPAQUE_RUN], dst: &mut [Color; OPAQUE_RUN]) {
        if src.iter().all(|pixel| pixel.a == 0) {
            return;
        }
        if dst.iter().all(|pixel| pixel.a == u8::MAX) {
            for (&sp, dp) in src.iter().zip(dst.iter_mut()) {
                *dp = self.prepare_color(sp).blend_over_opaque(*dp);
            }
        } else {
            for (&sp, dp) in src.iter().zip(dst.iter_mut()) {
                self.blend_pixel(sp, dp);
            }
        }
    }

    /// [`Self::blend_normal_row`] for source pixels that come one at a time (a stretched row): they
    /// are gathered a run at a time, so the stretch costs no more than a copy per pixel on top.
    #[inline]
    fn blend_normal_gathered(self, mut source: impl Iterator<Item = Color>, dst: &mut [Color]) {
        let (dst_runs, dst_tail) = dst.as_chunks_mut::<OPAQUE_RUN>();
        for d in dst_runs {
            let mut s = [Color::TRANSPARENT; OPAQUE_RUN];
            for (slot, color) in s.iter_mut().zip(&mut source) {
                *slot = color;
            }
            self.blend_normal_run(&s, d);
        }
        for (dp, sp) in dst_tail.iter_mut().zip(source) {
            self.blend_pixel(sp, dp);
        }
    }

    /// Row loop of [`Self::blend_unscaled_row`]: skips 4-pixel chunks that are fully transparent,
    /// and hands `blend` each visible pixel's prepared (tinted, opacity-scaled) color.
    #[inline]
    fn blend_chunked(self, src: &[Color], dst: &mut [Color], blend: impl Fn(Color, &mut Color)) {
        let one = |sp: Color, dp: &mut Color| {
            if sp.a == 0 {
                return;
            }
            let color = self.prepare_color(sp);
            if color.a != 0 {
                blend(color, dp);
            }
        };
        let (src_chunks, src_rest) = src.as_chunks::<4>();
        let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
        for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let alphas = u32::from(s[0].a)
                | (u32::from(s[1].a) << 8)
                | (u32::from(s[2].a) << 16)
                | (u32::from(s[3].a) << 24);
            if alphas == 0 {
                continue;
            }
            for (&sp, dp) in s.iter().zip(d.iter_mut()) {
                one(sp, dp);
            }
        }
        for (&sp, dp) in src_rest.iter().zip(dst_rest.iter_mut()) {
            one(sp, dp);
        }
    }

    /// Blends the one source color `src` over every pixel of `dst`, as [`Self::blend_pixel`]
    /// would for each: the tint and opacity are applied once, then the pixels are filled
    /// (opaque `Normal`) or blended in a loop of the paint's single mode.
    pub(super) fn fill_row(self, src: Color, dst: &mut [Color]) {
        if src.a == 0 {
            return;
        }
        let color = self.prepare_color(src);
        if color.a == 0 {
            return;
        }
        match self.blend {
            BlendMode::Normal if color.a == u8::MAX => dst.fill(color),
            BlendMode::Normal => color.blend_over_row(dst),
            BlendMode::Add => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Add);
                }
            }
            BlendMode::Subtract => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Subtract);
                }
            }
            BlendMode::Multiply => {
                for dp in dst {
                    blend_non_normal(color, dp, BlendMode::Multiply);
                }
            }
        }
    }

    /// Blends a 2x-horizontally-scaled row slice (`source_row` at `src_x + (first_col + i) / 2`).
    pub(super) fn blend_doubled_row(
        self,
        source_row: &[Color],
        src_x: usize,
        first_col: usize,
        dst: &mut [Color],
    ) {
        if self.blend == BlendMode::Normal {
            let colors = (0..dst.len()).map(|i| source_row[src_x + (first_col + i) / 2]);
            self.blend_normal_gathered(colors, dst);
            return;
        }
        self.apply_indexed(
            dst.iter_mut()
                .enumerate()
                .map(|(i, dp)| (dp, source_row[src_x + (first_col + i) / 2])),
        );
    }

    /// Blends an arbitrary-scale row slice using precomputed source column indices.
    pub(super) fn blend_indexed_row(
        self,
        source_row: &[Color],
        columns: impl Iterator<Item = usize>,
        dst: &mut [Color],
    ) {
        if self.blend == BlendMode::Normal {
            self.blend_normal_gathered(columns.map(|sx| source_row[sx]), dst);
            return;
        }
        self.apply_indexed(
            dst.iter_mut()
                .zip(columns)
                .map(|(dp, sx)| (dp, source_row[sx])),
        );
    }

    /// Blends one row of a bilinear stretch: each of `columns` mixes its two taps of `row0` with
    /// those of `row1` at the vertical weight `wy`, over the matching pixel of `dst`. Pixels whose
    /// taps are all transparent are skipped without mixing.
    pub(super) fn blend_bilinear_row(
        self,
        row0: &[Color],
        row1: &[Color],
        wy: u32,
        columns: &[BilinearTap],
        dst: &mut [Color],
    ) {
        #[inline]
        fn each(
            (row0, row1, wy): (&[Color], &[Color], u32),
            columns: &[BilinearTap],
            dst: &mut [Color],
            mut put: impl FnMut(Color, &mut Color),
        ) {
            for (column, dp) in columns.iter().zip(dst.iter_mut()) {
                let (a, b) = (column.first as usize, column.second as usize);
                let (t00, t10, t01, t11) = (row0[a], row0[b], row1[a], row1[b]);
                if (t00.a | t10.a | t01.a | t11.a) == 0 {
                    continue;
                }
                let mixed = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                if mixed.a != 0 {
                    put(mixed, dp);
                }
            }
        }
        if self.blend == BlendMode::Normal && self.untinted && self.opacity == u8::MAX {
            // Opaque taps mix to an opaque color, so those pixels skip the alpha tests.
            for (column, dp) in columns.iter().zip(dst.iter_mut()) {
                let (a, b) = (column.first as usize, column.second as usize);
                let (t00, t10, t01, t11) = (row0[a], row0[b], row1[a], row1[b]);
                if (t00.a & t10.a & t01.a & t11.a) == u8::MAX {
                    *dp = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                    continue;
                }
                if (t00.a | t10.a | t01.a | t11.a) == 0 {
                    continue;
                }
                let mixed = mix_bilinear([t00, t10, t01, t11], (column.weight, wy));
                match mixed.a {
                    0 => {}
                    u8::MAX => *dp = mixed,
                    _ => *dp = mixed.blend_over(*dp),
                }
            }
            return;
        }
        let rows = (row0, row1, wy);
        // The blend mode is dispatched outside the pixel loop, as in `apply_indexed`.
        match self.blend {
            BlendMode::Normal => each(rows, columns, dst, |sp, dp| {
                let color = self.prepare_color(sp);
                if color.a != 0 {
                    *dp = color.blend_over(*dp);
                }
            }),
            mode @ (BlendMode::Add | BlendMode::Subtract | BlendMode::Multiply) => {
                each(rows, columns, dst, |sp, dp| {
                    let color = self.prepare_color(sp);
                    if color.a != 0 {
                        blend_non_normal(color, dp, mode);
                    }
                });
            }
        }
    }

    #[inline]
    fn apply_indexed<'a>(self, pixels: impl Iterator<Item = (&'a mut Color, Color)>) {
        // Dispatch blend mode outside the pixel loop so LLVM generates a tight single-mode loop.
        match self.blend {
            BlendMode::Normal if self.untinted && self.opacity == u8::MAX => {
                // Nothing to prepare: transparent pixels are skipped, opaque ones copied.
                for (dp, sp) in pixels {
                    match sp.a {
                        0 => {}
                        u8::MAX => *dp = sp,
                        _ => *dp = sp.blend_over(*dp),
                    }
                }
            }
            BlendMode::Normal => self.each_prepared(pixels, |color, dp| {
                *dp = color.blend_over(*dp);
            }),
            BlendMode::Add => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Add);
            }),
            BlendMode::Subtract => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Subtract);
            }),
            BlendMode::Multiply => self.each_prepared(pixels, |color, dp| {
                blend_non_normal(color, dp, BlendMode::Multiply);
            }),
        }
    }

    /// Runs `blend` on every visible pixel of `pixels` once its color is prepared (opacity,
    /// tint), skipping the transparent ones. Each call site gets its own monomorphic loop.
    #[inline]
    fn each_prepared<'a>(
        self,
        pixels: impl Iterator<Item = (&'a mut Color, Color)>,
        blend: impl Fn(Color, &mut Color),
    ) {
        for (dp, sp) in pixels {
            if sp.a == 0 {
                continue;
            }
            let color = self.prepare_color(sp);
            if color.a != 0 {
                blend(color, dp);
            }
        }
    }
}

/// Fast row blitter for untinted `Add` (`ADD = true`) or `Subtract` (`ADD = false`) at full
/// opacity: skips 4-pixel transparent chunks (`alphas == 0`) and vectorizes 4-pixel opaque chunks
/// (`alphas == u32::MAX`) using branchless saturating byte arithmetic.
fn blend_opaque_saturating_row<const ADD: bool>(src: &[Color], dst: &mut [Color]) {
    let blend = if ADD {
        BlendMode::Add
    } else {
        BlendMode::Subtract
    };
    let (src_chunks, src_rest) = src.as_chunks::<4>();
    let (dst_chunks, dst_rest) = dst.as_chunks_mut::<4>();
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let alphas = u32::from(s[0].a)
            | (u32::from(s[1].a) << 8)
            | (u32::from(s[2].a) << 16)
            | (u32::from(s[3].a) << 24);
        if alphas == 0 {
            continue;
        }
        if alphas == u32::MAX {
            for (sp, dp) in s.iter().zip(d.iter_mut()) {
                if ADD {
                    dp.r = dp.r.saturating_add(sp.r);
                    dp.g = dp.g.saturating_add(sp.g);
                    dp.b = dp.b.saturating_add(sp.b);
                } else {
                    dp.r = dp.r.saturating_sub(sp.r);
                    dp.g = dp.g.saturating_sub(sp.g);
                    dp.b = dp.b.saturating_sub(sp.b);
                }
            }
            continue;
        }
        for (&sp, dp) in s.iter().zip(d.iter_mut()) {
            if sp.a != 0 {
                blend_non_normal(sp, dp, blend);
            }
        }
    }
    for (&sp, dp) in src_rest.iter().zip(dst_rest.iter_mut()) {
        if sp.a != 0 {
            blend_non_normal(sp, dp, blend);
        }
    }
}

/// `x / 255` for `x <= 65535` (every product of two bytes), as the exact shift-multiply
/// `(x + 1 + (x >> 8)) >> 8` (exhaustively tested against the division).
#[inline(always)]
pub(super) fn div_255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

#[inline(always)]
pub(super) fn blend_non_normal(color: Color, dst: &mut Color, blend: BlendMode) {
    if color.a == u8::MAX {
        match blend {
            BlendMode::Add => {
                dst.r = dst.r.saturating_add(color.r);
                dst.g = dst.g.saturating_add(color.g);
                dst.b = dst.b.saturating_add(color.b);
            }
            BlendMode::Subtract => {
                dst.r = dst.r.saturating_sub(color.r);
                dst.g = dst.g.saturating_sub(color.g);
                dst.b = dst.b.saturating_sub(color.b);
            }
            BlendMode::Multiply => {
                let mul = |d: u8, s: u8| {
                    u8::try_from(div_255(u32::from(d) * u32::from(s))).unwrap_or(u8::MAX)
                };
                dst.r = mul(dst.r, color.r);
                dst.g = mul(dst.g, color.g);
                dst.b = mul(dst.b, color.b);
            }
            BlendMode::Normal => {}
        }
        return;
    }
    let alpha = u32::from(color.a);
    let weighted = |src: u8| div_255(u32::from(src) * alpha);
    let mix = |under: u8, src: u8| {
        let under = u32::from(under);
        let value = match blend {
            BlendMode::Add => under + weighted(src),
            BlendMode::Subtract => under.saturating_sub(weighted(src)),
            // Toward `dst * src / 255` by the pixel's alpha.
            BlendMode::Multiply => div_255(under * (255 - alpha + weighted(src))),
            BlendMode::Normal => under,
        };
        u8::try_from(value.min(255)).unwrap_or(u8::MAX)
    };
    dst.r = mix(dst.r, color.r);
    dst.g = mix(dst.g, color.g);
    dst.b = mix(dst.b, color.b);
}
