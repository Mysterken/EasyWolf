//! Picture layer: the engine's pictures (command 150), drawn over the map
//! and under the message windows, in ascending picture ID.
//!
//! - file pictures: the cell `pattern` of their image (cut into
//!   `divisions`), scaled by their zoom (nearest neighbour);
//! - window pictures: their image cut into 3 x 3 equal cells, corners kept,
//!   edges and middle stretched to the window size (`WindowBase.png` is an
//!   18 x 18 frame of 6-pixel cells); the names Game.exe draws itself
//!   ([`Shape`]: `<SQUARE>`, `<SQUARE>FRAME`, `<GRADX-…>`, `<GRADY-…>`)
//!   are drawn tinted by the picture's color;
//! - text pictures: the built-in 8 x 8 font, placed by their layout codes
//!   and aligned as Game.exe does ([`crate::text_layout`]).
//!
//! Every picture is placed by its anchor, moved by its effect offset (shift
//! and shake, command 290), and drawn with its opacity, its effect tint
//! added to each channel, and its blend mode (add, subtract and multiply
//! weighted by the pixel's alpha; Game.exe's exact formulas are not confirmed).
//! Not drawn yet: angle, the picture's own color (except on shapes), text
//! zoom, and the shapes `<LINE>`, `<LINE-n>`, `<CIRCLE>`, `<TRI-…>`. A file
//! whose image is not loaded is skipped.

use std::collections::HashMap;

use wolf_core::picture::{BlendMode, Picture, PictureSource, Pictures};
use wolf_core::text_codes::ExpandedText;

use crate::color::Color;
use crate::font::draw_char_scaled;
use crate::framebuffer::FrameBuffer;
use crate::text_layout::{TextLayout, layout};
use crate::texture::{Rect, Texture};

/// Window file name of a plain rectangle.
pub const SQUARE: &str = "<SQUARE>";
/// Marks a `<SQUARE>` drawn as an outline when found anywhere in its name.
const FRAME: &str = "FRAME";
/// Prefixes of the gradient names, `<GRADX-rgb-rgb>` and `<GRADY-rgb-rgb>`.
const GRADIENT_X: &str = "<GRADX-";
const GRADIENT_Y: &str = "<GRADY-";
/// Length of a gradient name, in bytes; other lengths are not gradients.
const GRADIENT_NAME_LEN: usize = 15;
/// Byte positions of a gradient name's six color digits.
const GRADIENT_DIGITS: [usize; 6] = [7, 8, 9, 11, 12, 13];
/// Value of one step of a gradient color digit.
const GRADIENT_DIGIT_STEP: i32 = 29;

/// A window picture Game.exe draws itself rather than loading its name as
/// an image (drawn ).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `<SQUARE>...`: a white rectangle the window's size, or its 1-pixel
    /// outline when the name holds `FRAME`.
    Square { filled: bool },
    /// `<GRADX-rgb-rgb>`: columns from the first color, left, toward the
    /// second.
    GradientX([u8; 3], [u8; 3]),
    /// `<GRADY-rgb-rgb>`: rows from the first color, top, toward the second.
    GradientY([u8; 3], [u8; 3]),
}

/// The shape a window picture named `name` draws, if any. Game.exe reads
/// `name`'s bytes: `<SQUARE>` at the start; `<GRADX-` or `<GRADY-` at the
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
fn atoi(bytes: &[u8]) -> i32 {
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
/// Text color of text pictures.
pub const PICTURE_TEXT: Color = Color::WHITE;

/// Draws every picture of `pictures` onto `dest`, lowest ID first. Images
/// come from `textures`, keyed by file name; `scroll` is the camera's
/// top-left, for pictures linked to the map scroll.
pub fn render_pictures(
    dest: &mut FrameBuffer,
    pictures: &Pictures,
    textures: &HashMap<String, Texture>,
    scroll: (i32, i32),
) {
    for (_, picture) in pictures.iter() {
        draw_picture(dest, picture, textures, scroll);
    }
}

/// Draws one picture.
pub fn draw_picture(
    dest: &mut FrameBuffer,
    picture: &Picture,
    textures: &HashMap<String, Texture>,
    scroll: (i32, i32),
) {
    let look = &picture.look;
    let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
    if opacity == 0 {
        return;
    }
    let paint = Paint {
        opacity,
        tint: picture.effects.tint(),
        blend: picture.blend,
    };
    let (shift_x, shift_y) = picture.effects.offset();
    let (x, y) = (
        look.x.saturating_add(shift_x),
        look.y.saturating_add(shift_y),
    );
    let (x, y) = if picture.link_to_scroll {
        (x.saturating_sub(scroll.0), y.saturating_sub(scroll.1))
    } else {
        (x, y)
    };
    let zoom = |size: u32, percent: i32| {
        let scaled = i64::from(size) * i64::from(percent.max(0)) / 100;
        u32::try_from(scaled).unwrap_or(0)
    };
    match &picture.source {
        PictureSource::File(file) => {
            let Some(texture) = textures.get(file) else {
                return;
            };
            let cell = pattern_cell(texture, picture.divisions, picture.pattern);
            let (w, h) = (
                zoom(cell.width, look.zoom_width),
                zoom(cell.height, look.zoom_height),
            );
            let (dx, dy) = picture.anchor.top_left_offset(to_i32(w), to_i32(h));
            draw_scaled(dest, texture, cell, x + dx, y + dy, (w, h), paint);
        }
        PictureSource::Window {
            file,
            width,
            height,
        } => {
            let size = (
                zoom(u32::try_from(*width).unwrap_or(0), look.zoom_width),
                zoom(u32::try_from(*height).unwrap_or(0), look.zoom_height),
            );
            let (dx, dy) = picture
                .anchor
                .top_left_offset(to_i32(size.0), to_i32(size.1));
            let (left, top) = (x + dx, y + dy);
            if let Some(shape) = shape(file) {
                draw_shape(dest, shape, (left, top), size, look.color, paint);
            } else if let Some(texture) = textures.get(file) {
                draw_window(dest, texture, left, top, size, paint);
            }
        }
        PictureSource::Text(text) => {
            let laid_out = layout(text);
            let (w, h) = (laid_out.width, laid_out.height);
            let (dx, dy) = picture.anchor.top_left_offset(to_i32(w), to_i32(h));
            draw_text_box(dest, &laid_out, x + dx, y + dy, paint);
        }
    }
}

/// Width and height of `text` in the built-in font, as laid out
/// ([`crate::text_layout`]).
pub fn text_size(text: &ExpandedText) -> (u32, u32) {
    let laid_out = layout(text);
    (laid_out.width, laid_out.height)
}

/// Draws the glyphs of `laid_out` with the text's top-left at `(x, y)`.
fn draw_text_box(dest: &mut FrameBuffer, laid_out: &TextLayout, x: i32, y: i32, paint: Paint) {
    let color = Color {
        a: paint.opacity,
        ..paint.tinted(PICTURE_TEXT)
    };
    for glyph in &laid_out.glyphs {
        draw_char_scaled(
            dest,
            x.saturating_add(glyph.x),
            y.saturating_add(glyph.y),
            glyph.c,
            glyph.scale,
            color,
        );
    }
}

/// The `pattern`-th cell (1-based, row by row) of `texture` cut into
/// `divisions`; the first cell for patterns out of range.
fn pattern_cell(texture: &Texture, divisions: (u32, u32), pattern: i32) -> Rect {
    let (columns, rows) = (divisions.0.max(1), divisions.1.max(1));
    let (w, h) = (texture.width / columns, texture.height / rows);
    let index = u32::try_from(pattern.saturating_sub(1))
        .ok()
        .filter(|&i| i < columns * rows)
        .unwrap_or(0);
    Rect::new((index % columns) * w, (index / columns) * h, w, h)
}

/// Draws `src` of `texture` scaled to `size` with its top-left at `(x, y)`.
fn draw_scaled(
    dest: &mut FrameBuffer,
    texture: &Texture,
    src: Rect,
    x: i32,
    y: i32,
    size: (u32, u32),
    paint: Paint,
) {
    let (w, h) = size;
    if w == 0 || h == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    if (w, h) == (src.width, src.height) && paint.is_plain() {
        texture.blit_rect_with_opacity(dest, x, y, src, paint.opacity);
        return;
    }
    for row in 0..h {
        let dy = y.saturating_add(to_i32(row));
        if dy < 0 || u32::try_from(dy).is_ok_and(|dy| dy >= dest.height) {
            continue;
        }
        let sy = src.y + row * src.height / h;
        for col in 0..w {
            let sx = src.x + col * src.width / w;
            paint.put(
                dest,
                x.saturating_add(to_i32(col)),
                dy,
                texture.get_pixel(sx, sy),
            );
        }
    }
}

/// Draws `texture` as a window of `size` at `(x, y)`: cut into 3 x 3 equal
/// cells, corners unscaled, edges stretched along their side, the middle
/// stretched both ways. Windows smaller than two corners are drawn as the
/// whole image scaled.
fn draw_window(
    dest: &mut FrameBuffer,
    texture: &Texture,
    x: i32,
    y: i32,
    size: (u32, u32),
    paint: Paint,
) {
    let (cw, ch) = (texture.width / 3, texture.height / 3);
    let (w, h) = size;
    if cw == 0 || ch == 0 || w < 2 * cw || h < 2 * ch {
        let whole = Rect::new(0, 0, texture.width, texture.height);
        draw_scaled(dest, texture, whole, x, y, size, paint);
        return;
    }
    // Source and destination spans of the three columns and rows.
    let columns = [
        (0, cw, 0, cw),
        (cw, cw, cw, w - 2 * cw),
        (2 * cw, cw, w - cw, cw),
    ];
    let rows = [
        (0, ch, 0, ch),
        (ch, ch, ch, h - 2 * ch),
        (2 * ch, ch, h - ch, ch),
    ];
    for &(sy, sh, dy, dh) in &rows {
        for &(sx, sw, dx, dw) in &columns {
            let src = Rect::new(sx, sy, sw, sh);
            let at = (x.saturating_add(to_i32(dx)), y.saturating_add(to_i32(dy)));
            draw_scaled(dest, texture, src, at.0, at.1, (dw, dh), paint);
        }
    }
}

/// Draws `shape` over the window at `(x, y)` of `size`, each channel scaled
/// by the picture's color percentage (provisional: Game.exe's draw-bright
/// for shapes is not confirmed).
fn draw_shape(
    dest: &mut FrameBuffer,
    shape: Shape,
    (x, y): (i32, i32),
    size: (u32, u32),
    percent: [i32; 3],
    paint: Paint,
) {
    let color = |rgb: [u8; 3]| {
        let scale = |channel: u8, percent: i32| {
            u8::try_from(i32::from(channel) * percent.clamp(0, 100) / 100).unwrap_or(u8::MAX)
        };
        Color::rgb(
            scale(rgb[0], percent[0]),
            scale(rgb[1], percent[1]),
            scale(rgb[2], percent[2]),
        )
    };
    let white = color([u8::MAX; 3]);
    let (w, h) = size;
    match shape {
        Shape::Square { filled: true } => fill_rect(dest, x, y, size, white, paint),
        Shape::Square { filled: false } => {
            if w == 0 || h == 0 {
                return;
            }
            let (right, bottom) = (
                x.saturating_add(to_i32(w) - 1),
                y.saturating_add(to_i32(h) - 1),
            );
            fill_rect(dest, x, y, (w, 1), white, paint);
            fill_rect(dest, x, bottom, (w, 1), white, paint);
            fill_rect(dest, x, y, (1, h), white, paint);
            fill_rect(dest, right, y, (1, h), white, paint);
        }
        Shape::GradientX(first, second) => {
            for i in 0..w {
                let strip = color(gradient_step(first, second, i, w));
                fill_rect(dest, x.saturating_add(to_i32(i)), y, (1, h), strip, paint);
            }
        }
        Shape::GradientY(first, second) => {
            for i in 0..h {
                let strip = color(gradient_step(first, second, i, h));
                fill_rect(dest, x, y.saturating_add(to_i32(i)), (w, 1), strip, paint);
            }
        }
    }
}

/// Color of strip `i` of `n` of a gradient:
/// `first - i * (first - second) / n` per channel, truncated. Game.exe paints
/// strips one pixel (times the resolution multiplier) wide, then the rest
/// of the extent in `second`, nothing at multiplier 1.
fn gradient_step(first: [u8; 3], second: [u8; 3], i: u32, n: u32) -> [u8; 3] {
    let (i, n) = (i64::from(i), i64::from(n.max(1)));
    let mut out = [0; 3];
    for (channel, (&a, &b)) in out.iter_mut().zip(first.iter().zip(&second)) {
        let (a, b) = (i64::from(a), i64::from(b));
        *channel = u8::try_from(a - i * (a - b) / n).unwrap_or(u8::MAX);
    }
    out
}

fn fill_rect(dest: &mut FrameBuffer, x: i32, y: i32, size: (u32, u32), color: Color, paint: Paint) {
    for row in 0..size.1 {
        for col in 0..size.0 {
            paint.put(
                dest,
                x.saturating_add(to_i32(col)),
                y.saturating_add(to_i32(row)),
                color,
            );
        }
    }
}

fn with_opacity(color: Color, opacity: u8) -> Color {
    let alpha = (u32::from(color.a) * u32::from(opacity) + 127) / 255;
    Color {
        a: u8::try_from(alpha).unwrap_or(u8::MAX),
        ..color
    }
}

/// How a picture's pixels reach the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Paint {
    opacity: u8,
    /// Added to red, green and blue (effect tint, `0..=255` scale).
    tint: [i32; 3],
    blend: BlendMode,
}

impl Paint {
    /// Plain source-over drawing, without tint.
    fn is_plain(&self) -> bool {
        self.tint == [0; 3] && self.blend == BlendMode::Normal
    }

    /// `color` with the tint added to each channel.
    fn tinted(&self, color: Color) -> Color {
        let channel = |value: u8, tint: i32| {
            u8::try_from((i32::from(value) + tint).clamp(0, 255)).unwrap_or(u8::MAX)
        };
        Color {
            r: channel(color.r, self.tint[0]),
            g: channel(color.g, self.tint[1]),
            b: channel(color.b, self.tint[2]),
            a: color.a,
        }
    }

    /// Draws source pixel `color` at `(x, y)`: tinted, its alpha scaled by
    /// the opacity, then blended.
    fn put(&self, dest: &mut FrameBuffer, x: i32, y: i32, color: Color) {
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

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::picture::{Anchor, PictureAction, PictureChange, PictureCommand, PictureSource};
    use wolf_core::picture_effect::PictureEffect;
    use wolf_core::text_codes::expand;

    fn show(pictures: &mut Pictures, id: i32, source: PictureSource, change: PictureChange) {
        pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show { source, change },
        });
    }

    fn at(x: i32, y: i32) -> PictureChange {
        PictureChange {
            x: Some(x),
            y: Some(y),
            ..PictureChange::default()
        }
    }

    fn solid(width: u32, height: u32, color: Color) -> Texture {
        let pixels = vec![color; (width * height) as usize];
        Texture::from_rgba(width, height, pixels).unwrap()
    }

    fn textures(entries: &[(&str, Texture)]) -> HashMap<String, Texture> {
        entries
            .iter()
            .map(|(name, texture)| ((*name).to_owned(), texture.clone()))
            .collect()
    }

    fn file(name: &str) -> PictureSource {
        PictureSource::File(name.to_owned())
    }

    fn effect(pictures: &mut Pictures, id: i32, effect: PictureEffect) {
        pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Effect(effect),
        });
    }

    fn channels(r: i32, g: i32, b: i32) -> [i32; 3] {
        [r, g, b].map(PictureEffect::channel)
    }

    #[test]
    fn effects_shift_and_tint_pictures() {
        let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, file("gray.png"), at(0, 0));
        effect(
            &mut pictures,
            1,
            PictureEffect::Shift {
                x: 4,
                y: 3,
                duration: 0,
            },
        );
        effect(
            &mut pictures,
            1,
            PictureEffect::AdjustColor {
                color: channels(100, 0, -100),
                duration: 0,
            },
        );
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(&mut fb, &pictures, &images, (0, 0));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK), "moved away");
        // +254 red clamps to 255, -254 blue clamps to 0.
        assert_eq!(fb.get_pixel(4, 3), Some(Color::rgb(255, 100, 0)));
        assert_eq!(fb.get_pixel(5, 4), Some(Color::rgb(255, 100, 0)));
    }

    #[test]
    fn blend_modes_add_subtract_and_multiply() {
        let images = textures(&[("gray.png", solid(1, 1, Color::rgb(100, 100, 100)))]);
        let base = Color::rgb(50, 120, 200);
        let drawn = |code: i32, tint: Option<[i32; 3]>| {
            let mut pictures = Pictures::new();
            let change = PictureChange {
                blend: BlendMode::from_code(code),
                ..at(0, 0)
            };
            show(&mut pictures, 1, file("gray.png"), change);
            if let Some(color) = tint {
                effect(
                    &mut pictures,
                    1,
                    PictureEffect::AdjustColor { color, duration: 0 },
                );
            }
            let mut fb = FrameBuffer::new(1, 1);
            fb.clear(base);
            render_pictures(&mut fb, &pictures, &images, (0, 0));
            fb.get_pixel(0, 0).unwrap()
        };
        assert_eq!(drawn(1, None), Color::rgb(150, 220, 255), "add");
        assert_eq!(drawn(2, None), Color::rgb(0, 20, 100), "subtract");
        assert_eq!(drawn(3, None), Color::rgb(19, 47, 78), "multiply");
        // The Base System hides add-blended cursors by tinting them black.
        assert_eq!(drawn(1, Some(channels(-100, -100, -100))), base);
    }

    #[test]
    fn higher_ids_draw_on_top() {
        let images = textures(&[
            ("red.png", solid(4, 4, Color::RED)),
            ("blue.png", solid(4, 4, Color::BLUE)),
        ]);
        let mut pictures = Pictures::new();
        show(&mut pictures, 9, file("blue.png"), at(2, 2));
        show(&mut pictures, 3, file("red.png"), at(0, 0));
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(&mut fb, &pictures, &images, (0, 0));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(3, 3), Some(Color::BLUE), "9 over 3");
        assert_eq!(fb.get_pixel(6, 6), Some(Color::BLACK));
    }

    #[test]
    fn anchor_zoom_and_opacity_place_file_pictures() {
        let images = textures(&[("face.png", solid(4, 2, Color::WHITE))]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(Anchor::Center),
            zoom_width: Some(200),
            zoom_height: Some(200),
            opacity: Some(128),
            ..at(10, 10)
        };
        show(&mut pictures, 1, file("face.png"), change);
        let mut fb = FrameBuffer::new(20, 20);
        render_pictures(&mut fb, &pictures, &images, (0, 0));
        // 8 x 4 centered on (10, 10): x 6..14, y 8..12, half white.
        let half = fb.get_pixel(6, 8).unwrap();
        assert_eq!((half.r, half.a), (128, 255));
        assert_eq!(fb.get_pixel(13, 11), Some(half));
        for (x, y) in [(5, 8), (14, 8), (6, 7), (6, 12)] {
            assert_eq!(fb.get_pixel(x, y), Some(Color::BLACK), "({x}, {y})");
        }
    }

    #[test]
    fn patterns_pick_a_cell() {
        // Two cells across: left red, right green.
        let mut pixels = vec![Color::RED; 8];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            if i % 4 >= 2 {
                *pixel = Color::GREEN;
            }
        }
        let sheet = Texture::from_rgba(4, 2, pixels).unwrap();
        let images = textures(&[("sheet.png", sheet)]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            divisions: Some((2, 1)),
            pattern: Some(2),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("sheet.png"), change);
        let mut fb = FrameBuffer::new(4, 2);
        render_pictures(&mut fb, &pictures, &images, (0, 0));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK), "one cell wide");
    }

    #[test]
    fn windows_stretch_their_middle_and_keep_corners() {
        // 3 x 3 image: white corners, grey edges, blue middle.
        let grey = Color::rgb(128, 128, 128);
        let pixels = (0..9)
            .map(|i| match i {
                4 => Color::BLUE,
                0 | 2 | 6 | 8 => Color::WHITE,
                _ => grey,
            })
            .collect();
        let base = Texture::from_rgba(3, 3, pixels).unwrap();
        let images = textures(&[("SystemFile/WindowBase.png", base)]);
        let mut pictures = Pictures::new();
        let window = PictureSource::Window {
            file: "SystemFile/WindowBase.png".to_owned(),
            width: 10,
            height: 6,
        };
        show(&mut pictures, 1, window, at(1, 1));
        let mut fb = FrameBuffer::new(12, 8);
        render_pictures(&mut fb, &pictures, &images, (0, 0));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(10, 6), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(5, 1), Some(grey));
        assert_eq!(fb.get_pixel(1, 4), Some(grey));
        assert_eq!(fb.get_pixel(5, 3), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(11, 7), Some(Color::BLACK));
    }

    #[test]
    fn shapes_are_read_from_window_names() {
        let filled = Some(Shape::Square { filled: true });
        assert_eq!(shape("<SQUARE>"), filled);
        assert_eq!(shape("<SQUARE>Box"), filled);
        assert_eq!(
            shape("<SQUARE>FRAME"),
            Some(Shape::Square { filled: false })
        );
        // Sample Game CE 90: digits are worth 29, with 9 capped at 255.
        assert_eq!(
            shape("<GRADX-744-400>"),
            Some(Shape::GradientX([203, 116, 116], [116, 0, 0]))
        );
        assert_eq!(
            shape("<GRADX-999-274>"),
            Some(Shape::GradientX([255, 255, 255], [58, 203, 116]))
        );
        assert_eq!(
            shape("<GRADY-779-111>"),
            Some(Shape::GradientY([203, 203, 255], [29, 29, 29]))
        );
        // The six digits are one `atoi` number: a letter ends it, so
        // "9a9274" reads 9, the last digit.
        assert_eq!(
            shape("<GRADY-9a9-274>"),
            Some(Shape::GradientY([0, 0, 0], [0, 0, 255]))
        );
        // Only 15-byte names are gradients; the separators are not read.
        assert_eq!(shape("<GRADX-99-274>"), None);
        assert_eq!(
            shape("<GRADX-744x400>"),
            Some(Shape::GradientX([203, 116, 116], [116, 0, 0]))
        );
        assert_eq!(shape("<LINE>"), None);
        assert_eq!(shape("Picture/Box.png"), None);
    }

    #[test]
    fn frames_and_gradients_are_drawn_tinted() {
        let window = |file: &str, width, height| PictureSource::Window {
            file: file.to_owned(),
            width,
            height,
        };
        let mut pictures = Pictures::new();
        // A 4 x 3 frame at 50 % red: the outline only.
        let half_red = PictureChange {
            color: Some([50, 100, 100]),
            ..at(0, 0)
        };
        show(&mut pictures, 1, window("<SQUARE>FRAME", 4, 3), half_red);
        // White to black over 4 columns: 255 - i * 255 / 4.
        show(&mut pictures, 2, window("<GRADX-999-000>", 4, 2), at(0, 4));
        show(&mut pictures, 3, window("<GRADY-000-999>", 1, 3), at(6, 0));
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(&mut fb, &pictures, &HashMap::new(), (0, 0));
        let pink = Some(Color::rgb(127, 255, 255));
        for (x, y) in [(0, 0), (3, 0), (0, 2), (3, 2), (0, 1), (3, 1), (1, 2)] {
            assert_eq!(fb.get_pixel(x, y), pink, "edge ({x}, {y})");
        }
        assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK), "hollow");
        let row: Vec<u8> = (0..4).map(|x| fb.get_pixel(x, 5).unwrap().r).collect();
        assert_eq!(row, [255, 192, 128, 64]);
        let column: Vec<u8> = (0..3).map(|y| fb.get_pixel(6, y).unwrap().g).collect();
        assert_eq!(column, [0, 85, 170]);
    }

    #[test]
    fn squares_and_text_need_no_image() {
        let mut pictures = Pictures::new();
        let square = PictureSource::Window {
            file: SQUARE.to_owned(),
            width: 4,
            height: 4,
        };
        show(&mut pictures, 1, square, at(0, 0));
        let text = expand("<R>I\nII", |_, _| None);
        let change = PictureChange {
            anchor: Some(Anchor::TopRight),
            ..at(40, 0)
        };
        show(&mut pictures, 2, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(40, 24);
        render_pictures(&mut fb, &pictures, &HashMap::new(), (0, 0));
        assert_eq!(fb.get_pixel(3, 3), Some(Color::WHITE));
        // "II" is 16 px wide, right edge at 40: x 24..40. The right-aligned
        // "I" sits in its second cell (x 32..40); "I" lights columns 2..6.
        let lit = |x: u32, y: u32| fb.get_pixel(x, y) == Some(PICTURE_TEXT);
        assert!((0..8).any(|y| (32..40).any(|x| lit(x, y))));
        assert!(
            !(0..8).any(|y| (24..32).any(|x| lit(x, y))),
            "first line right-aligned"
        );
        assert!((10..18).any(|y| (24..32).any(|x| lit(x, y))));
    }

    #[test]
    fn scroll_linked_pictures_follow_the_camera() {
        let images = textures(&[("a.png", solid(2, 2, Color::RED))]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            link_to_scroll: true,
            ..at(10, 10)
        };
        show(&mut pictures, 1, file("a.png"), change);
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(&mut fb, &pictures, &images, (8, 8));
        assert_eq!(fb.get_pixel(2, 2), Some(Color::RED));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK));
    }
}
