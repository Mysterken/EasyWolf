// crates/wolf-host/src/settings_overlay.rs
//! The in-game settings modal: a tabbed card drawn over the game into an
//! [`OverlayCanvas`] that edits a [`PlayerSettings`].
//!
//! The overlay owns no settings of its own, only which tab and row are showing. Keyboard and
//! gamepad input arrives as [`SettingsNav`]; mouse and touch input arrives as window pixels and is
//! hit-tested against the same [`Layout`] the drawing uses, so what is drawn is what is clickable.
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
    #[default]
    Controls,
    Touch,
    Display,
    Audio,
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
    #[default]
    Closed,
    Open {
        tab: SettingsTab,
        selected_row: usize,
    },
}

/// A menu input from the keyboard or a gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsNav {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    NextTab,
    PrevTab,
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
            _ => {}
        }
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
    pub fn new() -> Self {
        Self::default()
    }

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

    pub fn active_tab(&self) -> Option<SettingsTab> {
        match self.state {
            SettingsOverlayState::Closed => None,
            SettingsOverlayState::Open { tab, .. } => Some(tab),
        }
    }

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
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const SIZES: [(u32, u32); 6] = [
        (640, 480),
        (1280, 720),
        (1920, 1080),
        (2344, 2156),
        (3840, 2160),
        (320, 240),
    ];

    fn buffer(width: u32, height: u32, fill: Color) -> Vec<Color> {
        vec![fill; width as usize * height as usize]
    }

    fn open_on(tab: SettingsTab) -> SettingsOverlay {
        let mut overlay = SettingsOverlay::new();
        overlay.open(tab);
        overlay
    }

    fn nav(
        overlay: &mut SettingsOverlay,
        settings: &mut PlayerSettings,
        input: SettingsNav,
    ) -> bool {
        overlay.handle_nav(input, settings, &[])
    }

    fn center(bounds: HudBounds) -> (i32, i32) {
        (
            bounds.x + i32::try_from(bounds.width / 2).unwrap(),
            bounds.y + i32::try_from(bounds.height / 2).unwrap(),
        )
    }

    fn click(
        overlay: &mut SettingsOverlay,
        settings: &mut PlayerSettings,
        (x, y): (i32, i32),
    ) -> bool {
        overlay.handle_click(x, y, settings, 1280, 720, &[])
    }

    #[test]
    fn state_machine_opens_closes_and_toggles() {
        let mut overlay = SettingsOverlay::new();
        assert!(!overlay.is_open());
        assert_eq!(overlay.active_tab(), None);
        assert_eq!(overlay.selected_row(), None);

        overlay.open(SettingsTab::Audio);
        assert!(overlay.is_open());
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
        assert_eq!(overlay.selected_row(), Some(0));

        overlay.close();
        assert!(!overlay.is_open());

        // It opens again on the tab it showed last.
        overlay.toggle();
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
        assert_eq!(overlay.last_tab(), SettingsTab::Audio);
        overlay.toggle();
        assert!(!overlay.is_open());
        let mut fresh = SettingsOverlay::new();
        assert_eq!(fresh.last_tab(), SettingsTab::Controls);
        fresh.toggle();
        assert_eq!(fresh.active_tab(), Some(SettingsTab::Controls));
    }

    #[test]
    fn tab_names_rows_and_cycling() {
        let names: Vec<_> = SettingsTab::ORDER.iter().map(SettingsTab::name).collect();
        assert_eq!(names, ["Controls", "Touch", "Display", "Audio", "System"]);

        // The developer rows (no-clip, fast-forward, the two overlays and the panel) follow the
        // Developer Mode switch on the System tab once it is on, and no other tab changes.
        let counts: Vec<_> = SettingsTab::ORDER
            .iter()
            .map(|tab| (tab.row_count(false), tab.row_count(true)))
            .collect();
        assert_eq!(counts, [(6, 6), (5, 5), (6, 6), (4, 4), (1, 6)]);

        // The cycle wraps over the five tabs, locked or not.
        assert_eq!(SettingsTab::System.next(), SettingsTab::Controls);
        assert_eq!(SettingsTab::Controls.prev(), SettingsTab::System);
        assert_eq!(SettingsTab::Audio.next(), SettingsTab::System);
        assert_eq!(SettingsTab::Display.next(), SettingsTab::Audio);
        assert_eq!(SettingsTab::Display.prev(), SettingsTab::Touch);
    }

    #[test]
    fn nav_is_ignored_while_closed() {
        let mut overlay = SettingsOverlay::new();
        let mut settings = PlayerSettings::default();
        for input in [SettingsNav::Down, SettingsNav::Confirm, SettingsNav::Back] {
            assert!(!nav(&mut overlay, &mut settings, input));
        }
        assert!(!overlay.is_open());
        assert_eq!(settings, PlayerSettings::default());
    }

    #[test]
    fn up_and_down_wrap_within_the_tab() {
        let mut overlay = open_on(SettingsTab::Display);
        let mut settings = PlayerSettings::default();
        assert!(nav(&mut overlay, &mut settings, SettingsNav::Up));
        assert_eq!(overlay.selected_row(), Some(5));
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        assert_eq!(overlay.selected_row(), Some(0));
        for _ in 0..5 {
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        assert_eq!(overlay.selected_row(), Some(5));
    }

    #[test]
    fn tab_switching_resets_the_row_and_skips_the_locked_tab() {
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings::default();
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        assert_eq!(overlay.selected_row(), Some(1));

        nav(&mut overlay, &mut settings, SettingsNav::NextTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::System));
        assert_eq!(overlay.selected_row(), Some(0));
        nav(&mut overlay, &mut settings, SettingsNav::PrevTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));

        // Unlocking the developer rows adds no tab.
        settings.developer_options = true;
        nav(&mut overlay, &mut settings, SettingsNav::NextTab);
        nav(&mut overlay, &mut settings, SettingsNav::NextTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Controls));
    }

    #[test]
    fn back_closes() {
        let mut overlay = open_on(SettingsTab::Touch);
        let mut settings = PlayerSettings::default();
        assert!(nav(&mut overlay, &mut settings, SettingsNav::Back));
        assert!(!overlay.is_open());
    }

    #[test]
    fn volume_steps_by_five_and_clamps() {
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings::default();
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.master_volume, 95);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.master_volume, 100);

        settings.master_volume = 3;
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.master_volume, 0);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.master_volume, 0);

        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.bgm_volume, 95);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.se_volume, 95);
    }

    #[test]
    fn opacity_and_scale_clamp_without_float_drift() {
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        for _ in 0..30 {
            nav(&mut overlay, &mut settings, SettingsNav::Left);
        }
        assert_eq!(settings.pad_opacity, 0.10);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.pad_opacity, 0.15);
        for _ in 0..30 {
            nav(&mut overlay, &mut settings, SettingsNav::Right);
        }
        assert_eq!(settings.pad_opacity, 1.00);

        nav(&mut overlay, &mut settings, SettingsNav::Down);
        for _ in 0..20 {
            nav(&mut overlay, &mut settings, SettingsNav::Left);
        }
        assert_eq!(settings.pad_scale, 0.60);
        for _ in 0..20 {
            nav(&mut overlay, &mut settings, SettingsNav::Right);
        }
        assert_eq!(settings.pad_scale, 1.50);
    }

    #[test]
    fn long_press_and_fast_forward_clamp() {
        let mut overlay = open_on(SettingsTab::Touch);
        let mut settings = PlayerSettings::default();
        for _ in 0..3 {
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.long_press_ms, 550);
        for _ in 0..60 {
            nav(&mut overlay, &mut settings, SettingsNav::Left);
        }
        assert_eq!(settings.long_press_ms, 200);
        for _ in 0..60 {
            nav(&mut overlay, &mut settings, SettingsNav::Right);
        }
        assert_eq!(settings.long_press_ms, 2000);

        settings.developer_options = true;
        overlay.open(SettingsTab::System);
        // Past the Developer Mode switch and the no-clip row: fast-forward.
        for _ in 0..2 {
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        for _ in 0..20 {
            nav(&mut overlay, &mut settings, SettingsNav::Right);
        }
        assert_eq!(settings.fast_forward_speed, 10);
        for _ in 0..20 {
            nav(&mut overlay, &mut settings, SettingsNav::Left);
        }
        assert_eq!(settings.fast_forward_speed, 2);
    }

    #[test]
    fn off_grid_values_snap_to_the_nearest_step() {
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings {
            master_volume: 47,
            ..PlayerSettings::default()
        };
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.master_volume, 50);
    }

    #[test]
    fn toggles_flip_on_left_right_and_confirm() {
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();
        for _ in 0..3 {
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        assert!(!settings.left_handed);
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(settings.left_handed);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert!(!settings.left_handed);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert!(settings.left_handed);
    }

    #[test]
    fn choices_cycle_with_wrap_around() {
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();
        assert_eq!(settings.pad_layout, PadLayout::Classic);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.pad_layout, PadLayout::Off);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.pad_layout, PadLayout::Classic);
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert_eq!(settings.pad_layout, PadLayout::Off);

        // The control type is the Controls tab's last row, four choices that wrap both ways.
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        assert_eq!(settings.dpad_style, DpadStyle::Cross4Way);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.dpad_style, DpadStyle::DynamicJoystick);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.dpad_style, DpadStyle::Cross4Way);
        for expected in [
            DpadStyle::Octagon8Way,
            DpadStyle::Joystick,
            DpadStyle::DynamicJoystick,
            DpadStyle::Cross4Way,
        ] {
            nav(&mut overlay, &mut settings, SettingsNav::Confirm);
            assert_eq!(settings.dpad_style, expected);
        }

        overlay.open(SettingsTab::Display);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.scale_mode, ScaleMode::Stretch);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        for expected in [
            FilterMode::SharpBilinear,
            FilterMode::Linear,
            FilterMode::CrtScanlines,
            FilterMode::LcdGrid,
            FilterMode::Nearest,
        ] {
            if expected != FilterMode::SharpBilinear {
                nav(&mut overlay, &mut settings, SettingsNav::Right);
            }
            assert_eq!(settings.filter_mode, expected);
        }
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(settings.extend_map);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert!(!settings.extend_map);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.hud_mode, HudMode::Detailed);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.hud_corner, HudCorner::BottomLeft);
    }

    #[test]
    fn soundfont_cycles_through_builtin_and_listed_files() {
        let fonts = vec!["a.sf2".to_owned(), "b.sf2".to_owned()];
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings::default();
        for _ in 0..3 {
            overlay.handle_nav(SettingsNav::Down, &mut settings, &fonts);
        }
        let mut seen = Vec::new();
        for _ in 0..3 {
            overlay.handle_nav(SettingsNav::Right, &mut settings, &fonts);
            seen.push(settings.soundfont.clone());
        }
        assert_eq!(
            seen,
            [
                SoundFontChoice::File("a.sf2".to_owned()),
                SoundFontChoice::File("b.sf2".to_owned()),
                SoundFontChoice::Builtin,
            ]
        );
        overlay.handle_nav(SettingsNav::Left, &mut settings, &fonts);
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("b.sf2".to_owned())
        );

        // A file that was removed: forward restarts at the built-in one, back ends at the last.
        settings.soundfont = SoundFontChoice::File("gone.sf2".to_owned());
        overlay.handle_nav(SettingsNav::Right, &mut settings, &fonts);
        assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
        settings.soundfont = SoundFontChoice::File("gone.sf2".to_owned());
        overlay.handle_nav(SettingsNav::Left, &mut settings, &fonts);
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("b.sf2".to_owned())
        );

        // With no files there is only the built-in one.
        settings.soundfont = SoundFontChoice::Builtin;
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
    }

    #[test]
    fn soundfont_names_that_escape_the_folder_are_never_offered() {
        let fonts = vec!["../evil.sf2".to_owned(), "ok.sf2".to_owned()];
        assert_eq!(
            cycle_soundfont(&SoundFontChoice::Builtin, &fonts, true),
            SoundFontChoice::File("ok.sf2".to_owned())
        );
    }

    #[test]
    fn the_developer_rows_follow_the_gate_and_keep_the_row_in_range() {
        let mut overlay = open_on(SettingsTab::System);
        let mut settings = PlayerSettings::default();
        // Locked: the Developer Mode switch alone, and Up stays on it.
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        assert_eq!(overlay.selected_row(), Some(0));
        // Turning the gate on brings five more rows in.
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(settings.developer_options);
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        assert_eq!(overlay.selected_row(), Some(5));
        assert_eq!(SettingsTab::System.rows(true)[0], Setting::DeveloperOptions);
        // Switching the gate off pulls the row back in.
        overlay.select_row(0);
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(!settings.developer_options);
        overlay.select_row(5);
        overlay.clamp_row(&settings);
        assert_eq!(overlay.selected_row(), Some(0));
    }

    #[test]
    fn up_from_the_first_system_row_wraps_to_the_diagnostic_panel_when_unlocked() {
        let mut overlay = open_on(SettingsTab::System);
        let mut settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        assert_eq!(overlay.selected_row(), Some(5));
    }

    #[test]
    fn resetting_the_system_tab_resets_the_developer_rows_but_not_their_gate() {
        let mut overlay = open_on(SettingsTab::System);
        let mut settings = PlayerSettings {
            developer_options: true,
            no_clip: true,
            show_collision: true,
            show_event_ids: true,
            fast_forward_speed: 8,
            scale_mode: ScaleMode::Stretch,
            ..PlayerSettings::default()
        };
        nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);
        let defaults = PlayerSettings::default();
        assert_eq!(
            settings.scale_mode,
            ScaleMode::Stretch,
            "the Display tab is not this tab's"
        );
        assert!(!settings.no_clip);
        assert!(!settings.show_collision && !settings.show_event_ids);
        assert_eq!(settings.fast_forward_speed, defaults.fast_forward_speed);
        assert!(
            settings.developer_options,
            "the rows stay where the player found them"
        );

        // Locked, the rows are not there to reset.
        let mut locked = PlayerSettings {
            no_clip: true,
            ..PlayerSettings::default()
        };
        nav(&mut overlay, &mut locked, SettingsNav::ResetDefaults);
        assert!(locked.no_clip);
    }

    #[test]
    fn the_diagnostic_panel_row_ends_the_unlocked_system_tab() {
        let rows = SettingsTab::System.rows(true);
        assert_eq!(rows.last().copied(), Some(Setting::DiagnosticPanel));
        assert_eq!(Setting::DiagnosticPanel.label(), "Diagnostic Panel");
        assert_eq!(Setting::DeveloperOptions.label(), "Developer Mode");
        assert!(
            !SettingsTab::System
                .rows(false)
                .contains(&Setting::DiagnosticPanel),
            "locked: no developer rows"
        );
        for tab in [
            SettingsTab::Controls,
            SettingsTab::Touch,
            SettingsTab::Display,
            SettingsTab::Audio,
        ] {
            assert!(
                !tab.rows(true).contains(&Setting::DiagnosticPanel),
                "{tab:?} holds no developer row"
            );
        }
    }

    #[test]
    fn confirming_the_diagnostic_panel_row_asks_for_the_panel_once() {
        let mut overlay = open_on(SettingsTab::System);
        let mut settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        assert!(!overlay.take_open_diagnostic());
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        let before = settings.clone();
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert!(!overlay.take_open_diagnostic(), "arrows only select");
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(overlay.take_open_diagnostic());
        assert!(!overlay.take_open_diagnostic(), "taken once");
        assert_eq!(settings, before, "the button edits no setting");
    }

    #[test]
    fn other_developer_rows_never_ask_for_the_panel() {
        let mut overlay = open_on(SettingsTab::System);
        let mut settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        // From the Developer Mode switch to the row before the panel.
        overlay.select_row(1);
        for _ in 0..4 {
            nav(&mut overlay, &mut settings, SettingsNav::Confirm);
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        assert!(!overlay.take_open_diagnostic());
    }

    #[test]
    fn clicking_the_diagnostic_panel_row_asks_for_the_panel() {
        let (w, h) = (1280, 720);
        let mut settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        let mut overlay = open_on(SettingsTab::System);
        // The gate is the first row of the page.
        let gate = center(SettingsOverlay::row_bounds(w, h, 0));
        assert!(click(&mut overlay, &mut settings, gate));
        assert!(!overlay.take_open_diagnostic(), "row 0 is the gate");
        assert!(!settings.developer_options, "which the press flipped off");
        settings.developer_options = true;

        // The panel row is the sixth of the page.
        let button = center(SettingsOverlay::row_bounds(w, h, 5));
        assert!(click(&mut overlay, &mut settings, button));
        assert!(overlay.take_open_diagnostic());
    }

    #[test]
    fn the_open_label_is_drawn_on_the_diagnostic_panel_row() {
        let (w, h) = (1280, 720);
        let settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        let mut overlay = open_on(SettingsTab::System);
        overlay.select_row(5);
        let mut other = buffer(w, h, Color::BLACK);
        overlay.render(
            &mut OverlayCanvas::from_slice(w, h, &mut other),
            &settings,
            &[],
        );
        let row = SettingsOverlay::row_bounds(w, h, 5);
        let accent_in_row = |pixels: &[Color]| {
            let mut n = 0;
            for y in row.y..row.y + i32::try_from(row.height).unwrap() {
                for x in row.x..row.x + i32::try_from(row.width).unwrap() {
                    let at = usize::try_from(y).unwrap() * w as usize + usize::try_from(x).unwrap();
                    n += usize::from(pixels[at] == ACCENT);
                }
            }
            n
        };
        assert!(accent_in_row(&other) > 0, "the Open text is accent blue");
    }

    #[test]
    fn reset_touches_only_the_active_tab() {
        let mut settings = PlayerSettings {
            // Audio, to be reset.
            master_volume: 10,
            bgm_volume: 20,
            se_volume: 30,
            soundfont: SoundFontChoice::File("x.sf2".to_owned()),
            // Controls and Display, to be left alone.
            pad_layout: PadLayout::Off,
            pad_opacity: 0.8,
            left_handed: true,
            scale_mode: ScaleMode::Stretch,
            hud_mode: HudMode::Detailed,
            // Not on any tab.
            shared_folder_asked: true,
            unknown: vec![("k".to_owned(), "v".to_owned())],
            ..PlayerSettings::default()
        };
        let before = settings.clone();

        let mut overlay = open_on(SettingsTab::Audio);
        nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);

        let defaults = PlayerSettings::default();
        assert_eq!(settings.master_volume, defaults.master_volume);
        assert_eq!(settings.bgm_volume, defaults.bgm_volume);
        assert_eq!(settings.se_volume, defaults.se_volume);
        assert_eq!(settings.soundfont, defaults.soundfont);
        let expected = PlayerSettings {
            master_volume: defaults.master_volume,
            bgm_volume: defaults.bgm_volume,
            se_volume: defaults.se_volume,
            soundfont: defaults.soundfont.clone(),
            ..before
        };
        assert_eq!(settings, expected);
    }

    #[test]
    fn reset_covers_every_row_of_every_tab_and_does_nothing_while_closed() {
        for tab in SettingsTab::ORDER {
            let mut settings = PlayerSettings {
                pad_layout: PadLayout::Off,
                pad_opacity: 0.9,
                pad_scale: 1.4,
                left_handed: true,
                haptics: false,
                tap_assist: !PlayerSettings::default().tap_assist,
                tap_to_walk: false,
                tap_to_interact: false,
                long_press_ms: 900,
                two_finger_cancel: false,
                scale_mode: ScaleMode::Stretch,
                filter_mode: FilterMode::Linear,
                hud_mode: HudMode::Standard,
                hud_corner: HudCorner::BottomRight,
                master_volume: 1,
                bgm_volume: 2,
                se_volume: 3,
                soundfont: SoundFontChoice::File("f.sf2".to_owned()),
                developer_options: true,
                no_clip: true,
                fast_forward_speed: 9,
                show_collision: true,
                show_event_ids: true,
                ..PlayerSettings::default()
            };
            let changed = settings.clone();
            SettingsOverlay::new().reset_current_tab(&mut settings);
            assert_eq!(settings, changed);

            open_on(tab).reset_current_tab(&mut settings);
            // Every row of the tab is back at its default: another reset changes nothing, and a
            // field on another tab keeps its edit.
            let defaults = PlayerSettings::default();
            for setting in tab.rows(true) {
                // The gate of the developer rows keeps the player's choice through a reset of
                // the tab that shows them.
                if *setting == Setting::DeveloperOptions {
                    assert!(settings.developer_options, "{tab:?}: the gate stays on");
                    continue;
                }
                let mut probe = defaults.clone();
                setting.reset(&mut probe, &settings);
                assert_eq!(probe, defaults, "{tab:?} / {setting:?}");
            }
            assert_ne!(settings, defaults, "{tab:?} must not reset the others");
        }
    }

    #[test]
    fn clicking_a_tab_header_switches_to_it() {
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();
        overlay.select_row(3);
        let layout = Layout::new(1280, 720);
        let (_, audio) = layout.tab_rects()[3].unwrap();
        assert!(click(&mut overlay, &mut settings, center(audio)));
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
        assert_eq!(overlay.selected_row(), Some(0));

        // The fifth header is the System tab, where the developer rows live.
        assert_eq!(layout.tab_rects().iter().flatten().count(), 5);
        let (tab, system) = layout.tab_rects()[4].unwrap();
        assert_eq!(tab, SettingsTab::System);
        click(&mut overlay, &mut settings, center(system));
        assert_eq!(overlay.active_tab(), Some(SettingsTab::System));
        let (tab, display) = layout.tab_rects()[2].unwrap();
        assert_eq!(tab, SettingsTab::Display);
        click(&mut overlay, &mut settings, center(display));
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Display));
    }

    #[test]
    fn clicking_close_buttons_and_the_backdrop_closes() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        for target in [
            center(layout.close_x),
            center(layout.close),
            (2, 2),
            (1277, 717),
        ] {
            let mut overlay = open_on(SettingsTab::Touch);
            assert!(click(&mut overlay, &mut settings, target), "{target:?}");
            assert!(!overlay.is_open(), "{target:?}");
        }

        // A press on the card's own padding is consumed and keeps it open.
        let mut overlay = open_on(SettingsTab::Touch);
        let blank = (layout.card.x + 1, layout.card.y + 1);
        assert!(click(&mut overlay, &mut settings, blank));
        assert!(overlay.is_open());

        // Outside the canvas is not ours.
        assert!(!overlay.handle_click(-1, 5, &mut settings, 1280, 720, &[]));
        assert!(!overlay.handle_click(5, 720, &mut settings, 1280, 720, &[]));
        assert!(overlay.is_open());

        // Closed: nothing is consumed.
        overlay.close();
        assert!(!click(&mut overlay, &mut settings, (640, 360)));
    }

    #[test]
    fn clicking_the_reset_button_resets_the_tab() {
        let layout = Layout::new(1280, 720);
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings {
            master_volume: 20,
            pad_opacity: 0.9,
            ..PlayerSettings::default()
        };
        assert!(click(&mut overlay, &mut settings, center(layout.reset)));
        assert_eq!(settings.master_volume, 100);
        assert_eq!(settings.pad_opacity, 0.9);
        assert!(overlay.is_open());
    }

    #[test]
    fn clicking_a_slider_track_sets_the_value_from_the_fraction() {
        let layout = Layout::new(1280, 720);
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(0);
        let track = layout.track(layout.control(row));
        let y = row.y + 3;

        let track_w = i32::try_from(track.width).unwrap();

        click(&mut overlay, &mut settings, (track.x, y));
        assert_eq!(settings.master_volume, 0);
        click(&mut overlay, &mut settings, (track.x + track_w / 2, y));
        assert_eq!(settings.master_volume, 50);
        click(&mut overlay, &mut settings, (track.x + track_w - 1, y));
        assert_eq!(settings.master_volume, 100);

        // The row under the press is selected; the label side of the row does not edit.
        let second = layout.row_rect(1);
        click(
            &mut overlay,
            &mut settings,
            (track.x + track_w / 4, second.y + 3),
        );
        assert_eq!(overlay.selected_row(), Some(1));
        assert_eq!(settings.bgm_volume, 25);
        click(&mut overlay, &mut settings, (second.x + 4, second.y + 3));
        assert_eq!(settings.bgm_volume, 25);
    }

    #[test]
    fn clicking_toggles_and_choice_arrows() {
        let layout = Layout::new(1280, 720);
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();

        // Anywhere on a toggle row flips it.
        let left_handed = layout.row_rect(3);
        click(&mut overlay, &mut settings, center(left_handed));
        assert!(settings.left_handed);
        click(
            &mut overlay,
            &mut settings,
            (left_handed.x + 2, left_handed.y + 2),
        );
        assert!(!settings.left_handed);

        // The arrows of a choice row.
        let layout_row = layout.row_rect(0);
        let control = layout.control(layout_row);
        let y = layout_row.y + 3;
        click(&mut overlay, &mut settings, (control.x + 2, y));
        assert_eq!(settings.pad_layout, PadLayout::Off);
        click(
            &mut overlay,
            &mut settings,
            (control.x + i32::try_from(control.width).unwrap() - 2, y),
        );
        assert_eq!(settings.pad_layout, PadLayout::Classic);
        click(&mut overlay, &mut settings, (control.x + 70, y));
        assert_eq!(settings.pad_layout, PadLayout::Off);
        // The label is not a control.
        click(&mut overlay, &mut settings, (layout_row.x + 4, y));
        assert_eq!(settings.pad_layout, PadLayout::Off);
    }

    /// Opens `tab` and presses `at`, as a finger going down.
    fn press_on(
        tab: SettingsTab,
        settings: &mut PlayerSettings,
        at: (i32, i32),
    ) -> SettingsOverlay {
        let mut overlay = open_on(tab);
        assert!(click(&mut overlay, settings, at));
        overlay
    }

    fn drag(
        overlay: &mut SettingsOverlay,
        settings: &mut PlayerSettings,
        (x, y): (i32, i32),
    ) -> bool {
        overlay.handle_drag(x, y, settings, 1280, 720)
    }

    #[test]
    fn dragging_over_a_toggle_row_never_flips_it() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(3);
        // The press flips it once; every move of the finger after it leaves it be.
        let mut overlay = press_on(SettingsTab::Controls, &mut settings, center(row));
        assert!(settings.left_handed);
        let right = row.x + i32::try_from(row.width).unwrap() - 2;
        for at in [center(row), (row.x + 2, row.y + 2), (right, row.y + 2)] {
            assert!(!drag(&mut overlay, &mut settings, at));
        }
        assert!(settings.left_handed, "a drag must not flip a toggle");

        // And with no press before it at all.
        let mut settings = PlayerSettings::default();
        let mut overlay = open_on(SettingsTab::Controls);
        for _ in 0..5 {
            drag(&mut overlay, &mut settings, center(row));
        }
        assert_eq!(settings, PlayerSettings::default());
    }

    #[test]
    fn dragging_over_a_choice_row_never_cycles_it() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(0);
        let control = layout.control(row);
        let y = row.y + 3;
        let mut overlay = open_on(SettingsTab::Controls);
        let ends = [
            (control.x + 2, y),
            (control.x + i32::try_from(control.width).unwrap() - 2, y),
            center(control),
        ];
        for at in ends {
            assert!(!drag(&mut overlay, &mut settings, at));
        }
        assert_eq!(settings.pad_layout, PlayerSettings::default().pad_layout);

        // A press on the arrow cycles once; the finger sliding over the arrows after it does not.
        assert!(click(&mut overlay, &mut settings, ends[0]));
        let cycled = settings.pad_layout;
        assert_ne!(cycled, PlayerSettings::default().pad_layout);
        for at in ends {
            drag(&mut overlay, &mut settings, at);
        }
        assert_eq!(settings.pad_layout, cycled);
    }

    #[test]
    fn dragging_over_a_slider_follows_the_pointer() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(0);
        let track = layout.track(layout.control(row));
        let track_w = i32::try_from(track.width).unwrap();
        let y = row.y + 3;
        let mut overlay = open_on(SettingsTab::Audio);

        // No press needed: the slider under the pointer is the one.
        assert!(drag(
            &mut overlay,
            &mut settings,
            (track.x + track_w / 2, y)
        ));
        assert_eq!(settings.master_volume, 50);
        assert!(drag(
            &mut overlay,
            &mut settings,
            (track.x + track_w / 4, y)
        ));
        assert_eq!(settings.master_volume, 25);
        // The selection does not move with a drag, only a press selects.
        assert_eq!(overlay.selected_row(), Some(0));
    }

    #[test]
    fn a_drag_that_began_on_a_slider_stays_on_it_and_holds_at_the_ends() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(1);
        let track = layout.track(layout.control(row));
        let track_w = i32::try_from(track.width).unwrap();
        let mut overlay = press_on(
            SettingsTab::Audio,
            &mut settings,
            (track.x + track_w / 2, row.y + 3),
        );
        assert_eq!(settings.bgm_volume, 50);

        // The finger leaves the row up and down and runs past both ends of the track.
        assert!(drag(
            &mut overlay,
            &mut settings,
            (track.x + track_w + 400, row.y - 200)
        ));
        assert_eq!(settings.bgm_volume, 100);
        assert!(drag(
            &mut overlay,
            &mut settings,
            (track.x - 400, row.y + 200)
        ));
        assert_eq!(settings.bgm_volume, 0);
        assert_eq!(settings.master_volume, 100, "the other sliders are left be");

        // Over a toggle row a slider drag still edits the slider alone.
        let mut settings = PlayerSettings::default();
        let slider = layout.row_rect(1);
        let track = layout.track(layout.control(slider));
        let mut overlay = press_on(
            SettingsTab::Controls,
            &mut settings,
            (track.x + 1, slider.y + 3),
        );
        let toggle = layout.row_rect(3);
        drag(&mut overlay, &mut settings, center(toggle));
        assert!(!settings.left_handed);
        assert_ne!(settings.pad_opacity, PlayerSettings::default().pad_opacity);
    }

    #[test]
    fn a_press_elsewhere_ends_the_slider_drag() {
        let layout = Layout::new(1280, 720);
        let mut settings = PlayerSettings::default();
        let row = layout.row_rect(0);
        let track = layout.track(layout.control(row));
        let mut overlay = press_on(SettingsTab::Audio, &mut settings, (track.x, row.y + 3));
        // A press on a tab header latches nothing: row 0 of the new tab is not dragged.
        let (_, audio) = layout.tab_rects()[3].unwrap();
        assert!(click(&mut overlay, &mut settings, center(audio)));
        let before = settings.clone();
        assert!(!drag(&mut overlay, &mut settings, (track.x + 30, 5)));
        assert_eq!(settings, before);
    }

    #[test]
    fn dragging_over_tabs_buttons_and_blanks_does_nothing() {
        let layout = Layout::new(1280, 720);
        for tab in [SettingsTab::Controls, SettingsTab::Audio] {
            let mut settings = PlayerSettings::default();
            let mut overlay = open_on(tab);
            let (_, header) = layout.tab_rects()[2].unwrap();
            let targets = [
                center(layout.close_x),
                center(layout.close),
                center(layout.reset),
                center(header),
                (layout.card.x + 1, layout.card.y + 1),
                (2, 2),
                (-5, 9000),
            ];
            for at in targets {
                assert!(!drag(&mut overlay, &mut settings, at), "{tab:?} {at:?}");
            }
            assert_eq!(settings, PlayerSettings::default(), "{tab:?}");
            assert_eq!(
                overlay.active_tab(),
                Some(tab),
                "a drag never switches tabs"
            );
            assert!(overlay.is_open(), "a drag never closes the modal");
        }

        // A closed modal takes no drag.
        let mut settings = PlayerSettings::default();
        let mut overlay = SettingsOverlay::new();
        assert!(!drag(&mut overlay, &mut settings, (640, 360)));
    }

    #[test]
    fn the_modal_scales_from_a_240_pixel_baseline() {
        // A high-density phone gets 4 where the HUD's 480 baseline gave 2.
        assert_eq!(ui_scale(1060, 2376), 2);
        assert_eq!(modal_scale(1060, 2376), 4);
        assert!(Layout::new(1060, 2376).scale >= 4);
        assert_eq!(Layout::new(2376, 1060).scale, 4);
        assert_eq!(modal_scale(1080, 1920), 4);
        assert_eq!(modal_scale(1280, 720), 3);
        assert_eq!(modal_scale(3840, 2160), 9);
        // Never so large that the card outgrows the window, and never below 1.
        assert_eq!(modal_scale(4000, 400), 1);
        assert_eq!(modal_scale(4000, 500), 2);
        assert_eq!(modal_scale(4000, 1000), 4);
        assert_eq!(modal_scale(0, 0), 1);
        assert_eq!(modal_scale(100, 100), 1);
        // A window too narrow for the larger scale takes the largest that holds the rows.
        assert_eq!(Layout::new(640, 480).scale, 1);
    }

    #[test]
    fn rows_are_comfortable_touch_targets() {
        const { assert!(ROW_H >= 18) };
        let layout = Layout::new(1060, 2376);
        for index in 0..5 {
            assert!(layout.row_rect(index).height >= layout.m(16));
        }
    }

    const PHONES: [(u32, u32); 6] = [
        (1060, 2376),
        (2376, 1060),
        (720, 1280),
        (1080, 1920),
        (1600, 2560),
        (2400, 1080),
    ];

    fn inside(outer: HudBounds, inner: HudBounds) -> bool {
        let (right, bottom) = (
            i64::from(inner.x) + i64::from(inner.width),
            i64::from(inner.y) + i64::from(inner.height),
        );
        inner.x >= outer.x
            && inner.y >= outer.y
            && right <= i64::from(outer.x) + i64::from(outer.width)
            && bottom <= i64::from(outer.y) + i64::from(outer.height)
    }

    #[test]
    fn the_card_and_everything_on_it_fit_the_window_at_every_size() {
        let sizes = SIZES.into_iter().chain(PHONES).chain([(1920, 1080)]);
        for (w, h) in sizes {
            let layout = Layout::new(w, h);
            let window = HudBounds {
                x: 0,
                y: 0,
                width: w,
                height: h,
            };
            assert!(
                inside(window, layout.card),
                "{w}x{h} card {:?}",
                layout.card
            );
            let mut parts = vec![layout.close_x, layout.reset, layout.close];
            parts.extend(layout.tab_rects().into_iter().flatten().map(|(_, b)| b));
            parts.extend((0..5).map(|i| layout.row_rect(i)));
            for part in parts {
                assert!(
                    inside(layout.card, part),
                    "{w}x{h} {part:?} leaves the card"
                );
            }
        }
    }

    #[test]
    fn labels_never_run_into_their_controls() {
        for (w, h) in SIZES.into_iter().chain(PHONES) {
            let layout = Layout::new(w, h);
            // The 320 x 240 window is smaller than any card that holds a one-line row.
            if !layout.stacked && layout.card.width < layout.m(WIDE_MIN) {
                continue;
            }
            for tab in SettingsTab::ORDER {
                for (index, setting) in tab.rows(true).iter().copied().enumerate() {
                    let row = layout.row_rect(index);
                    let label = layout.label(row);
                    let control = layout.control(row);
                    let ink = i64::from(text_width(setting.label(), layout.scale))
                        + i64::from(layout.m(4));
                    if layout.stacked {
                        assert!(
                            inside(
                                label,
                                HudBounds {
                                    width: u32::try_from(ink).unwrap(),
                                    height: 1,
                                    ..label
                                }
                            ),
                            "{w}x{h} {tab:?} {index}"
                        );
                        assert!(
                            i64::from(control.y) >= i64::from(label.y) + i64::from(label.height)
                        );
                    } else {
                        assert!(
                            i64::from(row.x) + ink <= i64::from(control.x),
                            "{w}x{h} {tab:?} row {index} label runs into its control"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn narrow_phones_get_stacked_rows_and_wrapped_tabs() {
        let portrait = Layout::new(1060, 2376);
        assert!(portrait.stacked);
        assert_eq!(portrait.scale, 4);
        let tabs: Vec<_> = portrait.tab_rects().into_iter().flatten().collect();
        assert_eq!(tabs.len(), 5);
        let lines = tabs
            .iter()
            .map(|(_, b)| b.y)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(lines.len(), 2, "the pills wrap onto a second line");

        // A wide window keeps one line per row and one for the tabs.
        let landscape = Layout::new(2376, 1060);
        assert!(!landscape.stacked);
        let tabs = landscape.tab_rects().into_iter().flatten();
        let lines = tabs
            .map(|(_, b)| b.y)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn stacked_rows_press_on_the_lower_line_and_select_on_the_upper() {
        let (w, h) = (1060, 2376);
        let layout = Layout::new(w, h);
        assert!(layout.stacked);
        let press =
            |overlay: &mut SettingsOverlay, settings: &mut PlayerSettings, at: (i32, i32)| {
                overlay.handle_click(at.0, at.1, settings, w, h, &[])
            };

        // Choice: the lower line holds the arrows; the label line only selects.
        let mut settings = PlayerSettings::default();
        let mut overlay = open_on(SettingsTab::Controls);
        let row = layout.row_rect(0);
        let control = layout.control(row);
        press(&mut overlay, &mut settings, (control.x + 2, row.y + 2));
        assert_eq!(settings.pad_layout, PlayerSettings::default().pad_layout);
        press(&mut overlay, &mut settings, (control.x + 2, control.y + 2));
        assert_eq!(settings.pad_layout, PadLayout::Off);
        let right = control.x + i32::try_from(control.width).unwrap() - 2;
        press(&mut overlay, &mut settings, (right, control.y + 2));
        assert_eq!(settings.pad_layout, PadLayout::Classic);

        // Toggle: anywhere on the row.
        press(&mut overlay, &mut settings, center(layout.row_rect(3)));
        assert!(settings.left_handed);

        // Slider: the label line sets nothing, the track on the lower line does, and a drag
        // follows the finger across the whole card width.
        let slider = layout.row_rect(1);
        let track = layout.track(layout.control(slider));
        let track_w = i32::try_from(track.width).unwrap();
        let before = settings.pad_opacity;
        press(
            &mut overlay,
            &mut settings,
            (track.x + track_w - 1, slider.y + 2),
        );
        assert_eq!(settings.pad_opacity, before);
        press(
            &mut overlay,
            &mut settings,
            (track.x + track_w - 1, track.y + 2),
        );
        assert_eq!(settings.pad_opacity, 1.0);
        assert!(overlay.handle_drag(track.x, track.y + 2, &mut settings, w, h));
        assert_eq!(settings.pad_opacity, 0.1, "the lowest opacity");
        assert!(
            i64::from(track.width) > i64::from(layout.m(TRACK_W)),
            "the stacked track is longer"
        );
    }

    #[test]
    fn the_wide_footer_holds_reset_launcher_and_close_apart_in_that_order() {
        for (w, h) in SIZES {
            let layout = Layout::new(w, h);
            if layout.stacked {
                continue;
            }
            let end = |b: HudBounds| i64::from(b.x) + i64::from(b.width);
            assert!(
                end(layout.reset) <= i64::from(layout.launcher.x),
                "{w}x{h} reset runs into the launcher button"
            );
            assert!(
                end(layout.launcher) <= i64::from(layout.close.x),
                "{w}x{h} launcher runs into the close button"
            );
            assert!(inside(layout.card, layout.launcher), "{w}x{h}");
            assert_eq!(layout.reset.y, layout.launcher.y);
            assert_eq!(layout.launcher.y, layout.close.y);
        }
    }

    #[test]
    fn clicking_return_to_launcher_closes_the_modal_and_asks_once() {
        for (w, h) in SIZES.into_iter().chain(PHONES) {
            let layout = Layout::new(w, h);
            let mut settings = PlayerSettings::default();
            let mut overlay = open_on(SettingsTab::Display);
            assert!(!overlay.take_return_to_launcher());
            let (x, y) = center(layout.launcher);
            assert!(
                overlay.handle_click(x, y, &mut settings, w, h, &[]),
                "{w}x{h}"
            );
            assert!(!overlay.is_open(), "{w}x{h}");
            assert!(overlay.take_return_to_launcher(), "{w}x{h}");
            assert!(!overlay.take_return_to_launcher(), "{w}x{h}");
            assert_eq!(settings, PlayerSettings::default());
        }
    }

    #[test]
    fn the_other_footer_buttons_never_ask_to_return() {
        let (w, h) = (1060, 2376);
        let layout = Layout::new(w, h);
        let mut settings = PlayerSettings::default();
        for button in [layout.reset, layout.close, layout.close_x] {
            let mut overlay = open_on(SettingsTab::Audio);
            let (x, y) = center(button);
            overlay.handle_click(x, y, &mut settings, w, h, &[]);
            assert!(!overlay.take_return_to_launcher());
        }
    }

    #[test]
    fn the_keyboard_never_asks_to_return() {
        let mut overlay = open_on(SettingsTab::Controls);
        let mut settings = PlayerSettings::default();
        for input in [
            SettingsNav::Confirm,
            SettingsNav::Back,
            SettingsNav::ResetDefaults,
        ] {
            nav(&mut overlay, &mut settings, input);
        }
        assert!(!overlay.take_return_to_launcher());
    }

    #[test]
    fn reset_tab_puts_back_the_rows_only_the_slint_modal_shows() {
        let mut settings = PlayerSettings {
            pad_confirm_cancel_swap: true,
            fast_forward_latch: true,
            ..PlayerSettings::default()
        };
        open_on(SettingsTab::Audio).reset_current_tab(&mut settings);
        assert!(settings.pad_confirm_cancel_swap && settings.fast_forward_latch);
        open_on(SettingsTab::Controls).reset_current_tab(&mut settings);
        assert!(!settings.pad_confirm_cancel_swap);
        assert!(settings.fast_forward_latch);
        open_on(SettingsTab::System).reset_current_tab(&mut settings);
        assert!(!settings.fast_forward_latch);
    }

    #[test]
    fn reset_tab_on_the_display_tab_puts_the_ui_scale_back_to_one() {
        assert!(SettingsTab::Display.rows(false).contains(&Setting::UiScale));
        let mut settings = PlayerSettings {
            ui_scale: 1.25,
            ..PlayerSettings::default()
        };
        open_on(SettingsTab::Display).reset_current_tab(&mut settings);
        assert!((settings.ui_scale - 1.0).abs() < f32::EPSILON);
        // Another tab's reset leaves the scale alone.
        settings.ui_scale = 1.25;
        open_on(SettingsTab::Audio).reset_current_tab(&mut settings);
        assert!((settings.ui_scale - 1.25).abs() < f32::EPSILON);
    }

    #[test]
    fn the_extend_map_row_toggles_on_the_display_tab_and_resets() {
        let (w, h) = (1060, 2376);
        let layout = Layout::new(w, h);
        let row = layout.row_rect(2);
        assert_eq!(SettingsTab::Display.rows(false)[2], Setting::ExtendMap);
        let mut settings = PlayerSettings::default();
        let mut overlay = open_on(SettingsTab::Display);
        let (x, y) = center(row);
        overlay.handle_click(x, y, &mut settings, w, h, &[]);
        assert!(settings.extend_map);
        overlay.reset_current_tab(&mut settings);
        assert!(!settings.extend_map);
    }

    #[test]
    fn no_bracketed_labels_remain() {
        for label in [
            RESET_LABEL,
            RETURN_TO_LAUNCHER_LABEL,
            CLOSE_LABEL,
            OPEN_LABEL,
            DIAGNOSTIC_PANEL_LABEL,
        ] {
            assert!(!label.contains(['[', ']']), "{label}");
        }
    }

    #[test]
    fn stacked_footer_buttons_are_full_width_and_apart() {
        let layout = Layout::new(1060, 2376);
        assert!(layout.stacked);
        assert_eq!(layout.reset.width, layout.close.width);
        assert_eq!(layout.reset.width, layout.launcher.width);
        let below = |upper: HudBounds, lower: HudBounds| {
            lower.y >= upper.y + i32::try_from(upper.height).unwrap()
        };
        assert!(below(layout.reset, layout.launcher));
        assert!(below(layout.launcher, layout.close));
        let mut settings = PlayerSettings {
            master_volume: 20,
            ..PlayerSettings::default()
        };
        let mut overlay = open_on(SettingsTab::Audio);
        assert!(overlay.handle_click(
            center(layout.reset).0,
            center(layout.reset).1,
            &mut settings,
            1060,
            2376,
            &[]
        ));
        assert_eq!(settings.master_volume, 100);
        assert!(overlay.is_open());
        overlay.handle_click(
            center(layout.close).0,
            center(layout.close).1,
            &mut settings,
            1060,
            2376,
            &[],
        );
        assert!(!overlay.is_open());
    }

    #[test]
    fn the_stacked_modal_draws_on_a_phone() {
        let (w, h) = (1060, 2376);
        let settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        for tab in SettingsTab::ORDER {
            let mut pixels = buffer(w, h, Color::rgb(40, 60, 80));
            let before = pixels.clone();
            open_on(tab).render(
                &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                &settings,
                &[],
            );
            assert!(pixels != before, "{tab:?}");
        }
    }

    fn rendered(w: u32, h: u32, back: Color) -> (Vec<Color>, Layout) {
        let mut pixels = buffer(w, h, back);
        open_on(SettingsTab::Controls).render(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &PlayerSettings::default(),
            &[],
        );
        (pixels, Layout::new(w, h))
    }

    fn at(pixels: &[Color], w: u32, x: i32, y: i32) -> Color {
        pixels[usize::try_from(y).unwrap() * w as usize + usize::try_from(x).unwrap()]
    }

    fn brightness(color: Color) -> u32 {
        u32::from(color.r) + u32::from(color.g) + u32::from(color.b)
    }

    #[test]
    fn the_card_casts_a_shadow_that_fades_with_distance() {
        let (w, h) = (1280, 720);
        let (pixels, layout) = rendered(w, h, Color::WHITE);
        let card = layout.card;
        let mid = card.y + i32::try_from(card.height / 2).unwrap();
        let near = brightness(at(&pixels, w, card.x - 2, mid));
        let farther = brightness(at(
            &pixels,
            w,
            card.x - i32::try_from(layout.m(10)).unwrap(),
            mid,
        ));
        let outside = brightness(at(&pixels, w, 2, mid));
        assert!(near < farther, "{near} {farther}");
        assert!(farther < outside, "{farther} {outside}");
    }

    #[test]
    fn the_card_deepens_from_top_to_bottom() {
        let (w, h) = (1280, 720);
        let (pixels, layout) = rendered(w, h, Color::BLACK);
        let card = layout.card;
        let x = card.x + i32::try_from(layout.m(2)).unwrap();
        let top = at(
            &pixels,
            w,
            x,
            card.y + i32::try_from(card.height / 5).unwrap(),
        );
        let bottom = at(
            &pixels,
            w,
            x,
            card.y + i32::try_from(card.height * 4 / 5).unwrap(),
        );
        assert!(brightness(top) > brightness(bottom), "{top:?} {bottom:?}");
    }

    #[test]
    fn the_active_tab_is_a_sky_gradient() {
        let (w, h) = (1280, 720);
        let (pixels, layout) = rendered(w, h, Color::BLACK);
        let (_, tab) = layout.tab_rects()[0].unwrap();
        let x = tab.x + i32::try_from(layout.m(2)).unwrap();
        let top = at(&pixels, w, x, tab.y + i32::try_from(layout.m(4)).unwrap());
        let bottom = at(&pixels, w, x, tab.y + i32::try_from(layout.m(12)).unwrap());
        assert!(top.r > bottom.r && top.g > bottom.g, "{top:?} {bottom:?}");
        assert!(top.b > 200 && bottom.b > 200, "still sky blue");
    }

    #[test]
    fn the_footer_buttons_carry_their_icons() {
        let (w, h) = (1280, 720);
        let (with_icons, layout) = rendered(w, h, Color::BLACK);
        assert!(!layout.stacked);
        for button in [layout.reset, layout.launcher, layout.close] {
            // Left of the label sits the icon: bright pixels where a plain button has none.
            let left = button.x + i32::try_from(layout.m(4)).unwrap();
            let right = left + i32::try_from(layout.m(FOOTER_ICON)).unwrap();
            let lit = (button.y..button.y + i32::try_from(button.height).unwrap())
                .flat_map(|y| (left..right).map(move |x| (x, y)))
                .filter(|&(x, y)| brightness(at(&with_icons, w, x, y)) > 600)
                .count();
            assert!(lit > 10, "{button:?} has no icon");
        }
    }

    #[test]
    fn a_cramped_footer_drops_the_icons_and_keeps_the_labels_apart() {
        let layout = Layout::new(320, 240);
        assert!(!layout.stacked);
        let widest = text_width(RETURN_TO_LAUNCHER_LABEL, layout.scale) + layout.m(8);
        assert_eq!(layout.launcher.width, widest, "no icon slot");
    }

    #[test]
    fn the_choice_arrows_are_vector_chevrons() {
        let (w, h) = (1280, 720);
        let settings = PlayerSettings::default();
        let mut overlay = open_on(SettingsTab::Display);
        overlay.select_row(0);
        let mut pixels = buffer(w, h, Color::BLACK);
        overlay.render(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            &settings,
            &[],
        );
        let layout = Layout::new(w, h);
        let rows = SettingsTab::Display.rows(false);
        let index = rows
            .iter()
            .position(|row| row.kind() == Kind::Choice)
            .expect("the Display tab has a choice row");
        let control = layout.control(layout.row_rect(index));
        let accent_near = |cx: i32| {
            let reach = i32::try_from(layout.m(5)).unwrap();
            let cy = control.y + i32::try_from(control.height / 2).unwrap();
            (cy - reach..=cy + reach)
                .flat_map(|y| (cx - reach..=cx + reach).map(move |x| (x, y)))
                .filter(|&(x, y)| at(&pixels, w, x, y).b > 150)
                .count()
        };
        let arrow = i32::try_from(layout.m(ARROW_W)).unwrap();
        assert!(accent_near(control.x + arrow / 2) > 4);
        assert!(accent_near(control.x + i32::try_from(control.width).unwrap() - arrow / 2) > 4);
    }

    #[test]
    fn row_bounds_are_the_rows_the_modal_hit_tests() {
        let (w, h) = (1280, 720);
        let layout = Layout::new(w, h);
        for index in 0..5 {
            let bounds = SettingsOverlay::row_bounds(w, h, index);
            assert!(inside(layout.card, bounds));
            assert_eq!(bounds, layout.row_rect(index));
        }
    }

    #[test]
    fn closed_render_writes_nothing() {
        for (w, h) in SIZES {
            let grey = Color::rgb(90, 90, 90);
            let mut pixels = buffer(w, h, grey);
            let before = pixels.clone();
            SettingsOverlay::new().render(
                &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                &PlayerSettings::default(),
                &[],
            );
            assert!(pixels == before, "{w}x{h} was written while closed");
        }
    }

    #[test]
    fn open_render_draws_and_survives_every_size_tab_and_gate() {
        let fonts = vec!["a-very-long-soundfont-file-name.sf2".to_owned()];
        for (w, h) in SIZES {
            for unlocked in [false, true] {
                for tab in SettingsTab::ORDER {
                    let mut settings = PlayerSettings {
                        developer_options: unlocked,
                        soundfont: SoundFontChoice::File(fonts[0].clone()),
                        ..PlayerSettings::default()
                    };
                    let mut overlay = open_on(tab);
                    overlay.select_row(99);
                    let mut pixels = buffer(w, h, Color::rgb(40, 60, 80));
                    let before = pixels.clone();
                    overlay.render(
                        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                        &settings,
                        &fonts,
                    );
                    assert!(pixels != before, "{w}x{h} {tab:?} drew nothing");
                    // The backdrop dims the whole window, the card its middle.
                    assert!(pixels.first().unwrap().r < 40, "{w}x{h}");
                    // And every input stays in range at this size.
                    settings.developer_options = unlocked;
                    for nav_input in [SettingsNav::Down, SettingsNav::Right] {
                        overlay.handle_nav(nav_input, &mut settings, &fonts);
                    }
                    overlay.handle_click(w as i32 / 2, h as i32 / 2, &mut settings, w, h, &fonts);
                }
            }
        }
    }

    #[test]
    fn render_tolerates_degenerate_canvases() {
        let overlay = open_on(SettingsTab::Controls);
        let settings = PlayerSettings::default();
        overlay.render(
            &mut OverlayCanvas::from_slice(0, 0, &mut []),
            &settings,
            &[],
        );
        overlay.render(
            &mut OverlayCanvas::from_slice(5, 5, &mut []),
            &settings,
            &[],
        );
        let mut short = buffer(640, 10, Color::BLACK);
        overlay.render(
            &mut OverlayCanvas::from_slice(640, 480, &mut short),
            &settings,
            &[],
        );
        let mut overlay = overlay;
        let mut settings = settings;
        assert!(overlay.handle_click(1, 1, &mut settings, 5, 5, &[]));
    }

    #[test]
    fn the_card_stays_inside_the_window_from_vga_up() {
        for (w, h) in SIZES.into_iter().filter(|&(w, _)| w >= 640) {
            let card = Layout::new(w, h).card;
            let right = i64::from(card.x) + i64::from(card.width);
            let bottom = i64::from(card.y) + i64::from(card.height);
            assert!(card.x >= 0 && card.y >= 0, "{w}x{h}");
            assert!(right <= i64::from(w) && bottom <= i64::from(h), "{w}x{h}");
            // Centered.
            assert_eq!(card.x, i32::try_from((w - card.width) / 2).unwrap());
        }
    }

    #[test]
    fn open_modal_shows_the_toggle_slider_and_choice_texts() {
        let settings = PlayerSettings {
            master_volume: 60,
            ..PlayerSettings::default()
        };
        assert_eq!(Setting::MasterVolume.slider_text(&settings), "60%");
        assert_eq!(Setting::PadOpacity.slider_text(&settings), "50%");
        assert_eq!(Setting::PadScale.slider_text(&settings), "1.00x");
        assert_eq!(Setting::LongPress.slider_text(&settings), "500ms");
        assert_eq!(Setting::FastForward.slider_text(&settings), "3x");
        assert_eq!(Setting::ScaleMode.choice_text(&settings), "Aspect Fit");
        assert_eq!(Setting::SoundFont.choice_text(&settings), "Built-in");
        let long = PlayerSettings {
            soundfont: SoundFontChoice::File("GeneralUser-GS-v1.471.sf2".to_owned()),
            ..PlayerSettings::default()
        };
        assert_eq!(Setting::SoundFont.choice_text(&long), "GeneralUser..");
        assert_eq!(
            Setting::SoundFont.choice_text(&long).chars().count(),
            CHOICE_CHARS
        );
    }

    #[test]
    fn gear_sits_in_the_top_right_corner_and_is_hit_testable() {
        for (w, h) in SIZES {
            let gear = SettingsOverlay::gear_bounds(w, h);
            let scale = ui_scale(w, h);
            assert_eq!(gear.width, GEAR_W * scale);
            assert_eq!(gear.height, GEAR_H * scale);
            assert_eq!(gear.y, i32::try_from(GEAR_MARGIN * scale).unwrap());
            let right_gap = i64::from(w) - i64::from(gear.x) - i64::from(gear.width);
            assert_eq!(right_gap, i64::from(GEAR_MARGIN * scale), "{w}x{h}");

            let (cx, cy) = center(gear);
            assert!(SettingsOverlay::hit_test_gear(cx, cy, w, h));
            assert!(SettingsOverlay::hit_test_gear(gear.x, gear.y, w, h));
            assert!(!SettingsOverlay::hit_test_gear(gear.x - 1, cy, w, h));
            assert!(!SettingsOverlay::hit_test_gear(cx, gear.y - 1, w, h));
            let past = gear.x + i32::try_from(gear.width).unwrap();
            assert!(!SettingsOverlay::hit_test_gear(past, cy, w, h));
            assert!(!SettingsOverlay::hit_test_gear(5, 5, w, h));
        }
    }

    #[test]
    fn gear_draws_only_while_the_modal_is_closed() {
        let (w, h) = (1280, 720);
        let back = Color::rgb(30, 30, 30);
        let mut pixels = buffer(w, h, back);
        SettingsOverlay::new().render_gear(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            HudCorner::TopRight,
            false,
        );
        let gear = SettingsOverlay::gear_bounds(w, h);
        let touched: Vec<usize> = pixels
            .iter()
            .enumerate()
            .filter(|(_, pixel)| **pixel != back)
            .map(|(index, _)| index)
            .collect();
        assert!(!touched.is_empty());
        for index in touched {
            let (x, y) = (index % w as usize, index / w as usize);
            assert!(
                contains(gear, i32::try_from(x).unwrap(), i32::try_from(y).unwrap()),
                "({x}, {y}) is outside the gear"
            );
        }

        let mut pixels = buffer(w, h, back);
        let before = pixels.clone();
        open_on(SettingsTab::Touch).render_gear(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            HudCorner::TopRight,
            false,
        );
        assert!(pixels == before);
    }

    #[test]
    fn gear_moves_to_the_top_left_only_for_an_active_top_right_hud() {
        for (w, h) in SIZES {
            let scale = ui_scale(w, h);
            let default = SettingsOverlay::gear_bounds(w, h);
            for corner in [
                HudCorner::TopLeft,
                HudCorner::TopRight,
                HudCorner::BottomLeft,
                HudCorner::BottomRight,
            ] {
                for active in [false, true] {
                    let gear = SettingsOverlay::gear_bounds_avoiding(w, h, corner, active);
                    if active && corner == HudCorner::TopRight {
                        assert_eq!(gear.x, i32::try_from(GEAR_MARGIN * scale).unwrap());
                        assert_eq!(gear.y, default.y);
                        assert_eq!((gear.width, gear.height), (default.width, default.height));
                    } else {
                        assert_eq!(gear, default, "{corner:?} active={active} {w}x{h}");
                    }
                }
            }
        }
    }

    #[test]
    fn avoiding_gear_never_overlaps_the_hud_badge() {
        use wolf_render::overlay::{HudStats, hud_bounds};
        let stats = HudStats::default();
        for (w, h) in SIZES {
            for mode in [HudMode::Minimal, HudMode::Standard, HudMode::Detailed] {
                let hud = hud_bounds(w, h, mode, HudCorner::TopRight, &stats).unwrap();
                let gear = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
                let hud_right = hud.x + i32::try_from(hud.width).unwrap();
                let gear_right = gear.x + i32::try_from(gear.width).unwrap();
                assert!(
                    gear_right <= hud.x || hud_right <= gear.x,
                    "{mode:?} {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn avoiding_gear_hit_test_follows_its_corner() {
        let (w, h) = (1280, 720);
        let left = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
        let (cx, cy) = center(left);
        assert!(SettingsOverlay::hit_test_gear_avoiding(
            cx,
            cy,
            w,
            h,
            HudCorner::TopRight,
            true
        ));
        assert!(!SettingsOverlay::hit_test_gear(cx, cy, w, h));
        let right = SettingsOverlay::gear_bounds(w, h);
        let (rx, ry) = center(right);
        assert!(!SettingsOverlay::hit_test_gear_avoiding(
            rx,
            ry,
            w,
            h,
            HudCorner::TopRight,
            true
        ));
        assert!(SettingsOverlay::hit_test_gear_avoiding(
            rx,
            ry,
            w,
            h,
            HudCorner::TopRight,
            false
        ));
    }

    #[test]
    fn gear_draws_inside_the_avoiding_bounds() {
        let (w, h) = (1280, 720);
        let back = Color::rgb(30, 30, 30);
        let mut pixels = buffer(w, h, back);
        SettingsOverlay::new().render_gear(
            &mut OverlayCanvas::from_slice(w, h, &mut pixels),
            HudCorner::TopRight,
            true,
        );
        let gear = SettingsOverlay::gear_bounds_avoiding(w, h, HudCorner::TopRight, true);
        let mut touched = 0;
        for (index, pixel) in pixels.iter().enumerate() {
            if *pixel != back {
                touched += 1;
                let (x, y) = (index % w as usize, index / w as usize);
                assert!(contains(
                    gear,
                    i32::try_from(x).unwrap(),
                    i32::try_from(y).unwrap()
                ));
            }
        }
        assert!(touched > 0);
    }
}
