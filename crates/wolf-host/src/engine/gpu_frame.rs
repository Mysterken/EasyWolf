//! The hardware scene rasterizer's frames.
//!
//! With a [`GpuRenderer`] attached ([`EngineHost::attach_gpu_renderer`]), [`EngineHost::render`]
//! draws the frame as a [`DrawList`] on the GPU instead of rasterizing it on the CPU, and the
//! front end presents the renderer's output ([`EngineHost::gpu_frame`]) without uploading a
//! frame. The list follows the CPU frame step by step:
//!
//! - the map scene in its picture order (Ver 2's seven layers or the legacy insets), drawn by the
//!   translators that share the CPU rasterizer's walks (the map's pieces stretched to their
//!   zoomed places under a map zoom), then the screen tone;
//! - the tap's pulse and the developer overlays, drawn on the CPU into a layer;
//! - the UI scale's enlargement, after a capture of the scene (what `<SCREENSHOT>` reads);
//! - the screen pictures, the flash, the windows (drawn on the CPU into a layer), the pictures
//!   from 100,000, and the transition over the frozen frame.
//!
//! Text and window pictures, the windows and the overlays are drawn by the CPU rasterizer itself
//! into transparent layers that are drawn again only when they change ([`PictureBakes`],
//! [`CroppedLayer`]): their pixels are the oracle's, composited by source-over, which is
//! associative; a text or window picture blended other than normally is baked as what its blend
//! applies to, drawn with the blend, and the rest.
//!
//! With "Subpixel Scrolling" on and a display size given to [`EngineHost::render_frame_at`], a
//! scene frame is drawn on a target of that size instead ([`DisplayFrame`]): the map and its
//! characters at their exact positions, everything laid out in game pixels scaled onto it, and no
//! enlargement pass. The CPU buffers keep their sizes; a read back is sampled down to them.
//!
//! "Extend Map" takes three lists: the wide scene (its pictures inside, toned, the overlays),
//! captured; the game's frame cut from its middle with the screen pictures, the windows and the
//! transition over it, captured; and the frame shown, the wide scene (enlarged by the UI scale)
//! with the game's frame pasted into its middle, as the CPU composes it.
//!
//! The CPU frame buffers are not drawn while the GPU draws: what reads them during a tick (the
//! frozen frame of a transition, a `<SCREENSHOT>` picture) reads the GPU's last frame back first
//! ([`EngineHost::sync_cpu_frame`]).

use std::fmt::Write as _;

use wolf_render::gpu::Paint;
use wolf_render::gpu::scene::SceneQuads;
use wolf_render::gpu::{
    CaptureSlot, DrawList, Effect, Filter, GpuHud, GpuRenderer, KeyCache, QuadPlacement,
    SceneTransform, SubpixelDrift, TextureKey, rule_mask,
};
use wolf_render::{ChoiceLook, CroppedLayer, CursorLook, PictureBakes, Rect, choice_cursor_image};

use super::render::{WindowsPass, extended_inset, recycle};
use super::*;

/// The capture slot holding a transition's frozen frame.
const FROZEN_SLOT: CaptureSlot = CaptureSlot(0);
/// The capture slot holding the scene before the UI scale's enlargement: what
/// [`EngineHost::framebuffer`] holds after a CPU frame.
const SCENE_SLOT: CaptureSlot = CaptureSlot(1);
/// The capture slot holding "Extend Map"'s game frame, its pictures and windows drawn: what
/// [`EngineHost::presentation`] holds after a CPU frame.
const INNER_SLOT: CaptureSlot = CaptureSlot(2);
/// The capture slot holding "Extend Map"'s wide scene: what [`EngineHost::extended_scene`]
/// holds after a CPU frame at a UI scale above 1.
const WIDE_SLOT: CaptureSlot = CaptureSlot(3);

/// The picture slots inside the scene under Ver 2's picture order.
const VER2_SCENE_SLOTS: [PictureSlot; 5] = [
    PictureSlot::UnderneathAll,
    PictureSlot::AbovePanorama,
    PictureSlot::AboveBaseTiles,
    PictureSlot::AboveCharacters,
    PictureSlot::AboveStars,
];
/// The picture slots inside the scene under the legacy picture order.
const LEGACY_SCENE_SLOTS: [PictureSlot; 2] = [PictureSlot::BehindGround, PictureSlot::OverGround];

/// The sizes of a frame: the game's frame, the frame shown, and the UI scale between them.
type FrameSizes = ((u32, u32), (u32, u32), u32);
/// "Extend Map"'s wide camera, and where the game's frame starts in its scene.
type WideScene = (Camera2D, (i32, i32));

/// How long [`EngineHost::prewarm_gpu_sheets`] may spend uploading: a fraction of a frame.
const PREWARM_BUDGET: Duration = Duration::from_millis(2);

/// A scene frame drawn at the display's resolution.
#[derive(Debug, Clone, Copy)]
struct DisplayFrame {
    /// The size of the frame shown on the display (under "Extend Map", the wide scene's).
    target: (u32, u32),
    /// Where the scene's game pixels land on it.
    transform: SceneTransform,
    drift: SubpixelDrift,
}

impl DisplayFrame {
    /// A position in scene pixels on the target, to the nearest whole one.
    fn point(&self, (x, y): (i32, i32)) -> (i32, i32) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "frame coordinates are small"
        )]
        let scaled = |v: i32, by: f32| (v as f32 * by).round() as i32;
        (
            scaled(x, self.transform.scale.0),
            scaled(y, self.transform.scale.1),
        )
    }

    /// A size in scene pixels on the target.
    fn size(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let dim = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        let (width, height) = self.point((dim(width), dim(height)));
        (width.max(1).unsigned_abs(), height.max(1).unsigned_abs())
    }

    /// Where what is laid out on a `surface` of the frame shown (the game's frame `ui_scale`
    /// times) lands on `region` pixels of the target.
    fn screen(&self, region: (u32, u32), surface: (u32, u32), ui_scale: u32) -> QuadPlacement {
        #[expect(
            clippy::cast_precision_loss,
            reason = "frame sizes are small and exact in f32"
        )]
        let (scale, factor) = (
            (
                region.0 as f32 / surface.0.max(1) as f32,
                region.1 as f32 / surface.1.max(1) as f32,
            ),
            ui_scale as f32,
        );
        QuadPlacement {
            scale,
            shift: (self.drift.scroll.0 * factor, self.drift.scroll.1 * factor),
            smooth: true,
        }
    }
}

/// `frame` sampled to `size`, each pixel the one under its center.
fn resample(frame: &FrameBuffer, size: (u32, u32)) -> FrameBuffer {
    let mut out = FrameBuffer::new(size.0, size.1);
    if frame.width == 0 || frame.height == 0 {
        return out;
    }
    let source = |at: u32, count: u32, length: u32| {
        let at = (2 * u64::from(at) + 1) * u64::from(length) / (2 * u64::from(count.max(1)));
        usize::try_from(at).unwrap_or(0)
    };
    let columns: Vec<usize> = (0..size.0)
        .map(|x| source(x, size.0, frame.width))
        .collect();
    for (y, row) in (0..size.1).zip(out.pixels.chunks_mut(size.0.max(1) as usize)) {
        let start = source(y, size.1, frame.height) * frame.width as usize;
        for (pixel, &x) in row.iter_mut().zip(&columns) {
            if let Some(&under) = frame.pixels.get(start + x) {
                *pixel = under;
            }
        }
    }
    out
}

/// A transition rule image as a mask texture.
#[derive(Debug)]
struct RuleMask {
    key: TextureKey,
    size: (u32, u32),
    bytes: Vec<u8>,
}

/// What a frame shows instead of the scene, or the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    /// A load on the first tick fading in: the clear color.
    Veil,
    /// A frozen screen: the frozen frame.
    Held,
    /// Command 130 mode 2's first run: the transition over the cleared screen.
    Hidden,
    /// The scene and what is drawn over it.
    Scene,
}

/// What the window layers were drawn from, so they are drawn again only when it changes.
#[derive(Debug, Default)]
struct WindowCache {
    /// The state of [`GpuFrames::windows`] ([`EngineHost::describe_windows`]); empty when no
    /// window is shown.
    state: String,
    /// The buffer the next state is written into.
    next: String,
    /// Where an additive choice cursor lies on the surface the windows are drawn on; `None`
    /// without one. It moves only when [`Self::state`] changes.
    cursor_box: Option<((i32, i32), (u32, u32))>,
}

/// An additive choice cursor, drawn by the GPU between the windows and the choices' text: its
/// image at full opacity, made once per frame of the cursor and size, and how to draw it now.
#[derive(Debug)]
struct CursorSprite {
    /// What [`Self::image`] was made from: the skin's cursor image, its frame, the box's size
    /// and the corners' scale.
    made_of: (TextureKey, u32, (u32, u32), u32),
    image: Texture,
    key: TextureKey,
    /// Where its top-left lands on the frame shown.
    at: (i32, i32),
    /// How many times the frame shown enlarges it (retro text draws the windows small).
    factor: u32,
    /// The cursor's pulse this frame.
    opacity: u8,
}

impl CursorSprite {
    fn draw<'a>(&'a self, list: &mut DrawList<'a>) {
        let texref = list.texture(self.key, &self.image);
        let whole = Rect::new(0, 0, self.image.width, self.image.height);
        let size = (
            self.image.width.saturating_mul(self.factor),
            self.image.height.saturating_mul(self.factor),
        );
        let paint = Paint {
            blend: wolf_core::picture::BlendMode::Add,
            ..Paint::with_opacity(self.opacity)
        };
        list.stretch(texref, whole, self.at, size, paint);
    }
}

/// The GPU side of the host: the renderer and what the frames keep between them.
#[derive(Debug, Default)]
pub(super) struct GpuFrames {
    renderer: Option<GpuRenderer>,
    keys: KeyCache,
    bakes: PictureBakes,
    windows: Option<CroppedLayer>,
    /// An additive choice cursor, drawn over [`Self::windows`].
    window_cursor: Option<CursorSprite>,
    /// The choices' text an additive cursor lies under.
    window_rows: Option<CroppedLayer>,
    window_cache: WindowCache,
    overlays: Option<CroppedLayer>,
    scratch: FrameBuffer,
    rules: HashMap<String, RuleMask>,
    /// [`EngineHost::frozen_epoch`] of the frozen frame in [`FROZEN_SLOT`].
    frozen_loaded: Option<u64>,
    /// The last frame is the renderer's output (not a CPU frame).
    shows_gpu_frame: bool,
    /// The CPU frame buffers do not hold the last frame yet.
    cpu_stale: bool,
    /// Where the last frame's game frame starts in "Extend Map"'s wide scene; `None` when it had
    /// no wide scene.
    extended: Option<(i32, i32)>,
    /// The last frame was drawn at the display's resolution ([`DisplayFrame`]).
    at_display: bool,
    /// What [`EngineHost::prewarm_gpu_sheets`] last staged: the number of character sheets and
    /// where the tileset's pixels are.
    prewarmed: Option<(usize, usize)>,
    hud: GpuHud,
    #[cfg(test)]
    bakes_done: WindowBakes,
}

/// How often the window layers were drawn.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct WindowBakes {
    windows: u32,
    /// Cursor images made.
    cursor: u32,
}

impl EngineHost {
    /// Draws the frames on the GPU from now on, with `renderer` (made on the front end's own
    /// device, whose surface presents [`Self::gpu_frame`]). The renderer's VRAM follows the
    /// picture budget ([`Self::set_texture_budget`]).
    pub fn attach_gpu_renderer(&mut self, mut renderer: GpuRenderer) {
        renderer.set_budget(self.picture_budget.limit().map(|bytes| bytes as u64));
        // Whatever it drew last, the frames since were not its own.
        renderer.invalidate_frame();
        // The frame shown is another one, rendered or not.
        self.frame_generation = self.frame_generation.wrapping_add(1);
        self.gpu = GpuFrames {
            renderer: Some(renderer),
            ..GpuFrames::default()
        };
    }

    /// Takes the renderer back (its device is going away: a lost surface, the app hidden): the
    /// frames are drawn on the CPU again from the next [`Self::render`] on.
    pub fn detach_gpu_renderer(&mut self) -> Option<GpuRenderer> {
        self.sync_cpu_frame();
        // The CPU draws the videos from their textures.
        self.sync_video_textures();
        self.videos.planes.clear();
        let renderer = self.gpu.renderer.take();
        self.frame_generation = self.frame_generation.wrapping_add(1);
        self.gpu = GpuFrames::default();
        renderer
    }

    /// Draws the current state once with `renderer` and reads that frame back (the size of
    /// [`Self::shown_frame`]), for tools that compare the two rasterizers. The renderer is handed
    /// back. The CPU frame buffers are not written and the host keeps drawing as it did.
    pub fn gpu_snapshot(&mut self, renderer: GpuRenderer) -> (GpuRenderer, Option<FrameBuffer>) {
        let before = std::mem::take(&mut self.gpu);
        self.attach_gpu_renderer(renderer);
        self.render();
        let frame = self.gpu_frame().and_then(GpuRenderer::read_back);
        // Taken out directly: `detach_gpu_renderer` would copy the frame into the CPU buffers.
        let renderer = self.gpu.renderer.take();
        self.gpu = before;
        if self.gpu.renderer.is_none() {
            self.sync_video_textures();
            self.videos.planes.clear();
        }
        self.frame_generation = self.frame_generation.wrapping_add(1);
        (renderer.expect("attached above"), frame)
    }

    /// Whether a GPU renderer is attached.
    pub fn has_gpu_renderer(&self) -> bool {
        self.gpu.renderer.is_some()
    }

    /// The renderer holding the last frame when the GPU drew it (its `output()` is the frame to
    /// present: the size of [`Self::shown_frame`], or of the display size given to
    /// [`Self::render_frame_at`] for a scene drawn at it); `None` when the CPU drew it, in
    /// [`Self::shown_frame`].
    pub fn gpu_frame(&self) -> Option<&GpuRenderer> {
        self.gpu
            .renderer
            .as_ref()
            .filter(|_| self.gpu.shows_gpu_frame)
    }

    /// Builds one more of the scene renderer's pipelines that no frame has needed yet
    /// ([`GpuRenderer::warm_next_pipeline`]); whether none is left to build, which is also the
    /// answer without a renderer. A front end calls it in idle moments once its first frame is on
    /// screen, so that the first fade or blend mode of the game does not stall its frame.
    pub fn warm_gpu_pipeline(&self) -> bool {
        self.gpu
            .renderer
            .as_ref()
            .is_none_or(GpuRenderer::warm_next_pipeline)
    }

    /// What the GPU drew last: the GPU line of the diagnostic HUD. `None` without a renderer.
    pub fn gpu_hud(&self) -> Option<GpuHud> {
        self.gpu.renderer.as_ref().map(|_| self.gpu.hud)
    }

    /// Makes the CPU frame buffers ([`Self::framebuffer`], [`Self::shown_frame`]) hold the last
    /// frame when the GPU drew it, by reading it back (a stall: for the rare frames a host needs
    /// on the CPU, a screenshot or a frozen screen). Does nothing after a CPU frame.
    pub fn sync_cpu_frame(&mut self) {
        if !(self.gpu.shows_gpu_frame && self.gpu.cpu_stale) || self.gpu.renderer.is_none() {
            return;
        }
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let mut shown = self.gpu.renderer.as_ref().and_then(GpuRenderer::read_back);
        if self.gpu.extended.is_some() {
            self.sync_extended_frame(shown, nominal);
        } else if self.ui_scale > 1 {
            let size = (nominal.0 * self.ui_scale, nominal.1 * self.ui_scale);
            if let Some(shown) = shown.take() {
                self.presentation = self.cpu_sized(shown, size);
            }
            self.sync_scene_capture(nominal);
        } else if let Some(shown) = shown {
            self.framebuffer = top_left(&self.cpu_sized(shown, nominal), nominal);
        }
        self.gpu.cpu_stale = false;
        // The frame is in the host's hands now, to change as it likes: the next one is drawn.
        if let Some(renderer) = self.gpu.renderer.as_mut() {
            renderer.invalidate_frame();
        }
    }

    /// [`Self::framebuffer`] from the capture of the scene before the UI scale's enlargement.
    fn sync_scene_capture(&mut self, nominal: (u32, u32)) {
        let scene = self
            .gpu
            .renderer
            .as_ref()
            .and_then(|r| r.read_capture(SCENE_SLOT));
        if let Some(scene) = scene {
            self.framebuffer = top_left(&self.cpu_sized(scene, nominal), nominal);
        }
    }

    /// A frame read back from the renderer at the `size` the CPU buffer holding it has: one drawn
    /// at the display's resolution is sampled down to it.
    fn cpu_sized(&self, frame: FrameBuffer, size: (u32, u32)) -> FrameBuffer {
        if self.gpu.at_display && (frame.width, frame.height) != size {
            resample(&frame, size)
        } else {
            frame
        }
    }

    /// The CPU buffers of an "Extend Map" frame: the frame shown, the game's frame and, at a UI
    /// scale above 1, the wide scene and the scene before the enlargement.
    fn sync_extended_frame(&mut self, shown: Option<FrameBuffer>, nominal: (u32, u32)) {
        let Some(renderer) = self.gpu.renderer.as_ref() else {
            return;
        };
        let (mut inner, mut wide) = (
            renderer.read_capture(INNER_SLOT),
            renderer.read_capture(WIDE_SLOT),
        );
        let mut shown = shown;
        let scale = self.ui_scale.max(1);
        if let Some(size) = self
            .extended_scene
            .as_ref()
            .map(|scene| (scene.width, scene.height))
        {
            let output = (size.0 * scale, size.1 * scale);
            shown = shown.map(|shown| self.cpu_sized(shown, output));
            wide = wide.map(|wide| self.cpu_sized(wide, size));
        }
        let frame = (nominal.0 * scale, nominal.1 * scale);
        inner = inner.map(|inner| self.cpu_sized(inner, frame));
        if self.ui_scale > 1 {
            if let Some(shown) = shown {
                self.extended_output = shown;
            }
            if let Some(inner) = inner {
                self.presentation = inner;
            }
            if wide.is_some() {
                self.extended_scene = wide;
            }
            self.sync_scene_capture(nominal);
        } else {
            if shown.is_some() {
                self.extended_scene = shown;
            }
            if let Some(inner) = inner {
                self.framebuffer = top_left(&inner, nominal);
            }
        }
    }

    /// Gives the renderer's VRAM back under memory pressure: the textures the last frame did not
    /// draw, and at the harder levels the CPU-drawn layers and the scene capture.
    pub(super) fn trim_gpu(&mut self, level: MemoryPressureLevel) {
        let Some(renderer) = self.gpu.renderer.as_mut() else {
            return;
        };
        renderer.trim();
        if level != MemoryPressureLevel::Moderate {
            renderer.drop_capture(SCENE_SLOT);
            renderer.drop_capture(INNER_SLOT);
            renderer.drop_capture(WIDE_SLOT);
            self.gpu.bakes.clear();
            self.gpu.rules.clear();
            self.gpu.scratch = FrameBuffer::default();
        }
    }

    /// Caps the renderer's atlases at the picture budget.
    pub(super) fn set_gpu_budget(&mut self, bytes: Option<usize>) {
        if let Some(renderer) = self.gpu.renderer.as_mut() {
            renderer.set_budget(bytes.map(|bytes| bytes as u64));
        }
    }

    /// [`Self::render`] on the GPU; `false` when there is no renderer (the CPU draws the frame
    /// then).
    pub(super) fn render_on_gpu(&mut self) -> bool {
        let Some(mut renderer) = self.gpu.renderer.take() else {
            return false;
        };
        let before = renderer.output_revision();
        self.draw_gpu_frame(&mut renderer);
        // A frame identical to the one the target holds is not drawn again, and the front end
        // is told so by a frame generation that stays.
        let drawn = renderer.output_revision() != before;
        let stats = renderer.stats();
        self.gpu.renderer = Some(renderer);
        let hud = &mut self.gpu.hud;
        hud.stats = stats;
        if drawn {
            hud.gpu_frames += 1;
            self.frame_generation = self.frame_generation.wrapping_add(1);
        }
        self.gpu.shows_gpu_frame = true;
        self.gpu.cpu_stale = true;
        true
    }

    fn frame_kind(&self) -> FrameKind {
        let screen = &self.events.world.screen_transition;
        if self.boot_veil {
            FrameKind::Veil
        } else if screen.frozen && self.frozen_frame.is_some() {
            FrameKind::Held
        } else if screen.hides_scene() {
            FrameKind::Hidden
        } else {
            FrameKind::Scene
        }
    }

    /// The frame of [`Self::render`], on the GPU.
    fn draw_gpu_frame(&mut self, renderer: &mut GpuRenderer) {
        self.sync_text_variables();
        let scale = self.ui_scale.max(1);
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let shown = (nominal.0 * scale, nominal.1 * scale);
        // The CPU buffers keep the sizes the front ends lay the frame out by.
        if scale > 1 && (self.presentation.width, self.presentation.height) != shown {
            self.presentation.reset(shown.0, shown.1, self.clear_color);
        }
        self.gpu.extended = None;
        self.gpu.at_display = false;
        let wide = self.extended_scene.take();
        self.prepare_transition(renderer);
        let kind = self.frame_kind();
        if kind == FrameKind::Scene {
            self.extended_scene = wide;
            self.draw_gpu_scene(renderer, (nominal, shown, scale));
        } else {
            // The startup picture stands in for the blank veil; taken out of the host so the
            // list can borrow it beside the host.
            let loading = (kind == FrameKind::Veil)
                .then(|| self.boot_loading_texture.take())
                .flatten();
            let mut list = DrawList::new(self.clear_color);
            if let Some(picture) = &loading {
                let texture = list.texture_by_content(picture);
                let whole = Rect::new(0, 0, picture.width, picture.height);
                list.stretch(texture, whole, (0, 0), nominal, Paint::PLAIN);
            }
            if scale > 1 && kind != FrameKind::Held {
                list.effect(Effect::Capture(SCENE_SLOT));
                if loading.is_some() {
                    list.effect(Effect::Upscale(scale));
                }
            }
            match kind {
                FrameKind::Held => list.effect(Effect::Transition {
                    frozen: FROZEN_SLOT,
                    alpha: u8::MAX,
                }),
                FrameKind::Hidden => self.push_transition(&mut list),
                FrameKind::Veil | FrameKind::Scene => {}
            }
            renderer.render_if_changed(&list, shown);
            if loading.is_some() {
                self.boot_loading_texture = loading;
            }
        }
    }

    /// Loads the frozen frame into its capture slot when it changed, and turns the transition's
    /// rule image into a mask once.
    fn prepare_transition(&mut self, renderer: &mut GpuRenderer) {
        if let Some(frozen) = &self.frozen_frame
            && self.gpu.frozen_loaded != Some(self.frozen_epoch)
        {
            renderer.load_capture(FROZEN_SLOT, frozen);
            self.gpu.frozen_loaded = Some(self.frozen_epoch);
        }
        let world = &self.events.world;
        let Some(file) = world
            .screen_transition
            .overlay()
            .and_then(|overlay| overlay.image)
            .and_then(|row| world.transition_image_file(row))
        else {
            return;
        };
        if self.gpu.rules.contains_key(&file) {
            return;
        }
        if let Some(Some(rule)) = self.transition_images.get(&file) {
            let bytes = rule_mask(rule);
            let size = (rule.width, rule.height);
            let key = TextureKey::of_mask(size, &bytes);
            self.gpu.rules.insert(file, RuleMask { key, size, bytes });
        }
    }

    /// The scene frame: the layers drawn on the CPU first (only those that changed), then the
    /// draw lists.
    fn draw_gpu_scene(&mut self, renderer: &mut GpuRenderer, sizes: FrameSizes) {
        let (nominal, shown, scale) = sizes;
        let prep = Stopwatch::start();
        self.set_font_variables();
        let (shaken, wide) = self.scene_cameras();
        let extended = wide.map(|wide| {
            let inset = extended_inset(&wide, nominal);
            (wide, inset)
        });
        self.size_extended_buffers(extended.as_ref().map(|(wide, _)| wide), scale);
        self.gpu.extended = extended.as_ref().map(|&(_, inset)| inset);
        let scene_size = extended.as_ref().map_or(nominal, |(wide, _)| {
            (wide.viewport_width, wide.viewport_height)
        });
        let display = self.display_frame(renderer.max_texture_size(), scene_size);
        self.gpu.at_display = display.is_some();
        // The scene is drawn at the wide scene's size, its pictures placed from the inset.
        let (camera, scene_frame, origin) = match &extended {
            Some((wide, inset)) => (wide, (wide.viewport_width, wide.viewport_height), *inset),
            None => (&shaken, nominal, (0, 0)),
        };
        let scene_slots: &[PictureSlot] = if self.picture_order == PictureOrder::AfterScene {
            &VER2_SCENE_SLOTS
        } else {
            &LEGACY_SCENE_SLOTS
        };
        self.bake_pictures(scene_slots, (1, origin), scene_frame);
        self.bake_pictures(&[PictureSlot::AfterScene], (scale, (0, 0)), shown);
        self.bake_overlays(camera, scene_frame);
        let windows = Stopwatch::start();
        self.bake_windows(shown);
        self.phase_work.ui_us = windows.elapsed_us().unwrap_or(0);
        self.bake_pictures(&[PictureSlot::AfterWindows], (scale, (0, 0)), shown);
        let prep_us = prep.elapsed_us().unwrap_or(0);
        self.phase_work.scene_prep_us = self
            .phase_work
            .scene_prep_us
            .saturating_add(prep_us.saturating_sub(self.phase_work.ui_us));
        self.draw_scene_list(renderer, (&shaken, extended.as_ref()), (sizes, display));
        // Every picture of the frame is drawn: the text pictures it did not draw are let go.
        self.text_cache.get_mut().end_frame();
        self.gpu.bakes.end_frame();
    }

    /// How this frame is drawn at the display's resolution, the scene being `scene` game pixels;
    /// `None` to draw it at the game's: "Subpixel Scrolling" is off or no display size was given.
    fn display_frame(&self, max_edge: u32, scene: (u32, u32)) -> Option<DisplayFrame> {
        let (width, height) = self.output_size().filter(|_| self.subpixel_scrolling)?;
        let target = (width.clamp(1, max_edge), height.clamp(1, max_edge));
        let view = self.view_camera();
        let origin = view.rounded_origin();
        let (fog, shift) = (self.view_fog_offset(), self.view_fog_shift());
        #[expect(
            clippy::cast_precision_loss,
            reason = "frame sizes and scroll positions are small"
        )]
        let (scale, drift) = (
            (
                target.0 as f32 / scene.0.max(1) as f32,
                target.1 as f32 / scene.1.max(1) as f32,
            ),
            SubpixelDrift {
                scroll: (origin.0 as f32 - view.x, origin.1 as f32 - view.y),
                fog: (fog.0 - shift.0 as f32, fog.1 - shift.1 as f32),
            },
        );
        Some(DisplayFrame {
            target,
            transform: SceneTransform {
                scale,
                filter: Filter::SharpBilinear,
            },
            drift,
        })
    }

    /// Stages the tile and character sheets into the renderer's atlas when they have changed, so
    /// the frame that first scrolls them into view does not upload them all.
    pub(super) fn prewarm_gpu_sheets(&mut self) {
        let sheets = (
            self.event_textures.len(),
            self.base_texture.pixels.as_ptr() as usize,
        );
        let Some(renderer) = self.gpu.renderer.as_mut() else {
            return;
        };
        if self.gpu.prewarmed == Some(sheets) {
            return;
        }
        self.gpu.prewarmed = Some(sheets);
        let keys = &mut self.gpu.keys;
        let textures: Vec<(TextureKey, &Texture)> = std::iter::once(&self.base_texture)
            .chain(self.autotile_textures.iter().flatten())
            .chain(self.event_textures.values())
            .map(|texture| (keys.key(texture), texture))
            .collect();
        renderer.prewarm_textures(&textures, PREWARM_BUDGET);
    }

    /// Gives the CPU buffers of "Extend Map" the sizes of the frame shown (the front ends lay the
    /// frame out by them): the wide scene, and its enlargement at a UI scale above 1; none
    /// without a wide scene.
    fn size_extended_buffers(&mut self, wide: Option<&Camera2D>, scale: u32) {
        let Some(wide) = wide else {
            self.extended_scene = None;
            return;
        };
        let size = (wide.viewport_width, wide.viewport_height);
        let scene = self.extended_scene.get_or_insert_with(FrameBuffer::default);
        if (scene.width, scene.height) != size {
            scene.reset(size.0, size.1, self.clear_color);
        }
        let output = (size.0 * scale, size.1 * scale);
        if scale > 1 && (self.extended_output.width, self.extended_output.height) != output {
            self.extended_output
                .reset(output.0, output.1, self.clear_color);
        }
    }

    /// Draws the text and window pictures of `slots` that changed, on a `frame`-sized surface
    /// `scale` times the game's frame whose top-left is at `origin`.
    fn bake_pictures(
        &mut self,
        slots: &[PictureSlot],
        (scale, origin): (u32, (i32, i32)),
        frame: (u32, u32),
    ) {
        // As the CPU path: the pictures draw their text with system variable 8's base size.
        self.sync_base_font_size();
        let mut bakes = std::mem::take(&mut self.gpu.bakes);
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let epoch = self.bake_epoch(&fonts);
        let layer = self.picture_layer(&fonts, scale).with_origin(origin);
        for &slot in slots {
            bakes.prepare(&layer, slot, frame, epoch);
        }
        drop(fonts);
        self.gpu.bakes = bakes;
    }

    /// A number that changes when what the text and window pictures are drawn with besides
    /// themselves does: the fonts, their shadow and thickness, the inline images, the images.
    fn bake_epoch(&self, fonts: &FontEngine) -> u64 {
        let wide = |value: i32| u64::from(value.cast_unsigned());
        [
            fonts.generation(),
            self.inline_images.len() as u64,
            self.picture_textures.len() as u64,
            wide(self.system_var(SYSTEM_TEXT_SHADOW)),
            wide(self.system_var(SYSTEM_FONT_THICKNESS)),
        ]
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &part| {
            (hash ^ part).wrapping_mul(0x0000_0100_0000_01B3)
        })
    }

    /// The tap's pulse and the developer overlays over the map seen by `camera`, drawn on the CPU
    /// into a `frame`-sized layer.
    fn bake_overlays(&mut self, camera: &Camera2D, frame: (u32, u32)) {
        if self.tap_ring.is_none() && !self.show_collision && !self.show_event_ids {
            self.gpu.overlays = None;
            return;
        }
        let mut layer = std::mem::take(&mut self.gpu.scratch);
        layer.reset(frame.0, frame.1, Color::TRANSPARENT);
        if let Some(ring) = &self.tap_ring {
            let zoom = &self.events.world.map_zoom;
            ring.draw(&mut layer, camera, (zoom.center(), zoom.percent()));
        }
        if self.show_collision || self.show_event_ids {
            self.draw_debug_overlays(&mut layer, camera);
        }
        self.gpu.overlays = CroppedLayer::crop(&layer, self.gpu.overlays.take());
        self.gpu.scratch = layer;
    }

    /// The message and choice windows and the input box, drawn on the CPU into a layer of the
    /// size shown, and only when what they show has changed. An additive choice cursor is not
    /// drawn into it: [`GpuFrames::windows`] holds what lies under the cursor,
    /// [`GpuFrames::window_rows`] the choices' text over it, and the GPU adds the cursor's own
    /// image between them, so a pulsing cursor draws nothing on the CPU.
    fn bake_windows(&mut self, shown: (u32, u32)) {
        // What drawing the windows, or none, does: their base font size for what follows.
        self.sync_base_font_size();
        let any = self.events.shown_message().is_some()
            || self.events.shown_choices().is_some()
            || self.text_entry.is_some();
        if !any {
            self.gpu.windows = None;
            self.gpu.window_cursor = None;
            self.gpu.window_rows = None;
            self.gpu.window_cache = WindowCache::default();
            return;
        }
        let look = self.choice_look();
        let additive = self.events.shown_choices().is_some()
            && self.window_skin.cursor.is_some()
            && look.cursor_shown
            && look.cursor.additive;
        if self.update_window_state(shown, look, additive) {
            self.bake_window_body(shown, additive);
            self.gpu.window_cache.cursor_box =
                additive.then(|| self.choice_cursor_place(shown)).flatten();
        }
        self.update_window_cursor(look.cursor);
    }

    /// The windows, or with an additive cursor what lies under it and the text over it.
    fn bake_window_body(&mut self, shown: (u32, u32), additive: bool) {
        #[cfg(test)]
        {
            self.gpu.bakes_done.windows += 1;
        }
        let pass = if additive {
            WindowsPass::BelowCursor
        } else {
            WindowsPass::All
        };
        let layer = self.windows_layer(shown, pass);
        self.gpu.windows = CroppedLayer::crop(&layer, self.gpu.windows.take());
        self.gpu.scratch = layer;
        let rows = self.gpu.window_rows.take();
        if additive {
            let layer = self.windows_layer(shown, WindowsPass::AboveCursor);
            self.gpu.window_rows = CroppedLayer::crop(&layer, rows);
            self.gpu.scratch = layer;
        }
    }

    /// The additive cursor as `look` has it now, its image made again only for another frame,
    /// size or skin.
    fn update_window_cursor(&mut self, look: CursorLook) {
        let previous = self.gpu.window_cursor.take();
        let (factor, scale) = self.window_scaling();
        let (Some(image), Some((at, size))) = (
            self.window_skin.cursor.as_ref(),
            self.gpu.window_cache.cursor_box,
        ) else {
            return;
        };
        let frames = self.window_skin.cursor_frames.max(1);
        let frame = look.frame.min(frames - 1);
        let made_of = (self.gpu.keys.key(image), frame, size, scale);
        let factor_i32 = i32::try_from(factor).unwrap_or(1);
        let at = (
            at.0.saturating_mul(factor_i32),
            at.1.saturating_mul(factor_i32),
        );
        let sprite = previous
            .filter(|sprite| sprite.made_of == made_of)
            .or_else(|| {
                let image = choice_cursor_image(image, (frames, frame), size, scale)?;
                #[cfg(test)]
                {
                    self.gpu.bakes_done.cursor += 1;
                }
                Some(CursorSprite {
                    made_of,
                    key: TextureKey::of_texture(&image),
                    image,
                    at,
                    factor,
                    opacity: look.opacity,
                })
            });
        self.gpu.window_cursor = sprite.map(|sprite| CursorSprite {
            at,
            factor,
            opacity: look.opacity,
            ..sprite
        });
    }

    /// Records what the windows show now; whether it differs from what their layer holds.
    fn update_window_state(&mut self, shown: (u32, u32), look: ChoiceLook, additive: bool) -> bool {
        let mut state = std::mem::take(&mut self.gpu.window_cache.next);
        state.clear();
        // Writing to a `String` cannot fail.
        let _ = self.describe_windows(&mut state, shown, look, additive);
        let changed = state != self.gpu.window_cache.state;
        self.gpu.window_cache.next = std::mem::replace(&mut self.gpu.window_cache.state, state);
        changed
    }

    /// Writes every value the window body is drawn from ([`Self::draw_windows_on`]): the sizes,
    /// fonts and skin, then each window shown. A value that does not reach the screen (a blink or
    /// animation frame of something not drawn, the look of an additive cursor) is left out.
    fn describe_windows(
        &mut self,
        out: &mut String,
        shown: (u32, u32),
        look: ChoiceLook,
        additive: bool,
    ) -> std::fmt::Result {
        let skin = &self.window_skin;
        let images = [&skin.window, &skin.cursor, &skin.pause]
            .map(|image| image.as_ref().map(|image| self.gpu.keys.key(image)));
        let epoch = self.bake_epoch(&self.fonts.borrow());
        write!(
            out,
            "{:?}",
            (shown, self.ui_scale, epoch, images, skin.window_unnamed)
        )?;
        write!(
            out,
            "{:?}",
            (skin.cursor_frames, skin.pause_frames, &skin.text_colors)
        )?;
        let blink = (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
        let choices = self.events.shown_choices();
        if let Some(message) = self.events.shown_message() {
            let mark = (choices.is_none()
                && message.shows_continue_icon()
                && (skin.pause.is_some() || blink))
                .then(|| self.continue_look());
            let origin = self.message_origin();
            write!(
                out,
                "message{:?}",
                (&message.lines, message.reveal(), origin, mark)
            )?;
        }
        if let Some(prompt) = choices {
            let cursor =
                (!additive && look.cursor_shown && skin.cursor.is_some()).then_some(look.cursor);
            let contents = (
                &prompt.options,
                &prompt.colors,
                &prompt.images,
                prompt.cursor,
            );
            let drawn = (look.opacity, look.cursor_shown, additive, cursor);
            write!(
                out,
                "choices{:?}",
                (contents, self.choice_placement(), drawn)
            )?;
        }
        if let Some(entry) = &self.text_entry {
            let at = (
                self.system_var(SYSTEM_KEYBOARD_INPUT_X),
                self.system_var(SYSTEM_KEYBOARD_INPUT_Y),
            );
            let typed = (entry.text(), entry.cursor(), entry.composition());
            write!(out, "entry{:?}", (typed, at))?;
        }
        Ok(())
    }

    /// The windows as `pass` says, over a transparent `shown`-sized frame.
    fn windows_layer(&mut self, shown: (u32, u32), pass: WindowsPass) -> FrameBuffer {
        let mut layer = std::mem::take(&mut self.gpu.scratch);
        layer.reset(shown.0, shown.1, Color::TRANSPARENT);
        self.draw_windows_on(layer, pass)
    }

    /// Builds the scene frame's draw lists and renders them.
    fn draw_scene_list(
        &mut self,
        renderer: &mut GpuRenderer,
        (shaken, extended): (&Camera2D, Option<&WideScene>),
        (sizes, display): (FrameSizes, Option<DisplayFrame>),
    ) {
        self.place_presented_attached_pictures(shaken);
        let mut keys = std::mem::take(&mut self.gpu.keys);
        let scratch = std::mem::take(&mut self.entity_scratch);
        let mut owners = std::mem::take(&mut self.owner_scratch);
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let this = &*self;
        let mut entities = recycle(scratch);
        this.collect_presented_entities(&mut entities, &mut owners);
        let scene = this.world_scene(&entities);
        let parts = (&*fonts, &scene);
        match extended {
            Some(extended) => {
                let cameras = (shaken, extended);
                this.render_extended(renderer, &mut keys, parts, cameras, (sizes, display));
            }
            None => {
                this.render_scene_frame(renderer, &mut keys, parts, shaken, (sizes, display));
            }
        }
        let entities = recycle(entities);
        drop(fonts);
        owners.clear();
        self.owner_scratch = owners;
        self.entity_scratch = entities;
        keys.end_frame();
        self.gpu.keys = keys;
    }

    /// The frame as one list: the scene, then what is drawn over it.
    fn render_scene_frame<'a>(
        &'a self,
        renderer: &mut GpuRenderer,
        keys: &mut KeyCache,
        (fonts, scene): (&'a FontEngine, &Scene<'a>),
        shaken: &Camera2D,
        ((nominal, shown, scale), display): (FrameSizes, Option<DisplayFrame>),
    ) {
        let mut list = DrawList::new(self.clear_color);
        let view = (nominal, (0, 0));
        self.push_scene(&mut list, keys, (fonts, shaken, scene), view, display);
        let target = display.map_or(shown, |display| display.target);
        let screen = display.map(|display| display.screen(target, shown, scale));
        self.push_screen(&mut list, keys, fonts, (shown, scale), screen);
        renderer.render_if_changed(&list, target);
    }

    /// An "Extend Map" frame in three lists: the wide scene ([`WIDE_SLOT`]); the game's frame cut
    /// from its middle with what is drawn over it ([`INNER_SLOT`]); the wide scene, enlarged by
    /// the UI scale, with the game's frame in its middle (the CPU's
    /// `composite_extended_output`).
    fn render_extended<'a>(
        &'a self,
        renderer: &mut GpuRenderer,
        keys: &mut KeyCache,
        (fonts, scene): (&'a FontEngine, &Scene<'a>),
        (shaken, (wide, inset)): (&Camera2D, &WideScene),
        ((nominal, shown, scale), display): (FrameSizes, Option<DisplayFrame>),
    ) {
        let wide_size = (wide.viewport_width, wide.viewport_height);
        // The panorama and the fog, which a frame anchors to its own corner, are moved so the
        // middle shows what the game's own frame does.
        let scene = Scene {
            panorama: scene
                .panorama
                .map(|panorama| panorama.for_wider_view(shaken, wide, *inset)),
            mask: scene.mask,
            fog: scene.fog.map(|fog| fog.inset_by(*inset)),
            ..*scene
        };
        let mut list = DrawList::new(self.clear_color);
        let view = (wide_size, *inset);
        self.push_scene(&mut list, keys, (fonts, wide, &scene), view, display);
        list.effect(Effect::Capture(WIDE_SLOT));
        let scene_target = display.map_or(wide_size, |display| display.target);
        renderer.render_if_changed(&list, scene_target);
        // The game's frame on its own target, and where it starts in the scene's.
        let inner = display.map_or(shown, |display| display.size(nominal));
        let at = display.map_or(*inset, |display| display.point(*inset));
        let mut list = DrawList::new(self.clear_color);
        list.effect(Effect::Paste {
            slot: WIDE_SLOT,
            at: (at.0.saturating_neg(), at.1.saturating_neg()),
        });
        let screen = display.map(|display| display.screen(inner, shown, scale));
        self.push_screen(&mut list, keys, fonts, (shown, scale), screen);
        list.effect(Effect::Capture(INNER_SLOT));
        renderer.render_if_changed(&list, inner);
        let mut list = DrawList::new(self.clear_color);
        list.effect(Effect::Paste {
            slot: WIDE_SLOT,
            at: (0, 0),
        });
        let (output, at) = match display {
            Some(display) => (display.target, at),
            None => {
                if scale > 1 {
                    list.effect(Effect::Upscale(scale));
                }
                // The margin is a whole number of scene pixels, so the game's frame meets it
                // exactly.
                let factor = i32::try_from(scale).unwrap_or(1);
                let output = (wide_size.0 * scale, wide_size.1 * scale);
                (output, (at.0 * factor, at.1 * factor))
            }
        };
        list.effect(Effect::Paste {
            slot: INNER_SLOT,
            at,
        });
        renderer.render_if_changed(&list, output);
    }

    /// Has `list` draw the videos that hand over planes from them: their pictures' textures
    /// only say how large they are.
    fn register_video_planes<'a>(&'a self, list: &mut DrawList<'a>) {
        for picture in self.videos.planes.values() {
            list.planar(&picture.frame);
        }
    }

    /// The map scene seen by `camera` with its pictures (placed from `origin`), the screen tone,
    /// and the overlays over the map, on a `frame`-sized scene.
    fn push_scene<'a>(
        &'a self,
        list: &mut DrawList<'a>,
        keys: &mut KeyCache,
        (fonts, camera, scene): (&'a FontEngine, &Camera2D, &Scene<'a>),
        (frame, origin): ((u32, u32), (i32, i32)),
        display: Option<DisplayFrame>,
    ) {
        self.register_video_planes(list);
        let layer = self.picture_layer(fonts, 1).with_origin(origin);
        let bakes = &self.gpu.bakes;
        let mut texture_keys = |texture: &Texture| keys.key(texture);
        let zoom = &self.events.world.map_zoom;
        let zoom = Some((zoom.center(), zoom.percent()));
        // The map zoom filter is system variable 122 (0 nearest, 1 bilinear);
        // `settings_bytes[18]` is for pictures only.
        let map_zoom_bilinear = self.system_var(SYSTEM_MAP_ZOOM_SMOOTH) == 1;
        // The map takes the whole tone; the pictures inside the scene (negative IDs) its
        // brightening and, from Ver 3.06, its darkening; the screen pictures none.
        let tone = SceneTone::new(
            self.events.world.screen_tone.offsets(),
            self.events.compat.negative_picture_screen_tone,
        );
        let occupied = |slot: PictureSlot| layer.has_pictures(slot);
        let split = ToneSplit {
            tone,
            occupied: &occupied,
        };
        // The pictures attached to the characters are drawn in the character pass with them.
        let scene = &Scene {
            character_pictures: Some(layer),
            ..*scene
        };
        let mut quads = SceneQuads::new(list, &mut texture_keys)
            .map_zoom(zoom, map_zoom_bilinear, frame)
            .toned(&split)
            .subpixel(display.map(|display| display.transform))
            .drift(display.map_or_else(SubpixelDrift::default, |display| display.drift));
        if self.picture_order == PictureOrder::AfterScene {
            quads.stacked(camera, scene, frame, &mut |quads, slot| {
                quads.baked_pictures(&layer, slot, frame, bakes);
            });
        } else {
            quads.legacy(camera, scene, frame, &mut |quads, slot| {
                quads.baked_pictures(&layer, slot, frame, bakes);
            });
        }
        if let Some(left) = quads.finish_tone() {
            list.effect(Effect::Tone(left));
        }
        if let Some(overlays) = &self.gpu.overlays {
            // Drawn over whole-pixel positions of the camera, so moved by its fraction.
            let placement =
                display.map(|display| display.transform.placement(display.drift.scroll));
            list.placed(placement, |list| overlays.draw(list));
        }
    }

    /// The UI scale's enlargement, the screen pictures, the flash, the windows, the pictures
    /// from 100,000 and the transition. On a frame at the display's resolution `screen` places
    /// what is laid out on the `shown` surface and takes the enlargement's place.
    fn push_screen<'a>(
        &'a self,
        list: &mut DrawList<'a>,
        keys: &mut KeyCache,
        fonts: &'a FontEngine,
        (shown, scale): ((u32, u32), u32),
        screen: Option<QuadPlacement>,
    ) {
        if scale > 1 {
            list.effect(Effect::Capture(SCENE_SLOT));
            if screen.is_none() {
                list.effect(Effect::Upscale(scale));
            }
        }
        self.register_video_planes(list);
        let layer = self.picture_layer(fonts, scale);
        let bakes = &self.gpu.bakes;
        let mut picture_keys = |_: &str, texture: &Texture| keys.key(texture);
        list.placed(screen, |list| {
            let slot = PictureSlot::AfterScene;
            layer.gpu_quads_baked(list, slot, shown, &mut picture_keys, bakes);
        });
        if let Some((color, alpha)) = self.events.world.screen_tone.flash_overlay() {
            list.effect(Effect::Flash { color, alpha });
        }
        // The windows stay where they are on the screen.
        let still = screen.map(|screen| QuadPlacement {
            shift: (0.0, 0.0),
            ..screen
        });
        list.placed(still, |list| {
            if let Some(windows) = &self.gpu.windows {
                windows.draw(list);
            }
            if let Some(cursor) = &self.gpu.window_cursor {
                cursor.draw(list);
            }
            if let Some(rows) = &self.gpu.window_rows {
                rows.draw(list);
            }
        });
        list.placed(screen, |list| {
            let slot = PictureSlot::AfterWindows;
            layer.gpu_quads_baked(list, slot, shown, &mut picture_keys, bakes);
        });
        self.push_transition(list);
    }

    /// The running transition over everything drawn: the frozen frame through the rule image,
    /// or evenly.
    fn push_transition<'a>(&'a self, list: &mut DrawList<'a>) {
        let world = &self.events.world;
        let Some(overlay) = world.screen_transition.overlay() else {
            return;
        };
        if self.frozen_frame.is_none() || self.gpu.frozen_loaded.is_none() {
            return;
        }
        let rule = overlay
            .image
            .and_then(|row| world.transition_image_file(row))
            .and_then(|file| self.gpu.rules.get(&file));
        match rule {
            Some(mask) => {
                let rule = list.mask(mask.key, mask.size, &mask.bytes);
                list.effect(Effect::RuleTransition {
                    frozen: FROZEN_SLOT,
                    rule,
                    alpha: overlay.alpha,
                });
            }
            None => list.effect(Effect::Transition {
                frozen: FROZEN_SLOT,
                alpha: overlay.alpha,
            }),
        }
    }
}

/// The `size` top-left part of `frame` (all of it when it has that size).
fn top_left(frame: &FrameBuffer, size: (u32, u32)) -> FrameBuffer {
    if (frame.width, frame.height) == size {
        return frame.clone();
    }
    let mut part = FrameBuffer::new(size.0, size.1);
    part.copy_region_from(frame, 0, 0);
    part
}

#[cfg(test)]
mod tests {
    use wolf_core::EventScope;
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    use wolf_core::picture_effect::{PictureEffect, PictureFilter};
    use wolf_parsers::{EventCommand, WolfString};
    use wolf_render::Texture;
    use wolf_render::gpu::headless_device;

    use super::*;

    /// A host drawing on any adapter, a software one included; `None` without one.
    fn host() -> Option<EngineHost> {
        let (device, queue) = headless_device()?;
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
        Some(host)
    }

    /// A host with the video `file` among its files, drawing on the CPU.
    fn video_host((file, bytes): (&str, Vec<u8>)) -> EngineHost {
        let mut memory = crate::files::MemoryFiles::new();
        memory.insert(file, bytes);
        let mut game = AssetLoader::load_from(None);
        game.files = Some(crate::files::open_memory_files(memory));
        EngineHost::new(game)
    }

    fn show_file(host: &mut EngineHost, id: i32, file: &str, x: i32) {
        host.events.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File(file.to_owned()),
                change: PictureChange {
                    x: Some(x),
                    ..PictureChange::default()
                },
            },
        });
    }

    /// The videos of the two kinds that hand over planes, three and eight frames at 30 fps.
    fn planar_videos() -> [(&'static str, Vec<u8>); 2] {
        [
            (
                "Picture/Noise_loop.ogv",
                wolf_video::fixtures::sample_file(),
            ),
            ("Picture/Clip_loop.mp4", wolf_video::fixtures::sample_mp4()),
        ]
    }

    fn gpu_pixels(host: &EngineHost) -> FrameBuffer {
        host.gpu_frame()
            .and_then(GpuRenderer::read_back)
            .expect("a GPU frame")
    }

    /// Whether `file`'s frame has not been converted to RGB: its texture is the black stand-in.
    fn is_unconverted(host: &EngineHost, file: &str) -> bool {
        let pixels = &host.picture_textures[file].pixels;
        host.videos.planes.contains_key(file) && pixels.iter().all(|&pixel| pixel == Color::BLACK)
    }

    #[test]
    fn a_playing_video_is_drawn_from_its_planes_over_one_set_of_textures() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        for (file, bytes) in planar_videos() {
            // The CPU host converts every frame as the decoder does: the oracle.
            let mut cpu = video_host((file, bytes.clone()));
            let mut gpu = video_host((file, bytes));
            gpu.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
            for host in [&mut cpu, &mut gpu] {
                show_file(host, 1, file, 0);
                run(host, 1);
            }
            let stats = |host: &EngineHost| host.gpu.renderer.as_ref().map(GpuRenderer::stats);
            let first = stats(&gpu).expect("a renderer is attached");
            let mut uploads = 0;
            // Twelve ticks are six new frames, looping the three-frame video twice.
            for tick in 0..12 {
                run(&mut cpu, 1);
                run(&mut gpu, 1);
                let now = stats(&gpu).expect("a renderer is attached");
                assert_eq!(
                    (now.resident, now.standalone, now.vram_bytes),
                    (first.resident, first.standalone, first.vram_bytes),
                    "{file} tick {tick}"
                );
                uploads += now.uploads;
                assert_eq!(gpu_pixels(&gpu), cpu.framebuffer, "{file} tick {tick}");
                assert!(is_unconverted(&gpu, file), "{file} tick {tick}");
                assert!(gpu.videos.spare_planes() <= 1, "{file} tick {tick}");
            }
            assert_eq!(uploads, 6, "{file}: one upload for each new frame");
            assert_eq!(gpu.videos.spare_planes(), 1, "{file}");

            gpu.sync_cpu_frame();
            assert_eq!(gpu.framebuffer, cpu.framebuffer, "{file}");
            gpu.sync_video_textures();
            assert_eq!(
                gpu.picture_textures[file], cpu.picture_textures[file],
                "{file}"
            );
        }
    }

    #[test]
    fn filtered_video_pictures_and_a_detached_renderer_read_converted_frames() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let file = "Picture/Clip_loop.mp4";
        let bytes = wolf_video::fixtures::sample_mp4();
        let mut cpu = video_host((file, bytes.clone()));
        let mut gpu = video_host((file, bytes));
        gpu.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
        for host in [&mut cpu, &mut gpu] {
            show_file(host, 1, file, 0);
            show_file(host, 2, file, 40);
            host.events.world.pictures.apply(PictureCommand {
                ids: (2, 2),
                delay: 0,
                action: PictureAction::Effect(PictureEffect::Filter(PictureFilter::Invert)),
            });
            run(host, 1);
        }
        for tick in 0..5 {
            run(&mut cpu, 1);
            run(&mut gpu, 1);
            assert_eq!(gpu_pixels(&gpu), cpu.framebuffer, "tick {tick}");
            // The filter reads the frame, so it is converted; the planes are still drawn.
            assert_eq!(gpu.picture_textures[file], cpu.picture_textures[file]);
            assert!(gpu.videos.planes.contains_key(file));
        }

        let renderer = gpu.detach_gpu_renderer().expect("attached");
        assert!(gpu.videos.planes.is_empty());
        for tick in 0..5 {
            run(&mut cpu, 1);
            run(&mut gpu, 1);
            assert_eq!(gpu.framebuffer, cpu.framebuffer, "detached, tick {tick}");
        }

        gpu.attach_gpu_renderer(renderer);
        for tick in 0..5 {
            run(&mut cpu, 1);
            run(&mut gpu, 1);
            assert_eq!(gpu_pixels(&gpu), cpu.framebuffer, "attached, tick {tick}");
        }
        assert!(gpu.videos.planes.contains_key(file));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_video_worker_hands_the_gpu_planes() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let file = "Picture/Clip_loop.mp4";
        let bytes = wolf_video::fixtures::sample_mp4();
        let mut cpu = video_host((file, bytes.clone()));
        let mut gpu = video_host((file, bytes));
        gpu.attach_gpu_renderer(GpuRenderer::new(&device, &queue));
        gpu.set_async_video(true);
        for host in [&mut cpu, &mut gpu] {
            show_file(host, 1, file, 0);
            run(host, 1);
        }
        for seq in 0..6 {
            // Each step takes the frame of the clock, so wait until the worker has decoded it.
            let started = std::time::Instant::now();
            while !gpu
                .videos
                .async_player(file)
                .is_some_and(|player| player.has_frame_from(seq))
            {
                assert!(started.elapsed().as_secs() < 30, "frame {seq} never came");
                std::thread::yield_now();
            }
            for _ in 0..2 {
                run(&mut cpu, 1);
                run(&mut gpu, 1);
            }
        }
        assert!(is_unconverted(&gpu, file));
        assert_eq!(gpu_pixels(&gpu), cpu.framebuffer);
    }

    /// Runs one command and renders until its window has settled.
    fn open(host: &mut EngineHost, command_type: u32, int_args: &[i32], strings: &[&str]) {
        let command = EventCommand {
            command_type,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: strings.iter().map(|s| WolfString::new(*s)).collect(),
            route: None,
        };
        let scope = EventScope {
            map_id: host.events.map_id,
            event_id: 0,
        };
        host.events.interpreter.start(scope, &[command]);
        run(host, 60);
    }

    fn run(host: &mut EngineHost, ticks: u32) {
        for _ in 0..ticks {
            host.step();
            host.render();
        }
    }

    fn open_choices(host: &mut EngineHost) {
        open(host, 102, &[0x32], &["CONTINUE", "BAD END"]);
        assert!(host.events.shown_choices().is_some());
    }

    fn additive_cursor(host: &mut EngineHost) {
        let pixels = vec![Color::rgba(90, 60, 30, 255); 16 * 16];
        host.window_skin.cursor = Texture::from_rgba(16, 16, pixels).ok();
        host.window_skin.cursor_frames = 1;
        host.events
            .world
            .variables
            .system
            .insert(SYSTEM_CURSOR_BLEND, 1);
    }

    fn assert_still_frames_draw_nothing_again(host: &mut EngineHost) {
        let done = host.gpu.bakes_done;
        let key = host.gpu.windows.as_ref().map(|layer| layer.key);
        assert!(key.is_some(), "a window is shown");
        for _ in 0..5 {
            host.render();
        }
        assert_eq!(host.gpu.bakes_done, done);
        assert_eq!(host.gpu.windows.as_ref().map(|layer| layer.key), key);
    }

    /// What a front end goes by to leave the screen alone: the frame generation, with the count
    /// of frames the GPU drew.
    fn shown_as(host: &EngineHost) -> (u64, u64) {
        (host.frame_generation(), host.gpu.hud.gpu_frames)
    }

    #[test]
    fn a_gpu_snapshot_draws_the_state_and_leaves_the_cpu_frames_alone() {
        let Some((device, queue)) = headless_device() else {
            return;
        };
        let mut host = EngineHost::new(AssetLoader::load_from(None));
        host.render();
        let drawn = host.framebuffer.clone();
        // A mark no render would leave: the snapshot must not write the CPU frame.
        host.framebuffer.clear(Color::rgb(1, 2, 3));
        let (renderer, frame) = host.gpu_snapshot(GpuRenderer::new(&device, &queue));
        assert_eq!(frame, Some(drawn));
        assert!(
            host.framebuffer
                .pixels
                .iter()
                .all(|&p| p == Color::rgb(1, 2, 3))
        );
        assert!(!host.has_gpu_renderer());
        // A renderer already attached stays attached.
        host.attach_gpu_renderer(renderer);
        let (_, again) = host.gpu_snapshot(GpuRenderer::new(&device, &queue));
        assert!(again.is_some());
        assert!(host.has_gpu_renderer());
    }

    #[test]
    fn a_still_scene_keeps_its_frame_generation_until_something_changes() {
        let Some(mut host) = host() else { return };
        host.render();
        let still = shown_as(&host);
        for _ in 0..5 {
            host.render();
        }
        assert_eq!(shown_as(&host), still);

        open(&mut host, 101, &[], &["Hello."]);
        host.render();
        let message = shown_as(&host);
        assert!(message.0 > still.0 && message.1 > still.1, "a window");

        // Read back to the CPU, the frame is drawn anew.
        host.sync_cpu_frame();
        host.render();
        assert!(shown_as(&host).0 > message.0);

        // The renderer taken away and given back shows frames of its own again.
        let before = host.frame_generation();
        let renderer = host.detach_gpu_renderer().expect("a renderer");
        let detached = host.frame_generation();
        assert!(detached > before);
        host.attach_gpu_renderer(renderer);
        assert!(host.frame_generation() > detached);
    }

    #[test]
    fn a_settled_message_window_is_not_drawn_again() {
        let Some(mut host) = host() else { return };
        open(&mut host, 101, &[], &["Hello."]);
        assert!(host.events.shown_message().is_some());
        assert_still_frames_draw_nothing_again(&mut host);
        // Only the blinking continue mark changes over the next ticks.
        let before = host.gpu.bakes_done.windows;
        run(
            &mut host,
            2 * u32::try_from(TICKS_PER_INDICATOR_BLINK).unwrap_or(0),
        );
        assert!(host.gpu.bakes_done.windows - before <= 2);
        assert!(
            host.gpu.bakes_done.windows > before,
            "the mark still blinks"
        );
    }

    #[test]
    fn a_settled_choice_window_is_not_drawn_again_until_the_cursor_moves() {
        let Some(mut host) = host() else { return };
        open_choices(&mut host);
        assert_still_frames_draw_nothing_again(&mut host);
        let before = host.gpu.bakes_done.windows;
        host.input.down = true;
        run(&mut host, 1);
        assert_eq!(host.events.shown_choices().map(|p| p.cursor), Some(1));
        assert_eq!(host.gpu.bakes_done.windows, before + 1);
    }

    #[test]
    fn a_pulsing_additive_cursor_leaves_the_window_under_it_alone() {
        let Some(mut host) = host() else { return };
        additive_cursor(&mut host);
        open_choices(&mut host);
        assert_still_frames_draw_nothing_again(&mut host);
        let done = host.gpu.bakes_done;
        let layers = |host: &EngineHost| {
            [&host.gpu.windows, &host.gpu.window_rows]
                .map(|layer| layer.as_ref().map(|layer| layer.key))
        };
        let kept = layers(&host);
        assert!(kept.iter().all(Option::is_some), "a window and its text");
        let cursor = |host: &EngineHost| {
            let sprite = host.gpu.window_cursor.as_ref().expect("an additive cursor");
            let size = (sprite.image.width, sprite.image.height);
            (sprite.key, size, sprite.opacity)
        };
        let (key, size, first) = cursor(&host);
        let mut pulsed = false;
        for tick in 0..8 {
            run(&mut host, 1);
            let (now_key, now_size, opacity) = cursor(&host);
            assert_eq!((now_key, now_size), (key, size), "tick {tick}");
            pulsed |= opacity != first;
            let stats = host.gpu.renderer.as_ref().map(GpuRenderer::stats);
            assert_eq!(stats.map(|stats| stats.uploads), Some(0), "tick {tick}");
        }
        assert!(pulsed, "it pulses");
        // Nothing was drawn on the CPU: no window layer and no cursor image.
        assert_eq!(host.gpu.bakes_done, done);
        assert_eq!(layers(&host), kept);
        let shown = host.shown_frame();
        assert!(
            size.0 < shown.width && size.1 < shown.height,
            "the cursor's image is its box, not the frame: {size:?}"
        );
    }

    /// Every pulse and move of an additive cursor over an opaque map and window is the CPU's frame,
    /// pixel for pixel.
    #[test]
    fn a_pulsing_additive_cursor_draws_the_cpus_pixels() {
        for high_res_ui in [false, true] {
            let Some(mut gpu) = host() else { return };
            let mut cpu = EngineHost::new(AssetLoader::load_from(None));
            for host in [&mut cpu, &mut gpu] {
                if high_res_ui {
                    host.use_high_res_ui();
                }
                additive_cursor(host);
                // An animated cursor over an opaque window: no translucent texel is blended.
                let pixels = (0u32..16 * 32)
                    .map(|i| {
                        let shade = u8::try_from(i % 200).unwrap_or(0);
                        Color::rgba(shade, 60, 200 - shade, if i % 7 == 0 { 0 } else { 255 })
                    })
                    .collect();
                host.window_skin.cursor = Texture::from_rgba(16, 32, pixels).ok();
                host.window_skin.cursor_frames = 2;
                let window = vec![Color::rgba(20, 30, 40, 255); 24 * 24];
                host.window_skin.window = Texture::from_rgba(24, 24, window).ok();
                open_choices(host);
            }
            for tick in 0..40 {
                for host in [&mut cpu, &mut gpu] {
                    host.input.down = tick == 20;
                    run(host, 1);
                }
                let on_gpu = gpu
                    .gpu_frame()
                    .and_then(|renderer| renderer.read_back())
                    .expect("the GPU drew the frame");
                let on_cpu = cpu.shown_frame();
                assert_eq!((on_gpu.width, on_gpu.height), (on_cpu.width, on_cpu.height));
                // Antialiased glyph edges are translucent, which the blend unit may round a
                // step off the CPU: they are held to 1, and every other pixel to 0.
                let rows = gpu.gpu.window_rows.as_ref().expect("the choices' text");
                for (index, (g, c)) in (0i32..).zip(on_gpu.pixels.iter().zip(&on_cpu.pixels)) {
                    let width = i32::try_from(on_cpu.width).unwrap_or(1);
                    let at = (index % width - rows.at.0, index / width - rows.at.1);
                    let translucent = u32::try_from(at.0)
                        .ok()
                        .zip(u32::try_from(at.1).ok())
                        .filter(|&(x, y)| x < rows.texture.width && y < rows.texture.height)
                        .map(|(x, y)| rows.texture.get_pixel(x, y).a)
                        .is_some_and(|alpha| alpha != 0 && alpha != u8::MAX);
                    let worst =
                        g.r.abs_diff(c.r)
                            .max(g.g.abs_diff(c.g))
                            .max(g.b.abs_diff(c.b));
                    assert!(
                        worst <= u8::from(translucent),
                        "tick {tick}, high {high_res_ui}: pixel {index} is {g:?}, not {c:?}"
                    );
                }
            }
            assert_eq!(gpu.events.shown_choices().map(|p| p.cursor), Some(1));
        }
    }

    #[test]
    fn a_closed_window_is_drawn_again_when_it_reopens() {
        let Some(mut host) = host() else { return };
        open_choices(&mut host);
        host.input.action = true;
        run(&mut host, 1);
        host.input.action = false;
        run(&mut host, 60);
        assert!(host.gpu.windows.is_none());
        open_choices(&mut host);
        assert!(host.gpu.windows.is_some());
    }

    /// The frame shown and the game's own, read back.
    fn cpu_frames(host: &mut EngineHost) -> (FrameBuffer, FrameBuffer) {
        host.sync_cpu_frame();
        (host.shown_frame().clone(), host.framebuffer.clone())
    }

    #[test]
    fn a_moments_picture_is_the_frame_the_card_drew_windows_and_all() {
        for aspect in [None, Some(2.0)] {
            let Some(mut host) = host() else { return };
            run(&mut host, 2);
            host.set_ui_scale(2);
            host.set_extend_aspect(aspect);
            let picture = Texture::from_rgba(24, 24, vec![Color::RED; 24 * 24]).unwrap();
            host.picture_textures.insert("a.png".to_owned(), picture);
            show_file(&mut host, 1, "a.png", 10);
            host.render();
            let seen = gpu_pixels(&host);
            let taken = host.capture_moment(1).unwrap();
            assert_eq!(
                (taken.frame.width, taken.frame.height),
                (seen.width, seen.height)
            );
            assert_eq!(taken.frame.pixels, seen.pixels, "{aspect:?}");
        }
    }

    #[test]
    fn a_display_sized_frame_reads_back_as_the_frame_at_the_games_size() {
        let Some(mut host) = host() else { return };
        open_choices(&mut host);
        let step = |value: u32| u8::try_from(value * 10).unwrap_or(u8::MAX);
        let pixels = (0..24 * 24)
            .map(|at| Color::rgb(step(at % 24), step(at / 24), 90))
            .collect();
        let picture = Texture::from_rgba(24, 24, pixels).unwrap();
        host.picture_textures.insert("a.png".to_owned(), picture);
        show_file(&mut host, 1, "a.png", 10);
        for (ui_scale, aspect) in [(1, None), (2, None), (1, Some(2.0)), (2, Some(2.0))] {
            host.set_ui_scale(ui_scale);
            host.set_extend_aspect(aspect);
            host.render();
            let shown = gpu_pixels(&host);
            let classic = cpu_frames(&mut host);
            let target = (shown.width * 3, shown.height * 3);

            host.render_frame_at(1.0, Duration::ZERO, Some(target));
            let display = gpu_pixels(&host);
            assert_eq!(
                (display.width, display.height),
                target,
                "{ui_scale} {aspect:?}"
            );
            assert_eq!(cpu_frames(&mut host), classic, "{ui_scale} {aspect:?}");

            // Without the setting the display's size changes nothing.
            host.subpixel_scrolling = false;
            host.render_frame_at(1.0, Duration::ZERO, Some(target));
            assert_eq!(gpu_pixels(&host), shown);
            host.subpixel_scrolling = true;
        }
    }
}
