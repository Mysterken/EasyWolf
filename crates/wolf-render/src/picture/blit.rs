//! Texture blitting: scaled, flipped, rotated and free-transform copies, and the [`Paint`] they apply.

use super::*;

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
    if w == 0 || h == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    if (w, h) == (src.width, src.height) && paint.is_plain() && flip == (false, false) {
        texture.blit_rect_with_opacity(dest, x, y, src, paint.opacity);
        return;
    }
    let inside_texture = u64::from(src.x) + u64::from(src.width) <= u64::from(texture.width)
        && u64::from(src.y) + u64::from(src.height) <= u64::from(texture.height);
    if paint.is_plain() && inside_texture {
        draw_scaled_plain(dest, texture, src, (x, y), size, (paint.opacity, flip));
        return;
    }
    for row in 0..h {
        let dy = y.saturating_add(to_i32(row));
        if dy < 0 || u32::try_from(dy).is_ok_and(|dy| dy >= dest.height) {
            continue;
        }
        let row_index = if flip.1 { h - 1 - row } else { row };
        let sy = src.y + row_index * src.height / h;
        for col in 0..w {
            let col_index = if flip.0 { w - 1 - col } else { col };
            let sx = src.x + col_index * src.width / w;
            paint.put(
                dest,
                x.saturating_add(to_i32(col)),
                dy,
                texture.get_pixel(sx, sy),
            );
        }
    }
}

/// [`draw_scaled`] for a plain source-over paint and a `src` inside `texture`:
/// the destination rows and columns the frame clips are never visited, and
/// each row is blended from a slice of the texture's row, with no per-pixel
/// bounds checks or dispatch on the paint. A 2x scale writes each source
/// pixel twice without dividing.
pub(super) fn draw_scaled_plain(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    (opacity, (flip_x, flip_y)): (u8, (bool, bool)),
) {
    let clip = |origin: i32, extent: u32, limit: u32| {
        let start = i64::from(origin).max(0);
        let end = (i64::from(origin) + i64::from(extent)).min(i64::from(limit));
        (start < end).then_some((start, end))
    };
    let (Some((x0, x1)), Some((y0, y1))) = (clip(x, w, dest.width), clip(y, h, dest.height)) else {
        return;
    };
    let doubled = !flip_x
        && u64::from(w) == u64::from(src.width) * 2
        && u64::from(h) == u64::from(src.height) * 2;
    let dest_width = dest.width as usize;
    let texture_width = texture.width as usize;
    // Destination column -> source column, for the scales that need a division.
    let columns: Vec<usize> = if doubled {
        Vec::new()
    } else {
        (x0..x1)
            .map(|dx| {
                let col = u64::try_from(dx - i64::from(x)).unwrap_or(0);
                let col = if flip_x {
                    u64::from(w).saturating_sub(1).saturating_sub(col)
                } else {
                    col
                };
                src.x as usize
                    + usize::try_from(col * u64::from(src.width) / u64::from(w)).unwrap_or(0)
            })
            .collect()
    };
    let (x0, x1) = (
        usize::try_from(x0).unwrap_or(0),
        usize::try_from(x1).unwrap_or(0),
    );
    let first_col = usize::try_from(i64::try_from(x0).unwrap_or(0) - i64::from(x)).unwrap_or(0);
    for dy in y0..y1 {
        let row = u64::try_from(dy - i64::from(y)).unwrap_or(0);
        let row = if flip_y {
            u64::from(h).saturating_sub(1).saturating_sub(row)
        } else {
            row
        };
        let sy = src.y as usize
            + usize::try_from(row * u64::from(src.height) / u64::from(h)).unwrap_or(0);
        let source_row = &texture.pixels[sy * texture_width..(sy + 1) * texture_width];
        let dy = usize::try_from(dy).unwrap_or(0);
        let dest_row = &mut dest.pixels[dy * dest_width + x0..dy * dest_width + x1];
        let put = |pixel: &mut Color, color: Color| {
            *pixel = with_opacity(color, opacity).blend_over(*pixel);
        };
        if doubled {
            // Column `first_col + i` reads source column `(first_col + i) / 2`.
            for (i, pixel) in dest_row.iter_mut().enumerate() {
                put(pixel, source_row[src.x as usize + (first_col + i) / 2]);
            }
        } else {
            for (pixel, &sx) in dest_row.iter_mut().zip(&columns) {
                put(pixel, source_row[sx]);
            }
        }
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
    if src.width == 0 || src.height == 0 || scale_x <= 0.0 || scale_y <= 0.0 {
        return;
    }
    let (sin, cos) = (f64::from(angle) * RADIANS_PER_TENTH).sin_cos();
    let (w, h) = (f64::from(src.width), f64::from(src.height));
    let origin = (f64::from(src.width / 2), f64::from(src.height / 2));
    let (px, py) = (f64::from(pivot.0), f64::from(pivot.1));
    // The four corners on the frame: `x' = x + dx cos - dy sin`,
    // `y' = y + dx sin + dy cos` with `dx`, `dy` the scaled offsets.
    // A mirrored axis reverses the offset's sign, which is a negative factor.
    let (signed_x, signed_y) = (
        if flip_x { -scale_x } else { scale_x },
        if flip_y { -scale_y } else { scale_y },
    );
    let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(u, v)| {
        let (dx, dy) = ((u - origin.0) * signed_x, (v - origin.1) * signed_y);
        (px + dx * cos - dy * sin, py + dx * sin + dy * cos)
    });
    let span = |pick: fn(&(f64, f64)) -> f64, limit: u32| {
        let low = corners.iter().map(pick).fold(f64::INFINITY, f64::min);
        let high = corners.iter().map(pick).fold(f64::NEG_INFINITY, f64::max);
        let low = trunc_to_i32(low.floor()).max(0);
        let high = trunc_to_i32(high.ceil()).min(to_i32(limit));
        low..high
    };
    let rows = span(|corner| corner.1, dest.height);
    let columns = span(|corner| corner.0, dest.width);
    for row in rows {
        let ry = f64::from(row) + 0.5 - py;
        for col in columns.clone() {
            let rx = f64::from(col) + 0.5 - px;
            // The inverse turn, then the inverse scale.
            let u = (rx * cos + ry * sin) / signed_x + origin.0;
            let v = (ry * cos - rx * sin) / signed_y + origin.1;
            if !(0.0..w).contains(&u) || !(0.0..h).contains(&v) {
                continue;
            }
            let (Ok(sx), Ok(sy)) = (
                u32::try_from(trunc_to_i32(u)),
                u32::try_from(trunc_to_i32(v)),
            ) else {
                continue;
            };
            let texel = texture.get_pixel(
                src.x + sx.min(src.width - 1),
                src.y + sy.min(src.height - 1),
            );
            paint.put(dest, col, row, texel);
        }
    }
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
    if src.width == 0 || src.height == 0 {
        return;
    }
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
    for row in rows {
        let py = f64::from(row) + 0.5;
        for col in columns.clone() {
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
            paint.put(dest, col, row, texel);
        }
    }
}

/// Where frame point `p` falls in the texture through `triangle` (frame
/// corner, texture corner): its barycentric weights applied to the texture
/// corners, or `None` outside the triangle (edges included) or for a flat
/// one.
pub(super) fn texture_point(
    triangle: [((f64, f64), (f64, f64)); 3],
    p: (f64, f64),
) -> Option<(f64, f64)> {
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

    /// Draws source pixel `color` at `(x, y)`: tinted, its alpha scaled by
    /// the opacity, then blended.
    pub(super) fn put(&self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
        let color = with_opacity(self.tinted(color), self.opacity);
        if self.blend == BlendMode::Normal {
            dest.blend_pixel(x, y, color);
            return;
        }
        let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
            return;
        };
        let Some(under) = dest.get_pixel(ux, uy) else {
            return;
        };
        let alpha = u32::from(color.a);
        let weighted = |src: u8| u32::from(src) * alpha / 255;
        let mix = |dst: u8, src: u8| {
            let dst = u32::from(dst);
            let value = match self.blend {
                BlendMode::Add => dst + weighted(src),
                BlendMode::Subtract => dst.saturating_sub(weighted(src)),
                // Toward `dst * src / 255` by the pixel's alpha.
                BlendMode::Multiply => dst * (255 - alpha + weighted(src)) / 255,
                BlendMode::Normal => dst,
            };
            u8::try_from(value.min(255)).unwrap_or(u8::MAX)
        };
        let blended = Color {
            r: mix(under.r, color.r),
            g: mix(under.g, color.g),
            b: mix(under.b, color.b),
            a: under.a,
        };
        dest.set_pixel(x, y, blended);
    }
}
