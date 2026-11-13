//! a Wolf game, Map 6 Event 0: a confirm pressed while the message
//! window's common event plays its typing sound (command 126 disables
//! confirm and cancel meanwhile) is lost in the game's own Ver2.00
//! `Game.exe`: the message stays open, and the next press closes it and
//! clears the dialogue bar. The engine used to take the early press into
//! the message window alone and leave the bar on screen.
//!
//! Skipped when the game is not in `.targets`.

use std::path::PathBuf;
use wolf_core::{Direction, EventScope, InputSnapshot};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

const WINDOW_BASE: i32 = 50_000;
const FACE: i32 = 50_201;

fn tap(host: &mut EngineHost) {
    for held in [true, true, false] {
        host.input = InputSnapshot {
            action: held,
            ..InputSnapshot::NONE
        };
        host.step();
    }
    host.input = InputSnapshot::NONE;
}

fn bar_shown(host: &EngineHost) -> bool {
    host.events
        .world
        .pictures
        .iter()
        .any(|(id, _)| id == WINDOW_BASE || id == FACE)
}

#[test]
fn an_early_confirm_is_lost_and_the_next_one_clears_the_bar() {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/woditor_games/atthetaleend");
    if !data.join("Game.exe").exists() {
        eprintln!("skipped: .targets/woditor_games/atthetaleend is absent");
        return;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.transfer(6, 7, 7).expect("map 6");
    let scope = EventScope {
        map_id: 6,
        event_id: 0,
    };
    // The short "Are you okay now?" page, as the owner's save reaches it.
    host.events.world.variables.set_int(scope, 2_100_001, 2);
    host.events.world.variables.set_int(scope, 2_300_003, 0);
    host.player.facing = Direction::Up;
    for _ in 0..30 {
        host.step();
    }
    tap(&mut host);
    // The message is typed within a few ticks; press confirm well inside the
    // typing-sound loop that follows.
    for _ in 0..10 {
        host.step();
    }
    assert!(host.events.shown_message().is_some(), "the message is open");
    tap(&mut host);
    for _ in 0..8 {
        host.step();
    }
    assert!(
        host.events.shown_message().is_some(),
        "the early press is lost: the message stays open"
    );
    // Past the sound loop a press closes it, and the bar goes with it.
    for _ in 0..60 {
        host.step();
    }
    assert!(host.events.shown_message().is_some());
    tap(&mut host);
    for _ in 0..20 {
        host.step();
    }
    assert!(host.events.shown_message().is_none(), "the message closed");
    assert!(!bar_shown(&host), "the dialogue bar is gone");
}
