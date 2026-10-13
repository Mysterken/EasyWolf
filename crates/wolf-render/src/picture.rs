//! Picture layer: the engine's pictures (command 150), drawn over the map
//! and under the message windows, in ascending picture ID.
//!
//! - file pictures: the cell `pattern` of their image (cut into
//!   `divisions`), scaled by their zoom (nearest neighbour);
//! - window pictures: their image cut into 3 x 3 equal cells, corners kept,
//!   edges and middle stretched to the window size (`WindowBase.png` is an
//!   18 x 18 frame of 6-pixel cells); `<SQUARE>` is a plain rectangle
//!   tinted by the picture's color;
//! - text pictures: the built-in 8 x 8 font, each line aligned within the
//!   text's box.
//!
//! Every picture is placed by its anchor and drawn with its opacity. Not
//! drawn yet: angle, blend modes other than normal (drawn as normal), color
//! tints of images, and text zoom. A file whose image is not loaded is
//! skipped.

use std::collections::HashMap;

use wolf_core::picture::{Picture, PictureSource, Pictures};
use wolf_core::text_codes::{Align, ExpandedText};

use crate::color::Color;
use crate::dialog::LINE_HEIGHT;
use crate::font::{GLYPH_SIZE, draw_text};
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};

/// Window file name of a plain rectangle.
pub const SQUARE: &str = "<SQUARE>";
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
    let (x, y) = if picture.link_to_scroll {
        (
            look.x.saturating_sub(scroll.0),
            look.y.saturating_sub(scroll.1),
        )
    } else {
        (look.x, look.y)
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
            draw_scaled(dest, texture, cell, x + dx, y + dy, (w, h), opacity);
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
            if file == SQUARE {
                let tint = |percent: i32| {
                    u8::try_from(255 * percent.clamp(0, 100) / 100).unwrap_or(u8::MAX)
                };
                let [r, g, b] = look.color.map(tint);
                fill_rect(dest, left, top, size, Color::rgba(r, g, b, opacity));
            } else if let Some(texture) = textures.get(file) {
                draw_window(dest, texture, left, top, size, opacity);
            }
        }
        PictureSource::Text(text) => {
            let (w, h) = text_size(text);
            let (dx, dy) = picture.anchor.top_left_offset(to_i32(w), to_i32(h));
            draw_text_box(dest, text, x + dx, y + dy, w, opacity);
        }
    }
}

/// Width and height of `text` in the built-in font.
pub fn text_size(text: &ExpandedText) -> (u32, u32) {
    let columns = text
        .lines
        .iter()
        .map(|line| line.text.chars().count())
        .max()
        .unwrap_or(0);
    let width = u32::try_from(columns)
        .unwrap_or(u32::MAX)
        .saturating_mul(GLYPH_SIZE);
    let lines = u32::try_from(text.lines.len()).unwrap_or(u32::MAX);
    (width, lines.saturating_mul(LINE_HEIGHT))
}

fn draw_text_box(
    dest: &mut FrameBuffer,
    text: &ExpandedText,
    x: i32,
    y: i32,
    width: u32,
    opacity: u8,
) {
    let color = Color {
        a: opacity,
        ..PICTURE_TEXT
    };
    for (row, line) in (0..).zip(&text.lines) {
        let line_width = u32::try_from(line.text.chars().count())
            .unwrap_or(u32::MAX)
            .saturating_mul(GLYPH_SIZE);
        let free = to_i32(width.saturating_sub(line_width));
        let offset = match line.align {
            Align::Left => 0,
            Align::Center => free / 2,
            Align::Right => free,
        };
        let line_y = y.saturating_add(row * to_i32(LINE_HEIGHT));
        draw_text(dest, x.saturating_add(offset), line_y, &line.text, color);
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
    opacity: u8,
) {
    let (w, h) = size;
    if w == 0 || h == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    if (w, h) == (src.width, src.height) {
        texture.blit_rect_with_opacity(dest, x, y, src, opacity);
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
            let color = with_opacity(texture.get_pixel(sx, sy), opacity);
            dest.blend_pixel(x.saturating_add(to_i32(col)), dy, color);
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
    opacity: u8,
) {
    let (cw, ch) = (texture.width / 3, texture.height / 3);
    let (w, h) = size;
    if cw == 0 || ch == 0 || w < 2 * cw || h < 2 * ch {
        let whole = Rect::new(0, 0, texture.width, texture.height);
        draw_scaled(dest, texture, whole, x, y, size, opacity);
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
            draw_scaled(dest, texture, src, at.0, at.1, (dw, dh), opacity);
        }
    }
}

fn fill_rect(dest: &mut FrameBuffer, x: i32, y: i32, size: (u32, u32), color: Color) {
    for row in 0..size.1 {
        for col in 0..size.0 {
            dest.blend_pixel(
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

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::picture::{Anchor, PictureAction, PictureChange, PictureCommand, PictureSource};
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
