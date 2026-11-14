//! The tiles of a native save: a load replaces the map's size, layer count and tiles with the
//! stream's, after the map file supplied the events and chips; a stream whose first tile word is
//! `-1` takes the file's tiles; a command 242 edit of the map's chips is in the next save and
//! shows again after its load. The seed is a save the engine wrote itself on a synthetic map,
//! edited with `NativeStream`.

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::OPCODE_OVERWRITE_MAP_CHIPS;
use wolf_core::native_stream::NativeStream;
use wolf_core::save::NativeSave;
use wolf_core::{MemorySaves, SaveFiles};
use wolf_host::{EngineHost, MemoryFiles};
use wolf_parsers::WolfMap;

use crate::support::map_file::{LAYERS, map_file_with_tiles};
use crate::support::{self, command};

const SLOT: &str = "Save/SaveData01.sav";
const WRITTEN: &str = "Save/SaveData02.sav";
/// The map the seed is saved on; the game starts on another.
const ROOM: u32 = 2;
/// The room's size in tiles.
const WIDTH: u32 = 12;
const HEIGHT: u32 = 9;
/// A base tile (chip 77 of command 242) the map file does not hold at the edited cells.
const EDIT_TILE: u32 = 69;

/// The room's map as its file holds it: a distinct small tile in every cell of every layer.
fn room_tiles() -> Vec<u32> {
    let cells = WIDTH * HEIGHT;
    (0..cells * u32::try_from(LAYERS).expect("three layers"))
        .map(|n| 1 + n % 40)
        .collect()
}

fn files() -> MemoryFiles {
    let mut files = MemoryFiles::new();
    files.insert(
        "MapData/Map002.mps",
        map_file_with_tiles(WIDTH, HEIGHT, &room_tiles(), &[]),
    );
    files
}

/// A game on its start map, with `save` (when given) as slot 1.
fn game(save: Option<&[u8]>) -> (EngineHost, Rc<MemorySaves>) {
    let (host, saves) = support::native_host(files());
    if let Some(save) = save {
        saves.write(SLOT, save);
    }
    (host, saves)
}

/// The room's map as its file holds it.
fn map_file() -> WolfMap {
    let mut host = game(None).0;
    host.transfer(ROOM, 5, 5).expect("the room's map");
    host.map.clone()
}

/// A save the engine wrote on the room: a game transferred there saves into slot 1.
fn seed() -> NativeSave {
    let (mut host, saves) = game(None);
    host.transfer(ROOM, 5, 5).expect("the room's map");
    support::run(&mut host, 5);
    support::save_to(&mut host, 1);
    support::assert_native_write(&host);
    let bytes = saves.read(SLOT).expect("the engine wrote the slot");
    NativeSave::parse(&bytes).expect("a native save")
}

/// The seed with `stream` as its state.
fn with_stream(seed: &NativeSave, stream: &NativeStream) -> Vec<u8> {
    NativeSave::new(seed.header.clone(), stream.write(), seed.keys)
        .with_container(seed.container)
        .to_bytes()
}

/// A host that has loaded `save` as slot 1 and is on the room, with the load's transition over.
fn loaded(save: &[u8]) -> (EngineHost, Rc<MemorySaves>) {
    let (mut host, saves) = game(Some(save));
    assert_ne!(host.events.map_id, ROOM, "the test needs another start map");
    support::load_from(&mut host, 1);
    assert_eq!(
        host.events.map_id, ROOM,
        "the load moved the hero to the room"
    );
    // A tick refreshes the snapshot a save reads.
    host.step();
    (host, saves)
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
    let seed = seed();
    let mut stream = seed.native_stream().expect("the seed's stream");
    let size = stream.map.size;
    let cell = (1, 3, 4);
    let file = map_file();
    assert_eq!((file.width, file.height, file.layer_count), size);
    let before = file.tiles[grid_index(size, cell)];
    assert_ne!(before, EDIT_TILE, "the edit must change the cell");
    stream.map.tiles[stream_index(size, cell)] = i32::try_from(EDIT_TILE).unwrap();

    let (host, _) = loaded(&with_stream(&seed, &stream));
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
    let seed = seed();
    let size = seed.native_stream().expect("the seed's stream").map.size;
    let (mut host, saves) = loaded(&with_stream(
        &seed,
        &seed.native_stream().expect("the seed's stream"),
    ));
    let cell = (1, 3, 4);
    let before = host.map.tiles[grid_index(size, cell)];
    assert_ne!(before, EDIT_TILE, "the edit must change the cell");

    // Layer 2 (index 1), cell (3, 4), 1 x 1, chip 77.
    support::fire(
        &mut host,
        &[command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 3, 4, 1, 1, 77])],
    );
    // The host writes the rectangle on the tick; the next tick's snapshot is what a save reads.
    host.step();
    host.step();
    assert_eq!(host.map.tiles[grid_index(size, cell)], EDIT_TILE);
    support::save_to(&mut host, 2);
    support::assert_native_write(&host);
    let written = saves.read(WRITTEN).expect("the engine wrote the slot");
    let stream = NativeSave::parse(&written)
        .unwrap()
        .native_stream()
        .unwrap();
    assert_eq!(
        stream.map.tiles[stream_index(size, cell)],
        i32::try_from(EDIT_TILE).unwrap(),
        "the written stream holds the edit"
    );

    // A fresh game loading the written save shows it.
    let (reloaded, _) = loaded(&written);
    assert_eq!(reloaded.map.tiles, host.map.tiles);
    assert_eq!(reloaded.map.tiles[grid_index(size, cell)], EDIT_TILE);
}

#[test]
fn a_stream_whose_first_tile_word_is_minus_one_keeps_the_file_s_tiles() {
    let seed = seed();
    let mut stream = seed.native_stream().expect("the seed's stream");
    // Game.exe never writes it; its reader takes the marker and no tiles.
    stream.map.tiles_from_map_file = true;
    stream.map.tiles.clear();
    let bytes = with_stream(&seed, &stream);
    let parsed = NativeSave::parse(&bytes).unwrap().native_stream().unwrap();
    assert!(parsed.map.tiles_from_map_file);

    let (host, _) = loaded(&bytes);
    let file = map_file();
    assert_eq!(host.map.tiles, file.tiles);
    assert_eq!(
        (host.map.width, host.map.height, host.map.layer_count),
        (file.width, file.height, file.layer_count)
    );
}

#[test]
fn a_saved_size_that_differs_from_the_file_s_is_the_size_after_the_load() {
    let seed = seed();
    let mut stream = seed.native_stream().expect("the seed's stream");
    let (w, h, layers) = stream.map.size;
    let file = map_file();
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

    let (mut host, _) = loaded(&with_stream(&seed, &stream));
    // The ticks that follow collide, draw and read the grid on the larger map.
    support::run(&mut host, 10);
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
