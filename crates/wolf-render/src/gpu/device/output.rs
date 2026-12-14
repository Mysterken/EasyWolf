//! The frame the renderer drew, offered to a later pass as a sampled view: in the targets' own
//! format, or through an sRGB view where the backend can reinterpret a texture's format. Sampling
//! the target itself spares the reader a second frame texture and a copy into it every frame.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{GpuRenderer, Surface, TARGET_FORMAT, TARGET_USAGE};

/// The sRGB reading of [`TARGET_FORMAT`].
const SRGB_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The last rendered frame as a view to sample, from [`GpuRenderer::output_view`].
#[derive(Debug, Clone, Copy)]
pub struct OutputView<'a> {
    /// Which pair of targets the view belongs to, unique across renderers: once it changes, what
    /// was bound for an earlier value shows a texture that is no longer drawn into (and keeps it
    /// alive).
    pub targets: u64,
    /// Which of the pair holds the frame, `0` or `1`: the full-screen effects move it between
    /// them.
    pub target: usize,
    /// The frame's size in pixels.
    pub size: (u32, u32),
    /// The view of the target (premultiplied alpha, like [`GpuRenderer::output`]).
    pub view: &'a wgpu::TextureView,
}

/// Whether the textures of `device` can be viewed as sRGB. OpenGL ES backends cannot, and asking
/// there is a validation error, caught here.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn srgb_views_supported(device: &wgpu::Device) -> bool {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let probe = Surface::with_view_formats(
        device,
        "gpu view probe",
        TARGET_FORMAT,
        (1, 1),
        TARGET_USAGE,
        &[SRGB_FORMAT],
    );
    drop(probe);
    super::block_on(scope.pop()).is_none()
}

/// WebGL2 cannot reinterpret a texture's format, and a browser's error scope cannot be waited on.
#[cfg(target_arch = "wasm32")]
pub(super) fn srgb_views_supported(_device: &wgpu::Device) -> bool {
    false
}

impl GpuRenderer {
    /// The last rendered frame as a view of `format`, for a pass that samples it in place:
    /// [`TARGET_FORMAT`] as written, or `Rgba8UnormSrgb` to have the sampler decode its sRGB
    /// bytes. `None` before the first frame, for any other format, and for the sRGB view on a
    /// backend without format reinterpretation (copy [`Self::output`] there).
    ///
    /// The view shows whatever [`Self::render`] drew last into that target, so sample it before
    /// the next call.
    #[must_use]
    pub fn output_view(&self, format: wgpu::TextureFormat) -> Option<OutputView<'_>> {
        let surface = self.targets.get(self.current)?;
        let view = match format {
            TARGET_FORMAT => &surface.view,
            SRGB_FORMAT => self.srgb_targets.get(self.current)?,
            _ => return None,
        };
        Some(OutputView {
            targets: self.targets_id,
            target: self.current,
            size: surface.size(),
            view,
        })
    }

    /// Makes the two targets `size` pixels, when they are not.
    pub(super) fn ensure_targets(&mut self, size: (u32, u32)) {
        static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
        if self
            .targets
            .first()
            .is_some_and(|target| target.size() == size)
        {
            return;
        }
        self.invalidate_frame();
        let view_formats: &[wgpu::TextureFormat] =
            if self.srgb_views { &[SRGB_FORMAT] } else { &[] };
        self.targets = (0..2)
            .map(|i| {
                let label = format!("gpu target {i}");
                Surface::with_view_formats(
                    &self.device,
                    &label,
                    TARGET_FORMAT,
                    size,
                    TARGET_USAGE,
                    view_formats,
                )
            })
            .collect();
        self.srgb_targets = self
            .targets
            .iter()
            .filter(|_| self.srgb_views)
            .map(|target| {
                target.texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(SRGB_FORMAT),
                    ..Default::default()
                })
            })
            .collect();
        self.targets_id = ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        self.current = 0;
    }
}
