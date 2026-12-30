//! Text and window pictures, and other layers the CPU draws, for the GPU batcher.
//!
//! A text or window picture is drawn by the CPU rasterizer itself ([`PictureLayer`]'s own draw),
//! alone, onto a transparent frame, cropped to the pixels it drew, and handed to the GPU as one
//! texture drawn 1:1 at its place, between the file pictures in the same order. The drawing is
//! the oracle's, so layout, glyph borders and shadows, ruby, inline images, the typewriter and
//! the window skin's nine slices are its own; a picture is drawn again only when its state, its
//! placement or the host's epoch (fonts, images, skins) changes.
//!
//! Compositing a layer drawn apart is exact up to rounding for normal (source-over) blending,
//! which is associative: drawing a picture's strokes over a transparent layer and that layer
//! over the frame gives what drawing the strokes over the frame does. An additive, subtractive
//! or multiplying text or window picture, or one brighter than 255 in any channel, is baked in
//! separate layers, each composited normally: the whole picture at a brightness of at most 255,
//! and the same draws at only the brightness above 255. The GPU draws the first with the
//! picture's blend, as the CPU blends the picture as one image, and adds the second, as the CPU's
//! second pass does.
//!
//! A bake is kept by what its pixels depend on, not by where they land or how they are
//! painted, wherever the GPU quad can do either exactly:
//!
//! - **Placement.** Moving, scrolling, shaking and the origin of a wider scene only translate the
//!   pixels, so the bake is drawn shifted, as long as the CPU's draw did not clip it at the
//!   frame's edge (a clipped bake lacks the pixels a move would bring in). Its pixels alone do not
//!   tell that: a blank between two letters can leave all of them inside an edge that cut one
//!   off, so a text or an image window is also held to be clipped where its own extent crosses
//!   the edge. Circles, triangles and
//!   lines halve or truncate coordinates, which is not a translation across the frame's edge.
//! - **Paint.** A picture whose draw touches every pixel at most once (an image window of at
//!   least two corners each way, a filled circle or triangle, a gradient, a turned, stretched or
//!   logical-layer text) is baked unpainted, and its opacity, color, tint (all at most 255) and
//!   blend are the quad's. A plain text paints each glyph, border and shadow as it draws it, so
//!   where they overlap a faded layer is not the faded strokes: its bake holds the paint.
//!
//! Filled `<SQUARE>` windows are not baked: they are one GPU quad of a white texel
//! ([`PictureLayer::gpu_quads_baked`]).

use std::collections::HashMap;

use wolf_core::message::Reveal;
use wolf_core::picture::{Anchor, BlendMode, FULL_PERCENT, Picture, PictureLook, PictureSource};
use wolf_core::system_info::FontMode;

use super::gpu_quads::is_filled_square;
use super::shape::{Shape as WindowShape, shape as shape_of};
use super::{
    FULL_TURN, Paint as CpuPaint, PictureLayer, PicturePart, PictureSlot, Placed, Reach, window_box,
};
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::gpu::{DrawList, Paint, TextureKey};
use crate::screen_mask::GpuMaskRun;
use crate::texture::{Rect, Texture};

/// How many frames a baked picture no frame drew is kept.
const IDLE_FRAMES: u64 = 120;

/// A layer the CPU drew, cropped to its pixels: the texture, where its top-left lands on the
/// frame, and its content key.
#[derive(Debug, Clone)]
pub struct CroppedLayer {
    /// The pixels drawn, cropped.
    pub texture: Texture,
    /// Where the texture's top-left lands on the frame.
    pub at: (i32, i32),
    /// Its content key.
    pub key: TextureKey,
}

impl CroppedLayer {
    /// The pixels of `layer` that are not fully transparent, cropped to their bounding box;
    /// `None` when every pixel is transparent. `previous` is reused (key included) when the crop
    /// holds the same pixels at the same place, so an unchanged layer is not keyed again.
    #[must_use]
    pub fn crop(layer: &FrameBuffer, previous: Option<Self>) -> Option<Self> {
        let bounds = bounds_where(layer, |pixel| pixel.a != 0)?;
        let (left, top, width, height) = bounds;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        let stride = layer.width as usize;
        for row in top..top + height {
            let start = row as usize * stride + left as usize;
            pixels.extend_from_slice(&layer.pixels[start..start + width as usize]);
        }
        Self::keyed(bounds, pixels, previous)
    }

    /// The layer of `pixels` filling `bounds`; `previous` when it holds exactly that.
    fn keyed(
        (left, top, width, height): (u32, u32, u32, u32),
        pixels: Vec<Color>,
        previous: Option<Self>,
    ) -> Option<Self> {
        let at = (to_i32(left), to_i32(top));
        if let Some(previous) = previous
            && previous.at == at
            && (previous.texture.width, previous.texture.height) == (width, height)
            && previous.texture.pixels == pixels
        {
            return Some(previous);
        }
        let texture = Texture::from_rgba(width, height, pixels).ok()?;
        let key = TextureKey::of_texture(&texture);
        Some(Self { texture, at, key })
    }

    /// Appends the layer to `list`, drawn 1:1 at its place.
    pub fn draw<'a>(&'a self, list: &mut DrawList<'a>) {
        self.draw_with(list, Paint::PLAIN);
    }

    /// [`Self::draw`] with `paint`.
    pub fn draw_with<'a>(&'a self, list: &mut DrawList<'a>, paint: Paint) {
        self.draw_shifted(list, paint, (0, 0));
    }

    /// [`Self::draw_with`] `shift` pixels from its place.
    pub fn draw_shifted<'a>(&'a self, list: &mut DrawList<'a>, paint: Paint, shift: (i32, i32)) {
        let texref = list.texture(self.key, &self.texture);
        let whole = Rect::new(0, 0, self.texture.width, self.texture.height);
        let at = (
            self.at.0.saturating_add(shift.0),
            self.at.1.saturating_add(shift.1),
        );
        list.blit(texref, whole, at, paint);
    }
}

/// How many pixels the bounds scan tests at once, without a branch between them.
const SCAN_RUN: usize = 8;

/// The index of the first pixel of `row` that is `seen`.
fn first_seen(row: &[Color], seen: impl Fn(&Color) -> bool) -> Option<usize> {
    let (runs, rest) = row.as_chunks::<SCAN_RUN>();
    let any = |run: &[Color; SCAN_RUN]| run.iter().fold(false, |any, pixel| any | seen(pixel));
    let start = runs.iter().position(any).unwrap_or(runs.len());
    let from = start * SCAN_RUN;
    let tail = runs.get(start).map_or(rest, |run| &run[..]);
    tail.iter().position(seen).map(|at| from + at)
}

/// The index of the last pixel of `row` that is `seen`.
fn last_seen(row: &[Color], seen: impl Fn(&Color) -> bool) -> Option<usize> {
    let (rest, runs) = row.as_rchunks::<SCAN_RUN>();
    let any = |run: &[Color; SCAN_RUN]| run.iter().fold(false, |any, pixel| any | seen(pixel));
    let Some(found) = runs.iter().rposition(any) else {
        return rest.iter().rposition(seen);
    };
    let from = rest.len() + found * SCAN_RUN;
    runs[found].iter().rposition(seen).map(|at| from + at)
}

/// The smallest box `(left, top, width, height)` holding every pixel of `layer` that is `seen`.
///
/// One pass without allocation: the first row from the top with one, the first from the bottom,
/// then only the pixels of the rows between them that could widen the box (those left of the
/// leftmost and right of the rightmost found so far). Empty stretches are passed over
/// [`SCAN_RUN`] pixels at a time.
fn bounds_where(
    layer: &FrameBuffer,
    seen: impl Fn(&Color) -> bool,
) -> Option<(u32, u32, u32, u32)> {
    let width = layer.width as usize;
    if width == 0 {
        return None;
    }
    let rows = || layer.pixels.chunks_exact(width);
    let marked = |row: &[Color]| first_seen(row, &seen).is_some();
    let top = rows().position(marked)?;
    let bottom = rows().rposition(marked)?;
    let (mut left, mut right) = (width, 0);
    for row in rows().skip(top).take(bottom - top + 1) {
        if let Some(first) = first_seen(&row[..left], &seen) {
            left = first;
        }
        if let Some(last) = last_seen(&row[right..], &seen) {
            right += last;
        }
    }
    let fit = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
    Some((
        fit(left),
        fit(top),
        fit(right - left + 1),
        fit(bottom - top + 1),
    ))
}

/// Which picture a bake is of: its ID, and the surface scale it was drawn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BakeId {
    id: i32,
    scale: u32,
}

/// What a bake was drawn on, and with what besides its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BakeSetting {
    frame: (u32, u32),
    epoch: u64,
}

/// What a bake's pixels depend on besides [`BakeSetting`] and where they land: everything the
/// CPU draw reads from a text or window picture. A field the draw comes to read belongs here.
#[derive(Debug, Clone, PartialEq)]
struct BakeSource {
    source: PictureSource,
    anchor: Anchor,
    /// What a text picture's typewriter shows.
    reveal: Option<Reveal>,
    zoom: (i32, i32),
    angle: i32,
    /// The paint the layers hold; `None` for an unpainted bake, whose paint is its quad's.
    paint: Option<CpuPaint>,
}

impl BakeSource {
    fn new(picture: &Picture, look: &PictureLook, paint: Option<CpuPaint>) -> Self {
        Self {
            source: picture.source.clone(),
            anchor: picture.anchor,
            reveal: picture.text_reveal(),
            zoom: (look.zoom_width, look.zoom_height),
            angle: look.angle,
            paint,
        }
    }

    /// [`Self::new`] of `picture` would equal `self`, told without copying the source.
    fn matches(&self, picture: &Picture, look: &PictureLook, paint: Option<CpuPaint>) -> bool {
        self.paint == paint
            && self.zoom == (look.zoom_width, look.zoom_height)
            && self.angle == look.angle
            && self.anchor == picture.anchor
            && self.reveal == picture.text_reveal()
            && self.source == picture.source
    }
}

/// How far a bake's pixels may be moved instead of being drawn again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moves {
    /// Anywhere.
    Freely,
    /// Only to where they stay clear of the frame's edges: the shape halves or truncates its
    /// coordinates, which rounds differently on the negative side.
    WithinFrame,
    /// Nowhere: a wide line's corners are truncated from fractions.
    Never,
}

/// The sides of the frame a draw reached, so that it may have been clipped there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clipped {
    left: bool,
    top: bool,
    right: bool,
    bottom: bool,
}

impl Clipped {
    /// Every side: a draw that left nothing, so that where the picture lies is unknown.
    const ALL: Self = Self {
        left: true,
        top: true,
        right: true,
        bottom: true,
    };

    fn of<'a>(layers: impl Iterator<Item = &'a CroppedLayer>, frame: (u32, u32)) -> Self {
        layers
            .map(|layer| {
                let right = i64::from(layer.at.0) + i64::from(layer.texture.width);
                let bottom = i64::from(layer.at.1) + i64::from(layer.texture.height);
                Self {
                    left: layer.at.0 <= 0,
                    top: layer.at.1 <= 0,
                    right: right >= i64::from(frame.0),
                    bottom: bottom >= i64::from(frame.1),
                }
            })
            .reduce(|a, b| Self {
                left: a.left || b.left,
                top: a.top || b.top,
                right: a.right || b.right,
                bottom: a.bottom || b.bottom,
            })
            .unwrap_or(Self::ALL)
    }

    /// Also the sides a draw reaching as far as `reach` can have been cut off on.
    fn or(self, reach: Reach, frame: (u32, u32)) -> Self {
        match reach {
            Reach::Pixels => self,
            Reach::Within {
                left,
                top,
                right,
                bottom,
            } => Self {
                left: self.left || left < 0,
                top: self.top || top < 0,
                right: self.right || right > i64::from(frame.0),
                bottom: self.bottom || bottom > i64::from(frame.1),
            },
        }
    }

    /// Whether pixels moved by `(dx, dy)` still hold all the frame shows: the move takes them
    /// no further inward from a side they were clipped at.
    fn serves(self, (dx, dy): (i32, i32)) -> bool {
        !(self.left && dx > 0
            || self.right && dx < 0
            || self.top && dy > 0
            || self.bottom && dy < 0)
    }
}

#[derive(Debug)]
struct Bake {
    source: BakeSource,
    setting: BakeSetting,
    /// Where the picture's anchor point was on the surface when it was drawn.
    at: (i32, i32),
    layers: Layers,
    moves: Moves,
    clipped: Clipped,
    used: u64,
}

impl Bake {
    /// Where the bake's pixels lie, relative to where it drew them, for a picture placed at `at`.
    fn shift_to(&self, at: (i32, i32)) -> (i32, i32) {
        (
            at.0.saturating_sub(self.at.0),
            at.1.saturating_sub(self.at.1),
        )
    }

    /// Whether the bake's pixels, shifted, are what the CPU draws for a picture placed at `at`.
    fn serves_at(&self, at: (i32, i32)) -> bool {
        let shift = self.shift_to(at);
        if shift == (0, 0) {
            return true;
        }
        match self.moves {
            Moves::Freely => self.clipped.serves(shift),
            Moves::WithinFrame => {
                let frame = self.setting.frame;
                let inside = |layer: &CroppedLayer| {
                    let left = i64::from(layer.at.0) + i64::from(shift.0);
                    let top = i64::from(layer.at.1) + i64::from(shift.1);
                    left > 0
                        && top > 0
                        && left + i64::from(layer.texture.width) < i64::from(frame.0)
                        && top + i64::from(layer.texture.height) < i64::from(frame.1)
                };
                self.clipped.serves(shift) && self.layers.iter().all(inside)
            }
            Moves::Never => false,
        }
    }
}

/// The layers of one bake, in the order the GPU draws them.
#[derive(Debug, Default)]
struct Layers {
    /// What the picture's blend applies to, drawn with it (none for a normal picture of at most
    /// 255 brightness).
    blended: Option<(CroppedLayer, BlendMode)>,
    /// The brightness of [`Self::blended`] above 255, added.
    excess: Option<CroppedLayer>,
    /// All of a picture without [`Self::blended`], composited normally.
    drawn: Option<CroppedLayer>,
}

impl Layers {
    fn iter(&self) -> impl Iterator<Item = &CroppedLayer> {
        let blended = self.blended.iter().map(|(layer, _)| layer);
        blended.chain(&self.excess).chain(&self.drawn)
    }
}

/// The text and window pictures drawn on the CPU for the GPU frames, kept while they stay the
/// same.
#[derive(Debug, Default)]
pub struct PictureBakes {
    entries: HashMap<BakeId, Bake>,
    scratch: FrameBuffer,
    frame: u64,
    drawn: u64,
}

impl PictureBakes {
    /// No picture baked yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the text and window pictures of `slot` that are not baked as they are now, for a
    /// `frame`-sized surface. `epoch` is the host's count of changes to what the pictures are
    /// drawn with besides themselves (fonts, inline images, window skins): a new epoch draws
    /// every picture again.
    pub fn prepare(
        &mut self,
        layer: &PictureLayer<'_>,
        slot: PictureSlot,
        frame: (u32, u32),
        epoch: u64,
    ) {
        layer.for_each_in_order(slot, |id, picture| {
            if matches!(picture.source, PictureSource::File(_)) {
                return;
            }
            // A filled `<SQUARE>` is a quad of a white texel, not a layer.
            if is_filled_square(picture) {
                return;
            }
            self.prepare_one(layer, (id, picture), BakeSetting { frame, epoch });
        });
    }

    /// Draws picture `id` on the CPU unless its bake still serves it.
    fn prepare_one(
        &mut self,
        layer: &PictureLayer<'_>,
        (id, picture): (i32, &Picture),
        setting: BakeSetting,
    ) {
        let scale = layer.scale.max(1);
        let bake_id = BakeId { id, scale };
        let frame_number = self.frame;
        let look = picture.effect_look();
        let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
        // Nothing shows: an earlier bake is kept for when the picture fades back in.
        if opacity == 0 {
            if let Some(bake) = self.entries.get_mut(&bake_id) {
                bake.used = frame_number;
            }
            return;
        }
        let placement = (layer.scroll, layer.origin, scale);
        let placed = Placed::new(picture, &look, opacity, placement);
        let unpainted = !is_over_bright(placed.paint) && draws_each_pixel_once(layer, &placed);
        let paint = (!unpainted).then_some(placed.paint);
        let at = placed.at;
        if let Some(bake) = self.entries.get_mut(&bake_id)
            && bake.setting == setting
            && bake.source.matches(picture, &look, paint)
            && bake.serves_at(at)
        {
            bake.used = frame_number;
            return;
        }
        let previous = self.entries.remove(&bake_id);
        let layers = self.bake(layer, (id, picture), (setting.frame, paint), previous);
        let clipped =
            Clipped::of(layers.iter(), setting.frame).or(layer.reach(id, &placed), setting.frame);
        self.entries.insert(
            bake_id,
            Bake {
                source: BakeSource::new(picture, &look, paint),
                setting,
                at,
                layers,
                moves: moves_of(&picture.source, scale),
                clipped,
                used: frame_number,
            },
        );
    }

    /// Draws picture `id` on the CPU into its [`Layers`], reusing those of `previous` that drew
    /// the same pixels.
    fn bake(
        &mut self,
        layer: &PictureLayer<'_>,
        (id, picture): (i32, &Picture),
        (frame, paint): ((u32, u32), Option<CpuPaint>),
        previous: Option<Bake>,
    ) -> Layers {
        let previous = previous.map(|bake| bake.layers).unwrap_or_default();
        let mut draw = |part, previous| {
            self.scratch.reset(frame.0, frame.1, Color::TRANSPARENT);
            layer.draw_part(&mut self.scratch, id, picture, part);
            self.drawn += 1;
            CroppedLayer::crop(&self.scratch, previous)
        };
        let Some(paint) = paint else {
            return Layers {
                drawn: draw(PicturePart::Unpainted, previous.drawn),
                ..Layers::default()
            };
        };
        let over_bright = is_over_bright(paint);
        if paint.blend == BlendMode::Normal && !over_bright {
            return Layers {
                drawn: draw(PicturePart::All, previous.drawn),
                ..Layers::default()
            };
        }
        let blended = draw(
            PicturePart::Blended,
            previous.blended.map(|(layer, _)| layer),
        )
        .map(|layer| (layer, paint.blend));
        let excess = over_bright
            .then(|| draw(PicturePart::Excess, previous.excess))
            .flatten();
        Layers {
            blended,
            excess,
            ..Layers::default()
        }
    }

    /// The bake of picture `id` drawn at `scale`.
    fn get(&self, id: i32, scale: u32) -> Option<&Bake> {
        self.entries.get(&BakeId { id, scale })
    }

    /// Ends a frame: the pictures no frame drew for a while are let go.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.entries
            .retain(|_, bake| frame.saturating_sub(bake.used) <= IDLE_FRAMES);
    }

    /// Lets every bake go (memory pressure).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.scratch = FrameBuffer::default();
    }

    /// Pictures baked.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no picture is baked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many times a picture was drawn on the CPU, since the start.
    #[must_use]
    pub const fn draws(&self) -> u64 {
        self.drawn
    }
}

impl<'a> PictureLayer<'a> {
    /// [`Self::gpu_quads`] with the text and window pictures drawn from `bakes` (prepared for
    /// this slot and frame by [`PictureBakes::prepare`]), in the same order as the file
    /// pictures.
    pub fn gpu_quads_baked(
        &self,
        list: &mut DrawList<'a>,
        slot: PictureSlot,
        frame: (u32, u32),
        keys: &mut dyn FnMut(&str, &Texture) -> TextureKey,
        bakes: &'a PictureBakes,
    ) {
        let scale = self.scale.max(1);
        let mut run = GpuMaskRun::new(self.mask);
        self.for_each_in_order(slot, |id, picture| {
            run.before(list, picture.mask_enabled);
            if self.file_quad(list, picture, frame, keys) || self.square_quad(list, picture, frame)
            {
                return;
            }
            let Some(bake) = bakes.get(id, scale) else {
                return;
            };
            let look = picture.effect_look();
            let opacity = u8::try_from(look.opacity.clamp(0, 255)).unwrap_or(u8::MAX);
            if opacity == 0 {
                return;
            }
            let placement = (self.scroll, self.origin, scale);
            let shift = bake.shift_to(Placed::new(picture, &look, opacity, placement).at);
            let with_blend = |blend| Paint {
                blend,
                ..Paint::PLAIN
            };
            if let Some((blended, blend)) = &bake.layers.blended {
                blended.draw_shifted(list, with_blend(*blend), shift);
            }
            if let Some(excess) = &bake.layers.excess {
                excess.draw_shifted(list, with_blend(BlendMode::Add), shift);
            }
            if let Some(drawn) = &bake.layers.drawn {
                // An unpainted bake takes the picture's paint as it is now.
                let paint = if bake.source.paint.is_some() {
                    Paint::PLAIN
                } else {
                    Paint::picture(look.color, picture.effects.tint(), opacity, picture.blend)
                };
                drawn.draw_shifted(list, paint, shift);
            }
        });
        run.finish(list);
    }
}

/// Whether any channel of `paint` is brighter than 255.
fn is_over_bright(paint: CpuPaint) -> bool {
    paint.split_passes().is_some()
}

/// Whether the CPU draw of `placed` writes every pixel at most once, so that painting it as it is
/// drawn and painting the finished layer give the same pixels.
fn draws_each_pixel_once(layer: &PictureLayer<'_>, placed: &Placed<'_>) -> bool {
    let scale = placed.scale;
    match &placed.picture.source {
        // File pictures are quads, never baked.
        PictureSource::File(_) => false,
        PictureSource::Window {
            file,
            width,
            height,
        } => match shape_of(file) {
            Some(WindowShape::Circle { .. } | WindowShape::Triangle { filled: true, .. })
            | Some(WindowShape::GradientX(..) | WindowShape::GradientY(..)) => true,
            Some(WindowShape::Line { .. }) => {
                moves_of(&placed.picture.source, scale) != Moves::Never
            }
            // Outlines cross at their corners.
            Some(WindowShape::Square { .. } | WindowShape::Triangle { filled: false, .. }) => false,
            // Nine pieces side by side, unless the box is under two corners across and the
            // pieces lie over each other.
            None => layer.textures.get(file).is_some_and(|texture| {
                let (_, size) = window_box(placed, (*width, *height), layer.picture_box);
                let two_corners = |side: u32| (side / 3).saturating_mul(scale).saturating_mul(2);
                size.0 >= two_corners(texture.width) && size.1 >= two_corners(texture.height)
            }),
        },
        // A text is one image when it is laid out on the logical layer, turned or stretched;
        // otherwise every stroke is painted on its own.
        PictureSource::Text(_) => {
            (scale > 1 && layer.fonts.font_mode() == FontMode::Retro)
                || placed.look.angle % FULL_TURN != 0
                || (placed.look.zoom_width, placed.look.zoom_height) != (FULL_PERCENT, FULL_PERCENT)
        }
    }
}

/// How far the pixels of a picture from `source` drawn at `scale` may be moved.
fn moves_of(source: &PictureSource, scale: u32) -> Moves {
    let PictureSource::Window { file, .. } = source else {
        return Moves::Freely;
    };
    match shape_of(file) {
        Some(WindowShape::Line { width }) if width.saturating_mul(to_i32(scale)) > 1 => {
            Moves::Never
        }
        Some(
            WindowShape::Line { .. } | WindowShape::Circle { .. } | WindowShape::Triangle { .. },
        ) => Moves::WithinFrame,
        _ => Moves::Freely,
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box [`bounds_where`] is to find, from every pixel.
    fn every_pixel(frame: &FrameBuffer) -> Option<(u32, u32, u32, u32)> {
        let marked = (0..frame.height)
            .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
            .filter(|&(x, y)| frame.pixels[(y * frame.width + x) as usize].a != 0);
        let (left, top, right, bottom) = marked
            .map(|(x, y)| (x, y, x, y))
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
        Some((left, top, right - left + 1, bottom - top + 1))
    }

    fn assert_bounds(width: u32, height: u32, marked: &[(u32, u32)]) {
        let mut frame = FrameBuffer::new(width, height);
        frame.reset(width, height, Color::TRANSPARENT);
        for &(x, y) in marked {
            frame.pixels[(y * width + x) as usize] = Color::rgba(0, 0, 0, 1);
        }
        assert_eq!(
            bounds_where(&frame, |pixel| pixel.a != 0),
            every_pixel(&frame),
            "{width}x{height} {marked:?}"
        );
    }

    #[test]
    fn bounds_match_a_pixel_by_pixel_scan_at_every_alignment() {
        // Widths around one, two and four runs, so pixels fall in runs and in both remainders.
        let widest = u32::try_from(4 * SCAN_RUN + 1).expect("a few scan runs fit in a u32");
        for width in 1..=widest {
            assert_bounds(width, 3, &[]);
            for x in 0..width {
                assert_bounds(width, 3, &[(x, 1)]);
                assert_bounds(width, 3, &[(x, 0), (width - 1 - x, 2)]);
                assert_bounds(width, 3, &[(x, 1), (width / 2, 0), (width - 1, 2)]);
            }
            let every: Vec<_> = (0..width)
                .flat_map(|x| (0..3).map(move |y| (x, y)))
                .collect();
            assert_bounds(width, 3, &every);
        }
        assert_bounds(0, 0, &[]);
        assert_bounds(9, 0, &[]);
    }
}
