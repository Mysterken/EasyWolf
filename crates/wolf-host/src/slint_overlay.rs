// crates/wolf-host/src/slint_overlay.rs
//! The settings modal drawn by Slint: the Material 3 component of `ui/settings/modal.slint`, rendered
//! by Slint's software renderer into a pixel buffer the overlay layer takes.
//!
//! Slint owns no window, event loop or GPU context here. The host gives it a size and pointer
//! events, and takes pixels; what the player edits is carried to and from
//! [`PlayerSettings`] by [`SlintOverlay::load`] and [`SlintOverlay::store`], and what the player
//! presses (close, return to the launcher, reset, the diagnostic panel) comes out of
//! [`SlintOverlay::take_events`]. Nothing here reads a file, and the only clock is the monotonic one
//! Slint's animations and touch kinetics run on (stepped by the host on wasm, which has none).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
use slint::{ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, SharedString, VecModel};
use wolf_render::Color;
use wolf_render::overlay::HudBounds;

use crate::settings::{
    DpadStyle, FilterMode, HudCorner, HudMode, PadLayout, PlayerSettings, PortraitPosition,
    ScaleMode, SoundFontChoice, TargetFps, ThemeMode, VsyncMode, is_plain_file_name,
};
use crate::settings_overlay::{Setting, SettingsTab};
use crate::slint_platform;
use crate::slint_ui::{Pal, SettingsModal, SliderTrack};
use crate::update_check::UpdateStatus;

/// The logical short side a high-density phone (a long screen, 900 pixels or more across its
/// short side) is laid out at: a `1080 x 2400` screen gets a roomy `440 x 978` canvas.
const LOGICAL_PHONE_SHORT_SIDE: f32 = 440.0;
/// The same for a near-square screen of that size (an unfolded foldable, a tablet), which gets a
/// canvas wide enough for the side drawers and the several columns.
const LOGICAL_TABLET_SHORT_SIDE: f32 = 680.0;
/// The short side of a smaller window (a desktop's) over this is its scale, kept in
/// [`SMALL_WINDOW_SCALE`].
const LOGICAL_DESKTOP_SHORT_SIDE: f32 = 520.0;
const SMALL_WINDOW_SCALE: (f32, f32) = (1.0, 2.0);
/// The long side over the short one from which a screen is a phone's.
const PHONE_ASPECT: f32 = 1.7;
/// The shortest side, in pixels, of a screen that is laid out for its density.
const DENSE_SHORT_SIDE: f32 = 900.0;
/// The smallest and largest scale factor of the modal.
const SCALE_RANGE: (f32, f32) = (0.5, 4.5);
/// The least logical short side the modal is laid out in: a larger scale would not fit it.
const MIN_LOGICAL_SIDE: f32 = 300.0;

/// The scale factor of a `width` x `height` window with the player's `ui_scale` (`0.75..=1.50`):
/// a base that gives each form factor (a phone, a foldable or tablet, a desktop window) a canvas
/// of natural proportions, times the player's factor, kept so that the modal fits the window.
pub(crate) fn scale_for(width: u32, height: u32, ui_scale: f32) -> f32 {
    if width == 0 || height == 0 {
        return 1.0;
    }
    // Pixel counts are far below f32's exact range.
    #[allow(clippy::cast_precision_loss)]
    let (short, long) = (width.min(height) as f32, width.max(height) as f32);
    let aspect = long / short.max(1.0);
    let base = if short >= DENSE_SHORT_SIDE && aspect >= PHONE_ASPECT {
        short / LOGICAL_PHONE_SHORT_SIDE
    } else if short >= DENSE_SHORT_SIDE {
        short / LOGICAL_TABLET_SHORT_SIDE
    } else {
        (short / LOGICAL_DESKTOP_SHORT_SIDE).clamp(SMALL_WINDOW_SCALE.0, SMALL_WINDOW_SCALE.1)
    };
    let user = if ui_scale.is_finite() {
        ui_scale.clamp(UI_SCALE_RANGE.0, UI_SCALE_RANGE.1)
    } else {
        1.0
    };
    (base * user)
        .min(short / MIN_LOGICAL_SIDE)
        .clamp(SCALE_RANGE.0, SCALE_RANGE.1)
}

/// The lowest and highest interface size the player can ask for.
const UI_SCALE_RANGE: (f32, f32) = (0.75, 1.50);

/// How long the drawer takes to slide in, and to slide out.
const DRAWER_IN: Duration = Duration::from_millis(180);
const DRAWER_OUT: Duration = Duration::from_millis(160);
/// The room at each end of a slider's track for its thumb, as the component keeps it.
const SLIDER_INSET: f32 = 10.0;
/// How far, in logical pixels, a press may be from a slider's track and still hold it: along the
/// track past its ends, and across it.
const SLIDER_REACH: (f32, f32) = (14.0, 20.0);
/// A swipe to the right dismisses the drawer from this far, if it runs more along than across by
/// this much: a deliberate drag, not the slip of a finger scrolling something.
const SWIPE_DISTANCE: f32 = 96.0;
const SWIPE_RATIO: f32 = 2.0;
/// The top of a drawer, in logical pixels: the header (56), the profile banner (32) and the bar of
/// tabs (54). The bar scrolls sideways, so a press that starts here is never the start of a swipe
/// that dismisses the drawer.
const SWIPE_EXCLUDED_TOP: f32 = 142.0;
/// The drawer's width in logical pixels: the share of the window, and its most.
const DRAWER_SHARE: f32 = 0.85;
const DRAWER_MAX_WIDTH: f32 = 480.0;
/// Window pixels added to the left of the drawer's bounds, for the rounding of its edge.
const DRAWER_BLEED: u32 = 2;

/// A slider of the modal, which the host drags itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SliderKind {
    PadOpacity,
    PadScale,
    LongPress,
    UiScale,
    MasterVolume,
    BgmVolume,
    SeVolume,
    FastForward,
}

impl SliderKind {
    const ALL: [Self; 8] = [
        Self::PadOpacity,
        Self::PadScale,
        Self::LongPress,
        Self::UiScale,
        Self::MasterVolume,
        Self::BgmVolume,
        Self::SeVolume,
        Self::FastForward,
    ];

    /// The place of the tab that holds it.
    fn tab(self) -> i32 {
        match self {
            Self::PadOpacity | Self::PadScale => 0,
            Self::LongPress => 1,
            Self::UiScale => 2,
            Self::MasterVolume | Self::BgmVolume | Self::SeVolume => 3,
            Self::FastForward => 4,
        }
    }

    fn track(self, ui: &SettingsModal) -> SliderTrack {
        match self {
            Self::PadOpacity => ui.get_pad_opacity_track(),
            Self::PadScale => ui.get_pad_scale_track(),
            Self::LongPress => ui.get_long_press_track(),
            Self::UiScale => ui.get_ui_scale_track(),
            Self::MasterVolume => ui.get_master_volume_track(),
            Self::BgmVolume => ui.get_bgm_volume_track(),
            Self::SeVolume => ui.get_se_volume_track(),
            Self::FastForward => ui.get_fast_forward_track(),
        }
    }

    fn set(self, ui: &SettingsModal, value: f32) {
        match self {
            Self::PadOpacity => ui.set_pad_opacity(value),
            Self::PadScale => ui.set_pad_scale(value),
            Self::LongPress => ui.set_long_press_ms(value),
            Self::UiScale => ui.set_ui_scale(value),
            Self::MasterVolume => ui.set_master_volume(value),
            Self::BgmVolume => ui.set_bgm_volume(value),
            Self::SeVolume => ui.set_se_volume(value),
            Self::FastForward => ui.set_fast_forward(value),
        }
    }
}

/// How far the settings drawer has slid in, and the slide that moves it: a cubic ease-out.
#[derive(Debug, Clone, Copy)]
struct DrawerSlide {
    progress: f32,
    from: f32,
    to: f32,
    start: Duration,
    length: Duration,
    moving: bool,
    closing: bool,
}

impl DrawerSlide {
    /// A drawer that is in place.
    fn open() -> Self {
        Self {
            progress: 1.0,
            from: 1.0,
            to: 1.0,
            start: Duration::ZERO,
            length: DRAWER_IN,
            moving: false,
            closing: false,
        }
    }

    /// Begins the slide in from the edge.
    fn start_open(&mut self, now: Duration) {
        *self = Self {
            progress: 0.0,
            from: 0.0,
            to: 1.0,
            start: now,
            length: DRAWER_IN,
            moving: true,
            closing: false,
        };
    }

    /// Begins the slide out. False when it is going out already.
    fn start_close(&mut self, now: Duration) -> bool {
        if self.closing {
            return false;
        }
        *self = Self {
            progress: self.progress,
            from: self.progress,
            to: 0.0,
            start: now,
            length: DRAWER_OUT,
            moving: true,
            closing: true,
        };
        true
    }

    /// Where the slide is at `now`, when that is not where it was.
    fn step(&mut self, now: Duration) -> Option<f32> {
        if !self.moving {
            return None;
        }
        let elapsed = now.saturating_sub(self.start).as_secs_f32();
        let t = (elapsed / self.length.as_secs_f32()).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let progress = self.from + (self.to - self.from) * eased;
        if t >= 1.0 {
            self.moving = false;
        }
        if (progress - self.progress).abs() > f32::EPSILON {
            self.progress = progress;
            Some(progress)
        } else {
            None
        }
    }

    /// Finishes a slide in at once.
    fn settle_open(&mut self) -> Option<f32> {
        if self.moving && !self.closing {
            self.moving = false;
            self.progress = 1.0;
            Some(1.0)
        } else {
            None
        }
    }

    fn progress(&self) -> f32 {
        self.progress
    }

    fn is_moving(&self) -> bool {
        self.moving
    }

    fn is_closing(&self) -> bool {
        self.closing
    }

    fn has_closed(&self) -> bool {
        self.closing && !self.moving
    }
}

/// How the settings modal stands in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPresentation {
    /// A dialog in the middle of the window: the launcher, a desktop, the web.
    #[default]
    CenteredModal = 0,
    /// A drawer on the right edge as high as the window: a phone in a game.
    SideDrawer = 1,
}

impl SettingsPresentation {
    /// How the settings open over the library on a `width` x `height` window with the player's
    /// `ui_scale`: a drawer when the window is wide enough for one (a logical width of 700 or more,
    /// and not much taller than wide: an unfolded foldable, a tablet, a landscape phone, a desktop
    /// window), a dialog in the middle of a narrow portrait screen.
    pub fn for_library(width: u32, height: u32, ui_scale: f32) -> Self {
        if width == 0 || height == 0 {
            return Self::CenteredModal;
        }
        // Pixel counts are far below f32's exact range.
        #[allow(clippy::cast_precision_loss)]
        let logical_width = width as f32 / scale_for(width, height, ui_scale);
        if logical_width >= WIDE_LOGICAL_WIDTH && u64::from(width) * 5 >= u64::from(height) * 4 {
            Self::SideDrawer
        } else {
            Self::CenteredModal
        }
    }
}

/// The logical width from which the settings of the library open as a drawer.
const WIDE_LOGICAL_WIDTH: f32 = 700.0;

/// Something the player did on the modal that is the host's to carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlintEvent {
    /// The close button, "Close", or a press on the backdrop.
    Close,
    /// "Return to Launcher".
    ReturnToLauncher,
    /// "Reset Tab".
    ResetTab,
    /// The System tab's "Diagnostic Panel" button (a developer row).
    OpenDiagnostic,
    /// The System tab's "GitHub Repository" button.
    OpenRepository,
    /// The System tab's "Check for Updates" button.
    CheckForUpdates,
    /// The System tab's "View Release" button, shown while a newer release is known.
    ViewRelease,
    /// The Storage card's "Change Games Folder" button.
    ChangeGamesFolder,
    /// The Storage card's "Use Default Games Folder" button.
    UseDefaultGamesFolder,
}

/// Where the games are kept, as the Storage card of the System tab says it. The card is there only
/// while the host has set it up ([`SlintOverlay::set_storage`]): a build that cannot move the
/// games has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storage {
    /// The folder the games are kept in, in words.
    pub folder: String,
    /// The player chose that folder: "Use Default Games Folder" has something to undo.
    pub custom: bool,
}

/// What the identity and update cards of the System tab say and offer. The section is there only while the
/// host has set it up ([`SlintOverlay::set_about`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    /// The running app's version: `0.1.0`.
    pub version: String,
    /// The front end can open a link: the repository button is offered.
    pub links: bool,
    /// The front end can look for a newer release: the check button is offered.
    pub updates: bool,
}

/// The state of a pointer or finger on the modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    /// Went down.
    Press,
    /// Moved, held or not.
    Move,
    /// Came up.
    Release,
    /// Left the window, or the system took it back.
    Cancel,
}

/// Everything the modal edits, as the component holds it. Two of these tell what the player
/// changed: the one [`SlintOverlay::load`] wrote and the one read back.
#[derive(Debug, Clone, PartialEq)]
struct Values {
    tab: i32,
    /// The row a pad or a keyboard has selected on the tab, `-1` for none.
    focused_row: i32,
    pad_layout: i32,
    dpad_style: i32,
    pad_opacity: f32,
    pad_scale: f32,
    left_handed: bool,
    haptics: bool,
    tap_assist: bool,
    tap_to_walk: bool,
    tap_to_interact: bool,
    long_press_ms: f32,
    two_finger_cancel: bool,
    extend_map: bool,
    scale_mode: i32,
    texture_filter: i32,
    hud_mode: i32,
    hud_corner: i32,
    ui_scale: f32,
    theme_mode: i32,
    portrait_position: i32,
    vsync_mode: i32,
    target_fps: i32,
    master_volume: f32,
    bgm_volume: f32,
    se_volume: f32,
    soundfont: i32,
    developer_options: bool,
    no_clip: bool,
    fast_forward: f32,
    fast_forward_latch: bool,
    gamepad_layout: i32,
    show_collision: bool,
    show_event_ids: bool,
    auto_check_updates: bool,
}

/// A small whole number as the `i32` the component's index properties hold.
fn index(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(0)
}

/// The place of `value` in `all`, the first place when it is not there.
fn place<T: PartialEq>(value: &T, all: &[T]) -> i32 {
    index(
        all.iter()
            .position(|candidate| candidate == value)
            .unwrap_or(0),
    )
}

/// The element at a component index, `None` for an index outside `all`.
fn pick<T: Copy>(at: i32, all: &[T]) -> Option<T> {
    usize::try_from(at).ok().and_then(|at| all.get(at)).copied()
}

/// The options of the component's `gamepad-layout` chips: the right face button confirms, or the
/// bottom one.
const GAMEPAD_RIGHT_CONFIRMS: i32 = 0;
const GAMEPAD_BOTTOM_CONFIRMS: i32 = 1;

/// The chip of the controller layout the player has: the right button confirms when confirm and
/// cancel are swapped.
fn gamepad_layout(swap_confirm_cancel: bool) -> i32 {
    if swap_confirm_cancel {
        GAMEPAD_RIGHT_CONFIRMS
    } else {
        GAMEPAD_BOTTOM_CONFIRMS
    }
}

const PAD_LAYOUTS: [PadLayout; 2] = [PadLayout::Classic, PadLayout::Off];
/// In the order of the component's `dpad-style` chips: 4-Way, 8-Way, Joystick, Dynamic Joystick.
const DPAD_STYLES: [DpadStyle; 4] = [
    DpadStyle::Cross4Way,
    DpadStyle::Octagon8Way,
    DpadStyle::Joystick,
    DpadStyle::DynamicJoystick,
];
const SCALE_MODES: [ScaleMode; 3] = [
    ScaleMode::AspectFit,
    ScaleMode::IntegerScale,
    ScaleMode::Stretch,
];
/// In the order of the component's `texture-filter` chips: Nearest, Sharp, Smooth, CRT, LCD.
const FILTERS: [FilterMode; 5] = [
    FilterMode::Nearest,
    FilterMode::SharpBilinear,
    FilterMode::Linear,
    FilterMode::CrtScanlines,
    FilterMode::LcdGrid,
];
const THEME_MODES: [ThemeMode; 3] = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
const HUD_MODES: [HudMode; 4] = [
    HudMode::Off,
    HudMode::Minimal,
    HudMode::Standard,
    HudMode::Detailed,
];
const HUD_CORNERS: [HudCorner; 4] = [
    HudCorner::TopLeft,
    HudCorner::TopRight,
    HudCorner::BottomLeft,
    HudCorner::BottomRight,
];
const PORTRAIT_POSITIONS: [PortraitPosition; 2] = [PortraitPosition::Top, PortraitPosition::Center];
/// The "Target Refresh Rate" choices, in the order of the picker.
const TARGET_FPS: [TargetFps; 4] = [
    TargetFps::Auto,
    TargetFps::Hz60,
    TargetFps::Hz90,
    TargetFps::Hz120,
];
const VSYNC_MODES: [VsyncMode; 4] = [
    VsyncMode::AutoVsync,
    VsyncMode::Mailbox,
    VsyncMode::FifoRelaxed,
    VsyncMode::Immediate,
];

/// A slider's value as the component holds it: its units over this (fractions are shown for the
/// percentages, whole numbers for the milliseconds and the multiplier).
fn per_unit(setting: Setting) -> f32 {
    match setting {
        Setting::LongPress | Setting::FastForward => 1.0,
        _ => 100.0,
    }
}

/// The names the SoundFont choice offers: the built-in one, the usable files, and the chosen file
/// when it is no longer among them (so the choice stays shown).
fn soundfont_names(settings: &PlayerSettings, soundfonts: &[String]) -> Vec<String> {
    let mut names = vec!["Built-in".to_owned()];
    names.extend(
        soundfonts
            .iter()
            .filter(|name| is_plain_file_name(name))
            .cloned(),
    );
    if let SoundFontChoice::File(chosen) = &settings.soundfont
        && !names.contains(chosen)
    {
        names.push(chosen.clone());
    }
    names
}

impl Values {
    fn of_settings(
        settings: &PlayerSettings,
        names: &[String],
        tab: SettingsTab,
        focused_row: Option<usize>,
    ) -> Self {
        let slider = |setting: Setting| setting.units(settings) / per_unit(setting);
        let soundfont = match &settings.soundfont {
            SoundFontChoice::Builtin => 0,
            SoundFontChoice::File(chosen) => place(chosen, names),
        };
        Self {
            tab: index(tab.index()),
            focused_row: focused_row.map_or(-1, index),
            pad_layout: place(&settings.pad_layout, &PAD_LAYOUTS),
            dpad_style: place(&settings.dpad_style, &DPAD_STYLES),
            pad_opacity: slider(Setting::PadOpacity),
            pad_scale: slider(Setting::PadScale),
            left_handed: settings.left_handed,
            haptics: settings.haptics,
            tap_assist: settings.tap_assist,
            tap_to_walk: settings.tap_to_walk,
            tap_to_interact: settings.tap_to_interact,
            long_press_ms: slider(Setting::LongPress),
            two_finger_cancel: settings.two_finger_cancel,
            extend_map: settings.extend_map,
            scale_mode: place(&settings.scale_mode, &SCALE_MODES),
            texture_filter: place(&settings.filter_mode, &FILTERS),
            hud_mode: place(&settings.hud_mode, &HUD_MODES),
            hud_corner: place(&settings.hud_corner, &HUD_CORNERS),
            ui_scale: slider(Setting::UiScale),
            theme_mode: place(&settings.theme_mode, &THEME_MODES),
            portrait_position: place(&settings.portrait_position, &PORTRAIT_POSITIONS),
            vsync_mode: place(&settings.vsync_mode, &VSYNC_MODES),
            target_fps: place(&settings.target_fps, &TARGET_FPS),
            master_volume: slider(Setting::MasterVolume),
            bgm_volume: slider(Setting::BgmVolume),
            se_volume: slider(Setting::SeVolume),
            soundfont,
            developer_options: settings.developer_options,
            no_clip: settings.no_clip,
            fast_forward: slider(Setting::FastForward),
            fast_forward_latch: settings.fast_forward_latch,
            gamepad_layout: gamepad_layout(settings.pad_confirm_cancel_swap),
            show_collision: settings.show_collision,
            show_event_ids: settings.show_event_ids,
            auto_check_updates: settings.auto_check_updates,
        }
    }

    fn of_ui(ui: &SettingsModal) -> Self {
        Self {
            tab: ui.get_active_tab(),
            focused_row: ui.get_focused_row(),
            pad_layout: ui.get_pad_layout(),
            dpad_style: ui.get_dpad_style(),
            pad_opacity: ui.get_pad_opacity(),
            pad_scale: ui.get_pad_scale(),
            left_handed: ui.get_left_handed(),
            haptics: ui.get_haptics(),
            tap_assist: ui.get_tap_assist(),
            tap_to_walk: ui.get_tap_to_walk(),
            tap_to_interact: ui.get_tap_to_interact(),
            long_press_ms: ui.get_long_press_ms(),
            two_finger_cancel: ui.get_two_finger_cancel(),
            extend_map: ui.get_extend_map(),
            scale_mode: ui.get_scale_mode(),
            texture_filter: ui.get_texture_filter(),
            hud_mode: ui.get_hud_mode(),
            hud_corner: ui.get_hud_corner(),
            ui_scale: ui.get_ui_scale(),
            theme_mode: ui.get_theme_mode(),
            portrait_position: ui.get_portrait_position(),
            vsync_mode: ui.get_vsync_mode(),
            target_fps: ui.get_target_fps(),
            master_volume: ui.get_master_volume(),
            bgm_volume: ui.get_bgm_volume(),
            se_volume: ui.get_se_volume(),
            soundfont: ui.get_soundfont_index(),
            developer_options: ui.get_developer_options(),
            no_clip: ui.get_no_clip(),
            fast_forward: ui.get_fast_forward(),
            fast_forward_latch: ui.get_fast_forward_latch(),
            gamepad_layout: ui.get_gamepad_layout(),
            show_collision: ui.get_show_collision(),
            show_event_ids: ui.get_show_event_ids(),
            auto_check_updates: ui.get_auto_check_updates(),
        }
    }

    /// Writes into the component what differs from `shown`, the values it already holds: a
    /// property that is left alone keeps a drag on it going.
    fn show_in(&self, shown: &Self, ui: &SettingsModal) {
        macro_rules! put {
            ($field:ident, $set:ident) => {
                if self.$field != shown.$field {
                    ui.$set(self.$field);
                }
            };
        }
        put!(tab, set_active_tab);
        put!(focused_row, set_focused_row);
        put!(pad_layout, set_pad_layout);
        put!(dpad_style, set_dpad_style);
        put!(pad_opacity, set_pad_opacity);
        put!(pad_scale, set_pad_scale);
        put!(left_handed, set_left_handed);
        put!(haptics, set_haptics);
        put!(tap_assist, set_tap_assist);
        put!(tap_to_walk, set_tap_to_walk);
        put!(tap_to_interact, set_tap_to_interact);
        put!(long_press_ms, set_long_press_ms);
        put!(two_finger_cancel, set_two_finger_cancel);
        put!(extend_map, set_extend_map);
        put!(scale_mode, set_scale_mode);
        put!(texture_filter, set_texture_filter);
        put!(hud_mode, set_hud_mode);
        put!(hud_corner, set_hud_corner);
        put!(ui_scale, set_ui_scale);
        put!(theme_mode, set_theme_mode);
        put!(portrait_position, set_portrait_position);
        put!(vsync_mode, set_vsync_mode);
        put!(target_fps, set_target_fps);
        put!(master_volume, set_master_volume);
        put!(bgm_volume, set_bgm_volume);
        put!(se_volume, set_se_volume);
        put!(soundfont, set_soundfont_index);
        put!(developer_options, set_developer_options);
        put!(no_clip, set_no_clip);
        put!(fast_forward, set_fast_forward);
        put!(fast_forward_latch, set_fast_forward_latch);
        put!(gamepad_layout, set_gamepad_layout);
        put!(show_collision, set_show_collision);
        put!(show_event_ids, set_show_event_ids);
        put!(auto_check_updates, set_auto_check_updates);
    }

    /// Carries into `settings` what the player changed in the component since `loaded` was
    /// written: only those fields, and a slider lands on the step nearest to where it was left.
    fn edit(&self, loaded: &Self, names: &[String], settings: &mut PlayerSettings) {
        macro_rules! flag {
            ($field:ident, $setting:expr) => {
                if self.$field != loaded.$field
                    && let Some(flag) = $setting.flag(settings)
                {
                    *flag = self.$field;
                }
            };
        }
        macro_rules! slider {
            ($field:ident, $setting:expr) => {
                if self.$field != loaded.$field {
                    $setting.set_units(settings, self.$field * per_unit($setting));
                }
            };
        }
        macro_rules! choice {
            ($field:ident, $all:expr, $target:expr) => {
                if self.$field != loaded.$field
                    && let Some(value) = pick(self.$field, &$all)
                {
                    $target = value;
                }
            };
        }
        choice!(pad_layout, PAD_LAYOUTS, settings.pad_layout);
        choice!(dpad_style, DPAD_STYLES, settings.dpad_style);
        slider!(pad_opacity, Setting::PadOpacity);
        slider!(pad_scale, Setting::PadScale);
        flag!(left_handed, Setting::LeftHanded);
        flag!(haptics, Setting::Haptics);
        flag!(tap_assist, Setting::TapAssist);
        flag!(tap_to_walk, Setting::TapToWalk);
        flag!(tap_to_interact, Setting::TapToInteract);
        slider!(long_press_ms, Setting::LongPress);
        flag!(two_finger_cancel, Setting::TwoFingerCancel);
        flag!(extend_map, Setting::ExtendMap);
        choice!(scale_mode, SCALE_MODES, settings.scale_mode);
        choice!(texture_filter, FILTERS, settings.filter_mode);
        choice!(hud_mode, HUD_MODES, settings.hud_mode);
        choice!(hud_corner, HUD_CORNERS, settings.hud_corner);
        slider!(ui_scale, Setting::UiScale);
        choice!(theme_mode, THEME_MODES, settings.theme_mode);
        choice!(
            portrait_position,
            PORTRAIT_POSITIONS,
            settings.portrait_position
        );
        choice!(vsync_mode, VSYNC_MODES, settings.vsync_mode);
        choice!(target_fps, TARGET_FPS, settings.target_fps);
        slider!(master_volume, Setting::MasterVolume);
        slider!(bgm_volume, Setting::BgmVolume);
        slider!(se_volume, Setting::SeVolume);
        if self.soundfont != loaded.soundfont
            && let Some(name) = usize::try_from(self.soundfont)
                .ok()
                .and_then(|at| names.get(at))
        {
            settings.soundfont = if self.soundfont == 0 {
                SoundFontChoice::Builtin
            } else {
                SoundFontChoice::File(name.clone())
            };
        }
        flag!(developer_options, Setting::DeveloperOptions);
        flag!(no_clip, Setting::NoClip);
        slider!(fast_forward, Setting::FastForward);
        flag!(fast_forward_latch, Setting::FastForwardLatch);
        if self.gamepad_layout != loaded.gamepad_layout {
            // The first option has the right button confirm, which is the swapped layout.
            settings.pad_confirm_cancel_swap = self.gamepad_layout == GAMEPAD_RIGHT_CONFIRMS;
        }
        flag!(show_collision, Setting::ShowCollision);
        flag!(show_event_ids, Setting::ShowEventIds);
        flag!(auto_check_updates, Setting::AutoCheckUpdates);
    }
}

/// See the [module](self).
pub struct SlintOverlay {
    window: Rc<MinimalSoftwareWindow>,
    ui: SettingsModal,
    events: Rc<RefCell<Vec<SlintEvent>>>,
    /// What the component holds, as far as the host knows.
    shown: Values,
    /// The SoundFont names the component offers, in its order.
    names: Vec<String>,
    /// The last frame, premultiplied; empty until the first [`Self::resize`].
    buffer: Vec<PremultipliedRgbaColor>,
    size: (u32, u32),
    scale: f32,
    /// The player's interface size, which the scale follows.
    ui_scale: f32,
    /// The theme the player chose, and whether the system asks for the light one (`None` when the
    /// window cannot say).
    theme: ThemeMode,
    system_light: Option<bool>,
    /// A frame is out there that the layer has not taken yet.
    fresh: bool,
    /// The slider a press landed on: it follows the pointer until the pointer comes up.
    active_slider: Option<SliderKind>,
    /// Where the press that did not land on a slider went down, in logical pixels, while it is
    /// held on a drawer: a swipe to the right from there dismisses the drawer.
    swipe_from: Option<(f32, f32)>,
    /// The swipe has dismissed the drawer; the rest of that press is ignored.
    swiped: bool,
    /// How far the drawer has slid in.
    drawer: DrawerSlide,
}

impl std::fmt::Debug for SlintOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlintOverlay")
            .field("size", &self.size)
            .field("scale", &self.scale)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

impl SlintOverlay {
    /// A modal showing `settings` on `tab`, not yet sized: call [`Self::resize`] before drawing.
    /// The first overlay of a thread installs Slint's platform for it.
    pub fn new(settings: &PlayerSettings, soundfonts: &[String], tab: SettingsTab) -> Self {
        slint_platform::install();
        let ui = SettingsModal::new().expect("the settings modal is instantiated");
        let window = slint_platform::take_new_window();
        let events = Rc::new(RefCell::new(Vec::new()));
        let on = |event: SlintEvent| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(event)
        };
        ui.on_close_clicked(on(SlintEvent::Close));
        ui.on_return_to_launcher_clicked(on(SlintEvent::ReturnToLauncher));
        ui.on_reset_tab_clicked(on(SlintEvent::ResetTab));
        ui.on_open_diagnostic_panel_clicked(on(SlintEvent::OpenDiagnostic));
        ui.on_open_repository_clicked(on(SlintEvent::OpenRepository));
        ui.on_check_updates_clicked(on(SlintEvent::CheckForUpdates));
        ui.on_view_release_clicked(on(SlintEvent::ViewRelease));
        ui.on_change_games_folder_clicked(on(SlintEvent::ChangeGamesFolder));
        ui.on_use_default_games_folder_clicked(on(SlintEvent::UseDefaultGamesFolder));
        let names = soundfont_names(settings, soundfonts);
        let model: Vec<SharedString> = names.iter().map(SharedString::from).collect();
        ui.set_soundfont_names(ModelRc::new(VecModel::from(model)));
        let mut overlay = Self {
            shown: Values::of_ui(&ui),
            window,
            ui,
            events,
            names,
            buffer: Vec::new(),
            size: (0, 0),
            scale: 1.0,
            ui_scale: settings.ui_scale,
            theme: settings.theme_mode,
            system_light: None,
            fresh: false,
            active_slider: None,
            swipe_from: None,
            swiped: false,
            drawer: DrawerSlide::open(),
        };
        overlay.show(settings, tab, None);
        overlay
    }

    /// Shows `settings` on `tab`: what differs from what the component holds is written into it.
    /// Call it after the settings changed behind the modal's back (the keyboard, a reset).
    /// `focused_row` is the row of `tab` that a pad or a keyboard has selected, as the overlay
    /// numbers them ([`SettingsOverlay::selected_row`]): it gets a ring, and the page scrolls to it.
    /// `None` draws no ring, as when a finger drives the modal.
    pub fn show(
        &mut self,
        settings: &PlayerSettings,
        tab: SettingsTab,
        focused_row: Option<usize>,
    ) {
        let wanted = Values::of_settings(settings, &self.names, tab, focused_row);
        wanted.show_in(&self.shown, &self.ui);
        self.shown = wanted;
        self.follow_theme(settings.theme_mode);
        self.follow_ui_scale(settings.ui_scale);
    }

    /// Rings row `focused_row` of the shown tab (`None` for no ring) without touching the values:
    /// a press of a finger takes the ring away at once.
    pub fn set_focused_row(&mut self, focused_row: Option<usize>) {
        let wanted = focused_row.map_or(-1, index);
        if self.shown.focused_row != wanted {
            self.ui.set_focused_row(wanted);
            self.shown.focused_row = wanted;
        }
    }

    /// Carries what the player changed in the modal into `settings` and returns the tab the
    /// modal shows. A slider lands on the step nearest to where it was left; `settle` then shows
    /// the component that step. A pointer that is still held does not settle: a finger drags a
    /// slider in moves smaller than a step, and snapping each one back would hold it still.
    pub fn store(&mut self, settings: &mut PlayerSettings, settle: bool) -> SettingsTab {
        let now = Values::of_ui(&self.ui);
        now.edit(&self.shown, &self.names, settings);
        let tab = SettingsTab::from_index(usize::try_from(now.tab).unwrap_or(0));
        self.shown = now;
        if settle {
            let focused_row = usize::try_from(self.shown.focused_row).ok();
            self.show(settings, tab, focused_row);
        } else {
            self.follow_theme(settings.theme_mode);
            // The modal does not resize under a finger that is dragging the size slider: it
            // takes the new size when the finger comes up.
            if self.active_slider != Some(SliderKind::UiScale) {
                self.follow_ui_scale(settings.ui_scale);
            }
        }
        tab
    }

    /// Takes `mode` as the player's theme and, if the palette it gives differs from the one
    /// shown, applies it.
    fn follow_theme(&mut self, mode: ThemeMode) {
        self.theme = mode;
        self.apply_theme();
    }

    fn apply_theme(&mut self) {
        let light = self.theme.is_light(self.system_light);
        let pal = self.ui.global::<Pal>();
        if pal.get_light() != light {
            pal.set_light(light);
            self.fresh = true;
        }
    }

    /// Tells the modal whether the system asks for the light theme, for a player whose theme is
    /// the system's; `None` when the window cannot say.
    pub fn set_system_light(&mut self, light: Option<bool>) {
        self.system_light = light;
        self.apply_theme();
    }

    /// Takes `ui_scale` as the player's interface size and, if the window has a size and the
    /// scale it gives differs, applies it and draws the modal again.
    fn follow_ui_scale(&mut self, ui_scale: f32) {
        self.ui_scale = ui_scale;
        if self.buffer.is_empty() {
            return;
        }
        let scale = scale_for(self.size.0, self.size.1, ui_scale);
        if (scale - self.scale).abs() > f32::EPSILON {
            self.apply_scale(scale);
        }
    }

    /// Makes `scale` the factor the modal is laid out at. A scale factor alone leaves the root
    /// window's logical size and the renderer's as they were, so the window is sized again: the
    /// backdrop keeps covering the screen and the render never outgrows the buffer.
    fn apply_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        self.window
            .set_size(PhysicalSize::new(self.size.0, self.size.1));
        self.fresh = true;
    }

    /// What the player pressed since the last call.
    pub fn take_events(&mut self) -> Vec<SlintEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    /// Sets the size of the window the modal is drawn for, in pixels. A size it already has is
    /// left alone; a new one draws the modal again in full.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == self.size && !self.buffer.is_empty() {
            return;
        }
        self.size = (width, height);
        let count = (width as usize).saturating_mul(height as usize);
        self.buffer.clear();
        self.buffer.resize(count, PremultipliedRgbaColor::default());
        self.scale = scale_for(width, height, self.ui_scale);
        // The scale first: the size is turned into logical pixels with the scale the window has.
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: self.scale,
        });
        self.window.set_size(PhysicalSize::new(width, height));
        // The component is shown once it has a size.
        let _ = self.ui.show();
        self.fresh = true;
    }

    /// The window size the modal was last given.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Lets Slint's animations and timers catch up with the clock. Natively the clock is the wall
    /// clock and `step` is not needed; on wasm, which has none, it moves the clock by `step`.
    pub fn advance(&mut self, step: Duration) {
        slint_platform::advance_clock(step);
        update_timers_and_animations();
        self.step_drawer();
    }

    /// Moves the drawer to where the clock puts it.
    fn step_drawer(&mut self) {
        if let Some(progress) = self.drawer.step(slint_platform::now()) {
            self.ui.set_drawer_progress(progress);
            self.fresh = true;
        }
    }

    /// Lets a drawer that is coming in finish at once: a touch on it is aimed at where it will be.
    fn settle_drawer_open(&mut self) {
        if let Some(progress) = self.drawer.settle_open() {
            self.ui.set_drawer_progress(progress);
            self.fresh = true;
        }
    }

    /// Starts the drawer on its way out. False when the modal is not a drawer (a dialog goes at
    /// once) or is already going: the caller then drops it.
    pub fn begin_close(&mut self) -> bool {
        if self.presentation() != SettingsPresentation::SideDrawer || self.buffer.is_empty() {
            return false;
        }
        if self.drawer.start_close(slint_platform::now()) {
            self.active_slider = None;
            self.swipe_from = None;
            true
        } else {
            false
        }
    }

    /// The drawer is going out, or has gone: the modal is no longer the player's to touch.
    pub fn is_closing(&self) -> bool {
        self.drawer.is_closing()
    }

    /// The drawer has finished going out: the modal can be dropped.
    pub fn has_closed(&self) -> bool {
        self.drawer.has_closed()
    }

    /// How far the drawer has slid in, `0.0..=1.0`.
    #[cfg(test)]
    pub(crate) fn drawer_progress(&self) -> f32 {
        self.drawer.progress()
    }

    /// Whether something on the modal is still moving (a switch sliding, a ripple, the drawer
    /// coming in or going out), so the host should draw again and [`Self::advance`] even
    /// without input.
    pub fn is_animating(&self) -> bool {
        self.drawer.is_moving() || self.window.has_active_animations()
    }

    /// Hands a pointer at window pixel `(x, y)` to the modal. A press, a move and a release are
    /// what a click, a drag on a slider and a scroll are made of.
    ///
    /// A press on a slider's track is the host's own: the slider takes the value at once and
    /// follows the pointer until it comes up, and the scrolling page never sees it, so it can
    /// neither hold the press back nor take the drag. On a drawer, a swipe to the right from
    /// anywhere else asks to close it.
    pub fn dispatch_pointer(&mut self, x: f32, y: f32, phase: PointerPhase) {
        if self.drawer.is_closing() {
            return;
        }
        // A touch on a drawer that is still coming in is aimed at where it will be.
        self.settle_drawer_open();
        // Slint stamps an event with the time it last sampled: sample it now, so the moves of a
        // drag do not all carry one instant (a velocity over no time).
        update_timers_and_animations();
        let (logical_x, logical_y) = (x / self.scale, y / self.scale);
        if self.hold_pointer(logical_x, logical_y, phase) {
            return;
        }
        let position = LogicalPosition::new(logical_x, logical_y);
        let button = PointerEventButton::Left;
        let event = match phase {
            PointerPhase::Press => {
                self.window
                    .dispatch_event(WindowEvent::PointerMoved { position });
                WindowEvent::PointerPressed { position, button }
            }
            PointerPhase::Move => WindowEvent::PointerMoved { position },
            PointerPhase::Release => {
                self.window
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
                // A finger that lifts leaves the glass: no pointer is left over an element, so
                // nothing stays in the hover state a mouse would have left it in.
                WindowEvent::PointerExited
            }
            PointerPhase::Cancel => WindowEvent::PointerExited,
        };
        self.window.dispatch_event(event);
    }

    /// Takes the pointer for a slider, or for a swipe that closes the drawer. True when it did:
    /// the page behind is not given the event.
    fn hold_pointer(&mut self, x: f32, y: f32, phase: PointerPhase) -> bool {
        match phase {
            PointerPhase::Press => {
                self.swiped = false;
                self.swipe_from = None;
                // The pages are laid out when drawn.
                self.refresh();
                if let Some(kind) = self.slider_at(x, y) {
                    self.active_slider = Some(kind);
                    self.drag_slider(kind, x);
                    return true;
                }
                if self.presentation() == SettingsPresentation::SideDrawer
                    && y >= SWIPE_EXCLUDED_TOP
                {
                    self.swipe_from = Some((x, y));
                }
                false
            }
            PointerPhase::Move => {
                if let Some(kind) = self.active_slider {
                    self.drag_slider(kind, x);
                    return true;
                }
                if self.swiped {
                    return true;
                }
                if let Some((from_x, from_y)) = self.swipe_from {
                    let (dx, dy) = (x - from_x, y - from_y);
                    if dx >= SWIPE_DISTANCE && dx > dy.abs() * SWIPE_RATIO {
                        self.swiped = true;
                        self.swipe_from = None;
                        // What the finger held is let go, so that nothing is pressed.
                        self.window.dispatch_event(WindowEvent::PointerExited);
                        self.events.borrow_mut().push(SlintEvent::Close);
                        return true;
                    }
                }
                false
            }
            PointerPhase::Release => {
                self.swipe_from = None;
                if let Some(kind) = self.active_slider.take() {
                    self.drag_slider(kind, x);
                    self.window.dispatch_event(WindowEvent::PointerExited);
                    return true;
                }
                std::mem::take(&mut self.swiped)
            }
            PointerPhase::Cancel => {
                self.active_slider = None;
                self.swipe_from = None;
                self.swiped = false;
                false
            }
        }
    }

    /// The slider whose track a press at logical `(x, y)` lands on, on the page shown.
    fn slider_at(&self, x: f32, y: f32) -> Option<SliderKind> {
        if y < self.ui.get_pages_top() || y > self.ui.get_pages_bottom() {
            return None;
        }
        let tab = self.ui.get_active_tab();
        SliderKind::ALL.into_iter().find(|kind| {
            if kind.tab() != tab
                || (*kind == SliderKind::FastForward && !self.ui.get_developer_options())
            {
                return false;
            }
            let track = kind.track(&self.ui);
            x >= track.left - SLIDER_REACH.0
                && x <= track.right + SLIDER_REACH.0
                && (y - track.y).abs() <= SLIDER_REACH.1
        })
    }

    /// Sets `kind` to where logical pixel `x` is along its track, as the slider itself would.
    fn drag_slider(&mut self, kind: SliderKind, x: f32) {
        let track = kind.track(&self.ui);
        let span = (track.right - track.left - 2.0 * SLIDER_INSET).max(1.0);
        let ratio = ((x - track.left - SLIDER_INSET) / span).clamp(0.0, 1.0);
        kind.set(
            &self.ui,
            track.minimum + (track.maximum - track.minimum) * ratio,
        );
        self.fresh = true;
    }

    /// A turn of the mouse wheel or a trackpad scroll over window pixel `(x, y)`, by `delta_x` and
    /// `delta_y` pixels (a turn away from the player is positive): the page under it scrolls.
    /// False when there is nothing to take it.
    pub fn scroll(&mut self, x: i32, y: i32, delta_x: f32, delta_y: f32) -> bool {
        if self.buffer.is_empty() || self.drawer.is_closing() {
            return false;
        }
        self.settle_drawer_open();
        update_timers_and_animations();
        // Pixel coordinates are far below what an `f32` holds exactly.
        #[allow(clippy::cast_precision_loss)]
        let position = LogicalPosition::new(x as f32 / self.scale, y as f32 / self.scale);
        // Slint scrolls what is under the pointer: it must know where that is.
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: delta_x / self.scale,
            delta_y: delta_y / self.scale,
        });
        true
    }

    /// The eyebrow, title, subtitle and return label the modal shows.
    #[cfg(test)]
    pub(crate) fn context(&self) -> (String, String, String, String) {
        (
            self.ui.get_context_eyebrow().to_string(),
            self.ui.get_context_title().to_string(),
            self.ui.get_context_subtitle().to_string(),
            self.ui.get_return_button_text().to_string(),
        )
    }

    /// Says what the modal is about and what its bottom-left button does: `eyebrow` (upper case),
    /// `title` and `subtitle` head it, and `return_label` ("Close", "Return to Launcher",
    /// "Reset to Defaults") is on the button, which `show_return` shows. A label that is already
    /// there is left alone, so the modal is not drawn again for nothing.
    pub fn set_context(
        &mut self,
        eyebrow: &str,
        title: &str,
        subtitle: &str,
        return_label: &str,
        show_return: bool,
    ) {
        let differs = self.ui.get_context_eyebrow() != eyebrow
            || self.ui.get_context_title() != title
            || self.ui.get_context_subtitle() != subtitle
            || self.ui.get_return_button_text() != return_label
            || self.ui.get_show_return_button() != show_return;
        if !differs {
            return;
        }
        self.ui.set_context_eyebrow(eyebrow.into());
        self.ui.set_context_title(title.into());
        self.ui.set_context_subtitle(subtitle.into());
        self.ui.set_return_button_text(return_label.into());
        self.ui.set_show_return_button(show_return);
        self.fresh = true;
    }

    /// Sets up the About section of the Display tab (`None` takes it away): the version it names
    /// and the buttons it offers.
    pub fn set_about(&mut self, about: Option<&About>) {
        let ui = &self.ui;
        let (shown, version, links, updates) = about
            .map_or((false, String::new(), false, false), |about| {
                (true, about.version.clone(), about.links, about.updates)
            });
        if ui.get_show_about() == shown
            && ui.get_app_version() == version.as_str()
            && ui.get_show_links() == links
            && ui.get_show_updates() == updates
        {
            return;
        }
        ui.set_show_about(shown);
        ui.set_app_version(version.into());
        ui.set_show_links(links);
        ui.set_show_updates(updates);
        self.fresh = true;
    }

    /// Sets up the Storage card of the System tab (`None` takes it away): the folder it names and
    /// whether the player chose it.
    pub fn set_storage(&mut self, storage: Option<&Storage>) {
        let ui = &self.ui;
        let (shown, folder, custom) = storage.map_or((false, String::new(), false), |storage| {
            (true, storage.folder.clone(), storage.custom)
        });
        if ui.get_show_storage() == shown
            && ui.get_games_folder() == folder.as_str()
            && ui.get_custom_games_folder() == custom
        {
            return;
        }
        ui.set_show_storage(shown);
        ui.set_games_folder(folder.into());
        ui.set_custom_games_folder(custom);
        self.fresh = true;
    }

    /// Whether the About section is part of the modal.
    #[cfg(test)]
    pub(crate) fn is_about_shown(&self) -> bool {
        self.ui.get_show_about()
    }

    /// Tells the About section where the check for a newer release stands.
    pub fn set_update_status(&mut self, status: &UpdateStatus) {
        let (code, banner) = match status {
            UpdateStatus::Unknown => (0, String::new()),
            UpdateStatus::Checking => (1, String::new()),
            UpdateStatus::UpToDate => (2, String::new()),
            UpdateStatus::Available(release) => (3, release.banner()),
            UpdateStatus::Failed => (4, String::new()),
        };
        if self.ui.get_update_status() == code && self.ui.get_update_banner() == banner.as_str() {
            return;
        }
        self.ui.set_update_status(code);
        self.ui.set_update_banner(banner.into());
        self.fresh = true;
    }

    /// Draws the modal if anything changed since the last draw and returns whether it did. The
    /// frame is then available from [`Self::copy_to_layer`] and [`Self::render`].
    pub fn refresh(&mut self) -> bool {
        if self.buffer.is_empty() {
            return false;
        }
        let stride = self.size.0 as usize;
        let buffer = &mut self.buffer;
        let drew = self.window.draw_if_needed(|renderer| {
            // A new buffer is drawn over what it holds, and the backdrop is translucent.
            buffer.fill(PremultipliedRgbaColor::default());
            renderer.render(buffer, stride);
        });
        self.fresh |= drew;
        drew
    }

    /// Draws the modal if anything changed and writes the frame to `output`, row-major, one
    /// premultiplied `0xAARRGGBB` per pixel, `width * height` of them. Returns whether it wrote.
    pub fn render(&mut self, output: &mut [u32]) -> bool {
        self.refresh();
        if !std::mem::take(&mut self.fresh) {
            return false;
        }
        for (target, pixel) in output.iter_mut().zip(&self.buffer) {
            *target = u32::from(pixel.alpha) << 24
                | u32::from(pixel.red) << 16
                | u32::from(pixel.green) << 8
                | u32::from(pixel.blue);
        }
        true
    }

    /// Whether the last frame has not been taken since it was drawn.
    pub fn has_fresh_frame(&self) -> bool {
        self.fresh
    }

    /// Whether the drawer is sliding in or out. The backdrop beside it dims as it slides, so only
    /// a drawer that holds still leaves the rest of the window as the last frame drew it.
    pub fn drawer_is_moving(&self) -> bool {
        self.drawer.is_moving()
    }

    /// Where the drawer stands in the window, in window pixels once it is in place: the strip on
    /// the right edge, as high as the window. `None` for a dialog, or before the window has a size.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn drawer_bounds(&self) -> Option<HudBounds> {
        let (width, height) = self.size;
        if self.presentation() != SettingsPresentation::SideDrawer || width == 0 || height == 0 {
            return None;
        }
        let logical = (width as f32 / self.scale * DRAWER_SHARE).min(DRAWER_MAX_WIDTH);
        let drawer = ((logical * self.scale).ceil() as u32)
            .saturating_add(DRAWER_BLEED)
            .min(width);
        Some(HudBounds {
            x: i32::try_from(width - drawer).ok()?,
            y: 0,
            width: drawer,
            height,
        })
    }

    /// Like [`Self::copy_to_layer`], for the pixels of `region` alone (clipped to the window): the
    /// rest of the frame is not read, nor the rest of the layer written.
    pub fn copy_region_to_layer(&mut self, pixels: &mut [Color], region: HudBounds) {
        self.fresh = false;
        let stride = self.size.0 as usize;
        let left = usize::try_from(region.x).unwrap_or(0).min(stride);
        let right = left.saturating_add(region.width as usize).min(stride);
        let top = usize::try_from(region.y).unwrap_or(0);
        let bottom = top.saturating_add(region.height as usize);
        for row in top..bottom.min(self.size.1 as usize) {
            let (start, end) = (row * stride + left, row * stride + right);
            let (Some(targets), Some(sources)) =
                (pixels.get_mut(start..end), self.buffer.get(start..end))
            else {
                continue;
            };
            for (target, pixel) in targets.iter_mut().zip(sources) {
                *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
            }
        }
    }

    /// Writes the last frame to the overlay layer's `pixels` and marks it taken. The layer is
    /// premultiplied like the frame (see [`crate::overlay_layer`]), so each pixel is copied as it
    /// is: no division by the alpha, which on a phone's several million pixels was most of the
    /// time of a frame.
    pub fn copy_to_layer(&mut self, pixels: &mut [Color]) {
        self.fresh = false;
        for (target, pixel) in pixels.iter_mut().zip(&self.buffer) {
            *target = Color::rgba(pixel.red, pixel.green, pixel.blue, pixel.alpha);
        }
    }
}

/// A widget of the modal a front end (or a test) can aim a pointer at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalSpot {
    /// The close button of the header.
    CloseX,
    /// "Reset Tab".
    Reset,
    /// "Return to Launcher".
    Return,
    /// The footer's "Close".
    Close,
    /// The Controls tab's Left-Handed switch.
    LeftHanded,
    /// The left end of the Controls tab's pad opacity slider.
    OpacityLeft,
    /// The right end of the pad opacity slider.
    OpacityRight,
    /// The System tab's "Diagnostic Panel" button (a developer row).
    Diagnostic,
    /// The System tab's Developer Mode switch.
    DeveloperSwitch,
    /// The System tab's "GitHub Repository" button.
    Repository,
    /// The System tab's "Check for Updates" button.
    CheckUpdates,
    /// The System tab's "View Release" button.
    ViewRelease,
    /// The System tab's "Change Games Folder" button.
    ChangeFolder,
    /// The System tab's "Use Default Games Folder" button.
    DefaultFolder,
    /// The backdrop beside the card: a press there closes the modal.
    Outside,
}

impl SlintOverlay {
    /// The window pixel at the middle of `which`, on the tab that shows it.
    pub fn spot(&self, which: ModalSpot) -> (i32, i32) {
        let spot = match which {
            ModalSpot::CloseX => self.ui.get_close_x_spot(),
            ModalSpot::Reset => self.ui.get_reset_spot(),
            ModalSpot::Return => self.ui.get_return_spot(),
            ModalSpot::Close => self.ui.get_close_spot(),
            ModalSpot::LeftHanded => self.ui.get_left_handed_spot(),
            ModalSpot::OpacityLeft => self.ui.get_opacity_left_spot(),
            ModalSpot::OpacityRight => self.ui.get_opacity_right_spot(),
            ModalSpot::Diagnostic => self.ui.get_diagnostic_spot(),
            ModalSpot::DeveloperSwitch => self.ui.get_developer_switch_spot(),
            ModalSpot::ChangeFolder => self.ui.get_change_folder_spot(),
            ModalSpot::DefaultFolder => self.ui.get_default_folder_spot(),
            ModalSpot::Repository => self.ui.get_repository_spot(),
            ModalSpot::CheckUpdates => self.ui.get_check_spot(),
            ModalSpot::ViewRelease => self.ui.get_view_release_spot(),
            ModalSpot::Outside => self.ui.get_outside_spot(),
        };
        // A drawer that is still sliding in reports where its widgets will be.
        let drawer_width = (self.size.0 as f32 / self.scale * DRAWER_SHARE).min(DRAWER_MAX_WIDTH);
        let slid = if self.presentation() == SettingsPresentation::SideDrawer {
            (1.0 - self.drawer.progress()) * drawer_width
        } else {
            0.0
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = |logical: f32| (logical * self.scale).round() as i32;
        // The backdrop beside a drawer is measured from where the drawer's edge will be.
        let x = if which == ModalSpot::Outside && slid > 0.0 {
            (self.size.0 as f32 / self.scale - drawer_width) / 2.0
        } else {
            spot.x - slid
        };
        (at(x), at(spot.y))
    }

    /// How the modal stands in the window.
    pub fn presentation(&self) -> SettingsPresentation {
        if self.ui.get_presentation_mode() == 1 {
            SettingsPresentation::SideDrawer
        } else {
            SettingsPresentation::CenteredModal
        }
    }

    /// Stands the modal as a dialog or as a drawer.
    pub fn set_presentation(&mut self, mode: SettingsPresentation) {
        if self.presentation() != mode {
            self.ui.set_presentation_mode(mode as i32);
            if mode == SettingsPresentation::SideDrawer {
                // A drawer slides in from the edge; a dialog is there at once.
                self.drawer.start_open(slint_platform::now());
                self.ui.set_drawer_progress(0.0);
            } else {
                self.drawer = DrawerSlide::open();
                self.ui.set_drawer_progress(1.0);
            }
            self.fresh = true;
        }
    }

    /// Whether the header shows the [B] BACK hint, for a window with a keyboard or a pad.
    pub fn set_show_key_hints(&mut self, show: bool) {
        if self.ui.get_show_key_hints() != show {
            self.ui.set_show_key_hints(show);
            self.fresh = true;
        }
    }

    /// The master volume the component holds, as a fraction.
    #[cfg(test)]
    pub(crate) fn shown_master_volume(&self) -> f32 {
        self.ui.get_master_volume()
    }

    /// The place of the tab the component shows.
    #[cfg(test)]
    pub(crate) fn shown_tab(&self) -> usize {
        usize::try_from(self.ui.get_active_tab()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const SIZE: (u32, u32) = (960, 540);

    fn overlay(settings: &PlayerSettings) -> SlintOverlay {
        let mut overlay = SlintOverlay::new(settings, &[], SettingsTab::Controls);
        overlay.resize(SIZE.0, SIZE.1);
        overlay
    }

    /// Presses and lifts the pointer at the spot of `which`.
    fn tap(overlay: &mut SlintOverlay, which: ModalSpot) {
        overlay.refresh();
        let (x, y) = overlay.spot(which);
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (x as f32, y as f32);
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        overlay.dispatch_pointer(x, y, PointerPhase::Release);
    }

    #[test]
    fn slint_overlay_round_trips_target_fps() {
        for fps in [
            TargetFps::Auto,
            TargetFps::Hz60,
            TargetFps::Hz90,
            TargetFps::Hz120,
        ] {
            let index = TARGET_FPS
                .iter()
                .position(|choice| *choice == fps)
                .and_then(|place| i32::try_from(place).ok())
                .expect("every choice is in the picker");
            // Shown: the picker opens on the setting, and nothing is carried over unedited.
            let shown = PlayerSettings {
                target_fps: fps,
                ..PlayerSettings::default()
            };
            let mut opened = overlay(&shown);
            assert_eq!(opened.ui.get_target_fps(), index, "{fps:?}");
            let mut read = PlayerSettings::default();
            opened.store(&mut read, true);
            assert_eq!(read, PlayerSettings::default(), "{fps:?}");
            // Picked from another setting: written back.
            let mut settings = PlayerSettings::default();
            let mut edited = overlay(&settings);
            edited.ui.set_target_fps(index);
            edited.store(&mut settings, true);
            assert_eq!(settings.target_fps, fps);
        }
    }

    #[test]
    fn what_is_shown_is_read_back_unchanged() {
        let shown = PlayerSettings {
            pad_opacity: 0.35,
            pad_scale: 1.2,
            long_press_ms: 650,
            master_volume: 45,
            bgm_volume: 0,
            fast_forward_speed: 7,
            left_handed: true,
            hud_mode: HudMode::Detailed,
            hud_corner: HudCorner::BottomLeft,
            scale_mode: ScaleMode::Stretch,
            filter_mode: FilterMode::Linear,
            pad_layout: PadLayout::Off,
            developer_options: true,
            ui_scale: 0.85,
            theme_mode: ThemeMode::Light,
            portrait_position: PortraitPosition::Center,
            ..PlayerSettings::default()
        };
        let mut overlay = overlay(&shown);
        let mut read = PlayerSettings::default();
        // Nothing was edited, so nothing is carried over: a value that sits between steps (an
        // edited file) is not snapped by merely opening the modal.
        overlay.store(&mut read, true);
        assert_eq!(read, PlayerSettings::default());
        let mut again = shown.clone();
        overlay.store(&mut again, true);
        assert_eq!(again, shown);
    }

    #[test]
    fn the_soundfont_choice_lists_the_built_in_one_the_files_and_a_missing_choice() {
        let settings = PlayerSettings {
            soundfont: SoundFontChoice::File("gone.sf2".to_owned()),
            ..PlayerSettings::default()
        };
        let names = soundfont_names(
            &settings,
            &[
                "a.sf2".to_owned(),
                "../escape.sf2".to_owned(),
                "b.sf2".to_owned(),
            ],
        );
        assert_eq!(names, ["Built-in", "a.sf2", "b.sf2", "gone.sf2"]);
        let none = soundfont_names(&PlayerSettings::default(), &[]);
        assert_eq!(none, ["Built-in"]);
    }

    #[test]
    fn a_tap_on_a_switch_is_an_edit_and_a_second_one_undoes_it() {
        let mut settings = PlayerSettings::default();
        let mut overlay = overlay(&settings);
        tap(&mut overlay, ModalSpot::LeftHanded);
        overlay.store(&mut settings, true);
        assert!(settings.left_handed);
        tap(&mut overlay, ModalSpot::LeftHanded);
        overlay.store(&mut settings, true);
        assert_eq!(settings, PlayerSettings::default());
    }

    /// Every tab at a phone's and an unfolded foldable's size, composited over the launcher's
    /// canvas and written out when `LAUNCHER_DUMP` names a folder (a look at the layout).
    #[test]
    fn the_console_settings_are_dumped_for_a_look() {
        let Ok(folder) = std::env::var("LAUNCHER_DUMP") else {
            return;
        };
        let settings = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        let sound_fonts = vec!["Built-in".to_owned(), "GeneralUser.sf2".to_owned()];
        for (tag, (width, height)) in [
            ("phone", (1080u32, 2400u32)),
            ("foldable", (2156, 2344)),
            ("small", (960, 540)),
        ] {
            for (name, tab) in [
                ("controls", SettingsTab::Controls),
                ("touch", SettingsTab::Touch),
                ("display", SettingsTab::Display),
                ("audio", SettingsTab::Audio),
            ] {
                let mut overlay = SlintOverlay::new(&settings, &sound_fonts, tab);
                overlay.resize(width, height);
                let mut frame = vec![0u32; width as usize * height as usize];
                overlay.render(&mut frame);
                let mut rgb = Vec::with_capacity(frame.len() * 3);
                for pixel in frame {
                    let [alpha, red, green, blue] = pixel.to_be_bytes();
                    let behind = [0x08u32, 0x09, 0x0c];
                    for (channel, back) in [red, green, blue].into_iter().zip(behind) {
                        let covered = u32::from(channel) + back * (255 - u32::from(alpha)) / 255;
                        rgb.push(u8::try_from(covered.min(255)).unwrap());
                    }
                }
                let file =
                    std::fs::File::create(format!("{folder}/settings_{name}_{tag}.png")).unwrap();
                let mut encoder = png::Encoder::new(file, width, height);
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(&rgb)
                    .unwrap();
            }
        }
    }

    /// The frame the modal draws now, in full.
    fn frame(overlay: &mut SlintOverlay) -> Vec<u32> {
        let mut frame = vec![0u32; SIZE.0 as usize * SIZE.1 as usize];
        overlay.render(&mut frame);
        frame
    }

    /// Lets the animations that run finish: the clock moves by wall time off the web.
    fn settle(overlay: &mut SlintOverlay) {
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(60));
            overlay.advance(Duration::from_millis(60));
            overlay.refresh();
        }
    }

    #[test]
    fn a_tab_and_a_choice_change_in_the_frame_they_are_drawn_in() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.refresh();
        settle(&mut overlay);
        // A tab and a choice switch at once: nothing is left to interpolate, so the first frame is
        // the last and no further frame is asked for.
        overlay.ui.set_active_tab(2);
        overlay.ui.set_scale_mode(2);
        overlay.ui.set_texture_filter(1);
        assert!(overlay.refresh());
        assert!(!overlay.is_animating());
        std::thread::sleep(Duration::from_millis(150));
        overlay.advance(Duration::from_millis(150));
        assert!(!overlay.refresh(), "a second frame would still be moving");
    }

    #[test]
    fn a_lifted_finger_leaves_no_hover_behind() {
        let mut fresh = overlay(&PlayerSettings::default());
        fresh.refresh();
        settle(&mut fresh);
        let untouched = frame(&mut fresh);
        let mut tapped = overlay(&PlayerSettings::default());
        tap(&mut tapped, ModalSpot::Reset);
        assert_eq!(tapped.take_events(), [SlintEvent::ResetTab]);
        settle(&mut tapped);
        assert!(
            frame(&mut tapped) == untouched,
            "a tint stayed on the button"
        );
    }

    #[test]
    fn the_modal_says_what_it_is_about() {
        let mut overlay = overlay(&PlayerSettings::default());
        assert_eq!(overlay.ui.get_context_eyebrow(), "EASYWOLF SYSTEM");
        assert_eq!(overlay.ui.get_context_title(), "System Settings");
        assert_eq!(
            overlay.ui.get_context_subtitle(),
            "Global defaults applied to all games"
        );
        assert_eq!(overlay.ui.get_return_button_text(), "Close");
        overlay.set_context(
            "GAME OVERRIDE",
            "Game Settings",
            "a v2.x Wolf game",
            "Return to Launcher",
            true,
        );
        assert_eq!(overlay.ui.get_context_eyebrow(), "GAME OVERRIDE");
        assert_eq!(overlay.ui.get_context_title(), "Game Settings");
        assert_eq!(overlay.ui.get_context_subtitle(), "a v2.x Wolf game");
        assert_eq!(overlay.ui.get_return_button_text(), "Return to Launcher");
        assert!(overlay.ui.get_show_return_button());
        overlay.set_context("GAME OVERRIDE", "Game Settings", "a v2.x Wolf game", "", false);
        assert!(!overlay.ui.get_show_return_button());
    }

    #[test]
    fn the_buttons_report_what_was_pressed_once() {
        let mut overlay = overlay(&PlayerSettings::default());
        for (which, event) in [
            (ModalSpot::Return, SlintEvent::ReturnToLauncher),
            (ModalSpot::Reset, SlintEvent::ResetTab),
            (ModalSpot::Close, SlintEvent::Close),
            (ModalSpot::CloseX, SlintEvent::Close),
        ] {
            tap(&mut overlay, which);
            assert_eq!(overlay.take_events(), [event], "{which:?}");
            assert!(overlay.take_events().is_empty());
        }
    }

    /// The alpha of the pixel at (`x`, `y`) of `frame`, one of the modal's at `SIZE`.
    fn alpha_at(frame: &[u32], x: u32, y: u32) -> u32 {
        frame[(y * SIZE.0 + x) as usize] >> 24
    }

    #[test]
    fn the_modal_has_five_tabs_and_the_developer_rows_follow_the_switch_on_the_system_tab() {
        let locked = PlayerSettings::default();
        let unlocked = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        let mut overlay = SlintOverlay::new(&locked, &[], SettingsTab::System);
        overlay.resize(SIZE.0, SIZE.1);
        assert_eq!(overlay.ui.get_tab_count(), 5);
        // Tall enough that the whole System page shows without scrolling.
        overlay.resize(960, 1800);
        let tall = |overlay: &mut SlintOverlay| {
            let mut frame = vec![0u32; 960 * 1800];
            overlay.render(&mut frame);
            frame
        };
        let without = tall(&mut overlay);
        overlay.show(&unlocked, SettingsTab::System, None);
        assert_ne!(
            tall(&mut overlay),
            without,
            "the developer rows appear under the switch"
        );
        overlay.show(&locked, SettingsTab::System, None);
        assert_eq!(tall(&mut overlay), without, "and go again with the switch");
    }

    #[test]
    fn the_developer_mode_switch_edits_the_setting_without_the_settings_file() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.resize(960, 4800);
        overlay.refresh();
        assert!(!overlay.ui.get_developer_options());
        tap(&mut overlay, ModalSpot::DeveloperSwitch);
        assert!(overlay.ui.get_developer_options(), "the press flipped it");
        overlay.store(&mut settings, true);
        assert!(settings.developer_options);
        // The rows it unlocks are there at once, and the panel button reports where it is.
        overlay.advance(Duration::from_millis(16));
        overlay.refresh();
        tap(&mut overlay, ModalSpot::Diagnostic);
        assert_eq!(overlay.take_events(), [SlintEvent::OpenDiagnostic]);
        tap(&mut overlay, ModalSpot::DeveloperSwitch);
        overlay.store(&mut settings, true);
        assert!(!settings.developer_options);
    }

    #[test]
    fn the_display_note_sits_flush_under_diagnostics() {
        let settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        overlay.resize(960, 1800);
        let mut frame = vec![0u32; 960 * 1800];
        overlay.render(&mut frame);
        let gap = |overlay: &SlintOverlay| {
            overlay.ui.get_display_note_y() - overlay.ui.get_diagnostics_end_y()
        };
        assert_eq!(
            gap(&overlay),
            0.0,
            "nothing is between the last card and the note"
        );
        // The developer switch lives on the System tab: turning it on moves nothing here.
        let unlocked = PlayerSettings {
            developer_options: true,
            ..PlayerSettings::default()
        };
        overlay.show(&unlocked, SettingsTab::Display, None);
        overlay.render(&mut frame);
        assert_eq!(gap(&overlay), 0.0, "the Display tab has no developer rows");
    }

    fn about(updates: bool) -> About {
        About {
            version: "0.1.0".to_owned(),
            links: true,
            updates,
        }
    }

    /// A System tab in a window tall enough to show all of it.
    fn display_tab() -> SlintOverlay {
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::System);
        // A drawer is as high as the window; a dialog would stop at 680 logical pixels.
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.resize(960, 4800);
        overlay
    }

    #[test]
    fn the_about_section_names_the_version_and_opens_the_repository_and_the_check() {
        let mut overlay = display_tab();
        overlay.set_about(Some(&about(true)));
        overlay.refresh();
        assert_eq!(overlay.ui.get_app_version(), "0.1.0");
        tap(&mut overlay, ModalSpot::Repository);
        assert_eq!(overlay.take_events(), [SlintEvent::OpenRepository]);
        tap(&mut overlay, ModalSpot::CheckUpdates);
        assert_eq!(overlay.take_events(), [SlintEvent::CheckForUpdates]);
    }

    #[test]
    fn a_front_end_that_cannot_check_shows_no_check_row() {
        let mut overlay = display_tab();
        overlay.set_about(Some(&about(false)));
        overlay.refresh();
        let with_check = {
            let mut other = display_tab();
            other.set_about(Some(&about(true)));
            other.refresh();
            other.ui.get_check_row_shown()
        };
        assert!(with_check);
        assert!(!overlay.ui.get_check_row_shown());
        assert!(overlay.ui.get_about_shown(), "the version still shows");
    }

    #[test]
    fn the_automatic_update_check_switch_shows_and_edits_the_setting() {
        let mut settings = PlayerSettings::default();
        let mut overlay = display_tab();
        overlay.show(&settings, SettingsTab::System, None);
        assert!(overlay.ui.get_auto_check_updates(), "on by default");
        overlay.ui.set_auto_check_updates(false);
        overlay.store(&mut settings, true);
        assert!(!settings.auto_check_updates);
        // The check time is the app's, not an edit of the modal.
        assert_eq!(settings.last_update_check_epoch, 0);
        // A settings change from outside is shown.
        settings.auto_check_updates = true;
        overlay.show(&settings, SettingsTab::System, None);
        assert!(overlay.ui.get_auto_check_updates());
    }

    #[test]
    fn no_about_means_no_section() {
        let mut overlay = display_tab();
        overlay.refresh();
        assert!(!overlay.ui.get_about_shown(), "nothing set, nothing shown");
        overlay.set_about(Some(&about(true)));
        overlay.refresh();
        assert!(overlay.ui.get_about_shown());
        overlay.set_about(None);
        overlay.refresh();
        assert!(!overlay.ui.get_about_shown());
    }

    #[test]
    fn a_newer_release_shows_a_banner_that_opens_its_page() {
        use crate::update_check::{Release, UpdateStatus};
        let mut overlay = display_tab();
        overlay.set_about(Some(&about(true)));
        overlay.refresh();
        assert!(!overlay.ui.get_update_available());
        overlay.set_update_status(&UpdateStatus::Available(Release {
            tag: "v0.2.0".to_owned(),
        }));
        overlay.refresh();
        // The row is new: its button reports where it stands once the frame has settled.
        overlay.advance(Duration::from_millis(16));
        overlay.refresh();
        assert!(overlay.ui.get_update_available());
        assert_eq!(
            overlay.ui.get_update_banner(),
            "EasyWolf v0.2.0 is available!"
        );
        tap(&mut overlay, ModalSpot::ViewRelease);
        assert_eq!(overlay.take_events(), [SlintEvent::ViewRelease]);
        overlay.set_update_status(&UpdateStatus::UpToDate);
        overlay.refresh();
        assert!(!overlay.ui.get_update_available());
        assert_eq!(overlay.ui.get_update_status(), 2);
    }

    #[test]
    fn the_check_reports_its_progress_in_the_row() {
        use crate::update_check::UpdateStatus;
        let mut overlay = display_tab();
        overlay.set_about(Some(&about(true)));
        for (status, shown) in [
            (UpdateStatus::Unknown, 0),
            (UpdateStatus::Checking, 1),
            (UpdateStatus::UpToDate, 2),
            (UpdateStatus::Failed, 4),
        ] {
            overlay.set_update_status(&status);
            assert_eq!(overlay.ui.get_update_status(), shown, "{status:?}");
        }
    }

    #[test]
    fn a_place_past_the_last_tab_falls_back_to_the_first() {
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Audio);
        overlay.resize(SIZE.0, SIZE.1);
        let mut settings = PlayerSettings::default();
        // The fourth place is Audio, the fifth System, and a place past it falls back to the first
        // tab.
        overlay.ui.set_active_tab(3);
        assert_eq!(overlay.store(&mut settings, false), SettingsTab::Audio);
        overlay.ui.set_active_tab(4);
        assert_eq!(overlay.store(&mut settings, false), SettingsTab::System);
        overlay.ui.set_active_tab(5);
        assert_eq!(overlay.store(&mut settings, false), SettingsTab::Controls);
    }

    #[test]
    fn a_drawer_hugs_the_right_edge_and_a_dialog_floats_in_the_middle() {
        let mut overlay = overlay(&PlayerSettings::default());
        assert_eq!(overlay.presentation(), SettingsPresentation::CenteredModal);
        // The top right corner of the window: backdrop around a dialog.
        let dialog = frame(&mut overlay);
        assert!(alpha_at(&dialog, SIZE.0 - 2, 2) < 255);
        assert_eq!(alpha_at(&dialog, SIZE.0 / 2, SIZE.1 / 2), 255);
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.settle_drawer_open();
        assert_eq!(overlay.presentation(), SettingsPresentation::SideDrawer);
        let drawer = frame(&mut overlay);
        assert_eq!(
            alpha_at(&drawer, SIZE.0 - 2, 2),
            255,
            "the drawer is as high as the window"
        );
        assert_eq!(alpha_at(&drawer, SIZE.0 - 2, SIZE.1 - 2), 255);
        assert!(
            alpha_at(&drawer, 4, SIZE.1 / 2) < 255,
            "the game shows at the left"
        );
        overlay.set_presentation(SettingsPresentation::CenteredModal);
        assert!(alpha_at(&frame(&mut overlay), SIZE.0 - 2, 2) < 255);
    }

    #[test]
    fn a_press_outside_closes_a_dialog_and_a_drawer_alike() {
        let mut overlay = overlay(&PlayerSettings::default());
        for mode in [
            SettingsPresentation::CenteredModal,
            SettingsPresentation::SideDrawer,
        ] {
            overlay.set_presentation(mode);
            overlay.settle_drawer_open();
            tap(&mut overlay, ModalSpot::Outside);
            assert_eq!(overlay.take_events(), [SlintEvent::Close], "{mode:?}");
        }
    }

    #[test]
    fn the_back_hint_is_for_a_keyboard_or_a_pad() {
        let mut overlay = overlay(&PlayerSettings::default());
        let bare = frame(&mut overlay);
        overlay.set_show_key_hints(true);
        assert_ne!(frame(&mut overlay), bare, "[B] BACK shows");
        overlay.set_show_key_hints(false);
        assert_eq!(frame(&mut overlay), bare);
    }

    #[test]
    fn a_press_on_the_card_is_not_a_press_on_the_backdrop() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.refresh();
        // The middle of the card holds no widget of its own.
        overlay.dispatch_pointer(480.0, 330.0, PointerPhase::Press);
        overlay.dispatch_pointer(480.0, 330.0, PointerPhase::Release);
        assert!(!overlay.take_events().contains(&SlintEvent::Close));
        // A corner of the window is the backdrop.
        overlay.dispatch_pointer(4.0, 4.0, PointerPhase::Press);
        overlay.dispatch_pointer(4.0, 4.0, PointerPhase::Release);
        assert_eq!(overlay.take_events(), [SlintEvent::Close]);
    }

    #[test]
    fn a_slider_dragged_in_small_moves_keeps_going_and_settles_on_a_step_at_the_lift() {
        let mut settings = PlayerSettings::default();
        let mut overlay = overlay(&settings);
        overlay.refresh();
        let (left, y) = overlay.spot(ModalSpot::OpacityLeft);
        let (right, _) = overlay.spot(ModalSpot::OpacityRight);
        #[allow(clippy::cast_precision_loss)]
        let (y, mut x) = (y as f32, left as f32);
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        // The page scrolls, and a scrolling page holds a press back for a moment (to tell a drag of
        // the page from a touch of a control) before it reaches the slider.
        std::thread::sleep(Duration::from_millis(150));
        overlay.advance(Duration::from_millis(150));
        #[allow(clippy::cast_precision_loss)]
        while x < right as f32 {
            x += 3.0;
            overlay.dispatch_pointer(x, y, PointerPhase::Move);
            overlay.store(&mut settings, false);
        }
        assert!(settings.pad_opacity > 0.9, "{}", settings.pad_opacity);
        overlay.dispatch_pointer(x, y, PointerPhase::Release);
        overlay.store(&mut settings, true);
        let steps = settings.pad_opacity * 20.0;
        assert!(
            (steps - steps.round()).abs() < 1e-3,
            "{}",
            settings.pad_opacity
        );
        assert!((overlay.shown_master_volume() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_fast_forward_slider_belongs_to_the_system_tab_and_follows_a_drag() {
        assert_eq!(
            SliderKind::FastForward.tab(),
            index(SettingsTab::System.index())
        );
        let mut settings = PlayerSettings {
            developer_options: true,
            fast_forward_speed: 2,
            ..PlayerSettings::default()
        };
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.resize(960, 4800);
        overlay.settle_drawer_open();
        overlay.refresh();
        overlay.advance(Duration::from_millis(16));
        overlay.refresh();
        let track = overlay.ui.get_fast_forward_track();
        assert!(track.right > track.left, "the tile reports its track");
        let scale = overlay.scale;
        // A press at the far end of the track sets the top speed, as the slider itself would.
        overlay.dispatch_pointer(
            (track.right - SLIDER_INSET) * scale,
            track.y * scale,
            PointerPhase::Press,
        );
        overlay.dispatch_pointer(
            (track.right - SLIDER_INSET) * scale,
            track.y * scale,
            PointerPhase::Release,
        );
        overlay.store(&mut settings, true);
        assert_eq!(settings.fast_forward_speed, 10);
        // On another tab the same spot is no slider.
        overlay.show(&settings, SettingsTab::Display, None);
        assert!(overlay.slider_at(track.left + 20.0, track.y).is_none());
    }

    #[test]
    fn the_frame_has_a_translucent_backdrop_that_does_not_darken_with_each_draw() {
        let mut overlay = overlay(&PlayerSettings::default());
        let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        assert!(overlay.render(&mut frame), "the first frame is drawn");
        let corner = frame[0];
        // Premultiplied 0xAARRGGBB: the backdrop is black at a partial alpha.
        assert_eq!(corner & 0x00ff_ffff, 0);
        let alpha = corner >> 24;
        assert!(alpha > 0 && alpha < 255, "{alpha}");
        assert!(
            !overlay.render(&mut frame),
            "nothing changed, nothing is drawn"
        );

        // A change draws again over a cleared buffer, and the backdrop is as it was.
        tap(&mut overlay, ModalSpot::LeftHanded);
        assert!(overlay.render(&mut frame));
        assert_eq!(frame[0], corner);
        // The card is nearly opaque slate; the layer form is the same premultiplied pixels.
        let mut colors = vec![Color::TRANSPARENT; frame.len()];
        overlay.copy_to_layer(&mut colors);
        assert_eq!(colors[0].a, u8::try_from(alpha).unwrap());
        let middle = colors[(SIZE.1 as usize / 2) * SIZE.0 as usize + 40];
        assert_eq!(middle.a, colors[0].a, "outside the card it is the backdrop");
    }

    #[test]
    fn the_layer_takes_the_frame_as_it_was_drawn_premultiplied() {
        let mut overlay = overlay(&PlayerSettings::default());
        let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        assert!(overlay.render(&mut frame));
        let mut colors = vec![Color::TRANSPARENT; frame.len()];
        overlay.copy_to_layer(&mut colors);
        assert!(!overlay.has_fresh_frame(), "copying takes the frame");
        let translucent = frame
            .iter()
            .filter(|p| !matches!(*p >> 24, 0 | 255))
            .count();
        assert!(
            translucent > 0,
            "the backdrop and the card edge are partly clear"
        );
        for (at, (color, packed)) in colors.iter().zip(&frame).enumerate() {
            // The same bytes, not a division of them: a straight-alpha layer would differ in
            // every translucent pixel.
            assert_eq!(color.to_u32_argb(), *packed, "pixel {at}");
            assert!(color.r <= color.a && color.g <= color.a && color.b <= color.a);
        }
    }

    #[test]
    fn the_library_settings_are_a_drawer_on_a_wide_window_and_a_dialog_on_a_narrow_one() {
        use SettingsPresentation::{CenteredModal, SideDrawer};
        // A landscape phone, a desktop window and an unfolded foldable are wide.
        assert_eq!(
            SettingsPresentation::for_library(2400, 1080, 1.0),
            SideDrawer
        );
        assert_eq!(
            SettingsPresentation::for_library(1280, 720, 1.0),
            SideDrawer
        );
        assert_eq!(
            SettingsPresentation::for_library(2560, 1600, 1.0),
            SideDrawer
        );
        // A near-square foldable is 680 logical pixels across at the default size, just short of
        // the 700 a drawer needs; a smaller interface makes room for one.
        assert_eq!(
            SettingsPresentation::for_library(2156, 2344, 1.0),
            CenteredModal
        );
        assert_eq!(
            SettingsPresentation::for_library(2156, 2344, 0.75),
            SideDrawer
        );
        // A portrait phone is narrow: 1080 x 2400 is 440 logical pixels across.
        assert_eq!(
            SettingsPresentation::for_library(1080, 2400, 1.0),
            CenteredModal
        );
        // Too tall for its width, however wide it is in logical pixels.
        assert_eq!(
            SettingsPresentation::for_library(1000, 1300, 1.0),
            CenteredModal
        );
        assert_eq!(SettingsPresentation::for_library(0, 0, 1.0), CenteredModal);
    }

    #[test]
    fn a_resize_draws_the_modal_again_and_the_scale_follows_the_short_side() {
        let mut overlay = overlay(&PlayerSettings::default());
        let mut frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        assert!(overlay.render(&mut frame));
        overlay.resize(SIZE.0, SIZE.1);
        assert!(!overlay.render(&mut frame), "the same size is left alone");
        overlay.resize(1060, 2376);
        assert_eq!(overlay.size(), (1060, 2376));
        assert!((overlay.scale - 1060.0 / LOGICAL_PHONE_SHORT_SIDE).abs() < 1e-3);
        let mut tall = vec![0u32; 1060 * 2376];
        assert!(overlay.render(&mut tall));
    }

    #[test]
    fn each_form_factor_gets_a_canvas_of_its_own_proportions() {
        let normal = 1.0;
        // A dense phone, in portrait or landscape: a logical short side of 440.
        assert!((scale_for(1080, 2400, normal) - 1080.0 / 440.0).abs() < 1e-3);
        assert!((scale_for(2400, 1080, normal) - 1080.0 / 440.0).abs() < 1e-3);
        // The unfolded foldable and a tablet: 680.
        assert!((scale_for(2156, 2344, normal) - 2156.0 / 680.0).abs() < 1e-3);
        assert!((scale_for(1000, 1000, normal) - 1000.0 / 680.0).abs() < 1e-3);
        // A small window keeps one logical pixel to a pixel up to twice that.
        assert!((scale_for(960, 540, normal) - 540.0 / 520.0).abs() < 1e-3);
        assert_eq!(scale_for(640, 480, normal), 1.0);
        assert_eq!(scale_for(1600, 880, normal), 880.0 / 520.0);
        // The edge between a phone's aspect and a tablet's.
        assert!((scale_for(1000, 1700, normal) - 1000.0 / 440.0).abs() < 1e-3);
        assert!((scale_for(1000, 1690, normal) - 1000.0 / 680.0).abs() < 1e-3);
    }

    #[test]
    fn the_player_factor_applies_and_the_result_fits_the_window() {
        let base = scale_for(2156, 2344, 1.0);
        assert!((scale_for(2156, 2344, 0.75) - base * 0.75).abs() < 1e-3);
        assert!((scale_for(2156, 2344, 1.25) - base * 1.25).abs() < 1e-3);
        // A factor outside the slider is held to its ends.
        assert_eq!(scale_for(2156, 2344, 9.0), scale_for(2156, 2344, 1.5));
        assert_eq!(scale_for(2156, 2344, 0.0), scale_for(2156, 2344, 0.75));
        // A tiny window keeps a canvas the modal fits in; a huge one stops growing.
        assert_eq!(scale_for(200, 100, 0.75), 0.5);
        assert_eq!(scale_for(1500, 3000, 1.5), 4.5);
        assert_eq!(scale_for(0, 10, 1.0), 1.0);
    }

    #[test]
    fn picking_a_ui_scale_resizes_the_modal_and_is_carried_into_the_settings() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        overlay.resize(1060, 2376);
        let before = overlay.scale;
        // The player's pick, as the component holds it.
        overlay.ui.set_ui_scale(1.25);
        overlay.store(&mut settings, true);
        assert_eq!(settings.ui_scale, 1.25);
        assert!((overlay.scale - before * 1.25).abs() < 1e-3);
        assert!(overlay.has_fresh_frame(), "the modal is drawn again");
        overlay.ui.set_portrait_position(1);
        overlay.store(&mut settings, true);
        assert_eq!(settings.portrait_position, PortraitPosition::Center);
        // A reset from outside is shown and the scale follows it.
        settings.ui_scale = 0.85;
        overlay.show(&settings, SettingsTab::Display, None);
        assert!((overlay.scale - before * 0.85).abs() < 1e-3);
    }

    #[test]
    fn a_drag_on_the_page_between_the_rows_scrolls_it() {
        // A window short enough that the Display page does not fit the card.
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
        overlay.resize(1280, 400);
        let mut before = vec![0u32; 1280 * 400];
        assert!(overlay.render(&mut before));
        // A finger drags up over the page from its left padding, where no widget lies: the
        // drawer is the right 480 pixels of the window, and its page pads 12 from its edge.
        let (x, mut y) = (1280.0 - 480.0 + 6.0, 280.0);
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        overlay.advance(Duration::from_millis(16));
        while y > 120.0 {
            y -= 10.0;
            overlay.dispatch_pointer(x, y, PointerPhase::Move);
            overlay.advance(Duration::from_millis(16));
        }
        overlay.dispatch_pointer(x, y, PointerPhase::Release);
        let mut after = vec![0u32; 1280 * 400];
        assert!(overlay.render(&mut after), "the page moved");
        assert!(before != after);
        // The drag was a scroll, not a press on anything.
        assert!(overlay.take_events().is_empty());
    }

    #[test]
    fn cycling_the_ui_scale_keeps_the_backdrop_full_size_and_the_render_inside_the_buffer() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        // A drawer, whose card reaches the bottom-right corner.
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.settle_drawer_open();
        let (width, height) = (1060, 2376);
        overlay.resize(width, height);
        let mut frame = vec![0u32; width as usize * height as usize];
        assert!(overlay.render(&mut frame));
        let backdrop = frame[0];
        assert!(backdrop >> 24 > 0, "the backdrop is drawn");
        let last = frame.len() - 1;
        for pick in [1.0, 0.85, 1.15, 0.85, 1.0, 1.15] {
            settings.ui_scale = pick;
            let before = overlay.scale;
            overlay.show(&settings, SettingsTab::Display, None);
            let changed = (scale_for(width, height, pick) - before).abs() > f32::EPSILON;
            assert_eq!(
                overlay.render(&mut frame),
                changed,
                "{pick:?} redraws on a change"
            );
            // The scale went through, the buffer did not change, and the backdrop still reaches
            // the top-left corner of it (it used to shrink towards it); the drawer, at the right
            // edge, is what fills the bottom-right one.
            let wanted = scale_for(width, height, pick);
            assert!((overlay.scale - wanted).abs() < 1e-3, "{pick:?}");
            assert_eq!(overlay.size(), (width, height));
            assert_eq!(frame[0], backdrop, "{pick:?} top-left corner");
            assert_ne!(frame[last], backdrop, "{pick:?} bottom-right corner");
        }
    }

    /// A slider is the host's from the press: it takes the value at once, follows the pointer
    /// wherever it drifts across the page, and the page never scrolls under it.
    #[test]
    fn a_slider_takes_the_press_and_the_drag_at_once_and_the_page_never_sees_them() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.refresh();
        let (left, y) = overlay.spot(ModalSpot::OpacityLeft);
        let (right, _) = overlay.spot(ModalSpot::OpacityRight);
        #[allow(clippy::cast_precision_loss)]
        let (left, right, y) = (left as f32, right as f32, y as f32);
        // No time passes between the events: no 100 ms for a scroll to be told from a press.
        overlay.dispatch_pointer(right, y, PointerPhase::Press);
        assert!(
            (overlay.ui.get_pad_opacity() - 1.0).abs() < 1e-6,
            "at the press"
        );
        let before = overlay.ui.get_pad_scale();
        overlay.dispatch_pointer(left, y + 150.0, PointerPhase::Move);
        assert!(
            (overlay.ui.get_pad_opacity() - 0.1).abs() < 1e-6,
            "across the page too"
        );
        overlay.dispatch_pointer((left + right) / 2.0, y - 150.0, PointerPhase::Move);
        let middle = overlay.ui.get_pad_opacity();
        assert!(middle > 0.4 && middle < 0.7, "{middle}");
        overlay.dispatch_pointer((left + right) / 2.0, y, PointerPhase::Release);
        assert_eq!(overlay.ui.get_pad_scale(), before, "no other slider moved");
        assert!(overlay.take_events().is_empty());
        // The page stayed where it was.
        let (_, after) = overlay.spot(ModalSpot::OpacityLeft);
        #[allow(clippy::cast_precision_loss)]
        let after = after as f32;
        assert_eq!(after, y);
    }

    /// The modal does not resize under a finger that drags the size slider; it does when the
    /// finger comes up.
    #[test]
    fn dragging_the_ui_scale_defers_the_relayout_to_the_release() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        overlay.resize(2156, 2344);
        overlay.refresh();
        let scale = overlay.scale;
        let track = overlay.ui.get_ui_scale_track();
        let (y, left, right) = (track.y * scale, track.left * scale, track.right * scale);
        overlay.dispatch_pointer((left + right) / 2.0, y, PointerPhase::Press);
        overlay.store(&mut settings, false);
        for step in 1..=10u8 {
            let x = (left + right) / 2.0 + (right - (left + right) / 2.0) * f32::from(step) / 10.0;
            overlay.dispatch_pointer(x, y, PointerPhase::Move);
            overlay.store(&mut settings, false);
            assert_eq!(overlay.scale, scale, "the modal holds still at step {step}");
        }
        assert_eq!(
            settings.ui_scale, 1.5,
            "the setting and the chip move at once"
        );
        assert_eq!(overlay.ui.get_ui_scale(), 1.5);
        overlay.dispatch_pointer(right, y, PointerPhase::Release);
        overlay.store(&mut settings, true);
        assert!(
            (overlay.scale - scale_for(2156, 2344, 1.5)).abs() < 1e-3,
            "the release applies it"
        );
        assert!(overlay.scale > scale);
    }

    #[test]
    fn the_wheel_scrolls_the_page_under_the_pointer() {
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
        overlay.resize(960, 540);
        let mut before = vec![0u32; 960 * 540];
        assert!(overlay.render(&mut before));
        assert!(overlay.scroll(480, 300, 0.0, -300.0));
        let mut after = vec![0u32; 960 * 540];
        assert!(overlay.render(&mut after), "the page moved");
        assert!(before != after);
        // Back up: the page returns to where it was.
        assert!(overlay.scroll(480, 300, 0.0, 3000.0));
        let mut again = vec![0u32; 960 * 540];
        overlay.render(&mut again);
        assert!(again == before);
        assert!(overlay.take_events().is_empty());
        // Nothing to take it before the modal has a size.
        let mut unsized_overlay =
            SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Display);
        assert!(!unsized_overlay.scroll(1, 1, 0.0, -10.0));
    }

    #[test]
    fn a_drawer_slides_in_and_out_over_a_moment() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        assert_eq!(overlay.drawer_progress(), 0.0);
        assert!(overlay.is_animating());
        std::thread::sleep(Duration::from_millis(90));
        overlay.advance(Duration::from_millis(16));
        let half = overlay.drawer_progress();
        assert!(half > 0.3 && half < 1.0, "{half}");
        std::thread::sleep(Duration::from_millis(150));
        overlay.advance(Duration::from_millis(16));
        assert_eq!(overlay.drawer_progress(), 1.0);
        assert!(!overlay.has_closed() && !overlay.is_closing());
        // Out again: it is going until the slide is done.
        assert!(overlay.begin_close());
        assert!(overlay.is_closing() && !overlay.has_closed());
        assert!(!overlay.begin_close(), "once");
        std::thread::sleep(Duration::from_millis(200));
        overlay.advance(Duration::from_millis(16));
        assert_eq!(overlay.drawer_progress(), 0.0);
        assert!(overlay.has_closed());
        // A dialog goes at once: there is no slide to wait for.
        let mut dialog = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        dialog.resize(SIZE.0, SIZE.1);
        assert!(!dialog.begin_close());
    }

    /// A touch on a drawer that is coming in is aimed at where it will be, so a press at once
    /// after opening reaches what it aims at.
    #[test]
    fn a_touch_on_a_drawer_still_coming_in_lands_where_it_will_be() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        assert_eq!(overlay.drawer_progress(), 0.0);
        tap(&mut overlay, ModalSpot::LeftHanded);
        assert_eq!(overlay.drawer_progress(), 1.0);
        assert!(overlay.ui.get_left_handed());
    }

    #[test]
    fn a_swipe_to_the_right_closes_a_drawer_and_a_vertical_one_does_not() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.settle_drawer_open();
        overlay.refresh();
        // Below the bar of tabs, which a swipe cannot start from.
        let (x, y) = (SIZE.0 as f32 - 300.0, SWIPE_EXCLUDED_TOP + 20.0);
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        overlay.dispatch_pointer(x + 60.0, y + 2.0, PointerPhase::Move);
        assert!(overlay.take_events().is_empty(), "too short");
        overlay.dispatch_pointer(x + 20.0, y + 200.0, PointerPhase::Move);
        overlay.dispatch_pointer(x + 120.0, y + 200.0, PointerPhase::Move);
        assert!(overlay.take_events().is_empty(), "mostly down is a scroll");
        overlay.dispatch_pointer(x + 120.0, y + 200.0, PointerPhase::Release);
        overlay.dispatch_pointer(x, y, PointerPhase::Press);
        overlay.dispatch_pointer(x + 100.0, y + 60.0, PointerPhase::Move);
        assert!(overlay.take_events().is_empty(), "too slanted");
        overlay.dispatch_pointer(x + 200.0, y + 20.0, PointerPhase::Move);
        assert_eq!(overlay.take_events(), [SlintEvent::Close]);
        overlay.dispatch_pointer(x + 220.0, y + 20.0, PointerPhase::Release);
        assert!(overlay.take_events().is_empty(), "one close for one swipe");
        // A dialog has no such swipe.
        let mut dialog = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        dialog.resize(SIZE.0, SIZE.1);
        dialog.refresh();
        dialog.dispatch_pointer(x, y + 80.0, PointerPhase::Press);
        dialog.dispatch_pointer(x + 200.0, y + 80.0, PointerPhase::Move);
        assert!(dialog.take_events().is_empty());
    }

    /// The bounding box `(left, top, right, bottom)` of what differs between two frames.
    #[allow(clippy::cast_possible_truncation)]
    fn changed_box(before: &[u32], after: &[u32]) -> Option<(u32, u32, u32, u32)> {
        let mut found: Option<(u32, u32, u32, u32)> = None;
        for (at, (a, b)) in before.iter().zip(after).enumerate() {
            if a != b {
                let (x, y) = (at as u32 % SIZE.0, at as u32 / SIZE.0);
                found = Some(found.map_or((x, y, x, y), |(l, t, r, bt)| {
                    (l.min(x), t.min(y), r.max(x), bt.max(y))
                }));
            }
        }
        found
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_selected_row_gets_a_ring_that_moves_nothing() {
        let settings = PlayerSettings::default();
        let mut overlay = overlay(&settings);
        let plain = frame(&mut overlay);
        let track = overlay.ui.get_pad_opacity_track();
        let (before_left, before_scale) = (
            overlay.spot(ModalSpot::OpacityLeft),
            overlay.ui.get_pad_scale_track(),
        );

        // Row 1 of the Controls tab is Pad Opacity.
        overlay.show(&settings, SettingsTab::Controls, Some(1));
        assert_eq!(overlay.ui.get_focused_row(), 1);
        let ringed = frame(&mut overlay);
        let (left, top, right, bottom) = changed_box(&plain, &ringed).expect("a ring is drawn");
        // Around the opacity slider and nothing else: the row above and the one below are not touched.
        let (slider_y, scale_y) = (track.y as u32, before_scale.y as u32);
        assert!(
            top < slider_y && slider_y < bottom,
            "{top}..{bottom} holds {slider_y}"
        );
        assert!(
            bottom < scale_y,
            "the ring ends above the next row's slider: {bottom} < {scale_y}"
        );
        assert!(right - left > 100, "the ring is as wide as the row");
        // The ring is drawn over the layout: no row moved.
        assert_eq!(overlay.spot(ModalSpot::OpacityLeft), before_left);
        assert_eq!(overlay.ui.get_pad_scale_track().y, before_scale.y);

        // No row, no ring: the first frame again.
        overlay.show(&settings, SettingsTab::Controls, None);
        assert_eq!(overlay.ui.get_focused_row(), -1);
        assert!(frame(&mut overlay) == plain);
    }

    #[test]
    fn only_the_shown_tab_takes_the_focus_and_the_ring_scrolls_into_view() {
        let settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        overlay.resize(SIZE.0, SIZE.1);
        overlay.refresh();
        let (top, bottom) = (overlay.ui.get_pages_top(), overlay.ui.get_pages_bottom());
        let track_y = |overlay: &SlintOverlay| overlay.ui.get_ui_scale_track().y;
        assert!(
            track_y(&overlay) > bottom,
            "the UI scale slider starts below the page's fold"
        );

        // Row 5 of the Display tab is UI Scaling Factor.
        overlay.show(&settings, SettingsTab::Display, Some(5));
        overlay.refresh();
        let y = track_y(&overlay);
        assert!(
            top < y && y < bottom,
            "{top} < {y} < {bottom}: the page scrolled to the row"
        );

        // Back to the first row: the page returns to its top.
        overlay.show(&settings, SettingsTab::Display, Some(0));
        overlay.refresh();
        assert!(track_y(&overlay) > bottom);
    }

    #[test]
    fn a_finger_on_the_modal_takes_the_ring_away() {
        let settings = PlayerSettings::default();
        let mut overlay = overlay(&settings);
        overlay.show(&settings, SettingsTab::Controls, Some(2));
        assert_eq!(overlay.ui.get_focused_row(), 2);
        overlay.set_focused_row(None);
        assert_eq!(overlay.ui.get_focused_row(), -1);
        // A settle (a tap's release) keeps what the host last said.
        overlay.show(&settings, SettingsTab::Controls, Some(3));
        let mut edited = settings.clone();
        overlay.store(&mut edited, true);
        assert_eq!(overlay.ui.get_focused_row(), 3);
    }

    #[test]
    fn the_fast_forward_switch_and_the_gamepad_layout_reach_the_settings_and_back() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::System);
        overlay.resize(SIZE.0, SIZE.1);
        assert!(!overlay.ui.get_fast_forward_latch());
        assert_eq!(overlay.ui.get_gamepad_layout(), GAMEPAD_BOTTOM_CONFIRMS);
        overlay.ui.set_fast_forward_latch(true);
        overlay.ui.set_gamepad_layout(GAMEPAD_RIGHT_CONFIRMS);
        overlay.store(&mut settings, true);
        assert!(settings.fast_forward_latch);
        assert!(settings.pad_confirm_cancel_swap);
        settings.fast_forward_latch = false;
        settings.pad_confirm_cancel_swap = false;
        overlay.show(&settings, SettingsTab::System, None);
        assert!(!overlay.ui.get_fast_forward_latch());
        assert_eq!(overlay.ui.get_gamepad_layout(), GAMEPAD_BOTTOM_CONFIRMS);
        // Picking the same layer again changes nothing.
        overlay.store(&mut settings, true);
        assert!(!settings.pad_confirm_cancel_swap);
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn the_drawer_bounds_follow_the_scale_and_a_dialog_has_none() {
        let mut overlay = overlay(&PlayerSettings::default());
        assert_eq!(overlay.drawer_bounds(), None, "a dialog");
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        let bounds = overlay.drawer_bounds().unwrap();
        let logical = (SIZE.0 as f32 / overlay.scale * DRAWER_SHARE).min(DRAWER_MAX_WIDTH);
        let expected = (logical * overlay.scale).ceil() as u32 + DRAWER_BLEED;
        assert_eq!(bounds.width, expected);
        assert_eq!(bounds.x as u32 + bounds.width, SIZE.0);
        assert_eq!((bounds.y, bounds.height), (0, SIZE.1));
        // The card is inside the strip, to its left edge.
        assert!(bounds.width as f32 >= logical * overlay.scale);
    }

    #[test]
    fn a_drag_along_the_bar_of_tabs_does_not_close_the_drawer() {
        let mut overlay = overlay(&PlayerSettings::default());
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.settle_drawer_open();
        overlay.refresh();
        // The header, the banner and the bar of tabs: a long, flat drag to the right.
        for y in [20.0, 70.0, SWIPE_EXCLUDED_TOP - 10.0] {
            let x = SIZE.0 as f32 - 400.0;
            overlay.dispatch_pointer(x, y, PointerPhase::Press);
            overlay.dispatch_pointer(x + 150.0, y, PointerPhase::Move);
            overlay.dispatch_pointer(x + 300.0, y, PointerPhase::Move);
            assert!(!overlay.take_events().contains(&SlintEvent::Close), "y {y}");
            overlay.dispatch_pointer(x + 300.0, y, PointerPhase::Release);
            assert!(!overlay.take_events().contains(&SlintEvent::Close), "y {y}");
        }
    }

    #[test]
    fn the_theme_mode_switches_the_palette() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Display);
        overlay.resize(SIZE.0, SIZE.1);
        let light = |overlay: &SlintOverlay| overlay.ui.global::<Pal>().get_light();
        assert!(!light(&overlay));
        let mut dark_frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        overlay.render(&mut dark_frame);
        settings.theme_mode = ThemeMode::Light;
        overlay.show(&settings, SettingsTab::Display, None);
        assert!(light(&overlay));
        let mut light_frame = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        assert!(overlay.render(&mut light_frame), "drawn again");
        assert!(light_frame != dark_frame);
        // The system's theme follows what the window says; unknown is dark.
        settings.theme_mode = ThemeMode::System;
        overlay.show(&settings, SettingsTab::Display, None);
        assert!(!light(&overlay));
        overlay.set_system_light(Some(true));
        assert!(light(&overlay));
        overlay.set_system_light(Some(false));
        assert!(!light(&overlay));
        // The player's pick on the chips reaches the settings.
        overlay.ui.set_theme_mode(1);
        overlay.store(&mut settings, true);
        assert_eq!(settings.theme_mode, ThemeMode::Light);
        assert!(light(&overlay));
    }

    #[test]
    fn a_second_modal_on_the_same_thread_works() {
        let first = overlay(&PlayerSettings::default());
        let mut second = overlay(&PlayerSettings::default());
        assert!(second.refresh());
        drop(first);
    }

    #[test]
    fn every_spot_is_inside_the_window_in_the_wide_and_the_compact_layout() {
        // Windows of a desktop, a phone and a tablet-class screen, the dialog and the drawer alike.
        for (width, height) in [(960, 540), (1280, 720), (1060, 2376), (2156, 2344)] {
            let settings = PlayerSettings {
                developer_options: true,
                ..PlayerSettings::default()
            };
            let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
            overlay.resize(width, height);
            overlay.refresh();
            let mut seen = Vec::new();
            for which in [
                ModalSpot::CloseX,
                ModalSpot::Reset,
                ModalSpot::Return,
                ModalSpot::Close,
                ModalSpot::LeftHanded,
                ModalSpot::OpacityLeft,
                ModalSpot::OpacityRight,
                ModalSpot::Outside,
            ] {
                let (x, y) = overlay.spot(which);
                let inside = (0..i32::try_from(width).unwrap()).contains(&x)
                    && (0..i32::try_from(height).unwrap()).contains(&y);
                assert!(inside, "{which:?} at ({x}, {y}) of {width}x{height}");
                seen.push((x, y));
            }
            // The buttons do not sit on one another.
            for (a, b) in [(1, 2), (1, 3), (2, 3), (0, 3)] {
                assert_ne!(seen[a], seen[b], "{width}x{height}");
            }
        }
    }

    #[test]
    fn the_buttons_work_in_the_compact_layout_too() {
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        overlay.resize(1060, 2376);
        for (which, event) in [
            (ModalSpot::Return, SlintEvent::ReturnToLauncher),
            (ModalSpot::Reset, SlintEvent::ResetTab),
            (ModalSpot::Close, SlintEvent::Close),
            (ModalSpot::CloseX, SlintEvent::Close),
        ] {
            tap(&mut overlay, which);
            assert_eq!(overlay.take_events(), [event], "{which:?}");
        }
    }

    #[test]
    fn a_switch_works_on_the_compact_layout_too() {
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
        overlay.resize(1060, 2376);
        tap(&mut overlay, ModalSpot::LeftHanded);
        overlay.store(&mut settings, true);
        assert!(settings.left_handed);
    }

    /// The frame of `overlay` at `(width, height)`, as straight pixels.
    fn frame_of(overlay: &mut SlintOverlay, width: u32, height: u32) -> Vec<u32> {
        let mut frame = vec![0u32; width as usize * height as usize];
        overlay.refresh();
        overlay.render(&mut frame);
        frame
    }

    #[test]
    fn a_drawer_is_480_logical_pixels_wide_on_the_right_edge_and_as_high_as_the_window() {
        let (width, height) = (1280u32, 720u32);
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        overlay.set_presentation(SettingsPresentation::SideDrawer);
        overlay.settle_drawer_open();
        overlay.resize(width, height);
        let frame = frame_of(&mut overlay, width, height);
        let at = |x: u32, y: u32| frame[(y * width + x) as usize];
        let scrim = at(10, height / 2);
        assert!(scrim >> 24 > 0 && scrim >> 24 < 0xFF, "a translucent scrim");
        // The drawer is opaque from its left edge to the window's right edge, top to bottom:
        // 480 logical pixels of the window's scale wide.
        let scale = scale_for(width, height, 1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let left_edge = width - (480.0 * scale).round() as u32;
        for y in [0, height / 2, height - 1] {
            assert_eq!(at(width - 1, y) >> 24, 0xFF, "right edge at {y}");
            assert_eq!(at(left_edge + 30, y) >> 24, 0xFF, "inside, at {y}");
        }
        assert_eq!(
            at(left_edge - 4, height / 2),
            scrim,
            "the scrim ends at the drawer"
        );
        assert_eq!(at(width / 4, 5), scrim);
        // Its two left corners are rounded: the very corner pixels show the scrim still.
        assert_eq!(at(left_edge, 0), scrim);
        assert_eq!(at(left_edge, height - 1), scrim);
    }

    #[test]
    fn a_narrow_window_gets_a_dialog_inset_by_a_margin_and_no_bottom_sheet() {
        let (width, height) = (1060u32, 2376u32);
        let mut overlay = SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
        overlay.resize(width, height);
        let frame = frame_of(&mut overlay, width, height);
        let at = |x: u32, y: u32| frame[(y * width + x) as usize];
        let scrim = at(10, 10);
        assert!(scrim >> 24 > 0 && scrim >> 24 < 0xFF);
        // At the phone's scale the window is 440 logical pixels wide: the dialog is 416 of them,
        // 12 from each side, and 680 high, in the middle of the height.
        let scale = scale_for(width, height, 1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let dialog_height = (680.0 * scale).round() as u32;
        let top = (height - dialog_height) / 2;
        assert_eq!(at(width / 2, top - 8), scrim, "scrim above the dialog");
        assert_eq!(at(width / 2, height / 2) >> 24, 0xFF, "the dialog");
        assert_eq!(at(10, height / 2), scrim, "a margin at the left");
        assert_eq!(at(width - 10, height / 2), scrim, "and at the right");
        assert_eq!(
            at(width / 2, height - 1),
            scrim,
            "no sheet across the bottom"
        );
        // All four corners are rounded.
        assert_eq!(at(30, top), scrim);
        assert_eq!(at(width - 30, top + dialog_height - 1), scrim);
    }

    #[test]
    fn a_press_beside_the_card_closes_it_and_one_on_it_does_not() {
        for (width, height, outside, inside, mode) in [
            // A drawer: the game to the left of it; its header (empty near its middle).
            (
                1280,
                720,
                (100.0, 400.0),
                (900.0, 40.0),
                SettingsPresentation::SideDrawer,
            ),
            // A dialog: the game above it; its middle.
            (
                1060,
                2376,
                (500.0, 300.0),
                (700.0, 1200.0),
                SettingsPresentation::CenteredModal,
            ),
        ] {
            let mut overlay =
                SlintOverlay::new(&PlayerSettings::default(), &[], SettingsTab::Controls);
            overlay.set_presentation(mode);
            overlay.settle_drawer_open();
            overlay.resize(width, height);
            overlay.refresh();
            overlay.dispatch_pointer(inside.0, inside.1, PointerPhase::Press);
            overlay.dispatch_pointer(inside.0, inside.1, PointerPhase::Release);
            assert_eq!(overlay.take_events(), [], "{width}x{height}: on the drawer");
            overlay.dispatch_pointer(outside.0, outside.1, PointerPhase::Press);
            overlay.dispatch_pointer(outside.0, outside.1, PointerPhase::Release);
            assert_eq!(
                overlay.take_events(),
                [SlintEvent::Close],
                "{width}x{height}: beside the drawer"
            );
        }
    }

    #[test]
    fn the_dpad_style_is_shown_and_carried_back() {
        for (style, index) in [
            (DpadStyle::Cross4Way, 0),
            (DpadStyle::Octagon8Way, 1),
            (DpadStyle::Joystick, 2),
            (DpadStyle::DynamicJoystick, 3),
        ] {
            let mut settings = PlayerSettings {
                dpad_style: style,
                ..PlayerSettings::default()
            };
            let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
            assert_eq!(overlay.ui.get_dpad_style(), index, "{style:?} is shown");
            // Read back unchanged: nothing is an edit.
            let before = settings.clone();
            overlay.store(&mut settings, true);
            assert_eq!(settings, before);
        }
        // The player's pick on the chips, as the component holds it, lands in the settings and
        // only that.
        let mut settings = PlayerSettings::default();
        let mut overlay = SlintOverlay::new(&settings, &[], SettingsTab::Controls);
        overlay.ui.set_dpad_style(2);
        overlay.store(&mut settings, true);
        assert_eq!(
            settings,
            PlayerSettings {
                dpad_style: DpadStyle::Joystick,
                ..PlayerSettings::default()
            }
        );
        // An index outside the chips is no pick.
        overlay.ui.set_dpad_style(9);
        overlay.store(&mut settings, true);
        assert_eq!(settings.dpad_style, DpadStyle::Joystick);
        // A reset from outside is shown.
        settings.dpad_style = DpadStyle::DynamicJoystick;
        overlay.show(&settings, SettingsTab::Controls, None);
        assert_eq!(overlay.ui.get_dpad_style(), 3);
    }
}
