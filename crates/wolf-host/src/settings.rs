//! The player's settings, kept between runs as a plain `key=value` text file, one setting per
//! line. The type knows no platform: [`PlayerSettings::parse`] and [`PlayerSettings::to_text`] are
//! pure, and [`PlayerSettings::load`] and [`PlayerSettings::save`] take the path the front end
//! gives them.
//!
//! The file is forgiving in both directions. A missing, empty or corrupt file gives the defaults
//! and never stops the app from starting; a known key with a value that makes no sense gives that
//! setting's default, and a number out of its range is clamped into it. A key this version does
//! not know is kept and written back as it was, so a file written by a newer app survives a run of
//! an older one.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use wolf_text::tr;

/// The key of the soundfont choice.
const SOUNDFONT_KEY: &str = "soundfont";
/// The key that is written once the player has answered the question about the shared folder.
const SHARED_ASKED_KEY: &str = "shared_folder_asked";
/// The key of one favorited game; the file holds one line per game.
const FAVORITE_KEY: &str = "favorite";
/// The key of the opt-out of the automatic update check. Written only when the check is off.
const AUTO_CHECK_KEY: &str = "auto_check_updates";
/// The key of the Unix time (seconds) of the last automatic update check. Written only when set.
const LAST_CHECK_KEY: &str = "last_update_check_epoch";
const KNOWN_UPDATE_KEY: &str = "known_update";
const DISMISSED_UPDATE_KEY: &str = "dismissed_update";
/// The key of the folder the player chose to keep the games in.
const GAMES_DIR_KEY: &str = "shared_games_dir";
/// How long the automatic update check waits after the last one: a day, so GitHub's limit for
/// callers with no account (60 requests an hour) is never near and the battery is spared.
pub const UPDATE_CHECK_INTERVAL_SECS: u64 = 86_400;
/// The value of [`SoundFontChoice::Builtin`].
const BUILTIN_VALUE: &str = "builtin";
/// What precedes the file name in the value of [`SoundFontChoice::File`].
const FILE_PREFIX: &str = "file:";
/// The longest file name the file systems this runs on hold.
const MAX_NAME_BYTES: usize = 255;

/// The opacity of the virtual pad: its lowest, highest and default value.
const PAD_OPACITY: (f32, f32, f32) = (0.10, 1.00, 0.50);
/// The size factor of the virtual pad: its lowest, highest and default value.
const PAD_SCALE: (f32, f32, f32) = (0.60, 1.50, 1.00);
/// The long-press time in milliseconds: its lowest, highest and default value.
const LONG_PRESS_MS: (u32, u32, u32) = (200, 2000, 500);
/// The drag of one swipe press in millimetres on the device: its lowest, highest and default
/// value. The default is the host's [`crate::pointer::SWIPE_STEP_MM`].
const SWIPE_STEP_MM: (f32, f32, f32) = (4.0, 16.0, crate::pointer::SWIPE_STEP_MM);
/// A volume in percent: its lowest, highest and default value.
const VOLUME: (u32, u32, u32) = (0, 100, 100);
/// The keyboard binding codes (`100 + DIK_*`), as system variables 52..=54 hold them.
pub(crate) const KEY_CODE: std::ops::RangeInclusive<u32> = 100..=355;
/// What Confirm, Cancel and Sub are bound to until the player changes them: Z, X and C.
const DEFAULT_KEYS: (u32, u32, u32) = (144, 145, 146);
/// The fast-forward multiplier: its lowest, highest and default value.
const FAST_FORWARD: (u32, u32, u32) = (2, 10, 3);
// The fast-forward multiplier's range, and the long-press time's, for the code that applies them
// (the settings session of `wolf-host-ui`).
/// The lowest fast-forward multiplier.
pub const FAST_FORWARD_MIN: u32 = FAST_FORWARD.0;
/// The highest fast-forward multiplier.
pub const FAST_FORWARD_MAX: u32 = FAST_FORWARD.1;
/// The shortest long-press time, in milliseconds.
pub const LONG_PRESS_MIN_MS: u32 = LONG_PRESS_MS.0;
/// The longest long-press time, in milliseconds.
pub const LONG_PRESS_MAX_MS: u32 = LONG_PRESS_MS.1;
/// The shortest drag of one swipe press, in millimetres.
pub const SWIPE_STEP_MIN_MM: f32 = SWIPE_STEP_MM.0;
/// The longest drag of one swipe press, in millimetres.
pub const SWIPE_STEP_MAX_MM: f32 = SWIPE_STEP_MM.1;

/// Which soundfont plays MIDI music.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SoundFontChoice {
    /// The one the app carries.
    #[default]
    Builtin,
    /// A copy in the app's Soundfonts folder, by file name.
    File(String),
}

/// The text form of a unit-variant enum in the settings file. A trait, not inherent methods, so
/// enums defined in other crates (the HUD's) can have it too.
pub(crate) trait SettingText: Sized {
    /// The value as the settings file writes it.
    fn as_text(&self) -> &'static str;

    /// The value `text` names, if it names one.
    fn from_text(text: &str) -> Option<Self>;
}

/// Gives a unit-variant enum its text form in the settings file: lowercase words joined by
/// underscores. Reading ignores case and surrounding blanks, and also accepts the aliases listed
/// after a `|`.
macro_rules! text_enum {
    ($type:ident { $($variant:ident => $text:literal $(| $alias:literal)*),+ $(,)? }) => {
        impl SettingText for $type {
            fn as_text(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            fn from_text(text: &str) -> Option<Self> {
                let text = text.trim();
                $(if text.eq_ignore_ascii_case($text)
                    $(|| text.eq_ignore_ascii_case($alias))*
                {
                    return Some(Self::$variant);
                })+
                None
            }
        }
    };
}

/// How much of the screen the on-screen controls take, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadLayout {
    /// D-pad in the bottom-left, Confirm / Cancel / Sub / Dash in the bottom-right.
    #[default]
    Classic,
    /// No on-screen controls at all (keyboard or a physical gamepad).
    Off,
}

impl SettingText for PadLayout {
    fn as_text(&self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Off => "off",
        }
    }

    /// `minimal`, a layout older versions had, reads as [`PadLayout::Classic`].
    fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("classic") || text.eq_ignore_ascii_case("minimal") {
            Some(Self::Classic)
        } else if text.eq_ignore_ascii_case("off") {
            Some(Self::Off)
        } else {
            None
        }
    }
}

/// Where Confirm, Cancel and Dash sit among the on-screen buttons. The controller's buttons are
/// their own setting ([`PlayerSettings::pad_confirm_cancel_swap`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonLayout {
    /// Confirm at the bottom, Cancel on the right.
    #[default]
    Standard,
    /// Confirm on the right, Cancel at the bottom.
    ConfirmRight,
}

impl SettingText for ButtonLayout {
    fn as_text(&self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::ConfirmRight => "confirm_right",
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        let text = text.trim();
        [Self::Standard, Self::ConfirmRight]
            .into_iter()
            .find(|layout| layout.as_text().eq_ignore_ascii_case(text))
    }
}

/// The directional control presented on touch screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DpadStyle {
    /// The round pad, with diagonals or without, as the running game moves its hero
    /// ([`Self::for_hero_directions`]).
    #[default]
    Automatic,
    /// Classic 4-directional cross (Up, Down, Left, Right).
    Cross4Way,
    /// The round pad read in eight directions, for true diagonal hero movement.
    Octagon8Way,
    /// Virtual analog joystick with a thumb knob and a dead zone.
    Joystick,
    /// Directional controls hidden: movement is driven by tap-to-walk and drag.
    DynamicJoystick,
}

text_enum!(DpadStyle {
    Automatic => "automatic" | "auto",
    Cross4Way => "cross_4way" | "4way" | "cross" | "classic",
    Octagon8Way => "octagon_8way" | "8way" | "octagon",
    Joystick => "joystick" | "stick" | "analog",
    DynamicJoystick => "dynamic_joystick" | "dynamic" | "drag_to_walk" | "drag" | "touch" | "tap",
});

impl DpadStyle {
    /// The control to draw and read for a game whose hero moves in `directions` directions
    /// (Game.dat's "Character Movement Direction"; 4 with no game): [`Self::Automatic`] reads
    /// eight directions ([`Self::Octagon8Way`]) at 8 and four ([`Self::Automatic`] itself, the
    /// round pad without its diagonals) otherwise, every other style is itself.
    #[must_use]
    pub fn for_hero_directions(self, directions: u8) -> Self {
        match self {
            Self::Automatic if directions == 8 => Self::Octagon8Way,
            style => style,
        }
    }

    /// [`Self::for_hero_directions`] for a control on screen: `held` is the style under a finger
    /// that holds it, which [`Self::Automatic`] does not swap until the finger lifts.
    #[must_use]
    pub fn on_screen(self, directions: u8, held: Option<Self>) -> Self {
        match held {
            Some(held) if self == Self::Automatic => held,
            _ => self.for_hero_directions(directions),
        }
    }

    /// The style as the settings file writes it (`automatic`, `cross_4way`, `octagon_8way`,
    /// `joystick`, `dynamic_joystick`), which a front end may also use as a name.
    pub fn as_text(self) -> &'static str {
        SettingText::as_text(&self)
    }

    /// Whether the style draws a directional control at rest to hold; the dynamic joystick
    /// appears under a finger instead.
    pub fn shows_dpad(self) -> bool {
        self != Self::DynamicJoystick
    }
}

/// When a tap walk holds the Sub key, so that a game with its own dash on that key runs the
/// hero there. The host never changes the hero's speed itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TapDashMode {
    /// A tap walk presses no Sub.
    Off,
    /// A second tap on the same tile, or one beside it, soon after the first.
    #[default]
    DoubleTap,
    /// A tap on a place far from the hero.
    AutoFar,
}

text_enum!(TapDashMode {
    Off => "off",
    DoubleTap => "double_tap",
    AutoFar => "auto_far",
});

/// How the game screen is fitted into the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleMode {
    /// Proportional scaling, letterboxed to the window.
    #[default]
    AspectFit,
    /// A whole-number multiplier (1x, 2x, 3x, ...), centered.
    IntegerScale,
    /// Fills the whole window and ignores the aspect ratio.
    Stretch,
}

text_enum!(ScaleMode {
    AspectFit => "aspect_fit",
    IntegerScale => "integer_scale",
    Stretch => "stretch",
});

/// How the scaled game screen is sampled, and the retro effect drawn over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterMode {
    /// Crisp pixels.
    #[default]
    Nearest,
    /// Pixels kept crisp inside, with only the seams between them smoothed.
    SharpBilinear,
    /// Bilinear smoothing.
    Linear,
    /// Crisp pixels under the scanlines and the curved glass of an arcade monitor.
    CrtScanlines,
    /// Crisp pixels on the grid of a handheld's LCD.
    LcdGrid,
}

text_enum!(FilterMode {
    Nearest => "nearest",
    SharpBilinear => "sharp_bilinear",
    Linear => "linear",
    CrtScanlines => "crt",
    LcdGrid => "lcd",
});

/// The colors of the settings and library interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    /// The obsidian console palette.
    Dark,
    /// The daylight palette.
    Light,
    /// Whichever the window's system asks for.
    #[default]
    System,
}

text_enum!(ThemeMode { Dark => "dark", Light => "light", System => "system" });

/// The language of the menus. The games keep their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuLanguage {
    /// Japanese on a system set to Japanese, else English.
    #[default]
    Auto,
    /// English.
    English,
    /// Japanese.
    Japanese,
}

text_enum!(MenuLanguage { Auto => "auto", English => "en", Japanese => "ja" });

impl MenuLanguage {
    /// The language to hold the menus in; `None` follows the system.
    pub const fn language(self) -> Option<wolf_text::Language> {
        match self {
            Self::Auto => None,
            Self::English => Some(wolf_text::Language::English),
            Self::Japanese => Some(wolf_text::Language::Japanese),
        }
    }
}

/// How much the drawn camera eases behind the game's camera. It changes only what is shown,
/// never where the game has its camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraSmoothing {
    /// The camera is drawn where the game has it.
    #[default]
    Off,
    /// A short ease.
    Subtle,
    /// A longer, softer ease.
    Smooth,
}

text_enum!(CameraSmoothing { Off => "off", Subtle => "subtle", Smooth => "smooth" });

impl ThemeMode {
    /// Whether the light palette is shown, given whether the system asks for it (`None` when the
    /// window cannot say: dark).
    pub const fn is_light(self, system_light: Option<bool>) -> bool {
        match self {
            Self::Dark => false,
            Self::Light => true,
            Self::System => matches!(system_light, Some(true)),
        }
    }
}

/// The interface sizes the player picks from (Settings -> Display -> UI Size): each is a factor on
/// the screen-derived scale of the overlays, held in [`PlayerSettings::ui_scale`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiSize {
    /// 85%.
    Small,
    /// 100%, the default.
    #[default]
    Medium,
    /// 120%.
    Large,
}

impl UiSize {
    /// The sizes in the order the settings offer them.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// The factor the size puts on the overlays' scale.
    pub const fn scale(self) -> f32 {
        match self {
            Self::Small => 0.85,
            Self::Medium => 1.0,
            Self::Large => 1.20,
        }
    }

    /// The size nearest to factor `scale`, as a settings file of the continuous slider held it:
    /// below 0.925 Small, up to 1.10 Medium, above it Large; a factor that is no finite number
    /// is Medium.
    pub fn from_scale(scale: f32) -> Self {
        if !scale.is_finite() {
            Self::Medium
        } else if scale < 0.925 {
            Self::Small
        } else if scale <= 1.10 {
            Self::Medium
        } else {
            Self::Large
        }
    }

    /// The size a settings file's `ui_scale` value names: a word (`small` or the older
    /// `compact`, `medium` or `normal`, `large`, in any case) or a factor, which snaps to the
    /// nearest size ([`Self::from_scale`]); `None` for anything else.
    pub fn from_text(value: &str) -> Option<Self> {
        let value = value.trim();
        let named = [
            ("small", Self::Small),
            ("compact", Self::Small),
            ("medium", Self::Medium),
            ("normal", Self::Medium),
            ("large", Self::Large),
        ]
        .into_iter()
        .find_map(|(word, size)| value.eq_ignore_ascii_case(word).then_some(size));
        named.or_else(|| {
            value
                .parse::<f32>()
                .ok()
                .filter(|scale| scale.is_finite())
                .map(Self::from_scale)
        })
    }

    /// The size's name in the settings: `Small`, `Medium`, `Large`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => tr::messages_small(),
            Self::Medium => tr::messages_medium(),
            Self::Large => tr::messages_large(),
        }
    }
}

/// Where the game screen sits on a screen that is taller than wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortraitPosition {
    /// Pinned under the top edge, like a handheld console: the lower part of the screen is a
    /// free deck for the on-screen controls.
    #[default]
    Top,
    /// Centered between black bars.
    Center,
}

text_enum!(PortraitPosition { Top => "top", Center => "center" });

/// How the GPU presents a frame: the player's pick between tearing, latency and power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VsyncMode {
    /// Ordinary vsync.
    #[default]
    AutoVsync,
    /// Fast vsync: the newest frame replaces a waiting one, lowest latency without tearing.
    Mailbox,
    /// Adaptive vsync / VRR: tears only on a late frame.
    FifoRelaxed,
    /// No vsync: frames are shown as soon as they are ready.
    Immediate,
}

text_enum!(VsyncMode {
    AutoVsync => "auto",
    Mailbox => "mailbox",
    FifoRelaxed => "adaptive",
    Immediate => "off",
});

pub use wolf_render::overlay::{HudCorner, HudMode};

text_enum!(HudMode {
    Off => "off",
    Minimal => "minimal",
    Standard => "standard",
    Detailed => "detailed",
});

text_enum!(HudCorner {
    TopLeft => "top_left",
    TopRight => "top_right",
    BottomLeft => "bottom_left",
    BottomRight => "bottom_right",
});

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

/// What the player has set.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSettings {
    // Controls and the virtual pad.
    /// The layout of the pad's buttons.
    pub pad_layout: PadLayout,
    /// The directional control the pad shows (the D-pad, a joystick, or none).
    pub dpad_style: DpadStyle,
    /// `0.10..=1.00`, default `0.50`.
    pub pad_opacity: f32,
    /// `0.60..=1.50`, default `1.00`.
    pub pad_scale: f32,
    /// The D-pad and the action cluster swap sides.
    pub left_handed: bool,
    /// Which of the on-screen buttons is Confirm.
    pub button_layout: ButtonLayout,
    /// Vibration feedback on the buttons and on drags: the Android vibrator, a desktop gamepad's
    /// rumble.
    pub haptics: bool,
    /// The controller's buttons in the Nintendo layout: the right-hand button (B) confirms and the
    /// bottom one (A) cancels. Off is the Xbox layout, A confirms and B cancels.
    pub pad_confirm_cancel_swap: bool,
    /// The keyboard key bound to Confirm, as system variable 52 holds it (`100 + DIK_*`,
    /// `100..=355`), default `144` (Z).
    pub key_confirm: u32,
    /// The keyboard key bound to Cancel (system variable 53), default `145` (X).
    pub key_cancel: u32,
    /// The keyboard key bound to Sub (system variable 54), default `146` (C).
    pub key_sub: u32,

    // Touch and interaction.
    /// Assisted tap-to-confirm and choice selection, with the mouse's click, drag and hover as
    /// well as the finger's; on by default everywhere. A game that polls the mouse itself
    /// (variable 73) is left to read it ([`crate::EngineHost::tap_assist`]).
    pub tap_assist: bool,
    /// Tapping a walkable tile sends the hero there.
    pub tap_to_walk: bool,
    /// Tapping an event that takes the action key walks to it and interacts.
    pub tap_to_interact: bool,
    /// How long a press must last to count as a long press, in milliseconds: `200..=2000`,
    /// default `500`.
    pub long_press_ms: u32,
    /// A two-finger tap is Cancel / Menu.
    pub two_finger_cancel: bool,
    /// When a tap walk runs. Default on a double tap.
    pub tap_dash_mode: TapDashMode,
    /// The quick bar island (Settings, Fast-Forward, held Ctrl and Sub, the game's own
    /// extra keys) shows at the screen's edge. Default on.
    pub quick_bar: bool,
    /// A tap on a script screen finds the item under the finger by probing a copy of the game
    /// ([`crate::EngineHost::probe_taps`]); off, a tap is a plain Confirm. Default on.
    pub probe_taps: bool,
    /// How far a finger drags for one swipe press, in millimetres on the device: `4.0..=16.0`,
    /// default `8.0` ([`crate::PointerInput::set_swipe_step_mm`]).
    pub swipe_step_mm: f32,
    /// A tap in the margins around the game advances a shown message
    /// ([`crate::EngineHost::margin_taps`]). Default on.
    pub margin_taps: bool,

    // Display and the HUD.
    /// How the frame is fitted to the window.
    pub scale_mode: ScaleMode,
    /// How the frame is filtered when scaled.
    pub filter_mode: FilterMode,
    /// What the diagnostic HUD shows.
    pub hud_mode: HudMode,
    /// The corner of the window the HUD sits in.
    pub hud_corner: HudCorner,
    /// On a screen wider or taller than the game's, the map shows past the game's own frame
    /// instead of black bars. Default off.
    pub extend_map: bool,
    /// Frames between two game ticks show motion part of the way from one to the next, on a
    /// display faster than the game. Default on.
    pub frame_interpolation: bool,
    /// The map scrolls in steps of a display pixel instead of a game pixel. Default on.
    pub subpixel_scrolling: bool,
    /// How much the drawn camera eases behind the game's. Default off.
    pub camera_smoothing: CameraSmoothing,
    /// The overlay interface size on top of the screen-derived scale: the factor of a [`UiSize`]
    /// (0.85, 1.0 or 1.20), default 1.0. A file's other factors snap to the nearest size when
    /// read, and any value is snapped where it is used.
    pub ui_scale: f32,
    /// Dark, light, or the system's. Default the system's.
    pub theme_mode: ThemeMode,
    /// The language of the menus. Default the system's.
    pub menu_language: MenuLanguage,
    /// Where the game sits on a portrait screen. Default top.
    pub portrait_position: PortraitPosition,
    /// How the GPU presents a frame. Default auto vsync.
    pub vsync_mode: VsyncMode,

    // Audio.
    /// Percent, `0..=100`, default `100`.
    pub master_volume: u32,
    /// Percent, `0..=100`, default `100`.
    pub bgm_volume: u32,
    /// Percent, `0..=100`, default `100`.
    pub se_volume: u32,
    /// The engine's own interface sounds (the ticks, latches and thuds of the launcher and the
    /// settings modal, [`crate::ui_feedback`]) are heard. Game sound effects are not affected.
    /// Default on; `master_volume` and `se_volume` still scale the sounds when it is on.
    pub ui_sounds: bool,
    /// The SoundFont the MIDI synthesizer plays with.
    pub soundfont: SoundFontChoice,

    // Developer options.
    /// The master gate that shows the developer tools at all.
    pub developer_options: bool,
    /// The hero passes through solid tiles and events.
    pub no_clip: bool,
    /// The multiplier while fast-forward is held: `2..=10`, default `3`.
    pub fast_forward_speed: u32,
    /// Fast-forward stays on without a key held, for a touch screen. Not saved: a game never
    /// starts sped up because of the last one.
    pub fast_forward_latch: bool,
    /// Draws which tiles can be walked on.
    pub show_collision: bool,
    /// Draws the event numbers over the actors.
    pub show_event_ids: bool,

    /// The player has been asked once whether the games may live in the shared folder (Android's
    /// "storage" build), whatever the answer was: the question is not asked again. Written only
    /// when set, so a file of a player who never met the question reads as it always did.
    pub shared_folder_asked: bool,
    /// Whether the app asks GitHub for a newer release by itself when it starts (at most once a
    /// day, see [`Self::update_check_due`]). The Check for Updates button works either way.
    /// Written only when off.
    pub auto_check_updates: bool,
    /// The Unix time, in seconds, of the last automatic check; `0` when there has been none.
    /// Written only when set.
    pub last_update_check_epoch: u64,
    /// The tag of the newest release the last check that got an answer found newer than the app,
    /// or empty. The library names it until the next check.
    pub known_update_tag: String,
    /// The tag of the release whose line the player dismissed, or empty.
    pub dismissed_update_tag: String,
    /// The slugs (folder names) of the games the player starred, in the order they were starred.
    /// Written one `favorite=` line each, and only when there are some.
    pub favorites: Vec<String>,
    /// The folder the player chose to keep the games in, instead of the shared folder's own
    /// (Android's "storage" build). Written only when set.
    pub shared_games_dir: Option<String>,
    /// The `key=value` lines of keys this version does not know, in file order.
    pub unknown: Vec<(String, String)>,
}

/// The settings under the name they had before they grew.
pub type Settings = PlayerSettings;

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            pad_layout: PadLayout::default(),
            dpad_style: DpadStyle::default(),
            pad_opacity: PAD_OPACITY.2,
            pad_scale: PAD_SCALE.2,
            left_handed: false,
            button_layout: ButtonLayout::default(),
            haptics: true,
            pad_confirm_cancel_swap: false,
            key_confirm: DEFAULT_KEYS.0,
            key_cancel: DEFAULT_KEYS.1,
            key_sub: DEFAULT_KEYS.2,
            tap_assist: true,
            tap_to_walk: true,
            tap_to_interact: true,
            long_press_ms: LONG_PRESS_MS.2,
            two_finger_cancel: true,
            tap_dash_mode: TapDashMode::default(),
            quick_bar: true,
            probe_taps: true,
            swipe_step_mm: SWIPE_STEP_MM.2,
            margin_taps: true,
            scale_mode: ScaleMode::default(),
            filter_mode: FilterMode::default(),
            hud_mode: HudMode::default(),
            hud_corner: HudCorner::default(),
            extend_map: false,
            frame_interpolation: true,
            subpixel_scrolling: true,
            camera_smoothing: CameraSmoothing::default(),
            ui_scale: UiSize::Medium.scale(),
            theme_mode: ThemeMode::default(),
            menu_language: MenuLanguage::default(),
            portrait_position: PortraitPosition::default(),
            vsync_mode: VsyncMode::default(),
            master_volume: VOLUME.2,
            bgm_volume: VOLUME.2,
            se_volume: VOLUME.2,
            ui_sounds: true,
            soundfont: SoundFontChoice::default(),
            developer_options: false,
            no_clip: false,
            fast_forward_speed: FAST_FORWARD.2,
            fast_forward_latch: false,
            show_collision: false,
            show_event_ids: false,
            shared_folder_asked: false,
            auto_check_updates: true,
            last_update_check_epoch: 0,
            known_update_tag: String::new(),
            dismissed_update_tag: String::new(),
            favorites: Vec::new(),
            shared_games_dir: None,
            unknown: Vec::new(),
        }
    }
}

/// Whether `name` is one plain file name: not empty, not hidden, and with no path separator, `..`,
/// control character or more bytes than a file system holds. A settings file is the player's to
/// edit, and a name from it must never reach outside the folder it is looked up in.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && !name.contains("..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

impl PlayerSettings {
    /// Whether the game folder `slug` is starred.
    pub fn is_favorite(&self, slug: &str) -> bool {
        self.favorites.iter().any(|held| held == slug)
    }

    /// Whether the automatic update check is to run at `now` (Unix seconds): it is on, and the
    /// last one was at least [`UPDATE_CHECK_INTERVAL_SECS`] ago. A clock set back before the last
    /// check counts as due, so a wrong clock cannot silence the check for good.
    pub fn update_check_due(&self, now: u64) -> bool {
        self.auto_check_updates
            && (self.last_update_check_epoch > now
                || now - self.last_update_check_epoch >= UPDATE_CHECK_INTERVAL_SECS)
    }

    /// Stars (`true`) or unstars (`false`) the game folder `slug`; whether that changed anything.
    /// An empty slug names no game and is never starred.
    pub fn set_favorite(&mut self, slug: &str, starred: bool) -> bool {
        let slug = slug.trim();
        if slug.is_empty() {
            return false;
        }
        let at = self.favorites.iter().position(|held| held == slug);
        match (at, starred) {
            (None, true) => {
                self.favorites.push(slug.to_owned());
                true
            }
            (Some(at), false) => {
                self.favorites.remove(at);
                true
            }
            _ => false,
        }
    }

    /// The settings in `text`. A line that is no `key=value` is skipped, a known key with a value
    /// that makes no sense gives that setting's default, and a number out of its range is clamped
    /// into it. The last line of a known key wins.
    pub fn parse(text: &str) -> Self {
        Self::parse_over(&Self::default(), text)
    }

    /// The settings in `text` laid over `base`: a key the text does not hold, or holds with a value
    /// that makes no sense, keeps `base`'s value. [`Self::parse`] is this over the defaults.
    pub fn parse_over(base: &Self, text: &str) -> Self {
        let mut settings = base.clone();
        let defaults = base;
        // The keys this version does not know are the text's alone: those of `base` are dropped.
        settings.unknown.clear();
        // Likewise the favorites: a file that holds none has none.
        settings.favorites.clear();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || key.starts_with('#') {
                continue;
            }
            settings.apply_key(defaults, key, value);
        }
        settings
    }

    /// One `key=value` line laid over the settings (`base` gives the value of a value
    /// that makes no sense); a key this version does not know is kept as it is.
    // lint-complexity: allow(reason = "flat table: one arm per settings key")
    #[allow(
        clippy::too_many_lines,
        reason = "a flat one-arm-per-key table of the settings file; splitting it would only scatter the table"
    )]
    pub(crate) fn apply_key(&mut self, base: &Self, key: &str, value: &str) {
        let (settings, defaults) = (self, base);
        match key {
            "pad_layout" => {
                settings.pad_layout = PadLayout::from_text(value).unwrap_or(defaults.pad_layout);
            }
            "dpad_style" => {
                settings.dpad_style = DpadStyle::from_text(value).unwrap_or(defaults.dpad_style);
            }
            "pad_opacity" => {
                settings.pad_opacity =
                    parse_float(value, (PAD_OPACITY.0, PAD_OPACITY.1, base.pad_opacity))
            }
            "pad_scale" => {
                settings.pad_scale = parse_float(value, (PAD_SCALE.0, PAD_SCALE.1, base.pad_scale))
            }
            "left_handed" => settings.left_handed = parse_flag(value, defaults.left_handed),
            "button_layout" => {
                settings.button_layout =
                    ButtonLayout::from_text(value).unwrap_or(defaults.button_layout);
            }
            "haptics" => settings.haptics = parse_flag(value, defaults.haptics),
            "pad_confirm_cancel_swap" => {
                settings.pad_confirm_cancel_swap =
                    parse_flag(value, defaults.pad_confirm_cancel_swap);
            }
            "key_confirm" => settings.key_confirm = parse_key(value, defaults.key_confirm),
            "key_cancel" => settings.key_cancel = parse_key(value, defaults.key_cancel),
            "key_sub" => settings.key_sub = parse_key(value, defaults.key_sub),
            "tap_assist" => settings.tap_assist = parse_flag(value, defaults.tap_assist),
            "tap_to_walk" => settings.tap_to_walk = parse_flag(value, defaults.tap_to_walk),
            "tap_to_interact" => {
                settings.tap_to_interact = parse_flag(value, defaults.tap_to_interact);
            }
            "long_press_ms" => {
                settings.long_press_ms = parse_count(
                    value,
                    (LONG_PRESS_MS.0, LONG_PRESS_MS.1, base.long_press_ms),
                )
            }
            "two_finger_cancel" => {
                settings.two_finger_cancel = parse_flag(value, defaults.two_finger_cancel);
            }
            "tap_dash_mode" => {
                settings.tap_dash_mode =
                    TapDashMode::from_text(value).unwrap_or(defaults.tap_dash_mode);
            }
            "quick_bar" => settings.quick_bar = parse_flag(value, defaults.quick_bar),
            "probe_taps" => settings.probe_taps = parse_flag(value, defaults.probe_taps),
            "swipe_step_mm" => {
                settings.swipe_step_mm = parse_float(
                    value,
                    (SWIPE_STEP_MM.0, SWIPE_STEP_MM.1, base.swipe_step_mm),
                );
            }
            "margin_taps" => settings.margin_taps = parse_flag(value, defaults.margin_taps),
            "scale_mode" => {
                settings.scale_mode = ScaleMode::from_text(value).unwrap_or(defaults.scale_mode);
            }
            "filter_mode" => {
                settings.filter_mode = FilterMode::from_text(value).unwrap_or(defaults.filter_mode);
            }
            "hud_mode" => {
                settings.hud_mode = HudMode::from_text(value).unwrap_or(defaults.hud_mode);
            }
            "hud_corner" => {
                settings.hud_corner = HudCorner::from_text(value).unwrap_or(defaults.hud_corner);
            }
            "extend_map" => settings.extend_map = parse_flag(value, defaults.extend_map),
            "frame_interpolation" => {
                settings.frame_interpolation = parse_flag(value, defaults.frame_interpolation);
            }
            "subpixel_scrolling" => {
                settings.subpixel_scrolling = parse_flag(value, defaults.subpixel_scrolling);
            }
            "camera_smoothing" => {
                settings.camera_smoothing =
                    CameraSmoothing::from_text(value).unwrap_or(defaults.camera_smoothing);
            }
            "ui_scale" => {
                settings.ui_scale = UiSize::from_text(value).map_or(base.ui_scale, UiSize::scale);
            }
            "theme_mode" => {
                settings.theme_mode = ThemeMode::from_text(value).unwrap_or(defaults.theme_mode);
            }
            "menu_language" => {
                settings.menu_language =
                    MenuLanguage::from_text(value).unwrap_or(defaults.menu_language);
            }
            "portrait_position" => {
                settings.portrait_position =
                    PortraitPosition::from_text(value).unwrap_or(defaults.portrait_position);
            }
            // Written by builds that had a target refresh rate: read and ignored, so an
            // old file loads as it is.
            "target_fps" => {}
            "vsync_mode" => {
                settings.vsync_mode = VsyncMode::from_text(value).unwrap_or(defaults.vsync_mode);
            }
            "master_volume" => {
                settings.master_volume =
                    parse_count(value, (VOLUME.0, VOLUME.1, base.master_volume));
            }
            "bgm_volume" => {
                settings.bgm_volume = parse_count(value, (VOLUME.0, VOLUME.1, base.bgm_volume));
            }
            "se_volume" => {
                settings.se_volume = parse_count(value, (VOLUME.0, VOLUME.1, base.se_volume));
            }
            "ui_sounds" => settings.ui_sounds = parse_flag(value, defaults.ui_sounds),
            SOUNDFONT_KEY => settings.soundfont = parse_soundfont(value),
            "developer_options" => {
                settings.developer_options = parse_flag(value, defaults.developer_options);
            }
            "no_clip" => settings.no_clip = parse_flag(value, defaults.no_clip),
            "fast_forward_speed" => {
                settings.fast_forward_speed = parse_count(
                    value,
                    (FAST_FORWARD.0, FAST_FORWARD.1, base.fast_forward_speed),
                );
            }
            "show_collision" => {
                settings.show_collision = parse_flag(value, defaults.show_collision);
            }
            "show_event_ids" => {
                settings.show_event_ids = parse_flag(value, defaults.show_event_ids);
            }
            SHARED_ASKED_KEY => settings.shared_folder_asked = value.trim() == "1",
            AUTO_CHECK_KEY => {
                settings.auto_check_updates = parse_flag(value, defaults.auto_check_updates);
            }
            KNOWN_UPDATE_KEY => settings.known_update_tag = parse_tag(value),
            DISMISSED_UPDATE_KEY => settings.dismissed_update_tag = parse_tag(value),
            LAST_CHECK_KEY => {
                settings.last_update_check_epoch = value
                    .trim()
                    .parse()
                    .unwrap_or(defaults.last_update_check_epoch);
            }
            FAVORITE_KEY => {
                settings.set_favorite(value.trim(), true);
            }
            GAMES_DIR_KEY => {
                settings.shared_games_dir =
                    Some(value.trim().to_owned()).filter(|dir| !dir.is_empty());
            }
            _ => settings.unknown.push((key.to_owned(), value.to_owned())),
        }
    }

    /// The settings as the text of the file: every setting, then the keys this version does not
    /// know. Numbers are written inside their range, whatever the fields hold.
    pub fn to_text(&self) -> String {
        let soundfont = match &self.soundfont {
            SoundFontChoice::Builtin => BUILTIN_VALUE.to_owned(),
            SoundFontChoice::File(name) => format!("{FILE_PREFIX}{name}"),
        };
        let mut text = format!(
            "# EasyWolf Player Settings\n\
             pad_layout={}\n\
             dpad_style={}\n\
             pad_opacity={:.2}\n\
             pad_scale={:.2}\n\
             left_handed={}\n\
             button_layout={}\n\
             haptics={}\n\
             pad_confirm_cancel_swap={}\n\
             key_confirm={}\n\
             key_cancel={}\n\
             key_sub={}\n\
             tap_assist={}\n\
             tap_to_walk={}\n\
             tap_to_interact={}\n\
             long_press_ms={}\n\
             two_finger_cancel={}\n\
             tap_dash_mode={}\n\
             quick_bar={}\n\
             probe_taps={}\n\
             swipe_step_mm={:.1}\n\
             margin_taps={}\n\
             scale_mode={}\n\
             filter_mode={}\n\
             hud_mode={}\n\
             hud_corner={}\n\
             extend_map={}\n\
             frame_interpolation={}\n\
             subpixel_scrolling={}\n\
             camera_smoothing={}\n\
             ui_scale={:.2}\n\
             theme_mode={}\n\
             menu_language={}\n\
             portrait_position={}\n\
             vsync_mode={}\n\
             master_volume={}\n\
             bgm_volume={}\n\
             se_volume={}\n\
             ui_sounds={}\n\
             {SOUNDFONT_KEY}={soundfont}\n\
             developer_options={}\n\
             no_clip={}\n\
             fast_forward_speed={}\n\
             show_collision={}\n\
             show_event_ids={}\n",
            self.pad_layout.as_text(),
            self.dpad_style.as_text(),
            clamp_float(self.pad_opacity, PAD_OPACITY),
            clamp_float(self.pad_scale, PAD_SCALE),
            u8::from(self.left_handed),
            self.button_layout.as_text(),
            u8::from(self.haptics),
            u8::from(self.pad_confirm_cancel_swap),
            valid_key(self.key_confirm, DEFAULT_KEYS.0),
            valid_key(self.key_cancel, DEFAULT_KEYS.1),
            valid_key(self.key_sub, DEFAULT_KEYS.2),
            u8::from(self.tap_assist),
            u8::from(self.tap_to_walk),
            u8::from(self.tap_to_interact),
            self.long_press_ms.clamp(LONG_PRESS_MS.0, LONG_PRESS_MS.1),
            u8::from(self.two_finger_cancel),
            self.tap_dash_mode.as_text(),
            u8::from(self.quick_bar),
            u8::from(self.probe_taps),
            clamp_float(self.swipe_step_mm, SWIPE_STEP_MM),
            u8::from(self.margin_taps),
            self.scale_mode.as_text(),
            self.filter_mode.as_text(),
            self.hud_mode.as_text(),
            self.hud_corner.as_text(),
            u8::from(self.extend_map),
            u8::from(self.frame_interpolation),
            u8::from(self.subpixel_scrolling),
            self.camera_smoothing.as_text(),
            // A factor, which every build reads: the older ones as the factor they slid.
            UiSize::from_scale(self.ui_scale).scale(),
            self.theme_mode.as_text(),
            self.menu_language.as_text(),
            self.portrait_position.as_text(),
            self.vsync_mode.as_text(),
            self.master_volume.clamp(VOLUME.0, VOLUME.1),
            self.bgm_volume.clamp(VOLUME.0, VOLUME.1),
            self.se_volume.clamp(VOLUME.0, VOLUME.1),
            u8::from(self.ui_sounds),
            u8::from(self.developer_options),
            u8::from(self.no_clip),
            self.fast_forward_speed
                .clamp(FAST_FORWARD.0, FAST_FORWARD.1),
            u8::from(self.show_collision),
            u8::from(self.show_event_ids),
        );
        self.push_app_keys(&mut text);
        text
    }

    /// Appends the lines that belong to the whole app rather than to a game, each written only
    /// when set, then the keys this version does not know.
    fn push_app_keys(&self, text: &mut String) {
        if self.shared_folder_asked {
            text.push_str(&format!("{SHARED_ASKED_KEY}=1\n"));
        }
        if !self.auto_check_updates {
            text.push_str(&format!("{AUTO_CHECK_KEY}=0\n"));
        }
        if self.last_update_check_epoch != 0 {
            text.push_str(&format!(
                "{LAST_CHECK_KEY}={}\n",
                self.last_update_check_epoch
            ));
        }
        for (key, tag) in [
            (KNOWN_UPDATE_KEY, &self.known_update_tag),
            (DISMISSED_UPDATE_KEY, &self.dismissed_update_tag),
        ] {
            if !tag.is_empty() {
                text.push_str(&format!("{key}={tag}\n"));
            }
        }
        for slug in &self.favorites {
            text.push_str(&format!("{FAVORITE_KEY}={slug}\n"));
        }
        if let Some(dir) = &self.shared_games_dir {
            text.push_str(&format!("{GAMES_DIR_KEY}={dir}\n"));
        }
        for (key, value) in &self.unknown {
            text.push_str(&format!("{key}={value}\n"));
        }
    }

    /// The settings in the file at `path`; the defaults when it is missing, unreadable or corrupt.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "cannot read {}: {error}; using the defaults",
                        path.display()
                    );
                }
                Self::default()
            }
        }
    }

    /// Writes the settings to `path` in one step: a temporary file beside it is written and
    /// renamed over it, so a crash leaves the old file or the new one, never half of either.
    ///
    /// # Errors
    ///
    /// The folder cannot be made or written to; the temporary file is deleted.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomically(path, self.to_text().as_bytes())
    }

    /// Takes from `held` what the app itself writes of its update checks, which a copy of the
    /// settings edited elsewhere may hold stale.
    pub fn keep_update_state_from(&mut self, held: &Self) {
        self.last_update_check_epoch = held.last_update_check_epoch;
        self.known_update_tag.clone_from(&held.known_update_tag);
        self.dismissed_update_tag
            .clone_from(&held.dismissed_update_tag);
    }

    /// The per-game settings in `text`, laid over the system settings `base`: only the keys the
    /// text holds differ from `base`. What belongs to the whole app (the shared-folder question,
    /// the keys this version does not know) is never a game's and stays as `base` has it.
    pub fn parse_override(base: &Self, text: &str) -> Self {
        let mut settings = Self::parse_over(base, text);
        settings.shared_folder_asked = base.shared_folder_asked;
        settings.auto_check_updates = base.auto_check_updates;
        settings.keep_update_state_from(base);
        settings.favorites.clone_from(&base.favorites);
        settings.shared_games_dir.clone_from(&base.shared_games_dir);
        settings.unknown.clone_from(&base.unknown);
        settings
    }

    /// The text of a per-game settings file: only the settings that differ from the system
    /// settings `base`, so every other one keeps following the system's when those change.
    pub fn to_override_text(&self, base: &Self) -> String {
        let system = base.to_text();
        let held: HashSet<&str> = system.lines().collect();
        let mut text = String::from("# EasyWolf Game Settings (overrides the system settings)\n");
        let own = self.to_text();
        for line in own.lines().filter(|line| !line.starts_with('#')) {
            let key = line.split_once('=').map_or("", |(key, _)| key);
            if key == SHARED_ASKED_KEY
                || key == AUTO_CHECK_KEY
                || key == LAST_CHECK_KEY
                || key == FAVORITE_KEY
                // The menus are in one language, the games' settings included.
                || key == "menu_language"
                || key == GAMES_DIR_KEY
                || self.unknown.iter().any(|(k, _)| k == key)
            {
                continue;
            }
            if !held.contains(line) {
                text.push_str(line);
                text.push('\n');
            }
        }
        text
    }

    /// The settings of a game: the system settings `base` with the per-game file at `path` laid
    /// over them. `base` itself when the file is missing, unreadable or empty.
    pub fn load_override(base: &Self, path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse_override(base, &text),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!(
                        "cannot read {}: {error}; using the system settings",
                        path.display()
                    );
                }
                base.clone()
            }
        }
    }

    /// The menus are in one language whichever game's settings were edited: these system
    /// settings with the language of `edited`, `None` when it is theirs already.
    pub fn taking_menu_language(&self, edited: &Self) -> Option<Self> {
        (self.menu_language != edited.menu_language).then(|| Self {
            menu_language: edited.menu_language,
            ..self.clone()
        })
    }

    /// Writes what differs from the system settings `base` to the per-game file at `path`, in one
    /// step like [`Self::save`]. Nothing differing deletes the file, as the game then follows the
    /// system's settings.
    ///
    /// # Errors
    ///
    /// The file cannot be written or deleted.
    pub fn save_override(&self, base: &Self, path: &Path) -> io::Result<()> {
        let text = self.to_override_text(base);
        if text.lines().all(|line| line.starts_with('#')) {
            return delete_override(path);
        }
        write_atomically(path, text.as_bytes())
    }
}

/// Deletes the per-game settings file at `path`, so the game follows the system settings again.
/// A file that is not there is already deleted.
///
/// # Errors
///
/// The file is there and cannot be deleted.
pub fn delete_override(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `value` as a number inside `(low, high, default)`: clamped when it is out of range, the default
/// when it is no finite number.
/// A release tag as written by the app: anything else reads as none.
fn parse_tag(value: &str) -> String {
    let tag = value.trim();
    let plain = tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    if plain { tag.to_owned() } else { String::new() }
}

fn parse_float(value: &str, (low, high, default): (f32, f32, f32)) -> f32 {
    match value.trim().parse::<f32>() {
        Ok(number) if number.is_finite() => number.clamp(low, high),
        _ => default,
    }
}

/// `value` clamped into `(low, high, _)`, for a field that may hold any number.
fn clamp_float(value: f32, (low, high, default): (f32, f32, f32)) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        default
    }
}

/// `value` as a whole number inside `(low, high, default)`: clamped when it is out of range (a
/// negative number gives the lowest), the default when it is no whole number.
fn parse_count(value: &str, (low, high, default): (u32, u32, u32)) -> u32 {
    match value.trim().parse::<i64>() {
        Ok(number) => {
            let clamped = number.clamp(i64::from(low), i64::from(high));
            u32::try_from(clamped).unwrap_or(default)
        }
        Err(_) => default,
    }
}

/// `code` when it is a keyboard binding (`100..=355`), else `default`.
fn valid_key(code: u32, default: u32) -> u32 {
    if KEY_CODE.contains(&code) {
        code
    } else {
        default
    }
}

/// `value` as a keyboard binding; `default` for text that is not a number or is out of range.
fn parse_key(value: &str, default: u32) -> u32 {
    value
        .trim()
        .parse()
        .map_or(default, |code| valid_key(code, default))
}

/// `value` as an on / off switch (`1`, `true`, `on`, `yes` or `0`, `false`, `off`, `no`); `default`
/// for anything else.
pub(crate) fn parse_flag(value: &str, default: bool) -> bool {
    let value = value.trim();
    if ["1", "true", "on", "yes"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
    {
        true
    } else if ["0", "false", "off", "no"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
    {
        false
    } else {
        default
    }
}

/// Ends the name of the file [`write_atomically`] writes before it swaps it in.
const TEMPORARY_SUFFIX: &str = ".ew-tmp";

/// True for the name of a temporary file of [`write_atomically`], which a crash can leave behind.
/// Listings of saves and game files pass over it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_temporary_name(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(TEMPORARY_SUFFIX)
}

/// Writes `bytes` to `path` in one step: a temporary file beside it is written, synced and renamed
/// over it, so a crash leaves the old file or the new one, never half of either. The new file keeps
/// the old one's permissions. The folder is made when it is missing. The settings, the patch lists
/// ([`crate::patches`]) and the saves are kept this way.
///
/// # Errors
///
/// The folder cannot be made or written to; the temporary file is deleted.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    if let Some(folder) = folder {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(TEMPORARY_SUFFIX);
    let temporary: PathBuf = folder.map_or_else(
        || PathBuf::from(&temporary_name),
        |folder| folder.join(&temporary_name),
    );
    let written = write_file(&temporary, bytes).and_then(|()| {
        if let Ok(old) = std::fs::metadata(path)
            && !old.permissions().readonly()
        {
            // Shared storage may not allow it; the new file is as good without.
            let _ = std::fs::set_permissions(&temporary, old.permissions());
        }
        std::fs::rename(&temporary, path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// The choice a `soundfont=` value names; the built-in one for a value that names none.
fn parse_soundfont(value: &str) -> SoundFontChoice {
    match value.strip_prefix(FILE_PREFIX) {
        Some(name) if is_plain_file_name(name) => SoundFontChoice::File(name.to_owned()),
        _ => SoundFontChoice::Builtin,
    }
}

/// `bytes` in a new file at `path`, on disk before it returns.
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests;
