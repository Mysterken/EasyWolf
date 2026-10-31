// crates/wolf-host/tests/game_over_continue.rs
//! a v2.x Wolf game's game over, then CONTINUE: the map 102 event hides the hero (command 270 and a
//! route fading her to opacity 0) and calls CE 39, whose CONTINUE answer loads `Save/AutoSave.sav`.
//! The load puts back the hero as the save held her, visible, and leaves the system variables the
//! save does not hold as the running game has them: CE 37 sets system variable 8 (Base Font
//! Size) to 20 once at start-up, and no save of this layout holds it. Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::interpreter::{ControlInput, OPCODE_SAVE_LOAD};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{EventCommand, WolfString};

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks any wait below may take.
const WAIT_LIMIT: u32 = 4000;
/// Ticks played on the map after the load.
const PLAYED_TICKS: u32 = 600;
/// The map the owner's slot 1 is saved on, the map the `AutoSave` is written on.
const SAVED_MAP: u32 = 4;
/// The game over map and the tile its only event stands next to.
const GAME_OVER_MAP: (u32, i32, i32) = (102, 9, 8);
/// System variable 8 "Base Font Size", which CE 37 sets to 20.
const BASE_FONT_SIZE: u32 = 8;

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn press_confirm(host: &mut EngineHost, wait: u32) {
    host.input = InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    };
    for _ in 0..6 {
        host.step();
    }
    host.input = InputSnapshot::default();
    for _ in 0..wait {
        host.step();
    }
}

fn command(opcode: u32, ints: &[i32], strings: &[&str]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: ints.to_vec(),
        branch_depth: 0,
        str_args: strings.iter().map(|s| WolfString::new(*s)).collect(),
        route: None,
    }
}

/// What the run saw of the hero and of system variable 8.
struct Run {
    /// Hero opacity and system variable 8 when the `AutoSave` was written.
    saved: (u8, Option<i32>),
    /// The same with the game over choice open.
    dead: (u8, Option<i32>),
    /// The same after CONTINUE, back on the saved map.
    continued: (u8, Option<i32>),
    /// The party leader's sheet before and after.
    leader: (String, String),
}

fn state(host: &EngineHost) -> (u8, Option<i32>) {
    (
        host.events.hero.opacity,
        host.events
            .world
            .variables
            .system
            .get(&BASE_FONT_SIZE)
            .copied(),
    )
}

/// Loads the owner's slot 1 through the title, writes the `AutoSave` with the engine's own save
/// command, walks into the game over on map 102, answers CONTINUE and plays on. `None` without
/// the game.
fn play() -> Option<Run> {
    let root = targets();
    let (data, saves_dir) = (root.join("v200/Data"), root.join("owner_saves/v200"));
    if !data.is_dir() || !saves_dir.is_dir() {
        eprintln!(
            "skipped: {} or {} not found",
            data.display(),
            saves_dir.display()
        );
        return None;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let saves = Rc::new(MemorySaves::new());
    for name in ["SaveData01.sav", "System.sav"] {
        saves.write(
            &format!("Save/{name}"),
            &std::fs::read(saves_dir.join(name)).ok()?,
        );
    }
    host.set_save_files(saves.clone());

    for _ in 0..TITLE_TICKS {
        host.step();
    }
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != SAVED_MAP {
        assert!(
            ticks < WAIT_LIMIT,
            "the title load did not reach map {SAVED_MAP}"
        );
        host.step();
        ticks += 1;
    }
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        host.step();
    }
    // This session has not loaded since CE 37 ran; the title load above stands in for the New
    // Game that would have left the start-up value in place.
    host.events
        .world
        .variables
        .system
        .insert(BASE_FONT_SIZE, 20);

    // The game's own AutoSave write, `122 [S3] "Save/AutoSave.sav"` then `220 [0, S3]` (CE 39's
    // load is `220 [1, S3]` after the same `122`).
    let scope = EventScope {
        map_id: SAVED_MAP,
        event_id: 0,
    };
    host.events.interpreter.start(
        scope,
        &[
            command(122, &[3_000_003, 0], &["Save/AutoSave.sav"]),
            command(OPCODE_SAVE_LOAD, &[0, 3_000_003], &[]),
        ],
    );
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    assert!(saves.read("Save/AutoSave.sav").is_some(), "no AutoSave");
    let saved = state(&host);
    let leader_before = host.events.world.party.leader().to_owned();

    let (map, x, y) = GAME_OVER_MAP;
    host.transfer(map, x, y).expect("the game over map");
    let mut ticks = 0;
    while host.events.interpreter.choices().is_none() {
        assert!(ticks < WAIT_LIMIT, "the game over choice never opened");
        host.step();
        ticks += 1;
    }
    let dead = state(&host);

    // CONTINUE is the first row; the load fades in on the saved map.
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != SAVED_MAP {
        assert!(ticks < WAIT_LIMIT, "CONTINUE did not load map {SAVED_MAP}");
        host.step();
        ticks += 1;
    }
    for _ in 0..PLAYED_TICKS {
        host.step();
    }
    Some(Run {
        saved,
        dead,
        continued: state(&host),
        leader: (leader_before, host.events.world.party.leader().to_owned()),
    })
}

#[test]
fn the_hero_is_visible_again_after_continue() {
    let Some(run) = play() else {
        return;
    };
    assert_eq!(run.saved.0, u8::MAX, "visible when saved");
    assert_eq!(run.dead.0, 0, "the game over hides her");
    assert_eq!(run.leader.0, run.leader.1, "the same party leader");
    assert_eq!(run.continued.0, u8::MAX, "visible after the load");
}

#[test]
fn the_base_font_size_survives_continue() {
    let Some(run) = play() else {
        return;
    };
    assert_eq!(run.saved.1, Some(20), "set by CE 37");
    assert_eq!(run.dead.1, Some(20), "still set at the game over");
    assert_eq!(run.continued.1, Some(20), "kept by the load");
}
