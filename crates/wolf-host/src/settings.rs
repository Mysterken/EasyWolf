// crates/wolf-host/src/settings.rs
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
/// The size factor of the settings interface: its lowest, highest and default value.
pub(crate) const UI_SCALE: (f32, f32, f32) = (0.75, 1.50, 1.00);
/// The long-press time in milliseconds: its lowest, highest and default value.
const LONG_PRESS_MS: (u32, u32, u32) = (200, 2000, 500);
/// A volume in percent: its lowest, highest and default value.
const VOLUME: (u32, u32, u32) = (0, 100, 100);
/// The fast-forward multiplier: its lowest, highest and default value.
const FAST_FORWARD: (u32, u32, u32) = (2, 10, 3);
/// The fast-forward multiplier's range, and the long-press time's, for the code that applies them.
pub(crate) const FAST_FORWARD_MIN: u32 = FAST_FORWARD.0;
pub(crate) const FAST_FORWARD_MAX: u32 = FAST_FORWARD.1;
pub(crate) const LONG_PRESS_MIN_MS: u32 = LONG_PRESS_MS.0;
pub(crate) const LONG_PRESS_MAX_MS: u32 = LONG_PRESS_MS.1;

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
trait SettingText: Sized {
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

/// The directional control presented on touch screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DpadStyle {
    /// Classic 4-directional cross (Up, Down, Left, Right).
    #[default]
    Cross4Way,
    /// 8-directional faceted D-pad supporting true diagonal hero movement.
    Octagon8Way,
    /// Virtual analog joystick with a thumb knob and a dead zone.
    Joystick,
    /// Directional controls hidden: movement is driven by tap-to-walk and drag.
    DynamicJoystick,
}

text_enum!(DpadStyle {
    Cross4Way => "cross_4way" | "4way" | "cross" | "classic",
    Octagon8Way => "octagon_8way" | "8way" | "octagon",
    Joystick => "joystick" | "stick" | "analog",
    DynamicJoystick => "dynamic_joystick" | "dynamic" | "drag_to_walk" | "drag" | "touch" | "tap",
});

impl DpadStyle {
    /// The style as the settings file writes it (`cross_4way`, `octagon_8way`, `joystick`,
    /// `dynamic_joystick`), which a front end may also use as a name.
    pub fn as_text(self) -> &'static str {
        SettingText::as_text(&self)
    }

    /// Whether the style draws a directional control at rest to hold; the dynamic joystick
    /// appears under a finger instead.
    pub fn shows_dpad(self) -> bool {
        self != Self::DynamicJoystick
    }
}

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

/// The size of the interface words of a legacy settings file: `compact`, `normal` and `large`.
fn legacy_ui_scale(value: &str) -> Option<f32> {
    let value = value.trim();
    [("compact", 0.85), ("normal", 1.0), ("large", 1.15)]
        .into_iter()
        .find_map(|(word, scale)| value.eq_ignore_ascii_case(word).then_some(scale))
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

/// The frame rate the player asks the display to be driven at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetFps {
    /// What the display runs at by default (60, 120, ...).
    #[default]
    Auto,
    /// 60 Hz, the battery saver.
    Hz60,
    /// 90 Hz.
    Hz90,
    /// 120 Hz.
    Hz120,
}

text_enum!(TargetFps { Auto => "auto", Hz60 => "60", Hz90 => "90", Hz120 => "120" });

impl TargetFps {
    /// The rate in frames per second, `None` for the display's own.
    pub const fn hz(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::Hz60 => Some(60),
            Self::Hz90 => Some(90),
            Self::Hz120 => Some(120),
        }
    }
}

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

/// What the player has set.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSettings {
    // Controls and the virtual pad.
    pub pad_layout: PadLayout,
    /// The directional control the pad shows (the D-pad, a joystick, or none).
    pub dpad_style: DpadStyle,
    /// `0.10..=1.00`, default `0.50`.
    pub pad_opacity: f32,
    /// `0.60..=1.50`, default `1.00`.
    pub pad_scale: f32,
    /// The D-pad and the action cluster swap sides.
    pub left_handed: bool,
    /// Vibration feedback on the buttons and on drags.
    pub haptics: bool,
    /// The controller's buttons in the Nintendo layout: the right-hand button (B) confirms and the
    /// bottom one (A) cancels. Off is the Xbox layout, A confirms and B cancels.
    pub pad_confirm_cancel_swap: bool,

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

    // Display and the HUD.
    pub scale_mode: ScaleMode,
    pub filter_mode: FilterMode,
    pub hud_mode: HudMode,
    pub hud_corner: HudCorner,
    /// On a screen wider or taller than the game's, the map shows past the game's own frame
    /// instead of black bars. Default off.
    pub extend_map: bool,
    /// The overlay interface size on top of the screen-derived scale: `0.75..=1.50`, default `1.0`.
    pub ui_scale: f32,
    /// Dark, light, or the system's. Default the system's.
    pub theme_mode: ThemeMode,
    /// Where the game sits on a portrait screen. Default top.
    pub portrait_position: PortraitPosition,
    /// The refresh rate the host paces the frames at. Default auto.
    pub target_fps: TargetFps,
    /// How the GPU presents a frame. Default auto vsync.
    pub vsync_mode: VsyncMode,

    // Audio.
    /// Percent, `0..=100`, default `100`.
    pub master_volume: u32,
    /// Percent, `0..=100`, default `100`.
    pub bgm_volume: u32,
    /// Percent, `0..=100`, default `100`.
    pub se_volume: u32,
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
            haptics: true,
            pad_confirm_cancel_swap: false,
            tap_assist: true,
            tap_to_walk: true,
            tap_to_interact: true,
            long_press_ms: LONG_PRESS_MS.2,
            two_finger_cancel: true,
            scale_mode: ScaleMode::default(),
            filter_mode: FilterMode::default(),
            hud_mode: HudMode::default(),
            hud_corner: HudCorner::default(),
            extend_map: false,
            ui_scale: UI_SCALE.2,
            theme_mode: ThemeMode::default(),
            portrait_position: PortraitPosition::default(),
            target_fps: TargetFps::default(),
            vsync_mode: VsyncMode::default(),
            master_volume: VOLUME.2,
            bgm_volume: VOLUME.2,
            se_volume: VOLUME.2,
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
            match key {
                "pad_layout" => {
                    settings.pad_layout =
                        PadLayout::from_text(value).unwrap_or(defaults.pad_layout);
                }
                "dpad_style" => {
                    settings.dpad_style =
                        DpadStyle::from_text(value).unwrap_or(defaults.dpad_style);
                }
                "pad_opacity" => {
                    settings.pad_opacity =
                        parse_float(value, (PAD_OPACITY.0, PAD_OPACITY.1, base.pad_opacity))
                }
                "pad_scale" => {
                    settings.pad_scale =
                        parse_float(value, (PAD_SCALE.0, PAD_SCALE.1, base.pad_scale))
                }
                "left_handed" => settings.left_handed = parse_flag(value, defaults.left_handed),
                "haptics" => settings.haptics = parse_flag(value, defaults.haptics),
                "pad_confirm_cancel_swap" => {
                    settings.pad_confirm_cancel_swap =
                        parse_flag(value, defaults.pad_confirm_cancel_swap);
                }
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
                "scale_mode" => {
                    settings.scale_mode =
                        ScaleMode::from_text(value).unwrap_or(defaults.scale_mode);
                }
                "filter_mode" => {
                    settings.filter_mode =
                        FilterMode::from_text(value).unwrap_or(defaults.filter_mode);
                }
                "hud_mode" => {
                    settings.hud_mode = HudMode::from_text(value).unwrap_or(defaults.hud_mode);
                }
                "hud_corner" => {
                    settings.hud_corner =
                        HudCorner::from_text(value).unwrap_or(defaults.hud_corner);
                }
                "extend_map" => settings.extend_map = parse_flag(value, defaults.extend_map),
                "ui_scale" => {
                    settings.ui_scale = legacy_ui_scale(value).unwrap_or_else(|| {
                        parse_float(value, (UI_SCALE.0, UI_SCALE.1, base.ui_scale))
                    });
                }
                "theme_mode" => {
                    settings.theme_mode =
                        ThemeMode::from_text(value).unwrap_or(defaults.theme_mode);
                }
                "portrait_position" => {
                    settings.portrait_position =
                        PortraitPosition::from_text(value).unwrap_or(defaults.portrait_position);
                }
                "target_fps" => {
                    settings.target_fps =
                        TargetFps::from_text(value).unwrap_or(defaults.target_fps);
                }
                "vsync_mode" => {
                    settings.vsync_mode =
                        VsyncMode::from_text(value).unwrap_or(defaults.vsync_mode);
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
        settings
    }

    /// The settings as the text of the file: every setting, then the keys this version does not
    /// know. Numbers are written inside their range, whatever the fields hold.
    pub fn to_text(&self) -> String {
        let soundfont = match &self.soundfont {
            SoundFontChoice::Builtin => BUILTIN_VALUE.to_owned(),
            SoundFontChoice::File(name) => format!("{FILE_PREFIX}{name}"),
        };
        let mut text = format!(
            "# EASYWolf Player Settings\n\
             pad_layout={}\n\
             dpad_style={}\n\
             pad_opacity={:.2}\n\
             pad_scale={:.2}\n\
             left_handed={}\n\
             haptics={}\n\
             pad_confirm_cancel_swap={}\n\
             tap_assist={}\n\
             tap_to_walk={}\n\
             tap_to_interact={}\n\
             long_press_ms={}\n\
             two_finger_cancel={}\n\
             scale_mode={}\n\
             filter_mode={}\n\
             hud_mode={}\n\
             hud_corner={}\n\
             extend_map={}\n\
             ui_scale={:.2}\n\
             theme_mode={}\n\
             portrait_position={}\n\
             target_fps={}\n\
             vsync_mode={}\n\
             master_volume={}\n\
             bgm_volume={}\n\
             se_volume={}\n\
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
            u8::from(self.haptics),
            u8::from(self.pad_confirm_cancel_swap),
            u8::from(self.tap_assist),
            u8::from(self.tap_to_walk),
            u8::from(self.tap_to_interact),
            self.long_press_ms.clamp(LONG_PRESS_MS.0, LONG_PRESS_MS.1),
            u8::from(self.two_finger_cancel),
            self.scale_mode.as_text(),
            self.filter_mode.as_text(),
            self.hud_mode.as_text(),
            self.hud_corner.as_text(),
            u8::from(self.extend_map),
            clamp_float(self.ui_scale, UI_SCALE),
            self.theme_mode.as_text(),
            self.portrait_position.as_text(),
            self.target_fps.as_text(),
            self.vsync_mode.as_text(),
            self.master_volume.clamp(VOLUME.0, VOLUME.1),
            self.bgm_volume.clamp(VOLUME.0, VOLUME.1),
            self.se_volume.clamp(VOLUME.0, VOLUME.1),
            u8::from(self.developer_options),
            u8::from(self.no_clip),
            self.fast_forward_speed
                .clamp(FAST_FORWARD.0, FAST_FORWARD.1),
            u8::from(self.show_collision),
            u8::from(self.show_event_ids),
        );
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
        for slug in &self.favorites {
            text.push_str(&format!("{FAVORITE_KEY}={slug}\n"));
        }
        if let Some(dir) = &self.shared_games_dir {
            text.push_str(&format!("{GAMES_DIR_KEY}={dir}\n"));
        }
        for (key, value) in &self.unknown {
            text.push_str(&format!("{key}={value}\n"));
        }
        text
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

    /// The per-game settings in `text`, laid over the system settings `base`: only the keys the
    /// text holds differ from `base`. What belongs to the whole app (the shared-folder question,
    /// the keys this version does not know) is never a game's and stays as `base` has it.
    pub fn parse_override(base: &Self, text: &str) -> Self {
        let mut settings = Self::parse_over(base, text);
        settings.shared_folder_asked = base.shared_folder_asked;
        settings.auto_check_updates = base.auto_check_updates;
        settings.last_update_check_epoch = base.last_update_check_epoch;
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
        let mut text = String::from("# EASYWolf Game Settings (overrides the system settings)\n");
        let own = self.to_text();
        for line in own.lines().filter(|line| !line.starts_with('#')) {
            let key = line.split_once('=').map_or("", |(key, _)| key);
            if key == SHARED_ASKED_KEY
                || key == AUTO_CHECK_KEY
                || key == LAST_CHECK_KEY
                || key == FAVORITE_KEY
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

/// `value` as an on / off switch (`1`, `true`, `on`, `yes` or `0`, `false`, `off`, `no`); `default`
/// for anything else.
fn parse_flag(value: &str, default: bool) -> bool {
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

/// Writes `bytes` to `path` in one step: a temporary file beside it is written and renamed over
/// it, so a crash leaves the old file or the new one, never half of either. The folder is made
/// when it is missing. The settings and the patch lists ([`crate::patches`]) are kept this way.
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
    temporary_name.push(".tmp");
    let temporary: PathBuf = folder.map_or_else(
        || PathBuf::from(&temporary_name),
        |folder| folder.join(&temporary_name),
    );
    let written = write_file(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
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
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh empty folder under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-host-settings-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn chosen(name: &str) -> Settings {
        Settings {
            soundfont: SoundFontChoice::File(name.to_owned()),
            ..Settings::default()
        }
    }

    /// The text of the default settings, line by line as the spec lists them.
    fn default_text() -> String {
        String::from(
            "# EASYWolf Player Settings\n\
             pad_layout=classic\n\
             dpad_style=cross_4way\n\
             pad_opacity=0.50\n\
             pad_scale=1.00\n\
             left_handed=0\n\
             haptics=1\n\
             pad_confirm_cancel_swap=0\n\
             tap_assist=1\n\
             tap_to_walk=1\n\
             tap_to_interact=1\n\
             long_press_ms=500\n\
             two_finger_cancel=1\n\
             scale_mode=aspect_fit\n\
             filter_mode=nearest\n\
             hud_mode=off\n\
             hud_corner=top_right\n\
             extend_map=0\n\
             ui_scale=1.00\n\
             theme_mode=system\n\
             portrait_position=top\n\
             target_fps=auto\n\
             vsync_mode=auto\n\
             master_volume=100\n\
             bgm_volume=100\n\
             se_volume=100\n\
             soundfont=builtin\n\
             developer_options=0\n\
             no_clip=0\n\
             fast_forward_speed=3\n\
             show_collision=0\n\
             show_event_ids=0\n",
        )
    }

    /// Every setting away from its default, so a round trip proves each one is written and read.
    fn everything_changed() -> PlayerSettings {
        PlayerSettings {
            pad_layout: PadLayout::Off,
            dpad_style: DpadStyle::Joystick,
            pad_opacity: 0.80,
            pad_scale: 1.25,
            left_handed: true,
            haptics: false,
            pad_confirm_cancel_swap: true,
            tap_assist: !PlayerSettings::default().tap_assist,
            tap_to_walk: false,
            tap_to_interact: false,
            long_press_ms: 750,
            two_finger_cancel: false,
            scale_mode: ScaleMode::IntegerScale,
            filter_mode: FilterMode::CrtScanlines,
            hud_mode: HudMode::Detailed,
            hud_corner: HudCorner::BottomLeft,
            extend_map: true,
            ui_scale: 1.25,
            theme_mode: ThemeMode::Light,
            portrait_position: PortraitPosition::Center,
            target_fps: TargetFps::Hz90,
            vsync_mode: VsyncMode::FifoRelaxed,
            master_volume: 80,
            bgm_volume: 60,
            se_volume: 40,
            soundfont: SoundFontChoice::File("Piano.sf2".into()),
            developer_options: true,
            no_clip: true,
            fast_forward_speed: 6,
            // Never saved, so the round trip leaves it off.
            fast_forward_latch: false,
            show_collision: true,
            show_event_ids: true,
            shared_folder_asked: true,
            auto_check_updates: false,
            last_update_check_epoch: 1_700_000_000,
            favorites: vec!["a Wolf game".into(), "Dark Forest".into()],
            shared_games_dir: Some("/storage/emulated/0/Games".into()),
            unknown: vec![("futuristic_option".into(), "super_turbo".into())],
        }
    }

    #[test]
    fn the_update_check_settings_default_to_on_and_never_and_are_written_only_when_changed() {
        let defaults = PlayerSettings::default();
        assert!(defaults.auto_check_updates);
        assert_eq!(defaults.last_update_check_epoch, 0);
        let text = defaults.to_text();
        assert!(!text.contains("auto_check_updates") && !text.contains("last_update_check"));
        assert_eq!(PlayerSettings::parse(""), defaults);

        let changed = PlayerSettings {
            auto_check_updates: false,
            last_update_check_epoch: 1_700_000_123,
            ..PlayerSettings::default()
        };
        let text = changed.to_text();
        assert!(text.contains("auto_check_updates=0\n"), "{text}");
        assert!(
            text.contains("last_update_check_epoch=1700000123\n"),
            "{text}"
        );
        assert_eq!(PlayerSettings::parse(&text), changed);
        // Nonsense keeps the defaults.
        let odd = PlayerSettings::parse("auto_check_updates=perhaps\nlast_update_check_epoch=-4\n");
        assert_eq!(odd, defaults);
    }

    #[test]
    fn the_update_check_choice_survives_a_save_and_a_load() {
        let dir = std::env::temp_dir().join(format!("wolf-host-updates-{}", std::process::id()));
        let file = dir.join("settings.ini");
        let _ = std::fs::remove_dir_all(&dir);
        let saved = PlayerSettings {
            auto_check_updates: false,
            last_update_check_epoch: 42,
            ..PlayerSettings::default()
        };
        saved.save(&file).unwrap();
        let loaded = PlayerSettings::load(&file);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!loaded.auto_check_updates);
        assert_eq!(loaded.last_update_check_epoch, 42);
    }

    #[test]
    fn the_update_check_is_due_once_a_day_and_never_when_off() {
        let day = UPDATE_CHECK_INTERVAL_SECS;
        assert_eq!(day, 86_400);
        let mut settings = PlayerSettings::default();
        // No check yet: due.
        assert!(settings.update_check_due(1_700_000_000));
        settings.last_update_check_epoch = 1_700_000_000;
        assert!(!settings.update_check_due(1_700_000_000));
        assert!(!settings.update_check_due(1_700_000_000 + day - 1));
        assert!(settings.update_check_due(1_700_000_000 + day));
        assert!(settings.update_check_due(1_700_000_000 + 10 * day));
        // A clock set back: due, not silent until it catches up.
        assert!(settings.update_check_due(1_600_000_000));
        // Off: never.
        settings.auto_check_updates = false;
        assert!(!settings.update_check_due(1_700_000_000 + 10 * day));
        settings.last_update_check_epoch = 0;
        assert!(!settings.update_check_due(u64::MAX));
    }

    #[test]
    fn a_games_settings_never_hold_or_change_the_update_check() {
        let base = PlayerSettings {
            auto_check_updates: false,
            last_update_check_epoch: 99,
            ..PlayerSettings::default()
        };
        let layered = PlayerSettings::parse_override(
            &base,
            "auto_check_updates=1\nlast_update_check_epoch=5\nhaptics=0\n",
        );
        assert!(!layered.auto_check_updates);
        assert_eq!(layered.last_update_check_epoch, 99);
        assert!(!layered.haptics);
        let text = layered.to_override_text(&base);
        assert!(!text.contains("update"), "{text}");
        assert!(text.contains("haptics=0"));
    }

    #[test]
    fn the_refresh_and_vsync_settings_read_their_words_and_fall_back_on_an_unknown_one() {
        let text = "target_fps=120\nvsync_mode=adaptive\n";
        let read = PlayerSettings::parse(text);
        assert_eq!(read.target_fps, TargetFps::Hz120);
        assert_eq!(read.vsync_mode, VsyncMode::FifoRelaxed);
        for (word, fps) in [
            ("auto", TargetFps::Auto),
            ("60", TargetFps::Hz60),
            ("90", TargetFps::Hz90),
            ("120", TargetFps::Hz120),
        ] {
            let read = PlayerSettings::parse(&format!("target_fps={word}\n"));
            assert_eq!(read.target_fps, fps, "{word}");
        }
        for (word, mode) in [
            ("auto", VsyncMode::AutoVsync),
            ("mailbox", VsyncMode::Mailbox),
            ("adaptive", VsyncMode::FifoRelaxed),
            ("off", VsyncMode::Immediate),
        ] {
            let read = PlayerSettings::parse(&format!("vsync_mode={word}\n"));
            assert_eq!(read.vsync_mode, mode, "{word}");
        }
        let unknown = PlayerSettings::parse("target_fps=144\nvsync_mode=turbo\n");
        assert_eq!(unknown.target_fps, TargetFps::Auto);
        assert_eq!(unknown.vsync_mode, VsyncMode::AutoVsync);
        assert_eq!(TargetFps::Hz90.hz(), Some(90));
        assert_eq!(TargetFps::Auto.hz(), None);
    }

    #[test]
    fn the_defaults_emit_every_setting_as_key_value_text() {
        assert_eq!(PlayerSettings::default().to_text(), default_text());
    }

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let d = PlayerSettings::default();
        assert_eq!(d.pad_layout, PadLayout::Classic);
        assert_eq!((d.pad_opacity, d.pad_scale), (0.50, 1.00));
        assert!(!d.left_handed && d.haptics);
        assert!(d.tap_assist, "on every platform: the mouse is assisted too");
        assert!(d.tap_to_walk && d.tap_to_interact && d.two_finger_cancel);
        assert_eq!(d.long_press_ms, 500);
        assert_eq!(d.scale_mode, ScaleMode::AspectFit);
        assert_eq!(d.filter_mode, FilterMode::Nearest);
        assert_eq!(d.hud_mode, HudMode::Off);
        assert_eq!(d.hud_corner, HudCorner::TopRight);
        assert_eq!(d.theme_mode, ThemeMode::System);
        assert!(d.favorites.is_empty());
        assert_eq!(
            (d.master_volume, d.bgm_volume, d.se_volume),
            (100, 100, 100)
        );
        assert_eq!(d.soundfont, SoundFontChoice::Builtin);
        assert!(!d.developer_options && !d.no_clip);
        assert_eq!(d.fast_forward_speed, 3);
        assert!(!d.show_collision && !d.show_event_ids);
        assert!(!d.shared_folder_asked);
        assert!(d.unknown.is_empty());
    }

    #[test]
    fn a_new_install_follows_the_system_theme() {
        assert_eq!(ThemeMode::default(), ThemeMode::System);
        assert_eq!(PlayerSettings::default().theme_mode, ThemeMode::System);
        assert!(ThemeMode::default().is_light(Some(true)));
        assert!(!ThemeMode::default().is_light(Some(false)));
        assert!(!ThemeMode::default().is_light(None));
        // A file that says nothing, or says nonsense, follows the system too.
        assert_eq!(Settings::parse("").theme_mode, ThemeMode::System);
        assert_eq!(
            Settings::parse("theme_mode=neon\n").theme_mode,
            ThemeMode::System
        );
        assert_eq!(
            Settings::parse("theme_mode=dark\n").theme_mode,
            ThemeMode::Dark
        );
    }

    #[test]
    fn favorites_are_written_one_per_line_only_when_there_are_some() {
        assert!(!Settings::default().to_text().contains("favorite"));
        let starred = Settings {
            favorites: vec!["a Wolf game".to_owned(), "Dark Forest".to_owned()],
            ..Settings::default()
        };
        assert_eq!(
            starred.to_text(),
            format!("{}favorite=a Wolf game\nfavorite=Dark Forest\n", default_text())
        );
        assert_eq!(Settings::parse(&starred.to_text()), starred);
        // The key is one this version owns, not one kept as unknown.
        assert!(Settings::parse(&starred.to_text()).unknown.is_empty());
    }

    #[test]
    fn a_hand_edited_favorites_list_is_cleaned_on_read() {
        let read = Settings::parse("favorite=A\nfavorite=\nfavorite=  \nfavorite=B\nfavorite=A\n");
        assert_eq!(read.favorites, ["A", "B"], "blank and repeated slugs go");
    }

    #[test]
    fn starring_and_unstarring_toggle_one_slug() {
        let mut settings = Settings::default();
        assert!(!settings.is_favorite("a Wolf game"));
        assert!(settings.set_favorite("a Wolf game", true));
        assert!(!settings.set_favorite("a Wolf game", true), "already starred");
        assert!(settings.is_favorite("a Wolf game"));
        assert!(settings.set_favorite("Other", true));
        assert_eq!(settings.favorites, ["a Wolf game", "Other"]);
        assert!(settings.set_favorite("a Wolf game", false));
        assert!(!settings.set_favorite("a Wolf game", false), "already clear");
        assert_eq!(settings.favorites, ["Other"]);
        assert!(!settings.set_favorite("", true), "an empty slug is no game");
    }

    #[test]
    fn favorites_belong_to_the_app_and_never_to_a_game_override() {
        let base = Settings {
            favorites: vec!["a Wolf game".to_owned()],
            ..Settings::default()
        };
        let layered = Settings::parse_override(&base, "favorite=Sneaky\nhaptics=0\n");
        assert_eq!(layered.favorites, ["a Wolf game"]);
        assert!(!layered.haptics);
        assert!(!layered.to_override_text(&base).contains("favorite"));
    }

    #[test]
    fn a_chosen_games_folder_is_written_only_when_set_and_read_back() {
        assert!(!Settings::default().to_text().contains("shared_games_dir"));
        let chosen = Settings {
            shared_games_dir: Some("/storage/emulated/0/Games".to_owned()),
            ..Settings::default()
        };
        assert_eq!(
            chosen.to_text(),
            format!(
                "{}shared_games_dir=/storage/emulated/0/Games\n",
                default_text()
            )
        );
        let read = Settings::parse(&chosen.to_text());
        assert_eq!(read, chosen);
        assert!(read.unknown.is_empty(), "a key this version owns");
        // A blank value is no folder.
        assert_eq!(
            Settings::parse("shared_games_dir=  \n").shared_games_dir,
            None
        );
    }

    #[test]
    fn the_games_folder_belongs_to_the_app_and_never_to_a_game_override() {
        let base = Settings {
            shared_games_dir: Some("/storage/emulated/0/Games".to_owned()),
            ..Settings::default()
        };
        let layered = Settings::parse_override(&base, "shared_games_dir=/elsewhere\nhaptics=0\n");
        assert_eq!(
            layered.shared_games_dir.as_deref(),
            Some("/storage/emulated/0/Games")
        );
        assert!(!layered.to_override_text(&base).contains("shared_games_dir"));
    }

    #[test]
    fn the_old_name_still_names_the_settings() {
        let old: Settings = PlayerSettings::default();
        assert_eq!(old, Settings::default());
    }

    #[test]
    fn missing_empty_and_blank_text_give_the_defaults() {
        for text in ["", "\n", "   ", " \t \r\n  \n\t\n"] {
            assert_eq!(
                PlayerSettings::parse(text),
                PlayerSettings::default(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_dpad_style_is_written_and_read_in_its_own_words() {
        for (style, text) in [
            (DpadStyle::Cross4Way, "cross_4way"),
            (DpadStyle::Octagon8Way, "octagon_8way"),
            (DpadStyle::Joystick, "joystick"),
            (DpadStyle::DynamicJoystick, "dynamic_joystick"),
        ] {
            let s = PlayerSettings {
                dpad_style: style,
                ..PlayerSettings::default()
            };
            assert!(s.to_text().contains(&format!("dpad_style={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).dpad_style, style);
        }
    }

    #[test]
    fn the_dpad_style_reads_its_aliases_whatever_the_case() {
        for (text, style) in [
            ("4way", DpadStyle::Cross4Way),
            ("Cross", DpadStyle::Cross4Way),
            ("classic", DpadStyle::Cross4Way),
            ("8WAY", DpadStyle::Octagon8Way),
            (" octagon ", DpadStyle::Octagon8Way),
            ("stick", DpadStyle::Joystick),
            ("analog", DpadStyle::Joystick),
            ("dynamic", DpadStyle::DynamicJoystick),
            ("drag_to_walk", DpadStyle::DynamicJoystick),
            ("drag", DpadStyle::DynamicJoystick),
            ("touch", DpadStyle::DynamicJoystick),
            ("tap", DpadStyle::DynamicJoystick),
        ] {
            let s = PlayerSettings::parse(&format!("dpad_style={text}\n"));
            assert_eq!(s.dpad_style, style, "{text:?}");
        }
    }

    #[test]
    fn an_unknown_dpad_style_keeps_the_default_or_the_base() {
        assert_eq!(
            PlayerSettings::parse("dpad_style=hexagon\n").dpad_style,
            DpadStyle::Cross4Way
        );
        let base = PlayerSettings {
            dpad_style: DpadStyle::Joystick,
            ..PlayerSettings::default()
        };
        assert_eq!(
            PlayerSettings::parse_over(&base, "dpad_style=hexagon\n").dpad_style,
            DpadStyle::Joystick
        );
    }

    #[test]
    fn the_retired_minimal_pad_layout_reads_as_classic() {
        for text in ["minimal", "Minimal", "  MINIMAL "] {
            let s = PlayerSettings::parse(&format!("pad_layout={text}\n"));
            assert_eq!(s.pad_layout, PadLayout::Classic, "{text:?}");
        }
        let resaved = PlayerSettings::parse("pad_layout=minimal\n").to_text();
        assert!(resaved.contains("pad_layout=classic\n"));
    }

    #[test]
    fn extend_map_is_off_by_default_and_reads_flags() {
        assert!(!PlayerSettings::default().extend_map);
        assert!(PlayerSettings::parse("extend_map=true\n").extend_map);
        assert!(PlayerSettings::parse("extend_map=1\n").extend_map);
        assert!(!PlayerSettings::parse("extend_map=maybe\n").extend_map);
    }

    #[test]
    fn the_default_text_parses_back_to_the_defaults() {
        assert_eq!(
            PlayerSettings::parse(&default_text()),
            PlayerSettings::default()
        );
    }

    #[test]
    fn every_setting_survives_a_round_trip_through_the_text() {
        let changed = everything_changed();
        assert_eq!(PlayerSettings::parse(&changed.to_text()), changed);
    }

    #[test]
    fn every_enum_value_survives_a_round_trip_and_is_written_lowercase_with_underscores() {
        for (layout, text) in [(PadLayout::Classic, "classic"), (PadLayout::Off, "off")] {
            let s = PlayerSettings {
                pad_layout: layout,
                ..Default::default()
            };
            assert!(s.to_text().contains(&format!("pad_layout={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).pad_layout, layout);
        }
        for (mode, text) in [
            (ScaleMode::AspectFit, "aspect_fit"),
            (ScaleMode::IntegerScale, "integer_scale"),
            (ScaleMode::Stretch, "stretch"),
        ] {
            let s = PlayerSettings {
                scale_mode: mode,
                ..Default::default()
            };
            assert!(s.to_text().contains(&format!("scale_mode={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).scale_mode, mode);
        }
        for (mode, text) in [
            (FilterMode::Nearest, "nearest"),
            (FilterMode::Linear, "linear"),
        ] {
            let s = PlayerSettings {
                filter_mode: mode,
                ..Default::default()
            };
            assert!(s.to_text().contains(&format!("filter_mode={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).filter_mode, mode);
        }
        for (mode, text) in [
            (HudMode::Off, "off"),
            (HudMode::Minimal, "minimal"),
            (HudMode::Standard, "standard"),
            (HudMode::Detailed, "detailed"),
        ] {
            let s = PlayerSettings {
                hud_mode: mode,
                ..Default::default()
            };
            assert!(s.to_text().contains(&format!("hud_mode={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).hud_mode, mode);
        }
        for (corner, text) in [
            (HudCorner::TopLeft, "top_left"),
            (HudCorner::TopRight, "top_right"),
            (HudCorner::BottomLeft, "bottom_left"),
            (HudCorner::BottomRight, "bottom_right"),
        ] {
            let s = PlayerSettings {
                hud_corner: corner,
                ..Default::default()
            };
            assert!(s.to_text().contains(&format!("hud_corner={text}\n")));
            assert_eq!(PlayerSettings::parse(&s.to_text()).hud_corner, corner);
        }
    }

    #[test]
    fn numbers_out_of_bounds_are_clamped() {
        let s = PlayerSettings::parse(
            "pad_opacity=2.50\npad_scale=9\nmaster_volume=150\nbgm_volume=-5\n\
             se_volume=101\nlong_press_ms=50\nfast_forward_speed=99\n",
        );
        assert_eq!(s.pad_opacity, 1.0);
        assert_eq!(s.pad_scale, 1.5);
        assert_eq!(s.master_volume, 100);
        assert_eq!(s.bgm_volume, 0);
        assert_eq!(s.se_volume, 100);
        assert_eq!(s.long_press_ms, 200);
        assert_eq!(s.fast_forward_speed, 10);
        let low = PlayerSettings::parse(
            "pad_opacity=0\npad_scale=-3.0\nlong_press_ms=99999\nfast_forward_speed=1\n",
        );
        assert_eq!(low.pad_opacity, 0.10);
        assert_eq!(low.pad_scale, 0.60);
        assert_eq!(low.long_press_ms, 2000);
        assert_eq!(low.fast_forward_speed, 2);
    }

    #[test]
    fn the_bounds_themselves_are_kept() {
        let s = PlayerSettings::parse(
            "pad_opacity=0.10\npad_scale=1.50\nmaster_volume=0\nlong_press_ms=2000\n\
             fast_forward_speed=2\n",
        );
        assert_eq!((s.pad_opacity, s.pad_scale), (0.10, 1.50));
        assert_eq!(
            (s.master_volume, s.long_press_ms, s.fast_forward_speed),
            (0, 2000, 2)
        );
    }

    #[test]
    fn a_clamped_value_is_written_back_in_range() {
        let text = PlayerSettings::parse("pad_opacity=2.50\nmaster_volume=150\n").to_text();
        assert!(text.contains("pad_opacity=1.00\n"), "{text}");
        assert!(text.contains("master_volume=100\n"), "{text}");
    }

    #[test]
    fn values_that_make_no_sense_give_that_settings_default() {
        let s = PlayerSettings::parse(
            "pad_layout=sideways\npad_opacity=abc\npad_scale=NaN\nleft_handed=maybe\n\
             haptics=\ntap_assist=perhaps\nlong_press_ms=1.5\nscale_mode=\n\
             filter_mode=smooth\nhud_mode=7\nhud_corner=middle\nmaster_volume=loud\n\
             bgm_volume=99999999999999999999999\nse_volume=\nfast_forward_speed=fast\n\
             no_clip=2\npad_opacity=inf\n",
        );
        assert_eq!(s, PlayerSettings::default());
    }

    #[test]
    fn one_bad_line_does_not_spoil_the_good_ones() {
        let s = PlayerSettings::parse("pad_opacity=abc\nhaptics=0\nhud_mode=standard\n");
        assert_eq!(s.pad_opacity, 0.50);
        assert!(!s.haptics);
        assert_eq!(s.hud_mode, HudMode::Standard);
    }

    #[test]
    fn values_are_trimmed_and_enum_names_ignore_case() {
        let s = PlayerSettings::parse(
            "  hud_mode = Detailed \nscale_mode=STRETCH\nmaster_volume= 42 \nhaptics=0\r\n",
        );
        assert_eq!(s.hud_mode, HudMode::Detailed);
        assert_eq!(s.scale_mode, ScaleMode::Stretch);
        assert_eq!(s.master_volume, 42);
        assert!(!s.haptics);
    }

    #[test]
    fn a_future_key_survives_parse_and_to_text() {
        let text = "futuristic_option=super_turbo\nhud_mode=minimal\n";
        let s = PlayerSettings::parse(text);
        assert_eq!(s.hud_mode, HudMode::Minimal);
        assert_eq!(
            s.unknown,
            [("futuristic_option".to_owned(), "super_turbo".to_owned())]
        );
        let written = s.to_text();
        assert!(
            written.contains("futuristic_option=super_turbo\n"),
            "{written}"
        );
        assert_eq!(PlayerSettings::parse(&written), s);
    }

    #[test]
    fn the_whole_set_survives_the_disk() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        let changed = everything_changed();
        changed.save(&path).unwrap();
        assert_eq!(PlayerSettings::load(&path), changed);
        assert_eq!(temp.names(), ["settings.ini"]);
    }

    #[test]
    fn the_answered_question_is_written_only_once_asked_and_survives_the_round_trip() {
        let asked = Settings {
            shared_folder_asked: true,
            ..chosen("Piano.sf2")
        };
        assert_eq!(
            asked.to_text(),
            format!("{}shared_folder_asked=1\n", chosen("Piano.sf2").to_text())
        );
        assert!(
            !chosen("Piano.sf2")
                .to_text()
                .contains("shared_folder_asked")
        );
        assert_eq!(Settings::parse(&asked.to_text()), asked);
        assert!(!Settings::parse("soundfont=builtin\n").shared_folder_asked);
        assert!(!Settings::parse("shared_folder_asked=maybe\n").shared_folder_asked);
        // It is a key this version owns, not one kept as unknown.
        assert_eq!(
            Settings::parse("shared_folder_asked=1\n").to_text(),
            format!("{}shared_folder_asked=1\n", default_text())
        );
    }

    #[test]
    fn a_choice_survives_a_round_trip_through_the_text() {
        for settings in [
            Settings::default(),
            chosen("Piano.sf2"),
            chosen("My Piano (2).sf2"),
            chosen("日本語.sf2"),
        ] {
            assert_eq!(Settings::parse(&settings.to_text()), settings);
        }
        assert!(
            chosen("a b.sf2")
                .to_text()
                .contains("soundfont=file:a b.sf2\n")
        );
    }

    #[test]
    fn a_choice_survives_a_round_trip_through_the_disk() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        chosen("Piano.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("Piano.sf2"));
    }

    #[test]
    fn line_endings_and_blank_lines_do_not_matter() {
        let text = "\r\n\r\nsoundfont=file:Piano.sf2\r\n\r\n";
        assert_eq!(Settings::parse(text), chosen("Piano.sf2"));
    }

    #[test]
    fn keys_this_version_does_not_know_are_kept_and_written_back() {
        let text = "tap_walk=on\nsoundfont=file:Piano.sf2\nfuture_key=a=b c\n";
        let settings = Settings::parse(text);
        assert_eq!(
            settings.soundfont,
            SoundFontChoice::File("Piano.sf2".into())
        );
        assert_eq!(
            settings.to_text(),
            chosen("Piano.sf2").to_text() + "tap_walk=on\nfuture_key=a=b c\n"
        );
        // They are kept across a change of what this version owns, and across the disk.
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        let changed = Settings {
            soundfont: SoundFontChoice::Builtin,
            ..settings
        };
        changed.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{}tap_walk=on\nfuture_key=a=b c\n", default_text())
        );
    }

    #[test]
    fn a_missing_or_empty_file_gives_the_defaults() {
        let temp = TempDir::new();
        assert_eq!(
            Settings::load(&temp.0.join("settings.ini")),
            Settings::default()
        );
        std::fs::write(temp.0.join("settings.ini"), b"").unwrap();
        assert_eq!(
            Settings::load(&temp.0.join("settings.ini")),
            Settings::default()
        );
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults_and_never_panics() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        // Not text at all.
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x9f, b'=', 0x80]).unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        // Text that is no settings.
        for junk in [
            "no equals sign here\n",
            "=\n",
            "===\n",
            "soundfont\n",
            "soundfont=\n",
            "soundfont=file:\n",
            "soundfont=sideways\n",
            "\0\0\0\n",
            "# a comment\n",
            &"x".repeat(100_000),
        ] {
            assert_eq!(
                Settings::parse(junk).soundfont,
                SoundFontChoice::Builtin,
                "{junk:.40?}"
            );
        }
        // A folder where the file should be.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn a_file_name_with_a_path_in_it_is_rejected() {
        for hostile in [
            "../evil.sf2",
            "..",
            "...",
            "a/../b.sf2",
            "sub/piano.sf2",
            "/etc/passwd",
            r"..\evil.sf2",
            r"sub\piano.sf2",
            "C:\\piano.sf2",
            ".hidden.sf2",
            ".",
            "tab\there.sf2",
            "nul\0.sf2",
            "line\nbreak.sf2",
            "",
        ] {
            assert!(!is_plain_file_name(hostile), "{hostile:?}");
            // A line break would end the line: what follows it is another line.
            if !hostile.contains('\n') {
                let settings = Settings::parse(&format!("soundfont=file:{hostile}\n"));
                assert_eq!(settings.soundfont, SoundFontChoice::Builtin, "{hostile:?}");
            }
        }
        assert!(!is_plain_file_name(&"a".repeat(256)));
        assert!(is_plain_file_name(&"a".repeat(255)));
        for fine in [
            "Piano.sf2",
            "a b.sf2",
            "日本語.sf2",
            "x-1.sf2",
            "GM (2).sf2",
        ] {
            assert!(is_plain_file_name(fine), "{fine:?}");
        }
    }

    #[test]
    fn a_hostile_name_is_dropped_when_the_file_is_saved_again() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        std::fs::write(&path, "soundfont=file:../evil.sf2\nkeep=me\n").unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.soundfont, SoundFontChoice::Builtin);
        settings.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{}keep=me\n", default_text())
        );
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_no_temporary_file() {
        let temp = TempDir::new();
        let path = temp.0.join("settings.ini");
        chosen("One.sf2").save(&path).unwrap();
        chosen("Two.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("Two.sf2"));
        assert_eq!(temp.names(), ["settings.ini"]);
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file_and_no_temporary_file() {
        let temp = TempDir::new();
        // Renaming a file over a folder fails.
        let path = temp.0.join("settings.ini");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), b"x").unwrap();
        assert!(chosen("One.sf2").save(&path).is_err());
        assert_eq!(temp.names(), ["settings.ini"]);
        assert!(path.join("inside").is_file());
    }

    #[test]
    fn saving_makes_the_folder_it_is_missing() {
        let temp = TempDir::new();
        let path = temp.0.join("files/settings.ini");
        chosen("One.sf2").save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen("One.sf2"));
    }

    fn system() -> Settings {
        Settings {
            scale_mode: ScaleMode::Stretch,
            master_volume: 70,
            shared_folder_asked: true,
            unknown: vec![("future".to_owned(), "1".to_owned())],
            ..Settings::default()
        }
    }

    #[test]
    fn an_override_holds_only_what_differs_from_the_system() {
        let base = system();
        let game = Settings {
            filter_mode: FilterMode::Linear,
            bgm_volume: 40,
            ..base.clone()
        };
        let text = game.to_override_text(&base);
        let keys: Vec<&str> = text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split_once('=').unwrap().0)
            .collect();
        assert_eq!(keys, ["filter_mode", "bgm_volume"]);
    }

    #[test]
    fn an_override_laid_over_the_system_gives_the_game_its_settings() {
        let base = system();
        let game = Settings {
            filter_mode: FilterMode::Linear,
            bgm_volume: 40,
            ..base.clone()
        };
        let text = game.to_override_text(&base);
        assert_eq!(Settings::parse_override(&base, &text), game);
    }

    #[test]
    fn a_setting_the_override_leaves_out_follows_the_system() {
        let game = Settings {
            filter_mode: FilterMode::Linear,
            ..system()
        };
        let text = game.to_override_text(&system());
        let moved = Settings {
            scale_mode: ScaleMode::IntegerScale,
            master_volume: 10,
            ..system()
        };
        let layered = Settings::parse_override(&moved, &text);
        assert_eq!(layered.scale_mode, ScaleMode::IntegerScale);
        assert_eq!(layered.master_volume, 10);
        assert_eq!(layered.filter_mode, FilterMode::Linear);
    }

    #[test]
    fn a_nonsense_value_in_an_override_keeps_the_system_value() {
        let base = system();
        let layered = Settings::parse_over(
            &base,
            "master_volume=loud\nscale_mode=sideways\npad_opacity=?\n",
        );
        assert_eq!(layered.master_volume, 70);
        assert_eq!(layered.scale_mode, ScaleMode::Stretch);
        assert_eq!(layered.pad_opacity, base.pad_opacity);
    }

    #[test]
    fn an_override_never_carries_what_belongs_to_the_whole_app() {
        let base = system();
        let layered = Settings::parse_override(&base, "shared_folder_asked=0\nmystery=2\n");
        assert_eq!(layered, base);
        let game = Settings {
            unknown: Vec::new(),
            shared_folder_asked: false,
            ..base.clone()
        };
        let text = game.to_override_text(&base);
        assert!(!text.contains("shared_folder_asked"));
        assert!(!text.contains("future"));
    }

    #[test]
    fn parsing_over_the_defaults_is_parsing() {
        let text = "scale_mode=stretch\nmaster_volume=33\nodd=1\n";
        assert_eq!(
            Settings::parse_over(&Settings::default(), text),
            Settings::parse(text)
        );
    }

    #[test]
    fn saving_an_override_writes_the_differences_and_deleting_it_restores_the_system() {
        let temp = TempDir::new();
        let path = temp.0.join("games/one.ini");
        let base = system();
        let game = Settings {
            filter_mode: FilterMode::Linear,
            ..base.clone()
        };
        game.save_override(&base, &path).unwrap();
        assert_eq!(Settings::load_override(&base, &path), game);
        delete_override(&path).unwrap();
        assert_eq!(Settings::load_override(&base, &path), base);
        // Deleting what is not there is not an error.
        delete_override(&path).unwrap();
    }

    #[test]
    fn an_override_that_differs_in_nothing_leaves_no_file() {
        let temp = TempDir::new();
        let path = temp.0.join("one.ini");
        let base = system();
        Settings {
            filter_mode: FilterMode::Linear,
            ..base.clone()
        }
        .save_override(&base, &path)
        .unwrap();
        assert!(path.is_file());
        base.save_override(&base, &path).unwrap();
        assert!(!path.exists());
    }
}
