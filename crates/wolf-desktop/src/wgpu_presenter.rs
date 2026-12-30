//! GPU presentation: the frame is uploaded as a texture and scaled into the
//! window by a fullscreen pass, instead of the CPU copy loop in `wolf_host::scaler`.

use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Instant;

use winit::dpi::PhysicalSize;
use winit::window::Window;
use wolf_host::{
    EngineHost, FilterMode as PlayerFilter, OverlayLayer, PlayerSettings, ScaleMode, ViewRect,
    VsyncMode,
};
use wolf_render::FrameBuffer;
use wolf_render::gpu::GpuRenderer;

use wolf_host::pipeline_cache::PipelineCacheFile;

use crate::options::{PacingOptions, PresentModeChoice, RendererChoice, TickSource};
use crate::overlay_pass::OverlayPass;
use crate::pacing_session::PresentTiming;
use crate::templates::{CacheOs, user_cache_dir};

/// Why the GPU pipeline could not be set up.
#[derive(Debug)]
pub struct WgpuInitError(String);

impl fmt::Display for WgpuInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WgpuInitError {}

fn init_error(stage: &str, cause: impl fmt::Display) -> WgpuInitError {
    WgpuInitError(format!("{stage}: {cause}"))
}

/// Drives the adapter and device requests, which are ready at once on native
/// targets, without an async runtime.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

/// The largest image of `frame`'s aspect ratio that fits `viewport`, centered,
/// as `[x, y, width, height]` in window pixels. All zero if either is empty.
pub fn letterbox(viewport: (u32, u32), frame: (u32, u32)) -> [f32; 4] {
    if viewport.0 == 0 || viewport.1 == 0 || frame.0 == 0 || frame.1 == 0 {
        return [0.0; 4];
    }
    let (vw, vh) = (viewport.0 as f32, viewport.1 as f32);
    let (fw, fh) = (frame.0 as f32, frame.1 as f32);
    let scale = (vw / fw).min(vh / fh);
    let (width, height) = (fw * scale, fh * scale);
    [(vw - width) * 0.5, (vh - height) * 0.5, width, height]
}

/// Where an image of `frame` is drawn in `viewport`: [`letterbox`], or with
/// `integer` the largest whole multiple of the frame that fits, on whole pixels.
/// A viewport smaller than the frame has no whole multiple and is fitted as by
/// [`letterbox`].
pub fn placement(viewport: (u32, u32), frame: (u32, u32), integer: bool) -> [f32; 4] {
    if integer && viewport.0 > 0 && viewport.1 > 0 && frame.0 > 0 && frame.1 > 0 {
        let factor = (viewport.0 / frame.0).min(viewport.1 / frame.1);
        if factor >= 1 {
            let (width, height) = (frame.0 * factor, frame.1 * factor);
            return [
                ((viewport.0 - width) / 2) as f32,
                ((viewport.1 - height) / 2) as f32,
                width as f32,
                height as f32,
            ];
        }
    }
    letterbox(viewport, frame)
}

/// The whole `viewport`, whatever the aspect ratio of `frame`: `[0, 0, width, height]` in window
/// pixels. All zero if either is empty.
pub fn stretch(viewport: (u32, u32), frame: (u32, u32)) -> [f32; 4] {
    if viewport.0 == 0 || viewport.1 == 0 || frame.0 == 0 || frame.1 == 0 {
        return [0.0; 4];
    }
    [0.0, 0.0, viewport.0 as f32, viewport.1 as f32]
}

/// Where an image of `frame` is drawn in `viewport` when it is scaled as `look` says:
/// [`stretch`], or [`placement`].
pub fn placement_for(viewport: (u32, u32), frame: (u32, u32), look: ScaleLook) -> [f32; 4] {
    if look.stretch {
        stretch(viewport, frame)
    } else {
        placement(viewport, frame, look.integer)
    }
}

/// Where [`letterbox`] draws a `frame` (width, height) image in a `window`
/// of this many pixels, for mapping the pointer back to the frame. Empty if
/// either is empty.
pub fn view_rect(window: (u32, u32), frame: (u32, u32)) -> ViewRect {
    view_rect_with(window, frame, false)
}

/// Where [`placement`] draws the frame, for mapping the pointer back to it.
pub fn view_rect_with(window: (u32, u32), frame: (u32, u32), integer: bool) -> ViewRect {
    let [left, top, width, height] = placement(window, frame, integer).map(f64::from);
    ViewRect {
        left,
        top,
        width,
        height,
    }
}

/// Where an image of `frame` is drawn in a `window` of this many pixels when it is scaled as
/// `look` says, for mapping the pointer back to the frame.
pub fn view_rect_for(window: (u32, u32), frame: (u32, u32), look: ScaleLook) -> ViewRect {
    let [left, top, width, height] = placement_for(window, frame, look).map(f64::from);
    ViewRect {
        left,
        top,
        width,
        height,
    }
}

/// Where a `frame` image stretched over the whole `window` is drawn: all of it. Empty if either
/// is empty.
pub fn view_rect_stretch(window: (u32, u32), frame: (u32, u32)) -> ViewRect {
    let look = ScaleLook {
        stretch: true,
        ..ScaleLook::default()
    };
    view_rect_for(window, frame, look)
}

/// How the frame is scaled into the window: how it is sampled, and whether the
/// scale is a whole number or fills the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaleLook {
    pub filter: wgpu::FilterMode,
    /// How the frame is read and dressed: the player's texture filter (the sampler's `filter`
    /// follows it; the retro effects are drawn by the display shader).
    pub effect: PlayerFilter,
    pub integer: bool,
    /// The frame fills the whole window, whatever its aspect ratio; `integer` is then moot.
    pub stretch: bool,
}

impl Default for ScaleLook {
    /// Nearest, any scale: the look before the options existed.
    fn default() -> Self {
        Self {
            filter: wgpu::FilterMode::Nearest,
            effect: PlayerFilter::Nearest,
            integer: false,
            stretch: false,
        }
    }
}

impl ScaleLook {
    /// The sampler a texture filter reads the frame with: the blending ones read linearly, the
    /// crisp ones (and the LCD grid, which draws its own gaps) read the nearest texel.
    pub fn sampler_filter(effect: PlayerFilter) -> wgpu::FilterMode {
        match effect {
            PlayerFilter::Nearest | PlayerFilter::LcdGrid => wgpu::FilterMode::Nearest,
            PlayerFilter::Linear | PlayerFilter::SharpBilinear | PlayerFilter::CrtScanlines => {
                wgpu::FilterMode::Linear
            }
        }
    }

    /// The code the display shader reads for the filter (see `display.wgsl`).
    fn shader_code(self) -> u32 {
        match self.effect {
            PlayerFilter::Nearest => 0,
            PlayerFilter::Linear => 1,
            PlayerFilter::SharpBilinear => 2,
            PlayerFilter::CrtScanlines => 3,
            PlayerFilter::LcdGrid => 4,
        }
    }

    /// The look the player's `settings` ask for on top of the command line's `options`: a
    /// switch the command line turned on stays on (they are opt-in), and the settings add theirs.
    /// `AspectFit` is the fitted image, `IntegerScale` the whole multiple, `Stretch` the whole
    /// window; `Linear` smooths the scaling.
    pub fn of(options: &PacingOptions, settings: &PlayerSettings) -> Self {
        let forced = options.scale_filter.to_wgpu() == wgpu::FilterMode::Linear;
        let effect = if forced && settings.filter_mode == PlayerFilter::Nearest {
            PlayerFilter::Linear
        } else {
            settings.filter_mode
        };
        let whole = options.integer_scale || settings.scale_mode == ScaleMode::IntegerScale;
        Self {
            filter: Self::sampler_filter(effect),
            effect,
            integer: whole,
            stretch: settings.scale_mode == ScaleMode::Stretch && !whole,
        }
    }
}

/// What the presenter is configured with beyond the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresenterSettings {
    pub present_mode: PresentModeChoice,
    /// `desired_maximum_frame_latency`.
    pub frame_latency: u32,
    pub look: ScaleLook,
    /// Whether ordinary vsync may become `Mailbox` on a surface that offers it. True when a
    /// timer paces the ticks: a presentation that blocks on `Fifo` then beats against the timer's
    /// sleep and the frame times judder. False when ticks count presented frames, which needs the
    /// presentation to wait for the display. `--tick-source auto` settles which before the
    /// presenter is made ([`crate::tick_source::prefers_mailbox`]).
    pub prefer_mailbox: bool,
    /// Whether a software adapter (`llvmpipe`, `lavapipe`: `wgpu::DeviceType::Cpu`) may be used.
    /// False under `--renderer auto`, where such an adapter is slower than the `softbuffer`
    /// rasterizer it would shadow; true under an explicit `--renderer wgpu`.
    pub allow_cpu_adapter: bool,
    /// Which GPU is asked for where there are two: the integrated one unless `--gpu-power high`.
    pub power_preference: wgpu::PowerPreference,
    /// The player's vsync setting as the window opens, when known: the swapchain is then
    /// configured for it at once ([`WgpuPresenter::set_vsync`] would otherwise configure it a
    /// second time on the first frame). `None` configures the `--present-mode` alone.
    pub vsync: Option<VsyncMode>,
}

impl From<&PacingOptions> for PresenterSettings {
    fn from(options: &PacingOptions) -> Self {
        Self {
            present_mode: options.present_mode,
            frame_latency: options.frame_latency,
            look: ScaleLook {
                filter: options.scale_filter.to_wgpu(),
                effect: if options.scale_filter.to_wgpu() == wgpu::FilterMode::Linear {
                    PlayerFilter::Linear
                } else {
                    PlayerFilter::Nearest
                },
                integer: options.integer_scale,
                stretch: false,
            },
            prefer_mailbox: options.tick_source == TickSource::Timer,
            allow_cpu_adapter: options.renderer == RendererChoice::Wgpu,
            power_preference: options.gpu_power.to_wgpu(),
            vsync: None,
        }
    }
}

/// The backend sets tried in turn until one gives an adapter. Windows asks Direct3D 12 before
/// Vulkan, which takes less memory there; elsewhere Vulkan and Metal are asked together. OpenGL
/// comes last: asking for every backend at once makes the system's OpenGL drivers probe, and
/// print, even where another backend then draws.
fn backend_order(windows: bool) -> &'static [wgpu::Backends] {
    if windows {
        &[
            wgpu::Backends::DX12,
            wgpu::Backends::VULKAN,
            wgpu::Backends::GL,
        ]
    } else {
        &[wgpu::Backends::PRIMARY, wgpu::Backends::GL]
    }
}

/// The descriptors the player's bind groups can hold at once, far above what a 2D scene uses.
/// Direct3D 12 sets the video memory for all of them aside when the device opens, and wgpu's
/// default of a million takes tens of mebibytes.
const DEVICE_BINDINGS: u32 = 16_384;

/// The size of the video memory blocks textures and buffers are cut from: a player holds little,
/// and a larger block is mostly left empty.
const MEMORY_BLOCK: u64 = 4 << 20;

fn device_limits(adapter: wgpu::Limits) -> wgpu::Limits {
    wgpu::Limits {
        max_non_sampler_bindings: DEVICE_BINDINGS,
        ..wgpu::Limits::downlevel_defaults().using_resolution(adapter)
    }
}

fn memory_hints() -> wgpu::MemoryHints {
    wgpu::MemoryHints::Manual {
        suballocated_device_memory_block_size: MEMORY_BLOCK..MEMORY_BLOCK,
    }
}

/// Refuses a software adapter unless `allow_cpu` is set, so `--renderer auto` falls back to
/// `softbuffer` instead of rasterizing on the CPU through the GPU path.
fn check_adapter(info: &wgpu::AdapterInfo, allow_cpu: bool) -> Result<(), WgpuInitError> {
    if !allow_cpu && info.device_type == wgpu::DeviceType::Cpu {
        return Err(WgpuInitError(format!(
            "software adapter {} skipped under --renderer auto",
            info.name
        )));
    }
    Ok(())
}

/// Whether presenting in `mode` waits for the display: the modes that queue
/// frames behind the vertical blank (`Fifo` and what `AutoVsync` picks). The
/// others return at once, so frames are not paced by the display.
pub fn waits_for_display(mode: wgpu::PresentMode) -> bool {
    matches!(
        mode,
        wgpu::PresentMode::AutoVsync | wgpu::PresentMode::Fifo | wgpu::PresentMode::FifoRelaxed
    )
}

/// The mode a surface that offers `supported` actually uses for `configured`:
/// wgpu resolves `AutoVsync` to `FifoRelaxed` when offered, else `Fifo`, and
/// `AutoNoVsync` to `Immediate`, else `Mailbox`, else `Fifo`.
fn resolved_present_mode(
    configured: wgpu::PresentMode,
    supported: &[wgpu::PresentMode],
) -> wgpu::PresentMode {
    use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
    let first = |candidates: &[wgpu::PresentMode]| {
        candidates
            .iter()
            .copied()
            .find(|mode| supported.contains(mode))
            .unwrap_or(Fifo)
    };
    match configured {
        AutoVsync => first(&[FifoRelaxed, Fifo]),
        AutoNoVsync => first(&[Immediate, Mailbox, Fifo]),
        other => other,
    }
}

/// The present mode to configure for `choice` on a surface that offers
/// `supported`, and the notice to print when it is not one of them. The
/// automatic modes are always accepted: wgpu picks what the surface has. An
/// unoffered mode falls back to `AutoVsync`, which is the default.
fn resolve_present_mode(
    choice: PresentModeChoice,
    supported: &[wgpu::PresentMode],
) -> (wgpu::PresentMode, Option<String>) {
    let mode = choice.to_wgpu();
    if matches!(
        mode,
        wgpu::PresentMode::AutoVsync | wgpu::PresentMode::AutoNoVsync
    ) || supported.contains(&mode)
    {
        return (mode, None);
    }
    let notice = format!(
        "--present-mode {} is not offered by this surface (it offers {supported:?}); using auto-vsync",
        choice.label()
    );
    (wgpu::PresentMode::AutoVsync, Some(notice))
}

/// The present mode the swapchain is first configured with: the player's vsync setting
/// ([`present_mode_for`]) when `settings` carry it and `--present-mode` is the default automatic
/// vsync, as [`WgpuPresenter::set_vsync`] would pick on the first frame; else the `--present-mode`
/// ([`resolve_present_mode`]), with its notice when the surface does not offer it.
fn initial_present_mode(
    settings: &PresenterSettings,
    supported: &[wgpu::PresentMode],
) -> (wgpu::PresentMode, Option<String>) {
    match settings.vsync {
        Some(vsync) if settings.present_mode == PresentModeChoice::AutoVsync => (
            present_mode_for(vsync, supported, settings.prefer_mailbox),
            None,
        ),
        _ => resolve_present_mode(settings.present_mode, supported),
    }
}

/// Whether a swapchain configured as `config` must be configured again to be `extent` pixels
/// presenting with `mode`. Configuring is not free (it waits for the GPU and recreates the
/// swapchain's images), so the same size and mode asked again, by a resize event that changes
/// nothing or the per-frame vsync setting, leave it be.
fn needs_configure(
    config: &wgpu::SurfaceConfiguration,
    extent: (u32, u32),
    mode: wgpu::PresentMode,
) -> bool {
    (config.width, config.height, config.present_mode) != (extent.0, extent.1, mode)
}

/// The present mode for the player's vsync setting on a surface that offers `supported`: the mode
/// itself when it is offered, else the nearest one that is always there. `Mailbox` falls back to
/// ordinary vsync, adaptive to `Fifo`, and no vsync to the automatic no-vsync pick (`Immediate`,
/// else `Mailbox`, else `Fifo`). Ordinary vsync is `Mailbox` instead when `prefer_mailbox` and the
/// surface offers it: the newest frame replaces a waiting one, so presenting never blocks.
fn present_mode_for(
    mode: VsyncMode,
    supported: &[wgpu::PresentMode],
    prefer_mailbox: bool,
) -> wgpu::PresentMode {
    use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
    let offered = |wanted| supported.contains(&wanted);
    match mode {
        VsyncMode::AutoVsync if prefer_mailbox && offered(Mailbox) => Mailbox,
        VsyncMode::AutoVsync => AutoVsync,
        VsyncMode::Mailbox if offered(Mailbox) => Mailbox,
        VsyncMode::Mailbox => AutoVsync,
        VsyncMode::FifoRelaxed if offered(FifoRelaxed) => FifoRelaxed,
        VsyncMode::FifoRelaxed => Fifo,
        VsyncMode::Immediate if offered(Immediate) => Immediate,
        VsyncMode::Immediate => AutoNoVsync,
    }
}

/// The rounded size of the image [`placement_for`] draws `frame` at in a `window`, within
/// `1..=max` on each side.
fn display_size(window: (u32, u32), frame: (u32, u32), look: ScaleLook, max: u32) -> (u32, u32) {
    let [_, _, width, height] = placement_for(window, frame, look);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a placed image has a finite size that is not negative"
    )]
    let size = (width.round() as u32, height.round() as u32);
    clamp_extent(size, max)
}

/// `extent` limited to `max` on each side, and at least one pixel: a surface cannot be larger than
/// the device's texture limit, nor empty.
fn clamp_extent(extent: (u32, u32), max: u32) -> (u32, u32) {
    let max = max.max(1);
    (extent.0.clamp(1, max), extent.1.clamp(1, max))
}

/// The surface format to render to: `Bgra8UnormSrgb` or `Rgba8UnormSrgb` when
/// offered, else any sRGB format, else the first one.
fn pick_surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::{Bgra8UnormSrgb, Rgba8UnormSrgb};
    formats
        .iter()
        .copied()
        .find(|f| matches!(f, Bgra8UnormSrgb | Rgba8UnormSrgb))
        .or_else(|| formats.iter().copied().find(|f| f.has_srgb_suffix()))
        .or_else(|| formats.first().copied())
}

/// The frame texture's format. The frame holds sRGB-encoded bytes: an sRGB
/// texture decodes them and an sRGB target re-encodes them, while a linear
/// target needs them passed through untouched.
fn frame_texture_format(target: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if target.has_srgb_suffix() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DisplayUniforms {
    display_rect: [f32; 4],
    /// `x` is the filter's code ([`ScaleLook::shader_code`]); the rest pads to 16 bytes.
    sampling: [u32; 4],
    /// `xy` is the frame's size in the game's own pixels; the rest pads to 16 bytes.
    logical_size: [f32; 4],
}

/// The pass's own copy of the frame: uploaded from the CPU, or copied from the scene renderer
/// where its target cannot be sampled as it is.
struct FrameCopy {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

/// The bind groups over the scene renderer's pair of targets, each made the first time its target
/// is shown and kept until the renderer allocates other targets.
#[derive(Default)]
struct TargetGroups {
    /// [`OutputView::targets`] of the pair the groups belong to.
    targets: Option<u64>,
    groups: [Option<wgpu::BindGroup>; 2],
}

/// The sizes of the frame being shown, apart from that of the texture it is sampled from: the
/// scene renderer may draw it at the display's resolution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FrameLayout {
    /// The size the frame is placed in the window by, the same one the pointer is mapped by.
    shown: Option<(u32, u32)>,
    /// The size in the game's own pixels.
    logical: Option<(u32, u32)>,
}

/// What [`DisplayPass::draw`] samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// The pass's [`FrameCopy`].
    Copy,
    /// One of the scene renderer's targets, in place.
    Target(usize),
}

/// The fullscreen pass that scales a frame into a target, and what it samples the frame from.
/// Independent of the window so the tests can render offscreen.
struct DisplayPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    /// Made by the first frame that needs a copy, and dropped while the scene renderer's targets
    /// are sampled in place, so that only one of the two holds VRAM.
    frame: Option<FrameCopy>,
    target_groups: TargetGroups,
    shown: Shown,
    /// The format the frame is sampled as ([`frame_texture_format`]).
    texture_format: wgpu::TextureFormat,
    look: ScaleLook,
    /// Set before each frame is prepared; the default places it by the sampled texture's size.
    layout_of_frame: FrameLayout,
    /// The frame generation and size [`Self::frame`] holds, when the engine numbered it: the same
    /// frame offered again (a 120 Hz display of a still scene) is not converted and uploaded again.
    uploaded: Option<(u64, (u32, u32))>,
    /// How many times a frame was written to the texture, for the tests.
    #[cfg(test)]
    upload_count: u64,
}

impl DisplayPass {
    fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        look: ScaleLook,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("display shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("display.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(size_of::<DisplayUniforms>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("display pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(target.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });
        let sampler = Self::create_sampler(device, look.filter);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("display uniforms"),
            size: size_of::<DisplayUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture_format = frame_texture_format(target);
        Self {
            pipeline,
            layout,
            sampler,
            uniforms,
            frame: None,
            target_groups: TargetGroups::default(),
            shown: Shown::Copy,
            texture_format,
            look,
            layout_of_frame: FrameLayout::default(),
            uploaded: None,
            #[cfg(test)]
            upload_count: 0,
        }
    }

    /// Nearest (the default) keeps pixel art crisp; clamping stops the edges bleeding.
    fn create_sampler(device: &wgpu::Device, filter: wgpu::FilterMode) -> wgpu::Sampler {
        device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("display sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: filter,
            min_filter: filter,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        })
    }

    /// Scales as `look` says from the next [`Self::prepare`] on. A new filter is a new sampler,
    /// and the bind groups that hold it are made again.
    fn set_look(&mut self, device: &wgpu::Device, look: ScaleLook) {
        if look.filter != self.look.filter {
            self.sampler = Self::create_sampler(device, look.filter);
            self.target_groups = TargetGroups::default();
            if let Some(frame) = &mut self.frame {
                frame.bind_group = Self::create_bind_group(
                    device,
                    &self.layout,
                    &self.uniforms,
                    &frame
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default()),
                    &self.sampler,
                );
            }
        }
        self.look = look;
    }

    fn create_texture(
        device: &wgpu::Device,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniforms: &wgpu::Buffer,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Uploads `frame` (reallocating the texture if its size changed) and
    /// positions it in a `viewport` sized target. False if there is nothing to
    /// draw.
    #[cfg(test)]
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &FrameBuffer,
        viewport: (u32, u32),
    ) -> bool {
        self.prepare_generation(device, queue, frame, None, viewport)
    }

    /// [`Self::prepare`] for a frame the engine numbered: a `generation` that is the one already
    /// in the texture (at the same size) skips the conversion and the upload, and only places the
    /// frame in the viewport.
    fn prepare_generation(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &FrameBuffer,
        generation: Option<u64>,
        viewport: (u32, u32),
    ) -> bool {
        let size = (frame.width, frame.height);
        let texels = (size.0 as usize).saturating_mul(size.1 as usize);
        if texels == 0 || frame.pixels.len() < texels {
            return false;
        }
        let texture = self.fit_texture(device, size);
        let stamp = generation.map(|generation| (generation, size));
        if stamp.is_none() || stamp != self.uploaded {
            // `Color` is four RGBA bytes, so the frame's pixels are uploaded as they lie.
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&frame.pixels[..texels]),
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
            self.uploaded = stamp;
            #[cfg(test)]
            {
                self.upload_count += 1;
            }
        }
        self.place(queue, size, viewport);
        true
    }

    /// [`Self::prepare_generation`] for a frame the scene renderer drew in VRAM: its target is
    /// sampled where it is, with no frame on the CPU, no upload, no copy and no texture of the
    /// pass's own. Where `renderer` offers no view in the sampled format (an sRGB window on
    /// OpenGL ES), the frame is copied instead ([`Self::copy_gpu`]).
    fn prepare_gpu(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        encoder: &mut wgpu::CommandEncoder,
        (renderer, generation): (&GpuRenderer, u64),
        viewport: (u32, u32),
    ) -> bool {
        let Some(output) = renderer.output_view(self.texture_format) else {
            return renderer.output().is_some_and(|frame| {
                self.copy_gpu((device, queue), encoder, (frame, generation), viewport)
            });
        };
        self.frame = None;
        self.uploaded = None;
        if self.target_groups.targets != Some(output.targets) {
            self.target_groups = TargetGroups {
                targets: Some(output.targets),
                groups: [None, None],
            };
        }
        let Some(group) = self.target_groups.groups.get_mut(output.target) else {
            return false;
        };
        group.get_or_insert_with(|| {
            Self::create_bind_group(
                device,
                &self.layout,
                &self.uniforms,
                output.view,
                &self.sampler,
            )
        });
        self.shown = Shown::Target(output.target);
        self.place(queue, output.size, viewport);
        true
    }

    /// [`Self::prepare_gpu`] by way of the frame texture: `encoder` copies `frame` (the
    /// renderer's output) into it, GPU to GPU. The same `generation` already copied is not copied
    /// again.
    fn copy_gpu(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        encoder: &mut wgpu::CommandEncoder,
        (frame, generation): (&wgpu::Texture, u64),
        viewport: (u32, u32),
    ) -> bool {
        let size = (frame.width(), frame.height());
        if size.0 == 0 || size.1 == 0 {
            return false;
        }
        let texture = self.fit_texture(device, size);
        let stamp = Some((generation, size));
        if stamp != self.uploaded {
            // Same texel bytes: the frame texture differs at most by its sRGB view.
            encoder.copy_texture_to_texture(
                frame.as_image_copy(),
                texture.as_image_copy(),
                wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
            );
            self.uploaded = stamp;
        }
        self.place(queue, size, viewport);
        true
    }

    /// The frame texture at `size` pixels, made (with its bind group) when there is none or it
    /// has another size, and shown by the next [`Self::draw`]. What was bound of the scene
    /// renderer's targets is let go of.
    fn fit_texture(&mut self, device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
        self.target_groups = TargetGroups::default();
        self.shown = Shown::Copy;
        if self.frame.as_ref().is_some_and(|frame| frame.size != size) {
            self.frame = None;
        }
        let frame = self.frame.get_or_insert_with(|| {
            self.uploaded = None;
            let texture = Self::create_texture(device, size, self.texture_format);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group =
                Self::create_bind_group(device, &self.layout, &self.uniforms, &view, &self.sampler);
            FrameCopy {
                texture,
                bind_group,
                size,
            }
        });
        frame.texture.clone()
    }

    /// Places a frame in a `viewport` sized target, sampled as the look says. `size` is that of
    /// the sampled frame, which is placed by [`FrameLayout::shown`] when the engine gave one.
    fn place(&self, queue: &wgpu::Queue, size: (u32, u32), viewport: (u32, u32)) {
        let shown = self.layout_of_frame.shown.unwrap_or(size);
        let logical = self.layout_of_frame.logical.unwrap_or((0, 0));
        #[allow(clippy::cast_precision_loss, reason = "frame sizes are small")]
        let uniforms = DisplayUniforms {
            display_rect: placement_for(viewport, shown, self.look),
            sampling: [self.look.shader_code(), 0, 0, 0],
            logical_size: [logical.0 as f32, logical.1 as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Clears `target` to black and draws the scaled frame over it.
    fn draw(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("display pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let group = match self.shown {
            Shown::Copy => self.frame.as_ref().map(|frame| &frame.bind_group),
            Shown::Target(target) => self
                .target_groups
                .groups
                .get(target)
                .and_then(Option::as_ref),
        };
        if let Some(group) = group {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The pipelines kept in the user's cache directory, for the scene renderer and this presenter's
/// two passes.
fn open_pipeline_cache(
    device: &wgpu::Device,
    adapter: &wgpu::AdapterInfo,
) -> Option<PipelineCacheFile> {
    let env = |name: &str| std::env::var(name).ok();
    let folder = user_cache_dir(CacheOs::current(), &env)?.join("pipelines");
    let passes = [include_str!("display.wgsl"), include_str!("overlay.wgsl")];
    PipelineCacheFile::open(device, adapter, &folder, &passes)
}

/// Presents the engine's frame through `wgpu`: Vulkan, Metal or DirectX 12,
/// else OpenGL.
pub struct WgpuPresenter {
    // Field order is drop order: the surface goes before the window it draws to.
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    display: DisplayPass,
    overlay: OverlayPass,
    size: PhysicalSize<u32>,
    /// A window size not yet applied to the swapchain. Reconfiguring inside the resize event races
    /// the compositor's own buffer swap; the next `present` applies it just before it acquires.
    pending_resize: Option<PhysicalSize<u32>>,
    look: ScaleLook,
    /// [`PresenterSettings::prefer_mailbox`].
    prefer_mailbox: bool,
    /// What the swapchain was asked for and what the GPU is, for the facts.
    requested: PresentModeChoice,
    supported_modes: Vec<wgpu::PresentMode>,
    adapter_info: wgpu::AdapterInfo,
    /// The compiled pipelines kept between runs, where the adapter can keep them.
    pipeline_cache: Option<PipelineCacheFile>,
}

impl WgpuPresenter {
    /// Sets up the GPU for `window` on the first backend of [`backend_order`] that gives an
    /// adapter. The error is the first backend's.
    pub fn new(window: Arc<Window>, settings: PresenterSettings) -> Result<Self, WgpuInitError> {
        let mut first_error = None;
        for &backends in backend_order(cfg!(target_os = "windows")) {
            match Self::with_backends(window.clone(), settings, backends) {
                Ok(presenter) => return Ok(presenter),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(first_error.unwrap_or_else(|| init_error("request adapter", "no backend to try")))
    }

    fn with_backends(
        window: Arc<Window>,
        settings: PresenterSettings,
        backends: wgpu::Backends,
    ) -> Result<Self, WgpuInitError> {
        // The display handle lets the GL backend open its EGL display on the window's own
        // connection (Wayland or X11); Vulkan, Metal and DX12 ignore it.
        let mut descriptor =
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone()));
        descriptor.backends = backends;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| init_error("create surface", e))?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: settings.power_preference,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .map_err(|e| init_error("request adapter", e))?;
        check_adapter(&adapter.get_info(), settings.allow_cpu_adapter)?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("wolf-desktop"),
            // Where the adapter has it, the compiled pipelines are kept between runs.
            required_features: adapter.features() & wgpu::Features::PIPELINE_CACHE,
            // Downlevel limits run everywhere; the texture size limit is
            // raised to what the adapter has so 4K surfaces configure.
            required_limits: device_limits(adapter.limits()),
            memory_hints: memory_hints(),
            ..Default::default()
        }))
        .map_err(|e| init_error("request device", e))?;

        let capabilities = surface.get_capabilities(&adapter);
        let format = pick_surface_format(&capabilities.formats)
            .ok_or_else(|| init_error("surface format", "the surface supports no format"))?;
        let alpha_mode = capabilities
            .alpha_modes
            .first()
            .copied()
            .ok_or_else(|| init_error("alpha mode", "the surface supports no alpha mode"))?;
        let size = window.inner_size();
        let (present_mode, notice) = initial_present_mode(&settings, &capabilities.present_modes);
        if let Some(notice) = notice {
            eprintln!("notice: {notice}");
        }
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: settings.frame_latency,
            alpha_mode,
            view_formats: vec![],
            // sRGB as before: the frame's bytes are sRGB already, no wide-gamut or HDR output.
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let adapter_info = adapter.get_info();
        let pipeline_cache = open_pipeline_cache(&device, &adapter_info);
        let cache = pipeline_cache.as_ref().map(PipelineCacheFile::cache);
        let display = DisplayPass::new(&device, format, settings.look, cache);
        let overlay = OverlayPass::new(&device, format, cache);
        Ok(Self {
            surface,
            window,
            device,
            queue,
            config,
            display,
            overlay,
            size,
            pending_resize: None,
            look: settings.look,
            prefer_mailbox: settings.prefer_mailbox,
            requested: settings.present_mode,
            supported_modes: capabilities.present_modes,
            adapter_info,
            pipeline_cache,
        })
    }

    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    /// The hardware scene rasterizer on this presenter's own device: a host
    /// drawing its frames with it ([`EngineHost::attach_gpu_renderer`]) is presented by a copy in
    /// VRAM, without a frame rasterized and uploaded by the CPU.
    pub fn scene_renderer(&self) -> GpuRenderer {
        let cache = self.pipeline_cache.as_ref().map(PipelineCacheFile::cache);
        GpuRenderer::new_with_cache(&self.device, &self.queue, cache.cloned())
    }

    /// Writes the pipelines compiled so far to the cache file, on a thread of its own, when they
    /// differ from what it holds. Nothing where the adapter keeps no pipeline cache.
    pub fn save_pipeline_cache(&mut self) {
        if let Some(cache) = &mut self.pipeline_cache {
            cache.save();
        }
    }

    /// The present mode the swapchain was configured with.
    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.config.present_mode
    }

    /// How the game is scaled into the window: the pointer maps through where that draws it.
    pub fn look(&self) -> ScaleLook {
        self.look
    }

    /// Presents as the player's vsync setting says. A `--present-mode` other than the default
    /// wins over it. A change reconfigures the swapchain at once; the same setting is free, so it
    /// can be given on every frame.
    pub fn set_vsync(&mut self, mode: VsyncMode) {
        if self.requested != PresentModeChoice::AutoVsync {
            return;
        }
        let wanted = present_mode_for(mode, &self.supported_modes, self.prefer_mailbox);
        let extent = (self.config.width, self.config.height);
        if needs_configure(&self.config, extent, wanted) {
            self.config.present_mode = wanted;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Scales the game as `look` says from the next frame on (the player's settings).
    pub fn set_look(&mut self, look: ScaleLook) {
        if look != self.look {
            self.display.set_look(&self.device, look);
            self.look = look;
        }
    }

    /// Remembers the new window size; the swapchain is reconfigured by the next [`present`]
    /// instead of inside the resize event, which can crash on a surface still in use by the
    /// compositor. A zero size (minimized) is remembered, and presentation is skipped until it
    /// grows.
    ///
    /// [`present`]: Self::present
    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        self.size = size;
        self.pending_resize = Some(size);
    }

    /// Reconfigures the swapchain to `size`, clamped to the largest texture the device allows.
    /// Does nothing for an empty size or when the swapchain already has it; returns whether it
    /// reconfigured.
    fn apply_size(&mut self, size: PhysicalSize<u32>) -> bool {
        if size.width == 0 || size.height == 0 {
            return false;
        }
        let (width, height) = clamp_extent(
            (size.width, size.height),
            self.device.limits().max_texture_dimension_2d,
        );
        if needs_configure(&self.config, (width, height), self.config.present_mode) {
            self.config.width = width;
            self.config.height = height;
            // The work still using the old swapchain ends first: WSLg's Wayland compositor
            // drops the socket when a surface is reconfigured under frames in flight.
            if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
                eprintln!("Waiting for the GPU before a resize failed: {e}");
            }
            self.surface.configure(&self.device, &self.config);
            return true;
        }
        false
    }

    /// The size in window pixels a frame laid out as `logical_scene` is shown at, under the
    /// current look and the window's latest size: what the scene renderer draws at to need no
    /// scaling here. Each side is at least one pixel and at most the largest texture.
    pub fn target_display_size(&self, logical_scene: (u32, u32)) -> (u32, u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let window = self
            .pending_resize
            .map_or((self.config.width, self.config.height), |size| {
                clamp_extent((size.width, size.height), max)
            });
        display_size(window, logical_scene, self.look, max)
    }

    /// Uploads `host`'s frame (or samples it in VRAM when the scene renderer drew it) and scales
    /// it into the window, then blends the overlay `layer` over it. Skipped while minimized. Reports whether a frame was presented and how long the two
    /// calls that can wait for the display took: acquiring the frame to draw
    /// into, and submitting and presenting it.
    pub fn present(&mut self, host: &EngineHost, layer: &OverlayLayer) -> PresentTiming {
        let none = PresentTiming::default();
        if self.size.width == 0 || self.size.height == 0 {
            return none;
        }
        if let Some(size) = self.pending_resize.take() {
            self.apply_size(size);
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("display encoder"),
            });
        let viewport = (self.config.width, self.config.height);
        let shown = host.shown_frame();
        self.display.layout_of_frame = FrameLayout {
            shown: Some((shown.width, shown.height)).filter(|&(w, h)| w > 0 && h > 0),
            logical: Some(host.scene_size()),
        };
        let prepared = match host.gpu_frame() {
            // The scene renderer drew the frame in VRAM: nothing to upload.
            Some(renderer) => self.display.prepare_gpu(
                (&self.device, &self.queue),
                &mut encoder,
                (renderer, host.frame_generation()),
                viewport,
            ),
            None => self.display.prepare_generation(
                &self.device,
                &self.queue,
                // The frame shown, not the game's own: with "Extend Map" it is the wider map, and
                // the softbuffer presenter and the pointer mapping already go by it.
                host.shown_frame(),
                Some(host.frame_generation()),
                viewport,
            ),
        };
        if !prepared {
            return none;
        }
        let acquiring = Instant::now();
        let mut suboptimal = false;
        let output = match self.surface.get_current_texture() {
            // A suboptimal frame still matches the configuration well enough to draw; the next
            // resize event reconfigures it.
            wgpu::CurrentSurfaceTexture::Success(output) => output,
            wgpu::CurrentSurfaceTexture::Suboptimal(output) => {
                suboptimal = true;
                output
            }
            // The swapchain no longer matches the window: rebuild it and let
            // the next frame draw.
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.pending_resize = None;
                let size = self.size;
                // At the configured size already: the surface itself is stale, rebuild it anyway.
                if !self.apply_size(size) {
                    self.surface.configure(&self.device, &self.config);
                }
                self.queue.submit([encoder.finish()]);
                return none;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                // The frame copy the stamp records still runs, without a present.
                self.queue.submit([encoder.finish()]);
                return none;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                eprintln!("Failed to acquire surface texture: validation error");
                self.queue.submit([encoder.finish()]);
                return none;
            }
        };
        let acquire = acquiring.elapsed();
        let submitting = Instant::now();
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.display.draw(&mut encoder, &view);
        if self.overlay.prepare(&self.device, &self.queue, layer) {
            self.overlay.draw(&mut encoder, &view);
        }
        self.queue.submit([encoder.finish()]);
        // Lets winit request a frame callback, so RedrawRequested follows the
        // compositor's pace (see SoftbufferPresenter::present).
        self.window.pre_present_notify();
        self.queue.present(output);
        PresentTiming {
            shown: true,
            acquire,
            present: submitting.elapsed(),
            suboptimal,
        }
    }

    /// The GPU and swapchain facts for the pacing summary: `(label, value)`.
    pub fn describe(&self) -> Vec<(&'static str, String)> {
        let info = &self.adapter_info;
        vec![
            ("presenter", "wgpu".to_owned()),
            ("backend", format!("{:?}", info.backend)),
            ("adapter", format!("{} ({:?})", info.name, info.device_type)),
            (
                "present mode",
                format!(
                    "requested {}, configured {:?}, resolves to {:?}",
                    self.requested.label(),
                    self.config.present_mode,
                    resolved_present_mode(self.config.present_mode, &self.supported_modes)
                ),
            ),
            (
                "present modes offered",
                format!("{:?}", self.supported_modes),
            ),
            (
                "frame latency",
                format!(
                    "{} (desired maximum; the surface reports no other limit)",
                    self.config.desired_maximum_frame_latency
                ),
            ),
            (
                "scaling",
                format!(
                    "{:?} filter, integer scale {}, stretch {}",
                    self.look.filter,
                    if self.look.integer { "on" } else { "off" },
                    if self.look.stretch { "on" } else { "off" }
                ),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::{PresenterSettings, backend_order, check_adapter, clamp_extent};
    use crate::options::{GpuPower, PacingOptions, RendererChoice};

    fn adapter(device_type: wgpu::DeviceType, name: &str) -> wgpu::AdapterInfo {
        let mut info = wgpu::AdapterInfo::new(device_type, wgpu::Backend::Vulkan);
        info.name = name.to_owned();
        info
    }

    #[test]
    fn the_device_sets_no_video_memory_aside_for_what_a_2d_scene_never_binds() {
        let limits = device_limits(wgpu::Limits::default());
        assert_eq!(limits.max_non_sampler_bindings, DEVICE_BINDINGS);
        assert!(limits.max_non_sampler_bindings <= 16_384);
        let wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: blocks,
        } = memory_hints()
        else {
            panic!("the memory block size is chosen here");
        };
        assert!(blocks.end <= 4 << 20);
    }

    #[test]
    fn a_software_adapter_is_refused_unless_it_is_allowed() {
        let cpu = adapter(wgpu::DeviceType::Cpu, "llvmpipe");
        let error = check_adapter(&cpu, false).expect_err("auto skips a CPU adapter");
        assert_eq!(
            error.to_string(),
            "software adapter llvmpipe skipped under --renderer auto"
        );
        assert!(check_adapter(&cpu, true).is_ok());
        for gpu in [
            wgpu::DeviceType::IntegratedGpu,
            wgpu::DeviceType::DiscreteGpu,
            wgpu::DeviceType::VirtualGpu,
            wgpu::DeviceType::Other,
        ] {
            assert!(
                check_adapter(&adapter(gpu, "gpu"), false).is_ok(),
                "{gpu:?}"
            );
        }
    }

    #[test]
    fn only_an_explicit_wgpu_renderer_allows_a_software_adapter() {
        for (renderer, allowed) in [
            (RendererChoice::Auto, false),
            (RendererChoice::Wgpu, true),
            (RendererChoice::Software, false),
        ] {
            let options = PacingOptions {
                renderer,
                ..PacingOptions::default()
            };
            assert_eq!(
                PresenterSettings::from(&options).allow_cpu_adapter,
                allowed,
                "{renderer:?}"
            );
        }
    }

    #[test]
    fn the_integrated_gpu_is_asked_for_unless_high_power_is() {
        let power = |gpu_power| {
            let options = PacingOptions {
                gpu_power,
                ..PacingOptions::default()
            };
            PresenterSettings::from(&options).power_preference
        };
        assert_eq!(
            PresenterSettings::from(&PacingOptions::default()).power_preference,
            wgpu::PowerPreference::LowPower
        );
        assert_eq!(power(GpuPower::Low), wgpu::PowerPreference::LowPower);
        assert_eq!(
            power(GpuPower::High),
            wgpu::PowerPreference::HighPerformance
        );
    }

    #[test]
    fn windows_tries_direct3d_before_vulkan_and_others_keep_their_order() {
        assert_eq!(
            backend_order(true),
            [
                wgpu::Backends::DX12,
                wgpu::Backends::VULKAN,
                wgpu::Backends::GL
            ]
        );
        assert_eq!(
            backend_order(false),
            [wgpu::Backends::PRIMARY, wgpu::Backends::GL]
        );
    }

    #[test]
    fn clamp_extent_limits_each_side_and_never_empties() {
        assert_eq!(clamp_extent((800, 600), 2048), (800, 600));
        assert_eq!(clamp_extent((9000, 600), 2048), (2048, 600));
        assert_eq!(clamp_extent((600, 9000), 2048), (600, 2048));
        assert_eq!(clamp_extent((0, 5), 2048), (1, 5));
        assert_eq!(clamp_extent((5, 5), 0), (1, 1));
    }

    #[test]
    fn the_players_vsync_setting_falls_back_to_a_mode_every_surface_has() {
        use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
        let all = [Fifo, FifoRelaxed, Mailbox, Immediate];
        for (mode, expected) in [
            (VsyncMode::AutoVsync, Mailbox),
            (VsyncMode::Mailbox, Mailbox),
            (VsyncMode::FifoRelaxed, FifoRelaxed),
            (VsyncMode::Immediate, Immediate),
        ] {
            assert_eq!(present_mode_for(mode, &all, true), expected, "{mode:?}");
        }
        assert_eq!(
            present_mode_for(VsyncMode::AutoVsync, &[Fifo], true),
            AutoVsync
        );
        assert_eq!(
            present_mode_for(VsyncMode::Mailbox, &[Fifo], true),
            AutoVsync
        );
        assert_eq!(
            present_mode_for(VsyncMode::FifoRelaxed, &[Fifo], true),
            Fifo
        );
        assert_eq!(
            present_mode_for(VsyncMode::Immediate, &[Fifo], true),
            AutoNoVsync
        );
        // Ticks that count presented frames need the presentation to wait.
        assert_eq!(
            present_mode_for(VsyncMode::AutoVsync, &all, false),
            AutoVsync
        );
        assert_eq!(present_mode_for(VsyncMode::Mailbox, &all, false), Mailbox);
    }

    /// The settings of a timer-paced window (`prefer_mailbox`) under the default present mode.
    fn startup_settings(vsync: Option<VsyncMode>) -> PresenterSettings {
        let options = PacingOptions {
            tick_source: TickSource::Timer,
            ..PacingOptions::default()
        };
        PresenterSettings {
            vsync,
            ..PresenterSettings::from(&options)
        }
    }

    #[test]
    fn the_first_configure_uses_the_players_vsync_so_the_first_frame_keeps_it() {
        use wgpu::PresentMode::{AutoVsync, Fifo, Immediate, Mailbox};
        let all = [Fifo, Mailbox, Immediate];
        for vsync in [
            VsyncMode::AutoVsync,
            VsyncMode::Mailbox,
            VsyncMode::FifoRelaxed,
            VsyncMode::Immediate,
        ] {
            let settings = startup_settings(Some(vsync));
            let (first, notice) = initial_present_mode(&settings, &all);
            assert_eq!(notice, None);
            // What the first frame's `set_vsync` asks for is what the swapchain already has.
            let per_frame = present_mode_for(vsync, &all, settings.prefer_mailbox);
            assert_eq!(first, per_frame, "{vsync:?}");
            let config = surface_config((640, 480), first);
            assert!(
                !needs_configure(&config, (640, 480), per_frame),
                "{vsync:?}"
            );
        }
        assert_eq!(
            initial_present_mode(&startup_settings(Some(VsyncMode::Immediate)), &all).0,
            Immediate
        );
        // Without the player's setting, the default present mode as before.
        assert_eq!(
            initial_present_mode(&startup_settings(None), &all).0,
            AutoVsync
        );
    }

    #[test]
    fn an_explicit_present_mode_wins_over_the_players_vsync_at_startup() {
        use wgpu::PresentMode::{Fifo, Immediate};
        let settings = PresenterSettings {
            present_mode: PresentModeChoice::Fifo,
            ..startup_settings(Some(VsyncMode::Immediate))
        };
        assert_eq!(initial_present_mode(&settings, &[Fifo, Immediate]).0, Fifo);
    }

    #[test]
    fn the_swapchain_is_configured_again_only_when_its_size_or_mode_changes() {
        use wgpu::PresentMode::{Fifo, Mailbox};
        let config = surface_config((800, 600), Fifo);
        // A resize or scale-factor event that lands on the same size, and the per-frame vsync.
        assert!(!needs_configure(&config, (800, 600), Fifo));
        assert!(needs_configure(&config, (801, 600), Fifo));
        assert!(needs_configure(&config, (800, 599), Fifo));
        assert!(needs_configure(&config, (800, 600), Mailbox));
    }

    fn surface_config(
        extent: (u32, u32),
        present_mode: wgpu::PresentMode,
    ) -> wgpu::SurfaceConfiguration {
        wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            width: extent.0,
            height: extent.1,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        }
    }
    use super::*;
    use pretty_assertions::assert_eq;
    use wgpu::TextureFormat;
    use wolf_render::Color;

    #[test]
    fn letterbox_pillarboxes_a_wide_window() {
        // 4:3 frame in a 16:9 window: full height, bars left and right.
        assert_eq!(
            letterbox((1600, 900), (640, 480)),
            [200.0, 0.0, 1200.0, 900.0]
        );
    }

    #[test]
    fn letterbox_letterboxes_a_tall_window() {
        assert_eq!(
            letterbox((640, 960), (640, 480)),
            [0.0, 240.0, 640.0, 480.0]
        );
    }

    #[test]
    fn letterbox_fills_a_window_of_the_same_aspect_ratio() {
        assert_eq!(
            letterbox((1280, 960), (640, 480)),
            [0.0, 0.0, 1280.0, 960.0]
        );
    }

    #[test]
    fn letterbox_scales_to_fractional_factors() {
        // 1.5x: the 640x480 frame in 1000x720 is 960x720, centered horizontally.
        assert_eq!(
            letterbox((1000, 720), (640, 480)),
            [20.0, 0.0, 960.0, 720.0]
        );
    }

    #[test]
    fn the_view_rect_maps_the_window_onto_the_frame() {
        // 1600 x 900 window, 640 x 480 frame: 1200 x 900 centred, 200 px
        // of bar either side.
        let view = view_rect((1600, 900), (640, 480));
        let map = |x, y| view.map((x, y), (320, 240)).unwrap();
        assert_eq!(map(200.0, 0.0).position, (0, 0));
        assert!(map(200.0, 0.0).inside);
        assert_eq!(map(800.0, 450.0).position, (160, 120));
        assert_eq!(map(1399.0, 899.0).position, (319, 239));
        assert!(map(1399.0, 899.0).inside);
        assert!(!map(1400.0, 450.0).inside, "the right bar");
        assert!(!map(199.0, 450.0).inside, "the left bar");
        // A tall window has bars above and below.
        let tall = view_rect((640, 960), (640, 480));
        let at = |y| tall.map((10.0, y), (640, 480)).unwrap();
        assert_eq!((at(239.0).inside, at(240.0).inside), (false, true));
        assert_eq!((at(719.0).inside, at(720.0).inside), (true, false));
    }

    #[test]
    fn the_view_rect_of_an_empty_window_maps_nowhere() {
        assert_eq!(
            view_rect((0, 480), (640, 480)).logical((1.0, 1.0), (640, 480)),
            None
        );
    }

    #[test]
    fn letterbox_of_an_empty_viewport_or_frame_is_empty() {
        assert_eq!(letterbox((0, 480), (640, 480)), [0.0; 4]);
        assert_eq!(letterbox((640, 0), (640, 480)), [0.0; 4]);
        assert_eq!(letterbox((640, 480), (0, 480)), [0.0; 4]);
        assert_eq!(letterbox((640, 480), (640, 0)), [0.0; 4]);
    }

    #[test]
    fn surface_format_prefers_srgb_bgra_or_rgba() {
        use TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
        assert_eq!(
            pick_surface_format(&[Bgra8Unorm, Rgba8UnormSrgb, Bgra8UnormSrgb]),
            Some(Rgba8UnormSrgb)
        );
        assert_eq!(
            pick_surface_format(&[Rgba8Unorm, Bgra8UnormSrgb]),
            Some(Bgra8UnormSrgb)
        );
    }

    #[test]
    fn surface_format_falls_back_to_any_srgb_then_the_first() {
        use TextureFormat::{Bgra8Unorm, Rgba8Snorm, Rgba8Unorm, Rgba16Float};
        assert_eq!(
            pick_surface_format(&[Bgra8Unorm, Rgba16Float]),
            Some(Bgra8Unorm)
        );
        assert_eq!(
            pick_surface_format(&[Rgba8Snorm, Rgba8Unorm]),
            Some(Rgba8Snorm)
        );
        assert_eq!(pick_surface_format(&[]), None);
    }

    #[test]
    fn frame_texture_matches_the_target_encoding() {
        assert_eq!(
            frame_texture_format(TextureFormat::Bgra8UnormSrgb),
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(
            frame_texture_format(TextureFormat::Bgra8Unorm),
            TextureFormat::Rgba8Unorm
        );
    }

    #[test]
    fn rgba_bytes_follow_pixel_order() {
        let mut frame = FrameBuffer::new(2, 1);
        frame.pixels = vec![Color::rgba(1, 2, 3, 4), Color::rgba(5, 6, 7, 8)];
        let bytes: &[u8] = bytemuck::cast_slice(&frame.pixels);
        assert_eq!(bytes, [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    /// A device without a surface, or `None` where the machine has neither a
    /// GPU nor a software rasterizer (the offscreen tests skip there rather
    /// than fail). A CPU adapter such as llvmpipe is only offered as a fallback.
    fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::default();
        let adapter = [false, true]
            .into_iter()
            .find_map(|force_fallback_adapter| {
                block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    force_fallback_adapter,
                    ..Default::default()
                }))
                .ok()
            })?;
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
    }

    const TARGET_WIDTH: u32 = 64; // 256 bytes a row, as texture readback requires
    const TARGET_HEIGHT: u32 = 32;

    /// Renders `frame` into a 64 x 32 target of `format` and returns its RGBA bytes.
    fn render_offscreen(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &FrameBuffer,
        format: TextureFormat,
    ) -> Vec<u8> {
        render_offscreen_with(device, queue, frame, format, ScaleLook::default())
    }

    fn render_offscreen_with(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &FrameBuffer,
        format: TextureFormat,
        look: ScaleLook,
    ) -> Vec<u8> {
        let mut display = DisplayPass::new(device, format, look, None);
        render_pass(device, queue, &mut display, frame, format)
    }

    /// Renders `frame` through `display` into a 64 x 32 target of `format`.
    fn render_pass(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        display: &mut DisplayPass,
        frame: &FrameBuffer,
        format: TextureFormat,
    ) -> Vec<u8> {
        render_prepared(device, queue, display, format, |display, _| {
            display.prepare(device, queue, frame, (TARGET_WIDTH, TARGET_HEIGHT))
        })
    }

    /// Draws `display` into a test target of `format` once `prepare` (given the frame's encoder)
    /// has prepared it, and reads the target back.
    fn render_prepared(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        display: &mut DisplayPass,
        format: TextureFormat,
        prepare: impl FnOnce(&mut DisplayPass, &mut wgpu::CommandEncoder) -> bool,
    ) -> Vec<u8> {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: TARGET_WIDTH,
                height: TARGET_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test readback"),
            size: u64::from(TARGET_WIDTH * 4 * TARGET_HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        assert!(prepare(display, &mut encoder));
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        display.draw(&mut encoder, &view);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(TARGET_WIDTH * 4),
                    rows_per_image: Some(TARGET_HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: TARGET_WIDTH,
                height: TARGET_HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);

        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).expect("test receiver is alive");
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the test frame");
        receiver
            .recv()
            .expect("map callback ran")
            .expect("readback buffer maps");
        readback
            .slice(..)
            .get_mapped_range()
            .expect("the mapped range is readable")
            .to_vec()
    }

    fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * TARGET_WIDTH + x) * 4) as usize;
        [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
    }

    /// A 2 x 2 frame: red, green / blue, mid gray.
    fn quad() -> FrameBuffer {
        let mut frame = FrameBuffer::new(2, 2);
        frame.pixels = vec![
            Color::RED,
            Color::GREEN,
            Color::BLUE,
            Color::rgb(128, 128, 128),
        ];
        frame
    }

    /// Renders the quad through `format`, checks the 32 x 32 image centered in
    /// the 64 x 32 target (the other pixels black), and returns the gray pixel.
    fn check_quad_layout(format: TextureFormat) -> [u8; 4] {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the offscreen render test");
            return [128, 128, 128, 255];
        };
        let bytes = render_offscreen(&device, &queue, &quad(), format);
        // Margins: pillarbox bars 16 pixels wide on both sides.
        assert_eq!(pixel(&bytes, 0, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 15, 31), [0, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 48, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 63, 31), [0, 0, 0, 255]);
        // Each frame pixel covers a 16 x 16 block, nearest-neighbor.
        assert_eq!(pixel(&bytes, 16, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 31, 15), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 32, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(&bytes, 47, 15), [0, 255, 0, 255]);
        assert_eq!(pixel(&bytes, 16, 16), [0, 0, 255, 255]);
        assert_eq!(pixel(&bytes, 31, 31), [0, 0, 255, 255]);
        pixel(&bytes, 40, 24)
    }

    /// A 2 x 2 frame drawn by `renderer` from `source`, with `tone` applied over it.
    fn draw_frame(renderer: &mut GpuRenderer, source: &FrameBuffer, tone: Option<[i16; 3]>) {
        use wolf_render::gpu::{DrawList, Effect, Paint};
        use wolf_render::texture::{Rect, Texture};
        let size = (source.width, source.height);
        let texture = Texture::from_rgba(size.0, size.1, source.pixels.clone()).unwrap();
        let mut list = DrawList::new(Color::BLACK);
        let texref = list.texture_by_content(&texture);
        list.blit(
            texref,
            Rect::new(0, 0, size.0, size.1),
            (0, 0),
            Paint::PLAIN,
        );
        if let Some(offsets) = tone {
            list.effect(Effect::Tone(offsets.map(i32::from)));
        }
        renderer.render(&list, size);
    }

    /// The renderer's frame, presented through `display` into a test target of `format`.
    fn present_scene(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        display: &mut DisplayPass,
        renderer: &GpuRenderer,
        format: TextureFormat,
    ) -> Vec<u8> {
        render_prepared(device, queue, display, format, |display, encoder| {
            let viewport = (TARGET_WIDTH, TARGET_HEIGHT);
            display.prepare_gpu((device, queue), encoder, (renderer, 1), viewport)
        })
    }

    #[test]
    fn the_scene_renderers_target_is_sampled_in_place_like_an_uploaded_frame() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the direct sampling test");
            return;
        };
        let gpu = (&device, &queue);
        let mut renderer = GpuRenderer::new(&device, &queue);
        draw_frame(&mut renderer, &quad(), None);
        for format in [TextureFormat::Rgba8Unorm, TextureFormat::Rgba8UnormSrgb] {
            let mut display = DisplayPass::new(&device, format, ScaleLook::default(), None);
            let bytes = present_scene(gpu, &mut display, &renderer, format);
            assert_eq!(
                bytes,
                render_offscreen(&device, &queue, &quad(), format),
                "{format:?}"
            );
            let sampled = renderer.output_view(frame_texture_format(format)).is_some();
            assert_eq!(display.frame.is_none(), sampled, "{format:?}");
            assert_eq!(display.shown == Shown::Target(0), sampled, "{format:?}");
        }
    }

    #[test]
    fn a_frame_that_cannot_be_sampled_in_place_is_copied_in_vram() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the scene renderer copy test");
            return;
        };
        let mut renderer = GpuRenderer::new(&device, &queue);
        draw_frame(&mut renderer, &quad(), None);
        let output = renderer.output().expect("a frame");
        for format in [TextureFormat::Rgba8Unorm, TextureFormat::Rgba8UnormSrgb] {
            let mut display = DisplayPass::new(&device, format, ScaleLook::default(), None);
            let bytes =
                render_prepared(&device, &queue, &mut display, format, |display, encoder| {
                    let viewport = (TARGET_WIDTH, TARGET_HEIGHT);
                    display.copy_gpu((&device, &queue), encoder, (output, 1), viewport)
                });
            assert_eq!(
                bytes,
                render_offscreen(&device, &queue, &quad(), format),
                "{format:?}"
            );
            assert_eq!(display.uploaded, Some((1, (2, 2))), "copied, stamped");
            assert_eq!(display.shown, Shown::Copy);
        }
    }

    #[test]
    fn sampling_in_place_follows_the_renderers_targets() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the target tracking test");
            return;
        };
        let gpu = (&device, &queue);
        // A linear target: every backend can sample it in place.
        let format = TextureFormat::Rgba8Unorm;
        let mut renderer = GpuRenderer::new(&device, &queue);
        let mut display = DisplayPass::new(&device, format, ScaleLook::default(), None);
        draw_frame(&mut renderer, &quad(), None);
        present_scene(gpu, &mut display, &renderer, format);
        let first = display.target_groups.groups[0].clone();
        let targets = display.target_groups.targets;

        // Another frame of the same size: the same bind group, the new pixels.
        let mut flat = FrameBuffer::new(2, 2);
        flat.pixels.fill(Color::rgb(10, 20, 30));
        draw_frame(&mut renderer, &flat, None);
        let bytes = present_scene(gpu, &mut display, &renderer, format);
        assert_eq!(pixel(&bytes, 16, 0), [10, 20, 30, 255]);
        assert!(display.target_groups.groups[0] == first);

        // A full-screen effect leaves the frame in the other target.
        // A positive tone is added: +10 takes red from 10 to 20.
        draw_frame(&mut renderer, &flat, Some([10, 0, 0]));
        let bytes = present_scene(gpu, &mut display, &renderer, format);
        assert_eq!(display.shown, Shown::Target(1));
        assert_eq!(pixel(&bytes, 16, 0), [20, 20, 30, 255]);

        // A new size is a new pair of targets: nothing bound to the old one stays.
        let mut wide = FrameBuffer::new(4, 2);
        wide.pixels.fill(Color::rgb(40, 50, 60));
        draw_frame(&mut renderer, &wide, None);
        let bytes = present_scene(gpu, &mut display, &renderer, format);
        assert_eq!(bytes, render_offscreen(&device, &queue, &wide, format));
        assert_ne!(display.target_groups.targets, targets);
        assert!(display.target_groups.groups[1].is_none());
    }

    #[test]
    fn switching_between_the_cpu_and_the_scene_renderer_keeps_one_frame_texture() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the renderer switch test");
            return;
        };
        let gpu = (&device, &queue);
        let format = TextureFormat::Rgba8Unorm;
        let mut renderer = GpuRenderer::new(&device, &queue);
        draw_frame(&mut renderer, &quad(), None);
        let mut display = DisplayPass::new(&device, format, ScaleLook::default(), None);
        assert!(display.frame.is_none(), "nothing before the first frame");

        let uploaded = render_pass(&device, &queue, &mut display, &quad(), format);
        assert!(display.frame.is_some());
        assert_eq!(
            present_scene(gpu, &mut display, &renderer, format),
            uploaded
        );
        assert!(display.frame.is_none(), "the upload texture is dropped");

        assert!(display.prepare_generation(&device, &queue, &quad(), Some(1), (64, 32)));
        assert_eq!(display.shown, Shown::Copy);
        assert_eq!(
            display.target_groups.targets, None,
            "the targets are let go"
        );
        assert_eq!(display.upload_count, 2, "uploaded again");
    }

    #[test]
    fn offscreen_render_letterboxes_through_an_srgb_target() {
        let gray = check_quad_layout(TextureFormat::Rgba8UnormSrgb);
        // sRGB decode then encode round-trips to within a rounding step.
        assert!(gray[0].abs_diff(128) <= 1, "gray was {gray:?}");
        assert_eq!(gray[3], 255);
    }

    #[test]
    fn offscreen_render_passes_bytes_through_a_linear_target() {
        assert_eq!(
            check_quad_layout(TextureFormat::Rgba8Unorm),
            [128, 128, 128, 255]
        );
    }

    #[test]
    fn the_display_size_is_the_placed_image_rounded_within_the_texture_limit() {
        let fit = ScaleLook::default();
        // 320 x 240 in a 1000 x 700 window: 933.3 x 700.
        assert_eq!(display_size((1000, 700), (320, 240), fit, 8192), (933, 700));
        let whole = ScaleLook {
            integer: true,
            ..ScaleLook::default()
        };
        assert_eq!(
            display_size((1000, 700), (320, 240), whole, 8192),
            (640, 480)
        );
        let stretched = ScaleLook {
            stretch: true,
            ..ScaleLook::default()
        };
        assert_eq!(
            display_size((1000, 700), (320, 240), stretched, 8192),
            (1000, 700)
        );
        assert_eq!(display_size((1000, 700), (320, 240), fit, 512), (512, 512));
        assert_eq!(display_size((0, 0), (320, 240), fit, 8192), (1, 1));
    }

    #[test]
    fn the_display_uniforms_keep_the_shader_alignment() {
        // Three `vec4`s, as `display.wgsl` declares them.
        assert_eq!(size_of::<DisplayUniforms>(), 48);
    }

    #[test]
    fn the_lcd_grid_follows_the_games_pixels_on_a_frame_drawn_at_display_size() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no adapter: skipped");
            return;
        };
        let mut frame = FrameBuffer::new(TARGET_WIDTH, TARGET_HEIGHT);
        frame.pixels.fill(Color::rgb(200, 200, 200));
        let format = TextureFormat::Rgba8Unorm;
        let look = ScaleLook {
            effect: PlayerFilter::LcdGrid,
            ..ScaleLook::default()
        };
        let draw = |layout: FrameLayout| {
            let mut display = DisplayPass::new(&device, format, look, None);
            display.layout_of_frame = layout;
            render_pass(&device, &queue, &mut display, &frame, format)
        };
        let red = |shown: &[u8], x: usize| shown[(TARGET_WIDTH as usize + x) * 4];
        // The sampled frame is as large as the target, so by itself it shows no grid.
        let plain = draw(FrameLayout::default());
        assert_eq!(red(&plain, 4), red(&plain, 5));
        // A 16 x 8 game shown four times as large has a gap down the left of every game pixel.
        let grid = draw(FrameLayout {
            shown: Some((16, 8)),
            logical: Some((16, 8)),
        });
        assert!(red(&grid, 4) < red(&grid, 5), "the gap is darker");
        assert_eq!(red(&grid, 5), red(&grid, 6));
    }

    #[test]
    fn whole_factor_placement_scales_by_the_largest_whole_number_that_fits() {
        // 640 x 480 in 1600 x 900: 1x only (900 / 480), centered.
        assert_eq!(
            placement((1600, 900), (640, 480), true),
            [480.0, 210.0, 640.0, 480.0]
        );
        // 1920 x 1080: 2x.
        assert_eq!(
            placement((1920, 1080), (640, 480), true),
            [320.0, 60.0, 1280.0, 960.0]
        );
        // An odd margin is floored so the image sits on whole pixels.
        assert_eq!(
            placement((1001, 481), (320, 240), true),
            [180.0, 0.0, 640.0, 480.0]
        );
    }

    #[test]
    fn a_window_smaller_than_the_frame_is_fitted_not_cropped() {
        assert_eq!(
            placement((320, 240), (640, 480), true),
            letterbox((320, 240), (640, 480))
        );
        assert_eq!(placement((0, 0), (640, 480), true), [0.0; 4]);
    }

    #[test]
    fn without_the_whole_factor_the_placement_is_the_letterbox() {
        assert_eq!(
            placement((1600, 900), (640, 480), false),
            letterbox((1600, 900), (640, 480))
        );
    }

    #[test]
    fn the_whole_factor_view_rect_matches_the_placement() {
        let view = view_rect_with((1920, 1080), (640, 480), true);
        assert_eq!(
            (view.left, view.top, view.width, view.height),
            (320.0, 60.0, 1280.0, 960.0)
        );
        // Window pixel (320, 60) is the frame's top-left corner.
        assert_eq!(view.logical((320.0, 60.0), (640, 480)), Some((0, 0)));
        assert_eq!(
            view.logical((319.0, 60.0), (640, 480)),
            Some((-1, 0)),
            "one window pixel left of the image is outside the frame"
        );
    }

    #[test]
    fn a_present_mode_the_surface_does_not_offer_falls_back_with_a_notice() {
        use wgpu::PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};
        let offered = [Fifo, Immediate];
        assert_eq!(
            resolve_present_mode(PresentModeChoice::Fifo, &offered),
            (Fifo, None)
        );
        assert_eq!(
            resolve_present_mode(PresentModeChoice::Immediate, &offered),
            (Immediate, None)
        );
        let (mode, notice) = resolve_present_mode(PresentModeChoice::Mailbox, &offered);
        assert_eq!(mode, wgpu::PresentMode::AutoVsync);
        let notice = notice.expect("a notice");
        assert!(
            notice.contains("mailbox") && notice.contains("auto-vsync"),
            "{notice}"
        );
        let (mode, notice) = resolve_present_mode(PresentModeChoice::FifoRelaxed, &offered);
        assert_eq!(
            (mode, notice.is_some()),
            (wgpu::PresentMode::AutoVsync, true)
        );
        // The automatic modes are the driver's to resolve: always accepted.
        for choice in [PresentModeChoice::AutoVsync, PresentModeChoice::AutoNoVsync] {
            assert_eq!(
                resolve_present_mode(choice, &[Mailbox]),
                (choice.to_wgpu(), None)
            );
        }
        assert_eq!(
            resolve_present_mode(PresentModeChoice::Mailbox, &[Mailbox, FifoRelaxed]),
            (Mailbox, None)
        );
    }

    #[test]
    fn the_automatic_present_modes_resolve_as_wgpu_documents() {
        use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
        assert_eq!(
            resolved_present_mode(AutoVsync, &[Fifo, FifoRelaxed]),
            FifoRelaxed
        );
        assert_eq!(resolved_present_mode(AutoVsync, &[Fifo, Mailbox]), Fifo);
        assert_eq!(resolved_present_mode(AutoVsync, &[]), Fifo);
        assert_eq!(
            resolved_present_mode(AutoNoVsync, &[Fifo, Mailbox, Immediate]),
            Immediate
        );
        assert_eq!(
            resolved_present_mode(AutoNoVsync, &[Fifo, Mailbox]),
            Mailbox
        );
        assert_eq!(resolved_present_mode(AutoNoVsync, &[Fifo]), Fifo);
        assert_eq!(
            resolved_present_mode(Mailbox, &[Fifo]),
            Mailbox,
            "explicit modes stay"
        );
    }

    #[test]
    fn only_the_queueing_present_modes_wait_for_the_display() {
        use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
        for mode in [AutoVsync, Fifo, FifoRelaxed] {
            assert!(waits_for_display(mode), "{mode:?}");
        }
        for mode in [Mailbox, Immediate, AutoNoVsync] {
            assert!(!waits_for_display(mode), "{mode:?}");
        }
    }

    #[test]
    fn stretch_fills_the_window_whatever_the_frame_shape() {
        assert_eq!(stretch((1600, 900), (640, 480)), [0.0, 0.0, 1600.0, 900.0]);
        assert_eq!(stretch((100, 900), (640, 480)), [0.0, 0.0, 100.0, 900.0]);
        assert_eq!(stretch((0, 900), (640, 480)), [0.0; 4]);
        assert_eq!(stretch((1600, 900), (0, 480)), [0.0; 4]);
        let look = ScaleLook {
            stretch: true,
            ..ScaleLook::default()
        };
        assert_eq!(
            placement_for((1600, 900), (640, 480), look),
            [0.0, 0.0, 1600.0, 900.0]
        );
        let rect = view_rect_stretch((1600, 900), (640, 480));
        assert_eq!((rect.left, rect.top), (0.0, 0.0));
        assert_eq!((rect.width, rect.height), (1600.0, 900.0));
        // The corners of the window are the corners of the frame.
        assert_eq!(rect.logical((0.0, 0.0), (640, 480)), Some((0, 0)));
        assert_eq!(rect.logical((1599.0, 899.0), (640, 480)), Some((639, 479)));
    }

    #[test]
    fn the_looks_without_stretch_place_as_before() {
        let (window, frame) = ((1920, 1080), (640, 480));
        let fit = ScaleLook::default();
        let whole = ScaleLook {
            integer: true,
            ..fit
        };
        assert_eq!(placement_for(window, frame, fit), letterbox(window, frame));
        assert_eq!(
            placement_for(window, frame, whole),
            placement(window, frame, true)
        );
        assert_eq!(
            view_rect_for(window, frame, whole),
            view_rect_with(window, frame, true)
        );
    }

    #[test]
    fn the_players_settings_choose_the_look() {
        let options = PacingOptions::default();
        let with = |scale_mode, filter_mode| PlayerSettings {
            scale_mode,
            filter_mode,
            ..PlayerSettings::default()
        };
        let look = |scale, filter| ScaleLook::of(&options, &with(scale, filter));
        // The defaults are the look the presenter always had.
        assert_eq!(
            look(ScaleMode::AspectFit, PlayerFilter::Nearest),
            ScaleLook::default()
        );
        let whole = look(ScaleMode::IntegerScale, PlayerFilter::Nearest);
        assert!(whole.integer && !whole.stretch);
        let stretched = look(ScaleMode::Stretch, PlayerFilter::Nearest);
        assert!(stretched.stretch && !stretched.integer);
        assert_eq!(
            look(ScaleMode::AspectFit, PlayerFilter::Linear).filter,
            wgpu::FilterMode::Linear
        );
        assert_eq!(stretched.filter, wgpu::FilterMode::Nearest);
    }

    #[test]
    fn every_texture_filter_picks_its_sampler_and_shader_code() {
        let options = PacingOptions::default();
        let expected = [
            (PlayerFilter::Nearest, wgpu::FilterMode::Nearest, 0),
            (PlayerFilter::Linear, wgpu::FilterMode::Linear, 1),
            (PlayerFilter::SharpBilinear, wgpu::FilterMode::Linear, 2),
            (PlayerFilter::CrtScanlines, wgpu::FilterMode::Linear, 3),
            (PlayerFilter::LcdGrid, wgpu::FilterMode::Nearest, 4),
        ];
        for (filter, sampler, code) in expected {
            let settings = PlayerSettings {
                filter_mode: filter,
                ..PlayerSettings::default()
            };
            let look = ScaleLook::of(&options, &settings);
            assert_eq!(look.filter, sampler, "{filter:?}");
            assert_eq!(look.shader_code(), code, "{filter:?}");
        }
    }

    #[test]
    fn a_switch_of_the_command_line_stays_on_under_the_settings() {
        let options = PacingOptions {
            scale_filter: crate::options::ScaleFilter::Linear,
            integer_scale: true,
            ..PacingOptions::default()
        };
        let settings = PlayerSettings {
            scale_mode: ScaleMode::Stretch,
            ..PlayerSettings::default()
        };
        let look = ScaleLook::of(&options, &settings);
        assert_eq!(look.filter, wgpu::FilterMode::Linear);
        assert!(look.integer && !look.stretch, "the whole multiple wins");
    }

    #[test]
    fn a_new_filter_changes_how_the_next_frame_is_sampled() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the set_look test");
            return;
        };
        let format = TextureFormat::Rgba8Unorm;
        let mut display = DisplayPass::new(&device, format, ScaleLook::default(), None);
        let sharp = render_pass(&device, &queue, &mut display, &quad(), format);
        assert_eq!(
            pixel(&sharp, 31, 4),
            [255, 0, 0, 255],
            "nearest keeps the edge"
        );
        let smooth = ScaleLook {
            filter: wgpu::FilterMode::Linear,
            ..ScaleLook::default()
        };
        display.set_look(&device, smooth);
        assert_eq!(display.look, smooth);
        // The same pass, now with the linear sampler, blends across the edge.
        let bytes = render_pass(&device, &queue, &mut display, &quad(), format);
        let across = pixel(&bytes, 31, 4);
        assert!(across[0] > 0 && across[0] < 255, "{across:?}");
    }

    #[test]
    fn linear_filtering_blends_across_a_frame_pixel_boundary() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the filter test");
            return;
        };
        let linear = ScaleLook {
            filter: wgpu::FilterMode::Linear,
            ..ScaleLook::default()
        };
        let bytes =
            render_offscreen_with(&device, &queue, &quad(), TextureFormat::Rgba8Unorm, linear);
        // Away from the boundary the colors are the frame's own.
        assert_eq!(pixel(&bytes, 20, 4), [255, 0, 0, 255]);
        // Across the red / green boundary the pixel is a mixture of the two.
        let across = pixel(&bytes, 31, 4);
        assert!(across[0] > 0 && across[0] < 255, "{across:?}");
        assert!(across[1] > 0 && across[1] < 255, "{across:?}");
    }

    #[test]
    fn prepare_reallocates_the_texture_when_the_frame_size_changes() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the texture reallocation test");
            return;
        };
        let mut display = DisplayPass::new(
            &device,
            TextureFormat::Rgba8UnormSrgb,
            ScaleLook::default(),
            None,
        );
        let held = |display: &DisplayPass| {
            let frame = display.frame.as_ref().expect("a frame texture");
            (frame.size, (frame.texture.width(), frame.texture.height()))
        };
        assert!(display.prepare(&device, &queue, &FrameBuffer::new(2, 2), (64, 32)));
        assert_eq!(held(&display), ((2, 2), (2, 2)));
        assert!(display.prepare(&device, &queue, &FrameBuffer::new(4, 3), (64, 32)));
        assert_eq!(held(&display), ((4, 3), (4, 3)));
    }

    #[test]
    fn prepare_rejects_an_empty_or_short_frame() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the empty frame test");
            return;
        };
        let mut display = DisplayPass::new(
            &device,
            TextureFormat::Rgba8UnormSrgb,
            ScaleLook::default(),
            None,
        );
        assert!(!display.prepare(&device, &queue, &FrameBuffer::new(0, 0), (64, 32)));
        let mut short = FrameBuffer::new(2, 2);
        short.pixels.truncate(3);
        assert!(!display.prepare(&device, &queue, &short, (64, 32)));
    }

    #[test]
    fn a_frame_generation_already_in_the_texture_is_not_uploaded_again() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the generation test");
            return;
        };
        let mut display = DisplayPass::new(
            &device,
            TextureFormat::Rgba8UnormSrgb,
            ScaleLook::default(),
            None,
        );
        let mut frame = FrameBuffer::new(2, 2);
        frame.pixels.fill(Color::rgb(0x11, 0x22, 0x33));
        assert!(display.prepare_generation(&device, &queue, &frame, Some(7), (64, 32)));
        assert_eq!(display.upload_count, 1);
        assert_eq!(display.uploaded, Some((7, (2, 2))));

        // The same generation with other pixels: the texture is kept, nothing is converted.
        frame.pixels.fill(Color::rgb(0x44, 0x55, 0x66));
        assert!(display.prepare_generation(&device, &queue, &frame, Some(7), (64, 32)));
        assert_eq!(display.upload_count, 1);

        // A new generation uploads, and so does a frame the engine did not number.
        assert!(display.prepare_generation(&device, &queue, &frame, Some(8), (64, 32)));
        assert_eq!(display.upload_count, 2);
        assert_eq!(display.uploaded, Some((8, (2, 2))));
        frame.pixels.fill(Color::rgb(0x77, 0x88, 0x99));
        assert!(display.prepare(&device, &queue, &frame, (64, 32)));
        assert_eq!(display.upload_count, 3);
        assert_eq!(display.uploaded, None);
    }
}
