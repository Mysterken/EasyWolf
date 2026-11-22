//! The hardware scene rasterizer's frames.
//!
//! With a [`GpuRenderer`] attached ([`EngineHost::attach_gpu_renderer`]), [`EngineHost::render`]
//! draws the frame as a [`DrawList`] on the GPU instead of rasterizing it on the CPU, and the
//! front end presents the renderer's output ([`EngineHost::gpu_frame`]) without uploading a
//! frame. The list follows the CPU frame step by step:
//!
//! - the map scene in its picture order (Ver 2's seven layers or the legacy insets), drawn by the
//!   translators that share the CPU rasterizer's walks (each map pass in a zoomed layer under a
//!   zoom-in), then the screen tone;
//! - the tap's pulse and the developer overlays, drawn on the CPU into a layer;
//! - the UI scale's enlargement, after a capture of the scene (what `<SCREENSHOT>` reads);
//! - the screen pictures, the flash, the windows (drawn on the CPU into a layer), the pictures
//!   from 100,000, and the transition over the frozen frame.
//!
//! Text and window pictures, the windows and the overlays are drawn by the CPU rasterizer itself
//! into transparent layers that are drawn again only when they change ([`PictureBakes`],
//! [`CroppedLayer`]): their pixels are the oracle's, composited by source-over, which is
//! associative. A map zoom-in is drawn by layers, as the CPU does ([`LayerZoom`]). A frame the
//! GPU path cannot draw exactly ([`CpuFallback`]: a map zoomed out, "Extend Map", a text or
//! window picture blended other than normally) is drawn on the CPU as before.
//!
//! The CPU frame buffers are not drawn while the GPU draws: what reads them during a tick (the
//! frozen frame of a transition, a `<SCREENSHOT>` picture) reads the GPU's last frame back first
//! ([`EngineHost::sync_cpu_frame`]).

use wolf_render::gpu::Paint;
use wolf_render::gpu::scene::{LayerZoom, SceneQuads};
use wolf_render::gpu::{
    CaptureSlot, CpuFallback, DrawList, Effect, GpuHud, GpuRenderer, KeyCache, TextureKey,
    rule_mask,
};
use wolf_render::{CroppedLayer, PictureBakes, additive_remainder};

use super::render::{WindowsPass, recycle};
use super::*;

/// The capture slot holding a transition's frozen frame.
const FROZEN_SLOT: CaptureSlot = CaptureSlot(0);
/// The capture slot holding the scene before the UI scale's enlargement: what
/// [`EngineHost::framebuffer`] holds after a CPU frame.
const SCENE_SLOT: CaptureSlot = CaptureSlot(1);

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

/// The GPU side of the host: the renderer and what the frames keep between them.
#[derive(Debug, Default)]
pub(super) struct GpuFrames {
    renderer: Option<GpuRenderer>,
    keys: KeyCache,
    bakes: PictureBakes,
    windows: Option<CroppedLayer>,
    /// What an additive choice cursor adds over [`Self::windows`].
    window_cursor: Option<CroppedLayer>,
    overlays: Option<CroppedLayer>,
    scratch: FrameBuffer,
    rules: HashMap<String, RuleMask>,
    /// [`EngineHost::frozen_epoch`] of the frozen frame in [`FROZEN_SLOT`].
    frozen_loaded: Option<u64>,
    /// The last frame is the renderer's output (not a CPU frame).
    shows_gpu_frame: bool,
    /// The CPU frame buffers do not hold the last frame yet.
    cpu_stale: bool,
    hud: GpuHud,
}

impl EngineHost {
    /// Draws the frames on the GPU from now on, with `renderer` (made on the front end's own
    /// device, whose surface presents [`Self::gpu_frame`]). The renderer's VRAM follows the
    /// picture budget ([`Self::set_texture_budget`]).
    pub fn attach_gpu_renderer(&mut self, mut renderer: GpuRenderer) {
        renderer.set_budget(self.picture_budget.limit().map(|bytes| bytes as u64));
        self.gpu = GpuFrames {
            renderer: Some(renderer),
            ..GpuFrames::default()
        };
    }

    /// Takes the renderer back (its device is going away: a lost surface, the app hidden): the
    /// frames are drawn on the CPU again from the next [`Self::render`] on.
    pub fn detach_gpu_renderer(&mut self) -> Option<GpuRenderer> {
        self.sync_cpu_frame();
        let renderer = self.gpu.renderer.take();
        self.gpu = GpuFrames::default();
        renderer
    }

    /// Whether a GPU renderer is attached.
    pub fn has_gpu_renderer(&self) -> bool {
        self.gpu.renderer.is_some()
    }

    /// The renderer holding the last frame when the GPU drew it (its `output()` is the frame to
    /// present, the size of [`Self::shown_frame`]); `None` when the CPU drew it, in
    /// [`Self::shown_frame`].
    pub fn gpu_frame(&self) -> Option<&GpuRenderer> {
        self.gpu
            .renderer
            .as_ref()
            .filter(|_| self.gpu.shows_gpu_frame)
    }

    /// What the GPU drew last, or why the CPU drew the frame instead: the GPU line of the
    /// diagnostic HUD. `None` without a renderer.
    pub fn gpu_hud(&self) -> Option<GpuHud> {
        self.gpu.renderer.as_ref().map(|_| self.gpu.hud)
    }

    /// Makes the CPU frame buffers ([`Self::framebuffer`], [`Self::shown_frame`]) hold the last
    /// frame when the GPU drew it, by reading it back (a stall: for the rare frames a host needs
    /// on the CPU, a screenshot or a frozen screen). Does nothing after a CPU frame.
    pub fn sync_cpu_frame(&mut self) {
        if !(self.gpu.shows_gpu_frame && self.gpu.cpu_stale) {
            return;
        }
        let Some(renderer) = self.gpu.renderer.as_ref() else {
            return;
        };
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        if self.ui_scale > 1 {
            if let Some(shown) = renderer.read_back() {
                self.presentation = shown;
            }
            if let Some(scene) = renderer.read_capture(SCENE_SLOT) {
                self.framebuffer = top_left(&scene, nominal);
            }
        } else if let Some(shown) = renderer.read_back() {
            self.framebuffer = top_left(&shown, nominal);
        }
        self.gpu.cpu_stale = false;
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

    /// [`Self::render`] on the GPU; `false` when there is no renderer or the frame is one the
    /// GPU path does not draw exactly (the CPU draws it then).
    pub(super) fn render_on_gpu(&mut self) -> bool {
        let Some(mut renderer) = self.gpu.renderer.take() else {
            return false;
        };
        let outcome = match self.gpu_fallback() {
            Some(reason) => Err(reason),
            None => {
                self.draw_gpu_frame(&mut renderer);
                Ok(renderer.stats())
            }
        };
        self.gpu.renderer = Some(renderer);
        let hud = &mut self.gpu.hud;
        match outcome {
            Ok(stats) => {
                hud.stats = stats;
                hud.fallback = None;
                hud.gpu_frames += 1;
                self.gpu.shows_gpu_frame = true;
                self.gpu.cpu_stale = true;
                true
            }
            Err(reason) => {
                hud.fallback = Some(reason);
                hud.cpu_frames += 1;
                self.gpu.shows_gpu_frame = false;
                self.gpu.cpu_stale = false;
                false
            }
        }
    }

    /// Why the CPU must draw this frame, if it must.
    fn gpu_fallback(&self) -> Option<CpuFallback> {
        let world = &self.events.world;
        let zoom = &world.map_zoom;
        // A zoom-in is drawn by layers ([`LayerZoom`]); a zoom-out draws the map straight at its
        // zoomed positions, which only the CPU does.
        if !zoom.is_neutral() && zoom.percent() < 100 {
            return Some(CpuFallback::Zoom);
        }
        if self.scene_cameras().1.is_some() {
            return Some(CpuFallback::ExtendedMap);
        }
        let blended = world.pictures.iter().any(|(_, picture)| {
            !matches!(picture.source, PictureSource::File(_))
                && picture.blend != wolf_core::picture::BlendMode::Normal
        });
        blended.then_some(CpuFallback::PictureBlend)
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
        self.extended_scene = None;
        self.prepare_transition(renderer);
        let kind = self.frame_kind();
        if kind == FrameKind::Scene {
            self.draw_gpu_scene(renderer, (nominal, shown, scale));
        } else {
            let mut list = DrawList::new(self.clear_color);
            if scale > 1 && kind != FrameKind::Held {
                list.effect(Effect::Capture(SCENE_SLOT));
            }
            match kind {
                FrameKind::Held => list.effect(Effect::Transition {
                    frozen: FROZEN_SLOT,
                    alpha: u8::MAX,
                }),
                FrameKind::Hidden => self.push_transition(&mut list),
                FrameKind::Veil | FrameKind::Scene => {}
            }
            renderer.render(&list, shown);
        }
        self.frame_generation = self.frame_generation.wrapping_add(1);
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
    /// draw list.
    fn draw_gpu_scene(&mut self, renderer: &mut GpuRenderer, sizes: ((u32, u32), (u32, u32), u32)) {
        let (nominal, shown, scale) = sizes;
        let prep = Stopwatch::start();
        self.set_font_variables();
        let (shaken, _) = self.scene_cameras();
        let scene_slots: &[PictureSlot] = if self.picture_order == PictureOrder::AfterScene {
            &VER2_SCENE_SLOTS
        } else {
            &LEGACY_SCENE_SLOTS
        };
        self.bake_pictures(scene_slots, 1, nominal);
        self.bake_pictures(&[PictureSlot::AfterScene], scale, shown);
        self.bake_overlays(&shaken, nominal);
        let windows = Stopwatch::start();
        self.bake_windows(shown);
        self.phase_work.ui_us = windows.elapsed_us().unwrap_or(0);
        self.bake_pictures(&[PictureSlot::AfterWindows], scale, shown);
        let prep_us = prep.elapsed_us().unwrap_or(0);
        self.phase_work.scene_prep_us = self
            .phase_work
            .scene_prep_us
            .saturating_add(prep_us.saturating_sub(self.phase_work.ui_us));
        self.draw_scene_list(renderer, &shaken, sizes);
        // Every picture of the frame is drawn: the text pictures it did not draw are let go.
        self.text_cache.get_mut().end_frame();
        self.gpu.bakes.end_frame();
    }

    /// Draws the text and window pictures of `slots` that changed, on a `frame`-sized surface
    /// `scale` times the game's frame.
    fn bake_pictures(&mut self, slots: &[PictureSlot], scale: u32, frame: (u32, u32)) {
        let mut bakes = std::mem::take(&mut self.gpu.bakes);
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let epoch = self.bake_epoch(&fonts);
        let layer = self.picture_layer(&fonts, scale);
        for &slot in slots {
            // `gpu_fallback` refused the blends a layer cannot reproduce before the frame began.
            if let Err(reason) = bakes.prepare(&layer, slot, frame, epoch) {
                log::warn!("GPU frame: a picture of {slot:?} needs the CPU ({reason:?})");
            }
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

    /// The tap's pulse and the developer overlays over the map, drawn on the CPU into a layer.
    fn bake_overlays(&mut self, shaken: &Camera2D, nominal: (u32, u32)) {
        if self.tap_ring.is_none() && !self.show_collision && !self.show_event_ids {
            self.gpu.overlays = None;
            return;
        }
        let mut layer = std::mem::take(&mut self.gpu.scratch);
        layer.reset(nominal.0, nominal.1, Color::TRANSPARENT);
        if let Some(ring) = &self.tap_ring {
            let zoom = &self.events.world.map_zoom;
            ring.draw(&mut layer, shaken, (zoom.center(), zoom.percent()));
        }
        if self.show_collision || self.show_event_ids {
            self.draw_debug_overlays(&mut layer, shaken);
        }
        self.gpu.overlays = CroppedLayer::crop(&layer, self.gpu.overlays.take());
        self.gpu.scratch = layer;
    }

    /// The message and choice windows and the input box, drawn on the CPU into a layer of the
    /// size shown. An additive choice cursor is drawn apart ([`additive_remainder`]): the layer
    /// holds the windows without it, and [`GpuFrames::window_cursor`] what it adds over them.
    fn bake_windows(&mut self, shown: (u32, u32)) {
        let any = self.events.shown_message().is_some()
            || self.events.shown_choices().is_some()
            || self.text_entry.is_some();
        self.gpu.window_cursor = None;
        if !any {
            // What drawing no window still does: the windows' base font size for what follows.
            let base_size = u32::try_from(self.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0);
            self.fonts.borrow_mut().set_base_size(base_size);
            self.gpu.windows = None;
            return;
        }
        let look = self.choice_look();
        let additive = self.events.shown_choices().is_some()
            && self.window_skin.cursor.is_some()
            && look.cursor_shown
            && look.cursor.additive;
        let pass = if additive {
            WindowsPass::NoCursor
        } else {
            WindowsPass::All
        };
        let layer = self.windows_layer(shown, pass, Color::TRANSPARENT);
        self.gpu.windows = CroppedLayer::crop(&layer, self.gpu.windows.take());
        self.gpu.scratch = layer;
        if additive {
            let added = self.windows_layer(shown, WindowsPass::CursorOnly, Color::BLACK);
            let rows = self.windows_layer(shown, WindowsPass::ChoiceRows, Color::TRANSPARENT);
            let remainder = additive_remainder(&added, &rows);
            self.gpu.window_cursor = CroppedLayer::crop(&remainder, None);
        }
    }

    /// The windows as `pass` says, over a `shown`-sized frame of `background`.
    fn windows_layer(
        &mut self,
        shown: (u32, u32),
        pass: WindowsPass,
        background: Color,
    ) -> FrameBuffer {
        let mut layer = std::mem::take(&mut self.gpu.scratch);
        layer.reset(shown.0, shown.1, background);
        self.draw_windows_on(layer, pass)
    }

    /// Builds the scene frame's draw list and renders it.
    fn draw_scene_list(
        &mut self,
        renderer: &mut GpuRenderer,
        shaken: &Camera2D,
        (nominal, shown, scale): ((u32, u32), (u32, u32), u32),
    ) {
        let mut keys = std::mem::take(&mut self.gpu.keys);
        let scratch = std::mem::take(&mut self.entity_scratch);
        let font_engine = Rc::clone(&self.fonts);
        let fonts = font_engine.borrow();
        let this = &*self;
        let mut entities = recycle(scratch);
        this.collect_world_entities(&mut entities);
        let scene = this.world_scene(&entities);
        let mut list = DrawList::new(this.clear_color);
        if scale > 1 {
            // The scene fills the target's top-left until the UI scale enlarges it.
            list.set_scene_size(nominal);
        }
        this.push_scene(&mut list, &mut keys, (&fonts, shaken, &scene), nominal);
        this.push_screen(&mut list, &mut keys, &fonts, (shown, scale));
        renderer.render(&list, shown);
        drop(list);
        let entities = recycle(entities);
        drop(fonts);
        self.entity_scratch = entities;
        keys.end_frame();
        self.gpu.keys = keys;
    }

    /// The map scene with its pictures, the screen tone, and the overlays over the map.
    fn push_scene<'a>(
        &'a self,
        list: &mut DrawList<'a>,
        keys: &mut KeyCache,
        (fonts, shaken, scene): (&'a FontEngine, &Camera2D, &Scene<'a>),
        frame: (u32, u32),
    ) {
        let layer = self.picture_layer(fonts, 1);
        let bakes = &self.gpu.bakes;
        let mut texture_keys = |texture: &Texture| keys.key(texture);
        let zoom = &self.events.world.map_zoom;
        let zoom = LayerZoom::zoom_in(Some((zoom.center(), zoom.percent())), self.picture_bilinear);
        let mut quads = SceneQuads::new(list, &mut texture_keys).zoomed_in(zoom);
        if self.picture_order == PictureOrder::AfterScene {
            quads.stacked(shaken, scene, frame, &mut |quads, slot| {
                quads.baked_pictures(&layer, slot, frame, bakes);
            });
        } else {
            quads.legacy(shaken, scene, frame, &mut |quads, slot| {
                quads.baked_pictures(&layer, slot, frame, bakes);
            });
        }
        // The scene, its map-object pictures included, is toned; the screen pictures are not.
        let tone = self.events.world.screen_tone.offsets();
        if tone != [0; 3] {
            list.effect(Effect::Tone(tone));
        }
        if let Some(overlays) = &self.gpu.overlays {
            overlays.draw(list);
        }
    }

    /// The UI scale's enlargement, the screen pictures, the flash, the windows, the pictures
    /// from 100,000 and the transition.
    fn push_screen<'a>(
        &'a self,
        list: &mut DrawList<'a>,
        keys: &mut KeyCache,
        fonts: &'a FontEngine,
        (shown, scale): ((u32, u32), u32),
    ) {
        if scale > 1 {
            list.effect(Effect::Capture(SCENE_SLOT));
            list.effect(Effect::Upscale(scale));
        }
        let layer = self.picture_layer(fonts, scale);
        let bakes = &self.gpu.bakes;
        let mut picture_keys = |_: &str, texture: &Texture| keys.key(texture);
        layer.gpu_quads_baked(
            list,
            PictureSlot::AfterScene,
            shown,
            &mut picture_keys,
            bakes,
        );
        if let Some((color, alpha)) = self.events.world.screen_tone.flash_overlay() {
            list.effect(Effect::Flash { color, alpha });
        }
        if let Some(windows) = &self.gpu.windows {
            windows.draw(list);
        }
        if let Some(cursor) = &self.gpu.window_cursor {
            let add = Paint {
                blend: wolf_core::picture::BlendMode::Add,
                ..Paint::PLAIN
            };
            cursor.draw_with(list, add);
        }
        layer.gpu_quads_baked(
            list,
            PictureSlot::AfterWindows,
            shown,
            &mut picture_keys,
            bakes,
        );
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
