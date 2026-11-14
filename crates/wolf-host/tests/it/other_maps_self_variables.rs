//! What a native save holds beyond its own map is the game's after a load: the self variables of
//! the events of other maps. Map 2's intro is an autorun page that plays once; its own self
//! variable 0 records that it has, and the page that shows afterwards does nothing. A game saved
//! back on map 1 must not play the intro again when the hero walks into map 2.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::MemorySaves;
use wolf_core::event::{TRIGGER_ACTION_KEY, TRIGGER_AUTORUN};
use wolf_core::interpreter::OPCODE_MESSAGE;
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::WolfString;
use wolf_parsers::map::WolfMapEvent;

use crate::support::map_file::map_file;
use crate::support::{self, command, command_with_strings, page};

const HOME: u32 = 1;
/// The map the intro plays on.
const ROOM: u32 = 2;
/// The event of [`ROOM`] with the intro.
const INTRO: u32 = 11;
/// Self variable 0 of the running event.
const OWN_SELF_VARIABLE_0: i32 = 1_100_000;
/// The same variable of event [`INTRO`] (`1_000_000 + 10 * 11`), as a page condition names it.
const INTRO_SELF_VARIABLE_0: i32 = 1_000_110;
/// Ticks the hero stays in the room.
const STAY: u32 = 120;

/// Map 2's event 11: page 0 plays the intro (a message), then sets the event's self variable 0
/// to 1; page 1 shows once that variable is 1 and has nothing to do.
fn intro_event() -> WolfMapEvent {
    let intro = page(
        TRIGGER_AUTORUN,
        vec![
            command_with_strings(OPCODE_MESSAGE, &[], &["Welcome home."]),
            command(121, &[OWN_SELF_VARIABLE_0, 1, 0, 0]),
        ],
    );
    let mut after = page(TRIGGER_ACTION_KEY, Vec::new());
    after.condition_operators[0] = 0x21;
    after.condition_variables[0] = INTRO_SELF_VARIABLE_0;
    after.condition_values[0] = 1;
    WolfMapEvent {
        id: INTRO,
        name: WolfString::new("intro"),
        x: 3,
        y: 3,
        pages: vec![intro, after],
    }
}

fn files() -> MemoryFiles {
    let mut files = MemoryFiles::new();
    files.insert("MapData/Map001.mps", map_file(10, 8, &[]));
    files.insert("MapData/Map002.mps", map_file(10, 8, &[intro_event()]));
    files
}

fn game() -> (EngineHost, Rc<MemorySaves>) {
    support::native_host(files())
}

/// The ticks, of [`STAY`] after the hero has been in the room for 10, that an event holds the
/// game.
fn busy_ticks_in_the_room(host: &mut EngineHost) -> Vec<u32> {
    host.transfer(ROOM, 5, 5).expect("the room's map");
    // The transfer's own transition is over by then.
    support::run(host, 10);
    (0..STAY)
        .filter(|_| {
            host.step();
            host.events.is_busy()
        })
        .collect()
}

/// A game that played the intro in the room, came back home and saved into slot 1.
fn saved_after_the_intro() -> Rc<MemorySaves> {
    let (mut host, saves) = game();
    let busy = busy_ticks_in_the_room(&mut host);
    assert!(
        busy.len() > 5,
        "the intro holds the game while its message shows"
    );
    // The message closes on a confirm; the event then records that it has run.
    support::tap_action(&mut host);
    support::run(&mut host, 20);
    assert_eq!(
        host.events
            .world
            .variables
            .self_vars
            .get(&(ROOM, INTRO))
            .map(|v| v[0]),
        Some(1)
    );
    host.transfer(HOME, 5, 5).expect("home");
    support::run(&mut host, 10);
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    saves
}

#[test]
fn the_saved_game_does_not_replay_the_intro_of_the_other_map() {
    let saves = saved_after_the_intro();
    let (mut host, _) = game();
    host.set_save_files(saves);
    // A fresh game has run no intro: nothing is recorded for the room.
    assert_eq!(
        host.events.world.variables.self_vars.get(&(ROOM, INTRO)),
        None
    );
    support::load_from(&mut host, 1);
    assert_eq!(host.events.map_id, HOME, "the load puts the hero back home");
    assert_eq!(
        host.events
            .world
            .variables
            .self_vars
            .get(&(ROOM, INTRO))
            .map(|v| v[0]),
        Some(1),
        "a load puts the save's self variables in place"
    );
    assert_eq!(busy_ticks_in_the_room(&mut host), Vec::<u32>::new());
}

#[test]
fn with_the_self_variable_at_zero_the_room_plays_its_intro() {
    // The same load with that one self variable of the event at 0, as a fresh game has it: the
    // autorun page plays its message.
    let saves = saved_after_the_intro();
    let (mut host, _) = game();
    host.set_save_files(saves);
    support::load_from(&mut host, 1);
    host.events
        .world
        .variables
        .self_vars
        .get_mut(&(ROOM, INTRO))
        .expect("the load restored the event's variables")[0] = 0;
    let busy = busy_ticks_in_the_room(&mut host);
    assert!(
        busy.len() > 5,
        "the intro held the game for {} ticks",
        busy.len()
    );
}
