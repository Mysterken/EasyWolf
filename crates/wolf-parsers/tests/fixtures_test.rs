use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{MapTree, WolfGameDat, WolfMap};

fn fixture(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/blank_project")
        .join(relative)
}

#[test]
fn blank_project_map_tree() {
    let bytes = std::fs::read(fixture("Data/BasicData/MapTree.dat")).expect("read MapTree.dat");
    let tree = MapTree::from_bytes(&bytes).expect("parse MapTree.dat");

    assert_eq!(tree.count, 1);
    assert_eq!(tree.nodes.len(), 1);
    assert_eq!(tree.nodes[0].parent_id, -1);
    assert_eq!(tree.nodes[0].map_id, 0);
}

#[test]
fn blank_project_sample_map() {
    let bytes = std::fs::read(fixture("Data/MapData/SampleMap.mps")).expect("read SampleMap.mps");
    let map = WolfMap::from_bytes(&bytes).expect("parse SampleMap.mps");

    assert_eq!(map.is_utf8, true);
    assert_eq!(map.version, 0x67);
    assert_eq!(map.name.as_str(), "");
    assert_eq!(map.tileset_id, 0);
    assert_eq!(map.width, 20);
    assert_eq!(map.height, 15);
    assert_eq!(map.layer_count, 3);
    assert!(map.tiles.is_empty());
    assert_eq!(map.footer_byte, 0x66);
}

#[test]
fn blank_project_game_dat() {
    let bytes = std::fs::read(fixture("Data/BasicData/Game.dat")).expect("read Game.dat");
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");

    assert_eq!(game.is_utf8, true);
    assert_eq!(game.fps, 60);
    assert_eq!(game.base_font_size, 16);
    assert_eq!(game.title.as_str(), "New Game");
    assert_eq!(game.font.as_str(), "Segoe UI");
    assert_eq!(game.resolution_width, 320);
    assert_eq!(game.resolution_height, 240);
    assert_eq!(game.footer_byte, 0xC4);
    assert_eq!(game.file_size, 29145);
}
