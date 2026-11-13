//! a Wolf game's Map 6 paints autotile 9 on layer 1 in a stepped pattern. The tileset assigns
//! it no image and leaves its passability flags open, so the native game lets the hero walk
//! there; the engine used to wall every autotile without an image. Runs on the game kept in
//! `.targets/woditor_games/atthetaleend`; skipped without it.

use std::path::PathBuf;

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
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/woditor_games/atthetaleend");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return;
    }
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.transfer(6, 7, 7).expect("map 6");
    let world = MapCollision::new(&host.map, &host.tileset);
    for (x, y) in WALKABLE {
        assert!(world.is_fully_passable(x, y), "tile ({x}, {y}) is open");
    }
}
