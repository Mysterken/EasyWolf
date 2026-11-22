//! The HUD's text: the engine, picture, variable, audio and actor sections built from a
//! `HudView`, as lines of styled spans.

use super::*;

/// One run of text in one color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) color: Color,
    pub(super) text: String,
}

impl Span {
    pub(super) fn new(color: Color, text: impl Into<String>) -> Self {
        Self {
            color,
            text: text.into(),
        }
    }
}

pub(super) type Line = Vec<Span>;

/// A line of a label and its value, the value in white.
pub(super) fn pair(label: &str, value: impl Into<String>) -> [Span; 2] {
    [
        Span::new(LABEL, format!("{label} ")),
        Span::new(VALUE, value),
    ]
}

/// A line made of `(label, value)` pairs, `gap` spaces apart.
pub(super) fn pairs(items: &[(&str, String)]) -> Line {
    let mut line = Line::new();
    for (label, value) in items {
        line.extend(pair(label, value.as_str()));
        line.push(Span::new(LABEL, " "));
    }
    line
}

pub(super) fn plain(color: Color, text: impl Into<String>) -> Line {
    vec![Span::new(color, text)]
}

/// The text of a drawn line, for tests.
#[cfg(test)]
pub(super) fn text_of(line: &Line) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

pub(super) fn on_off(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

/// The four groups of the engine tab, each with its lines: performance, the world and the camera
/// (the map, the hero, the stream), the interpreters, and the faults.
pub(super) struct EngineSections {
    pub(super) performance: Vec<Line>,
    pub(super) world: Vec<Line>,
    pub(super) interpreters: Vec<Line>,
    pub(super) diagnostics: Vec<Line>,
}

pub(super) fn engine_sections(view: &HudView<'_>) -> EngineSections {
    EngineSections {
        performance: performance_lines(view),
        world: world_lines(view),
        interpreters: interpreter_lines(view),
        diagnostics: diagnostic_lines(view),
    }
}

/// The frame rate, under it the pacing and the memory for a host that measures them, and
/// the audio's load.
fn performance_lines(view: &HudView<'_>) -> Vec<Line> {
    let perf = view.perf;
    let mut performance = vec![pairs(&[
        ("FPS:", format!("{:.1}", perf.fps)),
        ("tick:", format!("{}us", perf.tick_us)),
        ("draw:", format!("{}us", perf.draw_us)),
        ("Ticks:", perf.ticks.to_string()),
    ])];
    if let Some(phases) = perf.phases {
        performance.push(phases.line());
    }
    if let Some(gpu) = perf.gpu {
        performance.push(gpu_line(gpu));
    }
    if let Some(pacing) = perf.pacing {
        performance.push(pacing.line());
    }
    if let Some(memory) = perf.memory {
        performance.push(memory.line());
    }
    if let Some(telemetry) = view.audio.telemetry {
        performance.push(telemetry.performance_line());
    }
    performance
}

/// The map, the hero (tile, half tile, pixel, facing, motion, no-clip) and the stream.
fn world_lines(view: &HudView<'_>) -> Vec<Line> {
    let runner = view.runner;
    let player = view.player;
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
    let mut world = vec![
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
    ];
    // After the hero's lines; a game that is not streamed has no such line.
    if let Some(stream) = stream_line(view.stream) {
        world.push(stream);
    }
    world
}

/// The main interpreter, the parallel events running and the commands executed.
fn interpreter_lines(view: &HudView<'_>) -> Vec<Line> {
    let runner = view.runner;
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
    vec![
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
                "{} (limit {} per tick) [total: {}]",
                runner.world.variables.frame_commands,
                runner.frame_command_limit,
                runner.interpreter.executed()
            ),
        )]),
    ]
}

/// The fault counts, then the recent faults and warnings.
fn diagnostic_lines(view: &HudView<'_>) -> Vec<Line> {
    let mut diagnostics = vec![fault_header(view.fault_count, view.warning_count)];
    diagnostics.extend(
        view.recent_faults
            .iter()
            .map(|fault| vec![Span::new(WARN, format!("  {fault}"))]),
    );
    diagnostics.extend(
        view.recent_warnings
            .iter()
            .map(|warn| vec![Span::new(CAUTION, format!("  {warn}"))]),
    );
    diagnostics
}

/// Tab 1: performance, map, hero and interpreters.
pub(super) fn engine_lines(view: &HudView<'_>) -> Vec<Line> {
    let sections = engine_sections(view);
    let mut lines = sections.performance;
    lines.extend(sections.world);
    lines.push(Line::new());
    lines.push(plain(TITLE, "Interpreters"));
    lines.extend(sections.interpreters);
    lines.push(Line::new());
    lines.extend(sections.diagnostics);
    lines
}

/// Tab 1 for a renderer that draws it itself: one card to each of the four groups.
pub(super) fn engine_cards(view: &HudView<'_>, narrow: bool) -> Vec<HudRow> {
    let sections = engine_sections(view);
    let mut rows = Vec::new();
    for (title, lines) in [
        ("Performance", sections.performance),
        ("World & Camera", sections.world),
        ("Interpreters", sections.interpreters),
        ("Diagnostics", sections.diagnostics),
    ] {
        rows.extend(card(title, &lines, narrow));
    }
    rows
}

/// A card: its title, then `lines` as rows with the label of a pair first, and a blank row after.
pub(super) fn card(title: &str, lines: &[Line], narrow: bool) -> Vec<HudRow> {
    let mut rows = vec![HudRow::of_line(&plain(TITLE, title))];
    for row in rows_of(lines, narrow) {
        // The card keeps its own margin; the indent of a legacy label would double it.
        rows.push(HudRow { indent: 0, ..row });
    }
    let last = rows.len() - 1;
    for (at, row) in rows.iter_mut().enumerate() {
        row.panel = match (at, last) {
            (0, _) => HudPanel::Top,
            (at, last) if at == last => HudPanel::Bottom,
            _ => HudPanel::Middle,
        };
    }
    rows.push(HudRow::default());
    rows
}

/// The `Faults: <count>` line, red once there is one, with `  Warnings: <count>` after it
/// (yellow) while there are non-fatal warnings.
pub(super) fn fault_header(fault_count: usize, warning_count: usize) -> Line {
    let mut line = vec![
        Span::new(LABEL, "Faults: "),
        Span::new(
            if fault_count == 0 { VALUE } else { WARN },
            fault_count.to_string(),
        ),
    ];
    if warning_count > 0 {
        line.push(Span::new(LABEL, "  Warnings: "));
        line.push(Span::new(CAUTION, warning_count.to_string()));
    }
    line
}

/// The streamed game's download progress, when the game is streamed.
pub(super) fn stream_line(stream: Option<StreamProgress>) -> Option<Line> {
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

pub(super) fn picture_type(source: &PictureSource) -> &'static str {
    match source {
        PictureSource::File(_) => "File",
        PictureSource::Text(_) => "Text",
        PictureSource::Window { .. } => "Window",
    }
}

pub(super) fn anchor_name(anchor: Anchor) -> &'static str {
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

pub(super) fn snippet(text: &str) -> String {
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

/// The columns of the picture table: the title and the characters the legacy console gives it
/// (0: the rest of the line).
///
/// Packed to the longest figure each holds (an ID of four digits, a Z of five and a sign, the
/// widest anchor name): a card is wide enough for the position, the size and the anchor, and the
/// source, which is as wide as it is, is panned to.
pub(super) const PICTURE_COLUMNS: [(&str, u32); 9] = [
    ("ID", 4),
    ("Z", 6),
    ("Type", 6),
    ("Position", 12),
    ("Size", 9),
    ("Scale", 9),
    ("Alpha", 5),
    ("Anchor", 8),
    ("Source/Text", 0),
];

/// The cells of one row of the picture table.
pub(super) fn picture_cells(
    id: i32,
    picture: &Picture,
    textures: Option<&HashMap<String, Texture>>,
) -> [String; 9] {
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
    [
        id.to_string(),
        picture.z_order.to_string(),
        picture_type(&picture.source).to_owned(),
        format!("({}, {})", look.x, look.y),
        size,
        format!("{}x{}%", look.zoom_width, look.zoom_height),
        look.opacity.to_string(),
        anchor_name(picture.anchor).to_owned(),
        source,
    ]
}

/// One row of the picture table.
pub(super) fn picture_row(
    id: i32,
    picture: &Picture,
    textures: Option<&HashMap<String, Texture>>,
) -> String {
    let cells = picture_cells(id, picture, textures);
    format!(
        "{:<5}{:<5}{:<7}{:<13}{:<9}{:<9}{:<6}{:<9}{}",
        cells[0], cells[1], cells[2], cells[3], cells[4], cells[5], cells[6], cells[7], cells[8]
    )
}

/// The shown pictures by ascending `(z_order, id)`, the order they draw in.
pub(super) fn shown_pictures<'a>(view: &HudView<'a>) -> Vec<(i32, &'a Picture)> {
    let mut shown: Vec<(i32, &Picture)> = view.runner.world.pictures.iter().collect();
    shown.sort_by_key(|(id, picture)| (picture.z_order, *id));
    shown
}

/// Tab 2: the shown pictures by ascending `(z_order, id)`, the order they draw in.
pub(super) fn picture_lines(view: &HudView<'_>) -> Vec<Line> {
    let shown = shown_pictures(view);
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

pub(super) fn track_line(label: &str, track: Option<&BgmTrack>) -> Line {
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
pub(super) fn grid(entries: &[String], columns: usize) -> Vec<Line> {
    entries
        .chunks(columns)
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .map(|cell| format!("{cell:<VARIABLE_CELL$}"))
                .collect();
            plain(VALUE, format!("  {}", cells.concat()))
        })
        .collect()
}

/// The common event whose `C[n]` the tab lists: the one the main event is
/// running, else the first parallel one in a run.
pub(super) fn inspected_common_event(runner: &EventRunner) -> Option<u32> {
    runner
        .interpreter
        .call_stack()
        .iter()
        .rev()
        .find_map(|(common, _)| *common)
        .or_else(|| runner.parallel.running_ids().first().copied())
}

/// One block of the variable tab: a title over entries that lay out in a grid (the numbers) or
/// one to a line (the strings).
pub(super) struct VariableSection {
    pub(super) title: String,
    pub(super) entries: Vec<String>,
    pub(super) grid: bool,
}

/// The blocks of one page of the variable tables: `V`, `Sys`, `S` and the inspected `C`.
pub(super) fn variable_sections(view: &HudView<'_>, page: u32) -> Vec<VariableSection> {
    let runner = view.runner;
    let variables = &runner.world.variables;
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 0,
    };
    let numbers = page * NUMBERS_PER_PAGE;
    let strings = page * STRINGS_PER_PAGE;
    let numeric = |name: &str, base: i32| -> Vec<String> {
        (numbers..numbers + NUMBERS_PER_PAGE)
            .map(|n| {
                let raw = base.saturating_add(i32::try_from(n).unwrap_or(i32::MAX));
                format!("{name}[{n}]={}", variables.get_int(scope, raw))
            })
            .collect()
    };
    let mut sections = vec![
        VariableSection {
            title: "V".to_owned(),
            entries: numeric("V", 2_000_000),
            grid: true,
        },
        VariableSection {
            title: "Sys".to_owned(),
            entries: numeric("Sys", 9_000_000),
            grid: true,
        },
        VariableSection {
            title: "S".to_owned(),
            entries: (strings..strings + STRINGS_PER_PAGE)
                .map(|n| format!("S[{n}]=\"{}\"", snippet(variables.string(n))))
                .collect(),
            grid: false,
        },
    ];
    sections.push(match inspected_common_event(runner) {
        Some(id) => VariableSection {
            title: format!("C (common event {id})"),
            entries: (0..10usize)
                .map(|n| format!("C[{n}]={}", runner.world.common_selves.int(id, n)))
                .collect(),
            grid: true,
        },
        None => VariableSection {
            title: "C (no common event running)".to_owned(),
            entries: Vec::new(),
            grid: true,
        },
    });
    sections
}

/// Tab 3: audio and one page of the variable tables.
pub(super) fn variable_lines(view: &HudView<'_>, page: u32, columns: usize) -> Vec<Line> {
    // As many of the tables' columns as the card holds, at least one.
    let across = (columns.saturating_sub(2) / VARIABLE_CELL).clamp(1, VARIABLE_COLUMNS);
    let mut lines = vec![plain(
        TITLE,
        format!("Variables (page {}/{VARIABLE_PAGES})", page + 1),
    )];
    for section in variable_sections(view, page) {
        lines.push(plain(LABEL, section.title));
        if section.grid {
            lines.extend(grid(&section.entries, across));
        } else {
            lines.extend(
                section
                    .entries
                    .into_iter()
                    .map(|entry| plain(VALUE, format!("  {entry}"))),
            );
        }
    }
    lines
}

/// Tab 4: the audio mixer.
pub(super) fn audio_lines(view: &HudView<'_>) -> Vec<Line> {
    let audio = view.audio;
    let percent = |value: Option<u32>| value.map_or_else(|| "-".to_owned(), |v| format!("{v}%"));
    let levels = audio.levels;
    let mut lines = vec![
        plain(TITLE, "Audio Mixer"),
        track_line("  BGM:", audio.bgm),
        track_line("  BGS (ch 0):", audio.bgs),
        pairs(&[("  SE Voices:", audio.se_voices.to_string())]),
        Line::new(),
        plain(TITLE, "Volume"),
        pairs(&[
            ("  Master:", percent(levels.map(|l| l.master))),
            ("BGM:", percent(levels.map(|l| l.bgm))),
            ("SE:", percent(levels.map(|l| l.se))),
        ]),
        Line::new(),
        plain(TITLE, "MIDI"),
        pairs(&[("  SoundFont:", audio.soundfont.unwrap_or("-").to_owned())]),
    ];
    if let Some(telemetry) = audio.telemetry {
        lines.push(Line::new());
        lines.extend(telemetry.stream_lines());
    }
    lines
}

/// The columns of the event table: the title and the characters the legacy console gives it.
pub(super) const ACTOR_COLUMNS: [(&str, u32); 6] = [
    ("ID", 6),
    ("Tile", 12),
    ("Facing", 8),
    ("Page", 6),
    ("Move", 6),
    ("Run", 0),
];

/// The cells of one row of the event table.
pub(super) fn actor_cells(
    runner: &EventRunner,
    actor: &wolf_core::actor::EventActor,
) -> [String; 6] {
    let id = actor
        .event_id
        .map_or_else(|| "Hero".to_owned(), |id| id.to_string());
    let running = actor
        .event_id
        .is_some_and(|id| runner.parallel_events.is_running(id));
    [
        id,
        format!("({}, {})", actor.body.tile_x, actor.body.tile_y),
        facing_name(actor.body.facing),
        actor.page.map_or_else(|| "-".to_owned(), |p| p.to_string()),
        if actor.body.is_moving { "yes" } else { "no" }.to_owned(),
        if running { "parallel" } else { "" }.to_owned(),
    ]
}

/// How a facing prints in the event table.
pub(super) fn facing_name(facing: wolf_core::Direction) -> String {
    format!("{facing:?}")
}

/// Tab 5: the lines that stay on top (the interpreters and the table's titles) and the table of
/// the map's event actors under them, one line each.
pub(super) fn event_parts(view: &HudView<'_>) -> (Vec<Line>, Vec<Line>) {
    let runner = view.runner;
    let ids = |ids: Vec<u32>| {
        if ids.is_empty() {
            "0 active".to_owned()
        } else {
            let list: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!("{} active ({})", ids.len(), list.join(", "))
        }
    };
    let stack = runner.interpreter.call_stack();
    let mut pinned = vec![
        pairs(&[
            ("Map:", format!("ID {}", runner.map_id)),
            ("Event actors:", runner.actors.len().to_string()),
        ]),
        pairs(&[(
            "Main:",
            if runner.interpreter.is_running() {
                format!("Busy ({} frames)", stack.len())
            } else {
                "Idle".to_owned()
            },
        )]),
    ];
    pinned.extend(stack.iter().enumerate().map(|(depth, (common, pc))| {
        let frame = match common {
            Some(id) => format!("common event {id}"),
            None => "map event".to_owned(),
        };
        plain(VALUE, format!("  #{depth} {frame} at command {pc}"))
    }));
    pinned.push(pairs(&[(
        "Parallel Common Events:",
        ids(runner.parallel.running_ids()),
    )]));
    pinned.push(pairs(&[(
        "Parallel Map Events:",
        ids(runner.parallel_events.running_ids()),
    )]));
    pinned.push(plain(
        TITLE,
        format!(
            "{:<6}{:<12}{:<8}{:<6}{:<6}{}",
            "ID", "Tile", "Facing", "Page", "Move", "Run"
        ),
    ));
    let rows = runner
        .actors
        .iter()
        .map(|actor| {
            let cells = actor_cells(runner, actor);
            plain(
                VALUE,
                format!(
                    "{:<6}{:<12}{:<8}{:<6}{:<6}{}",
                    cells[0], cells[1], cells[2], cells[3], cells[4], cells[5]
                ),
            )
        })
        .collect();
    (pinned, rows)
}
