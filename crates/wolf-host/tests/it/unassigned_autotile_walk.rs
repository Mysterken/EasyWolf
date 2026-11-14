//! The Map 6 of a Ver2.00 game paints autotile 9 on layer 1 in a stepped pattern. The tileset assigns
//! it no image and leaves its passability flags open, so the native game lets the hero walk
//! there; the engine used to wall every autotile without an image. Runs on the game kept in
//! the frozen `game_v200_ref`; skipped without it.

use wolf_core::collision::MapCollision;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// The tiles of the pattern the native game walks.
const WALKABLE: [(i32, i32); 8] = [
    (11, 9),
    (11, 10),
    (12, 10),
    (10, 11),
    (11, 11),
    (12, 11),
    (13, 11),
    (14, 11),
];

#[test]
fn the_hero_walks_on_autotiles_without_an_image() {
    let Some(data) = crate::fixtures::path("game_v200_ref") else {
        return;
    };
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.transfer(6, 7, 7).expect("map 6");
    let world = MapCollision::new(&host.map, &host.tileset);
    for (x, y) in WALKABLE {
        assert!(world.is_fully_passable(x, y), "tile ({x}, {y}) is open");
    }
}
