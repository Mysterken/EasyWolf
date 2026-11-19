//! Shape names (`<SQUARE>`, `<LINE>`, `<CIRCLE>`, `<TRI-…>`, gradients) and their rasterization.

use super::*;

/// Window file name of a plain rectangle.
pub const SQUARE: &str = "<SQUARE>";

/// Marks a `<SQUARE>`, `<CIRCLE>` or `<TRI-…>` drawn as an outline when
/// found anywhere in its name.
pub(super) const FRAME: &str = "FRAME";

/// A 1-pixel line; `<LINE-n>` gives the width `n`, read after the prefix.
pub(super) const LINE: &str = "<LINE>";

pub(super) const LINE_WIDTH: &str = "<LINE-";

pub(super) const CIRCLE: &str = "<CIRCLE>";

/// Prefix of the triangle names, followed by their direction at byte 5.
pub(super) const TRIANGLE: &str = "<TRI-";

pub(super) const TRIANGLE_DIRECTIONS: [(&str, TriangleDirection); 4] = [
    ("DOWN>", TriangleDirection::Down),
    ("LEFT>", TriangleDirection::Left),
    ("RIGHT>", TriangleDirection::Right),
    ("UP>", TriangleDirection::Up),
];

/// Prefixes of the gradient names, `<GRADX-rgb-rgb>` and `<GRADY-rgb-rgb>`.
pub(super) const GRADIENT_X: &str = "<GRADX-";

pub(super) const GRADIENT_Y: &str = "<GRADY-";

/// Length of a gradient name, in bytes; other lengths are not gradients.
pub(super) const GRADIENT_NAME_LEN: usize = 15;

/// Byte positions of a gradient name's six color digits.
pub(super) const GRADIENT_DIGITS: [usize; 6] = [7, 8, 9, 11, 12, 13];

/// Value of one step of a gradient color digit.
pub(super) const GRADIENT_DIGIT_STEP: i32 = 29;

/// A window picture Game.exe draws itself rather than loading its name as
/// an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `<SQUARE>...`: a white rectangle the window's size, or its 1-pixel
    /// outline when the name holds `FRAME`.
    Square {
        /// True for a filled rectangle, false for its outline.
        filled: bool,
    },
    /// `<LINE>` / `<LINE-n>`: a white line from the window's top-left to its
    /// bottom-right corner (`(x + w, y + h)`), `width` pixels wide.
    Line {
        /// Line width in pixels.
        width: i32,
    },
    /// `<CIRCLE>...`: a white ellipse centered in the window, with half its
    /// width and height as radii; its outline with `FRAME`.
    Circle {
        /// True for a filled ellipse, false for its outline.
        filled: bool,
    },
    /// `<TRI-DOWN>`, `<TRI-LEFT>`, `<TRI-RIGHT>`, `<TRI-UP>`: a white
    /// triangle pointing that way, its base along the opposite side of the
    /// window; its outline with `FRAME`. Other directions draw nothing.
    Triangle {
        /// Where the triangle points; `None` for an unrecognised direction, which draws nothing.
        direction: Option<TriangleDirection>,
        /// True for a filled triangle, false for its outline.
        filled: bool,
    },
    /// `<GRADX-rgb-rgb>`: columns from the first color, left, toward the
    /// second.
    GradientX([u8; 3], [u8; 3]),
    /// `<GRADY-rgb-rgb>`: rows from the first color, top, toward the second.
    GradientY([u8; 3], [u8; 3]),
}

/// Where a `<TRI-…>` points (1..4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriangleDirection {
    /// Points down.
    Down,
    /// Points left.
    Left,
    /// Points right.
    Right,
    /// Points up.
    Up,
}

/// The shape a window picture named `name` draws, if any. Game.exe reads
/// `name`'s bytes: `<SQUARE>`, `<LINE>`, `<LINE-` (width `atoi` of the
/// rest, 1 below 1), `<CIRCLE>` or `<TRI-` at the start, a triangle's
/// direction right after `<TRI-`; `<GRADX-` or `<GRADY-` at the
/// start of a 15-byte name, whose digits at bytes 7, 8, 9 and 11, 12, 13 are
/// read as one number (`atoi`) then split back into six digits, each worth
/// 29 (`9` capped at 255): `<GRADX-744-400>` runs from (203, 116, 116) to
/// (116, 0, 0).
pub fn shape(name: &str) -> Option<Shape> {
    if name.starts_with(SQUARE) {
        return Some(Shape::Square {
            filled: !name.contains(FRAME),
        });
    }
    if name.starts_with(LINE) {
        return Some(Shape::Line { width: 1 });
    }
    if let Some(rest) = name.strip_prefix(LINE_WIDTH) {
        return Some(Shape::Line {
            width: atoi(rest.as_bytes()).max(1),
        });
    }
    if name.starts_with(CIRCLE) {
        return Some(Shape::Circle {
            filled: !name.contains(FRAME),
        });
    }
    if let Some(rest) = name.strip_prefix(TRIANGLE) {
        let direction = TRIANGLE_DIRECTIONS
            .iter()
            .find(|(suffix, _)| rest.starts_with(suffix))
            .map(|&(_, direction)| direction);
        return Some(Shape::Triangle {
            direction,
            filled: !name.contains(FRAME),
        });
    }
    let bytes = name.as_bytes();
    if bytes.len() != GRADIENT_NAME_LEN {
        return None;
    }
    let digits = GRADIENT_DIGITS.map(|i| bytes[i]);
    let number = atoi(&digits);
    let channel = |divisor: i32| {
        let digit = number % (divisor * 10) / divisor;
        u8::try_from(digit.saturating_mul(GRADIENT_DIGIT_STEP).clamp(0, 255)).unwrap_or(u8::MAX)
    };
    let first = [channel(100_000), channel(10_000), channel(1_000)];
    let second = [channel(100), channel(10), channel(1)];
    if name.starts_with(GRADIENT_X) {
        Some(Shape::GradientX(first, second))
    } else if name.starts_with(GRADIENT_Y) {
        Some(Shape::GradientY(first, second))
    } else {
        None
    }
}

/// C's `atoi`: leading white space, a sign, then digits up to the first
/// other byte (0 without digits).
pub(super) fn atoi(bytes: &[u8]) -> i32 {
    let mut rest = bytes
        .iter()
        .skip_while(|b| b" \t\n\x0b\x0c\r".contains(b))
        .peekable();
    let negative = match rest.peek() {
        Some(b'-') => {
            rest.next();
            true
        }
        Some(b'+') => {
            rest.next();
            false
        }
        _ => false,
    };
    let value = rest
        .map_while(|b| b.is_ascii_digit().then(|| i32::from(b - b'0')))
        .fold(0_i32, |acc, digit| {
            acc.saturating_mul(10).saturating_add(digit)
        });
    if negative { -value } else { value }
}

/// Draws `shape` over the window at `(x, y)` of `size`, brightened by the
/// paint's color percentage and tint like any picture. Game.exe hands lines, ellipses and triangles
/// to its draw library with the corners `(x, y)` and `(x + w, y + h)`; the
/// pixels those cover are not confirmed (see [`plot_line`], [`fill_ellipse`],
/// [`fill_triangle`]).
pub(super) fn draw_shape(
    dest: &mut FrameBuffer,
    shape: Shape,
    (x, y): (i32, i32),
    size: (u32, u32),
    (paint, scale): (Paint, u32),
) {
    let color = |[r, g, b]: [u8; 3]| Color::rgb(r, g, b);
    let white = color([u8::MAX; 3]);
    let (w, h) = size;
    let (right, bottom) = (x.saturating_add(to_i32(w)), y.saturating_add(to_i32(h)));
    // Only lines are drawn from windows under a pixel wide or high.
    if (w == 0 || h == 0) && !matches!(shape, Shape::Line { .. }) {
        return;
    }
    // A rectangle or gradient stays inside its box: one off the frame changes nothing.
    if matches!(
        shape,
        Shape::Square { .. } | Shape::GradientX(..) | Shape::GradientY(..)
    ) && misses_frame(dest, (x, y), size)
    {
        return;
    }
    let prepared = PreparedPaint::from_paint(paint);
    let mut plot = |px: i32, py: i32| prepared.put(dest, px, py, white);
    match shape {
        Shape::Square { filled: true } => fill_rect(dest, x, y, size, white, paint),
        Shape::Line { width } => {
            let width = width.saturating_mul(to_i32(scale));
            draw_line(dest, (x, y), (right, bottom), width, white, paint);
        }
        Shape::Circle { filled } => {
            // center and radii halved toward zero.
            let center = (halfway(x, right), halfway(y, bottom));
            let radii = ((right - x) / 2, (bottom - y) / 2);
            fill_ellipse(center, radii, !filled, &mut plot);
        }
        Shape::Triangle {
            direction: Some(direction),
            filled,
        } => {
            let (center_x, center_y) = (halfway(x, right), halfway(y, bottom));
            let corners = match direction {
                TriangleDirection::Down => [(x, y), (right, y), (center_x, bottom)],
                TriangleDirection::Left => [(right, y), (right, bottom), (x, center_y)],
                TriangleDirection::Right => [(x, y), (x, bottom), (right, center_y)],
                TriangleDirection::Up => [(x, bottom), (right, bottom), (center_x, y)],
            };
            if filled {
                fill_triangle(corners, &mut plot);
            } else {
                for i in 0..3 {
                    plot_line(corners[i], corners[(i + 1) % 3], &mut plot);
                }
            }
        }
        Shape::Triangle {
            direction: None, ..
        } => {}
        Shape::Square { filled: false } => {
            // `DrawBox(..., fill = 0)` draws a 1-pixel outline inside the
            // box at any multiplier: the native Sample and v3 menus at
            // multiplier 2 have one row at the box's top and one at
            // its bottom, whatever the picture's scale.
            let (t_w, t_h) = (1.min(w), 1.min(h));
            let (right, bottom) = (
                x.saturating_add(to_i32(w - t_w)),
                y.saturating_add(to_i32(h - t_h)),
            );
            fill_rect(dest, x, y, (w, t_h), white, paint);
            fill_rect(dest, x, bottom, (w, t_h), white, paint);
            fill_rect(dest, x, y, (t_w, h), white, paint);
            fill_rect(dest, right, y, (t_w, h), white, paint);
        }
        Shape::GradientX(first, second) => {
            // Only the strips over the frame matter. Their colors are worked out once, then
            // each frame row blends them in one pass (the strips are independent pixels, so
            // the order is not observable).
            let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), size, (dest.width, dest.height))
            else {
                return;
            };
            let strips: Vec<Color> = strip_range(x0, x1, x)
                .map(|i| color(gradient_step(first, second, i, w)))
                .collect();
            let width = dest.width as usize;
            for row in y0..y1 {
                let row = usize::try_from(row).unwrap_or(0);
                prepared.blend_unscaled_row(
                    &strips,
                    &mut dest.pixels[row * width + x0..row * width + x1],
                );
            }
        }
        Shape::GradientY(first, second) => {
            let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), size, (dest.width, dest.height))
            else {
                return;
            };
            let width = dest.width as usize;
            for i in strip_range(
                usize::try_from(y0).unwrap_or(0),
                usize::try_from(y1).unwrap_or(0),
                y,
            ) {
                let strip = color(gradient_step(first, second, i, h));
                let row = usize::try_from(i64::from(y) + i64::from(i)).unwrap_or(0);
                prepared.fill_row(strip, &mut dest.pixels[row * width + x0..row * width + x1]);
            }
        }
    }
}

/// Strip indices of a gradient whose box starts at `origin` that fall on the frame columns or
/// rows `start..end` (from [`clip_axis`]).
fn strip_range(start: usize, end: usize, origin: i32) -> std::ops::Range<u32> {
    let index = |at: usize| {
        u32::try_from(i64::try_from(at).unwrap_or(i64::MAX) - i64::from(origin)).unwrap_or(0)
    };
    index(start)..index(end)
}

/// `(a + b) / 2`, halved toward zero as Game.exe's `cdq; sub; sar`.
pub(super) fn halfway(a: i32, b: i32) -> i32 {
    i32::try_from((i64::from(a) + i64::from(b)) / 2).unwrap_or(a)
}

/// Draws a line `width` pixels wide from `from` toward `to`.
/// Width 1 is [`plot_line`]. Wider lines: a vertical or
/// horizontal one of odd width is a box `width` across centered on it
/// (`from - width / 2` up to `width` further, `to` excluded); others are
/// the parallelogram of `from` and `to` moved `width / 2` either way
/// across the line, filled as two triangles (provisional coverage).
pub(super) fn draw_line(
    dest: &mut FrameBuffer,
    from: (i32, i32),
    to: (i32, i32),
    width: i32,
    color: Color,
    paint: Paint,
) {
    let prepared = PreparedPaint::from_paint(paint);
    let mut plot = |px: i32, py: i32| prepared.put(dest, px, py, color);
    if width <= 1 {
        plot_line(from, to, &mut plot);
        return;
    }
    let odd = width % 2 == 1;
    let span = |a: i32, b: i32| u32::try_from(b.saturating_sub(a)).unwrap_or(0);
    let start = |at: i32| at.saturating_sub(width / 2);
    let across = u32::try_from(width).unwrap_or(0);
    if odd && from.0 == to.0 {
        for row in 0..span(from.1, to.1) {
            for col in 0..across {
                plot(
                    start(from.0).saturating_add(to_i32(col)),
                    from.1.saturating_add(to_i32(row)),
                );
            }
        }
        return;
    }
    if odd && from.1 == to.1 {
        for row in 0..across {
            for col in 0..span(from.0, to.0) {
                plot(
                    from.0.saturating_add(to_i32(col)),
                    start(from.1).saturating_add(to_i32(row)),
                );
            }
        }
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let (dx, dy) = (
        (i64::from(to.0) - i64::from(from.0)) as f32,
        (i64::from(to.1) - i64::from(from.1)) as f32,
    );
    let length = dx.hypot(dy);
    if length == 0.0 {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let half = width as f32 * 0.5 / length;
    let (ox, oy) = (-dy * half, dx * half);
    // Truncated toward zero, as Game.exe's `(int)` casts.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let moved = |(px, py): (i32, i32), sign: f32| {
        (
            (px as f32 + ox * sign) as i32,
            (py as f32 + oy * sign) as i32,
        )
    };
    let corners = [
        moved(from, 1.0),
        moved(to, 1.0),
        moved(to, -1.0),
        moved(from, -1.0),
    ];
    fill_triangle([corners[0], corners[1], corners[2]], &mut plot);
    fill_triangle([corners[0], corners[2], corners[3]], &mut plot);
}

/// The pixels of a 1-pixel line from `from` toward `to`, `to` itself left
/// out (Bresenham; provisional: the draw library's line rule is not
/// confirmed). The Sample Game's 0-high `<LINE>` underlines (CE 95) cover
/// their window's top row, `w` pixels long.
pub(super) fn plot_line(from: (i32, i32), to: (i32, i32), plot: &mut impl FnMut(i32, i32)) {
    let (x0, y0) = (i64::from(from.0), i64::from(from.1));
    let (x1, y1) = (i64::from(to.0), i64::from(to.1));
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = ((x1 - x0).signum(), (y1 - y0).signum());
    let (mut x, mut y, mut err) = (x0, y0, dx + dy);
    while (x, y) != (x1, y1) {
        if let (Ok(px), Ok(py)) = (i32::try_from(x), i32::try_from(y)) {
            plot(px, py);
        }
        let twice = 2 * err;
        if twice >= dy {
            err += dy;
            x += sx;
        }
        if twice <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// The pixels of the ellipse at `center` with `radii`: every offset
/// `(dx, dy)` with `(dx/rx)² + (dy/ry)² <= 1`, or with `outline`, those of
/// them next to one outside (provisional coverage). Game.exe draws nothing
/// when a radius is not positive.
pub(super) fn fill_ellipse(
    center: (i32, i32),
    (rx, ry): (i32, i32),
    outline: bool,
    plot: &mut impl FnMut(i32, i32),
) {
    if rx <= 0 || ry <= 0 {
        return;
    }
    let (rx, ry) = (i64::from(rx), i64::from(ry));
    let inside = |dx: i64, dy: i64| (dx * ry).pow(2) + (dy * rx).pow(2) <= (rx * ry).pow(2);
    for dy in -ry..=ry {
        for dx in -rx..=rx {
            if !inside(dx, dy) {
                continue;
            }
            let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .any(|&(ex, ey)| !inside(dx + ex, dy + ey));
            if outline && !edge {
                continue;
            }
            let at = (
                i64::from(center.0).saturating_add(dx),
                i64::from(center.1).saturating_add(dy),
            );
            if let (Ok(px), Ok(py)) = (i32::try_from(at.0), i32::try_from(at.1)) {
                plot(px, py);
            }
        }
    }
}

/// The pixels whose centers lie in the triangle of `corners`, edges
/// included (provisional coverage: the draw library's rule is not confirmed).
pub(super) fn fill_triangle(corners: [(i32, i32); 3], plot: &mut impl FnMut(i32, i32)) {
    // Doubled coordinates put pixel centers on odd integers.
    let doubled = corners.map(|(cx, cy)| (2 * i64::from(cx), 2 * i64::from(cy)));
    let side = |a: (i64, i64), b: (i64, i64), p: (i64, i64)| {
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    let [a, b, c] = doubled;
    if side(a, b, c) == 0 {
        return;
    }
    let xs = corners.map(|(cx, _)| cx);
    let ys = corners.map(|(_, cy)| cy);
    let (left, right) = (xs.iter().min(), xs.iter().max());
    let (top, bottom) = (ys.iter().min(), ys.iter().max());
    let (Some(&left), Some(&right), Some(&top), Some(&bottom)) = (left, right, top, bottom) else {
        return;
    };
    for py in top..bottom {
        for px in left..right {
            let center = (2 * i64::from(px) + 1, 2 * i64::from(py) + 1);
            let sides = [side(a, b, center), side(b, c, center), side(c, a, center)];
            if sides.iter().all(|&s| s >= 0) || sides.iter().all(|&s| s <= 0) {
                plot(px, py);
            }
        }
    }
}

/// Color of strip `i` of `n` of a gradient:
/// `first - i * (first - second) / n` per channel, truncated. Game.exe paints
/// strips one pixel (times the resolution multiplier) wide, then the rest
/// of the extent in `second`, nothing at multiplier 1.
pub(super) fn gradient_step(first: [u8; 3], second: [u8; 3], i: u32, n: u32) -> [u8; 3] {
    let (i, n) = (i64::from(i), i64::from(n.max(1)));
    let mut out = [0; 3];
    for (channel, (&a, &b)) in out.iter_mut().zip(first.iter().zip(&second)) {
        let (a, b) = (i64::from(a), i64::from(b));
        *channel = u8::try_from(a - i * (a - b) / n).unwrap_or(u8::MAX);
    }
    out
}

/// Fills the `size` rectangle at `(x, y)` with `color`, clipped to `dest`: the pixels outside
/// it are never visited, and the paint is prepared once rather than per pixel, so the result is
/// that of [`Paint::put`] on every covered pixel.
pub(super) fn fill_rect(
    dest: &mut FrameBuffer,
    x: i32,
    y: i32,
    size: (u32, u32),
    color: Color,
    paint: Paint,
) {
    // Offsets past `i32::MAX` saturate there, so a box reaches `2^31` pixels at most.
    let reach = |extent: u32| extent.min(u32::MAX / 2 + 1);
    let size = (reach(size.0), reach(size.1));
    let Some(((x0, x1), (y0, y1))) = clip_rect((x, y), size, (dest.width, dest.height)) else {
        return;
    };
    let prepared = PreparedPaint::from_paint(paint);
    let width = dest.width as usize;
    for row in y0..y1 {
        let row = usize::try_from(row).unwrap_or(0);
        prepared.fill_row(color, &mut dest.pixels[row * width + x0..row * width + x1]);
    }
}

pub(super) fn with_opacity(color: Color, opacity: u8) -> Color {
    let alpha = (u32::from(color.a) * u32::from(opacity) + 127) / 255;
    Color {
        a: u8::try_from(alpha).unwrap_or(u8::MAX),
        ..color
    }
}
