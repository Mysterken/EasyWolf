//! The window of the two panels over a running game, drawn by Slint into an overlay layer.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{
    ComponentHandle, Image, LogicalPosition, Model as _, ModelRc, PhysicalSize, Rgb8Pixel,
    SharedPixelBuffer, VecModel,
};
use wolf_host::overlay_layer::OverlayLayer;
use wolf_host::pack_config::SettingsPolicy;
use wolf_render::Color;
use wolf_render::overlay::HudBounds;

use crate::accent;
use crate::slint_overlay::{PointerPhase, scale_for};
use crate::slint_platform;
use crate::slint_ui::{HistoryRow, MomentRow, Pal, PlayPanel};

/// The width of a docked panel, and the share of a small window it takes at most.
const DOCKED_WIDTH: f32 = 440.0;
const DOCKED_SHARE: f32 = 0.55;
/// The share of a tall window the sheet takes.
const SHEET_SHARE: f32 = 0.72;

/// What the player did on a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelEvent {
    Close,
    Save,
    Open(usize),
    Remove(usize),
    Answer(bool),
}

/// One saved moment as its row shows it.
#[derive(Debug, Clone, Default)]
pub(crate) struct MomentLine {
    pub(crate) when: String,
    pub(crate) played: String,
    pub(crate) problem: String,
    pub(crate) automatic: bool,
    /// The picture's width, height and RGB bytes.
    pub(crate) picture: Option<(u32, u32, Vec<u8>)>,
}

/// What the panel shows.
#[derive(Debug, Default)]
pub(crate) struct PanelContent {
    /// The message history instead of "Save anywhere".
    pub(crate) messages: bool,
    pub(crate) blocker: String,
    pub(crate) notice: String,
    pub(crate) question: String,
    pub(crate) yes: String,
    pub(crate) focused: Option<usize>,
    /// Played with fingers.
    pub(crate) touch: bool,
}

/// One entry of the history as its row shows it.
#[derive(Debug, Default)]
pub(crate) struct HistoryLine {
    pub(crate) speaker: String,
    pub(crate) text: String,
    /// Something that happened to the game, not something said.
    pub(crate) note: bool,
    /// The option the player picked.
    pub(crate) choice: bool,
}

pub(crate) struct SlintPanel {
    window: Rc<MinimalSoftwareWindow>,
    ui: PlayPanel,
    events: Rc<RefCell<Vec<PanelEvent>>>,
    moments: Rc<VecModel<MomentRow>>,
    history: Rc<VecModel<HistoryRow>>,
    buffer: Vec<PremultipliedRgbaColor>,
    size: (u32, u32),
    scale: f32,
    fresh: bool,
    /// The newest message is to be scrolled to once the list is laid out.
    to_newest: bool,
}

impl std::fmt::Debug for SlintPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlintPanel")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

fn row_of(index: i32) -> usize {
    usize::try_from(index).unwrap_or(0)
}

impl SlintPanel {
    pub(crate) fn new() -> Self {
        slint_platform::install();
        let ui = PlayPanel::new().expect("the play panel is instantiated");
        slint_platform::use_system_fonts_where_needed(&ui.global::<wolf_ui::Typeface<'_>>());
        let window = slint_platform::take_new_window();
        let events = Rc::new(RefCell::new(Vec::new()));
        let moments = Rc::new(VecModel::default());
        ui.set_moments(ModelRc::from(Rc::clone(&moments)));
        let history = Rc::new(VecModel::default());
        ui.set_history(ModelRc::from(Rc::clone(&history)));
        let on = |event: PanelEvent| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(event)
        };
        ui.on_dismiss(on(PanelEvent::Close));
        ui.on_save(on(PanelEvent::Save));
        {
            let events = Rc::clone(&events);
            ui.on_open_moment(move |at| events.borrow_mut().push(PanelEvent::Open(row_of(at))));
        }
        {
            let events = Rc::clone(&events);
            ui.on_remove_moment(move |at| events.borrow_mut().push(PanelEvent::Remove(row_of(at))));
        }
        {
            let events = Rc::clone(&events);
            ui.on_answer(move |yes| events.borrow_mut().push(PanelEvent::Answer(yes)));
        }
        Self {
            window,
            ui,
            events,
            moments,
            history,
            buffer: Vec::new(),
            size: (0, 0),
            scale: 1.0,
            fresh: false,
            to_newest: false,
        }
    }

    pub(crate) fn set_content(&mut self, content: &PanelContent) {
        let ui = &self.ui;
        ui.set_panel(i32::from(content.messages));
        ui.set_touch(content.touch);
        ui.set_blocker(content.blocker.as_str().into());
        ui.set_notice(content.notice.as_str().into());
        ui.set_question(content.question.as_str().into());
        ui.set_yes(content.yes.as_str().into());
        ui.set_focused(
            content
                .focused
                .and_then(|at| i32::try_from(at).ok())
                .unwrap_or(-1),
        );
    }

    /// The theme, and the game's accent where it is legible on the panel.
    pub(crate) fn set_theme(&self, light: bool, policy: &SettingsPolicy) {
        self.ui.set_light(light);
        let pal = self.ui.global::<Pal>();
        let surface = if light {
            accent::MODAL_LIGHT
        } else {
            accent::MODAL_DARK
        };
        let legible = accent::of(policy).filter(|&color| accent::readable_on(color, surface));
        if let Some(color) = legible {
            let slint_color =
                |c: wolf_host::pack_config::RgbColor| slint::Color::from_rgb_u8(c.r, c.g, c.b);
            pal.set_accent(slint_color(color));
            pal.set_on_accent(slint_color(color.contrast_foreground()));
        }
        pal.set_has_accent(legible.is_some());
    }

    pub(crate) fn set_moments(&self, lines: &[MomentLine]) {
        let rows: Vec<MomentRow> = lines
            .iter()
            .map(|line| MomentRow {
                when: line.when.as_str().into(),
                played: line.played.as_str().into(),
                problem: line.problem.as_str().into(),
                automatic: line.automatic,
                picture: line
                    .picture
                    .as_ref()
                    .map(|(width, height, rgb)| {
                        Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                            rgb, *width, *height,
                        ))
                    })
                    .unwrap_or_default(),
            })
            .collect();
        self.moments.set_vec(rows);
    }

    /// Puts `entries` in the history, newest shown.
    pub(crate) fn set_history(&mut self, entries: impl Iterator<Item = HistoryLine>) {
        let rows: Vec<HistoryRow> = entries
            .map(|line| HistoryRow {
                speaker: line.speaker.into(),
                text: line.text.into(),
                note: line.note,
                choice: line.choice,
            })
            .collect();
        if rows.len() != self.history.row_count() {
            self.to_newest = true;
        }
        self.history.set_vec(rows);
    }

    /// Scrolls the list by `rows` of about one line each, up for a positive number.
    pub(crate) fn scroll_rows(&self, rows: f32) {
        self.ui.invoke_scroll(rows * 48.0);
    }

    pub(crate) fn scroll_to_newest(&mut self) {
        self.to_newest = true;
    }

    fn resize(&mut self, width: u32, height: u32, ui_scale: f32) {
        let scale = scale_for(width, height, ui_scale);
        if (width, height) == self.size
            && (scale - self.scale).abs() < f32::EPSILON
            && !self.buffer.is_empty()
        {
            return;
        }
        self.size = (width, height);
        self.scale = scale;
        let count = (width as usize).saturating_mul(height as usize);
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window.set_size(PhysicalSize::new(width, height));
        let _ = self.ui.show();
        #[allow(clippy::cast_precision_loss)]
        let (across, down) = (width as f32 / scale, height as f32 / scale);
        let sheet = height > width;
        self.ui.set_sheet(sheet);
        self.ui.set_extent(if sheet {
            down * SHEET_SHARE
        } else {
            DOCKED_WIDTH.min(across * DOCKED_SHARE)
        });
        self.fresh = true;
    }

    /// A press, move or release of the pointer at `(x, y)` in window pixels.
    pub(crate) fn pointer(&self, x: i32, y: i32, phase: PointerPhase) {
        if self.buffer.is_empty() {
            return;
        }
        update_timers_and_animations();
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        let button = PointerEventButton::Left;
        let event = match phase {
            PointerPhase::Press => {
                self.window
                    .dispatch_event(WindowEvent::PointerMoved { position });
                WindowEvent::PointerPressed { position, button }
            }
            PointerPhase::Move => WindowEvent::PointerMoved { position },
            PointerPhase::Release => WindowEvent::PointerReleased { position, button },
            PointerPhase::Cancel => WindowEvent::PointerExited,
        };
        self.window.dispatch_event(event);
        if phase == PointerPhase::Release {
            self.window.dispatch_event(WindowEvent::PointerExited);
        }
    }

    pub(crate) fn wheel(&self, x: i32, y: i32, delta_x: f32, delta_y: f32) {
        if self.buffer.is_empty() {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: delta_x / self.scale,
            delta_y: delta_y / self.scale,
        });
    }

    pub(crate) fn take_events(&self) -> Vec<PanelEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// Draws the panel into `layer`, which nothing else draws into while the panel is open.
    pub(crate) fn compose(
        &mut self,
        layer: &mut OverlayLayer,
        width: u32,
        height: u32,
        ui_scale: f32,
    ) {
        self.resize(width, height, ui_scale);
        crate::slint_platform::follow_language(&self.ui.global::<wolf_ui::Tr<'_>>());
        update_timers_and_animations();
        if self.to_newest {
            self.to_newest = false;
            self.ui.invoke_show_newest();
        }
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        self.fresh |= self.window.draw_if_needed(|renderer| {
            buffer.fill(PremultipliedRgbaColor::default());
            renderer.render(buffer, stride);
        });
        if self.fresh || layer.size() != (width, height) {
            self.fresh = false;
            let full = HudBounds {
                x: 0,
                y: 0,
                width,
                height,
            };
            let buffer = &self.buffer;
            layer.update_slice(width, height, &[full], |pixels| {
                for (target, pixel) in pixels.iter_mut().zip(buffer) {
                    *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
                }
            });
        }
    }
}
