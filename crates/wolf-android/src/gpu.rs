//! GPU presentation: the engine's 640x480 frame is uploaded as a texture and
//! drawn scaled into the screen by one small quad, the gamepad is blended over
//! it from two small masks, and the launcher's screen (drawn by the CPU as it
//! always was) is shown as a texture of its own. The CPU's share of a frame
//! falls from scaling and copying a screen's worth of pixels (about 5 million
//! on the foldable) to packing the frame's 307 thousand.
//!
//! The scaling is exactly [`blit_framebuffer`](wolf_host::scaler::blit_framebuffer)'s:
//! the viewport is [`Viewport::fit`](wolf_host::scaler::Viewport::fit) and each
//! screen pixel reads the texel `x * source / width` (`frame.wgsl`), so the
//! picture is the same pixels. The arithmetic and the gamepad's masks are in
//! [`gpu_layout`](crate::gpu_layout), where the tests hold them to the
//! softbuffer path's results.
//!
//! # The gamepad: masks, not a screen-sized overlay
//!
//! The gamepad changes only when a finger lands, moves between controls or
//! lifts. Its two clusters (directional control, buttons) are drawn by the same code as the
//! softbuffer path onto small two-channel masks (a gray and a coverage; about a megabyte
//! together at most, two bytes a pixel) when that state changes, and a frame
//! blends them in two more small quads. A screen-sized RGBA overlay would be
//! 20 MB to clear and upload at every touch; this is about a megabyte.
//!
//! # Lifecycle
//!
//! A [`GpuPresenter`] owns the instance's surface for one native window. Android
//! destroys that window on stopping and on folding, so the owner drops the
//! presenter on `Suspended` (the surface must go before the window does) and
//! builds a new one on `Resumed`; rotation only resizes. If the surface is lost
//! without that (a window replaced under us), [`Outcome::SurfaceLost`] tells the
//! owner to build a new presenter, and [`Outcome::Failed`] to give the GPU up.

use layer::LayerOverlay;
#[cfg(test)]
use layer::LayerUniforms;
use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use std::path::PathBuf;
use std::sync::OnceLock;
use winit::dpi::PhysicalSize;
use winit::window::Window;
use wolf_host::{
    FilterMode, LayerRect, LayerSlide, LayerUpload, OverlayLayer, PortraitPosition, ScaleMode,
    VsyncMode,
};

use wolf_host::pipeline_cache::PipelineCacheFile;
use wolf_render::FrameBuffer;
use wolf_render::gpu::GpuRenderer;

use crate::gpu_layout::{FrameUniforms, HudState, PixelRect, pack_frame, pick_surface_format};
use crate::input::TouchTracker;
use crate::launcher_scene::LauncherScene;
use crate::pad_images::{MaskStore, PadImages, Stick};
use stick::StickUniforms;

#[cfg(not(target_endian = "little"))]
compile_error!("the launcher's pixels are uploaded as the bytes of little-endian words");

/// The display rate asked of the system while a game runs, in frames per second. WOLF RPG is a
/// 60 Hz integer-tick engine: every picture, animation and walk step moves on a tick, so a panel
/// that settles on 90 or 120 Hz only repeats frames (and does not share its refresh cycles evenly
/// with the 60 ticks a second, so a scrolling map judders). Asked for 60, the system picks a
/// multiple of it and every game frame is shown for the same number of cycles.
pub(crate) const LOCKED_GAME_FRAME_RATE_HZ: f32 = 60.0;

/// The display rate asked of the system outside a game (the library): no preference, so the
/// panel keeps its smooth scrolling.
pub(crate) const NO_FRAME_RATE_PREFERENCE_HZ: f32 = 0.0;

/// Tells the system which refresh rate the app's frames are meant for, so a variable-rate panel
/// can run at it (`ANativeWindow_setFrameRate`, Android 11 and newer). Returns whether the call
/// was made: false on an older Android, on a window with no native surface and off Android.
pub(crate) fn set_display_frame_rate(window: &Window, rate: f32) -> bool {
    #[cfg(target_os = "android")]
    {
        frame_rate::set_window_frame_rate(window, rate)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (window, rate);
        false
    }
}

/// The NDK's `ANativeWindow_setFrameRate`, looked up when first needed: linking it directly would
/// keep the app from loading on an Android older than 11, where `libandroid.so` lacks it.
#[cfg(target_os = "android")]
mod frame_rate {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    /// `ANATIVEWINDOW_FRAME_RATE_COMPATIBILITY_DEFAULT`: the content looks fine at the display's
    /// rate when it is a multiple of the asked one.
    const COMPATIBILITY_DEFAULT: i8 = 0;

    type SetFrameRate = unsafe extern "C" fn(*mut c_void, f32, i8) -> i32;

    /// The function, `None` where the system has no such call.
    #[allow(unsafe_code)] // The one lookup of a system symbol; see the comments below.
    fn function() -> Option<SetFrameRate> {
        static FUNCTION: OnceLock<Option<SetFrameRate>> = OnceLock::new();
        *FUNCTION.get_or_init(|| {
            // SAFETY: both names are NUL-terminated literals; `dlopen` of the system's own
            // `libandroid.so` (already loaded in the process) and `dlsym` on it have no other
            // requirement. The handle is never closed.
            let symbol = unsafe {
                let library = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW);
                if library.is_null() {
                    return None;
                }
                libc::dlsym(library, c"ANativeWindow_setFrameRate".as_ptr())
            };
            // SAFETY: the NDK declares `int32_t ANativeWindow_setFrameRate(ANativeWindow*, float,
            // int8_t)`, which is `SetFrameRate`; a non-null symbol of that name is that function.
            (!symbol.is_null())
                .then(|| unsafe { std::mem::transmute::<*mut c_void, SetFrameRate>(symbol) })
        })
    }

    /// Asks for `rate` frames per second on `window`'s native surface (0 for no preference).
    #[allow(unsafe_code)] // The one call of the system function; see the comment below.
    pub(super) fn set_window_frame_rate(window: &Window, rate: f32) -> bool {
        let Some(set_frame_rate) = function() else {
            return false;
        };
        let Ok(handle) = window.window_handle() else {
            return false;
        };
        let RawWindowHandle::AndroidNdk(native) = handle.as_raw() else {
            return false;
        };
        // SAFETY: the pointer is the `ANativeWindow` the window handle holds, valid while
        // `handle` (borrowed from `window`) lives; the call only reads it.
        let status =
            unsafe { set_frame_rate(native.a_native_window.as_ptr(), rate, COMPATIBILITY_DEFAULT) };
        if status != 0 {
            log::warn!("ANativeWindow_setFrameRate({rate}) failed: {status}");
        }
        status == 0
    }
}

/// Why the GPU pipeline could not be set up.
#[derive(Debug)]
pub struct GpuInitError(String);

impl fmt::Display for GpuInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GpuInitError {}

fn init_error(stage: &str, cause: impl fmt::Display) -> GpuInitError {
    GpuInitError(format!("{stage}: {cause}"))
}

/// What came of asking for a frame to be presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The frame was drawn and queued for the display.
    Presented,
    /// Nothing was drawn, for now: no size yet, a swapchain that was just
    /// reconfigured, a busy display. The next frame draws.
    Skipped,
    /// The surface does not work any more and reconfiguring did not help for
    /// a while: it is bound to a window that is gone. Build a new presenter.
    SurfaceLost,
    /// The GPU path cannot go on (out of memory, an error it does not name,
    /// frame after frame). Use the CPU path.
    Failed,
}

/// Drives the adapter and device requests, which are ready at once on native
/// targets, without an async runtime.
fn block_on<F: Future>(future: F) -> F::Output {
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

/// Frames in a row the surface may stay outdated or lost, after being configured again, before
/// it is taken for one bound to a window that is gone (half a second at 60 frames a second). A
/// rotation leaves it outdated for a frame or two, until the new size arrives.
const LOST_FRAMES_BEFORE_REBUILD: u32 = 30;

/// Frames in a row that may fail for a reason the GPU does not name (or with no memory) before
/// the GPU path is given up.
const FAILED_FRAMES_BEFORE_CPU: u32 = 10;

/// The two triangles of a quad, as `frame.wgsl` and `hud.wgsl` draw them.
const QUAD_VERTICES: u32 = 6;

/// What `hud.wgsl` reads: where a mask patch is drawn. 32 bytes, as the shader's struct.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct HudUniforms {
    rect: [f32; 4],
    target_size: [f32; 2],
    padding: [f32; 2],
}

/// A bind group layout of a uniform buffer (binding 0) and a texture read by
/// `textureLoad` (binding 1).
fn bind_group_layout(
    device: &wgpu::Device,
    label: &str,
    uniform_size: usize,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(uniform_size as u64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// Where the compiled pipelines are kept; unset (tests), they are compiled every run.
static PIPELINE_FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Keeps the pipelines the GPU driver compiles in `folder`, for the presenters made after this.
#[cfg_attr(not(all(target_os = "android", feature = "entry")), allow(dead_code))]
pub(crate) fn set_pipeline_folder(folder: PathBuf) {
    let _ = PIPELINE_FOLDER.set(folder);
}

/// A pipeline drawing a quad with `source` (`vs_main`, `fs_main`) into targets of `format`.
fn quad_pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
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
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache,
    })
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A 2D texture of `format` that is written by the queue and read by a shader.
fn create_texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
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

fn bind_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
        ],
    })
}

/// The bind group layout of a picture: [`bind_group_layout`]'s uniform buffer (binding 0) and
/// texture (binding 1), the texture now one a sampler may filter, and the sampler (binding 2).
fn picture_bind_group_layout(
    device: &wgpu::Device,
    label: &str,
    uniform_size: usize,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(uniform_size as u64),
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
    })
}

/// The sampler of a picture shown with `filter`. The shader reads it for the filters that blend
/// texels (smooth, sharp and CRT); [`FilterMode::Nearest`] and the LCD grid read the texels
/// directly, as the CPU blit copies them.
fn picture_sampler(device: &wgpu::Device, filter: FilterMode) -> wgpu::Sampler {
    let mode = match filter {
        FilterMode::Nearest | FilterMode::LcdGrid => wgpu::FilterMode::Nearest,
        FilterMode::Linear | FilterMode::SharpBilinear | FilterMode::CrtScanlines => {
            wgpu::FilterMode::Linear
        }
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("picture sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: mode,
        min_filter: mode,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    })
}

fn picture_bind_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    texture: &wgpu::Texture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Writes `bytes` (`bytes_per_texel` each, rows packed) over the whole texture.
fn write_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    (width, height): (u32, u32),
    bytes_per_texel: u32,
    bytes: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_texel * width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// Writes `bytes` (four per texel, rows packed) over the rectangle `rect` of the texture.
fn write_region(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    rect: LayerRect,
    bytes_per_texel: u32,
    bytes: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: rect.x,
                y: rect.y,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_texel * rect.width),
            rows_per_image: Some(rect.height),
        },
        wgpu::Extent3d {
            width: rect.width,
            height: rect.height,
            depth_or_array_layers: 1,
        },
    );
}

/// The texture format of the frame and of the launcher's screen: the bytes of
/// softbuffer's pixels, read without conversion.
const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A picture's texture and the bind group that shows it.
struct Picture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

/// What draws a picture: the pipeline, the layout of its bind groups and the
/// uniform buffer they share (a frame draws one picture).
struct PicturePass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    /// The filter the pictures' bind groups sample with.
    filter: FilterMode,
    sampler: wgpu::Sampler,
}

impl PicturePass {
    fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout =
            picture_bind_group_layout(device, "picture layout", size_of::<FrameUniforms>());
        let pipeline = quad_pipeline(
            device,
            "picture pipeline",
            include_str!("frame.wgsl"),
            &layout,
            target,
            None,
            cache,
        );
        Self {
            pipeline,
            layout,
            uniforms: uniform_buffer(device, "picture uniforms", size_of::<FrameUniforms>()),
            filter: FilterMode::Nearest,
            sampler: picture_sampler(device, FilterMode::Nearest),
        }
    }

    /// Samples with `filter` from now on: the sampler is made again and the pictures (whose bind
    /// groups hold the old one) are dropped for the caller to upload again.
    fn set_filter(&mut self, device: &wgpu::Device, filter: FilterMode) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        self.sampler = picture_sampler(device, filter);
        true
    }

    /// The picture in `slot`, made (or made again) to be `size`.
    fn picture<'a>(
        &self,
        device: &wgpu::Device,
        slot: &'a mut Option<Picture>,
        label: &str,
        size: (u32, u32),
    ) -> &'a Picture {
        if slot.as_ref().is_none_or(|picture| picture.size != size) {
            let texture = create_texture(device, label, size, PICTURE_FORMAT);
            let bind_group = picture_bind_group(
                device,
                label,
                &self.layout,
                &self.uniforms,
                &texture,
                &self.sampler,
            );
            *slot = Some(Picture {
                texture,
                bind_group,
                size,
            });
        }
        slot.as_ref().expect("the picture was just made")
    }
}

/// Alpha blending of a color already multiplied by its alpha, in the target's own encoding,
/// which is what the softbuffer path computes for the gamepad's layers of dark and white glass;
/// the target's alpha stays as it is.
fn premultiplied_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// How the window-sized layer (the settings modal, the diagnostic badge, the gear) is blended over
/// the frame: its pixels are premultiplied (see [`wolf_host::overlay_layer`]), so the source counts
/// in full and the frame behind it by what the source leaves clear, `One, OneMinusSrcAlpha`, for
/// the color and the alpha alike. The same blend as the softbuffer path computes, in the target's
/// own encoding, and no division by the alpha anywhere.
fn layer_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// One quad of the gamepad: a mask texture, or the shapes of a joystick, and what draws it.
struct PadImage {
    /// The mask; `None` for a joystick.
    texture: Option<wgpu::Texture>,
    /// Where the quad lies, and a joystick's shapes.
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// Makes the gamepad's quads on the GPU.
struct PadTextures<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    layout: &'a wgpu::BindGroupLayout,
    stick_layout: &'a wgpu::BindGroupLayout,
    /// The screen the quads are placed on.
    screen: (u32, u32),
}

impl MaskStore for PadTextures<'_> {
    type Image = PadImage;

    fn create(&mut self, rect: PixelRect, mask: &[u8]) -> PadImage {
        let size = (rect.width, rect.height);
        let texture = create_texture(
            self.device,
            "hud mask",
            size,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        write_texture(self.queue, &texture, size, 4, mask);
        let uniforms = uniform_buffer(self.device, "hud uniforms", size_of::<HudUniforms>());
        #[allow(clippy::cast_precision_loss)]
        let data = HudUniforms {
            rect: [
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ],
            target_size: [self.screen.0 as f32, self.screen.1 as f32],
            padding: [0.0; 2],
        };
        self.queue
            .write_buffer(&uniforms, 0, bytemuck::bytes_of(&data));
        let bind_group = bind_group(self.device, "hud mask", self.layout, &uniforms, &texture);
        PadImage {
            texture: Some(texture),
            uniforms,
            bind_group,
        }
    }

    fn write(&mut self, image: &PadImage, area: PixelRect, mask: &[u8]) {
        let Some(texture) = &image.texture else {
            return;
        };
        let rect = LayerRect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        };
        write_region(self.queue, texture, rect, 4, mask);
    }

    fn stick(&mut self, stick: &Stick) -> PadImage {
        let uniforms = uniform_buffer(self.device, "stick uniforms", size_of::<StickUniforms>());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stick"),
            layout: self.stick_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let image = PadImage {
            texture: None,
            uniforms,
            bind_group,
        };
        self.set_stick(&image, stick);
        image
    }

    fn set_stick(&mut self, image: &PadImage, stick: &Stick) {
        let data = StickUniforms::new(stick, self.screen);
        self.queue
            .write_buffer(&image.uniforms, 0, bytemuck::bytes_of(&data));
    }
}

/// The gamepad, drawn over the picture ([`crate::pad_images`]).
struct HudOverlay {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    stick_pipeline: wgpu::RenderPipeline,
    stick_layout: wgpu::BindGroupLayout,
    /// The screen the quads are placed on.
    screen: (u32, u32),
    images: PadImages<PadImage>,
}

impl HudOverlay {
    fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = bind_group_layout(device, "hud layout", size_of::<HudUniforms>());
        let pipeline = quad_pipeline(
            device,
            "hud pipeline",
            include_str!("hud.wgsl"),
            &layout,
            target,
            Some(premultiplied_blend()),
            cache,
        );
        let stick_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stick layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(size_of::<StickUniforms>() as u64),
                },
                count: None,
            }],
        });
        let stick_pipeline = quad_pipeline(
            device,
            "stick pipeline",
            include_str!("stick.wgsl"),
            &stick_layout,
            target,
            Some(premultiplied_blend()),
            cache,
        );
        Self {
            pipeline,
            layout,
            stick_pipeline,
            stick_layout,
            screen: (0, 0),
            images: PadImages::default(),
        }
    }

    /// Makes the quads show `state` on a `screen` sized screen; `None` hides the gamepad.
    fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        state: Option<HudState>,
        screen: (u32, u32),
    ) {
        self.screen = screen;
        let mut textures = PadTextures {
            device,
            queue,
            layout: &self.layout,
            stick_layout: &self.stick_layout,
            screen,
        };
        self.images.update(&mut textures, state, screen);
    }

    /// Draws the gamepad into a pass over a target of the screen's size.
    fn record(&self, render: &mut wgpu::RenderPass<'_>) {
        for quad in self.images.drawn() {
            render.set_pipeline(if quad.image.texture.is_some() {
                &self.pipeline
            } else {
                &self.stick_pipeline
            });
            render.set_bind_group(0, &quad.image.bind_group, &[]);
            if let Some(cut) = quad.cut {
                render.set_scissor_rect(cut.x, cut.y, cut.width, cut.height);
            }
            render.draw(0..QUAD_VERTICES, 0..1);
            if quad.cut.is_some() {
                render.set_scissor_rect(0, 0, self.screen.0, self.screen.1);
            }
        }
    }
}

/// The smallest rectangle holding all of `rects`; `None` for none.
fn bounding(rects: &[LayerRect]) -> Option<LayerRect> {
    rects.iter().copied().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        LayerRect {
            x,
            y,
            width: (a.x + a.width).max(b.x + b.width) - x,
            height: (a.y + a.height).max(b.y + b.height) - y,
        }
    })
}

/// Which texture a frame shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Game,
    Launcher,
}

/// Records the pass that makes a frame: clears `view` to black, draws `picture`
/// into its viewport (the uniforms the pass holds say where) and then the
/// gamepad's patches over it.
fn record_present(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pass: &PicturePass,
    picture: Option<&Picture>,
    hud: &HudOverlay,
    layer: &LayerOverlay,
) {
    let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("present pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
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
    if let Some(picture) = picture {
        render.set_pipeline(&pass.pipeline);
        render.set_bind_group(0, &picture.bind_group, &[]);
        render.draw(0..QUAD_VERTICES, 0..1);
    }
    hud.record(&mut render);
    // The layer is clear outside this rectangle, so blending there would change nothing.
    if let Some(cut) = layer.shown
        && let Some((_, bind_group, _)) = &layer.texture
    {
        render.set_scissor_rect(cut.x, cut.y, cut.width, cut.height);
        render.set_pipeline(&layer.pipeline);
        render.set_bind_group(0, bind_group, &[]);
        render.draw(0..QUAD_VERTICES, 0..1);
    }
}

/// A game frame to copy into the game texture: the frame, then its generation and size.
type PendingCopy<'a> = (&'a wgpu::Texture, (u64, (u32, u32)));

/// Presents the engine's frame and the launcher through `wgpu`: Vulkan, else
/// OpenGL ES.
pub struct GpuPresenter {
    // Field order is drop order: the surface goes before the window it draws to.
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The swapchain is configured for a usable size.
    configured: bool,
    pass: PicturePass,
    hud: HudOverlay,
    layer: LayerOverlay,
    game: Option<Picture>,
    launcher: Option<Picture>,
    /// The library screen the launcher texture holds ([`LauncherScene::frame_to_upload`]).
    launcher_uploaded: Option<(u64, (u32, u32))>,
    /// The generation of the frame the game texture holds ([`EngineHost::frame_generation`]) and
    /// its size, when the texture holds one that can be shown again as it is.
    uploaded: Option<(u64, (u32, u32))>,
    /// The game texture holds a frame the scene renderer drew (red, green, blue), not one the CPU
    /// packed (blue, green, red).
    game_rgb: bool,
    /// The frame, packed for upload; kept to be reused.
    bytes: Vec<u8>,
    /// Whether the graphics chip had finished the picture before the one being drawn.
    progress: Progress,
    /// Frames in a row for which the surface was outdated or lost.
    lost_frames: u32,
    /// Frames in a row that failed otherwise.
    failed_frames: u32,
    /// How the game's frame is placed on the screen (the player's scale mode).
    scale_mode: ScaleMode,
    /// Where the game's frame sits on a portrait screen (the player's portrait position).
    portrait_position: PortraitPosition,
    /// The row the game starts at or below on an upright screen, under the quick bar's handle.
    game_top: u32,
    /// How the game's frame is sampled (the player's filter mode).
    filter_mode: FilterMode,
    /// The present modes the surface offers.
    supported_modes: Vec<wgpu::PresentMode>,
    /// The pipelines the driver compiled, kept between runs ([`set_pipeline_folder`]).
    pipeline_cache: Option<PipelineCacheFile>,
    /// The backend, device and surface format, for the log.
    summary: String,
}

/// How far the graphics chip has got with the pictures handed to it.
#[derive(Debug, Default)]
struct Progress {
    /// Pictures handed to the chip.
    submitted: u64,
    /// The latest one it has finished.
    finished: Arc<AtomicU64>,
    behind: bool,
}

impl Progress {
    /// Before the next picture: notes whether the last one is still being drawn.
    fn look(&mut self, device: &wgpu::Device) {
        // Runs the callbacks of the finished work without waiting for any. A device that cannot
        // be polled answers for itself when the frame is drawn.
        let _ = device.poll(wgpu::PollType::Poll);
        self.behind = self.finished.load(Ordering::Relaxed) < self.submitted;
    }

    /// A picture was handed over.
    fn submitted(&mut self, queue: &wgpu::Queue) {
        self.submitted += 1;
        let (picture, finished) = (self.submitted, Arc::clone(&self.finished));
        queue.on_submitted_work_done(move || finished.store(picture, Ordering::Relaxed));
    }
}

/// The present mode for the player's vsync setting on a surface that offers `supported`: the mode
/// itself when it is offered, else the nearest one that is always there. `Mailbox` falls back to
/// ordinary vsync, adaptive to `Fifo`, and no vsync to the automatic no-vsync pick (`Immediate`,
/// else `Mailbox`, else `Fifo`).
fn present_mode_for(mode: VsyncMode, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
    let offered = |wanted| supported.contains(&wanted);
    match mode {
        VsyncMode::AutoVsync => AutoVsync,
        VsyncMode::Mailbox if offered(Mailbox) => Mailbox,
        VsyncMode::Mailbox => AutoVsync,
        VsyncMode::FifoRelaxed if offered(FifoRelaxed) => FifoRelaxed,
        VsyncMode::FifoRelaxed => Fifo,
        VsyncMode::Immediate if offered(Immediate) => Immediate,
        VsyncMode::Immediate => AutoNoVsync,
    }
}

/// Whether presenting in `mode` waits for the display's vblank.
fn waits_for_vblank(mode: wgpu::PresentMode) -> bool {
    use wgpu::PresentMode::{AutoVsync, Fifo, FifoRelaxed};
    matches!(mode, AutoVsync | Fifo | FifoRelaxed)
}

impl GpuPresenter {
    /// Sets up the GPU for `window`: Vulkan first, OpenGL ES when Vulkan gives
    /// no adapter. Nothing is drawn until [`Self::resize`] gives it a size.
    /// Fails, with the window left unbound, when no usable adapter or surface
    /// format exists; the caller then draws with the CPU.
    pub fn new(window: &Arc<Window>) -> Result<Self, GpuInitError> {
        Self::with_backends(window, wgpu::Backends::PRIMARY).or_else(|primary| {
            Self::with_backends(window, wgpu::Backends::GL)
                .map_err(|gl| GpuInitError(format!("{primary}; OpenGL ES: {gl}")))
        })
    }

    fn with_backends(window: &Arc<Window>, backends: wgpu::Backends) -> Result<Self, GpuInitError> {
        // The display handle lets the OpenGL ES backend open its EGL display; Vulkan ignores it.
        let mut descriptor =
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone()));
        descriptor.backends = backends;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| init_error("create surface", e))?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .map_err(|e| init_error("request adapter", e))?;
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("wolf-android"),
            // Keeps what the driver compiled for the next run, where it can.
            required_features: adapter.features() & wgpu::Features::PIPELINE_CACHE,
            // Downlevel limits run everywhere; the texture size limit is
            // raised to what the adapter has so the foldable's 2344 pixels
            // fit (the downlevel limit is 2048).
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            // A player holds few textures: blocks sized for a large renderer would
            // be left mostly empty.
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| init_error("request device", e))?;
        // The default handler panics, which would end the app; a rejected
        // frame is logged and the next one tried.
        device.on_uncaptured_error(std::sync::Arc::new(|e| log::error!("GPU error: {e}")));

        let capabilities = surface.get_capabilities(&adapter);
        let format = pick_surface_format(&capabilities.formats).ok_or_else(|| {
            init_error(
                "surface format",
                format!(
                    "no Rgba8Unorm or Bgra8Unorm among {:?}; only those leave the gamepad's blend as it is",
                    capabilities.formats
                ),
            )
        })?;
        let alpha_mode = if capabilities
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
        {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            capabilities
                .alpha_modes
                .first()
                .copied()
                .ok_or_else(|| init_error("alpha mode", "the surface supports no alpha mode"))?
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
            // sRGB as before: the frame's bytes are sRGB already, no wide-gamut or HDR output.
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        let pipeline_cache = PIPELINE_FOLDER.get().and_then(|folder| {
            let passes = [
                include_str!("frame.wgsl"),
                include_str!("hud.wgsl"),
                include_str!("stick.wgsl"),
                include_str!("layer.wgsl"),
            ];
            PipelineCacheFile::open(&device, &info, folder, &passes)
        });
        let cache = pipeline_cache.as_ref().map(PipelineCacheFile::cache);
        let pass = PicturePass::new(&device, format, cache);
        let hud = HudOverlay::new(&device, format, cache);
        let layer = LayerOverlay::new(&device, format, cache);
        Ok(Self {
            surface,
            window: window.clone(),
            device,
            queue,
            config,
            configured: false,
            pass,
            hud,
            layer,
            pipeline_cache,
            game: None,
            launcher: None,
            launcher_uploaded: None,
            uploaded: None,
            game_rgb: false,
            progress: Progress::default(),
            bytes: Vec::new(),
            lost_frames: 0,
            failed_frames: 0,
            scale_mode: ScaleMode::default(),
            portrait_position: PortraitPosition::default(),
            game_top: 0,
            filter_mode: FilterMode::default(),
            supported_modes: capabilities.present_modes,
            summary: format!(
                "{:?} {} ({:?}), surface {:?}",
                info.backend, info.name, info.device_type, format
            ),
        })
    }

    /// The backend, the device and the surface format, for the log.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// Shows the game's frame placed by `scale` (and, on a portrait screen, by `portrait`) and
    /// sampled by `filter` from the next frame on (the library screen is always shown one to
    /// one), starting no higher than row `top` where there is room. Cheap when nothing changed.
    pub fn set_display(
        &mut self,
        scale: ScaleMode,
        portrait: PortraitPosition,
        filter: FilterMode,
        top: u32,
    ) {
        self.game_top = top;
        self.scale_mode = scale;
        self.portrait_position = portrait;
        self.filter_mode = filter;
    }

    /// Presents as the player's vsync setting says. A change reconfigures the swapchain at once;
    /// the same setting is free, so it can be given on every frame.
    pub fn set_vsync(&mut self, mode: VsyncMode) {
        let wanted = present_mode_for(mode, &self.supported_modes);
        if wanted == self.config.present_mode {
            return;
        }
        self.config.present_mode = wanted;
        if self.configured {
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Configures the swapchain for the window's new size. A zero size leaves
    /// nothing to draw into: frames are skipped until a real size arrives.
    /// False when the size is more than the device can make a texture of (the
    /// launcher's screen would not fit): use the CPU path.
    pub fn resize(&mut self, size: PhysicalSize<u32>) -> bool {
        if size.width == 0 || size.height == 0 {
            self.configured = false;
            return true;
        }
        let limit = self.device.limits().max_texture_dimension_2d;
        if size.width > limit || size.height > limit {
            self.configured = false;
            return false;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
        self.configured = true;
        self.lost_frames = 0;
        self.failed_frames = 0;
        true
    }

    /// The largest side a texture of this device can have.
    pub fn max_texture_edge(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Whether presenting waits for the display's vblank, so a front end may ask for the next
    /// frame as soon as one is shown.
    pub fn waits_for_vblank(&self) -> bool {
        waits_for_vblank(self.config.present_mode)
    }

    /// Uploads `frame`, scales it into the screen and blends `tracker`'s gamepad and then the
    /// overlay `layer` over it.
    ///
    /// `generation` says which frame of the host `frame` is (`EngineHost::frame_generation`):
    /// the texture already holds it when it is the one uploaded last, at the same size, and then
    /// neither the packing of its pixels nor the upload is done again (a menu open over a frozen
    /// game, a frame drawn again for the gamepad). `None` always uploads.
    pub fn present_game(
        &mut self,
        frame: &FrameBuffer,
        generation: Option<u64>,
        logical: (u32, u32),
        tracker: &TouchTracker,
        layer: &OverlayLayer,
    ) -> Outcome {
        if !self.configured || frame.width == 0 || frame.height == 0 {
            return Outcome::Skipped;
        }
        // The launcher's screen-sized texture is not needed while a game runs.
        if self.launcher.is_some() {
            self.launcher = None;
        }
        let size = (frame.width, frame.height);
        // A new filter is a new sampler, which the pictures' bind groups hold: they are made again.
        if self.pass.set_filter(&self.device, self.filter_mode) {
            self.game = None;
            self.launcher = None;
            self.uploaded = None;
        }
        let current = generation.zip(Some(size)) == self.uploaded && self.game.is_some();
        if !current {
            if pack_frame(frame, &mut self.bytes).is_none() {
                return Outcome::Skipped;
            }
            let picture = self
                .pass
                .picture(&self.device, &mut self.game, "game frame", size);
            write_texture(&self.queue, &picture.texture, size, 4, &self.bytes);
            self.uploaded = generation.map(|generation| (generation, size));
            self.game_rgb = false;
        }
        let screen = (self.config.width, self.config.height);
        self.hud
            .update(&self.device, &self.queue, HudState::of(tracker), screen);
        self.layer
            .update(&self.device, &self.queue, Some(layer), screen);
        self.draw(Shown::Game, size, logical, None)
    }

    /// The hardware scene rasterizer on this presenter's own device: a host
    /// drawing its frames with it is presented by [`Self::present_scene`], a copy in VRAM.
    pub fn scene_renderer(&self) -> GpuRenderer {
        GpuRenderer::new_with_cache(&self.device, &self.queue, self.cache())
    }

    /// [`Self::scene_renderer`], to be run on another thread.
    pub fn scene_renderer_builder(&self) -> impl FnOnce() -> GpuRenderer + Send + use<> {
        let (device, queue, cache) = (self.device.clone(), self.queue.clone(), self.cache());
        move || GpuRenderer::new_with_cache(&device, &queue, cache)
    }

    fn cache(&self) -> Option<wgpu::PipelineCache> {
        self.pipeline_cache
            .as_ref()
            .map(|file| file.cache().clone())
    }

    /// Writes the pipelines compiled so far, on a thread of its own, when they differ from
    /// what the file holds. Nothing without a pipeline cache.
    pub fn save_pipeline_cache(&mut self) {
        if let Some(file) = &mut self.pipeline_cache {
            file.save();
        }
    }

    /// [`Self::present_game`] for a frame the scene renderer drew (`frame`, its output, of the
    /// host's frame `generation`): copied into the game texture GPU to GPU, without packing or
    /// uploading a frame, then scaled, filtered and overlaid as a CPU frame is.
    pub fn present_scene(
        &mut self,
        (frame, generation): (&wgpu::Texture, u64),
        logical: (u32, u32),
        tracker: &TouchTracker,
        layer: &OverlayLayer,
    ) -> Outcome {
        let size = (frame.width(), frame.height());
        if !self.configured || size.0 == 0 || size.1 == 0 {
            return Outcome::Skipped;
        }
        if self.launcher.is_some() {
            self.launcher = None;
        }
        if self.pass.set_filter(&self.device, self.filter_mode) {
            self.game = None;
            self.launcher = None;
            self.uploaded = None;
        }
        let current = Some((generation, size)) == self.uploaded && self.game.is_some();
        // Copied in the command buffer that shows it: one submission a picture fewer.
        let copy = (!current).then(|| {
            self.pass
                .picture(&self.device, &mut self.game, "game frame", size);
            self.game_rgb = true;
            (frame, (generation, size))
        });
        let screen = (self.config.width, self.config.height);
        self.hud
            .update(&self.device, &self.queue, HudState::of(tracker), screen);
        self.layer
            .update(&self.device, &self.queue, Some(layer), screen);
        self.draw(Shown::Game, size, logical, copy)
    }

    /// Draws the library screen at the screen's size and shows it as it is, with the settings
    /// modal over it while `layer` has one.
    pub fn present_launcher(
        &mut self,
        scene: &mut LauncherScene,
        layer: Option<&OverlayLayer>,
    ) -> Outcome {
        if !self.configured {
            return Outcome::Skipped;
        }
        let size = (self.config.width, self.config.height);
        // Whatever game comes next is not the one whose frame the game texture holds.
        self.uploaded = None;
        let held = self.launcher_uploaded.filter(|_| self.launcher.is_some());
        let picture = self
            .pass
            .picture(&self.device, &mut self.launcher, "launcher screen", size);
        if let Some((bytes, generation)) = scene.frame_to_upload(size.0, size.1, held) {
            // The launcher's own buffer, red first: no second frame is made of it.
            write_texture(&self.queue, &picture.texture, size, 4, bytes);
            self.launcher_uploaded = Some((generation, size));
        }
        self.hud.images.clear();
        self.layer.update(&self.device, &self.queue, layer, size);
        self.draw(Shown::Launcher, size, size, None)
    }

    /// Clears the surface, draws the picture and then the gamepad, presents. `copy` is a new
    /// game frame still to be copied into the game texture, with what that texture then holds.
    fn draw(
        &mut self,
        shown: Shown,
        source: (u32, u32),
        logical: (u32, u32),
        copy: Option<PendingCopy<'_>>,
    ) -> Outcome {
        let target = (self.config.width, self.config.height);
        // The library screen is drawn at the screen's size and shown as it is.
        let (scale, portrait, filter, top) = match shown {
            Shown::Game => (
                self.scale_mode,
                self.portrait_position,
                self.filter_mode,
                self.game_top,
            ),
            Shown::Launcher => (
                ScaleMode::AspectFit,
                PortraitPosition::Center,
                FilterMode::Nearest,
                0,
            ),
        };
        // The launcher's frame holds red first, a game's packed one blue first.
        let rgb = shown == Shown::Launcher || self.game_rgb;
        let uniforms = FrameUniforms::new(source, target, scale, portrait)
            .with_top(top)
            .with_filter(filter)
            .with_rgb(rgb)
            .with_logical_source(logical);
        self.queue
            .write_buffer(&self.pass.uniforms, 0, bytemuck::bytes_of(&uniforms));
        // Before the screen is asked for an image: that waits while the chip is behind, and by
        // the time it answers the last picture is done.
        if shown == Shown::Game {
            self.progress.look(&self.device);
        }
        let output = match self.surface.get_current_texture() {
            // A suboptimal frame still matches the configuration well enough to draw.
            wgpu::CurrentSurfaceTexture::Success(output)
            | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
            wgpu::CurrentSurfaceTexture::Outdated => {
                return self.surface_error(SurfaceFault::Stale("outdated"));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return self.surface_error(SurfaceFault::Stale("lost"));
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Outcome::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return self.surface_error(SurfaceFault::Failed("validation error"));
            }
        };
        self.lost_frames = 0;
        self.failed_frames = 0;
        let picture = match shown {
            Shown::Game => self.game.as_ref(),
            Shown::Launcher => self.launcher.as_ref(),
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("present encoder"),
            });
        if let (Some((frame, _)), Some(game)) = (copy, picture) {
            // The same format (`Rgba8Unorm`): the bytes as the scene renderer wrote them.
            encoder.copy_texture_to_texture(
                frame.as_image_copy(),
                game.texture.as_image_copy(),
                frame.size(),
            );
        }
        let picture = picture.filter(|_| !uniforms.is_empty());
        record_present(
            &mut encoder,
            &view,
            &self.pass,
            picture,
            &self.hud,
            &self.layer,
        );
        self.queue.submit([encoder.finish()]);
        // Only now: a picture that got no screen image is copied again with the next one.
        if let Some((_, held)) = copy {
            self.uploaded = Some(held);
        }
        if shown == Shown::Game {
            self.progress.submitted(&self.queue);
        }
        // Lets winit pace `RedrawRequested` by the compositor, as the CPU path does.
        self.window.pre_present_notify();
        self.queue.present(output);
        Outcome::Presented
    }

    /// Whether the graphics chip was still drawing the picture before the last one when that
    /// one was handed to it: pictures are backing up.
    pub(crate) fn behind(&self) -> bool {
        self.progress.behind
    }

    /// What a failed acquire asks for. A swapchain that no longer matches the
    /// window is configured again (on the first failure and every fifth after)
    /// and the frame skipped; if that does not help for
    /// [`LOST_FRAMES_BEFORE_REBUILD`] frames the surface belongs to a window
    /// that is gone. Other failures are tried [`FAILED_FRAMES_BEFORE_CPU`]
    /// times before the GPU is given up.
    fn surface_error(&mut self, fault: SurfaceFault) -> Outcome {
        match fault {
            SurfaceFault::Stale(error) => {
                self.lost_frames += 1;
                if self.lost_frames >= LOST_FRAMES_BEFORE_REBUILD {
                    log::error!(
                        "GPU surface still {error} after {} frames of configuring it again",
                        self.lost_frames
                    );
                    return Outcome::SurfaceLost;
                }
                if self.lost_frames % 5 == 1 {
                    self.surface.configure(&self.device, &self.config);
                }
                Outcome::Skipped
            }
            SurfaceFault::Failed(error) => {
                self.failed_frames += 1;
                if self.failed_frames == 1 {
                    log::error!("GPU surface failed: {error}");
                }
                if self.failed_frames >= FAILED_FRAMES_BEFORE_CPU {
                    return Outcome::Failed;
                }
                Outcome::Skipped
            }
        }
    }
}

/// Why a frame could not be acquired (`wgpu::CurrentSurfaceTexture` without its texture).
#[derive(Clone, Copy, Debug)]
enum SurfaceFault {
    /// The swapchain no longer matches the window (outdated or lost): configure it again.
    Stale(&'static str),
    /// Anything else: counted towards giving the GPU up.
    Failed(&'static str),
}

mod layer;
mod stick;
#[cfg(test)]
mod stick_tests;

#[cfg(test)]
mod tests {

    #[test]
    fn the_layer_is_drawn_in_the_rectangle_holding_all_it_draws() {
        let rect = |x, y, width, height| LayerRect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(bounding(&[]), None);
        assert_eq!(bounding(&[rect(3, 4, 5, 6)]), Some(rect(3, 4, 5, 6)));
        // Apart, overlapping and one inside another, in any order.
        let rects = [rect(90, 2, 10, 8), rect(1, 50, 4, 4), rect(2, 51, 1, 1)];
        assert_eq!(bounding(&rects), Some(rect(1, 2, 99, 52)));
    }

    #[test]
    fn a_game_is_locked_to_sixty_and_the_library_has_no_preference() {
        assert_eq!(super::LOCKED_GAME_FRAME_RATE_HZ, 60.0);
        assert_eq!(super::NO_FRAME_RATE_PREFERENCE_HZ, 0.0);
    }

    #[test]
    fn the_players_vsync_setting_falls_back_to_a_mode_every_surface_has() {
        use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};
        let all = [Fifo, FifoRelaxed, Mailbox, Immediate];
        for (mode, expected) in [
            (VsyncMode::AutoVsync, AutoVsync),
            (VsyncMode::Mailbox, Mailbox),
            (VsyncMode::FifoRelaxed, FifoRelaxed),
            (VsyncMode::Immediate, Immediate),
        ] {
            assert_eq!(present_mode_for(mode, &all), expected, "{mode:?}");
        }
        assert_eq!(present_mode_for(VsyncMode::AutoVsync, &[Fifo]), AutoVsync);
        assert_eq!(present_mode_for(VsyncMode::Mailbox, &[Fifo]), AutoVsync);
        assert_eq!(present_mode_for(VsyncMode::FifoRelaxed, &[Fifo]), Fifo);
        assert_eq!(present_mode_for(VsyncMode::Immediate, &[Fifo]), AutoNoVsync);
        for mode in [AutoVsync, Fifo, FifoRelaxed] {
            assert!(waits_for_vblank(mode), "{mode:?}");
        }
        for mode in [AutoNoVsync, Immediate, Mailbox] {
            assert!(!waits_for_vblank(mode), "{mode:?}");
        }
    }
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_settings_layer_is_blended_as_premultiplied_alpha() {
        let blend = layer_blend();
        for component in [blend.color, blend.alpha] {
            assert_eq!(component.src_factor, wgpu::BlendFactor::One);
            assert_eq!(component.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
            assert_eq!(component.operation, wgpu::BlendOperation::Add);
        }
    }

    /// Parses and validates a shader without a GPU, and returns the size of the
    /// struct its uniform buffer `u` holds, for comparing with the Rust side.
    fn checked(source: &str) -> usize {
        let module = naga::front::wgsl::parse_str(source).expect("the shader parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("the shader validates");
        let entries: Vec<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(entries, ["vs_main", "fs_main"]);
        let uniform = module
            .global_variables
            .iter()
            .find(|(_, global)| global.name.as_deref() == Some("u"))
            .map(|(_, global)| global.ty)
            .expect("the shader has a uniform `u`");
        match module.types[uniform].inner {
            naga::TypeInner::Struct { span, .. } => span as usize,
            ref other => panic!("`u` is {other:?}"),
        }
    }

    #[test]
    fn the_frame_shader_is_valid_and_reads_the_uniforms_as_laid_out() {
        assert_eq!(
            checked(include_str!("frame.wgsl")),
            size_of::<FrameUniforms>()
        );
    }

    #[test]
    fn the_layer_shader_is_valid_and_reads_the_uniforms_as_laid_out() {
        assert_eq!(
            checked(include_str!("layer.wgsl")),
            size_of::<LayerUniforms>()
        );
    }

    #[test]
    fn the_gamepad_shader_is_valid_and_reads_the_uniforms_as_laid_out() {
        assert_eq!(checked(include_str!("hud.wgsl")), size_of::<HudUniforms>());
    }

    #[test]
    fn the_joystick_shader_is_valid_and_reads_the_uniforms_as_laid_out() {
        assert_eq!(
            checked(include_str!("stick.wgsl")),
            size_of::<StickUniforms>()
        );
    }
}
