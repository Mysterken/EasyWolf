//! The game's `Data` folder on disk: finding it, and reading it as
//! [`GameFiles`] for [`wolf_host::AssetLoader`].
//!
//! [`discover_data_dir`] finds a WOLF `Data` directory (CLI argument, then
//! `EASYWOLF_DATA_DIR`, then [`DATA_DIR_CANDIDATES`]); [`load_from`] loads
//! the game from it, or a synthetic one without. Loose files and the folder's
//! `.wolf` archives are read as one tree ([`open_files`]).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_host::{
    AssetLoader, FallbackFiles, GameFiles, LoadedGame, WolfArchiveFiles, resolve_ignoring_case,
};
use wolf_parsers::WolfArchive;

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

/// Finds a data directory: `explicit`, then [`DATA_DIR_ENV`], then
/// [`DATA_DIR_CANDIDATES`]. Each must contain WOLF data ([`is_data_dir`]).
pub fn discover_data_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    let env = std::env::var_os(DATA_DIR_ENV).map(PathBuf::from);
    explicit
        .map(Path::to_path_buf)
        .into_iter()
        .chain(env)
        .chain(DATA_DIR_CANDIDATES.iter().map(PathBuf::from))
        .find(|dir| is_data_dir(dir))
}

/// True if `dir` looks like a WOLF `Data` directory.
pub fn is_data_dir(dir: &Path) -> bool {
    dir.join("BasicData").is_dir() || dir.join("MapData").is_dir()
}

/// Loads from `data_dir` without discovery; `None` yields a fully synthetic game.
pub fn load_from(data_dir: Option<&Path>) -> LoadedGame {
    AssetLoader::load_from(data_dir.map(open_files))
}

/// The files of `data_dir`: the loose files first, then each `*.wolf` archive
/// in it (sorted by name). `Data.wolf` holds the `Data` folder itself; any
/// other archive holds the folder of its name, so `SE.wolf` is `SE/…`. An
/// archive that cannot be read is skipped with a warning.
pub fn open_files(data_dir: &Path) -> Rc<dyn GameFiles> {
    let mut files = FallbackFiles::new();
    files.push(Rc::new(DirFiles::new(data_dir)));
    let mut archives: Vec<PathBuf> = std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wolf"))
        })
        .collect();
    archives.sort();
    for path in archives {
        match mount_archive(&path) {
            Ok(archive) => files.push(Rc::new(archive)),
            Err(error) => eprintln!("skipped archive {}: {error}", path.display()),
        }
    }
    Rc::new(files)
}

fn mount_archive(path: &Path) -> Result<WolfArchiveFiles, Box<dyn std::error::Error>> {
    let bytes = std::fs::read(path)?;
    let archive = WolfArchive::open(&bytes)?;
    let stem = path.file_stem().map(|stem| stem.to_string_lossy());
    let prefix = stem
        .filter(|stem| !stem.eq_ignore_ascii_case("Data"))
        .map(|stem| stem.into_owned());
    Ok(WolfArchiveFiles::new(archive, Rc::new(bytes), prefix))
}

/// A `Data` directory on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirFiles {
    root: PathBuf,
}

impl DirFiles {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }
}

impl GameFiles for DirFiles {
    /// The file, or the one whose path differs only in case: the game's
    /// names come from a case-insensitive Windows disk.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(path))
            .ok()
            .or_else(|| std::fs::read(resolve_ignoring_case(&self.root, path)?).ok())
    }

    /// Sorted, so the choice among them is deterministic (`read_dir` order
    /// is not).
    fn list(&self, dir: &str) -> Vec<String> {
        let folder = Some(self.root.join(dir))
            .filter(|folder| folder.is_dir())
            .or_else(|| resolve_ignoring_case(&self.root, dir));
        let mut entries: Vec<String> = folder
            .and_then(|folder| std::fs::read_dir(folder).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                }
            })
            .collect();
        entries.sort();
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::Databases;
    use wolf_host::assets::{load_autotile_textures, load_event_textures};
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

    /// The WOLF RPG Editor Sample Game (`.targets/wolf_game`, not checked in).
    /// Skipped when absent.
    #[test]
    fn loads_sample_game_maps_by_id() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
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

    /// a Wolf game keeps its sound effects in `Data/SE.wolf` (`.targets/mayoroba`,
    /// not checked in). Skipped when absent.
    #[test]
    fn mayoroba_vfs_reads_archive_audio() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/mayoroba/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
        let files = open_files(&dir);
        let sound = "SE/BGS_Amusementpark_Outside.ogg";
        let bytes = files.read(sound).expect("sound from SE.wolf");
        assert!(bytes.starts_with(b"OggS"));
        assert!(files.list("SE").contains(&sound.to_owned()));
        // Loose files still come from the disk.
        assert!(files.read("BasicData/Game.dat").is_some());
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
