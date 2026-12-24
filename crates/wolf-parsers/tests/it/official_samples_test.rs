//! The parsers against files an editor wrote: the official sample games of 3.x (Japanese and
//! English, UTF-8) and 2.24 (Shift-JIS). `just setup-samples` downloads them; a test whose sample
//! is not installed prints a "skipped" line and returns.
//!
//! The committed `blank_project` fixtures are written by `tools/build_fixtures.py`, so only the
//! tests here show that the parsers read what an editor writes.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::{
    MapTree, WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfMap,
    WolfTileSetData,
};

/// The two 3.x samples, by fixture role.
const V3: [&str; 2] = ["sample_ja", "sample_en"];
const V224: &str = "sample_v224";

fn data_dir(role: &str) -> Option<PathBuf> {
    crate::fixtures::path(&format!("{role}/Data"))
}

/// A file of the sample's `BasicData` folder, whatever the case of its name: the samples differ
/// (`SysDatabase`, `SysDataBase`) and Linux tells the two apart. A missing file fails the test.
fn basic(role: &str, name: &str) -> Option<Vec<u8>> {
    let folder = data_dir(role)?.join("BasicData");
    let path = std::fs::read_dir(folder)
        .expect("list BasicData")
        .map(|entry| entry.expect("list BasicData").path())
        .find(|path| {
            path.file_name()
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
        })
        .unwrap_or_else(|| panic!("{role}: no BasicData/{name}"));
    Some(std::fs::read(path).expect("read BasicData file"))
}

fn game_dat_parses(role: &str, utf8: bool, footer: u8) {
    let Some(bytes) = basic(role, "Game.dat") else {
        return;
    };
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");
    assert_eq!(game.is_utf8, utf8, "{role}");
    assert_eq!(game.footer_byte, footer, "{role}");
    assert_eq!((game.fps, game.tile_size), (60, 16), "{role}");
    assert_eq!(
        (game.resolution_width, game.resolution_height),
        (320, 240),
        "{role}"
    );
    assert!(!game.title.as_str().is_empty(), "{role}");
    assert!(!game.font.as_str().is_empty(), "{role}");
    // The editor's size word counts every byte but the footer.
    assert_eq!(game.file_size as usize, bytes.len() - 1, "{role}");
}

#[test]
fn v3_game_dat_parses() {
    for role in V3 {
        game_dat_parses(role, true, 0xC4);
    }
}

#[test]
fn v224_game_dat_parses() {
    game_dat_parses(V224, false, 0xC2);
}

fn common_events_parse(role: &str, utf8: bool, footer: u8) {
    let Some(bytes) = basic(role, "CommonEvent.dat") else {
        return;
    };
    let data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");
    assert_eq!(data.is_utf8, utf8, "{role}");
    // The footer equals the format version: with 0x8F (commands without a footer byte) the
    // parse consumed every command without one.
    assert_eq!(data.footer_byte, footer, "{role}");
    assert_eq!(data.events.len(), 225, "{role}");
    for event in &data.events {
        assert!(
            !event.commands.is_empty(),
            "{role} event {} has commands",
            event.id
        );
        assert_eq!(event.cself_names.len(), 100, "{role} event {}", event.id);
    }
}

#[test]
fn v3_common_events_parse() {
    for role in V3 {
        common_events_parse(role, true, 0x92);
    }
}

#[test]
fn v224_common_events_parse() {
    common_events_parse(V224, false, 0x8F);
}

fn tileset_data_parses(role: &str, utf8: bool, version: u8, autotiles: usize) {
    let Some(bytes) = basic(role, "TileSetData.dat") else {
        return;
    };
    let data = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");
    assert_eq!(data.is_utf8, utf8, "{role}");
    assert_eq!(data.version, version, "{role}");
    assert_eq!(data.tilesets.len(), 6, "{role}");
    for tileset in &data.tilesets {
        assert_eq!(tileset.auto_tile_files.len(), autotiles, "{role}");
        assert_eq!(
            tileset.tag_numbers.len(),
            tileset.passability_flags.len(),
            "{role}"
        );
    }
}

#[test]
fn v3_tileset_data_parses() {
    tileset_data_parses("sample_ja", true, 0xD2, 31);
    tileset_data_parses("sample_en", true, 0xD3, 31);
}

#[test]
fn v224_tileset_data_parses() {
    tileset_data_parses(V224, false, 0xD1, 15);
}

fn databases_parse_and_merge(role: &str, utf8: bool) {
    for (name, types) in [("SysDatabase", 28), ("DataBase", 18), ("CDataBase", 20)] {
        let Some(dat) = basic(role, &format!("{name}.dat")) else {
            return;
        };
        let project = basic(role, &format!("{name}.project")).expect("project");
        let parsed =
            WolfDatabaseDat::from_bytes(&dat).unwrap_or_else(|e| panic!("{role} {name}.dat: {e}"));
        assert_eq!(parsed.is_utf8, utf8, "{role} {name}.dat");
        // The parser requires the terminal byte to equal the version.
        assert_eq!(dat.last(), Some(&parsed.version), "{role} {name}.dat");
        let merged = WolfDatabase::from_bytes(&project, &dat)
            .unwrap_or_else(|e| panic!("{role} {name}: {e}"));
        assert_eq!(merged.types.len(), types, "{role} {name}");
    }
}

#[test]
fn v3_databases_parse_and_merge() {
    for role in V3 {
        databases_parse_and_merge(role, true);
    }
}

#[test]
fn v224_databases_parse_and_merge() {
    databases_parse_and_merge(V224, false);
}

/// The first system type interleaves field kinds: field 0 is string slot 0, fields 1-4 are int
/// slots 0-3 and fields 5-7 string slots 1-3.
#[test]
fn an_editor_written_type_maps_its_fields_to_their_slots() {
    let (Some(dat), Some(project)) = (
        basic("sample_en", "SysDatabase.dat"),
        basic("sample_en", "SysDatabase.project"),
    ) else {
        return;
    };
    let system = WolfDatabase::from_bytes(&project, &dat).expect("merge");
    let maps = &system.types[0];
    assert_eq!(maps.name.as_str(), "Map Settings");
    assert_eq!(maps.fields.len(), 8);
    let title_map = Some("MapData/TitleMap.mps");
    assert_eq!(maps.get_string(0, 0), title_map);
    assert_eq!(maps.get_string_by_name(0, "Map Filename"), title_map);
    assert!(maps.get_int(0, 1).is_some());
    // A raw lookup by the field index of the fourth int finds nothing: its slot is 3.
    assert!(maps.get_int(0, 4).is_some());
    assert_eq!(maps.data[0].get_raw_int(4), None);
    assert_eq!(maps.get_int(0, 0), None);
    assert_eq!(maps.get_string(0, 1), None);
    assert_eq!(maps.get_string_by_name(0, "Map File"), None);
}

fn map_tree_and_maps_parse(role: &str, utf8: bool, version: u32) {
    let (Some(tree), Some(dir)) = (basic(role, "MapTree.dat"), data_dir(role)) else {
        return;
    };
    let tree = MapTree::from_bytes(&tree).expect("parse MapTree.dat");
    assert_eq!((tree.count, tree.nodes.len()), (4, 4), "{role}");
    let maps = [
        "TitleMap.mps",
        "SampleMapA.mps",
        "SampleMapB.mps",
        "Dungeon.mps",
    ];
    for name in maps {
        let bytes = std::fs::read(dir.join("MapData").join(name)).expect("read map");
        // `WolfMap::from_bytes` rejects bytes left after the footer.
        let map = WolfMap::from_bytes(&bytes).unwrap_or_else(|e| panic!("{role} {name}: {e}"));
        assert_eq!(
            (map.is_utf8, map.version, map.footer_byte),
            (utf8, version, 0x66),
            "{role} {name}"
        );
        assert_eq!(
            map.tiles.len(),
            (map.width * map.height * map.layer_count) as usize,
            "{role} {name}"
        );
        assert!(!map.events.is_empty(), "{role} {name}");
    }
}

#[test]
fn v3_map_tree_and_maps_parse() {
    for role in V3 {
        map_tree_and_maps_parse(role, true, 0x67);
    }
}

#[test]
fn v224_map_tree_and_maps_parse() {
    map_tree_and_maps_parse(V224, false, 0x64);
}
