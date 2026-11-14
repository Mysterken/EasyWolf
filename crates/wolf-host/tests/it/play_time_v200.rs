//! The play time (system variable 29) in a native save, in whole seconds: a load brings it back and
//! the clock counts on from it, and a save written afterwards holds it again, which command 221
//! on raw variable 9000029 reads. Checked on the engine's own saves of every build whose layout it
//! decodes (the saves of a real Game.exe are read by the private corpus tests).

use std::cell::Cell;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::OPCODE_READ_SAVE;
use wolf_core::play_time::MonotonicClock;
use wolf_core::save::SYSTEM_PLAY_TIME;
use wolf_core::{EventScope, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};

use crate::support::{self, command};

/// The save magic of each layout the engine decodes.
const BUILDS: [u16; 4] = [0x7D, 0x9B, 0x9E, 0xA0];
/// The seconds the first session has played when it saves.
const PLAYED: i32 = 8957;
/// The number variable command 221 reads into.
const RESULT: i32 = 2_000_010;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl FakeClock {
    fn set_seconds(&self, seconds: i32) {
        self.0
            .set(u64::try_from(seconds).expect("a time after the start") * 1000);
    }
}

impl MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

fn seconds(host: &EngineHost) -> i32 {
    host.events.world.variables.system_var(SYSTEM_PLAY_TIME)
}

/// A game of build `magic` whose clock is held still, sharing `saves` when given.
fn game(
    magic: u16,
    saves: Option<Rc<MemorySaves>>,
) -> (EngineHost, Rc<FakeClock>, Rc<MemorySaves>) {
    let (mut host, own_saves) = support::native_host_as(MemoryFiles::new(), magic);
    let saves = saves.unwrap_or(own_saves);
    host.set_save_files(saves.clone());
    let clock = Rc::new(FakeClock::default());
    host.set_clock(clock.clone());
    (host, clock, saves)
}

/// A session that played [`PLAYED`] seconds and saved into slot 1, and the saves it wrote.
fn first_session(magic: u16) -> Rc<MemorySaves> {
    let (mut host, clock, saves) = game(magic, None);
    clock.set_seconds(PLAYED);
    host.step();
    assert_eq!(
        seconds(&host),
        PLAYED,
        "{magic:#x}: the clock counts seconds"
    );
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    saves
}

#[test]
fn a_load_restores_the_saved_play_time_and_the_clock_counts_on_from_it() {
    for magic in BUILDS {
        let saves = first_session(magic);
        let (mut host, clock, _) = game(magic, Some(saves));
        assert_eq!(seconds(&host), 0, "{magic:#x}: a new session starts at 0");
        support::load_from(&mut host, 1);
        assert_eq!(
            seconds(&host),
            PLAYED,
            "{magic:#x}: variable 29 after the load"
        );
        clock.set_seconds(3);
        host.step();
        assert_eq!(
            seconds(&host),
            PLAYED + 3,
            "{magic:#x}: the clock did not count on"
        );
    }
}

#[test]
fn a_save_written_after_a_load_holds_the_play_time_command_221_reads() {
    for magic in BUILDS {
        let saves = first_session(magic);
        let (mut host, clock, _) = game(magic, Some(saves));
        support::load_from(&mut host, 1);
        // Five seconds on the clock after the load, then the game's own save command into slot 4.
        clock.set_seconds(5);
        host.step();
        support::save_to(&mut host, 4);
        support::assert_native_write(&host);
        support::fire(
            &mut host,
            &[
                command(OPCODE_READ_SAVE, &[RESULT, 4, 9_000_029, 0]),
                // The slot the first session wrote reads its own time.
                command(OPCODE_READ_SAVE, &[RESULT + 1, 1, 9_000_029, 0]),
            ],
        );
        let scope = EventScope {
            map_id: host.events.map_id,
            event_id: 0,
        };
        let read = |raw| host.events.world.variables.get_int(scope, raw);
        assert_eq!(
            read(RESULT),
            PLAYED + 5,
            "{magic:#x}: slot 4, saved five seconds later"
        );
        assert_eq!(
            read(RESULT + 1),
            PLAYED,
            "{magic:#x}: slot 1 is the file as it was"
        );
    }
}
