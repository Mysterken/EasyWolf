//! The chrome of the live touch layout editor, drawn by Slint (`ui/editor/`): a toolbar, an
//! inspector bar for the selected control, a picker sheet, the snap grid and the selection's
//! outline, over a window that is otherwise transparent. Like [`crate::slint_hud::SlintHud`] it
//! renders to a premultiplied buffer that goes onto an overlay layer, but it owns its layer: while
//! the editor runs, this layer is the only one drawn over the paused game.
//!
//! The editor's state is the front end's (it holds the layout being edited and the game's
//! controls file); this module is only its face. The front end describes what to show as an
//! [`EditorChrome`], asks [`SlintTouchEditor::chrome_at`] which fingers are the chrome's, and takes
//! the presses back as [`EditorEvent`]s.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer,
    SharedString, VecModel,
};
use wolf_host::overlay_layer::OverlayLayer;
use wolf_render::Color;
use wolf_render::overlay::HudBounds;

use crate::slint_overlay::scale_for;
use crate::slint_platform;
use crate::slint_ui::{Env, TouchEditor};

/// The widest the picker sheet is, in logical pixels.
const SHEET_MAX_WIDTH: f32 = 560.0;
/// The tallest the picker sheet is, in logical pixels.
const SHEET_MAX_HEIGHT: f32 = 340.0;
/// The room kept between the sheet and the window's edge, in logical pixels.
const SHEET_MARGIN: f32 = 12.0;
/// The room a sheet keeps above its first row of chips (its title) and below its last (its
/// buttons), in logical pixels.
const SHEET_TOP: f32 = 34.0;
const SHEET_BOTTOM: f32 = 48.0;
/// The height of the "Type or press key..." box and of the row of category tabs, with the space
/// below each, in logical pixels.
const INPUT_PITCH: f32 = 32.0;
const TAB_PITCH: f32 = 32.0;
/// A chip's height with the space below it, and the space between two of a row, in logical pixels.
const CHIP_PITCH: f32 = 40.0;
const CHIP_GAP: f32 = 6.0;
/// The width of a chip of the pickers of keys, and of the one that lists presets.
const CHIP_WIDTH: f32 = 76.0;
const WIDE_CHIP_WIDTH: f32 = 150.0;

/// What a picker sheet is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupKind {
    /// The "+ Add" picker: what the new control presses.
    Add,
    /// The presets: the built-in ones, the player's own, and "Save as Preset".
    Presets,
    /// The inspector's "Bind" picker: what the selected button presses.
    Bind,
}

impl PopupKind {
    const fn code(self) -> i32 {
        match self {
            Self::Add => 1,
            Self::Presets => 2,
            Self::Bind => 3,
        }
    }

    const fn chip_width(self) -> f32 {
        match self {
            Self::Presets => WIDE_CHIP_WIDTH,
            Self::Add | Self::Bind => CHIP_WIDTH,
        }
    }
}

/// The arrow of a Shift button in a preset's picture, drawn rather than written.
pub const PRESET_ARROW: &str = "\u{2191}";

fn card_data(card: &PresetCard) -> wolf_ui::PresetCardData {
    let dots: Vec<wolf_ui::PresetDot> = card
        .dots
        .iter()
        .map(|dot| {
            let arrow = dot.text == PRESET_ARROW;
            wolf_ui::PresetDot {
                x: dot.x,
                y: dot.y,
                r: dot.radius,
                text: if arrow { "" } else { dot.text.as_str() }.into(),
                pad: dot.pad,
                arrow,
                filled: dot.filled,
                tap: dot.tap,
            }
        })
        .collect();
    wolf_ui::PresetCardData {
        name: card.name.as_str().into(),
        note: card.note.as_str().into(),
        chosen: card.chosen,
        enabled: card.enabled,
        dots: ModelRc::new(VecModel::from(dots)),
    }
}

/// The selected control's outline: a rectangle in window pixels, its corners rounded by `radius`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorSelection {
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
    /// The radius of the corners.
    pub radius: f32,
}

/// What the inspector shows of the selected control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorInspector {
    /// The control is the D-pad, which has a size and an opacity and nothing else.
    pub dpad: bool,
    /// What the button presses, in words.
    pub bind: String,
    /// The button toggles (else it holds).
    pub toggle: bool,
    /// The button's label.
    pub label: String,
    /// The label takes the keyboard: it shows a caret.
    pub label_editing: bool,
    /// The button is a pill (else a circle).
    pub pill: bool,
    /// The size, as `1.0x`.
    pub size: String,
    /// The opacity: `Auto` or `60%`.
    pub opacity: String,
}

/// One control of a preset's picture, its middle and radius as fractions of the picture's width
/// and height (the radius of the width).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PresetDot {
    /// Its middle, as a fraction of the width.
    pub x: f32,
    /// Its middle, as a fraction of the height.
    pub y: f32,
    /// Its radius, as a fraction of the width.
    pub radius: f32,
    /// The button's letter or arrow; empty for the pad.
    pub text: String,
    /// The directional pad.
    pub pad: bool,
    /// Drawn filled: the Dash that stays on.
    pub filled: bool,
    /// The mark of a tap on the game.
    pub tap: bool,
}

/// One of the preset cards.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PresetCard {
    /// The preset's name.
    pub name: String,
    /// What it is, or why it cannot be chosen.
    pub note: String,
    /// The preset in force, marked.
    pub chosen: bool,
    /// Whether the game and its pack allow it.
    pub enabled: bool,
    /// The controls it puts on the screen.
    pub dots: Vec<PresetDot>,
}

/// The paused game, small, and where the app would draw it in a sideways window, as fractions
/// `[x, y, width, height]` of that window.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorPicture {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its pixels, row by row.
    pub rgba: std::sync::Arc<Vec<u8>>,
    /// Where it sits in the window.
    pub at: [f32; 4],
}

/// A picker sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorPopup {
    /// The preset cards, on the presets picker.
    pub cards: Vec<PresetCard>,
    /// The game behind them.
    pub picture: Option<EditorPicture>,
    /// What it is for.
    pub kind: PopupKind,
    /// Its title.
    pub title: String,
    /// Its chips, in order.
    pub items: Vec<String>,
    /// The category tabs of a picker of keys (`Game`, `Core`, `A–Z`...); none for the others and
    /// while a query narrows the chips across every category.
    pub tabs: Vec<String>,
    /// The tab whose chips are listed.
    pub tab: usize,
    /// The "Type or press key..." box of a picker of keys and the text typed in it; `None` for a
    /// picker that has no such box.
    pub query: Option<String>,
    /// The box takes the on-screen keyboard: a button to hide it is beside the box.
    pub typing: bool,
}

/// Everything the chrome shows, apart from the window's size.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EditorChrome {
    /// "Snap" is on.
    pub snap: bool,
    /// A line under the toolbar: the layout being edited, or what just happened.
    pub status: String,
    /// The snap grid's step in window pixels; `None` without a grid.
    pub grid_px: Option<f32>,
    /// The selected control's outline.
    pub selection: Option<EditorSelection>,
    /// The inspector of the selected control.
    pub inspector: Option<EditorInspector>,
    /// The inspector sits under the toolbar (the control is low on the screen) instead of along
    /// the bottom.
    pub inspector_top: bool,
    /// The picker sheet that is up.
    pub popup: Option<EditorPopup>,
}

/// What a press on the chrome asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorEvent {
    /// "+ Add".
    Add,
    /// "Presets".
    Presets,
    /// "Snap".
    Snap,
    /// "Reset".
    Reset,
    /// "Cancel".
    Cancel,
    /// "Save".
    Save,
    /// The inspector's "Bind".
    Bind,
    /// The inspector's Hold / Toggle.
    Mode,
    /// The inspector's label.
    Label,
    /// The inspector's shape.
    Shape,
    /// The size stepper moved by this many steps.
    Size(i32),
    /// The opacity stepper moved by this many steps.
    Opacity(i32),
    /// "Delete".
    Delete,
    /// Chip `n` of the picker sheet.
    Pick(usize),
    /// Category tab `n` of a picker of keys.
    Tab(usize),
    /// A tap on the "Type or press key..." box of a picker of keys.
    Query,
    /// The picker sheet was dismissed.
    Dismiss,
}

/// See the [module](self).
pub struct SlintTouchEditor {
    window: Rc<MinimalSoftwareWindow>,
    ui: TouchEditor,
    events: Rc<RefCell<Vec<EditorEvent>>>,
    /// The last frame, premultiplied; `size.0 * size.1` pixels.
    buffer: Vec<PremultipliedRgbaColor>,
    size: (u32, u32),
    scale: f32,
    /// A frame is out there that the layer has not taken yet.
    fresh: bool,
    /// What the component holds, so that only a change touches it.
    shown: Option<EditorChrome>,
    items: Rc<VecModel<SharedString>>,
    tabs: Rc<VecModel<SharedString>>,
    layer: OverlayLayer,
}

impl std::fmt::Debug for SlintTouchEditor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlintTouchEditor")
            .field("size", &self.size)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

impl Default for SlintTouchEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl SlintTouchEditor {
    /// A chrome not yet sized: [`Self::resize`] gives it a window. The first Slint window of a
    /// thread installs Slint's platform for it.
    pub fn new() -> Self {
        slint_platform::install();
        let ui = TouchEditor::new().expect("the touch editor is instantiated");
        slint_platform::use_system_fonts_where_needed(&ui.global::<wolf_ui::Typeface<'_>>());
        let window = slint_platform::take_new_window();
        let events = Rc::new(RefCell::new(Vec::new()));
        let items = Rc::new(VecModel::default());
        ui.set_popup_items(ModelRc::from(Rc::clone(&items)));
        let tabs = Rc::new(VecModel::default());
        ui.set_popup_tabs(ModelRc::from(Rc::clone(&tabs)));
        let on = |event: EditorEvent| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(event)
        };
        ui.on_add_clicked(on(EditorEvent::Add));
        ui.on_presets_clicked(on(EditorEvent::Presets));
        ui.on_snap_clicked(on(EditorEvent::Snap));
        ui.on_reset_clicked(on(EditorEvent::Reset));
        ui.on_cancel_clicked(on(EditorEvent::Cancel));
        ui.on_save_clicked(on(EditorEvent::Save));
        ui.on_bind_clicked(on(EditorEvent::Bind));
        ui.on_mode_clicked(on(EditorEvent::Mode));
        ui.on_label_clicked(on(EditorEvent::Label));
        ui.on_shape_clicked(on(EditorEvent::Shape));
        ui.on_delete_clicked(on(EditorEvent::Delete));
        ui.on_popup_dismissed(on(EditorEvent::Dismiss));
        ui.on_popup_query_clicked(on(EditorEvent::Query));
        {
            let events = Rc::clone(&events);
            ui.on_size_step(move |delta| events.borrow_mut().push(EditorEvent::Size(delta)));
        }
        {
            let events = Rc::clone(&events);
            ui.on_opacity_step(move |delta| events.borrow_mut().push(EditorEvent::Opacity(delta)));
        }
        {
            let events = Rc::clone(&events);
            ui.on_popup_tab_picked(move |at| {
                if let Ok(at) = usize::try_from(at) {
                    events.borrow_mut().push(EditorEvent::Tab(at));
                }
            });
        }
        {
            let events = Rc::clone(&events);
            ui.on_popup_picked(move |at| {
                if let Ok(at) = usize::try_from(at) {
                    events.borrow_mut().push(EditorEvent::Pick(at));
                }
            });
        }
        Self {
            window,
            ui,
            events,
            buffer: Vec::new(),
            size: (0, 0),
            scale: 1.0,
            fresh: false,
            shown: None,
            items,
            tabs,
            layer: OverlayLayer::new(),
        }
    }

    /// The window's scale: physical pixels per logical pixel of the chrome, as of the last
    /// [`Self::resize`].
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Keeps the toolbar under a camera cutout or system bar reaching `top` window pixels down.
    pub fn set_safe_top(&mut self, top: u32) {
        #[allow(clippy::cast_precision_loss)]
        let top = top as f32 / self.scale.max(f32::EPSILON);
        if (self.ui.get_safe_top() - top).abs() > f32::EPSILON {
            self.ui.set_safe_top(top);
            self.fresh = true;
        }
    }

    /// Sizes the chrome for a `width` x `height` window with the player's `ui_scale`; a new size
    /// draws it again in full.
    pub fn resize(&mut self, width: u32, height: u32, ui_scale: f32) {
        let scale = scale_for(width, height, ui_scale);
        if (width, height) == self.size
            && (scale - self.scale).abs() < f32::EPSILON
            && !self.buffer.is_empty()
        {
            return;
        }
        self.size = (width, height);
        self.scale = scale;
        self.ui.global::<Env>().set_px_scale(scale);
        let count = (width as usize).saturating_mul(height as usize);
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window.set_size(PhysicalSize::new(width, height));
        let _ = self.ui.show();
        // The chrome is laid out for the old size.
        self.shown = None;
        self.fresh = true;
    }

    /// The window's size in logical pixels.
    #[allow(clippy::cast_precision_loss)]
    fn logical(&self) -> (f32, f32) {
        (
            self.size.0 as f32 / self.scale,
            self.size.1 as f32 / self.scale,
        )
    }

    /// Shows `chrome`. Nothing is touched when it is what the chrome already shows.
    pub fn set_chrome(&mut self, chrome: &EditorChrome) {
        if self.shown.as_ref() == Some(chrome) || self.buffer.is_empty() {
            return;
        }
        let was_popup = self.shown.as_ref().and_then(|c| c.popup.as_ref());
        self.put_bars(chrome);
        self.put_popup(chrome, was_popup);
        self.shown = Some(chrome.clone());
        self.fresh = true;
    }

    /// The toolbar, the grid, the outline and the inspector.
    fn put_bars(&self, chrome: &EditorChrome) {
        let ui = &self.ui;
        let scale = self.scale;
        let logical = |px: f32| px / scale;
        ui.set_snap(chrome.snap);
        ui.set_status(SharedString::from(chrome.status.as_str()));
        let (width, height) = self.logical();
        let step = chrome.grid_px.map_or(0.0, logical);
        ui.set_grid_step(step);
        let lines = |extent: f32| {
            if step > 0.0 {
                // The count is small and positive.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let count = (extent / step).ceil() as i32;
                count.max(0)
            } else {
                0
            }
        };
        ui.set_grid_cols(lines(width));
        ui.set_grid_rows(lines(height));
        match chrome.selection {
            Some(rect) => {
                ui.set_sel_x(logical(rect.x));
                ui.set_sel_y(logical(rect.y));
                ui.set_sel_w(logical(rect.width));
                ui.set_sel_h(logical(rect.height));
                ui.set_sel_radius(logical(rect.radius));
                ui.set_has_selection(true);
            }
            None => ui.set_has_selection(false),
        }
        ui.set_inspector_top(chrome.inspector_top);
        match &chrome.inspector {
            Some(inspector) => {
                ui.set_dpad(inspector.dpad);
                ui.set_bind_text(inspector.bind.as_str().into());
                ui.set_toggle(inspector.toggle);
                ui.set_label_text(inspector.label.as_str().into());
                ui.set_label_editing(inspector.label_editing);
                ui.set_pill(inspector.pill);
                ui.set_size_text(inspector.size.as_str().into());
                ui.set_opacity_text(inspector.opacity.as_str().into());
                ui.set_has_inspector(true);
            }
            None => ui.set_has_inspector(false),
        }
    }

    /// The preset cards and the game behind them.
    fn put_presets(&self, popup: &EditorPopup) {
        let ui = &self.ui;
        let (width, height) = self.size;
        #[allow(clippy::cast_precision_loss)]
        ui.set_preset_phone_ratio(width.min(height) as f32 / width.max(height).max(1) as f32);
        let cards: Vec<wolf_ui::PresetCardData> = popup.cards.iter().map(card_data).collect();
        ui.set_preset_cards(ModelRc::new(VecModel::from(cards)));
        ui.set_preset_has_picture(popup.picture.is_some());
        if let Some(picture) = &popup.picture {
            let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &picture.rgba,
                picture.width,
                picture.height,
            );
            ui.set_preset_picture(Image::from_rgba8(pixels));
            let [x, y, w, h] = picture.at;
            ui.set_preset_picture_x(x);
            ui.set_preset_picture_y(y);
            ui.set_preset_picture_w(w);
            ui.set_preset_picture_h(h);
        }
    }

    /// The picker sheet: its chips, and how many fit a page of the window.
    fn put_popup(&self, chrome: &EditorChrome, was: Option<&EditorPopup>) {
        let ui = &self.ui;
        let Some(popup) = &chrome.popup else {
            ui.set_popup(0);
            self.items.set_vec(Vec::new());
            self.tabs.set_vec(Vec::new());
            return;
        };
        let (width, height) = self.logical();
        if popup.kind == PopupKind::Presets {
            self.put_presets(popup);
        }
        let sheet_width = (width - 2.0 * SHEET_MARGIN).clamp(120.0, SHEET_MAX_WIDTH);
        let sheet_height = (height - 2.0 * SHEET_MARGIN).clamp(120.0, SHEET_MAX_HEIGHT);
        let chip = popup.kind.chip_width();
        let columns = grid_cells(sheet_width - 2.0 * SHEET_MARGIN + CHIP_GAP, chip + CHIP_GAP);
        // The box and the tabs of a picker of keys sit between the title and the chips.
        let tabs_y = SHEET_TOP
            + if popup.query.is_some() {
                INPUT_PITCH
            } else {
                0.0
            };
        let chips_y = tabs_y
            + if popup.tabs.is_empty() {
                0.0
            } else {
                TAB_PITCH
            };
        let rows = grid_cells(sheet_height - chips_y - SHEET_BOTTOM + CHIP_GAP, CHIP_PITCH);
        let per_page = columns.saturating_mul(rows).max(1);
        let pages = popup.items.len().div_ceil(per_page).max(1);
        ui.set_sheet_width(sheet_width);
        ui.set_sheet_height(sheet_height);
        ui.set_chip_width(chip);
        ui.set_popup_cols(i32::try_from(columns).unwrap_or(1));
        ui.set_popup_per_page(i32::try_from(per_page).unwrap_or(1));
        ui.set_popup_pages(i32::try_from(pages).unwrap_or(1));
        ui.set_popup_title(popup.title.as_str().into());
        ui.set_popup_searchable(popup.query.is_some());
        ui.set_popup_typing(popup.typing);
        ui.set_popup_query(popup.query.as_deref().unwrap_or_default().into());
        ui.set_popup_tabs_y(tabs_y);
        ui.set_popup_chips_y(chips_y);
        ui.set_popup_tab(i32::try_from(popup.tab).unwrap_or(0));
        self.tabs.set_vec(
            popup
                .tabs
                .iter()
                .map(|tab| SharedString::from(tab.as_str()))
                .collect::<Vec<_>>(),
        );
        self.items.set_vec(
            popup
                .items
                .iter()
                .map(|item| SharedString::from(item.as_str()))
                .collect::<Vec<_>>(),
        );
        // A new picker, tab or query starts on its first page.
        let same = was.is_some_and(|was| {
            (was.kind, was.tab, &was.query) == (popup.kind, popup.tab, &popup.query)
        });
        if !same {
            ui.set_popup_page(0);
        }
        ui.set_popup(popup.kind.code());
    }

    /// Whether a finger landing at window pixel `(x, y)` is on the chrome (the toolbar, the
    /// inspector, or the picker sheet, which takes the whole window): the editor's own fingers
    /// are the rest.
    pub fn chrome_at(&self, _x: f64, y: f64) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        let scale = f64::from(self.scale);
        let y = y / scale;
        let ui = &self.ui;
        if ui.get_popup() != 0 {
            return true;
        }
        let toolbar = f64::from(ui.get_toolbar_height());
        if y < toolbar {
            return true;
        }
        ui.get_has_inspector() && {
            let top = f64::from(ui.get_inspector_y());
            y >= top && y < top + f64::from(ui.get_inspector_height())
        }
    }

    /// A press and release at window pixel `(x, y)`; what it did is in [`Self::take_events`].
    pub fn tap(&mut self, x: i32, y: i32) {
        if self.buffer.is_empty() {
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
    pub fn take_events(&mut self) -> Vec<EditorEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// Draws the chrome if anything changed and returns whether it did.
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        crate::slint_platform::follow_language(&self.ui.global::<wolf_ui::Tr<'_>>());
        update_timers_and_animations();
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        let drew = self.window.draw_if_needed(|renderer| {
            // A new buffer is drawn over what it holds, and the chrome is translucent.
            buffer.fill(PremultipliedRgbaColor::default());
            renderer.render(buffer, stride);
        });
        self.fresh |= drew;
        drew
    }

    /// Redraws the layer for the window, when the chrome changed or the layer is not its own, and
    /// returns it. The window is `width` x `height`; the player's `ui_scale` sizes the chrome.
    pub fn compose(&mut self, width: u32, height: u32, ui_scale: f32) -> &OverlayLayer {
        self.resize(width, height, ui_scale);
        self.refresh();
        if self.fresh || self.layer.size() != (width, height) {
            self.fresh = false;
            let full = HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            };
            let buffer = &self.buffer;
            self.layer.update_slice(width, height, &[full], |pixels| {
                for (target, pixel) in pixels.iter_mut().zip(buffer) {
                    *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
                }
            });
        }
        &self.layer
    }

    /// The layer [`Self::compose`] last drew.
    pub fn layer(&self) -> &OverlayLayer {
        &self.layer
    }

    /// Where the chrome's pieces are, in logical pixels (for a test).
    #[cfg(test)]
    pub(crate) fn bars(&self) -> (f32, f32, f32) {
        (
            self.ui.get_toolbar_height(),
            self.ui.get_inspector_y(),
            self.ui.get_inspector_height(),
        )
    }
}

/// How many cells of `pitch` fit in `room`; at least one.
fn grid_cells(room: f32, pitch: f32) -> usize {
    if room < pitch {
        return 1;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cells = (room / pitch).floor() as usize;
    cells.max(1)
}

#[cfg(test)]
mod tests;
