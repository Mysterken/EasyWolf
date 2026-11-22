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
//! or multiplying text or window picture is baked in two layers, each composited normally: the
//! draws its blend applies to (the whole picture, but for an unturned, unstretched text picture
//! only its icons and images) and the others (that picture's glyphs and rubies, drawn normally
//! whatever the blend). The GPU draws the first with the picture's blend, as the CPU blends that
//! image once, then the second over it, in the CPU's order.

use std::collections::HashMap;

use wolf_core::picture::{BlendMode, Picture, PictureSource};

use super::{PictureLayer, PicturePart, PictureSlot};
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::gpu::{DrawList, Paint, TextureKey};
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
        let (left, top, width, height) = opaque_bounds(layer)?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        let stride = layer.width as usize;
        for row in top..top + height {
            let start = row as usize * stride + left as usize;
            pixels.extend_from_slice(&layer.pixels[start..start + width as usize]);
        }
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
        let texref = list.texture(self.key, &self.texture);
        let whole = Rect::new(0, 0, self.texture.width, self.texture.height);
        list.blit(texref, whole, self.at, paint);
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
    for (out, (add, over)) in out.pixels.iter_mut().zip(pixels) {
        if (add.r | add.g | add.b) == 0 {
            *out = Color::TRANSPARENT;
            continue;
        }
        let shown = 255 - u32::from(over.a);
        let part =
            |amount: u8| u8::try_from((u32::from(amount) * shown + 127) / 255).unwrap_or(u8::MAX);
        *out = Color::rgba(part(add.r), part(add.g), part(add.b), u8::MAX);
    }
    out
}

/// The smallest box `(left, top, width, height)` holding every pixel of `layer` with alpha.
fn opaque_bounds(layer: &FrameBuffer) -> Option<(u32, u32, u32, u32)> {
    let width = layer.width as usize;
    if width == 0 {
        return None;
    }
    let rows: Vec<(usize, &[Color])> = layer
        .pixels
        .chunks_exact(width)
        .enumerate()
        .filter(|(_, row)| row.iter().any(|pixel| pixel.a != 0))
        .collect();
    let (&(top, _), &(bottom, _)) = (rows.first()?, rows.last()?);
    let left = rows
        .iter()
        .filter_map(|(_, row)| row.iter().position(|pixel| pixel.a != 0))
        .min()?;
    let right = rows
        .iter()
        .filter_map(|(_, row)| row.iter().rposition(|pixel| pixel.a != 0))
        .max()?;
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

/// What a bake was drawn from, so an unchanged picture is not drawn again.
#[derive(Debug, Clone, PartialEq)]
struct BakeSource {
    picture: Picture,
    scroll: (i32, i32),
    origin: (i32, i32),
    frame: (u32, u32),
    epoch: u64,
}

#[derive(Debug)]
struct Bake {
    source: BakeSource,
    /// What the picture's blend applies to, drawn with it (none for a normal picture).
    blended: Option<(CroppedLayer, BlendMode)>,
    /// The rest (all of a normal picture), composited normally.
    drawn: Option<CroppedLayer>,
    used: u64,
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
            let bake_id = BakeId { id, scale };
            let source = BakeSource {
                picture: picture.clone(),
                scroll: layer.scroll,
                origin: layer.origin,
                frame,
                epoch,
            };
            let frame_number = self.frame;
            if let Some(bake) = self.entries.get_mut(&bake_id)
                && bake.source == source
            {
                bake.used = frame_number;
                return;
            }
            let previous = self.entries.remove(&bake_id);
            let (blended, drawn) = self.bake(layer, (id, picture), frame, previous);
            self.entries.insert(
                bake_id,
                Bake {
                    source,
                    blended,
                    drawn,
                    used: frame_number,
                },
            );
        });
    }

    /// Draws picture `id` on the CPU into its layers ([`Bake::blended`], [`Bake::drawn`]),
    /// reusing those of `previous` that drew the same pixels.
    fn bake(
        &mut self,
        layer: &PictureLayer<'_>,
        (id, picture): (i32, &Picture),
        frame: (u32, u32),
        previous: Option<Bake>,
    ) -> (Option<(CroppedLayer, BlendMode)>, Option<CroppedLayer>) {
        let (previous_blended, previous_drawn) =
            previous.map_or((None, None), |bake| (bake.blended, bake.drawn));
        let mut draw = |part, previous| {
            self.scratch.reset(frame.0, frame.1, Color::TRANSPARENT);
            layer.draw_part(&mut self.scratch, id, picture, part);
            self.drawn += 1;
            CroppedLayer::crop(&self.scratch, previous)
        };
        let blended = if picture.blend == BlendMode::Normal {
            None
        } else {
            let previous = previous_blended.map(|(layer, _)| layer);
            draw(PicturePart::Blended, previous).map(|layer| (layer, picture.blend))
        };
        let part = if picture.blend == BlendMode::Normal {
            PicturePart::All
        } else {
            PicturePart::Unblended
        };
        (blended, draw(part, previous_drawn))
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
        self.for_each_in_order(slot, |id, picture| {
            if self.file_quad(list, picture, frame, keys) {
                return;
            }
            let Some(bake) = bakes.get(id, scale) else {
                return;
            };
            if let Some((blended, blend)) = &bake.blended {
                let paint = Paint {
                    blend: *blend,
                    ..Paint::PLAIN
                };
                blended.draw_with(list, paint);
            }
            if let Some(drawn) = &bake.drawn {
                drawn.draw(list);
            }
        });
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
