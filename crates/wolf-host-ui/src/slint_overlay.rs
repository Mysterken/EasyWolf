//! The settings modal drawn by Slint: the Material 3 component of `ui/settings/modal.slint`, rendered
//! by Slint's software renderer into a pixel buffer the overlay layer takes.
//!
//! Slint owns no window, event loop or GPU context here. The host gives it a size and pointer
//! events, and takes pixels; what the player edits is carried to and from
//! [`PlayerSettings`] by `SlintOverlay::load` and [`SlintOverlay::store`], and what the player
//! presses (close, return to the launcher, reset, the diagnostic panel) comes out of
//! [`SlintOverlay::take_events`]. Nothing here reads a file, and the only clock is the monotonic one
//! Slint's animations and touch kinetics run on (stepped by the host on wasm, which has none).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor};
use slint::platform::{
    PointerEventButton, WindowAdapter, WindowEvent, update_timers_and_animations,
};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};
use wolf_render::Color;
use wolf_render::overlay::HudBounds;

mod card;
mod gamepad;
mod policy;
use policy::{key_codes, set_key_model, set_soundfont_model};
mod slider;

#[cfg(test)]
use slider::SLIDER_INSET;
pub(crate) use slider::SliderKind;
mod cues;
mod info;

use card::{DRAWER_MAX_WIDTH, DRAWER_SHARE, DrawerSlide};
pub use gamepad::{GamepadPickerView, GamepadRemapRow};

use crate::settings_overlay::pages::Pages;
use crate::settings_overlay::{Setting, SettingsTab, locked_keys};
use crate::slint_platform;
use crate::slint_ui::{Glide, Pal, SettingsModal, Spot};
use wolf_host::pack_config::{SettingsPolicy, TargetPlatform};
use wolf_host::settings::{
    CameraSmoothing, DpadStyle, FilterMode, HudCorner, HudMode, PadLayout, PlayerSettings,
    PortraitPosition, ScaleMode, SoundFontChoice, TapDashMode, ThemeMode, UiSize, VsyncMode,
    is_plain_file_name,
};
use wolf_host::ui_feedback::{CueQueue, UiCue};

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

/// The logical short side a desktop (or a browser on one) is laid out at under
/// [`UiPreset::Desktop`], whatever the monitor: a 1080p screen is 1.5x, 1440p 2x, 4K 3x.
const LOGICAL_DESKTOP_SCREEN_SHORT_SIDE: f32 = 720.0;
/// The least scale of [`UiPreset::Desktop`]: a window smaller than the logical side is not
/// shrunk, so the interface stays legible.
const DESKTOP_MIN_SCALE: f32 = 1.0;

/// How the interface is laid out for the platform the process runs on.
///
/// A window's size alone cannot tell a 1920x1080 desktop monitor from a dense landscape phone (both
/// are over 900 pixels across their short side and wider than 1.7:1), and the two want canvases
/// of very different logical size. The front end of a platform says which it is, once at startup
/// ([`set_ui_preset`]); the default guesses from the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiPreset {
    /// Guesses from the window: a dense and long one is a phone's, a dense and squarer one a
    /// tablet's, a small one a desktop window's. What a touch front end runs on.
    #[default]
    Adaptive = 0,
    /// A desktop or laptop screen of any size: the canvas follows the window's short side at
    /// `LOGICAL_DESKTOP_SCREEN_SHORT_SIDE` logical pixels, never below 1:1.
    Desktop = 1,
}

/// The process's preset, as [`UiPreset`]'s discriminant.
static UI_PRESET: AtomicU8 = AtomicU8::new(UiPreset::Adaptive as u8);

/// Sets the layout preset of the platform; call it once at startup, before any window is laid out.
pub fn set_ui_preset(preset: UiPreset) {
    UI_PRESET.store(preset as u8, Ordering::Relaxed);
}

/// The layout preset in force.
pub fn ui_preset() -> UiPreset {
    match UI_PRESET.load(Ordering::Relaxed) {
        1 => UiPreset::Desktop,
        _ => UiPreset::Adaptive,
    }
}

/// The scale factor of a `width` x `height` window with the player's `ui_scale` (the factor of a
/// [`UiSize`]: 0.85, 1.0 or 1.20; any other factor snaps to the nearest) under the process's
/// [`UiPreset`]: see `scale_with`.
pub fn scale_for(width: u32, height: u32, ui_scale: f32) -> f32 {
    scale_with(ui_preset(), width, height, ui_scale)
}

/// [`scale_for`] under `preset`: a base that gives each form factor (a phone, a foldable or
/// tablet, a desktop window or screen) a canvas of natural proportions, times the player's factor,
/// kept so that the modal fits the window.
pub(crate) fn scale_with(preset: UiPreset, width: u32, height: u32, ui_scale: f32) -> f32 {
    if width == 0 || height == 0 {
        return 1.0;
    }
    // Pixel counts are far below f32's exact range.
    #[allow(clippy::cast_precision_loss)]
    let (short, long) = (width.min(height) as f32, width.max(height) as f32);
    let aspect = long / short.max(1.0);
    let base = if preset == UiPreset::Desktop {
        (short / LOGICAL_DESKTOP_SCREEN_SHORT_SIDE).max(DESKTOP_MIN_SCALE)
    } else if short >= DENSE_SHORT_SIDE && aspect >= PHONE_ASPECT {
        short / LOGICAL_PHONE_SHORT_SIDE
    } else if short >= DENSE_SHORT_SIDE {
        short / LOGICAL_TABLET_SHORT_SIDE
    } else {
        (short / LOGICAL_DESKTOP_SHORT_SIDE).clamp(SMALL_WINDOW_SCALE.0, SMALL_WINDOW_SCALE.1)
    };
    let user = UiSize::from_scale(ui_scale).scale();
    (base * user)
        .min(short / MIN_LOGICAL_SIDE)
        .clamp(SCALE_RANGE.0, SCALE_RANGE.1)
}

/// A swipe to the right dismisses the drawer from this far, if it runs more along than across by
/// this much: a deliberate drag, not the slip of a finger scrolling something.
const SWIPE_DISTANCE: f32 = 96.0;
const SWIPE_RATIO: f32 = 2.0;
/// The top of a drawer, in logical pixels: the header (56), the profile banner (32) and the bar of
/// tabs (54). The bar scrolls sideways, so a press that starts here is never the start of a swipe
/// that dismisses the drawer.
const SWIPE_EXCLUDED_TOP: f32 = 142.0;
/// The same on a flat sheet, which has the header alone above its rows.
const SWIPE_EXCLUDED_TOP_FLAT: f32 = 56.0;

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// The System tab's "Export Logs" button.
    ExportLogs,
    /// One of the creator's links of the System tab (`[[branding.links]]`): the address, which the
    /// manifest checked to be `http(s)`.
    OpenUrl(String),
    /// The Storage card's "Change Games Folder" button.
    ChangeGamesFolder,
    /// The Storage card's "Use Default Games Folder" button.
    UseDefaultGamesFolder,
    /// "Bind" (or "Cancel" while it waits) of line `n` of the Controls tab's gamepad list.
    GamepadBind(usize),
    /// The Hold / Toggle pill of line `n` of the gamepad list.
    GamepadMode(usize),
    /// "Clear" of line `n` of the gamepad list.
    GamepadClear(usize),
    /// "Reset" of the gamepad list.
    GamepadReset,
    /// "+ Add Key" of the gamepad list: opens the key picker, or closes it.
    GamepadAddKey,
    /// Chip `n` of the gamepad list's key picker.
    GamepadPickerPick(usize),
    /// Category tab `n` of the gamepad list's key picker.
    GamepadPickerTab(usize),
    /// A tap on the key picker's "Type or press key..." box.
    GamepadPickerQuery,
    /// "Customize Touch Layout" of the Controls tab.
    TouchEditor,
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
    /// The page `focused_row` counts in on a flat sheet, `-1` for none.
    focus_tab: i32,
    /// The row a pad or a keyboard has selected, as the page numbers its rows; `-1` for none.
    focused_row: i32,
    pad_layout: i32,
    dpad_style: i32,
    pad_opacity: f32,
    pad_scale: f32,
    left_handed: bool,
    haptics: bool,
    tap_assist: bool,
    tap_to_walk: bool,
    tap_dash_mode: i32,
    tap_to_interact: bool,
    probe_taps: bool,
    margin_taps: bool,
    long_press_ms: f32,
    swipe_step_mm: f32,
    two_finger_cancel: bool,
    quick_bar: bool,
    extend_map: bool,
    scale_mode: i32,
    texture_filter: i32,
    hud_mode: i32,
    hud_corner: i32,
    ui_size: i32,
    theme_mode: i32,
    portrait_position: i32,
    vsync_mode: i32,
    frame_interpolation: bool,
    subpixel_scrolling: bool,
    camera_smoothing: i32,
    master_volume: f32,
    bgm_volume: f32,
    se_volume: f32,
    ui_sounds: bool,
    soundfont: i32,
    developer_options: bool,
    no_clip: bool,
    fast_forward: f32,
    fast_forward_latch: bool,
    gamepad_layout: i32,
    /// The places in the key list ([`key_codes`]) of the keys Confirm, Cancel and Sub bind.
    key_confirm: i32,
    key_cancel: i32,
    key_sub: i32,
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
/// In the order of the component's `dpad-style` chips: Automatic, 4-Way, 8-Way, Joystick, Dynamic
/// Joystick.
const DPAD_STYLES: [DpadStyle; 5] = [
    DpadStyle::Automatic,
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
/// In the order of the component's `tap-dash-mode` chips: Off, Double-Tap, Auto Far.
const TAP_DASH_MODES: [TapDashMode; 3] = [
    TapDashMode::Off,
    TapDashMode::DoubleTap,
    TapDashMode::AutoFar,
];
const PORTRAIT_POSITIONS: [PortraitPosition; 2] = [PortraitPosition::Top, PortraitPosition::Center];
const VSYNC_MODES: [VsyncMode; 4] = [
    VsyncMode::AutoVsync,
    VsyncMode::Mailbox,
    VsyncMode::FifoRelaxed,
    VsyncMode::Immediate,
];
const CAMERA_SMOOTHINGS: [CameraSmoothing; 3] = [
    CameraSmoothing::Off,
    CameraSmoothing::Subtle,
    CameraSmoothing::Smooth,
];

/// A slider's value as the component holds it: its units over this (fractions are shown for the
/// percentages, whole numbers for the milliseconds and the multiplier).
fn per_unit(setting: Setting) -> f32 {
    match setting {
        Setting::LongPress | Setting::SwipeStep | Setting::FastForward => 1.0,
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
        keys: &[u32],
        tab: SettingsTab,
        (focus_tab, focused_row): (i32, i32),
    ) -> Self {
        let slider = |setting: Setting| setting.units(settings) / per_unit(setting);
        let soundfont = match &settings.soundfont {
            SoundFontChoice::Builtin => 0,
            SoundFontChoice::File(chosen) => place(chosen, names),
        };
        Self {
            tab: index(tab.index()),
            focus_tab,
            focused_row,
            pad_layout: place(&settings.pad_layout, &PAD_LAYOUTS),
            dpad_style: place(&settings.dpad_style, &DPAD_STYLES),
            pad_opacity: slider(Setting::PadOpacity),
            pad_scale: slider(Setting::PadScale),
            left_handed: settings.left_handed,
            haptics: settings.haptics,
            tap_assist: settings.tap_assist,
            tap_to_walk: settings.tap_to_walk,
            tap_dash_mode: place(&settings.tap_dash_mode, &TAP_DASH_MODES),
            tap_to_interact: settings.tap_to_interact,
            probe_taps: settings.probe_taps,
            margin_taps: settings.margin_taps,
            long_press_ms: slider(Setting::LongPress),
            swipe_step_mm: slider(Setting::SwipeStep),
            two_finger_cancel: settings.two_finger_cancel,
            quick_bar: settings.quick_bar,
            extend_map: settings.extend_map,
            scale_mode: place(&settings.scale_mode, &SCALE_MODES),
            texture_filter: place(&settings.filter_mode, &FILTERS),
            hud_mode: place(&settings.hud_mode, &HUD_MODES),
            hud_corner: place(&settings.hud_corner, &HUD_CORNERS),
            ui_size: place(&UiSize::from_scale(settings.ui_scale), &UiSize::ALL),
            theme_mode: place(&settings.theme_mode, &THEME_MODES),
            portrait_position: place(&settings.portrait_position, &PORTRAIT_POSITIONS),
            vsync_mode: place(&settings.vsync_mode, &VSYNC_MODES),
            frame_interpolation: settings.frame_interpolation,
            subpixel_scrolling: settings.subpixel_scrolling,
            camera_smoothing: place(&settings.camera_smoothing, &CAMERA_SMOOTHINGS),
            master_volume: slider(Setting::MasterVolume),
            bgm_volume: slider(Setting::BgmVolume),
            se_volume: slider(Setting::SeVolume),
            ui_sounds: settings.ui_sounds,
            soundfont,
            developer_options: settings.developer_options,
            no_clip: settings.no_clip,
            fast_forward: slider(Setting::FastForward),
            fast_forward_latch: settings.fast_forward_latch,
            gamepad_layout: gamepad_layout(settings.pad_confirm_cancel_swap),
            key_confirm: place(&settings.key_confirm, keys),
            key_cancel: place(&settings.key_cancel, keys),
            key_sub: place(&settings.key_sub, keys),
            show_collision: settings.show_collision,
            show_event_ids: settings.show_event_ids,
            auto_check_updates: settings.auto_check_updates,
        }
    }

    fn of_ui(ui: &SettingsModal) -> Self {
        Self {
            tab: ui.get_active_tab(),
            focus_tab: ui.get_focus_tab(),
            focused_row: ui.get_focused_row(),
            pad_layout: ui.get_pad_layout(),
            dpad_style: ui.get_dpad_style(),
            pad_opacity: ui.get_pad_opacity(),
            pad_scale: ui.get_pad_scale(),
            left_handed: ui.get_left_handed(),
            haptics: ui.get_haptics(),
            tap_assist: ui.get_tap_assist(),
            tap_to_walk: ui.get_tap_to_walk(),
            tap_dash_mode: ui.get_tap_dash_mode(),
            tap_to_interact: ui.get_tap_to_interact(),
            probe_taps: ui.get_probe_taps(),
            margin_taps: ui.get_margin_taps(),
            long_press_ms: ui.get_long_press_ms(),
            swipe_step_mm: ui.get_swipe_step_mm(),
            two_finger_cancel: ui.get_two_finger_cancel(),
            quick_bar: ui.get_quick_bar(),
            extend_map: ui.get_extend_map(),
            scale_mode: ui.get_scale_mode(),
            texture_filter: ui.get_texture_filter(),
            hud_mode: ui.get_hud_mode(),
            hud_corner: ui.get_hud_corner(),
            ui_size: ui.get_ui_size(),
            theme_mode: ui.get_theme_mode(),
            portrait_position: ui.get_portrait_position(),
            vsync_mode: ui.get_vsync_mode(),
            frame_interpolation: ui.get_frame_interpolation(),
            subpixel_scrolling: ui.get_subpixel_scrolling(),
            camera_smoothing: ui.get_camera_smoothing(),
            master_volume: ui.get_master_volume(),
            bgm_volume: ui.get_bgm_volume(),
            se_volume: ui.get_se_volume(),
            ui_sounds: ui.get_ui_sounds(),
            soundfont: ui.get_soundfont_index(),
            developer_options: ui.get_developer_options(),
            no_clip: ui.get_no_clip(),
            fast_forward: ui.get_fast_forward(),
            fast_forward_latch: ui.get_fast_forward_latch(),
            gamepad_layout: ui.get_gamepad_layout(),
            key_confirm: ui.get_key_confirm_index(),
            key_cancel: ui.get_key_cancel_index(),
            key_sub: ui.get_key_sub_index(),
            show_collision: ui.get_show_collision(),
            show_event_ids: ui.get_show_event_ids(),
            auto_check_updates: ui.get_auto_check_updates(),
        }
    }

    /// Writes into the component what differs from `shown`, the values it already holds: a
    /// property that is left alone keeps a drag on it going.
    #[allow(
        clippy::cognitive_complexity,
        reason = "a flat table: one `put!` line per settings field of the modal"
    )]
    fn show_in(&self, shown: &Self, ui: &SettingsModal) {
        macro_rules! put {
            ($field:ident, $set:ident) => {
                if self.$field != shown.$field {
                    ui.$set(self.$field);
                }
            };
        }
        put!(tab, set_active_tab);
        put!(focus_tab, set_focus_tab);
        put!(focused_row, set_focused_row);
        put!(pad_layout, set_pad_layout);
        put!(dpad_style, set_dpad_style);
        put!(pad_opacity, set_pad_opacity);
        put!(pad_scale, set_pad_scale);
        put!(left_handed, set_left_handed);
        put!(haptics, set_haptics);
        put!(tap_assist, set_tap_assist);
        put!(tap_to_walk, set_tap_to_walk);
        put!(tap_dash_mode, set_tap_dash_mode);
        put!(tap_to_interact, set_tap_to_interact);
        put!(probe_taps, set_probe_taps);
        put!(margin_taps, set_margin_taps);
        put!(long_press_ms, set_long_press_ms);
        put!(swipe_step_mm, set_swipe_step_mm);
        put!(two_finger_cancel, set_two_finger_cancel);
        put!(quick_bar, set_quick_bar);
        put!(extend_map, set_extend_map);
        put!(scale_mode, set_scale_mode);
        put!(texture_filter, set_texture_filter);
        put!(hud_mode, set_hud_mode);
        put!(hud_corner, set_hud_corner);
        put!(ui_size, set_ui_size);
        put!(theme_mode, set_theme_mode);
        put!(portrait_position, set_portrait_position);
        put!(vsync_mode, set_vsync_mode);
        put!(frame_interpolation, set_frame_interpolation);
        put!(subpixel_scrolling, set_subpixel_scrolling);
        put!(camera_smoothing, set_camera_smoothing);
        put!(master_volume, set_master_volume);
        put!(bgm_volume, set_bgm_volume);
        put!(se_volume, set_se_volume);
        put!(ui_sounds, set_ui_sounds);
        put!(soundfont, set_soundfont_index);
        put!(developer_options, set_developer_options);
        put!(no_clip, set_no_clip);
        put!(fast_forward, set_fast_forward);
        put!(fast_forward_latch, set_fast_forward_latch);
        put!(gamepad_layout, set_gamepad_layout);
        put!(key_confirm, set_key_confirm_index);
        put!(key_cancel, set_key_cancel_index);
        put!(key_sub, set_key_sub_index);
        put!(show_collision, set_show_collision);
        put!(show_event_ids, set_show_event_ids);
        put!(auto_check_updates, set_auto_check_updates);
    }

    /// Carries into `settings` what the player changed in the component since `loaded` was
    /// written: only those fields, and a slider lands on the step nearest to where it was left.
    /// A key row is not bound to a key of `locked`, which a lock holds on another row.
    #[allow(
        clippy::cognitive_complexity,
        reason = "a flat table: one line per settings field of the modal"
    )]
    fn edit(
        &self,
        loaded: &Self,
        names: &[String],
        keys: (&[u32], &[u32]),
        settings: &mut PlayerSettings,
    ) {
        macro_rules! flag {
            ($field:ident => $target:expr) => {
                if self.$field != loaded.$field {
                    $target = self.$field;
                }
            };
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
        choice!(tap_dash_mode, TAP_DASH_MODES, settings.tap_dash_mode);
        flag!(tap_to_interact, Setting::TapToInteract);
        flag!(probe_taps, Setting::ProbeTaps);
        flag!(margin_taps, Setting::MarginTaps);
        slider!(long_press_ms, Setting::LongPress);
        slider!(swipe_step_mm, Setting::SwipeStep);
        flag!(two_finger_cancel, Setting::TwoFingerCancel);
        flag!(quick_bar, Setting::QuickBar);
        flag!(extend_map, Setting::ExtendMap);
        choice!(scale_mode, SCALE_MODES, settings.scale_mode);
        choice!(texture_filter, FILTERS, settings.filter_mode);
        choice!(hud_mode, HUD_MODES, settings.hud_mode);
        choice!(hud_corner, HUD_CORNERS, settings.hud_corner);
        if self.ui_size != loaded.ui_size
            && let Some(size) = pick(self.ui_size, &UiSize::ALL)
        {
            settings.ui_scale = size.scale();
        }
        choice!(theme_mode, THEME_MODES, settings.theme_mode);
        choice!(
            portrait_position,
            PORTRAIT_POSITIONS,
            settings.portrait_position
        );
        choice!(vsync_mode, VSYNC_MODES, settings.vsync_mode);
        flag!(frame_interpolation => settings.frame_interpolation);
        flag!(subpixel_scrolling => settings.subpixel_scrolling);
        choice!(
            camera_smoothing,
            CAMERA_SMOOTHINGS,
            settings.camera_smoothing
        );
        slider!(master_volume, Setting::MasterVolume);
        slider!(bgm_volume, Setting::BgmVolume);
        slider!(se_volume, Setting::SeVolume);
        flag!(ui_sounds, Setting::UiSounds);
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
        self.edit_keys(loaded, keys.0, keys.1, settings);
        flag!(show_collision, Setting::ShowCollision);
        flag!(show_event_ids, Setting::ShowEventIds);
        flag!(auto_check_updates, Setting::AutoCheckUpdates);
    }
}

impl Values {
    /// The places of the Confirm, Cancel and Sub keys in the key list.
    fn keys(&self) -> [i32; 3] {
        [self.key_confirm, self.key_cancel, self.key_sub]
    }

    /// Binds the key the player stepped a key row to, from the key list `keys`. A key another row
    /// holds is swapped as on the built-in modal ([`Setting::set_key`]): that row takes the
    /// edited row's previous key. A key of `locked` is passed over: swapping it away would leave
    /// two rows on it once the lock is applied again.
    fn edit_keys(
        &self,
        loaded: &Self,
        keys: &[u32],
        locked: &[u32],
        settings: &mut PlayerSettings,
    ) {
        let rows = [Setting::KeyConfirm, Setting::KeyCancel, Setting::KeySub];
        for ((row, now), before) in rows.into_iter().zip(self.keys()).zip(loaded.keys()) {
            if now != before
                && let Some(code) = pick(now, keys)
                && !locked.contains(&code)
            {
                row.set_key(settings, code);
            }
        }
    }
}

/// See the [module](self).
pub struct SlintOverlay {
    window: Rc<MinimalSoftwareWindow>,
    ui: SettingsModal,
    events: Rc<RefCell<Vec<SlintEvent>>>,
    /// The addresses of the creator's links, in the order of their rows.
    link_urls: Rc<RefCell<Vec<String>>>,
    /// Where the buttons of those links are, as the component last reported them.
    link_spots: Rc<RefCell<Vec<Spot>>>,
    /// The Controls tab's gamepad remapping list.
    gamepad: gamepad::GamepadList,
    /// What the component holds, as far as the host knows.
    shown: Values,
    /// The SoundFont names the component offers, in its order.
    names: Vec<String>,
    /// The keys the key steppers offer, in their order ([`key_codes`]).
    key_codes: Vec<u32>,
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
    /// What the modal may show and edit.
    policy: SettingsPolicy,
    /// The shape `policy` gives the modal.
    pages: Pages,
    /// The row the host last asked to ring, as the built-in overlay numbers the rows of its page
    /// (`SettingsOverlay::selected_row`).
    focused: Option<usize>,
    /// The sounds and touches the player's moves in the modal asked for ([`Self::take_ui_cues`]).
    cues: CueQueue,
    /// Whether the highlights and the pages glide: from the first frame drawn on, so that a modal
    /// that opens on a tab shows it in place.
    glide: Glide,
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
    /// The first overlay of a thread installs Slint's platform for it. It shows everything, as for
    /// an unpackaged game.
    pub fn new(settings: &PlayerSettings, soundfonts: &[String], tab: SettingsTab) -> Self {
        Self::with_policy(
            settings,
            soundfonts,
            tab,
            SettingsPolicy::unpackaged(TargetPlatform::Desktop),
        )
    }

    /// [`Self::new`] for a modal that shows and edits what `policy` allows: the rows it hides are
    /// not there, the tabs left with nothing are dropped, and what is left of a small set is one
    /// flat sheet with no tab bar.
    pub fn with_policy(
        settings: &PlayerSettings,
        soundfonts: &[String],
        tab: SettingsTab,
        policy: SettingsPolicy,
    ) -> Self {
        slint_platform::install();
        let ui = SettingsModal::new().expect("the settings modal is instantiated");
        slint_platform::use_system_fonts_where_needed(&ui.global::<wolf_ui::Typeface<'_>>());
        let window = slint_platform::take_new_window();
        let events = Rc::new(RefCell::new(Vec::new()));
        let on = |event: SlintEvent| {
            let events = Rc::clone(&events);
            move || events.borrow_mut().push(event.clone())
        };
        ui.on_close_clicked(on(SlintEvent::Close));
        ui.on_return_to_launcher_clicked(on(SlintEvent::ReturnToLauncher));
        ui.on_reset_tab_clicked(on(SlintEvent::ResetTab));
        ui.on_open_diagnostic_panel_clicked(on(SlintEvent::OpenDiagnostic));
        ui.on_open_repository_clicked(on(SlintEvent::OpenRepository));
        ui.on_check_updates_clicked(on(SlintEvent::CheckForUpdates));
        ui.on_view_release_clicked(on(SlintEvent::ViewRelease));
        ui.on_export_logs_clicked(on(SlintEvent::ExportLogs));
        ui.on_change_games_folder_clicked(on(SlintEvent::ChangeGamesFolder));
        ui.on_use_default_games_folder_clicked(on(SlintEvent::UseDefaultGamesFolder));
        let gamepad = gamepad::GamepadList::wire(&ui, &events);
        ui.on_touch_editor_clicked(on(SlintEvent::TouchEditor));
        let link_urls = Rc::new(RefCell::new(Vec::new()));
        let link_spots = Rc::new(RefCell::new(Vec::new()));
        {
            let spots = Rc::clone(&link_spots);
            ui.on_link_placed(move |at, spot| {
                let Ok(at) = usize::try_from(at) else { return };
                let mut spots = spots.borrow_mut();
                if spots.len() <= at {
                    spots.resize(at + 1, Spot::default());
                }
                spots[at] = spot;
            });
        }
        {
            let (events, urls) = (Rc::clone(&events), Rc::clone(&link_urls));
            ui.on_open_link_clicked(move |at| {
                let url = usize::try_from(at)
                    .ok()
                    .and_then(|at| urls.borrow().get(at).cloned());
                events.borrow_mut().extend(url.map(SlintEvent::OpenUrl));
            });
        }
        let names = soundfont_names(settings, soundfonts);
        set_soundfont_model(&ui, &names);
        let key_codes = key_codes(settings);
        set_key_model(&ui, &key_codes);
        let mut overlay = Self {
            shown: Values::of_ui(&ui),
            window,
            ui,
            events,
            link_urls,
            link_spots,
            gamepad,
            names,
            key_codes,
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
            pages: Pages::of(&policy),
            policy,
            focused: None,
            cues: CueQueue::new(),
            glide: Glide::Off,
        };
        overlay.push_policy();
        overlay.show(settings, tab, None);
        // Opening the modal is one thud, not the steps of setting it up.
        overlay.announce_sheet();
        overlay
    }

    /// Makes a modal that has been closed ready to open again on `tab`, as [`Self::new`] would
    /// leave a new one, without making the component and its frame buffer again: nothing is held
    /// or waiting from the last time, and it stands as a dialog until
    /// [`Self::set_presentation`] says otherwise, so that a drawer slides in anew. The next
    /// [`Self::refresh`] draws it in full. The pages stay scrolled where they were left.
    pub(crate) fn reset_for_reopen(
        &mut self,
        settings: &PlayerSettings,
        soundfonts: &[String],
        tab: SettingsTab,
    ) {
        self.window.dispatch_event(WindowEvent::PointerExited);
        // After the exit: nothing it set off is carried over.
        self.events.borrow_mut().clear();
        self.active_slider = None;
        self.swipe_from = None;
        self.swiped = false;
        self.drawer = DrawerSlide::open();
        self.ui
            .set_presentation_mode(SettingsPresentation::CenteredModal as i32);
        self.ui.set_drawer_progress(1.0);
        let names = soundfont_names(settings, soundfonts);
        if names != self.names {
            set_soundfont_model(&self.ui, &names);
            self.names = names;
        }
        // What the component holds now, whatever the host last heard of it.
        self.shown = Values::of_ui(&self.ui);
        self.focused = None;
        // The tab it opens on is shown in place; the glides come back after its first frame.
        self.glide = Glide::Off;
        self.ui.set_motion(false);
        self.show(settings, tab, None);
        self.announce_sheet();
        self.window.request_redraw();
        self.fresh = true;
    }

    /// Shows `settings` on `tab`: what differs from what the component holds is written into it.
    /// Call it after the settings changed behind the modal's back (the keyboard, a reset).
    /// `focused_row` is the row of `tab` that a pad or a keyboard has selected, as the overlay
    /// numbers them (`SettingsOverlay::selected_row`): it gets a ring, and the page scrolls to it.
    /// `None` draws no ring, as when a finger drives the modal. A `tab` the policy drops gives way
    /// to the first one it keeps.
    pub fn show(
        &mut self,
        settings: &PlayerSettings,
        tab: SettingsTab,
        focused_row: Option<usize>,
    ) {
        let key_codes = key_codes(settings);
        if key_codes != self.key_codes {
            set_key_model(&self.ui, &key_codes);
            self.key_codes = key_codes;
        }
        let tab = self.pages.resolve_tab(tab);
        self.focused = focused_row;
        let focus = self.focus_of(tab, settings.developer_options, focused_row);
        let wanted = Values::of_settings(settings, &self.names, &self.key_codes, tab, focus);
        wanted.show_in(&self.shown, &self.ui);
        self.cues.extend(self.shown.cue_to(&wanted));
        self.shown = wanted;
        self.follow_theme(settings.theme_mode);
        self.follow_ui_scale(settings.ui_scale);
    }

    /// Rings row `focused_row` of the shown tab (`None` for no ring) without touching the values:
    /// a press of a finger takes the ring away at once.
    pub fn set_focused_row(&mut self, focused_row: Option<usize>) {
        self.focused = focused_row;
        let tab = SettingsTab::from_index(usize::try_from(self.shown.tab).unwrap_or(0));
        let (focus_tab, row) = self.focus_of(tab, self.shown.developer_options, focused_row);
        if self.shown.focus_tab != focus_tab {
            self.ui.set_focus_tab(focus_tab);
            self.shown.focus_tab = focus_tab;
        }
        if self.shown.focused_row != row {
            self.ui.set_focused_row(row);
            self.shown.focused_row = row;
        }
    }

    /// Carries what the player changed in the modal into `settings` and returns the tab the
    /// modal shows. A slider lands on the step nearest to where it was left; `settle` then shows
    /// the component that step. A pointer that is still held does not settle: a finger drags a
    /// slider in moves smaller than a step, and snapping each one back would hold it still. An
    /// edited key binding is shown back at once all the same, so a row it swapped shows its new
    /// key. What the policy locks is written over `settings` again.
    pub fn store(&mut self, settings: &mut PlayerSettings, settle: bool) -> SettingsTab {
        let now = Values::of_ui(&self.ui);
        let locked = locked_keys(&self.policy);
        now.edit(
            &self.shown,
            &self.names,
            (&self.key_codes, &locked),
            settings,
        );
        self.cues.extend(self.shown.cue_to(&now));
        self.policy.apply_locks(settings);
        let keys_edited = now.keys() != self.shown.keys();
        let tab = SettingsTab::from_index(usize::try_from(now.tab).unwrap_or(0));
        self.shown = now;
        if settle || keys_edited {
            // The component drops the ring itself when a finger takes over.
            let focused_row = self.focused.filter(|_| self.shown.focused_row >= 0);
            self.show(settings, tab, focused_row);
        } else {
            self.follow_theme(settings.theme_mode);
            self.follow_ui_scale(settings.ui_scale);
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
        // The accent has to be legible on the surface of the theme that is shown.
        self.push_accent();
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
        if self.glide.tick() {
            self.ui.set_motion(true);
        }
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
        if !self.buffer.is_empty() && !self.drawer.is_closing() {
            self.cues.push(UiCue::SheetThud);
        }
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
    /// coming in or going out, the glides about to be turned on after the first frame), so the
    /// host should draw again and [`Self::advance`] even without input.
    pub fn is_animating(&self) -> bool {
        self.drawer.is_moving() || self.window.has_active_animations() || self.glide.is_armed()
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
                let excluded_top = if self.pages.is_flat() {
                    SWIPE_EXCLUDED_TOP_FLAT
                } else {
                    SWIPE_EXCLUDED_TOP
                };
                if self.presentation() == SettingsPresentation::SideDrawer && y >= excluded_top {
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

    /// Whether the About section is part of the modal.
    #[cfg(test)]
    pub(crate) fn is_about_shown(&self) -> bool {
        self.ui.get_show_about()
    }

    /// Whether the footer shows its return button.
    #[cfg(test)]
    pub(crate) fn is_return_shown(&self) -> bool {
        self.ui.get_show_return_button()
    }

    /// Whether the About section offers "Check for Updates".
    #[cfg(test)]
    pub(crate) fn offers_update_check(&self) -> bool {
        self.ui.get_check_row_shown()
            && self
                .ui
                .global::<crate::slint_ui::Shown>()
                .get_update_check()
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
        if drew {
            self.glide.drawn();
        }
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
    /// a card that holds still (a drawer in place, or a dialog, which never moves) leaves the
    /// rest of the window as the last frame drew it.
    pub fn drawer_is_moving(&self) -> bool {
        self.drawer.is_moving()
    }

    /// Where the card stands in the window, in window pixels: the dialog in the middle, or, once
    /// it is in place, the drawer's strip on the right edge as high as the window. Outside it
    /// there is only the dimmed backdrop. `None` before the window has a size.
    pub fn card_bounds(&self) -> Option<HudBounds> {
        card::card_rect(self.presentation(), self.size, self.scale)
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
    /// premultiplied like the frame (see [`wolf_host::overlay_layer`]), so each pixel is copied as it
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
    /// The System tab's "Export Logs" button.
    ExportLogs,
    /// The System tab's "Change Games Folder" button.
    ChangeFolder,
    /// The System tab's "Use Default Games Folder" button.
    DefaultFolder,
    /// The "Open" button of the creator's link number `n` (from 0) on the System tab.
    Link(usize),
    /// Button `b` (0 Bind, 1 Hold / Toggle, 2 Clear) of line `n` of the Controls tab's gamepad list.
    Gamepad(usize, usize),
    /// The gamepad list's "Reset" button.
    GamepadReset,
    /// The gamepad list's "+ Add Key" button.
    GamepadAddKey,
    /// The Controls tab's "Customize Touch Layout" button.
    TouchEditor,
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
            ModalSpot::ExportLogs => self.ui.get_export_spot(),
            ModalSpot::Link(at) => self
                .link_spots
                .borrow()
                .get(at)
                .cloned()
                .unwrap_or_default(),
            ModalSpot::Gamepad(line, button) => self.gamepad.spot(line, button),
            ModalSpot::GamepadReset => self.ui.get_gamepad_reset_spot(),
            ModalSpot::GamepadAddKey => self.ui.get_gamepad_add_key_spot(),
            ModalSpot::TouchEditor => self.ui.get_touch_editor_spot(),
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

    /// Whether the header shows the `B` BACK hint, for a window with a keyboard or a pad.
    pub fn set_show_key_hints(&mut self, show: bool) {
        if self.ui.get_show_key_hints() != show {
            self.ui.set_show_key_hints(show);
            self.fresh = true;
        }
    }

    /// The component's window, for a test that asks whether two are one.
    #[cfg(test)]
    pub(crate) fn window_handle(&self) -> std::rc::Weak<MinimalSoftwareWindow> {
        Rc::downgrade(&self.window)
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
mod branding_tests;
#[cfg(test)]
mod cue_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;
