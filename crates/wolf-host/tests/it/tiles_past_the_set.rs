//! A map may hold tile numbers its tile set does not list, left over from a larger one. The 2.x
//! player lets the hero walk over them; 3.x takes each for a wall.

use std::rc::Rc;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};

use wolf_core::compat::CompatProfile;
use wolf_host::{EngineHost, MemoryFiles};

use crate::support;

/// A tile number past the synthetic tile set's 64 tiles.
const UNLISTED: u32 = 1609;
/// Ticks of holding right: enough for more than one step.
const HELD_TICKS: u32 = 40;

/// A game of data version `adjusted_version` whose top layer holds [`UNLISTED`] on every cell,
/// and the folder its saves go to; `stopped` keeps the tiles walls whatever the version.
fn saving_game(
    adjusted_version: i32,
    footer_byte: u8,
    stopped: bool,
) -> (EngineHost, Rc<MemorySaves>) {
    support::native_host_with(MemoryFiles::new(), support::NATIVE_MAGIC, |game| {
        let mut compat = CompatProfile::from_adjusted_version(adjusted_version, footer_byte);
        if stopped {
            compat.tiles_past_set_open = false;
        }
        game.system_info.compat = compat;
        let cells = (game.map.width * game.map.height) as usize;
        for tile in &mut game.map.tiles[2 * cells..] {
            *tile = UNLISTED;
        }
    })
}

fn game(adjusted_version: i32, footer_byte: u8) -> EngineHost {
    saving_game(adjusted_version, footer_byte, false).0
}

/// [`game`] with a wall on the ground layer right of the hero's start.
fn walled(adjusted_version: i32, footer_byte: u8) -> EngineHost {
    let mut host = game(adjusted_version, footer_byte);
    let (x, y) = (host.player.tile_x, host.player.tile_y);
    let cell = (y * i32::try_from(host.map.width).expect("a small map") + x + 1)
        .try_into()
        .expect("a cell of the map");
    let cell: usize = cell;
    // The corner of the synthetic room is one of its walls.
    host.map.tiles[cell] = host.map.tiles[0];
    host
}

/// How many tiles right of its start the hero stands after holding right.
fn walked_right(mut host: EngineHost) -> i32 {
    support::run(&mut host, 2);
    let start = host.player.tile_x;
    host.input = InputSnapshot {
        right: true,
        ..InputSnapshot::NONE
    };
    support::run(&mut host, HELD_TICKS);
    host.player.tile_x - start
}

#[test]
fn a_2x_game_walks_over_tiles_its_set_does_not_list() {
    assert!(walked_right(game(229, 0xC2)) > 0);
}

#[test]
fn a_wall_under_an_unlisted_tile_still_blocks() {
    assert_eq!(walked_right(walled(229, 0xC2)), 0);
}

#[test]
fn a_3x_game_takes_tiles_its_set_does_not_list_for_walls() {
    assert_eq!(walked_right(game(350, 0xC4)), 0);
}

#[test]
fn a_save_on_such_a_map_holds_what_it_held_when_the_tiles_were_walls() {
    let written = |stopped| {
        let (mut host, saves) = saving_game(229, 0xC2, stopped);
        support::run(&mut host, 2);
        support::save_to(&mut host, 1);
        support::assert_native_write(&host);
        saves
            .read("Save/SaveData01.sav")
            .expect("the slot was written")
    };
    assert_eq!(written(false), written(true));
}

#[test]
fn a_loaded_save_and_a_restored_state_walk_over_such_tiles() {
    let (mut first, saves) = saving_game(229, 0xC2, true);
    support::run(&mut first, 2);
    support::save_to(&mut first, 1);
    let state = first.capture_state_bytes();

    // Written by a game the tiles stopped, as an earlier EasyWolf was.
    let mut loaded = game(229, 0xC2);
    loaded.set_save_files(saves);
    loaded.step();
    support::load_from(&mut loaded, 1);
    assert!(walked_right(loaded) > 0);

    let mut restored = game(229, 0xC2);
    restored
        .restore_state_bytes(&state)
        .expect("the state restores");
    assert!(walked_right(restored) > 0);
}
