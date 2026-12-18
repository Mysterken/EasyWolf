//! The boot values of system variables 1 (message window X) and 10 (message wait) the runtime
//! gives each reference build, read from that build's own `Game.dat`. The values are those a real
//! Windows run of each build reported (confirmed 2026-12-18). Builds not on this machine are
//! skipped.

use wolf_core::{SystemInfo, VariableStore};
use wolf_parsers::WolfGameDat;

/// The `Game.dat` of the fixture `role`, `None` (with a note) when it is not frozen here.
fn game_dat(role: &str) -> Option<WolfGameDat> {
    let bytes = crate::fixtures::read(&format!("{role}/Data/BasicData/Game.dat"))?;
    Some(WolfGameDat::from_bytes(&bytes).unwrap())
}

/// The boot `Sys[1]` and `Sys[10]` of `game` as a game of `width` x `height` pixels, with the
/// screen branch of the window defaults when `screen_branch` (settings byte 35 = 1).
fn boot(game: &WolfGameDat, size: (u16, u16), screen_branch: bool) -> (i32, i32) {
    let mut game = game.clone();
    // A 3.396 `Game.dat` has no byte 35: it always takes the tile branch.
    if let Some(byte) = game.settings_bytes.get_mut(35) {
        *byte = u8::from(screen_branch);
    }
    game.words[16] = size.0;
    game.words[17] = size.1;
    let mut vars = VariableStore::new();
    SystemInfo::from_game_dat(&game).apply_window_defaults(&mut vars);
    (vars.system_var(1), vars.system_var(10))
}

#[test]
fn the_message_window_x_and_wait_boot_as_on_windows_in_the_3_599_to_3_739_builds() {
    // en3691 (the English sample), ja3599 and ja3739: Sys[1] boots at 8 / 16 / 20 at
    // 320x240 / 640x480 / 800x600 in the screen branch (width / 40) and 8 in the tile branch
    // (tile / 2, 16-pixel tiles); Sys[10] boots at 1 everywhere.
    for (folder, name) in [
        ("sample_en", "en3691"),
        ("era_3599_ja", "ja3599"),
        ("era_3739_ja", "ja3739"),
    ] {
        let Some(game) = game_dat(folder) else {
            continue;
        };
        for (size, x) in [((320, 240), 8), ((640, 480), 16), ((800, 600), 20)] {
            assert_eq!(boot(&game, size, true), (x, 1), "{name} {size:?}");
        }
        assert_eq!(boot(&game, (640, 480), false), (8, 1), "{name} tile branch");
    }
}

#[test]
fn the_3_396_build_boots_the_message_window_x_at_8_at_every_size() {
    // ja3396 (control): Sys[1] stays 8 at 320x240, 640x480 and 800x600 and in the tile
    // branch; Sys[10] boots at 1 like the later builds.
    let Some(game) = game_dat("era_3396_ja") else {
        return;
    };
    for size in [(320, 240), (640, 480), (800, 600)] {
        assert_eq!(boot(&game, size, true), (8, 1), "ja3396 {size:?}");
    }
    assert_eq!(boot(&game, (640, 480), false), (8, 1), "ja3396 tile branch");
}

#[test]
fn the_message_wait_takes_any_written_value_in_every_pinned_build() {
    // Writing 0, -1 and 1 stores each verbatim on all four Windows builds.
    for folder in ["sample_en", "era_3396_ja", "era_3599_ja", "era_3739_ja"] {
        let Some(game) = game_dat(folder) else {
            continue;
        };
        let mut vars = VariableStore::new();
        SystemInfo::from_game_dat(&game).apply_window_defaults(&mut vars);
        let scope = wolf_core::EventScope {
            map_id: 1,
            event_id: 7,
        };
        for value in [0, -1, 1] {
            assert!(vars.set_int(scope, 9_000_010, value), "{folder}");
            assert_eq!(vars.system_var(10), value, "{folder}");
        }
    }
}
