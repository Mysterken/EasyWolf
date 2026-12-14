//! The hardware scene rasterizer: WOLF RPG scenes as batched GPU draw calls.
//!
//! The module has two halves:
//!
//! - **GPU-agnostic, always built** (also for wasm32 and the headless tools): the byte layouts
//!   the shaders read ([`layout`]), texture identity ([`TextureKey`]), the shelf-packed atlas
//!   bookkeeping ([`atlas`], `etagere`), the frame's command list and its batching
//!   ([`draw_list`]), the WGSL sources ([`shaders`]), and the translators that turn the CPU
//!   renderer's scene pieces into quads in its exact painter order ([`scene`]).
//! - **`gpu` feature**: `GpuRenderer`, which owns the `wgpu` 30 pipelines, the atlas pages in VRAM
//!   and the offscreen targets, executes a [`DrawList`], and reads frames back for the parity
//!   tests.
//!
//! # Parity with the CPU rasterizer
//!
//! The CPU rasterizer stays the oracle. The shaders read texels with `textureLoad` and compute in
//! integers on the `0..=255` scale with the CPU's own formulas (stretch quotients, bilinear taps
//! and weights, brightness, opacity rounding, the effects' mixes), so axis-aligned quads and every
//! effect reproduce the CPU's bytes; normal blending rounds in the blend unit (at most 1/255 off).
//! Affine quads (rotation, free transform) interpolate their texel coordinates in `f32`, so a
//! pixel exactly on a texel or triangle edge may pick its neighbour.

pub mod atlas;
pub mod draw_list;
mod key;
pub mod layout;
pub mod scene;
pub mod shaders;
mod stats;

#[cfg(feature = "gpu")]
mod device;

pub use atlas::{AtlasConfig, AtlasError, Placement, ShelfAtlas};
#[cfg(feature = "gpu")]
pub use device::{GpuRenderer, OutputView, TARGET_FORMAT, block_on, headless_device};
pub use draw_list::{
    CaptureSlot, Command, DrawList, Effect, Filter, Paint, Quad, QuadPlacement, RowBand, Shape,
    Source, TexRef, rule_mask,
};
pub use key::{KeyCache, TextureKey};
pub use scene::{SceneTransform, SubpixelDrift};
pub use stats::{GpuFrameStats, GpuHud};
