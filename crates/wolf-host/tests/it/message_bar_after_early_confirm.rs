//! A confirm pressed while command 126 disables it is lost in a game of the Ver2.0 line: the
//! message stays open, and the next press, after the keys are back, closes it and clears the
//! dialogue bar a parallel event keeps on screen until it reads that same press. The engine used to
//! take the early press into the message window alone and leave the bar behind.
//!
//! The parallel event stands for the message window's own common event: it disables confirm for
//! a while (the typing sound), enables it again, then waits for a confirm and erases the bar.

use wolf_core::interpreter::{OPCODE_KEY_PERMISSIONS, OPCODE_MESSAGE};
use wolf_host::{AssetLoader, EngineHost};

use crate::support::{self, command, command_with_strings, parallel_event};

/// The bar's picture, as the game's message window numbers it.
const BAR: i32 = 50_000;
/// Command 126's argument that disables confirm for the hero and for key input.
const CONFIRM_OFF: i32 = 0x201;
/// And the one that enables it again.
const CONFIRM_ON: i32 = 0x001;
/// Ticks the keys stay disabled.
const DISABLED_TICKS: i32 = 40;
/// Command 123's flags for a wait on confirm.
const WAIT_FOR_CONFIRM: i32 = 0x90;
/// Command 150's header for an erase.
const ERASE: i32 = 2;
/// The variable the key wait stores into.
const KEY: i32 = 2_000_001;

fn bar_shown(host: &EngineHost) -> bool {
    host.events.world.pictures.get(BAR).is_some()
}

fn game() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    // The Ver2.0 line releases a disabled key at the source, for the message window and the key
    // waits alike.
    host.events.world.basic_keys_follow_key_input = true;
    support::place_events(
        &mut host,
        vec![parallel_event(
            1,
            (1, 1),
            vec![
                command(OPCODE_KEY_PERMISSIONS, &[CONFIRM_OFF]),
                command(180, &[DISABLED_TICKS]),
                command(OPCODE_KEY_PERMISSIONS, &[CONFIRM_ON]),
                command(123, &[KEY, WAIT_FOR_CONFIRM]),
                command(150, &[ERASE, BAR, 0, 0]),
            ],
        )],
    );
    host
}

#[test]
fn an_early_confirm_is_lost_and_the_next_one_clears_the_bar() {
    let mut host = game();
    // The bar and the message open together, as the message window's event shows them.
    support::fire(
        &mut host,
        &[
            command_with_strings(150, &[32, BAR, 0, 1, 1, 1, 255, 0, 0, 100, 0], &["<C>bar"]),
            command_with_strings(OPCODE_MESSAGE, &[], &["Are you okay now?"]),
        ],
    );
    support::run(&mut host, 10);
    assert!(host.events.shown_message().is_some(), "the message is open");
    assert!(bar_shown(&host));
    assert!(
        !host.events.world.key_permissions.movement.confirm,
        "the window's own event has confirm disabled"
    );

    // Inside the disabled window the press is lost: the message stays, and the bar with it.
    support::tap_action(&mut host);
    support::run(&mut host, 8);
    assert!(
        host.events.shown_message().is_some(),
        "the early press is lost: the message stays open"
    );
    assert!(bar_shown(&host), "and the bar stays");

    // Past the window a press closes the message and the key wait erases the bar.
    support::run(&mut host, 40);
    assert!(host.events.world.key_permissions.movement.confirm);
    assert!(host.events.shown_message().is_some());
    support::tap_action(&mut host);
    support::run(&mut host, 20);
    assert!(host.events.shown_message().is_none(), "the message closed");
    assert!(!bar_shown(&host), "the dialogue bar is gone");
}
