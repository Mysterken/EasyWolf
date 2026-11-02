// crates/wolf-host/src/settings_overlay.rs
//! The in-game settings modal: a tabbed card drawn over the game into an
//! [`OverlayCanvas`] that edits a [`PlayerSettings`].
//!
//! The overlay owns no settings of its own, only which tab and row are showing. Keyboard and
//! gamepad input arrives as [`SettingsNav`]; mouse and touch input arrives as window pixels and is
//! hit-tested against the same [`Layout`] the drawing uses, so what is drawn is what is clickable.
//! A closed overlay draws and allocates nothing.

use wolf_render::Color;
use wolf_render::overlay::{HudBounds, OverlayCanvas, text_width, ui_scale};

use crate::settings::{
    FilterMode, HudCorner, HudMode, PadLayout, PlayerSettings, ScaleMode, SoundFontChoice,
    is_plain_file_name,
};

/// Width of one glyph of the overlay font, in glyph pixels.
const GLYPH: u32 = 8;

const BACKDROP: Color = Color::rgba(0, 0, 0, 140);
const CARD: Color = Color::rgba(20, 24, 34, 245);
const ACCENT: Color = Color::rgb(0x38, 0xBD, 0xF8);
const ON_ACCENT: Color = Color::rgb(0x0B, 0x12, 0x20);
const TEXT: Color = Color::rgb(0xE2, 0xE8, 0xF0);
const TEXT_DIM: Color = Color::rgb(0x94, 0xA3, 0xB8);
const SWITCH_ON: Color = Color::rgb(0x4A, 0xDE, 0x80);
const SWITCH_OFF: Color = Color::rgb(0x64, 0x74, 0x8B);
const ROW_HIGHLIGHT: Color = Color::rgba(255, 255, 255, 20);
const PILL: Color = Color::rgba(255, 255, 255, 18);
const BUTTON: Color = Color::rgba(255, 255, 255, 24);
const TRACK: Color = Color::rgba(255, 255, 255, 40);
const GEAR_BACKGROUND: Color = Color::rgba(16, 24, 36, 180);

const RESET_LABEL: &str = "[Reset Tab to Defaults]";
const CLOSE_LABEL: &str = "[Close]";
const CLOSE_X_LABEL: &str = "[X]";
const GEAR_LABEL: &str = "[=]";

/// Rows every tab reserves room for, so the card keeps its size from tab to tab.
const MAX_ROWS: u32 = 5;
/// The longest choice text the control column holds, in glyphs.
const CHOICE_CHARS: usize = 13;

// Layout metrics in units of `ui_scale` pixels.
const CARD_H: u32 = 160;
const PAD: u32 = 8;
const HEADER_H: u32 = 16;
const TABS_H: u32 = 14;
const ROW_H: u32 = 16;
const FOOTER_H: u32 = 16;
const CTRL_W: u32 = 140;
const TRACK_W: u32 = 80;
const ARROW_W: u32 = 16;
const GEAR_W: u32 = 40;
const GEAR_H: u32 = 24;
const GEAR_MARGIN: u32 = 12;

/// A page of the settings modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Controls,
    Touch,
    Display,
    Audio,
    Developer,
}

impl SettingsTab {
    /// Every tab in header order.
    const ORDER: [Self; 5] = [
        Self::Controls,
        Self::Touch,
        Self::Display,
        Self::Audio,
        Self::Developer,
    ];

    /// The tab's header text.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Controls => "Controls",
            Self::Touch => "Touch",
            Self::Display => "Display",
            Self::Audio => "Audio",
            Self::Developer => "Developer",
        }
    }

    /// The tab after this one, wrapping around; `Developer` is skipped while it is locked.
    pub fn next(&self, developer_unlocked: bool) -> Self {
        self.step(developer_unlocked, true)
    }

    /// The tab before this one, wrapping around; `Developer` is skipped while it is locked.
    pub fn prev(&self, developer_unlocked: bool) -> Self {
        self.step(developer_unlocked, false)
    }

    fn step(&self, developer_unlocked: bool, forward: bool) -> Self {
        let len = Self::ORDER.len();
        let mut index = Self::ORDER.iter().position(|tab| tab == self).unwrap_or(0);
        // At most one full turn: `Controls` is always visible.
        for _ in 0..len {
            index = if forward {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            };
            let tab = Self::ORDER.get(index).copied().unwrap_or_default();
            if developer_unlocked || tab != Self::Developer {
                return tab;
            }
        }
        Self::Controls
    }

    /// How many setting rows the tab lists. A locked `Developer` tab lists its gate alone.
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
                Setting::DiagnosticHud,
                Setting::HudCorner,
            ],
            Self::Audio => &[
                Setting::MasterVolume,
                Setting::BgmVolume,
                Setting::SeVolume,
                Setting::SoundFont,
            ],
            Self::Developer if developer_unlocked => &[
                Setting::DeveloperOptions,
                Setting::NoClip,
                Setting::FastForward,
                Setting::ShowCollision,
                Setting::ShowEventIds,
            ],
            Self::Developer => &[Setting::DeveloperOptions],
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
}

/// One editable row of the modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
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
            | Self::DeveloperOptions
            | Self::NoClip
            | Self::ShowCollision
            | Self::ShowEventIds => Kind::Toggle,
            Self::PadLayout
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
            | Self::FastForward => Kind::Slider,
        }
    }

    fn label(self) -> &'static str {
        match self {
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
            Self::DiagnosticHud => "Diagnostic HUD",
            Self::HudCorner => "HUD Corner",
            Self::MasterVolume => "Master Volume",
            Self::BgmVolume => "BGM Volume",
            Self::SeVolume => "SE Volume",
            Self::SoundFont => "SoundFont",
            Self::DeveloperOptions => "Developer Options",
            Self::NoClip => "No-Clip Mode",
            Self::FastForward => "Fast-Forward Speed",
            Self::ShowCollision => "Show Collision",
            Self::ShowEventIds => "Show Event IDs",
        }
    }

    /// The flag a toggle row edits.
    fn flag(self, settings: &mut PlayerSettings) -> Option<&mut bool> {
        Some(match self {
            Self::LeftHanded => &mut settings.left_handed,
            Self::Haptics => &mut settings.haptics,
            Self::TapAssist => &mut settings.tap_assist,
            Self::TapToWalk => &mut settings.tap_to_walk,
            Self::TapToInteract => &mut settings.tap_to_interact,
            Self::TwoFingerCancel => &mut settings.two_finger_cancel,
            Self::DeveloperOptions => &mut settings.developer_options,
            Self::NoClip => &mut settings.no_clip,
            Self::ShowCollision => &mut settings.show_collision,
            Self::ShowEventIds => &mut settings.show_event_ids,
            _ => return None,
        })
    }

    fn flag_value(self, settings: &PlayerSettings) -> bool {
        match self {
            Self::LeftHanded => settings.left_handed,
            Self::Haptics => settings.haptics,
            Self::TapAssist => settings.tap_assist,
            Self::TapToWalk => settings.tap_to_walk,
            Self::TapToInteract => settings.tap_to_interact,
            Self::TwoFingerCancel => settings.two_finger_cancel,
            Self::DeveloperOptions => settings.developer_options,
            Self::NoClip => settings.no_clip,
            Self::ShowCollision => settings.show_collision,
            Self::ShowEventIds => settings.show_event_ids,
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
            _ => return None,
        };
        Some(SliderSpec { min, step, steps })
    }

    /// The slider's current value in its spec's units.
    fn units(self, settings: &PlayerSettings) -> f32 {
        match self {
            Self::PadOpacity => settings.pad_opacity * 100.0,
            Self::PadScale => settings.pad_scale * 100.0,
            Self::LongPress => exact(settings.long_press_ms),
            Self::MasterVolume => exact(settings.master_volume),
            Self::BgmVolume => exact(settings.bgm_volume),
            Self::SeVolume => exact(settings.se_volume),
            Self::FastForward => exact(settings.fast_forward_speed),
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

    fn set_slider_index(self, settings: &mut PlayerSettings, index: u16) {
        let Some(spec) = self.slider() else { return };
        let units = spec.unit(index);
        let whole = u32::from(units);
        let fraction = f32::from(units) / 100.0;
        match self {
            Self::PadOpacity => settings.pad_opacity = fraction,
            Self::PadScale => settings.pad_scale = fraction,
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
            Kind::Slider => {}
        }
    }

    fn cycle_choice(self, settings: &mut PlayerSettings, soundfonts: &[String], forward: bool) {
        match self {
            Self::PadLayout => {
                settings.pad_layout = cycle(
                    settings.pad_layout,
                    &[PadLayout::Classic, PadLayout::Minimal, PadLayout::Off],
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
                    &[FilterMode::Nearest, FilterMode::Linear],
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
        }
    }

    /// The text a choice row shows between its arrows.
    fn choice_text(self, settings: &PlayerSettings) -> String {
        let text = match self {
            Self::PadLayout => match settings.pad_layout {
                PadLayout::Classic => "Classic",
                PadLayout::Minimal => "Minimal",
                PadLayout::Off => "Off",
            },
            Self::ScaleMode => match settings.scale_mode {
                ScaleMode::AspectFit => "Aspect Fit",
                ScaleMode::IntegerScale => "Integer Scale",
                ScaleMode::Stretch => "Stretch",
            },
            Self::TextureFilter => match settings.filter_mode {
                FilterMode::Nearest => "Nearest",
                FilterMode::Linear => "Linear",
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

/// Where everything of the open modal sits in a window.
#[derive(Debug, Clone, Copy)]
struct Layout {
    scale: u32,
    card: HudBounds,
    close_x: HudBounds,
    tabs_y: i32,
    rows_top: i32,
    reset: HudBounds,
    close: HudBounds,
}

impl Layout {
    fn new(canvas_width: u32, canvas_height: u32) -> Self {
        let scale = ui_scale(canvas_width, canvas_height);
        let m = |n: u32| scale.saturating_mul(n);

        let width = (canvas_width.saturating_mul(80) / 100)
            .clamp(m(320), m(560))
            .min(canvas_width.saturating_sub(m(24)));
        let height = m(CARD_H);
        let left = i32::try_from(canvas_width.saturating_sub(width) / 2).unwrap_or(0);
        let top = ((i64::from(canvas_height) - i64::from(height)) / 2).max(0);
        let top = i32::try_from(top).unwrap_or(0);
        let card = HudBounds {
            x: left,
            y: top,
            width,
            height,
        };

        let inner_left = left.saturating_add_unsigned(m(PAD));
        let inner_right = left.saturating_add_unsigned(width.saturating_sub(m(PAD)));
        let header_top = top.saturating_add_unsigned(m(PAD));
        let close_w = m(32);
        let close_x = HudBounds {
            x: inner_right.saturating_sub_unsigned(close_w),
            y: header_top,
            width: close_w,
            height: m(HEADER_H),
        };
        let tabs_y = header_top.saturating_add_unsigned(m(HEADER_H + 4));
        let rows_top = tabs_y.saturating_add_unsigned(m(TABS_H + 6));
        let footer_top = rows_top.saturating_add_unsigned(m(MAX_ROWS * ROW_H + 6));

        let reset_w = text_width(RESET_LABEL, scale).saturating_add(m(8));
        let close_w = text_width(CLOSE_LABEL, scale).saturating_add(m(8));
        let reset = HudBounds {
            x: inner_left,
            y: footer_top,
            width: reset_w,
            height: m(FOOTER_H),
        };
        let close = HudBounds {
            x: inner_right.saturating_sub_unsigned(close_w),
            y: footer_top,
            width: close_w,
            height: m(FOOTER_H),
        };
        Self {
            scale,
            card,
            close_x,
            tabs_y,
            rows_top,
            reset,
            close,
        }
    }

    fn m(&self, n: u32) -> u32 {
        self.scale.saturating_mul(n)
    }

    /// The header pills of the visible tabs, left to right.
    fn tab_rects(&self, developer_unlocked: bool) -> [Option<(SettingsTab, HudBounds)>; 5] {
        let mut rects = [None; 5];
        let mut x = self.card.x.saturating_add_unsigned(self.m(PAD));
        let visible = SettingsTab::ORDER
            .into_iter()
            .filter(|tab| developer_unlocked || *tab != SettingsTab::Developer);
        for (slot, tab) in rects.iter_mut().zip(visible) {
            let width = text_width(tab.name(), self.scale).saturating_add(self.m(8));
            *slot = Some((
                tab,
                HudBounds {
                    x,
                    y: self.tabs_y,
                    width,
                    height: self.m(TABS_H),
                },
            ));
            x = x.saturating_add_unsigned(width.saturating_add(self.m(2)));
        }
        rects
    }

    fn row_rect(&self, index: usize) -> HudBounds {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        HudBounds {
            x: self.card.x.saturating_add_unsigned(self.m(PAD)),
            y: self.rows_top.saturating_add_unsigned(
                self.m(ROW_H)
                    .saturating_mul(index)
                    .saturating_add(self.m(1)),
            ),
            width: self.card.width.saturating_sub(self.m(2 * PAD)),
            height: self.m(ROW_H - 2),
        }
    }

    /// The right-hand column of `row` that holds its control.
    fn control(&self, row: HudBounds) -> HudBounds {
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

    fn track(&self, control: HudBounds) -> HudBounds {
        HudBounds {
            width: self.m(TRACK_W).min(control.width),
            ..control
        }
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
        self.state = SettingsOverlayState::Open {
            tab,
            selected_row: 0,
        };
    }

    /// Opens the modal on the first tab when closed, closes it when open.
    pub fn toggle(&mut self) {
        if self.is_open() {
            self.close();
        } else {
            self.open(SettingsTab::default());
        }
    }

    pub fn close(&mut self) {
        self.state = SettingsOverlayState::Closed;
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
            SettingsNav::NextTab => self.switch_tab(tab.next(unlocked)),
            SettingsNav::PrevTab => self.switch_tab(tab.prev(unlocked)),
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
                }
            }
            SettingsNav::ResetDefaults => self.reset_current_tab(settings),
        }
        self.clamp_row(settings);
        true
    }

    /// Hit-tests and handles a mouse / touch press at window pixel `(x, y)` on a canvas of
    /// `canvas_width` x `canvas_height`. A drag over a slider is a stream of presses. Returns true
    /// if consumed: any press inside the canvas is while the modal is open, since the backdrop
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
        let SettingsOverlayState::Open { tab, .. } = self.state else {
            return false;
        };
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
        if contains(layout.reset, x, y) {
            self.reset_current_tab(settings);
            self.clamp_row(settings);
            return true;
        }
        for (header, bounds) in layout.tab_rects(unlocked).into_iter().flatten() {
            if contains(bounds, x, y) {
                self.switch_tab(header);
                return true;
            }
        }
        for (index, setting) in tab.rows(unlocked).iter().copied().enumerate() {
            let row = layout.row_rect(index);
            if !contains(row, x, y) {
                continue;
            }
            self.select_row(index);
            click_row(&layout, row, setting, x, settings, soundfonts);
            self.clamp_row(settings);
            return true;
        }
        true
    }

    /// Resets only the fields belonging to the current active tab to their defaults.
    pub fn reset_current_tab(&self, settings: &mut PlayerSettings) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let defaults = PlayerSettings::default();
        for setting in tab.rows(true) {
            setting.reset(settings, &defaults);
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
        canvas.fill_rounded_rect(card.x, card.y, card.width, card.height, m(8), CARD);

        // Header.
        let title_x = card.x.saturating_add_unsigned(m(PAD));
        let header_y = centered_y(layout.close_x, scale);
        canvas.draw_text("SETTINGS", title_x, header_y, scale, TEXT);
        let x_label = text_width(CLOSE_X_LABEL, scale);
        let x_left = layout
            .close_x
            .x
            .saturating_add_unsigned(layout.close_x.width.saturating_sub(x_label));
        canvas.draw_text(CLOSE_X_LABEL, x_left, header_y, scale, TEXT_DIM);

        // Tab bar.
        for (header, bounds) in layout.tab_rects(unlocked).into_iter().flatten() {
            let active = header == tab;
            let (fill, ink) = if active {
                (ACCENT, ON_ACCENT)
            } else {
                (PILL, TEXT_DIM)
            };
            canvas.fill_rounded_rect(bounds.x, bounds.y, bounds.width, bounds.height, m(4), fill);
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
        for (index, setting) in rows.iter().copied().enumerate() {
            let row = layout.row_rect(index);
            if index == selected {
                canvas.fill_rounded_rect(row.x, row.y, row.width, row.height, m(3), ROW_HIGHLIGHT);
            }
            let text_y = centered_y(row, scale);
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
        for (bounds, label) in [(layout.reset, RESET_LABEL), (layout.close, CLOSE_LABEL)] {
            canvas.fill_rounded_rect(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                m(4),
                BUTTON,
            );
            canvas.draw_text(
                label,
                bounds.x.saturating_add_unsigned(m(4)),
                centered_y(bounds, scale),
                scale,
                TEXT,
            );
        }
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
        canvas.fill_rounded_rect(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            scale.saturating_mul(4),
            GEAR_BACKGROUND,
        );
        let label = text_width(GEAR_LABEL, scale);
        let left = bounds
            .x
            .saturating_add_unsigned(bounds.width.saturating_sub(label) / 2);
        canvas.draw_text(GEAR_LABEL, left, centered_y(bounds, scale), scale, TEXT);
    }
}

/// Applies a press at column `x` inside the row `setting` occupies.
fn click_row(
    layout: &Layout,
    row: HudBounds,
    setting: Setting,
    x: i32,
    settings: &mut PlayerSettings,
    soundfonts: &[String],
) {
    let control = layout.control(row);
    match setting.kind() {
        Kind::Toggle => setting.adjust(settings, soundfonts, true),
        Kind::Choice => {
            let arrow = layout.m(ARROW_W);
            if x < control.x {
                // The label: selecting the row is all it does.
            } else if x < control.x.saturating_add_unsigned(arrow) {
                setting.adjust(settings, soundfonts, false);
            } else {
                setting.adjust(settings, soundfonts, true);
            }
        }
        Kind::Slider => {
            let track = layout.track(control);
            let slack = layout.m(2);
            let left = track.x.saturating_sub_unsigned(slack);
            let right = track
                .x
                .saturating_add_unsigned(track.width.saturating_add(slack));
            let (Some(spec), true) = (setting.slider(), x >= left && x < right) else {
                return;
            };
            let along = u64::try_from(i64::from(x) - i64::from(track.x))
                .unwrap_or(0)
                .min(u64::from(track.width));
            let width = u64::from(track.width.max(1));
            let steps = u64::from(spec.steps);
            // Round to the nearest step.
            let index = (along * steps * 2 + width) / (2 * width);
            let index = u16::try_from(index).unwrap_or(spec.steps);
            setting.set_slider_index(settings, index);
        }
    }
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
    let text_y = centered_y(row, scale);
    match setting.kind() {
        Kind::Toggle => {
            let on = setting.flag_value(settings);
            let (text, color) = if on {
                ("[ ON ]", SWITCH_ON)
            } else {
                ("[ OFF ]", SWITCH_OFF)
            };
            let left = control
                .x
                .saturating_add_unsigned(control.width.saturating_sub(text_width(text, scale)));
            canvas.draw_text(text, left, text_y, scale, color);
        }
        Kind::Choice => {
            let arrow = m(ARROW_W);
            canvas.draw_text(
                "<",
                control.x.saturating_add_unsigned(m(4)),
                text_y,
                scale,
                ACCENT,
            );
            let right = control
                .x
                .saturating_add_unsigned(control.width.saturating_sub(arrow).saturating_add(m(4)));
            canvas.draw_text(">", right, text_y, scale, ACCENT);
            let text = setting.choice_text(settings);
            let middle = control.width.saturating_sub(arrow.saturating_mul(2));
            let left = control.x.saturating_add_unsigned(
                arrow.saturating_add(middle.saturating_sub(text_width(&text, scale)) / 2),
            );
            canvas.draw_text(&text, left, text_y, scale, TEXT);
        }
        Kind::Slider => {
            let Some(spec) = setting.slider() else { return };
            let track = layout.track(control);
            let bar_h = m(6);
            let bar_y = row
                .y
                .saturating_add_unsigned(row.height.saturating_sub(bar_h) / 2);
            canvas.fill_rounded_rect(track.x, bar_y, track.width, bar_h, m(2), TRACK);
            let filled = track
                .width
                .saturating_mul(u32::from(setting.slider_index(settings)))
                / u32::from(spec.steps.max(1));
            canvas.fill_rounded_rect(track.x, bar_y, filled, bar_h, m(2), ACCENT);
            let text = setting.slider_text(settings);
            let left = track
                .x
                .saturating_add_unsigned(track.width.saturating_add(m(6)));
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

        overlay.toggle();
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Controls));
        overlay.toggle();
        assert!(!overlay.is_open());
    }

    #[test]
    fn tab_names_rows_and_cycling() {
        let names: Vec<_> = SettingsTab::ORDER.iter().map(SettingsTab::name).collect();
        assert_eq!(
            names,
            ["Controls", "Touch", "Display", "Audio", "Developer"]
        );

        let counts: Vec<_> = SettingsTab::ORDER
            .iter()
            .map(|tab| (tab.row_count(false), tab.row_count(true)))
            .collect();
        assert_eq!(counts, [(5, 5), (5, 5), (4, 4), (4, 4), (1, 5)]);

        // Locked: Developer is skipped in both directions and the cycle wraps.
        assert_eq!(SettingsTab::Audio.next(false), SettingsTab::Controls);
        assert_eq!(SettingsTab::Controls.prev(false), SettingsTab::Audio);
        // Unlocked: it takes part.
        assert_eq!(SettingsTab::Audio.next(true), SettingsTab::Developer);
        assert_eq!(SettingsTab::Developer.next(true), SettingsTab::Controls);
        assert_eq!(SettingsTab::Controls.prev(true), SettingsTab::Developer);
        // Stranded on a locked Developer tab, either way leads out.
        assert_eq!(SettingsTab::Developer.next(false), SettingsTab::Controls);
        assert_eq!(SettingsTab::Developer.prev(false), SettingsTab::Audio);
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
        assert_eq!(overlay.selected_row(), Some(3));
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        assert_eq!(overlay.selected_row(), Some(0));
        for _ in 0..3 {
            nav(&mut overlay, &mut settings, SettingsNav::Down);
        }
        assert_eq!(overlay.selected_row(), Some(3));
    }

    #[test]
    fn tab_switching_resets_the_row_and_skips_the_locked_tab() {
        let mut overlay = open_on(SettingsTab::Audio);
        let mut settings = PlayerSettings::default();
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        assert_eq!(overlay.selected_row(), Some(1));

        nav(&mut overlay, &mut settings, SettingsNav::NextTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Controls));
        assert_eq!(overlay.selected_row(), Some(0));
        nav(&mut overlay, &mut settings, SettingsNav::PrevTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));

        settings.developer_options = true;
        nav(&mut overlay, &mut settings, SettingsNav::NextTab);
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Developer));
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
        overlay.open(SettingsTab::Developer);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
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
        assert_eq!(settings.pad_layout, PadLayout::Minimal);

        overlay.open(SettingsTab::Display);
        nav(&mut overlay, &mut settings, SettingsNav::Left);
        assert_eq!(settings.scale_mode, ScaleMode::Stretch);
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.filter_mode, FilterMode::Linear);
        nav(&mut overlay, &mut settings, SettingsNav::Right);
        assert_eq!(settings.filter_mode, FilterMode::Nearest);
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
    fn developer_gate_row_unlocks_the_tab_and_keeps_the_row_in_range() {
        let mut overlay = open_on(SettingsTab::Developer);
        let mut settings = PlayerSettings::default();
        // Locked: only the gate, and it can be switched on.
        nav(&mut overlay, &mut settings, SettingsNav::Down);
        assert_eq!(overlay.selected_row(), Some(0));
        nav(&mut overlay, &mut settings, SettingsNav::Confirm);
        assert!(settings.developer_options);
        nav(&mut overlay, &mut settings, SettingsNav::Up);
        assert_eq!(overlay.selected_row(), Some(4));

        // Switching it off from row 0 and resetting from row 4 both pull the row back in.
        nav(&mut overlay, &mut settings, SettingsNav::ResetDefaults);
        assert!(!settings.developer_options);
        assert_eq!(overlay.selected_row(), Some(0));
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
        let (_, audio) = layout.tab_rects(false)[3].unwrap();
        assert!(click(&mut overlay, &mut settings, center(audio)));
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Audio));
        assert_eq!(overlay.selected_row(), Some(0));

        // The Developer header exists only once unlocked.
        assert!(layout.tab_rects(false)[4].is_none());
        settings.developer_options = true;
        let (tab, dev) = layout.tab_rects(true)[4].unwrap();
        assert_eq!(tab, SettingsTab::Developer);
        click(&mut overlay, &mut settings, center(dev));
        assert_eq!(overlay.active_tab(), Some(SettingsTab::Developer));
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

        click(&mut overlay, &mut settings, (track.x, y));
        assert_eq!(settings.master_volume, 0);
        click(&mut overlay, &mut settings, (track.x + 40, y));
        assert_eq!(settings.master_volume, 50);
        click(&mut overlay, &mut settings, (track.x + 79, y));
        assert_eq!(settings.master_volume, 100);

        // The row under the press is selected; the label side of the row does not edit.
        let second = layout.row_rect(1);
        click(&mut overlay, &mut settings, (track.x + 20, second.y + 3));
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
        assert_eq!(settings.pad_layout, PadLayout::Minimal);
        // The label is not a control.
        click(&mut overlay, &mut settings, (layout_row.x + 4, y));
        assert_eq!(settings.pad_layout, PadLayout::Minimal);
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
