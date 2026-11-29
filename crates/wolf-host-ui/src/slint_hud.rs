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

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, Model, ModelRc, PhysicalSize, Rgba8Pixel,
    SharedPixelBuffer, SharedString, VecModel,
};
use wolf_render::font_engine::GlyphPaint;
use wolf_render::overlay::{HudBounds, HudCorner, HudMode, HudStats};
use wolf_render::{Color, FontEngine, FrameBuffer, HudPanel, HudRow, HudSnapshot, HudTab, HudTone};

use crate::slint_launcher::{cell_scale_for, is_embedded_text, text_art};
use crate::slint_overlay::scale_for;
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
const PILL_DETAILED: (f32, f32) = (450.0, 52.0);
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
    /// The panel is the window (otherwise the pill is).
    panel: bool,
    /// The card has little room across.
    narrow: bool,
    /// What the component holds, so that only a change touches it.
    headline: String,
    detail: String,
    pinned: Vec<HudRow>,
    rows: Vec<HudRow>,
    pinned_model: Rc<VecModel<HudRowData>>,
    rows_model: Rc<VecModel<HudRowData>>,
    /// The face that draws the text Slint has no glyphs for when the game's fonts are not at hand.
    font: Option<Arc<wolf_render::FontFace>>,
    /// The game's fonts: they carry the Japanese fallback the game itself reads with, so the
    /// panel can show the file names and strings the game has.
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
            panel: false,
            narrow: false,
            headline: String::new(),
            detail: String::new(),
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
    /// `font`, a face of the device; `None` is the built-in 8 x 8 font. The rows are made again.
    pub fn set_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
        self.font = font;
        self.rows_changed();
    }

    /// Draws the text Slint has no glyphs for with the fonts of the game being played (`None`
    /// returns to [`Self::set_font`]'s). The rows are made again when the fonts are another set.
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
            HudMode::Off | HudMode::Minimal => (format!("{fps:.1} FPS"), String::new()),
            HudMode::Standard => (format!("{fps:.1} FPS | {frame:.1}ms"), String::new()),
            HudMode::Detailed => {
                let mut detail = format!(
                    "tick: {:>4}\u{b5}s | draw: {:>5}\u{b5}s",
                    stats.tick_time_us, stats.draw_time_us
                );
                if let Some(ms) = stats.audio_latency_ms {
                    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
                    detail.push_str(&format!(" | audio: {ms:>4.1}ms"));
                }
                if let Some(bytes) = stats.heap_bytes {
                    detail.push_str(&format!(" | RAM: {:>4}MB", bytes >> 20));
                }
                (format!("{fps:.1} FPS ({frame:.1}ms)"), detail)
            }
        };
        if self.headline != headline {
            self.ui.set_headline(SharedString::from(headline.as_str()));
            self.headline = headline;
            self.fresh = true;
        }
        if self.detail != detail {
            self.ui.set_detail(SharedString::from(detail.as_str()));
            self.detail = detail;
            self.fresh = true;
        }
        if (self.ui.get_fps() - fps).abs() > f32::EPSILON {
            self.ui.set_fps(fps);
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

    /// Draws the HUD if anything changed and returns whether it did.
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        update_timers_and_animations();
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        let drew = self.window.draw_if_needed(|renderer| {
            // A new buffer is drawn over what it holds, and the HUD is translucent.
            buffer.fill(PremultipliedRgbaColor::default());
            renderer.render(buffer, stride);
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
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let (x, y) = (
            usize::try_from(self.origin.0).unwrap_or(0),
            usize::try_from(self.origin.1).unwrap_or(0),
        );
        if width == 0 {
            return;
        }
        for (row, source) in self.buffer.chunks_exact(width).take(height).enumerate() {
            let start = (y + row) * layer_width as usize + x;
            let Some(target) = pixels.get_mut(start..start + width) else {
                break;
            };
            for (target, pixel) in target.iter_mut().zip(source) {
                *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
            }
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

/// What draws a cell Slint has no glyphs for: the game's fonts or a face of the device, the
/// window's scale, and the images made so far.
struct Art<'a> {
    font: Option<&'a wolf_render::FontFace>,
    engine: Option<&'a FontEngine>,
    scale: f32,
    cache: &'a mut ArtCache,
}

impl Art<'_> {
    /// `text` rasterized in white on one line, for the component to tint.
    fn image(&mut self, text: &str) -> Image {
        let (font, engine, scale) = (self.font, self.engine, self.scale);
        self.cache.image(text, || match engine {
            Some(engine) => engine_art(engine, text, scale),
            None => {
                let cells = cell_scale_for(CELL_TEXT_SIZE, scale, font.is_some());
                text_art(text, font, cells, Color::WHITE)
            }
        })
    }
}

/// The logical size of the panel's text, as `font-size` in the component.
const CELL_TEXT_SIZE: f32 = 12.0;

/// The widest a rasterized text is, in pixels.
const MAX_ART_WIDTH: u32 = 4096;

/// `text` drawn in white by the game's fonts (its primary face, the Japanese fallback behind it)
/// at the panel's text size, without the shadow or border the game's text may carry.
fn engine_art(engine: &FontEngine, text: &str, scale: f32) -> Image {
    // A small positive float, rounded.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let size = (CELL_TEXT_SIZE * scale).round().max(1.0) as i32;
    let width = u32::try_from(engine.text_width(0, text, size))
        .unwrap_or(1)
        .clamp(1, MAX_ART_WIDTH);
    // A row and a quarter: the cell's descender room.
    let height = u32::try_from(size + size / 4).unwrap_or(1);
    let mut frame = FrameBuffer::new(width, height);
    // A new buffer is opaque black; the component tints this image by its alpha, so an opaque
    // ground would turn the whole cell into a solid block.
    frame.clear(Color::TRANSPARENT);
    let paint = GlyphPaint::new(Color::WHITE);
    let mut pen = 0i32;
    for c in text.chars() {
        engine.draw_glyph_painted(&mut frame, (pen, size / 8), 0, c, size, &paint);
        pen = pen.saturating_add(engine.advance(0, c, size));
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    for (target, pixel) in buffer.make_mut_slice().iter_mut().zip(&frame.pixels) {
        *target = Rgba8Pixel {
            r: pixel.r,
            g: pixel.g,
            b: pixel.b,
            a: pixel.a,
        };
    }
    Image::from_rgba8(buffer)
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
            let image = (!is_embedded_text(&cell.text)).then(|| art.image(&cell.text));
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

    fn stats() -> HudStats {
        HudStats {
            fps: 60.0,
            frame_time_ms: 16.6,
            tick_time_us: 120,
            draw_time_us: 340,
            heap_bytes: Some(48 << 20),
            audio_latency_ms: None,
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
    fn the_pill_is_as_large_as_its_mode_and_sits_in_its_corner() {
        let mut hud = SlintHud::new();
        let window = (1280, 720);
        for (mode, width, height) in [
            (HudMode::Minimal, 96.0, 30.0),
            (HudMode::Standard, 178.0, 30.0),
            (HudMode::Detailed, 450.0, 52.0),
        ] {
            assert!(hud.show_pill(window, 1.0, mode, HudCorner::TopLeft, &stats()));
            let scale = scale_for(window.0, window.1, 1.0);
            let bounds = hud.bounds();
            assert_eq!(bounds.width, pixels(width * scale), "{mode:?}");
            assert_eq!(bounds.height, pixels(height * scale), "{mode:?}");
            assert_eq!(
                (bounds.x, bounds.y),
                (pixels(12.0 * scale) as i32, pixels(12.0 * scale) as i32)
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
        assert!(!hud.detail.contains("audio"), "{}", hud.detail);
        let with_audio = HudStats {
            audio_latency_ms: Some(12.34),
            ..stats()
        };
        show(&mut hud, &with_audio);
        assert_eq!(
            hud.detail,
            "tick:  120\u{b5}s | draw:   340\u{b5}s | audio: 12.3ms | RAM:   48MB"
        );
        // The shorter modes keep their one line.
        assert!(hud.show_pill(
            (1280, 720),
            1.0,
            HudMode::Standard,
            HudCorner::TopLeft,
            &with_audio
        ));
        assert_eq!(hud.detail, "");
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

    #[test]
    fn the_games_fonts_draw_the_japanese_of_a_row_as_wide_as_the_game_would() {
        let mut engine = FontEngine::new();
        engine
            .load_font_bytes(0, &wolf_render::test_font::synthetic_font("Test"))
            .unwrap();
        let wanted = engine.text_width(0, "\u{3042}\u{3042}a", 12);
        let mut hud = SlintHud::new();
        hud.set_engine_fonts(Some(Rc::new(RefCell::new(engine))));
        let mut japanese = snapshot(HudTab::Pictures);
        japanese.rows = vec![row("\u{3042}\u{3042}a")];
        hud.show_panel((1280, 720), 1.0, &japanese, 0, 0, tools());
        let cell = hud
            .rows_model
            .row_data(0)
            .unwrap()
            .cells
            .row_data(0)
            .unwrap();
        assert!(cell.has_art);
        let size = cell.art.size();
        assert!(
            size.width >= u32::try_from(wanted).unwrap(),
            "{size:?} vs {wanted}"
        );
        assert!(size.height >= 12);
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
        hud.show_panel((2560, 1440), 0.75, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 3, "the player's interface size");
        // Another face of the device, and other fonts of a game.
        hud.set_font(None);
        assert!(hud.art_cache.images.is_empty());
        assert!(hud.rows_are_stale(), "the rows are gone with the images");
        hud.show_panel((2560, 1440), 0.75, &shown, 0, 0, tools());
        assert_eq!(hud.art_cache.rasterized, 4);
        let mut engine = FontEngine::new();
        engine
            .load_font_bytes(0, &wolf_render::test_font::synthetic_font("Test"))
            .unwrap();
        let fonts = Rc::new(RefCell::new(engine));
        hud.set_engine_fonts(Some(Rc::clone(&fonts)));
        assert!(hud.art_cache.images.is_empty());
        hud.show_panel((2560, 1440), 0.75, &shown, 0, 0, tools());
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
}
