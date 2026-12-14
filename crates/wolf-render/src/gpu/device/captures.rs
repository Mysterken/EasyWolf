//! What a host asks of the renderer besides drawing: frames moved between the CPU and the VRAM
//! capture slots (a transition's frozen frame, the `<SCREENSHOT>` basis), the frame's figures for
//! the HUD, and giving VRAM back (memory pressure, the picture budget).

use super::{GpuRenderer, Surface, TARGET_FORMAT, TARGET_USAGE, headless};
use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::gpu::draw_list::CaptureSlot;
use crate::gpu::stats::GpuFrameStats;

impl GpuRenderer {
    /// The figures of the last [`Self::render`].
    #[must_use]
    pub const fn stats(&self) -> GpuFrameStats {
        self.stats
    }

    /// Bytes of VRAM held: atlas pages, standalone textures, the planes of planar pictures, the
    /// targets and the captures.
    #[must_use]
    pub fn vram_bytes(&self) -> u64 {
        let surfaces = self
            .targets
            .iter()
            .chain(self.captures.values())
            .map(|surface| surface.bytes(4))
            .sum::<u64>();
        self.atlas_bytes().saturating_add(surfaces)
    }

    /// Bytes of VRAM the two atlases and the planar pictures hold.
    pub(super) fn atlas_bytes(&self) -> u64 {
        self.colors
            .vram_bytes()
            .saturating_add(self.masks.vram_bytes())
            .saturating_add(self.planes.vram_bytes())
    }

    /// Caps the atlases' VRAM at `bytes` (`None`: no cap beyond the atlas limits). Past it, the
    /// textures the frame just drawn did not use are evicted after the frame; what a frame draws
    /// is never evicted during it, so a frame needing more than the cap still draws whole.
    pub fn set_budget(&mut self, bytes: Option<u64>) {
        self.budget = bytes;
    }

    /// The VRAM cap of [`Self::set_budget`].
    #[must_use]
    pub const fn budget(&self) -> Option<u64> {
        self.budget
    }

    /// Gives back the VRAM of every texture the last frame did not draw, and the empty pages and
    /// free standalone textures (memory pressure). The next frames upload what they draw again.
    /// Returns how many textures went.
    pub fn trim(&mut self) -> usize {
        self.invalidate_frame();
        let evicted = self.colors.trim() + self.masks.trim() + self.planes.trim();
        self.stats.color_pages = self.colors.atlas.page_count();
        self.stats.mask_pages = self.masks.atlas.page_count();
        self.stats.vram_bytes = self.vram_bytes();
        evicted
    }

    /// Puts `frame` into capture `slot` (a frozen frame the CPU holds), replacing what it held.
    pub fn load_capture(&mut self, slot: CaptureSlot, frame: &FrameBuffer) {
        self.invalidate_frame();
        let size = (frame.width.max(1), frame.height.max(1));
        let texels = (frame.width as usize).saturating_mul(frame.height as usize);
        if texels == 0 || frame.pixels.len() < texels {
            self.captures.remove(&slot);
            return;
        }
        // The targets hold premultiplied colors.
        let pixels: Vec<Color> = frame.pixels[..texels]
            .iter()
            .map(|pixel| pixel.premultiplied())
            .collect();
        let queue = self.queue.clone();
        let surface = self.capture_surface(slot, size);
        queue.write_texture(
            surface.texture.as_image_copy(),
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * size.0),
                rows_per_image: Some(size.1),
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Reads capture `slot` back, straight alpha. Blocks until the GPU is done; meant for the
    /// rare frames a host needs on the CPU (a screenshot picture, a save thumbnail).
    #[must_use]
    pub fn read_capture(&self, slot: CaptureSlot) -> Option<FrameBuffer> {
        let capture = self.captures.get(&slot)?;
        headless::read_texture(&self.device, &self.queue, &capture.texture)
    }

    /// Whether capture `slot` holds a frame.
    #[must_use]
    pub fn has_capture(&self, slot: CaptureSlot) -> bool {
        self.captures.contains_key(&slot)
    }

    /// Frees capture `slot`.
    pub fn drop_capture(&mut self, slot: CaptureSlot) {
        self.invalidate_frame();
        self.captures.remove(&slot);
    }

    /// The surface of capture `slot`, made anew when it is missing or of another size.
    pub(super) fn capture_surface(&mut self, slot: CaptureSlot, size: (u32, u32)) -> &Surface {
        let stale = self
            .captures
            .get(&slot)
            .is_none_or(|capture| capture.size() != size);
        if stale {
            let label = format!("gpu capture {}", slot.0);
            let capture = Surface::new(&self.device, &label, TARGET_FORMAT, size, TARGET_USAGE);
            self.captures.insert(slot, capture);
        }
        &self.captures[&slot]
    }

    /// Fills the frame's figures once it is encoded, and keeps the atlases within the budget.
    pub(super) fn finish_stats(&mut self, (draw_calls, instances, effects): (u32, u32, u32)) {
        if self
            .budget
            .is_some_and(|budget| self.atlas_bytes() > budget)
        {
            self.colors.trim();
            self.masks.trim();
            self.planes.trim();
        }
        let planar = self.planes.len();
        let resident = self.colors.atlas.len() + self.masks.atlas.len() + planar;
        self.stats = GpuFrameStats {
            draw_calls,
            instances,
            effects,
            uploads: self
                .colors
                .uploads
                .saturating_add(self.masks.uploads)
                .saturating_add(self.planes.uploads),
            upload_bytes: self
                .colors
                .upload_bytes
                .saturating_add(self.masks.upload_bytes)
                .saturating_add(self.planes.upload_bytes),
            color_pages: self.colors.atlas.page_count(),
            mask_pages: self.masks.atlas.page_count(),
            standalone: self
                .colors
                .standalone_count()
                .saturating_add(self.masks.standalone_count())
                .saturating_add(u32::try_from(planar).unwrap_or(u32::MAX)),
            resident: u32::try_from(resident).unwrap_or(u32::MAX),
            vram_bytes: self.vram_bytes(),
        };
        self.colors.uploads = 0;
        self.colors.upload_bytes = 0;
        self.masks.uploads = 0;
        self.masks.upload_bytes = 0;
        self.planes.uploads = 0;
        self.planes.upload_bytes = 0;
    }
}
