//! The developer diagnostic HUD: a translucent overlay of engine, picture and
//! variable state drawn with the built-in 8 x 8 font over the finished frame.
//!
//! The frontends own a [`DiagnosticHud`], toggle its [`HudTab`] from their
//! own keys or gestures, and call [`DiagnosticHud::render`] last each frame
//! with a [`HudView`] of the state to show. With no tab open the render call
//! returns at once: nothing is formatted, allocated or drawn.

use std::collections::HashMap;

use wolf_core::audio::BgmTrack;
use wolf_core::picture::{Anchor, Picture, PictureSource};
use wolf_core::variables::EventScope;
use wolf_core::{EventRunner, Player};

use crate::color::Color;
use crate::font::{GLYPH_SIZE, draw_char_scaled};
use crate::framebuffer::FrameBuffer;
use crate::texture::Texture;

/// The overlay's fill, `0xD0101824` (ARGB).
pub const BACKGROUND: Color = Color::rgba(0x10, 0x18, 0x24, 0xD0);
/// The overlay's border, `0xFF3B82F6` (ARGB).
pub const BORDER: Color = Color::rgb(0x3B, 0x82, 0xF6);
const TITLE: Color = Color::rgb(0xFA, 0xCC, 0x15);
const LABEL: Color = Color::rgb(0x94, 0xA3, 0xB8);
const VALUE: Color = Color::WHITE;
const WARN: Color = Color::rgb(0xF8, 0x71, 0x71);

/// Width of the border in pixels.
const BORDER_WIDTH: u32 = 2;
/// Space between the border and the text in pixels.
const PADDING: u32 = 4;
/// Pixels per text row.
const ROW_HEIGHT: u32 = GLYPH_SIZE + 1;

/// `V[n]` and `Sys[n]` shown per page, in [`VARIABLE_COLUMNS`] columns.
const NUMBERS_PER_PAGE: u32 = 20;
/// `S[n]` shown per page.
const STRINGS_PER_PAGE: u32 = 6;
const VARIABLE_COLUMNS: usize = 4;
/// Pages of the variable tab: `V[0..10000)` at [`NUMBERS_PER_PAGE`] each.
pub const VARIABLE_PAGES: u32 = 500;
/// Characters of a string variable or a picture's text shown.
const SNIPPET_CHARS: usize = 40;

/// What the HUD shows; one tab at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudTab {
    #[default]
    None,
    /// `F1`: performance and engine overview.
    EngineOverview,
    /// `F3`: the picture layer hierarchy.
    PictureStack,
    /// `F4` or `F9`: audio and variables.
    VariableAudio,
}

impl HudTab {
    /// The tab after this one: `None -> EngineOverview -> PictureStack ->
    /// VariableAudio -> None` (the touch gesture).
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::EngineOverview,
            Self::EngineOverview => Self::PictureStack,
            Self::PictureStack => Self::VariableAudio,
            Self::VariableAudio => Self::None,
        }
    }
}

/// A HUD key, as the frontends name them after their own key mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudKey {
    /// `F1`.
    Engine,
    /// `F3`.
    Pictures,
    /// `F4` or `F9`.
    Variables,
    /// `Escape`.
    Close,
    /// `Right`, on the variable tab.
    PageNext,
    /// `Left`, on the variable tab.
    PagePrevious,
}

/// The HUD's state: the open tab and the variable page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiagnosticHud {
    tab: HudTab,
    page: u32,
}

impl DiagnosticHud {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tab(&self) -> HudTab {
        self.tab
    }

    pub fn is_open(&self) -> bool {
        self.tab != HudTab::None
    }

    /// The variable tab's page, from 0.
    pub fn page(&self) -> u32 {
        self.page
    }

    /// Applies `key`; true when the HUD took it, so the game must not see
    /// it: the tab keys always, `Escape` and the paging keys only while
    /// they have something to close or turn.
    pub fn handle(&mut self, key: HudKey) -> bool {
        match key {
            HudKey::Engine => self.toggle(HudTab::EngineOverview),
            HudKey::Pictures => self.toggle(HudTab::PictureStack),
            HudKey::Variables => self.toggle(HudTab::VariableAudio),
            HudKey::Close if self.is_open() => self.close(),
            HudKey::PageNext if self.tab == HudTab::VariableAudio => self.page_next(),
            HudKey::PagePrevious if self.tab == HudTab::VariableAudio => self.page_previous(),
            HudKey::Close | HudKey::PageNext | HudKey::PagePrevious => return false,
        }
        true
    }

    /// Opens `tab`, or closes the HUD when it is the one open.
    pub fn toggle(&mut self, tab: HudTab) {
        self.tab = if self.tab == tab { HudTab::None } else { tab };
    }

    /// Steps to the next tab ([`HudTab::next`]).
    pub fn cycle(&mut self) {
        self.tab = self.tab.next();
    }

    pub fn close(&mut self) {
        self.tab = HudTab::None;
    }

    /// The next page of variables, wrapping after the last; a no-op away
    /// from the variable tab.
    pub fn page_next(&mut self) {
        if self.tab == HudTab::VariableAudio {
            self.page = (self.page + 1) % VARIABLE_PAGES;
        }
    }

    /// The previous page of variables, wrapping before the first; a no-op
    /// away from the variable tab.
    pub fn page_previous(&mut self) {
        if self.tab == HudTab::VariableAudio {
            self.page = (self.page + VARIABLE_PAGES - 1) % VARIABLE_PAGES;
        }
    }

    /// Draws the open tab over `frame`, its text `scale` times larger than
    /// 8 x 8 pixels a glyph; returns at once when none is open.
    pub fn render(&self, frame: &mut FrameBuffer, view: &HudView<'_>, scale: u32) {
        if !self.is_open() {
            return;
        }
        let area = Area::of(frame, scale);
        area.fill(frame);
        let mut lines = vec![self.header()];
        lines.push(Vec::new());
        lines.extend(match self.tab {
            HudTab::None => Vec::new(),
            HudTab::EngineOverview => engine_lines(view),
            HudTab::PictureStack => picture_lines(view),
            HudTab::VariableAudio => variable_lines(view, self.page),
        });
        let capacity = area.rows();
        for (row, line) in lines.iter().take(capacity).enumerate() {
            area.draw_line(frame, row, line);
        }
    }

    /// The tab bar, the open tab in the title color.
    fn header(&self) -> Line {
        let tabs = [
            (HudTab::EngineOverview, "[F1: Engine]"),
            (HudTab::PictureStack, "[F3: Pictures]"),
            (HudTab::VariableAudio, "[F4/F9: Variables]"),
        ];
        let mut line = Line::new();
        for (tab, text) in tabs {
            let style = if tab == self.tab { TITLE } else { LABEL };
            line.push(Span::new(style, text));
            line.push(Span::new(LABEL, "  "));
        }
        line.push(Span::new(LABEL, "[Esc: Close]"));
        line
    }
}

/// How long the last frame took to simulate and draw, measured by the host.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PerfStats {
    /// Simulation ticks per second.
    pub fps: f32,
    /// The last tick's duration in microseconds.
    pub tick_us: u64,
    /// The last frame's draw duration in microseconds.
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
    fn line(self) -> Line {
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
    /// Ticks that ran more than 1 ms after their scheduled time, since the start.
    pub late_1ms: u64,
    /// Ticks that ran more than 4 ms after their scheduled time, since the start.
    pub late_4ms: u64,
    /// Wake-ups that ran two ticks or more, since the start.
    pub double_ticks: u64,
}

impl PacingHud {
    /// `Pacing: present p95: 16.9ms late>1ms: 120 late>4ms: 9 double: 3`.
    fn line(self) -> Line {
        #[allow(clippy::cast_precision_loss)]
        let p95_ms = self.present_p95_us as f64 / 1000.0;
        pairs(&[
            ("Pacing: present p95:", format!("{p95_ms:.1}ms")),
            ("late>1ms:", self.late_1ms.to_string()),
            ("late>4ms:", self.late_4ms.to_string()),
            ("double:", self.double_ticks.to_string()),
        ])
    }
}

/// The audio the host is playing.
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStatus<'a> {
    pub bgm: Option<&'a BgmTrack>,
    /// The track of BGS channel 0.
    pub bgs: Option<&'a BgmTrack>,
    /// Sound effect voices allocated.
    pub se_voices: usize,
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
    fn label(self) -> &'static str {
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
    pub cached_bytes: u64,
    pub total_bytes: u64,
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
    pub runner: &'a EventRunner,
    pub player: &'a Player,
    pub perf: PerfStats,
    pub audio: AudioStatus<'a>,
    /// The loaded picture images by file name, for the sizes of file pictures;
    /// a host without them leaves it `None` and the size shows as `-`.
    pub textures: Option<&'a HashMap<String, Texture>>,
    /// The background download of a streamed game; `None` for any other.
    pub stream: Option<StreamProgress>,
    /// The engine's faults (missing assets, skipped commands, hangs) so far.
    pub fault_count: usize,
    /// The newest faults, one line each, oldest first.
    pub recent_faults: &'a [String],
}

/// One run of text in one color.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Span {
    color: Color,
    text: String,
}

impl Span {
    fn new(color: Color, text: impl Into<String>) -> Self {
        Self {
            color,
            text: text.into(),
        }
    }
}

type Line = Vec<Span>;

/// A line of a label and its value, the value in white.
fn pair(label: &str, value: impl Into<String>) -> [Span; 2] {
    [
        Span::new(LABEL, format!("{label} ")),
        Span::new(VALUE, value),
    ]
}

/// A line made of `(label, value)` pairs, `gap` spaces apart.
fn pairs(items: &[(&str, String)]) -> Line {
    let mut line = Line::new();
    for (label, value) in items {
        line.extend(pair(label, value.as_str()));
        line.push(Span::new(LABEL, " "));
    }
    line
}

fn plain(color: Color, text: impl Into<String>) -> Line {
    vec![Span::new(color, text)]
}

/// The text of a drawn line, for tests.
#[cfg(test)]
fn text_of(line: &Line) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

/// The box the overlay covers: the upper three quarters of the frame, its
/// border, padding and 8 x 8 glyphs each `scale` times larger.
#[derive(Debug, Clone, Copy)]
struct Area {
    width: u32,
    height: u32,
    scale: u32,
}

impl Area {
    fn of(frame: &FrameBuffer, scale: u32) -> Self {
        Self {
            width: frame.width,
            height: frame.height / 4 * 3,
            scale: scale.max(1),
        }
    }

    fn border(&self) -> u32 {
        BORDER_WIDTH * self.scale
    }

    /// Space between the frame of the box and the text.
    fn margin(&self) -> u32 {
        (BORDER_WIDTH + PADDING) * self.scale
    }

    fn glyph(&self) -> u32 {
        GLYPH_SIZE * self.scale
    }

    /// Text rows that fit inside the border and padding.
    fn rows(&self) -> usize {
        let room = self.height.saturating_sub(2 * self.margin());
        (room / (ROW_HEIGHT * self.scale)) as usize
    }

    fn columns(&self) -> usize {
        let room = self.width.saturating_sub(2 * self.margin());
        (room / self.glyph()) as usize
    }

    fn fill(&self, frame: &mut FrameBuffer) {
        let (width, height, border) = (self.width, self.height, self.border());
        for y in 0..height {
            for x in 0..width {
                let edge = x < border
                    || y < border
                    || x >= width.saturating_sub(border)
                    || y >= height.saturating_sub(border);
                let color = if edge { BORDER } else { BACKGROUND };
                let (x, y) = (
                    i32::try_from(x).unwrap_or(i32::MAX),
                    i32::try_from(y).unwrap_or(i32::MAX),
                );
                frame.blend_pixel(x, y, color);
            }
        }
    }

    /// Draws `line` on text row `row`, cut at the right edge.
    fn draw_line(&self, frame: &mut FrameBuffer, row: usize, line: &Line) {
        let margin = self.margin();
        let y = margin
            + u32::try_from(row)
                .unwrap_or(u32::MAX)
                .saturating_mul(ROW_HEIGHT * self.scale);
        let mut column = 0;
        for span in line {
            for c in span.text.chars() {
                if column >= self.columns() {
                    return;
                }
                let x = margin + u32::try_from(column).unwrap_or(0) * self.glyph();
                draw_char_scaled(
                    frame,
                    i32::try_from(x).unwrap_or(i32::MAX),
                    i32::try_from(y).unwrap_or(i32::MAX),
                    c,
                    self.scale,
                    span.color,
                );
                column += 1;
            }
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

/// Tab 1: performance, map, hero and interpreters.
fn engine_lines(view: &HudView<'_>) -> Vec<Line> {
    let runner = view.runner;
    let player = view.player;
    let perf = view.perf;
    let info = &runner.world.map_info;
    let tile = runner.tile_size.max(1);
    let half = player.position();
    let pixel = (
        half.x
            .saturating_mul(tile / 2)
            .saturating_add(player.pixel.0),
        half.y
            .saturating_mul(tile / 2)
            .saturating_add(player.pixel.1),
    );
    let main = if runner.interpreter.is_running() {
        let scope = runner.interpreter.scope().map(|s| s.event_id);
        let common = runner
            .interpreter
            .call_stack()
            .last()
            .and_then(|(common, _)| *common);
        match (common, scope) {
            (Some(common), _) => format!("Busy (common event {common})"),
            (None, Some(event)) => format!("Busy (map event {event})"),
            (None, None) => "Busy".to_owned(),
        }
    } else {
        "Idle".to_owned()
    };
    let ids = |ids: Vec<u32>| {
        if ids.is_empty() {
            "0 active".to_owned()
        } else {
            let list: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!("{} active ({})", ids.len(), list.join(", "))
        }
    };
    let mut lines = vec![
        pairs(&[
            ("FPS:", format!("{:.1}", perf.fps)),
            ("tick:", format!("{}us", perf.tick_us)),
            ("draw:", format!("{}us", perf.draw_us)),
            ("Ticks:", perf.ticks.to_string()),
        ]),
        pairs(&[
            ("Map:", format!("ID {}", runner.map_id)),
            ("Size:", format!("{}x{}", info.size.0, info.size.1)),
            ("TileSize:", format!("{tile}px")),
            ("Events:", runner.actors.len().to_string()),
        ]),
        pairs(&[
            (
                "Hero: Tile",
                format!("({}, {})", player.tile_x, player.tile_y),
            ),
            ("Half", format!("({}, {})", half.x, half.y)),
            ("Pixel", format!("({}, {})", pixel.0, pixel.1)),
        ]),
        {
            let mut line = pairs(&[
                ("Facing:", format!("{:?}", player.facing)),
                (
                    "Moving:",
                    if player.is_moving { "yes" } else { "no" }.to_owned(),
                ),
                ("Speed:", format!("{} ticks/step", player.step_duration)),
            ]);
            let on = runner.world.no_clip;
            line.push(Span::new(LABEL, "No-Clip: "));
            line.push(Span::new(if on { WARN } else { VALUE }, on_off(on)));
            line
        },
        Line::new(),
        plain(TITLE, "Interpreters"),
        pairs(&[("  Main:", main)]),
        pairs(&[(
            "  Parallel Common Events:",
            ids(runner.parallel.running_ids()),
        )]),
        pairs(&[(
            "  Parallel Map Events:",
            ids(runner.parallel_events.running_ids()),
        )]),
        pairs(&[(
            "  Commands executed:",
            format!(
                "{} (limit {} per tick)",
                runner.interpreter.executed(),
                runner.frame_command_limit
            ),
        )]),
        Line::new(),
        fault_header(view.fault_count),
    ];
    lines.extend(
        view.recent_faults
            .iter()
            .map(|fault| vec![Span::new(WARN, format!("  {fault}"))]),
    );
    // After the hero's lines; a game that is not streamed has no such line.
    if let Some(stream) = stream_line(view.stream) {
        lines.insert(4, stream);
    }
    // Under the frame rate; a host that does not measure the pacing has no such line.
    let mut under_fps = 1;
    if let Some(pacing) = view.perf.pacing {
        lines.insert(under_fps, pacing.line());
        under_fps += 1;
    }
    // Under the pacing; a host that does not measure its memory has no such line.
    if let Some(memory) = view.perf.memory {
        lines.insert(under_fps, memory.line());
    }
    lines
}

/// The `Faults: <count>` line, red once there is one.
fn fault_header(count: usize) -> Line {
    vec![
        Span::new(LABEL, "Faults: "),
        Span::new(if count == 0 { VALUE } else { WARN }, count.to_string()),
    ]
}

/// The streamed game's download progress, when the game is streamed.
fn stream_line(stream: Option<StreamProgress>) -> Option<Line> {
    let stream = stream?;
    let color = if stream.state == StreamState::Stalled {
        WARN
    } else {
        VALUE
    };
    Some(vec![
        Span::new(LABEL, "Stream: "),
        Span::new(color, stream.summary()),
    ])
}

fn picture_type(source: &PictureSource) -> &'static str {
    match source {
        PictureSource::File(_) => "File",
        PictureSource::Text(_) => "Text",
        PictureSource::Window { .. } => "Window",
    }
}

fn anchor_name(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::TopLeft => "TopLeft",
        Anchor::Center => "Center",
        Anchor::BottomLeft => "BotLeft",
        Anchor::TopRight => "TopRight",
        Anchor::BottomRight => "BotRight",
        Anchor::TopCenter => "TopCtr",
        Anchor::BottomCenter => "BotCtr",
    }
}

fn snippet(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= SNIPPET_CHARS {
        return flat;
    }
    let cut: String = flat.chars().take(SNIPPET_CHARS - 1).collect();
    format!("{cut}~")
}

/// One row of the picture table.
fn picture_row(id: i32, picture: &Picture, textures: Option<&HashMap<String, Texture>>) -> String {
    let look = picture.look;
    let size = match &picture.source {
        PictureSource::File(file) => textures
            .and_then(|textures| textures.get(file))
            .map_or_else(|| "-".to_owned(), |t| format!("{}x{}", t.width, t.height)),
        PictureSource::Window { width, height, .. } => format!("{width}x{height}"),
        _ => "-".to_owned(),
    };
    let source = match &picture.source {
        PictureSource::File(file) => file.clone(),
        PictureSource::Text(text) => format!("\"{}\"", snippet(&text.plain())),
        PictureSource::Window { file, .. } => format!("<WINDOW: {file}>"),
    };
    format!(
        "{:<5}{:<5}{:<7}{:<13}{:<9}{:<9}{:<6}{:<9}{}",
        id,
        picture.z_order,
        picture_type(&picture.source),
        format!("({}, {})", look.x, look.y),
        size,
        format!("{}x{}%", look.zoom_width, look.zoom_height),
        look.opacity,
        anchor_name(picture.anchor),
        source
    )
}

/// Tab 2: the shown pictures by ascending `(z_order, id)`, the order they draw in.
fn picture_lines(view: &HudView<'_>) -> Vec<Line> {
    let pictures = &view.runner.world.pictures;
    let mut shown: Vec<(i32, &Picture)> = pictures.iter().collect();
    shown.sort_by_key(|(id, picture)| (picture.z_order, *id));
    let mut lines = vec![pairs(&[("Active Pictures:", shown.len().to_string())])];
    // The pictures are what the texture figures of the memory line count.
    lines.extend(view.perf.memory.map(MemoryStats::line));
    lines.push(plain(
        TITLE,
        format!(
            "{:<5}{:<5}{:<7}{:<13}{:<9}{:<9}{:<6}{:<9}{}",
            "ID", "Z", "Type", "Position", "Size", "Scale", "Alpha", "Anchor", "Source/Text"
        ),
    ));
    lines.extend(
        shown
            .into_iter()
            .map(|(id, picture)| plain(VALUE, picture_row(id, picture, view.textures))),
    );
    lines
}

fn track_line(label: &str, track: Option<&BgmTrack>) -> Line {
    match track {
        Some(track) => pairs(&[
            (label, format!("\"{}\"", track.file)),
            ("Vol:", format!("{:.0}%", track.volume * 100.0)),
            ("Pitch:", format!("{:.0}%", track.pitch * 100.0)),
        ]),
        None => pairs(&[(label, "None".to_owned())]),
    }
}

/// `entries` laid out `columns` across, a row at a time.
fn grid(entries: &[String], columns: usize) -> Vec<Line> {
    entries
        .chunks(columns)
        .map(|row| {
            let cells: Vec<String> = row.iter().map(|cell| format!("{cell:<18}")).collect();
            plain(VALUE, format!("  {}", cells.concat()))
        })
        .collect()
}

/// The common event whose `C[n]` the tab lists: the one the main event is
/// running, else the first parallel one in a run.
fn inspected_common_event(runner: &EventRunner) -> Option<u32> {
    runner
        .interpreter
        .call_stack()
        .iter()
        .rev()
        .find_map(|(common, _)| *common)
        .or_else(|| runner.parallel.running_ids().first().copied())
}

/// Tab 3: audio and one page of the variable tables.
fn variable_lines(view: &HudView<'_>, page: u32) -> Vec<Line> {
    let runner = view.runner;
    let audio = view.audio;
    let variables = &runner.world.variables;
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 0,
    };
    let numbers = page * NUMBERS_PER_PAGE;
    let strings = page * STRINGS_PER_PAGE;
    let read = |base: i32, first: u32| {
        (first..first + NUMBERS_PER_PAGE)
            .map(|n| {
                let raw = base.saturating_add(i32::try_from(n).unwrap_or(i32::MAX));
                (n, variables.get_int(scope, raw))
            })
            .collect::<Vec<_>>()
    };
    let numeric = |name: &str, base: i32| -> Vec<String> {
        read(base, numbers)
            .into_iter()
            .map(|(n, value)| format!("{name}[{n}]={value}"))
            .collect()
    };
    let mut lines = vec![
        plain(TITLE, "Audio Mixer"),
        track_line("  BGM:", audio.bgm),
        track_line("  BGS:", audio.bgs),
        pairs(&[("  SE Voices:", audio.se_voices.to_string())]),
        Line::new(),
        plain(
            TITLE,
            format!(
                "Variables (page {}/{VARIABLE_PAGES}, Left/Right to page)",
                page + 1
            ),
        ),
        plain(LABEL, "V"),
    ];
    lines.extend(grid(&numeric("V", 2_000_000), VARIABLE_COLUMNS));
    lines.push(plain(LABEL, "Sys"));
    lines.extend(grid(&numeric("Sys", 9_000_000), VARIABLE_COLUMNS));
    lines.push(plain(LABEL, "S"));
    lines.extend((strings..strings + STRINGS_PER_PAGE).map(|n| {
        plain(
            VALUE,
            format!("  S[{n}]=\"{}\"", snippet(variables.string(n))),
        )
    }));
    match inspected_common_event(runner) {
        Some(id) => {
            lines.push(plain(LABEL, format!("C (common event {id})")));
            let entries: Vec<String> = (0..10usize)
                .map(|n| format!("C[{n}]={}", runner.world.common_selves.int(id, n)))
                .collect();
            lines.extend(grid(&entries, VARIABLE_COLUMNS));
        }
        None => lines.push(plain(LABEL, "C (no common event running)")),
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
    use wolf_core::picture_effect::PictureEffect;

    fn view<'a>(runner: &'a EventRunner, player: &'a Player) -> HudView<'a> {
        HudView {
            runner,
            player,
            perf: PerfStats {
                fps: 60.0,
                tick_us: 120,
                draw_us: 340,
                ticks: 14_820,
                probe_us: None,
                pacing: None,
                memory: None,
            },
            audio: AudioStatus::default(),
            textures: None,
            stream: None,
            fault_count: 0,
            recent_faults: &[],
        }
    }

    fn show(runner: &mut EventRunner, id: i32, source: PictureSource) {
        runner.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source,
                change: PictureChange::default(),
            },
        });
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text_of).collect()
    }

    #[test]
    fn tabs_toggle_cycle_and_close() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.is_open());
        hud.toggle(HudTab::PictureStack);
        assert_eq!(hud.tab(), HudTab::PictureStack);
        hud.toggle(HudTab::VariableAudio);
        assert_eq!(hud.tab(), HudTab::VariableAudio);
        hud.toggle(HudTab::VariableAudio);
        assert_eq!(hud.tab(), HudTab::None, "the open tab toggles off");
        let seen: Vec<HudTab> = (0..4)
            .map(|_| {
                hud.cycle();
                hud.tab()
            })
            .collect();
        assert_eq!(
            seen,
            [
                HudTab::EngineOverview,
                HudTab::PictureStack,
                HudTab::VariableAudio,
                HudTab::None
            ]
        );
        hud.toggle(HudTab::EngineOverview);
        hud.close();
        assert!(!hud.is_open());
    }

    #[test]
    fn keys_are_taken_only_when_the_hud_has_a_use_for_them() {
        let mut hud = DiagnosticHud::new();
        assert!(!hud.handle(HudKey::Close), "nothing to close");
        assert!(!hud.handle(HudKey::PageNext), "not on the variable tab");
        assert!(hud.handle(HudKey::Engine));
        assert_eq!(hud.tab(), HudTab::EngineOverview);
        assert!(!hud.handle(HudKey::PagePrevious));
        assert!(hud.handle(HudKey::Variables));
        assert!(hud.handle(HudKey::PageNext));
        assert_eq!(hud.page(), 1);
        assert!(hud.handle(HudKey::Close));
        assert!(!hud.is_open());
    }

    #[test]
    fn paging_wraps_and_only_moves_on_the_variable_tab() {
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::EngineOverview);
        hud.page_next();
        assert_eq!(hud.page(), 0);
        hud.toggle(HudTab::VariableAudio);
        hud.page_previous();
        assert_eq!(hud.page(), VARIABLE_PAGES - 1);
        hud.page_next();
        assert_eq!(hud.page(), 0);
    }

    #[test]
    fn a_closed_hud_draws_nothing() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut frame = FrameBuffer::new(64, 48);
        let before = frame.clone();
        DiagnosticHud::new().render(&mut frame, &view(&runner, &player), 1);
        assert_eq!(frame, before);
    }

    #[test]
    fn an_open_hud_draws_its_border_and_fill_over_the_top_three_quarters() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut frame = FrameBuffer::new(200, 100);
        let mut hud = DiagnosticHud::new();
        hud.toggle(HudTab::EngineOverview);
        hud.render(&mut frame, &view(&runner, &player), 1);
        assert_eq!(frame.get_pixel(0, 0), Some(BORDER));
        assert_eq!(frame.get_pixel(199, 74), Some(BORDER));
        assert_eq!(
            frame.get_pixel(199, 75),
            Some(Color::BLACK),
            "below the box"
        );
        let inside = frame.get_pixel(190, 70).expect("inside");
        assert_eq!(inside, BACKGROUND.blend_over(Color::BLACK));
    }

    #[test]
    fn the_engine_tab_reports_the_hero_and_no_clip() {
        let mut runner = EventRunner::new();
        runner.tile_size = 32;
        let mut player = Player::new(15, 21);
        player.facing = wolf_core::Direction::Down;
        let lines = texts(&engine_lines(&view(&runner, &player)));
        assert!(lines[0].contains("FPS: 60.0"), "{lines:?}");
        assert!(lines[0].contains("tick: 120us"), "{lines:?}");
        assert!(lines[0].contains("Ticks: 14820"), "{lines:?}");
        assert!(lines[1].contains("TileSize: 32px"), "{lines:?}");
        assert!(lines[2].contains("Tile (15, 21)"), "{lines:?}");
        assert!(lines[2].contains("Pixel (480, 672)"), "{lines:?}");
        assert!(lines[3].contains("Facing: Down"), "{lines:?}");
        assert!(lines[3].trim_end().ends_with("No-Clip: OFF"), "{lines:?}");
        runner.world.no_clip = true;
        let lines = texts(&engine_lines(&view(&runner, &player)));
        assert!(lines[3].trim_end().ends_with("No-Clip: ON"), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("Main: Idle")), "{lines:?}");
    }

    #[test]
    fn the_engine_tab_shows_the_pacing_line_when_the_host_measures_it() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let without = texts(&engine_lines(&shown));
        assert!(!without.iter().any(|l| l.contains("Pacing")), "{without:?}");
        shown.perf.pacing = Some(PacingHud {
            present_p95_us: 16_900,
            late_1ms: 120,
            late_4ms: 9,
            double_ticks: 3,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(
            lines[1].trim_end(),
            "Pacing: present p95: 16.9ms late>1ms: 120 late>4ms: 9 double: 3"
        );
        assert_eq!(lines.len(), without.len() + 1);
        assert_eq!(lines[0], without[0], "the FPS line stays first");
    }

    #[test]
    fn the_engine_and_picture_tabs_show_the_memory_line_when_the_host_measures_it() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let is_memory = |lines: &[String]| lines.iter().any(|l| l.starts_with("Mem:"));
        assert!(!is_memory(&texts(&engine_lines(&shown))));
        assert!(!is_memory(&texts(&picture_lines(&shown))));

        shown.perf.memory = Some(MemoryStats {
            vm_rss_mib: Some(123.4),
            vm_hwm_mib: Some(150.0),
            texture_used_mib: 12.34,
            texture_budget_mib: Some(64.0),
            texture_evictions: 5,
            glyph_cache_count: 420,
        });
        let expected = "Mem: RSS 123M HWM 150M | Textures: 12.3M/64.0M (5 evicted) | Glyphs: 420";
        for lines in [texts(&engine_lines(&shown)), texts(&picture_lines(&shown))] {
            let memory: Vec<&String> = lines.iter().filter(|l| l.starts_with("Mem:")).collect();
            assert_eq!(memory.len(), 1, "{lines:?}");
            assert_eq!(memory[0].trim_end(), expected);
        }
    }

    #[test]
    fn the_memory_line_dashes_what_the_host_cannot_read() {
        // No process figures off Linux and Android, and no texture budget on a desktop.
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        shown.perf.memory = Some(MemoryStats::default());
        let lines = texts(&engine_lines(&shown));
        assert!(
            lines
                .iter()
                .any(|l| l.trim_end()
                    == "Mem: RSS - HWM - | Textures: 0.0M/- (0 evicted) | Glyphs: 0"),
            "{lines:?}"
        );
    }

    #[test]
    fn the_memory_line_sits_under_the_pacing_line() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        shown.perf.pacing = Some(PacingHud::default());
        shown.perf.memory = Some(MemoryStats::default());
        let lines = texts(&engine_lines(&shown));
        assert!(lines[0].starts_with("FPS:"), "{lines:?}");
        assert!(lines[1].starts_with("Pacing:"), "{lines:?}");
        assert!(lines[2].starts_with("Mem:"), "{lines:?}");
    }

    #[test]
    fn the_engine_tab_counts_the_faults_and_lists_the_recent_ones() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let lines = texts(&engine_lines(&shown));
        assert_eq!(lines.last().map(String::as_str), Some("Faults: 0"));
        let recent = [
            "T5 Map 3 (1, 2) MissingPicture: picture \"a.png\" not found".to_owned(),
            "T9 Map 4 (6, 7) Hang: event never ended".to_owned(),
        ];
        shown.fault_count = 12;
        shown.recent_faults = &recent;
        let lines = texts(&engine_lines(&shown));
        let at = lines
            .iter()
            .position(|l| l == "Faults: 12")
            .expect("the count");
        assert_eq!(lines[at + 1], format!("  {}", recent[0]));
        assert_eq!(lines[at + 2], format!("  {}", recent[1]));
        assert_eq!(lines.len(), at + 3);
    }

    #[test]
    fn a_streamed_game_shows_how_much_of_it_is_stored() {
        const MB: u64 = 1024 * 1024;
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut shown = view(&runner, &player);
        let without = texts(&engine_lines(&shown));
        assert!(!without.iter().any(|l| l.contains("Stream")), "{without:?}");
        shown.stream = Some(StreamProgress {
            cached_bytes: 42 * MB,
            total_bytes: 180 * MB,
            state: StreamState::Downloading,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(lines[4], "Stream: 42/180 MB (23%) [Downloading...]");
        assert_eq!(lines.len(), without.len() + 1);
        shown.stream = Some(StreamProgress {
            cached_bytes: 180 * MB,
            total_bytes: 180 * MB,
            state: StreamState::Complete,
        });
        let lines = texts(&engine_lines(&shown));
        assert_eq!(
            lines[4],
            "Stream: 180/180 MB (100%) [Complete - Offline Ready]"
        );
    }

    #[test]
    fn the_stream_percentage_is_whole_and_never_past_a_hundred() {
        let progress = |cached_bytes, total_bytes| StreamProgress {
            cached_bytes,
            total_bytes,
            state: StreamState::Paused,
        };
        assert_eq!(progress(0, 0).percent(), 100, "nothing to download");
        assert_eq!(progress(1, 3).percent(), 33);
        assert_eq!(progress(5, 3).percent(), 100);
        assert_eq!(progress(u64::MAX, u64::MAX).percent(), 100);
        assert_eq!(progress(0, 10).summary(), "0/0 MB (0%) [Paused]");
    }

    #[test]
    fn the_picture_tab_lists_pictures_by_z_then_id() {
        let mut runner = EventRunner::new();
        for (id, source) in [
            (3, PictureSource::File("Picture/Cloud.png".to_owned())),
            (1, PictureSource::File("Picture/Sky.png".to_owned())),
            (
                2,
                PictureSource::Window {
                    file: "SystemFile/WindowBase.png".to_owned(),
                    width: 240,
                    height: 80,
                },
            ),
        ] {
            show(&mut runner, id, source);
        }
        runner.world.pictures.apply(PictureCommand {
            ids: (3, 3),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::ZOrder(-1)),
        });
        let player = Player::new(0, 0);
        let lines = texts(&picture_lines(&view(&runner, &player)));
        assert!(lines[0].contains("Active Pictures: 3"), "{lines:?}");
        assert!(lines[1].starts_with("ID"), "{lines:?}");
        let ids: Vec<&str> = lines[2..]
            .iter()
            .map(|l| l.split_whitespace().next().unwrap_or(""))
            .collect();
        assert_eq!(ids, ["3", "1", "2"], "z -1 first, then by id");
        assert!(lines[2].contains("File"), "{lines:?}");
        assert!(lines[2].contains("(0, 0)"), "{lines:?}");
        assert!(lines[2].contains("100x100%"), "{lines:?}");
        assert!(lines[2].contains("255"), "{lines:?}");
        assert!(lines[2].contains("TopLeft"), "{lines:?}");
        assert!(lines[2].ends_with("Picture/Cloud.png"), "{lines:?}");
        assert!(lines[4].contains("Window"), "{lines:?}");
        assert!(lines[4].contains("240x80"), "{lines:?}");
    }

    #[test]
    fn a_file_picture_shows_the_size_of_its_loaded_texture() {
        let mut runner = EventRunner::new();
        show(
            &mut runner,
            1,
            PictureSource::File("Picture/Sky.png".to_owned()),
        );
        show(
            &mut runner,
            2,
            PictureSource::File("Picture/Gone.png".to_owned()),
        );
        let sky = Texture::from_rgba(64, 32, vec![Color::rgba(0, 0, 0, 0); 64 * 32]).unwrap();
        let textures = HashMap::from([("Picture/Sky.png".to_owned(), sky)]);
        let player = Player::new(0, 0);
        let mut hud = view(&runner, &player);
        hud.textures = Some(&textures);
        let lines = texts(&picture_lines(&hud));
        assert!(lines[2].contains("64x32"), "{lines:?}");
        assert!(
            !lines[3].contains("64x32"),
            "an unloaded picture has no size: {lines:?}"
        );
    }

    #[test]
    fn the_variable_tab_pages_through_the_tables() {
        let mut runner = EventRunner::new();
        runner.world.variables.globals.insert(3, -5);
        runner.world.variables.globals.insert(25, 42);
        runner
            .world
            .variables
            .strings
            .insert(0, "Wolfarl".to_owned());
        let player = Player::new(0, 0);
        let first = texts(&variable_lines(&view(&runner, &player), 0)).join("\n");
        assert!(first.contains("V[3]=-5"), "{first}");
        assert!(!first.contains("V[25]="), "{first}");
        assert!(first.contains("page 1/500"), "{first}");
        assert!(first.contains("S[0]=\"Wolfarl\""), "{first}");
        assert!(first.contains("C (no common event running)"), "{first}");
        let second = texts(&variable_lines(&view(&runner, &player), 1)).join("\n");
        assert!(second.contains("V[25]=42"), "{second}");
        assert!(!second.contains("V[3]="), "{second}");
    }

    #[test]
    fn the_audio_section_names_the_playing_tracks() {
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let bgm = BgmTrack::from_percents("BGM/Town01.mid".to_owned(), 100, 100);
        let mut hud_view = view(&runner, &player);
        hud_view.audio = AudioStatus {
            bgm: Some(&bgm),
            bgs: None,
            se_voices: 2,
        };
        let lines = texts(&variable_lines(&hud_view, 0));
        assert!(lines[1].contains("\"BGM/Town01.mid\""), "{lines:?}");
        assert!(lines[2].contains("None"), "{lines:?}");
        assert!(lines[3].contains('2'), "{lines:?}");
    }
}
