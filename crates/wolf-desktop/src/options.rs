//! The command line: the game, `--game-passphrase`, `--keys-file`, and the presentation and pacing
//! switches. Every switch is a flag with an environment equivalent, parsed here
//! and nowhere else; a flag beats its environment variable, which beats the
//! default, and the defaults are today's behaviour.
//!
//! | flag                          | environment               | default      |
//! |-------------------------------|---------------------------|--------------|
//! | `--renderer auto\|wgpu\|software` | `EASYWOLF_RENDERER`    | `auto`       |
//! | `--gpu-power low\|high`        | `EASYWOLF_GPU_POWER`      | `low`        |
//! | `--present-mode MODE`         | `EASYWOLF_PRESENT_MODE`   | `auto-vsync` |
//! | `--frame-latency 1\|2\|3`      | `EASYWOLF_FRAME_LATENCY`  | `1`          |
//! | `--tick-source auto\|timer\|vsync` | `EASYWOLF_TICK_SOURCE` | `auto`     |
//! | `--timer default\|precise`    | `EASYWOLF_TIMER`          | `default`    |
//! | `--spin-ms N`                 | `EASYWOLF_SPIN_MS`        | `0` (`1` with `--timer precise`) |
//! | `--scale-filter nearest\|linear` | `EASYWOLF_SCALE_FILTER` | `nearest`   |
//! | `--integer-scale on\|off`     | `EASYWOLF_INTEGER_SCALE`  | `off`        |
//! | `--host-locale ja\|en`        | `EASYWOLF_HOST_LOCALE`    | `ja`         |
//! | `--pacing-log FILE`           | `EASYWOLF_PACING_LOG`     | none         |
//! | `--game-passphrase HEX`           | `EASYWOLF_GAME_PASSPHRASE`    | none         |
//! | `--keys-file PATH`            | `EASYWOLF_KEYS_FILE`      | none         |
//! | `--load-state PATH`           | `EASYWOLF_LOAD_STATE`     | none         |
//! | `--paused`                    | `EASYWOLF_PAUSED` (`1`)   | off          |
//!
//! `--pack [GAME]` switches the program to packaging a game for other platforms (see
//! [`PackCommand`]); its own flags (`--targets`, `--out`, `--compress`, `--arch`,
//! `--template-dir`, `--release-tag`, `--android-key`, `--soundfont`, `--config`, `--preset`,
//! `--embed-config`, `--include-saves`) only count with it. The last two take no value
//! (`--embed-config=off` turns an `EASYWOLF_PACK_EMBED_CONFIG` on off again).

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use wolf_host::pack_config::PackPreset;

use crate::pack::{Compress, Target, parse_targets};
use crate::templates::{Arch, RELEASE_TAG_ENV};

/// A setting with a fixed set of spellings.
trait Choice: Sized + Copy + PartialEq + 'static {
    const CHOICES: &'static [(&'static str, Self)];

    fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        Self::CHOICES
            .iter()
            .find(|(name, _)| *name == value)
            .map(|&(_, choice)| choice)
    }

    fn name(self) -> &'static str {
        Self::CHOICES
            .iter()
            .find(|&&(_, choice)| choice == self)
            .map_or("?", |&(name, _)| name)
    }

    fn names() -> String {
        Self::CHOICES
            .iter()
            .map(|&(name, _)| name)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Choice for Compress {
    const CHOICES: &'static [(&'static str, Self)] = &[
        ("none", Self::None),
        ("lossless", Self::Lossless),
        ("balanced", Self::Balanced),
        ("lossy", Self::Lossy),
    ];
}

impl Choice for wolf_core::HostLocale {
    const CHOICES: &'static [(&'static str, Self)] = &[
        (Self::Japanese.name(), Self::Japanese),
        (Self::English.name(), Self::English),
    ];
}

impl Choice for Arch {
    const CHOICES: &'static [(&'static str, Self)] = &Arch::NAMES;
}

impl Choice for PackPreset {
    const CHOICES: &'static [(&'static str, Self)] = &[
        (Self::Full.name(), Self::Full),
        (Self::Commercial.name(), Self::Commercial),
        (Self::Minimal.name(), Self::Minimal),
        (Self::Kiosk.name(), Self::Kiosk),
    ];
}

/// What `--pack` asks for: the game (a folder or a `.zip`, `.7z` or `.rar` archive) and how to turn it into builds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackCommand {
    /// The game's folder or archive, from `--pack GAME` or the game argument; `None` opens the shelf's Export
    /// sheet to pick one.
    pub game: Option<PathBuf>,
    /// `--targets`: the platforms. `None` opens the Export sheet instead of packaging at once.
    pub targets: Option<Vec<Target>>,
    /// `--out`: where the builds go; `None` for the default (`EasyWolf-Exports/<game>`).
    pub out: Option<PathBuf>,
    /// `--compress`: the compression profile.
    pub compress: Compress,
    /// `--arch`: the processor of the Windows and Linux runtimes; `x86_64` when `None` was given.
    pub arch: Arch,
    /// `--template-dir`: a folder with the release files, so that nothing is downloaded.
    pub template_dir: Option<PathBuf>,
    /// `--release-tag`: the release the templates come from; the newest when `None`.
    pub release_tag: Option<String>,
    /// `--android-key`: the PEM key the APK is signed with; the automatic creator key when `None`.
    pub android_key: Option<PathBuf>,
    /// `--soundfont`: the SoundFont of a game whose folder holds none.
    pub soundfont: Option<PathBuf>,
    /// `--config`: the `easywolf.toml` the builds get; the game's own when `None`.
    pub config: Option<PathBuf>,
    /// `--preset`: the preset the builds' manifest names; the manifest's own when `None`.
    pub preset: Option<PackPreset>,
    /// `--embed-config`: carry the manifest inside the Windows and Linux executables instead of
    /// beside them.
    pub embed_config: bool,
    /// `--include-saves`: the builds get the save files of the game's folder too.
    pub include_saves: bool,
}

/// wgpu's present modes, as `--present-mode` names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentModeChoice {
    /// `Fifo` or `FifoRelaxed`, whichever the surface offers (today's).
    #[default]
    AutoVsync,
    Fifo,
    FifoRelaxed,
    Mailbox,
    Immediate,
    /// Immediate, Mailbox or Fifo, in that order of preference.
    AutoNoVsync,
}

impl Choice for PresentModeChoice {
    const CHOICES: &'static [(&'static str, Self)] = &[
        ("auto-vsync", Self::AutoVsync),
        ("fifo", Self::Fifo),
        ("fifo-relaxed", Self::FifoRelaxed),
        ("mailbox", Self::Mailbox),
        ("immediate", Self::Immediate),
        ("auto-no-vsync", Self::AutoNoVsync),
    ];
}

impl PresentModeChoice {
    pub fn to_wgpu(self) -> wgpu::PresentMode {
        match self {
            Self::AutoVsync => wgpu::PresentMode::AutoVsync,
            Self::Fifo => wgpu::PresentMode::Fifo,
            Self::FifoRelaxed => wgpu::PresentMode::FifoRelaxed,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
            Self::AutoNoVsync => wgpu::PresentMode::AutoNoVsync,
        }
    }

    /// The name `--present-mode` takes.
    pub fn label(self) -> &'static str {
        self.name()
    }
}

/// What decides when a tick runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TickSource {
    /// Presented frames when the display's rate allows it, else the timer,
    /// sharpened, without a notice.
    #[default]
    Auto,
    /// A free-running 60 Hz clock.
    Timer,
    /// Presented frames, when the display's rate allows it.
    Vsync,
}

impl Choice for TickSource {
    const CHOICES: &'static [(&'static str, Self)] = &[
        ("auto", Self::Auto),
        ("timer", Self::Timer),
        ("vsync", Self::Vsync),
    ];
}

impl TickSource {
    pub fn label(self) -> &'static str {
        self.name()
    }
}

/// The operating system's timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimerMode {
    #[default]
    Default,
    /// Raises the timer resolution (Windows) and spins the last stretch.
    Precise,
}

impl Choice for TimerMode {
    const CHOICES: &'static [(&'static str, Self)] =
        &[("default", Self::Default), ("precise", Self::Precise)];
}

impl TimerMode {
    pub fn label(self) -> &'static str {
        self.name()
    }
}

/// How the game's frame is sampled when it is scaled into the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleFilter {
    #[default]
    Nearest,
    Linear,
}

impl Choice for ScaleFilter {
    const CHOICES: &'static [(&'static str, Self)] =
        &[("nearest", Self::Nearest), ("linear", Self::Linear)];
}

impl ScaleFilter {
    pub fn label(self) -> &'static str {
        self.name()
    }

    pub fn to_wgpu(self) -> wgpu::FilterMode {
        match self {
            Self::Nearest => wgpu::FilterMode::Nearest,
            Self::Linear => wgpu::FilterMode::Linear,
        }
    }
}

/// Which presentation backend shows the game, as `--renderer` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererChoice {
    /// wgpu, or the software presenter when the GPU cannot be initialized.
    #[default]
    Auto,
    /// wgpu only: an initialization failure is an error.
    Wgpu,
    /// The CPU presenter (softbuffer) only: no GPU adapter is ever requested.
    Software,
}

impl Choice for RendererChoice {
    // `softbuffer` is the spelling `EASYWOLF_RENDERER` accepted before `--renderer` existed.
    const CHOICES: &'static [(&'static str, Self)] = &[
        ("auto", Self::Auto),
        ("wgpu", Self::Wgpu),
        ("software", Self::Software),
        ("softbuffer", Self::Software),
    ];
}

impl RendererChoice {
    pub fn label(self) -> &'static str {
        self.name()
    }
}

/// Which GPU of a machine with two draws the game, as `--gpu-power` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuPower {
    /// The integrated GPU, which a 2D game needs no more than; the other when there is none.
    #[default]
    Low,
    /// The discrete GPU.
    High,
}

impl Choice for GpuPower {
    const CHOICES: &'static [(&'static str, Self)] = &[("low", Self::Low), ("high", Self::High)];
}

impl GpuPower {
    pub fn label(self) -> &'static str {
        self.name()
    }

    pub fn to_wgpu(self) -> wgpu::PowerPreference {
        match self {
            Self::Low => wgpu::PowerPreference::LowPower,
            Self::High => wgpu::PowerPreference::HighPerformance,
        }
    }
}

/// An on/off switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnOff {
    On,
    Off,
}

impl Choice for OnOff {
    const CHOICES: &'static [(&'static str, Self)] = &[("on", Self::On), ("off", Self::Off)];
}

/// The longest `--spin-ms`: past a tick interval the wait would never sleep.
pub const MAX_SPIN_MS: u32 = 16;

/// The presentation and pacing switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacingOptions {
    /// Which backend presents the frames.
    pub renderer: RendererChoice,
    /// Which GPU the wgpu presenter asks for.
    pub gpu_power: GpuPower,
    pub present_mode: PresentModeChoice,
    /// `desired_maximum_frame_latency`: 1, 2 or 3.
    pub frame_latency: u32,
    pub tick_source: TickSource,
    /// `--timer`, if given (see [`Self::timer_mode`]).
    pub timer: Option<TimerMode>,
    /// `--spin-ms`, if given (see [`Self::spin`]).
    pub spin_ms: Option<u32>,
    pub scale_filter: ScaleFilter,
    /// Scale the game by whole factors only.
    pub integer_scale: bool,
    /// Where the per-frame CSV goes.
    pub pacing_log: Option<PathBuf>,
    /// `--host-locale`: the Windows host the engine stands for ([`wolf_core::HostLocale`]).
    pub host_locale: wolf_core::HostLocale,
}

impl Default for PacingOptions {
    fn default() -> Self {
        Self {
            renderer: RendererChoice::default(),
            gpu_power: GpuPower::default(),
            present_mode: PresentModeChoice::default(),
            frame_latency: 1,
            tick_source: TickSource::default(),
            timer: None,
            spin_ms: None,
            scale_filter: ScaleFilter::default(),
            integer_scale: false,
            pacing_log: None,
            host_locale: wolf_core::HostLocale::default(),
        }
    }
}

impl PacingOptions {
    /// The switches in effect, for the boot log.
    pub fn summary(&self) -> String {
        let (timer, spin) = if self.auto_sharpens_timer() {
            ("auto", "auto".to_owned())
        } else {
            let spin = format!("{}ms", self.spin().as_millis());
            (self.timer_mode().label(), spin)
        };
        let log = self
            .pacing_log
            .as_deref()
            .map_or_else(|| "none".to_owned(), |path| path.display().to_string());
        format!(
            "renderer={} present-mode={} frame-latency={} tick-source={} timer={timer} spin={spin} \
             scale-filter={} integer-scale={} gpu-power={} host-locale={} pacing-log={log}",
            self.renderer.label(),
            self.present_mode.label(),
            self.frame_latency,
            self.tick_source.label(),
            self.scale_filter.label(),
            if self.integer_scale { "on" } else { "off" },
            self.gpu_power.label(),
            self.host_locale.name(),
        )
    }

    /// The timer asked for: `--timer`, else the operating system's as it is.
    pub fn timer_mode(&self) -> TimerMode {
        self.timer.unwrap_or_default()
    }

    /// Whether `--tick-source auto`, when it leaves the ticks on the timer, may
    /// raise the timer resolution and spin: neither `--timer` nor `--spin-ms`
    /// was given.
    pub fn auto_sharpens_timer(&self) -> bool {
        self.tick_source == TickSource::Auto && self.timer.is_none() && self.spin_ms.is_none()
    }

    /// How long before a tick's deadline the timer tick source stops sleeping
    /// and spins: `--spin-ms`, else 1 ms with `--timer precise`, else none
    /// ([`Self::auto_sharpens_timer`] aside).
    pub fn spin(&self) -> Duration {
        let ms = self
            .spin_ms
            .unwrap_or(u32::from(self.timer_mode() == TimerMode::Precise));
        Duration::from_millis(u64::from(ms))
    }
}

/// Game.exe's launch arguments (`01control`, "Game.exe's start-up
/// arguments"), which a game's shortcut or batch file passes on. They keep
/// Game.exe's spelling: no `--`, and the folder names follow their flag as a
/// separate argument.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootFlags {
    /// `Test_Of_Main`: starts in test play, as the editor does (system
    /// variable 112 reads 1).
    pub test_play: bool,
    /// `Use_Debug_Window`: opens the debug window at start. Only counts
    /// together with [`Self::test_play`].
    pub debug_window: bool,
    /// `-basic "<folder>"`: the base data folder replacing `BasicData`.
    pub basic: Option<String>,
    /// `-basic2 "<folder>"`: the base data folder tried when [`Self::basic`]
    /// names none that exists; `BasicData` after both.
    pub basic2: Option<String>,
    /// `-f "<folder>"`: the data folder replacing `Data`.
    pub data_folder: Option<String>,
    /// `--library-root` and `--library-game`: the game was chosen in the library, which gives it
    /// its own settings and patches.
    pub library: Option<LibraryGame>,
}

/// A game chosen in the library: where the library keeps its files, and the name it keeps this
/// game's under.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryGame {
    /// The library's folder.
    pub root: PathBuf,
    /// The game's name there.
    pub slug: String,
}

impl LibraryGame {
    /// The file of this game's own settings, when the player made any.
    pub fn settings_file(&self) -> Option<PathBuf> {
        let file = wolf_host::library::LibraryPaths::in_root(&self.root)
            .settings_dir
            .join(format!("{}.ini", self.slug));
        file.is_file().then_some(file)
    }
}

/// The library's flags, which only the library itself passes to the game it starts.
const LIBRARY_ROOT: &str = "--library-root";
const LIBRARY_GAME: &str = "--library-game";

/// The flags of `--pack`.
const PACKING_FLAGS: [&Flag; 12] = [
    &TARGETS,
    &OUT,
    &COMPRESS,
    &ARCH,
    &TEMPLATE_DIR,
    &RELEASE_TAG,
    &ANDROID_KEY,
    &SOUNDFONT,
    &CONFIG,
    &PRESET,
    &INCLUDE_SAVES,
    &EMBED_CONFIG,
];

/// Of the command line `args` (the program name first), what a game started from the library gets
/// too: everything but the program name and the packaging options.
pub fn game_arguments(args: &[OsString]) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut args = args.iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        let name = text.split_once('=').map_or(&*text, |(name, _)| name);
        let flag = PACKING_FLAGS.iter().find(|flag| flag.name == name);
        if name == "--pack" {
            if !text.contains('=') {
                args.next_if(|next| !next.to_string_lossy().starts_with('-'));
            }
        } else if let Some(flag) = flag {
            if !text.contains('=') && !flag.value.is_empty() {
                args.next();
            }
        } else {
            kept.push(arg.clone());
        }
    }
    kept
}

impl BootFlags {
    /// Whether the debug window opens at start: asked for, and in test play.
    pub const fn opens_debug_window(&self) -> bool {
        self.test_play && self.debug_window
    }

    /// The base data folder names to try for `BasicData`, in order of
    /// preference, ending with `BasicData` itself.
    pub fn basic_folders(&self) -> Vec<&str> {
        self.basic
            .iter()
            .chain(&self.basic2)
            .map(String::as_str)
            .chain(std::iter::once(BASIC_DATA_FOLDER))
            .collect()
    }
}

/// The developer's launch options ([`crate::app::DesktopApp::apply_debug_launch`]): a savestate
/// to start from and the developer pause. Either unlocks the developer keys for the session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugLaunch {
    /// `--load-state PATH`: a `.ewstate` savestate, or a `.ewbug.zip` bug bundle's
    /// `state.ewstate`, restored as the game starts.
    pub load_state: Option<PathBuf>,
    /// `--paused`: the game starts in the developer pause, on its first frame (or the loaded
    /// one).
    pub paused: bool,
}

/// The environment variable that starts the game paused, as `--paused`: `1`, `true`, `on` or
/// `yes`.
pub const PAUSED_ENV: &str = "EASYWOLF_PAUSED";

/// The environment variable a developer sets to `1` to have every frame presented, also one
/// identical to the frame on screen.
pub const PRESENT_ALL_ENV: &str = "EASYWOLF_PRESENT_ALL";

/// Whether [`PRESENT_ALL_ENV`] is set to `1`.
#[must_use]
pub fn presents_every_frame() -> bool {
    std::env::var_os(PRESENT_ALL_ENV).is_some_and(|value| value == "1")
}
/// The switch that starts the game paused.
const PAUSED: &str = "--paused";

/// Whether the environment value `value` switches something on.
fn is_on(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// The base data folder of a game that names no other.
pub const BASIC_DATA_FOLDER: &str = "BasicData";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub struct CommandLine {
    /// The game: a folder, or a `.zip`, `.7z`, `.rar` or `.wolf` file.
    pub game: Option<PathBuf>,
    /// The game passphrase in hexadecimal, from `--game-passphrase` or the environment.
    pub game_passphrase: Option<String>,
    /// The `keys.toml` to read in addition to the ones found by the search, from `--keys-file` or
    /// the environment.
    pub keys_file: Option<PathBuf>,
    /// `--help` or `-h`: print [`help_text`] and stop.
    pub help: bool,
    pub pacing: PacingOptions,
    /// Game.exe's own launch arguments.
    pub boot: BootFlags,
    /// `--pack`: package a game instead of playing one.
    pub pack: Option<PackCommand>,
    /// `--load-state` and `--paused`.
    pub debug: DebugLaunch,
}

/// Game.exe's launch arguments, as `01control` spells them.
const TEST_OF_MAIN: &str = "Test_Of_Main";
const USE_DEBUG_WINDOW: &str = "Use_Debug_Window";
const BASIC: &str = "-basic";
const BASIC2: &str = "-basic2";
const DATA_FOLDER: &str = "-f";

/// The environment variable that names the game passphrase, as `--game-passphrase`.
pub const GAME_PASSPHRASE_ENV: &str = "EASYWOLF_GAME_PASSPHRASE";

/// One flag: its name, environment equivalent, argument and description.
struct Flag {
    name: &'static str,
    env: &'static str,
    value: &'static str,
    help: &'static str,
}

const GAME_PASSPHRASE: Flag = Flag {
    name: "--game-passphrase",
    env: GAME_PASSPHRASE_ENV,
    value: "HEX",
    help: "The game passphrase of a game its creator locked, in hexadecimal.",
};
const KEYS_FILE: Flag = Flag {
    name: "--keys-file",
    env: "EASYWOLF_KEYS_FILE",
    value: "PATH",
    help: "A keys.toml file that adds archive parameters to the built-in ones. The file must exist \
           and be valid. Without it, a keys.toml beside the executable, in the game's folder or in \
           the user's configuration folder is read when present.",
};
const LOAD_STATE: Flag = Flag {
    name: "--load-state",
    env: "EASYWOLF_LOAD_STATE",
    value: "PATH",
    help: "Start from a savestate: a .ewstate file (Shift+F6 writes quicksave.ewstate) or a \
           .ewbug.zip bug bundle (F10), whose state.ewstate is restored as the game starts. \
           Unlocks the developer keys for the session.",
};
const PACING_LOG: Flag = Flag {
    name: "--pacing-log",
    env: "EASYWOLF_PACING_LOG",
    value: "FILE",
    help: "Write a CSV row per presented frame to FILE, and a summary of the run to FILE.summary.txt \
           and stderr on exit. Off by default.",
};
const RENDERER: Flag = Flag {
    name: "--renderer",
    env: "EASYWOLF_RENDERER",
    value: "auto|wgpu|software",
    help: "Which backend presents the game: auto (default), wgpu (the GPU) with the software \
           presenter as the fallback when no adapter starts; wgpu, the GPU only, and a failure \
           to start it is an error; or software, the CPU presenter (softbuffer), which never \
           touches a GPU driver and so keeps the memory a driver takes (--gpu-power, \
           --present-mode, --frame-latency and --scale-filter then have no effect). softbuffer is \
           accepted as another spelling of software.",
};
const GPU_POWER: Flag = Flag {
    name: "--gpu-power",
    env: "EASYWOLF_GPU_POWER",
    value: "low|high",
    help: "Which GPU the wgpu presenter asks for on a machine with two: low (default), the \
           integrated one, which takes less power and memory and is enough for a 2D game; or high, \
           the discrete one. With a single GPU both pick it.",
};
const PRESENT_MODE: Flag = Flag {
    name: "--present-mode",
    env: "EASYWOLF_PRESENT_MODE",
    value: "MODE",
    help: "How frames reach the screen: auto-vsync (default), fifo, fifo-relaxed, mailbox, immediate \
           or auto-no-vsync. A mode the GPU does not offer falls back to auto-vsync with a notice.",
};
const FRAME_LATENCY: Flag = Flag {
    name: "--frame-latency",
    env: "EASYWOLF_FRAME_LATENCY",
    value: "1|2|3",
    help: "How many frames the GPU may queue ahead (the swapchain's desired maximum frame latency). \
           Default 1.",
};
const TICK_SOURCE: Flag = Flag {
    name: "--tick-source",
    env: "EASYWOLF_TICK_SOURCE",
    value: "auto|timer|vsync",
    help: "What decides when a tick runs: auto (default), presented frames when the monitor \
           refreshes at a whole multiple k of the game's frame rate (240 Hz for 60 fps) and \
           presenting waits for it, else the timer; timer, a free-running clock; or vsync, one tick \
           every k-th presented frame, with a notice when it has to fall back to the timer.",
};
const TIMER: Flag = Flag {
    name: "--timer",
    env: "EASYWOLF_TIMER",
    value: "default|precise",
    help: "default (default), the operating system's timer as it is; precise raises the timer \
           resolution to 1 ms for the life of the process (Windows) and, in the timer tick source, \
           sleeps to 1 ms before a tick and spins the rest (see --spin-ms). With neither --timer nor \
           --spin-ms, --tick-source auto does the same when it runs on the timer.",
};
const SPIN_MS: Flag = Flag {
    name: "--spin-ms",
    env: "EASYWOLF_SPIN_MS",
    value: "N",
    help: "In the timer tick source, how many ms before a tick's deadline to stop sleeping and spin, \
           0 to 16. Default 0 (1 with --timer precise, or with --tick-source auto on the timer).",
};
const SCALE_FILTER: Flag = Flag {
    name: "--scale-filter",
    env: "EASYWOLF_SCALE_FILTER",
    value: "nearest|linear",
    help: "How the game's frame is sampled when scaled into the window. Default nearest.",
};
const INTEGER_SCALE: Flag = Flag {
    name: "--integer-scale",
    env: "EASYWOLF_INTEGER_SCALE",
    value: "on|off",
    help: "on scales the frame by whole factors only (black margins around it); off (default) fills \
           the window as far as its aspect ratio allows.",
};

const HOST_LOCALE: Flag = Flag {
    name: "--host-locale",
    env: "EASYWOLF_HOST_LOCALE",
    value: "ja|en",
    help: "The Windows the engine stands for. ja (default) is a Japanese Windows, where a game \
           built before v2.20 that names its font in Japanese gets that font (MS Gothic, Meiryo). \
           en is an English Windows, which cannot read the name and draws Courier New instead.",
};

const TARGETS: Flag = Flag {
    name: "--targets",
    env: "EASYWOLF_PACK_TARGETS",
    value: "LIST",
    help: "With --pack: the platforms to build for, comma-separated: windows, linux, macos, android, \
           web, or all. Without it --pack opens the shelf's Export sheet.",
};
const OUT: Flag = Flag {
    name: "--out",
    env: "EASYWOLF_PACK_OUT",
    value: "DIR",
    help: "With --pack: the folder the builds go to. Default EasyWolf-Exports/<game> on the Desktop, \
           else beside the game's folder.",
};
const COMPRESS: Flag = Flag {
    name: "--compress",
    env: "EASYWOLF_PACK_COMPRESS",
    value: "none|lossless|balanced|lossy",
    help: "With --pack: how the game's PNG images are recompressed in the builds. none (default) \
           keeps every file as it is; lossless rewrites PNGs smaller without changing a pixel; \
           balanced is lossless plus a lossless remux of audio in the desktop builds when ffmpeg is \
           on the PATH; lossy also reduces the PNGs that are not map or tile sheets to 256 colors.",
};
const ARCH: Flag = Flag {
    name: "--arch",
    env: "EASYWOLF_PACK_ARCH",
    value: "x86_64|x86|arm64",
    help: "With --pack: the processor of the Windows and Linux builds. Default x86_64. x86 (32-bit) \
           is Windows only; macOS, Android and Web have one release file for all.",
};
const TEMPLATE_DIR: Flag = Flag {
    name: "--template-dir",
    env: "EASYWOLF_TEMPLATE_DIR",
    value: "DIR",
    help: "With --pack: a folder holding the release files (easywolf-windows-x86_64.exe, \
           easywolf-windows-x86.exe, easywolf-windows-arm64.exe, easywolf-linux-x86_64, \
           easywolf-linux-arm64, easywolf-macos-universal.zip, easywolf-android.apk, \
           easywolf-web.zip; the ones --arch and --targets ask for). Nothing is downloaded; a \
           SHA256SUMS.txt beside them is checked.",
};
const RELEASE_TAG: Flag = Flag {
    name: "--release-tag",
    env: RELEASE_TAG_ENV,
    value: "TAG",
    help: "With --pack: the release the templates are downloaded from (checked against its \
           SHA256SUMS.txt and cached). Default the newest release.",
};
const ANDROID_KEY: Flag = Flag {
    name: "--android-key",
    env: "EASYWOLF_ANDROID_KEY",
    value: "PEM",
    help: "With --pack: the PEM key (and its certificate) the APK is signed with, for a release \
           of your own. Default the creator key kept in the user's data folder.",
};

const SOUNDFONT: Flag = Flag {
    name: "--soundfont",
    env: "EASYWOLF_PACK_SOUNDFONT",
    value: "SF2",
    help: "With --pack: a SoundFont for the MIDI music, for a game whose folder holds none.",
};

const CONFIG: Flag = Flag {
    name: "--config",
    env: "EASYWOLF_PACK_CONFIG",
    value: "PATH",
    help: "With --pack: the easywolf.toml the builds get (which settings players see, what is \
           locked, how the window starts). Default the game's own easywolf.toml, when it has one.",
};
const PRESET: Flag = Flag {
    name: "--preset",
    env: "EASYWOLF_PACK_PRESET",
    value: "full|commercial|minimal|kiosk",
    help: "With --pack: the preset of the builds' easywolf.toml, in place of the one the file \
           names; without a file the builds get one that says this preset.",
};

const INCLUDE_SAVES: Flag = Flag {
    name: "--include-saves",
    env: "EASYWOLF_PACK_INCLUDE_SAVES",
    value: "",
    help: "With --pack: put the save files (.sav) of the game's folder in the builds too, for a \
           starter save the game needs. Without it they are left out and named. Android and Web \
           builds take only those inside Data. Takes no value; the variable counts when it is 1, \
           true, on or yes.",
};

const EMBED_CONFIG: Flag = Flag {
    name: "--embed-config",
    env: "EASYWOLF_PACK_EMBED_CONFIG",
    value: "",
    help: "With --pack: carry the builds' easywolf.toml inside the Windows executable (as a \
           resource) and the Linux binary (as a checksummed trailer) instead of beside it, so that \
           a player cannot override it by dropping a file next to the game. The macOS bundle always \
           keeps the file (its signature must stay valid). Takes no value; the variable counts when \
           it is 1, true, on or yes, and --embed-config=off beats it.",
};

/// The flags that only mean something with `--pack`.
const PACK_FLAGS: &[&Flag] = &[
    &TARGETS,
    &OUT,
    &COMPRESS,
    &ARCH,
    &TEMPLATE_DIR,
    &RELEASE_TAG,
    &ANDROID_KEY,
    &SOUNDFONT,
    &CONFIG,
    &PRESET,
    &EMBED_CONFIG,
    &INCLUDE_SAVES,
];

const FLAGS: &[&Flag] = &[
    &GAME_PASSPHRASE,
    &KEYS_FILE,
    &LOAD_STATE,
    &PACING_LOG,
    &RENDERER,
    &GPU_POWER,
    &PRESENT_MODE,
    &FRAME_LATENCY,
    &TICK_SOURCE,
    &TIMER,
    &SPIN_MS,
    &SCALE_FILTER,
    &INTEGER_SCALE,
    &HOST_LOCALE,
    &TARGETS,
    &OUT,
    &COMPRESS,
    &ARCH,
    &TEMPLATE_DIR,
    &RELEASE_TAG,
    &ANDROID_KEY,
    &SOUNDFONT,
    &CONFIG,
    &PRESET,
    &EMBED_CONFIG,
    &INCLUDE_SAVES,
];

/// A setting's value and where it came from (the flag, or the variable).
type Given = Option<(&'static str, String)>;

/// `value` as one of `T`'s spellings.
fn choice<T: Choice>(given: Given) -> Result<Option<T>, String> {
    let Some((source, value)) = given else {
        return Ok(None);
    };
    T::parse(&value)
        .map(Some)
        .ok_or_else(|| format!("{source}: \"{value}\" is not one of {}", T::names()))
}

/// `value` as a switch: `on`, `1`, `true`, `yes`, or `off`, `0`, `false`, `no`.
fn switch(given: Given) -> Result<Option<bool>, String> {
    let Some((source, value)) = given else {
        return Ok(None);
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Ok(Some(true)),
        "off" | "0" | "false" | "no" => Ok(Some(false)),
        _ => Err(format!("{source}: \"{value}\" is not on or off")),
    }
}

/// `value` as a whole number in `range`; `expected` finishes the message.
fn number(
    given: Given,
    range: std::ops::RangeInclusive<u32>,
    expected: &str,
) -> Result<Option<u32>, String> {
    let Some((source, value)) = given else {
        return Ok(None);
    };
    value
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| range.contains(n))
        .map(Some)
        .ok_or_else(|| format!("{source}: \"{value}\" is not {expected}"))
}

/// Reads `args` (the program name first) and `env` (a variable's value, if set).
///
/// # Errors
///
/// An unknown option, a flag without its value, a value that is not one of the
/// choices (the message names the flag or the variable it came from), or a
/// second game.
pub fn parse_command_line(
    args: impl IntoIterator<Item = OsString>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<CommandLine, String> {
    let Scanned {
        mut game,
        help,
        paused,
        boot,
        pack,
        pack_game,
        given,
    } = scan_args(args)?;
    let lookup = Lookup { given: &given, env };
    if !pack
        && let Some((flag, _)) = given
            .iter()
            .find(|(flag, _)| PACK_FLAGS.iter().any(|pack| pack.name == flag.name))
    {
        return Err(format!("{} only means something with --pack", flag.name));
    }
    let pack = if pack {
        Some(pack_command(&lookup, pack_game.or_else(|| game.take()))?)
    } else {
        None
    };
    Ok(CommandLine {
        game,
        game_passphrase: lookup.get(&GAME_PASSPHRASE).map(|(_, key)| key),
        keys_file: lookup.get(&KEYS_FILE).map(|(_, path)| PathBuf::from(path)),
        help,
        pacing: pacing_options(&lookup)?,
        boot,
        pack,
        debug: DebugLaunch {
            load_state: lookup.get(&LOAD_STATE).map(|(_, path)| PathBuf::from(path)),
            paused: paused || env(PAUSED_ENV).is_some_and(|value| is_on(&value)),
        },
    })
}

/// What the arguments say before the flags are read: the game, `--help`, the boot flags,
/// `--pack` and its game, and the other flags with their values, in order.
struct Scanned {
    game: Option<PathBuf>,
    help: bool,
    paused: bool,
    boot: BootFlags,
    pack: bool,
    pack_game: Option<PathBuf>,
    given: Vec<(&'static Flag, String)>,
}

/// Scans `args` (the program name first).
fn scan_args(args: impl IntoIterator<Item = OsString>) -> Result<Scanned, String> {
    let mut scanned = Scanned {
        game: None,
        help: false,
        paused: false,
        boot: BootFlags::default(),
        pack: false,
        pack_game: None,
        given: Vec::new(),
    };
    let mut args = args.into_iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--help" || text == "-h" {
            scanned.help = true;
        } else if text == PAUSED {
            scanned.paused = true;
        } else if text == "--pack" {
            scanned.pack = true;
            // The game may follow: `--pack GAME`.
            if let Some(next) = args.next_if(|next| !next.to_string_lossy().starts_with('-')) {
                scanned.pack_game = Some(PathBuf::from(next));
            }
        } else if let Some(value) = text.strip_prefix("--pack=") {
            scanned.pack = true;
            scanned.pack_game = Some(PathBuf::from(value));
        } else if text == LIBRARY_ROOT || text == LIBRARY_GAME {
            let value = args.next().ok_or_else(|| format!("{text} needs a value"))?;
            let library = scanned.boot.library.get_or_insert_default();
            if text == LIBRARY_ROOT {
                library.root = PathBuf::from(value);
            } else {
                library.slug = value.to_string_lossy().into_owned();
            }
        } else if text == TEST_OF_MAIN {
            scanned.boot.test_play = true;
        } else if text == USE_DEBUG_WINDOW {
            scanned.boot.debug_window = true;
        } else if let Some(slot) = [BASIC, BASIC2, DATA_FOLDER]
            .into_iter()
            .find(|name| text == *name)
        {
            let value = folder_value(slot, args.next())?;
            match slot {
                BASIC => scanned.boot.basic = Some(value),
                BASIC2 => scanned.boot.basic2 = Some(value),
                _ => scanned.boot.data_folder = Some(value),
            }
        } else if text.starts_with("--") {
            scanned.given.push(flag_value(&text, &mut args)?);
        } else if scanned.game.is_none() {
            scanned.game = Some(PathBuf::from(&arg));
        } else {
            return Err(format!("unexpected argument {text}"));
        }
    }
    Ok(scanned)
}

/// The folder name after the boot flag `slot`, its quotes trimmed; an error when it is
/// missing or empty.
fn folder_value(slot: &str, next: Option<OsString>) -> Result<String, String> {
    let value = next
        .ok_or_else(|| format!("{slot} needs a folder name"))?
        .to_string_lossy()
        .into_owned();
    let value = value.trim_matches('"').to_owned();
    if value.is_empty() {
        return Err(format!("{slot} needs a folder name"));
    }
    Ok(value)
}

/// The flag `text` names (`--name=value` or `--name value`) and its value.
fn flag_value(
    text: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Result<(&'static Flag, String), String> {
    let (name, inline) = match text.split_once('=') {
        Some((name, value)) => (name, Some(value.to_owned())),
        None => (text, None),
    };
    let flag = FLAGS
        .iter()
        .find(|flag| flag.name == name)
        .ok_or_else(|| format!("unknown option {name} (see --help)"))?;
    let value = match inline {
        Some(value) => value,
        // A flag with no value switches on and takes no argument: `--embed-config GAME`.
        None if flag.value.is_empty() => "on".to_owned(),
        None => args
            .next()
            .ok_or_else(|| format!("{} needs a value: {}", flag.name, flag.value))?
            .to_string_lossy()
            .into_owned(),
    };
    Ok((flag, value))
}

/// Where a flag's value comes from: the last occurrence of the flag, else its variable when
/// that is not blank.
struct Lookup<'a> {
    given: &'a [(&'static Flag, String)],
    env: &'a dyn Fn(&str) -> Option<String>,
}

impl Lookup<'_> {
    fn get(&self, flag: &'static Flag) -> Given {
        self.given
            .iter()
            .rev()
            .find(|(candidate, _)| candidate.name == flag.name)
            .map(|(_, value)| (flag.name, value.clone()))
            .or_else(|| {
                (self.env)(flag.env)
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| (flag.env, value))
            })
    }
}

/// The `--pack` command of `game`, from the pack flags.
fn pack_command(lookup: &Lookup<'_>, game: Option<PathBuf>) -> Result<PackCommand, String> {
    let targets = match lookup.get(&TARGETS) {
        Some((source, text)) => {
            Some(parse_targets(&text).map_err(|error| format!("{source}: {error}"))?)
        }
        None => None,
    };
    Ok(PackCommand {
        game,
        targets,
        out: lookup.get(&OUT).map(|(_, path)| PathBuf::from(path)),
        compress: choice(lookup.get(&COMPRESS))?.unwrap_or_default(),
        arch: choice(lookup.get(&ARCH))?.unwrap_or_default(),
        template_dir: lookup
            .get(&TEMPLATE_DIR)
            .map(|(_, path)| PathBuf::from(path)),
        release_tag: lookup
            .get(&RELEASE_TAG)
            .map(|(_, tag)| tag.trim().to_owned()),
        android_key: lookup
            .get(&ANDROID_KEY)
            .map(|(_, path)| PathBuf::from(path)),
        soundfont: lookup.get(&SOUNDFONT).map(|(_, path)| PathBuf::from(path)),
        config: lookup.get(&CONFIG).map(|(_, path)| PathBuf::from(path)),
        preset: choice(lookup.get(&PRESET))?,
        embed_config: switch(lookup.get(&EMBED_CONFIG))?.unwrap_or(false),
        include_saves: switch(lookup.get(&INCLUDE_SAVES))?.unwrap_or(false),
    })
}

/// The presentation and pacing options, each from its flag or the default.
fn pacing_options(lookup: &Lookup<'_>) -> Result<PacingOptions, String> {
    let defaults = PacingOptions::default();
    Ok(PacingOptions {
        renderer: choice(lookup.get(&RENDERER))?.unwrap_or(defaults.renderer),
        gpu_power: choice(lookup.get(&GPU_POWER))?.unwrap_or(defaults.gpu_power),
        present_mode: choice(lookup.get(&PRESENT_MODE))?.unwrap_or(defaults.present_mode),
        frame_latency: number(lookup.get(&FRAME_LATENCY), 1..=3, "1, 2 or 3")?
            .unwrap_or(defaults.frame_latency),
        tick_source: choice(lookup.get(&TICK_SOURCE))?.unwrap_or(defaults.tick_source),
        timer: choice(lookup.get(&TIMER))?,
        spin_ms: number(
            lookup.get(&SPIN_MS),
            0..=MAX_SPIN_MS,
            &format!("a whole number of ms, 0 to {MAX_SPIN_MS}"),
        )?,
        scale_filter: choice(lookup.get(&SCALE_FILTER))?.unwrap_or(defaults.scale_filter),
        integer_scale: choice::<OnOff>(lookup.get(&INTEGER_SCALE))?
            .map_or(defaults.integer_scale, |switch| switch == OnOff::On),
        pacing_log: lookup.get(&PACING_LOG).map(|(_, path)| PathBuf::from(path)),
        host_locale: choice(lookup.get(&HOST_LOCALE))?.unwrap_or(defaults.host_locale),
    })
}

/// `text` broken into lines of at most `width` characters, each after `indent`.
fn wrap(text: &str, width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            out.push_str(indent);
            out.push_str(&line);
            out.push('\n');
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push_str(indent);
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The text of `--help`.
pub fn help_text() -> String {
    use std::fmt::Write as _;
    let mut text = String::from(
        "Usage: wolf-desktop [OPTIONS] [GAME]\n\n\
         Plays a WOLF RPG game in a window. GAME is a .zip, .7z or .rar archive or a game folder\n\
         of any shape; without one the data folder comes from EASYWOLF_DATA_DIR or the usual\n\
         places.\n\n\
         With --pack [GAME] it builds standalone Windows, Linux, macOS, Android and Web versions of\n\
         the game folder or archive instead: with --targets it runs at once and prints where the\n\
         builds went, without it the shelf's Export sheet opens.\n\n\
         Every option has an environment variable; the option wins over it. The defaults are the\n\
         behaviour without any option.\n\nOptions:\n",
    );
    for flag in FLAGS {
        let usage = format!("  {} {}", flag.name, flag.value);
        let _ = writeln!(text, "{}", usage.trim_end());
        text.push_str(&wrap(flag.help, 84, "        "));
        let _ = writeln!(text, "        Environment: {}", flag.env);
    }
    text.push_str(
        "  --pack [GAME]\n        Package GAME (a game folder, or a .zip, .7z or .rar archive of one) for other\n        platforms; see --targets.\n",
    );
    let _ = writeln!(text, "  {PAUSED}");
    text.push_str(&wrap(
        "Start in the developer pause ([PAUSED]) on the first frame, or the one --load-state \
         restored: F6 resumes and . runs one tick. Unlocks the developer keys for the session.",
        84,
        "        ",
    ));
    let _ = writeln!(text, "        Environment: {PAUSED_ENV}=1");
    text.push_str("  -h, --help\n        Print this text and exit.\n");
    text.push_str(
        "\nGame.exe's launch arguments, as a game's shortcut passes them:\n\
         \x20 Test_Of_Main\n        Start in test play (system variable 112 reads 1).\n\
         \x20 Use_Debug_Window\n        Open the debug window at start; only with Test_Of_Main.\n\
         \x20 -basic FOLDER\n        Read the base data from FOLDER instead of BasicData.\n\
         \x20 -basic2 FOLDER\n        The folder to use when the -basic one is missing; BasicData after both.\n\
         \x20 -f FOLDER\n        Read the game from the FOLDER next to Game.exe instead of Data.\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn parse_with(args: &[&str], env: &[(&str, &str)]) -> Result<CommandLine, String> {
        let env: Vec<(String, String)> = env
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        parse_command_line(
            std::iter::once("easywolf")
                .chain(args.iter().copied())
                .map(OsString::from),
            &|name| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
        )
    }

    fn parse(args: &[&str]) -> Result<CommandLine, String> {
        parse_with(args, &[])
    }

    fn pacing(args: &[&str]) -> PacingOptions {
        parse(args).unwrap().pacing
    }

    #[test]
    fn a_game_from_the_library_gets_the_options_but_not_the_packaging_ones() {
        let args: Vec<OsString> = [
            "easywolf",
            "--pack",
            "Game",
            "--targets",
            "web",
            "--include-saves",
            "--out=o",
            "--renderer",
            "software",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(
            game_arguments(&args),
            [OsString::from("--renderer"), OsString::from("software")]
        );
        let command = parse(&["--library-root", "/lib", "--library-game", "g", "Game"]).unwrap();
        let library = command.boot.library.unwrap();
        assert_eq!(
            (library.root, library.slug.as_str()),
            (PathBuf::from("/lib"), "g")
        );
    }

    #[test]
    fn the_defaults_pace_to_the_display() {
        let command = parse(&[]).unwrap();
        assert_eq!(command.game, None);
        assert_eq!(command.game_passphrase, None);
        assert_eq!(command.keys_file, None);
        assert!(!command.help);
        let options = command.pacing;
        assert_eq!(options, PacingOptions::default());
        assert_eq!(options.renderer, RendererChoice::Auto);
        assert_eq!(options.gpu_power, GpuPower::Low);
        assert_eq!(options.present_mode, PresentModeChoice::AutoVsync);
        assert_eq!(options.frame_latency, 1);
        assert_eq!(options.tick_source, TickSource::Auto);
        assert_eq!(options.timer, None);
        assert_eq!(options.timer_mode(), TimerMode::Default);
        assert_eq!(options.spin(), Duration::ZERO);
        assert!(options.auto_sharpens_timer());
        assert_eq!(options.scale_filter, ScaleFilter::Nearest);
        assert!(!options.integer_scale);
        assert_eq!(options.host_locale, wolf_core::HostLocale::Japanese);
        assert_eq!(options.pacing_log, None);
    }

    #[test]
    fn auto_sharpens_the_timer_unless_it_was_set_by_hand() {
        assert!(pacing(&["--tick-source", "auto"]).auto_sharpens_timer());
        for args in [
            ["--timer", "default"],
            ["--timer", "precise"],
            ["--spin-ms", "0"],
            ["--spin-ms", "2"],
            ["--tick-source", "timer"],
            ["--tick-source", "vsync"],
        ] {
            assert!(!pacing(&args).auto_sharpens_timer(), "{args:?}");
        }
    }

    #[test]
    fn load_state_and_paused_start_a_debugging_session() {
        assert_eq!(parse(&["Game"]).unwrap().debug, DebugLaunch::default());
        let command = parse(&["--load-state", "bug.ewbug.zip", "--paused", "Game"]).unwrap();
        assert_eq!(command.game, Some(PathBuf::from("Game")));
        assert_eq!(
            command.debug,
            DebugLaunch {
                load_state: Some(PathBuf::from("bug.ewbug.zip")),
                paused: true,
            }
        );
        let from_env = parse_with(
            &["Game"],
            &[
                ("EASYWOLF_LOAD_STATE", "quicksave.ewstate"),
                (PAUSED_ENV, "1"),
            ],
        )
        .unwrap();
        assert_eq!(
            from_env.debug.load_state,
            Some(PathBuf::from("quicksave.ewstate"))
        );
        assert!(from_env.debug.paused);
        assert!(!parse_with(&[], &[(PAUSED_ENV, "0")]).unwrap().debug.paused);
        assert!(
            parse_with(&[], &[(PAUSED_ENV, " Yes ")])
                .unwrap()
                .debug
                .paused
        );
        // The flag beats the variable.
        let flag = parse_with(
            &["--load-state=a.ewstate"],
            &[("EASYWOLF_LOAD_STATE", "b.ewstate")],
        )
        .unwrap();
        assert_eq!(flag.debug.load_state, Some(PathBuf::from("a.ewstate")));
        assert!(parse(&["--load-state"]).is_err(), "the path is missing");
        let help = help_text();
        assert!(help.contains("--load-state PATH") && help.contains("EASYWOLF_LOAD_STATE"));
        assert!(help.contains("--paused") && help.contains("EASYWOLF_PAUSED=1"));
    }

    #[test]
    fn game_exes_launch_arguments_are_read() {
        let command = parse(&[
            "Test_Of_Main",
            "Use_Debug_Window",
            "-basic",
            "BasicD2",
            "-basic2",
            "\"Basic Data\"",
            "-f",
            "Data2",
            "Game",
        ])
        .unwrap();
        assert_eq!(command.game, Some(PathBuf::from("Game")));
        assert_eq!(
            command.boot,
            BootFlags {
                test_play: true,
                debug_window: true,
                basic: Some("BasicD2".to_owned()),
                basic2: Some("Basic Data".to_owned()),
                data_folder: Some("Data2".to_owned()),
                library: None,
            }
        );
        assert!(command.boot.opens_debug_window());
        assert_eq!(
            command.boot.basic_folders(),
            ["BasicD2", "Basic Data", "BasicData"]
        );
        // Without them nothing changes.
        let plain = parse(&["Game"]).unwrap().boot;
        assert_eq!(plain, BootFlags::default());
        assert_eq!(plain.basic_folders(), ["BasicData"]);
        assert!(!plain.test_play && plain.data_folder.is_none());
    }

    #[test]
    fn the_debug_window_needs_test_play() {
        let boot = parse(&["Use_Debug_Window"]).unwrap().boot;
        assert!(boot.debug_window && !boot.test_play);
        assert!(!boot.opens_debug_window());
        assert!(parse(&["Test_Of_Main"]).unwrap().boot.test_play);
    }

    #[test]
    fn a_folder_flag_needs_its_folder() {
        for flag in ["-basic", "-basic2", "-f"] {
            let error = parse(&[flag]).unwrap_err();
            assert!(error.contains("needs a folder name"), "{error}");
            let error = parse(&[flag, "\"\""]).unwrap_err();
            assert!(error.contains("needs a folder name"), "{error}");
        }
    }

    #[test]
    fn the_help_names_the_launch_arguments() {
        let help = help_text();
        for name in ["Test_Of_Main", "Use_Debug_Window", "-basic2", "-f FOLDER"] {
            assert!(help.contains(name), "{name}");
        }
    }

    #[test]
    fn every_present_mode_parses_and_maps_to_wgpu() {
        for (name, mode, wgpu_mode) in [
            (
                "auto-vsync",
                PresentModeChoice::AutoVsync,
                wgpu::PresentMode::AutoVsync,
            ),
            ("fifo", PresentModeChoice::Fifo, wgpu::PresentMode::Fifo),
            (
                "fifo-relaxed",
                PresentModeChoice::FifoRelaxed,
                wgpu::PresentMode::FifoRelaxed,
            ),
            (
                "mailbox",
                PresentModeChoice::Mailbox,
                wgpu::PresentMode::Mailbox,
            ),
            (
                "immediate",
                PresentModeChoice::Immediate,
                wgpu::PresentMode::Immediate,
            ),
            (
                "auto-no-vsync",
                PresentModeChoice::AutoNoVsync,
                wgpu::PresentMode::AutoNoVsync,
            ),
        ] {
            let parsed = pacing(&["--present-mode", name]).present_mode;
            assert_eq!(parsed, mode, "{name}");
            assert_eq!(parsed.to_wgpu(), wgpu_mode, "{name}");
            assert_eq!(parsed.label(), name);
        }
        assert_eq!(
            pacing(&["--present-mode=FIFO"]).present_mode,
            PresentModeChoice::Fifo,
            "the = form, any case"
        );
    }

    #[test]
    fn the_frame_latency_is_one_two_or_three() {
        for latency in 1..=3 {
            assert_eq!(
                pacing(&["--frame-latency", &latency.to_string()]).frame_latency,
                latency
            );
        }
        for bad in ["0", "4", "-1", "two", ""] {
            let error = parse(&["--frame-latency", bad]).unwrap_err();
            assert!(
                error.contains("--frame-latency") && error.contains("1, 2 or 3"),
                "{error}"
            );
        }
    }

    #[test]
    fn the_host_locale_switch_parses_ja_and_en_and_defaults_to_ja() {
        assert_eq!(pacing(&[]).host_locale, wolf_core::HostLocale::Japanese);
        assert_eq!(
            pacing(&["--host-locale", "en"]).host_locale,
            wolf_core::HostLocale::English
        );
        assert_eq!(
            pacing(&["--host-locale=JA"]).host_locale,
            wolf_core::HostLocale::Japanese
        );
        let error = parse(&["--host-locale", "fr"]).unwrap_err();
        assert!(
            error.contains("--host-locale") && error.contains("ja, en"),
            "{error}"
        );
    }

    #[test]
    fn the_tick_source_timer_and_scale_switches_parse() {
        let options = pacing(&[
            "--tick-source",
            "vsync",
            "--timer=precise",
            "--scale-filter",
            "linear",
            "--integer-scale",
            "on",
            "--pacing-log",
            "logs/run.csv",
        ]);
        assert_eq!(options.tick_source, TickSource::Vsync);
        assert_eq!(options.timer, Some(TimerMode::Precise));
        assert_eq!(options.scale_filter, ScaleFilter::Linear);
        assert!(options.integer_scale);
        assert_eq!(options.pacing_log, Some(PathBuf::from("logs/run.csv")));
        assert!(!pacing(&["--integer-scale", "off"]).integer_scale);
        assert_eq!(options.tick_source.label(), "vsync");
        assert_eq!(options.timer_mode().label(), "precise");
        assert_eq!(options.scale_filter.label(), "linear");
        assert_eq!(options.scale_filter.to_wgpu(), wgpu::FilterMode::Linear);
        assert_eq!(ScaleFilter::Nearest.to_wgpu(), wgpu::FilterMode::Nearest);
    }

    #[test]
    fn the_gpu_power_comes_from_its_flag_or_variable() {
        assert_eq!(pacing(&["--gpu-power", "high"]).gpu_power, GpuPower::High);
        assert_eq!(pacing(&["--gpu-power= LOW "]).gpu_power, GpuPower::Low);
        let from = |args: &[&str], env: &str| {
            parse_with(args, &[("EASYWOLF_GPU_POWER", env)]).map(|c| c.pacing.gpu_power)
        };
        assert_eq!(from(&[], "high"), Ok(GpuPower::High));
        assert_eq!(from(&["--gpu-power", "low"], "high"), Ok(GpuPower::Low));
        assert_eq!(from(&[], "  "), Ok(GpuPower::Low));
        let error = from(&[], "turbo").unwrap_err();
        assert!(error.starts_with("EASYWOLF_GPU_POWER"), "{error}");
        let error = parse(&["--gpu-power", "max"]).unwrap_err();
        assert!(
            error.contains("--gpu-power") && error.contains("high"),
            "{error}"
        );
        assert!(help_text().contains("--gpu-power low|high"));
        assert!(help_text().contains("EASYWOLF_GPU_POWER"));
    }

    #[test]
    fn the_summary_lists_every_switch_in_effect() {
        assert_eq!(
            PacingOptions::default().summary(),
            "renderer=auto present-mode=auto-vsync frame-latency=1 tick-source=auto \
             timer=auto spin=auto scale-filter=nearest integer-scale=off gpu-power=low host-locale=ja pacing-log=none"
        );
        let options = pacing(&[
            "--renderer",
            "software",
            "--present-mode",
            "fifo",
            "--frame-latency",
            "1",
            "--tick-source",
            "vsync",
            "--timer",
            "precise",
            "--scale-filter",
            "linear",
            "--integer-scale",
            "on",
            "--host-locale",
            "en",
            "--pacing-log",
            "a.csv",
        ]);
        assert_eq!(
            options.summary(),
            "renderer=software present-mode=fifo frame-latency=1 tick-source=vsync \
             timer=precise spin=1ms scale-filter=linear integer-scale=on gpu-power=low host-locale=en pacing-log=a.csv"
        );
    }

    #[test]
    fn the_renderer_is_auto_wgpu_or_software() {
        for (name, expected) in [
            ("auto", RendererChoice::Auto),
            ("wgpu", RendererChoice::Wgpu),
            ("software", RendererChoice::Software),
            // The spelling `EASYWOLF_RENDERER` took before `--renderer` existed.
            ("softbuffer", RendererChoice::Software),
            (" SoftWare ", RendererChoice::Software),
        ] {
            assert_eq!(pacing(&["--renderer", name]).renderer, expected, "{name}");
        }
        assert_eq!(
            pacing(&["--renderer=software"]).renderer,
            RendererChoice::Software
        );
        let error = parse(&["--renderer", "opengl"]).unwrap_err();
        assert!(
            error.contains("--renderer") && error.contains("software"),
            "{error}"
        );
    }

    #[test]
    fn the_renderer_flag_beats_its_variable_which_beats_the_default() {
        let from =
            |args: &[&str], env: &[(&str, &str)]| parse_with(args, env).unwrap().pacing.renderer;
        assert_eq!(
            from(&[], &[("EASYWOLF_RENDERER", "software")]),
            RendererChoice::Software
        );
        assert_eq!(
            from(
                &["--renderer", "wgpu"],
                &[("EASYWOLF_RENDERER", "software")]
            ),
            RendererChoice::Wgpu
        );
        assert_eq!(
            from(&[], &[("EASYWOLF_RENDERER", "  ")]),
            RendererChoice::Auto
        );
        let error = parse_with(&[], &[("EASYWOLF_RENDERER", "opengl")]).unwrap_err();
        assert!(error.contains("EASYWOLF_RENDERER"), "{error}");
    }

    #[test]
    fn the_spin_defaults_follow_the_timer_unless_given() {
        assert_eq!(pacing(&[]).spin(), Duration::ZERO);
        assert_eq!(
            pacing(&["--timer", "precise"]).spin(),
            Duration::from_millis(1)
        );
        assert_eq!(
            pacing(&["--timer", "precise", "--spin-ms", "2"]).spin(),
            Duration::from_millis(2)
        );
        assert_eq!(pacing(&["--spin-ms", "3"]).spin(), Duration::from_millis(3));
        assert_eq!(
            pacing(&["--timer", "precise", "--spin-ms", "0"]).spin(),
            Duration::ZERO,
            "an explicit 0 turns the spin off"
        );
        assert_eq!(pacing(&["--spin-ms", "16"]).spin_ms, Some(16));
        for bad in ["17", "-1", "1.5", "x", ""] {
            let error = parse(&["--spin-ms", bad]).unwrap_err();
            assert!(
                error.contains("--spin-ms") && error.contains("0 to 16"),
                "{error}"
            );
        }
    }

    #[test]
    fn invalid_values_name_the_flag_and_the_choices() {
        for (flag, bad, choice) in [
            ("--present-mode", "vsync", "auto-no-vsync"),
            ("--tick-source", "frame", "timer, vsync"),
            ("--timer", "fast", "default, precise"),
            ("--scale-filter", "cubic", "nearest, linear"),
            ("--integer-scale", "maybe", "on, off"),
        ] {
            let error = parse(&[flag, bad]).unwrap_err();
            assert!(error.starts_with(flag), "{error}");
            assert!(
                error.contains(&format!("\"{bad}\"")) && error.contains(choice),
                "{error}"
            );
        }
    }

    #[test]
    fn a_flag_without_its_value_or_an_unknown_option_is_an_error() {
        for flag in [
            "--present-mode",
            "--frame-latency",
            "--tick-source",
            "--timer",
            "--spin-ms",
            "--scale-filter",
            "--integer-scale",
            "--pacing-log",
            "--game-passphrase",
            "--keys-file",
            "--gpu-power",
        ] {
            let error = parse(&[flag]).unwrap_err();
            assert!(error.contains(flag) && error.contains("needs"), "{error}");
        }
        let error = parse(&["--turbo"]).unwrap_err();
        assert!(
            error.contains("unknown option") && error.contains("--turbo"),
            "{error}"
        );
        assert!(
            parse(&["Game", "Other"])
                .unwrap_err()
                .contains("unexpected argument")
        );
    }

    #[test]
    fn the_environment_supplies_what_the_flags_leave_out() {
        let command = parse_with(
            &[],
            &[
                ("EASYWOLF_PRESENT_MODE", "mailbox"),
                ("EASYWOLF_FRAME_LATENCY", "1"),
                ("EASYWOLF_TICK_SOURCE", "vsync"),
                ("EASYWOLF_TIMER", "precise"),
                ("EASYWOLF_SPIN_MS", "2"),
                ("EASYWOLF_SCALE_FILTER", "linear"),
                ("EASYWOLF_INTEGER_SCALE", "on"),
                ("EASYWOLF_HOST_LOCALE", "en"),
                ("EASYWOLF_PACING_LOG", "run.csv"),
                ("EASYWOLF_RENDERER", "software"),
                ("EASYWOLF_GPU_POWER", "high"),
                ("EASYWOLF_GAME_PASSPHRASE", "ff"),
                ("EASYWOLF_KEYS_FILE", "keys.toml"),
            ],
        )
        .unwrap();
        assert_eq!(
            command.pacing,
            PacingOptions {
                renderer: RendererChoice::Software,
                gpu_power: GpuPower::High,
                present_mode: PresentModeChoice::Mailbox,
                frame_latency: 1,
                tick_source: TickSource::Vsync,
                timer: Some(TimerMode::Precise),
                spin_ms: Some(2),
                scale_filter: ScaleFilter::Linear,
                integer_scale: true,
                pacing_log: Some(PathBuf::from("run.csv")),
                host_locale: wolf_core::HostLocale::English,
            }
        );
        assert_eq!(command.game_passphrase.as_deref(), Some("ff"));
        assert_eq!(command.keys_file, Some(PathBuf::from("keys.toml")));
    }

    #[test]
    fn a_flag_beats_its_environment_variable() {
        let command = parse_with(
            &[
                "--present-mode",
                "fifo",
                "--frame-latency=3",
                "--pacing-log",
                "a.csv",
            ],
            &[
                ("EASYWOLF_PRESENT_MODE", "mailbox"),
                ("EASYWOLF_FRAME_LATENCY", "1"),
                ("EASYWOLF_PACING_LOG", "b.csv"),
            ],
        )
        .unwrap();
        assert_eq!(command.pacing.present_mode, PresentModeChoice::Fifo);
        assert_eq!(command.pacing.frame_latency, 3);
        assert_eq!(command.pacing.pacing_log, Some(PathBuf::from("a.csv")));
    }

    #[test]
    fn an_invalid_environment_value_is_an_error_that_names_the_variable() {
        let error = parse_with(&[], &[("EASYWOLF_PRESENT_MODE", "bogus")]).unwrap_err();
        assert!(error.starts_with("EASYWOLF_PRESENT_MODE"), "{error}");
        let error = parse_with(&[], &[("EASYWOLF_FRAME_LATENCY", "9")]).unwrap_err();
        assert!(error.starts_with("EASYWOLF_FRAME_LATENCY"), "{error}");
        // A flag that overrides it makes the bad variable moot.
        assert!(
            parse_with(
                &["--present-mode", "fifo"],
                &[("EASYWOLF_PRESENT_MODE", "bogus")]
            )
            .is_ok()
        );
    }

    #[test]
    fn an_empty_environment_variable_is_unset() {
        let command = parse_with(
            &[],
            &[("EASYWOLF_PRESENT_MODE", ""), ("EASYWOLF_PACING_LOG", "  ")],
        )
        .unwrap();
        assert_eq!(command.pacing, PacingOptions::default());
    }

    #[test]
    fn the_last_occurrence_of_a_flag_wins() {
        assert_eq!(
            pacing(&["--present-mode", "fifo", "--present-mode", "mailbox"]).present_mode,
            PresentModeChoice::Mailbox
        );
    }

    #[test]
    fn pack_takes_its_game_after_it_or_as_the_game_argument() {
        let pack = |args: &[&str]| parse(args).unwrap().pack.unwrap();
        assert_eq!(pack(&["--pack"]).game, None);
        assert_eq!(pack(&["--pack", "G"]).game, Some(PathBuf::from("G")));
        assert_eq!(pack(&["--pack=G"]).game, Some(PathBuf::from("G")));
        assert_eq!(
            pack(&["--pack", "--targets", "web", "G"]).game,
            Some(PathBuf::from("G"))
        );
        assert_eq!(pack(&["G", "--pack"]).game, Some(PathBuf::from("G")));
        let command = parse(&["--pack", "G"]).unwrap();
        assert_eq!(command.game, None, "the game belongs to the pack command");
        assert!(parse(&["G"]).unwrap().pack.is_none());
    }

    #[test]
    fn the_pack_flags_parse_with_their_defaults() {
        let plain = parse(&["--pack", "G"]).unwrap().pack.unwrap();
        assert_eq!(plain.targets, None);
        assert_eq!(plain.out, None);
        assert_eq!(plain.compress, Compress::None);
        assert_eq!(plain.arch, Arch::X86_64);
        assert_eq!(plain.template_dir, None);
        assert_eq!(plain.release_tag, None);
        assert_eq!(plain.android_key, None);
        let full = parse(&[
            "--pack",
            "G",
            "--targets",
            "windows,web",
            "--out",
            "O",
            "--compress",
            "Balanced",
            "--arch",
            "ARM64",
            "--template-dir=T",
            "--release-tag",
            "v1",
            "--android-key",
            "K.pem",
            "--soundfont",
            "S.sf2",
        ])
        .unwrap()
        .pack
        .unwrap();
        assert_eq!(full.targets, Some(vec![Target::Windows, Target::Web]));
        assert_eq!(full.out, Some(PathBuf::from("O")));
        assert_eq!(full.compress, Compress::Balanced);
        assert_eq!(full.arch, Arch::Arm64);
        assert_eq!(full.template_dir, Some(PathBuf::from("T")));
        assert_eq!(full.release_tag.as_deref(), Some("v1"));
        assert_eq!(full.android_key, Some(PathBuf::from("K.pem")));
        assert_eq!(full.soundfont, Some(PathBuf::from("S.sf2")));
    }

    #[test]
    fn the_pack_environment_fills_in_and_the_flag_wins() {
        let env = [
            ("EASYWOLF_PACK_TARGETS", "linux"),
            (RELEASE_TAG_ENV, "v2"),
            ("EASYWOLF_PACK_COMPRESS", "lossy"),
            ("EASYWOLF_PACK_ARCH", "x86"),
        ];
        let pack = parse_with(&["--pack", "G"], &env).unwrap().pack.unwrap();
        assert_eq!(pack.targets, Some(vec![Target::Linux]));
        assert_eq!(pack.release_tag.as_deref(), Some("v2"));
        assert_eq!(pack.compress, Compress::Lossy);
        assert_eq!(pack.arch, Arch::X86);
        let pack = parse_with(
            &["--pack", "--targets", "web", "--arch", "arm64", "G"],
            &env,
        )
        .unwrap()
        .pack
        .unwrap();
        assert_eq!(pack.targets, Some(vec![Target::Web]));
        assert_eq!(pack.arch, Arch::Arm64, "the flag beats EASYWOLF_PACK_ARCH");
    }

    #[test]
    fn bad_pack_values_name_the_flag() {
        let error = parse(&["--pack", "--targets", "beos"]).unwrap_err();
        assert!(
            error.contains("--targets") && error.contains("beos"),
            "{error}"
        );
        let error = parse(&["--pack", "--compress", "max"]).unwrap_err();
        assert!(
            error.contains("--compress") && error.contains("lossless"),
            "{error}"
        );
        let error = parse_with(&["--pack"], &[("EASYWOLF_PACK_TARGETS", "x")]).unwrap_err();
        assert!(error.contains("EASYWOLF_PACK_TARGETS"), "{error}");
        let error = parse(&["--pack", "--arch", "riscv"]).unwrap_err();
        assert!(
            error.contains("--arch") && error.contains("x86_64") && error.contains("arm64"),
            "{error}"
        );
        let error = parse_with(&["--pack"], &[("EASYWOLF_PACK_ARCH", "ppc")]).unwrap_err();
        assert!(error.contains("EASYWOLF_PACK_ARCH"), "{error}");
    }

    #[test]
    fn the_pack_flags_need_pack() {
        let error = parse(&["G", "--arch", "arm64"]).unwrap_err();
        assert!(
            error.contains("--arch") && error.contains("--pack"),
            "{error}"
        );
        let error = parse(&["G", "--targets", "web"]).unwrap_err();
        assert!(
            error.contains("--targets") && error.contains("--pack"),
            "{error}"
        );
        // Their variables alone change nothing for a player.
        assert!(
            parse_with(&["G"], &[("EASYWOLF_PACK_TARGETS", "web")])
                .unwrap()
                .pack
                .is_none()
        );
    }

    #[test]
    fn the_manifest_flags_parse_and_default_to_the_games_own() {
        let pack = |args: &[&str]| parse(args).unwrap().pack.unwrap();
        let plain = pack(&["--pack", "G"]);
        assert_eq!((plain.config, plain.preset), (None, None));
        let given = pack(&["--pack", "G", "--config", "c.toml", "--preset", "Kiosk"]);
        assert_eq!(given.config, Some(PathBuf::from("c.toml")));
        assert_eq!(given.preset, Some(PackPreset::Kiosk));
        for preset in PackPreset::ALL {
            let flag = format!("--preset={}", preset.name());
            assert_eq!(pack(&["--pack", "G", &flag]).preset, Some(preset));
        }
        let env = [
            ("EASYWOLF_PACK_CONFIG", "e.toml"),
            ("EASYWOLF_PACK_PRESET", "minimal"),
        ];
        let from_env = parse_with(&["--pack", "G"], &env).unwrap().pack.unwrap();
        assert_eq!(from_env.config, Some(PathBuf::from("e.toml")));
        assert_eq!(from_env.preset, Some(PackPreset::Minimal));
        let error = parse(&["--pack", "--preset", "deluxe"]).unwrap_err();
        assert!(
            error.contains("--preset") && error.contains("commercial"),
            "{error}"
        );
        for flag in ["--config", "--preset"] {
            let error = parse(&["G", flag, "full"]).unwrap_err();
            assert!(error.contains(flag) && error.contains("--pack"), "{error}");
        }
        let help = help_text();
        assert!(help.contains("--config PATH"), "{help}");
        assert!(
            help.contains("--preset full|commercial|minimal|kiosk"),
            "{help}"
        );
    }

    #[test]
    fn the_help_names_pack() {
        let help = help_text();
        assert!(help.contains("--pack [GAME]"), "{help}");
        assert!(help.contains("--targets"), "{help}");
        assert!(help.contains("--arch x86_64|x86|arm64"), "{help}");
        assert!(help.contains("EASYWOLF_PACK_ARCH"), "{help}");
        assert!(
            !help.contains("not applied"),
            "--compress is applied now\n{help}"
        );
    }

    #[test]
    fn help_is_a_flag_and_needs_no_game() {
        assert!(parse(&["--help"]).unwrap().help);
        assert!(parse(&["-h"]).unwrap().help);
        assert!(!parse(&["Game"]).unwrap().help);
    }

    #[test]
    fn the_help_lists_every_flag_its_variable_and_its_default() {
        let help = help_text();
        for flag in FLAGS {
            assert!(help.contains(flag.name), "{} missing\n{help}", flag.name);
            assert!(help.contains(flag.env), "{} missing\n{help}", flag.env);
        }
        assert!(FLAGS.len() >= 9);
        assert!(help.contains("--help"));
        assert!(help.contains("Usage:"));
        for mode in PresentModeChoice::CHOICES {
            assert!(help.contains(mode.0), "{}", mode.0);
        }
        assert!(help.contains("default"), "{help}");
    }

    #[test]
    fn the_help_wraps_its_lines() {
        let help = help_text();
        assert!(help.lines().all(|line| line.len() <= 96), "{help}");
        assert_eq!(wrap("one two three", 7, "> "), "> one two\n> three\n");
        assert_eq!(wrap("", 7, "> "), "");
    }

    #[test]
    fn the_game_and_the_game_passphrase_parse_as_before() {
        let command = |game: Option<&str>, key: Option<&str>| {
            (game.map(PathBuf::from), key.map(str::to_owned))
        };
        let read = |args: &[&str], env: Option<&str>| {
            let env: Vec<(&str, &str)> =
                env.map(|k| (GAME_PASSPHRASE_ENV, k)).into_iter().collect();
            parse_with(args, &env).map(|c| (c.game, c.game_passphrase))
        };
        assert_eq!(read(&[], None), Ok(command(None, None)));
        assert_eq!(read(&["Game"], None), Ok(command(Some("Game"), None)));
        assert_eq!(
            read(&["--game-passphrase", "4a6f", "Game"], None),
            Ok(command(Some("Game"), Some("4a6f")))
        );
        assert_eq!(
            read(&["Game", "--game-passphrase=4a6f"], Some("ff")),
            Ok(command(Some("Game"), Some("4a6f"))),
            "the flag wins over the environment"
        );
        assert_eq!(
            read(&["Game"], Some("ff")),
            Ok(command(Some("Game"), Some("ff")))
        );
        assert_eq!(read(&["Game"], Some("  ")), Ok(command(Some("Game"), None)));
        assert!(read(&["--game-passphrase"], None).is_err());
        assert!(read(&["A", "B"], None).is_err());
    }

    #[test]
    fn the_keys_file_comes_from_the_flag_or_the_variable() {
        let read = |args: &[&str], env: &[(&str, &str)]| {
            parse_with(args, env).map(|command| command.keys_file)
        };
        assert_eq!(read(&[], &[]), Ok(None));
        assert_eq!(
            read(&["--keys-file", "a.toml"], &[]),
            Ok(Some(PathBuf::from("a.toml")))
        );
        assert_eq!(
            read(&["--keys-file=a.toml", "Game"], &[]),
            Ok(Some(PathBuf::from("a.toml")))
        );
        assert_eq!(
            read(&[], &[("EASYWOLF_KEYS_FILE", "b.toml")]),
            Ok(Some(PathBuf::from("b.toml")))
        );
        assert_eq!(
            read(
                &["--keys-file", "a.toml"],
                &[("EASYWOLF_KEYS_FILE", "b.toml")]
            ),
            Ok(Some(PathBuf::from("a.toml"))),
            "the flag wins over the environment"
        );
        assert_eq!(read(&[], &[("EASYWOLF_KEYS_FILE", " ")]), Ok(None));
        assert!(read(&["--keys-file"], &[]).is_err());
    }

    #[test]
    fn saves_are_included_only_when_asked_for() {
        let pack = |args: &[&str]| parse(args).unwrap().pack.unwrap();
        assert!(!pack(&["--pack", "G"]).include_saves);
        assert!(pack(&["--pack", "G", "--include-saves"]).include_saves);
        let env = [("EASYWOLF_PACK_INCLUDE_SAVES", "1")];
        assert!(
            parse_with(&["--pack", "G"], &env)
                .unwrap()
                .pack
                .unwrap()
                .include_saves
        );
        assert!(
            parse(&["G", "--include-saves"]).is_err(),
            "only with --pack"
        );
    }

    #[test]
    fn embed_config_is_a_valueless_pack_flag_with_a_variable() {
        let pack = |args: &[&str]| parse(args).unwrap().pack.unwrap();
        assert!(!pack(&["--pack", "G"]).embed_config);
        let on = pack(&["--pack", "G", "--embed-config"]);
        assert!(on.embed_config);
        assert_eq!(on.game, Some(PathBuf::from("G")));
        // It takes no argument: the game after it is still the game.
        let before = pack(&["--pack", "--embed-config", "G"]);
        assert!(before.embed_config);
        assert_eq!(before.game, Some(PathBuf::from("G")));
        assert!(pack(&["--pack", "G", "--embed-config=on"]).embed_config);
        assert!(!pack(&["--pack", "G", "--embed-config=off"]).embed_config);
        for value in ["1", "true", "on", "yes", "YES"] {
            let env = [("EASYWOLF_PACK_EMBED_CONFIG", value)];
            let command = parse_with(&["--pack", "G"], &env).unwrap().pack.unwrap();
            assert!(command.embed_config, "{value}");
        }
        for value in ["0", "false", "off", "no"] {
            let env = [("EASYWOLF_PACK_EMBED_CONFIG", value)];
            let command = parse_with(&["--pack", "G"], &env).unwrap().pack.unwrap();
            assert!(!command.embed_config, "{value}");
        }
        // The flag beats the variable.
        let env = [("EASYWOLF_PACK_EMBED_CONFIG", "1")];
        let off = parse_with(&["--pack", "G", "--embed-config=off"], &env).unwrap();
        assert!(!off.pack.unwrap().embed_config);
        // A value that is no switch names its source; without --pack the flag means nothing.
        let error = parse(&["--pack", "G", "--embed-config=maybe"]).unwrap_err();
        assert!(
            error.contains("--embed-config") && error.contains("maybe"),
            "{error}"
        );
        let env = [("EASYWOLF_PACK_EMBED_CONFIG", "later")];
        let error = parse_with(&["--pack", "G"], &env).unwrap_err();
        assert!(error.contains("EASYWOLF_PACK_EMBED_CONFIG"), "{error}");
        let error = parse(&["G", "--embed-config"]).unwrap_err();
        assert!(
            error.contains("--embed-config") && error.contains("--pack"),
            "{error}"
        );
        let help = help_text();
        assert!(
            help.contains("\n  --embed-config\n"),
            "no value, no trailing space\n{help}"
        );
        assert!(help.contains("EASYWOLF_PACK_EMBED_CONFIG"), "{help}");
        assert!(help.lines().all(|line| line == line.trim_end()), "{help}");
    }
}
