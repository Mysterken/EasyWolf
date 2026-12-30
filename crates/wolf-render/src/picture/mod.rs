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
//! Every picture is placed by its anchor, moved by its effect offset (shift and shake, command
//! 290), and drawn with its opacity, its effect tint added to each channel, and its blend mode
//! (add, subtract and multiply weighted by the pixel's alpha; Game.exe's exact formulas are not
//! confirmed). File and text pictures turn by their angle about the center of their anchored box
//! (`draw_rotated`); free-transform file pictures stretch their cell to their four corners
//! (`draw_quad`). Not drawn yet: the picture's own color (except on shapes), and text zoom. A file
//! whose image is not loaded is skipped. A file picture with image filters (command 290,
//! [`FilteredTextureCache`]) is drawn from its filtered image.

use std::cell::RefCell;
use std::collections::HashMap;

use wolf_core::compat::PictureBox;
use wolf_core::picture::{
    Anchor, BlendMode, Corners, FULL_PERCENT, Picture, PictureLook, PictureSource, Pictures,
};
use wolf_core::system_info::FontMode;
use wolf_core::text_codes::{ExpandedText, InlineImage};

use crate::attached::AttachedPictures;
use crate::color::Color;
use crate::font_engine::{FontEngine, GlyphPaint};
use crate::framebuffer::FrameBuffer;
use crate::scratch;
use crate::screen_mask::ScreenMask;
use crate::text_layout::{TextLayout, TextView, layout_with_images, layout_with_images_scaled};
use crate::texture::{Rect, Texture};

mod blit;
mod cache;
mod filter;
mod gpu_bake;
mod gpu_quads;
mod paint;
mod shape;
#[cfg(test)]
mod tests;
mod text;
mod text_cache;
mod window;

use blit::*;
pub use cache::{BUILD_AFTER_REQUESTS, BilinearCache, DEFAULT_BUDGET, DEFAULT_MAX_ENTRY};
use filter::filtered_image;
pub use filter::{FILTERED_BUDGET, FILTERED_MAX_ENTRIES, FilteredTextureCache, apply_filters};
pub use gpu_bake::{CroppedLayer, PictureBakes};
pub(crate) use paint::blend_non_normal;
use shape::*;
pub use shape::{SQUARE, Shape, TriangleDirection, shape};
use text::*;
pub use text::{InlineImages, image_size, text_size, text_size_scaled};
pub use text_cache::TextPictureCache;
use text_cache::{TextEntry, TextMode};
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
    /// "Picture Behavior Ver 2" (the settings byte 35 set): the seven layers
    /// of [`PictureSlot`], by ID. Inside a layer, ascending Z-order and ID.
    #[default]
    AfterScene,
    /// Game.exe's order with settings byte 35 clear ("Picture Behavior Ver 1"): by ID, negative
    /// pictures inside the scene, positive ones around the windows.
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
            // Game.exe's legacy picture slots: the bucket bounds are 99999 and -99999.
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

/// Draws every picture of `pictures` onto `dest` by ascending `(z_order, id)`, as Game.exe sorts
/// them: a higher Z-order draws above, and among equal Z-orders the higher ID. Images come from
/// `textures`, keyed by file name, and the icons and images of texts from `images`; `scroll` is the
/// camera's top-left, for pictures linked to the map scroll.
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
        bilinear: false,
        bilinear_cache: None,
        filtered: None,
        text_cache: None,
        mask: None,
        attached: None,
        pattern_last_cell: true,
        picture_box: PictureBox::default(),
        pma_textures: false,
        centre_sampling: false,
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
    /// Whether stretched file pictures are filtered bilinearly (the game's picture draw mode,
    /// `DX_DRAWMODE_BILINEAR`) instead of nearest pixel. A picture shown while system variable
    /// 123 was 1 ([`Picture::nearest_scaling`]) stays nearest pixel whatever this says.
    pub bilinear: bool,
    /// The stretched cells of bilinear pictures that keep their size, drawn from instead of
    /// mixed again each frame; the owner of `textures` invalidates a file's entries when its
    /// texture changes. `None` mixes every stretch directly (the pixels are the same).
    pub bilinear_cache: Option<&'a RefCell<BilinearCache>>,
    /// The images of the filtered file pictures ([`Picture::filters`]), prepared by the owner of
    /// `textures` before the frame ([`FilteredTextureCache::prepare`]). A CPU draw computes an
    /// image the cache lacks for that draw (the pixels are the same); the GPU quads need it
    /// cached, and leave a picture whose image is not to the caller.
    pub filtered: Option<&'a FilteredTextureCache>,
    /// The text pictures laid out and drawn in earlier frames ([`TextPictureCache`]), drawn
    /// from while their text, fonts and images stay the same. `None` lays out and draws every
    /// text picture anew (the pixels are the same).
    pub text_cache: Option<&'a RefCell<TextPictureCache>>,
    /// The screen mask while it is active (command 290 target 3): the pictures whose
    /// [`Picture::mask_enabled`] is set are clipped by it. `None` clips nothing.
    pub mask: Option<&'a ScreenMask>,
    /// The pictures attached to characters this frame (command 290 type 52): those drawn in the
    /// character pass are left out of their slot, and those of the picture layer are drawn in
    /// their slot at their character. `None` draws every picture as it is.
    pub attached: Option<&'a AttachedPictures>,
    /// Whether a file picture's cell pattern below 0 or past the last cell shows the last cell
    /// ([`wolf_core::compat::CompatProfile::picture_pattern_last_cell`]); otherwise a negative
    /// one draws nothing. Pattern 0 draws nothing either way.
    pub pattern_last_cell: bool,
    /// How the box edges of stretched file pictures are computed (the game's build,
    /// [`wolf_core::compat::CompatProfile::picture_box`]).
    pub picture_box: PictureBox,
    /// Whether file and window pictures are held premultiplied by their alpha, which a
    /// `Multiply` picture and the over-bright part of every picture then apply a second time
    /// ([`wolf_core::compat::CompatProfile::pma_picture_textures`]).
    pub pma_textures: bool,
    /// Whether a nearest-pixel stretch reads the texel under each destination pixel's centre
    /// ([`wolf_core::compat::CompatProfile::nearest_pixel_centre`]) instead of at its corner.
    pub centre_sampling: bool,
}

impl std::fmt::Debug for PictureLayer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PictureLayer")
            .field("pictures", &self.pictures.len())
            .field("scroll", &self.scroll)
            .field("origin", &self.origin)
            .field("scale", &self.scale)
            .field("order", &self.order)
            .field("attached", &self.attached.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a> PictureLayer<'a> {
    /// This layer drawn on a surface where the game's frame starts at `origin`.
    #[must_use]
    pub fn with_origin(mut self, origin: (i32, i32)) -> Self {
        self.origin = origin;
        self
    }

    /// Whether any picture's slot is `slot` (shown or not: a picture at opacity 0 still counts).
    #[must_use]
    pub fn has_pictures(&self, slot: PictureSlot) -> bool {
        self.order
            .id_range(slot)
            .is_some_and(|bounds| self.pictures.range(bounds).next().is_some())
    }

    /// Draws the pictures whose slot is `slot` onto `dest`, by ascending
    /// `(z_order, id)` as [`render_pictures_scaled`] does (the order inside
    /// a Game.exe bucket is its source vector's).
    pub fn draw(&self, dest: &mut FrameBuffer, slot: PictureSlot) {
        if self.mask.is_none() {
            self.for_each_in_order(slot, |id, picture| self.draw_one(dest, id, picture));
            return;
        }
        // Masked pictures are clipped by the mask ([`ScreenMask::clip_runs`]).
        let mut ordered = Vec::new();
        self.for_each_in_order(slot, |id, picture| ordered.push((id, picture)));
        ScreenMask::clip_runs(
            self.mask,
            dest,
            ordered,
            |(_, picture)| picture.mask_enabled,
            |dest, (id, picture)| self.draw_one(dest, id, picture),
        );
    }

    /// Hands `each` the pictures of `slot` in drawing order: by ascending `(z_order, id)`. A
    /// picture attached to a character ([`Self::attached`]) is left out when the character pass
    /// draws it, and handed placed at its character when the picture layer does.
    fn for_each_in_order(&self, slot: PictureSlot, mut each: impl FnMut(i32, &'a Picture)) {
        match self.attached.filter(|attached| !attached.is_empty()) {
            Some(attached) => self.for_each_listed(slot, |id, picture| {
                if !attached.excludes(id) {
                    each(id, attached.placed(id).unwrap_or(picture));
                }
            }),
            None => self.for_each_listed(slot, each),
        }
    }

    /// [`Self::for_each_in_order`] for the pictures as they are.
    fn for_each_listed(&self, slot: PictureSlot, mut each: impl FnMut(i32, &'a Picture)) {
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
            for (id, picture) in self.pictures.range(bounds) {
                each(id, picture);
            }
            return;
        }
        // The pairs are distinct (the IDs are), so the unstable sort orders them as a stable one.
        scratch::with_vec(&scratch::PICTURE_ORDER, |ordered| {
            ordered.extend(
                self.pictures
                    .range(bounds)
                    .map(|(id, picture)| (picture.z_order, id)),
            );
            ordered.sort_unstable();
            for &(_, id) in ordered.iter() {
                if let Some(picture) = self.pictures.get(id) {
                    each(id, picture);
                }
            }
        });
    }

    /// Draws `placed` (pictures placed at a character, [`AttachedPictures`]) in their order,
    /// clipped by the mask as [`Self::draw`] clips.
    pub fn draw_placed(&self, dest: &mut FrameBuffer, placed: &[(i32, Picture)]) {
        ScreenMask::clip_runs(
            self.mask,
            dest,
            placed.iter(),
            |(_, picture)| picture.mask_enabled,
            |dest, (id, picture)| self.draw_one(dest, *id, picture),
        );
    }

    fn draw_one(&self, dest: &mut FrameBuffer, id: i32, picture: &Picture) {
        self.draw_part(dest, id, picture, PicturePart::All);
    }

    /// The draws of `picture` that `part` names.
    fn draw_part(&self, dest: &mut FrameBuffer, id: i32, picture: &Picture, part: PicturePart) {
        draw_picture_filtered(
            dest,
            (self.fonts, self.images, self.textures),
            picture,
            (self.scroll, self.origin, self.scale),
            Caches {
                bilinear: self.bilinear && !picture.nearest_scaling,
                bilinear_cache: self.bilinear_cache,
                filtered: self.filtered,
                text: self.text_cache.map(|cache| (cache, id)),
                part,
                pattern_last_cell: self.pattern_last_cell,
                picture_box: self.picture_box,
                pma_textures: self.pma_textures,
                centre_sampling: self.centre_sampling,
            },
        );
    }
}

/// How far a picture's draw can reach, on a surface without edges.
enum Reach {
    /// No further than the pixels it draws tell: a shape is one connected figure, so a part an
    /// edge cuts off leaves pixels on that edge.
    Pixels,
    /// Inside this box, which may be far wider than what shows: a blank between two letters, or
    /// in a skin, can leave the pixels inside an edge the box crosses.
    Within {
        left: i64,
        top: i64,
        right: i64,
        bottom: i64,
    },
}

impl PictureLayer<'_> {
    /// How far the draw of `placed`, picture `id`, can reach.
    fn reach(&self, id: i32, placed: &Placed<'_>) -> Reach {
        match &placed.picture.source {
            // A file picture is a quad of its own, never baked.
            PictureSource::File(_) => Reach::Pixels,
            PictureSource::Window {
                file,
                width,
                height,
            } => {
                if shape(file).is_some() {
                    return Reach::Pixels;
                }
                let ((x, y), (w, h)) = window_box(placed, (*width, *height), self.picture_box);
                let (left, top) = (i64::from(x), i64::from(y));
                Reach::Within {
                    left,
                    top,
                    right: left + i64::from(w),
                    bottom: top + i64::from(h),
                }
            }
            PictureSource::Text(text) => self.text_reach(id, text, placed),
        }
    }

    /// [`Self::reach`] of a text: where its characters are, as it is zoomed and anchored.
    fn text_reach(&self, id: i32, text: &ExpandedText, placed: &Placed<'_>) -> Reach {
        let (picture, look, scale) = (placed.picture, placed.look, placed.scale);
        let mode = text_mode(scale, self.fonts);
        // The entry the draw just made, so nothing is laid out twice.
        let cache = self.text_cache.map(|cache| (cache, id));
        let drawn_with = (self.fonts, self.images);
        let laid_out = with_text_entry(cache, text, mode, drawn_with, |entry| {
            let size = (entry.layout.width, entry.layout.height);
            Some((size, text::ink_bounds(entry.view(None), self.fonts)?))
        });
        let Some(((width, height), (left, top, right, bottom))) = laid_out else {
            return Reach::Pixels;
        };
        // A logical text is laid out in game pixels and then grown.
        let grown = match mode {
            TextMode::Logical(scale) => i64::from(scale),
            TextMode::Surface(_) => 1,
        };
        let grow = |length: i64, percent: i32| {
            length
                .saturating_mul(i64::from(percent.max(0)))
                .saturating_mul(grown)
                / 100
        };
        if look.angle % FULL_TURN != 0 {
            // However it turns, it stays as near its pivot as its farthest corner is from the
            // middle of the layout box.
            let zoomed = (look.zoom_width, look.zoom_height);
            let pivot = |at| rotation_pivot(picture.anchor, at, (width, height), zoomed);
            let (x, y) = match mode {
                TextMode::Logical(_) => placed.grow(pivot(placed.frame_at)),
                TextMode::Surface(_) => pivot(placed.at),
            };
            let (x, y) = (i64::from(x), i64::from(y));
            let far = |from: i64, to: i64, size: u32, percent: i32| {
                let middle = i64::from(size / 2);
                let along = (from - middle).abs().max((to - middle).abs());
                grow(along + 1, percent).unsigned_abs()
            };
            let across = far(left, right, width, look.zoom_width);
            let down = far(top, bottom, height, look.zoom_height);
            let radius = across
                .saturating_mul(across)
                .saturating_add(down.saturating_mul(down))
                .isqrt();
            let radius = i64::try_from(radius).map_or(i64::MAX, |radius| radius + 2);
            return Reach::Within {
                left: x.saturating_sub(radius),
                top: y.saturating_sub(radius),
                right: x.saturating_add(radius),
                bottom: y.saturating_add(radius),
            };
        }
        let pixels = |length: i64| u32::try_from(length.max(0)).unwrap_or(u32::MAX);
        let box_size = (
            pixels(grow(width.into(), look.zoom_width)),
            pixels(grow(height.into(), look.zoom_height)),
        );
        let (x, y) = anchored_top_left(picture.anchor, placed.at, box_size, scale);
        let (x, y) = (i64::from(x), i64::from(y));
        Reach::Within {
            left: x.saturating_add(grow(left, look.zoom_width)),
            top: y.saturating_add(grow(top, look.zoom_height)),
            right: x.saturating_add(grow(right, look.zoom_width)),
            bottom: y.saturating_add(grow(bottom, look.zoom_height)),
        }
    }
}

/// How a text is laid out for a surface `scale` times the frame.
fn text_mode(scale: u32, fonts: &FontEngine) -> TextMode {
    if scale > 1 && fonts.font_mode() == FontMode::Retro {
        TextMode::Logical(scale)
    } else {
        TextMode::Surface(scale)
    }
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
    draw_picture_filtered(
        dest,
        (fonts, images, textures),
        picture,
        (scroll, origin, scale),
        Caches {
            pattern_last_cell: true,
            ..Caches::default()
        },
    );
}

/// Which draws of a picture are made: all of them, or, for a text or window picture baked for the
/// GPU in separate layers ([`PictureBakes`], a blend other than normal or a brightness above
/// 255), the draws at a brightness of at most 255 or those at only the brightness above it, each
/// composited normally.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PicturePart {
    /// Every draw, with the picture's blend.
    #[default]
    All,
    /// Every draw, composited normally, at a brightness of at most 255.
    Blended,
    /// The draws of [`Self::Blended`] at only their brightness above 255, composited normally;
    /// none when no channel is brighter than 255.
    Excess,
    /// Every draw at full opacity and brightness, composited normally: a picture whose paint
    /// the GPU quad applies instead.
    Unpainted,
}

/// What a picture is drawn with besides itself: the filter of stretched file pictures and the
/// caches of earlier frames.
#[derive(Clone, Copy, Default)]
struct Caches<'a> {
    /// Whether this picture's stretched file cells are filtered bilinearly
    /// ([`PictureLayer::bilinear`], off for a [`Picture::nearest_scaling`] picture).
    bilinear: bool,
    /// [`PictureLayer::bilinear_cache`].
    bilinear_cache: Option<&'a RefCell<BilinearCache>>,
    /// [`PictureLayer::filtered`].
    filtered: Option<&'a FilteredTextureCache>,
    /// [`PictureLayer::text_cache`] and the picture's ID in it.
    text: Option<(&'a RefCell<TextPictureCache>, i32)>,
    /// The draws made.
    part: PicturePart,
    /// [`PictureLayer::pattern_last_cell`].
    pattern_last_cell: bool,
    /// [`PictureLayer::picture_box`].
    picture_box: PictureBox,
    /// [`PictureLayer::pma_textures`].
    pma_textures: bool,
    /// [`PictureLayer::centre_sampling`].
    centre_sampling: bool,
}

/// [`draw_picture_scaled`] with `bilinear` choosing the filter of stretched file pictures:
/// bilinear (alpha-weighted, clamped to the picture's cell) or the default nearest pixel. Rotated,
/// free-transform, window and text pictures keep the nearest-pixel path.
fn draw_picture_filtered(
    dest: &mut FrameBuffer,
    (fonts, images, textures): (&FontEngine, &InlineImages, &HashMap<String, Texture>),
    picture: &Picture,
    (scroll, origin, scale): ((i32, i32), (i32, i32), u32),
    caches: Caches<'_>,
) {
    let scale = scale.max(1);
    let look = picture.effect_look();
    let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
    if opacity == 0 {
        return;
    }
    let mut placed = Placed::new(picture, &look, opacity, (scroll, origin, scale));
    if caches.part != PicturePart::All {
        placed.paint.blend = BlendMode::Normal;
    }
    if caches.part == PicturePart::Unpainted {
        placed.paint = Paint {
            opacity: u8::MAX,
            color: [FULL_PERCENT; 3],
            tint: [0; 3],
            blend: BlendMode::Normal,
            pma: Pma::Off,
            centre: false,
        };
    }
    if caches.pma_textures && !matches!(picture.source, PictureSource::Text(_)) {
        placed.paint.pma = Pma::On;
    }
    placed.paint.centre = caches.centre_sampling;
    let multiplied = placed.paint.pma == Pma::On && picture.blend == BlendMode::Multiply;
    match (caches.part, placed.paint.split_passes()) {
        (PicturePart::Blended, Some((capped, _))) => placed.paint = capped,
        (PicturePart::Excess, Some((_, excess))) => placed.paint = excess,
        (PicturePart::Excess, None) => return,
        _ => {}
    }
    // A layer drawn apart takes the premultiplication of the pass it stands for.
    if placed.paint.pma == Pma::On
        && match caches.part {
            PicturePart::Excess => true,
            PicturePart::Blended => multiplied,
            _ => false,
        }
    {
        placed.paint.pma = Pma::FirstPass;
    }
    match &picture.source {
        PictureSource::File(file) => {
            if let Some(texture) = textures.get(file) {
                draw_file_image(dest, &placed, (file, texture), caches);
            }
        }
        PictureSource::Window {
            file,
            width,
            height,
        } => {
            let size = (*width, *height);
            draw_window_picture(dest, &placed, file, size, (textures, caches.picture_box));
        }
        PictureSource::Text(text) => {
            draw_text_picture(dest, &placed, text, (fonts, images), caches)
        }
    }
}

/// A picture placed for one draw: its look and paint, the scroll and the frame's origin it is
/// placed with, the surface scale, and its anchor point on the frame (`frame_at`) and on the
/// surface (`at`).
struct Placed<'p> {
    picture: &'p Picture,
    look: &'p PictureLook,
    paint: Paint,
    scroll: (i32, i32),
    origin: (i32, i32),
    scale: u32,
    frame_at: (i32, i32),
    at: (i32, i32),
}

impl<'p> Placed<'p> {
    /// `picture` with its `look` (and its `opacity`, clamped from it), placed with `scroll` on a
    /// surface `scale` times the frame whose top-left is at `origin`.
    fn new(
        picture: &'p Picture,
        look: &'p PictureLook,
        opacity: u8,
        (scroll, origin, scale): ((i32, i32), (i32, i32), u32),
    ) -> Self {
        let mut placed = Placed {
            picture,
            look,
            paint: Paint {
                opacity,
                color: look.color,
                tint: picture.effects.tint(),
                blend: picture.blend,
                pma: Pma::Off,
                centre: false,
            },
            scroll,
            origin,
            scale,
            frame_at: (0, 0),
            at: (0, 0),
        };
        placed.frame_at = placed.to_frame((look.x, look.y));
        // Where the picture is on the surface drawn on.
        placed.at = placed.grow(placed.frame_at);
        placed
    }

    /// A frame point on the surface drawn on.
    fn grow(&self, (px, py): (i32, i32)) -> (i32, i32) {
        let factor = to_i32(self.scale);
        (px.saturating_mul(factor), py.saturating_mul(factor))
    }

    /// From picture coordinates to the frame: the screen placement the mouse hover test shares
    /// ([`Picture::to_screen`]), then where the game's frame starts on the surface drawn on.
    fn to_frame(&self, point: (i32, i32)) -> (i32, i32) {
        let (px, py) = self.picture.to_screen(point, self.scroll);
        (
            px.saturating_add(self.origin.0),
            py.saturating_add(self.origin.1),
        )
    }

    /// `size` zoomed by `percent` on the surface. A negative percentage mirrors the picture on
    /// that axis and sizes it by its magnitude.
    fn zoom(&self, size: u32, percent: i32) -> u32 {
        let scaled = i64::from(size) * i64::from(percent.unsigned_abs()) / 100;
        u32::try_from(scaled)
            .unwrap_or(0)
            .saturating_mul(self.scale)
    }
}

/// Draws a file picture from its image `source`, or from that image under the picture's filters.
fn draw_file_image(
    dest: &mut FrameBuffer,
    placed: &Placed<'_>,
    (file, source): (&str, &Texture),
    caches: Caches<'_>,
) {
    let filters = &placed.picture.filters;
    if filters.is_empty() {
        draw_file_picture(dest, placed, (file, source), caches);
        return;
    }
    let image = filtered_image(caches.filtered, file, source, filters);
    // The stretches are cached by file name, which the unfiltered image goes by.
    let caches = Caches {
        bilinear_cache: None,
        ..caches
    };
    draw_file_picture(dest, placed, (file, &image), caches);
}

/// Draws a file picture: its free transform, its rotation, or its (possibly mirrored)
/// stretch, bilinear when asked.
fn draw_file_picture(
    dest: &mut FrameBuffer,
    placed: &Placed<'_>,
    (file, texture): (&str, &Texture),
    caches: Caches<'_>,
) {
    let paint = placed.paint;
    let frame = (dest.width, dest.height);
    let rules = (
        caches.bilinear,
        caches.pattern_last_cell,
        caches.picture_box,
    );
    match file_picture_shape(placed, texture, frame, rules) {
        None => {}
        Some(FileShape::Quad { cell, corners }) => draw_quad(dest, texture, cell, corners, paint),
        Some(FileShape::Rotated { cell, turn }) => draw_rotated(dest, texture, cell, turn, paint),
        Some(FileShape::Stretched {
            cell,
            at,
            size,
            flip,
            bilinear: true,
        }) => {
            // Sample the cell at the box's visible pixels, then composite them through the same
            // paint (opacity, tint, blend), so the filter never changes how it is composited.
            // A stretch that stays the same from frame to frame is mixed once and drawn 1:1.
            if let Some(cache) = caches.bilinear_cache
                && let Ok(mut cache) = cache.try_borrow_mut()
                && let Some(stretched) = cache.get(file, texture, cell, size, flip)
            {
                let whole = Rect::new(0, 0, size.0, size.1);
                draw_scaled_flipped(dest, stretched, whole, at, size, paint, (false, false));
                return;
            }
            draw_scaled_bilinear(dest, texture, cell, at, size, paint, flip);
        }
        Some(FileShape::Stretched {
            cell,
            at,
            size,
            flip,
            bilinear: false,
        }) => draw_scaled_flipped(dest, texture, cell, at, size, paint, flip),
    }
}

/// How a file picture lands on a `frame`-sized surface ([`file_picture_shape`]): the decision
/// the CPU rasterizer and the GPU batcher share.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FileShape {
    /// Free transform: `cell` mapped onto `corners` (`DrawModiGraphF`, [`draw_quad`]).
    Quad { cell: Rect, corners: Corners },
    /// Rotation: `cell` turned by `turn` (`DrawRotaGraph3`, [`draw_rotated`]).
    Rotated { cell: Rect, turn: Rotation },
    /// Stretch: `cell` over the `size` box at `at`, mirrored on the axes `flip` names, bilinear
    /// when `bilinear` ([`draw_scaled_flipped`], [`draw_scaled_bilinear`]).
    Stretched {
        cell: Rect,
        at: (i32, i32),
        size: (u32, u32),
        flip: (bool, bool),
        bilinear: bool,
    },
}

/// The [`FileShape`] of a placed file picture of `texture`, `None` when it misses the `frame`
/// (a stretched box off the surface or empty). `bilinear` is [`PictureLayer::bilinear`]: only a
/// stretch that changes the cell's size is filtered. `picture_box` is
/// [`PictureLayer::picture_box`].
fn file_picture_shape(
    placed: &Placed<'_>,
    texture: &Texture,
    frame: (u32, u32),
    (bilinear, pattern_last_cell, picture_box): (bool, bool, PictureBox),
) -> Option<FileShape> {
    let (picture, look, scale) = (placed.picture, placed.look, placed.scale);
    let cell = pattern_cell(
        texture,
        picture.divisions,
        picture.shown_pattern(),
        pattern_last_cell,
    )?;
    if let Some(corners) = look.free_transform {
        let corners = corners.map(|c| placed.grow(placed.to_frame(c)));
        return Some(FileShape::Quad { cell, corners });
    }
    if look.angle % FULL_TURN != 0 {
        let zoom = (look.zoom_width, look.zoom_height);
        let percent = |percent: i32| f64::from(percent.unsigned_abs()) * 0.01 * f64::from(scale);
        let turn = Rotation {
            pivot: placed.grow(rotation_pivot(
                picture.anchor,
                placed.frame_at,
                (cell.width, cell.height),
                zoom,
            )),
            scale: (percent(zoom.0), percent(zoom.1)),
            flip: (zoom.0 < 0, zoom.1 < 0),
            angle: look.angle,
        };
        return Some(FileShape::Rotated { cell, turn });
    }
    // A negative zoom mirrors the picture about its anchor point: the box stands on the
    // other side of the point, as Game.exe's signed size does.
    let flip = (look.zoom_width < 0, look.zoom_height < 0);
    let cell_size = (cell.width, cell.height);
    let zoomed = picture.zoomed_box(cell_size, picture_box, placed.scroll, scale);
    let (at, (w, h)) = if let Some([left, top, right, bottom]) = zoomed {
        let (x, y) = placed.grow(placed.origin);
        let at = (
            left.min(right).saturating_add(x),
            top.min(bottom).saturating_add(y),
        );
        (at, (right.abs_diff(left), bottom.abs_diff(top)))
    } else if let Some((fx, fy)) = picture
        .anchor
        .fractions()
        .filter(|_| picture_box != PictureBox::IntegerOffsets)
    {
        let (frame_at, origin) = (placed.frame_at, placed.origin);
        let width = (cell.width, look.zoom_width);
        let (x, w) = edge_span((frame_at.0, origin.0, scale), width, fx, picture_box)?;
        let height = (cell.height, look.zoom_height);
        let (y, h) = edge_span((frame_at.1, origin.1, scale), height, fy, picture_box)?;
        ((x, y), (w, h))
    } else {
        let (w, h) = (
            placed.zoom(cell.width, look.zoom_width),
            placed.zoom(cell.height, look.zoom_height),
        );
        let (dx, dy) = picture
            .anchor
            .mirrored_top_left_offset(to_i32(w), to_i32(h), flip);
        ((placed.at.0 + dx, placed.at.1 + dy), (w, h))
    };
    if misses_frame(frame, at, (w, h)) {
        return None;
    }
    Some(FileShape::Stretched {
        cell,
        at,
        size: (w, h),
        flip,
        bilinear: bilinear && (w, h) != (cell.width, cell.height),
    })
}

/// One axis of a box worked out edge by edge ([`box_edges`]), of `size` pixels zoomed by
/// `percent`: where it starts on a surface `scale` times the frame whose origin on that axis is
/// `origin`, and how long it is. `position` counts from the frame's top-left, `origin` included.
/// `None` when it is under a pixel.
fn edge_span(
    (position, origin, scale): (i32, i32, u32),
    (size, percent): (u32, i32),
    fraction: f64,
    picture_box: PictureBox,
) -> Option<(i32, u32)> {
    let position = position.saturating_sub(origin);
    let (low, high) = box_edges((position, size, percent), fraction, scale, picture_box)?;
    let at = low.saturating_add(origin.saturating_mul(to_i32(scale)));
    Some((at, high.abs_diff(low)))
}

/// The low and high edges, on a surface `scale` times the frame, of one axis of a box of `size`
/// pixels zoomed by `percent` with the point `fraction` of the way along it at `position`,
/// rounded as `picture_box` says. `None` when the box is under a pixel.
fn box_edges(
    (position, size, percent): (i32, u32, i32),
    fraction: f64,
    scale: u32,
    picture_box: PictureBox,
) -> Option<(i32, i32)> {
    let length = f64::from(size) * f64::from(percent) / 100.0;
    if length.abs() < 1.0 {
        return None;
    }
    let start = f64::from(position) - fraction * length;
    // The casts truncate toward zero, and saturate.
    #[allow(clippy::cast_possible_truncation)]
    let (first, second) = if picture_box == PictureBox::FrameTruncate {
        let near = start as i32;
        let far = (f64::from(near) + length) as i32;
        let scale = to_i32(scale);
        (near.saturating_mul(scale), far.saturating_mul(scale))
    } else {
        let edge = |value: f64| {
            let value = value * f64::from(scale);
            if picture_box == PictureBox::FloatFloor {
                value.floor() as i32
            } else {
                value as i32
            }
        };
        (edge(start), edge(start + length))
    };
    (first != second).then(|| (first.min(second), first.max(second)))
}

/// Draws a window picture of `width` × `height` from `file`: a built-in shape, or a window
/// skin texture.
fn draw_window_picture(
    dest: &mut FrameBuffer,
    placed: &Placed<'_>,
    file: &str,
    size: (i32, i32),
    (textures, picture_box): (&HashMap<String, Texture>, PictureBox),
) {
    let (paint, scale) = (placed.paint, placed.scale);
    let ((left, top), size) = window_box(placed, size, picture_box);
    if let Some(shape) = shape(file) {
        draw_shape(dest, shape, (left, top), size, (paint, scale));
    } else if let Some(texture) = textures.get(file)
        && !misses_frame((dest.width, dest.height), (left, top), size)
    {
        draw_window(dest, texture, (left, top), size, (paint, scale));
    }
}

/// Where a window picture of `width` × `height` lies on the surface: the top-left of its box and
/// its size, zoomed by the picture's look and anchored at its placement. `picture_box` is
/// [`PictureLayer::picture_box`]: each side stands where a file picture's would. A side under a
/// pixel is empty on its own, since a `<LINE>` shape of no height or width is still drawn.
fn window_box(
    placed: &Placed<'_>,
    (width, height): (i32, i32),
    picture_box: PictureBox,
) -> ((i32, i32), (u32, u32)) {
    let look = placed.look;
    let width = u32::try_from(width).unwrap_or(0);
    let height = u32::try_from(height).unwrap_or(0);
    let fractions = placed
        .picture
        .anchor
        .fractions()
        .filter(|_| picture_box != PictureBox::IntegerOffsets);
    if let Some((fx, fy)) = fractions {
        let (frame_at, origin, scale) = (placed.frame_at, placed.origin, placed.scale);
        let across = (width, look.zoom_width);
        let (x, w) = edge_span((frame_at.0, origin.0, scale), across, fx, picture_box)
            .unwrap_or((placed.at.0, 0));
        let down = (height, look.zoom_height);
        let (y, h) = edge_span((frame_at.1, origin.1, scale), down, fy, picture_box)
            .unwrap_or((placed.at.1, 0));
        return ((x, y), (w, h));
    }
    let size = (
        placed.zoom(width, look.zoom_width),
        placed.zoom(height, look.zoom_height),
    );
    let (dx, dy) = placed
        .picture
        .anchor
        .top_left_offset(to_i32(size.0), to_i32(size.1));
    ((placed.at.0 + dx, placed.at.1 + dy), size)
}

/// Draws a text picture: laid out at the logical size and grown (retro fonts on a scaled
/// surface), or laid out at the surface's size.
fn draw_text_picture(
    dest: &mut FrameBuffer,
    placed: &Placed<'_>,
    text: &ExpandedText,
    (fonts, images): (&FontEngine, &InlineImages),
    caches: Caches<'_>,
) {
    let mode = text_mode(placed.scale, fonts);
    with_text_entry(caches.text, text, mode, (fonts, images), |entry| {
        let (picture, look) = (placed.picture, placed.look);
        if let TextMode::Logical(scale) = mode {
            draw_logical_text(
                dest,
                (fonts, images, entry),
                (picture, look),
                placed.frame_at,
                (placed.paint, scale),
            );
        } else {
            draw_surface_text(
                dest,
                (fonts, images, entry),
                (picture, look),
                placed.at,
                (placed.paint, caches.part, placed.scale),
            );
        }
    });
}

/// Calls `with` on the laid-out `text`: the entry kept for the picture in `cache`, or one built
/// for this call alone when there is no cache (or it is in use). The pixels are the same either
/// way.
fn with_text_entry<R>(
    cache: Option<(&RefCell<TextPictureCache>, i32)>,
    text: &ExpandedText,
    mode: TextMode,
    (fonts, images): (&FontEngine, &InlineImages),
    with: impl FnOnce(&mut TextEntry) -> R,
) -> R {
    match cache.and_then(|(cache, id)| Some((cache.try_borrow_mut().ok()?, id))) {
        Some((mut cache, id)) => with(cache.entry(id, text, mode, fonts, images)),
        None => with(&mut TextEntry::build(text, mode, fonts, images)),
    }
}

/// The top-left corner of a `(w, h)` text box with `anchor`'s point at `(at_x, at_y)` of a
/// surface `scale` times the game's. On a 1x surface the anchor's share of each side comes off
/// the position before the result is truncated toward zero, so an odd side does not round its
/// half first. A scaled surface takes that share in whole surface pixels instead, `w` and `h`
/// not being the game's sizes there.
fn anchored_top_left(
    anchor: Anchor,
    (at_x, at_y): (i32, i32),
    (w, h): (u32, u32),
    scale: u32,
) -> (i32, i32) {
    if scale > 1 {
        let (dx, dy) = anchor.top_left_offset(to_i32(w), to_i32(h));
        return (at_x.saturating_add(dx), at_y.saturating_add(dy));
    }
    let (fx, fy) = match anchor {
        Anchor::TopCenter => (0.5, 0.0),
        Anchor::BottomCenter => (0.5, 1.0),
        other => other.fractions().unwrap_or_default(),
    };
    // The cast truncates toward zero, and saturates.
    #[allow(clippy::cast_possible_truncation)]
    let axis = |position: i32, size: u32, fraction: f64| {
        (f64::from(position) - fraction * f64::from(size)) as i32
    };
    (axis(at_x, w, fx), axis(at_y, h, fy))
}

/// Draws a text picture laid out at the surface's size, its anchor point at `(at_x, at_y)` of
/// the surface.
fn draw_surface_text(
    dest: &mut FrameBuffer,
    (fonts, images, entry): (&FontEngine, &InlineImages, &mut TextEntry),
    (picture, look): (&Picture, &PictureLook),
    (at_x, at_y): (i32, i32),
    (paint, drawn, scale): (Paint, PicturePart, u32),
) {
    // Only what the picture's typewriter has typed shows; the box is the whole text's.
    let reveal = picture.text_reveal();
    let (w, h) = (entry.layout.width, entry.layout.height);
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
        let (texture, _) = entry.padded_texture(reveal, fonts, images);
        let whole = Rect::new(0, 0, texture.width, texture.height);
        draw_rotated(dest, texture, whole, turn, paint);
        return;
    }
    // The picture's blend and an over-bright pass take the text as one image, strokes
    // composited first, as a turned or stretched text is; so do the layers baked for the GPU.
    let as_image = paint.blend != BlendMode::Normal
        || paint.split_passes().is_some()
        || matches!(drawn, PicturePart::Blended | PicturePart::Excess);
    if as_image || zoomed != (FULL_PERCENT, FULL_PERCENT) {
        let part = |size: u32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent.max(0)) / 100;
            u32::try_from(scaled).unwrap_or(0)
        };
        let size = (part(w, zoomed.0), part(h, zoomed.1));
        if size.0 > 0 && size.1 > 0 && w > 0 && h > 0 {
            let (left, top) = anchored_top_left(picture.anchor, (at_x, at_y), size, scale);
            // What the glyphs, borders and shadows draw outside the
            // layout box is stretched with it, so the box itself
            // stays where the anchor puts it.
            let (texture, margin) = entry.padded_texture(reveal, fonts, images);
            let (pad_x, pad_y) = (part(margin.0, zoomed.0), part(margin.1, zoomed.1));
            draw_scaled(
                dest,
                texture,
                Rect::new(0, 0, texture.width, texture.height),
                left.saturating_sub(to_i32(pad_x)),
                top.saturating_sub(to_i32(pad_y)),
                (
                    size.0.saturating_add(pad_x.saturating_mul(2)),
                    size.1.saturating_add(pad_y.saturating_mul(2)),
                ),
                paint,
            );
        }
        return;
    }
    draw_text_box(
        dest,
        entry.view(reveal),
        fonts,
        images,
        anchored_top_left(picture.anchor, (at_x, at_y), (w, h), scale),
        (paint, TextPass::Whole),
    );
}

/// Whether a `size` box with its top-left at `at` shares no pixel with
/// `dest`, so that drawing it, however stretched, changes nothing. Only for
/// pictures that stay inside their box: file images and windows, not shapes
/// (a wide line leaves its corners) or text (a glyph's border, shadow and
/// ruby leave its layout box).
fn misses_frame((width, height): (u32, u32), (x, y): (i32, i32), (w, h): (u32, u32)) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    w == 0
        || h == 0
        || x + i64::from(w) <= 0
        || y + i64::from(h) <= 0
        || x >= i64::from(width)
        || y >= i64::from(height)
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
