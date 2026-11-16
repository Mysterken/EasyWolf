//! Picture layer: the engine's pictures (command 150), drawn over the map
//! and under the message windows, in ascending picture ID.
//!
//! - file pictures: the cell `pattern` of their image (cut into
//!   `divisions`), scaled by their zoom (nearest neighbour);
//! - window pictures: their image cut into 3 x 3 equal cells, corners kept,
//!   edges and middle stretched to the window size (`WindowBase.png` is an
//!   18 x 18 frame of 6-pixel cells); the names Game.exe draws itself
//!   ([`Shape`]: `<SQUARE>`, `<LINE>`, `<LINE-n>`, `<CIRCLE>`, `<TRI-…>`,
//!   `<GRADX-…>`, `<GRADY-…>`, `FRAME` for outlines) are drawn tinted by
//!   the picture's color;
//! - text pictures: the built-in 8 x 8 font and the icons (`\i[n]`),
//!   placed by their layout codes and aligned as Game.exe does
//!   ([`crate::text_layout`]).
//!
//! Every picture is placed by its anchor, moved by its effect offset (shift
//! and shake, command 290), and drawn with its opacity, its effect tint
//! added to each channel, and its blend mode (add, subtract and multiply
//! weighted by the pixel's alpha; Game.exe's exact formulas are not confirmed).
//! File and text pictures turn by their angle about the center of their
//! anchored box (`draw_rotated`); free-transform file pictures stretch
//! their cell to their four corners (`draw_quad`). Not drawn yet: the
//! picture's own color (except on shapes), and text zoom. A file whose
//! image is not loaded is skipped.

use std::collections::HashMap;

use wolf_core::picture::{
    Anchor, BlendMode, Corners, FULL_PERCENT, Picture, PictureLook, PictureSource, Pictures,
};
use wolf_core::system_info::FontMode;
use wolf_core::text_codes::{ExpandedText, InlineImage};

use crate::color::Color;
use crate::dialog::WindowSkin;
use crate::font_engine::{FontEngine, GlyphPaint};
use crate::framebuffer::FrameBuffer;
use crate::text_layout::{TextLayout, layout_with_images, layout_with_images_scaled};
use crate::texture::{Rect, Texture};

mod blit;
mod shape;
#[cfg(test)]
mod tests;
mod text;
mod window;

use blit::*;
use shape::*;
pub use shape::{SQUARE, Shape, TriangleDirection, shape};
use text::*;
pub use text::{InlineImages, image_size, text_size};
pub(crate) use window::draw_window_image;
use window::*;

/// Text color of text pictures when the game has no "Text Colors" table (row 0 of the table
/// otherwise).
pub const PICTURE_TEXT: Color = Color::WHITE;

/// Where in the frame a picture is drawn.
///
/// The "Picture Behavior Ver 2" stack, bottom to top: [`Self::UnderneathAll`],
/// the panorama, [`Self::AbovePanorama`], the base tile layers,
/// [`Self::AboveBaseTiles`], the characters and the triangle (▲) tiles,
/// [`Self::AboveCharacters`], the star (★) tiles, [`Self::AboveStars`], the
/// fog, the screen tone, [`Self::AfterScene`], the message and choice
/// windows, [`Self::AfterWindows`]. The first five sit inside the scene, so
/// the tone tints them; the last two are screen-space, which it never
/// reaches. [`PictureOrder::Legacy`] ("Picture Behavior Ver 1") uses
/// [`Self::BehindGround`] and [`Self::OverGround`] in the scene instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureSlot {
    /// Ver 1: in the scene, after the background and before tile layer 0.
    BehindGround,
    /// Ver 1: in the scene, after tile layer 0 and before the characters.
    OverGround,
    /// Ver 2 layer 7, IDs from -400,000 down: under every map element, the
    /// panorama included.
    UnderneathAll,
    /// Ver 2 layer 6, IDs -399,999 to -300,000: over the panorama, under the
    /// base tiles.
    AbovePanorama,
    /// Ver 2 layer 5, IDs -299,999 to -200,000: over the base tile layers,
    /// under the characters and the triangle tiles.
    AboveBaseTiles,
    /// Ver 2 layer 4, IDs -199,999 to -100,000: over the characters and the
    /// triangle tiles, under the star tiles.
    AboveCharacters,
    /// Ver 2 layer 3, IDs -99,999 to -1: over the star tiles, under the fog
    /// and the tone.
    AboveStars,
    /// After the scene is composed (zoomed and toned) and before the
    /// windows: the screen-space pictures (IDs 0 to 99,999; Ver 2 layer 2,
    /// over the fog), which the tone never reaches.
    AfterScene,
    /// After the windows (IDs from 100,000; Ver 2 layer 1).
    AfterWindows,
}

impl PictureSlot {
    /// The slots of the Ver 2 stack, bottom to top.
    pub const VER2_STACK: [Self; 7] = [
        Self::UnderneathAll,
        Self::AbovePanorama,
        Self::AboveBaseTiles,
        Self::AboveCharacters,
        Self::AboveStars,
        Self::AfterScene,
        Self::AfterWindows,
    ];
}

/// How a game orders its pictures against the scene.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PictureOrder {
    /// "Picture Behavior Ver 2" (the settings cell 35 set): the seven layers
    /// of [`PictureSlot`], by ID. Inside a layer, ascending Z-order and ID.
    #[default]
    AfterScene,
    /// Game.exe's order with the settings cell 35 clear ("Picture Behavior
    /// Ver 1"): by ID, negative pictures inside the scene, positive ones
    /// around the windows.
    Legacy,
}

impl PictureOrder {
    /// The slot of picture `id`.
    pub fn slot_of(self, id: i32) -> PictureSlot {
        match self {
            // The documented Ver 2 layers (`04ev_picture`): the hundred
            // thousands are the bounds.
            Self::AfterScene => match id {
                ..=-400_000 => PictureSlot::UnderneathAll,
                -399_999..=-300_000 => PictureSlot::AbovePanorama,
                -299_999..=-200_000 => PictureSlot::AboveBaseTiles,
                -199_999..=-100_000 => PictureSlot::AboveCharacters,
                -99_999..=-1 => PictureSlot::AboveStars,
                0..=99_999 => PictureSlot::AfterScene,
                100_000.. => PictureSlot::AfterWindows,
            },
            // The legacy branch of Game.exe's picture slots: the
            // bucket bounds are Game.exe's `0x1869f` and `-0x1869f`.
            Self::Legacy => match id {
                ..-99_999 => PictureSlot::BehindGround,
                -99_999..0 => PictureSlot::OverGround,
                0..100_000 => PictureSlot::AfterScene,
                100_000.. => PictureSlot::AfterWindows,
            },
        }
    }
}

impl PictureOrder {
    /// The IDs of the pictures in `slot`, the inverse of [`Self::slot_of`]; `None` for a slot
    /// this order does not have.
    pub fn id_range(self, slot: PictureSlot) -> Option<std::ops::RangeInclusive<i32>> {
        match (self, slot) {
            (Self::AfterScene, PictureSlot::UnderneathAll) => Some(i32::MIN..=-400_000),
            (Self::AfterScene, PictureSlot::AbovePanorama) => Some(-399_999..=-300_000),
            (Self::AfterScene, PictureSlot::AboveBaseTiles) => Some(-299_999..=-200_000),
            (Self::AfterScene, PictureSlot::AboveCharacters) => Some(-199_999..=-100_000),
            (Self::AfterScene, PictureSlot::AboveStars) => Some(-99_999..=-1),
            (Self::AfterScene | Self::Legacy, PictureSlot::AfterScene) => Some(0..=99_999),
            (Self::AfterScene | Self::Legacy, PictureSlot::AfterWindows) => {
                Some(100_000..=i32::MAX)
            }
            (Self::Legacy, PictureSlot::BehindGround) => Some(i32::MIN..=-100_000),
            (Self::Legacy, PictureSlot::OverGround) => Some(-99_999..=-1),
            _ => None,
        }
    }
}

/// Draws every picture of `pictures` onto `dest` by ascending
/// `(z_order, id)`, as Game.exe sorts them (the comparator): a higher Z-order draws above, and among equal Z-orders the
/// higher ID. Images come from `textures`, keyed by file name, and the
/// icons and images of texts from `images`; `scroll` is the camera's
/// top-left, for pictures linked to the map scroll.
pub fn render_pictures(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    pictures: &Pictures,
    textures: &HashMap<String, Texture>,
    images: &InlineImages,
    scroll: (i32, i32),
) {
    render_pictures_scaled(dest, fonts, pictures, textures, images, scroll, 1);
}

/// [`render_pictures`] onto a surface `scale` times larger than the screen
/// the pictures are placed on: Game.exe draws every picture on its
/// presentation surface. Coordinates
/// and sizes are scaled; text is laid out at `scale` times its font size
/// and spacing and its glyphs drawn at that size, not enlarged afterwards;
/// the corners of window pictures are `scale` times their cells. Lines
/// are `scale` times their width; the outlines of squares, circles and
/// triangles stay one pixel wide, as the draw library's `DrawBox`,
/// `DrawOval` and `DrawTriangle` draw them whatever the multiplier (a
/// square's was measured on the native Sample and v3 frames, the others are
/// provisional).
pub fn render_pictures_scaled(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    pictures: &Pictures,
    textures: &HashMap<String, Texture>,
    images: &InlineImages,
    scroll: (i32, i32),
    scale: u32,
) {
    // No scene here: the slots follow each other, bottom to top.
    let layer = PictureLayer {
        fonts,
        pictures,
        textures,
        images,
        scroll,
        origin: (0, 0),
        scale,
        order: PictureOrder::AfterScene,
    };
    for slot in PictureSlot::VER2_STACK {
        layer.draw(dest, slot);
    }
}

/// What [`render_pictures_scaled`] draws from, and the order of the game
/// ([`PictureOrder`]): [`Self::draw`] draws the pictures of one
/// [`PictureSlot`], so a host calls it at each point of the frame.
#[derive(Clone, Copy)]
pub struct PictureLayer<'a> {
    /// The fonts picture texts are drawn with.
    pub fonts: &'a FontEngine,
    /// The pictures to draw.
    pub pictures: &'a Pictures,
    /// The loaded picture images, by file name.
    pub textures: &'a HashMap<String, Texture>,
    /// The icons and images a picture text can embed.
    pub images: &'a InlineImages,
    /// Scroll offset `(x, y)` applied to map-anchored pictures, in pixels.
    pub scroll: (i32, i32),
    /// Where the game's frame starts on the surface drawn on: `(0, 0)` for the frame itself, the
    /// inset of the game's frame in a wider scene ("Extend Map").
    pub origin: (i32, i32),
    /// How many times larger than the logical resolution the surface is (`1` is the logical screen).
    pub scale: u32,
    /// The order pictures are drawn in.
    pub order: PictureOrder,
}

impl PictureLayer<'_> {
    /// This layer drawn on a surface where the game's frame starts at `origin`.
    #[must_use]
    pub fn with_origin(mut self, origin: (i32, i32)) -> Self {
        self.origin = origin;
        self
    }

    /// Draws the pictures whose slot is `slot` onto `dest`, by ascending
    /// `(z_order, id)` as [`render_pictures_scaled`] does (the order inside
    /// a Game.exe bucket is its source vector's).
    pub fn draw(&self, dest: &mut FrameBuffer, slot: PictureSlot) {
        let Some(bounds) = self.order.id_range(slot) else {
            return;
        };
        let mut slot_pictures = self.pictures.range(bounds.clone()).peekable();
        let Some(&(_, first)) = slot_pictures.peek() else {
            return;
        };
        let z_order = first.z_order;
        if slot_pictures.all(|(_, picture)| picture.z_order == z_order) {
            // One Z-order: the IDs' ascending order is the drawing order.
            for (_, picture) in self.pictures.range(bounds) {
                self.draw_one(dest, picture);
            }
            return;
        }
        let mut ordered: Vec<(i32, &Picture)> = self.pictures.range(bounds).collect();
        ordered.sort_by_key(|&(id, picture)| (picture.z_order, id));
        for (_, picture) in ordered {
            self.draw_one(dest, picture);
        }
    }

    fn draw_one(&self, dest: &mut FrameBuffer, picture: &Picture) {
        draw_picture_scaled(
            dest,
            self.fonts,
            picture,
            self.textures,
            self.images,
            self.scroll,
            self.origin,
            self.scale,
        );
    }
}

/// The picture's look with its effects' zoom: the auto scale added to the
/// zoom percents, then the zoom effect's percent multiplied in (the size
/// scale times `percent / 100`; where the position moves is
/// [`spread`]). The draw sums in a double; where those sums are cut to whole
/// percents is not confirmed, so they are rounded to the nearest percent here.
fn effect_look(picture: &Picture) -> PictureLook {
    let mut look = picture.look;
    let (dx, dy) = picture.effects.zoom_delta();
    if (dx, dy) != (0.0, 0.0) {
        let add = |percent: i32, delta: f64| {
            #[allow(clippy::cast_possible_truncation)]
            let sum = (f64::from(percent) + delta).round() as i32;
            sum
        };
        look.zoom_width = add(look.zoom_width, dx);
        look.zoom_height = add(look.zoom_height, dy);
    }
    if let Some(zoom) = picture.effects.zoom() {
        let times = |percent: i32| {
            let product = i64::from(percent) * i64::from(zoom.percent) / i64::from(FULL_PERCENT);
            i32::try_from(product).unwrap_or(i32::MAX)
        };
        look.zoom_width = times(look.zoom_width);
        look.zoom_height = times(look.zoom_height);
    }
    // The relative effects (types 12..=14) scale and turn the picture on its
    // own, without spreading it about a screen point as type 4 does.
    let (rel_x, rel_y) = picture.effects.rel_zoom();
    let scaled = |percent: i32, rel: i32| {
        let product = i64::from(percent) * i64::from(rel) / i64::from(FULL_PERCENT);
        i32::try_from(product).unwrap_or(i32::MAX)
    };
    look.zoom_width = scaled(look.zoom_width, rel_x);
    look.zoom_height = scaled(look.zoom_height, rel_y);
    look.angle = look.angle.saturating_add(picture.effects.angle_delta());
    look.opacity = look.opacity.saturating_add(picture.effects.opacity_delta());
    look
}

/// One axis of a position `p` under a zoom of `percent` about `centre`:
/// `(p - centre) * (percent - 100) / 100` is added. The
/// fraction is rounded to the nearest pixel; the draw's rounding is not
/// confirmed.
fn spread(p: i32, centre: i32, percent: i32) -> i32 {
    let gap = f64::from(p) - f64::from(centre);
    let add = gap * f64::from(percent - FULL_PERCENT) / f64::from(FULL_PERCENT);
    #[allow(clippy::cast_possible_truncation)]
    let add = add.round() as i32;
    p.saturating_add(add)
}

/// Draws one picture.
pub fn draw_picture(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    picture: &Picture,
    textures: &HashMap<String, Texture>,
    images: &InlineImages,
    scroll: (i32, i32),
) {
    draw_picture_scaled(dest, fonts, picture, textures, images, scroll, (0, 0), 1);
}

/// [`draw_picture`] onto a surface `scale` times larger ([`render_pictures_scaled`]).
#[allow(clippy::too_many_arguments)]
pub fn draw_picture_scaled(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    picture: &Picture,
    textures: &HashMap<String, Texture>,
    images: &InlineImages,
    scroll: (i32, i32),
    origin: (i32, i32),
    scale: u32,
) {
    let scale = scale.max(1);
    let factor = to_i32(scale);
    let grow = |(px, py): (i32, i32)| (px.saturating_mul(factor), py.saturating_mul(factor));
    let look = &effect_look(picture);
    let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
    if opacity == 0 {
        return;
    }
    let paint = Paint {
        opacity,
        color: look.color,
        tint: picture.effects.tint(),
        blend: picture.blend,
    };
    // From picture coordinates to the frame: the effect offset, less the
    // camera for pictures linked to the map scroll, then spread from the
    // zoom effect's centre (a point of the game's screen).
    let (shift_x, shift_y) = picture.effects.offset();
    let about = picture.effects.zoom();
    let to_frame = |(px, py): (i32, i32)| {
        let (px, py) = (px.saturating_add(shift_x), py.saturating_add(shift_y));
        let (px, py) = if picture.link_to_scroll {
            (px.saturating_sub(scroll.0), py.saturating_sub(scroll.1))
        } else {
            (px, py)
        };
        let (px, py) = match about {
            Some(zoom) => (
                spread(px, zoom.centre.0, zoom.percent),
                spread(py, zoom.centre.1, zoom.percent),
            ),
            None => (px, py),
        };
        // Where the game's frame starts on the surface drawn on.
        (px.saturating_add(origin.0), py.saturating_add(origin.1))
    };
    let (x, y) = to_frame((look.x, look.y));
    // Where the picture is on the surface drawn on.
    let (at_x, at_y) = grow((x, y));
    // A negative percentage mirrors the picture on that axis and sizes it by its magnitude.
    let zoom = |size: u32, percent: i32| {
        let scaled = i64::from(size) * i64::from(percent.unsigned_abs()) / 100;
        u32::try_from(scaled).unwrap_or(0).saturating_mul(scale)
    };
    match &picture.source {
        PictureSource::File(file) => {
            let Some(texture) = textures.get(file) else {
                return;
            };
            let cell = pattern_cell(texture, picture.divisions, picture.shown_pattern());
            if let Some(corners) = look.free_transform {
                draw_quad(
                    dest,
                    texture,
                    cell,
                    corners.map(|c| grow(to_frame(c))),
                    paint,
                );
                return;
            }
            let (w, h) = (
                zoom(cell.width, look.zoom_width),
                zoom(cell.height, look.zoom_height),
            );
            if look.angle % FULL_TURN != 0 {
                let zoom = (look.zoom_width, look.zoom_height);
                let percent =
                    |percent: i32| f64::from(percent.unsigned_abs()) * 0.01 * f64::from(scale);
                let turn = Rotation {
                    pivot: grow(rotation_pivot(
                        picture.anchor,
                        (x, y),
                        (cell.width, cell.height),
                        zoom,
                    )),
                    scale: (percent(zoom.0), percent(zoom.1)),
                    flip: (zoom.0 < 0, zoom.1 < 0),
                    angle: look.angle,
                };
                draw_rotated(dest, texture, cell, turn, paint);
                return;
            }
            // A negative zoom mirrors the picture about its anchor point: the box stands on the
            // other side of the point, as Game.exe's signed size does.
            let flip = (look.zoom_width < 0, look.zoom_height < 0);
            let (dx, dy) = picture
                .anchor
                .mirrored_top_left_offset(to_i32(w), to_i32(h), flip);
            if misses_frame(dest, (at_x + dx, at_y + dy), (w, h)) {
                return;
            }
            draw_scaled_flipped(
                dest,
                texture,
                cell,
                (at_x + dx, at_y + dy),
                (w, h),
                paint,
                flip,
            );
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
            let (left, top) = (at_x + dx, at_y + dy);
            if let Some(shape) = shape(file) {
                draw_shape(dest, shape, (left, top), size, (paint, scale));
            } else if let Some(texture) = textures.get(file)
                && !misses_frame(dest, (left, top), size)
            {
                draw_window(dest, texture, (left, top), size, (paint, scale));
            }
        }
        PictureSource::Text(text) if scale > 1 && fonts.font_mode() == FontMode::Retro => {
            draw_logical_text(
                dest,
                (fonts, images, text),
                (picture, look),
                (x, y),
                (paint, scale),
            );
        }
        PictureSource::Text(text) => {
            let laid_out =
                layout_with_images_scaled(fonts, text, |image| image_size(images, image), scale);
            let (w, h) = (laid_out.width, laid_out.height);
            // The box is laid out at the surface's size already: the zoom
            // is a plain percentage of it.
            let zoomed = (look.zoom_width, look.zoom_height);
            let percent = |percent: i32| f64::from(percent.max(0)) * 0.01;
            if look.angle % FULL_TURN != 0 && w > 0 && h > 0 {
                let turn = Rotation {
                    pivot: rotation_pivot(picture.anchor, (at_x, at_y), (w, h), zoomed),
                    scale: (percent(zoomed.0), percent(zoomed.1)),
                    flip: (false, false),
                    angle: look.angle,
                };
                // Strokes outside the layout box turn with it: the padded
                // texture's middle pixel is the box's, so the pivot holds.
                let (texture, _) = padded_text_texture(&laid_out, fonts, images, TextPass::Whole);
                let whole = Rect::new(0, 0, texture.width, texture.height);
                draw_rotated(dest, &texture, whole, turn, paint);
                return;
            }
            if zoomed != (FULL_PERCENT, FULL_PERCENT) {
                let part = |size: u32, percent: i32| {
                    let scaled = i64::from(size) * i64::from(percent.max(0)) / 100;
                    u32::try_from(scaled).unwrap_or(0)
                };
                let size = (part(w, zoomed.0), part(h, zoomed.1));
                if size.0 > 0 && size.1 > 0 && w > 0 && h > 0 {
                    let (dx, dy) = picture
                        .anchor
                        .top_left_offset(to_i32(size.0), to_i32(size.1));
                    // What the glyphs, borders and shadows draw outside the
                    // layout box is stretched with it, so the box itself
                    // stays where the anchor puts it.
                    let (texture, margin) =
                        padded_text_texture(&laid_out, fonts, images, TextPass::Whole);
                    let (pad_x, pad_y) = (part(margin.0, zoomed.0), part(margin.1, zoomed.1));
                    draw_scaled(
                        dest,
                        &texture,
                        Rect::new(0, 0, texture.width, texture.height),
                        at_x + dx - to_i32(pad_x),
                        at_y + dy - to_i32(pad_y),
                        (
                            size.0.saturating_add(pad_x.saturating_mul(2)),
                            size.1.saturating_add(pad_y.saturating_mul(2)),
                        ),
                        paint,
                    );
                }
                return;
            }
            let (dx, dy) = picture.anchor.top_left_offset(to_i32(w), to_i32(h));
            draw_text_box(
                dest,
                &laid_out,
                fonts,
                images,
                (at_x + dx, at_y + dy),
                (paint, TextPass::Whole),
            );
        }
    }
}

/// Whether a `size` box with its top-left at `at` shares no pixel with
/// `dest`, so that drawing it, however stretched, changes nothing. Only for
/// pictures that stay inside their box: file images and windows, not shapes
/// (a wide line leaves its corners) or text (a glyph's border, shadow and
/// ruby leave its layout box).
fn misses_frame(dest: &FrameBuffer, (x, y): (i32, i32), (w, h): (u32, u32)) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    w == 0
        || h == 0
        || x + i64::from(w) <= 0
        || y + i64::from(h) <= 0
        || x >= i64::from(dest.width)
        || y >= i64::from(dest.height)
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
