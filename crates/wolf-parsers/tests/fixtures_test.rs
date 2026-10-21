use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    CommonEventReturnValue, CommonEventTrigger, DbValue, MapTree, WolfCommonEventData,
    WolfDatabase, WolfDatabaseDat, WolfDatabaseProject, WolfGameDat, WolfMap, WolfString,
    WolfTileSetData,
};

fn fixture(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/blank_project")
        .join(relative)
}

/// The v2.24 synthetic fixture (classic uncompressed Shift-JIS format),
/// extracted by `tools/extract_fixtures.py`.
fn v224_fixture(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v224_blank_project/Data")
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
    assert!(map.events.is_empty());
    assert_eq!(map.footer_byte, 0x66);
}

/// The WOLF RPG Editor Sample Game's maps (`.targets/wolf_game`, not checked
/// in). Skipped when absent.
#[test]
fn sample_game_map_events() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data/MapData");
    if !dir.is_dir() {
        eprintln!("skipped: {} not found", dir.display());
        return;
    }
    let load = |name: &str| {
        let bytes = std::fs::read(dir.join(name)).expect("read map");
        (WolfMap::from_bytes(&bytes).expect("parse map"), bytes)
    };

    let (title, title_bytes) = load("TitleMap.mps");
    assert_eq!(title.events.len(), 1);
    let event = &title.events[0];
    assert_eq!(event.name.as_str(), "Title Event");
    assert_eq!((event.x, event.y), (10, 7));
    assert_eq!(event.pages[0].trigger_type, 1); // autorun
    // The parsed hero transfer agrees with the byte scan.
    let transfer = event.pages[0]
        .commands
        .iter()
        .find(|c| c.command_type == 130 && c.int_args.first() == Some(&-1))
        .expect("hero transfer");
    assert_eq!(
        wolf_parsers::map::find_hero_spawn_in_map_bytes(&title_bytes),
        Some((transfer.int_args[1], transfer.int_args[2]))
    );

    let (town, _) = load("SampleMapA.mps");
    assert_eq!(town.events.len(), 24);
    let ids: Vec<u32> = town.events.iter().map(|e| e.id).collect();
    assert_eq!(ids, (0..24).collect::<Vec<_>>());
    let chicken = &town.events[0];
    assert_eq!(chicken.name.as_str(), "Yuichi");
    assert_eq!((chicken.x, chicken.y), (9, 15));
    let page = &chicken.pages[0];
    assert_eq!(page.graphic_tile_id, -1);
    assert_eq!(page.graphic_name.as_str(), "CharaChip/Animal_Chicken.png");
    assert_eq!((page.direction, page.opacity), (6, 255));
    let goblin = town
        .events
        .iter()
        .find(|e| e.name.as_str() == "Auto-Move Goblin");
    let goblin = &goblin.expect("goblin").pages[0];
    assert_eq!(goblin.move_type, 1); // custom route
    assert_eq!(goblin.route.len(), 5);

    let (dungeon, _) = load("Dungeon.mps");
    let chest = dungeon.events.iter().find(|e| e.name.as_str() == "Chest");
    let tiles: Vec<i32> = chest
        .expect("chest")
        .pages
        .iter()
        .map(|p| p.graphic_tile_id)
        .collect();
    assert_eq!(tiles, vec![862, 870]);
    let encounter = dungeon
        .events
        .iter()
        .find(|e| e.name.as_str() == "Enemy Encounter");
    let encounter = &encounter.expect("encounter").pages[0];
    assert_eq!(encounter.trigger_type, 3); // player touch
    assert_eq!(
        (encounter.contact_width, encounter.contact_height),
        (33, 22)
    );

    let (field, _) = load("SampleMapB.mps");
    assert_eq!(field.events.len(), 6);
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

    // Map Settings interleaves field kinds: field 0 is string slot 0, fields 1-4 are
    // int slots 0-3, fields 5-7 are string slots 1-3.
    let map_settings = &system_db.types[0];
    let sample_map = Some("MapData/SampleMap.mps");
    assert_eq!(map_settings.get_string(0, 0), sample_map);
    assert_eq!(
        map_settings.get_string_by_name(0, "Map Filename"),
        sample_map
    );
    assert_eq!(map_settings.get_int(0, 1), Some(-1)); // BGM Number: -1 = no BGM
    assert_eq!(
        map_settings.get_int_by_name(0, "BGM Number (From List)"),
        Some(-1)
    );
    // Background Number is int slot 3; a raw lookup by field index 4 finds nothing.
    assert_eq!(map_settings.get_int(0, 4), Some(-2));
    assert_eq!(map_settings.data[0].get_raw_int(4), None);
    assert_eq!(map_settings.get_value(0, 5), Some(DbValue::String("")));

    // Kind mismatches and unknown names return None.
    assert_eq!(map_settings.get_int(0, 0), None);
    assert_eq!(map_settings.get_string(0, 1), None);
    assert_eq!(map_settings.get_string_by_name(0, "Map File"), None);
}

#[test]
fn blank_project_tileset_data() {
    let bytes =
        std::fs::read(fixture("Data/BasicData/TileSetData.dat")).expect("read TileSetData.dat");
    let tileset_data = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");

    assert_eq!(tileset_data.is_utf8, true);
    assert_eq!(tileset_data.version, 0xD3);
    assert_eq!(tileset_data.tilesets.len(), 3);
    for (index, tileset) in tileset_data.tilesets.iter().enumerate() {
        assert_eq!(
            tileset.auto_tile_files.len(),
            31,
            "tileset {index} autotiles"
        );
        assert_eq!(tileset.tag_numbers.len(), 40, "tileset {index} tags");
        assert_eq!(tileset.passability_flags.len(), 40, "tileset {index} flags");
        assert!(
            tileset.is_passable_down(0),
            "tileset {index} tile 0 passable"
        );
        assert!(!tileset.is_counter(0), "tileset {index} tile 0 counter");
    }
}

#[test]
fn blank_project_common_events() {
    let bytes =
        std::fs::read(fixture("Data/BasicData/CommonEvent.dat")).expect("read CommonEvent.dat");
    let ce_data = WolfCommonEventData::from_bytes(&bytes).expect("deserialize CommonEvent.dat");

    assert!(ce_data.is_utf8, "CommonEvent UTF-8 mode");
    assert_eq!(
        ce_data.events.len(),
        10,
        "10 common events in blank project"
    );
    assert_eq!(ce_data.footer_byte, 0x92, "Terminal stream footer byte");

    let ev0 = ce_data.get_event(0).expect("event 0 exists");
    assert_eq!(ev0.id, 0);
    assert_eq!(ev0.trigger_type(), CommonEventTrigger::CallOnly);
    assert_eq!(ev0.condition_flags, 0x20);
    assert_eq!(ev0.condition_variable, 2_000_000);
    assert_eq!(ev0.condition_value, 0);
    assert_eq!(ev0.arg_num_count, 0);
    assert_eq!(ev0.arg_str_count, 0);
    assert_eq!(ev0.name.as_str(), "");
    assert_eq!(ev0.commands.len(), 1);
    assert!(ev0.commands[0].is_blank(), "command 0 is blank opcode line");
    assert_eq!(ev0.commands[0].command_type, 0);
    assert!(ev0.commands[0].int_args.is_empty());
    assert!(ev0.commands[0].str_args.is_empty());
    assert!(ev0.commands[0].route.is_none());
    assert_eq!(ev0.description.as_str(), "");
    assert_eq!(ev0.memo.as_str(), "");
    assert_eq!(ev0.arg_names.len(), 11);
    assert_eq!(ev0.spec_modes.len(), 10);
    assert_eq!(ev0.manual_option_strings.len(), 10);
    assert_eq!(ev0.manual_option_values.len(), 10);
    assert_eq!(ev0.arg_num_default_values.len(), 5);
    assert_eq!(ev0.color, 0);
    assert_eq!(ev0.cself_names.len(), 100);
    assert_eq!(ev0.cself_names[0].as_str(), "");
    assert_eq!(ev0.return_var_name.as_str(), "");
    assert_eq!(
        ev0.return_value,
        Some(CommonEventReturnValue {
            label: WolfString::new(""),
            cself_index: 0xFFFF_FFFF,
        })
    );

    assert!(ce_data.get_event(9).is_some());
    assert!(ce_data.get_event(10).is_none());
}

#[test]
fn v224_blank_project_game_dat() {
    let bytes = std::fs::read(v224_fixture("BasicData/Game.dat")).expect("read Game.dat");
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");

    assert!(!game.is_utf8);
    assert_eq!(game.footer_byte, 0xC2);
    assert_eq!(game.tile_size, 16);
    // The 2.24Z "Completely Blank Data" template keeps the Sample Game's title.
    assert_eq!(game.title.as_str(), "Wolfarl's Sample Game");
}

#[test]
fn v224_blank_project_common_events() {
    let bytes =
        std::fs::read(v224_fixture("BasicData/CommonEvent.dat")).expect("read CommonEvent.dat");
    let ce_data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");

    assert!(!ce_data.is_utf8);
    assert_eq!(ce_data.events.len(), 10);
    // The terminal footer equals the format version, and 0x8F is the footerless-command
    // version: the parse consumed every command without a per-command footer byte.
    assert_eq!(ce_data.footer_byte, 0x8F);
    assert!(ce_data.events.iter().all(|e| !e.commands.is_empty()));
}

#[test]
fn v224_blank_project_tileset_data() {
    let bytes =
        std::fs::read(v224_fixture("BasicData/TileSetData.dat")).expect("read TileSetData.dat");
    let tileset_data = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");

    assert!(!tileset_data.is_utf8);
    assert!(
        matches!(tileset_data.version, 0xD1 | 0xCF),
        "unexpected version {:#04X}",
        tileset_data.version
    );
    assert!(
        matches!(tileset_data.tilesets.len(), 1 | 3),
        "unexpected tileset count {}",
        tileset_data.tilesets.len()
    );
}

#[test]
fn v224_blank_project_databases() {
    for name in ["DataBase", "CDataBase", "SysDatabase"] {
        let dat_bytes = std::fs::read(v224_fixture(&format!("BasicData/{name}.dat")))
            .unwrap_or_else(|e| panic!("read {name}.dat: {e}"));
        let project_bytes = std::fs::read(v224_fixture(&format!("BasicData/{name}.project")))
            .unwrap_or_else(|e| panic!("read {name}.project: {e}"));

        let dat = WolfDatabaseDat::from_bytes(&dat_bytes)
            .unwrap_or_else(|e| panic!("parse {name}.dat: {e}"));
        assert!(!dat.is_utf8, "{name}.dat");
        // The parser requires the terminal footer to equal the version.
        assert_eq!(dat.version, 0xC1, "{name}.dat version");
        assert_eq!(dat_bytes.last(), Some(&0xC1), "{name}.dat footer");

        let project = WolfDatabaseProject::from_bytes(&project_bytes, dat.is_utf8)
            .unwrap_or_else(|e| panic!("parse {name}.project: {e}"));
        let merged =
            WolfDatabase::merge(project, dat).unwrap_or_else(|e| panic!("merge {name}: {e}"));
        assert!(!merged.types.is_empty(), "{name} types");
    }
}

#[test]
fn v224_blank_project_map_tree() {
    let bytes = std::fs::read(v224_fixture("BasicData/MapTree.dat")).expect("read MapTree.dat");
    let tree = MapTree::from_bytes(&bytes).expect("parse MapTree.dat");

    // The template's tree lists Map000 and Map001; only Map000.mps is checked in.
    assert_eq!(tree.count, 2);
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tree.nodes[0].parent_id, -1);
    assert_eq!(tree.nodes[0].map_id, 0);
}

#[test]
fn v224_blank_project_sample_map() {
    let bytes = std::fs::read(v224_fixture("MapData/Map000.mps")).expect("read Map000.mps");
    // `WolfMap::from_bytes` rejects bytes left after the footer, so a successful parse
    // means zero trailing unparsed bytes.
    let map = WolfMap::from_bytes(&bytes).expect("parse Map000.mps");

    assert!(!map.is_utf8);
    assert_eq!(map.footer_byte, 0x66);
    assert_eq!(bytes.last(), Some(&0x66));
}
