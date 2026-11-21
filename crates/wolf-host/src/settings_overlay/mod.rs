//! The in-game settings modal: a tabbed card drawn over the game into an
//! [`OverlayCanvas`] that edits a [`PlayerSettings`].
//!
//! The overlay owns no settings of its own, only which tab and row are showing. Keyboard and
//! gamepad input arrives as [`SettingsNav`]; mouse and touch input arrives as window pixels and is
//! hit-tested against the same `Layout` the drawing uses, so what is drawn is what is clickable.
//! A closed overlay draws and allocates nothing.

use wolf_render::Color;
use wolf_render::overlay::{HudBounds, OverlayCanvas, VectorIcon, text_width, ui_scale};

use crate::settings::{
    DpadStyle, FilterMode, HudCorner, HudMode, PadLayout, PlayerSettings, ScaleMode,
    SoundFontChoice, is_plain_file_name,
};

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
    const ORDER: [Self; 5] = [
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
            Self::Controls => &[
                Setting::PadLayout,
                Setting::PadOpacity,
                Setting::PadScale,
                Setting::LeftHanded,
                Setting::Haptics,
                Setting::DpadStyle,
                Setting::KeyConfirm,
                Setting::KeyCancel,
                Setting::KeySub,
            ],
            Self::Touch => &[
                Setting::TapAssist,
                Setting::TapToWalk,
                Setting::TapToInteract,
                Setting::LongPress,
                Setting::TwoFingerCancel,
            ],
            Self::Display => &[
                Setting::ScaleMode,
                Setting::TextureFilter,
                Setting::ExtendMap,
                Setting::DiagnosticHud,
                Setting::HudCorner,
                Setting::UiScale,
            ],
            Self::Audio => &[
                Setting::MasterVolume,
                Setting::BgmVolume,
                Setting::SeVolume,
                Setting::SoundFont,
            ],
            Self::System if developer_unlocked => &[
                Setting::DeveloperOptions,
                Setting::NoClip,
                Setting::FastForward,
                Setting::ShowCollision,
                Setting::ShowEventIds,
                Setting::DiagnosticPanel,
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

/// A menu input from the keyboard or a gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsNav {
    /// Moves to the row above.
    Up,
    /// Moves to the row below.
    Down,
    /// Lowers the value of the row, or moves left.
    Left,
    /// Raises the value of the row, or moves right.
    Right,
    /// Activates the row.
    Confirm,
    /// Closes the modal, or leaves the editing of a row.
    Back,
    /// Shows the next page.
    NextTab,
    /// Shows the previous page.
    PrevTab,
    /// Puts every setting of the page back to its default.
    ResetDefaults,
}

/// How a row is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Toggle,
    Choice,
    Slider,
    /// Runs an action when activated and has no value of its own.
    Button,
}

/// One editable row of the modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    DpadStyle,
    PadLayout,
    PadOpacity,
    PadScale,
    LeftHanded,
    Haptics,
    /// The keyboard key bound to Confirm (system variable 52).
    KeyConfirm,
    /// The keyboard key bound to Cancel (system variable 53).
    KeyCancel,
    /// The keyboard key bound to Sub (system variable 54).
    KeySub,
    TapAssist,
    TapToWalk,
    TapToInteract,
    LongPress,
    TwoFingerCancel,
    ScaleMode,
    TextureFilter,
    ExtendMap,
    DiagnosticHud,
    HudCorner,
    MasterVolume,
    BgmVolume,
    SeVolume,
    SoundFont,
    DeveloperOptions,
    NoClip,
    FastForward,
    ShowCollision,
    ShowEventIds,
    /// Whether the app checks for a newer release by itself. Only the Slint modal shows it as a
    /// row, in the About section.
    AutoCheckUpdates,
    /// The size of the interface. Only the Slint modal shows it as a row, on the Display tab.
    UiScale,
    /// Fast-forward without a key held. Only the Slint modal shows it, on the System tab of a
    /// game.
    FastForwardLatch,
    /// Closes the modal and opens the developer diagnostic panel.
    DiagnosticPanel,
}

/// The stepped range of a slider, in whole units (hundredths for the fractional settings).
#[derive(Debug, Clone, Copy)]
struct SliderSpec {
    min: u16,
    step: u16,
    steps: u16,
}

impl SliderSpec {
    /// The value at step `index`, clamped to the range.
    fn unit(self, index: u16) -> u16 {
        self.min
            .saturating_add(self.step.saturating_mul(index.min(self.steps)))
    }
}

/// A whole number of at most `u16::MAX` as the float it names exactly.
fn exact(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The element after (or before) `current` in `all`, wrapping around.
fn cycle<T: Copy + PartialEq>(current: T, all: &[T], forward: bool) -> T {
    let len = all.len();
    if len == 0 {
        return current;
    }
    let position = all.iter().position(|value| *value == current).unwrap_or(0);
    let next = if forward {
        (position + 1) % len
    } else {
        (position + len - 1) % len
    };
    all.get(next).copied().unwrap_or(current)
}

/// The soundfont files the player can pick: plain file names only.
fn usable(soundfonts: &[String]) -> impl Iterator<Item = &String> {
    soundfonts.iter().filter(|name| is_plain_file_name(name))
}

/// The soundfont after (or before) `current`: the built-in one, then each file, wrapping around. A
/// file that is no longer listed counts as sitting before the built-in one going forward and
/// after the last file going back.
fn cycle_soundfont(
    current: &SoundFontChoice,
    soundfonts: &[String],
    forward: bool,
) -> SoundFontChoice {
    let total = usable(soundfonts).count() + 1;
    let position = match current {
        SoundFontChoice::Builtin => Some(0),
        SoundFontChoice::File(name) => usable(soundfonts)
            .position(|file| file == name)
            .map(|index| index + 1),
    };
    let next = match (position, forward) {
        (Some(at), true) => (at + 1) % total,
        (Some(at), false) => (at + total - 1) % total,
        (None, true) => 0,
        (None, false) => total - 1,
    };
    match next.checked_sub(1) {
        None => SoundFontChoice::Builtin,
        Some(index) => usable(soundfonts)
            .nth(index)
            .map_or(SoundFontChoice::Builtin, |name| {
                SoundFontChoice::File(name.clone())
            }),
    }
}

/// The keys a Confirm / Cancel / Sub row cycles through, as `100 + DIK_*` codes: Z, X, C, A, S,
/// D, Q, W, E, R, F, V, Space, Enter, Left Shift, Left Ctrl and Esc.
const KEY_CHOICES: [u32; 17] = [
    144, 145, 146, 130, 131, 132, 116, 117, 118, 119, 133, 147, 157, 128, 142, 129, 101,
];

/// The name of the key bound as `code` (`100 + DIK_*`); `""` for a code naming no key.
fn key_name(code: u32) -> &'static str {
    u8::try_from(code.saturating_sub(100)).map_or("", wolf_core::dik_name)
}

/// The key after (or before) `current` in [`KEY_CHOICES`], wrapping around. A binding the list
/// does not hold (a game rebound it) goes to the first key forward and the last one back.
fn cycle_key_choice(current: u32, forward: bool) -> u32 {
    let last = KEY_CHOICES.len().saturating_sub(1);
    let next = match (KEY_CHOICES.iter().position(|key| *key == current), forward) {
        (Some(at), true) if at >= last => 0,
        (Some(at), true) => at.saturating_add(1),
        (Some(0), false) | (None, false) => last,
        (Some(at), false) => at.saturating_sub(1),
        (None, true) => 0,
    };
    KEY_CHOICES.get(next).copied().unwrap_or(current)
}

/// `text` cut to `CHOICE_CHARS` glyphs, with `..` where it was cut.
fn fit_choice(text: &str) -> String {
    if text.chars().count() <= CHOICE_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(CHOICE_CHARS - 2).collect();
    format!("{kept}..")
}

impl Setting {
    fn kind(self) -> Kind {
        match self {
            Self::LeftHanded
            | Self::Haptics
            | Self::TapAssist
            | Self::TapToWalk
            | Self::TapToInteract
            | Self::TwoFingerCancel
            | Self::ExtendMap
            | Self::DeveloperOptions
            | Self::NoClip
            | Self::ShowCollision
            | Self::ShowEventIds
            | Self::AutoCheckUpdates
            | Self::FastForwardLatch => Kind::Toggle,
            Self::DpadStyle
            | Self::PadLayout
            | Self::ScaleMode
            | Self::TextureFilter
            | Self::DiagnosticHud
            | Self::HudCorner
            | Self::KeyConfirm
            | Self::KeyCancel
            | Self::KeySub
            | Self::SoundFont => Kind::Choice,
            Self::PadOpacity
            | Self::PadScale
            | Self::LongPress
            | Self::MasterVolume
            | Self::BgmVolume
            | Self::SeVolume
            | Self::UiScale
            | Self::FastForward => Kind::Slider,
            Self::DiagnosticPanel => Kind::Button,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::DpadStyle => "Control Type",
            Self::PadLayout => "Virtual Pad Layout",
            Self::PadOpacity => "Pad Opacity",
            Self::PadScale => "Pad Size",
            Self::LeftHanded => "Left-Handed",
            Self::Haptics => "Haptics",
            Self::KeyConfirm => "Confirm Key",
            Self::KeyCancel => "Cancel Key",
            Self::KeySub => "Sub Key",
            Self::TapAssist => "Tap Assist",
            Self::TapToWalk => "Tap to Walk",
            Self::TapToInteract => "Tap to Interact",
            Self::LongPress => "Long Press Duration",
            Self::TwoFingerCancel => "Two-Finger Cancel",
            Self::ScaleMode => "Scale Mode",
            Self::TextureFilter => "Texture Filter",
            Self::ExtendMap => "Extend Map",
            Self::DiagnosticHud => "Diagnostic HUD",
            Self::HudCorner => "HUD Corner",
            Self::MasterVolume => "Master Volume",
            Self::BgmVolume => "BGM Volume",
            Self::SeVolume => "SE Volume",
            Self::SoundFont => "SoundFont",
            Self::DeveloperOptions => "Developer Mode",
            Self::NoClip => "No-Clip Mode",
            Self::FastForward => "Fast-Forward Speed",
            Self::ShowCollision => "Show Collision",
            Self::ShowEventIds => "Show Event IDs",
            Self::AutoCheckUpdates => "Check for Updates Automatically",
            Self::UiScale => "UI Scaling Factor",
            Self::FastForwardLatch => "Fast-Forward Active",
            Self::DiagnosticPanel => DIAGNOSTIC_PANEL_LABEL,
        }
    }

    /// The flag a toggle row edits.
    pub(crate) fn flag(self, settings: &mut PlayerSettings) -> Option<&mut bool> {
        Some(match self {
            Self::LeftHanded => &mut settings.left_handed,
            Self::Haptics => &mut settings.haptics,
            Self::TapAssist => &mut settings.tap_assist,
            Self::TapToWalk => &mut settings.tap_to_walk,
            Self::TapToInteract => &mut settings.tap_to_interact,
            Self::TwoFingerCancel => &mut settings.two_finger_cancel,
            Self::ExtendMap => &mut settings.extend_map,
            Self::DeveloperOptions => &mut settings.developer_options,
            Self::NoClip => &mut settings.no_clip,
            Self::ShowCollision => &mut settings.show_collision,
            Self::ShowEventIds => &mut settings.show_event_ids,
            Self::AutoCheckUpdates => &mut settings.auto_check_updates,
            Self::FastForwardLatch => &mut settings.fast_forward_latch,
            _ => return None,
        })
    }

    pub(crate) fn flag_value(self, settings: &PlayerSettings) -> bool {
        match self {
            Self::LeftHanded => settings.left_handed,
            Self::Haptics => settings.haptics,
            Self::TapAssist => settings.tap_assist,
            Self::TapToWalk => settings.tap_to_walk,
            Self::TapToInteract => settings.tap_to_interact,
            Self::TwoFingerCancel => settings.two_finger_cancel,
            Self::ExtendMap => settings.extend_map,
            Self::DeveloperOptions => settings.developer_options,
            Self::NoClip => settings.no_clip,
            Self::ShowCollision => settings.show_collision,
            Self::ShowEventIds => settings.show_event_ids,
            Self::AutoCheckUpdates => settings.auto_check_updates,
            Self::FastForwardLatch => settings.fast_forward_latch,
            _ => false,
        }
    }

    fn slider(self) -> Option<SliderSpec> {
        let (min, step, steps) = match self {
            Self::PadOpacity => (10, 5, 18),
            Self::PadScale => (60, 10, 9),
            Self::LongPress => (200, 50, 36),
            Self::MasterVolume | Self::BgmVolume | Self::SeVolume => (0, 5, 20),
            Self::FastForward => (2, 1, 8),
            Self::UiScale => (75, 5, 15),
            _ => return None,
        };
        Some(SliderSpec { min, step, steps })
    }

    /// The slider's current value in its spec's units.
    pub(crate) fn units(self, settings: &PlayerSettings) -> f32 {
        match self {
            Self::PadOpacity => settings.pad_opacity * 100.0,
            Self::PadScale => settings.pad_scale * 100.0,
            Self::LongPress => exact(settings.long_press_ms),
            Self::MasterVolume => exact(settings.master_volume),
            Self::BgmVolume => exact(settings.bgm_volume),
            Self::SeVolume => exact(settings.se_volume),
            Self::FastForward => exact(settings.fast_forward_speed),
            Self::UiScale => settings.ui_scale * 100.0,
            _ => 0.0,
        }
    }

    /// The step of the slider nearest to its current value; a value from an edited settings file
    /// that sits between steps snaps to the closer one.
    fn slider_index(self, settings: &PlayerSettings) -> u16 {
        let Some(spec) = self.slider() else { return 0 };
        let current = self.units(settings);
        let mut best = (0, f32::INFINITY);
        for index in 0..=spec.steps {
            let distance = (f32::from(spec.unit(index)) - current).abs();
            if distance < best.1 {
                best = (index, distance);
            }
        }
        best.0
    }

    /// Sets a slider to the step nearest to `units` (a slider that is not continuous, like the
    /// modal's, lands on the same values the built-in one does).
    pub(crate) fn set_units(self, settings: &mut PlayerSettings, units: f32) {
        let Some(spec) = self.slider() else { return };
        let steps = (units - f32::from(spec.min)) / f32::from(spec.step);
        let steps = steps.round().clamp(0.0, f32::from(spec.steps));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = steps as u16; // Rounded and clamped to 0..=steps just above.
        self.set_slider_index(settings, index);
    }

    fn set_slider_index(self, settings: &mut PlayerSettings, index: u16) {
        let Some(spec) = self.slider() else { return };
        let units = spec.unit(index);
        let whole = u32::from(units);
        let fraction = f32::from(units) / 100.0;
        match self {
            Self::PadOpacity => settings.pad_opacity = fraction,
            Self::PadScale => settings.pad_scale = fraction,
            Self::UiScale => settings.ui_scale = fraction,
            Self::LongPress => settings.long_press_ms = whole,
            Self::MasterVolume => settings.master_volume = whole,
            Self::BgmVolume => settings.bgm_volume = whole,
            Self::SeVolume => settings.se_volume = whole,
            Self::FastForward => settings.fast_forward_speed = whole,
            _ => {}
        }
    }

    /// Left / Right: flips a toggle, moves a slider one step, cycles a choice.
    fn adjust(self, settings: &mut PlayerSettings, soundfonts: &[String], forward: bool) {
        if let Some(flag) = self.flag(settings) {
            *flag = !*flag;
        } else if let Some(spec) = self.slider() {
            let index = self.slider_index(settings);
            let moved = if forward {
                index.saturating_add(1).min(spec.steps)
            } else {
                index.saturating_sub(1)
            };
            self.set_slider_index(settings, moved);
        } else {
            self.cycle_choice(settings, soundfonts, forward);
        }
    }

    /// Confirm: flips a toggle, advances a choice, leaves a slider alone.
    fn activate(self, settings: &mut PlayerSettings, soundfonts: &[String]) {
        match self.kind() {
            Kind::Toggle | Kind::Choice => self.adjust(settings, soundfonts, true),
            Kind::Slider | Kind::Button => {}
        }
    }

    fn cycle_choice(self, settings: &mut PlayerSettings, soundfonts: &[String], forward: bool) {
        match self {
            Self::DpadStyle => {
                settings.dpad_style = cycle(
                    settings.dpad_style,
                    &[
                        DpadStyle::Cross4Way,
                        DpadStyle::Octagon8Way,
                        DpadStyle::Joystick,
                        DpadStyle::DynamicJoystick,
                    ],
                    forward,
                );
            }
            Self::PadLayout => {
                settings.pad_layout = cycle(
                    settings.pad_layout,
                    &[PadLayout::Classic, PadLayout::Off],
                    forward,
                );
            }
            Self::ScaleMode => {
                settings.scale_mode = cycle(
                    settings.scale_mode,
                    &[
                        ScaleMode::AspectFit,
                        ScaleMode::IntegerScale,
                        ScaleMode::Stretch,
                    ],
                    forward,
                );
            }
            Self::TextureFilter => {
                settings.filter_mode = cycle(
                    settings.filter_mode,
                    &[
                        FilterMode::Nearest,
                        FilterMode::SharpBilinear,
                        FilterMode::Linear,
                        FilterMode::CrtScanlines,
                        FilterMode::LcdGrid,
                    ],
                    forward,
                );
            }
            Self::DiagnosticHud => {
                settings.hud_mode = cycle(
                    settings.hud_mode,
                    &[
                        HudMode::Off,
                        HudMode::Minimal,
                        HudMode::Standard,
                        HudMode::Detailed,
                    ],
                    forward,
                );
            }
            Self::HudCorner => {
                settings.hud_corner = cycle(
                    settings.hud_corner,
                    &[
                        HudCorner::TopLeft,
                        HudCorner::TopRight,
                        HudCorner::BottomLeft,
                        HudCorner::BottomRight,
                    ],
                    forward,
                );
            }
            Self::SoundFont => {
                settings.soundfont = cycle_soundfont(&settings.soundfont, soundfonts, forward);
            }
            Self::KeyConfirm | Self::KeyCancel | Self::KeySub => {
                self.cycle_key(settings, forward);
            }
            _ => {}
        }
    }

    /// Binds the next (or previous) of [`KEY_CHOICES`] to this key row. A key one of the other two
    /// rows holds is swapped: that row takes this row's previous key, so the three stay distinct.
    fn cycle_key(self, settings: &mut PlayerSettings, forward: bool) {
        let [confirm, cancel, sub] = [settings.key_confirm, settings.key_cancel, settings.key_sub];
        let mut slots = [confirm, cancel, sub];
        let own = match self {
            Self::KeyConfirm => 0,
            Self::KeyCancel => 1,
            _ => 2,
        };
        let Some(previous) = slots.get(own).copied() else {
            return;
        };
        let next = cycle_key_choice(previous, forward);
        for (index, slot) in slots.iter_mut().enumerate() {
            if index == own {
                *slot = next;
            } else if *slot == next {
                *slot = previous;
            }
        }
        [settings.key_confirm, settings.key_cancel, settings.key_sub] = slots;
    }

    /// Puts this setting back to its value in `defaults`.
    fn reset(self, settings: &mut PlayerSettings, defaults: &PlayerSettings) {
        match self {
            Self::DpadStyle => settings.dpad_style = defaults.dpad_style,
            Self::PadLayout => settings.pad_layout = defaults.pad_layout,
            Self::PadOpacity => settings.pad_opacity = defaults.pad_opacity,
            Self::PadScale => settings.pad_scale = defaults.pad_scale,
            Self::LeftHanded => settings.left_handed = defaults.left_handed,
            Self::Haptics => settings.haptics = defaults.haptics,
            Self::KeyConfirm => settings.key_confirm = defaults.key_confirm,
            Self::KeyCancel => settings.key_cancel = defaults.key_cancel,
            Self::KeySub => settings.key_sub = defaults.key_sub,
            Self::TapAssist => settings.tap_assist = defaults.tap_assist,
            Self::TapToWalk => settings.tap_to_walk = defaults.tap_to_walk,
            Self::TapToInteract => settings.tap_to_interact = defaults.tap_to_interact,
            Self::LongPress => settings.long_press_ms = defaults.long_press_ms,
            Self::TwoFingerCancel => settings.two_finger_cancel = defaults.two_finger_cancel,
            Self::ScaleMode => settings.scale_mode = defaults.scale_mode,
            Self::TextureFilter => settings.filter_mode = defaults.filter_mode,
            Self::ExtendMap => settings.extend_map = defaults.extend_map,
            Self::DiagnosticHud => settings.hud_mode = defaults.hud_mode,
            Self::HudCorner => settings.hud_corner = defaults.hud_corner,
            Self::MasterVolume => settings.master_volume = defaults.master_volume,
            Self::BgmVolume => settings.bgm_volume = defaults.bgm_volume,
            Self::SeVolume => settings.se_volume = defaults.se_volume,
            Self::SoundFont => settings.soundfont = defaults.soundfont.clone(),
            Self::DeveloperOptions => settings.developer_options = defaults.developer_options,
            Self::NoClip => settings.no_clip = defaults.no_clip,
            Self::FastForward => settings.fast_forward_speed = defaults.fast_forward_speed,
            Self::ShowCollision => settings.show_collision = defaults.show_collision,
            Self::ShowEventIds => settings.show_event_ids = defaults.show_event_ids,
            Self::AutoCheckUpdates => settings.auto_check_updates = defaults.auto_check_updates,
            Self::UiScale => settings.ui_scale = defaults.ui_scale,
            Self::FastForwardLatch => settings.fast_forward_latch = defaults.fast_forward_latch,
            // A button holds no setting.
            Self::DiagnosticPanel => {}
        }
    }

    /// The text a choice row shows between its arrows.
    fn choice_text(self, settings: &PlayerSettings) -> String {
        let text = match self {
            Self::DpadStyle => match settings.dpad_style {
                DpadStyle::Cross4Way => "4-Way",
                DpadStyle::Octagon8Way => "8-Way",
                DpadStyle::Joystick => "Joystick",
                DpadStyle::DynamicJoystick => "Dynamic Joystick",
            },
            Self::PadLayout => match settings.pad_layout {
                PadLayout::Classic => "Classic",
                PadLayout::Off => "Off",
            },
            Self::ScaleMode => match settings.scale_mode {
                ScaleMode::AspectFit => "Aspect Fit",
                ScaleMode::IntegerScale => "Integer Scale",
                ScaleMode::Stretch => "Stretch",
            },
            Self::TextureFilter => match settings.filter_mode {
                FilterMode::Nearest => "Nearest",
                FilterMode::SharpBilinear => "Sharp",
                FilterMode::Linear => "Linear",
                FilterMode::CrtScanlines => "CRT",
                FilterMode::LcdGrid => "LCD",
            },
            Self::DiagnosticHud => match settings.hud_mode {
                HudMode::Off => "Off",
                HudMode::Minimal => "Minimal",
                HudMode::Standard => "Standard",
                HudMode::Detailed => "Detailed",
            },
            Self::HudCorner => match settings.hud_corner {
                HudCorner::TopLeft => "Top Left",
                HudCorner::TopRight => "Top Right",
                HudCorner::BottomLeft => "Bottom Left",
                HudCorner::BottomRight => "Bottom Right",
            },
            Self::SoundFont => match &settings.soundfont {
                SoundFontChoice::Builtin => "Built-in",
                SoundFontChoice::File(name) => return fit_choice(name),
            },
            Self::KeyConfirm => key_name(settings.key_confirm),
            Self::KeyCancel => key_name(settings.key_cancel),
            Self::KeySub => key_name(settings.key_sub),
            _ => "",
        };
        text.to_owned()
    }

    /// The number a slider row prints beside its bar.
    fn slider_text(self, settings: &PlayerSettings) -> String {
        let Some(spec) = self.slider() else {
            return String::new();
        };
        let snapped = spec.unit(self.slider_index(settings));
        match self {
            Self::PadOpacity => format!("{snapped}%"),
            Self::PadScale => format!("{}.{:02}x", snapped / 100, snapped % 100),
            Self::LongPress => format!("{}ms", settings.long_press_ms),
            Self::MasterVolume => format!("{}%", settings.master_volume),
            Self::BgmVolume => format!("{}%", settings.bgm_volume),
            Self::SeVolume => format!("{}%", settings.se_volume),
            Self::FastForward => format!("{}x", settings.fast_forward_speed),
            Self::UiScale => format!("{snapped}%"),
            _ => String::new(),
        }
    }
}

/// Whether the window pixel `(x, y)` is inside `bounds`.
fn contains(bounds: HudBounds, x: i32, y: i32) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    let (left, top) = (i64::from(bounds.x), i64::from(bounds.y));
    x >= left
        && y >= top
        && x < left + i64::from(bounds.width)
        && y < top + i64::from(bounds.height)
}

/// Places the header pills of the visible tabs from `left`, starting a new line whenever the next
/// pill would end past `right`. Returns the pills and how many lines they take.
fn flow_tabs(
    scale: u32,
    left: i32,
    right: i32,
    top: i32,
) -> ([Option<(SettingsTab, HudBounds)>; TAB_COUNT], u32) {
    let m = |n: u32| scale.saturating_mul(n);
    let mut rects = [None; TAB_COUNT];
    let (mut x, mut y, mut lines) = (left, top, 1);
    for (slot, tab) in rects.iter_mut().zip(SettingsTab::ORDER) {
        let width = text_width(tab.name(), scale).saturating_add(m(8));
        if x > left && i64::from(x) + i64::from(width) > i64::from(right) {
            x = left;
            y = y.saturating_add_unsigned(m(TABS_H + LINE_GAP));
            lines += 1;
        }
        *slot = Some((
            tab,
            HudBounds {
                x,
                y,
                width,
                height: m(TABS_H),
            },
        ));
        x = x.saturating_add_unsigned(width.saturating_add(m(2)));
    }
    (rects, lines)
}

/// Where everything of the open modal sits in a window.
#[derive(Debug, Clone, Copy)]
struct Layout {
    scale: u32,
    /// Rows hold the label above the control: the card is too narrow for one line.
    stacked: bool,
    /// Height of one row in units.
    row_h: u32,
    card: HudBounds,
    close_x: HudBounds,
    tabs_left: i32,
    tabs_right: i32,
    tabs_y: i32,
    rows_top: i32,
    reset: HudBounds,
    /// "Return to Launcher": between Reset and Close, or on its own line when stacked.
    launcher: HudBounds,
    close: HudBounds,
}

impl Layout {
    /// The layout for a window: the largest scale (at most [`modal_scale`]) at which the card is
    /// no taller than the window and holds its rows, on one line each when the card is wide
    /// enough and stacked when it is not. A window too small for either gets the smallest scale.
    fn new(canvas_width: u32, canvas_height: u32) -> Self {
        let top_scale = modal_scale(canvas_width, canvas_height);
        for scale in (1..=top_scale).rev() {
            for stacked in [false, true] {
                let layout = Self::at(canvas_width, canvas_height, scale, stacked);
                if layout.fits(canvas_height) {
                    return layout;
                }
            }
        }
        Self::at(canvas_width, canvas_height, 1, false)
    }

    /// Whether the card is wide enough for its rows and no taller than the window.
    fn fits(&self, canvas_height: u32) -> bool {
        let least = if self.stacked { STACKED_MIN } else { WIDE_MIN };
        self.card.width >= self.m(least) && self.card.height <= canvas_height
    }

    fn at(canvas_width: u32, canvas_height: u32, scale: u32, stacked: bool) -> Self {
        let m = |n: u32| scale.saturating_mul(n);

        let width = (canvas_width.saturating_mul(80) / 100)
            .clamp(m(WIDE_MIN), m(560))
            .min(canvas_width.saturating_sub(m(24)));
        let left = i32::try_from(canvas_width.saturating_sub(width) / 2).unwrap_or(0);
        let inner_left = left.saturating_add_unsigned(m(PAD));
        let inner_right = left.saturating_add_unsigned(width.saturating_sub(m(PAD)));

        // The tab pills wrap by width alone.
        let (_, tab_lines) = flow_tabs(scale, inner_left, inner_right, 0);
        let row_h = if stacked { STACKED_ROW_H } else { ROW_H };
        let footer_lines = if stacked { 3 } else { 1 };
        let height = m(card_units(tab_lines, row_h, footer_lines));
        let top = ((i64::from(canvas_height) - i64::from(height)) / 2).max(0);
        let top = i32::try_from(top).unwrap_or(0);
        let card = HudBounds {
            x: left,
            y: top,
            width,
            height,
        };

        let header_top = top.saturating_add_unsigned(m(PAD));
        let close_w = m(32);
        let close_x = HudBounds {
            x: inner_right.saturating_sub_unsigned(close_w),
            y: header_top,
            width: close_w,
            height: m(HEADER_H),
        };
        let tabs_y = header_top.saturating_add_unsigned(m(HEADER_H + HEADER_GAP));
        let rows_top =
            tabs_y.saturating_add_unsigned(m(stacked_lines(tab_lines, TABS_H) + SECTION_GAP));
        let footer_top = rows_top.saturating_add_unsigned(m(MAX_ROWS * row_h + SECTION_GAP));

        let (reset, launcher, close) = if stacked {
            let inner_w =
                u32::try_from(i64::from(inner_right) - i64::from(inner_left)).unwrap_or(0);
            let button = |line: u32| HudBounds {
                x: inner_left,
                y: footer_top.saturating_add_unsigned(m(line * (FOOTER_H + LINE_GAP))),
                width: inner_w,
                height: m(FOOTER_H),
            };
            (button(0), button(1), button(2))
        } else {
            let inner_w = i64::from(inner_right) - i64::from(inner_left);
            // A window too small for the icons beside the labels gets the labels alone.
            let widths = |slot: u32| {
                let button_w = |label: &str| {
                    text_width(label, scale).saturating_add(m(8).saturating_add(slot))
                };
                (
                    button_w(RESET_LABEL),
                    button_w(RETURN_TO_LAUNCHER_LABEL),
                    button_w(CLOSE_LABEL),
                )
            };
            let with_icons = widths(m(FOOTER_ICON_SLOT));
            let total = i64::from(with_icons.0) + i64::from(with_icons.1) + i64::from(with_icons.2);
            let (reset_w, launcher_w, close_w) = if total <= inner_w {
                with_icons
            } else {
                widths(0)
            };
            let reset_end = i64::from(inner_left) + i64::from(reset_w);
            let close_start = i64::from(inner_right) - i64::from(close_w);
            // Centered in the gap between the two, and never closer to Reset than to Close's side
            // of the gap when the gap is too narrow for it.
            let centered = (reset_end + close_start - i64::from(launcher_w)) / 2;
            let launcher_x = centered.max(reset_end);
            let at = |x: i64, width: u32| HudBounds {
                x: i32::try_from(x).unwrap_or(0),
                y: footer_top,
                width,
                height: m(FOOTER_H),
            };
            (
                at(i64::from(inner_left), reset_w),
                at(launcher_x, launcher_w),
                at(close_start, close_w),
            )
        };
        Self {
            scale,
            stacked,
            row_h,
            card,
            close_x,
            tabs_left: inner_left,
            tabs_right: inner_right,
            tabs_y,
            rows_top,
            reset,
            launcher,
            close,
        }
    }

    fn m(&self, n: u32) -> u32 {
        self.scale.saturating_mul(n)
    }

    /// The header pills of the visible tabs, left to right, wrapping onto a second line on a card
    /// too narrow for them.
    fn tab_rects(&self) -> [Option<(SettingsTab, HudBounds)>; TAB_COUNT] {
        flow_tabs(self.scale, self.tabs_left, self.tabs_right, self.tabs_y).0
    }

    fn row_rect(&self, index: usize) -> HudBounds {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        HudBounds {
            x: self.card.x.saturating_add_unsigned(self.m(PAD)),
            y: self.rows_top.saturating_add_unsigned(
                self.m(self.row_h)
                    .saturating_mul(index)
                    .saturating_add(self.m(1)),
            ),
            width: self.card.width.saturating_sub(self.m(2 * PAD)),
            height: self.m(self.row_h - 2),
        }
    }

    /// The part of `row` that holds its label: the whole row, or its upper line when stacked.
    fn label(&self, row: HudBounds) -> HudBounds {
        if self.stacked {
            HudBounds {
                height: self.m(LINE_H),
                ..row
            }
        } else {
            row
        }
    }

    /// The part of `row` that holds its control: the right-hand column, or the lower line when
    /// stacked.
    fn control(&self, row: HudBounds) -> HudBounds {
        if self.stacked {
            let inset = self.m(4);
            return HudBounds {
                x: row.x.saturating_add_unsigned(inset),
                y: row.y.saturating_add_unsigned(self.m(LINE_H)),
                width: row.width.saturating_sub(inset.saturating_mul(2)),
                height: self.m(LINE_H),
            };
        }
        let width = self.m(CTRL_W).min(row.width);
        HudBounds {
            x: row
                .x
                .saturating_add_unsigned(row.width - width)
                .saturating_sub_unsigned(self.m(4).min(row.width - width)),
            y: row.y,
            width,
            height: row.height,
        }
    }

    /// The slider track in `control`: a fixed length, or the line less the value text when
    /// stacked.
    fn track(&self, control: HudBounds) -> HudBounds {
        let width = if self.stacked {
            control.width.saturating_sub(self.m(STACK_VALUE_W))
        } else {
            self.m(TRACK_W).min(control.width)
        };
        HudBounds { width, ..control }
    }

    fn gear(canvas_width: u32, canvas_height: u32, corner: GearCorner) -> HudBounds {
        let scale = ui_scale(canvas_width, canvas_height);
        let m = |n: u32| scale.saturating_mul(n);
        let width = m(GEAR_W);
        let margin = i64::from(m(GEAR_MARGIN));
        let x = match corner {
            GearCorner::TopLeft => margin,
            GearCorner::TopRight => i64::from(canvas_width) - i64::from(width) - margin,
        };
        HudBounds {
            x: i32::try_from(x.max(0)).unwrap_or(0),
            y: i32::try_from(m(GEAR_MARGIN)).unwrap_or(i32::MAX),
            width,
            height: m(GEAR_H),
        }
    }
}

/// The top corner the gear badge sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GearCorner {
    TopLeft,
    TopRight,
}

/// Where the gear goes so the diagnostic HUD never covers it: the top-left corner while an active
/// HUD sits in the top-right one, the top-right corner otherwise.
fn gear_corner(hud_corner: HudCorner, hud_active: bool) -> GearCorner {
    if hud_active && hud_corner == HudCorner::TopRight {
        GearCorner::TopLeft
    } else {
        GearCorner::TopRight
    }
}

/// The top of text `scale` glyph pixels tall that is centered in `bounds`.
fn centered_y(bounds: HudBounds, scale: u32) -> i32 {
    let spare = bounds.height.saturating_sub(GLYPH.saturating_mul(scale));
    bounds.y.saturating_add_unsigned(spare / 2)
}

/// The in-game settings modal.
#[derive(Debug, Clone, Default)]
pub struct SettingsOverlay {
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

impl SettingsOverlay {
    /// Creates a closed modal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns whether the modal shows.
    pub fn is_open(&self) -> bool {
        self.state != SettingsOverlayState::Closed
    }

    /// Shows the modal on `tab`, first row selected.
    pub fn open(&mut self, tab: SettingsTab) {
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
        self.open_diagnostic = true;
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

    /// Keeps the selected row inside the active tab, whose length follows the developer gate.
    fn clamp_row(&mut self, settings: &PlayerSettings) {
        if let SettingsOverlayState::Open { tab, selected_row } = &mut self.state {
            let last = tab.row_count(settings.developer_options).saturating_sub(1);
            *selected_row = (*selected_row).min(last);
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

    /// Handles keyboard / gamepad input. Returns true if consumed: every input is while the modal
    /// is open, none is while it is closed.
    pub fn handle_nav(
        &mut self,
        nav: SettingsNav,
        settings: &mut PlayerSettings,
        soundfonts: &[String],
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        let unlocked = settings.developer_options;
        let rows = tab.rows(unlocked);
        let row = selected_row.min(rows.len().saturating_sub(1));
        let current = rows.get(row).copied();
        match nav {
            SettingsNav::Back => {
                self.close();
                return true;
            }
            SettingsNav::NextTab => self.switch_tab(tab.next()),
            SettingsNav::PrevTab => self.switch_tab(tab.prev()),
            SettingsNav::Up => self.select_row((row + rows.len() - 1) % rows.len().max(1)),
            SettingsNav::Down => self.select_row((row + 1) % rows.len().max(1)),
            SettingsNav::Left => {
                if let Some(setting) = current {
                    setting.adjust(settings, soundfonts, false);
                }
            }
            SettingsNav::Right => {
                if let Some(setting) = current {
                    setting.adjust(settings, soundfonts, true);
                }
            }
            SettingsNav::Confirm => {
                if let Some(setting) = current {
                    setting.activate(settings, soundfonts);
                    self.open_diagnostic |= setting == Setting::DiagnosticPanel;
                }
            }
            SettingsNav::ResetDefaults => self.reset_current_tab(settings),
        }
        self.clamp_row(settings);
        true
    }

    /// Hit-tests and handles a discrete mouse / touch press at window pixel `(x, y)` on a canvas
    /// of `canvas_width` x `canvas_height`: a button, a tab, a toggle, a choice arrow, or the
    /// first position of a slider. Call it once per press; the movement that follows goes to
    /// [`Self::handle_drag`], which never flips a toggle or cycles a choice. Returns true if
    /// consumed: any press inside the canvas is while the modal is open, since the backdrop
    /// covers it all (a press on the backdrop outside the card closes the modal).
    pub fn handle_click(
        &mut self,
        x: i32,
        y: i32,
        settings: &mut PlayerSettings,
        canvas_width: u32,
        canvas_height: u32,
        soundfonts: &[String],
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        self.drag_row = None;
        let inside = |v: i32, limit: u32| v >= 0 && i64::from(v) < i64::from(limit);
        if !inside(x, canvas_width) || !inside(y, canvas_height) {
            return false;
        }
        let layout = Layout::new(canvas_width, canvas_height);
        if !contains(layout.card, x, y) {
            self.close();
            return true;
        }
        let unlocked = settings.developer_options;

        if contains(layout.close_x, x, y) || contains(layout.close, x, y) {
            self.close();
            return true;
        }
        if contains(layout.launcher, x, y) {
            self.return_to_launcher = true;
            self.close();
            return true;
        }
        if contains(layout.reset, x, y) {
            self.reset_current_tab(settings);
            self.clamp_row(settings);
            return true;
        }
        for (header, bounds) in layout.tab_rects().into_iter().flatten() {
            if contains(bounds, x, y) {
                self.switch_tab(header);
                return true;
            }
        }
        let rows = tab.rows(unlocked);
        let first = first_visible_row(selected_row, rows.len());
        for (index, setting) in rows
            .iter()
            .copied()
            .enumerate()
            .skip(first)
            .take(MAX_ROWS as usize)
        {
            let row = layout.row_rect(index - first);
            if !contains(row, x, y) {
                continue;
            }
            self.select_row(index);
            if setting.kind() == Kind::Slider {
                self.drag_row = Some(index);
            }
            click_row(&layout, row, setting, x, y, settings, soundfonts);
            self.open_diagnostic |= setting == Setting::DiagnosticPanel;
            self.clamp_row(settings);
            return true;
        }
        true
    }

    /// Handles a mouse / touch pointer that moved while held, to window pixel `(x, y)` on a canvas
    /// of `canvas_width` x `canvas_height`. Only a slider follows it: one the press began on
    /// (wherever the pointer has gone since, the ends holding), else the one under the pointer.
    /// A toggle, a choice, a tab, a button or the blank card does nothing, so a finger that
    /// wobbles or slides across them edits nothing. Returns true if a slider was set.
    pub fn handle_drag(
        &mut self,
        x: i32,
        y: i32,
        settings: &mut PlayerSettings,
        canvas_width: u32,
        canvas_height: u32,
    ) -> bool {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return false;
        };
        let layout = Layout::new(canvas_width, canvas_height);
        let rows = tab.rows(settings.developer_options);
        let first = first_visible_row(selected_row, rows.len());
        let shown = first..rows.len().min(first + MAX_ROWS as usize);
        let under_pointer = || {
            shown
                .clone()
                .find(|&i| contains(layout.row_rect(i - first), x, y))
        };
        let Some(index) = self.drag_row.or_else(under_pointer) else {
            return false;
        };
        let Some(setting) = rows.get(index).copied() else {
            return false;
        };
        let (Kind::Slider, Some(spec)) = (setting.kind(), setting.slider()) else {
            return false;
        };
        let track = layout.track(layout.control(layout.row_rect(index.saturating_sub(first))));
        setting.set_slider_index(settings, step_at(track, spec, x));
        true
    }

    /// Resets only the fields belonging to the current active tab to their defaults.
    pub fn reset_current_tab(&self, settings: &mut PlayerSettings) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let defaults = PlayerSettings::default();
        // The developer rows of `System` reset while they show; the gate that shows them stays
        // as the player set it, or the rows would vanish under the finger that reset them.
        for setting in tab.rows(settings.developer_options) {
            if *setting != Setting::DeveloperOptions {
                setting.reset(settings, &defaults);
            }
        }
        // Rows only the Slint modal shows.
        match tab {
            SettingsTab::Controls => {
                settings.pad_confirm_cancel_swap = defaults.pad_confirm_cancel_swap;
            }
            SettingsTab::System => Setting::FastForwardLatch.reset(settings, &defaults),
            _ => {}
        }
    }

    /// Renders the modal overlay. Zero writes and zero allocations when closed.
    pub fn render(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        settings: &PlayerSettings,
        soundfonts: &[String],
    ) {
        let SettingsOverlayState::Open { tab, selected_row } = self.state else {
            return;
        };
        let _ = soundfonts; // The names show only once chosen, through `settings.soundfont`.
        let unlocked = settings.developer_options;
        let layout = Layout::new(canvas.width, canvas.height);
        let scale = layout.scale;
        let m = |n: u32| scale.saturating_mul(n);

        canvas.fill_rect(0, 0, canvas.width, canvas.height, BACKDROP);
        let card = layout.card;
        let radius = m(12);
        canvas.draw_shadow_rounded_rect(
            card.x,
            card.y,
            card.width,
            card.height,
            radius,
            to_i32(m(6)),
            m(16),
            CARD_SHADOW,
        );
        canvas.fill_rounded_gradient_v(
            card.x,
            card.y,
            card.width,
            card.height,
            radius,
            CARD_TOP,
            CARD_BOTTOM,
        );
        canvas.stroke_rounded_rect(card.x, card.y, card.width, card.height, radius, CARD_BORDER);

        // Header.
        let title_x = card.x.saturating_add_unsigned(m(PAD));
        let header_y = centered_y(layout.close_x, scale);
        canvas.draw_text("SETTINGS", title_x, header_y, scale, TEXT);
        let close_size = m(10);
        let close_cx = layout
            .close_x
            .x
            .saturating_add_unsigned(layout.close_x.width.saturating_sub(close_size / 2 + m(2)));
        let close_cy = layout
            .close_x
            .y
            .saturating_add_unsigned(layout.close_x.height / 2);
        canvas.draw_vector_icon(VectorIcon::Close, close_cx, close_cy, close_size, TEXT_DIM);

        // Tab bar.
        for (header, bounds) in layout.tab_rects().into_iter().flatten() {
            let ink = if header == tab {
                canvas.fill_rounded_gradient_v(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    m(4),
                    ACCENT_TOP,
                    ACCENT_BOTTOM,
                );
                ON_ACCENT
            } else {
                canvas.fill_rounded_rect(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    m(4),
                    PILL,
                );
                TEXT_DIM
            };
            canvas.draw_text(
                header.name(),
                bounds.x.saturating_add_unsigned(m(4)),
                centered_y(bounds, scale),
                scale,
                ink,
            );
        }

        // Rows.
        let rows = tab.rows(unlocked);
        let selected = selected_row.min(rows.len().saturating_sub(1));
        let first = first_visible_row(selected, rows.len());
        for (index, setting) in rows
            .iter()
            .copied()
            .enumerate()
            .skip(first)
            .take(MAX_ROWS as usize)
        {
            let row = layout.row_rect(index - first);
            if index == selected {
                canvas.fill_rounded_rect(row.x, row.y, row.width, row.height, m(3), ROW_HIGHLIGHT);
            }
            let text_y = centered_y(layout.label(row), scale);
            canvas.draw_text(
                setting.label(),
                row.x.saturating_add_unsigned(m(4)),
                text_y,
                scale,
                TEXT,
            );
            draw_control(canvas, &layout, row, setting, settings);
        }

        // Footer.
        for (bounds, label, icon) in [
            (layout.reset, RESET_LABEL, VectorIcon::Reset),
            (
                layout.launcher,
                RETURN_TO_LAUNCHER_LABEL,
                VectorIcon::LauncherHome,
            ),
            (layout.close, CLOSE_LABEL, VectorIcon::Close),
        ] {
            draw_button(canvas, bounds, m(6));
            // The icon and the label are centered together on the button, or the label alone on a
            // button too narrow for both.
            let label_w = canvas.text_width(label, scale);
            let room = bounds.width.saturating_sub(m(8));
            let slot = if room >= label_w.saturating_add(m(FOOTER_ICON_SLOT)) {
                m(FOOTER_ICON_SLOT)
            } else {
                0
            };
            let inset = bounds.width.saturating_sub(label_w.saturating_add(slot)) / 2;
            let icon_x = bounds.x.saturating_add_unsigned(inset);
            let icon_size = m(FOOTER_ICON);
            if slot > 0 {
                canvas.draw_vector_icon(
                    icon,
                    icon_x.saturating_add_unsigned(icon_size / 2),
                    bounds.y.saturating_add_unsigned(bounds.height / 2),
                    icon_size,
                    TEXT,
                );
            }
            canvas.draw_text(
                label,
                icon_x.saturating_add_unsigned(slot),
                centered_y(bounds, scale),
                scale,
                TEXT,
            );
        }
    }

    /// Bounds of settings row `index` of the open card in a `canvas_width` x `canvas_height`
    /// window, for a front end that aims a press at a row.
    pub fn row_bounds(canvas_width: u32, canvas_height: u32, index: usize) -> HudBounds {
        Layout::new(canvas_width, canvas_height).row_rect(index)
    }

    /// Bounds of the "Return to Launcher" button of the open card in a `canvas_width` x
    /// `canvas_height` window, for a front end that aims a press at it.
    pub fn launcher_bounds(canvas_width: u32, canvas_height: u32) -> HudBounds {
        Layout::new(canvas_width, canvas_height).launcher
    }

    /// Bounds of the persistent menu gear button shown when closed, in its default top-right
    /// corner.
    pub fn gear_bounds(canvas_width: u32, canvas_height: u32) -> HudBounds {
        Layout::gear(canvas_width, canvas_height, GearCorner::TopRight)
    }

    /// Bounds of the gear button given where the diagnostic HUD sits: the top-left corner when an
    /// active HUD is in the top-right one, so the two never overlap, the top-right corner
    /// otherwise.
    pub fn gear_bounds_avoiding(
        canvas_width: u32,
        canvas_height: u32,
        hud_corner: HudCorner,
        hud_active: bool,
    ) -> HudBounds {
        Layout::gear(
            canvas_width,
            canvas_height,
            gear_corner(hud_corner, hud_active),
        )
    }

    /// Hit-tests the persistent gear button in its default corner.
    pub fn hit_test_gear(x: i32, y: i32, canvas_width: u32, canvas_height: u32) -> bool {
        contains(Self::gear_bounds(canvas_width, canvas_height), x, y)
    }

    /// Hit-tests the gear button where [`Self::gear_bounds_avoiding`] puts it.
    pub fn hit_test_gear_avoiding(
        x: i32,
        y: i32,
        canvas_width: u32,
        canvas_height: u32,
        hud_corner: HudCorner,
        hud_active: bool,
    ) -> bool {
        contains(
            Self::gear_bounds_avoiding(canvas_width, canvas_height, hud_corner, hud_active),
            x,
            y,
        )
    }

    /// Draws the persistent gear button where [`Self::gear_bounds_avoiding`] puts it; nothing
    /// while the modal is open.
    pub fn render_gear(
        &self,
        canvas: &mut OverlayCanvas<'_>,
        hud_corner: HudCorner,
        hud_active: bool,
    ) {
        if self.is_open() {
            return;
        }
        let bounds =
            Self::gear_bounds_avoiding(canvas.width, canvas.height, hud_corner, hud_active);
        let scale = ui_scale(canvas.width, canvas.height);
        let radius = scale.saturating_mul(6);
        canvas.fill_rounded_gradient_v(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            radius,
            GEAR_BACKGROUND_TOP,
            GEAR_BACKGROUND_BOTTOM,
        );
        canvas.stroke_rounded_rect(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            radius,
            CARD_BORDER,
        );
        let size = bounds.height.saturating_mul(7) / 10;
        canvas.draw_vector_icon(
            VectorIcon::Gear,
            bounds.x.saturating_add_unsigned(bounds.width / 2),
            bounds.y.saturating_add_unsigned(bounds.height / 2),
            size,
            TEXT,
        );
    }
}

/// The slider step nearest column `x` of `track`, the ends holding for a column past them.
fn step_at(track: HudBounds, spec: SliderSpec, x: i32) -> u16 {
    let along = u64::try_from(i64::from(x) - i64::from(track.x))
        .unwrap_or(0)
        .min(u64::from(track.width));
    let width = u64::from(track.width.max(1));
    let steps = u64::from(spec.steps);
    // Round to the nearest step.
    let index = (along * steps * 2 + width) / (2 * width);
    u16::try_from(index).unwrap_or(spec.steps)
}

/// Applies a press at `(x, y)` inside the row `setting` occupies.
fn click_row(
    layout: &Layout,
    row: HudBounds,
    setting: Setting,
    x: i32,
    y: i32,
    settings: &mut PlayerSettings,
    soundfonts: &[String],
) {
    let control = layout.control(row);
    // The upper line of a stacked row is its label.
    let on_label = y < control.y;
    match setting.kind() {
        Kind::Toggle => setting.adjust(settings, soundfonts, true),
        Kind::Choice => {
            let arrow = layout.m(ARROW_W);
            if on_label || x < control.x {
                // The label: selecting the row is all it does.
            } else if x < control.x.saturating_add_unsigned(arrow) {
                setting.adjust(settings, soundfonts, false);
            } else {
                setting.adjust(settings, soundfonts, true);
            }
        }
        // The whole row is the button.
        Kind::Button => {}
        Kind::Slider => {
            let track = layout.track(control);
            let slack = layout.m(2);
            let left = track.x.saturating_sub_unsigned(slack);
            let right = track
                .x
                .saturating_add_unsigned(track.width.saturating_add(slack));
            let (Some(spec), true) = (setting.slider(), !on_label && x >= left && x < right) else {
                return;
            };
            setting.set_slider_index(settings, step_at(track, spec, x));
        }
    }
}

/// Draws the frosted surface of a button at `bounds`: a gradient, brighter at the top, inside a
/// hairline border.
fn draw_button(canvas: &mut OverlayCanvas<'_>, bounds: HudBounds, radius: u32) {
    canvas.fill_rounded_gradient_v(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        radius,
        BUTTON_TOP,
        BUTTON_BOTTOM,
    );
    canvas.stroke_rounded_rect(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
        radius,
        BUTTON_BORDER,
    );
}

/// `value` as an `i32`, saturating.
fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Draws the right-hand control of one row.
fn draw_control(
    canvas: &mut OverlayCanvas<'_>,
    layout: &Layout,
    row: HudBounds,
    setting: Setting,
    settings: &PlayerSettings,
) {
    let scale = layout.scale;
    let m = |n: u32| scale.saturating_mul(n);
    let control = layout.control(row);
    let text_y = centered_y(control, scale);
    match setting.kind() {
        Kind::Toggle => {
            let on = setting.flag_value(settings);
            let (track_w, track_h) = (m(TOGGLE_W), m(TOGGLE_H));
            let track_x = control
                .x
                .saturating_add_unsigned(control.width.saturating_sub(track_w));
            let track_y = control
                .y
                .saturating_add_unsigned(control.height.saturating_sub(track_h) / 2);
            let color = if on {
                TOGGLE_ON_TRACK
            } else {
                TOGGLE_OFF_TRACK
            };
            canvas.fill_rounded_rect(track_x, track_y, track_w, track_h, track_h / 2, color);
            // The knob rides the left end when off and the right end when on.
            let knob_r = m(TOGGLE_KNOB_R);
            let knob_cx = if on {
                track_x.saturating_add_unsigned(track_w.saturating_sub(m(8)))
            } else {
                track_x.saturating_add_unsigned(m(8))
            };
            let knob_cy = track_y.saturating_add_unsigned(track_h / 2);
            canvas.fill_rounded_rect(
                knob_cx.saturating_sub_unsigned(knob_r),
                knob_cy.saturating_sub_unsigned(knob_r),
                knob_r * 2,
                knob_r * 2,
                knob_r,
                TOGGLE_KNOB,
            );
        }
        Kind::Choice => {
            let arrow = m(ARROW_W);
            let pill_y = control.y.saturating_add_unsigned(m(1));
            canvas.fill_rounded_rect(
                control.x,
                pill_y,
                control.width,
                control.height.saturating_sub(m(2)),
                m(4),
                CHOICE_BG,
            );
            let arrow_size = m(10);
            let arrow_cy = control.y.saturating_add_unsigned(control.height / 2);
            canvas.draw_vector_icon(
                VectorIcon::ChevronLeft,
                control.x.saturating_add_unsigned(arrow / 2),
                arrow_cy,
                arrow_size,
                ACCENT,
            );
            canvas.draw_vector_icon(
                VectorIcon::ChevronRight,
                control
                    .x
                    .saturating_add_unsigned(control.width.saturating_sub(arrow / 2)),
                arrow_cy,
                arrow_size,
                ACCENT,
            );
            let text = setting.choice_text(settings);
            let middle = control.width.saturating_sub(arrow.saturating_mul(2));
            let left =
                control
                    .x
                    .saturating_add_unsigned(arrow.saturating_add(
                        middle.saturating_sub(canvas.text_width(&text, scale)) / 2,
                    ));
            canvas.draw_text(&text, left, text_y, scale, TEXT);
        }
        Kind::Button => {
            let label_w = canvas.text_width(OPEN_LABEL, scale);
            let pill_w = label_w.saturating_add(m(12)).min(control.width);
            let pill_x = control
                .x
                .saturating_add_unsigned(control.width.saturating_sub(pill_w));
            let pill_y = control.y.saturating_add_unsigned(m(1));
            let pill_h = control.height.saturating_sub(m(2));
            draw_button(
                canvas,
                HudBounds {
                    x: pill_x,
                    y: pill_y,
                    width: pill_w,
                    height: pill_h,
                },
                m(6),
            );
            let left = pill_x.saturating_add_unsigned(pill_w.saturating_sub(label_w) / 2);
            canvas.draw_text(OPEN_LABEL, left, text_y, scale, ACCENT);
        }
        Kind::Slider => {
            let Some(spec) = setting.slider() else { return };
            let track = layout.track(control);
            let bar_h = m(4);
            let bar_y = control
                .y
                .saturating_add_unsigned(control.height.saturating_sub(bar_h) / 2);
            canvas.fill_rounded_rect(track.x, bar_y, track.width, bar_h, m(2), SLIDER_TRACK);
            let filled = track
                .width
                .saturating_mul(u32::from(setting.slider_index(settings)))
                / u32::from(spec.steps.max(1));
            canvas.fill_rounded_rect(track.x, bar_y, filled, bar_h, m(2), SLIDER_FILL);
            // The grab handle sits on the end of the fill.
            let thumb_r = m(SLIDER_THUMB_R);
            let thumb_x = track
                .x
                .saturating_add_unsigned(filled)
                .saturating_sub_unsigned(thumb_r);
            let thumb_y = bar_y
                .saturating_add_unsigned(bar_h / 2)
                .saturating_sub_unsigned(thumb_r);
            canvas.fill_rounded_rect(
                thumb_x,
                thumb_y,
                thumb_r * 2,
                thumb_r * 2,
                thumb_r,
                SLIDER_THUMB,
            );
            canvas.stroke_rounded_rect(
                thumb_x,
                thumb_y,
                thumb_r * 2,
                thumb_r * 2,
                thumb_r,
                SLIDER_THUMB_BORDER,
            );
            let text = setting.slider_text(settings);
            let left = track
                .x
                .saturating_add_unsigned(track.width.saturating_add(m(SLIDER_THUMB_R + 4)));
            canvas.draw_text(&text, left, text_y, scale, TEXT);
        }
    }
}

#[cfg(test)]
mod tests;
