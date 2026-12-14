//! The figures the host hands the HUD each frame: performance, memory, pacing, audio
//! and streaming state, gathered in `HudView`.

use super::*;

/// How long the last frame took to simulate and draw, measured by the host.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PerfStats {
    /// Simulation ticks per second.
    pub fps: f32,
    /// A tick's duration in microseconds: the mean over the host's frame-rate window (the first
    /// samples as they come, before a window has closed).
    pub tick_us: u64,
    /// A frame's draw duration in microseconds, averaged as [`Self::tick_us`] is.
    pub draw_us: u64,
    /// Ticks run since the game started.
    pub ticks: u64,
    /// The last probe tap's duration in microseconds (an `EASYWolf`
    /// experiment); `None` before one, and where the host has no clock.
    pub probe_us: Option<u64>,
    /// How evenly frames are paced, for hosts that measure it.
    pub pacing: Option<PacingHud>,
    /// What the process and the host's caches hold, for hosts that measure it.
    pub memory: Option<MemoryStats>,
    /// Where the last frame's time went, phase by phase; `None` where the host has no clock.
    pub phases: Option<PhaseTimes>,
    /// What the hardware scene rasterizer drew; `None` while frames are drawn on the CPU only.
    pub gpu: Option<crate::gpu::GpuHud>,
}

/// `GPU: 12 calls 840 quads 2 fx | up 1 (4K) | pages 1+0 std 1 res 42 | VRAM 18.2M | frames 900`.
pub(super) fn gpu_line(hud: crate::gpu::GpuHud) -> Line {
    let frames = hud.gpu_frames.to_string();
    let stats = hud.stats;
    #[allow(clippy::cast_precision_loss)]
    let vram_mib = stats.vram_bytes as f64 / (1024.0 * 1024.0);
    let upload_kib = stats.upload_bytes.div_ceil(1024);
    vec![
        Span::new(LABEL, "GPU: "),
        Span::new(
            VALUE,
            format!(
                "{} calls {} quads {} fx",
                stats.draw_calls, stats.instances, stats.effects
            ),
        ),
        Span::new(LABEL, " | up "),
        Span::new(VALUE, format!("{} ({upload_kib}K)", stats.uploads)),
        Span::new(LABEL, " | pages "),
        Span::new(
            VALUE,
            format!(
                "{}+{} std {} res {}",
                stats.color_pages, stats.mask_pages, stats.standalone, stats.resident
            ),
        ),
        Span::new(LABEL, " | VRAM "),
        Span::new(VALUE, format!("{vram_mib:.1}M")),
        Span::new(LABEL, " | frames "),
        Span::new(VALUE, frames),
    ]
}

/// Where the last frame's time went, phase by phase, in microseconds, as the engine measures it
/// around its own work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhaseTimes {
    /// The simulation: the ticks of the last step (the event VM, database reads, movement and
    /// collision, the loads the ticks asked for).
    pub vm_us: u64,
    /// The scene's preparation: the cameras, the characters collected with their ground, and the
    /// scene assembled for the rasterizer.
    pub scene_prep_us: u64,
    /// The drawing of the world (map, characters in depth order, panorama, fog) and of the
    /// pictures, the flash and the transition.
    pub render_us: u64,
    /// The message, choice and input windows, and the overlays the front end composes over the
    /// frame (the settings, the HUD).
    pub ui_us: u64,
}

impl PhaseTimes {
    /// The four phases together.
    pub fn total_us(self) -> u64 {
        self.vm_us
            .saturating_add(self.scene_prep_us)
            .saturating_add(self.render_us)
            .saturating_add(self.ui_us)
    }

    /// `Phases: VM 120us | Prep 15us | Render 640us | UI 80us`.
    pub(super) fn line(self) -> Line {
        vec![
            Span::new(LABEL, "Phases: VM "),
            Span::new(VALUE, format!("{}us", self.vm_us)),
            Span::new(LABEL, " | Prep "),
            Span::new(VALUE, format!("{}us", self.scene_prep_us)),
            Span::new(LABEL, " | Render "),
            Span::new(VALUE, format!("{}us", self.render_us)),
            Span::new(LABEL, " | UI "),
            Span::new(VALUE, format!("{}us", self.ui_us)),
        ]
    }
}

/// The figures of the overlay's memory line, read by the host when it builds the view.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MemoryStats {
    /// The process's resident memory now, in MiB; `None` where the host cannot read it.
    pub vm_rss_mib: Option<f32>,
    /// The process's resident peak, in MiB; `None` where the host cannot read it.
    pub vm_hwm_mib: Option<f32>,
    /// The decoded pictures the host keeps, in MiB.
    pub texture_used_mib: f32,
    /// The byte budget of decoded pictures, in MiB; `None` for no limit.
    pub texture_budget_mib: Option<f32>,
    /// The pictures dropped to fit the budget so far.
    pub texture_evictions: u64,
    /// The rasterised glyphs the font caches hold.
    pub glyph_cache_count: usize,
}

impl MemoryStats {
    /// `Mem: RSS 123M HWM 150M | Textures: 12.3M/64.0M (5 evicted) | Glyphs: 420`; a figure the
    /// host could not read, and a budget that is not set, show as `-`.
    pub(super) fn line(self) -> Line {
        let whole = |mib: Option<f32>| mib.map_or_else(|| "-".to_owned(), |m| format!("{m:.0}M"));
        let budget = self
            .texture_budget_mib
            .map_or_else(|| "-".to_owned(), |m| format!("{m:.1}M"));
        vec![
            Span::new(LABEL, "Mem: RSS "),
            Span::new(VALUE, whole(self.vm_rss_mib)),
            Span::new(LABEL, " HWM "),
            Span::new(VALUE, whole(self.vm_hwm_mib)),
            Span::new(LABEL, " | Textures: "),
            Span::new(VALUE, format!("{:.1}M/{budget}", self.texture_used_mib)),
            Span::new(LABEL, " ("),
            Span::new(VALUE, self.texture_evictions.to_string()),
            Span::new(LABEL, " evicted) | Glyphs: "),
            Span::new(VALUE, self.glyph_cache_count.to_string()),
        ]
    }
}

/// The figures of the overlay's pacing line, measured by a front end over its
/// recent frames (see `wolf_host::pacing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacingHud {
    /// The 95th percentile of the time between presents, in microseconds.
    pub present_p95_us: u64,
    /// The 99th percentile of the same, in microseconds.
    pub present_p99_us: u64,
    /// Presents that came over one and a half times the median interval after the one before,
    /// among the recent frames.
    pub hitches: u64,
    /// Ticks that ran more than 1 ms after their scheduled time, since the start.
    pub late_1ms: u64,
    /// Ticks that ran more than 4 ms after their scheduled time, since the start.
    pub late_4ms: u64,
    /// Wake-ups that ran two ticks or more, since the start.
    pub double_ticks: u64,
}

impl PacingHud {
    /// `Pacing: present p95: 16.9ms p99: 33.3ms hitches: 2 late>1ms: 120 late>4ms: 9
    /// double: 3`.
    pub(super) fn line(self) -> Line {
        #[allow(clippy::cast_precision_loss)]
        let p95_ms = self.present_p95_us as f64 / 1000.0;
        #[allow(clippy::cast_precision_loss)]
        let p99_ms = self.present_p99_us as f64 / 1000.0;
        pairs(&[
            ("Pacing: present p95:", format!("{p95_ms:.1}ms")),
            ("p99:", format!("{p99_ms:.1}ms")),
            ("hitches:", self.hitches.to_string()),
            ("late>1ms:", self.late_1ms.to_string()),
            ("late>4ms:", self.late_4ms.to_string()),
            ("double:", self.double_ticks.to_string()),
        ])
    }
}

/// The player's volume sliders, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioLevels {
    /// Master volume, in percent.
    pub master: u32,
    /// Background music volume, in percent.
    pub bgm: u32,
    /// Sound effect volume, in percent.
    pub se: u32,
}

/// Live output-stream timing and health figures for the developer HUD.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioTelemetry {
    /// Estimated output latency in milliseconds (the hardware presentation latency when the OS
    /// audio stream reports it, otherwise `buffer_ms`).
    pub latency_ms: f32,
    /// Software/device buffer latency (`buffer_frames * 1000 / sample_rate`), in milliseconds.
    pub buffer_ms: f32,
    /// Output stream sample rate in Hz (`48000`, `44100` ...).
    pub sample_rate: u32,
    /// Hardware burst size in frames.
    pub burst_frames: u32,
    /// Active stream buffer size in frames.
    pub buffer_frames: u32,
    /// Whether the stream was granted a low-latency path.
    pub low_latency: bool,
    /// Underruns (`XRun`s) counted on the active stream.
    pub xruns: u32,
    /// Times the output stream has been reopened after a route change.
    pub reopens: u32,
}

impl AudioTelemetry {
    /// The latency up to which the delay of the sound reads as good, in milliseconds.
    pub const GOOD_LATENCY_MS: f32 = 45.0;
    /// The latency up to which it reads as a warning; above it, as bad.
    pub const WARN_LATENCY_MS: f32 = 100.0;

    /// The color the delay is shown in.
    pub(super) fn latency_color(self) -> Color {
        if self.latency_ms <= Self::GOOD_LATENCY_MS {
            GOOD
        } else if self.latency_ms <= Self::WARN_LATENCY_MS {
            CAUTION
        } else {
            WARN
        }
    }

    /// `Audio Latency: 12.3 ms (buf 4.0 ms, 48000 Hz, xruns 0, reopens 1)`.
    pub(super) fn performance_line(self) -> Line {
        vec![
            Span::new(LABEL, "Audio Latency: "),
            Span::new(
                self.latency_color(),
                format!(
                    "{:.1} ms (buf {:.1} ms, {} Hz, xruns {}, reopens {})",
                    self.latency_ms, self.buffer_ms, self.sample_rate, self.xruns, self.reopens
                ),
            ),
        ]
    }

    /// The `Stream & Latency` section of the audio tab.
    pub(super) fn stream_lines(self) -> Vec<Line> {
        let mode = if self.low_latency {
            Span::new(GOOD, "LowLatency")
        } else {
            Span::new(CAUTION, "Standard / Shared")
        };
        vec![
            plain(TITLE, "Stream & Latency"),
            vec![
                Span::new(LABEL, "  Audio Delay: "),
                Span::new(
                    self.latency_color(),
                    format!(
                        "{:.1} ms (buffer {:.1} ms)",
                        self.latency_ms, self.buffer_ms
                    ),
                ),
            ],
            vec![Span::new(LABEL, "  Performance Mode: "), mode],
            pairs(&[(
                "  Stream Format:",
                format!(
                    "{} Hz \u{2022} burst {}f \u{2022} buf {}f",
                    self.sample_rate, self.burst_frames, self.buffer_frames
                ),
            )]),
            pairs(&[(
                "  Stream Health:",
                format!("xruns: {} \u{2022} reopens: {}", self.xruns, self.reopens),
            )]),
            Line::new(),
        ]
    }
}

/// The audio the host is playing.
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStatus<'a> {
    /// The output stream's timing and health, for a host whose stream reports them.
    pub telemetry: Option<AudioTelemetry>,
    /// The track of the background music channel, if one plays.
    pub bgm: Option<&'a BgmTrack>,
    /// The track of BGS channel 0.
    pub bgs: Option<&'a BgmTrack>,
    /// Sound effect voices allocated.
    pub se_voices: usize,
    /// The volume sliders, for a host that has them; `None` shows as `-`.
    pub levels: Option<AudioLevels>,
    /// The MIDI `SoundFont` in use, for a host that knows it; `None` shows as `-`.
    pub soundfont: Option<&'a str>,
}

/// What a streamed game's background download is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    /// Files are still being fetched.
    Downloading,
    /// Waiting: the connection is metered or slow, or the page is offline.
    Paused,
    /// The rest of the files could not be fetched; they are left to be
    /// asked for when the game needs them.
    Stalled,
    /// Every file is here: the game plays without the network.
    Complete,
}

impl StreamState {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading...",
            Self::Paused => "Paused",
            Self::Stalled => "Stalled",
            Self::Complete => "Complete - Offline Ready",
        }
    }
}

/// How much of a streamed game's files are stored locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamProgress {
    /// Bytes of the game's files stored locally.
    pub cached_bytes: u64,
    /// Total bytes of the game's files.
    pub total_bytes: u64,
    /// What the background download is doing.
    pub state: StreamState,
}

impl StreamProgress {
    /// The share of the bytes stored, in whole percent: 100 for a game with
    /// nothing to download, never past it.
    pub fn percent(&self) -> u64 {
        if self.total_bytes == 0 {
            return 100;
        }
        let share = u128::from(self.cached_bytes) * 100 / u128::from(self.total_bytes);
        u64::try_from(share).unwrap_or(100).min(100)
    }

    /// The line of the engine tab: `Stream: 42/180 MB (23%) [Downloading...]`.
    pub fn summary(&self) -> String {
        const MB: u64 = 1024 * 1024;
        format!(
            "{}/{} MB ({}%) [{}]",
            self.cached_bytes / MB,
            self.total_bytes / MB,
            self.percent(),
            self.state.label()
        )
    }
}

/// A read-only view of the state the HUD shows, built by the host each frame.
#[derive(Clone, Copy)]
pub struct HudView<'a> {
    /// The event runner whose variables, pictures and maps are shown.
    pub runner: &'a EventRunner,
    /// The player whose position and state are shown.
    pub player: &'a Player,
    /// Timing of the last tick and frame.
    pub perf: PerfStats,
    /// The audio the host is playing.
    pub audio: AudioStatus<'a>,
    /// The loaded picture images by file name, for the sizes of file pictures;
    /// a host without them leaves it `None` and the size shows as `-`.
    pub textures: Option<&'a HashMap<String, Texture>>,
    /// The background download of a streamed game; `None` for any other.
    pub stream: Option<StreamProgress>,
    /// The engine's hard faults (skipped commands, hangs) so far.
    pub fault_count: usize,
    /// The newest hard faults, one line each, oldest first.
    pub recent_faults: &'a [String],
    /// The engine's non-fatal warnings (missing sprites or images) so far.
    pub warning_count: usize,
    /// The newest warnings, one line each, oldest first.
    pub recent_warnings: &'a [String],
    /// The game's `Game.dat` facts (version, era marker) the report names; `None` when the host
    /// has none.
    pub system: Option<&'a wolf_core::SystemInfo>,
    /// The newest recorded commands and variable writes, oldest first; empty while no recorder
    /// is attached.
    pub recent_trace: &'a [String],
}
