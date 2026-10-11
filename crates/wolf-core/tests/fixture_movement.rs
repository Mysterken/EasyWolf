//! Player movement on the blank project's SampleMap.mps and TileSetData.dat.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_core::{CollisionWorld, Direction, InputSnapshot, MapCollision, Player};
use wolf_parsers::{WolfMap, WolfTileSetData};

fn fixture(relative: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../wolf-parsers/tests/fixtures/blank_project/Data")
        .join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn hold(direction: Direction) -> InputSnapshot {
    InputSnapshot {
        down: direction == Direction::Down,
        left: direction == Direction::Left,
        right: direction == Direction::Right,
        up: direction == Direction::Up,
        ..InputSnapshot::default()
    }
}

/// Holds `direction` until the player stops, returning the ticks taken.
fn walk_until_blocked<C: CollisionWorld>(
    player: &mut Player,
    direction: Direction,
    world: &C,
) -> usize {
    let input = hold(direction);
    for tick in 1..=10_000 {
        player.tick(&input, world);
        if !player.is_moving {
            return tick;
        }
    }
    panic!("never stopped walking {direction:?}");
}

#[test]
fn walks_the_sample_map_edge_to_edge() {
    let map = WolfMap::from_bytes(&fixture("MapData/SampleMap.mps")).expect("parse SampleMap.mps");
    let tilesets = WolfTileSetData::from_bytes(&fixture("BasicData/TileSetData.dat"))
        .expect("parse TileSetData.dat");
    let tileset = &tilesets.tilesets[map.tileset_id as usize];
    let world = MapCollision::new(&map, tileset);
    assert_eq!((map.width, map.height), (20, 15));

    // The blank map has no tiles: every in-bounds step is open, the edges block.
    let mut player = Player::new(0, 0);
    for direction in [Direction::Up, Direction::Left] {
        assert!(!world.is_passable(0, 0, direction));
        player.tick(&hold(direction), &world);
        assert!(!player.is_moving);
        assert_eq!(player.facing, direction);
    }

    // The starting tick, then 19 steps of 8 ticks; the last arrival finds the edge.
    let ticks = walk_until_blocked(&mut player, Direction::Right, &world);
    assert_eq!(ticks, 1 + 19 * 8);
    assert_eq!((player.tile_x, player.tile_y), (19, 0));

    let ticks = walk_until_blocked(&mut player, Direction::Down, &world);
    assert_eq!(ticks, 1 + 14 * 8);
    assert_eq!((player.tile_x, player.tile_y), (19, 14));

    for direction in [Direction::Down, Direction::Right] {
        assert!(!world.is_passable(19, 14, direction));
    }
    walk_until_blocked(&mut player, Direction::Left, &world);
    walk_until_blocked(&mut player, Direction::Up, &world);
    assert_eq!((player.tile_x, player.tile_y), (0, 0));
    assert_eq!(player.render_position(16.0), (0.0, 0.0));
}
