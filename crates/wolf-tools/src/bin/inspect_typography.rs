//! Typography inspector and autonomous game auditor.
//!
//! ```text
//! cargo run -p wolf-tools --bin inspect_typography -- "<text>" [size]
//! cargo run -p wolf-tools --bin inspect_typography -- --audit-game [data_dir]
//! cargo run -p wolf-tools --bin inspect_typography -- \
//!     --render-calibration-card <A|B|C|D> [output.png] [--font font.ttf] [--hinted]
//! ```
//!
//! Mode A lays one text out as the Sample Game's message window does at
//! 640 x 480 and prints, per line, the words' advances, the clearance to the
//! wrap width and the ink it really draws. Mode B (`just audit`) audits the
//! whole game in four layers (static dialogue corpus, headless gameplay
//! walkthrough, scene-graph invariants, audio and speech assets) and exits
//! with 1 if any check fails. Mode C renders one of the four typography
//! calibration cards ("Rosetta Stone" cards, see [`Card`]) offscreen to a PNG
//! (stdout when `output.png` is `-` or left out) for `tools/calibrate_typography.py`;
//! `--hinted` draws it with the fonts' TrueType hints run (`wolf_render::Hinting::Embedded`),
//! which the engine leaves off until the stem dilation is fitted to hinted outlines.

use std::cell::RefCell;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

// Only `save_png` of the PNG helpers is used here.
use wolf_tools::game_data;
use wolf_tools::png_out;

use wolf_core::picture::PictureSource;
use wolf_core::system_info::LineSpacing;
use wolf_core::text_codes::{ExpandedText, expand};
use wolf_core::{
    Direction, InputSnapshot, RecordingAudio, SaveFiles, SpeechRequest, StringHost, audio::AudioLog,
};
use wolf_host::library::load_game_fonts;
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
                "usage: inspect_typography \"<text>\" [size]\n       inspect_typography --audit-game [data_dir]\n       inspect_typography --render-calibration-card <A|B|C|D> [output.png|-] [--font font.ttf] [--hinted]"
            );
            std::process::exit(2);
        }
        Some("--render-calibration-card") => {
            if let Err(error) = calibration_card_command(&args[1..]) {
                eprintln!("inspect_typography: {error}");
                std::process::exit(2);
            }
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
        &wolf_core::CompatProfile::latest(),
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
// Mode C: the calibration cards
// ---------------------------------------------------------------------------

/// The presentation the cards are drawn at: a 640 x 480 screen at scale 1 and the default
/// 16 pixel font, so that no card line wraps (a 640 wide screen wraps at 584 pixels).
const CARD_SCREEN: (u32, u32) = (640, 480);
const CARD_SCALE: u32 = 1;
const CARD_BASE_SIZE: u32 = 16;
/// The width card lines wrap at: a screen 320 pixels wide or more wraps at 292 per 320.
const CARD_WRAP_WIDTH: u32 = MESSAGE_TEXT_WIDTH * (CARD_SCREEN.0 / 320);
/// System variables 1 and 2 "Message Window X / Y" the cards are drawn with: the authentic
/// captures must use the same (the calibrator measures the offset between the two images).
const CARD_ORIGIN: MessageOrigin = MessageOrigin { x: 20, y: 20 };
/// System variable 125 "Font Thickness" of a new game, which cards A, C and D are drawn at.
const CARD_DEFAULT_THICKNESS: i32 = 5;
/// The authentic message line spacing of the native captures: `Game.dat` settings byte 11 sets
/// system variable 158 to 6, which the `GameDat` rule turns into a 22px pitch at the 16px base font.
const CARD_MESSAGE_SPACING: i32 = 6;
/// The tile size (settings byte 0) the `GameDat` rule is given; the screen rule ignores it.
const CARD_TILE_SIZE: i32 = 16;

/// One of the four "Rosetta Stone" cards of the typography calibration: the text a synthetic
/// WOLF project shows in a message window over a flat black canvas, and that the engine draws
/// for comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    /// Metrics and tracking: a Latin pangram and a Japanese ladder between `|` delimiters.
    A,
    /// Weight: ten lines, line `n` drawn at font thickness `n` (system variable 125).
    B,
    /// Baseline and line spacing: default breaks and `\space[n]` overrides.
    C,
    /// Decorators: `\wE` borders and `\sh+` / `\cS` shadows.
    D,
}

impl Card {
    fn parse(id: &str) -> Option<Self> {
        match id {
            "A" | "a" => Some(Self::A),
            "B" | "b" => Some(Self::B),
            "C" | "c" => Some(Self::C),
            "D" | "d" => Some(Self::D),
            _ => None,
        }
    }

    /// The message text, one entry per authored line.
    fn lines(self) -> Vec<String> {
        match self {
            Self::A => vec![
                "|The quick brown fox jumps over the lazy dog 0123456789|".to_owned(),
                "|あいうえお かきくけこ さしすせそ たちつてと 漢字テスト|".to_owned(),
            ],
            Self::B => (1..=10)
                .map(|n| format!("Line {n}: Thickness {n} (Font Weight {})", n * 100))
                .collect(),
            // `\space[n]` sets the pitch below the line it is declared on.
            Self::C => vec![
                "Line 1: Default Spacing".to_owned(),
                "\\space[4]Line 2: Spacing 4 Below".to_owned(),
                "\\space[8]Line 3: Spacing 8 Below".to_owned(),
                "Line 4: Reference End".to_owned(),
            ],
            Self::D => vec![
                "Normal | \\cE[1]\\wE[1]Edge 1 | \\cE[2]\\wE[3]Edge 3 | \\cE[3]\\wE[5]Edge 5"
                    .to_owned(),
                "\\NNormal | \\sh+Shadow Default | \\cS[1]Shadow Color".to_owned(),
            ],
        }
    }

    /// The font thickness each line is drawn at, for the card that steps it.
    fn thickness_per_line(self) -> Option<Vec<i32>> {
        matches!(self, Self::B).then(|| (1..=10).collect())
    }
}

/// What the command line asked of `--render-calibration-card`.
#[derive(Debug, PartialEq, Eq)]
struct CardArgs {
    card: Card,
    /// Where the PNG goes; `None`: standard output.
    output: Option<PathBuf>,
    /// The primary font, else the host's fonts as the Sample Game's slots name them.
    font: Option<PathBuf>,
    /// Whether the outlines are hinted (`--hinted`).
    hinted: bool,
}

/// Parses what follows `--render-calibration-card`: the card, then an optional output path
/// (`-` is standard output), `--font <path>` and `--hinted`, in any order.
fn parse_card_args(args: &[String]) -> Result<CardArgs, String> {
    let mut rest = args.iter();
    let id = rest
        .next()
        .ok_or("--render-calibration-card needs a card: A, B, C or D")?;
    let card =
        Card::parse(id).ok_or_else(|| format!("no calibration card {id:?}: use A, B, C or D"))?;
    let (mut output, mut font, mut hinted) = (None, None, false);
    while let Some(arg) = rest.next() {
        if arg == "--hinted" {
            hinted = true;
        } else if arg == "--font" {
            let path = rest.next().ok_or("--font needs a path")?;
            if font.replace(PathBuf::from(path)).is_some() {
                return Err("--font given twice".to_owned());
            }
        } else if arg.starts_with("--") {
            return Err(format!("unknown option {arg:?}"));
        } else if output.replace(arg.clone()).is_some() {
            return Err(format!("more than one output path ({arg:?})"));
        }
    }
    Ok(CardArgs {
        card,
        output: output.filter(|o| o != "-").map(PathBuf::from),
        font,
        hinted,
    })
}

/// `--render-calibration-card`: renders the card and writes it as a PNG.
fn calibration_card_command(args: &[String]) -> Result<(), String> {
    let CardArgs {
        card,
        output,
        font,
        hinted,
    } = parse_card_args(args)?;
    if output.is_none() && std::io::stdout().is_terminal() {
        return Err("refusing to write a PNG to a terminal: give an output path".to_owned());
    }
    let mut fonts = sample_font_engine(CARD_BASE_SIZE).0;
    if let Some(path) = &font {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        fonts
            .load_font_bytes(0, &bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    if hinted {
        fonts.set_hinting(wolf_render::Hinting::Embedded);
    }
    if fonts.loaded_slots().is_empty() {
        eprintln!("warning: no vector font loaded: the 8x8 bitmap font draws the card");
    }
    let uncovered = fonts.uncovered_chars(&card.lines().join("\n"));
    if !uncovered.is_empty() {
        eprintln!("warning: no loaded font has {uncovered:?}; the fallback draws them");
    }
    let frame = render_card(card, &mut fonts)?;
    let image = image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba_bytes())
        .ok_or("the frame does not fit its size")?;
    match output {
        Some(path) => {
            png_out::save_png(&path, &image)?;
            eprintln!(
                "card {card:?}: {}x{} -> {}",
                frame.width,
                frame.height,
                path.display()
            );
        }
        None => {
            let mut png = Vec::new();
            image::ImageEncoder::write_image(
                image::codecs::png::PngEncoder::new(&mut png),
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|error| error.to_string())?;
            std::io::stdout()
                .write_all(&png)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// `card` drawn in the message window over a black [`CARD_SCREEN`], with the fonts as they
/// are (the caller sets the base size and loads the faces). Fails when a card line wraps or
/// is cut, which would shift every line below it against the authentic capture.
/// Gives the engine the line pitch of the native captures (see [`CARD_MESSAGE_SPACING`]).
fn set_card_line_pitch(fonts: &mut FontEngine) {
    fonts.set_line_spacing(LineSpacing::GameDat {
        tile: CARD_TILE_SIZE,
        legacy: false,
    });
    fonts.set_message_spacing(CARD_MESSAGE_SPACING);
}

fn render_card(card: Card, fonts: &mut FontEngine) -> Result<FrameBuffer, String> {
    let lines = card.lines();
    let text = expand(&lines.join("\n"), |_, _| None);
    set_card_line_pitch(fonts);
    fonts.set_thickness_variable(CARD_DEFAULT_THICKNESS);
    let layout = DialogLayout::anchored(
        fonts,
        CARD_SCREEN,
        &text,
        |_| None,
        (CARD_SCALE, CARD_ORIGIN),
    )
    .ok_or("the card does not fit the screen")?;
    // The message window breaks only on explicit newlines, so a line too wide for the window is
    // not wrapped any more: it is laid out wider than the window instead.
    if layout.lines.len() != lines.len() || layout.text.width > CARD_WRAP_WIDTH {
        return Err(format!(
            "card {card:?} lays out as {} lines for {} authored, {}px wide (wrapped or cut): the \
             font is too wide for the {}px window, give a narrower one with --font",
            layout.lines.len(),
            lines.len(),
            layout.text.width,
            CARD_WRAP_WIDTH
        ));
    }
    let Some(steps) = card.thickness_per_line() else {
        return Ok(draw_card(card, fonts, &text));
    };
    // One pass per thickness with every other line blank (a blank line keeps its height, so
    // the layout does not move), the passes laid over each other.
    let mut frame = FrameBuffer::new(CARD_SCREEN.0, CARD_SCREEN.1);
    frame.clear(card_canvas(card));
    for (line, &thickness) in steps.iter().enumerate() {
        let only: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(n, text)| {
                if n == line {
                    text.clone()
                } else {
                    " ".to_owned()
                }
            })
            .collect();
        fonts.set_thickness_variable(thickness);
        let pass = draw_card(card, fonts, &expand(&only.join("\n"), |_, _| None));
        for y in 0..CARD_SCREEN.1 {
            for x in 0..CARD_SCREEN.0 {
                if let Some(pixel) = pass.get_pixel(x, y).filter(|&p| p != card_canvas(card)) {
                    frame.set_pixel(
                        i32::try_from(x).unwrap_or(0),
                        i32::try_from(y).unwrap_or(0),
                        pixel,
                    );
                }
            }
        }
    }
    fonts.set_thickness_variable(CARD_DEFAULT_THICKNESS);
    Ok(frame)
}

/// What `card` is drawn over: black, except card D's neutral grey, over which both the white
/// glyphs and the default black borders and shadows differ from the canvas by the same 0.5 of
/// luma (on black a black border would be invisible and could not be measured).
fn card_canvas(card: Card) -> Color {
    match card {
        Card::D => Color::rgba(128, 128, 128, 255),
        Card::A | Card::B | Card::C => Color::rgba(0, 0, 0, 255),
    }
}

/// `text` of `card` in its message window over the card's canvas on a [`CARD_SCREEN`].
fn draw_card(card: Card, fonts: &FontEngine, text: &ExpandedText) -> FrameBuffer {
    let mut frame = FrameBuffer::new(CARD_SCREEN.0, CARD_SCREEN.1);
    frame.clear(card_canvas(card));
    let skin = WindowSkin::default();
    let images = InlineImages::new();
    render_message(
        &mut frame,
        text,
        (None, CARD_ORIGIN),
        None,
        WindowStyle {
            skin: &skin,
            images: &images,
            fonts,
            scale: CARD_SCALE,
        },
    );
    frame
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
        let files: Arc<dyn GameFiles> = Arc::new(DirFiles(self.data_dir.clone()));
        let mut host = EngineHost::new(AssetLoader::load_from(Some(files)));
        host.set_audio(Box::new(self.audio.clone()));
        host.set_game_folder(Rc::clone(&self.speech));
        load_game_fonts(&mut host, Some(&self.data_dir));

        host.use_high_res_ui();
        host
    }
}

fn audit_game(data_dir: &Path) -> bool {
    if !data_dir.is_dir() {
        eprintln!("data folder {} not found", data_dir.display());
        return false;
    }
    let files: Arc<dyn GameFiles> = Arc::new(DirFiles(data_dir.to_path_buf()));
    if let Err(why) = game_data::require_complete(&AssetLoader::load_from(Some(files)), data_dir) {
        eprintln!("{why}");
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

        let skipped: Vec<String> = host.skipped()[self.seen.skipped..]
            .iter()
            .map(|c| host.describe(c))
            .collect();
        self.seen.skipped = host.skipped().len();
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

#[cfg(test)]
mod card_tests {
    use super::*;
    use wolf_core::text_codes::{FormatCode, TextSpan};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&a| a.to_owned()).collect()
    }

    /// An engine drawing the 8 x 8 bitmap font at base size 8, on which every card fits.
    fn bitmap_engine() -> FontEngine {
        FontEngine::new().with_base_size(8)
    }

    /// The rows of `frame` with a pixel other than its canvas (the first pixel's).
    fn inked_rows(frame: &FrameBuffer) -> Vec<u32> {
        let canvas = frame.get_pixel(0, 0);
        (0..frame.height)
            .filter(|&y| (0..frame.width).any(|x| frame.get_pixel(x, y) != canvas))
            .collect()
    }

    #[test]
    fn the_card_arguments_are_a_card_an_output_and_a_font_in_either_order() {
        let parsed = parse_card_args(&args(&["B", "out.png", "--font", "f.ttf"])).unwrap();
        assert_eq!(
            parsed,
            CardArgs {
                card: Card::B,
                output: Some(PathBuf::from("out.png")),
                font: Some(PathBuf::from("f.ttf")),
                hinted: false,
            }
        );
        assert!(parse_card_args(&args(&["A", "--hinted"])).unwrap().hinted);
        let parsed = parse_card_args(&args(&["d", "--font", "f.ttf", "out.png"])).unwrap();
        assert_eq!(
            (parsed.card, parsed.output),
            (Card::D, Some("out.png".into()))
        );
        // No output path, or `-`, is standard output.
        assert_eq!(parse_card_args(&args(&["A"])).unwrap().output, None);
        assert_eq!(parse_card_args(&args(&["A", "-"])).unwrap().output, None);
    }

    #[test]
    fn bad_card_arguments_are_refused_with_a_reason() {
        for bad in [
            args(&[]),
            args(&["E"]),
            args(&["AB"]),
            args(&["A", "--fnt", "x"]),
            args(&["A", "--font"]),
            args(&["A", "--font", "x", "--font", "y"]),
            args(&["A", "one.png", "two.png"]),
        ] {
            assert!(parse_card_args(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_cards_carry_the_specified_texts() {
        let a = Card::A.lines();
        assert_eq!(a.len(), 2);
        assert!(a.iter().all(|l| l.starts_with('|') && l.ends_with('|')));
        let b = Card::B.lines();
        assert_eq!(b.len(), 10);
        assert_eq!(b[0], "Line 1: Thickness 1 (Font Weight 100)");
        assert_eq!(b[9], "Line 10: Thickness 10 (Font Weight 1000)");
        assert_eq!(Card::B.thickness_per_line(), Some((1..=10).collect()));
        let c = Card::C.lines();
        assert_eq!(c.len(), 4);
        // Each override sits on the line whose break below it changes.
        assert!(!c[0].contains("\\space") && !c[3].contains("\\space"));
        assert!(c[1].starts_with("\\space[4]") && c[2].starts_with("\\space[8]"));
        let d = Card::D.lines().join("\n");
        for code in [
            "\\cE[1]\\wE[1]",
            "\\cE[2]\\wE[3]",
            "\\cE[3]\\wE[5]",
            "\\NNormal",
            "\\sh+",
            "\\cS[1]",
        ] {
            assert!(d.contains(code), "{code}");
        }
        for card in [Card::A, Card::C, Card::D] {
            assert_eq!(card.thickness_per_line(), None);
        }
    }

    #[test]
    fn every_card_renders_ink_over_its_canvas() {
        for card in [Card::A, Card::B, Card::C, Card::D] {
            let frame = render_card(card, &mut bitmap_engine()).unwrap();
            assert_eq!((frame.width, frame.height), CARD_SCREEN, "{card:?}");
            assert_eq!(frame.get_pixel(0, 0), Some(card_canvas(card)), "{card:?}");
            assert!(!inked_rows(&frame).is_empty(), "{card:?} drew nothing");
        }
    }

    #[test]
    fn the_card_text_starts_where_the_message_origin_says() {
        let frame = render_card(Card::A, &mut bitmap_engine()).unwrap();
        // The origin's y 20, with no inset.
        let first = *inked_rows(&frame).first().unwrap();
        assert!((20..=28).contains(&first), "first ink row {first}");
    }

    #[test]
    fn card_b_is_the_ten_lines_drawn_at_once_while_the_thickness_has_no_effect() {
        let mut fonts = bitmap_engine();
        set_card_line_pitch(&mut fonts);
        let whole = draw_card(
            Card::B,
            &fonts,
            &expand(&Card::B.lines().join("\n"), |_, _| None),
        );
        assert_eq!(render_card(Card::B, &mut fonts).unwrap(), whole);
    }

    #[test]
    fn card_d_is_drawn_over_neutral_grey_and_the_others_over_black() {
        assert_eq!(card_canvas(Card::D), Color::rgba(128, 128, 128, 255));
        for card in [Card::A, Card::B, Card::C] {
            assert_eq!(card_canvas(card), Color::rgba(0, 0, 0, 255), "{card:?}");
        }
    }

    #[test]
    fn card_d_line_two_starts_with_the_normal_text_reset_line_one_leaves_on() {
        let mut fonts = bitmap_engine();
        set_card_line_pitch(&mut fonts);
        let text = expand(&Card::D.lines().join("\n"), |_, _| None);
        let layout = DialogLayout::anchored(
            &fonts,
            CARD_SCREEN,
            &text,
            |_| None,
            (CARD_SCALE, CARD_ORIGIN),
        )
        .unwrap();
        // A bordered glyph sits its border below its line's top.
        let line_top =
            |g: &wolf_render::text_layout::PlacedGlyph| g.y - i32::from(g.style.border_width);
        let rows: Vec<i32> = {
            let mut rows: Vec<i32> = layout.text.glyphs.iter().map(line_top).collect();
            rows.dedup();
            rows
        };
        let second: Vec<_> = layout
            .text
            .glyphs
            .iter()
            .filter(|g| line_top(g) == rows[1])
            .collect();
        // Line 1 ends inside `\wE[5]`; line 2 is `\N` (outline off) from its first glyph, so
        // none of it has a border, and the shadow is on from `\sh+` only: system variable 21 is
        // 0 by default, so nothing before `\sh+` has one.
        assert_eq!(
            text.lines[1].spans.first(),
            Some(&TextSpan::Format(FormatCode::Border(false)))
        );
        let first: Vec<_> = layout
            .text
            .glyphs
            .iter()
            .filter(|g| line_top(g) == rows[0])
            .collect();
        assert_eq!(first.last().unwrap().style.border_width, 5);
        assert!(second.iter().all(|g| g.style.border_width == 0));
        let at = |needle: char, nth: usize| {
            second
                .iter()
                .filter(|g| g.c == needle)
                .nth(nth)
                .copied()
                .unwrap()
        };
        for glyph in &second[..second.iter().position(|g| g.c == 'S').unwrap()] {
            assert!(!glyph.style.shadow, "{} before \\sh+", glyph.c);
            assert_eq!(glyph.style.border_width, 0);
        }
        assert!(
            !first.iter().any(|g| g.style.shadow),
            "line 1 has no shadow"
        );
        assert!(at('S', 0).style.shadow && at('S', 1).style.shadow);
        assert_eq!(at('S', 1).style.shadow_color, 1, "\\cS[1]");
    }

    #[test]
    fn card_d_borders_and_glyphs_both_differ_from_its_canvas() {
        let frame = render_card(Card::D, &mut bitmap_engine()).unwrap();
        let canvas = card_canvas(Card::D);
        let pixels: Vec<Color> = (0..frame.height)
            .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
            .filter_map(|(x, y)| frame.get_pixel(x, y))
            .collect();
        // Light glyph faces, and the default black borders and shadows, each as far from the
        // grey as the other.
        assert!(
            pixels.iter().any(|p| p.r > canvas.r),
            "no face lighter than the canvas"
        );
        assert!(
            pixels.iter().any(|p| p.r < canvas.r),
            "no border darker than the canvas"
        );
    }

    /// The pitch from each line of `card` to the next, in the message window on the 8-pixel
    /// font.
    fn line_pitches(card: Card) -> Vec<i32> {
        let mut fonts = bitmap_engine();
        set_card_line_pitch(&mut fonts);
        let text = expand(&card.lines().join("\n"), |_, _| None);
        let layout = DialogLayout::anchored(
            &fonts,
            CARD_SCREEN,
            &text,
            |_| None,
            (CARD_SCALE, CARD_ORIGIN),
        )
        .unwrap();
        let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
        rows.dedup();
        rows.windows(2).map(|w| w[1] - w[0]).collect()
    }

    #[test]
    fn card_c_has_three_distinct_measurable_line_pitches() {
        // The Game.dat gap of 6 under an 8 pixel line, then `\space[4]` and `\space[8]` below.
        assert_eq!(line_pitches(Card::C), vec![14, 12, 16]);
    }

    #[test]
    fn the_cards_are_laid_out_at_the_native_22_pixel_pitch_on_the_16_pixel_font() {
        let mut fonts = FontEngine::new().with_base_size(CARD_BASE_SIZE);
        set_card_line_pitch(&mut fonts);
        let text = expand("ab\ncd\nef", |_, _| None);
        let layout = DialogLayout::anchored(
            &fonts,
            CARD_SCREEN,
            &text,
            |_| None,
            (CARD_SCALE, CARD_ORIGIN),
        )
        .unwrap();
        let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
        rows.dedup();
        let pitches: Vec<i32> = rows.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(pitches, vec![22, 22]);
    }

    #[test]
    fn a_card_that_wraps_is_refused() {
        // The bitmap font at 16 pixels is 16 wide per character: card A's first line is 864.
        let mut fonts = FontEngine::new().with_base_size(CARD_BASE_SIZE);
        let error = render_card(Card::A, &mut fonts).unwrap_err();
        assert!(error.contains("wrapped or cut"), "{error}");
    }
}
