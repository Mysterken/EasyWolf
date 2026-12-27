//! The native save writer on the saves the engine makes itself: a save loaded and saved again
//! with no change gives the base's stream back, and a change to one engine-owned value changes
//! only that field. Each build's base is the first save the engine writes for it, grown with the
//! map events and the changeable database a running game holds.

use std::collections::BTreeMap;
use std::rc::Rc;

use wolf_core::native_stream::{CdbRow, CdbType, EventTail, MapEvent, NativeStream, RawText};
use wolf_core::party::Party;
use wolf_core::save::{
    DEFAULT_SAVE_PATH, MapTiles, MapTileset, NativeSave, NativeSkip, SYSTEM_PLAY_TIME, SaveData,
    SaveFiles, SaveWrite, Saves, StateLayout,
};
use wolf_core::screen::MapZoom;
use wolf_core::{FollowerPlace, HalfPoint, MemorySaves};
use wolf_parsers::{DbRawDataRow, DbTypeDat, WolfEncoding, WolfString};

const SLOT: &str = "Save/SaveData01.sav";

/// The builds with a native stream: the layout, the version magic the writer is told and the
/// encoding of the game's text.
pub(crate) const BUILDS: [(StateLayout, u16, WolfEncoding); 4] = [
    (StateLayout::Version300Utf8, 0x9B, WolfEncoding::Utf8),
    (StateLayout::Version224, 0x9E, WolfEncoding::Utf8),
    (StateLayout::Version300, 0xA0, WolfEncoding::Utf8),
    (StateLayout::Version200, 0x7D, WolfEncoding::ShiftJis),
];

/// A slot save of a decoded layout, with what the game says of itself.
pub(crate) struct Slot {
    pub(crate) name: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) layout: StateLayout,
    pub(crate) encoding: WolfEncoding,
    pub(crate) magic: u16,
}

/// One slot save per build.
pub(crate) fn slots() -> Vec<Slot> {
    BUILDS
        .iter()
        .map(|&(layout, magic, encoding)| slot(layout, magic, encoding))
        .collect()
}

/// The save a game of the build writes first, on an empty save folder (so the engine rebuilds the
/// map from a two by two grid), after `edit` changed the state it saves.
pub(crate) fn first_save(
    layout: StateLayout,
    magic: u16,
    encoding: WolfEncoding,
    edit: impl FnOnce(&mut SaveData),
) -> Vec<u8> {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone()))
        .with_encoding(encoding)
        .with_title("Writer Test")
        .with_native_magic(Some(magic));
    let mut data = fresh_game();
    if layout == StateLayout::Version200 {
        // The v2 record names the 15 autotile chips of its tileset.
        data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
    }
    edit(&mut data);
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::NativeRebuilt
    );
    memory.file(SLOT).expect("the slot was written")
}

/// The first save of the build with three map events, ten self variables of an event of map 3,
/// nine global strings, a common event with self values and two types of the changeable database
/// added to its stream: what a running game holds beyond a fresh one.
fn slot(layout: StateLayout, magic: u16, encoding: WolfEncoding) -> Slot {
    let bytes = first_save(layout, magic, encoding, |data| {
        data.variables.system.insert(SYSTEM_PLAY_TIME, 45);
    });
    let first = NativeSave::parse(&bytes)
        .expect("a native save")
        .with_encoding(encoding);
    let mut stream = first.native_stream().expect("a stream");
    grow(&mut stream, encoding);
    let grown = NativeSave::new(first.header.clone(), stream.write(), first.keys)
        .with_container(first.container);
    Slot {
        name: format!("{layout:?}"),
        bytes: grown.to_bytes(),
        layout,
        encoding,
        magic,
    }
}

/// What a running game holds beyond a fresh one.
fn grow(stream: &mut NativeStream, encoding: WolfEncoding) {
    let text = |s: &str| RawText::from_text(s, encoding);
    let extended = matches!(
        stream.layout,
        StateLayout::Version224 | StateLayout::Version300
    );
    for id in 0..3 {
        let mut character = stream.hero_block.hero.clone();
        character.id = id;
        character.half_tile = (10 + 2 * id, 12);
        character.graphic = text("CharaChip/Door.png");
        stream.map.events.push(MapEvent {
            character,
            tail: extended.then(|| EventTail {
                flag: 0,
                name: RawText(Vec::new()),
            }),
        });
    }
    // A table holds at least what the test addresses; a longer one of the build stays.
    fn at_least<T: Clone>(list: &mut Vec<T>, len: usize, filler: T) {
        if list.len() < len {
            list.resize(len, filler);
        }
    }
    let variables = &mut stream.variables;
    at_least(&mut variables.map_selves, 4, Vec::new());
    variables.map_selves[3] = vec![vec![0; 10]];
    at_least(&mut variables.strings, 9, text(""));
    at_least(&mut variables.common_ints, 4, Vec::new());
    variables.common_ints[3] = vec![0; 3];
    at_least(&mut variables.common_strings, 4, Vec::new());
    variables.common_strings[3] = vec![text(""); 6];
    // A type holding the party's numbers, and an actor type with a name and a level.
    stream.cdb = vec![
        CdbType {
            unknown1: 0,
            unknown2: None,
            index_infos: vec![1000, 1001],
            rows: vec![CdbRow {
                ints: vec![0, 12],
                strings: Vec::new(),
            }],
        },
        CdbType {
            unknown1: 0,
            unknown2: None,
            index_infos: vec![2000, 1000],
            rows: (0..3)
                .map(|row| CdbRow {
                    ints: vec![row + 1],
                    strings: vec![text(&format!("Actor {row}"))],
                })
                .collect(),
        },
    ];
}

/// A `Saves` over memory holding `bytes` as slot 1.
fn saves_with(slot: &Slot) -> (MemorySaves, Saves) {
    let memory = MemorySaves::new();
    memory.write(SLOT, &slot.bytes);
    let saves = Saves::new(Rc::new(memory.clone()))
        .with_encoding(slot.encoding)
        .with_native_magic(Some(slot.magic));
    (memory, saves)
}

fn stream_of(bytes: &[u8], encoding: WolfEncoding) -> NativeStream {
    NativeSave::parse(bytes)
        .expect("a native save")
        .with_encoding(encoding)
        .native_stream()
        .expect("a stream")
}

/// Loads slot 1 and saves it again as slot 2, no change; the stream written.
fn save_again(slot: &Slot) -> (SaveWrite, NativeStream, SaveData) {
    let (memory, saves) = saves_with(slot);
    let data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
    let outcome = saves.write_save(2, DEFAULT_SAVE_PATH, &data);
    let written = memory.file("Save/SaveData02.sav").expect("written");
    (outcome, stream_of(&written, slot.encoding), data)
}

fn known_gaps() -> BTreeMap<&'static str, Vec<&'static str>> {
    BTreeMap::new()
}

#[test]
fn a_loaded_save_saved_again_gives_the_base_back_per_layout() {
    let slots = slots();
    // Per layout, the fields that differ and in how many saves.
    let mut report: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut counted: BTreeMap<String, usize> = BTreeMap::new();
    let results: Vec<(String, SaveWrite, String, Vec<String>)> = slots
        .iter()
        .map(|slot| {
            let layout = format!("{:?}", slot.layout);
            let (outcome, written, _) = save_again(slot);
            let base = stream_of(&slot.bytes, slot.encoding);
            let diffs = base.differences(&written);
            (layout, outcome, slot.name.clone(), diffs)
        })
        .collect();
    for (layout, outcome, slot_name, diffs) in results {
        assert_eq!(outcome, SaveWrite::Native, "{slot_name}");
        *counted.entry(layout.clone()).or_default() += 1;
        for name in diffs {
            *report
                .entry(layout.clone())
                .or_default()
                .entry(name)
                .or_default() += 1;
        }
    }
    for (layout, count) in &counted {
        eprintln!("{layout}: {count} saves");
        for (field, saves) in report.get(layout).into_iter().flatten() {
            eprintln!("   differs: {field} (in {saves})");
        }
    }
    // The gaps known today are listed here: a field outside them differing,
    // or one of them closing, fails the test.
    assert_eq!(
        report
            .iter()
            .map(|(layout, fields)| (layout.as_str(), fields.keys().map(String::as_str).collect()))
            .collect::<BTreeMap<_, Vec<_>>>(),
        known_gaps(),
        "fields that differ after saving a loaded save again: {report:#?}"
    );
}

#[test]
fn a_save_without_a_base_or_with_another_map_stays_a_snapshot() {
    let slot = slots().into_iter().next().expect("a slot");
    let (memory, saves) = saves_with(&slot);
    let data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
    // The unknown build: no native save at all.
    let unknown = saves.clone().with_native_magic(None);
    assert_eq!(
        unknown.write_save(2, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Snapshot(NativeSkip::UnknownBuild)
    );
    // Another map than the base's.
    let mut elsewhere = data.clone();
    elsewhere.map_id += 1;
    assert_eq!(
        saves.write_save(2, DEFAULT_SAVE_PATH, &elsewhere),
        SaveWrite::Snapshot(NativeSkip::Map)
    );
    // Other map events than the base's.
    let mut other_events = data.clone();
    other_events.events.pop();
    assert_eq!(
        saves.write_save(2, DEFAULT_SAVE_PATH, &other_events),
        SaveWrite::Snapshot(NativeSkip::Events)
    );
    // A snapshot of variables is not a running game.
    let mut snapshot = data.clone();
    snapshot.camera = None;
    assert_eq!(
        saves.write_save(2, DEFAULT_SAVE_PATH, &snapshot),
        SaveWrite::Snapshot(NativeSkip::NoGameState)
    );
    // A base of another build. A v3 game learns its build from the executable; without one
    // the base's own magic would stand.
    let other_build = saves
        .clone()
        .with_native_magic(Some(slot.magic ^ 1))
        .with_executable_magic((slot.magic >= 0x8A).then_some(slot.magic ^ 1));
    assert_eq!(
        other_build.write_save(2, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Snapshot(NativeSkip::Layout)
    );
    // No base: the game was not loaded from a save and the folder has none.
    let empty = Saves::new(Rc::new(MemorySaves::new()))
        .with_encoding(slot.encoding)
        .with_native_magic(Some(slot.magic));
    let mut fresh = data.clone();
    fresh.native_base = Default::default();
    assert_eq!(
        empty.write_save(2, DEFAULT_SAVE_PATH, &fresh),
        SaveWrite::Snapshot(NativeSkip::NoBase)
    );
    // The folder's newest native save serves as the base.
    assert_eq!(
        saves.write_save(3, DEFAULT_SAVE_PATH, &fresh),
        SaveWrite::Native
    );
    // A slot that cannot be named is not written.
    assert_eq!(
        saves.write_save(-1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Failed
    );
    // Nothing was written for it, so nothing was lost either.
    assert!(memory.file("Save/SaveData-1.sav").is_none());
}

/// The fields of two saves' data that differ.
fn data_diff(a: &SaveData, b: &SaveData) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut field = |name: &'static str, same: bool| {
        if !same {
            out.push(name);
        }
    };
    field("variables", a.variables == b.variables);
    field("common_selves", a.common_selves == b.common_selves);
    field("party", a.party == b.party);
    field("map_id", a.map_id == b.map_id);
    field("position", a.position == b.position);
    field("direction", a.direction == b.direction);
    field("bgm_number", a.bgm_number == b.bgm_number);
    field("bgm_file", a.bgm_file == b.bgm_file);
    field("events", a.events == b.events);
    field("cdb", a.cdb == b.cdb);
    field("pictures", a.pictures == b.pictures);
    field("camera", a.camera == b.camera);
    field("tiles", a.tiles == b.tiles);
    out
}

/// One change to what the engine holds, the fields of the stream it must
/// change (as [`diff`] names them), and a check of the written stream.
struct Change {
    what: &'static str,
    apply: fn(&mut SaveData),
    fields: &'static [&'static str],
    check: fn(&NativeStream),
}

/// Every kind of change one engine value can make, checked on `slot`.
fn check_each_change(slot: &Slot) {
    let base = stream_of(&slot.bytes, slot.encoding);
    assert_eq!(base.map.events[0].character.id, 0, "the map's first event");
    let changes = [
        Change {
            what: "camera",
            apply: |data| data.camera = data.camera.map(|(x, y)| (x + 4, y)),
            fields: &["camera"],
            check: |s| assert_eq!(s.map.camera.0 % 4, 0),
        },
        Change {
            what: "a map tile",
            apply: |data| {
                data.tiles = Some(MapTiles {
                    size: (2, 2, 3),
                    ids: (12..24).collect(),
                });
            },
            fields: &["tiles"],
            check: |s| assert_eq!(s.map.tiles[11], 23),
        },
        Change {
            what: "an event's position",
            apply: |data| data.events[0].position.0 += 1,
            fields: &["event 0: half-tile x"],
            check: |_| {},
        },
        Change {
            what: "an event's graphic",
            apply: |data| data.events[0].graphic = "CharaChip/Other.png".into(),
            fields: &["event 0: graphic"],
            check: |_| {},
        },
        Change {
            what: "an event's facing",
            apply: |data| data.events[0].direction = 8,
            fields: &["event 0: direction"],
            check: |s| assert_eq!(s.map.events[0].character.direction, 8),
        },
        Change {
            what: "the hero's tile",
            apply: |data| data.position.0 += 1,
            fields: &[
                "hero: half-tile x",
                "follower -3: half-tile x",
                "follower -4: half-tile x",
                "follower -5: half-tile x",
                "follower -6: half-tile x",
                "follower -7: half-tile x",
                "followers",
            ],
            check: |s| {
                let hero = s.hero_block.hero.half_tile;
                assert!(s.hero_block.followers.iter().all(|f| f.half_tile == hero));
            },
        },
        Change {
            what: "the hero's facing",
            apply: |data| data.direction = 6,
            fields: &["hero: direction"],
            check: |s| assert_eq!(s.hero_block.hero.direction, 6),
        },
        Change {
            what: "the leader's sprite",
            apply: |data| {
                let mut sprites: [String; 6] = Default::default();
                sprites[0] = "CharaChip/Leader.png".into();
                data.party = Party::from_sprites(sprites);
            },
            fields: &["hero: graphic"],
            check: |_| {},
        },
        Change {
            what: "a self variable of a map event",
            apply: |data| {
                data.variables.self_vars.insert((3, 0), [9; 10]);
            },
            fields: &["variables: self variables of maps"],
            check: |s| assert_eq!(s.variables.map_selves[3][0], [9; 10]),
        },
        Change {
            what: "a global number",
            apply: |data| {
                data.variables.globals.insert(1, 77);
            },
            fields: &["variables: banks"],
            check: |s| assert_eq!(s.variables.banks[0][1], 77),
        },
        Change {
            what: "a global string",
            apply: |data| {
                data.variables.strings.insert(2, "changed".into());
            },
            fields: &["variables: strings"],
            check: |_| {},
        },
        Change {
            what: "a common event's self number",
            apply: |data| {
                data.common_selves.get_mut(3).set_int(1, 42);
            },
            fields: &["variables: common event numbers"],
            check: |s| assert_eq!(s.variables.common_ints[3][1], 42),
        },
        Change {
            what: "a common event's self string",
            apply: |data| {
                data.common_selves.get_mut(3).set_string(5, "note");
            },
            fields: &["variables: common event strings"],
            check: |_| {},
        },
        Change {
            what: "the music",
            apply: |data| data.bgm_file = "BGM/Other.ogg".into(),
            fields: &["system: +0xa40"],
            check: |_| {},
        },
        Change {
            what: "the play time",
            apply: |data| {
                *data
                    .variables
                    .system
                    .get_or_insert_with(SYSTEM_PLAY_TIME, i32::default) += 5;
            },
            fields: &["system: +0x8d0", "system: +0xa00"],
            // The frames read as the seconds the engine holds.
            check: |s| {
                assert_eq!(
                    s.system.play_frames().unwrap() / 60,
                    s.system.play_seconds().unwrap()
                );
            },
        },
        Change {
            what: "a number of the changeable database",
            apply: |data| {
                let cdb = data.cdb.as_mut().unwrap();
                let ty = cdb
                    .iter_mut()
                    .find(|ty| !ty.rows.is_empty() && !ty.rows[0].int_values.is_empty());
                ty.unwrap().rows[0].int_values[0] += 1;
            },
            fields: &["cdb"],
            check: |_| {},
        },
        Change {
            what: "a string of the changeable database",
            apply: |data| {
                let cdb = data.cdb.as_mut().unwrap();
                let ty = cdb
                    .iter_mut()
                    .find(|ty| !ty.rows.is_empty() && !ty.rows[0].string_values.is_empty());
                ty.unwrap().rows[0].string_values[0] = WolfString::new("Changed");
            },
            fields: &["cdb"],
            check: |_| {},
        },
    ];
    let (memory, saves) = saves_with(slot);
    let data = saves.load(1, DEFAULT_SAVE_PATH).unwrap();
    for change in &changes {
        let mut changed = data.clone();
        (change.apply)(&mut changed);
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &changed),
            SaveWrite::Native,
            "{}: {}",
            slot.name,
            change.what
        );
        let written = memory.file("Save/SaveData02.sav").unwrap();
        let stream = stream_of(&written, slot.encoding);
        let mut expected: Vec<_> = change.fields.iter().map(|s| (*s).to_owned()).collect();
        let mut actual = base.differences(&stream);
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected, "{}: {}", slot.name, change.what);
        (change.check)(&stream);
        // The save reads back as what was written (the load keeps no music name).
        let mut reloaded = saves.load(2, DEFAULT_SAVE_PATH).expect(change.what);
        if changed.bgm_file != reloaded.bgm_file {
            // A native load does not restore the music name either.
            reloaded.bgm_file.clone_from(&changed.bgm_file);
        }
        assert_eq!(
            data_diff(&reloaded, &changed),
            Vec::<&str>::new(),
            "{}: {}: what a load gives differs from what was saved",
            slot.name,
            change.what
        );
    }
}

#[test]
fn an_engine_value_changed_changes_only_its_field() {
    // The `0x7D` record keeps its system block whole: its own fields have their tests below.
    for slot in slots()
        .iter()
        .filter(|slot| slot.layout != StateLayout::Version200)
    {
        check_each_change(slot);
    }
}

/// The play time is written to (seconds) and (frames, 60 to the second), and a
/// load gives system variable 29 back.
#[test]
fn the_play_time_is_written_in_seconds_and_frames_and_loads_back() {
    // The `0x7D` record keeps seconds only, no frames: it has its own test below.
    let test_slots: Vec<Slot> = slots()
        .into_iter()
        .filter(|slot| slot.layout != StateLayout::Version200)
        .collect();
    test_slots.iter().for_each(|slot| {
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let base_seconds = data.variables.system[&SYSTEM_PLAY_TIME];
        assert_eq!(
            Some(base_seconds),
            stream_of(&slot.bytes, slot.encoding).system.play_seconds(),
            "{}: the load takes variable 29 from +0x8d0",
            slot.name
        );
        // The same seconds write nothing: is not derived from its field (they differ in a
        // capture at 45 updates a second).
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &data),
            SaveWrite::Native
        );
        let rewritten = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        let base = stream_of(&slot.bytes, slot.encoding);
        assert_eq!(rewritten.system.play_seconds(), base.system.play_seconds());
        assert_eq!(rewritten.system.play_frames(), base.system.play_frames());

        // Two hours and a bit: 7321 seconds.
        data.variables.system.insert(SYSTEM_PLAY_TIME, 7321);
        saves.write_save(2, DEFAULT_SAVE_PATH, &data);
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        assert_eq!(written.system.play_seconds(), Some(7321), "{}", slot.name);
        assert_eq!(
            written.system.play_frames(),
            Some(7321 * 60),
            "{}",
            slot.name
        );
        let loaded = saves.load(2, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(
            loaded.variables.system.get(&SYSTEM_PLAY_TIME),
            Some(&7321),
            "{}",
            slot.name
        );
    });
}

/// A hero moved to another tile takes all five followers to its half-tile, as
/// a transfer does in `Game.exe`, whatever trail the base held, and the
/// followers wear the party's sprites, so a load gives the party back.
#[test]
fn a_moved_hero_takes_every_follower_to_its_tile_and_they_wear_the_partys_sprites() {
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        data.position.0 += 1;
        let mut sprites: [String; 6] = std::array::from_fn(|k| data.party.sprite(k).to_owned());
        sprites[1] = "CharaChip/Friend.png".into();
        data.party = Party::from_sprites(sprites);
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &data),
            SaveWrite::Native,
            "{}",
            slot.name
        );
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        let hero = written.hero_block.hero.half_tile;
        assert_eq!(written.hero_block.followers.len(), 5, "{}", slot.name);
        for (index, follower) in written.hero_block.followers.iter().enumerate() {
            assert_eq!(follower.half_tile, hero, "{}", slot.name);
            let wanted = data.party.sprite(index + 1);
            assert_eq!(
                follower.graphic.text(slot.encoding),
                wanted,
                "{} follower {index}",
                slot.name
            );
        }
        // And a load reads the party back from the stream.
        let reloaded = saves
            .load(2, DEFAULT_SAVE_PATH)
            .expect("the new slot loads");
        assert_eq!(reloaded.party, data.party, "{}", slot.name);
    });
}

/// Followers whose places the data names stay there in the stream, whether or not the hero
/// moved, and a load reads the same places back: the party is not put on the hero.
#[test]
fn followers_stand_where_the_data_puts_them_and_a_load_reads_them_back() {
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        data.position.0 += 1;
        let hero = (data.position.0 * 2, data.position.1 * 2);
        data.hero_half_tile = Some(HalfPoint {
            x: hero.0,
            y: hero.1,
        });
        data.followers = (0..5)
            .map(|k| FollowerPlace {
                position: HalfPoint {
                    x: hero.0 - 3 - k,
                    y: hero.1 + (k % 2),
                },
                direction: if k % 2 == 0 { 6 } else { 4 },
            })
            .collect();
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &data),
            SaveWrite::Native,
            "{}",
            slot.name
        );
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        for (follower, place) in written.hero_block.followers.iter().zip(&data.followers) {
            assert_eq!(
                follower.half_tile,
                (place.position.x, place.position.y),
                "{}",
                slot.name
            );
            assert_eq!(
                follower.direction,
                i16::from(place.direction),
                "{}",
                slot.name
            );
        }
        let reloaded = saves
            .load(2, DEFAULT_SAVE_PATH)
            .expect("the new slot loads");
        assert_eq!(reloaded.followers, data.followers, "{}", slot.name);
    });
}

/// A hero standing on an odd half tile is written there, not rounded to its tile's first half,
/// and a load reads the same half tile back.
#[test]
fn the_heros_half_tile_is_written_and_read_back() {
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let before = data
            .hero_half_tile
            .expect("a native load holds the half tile");
        let odd = HalfPoint {
            x: before.x + 3,
            y: before.y + 1,
        };
        data.hero_half_tile = Some(odd);
        data.position = (odd.x.div_euclid(2), odd.y.div_euclid(2));
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &data),
            SaveWrite::Native,
            "{}",
            slot.name
        );
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        assert_eq!(
            written.hero_block.hero.half_tile,
            (odd.x, odd.y),
            "{}",
            slot.name
        );
        let reloaded = saves
            .load(2, DEFAULT_SAVE_PATH)
            .expect("the new slot loads");
        assert_eq!(reloaded.hero_half_tile, Some(odd), "{}", slot.name);
    });
}

/// The hero's move speed is written to the stream's hero block and a load reads it back: a route
/// (command 29) changes it, and a game-over event can leave it at 1, which a
/// Continue has to replace with the speed the save held.
#[test]
fn the_heros_move_speed_is_written_and_read_back() {
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let before = data.hero_move_speed.expect("a native load holds the speed");
        let wanted = if before == 1 { 5 } else { 1 };
        data.hero_move_speed = Some(wanted);
        assert_eq!(
            saves.write_save(2, DEFAULT_SAVE_PATH, &data),
            SaveWrite::Native,
            "{}",
            slot.name
        );
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        assert_eq!(
            written.hero_block.hero.raw_counters.bytes[2..4],
            i16::from(wanted).to_le_bytes(),
            "{}",
            slot.name
        );
        let reloaded = saves
            .load(2, DEFAULT_SAVE_PATH)
            .expect("the new slot loads");
        assert_eq!(reloaded.hero_move_speed, Some(wanted), "{}", slot.name);
    });
}

/// The forced route the hero is on is written with its flag and a load reads it back; a save
/// made after it ended drops the flag, so the loaded hero is not held again. The `0x7D` layout
/// keeps neither.
#[test]
fn the_heros_forced_route_is_written_and_read_back() {
    let route = wolf_core::SavedRoute {
        route: wolf_parsers::MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 1,
            commands: vec![
                wolf_parsers::RouteCommand {
                    id: 29,
                    args: vec![2],
                },
                wolf_parsers::RouteCommand {
                    id: 36,
                    args: Vec::new(),
                },
            ],
        },
        index: 1,
    };
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (_memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let keeps_routes = slot.layout != StateLayout::Version200;
        for wanted in [Some(route.clone()), None] {
            data.hero_route = wanted.clone().map(Box::new);
            assert_eq!(
                saves.write_save(2, DEFAULT_SAVE_PATH, &data),
                SaveWrite::Native,
                "{}",
                slot.name
            );
            data = saves
                .load(2, DEFAULT_SAVE_PATH)
                .expect("the new slot loads");
            let expected = wanted.filter(|_| keeps_routes);
            assert_eq!(
                data.hero_route.as_deref(),
                expected.as_ref(),
                "{}",
                slot.name
            );
        }
    });
}

/// A map event's forced route is written and read back like the hero's, and a save made after it
/// ended drops the flag.
#[test]
fn a_map_events_forced_route_is_written_and_read_back() {
    let route = wolf_core::SavedRoute {
        route: wolf_parsers::MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 1,
            commands: vec![wolf_parsers::RouteCommand {
                id: 36,
                args: Vec::new(),
            }],
        },
        index: 0,
    };
    let all_slots = slots();
    all_slots.iter().for_each(|slot| {
        let (_memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        if data.events.is_empty() {
            return;
        }
        let keeps_routes = slot.layout != StateLayout::Version200;
        for wanted in [Some(route.clone()), None] {
            data.events[0].forced_route = wanted.clone();
            assert_eq!(
                saves.write_save(2, DEFAULT_SAVE_PATH, &data),
                SaveWrite::Native,
                "{}",
                slot.name
            );
            data = saves
                .load(2, DEFAULT_SAVE_PATH)
                .expect("the new slot loads");
            assert_eq!(
                data.events[0].forced_route,
                wanted.filter(|_| keeps_routes),
                "{}",
                slot.name
            );
        }
    });
}

/// E2c: a bank's length is a constant of the game. A number beyond a bank,
/// or in a bank the base lacks, is not written (the bank keeps the base's
/// length) and the write reports it.
#[test]
fn a_number_beyond_a_bank_is_not_written_and_is_reported() {
    let slots = slots();
    let mut layouts = std::collections::BTreeSet::new();
    for slot in &slots {
        // One save per layout is enough.
        if !layouts.insert(format!("{:?}", slot.layout)) {
            continue;
        }
        let base = stream_of(&slot.bytes, slot.encoding);
        let lengths: Vec<usize> = base.variables.banks.iter().map(Vec::len).collect();
        let (memory, saves) = saves_with(slot);
        let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let beyond = u32::try_from(lengths[0]).unwrap();
        let lacking = u32::try_from(lengths.len()).unwrap() * 100_000 + 1;
        data.variables.globals.insert(beyond, 7);
        data.variables.globals.insert(lacking, 9);
        // A zero beyond the end is what the bank reads anyway.
        data.variables.globals.insert(beyond + 1, 0);
        let (outcome, report) = saves.write_save_reported(2, DEFAULT_SAVE_PATH, &data);
        assert_eq!(outcome, SaveWrite::Native, "{}", slot.name);
        let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
        assert_eq!(
            written
                .variables
                .banks
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            lengths,
            "{}: the banks' lengths",
            slot.name
        );
        assert!(
            !base
                .differences(&written)
                .contains(&"variables: banks".to_owned()),
            "{}: the lost numbers changed a bank",
            slot.name
        );
        assert_eq!(
            report.unwritten,
            [
                wolf_core::native_patch::UnwrittenNumber {
                    number: beyond,
                    bank_length: Some(lengths[0]),
                },
                wolf_core::native_patch::UnwrittenNumber {
                    number: lacking,
                    bank_length: None,
                },
            ],
            "{}",
            slot.name
        );
        let named = report.differences();
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(named[0].contains(&format!("V[{beyond}] is beyond bank 0")));
        assert!(
            named[1].contains("bank 10, which the base lacks"),
            "{named:?}"
        );
    }
}

/// The case E2b found: V[200] on the Sample Game, whose bank 0 has 18 entries,
/// made the writer grow the bank to 201.
#[test]
fn v_200_on_the_sample_game_leaves_bank_0_at_18_entries() {
    let slot = slots()
        .into_iter()
        .find(|slot| slot.layout == StateLayout::Version224)
        .expect("the Sample build's slot");
    let (memory, saves) = saves_with(&slot);
    let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
    data.variables.globals.insert(200, 5);
    let (outcome, report) = saves.write_save_reported(2, DEFAULT_SAVE_PATH, &data);
    assert_eq!(outcome, SaveWrite::Native);
    let written = stream_of(&memory.file("Save/SaveData02.sav").unwrap(), slot.encoding);
    let lengths: Vec<_> = written.variables.banks.iter().map(Vec::len).collect();
    assert_eq!(lengths, [18, 4, 5, 4, 1, 1, 1, 1, 1, 10]);
    assert_eq!(
        report.differences(),
        ["variables: V[200] is beyond bank 0 (18 entries)"]
    );
}

/// The engine lists 32 slots ahead of the chip tiles. A stream that names 15 autotiles holds
/// its own 16 slots and then the chips'; one of 31 holds all of them.
#[test]
fn the_flags_of_a_save_cover_the_slots_its_stream_has() {
    let listed: Vec<i32> = (0..48).collect();
    let short: Vec<i32> = (0..16).chain(32..48).collect();
    for (magic, autotiles, expected) in [
        (0x7D, 15, &short),
        (0x7F, 15, &short),
        (0x80, 15, &short),
        (0x9E, 31, &listed),
    ] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(WolfEncoding::ShiftJis)
            .with_native_magic(Some(magic));
        let mut data = fresh_game();
        if let Some(tileset) = &mut data.tileset {
            tileset.autotile_chips = vec![String::new(); autotiles];
            tileset.passability.clone_from(&listed);
        }
        let stored = || {
            let save = NativeSave::parse(&memory.file(SLOT).expect("the slot was written"))
                .expect("a native save");
            save.native_stream().expect("a stream").map.tag_table
        };
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt
        );
        assert_eq!(&stored(), expected, "{magic:#x}");
        // Written again over itself, on the same map, the table stays.
        saves.write_save(1, DEFAULT_SAVE_PATH, &data);
        assert_eq!(&stored(), expected, "{magic:#x}");
    }
}

/// The state of a game that has never been saved, on a two by two map.
pub(crate) fn fresh_game() -> SaveData {
    let party = Party::from_sprites(["CharaChip/Hero.png", "", "", "", "", ""].map(str::to_owned));
    SaveData {
        map_id: 1,
        position: (3, 4),
        direction: 4,
        camera: Some((160, 240)),
        party,
        tiles: Some(MapTiles {
            size: (2, 2, 3),
            ids: (0..12).collect(),
        }),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec!["MapChip/Auto.png".to_owned(); 31],
            passability: vec![0, 1, 2],
        }),
        ..SaveData::default()
    }
}

/// A game that has never been saved: no loaded save and an empty save folder. The writer starts from a fresh
/// stream of the build, and the first patch rebuilds its map.
#[test]
fn a_fresh_game_without_prior_saves_produces_native_rebuilt() {
    let encoding = WolfEncoding::Utf8;
    for (layout, magic, bank_0_len) in [
        (StateLayout::Version300Utf8, 0x9B, 999),
        (StateLayout::Version224, 0x9E, 18),
        (StateLayout::Version300, 0xA0, 18),
    ] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(encoding)
            .with_title("Fresh Game")
            .with_native_magic(Some(magic));
        let mut data = fresh_game();
        data.variables.globals.insert(5, 77);

        let name = format!("{layout:?}");
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt,
            "{name}"
        );
        let bytes = memory.file(SLOT).expect("the slot was written");
        let save = NativeSave::parse(&bytes)
            .expect("a native save")
            .with_encoding(encoding);
        assert_eq!(save.header.title(), "Fresh Game", "{name}");
        assert_eq!(save.header.version_magic, magic, "{name}");
        let stream = save.native_stream().expect("a stream");
        assert_eq!(stream.layout, layout, "{name}");
        assert_eq!(stream.map.id, 1, "{name}");
        assert_eq!(stream.map.camera, (160, 240), "{name}");
        assert_eq!(stream.map.size, (2, 2, 3), "{name}");
        assert_eq!(stream.map.tiles, (0..12).collect::<Vec<_>>(), "{name}");
        assert_eq!(stream.map.tag_table, [0, 1, 2], "{name}");
        let hero = &stream.hero_block.hero;
        assert_eq!(hero.half_tile, (6, 8), "{name}");
        assert_eq!(hero.direction, 4, "{name}");
        assert_eq!(hero.graphic.text(encoding), "CharaChip/Hero.png", "{name}");
        // The followers stand with the hero.
        assert_eq!(stream.hero_block.followers.len(), 5, "{name}");
        assert!(
            stream
                .hero_block
                .followers
                .iter()
                .all(|follower| follower.half_tile == (6, 8)),
            "{name}"
        );
        assert_eq!(stream.variables.banks[0].len(), bank_0_len, "{name}");
        assert_eq!(stream.variables.banks[0][5], 77, "{name}");
        // Nothing the engine did not write is left unread.
        assert_eq!(stream.trailer, [0x19], "{name}");

        // The save reads back as the game's own state.
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(loaded.map_id, 1, "{name}");
        assert_eq!(loaded.position, (3, 4), "{name}");
        assert_eq!(loaded.variables.globals.get(&5), Some(&77), "{name}");
    }
}

/// Without the map's tiles and tileset the rebuild has nothing to build from,
/// and a build whose layout is not decoded has no fresh stream: the engine's
/// snapshot is saved.
#[test]
fn a_fresh_game_that_cannot_be_rebuilt_stays_a_snapshot() {
    let data = SaveData {
        camera: Some((0, 0)),
        ..SaveData::default()
    };
    let write = |magic| {
        Saves::new(Rc::new(MemorySaves::new()))
            .with_native_magic(Some(magic))
            .write_save(1, DEFAULT_SAVE_PATH, &data)
    };
    assert_eq!(write(0x9E), SaveWrite::Snapshot(NativeSkip::NoBase));
    let mut with_map = data.clone();
    with_map.tiles = Some(MapTiles {
        size: (0, 0, 0),
        ids: Vec::new(),
    });
    with_map.tileset = Some(MapTileset {
        chip: String::new(),
        autotile_chips: Vec::new(),
        passability: Vec::new(),
    });
    // The `0x7D` layout has a fresh stream and rebuilds its map from the engine's.
    let saves = Saves::new(Rc::new(MemorySaves::new())).with_native_magic(Some(0x7D));
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &data),
        SaveWrite::Snapshot(NativeSkip::NoBase)
    );
    // A tileset that does not name the 15 chips of the record is refused.
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &with_map),
        SaveWrite::Snapshot(NativeSkip::Map)
    );
    let mut with_chips = with_map.clone();
    if let Some(tileset) = &mut with_chips.tileset {
        tileset.autotile_chips = vec![String::new(); 15];
    }
    assert_eq!(
        saves.write_save(1, DEFAULT_SAVE_PATH, &with_chips),
        SaveWrite::NativeRebuilt
    );
}

/// The game's system database declares the capacities of the ten banks
/// (types 14 to 23), and a fresh save is sized by them, not by the build.
#[test]
fn a_fresh_game_sizes_its_banks_by_the_capacities_it_declares() {
    let declared = [50, 10, 5, 4, 1, 1, 1, 1, 1, 20];
    for magic in [0x9B, 0x9E, 0xA0] {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(WolfEncoding::Utf8)
            .with_native_magic(Some(magic));
        let mut data = fresh_game();
        data.bank_capacities = Some(declared);
        data.variables.globals.insert(49, 7);
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt,
            "{magic:#x}"
        );
        let save = NativeSave::parse(&memory.file(SLOT).unwrap()).expect("a native save");
        let stream = save.native_stream().expect("a stream");
        let lengths: Vec<_> = stream.variables.banks.iter().map(Vec::len).collect();
        assert_eq!(lengths, declared, "{magic:#x}");
        // A number in the declared range is written, not dropped.
        assert_eq!(stream.variables.banks[0][49], 7, "{magic:#x}");

        // Without declared capacities the build's own stand.
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(WolfEncoding::Utf8)
            .with_native_magic(Some(magic));
        saves.write_save(1, DEFAULT_SAVE_PATH, &fresh_game());
        let save = NativeSave::parse(&memory.file(SLOT).unwrap()).expect("a native save");
        let lengths: Vec<_> = save
            .native_stream()
            .expect("a stream")
            .variables
            .banks
            .iter()
            .map(Vec::len)
            .collect();
        let expected: &[usize] = if magic == 0x9B {
            &[999, 1, 1, 1, 1, 1, 1, 1, 1, 1]
        } else {
            &[18, 4, 5, 4, 1, 1, 1, 1, 1, 10]
        };
        assert_eq!(lengths, expected, "{magic:#x}");
    }
}

/// The play time of a `0x7D` save (the v2.08 game) is the `u32` at byte 2 of its system record, in
/// whole seconds. A fresh game writes it from variable 29, touching no other byte of the record,
/// and reading it back (command 221 on variable 29 of the slot, and a load) gives it again.
#[test]
fn a_v200_save_writes_and_reads_the_play_time_at_byte_2_of_its_system_record() {
    // Each write starts from a fresh game: an empty save folder.
    let write = |seconds: Option<i32>| {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
        let mut data = fresh_game();
        data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
        if let Some(seconds) = seconds {
            data.variables.system.insert(SYSTEM_PLAY_TIME, seconds);
        }
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt
        );
        memory.file(SLOT).unwrap()
    };
    let record = |bytes: &[u8]| stream_of(bytes, WolfEncoding::ShiftJis).write();
    let play_time_of = |bytes: &[u8]| {
        NativeSave::parse(bytes)
            .unwrap()
            .get_int(9_000_000 + i32::try_from(SYSTEM_PLAY_TIME).unwrap())
    };

    // The fresh template keeps 0; a game that holds no variable 29 leaves it so.
    let none = write(None);
    assert_eq!(play_time_of(&none), Some(0));
    let zero = write(Some(0));
    assert_eq!(play_time_of(&zero), Some(0));
    assert_eq!(record(&none), record(&zero));

    // 2:29:17, the time the game showed (2:29) for the owner's SaveData01.
    let played = write(Some(8957));
    assert_eq!(play_time_of(&played), Some(8957));
    let state = NativeSave::parse(&played).unwrap().native_state().unwrap();
    assert_eq!(state.play_seconds, Some(8957));
    assert_eq!(
        state.play_frames, None,
        "the 0x7D layout has no frame counter"
    );
    // Only the four bytes changed.
    let (base, moved) = (record(&zero), record(&played));
    assert_eq!(base.len(), moved.len());
    let changed: Vec<usize> = (0..base.len()).filter(|&i| base[i] != moved[i]).collect();
    // 8957 = 0x22FD differs from 0 in two bytes, side by side, the low two of the `u32`.
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert_eq!(changed[1], changed[0] + 1, "{changed:?}");

    // A load gives variable 29 back.
    let memory = MemorySaves::new();
    memory.write(SLOT, &played);
    let saves = Saves::new(Rc::new(memory)).with_native_magic(Some(0x7D));
    let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
    assert_eq!(loaded.variables.system.get(&SYSTEM_PLAY_TIME), Some(&8957));
}

/// The fog of a `0x7D` save (the v2.08 game) is five `i32` of its system record from byte 110:
/// system variables 61 (number), 62 and 63 (speeds), 64 (blend) and 65 (opacity). A fresh game
/// keeps the template's -1, 0, 0, 0, 255, the live values are written there and no other byte of
/// the record changes, and a load gives the five back (the game then shows that fog again, or
/// none for -1).
#[test]
fn a_v200_save_writes_and_loads_back_the_fog_variables() {
    const FOG: [u32; 5] = [61, 62, 63, 64, 65];
    let write = |fog: Option<[i32; 5]>| {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
        let mut data = fresh_game();
        data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
        if let Some(fog) = fog {
            for (n, value) in FOG.into_iter().zip(fog) {
                data.variables.system.insert(n, value);
            }
        }
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt
        );
        memory.file(SLOT).unwrap()
    };
    let record = |bytes: &[u8]| stream_of(bytes, WolfEncoding::ShiftJis).write();
    let fog_of = |bytes: &[u8]| {
        let (variables, _) = NativeSave::parse(bytes).unwrap().parse_variables().unwrap();
        FOG.map(|n| variables.system.get(&n).copied())
    };

    // The fresh template holds the start-up values, written or not.
    let none = write(None);
    assert_eq!(fog_of(&none), [-1, 0, 0, 0, 255].map(Some));
    let defaults = write(Some([-1, 0, 0, 0, 255]));
    assert_eq!(record(&none), record(&defaults));

    // The title's dust: row 4 of the fog list, speeds 20 and -30, blend 1, opacity 200.
    let dust = write(Some([4, 20, -30, 1, 200]));
    assert_eq!(fog_of(&dust), [4, 20, -30, 1, 200].map(Some));
    let (base, moved) = (record(&defaults), record(&dust));
    assert_eq!(base.len(), moved.len());
    let first = (0..base.len()).find(|&i| base[i] != moved[i]).unwrap();
    let last = (0..base.len()).rfind(|&i| base[i] != moved[i]).unwrap();
    // Only bytes 110..130 of the record differ; the record sits in the stream at one place, so
    // the changed span cannot be wider than those twenty bytes.
    assert!(last - first < 20, "{first}..={last}");

    // A load gives the five back.
    for fog in [[4, 20, -30, 1, 200], [-1, -20, 7, 0, 255], [0, 5, 6, 1, 0]] {
        let memory = MemorySaves::new();
        memory.write(SLOT, &write(Some(fog)));
        let saves = Saves::new(Rc::new(memory)).with_native_magic(Some(0x7D));
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(
            FOG.map(|n| loaded.variables.system.get(&n).copied()),
            fog.map(Some)
        );
    }
}

/// The window positions of a `0x7D` save are four `i32` of its system record from byte 30:
/// system variables 1 and 2 (message window X / Y) and 3 and 4 (choice window X / Y). A game that
/// places its message window by an event (one sets Y once, in its opening) needs them
/// back after a load, or its text sits at the default place. A fresh game keeps the template's
/// -1 and no other byte of the record moves.
#[test]
fn a_v200_save_writes_and_loads_back_the_window_positions() {
    const WINDOW: [u32; 4] = [1, 2, 3, 4];
    let write = |window: Option<[i32; 4]>| {
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone())).with_native_magic(Some(0x7D));
        let mut data = fresh_game();
        data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
        if let Some(window) = window {
            for (n, value) in WINDOW.into_iter().zip(window) {
                data.variables.system.insert(n, value);
            }
        }
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt
        );
        memory.file(SLOT).unwrap()
    };
    let record = |bytes: &[u8]| stream_of(bytes, WolfEncoding::ShiftJis).write();
    let window_of = |bytes: &[u8]| {
        let (variables, _) = NativeSave::parse(bytes).unwrap().parse_variables().unwrap();
        WINDOW.map(|n| variables.system.get(&n).copied())
    };

    let none = write(None);
    assert_eq!(window_of(&none), [-1; 4].map(Some));
    assert_eq!(record(&none), record(&write(Some([-1; 4]))));

    // The opening's Y of 152 and a face's X of 94.
    let placed = write(Some([94, 152, 20, 30]));
    assert_eq!(window_of(&placed), [94, 152, 20, 30].map(Some));
    let (base, moved) = (record(&none), record(&placed));
    assert_eq!(base.len(), moved.len());
    let first = (0..base.len()).find(|&i| base[i] != moved[i]).unwrap();
    let last = (0..base.len()).rfind(|&i| base[i] != moved[i]).unwrap();
    assert!(last - first < 16, "{first}..={last}");

    for window in [[94, 152, 20, 30], [15, 100, -1, -1]] {
        let memory = MemorySaves::new();
        memory.write(SLOT, &write(Some(window)));
        let saves = Saves::new(Rc::new(memory)).with_native_magic(Some(0x7D));
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(
            WINDOW.map(|n| loaded.variables.system.get(&n).copied()),
            window.map(Some)
        );
    }
}

/// The map zoom is the 11 words of the map record: a save writes the zoom showing
/// (a change under way too), a load reads it back, and a game that never zoomed saves the
/// neutral words.
#[test]
fn the_map_zoom_round_trips_through_the_map_record_of_every_layout() {
    let mut zooming = MapZoom::default();
    zooming.change(320, 240, 200, 40);
    for _ in 0..10 {
        zooming.tick();
    }
    assert!(!zooming.is_neutral());
    for (layout, magic, encoding) in [
        (StateLayout::Version200, 0x7D, WolfEncoding::ShiftJis),
        (StateLayout::Version200, 0x80, WolfEncoding::ShiftJis),
        (StateLayout::Version224, 0x9E, WolfEncoding::Utf8),
        (StateLayout::Version300, 0xA0, WolfEncoding::Utf8),
    ] {
        let name = format!("{layout:?} {magic:#x}");
        let write = |zoom: Option<MapZoom>| {
            let memory = MemorySaves::new();
            let saves = Saves::new(Rc::new(memory.clone()))
                .with_encoding(encoding)
                .with_native_magic(Some(magic));
            let mut data = fresh_game();
            if layout == StateLayout::Version200 {
                data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
            }
            data.map_zoom = zoom;
            assert_eq!(
                saves.write_save(1, DEFAULT_SAVE_PATH, &data),
                SaveWrite::NativeRebuilt,
                "{name}"
            );
            (memory.clone(), saves)
        };
        // Written: the words sit in the stream and a load gives the state back.
        let (memory, saves) = write(Some(zooming));
        let bytes = memory.file(SLOT).expect("the slot was written");
        let save = NativeSave::parse(&bytes).unwrap().with_encoding(encoding);
        assert_eq!(save.map_zoom(), Some(zooming), "{name}");
        let words = zooming.to_raw_words();
        assert_eq!(
            save.native_stream().unwrap().map.raw_1eb0.bytes,
            words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>(),
            "{name}"
        );
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(loaded.map_zoom, Some(zooming), "{name}");
        // Not given: the fresh stream's own words stand (Game.exe's reset zoom is 100 % around
        // the screen's center in the v2.24 and v3 layouts), which show no zoom.
        let (memory, saves) = write(None);
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert!(loaded.map_zoom.is_some_and(|z| z.is_neutral()), "{name}");
        let stream = NativeSave::parse(&memory.file(SLOT).unwrap())
            .unwrap()
            .with_encoding(encoding)
            .native_stream()
            .unwrap();
        let fresh = NativeStream::fresh(layout, encoding, None).unwrap();
        assert_eq!(stream.map.raw_1eb0, fresh.map.raw_1eb0, "{name}");
    }
}

/// A text picture is written with its codes (font size, color, sub-font, pen position, line
/// spacing, icon, alignment) as the original's markers, not as its bare text, and loads back as it was shown: a HUD keeps its
/// small font and an icon-only picture its icon.
#[test]
fn a_text_picture_keeps_its_codes_through_a_native_save() {
    use wolf_core::picture::{PictureSource, RestoredPicture};
    use wolf_core::text_codes::expand;
    let markup = "<R>\\f[12]\\c[3]\\font[1]HP\\ax[40]\\ay[2]\\space[4] 99\n\\i[5]";
    let shown = expand(markup, |_, _| None);
    let picture = |id: i32, source: PictureSource| RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id,
        source,
        pattern: 0,
        look: Default::default(),
        z_order: 0,
        show_order: 1,
        traits: Default::default(),
    };
    for (layout, magic, encoding) in [
        (StateLayout::Version224, 0x9E, WolfEncoding::Utf8),
        (StateLayout::Version300, 0xA0, WolfEncoding::Utf8),
    ] {
        let name = format!("{layout:?} {magic:#x}");
        let memory = MemorySaves::new();
        let saves = Saves::new(Rc::new(memory.clone()))
            .with_encoding(encoding)
            .with_native_magic(Some(magic));
        let mut data = fresh_game();
        data.pictures = Some(vec![
            picture(1, PictureSource::Text(shown.clone())),
            picture(2, PictureSource::Text(expand("\\i[9]", |_, _| None))),
        ]);
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &data),
            SaveWrite::NativeRebuilt,
            "{name}"
        );
        let bytes = memory.file(SLOT).expect("the slot was written");
        let stream = NativeSave::parse(&bytes)
            .unwrap()
            .with_encoding(encoding)
            .native_stream()
            .unwrap();
        let stored = |id: i32| {
            stream
                .pictures
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.text.text(encoding))
        };
        let hud = stored(1).expect("the HUD picture was written");
        // `\f[12]`, `\c[3]`, `\font[1]`, `\ax[40]`, `\ay[2]`, `\space[4]`, `\i[5]`.
        for marker in [
            "\x01\x05\x03\x0e\x1a\x01",
            "\x01\x06\x02\x0e\x0e\x11\x01",
            "\x01\x04\x11\x0f\x01",
            "\x01\x05\x1d\x5c\x3e\x01",
            "\x01\x05\x1e\x5c\x18\x01",
            "\x01\x04\x12\x1d\x3a",
            "\x01\x05\x16\x0e\x0e\x13",
        ] {
            assert!(
                hud.contains(marker),
                "{name}: {marker:?} missing from {hud:?}"
            );
        }
        assert_eq!(
            stored(2).as_deref(),
            Some("\x01\x05\x16\x0e\x0e\x17"),
            "{name}"
        );
        let loaded = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        let sources: Vec<_> = loaded
            .pictures
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.id, p.source))
            .collect();
        assert!(
            sources.contains(&(1, PictureSource::Text(shown.clone()))),
            "{name}: {sources:?}"
        );
        assert!(
            sources.contains(&(2, PictureSource::Text(expand("\\i[9]", |_, _| None)))),
            "{name}: {sources:?}"
        );
    }
}

/// A field whose index info names no value slot adds no bytes to a row of the changeable
/// database, so the types after it stay in place.
#[test]
fn an_unassigned_cdb_field_writes_no_value_bytes_and_loads_back() {
    let record = |index_infos: &[u32], rows: &[(&[i32], &[&str])]| DbTypeDat {
        name_source: 0,
        fields_size: u32::try_from(index_infos.len()).unwrap(),
        index_infos: index_infos.to_vec(),
        rows: rows
            .iter()
            .map(|&(ints, strings)| DbRawDataRow {
                int_values: ints.to_vec(),
                string_values: strings.iter().map(|&s| WolfString::new(s)).collect(),
            })
            .collect(),
    };
    let records = vec![
        record(&[0], &[(&[], &[])]),
        record(&[0, 1000, 2000, 3000], &[(&[7], &["a"]), (&[8], &["b"])]),
        record(&[1000], &[(&[9], &[])]),
    ];
    // The whole first type (name source, field count, info, row count, no values), then the
    // separator of the next one.
    let first_type: Vec<u8> = [-2_i32, 0, 1, 0, 1, -2]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    for (layout, magic, encoding) in BUILDS {
        let bytes = first_save(layout, magic, encoding, |data| {
            data.cdb = Some(records.clone());
        });
        let stream = stream_of(&bytes, encoding);
        let decoded: Vec<_> = stream.cdb.iter().map(|ty| ty.decode(encoding)).collect();
        assert_eq!(decoded, records, "{layout:?}");
        assert!(
            stream
                .write()
                .windows(first_type.len())
                .any(|window| window == first_type),
            "{layout:?}"
        );

        let slot = Slot {
            name: format!("{layout:?}"),
            bytes,
            layout,
            encoding,
            magic,
        };
        let (_, written, data) = save_again(&slot);
        assert_eq!(data.cdb.as_ref(), Some(&records), "{layout:?}");
        assert_eq!(written.cdb, stream.cdb, "{layout:?}");
    }
}
