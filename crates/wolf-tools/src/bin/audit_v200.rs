//! The v2 game v2.08 headless walkthrough and visual golden audit.
//!
//! ```text
//! cargo run -p wolf-tools --bin audit_v200 -- [--data-dir DIR]
//!     [--save-renders [DIR]] [--compare-goldens [DIR]]
//! ```
//!
//! Boots the game from its `Data` folder, plays five checkpoints (title
//! screen, prologue skip into the nursery, the bookshelf, the door to the
//! east hallway, the crow cutscene) and checks the scene invariants at each:
//! no skipped opcode, no missing picture or inline image, no muted or
//! pitchless sound, no event hung on a route wait. Every checkpoint's frame
//! is written to the renders folder and, where a golden screenshot of the
//! native `Game.exe` sits in the goldens folder, diffed against it pixel by
//! pixel. Exits with 1 if any check fails.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use wolf_core::picture::PictureSource;
use wolf_core::{Direction, EventScope, InputSnapshot, RecordingAudio};
use wolf_host::library::load_game_fonts;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_render::FrameBuffer;
use wolf_render::sprite::sheet_columns;

use wolf_tools::game_data;
use wolf_tools::golden_support::{
    Verdict, frame_image, native_runs, save_image, score, use_golden_host,
};

const DEFAULT_DATA_DIR: &str = ".targets/v200/Data";
const DEFAULT_RENDERS: &str = ".targets/v200/renders/actual";
const DEFAULT_GOLDENS: &str = ".targets/v200/goldens";
const DEFAULT_DIFFS: &str = ".targets/v200/renders/diff";

/// The room-name label of map 4: its picture, the flag Common Event 76 runs while it is 1, and
/// the ticks after the first step of a tap walk it may take to end (20 frames of erasing).
const ROOM_NAME_PICTURE: i32 = 550;
const ROOM_NAME_FLAG: i32 = 2_900_037;
const LABEL_END_TICKS: u32 = 40;
/// Where the tap walk goes: east along row 7 of the hallway.
const TAP_WALK_GOAL: (i32, i32) = (11, 7);

/// East Hallway's left chandelier in the 640 x 480 frame, `(x, y, width, height)`, and what a
/// pixel there may differ from the golden by (any channel) before it counts as off.
const CHANDELIER: (u32, u32, u32, u32) = (110, 165, 70, 70);
const CHANDELIER_TOLERANCE: u8 = 8;
/// The most pixels of [`CHANDELIER`] that may be off.
const CHANDELIER_MAX_OFF: u32 = 25;

/// The pixels of `(x, y, width, height)` where `actual` and `golden` differ by more than
/// `tolerance` in any channel.
fn pixels_off(
    actual: &image::RgbaImage,
    golden: &image::RgbaImage,
    (x, y, width, height): (u32, u32, u32, u32),
    tolerance: u8,
) -> u32 {
    let mut off = 0;
    for py in y..y + height {
        for px in x..x + width {
            let (a, g) = (actual.get_pixel(px, py), golden.get_pixel(px, py));
            if a.0.iter().zip(g.0).any(|(a, g)| a.abs_diff(g) > tolerance) {
                off += 1;
            }
        }
    }
    off
}

/// Ticks into the title the dust is measured at: the golden was captured
/// about six seconds in, and the dust (Fog layer, system variables 61 to
/// 65) loads on the title's first ticks and fades in with the screen.
const TITLE_DUST_TICKS: u32 = 360;
/// The title's text and menu, which the dust count leaves out.
const TITLE_UI: [(u32, u32, u32, u32); 3] =
    [(0, 0, 300, 70), (260, 370, 100, 90), (0, 455, 100, 25)];
/// A pixel this bright (its largest channel) counts as dust.
const DUST_LEVEL: u8 = 100;
/// The dust count may differ from the golden's by this much (its positions
/// follow the scroll phase, its count hardly moves), and its mean
/// brightness by this many levels.
const DUST_COUNT_TOLERANCE: f64 = 0.2;
const DUST_BRIGHTNESS_TOLERANCE: f64 = 10.0;

/// The bright dust pixels of a title frame, outside its text and menu:
/// how many and their mean brightness.
fn dust_stats(frame: &image::RgbaImage) -> (u32, f64) {
    let (mut count, mut sum) = (0_u32, 0_u64);
    for (x, y, pixel) in frame.enumerate_pixels() {
        let in_ui = TITLE_UI
            .iter()
            .any(|&(ux, uy, w, h)| (ux..ux + w).contains(&x) && (uy..uy + h).contains(&y));
        let level = pixel.0[..3].iter().copied().max().unwrap_or(0);
        if !in_ui && level > DUST_LEVEL {
            count += 1;
            sum += u64::from(level);
        }
    }
    (
        count,
        if count == 0 {
            0.0
        } else {
            sum as f64 / f64::from(count)
        },
    )
}

/// The screen the v2 game runs at (`Game.dat` tile size 32).
const SCREEN: (u32, u32) = (640, 480);
/// The title BGM, as the title's Command 140 plays it.
const TITLE_BGM: &str = "BGM/[HMIX]思い出.ogg";
const TITLE_BGM_VOLUME: f32 = 1.0;
const TITLE_BGM_PITCH: f32 = 0.8;
/// The sound map 3's door (Event 9) requests with Variable 0 at 4: the
/// close-door effect, delayed 20 frames, so it plays on Map 4. (`ドア開`
/// sits in the branch for Variable 0 at 3.)
const DOOR_SE: &str = "SE/[音人]ドア閉.ogg";
/// The text the gem's drop shows (map 3 Event 5, behind the shelf's title).
const GEM_TEXT: &str = "Something fell out!";
/// The shelf (Event 5) and the self variable that marks it as searched.
const SHELF_EVENT: u32 = 5;
const SHELF_FLAG: usize = 1;
/// The gem's sound effect.
const GEM_SE: &str = "SE/[音人]ガラス瓶(コロコロ).ogg";
/// East Hallway's save crow, Event 16: its page follows its self variable 0.
const CROW_EVENT: u32 = 16;
/// East Hallway's trigger for the first-visit cutscene (`★イベント`), gated
/// on system variable 48 (the prologue was viewed) being 0.
const CUTSCENE_EVENT: u32 = 1;
/// East Hallway's footprint events, and the chandeliers.
const FOOTPRINT_EVENTS: std::ops::RangeInclusive<u32> = 9..=15;
const CHANDELIER_EVENTS: [u32; 2] = [19, 20];
/// The chandelier sheet is 288 x 256: three 96 px frames, not six of 48.
const CHANDELIER_FRAME_WIDTH: u32 = 96;
/// The bookshelf's message picture, and the text the shelf shows on it.
const BOOKSHELF_PICTURE: i32 = 99101;
const BOOKSHELF_TEXT: &str = "The Red-Eyed Stranger";
/// East Hallway's blood footprints are tied to this map-event-self cell
/// (`VarRef::MapEventSelf`, the self variable `1_000_160`).
const FOOTPRINT_VARIABLE: i32 = 1_000_160;

/// Ticks an event may run before it counts as hung.
const EVENT_TICK_LIMIT: u32 = 6000;
/// Ticks a single tile step may take before the hero counts as stuck.
const STEP_TICK_LIMIT: u32 = 60;

type Step<T = ()> = Result<T, String>;

struct Options {
    data_dir: PathBuf,
    save_renders: Option<PathBuf>,
    compare_goldens: Option<PathBuf>,
}

/// `--flag [value]`: the value is optional, a following flag is not one.
fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        data_dir: PathBuf::from(DEFAULT_DATA_DIR),
        save_renders: Some(PathBuf::from(DEFAULT_RENDERS)),
        compare_goldens: Some(PathBuf::from(DEFAULT_GOLDENS)),
    };
    let mut args = args.iter().peekable();
    while let Some(flag) = args.next() {
        let value = args
            .next_if(|next| !next.starts_with("--"))
            .map(PathBuf::from);
        match flag.as_str() {
            "--data-dir" => {
                options.data_dir = value.ok_or("--data-dir needs a directory")?;
            }
            "--save-renders" => {
                options.save_renders = Some(value.unwrap_or_else(|| DEFAULT_RENDERS.into()));
            }
            "--compare-goldens" => {
                options.compare_goldens = Some(value.unwrap_or_else(|| DEFAULT_GOLDENS.into()));
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_options(&args) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    if !options.data_dir.is_dir() {
        eprintln!("data folder {} not found", options.data_dir.display());
        return ExitCode::from(2);
    }
    let game = AssetLoader::load_from(Some(open_dir_files(&options.data_dir)));
    if let Err(why) = game_data::require_complete(&game, &options.data_dir) {
        eprintln!("{why}");
        return ExitCode::from(2);
    }
    let started = std::time::Instant::now();
    let mut audit = Audit::new(options);
    if let Err(why) = audit.walkthrough() {
        audit.fail("walkthrough", why);
    }
    audit.print(started.elapsed());
    if audit.failures() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// What an event showed and ran while it was dismissed.
#[derive(Default)]
struct Played {
    messages: Vec<String>,
    routes: BTreeSet<u32>,
}

struct Row {
    name: String,
    ok: bool,
    detail: String,
}

/// The host being walked, the recorders and the findings.
struct Audit {
    options: Options,
    host: EngineHost,
    audio: RecordingAudio,
    rows: Vec<Row>,
    /// Sounds, skipped opcodes and missing assets already reported, so one
    /// fault is not reported again at every later checkpoint.
    seen: Seen,
}

#[derive(Default)]
struct Seen {
    sounds: usize,
    skipped: usize,
    pictures: usize,
    images: usize,
}

impl Audit {
    fn new(options: Options) -> Self {
        let audio = RecordingAudio::new();
        let files = open_dir_files(&options.data_dir);
        let mut host = EngineHost::new(AssetLoader::load_from(Some(Arc::clone(&files))));
        host.set_audio(Box::new(audio.clone()));
        use_golden_host(&mut host);
        load_game_fonts(&mut host, Some(&options.data_dir));
        host.use_high_res_ui();
        Self {
            options,
            host,
            audio,
            rows: Vec::new(),
            seen: Seen::default(),
        }
    }

    fn failures(&self) -> usize {
        self.rows.iter().filter(|row| !row.ok).count()
    }

    fn check(&mut self, name: impl Into<String>, ok: bool, detail: impl Into<String>) {
        self.rows.push(Row {
            name: name.into(),
            ok,
            detail: detail.into(),
        });
    }

    fn fail(&mut self, name: impl Into<String>, detail: impl Into<String>) {
        self.check(name, false, detail);
    }

    fn print(&self, elapsed: std::time::Duration) {
        println!("\n=== Fixture Game audit summary ===");
        for row in &self.rows {
            let mark = if row.ok { "PASS" } else { "FAIL" };
            println!("[{mark}] {:<46} {}", row.name, row.detail);
        }
        println!(
            "\n{} check(s), {} failed ({elapsed:.1?})",
            self.rows.len(),
            self.failures()
        );
    }

    // -----------------------------------------------------------------------
    // The walkthrough
    // -----------------------------------------------------------------------

    fn walkthrough(&mut self) -> Step {
        self.title_screen()?;
        self.nursery_entry()?;
        self.bookshelf()?;
        self.east_hallway_door()?;
        self.crow_cutscene()
    }

    /// Checkpoint 1: the title offers its three choices over the title BGM.
    fn title_screen(&mut self) -> Step {
        let name = "01_title_screen";
        self.run_until(600, "the title's choices", |host| {
            host.events.interpreter.choices().is_some()
        })?;
        let options = self.choice_options()?;
        self.check(
            "01 title: choices",
            options == ["NEW GAME", "CONTINUE", "GALLERY"],
            format!("{options:?}"),
        );
        let bgm = self.audio.log().bgm;
        let bgm_ok = bgm.as_ref().is_some_and(|bgm| {
            bgm.file == TITLE_BGM
                && (bgm.volume - TITLE_BGM_VOLUME).abs() < 1e-3
                && (bgm.pitch - TITLE_BGM_PITCH).abs() < 1e-3
        });
        self.check(
            "01 title: BGM",
            bgm_ok,
            bgm.map_or_else(|| "none".to_owned(), |b| format!("{b:?}")),
        );
        self.checkpoint(name)?;
        self.title_dust()
    }

    /// The title's dust (the Fog layer) as the native golden shows it: the
    /// frame the audit grabs is the title's first, before the dust is
    /// loaded, so a second game is run to the golden's own moment. The
    /// positions follow the scroll phase, so the count and the brightness
    /// are compared, not the pixels.
    fn title_dust(&mut self) -> Step {
        let Some(goldens) = self.options.compare_goldens.clone() else {
            return Ok(());
        };
        let path = goldens.join("01_title_screen.png");
        if !path.is_file() {
            return Ok(());
        }
        let golden = image::open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .to_rgba8();
        let files = open_dir_files(&self.options.data_dir);
        let mut host = EngineHost::new(AssetLoader::load_from(Some(files)));
        use_golden_host(&mut host);
        load_game_fonts(&mut host, Some(&self.options.data_dir));
        host.use_high_res_ui();
        for _ in 0..TITLE_DUST_TICKS {
            host.step();
        }
        host.render();
        let (want_count, want_level) = dust_stats(&golden);
        let (count, level) = dust_stats(&frame_image(host.presentation()));
        let close = (f64::from(count) - f64::from(want_count)).abs()
            <= DUST_COUNT_TOLERANCE * f64::from(want_count)
            && (level - want_level).abs() <= DUST_BRIGHTNESS_TOLERANCE;
        self.check(
            "01 title: dust matches golden",
            want_count > 0 && close,
            format!("{count} px at {level:.1} (golden {want_count} px at {want_level:.1})"),
        );
        Ok(())
    }

    /// Checkpoint 2: NEW GAME, skip the prologue, arrive in the nursery.
    fn nursery_entry(&mut self) -> Step {
        let name = "02_nursery_entry";
        // CE 37 sets system variable 7, so the title opens on CONTINUE (as in
        // the native game): one Up reaches NEW GAME.
        let opened_on = self.host.events.interpreter.choices().map(|p| p.cursor);
        self.check(
            "02 title: cursor opens on CONTINUE",
            opened_on == Some(1),
            format!("{opened_on:?}"),
        );
        tap(&mut self.host, held(Direction::Up));
        let moved_to = self.host.events.interpreter.choices().map(|p| p.cursor);
        self.check(
            "02 title: Up reaches NEW GAME",
            moved_to == Some(0),
            format!("{moved_to:?}"),
        );
        tap(&mut self.host, action());
        self.run_until(600, "the prologue prompt", |host| {
            host.events
                .interpreter
                .choices()
                .is_some_and(|prompt| prompt.options.len() == 2)
        })?;
        let options = self.choice_options()?;
        self.check(
            "02 prologue: choices",
            options == ["View the prologue", "Skip prologue"],
            format!("{options:?}"),
        );
        tap(&mut self.host, down());
        tap(&mut self.host, action());

        // The content warning (CE 88) waits on confirm until the transfer.
        for tick in 0..5000 {
            if self.host.events.message().is_some() {
                type_out(&mut self.host)?;
                tap(&mut self.host, action());
            } else if tick % 20 == 0 {
                tap(&mut self.host, action());
            } else {
                self.host.step();
            }
            if self.host.events.map_id == 3 {
                break;
            }
        }
        self.settle_idle("the nursery entry")?;
        // The native capture was taken a few seconds in, with Snowball
        // (Event 12) in the inhaling pose of its breathing cycle: step on to
        // the same pose.
        self.run_until(NURSERY_BREATH_LIMIT, "Snowball's breath", |host| {
            host.events
                .actors
                .iter()
                .find(|actor| actor.event_id == Some(SNOWBALL))
                .is_some_and(|actor| actor.sheet_column() == 2)
        })?;
        let at = self.hero();
        self.check(
            "02 nursery: Map 3 (9, 9)",
            at == (3, 9, 9),
            format!("{at:?}"),
        );
        self.checkpoint(name)
    }

    /// Checkpoint 3: the bookshelf's text and the gem's drop.
    fn bookshelf(&mut self) -> Step {
        let name = "03_bookshelf_message";
        // The snowball (Event 12) stands solid on (6, 9), so the shelf is
        // reached along row 7: up to (9, 7), west to (6, 7), then turn north.
        self.walk(Direction::Up, 2)?;
        self.walk(Direction::Left, 3)?;
        self.face(Direction::Up)?;
        let at = (self.hero(), self.host.player.facing);
        self.check(
            "03 bookshelf: (6, 7) facing north",
            at == ((3, 6, 7), Direction::Up),
            format!("{at:?}"),
        );
        // Skipping the prologue marks the shelf as searched already (Event
        // 5's self variable 1 reads 1 on arrival), which bypasses the
        // gem. Clearing it makes the shelf's first-search path run.
        let marked = self
            .host
            .events
            .world
            .variables
            .self_vars
            .entry((3, SHELF_EVENT))
            .or_default();
        let was = std::mem::replace(&mut marked[SHELF_FLAG], 0);
        self.check(
            "03 bookshelf: first-search flag",
            was == 1,
            format!("self variable {SHELF_FLAG} of Event {SHELF_EVENT} was {was}, cleared"),
        );
        let sounds = self.audio.log().sounds.len();
        tap(&mut self.host, action());
        self.check("03 bookshelf: Event 5 runs", self.host.events.is_busy(), "");

        // The shelf shows the book's title on text picture 99101 and waits
        // for the confirm key.
        self.run_until(EVENT_TICK_LIMIT, "the bookshelf text", |host| {
            host.events.world.pictures.get(BOOKSHELF_PICTURE).is_some()
        })
        .map_err(|why| self.hung(why))?;
        let shown = self.picture_text(BOOKSHELF_PICTURE);
        self.check(
            format!("03 bookshelf: picture {BOOKSHELF_PICTURE}"),
            shown.as_deref().is_some_and(|t| t.contains(BOOKSHELF_TEXT)),
            format!("{shown:?}"),
        );
        self.checkpoint(name)?;

        // Confirming runs the rest of Event 5: the gem (Event 14) rolls out
        // on forced routes, each followed by a Command 202 that must return.
        let played = self.dismiss_event("the bookshelf dialogue")?;
        self.check(
            "03 bookshelf: gem drop",
            played.messages.iter().any(|m| m.contains(GEM_TEXT)),
            format!("{:?}", played.messages),
        );
        let gem_se = self.audio.log().sounds[sounds..]
            .iter()
            .any(|se| se.file == GEM_SE && se.volume > 0.0 && se.pitch > 0.0);
        self.check("03 bookshelf: gem SE audible", gem_se, GEM_SE);
        let routes = self.running_routes();
        self.check(
            "03 bookshelf: no route left running",
            routes.is_empty(),
            format!("{routes:?}"),
        );
        Ok(())
    }

    /// Checkpoint 4: along the corridor and through the door to Map 4.
    fn east_hallway_door(&mut self) -> Step {
        let name = "04_east_hallway";
        self.walk(Direction::Right, 3)?;
        self.walk(Direction::Down, 5)?;
        let at = self.hero();
        self.check("04 door: (9, 12)", at == (3, 9, 12), format!("{at:?}"));
        // Stepping into the door at (9, 13) is Player Touch.
        let before = self.audio.log().sounds.len();
        self.walk(Direction::Down, 1)?;
        self.run_until(EVENT_TICK_LIMIT, "the transfer to Map 4", |host| {
            host.events.map_id == 4
        })
        .map_err(|why| self.hung(why))?;
        self.settle_idle("the transfer")?;
        let at = self.hero();
        self.check(
            "04 door: Map 4 (14, 7)",
            at == (4, 14, 7),
            format!("{at:?}"),
        );
        // The effect is delayed 20 frames: it plays after the transfer.
        for _ in 0..30 {
            self.host.step();
        }
        let door = self.audio.log().sounds[before..]
            .iter()
            .find(|se| se.file == DOOR_SE)
            .map(|se| (se.volume, se.pitch));
        self.check(
            "04 door: SE requested",
            door.is_some_and(|(volume, pitch)| volume > 0.0 && pitch > 0.0),
            format!("{DOOR_SE} {door:?}"),
        );
        self.checkpoint(name)
    }

    /// Checkpoint 5: the East Hallway after the prologue skip. Event 23
    /// (autorun while system variable 48 is 1) has set the crow's page
    /// through `VarRef::MapEventSelf`, and the first-visit cutscene
    /// (Event 1, gated on that variable being 0) stays dormant.
    fn crow_cutscene(&mut self) -> Step {
        let name = "05_crow_cutscene";
        let crow = self.map_event_self(CROW_EVENT, FOOTPRINT_VARIABLE);
        self.check(
            "05 crow: Event 16 self variable 0",
            crow == 2,
            format!("VarRef::MapEventSelf {FOOTPRINT_VARIABLE} = {crow}"),
        );
        let page = self.event_page(CROW_EVENT);
        self.check(
            "05 crow: Event 16 page",
            page == Some(1),
            format!("{page:?}"),
        );
        let dormant = self.event_page(CUTSCENE_EVENT);
        self.check(
            "05 crow: Event 1 dormant (prologue skipped)",
            dormant.is_none(),
            format!("{dormant:?}"),
        );
        let footprints = FOOTPRINT_EVENTS
            .filter(|&id| self.event_page(id).is_some())
            .count();
        self.check(
            "05 crow: blood footprints shown",
            footprints == FOOTPRINT_EVENTS.count(),
            format!("{footprints} of {}", FOOTPRINT_EVENTS.count()),
        );
        let widths = self.chandelier_frame_widths();
        self.check(
            "05 crow: chandelier 3 columns",
            !widths.is_empty() && widths.iter().all(|&w| w == CHANDELIER_FRAME_WIDTH),
            format!("frame widths {widths:?}"),
        );

        // West along row 7 past Event 1's column (7): nothing may start
        // there; the room-name touch at (6, 7) runs and ends.
        self.walk(Direction::Left, 7)?;
        let busy = self.host.events.is_busy();
        self.check("05 crow: nothing starts at x = 7", !busy, "");
        self.walk(Direction::Left, 1)?;
        self.dismiss_event("the room name")?;
        self.checkpoint(name)?;
        self.room_name_ends_by_tap_walk()
    }

    /// The room-name label (Common Event 76, picture 550, flag 2900037) waits for a held
    /// direction key, which a player on the keys always gives with the first step. A tap walk
    /// gives the same step through the host's key feed, so the label must end within
    /// [`LABEL_END_TICKS`] ticks of the first step.
    fn room_name_ends_by_tap_walk(&mut self) -> Step {
        let flag = |audit: &Self| {
            let scope = EventScope {
                map_id: 0,
                event_id: 0,
            };
            audit
                .host
                .events
                .world
                .variables
                .get_int(scope, ROOM_NAME_FLAG)
        };
        let up = self
            .host
            .events
            .world
            .pictures
            .get(ROOM_NAME_PICTURE)
            .is_some();
        self.check(
            "05 crow: room name is up before the tap walk",
            up && flag(self) == 1,
            format!("picture {up}, flag {}", flag(self)),
        );
        let started = self.host.start_tap_to_walk(TAP_WALK_GOAL);
        self.check(
            "05 crow: tap walk starts",
            started,
            format!("{TAP_WALK_GOAL:?}"),
        );
        self.run_until(STEP_TICK_LIMIT, "the first step of the tap walk", |host| {
            host.player.is_moving
        })?;
        let mut ended_after = None;
        for tick in 0..=LABEL_END_TICKS {
            let gone = self
                .host
                .events
                .world
                .pictures
                .get(ROOM_NAME_PICTURE)
                .is_none();
            if gone && flag(self) == 0 {
                ended_after = Some(tick);
                break;
            }
            self.host.step();
        }
        self.check(
            "05 crow: room name ends by tap walk",
            ended_after.is_some(),
            format!(
                "ended {ended_after:?} ticks after the first step (limit {LABEL_END_TICKS}); \
                 picture {}, flag {}",
                self.host
                    .events
                    .world
                    .pictures
                    .get(ROOM_NAME_PICTURE)
                    .is_some(),
                flag(self)
            ),
        );
        println!("room name ended {ended_after:?} ticks after the first step of the tap walk");
        // Let the walk finish so the audit ends at rest.
        self.run_until(EVENT_TICK_LIMIT, "the tap walk to end", |host| {
            !host.is_tap_walking() && !host.player.is_moving
        })
    }

    // -----------------------------------------------------------------------
    // Probes
    // -----------------------------------------------------------------------

    fn hero(&self) -> (u32, i32, i32) {
        let player = &self.host.player;
        (self.host.events.map_id, player.tile_x, player.tile_y)
    }

    fn choice_options(&self) -> Step<Vec<String>> {
        self.host
            .events
            .interpreter
            .choices()
            .map(|prompt| prompt.options.clone())
            .ok_or_else(|| "no choice prompt is open".to_owned())
    }

    /// The text of picture `id`, when it is a text picture on screen.
    fn picture_text(&self, id: i32) -> Option<String> {
        match &self.host.events.world.pictures.get(id)?.source {
            PictureSource::Text(text) => Some(text.plain()),
            _ => None,
        }
    }

    /// The value of self variable cell `raw` (`1_000_000 + 10 * event + n`)
    /// of the current map's `event`.
    fn map_event_self(&self, event: u32, raw: i32) -> i32 {
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: event,
        };
        self.host.events.world.variables.get_int(scope, raw)
    }

    /// The page map event `id` shows, `None` while none of its pages holds.
    fn event_page(&self, id: u32) -> Option<usize> {
        let index = self.host.map.events.iter().position(|e| e.id == id)?;
        self.host.events.actors.get(index)?.page
    }

    /// The width of one frame of each chandelier's sheet as the engine
    /// slices it.
    fn chandelier_frame_widths(&self) -> Vec<u32> {
        let diagonal = self.host.events.character_settings.diagonal_sprites;
        CHANDELIER_EVENTS
            .iter()
            .filter_map(|&id| {
                let event = self.host.map.events.iter().find(|e| e.id == id)?;
                let sheet = event.pages.first()?.graphic_name.as_str();
                let texture = self.host.event_textures().get(sheet)?;
                Some(texture.width / sheet_columns(diagonal))
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Stepping
    // -----------------------------------------------------------------------

    /// Steps until `done` holds, or fails after `limit` ticks.
    fn run_until(&mut self, limit: u32, what: &str, done: impl Fn(&EngineHost) -> bool) -> Step {
        for _ in 0..limit {
            if done(&self.host) {
                return Ok(());
            }
            self.host.step();
        }
        if done(&self.host) {
            Ok(())
        } else {
            Err(format!("{what} never came within {limit} ticks"))
        }
    }

    /// Answers the event's messages and key waits, one press each, until it
    /// ends: pressing on would start the event again from the map.
    fn dismiss_event(&mut self, what: &str) -> Step<Played> {
        let mut played = Played::default();
        for _ in 0..EVENT_TICK_LIMIT {
            if !self.host.events.is_busy() {
                return Ok(played);
            }
            played.routes.extend(self.running_routes());
            if let Some(message) = self.host.events.message() {
                played.messages.push(message.to_owned());
                type_out(&mut self.host)?;
                tap(&mut self.host, action());
            } else if self.host.events.interpreter.is_waiting_for_key() {
                tap(&mut self.host, action());
            } else {
                self.host.step();
            }
        }
        Err(self.hung(format!("{what} never ended")))
    }

    /// Runs the game until no event runs and the hero stands still, then
    /// lets the map transfer fade-in and the screen tone's easing finish.
    fn settle_idle(&mut self, what: &str) -> Step {
        self.run_until(EVENT_TICK_LIMIT, what, |host| {
            !host.events.is_busy() && !host.player.is_moving
        })?;
        for _ in 0..35 {
            self.host.step();
        }
        for _ in 0..EVENT_TICK_LIMIT {
            let tone = self.host.events.world.screen_tone.offsets();
            self.host.step();
            if self.host.events.world.screen_tone.offsets() == tone {
                return Ok(());
            }
        }
        Err(format!("{what}: the screen tone never settled"))
    }

    /// Walks `tiles` tiles in `direction`. A held key chains steps (the next
    /// begins the tick one ends), so it is released as each step begins.
    fn walk(&mut self, direction: Direction, tiles: u32) -> Step {
        for _ in 0..tiles {
            let from = (self.host.player.tile_x, self.host.player.tile_y);
            self.host.input = held(direction);
            let mut begun = false;
            for _ in 0..STEP_TICK_LIMIT {
                self.host.step();
                if self.host.player.is_moving || self.host.events.is_busy() {
                    begun = true;
                    break;
                }
            }
            self.host.input = InputSnapshot::default();
            if !begun {
                return Err(format!("the hero is stuck at {from:?} going {direction:?}"));
            }
            self.run_until(STEP_TICK_LIMIT, "the step to end", |host| {
                !host.player.is_moving
            })?;
        }
        Ok(())
    }

    /// Turns the hero to `direction` without leaving the tile: the way is
    /// blocked, so the held key only turns.
    fn face(&mut self, direction: Direction) -> Step {
        self.host.input = held(direction);
        for _ in 0..STEP_TICK_LIMIT {
            self.host.step();
            if self.host.player.facing == direction {
                break;
            }
        }
        self.host.input = InputSnapshot::default();
        self.host.step();
        if self.host.player.facing == direction {
            Ok(())
        } else {
            Err(format!("the hero does not turn {direction:?}"))
        }
    }

    /// The map events with a forced route running (the hero counts as 0).
    fn running_routes(&self) -> Vec<u32> {
        let events = &self.host.events;
        let hero = events.hero.has_forced_route().then_some(0);
        let actors = events
            .actors
            .iter()
            .filter(|actor| actor.has_forced_route())
            .filter_map(|actor| actor.event_id);
        hero.into_iter().chain(actors).collect()
    }

    /// An event that never ends is a frozen route wait: say which routes
    /// still run.
    fn hung(&self, why: String) -> String {
        format!(
            "{why}; busy={}, routes={:?}",
            self.host.events.is_busy(),
            self.running_routes()
        )
    }

    // -----------------------------------------------------------------------
    // Scene invariants, renders and goldens
    // -----------------------------------------------------------------------

    /// Renders the frame, checks the scene invariants and saves and diffs it.
    fn checkpoint(&mut self, name: &str) -> Step {
        self.host.render();
        self.scene_invariants(name);
        if let Some(dir) = self.options.save_renders.clone() {
            let frame = self.host.presentation().clone();
            save_png(&dir.join(format!("{name}.png")), &frame)?;
        }
        if let Some(dir) = self.options.compare_goldens.clone() {
            self.compare_golden(name, &dir)?;
        }
        Ok(())
    }

    fn scene_invariants(&mut self, name: &str) {
        let mut faults = Vec::new();

        let skipped: Vec<String> = self.host.skipped()[self.seen.skipped..]
            .iter()
            .map(|command| self.host.describe(command))
            .collect();
        self.seen.skipped = self.host.skipped().len();
        if !skipped.is_empty() {
            faults.push(format!("skipped {skipped:?}"));
        }

        let mut pictures: Vec<&String> = self.host.missing_pictures().iter().collect();
        pictures.sort();
        if pictures.len() > self.seen.pictures {
            faults.push(format!("missing pictures {pictures:?}"));
        }
        self.seen.pictures = pictures.len();

        let mut images: Vec<String> = self
            .host
            .missing_images()
            .iter()
            .map(|image| format!("{image:?}"))
            .collect();
        images.sort();
        if images.len() > self.seen.images {
            faults.push(format!("missing images {images:?}"));
        }
        self.seen.images = images.len();

        let routes = self.running_routes();
        if !self.host.events.is_busy() && !routes.is_empty() {
            faults.push(format!("forced routes left running {routes:?}"));
        }

        let sounds = self.audio.log().sounds;
        for sound in &sounds[self.seen.sounds..] {
            if sound.volume <= 0.0 || sound.pitch <= 0.0 {
                faults.push(format!(
                    "muted sound {} (volume {}, pitch {})",
                    sound.file, sound.volume, sound.pitch
                ));
            }
        }
        self.seen.sounds = sounds.len();

        let detail = if faults.is_empty() {
            format!("{} sound(s) so far", sounds.len())
        } else {
            faults.join("; ")
        };
        self.check(
            format!("{name}: scene invariants"),
            faults.is_empty(),
            detail,
        );
    }

    fn compare_golden(&mut self, name: &str, goldens: &Path) -> Step {
        let golden_path = goldens.join(format!("{name}.png"));
        if !golden_path.is_file() {
            println!(
                "[GOLDEN MISSING] {} not found.\nTo enable automated visual regression diffing \
                 for {name}, drop a {}x{} native screenshot into {}.",
                golden_path.display(),
                SCREEN.0,
                SCREEN.1,
                golden_path.display()
            );
            return Ok(());
        }
        // The audit grabs the title the moment its choices appear; the golden was captured six
        // seconds in, with the dust and fade at another phase, so the pixels cannot be compared.
        // (`just golden-all` scores the title at the golden's own moment.) Its choices, music and
        // scene invariants are still checked.
        if name == "01_title_screen" {
            return Ok(());
        }
        let golden = image::open(&golden_path)
            .map_err(|error| format!("{}: {error}", golden_path.display()))?
            .to_rgba8();
        let actual = frame_image(self.host.presentation());
        let (scored, diff) = score(&actual, &golden, &native_runs(goldens, name))?;
        let summary = format!(
            "similarity {:.2} % ({:.1} % judged)",
            scored.similarity, scored.judged_percent
        );
        // East Hallway's left chandelier (events 19 and 20 are "Half-Tile Up": the whole frame
        // score hides a sprite drawn half a tile low).
        if matches!(name, "04_east_hallway" | "05_crow_cutscene") {
            let off = pixels_off(&actual, &golden, CHANDELIER, CHANDELIER_TOLERANCE);
            self.check(
                format!("{name}: chandelier region matches golden"),
                off <= CHANDELIER_MAX_OFF,
                format!("{off} of {} pixels off", CHANDELIER.2 * CHANDELIER.3),
            );
        }
        if scored.verdict == Verdict::Pass {
            self.check(format!("{name}: matches golden"), true, summary);
            return Ok(());
        }
        // Masks sit beside the renders folder, in `diff`.
        let diffs = self
            .options
            .save_renders
            .as_deref()
            .and_then(Path::parent)
            .map_or_else(
                || PathBuf::from(DEFAULT_DIFFS),
                |parent| parent.join("diff"),
            );
        let diff_path = diffs.join(format!("{name}_diff.png"));
        save_image(&diff_path, &diff)?;
        self.check(
            format!("{name}: matches golden"),
            false,
            format!(
                "{summary}, {}; mask in {}",
                scored.verdict.label(),
                diff_path.display()
            ),
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Input and images
// ---------------------------------------------------------------------------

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

fn down() -> InputSnapshot {
    held(Direction::Down)
}

fn held(direction: Direction) -> InputSnapshot {
    let mut input = InputSnapshot::default();
    match direction {
        Direction::Up => input.up = true,
        Direction::Down => input.down = true,
        Direction::Left => input.left = true,
        _ => input.right = true,
    }
    input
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

fn save_png(path: &Path, frame: &FrameBuffer) -> Step {
    save_image(path, &frame_image(frame))
}

/// The nursery's rabbit, which breathes on a route (`003子供部屋.mps`).
const SNOWBALL: u32 = 12;

/// Ticks to wait for Snowball's first breath: the native capture shows it
/// about 235 ticks after the map loads.
const NURSERY_BREATH_LIMIT: u32 = 235;
