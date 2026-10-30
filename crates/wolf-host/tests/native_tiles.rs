// crates/wolf-host/tests/native_tiles.rs
//! The tiles of a native save: a load replaces the
//! map's size, layer count and tiles with the stream's, after the map file supplied the events and
//! chips; a stream whose first tile word is `-1` takes the file's tiles. The seed is the UTF-8 3.x game
//! save of map 151, edited with `NativeStream`. Skipped without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::interpreter::{ControlInput, OPCODE_OVERWRITE_MAP_CHIPS, OPCODE_SAVE_LOAD};
use wolf_core::native_stream::NativeStream;
use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{EventCommand, WolfEncoding, WolfMap};

const LOAD_LIMIT: u32 = 1200;
const BOOT_TICKS: u32 = 5;
const SLOT: &str = "Save/SaveData01.sav";
const WRITTEN: &str = "Save/SaveData02.sav";
/// The room the seed is saved in.
const ROOM: u32 = 151;
/// A base tile (chip 77 of command 242) the map file does not hold at the edited cells.
const EDIT_TILE: u32 = 69;

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// The game and its seed save, if the corpus is there.
struct Game {
    data: PathBuf,
    seed: NativeSave,
}

fn game() -> Option<Game> {
    let root = targets().join("v300_utf8");
    let (data, seed) = (
        root.join("Data"),
        root.join("seeds_xfer/Save/SaveData01.sav"),
    );
    let Ok(bytes) = std::fs::read(&seed) else {
        eprintln!("skipped: {} not found", seed.display());
        return None;
    };
    data.is_dir().then_some(())?;
    let seed = NativeSave::parse(&bytes)
        .ok()?
        .with_encoding(WolfEncoding::Utf8);
    Some(Game { data, seed })
}

impl Game {
    fn stream(&self) -> NativeStream {
        self.seed.native_stream().expect("the seed's stream")
    }

    /// The seed with `stream` as its state.
    fn with_stream(&self, stream: &NativeStream) -> Vec<u8> {
        NativeSave::new(self.seed.header.clone(), stream.write(), self.seed.keys)
            .with_container(self.seed.container)
            .with_encoding(WolfEncoding::Utf8)
            .to_bytes()
    }

    /// The room's map as its file holds it.
    fn map_file(&self) -> WolfMap {
        AssetLoader::load_map_by_id(&*open_dir_files(&self.data), ROOM).expect("the room's map")
    }

    /// A host that has loaded `save` as slot 1 and is on the room, with the load's transition
    /// over.
    fn loaded(&self, save: &[u8]) -> (EngineHost, Rc<MemorySaves>) {
        let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&self.data))));
        host.use_system_fonts();
        host.use_high_res_ui();
        host.use_game_step_unit();
        let saves = Rc::new(MemorySaves::new());
        saves.write(SLOT, save);
        host.set_save_files(saves.clone());
        for _ in 0..BOOT_TICKS {
            host.step();
        }
        assert_ne!(host.events.map_id, ROOM, "the test needs another start map");
        host.input = InputSnapshot::default();
        let scope = EventScope {
            map_id: host.events.map_id,
            event_id: 0,
        };
        host.events
            .interpreter
            .start(scope, &[command(OPCODE_SAVE_LOAD, &[1, 1])]);
        let mut ticks = 0;
        while host.events.map_id != ROOM {
            assert!(ticks < LOAD_LIMIT, "the load did not reach map {ROOM}");
            host.step();
            ticks += 1;
        }
        // The load's transition holds the interpreters; a tick refreshes the snapshot a save
        // reads.
        host.step();
        while host
            .events
            .world
            .screen_transition
            .holds_events(&host.events.world.transition)
        {
            assert!(ticks < 2 * LOAD_LIMIT, "the load's transition did not end");
            host.step();
            ticks += 1;
        }
        (host, saves)
    }
}

/// Where cell `(layer, x, y)` of a `w` x `h` grid is in the stream (layer, column, row) and in the
/// engine's grid (layer, row, column).
fn stream_index(size: (u32, u32, u32), (layer, x, y): (usize, usize, usize)) -> usize {
    (layer * size.0 as usize + x) * size.1 as usize + y
}

fn grid_index(size: (u32, u32, u32), (layer, x, y): (usize, usize, usize)) -> usize {
    (layer * size.1 as usize + y) * size.0 as usize + x
}

#[test]
fn a_load_shows_the_tile_the_save_holds_and_the_file_s_elsewhere() {
    let Some(game) = game() else { return };
    let mut stream = game.stream();
    let size = stream.map.size;
    let cell = (1, 3, 4);
    let file = game.map_file();
    assert_eq!((file.width, file.height, file.layer_count), size);
    let before = file.tiles[grid_index(size, cell)];
    assert_ne!(before, EDIT_TILE, "the edit must change the cell");
    stream.map.tiles[stream_index(size, cell)] = i32::try_from(EDIT_TILE).unwrap();

    let (host, _) = game.loaded(&game.with_stream(&stream));
    let mut expected = file.tiles.clone();
    expected[grid_index(size, cell)] = EDIT_TILE;
    assert_eq!(host.map.tiles, expected);
    assert_eq!(
        (host.map.width, host.map.height, host.map.layer_count),
        size
    );
}

#[test]
fn a_command_242_edit_survives_a_save_and_a_load() {
    let Some(game) = game() else { return };
    let size = game.stream().map.size;
    let (mut host, saves) = game.loaded(&game.with_stream(&game.stream()));
    let cell = (1, 3, 4);
    let before = host.map.tiles[grid_index(size, cell)];
    assert_ne!(before, EDIT_TILE, "the edit must change the cell");

    let scope = EventScope {
        map_id: ROOM,
        event_id: 0,
    };
    // Layer 2 (index 1), cell (3, 4), 1 x 1, chip 77.
    host.events.interpreter.start(
        scope,
        &[command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 3, 4, 1, 1, 77])],
    );
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    // The host writes the rectangle on the tick; the next tick's snapshot is what a save reads.
    host.step();
    host.step();
    assert_eq!(host.map.tiles[grid_index(size, cell)], EDIT_TILE);
    host.events
        .interpreter
        .start(scope, &[command(OPCODE_SAVE_LOAD, &[0, 2])]);
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    let written = saves.read(WRITTEN).expect("the engine wrote the slot");
    let stream = NativeSave::parse(&written)
        .unwrap()
        .with_encoding(WolfEncoding::Utf8)
        .native_stream()
        .unwrap();
    assert_eq!(
        stream.map.tiles[stream_index(size, cell)],
        i32::try_from(EDIT_TILE).unwrap(),
        "the written stream holds the edit"
    );

    // A fresh game loading the written save shows it.
    let (reloaded, _) = game.loaded(&written);
    assert_eq!(reloaded.map.tiles, host.map.tiles);
    assert_eq!(reloaded.map.tiles[grid_index(size, cell)], EDIT_TILE);
}

#[test]
fn a_stream_whose_first_tile_word_is_minus_one_keeps_the_file_s_tiles() {
    let Some(game) = game() else { return };
    let mut stream = game.stream();
    // Game.exe never writes it; its reader takes the marker and no tiles.
    stream.map.tiles_from_map_file = true;
    stream.map.tiles.clear();
    let bytes = game.with_stream(&stream);
    let parsed = NativeSave::parse(&bytes)
        .unwrap()
        .with_encoding(WolfEncoding::Utf8)
        .native_stream()
        .unwrap();
    assert!(parsed.map.tiles_from_map_file);

    let (host, _) = game.loaded(&bytes);
    let file = game.map_file();
    assert_eq!(host.map.tiles, file.tiles);
    assert_eq!(
        (host.map.width, host.map.height, host.map.layer_count),
        (file.width, file.height, file.layer_count)
    );
}

#[test]
fn a_saved_size_that_differs_from_the_file_s_is_the_size_after_the_load() {
    let Some(game) = game() else { return };
    let mut stream = game.stream();
    let (w, h, layers) = stream.map.size;
    let file = game.map_file();
    // One more column, filled with a known tile; every other cell as saved.
    let mut tiles = Vec::new();
    for layer in 0..layers as usize {
        for x in 0..=w as usize {
            for y in 0..h as usize {
                tiles.push(if x == w as usize {
                    i32::try_from(EDIT_TILE).unwrap()
                } else {
                    stream.map.tiles[stream_index((w, h, layers), (layer, x, y))]
                });
            }
        }
    }
    stream.map.size = (w + 1, h, layers);
    stream.map.tiles = tiles;

    let (mut host, _) = game.loaded(&game.with_stream(&stream));
    // The ticks that follow collide, draw and read the grid on the larger map.
    for _ in 0..10 {
        host.step();
    }
    let map = &host.map;
    assert_eq!((map.width, map.height, map.layer_count), (w + 1, h, layers));
    assert_eq!(map.tiles.len(), ((w + 1) * h * layers) as usize);
    for layer in 0..layers as usize {
        for y in 0..h as usize {
            for x in 0..=w as usize {
                let shown = map.tiles[grid_index((w + 1, h, layers), (layer, x, y))];
                let expected = if x == w as usize {
                    EDIT_TILE
                } else {
                    file.tiles[grid_index((w, h, layers), (layer, x, y))]
                };
                assert_eq!(shown, expected, "layer {layer} cell ({x}, {y})");
            }
        }
    }
}
