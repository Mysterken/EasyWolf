//! Text pictures: layout, the built-in font and inline icons.

use super::*;
use crate::font_engine::MAX_BORDER_WIDTH;
use crate::scratch;

/// The loaded images of texts' icons (`\i[n]`) and images (`\img[path]`).
pub type InlineImages = HashMap<InlineImage, Texture>;

/// The size of `image` in `images`, `None` when it is not loaded.
pub fn image_size(images: &InlineImages, image: &InlineImage) -> Option<(u32, u32)> {
    images
        .get(image)
        .map(|texture| (texture.width, texture.height))
}

/// Width and height of `text` in `fonts`, as laid out
/// ([`crate::text_layout`]), its icons and images sized by `image_size`
/// (see [`layout_with_images`]).
pub fn text_size(
    fonts: &FontEngine,
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
) -> (u32, u32) {
    let laid_out = layout_with_images(fonts, text, image_size);
    (laid_out.width, laid_out.height)
}

/// [`text_size`] in logical pixels for a game drawn `scale` times larger than its logical
/// screen: `text` is laid out at that scale ([`layout_with_images_scaled`]) and its box divided
/// by it, truncated. Game.exe measures a 320 x 240 game's text on its 2x surface, where a
/// border is a screen pixel, so `\E` adds 1 logical pixel per glyph there and 2 at 1x
///.
pub fn text_size_scaled(
    fonts: &FontEngine,
    text: &ExpandedText,
    image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
    scale: u32,
) -> (u32, u32) {
    let scale = scale.max(1);
    let laid_out = layout_with_images_scaled(fonts, text, image_size, scale);
    (laid_out.width / scale, laid_out.height / scale)
}

/// Which strokes of a text picture [`draw_text_box`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextPass {
    /// Everything, smoothed as each glyph asks.
    Whole,
    /// The logical layer's faces and borders, one bit per pixel, with the
    /// icons and images but no shadows.
    LogicalFaces,
    /// The logical layer's shadows alone, in their colors, where the faces
    /// lie: [`logical_blocks`] moves them.
    LogicalShadows,
}

/// Draws the glyphs, rubies, icons and images of `laid_out` with the text's
/// top-left at `(x, y)`. Icons and images keep their colors; the picture's
/// opacity, tint and blend apply to them as to its images. Rubies take the
/// text's color, as `\c` colors are not drawn in pictures either. On the
/// logical layer every glyph is drawn without smoothing, whatever its `\A`.
pub(super) fn draw_text_box(
    dest: &mut FrameBuffer,
    laid_out: TextView<'_>,
    fonts: &FontEngine,
    images: &InlineImages,
    (x, y): (i32, i32),
    (paint, pass): (Paint, TextPass),
) {
    if pass != TextPass::LogicalShadows {
        for icon in laid_out.images {
            if let Some(texture) = images.get(&icon.image) {
                let whole = Rect::new(0, 0, texture.width, texture.height);
                let at = (x.saturating_add(icon.x), y.saturating_add(icon.y));
                draw_scaled(
                    dest,
                    texture,
                    whole,
                    at.0,
                    at.1,
                    (icon.width, icon.height),
                    paint,
                );
            }
        }
    }
    // Text without a `\c[n]` takes row 0 of the game's own "Text Colors" (the colour its
    // messages use), white when the game has no table.
    let color = Color {
        a: paint.opacity,
        ..paint.tinted(fonts.palette_color(0).unwrap_or(PICTURE_TEXT))
    };
    // A `\c[n]` row the palette lacks is black; with no palette it is the default text color.
    let missing_row = if fonts.palette_color(0).is_some() {
        Color::BLACK
    } else {
        PICTURE_TEXT
    };
    // A shadow's own pass draws it as a face in its color.
    let shadow_of = |shadow: Color, face: Color| Color {
        a: u8::try_from((u32::from(shadow.a) * u32::from(face.a) + 127) / 255).unwrap_or(u8::MAX),
        ..shadow
    };
    for glyph in laid_out.glyphs {
        let at = (x.saturating_add(glyph.x), y.saturating_add(glyph.y));
        let face = if glyph.style.font_color == 0 {
            color
        } else {
            // The game's own "Text Colors" first (a game may define a row the defaults lack,
            // like row 16, which can be black).
            let row = glyph.style.font_color;
            Color {
                a: paint.opacity,
                ..paint.tinted(fonts.palette_color(row).unwrap_or(missing_row))
            }
        };
        let painted = fonts.paint_for(&glyph.style, face);
        let painted = match pass {
            TextPass::Whole => GlyphPaint {
                smooth: glyph.style.smooth,
                ..painted
            },
            TextPass::LogicalFaces => GlyphPaint {
                smooth: false,
                shadow: None,
                ..painted
            },
            TextPass::LogicalShadows => {
                let Some(shadow) = painted.shadow else {
                    continue;
                };
                GlyphPaint {
                    color: shadow_of(shadow, face),
                    border: None,
                    shadow: None,
                    smooth: false,
                }
            }
        };
        fonts.draw_glyph_painted(dest, at, glyph.font, glyph.c, glyph.size, &painted);
    }
    for ruby in laid_out.rubies {
        for (c, gx, gy) in ruby.glyphs() {
            let at = (x.saturating_add(gx), y.saturating_add(gy));
            let shadow = fonts.text_shadow().then_some(Color::BLACK);
            let painted = match pass {
                TextPass::Whole => GlyphPaint {
                    shadow,
                    ..GlyphPaint::new(color)
                },
                TextPass::LogicalFaces => GlyphPaint {
                    smooth: false,
                    ..GlyphPaint::new(color)
                },
                TextPass::LogicalShadows => {
                    let Some(shadow) = shadow else {
                        continue;
                    };
                    GlyphPaint {
                        smooth: false,
                        ..GlyphPaint::new(shadow_of(shadow, color))
                    }
                }
            };
            fonts.draw_glyph_painted(dest, at, ruby.font, c, ruby.size, &painted);
        }
    }
}

/// Draws a text picture on the logical layer:
/// Game.exe's picture text is laid out and rasterised at the logical screen's
/// size (font size at logical size, one bit per pixel), and that layer is
/// enlarged `scale` times, nearest, with the scene; its shadow is a single
/// presentation pixel down and right of the enlarged face
/// ([`logical_blocks`]). `(x, y)` is the picture's logical position; the
/// box, its anchor and zoom are all worked out in logical pixels first.
/// `text` is the picture's text laid out on the logical layer
/// ([`TextMode::Logical`]).
pub(super) fn draw_logical_text(
    dest: &mut FrameBuffer,
    (fonts, images, text): (&FontEngine, &InlineImages, &mut TextEntry),
    (picture, look): (&Picture, &PictureLook),
    (x, y): (i32, i32),
    (paint, scale): (Paint, u32),
) {
    let (w, h) = (text.layout.width, text.layout.height);
    // Only what the picture's typewriter has typed shows; the box is the whole text's.
    let Some(texture) = text.logical_texture(picture.text_reveal(), fonts, images, scale) else {
        return;
    };
    let whole = Rect::new(0, 0, texture.width, texture.height);
    let factor = to_i32(scale);
    let grow = |(px, py): (i32, i32)| (px.saturating_mul(factor), py.saturating_mul(factor));
    let zoomed = (look.zoom_width, look.zoom_height);
    if look.angle % FULL_TURN != 0 {
        let percent = |percent: i32| f64::from(percent.max(0)) * 0.01;
        let turn = Rotation {
            pivot: grow(rotation_pivot(picture.anchor, (x, y), (w, h), zoomed)),
            scale: (percent(zoomed.0), percent(zoomed.1)),
            flip: (false, false),
            angle: look.angle,
        };
        draw_rotated(dest, texture, whole, turn, paint);
        return;
    }
    let part = |size: u32, percent: i32| {
        let scaled = i64::from(size) * i64::from(percent.max(0)) / 100;
        u32::try_from(scaled).unwrap_or(0)
    };
    let size = (part(w, zoomed.0), part(h, zoomed.1));
    if size.0 == 0 || size.1 == 0 {
        return;
    }
    // The anchor works on the enlarged box, so half of an odd height is half
    // a logical pixel (a centered line of 9 pixels sits at 4.5).
    let (dx, dy) = picture.anchor.top_left_offset(
        to_i32(size.0.saturating_mul(scale)),
        to_i32(size.1.saturating_mul(scale)),
    );
    let (at_x, at_y) = grow((x, y));
    draw_scaled(
        dest,
        texture,
        whole,
        at_x.saturating_add(dx),
        at_y.saturating_add(dy),
        (
            part(texture.width, zoomed.0),
            part(texture.height, zoomed.1),
        ),
        paint,
    );
}

/// The logical layer's `faces` and `shadows` (same size) on the presentation
/// surface: every pixel a `scale` x `scale` block, the shadows `distance`
/// presentation pixels down and right of the faces and under them. The
/// result is `distance` pixels larger each way for the shadow's overhang.
pub(super) fn logical_blocks(
    shadows: &Texture,
    faces: &Texture,
    scale: u32,
    distance: u32,
) -> Texture {
    let mut canvas = FrameBuffer::new(
        faces.width.saturating_mul(scale).saturating_add(distance),
        faces.height.saturating_mul(scale).saturating_add(distance),
    );
    canvas.clear(Color::TRANSPARENT);
    for (layer, offset) in [(shadows, distance), (faces, 0)] {
        for py in 0..layer.height {
            for px in 0..layer.width {
                let color = layer.get_pixel(px, py);
                if color.a == 0 {
                    continue;
                }
                let (left, top) = (px * scale + offset, py * scale + offset);
                blend_square(&mut canvas, (left, top), scale, color);
            }
        }
    }
    Texture::from_rgba(canvas.width, canvas.height, canvas.pixels).unwrap_or_default()
}

/// The glyphs of `laid_out` in white on a transparent image its size, for
/// turning: tint, opacity and blend apply when it is
/// drawn.
pub(super) fn text_texture(
    laid_out: TextView<'_>,
    fonts: &FontEngine,
    images: &InlineImages,
    pass: TextPass,
) -> Texture {
    let mut canvas = FrameBuffer::new(laid_out.width, laid_out.height);
    canvas.clear(Color::TRANSPARENT);
    let paint = Paint {
        opacity: u8::MAX,
        color: [FULL_PERCENT; 3],
        tint: [0; 3],
        blend: BlendMode::Normal,
        pma: Pma::Off,
        centre: false,
    };
    draw_text_box(&mut canvas, laid_out, fonts, images, (0, 0), (paint, pass));
    Texture::from_rgba(canvas.width, canvas.height, canvas.pixels).unwrap_or_default()
}

/// Blends `color` over the `size` x `size` square of `canvas` whose top-left is `(left, top)`.
fn blend_square(canvas: &mut FrameBuffer, (left, top): (u32, u32), size: u32, color: Color) {
    for dy in 0..size {
        for dx in 0..size {
            canvas.blend_pixel(to_i32(left + dx), to_i32(top + dy), color);
        }
    }
}

/// The box, relative to the text's top-left, that holds what `laid_out` draws: `(left, top,
/// right, bottom)`, `None` when nothing is drawn. Each character has its own square, grown by
/// a quarter for a glyph that leans out of it and by the border and shadow. A blank has none, so
/// the box is where the letters are rather than the whole layout box.
pub(super) fn ink_bounds(
    laid_out: TextView<'_>,
    fonts: &FontEngine,
) -> Option<(i64, i64, i64, i64)> {
    let shadow = i64::from(fonts.shadow_distance());
    let square = |(x, y): (i32, i32), size: i32, (w, h): (i64, i64), border: i64| {
        let (x, y) = (i64::from(x), i64::from(y));
        let lean = i64::from(size.max(0)) / 4 + border;
        (
            x - lean,
            y - lean,
            x + w + lean + shadow,
            y + h + lean + shadow,
        )
    };
    let border = |width: u8| i64::from(width.min(MAX_BORDER_WIDTH));
    let widest = laid_out
        .glyphs
        .iter()
        .map(|glyph| border(glyph.style.border_width))
        .max()
        .unwrap_or(0);
    let glyphs = laid_out
        .glyphs
        .iter()
        .filter(|glyph| !glyph.c.is_whitespace())
        .map(|glyph| {
            let side = i64::from(glyph.size.max(0));
            let border = border(glyph.style.border_width);
            square((glyph.x, glyph.y), glyph.size, (side, side), border)
        });
    let rubies = laid_out.rubies.iter().map(|ruby| {
        let side = i64::from(ruby.size.max(0));
        let along = ruby.offsets.iter().copied().max().unwrap_or(0);
        let width = side + i64::from(along.max(0));
        square((ruby.x, ruby.y), ruby.size, (width, side), widest)
    });
    let images = laid_out.images.iter().map(|image| {
        let size = (i64::from(image.width), i64::from(image.height));
        square((image.x, image.y), 0, size, 0)
    });
    glyphs
        .chain(rubies)
        .chain(images)
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// How far a stroke of `laid_out` can reach past its layout box on any side:
/// a glyph's size (a large glyph's outline rises above or hangs below the
/// line, and the box is only as tall as the line), plus the widest border
/// and the shadow's offset.
fn overhang_bound(laid_out: TextView<'_>, fonts: &FontEngine) -> u32 {
    let size = |size: i32| u32::try_from(size).unwrap_or(0);
    let em = laid_out
        .glyphs
        .iter()
        .map(|glyph| size(glyph.size))
        .chain(laid_out.rubies.iter().map(|ruby| size(ruby.size)))
        .max()
        .unwrap_or(0);
    let border = laid_out
        .glyphs
        .iter()
        .map(|glyph| u32::from(glyph.style.border_width))
        .max()
        .unwrap_or(0)
        .min(u32::from(MAX_BORDER_WIDTH));
    let shadow = u32::try_from(fonts.shadow_distance()).unwrap_or(1);
    em.saturating_add(border).saturating_add(shadow)
}

/// [`text_texture`] with what lies outside the layout box kept: glyphs
/// taller than their line, borders, shadows and rubies reach past
/// `(0, 0)..(width, height)`, and a turned or stretched picture must not cut
/// them off there.
///
/// Returns the texture and its `(x, y)` margin: the texture is `2 * margin`
/// larger than the layout box each way, with the box's top-left at
/// `(margin.0, margin.1)`, so its middle pixel is the box's middle pixel too
/// (rotation pivots on it). The margin is the smallest symmetric one that
/// holds every drawn pixel, `(0, 0)` for text that stays inside its box:
/// the texture is then [`text_texture`]'s.
pub(super) fn padded_text_texture(
    laid_out: TextView<'_>,
    fonts: &FontEngine,
    images: &InlineImages,
    pass: TextPass,
) -> (Texture, (u32, u32)) {
    let reach = overhang_bound(laid_out, fonts);
    let (w, h) = (laid_out.width, laid_out.height);
    let size = (
        w.saturating_add(reach.saturating_mul(2)),
        h.saturating_add(reach.saturating_mul(2)),
    );
    let (pixels, (width, height), margin) =
        scratch::with_frame(size, Color::TRANSPARENT, |canvas| {
            let paint = Paint {
                opacity: u8::MAX,
                color: [FULL_PERCENT; 3],
                tint: [0; 3],
                blend: BlendMode::Normal,
                pma: Pma::Off,
                centre: false,
            };
            let origin = to_i32(reach);
            draw_text_box(
                canvas,
                laid_out,
                fonts,
                images,
                (origin, origin),
                (paint, pass),
            );
            // How far the drawn pixels leave the box on each side; the box itself
            // counts as drawn, so the margin is never negative.
            let (mut left, mut top, mut right, mut bottom) = (reach, reach, reach + w, reach + h);
            for (y, row) in
                (0..canvas.height).zip(canvas.pixels.chunks(canvas.width.max(1) as usize))
            {
                for (x, pixel) in (0..canvas.width).zip(row) {
                    if pixel.a != 0 {
                        left = left.min(x);
                        top = top.min(y);
                        right = right.max(x + 1);
                        bottom = bottom.max(y + 1);
                    }
                }
            }
            let margin = (
                (reach - left).max(right - (reach + w)),
                (reach - top).max(bottom - (reach + h)),
            );
            let (x0, y0) = (reach - margin.0, reach - margin.1);
            let (width, height) = (w + 2 * margin.0, h + 2 * margin.1);
            let mut pixels = Vec::with_capacity(width as usize * height as usize);
            for y in y0..y0 + height {
                let start = (y * canvas.width + x0) as usize;
                pixels.extend_from_slice(&canvas.pixels[start..start + width as usize]);
            }
            (pixels, (width, height), margin)
        });
    (
        Texture::from_rgba(width, height, pixels).unwrap_or_default(),
        margin,
    )
}
