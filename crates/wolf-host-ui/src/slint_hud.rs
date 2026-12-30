//! The Developer HUD, drawn by Slint (`ui/hud/`): the performance pill in a corner of the game and
//! the diagnostic panel over it. Like [`crate::slint_overlay::SlintOverlay`] it renders to a
//! premultiplied buffer that the overlay layer takes, but the pill is a few hundred pixels wide:
//! the window is only as large as the pill, so a frame of it is not a window's worth of pixels.
//!
//! The panel's content is the engine's [`HudSnapshot`]; its presses (a tab, the page buttons, a
//! quick tool, the close box, the backdrop) come back as [`HudEvent`]s that
//! [`crate::settings_session::SettingsSession`] applies to the host's panel state and the settings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use slint::platform::software_renderer::{
    LineBufferProvider, MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, Model, ModelRc, PhysicalSize, Rgba8Pixel,
    SharedPixelBuffer, SharedString, VecModel,
};
use wolf_render::overlay::OverlayCanvas;
use wolf_render::overlay::{
    HudBounds, HudCorner, HudMode, HudStats, effective_target_fps, micros_as_ms,
};
use wolf_render::{Color, FontEngine, HudPanel, HudRow, HudSnapshot, HudTab, HudTone};

use crate::slint_launcher::{cell_scale_for, is_embedded_text, text_art};
use crate::slint_overlay::{island_scale, scale_for};
use crate::slint_platform;
use crate::slint_ui::{DeveloperHud, Env, HudCellData, HudRowData};

/// A quick tool of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudTool {
    /// The no-clip tool, which lets the hero walk through walls.
    NoClip,
    /// The collision overlay.
    Collisions,
    /// The event ID overlay.
    EventIds,
}

/// What a press on the panel asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudEvent {
    /// A tab pill: opens that tab, or closes the panel when it is the open one.
    Tab(HudTab),
    /// The close box, or the backdrop.
    Close,
    /// Shows the previous page of the tab.
    PagePrevious,
    /// Shows the next page of the tab.
    PageNext,
    /// Toggles a quick tool.
    Tool(HudTool),
    /// The Fast-Forward stepper moved by this much.
    Speed(i32),
    /// A copy button: the open tab, or a whole report, is wanted on the clipboard.
    Copy(HudCopy),
}

/// What a copy button of the panel copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudCopy {
    /// The open tab.
    Tab,
    /// The engine, pictures, audio, events, variables, faults and the newest log lines.
    Report,
    /// A bug bundle (`.ewbug.zip`): the front end saves the savestates, the recent input, a
    /// screenshot and the report ([`wolf_host::EngineHost::build_bug_bundle`]). A front end that
    /// cannot save one copies the report instead.
    Bundle,
}

/// What the quick tools show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudTools {
    /// The no-clip tool is on.
    pub no_clip: bool,
    /// The collision overlay is on.
    pub collisions: bool,
    /// The event ID overlay is on.
    pub event_ids: bool,
    /// The Fast-Forward factor, 1 (off) to [`MAX_SPEED`].
    pub speed: u32,
    /// The tools work: Developer Mode is on.
    pub enabled: bool,
}

/// The fastest Fast-Forward the panel offers.
pub const MAX_SPEED: u32 = 10;

/// How many rows of a long list the panel is given; the card shows far fewer.
const VISIBLE_ROWS: usize = 120;
/// The distance of the pill from the corner it sits in, in logical pixels.
const PILL_MARGIN: f32 = 12.0;
/// The logical size of the pill of each mode.
const PILL_MINIMAL: (f32, f32) = (96.0, 30.0);
const PILL_STANDARD: (f32, f32) = (178.0, 30.0);
/// Wide enough for the tick, draw, 1% low, audio and memory columns at once.
const PILL_DETAILED: (f32, f32) = (480.0, 52.0);
/// The card of the panel is this wide at most, in logical pixels, and is "narrow" under
/// [`NARROW_CARD`] (the tools then take two rows).
const CARD_MAX_WIDTH: f32 = 760.0;
const CARD_MARGIN: f32 = 16.0;
const NARROW_CARD: f32 = 560.0;

/// See the [module](self).
pub struct SlintHud {
    window: Rc<MinimalSoftwareWindow>,
    ui: DeveloperHud,
    events: Rc<RefCell<Vec<HudEvent>>>,
    /// The last frame, premultiplied; `size.0 * size.1` pixels.
    buffer: Vec<PremultipliedRgbaColor>,
    /// The size of the Slint window in pixels, and where its top-left corner is in the game's.
    size: (u32, u32),
    origin: (i32, i32),
    scale: f32,
    /// A frame is out there that the layer has not taken yet.
    fresh: bool,
    /// The rectangles of the buffer redrawn since the layer last took it, in the HUD's own
    /// pixels. Only the pill reports them: the panel is always copied whole.
    damage: Vec<HudBounds>,
    /// The panel is the window (otherwise the pill is).
    panel: bool,
    /// The card has little room across.
    narrow: bool,
    /// What the component holds, so that only a change touches it.
    headline: String,
    detail: Option<PillColumns>,
    pinned: Vec<HudRow>,
    rows: Vec<HudRow>,
    pinned_model: Rc<VecModel<HudRowData>>,
    rows_model: Rc<VecModel<HudRowData>>,
    /// The device's interface face: it draws the characters of the text Slint has no glyphs for
    /// that it has, so a row reads in one face.
    font: Option<Arc<wolf_render::FontFace>>,
    /// The game's fonts: their plain fallback faces carry the Japanese the game itself reads
    /// with, so the panel can show the file names and strings the game has. The game's own
    /// (possibly decorative) fonts draw only what no other face has.
    engine_fonts: Option<Rc<RefCell<FontEngine>>>,
    /// The images of the text drawn with those fonts at this scale.
    art_cache: ArtCache,
    /// The row models do not hold the rows of a snapshot made for the fonts and scale as they
    /// are: none was shown yet, or one of them has changed since.
    rows_stale: bool,
}

impl std::fmt::Debug for SlintHud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlintHud")
            .field("size", &self.size)
            .field("origin", &self.origin)
            .field("panel", &self.panel)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

impl Default for SlintHud {
    fn default() -> Self {
        Self::new()
    }
}

impl SlintHud {
    /// A HUD not yet sized: call [`Self::show_pill`] or [`Self::show_panel`] before drawing. The
    /// first Slint window of a thread installs Slint's platform for it.
    pub fn new() -> Self {
        slint_platform::install();
        let ui = DeveloperHud::new().expect("the developer HUD is instantiated");
        slint_platform::use_system_fonts_where_needed(&ui.global::<wolf_ui::Typeface<'_>>());
        let window = slint_platform::take_new_window();
        let events = Rc::new(RefCell::new(Vec::new()));
        let on = |event: HudEvent| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(event)
        };
        ui.on_close_clicked(on(HudEvent::Close));
        ui.on_previous_page(on(HudEvent::PagePrevious));
        ui.on_next_page(on(HudEvent::PageNext));
        {
            let events = Rc::clone(&events);
            ui.on_tab_clicked(move |index| {
                let tab = usize::try_from(index)
                    .ok()
                    .and_then(|index| HudTab::ALL.get(index).copied());
                if let Some(tab) = tab {
                    events.borrow_mut().push(HudEvent::Tab(tab));
                }
            });
        }
        {
            let events = Rc::clone(&events);
            ui.on_tool_clicked(move |which| {
                let tool = match which {
                    0 => HudTool::NoClip,
                    1 => HudTool::Collisions,
                    2 => HudTool::EventIds,
                    _ => return,
                };
                events.borrow_mut().push(HudEvent::Tool(tool));
            });
        }
        {
            let events = Rc::clone(&events);
            ui.on_copy_clicked(move |which| {
                let copy = match which {
                    1 => HudCopy::Report,
                    2 => HudCopy::Bundle,
                    _ => HudCopy::Tab,
                };
                events.borrow_mut().push(HudEvent::Copy(copy));
            });
        }
        {
            let events = Rc::clone(&events);
            ui.on_speed_step(move |delta| events.borrow_mut().push(HudEvent::Speed(delta)));
        }
        let pinned_model = Rc::new(VecModel::default());
        let rows_model = Rc::new(VecModel::default());
        ui.set_pinned(ModelRc::from(Rc::clone(&pinned_model)));
        ui.set_rows(ModelRc::from(Rc::clone(&rows_model)));
        Self {
            window,
            ui,
            events,
            buffer: Vec::new(),
            size: (0, 0),
            origin: (0, 0),
            scale: 1.0,
            fresh: false,
            damage: Vec::new(),
            panel: false,
            narrow: false,
            headline: String::new(),
            detail: None,
            pinned: Vec::new(),
            rows: Vec::new(),
            pinned_model,
            rows_model,
            font: None,
            engine_fonts: None,
            art_cache: ArtCache::default(),
            rows_stale: true,
        }
    }

    /// Draws the text Slint has no glyphs for (Japanese file names, strings of the game) with
    /// `font`, a face of the device, for every character it has a glyph for; `None` leaves them
    /// to the game's fonts and the built-in 8 x 8 font. The rows are made again.
    pub fn set_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
        self.font = font;
        self.rows_changed();
    }

    /// Draws the characters of the text Slint has no glyphs for that [`Self::set_font`]'s face
    /// lacks with the fonts of the game being played: their plain fallback faces first, the
    /// game's own fonts last (`None`: the built-in 8 x 8 font). The rows are made again when the
    /// fonts are another set.
    pub fn set_engine_fonts(&mut self, fonts: Option<Rc<RefCell<FontEngine>>>) {
        let same = match (&self.engine_fonts, &fonts) {
            (Some(held), Some(new)) => Rc::ptr_eq(held, new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.engine_fonts = fonts;
            self.rows_changed();
        }
    }

    /// What the Copy chips say about the last copy: `note` ("Copied") on the chip of `which`, and
    /// nothing on them for an empty `note`.
    pub fn set_copy_note(&mut self, which: HudCopy, note: &str) {
        let which = match which {
            HudCopy::Tab => 0,
            HudCopy::Report => 1,
            HudCopy::Bundle => 2,
        };
        if self.ui.get_copy_note().as_str() != note || self.ui.get_copy_which() != which {
            self.ui.set_copy_which(which);
            self.ui.set_copy_note(SharedString::from(note));
            self.fresh = true;
        }
    }

    /// The word on the Copy chips now (for a test).
    #[cfg(test)]
    pub(crate) fn ui_copy_note(&self) -> String {
        self.ui.get_copy_note().to_string()
    }

    /// Makes the next [`Self::show_panel`] build every row again (the face or the scale changed).
    fn rows_changed(&mut self) {
        self.pinned.clear();
        self.rows.clear();
        self.pinned_model.set_vec(Vec::new());
        self.rows_model.set_vec(Vec::new());
        self.art_cache.clear();
        self.rows_stale = true;
        self.fresh = true;
    }

    /// Whether the panel has no rows to show until [`Self::show_panel`] is called again: it was
    /// never called, or the face, the game's fonts or the scale have changed since.
    pub(crate) fn rows_are_stale(&self) -> bool {
        self.rows_stale
    }

    /// Whether the card of a `width` x `height` window has little room across.
    pub fn is_narrow(width: u32, height: u32, ui_scale: f32) -> bool {
        let scale = scale_for(width, height, ui_scale);
        // Pixel counts are far below f32's exact range.
        #[allow(clippy::cast_precision_loss)]
        let logical = width as f32 / scale;
        (logical - CARD_MARGIN).min(CARD_MAX_WIDTH) < NARROW_CARD
    }

    /// Shows the pill of `mode` in `corner` of a `window` (width, height) game window. False, and
    /// nothing to draw, for [`HudMode::Off`].
    pub fn show_pill(
        &mut self,
        window: (u32, u32),
        ui_scale: f32,
        mode: HudMode,
        corner: HudCorner,
        stats: &HudStats,
    ) -> bool {
        let logical = match mode {
            HudMode::Off => return false,
            HudMode::Minimal => PILL_MINIMAL,
            HudMode::Standard => PILL_STANDARD,
            HudMode::Detailed => PILL_DETAILED,
        };
        let scale = scale_for(window.0, window.1, ui_scale);
        let size = (
            pixels(logical.0 * scale).min(window.0),
            pixels(logical.1 * scale).min(window.1),
        );
        let margin = pixels(PILL_MARGIN * scale);
        let far = |extent: u32, own: u32| i32::try_from(extent.saturating_sub(own + margin));
        let near = i32::try_from(margin);
        let origin = match corner {
            HudCorner::TopLeft => (near, near),
            HudCorner::TopRight => (far(window.0, size.0), near),
            HudCorner::BottomLeft => (near, far(window.1, size.1)),
            HudCorner::BottomRight => (far(window.0, size.0), far(window.1, size.1)),
        };
        self.origin = (origin.0.unwrap_or(0), origin.1.unwrap_or(0));
        self.origin = below_the_handle(self.origin, size, window, corner);
        if self.panel {
            // The pill is redrawn part by part over what the buffer holds: start it empty.
            self.buffer.clear();
        }
        self.panel = false;
        self.resize(size, scale);
        let fps = if stats.fps.is_finite() {
            stats.fps.max(0.0)
        } else {
            0.0
        };
        let frame = if stats.frame_time_ms.is_finite() {
            stats.frame_time_ms.max(0.0)
        } else {
            0.0
        };
        let (headline, detail) = match mode {
            HudMode::Off | HudMode::Minimal => (format!("{fps:.1} FPS"), None),
            HudMode::Standard => (format!("{fps:.1} FPS | {frame:.1}ms"), None),
            HudMode::Detailed => (
                format!("{fps:.1} FPS ({frame:.1}ms)"),
                Some(PillColumns::of(stats)),
            ),
        };
        if self.headline != headline {
            self.ui.set_headline(SharedString::from(headline.as_str()));
            self.headline = headline;
            self.fresh = true;
        }
        if self.detail != detail {
            let shown = detail.clone().unwrap_or_default();
            self.ui.set_detailed(detail.is_some());
            self.ui.set_tick(SharedString::from(shown.tick.as_str()));
            self.ui.set_draw(SharedString::from(shown.draw.as_str()));
            self.ui.set_low(SharedString::from(shown.low.as_str()));
            self.ui.set_audio(SharedString::from(shown.audio.as_str()));
            self.ui.set_ram(SharedString::from(shown.ram.as_str()));
            self.detail = detail;
            self.fresh = true;
        }
        let target_fps = effective_target_fps(stats.target_fps);
        // The rate only tints the headline, so it is passed on when the tint changes: a property
        // that moves by a fraction would draw the same pixels again.
        if fps_tint(self.ui.get_fps(), target_fps) != fps_tint(fps, target_fps) {
            self.ui.set_fps(fps);
            self.fresh = true;
        }
        if (self.ui.get_target_fps() - target_fps).abs() > f32::EPSILON {
            self.ui.set_target_fps(target_fps);
            self.fresh = true;
        }
        if self.ui.get_panel_open() {
            self.ui.set_panel_open(false);
            self.fresh = true;
        }
        true
    }

    /// Shows the panel over a `window` game window: `snapshot` scrolled past `scroll` rows and
    /// panned `pan` characters to the left (never past [`Self::max_pan`]), and the state of the
    /// quick `tools`.
    pub fn show_panel(
        &mut self,
        window: (u32, u32),
        ui_scale: f32,
        snapshot: &HudSnapshot,
        scroll: u32,
        pan: u32,
        tools: HudTools,
    ) {
        let scale = scale_for(window.0, window.1, ui_scale);
        self.origin = (0, 0);
        self.panel = true;
        self.resize(window, scale);
        self.narrow = Self::is_narrow(window.0, window.1, ui_scale);
        let tab = HudTab::ALL
            .iter()
            .position(|tab| *tab == snapshot.tab)
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(0);
        let variables = snapshot.tab == HudTab::Variables;
        let page_text = if variables {
            format!("Page {}/{}", snapshot.page + 1, snapshot.pages)
        } else {
            String::new()
        };
        let ui = &self.ui;
        // A property that is set to what it holds does not draw the window again, but the
        // comparisons are cheaper than finding that out.
        if !ui.get_panel_open() {
            ui.set_panel_open(true);
            self.fresh = true;
        }
        if ui.get_tab() != tab {
            ui.set_tab(tab);
            self.fresh = true;
        }
        if ui.get_narrow() != self.narrow {
            ui.set_narrow(self.narrow);
            self.fresh = true;
        }
        if ui.get_show_pager() != variables {
            ui.set_show_pager(variables);
            self.fresh = true;
        }
        if ui.get_page_text().as_str() != page_text {
            ui.set_page_text(SharedString::from(page_text.as_str()));
            self.fresh = true;
        }
        let speed = i32::try_from(tools.speed.clamp(1, MAX_SPEED)).unwrap_or(1);
        if ui.get_no_clip() != tools.no_clip
            || ui.get_show_collision() != tools.collisions
            || ui.get_show_event_ids() != tools.event_ids
            || ui.get_speed() != speed
            || ui.get_show_tools() != tools.enabled
        {
            ui.set_no_clip(tools.no_clip);
            ui.set_show_collision(tools.collisions);
            ui.set_show_event_ids(tools.event_ids);
            ui.set_speed(speed);
            ui.set_show_tools(tools.enabled);
            self.fresh = true;
        }
        let columns = i32::try_from(snapshot.columns()).unwrap_or(i32::MAX);
        if ui.get_content_columns() != columns {
            ui.set_content_columns(columns);
            self.fresh = true;
        }
        let pan = i32::try_from(pan).unwrap_or(i32::MAX);
        if ui.get_pan() != pan {
            ui.set_pan(pan);
            self.fresh = true;
        }
        let first = (scroll as usize).min(snapshot.rows.len().saturating_sub(1));
        let rows: Vec<HudRow> = snapshot
            .rows
            .iter()
            .skip(first)
            .take(VISIBLE_ROWS)
            .cloned()
            .collect();
        let engine = self.engine_fonts.as_ref().map(|fonts| fonts.borrow());
        let mut art = Art {
            font: self.font.as_deref(),
            engine: engine.as_deref(),
            scale: self.scale,
            cache: &mut self.art_cache,
        };
        if sync_rows(
            &self.pinned_model,
            &mut self.pinned,
            &snapshot.pinned,
            &mut art,
        ) {
            self.fresh = true;
        }
        if sync_rows(&self.rows_model, &mut self.rows, &rows, &mut art) {
            self.fresh = true;
        }
        self.rows_stale = false;
    }

    /// How many characters the rows of the panel can be panned: the widest row past the card.
    /// 0 while the rows fit, or the panel is not shown.
    pub fn max_pan(&self) -> u32 {
        u32::try_from(self.ui.get_max_pan()).unwrap_or(0)
    }

    /// Sizes the Slint window, drawing it again in full when the size is new.
    fn resize(&mut self, size: (u32, u32), scale: f32) {
        let same_scale = (scale - self.scale).abs() < f32::EPSILON;
        if size == self.size && same_scale && !self.buffer.is_empty() {
            return;
        }
        let scale_changed = !same_scale;
        self.size = size;
        self.scale = scale;
        if scale_changed {
            self.ui.global::<Env>().set_px_scale(scale);
            self.rows_changed();
        }
        let count = (size.0 as usize).saturating_mul(size.1 as usize);
        self.damage.clear();
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        // The scale first: the size is turned into logical pixels with the scale the window has.
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window.set_size(PhysicalSize::new(size.0, size.1));
        let _ = self.ui.show();
        self.fresh = true;
    }

    /// A press and release at window pixel `(x, y)`; what it did is in [`Self::take_events`].
    pub fn press(&mut self, x: i32, y: i32) {
        if !self.panel || self.buffer.is_empty() {
            return;
        }
        update_timers_and_animations();
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        let button = PointerEventButton::Left;
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.window
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.window
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        self.window.dispatch_event(WindowEvent::PointerExited);
    }

    /// What the player pressed since the last call.
    pub fn take_events(&mut self) -> Vec<HudEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// Draws the HUD if anything changed and returns whether it did. The pill keeps its buffer
    /// and redraws only the rectangles that changed; the panel is drawn again in full.
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        update_timers_and_animations();
        let stride = self.size.0 as usize;
        let panel = self.panel;
        let buffer = &mut self.buffer;
        let damage = &mut self.damage;
        let drew = self.window.draw_if_needed(|renderer| {
            if panel {
                renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
                // A new buffer is drawn over what it holds, and the HUD is translucent.
                buffer.fill(PremultipliedRgbaColor::default());
                renderer.render(buffer, stride);
            } else {
                renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
                // Line by line, each span is emptied before it is drawn.
                let region = renderer.render_by_line(Lines { buffer, stride });
                damage.extend(region.iter().map(|(at, size)| HudBounds {
                    x: at.x,
                    y: at.y,
                    width: size.width,
                    height: size.height,
                }));
            }
        });
        self.fresh |= drew;
        drew
    }

    /// Whether the last frame has not been taken since it was drawn.
    pub fn has_fresh_frame(&self) -> bool {
        self.fresh
    }

    /// Where the HUD is in the game's window, in pixels: the pill's corner, or the whole window
    /// for the panel.
    pub fn bounds(&self) -> HudBounds {
        HudBounds {
            x: self.origin.0,
            y: self.origin.1,
            width: self.size.0,
            height: self.size.1,
        }
    }

    /// Whether the panel is what the HUD shows.
    pub fn is_panel(&self) -> bool {
        self.panel
    }

    /// Whether the card has little room across, as of the last [`Self::show_panel`].
    pub fn narrow(&self) -> bool {
        self.narrow
    }

    /// Writes the last frame into the overlay layer's `pixels`, `layer_width` wide, at
    /// [`Self::bounds`], and marks it taken. The layer is premultiplied like the frame (see
    /// [`wolf_host::overlay_layer`]), so each pixel is copied as it is.
    pub fn copy_to_layer(&mut self, pixels: &mut [Color], layer_width: u32) {
        self.fresh = false;
        self.damage.clear();
        let whole = HudBounds {
            x: 0,
            y: 0,
            width: self.size.0,
            height: self.size.1,
        };
        self.copy_rect(pixels, layer_width, whole);
    }

    /// The window rectangles of the pill that were redrawn since the layer last took a frame.
    pub(crate) fn damage_in_window(&self) -> Vec<HudBounds> {
        self.damage
            .iter()
            .map(|rect| HudBounds {
                x: self.origin.0 + rect.x,
                y: self.origin.1 + rect.y,
                ..*rect
            })
            .collect()
    }

    /// Like [`Self::copy_to_layer`], for the redrawn rectangles alone, over a layer that holds
    /// the rest of the frame already.
    pub(crate) fn copy_damage_to_layer(&mut self, pixels: &mut [Color], layer_width: u32) {
        self.fresh = false;
        let mut damage = std::mem::take(&mut self.damage);
        for rect in damage.drain(..) {
            self.copy_rect(pixels, layer_width, rect);
        }
        self.damage = damage;
    }

    /// Copies `rect` of the frame (in the HUD's own pixels) into the layer, leaving out what
    /// falls past the right or bottom edge of the layer.
    fn copy_rect(&self, pixels: &mut [Color], layer_width: u32, rect: HudBounds) {
        let (stride, layer_width) = (self.size.0 as usize, layer_width as usize);
        let (x, y) = (
            usize::try_from(self.origin.0).unwrap_or(0),
            usize::try_from(self.origin.1).unwrap_or(0),
        );
        let left = usize::try_from(rect.x).unwrap_or(0);
        let top = usize::try_from(rect.y).unwrap_or(0);
        let right = (left + rect.width as usize)
            .min(stride)
            .min(layer_width.saturating_sub(x));
        let bottom = (top + rect.height as usize).min(self.size.1 as usize);
        if left >= right {
            return;
        }
        for row in top..bottom {
            let start = (y + row) * layer_width + x;
            let (Some(source), Some(target)) = (
                self.buffer.get(row * stride + left..row * stride + right),
                pixels.get_mut(start + left..start + right),
            ) else {
                break;
            };
            for (target, pixel) in target.iter_mut().zip(source) {
                *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
            }
        }
    }
}

/// The pill's buffer as Slint's line renderer asks for it.
struct Lines<'a> {
    buffer: &'a mut [PremultipliedRgbaColor],
    stride: usize,
}

impl LineBufferProvider for Lines<'_> {
    type TargetPixel = PremultipliedRgbaColor;

    fn process_line(
        &mut self,
        line: usize,
        range: std::ops::Range<usize>,
        render: impl FnOnce(&mut [PremultipliedRgbaColor]),
    ) {
        let start = line * self.stride;
        if let Some(span) = self.buffer.get_mut(start + range.start..start + range.end) {
            render(span);
        }
    }
}

/// Which of its three colours `HudColors.fps-color` (`ui/hud/perf_pill.slint`) gives `fps`
/// against the rate the game runs at.
fn fps_tint(fps: f32, target_fps: f32) -> u8 {
    let target = if target_fps > 0.0 { target_fps } else { 60.0 };
    if fps >= target * 0.96 {
        0
    } else if fps >= target * 0.5 {
        1
    } else {
        2
    }
}

/// The figures of the detailed pill's second line, each shown in a fixed-width column of its own
/// (`ui/hud/perf_pill.slint`) so that a figure that changes never moves the others. The tick and
/// draw times are in milliseconds, read against the 16.7 ms a frame has at 60 fps; an empty audio
/// or memory figure hides its column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PillColumns {
    tick: String,
    draw: String,
    /// The 1% low frame rate, empty until the front end has measured presents.
    low: String,
    audio: String,
    ram: String,
}

impl PillColumns {
    fn of(stats: &HudStats) -> Self {
        let low = stats.low_1_pct_fps.map_or_else(String::new, |low| {
            let low = if low.is_finite() { low.max(0.0) } else { 0.0 };
            format!("{low:.1}")
        });
        let audio = stats.audio_latency_ms.map_or_else(String::new, |ms| {
            let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
            format!("{ms:.1}ms")
        });
        let ram = stats
            .heap_bytes
            .map_or_else(String::new, |bytes| format!("{}MB", bytes >> 20));
        Self {
            tick: micros_as_ms(stats.tick_time_us),
            draw: micros_as_ms(stats.draw_time_us),
            low,
            audio,
            ram,
        }
    }
}

/// `value` logical-to-physical pixels, rounded up.
fn pixels(value: f32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = value.max(1.0).ceil() as u32;
    whole
}

/// The most texts whose images are kept at once.
const ART_CACHE_CAPACITY: usize = 512;

/// The images of the texts Slint has no glyphs for, by text: a row that changes (a figure beside a
/// Japanese name) does not rasterize the name again. They hold for one face, one set of game fonts
/// and one scale; the owner clears them when any of these changes.
#[derive(Default)]
struct ArtCache {
    images: HashMap<String, Image>,
    /// How many texts were rasterized, for a test.
    #[cfg(test)]
    rasterized: usize,
}

impl ArtCache {
    /// The image of `text`, made by `rasterize` when it is not held. A full cache starts over: the
    /// texts on show are few, and are soon back.
    fn image(&mut self, text: &str, rasterize: impl FnOnce() -> Image) -> Image {
        if let Some(image) = self.images.get(text) {
            return image.clone();
        }
        if self.images.len() >= ART_CACHE_CAPACITY {
            self.images.clear();
        }
        let image = rasterize();
        #[cfg(test)]
        {
            self.rasterized += 1;
        }
        self.images.insert(text.to_owned(), image.clone());
        image
    }

    fn clear(&mut self) {
        self.images.clear();
    }
}

/// What draws a cell Slint has no glyphs for: the device's interface face, the game's fonts (for
/// their plain fallback faces), the window's scale, and the images made so far.
struct Art<'a> {
    font: Option<&'a wolf_render::FontFace>,
    engine: Option<&'a FontEngine>,
    scale: f32,
    cache: &'a mut ArtCache,
}

impl Art<'_> {
    /// Whether [`Self::image`] has a glyph for every letter of `text`; one with another letter is
    /// left to Slint and the system's fonts.
    fn draws(&self, text: &str) -> bool {
        text.chars().all(|c| {
            glyph_face(c, self.font, self.engine).0 != GlyphSource::Bitmap
                || wolf_render::font::has_glyph(c)
        })
    }

    /// `text` rasterized in white on one line, for the component to tint.
    fn image(&mut self, text: &str) -> Image {
        let (font, engine, scale) = (self.font, self.engine, self.scale);
        self.cache
            .image(text, || cell_art(text, font, engine, scale))
    }
}

/// The logical size of the panel's text, as `font-size` in the component.
const CELL_TEXT_SIZE: f32 = 12.0;

/// The widest a rasterized text is, in pixels.
const MAX_ART_WIDTH: u32 = 4096;

/// Where the glyph of a character of a cell comes from, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlyphSource {
    /// The device's interface face ([`SlintHud::set_font`]), the face the panel's own text reads
    /// like.
    Ui,
    /// A plain fallback face of the game's fonts ([`FontEngine::fallback_face`]): the Japanese
    /// (or symbol, or Hangul) face behind the game's own.
    Fallback,
    /// A font of the game's slots, the primary one first: a last resort, as it may be a
    /// decorative face.
    GameSlot,
    /// No face has it: the built-in 8 x 8 font.
    Bitmap,
}

/// The face that draws `c` in a cell, and where it comes from: the interface face when it has the
/// glyph, else a plain fallback face of the game's fonts, else a font of the game's slots.
fn glyph_face<'a>(
    c: char,
    font: Option<&'a wolf_render::FontFace>,
    engine: Option<&'a FontEngine>,
) -> (GlyphSource, Option<&'a wolf_render::FontFace>) {
    if let Some(face) = font.filter(|face| face.has_glyph(c)) {
        return (GlyphSource::Ui, Some(face));
    }
    if let Some(face) = engine.and_then(|engine| engine.fallback_face(c)) {
        return (GlyphSource::Fallback, Some(face));
    }
    if let Some(face) = engine.and_then(|engine| engine.glyph_face(0, c)) {
        return (GlyphSource::GameSlot, Some(face));
    }
    (GlyphSource::Bitmap, None)
}

/// Where each character of `text` takes its glyph from (see [`glyph_face`]).
#[cfg(test)]
fn glyph_sources(
    text: &str,
    font: Option<&wolf_render::FontFace>,
    engine: Option<&FontEngine>,
) -> Vec<GlyphSource> {
    text.chars()
        .map(|c| glyph_face(c, font, engine).0)
        .collect()
}

/// `text` drawn in white, glyph by glyph, at the panel's text size ([`CELL_TEXT_SIZE`] logical
/// pixels at `scale`), each character by the face [`glyph_face`] picks for it, so a row reads in
/// the interface's face and only the characters it lacks come from elsewhere. The glyphs share the
/// baseline of the interface face, whose line is centred in the image as Slint centres its text in
/// a cell, so the image lines up with the plain text beside it; the image is tall enough for the
/// other faces' ascents and descents too. Text that no face draws is the built-in font's.
fn cell_art(
    text: &str,
    font: Option<&wolf_render::FontFace>,
    engine: Option<&FontEngine>,
    scale: f32,
) -> Image {
    let px = (CELL_TEXT_SIZE * scale).max(1.0);
    let glyphs: Vec<(char, Option<&wolf_render::FontFace>)> = text
        .chars()
        .map(|c| (c, glyph_face(c, font, engine).1))
        .collect();
    let Some(line_face) = font.or_else(|| glyphs.iter().find_map(|&(_, face)| face)) else {
        let cells = cell_scale_for(CELL_TEXT_SIZE, scale, false);
        return text_art(text, None, cells, Color::WHITE);
    };
    // The built-in font's glyphs fill a cell of about the text's height.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let bitmap_scale = (px / 8.0).round().max(1.0) as u32;
    // Pixel counts are far below f32's exact range.
    #[allow(clippy::cast_precision_loss)]
    let bitmap_px = (8 * bitmap_scale) as f32;
    // The middle of the interface face's line, above the baseline (`descent` is negative).
    let (ascent, descent) = line_face.line_ascent_descent(px);
    let middle = f32::midpoint(ascent, descent);
    let mut half = (ascent - middle).max(middle - descent);
    let mut width = 0.0f32;
    for &(c, face) in &glyphs {
        match face {
            Some(face) => {
                let (up, down) = face.line_ascent_descent(px);
                half = half.max(up - middle).max(middle - down);
                width += face.advance_width(c, px);
            }
            None => {
                half = half.max(bitmap_px - middle).max(middle);
                width += bitmap_px;
            }
        }
    }
    let width = to_pixels(width).clamp(1, MAX_ART_WIDTH);
    let height = to_pixels(2.0 * half).max(1);
    let baseline = half + middle;
    let mut pixels = vec![Color::TRANSPARENT; width as usize * height as usize];
    {
        let mut canvas = OverlayCanvas::from_slice(width, height, &mut pixels);
        let mut pen = 0.0f32;
        for (c, face) in glyphs {
            let Some(face) = face else {
                let top = to_i32(baseline - bitmap_px);
                canvas.draw_text(&c.to_string(), to_i32(pen), top, bitmap_scale, Color::WHITE);
                pen += bitmap_px;
                continue;
            };
            pen += canvas.draw_face_glyph(face, c, (pen, baseline), px, Color::WHITE);
        }
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    for (target, pixel) in buffer.make_mut_slice().iter_mut().zip(&pixels) {
        *target = Rgba8Pixel {
            r: pixel.r,
            g: pixel.g,
            b: pixel.b,
            a: pixel.a,
        };
    }
    Image::from_rgba8(buffer)
}

/// `value` pixels rounded up to a whole count (a sum that overshoots a whole number by a rounding
/// error is not a pixel more), saturating.
fn to_pixels(value: f32) -> u32 {
    // A float-to-int `as` saturates and maps NaN to 0.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = (value - 1e-3).ceil().max(0.0) as u32;
    whole
}

/// `value` rounded to the nearest `i32`, saturating.
fn to_i32(value: f32) -> i32 {
    // A float-to-int `as` saturates and maps NaN to 0.
    #[allow(clippy::cast_possible_truncation)]
    let whole = value.round() as i32;
    whole
}

fn cell_data(row: &HudRow, art: &mut Art<'_>) -> HudRowData {
    let cells: Vec<HudCellData> = row
        .cells
        .iter()
        .map(|cell| {
            let tone = match cell.tone {
                HudTone::Label => 0,
                HudTone::Value => 1,
                HudTone::Title => 2,
                HudTone::Warn => 3,
            };
            // Slint draws only the glyphs it was built with; the rest is rasterized here in white
            // and tinted by the component.
            let image = (!is_embedded_text(&cell.text) && art.draws(&cell.text))
                .then(|| art.image(&cell.text));
            HudCellData {
                text: SharedString::from(cell.text.as_str()),
                tone,
                width: i32::try_from(cell.width).unwrap_or(0),
                has_art: image.is_some(),
                art: image.unwrap_or_else(Image::default),
            }
        })
        .collect();
    HudRowData {
        indent: i32::try_from(row.indent).unwrap_or(0),
        panel: match row.panel {
            HudPanel::None => 0,
            HudPanel::Top => 1,
            HudPanel::Middle => 2,
            HudPanel::Bottom => 3,
        },
        cells: ModelRc::new(VecModel::from(cells)),
    }
}
/// Makes `model` hold `wanted`: a list of the same length changes only the rows that differ (the
/// repeater keeps its items), another length replaces the lot. True when anything changed.
fn sync_rows(
    model: &VecModel<HudRowData>,
    held: &mut Vec<HudRow>,
    wanted: &[HudRow],
    art: &mut Art<'_>,
) -> bool {
    if held == wanted {
        return false;
    }
    if held.len() == wanted.len() {
        for (index, (old, new)) in held.iter().zip(wanted).enumerate() {
            if old != new {
                model.set_row_data(index, cell_data(new, art));
            }
        }
    } else {
        model.set_vec(
            wanted
                .iter()
                .map(|row| cell_data(row, art))
                .collect::<Vec<_>>(),
        );
    }
    held.clear();
    held.extend_from_slice(wanted);
    true
}
/// A top corner's pill at `origin` that reaches under the middle of the top edge, where the
/// island's handle hangs, moves below the handle.
fn below_the_handle(
    origin: (i32, i32),
    size: (u32, u32),
    window: (u32, u32),
    corner: HudCorner,
) -> (i32, i32) {
    if !matches!(corner, HudCorner::TopLeft | HudCorner::TopRight) {
        return origin;
    }
    let scale = island_scale(window.0, window.1, 1.0);
    let (half, height) = (pixels(32.0 * scale), pixels(32.0 * scale));
    let middle = i64::from(window.0 / 2);
    let left = i64::from(origin.0);
    if left >= middle + i64::from(half) || left + i64::from(size.0) <= middle - i64::from(half) {
        return origin;
    }
    (origin.0, i32::try_from(height).unwrap_or(origin.1))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]

    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_render::HudCell;
    use wolf_render::test_font::{TestGlyph, synthetic_font_with};

    fn stats() -> HudStats {
        HudStats {
            fps: 60.0,
            frame_time_ms: 16.6,
            tick_time_us: 120,
            draw_time_us: 340,
            heap_bytes: Some(48 << 20),
            audio_latency_ms: None,
            low_1_pct_fps: None,
            target_fps: 60.0,
        }
    }

    fn row(text: &str) -> HudRow {
        HudRow {
            indent: 0,
            cells: vec![HudCell {
                text: text.to_owned(),
                tone: HudTone::Value,
                width: 0,
            }],
            panel: HudPanel::None,
        }
    }

    fn snapshot(tab: HudTab) -> HudSnapshot {
        HudSnapshot {
            tab,
            page: 0,
            pages: 500,
            pinned: vec![row("pinned")],
            rows: (0..40).map(|n| row(&format!("row {n}"))).collect(),
        }
    }

    fn tools() -> HudTools {
        HudTools {
            no_clip: false,
            collisions: false,
            event_ids: false,
            speed: 1,
            enabled: true,
        }
    }

    fn opaque(hud: &SlintHud) -> usize {
        hud.buffer.iter().filter(|pixel| pixel.alpha > 0).count()
    }

    #[test]
    fn the_off_mode_has_no_pill() {
        let mut hud = SlintHud::new();
        assert!(!hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Off,
            HudCorner::TopRight,
            &stats()
        ));
    }

    #[test]
    fn a_top_corner_pill_that_reaches_the_middle_drops_below_the_islands_handle() {
        let mut hud = SlintHud::new();
        let bar = crate::quick_bar::QuickBar::new();
        for window in [(780, 1688), (1688, 780), (1280, 720)] {
            let scale = island_scale(window.0, window.1, 1.0);
            let handle = bar.layout(window.0, window.1, scale, scale).handle;
            for mode in [HudMode::Minimal, HudMode::Standard, HudMode::Detailed] {
                for corner in [HudCorner::TopLeft, HudCorner::TopRight] {
                    assert!(hud.show_pill(window, 1.0, mode, corner, &stats()));
                    let pill = hud.bounds();
                    let apart_x = pill.x + pill.width as i32 <= handle.x
                        || handle.x + handle.width as i32 <= pill.x;
                    let below = pill.y >= handle.y + handle.height as i32;
                    assert!(
                        apart_x || below,
                        "{window:?} {mode:?} {corner:?}: {pill:?} {handle:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_pill_is_as_large_as_its_mode_and_sits_in_its_corner() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        for (mode, width, height) in [
            (HudMode::Minimal, 96.0, 30.0),
            (HudMode::Standard, 178.0, 30.0),
            (HudMode::Detailed, 480.0, 52.0),
        ] {
            assert!(hud.show_pill(window, 1.0, mode, HudCorner::TopLeft, &stats()));
            let scale = scale_for(window.0, window.1, 1.0);
            let bounds = hud.bounds();
            assert_eq!(bounds.width, pixels(width * scale), "{mode:?}");
            assert_eq!(bounds.height, pixels(height * scale), "{mode:?}");
            // The detailed pill reaches the middle here, so it sits below the island's handle.
            let top = if mode == HudMode::Detailed {
                pixels(32.0 * island_scale(window.0, window.1, 1.0))
            } else {
                pixels(12.0 * scale)
            };
            assert_eq!(
                (bounds.x, bounds.y),
                (pixels(12.0 * scale) as i32, top as i32),
                "{mode:?}"
            );
        }
        assert!(hud.show_pill(
            window,
            1.0,
            HudMode::Minimal,
            HudCorner::BottomRight,
            &stats()
        ));
        let bounds = hud.bounds();
        let margin = pixels(12.0 * scale_for(window.0, window.1, 1.0));
        assert_eq!(bounds.x as u32 + bounds.width + margin, window.0);
        assert_eq!(bounds.y as u32 + bounds.height + margin, window.1);
    }

    #[test]
    fn the_detailed_pill_shows_the_audio_delay_before_the_memory() {
        let mut hud = SlintHud::new();
        let show = |hud: &mut SlintHud, stats: &HudStats| {
            assert!(hud.show_pill(
                (1280, 720),
                1.0,
                HudMode::Detailed,
                HudCorner::TopLeft,
                stats
            ));
        };
        show(&mut hud, &stats());
        assert!(hud.ui.get_detailed());
        assert_eq!(hud.ui.get_audio().as_str(), "", "no audio column");
        let with_audio = HudStats {
            audio_latency_ms: Some(12.34),
            ..stats()
        };
        show(&mut hud, &with_audio);
        let columns = |hud: &SlintHud| {
            [
                hud.ui.get_tick().to_string(),
                hud.ui.get_draw().to_string(),
                hud.ui.get_audio().to_string(),
                hud.ui.get_ram().to_string(),
            ]
        };
        assert_eq!(columns(&hud), ["0.1ms", "0.3ms", "12.3ms", "48MB"]);
        // The shorter modes keep their one line.
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Standard,
            HudCorner::TopLeft,
            &with_audio
        ));
        assert!(!hud.ui.get_detailed());
        assert_eq!(hud.detail, None);
    }

    #[test]
    fn the_detailed_pill_shows_tick_and_draw_in_milliseconds_in_fixed_columns() {
        let columns = PillColumns::of(&HudStats {
            tick_time_us: 1_234,
            draw_time_us: 16_667,
            heap_bytes: None,
            ..stats()
        });
        assert_eq!(
            columns,
            PillColumns {
                tick: "1.2ms".to_owned(),
                draw: "16.7ms".to_owned(),
                low: String::new(),
                audio: String::new(),
                ram: String::new(),
            }
        );
        assert_eq!(PillColumns::of(&stats()).tick, "0.1ms", "120 us");
        // A figure that gains a digit leaves the pill's columns, and the pill, where they were:
        // the pixels of the draw column's label do not move.
        let mut hud = SlintHud::new();
        let label_pixels = |hud: &mut SlintHud, stats: &HudStats| {
            assert!(hud.show_pill(
                (1280, 720),
                1.0,
                HudMode::Detailed,
                HudCorner::TopLeft,
                stats
            ));
            hud.refresh();
            let width = hud.size.0 as usize;
            // The leftmost lit pixel of each row of the lower half, right of the tick column.
            let half = hud.size.1 as usize / 2;
            let mut edges = Vec::new();
            for row in half..hud.size.1 as usize {
                let line = &hud.buffer[row * width..(row + 1) * width];
                let lit: Vec<usize> = line
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.alpha == 255 && p.red > 90)
                    .map(|(x, _)| x)
                    .collect();
                edges.push(lit);
            }
            edges
        };
        let short = HudStats {
            tick_time_us: 100,
            draw_time_us: 100,
            ..stats()
        };
        let long = HudStats {
            tick_time_us: 123_456,
            draw_time_us: 100,
            ..stats()
        };
        let a = label_pixels(&mut hud, &short);
        let b = label_pixels(&mut hud, &long);
        // The lit pixels past the tick column (its value box ends well before 140 logical
        // pixels) are the same: only the tick figure changed.
        let scale = scale_for(1280, 720, 1.0);
        let past_tick = pixels(140.0 * scale) as usize;
        let tail = |rows: &[Vec<usize>]| -> Vec<Vec<usize>> {
            rows.iter()
                .map(|row| row.iter().copied().filter(|&x| x >= past_tick).collect())
                .collect()
        };
        assert_eq!(tail(&a), tail(&b));
        assert!(a != b, "the tick figure itself changed");
    }

    #[test]
    fn the_pill_draws_a_translucent_capsule_and_only_when_something_changed() {
        let mut hud = SlintHud::new();
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Detailed,
            HudCorner::TopRight,
            &stats()
        ));
        assert!(hud.refresh());
        assert!(hud.has_fresh_frame());
        assert!(opaque(&hud) > 0, "the pill is drawn");
        // The corners of the capsule are clear: it is rounded.
        assert_eq!(hud.buffer[0].alpha, 0);
        let mut layer = vec![Color::rgba(0, 0, 0, 0); 1280 * 720];
        hud.copy_to_layer(&mut layer, 1280);
        assert!(!hud.has_fresh_frame(), "the frame is taken");
        let bounds = hud.bounds();
        let inside = layer[(bounds.y as usize + 5) * 1280 + bounds.x as usize + 20];
        assert!(inside.a > 0, "the pill's fill reaches the layer");
        assert_eq!(layer[0].a, 0, "nothing outside it");
        // The same figures change nothing.
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Detailed,
            HudCorner::TopRight,
            &stats()
        ));
        assert!(!hud.refresh());
        assert!(!hud.has_fresh_frame());
        // A new figure draws it again.
        let slower = HudStats {
            fps: 24.0,
            ..stats()
        };
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Detailed,
            HudCorner::TopRight,
            &slower
        ));
        assert!(hud.refresh());
    }

    #[test]
    fn the_pill_tints_its_frame_rate_by_how_healthy_it_is() {
        let mut hud = SlintHud::new();
        let mut headline_pixels = |fps: f32| {
            let stats = HudStats { fps, ..stats() };
            assert!(hud.show_pill(
                (1280, 720),
                1.0,
                HudMode::Minimal,
                HudCorner::TopRight,
                &stats
            ));
            hud.refresh();
            // The most saturated channel among the pixels of the text.
            let mut hues = [0u64; 3];
            for pixel in &hud.buffer {
                if pixel.alpha == 255 && pixel.red.max(pixel.green).max(pixel.blue) > 120 {
                    hues[0] += u64::from(pixel.red);
                    hues[1] += u64::from(pixel.green);
                    hues[2] += u64::from(pixel.blue);
                }
            }
            hues
        };
        let good = headline_pixels(60.0);
        assert!(good[1] > good[0] && good[1] > good[2], "green: {good:?}");
        let low = headline_pixels(45.0);
        assert!(low[0] > low[2] && low[1] > low[2], "amber: {low:?}");
        let bad = headline_pixels(12.0);
        assert!(bad[0] > bad[1] && bad[0] > bad[2], "red: {bad:?}");
    }

    #[test]
    fn the_detailed_pill_shows_the_one_percent_low_only_when_measured() {
        assert_eq!(PillColumns::of(&stats()).low, "", "None: no figure");
        let low = |value: f32| {
            PillColumns::of(&HudStats {
                low_1_pct_fps: Some(value),
                ..stats()
            })
            .low
        };
        assert_eq!(low(58.82), "58.8");
        assert_eq!(low(144.0), "144.0");
        assert_eq!(low(f32::NAN), "0.0");
        assert_eq!(low(-3.0), "0.0");

        let mut hud = SlintHud::new();
        let show = |hud: &mut SlintHud, stats: &HudStats| {
            assert!(hud.show_pill(
                (1280, 720),
                1.0,
                HudMode::Detailed,
                HudCorner::TopLeft,
                stats
            ));
            hud.refresh();
        };
        show(&mut hud, &stats());
        assert_eq!(hud.ui.get_low().as_str(), "", "no column before samples");
        let lit = |hud: &SlintHud| {
            hud.buffer
                .iter()
                .filter(|p| p.alpha == 255 && p.red > 90)
                .count()
        };
        let without = lit(&hud);
        let measured = HudStats {
            low_1_pct_fps: Some(59.2),
            ..stats()
        };
        show(&mut hud, &measured);
        assert_eq!(hud.ui.get_low().as_str(), "59.2");
        assert!(lit(&hud) > without, "the column is drawn");
        show(&mut hud, &stats());
        assert_eq!(
            hud.ui.get_low().as_str(),
            "",
            "and goes with the measurement"
        );
        // The shorter modes keep their one line.
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Standard,
            HudCorner::TopLeft,
            &measured
        ));
        assert_eq!(hud.detail, None);
    }

    #[test]
    fn the_detailed_pill_holds_all_its_columns_without_clipping() {
        let mut hud = SlintHud::new();
        let widest = HudStats {
            fps: 144.0,
            frame_time_ms: 6.9,
            tick_time_us: 123_456,
            draw_time_us: 123_456,
            heap_bytes: Some(1999 << 20),
            audio_latency_ms: Some(123.4),
            low_1_pct_fps: Some(144.0),
            target_fps: 144.0,
        };
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Detailed,
            HudCorner::TopLeft,
            &widest
        ));
        hud.refresh();
        let width = hud.size.0 as usize;
        let scale = scale_for(1280, 720, 1.0);
        // The text of the last column ends inside the capsule's right padding (10 logical pixels).
        let rightmost = hud
            .buffer
            .chunks(width)
            .flat_map(|line| {
                line.iter()
                    .enumerate()
                    .filter(|(_, p)| p.alpha == 255 && p.red > 90)
                    .map(|(x, _)| x)
            })
            .max()
            .expect("the pill has text");
        assert!(
            rightmost + pixels(8.0 * scale) as usize <= width,
            "text reaches {rightmost} of {width}"
        );
    }

    #[test]
    fn the_pill_tints_its_frame_rate_against_the_games_target() {
        let mut hud = SlintHud::new();
        let mut hue_of = |fps: f32, target_fps: f32| {
            let stats = HudStats {
                fps,
                target_fps,
                ..stats()
            };
            assert!(hud.show_pill(
                (1280, 720),
                1.0,
                HudMode::Minimal,
                HudCorner::TopRight,
                &stats
            ));
            hud.refresh();
            let mut hues = [0u64; 3];
            for pixel in &hud.buffer {
                if pixel.alpha == 255 && pixel.red.max(pixel.green).max(pixel.blue) > 120 {
                    hues[0] += u64::from(pixel.red);
                    hues[1] += u64::from(pixel.green);
                    hues[2] += u64::from(pixel.blue);
                }
            }
            hues
        };
        let is_green = |h: [u64; 3]| h[1] > h[0] && h[1] > h[2];
        // Amber has a strong green and almost no blue; red has the two alike.
        let is_amber = |h: [u64; 3]| h[0] > h[1] && h[1] > h[2] * 2;
        let is_red = |h: [u64; 3]| h[0] > h[1] && h[0] > h[2];
        // A 30 fps game running at 30 is healthy.
        let steady = hue_of(30.0, 30.0);
        assert!(is_green(steady), "30 of 30 is green: {steady:?}");
        // The same rate in a 60 fps game is struggling, and an unset target means 60.
        let halved = hue_of(30.0, 60.0);
        assert!(is_amber(halved), "30 of 60 is amber: {halved:?}");
        assert_eq!(hue_of(30.0, 0.0), halved, "0 means 60");
        // Below half of the target is bad; just under 96% of it is amber.
        let bad = hue_of(14.0, 30.0);
        assert!(is_red(bad), "14 of 30 is red: {bad:?}");
        let near = hue_of(28.0, 30.0);
        assert!(is_amber(near), "28 of 30 is amber: {near:?}");
        let fast = hue_of(144.0, 144.0);
        assert!(is_green(fast), "144 of 144 is green: {fast:?}");
    }

    #[test]
    fn the_panel_fills_the_window_with_a_card_and_hands_back_its_presses() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        hud.show_panel(window, 1.0, &snapshot(HudTab::Engine), 0, 0, tools());
        assert!(hud.refresh());
        assert!(hud.is_panel());
        assert_eq!(
            (hud.bounds().width, hud.bounds().height),
            window,
            "the panel is the window"
        );
        assert_eq!(hud.bounds().x, 0);
        assert!(
            opaque(&hud) > 1280 * 720 / 2,
            "the backdrop covers the game"
        );
        // A press on the backdrop, in a corner of the window, closes it.
        hud.press(4, 4);
        assert_eq!(hud.take_events(), [HudEvent::Close]);
        // A press in the middle of the card, on no control, is nothing.
        hud.press(640, 600);
        assert_eq!(hud.take_events(), []);
    }

    #[test]
    fn a_press_on_a_tab_a_tool_or_the_stepper_is_an_event() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        hud.show_panel(window, 1.0, &snapshot(HudTab::Engine), 0, 0, tools());
        hud.refresh();
        let scale = scale_for(window.0, window.1, 1.0);
        let card_x = hud.ui.get_card_width();
        assert!(card_x > 0.0, "the card is laid out");
        // The card is centred; the controls stand at fixed offsets from its top, in logical
        // pixels: padding 14, the title row 28, a gap 10, the tab row 28, a gap 10, the tools.
        let card_left = (1280.0 / scale - card_x) / 2.0;
        let card_top = (720.0 / scale - 900.0_f32.min(720.0 / scale - 16.0)) / 2.0;
        let tab_row = card_top + 14.0 + 28.0 + 10.0 + 14.0;
        let tools_row = tab_row + 14.0 + 10.0 + 14.0;
        let press = |hud: &mut SlintHud, x: f32, y: f32| {
            hud.press((x * scale) as i32, (y * scale) as i32);
            hud.take_events()
        };
        // The second tab is Pictures: the tabs share the row, so its middle is left of the card's
        // centre by about a tab and a half.
        let tab_events = press(&mut hud, card_left + card_x * 0.3, tab_row);
        assert_eq!(tab_events.len(), 1, "{tab_events:?}");
        assert!(matches!(tab_events[0], HudEvent::Tab(_)));
        // The first tool is No-Clip, at the card's left edge.
        assert_eq!(
            press(&mut hud, card_left + 14.0 + 20.0, tools_row),
            [HudEvent::Tool(HudTool::NoClip)]
        );
    }

    #[test]
    fn the_copy_chips_of_the_header_ask_for_the_tab_and_for_the_report() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        hud.show_panel(window, 1.0, &snapshot(HudTab::Engine), 0, 0, tools());
        hud.refresh();
        let scale = scale_for(window.0, window.1, 1.0);
        let card = hud.ui.get_card_width();
        let card_left = (1280.0 / scale - card) / 2.0;
        let card_top = (720.0 / scale - 900.0_f32.min(720.0 / scale - 16.0)) / 2.0;
        // The title row: sweep it from the right and note what each press asks for.
        let mut seen: Vec<HudEvent> = Vec::new();
        let mut x = card_left + card - 14.0;
        while x > card_left + card * 0.5 {
            hud.press(
                (x * scale) as i32,
                ((card_top + 14.0 + 14.0) * scale) as i32,
            );
            for event in hud.take_events() {
                if seen.last() != Some(&event) {
                    seen.push(event);
                }
            }
            x -= 3.0;
        }
        assert_eq!(
            seen,
            [
                HudEvent::Close,
                HudEvent::Copy(HudCopy::Bundle),
                HudEvent::Copy(HudCopy::Report),
                HudEvent::Copy(HudCopy::Tab)
            ],
            "Close, Bundle, Report and Copy from the right"
        );
    }

    #[test]
    fn a_copy_chip_shows_its_word_until_it_is_cleared() {
        let mut hud = SlintHud::new();
        hud.show_panel((1280, 720), 1.0, &snapshot(HudTab::Engine), 0, 0, tools());
        hud.refresh();
        let pixels = |hud: &SlintHud| -> Vec<[u8; 4]> {
            hud.buffer
                .iter()
                .map(|pixel| [pixel.red, pixel.green, pixel.blue, pixel.alpha])
                .collect()
        };
        let before = pixels(&hud);
        hud.set_copy_note(HudCopy::Tab, "Copied");
        assert!(hud.has_fresh_frame());
        hud.refresh();
        assert!(pixels(&hud) != before, "the chip says Copied");
        hud.set_copy_note(HudCopy::Tab, "");
        hud.refresh();
        assert!(pixels(&hud) == before, "and goes back to Copy");
    }

    #[test]
    fn text_slint_has_no_glyphs_for_is_drawn_as_an_image_of_it() {
        let mut hud = SlintHud::new();
        let mut japanese = snapshot(HudTab::Pictures);
        japanese.rows = vec![
            row("plain.png"),
            row("\u{65e5}\u{672c}\u{8a9e}\u{30c6}.png"),
        ];
        hud.show_panel((1280, 720), 1.0, &japanese, 0, 0, tools());
        let cell = |model: &VecModel<HudRowData>, at: usize| {
            let row = model.row_data(at).unwrap();
            row.cells.row_data(0).unwrap()
        };
        let plain = cell(&hud.rows_model, 0);
        let kanji = cell(&hud.rows_model, 1);
        assert!(!plain.has_art, "ASCII is Slint's own text");
        assert!(kanji.has_art, "Japanese is an image");
        assert!(kanji.art.size().width > 0 && kanji.art.size().height > 0);
        assert_eq!(kanji.text.as_str(), "\u{65e5}\u{672c}\u{8a9e}\u{30c6}.png");
    }

    fn face(name: &str, glyphs: &[(char, u16)]) -> wolf_render::FontFace {
        let glyphs: Vec<TestGlyph> = glyphs
            .iter()
            .map(|&(c, advance)| TestGlyph {
                c,
                advance,
                bottom: 0,
            })
            .collect();
        wolf_render::FontFace::from_vec(synthetic_font_with(name, &glyphs, 800), 0).unwrap()
    }

    fn first_cell(hud: &SlintHud) -> HudCellData {
        hud.rows_model
            .row_data(0)
            .unwrap()
            .cells
            .row_data(0)
            .unwrap()
    }

    #[test]
    fn a_mixed_cell_reads_in_the_interface_face_and_takes_only_its_missing_glyphs_elsewhere() {
        // The interface face has the Latin letter; the game's primary (decorative) font has both,
        // wider; its plain fallback face has the kana.
        let ui = face("UI", &[('a', 500)]);
        let slot = synthetic_font_with(
            "Decorative",
            &[
                TestGlyph {
                    c: 'a',
                    advance: 900,
                    bottom: 0,
                },
                TestGlyph {
                    c: '\u{3042}',
                    advance: 1000,
                    bottom: 0,
                },
            ],
            800,
        );
        let kana = synthetic_font_with(
            "Kana",
            &[TestGlyph {
                c: '\u{3042}',
                advance: 800,
                bottom: 0,
            }],
            800,
        );
        let mut engine = FontEngine::new();
        engine.load_font_bytes(0, &slot).unwrap();
        let slot_only = {
            let mut fonts = FontEngine::new();
            fonts.load_font_bytes(0, &slot).unwrap();
            fonts
        };
        engine.load_fallback_bytes(&kana, 0).unwrap();
        let text = "a\u{3042}\u{2603}";
        assert_eq!(
            glyph_sources(text, Some(&ui), Some(&engine)),
            [GlyphSource::Ui, GlyphSource::Fallback, GlyphSource::Bitmap],
            "the interface face first, the plain fallback for the kana"
        );
        assert_eq!(
            glyph_sources(text, Some(&ui), Some(&slot_only)),
            [GlyphSource::Ui, GlyphSource::GameSlot, GlyphSource::Bitmap],
            "the game's own font only as a last resort"
        );
        assert_eq!(
            glyph_sources("a", None, Some(&slot_only)),
            [GlyphSource::GameSlot]
        );

        // Drawn: the cell is as wide as the interface face's `a` and the fallback's kana, not as
        // the decorative font would draw them.
        let mut hud = SlintHud::new();
        let ui = Arc::new(ui);
        hud.set_font(Some(Arc::clone(&ui)));
        hud.set_engine_fonts(Some(Rc::new(RefCell::new(engine))));
        let mut shown = snapshot(HudTab::Pictures);
        shown.rows = vec![row("a\u{3042}")];
        hud.show_panel((1280, 720), 1.0, &shown, 0, 0, tools());
        let cell = first_cell(&hud);
        assert!(cell.has_art);
        let px = CELL_TEXT_SIZE * hud.scale;
        let clean = (0.5f32 + 0.8) * px;
        let decorative = (0.9f32 + 1.0) * px;
        assert_eq!(cell.art.size().width, clean.ceil() as u32, "{px} px");
        assert!(cell.art.size().width < decorative.floor() as u32);
        // The line is the interface face's, centred like Slint's text: an em of 800 up and 200
        // down is a px-tall image.
        assert_eq!(cell.art.size().height, px.ceil() as u32);
        let pixels = cell.art.to_rgba8().expect("a pixel image");
        assert!(pixels.as_slice().iter().any(|p| p.a > 0), "it has ink");
    }

    #[test]
    fn the_games_fonts_draw_what_no_other_face_has() {
        let mut engine = FontEngine::new();
        engine
            .load_font_bytes(0, &wolf_render::test_font::synthetic_font("Test"))
            .unwrap();
        let mut hud = SlintHud::new();
        hud.set_engine_fonts(Some(Rc::new(RefCell::new(engine))));
        let mut japanese = snapshot(HudTab::Pictures);
        japanese.rows = vec![row("\u{3042}\u{3042}a")];
        hud.show_panel((1280, 720), 1.0, &japanese, 0, 0, tools());
        let cell = first_cell(&hud);
        assert!(cell.has_art);
        // Two kana of an em and an `a` of half of one, at the panel's text size.
        let px = CELL_TEXT_SIZE * hud.scale;
        let size = cell.art.size();
        assert_eq!(size.width, (2.5 * px).ceil() as u32, "{size:?} at {px} px");
        assert!(size.height as f32 >= px);
    }

    #[test]
    fn an_image_of_text_is_clear_around_its_glyphs_so_the_tint_does_not_fill_the_cell() {
        let mut engine = FontEngine::new();
        engine
            .load_font_bytes(0, &wolf_render::test_font::synthetic_font("Test"))
            .unwrap();
        let mut hud = SlintHud::new();
        hud.set_engine_fonts(Some(Rc::new(RefCell::new(engine))));
        let mut japanese = snapshot(HudTab::Pictures);
        japanese.rows = vec![row("\u{3042} \u{3042}")];
        hud.show_panel((1280, 720), 1.0, &japanese, 0, 0, tools());
        let cell = hud
            .rows_model
            .row_data(0)
            .unwrap()
            .cells
            .row_data(0)
            .unwrap();
        let pixels = cell.art.to_rgba8().expect("a pixel image");
        let clear = pixels.as_slice().iter().filter(|p| p.a == 0).count();
        assert!(clear > 0, "an opaque ground makes a solid block");
        assert!(
            clear < pixels.as_slice().len(),
            "and the glyphs must leave ink"
        );
    }

    #[test]
    fn a_new_face_or_scale_makes_the_rows_again() {
        let mut hud = SlintHud::new();
        let mut japanese = snapshot(HudTab::Pictures);
        japanese.rows = vec![row("\u{65e5}\u{672c}")];
        hud.show_panel((1280, 720), 1.0, &japanese, 0, 0, tools());
        let first = hud
            .rows_model
            .row_data(0)
            .unwrap()
            .cells
            .row_data(0)
            .unwrap();
        // A taller window is a larger scale: the image is rasterized bigger.
        hud.show_panel((2560, 1440), 1.0, &japanese, 0, 0, tools());
        let second = hud
            .rows_model
            .row_data(0)
            .unwrap()
            .cells
            .row_data(0)
            .unwrap();
        assert!(
            second.art.size().height > first.art.size().height,
            "{:?} then {:?}",
            first.art.size(),
            second.art.size()
        );
    }

    #[test]
    fn the_image_of_a_text_is_made_once_while_the_fonts_and_scale_stay() {
        const NAME: &str = "\u{65e5}\u{672c}";
        let mut hud = SlintHud::new();
        assert!(hud.rows_are_stale(), "nothing is shown yet");
        let mut shown = snapshot(HudTab::Pictures);
        shown.pinned = Vec::new();
        shown.rows = vec![row(NAME), row(NAME), row("plain")];
        let window = (1280, 720);
        hud.show_panel(window, 1.0, &shown, 0, 0, tools());
        assert!(!hud.rows_are_stale());
        assert_eq!(hud.art_cache.rasterized, 1, "two rows, one text");
        assert_eq!(hud.art_cache.images.len(), 1, "ASCII needs no image");
        // A list of another length makes every row again, from the images held.
        shown.rows.push(row("more"));
        hud.show_panel(window, 1.0, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 1);
        // So does a visit to the pill, which has the same scale.
        assert!(hud.show_pill(window, 1.0, HudMode::Minimal, HudCorner::TopLeft, &stats()));
        hud.show_panel(window, 1.0, &shown, 1, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 1);

        // A larger scale needs a larger image.
        hud.show_panel((2560, 1440), 1.0, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 2);
        hud.show_panel((2560, 1440), 0.85, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 3, "the player's interface size");
        // Another face of the device, and other fonts of a game.
        hud.set_font(None);
        assert!(hud.art_cache.images.is_empty());
        assert!(hud.rows_are_stale(), "the rows are gone with the images");
        hud.show_panel((2560, 1440), 0.85, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 4);
        let mut engine = FontEngine::new();
        engine
            .load_font_bytes(0, &wolf_render::test_font::synthetic_font("Test"))
            .unwrap();
        let fonts = Rc::new(RefCell::new(engine));
        hud.set_engine_fonts(Some(Rc::clone(&fonts)));
        assert!(hud.art_cache.images.is_empty());
        hud.show_panel((2560, 1440), 0.85, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 5);
        // The same fonts handed over again, as on each frame, keep them.
        hud.set_engine_fonts(Some(fonts));
        assert!(!hud.rows_are_stale());
        assert_eq!(hud.art_cache.images.len(), 1);
    }

    #[test]
    fn the_images_of_text_are_never_more_than_the_cache_holds() {
        let mut cache = ArtCache::default();
        for n in 0..ART_CACHE_CAPACITY * 2 + 3 {
            cache.image(&n.to_string(), Image::default);
            assert!(cache.images.len() <= ART_CACHE_CAPACITY, "{n}");
        }
        assert_eq!(cache.images.len(), 3, "a full cache starts over");
        let made = cache.rasterized;
        cache.image(&(ART_CACHE_CAPACITY * 2).to_string(), Image::default);
        assert_eq!(cache.rasterized, made, "what it holds is not made again");
    }

    #[test]
    fn only_the_rows_past_the_scroll_are_given_and_a_same_sized_list_keeps_its_items() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        let mut shown = snapshot(HudTab::Engine);
        hud.show_panel(window, 1.0, &shown, 0, 0, tools());
        assert_eq!(hud.rows_model.row_count(), 40);
        hud.show_panel(window, 1.0, &shown, 25, 0, tools());
        assert_eq!(hud.rows_model.row_count(), 15, "40 rows past 25 are 15");
        assert_eq!(
            hud.rows_model
                .row_data(0)
                .unwrap()
                .cells
                .row_data(0)
                .unwrap()
                .text,
            "row 25"
        );
        hud.refresh();
        // The same list again changes nothing; a changed row is written in place.
        hud.show_panel(window, 1.0, &shown, 25, 0, tools());
        assert!(!hud.refresh(), "the same content is not drawn again");
        shown.rows[30] = row("changed");
        hud.show_panel(window, 1.0, &shown, 25, 0, tools());
        assert_eq!(hud.rows_model.row_count(), 15);
        assert_eq!(
            hud.rows_model
                .row_data(5)
                .unwrap()
                .cells
                .row_data(0)
                .unwrap()
                .text,
            "changed"
        );
        assert!(hud.refresh());
        // A scroll past the end keeps the last row.
        hud.show_panel(window, 1.0, &shown, 900, 0, tools());
        assert_eq!(hud.rows_model.row_count(), 1);
    }

    #[test]
    fn rows_wider_than_the_card_can_be_panned_and_narrow_ones_cannot() {
        let window = (1280, 720);
        let mut hud = SlintHud::new();
        hud.show_panel(window, 1.0, &snapshot(HudTab::Engine), 0, 0, tools());
        hud.refresh();
        assert_eq!(hud.max_pan(), 0, "short rows fit the card");

        let wide = HudRow {
            indent: 0,
            cells: vec![HudCell {
                text: "x".repeat(300),
                tone: HudTone::Value,
                width: 0,
            }],
            panel: HudPanel::None,
        };
        let shown = HudSnapshot {
            tab: HudTab::Pictures,
            rows: vec![wide],
            ..HudSnapshot::default()
        };
        hud.show_panel(window, 1.0, &shown, 0, 0, tools());
        hud.refresh();
        let room = hud.max_pan();
        assert!(room > 100, "{room} characters past the card");
        assert!(room < 300, "the card shows some of them");

        // A pan moves the rows and a pan past the end stops at it.
        let before = opaque(&hud);
        hud.show_panel(window, 1.0, &shown, 0, 40, tools());
        hud.refresh();
        assert!(hud.has_fresh_frame(), "the pan draws again");
        hud.show_panel(window, 1.0, &shown, 0, 5000, tools());
        hud.refresh();
        assert!(opaque(&hud) > 0 && before > 0);
    }

    #[test]
    fn the_variable_tab_has_a_pager_and_the_other_tabs_do_not() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        hud.show_panel(window, 1.0, &snapshot(HudTab::Variables), 0, 0, tools());
        assert!(hud.ui.get_show_pager());
        assert_eq!(hud.ui.get_page_text().as_str(), "Page 1/500");
        assert_eq!(hud.ui.get_tab(), 2);
        hud.show_panel(window, 1.0, &snapshot(HudTab::Audio), 0, 0, tools());
        assert!(!hud.ui.get_show_pager());
        assert_eq!(hud.ui.get_tab(), 3);
    }

    #[test]
    fn the_tools_show_the_settings_and_a_phone_gets_a_narrow_card() {
        let mut hud = SlintHud::new();
        let on = HudTools {
            no_clip: true,
            collisions: true,
            event_ids: false,
            speed: 4,
            enabled: true,
        };
        hud.show_panel((1280, 720), 1.0, &snapshot(HudTab::Engine), 0, 0, on);
        assert!(hud.ui.get_no_clip() && hud.ui.get_show_collision());
        assert!(!hud.ui.get_show_event_ids());
        assert_eq!(hud.ui.get_speed(), 4);
        assert!(!hud.narrow(), "a desktop window has room");
        hud.show_panel((1080, 2400), 1.0, &snapshot(HudTab::Engine), 0, 0, on);
        assert!(hud.narrow(), "a phone held upright has none");
        assert!(SlintHud::is_narrow(1080, 2400, 1.0));
        assert!(!SlintHud::is_narrow(1920, 1080, 1.0));
    }

    /// The figures of one round: they change in length and in tint, and columns come and go.
    fn changing(round: usize) -> HudStats {
        let fps = [60.0, 59.9, 57.55, 57.65, 41.0, 9.5, 120.4, 30.0, 60.0, 60.0];
        HudStats {
            fps: fps[round % fps.len()],
            frame_time_ms: [16.6, 8.3, 104.25, 33.4][round % 4],
            tick_time_us: [120, 9_900, 15_430, 1][round % 4],
            draw_time_us: [340, 340, 12_050, 7][(round / 2) % 4],
            heap_bytes: (round % 5 != 3).then_some([48, 1_900, 7][round % 3] << 20),
            audio_latency_ms: (round % 7 > 1).then_some([12.3, 123.4, 9.0][round % 3]),
            low_1_pct_fps: (round % 6 > 2).then_some([48.0, 112.9, 1.0][round % 3]),
            target_fps: if round % 9 == 8 { 30.0 } else { 60.0 },
        }
    }

    /// The pill's buffer as a whole redraw of a HUD that has drawn nothing before makes it: every
    /// pixel cleared, then the window drawn in one piece.
    fn drawn_whole(
        window: (u32, u32),
        ui_scale: f32,
        mode: HudMode,
        stats: &HudStats,
    ) -> Vec<PremultipliedRgbaColor> {
        let mut hud = SlintHud::new();
        assert!(hud.show_pill(window, ui_scale, mode, HudCorner::TopLeft, stats));
        update_timers_and_animations();
        let stride = hud.size.0 as usize;
        let mut pixels = vec![PremultipliedRgbaColor::default(); hud.buffer.len()];
        assert!(hud.window.draw_if_needed(|renderer| {
            renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            renderer.render(&mut pixels, stride);
        }));
        pixels
    }

    fn differences(a: &[PremultipliedRgbaColor], b: &[PremultipliedRgbaColor]) -> usize {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .filter(|(a, b)| (a.red, a.green, a.blue, a.alpha) != (b.red, b.green, b.blue, b.alpha))
            .count()
    }

    #[test]
    fn redrawing_the_changed_figures_gives_the_pixels_of_a_whole_redraw() {
        let modes = [HudMode::Minimal, HudMode::Standard, HudMode::Detailed];
        for window in [(1280, 720), (1080, 2400), (2344, 2156)] {
            for ui_scale in [0.85, 1.0, 1.2] {
                // One HUD for every mode, with a panel in between: what an earlier frame left in
                // the buffer must not show.
                let mut hud = SlintHud::new();
                let mut partial = 0;
                for (turn, mode) in modes.into_iter().chain(modes).enumerate() {
                    for round in turn * 3..turn * 3 + 8 {
                        let stats = changing(round);
                        assert!(hud.show_pill(window, ui_scale, mode, HudCorner::TopLeft, &stats));
                        hud.damage.clear();
                        hud.refresh();
                        let redrawn: u32 = hud.damage.iter().map(|r| r.width * r.height).sum();
                        partial += u32::from(redrawn < hud.size.0 * hud.size.1);
                        let whole = drawn_whole(window, ui_scale, mode, &stats);
                        assert_eq!(
                            differences(&hud.buffer, &whole),
                            0,
                            "{window:?} x{ui_scale} {mode:?} round {round}"
                        );
                    }
                    if turn == 2 {
                        hud.show_panel(window, ui_scale, &snapshot(HudTab::Engine), 0, 0, tools());
                        hud.refresh();
                    }
                }
                assert!(
                    partial > 0,
                    "{window:?} x{ui_scale}: nothing was redrawn in part"
                );
            }
        }
    }
}
