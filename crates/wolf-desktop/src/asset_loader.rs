//! The game's `Data` folder on disk: finding it, and reading it as
//! [`GameFiles`] for [`wolf_host::AssetLoader`].
//!
//! [`discover_data_dir`] finds a WOLF `Data` directory (CLI argument, then
//! `EASYWOLF_DATA_DIR`, then the folder beside the executable, then
//! [`DATA_DIR_CANDIDATES`]); the game is loaded from it, or a synthetic one
//! without. Loose files and the folder's `.wolf` archives are read as one tree
//! ([`open_files`]). A data source may
//! also be a `.wolf` archive itself, or a folder holding `Data.wolf`, with no
//! loose `BasicData/` or `MapData/` at all; `Data.wolf` is then the root.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wolf_host::{ContainerRegistry, GameFiles};

/// Environment variable naming the data directory.
pub const DATA_DIR_ENV: &str = "EASYWOLF_DATA_DIR";

/// Directories probed, in order, when neither the CLI nor the environment
/// names one. Relative entries resolve against the working directory.
pub const DATA_DIR_CANDIDATES: [&str; 6] = [
    "Data",
    ".",
    "../woditor/Data-old",
    "../../woditor/Data-old",
    "crates/wolf-parsers/tests/fixtures/blank_project/Data",
    "../wolf-parsers/tests/fixtures/blank_project/Data",
];

/// Finds a data directory: `explicit`, then [`DATA_DIR_ENV`], then the game
/// shipped beside the executable ([`beside_executable`]), then
/// [`DATA_DIR_CANDIDATES`]. Each must contain WOLF data ([`is_data_dir`]).
pub fn discover_data_dir(explicit: Option<&Path>, registry: &ContainerRegistry) -> Option<PathBuf> {
    let env = std::env::var_os(DATA_DIR_ENV).map(PathBuf::from);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    first_data_dir(explicit, env, exe_dir.as_deref(), registry)
}

/// [`discover_data_dir`] with explicit inputs.
fn first_data_dir(
    explicit: Option<&Path>,
    env: Option<PathBuf>,
    exe_dir: Option<&Path>,
    registry: &ContainerRegistry,
) -> Option<PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .into_iter()
        .chain(env)
        .chain(exe_dir.into_iter().flat_map(beside_executable))
        .chain(DATA_DIR_CANDIDATES.iter().map(PathBuf::from))
        .find(|dir| is_data_dir(dir, registry))
}

/// Where a packaged game keeps its data next to the executable in `exe_dir`:
/// `Data/`, else `exe_dir` itself when it holds `Data.wolf` (so the sibling
/// `*.wolf` archives are mounted with it, see [`open_files`]). Launching the
/// binary from its release folder then needs no argument or environment.
fn beside_executable(exe_dir: &Path) -> impl Iterator<Item = PathBuf> {
    let archive_folder = exe_dir
        .join("Data.wolf")
        .is_file()
        .then(|| exe_dir.to_path_buf());
    std::iter::once(exe_dir.join("Data")).chain(archive_folder)
}

/// True if `dir` is a WOLF game data source: a `Data` directory (loose
/// `BasicData/` or `MapData/`), a folder holding `Data.wolf` or the split
/// `BasicData.wolf` (any `Data.<ext>` or `BasicData.<ext>` archive `registry` reads, in any
/// case), or an archive file `registry` reads.
pub fn is_data_dir(dir: &Path, registry: &ContainerRegistry) -> bool {
    if dir.is_file() {
        return dir
            .to_str()
            .is_some_and(|name| registry.is_container_name(name));
    }
    dir.join("BasicData").is_dir()
        || dir.join("MapData").is_dir()
        || holds_core_archive(dir, registry)
}

/// Whether `dir` holds a `Data.<ext>` or `BasicData.<ext>` archive that `registry` reads.
fn holds_core_archive(dir: &Path, registry: &ContainerRegistry) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_file())
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let core = name.rsplit_once('.').is_some_and(|(stem, _)| {
                stem.eq_ignore_ascii_case("Data") || stem.eq_ignore_ascii_case("BasicData")
            });
            core && registry.is_container_name(&name)
        })
}

/// Loads from `data_dir` without discovery; `None` yields a fully synthetic game.
/// (The player opens [`open_files`] itself, to share the tree with the audio.)
#[cfg(test)]
pub fn load_from(data_dir: Option<&Path>, registry: &ContainerRegistry) -> wolf_host::LoadedGame {
    wolf_host::AssetLoader::load_from(data_dir.map(|dir| open_files(dir, registry)))
}

/// The game folder of the data source `data_dir`, where the saves, the text files and the
/// game's fonts live: the folder around a loose `Data` folder or around a `.wolf` archive given
/// as the data source, and `data_dir` itself when it is the game folder that holds the
/// archive (`Data.wolf` beside `Game.exe`, no loose `BasicData` or `MapData`). A folder named
/// `Data` (any case) is always the data folder, even when it holds only the split archives
/// (`Data/BasicData.wolf`, `Data/MapData.wolf`, ...): its parent is the game folder.
pub fn game_folder(data_dir: &Path) -> Option<&Path> {
    let named_data = data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("data"));
    let is_the_game_folder = !named_data
        && !data_dir.is_file()
        && !data_dir.join("BasicData").is_dir()
        && !data_dir.join("MapData").is_dir()
        && ["Data.wolf", "BasicData.wolf", "basicdata.wolf"]
            .iter()
            .any(|archive| data_dir.join(archive).is_file());
    if is_the_game_folder {
        Some(data_dir)
    } else {
        data_dir.parent()
    }
}

/// True if [`open_files`] of `data_dir` mounts a container: `data_dir` is
/// one, or one of the files in it is named like one.
pub fn mounts_archives(data_dir: &Path, registry: &ContainerRegistry) -> bool {
    let named_like_one = |path: &Path| {
        path.to_str()
            .is_some_and(|name| registry.is_container_name(name))
    };
    if data_dir.is_file() {
        return named_like_one(data_dir);
    }
    std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| named_like_one(&entry.path()))
}

/// The files of `data_dir`: the loose files first, then each `*.wolf` archive
/// in it ([`wolf_host::open_dir_files`]). A `.wolf` archive file given as
/// `data_dir` is mounted as the root; beside `Data.wolf` the sibling `*.wolf`
/// archives are mounted too (`SE.wolf` as `SE/…`), while any other archive
/// stands alone. One that cannot be read serves nothing.
pub fn open_files(data_dir: &Path, registry: &ContainerRegistry) -> Arc<dyn GameFiles> {
    if data_dir.is_file() {
        return wolf_host::open_archive_files_with(data_dir, registry)
            .unwrap_or_else(|| Arc::new(wolf_host::MemoryFiles::default()));
    }
    wolf_host::open_dir_files_with(data_dir, registry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn load_from(data_dir: Option<&Path>) -> LoadedGame {
        super::load_from(data_dir, &ContainerRegistry::builtin())
    }

    fn open_files(data_dir: &Path) -> Arc<dyn GameFiles> {
        super::open_files(data_dir, &ContainerRegistry::builtin())
    }

    fn discover_data_dir(explicit: Option<&Path>) -> Option<PathBuf> {
        super::discover_data_dir(explicit, &ContainerRegistry::builtin())
    }

    fn is_data_dir(dir: &Path) -> bool {
        super::is_data_dir(dir, &ContainerRegistry::builtin())
    }

    fn first_data_dir(
        explicit: Option<&Path>,
        env: Option<PathBuf>,
        exe_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        super::first_data_dir(explicit, env, exe_dir, &ContainerRegistry::builtin())
    }

    use wolf_core::Databases;
    use wolf_host::DirFiles;
    use wolf_host::assets::{load_autotile_textures, load_event_textures};
    use wolf_host::stub_container::{container, registry as stub_registry};
    use wolf_host::{AssetLoader, LoadedGame};
    use wolf_parsers::WolfString;

    fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data")
    }

    #[test]
    fn lists_directory_entries_sorted() {
        let files = DirFiles::new(&fixture_dir());
        let maps = files.list("MapData");
        assert!(
            maps.contains(&"MapData/SampleMap.mps".to_owned()),
            "{maps:?}"
        );
        assert!(maps.is_sorted());
        assert!(files.list("NoSuchFolder").is_empty());
        // The empty folder is the Data folder itself.
        let root = files.list("");
        assert!(root.contains(&"MapData".to_owned()), "{root:?}");
        assert!(root.iter().all(|path| !path.starts_with('/')));
        assert!(files.read("BasicData/Game.dat").is_some());
        assert_eq!(files.read("BasicData/Missing.dat"), None);
    }

    #[test]
    fn files_and_folders_are_found_ignoring_case() {
        let root = std::env::temp_dir().join(format!("easywolf-dirfiles-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Systemfile")).unwrap();
        std::fs::write(root.join("Systemfile/Title.PNG"), b"png").unwrap();
        let files = DirFiles::new(&root);
        assert_eq!(files.read("SystemFile/title.png"), Some(b"png".to_vec()));
        assert_eq!(files.list("SystemFile"), ["SystemFile/Title.PNG"]);
        assert_eq!(files.read("SystemFile/other.png"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn data_beside_the_executable_is_found_before_the_working_directory() {
        let root = scratch_dir("beside-exe");
        let explicit = root.join("explicit");
        std::fs::create_dir_all(explicit.join("MapData")).unwrap();
        let game = root.join("game");
        std::fs::create_dir_all(game.join("Data/BasicData")).unwrap();

        // No argument or environment: the Data folder beside the executable.
        let found = first_data_dir(None, None, Some(&game));
        assert_eq!(found, Some(game.join("Data")));
        // The CLI argument and the environment still win.
        assert_eq!(
            first_data_dir(Some(&explicit), None, Some(&game)),
            Some(explicit.clone())
        );
        assert_eq!(
            first_data_dir(None, Some(explicit.clone()), Some(&game)),
            Some(explicit)
        );
        // An empty executable folder falls through to the probed defaults.
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_ne!(first_data_dir(None, None, Some(&bare)), Some(bare));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn data_wolf_beside_the_executable_mounts_its_folder() {
        let root = scratch_dir("beside-exe-archive");
        std::fs::write(root.join("Data.wolf"), b"archive").unwrap();
        assert_eq!(first_data_dir(None, None, Some(&root)), Some(root.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn loads_the_fixture_project() {
        let dir = fixture_dir();
        assert!(is_data_dir(&dir));
        let game = load_from(Some(&dir));
        assert_eq!(
            (game.resolution_width, game.resolution_height, game.fps),
            (320, 240, 60)
        );
        assert_eq!(game.title, "New Game");
        assert_eq!((game.map.width, game.map.height), (20, 15));
        // SysDatabase type 7 row 0 "Starting Position": map 0 at (0, 0).
        assert_eq!(game.player_start, (0, 0));
        // The real map and tileset parse; the blank project ships no images.
        assert_eq!(game.tileset.passability_flags.len(), 40);
        assert_eq!(game.synthetic, vec!["tileset texture"]);
    }

    /// A unique, empty scratch directory under the system temp directory.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easywolf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("MapChip")).unwrap();
        dir
    }

    #[test]
    fn the_game_folder_is_the_folder_around_the_data_or_the_one_holding_the_archive() {
        let root = scratch_dir("game-folder");
        // A loose `Data` folder: its parent is the game folder.
        let loose = root.join("Game/Data");
        std::fs::create_dir_all(loose.join("BasicData")).unwrap();
        assert_eq!(
            super::game_folder(&loose),
            Some(root.join("Game").as_path())
        );
        // `Data.wolf` beside `Game.exe`: the data source is the game folder itself.
        let archived = root.join("Archived");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::write(archived.join("Data.wolf"), b"").unwrap();
        assert_eq!(super::game_folder(&archived), Some(archived.as_path()));
        // The split `BasicData.wolf` too.
        let split = root.join("Split");
        std::fs::create_dir_all(&split).unwrap();
        std::fs::write(split.join("BasicData.wolf"), b"").unwrap();
        assert_eq!(super::game_folder(&split), Some(split.as_path()));
        // An archive file given as the data source: the folder it is in.
        assert_eq!(
            super::game_folder(&archived.join("Data.wolf")),
            Some(archived.as_path())
        );
        // A `Data` folder that also holds an archive (`SE.wolf`) is still a `Data` folder.
        std::fs::create_dir_all(loose.join("MapData")).unwrap();
        std::fs::write(loose.join("Data.wolf"), b"").unwrap();
        assert_eq!(
            super::game_folder(&loose),
            Some(root.join("Game").as_path())
        );
        // A `Data` folder holding only the split archives (no loose `BasicData` or `MapData`)
        // is the data folder too, whatever its case: the game folder is its parent.
        for name in ["Data", "data", "DATA"] {
            let game = root.join(format!("SplitData-{name}"));
            let data = game.join(name);
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("BasicData.wolf"), b"").unwrap();
            std::fs::write(data.join("MapData.wolf"), b"").unwrap();
            assert_eq!(super::game_folder(&data), Some(game.as_path()), "{name}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn write_png(path: &Path, width: u32, height: u32) {
        let pixels = vec![255u8; (width * height * 4) as usize];
        image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8).unwrap();
    }

    #[test]
    fn loads_autotile_images_per_slot() {
        let dir = scratch_dir("autotiles");
        write_png(&dir.join("MapChip/Auto_A.png"), 32, 80);
        write_png(&dir.join("MapChip/Auto_B.png"), 16, 80);
        std::fs::write(dir.join("MapChip/Auto_Bad.png"), b"not a png").unwrap();
        let mut tileset = AssetLoader::create_synthetic_tileset();
        tileset.auto_tile_files = [
            r"MapChip\Auto_A.png", // relative to Data, with a WOLF separator
            "",                    // unused slot
            "Auto_B.png",          // relative to MapChip
            "MapChip/Missing.png",
            "MapChip/Auto_Bad.png",
        ]
        .map(WolfString::new)
        .to_vec();

        let textures = load_autotile_textures(&DirFiles::new(&dir), &tileset);
        let sizes: Vec<_> = textures
            .iter()
            .map(|t| t.as_ref().map(|t| (t.width, t.height)))
            .collect();
        assert_eq!(
            sizes,
            vec![Some((32, 80)), None, Some((16, 80)), None, None]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An event at (1, 1) whose single page shows `graphic_name`.
    fn event_with_graphic(id: u32, graphic_name: &str) -> wolf_parsers::map::WolfMapEvent {
        let page = wolf_parsers::map::WolfEventPage {
            graphic_tile_id: -1,
            graphic_name: WolfString::new(graphic_name),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0x23,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        };
        wolf_parsers::map::WolfMapEvent {
            id,
            name: WolfString::new("npc"),
            x: 1,
            y: 1,
            pages: vec![page],
        }
    }

    #[test]
    fn loads_each_event_sheet_once() {
        let dir = scratch_dir("event-sheets");
        std::fs::create_dir_all(dir.join("CharaChip")).unwrap();
        write_png(&dir.join("CharaChip/Npc_A.png"), 72, 128);
        write_png(&dir.join("CharaChip/Npc_B.png"), 84, 84);
        std::fs::write(dir.join("CharaChip/Bad.png"), b"not a png").unwrap();
        let mut map = AssetLoader::create_synthetic_map(4, 4);
        map.events = vec![
            event_with_graphic(0, "CharaChip/Npc_A.png"),
            event_with_graphic(1, "CharaChip/Npc_A.png"), // shared sheet
            event_with_graphic(2, r"Other\Npc_B.png"),    // found by file name
            event_with_graphic(3, "CharaChip/Missing.png"),
            event_with_graphic(4, "CharaChip/Bad.png"),
            event_with_graphic(5, ""), // no sheet
        ];
        // Later pages are loaded too.
        write_png(&dir.join("CharaChip/Npc_C.png"), 48, 64);
        let mut later = event_with_graphic(6, "");
        later
            .pages
            .push(event_with_graphic(7, "CharaChip/Npc_C.png").pages[0].clone());
        map.events.push(later);

        let textures = load_event_textures(&DirFiles::new(&dir), &map);
        let mut sizes: Vec<_> = textures
            .iter()
            .map(|(name, t)| (name.as_str(), (t.width, t.height)))
            .collect();
        sizes.sort();
        assert_eq!(
            sizes,
            vec![
                ("CharaChip/Npc_A.png", (72, 128)),
                ("CharaChip/Npc_C.png", (48, 64)),
                (r"Other\Npc_B.png", (84, 84)),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_maps_by_id_from_the_system_database() {
        // The blank project's map settings name MapData/SampleMap.mps as map 0.
        let map = AssetLoader::load_map_by_id(&DirFiles::new(&fixture_dir()), 0).expect("map 0");
        assert_eq!((map.width, map.height), (20, 15));
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&fixture_dir()), 1).is_none());
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&fixture_dir()), u32::MAX).is_none());
    }

    #[test]
    fn falls_back_to_numbered_and_sample_game_map_files() {
        let dir = scratch_dir("maps-by-id");
        std::fs::create_dir_all(dir.join("MapData")).unwrap();
        let blank = fixture_dir().join("MapData/SampleMap.mps");
        std::fs::copy(&blank, dir.join("MapData/Map005.mps")).unwrap();
        std::fs::copy(&blank, dir.join("MapData/SampleMapB.mps")).unwrap();
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&dir), 5).is_some());
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&dir), 2).is_some());
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&dir), 1).is_none());
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&dir), 4).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The WOLF RPG Editor Sample Game (the frozen `sample_en`, not checked in).
    /// Skipped when absent.
    #[test]
    fn loads_sample_game_maps_by_id() {
        let Some(dir) = crate::fixtures::path("sample_en/Data") else {
            return;
        };
        let summary = |id| {
            let map = AssetLoader::load_map_by_id(&DirFiles::new(&dir), id).expect("sample map");
            let first = map.events.first().map(|e| e.name.as_str().to_owned());
            (map.width, map.height, map.events.len(), first)
        };
        let name = |s: &str| Some(s.to_owned());
        assert_eq!(summary(0), (20, 15, 1, name("Title Event")));
        assert_eq!(summary(1), (40, 30, 24, name("Yuichi")));
        assert_eq!(summary(2), (30, 30, 6, name("Enemy Encounter")));
        assert_eq!(summary(3), (40, 30, 5, name("Transfer to Entrance")));
        assert!(AssetLoader::load_map_by_id(&DirFiles::new(&dir), 4).is_none());
        // Map 1's assets: its tileset image and the sheets of its NPCs.
        let map = AssetLoader::load_map_by_id(&DirFiles::new(&dir), 1).unwrap();
        let mut synthetic = Vec::new();
        let assets = AssetLoader::load_map_assets(&DirFiles::new(&dir), &map, 16, &mut synthetic);
        assert!(synthetic.is_empty(), "{synthetic:?}");
        assert_eq!(assets.event_textures.len(), 15);
        assert!(
            assets
                .event_textures
                .contains_key("CharaChip/Animal_Chicken.png")
        );
    }

    #[test]
    fn loads_databases_and_common_events() {
        let game = load_from(Some(&fixture_dir()));
        let dbs = &game.databases;
        assert!(dbs.user.is_some() && dbs.variable.is_some() && dbs.system.is_some());
        assert!(!game.common_events.is_empty());
        let synthetic = load_from(None);
        assert_eq!(synthetic.databases, Databases::default());
        assert!(synthetic.common_events.is_empty());
    }

    #[test]
    fn games_without_autotile_images_load_empty_slots() {
        let game = load_from(None);
        assert_eq!(game.autotile_textures.len(), 31);
        assert!(game.autotile_textures.iter().all(Option::is_none));
        // The blank project names 31 images it does not ship.
        let game = load_from(Some(&fixture_dir()));
        assert_eq!(
            game.autotile_textures.len(),
            game.tileset.auto_tile_files.len()
        );
        assert!(game.autotile_textures.iter().all(Option::is_none));
    }

    #[test]
    fn data_dir_detection() {
        assert!(is_data_dir(&fixture_dir()));
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(!is_data_dir(&src));
        assert!(!is_data_dir(Path::new("/definitely/not/here")));
        // An explicit directory with data wins over every other source.
        assert_eq!(discover_data_dir(Some(&fixture_dir())), Some(fixture_dir()));
    }

    #[test]
    fn archives_count_as_data_sources() {
        let dir = scratch_dir("archive-sources");
        // A folder with only a sound archive is not a game.
        std::fs::write(dir.join("SE.wolf"), b"x").unwrap();
        assert!(!is_data_dir(&dir));
        // A folder holding `Data.wolf` is, however the archive reads.
        std::fs::write(dir.join("Data.wolf"), b"x").unwrap();
        assert!(is_data_dir(&dir));
        // So is the archive named directly, ignoring case.
        assert!(is_data_dir(&dir.join("Data.wolf")));
        std::fs::write(dir.join("GAME.WOLF"), b"x").unwrap();
        assert!(is_data_dir(&dir.join("GAME.WOLF")));
        // Other files are not.
        std::fs::write(dir.join("Game.ini"), b"x").unwrap();
        assert!(!is_data_dir(&dir.join("Game.ini")));
        assert_eq!(
            discover_data_dir(Some(&dir.join("Data.wolf"))),
            Some(dir.join("Data.wolf"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_split_basic_data_archive_is_a_data_source() {
        // A split game ships BasicData.wolf and MapData.wolf, no Data.wolf.
        let dir = scratch_dir("split-archive");
        std::fs::write(dir.join("MapData.wolf"), b"x").unwrap();
        assert!(!is_data_dir(&dir), "the map archive alone is not enough");
        std::fs::write(dir.join("BasicData.wolf"), b"x").unwrap();
        assert!(is_data_dir(&dir));
        let lower = scratch_dir("split-archive-lower");
        std::fs::write(lower.join("basicdata.wolf"), b"x").unwrap();
        assert!(is_data_dir(&lower));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&lower);
    }

    #[test]
    fn a_folder_of_archives_the_registry_reads_is_a_data_source() {
        let dir = scratch_dir("named-archives");
        std::fs::write(dir.join("MapData.data"), b"x").unwrap();
        let registry = wolf_host::sideload::test_support::registry_reading("data");
        assert!(
            !super::is_data_dir(&dir, &registry),
            "the map archive alone is not enough"
        );
        std::fs::write(dir.join("BasicData.data"), b"x").unwrap();
        assert!(super::is_data_dir(&dir, &registry));
        assert!(
            !is_data_dir(&dir),
            "the built-in registry reads no .data archive"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every file below `dir` as a path relative to it (with `/`) and its bytes.
    fn files_below(dir: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(root: &Path, dir: &Path, found: &mut Vec<(String, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, found);
                } else {
                    let relative = path.strip_prefix(root).unwrap();
                    let name = relative.to_string_lossy().replace('\\', "/");
                    found.push((name, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        walk(dir, dir, &mut found);
        found.sort();
        found
    }

    /// The blank project's `Data` tree as one `Data.stub` container.
    fn blank_project_container() -> Vec<u8> {
        let files = files_below(&fixture_dir());
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        container(&files)
    }

    /// A game that is one container, named as the data source, boots as its loose tree does.
    #[test]
    fn boots_from_a_container_path() {
        let dir = scratch_dir("container-path");
        let archive = dir.join("Data.stub");
        std::fs::write(&archive, blank_project_container()).unwrap();
        let registry = stub_registry();
        assert!(super::is_data_dir(&archive, &registry));
        let game = super::load_from(Some(&archive), &registry);
        let loose = load_from(Some(&fixture_dir()));
        assert!(
            !game.synthetic.contains(&"game data"),
            "{:?}",
            game.synthetic
        );
        assert_eq!(game.title, loose.title);
        assert_eq!(
            (game.resolution_width, game.resolution_height, game.fps),
            (loose.resolution_width, loose.resolution_height, loose.fps)
        );
        assert_eq!(
            (game.map.width, game.map.height),
            (loose.map.width, loose.map.height)
        );
        assert_eq!(game.player_start, loose.player_start);
        assert_eq!(game.synthetic, loose.synthetic);
        assert!(!game.common_events.is_empty());
        assert!(game.databases.system.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn boots_from_a_folder_holding_only_a_container() {
        let only =
            std::env::temp_dir().join(format!("easywolf-container-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&only);
        std::fs::create_dir_all(&only).unwrap();
        std::fs::write(only.join("Data.stub"), blank_project_container()).unwrap();
        let registry = stub_registry();
        assert!(super::mounts_archives(&only, &registry));
        let game = super::load_from(Some(&only), &registry);
        let loose = load_from(Some(&fixture_dir()));
        assert_eq!(game.title, loose.title);
        assert_eq!(game.synthetic, loose.synthetic);
        assert_eq!(game.player_start, loose.player_start);
        let _ = std::fs::remove_dir_all(&only);
    }

    #[test]
    fn custom_archive_path_mounts_only_itself() {
        let dir = scratch_dir("custom-archive");
        std::fs::write(dir.join("Data.stub"), blank_project_container()).unwrap();
        std::fs::write(
            dir.join("Custom.stub"),
            container(&[("Sound.ogg", b"OggS".as_slice())]),
        )
        .unwrap();
        let files = super::open_files(&dir.join("Custom.stub"), &stub_registry());
        assert!(files.read("Sound.ogg").is_some());
        assert_eq!(
            files.read("BasicData/Game.dat"),
            None,
            "no sibling Data container"
        );
        assert_eq!(files.read("Custom/Sound.ogg"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A game's sound effects in `Data/SE.<container>` are read below `SE/`, beside the loose files.
    #[test]
    fn a_sound_container_in_the_data_folder_serves_its_sounds_below_the_loose_files() {
        let dir = scratch_dir("sound-container");
        std::fs::create_dir_all(dir.join("BasicData")).unwrap();
        std::fs::write(dir.join("BasicData/Game.dat"), b"dat").unwrap();
        let sound = "SE/Outside.ogg";
        std::fs::write(
            dir.join("SE.stub"),
            container(&[("Outside.ogg", b"OggS".as_slice())]),
        )
        .unwrap();
        let files = super::open_files(&dir, &stub_registry());
        let bytes = files.read(sound).expect("sound from SE.stub");
        assert!(bytes.starts_with(b"OggS"));
        assert!(files.list("SE").contains(&sound.to_owned()));
        // Loose files still come from the disk.
        assert_eq!(files.read("BasicData/Game.dat"), Some(b"dat".to_vec()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_mounts_archives_only_when_one_is_named_like_a_container() {
        let registry = ContainerRegistry::builtin();
        let dir = scratch_dir("mounts-archives");
        assert!(!mounts_archives(&dir, &registry));
        std::fs::write(dir.join("Notes.txt"), b"x").unwrap();
        assert!(!mounts_archives(&dir, &registry));
        std::fs::write(dir.join("SE.WOLF"), b"x").unwrap();
        assert!(mounts_archives(&dir, &registry));
        assert!(mounts_archives(&dir.join("SE.WOLF"), &registry));
        assert!(!mounts_archives(&dir.join("Notes.txt"), &registry));
        assert!(!mounts_archives(&dir.join("Missing"), &registry));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_archives_are_skipped_and_loose_files_still_read() {
        let dir = scratch_dir("archives");
        std::fs::write(dir.join("Broken.WOLF"), b"not an archive").unwrap();
        std::fs::write(dir.join("MapChip/Loose.png"), b"png").unwrap();
        let files = open_files(&dir);
        assert_eq!(files.read("MapChip/Loose.png"), Some(b"png".to_vec()));
        assert_eq!(files.read("Broken/anything.ogg"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
