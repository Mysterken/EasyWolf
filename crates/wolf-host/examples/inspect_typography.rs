// crates/wolf-host/examples/inspect_typography.rs
//! Typography inspector and autonomous game auditor.
//!
//! ```text
//! cargo run -p wolf-host --example inspect_typography -- "<text>" [size]
//! cargo run -p wolf-host --example inspect_typography -- --audit-game [data_dir]
//! ```
//!
//! Mode A lays one text out as the Sample Game's message window does at
//! 640 x 480 and prints, per line, the words' advances, the clearance to the
//! wrap width and the ink it really draws. Mode B (`just audit`) audits the
//! whole game in four layers (static dialogue corpus, headless gameplay
//! walkthrough, scene-graph invariants, audio and speech assets) and exits
//! with 1 if any check fails.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_core::picture::PictureSource;
use wolf_core::text_codes::{ExpandedText, expand};
use wolf_core::{
    Direction, InputSnapshot, RecordingAudio, SaveFiles, SpeechRequest, StringHost, audio::AudioLog,
};
use wolf_host::{AssetLoader, EngineHost, FontAssignment, FontLibrary, GameFiles, assign_fonts};
use wolf_parsers::{WolfCommonEventData, WolfGameDat, WolfMap};
use wolf_render::dialog::{DIALOG_PADDING, MESSAGE_TEXT_WIDTH};
use wolf_render::{
    Color, DialogLayout, FONT_SLOTS, FontEngine, FrameBuffer, InlineImages, MessageOrigin,
    WindowSkin, WindowStyle, render_message,
};

/// Command 101, "Show Message".
const OPCODE_MESSAGE: u32 = 101;
/// The presentation the Sample Game is audited at: 320 x 240 drawn 2x.
const SCREEN: (u32, u32) = (640, 480);
const SCALE: u32 = 2;
/// System variables 1 and 2 "Message Window X / Y" of the Sample Game.
const SAMPLE_ORIGIN: MessageOrigin = MessageOrigin { x: 20, y: 172 };
/// System variable 8 "Base Font Size" of the Sample Game.
const SAMPLE_BASE_SIZE: u32 = 12;
/// The Sample Game's `Game.dat` font families.
const SAMPLE_FONTS: [&str; FONT_SLOTS] = ["Segoe UI", "Arial Black", "", ""];
/// The width the message text wraps at, in presentation pixels.
const WRAP_WIDTH: i32 = (MESSAGE_TEXT_WIDTH * SCALE) as i32;
/// Where text starts and ends inside the dialogue frame, in presentation
/// pixels: the ink scan stays clear of the frame's border.
const INK_COLUMNS: std::ops::Range<u32> = 24..616;
/// Text codes that must be gone from anything the player can read.
const RAW_ESCAPES: [&str; 8] = [
    "\\cself[", "\\cdb[", "\\udb[", "\\sdb[", "\\v[", "\\s[", "\\sys[", "\\self[",
];
const DEFAULT_DATA_DIR: &str = ".targets/wolf_game/Data";
/// The `Game.dat` titles of the Sample Game (English and Japanese): the only
/// games the layout constants above are calibrated to.
const SAMPLE_TITLES: [&str; 2] = ["Wolfarl's Sample Game", "ウルファールのサンプルゲーム"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            eprintln!(
                "usage: inspect_typography \"<text>\" [size]\n       inspect_typography --audit-game [data_dir]"
            );
            std::process::exit(2);
        }
        Some("--audit-game") => {
            let dir = args.get(1).map_or(DEFAULT_DATA_DIR, String::as_str);
            if !audit_game(Path::new(dir)) {
                std::process::exit(1);
            }
        }
        Some(text) => {
            let size = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(12);
            inspect_text(text, size);
        }
    }
}

// ---------------------------------------------------------------------------
// Mode A: one text
// ---------------------------------------------------------------------------

/// The font engine of the Sample Game's slots on the host's fonts.
fn sample_font_engine(base_size: u32) -> (FontEngine, Vec<FontAssignment>) {
    let mut engine = FontEngine::new();
    let names = SAMPLE_FONTS.map(str::to_owned);
    let assigned = assign_fonts(
        &mut engine,
        &names,
        &FontLibrary::new(),
        Some(&FontLibrary::system()),
    );
    engine.set_base_size(base_size);
    (engine, assigned)
}

fn inspect_text(text: &str, size: u32) {
    let (fonts, assigned) = sample_font_engine(size);
    println!("fonts (base size {size}):");
    for font in &assigned {
        let slot = font
            .slot
            .map_or("fallback".to_owned(), |s| format!("slot {s}"));
        println!("  {slot}: {}", font.family);
    }
    if fonts.loaded_slots().is_empty() {
        println!("  no vector font loaded: the 8x8 bitmap font draws everything");
    }
    let uncovered = fonts.uncovered_chars(text);
    println!("uncovered characters: {uncovered:?}");

    let raw = text.replace("\\n", "\n");
    let expanded = expand(&raw, |_, _| None);
    let Some(layout) =
        DialogLayout::anchored(&fonts, SCREEN, &expanded, |_| None, (SCALE, SAMPLE_ORIGIN))
    else {
        println!("the text does not fit the {SCREEN:?} screen");
        return;
    };
    let author_lines = raw.split('\n').count();
    println!(
        "layout: {} line(s) for {author_lines} authored, wrap width {WRAP_WIDTH}px",
        layout.lines.len()
    );
    let ink = line_inks(&fonts, &expanded, &layout);
    let font_size = i32::try_from(size * SCALE).unwrap_or(i32::MAX);
    for (n, line) in layout.lines.iter().enumerate() {
        let width = fonts.text_width(0, line, font_size);
        println!("line {}: {line:?}", n + 1);
        let mut shown = String::new();
        for (w, word) in line.split(' ').enumerate() {
            if w > 0 {
                shown.push(' ');
            }
            let before = fonts.text_width(0, &shown, font_size);
            shown.push_str(word);
            let after = fonts.text_width(0, &shown, font_size);
            println!(
                "    word {word:?}: {}px, x {before} -> {after}",
                fonts.text_width(0, word, font_size)
            );
        }
        let wrapped = layout.lines.len() > author_lines;
        println!(
            "    advance {width}px of {WRAP_WIDTH}px, clearance {}px, wrapped: {wrapped}",
            WRAP_WIDTH - width
        );
        match ink.get(n).copied().flatten() {
            Some((min, max)) => println!(
                "    ink x {min}..={max} ({}px), {}px before x = {}",
                max - min + 1,
                INK_COLUMNS.end - max,
                INK_COLUMNS.end
            ),
            None => println!("    ink: none"),
        }
    }
}

/// For each laid-out line, the first and last column with ink inside the
/// dialogue's text columns, from rendering `text` into a scratch frame.
fn line_inks(
    fonts: &FontEngine,
    text: &ExpandedText,
    layout: &DialogLayout,
) -> Vec<Option<(u32, u32)>> {
    let background = Color::rgba(0, 0, 0, 255);
    let mut frame = FrameBuffer::new(SCREEN.0, SCREEN.1);
    frame.clear(background);
    let skin = WindowSkin::default();
    let images = InlineImages::new();
    render_message(
        &mut frame,
        text,
        (None, SAMPLE_ORIGIN),
        None,
        WindowStyle {
            skin: &skin,
            images: &images,
            fonts,
            scale: SCALE,
        },
    );
    let text_y = i64::from(layout.y) + i64::from(DIALOG_PADDING * SCALE) + 1;
    let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
    rows.sort_unstable();
    rows.dedup();
    let pitch = i32::try_from(layout.text.height)
        .unwrap_or(0)
        .checked_div(i32::try_from(layout.lines.len()).unwrap_or(1))
        .unwrap_or(0);
    (0..layout.lines.len())
        .map(|n| {
            // A line's glyph row, else where an even pitch would put it.
            let row = |i: usize| {
                rows.get(i)
                    .copied()
                    .unwrap_or_else(|| pitch.saturating_mul(i32::try_from(i).unwrap_or(0)))
            };
            let top = text_y + i64::from(row(n));
            let bottom = top + i64::from((row(n + 1) - row(n)).max(1));
            ink_columns(&frame, background, top, bottom)
        })
        .collect()
}

/// The first and last column of [`INK_COLUMNS`] with a pixel other than
/// `background` in rows `top..bottom`.
fn ink_columns(
    frame: &FrameBuffer,
    background: Color,
    top: i64,
    bottom: i64,
) -> Option<(u32, u32)> {
    let rows = u32::try_from(top.max(0)).ok()?..u32::try_from(bottom.max(0)).ok()?;
    let inked: Vec<u32> = INK_COLUMNS
        .filter(|&x| {
            rows.clone()
                .any(|y| frame.get_pixel(x, y).is_some_and(|p| p != background))
        })
        .collect();
    Some((*inked.first()?, *inked.last()?))
}

// ---------------------------------------------------------------------------
// Mode B: the report
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Report {
    rows: Vec<Row>,
}

struct Row {
    layer: &'static str,
    name: String,
    ok: bool,
    detail: String,
}

impl Report {
    fn check(&mut self, layer: &'static str, name: impl Into<String>, ok: bool, detail: String) {
        self.rows.push(Row {
            layer,
            name: name.into(),
            ok,
            detail,
        });
    }

    fn failures(&self) -> usize {
        self.rows.iter().filter(|row| !row.ok).count()
    }

    fn print(&self) {
        println!("\n=== audit summary ===");
        for row in &self.rows {
            let mark = if row.ok { "PASS" } else { "FAIL" };
            println!("[{mark}] {:<3} {:<44} {}", row.layer, row.name, row.detail);
        }
        println!("\n{} check(s), {} failed", self.rows.len(), self.failures());
    }
}

/// The `Data` folder on disk.
#[derive(Debug)]
struct DirFiles(PathBuf);

impl GameFiles for DirFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(path)).ok()
    }

    fn list(&self, dir: &str) -> Vec<String> {
        let mut entries: Vec<String> = std::fs::read_dir(self.0.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                }
            })
            .collect();
        entries.sort();
        entries
    }
}

/// What a speech request asked: text and voice.
type Spoken = (String, Option<String>);

/// A game folder that speaks into a log and keeps no files.
#[derive(Default)]
struct SpeechLog(RefCell<Vec<Spoken>>);

impl SaveFiles for SpeechLog {
    fn read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }

    fn write(&self, _: &str, _: &[u8]) -> bool {
        false
    }
}

impl StringHost for SpeechLog {
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0
            .borrow_mut()
            .push((request.text.to_owned(), request.voice.map(str::to_owned)));
        true
    }
}

/// What every booted host shares: the data folder and the recorders.
struct Env {
    data_dir: PathBuf,
    audio: RecordingAudio,
    speech: Rc<SpeechLog>,
}

impl Env {
    /// The game as it boots (`TitleMap`, before the first tick), with the
    /// host's fonts, the high-resolution windows and the recorders.
    fn boot(&self) -> EngineHost {
        let files: Rc<dyn GameFiles> = Rc::new(DirFiles(self.data_dir.clone()));
        let mut host = EngineHost::new(AssetLoader::load_from(Some(files)));
        host.set_audio(Box::new(self.audio.clone()));
        host.set_game_folder(Rc::clone(&self.speech));
        host.use_system_fonts();

        host.use_high_res_ui();
        host
    }
}

fn audit_game(data_dir: &Path) -> bool {
    if !data_dir.is_dir() {
        eprintln!("data folder {} not found", data_dir.display());
        return false;
    }
    let env = Env {
        data_dir: data_dir.to_path_buf(),
        audio: RecordingAudio::new(),
        speech: Rc::new(SpeechLog::default()),
    };
    let mut report = Report::default();

    let started = std::time::Instant::now();
    // The first host's fonts measure the static corpus; it then walks on.
    let first = env.boot();
    layer1_static_corpus(&env, &first, &mut report);
    eprintln!("[layer 1 done at {:.1?}]", started.elapsed());
    if !game_identity(&DirFiles(env.data_dir.clone())).stock_sample {
        // Layers 2-4 replay the Sample Game's scripted walkthrough and
        // check its asset list; a third-party game has neither.
        println!("layers 2-4 skipped: not the stock Sample Game");
        report.print();
        return report.failures() == 0;
    }
    layer2_walkthrough(&env, first, &mut report);
    eprintln!("[layers 2-3 done at {:.1?}]", started.elapsed());
    layer4_assets(&env, &mut report);

    report.print();
    report.failures() == 0
}

// ---------------------------------------------------------------------------
// Layer 1: the static dialogue corpus
// ---------------------------------------------------------------------------

/// A `Command 101` whose text is fixed (it holds no variable codes).
struct StaticMessage {
    place: String,
    raw: String,
}

/// Value codes a static text must not hold: their text depends on the run.
const DYNAMIC_CODES: [&str; 8] = [
    "\\v[", "\\s[", "\\cself[", "\\cdb[", "\\udb[", "\\sdb[", "\\sys[", "\\self[",
];

fn static_messages(files: &dyn GameFiles) -> Vec<StaticMessage> {
    let mut found = Vec::new();
    let mut keep = |place: String, command: &wolf_parsers::EventCommand| {
        if command.command_type != OPCODE_MESSAGE {
            return;
        }
        let raw = command.str_args.first().map_or("", |s| s.as_str());
        if !DYNAMIC_CODES.iter().any(|code| raw.contains(code)) {
            found.push(StaticMessage {
                place,
                raw: raw.to_owned(),
            });
        }
    };
    for path in files.list("MapData") {
        if !path.to_ascii_lowercase().ends_with(".mps") {
            continue;
        }
        let Some(map) = files.read(&path).and_then(|b| WolfMap::from_bytes(&b).ok()) else {
            continue;
        };
        let file = path.rsplit('/').next().unwrap_or(&path);
        for event in &map.events {
            for (p, page) in event.pages.iter().enumerate() {
                for (c, command) in page.commands.iter().enumerate() {
                    let place =
                        format!("{file} Ev {} ({}) p{p} c{c}", event.id, event.name.as_str());
                    keep(place, command);
                }
            }
        }
    }
    let common = files
        .read("BasicData/CommonEvent.dat")
        .and_then(|b| WolfCommonEventData::from_bytes(&b).ok());
    for event in common.iter().flat_map(|data| &data.events) {
        for (c, command) in event.commands.iter().enumerate() {
            keep(format!("CE {} c{c}", event.id), command);
        }
    }
    found
}

/// Who authored the game under audit, from `Game.dat`.
struct GameIdentity {
    title: String,
    utf8: bool,
    /// The stock Sample Game; anything else (or an unreadable `Game.dat`) is
    /// third-party and may wrap or punctuate its dialogue as its author likes.
    stock_sample: bool,
}

fn game_identity(files: &dyn GameFiles) -> GameIdentity {
    let game = files
        .read("BasicData/Game.dat")
        .and_then(|bytes| WolfGameDat::from_bytes(&bytes).ok());
    match game {
        Some(game) => GameIdentity {
            stock_sample: SAMPLE_TITLES.contains(&game.title.as_str()),
            title: game.title.as_str().to_owned(),
            utf8: game.is_utf8,
        },
        None => GameIdentity {
            title: "(unreadable Game.dat)".to_owned(),
            utf8: false,
            stock_sample: false,
        },
    }
}

fn layer1_static_corpus(env: &Env, host: &EngineHost, report: &mut Report) {
    const LAYER: &str = "L1";
    let files = DirFiles(env.data_dir.clone());
    let identity = game_identity(&files);
    let messages = static_messages(&files);
    let mut engine = host.fonts.borrow_mut();
    engine.set_base_size(SAMPLE_BASE_SIZE);
    let fonts = &*engine;
    let vector = !fonts.loaded_slots().is_empty();
    let font_size = i32::try_from(SAMPLE_BASE_SIZE * SCALE).unwrap_or(i32::MAX);

    let mut widest: Vec<(i32, String, String)> = Vec::new();
    let mut wraps = Vec::new();
    let mut unlaid = Vec::new();
    let mut uncovered: Vec<char> = Vec::new();
    for message in &messages {
        let expanded = expand(&message.raw, |_, _| None);
        let Some(layout) =
            DialogLayout::anchored(fonts, SCREEN, &expanded, |_| None, (SCALE, SAMPLE_ORIGIN))
        else {
            unlaid.push(message.place.clone());
            continue;
        };
        let authored = message.raw.split('\n').count();
        if layout.lines.len() > authored {
            wraps.push(format!(
                "{}: {} lines for {authored}",
                message.place,
                layout.lines.len()
            ));
        }
        for (n, line) in layout.lines.iter().enumerate() {
            widest.push((
                fonts.text_width(0, line, font_size),
                format!("{} L{}", message.place, n + 1),
                line.clone(),
            ));
        }
        if vector {
            for c in fonts.uncovered_chars(&expanded.plain()) {
                if !uncovered.contains(&c) {
                    uncovered.push(c);
                }
            }
        }
    }
    widest.sort_by_key(|(width, ..)| std::cmp::Reverse(*width));

    println!(
        "=== layer 1: {} static messages (wrap width {WRAP_WIDTH}px) of {:?} ({}, {}) ===",
        messages.len(),
        identity.title,
        if identity.utf8 { "UTF-8" } else { "Shift-JIS" },
        if identity.stock_sample {
            "Sample Game"
        } else {
            "third-party"
        },
    );
    println!("widest lines:");
    for (width, place, line) in widest.iter().take(15) {
        println!(
            "  {width:>4}px  clearance {:>3}px  {place}  {line:?}",
            WRAP_WIDTH - width
        );
    }
    report.check(
        LAYER,
        "static messages found",
        !messages.is_empty(),
        format!("{} audited", messages.len()),
    );
    if identity.stock_sample {
        report.check(
            LAYER,
            "no wrap past the author's newlines",
            wraps.is_empty() && unlaid.is_empty(),
            if wraps.is_empty() && unlaid.is_empty() {
                "0 wraps".to_owned()
            } else {
                format!("{wraps:?} {unlaid:?}")
            },
        );
    } else {
        // Third-party authors wrap by hand, with full-width punctuation runs
        // and their own window sizes: wraps are data, not defects. A message
        // that cannot be laid out at all still is one.
        const SHOWN_WRAPS: usize = 10;
        for wrap in wraps.iter().take(SHOWN_WRAPS) {
            println!("  informational wrap: {wrap}");
        }
        if wraps.len() > SHOWN_WRAPS {
            println!(
                "  ... and {} more informational wrap(s)",
                wraps.len() - SHOWN_WRAPS
            );
        }
        report.check(
            LAYER,
            "every message lays out",
            unlaid.is_empty(),
            format!(
                "{unlaid:?}; {} author-specific wrap(s), informational",
                wraps.len()
            ),
        );
    }
    report.check(
        LAYER,
        "every glyph covered",
        uncovered.is_empty(),
        if vector {
            format!("uncovered: {uncovered:?}")
        } else {
            "skipped: no vector font on this host".to_owned()
        },
    );
}

// ---------------------------------------------------------------------------
// Layers 2 and 3: the walkthrough and the scene invariants
// ---------------------------------------------------------------------------

type Step = Result<(), String>;
/// A scenario of the walkthrough.
type Scenario = fn(&mut Walk<'_>) -> Step;

/// What has been reported already, so one fault is not reported at every
/// later scene.
#[derive(Default)]
struct Seen {
    skipped: usize,
    pictures: usize,
    images: usize,
}

/// A booted host being walked through the game.
struct Walk<'a> {
    host: EngineHost,
    report: &'a mut Report,
    seen: Seen,
}

fn tap(host: &mut EngineHost, input: InputSnapshot) {
    host.input = input;
    host.step();
    host.input = InputSnapshot::default();
    host.step();
}

fn action() -> InputSnapshot {
    InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    }
}

fn cancel() -> InputSnapshot {
    InputSnapshot {
        cancel: true,
        ..InputSnapshot::default()
    }
}

fn down() -> InputSnapshot {
    InputSnapshot {
        down: true,
        ..InputSnapshot::default()
    }
}

fn settle(host: &mut EngineHost, ticks: u32) {
    for _ in 0..ticks {
        host.step();
    }
}

/// Runs the game's first tick if it has not run (CE 48's set-up).
fn settle_boot(host: &mut EngineHost) {
    if host.tick_count == 0 {
        host.step();
    }
}

/// Steps until the open message's typewriter has shown it all.
fn type_out(host: &mut EngineHost) -> Step {
    for _ in 0..1000 {
        if host
            .events
            .shown_message()
            .is_none_or(wolf_core::message::ShownMessage::is_complete)
        {
            return Ok(());
        }
        host.step();
    }
    Err("the message does not finish typing".to_owned())
}

fn in_common_event(host: &EngineHost, name: &str) -> bool {
    host.events.interpreter.call_stack().iter().any(|(ce, _)| {
        let event = ce.and_then(|id| host.events.world.common_events.get(id));
        event.is_some_and(|c| c.name == name)
    })
}

/// The text pictures on screen, `(id, plain text, color)`.
fn text_pictures(host: &EngineHost) -> Vec<(i32, String, [i32; 3])> {
    host.events
        .world
        .pictures
        .iter()
        .filter(|(_, picture)| picture.look.opacity > 0)
        .filter_map(|(id, picture)| match &picture.source {
            PictureSource::Text(text) => Some((id, text.plain(), picture.look.color)),
            _ => None,
        })
        .collect()
}

impl Walk<'_> {
    /// Renders the frame and checks the scene-graph invariants (layer 3):
    /// nothing skipped, nothing missing, every glyph covered and no raw
    /// text code left in the message, the choices and the text pictures.
    fn scene(&mut self, name: &str) {
        self.host.render();
        let host = &self.host;
        let mut faults = Vec::new();

        let skipped: Vec<String> = host.skipped[self.seen.skipped..]
            .iter()
            .map(|c| host.describe(c))
            .collect();
        self.seen.skipped = host.skipped.len();
        if !skipped.is_empty() {
            faults.push(format!("skipped {skipped:?}"));
        }
        let mut missing: Vec<String> = host.missing_pictures().iter().cloned().collect();
        missing.sort();
        if missing.len() > self.seen.pictures {
            faults.push(format!("missing pictures {missing:?}"));
        }
        self.seen.pictures = missing.len();
        let mut images: Vec<String> = host
            .missing_images()
            .iter()
            .map(|image| format!("{image:?}"))
            .collect();
        images.sort();
        if images.len() > self.seen.images {
            faults.push(format!("missing images {images:?}"));
        }
        self.seen.images = images.len();

        let mut texts: Vec<(String, String)> = Vec::new();
        if let Some(message) = host.events.shown_message() {
            texts.push(("message".to_owned(), message.lines.plain()));
        }
        if let Some(prompt) = host.events.interpreter.choices() {
            for option in &prompt.options {
                texts.push(("choice".to_owned(), option.clone()));
            }
        }
        for (id, plain, _) in text_pictures(host) {
            texts.push((format!("picture {id}"), plain));
        }
        let fonts = host.fonts.borrow();
        let vector = !fonts.loaded_slots().is_empty();
        for (kind, plain) in &texts {
            if vector {
                let uncovered = fonts.uncovered_chars(plain);
                if !uncovered.is_empty() {
                    faults.push(format!("{kind} {plain:?}: no glyph for {uncovered:?}"));
                }
            }
            if let Some(code) = RAW_ESCAPES.iter().find(|code| plain.contains(*code)) {
                faults.push(format!("{kind} {plain:?}: raw {code}"));
            }
        }
        drop(fonts);

        let detail = if faults.is_empty() {
            format!("{} text(s)", texts.len())
        } else {
            faults.join("; ")
        };
        self.report.check("L3", name, faults.is_empty(), detail);
    }

    fn require(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        self.report.check("L2", name, ok, detail.into());
    }
}

/// Runs the scenarios; the first continues on `first`, the host the
/// static corpus was measured with, and each other boots its own (a
/// shop or menu left open would otherwise leak into the next scenario).
fn layer2_walkthrough(env: &Env, first: EngineHost, report: &mut Report) {
    println!("=== layers 2 and 3: headless walkthrough ===");
    let scenarios: [(&str, Scenario); 4] = [
        ("Boot and Voice Synth Witch", |walk| {
            scenario_boot(walk)?;
            scenario_witch(walk)
        }),
        ("Shop", scenario_shop),
        ("Main and Equip menus", scenario_equip),
        ("Dungeon chest battle", scenario_battle),
    ];
    let mut first = Some(first);
    for (name, scenario) in scenarios {
        let started = std::time::Instant::now();
        let host = first.take().unwrap_or_else(|| env.boot());
        let mut walk = Walk {
            host,
            report,
            seen: Seen::default(),
        };
        if let Err(why) = scenario(&mut walk) {
            walk.require(name, false, why);
        }
        eprintln!("  [{name}: {:.1?}]", started.elapsed());
    }
}

/// Scenario 1: the game boots and the hero starts on `SampleMapA` (15, 21).
fn scenario_boot(walk: &mut Walk<'_>) -> Step {
    let host = &mut walk.host;
    host.transfer(1, 15, 21).map_err(|e| format!("{e:?}"))?;
    settle_boot(host);
    settle(host, 30);
    let at = (host.events.map_id, host.player.tile_x, host.player.tile_y);
    walk.require(
        "boot: SampleMapA (15, 21)",
        at == (1, 15, 21),
        format!("{at:?}"),
    );
    walk.scene("boot: SampleMapA");
    Ok(())
}

/// Scenario 2: on the same map, the Voice Synth Witch (event 23 at
/// (23, 25)) speaks Japanese, then English.
fn scenario_witch(walk: &mut Walk<'_>) -> Step {
    for choice in 0..2usize {
        let host = &mut walk.host;
        host.player.warp(23, 26);
        host.player.facing = Direction::Up;
        for _ in 0..10 {
            if host.events.interpreter.choices().is_some() {
                break;
            }
            tap(host, action());
        }
        if host.events.interpreter.choices().is_none() {
            return Err("the witch offers no choices".to_owned());
        }
        type_out(host)?;
        walk.scene(&format!("witch {choice}: choices"));
        let host = &mut walk.host;
        for _ in 0..4 {
            if host.events.interpreter.choices().map(|p| p.cursor) == Some(choice) {
                break;
            }
            tap(host, down());
        }
        let mut shown = Vec::new();
        for _ in 0..20 {
            tap(&mut walk.host, action());
            let message = walk.host.events.message().map(str::to_owned);
            if let Some(text) = message
                && shown.last() != Some(&text)
            {
                type_out(&mut walk.host)?;
                walk.scene(&format!("witch {choice}: message {}", shown.len() + 1));
                shown.push(text);
            }
            if !walk.host.events.is_busy() {
                break;
            }
        }
        let done = !walk.host.events.is_busy() && !shown.is_empty();
        walk.require(
            &format!("witch {choice} finishes"),
            done,
            format!("{} message(s)", shown.len()),
        );
    }
    let spoken = walk.host.events.world.variables.string(0).to_owned();
    walk.require("witch answer in S0", spoken == "1", format!("{spoken:?}"));
    Ok(())
}

/// Scenario 3: `SampleMapB`'s Shop (event 3 at (19, 13)).
fn scenario_shop(walk: &mut Walk<'_>) -> Step {
    let host = &mut walk.host;
    host.transfer(2, 19, 14).map_err(|e| format!("{e:?}"))?;
    settle(host, 30);
    host.player.facing = Direction::Up;
    tap(host, action());
    settle(host, 20);
    walk.scene("shop: greeting");
    let host = &mut walk.host;
    tap(host, action());
    let mut items = Vec::new();
    for _ in 0..60 {
        host.step();
        items = (15_009..=15_013)
            .filter(|&id| host.events.world.pictures.get(id).is_some())
            .collect();
        if items.len() == 5 {
            break;
        }
    }
    settle(host, 30);
    walk.require(
        "shop lists five items",
        items.len() == 5,
        format!("pictures {items:?}"),
    );
    walk.scene("shop: Buy / Sell");
    // Buy, then the first equippable item (the Mini Blade) under the cursor.
    let host = &mut walk.host;
    tap(host, action());
    settle(host, 30);
    walk.scene("shop: first item");
    let host = &mut walk.host;
    tap(host, down());
    settle(host, 30);
    let equippable = text_pictures(host)
        .iter()
        .any(|(_, plain, _)| plain.contains("✔ Can Equip"));
    walk.require("shop shows \"✔ Can Equip\"", equippable, String::new());
    walk.scene("shop: equippable item");
    Ok(())
}

/// The color of text picture `id`, if shown.
fn picture_color(host: &EngineHost, id: i32) -> Option<[i32; 3]> {
    host.events.world.pictures.get(id).map(|p| p.look.color)
}

/// Scenario 4: the main menu, Equip, and putting the Dagger back on.
fn scenario_equip(walk: &mut Walk<'_>) -> Step {
    let host = &mut walk.host;
    host.transfer(1, 15, 21).map_err(|e| format!("{e:?}"))?;
    settle(host, 10);
    let press = |host: &mut EngineHost, input| {
        tap(host, input);
        settle(host, 30);
    };
    press(host, cancel());
    walk.scene("menu: main");
    let host = &mut walk.host;
    for _ in 0..3 {
        press(host, down());
    }
    press(host, action());
    let selecting = in_common_event(host, "X[Map]Select Character Box");
    walk.require("equip: character select", selecting, String::new());
    walk.scene("menu: equip, character");
    let host = &mut walk.host;
    press(host, action());
    walk.scene("menu: equip, slots");
    // Take the Dagger off, then put it back on.
    let host = &mut walk.host;
    press(host, action());
    press(host, action());
    let unequipped = picture_color(host, 12_040);
    walk.scene("menu: equip, dagger off");
    let host = &mut walk.host;
    press(host, action());
    press(host, action());
    let color = picture_color(host, 12_040);
    walk.require(
        "equipped slot is white, not [60, 60, 100]",
        color == Some([100, 100, 100]) && unequipped == Some([60, 60, 100]),
        format!("empty {unequipped:?}, equipped {color:?}"),
    );
    walk.scene("menu: equip, dagger on");
    Ok(())
}

/// Scenario 5: the Dungeon chest at (7, 6) starts the Base System's battle.
fn scenario_battle(walk: &mut Walk<'_>) -> Step {
    const BUDGET: u32 = 4_000;
    /// Ticks between two audited battle menus.
    const MENU_GAP: u32 = 100;
    let host = &mut walk.host;
    host.transfer(1, 15, 21).map_err(|e| format!("{e:?}"))?;
    settle_boot(host);
    host.transfer(3, 7, 6).map_err(|e| format!("{e:?}"))?;
    host.player.facing = Direction::Up;
    tap(host, action());
    if !host.events.is_busy() {
        return Err("the chest's event does not start".to_owned());
    }
    let (mut menus, mut last, mut ticks) = (0, 0u32, 0);
    let mut ended = false;
    for tick in 0..BUDGET {
        let host = &mut walk.host;
        host.input = if tick % 2 == 0 {
            action()
        } else {
            InputSnapshot::default()
        };
        host.step();
        ticks = tick + 1;
        let in_menu = host.events.interpreter.is_waiting_for_key()
            && in_common_event(host, "X◆Battle Process")
            && host.events.world.pictures.len() > 4;
        if in_menu && (menus == 0 || tick - last >= MENU_GAP) {
            menus += 1;
            last = tick;
            walk.scene(&format!("battle: menu {menus}"));
        }
        if !walk.host.events.is_busy() {
            ended = true;
            break;
        }
    }
    walk.host.input = InputSnapshot::default();
    walk.require(
        "battle menu reached",
        menus > 0,
        format!("{menus} menu frame(s) in {ticks} ticks"),
    );
    walk.require(
        "battle ends",
        ended,
        if ended {
            format!("after {ticks} ticks")
        } else {
            format!("still running after {BUDGET} ticks")
        },
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Layer 4: audio and speech
// ---------------------------------------------------------------------------

fn layer4_assets(env: &Env, report: &mut Report) {
    const LAYER: &str = "L4";
    let log: AudioLog = env.audio.log();
    let mut files: Vec<String> = log
        .bgm_history
        .iter()
        .chain(log.bgs.values())
        .map(|track| track.file.clone())
        .chain(log.sounds.iter().map(|sound| sound.file.clone()))
        .collect();
    files.sort();
    files.dedup();
    let missing: Vec<&String> = files
        .iter()
        .filter(|file| !env.data_dir.join(file).is_file())
        .collect();
    println!("=== layer 4: {} audio file(s) requested ===", files.len());
    report.check(
        LAYER,
        "audio requested during the walkthrough",
        !files.is_empty(),
        format!("{} distinct file(s)", files.len()),
    );
    report.check(
        LAYER,
        "every BGM / SE file exists in Data",
        missing.is_empty(),
        format!("missing: {missing:?}"),
    );
    let spoken = env.speech.0.borrow();
    let voices: Vec<&str> = spoken.iter().filter_map(|(_, v)| v.as_deref()).collect();
    let has = |name: &str| voices.iter().any(|voice| voice.contains(name));
    report.check(
        LAYER,
        "two SAPI voice requests (Haruka, Zira)",
        spoken.len() == 2 && has("Haruka") && has("Zira"),
        format!("{voices:?}"),
    );
}
