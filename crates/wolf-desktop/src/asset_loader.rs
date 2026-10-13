//! Game asset discovery and loading, with synthetic stand-ins for anything missing.
//!
//! [`AssetLoader::load`] finds a WOLF `Data` directory (CLI argument, then
//! `EASYWOLF_DATA_DIR`, then [`DATA_DIR_CANDIDATES`]) and loads from it.
//! [`AssetLoader::load_from`] loads from a given directory, or none at all.
//! Every asset that cannot be found or parsed is replaced by a procedural
//! stand-in, so the runner always boots.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use wolf_core::{CommonEvents, Databases, SystemInfo};
use wolf_parsers::tileset::passability::{ALL_BLOCKED, STAR_ABOVE};
use wolf_parsers::{
    WolfCommonEventData, WolfDatabase, WolfGameDat, WolfMap, WolfString, WolfTileSet,
    WolfTileSetData,
};
use wolf_render::{BASE_TILESET_COLUMNS, Color, Texture};

pub const DEFAULT_TILE_SIZE: u32 = 16;
pub const DEFAULT_RESOLUTION_WIDTH: u32 = 320;
pub const DEFAULT_RESOLUTION_HEIGHT: u32 = 240;
pub const DEFAULT_FPS: u32 = 60;
pub const DEFAULT_TITLE: &str = "EasyWolf - Vertical Slice";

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

/// Larger resolutions in Game.dat are treated as corrupt.
const MAX_RESOLUTION: u32 = 4096;

/// Maps tried first; otherwise the first `.mps` in `MapData/`.
const MAP_CANDIDATES: [&str; 3] = [
    "MapData/SampleMapA.mps",
    "MapData/SampleMap.mps",
    "MapData/TitleMap.mps",
];
/// Map files by ID in the Sample Game, for data without a system database.
pub const SAMPLE_GAME_MAPS: [&str; 4] = [
    "MapData/TitleMap.mps",
    "MapData/SampleMapA.mps",
    "MapData/SampleMapB.mps",
    "MapData/Dungeon.mps",
];
/// System database file pairs (`.project`, `.dat`), in both spellings seen:
/// the Sample Game's `SysDataBase` and the blank project's `SysDatabase`.
const SYSTEM_DATABASE_FILES: [(&str, &str); 2] = [
    ("BasicData/SysDataBase.project", "BasicData/SysDataBase.dat"),
    ("BasicData/SysDatabase.project", "BasicData/SysDatabase.dat"),
];
/// System database type holding the map settings, one row per map ID.
const MAP_SETTINGS_TYPE: usize = 0;
/// String slot of a map settings row holding the map's file name.
const MAP_FILENAME_SLOT: usize = 0;

/// Protagonist sheets tried in order: the Sample Game's heroine Wolfarl, then
/// the generic hero; otherwise the first PNG in `CharaChip/`.
const PLAYER_SPRITES: [&str; 2] = [
    "CharaChip/Special_Wolfarl.png",
    "CharaChip/Chara_Hero1_USM.png",
];

/// Tile IDs of the synthetic map and tileset.
pub mod synthetic_tiles {
    pub const GRASS: u32 = 1;
    pub const WALL: u32 = 2;
    pub const WATER: u32 = 3;
    /// Semi-transparent overhead canopy, drawn above characters.
    pub const STAR: u32 = 5;
}

/// The cell holding the synthetic map's overhead canopy.
pub const SYNTHETIC_STAR_CELL: (u32, u32) = (5, 5);

/// Everything the engine needs to run, real or synthetic.
#[derive(Debug, Clone)]
pub struct LoadedGame {
    pub title: String,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub fps: u32,
    pub map: WolfMap,
    pub tileset: WolfTileSet,
    pub base_texture: Texture,
    /// Autotile images parallel to `tileset.auto_tile_files`; `None` where the
    /// slot is unused or its image is missing.
    pub autotile_textures: Vec<Option<Texture>>,
    pub player_texture: Texture,
    /// Character sheets of the map's events, by the `graphic_name` of their
    /// first page. Sheets that are missing or fail to decode are absent.
    pub event_textures: HashMap<String, Texture>,
    pub tile_size: u32,
    pub player_start: (i32, i32),
    /// The directory assets were read from, if any.
    pub data_dir: Option<PathBuf>,
    /// The map's ID in the map settings, if it could be resolved.
    pub map_id: Option<u32>,
    /// The user, variable and system databases events read and write.
    pub databases: Databases,
    /// `BasicData/CommonEvent.dat`, by ID and name.
    pub common_events: CommonEvents,
    /// Assets replaced by synthetic stand-ins, for the boot log.
    pub synthetic: Vec<&'static str>,
    /// The read-only system variables 111..=119, from `Game.dat`; the
    /// screen size is the one the game runs at.
    pub system_info: SystemInfo,
}

/// What a map is drawn with besides itself.
#[derive(Debug, Clone)]
pub struct MapAssets {
    pub tileset: WolfTileSet,
    pub base_texture: Texture,
    /// Autotile images parallel to `tileset.auto_tile_files`.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Character sheets of the map's events, by page `graphic_name`.
    pub event_textures: HashMap<String, Texture>,
}

pub struct AssetLoader;

impl AssetLoader {
    /// Finds a data directory: `explicit`, then [`DATA_DIR_ENV`], then
    /// [`DATA_DIR_CANDIDATES`]. Each must contain WOLF data ([`Self::is_data_dir`]).
    pub fn discover_data_dir(explicit: Option<&Path>) -> Option<PathBuf> {
        let env = std::env::var_os(DATA_DIR_ENV).map(PathBuf::from);
        explicit
            .map(Path::to_path_buf)
            .into_iter()
            .chain(env)
            .chain(DATA_DIR_CANDIDATES.iter().map(PathBuf::from))
            .find(|dir| Self::is_data_dir(dir))
    }

    /// True if `dir` looks like a WOLF `Data` directory.
    pub fn is_data_dir(dir: &Path) -> bool {
        dir.join("BasicData").is_dir() || dir.join("MapData").is_dir()
    }

    /// Discovers a data directory and loads from it.
    pub fn load(explicit: Option<&Path>) -> LoadedGame {
        Self::load_from(Self::discover_data_dir(explicit).as_deref())
    }

    /// Loads from `data_dir` without discovery; `None` yields a fully synthetic game.
    pub fn load_from(data_dir: Option<&Path>) -> LoadedGame {
        let mut synthetic = Vec::new();

        let game = data_dir.and_then(load_game_dat);
        if game.is_none() {
            synthetic.push("game settings");
        }
        let title = match &game {
            Some(game) if !game.title.as_str().is_empty() => game.title.as_str().to_owned(),
            _ => DEFAULT_TITLE.to_owned(),
        };
        let (resolution_width, resolution_height) = game
            .as_ref()
            .map(|g| (g.resolution_width, g.resolution_height))
            .filter(|&(w, h)| {
                (1..=MAX_RESOLUTION).contains(&w) && (1..=MAX_RESOLUTION).contains(&h)
            })
            .unwrap_or((DEFAULT_RESOLUTION_WIDTH, DEFAULT_RESOLUTION_HEIGHT));
        let system_info = SystemInfo {
            screen_width: i32::try_from(resolution_width).unwrap_or(i32::MAX),
            screen_height: i32::try_from(resolution_height).unwrap_or(i32::MAX),
            ..game
                .as_ref()
                .map(SystemInfo::from_game_dat)
                .unwrap_or_default()
        };
        let fps = game
            .as_ref()
            .map(|g| u32::from(g.fps))
            .filter(|&fps| fps > 0)
            .unwrap_or(DEFAULT_FPS);

        // A synthetic map only makes sense with its own tileset and texture.
        let real_map = data_dir.and_then(|dir| load_map(dir).map(|loaded| (dir, loaded)));
        let mut map_id = None;
        let (map, assets) = match real_map {
            Some((dir, (map, path))) => {
                map_id = map_id_for_path(dir, &path);
                let assets = Self::load_map_assets(dir, &map, &mut synthetic);
                (map, assets)
            }
            None => {
                synthetic.extend(["map", "tileset", "tileset texture"]);
                let tileset = Self::create_synthetic_tileset();
                let assets = MapAssets {
                    autotile_textures: vec![None; tileset.auto_tile_files.len()],
                    tileset,
                    base_texture: Self::create_synthetic_tileset_texture(DEFAULT_TILE_SIZE),
                    event_textures: HashMap::new(),
                };
                (Self::create_synthetic_map(20, 15), assets)
            }
        };
        let MapAssets {
            tileset,
            base_texture,
            autotile_textures,
            event_textures,
        } = assets;

        let player_texture = data_dir.and_then(load_player_texture).unwrap_or_else(|| {
            synthetic.push("player sprite");
            Self::create_synthetic_player_texture(24, 32)
        });

        let player_start = load_player_start(data_dir, &map);

        LoadedGame {
            title,
            resolution_width,
            resolution_height,
            fps,
            map,
            tileset,
            base_texture,
            autotile_textures,
            player_texture,
            event_textures,
            tile_size: DEFAULT_TILE_SIZE,
            player_start,
            data_dir: data_dir.map(Path::to_path_buf),
            map_id,
            databases: data_dir.map(load_databases).unwrap_or_default(),
            common_events: data_dir.map(load_common_events).unwrap_or_default(),
            synthetic,
            system_info,
        }
    }

    /// The tileset and images `map` is drawn with, loaded from `dir`. A missing
    /// tileset or base image is replaced by the synthetic one, and named in
    /// `synthetic`.
    pub fn load_map_assets(
        dir: &Path,
        map: &WolfMap,
        synthetic: &mut Vec<&'static str>,
    ) -> MapAssets {
        let tileset = load_tileset(dir, map.tileset_id).unwrap_or_else(|| {
            synthetic.push("tileset");
            Self::create_synthetic_tileset()
        });
        let base_texture = load_base_texture(dir, &tileset).unwrap_or_else(|| {
            synthetic.push("tileset texture");
            Self::create_synthetic_tileset_texture(DEFAULT_TILE_SIZE)
        });
        MapAssets {
            autotile_textures: load_autotile_textures(dir, &tileset),
            event_textures: load_event_textures(dir, map),
            tileset,
            base_texture,
        }
    }

    /// Map `map_id` (the ID command 130 transfers to), parsed from `dir`.
    ///
    /// The file is the "Map Filename" (first string field) of row `map_id` in
    /// the system database's map settings (type 0 of `SysDataBase`). Without
    /// that, `MapData/Map<ID>.mps` (3 digits) is tried, then the Sample Game's
    /// layout ([`SAMPLE_GAME_MAPS`]).
    pub fn load_map_by_id(dir: &Path, map_id: u32) -> Option<WolfMap> {
        let named = map_file_from_system_db(dir, map_id).map(|file| data_path(dir, &file));
        let numbered = dir.join(format!("MapData/Map{map_id:03}.mps"));
        let sample = usize::try_from(map_id)
            .ok()
            .and_then(|index| SAMPLE_GAME_MAPS.get(index))
            .map(|file| dir.join(file));
        first_parsed(named.into_iter().chain([numbered]).chain(sample), |b| {
            WolfMap::from_bytes(b).ok()
        })
    }

    /// A 3-layer room: grass floor, stone perimeter walls, and an overhead
    /// canopy at [`SYNTHETIC_STAR_CELL`] on the top layer.
    pub fn create_synthetic_map(width: u32, height: u32) -> WolfMap {
        use synthetic_tiles::{GRASS, STAR, WALL};
        let cells = width as usize * height as usize;
        let mut tiles = vec![u32::MAX; cells * 3];
        for y in 0..height {
            for x in 0..width {
                let edge = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
                tiles[y as usize * width as usize + x as usize] = if edge { WALL } else { GRASS };
            }
        }
        let (sx, sy) = SYNTHETIC_STAR_CELL;
        if sx + 1 < width && sy + 1 < height {
            tiles[2 * cells + sy as usize * width as usize + sx as usize] = STAR;
        }
        WolfMap {
            is_utf8: true,
            version: 0x67,
            name: WolfString::new("Synthetic Room"),
            tileset_id: 0,
            width,
            height,
            layer_count: 3,
            tiles,
            events: Vec::new(),
            footer_byte: 0x66,
        }
    }

    /// Passability for [`synthetic_tiles`]: walls and water block, the canopy is a star tile.
    pub fn create_synthetic_tileset() -> WolfTileSet {
        use synthetic_tiles::{STAR, WALL, WATER};
        let slots = wolf_core::collision::BASE_TILE_SLOT_OFFSET + 64;
        let mut passability_flags = vec![0; slots];
        let slot = |tile| wolf_core::MapCollision::tile_slot(tile);
        passability_flags[slot(WALL)] = ALL_BLOCKED;
        passability_flags[slot(WATER)] = ALL_BLOCKED;
        passability_flags[slot(STAR)] = STAR_ABOVE;
        WolfTileSet {
            name: WolfString::new("Synthetic"),
            base_tileset_file: WolfString::default(),
            auto_tile_files: vec![WolfString::default(); 31],
            tag_numbers: vec![0; slots],
            passability_flags,
        }
    }

    /// An 8 x 8 grid of `tile_size` tiles, each a flat color with a dark
    /// outline. Tile 0 is a dark "void" so blank maps still show their grid.
    pub fn create_synthetic_tileset_texture(tile_size: u32) -> Texture {
        let palette = [
            Color::rgb(28, 28, 36),        // 0: void
            Color::rgb(34, 139, 34),       // 1: grass
            Color::rgb(105, 105, 105),     // 2: stone wall
            Color::rgb(30, 144, 255),      // 3: water
            Color::rgb(160, 110, 50),      // 4: wood
            Color::rgba(255, 215, 0, 160), // 5: canopy (star), translucent
            Color::rgb(178, 34, 34),       // 6: brick
            Color::rgb(245, 245, 220),     // 7: sand
        ];
        let outline = Color::rgb(20, 20, 20);
        let size = BASE_TILESET_COLUMNS * tile_size;
        let pixels = (0..size)
            .flat_map(|y| (0..size).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (px, py) = (x % tile_size, y % tile_size);
                let tile = (y / tile_size) * BASE_TILESET_COLUMNS + x / tile_size;
                let border = px == 0 || py == 0 || px + 1 == tile_size || py + 1 == tile_size;
                match palette[tile as usize % palette.len()] {
                    color if color.a == 255 && border => outline,
                    color => color,
                }
            })
            .collect();
        Texture::from_rgba(size, size, pixels).unwrap_or_else(|_| empty_texture())
    }

    /// A 3 x 4 character sheet of `frame_w` x `frame_h` frames: a body colored
    /// by facing row (down blue, left red, right green, up yellow) and a white
    /// foot whose position follows the walking column.
    pub fn create_synthetic_player_texture(frame_w: u32, frame_h: u32) -> Texture {
        const ROW_COLORS: [Color; 4] = [
            Color::rgb(0, 120, 215),
            Color::rgb(232, 17, 35),
            Color::rgb(16, 124, 65),
            Color::rgb(255, 185, 0),
        ];
        let (width, height) = (3 * frame_w, 4 * frame_h);
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (col, row) = (x / frame_w, y / frame_h);
                let (px, py) = (x % frame_w, y % frame_h);
                let foot_x = match col {
                    0 => frame_w / 4,
                    1 => frame_w / 2,
                    _ => (frame_w * 3 / 4).saturating_sub(1),
                };
                let foot = py + 2 >= frame_h && py + 1 < frame_h && px.abs_diff(foot_x) <= 1;
                let body = (frame_h / 4..frame_h.saturating_sub(2)).contains(&py)
                    && (frame_w / 4..frame_w * 3 / 4).contains(&px);
                if foot {
                    Color::WHITE
                } else if body {
                    ROW_COLORS[row as usize % 4]
                } else {
                    Color::TRANSPARENT
                }
            })
            .collect();
        Texture::from_rgba(width, height, pixels).unwrap_or_else(|_| empty_texture())
    }
}

fn empty_texture() -> Texture {
    Texture {
        width: 0,
        height: 0,
        pixels: Vec::new(),
    }
}

/// Resolves a WOLF data-relative path, which may use `\` separators.
fn data_path(dir: &Path, relative: &str) -> PathBuf {
    dir.join(relative.replace('\\', "/"))
}

/// Parses the first of `paths` that reads and parses successfully.
fn first_parsed<T>(
    paths: impl IntoIterator<Item = PathBuf>,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    paths
        .into_iter()
        .find_map(|path| std::fs::read(path).ok().and_then(|bytes| parse(&bytes)))
}

/// Files with extension `ext` directly inside `dir`, sorted so the choice is
/// deterministic (`read_dir` order is not).
fn files_with_extension(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
        .collect();
    files.sort();
    files
}

fn png(bytes: &[u8]) -> Option<Texture> {
    Texture::from_png_bytes(bytes).ok()
}

fn load_game_dat(dir: &Path) -> Option<WolfGameDat> {
    first_parsed(
        [dir.join("BasicData/Game.dat"), dir.join("Game.dat")],
        |b| WolfGameDat::from_bytes(b).ok(),
    )
}

fn load_system_database(dir: &Path) -> Option<WolfDatabase> {
    load_database(dir, &SYSTEM_DATABASE_FILES)
}

/// The first of the `(.project, .dat)` pairs that reads and parses.
fn load_database(dir: &Path, files: &[(&str, &str)]) -> Option<WolfDatabase> {
    files.iter().find_map(|(project, dat)| {
        let project = std::fs::read(dir.join(project)).ok()?;
        let dat = std::fs::read(dir.join(dat)).ok()?;
        WolfDatabase::from_bytes(&project, &dat).ok()
    })
}

/// The user (`DataBase`), variable (`CDataBase`) and system databases; each
/// is `None` when missing or unparsable.
pub fn load_databases(dir: &Path) -> Databases {
    Databases {
        user: load_database(
            dir,
            &[("BasicData/DataBase.project", "BasicData/DataBase.dat")],
        ),
        variable: load_database(
            dir,
            &[("BasicData/CDataBase.project", "BasicData/CDataBase.dat")],
        ),
        system: load_system_database(dir),
    }
}

/// `BasicData/CommonEvent.dat`, or no common events when missing or unparsable.
pub fn load_common_events(dir: &Path) -> CommonEvents {
    std::fs::read(dir.join("BasicData/CommonEvent.dat"))
        .ok()
        .and_then(|bytes| WolfCommonEventData::from_bytes(&bytes).ok())
        .map(|data| CommonEvents::new(&data.events))
        .unwrap_or_default()
}

/// The non-empty file name of map `map_id` in the system database.
fn map_file_from_system_db(dir: &Path, map_id: u32) -> Option<String> {
    let database = load_system_database(dir)?;
    let row = database
        .types
        .get(MAP_SETTINGS_TYPE)?
        .get_row(usize::try_from(map_id).ok()?)?;
    let file = row.get_raw_string(MAP_FILENAME_SLOT)?;
    (!file.is_empty()).then(|| file.to_owned())
}

fn load_tileset(dir: &Path, tileset_id: u32) -> Option<WolfTileSet> {
    let paths = [
        dir.join("BasicData/TileSetData.dat"),
        dir.join("TileSetData.dat"),
    ];
    let data = first_parsed(paths, |b| WolfTileSetData::from_bytes(b).ok())?;
    data.tilesets.into_iter().nth(tileset_id as usize)
}

/// The first of [`MAP_CANDIDATES`] (else of `MapData/*.mps`) that parses,
/// with the path it was read from.
fn load_map(dir: &Path) -> Option<(WolfMap, PathBuf)> {
    let named = MAP_CANDIDATES.iter().map(|name| dir.join(name));
    let any = files_with_extension(&dir.join("MapData"), "mps");
    named.chain(any).find_map(|path| {
        let map = WolfMap::from_bytes(&std::fs::read(&path).ok()?).ok()?;
        Some((map, path))
    })
}

/// The map ID whose map settings name the file at `path` (compared relative
/// to `dir`, ignoring case and separator style).
pub fn map_id_for_path(dir: &Path, path: &Path) -> Option<u32> {
    let normalize = |p: &str| p.replace('\\', "/").to_lowercase();
    let wanted = normalize(&path.strip_prefix(dir).ok()?.to_string_lossy());
    let database = load_system_database(dir)?;
    let settings = database.types.get(MAP_SETTINGS_TYPE)?;
    let index = settings.data.iter().position(|row| {
        row.get_raw_string(MAP_FILENAME_SLOT)
            .is_some_and(|file| normalize(file) == wanted)
    })?;
    u32::try_from(index).ok()
}

/// The tileset's own base image, else the first PNG in `MapChip/`.
fn load_base_texture(dir: &Path, tileset: &WolfTileSet) -> Option<Texture> {
    let file = tileset.base_tileset_file.as_str();
    let named = (!file.is_empty())
        .then(|| [data_path(dir, file), data_path(&dir.join("MapChip"), file)])
        .into_iter()
        .flatten();
    first_parsed(
        named.chain(files_with_extension(&dir.join("MapChip"), "png")),
        png,
    )
}

/// One image per entry of `tileset.auto_tile_files`, resolved like the base
/// image (relative to `dir`, then to `MapChip/`). Unused slots (empty names)
/// and images that are missing or fail to decode are `None`.
pub fn load_autotile_textures(dir: &Path, tileset: &WolfTileSet) -> Vec<Option<Texture>> {
    tileset
        .auto_tile_files
        .iter()
        .map(|file| {
            let file = file.as_str();
            if file.is_empty() {
                return None;
            }
            first_parsed(
                [data_path(dir, file), data_path(&dir.join("MapChip"), file)],
                png,
            )
        })
        .collect()
}

/// The first of [`PLAYER_SPRITES`] that loads, else the first PNG in `CharaChip/`.
fn load_player_texture(dir: &Path) -> Option<Texture> {
    let named = PLAYER_SPRITES.iter().map(|name| dir.join(name));
    first_parsed(
        named.chain(files_with_extension(&dir.join("CharaChip"), "png")),
        png,
    )
}

/// The character sheet of every distinct `graphic_name` on any page of
/// `map`'s events (pages switch as variables change), keyed by that name. Each resolves relative to `dir`, then
/// by file name inside `CharaChip/`; sheets that load from neither are left out.
pub fn load_event_textures(dir: &Path, map: &WolfMap) -> HashMap<String, Texture> {
    let mut textures = HashMap::new();
    let names = map
        .events
        .iter()
        .flat_map(|event| &event.pages)
        .map(|page| page.graphic_name.as_str())
        .filter(|name| !name.is_empty());
    for name in names {
        if textures.contains_key(name) {
            continue;
        }
        let normalized = name.replace('\\', "/");
        let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
        let paths = [data_path(dir, name), dir.join("CharaChip").join(file_name)];
        if let Some(texture) = first_parsed(paths, png) {
            textures.insert(name.to_owned(), texture);
        }
    }
    textures
}

/// The image of picture file `file` (a path under `dir`, such as
/// `Picture/FaceGraphic_Edy.png`), or `None` when it is missing or not a PNG.
pub fn load_picture_texture(dir: &Path, file: &str) -> Option<Texture> {
    first_parsed([data_path(dir, file)], png)
}

/// Probes `TitleMap.mps` for the game's initial player spawn coordinates
/// (transfer command 130 targeting the hero), defaults to (15, 21) for
/// `SampleMapA`, and falls back to the map center.
pub fn load_player_start(dir: Option<&Path>, map: &WolfMap) -> (i32, i32) {
    if let Some(dir) = dir {
        let title_paths = [dir.join("MapData/TitleMap.mps"), dir.join("TitleMap.mps")];
        for path in &title_paths {
            if let Ok(bytes) = std::fs::read(path)
                && let Some(pos) = wolf_parsers::map::find_hero_spawn_in_map_bytes(&bytes)
            {
                return pos;
            }
        }
    }
    if map.name.as_str() == "SampleMapA" {
        return (15, 21);
    }
    let center = |len: u32| i32::try_from(len / 2).unwrap_or(i32::MAX).max(1);
    (center(map.width), center(map.height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::{CollisionWorld, Direction, MapCollision};

    fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data")
    }

    #[test]
    fn synthetic_game_without_a_directory() {
        let game = AssetLoader::load_from(None);
        assert_eq!(game.title, DEFAULT_TITLE);
        assert_eq!((game.resolution_width, game.resolution_height), (320, 240));
        assert_eq!(game.fps, 60);
        assert_eq!(game.tile_size, DEFAULT_TILE_SIZE);
        assert_eq!(game.player_start, (10, 7));
        assert_eq!(game.data_dir, None);
        assert_eq!(
            game.synthetic,
            vec![
                "game settings",
                "map",
                "tileset",
                "tileset texture",
                "player sprite"
            ]
        );
    }

    #[test]
    fn synthetic_map_is_consistent() {
        use synthetic_tiles::{GRASS, STAR, WALL};
        let map = AssetLoader::create_synthetic_map(20, 15);
        assert_eq!((map.width, map.height, map.layer_count), (20, 15, 3));
        assert_eq!(map.tiles.len(), 20 * 15 * 3);
        let at = |layer: usize, x: usize, y: usize| map.tiles[layer * 300 + y * 20 + x];
        assert_eq!(
            (at(0, 0, 0), at(0, 19, 14), at(0, 10, 0)),
            (WALL, WALL, WALL)
        );
        assert_eq!((at(0, 1, 1), at(0, 10, 7)), (GRASS, GRASS));
        assert_eq!(
            (at(1, 5, 5), at(2, 5, 5), at(2, 6, 5)),
            (u32::MAX, STAR, u32::MAX)
        );
        // Tiny maps have no room for the canopy.
        let tiny = AssetLoader::create_synthetic_map(3, 3);
        assert!(tiny.tiles[18..].iter().all(|&t| t == u32::MAX));
    }

    #[test]
    fn synthetic_tileset_matches_the_map() {
        let map = AssetLoader::create_synthetic_map(20, 15);
        let tileset = AssetLoader::create_synthetic_tileset();
        let world = MapCollision::new(&map, &tileset);
        // Grass is open; walls block; the canopy cell is walkable underneath.
        assert!(world.is_passable(10, 7, Direction::Right));
        assert!(!world.is_passable(1, 1, Direction::Left));
        assert!(world.is_passable(5, 4, Direction::Down));
        assert!(tileset.is_star_above(MapCollision::tile_slot(synthetic_tiles::STAR)));
        assert!(!tileset.is_passable_up(MapCollision::tile_slot(synthetic_tiles::WATER)));
    }

    #[test]
    fn synthetic_textures_have_matching_dimensions() {
        let tiles = AssetLoader::create_synthetic_tileset_texture(16);
        assert_eq!((tiles.width, tiles.height), (128, 128));
        assert_eq!(tiles.pixels.len(), 128 * 128);
        // Grass (tile 1): outlined, flat inside.
        assert_eq!(tiles.get_pixel(16, 0), Color::rgb(20, 20, 20));
        assert_eq!(tiles.get_pixel(24, 8), Color::rgb(34, 139, 34));
        // The canopy is translucent everywhere, including its border.
        assert_eq!(tiles.get_pixel(80, 0).a, 160);

        let sheet = AssetLoader::create_synthetic_player_texture(24, 32);
        assert_eq!((sheet.width, sheet.height), (72, 128));
        assert_eq!(sheet.pixels.len(), 72 * 128);
        // Body colored by facing row; transparent around it.
        assert_eq!(sheet.get_pixel(12, 16), Color::rgb(0, 120, 215));
        assert_eq!(sheet.get_pixel(12, 3 * 32 + 16), Color::rgb(255, 185, 0));
        assert_eq!(sheet.get_pixel(0, 0), Color::TRANSPARENT);
        // The foot moves with the walking column.
        assert_eq!(sheet.get_pixel(6, 30), Color::WHITE);
        assert_eq!(sheet.get_pixel(24 + 12, 30), Color::WHITE);
        assert_eq!(sheet.get_pixel(48 + 17, 30), Color::WHITE);
    }

    #[test]
    fn loads_the_fixture_project() {
        let dir = fixture_dir();
        assert!(AssetLoader::is_data_dir(&dir));
        let game = AssetLoader::load_from(Some(&dir));
        assert_eq!(
            (game.resolution_width, game.resolution_height, game.fps),
            (320, 240, 60)
        );
        assert_eq!(game.title, "New Game");
        assert_eq!((game.map.width, game.map.height), (20, 15));
        assert_eq!(game.player_start, (10, 7));
        // The real map and tileset parse; the blank project ships no images.
        assert_eq!(game.tileset.passability_flags.len(), 40);
        assert_eq!(game.synthetic, vec!["tileset texture", "player sprite"]);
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

        let textures = load_autotile_textures(&dir, &tileset);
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

        let textures = load_event_textures(&dir, &map);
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
        let map = AssetLoader::load_map_by_id(&fixture_dir(), 0).expect("map 0");
        assert_eq!((map.width, map.height), (20, 15));
        assert!(AssetLoader::load_map_by_id(&fixture_dir(), 1).is_none());
        assert!(AssetLoader::load_map_by_id(&fixture_dir(), u32::MAX).is_none());
    }

    #[test]
    fn falls_back_to_numbered_and_sample_game_map_files() {
        let dir = scratch_dir("maps-by-id");
        std::fs::create_dir_all(dir.join("MapData")).unwrap();
        let blank = fixture_dir().join("MapData/SampleMap.mps");
        std::fs::copy(&blank, dir.join("MapData/Map005.mps")).unwrap();
        std::fs::copy(&blank, dir.join("MapData/SampleMapB.mps")).unwrap();
        assert!(AssetLoader::load_map_by_id(&dir, 5).is_some());
        assert!(AssetLoader::load_map_by_id(&dir, 2).is_some());
        assert!(AssetLoader::load_map_by_id(&dir, 1).is_none());
        assert!(AssetLoader::load_map_by_id(&dir, 4).is_none());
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
            let map = AssetLoader::load_map_by_id(&dir, id).expect("sample map");
            let first = map.events.first().map(|e| e.name.as_str().to_owned());
            (map.width, map.height, map.events.len(), first)
        };
        let name = |s: &str| Some(s.to_owned());
        assert_eq!(summary(0), (20, 15, 1, name("Title Event")));
        assert_eq!(summary(1), (40, 30, 24, name("Yuichi")));
        assert_eq!(summary(2), (30, 30, 6, name("Enemy Encounter")));
        assert_eq!(summary(3), (40, 30, 5, name("Transfer to Entrance")));
        assert!(AssetLoader::load_map_by_id(&dir, 4).is_none());
        // Map 1's assets: its tileset image and the sheets of its NPCs.
        let map = AssetLoader::load_map_by_id(&dir, 1).unwrap();
        let mut synthetic = Vec::new();
        let assets = AssetLoader::load_map_assets(&dir, &map, &mut synthetic);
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
        let game = AssetLoader::load_from(Some(&fixture_dir()));
        let dbs = &game.databases;
        assert!(dbs.user.is_some() && dbs.variable.is_some() && dbs.system.is_some());
        assert!(!game.common_events.is_empty());
        let synthetic = AssetLoader::load_from(None);
        assert_eq!(synthetic.databases, Databases::default());
        assert!(synthetic.common_events.is_empty());
    }

    #[test]
    fn synthetic_games_have_no_event_sheets() {
        assert!(AssetLoader::load_from(None).event_textures.is_empty());
    }

    #[test]
    fn games_without_autotile_images_load_empty_slots() {
        let game = AssetLoader::load_from(None);
        assert_eq!(game.autotile_textures.len(), 31);
        assert!(game.autotile_textures.iter().all(Option::is_none));
        // The blank project names 31 images it does not ship.
        let game = AssetLoader::load_from(Some(&fixture_dir()));
        assert_eq!(
            game.autotile_textures.len(),
            game.tileset.auto_tile_files.len()
        );
        assert!(game.autotile_textures.iter().all(Option::is_none));
    }

    #[test]
    fn data_dir_detection() {
        assert!(AssetLoader::is_data_dir(&fixture_dir()));
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(!AssetLoader::is_data_dir(&src));
        assert!(!AssetLoader::is_data_dir(Path::new("/definitely/not/here")));
        // An explicit directory with data wins over every other source.
        assert_eq!(
            AssetLoader::discover_data_dir(Some(&fixture_dir())),
            Some(fixture_dir())
        );
    }

    #[test]
    fn normalizes_wolf_paths() {
        assert_eq!(
            data_path(Path::new("Data"), r"MapChip\[Base]Chip.png"),
            Path::new("Data/MapChip/[Base]Chip.png")
        );
    }

    #[test]
    fn player_start_resolution() {
        let synthetic = AssetLoader::create_synthetic_map(20, 15);
        assert_eq!(load_player_start(None, &synthetic), (10, 7));
        let mut sample_a = AssetLoader::create_synthetic_map(40, 30);
        sample_a.name = WolfString::new("SampleMapA");
        assert_eq!(load_player_start(None, &sample_a), (15, 21));
    }
}
