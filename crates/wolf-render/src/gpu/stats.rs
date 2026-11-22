//! What a GPU frame cost: the figures the diagnostic HUD shows while the hardware scene
//! rasterizer draws. GPU-agnostic, so a host built without the `gpu` feature can
//! carry them too.

/// What the last `GpuRenderer::render` did.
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
    /// Large images resident as textures of their own.
    pub standalone: u32,
    /// Textures resident in both atlases.
    pub resident: u32,
    /// Bytes of VRAM the renderer holds: atlas pages, standalone textures, targets and captures.
    pub vram_bytes: u64,
}

/// Why a frame was drawn by the CPU rasterizer although a GPU renderer is attached: the frame
/// needs something the GPU path does not draw exactly yet, so the oracle draws it instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuFallback {
    /// The map is zoomed (Command 250's map zoom): its per-pass layer zoom and direct zoom-out.
    Zoom,
    /// "Extend Map" draws the map past the game's frame.
    ExtendedMap,
    /// A text or window picture is drawn with an additive, subtractive or multiplying blend,
    /// which a layer drawn apart cannot reproduce.
    PictureBlend,
}

impl CpuFallback {
    /// A short name for the HUD.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Zoom => "map zoom",
            Self::ExtendedMap => "extend map",
            Self::PictureBlend => "picture blend",
        }
    }
}

/// The GPU line of the diagnostic HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuHud {
    /// The last GPU frame's figures.
    pub stats: GpuFrameStats,
    /// Why the last frame was drawn on the CPU instead; `None` when the GPU drew it.
    pub fallback: Option<CpuFallback>,
    /// Frames the GPU drew since the renderer was attached.
    pub gpu_frames: u64,
    /// Frames the CPU drew instead since then.
    pub cpu_frames: u64,
}
