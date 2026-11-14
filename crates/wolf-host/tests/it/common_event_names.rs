//! Command 300 calls the common event that carries a name, the LAST one when several share it
//! (Game.exe's name table keeps the highest ID), and an unnamed event is never callable by name.
//! A game that ships the editor's template event next to its own redefinition of it runs its own.

use pretty_assertions::assert_eq;
use wolf_core::CommonEvents;
use wolf_core::EventScope;
use wolf_core::interpreter::OPCODE_CALL_BY_NAME;
use wolf_host::{AssetLoader, EngineHost};

use crate::support::{command, command_with_strings, common_event, run};

const NAME: &str = "X[移]スロット画面描画";
/// What each event writes to [`MARK`], by its ID.
const MARK: i32 = 2_000_001;
/// The editor template's event.
const TEMPLATE: u32 = 94;
/// The game's own redefinition of it.
const OWN: u32 = 241;
/// An event with no name.
const UNNAMED: u32 = 12;

fn host() -> EngineHost {
    let marker = |id: u32, name: &str| {
        let mark = i32::try_from(id).expect("a small ID");
        common_event(id, name, vec![command(121, &[MARK, mark, 0, 0])])
    };
    let mut game = AssetLoader::load_from(None);
    game.common_events = CommonEvents::new(&[
        marker(TEMPLATE, NAME),
        marker(UNNAMED, ""),
        marker(OWN, NAME),
    ]);
    EngineHost::new(game)
}

fn mark(host: &EngineHost) -> i32 {
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.world.variables.get_int(scope, MARK)
}

/// The value the common event called by `name` leaves in [`MARK`], 0 when none ran.
fn call_by_name(name: &str) -> i32 {
    let mut host = host();
    crate::support::fire(
        &mut host,
        &[command_with_strings(OPCODE_CALL_BY_NAME, &[0, 0], &[name])],
    );
    run(&mut host, 2);
    mark(&host)
}

#[test]
fn the_name_table_keeps_the_later_of_two_events_that_share_a_name() {
    let host = host();
    let events = &host.events.world.common_events;
    assert_eq!(
        events.by_name(NAME).map(|event| event.id),
        Some(OWN),
        "the game's own event answers to the name"
    );
    // The template stays in the table by its ID.
    assert!(events.get(TEMPLATE).is_some_and(|event| event.name == NAME));
    assert!(
        events.by_name("").is_none(),
        "no event is called by an empty name"
    );
    assert!(events.by_name("no such event").is_none());
}

#[test]
fn command_300_runs_the_event_the_name_table_holds() {
    assert_eq!(call_by_name(NAME), i32::try_from(OWN).expect("a small ID"));
}

#[test]
fn command_300_passes_over_an_empty_or_unknown_name() {
    assert_eq!(call_by_name(""), 0, "an unnamed event does not answer");
    assert_eq!(call_by_name("no such event"), 0);
}
