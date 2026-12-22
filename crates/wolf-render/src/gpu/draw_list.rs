//! A frame as the GPU draws it: textured quads and full-screen effects, in WOLF RPG's painter
//! order, plus the textures they read. Building one needs no GPU; the `gpu` feature's renderer
//! executes it.

use std::collections::HashMap;
use std::ops::Range;

use wolf_core::picture::BlendMode;

use super::key::TextureKey;
use super::layout::{QuadInstance, flag};
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::texture::{Rect, Texture};
use crate::yuv::YuvFrame;

/// A texture of one [`DrawList`] (an index into [`DrawList::textures`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TexRef(pub u32);

/// The pixels behind a [`TexRef`].
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    /// Straight-alpha RGBA pixels, row by row (a [`Texture`] or a CPU-drawn [`FrameBuffer`]).
    Rgba {
        /// Width and height.
        size: (u32, u32),
        /// `width * height` pixels.
        pixels: &'a [Color],
    },
    /// One byte per pixel, row by row: a glyph's coverage or a transition rule's threshold.
    Mask {
        /// Width and height.
        size: (u32, u32),
        /// `width * height` bytes.
        bytes: &'a [u8],
    },
    /// An opaque planar 4:2:0 picture (a [`YuvFrame`]'s planes), converted to RGB as it is
    /// drawn.
    Yuv420 {
        /// Width and height of the luma plane.
        size: (u32, u32),
        /// The luma, Cb and Cr planes.
        planes: [&'a [u8]; 3],
    },
}

impl Source<'_> {
    /// Width and height.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        match *self {
            Self::Rgba { size, .. } | Self::Mask { size, .. } | Self::Yuv420 { size, .. } => size,
        }
    }

    /// Whether this is a single-channel mask.
    #[must_use]
    pub const fn is_mask(&self) -> bool {
        matches!(self, Self::Mask { .. })
    }
}

/// A texture registered with a [`DrawList`]: its identity and pixels.
#[derive(Debug, Clone, Copy)]
pub struct TextureEntry<'a> {
    /// What the atlas knows it by.
    pub key: TextureKey,
    /// Its pixels.
    pub source: Source<'a>,
    /// Which pixels of the key these are: `0` except for a frame of a
    /// [`TextureStream`](crate::TextureStream), where the atlas uploads again when it changes.
    pub revision: u64,
}

/// How a quad's texels reach the target, as the CPU rasterizer's `PreparedPaint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    /// Red, green and blue brightness, `0..=510` (`255` leaves the texel as it is): each channel
    /// becomes `min(value * bright / 255, 255)`. A picture brighter than `255` is drawn as two
    /// quads instead ([`Self::first_pass`], [`Self::excess_pass`]), so its blend applies to the
    /// capped brightness and the rest is added.
    pub bright: [u32; 3],
    /// Scales every texel's alpha by `opacity / 255`.
    pub opacity: u8,
    /// Command 150's blend.
    pub blend: BlendMode,
    /// Weights each texel's color by its alpha before the brightness
    /// ([`flag::PMA_TEX`]).
    pub premul: bool,
    /// A nearest axis quad reads the texel under each destination pixel's centre
    /// ([`flag::CENTRE`]) instead of at its corner.
    pub centre: bool,
}

impl Paint {
    /// Drawn as it is: full opacity, normal blending.
    pub const PLAIN: Self = Self {
        bright: [255; 3],
        opacity: u8::MAX,
        blend: BlendMode::Normal,
        premul: false,
        centre: false,
    };

    /// [`Self::PLAIN`] at `opacity`.
    #[must_use]
    pub const fn with_opacity(opacity: u8) -> Self {
        Self {
            opacity,
            ..Self::PLAIN
        }
    }

    /// A character's paint (`Texture::blit_rect_toned`): `opacity` and its tone `offsets` (`0`
    /// unchanged, each channel scaled by `(offset + 255) / 255`).
    #[must_use]
    pub fn toned(opacity: u8, offsets: [i32; 3]) -> Self {
        Self {
            bright: offsets.map(|offset| clamp_bright(i64::from(offset) + 255)),
            ..Self::with_opacity(opacity)
        }
    }

    /// A picture's paint: its color percentages (`100` unchanged), Command 290's tint added on
    /// the `0..=255` scale, its opacity and blend.
    #[must_use]
    pub fn picture(percent: [i32; 3], tint: [i32; 3], opacity: u8, blend: BlendMode) -> Self {
        let channel = |percent: i32, tint: i32| {
            clamp_bright(i64::from(percent.saturating_mul(255) / 100) + i64::from(tint))
        };
        Self {
            bright: [
                channel(percent[0], tint[0]),
                channel(percent[1], tint[1]),
                channel(percent[2], tint[2]),
            ],
            opacity,
            blend,
            premul: false,
            centre: false,
        }
    }

    /// This paint with every channel's brightness capped at 255: a picture's first pass, which
    /// keeps the paint's blend and opacity.
    #[must_use]
    pub fn first_pass(self) -> Self {
        Self {
            bright: self.bright.map(|channel| channel.min(255)),
            ..self
        }
    }

    /// A picture's second pass, drawn additively over the first: the brightness each channel has
    /// above 255, at the same opacity. `None` when no channel is brighter than 255.
    #[must_use]
    pub fn excess_pass(self) -> Option<Self> {
        let excess = self.bright.map(|channel| channel.saturating_sub(255));
        (excess != [0; 3]).then_some(Self {
            bright: excess,
            blend: BlendMode::Add,
            ..self
        })
    }

    /// This paint under the screen tone `offsets` as well (`0` unchanged): each channel's
    /// brightness scaled by `(offset + 255) / 255`, as `apply_screen_tone` darkens a pixel. The map
    /// passes only ever take darkening offsets here.
    #[must_use]
    pub fn toned_by(self, offsets: [i32; 3]) -> Self {
        let mut bright = self.bright;
        for (channel, offset) in bright.iter_mut().zip(offsets) {
            let factor = (i64::from(offset) + 255).max(0);
            *channel = clamp_bright(i64::from(*channel) * factor / 255);
        }
        Self { bright, ..self }
    }
}

fn clamp_bright(value: i64) -> u32 {
    u32::try_from(value.clamp(0, 510)).unwrap_or(0)
}

/// Where a quad lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// The axis-aligned box with its top-left at `at` and `size` pixels, the cell stretched over
    /// it (nearest: column `i` reads cell column `i * cell_w / w`, as the CPU's stretch), read
    /// back to front on the axes `flip` names.
    Axis {
        /// Top-left corner in target pixels.
        at: (i32, i32),
        /// Width and height in target pixels.
        size: (u32, u32),
        /// Mirrors on the width and height axes.
        flip: (bool, bool),
    },
    /// Four corners (top-left, top-right, bottom-left, bottom-right) in target pixels, the cell
    /// mapped affinely on the triangles top-left / top-right / bottom-right and top-left /
    /// bottom-right / bottom-left. With `clip`, pixels whose center maps outside the cell draw
    /// nothing (a rotated picture); without it the texel is clamped to the cell (a free-transform
    /// picture).
    Affine {
        /// The corners.
        corners: [(f32, f32); 4],
        /// Whether pixels mapping outside the cell are dropped.
        clip: bool,
    },
    /// [`Self::Axis`] in fractional target pixels, for frames drawn at the display's resolution:
    /// a pixel is drawn when its center lies in the box, and takes the texel under that center.
    FloatAxis {
        /// Top-left corner in target pixels.
        at: (f32, f32),
        /// Width and height in target pixels.
        size: (f32, f32),
        /// Mirrors on the width and height axes.
        flip: (bool, bool),
    },
}

/// Where quads given in game pixels land on a target at the display's resolution
/// ([`DrawList::placed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadPlacement {
    /// Target pixels per game pixel, on each axis.
    pub scale: (f32, f32),
    /// Added to every position before it is scaled, in game pixels.
    pub shift: (f32, f32),
    /// Whether quads that read the nearest texel read [`Filter::SharpBilinear`] instead, so that
    /// a fractional scale draws every texel as wide as its neighbors.
    pub smooth: bool,
}

/// `value` on the grid of 1/256 of a pixel. Both the difference of two such positions and its sum
/// with the first are then exact, so boxes that share an edge share it to the last bit and leave
/// no gap.
fn snap(value: f32) -> f32 {
    (value * 256.0).round() / 256.0
}

impl QuadPlacement {
    /// The box from `min` to `max`, both in game pixels, as a [`Shape::FloatAxis`].
    #[must_use]
    pub fn float_axis(&self, min: (f32, f32), max: (f32, f32), flip: (bool, bool)) -> Shape {
        let (left, top) = self.point(min);
        let (right, bottom) = self.point(max);
        Shape::FloatAxis {
            at: (left, top),
            size: (right - left, bottom - top),
            flip,
        }
    }

    fn point(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (
            snap((x + self.shift.0) * self.scale.0),
            snap((y + self.shift.1) * self.scale.1),
        )
    }

    /// `quad`, given in game pixels, where it lands on the target.
    fn place(&self, quad: Quad) -> Quad {
        #[expect(
            clippy::cast_precision_loss,
            reason = "frame coordinates are small and exact in f32"
        )]
        let shape = match quad.shape {
            Shape::Axis { at, size, flip } => {
                let min = (at.0 as f32, at.1 as f32);
                let max = (min.0 + size.0 as f32, min.1 + size.1 as f32);
                self.float_axis(min, max, flip)
            }
            Shape::Affine { corners, clip } => Shape::Affine {
                corners: corners.map(|corner| self.point(corner)),
                clip,
            },
            Shape::FloatAxis { at, size, flip } => {
                self.float_axis(at, (at.0 + size.0, at.1 + size.1), flip)
            }
        };
        let filter = match quad.filter {
            Filter::Nearest if self.smooth && quad.band.is_some() => Filter::SharpBilinearToned,
            Filter::Nearest if self.smooth => Filter::SharpBilinear,
            other => other,
        };
        Quad {
            shape,
            filter,
            ..quad
        }
    }
}

/// How a stretched axis quad is sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// The nearest texel.
    #[default]
    Nearest,
    /// Alpha-weighted bilinear taps clamped to the cell (`DxLib`'s `DX_DRAWMODE_BILINEAR`).
    Bilinear,
    /// [`Self::Bilinear`] of the cell already painted: each tap brightened and its alpha scaled
    /// before the mix, as the CPU stretches an image it drew with the paint (a character under a
    /// map zoom-out). Above 255 brightness clamps, so the order matters.
    BilinearToned,
    /// Each texel a flat block whose edges blend across one target pixel, never past the cell:
    /// even texel widths under a fractional scale without the blur of [`Self::Bilinear`]. Only
    /// [`Shape::FloatAxis`] quads are sampled this way.
    SharpBilinear,
    /// [`Self::SharpBilinear`] of the cell already painted, as [`Self::BilinearToned`].
    SharpBilinearToned,
}

/// One textured quad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// The texture read.
    pub texture: TexRef,
    /// The cell of the texture drawn (texels past the texture read as transparent).
    pub cell: Rect,
    /// Where it lands.
    pub shape: Shape,
    /// How axis quads are sampled (affine quads always take the nearest texel).
    pub filter: Filter,
    /// How its texels reach the target.
    pub paint: Paint,
    /// For a mask texture: the color its coverage paints.
    pub mask_color: [u8; 3],
    /// The cell's bottom rows drawn at another opacity, if any.
    pub band: Option<RowBand>,
}

/// The rows of a quad's cell from `from_row` (cell-local) on, drawn at `opacity` instead of the
/// paint's: a character's half see-through feet on a square tile. Each texel is painted as it is
/// read (as with [`Filter::BilinearToned`]), so a stretch of the cell mixes the two opacities as
/// the CPU's image of the character holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowBand {
    /// The band's first cell row.
    pub from_row: u32,
    /// Its opacity.
    pub opacity: u8,
}

/// A frame captured in VRAM by [`Effect::Capture`] (a transition's frozen frame, `<SCREENSHOT>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaptureSlot(pub u8);

/// A full-screen pass over everything drawn so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Command 151's screen tone: each channel scaled by `(offset + 255) / 255`, clamped
    /// (`apply_screen_tone`).
    Tone([i32; 3]),
    /// A screen flash of `color` at `alpha` (`apply_screen_flash`).
    Flash {
        /// The flash color.
        color: [u8; 3],
        /// Its strength.
        alpha: u8,
    },
    /// Copies the target into `slot`, in VRAM (no readback).
    Capture(CaptureSlot),
    /// A plain transition: the frame captured in `frozen` over the target at `alpha`
    /// (`apply_transition`).
    Transition {
        /// The frozen frame.
        frozen: CaptureSlot,
        /// Its weight.
        alpha: u8,
    },
    /// A rule-image wipe (Command 160): the frozen frame shows where the rule's threshold is
    /// above the border `255 - alpha` (`apply_rule_transition`). `rule` is a mask texture of the
    /// rule's per-pixel values ([`rule_mask`]).
    RuleTransition {
        /// The frozen frame.
        frozen: CaptureSlot,
        /// The rule mask.
        rule: TexRef,
        /// The transition's progress.
        alpha: u8,
    },
    /// Enlarges what the target's top-left `1 / factor` holds by a whole `factor`, nearest
    /// (`FrameBuffer::upscale_into`): the scene drawn at the game's resolution becomes the
    /// presentation the windows are drawn on at a larger UI scale.
    Upscale(u32),
    /// Copies the frame captured in `slot` into the target with its top-left at `at` (negative:
    /// the part of the capture from `-at` on at the target's corner), replacing what the target
    /// holds there (`FrameBuffer::copy_from`): "Extend Map" puts the game's frame into the middle
    /// of the wide scene, and cuts the game's frame from it. Nothing when the slot holds no frame.
    Paste {
        /// The capture copied.
        slot: CaptureSlot,
        /// Where its top-left lands on the target.
        at: (i32, i32),
    },
}

/// One step of a [`DrawList`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    /// Draw a quad.
    Quad(Quad),
    /// Run an effect.
    Effect(Effect),
}

/// A frame for the GPU: a clear color, the textures, and the commands in painter order.
#[derive(Debug, Clone)]
pub struct DrawList<'a> {
    clear: Color,
    textures: Vec<TextureEntry<'a>>,
    by_key: HashMap<TextureKey, TexRef>,
    commands: Vec<Command>,
    /// The placement [`Self::placed`] was given.
    placement: Option<QuadPlacement>,
    /// Applied to each quad as it is appended: [`Self::placement`], or what
    /// [`Self::place_picture`] made of it for the picture being drawn.
    current: Option<QuadPlacement>,
}

impl<'a> DrawList<'a> {
    /// An empty frame cleared to `clear`.
    #[must_use]
    pub fn new(clear: Color) -> Self {
        Self {
            clear,
            textures: Vec::new(),
            by_key: HashMap::new(),
            commands: Vec::new(),
            placement: None,
            current: None,
        }
    }

    /// Runs `draw` with every quad it appends taken to be in game pixels and put on the target
    /// by `placement` (`None` leaves them as they are). Effects cover the whole target either way.
    pub fn placed<R>(
        &mut self,
        placement: Option<QuadPlacement>,
        draw: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = (self.placement, self.current);
        (self.placement, self.current) = (placement, placement);
        let result = draw(self);
        (self.placement, self.current) = outer;
        result
    }

    /// Inside [`Self::placed`], narrows the placement to the picture drawn next: only one that
    /// `moves` with the map takes the shift, and one drawn pixel `exact` keeps the nearest texel
    /// unless it is shifted. Outside [`Self::placed`] it does nothing.
    pub(crate) fn place_picture(&mut self, moves: bool, nearest: bool, exact: bool) {
        self.current = self.placement.map(|placement| {
            let shift = if moves { placement.shift } else { (0.0, 0.0) };
            QuadPlacement {
                shift,
                smooth: placement.smooth && !nearest && !(exact && shift == (0.0, 0.0)),
                ..placement
            }
        });
    }

    /// The clear color.
    #[must_use]
    pub const fn clear_color(&self) -> Color {
        self.clear
    }

    /// The registered textures, by [`TexRef`].
    #[must_use]
    pub fn textures(&self) -> &[TextureEntry<'a>] {
        &self.textures
    }

    /// The commands in painter order.
    #[must_use]
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// The texture of `texref`.
    #[must_use]
    pub fn texture_entry(&self, texref: TexRef) -> Option<&TextureEntry<'a>> {
        self.textures.get(texref.0 as usize)
    }

    /// Registers `source` under `key` (once per key) and returns its reference.
    pub fn register(&mut self, key: TextureKey, source: Source<'a>) -> TexRef {
        self.register_revision((key, 0), source)
    }

    fn register_revision(
        &mut self,
        (key, revision): (TextureKey, u64),
        source: Source<'a>,
    ) -> TexRef {
        if let Some(&texref) = self.by_key.get(&key) {
            return texref;
        }
        let texref = TexRef(u32::try_from(self.textures.len()).unwrap_or(u32::MAX));
        self.textures.push(TextureEntry {
            key,
            source,
            revision,
        });
        self.by_key.insert(key, texref);
        texref
    }

    /// Registers `texture` under `key`.
    pub fn texture(&mut self, key: TextureKey, texture: &'a Texture) -> TexRef {
        let size = (texture.width, texture.height);
        let revision = texture.stream_frame().map_or(0, |(_, revision)| revision);
        self.register_revision(
            (key, revision),
            Source::Rgba {
                size,
                pixels: &texture.pixels,
            },
        )
    }

    /// Registers the planar picture `frame` as what its stream shows: any texture of that stream
    /// registered afterwards is drawn from these planes, its own pixels unread. So it goes in
    /// before the quads that draw the stream; the texture they are given must be of the frame's
    /// size. `None` for a frame no [`TextureStream`](crate::TextureStream) stamped.
    pub fn planar(&mut self, frame: &'a YuvFrame) -> Option<TexRef> {
        let (stream, revision) = frame.stream?;
        Some(self.register_revision(
            (TextureKey::of_stream(stream), revision),
            Source::Yuv420 {
                size: frame.size(),
                planes: frame.planes(),
            },
        ))
    }

    /// Registers `texture` keyed by its content ([`TextureKey::of_texture`]).
    pub fn texture_by_content(&mut self, texture: &'a Texture) -> TexRef {
        self.texture(TextureKey::of_texture(texture), texture)
    }

    /// Registers a CPU-drawn layer (a message window, the HUD) under `key`.
    pub fn frame(&mut self, key: TextureKey, frame: &'a FrameBuffer) -> TexRef {
        self.register(
            key,
            Source::Rgba {
                size: (frame.width, frame.height),
                pixels: &frame.pixels,
            },
        )
    }

    /// Registers a single-channel mask of `size` under `key`.
    pub fn mask(&mut self, key: TextureKey, size: (u32, u32), bytes: &'a [u8]) -> TexRef {
        self.register(key, Source::Mask { size, bytes })
    }

    /// Appends `quad`, unless it cannot draw anything.
    pub fn push(&mut self, quad: Quad) {
        let quad = self.current.map_or(quad, |placement| placement.place(quad));
        let empty_shape = match quad.shape {
            Shape::Axis { size, .. } => size.0 == 0 || size.1 == 0,
            Shape::Affine { .. } => false,
            Shape::FloatAxis { size, .. } => size.0 <= 0.0 || size.1 <= 0.0,
        };
        if quad.paint.opacity == 0 || quad.cell.width == 0 || quad.cell.height == 0 || empty_shape {
            return;
        }
        self.commands.push(Command::Quad(quad));
    }

    /// Draws the `src` region of `texture` 1:1 with its top-left at `at`.
    pub fn blit(&mut self, texture: TexRef, src: Rect, at: (i32, i32), paint: Paint) {
        self.stretch(texture, src, at, (src.width, src.height), paint);
    }

    /// Draws the `src` region of `texture` stretched (nearest) over `size` pixels from `at`.
    pub fn stretch(
        &mut self,
        texture: TexRef,
        src: Rect,
        at: (i32, i32),
        size: (u32, u32),
        paint: Paint,
    ) {
        self.push(Quad {
            texture,
            cell: src,
            shape: Shape::Axis {
                at,
                size,
                flip: (false, false),
            },
            filter: Filter::Nearest,
            paint,
            mask_color: [0; 3],
            band: None,
        });
    }

    /// Appends `effect`.
    pub fn effect(&mut self, effect: Effect) {
        self.commands.push(Command::Effect(effect));
    }

    /// Whether drawing the frame stores into a capture slot ([`Effect::Capture`]): such a frame
    /// does more than fill the target, so it is drawn even when the target already shows it.
    #[must_use]
    pub fn writes_capture(&self) -> bool {
        self.commands
            .iter()
            .any(|command| matches!(command, Command::Effect(Effect::Capture(_))))
    }

    /// A 128-bit hash of everything that decides the pixels of this frame on a `size` target:
    /// the size, the clear color, each command in order, and for each texture a command reads its
    /// [`TextureKey`], format, size and revision (which stand for its pixels, as they do for the
    /// atlas).
    ///
    /// Frames with the same hash are the same frame, barring a 128-bit collision. What a capture
    /// slot holds is not part of it (a command names the slot by number): whoever compares
    /// hashes must forget the old one when a slot changes.
    #[must_use]
    pub fn fingerprint(&self, size: (u32, u32)) -> u128 {
        let mut print = Fingerprint::new();
        print.word(pair(size.0, size.1));
        print.word(u64::from(self.clear.to_u32_rgba()));
        print.word(self.commands.len() as u64);
        for command in &self.commands {
            match *command {
                Command::Quad(quad) => {
                    print.word(1);
                    self.print_quad(&mut print, quad);
                }
                Command::Effect(effect) => {
                    print.word(2);
                    self.print_effect(&mut print, effect);
                }
            }
        }
        print.0
    }

    fn print_texture(&self, print: &mut Fingerprint, texref: TexRef) {
        let Some(&TextureEntry {
            key,
            source,
            revision,
        }) = self.texture_entry(texref)
        else {
            print.word(u64::MAX);
            return;
        };
        let (format, (width, height)) = match source {
            Source::Rgba { size, .. } => (1, size),
            Source::Mask { size, .. } => (2, size),
            Source::Yuv420 { size, .. } => (3, size),
        };
        print.word(format);
        print.word(key.0);
        print.word(revision);
        print.word(pair(width, height));
    }

    // Every type here is taken apart field by field, so that a new field cannot be left out.
    fn print_quad(&self, print: &mut Fingerprint, quad: Quad) {
        let Quad {
            texture,
            cell:
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
            shape,
            filter,
            paint:
                Paint {
                    bright: [red, green, blue],
                    opacity,
                    blend,
                    ..
                },
            mask_color: [mask_red, mask_green, mask_blue],
            band,
        } = quad;
        self.print_texture(print, texture);
        print.word(pair(x, y));
        print.word(pair(width, height));
        match shape {
            Shape::Axis { at, size, flip } => {
                print.word(u64::from(flip.0) | u64::from(flip.1) << 1);
                print.word(signed_pair(at));
                print.word(pair(size.0, size.1));
            }
            Shape::Affine { corners, clip } => {
                print.word(4 | u64::from(clip));
                for (x, y) in corners {
                    print.word(pair(x.to_bits(), y.to_bits()));
                }
            }
            Shape::FloatAxis { at, size, flip } => {
                print.word(8 | u64::from(flip.0) | u64::from(flip.1) << 1);
                // Adding 0.0 turns -0.0, which draws the same, into 0.0.
                for (x, y) in [at, size] {
                    print.word(pair((x + 0.0).to_bits(), (y + 0.0).to_bits()));
                }
            }
        }
        print.word(pair(filter as u32, blend as u32));
        print.word(pair(red, green));
        print.word(pair(blue, u32::from(opacity)));
        print.word(u64::from(u32::from_le_bytes([
            mask_red, mask_green, mask_blue, 0,
        ])));
        print.word(band.map_or(0, |RowBand { from_row, opacity }| {
            1 << 63 | u64::from(from_row) << 8 | u64::from(opacity)
        }));
    }

    fn print_effect(&self, print: &mut Fingerprint, effect: Effect) {
        match effect {
            Effect::Tone([red, green, blue]) => {
                print.word(1);
                print.word(signed_pair((red, green)));
                print.word(signed_pair((blue, 0)));
            }
            Effect::Flash {
                color: [red, green, blue],
                alpha,
            } => {
                print.word(2);
                print.word(u64::from(u32::from_le_bytes([red, green, blue, alpha])));
            }
            Effect::Capture(CaptureSlot(slot)) => {
                print.word(3);
                print.word(u64::from(slot));
            }
            Effect::Transition {
                frozen: CaptureSlot(slot),
                alpha,
            } => {
                print.word(4);
                print.word(pair(u32::from(slot), u32::from(alpha)));
            }
            Effect::RuleTransition {
                frozen: CaptureSlot(slot),
                rule,
                alpha,
            } => {
                print.word(5);
                print.word(pair(u32::from(slot), u32::from(alpha)));
                self.print_texture(print, rule);
            }
            Effect::Upscale(factor) => {
                print.word(6);
                print.word(u64::from(factor));
            }
            Effect::Paste {
                slot: CaptureSlot(slot),
                at,
            } => {
                print.word(7);
                print.word(u64::from(slot));
                print.word(signed_pair(at));
            }
        }
    }
}

/// The running hash of [`DrawList::fingerprint`]: one 128-bit multiply and fold per word. A step
/// is a bijection of the state for a given word and of the word for a given state, so two streams
/// of equal length that differ in one word never hash alike.
struct Fingerprint(u128);

impl Fingerprint {
    const fn new() -> Self {
        Self(0x6C62_272E_07BB_0142_62B8_2175_6295_C58D)
    }

    const fn word(&mut self, word: u64) {
        let mixed = (self.0 ^ word as u128).wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835);
        self.0 = mixed ^ (mixed >> 67);
    }
}

const fn pair(low: u32, high: u32) -> u64 {
    low as u64 | (high as u64) << 32
}

const fn signed_pair((low, high): (i32, i32)) -> u64 {
    pair(low.cast_unsigned(), high.cast_unsigned())
}

/// The per-pixel values of a transition rule image, as `apply_rule_transition` reads them: the
/// mean of red, green and blue.
#[must_use]
pub fn rule_mask(rule: &Texture) -> Vec<u8> {
    rule.pixels
        .iter()
        .map(|pixel| {
            let sum = u32::from(pixel.r) + u32::from(pixel.g) + u32::from(pixel.b);
            u8::try_from(sum / 3).unwrap_or(u8::MAX)
        })
        .collect()
}

/// A texture a draw call binds: an atlas page or a standalone texture, of the color (RGBA) or the
/// mask (single-channel) atlas, or the planes of a planar picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binding {
    /// Atlas page `n`.
    Page(u32),
    /// Standalone texture `n`.
    Standalone(u32),
    /// The three planes of planar picture `n` (bound as color), drawn by pipelines of its own.
    Planar(u32),
}

/// A quad resolved against the atlases: what it binds and the instance the shader reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedQuad {
    /// The color texture it reads; `None` for a mask quad (any color texture may be bound).
    pub color: Option<Binding>,
    /// The mask texture it reads; `None` for a color quad.
    pub mask: Option<Binding>,
    /// The instance.
    pub instance: QuadInstance,
    /// Its blend.
    pub blend: BlendMode,
}

/// One step of a planned frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// One instanced draw call: `instances` of the instance buffer, with `color` and `mask`
    /// bound (`None`: no quad of the call reads it, any texture will do) and `blend`.
    Draw {
        /// The color texture bound.
        color: Option<Binding>,
        /// The mask texture bound.
        mask: Option<Binding>,
        /// The pipeline's blend.
        blend: BlendMode,
        /// The instances drawn.
        instances: Range<u32>,
    },
    /// The effect at this index of [`DrawList::commands`].
    Effect(usize),
}

/// Groups the frame into draw calls: consecutive quads sharing a blend and compatible textures (a
/// mask quad does not care which color texture is bound, nor a color quad which mask; a planar
/// picture's quads only join each other) become one
/// instanced draw; effects split the frame. `resolve` gives a quad's bindings and instance, or
/// `None` for a quad the atlas could not place (skipped). Returns the steps and the instances in
/// draw order.
pub fn plan(
    commands: &[Command],
    mut resolve: impl FnMut(&Quad) -> Option<ResolvedQuad>,
) -> (Vec<Step>, Vec<QuadInstance>) {
    let mut steps = Vec::new();
    let mut instances: Vec<QuadInstance> = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        match command {
            Command::Effect(_) => steps.push(Step::Effect(index)),
            Command::Quad(quad) => {
                let Some(resolved) = resolve(quad) else {
                    continue;
                };
                let at = u32::try_from(instances.len()).unwrap_or(u32::MAX);
                instances.push(resolved.instance);
                extend_or_start(&mut steps, resolved, at);
            }
        }
    }
    (steps, instances)
}

/// Whether a draw call binding `bound` can serve a quad wanting `wanted`, and what it binds then.
fn merged(bound: Option<Binding>, wanted: Option<Binding>) -> Option<Option<Binding>> {
    match (bound, wanted) {
        // A planar picture is drawn by another pipeline: nothing else joins its call, even a
        // mask quad that binds no color.
        (Some(Binding::Planar(a)), Some(Binding::Planar(b))) => (a == b).then_some(bound),
        (Some(Binding::Planar(_)), _) | (_, Some(Binding::Planar(_))) => None,
        (_, None) => Some(bound),
        (None, Some(_)) => Some(wanted),
        (Some(a), Some(b)) => (a == b).then_some(bound),
    }
}

fn extend_or_start(steps: &mut Vec<Step>, resolved: ResolvedQuad, at: u32) {
    if let Some(Step::Draw {
        color,
        mask,
        blend,
        instances,
    }) = steps.last_mut()
        && *blend == resolved.blend
        && let (Some(new_color), Some(new_mask)) =
            (merged(*color, resolved.color), merged(*mask, resolved.mask))
    {
        *color = new_color;
        *mask = new_mask;
        instances.end = at + 1;
        return;
    }
    steps.push(Step::Draw {
        color: resolved.color,
        mask: resolved.mask,
        blend: resolved.blend,
        instances: at..at + 1,
    });
}

/// The instance of `quad` whose texture lies at `origin` on page `layer` (`mask` for a mask
/// texture of `size`).
#[must_use]
pub fn instance(
    quad: &Quad,
    (origin, size): ((u32, u32), (u32, u32)),
    layer: u32,
    mask: bool,
) -> QuadInstance {
    let mut bits = 0;
    let (corners_top, corners_bottom, dest) = match quad.shape {
        Shape::Axis { at, size, flip } => {
            bits |= if flip.0 { flag::FLIP_X } else { 0 };
            bits |= if flip.1 { flag::FLIP_Y } else { 0 };
            bits |= u32::from(quad.paint.centre) * flag::CENTRE;
            if matches!(quad.filter, Filter::Bilinear | Filter::BilinearToned)
                && size != (quad.cell.width, quad.cell.height)
            {
                bits |= flag::BILINEAR;
            }
            let dim = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
            ([0.0; 4], [0.0; 4], [at.0, at.1, dim(size.0), dim(size.1)])
        }
        Shape::Affine { corners, clip } => {
            bits |= flag::AFFINE | if clip { flag::CLIP_UV } else { 0 };
            let [tl, tr, bl, br] = corners;
            ([tl.0, tl.1, tr.0, tr.1], [bl.0, bl.1, br.0, br.1], [0; 4])
        }
        Shape::FloatAxis { at, size, flip } => {
            bits |= flag::FLOAT_AXIS;
            bits |= if flip.0 { flag::FLIP_X } else { 0 };
            bits |= if flip.1 { flag::FLIP_Y } else { 0 };
            // Even a box as large as its cell is filtered: it may lie between pixels, where the
            // nearest texel would step a whole texel at a time.
            bits |= match quad.filter {
                Filter::Nearest => 0,
                Filter::Bilinear | Filter::BilinearToned => flag::BILINEAR,
                Filter::SharpBilinear | Filter::SharpBilinearToned => flag::SHARP_BILINEAR,
            };
            ([at.0, at.1, size.0, size.1], [0.0; 4], [0; 4])
        }
    };
    let toned = matches!(
        quad.filter,
        Filter::BilinearToned | Filter::SharpBilinearToned
    );
    if !matches!(quad.shape, Shape::Affine { .. }) && (toned || quad.band.is_some()) {
        bits |= flag::PRE_TONE;
    }
    if mask {
        bits |= flag::MASK;
    }
    bits |= u32::from(quad.paint.premul) * flag::PMA_TEX;
    let [r, g, b] = quad.mask_color;
    let band = quad.band.map_or(0, |band| {
        bits |= flag::BANDED;
        band.from_row.min(0x00FF_FFFF) << 8 | u32::from(band.opacity)
    });
    let paint = quad.paint;
    QuadInstance {
        corners_top,
        corners_bottom,
        dest,
        cell: [quad.cell.x, quad.cell.y, quad.cell.width, quad.cell.height],
        texture: [origin.0, origin.1, size.0, size.1],
        paint: [
            paint.bright[0],
            paint.bright[1],
            paint.bright[2],
            u32::from(paint.opacity),
        ],
        flags: [
            bits,
            layer,
            u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
            band,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(texture: u32, blend: BlendMode) -> Quad {
        Quad {
            texture: TexRef(texture),
            cell: Rect::new(0, 0, 4, 4),
            shape: Shape::Axis {
                at: (0, 0),
                size: (4, 4),
                flip: (false, false),
            },
            filter: Filter::Nearest,
            paint: Paint {
                blend,
                ..Paint::PLAIN
            },
            mask_color: [0; 3],
            band: None,
        }
    }

    fn resolved(color: Option<Binding>, mask: Option<Binding>, blend: BlendMode) -> ResolvedQuad {
        ResolvedQuad {
            color,
            mask,
            instance: QuadInstance::default(),
            blend,
        }
    }

    #[test]
    fn paints_follow_the_cpu_brightness_rules() {
        assert_eq!(Paint::toned(200, [0; 3]), Paint::with_opacity(200));
        assert_eq!(Paint::toned(255, [-300, 255, 400]).bright, [0, 510, 510]);
        let picture = Paint::picture([100, 0, 200], [0, 30, 0], 128, BlendMode::Add);
        assert_eq!(picture.bright, [255, 30, 510]);
        assert_eq!(picture.blend, BlendMode::Add);
    }

    #[test]
    fn plans_merge_runs_and_split_at_effects_blends_and_bindings() {
        let commands = vec![
            Command::Quad(quad(9, BlendMode::Normal)), // a mask first: no color bound yet
            Command::Quad(quad(0, BlendMode::Normal)),
            Command::Quad(quad(1, BlendMode::Normal)),
            Command::Quad(quad(9, BlendMode::Normal)),
            Command::Quad(quad(2, BlendMode::Normal)), // standalone: new call
            Command::Quad(quad(8, BlendMode::Normal)), // a mask: joins, binding its page
            Command::Quad(quad(3, BlendMode::Add)),
            Command::Effect(Effect::Tone([1, 2, 3])),
            Command::Quad(quad(7, BlendMode::Add)), // unplaced: skipped
            Command::Quad(quad(0, BlendMode::Add)),
        ];
        let page = Some(Binding::Page(0));
        let (steps, instances) = plan(&commands, |quad| {
            let blend = quad.paint.blend;
            match quad.texture.0 {
                0 | 1 | 3 => Some(resolved(page, None, blend)),
                2 => Some(resolved(Some(Binding::Standalone(0)), None, blend)),
                8 => Some(resolved(None, Some(Binding::Page(1)), blend)),
                9 => Some(resolved(None, page, blend)),
                _ => None,
            }
        });
        assert_eq!(instances.len(), 8);
        let draw = |color, mask, blend, instances| Step::Draw {
            color,
            mask,
            blend,
            instances,
        };
        assert_eq!(
            steps,
            vec![
                draw(page, page, BlendMode::Normal, 0..4),
                draw(
                    Some(Binding::Standalone(0)),
                    Some(Binding::Page(1)),
                    BlendMode::Normal,
                    4..6
                ),
                draw(page, None, BlendMode::Add, 6..7),
                Step::Effect(7),
                draw(page, None, BlendMode::Add, 7..8),
            ]
        );
    }

    #[test]
    fn planar_quads_only_join_the_quads_of_the_same_planes() {
        let commands: Vec<Command> = [0, 0, 1, 2, 0, 3]
            .into_iter()
            .map(|texture| Command::Quad(quad(texture, BlendMode::Normal)))
            .collect();
        let planar = Some(Binding::Planar(0));
        let (steps, _) = plan(&commands, |quad| {
            let blend = BlendMode::Normal;
            Some(match quad.texture.0 {
                0 => resolved(planar, None, blend),
                1 => resolved(None, Some(Binding::Page(0)), blend),
                2 => resolved(Some(Binding::Page(0)), None, blend),
                _ => resolved(Some(Binding::Planar(1)), None, blend),
            })
        });
        let bound: Vec<_> = steps
            .iter()
            .map(|step| match step {
                Step::Draw { color, mask, .. } => (*color, *mask),
                Step::Effect(_) => unreachable!("no effect"),
            })
            .collect();
        let page = Some(Binding::Page(0));
        assert_eq!(
            bound,
            [
                (planar, None),
                (page, page),
                (planar, None),
                (Some(Binding::Planar(1)), None),
            ]
        );
    }

    #[test]
    fn a_planar_frame_stands_for_the_textures_of_its_stream() {
        let mut stream = crate::TextureStream::new();
        let mut frame = YuvFrame::from_packed(2, 2, vec![128; 6]).unwrap();
        let unstamped = YuvFrame::from_packed(2, 2, vec![128; 6]).unwrap();
        stream.stamp_yuv(&mut frame);
        let mut stale = Texture::from_rgba(2, 2, vec![Color::BLACK; 4]).unwrap();
        stream.stamp(&mut stale);
        let mut list = DrawList::new(Color::BLACK);
        assert_eq!(list.planar(&unstamped), None);
        let planes = list.planar(&frame).unwrap();
        let key = crate::gpu::KeyCache::new().key(&stale);
        assert_eq!(list.texture(key, &stale), planes);
        assert!(matches!(
            list.textures()[0].source,
            Source::Yuv420 { size: (2, 2), .. }
        ));
        assert_eq!(list.textures().len(), 1);
    }

    #[test]
    fn empty_quads_are_dropped_and_textures_registered_once() {
        let texture = Texture::from_rgba(1, 1, vec![Color::WHITE]).unwrap();
        let mut list = DrawList::new(Color::BLACK);
        let a = list.texture_by_content(&texture);
        let b = list.texture_by_content(&texture);
        assert_eq!(a, b);
        assert_eq!(list.textures().len(), 1);
        list.blit(a, Rect::new(0, 0, 0, 1), (0, 0), Paint::PLAIN);
        list.blit(a, Rect::new(0, 0, 1, 1), (0, 0), Paint::with_opacity(0));
        list.stretch(a, Rect::new(0, 0, 1, 1), (0, 0), (0, 3), Paint::PLAIN);
        assert!(list.commands().is_empty());
        list.blit(a, Rect::new(0, 0, 1, 1), (2, 3), Paint::PLAIN);
        assert_eq!(list.commands().len(), 1);
    }

    #[test]
    fn instances_carry_the_shape_flags_and_paint() {
        let mut q = quad(0, BlendMode::Normal);
        q.shape = Shape::Axis {
            at: (-3, 5),
            size: (8, 2),
            flip: (true, false),
        };
        q.filter = Filter::Bilinear;
        q.paint = Paint::toned(77, [0, -255, 255]);
        q.mask_color = [0x12, 0x34, 0x56];
        let i = instance(&q, ((100, 200), (16, 8)), 3, true);
        assert_eq!(i.dest, [-3, 5, 8, 2]);
        assert_eq!(i.texture, [100, 200, 16, 8]);
        assert_eq!(i.paint, [255, 0, 510, 77]);
        assert_eq!(
            i.flags,
            [flag::FLIP_X | flag::BILINEAR | flag::MASK, 3, 0x12_3456, 0]
        );
        // A bilinear quad drawn 1:1 is a plain copy.
        q.shape = Shape::Axis {
            at: (0, 0),
            size: (4, 4),
            flip: (false, false),
        };
        assert_eq!(instance(&q, ((0, 0), (4, 4)), 0, false).flags[0], 0);
        q.shape = Shape::Affine {
            corners: [(0.0, 1.0), (2.0, 3.0), (4.0, 5.0), (6.0, 7.0)],
            clip: true,
        };
        let i = instance(&q, ((0, 0), (4, 4)), 0, false);
        assert_eq!(i.flags[0], flag::AFFINE | flag::CLIP_UV);
        assert_eq!(i.corners_top, [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(i.corners_bottom, [4.0, 5.0, 6.0, 7.0]);
    }

    type QuadChange = fn(&mut Quad);

    /// A frame of one quad, one effect and a rule wipe over the given textures.
    fn printed<'a>(texture: &'a Texture, rule: &'a [u8]) -> DrawList<'a> {
        let mut list = DrawList::new(Color::BLACK);
        let drawn = list.texture(TextureKey(7), texture);
        let rule = list.mask(TextureKey(8), (2, 2), rule);
        list.push(Quad {
            texture: drawn,
            ..quad(0, BlendMode::Normal)
        });
        list.effect(Effect::Tone([1, 2, 3]));
        list.effect(Effect::RuleTransition {
            frozen: CaptureSlot(0),
            rule,
            alpha: 9,
        });
        list
    }

    #[test]
    fn the_fingerprint_follows_every_input_of_the_pixels() {
        let texture = Texture::from_rgba(4, 4, vec![Color::WHITE; 16]).unwrap();
        let bytes = [0, 1, 2, 3];
        let base = printed(&texture, &bytes);
        let size = (320, 240);
        let print = base.fingerprint(size);
        assert_eq!(printed(&texture, &bytes).fingerprint(size), print);
        assert_ne!(base.fingerprint((240, 320)), print, "target size");
        assert_ne!(base.fingerprint((320, 241)), print, "target size");

        let mut seen = vec![print];
        let mut differs = |what: &str, change: &dyn Fn(&mut DrawList<'_>)| {
            let mut list = base.clone();
            change(&mut list);
            let changed = list.fingerprint(size);
            assert!(!seen.contains(&changed), "{what}");
            seen.push(changed);
        };
        let quads: [(&str, QuadChange); 17] = [
            ("cell origin", |q| q.cell.x = 1),
            ("cell size", |q| q.cell.height = 3),
            ("filter", |q| q.filter = Filter::Bilinear),
            ("toned filter", |q| q.filter = Filter::BilinearToned),
            ("tint", |q| q.paint.bright[2] = 254),
            ("opacity", |q| q.paint.opacity = 254),
            ("blend", |q| q.paint.blend = BlendMode::Add),
            ("mask color", |q| q.mask_color[1] = 1),
            ("band", |q| {
                q.band = Some(RowBand {
                    from_row: 0,
                    opacity: 0,
                });
            }),
            ("position", |q| {
                q.shape = Shape::Axis {
                    at: (-1, 0),
                    size: (4, 4),
                    flip: (false, false),
                };
            }),
            ("stretch", |q| {
                q.shape = Shape::Axis {
                    at: (0, 0),
                    size: (4, 5),
                    flip: (false, false),
                };
            }),
            ("flip x", |q| {
                q.shape = Shape::Axis {
                    at: (0, 0),
                    size: (4, 4),
                    flip: (true, false),
                };
            }),
            ("flip y", |q| {
                q.shape = Shape::Axis {
                    at: (0, 0),
                    size: (4, 4),
                    flip: (false, true),
                };
            }),
            ("affine", |q| {
                q.shape = Shape::Affine {
                    corners: [(0.0, 0.0); 4],
                    clip: false,
                };
            }),
            ("corner", |q| {
                q.shape = Shape::Affine {
                    corners: [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.5)],
                    clip: false,
                };
            }),
            ("clip", |q| {
                q.shape = Shape::Affine {
                    corners: [(0.0, 0.0); 4],
                    clip: true,
                };
            }),
            ("missing texture", |q| q.texture = TexRef(99)),
        ];
        for (what, change) in quads {
            differs(what, &|list| {
                let Command::Quad(quad) = &mut list.commands[0] else {
                    panic!("the quad comes first");
                };
                change(quad);
            });
        }
        for (what, effect) in [
            ("tone", Effect::Tone([1, 2, 4])),
            (
                "flash",
                Effect::Flash {
                    color: [1, 2, 3],
                    alpha: 0,
                },
            ),
            ("capture", Effect::Capture(CaptureSlot(0))),
            (
                "transition",
                Effect::Transition {
                    frozen: CaptureSlot(0),
                    alpha: 9,
                },
            ),
            ("upscale", Effect::Upscale(2)),
            (
                "paste",
                Effect::Paste {
                    slot: CaptureSlot(0),
                    at: (0, 0),
                },
            ),
            (
                "paste position",
                Effect::Paste {
                    slot: CaptureSlot(0),
                    at: (0, -1),
                },
            ),
        ] {
            differs(what, &|list| list.commands[1] = Command::Effect(effect));
        }
        differs("wipe progress", &|list| {
            let Command::Effect(Effect::RuleTransition { alpha, .. }) = &mut list.commands[2]
            else {
                panic!("the wipe comes last");
            };
            *alpha = 10;
        });
        differs("clear color", &|list| list.clear = Color::WHITE);
        differs("order", &|list| list.commands.swap(0, 1));
        differs("a command less", &|list| {
            list.commands.pop();
        });
        differs("a command more", &|list| list.effect(Effect::Tone([0; 3])));
        for index in 0..2 {
            differs("key", &|list| list.textures[index].key = TextureKey(100));
            differs("revision", &|list| list.textures[index].revision = 1);
        }
        differs("texture size", &|list| {
            list.textures[0].source = Source::Rgba {
                size: (2, 8),
                pixels: &[],
            };
        });
        differs("texture format", &|list| {
            list.textures[0].source = Source::Mask {
                size: (4, 4),
                bytes: &[],
            };
        });
    }

    #[test]
    fn each_frame_of_a_stream_has_its_own_fingerprint() {
        let mut stream = crate::TextureStream::new();
        let mut texture = Texture::from_rgba(4, 4, vec![Color::BLACK; 16]).unwrap();
        let prints: Vec<u128> = (0..3)
            .map(|_| {
                stream.stamp(&mut texture);
                let mut list = DrawList::new(Color::BLACK);
                let drawn = list.texture(TextureKey::of_stream(1), &texture);
                list.blit(drawn, Rect::new(0, 0, 4, 4), (0, 0), Paint::PLAIN);
                list.fingerprint((4, 4))
            })
            .collect();
        assert!(prints[0] != prints[1] && prints[1] != prints[2] && prints[0] != prints[2]);
    }

    #[test]
    fn only_a_capture_stores_outside_the_target() {
        let mut list = DrawList::new(Color::BLACK);
        list.effect(Effect::Upscale(2));
        list.effect(Effect::Paste {
            slot: CaptureSlot(0),
            at: (0, 0),
        });
        assert!(!list.writes_capture());
        list.effect(Effect::Capture(CaptureSlot(1)));
        assert!(list.writes_capture());
    }

    #[test]
    fn rule_masks_average_the_channels() {
        let rule = Texture::from_rgba(2, 1, vec![Color::rgb(30, 60, 90), Color::WHITE]).unwrap();
        assert_eq!(rule_mask(&rule), vec![60, 255]);
    }

    fn float_quad(at: (f32, f32), size: (f32, f32), filter: Filter) -> Quad {
        Quad {
            shape: Shape::FloatAxis {
                at,
                size,
                flip: (true, false),
            },
            filter,
            ..quad(0, BlendMode::Normal)
        }
    }

    #[test]
    fn a_float_box_is_packed_with_its_sampling_even_at_its_own_size() {
        let at_home = ((0, 0), (8, 8));
        for (filter, bits) in [
            (Filter::Nearest, 0),
            (Filter::Bilinear, flag::BILINEAR),
            (Filter::SharpBilinear, flag::SHARP_BILINEAR),
            (
                Filter::SharpBilinearToned,
                flag::SHARP_BILINEAR | flag::PRE_TONE,
            ),
        ] {
            let quad = float_quad((0.25, 0.5), (4.0, 4.0), filter);
            let packed = instance(&quad, at_home, 0, false);
            assert_eq!(packed.flags[0], flag::FLOAT_AXIS | flag::FLIP_X | bits);
            assert_eq!(packed.corners_top, [0.25, 0.5, 4.0, 4.0]);
        }
    }

    #[test]
    fn empty_float_boxes_are_skipped_and_the_sign_of_zero_is_not_a_change() {
        let printed = |at, size| {
            let pixels = Texture::from_rgba(4, 4, vec![Color::WHITE; 16]).unwrap();
            let mut list = DrawList::new(Color::BLACK);
            list.texture_by_content(&pixels);
            list.push(float_quad(at, size, Filter::Nearest));
            (list.commands().len(), list.fingerprint((8, 8)))
        };
        assert_eq!(printed((0.0, 0.0), (0.0, 4.0)).0, 0);
        assert_eq!(printed((0.0, 0.0), (4.0, -1.0)).0, 0);
        assert_eq!(
            printed((0.0, 0.0), (4.0, 4.0)),
            printed((-0.0, -0.0), (4.0, 4.0))
        );
        assert_ne!(
            printed((0.0, 0.0), (4.0, 4.0)),
            printed((0.25, 0.0), (4.0, 4.0))
        );
    }

    #[test]
    fn placed_quads_land_scaled_with_shared_edges() {
        let placement = QuadPlacement {
            scale: (2.5, 3.0),
            shift: (-0.3, 0.0),
            smooth: true,
        };
        let mut list = DrawList::new(Color::BLACK);
        list.placed(Some(placement), |list| {
            for x in [0, 4] {
                list.blit(TexRef(0), Rect::new(0, 0, 4, 4), (x, 1), Paint::PLAIN);
            }
        });
        list.blit(TexRef(0), Rect::new(0, 0, 4, 4), (0, 0), Paint::PLAIN);
        let boxes: Vec<(Shape, Filter)> = list
            .commands()
            .iter()
            .filter_map(|command| match command {
                Command::Quad(quad) => Some((quad.shape, quad.filter)),
                Command::Effect(_) => None,
            })
            .collect();
        let [
            (
                Shape::FloatAxis {
                    at: first, size, ..
                },
                Filter::SharpBilinear,
            ),
            (Shape::FloatAxis { at: second, .. }, Filter::SharpBilinear),
            (Shape::Axis { .. }, Filter::Nearest),
        ] = boxes[..]
        else {
            panic!("unexpected {boxes:?}");
        };
        assert_eq!(first.0 + size.0, second.0);
        assert_eq!((first.1, size.1), (3.0, 12.0));
    }
}
