//! The bytes the CPU hands the GPU: one [`QuadInstance`] per drawn quad, the [`Globals`] of a
//! pass and the [`EffectParams`] of a full-screen effect.
//!
//! Every struct is `#[repr(C)]`, made of 16-byte `vec4` rows only, so its WGSL twin in
//! [`super::shaders`] has the same size and field offsets under both the uniform (`std140`) and
//! the vertex/storage (`std430`) rules: no padding rule can differ. The sizes are asserted at
//! compile time here, and the tests check them against the sizes `naga` lays the WGSL structs out
//! with.

use bytemuck::{Pod, Zeroable};

/// Bits of [`QuadInstance::flags`]`[0]`.
pub mod flag {
    /// The quad is given by its four corners ([`super::QuadInstance::corners_top`] and
    /// [`super::QuadInstance::corners_bottom`]) and maps the cell affinely per triangle; without
    /// it the quad is the axis-aligned box [`super::QuadInstance::dest`] and every pixel maps to
    /// its texel in exact integer arithmetic.
    pub const AFFINE: u32 = 1;
    /// Affine quads only: a pixel whose center maps outside the cell draws nothing (a rotated
    /// picture); without it the texel is clamped to the cell (a free-transform picture).
    pub const CLIP_UV: u32 = 1 << 1;
    /// Axis quads: the cell is read right to left.
    pub const FLIP_X: u32 = 1 << 2;
    /// Axis quads: the cell is read bottom to top.
    pub const FLIP_Y: u32 = 1 << 3;
    /// Axis quads: alpha-weighted bilinear taps clamped to the cell, as `DxLib`'s
    /// `DX_DRAWMODE_BILINEAR`; nearest pixel without it.
    pub const BILINEAR: u32 = 1 << 4;
    /// The texel's alpha comes from the single-channel mask atlas and its color from
    /// [`super::QuadInstance::flags`]`[2]` (`0xRRGGBB`): a glyph or a mask.
    pub const MASK: u32 = 1 << 5;
    /// With [`BILINEAR`]: each tap is brightened and its alpha scaled by the paint before the
    /// taps are mixed, and the mix is not painted again (a character drawn at its own size, then
    /// stretched, under a map zoom-out).
    pub const PRE_TONE: u32 = 1 << 6;
    /// With [`PRE_TONE`]: cell rows from [`super::QuadInstance::flags`]`[3] >> 8` on are painted
    /// at the opacity in its low byte instead of the paint's (a character's feet on a square
    /// tile).
    pub const BANDED: u32 = 1 << 7;
    /// Axis quads: the box is `(x, y, width, height)` in [`super::QuadInstance::corners_top`],
    /// in fractional target pixels, instead of the integer [`super::QuadInstance::dest`].
    pub const FLOAT_AXIS: u32 = 1 << 8;
    /// With [`FLOAT_AXIS`]: each texel stays a crisp block, blended only across the one target
    /// pixel its edge crosses, and never past the cell.
    pub const SHARP_BILINEAR: u32 = 1 << 9;
    /// The texel is held premultiplied by its alpha: its color is weighted by the texel's alpha
    /// again before the brightness (a file or window picture from Ver 3.631 on, in the passes
    /// that apply the alpha twice).
    pub const PMA_TEX: u32 = 1 << 10;
    /// Nearest axis quads: column `i` of a box `w` wide over `cell` texels reads texel
    /// `(2i + 1) * cell / (2w)`, the one under the pixel's center, instead of `i * cell / w`.
    pub const CENTRE: u32 = 1 << 11;
}

/// One quad as the vertex shader reads it (an instance of six vertices, two triangles: top-left /
/// top-right / bottom-right and top-left / bottom-right / bottom-left, the split the CPU
/// rasterizer's free transform uses).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct QuadInstance {
    /// Affine quads: the top-left and top-right corners `(x, y, x, y)` in target pixels.
    /// [`flag::FLOAT_AXIS`] quads: the box `(x, y, width, height)`.
    pub corners_top: [f32; 4],
    /// Affine quads: the bottom-left and bottom-right corners.
    pub corners_bottom: [f32; 4],
    /// Axis quads: the box `(x, y, width, height)` in target pixels.
    pub dest: [i32; 4],
    /// The cell drawn, `(x, y, width, height)` relative to the texture's own top-left.
    pub cell: [u32; 4],
    /// Where the texture lies on its atlas page: `(x, y)` of its top-left and its
    /// `(width, height)`. Texels outside it read as transparent, as the CPU's out-of-texture reads.
    pub texture: [u32; 4],
    /// The paint: red, green and blue brightness (`0..=510`, `255` unchanged; the draw brightness
    /// with the effect tint folded in) and the opacity (`0..=255`).
    pub paint: [u32; 4],
    /// [`flag`] bits, the atlas page (informational: the draw call binds it), the mask color
    /// `0xRRGGBB`, unused.
    pub flags: [u32; 4],
}

/// The values every quad of a pass shares.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Globals {
    /// The target's width and height in pixels, then two unused lanes.
    pub target: [f32; 4],
}

/// The arguments of one full-screen effect; what each lane means depends on the effect
/// ([`super::draw_list::Effect`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct EffectParams {
    /// First argument row.
    pub a: [i32; 4],
    /// Second argument row.
    pub b: [i32; 4],
    /// Third argument row.
    pub c: [i32; 4],
    /// Fourth argument row.
    pub d: [i32; 4],
}

/// Bytes between two [`EffectParams`] in the uniform buffer: the dynamic-offset alignment every
/// `wgpu` backend accepts (`min_uniform_buffer_offset_alignment` is at most 256).
pub const EFFECT_PARAMS_STRIDE: u64 = 256;

const _: () = assert!(size_of::<QuadInstance>() == 112);
const _: () = assert!(align_of::<QuadInstance>() == 4);
const _: () = assert!(size_of::<Globals>() == 16);
const _: () = assert!(size_of::<EffectParams>() == 64);
const _: () = assert!(size_of::<EffectParams>() as u64 <= EFFECT_PARAMS_STRIDE);
