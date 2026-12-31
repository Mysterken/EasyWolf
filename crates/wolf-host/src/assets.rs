//! Game asset loading from a [`GameFiles`] `Data` folder, with synthetic
//! stand-ins for anything missing.
//!
//! [`AssetLoader::load_from`] loads from a `Data` folder, or none at all.
//! Every asset that cannot be found or parsed is replaced by a procedural
//! stand-in, so the runner always boots. Finding the folder is the host's
//! job (a directory on the desktop, fetched files in the browser).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use wolf_core::save::executable_save_magic;
use wolf_core::{CommonEvents, Databases, ImageCrop, InlineImage, SystemInfo, map_panorama};
use wolf_parsers::pe_version::{EXE_VERSION_RECORD, ExeVersion};
use wolf_parsers::tileset::passability::{ALL_BLOCKED, STAR_ABOVE};
use wolf_parsers::{
    WolfCommonEventData, WolfDatabase, WolfGameDat, WolfMap, WolfString, WolfTileSet,
    WolfTileSetData,
};
use wolf_render::{
    BASE_TILESET_COLUMNS, Color, DEFAULT_BASE_FONT_SIZE, FONT_SLOTS, SheetLayout, Texture,
    WindowSkin,
};

use crate::files::{GameFiles, data_path, join};
use crate::refusal::{ProtectTargetMemo, Refusal, refusal_of};
use crate::target::target_for;
use crate::warm_files::WarmFiles;

/// Tile edge of the synthetic game, in pixels.
pub const DEFAULT_TILE_SIZE: u32 = 16;
/// Frame width of the synthetic game, in pixels.
pub const DEFAULT_RESOLUTION_WIDTH: u32 = 320;
/// Frame height of the synthetic game, in pixels.
pub const DEFAULT_RESOLUTION_HEIGHT: u32 = 240;
/// Ticks per second of the synthetic game.
pub const DEFAULT_FPS: u32 = 60;
/// The title of the synthetic game, which has no `Game.dat` at all.
pub const DEFAULT_TITLE: &str = "EasyWolf - Vertical Slice";
/// The title of a game whose `Game.dat` leaves both title fields empty: `Game.exe` shows the
/// editor's name.
pub const EMPTY_GAME_TITLE: &str = "WOLF RPG Editor";

/// Larger resolutions in Game.dat are treated as corrupt.
const MAX_RESOLUTION: u32 = 4096;

/// Maps tried first without a starting position (see
/// [`load_start_position`]); otherwise the first `.mps` in `MapData/`.
const MAP_CANDIDATES: [&str; 3] = [
    "MapData/TitleMap.mps",
    "MapData/SampleMapA.mps",
    "MapData/SampleMap.mps",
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
/// System database type "Position List"; its row 0 is the "Starting
/// Position": fields map ID, X and Y.
const POSITION_LIST_TYPE: usize = 7;
const STARTING_POSITION_ROW: usize = 0;

/// Protagonist sheets tried in order: the Sample Game's heroine Wolfarl, then
/// the generic hero; otherwise the first PNG in `CharaChip/`.
const PLAYER_SPRITES: [&str; 2] = [
    "CharaChip/Special_Wolfarl.png",
    "CharaChip/Chara_Hero1_USM.png",
];

/// Tile IDs of the synthetic map and tileset.
pub mod synthetic_tiles {
    /// Open ground the hero walks on.
    pub const GRASS: u32 = 1;
    /// A wall that blocks the hero.
    pub const WALL: u32 = 2;
    /// Water that blocks the hero.
    pub const WATER: u32 = 3;
    /// Semi-transparent overhead canopy, drawn above characters.
    pub const STAR: u32 = 5;
}

/// The cell holding the synthetic map's overhead canopy.
pub const SYNTHETIC_STAR_CELL: (u32, u32) = (5, 5);

/// The size text starts at and the font families `Game.dat` names:
/// settings byte 0, then strings 3 (the primary font) and 4..=6 (the
/// sub-fonts `\font[1..=3]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFonts {
    /// The base font size, in pixels.
    pub base_size: u32,
    /// The font family names: the main font, then the three sub-fonts.
    pub names: [String; FONT_SLOTS],
}

impl Default for GameFonts {
    fn default() -> Self {
        Self {
            base_size: DEFAULT_BASE_FONT_SIZE,
            names: Default::default(),
        }
    }
}

impl GameFonts {
    fn from_game_dat(game: &WolfGameDat) -> Self {
        let name = |s: &WolfString| s.as_str().to_owned();
        Self {
            base_size: u32::from(game.base_font_size),
            names: [
                name(&game.font),
                name(&game.sub_fonts[0]),
                name(&game.sub_fonts[1]),
                name(&game.sub_fonts[2]),
            ],
        }
    }
}

/// Everything the engine needs to run, real or synthetic.
///
/// `F` is what [`Self::files`] holds: the game's files (`Send + Sync`, shared by reference
/// count), or `()` for a game that was detached from them ([`LoadedGame::detach_files`]), handed
/// to another thread as plain data and given files there again ([`LoadedGame::attach_files`]).
#[derive(Debug, Clone)]
pub struct LoadedGame<F = Arc<dyn GameFiles>> {
    /// The title the window shows.
    pub title: String,
    /// `Game.dat`'s main title and additional title as the file holds them (`strings[0]`,
    /// `strings[8]`), which the title bar template (system string 60) names with `<TITLE>`
    /// and `<TITLE_PLUS>`; [`Self::title`] is the one the window shows.
    pub title_main: String,
    /// The additional title of `Game.dat`.
    pub title_plus: String,
    /// The frame width the game runs at, in pixels.
    pub resolution_width: u32,
    /// The frame height the game runs at, in pixels.
    pub resolution_height: u32,
    /// Ticks per second.
    pub fps: u32,
    /// The map the game starts on.
    pub map: WolfMap,
    /// The tile set of the map.
    pub tileset: WolfTileSet,
    /// The base tile set image.
    pub base_texture: Texture,
    /// Autotile images parallel to `tileset.auto_tile_files`; `None` where the
    /// slot is unused or its image is missing.
    pub autotile_textures: Vec<Option<Texture>>,
    /// The hero's sheet; `None` when the hero starts without a graphic: a
    /// real game whose `Game.dat` has an empty default PC graphic (the v2
    /// game).
    pub player_texture: Option<Texture>,
    /// How the hero's sheet is laid out, from the name of the file it was
    /// loaded from ([`SheetLayout::from_path`]).
    pub player_layout: SheetLayout,
    /// Character sheets of the map's events, by the `graphic_name` of their
    /// first page. Sheets that are missing or fail to decode are absent.
    pub event_textures: HashMap<String, Texture>,
    /// The edge of one map tile, in pixels.
    pub tile_size: u32,
    /// The hero's starting tile.
    pub player_start: (i32, i32),
    /// The `Data` folder assets were read from, if any.
    pub files: Option<F>,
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
    /// The base font size and the font families the game names.
    pub fonts: GameFonts,
    /// Why the game is not played, when it is not ([`Refusal`]): front ends
    /// show the reason and do not start it.
    pub refusal: Option<Refusal>,
    /// The picture `Game.dat` names to show while the game starts (shown in place of a blank
    /// screen during the boot veil); `None` when it names none or the file does not load.
    pub loading_texture: Option<Texture>,
}

impl<F> LoadedGame<F> {
    /// The same game with its files mapped to `G`.
    fn with_files<G>(self, files: Option<G>) -> (LoadedGame<G>, Option<F>) {
        let Self {
            title,
            title_main,
            title_plus,
            resolution_width,
            resolution_height,
            fps,
            map,
            tileset,
            base_texture,
            autotile_textures,
            player_texture,
            player_layout,
            event_textures,
            tile_size,
            player_start,
            files: old,
            map_id,
            databases,
            common_events,
            synthetic,
            system_info,
            fonts,
            refusal,
            loading_texture,
        } = self;
        let game = LoadedGame {
            title,
            title_main,
            title_plus,
            resolution_width,
            resolution_height,
            fps,
            map,
            tileset,
            base_texture,
            autotile_textures,
            player_texture,
            player_layout,
            event_textures,
            tile_size,
            player_start,
            files,
            map_id,
            databases,
            common_events,
            synthetic,
            system_info,
            fonts,
            refusal,
            loading_texture,
        };
        (game, old)
    }
}

impl LoadedGame {
    /// The game without its files, and the files: the game, plain data, moves to another thread
    /// that mounts the files again ([`LoadedGame::attach_files`]).
    pub fn detach_files(self) -> (LoadedGame<()>, Option<Arc<dyn GameFiles>>) {
        self.with_files(None)
    }
}

impl LoadedGame<()> {
    /// The game with `files` to read from again ([`LoadedGame::detach_files`]).
    pub fn attach_files(self, files: Option<Arc<dyn GameFiles>>) -> LoadedGame {
        self.with_files(files).0
    }
}

/// What a map is drawn with besides itself.
#[derive(Debug, Clone)]
pub struct MapAssets {
    /// The tile set of the map.
    pub tileset: WolfTileSet,
    /// The base tile set image.
    pub base_texture: Texture,
    /// Autotile images parallel to `tileset.auto_tile_files`.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Character sheets of the map's events, by page `graphic_name`.
    pub event_textures: HashMap<String, Texture>,
}

/// `info` with the legacy window rule of `title`'s target added to what
/// `Game.dat` selects: an unlisted game's `false` never clears a stored 0 in
/// settings byte 35.
fn with_target_windows(info: SystemInfo, title: &str) -> SystemInfo {
    let legacy = info.legacy_windows || target_for(title).legacy_windows;
    info.with_legacy_windows(legacy)
}

/// Loads the assets of a game from its files; see [`AssetLoader::load_from`].
pub struct AssetLoader;

impl AssetLoader {
    /// Loads from the `Data` folder `files`; `None` yields a fully
    /// synthetic game.
    pub fn load_from(files: Option<Arc<dyn GameFiles>>) -> LoadedGame {
        // The data files are read to be checked for protection and to be parsed: once.
        let memo = files.as_deref().map(ProtectTargetMemo::new);
        let data = memo.as_ref().map(|memo| memo as &dyn GameFiles);
        let refusal = data.and_then(refusal_of);
        let mut synthetic = Vec::new();

        let game = data.and_then(load_game_dat);
        if game.is_none() {
            synthetic.push("game settings");
        }
        let title = match &game {
            Some(game) => title_from_game_dat(game).unwrap_or_else(|| EMPTY_GAME_TITLE.to_owned()),
            None => DEFAULT_TITLE.to_owned(),
        };
        let (resolution_width, resolution_height) = game
            .as_ref()
            .map(|g| (g.resolution_width, g.resolution_height))
            .filter(|&(w, h)| {
                (1..=MAX_RESOLUTION).contains(&w) && (1..=MAX_RESOLUTION).contains(&h)
            })
            .unwrap_or((DEFAULT_RESOLUTION_WIDTH, DEFAULT_RESOLUTION_HEIGHT));
        let parsed_info = SystemInfo {
            screen_width: i32::try_from(resolution_width).unwrap_or(i32::MAX),
            screen_height: i32::try_from(resolution_height).unwrap_or(i32::MAX),
            ..game
                .as_ref()
                .map(SystemInfo::from_game_dat)
                .unwrap_or_default()
        };
        let mut system_info = with_target_windows(parsed_info, &title);
        // Game.dat does not tell which build saves the game: the version of its executable
        // does, as whoever opened the files recorded it.
        let executable = data
            .and_then(|data| data.read(EXE_VERSION_RECORD))
            .and_then(|record| ExeVersion::from_record(&record));
        system_info.executable_save_magic = executable.and_then(executable_save_magic);
        // The few gates `Game.dat` cannot decide: the v2.02a and v2.10 data reads as 2.29.
        system_info.compat = system_info.compat.with_executable(executable);
        // The tile size is Game.dat's settings byte 0: 16 in the
        // Sample Game, 32 in the v2 game.
        // A game without Game.dat keeps the synthetic game's 16.
        let tile_size = game
            .as_ref()
            .and_then(|_| u32::try_from(system_info.tile_size).ok())
            .filter(|&size| size > 0)
            .unwrap_or(DEFAULT_TILE_SIZE);
        let fps = game
            .as_ref()
            .map(|g| u32::from(g.fps))
            .filter(|&fps| fps > 0)
            .unwrap_or(DEFAULT_FPS);

        // A new game starts where the system database says; else on the
        // first map found, at its center. A synthetic map only makes sense
        // with its own tileset and texture.
        // The system database is read and parsed once, for the start position, the map's file and
        // ID, and the databases the events use.
        let system = data.and_then(load_system_database);
        let (map, map_id, player_start, assets) =
            Self::load_start_map(data, system.as_ref(), tile_size, &mut synthetic);
        let MapAssets {
            tileset,
            base_texture,
            autotile_textures,
            event_textures,
        } = assets;
        let (player_texture, player_layout) =
            Self::load_player(data, game.as_ref(), &mut synthetic);

        let player_start = player_start.unwrap_or_else(|| map_center(&map));

        let title_parts = |pick: fn(&WolfGameDat) -> Option<&str>| {
            game.as_ref()
                .and_then(|game| pick(game))
                .unwrap_or_default()
                .to_owned()
        };
        let loading_texture = data.zip(game.as_ref()).and_then(|(data, game)| {
            let file = game.loading_graphic.as_ref()?;
            load_picture_texture(data, file.as_str())
        });
        let title_main = title_parts(|game| Some(game.title.as_str()));
        let title_plus = title_parts(|game| game.title_plus.as_ref().map(|plus| plus.as_str()));
        LoadedGame {
            title,
            title_main,
            title_plus,
            resolution_width,
            resolution_height,
            fps,
            map,
            tileset,
            base_texture,
            autotile_textures,
            player_texture,
            player_layout,
            event_textures,
            tile_size,
            player_start,
            map_id,
            databases: data
                .map(|data| load_databases_with(data, system))
                .unwrap_or_default(),
            common_events: data.map(load_common_events).unwrap_or_default(),
            files,
            synthetic,
            system_info,
            fonts: game
                .as_ref()
                .map(GameFonts::from_game_dat)
                .unwrap_or_default(),
            refusal,
            loading_texture,
        }
    }

    /// The map a new game starts on, its ID, the player's start and the map's assets: where
    /// the system database says; else the first map found, at its center (no start given);
    /// else the synthetic map with its own tileset and texture.
    fn load_start_map(
        data: Option<&dyn GameFiles>,
        system: Option<&WolfDatabase>,
        tile_size: u32,
        synthetic: &mut Vec<&'static str>,
    ) -> (WolfMap, Option<u32>, Option<(i32, i32)>, MapAssets) {
        let start = data.and_then(|data| {
            let (id, at) = start_position_in(system)?;
            Some((load_map_in(data, system, id)?, id, at))
        });
        let player_start = start.as_ref().map(|&(_, _, at)| at);
        let real_map = data.and_then(|data| {
            let loaded = match start {
                Some((map, id, _)) => (map, Some(id)),
                None => {
                    let (map, path) = load_map(data)?;
                    (map, map_id_for_path_in(system, &path))
                }
            };
            Some((data, loaded))
        });
        match real_map {
            Some((data, (map, id))) => {
                let assets = Self::load_map_assets(data, &map, tile_size, synthetic);
                (map, id, player_start, assets)
            }
            None => {
                synthetic.extend(["map", "tileset", "tileset texture"]);
                let tileset = Self::create_synthetic_tileset();
                let assets = MapAssets {
                    autotile_textures: vec![None; tileset.auto_tile_files.len()],
                    tileset,
                    base_texture: Self::create_synthetic_tileset_texture(tile_size),
                    event_textures: HashMap::new(),
                };
                (
                    Self::create_synthetic_map(20, 15),
                    None,
                    player_start,
                    assets,
                )
            }
        }
    }

    /// The hero's sheet: `Game.dat`'s empty default PC graphic is no graphic at all (no stock
    /// sheet or stand-in is drawn in its place); a sheet that does not load is the synthetic
    /// one.
    fn load_player(
        data: Option<&dyn GameFiles>,
        game: Option<&WolfGameDat>,
        synthetic: &mut Vec<&'static str>,
    ) -> (Option<Texture>, SheetLayout) {
        let hero_has_no_graphic =
            data.is_some() && game.is_some_and(|game| game.default_pc_graphic.as_str().is_empty());
        if hero_has_no_graphic {
            return (None, SheetLayout::Normal);
        }
        let (texture, layout) = data
            .and_then(|data| load_player_sheet(data, game))
            .unwrap_or_else(|| {
                synthetic.push("player sprite");
                (
                    Self::create_synthetic_player_texture(24, 32),
                    SheetLayout::Normal,
                )
            });
        (Some(texture), layout)
    }

    /// The tileset and images `map` is drawn with, loaded from `data`. A
    /// missing tileset is replaced by the synthetic one and a missing base
    /// image by an empty (0x0) texture; both are named in `synthetic`.
    /// `_tile_size` is kept for API stability: the synthetic grid texture is
    /// reserved for the fully synthetic game.
    pub fn load_map_assets(
        data: &dyn GameFiles,
        map: &WolfMap,
        _tile_size: u32,
        synthetic: &mut Vec<&'static str>,
    ) -> MapAssets {
        let tileset = load_tileset(data, map.tileset_id).unwrap_or_else(|| {
            synthetic.push("tileset");
            Self::create_synthetic_tileset()
        });
        // The three groups of sheets are read and decoded side by side on native targets.
        let (base_texture, (autotile_textures, event_textures)) = side_by_side(
            || load_base_texture(data, &tileset),
            || {
                side_by_side(
                    || load_autotile_textures(data, &tileset),
                    || load_event_textures(data, map),
                )
            },
        );
        // A tileset naming no base image (autotile- or picture-only) has nothing missing.
        let base_texture = base_texture.unwrap_or_else(|| {
            if !tileset.base_tileset_file.as_str().is_empty() {
                synthetic.push("tileset texture");
            }
            empty_texture()
        });
        MapAssets {
            autotile_textures,
            event_textures,
            tileset,
            base_texture,
        }
    }

    /// Map `map_id` (the ID command 130 transfers to), parsed from `data`.
    ///
    /// The file is the "Map Filename" (first string field) of row `map_id` in
    /// the system database's map settings (type 0 of `SysDataBase`). Without
    /// that, `MapData/Map<ID>.mps` (3 digits) is tried, then the Sample Game's
    /// layout ([`SAMPLE_GAME_MAPS`]).
    pub fn load_map_by_id(data: &dyn GameFiles, map_id: u32) -> Option<WolfMap> {
        load_map_in(data, load_system_database(data).as_ref(), map_id)
    }

    /// The files map `map_id` may be in, best first ([`Self::load_map_by_id`]
    /// tries them in this order), whether or not they exist.
    pub fn map_file_candidates(data: &dyn GameFiles, map_id: u32) -> Vec<String> {
        map_file_candidates(data, map_id)
    }

    /// The name of map `map_id`'s file in `MapData/`, without its extension
    /// (`TitleMap`, `003子供部屋`): the first file
    /// [`Self::load_map_by_id`] would try that exists.
    pub fn map_file_name(data: &dyn GameFiles, map_id: u32) -> Option<String> {
        let path = map_file_candidates(data, map_id)
            .into_iter()
            .find(|path| data.read(path).is_some())?;
        let file = path.rsplit('/').next().unwrap_or(&path);
        Some(file.strip_suffix(".mps").unwrap_or(file).to_owned())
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
            past_end_passes: false,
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
    Texture::default()
}

/// The files map `map_id` may be in, best first: the system database's,
/// `MapData/Map<ID>.mps`, then the Sample Game's layout.
fn map_file_candidates(data: &dyn GameFiles, map_id: u32) -> Vec<String> {
    map_file_candidates_in(load_system_database(data).as_ref(), map_id)
}

/// [`map_file_candidates`] with the system database already parsed (`None` when the game has
/// none).
fn map_file_candidates_in(system: Option<&WolfDatabase>, map_id: u32) -> Vec<String> {
    let named = map_file_from_database(system, map_id).map(|file| data_path(&file));
    let numbered = format!("MapData/Map{map_id:03}.mps");
    let sample = usize::try_from(map_id)
        .ok()
        .and_then(|index| SAMPLE_GAME_MAPS.get(index))
        .map(|&file| file.to_owned());
    named.into_iter().chain([numbered]).chain(sample).collect()
}

/// Map `map_id` parsed from `data`, its file named by the system database `system` when that
/// is given ([`AssetLoader::load_map_by_id`]).
fn load_map_in(
    data: &dyn GameFiles,
    system: Option<&WolfDatabase>,
    map_id: u32,
) -> Option<WolfMap> {
    first_parsed(data, map_file_candidates_in(system, map_id), |b| {
        WolfMap::from_bytes(b).ok()
    })
}

/// Parses the first of `paths` that reads and parses successfully.
fn first_parsed<T>(
    data: &dyn GameFiles,
    paths: impl IntoIterator<Item = String>,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    paths
        .into_iter()
        .find_map(|path| data.read(&path).and_then(|bytes| parse(&bytes)))
}

/// Files with extension `ext` directly inside `dir`, sorted so the choice is
/// deterministic.
fn files_with_extension(data: &dyn GameFiles, dir: &str, ext: &str) -> Vec<String> {
    data.list(dir)
        .into_iter()
        .filter(|p| {
            Path::new(p)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
        .collect()
}

fn decode_image(bytes: &[u8]) -> Option<Texture> {
    match Texture::from_image_bytes(bytes) {
        Ok(texture) => Some(texture),
        Err(err) => {
            log::warn!("Failed to decode image texture: {err}");
            None
        }
    }
}

/// Loads one texture per `(key, candidate paths)` request, in request
/// order: the first candidate that reads and decodes wins, as with
/// [`first_parsed`].
///
/// Each request is read and decoded on a worker thread, all requests at once on native targets
/// (in sequence on `wasm32`): reading an archive entry (its decryption and decompression) and
/// decoding the image both scale across the cores. Only the first readable candidate of a
/// request is decoded; one whose first readable candidate does not decode (rare) tries its later
/// candidates afterwards, on the same worker.
pub(crate) fn load_textures<K: Send>(
    data: &dyn GameFiles,
    requests: Vec<(K, Vec<String>)>,
) -> Vec<(K, Option<Texture>)> {
    load_textures_ahead(data, requests, None)
}

/// [`load_textures`], taking the images `ahead` has decoded from the bytes read here instead of
/// decoding them again.
pub(crate) fn load_textures_ahead<K: Send>(
    data: &dyn GameFiles,
    requests: Vec<(K, Vec<String>)>,
    ahead: Option<&WarmFiles>,
) -> Vec<(K, Option<Texture>)> {
    map_concurrently(requests, |(key, paths)| {
        (key, load_texture(data, &paths, ahead))
    })
}

/// The first of `paths` that reads and decodes: the first readable one is decoded, and only when
/// it does not decode are the later ones tried.
fn load_texture(
    data: &dyn GameFiles,
    paths: &[String],
    ahead: Option<&WarmFiles>,
) -> Option<Texture> {
    let (tried, bytes) = paths
        .iter()
        .enumerate()
        .find_map(|(index, path)| Some((index, data.read(path)?)))?;
    let decoded = ahead.and_then(|ahead| ahead.take_decoded(&paths[tried], &bytes));
    decoded.or_else(|| decode_image(&bytes)).or_else(|| {
        paths
            .iter()
            .skip(tried + 1)
            .find_map(|path| data.read(path).and_then(|bytes| decode_image(&bytes)))
    })
}

/// `a` and `b`, at the same time on native targets and one after the other on `wasm32`.
#[cfg(not(target_arch = "wasm32"))]
fn side_by_side<A: Send, B: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    rayon::join(a, b)
}

#[cfg(target_arch = "wasm32")]
fn side_by_side<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}

/// `f` over `items`, in order: on every core on native targets, in sequence
/// on `wasm32`, which has no threads. A single item stays on the calling thread, without a trip
/// through the worker threads.
#[cfg(not(target_arch = "wasm32"))]
fn map_concurrently<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> R + Sync + Send) -> Vec<R> {
    use rayon::prelude::*;
    if items.len() <= 1 {
        return items.into_iter().map(f).collect();
    }
    items.into_par_iter().map(f).collect()
}

#[cfg(target_arch = "wasm32")]
fn map_concurrently<T, R>(items: Vec<T>, f: impl Fn(T) -> R) -> Vec<R> {
    items.into_iter().map(f).collect()
}

/// The title `Game.dat` of the `Data` folder `data` names; `None` without a
/// readable `Game.dat` or with an empty title.
pub fn game_title(data: &dyn GameFiles) -> Option<String> {
    title_from_game_dat(&load_game_dat(data)?)
}

/// The title and the added title (`title_plus`, empty when the game has none) that the `Data`
/// folder `data` names in its `Game.dat`, as the hidden string codes `<<GET_TITLE>>` and
/// `<<GET_TITLE_PLUS>>` answer them; `None` without a readable `Game.dat`.
pub fn game_titles(data: &dyn GameFiles) -> Option<(String, String)> {
    let game = load_game_dat(data)?;
    let plus = game
        .title_plus
        .as_ref()
        .map_or_else(String::new, |plus| plus.as_str().to_owned());
    Some((game.title.as_str().to_owned(), plus))
}

/// The non-empty title from `game`: `title` (`strings[0]`) first, else `title_plus`
/// (`strings[8]`, trimmed) for games that leave `strings[0]` blank and put their window title in
/// the suffix field.
pub(crate) fn title_from_game_dat(game: &WolfGameDat) -> Option<String> {
    if !game.title.as_str().is_empty() {
        return Some(game.title.as_str().to_owned());
    }
    let plus = game.title_plus.as_ref()?.as_str().trim();
    (!plus.is_empty()).then(|| plus.to_owned())
}

/// Whether `data` holds a readable `Game.dat` (`BasicData/Game.dat` or `Game.dat`), whatever
/// its title: a game may leave the title empty ([`game_title`] is then `None`).
pub fn has_game_dat(data: &dyn GameFiles) -> bool {
    load_game_dat(data).is_some()
}

fn load_game_dat(data: &dyn GameFiles) -> Option<WolfGameDat> {
    first_parsed(
        data,
        ["BasicData/Game.dat".to_owned(), "Game.dat".to_owned()],
        |b| WolfGameDat::from_bytes(b).ok(),
    )
}

fn load_system_database(data: &dyn GameFiles) -> Option<WolfDatabase> {
    load_database(data, &SYSTEM_DATABASE_FILES)
}

/// The first of the `(.project, .dat)` pairs that reads and parses.
fn load_database(data: &dyn GameFiles, files: &[(&str, &str)]) -> Option<WolfDatabase> {
    files.iter().find_map(|(project, dat)| {
        let project = data.read(project)?;
        let dat = data.read(dat)?;
        WolfDatabase::from_bytes(&project, &dat).ok()
    })
}

/// The user (`DataBase`), variable (`CDataBase`) and system databases; each
/// is `None` when missing or unparsable.
pub fn load_databases(data: &dyn GameFiles) -> Databases {
    load_databases_with(data, load_system_database(data))
}

/// [`load_databases`] with the system database already parsed.
fn load_databases_with(data: &dyn GameFiles, system: Option<WolfDatabase>) -> Databases {
    Databases::new(
        load_database(
            data,
            &[("BasicData/DataBase.project", "BasicData/DataBase.dat")],
        ),
        load_database(
            data,
            &[("BasicData/CDataBase.project", "BasicData/CDataBase.dat")],
        ),
        system,
    )
}

/// `BasicData/CommonEvent.dat`, or no common events when missing or unparsable
/// (an unparsable file is logged: a game without its common events does not run).
pub fn load_common_events(data: &dyn GameFiles) -> CommonEvents {
    let Some(bytes) = data.read("BasicData/CommonEvent.dat") else {
        return CommonEvents::default();
    };
    match WolfCommonEventData::from_bytes(&bytes) {
        Ok(data) => CommonEvents::new(&data.events),
        Err(err) => {
            log::warn!(
                "BasicData/CommonEvent.dat cannot be read, no common events are loaded: {err}"
            );
            CommonEvents::default()
        }
    }
}

/// The images the engine loads for `map` (map `map_id`, if known) as it
/// enters it, besides its events' sheets: the tileset's base and autotile
/// images and the map's panorama. Each entry lists the paths the loaders try
/// for one image, in order.
pub fn map_image_candidates(
    data: &dyn GameFiles,
    map: &WolfMap,
    map_id: Option<u32>,
) -> Vec<Vec<String>> {
    let mut images = Vec::new();
    if let Some(tileset) = load_tileset(data, map.tileset_id) {
        let files = std::iter::once(&tileset.base_tileset_file).chain(&tileset.auto_tile_files);
        for file in files
            .map(WolfString::as_str)
            .filter(|file| !file.is_empty())
        {
            images.push(vec![data_path(file), join("MapChip", file)]);
        }
    }
    let panorama = map_id.and_then(|id| {
        let databases = Databases::new(None, None, load_system_database(data));
        map_panorama(&databases, id)?
    });
    if let Some(spec) = panorama.filter(|spec| !spec.file.is_empty()) {
        images.push(vec![data_path(&spec.file)]);
    }
    images
}

/// The images the engine loads once as it starts, whatever the map: the
/// hero's sheets, every window image (frames, cursors, pause icons: menus
/// draw them all) and the shadow sprites. Each entry lists
/// the paths the loaders try for one image, in order.
///
/// The hero's sheets are those of `player_sprite_paths` even when
/// `Game.dat` names none: the party's leader, which a common event sets
/// when a new game starts, is usually one of them, and the sheets of the
/// system database's "Character Sprites" are the others a game picks from.
pub fn game_image_candidates(data: &dyn GameFiles) -> Vec<Vec<String>> {
    let game = load_game_dat(data);
    let mut images = vec![player_sprite_paths(
        game.as_ref().map(|game| game.default_pc_graphic.as_str()),
    )];
    if let Some(database) = load_system_database(data) {
        for (kind, rows) in [
            (CHARACTER_SPRITE_TYPE, usize::MAX),
            (WINDOW_IMAGES_TYPE, usize::MAX),
            (SHADOW_SPRITES_TYPE, usize::MAX),
        ] {
            let Some(images_type) = database.types.get(kind) else {
                continue;
            };
            for row in 0..images_type.data.len().min(rows) {
                let Some(file) = images_type
                    .get_string(row, 0)
                    .filter(|file| !file.is_empty())
                else {
                    continue;
                };
                // A character sheet is also looked for by name in
                // `CharaChip/`.
                images.push(if kind == CHARACTER_SPRITE_TYPE {
                    vec![data_path(file), join("CharaChip", file)]
                } else {
                    vec![data_path(file)]
                });
            }
        }
    }
    images
}

/// The sound files of the system database's sound effect list
/// ([`wolf_core::audio::SE_LIST_TYPE`]), in row order, as paths of the `Data`
/// folder. The choice window plays rows of this list for its confirm, cursor
/// and cancel sounds (system variables 17..=19, which the game's events set,
/// so which rows they name is not known before the game runs).
pub fn system_sound_candidates(data: &dyn GameFiles) -> Vec<String> {
    let Some(database) = load_system_database(data) else {
        return Vec::new();
    };
    let Some(list) = usize::try_from(wolf_core::audio::SE_LIST_TYPE)
        .ok()
        .and_then(|kind| database.types.get(kind))
    else {
        return Vec::new();
    };
    (0..list.data.len())
        .filter_map(|row| list.get_string(row, 0))
        .filter(|file| !file.is_empty())
        .map(data_path)
        .collect()
}

/// The non-empty file name of map `map_id` in the system database.
fn map_file_from_database(database: Option<&WolfDatabase>, map_id: u32) -> Option<String> {
    let row = database?
        .types
        .get(MAP_SETTINGS_TYPE)?
        .get_row(usize::try_from(map_id).ok()?)?;
    let file = row.get_raw_string(MAP_FILENAME_SLOT)?;
    (!file.is_empty()).then(|| file.to_owned())
}

fn load_tileset(data: &dyn GameFiles, tileset_id: u32) -> Option<WolfTileSet> {
    let paths = [
        "BasicData/TileSetData.dat".to_owned(),
        "TileSetData.dat".to_owned(),
    ];
    let tilesets = first_parsed(data, paths, |b| WolfTileSetData::from_bytes(b).ok())?;
    tilesets
        .tilesets
        .into_iter()
        .nth(tileset_id as usize)
        .map(align_base_tile_slots)
}

/// A tileset with fewer than 31 autotiles (v2.0x has 15) lists its base
/// tiles right after its autotile slots; the engine's slot numbering
/// ([`wolf_core::MapCollision::tile_slot`]) starts them at
/// [`wolf_core::collision::BASE_TILE_SLOT_OFFSET`]. The missing autotile slots
/// are inserted, passable and untagged: no map names them, and an autotile
/// without an image is a wall anyway.
fn align_base_tile_slots(mut tileset: WolfTileSet) -> WolfTileSet {
    let first_base = tileset.auto_tile_files.len() + 1;
    let offset = wolf_core::collision::BASE_TILE_SLOT_OFFSET;
    if first_base >= offset {
        return tileset;
    }
    let gap = offset - first_base;
    let at = first_base.min(tileset.passability_flags.len());
    tileset
        .passability_flags
        .splice(at..at, std::iter::repeat_n(0, gap));
    let at = first_base.min(tileset.tag_numbers.len());
    tileset
        .tag_numbers
        .splice(at..at, std::iter::repeat_n(0, gap));
    tileset
}

/// The first of [`MAP_CANDIDATES`] (else of `MapData/*.mps`) that parses,
/// with the path it was read from.
fn load_map(data: &dyn GameFiles) -> Option<(WolfMap, String)> {
    let named = MAP_CANDIDATES.iter().map(|&name| name.to_owned());
    let any = files_with_extension(data, "MapData", "mps");
    named.chain(any).find_map(|path| {
        let map = WolfMap::from_bytes(&data.read(&path)?).ok()?;
        Some((map, path))
    })
}

/// The map ID whose map settings name the file at `path` (relative to the
/// `Data` folder; compared ignoring case and separator style).
pub fn map_id_for_path(data: &dyn GameFiles, path: &str) -> Option<u32> {
    map_id_for_path_in(load_system_database(data).as_ref(), path)
}

/// [`map_id_for_path`] with the system database already parsed.
fn map_id_for_path_in(database: Option<&WolfDatabase>, path: &str) -> Option<u32> {
    let normalize = |p: &str| data_path(p).to_lowercase();
    let wanted = normalize(path);
    let settings = database?.types.get(MAP_SETTINGS_TYPE)?;
    let index = settings.data.iter().position(|row| {
        row.get_raw_string(MAP_FILENAME_SLOT)
            .is_some_and(|file| normalize(file) == wanted)
    })?;
    u32::try_from(index).ok()
}

/// The tileset's own base image (relative to `Data`, then to `MapChip/`).
/// An empty file name means the tileset has no base image: `None`, with no
/// fallback to unrelated `MapChip/*.png` files.
fn load_base_texture(data: &dyn GameFiles, tileset: &WolfTileSet) -> Option<Texture> {
    let file = tileset.base_tileset_file.as_str();
    if file.is_empty() {
        return None;
    }
    first_parsed(data, [data_path(file), join("MapChip", file)], decode_image)
}

/// One image per entry of `tileset.auto_tile_files`, resolved like the base
/// image (relative to the `Data` folder, then to `MapChip/`). Unused slots
/// (empty names) and images that are missing or fail to decode are `None`.
pub fn load_autotile_textures(data: &dyn GameFiles, tileset: &WolfTileSet) -> Vec<Option<Texture>> {
    let requests = tileset
        .auto_tile_files
        .iter()
        .enumerate()
        .filter(|(_, file)| !file.as_str().is_empty())
        .map(|(slot, file)| {
            let file = file.as_str();
            (slot, vec![data_path(file), join("MapChip", file)])
        })
        .collect();
    let mut textures: Vec<Option<Texture>> = tileset.auto_tile_files.iter().map(|_| None).collect();
    for (slot, texture) in load_textures(data, requests) {
        textures[slot] = texture;
    }
    textures
}

/// The sheets tried for the hero before the first PNG in `CharaChip/`:
/// `Game.dat`'s default PC graphic (by its path under `Data`, then by file
/// name in `CharaChip/`), then [`PLAYER_SPRITES`].
fn player_sprite_paths(default_pc_graphic: Option<&str>) -> Vec<String> {
    let default = default_pc_graphic
        .filter(|name| !name.is_empty())
        .into_iter()
        .flat_map(|name| {
            let normalized = data_path(name);
            let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
            let in_chara_chip = join("CharaChip", file_name);
            [normalized, in_chara_chip]
        });
    default
        .chain(PLAYER_SPRITES.iter().map(|&name| name.to_owned()))
        .collect()
}

/// The first of [`player_sprite_paths`] that loads, else the first PNG in
/// `CharaChip/`, with the layout its file name gives.
fn load_player_sheet(
    data: &dyn GameFiles,
    game: Option<&WolfGameDat>,
) -> Option<(Texture, SheetLayout)> {
    let named = player_sprite_paths(game.map(|g| g.default_pc_graphic.as_str()));
    named
        .into_iter()
        .chain(files_with_extension(data, "CharaChip", "png"))
        .find_map(|path| {
            let texture = data.read(&path).and_then(|bytes| decode_image(&bytes))?;
            Some((texture, SheetLayout::from_path(&path)))
        })
}

/// The character sheet of every distinct `graphic_name` on any page of
/// `map`'s events that is not drawn as a base tile (`graphic_tile_id` not
/// negative: the tile wins, the name is the tileset image) (pages switch as variables change), keyed by that name.
/// Each resolves relative to the `Data` folder, then by file name inside
/// `CharaChip/`; sheets that load from neither are left out.
pub fn load_event_textures(data: &dyn GameFiles, map: &WolfMap) -> HashMap<String, Texture> {
    let mut seen = HashSet::new();
    let requests = map
        .events
        .iter()
        .flat_map(|event| &event.pages)
        .filter(|page| page.graphic_tile_id < 0)
        .map(|page| page.graphic_name.as_str())
        .filter(|name| !name.is_empty() && seen.insert(*name))
        .map(|name| (name, event_sheet_paths(name)))
        .collect();
    load_textures(data, requests)
        .into_iter()
        .filter_map(|(name, texture)| Some((name.to_owned(), texture?)))
        .collect()
}

/// The files the sheet of an event page graphic `name` is looked for in:
/// the path relative to the `Data` folder, then the file name inside
/// `CharaChip/`.
pub fn event_sheet_paths(name: &str) -> Vec<String> {
    let normalized = data_path(name);
    let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
    let in_chara_chip = join("CharaChip", file_name);
    vec![normalized, in_chara_chip]
}

/// The sheet of an event page graphic `name` ([`event_sheet_paths`]), or
/// `None` when neither file loads.
pub fn load_event_texture(data: &dyn GameFiles, name: &str) -> Option<Texture> {
    first_parsed(data, event_sheet_paths(name), decode_image)
}

/// The image of picture file `file` (a path in the `Data` folder, such as
/// `Picture/FaceGraphic_Edy.png`), or `None` when it is missing or not a PNG or JPEG.
///
/// A path with a `<CUT/X<x0>-<x1>/Y<y0>-<y1>>` or `<DIV/X<cols>/Y<rows>/<pattern>>` tag loads the
/// file after it and keeps the rectangle or cell the tag selects (`None` when that is empty or
/// outside the image), as an `\img` path of a text does ([`load_inline_image`]).
pub fn load_picture_texture(data: &dyn GameFiles, file: &str) -> Option<Texture> {
    load_picture_texture_divided(data, file, (1, 1))
}

/// [`load_picture_texture`] for a picture cut into `divisions` (columns, rows) cells.
///
/// A `<CUT/..>` tag on a divided picture crops each cell of the grid, not the whole sheet
/// (each cell is cropped, and the cropped cells are packed in the same grid).
pub fn load_picture_texture_divided(
    data: &dyn GameFiles,
    file: &str,
    divisions: (u32, u32),
) -> Option<Texture> {
    let (crop, path) = ImageCrop::split(file);
    crop_texture_divided(load_whole_picture(data, path)?, crop, divisions)
}

/// The whole image of picture file `file`, as it is on disk: no tag of it is read.
fn load_whole_picture(data: &dyn GameFiles, file: &str) -> Option<Texture> {
    first_parsed(data, [data_path(file)], decode_image)
}

/// Whether a crop of a picture cut into `divisions` applies per cell: a cut on a grid of more
/// than one cell. A division tag selects one cell of the whole image either way.
fn crops_per_cell(crop: ImageCrop, divisions: (u32, u32)) -> bool {
    matches!(crop, ImageCrop::Cut { .. }) && (divisions.0 > 1 || divisions.1 > 1)
}

/// The part of `texture` that `crop` selects, `texture` itself without a crop; `None` when the
/// selection is empty or outside the image. `divisions` is the picture's grid (columns, rows).
///
/// A cut on a divided picture is applied to each cell (`width / columns` by `height / rows`),
/// clamped to it, and the cropped cells are packed in the same grid: the result is
/// `columns * cut_width` by `rows * cut_height`, so the renderers' own division of the texture
/// gives back the cropped cells. Any other crop, or one cell, is the plain crop.
///
/// When two pictures name the same tagged file with different divisions, the texture cached
/// under the name is the one made for the first of them.
pub(crate) fn crop_texture_divided(
    texture: Texture,
    crop: Option<ImageCrop>,
    divisions: (u32, u32),
) -> Option<Texture> {
    let Some(crop) = crop else {
        return Some(texture);
    };
    if crops_per_cell(crop, divisions) {
        return crop_cells(&texture, crop, divisions);
    }
    let (x, y, width, height) = crop.rect(texture.width, texture.height)?;
    let columns = x as usize..(x + width) as usize;
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for row in y..y + height {
        let start = row as usize * texture.width as usize;
        pixels.extend_from_slice(
            texture
                .pixels
                .get(start..start + texture.width as usize)?
                .get(columns.clone())?,
        );
    }
    Texture::from_rgba(width, height, pixels).ok()
}

/// The cropped cells of `texture` cut into `divisions`, packed in the same grid
/// ([`crop_texture_divided`]); `None` when the cut leaves nothing of a cell.
fn crop_cells(texture: &Texture, crop: ImageCrop, divisions: (u32, u32)) -> Option<Texture> {
    let (columns, rows) = (divisions.0.max(1), divisions.1.max(1));
    let (cell_width, cell_height) = (texture.width / columns, texture.height / rows);
    let (x, y, width, height) = crop.rect(cell_width, cell_height)?;
    let stride = texture.width as usize;
    let packed_width = width.checked_mul(columns)? as usize;
    let mut pixels = Vec::with_capacity(packed_width * (height.checked_mul(rows)? as usize));
    for row in 0..rows {
        for line in 0..height {
            let source_row = (row * cell_height + y + line) as usize;
            for column in 0..columns {
                let start = source_row * stride + (column * cell_width + x) as usize;
                pixels.extend_from_slice(texture.pixels.get(start..start + width as usize)?);
            }
        }
    }
    Texture::from_rgba(width * columns, height * rows, pixels).ok()
}

/// System database type "Character Sprites": one character sheet per row.
const CHARACTER_SPRITE_TYPE: usize = 8;

/// System database type "Shadow Sprites": one image file per shadow number.
const SHADOW_SPRITES_TYPE: usize = 9;

/// The shadow images of `databases`' system database (type 9 "Shadow
/// Sprites", field 0 "Filename"), by shadow number, as the character
/// graphics load them; `None` for an empty name ("No
/// Shadow") or an image that does not load.
pub fn load_shadow_textures(data: &dyn GameFiles, databases: &Databases) -> Vec<Option<Texture>> {
    let Some(shadows) = databases
        .system
        .as_ref()
        .and_then(|db| db.types.get(SHADOW_SPRITES_TYPE))
    else {
        return Vec::new();
    };
    (0..shadows.data.len())
        .map(|row| {
            let file = shadows.get_string(row, 0).filter(|file| !file.is_empty())?;
            load_picture_texture(data, file)
        })
        .collect()
}

/// System database type "Window Images": Data 0 the message
/// continue icon, Data 1 the choice window, Data 2 the choice cursor; field
/// 0 the file, field 1 the vertical divisions.
const WINDOW_IMAGES_TYPE: usize = 10;
const CONTINUE_ICON_ROW: usize = 0;
const CHOICE_WINDOW_ROW: usize = 1;
const CHOICE_CURSOR_ROW: usize = 2;
/// System database type "Text Colors": fields 0..3 red, green, blue
/// (0..255), one row per `\c[n]` color; row 13 "[Sys] Ruby Text".
const TEXT_COLORS_TYPE: usize = 12;

/// The window images of `databases`' system database, as the choice window
/// loads them (Data 1 and 2 of type 10, the cursor's
/// divisions at least 1) and the message window its
/// continue icon (Data 0, its divisions at least
/// 1); an empty name or an image that does not load
/// leaves the window drawn without it. With them, the text colors
/// ([`load_text_colors`]).
pub fn load_window_skin(data: &dyn GameFiles, databases: &Databases) -> WindowSkin {
    let text_colors = load_text_colors(databases);
    let Some(images) = databases
        .system
        .as_ref()
        .and_then(|db| db.types.get(WINDOW_IMAGES_TYPE))
    else {
        return WindowSkin {
            text_colors,
            ..WindowSkin::default()
        };
    };
    let image = |row| {
        let file = images.get_string(row, 0).filter(|file| !file.is_empty())?;
        load_picture_texture(data, file)
    };
    let window_unnamed = images
        .get_string(CHOICE_WINDOW_ROW, 0)
        .is_some_and(str::is_empty);
    let frames = |row| {
        images
            .get_int(row, 1)
            .and_then(|frames| u32::try_from(frames).ok())
            .unwrap_or(1)
            .max(1)
    };
    WindowSkin {
        window: image(CHOICE_WINDOW_ROW),
        window_unnamed,
        cursor: image(CHOICE_CURSOR_ROW),
        cursor_frames: frames(CHOICE_CURSOR_ROW),
        pause: image(CONTINUE_ICON_ROW),
        pause_frames: frames(CONTINUE_ICON_ROW),
        text_colors,
    }
}

/// The rows of the system database's type 12 "Text Colors", opaque, each
/// channel within 0..=255; none without the type.
pub fn load_text_colors(databases: &Databases) -> Vec<Color> {
    let Some(colors) = databases
        .system
        .as_ref()
        .and_then(|db| db.types.get(TEXT_COLORS_TYPE))
    else {
        return Vec::new();
    };
    (0..colors.data.len())
        .map(|row| {
            let channel = |field| {
                let value = colors.get_int(row, field).unwrap_or(0).clamp(0, 255);
                u8::try_from(value).unwrap_or(u8::MAX)
            };
            Color::rgb(channel(0), channel(1), channel(2))
        })
        .collect()
}

/// The image of an icon, `BasicData/icon<id>.png` (at least 3 digits,
/// digits), or of an inline image, its path under `Data`
/// `None` when it does not load, and Game.exe then draws
/// nothing.
///
/// An `\img` path with a `<DIV/..>` or `<CUT/..>` tag loads the file after it
/// and keeps the cell or the rectangle the tag selects (`None` when that
/// is empty or outside the image).
pub fn load_inline_image(data: &dyn GameFiles, image: &InlineImage) -> Option<Texture> {
    load_picture_texture(data, &picture_path(image))
}

/// The picture path of an inline image, tag included: an `\img` path as written, an icon's file.
fn picture_path(image: &InlineImage) -> String {
    match image {
        InlineImage::File(path) => path.clone(),
        InlineImage::Icon(_) => image.file(),
    }
}

/// The `(width, height)` of picture file `file`, as [`load_picture_texture`] would load it (the
/// rectangle or cell a `<CUT/..>` or `<DIV/..>` tag selects), read from the image's header without
/// decoding its pixels; `None` when it is missing or not a PNG or JPEG.
pub fn picture_image_size(data: &dyn GameFiles, file: &str) -> Option<(u32, u32)> {
    picture_image_size_divided(data, file, (1, 1))
}

/// [`picture_image_size`] for a picture cut into `divisions` (columns, rows) cells: the size of
/// [`load_picture_texture_divided`]'s texture, which for a cut is `columns * cut_width` by
/// `rows * cut_height`, so one cell of it is the cropped cell.
pub fn picture_image_size_divided(
    data: &dyn GameFiles,
    file: &str,
    divisions: (u32, u32),
) -> Option<(u32, u32)> {
    let (crop, path) = ImageCrop::split(file);
    let (width, height) = data
        .read(&data_path(path))
        .and_then(|bytes| Texture::image_dimensions(&bytes))?;
    match crop {
        None => Some((width, height)),
        Some(crop) if crops_per_cell(crop, divisions) => {
            let (columns, rows) = (divisions.0.max(1), divisions.1.max(1));
            let (_, _, w, h) = crop.rect(width / columns, height / rows)?;
            Some((w.checked_mul(columns)?, h.checked_mul(rows)?))
        }
        Some(crop) => crop.rect(width, height).map(|(_, _, w, h)| (w, h)),
    }
}

/// The `(width, height)` of an icon's or inline image's image, as [`load_inline_image`] would
/// load it, from its file's header alone ([`picture_image_size`]).
pub fn inline_image_size(data: &dyn GameFiles, image: &InlineImage) -> Option<(u32, u32)> {
    picture_image_size(data, &picture_path(image))
}

/// Where a new game starts: the map ID and tile of the system database's
/// "Starting Position" (type 7 "Position List", row 0), as Game.exe's
/// new-game setup reads them (the map ID, X and Y
/// doubled into half tiles, then the map load). The
/// Sample Game starts on map 0 `TitleMap.mps` at (6, 6), where the title
/// event runs by itself.
pub fn load_start_position(data: &dyn GameFiles) -> Option<(u32, (i32, i32))> {
    start_position_in(load_system_database(data).as_ref())
}

/// [`load_start_position`] with the system database already parsed.
fn start_position_in(database: Option<&WolfDatabase>) -> Option<(u32, (i32, i32))> {
    let positions = database?.types.get(POSITION_LIST_TYPE)?;
    let field = |index| positions.get_int(STARTING_POSITION_ROW, index);
    let map_id = u32::try_from(field(0)?).ok()?;
    Some((map_id, (field(1)?, field(2)?)))
}

/// The center tile of `map`, where a game without a starting position
/// begins.
fn map_center(map: &WolfMap) -> (i32, i32) {
    let center = |len: u32| i32::try_from(len / 2).unwrap_or(i32::MAX).max(1);
    (center(map.width), center(map.height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;
    use wolf_core::system_info::LineSpacing;
    use wolf_core::{CollisionWorld, Direction, MapCollision};

    /// The `Data` folder at `root`, read into memory as the browser host holds
    /// it.
    fn memory_files(root: &Path) -> MemoryFiles {
        fn walk(root: &Path, dir: &Path, files: &mut MemoryFiles) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, files);
                } else {
                    let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                    files.insert(&relative, std::fs::read(&path).unwrap());
                }
            }
        }
        let mut files = MemoryFiles::new();
        walk(root, root, &mut files);
        files
    }

    /// The blank project's `Data` folder, in memory.
    fn fixture_in_memory() -> MemoryFiles {
        memory_files(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data"),
        )
    }

    /// Files that count how often each path is read.
    #[derive(Debug)]
    struct ReadCounts {
        inner: MemoryFiles,
        reads: std::sync::Mutex<HashMap<String, usize>>,
    }

    impl GameFiles for ReadCounts {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            *self
                .reads
                .lock()
                .unwrap()
                .entry(path.to_owned())
                .or_default() += 1;
            self.inner.read(path)
        }

        fn list(&self, dir: &str) -> Vec<String> {
            self.inner.list(dir)
        }
    }

    #[test]
    fn the_system_database_is_read_once_to_load_a_game() {
        let counted = Arc::new(ReadCounts {
            inner: fixture_in_memory(),
            reads: Default::default(),
        });
        let files: Arc<dyn GameFiles> = counted.clone();
        let loaded = AssetLoader::load_from(Some(files));
        assert!(loaded.refusal.is_none());
        let reads = counted.reads.lock().unwrap();
        // The blank project's database is `SysDatabase`; the Sample Game's spelling is tried
        // first and resolves to it ignoring case, so the other spelling is never requested.
        for file in [
            "BasicData/Game.dat",
            "BasicData/SysDataBase.project",
            "BasicData/SysDataBase.dat",
        ] {
            assert_eq!(reads.get(file), Some(&1), "{file}");
        }
        assert_eq!(reads.get("BasicData/SysDatabase.project"), None);
    }

    #[test]
    fn the_standalone_system_database_loaders_agree_with_a_whole_load() {
        let files = fixture_in_memory();
        let loaded = AssetLoader::load_from(Some(Arc::new(files.clone())));
        let start = load_start_position(&files);
        if let Some((id, at)) = start {
            assert_eq!(loaded.player_start, at);
            assert_eq!(loaded.map_id, Some(id));
            let map = AssetLoader::load_map_by_id(&files, id).expect("the starting map");
            assert_eq!(map.width, loaded.map.width);
            assert_eq!(map.height, loaded.map.height);
        }
        let databases = load_databases(&files);
        assert_eq!(
            databases.system.is_some(),
            loaded.databases.system.is_some()
        );
        assert_eq!(databases.user.is_some(), loaded.databases.user.is_some());
        assert_eq!(
            map_id_for_path(&files, "MapData/Nowhere.mps"),
            None,
            "a file no map settings name"
        );
    }

    #[test]
    fn every_window_image_row_is_a_boot_candidate() {
        // No game at hand names a window image past the cursor's row, so this
        // guards the rows there are; the bound itself is `usize::MAX`.
        let Some(data) = crate::fixtures::path("sample_ja/Data") else {
            return;
        };
        let files = memory_files(&data);
        let database = load_system_database(&files).expect("the game's system database");
        let windows = database
            .types
            .get(WINDOW_IMAGES_TYPE)
            .expect("window images");
        let candidates = game_image_candidates(&files);
        let named: Vec<String> = (0..windows.data.len())
            .filter_map(|row| windows.get_string(row, 0).filter(|file| !file.is_empty()))
            .map(data_path)
            .collect();
        assert!(!named.is_empty());
        for file in named {
            assert!(
                candidates.contains(&vec![file.clone()]),
                "{file} is missing"
            );
        }
    }

    #[test]
    fn the_default_pc_graphic_is_tried_before_the_stock_sprites() {
        // `Game.dat`'s string 7, by its path under `Data` and by
        // its file name in `CharaChip/`.
        assert_eq!(
            player_sprite_paths(Some("CharaChip/[主人公]アヤ.png")),
            [
                "CharaChip/[主人公]アヤ.png",
                "CharaChip/[主人公]アヤ.png",
                "CharaChip/Special_Wolfarl.png",
                "CharaChip/Chara_Hero1_USM.png",
            ]
        );
        assert_eq!(
            player_sprite_paths(Some("Hero.png")),
            [
                "Hero.png",
                "CharaChip/Hero.png",
                "CharaChip/Special_Wolfarl.png",
                "CharaChip/Chara_Hero1_USM.png",
            ]
        );
        for none in [None, Some("")] {
            assert_eq!(
                player_sprite_paths(none),
                [
                    "CharaChip/Special_Wolfarl.png",
                    "CharaChip/Chara_Hero1_USM.png"
                ]
            );
        }
    }

    #[test]
    fn version_209_tilesets_are_aligned_to_32_autotile_slots() {
        // A v2.0x tileset has 15 autotiles, so its base tiles start at slot
        // 16 (the v2 game's last tileset: 24 flags = 16 + 8 tiles); the engine
        // indexes them from 32.
        let tileset = |autotiles: usize, slots: usize| WolfTileSet {
            name: WolfString::default(),
            base_tileset_file: WolfString::default(),
            auto_tile_files: vec![WolfString::default(); autotiles],
            tag_numbers: (0..slots).map(|n| u8::try_from(n).unwrap()).collect(),
            passability_flags: (0..slots).map(|n| u32::try_from(n).unwrap()).collect(),
            past_end_passes: false,
        };
        let aligned = align_base_tile_slots(tileset(15, 24));
        let base = wolf_core::collision::BASE_TILE_SLOT_OFFSET;
        assert_eq!(aligned.passability_flags.len(), base + 8);
        assert_eq!(aligned.tag_numbers.len(), base + 8);
        assert_eq!(
            aligned.passability_flags[..16],
            (0..16).collect::<Vec<u32>>()
        );
        assert_eq!(aligned.passability_flags[base], 16, "base tile 0");
        assert_eq!(aligned.passability_flags[base + 7], 23);
        assert_eq!(aligned.tag_numbers[base + 3], 19);
        // A tileset with 31 autotiles already is.
        assert_eq!(align_base_tile_slots(tileset(31, 40)), tileset(31, 40));
    }

    #[test]
    fn a_game_with_protected_data_files_is_marked_refused() {
        let flagged = {
            let mut bytes = vec![1, b'W', 0, 0, b'O'];
            bytes.extend_from_slice(&[0; 16]);
            bytes
        };
        let mut files = MemoryFiles::new();
        files.insert("BasicData/Game.dat", flagged);
        let game = AssetLoader::load_from(Some(Arc::new(files)));
        assert_eq!(game.refusal, Some(Refusal::Protected));

        let game = AssetLoader::load_from(None);
        assert_eq!(game.refusal, None);
        let game = AssetLoader::load_from(Some(Arc::new(MemoryFiles::new())));
        assert_eq!(game.refusal, None);
    }

    fn files_with_game_dat(title: &str, title_plus: &str) -> MemoryFiles {
        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/Game.dat",
            wolf_parsers::game_dat::game_dat_with_titles(title, title_plus),
        );
        files
    }

    #[test]
    fn a_stored_zero_in_settings_byte_35_survives_an_unlisted_target() {
        let load = |settings_len| {
            let mut files = MemoryFiles::new();
            // Every settings byte after the first five is 0; the title is on
            // no target's list.
            files.insert(
                "BasicData/Game.dat",
                wolf_parsers::game_dat::game_dat_with_era(settings_len, true, 0xC3),
            );
            AssetLoader::load_from(Some(Arc::new(files))).system_info
        };
        let stored = load(41);
        assert!(!target_for("Era").legacy_windows);
        assert!(stored.legacy_windows);
        assert_eq!(
            stored.line_spacing,
            LineSpacing::GameDat {
                tile: 16,
                legacy: true
            }
        );
        // A vector without byte 35 stores no choice.
        assert!(!load(22).legacy_windows);
    }

    #[test]
    fn a_listed_target_adds_the_tile_branch_to_what_game_dat_selects() {
        let screen = SystemInfo::default();
        assert!(!with_target_windows(screen, "Era").legacy_windows);
        assert!(with_target_windows(screen, crate::target::STAND_IN_TITLE).legacy_windows);
    }

    #[test]
    fn a_title_left_to_the_suffix_field_is_the_game_title() {
        let files = files_with_game_dat("", "星降る庭の物語");
        assert_eq!(game_title(&files).as_deref(), Some("星降る庭の物語"));
        let game = AssetLoader::load_from(Some(Arc::new(files)));
        assert_eq!(game.title, "星降る庭の物語");
    }

    #[test]
    fn the_base_title_wins_over_the_suffix_field() {
        let files = files_with_game_dat("Base", "Suffix");
        assert_eq!(game_title(&files).as_deref(), Some("Base"));
        assert_eq!(AssetLoader::load_from(Some(Arc::new(files))).title, "Base");
    }

    #[test]
    fn a_game_dat_without_any_title_is_titled_after_the_editor() {
        for plus in ["", "  \t "] {
            let files = files_with_game_dat("", plus);
            assert_eq!(game_title(&files), None);
            let game = AssetLoader::load_from(Some(Arc::new(files)));
            assert_eq!(game.title, EMPTY_GAME_TITLE);
            assert_eq!(game.title, "WOLF RPG Editor");
        }
    }

    #[test]
    fn only_a_missing_game_dat_gets_the_synthetic_title() {
        let game = AssetLoader::load_from(Some(Arc::new(MemoryFiles::new())));
        assert_eq!(game.title, DEFAULT_TITLE);
        assert_eq!(DEFAULT_TITLE, "EasyWolf - Vertical Slice");
    }

    #[test]
    fn synthetic_game_without_files() {
        let game = AssetLoader::load_from(None);
        assert_eq!(game.title, DEFAULT_TITLE);
        assert_eq!((game.resolution_width, game.resolution_height), (320, 240));
        assert_eq!(game.fps, 60);
        assert_eq!(game.tile_size, DEFAULT_TILE_SIZE);
        assert_eq!(game.player_start, (10, 7));
        assert!(game.files.is_none());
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
        assert!(game.player_texture.is_some(), "the stand-in hero");
        assert!(game.event_textures.is_empty());
        assert_eq!(game.autotile_textures.len(), 31);
        assert!(game.autotile_textures.iter().all(Option::is_none));
        assert_eq!(game.databases, Databases::default());
        assert!(game.common_events.is_empty());
    }

    #[test]
    fn loads_the_fixture_project_from_memory() {
        let files = fixture_in_memory();
        assert!(files.read("BasicData/Game.dat").is_some());
        let game = AssetLoader::load_from(Some(Arc::new(files.clone())));
        assert_eq!(
            (game.resolution_width, game.resolution_height, game.fps),
            (320, 240, 60)
        );
        assert_eq!(game.title, "EasyWolf Blank Project");
        assert!(!game.system_info.legacy_windows, "not a listed target");
        assert_eq!((game.map.width, game.map.height), (20, 15));
        assert_eq!(game.map_id, Some(0));
        // SysDatabase type 7 row 0 "Starting Position": map 0 at (0, 0).
        assert_eq!(game.player_start, (0, 0));
        assert_eq!(game.tileset.passability_flags.len(), 40);
        // Its default PC graphic and base tileset are empty: the hero starts
        // without a graphic, and no stand-in takes the place of either.
        assert_eq!(game.synthetic, Vec::<&str>::new());
        assert!(game.player_texture.is_none());
        let dbs = &game.databases;
        assert!(dbs.user.is_some() && dbs.variable.is_some() && dbs.system.is_some());
        assert!(!game.common_events.is_empty());
        // The map settings name MapData/Courtyard.mps as map 0.
        assert!(AssetLoader::load_map_by_id(&files, 0).is_some());
        assert!(AssetLoader::load_map_by_id(&files, 1).is_none());
    }

    /// A solid 8x8 PNG, a stand-in for an unrelated `MapChip` image.
    fn tiny_png() -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_real_game_without_a_base_tileset_file_gets_an_empty_base_texture() {
        let mut files = fixture_in_memory();
        // An unrelated image must not stand in for the missing base image.
        files.insert("MapChip/Other.png", tiny_png());
        let game = AssetLoader::load_from(Some(Arc::new(files)));
        assert_eq!(game.tileset.base_tileset_file.as_str(), "");
        assert_eq!(game.base_texture, Texture::default());
        assert_eq!((game.base_texture.width, game.base_texture.height), (0, 0));
        assert!(!game.synthetic.contains(&"tileset texture"));
    }

    #[test]
    fn a_fully_synthetic_game_keeps_the_synthetic_tileset_texture() {
        let game = AssetLoader::load_from(None);
        assert_ne!(game.base_texture.width, 0);
        assert_ne!(game.base_texture.height, 0);
    }

    #[test]
    fn falls_back_to_the_first_listed_map() {
        let blank = fixture_in_memory()
            .read("MapData/Courtyard.mps")
            .expect("fixture map");
        let mut files = MemoryFiles::new();
        files.insert("MapData/Zeta.mps", b"not a map".to_vec());
        files.insert("MapData/Other.mps", blank);
        let game = AssetLoader::load_from(Some(Arc::new(files)));
        assert_eq!((game.map.width, game.map.height), (20, 15));
        assert!(!game.synthetic.contains(&"map"));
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

    /// A Shift-JIS `TileSetData.dat` with one tileset of the base sheet `base` and the autotiles
    /// `autotiles` (15 slots, the rest empty).
    fn tileset_data_bytes(base: &str, autotiles: &[&str]) -> Vec<u8> {
        let text = |text: &str| {
            let length = u32::try_from(text.len() + 1).unwrap();
            let mut bytes = length.to_le_bytes().to_vec();
            bytes.extend(text.as_bytes());
            bytes.push(0);
            bytes
        };
        let mut bytes = b"\0W\0\0OL\0FM\0\xd1".to_vec();
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend(text("set"));
        bytes.extend(text(base));
        for slot in 0..15 {
            bytes.extend(text(autotiles.get(slot).copied().unwrap_or_default()));
        }
        // No tag numbers and no passability flags.
        for _ in 0..2 {
            bytes.push(0xff);
            bytes.extend(0_u32.to_le_bytes());
        }
        bytes.push(0xcf);
        bytes
    }

    /// The assets of a map using a one-tileset `TileSetData.dat` naming `base`, plus the stand-ins.
    fn assets_with_base(base: &str) -> (MapAssets, Vec<&'static str>) {
        let mut files = MemoryFiles::new();
        files.insert("BasicData/TileSetData.dat", tileset_data_bytes(base, &[]));
        let map = AssetLoader::create_synthetic_map(4, 4);
        let mut synthetic = Vec::new();
        let assets = AssetLoader::load_map_assets(&files, &map, 16, &mut synthetic);
        (assets, synthetic)
    }

    #[test]
    fn a_tileset_naming_no_base_image_is_not_a_missing_texture() {
        let (assets, synthetic) = assets_with_base("");
        assert_eq!(synthetic, Vec::<&str>::new());
        assert_eq!(assets.base_texture, Texture::default());
    }

    #[test]
    fn a_tileset_naming_an_absent_base_image_is_a_missing_texture() {
        let (assets, synthetic) = assets_with_base("MapChip/absent.png");
        assert_eq!(synthetic, vec!["tileset texture"]);
        // Drawn the same as the unnamed one.
        assert_eq!(assets.base_texture, Texture::default());
    }

    #[test]
    fn a_map_s_sheets_load_together_as_they_load_one_group_at_a_time() {
        let autotiles = [
            "MapChip/water.png",
            "MapChip/missing.png",
            "MapChip/lava.png",
        ];
        let mut files = MemoryFiles::new();
        files.insert(
            "BasicData/TileSetData.dat",
            tileset_data_bytes("MapChip/base.png", &autotiles),
        );
        files.insert("MapChip/base.png", coordinate_png());
        files.insert("MapChip/water.png", png_bytes(16, 80));
        files.insert("MapChip/lava.png", tall_sheet_png());
        files.insert("CharaChip/walker.png", png_bytes(48, 64));
        let mut map = AssetLoader::create_synthetic_map(4, 4);
        map.events = vec![wolf_parsers::map::WolfMapEvent {
            id: 1,
            name: WolfString::new("walker"),
            x: 1,
            y: 1,
            pages: vec![sheet_page("CharaChip/walker.png")],
        }];

        let mut synthetic = Vec::new();
        let assets = AssetLoader::load_map_assets(&files, &map, 16, &mut synthetic);

        assert_eq!(synthetic, Vec::<&str>::new());
        assert_eq!(
            Some(&assets.base_texture),
            load_base_texture(&files, &assets.tileset).as_ref()
        );
        let each: Vec<_> = assets
            .tileset
            .auto_tile_files
            .iter()
            .map(|file| load_texture(&files, &[file.as_str().to_owned()], None))
            .collect();
        assert_eq!(assets.autotile_textures, each);
        assert_eq!(assets.autotile_textures.iter().flatten().count(), 2);
        assert_eq!(assets.event_textures.len(), 1);
        assert_eq!(
            assets.event_textures.get("CharaChip/walker.png"),
            load_event_texture(&files, "CharaChip/walker.png").as_ref()
        );
    }

    /// An event page drawing the character sheet `name`.
    fn sheet_page(name: &str) -> wolf_parsers::map::WolfEventPage {
        wolf_parsers::map::WolfEventPage {
            graphic_tile_id: -1,
            graphic_name: WolfString::new(name),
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
            flags: 0,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        }
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::new(width, height)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    /// A 6 by 4 PNG whose pixel `(x, y)` is `(x, y, 0, 255)`.
    fn coordinate_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_fn(6, 4, |x, y| {
            image::Rgba([u8::try_from(x).unwrap(), u8::try_from(y).unwrap(), 0, 255])
        })
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    }

    #[test]
    fn an_inline_image_tag_crops_the_loaded_file() {
        let mut files = MemoryFiles::new();
        files.insert("CharaChip/sheet.png", coordinate_png());
        let load = |path: &str| load_inline_image(&files, &InlineImage::File(path.to_owned()));
        let corner = |texture: &Texture| (texture.width, texture.height, texture.pixels[0]);

        let whole = load("CharaChip/sheet.png").unwrap();
        assert_eq!((whole.width, whole.height), (6, 4));
        // 3 columns by 2 rows of 2 by 2 pixels: cell 2 is the middle of the top row,
        // cell 4 the first of the second row.
        let second = load("<DIV/X3/Y2/2>CharaChip/sheet.png").unwrap();
        assert_eq!(corner(&second), (2, 2, Color::rgb(2, 0, 0)));
        let fourth = load("<DIV/X3/Y2/4>CharaChip/sheet.png").unwrap();
        assert_eq!(corner(&fourth), (2, 2, Color::rgb(0, 2, 0)));
        assert_eq!(fourth.pixels[3], Color::rgb(1, 3, 0));
        // Past the last cell: nothing.
        assert!(load("<DIV/X3/Y2/7>CharaChip/sheet.png").is_none());
        // A cut, clamped to the image.
        let cut = load("<CUT/X1-4/Y1-3>CharaChip/sheet.png").unwrap();
        assert_eq!(corner(&cut), (3, 2, Color::rgb(1, 1, 0)));
        let clamped = load("<CUT/X4-99/Y0-99>CharaChip/sheet.png").unwrap();
        assert_eq!(corner(&clamped), (2, 4, Color::rgb(4, 0, 0)));
        assert!(load("<CUT/X8-9/Y0-2>CharaChip/sheet.png").is_none());
        // The file the tag names must exist.
        assert!(load("<DIV/X3/Y2/2>CharaChip/none.png").is_none());
    }

    #[test]
    fn header_sizes_are_the_sizes_of_the_images_loaded() {
        // Command 124 and the mouse hit test read a picture's size from its header: the size
        // of what loading the file (and cutting it by its tag) would give, or nothing alike.
        let mut files = MemoryFiles::new();
        files.insert("CharaChip/sheet.png", coordinate_png());
        files.insert("BasicData/icon002.png", png_bytes(7, 5));
        files.insert("Picture/broken.png", b"not an image".to_vec());
        for path in [
            "CharaChip/sheet.png",
            "<DIV/X3/Y2/2>CharaChip/sheet.png",
            "<DIV/X3/Y2/7>CharaChip/sheet.png",
            "<CUT/X1-4/Y1-3>CharaChip/sheet.png",
            "<CUT/X4-99/Y0-99>CharaChip/sheet.png",
            "<CUT/X8-9/Y0-2>CharaChip/sheet.png",
            "<DIV/X3/Y2/2>CharaChip/none.png",
            "Picture/broken.png",
        ] {
            let image = InlineImage::File(path.to_owned());
            let loaded = load_inline_image(&files, &image).map(|t| (t.width, t.height));
            assert_eq!(inline_image_size(&files, &image), loaded, "{path}");
        }
        let icon = InlineImage::Icon(2);
        assert_eq!(inline_image_size(&files, &icon), Some((7, 5)));
        assert_eq!(
            picture_image_size(&files, "CharaChip/sheet.png"),
            Some((6, 4))
        );
        assert_eq!(picture_image_size(&files, "Picture/missing.png"), None);
        assert_eq!(picture_image_size(&files, "Picture/broken.png"), None);
    }

    #[test]
    fn a_picture_file_with_a_cut_or_div_tag_loads_the_part_the_tag_selects() {
        let mut files = MemoryFiles::new();
        files.insert("Picture/sheet.png", coordinate_png());
        let whole = load_picture_texture(&files, "Picture/sheet.png").unwrap();
        assert_eq!((whole.width, whole.height), (6, 4));
        let part = |file: &str| load_picture_texture(&files, file);
        // The cut is the rectangle x 1..4 by y 1..3 of the image.
        let cut = part("<CUT/X1-4/Y1-3>Picture/sheet.png").unwrap();
        assert_eq!((cut.width, cut.height), (3, 2));
        assert_eq!(cut.pixels[0], whole.pixels[whole.width as usize + 1]);
        // The second cell of a 3 x 2 grid: x 2..4, y 0..2.
        let cell = part("<DIV/X3/Y2/2>Picture/sheet.png").unwrap();
        assert_eq!((cell.width, cell.height), (2, 2));
        assert_eq!(cell.pixels[0], whole.pixels[2]);
        // A selection outside the image, or of a missing file, is no image.
        assert!(part("<CUT/X8-9/Y0-2>Picture/sheet.png").is_none());
        assert!(part("<DIV/X3/Y2/2>Picture/none.png").is_none());
        // The sizes a picture's width and height read are the cropped ones.
        for (file, size) in [
            ("Picture/sheet.png", Some((6, 4))),
            ("<CUT/X1-4/Y1-3>Picture/sheet.png", Some((3, 2))),
            ("<DIV/X3/Y2/2>Picture/sheet.png", Some((2, 2))),
            ("<CUT/X8-9/Y0-2>Picture/sheet.png", None),
            ("<CUT/X0-2/Y0-2>Picture/none.png", None),
        ] {
            assert_eq!(picture_image_size(&files, file), size, "{file}");
        }
    }

    /// A 32 by 120 PNG whose pixel `(x, y)` is `(x, y, 0, 255)`.
    fn tall_sheet_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_fn(32, 120, |x, y| {
            image::Rgba([u8::try_from(x).unwrap(), u8::try_from(y).unwrap(), 0, 255])
        })
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    }

    #[test]
    fn a_cut_on_a_divided_picture_crops_each_cell_not_the_sheet() {
        // 32 x 120 cut into 1 x 4 cells of 32 x 30, each cropped to x 0..10, y 0..50 (clamped
        // to the cell: 10 x 30). Cropping the whole sheet first would leave 10 x 50 for the
        // grid to cut into 10 x 12 cells.
        let mut files = MemoryFiles::new();
        files.insert("Picture/sheet.png", tall_sheet_png());
        let file = "<CUT/X0-10/Y0-50>Picture/sheet.png";
        let divisions = (1, 4);
        let packed = load_picture_texture_divided(&files, file, divisions).unwrap();
        // Four 10 x 30 cells stacked.
        assert_eq!((packed.width, packed.height), (10, 120));
        let pixel = |x: u32, y: u32| packed.pixels[(y * packed.width + x) as usize];
        // Pattern 1 and 2 start at the top of cell 0 and cell 1 of the sheet.
        assert_eq!(pixel(0, 0), Color::rgb(0, 0, 0));
        assert_eq!(pixel(0, 30), Color::rgb(0, 30, 0));
        assert_eq!(pixel(9, 59), Color::rgb(9, 59, 0));
        // The size a picture's width and height read is one cropped cell.
        assert_eq!(
            picture_image_size_divided(&files, file, divisions),
            Some((10, 120))
        );
        // One cell: the plain cut.
        assert_eq!(
            picture_image_size_divided(&files, file, (1, 1)),
            Some((10, 50))
        );
        let single = load_picture_texture_divided(&files, file, (1, 1)).unwrap();
        assert_eq!((single.width, single.height), (10, 50));
        // A tag that is not a cut ignores the divisions here: the grid cuts it later.
        assert_eq!(
            picture_image_size_divided(&files, "Picture/sheet.png", divisions),
            Some((32, 120))
        );
    }

    #[test]
    fn batch_loading_keeps_order_and_falls_through_undecodable_candidates() {
        let mut files = MemoryFiles::new();
        files.insert("A/one.png", png_bytes(8, 4));
        files.insert("A/bad.png", b"not a png".to_vec());
        files.insert("B/bad.png", png_bytes(2, 6));
        files.insert("B/three.png", png_bytes(5, 5));
        let requests = vec![
            ("one", vec!["A/one.png".to_owned(), "B/one.png".to_owned()]),
            ("bad", vec!["A/bad.png".to_owned(), "B/bad.png".to_owned()]),
            ("missing", vec!["A/missing.png".to_owned()]),
            ("three", vec!["B/three.png".to_owned()]),
        ];
        let loaded = load_textures(&files, requests);
        let sizes: Vec<_> = loaded
            .iter()
            .map(|(key, texture)| (*key, texture.as_ref().map(|t| (t.width, t.height))))
            .collect();
        assert_eq!(
            sizes,
            vec![
                ("one", Some((8, 4))),
                ("bad", Some((2, 6))),
                ("missing", None),
                ("three", Some((5, 5))),
            ]
        );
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
    fn games_without_a_starting_position_start_at_the_map_center() {
        let synthetic = AssetLoader::create_synthetic_map(20, 15);
        assert_eq!(map_center(&synthetic), (10, 7));
        assert_eq!(map_center(&AssetLoader::create_synthetic_map(1, 1)), (1, 1));
    }

    /// A game on the fixture's map whose `BasicData` and `R18` folders name different base
    /// tile images, started with command 1000 `[6]` running `arguments`.
    fn restarted_with(arguments: &str) -> crate::EngineHost {
        restarted_after(arguments, |_| {})
    }

    /// [`restarted_with`], with `prepare` run on the host before the restart.
    fn restarted_after(
        arguments: &str,
        prepare: impl FnOnce(&mut crate::EngineHost),
    ) -> crate::EngineHost {
        let fixture = fixture_in_memory();
        let map = fixture.read("MapData/Courtyard.mps").expect("fixture map");
        let mut files = MemoryFiles::new();
        files.insert("MapData/Courtyard.mps", map);
        for (folder, base) in [("BasicData", "normal.png"), ("R18", "alt.png")] {
            files.insert(
                &format!("{folder}/TileSetData.dat"),
                tileset_data_bytes(base, &[]),
            );
        }
        let mut host = crate::EngineHost::new(AssetLoader::load_from(Some(Arc::new(files))));
        host.events.world.variables.globals.insert(0, 5);
        let mut restart = wolf_parsers::EventCommand {
            command_type: 1000,
            int_args: vec![6],
            branch_depth: 0,
            str_args: vec![WolfString::new(arguments)],
            route: None,
        };
        let mut page = sheet_page("");
        page.trigger_type = wolf_core::event::TRIGGER_PARALLEL;
        page.commands = vec![restart.clone()];
        restart.str_args.clear();
        host.map.events = vec![wolf_parsers::map::WolfMapEvent {
            id: 1,
            name: WolfString::new("restart"),
            x: 0,
            y: 0,
            pages: vec![page],
        }];
        host.events.reset_actors(&host.map.events);
        prepare(&mut host);
        host.step();
        host
    }

    #[test]
    fn a_restart_keeps_the_developer_recording_and_marks_it() {
        let host = restarted_after("", |host| host.set_developer_recording_enabled(true));
        assert!(host.developer_recording_enabled());
        assert!(host.events.world.load_copy.wanted);
        let bundle = host.build_bug_bundle_at("", &[], "test", 0).unwrap();
        let start = crate::extract_start_from_bundle(&bundle, false).unwrap();
        assert!(start.input.unwrap().contains("\"action\": \"restart\""));
    }

    #[test]
    fn restart_with_arguments_keeps_the_rng_tape_and_its_place() {
        use wolf_core::random::RandomSource as _;
        let host = restarted_after("", |host| {
            let world = &host.events.world;
            world.set_random_tape(wolf_core::random::TapeRandom::new(vec![11, 22], 99));
            assert_eq!(world.random().next_u32(), 11);
        });
        assert_eq!(host.events.world.random().tape_stats(), Some((1, 2, 0)));
        assert_eq!(host.events.world.random().next_u32(), 22);
    }

    #[test]
    fn restart_with_arguments_without_a_tape_keeps_the_generator_running() {
        let host = restarted_after("", |host| {
            host.events
                .world
                .set_random(wolf_core::SeededRandom::new(5));
        });
        assert_eq!(host.events.world.random().tape_stats(), None);
        assert_eq!(
            host.events.world.random().state(),
            wolf_core::SeededRandom::new(5).state()
        );
    }

    fn base_tile_file(host: &crate::EngineHost) -> &str {
        host.tileset().base_tileset_file.as_str()
    }

    #[test]
    fn restart_with_arguments_loads_the_alternate_basic_folder() {
        let host = restarted_with(r#"-basic "R18" -basic2 "Other""#);
        assert_eq!(base_tile_file(&host), "alt.png");
        assert_eq!(host.events.world.variables.system_string(73), "R18");
        assert_eq!(
            host.events.world.variables.globals.get(&0),
            None,
            "a full boot"
        );
    }

    #[test]
    fn basic_argument_falls_back() {
        for (arguments, folder, base) in [
            (r#"-basic "Missing" -basic2 "R18""#, "R18", "alt.png"),
            (
                r#"-basic "Missing" -basic2 "Gone""#,
                "BasicData",
                "normal.png",
            ),
        ] {
            let host = restarted_with(arguments);
            assert_eq!(base_tile_file(&host), base, "{arguments}");
            assert_eq!(host.events.world.variables.system_string(73), folder);
        }
    }
}
