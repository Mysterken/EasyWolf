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
//! anchored box ([`draw_rotated`]); free-transform file pictures stretch
//! their cell to their four corners ([`draw_quad`]). Not drawn yet: the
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

/// Window file name of a plain rectangle.
pub const SQUARE: &str = "<SQUARE>";
/// Marks a `<SQUARE>`, `<CIRCLE>` or `<TRI-…>` drawn as an outline when
/// found anywhere in its name.
const FRAME: &str = "FRAME";
/// A 1-pixel line; `<LINE-n>` gives the width `n`, read after the prefix.
const LINE: &str = "<LINE>";
const LINE_WIDTH: &str = "<LINE-";
const CIRCLE: &str = "<CIRCLE>";
/// Prefix of the triangle names, followed by their direction at byte 5.
const TRIANGLE: &str = "<TRI-";
const TRIANGLE_DIRECTIONS: [(&str, TriangleDirection); 4] = [
    ("DOWN>", TriangleDirection::Down),
    ("LEFT>", TriangleDirection::Left),
    ("RIGHT>", TriangleDirection::Right),
    ("UP>", TriangleDirection::Up),
];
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
/// an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `<SQUARE>...`: a white rectangle the window's size, or its 1-pixel
    /// outline when the name holds `FRAME`.
    Square { filled: bool },
    /// `<LINE>` / `<LINE-n>`: a white line from the window's top-left to its
    /// bottom-right corner (`(x + w, y + h)`), `width` pixels wide.
    Line { width: i32 },
    /// `<CIRCLE>...`: a white ellipse centered in the window, with half its
    /// width and height as radii; its outline with `FRAME`.
    Circle { filled: bool },
    /// `<TRI-DOWN>`, `<TRI-LEFT>`, `<TRI-RIGHT>`, `<TRI-UP>`: a white
    /// triangle pointing that way, its base along the opposite side of the
    /// window; its outline with `FRAME`. Other directions draw nothing.
    Triangle {
        direction: Option<TriangleDirection>,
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
    Down,
    Left,
    Right,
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
/// Angles (tenths of a degree) that are whole turns take Game.exe's
/// axis-aligned path (the angle is not moving and
/// `angle % 3600 == 0`).
const FULL_TURN: i32 = 3600;
/// Radians per tenth of a degree, Game.exe's constant (a little
/// below π / 1800).
const RADIANS_PER_TENTH: f64 = 0.001_745_329_251_944_444_6;

/// Text color of text pictures.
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
    pub fonts: &'a FontEngine,
    pub pictures: &'a Pictures,
    pub textures: &'a HashMap<String, Texture>,
    pub images: &'a InlineImages,
    pub scroll: (i32, i32),
    /// Where the game's frame starts on the surface drawn on: `(0, 0)` for the frame itself, the
    /// inset of the game's frame in a wider scene ("Extend Map").
    pub origin: (i32, i32),
    pub scale: u32,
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
            let (dx, dy) = picture.anchor.top_left_offset(to_i32(w), to_i32(h));
            if misses_frame(dest, (at_x + dx, at_y + dy), (w, h)) {
                return;
            }
            let flip = (look.zoom_width < 0, look.zoom_height < 0);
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
                draw_rotated(
                    dest,
                    &text_texture(&laid_out, fonts, images, TextPass::Whole),
                    Rect::new(0, 0, w, h),
                    turn,
                    paint,
                );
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
                    let texture = text_texture(&laid_out, fonts, images, TextPass::Whole);
                    draw_scaled(
                        dest,
                        &texture,
                        Rect::new(0, 0, w, h),
                        at_x + dx,
                        at_y + dy,
                        size,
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

/// Which strokes of a text picture [`draw_text_box`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextPass {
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
fn draw_text_box(
    dest: &mut FrameBuffer,
    laid_out: &TextLayout,
    fonts: &FontEngine,
    images: &InlineImages,
    (x, y): (i32, i32),
    (paint, pass): (Paint, TextPass),
) {
    if pass != TextPass::LogicalShadows {
        for icon in &laid_out.images {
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
    let color = Color {
        a: paint.opacity,
        ..paint.tinted(PICTURE_TEXT)
    };
    let skin = WindowSkin::default();
    // A shadow's own pass draws it as a face in its color.
    let shadow_of = |shadow: Color, face: Color| Color {
        a: u8::try_from((u32::from(shadow.a) * u32::from(face.a) + 127) / 255).unwrap_or(u8::MAX),
        ..shadow
    };
    for glyph in &laid_out.glyphs {
        let at = (x.saturating_add(glyph.x), y.saturating_add(glyph.y));
        let face = if glyph.style.font_color == 0 {
            color
        } else {
            // The game's own "Text Colors" first (a game may define a row the defaults lack,
            // like row 16, which can be black).
            let row = glyph.style.font_color;
            Color {
                a: paint.opacity,
                ..paint.tinted(
                    fonts
                        .palette_color(row)
                        .unwrap_or_else(|| skin.text_color(row)),
                )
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
    for ruby in &laid_out.rubies {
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
fn draw_logical_text(
    dest: &mut FrameBuffer,
    (fonts, images, text): (&FontEngine, &InlineImages, &ExpandedText),
    (picture, look): (&Picture, &PictureLook),
    (x, y): (i32, i32),
    (paint, scale): (Paint, u32),
) {
    let (laid_out, layers) = fonts.on_logical_layer(|| {
        let laid_out = layout_with_images(fonts, text, |image| image_size(images, image));
        let layers = (laid_out.width > 0 && laid_out.height > 0).then(|| {
            [TextPass::LogicalShadows, TextPass::LogicalFaces]
                .map(|pass| text_texture(&laid_out, fonts, images, pass))
        });
        (laid_out, layers)
    });
    let (w, h) = (laid_out.width, laid_out.height);
    let Some([shadows, faces]) = layers else {
        return;
    };
    let distance = u32::try_from(fonts.shadow_distance()).unwrap_or(1);
    let texture = logical_blocks(&shadows, &faces, scale, distance);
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
        draw_rotated(dest, &texture, whole, turn, paint);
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
        &texture,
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
fn logical_blocks(shadows: &Texture, faces: &Texture, scale: u32, distance: u32) -> Texture {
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
                for dy in 0..scale {
                    for dx in 0..scale {
                        canvas.blend_pixel(to_i32(left + dx), to_i32(top + dy), color);
                    }
                }
            }
        }
    }
    Texture {
        width: canvas.width,
        height: canvas.height,
        pixels: canvas.pixels,
    }
}

/// The glyphs of `laid_out` in white on a transparent image its size, for
/// turning (`pictures.md` §12): tint, opacity and blend apply when it is
/// drawn.
fn text_texture(
    laid_out: &TextLayout,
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
    };
    draw_text_box(&mut canvas, laid_out, fonts, images, (0, 0), (paint, pass));
    Texture {
        width: canvas.width,
        height: canvas.height,
        pixels: canvas.pixels,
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
    draw_scaled_flipped(dest, texture, src, (x, y), size, paint, (false, false));
}

/// [`draw_scaled`] mirrored on the axes `flip` names (width, height): a picture with a negative
/// zoom is drawn back to front on that axis, in the box its magnitude gives.
fn draw_scaled_flipped(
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
fn draw_scaled_plain(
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
struct Rotation {
    /// Frame point the image's middle pixel `(w / 2, h / 2)` goes to.
    pivot: (i32, i32),
    /// Width and height factors (magnitudes).
    scale: (f64, f64),
    /// Mirrors the image about its middle pixel on the width and height axes.
    flip: (bool, bool),
    /// Tenths of a degree, clockwise on screen.
    angle: i32,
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
fn rotation_pivot(
    anchor: Anchor,
    (x, y): (i32, i32),
    cell: (u32, u32),
    zoom: (i32, i32),
) -> (i32, i32) {
    let half =
        |size: u32, percent: i32| f64::from(size) * 0.5 * f64::from(percent.unsigned_abs()) / 100.0;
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
fn draw_rotated(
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
fn draw_quad(dest: &mut FrameBuffer, texture: &Texture, src: Rect, corners: Corners, paint: Paint) {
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
fn texture_point(triangle: [((f64, f64), (f64, f64)); 3], p: (f64, f64)) -> Option<(f64, f64)> {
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
fn trunc_to_i32(value: f64) -> i32 {
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(clippy::cast_possible_truncation)]
    let truncated = value as i32;
    truncated
}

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
fn draw_window(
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
    };
    draw_window_cell(dest, texture, cell, (at, size), (paint, scale));
}

/// The `cell` of `texture` cut into 3 x 3 equal parts (a third of its width
/// and height each), the corners drawn as they are and the
/// edges and middle stretched to `size` (Game.exe's choice window,
/// nine `DrawExtendGraph` calls). A window smaller than two
/// corners is the whole cell stretched.
fn draw_window_cell(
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

/// Draws `shape` over the window at `(x, y)` of `size`, brightened by the
/// paint's color percentage and tint like any picture. Game.exe hands lines, ellipses and triangles
/// to its draw library with the corners `(x, y)` and `(x + w, y + h)`; the
/// pixels those cover are not confirmed (see [`plot_line`], [`fill_ellipse`],
/// [`fill_triangle`]).
fn draw_shape(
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
    let mut plot = |px: i32, py: i32| paint.put(dest, px, py, white);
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

/// `(a + b) / 2`, halved toward zero as Game.exe's `cdq; sub; sar`.
fn halfway(a: i32, b: i32) -> i32 {
    i32::try_from((i64::from(a) + i64::from(b)) / 2).unwrap_or(a)
}

/// Draws a line `width` pixels wide from `from` toward `to`.
/// Width 1 is [`plot_line`]. Wider lines: a vertical or
/// horizontal one of odd width is a box `width` across centered on it
/// (`from - width / 2` up to `width` further, `to` excluded); others are
/// the parallelogram of `from` and `to` moved `width / 2` either way
/// across the line, filled as two triangles (provisional coverage).
fn draw_line(
    dest: &mut FrameBuffer,
    from: (i32, i32),
    to: (i32, i32),
    width: i32,
    color: Color,
    paint: Paint,
) {
    let mut plot = |px: i32, py: i32| paint.put(dest, px, py, color);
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
fn plot_line(from: (i32, i32), to: (i32, i32), plot: &mut impl FnMut(i32, i32)) {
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
fn fill_ellipse(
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
fn fill_triangle(corners: [(i32, i32); 3], plot: &mut impl FnMut(i32, i32)) {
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
    /// The picture's red, green and blue percentages ([`FULL_PERCENT`]
    /// unchanged): its base brightness.
    color: [i32; 3],
    /// Added to the base brightness (effect tint, `0..=255` scale).
    tint: [i32; 3],
    blend: BlendMode,
}

impl Paint {
    /// Plain source-over drawing, without tint.
    fn is_plain(&self) -> bool {
        self.color == [FULL_PERCENT; 3] && self.tint == [0; 3] && self.blend == BlendMode::Normal
    }

    /// `color` with each channel scaled by the brightness
    /// `color% * 255 / 100 + tint`, clamped to `0..=510`, as `SetDrawBright`
    /// does: a picture of color 0 %
    /// is black until a blink raises it. Brightness above 255 is Game.exe's
    /// second additive pass, which lifts the
    /// texture toward white.
    fn tinted(&self, color: Color) -> Color {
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
    use crate::test_support::bitmap_fonts as bitmap;
    use pretty_assertions::assert_eq;
    use wolf_core::picture::{Anchor, PictureAction, PictureChange, PictureCommand, PictureSource};
    use wolf_core::picture_effect::PictureEffect;
    use wolf_core::text_codes::expand;

    #[test]
    fn id_ranges_are_the_slots_of_their_ids() {
        let boundaries = [
            i32::MIN,
            -400_001,
            -400_000,
            -399_999,
            -300_000,
            -299_999,
            -200_000,
            -199_999,
            -100_001,
            -100_000,
            -99_999,
            -1,
            0,
            99_999,
            100_000,
            i32::MAX,
        ];
        let slots = [
            PictureSlot::UnderneathAll,
            PictureSlot::AbovePanorama,
            PictureSlot::AboveBaseTiles,
            PictureSlot::AboveCharacters,
            PictureSlot::AboveStars,
            PictureSlot::AfterScene,
            PictureSlot::AfterWindows,
            PictureSlot::BehindGround,
            PictureSlot::OverGround,
        ];
        for order in [PictureOrder::AfterScene, PictureOrder::Legacy] {
            for id in boundaries {
                let slot = order.slot_of(id);
                assert!(
                    order
                        .id_range(slot)
                        .is_some_and(|range| range.contains(&id)),
                    "{id} in {order:?}"
                );
                // And in no other slot of the order.
                for other in slots.into_iter().filter(|&other| other != slot) {
                    assert!(
                        !order
                            .id_range(other)
                            .is_some_and(|range| range.contains(&id)),
                        "{id} is not in {other:?} of {order:?}"
                    );
                }
            }
        }
        assert_eq!(PictureOrder::Legacy.id_range(PictureSlot::AboveStars), None);
        assert_eq!(
            PictureOrder::AfterScene.id_range(PictureSlot::OverGround),
            None
        );
    }

    /// `draw_scaled` as it was before the scanline path: every pixel through
    /// [`Paint::put`].
    fn draw_scaled_per_pixel(
        dest: &mut FrameBuffer,
        texture: &Texture,
        src: Rect,
        (x, y): (i32, i32),
        (w, h): (u32, u32),
        paint: Paint,
    ) {
        for row in 0..h {
            let dy = y + i32::try_from(row).unwrap();
            let sy = src.y + row * src.height / h;
            for col in 0..w {
                let sx = src.x + col * src.width / w;
                paint.put(
                    dest,
                    x + i32::try_from(col).unwrap(),
                    dy,
                    texture.get_pixel(sx, sy),
                );
            }
        }
    }

    #[test]
    fn scaled_pictures_match_the_per_pixel_reference() {
        let pixels = (0..7 * 5)
            .map(|i: u8| Color {
                r: i.wrapping_mul(37),
                g: i.wrapping_mul(91),
                b: i.wrapping_mul(13),
                a: [255, 255, 128, 0, 200][usize::from(i) % 5],
            })
            .collect();
        let texture = Texture::from_rgba(7, 5, pixels).unwrap();
        let backdrop = (0..24 * 20)
            .map(|i: u32| Color::rgba((i * 7).to_le_bytes()[0], (i * 3).to_le_bytes()[0], 90, 255))
            .collect();
        let backdrop = FrameBuffer {
            width: 24,
            height: 20,
            pixels: backdrop,
        };
        let plain = Paint {
            opacity: 255,
            color: [FULL_PERCENT; 3],
            tint: [0; 3],
            blend: BlendMode::Normal,
        };
        let paints = [
            plain,
            Paint {
                opacity: 130,
                ..plain
            },
            Paint {
                blend: BlendMode::Add,
                ..plain
            },
            Paint {
                blend: BlendMode::Multiply,
                opacity: 200,
                ..plain
            },
            Paint {
                color: [50, 100, 150],
                tint: [10, 0, 30],
                ..plain
            },
        ];
        let sources = [
            Rect::new(0, 0, 7, 5),
            Rect::new(1, 1, 4, 3),
            Rect::new(3, 2, 9, 9),
        ];
        // 2x, 3x, a non-integer scale and a shrink; placed inside, clipped on
        // every side and off the frame.
        let sizes = [(14, 10), (21, 15), (11, 8), (3, 2)];
        let places = [
            (0, 0),
            (5, 4),
            (-6, -3),
            (15, 12),
            (-40, 0),
            (30, 25),
            (-3, 14),
        ];
        for paint in paints {
            for src in sources {
                for size in sizes {
                    for at in places {
                        let (w, h) = size;
                        let mut expected = backdrop.clone();
                        draw_scaled_per_pixel(&mut expected, &texture, src, at, size, paint);
                        let mut actual = backdrop.clone();
                        draw_scaled(&mut actual, &texture, src, at.0, at.1, size, paint);
                        assert!(expected == actual, "{paint:?} {src:?} {w}x{h} at {at:?}");
                    }
                }
            }
        }
    }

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
    fn the_legacy_order_puts_pictures_in_four_slots_by_id() {
        use PictureSlot::{AfterScene, AfterWindows, BehindGround, OverGround};
        let legacy = PictureOrder::Legacy;
        for (id, slot) in [
            (i32::MIN, BehindGround),
            (-100_000, BehindGround),
            (-99_999, OverGround),
            (-1_825, OverGround),
            (-1, OverGround),
            (0, AfterScene),
            (99_999, AfterScene),
            (100_000, AfterWindows),
            (i32::MAX, AfterWindows),
        ] {
            assert_eq!(legacy.slot_of(id), slot, "picture {id}");
        }
    }

    #[test]
    fn the_default_order_has_seven_layers_by_hundred_thousands() {
        use PictureSlot::{
            AboveBaseTiles, AboveCharacters, AbovePanorama, AboveStars, AfterScene, AfterWindows,
            UnderneathAll,
        };
        for (id, slot) in [
            (i32::MIN, UnderneathAll),
            (-400_000, UnderneathAll),
            (-399_999, AbovePanorama),
            (-300_000, AbovePanorama),
            (-299_999, AboveBaseTiles),
            (-200_000, AboveBaseTiles),
            (-199_999, AboveCharacters),
            (-100_000, AboveCharacters),
            (-99_999, AboveStars),
            (-1, AboveStars),
            (0, AfterScene),
            (99_999, AfterScene),
            (100_000, AfterWindows),
            (i32::MAX, AfterWindows),
        ] {
            assert_eq!(PictureOrder::default().slot_of(id), slot, "picture {id}");
        }
        // The stack lists the slots bottom to top, one per layer.
        let ids = [
            -500_000, -350_000, -250_000, -150_000, -50_000, 50_000, 150_000,
        ];
        assert_eq!(
            PictureSlot::VER2_STACK,
            ids.map(|id| PictureOrder::default().slot_of(id))
        );
    }

    #[test]
    fn the_screen_tone_tints_negative_pictures_and_spares_positive_ones() {
        let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
        let mut pictures = Pictures::new();
        show(&mut pictures, -1, file("gray.png"), at(0, 0));
        show(&mut pictures, -250_000, file("gray.png"), at(2, 2));
        show(&mut pictures, 1, file("gray.png"), at(4, 0));
        let layer = PictureLayer {
            fonts: &bitmap(),
            pictures: &pictures,
            textures: &images,
            images: &HashMap::new(),
            scroll: (0, 0),
            origin: (0, 0),
            scale: 1,
            order: PictureOrder::default(),
        };
        let mut fb = FrameBuffer::new(8, 4);
        // The host's frame: the scene with the map-object pictures in it,
        // the tone, then the screen-space pictures.
        for slot in [
            PictureSlot::UnderneathAll,
            PictureSlot::AbovePanorama,
            PictureSlot::AboveBaseTiles,
            PictureSlot::AboveCharacters,
            PictureSlot::AboveStars,
        ] {
            layer.draw(&mut fb, slot);
        }
        crate::apply_screen_tone(&mut fb, [-100, -100, -100]);
        layer.draw(&mut fb, PictureSlot::AfterScene);
        layer.draw(&mut fb, PictureSlot::AfterWindows);
        assert_eq!(fb.get_pixel(0, 0), Some(Color::rgb(60, 60, 60)), "tinted");
        assert_eq!(fb.get_pixel(2, 2), Some(Color::rgb(60, 60, 60)), "tinted");
        assert_eq!(
            fb.get_pixel(4, 0),
            Some(Color::rgb(100, 100, 100)),
            "untouched"
        );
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::BLACK), "moved away");
        // The tint scales the brightness (`SetDrawBright`): +254 red
        // is 509/255 of the texture's 100 (the part above 255 is the second
        // additive pass), -254 blue is 1/255 of it.
        assert_eq!(fb.get_pixel(4, 3), Some(Color::rgb(199, 100, 0)));
        assert_eq!(fb.get_pixel(5, 4), Some(Color::rgb(199, 100, 0)));
    }

    /// A 100 x 50 white picture at the origin of a black 300 x 200 frame,
    /// pulsing by `(x, y)` percent points, drawn after `ticks` frames, with the
    /// extent of the white part.
    fn pulsed_extent(zoom: i32, (x, y): (i32, i32), ticks: usize) -> (u32, u32) {
        let images = textures(&[("box.png", solid(100, 50, Color::WHITE))]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            zoom_width: Some(zoom),
            zoom_height: Some(zoom),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("box.png"), change);
        effect(
            &mut pictures,
            1,
            PictureEffect::AutoScale {
                x,
                y,
                half_period: 10,
                rest: 2,
            },
        );
        for _ in 0..ticks {
            pictures.tick();
        }
        let mut fb = FrameBuffer::new(300, 200);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        let white = |x, y| fb.get_pixel(x, y) == Some(Color::WHITE);
        let width = (0..300).take_while(|&x| white(x, 0)).count();
        let height = (0..200).take_while(|&y| white(0, y)).count();
        (
            u32::try_from(width).unwrap(),
            u32::try_from(height).unwrap(),
        )
    }

    #[test]
    fn auto_scale_draws_a_picture_larger_at_the_peak_of_its_pulse() {
        assert_eq!(pulsed_extent(100, (12, 12), 0), (100, 50), "at rest");
        // 112 % of 100 x 50.
        assert_eq!(pulsed_extent(100, (12, 12), 10), (112, 56));
        assert_eq!(pulsed_extent(100, (12, 12), 20), (100, 50), "and back");
    }

    #[test]
    fn auto_scale_adds_to_the_zoom_and_scales_each_axis_alone() {
        assert_eq!(pulsed_extent(200, (12, 40), 10), (212, 120));
        // A halfway frame lands on a whole percent point: 106 %.
        assert_eq!(pulsed_extent(100, (12, 12), 5), (106, 53));
    }

    #[test]
    fn auto_scale_rounds_the_zoom_to_the_nearest_percent() {
        // Frame 1: 1.2 points, 101 %; frame 3: 3.6 points, 104 %.
        assert_eq!(pulsed_extent(100, (12, 12), 21 + 2).0, 101);
        assert_eq!(pulsed_extent(100, (12, 12), 3).0, 104);
    }

    /// A 100 x 50 white picture at `(100, 80)` of a black 600 x 400 frame
    /// (surface `scale` times larger), its own zoom `own` percent, zoomed at
    /// once by `percent` about `centre`: the box the white part fills as
    /// `(left, top, width, height)`.
    fn zoomed_box(own: i32, centre: (i32, i32), percent: i32, scale: u32) -> (u32, u32, u32, u32) {
        let images = textures(&[("box.png", solid(100, 50, Color::WHITE))]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            zoom_width: Some(own),
            zoom_height: Some(own),
            ..at(100, 80)
        };
        show(&mut pictures, 1, file("box.png"), change);
        effect(
            &mut pictures,
            1,
            PictureEffect::Zoom {
                x: centre.0,
                y: centre.1,
                percent,
                duration: 0,
            },
        );
        let mut fb = FrameBuffer::new(600 * scale, 400 * scale);
        render_pictures_scaled(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
            scale,
        );
        let white: Vec<(u32, u32)> = (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(Color::WHITE))
            .collect();
        let left = white.iter().map(|p| p.0).min().unwrap();
        let top = white.iter().map(|p| p.1).min().unwrap();
        let right = white.iter().map(|p| p.0).max().unwrap();
        let bottom = white.iter().map(|p| p.1).max().unwrap();
        (left, top, right - left + 1, bottom - top + 1)
    }

    #[test]
    fn a_zoom_about_the_pictures_own_corner_only_grows_it() {
        assert_eq!(zoomed_box(100, (100, 80), 100, 1), (100, 80, 100, 50));
        assert_eq!(zoomed_box(100, (100, 80), 200, 1), (100, 80, 200, 100));
    }

    #[test]
    fn a_zoom_about_another_point_moves_the_picture_away_from_it() {
        // (P - centre) * (percent - 100) / 100 is added to the position:
        // (100, 80) -> (200, 160) about the origin at 200 %.
        assert_eq!(zoomed_box(100, (0, 0), 200, 1), (200, 160, 200, 100));
        // About (150, 120), halfway across the box, at 300 %: the corner
        // goes from -50 / -40 to -100 / -80 around that point.
        assert_eq!(zoomed_box(100, (150, 120), 300, 1), (0, 0, 300, 150));
    }

    #[test]
    fn a_zoom_below_natural_size_pulls_the_picture_toward_the_point() {
        assert_eq!(zoomed_box(100, (0, 0), 50, 1), (50, 40, 50, 25));
    }

    #[test]
    fn a_zoom_multiplies_the_pictures_own_zoom() {
        // 200 % of its own, then 150 % about its corner: 300 %.
        assert_eq!(zoomed_box(200, (100, 80), 150, 1), (100, 80, 300, 150));
    }

    #[test]
    fn a_zoom_centre_is_in_game_pixels_before_the_surface_scale() {
        assert_eq!(zoomed_box(100, (0, 0), 200, 2), (400, 320, 400, 200));
    }

    /// A 3 x 2 picture of six distinct reds (`10 * (1 + index)`, row by row) drawn at the
    /// origin with the zoom `(width, height)` percent on a `size` frame, as its red channel rows.
    fn zoomed_reds(zoom: (i32, i32), size: (u32, u32)) -> Vec<Vec<u8>> {
        let pixels = (0..6u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
        let images = textures(&[("reds.png", Texture::from_rgba(3, 2, pixels).unwrap())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            zoom_width: Some(zoom.0),
            zoom_height: Some(zoom.1),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("reds.png"), change);
        let mut fb = FrameBuffer::new(size.0, size.1);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        (0..size.1)
            .map(|y| (0..size.0).map(|x| fb.get_pixel(x, y).unwrap().r).collect())
            .collect()
    }

    #[test]
    fn test_picture_scaled_horizontal_flip() {
        assert_eq!(
            zoomed_reds((100, 100), (3, 2)),
            [[10, 20, 30], [40, 50, 60]]
        );
        // -100 %: the same box, its columns back to front.
        assert_eq!(
            zoomed_reds((-100, 100), (3, 2)),
            [[30, 20, 10], [60, 50, 40]]
        );
        // A magnitude other than 100 sizes the box and mirrors it the same way.
        assert_eq!(
            zoomed_reds((-200, 100), (6, 2)),
            [[30, 30, 20, 20, 10, 10], [60, 60, 50, 50, 40, 40]]
        );
    }

    #[test]
    fn test_picture_scaled_vertical_flip() {
        assert_eq!(
            zoomed_reds((100, -100), (3, 2)),
            [[40, 50, 60], [10, 20, 30]]
        );
        assert_eq!(
            zoomed_reds((100, -200), (3, 4)),
            [[40, 50, 60], [40, 50, 60], [10, 20, 30], [10, 20, 30]]
        );
        // Both at once: a half turn of the picture.
        assert_eq!(
            zoomed_reds((-100, -100), (3, 2)),
            [[60, 50, 40], [30, 20, 10]]
        );
    }

    #[test]
    fn a_mirrored_picture_matches_the_per_pixel_path() {
        // The scanline path and the general one (a tinted paint) mirror alike.
        let pixels = (0..6u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
        let texture = Texture::from_rgba(3, 2, pixels).unwrap();
        let src = Rect::new(0, 0, 3, 2);
        let plain = Paint {
            opacity: 255,
            color: [FULL_PERCENT; 3],
            tint: [0; 3],
            blend: BlendMode::Normal,
        };
        let tinted = Paint {
            tint: [1, 0, 0],
            ..plain
        };
        for flip in [(true, false), (false, true), (true, true)] {
            for size in [(3, 2), (6, 4), (2, 3)] {
                let drawn = |paint: Paint| {
                    let mut fb = FrameBuffer::new(8, 8);
                    draw_scaled_flipped(&mut fb, &texture, src, (1, 1), size, paint, flip);
                    fb.pixels.iter().map(|c| c.r).collect::<Vec<_>>()
                };
                let general = drawn(tinted);
                let fast = drawn(plain);
                // A one-step tint shifts the red by at most that step.
                for (a, b) in fast.iter().zip(&general) {
                    assert!(a.abs_diff(*b) <= 1, "{flip:?} {size:?}");
                }
            }
        }
    }

    #[test]
    fn a_mirrored_rotation_turns_the_image_back_to_front() {
        let pixels = (0..8u8).map(|i| Color::rgb(10 * (1 + i), 0, 0)).collect();
        let texture = Texture::from_rgba(4, 2, pixels).unwrap();
        let src = Rect::new(0, 0, 4, 2);
        let paint = Paint {
            opacity: 255,
            color: [FULL_PERCENT; 3],
            tint: [0; 3],
            blend: BlendMode::Normal,
        };
        let drawn = |flip: (bool, bool)| {
            let mut fb = FrameBuffer::new(4, 2);
            let turn = Rotation {
                pivot: (2, 1),
                scale: (1.0, 1.0),
                flip,
                angle: 0,
            };
            draw_rotated(&mut fb, &texture, src, turn, paint);
            fb.pixels.iter().map(|c| c.r).collect::<Vec<_>>()
        };
        assert_eq!(drawn((false, false)), [10, 20, 30, 40, 50, 60, 70, 80]);
        assert_eq!(drawn((true, false)), [40, 30, 20, 10, 80, 70, 60, 50]);
        assert_eq!(drawn((false, true)), [50, 60, 70, 80, 10, 20, 30, 40]);
    }

    #[test]
    fn a_picture_color_is_the_base_brightness_a_blink_raises() {
        // CE 94's cursor: color 0 %, additive. At rest it adds nothing; a
        // positive tint (Blink A) lifts it from black up to the texture
        let images = textures(&[("gray.png", solid(1, 1, Color::rgb(100, 100, 100)))]);
        let base = Color::rgb(50, 120, 200);
        let drawn = |color: Option<[i32; 3]>, tint: Option<[i32; 3]>| {
            let mut pictures = Pictures::new();
            let change = PictureChange {
                blend: BlendMode::from_code(1),
                color,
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
            render_pictures(
                &mut fb,
                &bitmap(),
                &pictures,
                &images,
                &HashMap::new(),
                (0, 0),
            );
            fb.get_pixel(0, 0).unwrap()
        };
        let black = Some([0; 3]);
        assert_eq!(drawn(black, None), base, "unselected: invisible");
        let lit = drawn(black, Some(channels(50, 50, 50)));
        assert!(lit.r > base.r && lit.r < base.r + 100, "{lit:?}");
        let full = drawn(black, Some(channels(100, 100, 100)));
        assert_eq!(full, Color::rgb(149, 219, 255));
        // Half color is half the texture.
        assert_eq!(drawn(Some([50; 3]), None), Color::rgb(99, 169, 249));
    }

    #[test]
    fn a_blink_over_full_color_brightens_toward_white() {
        // Game.exe draws the brightness above 255 in a second additive pass:
        // color 100 % with a positive tint
        // (CE 179's Blink A `[100, 100, 100]`) lifts a texture toward white.
        let paint = |color: i32, tint: i32| Paint {
            opacity: u8::MAX,
            color: [color; 3],
            tint: [tint; 3],
            blend: BlendMode::Normal,
        };
        let texture = Color::rgb(100, 60, 0);
        assert_eq!(paint(100, 0).tinted(texture), texture, "at rest");
        let lit = paint(100, 255).tinted(texture);
        assert_eq!(lit, Color::rgb(200, 120, 0), "twice the texture");
        assert_eq!(
            paint(100, 255).tinted(Color::rgb(200, 255, 0)),
            Color::rgb(255, 255, 0),
            "saturating at white"
        );
        // Color 0 % has no base to exceed: a full tint is the texture as is.
        assert_eq!(paint(0, 255).tinted(texture), texture);
    }

    #[test]
    fn a_tint_below_full_color_dims() {
        let images = textures(&[("gray.png", solid(2, 2, Color::rgb(100, 100, 100)))]);
        let draw = |tint: [i32; 3]| {
            let mut pictures = Pictures::new();
            show(&mut pictures, 1, file("gray.png"), at(0, 0));
            effect(
                &mut pictures,
                1,
                PictureEffect::AdjustColor {
                    color: tint.map(PictureEffect::channel),
                    duration: 0,
                },
            );
            let mut fb = FrameBuffer::new(8, 8);
            render_pictures(
                &mut fb,
                &bitmap(),
                &pictures,
                &images,
                &HashMap::new(),
                (0, 0),
            );
            fb.get_pixel(0, 0).unwrap()
        };
        let half = draw([-50, -50, -50]);
        assert!(half.r < 100 && half.r > 0, "{half:?}");
        assert_eq!(draw([-100, -100, -100]), Color::rgb(0, 0, 0));
    }

    #[test]
    fn z_order_draws_over_higher_ids() {
        // SampleMapA event 20: pictures 10, 11 and 12 overlap; 290 type 28
        // lifts 10 (Z-order 1) over 11 and 12 (Z-order 0),.
        let images = textures(&[
            ("red.png", solid(4, 4, Color::rgb(255, 0, 0))),
            ("green.png", solid(4, 4, Color::rgb(0, 255, 0))),
            ("blue.png", solid(4, 4, Color::rgb(0, 0, 255))),
        ]);
        let mut pictures = Pictures::new();
        show(&mut pictures, 10, file("red.png"), at(0, 0));
        show(&mut pictures, 11, file("green.png"), at(1, 0));
        show(&mut pictures, 12, file("blue.png"), at(2, 0));
        let drawn = |pictures: &Pictures| {
            let mut fb = FrameBuffer::new(8, 4);
            render_pictures(
                &mut fb,
                &bitmap(),
                pictures,
                &images,
                &HashMap::new(),
                (0, 0),
            );
            [1, 2, 4, 5].map(|x| fb.get_pixel(x, 0).unwrap())
        };
        let (red, green, blue) = (
            Color::rgb(255, 0, 0),
            Color::rgb(0, 255, 0),
            Color::rgb(0, 0, 255),
        );
        // Equal Z-orders: the higher ID on top.
        assert_eq!(drawn(&pictures), [green, blue, blue, blue]);
        effect(&mut pictures, 10, PictureEffect::ZOrder(1));
        assert_eq!(drawn(&pictures), [red, red, blue, blue]);
        // A negative Z-order goes under every picture at 0.
        effect(&mut pictures, 10, PictureEffect::ZOrder(0));
        effect(&mut pictures, 12, PictureEffect::ZOrder(-1));
        assert_eq!(drawn(&pictures), [green, green, green, blue]);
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
            render_pictures(
                &mut fb,
                &bitmap(),
                &pictures,
                &images,
                &HashMap::new(),
                (0, 0),
            );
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        // 8 x 4 centered on (10, 10): x 6..14, y 8..12, half white.
        let half = fb.get_pixel(6, 8).unwrap();
        assert_eq!((half.r, half.a), (128, 255));
        assert_eq!(fb.get_pixel(13, 11), Some(half));
        for (x, y) in [(5, 8), (14, 8), (6, 7), (6, 12)] {
            assert_eq!(fb.get_pixel(x, y), Some(Color::BLACK), "({x}, {y})");
        }
    }

    /// A 4 x 2 image whose pixel `(x, y)` is `rgb(10 + 60x, 10 + 100y, 7)`.
    fn numbered() -> Texture {
        let pixels = (0..2)
            .flat_map(|y| (0..4).map(move |x| texel(x, y)))
            .collect();
        Texture::from_rgba(4, 2, pixels).unwrap()
    }

    fn texel(x: u8, y: u8) -> Color {
        Color::rgb(10 + 60 * x, 10 + 100 * y, 7)
    }

    /// `numbered()` drawn with `anchor` at `(x, y)` and `angle` on a black
    /// 24 x 24 frame.
    fn turned(anchor: Anchor, (x, y): (i32, i32), angle: i32) -> FrameBuffer {
        let images = textures(&[("n.png", numbered())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(anchor),
            angle: Some(angle),
            ..at(x, y)
        };
        show(&mut pictures, 1, file("n.png"), change);
        let mut fb = FrameBuffer::new(24, 24);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb
    }

    /// The smallest box `(left, top, right, bottom)`, exclusive, around the
    /// non-black pixels.
    fn drawn_box(fb: &FrameBuffer) -> (u32, u32, u32, u32) {
        let mut found = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..fb.height {
            for x in 0..fb.width {
                if fb.get_pixel(x, y) != Some(Color::BLACK) {
                    found = (
                        found.0.min(x),
                        found.1.min(y),
                        found.2.max(x + 1),
                        found.3.max(y + 1),
                    );
                }
            }
        }
        found
    }

    #[test]
    fn a_quarter_turn_swaps_width_and_height_clockwise() {
        // Top-left anchor: the 4 x 2 box at (10, 10) turns about its center
        // (12, 11) into a 2 x 4 box.
        let fb = turned(Anchor::TopLeft, (10, 10), 900);
        assert_eq!(drawn_box(&fb), (11, 9, 13, 13));
        // Clockwise: the top-left pixel goes to the top-right corner, the
        // bottom-right one to the bottom-left.
        assert_eq!(fb.get_pixel(12, 9), Some(texel(0, 0)));
        assert_eq!(fb.get_pixel(11, 9), Some(texel(0, 1)));
        assert_eq!(fb.get_pixel(12, 12), Some(texel(3, 0)));
        assert_eq!(fb.get_pixel(11, 12), Some(texel(3, 1)));
        // A quarter turn the other way mirrors that.
        let back = turned(Anchor::TopLeft, (10, 10), -900);
        assert_eq!(drawn_box(&back), (11, 9, 13, 13));
        assert_eq!(back.get_pixel(11, 12), Some(texel(0, 0)));
        assert_eq!(back.get_pixel(12, 9), Some(texel(3, 1)));
    }

    #[test]
    fn a_half_turn_inverts_the_image_in_place() {
        let fb = turned(Anchor::TopLeft, (10, 10), 1800);
        assert_eq!(drawn_box(&fb), (10, 10, 14, 12));
        for y in 0..2 {
            for x in 0..4 {
                assert_eq!(
                    fb.get_pixel(13 - u32::from(x), 11 - u32::from(y)),
                    Some(texel(x, y)),
                    "({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn whole_turns_draw_like_no_angle() {
        let plain = turned(Anchor::TopLeft, (10, 10), 0);
        assert_eq!(plain.get_pixel(10, 10), Some(texel(0, 0)));
        for angle in [3600, -3600, 7200] {
            assert_eq!(turned(Anchor::TopLeft, (10, 10), angle), plain, "{angle}");
        }
    }

    #[test]
    fn rotation_pivots_on_the_anchored_box_center() {
        // Centered: the pivot is the anchor point itself.
        let fb = turned(Anchor::Center, (10, 10), 900);
        assert_eq!(drawn_box(&fb), (9, 8, 11, 12));
        assert_eq!(fb.get_pixel(10, 8), Some(texel(0, 0)));
        // Bottom-center: the box above (10, 10), center (10, 9).
        let fb = turned(Anchor::BottomCenter, (10, 10), 900);
        assert_eq!(drawn_box(&fb), (9, 7, 11, 11));
        assert_eq!(fb.get_pixel(10, 7), Some(texel(0, 0)));
        // Half a turn keeps every anchor's box where it was.
        for (anchor, at) in [
            (Anchor::TopLeft, (6, 8)),
            (Anchor::Center, (8, 9)),
            (Anchor::BottomCenter, (8, 10)),
            (Anchor::BottomRight, (10, 10)),
        ] {
            let fb = turned(anchor, at, 1800);
            assert_eq!(drawn_box(&fb), (6, 8, 10, 10), "{anchor:?}");
        }
    }

    #[test]
    fn rotation_pivot_follows_game_exe_rounding() {
        // An odd 5 x 3 box: centered-top / bottom anchors truncate their
        // half sizes on their own.
        let pivot = |anchor, at| rotation_pivot(anchor, at, (5, 3), (100, 100));
        assert_eq!(pivot(Anchor::TopLeft, (10, 10)), (12, 11));
        assert_eq!(pivot(Anchor::BottomRight, (10, 10)), (7, 8));
        assert_eq!(pivot(Anchor::TopCenter, (10, 10)), (10, 11));
        assert_eq!(pivot(Anchor::BottomCenter, (10, 10)), (10, 8));
        // Truncation is toward zero, as `cvttss2si`.
        assert_eq!(pivot(Anchor::TopLeft, (-4, -4)), (-1, -2));
        // Zoom scales the box first.
        let zoomed = rotation_pivot(Anchor::TopLeft, (0, 0), (4, 2), (200, 300));
        assert_eq!(zoomed, (4, 3));
    }

    #[test]
    fn rotated_pictures_clip_at_the_frame_and_keep_their_paint() {
        let images = textures(&[("n.png", numbered())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            angle: Some(450),
            opacity: Some(128),
            zoom_width: Some(300),
            zoom_height: Some(300),
            blend: BlendMode::from_code(1),
            ..at(-6, -3)
        };
        show(&mut pictures, 1, file("n.png"), change);
        let mut fb = FrameBuffer::new(8, 8);
        fb.clear(Color::rgb(0, 0, 100));
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        // Around the pivot (0, 0), half of the 12 x 6 image lands on the
        // frame, added at half strength.
        let at_pivot = fb.get_pixel(0, 0).unwrap();
        assert_ne!(at_pivot, Color::rgb(0, 0, 100));
        assert!(at_pivot.b > 100 && at_pivot.b < 110, "{at_pivot:?}");
        assert_eq!(fb.get_pixel(7, 7), Some(Color::rgb(0, 0, 100)));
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        assert_eq!(fb.get_pixel(0, 0), Some(Color::GREEN));
        assert_eq!(fb.get_pixel(2, 0), Some(Color::BLACK), "one cell wide");
    }

    #[test]
    fn an_auto_pattern_switch_picks_the_cell_over_the_pictures_own_pattern() {
        use wolf_core::picture::{PictureAction, PictureCommand};
        use wolf_core::picture_effect::{PatternMode, PictureEffect};
        let mut pixels = vec![Color::RED; 8];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            if i % 4 >= 2 {
                *pixel = Color::GREEN;
            }
        }
        let images = textures(&[("sheet.png", Texture::from_rgba(4, 2, pixels).unwrap())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            divisions: Some((2, 1)),
            pattern: Some(1),
            ..at(0, 0)
        };
        show(&mut pictures, 1, file("sheet.png"), change);
        // From cell 2 (green) to 1 (red) every frame, once.
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::AutoPattern {
                first: 2,
                last: 1,
                interval: 1,
                mode: PatternMode::Once,
            }),
        });
        let draw = |pictures: &Pictures| {
            let mut fb = FrameBuffer::new(4, 2);
            render_pictures(
                &mut fb,
                &bitmap(),
                pictures,
                &images,
                &HashMap::new(),
                (0, 0),
            );
            fb.get_pixel(0, 0)
        };
        assert_eq!(draw(&pictures), Some(Color::GREEN));
        pictures.tick();
        assert_eq!(draw(&pictures), Some(Color::RED));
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        assert_eq!(fb.get_pixel(1, 1), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(10, 6), Some(Color::WHITE));
        assert_eq!(fb.get_pixel(5, 1), Some(grey));
        assert_eq!(fb.get_pixel(1, 4), Some(grey));
        assert_eq!(fb.get_pixel(5, 3), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(11, 7), Some(Color::BLACK));
    }

    /// `skin` as the window picture `"w.png"` of `size` at the origin, drawn
    /// on a `frame`-sized surface.
    fn window_pixels(skin: Texture, size: (i32, i32), frame: (u32, u32)) -> FrameBuffer {
        let images = textures(&[("w.png", skin)]);
        let window = PictureSource::Window {
            file: "w.png".to_owned(),
            width: size.0,
            height: size.1,
        };
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, window, at(0, 0));
        render_scaled(&pictures, &images, &HashMap::new(), frame, 1)
    }

    #[test]
    fn a_window_shorter_than_two_cells_overlaps_its_corners() {
        // 6 x 6 skin, cells of 2 pixels: a red top-left piece, a blue
        // bottom-left one, a green top-right one, a yellow bottom-right
        // one, and white elsewhere. A window 3 high is shorter than two
        // cells: the bottom pieces are drawn at full size over the top ones
        // from row 1 on, not the image squeezed into 3 rows.
        let mut pixels = vec![Color::WHITE; 36];
        let mut fill = |column: usize, row: usize, color: Color| {
            for y in 0..2 {
                for x in 0..2 {
                    pixels[(row * 2 + y) * 6 + column * 2 + x] = color;
                }
            }
        };
        fill(0, 0, Color::RED);
        fill(0, 2, Color::BLUE);
        fill(2, 0, Color::GREEN);
        fill(2, 2, Color::rgb(255, 255, 0));
        let fb = window_pixels(Texture::from_rgba(6, 6, pixels).unwrap(), (8, 3), (10, 5));
        assert_eq!(fb.get_pixel(0, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(1, 0), Some(Color::RED));
        assert_eq!(fb.get_pixel(0, 1), Some(Color::BLUE), "bottom over top");
        assert_eq!(fb.get_pixel(1, 2), Some(Color::BLUE));
        assert_eq!(fb.get_pixel(7, 0), Some(Color::GREEN));
        assert_eq!(fb.get_pixel(7, 1), Some(Color::rgb(255, 255, 0)));
        assert_eq!(fb.get_pixel(0, 3), Some(Color::BLACK), "no row 3");
    }

    #[test]
    fn window_edges_stretch_their_piece_along_the_side() {
        // 12 x 12 skin, cells of 4: the top edge's piece (columns 4..8 of
        // row 0) holds four distinct levels, a gradient the frame spreads
        // over the whole side (the Sample Games' `WindowBase.png`).
        let mut pixels = vec![Color::WHITE; 144];
        for x in 0..4u8 {
            pixels[4 + usize::from(x)] = Color::rgb(10 * (x + 1), 0, 0);
        }
        let skin = Texture::from_rgba(12, 12, pixels).unwrap();
        // 20 wide: the edge spans x = 4..16, three destination pixels per
        // source column.
        let fb = window_pixels(skin, (20, 10), (22, 12));
        let top: Vec<_> = (4..16)
            .map(|x| fb.get_pixel(x, 0).map(|c| c.r / 10))
            .collect();
        assert_eq!(top, [1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4].map(Some));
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
        assert_eq!(shape("Picture/Box.png"), None);
        assert_eq!(shape("<square>"), None);
    }

    #[test]
    fn lines_circles_and_triangles_are_read_from_window_names() {
        let line = |width| Some(Shape::Line { width });
        assert_eq!(shape("<LINE>"), line(1));
        assert_eq!(shape("<LINE>FRAME"), line(1), "lines have no outline");
        // `atoi` of the rest after `<LINE-`, 1 below 1.
        assert_eq!(shape("<LINE-3>"), line(3));
        assert_eq!(shape("<LINE-12>"), line(12));
        assert_eq!(shape("<LINE-0>"), line(1));
        assert_eq!(shape("<LINE--4>"), line(1));
        assert_eq!(shape("<LINE-x>"), line(1));
        assert_eq!(shape("<CIRCLE>"), Some(Shape::Circle { filled: true }));
        assert_eq!(
            shape("<CIRCLE>FRAME"),
            Some(Shape::Circle { filled: false })
        );
        let triangle = |direction, filled| Some(Shape::Triangle { direction, filled });
        assert_eq!(
            shape("<TRI-DOWN>"),
            triangle(Some(TriangleDirection::Down), true)
        );
        assert_eq!(
            shape("<TRI-LEFT>"),
            triangle(Some(TriangleDirection::Left), true)
        );
        assert_eq!(
            shape("<TRI-RIGHT>"),
            triangle(Some(TriangleDirection::Right), true)
        );
        assert_eq!(
            shape("<TRI-UP>"),
            triangle(Some(TriangleDirection::Up), true)
        );
        assert_eq!(
            shape("<TRI-UP>FRAME"),
            triangle(Some(TriangleDirection::Up), false)
        );
        // The direction must follow `<TRI-` at once; others are a load
        // error in Game.exe and draw nothing.
        assert_eq!(shape("<TRI-SIDE>"), triangle(None, true));
        assert_eq!(shape("<TRI- UP>"), triangle(None, true));
    }

    /// Draws the window shape `name` of `size` at `origin` on a black
    /// `w` x `h` frame, as rows of `#` (drawn) and `.` (black).
    fn shape_rows(name: &str, size: (i32, i32), origin: (i32, i32), w: u32, h: u32) -> Vec<String> {
        let mut pictures = Pictures::new();
        let window = PictureSource::Window {
            file: name.to_owned(),
            width: size.0,
            height: size.1,
        };
        show(&mut pictures, 1, window, at(origin.0, origin.1));
        let mut fb = FrameBuffer::new(w, h);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| match fb.get_pixel(x, y) {
                        Some(Color::BLACK) => '.',
                        _ => '#',
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn lines_run_from_corner_to_corner_without_the_last_pixel() {
        // CE 95's underlines are 0 pixels high: the top row, `w` long.
        assert_eq!(
            shape_rows("<LINE>", (6, 0), (1, 2), 8, 4),
            ["........", "........", ".######.", "........"]
        );
        assert_eq!(
            shape_rows("<LINE>", (3, 3), (0, 0), 4, 4),
            ["#...", ".#..", "..#.", "...."]
        );
        // Odd widths across a straight line: a box centered on it.
        assert_eq!(
            shape_rows("<LINE-3>", (4, 0), (0, 2), 5, 5),
            [".....", "####.", "####.", "####.", "....."]
        );
        assert_eq!(
            shape_rows("<LINE-3>", (0, 3), (2, 0), 5, 4),
            [".###.", ".###.", ".###.", "....."]
        );
        // Even widths: the line's corners moved width / 2 either way.
        assert_eq!(
            shape_rows("<LINE-2>", (4, 0), (0, 2), 5, 4),
            [".....", "####.", "####.", "....."]
        );
        // Width 0 is read as 1.
        assert_eq!(
            shape_rows("<LINE-0>", (3, 0), (0, 1), 4, 3),
            ["....", "###.", "...."]
        );
    }

    #[test]
    fn circles_fill_or_outline_the_ellipse_in_the_window() {
        // Center (2, 2), radii 2: every offset with dx² + dy² <= 4.
        assert_eq!(
            shape_rows("<CIRCLE>", (4, 4), (0, 0), 6, 6),
            ["..#...", ".###..", "#####.", ".###..", "..#...", "......"]
        );
        assert_eq!(
            shape_rows("<CIRCLE>FRAME", (4, 4), (0, 0), 6, 6),
            ["..#...", ".#.#..", "#...#.", ".#.#..", "..#...", "......"]
        );
        // Center (4, 1), radii 3 and 1.
        assert_eq!(
            shape_rows("<CIRCLE>", (6, 2), (1, 0), 9, 3),
            ["....#....", ".#######.", "....#...."]
        );
        // A radius below 1 draws nothing.
        assert_eq!(
            shape_rows("<CIRCLE>", (1, 4), (0, 0), 3, 5),
            ["...", "...", "...", "...", "..."]
        );
    }

    #[test]
    fn triangles_point_their_way_across_the_window() {
        let filled = |name| shape_rows(name, (4, 4), (0, 0), 5, 5);
        assert_eq!(
            filled("<TRI-DOWN>"),
            ["####.", ".##..", ".##..", ".....", "....."]
        );
        assert_eq!(
            filled("<TRI-UP>"),
            [".....", ".##..", ".##..", "####.", "....."]
        );
        assert_eq!(
            filled("<TRI-LEFT>"),
            ["...#.", ".###.", ".###.", "...#.", "....."]
        );
        assert_eq!(
            filled("<TRI-RIGHT>"),
            ["#....", "###..", "###..", "#....", "....."]
        );
        assert_eq!(
            filled("<TRI-SIDE>"),
            [".....", ".....", ".....", ".....", "....."]
        );
        // Outlines join the corners (left, bottom), (right, bottom) and
        // (center, top), which lie on the window's far edges.
        let frame = filled("<TRI-UP>FRAME");
        let at = |x: usize, y: usize| frame[y].as_bytes()[x] == b'#';
        assert!(at(2, 0), "apex");
        assert_eq!(frame[4], "#####", "base");
        assert!(at(1, 2) && at(3, 2), "sides");
        assert!(!at(2, 2) && !at(2, 3), "hollow");
    }

    #[test]
    fn line_circle_and_triangle_shapes_are_tinted() {
        let mut pictures = Pictures::new();
        let half_red = |x, y| PictureChange {
            color: Some([50, 100, 100]),
            ..at(x, y)
        };
        let window = |file: &str, width, height| PictureSource::Window {
            file: file.to_owned(),
            width,
            height,
        };
        show(&mut pictures, 1, window("<LINE>", 2, 0), half_red(0, 0));
        show(&mut pictures, 2, window("<CIRCLE>", 2, 2), half_red(0, 2));
        show(&mut pictures, 3, window("<TRI-DOWN>", 2, 2), half_red(4, 0));
        let mut fb = FrameBuffer::new(8, 8);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        let pink = Some(Color::rgb(127, 255, 255));
        for (x, y) in [(0, 0), (1, 3), (4, 0)] {
            assert_eq!(fb.get_pixel(x, y), pink, "({x}, {y})");
        }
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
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

    /// `numbered()` stretched to `corners` on a black 12 x 12 frame.
    fn quad(corners: Corners) -> FrameBuffer {
        let images = textures(&[("n.png", numbered())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            free_transform: Some(corners),
            ..PictureChange::default()
        };
        show(&mut pictures, 1, file("n.png"), change);
        let mut fb = FrameBuffer::new(12, 12);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb
    }

    #[test]
    fn free_transform_stretches_the_cell_to_its_corners() {
        // Twice the 4 x 2 image's size: each texel covers 2 x 2 pixels.
        let fb = quad([(2, 2), (10, 2), (2, 6), (10, 6)]);
        for (x, y) in [(2, 2), (3, 3), (9, 5), (6, 4)] {
            let expected = texel(
                u8::try_from((x - 2) / 2).unwrap(),
                u8::try_from((y - 2) / 2).unwrap(),
            );
            assert_eq!(fb.get_pixel(x, y), Some(expected), "({x}, {y})");
        }
        assert_eq!(drawn_box(&fb), (2, 2, 10, 6));
        // A parallelogram leaning right: frame (u + v, v), affine.
        let fb = quad([(0, 0), (4, 0), (2, 2), (6, 2)]);
        assert_eq!(fb.get_pixel(1, 0), Some(texel(1, 0)));
        assert_eq!(fb.get_pixel(3, 1), Some(texel(2, 1)));
        assert_eq!(fb.get_pixel(5, 1), Some(texel(3, 1)));
        assert_eq!(fb.get_pixel(0, 1), Some(Color::BLACK), "left of the lean");
        assert_eq!(fb.get_pixel(5, 0), Some(Color::BLACK));
    }

    /// `numbered()` stretched to `corners` and zoomed by effect 4 to
    /// `percent` about `centre`, on a black 12 x 12 frame.
    fn zoomed_quad(corners: Corners, centre: (i32, i32), percent: i32) -> FrameBuffer {
        let images = textures(&[("n.png", numbered())]);
        let mut pictures = Pictures::new();
        let change = PictureChange {
            free_transform: Some(corners),
            ..PictureChange::default()
        };
        show(&mut pictures, 1, file("n.png"), change);
        effect(
            &mut pictures,
            1,
            PictureEffect::Zoom {
                x: centre.0,
                y: centre.1,
                percent,
                duration: 0,
            },
        );
        let mut fb = FrameBuffer::new(12, 12);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (0, 0),
        );
        fb
    }

    #[test]
    fn a_zoom_effect_scales_the_corners_of_a_free_transform() {
        // The 4 x 2 cell stretched to 8 x 4 at (2, 2), then halved about the
        // origin: each corner is pulled toward it, to (1, 1)..(5, 3), which
        // is the cell at its natural size.
        let fb = zoomed_quad([(2, 2), (10, 2), (2, 6), (10, 6)], (0, 0), 50);
        assert_eq!(drawn_box(&fb), (1, 1, 5, 3));
        assert_eq!(fb.get_pixel(1, 1), Some(texel(0, 0)));
        assert_eq!(fb.get_pixel(4, 2), Some(texel(3, 1)));
        // The 2 x 1 quad at (2, 2) doubled about the origin: (4, 4)..(8, 6).
        let small = [(2, 2), (4, 2), (2, 3), (4, 3)];
        let fb = zoomed_quad(small, (0, 0), 200);
        assert_eq!(drawn_box(&fb), (4, 4, 8, 6));
        assert_eq!(fb.get_pixel(4, 4), Some(texel(0, 0)));
        assert_eq!(fb.get_pixel(7, 5), Some(texel(3, 1)));
        // About (1, 1) at 300 %: (p - 1) * 3 + 1, so (4, 4)..(10, 7).
        let fb = zoomed_quad(small, (1, 1), 300);
        assert_eq!(drawn_box(&fb), (4, 4, 10, 7));
    }

    #[test]
    fn free_transform_quads_draw_their_diagonal_once_and_clip() {
        let images = textures(&[("red.png", solid(2, 2, Color::RED))]);
        let mut pictures = Pictures::new();
        // Linked to the scroll: (3, 3)..(7, 7) on the map, (-1, -1)..(3, 3)
        // on the frame; half opacity shows a second pass on the diagonal.
        let change = PictureChange {
            free_transform: Some([(3, 3), (7, 3), (3, 7), (7, 7)]),
            opacity: Some(128),
            link_to_scroll: true,
            ..PictureChange::default()
        };
        show(&mut pictures, 1, file("red.png"), change);
        let mut fb = FrameBuffer::new(8, 8);
        fb.clear(Color::rgb(0, 0, 200));
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (4, 4),
        );
        let first = fb.get_pixel(0, 0).unwrap();
        assert_ne!(first, Color::rgb(0, 0, 200));
        for (x, y) in [(1, 1), (2, 2), (0, 2), (2, 0)] {
            assert_eq!(fb.get_pixel(x, y), Some(first), "({x}, {y})");
        }
        assert_eq!(fb.get_pixel(3, 3), Some(Color::rgb(0, 0, 200)));
    }

    /// "II" in a text picture centered at (20, 20) with `angle` and
    /// `opacity` on a black 40 x 40 frame.
    fn turned_text(angle: i32, opacity: i32) -> FrameBuffer {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(Anchor::Center),
            angle: Some(angle),
            opacity: Some(opacity),
            ..at(20, 20)
        };
        let text = expand("II", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(40, 40);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        fb
    }

    #[test]
    fn text_pictures_turn_about_their_box_center() {
        let plain = turned_text(0, 255);
        let (left, top, right, bottom) = drawn_box(&plain);
        // A quarter turn clockwise: the lit area's width and height swap.
        let quarter = turned_text(900, 255);
        let (l, t, r, b) = drawn_box(&quarter);
        assert_eq!((r - l, b - t), (bottom - top, right - left));
        // The 16 x 8 box turns about (20, 20): it stays within 16 rows.
        assert!(t >= 12 && b <= 28, "{:?}", (l, t, r, b));
        // Whole turns keep the axis-aligned drawing.
        for angle in [3600, -3600, 7200] {
            assert_eq!(turned_text(angle, 255), plain, "{angle}");
        }
        // Opacity still applies to the turned text.
        let faded = turned_text(900, 128);
        let lit = faded.pixels.iter().find(|&&c| c != Color::BLACK).unwrap();
        assert!(lit.r > 100 && lit.r < 160, "{lit:?}");
    }

    /// "II" in a text picture centered at (20, 20) with the zoom
    /// `(width, height)` percent and `angle` on a black 40 x 40 frame.
    fn zoomed_text(zoom: (i32, i32), angle: i32) -> FrameBuffer {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            anchor: Some(Anchor::Center),
            angle: Some(angle),
            zoom_width: Some(zoom.0),
            zoom_height: Some(zoom.1),
            ..at(20, 20)
        };
        let text = expand("II", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let mut fb = FrameBuffer::new(40, 40);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
        fb
    }

    #[test]
    fn text_pictures_zoom_horizontally_and_vertically() {
        // CE 64 shrinks "Machine Gun [49]" to fit with zoom mode 3, and
        // moves its right tab to meet the zoomed edge.
        let size = |fb: &FrameBuffer| {
            let (l, t, r, b) = drawn_box(fb);
            (r - l, b - t)
        };
        let plain = zoomed_text((100, 100), 0);
        assert_eq!(plain, turned_text(0, 255));
        let (w, h) = size(&plain);
        // The 16 x 8 box about (20, 20) stays centered when it is zoomed.
        let narrow = zoomed_text((50, 100), 0);
        let (nw, nh) = size(&narrow);
        assert_eq!(nh, h);
        assert!(nw < w && nw >= w / 2 - 1, "{nw} of {w}");
        let (l, _, r, _) = drawn_box(&narrow);
        assert!(l >= 16 && r <= 24, "{l}..{r}");
        let tall = zoomed_text((100, 200), 0);
        let (tw, th) = size(&tall);
        assert_eq!(tw, w);
        assert!(th >= 2 * h - 2 && th <= 2 * h + 2, "{th} of {h}");
        // A zoom of 0 draws nothing.
        assert_eq!(zoomed_text((0, 100), 0), {
            let mut fb = FrameBuffer::new(40, 40);
            fb.clear(Color::BLACK);
            fb
        });
    }

    #[test]
    fn a_text_picture_zoom_is_a_percentage_of_the_scaled_box() {
        let mut pictures = Pictures::new();
        let change = PictureChange {
            zoom_width: Some(50),
            ..at(0, 0)
        };
        show(
            &mut pictures,
            1,
            PictureSource::Text(expand("II", |_, _| None)),
            change,
        );
        let mut fb = FrameBuffer::new(40, 24);
        render_pictures_scaled(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
            2,
        );
        // The 32 x 16 box at 2 x is halved to 16 wide, not 8.
        let (_, _, right, bottom) = drawn_box(&fb);
        assert!(right > 8 && right <= 16, "{right}");
        assert!(bottom > 8 && bottom <= 16, "{bottom}");
    }

    #[test]
    fn turned_text_pictures_keep_their_zoom() {
        let (l, t, r, b) = drawn_box(&zoomed_text((100, 100), 900));
        let (zl, zt, zr, zb) = drawn_box(&zoomed_text((200, 100), 900));
        // Zoomed wider, the quarter turn is that much taller.
        assert_eq!(zr - zl, r - l);
        let (height, zoomed) = (b - t, zb - zt);
        assert!(zoomed >= 2 * height - 2 && zoomed <= 2 * height + 2);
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
        );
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
    fn text_pictures_draw_their_icons() {
        // "I", icon 2 (4 x 4 red) at half size, "I": the icon at x 8..10 on
        // the bottom of the 8-pixel line, the second "I" right after it.
        let icons = HashMap::from([(InlineImage::Icon(2), solid(4, 4, Color::RED))]);
        let mut pictures = Pictures::new();
        let text = expand("I\\isize[50]\\i[2]I\\i[3]", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), at(0, 0));
        let mut fb = FrameBuffer::new(24, 8);
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &HashMap::new(),
            &icons,
            (0, 0),
        );
        assert_eq!(fb.get_pixel(8, 6), Some(Color::RED));
        assert_eq!(fb.get_pixel(9, 7), Some(Color::RED));
        assert_eq!(fb.get_pixel(10, 6), Some(Color::BLACK));
        assert_eq!(fb.get_pixel(8, 5), Some(Color::BLACK));
        // 'I' lights columns 1..=4 of its cell.
        assert_eq!(fb.get_pixel(11, 0), Some(PICTURE_TEXT));
        // Command 124's size counts the icon; icon 3 has no image.
        let text = expand("I\\i[2]\\i[3]", |_, _| None);
        assert_eq!(
            text_size(&bitmap(), &text, |image| image_size(&icons, image)),
            (12, 8)
        );
        assert_eq!(text_size(&bitmap(), &text, |_| None), (8, 8));
    }

    #[test]
    fn text_pictures_take_their_colors_from_the_games_palette() {
        // A game may define row 16 of "Text Colors" (black); the defaults have
        // no such row and would draw white.
        let mut pictures = Pictures::new();
        let text = expand("\\c[16]I", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), at(0, 0));
        let draw = |fonts: &FontEngine| {
            let mut fb = FrameBuffer::new(8, 8);
            render_pictures(
                &mut fb,
                fonts,
                &pictures,
                &HashMap::new(),
                &HashMap::new(),
                (0, 0),
            );
            fb.get_pixel(3, 0)
        };
        assert_eq!(draw(&bitmap()), Some(PICTURE_TEXT), "no palette: white");
        let mut fonts = bitmap();
        let mut colors = vec![PICTURE_TEXT; 16];
        colors.push(Color::RED);
        fonts.set_palette(colors);
        assert_eq!(fonts.palette_color(16), Some(Color::RED));
        assert_eq!(fonts.palette_color(17), None);
        assert_eq!(draw(&fonts), Some(Color::RED), "row 16 of the palette");
    }

    /// Draws `pictures` onto a `size` buffer at presentation `scale`.
    fn render_scaled(
        pictures: &Pictures,
        textures: &HashMap<String, Texture>,
        icons: &InlineImages,
        size: (u32, u32),
        scale: u32,
    ) -> FrameBuffer {
        let mut fb = FrameBuffer::new(size.0, size.1);
        render_pictures_scaled(&mut fb, &bitmap(), pictures, textures, icons, (0, 0), scale);
        fb
    }

    #[test]
    fn scaled_file_pictures_are_placed_and_zoomed_by_the_scale() {
        // A 2 x 2 red image at (3, 3) fills 6..10 on a 2x surface.
        let images = textures(&[("a.png", solid(2, 2, Color::RED))]);
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, file("a.png"), at(3, 3));
        let fb = render_scaled(&pictures, &images, &HashMap::new(), (16, 16), 2);
        let red = |x: u32, y: u32| fb.get_pixel(x, y) == Some(Color::RED);
        assert!(red(6, 6) && red(9, 9));
        assert!(!red(5, 6) && !red(10, 6) && !red(6, 10));
    }

    #[test]
    fn scaled_window_pictures_keep_their_frame_in_scaled_cells() {
        // A 3 x 3 skin of one pixel per cell, as a 6 x 6 window at (1, 1):
        // on a 2x surface the corner cells are 2 pixels, the middle 8.
        let mut skin = vec![Color::WHITE; 9];
        skin[0] = Color::RED;
        skin[4] = Color::GREEN;
        let images = textures(&[("w.png", Texture::from_rgba(3, 3, skin).unwrap())]);
        let window = PictureSource::Window {
            file: "w.png".to_owned(),
            width: 6,
            height: 6,
        };
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, window, at(1, 1));
        let fb = render_scaled(&pictures, &images, &HashMap::new(), (16, 16), 2);
        assert_eq!(fb.get_pixel(2, 2), Some(Color::RED));
        assert_eq!(fb.get_pixel(3, 3), Some(Color::RED));
        assert_eq!(fb.get_pixel(4, 4), Some(Color::GREEN));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK));
    }

    #[test]
    fn scaled_shapes_and_lines_grow_with_the_scale() {
        let shape = |name: &str, width, height| PictureSource::Window {
            file: name.to_owned(),
            width,
            height,
        };
        let mut pictures = Pictures::new();
        show(&mut pictures, 1, shape(SQUARE, 4, 4), at(1, 1));
        show(&mut pictures, 2, shape("<SQUARE>FRAME", 6, 6), at(8, 8));
        let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 2);
        let white = |x: u32, y: u32| fb.get_pixel(x, y) == Some(Color::WHITE);
        assert!(white(2, 2) && white(9, 9));
        assert!(!white(1, 2) && !white(10, 2) && !white(2, 10));
        // The outline is one pixel thick whatever the scale, around the 12 x 12 box.
        assert!(white(16, 16) && white(16, 27) && white(27, 16) && white(27, 27));
        assert!(!white(17, 17), "hollow");
        assert!(!white(16, 28) && !white(15, 16), "inside the box");
    }

    #[test]
    fn a_square_outline_is_one_pixel_thick_at_every_scale() {
        // The portrait box of the Sample's menu, at the draw multipliers a game can have: the
        // outline is the ring of the box's own border pixels, rows `top` and `top + h - 1`.
        for scale in 1..=3u32 {
            let window = PictureSource::Window {
                file: "<SQUARE>FRAME".to_owned(),
                width: 8,
                height: 6,
            };
            let mut pictures = Pictures::new();
            show(&mut pictures, 1, window, at(5, 3));
            let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (40, 40), scale);
            let (w, h) = (8 * scale, 6 * scale);
            let (x, y) = (5 * scale, 3 * scale);
            let lit = (0..fb.height)
                .flat_map(|py| (0..fb.width).map(move |px| (px, py)))
                .filter(|&(px, py)| fb.get_pixel(px, py) == Some(Color::WHITE))
                .count();
            let ring = usize::try_from(2 * (w + h) - 4).unwrap();
            assert_eq!(lit, ring, "scale {scale}");
            let white = |px: u32, py: u32| fb.get_pixel(px, py) == Some(Color::WHITE);
            assert!(white(x, y) && white(x + w - 1, y + h - 1), "scale {scale}");
            assert!(white(x + w / 2, y) && white(x + w / 2, y + h - 1));
            assert!(white(x, y + h / 2) && white(x + w - 1, y + h / 2));
        }
    }

    #[test]
    fn scaled_text_pictures_are_enlarged_from_the_logical_layer() {
        // "I" at (2, 1): its cell is 8 x 8 at scale 1 and 16 x 16 at (4, 2)
        // at scale 2.
        let mut pictures = Pictures::new();
        let text = expand("I", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), at(2, 1));
        let ink = |fb: &FrameBuffer| {
            let lit: Vec<(u32, u32)> = (0..fb.height)
                .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.get_pixel(x, y) == Some(PICTURE_TEXT))
                .collect();
            let bound = |pick: fn(&(u32, u32)) -> u32| {
                (
                    lit.iter().map(pick).min().unwrap(),
                    lit.iter().map(pick).max().unwrap(),
                )
            };
            (bound(|p| p.0), bound(|p| p.1))
        };
        let one = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 1);
        let two = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 32), 2);
        let (x1, y1) = ink(&one);
        let (x2, y2) = ink(&two);
        assert!(x1.0 >= 2 && x1.1 < 10 && y1.0 >= 1 && y1.1 < 9);
        assert!(x2.0 >= 4 && x2.1 < 20 && y2.0 >= 2 && y2.1 < 18);
        assert!(x2.1 - x2.0 > x1.1 - x1.0, "wider glyph, not just moved");
        assert!(y2.1 - y2.0 > y1.1 - y1.0, "taller glyph, not just moved");
    }

    #[test]
    fn scaled_picture_text_is_one_bit_with_a_presentation_pixel_shadow() {
        // Picture text is rasterised on the logical layer and the layer
        // enlarged nearest, so every face pixel is a 2 x 2 block at scale 2;
        // the shadow is that face moved one presentation pixel down and
        // right, not a block (the save menu's text natively shows 2 x 2
        // blocks with a 1-pixel shadow).
        let mut fonts = bitmap();
        fonts.set_font_mode(FontMode::Retro);
        fonts.set_shadow_variable(1);
        let mut pictures = Pictures::new();
        let text = expand("I", |_, _| None);
        show(&mut pictures, 1, PictureSource::Text(text), at(2, 1));
        let mut fb = FrameBuffer::new(32, 32);
        fb.clear(Color::RED);
        render_pictures_scaled(
            &mut fb,
            &fonts,
            &pictures,
            &HashMap::new(),
            &HashMap::new(),
            (0, 0),
            2,
        );
        let at = |x: u32, y: u32| fb.get_pixel(x, y).unwrap();
        let mut faces = 0;
        let mut shadows = 0;
        for y in 0..32 {
            for x in 0..32 {
                let color = at(x, y);
                assert!(
                    [PICTURE_TEXT, Color::BLACK, Color::RED].contains(&color),
                    "no partial coverage at ({x}, {y}): {color:?}"
                );
                if color == PICTURE_TEXT {
                    assert_eq!(color, at(x - x % 2, y - y % 2), "2 x 2 block at ({x}, {y})");
                }
                faces += u32::from(color == PICTURE_TEXT);
                shadows += u32::from(color == Color::BLACK);
            }
        }
        assert!(faces > 0 && shadows > 0, "{faces} face, {shadows} shadow");
        // 'I' lights columns 1..=4 of the logical cell's top row: its face
        // spans x 6..14 and y 2..4 at scale 2, and the shadow one pixel to
        // the right and below it, under the face.
        assert_eq!(at(6, 2), PICTURE_TEXT);
        assert_eq!(at(13, 3), PICTURE_TEXT, "the face over its shadow");
        assert_eq!(at(14, 3), Color::BLACK);
        assert_eq!(at(14, 2), Color::RED, "the shadow starts one pixel down");
        assert_eq!(at(7, 4), Color::BLACK);
        assert_eq!(at(6, 4), Color::RED, "and one pixel right");
        assert_eq!(at(15, 3), Color::RED, "not two pixels right");
    }

    #[test]
    fn picture_text_is_drawn_on_the_logical_layer_only_in_retro_mode() {
        // `Game.dat` settings byte 14: smooth games (Sample, v3) lay text pictures out at
        // the presentation size and smooth them; the retro game rasterises them one bit per
        // pixel at the logical size and doubles them; the 1-bit mode keeps the layout and
        // loses the smoothing.
        let render = |mode: FontMode, raw: &str| {
            let mut fonts = FontEngine::new().with_base_size(8);
            fonts
                .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
                .unwrap();
            fonts.set_font_mode(mode);
            let mut pictures = Pictures::new();
            show(
                &mut pictures,
                1,
                PictureSource::Text(expand(raw, |_, _| None)),
                at(2, 1),
            );
            let mut fb = FrameBuffer::new(48, 48);
            fb.clear(Color::RED);
            render_pictures_scaled(
                &mut fb,
                &fonts,
                &pictures,
                &HashMap::new(),
                &HashMap::new(),
                (0, 0),
                2,
            );
            fb
        };
        let pixels = |fb: &FrameBuffer| -> Vec<Color> {
            (0..fb.height)
                .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
                .filter_map(|(x, y)| fb.get_pixel(x, y))
                .collect()
        };
        let partial = |fb: &FrameBuffer| {
            pixels(fb)
                .iter()
                .filter(|c| ![Color::RED, PICTURE_TEXT, Color::BLACK].contains(c))
                .count()
        };
        let blocks = |fb: &FrameBuffer| {
            (0..fb.height / 2).all(|by| {
                (0..fb.width / 2).all(|bx| {
                    let first = fb.get_pixel(bx * 2, by * 2);
                    first == fb.get_pixel(bx * 2 + 1, by * 2)
                        && first == fb.get_pixel(bx * 2, by * 2 + 1)
                        && first == fb.get_pixel(bx * 2 + 1, by * 2 + 1)
                })
            })
        };
        let smooth = render(FontMode::Smooth, "m");
        assert!(partial(&smooth) > 0, "smoothed edges");
        assert!(!blocks(&smooth));
        // `\A-` makes a string 1-bit in a smooth game.
        assert_eq!(partial(&render(FontMode::Smooth, "\\A-m")), 0);
        for mode in [FontMode::OneBit, FontMode::Retro] {
            assert_eq!(partial(&render(mode, "m")), 0, "{mode:?} has no smoothing");
        }
        // The logical layer's glyphs are 2 x 2 blocks; the 1-bit mode's steps are one pixel.
        let retro = render(FontMode::Retro, "m");
        let one_bit = render(FontMode::OneBit, "m");
        assert!(blocks(&retro));
        assert!(!blocks(&one_bit));
    }

    #[test]
    fn scaled_text_pictures_anchor_by_their_scaled_size() {
        // Right-anchored at 8: the 8-pixel cell ends at 8 on a 1x surface,
        // the 16-pixel one at 16 on a 2x surface.
        let mut pictures = Pictures::new();
        let text = expand("I", |_, _| None);
        let change = PictureChange {
            anchor: Some(Anchor::TopRight),
            ..at(8, 0)
        };
        show(&mut pictures, 1, PictureSource::Text(text), change);
        let fb = render_scaled(&pictures, &HashMap::new(), &HashMap::new(), (32, 16), 2);
        let lit = |x0: u32, x1: u32| {
            (x0..x1).any(|x| (0..16).any(|y| fb.get_pixel(x, y) == Some(PICTURE_TEXT)))
        };
        assert!(lit(0, 16));
        assert!(!lit(16, 32));
    }

    #[test]
    fn centered_picture_text_anchors_on_the_enlarged_box() {
        // A line 9 pixels tall is 18 on a 2x surface: centered at logical
        // y 10 its top is 20 - 9 = 11, half a logical pixel above
        // where halving the odd height first (2 * (10 - 4) = 12) puts it.
        let mut fonts = FontEngine::new().with_base_size(9);
        fonts
            .load_font_bytes(0, &crate::test_support::synthetic_font("Test Sans"))
            .unwrap();
        let top = |anchor, y| {
            let mut pictures = Pictures::new();
            let text = expand("i", |_, _| None);
            let change = PictureChange {
                anchor: Some(anchor),
                ..at(4, y)
            };
            show(&mut pictures, 1, PictureSource::Text(text), change);
            let mut fb = FrameBuffer::new(32, 48);
            fb.clear(Color::RED);
            render_pictures_scaled(
                &mut fb,
                &fonts,
                &pictures,
                &HashMap::new(),
                &HashMap::new(),
                (0, 0),
                2,
            );
            (0..48)
                .find(|&row| (0..32).any(|x| fb.get_pixel(x, row) != Some(Color::RED)))
                .unwrap()
        };
        assert_eq!(top(Anchor::Center, 10), top(Anchor::TopLeft, 0) + 11);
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
        render_pictures(
            &mut fb,
            &bitmap(),
            &pictures,
            &images,
            &HashMap::new(),
            (8, 8),
        );
        assert_eq!(fb.get_pixel(2, 2), Some(Color::RED));
        assert_eq!(fb.get_pixel(1, 1), Some(Color::BLACK));
    }

    #[test]
    fn a_box_misses_the_frame_only_when_it_shares_no_pixel() {
        let fb = FrameBuffer::new(10, 8);
        let misses = |at, size| misses_frame(&fb, at, size);
        // Inside, and touching the frame by one pixel on each side.
        assert!(!misses((0, 0), (10, 8)));
        assert!(!misses((9, 7), (5, 5)));
        assert!(!misses((-4, -4), (5, 5)));
        assert!(!misses((-100, 3), (101, 1)));
        // Beside it: the box's edge is exclusive, the frame's too.
        assert!(misses((10, 0), (3, 3)));
        assert!(misses((0, 8), (3, 3)));
        assert!(misses((-5, 0), (5, 3)));
        assert!(misses((0, -5), (3, 5)));
        // Nothing to draw.
        assert!(misses((2, 2), (0, 4)));
        assert!(misses((2, 2), (4, 0)));
        // Far away, and past what an `i32` edge can hold.
        assert!(misses((i32::MAX, i32::MAX), (u32::MAX, u32::MAX)));
        assert!(misses((i32::MIN, 0), (u32::MAX / 2, 3)));
        assert!(!misses((i32::MIN, 0), (u32::MAX, 3)));
    }

    #[test]
    fn pictures_clipped_by_the_frame_draw_what_a_larger_canvas_shows() {
        // A frame drawn on directly against the middle of a larger canvas
        // the same pictures were placed on: skipping what lies outside must
        // not lose a pixel of what reaches in.
        let skin = Texture::from_rgba(
            3,
            3,
            (0..9u8)
                .map(|i| Color::rgb(30 * i + 10, 255 - 20 * i, 90))
                .collect(),
        )
        .unwrap();
        let images = textures(&[("face.png", numbered()), ("skin.png", skin)]);
        let (frame, pad) = ((12u32, 9u32), 30i32);
        let anchors = [Anchor::TopLeft, Anchor::Center, Anchor::BottomRight];
        for scale in [1u32, 2] {
            for (zoom, opacity) in [(100, 255), (350, 128)] {
                for anchor in anchors {
                    for window in [false, true] {
                        for x in (-14..28).step_by(3) {
                            for y in (-12..24).step_by(5) {
                                let change = |x: i32, y: i32| PictureChange {
                                    anchor: Some(anchor),
                                    zoom_width: Some(zoom),
                                    zoom_height: Some(zoom),
                                    opacity: Some(opacity),
                                    ..at(x, y)
                                };
                                let source = if window {
                                    PictureSource::Window {
                                        file: "skin.png".to_owned(),
                                        width: 7,
                                        height: 5,
                                    }
                                } else {
                                    file("face.png")
                                };
                                let render = |size: (u32, u32), shift: i32| {
                                    let mut pictures = Pictures::new();
                                    show(
                                        &mut pictures,
                                        1,
                                        source.clone(),
                                        change(x + shift, y + shift),
                                    );
                                    render_scaled(&pictures, &images, &HashMap::new(), size, scale)
                                };
                                let small = render((frame.0 * scale, frame.1 * scale), 0);
                                let big = render(
                                    (
                                        (frame.0 + 2 * pad as u32) * scale,
                                        (frame.1 + 2 * pad as u32) * scale,
                                    ),
                                    pad,
                                );
                                let offset = pad as u32 * scale;
                                for py in 0..small.height {
                                    for px in 0..small.width {
                                        assert_eq!(
                                            small.get_pixel(px, py),
                                            big.get_pixel(px + offset, py + offset),
                                            "scale {scale} zoom {zoom} {anchor:?} window {window} \
                                             at ({x}, {y}) pixel ({px}, {py})"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
