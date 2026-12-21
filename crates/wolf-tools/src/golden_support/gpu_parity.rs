//! The software rasterizer against the hardware one, on the same host state: each comparison
//! draws the state once on the CPU and once on a headless `wgpu` device and counts the pixels
//! that differ.

use std::fmt;

use wolf_host::EngineHost;
use wolf_render::gpu::{GpuRenderer, headless_device};

use super::frame_image;

/// How two frames of one size differ, over their RGBA bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDiff {
    pub pixels: u64,
    /// Pixels with any channel different.
    pub differing: u64,
    /// Pixels with a channel more than one step off: more than a blend's rounding.
    pub over_one: u64,
    pub max_delta: u8,
    /// Left, top, right and bottom of the differing pixels, inclusive.
    pub bounds: Option<(u32, u32, u32, u32)>,
}

impl FrameDiff {
    /// The differing pixels in percent of all of them.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "pixel counts are small and exact in f64"
    )]
    pub fn percent(&self) -> f64 {
        100.0 * self.differing as f64 / self.pixels.max(1) as f64
    }
}

impl fmt::Display for FrameDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:.4}% ({} px, {} over 1 step, max delta {}",
            self.percent(),
            self.differing,
            self.over_one,
            self.max_delta
        )?;
        if let Some((left, top, right, bottom)) = self.bounds {
            write!(f, ", box {left},{top}-{right},{bottom}")?;
        }
        f.write_str(")")
    }
}

/// Counts the pixels of `b` that differ from `a`.
///
/// # Errors
/// When the two differ in size.
pub fn frame_diff(a: &image::RgbaImage, b: &image::RgbaImage) -> Result<FrameDiff, String> {
    if a.dimensions() != b.dimensions() {
        return Err(format!(
            "the frames differ in size: {}x{} and {}x{}",
            a.width(),
            a.height(),
            b.width(),
            b.height()
        ));
    }
    let mut diff = FrameDiff {
        pixels: u64::from(a.width()) * u64::from(a.height()),
        differing: 0,
        over_one: 0,
        max_delta: 0,
        bounds: None,
    };
    for ((x, y, left), right) in a.enumerate_pixels().zip(b.pixels()) {
        let delta = left
            .0
            .iter()
            .zip(right.0)
            .map(|(&l, r)| l.abs_diff(r))
            .max()
            .unwrap_or(0);
        if delta == 0 {
            continue;
        }
        diff.differing += 1;
        diff.over_one += u64::from(delta > 1);
        diff.max_delta = diff.max_delta.max(delta);
        diff.bounds = Some(diff.bounds.map_or((x, y, x, y), |(l, t, r, b)| {
            (l.min(x), t.min(y), r.max(x), b.max(y))
        }));
    }
    Ok(diff)
}

/// `a` dimmed, with every pixel of `b` that differs from it in red: unlike a golden diff, a
/// step of one shows.
#[must_use]
pub fn exact_mask(a: &image::RgbaImage, b: &image::RgbaImage) -> image::RgbaImage {
    image::RgbaImage::from_fn(a.width(), a.height(), |x, y| {
        let under = a.get_pixel(x, y);
        if b.get_pixel_checked(x, y) == Some(under) {
            let [r, g, b, _] = under.0;
            image::Rgba([r / 4, g / 4, b / 4, u8::MAX])
        } else {
            image::Rgba([u8::MAX, 0, 0, u8::MAX])
        }
    })
}

/// One state drawn by both rasterizers.
#[derive(Debug)]
pub struct Parity {
    pub cpu: image::RgbaImage,
    pub gpu: image::RgbaImage,
    pub diff: FrameDiff,
}

/// A headless scene renderer to compare a host's frames with.
#[derive(Debug)]
pub struct GpuParity {
    /// Away only inside [`Self::compare`].
    renderer: Option<GpuRenderer>,
    adapter: String,
}

impl GpuParity {
    /// A renderer on a GPU when there is one, else on a software adapter.
    ///
    /// # Errors
    /// On a machine with no adapter at all.
    pub fn new() -> Result<Self, String> {
        let (device, queue) = headless_device().ok_or_else(|| {
            "no wgpu adapter, hardware or software, to draw on (WGPU_BACKEND picks the backend)"
                .to_owned()
        })?;
        let info = device.adapter_info();
        Ok(Self {
            renderer: Some(GpuRenderer::new(&device, &queue)),
            adapter: format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type),
        })
    }

    /// The adapter's name, backend and kind.
    #[must_use]
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Draws the state of `host`, which draws on the CPU, with both rasterizers.
    ///
    /// # Errors
    /// When the GPU frame cannot be read back or has another size than the CPU's.
    pub fn compare(&mut self, host: &mut EngineHost) -> Result<Parity, String> {
        host.render();
        let cpu = frame_image(host.shown_frame());
        let renderer = self.renderer.take().ok_or("the GPU renderer was lost")?;
        let (renderer, frame) = host.gpu_snapshot(renderer);
        self.renderer = Some(renderer);
        let gpu = frame_image(&frame.ok_or("the GPU frame could not be read back")?);
        let diff = frame_diff(&cpu, &gpu)?;
        Ok(Parity { cpu, gpu, diff })
    }
}

#[cfg(test)]
mod tests {
    use wolf_core::EventScope;
    use wolf_host::{AssetLoader, EngineHost};
    use wolf_parsers::{EventCommand, WolfString};

    use super::*;

    fn image_of(pixels: &[[u8; 4]], width: u32) -> image::RgbaImage {
        let height = u32::try_from(pixels.len()).unwrap() / width;
        image::RgbaImage::from_raw(width, height, pixels.concat()).unwrap()
    }

    #[test]
    fn a_frame_diff_counts_pixels_their_worst_step_and_their_box() {
        let black = [0, 0, 0, 255];
        let a = image_of(&[black; 8], 4);
        let mut b = a.clone();
        b.put_pixel(1, 0, image::Rgba([1, 0, 0, 255]));
        b.put_pixel(2, 1, image::Rgba([0, 9, 0, 255]));
        let diff = frame_diff(&a, &b).unwrap();
        assert_eq!(
            (diff.pixels, diff.differing, diff.over_one, diff.max_delta),
            (8, 2, 1, 9)
        );
        assert_eq!(diff.bounds, Some((1, 0, 2, 1)));
        assert!((diff.percent() - 25.0).abs() < 1e-9);

        let same = frame_diff(&a, &a).unwrap();
        assert_eq!((same.differing, same.max_delta, same.bounds), (0, 0, None));
    }

    #[test]
    fn the_exact_mask_paints_every_changed_pixel_red_over_the_dimmed_frame() {
        let grey = [80, 80, 80, 255];
        let a = image_of(&[grey; 2], 2);
        let mut b = a.clone();
        b.put_pixel(1, 0, image::Rgba([81, 80, 80, 255]));
        let mask = exact_mask(&a, &b);
        assert_eq!(mask.get_pixel(0, 0).0, [20, 20, 20, 255]);
        assert_eq!(mask.get_pixel(1, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn frames_of_different_sizes_are_an_error() {
        let a = image::RgbaImage::new(4, 2);
        let b = image::RgbaImage::new(2, 4);
        assert!(frame_diff(&a, &b).unwrap_err().contains("4x2"));
    }

    /// Without any adapter, a software one included, there is nothing to compare on.
    fn parity() -> Option<GpuParity> {
        match GpuParity::new() {
            Ok(parity) => Some(parity),
            Err(why) => {
                assert!(why.contains("wgpu adapter"), "{why}");
                None
            }
        }
    }

    #[test]
    fn a_message_window_compares_and_leaves_the_host_drawing_as_before() {
        let Some(mut parity) = parity() else { return };
        assert!(!parity.adapter().is_empty());
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.use_high_res_ui();
        let command = EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new("Hello.")],
            route: None,
        };
        let scope = EventScope {
            map_id: host.events.map_id,
            event_id: 0,
        };
        host.events.interpreter.start(scope, &[command]);
        for _ in 0..30 {
            host.step();
        }
        host.render();
        let before = host.presentation().clone();

        let first = parity.compare(&mut host).unwrap();
        assert_eq!(first.cpu, super::super::frame_image(&before));
        assert_eq!(first.gpu.dimensions(), first.cpu.dimensions());
        assert_eq!(*host.presentation(), before);
        assert!(!host.has_gpu_renderer());
        // The renderer is kept, and compares the next state too.
        let second = parity.compare(&mut host).unwrap();
        assert_eq!(second.diff, first.diff);
    }
}
