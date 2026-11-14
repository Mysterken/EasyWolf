//! An event the save holds as erased stays erased after a native load: the engine writes the
//! erase flag of the map's events into the save and a load puts it back, so the event never runs
//! again, whatever its page does, until the map is entered anew. Two events share a synthetic map:
//! an autorun one counts a run and erases itself, a parallel one counts forever.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::OPCODE_ERASE_EVENT;
use wolf_core::{EventScope, MemorySaves};
use wolf_host::{EngineHost, MemoryFiles};

use crate::support::{self, autorun_event, command, parallel_event};

/// Counts the runs of the event that erases itself.
const ERASER_RUNS: i32 = 2_000_001;
/// Counts the runs of the event that stays.
const KEEPER_RUNS: i32 = 2_000_002;
const ERASER: u32 = 1;
const KEEPER: u32 = 2;
/// Command 173's argument that names the running event.
const THIS_EVENT: i32 = -1;

/// A game on a synthetic map with the two events, not yet run.
fn game() -> (EngineHost, Rc<MemorySaves>) {
    let (mut host, saves) = support::native_host(MemoryFiles::new());
    support::place_events(
        &mut host,
        vec![
            autorun_event(
                ERASER,
                (3, 3),
                vec![
                    command(121, &[ERASER_RUNS, 1, 0, 0x100]),
                    command(OPCODE_ERASE_EVENT, &[THIS_EVENT]),
                ],
            ),
            parallel_event(
                KEEPER,
                (5, 3),
                vec![command(121, &[KEEPER_RUNS, 1, 0, 0x100])],
            ),
        ],
    );
    (host, saves)
}

fn runs(host: &EngineHost, counter: i32) -> i32 {
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.world.variables.get_int(scope, counter)
}

fn is_erased(host: &EngineHost, event: u32) -> bool {
    host.events
        .actors
        .iter()
        .find(|actor| actor.event_id == Some(event))
        .is_some_and(|actor| actor.is_erased())
}

#[test]
fn an_erased_event_stays_erased_and_never_runs_after_a_native_load() {
    let (mut host, saves) = game();
    support::run(&mut host, 30);
    assert_eq!(runs(&host, ERASER_RUNS), 1, "the eraser runs once");
    assert!(is_erased(&host, ERASER), "and is erased");
    assert!(!is_erased(&host, KEEPER));
    let kept_before = runs(&host, KEEPER_RUNS);
    assert!(kept_before > 1, "the keeper runs every tick");
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);

    // A new session on the same map: the event is whole until the load puts the flag back.
    let (mut fresh, _) = game();
    fresh.set_save_files(saves);
    assert!(!is_erased(&fresh, ERASER));
    support::load_from(&mut fresh, 1);
    assert!(is_erased(&fresh, ERASER), "the load erased it again");
    assert!(!is_erased(&fresh, KEEPER));
    assert_eq!(
        runs(&fresh, ERASER_RUNS),
        1,
        "the counter came with the save"
    );

    support::run(&mut fresh, 60);
    assert_eq!(
        runs(&fresh, ERASER_RUNS),
        1,
        "the erased event does not run again"
    );
    assert!(
        runs(&fresh, KEEPER_RUNS) > kept_before,
        "the other event goes on"
    );
}
