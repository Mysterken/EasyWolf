//! Which version magic a game's saves take: the
//! executable's, else the save written over, else the lowest the game's data ships with. All
//! synthetic; the era-gated cases name the magics of the builds they stand for.

use std::rc::Rc;
use std::sync::Arc;

use pretty_assertions::assert_eq;
use wolf_core::native_characters::MapEventPages;
use wolf_core::native_stream::NativeStream;
use wolf_core::picture::{PictureSource, RestoredPicture};
use wolf_core::save::{
    DEFAULT_SAVE_PATH, NativeSave, SaveFiles, SaveWrite, Saves, StateLayout, executable_save_magic,
};
use wolf_core::test_support::{test_event, test_system_database};
use wolf_core::text_codes::expand;
use wolf_core::{CharacterInfo, EventInfo, MapGrid, MemorySaves};
use wolf_parsers::{ExeVersion, WolfEncoding};

use crate::common::{EventWorld, SCOPE, command, run_to_end, v};
use crate::native_writer::{first_save, fresh_game};

const SLOT_1: &str = "Save/SaveData01.sav";
const SYSTEM_PATH: &str = "Save/System.sav";

#[test]
fn the_executables_version_names_the_save_magic() {
    let magic = |major, minor| executable_save_magic(ExeVersion { major, minor });
    for (minor, expected) in [
        (5, 0x8A),
        (6, 0x8A),
        (100, 0x8A),
        (113, 0x8B),
        (191, 0x8C),
        (202, 0x8C),
        (303, 0x8F),
        (311, 0x90),
        (331, 0x90),
        (346, 0x91),
        (382, 0x92),
        (395, 0x92),
        (396, 0x92),
        (599, 0x99),
        (623, 0x9B),
        (634, 0x9B),
        (651, 0x9C),
        (691, 0x9E),
        (707, 0x9E),
        (714, 0x9F),
        (733, 0xA0),
        (736, 0xA0),
        (740, 0xA0),
    ] {
        assert_eq!(magic(3, minor), Some(expected), "3.{minor}");
    }
    // Below the first row, and every other major (the engine's own executable included).
    for (major, minor) in [(3, 0), (3, 4), (0, 1), (1, 0), (2, 24), (4, 0)] {
        assert_eq!(magic(major, minor), None, "{major}.{minor}");
    }
}

fn saves_of(memory: &MemorySaves, data_magic: u16, executable: Option<u16>) -> Saves {
    Saves::new(Rc::new(memory.clone()))
        .with_encoding(WolfEncoding::Utf8)
        .with_title("Writer Test")
        .with_native_magic(Some(data_magic))
        .with_executable_magic(executable)
}

fn magic_of(memory: &MemorySaves, name: &str) -> u16 {
    let file = memory.file(name).expect("the save was written");
    let save = NativeSave::parse(&file).expect("a native save");
    save.with_encoding(WolfEncoding::Utf8)
        .native_stream()
        .expect("the stream reads under its own magic");
    NativeSave::parse(&file).unwrap().header.version_magic
}

/// A folder whose slot 1 is a save of `magic`, as another run wrote it.
fn folder_with(magic: u16) -> MemorySaves {
    let layout = StateLayout::from_magic(magic).expect("a decoded layout");
    let memory = MemorySaves::new();
    memory.write(
        SLOT_1,
        &first_save(layout, magic, WolfEncoding::Utf8, |_| {}),
    );
    memory
}

#[test]
fn a_full_save_takes_the_magic_of_the_first_source_that_names_one() {
    // (the base's magic, the data's, the executable's) -> (written, magic)
    let cases = [
        // The executable's, over a base of that magic: patched.
        (Some(0x91), 0x8A, Some(0x91), SaveWrite::Native, 0x91),
        // Over a base of another magic: rebuilt as the executable's.
        (Some(0x9E), 0x8A, Some(0x8F), SaveWrite::NativeRebuilt, 0x8F),
        // No executable: the base keeps its magic, whatever the data says.
        (Some(0x92), 0x8A, None, SaveWrite::Native, 0x92),
        (Some(0x9E), 0x8A, None, SaveWrite::Native, 0x9E),
        // Neither: the data's.
        (None, 0x8A, None, SaveWrite::NativeRebuilt, 0x8A),
        // The executable alone.
        (None, 0x8A, Some(0x92), SaveWrite::NativeRebuilt, 0x92),
        // A v2 game stays a v2 game, whatever executable sits beside it.
        (None, 0x7D, Some(0x91), SaveWrite::NativeRebuilt, 0x7D),
    ];
    for (base, data_magic, executable, written, magic) in cases {
        let context = format!("{base:x?} {data_magic:#x} {executable:x?}");
        let memory = base.map_or_else(MemorySaves::new, folder_with);
        let saves = saves_of(&memory, data_magic, executable);
        let mut data = fresh_game();
        if data_magic == 0x7D {
            data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
        }
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            written,
            "{context}"
        );
        assert_eq!(magic_of(&memory, SLOT_1), magic, "{context}");
    }
}

#[test]
fn a_v3191_to_v3202_build_gets_a_native_0x8c_save() {
    // v3.191 and v3.202 write 0x8C, the v3.05 layout without the later builds' fields.
    let memory = MemorySaves::new();
    let saves = saves_of(&memory, 0x8A, Some(0x8C));
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &fresh_game()),
        SaveWrite::NativeRebuilt
    );
    assert_eq!(magic_of(&memory, SLOT_1), 0x8C);
    assert!(NativeSave::parse(&memory.file(SLOT_1).unwrap()).is_ok());
}

#[test]
fn a_new_system_save_takes_its_magic_by_the_same_order() {
    for (folder, executable, magic) in [
        (Some(0x92), None, 0x92),
        (Some(0x92), Some(0x8F), 0x8F),
        (None, None, 0x8A),
        (None, Some(0x99), 0x99),
    ] {
        let context = format!("{folder:x?} {executable:x?}");
        let memory = folder.map_or_else(MemorySaves::new, folder_with);
        let saves = saves_of(&memory, 0x8A, executable);
        assert!(saves.set_int(0, SYSTEM_PATH, 2_000_005, 42), "{context}");
        assert_eq!(magic_of(&memory, SYSTEM_PATH), magic, "{context}");
    }
}

#[test]
fn command_222_restamps_only_a_file_newer_than_the_executable() {
    // (the file's magic, the executable's) -> the magic written back
    for (file, executable, written) in [
        (0x9E, Some(0x8F), 0x8F),
        (0x99, Some(0x92), 0x92),
        (0x8F, Some(0x92), 0x8F),
        (0x9E, None, 0x9E),
        // Another layout: left as it is.
        (0xA0, Some(0x9E), 0xA0),
    ] {
        let context = format!("{file:#x} {executable:x?}");
        let layout = StateLayout::from_magic(file).unwrap();
        let memory = MemorySaves::new();
        let first = first_save(layout, file, WolfEncoding::Utf8, |data| {
            data.variables.globals.insert(7, 1234);
        });
        memory.write(SYSTEM_PATH, &first);
        let saves = saves_of(&memory, 0x8A, executable);
        assert!(saves.set_int(0, SYSTEM_PATH, 2_000_005, 42), "{context}");
        assert_eq!(magic_of(&memory, SYSTEM_PATH), written, "{context}");
        assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_005), 42, "{context}");
        assert_eq!(saves.int(0, SYSTEM_PATH, 2_000_007), 1234, "{context}");
    }
}

/// Era-gated: v3.714 (`0x9F`) stores picture text with a 16-bit length like the builds before
/// it, v3.733 (`0xA0`) with a 32-bit one; both hold the extra system word.
#[test]
fn picture_text_has_a_32_bit_length_only_from_0xa0() {
    let picture = RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 1,
        source: PictureSource::Text(expand("HP 99", |_, _| None)),
        pattern: 0,
        look: Default::default(),
        z_order: 0,
        show_order: 1,
        traits: Default::default(),
    };
    let latest = first_save(StateLayout::Version300, 0xA0, WolfEncoding::Utf8, |data| {
        data.pictures = Some(vec![picture]);
    });
    let latest = NativeSave::parse(&latest)
        .unwrap()
        .with_encoding(WolfEncoding::Utf8);
    let older = latest.clone().with_version_magic(0x9F);
    assert_eq!(older.header.version_magic, 0x9F);
    // One picture: its length word is two bytes shorter, and nothing else differs in size.
    assert_eq!(older.state().len() + 2, latest.state().len());
    let stream: NativeStream = older.native_stream().expect("0x9F reads its own stream");
    assert_eq!(stream.write(), older.state());
    assert_eq!(stream.pictures.len(), 1);
}

/// Era-gated: before `0x93` (here `0x91`, v3.346) a character's strings carry no keys, so the
/// map events command 220 rebuilds must not write any, or 222 and 221 cannot read the save.
#[test]
fn commands_220_222_and_221_share_a_0x91_save_with_map_events() {
    let mut world = EventWorld {
        saves: saves_of(&MemorySaves::new(), 0x8A, Some(0x91)),
        ..EventWorld::default()
    };
    // Bank 0 is as long as system database type 14 has rows: 1000, so it holds `V[385]`.
    let mut system = test_system_database();
    let mut bank = system.types[0].clone();
    bank.data.resize(1000, bank.data[0].clone());
    system.types.resize(14, bank.clone());
    system.types.push(bank);
    world.databases.system = Some(system.into());
    let data = fresh_game();
    let events = [test_event(3, 1, 1, 0, Vec::new())];
    world.map_info.map_id = data.map_id;
    world.map_info.pages = MapEventPages::of_events(&events);
    world.map_info.events = vec![CharacterInfo {
        event: Some(EventInfo {
            id: 3,
            page: Some(0),
            trigger: 0,
            range: (0, 0),
            erased: false,
        }),
        direction: 2,
        ..CharacterInfo::default()
    }];
    world.map_info.graphics = vec!["CharaChip/A.png".to_owned()];
    world.map_info.grid = Arc::new(MapGrid {
        size: (2, 2),
        layers: 3,
        tiles: (0..12).collect(),
        tileset: data.tileset,
        ..MapGrid::default()
    });
    world.variables.set_int(SCOPE, 2_000_000, 9876);
    world.variables.set_string(3_000_000, "inn");
    let world = run_to_end(
        &[
            command(220, &[0, 2]),
            command(222, &[2_000_000, 2, 2_000_385, 0]),
            command(222, &[3_000_000, 2, 3_000_001, 0]),
            command(221, &[2_000_001, 2, 2_000_385, 0]),
            command(221, &[3_000_002, 2, 3_000_001, 0]),
        ],
        world,
    );
    assert_eq!(v(&world, 1), 9876);
    assert_eq!(world.variables.string(2), "inn");
}
