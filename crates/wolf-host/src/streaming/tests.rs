use super::*;
use crate::sideload::read_zip_entry_slice;
use crate::sideload::test_support::zip;
use crate::sideload::{ZipEntry, locate_zip_directory, read_zip_directory};
use pretty_assertions::assert_eq;
use std::sync::Arc;

fn archive() -> Vec<u8> {
    zip(&[
        (b"Game/Data/BasicData/Game.dat", b"game-bytes", true),
        (b"Game/Data/MapData/Town.mps", b"town-bytes", false),
        (b"Game/Data/MapData/Cave.mps", b"cave-bytes", true),
        (b"Game/Game.exe", b"exe", true),
    ])
}

fn index_of(bytes: &[u8]) -> StreamingIndex {
    let entries = read_zip_directory(bytes).unwrap();
    StreamingIndex::new(entries, bytes.len() as u64)
}

#[test]
fn the_index_names_entries_relative_to_the_data_folder() {
    let index = index_of(&archive());
    let mut paths: Vec<&str> = index.paths().collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["BasicData/Game.dat", "MapData/Cave.mps", "MapData/Town.mps"]
    );
    assert!(index.get("MapData\\Town.mps").is_some());
    assert!(index.get("Game.exe").is_none());
}

/// The offsets at which the local headers of `bytes` start, sorted.
fn header_offsets(bytes: &[u8]) -> Vec<u64> {
    let mut offsets: Vec<u64> = read_zip_directory(bytes)
        .unwrap()
        .iter()
        .map(ZipEntry::offset)
        .collect();
    offsets.sort_unstable();
    offsets
}

#[test]
fn a_range_starts_at_the_local_header_and_stops_before_the_next_entry() {
    let bytes = archive();
    let index = index_of(&bytes);
    let offsets = header_offsets(&bytes);
    for path in ["BasicData/Game.dat", "MapData/Town.mps", "MapData/Cave.mps"] {
        let entry = index.get(path).unwrap();
        let (start, end) = index.range_for(path).unwrap();
        assert_eq!(start, entry.offset());
        let next = offsets
            .iter()
            .copied()
            .find(|&offset| offset > start)
            .unwrap_or(bytes.len() as u64);
        assert!(end < next, "{path}: {end} reaches into the next entry");
        let last = usize::try_from(end).unwrap();
        let slice = &bytes[usize::try_from(start).unwrap()..=last];
        assert!(read_zip_entry_slice(slice, entry).is_ok(), "{path}");
    }
    assert_eq!(index.range_for("Missing.dat"), None);
}

#[test]
fn the_last_entry_stops_at_the_central_directory() {
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"game-bytes", true),
        (b"Data/MapData/Town.mps", b"town-bytes", false),
    ]);
    let directory = locate_zip_directory(&bytes).unwrap().offset;
    let index = index_of(&bytes).with_directory_start(directory);
    let (start, end) = index.range_for("MapData/Town.mps").unwrap();
    assert_eq!(start, *header_offsets(&bytes).last().unwrap());
    assert_eq!(end, directory - 1);
    // An entry outside the Data folder still bounds the one before it.
    let archive = archive();
    let index = index_of(&archive);
    let exe = header_offsets(&archive)[3];
    assert_eq!(index.range_for("MapData/Cave.mps").unwrap().1, exe - 1);
}

#[test]
fn a_range_ends_after_the_payload_and_slack_unless_the_next_entry_comes_first() {
    // Header 30 + name 10 + payload 100 + slack 256 from offset 1000.
    assert_eq!(range_end(1000, 10, 100, 5000), 1000 + 30 + 10 + 100 + 256);
    assert_eq!(range_end(1000, 10, 100, 1200), 1199);
    assert_eq!(range_end(u64::MAX - 5, 10, 100, u64::MAX), u64::MAX - 1);
}

#[test]
fn the_whole_entry_runs_up_to_the_next_header() {
    let bytes = archive();
    let index = index_of(&bytes);
    let offsets = header_offsets(&bytes);
    let (start, end) = index.full_range_for("BasicData/Game.dat").unwrap();
    assert_eq!(start, offsets[0]);
    assert_eq!(end, offsets[1] - 1);
}

#[test]
fn a_fetched_slice_unpacks_to_the_entry() {
    let bytes = archive();
    let index = index_of(&bytes);
    let (start, end) = index.range_for("MapData/Cave.mps").unwrap();
    let slice = &bytes[usize::try_from(start).unwrap()..=usize::try_from(end).unwrap()];
    let entry = index.get("MapData/Cave.mps").unwrap();
    assert_eq!(read_zip_entry_slice(slice, entry).unwrap(), b"cave-bytes");
}

#[test]
fn only_hydrated_entries_read() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    assert_eq!(vfs.read("MapData/Town.mps"), None);
    vfs.insert("MapData/Town.mps", b"town".to_vec());
    assert_eq!(vfs.read("MapData/Town.mps"), Some(b"town".to_vec()));
    assert!(vfs.has("MapData/Town.mps"));
    assert!(!vfs.has("MapData/Cave.mps"));
}

#[test]
fn listing_merges_the_index_and_the_cache() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    vfs.insert("MapData/Extra.mps", vec![1]);
    vfs.insert("Save/Save01.sav", vec![2]);
    assert_eq!(
        vfs.list("MapData"),
        ["MapData/Cave.mps", "MapData/Extra.mps", "MapData/Town.mps"]
    );
    assert_eq!(vfs.list(""), ["BasicData", "MapData", "Save"]);
    assert_eq!(vfs.list("Nowhere"), Vec::<String>::new());
}

#[test]
fn a_vfs_without_an_index_lists_its_cache() {
    let vfs = StreamingVfs::new(None);
    vfs.insert("A/b.dat", vec![1]);
    assert_eq!(vfs.list("A"), ["A/b.dat"]);
}

#[test]
fn missing_from_keeps_the_paths_not_yet_hydrated() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    vfs.insert("BasicData/Game.dat", vec![1]);
    assert_eq!(
        vfs.missing_from(["BasicData/Game.dat", "MapData\\Town.mps", "Other.bin"]),
        ["MapData/Town.mps", "Other.bin"]
    );
}

fn deps(
    maps: &[u32],
    sheets: &[&str],
    pictures: &[&str],
    audio: &[&str],
) -> wolf_core::SceneDependencies {
    let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
    wolf_core::SceneDependencies {
        transfer_map_ids: maps.to_vec(),
        character_sheets: owned(sheets),
        pictures: owned(pictures),
        audio_files: owned(audio),
    }
}

fn index_with(paths: &[&str]) -> StreamingIndex {
    let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
    names.extend(paths.iter().map(|path| format!("Data/{path}")));
    let entries: Vec<(&[u8], &[u8], bool)> = names
        .iter()
        .map(|name| (name.as_bytes(), b"x".as_slice(), false))
        .collect();
    index_of(&zip(&entries))
}

#[test]
fn dependencies_resolve_to_the_archives_data_paths() {
    let index = index_with(&[
        "MapData/SampleMapB.mps",
        "MapData/Map009.mps",
        "CharaChip/Hero.png",
        "CharaChip/Hero2.png",
        "Picture/Fog.png",
        "SE/Hit.ogg",
        "SE/Get.ogg",
        "BGM/Theme.mid",
    ]);
    let wanted = deps(
        // Map 2 by the Sample Game's layout, map 9 by its number, and a
        // map the archive lacks.
        &[2, 9, 40],
        // A sheet by its path, one by its file name only, a missing one.
        &["CharaChip/Hero.png", "Hero2.png", "CharaChip/Gone.png"],
        // A file, a pseudo name and a missing file.
        &["Picture/Fog.png", "<SQUARE>", "Picture/Gone.png"],
        // A path, a bare name in BGM (found in SE), and a backslash path.
        &["SE/Hit.ogg", "Get.ogg", "BGM\\Theme.mid"],
    );
    assert_eq!(
        index.resolve_dependencies(&StreamingVfs::default(), &wanted),
        [
            "MapData/SampleMapB.mps",
            "MapData/Map009.mps",
            "CharaChip/Hero.png",
            "CharaChip/Hero2.png",
            "Picture/Fog.png",
            "SE/Hit.ogg",
            "SE/Get.ogg",
            "BGM/Theme.mid",
        ]
    );
}

#[test]
fn a_dependency_is_resolved_once() {
    let index = index_with(&["MapData/Map002.mps", "MapData/SampleMapB.mps", "SE/a.ogg"]);
    let wanted = deps(&[2, 2], &[], &[], &["SE/a.ogg", "a.ogg", "SE\\a.ogg"]);
    // The numbered file comes before the Sample Game's name.
    assert_eq!(
        index.resolve_dependencies(&StreamingVfs::default(), &wanted),
        ["MapData/Map002.mps", "SE/a.ogg"]
    );
}

#[test]
fn claiming_skips_what_is_fetched_or_already_requested() {
    let vfs = StreamingVfs::default();
    vfs.insert("A.dat", vec![1]);
    assert_eq!(
        vfs.claim_missing(["A.dat", "B.dat", "C.dat"]),
        ["B.dat", "C.dat"]
    );
    // B and C are in flight: a second ask gets only what is new.
    assert_eq!(vfs.claim_missing(["B.dat", "D.dat"]), ["D.dat"]);
    // A failed fetch frees its path to be asked again.
    vfs.release("B.dat");
    assert_eq!(vfs.claim_missing(["B.dat", "C.dat"]), ["B.dat"]);
    // A fetched path is no longer in flight.
    vfs.insert("C.dat", vec![2]);
    assert_eq!(vfs.claim_missing(["C.dat"]), Vec::<String>::new());
}

#[test]
fn a_batch_claims_only_what_it_takes() {
    // Four stored files of 100 bytes.
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"game", false),
        (b"Data/A.dat", &[1; 100], false),
        (b"Data/B.dat", &[2; 100], false),
        (b"Data/C.dat", &[3; 100], false),
        (b"Data/D.dat", &[4; 100], false),
        (b"Data/E.dat", &[5; 100], false),
    ]);
    let index = index_of(&bytes);
    let vfs = StreamingVfs::default();
    vfs.insert("A.dat", vec![1]);
    // A is fetched and B is in flight: a budget of 150 bytes takes C and D.
    vfs.claim_missing(["B.dat"]);
    assert_eq!(
        vfs.claim_missing_within(&index, ["A.dat", "B.dat", "C.dat", "D.dat", "E.dat"], 150),
        ["C.dat", "D.dat"]
    );
    // E was not claimed by that batch.
    assert_eq!(vfs.claim_missing(["E.dat"]), ["E.dat"]);
    assert_eq!(
        vfs.claim_missing_within(&index, ["A.dat", "B.dat"], 400),
        Vec::<String>::new()
    );
}

#[test]
fn a_batch_ends_with_the_file_that_reaches_the_budget() {
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"game", false),
        (b"Data/A.dat", &[1; 100], false),
        (b"Data/B.dat", &[2; 100], false),
        (b"Data/C.dat", &[3; 100], false),
    ]);
    let index = index_of(&bytes);
    let vfs = StreamingVfs::default();
    let all = ["A.dat", "B.dat", "C.dat"];
    // Exactly on the budget: that file is the last.
    assert_eq!(
        vfs.claim_missing_within(&index, all, 200),
        ["A.dat", "B.dat"]
    );
    // A budget below one file still takes one; a path out of the archive is free.
    assert_eq!(
        vfs.claim_missing_within(&index, ["Gone.dat", "C.dat"], 1),
        ["Gone.dat", "C.dat"]
    );
    assert_eq!(
        vfs.claim_missing_within(&index, all, 0),
        Vec::<String>::new()
    );
}

#[test]
fn saturation_counts_what_is_fetched_against_what_the_archive_holds() {
    let bytes = archive();
    let index = index_of(&bytes);
    let vfs = StreamingVfs::new(Some(index.clone()));
    // `Game.exe` is outside the Data folder: three files, 10 + 10 + 10 bytes.
    assert_eq!(index.total_count(), 3);
    assert_eq!(index.total_data_bytes(), 30);
    assert_eq!(vfs.saturation_metrics(&index), (0, 3, 0, 30));
    vfs.insert("BasicData/Game.dat", b"game-bytes".to_vec());
    vfs.insert("MapData/Town.mps", b"town".to_vec());
    assert_eq!(vfs.saturation_metrics(&index), (2, 3, 14, 30));
    // Storing a file again replaces it: its bytes are not counted twice.
    vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
    assert_eq!(vfs.saturation_metrics(&index), (2, 3, 20, 30));
    vfs.insert("MapData/Cave.mps", b"cave-bytes".to_vec());
    assert_eq!(vfs.saturation_metrics(&index), (3, 3, 30, 30));
    assert_eq!(index.total_archive_size(), bytes.len() as u64);
}

#[test]
fn paths_by_offset_follow_the_archive_not_the_names() {
    let index = index_of(&archive());
    assert_eq!(
        index.paths_by_offset(),
        ["BasicData/Game.dat", "MapData/Town.mps", "MapData/Cave.mps"]
    );
    assert_eq!(
        index.paths().collect::<Vec<_>>(),
        ["BasicData/Game.dat", "MapData/Cave.mps", "MapData/Town.mps"]
    );
}

/// A streamed game that ships `Data.stub` and `SE.stub` (the containers of
/// [`crate::stub_container`]) beside a loose `Game.dat` and font.
fn packaged_game() -> Vec<u8> {
    use crate::stub_container::container;
    let data = container(&[("MapData/Town.mps", b"packed-town")]);
    let se = container(&[("Step.ogg", b"OggS-step")]);
    zip(&[
        (b"Game/Data/BasicData/Game.dat", b"loose-game", true),
        (b"Game/Data/Data.stub", &data, false),
        (b"Game/Data/SE.stub", &se, false),
        (b"Game/Data/Font.ttf", b"font", true),
        (b"Game/Game.exe", b"exe", true),
    ])
}

#[test]
fn packaged_archives_are_fetched_first_and_read_in_memory() {
    let bytes = packaged_game();
    let index = index_of(&bytes);
    let registry = crate::stub_container::registry();
    assert_eq!(index.container_paths(&registry), ["Data.stub", "SE.stub"]);
    assert_eq!(
        tier1_core_paths(&index, &registry),
        ["Data.stub", "SE.stub", "BasicData/Game.dat"],
        "the containers first, then the core files"
    );

    let vfs = Arc::new(StreamingVfs::new(Some(index.clone())));
    // Before the archives are fetched nothing of them reads.
    assert_eq!(vfs.read("BasicData/Game.dat"), None);
    assert_eq!(vfs.read("MapData/Town.mps"), None);
    hydrate_from(&bytes, &vfs, &tier1_core_paths(&index, &registry));
    let files = crate::mount_archives_with(vfs.clone(), &registry);
    assert_eq!(
        files.read("BasicData/Game.dat"),
        Some(b"loose-game".to_vec())
    );
    assert_eq!(
        files.read("MapData/Town.mps"),
        Some(b"packed-town".to_vec())
    );
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS-step".to_vec()));
    assert!(
        files
            .list("MapData")
            .contains(&"MapData/Town.mps".to_owned())
    );
    // A loose entry that is still to come is pending, not missing.
    assert!(files.is_pending("Font.ttf"));
    assert!(!files.is_pending("MapData/Town.mps"));
    vfs.insert("Font.ttf", b"font".to_vec());
    assert!(!files.is_pending("Font.ttf"));
}

#[test]
fn a_path_in_the_archive_but_not_fetched_is_pending() {
    let vfs = StreamingVfs::new(Some(index_with(&["MapData/Map002.mps"])));
    assert!(vfs.is_pending("MapData/Map002.mps"));
    assert!(vfs.is_pending("MapData\\Map002.mps"));
    assert!(!vfs.is_pending("MapData/Map003.mps"), "not in the archive");
    vfs.insert("MapData/Map002.mps", vec![1]);
    assert!(!vfs.is_pending("MapData/Map002.mps"), "fetched");
    assert!(!StreamingVfs::new(None).is_pending("MapData/Map002.mps"));
}

/// The files under `dir`, as `(path relative to dir, bytes)`.
fn read_tree(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                out.push((relative.replace('\\', "/"), std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files);
    files
}

/// Fetches `paths` out of `archive` into `vfs`, as the browser does by
/// range requests.
fn hydrate_from(archive: &[u8], vfs: &StreamingVfs, paths: &[String]) {
    let index = vfs.index().unwrap();
    for path in paths {
        let entry = index.get(path).unwrap();
        vfs.insert(
            path,
            crate::sideload::read_zip_entry(archive, entry).unwrap(),
        );
    }
}

/// An archive of every file of the `Data` folder `data`, stored.
fn whole_game_archive(data: &std::path::Path) -> Vec<u8> {
    let files = read_tree(data);
    let named: Vec<(Vec<u8>, &[u8])> = files
        .iter()
        .map(|(path, bytes)| (format!("Data/{path}").into_bytes(), bytes.as_slice()))
        .collect();
    let entries: Vec<(&[u8], &[u8], bool)> = named
        .iter()
        .map(|(name, bytes)| (name.as_slice(), *bytes, false))
        .collect();
    zip(&entries)
}

#[test]
fn a_maps_visual_set_loads_its_tileset_sheets_and_pictures() {
    let Some(data) = sample_data() else {
        return;
    };
    let archive = whole_game_archive(&data);
    let index = index_of(&archive);
    let vfs = Arc::new(StreamingVfs::new(Some(index.clone())));
    hydrate_from(
        &archive,
        &vfs,
        &tier1_core_paths(&index, &ContainerRegistry::builtin()),
    );
    let town = std::fs::read(data.join("MapData/SampleMapA.mps")).unwrap();
    let map = WolfMap::from_bytes(&town).unwrap();
    let wanted = wolf_core::extract_scene_dependencies(&map);
    assert!(!wanted.character_sheets.is_empty() && !wanted.pictures.is_empty());

    let visuals = map_visual_paths(&vfs, &index, &map, Some(1));
    hydrate_from(&archive, &vfs, &visuals);
    for sheet in &wanted.character_sheets {
        assert!(vfs.has(sheet), "{sheet}");
    }
    for picture in wanted.pictures.iter().filter(|p| index.get(p).is_some()) {
        assert!(vfs.has(picture), "{picture}");
    }
    let mut synthetic = Vec::new();
    let assets = crate::AssetLoader::load_map_assets(vfs.as_ref(), &map, 16, &mut synthetic);
    assert_eq!(synthetic, Vec::<&str>::new());
    assert_eq!(assets.event_textures.len(), wanted.character_sheets.len());
    // Paths are listed once, and no sound is among them.
    let unique: HashSet<&String> = visuals.iter().collect();
    assert_eq!(unique.len(), visuals.len());
    assert!(
        visuals
            .iter()
            .all(|p| !p.starts_with("SE/") && !p.ends_with(".ogg"))
    );
}

#[test]
fn the_boot_set_leaves_no_synthetic_graphics() {
    let Some(data) = sample_data() else {
        return;
    };
    let archive = whole_game_archive(&data);
    let index = index_of(&archive);
    let vfs = Arc::new(StreamingVfs::new(Some(index.clone())));

    // The three stages the browser fetches before the game starts.
    hydrate_from(
        &archive,
        &vfs,
        &tier1_core_paths(&index, &ContainerRegistry::builtin()),
    );
    hydrate_from(&archive, &vfs, &[start_map_path(&vfs, &index).unwrap()]);
    let visuals = boot_visual_paths(&vfs, &index);
    hydrate_from(&archive, &vfs, &visuals);

    let game = crate::AssetLoader::load_from(Some(vfs.clone()));
    assert_eq!(game.synthetic, Vec::<&str>::new());
    // This Game.dat names no hero sheet, so the engine loads none.
    assert!(game.player_texture.is_none());
    // Its graphics are those of the game with every file fetched.
    let whole = Arc::new(StreamingVfs::new(Some(index.clone())));
    let everything: Vec<String> = index.paths().map(str::to_owned).collect();
    hydrate_from(&archive, &whole, &everything);
    let whole = crate::AssetLoader::load_from(Some(whole));
    assert_eq!(game.map_id, whole.map_id);
    assert_eq!(game.base_texture.width, whole.base_texture.width);
    assert_eq!(game.base_texture.height, whole.base_texture.height);
    let loaded = |textures: &[Option<wolf_render::Texture>]| {
        textures.iter().filter(|texture| texture.is_some()).count()
    };
    assert!(
        loaded(&whole.autotile_textures) > 0,
        "the map uses autotiles"
    );
    assert_eq!(
        loaded(&game.autotile_textures),
        loaded(&whole.autotile_textures)
    );
    assert_eq!(game.event_textures.len(), whole.event_textures.len());
    // Music and the map's own sound effects are not part of it.
    assert!(
        visuals
            .iter()
            .all(|path| !path.starts_with("BGM/") && !path.starts_with("SE/")),
        "{visuals:?}"
    );

    assert!(visuals.len() < index.paths().count() / 2, "{visuals:?}");
}

#[test]
fn midi_tracks_are_told_by_extension() {
    assert!(index_with(&["BGM/Town.mid"]).has_midi_tracks());
    assert!(index_with(&["BGM/Town.MIDI"]).has_midi_tracks());
    assert!(!index_with(&["BGM/Town.ogg", "SE/Get.wav", "Mid/x.mid.ogg"]).has_midi_tracks());
    assert!(!index_with(&[]).has_midi_tracks());
}

#[test]
fn system_sounds_are_the_se_list_rows_the_archive_holds() {
    let Some(data) = sample_data() else {
        return;
    };
    let archive = whole_game_archive(&data);
    let index = index_of(&archive);
    let vfs = StreamingVfs::new(Some(index.clone()));
    // The system database names them, so nothing is known before it is fetched.
    assert_eq!(boot_system_se_paths(&vfs, &index), Vec::<String>::new());
    hydrate_from(
        &archive,
        &vfs,
        &tier1_core_paths(&index, &ContainerRegistry::builtin()),
    );
    let sounds = boot_system_se_paths(&vfs, &index);
    assert_eq!(
        sounds,
        [
            "SystemFile/SE_Enter.ogg",
            "SystemFile/SE_Cursor.ogg",
            "SystemFile/SE_Cancel.ogg"
        ]
    );
    // They are part of the boot set, once.
    let boot = boot_visual_paths(&vfs, &index);
    for sound in &sounds {
        assert_eq!(
            boot.iter().filter(|path| *path == sound).count(),
            1,
            "{sound}"
        );
    }
}

#[test]
fn a_sound_is_found_by_its_name_in_the_se_folder() {
    let index = index_with(&["SE/Enter.wav", "SE/Cancel.wav"]);
    let rows = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
    assert_eq!(
        se_within_budget(
            &index,
            rows(&[
                "SE/Enter.wav",
                "Other/Cancel.wav",
                "SE/Enter.wav",
                "SE/Gone.wav"
            ]),
            u64::MAX
        ),
        ["SE/Enter.wav", "SE/Cancel.wav"]
    );
}

#[test]
fn the_system_sounds_stop_before_the_row_past_the_budget() {
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"game", false),
        (b"Data/SE/A.wav", &[1; 100], false),
        (b"Data/SE/B.wav", &[2; 100], false),
        (b"Data/SE/C.wav", &[3; 100], false),
    ]);
    let index = index_of(&bytes);
    let rows: Vec<String> = ["SE/A.wav", "SE/B.wav", "SE/C.wav"]
        .map(str::to_owned)
        .into();
    assert_eq!(
        se_within_budget(&index, rows.clone(), 250),
        ["SE/A.wav", "SE/B.wav"]
    );
    assert_eq!(se_within_budget(&index, rows.clone(), 300).len(), 3);
    assert_eq!(se_within_budget(&index, rows, 50), Vec::<String>::new());
}

#[test]
fn the_hero_sheet_is_part_of_the_boot_set_when_the_game_has_one() {
    // Without a Game.dat the engine tries the Sample Game's heroine.
    let index = index_with(&[
        "CharaChip/Special_Wolfarl.png",
        "CharaChip/Other.png",
        "SE/Hit.ogg",
    ]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    assert_eq!(
        boot_visual_paths(&vfs, &index),
        ["CharaChip/Special_Wolfarl.png"]
    );
}

#[test]
fn a_map_in_the_archive_is_found_by_its_id() {
    let index = index_with(&["MapData/SampleMapB.mps"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    assert_eq!(
        target_map_path(&vfs, &index, 2).as_deref(),
        Some("MapData/SampleMapB.mps")
    );
    assert_eq!(target_map_path(&vfs, &index, 40), None);
}

/// The official English sample game's `Data` folder (`sample_en`, not checked in).
fn sample_data() -> Option<std::path::PathBuf> {
    crate::fixtures::path("sample_en/Data")
}

#[test]
fn the_start_map_is_found_once_the_system_database_is_fetched() {
    let Some(data) = sample_data() else {
        return;
    };
    let read = |relative: &str| std::fs::read(data.join(relative)).unwrap();
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"game", true),
        (
            b"Data/BasicData/SysDataBase.project",
            &read("BasicData/SysDataBase.project"),
            true,
        ),
        (
            b"Data/BasicData/SysDataBase.dat",
            &read("BasicData/SysDataBase.dat"),
            true,
        ),
        (
            b"Data/MapData/TitleMap.mps",
            &read("MapData/TitleMap.mps"),
            true,
        ),
        (b"Data/MapData/Other.mps", b"other", true),
    ]);
    let index = index_of(&bytes);
    let vfs = StreamingVfs::new(Some(index.clone()));
    assert_eq!(start_map_path(&vfs, &index), None);
    for path in ["BasicData/SysDataBase.project", "BasicData/SysDataBase.dat"] {
        vfs.insert(path, read(path));
    }
    assert_eq!(
        start_map_path(&vfs, &index).as_deref(),
        Some("MapData/TitleMap.mps")
    );
}

#[test]
fn a_read_of_an_entry_still_downloading_is_demanded() {
    let bytes = archive();
    let vfs = StreamingVfs::new(Some(index_of(&bytes)));
    assert_eq!(vfs.read("MapData/Town.mps"), None);
    assert_eq!(vfs.read("MapData/Town.mps"), None);
    // An entry the archive lacks is missing, not on its way.
    assert_eq!(vfs.read("MapData/Nowhere.mps"), None);
    assert_eq!(vfs.take_demanded(), ["MapData/Town.mps"]);
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn a_fetched_entry_is_not_demanded() {
    let bytes = archive();
    let vfs = StreamingVfs::new(Some(index_of(&bytes)));
    vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
    assert_eq!(vfs.read("MapData/Town.mps"), Some(b"town-bytes".to_vec()));
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn a_backslash_path_is_demanded_in_the_slash_form() {
    let bytes = archive();
    let vfs = StreamingVfs::new(Some(index_of(&bytes)));
    assert_eq!(vfs.read("MapData\\Town.mps"), None);
    assert_eq!(vfs.take_demanded(), ["MapData/Town.mps"]);
}

#[test]
fn planning_what_to_fetch_demands_nothing() {
    let bytes = archive();
    let index = index_of(&bytes);
    let vfs = StreamingVfs::new(Some(index.clone()));
    // These read the databases and maps, none of them fetched yet.
    let _ = boot_visual_paths(&vfs, &index);
    let _ = start_map_path(&vfs, &index);
    let _ = target_map_path(&vfs, &index, 1);
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn the_archives_fonts_are_listed_by_extension_or_folder() {
    let index = index_with(&[
        "Mincho.TTF",
        "Fonts/Gothic.otf",
        "Collection.ttc",
        "Web.woff2",
        "Font/Odd.dat",
        "font/lower.bin",
        "CharaChip/Font.png",
    ]);
    assert_eq!(
        boot_font_paths(&index),
        [
            "Collection.ttc",
            "Font/Odd.dat",
            "Fonts/Gothic.otf",
            "Mincho.TTF",
            "Web.woff2",
            "font/lower.bin",
        ]
    );
}

#[test]
fn the_boot_set_holds_the_fonts() {
    let index = index_with(&["Mincho.ttf", "CharaChip/Other.png"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    assert_eq!(boot_visual_paths(&vfs, &index), ["Mincho.ttf"]);
}

#[test]
fn the_system_ui_folders_are_listed_in_any_case() {
    let index = index_with(&[
        "SystemFile/Text_Pause.png",
        "systemgraphic/Cursor.PNG",
        "Data/SystemFile/Window_NES.png",
        "Data/SystemGraphic/Frame.bmp",
        "SystemFileExtra/Nope.png",
        "CharaChip/SystemFile/Nope.png",
    ]);
    assert_eq!(
        boot_system_file_paths(&index),
        [
            "Data/SystemFile/Window_NES.png",
            "Data/SystemGraphic/Frame.bmp",
            "SystemFile/Text_Pause.png",
            "systemgraphic/Cursor.PNG",
        ]
    );
}

#[test]
fn the_boot_set_holds_the_system_ui_files() {
    let index = index_with(&["SystemFile/Text_Pause.png", "CharaChip/Other.png"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    assert_eq!(
        boot_visual_paths(&vfs, &index),
        ["SystemFile/Text_Pause.png"]
    );
}

#[test]
fn the_fallback_hero_is_fetched_though_game_dat_names_none() {
    let Some(data) = sample_data() else {
        return;
    };
    let game = std::fs::read(data.join("BasicData/Game.dat")).unwrap();
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", &game, true),
        (b"Data/CharaChip/Special_Wolfarl.png", b"png", true),
        (b"Data/CharaChip/Other.png", b"png", true),
    ]);
    let index = index_of(&bytes);
    let vfs = StreamingVfs::new(Some(index.clone()));
    vfs.insert("BasicData/Game.dat", game);
    assert_eq!(
        boot_visual_paths(&vfs, &index),
        ["CharaChip/Special_Wolfarl.png"]
    );
}

#[test]
fn dependencies_in_another_case_resolve_to_the_archives_spelling() {
    let index = index_with(&[
        "MapData/Map009.mps",
        "CharaChip/Hero.png",
        "Picture/Fog.png",
        "SE/Hit.ogg",
    ]);
    let wanted = deps(
        &[9],
        &["charachip/HERO.PNG", "hero.png"],
        &["PICTURE\\fog.PNG"],
        &["se/hit.OGG"],
    );
    assert_eq!(
        index.resolve_dependencies(&StreamingVfs::default(), &wanted),
        [
            "MapData/Map009.mps",
            "CharaChip/Hero.png",
            "Picture/Fog.png",
            "SE/Hit.ogg",
        ]
    );
    let images = [
        vec!["charachip/hero.PNG".to_owned()],
        vec!["Picture/Gone.png".to_owned(), "PICTURE/FOG.png".to_owned()],
    ];
    assert_eq!(
        present(&index, &images).collect::<Vec<_>>(),
        ["CharaChip/Hero.png", "Picture/Fog.png"]
    );
}

#[test]
fn spellings_of_one_entry_are_claimed_once_under_the_archives_path() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    assert_eq!(
        vfs.claim_missing(["mapdata/TOWN.mps", "MapData/Town.mps", "MAPDATA\\town.MPS"]),
        ["MapData/Town.mps"]
    );
    // The claim is held for every spelling.
    assert_eq!(
        vfs.claim_missing(["MAPDATA/town.mps"]),
        Vec::<String>::new()
    );
    vfs.release("mapdata/town.mps");
    assert_eq!(
        vfs.claim_missing(["MapData/TOWN.mps"]),
        ["MapData/Town.mps"]
    );
}

#[test]
fn a_read_in_another_case_is_demanded_under_the_archives_path_once() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    assert_eq!(vfs.read("mapdata/TOWN.mps"), None);
    assert_eq!(vfs.read("MAPDATA\\town.mps"), None);
    assert_eq!(vfs.read("MapData/Town.mps"), None);
    assert_eq!(vfs.take_demanded(), ["MapData/Town.mps"]);
    // An entry the archive lacks in any case is not demanded.
    assert_eq!(vfs.read("mapdata/nowhere.mps"), None);
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn spellings_of_one_entry_are_stored_and_counted_once() {
    let bytes = archive();
    let index = index_of(&bytes);
    let vfs = StreamingVfs::new(Some(index.clone()));
    vfs.insert("mapdata/TOWN.mps", b"town".to_vec());
    assert_eq!(vfs.saturation_metrics(&index), (1, 3, 4, 30));
    vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
    vfs.insert("MAPDATA\\town.MPS", b"town-bytes".to_vec());
    assert_eq!(vfs.saturation_metrics(&index), (1, 3, 10, 30));
    for spelling in ["MapData/Town.mps", "mapdata/town.mps", "MAPDATA/TOWN.MPS"] {
        assert!(vfs.has(spelling), "{spelling}");
        assert_eq!(
            vfs.read(spelling),
            Some(b"town-bytes".to_vec()),
            "{spelling}"
        );
    }
    // Stored under the archive's spelling, so nothing is claimed again.
    assert_eq!(
        vfs.claim_missing(["mapdata/town.mps"]),
        Vec::<String>::new()
    );
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
    assert_eq!(
        vfs.list("mapdata"),
        ["mapdata/Cave.mps", "mapdata/Town.mps"]
    );
}

#[test]
fn planning_reads_in_another_case_without_demanding() {
    let vfs = StreamingVfs::new(Some(index_of(&archive())));
    vfs.insert("MapData/Town.mps", b"town-bytes".to_vec());
    let planning = vfs.planning();
    assert_eq!(
        planning.read("mapdata/TOWN.mps"),
        Some(b"town-bytes".to_vec())
    );
    // Not fetched yet: absent, and not demanded in any spelling.
    assert_eq!(planning.read("MAPDATA/cave.MPS"), None);
    assert!(planning.is_pending("mapdata/cave.mps"));
    assert!(!planning.is_pending("mapdata/town.mps"));
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn an_entry_fetched_without_an_index_is_found_in_any_case() {
    let vfs = StreamingVfs::default();
    vfs.insert("Pics/A.png", vec![1]);
    vfs.insert("pics/a.PNG", vec![2]);
    assert_eq!(vfs.cached_count(), 1);
    assert_eq!(vfs.read("PICS/A.PNG"), Some(vec![2]));
    assert_eq!(vfs.claim_missing(["pics/a.png"]), Vec::<String>::new());
}
