use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    MapTree, WolfDatabase, WolfDatabaseDat, WolfDatabaseProject, WolfGameDat, WolfMap,
};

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

fn load_database(name: &str) -> WolfDatabase {
    let dat_path = fixture(&format!("Data/BasicData/{name}.dat"));
    let project_path = fixture(&format!("Data/BasicData/{name}.project"));
    let dat_bytes = std::fs::read(&dat_path).expect("read .dat");
    let project_bytes = std::fs::read(&project_path).expect("read .project");

    let dat = WolfDatabaseDat::from_bytes(&dat_bytes).expect("parse .dat");
    let project =
        WolfDatabaseProject::from_bytes(&project_bytes, dat.is_utf8).expect("parse .project");
    WolfDatabase::merge(project, dat).expect("merge database")
}

#[test]
fn blank_project_databases() {
    let user_db = load_database("DataBase");
    assert_eq!(user_db.types.len(), 10);

    let changeable_db = load_database("CDataBase");
    assert_eq!(changeable_db.types.len(), 10);

    let system_db = load_database("SysDatabase");
    assert_eq!(system_db.types.len(), 28);

    let expected = [
        (0, "Map Settings", 8, 1),
        (1, "BGM List", 4, 16),
        (3, "SE List", 4, 20),
    ];
    for (index, name, fields, rows) in expected {
        let db_type = &system_db.types[index];
        assert_eq!(db_type.name.as_str(), name);
        assert_eq!(db_type.fields.len(), fields, "{name} fields");
        assert_eq!(db_type.data.len(), rows, "{name} rows");
    }
}
