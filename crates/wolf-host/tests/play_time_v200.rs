// crates/wolf-host/tests/play_time_v200.rs
//! a v2.x Wolf game's play time (system variable 29, layout `0x7D`): a save holds it in whole seconds
//! at byte 2 of its system record, a load through the game's own title and load screens brings it
//! back and the clock counts on from it, and a save written afterwards holds it again, which
//! command 221 on raw variable 9000029 reads. The saves are the owner's, with the time the game
//! showed (`.targets/owner_saves/v200_known_times/README.txt`). Skipped without `.targets/`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::{ControlInput, OPCODE_READ_SAVE, OPCODE_SAVE_LOAD};
use wolf_core::play_time::MonotonicClock;
use wolf_core::save::{NativeSave, SYSTEM_PLAY_TIME};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::EventCommand;

/// Ticks the title takes before it takes a key.
const TITLE_TICKS: u32 = 400;
/// The most ticks a load may take to reach the saved map.
const LOAD_LIMIT: u32 = 4000;
/// The saves with the seconds the game showed as H:MM (2:29, 1:56, 0:00, and the auto save).
const KNOWN: [(&str, i32); 4] = [
    ("SaveData01.sav", 8957),
    ("SaveData05.sav", 6982),
    ("SaveData02.sav", 29),
    ("AutoSave.sav", 29),
];
/// The number variable command 221 reads into.
const RESULT: i32 = 2_000_010;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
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

fn command(opcode: u32, ints: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: ints.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// A game booted with `save` as its slot 1 and the fresh `System.sav`, loaded through the title.
struct Session {
    host: EngineHost,
    saves: Rc<MemorySaves>,
    clock: Rc<FakeClock>,
    map: u32,
}

/// Boots a v2.x Wolf game with the clock held still and `file` of the known saves as slot 1, then
/// presses CONTINUE and the first slot until the saved map is reached. `None` without the files.
fn load(file: &str) -> Option<Session> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let (data, saves_dir) = (
        root.join("v200/Data"),
        root.join("owner_saves/v200_known_times"),
    );
    if !data.is_dir() || !saves_dir.is_dir() {
        eprintln!(
            "skipped: {} or {} not found",
            data.display(),
            saves_dir.display()
        );
        return None;
    }
    let save = std::fs::read(saves_dir.join(file)).ok()?;
    let map = u32::try_from(NativeSave::parse(&save).ok()?.native_state().ok()?.map.id).ok()?;
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let clock = Rc::new(FakeClock::default());
    host.set_clock(clock.clone());
    let saves = Rc::new(MemorySaves::new());
    saves.write("Save/SaveData01.sav", &save);
    saves.write(
        "Save/System.sav",
        &std::fs::read(saves_dir.join("System.sav")).ok()?,
    );
    host.set_save_files(saves.clone());

    for _ in 0..TITLE_TICKS {
        host.step();
    }
    press_confirm(&mut host, 150);
    press_confirm(&mut host, 0);
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "{file}: the load did not reach map {map}"
        );
        host.step();
        ticks += 1;
    }
    for _ in 0..10 {
        host.step();
    }
    Some(Session {
        host,
        saves,
        clock,
        map,
    })
}

#[test]
fn a_load_restores_the_saved_play_time_and_the_clock_counts_on_from_it() {
    for (file, seconds) in KNOWN {
        let Some(mut session) = load(file) else {
            return;
        };
        let host = &mut session.host;
        assert_eq!(
            host.events.world.variables.system_var(SYSTEM_PLAY_TIME),
            seconds,
            "{file}: variable 29 after the load"
        );
        session.clock.0.set(3000);
        host.step();
        assert_eq!(
            host.events.world.variables.system_var(SYSTEM_PLAY_TIME),
            seconds + 3,
            "{file}: the clock did not count on"
        );
    }
}

#[test]
fn a_save_written_after_a_load_holds_the_play_time_command_221_reads() {
    let Some(mut session) = load("SaveData01.sav") else {
        return;
    };
    let scope = EventScope {
        map_id: session.map,
        event_id: 0,
    };
    // Five seconds on the clock after the load, then the game's own save command into slot 4.
    session.clock.0.set(5000);
    session.host.step();
    session.host.events.interpreter.start(
        scope,
        &[
            command(OPCODE_SAVE_LOAD, &[0, 4]),
            command(OPCODE_READ_SAVE, &[RESULT, 4, 9_000_029, 0]),
            // The slot the owner's file stayed in reads its own time.
            command(OPCODE_READ_SAVE, &[RESULT + 1, 1, 9_000_029, 0]),
        ],
    );
    session
        .host
        .events
        .interpreter
        .resume(ControlInput::NONE, &mut session.host.events.world);
    assert!(
        session.saves.read("Save/SaveData04.sav").is_some(),
        "the save was not written"
    );
    let read = |raw| session.host.events.world.variables.get_int(scope, raw);
    assert_eq!(read(RESULT), 8957 + 5, "slot 4, saved five seconds later");
    assert_eq!(read(RESULT + 1), 8957, "slot 1 is the file as it was");
}
