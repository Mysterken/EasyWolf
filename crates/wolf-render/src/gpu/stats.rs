//! What a GPU frame cost: the figures the diagnostic HUD shows while the hardware scene
//! rasterizer draws. GPU-agnostic, so a host built without the `gpu` feature can
//! carry them too.

/// What the last `GpuRenderer::render` did. A `render_if_changed` that drew nothing keeps the
/// figures of the frame held, with no uploads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuFrameStats {
    /// Instanced draw calls (each draws a run of quads sharing a blend and its textures).
    pub draw_calls: u32,
    /// Quads drawn.
    pub instances: u32,
    /// Full-screen passes (tone, flash, transitions, zoom, upscale) and captures.
    pub effects: u32,
    /// Textures uploaded to VRAM by this frame (the others were resident already).
    pub uploads: u32,
    /// Bytes those uploads wrote.
    pub upload_bytes: u64,
    /// Pages of the color (RGBA) atlas.
    pub color_pages: u32,
    /// Pages of the mask (single-channel) atlas.
    pub mask_pages: u32,
    /// Large images and planar pictures resident as textures of their own.
    pub standalone: u32,
    /// Textures resident in both atlases, and planar pictures.
    pub resident: u32,
    /// Bytes of VRAM the renderer holds: atlas pages, standalone and plane textures, targets and
    /// captures.
    pub vram_bytes: u64,
}

/// The GPU line of the diagnostic HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuHud {
    /// The last GPU frame's figures.
    pub stats: GpuFrameStats,
    /// Frames the GPU drew since the renderer was attached. No scene needs the CPU rasterizer
    /// any more; a frame identical to the one before is not drawn again and not counted.
    pub gpu_frames: u64,
}
