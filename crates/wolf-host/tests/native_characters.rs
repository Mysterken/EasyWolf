// crates/wolf-host/tests/native_characters.rs
//! The map record rebuilt from the map file against the map record Game.exe
//! saved: for every slot save
//! under `.targets` of the three decoded layouts, the characters of the map's
//! events (and the tiles, chip names and passability table) are rebuilt from
//! the `.mps`, the tileset and the save's variables, and compared with the
//! saved ones. Skipped without `.targets/`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use wolf_core::collision::MapCollision;
use wolf_core::event::active_page_index;
use wolf_core::native_characters::{LiveEvent, MapEventPages};
use wolf_core::native_stream::NativeStream;
use wolf_core::save::{MapTiles, NativeSave, StateLayout};
use wolf_core::{SaveData, SystemInfo};
use wolf_host::{AssetLoader, open_dir_files};
use wolf_parsers::{WolfEncoding, WolfGameDat, WolfTileSetData};

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn saves_under(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            saves_under(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "sav") {
            found.push(path);
        }
    }
}

/// The folders of the seeds the engine wrote after a map transfer (`seeds_xfer/`), of the goldens
/// started from them (`goldens_load_xfer/`, whose `Save/` and `runs/*/Save/` are copies of the seed) and of the
/// save-state catalog (`save_goldens/`, saves the owner made mid-game, not pristine maps).
const ENGINE_WRITTEN: [&str; 3] = ["seeds_xfer", "goldens_load_xfer", "save_goldens"];

/// The slot saves under `.targets`, with the game each is in. The seeds the engine wrote after a map
/// transfer and their copies ([`ENGINE_WRITTEN`]) are left out: they are this writer's output, and carry
/// run-time state the events made on arrival (the UTF-8 3.x game map 151's events 0 and 3 erase themselves) that
/// no map file and variables give back. The catalog's saves are left out for the same reason: they hold
/// gameplay state (an erased event, a moved NPC) that the static map file does not.
fn slot_saves() -> Vec<(String, PathBuf)> {
    let root = targets();
    let mut files = Vec::new();
    saves_under(&root, &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|file| file.file_name().is_some_and(|name| name != "System.sav"))
        .filter(|file| {
            !file
                .components()
                .any(|part| ENGINE_WRITTEN.iter().any(|name| part.as_os_str() == *name))
        })
        // `mad_father/Save/AutoSave.sav` is an artifact of the engine's own writer, not a Game.exe save.
        .filter(|file| {
            !(file.file_name().is_some_and(|name| name == "AutoSave.sav")
                && file.to_string_lossy().contains("mad_father"))
        })
        .filter_map(|file| {
            let game = file
                .strip_prefix(&root)
                .ok()?
                .components()
                .next()?
                .as_os_str()
                .to_string_lossy()
                .into_owned();
            Some((game, file))
        })
        .collect()
}

/// One save, loaded and given what the interpreter gives a running game: the
/// pages of the map's events, the page each shows, the tiles and the tileset.
struct Loaded {
    name: String,
    layout: String,
    encoding: WolfEncoding,
    base: NativeStream,
    data: SaveData,
}

/// The slot save `file` of `game`; `None` for one that is not of a decoded
/// layout, or whose map the game does not have.
fn load(game: &str, file: &Path) -> Option<Loaded> {
    let root = targets();
    let data_dir = root.join(game).join("Data");
    let files = open_dir_files(&data_dir);
    let game_dat =
        WolfGameDat::from_bytes(&std::fs::read(data_dir.join("BasicData/Game.dat")).ok()?).ok()?;
    let encoding = WolfEncoding::from_is_utf8(game_dat.is_utf8);
    let bytes = std::fs::read(file).ok()?;
    let base = NativeSave::parse(&bytes)
        .ok()?
        .with_encoding(encoding)
        .native_stream()
        .ok()?;
    let mut data = SaveData::from_bytes(&bytes, encoding)?;
    let map = AssetLoader::load_map_by_id(&*files, data.map_id)?;
    let tilesets = WolfTileSetData::from_bytes(
        &std::fs::read(data_dir.join("BasicData/TileSetData.dat")).ok()?,
    )
    .ok()?;
    let tileset = tilesets.tilesets.get(map.tileset_id as usize)?;

    data.variables
        .system
        .insert(114, SystemInfo::from_game_dat(&game_dat).adjusted_version);
    data.event_pages = MapEventPages::of_events(&map.events);
    for saved in &mut data.events {
        let event = map
            .events
            .iter()
            .find(|e| i64::from(e.id) == i64::from(saved.id))?;
        let record = data.event_pages.event(event.id)?;
        let index = active_page_index(event, &data.variables, data.map_id);
        saved.live = Some(LiveEvent::of_page(
            index,
            index.and_then(|i| record.pages.get(i)),
        ));
    }
    // The UTF-8 3.x game maps carry no grid in the file: the saved tiles stand.
    data.tiles =
        MapTiles::from_rows((map.width, map.height, map.layer_count), &map.tiles).or_else(|| {
            Some(MapTiles {
                size: base.map.size,
                ids: base.map.tiles.clone(),
            })
        });
    data.tileset = MapCollision::new(&map, tileset).grid().tileset;
    Some(Loaded {
        name: file
            .strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string(),
        layout: format!("{:?}", base.layout),
        encoding,
        base,
        data,
    })
}

/// The pattern of each map event, by event id.
fn patterns(stream: &NativeStream) -> BTreeMap<i32, i16> {
    stream
        .map
        .events
        .iter()
        .map(|event| {
            let bytes = &event.character.raw_4e_56_57.bytes;
            (event.character.id, i16::from_le_bytes([bytes[0], bytes[1]]))
        })
        .collect()
}

/// `stream` with the pattern of each map event set to the one in `from`.
fn with_patterns_of(mut stream: NativeStream, from: &NativeStream) -> NativeStream {
    let saved = patterns(from);
    for event in &mut stream.map.events {
        if let Some(pattern) = saved.get(&event.character.id) {
            event.character.raw_4e_56_57.bytes[..2].copy_from_slice(&pattern.to_le_bytes());
        }
    }
    stream
}

/// The events of a mid-game save that a static rebuild can give back: `None` for a layout whose
/// saves are all compared whole, else the ids of the events with a page shown, not erased (as the
/// save has it) and at rest. The others hold run-time state (a route under way, an erased event, the traces of a page
/// no longer shown) that no map file and variables give back.
fn comparable_events(loaded: &Loaded) -> Option<BTreeSet<i32>> {
    if loaded.base.layout != StateLayout::Version200 {
        return None;
    }
    Some(
        loaded
            .data
            .events
            .iter()
            .filter(|e| {
                e.live.as_ref().is_some_and(|l| l.page.is_some())
                    && loaded.base.map.events.iter().any(|m| {
                        // The erased flag is the saved one: the live values here
                        // are the map file's.
                        m.character.id == e.id
                            && m.character.raw_c0_ba.bytes.get(4) == Some(&0)
                            && m.character.at_rest()
                    })
            })
            .map(|e| e.id)
            .collect(),
    )
}

/// `differences` without the events outside `comparable`, when there is a set of them.
fn scoped(differences: Vec<String>, comparable: Option<&BTreeSet<i32>>) -> Vec<String> {
    let Some(ids) = comparable else {
        return differences;
    };
    differences
        .into_iter()
        .filter(|name| {
            name.strip_prefix("event ")
                .and_then(|rest| rest.split(':').next())
                .and_then(|id| id.parse::<i32>().ok())
                .is_none_or(|id| ids.contains(&id))
        })
        .collect()
}

/// The of each map event, by event id.
fn a4_of(stream: &NativeStream) -> BTreeMap<i32, i16> {
    stream
        .map
        .events
        .iter()
        .map(|event| {
            let bytes = &event.character.raw_counters.bytes;
            (event.character.id, i16::from_le_bytes([bytes[8], bytes[9]]))
        })
        .collect()
}

#[test]
fn the_map_record_rebuilt_from_the_map_file_matches_the_saved_one_but_for_the_pattern() {
    let saves = slot_saves();
    if saves.is_empty() {
        eprintln!("skipped: no saves under {}", targets().display());
        return;
    }
    let mut compared = 0;
    // layout -> (saved pattern, built pattern) -> events
    let mut drift: BTreeMap<String, BTreeMap<(i16, i16), usize>> = BTreeMap::new();
    let mut no_page: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for (game, file) in &saves {
        let Some(loaded) = load(game, file) else {
            continue;
        };
        compared += 1;
        let mut rebuilt = loaded.base.clone();
        let notes = rebuilt
            .rebuild_map(&loaded.data, loaded.encoding)
            .expect("the save's map can be rebuilt");
        let (saved, built) = (patterns(&loaded.base), patterns(&rebuilt));
        for (id, pattern) in &saved {
            if built[id] != *pattern {
                *drift
                    .entry(loaded.layout.clone())
                    .or_default()
                    .entry((*pattern, built[id]))
                    .or_default() += 1;
            }
        }
        no_page
            .entry(loaded.layout.clone())
            .or_default()
            .extend(&notes.without_page);
        assert_eq!(
            scoped(
                loaded
                    .base
                    .differences(&with_patterns_of(rebuilt, &loaded.base)),
                comparable_events(&loaded).as_ref()
            ),
            Vec::<String>::new(),
            "{}: fields of the rebuilt map record that differ from the saved one",
            loaded.name
        );
    }
    assert!(compared > 0, "no save could be compared");
    eprintln!("{compared} slot saves compared");
    for (layout, counts) in &drift {
        eprintln!("{layout}: +0x4e drift (saved, built) -> events: {counts:?}");
    }
    for (layout, ids) in &no_page {
        let mut ids = ids.clone();
        ids.sort_unstable();
        ids.dedup();
        eprintln!("{layout}: events with no page shown: {ids:?}");
    }
}

fn guessed_for(notes: &wolf_core::native_characters::BuildNotes, id: i32) -> bool {
    notes.guessed_a4.contains(&id)
}

#[test]
fn a_base_on_another_map_leaves_only_the_guessed_a4_of_custom_routes() {
    let mut compared = 0;
    let mut guessed: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    let mut wrong: BTreeMap<String, Vec<(i32, i16, i16)>> = BTreeMap::new();
    // (layout, event) -> saved -> saves, for the events with a custom route
    let mut seen: BTreeMap<(String, i32), BTreeMap<i16, usize>> = BTreeMap::new();
    for (game, file) in &slot_saves() {
        let Some(loaded) = load(game, file) else {
            continue;
        };
        compared += 1;
        // The same stream on a map of another id: the base's characters are
        // of other events and give nothing.
        let mut elsewhere = loaded.base.clone();
        elsewhere.map.id += 1;
        let notes = elsewhere
            .rebuild_map(&loaded.data, loaded.encoding)
            .expect("the save's map can be rebuilt");
        assert_eq!(elsewhere.map.id, loaded.base.map.id);
        let rebuilt = with_patterns_of(elsewhere, &loaded.base);
        let comparable = comparable_events(&loaded);
        let other: Vec<_> = scoped(loaded.base.differences(&rebuilt), comparable.as_ref())
            .into_iter()
            .filter(|name| !name.ends_with("+0x5c +0x5e +0x62 +0x60 +0xa4 +0xa6 +0xaa +0xab +0xac"))
            .collect();
        assert_eq!(other, Vec::<String>::new(), "{}", loaded.name);
        guessed
            .entry(loaded.layout.clone())
            .or_default()
            .extend(&notes.guessed_a4);
        // The words of that run differ only, and only where the
        // guess (1) is not the saved value and was reported.
        let (saved, built) = (a4_of(&loaded.base), a4_of(&rebuilt));
        for (id, saved) in saved {
            if guessed_for(&notes, id) {
                *seen
                    .entry((loaded.layout.clone(), id))
                    .or_default()
                    .entry(saved)
                    .or_default() += 1;
            }
            if saved != built[&id] {
                wrong
                    .entry(loaded.layout.clone())
                    .or_default()
                    .push((id, saved, built[&id]));
                assert!(
                    notes.guessed_a4.contains(&id),
                    "{}: event {id}",
                    loaded.name
                );
            }
        }
        let counters = |s: &NativeStream| {
            s.map
                .events
                .iter()
                .filter(|e| {
                    comparable
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&e.character.id))
                })
                .map(|e| {
                    let mut bytes = e.character.raw_counters.bytes.clone();
                    bytes[8..10].fill(0);
                    bytes
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            counters(&loaded.base),
            counters(&rebuilt),
            "{}: a word of the counters other than +0xa4 differs",
            loaded.name
        );
    }
    if compared == 0 {
        eprintln!("skipped: no saves under {}", targets().display());
        return;
    }
    for (layout, ids) in &guessed {
        let mut ids = ids.clone();
        ids.sort_unstable();
        ids.dedup();
        eprintln!("{layout}: events whose +0xa4 was guessed: {ids:?}");
    }
    for ((layout, id), values) in &seen {
        eprintln!("{layout}: event {id}: saved +0xa4 -> saves: {values:?}");
    }
    for (layout, events) in &wrong {
        let mut events = events.clone();
        events.sort_unstable();
        events.dedup();
        eprintln!("{layout}: (event, saved +0xa4, guessed): {events:?}");
    }
}
