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
//! separate layers, each composited normally: the draws its blend applies to (the whole picture,
//! but for an unturned, unstretched text picture only its icons and images) at a brightness of at
//! most 255, the same draws at only the brightness above 255, and the others (that picture's
//! glyphs and rubies, drawn normally whatever the blend). The GPU draws the first with the
//! picture's blend, as the CPU blends that image once, adds the second, as the CPU's second
//! pass does, then draws the third over them.
//!
//! A bake is a translation of the picture's pixels, so it outlives a change of where the picture
//! lands: a screen-anchored picture does not follow the map's scroll, and an unzoomed map-anchored
//! one only moves by it. Such a bake is drawn again shifted by the change, as long as the CPU's
//! draw did not clip it at the frame's edge (a clipped bake lacks the pixels that scrolling
//! would bring in, so it is drawn again). Filled `<SQUARE>` windows are not baked: they are one
//! GPU quad of a white texel ([`PictureLayer::gpu_quads_baked`]).

use std::collections::HashMap;

use wolf_core::picture::{BlendMode, Picture, PictureSource};

use super::gpu_quads::is_filled_square;
use super::{Paint as CpuPaint, PictureLayer, PicturePart, PictureSlot};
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

    /// [`additive_remainder`] cropped to the pixels the additive draw touches, with `covered`
    /// given as its own crop (`None` when nothing covers): the same layer as cropping the whole
    /// remainder, without a frame-sized buffer in between. `previous` is reused as in
    /// [`Self::crop`].
    #[must_use]
    pub fn additive_remainder(
        added: &FrameBuffer,
        covered: Option<&Self>,
        previous: Option<Self>,
    ) -> Option<Self> {
        let bounds = bounds_where(added, |pixel| (pixel.r | pixel.g | pixel.b) != 0)?;
        let (left, top, width, height) = bounds;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        let stride = added.width as usize;
        for row in top..top + height {
            let start = row as usize * stride + left as usize;
            let amounts = &added.pixels[start..start + width as usize];
            pixels.extend((to_i32(left)..).zip(amounts).map(|(x, &add)| {
                let over = covered.map_or(0, |layer| layer.alpha_at((x, to_i32(row))));
                remainder_pixel(add, over)
            }));
        }
        Self::keyed(bounds, pixels, previous)
    }

    /// The alpha the layer has at `(x, y)` of its frame; transparent outside it.
    fn alpha_at(&self, (x, y): (i32, i32)) -> u8 {
        let (Ok(x), Ok(y)) = (
            u32::try_from(x.saturating_sub(self.at.0)),
            u32::try_from(y.saturating_sub(self.at.1)),
        ) else {
            return 0;
        };
        if x >= self.texture.width || y >= self.texture.height {
            return 0;
        }
        let index = y as usize * self.texture.width as usize + x as usize;
        self.texture.pixels.get(index).map_or(0, |pixel| pixel.a)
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

    /// [`Self::draw`] with `paint` (an [`additive_remainder`] is drawn with
    /// [`BlendMode::Add`]).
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

    /// Whether the layer reaches the edge of a `frame`-sized surface it was cropped from, so the
    /// draw may have been clipped there.
    fn reaches_edge(&self, frame: (u32, u32)) -> bool {
        let right = i64::from(self.at.0) + i64::from(self.texture.width);
        let bottom = i64::from(self.at.1) + i64::from(self.texture.height);
        self.at.0 <= 0
            || self.at.1 <= 0
            || right >= i64::from(frame.0)
            || bottom >= i64::from(frame.1)
    }
}

/// What an additive draw still adds to the frame once the layer drawn over it afterwards is
/// accounted for, as a layer the GPU adds ([`BlendMode::Add`], at full opacity a texel adds its
/// color): `added` is the additive draw alone over opaque black (what it adds to each pixel),
/// `covered` what is drawn over it afterwards on a transparent layer.
///
/// Source-over then additive then source-over is `R over ((F over T) + D)`, which is
/// `((R over F) over T) + D · (255 - R.a) / 255`: the layer of every source-over draw, then this
/// remainder added. A pixel the additive draw adds nothing to is transparent.
#[must_use]
pub fn additive_remainder(added: &FrameBuffer, covered: &FrameBuffer) -> FrameBuffer {
    let mut out = FrameBuffer::new(added.width, added.height);
    let pixels = added.pixels.iter().zip(&covered.pixels);
    for (out, (&add, over)) in out.pixels.iter_mut().zip(pixels) {
        *out = remainder_pixel(add, over.a);
    }
    out
}

/// One pixel of [`additive_remainder`]: what of `add` shows through a cover of alpha `over`.
fn remainder_pixel(add: Color, over: u8) -> Color {
    if (add.r | add.g | add.b) == 0 {
        return Color::TRANSPARENT;
    }
    let shown = 255 - u32::from(over);
    let part =
        |amount: u8| u8::try_from((u32::from(amount) * shown + 127) / 255).unwrap_or(u8::MAX);
    Color::rgba(part(add.r), part(add.g), part(add.b), u8::MAX)
}

/// The smallest box `(left, top, width, height)` holding every pixel of `layer` that is `seen`.
///
/// One pass without allocation: the first row from the top with one, the first from the bottom,
/// then only the pixels of the rows between them that could widen the box (those left of the
/// leftmost and right of the rightmost found so far).
fn bounds_where(
    layer: &FrameBuffer,
    seen: impl Fn(&Color) -> bool,
) -> Option<(u32, u32, u32, u32)> {
    let width = layer.width as usize;
    if width == 0 {
        return None;
    }
    let rows = || layer.pixels.chunks_exact(width);
    let top = rows().position(|row| row.iter().any(&seen))?;
    let bottom = rows().rposition(|row| row.iter().any(&seen))?;
    let (mut left, mut right) = (width, 0);
    for row in rows().skip(top).take(bottom - top + 1) {
        if let Some(first) = row[..left].iter().position(&seen) {
            left = first;
        }
        if let Some(last) = row[right..].iter().rposition(&seen) {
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

/// What a bake was drawn with besides its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BakeSetting {
    scroll: (i32, i32),
    origin: (i32, i32),
    frame: (u32, u32),
    epoch: u64,
}

/// What a bake was drawn from, so an unchanged picture is not drawn again.
#[derive(Debug, Clone, PartialEq)]
struct BakeSource {
    picture: Picture,
    setting: BakeSetting,
}

impl BakeSource {
    /// Whether a bake drawn from `self` (clipped at the frame's edge or not) still serves
    /// `picture` drawn with `now`: the same picture, frame and epoch, placed by the same scroll and origin or, when
    /// the pixels only move by the change, drawn again shifted ([`Self::shift_to`]).
    ///
    /// A screen-anchored picture does not follow the scroll; a map-anchored one moves by it
    /// unless the picture is zoomed (its zoom spreads the placement from a centre, which is not
    /// a translation); the origin always moves the picture. A clipped draw lacks the pixels
    /// the move would bring into the frame.
    ///
    /// The picture is compared in place: only a draw that bakes again copies it.
    fn matches(&self, picture: &Picture, now: BakeSetting, clipped: bool) -> bool {
        let then = self.setting;
        if then.frame != now.frame || then.epoch != now.epoch || self.picture != *picture {
            return false;
        }
        let scrolled = self.picture.link_to_scroll && then.scroll != now.scroll;
        let moved = scrolled || then.origin != now.origin;
        let translates = !(scrolled && self.picture.effects.zoom().is_some());
        !moved || (translates && !clipped)
    }

    /// Where the pixels of a bake drawn from `self` lie, relative to where it drew them, with
    /// the picture placed by `scroll` and `origin` on a surface `scale` times the frame.
    fn shift_to(&self, scroll: (i32, i32), origin: (i32, i32), scale: u32) -> (i32, i32) {
        let factor = to_i32(scale);
        let axis = |(then_scroll, now_scroll): (i32, i32),
                    (then_origin, now_origin): (i32, i32)| {
            let scrolled = if self.picture.link_to_scroll {
                then_scroll.saturating_sub(now_scroll)
            } else {
                0
            };
            scrolled
                .saturating_add(now_origin.saturating_sub(then_origin))
                .saturating_mul(factor)
        };
        (
            axis(
                (self.setting.scroll.0, scroll.0),
                (self.setting.origin.0, origin.0),
            ),
            axis(
                (self.setting.scroll.1, scroll.1),
                (self.setting.origin.1, origin.1),
            ),
        )
    }
}

#[derive(Debug)]
struct Bake {
    source: BakeSource,
    layers: Layers,
    /// Whether the draw may have been clipped by the frame (it reaches the frame's edge, or drew
    /// nothing, so that where the picture lies is unknown).
    clipped: bool,
    used: u64,
}

/// The layers of one bake, in the order the GPU draws them.
#[derive(Debug, Default)]
struct Layers {
    /// What the picture's blend applies to, drawn with it (none for a normal picture of at most
    /// 255 brightness).
    blended: Option<(CroppedLayer, BlendMode)>,
    /// The brightness of [`Self::blended`] above 255, added.
    excess: Option<CroppedLayer>,
    /// The rest (all of a picture without [`Self::blended`]), composited normally.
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
        let scale = layer.scale.max(1);
        layer.for_each_in_order(slot, |id, picture| {
            if matches!(picture.source, PictureSource::File(_)) {
                return;
            }
            // A filled `<SQUARE>` is a quad of a white texel, not a layer.
            if is_filled_square(picture) {
                return;
            }
            let bake_id = BakeId { id, scale };
            let setting = BakeSetting {
                scroll: layer.scroll,
                origin: layer.origin,
                frame,
                epoch,
            };
            let frame_number = self.frame;
            if let Some(bake) = self.entries.get_mut(&bake_id)
                && bake.source.matches(picture, setting, bake.clipped)
            {
                bake.used = frame_number;
                return;
            }
            let previous = self.entries.remove(&bake_id);
            let layers = self.bake(layer, (id, picture), frame, previous);
            let clipped = layers.iter().next().is_none()
                || layers.iter().any(|layer| layer.reaches_edge(frame));
            self.entries.insert(
                bake_id,
                Bake {
                    source: BakeSource {
                        picture: picture.clone(),
                        setting,
                    },
                    layers,
                    clipped,
                    used: frame_number,
                },
            );
        });
    }

    /// Draws picture `id` on the CPU into its [`Layers`], reusing those of `previous` that drew
    /// the same pixels.
    fn bake(
        &mut self,
        layer: &PictureLayer<'_>,
        (id, picture): (i32, &Picture),
        frame: (u32, u32),
        previous: Option<Bake>,
    ) -> Layers {
        let previous = previous.map(|bake| bake.layers).unwrap_or_default();
        let mut draw = |part, previous| {
            self.scratch.reset(frame.0, frame.1, Color::TRANSPARENT);
            layer.draw_part(&mut self.scratch, id, picture, part);
            self.drawn += 1;
            CroppedLayer::crop(&self.scratch, previous)
        };
        let over_bright = is_over_bright(picture);
        if picture.blend == BlendMode::Normal && !over_bright {
            return Layers {
                drawn: draw(PicturePart::All, previous.drawn),
                ..Layers::default()
            };
        }
        let blended = draw(
            PicturePart::Blended,
            previous.blended.map(|(layer, _)| layer),
        )
        .map(|layer| (layer, picture.blend));
        let excess = over_bright
            .then(|| draw(PicturePart::Excess, previous.excess))
            .flatten();
        Layers {
            blended,
            excess,
            drawn: draw(PicturePart::Unblended, previous.drawn),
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
            let shift = bake.source.shift_to(self.scroll, self.origin, scale);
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
                drawn.draw_shifted(list, Paint::PLAIN, shift);
            }
        });
        run.finish(list);
    }
}

/// Whether any channel of `picture` is drawn brighter than 255.
fn is_over_bright(picture: &Picture) -> bool {
    let paint = CpuPaint {
        opacity: u8::MAX,
        color: picture.effect_look().color,
        tint: picture.effects.tint(),
        blend: picture.blend,
    };
    paint.split_passes().is_some()
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (16, 12);

    /// A `(left, top, width, height)` box and the color that fills it.
    type RectFill = ((u32, u32, u32, u32), Color);

    fn frame(background: Color, boxes: &[RectFill]) -> FrameBuffer {
        let mut frame = FrameBuffer::new(SIZE.0, SIZE.1);
        frame.reset(SIZE.0, SIZE.1, background);
        for &((left, top, width, height), color) in boxes {
            for y in top..top + height {
                for x in left..left + width {
                    frame.pixels[(y * SIZE.0 + x) as usize] = color;
                }
            }
        }
        frame
    }

    #[test]
    fn a_cropped_remainder_equals_cropping_the_full_one() {
        let cursor = ((3, 2, 8, 5), Color::rgba(90, 61, 33, 255));
        let rows = [
            // Over the cursor's left edge, inside it, and past its bottom right.
            ((1, 3, 4, 2), Color::rgba(255, 255, 255, 255)),
            ((6, 4, 2, 1), Color::rgba(20, 20, 20, 127)),
            ((9, 5, 6, 6), Color::rgba(200, 10, 10, 64)),
        ];
        let cases = [
            (
                frame(Color::BLACK, &[cursor]),
                frame(Color::TRANSPARENT, &rows),
            ),
            (
                frame(Color::BLACK, &[cursor]),
                frame(Color::TRANSPARENT, &[]),
            ),
            (frame(Color::BLACK, &[]), frame(Color::TRANSPARENT, &rows)),
        ];
        for (case, (added, covered)) in cases.iter().enumerate() {
            let full = CroppedLayer::crop(&additive_remainder(added, covered), None);
            let rows = CroppedLayer::crop(covered, None);
            let tight = CroppedLayer::additive_remainder(added, rows.as_ref(), None);
            assert_eq!(tight.is_some(), full.is_some(), "case {case}");
            if let (Some(tight), Some(full)) = (tight, full) {
                assert_eq!(tight.at, full.at, "case {case}");
                assert_eq!(tight.texture, full.texture, "case {case}");
                assert_eq!(tight.key, full.key, "case {case}");
            }
        }
    }
}
