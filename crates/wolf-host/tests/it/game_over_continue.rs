//! A game over, then CONTINUE: the game over event hides the hero (command 270) and asks, and its
//! CONTINUE answer loads `Save/AutoSave.sav`. The load puts back the hero as the save held her,
//! visible, and leaves the system variables the save does not hold as the running game has them:
//! the `0x7D` layout holds no "Base Font Size" (system variable 8), which the game sets once at
//! start-up.

use pretty_assertions::assert_eq;
use wolf_core::interpreter::{OPCODE_CASE, OPCODE_CHOICES, OPCODE_PARTY, OPCODE_SAVE_LOAD};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::EventCommand;

use crate::support::{self, command, command_with_strings};

/// The save magic of the layout that holds no base font size.
const LAYOUT: u16 = 0x7D;
/// The most ticks any wait below may take.
const WAIT_LIMIT: u32 = 600;
/// Ticks played on the map after the load.
const PLAYED_TICKS: u32 = 60;
/// System variable 8 "Base Font Size", which the game sets at start-up.
const BASE_FONT_SIZE: u32 = 8;
const STARTUP_FONT_SIZE: i32 = 20;
/// Command 270's "make the party transparent" (operation 4, mode 5).
const HIDE_PARTY: i32 = 0x54;
/// The string variable holding the save's file name.
const FILE_VARIABLE: i32 = 3_000_003;
const AUTO_SAVE: &str = "Save/AutoSave.sav";

/// The command that puts the name of the `AutoSave` file in [`FILE_VARIABLE`].
fn name_the_file() -> EventCommand {
    command_with_strings(122, &[FILE_VARIABLE, 0], &[AUTO_SAVE])
}

/// The game over event: hide the hero, then ask; CONTINUE (the first choice) loads the `AutoSave`.
fn game_over() -> Vec<EventCommand> {
    let at = |depth: u8, mut command: EventCommand| {
        command.branch_depth = depth;
        command
    };
    vec![
        command(OPCODE_PARTY, &[HIDE_PARTY]),
        command_with_strings(OPCODE_CHOICES, &[0x32], &["CONTINUE", "Give up"]),
        command(OPCODE_CASE, &[2]),
        at(1, name_the_file()),
        at(1, command(OPCODE_SAVE_LOAD, &[1, FILE_VARIABLE])),
        command(OPCODE_CASE, &[3]),
        at(1, command(0, &[])),
        command(499, &[]),
    ]
}

/// The hero's opacity and system variable 8.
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

/// What the run saw of the hero and of system variable 8.
struct Run {
    /// Hero opacity and system variable 8 when the `AutoSave` was written.
    saved: (u8, Option<i32>),
    /// The same with the game over choice open.
    dead: (u8, Option<i32>),
    /// The same after CONTINUE, back on the saved state.
    continued: (u8, Option<i32>),
    /// The party leader's sheet before and after.
    leader: (String, String),
}

/// Writes the `AutoSave` with the engine's own save command, runs the game over, answers CONTINUE
/// and plays on.
fn play() -> Run {
    let (mut host, saves) = support::native_host_as(MemoryFiles::new(), LAYOUT);
    support::run(&mut host, 10);
    // The game's start-up sets the font size; no save of this layout holds it.
    host.events
        .world
        .variables
        .system
        .insert(BASE_FONT_SIZE, STARTUP_FONT_SIZE);

    // The game's own AutoSave write: `122 [S3] "Save/AutoSave.sav"` then `220 [0, S3]`.
    support::fire(
        &mut host,
        &[
            name_the_file(),
            command(OPCODE_SAVE_LOAD, &[0, FILE_VARIABLE]),
        ],
    );
    assert!(
        wolf_core::SaveFiles::read(&*saves, AUTO_SAVE).is_some(),
        "no AutoSave"
    );
    support::assert_native_write(&host);
    let saved = state(&host);
    let leader_before = host.events.world.party.leader().to_owned();

    support::fire(&mut host, &game_over());
    let mut ticks = 0;
    while host.events.interpreter.choices().is_none() {
        assert!(ticks < WAIT_LIMIT, "the game over choice never opened");
        host.step();
        ticks += 1;
    }
    // The tick that follows carries out the hide.
    support::run(&mut host, 5);
    let dead = state(&host);

    // CONTINUE is the first row; the load fades in on the saved state.
    support::tap_action(&mut host);
    support::settle(&mut host);
    support::run(&mut host, PLAYED_TICKS);
    Run {
        saved,
        dead,
        continued: state(&host),
        leader: (leader_before, host.events.world.party.leader().to_owned()),
    }
}

#[test]
fn the_hero_is_visible_again_after_continue() {
    let run = play();
    assert_eq!(run.saved.0, u8::MAX, "visible when saved");
    assert_eq!(run.dead.0, 0, "the game over hides her");
    assert_eq!(run.leader.0, run.leader.1, "the same party leader");
    assert_eq!(run.continued.0, u8::MAX, "visible after the load");
}

#[test]
fn the_base_font_size_survives_continue() {
    let run = play();
    assert_eq!(run.saved.1, Some(STARTUP_FONT_SIZE), "set at start-up");
    assert_eq!(
        run.dead.1,
        Some(STARTUP_FONT_SIZE),
        "still set at the game over"
    );
    assert_eq!(run.continued.1, Some(STARTUP_FONT_SIZE), "kept by the load");
}
