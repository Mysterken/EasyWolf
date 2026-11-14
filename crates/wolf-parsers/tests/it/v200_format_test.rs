//! The v2.0x editor's LCG-obfuscated `.dat` files, built in memory: a plain Shift-JIS file of
//! each kind is obfuscated the way the v2.0x editor writes it (the three keys in the ten header
//! bytes, the payload under three passes of the MSVCRT generator), so the parsers are held to
//! the cipher, the normalized header and each file's v2.0x layout without any game data.

use pretty_assertions::assert_eq;
use wolf_parsers::save_cipher::MsvcLcg;
use wolf_parsers::{
    WolfCommonEventData, WolfDatabase, WolfDatabaseDat, WolfGameDat, WolfTileSetData,
};

/// Bytes before the payload: the indicator and the nine magic bytes (`Game.dat`: the eight magic
/// bytes and the mode byte).
const HEADER_LEN: usize = 10;
/// The strides of the three keystream passes.
const STRIDES: [usize; 3] = [1, 2, 5];
/// Where `TileSetData.dat`, `CommonEvent.dat` and the database `.dat` files keep their keys.
const DAT_KEY_OFFSETS: [usize; 3] = [0, 3, 9];
/// Where `Game.dat` keeps its keys.
const GAME_DAT_KEY_OFFSETS: [usize; 3] = [0, 8, 6];
/// The keys the builders obfuscate with; the first is the indicator byte, so it is not zero.
const KEYS: [u8; 3] = [0xC1, 0x59, 0xC4];

fn u32le(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

fn i32le(value: i32) -> [u8; 4] {
    value.to_le_bytes()
}

fn sjis(text: &str) -> Vec<u8> {
    encoding_rs::SHIFT_JIS.encode(text).0.into_owned()
}

/// A length-prefixed string; the length counts the terminating zero byte.
fn wolf_str(bytes: &[u8]) -> Vec<u8> {
    let mut out = u32le(u32::try_from(bytes.len() + 1).expect("short string")).to_vec();
    out.extend_from_slice(bytes);
    out.push(0);
    out
}

fn sjis_str(text: &str) -> Vec<u8> {
    wolf_str(&sjis(text))
}

/// `plain` obfuscated as the v2.0x editor stores a `.dat`: the header holds `KEYS` at
/// `key_offsets` (and nothing that reads as a magic), the payload is combined with the three
/// keystreams.
fn obfuscate(plain: &[u8], key_offsets: [usize; 3]) -> Vec<u8> {
    let mut bytes = plain.to_vec();
    let (header, payload) = bytes.split_at_mut(HEADER_LEN);
    header.fill(0x7E);
    for (offset, key) in key_offsets.into_iter().zip(KEYS) {
        header[offset] = key;
    }
    for (key, stride) in KEYS.into_iter().zip(STRIDES) {
        let mut lcg = MsvcLcg::new(key);
        for byte in payload.iter_mut().step_by(stride) {
            *byte ^= lcg.mask();
        }
    }
    assert_ne!(bytes[0], 0, "an obfuscated file has a non-zero indicator");
    assert_ne!(
        bytes[HEADER_LEN..],
        plain[HEADER_LEN..],
        "the payload is changed"
    );
    bytes
}

/// A plain Shift-JIS `TileSetData.dat` of version `0xD1` (15 autotiles per tileset).
fn tileset_file() -> Vec<u8> {
    let mut b = vec![0x00];
    b.extend(*b"W\0\0OL\0FM\0");
    b.push(0xD1);
    b.extend(u32le(2));
    for (name, base) in [
        ("内装", "MapChip/[メイン]内装.png"),
        ("外装", "MapChip/[メイン]外装.png"),
    ] {
        b.extend(sjis_str(name));
        b.extend(sjis_str(base));
        for index in 0..15 {
            b.extend(wolf_str(format!("Auto{index}.png").as_bytes()));
        }
        b.push(0xFF);
        b.extend(u32le(4));
        b.extend([0, 1, 2, 3]);
        b.push(0xFF);
        b.extend(u32le(4));
        for flags in [0x00, 0x0F, 0x10, 0x01] {
            b.extend(u32le(flags));
        }
    }
    b.push(0xCF);
    b
}

#[test]
fn tileset_data_decrypts_with_the_lcg_cipher() {
    let plain = tileset_file();
    let bytes = obfuscate(&plain, DAT_KEY_OFFSETS);
    let tilesets = WolfTileSetData::from_bytes(&bytes).expect("parse TileSetData.dat");
    assert_eq!(tilesets, WolfTileSetData::from_bytes(&plain).unwrap());
    assert_eq!(tilesets.version, 0xD1);
    assert!(!tilesets.is_utf8);
    assert_eq!(tilesets.tilesets.len(), 2);
    assert_eq!(tilesets.tilesets[0].name.as_str(), "内装");
    assert_eq!(
        tilesets.tilesets[0].base_tileset_file.as_str(),
        "MapChip/[メイン]内装.png"
    );
    assert_eq!(tilesets.tilesets[1].name.as_str(), "外装");
    assert_eq!(tilesets.tilesets[1].auto_tile_files.len(), 15);
    assert_eq!(
        tilesets.tilesets[1].passability_flags,
        [0x00, 0x0F, 0x10, 0x01]
    );
}

#[test]
fn a_wrong_key_does_not_decrypt_the_tileset_data() {
    let plain = tileset_file();
    let mut bytes = obfuscate(&plain, DAT_KEY_OFFSETS);
    bytes[3] ^= 0x01;
    let parsed = WolfTileSetData::from_bytes(&bytes);
    assert_ne!(parsed.ok(), WolfTileSetData::from_bytes(&plain).ok());
}

/// One v2.0x (`0x8F`) event: a single opcode-101 command without a footer byte.
fn common_event(id: u32, name: &str, argument: i32) -> Vec<u8> {
    let mut b = vec![0x8E];
    b.extend(u32le(id));
    b.push(0x01);
    b.extend(i32le(0));
    b.extend(i32le(0));
    b.extend([0, 0]);
    b.extend(sjis_str(name));
    b.extend(u32le(1));
    b.push(2);
    b.extend(u32le(101));
    b.extend(i32le(argument));
    b.extend([1, 0]);
    b.push(0); // no route; no footer byte follows
    b.extend(wolf_str(b""));
    b.extend(wolf_str(b""));
    b.push(0x8F);
    b.extend([0; 4 * 5]); // five empty counted lists
    b.push(0x90);
    b.extend(u32le(0));
    for _ in 0..100 {
        b.extend(wolf_str(b""));
    }
    b.push(0x91);
    b.extend(wolf_str(b""));
    b.push(0x91);
    b
}

/// A plain Shift-JIS `CommonEvent.dat` of version `0x8F`, which ends with the `0x8F` marker.
fn common_event_file() -> Vec<u8> {
    let mut b = vec![0x00];
    b.extend(*b"W\0\0OL\0FC\0");
    b.push(0x8F);
    b.extend(u32le(3));
    b.extend(common_event(1, "タイトル", 7));
    b.extend(common_event(33, "オープニング", 42));
    b.extend(common_event(90, "エンディング", -1));
    b.push(0x8F);
    b
}

#[test]
fn common_events_v8f_parse() {
    let plain = common_event_file();
    let bytes = obfuscate(&plain, DAT_KEY_OFFSETS);
    let data = WolfCommonEventData::from_bytes(&bytes).expect("parse CommonEvent.dat");
    assert_eq!(data, WolfCommonEventData::from_bytes(&plain).unwrap());
    assert!(!data.is_utf8);
    assert_eq!(data.events.len(), 3);
    assert_eq!(data.footer_byte, 0x8F);
    let opening = data.get_event(33).expect("event 33");
    assert_eq!(opening.name.as_str(), "オープニング");
    assert_eq!(opening.commands[0].command_type, 101);
    assert_eq!(opening.commands[0].int_args, [42]);
    assert_eq!(
        data.get_event_by_name("エンディング").map(|e| e.id),
        Some(90)
    );
}

/// A plain Shift-JIS v2.0x `Game.dat`: tile size 32, no resolution words, footer `0xC2`.
fn game_dat_file() -> Vec<u8> {
    let mut b = vec![0x00];
    b.extend(*b"W\0\0OL\0FM");
    b.push(0x00); // Shift-JIS
    b.extend(u32le(5));
    b.extend([32, 0, 0, 0, 30]); // tile size 32, 30 frames per second
    b.extend(u32le(4));
    b.extend(sjis_str("テストゲーム"));
    b.extend(wolf_str(b""));
    b.extend(wolf_str(&[0xFF, 0x80]));
    b.extend(sjis_str("ＭＳ ゴシック"));
    b.extend(u32le(1234)); // file size
    b.extend(u32le(0));
    b.extend(u32le(16)); // sixteen words, so the resolution is not stored
    for word in 0..16u16 {
        b.extend(word.to_le_bytes());
    }
    b.extend(u32le(11));
    b.extend(u32le(22));
    b.extend([0xAA, 0xBB, 0xCC]);
    b.push(0xC2);
    b
}

#[test]
fn game_dat_v2_derives_tile_size_and_resolution() {
    let plain = game_dat_file();
    let bytes = obfuscate(&plain, GAME_DAT_KEY_OFFSETS);
    let game = WolfGameDat::from_bytes(&bytes).expect("parse Game.dat");
    assert_eq!(game, WolfGameDat::from_bytes(&plain).unwrap());
    assert!(!game.is_utf8);
    assert_eq!(game.footer_byte, 0xC2);
    assert_eq!(game.tile_size, 32);
    assert_eq!(game.fps, 30);
    assert_eq!((game.resolution_width, game.resolution_height), (640, 480));
    assert_eq!(game.title.as_str(), "テストゲーム");
    assert_eq!(game.font.as_str(), "ＭＳ ゴシック");
    assert_eq!(game.words.len(), 16);
    assert_eq!(game.payload, [0xAA, 0xBB, 0xCC]);
}

/// The `.project` of one type, `アイテム`, with a string field and an int field and two rows.
fn database_project() -> Vec<u8> {
    let mut b = u32le(1).to_vec();
    b.extend(sjis_str("アイテム"));
    b.extend(u32le(2));
    for field in ["名前", "ＨＰ"] {
        b.extend(sjis_str(field));
    }
    b.extend(u32le(2));
    for row in ["ポーション", "エーテル"] {
        b.extend(sjis_str(row));
    }
    b.extend(sjis_str("消耗品"));
    b.extend(u32le(2));
    b.extend([0x01, 0x00]); // field types
    for _ in 0..4 {
        b.extend(u32le(0)); // no unknown strings, string args, int args or defaults
    }
    b
}

/// The plain `.dat` of [`database_project`]: version `0xC1`, which is stored uncompressed.
fn database_dat_file() -> Vec<u8> {
    let mut b = vec![0x00];
    b.extend(*b"W\0\0OL\0FM\0");
    b.push(0xC1);
    b.extend(u32le(1));
    b.extend([0xFE, 0xFF, 0xFF, 0xFF]); // type separator
    b.extend(u32le(0)); // name source
    b.extend(u32le(2));
    b.extend(u32le(2000)); // field 0: string value 0
    b.extend(u32le(1000)); // field 1: int value 0
    b.extend(u32le(2));
    for (hp, name) in [(50, "ポーション"), (30, "エーテル")] {
        b.extend(u32le(hp));
        b.extend(sjis_str(name));
    }
    b.push(0xC1);
    b
}

#[test]
fn databases_parse() {
    let plain = database_dat_file();
    let dat = obfuscate(&plain, DAT_KEY_OFFSETS);
    let parsed = WolfDatabaseDat::from_bytes(&dat).expect("parse the .dat");
    assert_eq!(parsed, WolfDatabaseDat::from_bytes(&plain).unwrap());
    assert!(!parsed.is_utf8);
    assert_eq!(parsed.version, 0xC1);
    assert_eq!(parsed.types[0].index_infos, [2000, 1000]);
    assert_eq!(parsed.types[0].rows[1].int_values, [30]);

    let database = WolfDatabase::from_bytes(&database_project(), &dat).expect("parse the pair");
    assert!(!database.is_utf8);
    let items = &database.types[0];
    assert_eq!(items.name.as_str(), "アイテム");
    assert_eq!(items.description.as_str(), "消耗品");
    let ether = &items.data[1];
    assert_eq!(ether.name.as_str(), "エーテル");
    assert_eq!(ether.get_int(&items.fields[1]), Some(30));
    assert_eq!(ether.get_string(&items.fields[0]), Some("エーテル"));
}
