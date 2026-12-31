//! The window and what presents into it. The GPU path ([`GpuPresenter`]) is
//! tried first; when the GPU cannot start (no adapter, no surface, no format
//! that leaves the picture as it is) or gives up later, the CPU path
//! (`SoftPresenter`, softbuffer) takes over for the rest of the window's life.
//! Which one runs is written to the log at error level, the only level the
//! phone's logcat keeps.
//!
//! A window gets one `Presenter`: Android destroys the `ANativeWindow` when the
//! activity stops or folds, and the owner drops the presenter then and builds a
//! new one for the window that comes back (the GPU path is tried again).

use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::dpi::PhysicalSize;
use winit::window::Window;
use wolf_host::{
    EngineHost, FilterMode, OverlayLayer, PortraitPosition, ScaleMode, VsyncMode, composite_onto,
};

use wolf_render::gpu::GpuRenderer;

use crate::gpu::{GpuPresenter, Outcome, set_display_frame_rate};
use crate::gpu_layout::display_size;
use crate::hud::draw_hud;
use crate::input::TouchTracker;
use crate::launcher_scene::LauncherScene;
use wolf_host::scaler::{
    apply_filter_effect, blit_framebuffer_mode, from_surface_pixel, to_surface_pixel,
};

/// Why a window could not be given anything to present with.
#[derive(Debug)]
pub struct PresenterError(String);

impl fmt::Display for PresenterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PresenterError {}

/// How many times a window's GPU presenter may be built again after its
/// surface was lost before the CPU path takes the window.
const MAX_GPU_REBUILDS: u32 = 2;

type SoftSurface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

/// The CPU path: a softbuffer surface the size of the screen, painted and
/// copied by the CPU every frame.
struct SoftPresenter {
    // Field order is drop order: the surface goes before its context.
    surface: SoftSurface,
    context: softbuffer::Context<Arc<Window>>,
}

impl SoftPresenter {
    fn new(window: &Arc<Window>) -> Result<Self, softbuffer::SoftBufferError> {
        let context = softbuffer::Context::new(window.clone())?;
        let surface = softbuffer::Surface::new(&context, window.clone())?;
        Ok(Self { surface, context })
    }

    /// Binds the surface to `size`; true if it took, else a fresh surface
    /// is tried for the window.
    fn resize(&mut self, window: &Arc<Window>, w: NonZeroU32, h: NonZeroU32) -> bool {
        match self.surface.resize(w, h) {
            Ok(()) => true,
            Err(e) => {
                // Folding or unfolding makes the system destroy and recreate
                // the native window; bind a fresh surface to it.
                log::warn!("Failed to resize surface: {e}; re-creating it");
                let rebuilt = softbuffer::Context::new(window.clone()).and_then(|context| {
                    let mut surface = softbuffer::Surface::new(&context, window.clone())?;
                    surface.resize(w, h)?;
                    Ok((context, surface))
                });
                match rebuilt {
                    Ok((context, surface)) => {
                        self.surface = surface;
                        self.context = context;
                        true
                    }
                    Err(e) => {
                        log::warn!("Failed to re-create the surface: {e}");
                        false
                    }
                }
            }
        }
    }

    /// Presents a frame that `paint` draws into the `width` x `height` pixels
    /// of the surface's buffer.
    fn present_with(
        &mut self,
        window: &Window,
        size: PhysicalSize<u32>,
        paint: impl FnOnce(&mut [u32], u32, u32),
    ) {
        let PhysicalSize { width, height } = size;
        if width == 0 || height == 0 {
            return;
        }
        let mut buffer = match self.surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(e) => {
                log::warn!("Failed to acquire surface buffer: {e}");
                return;
            }
        };
        paint(&mut buffer, width, height);
        window.pre_present_notify();
        if let Err(e) = buffer.present() {
            log::warn!("Failed to present frame: {e}");
        }
    }
}

/// What a window presents with now.
enum Backend {
    Gpu(Box<GpuPresenter>),
    Soft(SoftPresenter),
    /// Between giving up one and making the next: the old surface has to be
    /// gone before the window can be bound to a new one.
    Empty,
}

/// The window and its presentation, alive between `Resumed` and `Suspended`.
pub(crate) struct Presenter {
    // Field order is drop order: what draws goes before the window it draws to.
    backend: Backend,
    pub(crate) window: Arc<Window>,
    /// The size the presenter is bound to; zero until the window has one.
    pub(crate) size: PhysicalSize<u32>,
    gpu_rebuilds: u32,
    /// How the player has the game's frame placed on the screen and sampled. A GPU backend
    /// follows both; the CPU path places the frame as asked and copies the nearest texel.
    scale_mode: ScaleMode,
    portrait_position: PortraitPosition,
    /// The row the game starts at or below on an upright screen.
    game_top: u32,
    filter_mode: FilterMode,
    /// How the GPU presents a frame (the player's vsync setting); the CPU path has no choice.
    vsync_mode: VsyncMode,
    /// The refresh rate the system was last asked for on this window; `None` until the first
    /// request, which a new window always gets.
    frame_rate: Option<f32>,
    /// The backend changed since the host was last given its scene renderer
    /// ([`Self::sync_scene_renderer`]): a frame the host drew with the old one is not shown.
    scene_stale: bool,
    /// The last game frame given to [`Self::present`] reached the GPU's swapchain.
    presented: bool,
    /// The GPU took no picture of the last frame, so the display still shows an older one.
    skipped: bool,
    /// The scene renderer of the game being read, built beside it.
    renderer_ahead: BuiltAhead<GpuRenderer>,
    /// When to write the pipeline cache: a little after a game started, once its first screens
    /// compiled what they need.
    cache_due: Option<Instant>,
}

impl Presenter {
    /// Presents into `window` with the GPU if it can, else with softbuffer.
    pub(crate) fn new(window: Arc<Window>) -> Result<Self, PresenterError> {
        let backend = Self::start(&window)?;
        let mut presenter = Self {
            backend,
            size: PhysicalSize::new(0, 0),
            window,
            gpu_rebuilds: 0,
            scale_mode: ScaleMode::default(),
            portrait_position: PortraitPosition::default(),
            game_top: 0,
            filter_mode: FilterMode::default(),
            vsync_mode: VsyncMode::default(),
            frame_rate: None,
            scene_stale: true,
            presented: false,
            skipped: false,
            renderer_ahead: BuiltAhead::default(),
            cache_due: None,
        };
        presenter.resize(presenter.window.inner_size());
        Ok(presenter)
    }

    /// Shows the game's frame placed by `scale` (and, on a portrait screen, by `portrait`) and
    /// sampled by `filter` from the next frame on (the player's settings), starting no higher
    /// than row `top` where there is room. Cheap enough to give on every frame.
    pub(crate) fn set_display(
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
        if let Backend::Gpu(gpu) = &mut self.backend {
            gpu.set_display(scale, portrait, filter, top);
        }
    }

    /// Presents as the player's vsync setting says, from the next frame on. Cheap enough to give
    /// on every frame.
    pub(crate) fn set_vsync(&mut self, mode: VsyncMode) {
        self.vsync_mode = mode;
        if let Backend::Gpu(gpu) = &mut self.backend {
            gpu.set_vsync(mode);
        }
    }

    /// Asks the display for `rate` frames per second (0 for no preference): at once for a new
    /// window, then when the rate changes. Cheap enough to give on every frame.
    pub(crate) fn set_frame_rate(&mut self, rate: f32) {
        if self.frame_rate != Some(rate) {
            self.frame_rate = Some(rate);
            set_display_frame_rate(&self.window, rate);
        }
    }

    /// The size in display pixels a scene of `logical_scene` game pixels is shown at, for a
    /// renderer that draws it at that size; `None` without the GPU, which alone can.
    pub(crate) fn target_display_size(&self, logical_scene: (u32, u32)) -> Option<(u32, u32)> {
        let Backend::Gpu(gpu) = &self.backend else {
            return None;
        };
        Some(display_size(
            logical_scene,
            (self.size.width, self.size.height),
            self.scale_mode,
            self.portrait_position,
            gpu.max_texture_edge(),
        ))
    }

    /// Whether the last frame did not reach the display and has to be given again.
    pub(crate) fn skipped(&self) -> bool {
        self.skipped
    }

    /// Whether the last frame was shown and presenting it waited for the display, which then
    /// paces a front end that asks for the next one at once. False on the CPU path, with a
    /// present mode that does not wait, and after a frame that was not shown.
    pub(crate) fn waits_for_vblank(&self) -> bool {
        self.presented && matches!(&self.backend, Backend::Gpu(gpu) if gpu.waits_for_vblank())
    }

    /// The GPU path, or the CPU path when the GPU cannot start. Logs the choice.
    fn start(window: &Arc<Window>) -> Result<Backend, PresenterError> {
        match GpuPresenter::new(window) {
            Ok(gpu) => {
                log::error!("Presentation: GPU, {}", gpu.summary());
                Ok(Backend::Gpu(Box::new(gpu)))
            }
            Err(gpu_error) => {
                let soft = SoftPresenter::new(window).map_err(|soft_error| {
                    PresenterError(format!("GPU: {gpu_error}; softbuffer: {soft_error}"))
                })?;
                log::error!("Presentation: CPU (softbuffer), the GPU did not start: {gpu_error}");
                Ok(Backend::Soft(soft))
            }
        }
    }

    /// Follows a window that now has `size`. An empty size is ignored: the
    /// window is not laid out yet, and the last real one stays bound.
    pub(crate) fn resize(&mut self, size: PhysicalSize<u32>) {
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            log::debug!(
                "Ignoring an empty window size {}x{}",
                size.width,
                size.height
            );
            return;
        };
        let bound = match &mut self.backend {
            Backend::Gpu(gpu) => {
                let fits = gpu.resize(size);
                if !fits {
                    log::error!(
                        "Presentation: the GPU cannot make textures of {}x{}; using the CPU",
                        size.width,
                        size.height
                    );
                    self.use_cpu();
                    // The CPU surface binds to the size below.
                    return self.resize(size);
                }
                true
            }
            Backend::Soft(soft) => soft.resize(&self.window, w, h),
            Backend::Empty => false,
        };
        if bound {
            self.size = size;
        }
    }

    /// Gives `host` the scene renderer of the GPU backend (the frames are drawn on
    /// the GPU and presented by a copy in VRAM), or takes it back on the CPU path: when the
    /// backend changed, and for a host that was just put in place. Called before each frame is
    /// drawn. Returns whether it did either: what the host drew before is not the frame to show.
    pub(crate) fn sync_scene_renderer(&mut self, host: &mut EngineHost) -> bool {
        let ahead = &mut self.renderer_ahead;
        let renderer = match &self.backend {
            Backend::Gpu(gpu) => Some(|| ahead.take_or(|| gpu.scene_renderer())),
            Backend::Soft(_) | Backend::Empty => None,
        };
        let attached = sync_scene(&mut self.scene_stale, renderer, host);
        if attached {
            self.cache_due = Some(Instant::now() + CACHE_WRITE_AFTER);
        }
        attached
    }

    fn save_pipeline_cache(&mut self) {
        self.cache_due = None;
        if let Backend::Gpu(gpu) = &mut self.backend {
            gpu.save_pipeline_cache();
        }
    }

    /// Builds the scene renderer of the game about to start on another thread, while its files
    /// are read: compiling its shaders takes a phone about a tenth of a second, which the first
    /// frame would otherwise wait for.
    pub(crate) fn prepare_scene_renderer(&mut self) {
        if let Backend::Gpu(gpu) = &self.backend {
            self.renderer_ahead.start(gpu.scene_renderer_builder());
        }
    }

    /// Gives the GPU up for the CPU path, for the rest of this window's life.
    fn use_cpu(&mut self) {
        self.scene_stale = true;
        self.renderer_ahead = BuiltAhead::default();
        self.backend = Backend::Empty;
        match SoftPresenter::new(&self.window) {
            Ok(soft) => {
                log::error!("Presentation: CPU (softbuffer), the GPU path was given up");
                self.backend = Backend::Soft(soft);
            }
            Err(e) => log::error!("Failed to start the CPU presentation: {e}"),
        }
        // The new surface is unbound until the next resize.
        self.size = PhysicalSize::new(0, 0);
    }

    /// The GPU surface is gone with its window: build a new one for the
    /// window, or give up after [`MAX_GPU_REBUILDS`].
    fn rebuild_gpu(&mut self) {
        // The old surface must go before another is bound to the window.
        self.scene_stale = true;
        self.renderer_ahead = BuiltAhead::default();
        self.backend = Backend::Empty;
        self.gpu_rebuilds += 1;
        if self.gpu_rebuilds <= MAX_GPU_REBUILDS
            && let Ok(gpu) = GpuPresenter::new(&self.window)
        {
            log::error!(
                "Presentation: GPU rebuilt ({}), {}",
                self.gpu_rebuilds,
                gpu.summary()
            );
            self.backend = Backend::Gpu(Box::new(gpu));
            self.set_display(
                self.scale_mode,
                self.portrait_position,
                self.filter_mode,
                self.game_top,
            );
            self.set_vsync(self.vsync_mode);
        } else {
            self.use_cpu();
        }
        let size = self.window.inner_size();
        self.resize(size);
    }

    /// Acts on what the GPU said about the frame it was given.
    fn after_gpu(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Presented | Outcome::Skipped => {}
            Outcome::SurfaceLost => self.rebuild_gpu(),
            Outcome::Failed => self.use_cpu_and_bind(),
        }
    }

    fn use_cpu_and_bind(&mut self) {
        self.use_cpu();
        let size = self.window.inner_size();
        self.resize(size);
    }

    /// Scales `host`'s frame into the screen and draws the gamepad over it, then the overlay
    /// `layer` over both.
    pub(crate) fn present(
        &mut self,
        host: &EngineHost,
        tracker: &TouchTracker,
        layer: &OverlayLayer,
    ) {
        if self.cache_due.is_some_and(|due| Instant::now() >= due) {
            self.save_pipeline_cache();
        }
        self.presented = false;
        self.skipped = false;
        let scene = host.gpu_frame().and_then(GpuRenderer::output);
        if scene.is_some() && self.scene_stale {
            // Drawn on the device the backend had before it changed: the next frame is drawn
            // with the new one.
            self.skipped = true;
            return;
        }
        let outcome = match &mut self.backend {
            Backend::Gpu(gpu) => match scene {
                Some(frame) => gpu.present_scene(
                    (frame, host.frame_generation()),
                    host.scene_size(),
                    tracker,
                    layer,
                ),
                None => gpu.present_game(
                    host.shown_frame(),
                    Some(host.frame_generation()),
                    host.scene_size(),
                    tracker,
                    layer,
                ),
            },
            Backend::Soft(soft) => {
                let (scale, portrait, filter, top) = (
                    self.scale_mode,
                    self.portrait_position,
                    self.filter_mode,
                    self.game_top,
                );
                soft.present_with(&self.window, self.size, |buffer, width, height| {
                    let frame = host.shown_frame();
                    let viewport =
                        blit_framebuffer_mode(scale, portrait, top, frame, buffer, width, height);
                    apply_filter_effect(
                        filter,
                        (frame.width, frame.height),
                        viewport,
                        buffer,
                        width,
                    );
                    draw_hud(buffer, width, height, tracker);
                    composite_onto(
                        layer,
                        buffer,
                        width,
                        height,
                        from_surface_pixel,
                        to_surface_pixel,
                    );
                });
                return;
            }
            Backend::Empty => return,
        };
        self.presented = matches!(outcome, Outcome::Presented);
        self.skipped = !self.presented;
        self.after_gpu(outcome);
    }

    /// Whether the game's pictures are backing up behind the graphics chip.
    pub(crate) fn behind(&self) -> bool {
        matches!(&self.backend, Backend::Gpu(gpu) if self.presented && gpu.behind())
    }

    /// Draws the game library over the whole screen, with the settings modal over it while `layer`
    /// has one.
    pub(crate) fn present_launcher(
        &mut self,
        scene: &mut LauncherScene,
        layer: Option<&OverlayLayer>,
    ) {
        if self.cache_due.is_some() {
            self.save_pipeline_cache();
        }
        self.skipped = false;
        let outcome = match &mut self.backend {
            Backend::Gpu(gpu) => gpu.present_launcher(scene, layer),
            Backend::Soft(soft) => {
                soft.present_with(&self.window, self.size, |buffer, width, height| {
                    scene.draw(buffer, width, height);
                    if let Some(layer) = layer {
                        composite_onto(
                            layer,
                            buffer,
                            width,
                            height,
                            from_surface_pixel,
                            to_surface_pixel,
                        );
                    }
                });
                return;
            }
            Backend::Empty => return,
        };
        self.skipped = !matches!(outcome, Outcome::Presented);
        self.after_gpu(outcome);
    }
}

/// How long after a game started its pipelines are written ([`Presenter::sync_scene_renderer`]).
const CACHE_WRITE_AFTER: Duration = Duration::from_secs(5);

/// Something built on a thread of its own before it is needed.
struct BuiltAhead<T>(Option<std::thread::JoinHandle<T>>);

impl<T> Default for BuiltAhead<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> BuiltAhead<T> {
    /// Starts `build`, unless one is already waiting to be taken. A thread that cannot start
    /// leaves the work to [`Self::take_or`].
    fn start(&mut self, build: impl FnOnce() -> T + Send + 'static) {
        if self.0.is_some() {
            return;
        }
        match std::thread::Builder::new()
            .name("scene-renderer".to_owned())
            .spawn(build)
        {
            Ok(thread) => self.0 = Some(thread),
            Err(error) => log::warn!("the scene renderer is built when the game starts: {error}"),
        }
    }

    /// What was built ahead, waiting for it if it is not ready; `build` when nothing was
    /// started, or the thread building it died.
    fn take_or(&mut self, build: impl FnOnce() -> T) -> T {
        self.0
            .take()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_else(build)
    }
}

/// [`Presenter::sync_scene_renderer`] for a backend that makes scene renderers with `renderer`,
/// `None` without the GPU; `changed` says it is not the backend of the last call. Returns whether
/// the renderer of `host` changed.
fn sync_scene(
    changed: &mut bool,
    renderer: Option<impl FnOnce() -> GpuRenderer>,
    host: &mut EngineHost,
) -> bool {
    // A new host has no renderer, whatever put it in place: a game opened from the library.
    if !std::mem::take(changed) && host.has_gpu_renderer() == renderer.is_some() {
        return false;
    }
    match renderer {
        Some(renderer) => host.attach_gpu_renderer(renderer()),
        None => drop(host.detach_gpu_renderer()),
    }
    true
}

#[cfg(test)]
mod tests {
    use wolf_host::AssetLoader;
    use wolf_render::gpu::headless_device;

    use super::*;

    fn new_host() -> EngineHost {
        EngineHost::new(AssetLoader::load_from(None))
    }

    #[test]
    fn every_new_host_is_given_the_scene_renderer_of_the_backend() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let renderer = || GpuRenderer::new(&device, &queue);
        // As a new presenter has it.
        let mut changed = true;
        let mut first = new_host();
        assert!(sync_scene(&mut changed, Some(renderer), &mut first));
        assert!(first.has_gpu_renderer());
        // A game opened again, or another one: the backend is the same, the host is not.
        let mut second = new_host();
        assert!(sync_scene(&mut changed, Some(renderer), &mut second));
        assert!(second.has_gpu_renderer());
        // The GPU given up, then a new host on the CPU path.
        changed = true;
        sync_scene(&mut changed, None::<fn() -> GpuRenderer>, &mut second);
        assert!(!second.has_gpu_renderer());
        let mut third = new_host();
        sync_scene(&mut changed, None::<fn() -> GpuRenderer>, &mut third);
        assert!(!third.has_gpu_renderer());
    }

    #[test]
    fn what_was_built_ahead_is_taken_instead_of_building_again() {
        let mut ahead = BuiltAhead::default();
        ahead.start(|| 1);
        // A second start before the first is taken is not one more build.
        ahead.start(|| 2);
        assert_eq!(ahead.take_or(|| 3), 1);
        assert_eq!(ahead.take_or(|| 3), 3, "taken once");
    }

    #[test]
    fn a_build_ahead_that_died_is_built_again() {
        let mut ahead = BuiltAhead::default();
        ahead.start(|| panic!("the build ahead fails"));
        assert_eq!(ahead.take_or(|| 3), 3);
    }

    #[test]
    fn a_host_that_has_the_scene_renderer_keeps_it() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let renderer = || GpuRenderer::new(&device, &queue);
        let (mut changed, mut host) = (true, new_host());
        sync_scene(&mut changed, Some(renderer), &mut host);
        let generation = host.frame_generation();
        assert!(!sync_scene(&mut changed, Some(renderer), &mut host));
        assert_eq!(host.frame_generation(), generation);
    }

    #[test]
    fn a_new_window_asks_for_the_frame_of_a_still_game_again() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let renderer = || GpuRenderer::new(&device, &queue);
        let (mut changed, mut host) = (true, new_host());
        sync_scene(&mut changed, Some(renderer), &mut host);
        host.render_frame_at(1.0, std::time::Duration::ZERO, None);
        assert!(host.gpu_frame().is_some());
        // The app was left and opened again: the host still has the renderer of the old window.
        changed = true;
        assert!(sync_scene(&mut changed, Some(renderer), &mut host));
        assert!(host.gpu_frame().is_none(), "nothing to show until it draws");
        host.render_frame_at(1.0, std::time::Duration::ZERO, None);
        assert!(host.gpu_frame().is_some());
    }
}
