//! The in-game settings modal: a tabbed card drawn over the game into an
//! [`OverlayCanvas`] that edits a [`PlayerSettings`].
//!
//! The overlay owns no settings of its own, only which tab and row are showing. Keyboard and
//! gamepad input arrives as [`SettingsNav`]; mouse and touch input arrives as window pixels and is
//! hit-tested against the same `Layout` the drawing uses, so what is drawn is what is clickable.
//! A closed overlay draws and allocates nothing.

use wolf_host::pack_config::{PackPreset, SettingsPolicy, TargetPlatform};
use wolf_render::Color;
use wolf_render::overlay::{HudBounds, OverlayCanvas, VectorIcon, text_width, ui_scale};

pub use wolf_host::SettingsNav;
use wolf_host::settings::{
    DpadStyle, FilterMode, HudCorner, HudMode, PadLayout, PlayerSettings, ScaleMode,
    SoundFontChoice, TapDashMode, is_plain_file_name,
};

mod setting;
pub(crate) use self::setting::*;
mod layout;
use self::layout::*;
mod draw;
mod input;
pub(crate) use self::input::locked_keys;
pub(crate) mod pages;
use self::pages::Pages;

/// Width of one glyph of the overlay font, in glyph pixels.
const GLYPH: u32 = 8;

const BACKDROP: Color = Color::rgba(0, 0, 0, 160);
/// The card: a slate that deepens from top to bottom, with a faint glass border, lifted off the
/// backdrop by a soft shadow.
const CARD_TOP: Color = Color::rgba(30, 41, 59, 245);
const CARD_BOTTOM: Color = Color::rgba(15, 23, 42, 252);
const CARD_BORDER: Color = Color::rgba(148, 163, 184, 55);
const CARD_SHADOW: Color = Color::rgba(0, 0, 0, 180);
/// The active tab pill: sky blue, a little deeper at the bottom.
const ACCENT_TOP: Color = Color::rgb(56, 189, 248);
const ACCENT_BOTTOM: Color = Color::rgb(14, 165, 233);
const ACCENT: Color = Color::rgb(0x38, 0xBD, 0xF8);
const ON_ACCENT: Color = Color::rgb(0x0F, 0x17, 0x2A);
const TEXT: Color = Color::rgb(0xF8, 0xFA, 0xFC);
const TEXT_DIM: Color = Color::rgb(0x94, 0xA3, 0xB8);

const TOGGLE_ON_TRACK: Color = Color::rgb(0x10, 0xB9, 0x81);
const TOGGLE_OFF_TRACK: Color = Color::rgba(255, 255, 255, 32);
const TOGGLE_KNOB: Color = Color::rgb(0xFF, 0xFF, 0xFF);

const SLIDER_TRACK: Color = Color::rgba(255, 255, 255, 28);
const SLIDER_FILL: Color = Color::rgb(0x38, 0xBD, 0xF8);
const SLIDER_THUMB: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const SLIDER_THUMB_BORDER: Color = Color::rgba(15, 23, 42, 110);

const ROW_HIGHLIGHT: Color = Color::rgba(255, 255, 255, 14);
const PILL: Color = Color::rgba(255, 255, 255, 16);
const CHOICE_BG: Color = Color::rgba(255, 255, 255, 12);
/// A frosted button surface, brighter at the top, and its hairline border.
const BUTTON_TOP: Color = Color::rgba(255, 255, 255, 28);
const BUTTON_BOTTOM: Color = Color::rgba(255, 255, 255, 12);
const BUTTON_BORDER: Color = Color::rgba(255, 255, 255, 45);
const GEAR_BACKGROUND_TOP: Color = Color::rgba(30, 41, 59, 215);
const GEAR_BACKGROUND_BOTTOM: Color = Color::rgba(15, 23, 42, 215);

/// How many tabs the modal has.
const TAB_COUNT: usize = SettingsTab::ORDER.len();

const RESET_LABEL: &str = "Reset Tab";
/// The reset button of a flat page, which has no tab to name.
const FLAT_RESET_LABEL: &str = "Reset";
const RETURN_TO_LAUNCHER_LABEL: &str = "Return to Launcher";
const CLOSE_LABEL: &str = "Close";
const DIAGNOSTIC_PANEL_LABEL: &str = "Diagnostic Panel";
const OPEN_LABEL: &str = "Open";

/// Rows every tab reserves room for, so the card keeps its size from tab to tab.
const MAX_ROWS: u32 = 6;
/// The first row of the page of at most [`MAX_ROWS`] rows that shows row `selected` of a tab of
/// `len` rows: the first rows while the selection is among them, else the page ends on the
/// selection. The `Display` tab outgrows one page once the developer rows are unlocked.
fn first_visible_row(selected: usize, len: usize) -> usize {
    let page = MAX_ROWS as usize;
    selected.min(len.saturating_sub(1)).saturating_sub(page - 1)
}

/// The longest choice text the control column holds, in glyphs.
const CHOICE_CHARS: usize = 13;

// Layout metrics in units of the modal's scale pixels (see `modal_scale`).
const PAD: u32 = 8;
const HEADER_H: u32 = 16;
const TABS_H: u32 = 16;
/// A row holding its label and control on one line.
const ROW_H: u32 = 20;
/// A row holding the label above the control, for cards too narrow for one line.
const STACKED_ROW_H: u32 = 38;
/// One line of a stacked row.
const LINE_H: u32 = 18;
const FOOTER_H: u32 = 18;
/// Space between stacked lines (tab lines, footer buttons).
const LINE_GAP: u32 = 2;
const HEADER_GAP: u32 = 4;
const SECTION_GAP: u32 = 6;
/// The narrowest card that holds a label and its control on one line, and the footer's three
/// icon buttons side by side.
const WIDE_MIN: u32 = 352;
/// The room a footer button gives its icon beside the label: the icon and the gap after it.
const FOOTER_ICON_SLOT: u32 = 12;
/// The side of a footer button's icon.
const FOOTER_ICON: u32 = 9;
/// The narrowest card the stacked rows are laid out in.
const STACKED_MIN: u32 = 200;
/// The value text beside a stacked slider's track.
const STACK_VALUE_W: u32 = 64;
/// The card height with one tab line and a one-line footer: what [`modal_scale`] fits.
const CARD_H: u32 = card_units(1, ROW_H, 1);
/// The modal is sized from a 240 pixel baseline (the HUD uses 480), so a high-density phone
/// screen gets large touch targets.
const MODAL_BASELINE: u32 = 240;
const CTRL_W: u32 = 140;
const TRACK_W: u32 = 80;
const ARROW_W: u32 = 16;
/// The toggle switch's track: its width, height and the radius of its sliding knob.
const TOGGLE_W: u32 = 34;
const TOGGLE_H: u32 = 16;
const TOGGLE_KNOB_R: u32 = 6;
/// The radius of a slider's round grab handle.
const SLIDER_THUMB_R: u32 = 6;
const GEAR_W: u32 = 40;
const GEAR_H: u32 = 24;
const GEAR_MARGIN: u32 = 12;

/// The height of the card in units for `tab_lines` lines of tab pills, rows of `row_h` and
/// `footer_lines` lines of footer buttons.
const fn card_units(tab_lines: u32, row_h: u32, footer_lines: u32) -> u32 {
    PAD + HEADER_H
        + HEADER_GAP
        + stacked_lines(tab_lines, TABS_H)
        + SECTION_GAP
        + MAX_ROWS * row_h
        + SECTION_GAP
        + stacked_lines(footer_lines, FOOTER_H)
        + PAD
}

/// The height of `lines` lines of `line_h` with the gap between them.
const fn stacked_lines(lines: u32, line_h: u32) -> u32 {
    lines * line_h + lines.saturating_sub(1) * LINE_GAP
}

/// The pixel size of one layout unit of the modal: the short side over 240, so a 1060 x 2376
/// phone gets 4, but never so large that the card is taller than the window.
fn modal_scale(canvas_width: u32, canvas_height: u32) -> u32 {
    let short_side = canvas_width.min(canvas_height);
    let by_short = short_side / MODAL_BASELINE;
    let max_by_height = canvas_height / CARD_H;
    by_short.clamp(1, max_by_height.max(1))
}

/// A page of the settings modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    /// The keyboard and gamepad bindings.
    #[default]
    Controls,
    /// The touch controls.
    Touch,
    /// The display options.
    Display,
    /// The volume and audio options.
    Audio,
    /// The system options.
    System,
}

impl SettingsTab {
    /// Every tab in header order. The developer rows are the foot of `System`, once unlocked.
    pub(crate) const ORDER: [Self; 5] = [
        Self::Controls,
        Self::Touch,
        Self::Display,
        Self::Audio,
        Self::System,
    ];

    /// The tab's place in the header, from 0.
    pub(crate) fn index(self) -> usize {
        Self::ORDER
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default()
    }

    /// The tab at place `index` of the header; the first tab for a place past the last.
    pub(crate) fn from_index(index: usize) -> Self {
        Self::ORDER.get(index).copied().unwrap_or_default()
    }

    /// The tab's header text.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Controls => "Controls",
            Self::Touch => "Touch",
            Self::Display => "Display",
            Self::Audio => "Audio",
            Self::System => "System",
        }
    }

    /// The tab after this one, wrapping around.
    pub fn next(&self) -> Self {
        self.step(true)
    }

    /// The tab before this one, wrapping around.
    pub fn prev(&self) -> Self {
        self.step(false)
    }

    fn step(&self, forward: bool) -> Self {
        let len = Self::ORDER.len();
        let index = Self::ORDER.iter().position(|tab| tab == self).unwrap_or(0);
        let index = if forward {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        };
        Self::ORDER.get(index).copied().unwrap_or_default()
    }

    /// How many setting rows the tab lists. `System` lists the developer rows after the
    /// Developer Mode switch once it is on.
    pub fn row_count(&self, developer_unlocked: bool) -> usize {
        self.rows(developer_unlocked).len()
    }

    fn rows(self, developer_unlocked: bool) -> &'static [Setting] {
        match self {
            // Every list below is in the order the Slint page draws its rows top to bottom, which
            // is also the number its `focused-row` gives them (`focus_order_tests` holds the
            // pages to it).
            // Touch controls first, then the controller, then the keyboard.
            Self::Controls => &[
                Setting::PadLayout,
                Setting::DpadStyle,
                Setting::LeftHanded,
                Setting::PadOpacity,
                Setting::PadScale,
                Setting::Haptics,
                Setting::GamepadConfirm,
                Setting::KeyConfirm,
                Setting::KeyCancel,
                Setting::KeySub,
            ],
            Self::Touch => &[
                Setting::TapAssist,
                Setting::TapToWalk,
                Setting::TapDash,
                Setting::TapToInteract,
                Setting::ProbeTaps,
                Setting::MarginTaps,
                Setting::LongPress,
                Setting::SwipeStep,
                Setting::TwoFingerCancel,
                Setting::QuickBar,
            ],
            Self::Display => &[
                Setting::ExtendMap,
                Setting::ScaleMode,
                Setting::TextureFilter,
                Setting::UiSize,
                Setting::DiagnosticHud,
                Setting::HudCorner,
            ],
            Self::Audio => &[
                Setting::MasterVolume,
                Setting::BgmVolume,
                Setting::SeVolume,
                Setting::UiSounds,
                Setting::SoundFont,
            ],
            Self::System if developer_unlocked => &[
                Setting::DeveloperOptions,
                Setting::DiagnosticPanel,
                Setting::NoClip,
                Setting::FastForward,
                Setting::ShowCollision,
                Setting::ShowEventIds,
            ],
            Self::System => &[Setting::DeveloperOptions],
        }
    }
}

/// Whether the modal shows, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsOverlayState {
    /// The modal is hidden.
    #[default]
    Closed,
    /// The modal shows a page.
    Open {
        /// The page shown.
        tab: SettingsTab,
        /// The highlighted row of the page, from 0.
        selected_row: usize,
    },
}

/// The in-game settings modal.
#[derive(Debug, Clone)]
pub struct SettingsOverlay {
    /// What the modal may show and edit.
    policy: SettingsPolicy,
    /// The shape `policy` gives the modal.
    pages: Pages,
    state: SettingsOverlayState,
    /// The slider row the last press landed on: a drag that began there keeps editing it wherever
    /// the pointer goes.
    drag_row: Option<usize>,
    /// The Developer tab's "Diagnostic Panel" row was activated and nobody has taken the request
    /// yet ([`Self::take_open_diagnostic`]).
    open_diagnostic: bool,
    /// "Return to Launcher" was pressed and nobody has taken the request yet
    /// ([`Self::take_return_to_launcher`]).
    return_to_launcher: bool,
    /// The tab the modal showed last: the one [`Self::toggle`] opens it on again.
    last_tab: SettingsTab,
}

impl Default for SettingsOverlay {
    fn default() -> Self {
        Self::with_policy(SettingsPolicy::unpackaged(TargetPlatform::Desktop))
    }
}

impl SettingsOverlay {
    /// Creates a closed modal of an unpackaged game, which shows everything.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a closed modal that shows and edits what `policy` allows.
    pub fn with_policy(policy: SettingsPolicy) -> Self {
        Self {
            pages: Pages::of(&policy),
            policy,
            state: SettingsOverlayState::Closed,
            drag_row: None,
            open_diagnostic: false,
            return_to_launcher: false,
            last_tab: SettingsTab::default(),
        }
    }

    /// Takes `policy` as what the modal may show and edit. An open modal closes when the policy
    /// has no Settings, and otherwise starts at the top of a page the policy has.
    pub fn set_policy(&mut self, policy: SettingsPolicy) {
        self.pages = Pages::of(&policy);
        self.policy = policy;
        self.drag_row = None;
        if let Some(tab) = self.active_tab() {
            if self.policy.settings_menu_enabled() {
                self.switch_tab(self.pages.resolve_tab(tab));
            } else {
                self.close();
            }
        }
    }

    /// What the modal may show and edit.
    pub fn policy(&self) -> &SettingsPolicy {
        &self.policy
    }

    /// The tabs that hold something under the policy, in header order.
    pub fn visible_tabs(&self) -> &[SettingsTab] {
        self.pages.tabs()
    }

    /// Whether the modal is one flat page with no tab bar: the policy leaves a single tab, or no
    /// more than six settings.
    pub fn is_single_page(&self) -> bool {
        self.pages.is_flat()
    }

    /// The rows of the page that shows `tab`.
    fn page_rows(&self, tab: SettingsTab, developer_unlocked: bool) -> Vec<Setting> {
        self.pages.rows(&self.policy, tab, developer_unlocked)
    }

    /// The window's layout of the open modal.
    fn layout(&self, canvas_width: u32, canvas_height: u32) -> Layout {
        let chrome = Chrome {
            tabs: self.pages.tab_bar(),
            launcher: self.policy.show_return_to_library(),
        };
        Layout::fitted(canvas_width, canvas_height, chrome)
    }

    /// The label of the reset button.
    fn reset_label(&self) -> &'static str {
        if self.pages.is_flat() {
            FLAT_RESET_LABEL
        } else {
            RESET_LABEL
        }
    }

    /// Returns whether the modal shows.
    pub fn is_open(&self) -> bool {
        self.state != SettingsOverlayState::Closed
    }

    /// Shows the modal on `tab` (or the first tab the policy has, when it has not that one),
    /// first row selected. Nothing happens when the policy has no Settings.
    pub fn open(&mut self, tab: SettingsTab) {
        if !self.policy.settings_menu_enabled() {
            return;
        }
        let tab = self.pages.resolve_tab(tab);
        self.drag_row = None;
        self.last_tab = tab;
        self.state = SettingsOverlayState::Open {
            tab,
            selected_row: 0,
        };
    }

    /// Opens the modal on the tab it showed last (the first, the first time) when closed, closes
    /// it when open.
    pub fn toggle(&mut self) {
        if self.is_open() {
            self.close();
        } else {
            self.open(self.last_tab);
        }
    }

    /// The tab [`Self::toggle`] opens the modal on.
    pub fn last_tab(&self) -> SettingsTab {
        self.last_tab
    }

    /// Hides the modal.
    pub fn close(&mut self) {
        self.drag_row = None;
        self.state = SettingsOverlayState::Closed;
    }

    /// True once per activation of the Developer tab's "Diagnostic Panel" row: the session then
    /// closes the modal and opens the panel.
    pub fn take_open_diagnostic(&mut self) -> bool {
        std::mem::take(&mut self.open_diagnostic)
    }

    /// True once per press of "Return to Launcher": the front end then ends the running game, and
    /// the modal has closed itself.
    pub fn take_return_to_launcher(&mut self) -> bool {
        std::mem::take(&mut self.return_to_launcher)
    }

    /// Shows `tab` while the modal is open, for a modal drawn elsewhere (the Slint one) that has
    /// switched pages itself. A closed modal stays closed.
    pub(crate) fn follow_tab(&mut self, tab: SettingsTab) {
        if let SettingsOverlayState::Open { tab: shown, .. } = &mut self.state
            && *shown != tab
            && !self.pages.is_flat()
        {
            self.switch_tab(tab);
        }
    }

    /// "Return to Launcher" was pressed on a modal drawn elsewhere: asks for the launcher and
    /// closes, like the built-in button.
    pub(crate) fn request_return_to_launcher(&mut self) {
        self.return_to_launcher = true;
        self.close();
    }

    /// The "Diagnostic Panel" button was pressed on a modal drawn elsewhere.
    pub(crate) fn request_diagnostic(&mut self) {
        self.open_diagnostic |= pages::shows(&self.policy, Setting::DiagnosticPanel);
    }

    /// Returns the page shown, `None` when the modal is closed.
    pub fn active_tab(&self) -> Option<SettingsTab> {
        match self.state {
            SettingsOverlayState::Closed => None,
            SettingsOverlayState::Open { tab, .. } => Some(tab),
        }
    }

    /// Returns the highlighted row, `None` when the modal is closed.
    pub fn selected_row(&self) -> Option<usize> {
        match self.state {
            SettingsOverlayState::Closed => None,
            SettingsOverlayState::Open { selected_row, .. } => Some(selected_row),
        }
    }

    /// Keeps the selected row inside the page, whose length follows the developer gate.
    fn clamp_row(&mut self, settings: &PlayerSettings) {
        if let SettingsOverlayState::Open { tab, selected_row } = self.state {
            let rows = self.page_rows(tab, settings.developer_options);
            self.select_row(selected_row.min(rows.len().saturating_sub(1)));
        }
    }

    fn switch_tab(&mut self, tab: SettingsTab) {
        self.last_tab = tab;
        self.state = SettingsOverlayState::Open {
            tab,
            selected_row: 0,
        };
    }

    fn select_row(&mut self, row: usize) {
        if let SettingsOverlayState::Open { selected_row, .. } = &mut self.state {
            *selected_row = row;
        }
    }
}

#[cfg(test)]
mod branding_tests;
#[cfg(test)]
mod focus_order_tests;
#[cfg(test)]
mod label_tests;
#[cfg(test)]
mod tests;
