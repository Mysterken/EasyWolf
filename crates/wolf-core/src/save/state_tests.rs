//! Unit tests of the `save` module (the `state_tests` part).

use super::*;
use crate::actor::RouteTarget;
use crate::{AttachLayer, AttachOp, PictureAttach};
use pretty_assertions::assert_eq;

/// A little-endian byte writer for synthetic state streams.
#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn zeros(&mut self, n: usize) {
        self.0.resize(self.0.len() + n, 0);
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    /// `u16 n` then `n` bytes, the terminator included.
    fn s16(&mut self, text: &str) {
        self.u16(u16::try_from(text.len() + 1).unwrap());
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
    }
    /// `i32 n` then `n` bytes, the terminator included.
    fn s32(&mut self, text: &str) {
        self.i32(i32::try_from(text.len() + 1).unwrap());
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
    }
}

/// A character to write: `rich` adds the optional parts the walk must
/// skip (a move route, a string table entry, the kind-1 words, the
/// trailing flag's eight words).
struct Spec {
    id: i32,
    half: (i32, i32),
    graphic: &'static str,
    direction: i16,
    rich: bool,
    /// The route pointer.
    route_index: i16,
    /// In the `0x7D` layout: erased and staying so.
    erased: bool,
    /// In the `0x7D` layout: the height off the ground.
    height: i32,
    /// On a forced route, a repeating one of the single command 36.
    forced: bool,
}

const fn spec(id: i32, half: (i32, i32), graphic: &'static str, direction: i16) -> Spec {
    Spec {
        id,
        half,
        graphic,
        direction,
        rich: false,
        route_index: 0,
        erased: false,
        height: 0,
        forced: false,
    }
}

fn route(w: &mut W, commands: usize) {
    w.zeros(6);
    w.i32(i32::try_from(commands).unwrap());
    for _ in 0..commands {
        w.u8(7); // command id
        w.u8(2); // two arguments
        w.zeros(8);
        w.u8(3); // a 3-byte string argument
        w.zeros(3);
    }
}

fn character(w: &mut W, layout: StateLayout, c: &Spec) {
    w.i32(c.id);
    w.i32(c.half.0);
    w.i32(c.half.1);
    w.i32(c.height); // The record's next fields
    w.u8(1); // The record's next fields
    if layout.has_extended_characters() {
        w.i32(-1);
        w.i32(-1);
    }
    w.i32(9); // The record's next fields
    w.s16(c.graphic);
    w.i16(255);
    w.i16(0);
    w.i16(c.direction);
    w.i16(1);
    w.u8(u8::from(c.forced)); // The record's next fields
    w.zeros(1); // The record's next fields
    if c.forced {
        w.0.extend_from_slice(&[3, 3, 3, 0, 3, 1]);
        w.i32(1);
        w.0.extend_from_slice(&[36, 0, 1, 0]);
    } else {
        route(w, usize::from(c.rich));
    }
    route(w, 0);
    w.zeros(8);
    w.i16(c.route_index); // The record's next fields
    w.zeros(5);
    w.i32(if c.rich { 2 } else { 0 }); // vector
    if c.rich {
        w.i32(11);
        w.i32(12);
    }
    w.zeros(2);
    w.zeros(32);
    if c.rich {
        w.i16(1);
        w.i32(77);
        w.s16("per-character");
    } else {
        w.i16(0);
    }
    w.zeros(4 + 1 + 4 + 4 + 4 + 4); //x50
    w.i32(4);
    for map in 0..4 {
        if c.rich && map == 2 {
            w.i32(2);
            w.zeros(16);
        } else {
            w.i32(0);
        }
    }
    w.i32(0); // The record's next fields
    w.i32(i32::from(c.rich)); // kind
    if c.rich {
        w.zeros(24);
    }
    w.i32(0);
    if layout.has_extended_characters() {
        w.u8(u8::from(c.rich));
        if c.rich {
            w.zeros(32);
        }
    }
}

fn system_block(w: &mut W, layout: StateLayout, bgm: &str) {
    w.zeros(1 + 1 + 4 + 4 + 4);
    w.i32(1);
    w.zeros(8);
    w.zeros(11 * 4);
    w.zeros(0x12 + 2 + 2 + 6 + 2 + 2);
    w.zeros(9 * 4);
    w.zeros(1 + 2 + 4 + 4 + 2 + 2 + 2 + 2 + 4 + 4 + 4 + 1);
    w.zeros(5 * 4 + 1);
    w.i32(2);
    w.s32("ab");
    w.s32("");
    w.i32(2);
    w.zeros(8);
    w.zeros(11 * 4 + 2);
    w.s16("first");
    w.s16("");
    w.zeros(16);
    w.s16(bgm);
    // the volume, the pitch, a counter and the pan.
    w.i32(80);
    w.i32(120);
    w.i32(7);
    w.i32(-30);
    w.i32(1);
    w.i32(5);
    w.s16("key");
    w.zeros(16);
    w.s16("");
    w.s16("");
    w.zeros(2);
    w.s16("");
    w.s16("");
    w.s16("");
    w.zeros(5 * 4 + 8 * 4 + 2 + 4 * 4 + 2 * 12 * 4 + 4 * 4);
    w.s32("name");
    w.i32(1);
    w.s32("text");
    w.zeros(14 + 0x100 + 2 + 4);
    w.i32(1);
    w.i32(2);
    w.s32("a");
    w.s32("b");
    w.i32(1);
    w.s32("p");
    w.s32("q");
    w.zeros(12);
    if layout == StateLayout::Version300 {
        w.i32(1);
    }
    w.i32(1);
    w.i32(0);
}

fn variable_block(w: &mut W) {
    w.i32(0x2eea_2b64);
    w.i32(1);
    w.i32(1);
    w.u8(2);
    w.zeros(8);
    w.i32(1);
    w.i32(2);
    w.zeros(8);
    w.i32(1);
    w.s32("v");
    w.i32(1);
    w.u8(1);
    w.zeros(4);
    w.i32(1);
    w.u8(1);
    w.s32("w");
    w.i32(1);
    w.i32(5);
    w.u8(1);
}

struct Stream<'a> {
    layout: StateLayout,
    map_id: i32,
    camera: (i32, i32),
    size: (i32, i32, i32),
    events: &'a [Spec],
    bgm: &'a str,
    hero: &'a Spec,
    followers: &'a [Spec],
}

fn build(s: &Stream) -> Vec<u8> {
    let mut w = W::default();
    // Header maps: one entry in each.
    w.i32(1);
    w.i32(100);
    w.u16(1);
    w.u16(2);
    w.zeros(8);
    // The second map's entry has a name and no key.
    w.i32(1);
    w.s32("name");
    w.u16(1);
    w.u16(1);
    w.zeros(4);
    // Map record.
    w.i32(s.map_id);
    w.i32(s.camera.0);
    w.i32(s.camera.1);
    w.i32(s.size.0);
    w.i32(s.size.1);
    w.i32(s.size.2);
    w.zeros(4 * usize::try_from(s.size.0 * s.size.1 * s.size.2).unwrap());
    w.s32("MapChip/base.png");
    for i in 0..31 {
        w.s32(&format!("MapChip/auto{i}.png"));
    }
    w.i32(3);
    w.zeros(12);
    w.i32(i32::try_from(s.events.len()).unwrap());
    for (i, event) in s.events.iter().enumerate() {
        character(&mut w, s.layout, event);
        if s.layout.has_extended_characters() {
            // The tail: absent, or a flagged string on the second event.
            if i == 1 {
                w.u8(1);
                w.u16(4);
                w.0.extend_from_slice(b"note");
            } else {
                w.u8(0);
            }
        }
    }
    w.zeros(11 * 4);
    w.i32(1);
    w.i32(5);
    system_block(&mut w, s.layout, s.bgm);
    variable_block(&mut w);
    character(&mut w, s.layout, s.hero);
    w.i32(i32::try_from(s.followers.len()).unwrap());
    for follower in s.followers {
        character(&mut w, s.layout, follower);
    }
    // The rest of the hero block, then a tail the decoder never reads.
    w.zeros(2);
    w.i32(0);
    w.i32(0);
    w.zeros(16);
    w.0
}

fn followers() -> Vec<Spec> {
    (0..5)
        .map(|i| spec(-3 - i, (30 - i, 44 + i), "CharaChip/Friend.png", 2))
        .collect()
}

fn events() -> Vec<Spec> {
    vec![
        spec(0, (10, 12), "CharaChip/Door.png", 4),
        Spec {
            rich: true,
            ..spec(1, (21, 33), "", 8)
        },
        Spec {
            route_index: 4,
            ..spec(5, (74, 3), "CharaChip/Npc.png", 6)
        },
    ]
}

fn decode(layout: StateLayout, rich_hero: bool) -> NativeState {
    let events = events();
    let followers = followers();
    let hero = Spec {
        rich: rich_hero,
        ..spec(-2, (30, 46), "CharaChip/Hero.png", 2)
    };
    let bytes = build(&Stream {
        layout,
        map_id: 12,
        camera: (352, 960),
        size: (2, 3, 2),
        events: &events,
        bgm: "BGM/Town.mid",
        hero: &hero,
        followers: &followers,
    });
    let magic = match layout {
        StateLayout::Version200 => unreachable!("`build` writes the later layouts"),
        StateLayout::Version300Utf8 => 0x9B,
        StateLayout::Version224 => 0x9E,
        StateLayout::Version300 => 0xA0,
    };
    let native = NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: magic,
        },
        bytes,
        [1, 2, 3],
    );
    native.native_state().unwrap()
}

fn check(layout: StateLayout) {
    for rich_hero in [false, true] {
        let state = decode(layout, rich_hero);
        assert_eq!(state.layout, layout);
        assert_eq!(state.map.id, 12);
        assert_eq!(state.map.camera, (352, 960));
        assert_eq!(state.map.size, (2, 3, 2));
        let seen: Vec<_> = state
            .map
            .events
            .iter()
            .map(|e| (e.id, e.half_tile, e.graphic.as_str(), e.direction))
            .collect();
        assert_eq!(
            seen,
            [
                (0, (10, 12), "CharaChip/Door.png", 4),
                (1, (21, 33), "", 8),
                (5, (74, 3), "CharaChip/Npc.png", 6),
            ]
        );
        assert_eq!(state.bgm, "BGM/Town.mid");
        assert_eq!(
            (state.bgm_volume, state.bgm_pitch, state.bgm_pan),
            (80, 120, -30)
        );
        let routes: Vec<_> = state.map.events.iter().map(|e| e.route_index).collect();
        assert_eq!(routes, [0, 0, 4]);
        assert_eq!(state.hero.id, -2);
        assert_eq!(state.hero.half_tile, (30, 46));
        assert_eq!(state.hero.graphic, "CharaChip/Hero.png");
        assert_eq!(state.hero.direction, 2);
        let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
        assert_eq!(ids, [-3, -4, -5, -6, -7]);
        assert_eq!(state.followers[2].half_tile, (28, 46));
    }
}

#[test]
fn a_v300_utf8_stream_decodes() {
    check(StateLayout::Version300Utf8);
}

#[test]
fn a_sample_stream_decodes() {
    check(StateLayout::Version224);
}

#[test]
fn a_v3_stream_decodes() {
    check(StateLayout::Version300);
}

#[test]
fn a_layout_is_chosen_by_the_version_magic_alone() {
    assert_eq!(
        StateLayout::from_magic(0x9B),
        Some(StateLayout::Version300Utf8)
    );
    assert_eq!(StateLayout::from_magic(0x9E), Some(StateLayout::Version224));
    assert_eq!(StateLayout::from_magic(0xA0), Some(StateLayout::Version300));
    assert_eq!(StateLayout::from_magic(0x7D), Some(StateLayout::Version200));
    // Anything else is not decoded.
    assert_eq!(StateLayout::from_magic(0xFE), None);
    let native = NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: 0xFE,
        },
        vec![0; 64],
        [1, 2, 3],
    );
    assert_eq!(
        native.native_state(),
        Err(StateError::UnsupportedVersion(0xFE))
    );
}

#[test]
fn all_multi_era_magics_resolve_valid_layouts() {
    for (magic, layout) in [
        (0x7B, StateLayout::Version200),
        (0x7D, StateLayout::Version200),
        (0x7F, StateLayout::Version200),
        (0x80, StateLayout::Version200),
        (0x8A, StateLayout::Version224),
        (0x8B, StateLayout::Version224),
        (0x8F, StateLayout::Version224),
        (0x90, StateLayout::Version224),
        (0x91, StateLayout::Version224),
        (0x92, StateLayout::Version224),
        (0x99, StateLayout::Version224),
        (0x9B, StateLayout::Version300Utf8),
        (0x9C, StateLayout::Version224),
        (0x9E, StateLayout::Version224),
        (0x9F, StateLayout::Version300),
        (0xA0, StateLayout::Version300),
    ] {
        assert_eq!(StateLayout::from_magic(magic), Some(layout), "{magic:#x}");
    }
    // Every magic the settings lengths name has a layout that can write
    // a fresh base, stamped with that magic and read back under it.
    for &(len, magic) in &NATIVE_MAGICS {
        let layout = StateLayout::from_magic(magic)
            .unwrap_or_else(|| panic!("{len:#x} names {magic:#x}, which has no layout"));
        let base = NativeSave::fresh_base(layout, "T", WolfEncoding::ShiftJis, None)
            .unwrap()
            .with_version_magic(magic);
        assert_eq!(base.header.version_magic, magic);
        let reread = NativeSave::parse(&base.to_bytes()).unwrap();
        assert_eq!(reread.header.version_magic, magic, "{len:#x}");
        assert_eq!(
            StateLayout::from_magic(reread.header.version_magic),
            Some(layout)
        );
        assert!(reread.native_stream().is_ok(), "{magic:#x}");
    }
    // A layout's own magic is still the default of a fresh base.
    let base =
        NativeSave::fresh_base(StateLayout::Version300, "T", WolfEncoding::ShiftJis, None).unwrap();
    assert_eq!(base.header.version_magic, 0xA0);
}

#[test]
fn the_v220_and_v305_to_v3651_magics_round_trip_under_their_layouts() {
    // v2.20 writes 0x7F (the v2 layout); v3.05 to v3.651 write 0x8A to 0x9C
    // (the 0x9E layout, without the fields of the later builds).
    for (magic, layout) in [
        (0x7F, StateLayout::Version200),
        (0x8A, StateLayout::Version224),
        (0x8B, StateLayout::Version224),
        (0x8F, StateLayout::Version224),
        (0x90, StateLayout::Version224),
        (0x91, StateLayout::Version224),
        (0x92, StateLayout::Version224),
        (0x99, StateLayout::Version224),
        (0x9C, StateLayout::Version224),
    ] {
        assert_eq!(StateLayout::from_magic(magic), Some(layout), "{magic:#x}");
        let base = NativeSave::fresh_base(layout, "T", WolfEncoding::ShiftJis, None)
            .unwrap()
            .with_version_magic(magic);
        let reread = NativeSave::parse(&base.to_bytes()).unwrap();
        assert_eq!(reread.header.version_magic, magic, "{magic:#x}");
        assert_eq!(reread.state(), base.state(), "{magic:#x}");
        let stream = reread.native_stream().unwrap();
        assert_eq!(stream.version_magic, magic, "{magic:#x}");
        assert_eq!(stream.write(), reread.state(), "{magic:#x}");
        assert!(reread.native_state().is_ok(), "{magic:#x}");
    }
}

/// A row of [`V305_TO_V3651_FIELDS`]: the version magic, then the fields in the order it gives.
type V305Fields = (
    u16,
    bool,
    bool,
    usize,
    usize,
    usize,
    usize,
    bool,
    bool,
    usize,
    bool,
    bool,
);

/// What the v3.05 to v3.651 builds write of the `0x9E` layout, by version magic: whether the header
/// maps (and with them, from the same `0x93`, the map record's layer count word, the record
/// list and a character's integer maps and string keys) and the keyed table are written, the lengths of a
/// character's runs, whether the string sets and the
/// string pairs (with the vector) are written, the run's length, whether
/// a character holds its kind, and whether the system block holds the runs
/// (from `0x8D`; every row past it also reaches `0x8E`). No row reaches `0x9E`, the getters'.
/// Before `0x93` (the `maps` column) the background-sound tables are one uncounted entry each and
/// the music has three level words.
const V305_TO_V3651_FIELDS: [V305Fields; 8] = [
    (
        0x8A, false, false, 34, 13, 0, 0, false, false, 0, false, false,
    ),
    (
        0x8B, false, false, 34, 17, 0, 0, false, false, 0, false, false,
    ),
    (
        0x8F, false, false, 34, 21, 0, 0, false, false, 0, false, true,
    ),
    (
        0x90, false, false, 34, 21, 0, 0, false, false, 0, false, true,
    ),
    (
        0x91, false, false, 34, 21, 0, 0, false, false, 0, false, true,
    ),
    (
        0x92, false, false, 34, 21, 0, 0, true, false, 0, false, true,
    ),
    (0x99, true, true, 34, 21, 4, 4, true, true, 12, true, true),
    (0x9C, true, true, 34, 21, 4, 4, true, true, 12, true, true),
];

#[test]
fn a_v305_to_v3651_stream_leaves_out_the_fields_of_the_later_builds() {
    use crate::native_stream::{NativeStream, SystemPart};
    let full = NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    let full_len = full.write().len();
    let system_run = |stream: &NativeStream, name: &str| {
        stream.system.parts.iter().find_map(|part| match part {
            SystemPart::Raw(raw) if raw.name == name => Some(raw.bytes.len()),
            _ => None,
        })
    };
    let full_run = |name| system_run(&full, name).unwrap();
    // The 0x9E fresh stream: empty header maps (two counts), an empty keyed table (one count),
    // and six characters whose trailing flag block is 33 bytes.
    let characters = 1 + full.hero_block.followers.len();
    for (magic, maps, keyed, a8, w144, w78, w11c, sets, pairs, global, kind, perm) in
        V305_TO_V3651_FIELDS
    {
        let stream = full.clone().with_version_magic(magic);
        assert_eq!(stream.version_magic, magic, "{magic:#x}");
        let bytes = stream.write();
        // Read back under the magic, the stream is the same and writes the same bytes.
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        assert_eq!(reread, stream, "{magic:#x}");
        assert_eq!(reread.write(), bytes, "{magic:#x}");
        // Under the 0x9E magic's own fields it does not read.
        assert!(
            NativeStream::parse(&bytes, StateLayout::Version224).is_err(),
            "{magic:#x}"
        );
        let hero = &stream.hero_block.hero;
        assert_eq!(hero.raw_a8_words.bytes.len(), a8, "{magic:#x}");
        assert_eq!(hero.raw_144_50.bytes.len(), w144, "{magic:#x}");
        assert_eq!(hero.raw_78.bytes.len(), w78, "{magic:#x}");
        assert_eq!(hero.raw_11c.bytes.len(), w11c, "{magic:#x}");
        // No tested magic reaches 0x9D, the trailing flag's.
        assert!(hero.raw_flag_d8.bytes.is_empty(), "{magic:#x}");
        assert_eq!(
            system_run(&stream, "+0x9bc string sets").is_some(),
            sets,
            "{magic:#x}"
        );
        assert_eq!(
            system_run(&stream, "string pairs").is_some(),
            pairs,
            "{magic:#x}"
        );
        assert_eq!(
            system_run(&stream, "+0xda0 vector").is_some(),
            pairs,
            "{magic:#x}"
        );
        assert_eq!(
            system_run(&stream, "+0xd9c global +0x984").unwrap_or(0),
            global,
            "{magic:#x}"
        );
        // The bytes the build leaves out, run by run.
        assert!(hero.raw_getters.bytes.is_empty(), "{magic:#x}");
        assert_eq!(hero.maps_1a4.bytes.is_empty(), !maps, "{magic:#x}");
        // The getters (8), the trailing flag block (33), and before 0x93 the integer maps (20)
        // and the key of the one string a fresh character holds (4), before 0x96 the kind.
        let per_character = (34 - a8)
            + (21 - w144)
            + (4 - w78)
            + (4 - w11c)
            + 8
            + 33
            + if maps { 0 } else { 20 + 4 }
            + if kind { 0 } else { 4 };
        let mut dropped = characters * per_character + (12 - global);
        if !maps {
            // The two header-map counts, the map record's layer count and the record list's
            // count.
            dropped += 8 + 4 + 4;
            assert_eq!(
                stream.map.size.2, 3,
                "{magic:#x}: three layers without the word"
            );
        }
        if !keyed {
            dropped += 4;
        }
        if !maps {
            // One number word, three level words, and channel 0's name and three words.
            let channel0 = full
                .system
                .bgs_channels()
                .into_iter()
                .find(|channel| channel.channel == 0)
                .map_or(1, |channel| channel.file.0.len());
            dropped += full_run("+0x8e4 records (key, value)") - 4;
            dropped += 4;
            dropped += full_run("+0x8e4 records (key, str16, 4 words)") - (2 + channel0 + 3 * 4);
        }
        if !perm {
            dropped += 14 + 0x100 + 2 + 4;
        }
        if !sets {
            dropped += full_run("+0x9bc string sets");
        }
        if !pairs {
            dropped += full_run("string pairs") + full_run("+0xda0 vector");
        }
        assert_eq!(bytes.len(), full_len - dropped, "{magic:#x}");
    }
}

#[test]
fn a_map_record_holds_its_layer_count_from_0x93_and_three_layers_before() {
    use crate::native_stream::NativeStream;
    // Game.exe's reader presets three layers and reads the count word only past 0x92: a
    // v3.346 save (0x91) goes from the height straight to the tiles.
    let mut stream =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    stream.map.id = 7;
    stream.map.size = (2, 1, 3);
    stream.map.tiles = vec![11, 12, 21, 22, 31, 32];
    stream.map.tiles_from_map_file = false;
    let words = |bytes: &[u8], from: usize, n: usize| -> Vec<i32> {
        bytes[from..from + 4 * n]
            .chunks(4)
            .map(|w| i32::from_le_bytes(w.try_into().unwrap()))
            .collect()
    };
    for (magic, map_at, head) in [
        (0x91, 0, vec![7, 0, 0, 2, 1, 11]),
        (0x93, 8, vec![7, 0, 0, 2, 1, 3, 11]),
    ] {
        let bytes = stream.clone().with_version_magic(magic).write();
        assert_eq!(words(&bytes, map_at, head.len()), head, "{magic:#x}");
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        assert_eq!(reread.map.size, (2, 1, 3), "{magic:#x}");
        assert_eq!(reread.map.tiles, stream.map.tiles, "{magic:#x}");
        assert_eq!(reread.write(), bytes, "{magic:#x}");
    }
}

/// A fresh `0x9E` stream whose hero is a kind 1 character (six interpreter words), stamped with
/// `magic` without converting it, written and read back under that magic.
fn hero_written_under(magic: u16) -> (Vec<u8>, crate::native_stream::NativeStream) {
    use crate::native_stream::NativeStream;
    let mut stream =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    stream.hero_block.hero.kind = 1;
    stream.hero_block.hero.raw_interpreter.bytes = (1..=24).collect();
    stream.version_magic = magic;
    let bytes = stream.write();
    let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
    (bytes, reread)
}

#[test]
fn a_character_holds_its_kind_from_0x96() {
    // Game.exe's character reader reads the kind (and, for kind 1, six interpreter words) only
    // past 0x95: a 0x95 character has neither, and reads back as kind 0.
    let (old_bytes, old) = hero_written_under(0x95);
    let (new_bytes, new) = hero_written_under(0x96);
    assert_eq!((old.hero_block.hero.kind, new.hero_block.hero.kind), (0, 1));
    assert!(old.hero_block.hero.raw_interpreter.bytes.is_empty());
    assert_eq!(
        new.hero_block.hero.raw_interpreter.bytes,
        (1..=24).collect::<Vec<u8>>()
    );
    // A kind word for the hero and each follower, and the hero's six interpreter words.
    let characters = 1 + new.hero_block.followers.len();
    assert_eq!(new_bytes.len() - old_bytes.len(), 4 * characters + 24);
    assert_eq!(new.write(), new_bytes);
    assert_eq!(old.write(), old_bytes);
}

#[test]
fn a_character_keys_its_strings_and_holds_int_maps_from_0x93() {
    use crate::native_stream::NativeStream;
    // From 0x93 each string of a character's table has a 4-byte key and the four integer maps
    // follow the run; before, the strings are bare and there are no maps. A fresh
    // character's one string (key 0, the empty graphic name) loses its key at 0x92.
    let fresh = NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    let keyed = fresh.hero_block.hero.strings_08.bytes.clone();
    let old = fresh.clone().with_version_magic(0x92);
    let hero = &old.hero_block.hero;
    assert_eq!(hero.strings_08.bytes.len(), keyed.len() - 4);
    assert_eq!(hero.strings_08.bytes[..2], keyed[..2], "the count stays");
    assert_eq!(
        hero.strings_08.bytes[2..],
        keyed[6..],
        "the string stays, its key goes"
    );
    assert!(hero.maps_1a4.bytes.is_empty());
    let bytes = old.write();
    let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, 0x92).unwrap();
    assert_eq!(reread.write(), bytes);
    // Stamped 0x93, the fresh characters keep their keys and write their maps (the leading 4
    // and four empty maps).
    let mut new = fresh;
    new.version_magic = 0x93;
    let bytes = new.write();
    let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, 0x93).unwrap();
    assert_eq!(reread.hero_block.hero.strings_08.bytes, keyed);
    assert_eq!(
        reread.hero_block.hero.maps_1a4.bytes[..4],
        4_i32.to_le_bytes()
    );
    assert_eq!(reread.hero_block.hero.maps_1a4.bytes.len(), 20);
}

#[test]
fn a_stream_holds_its_record_list_from_0x93() {
    use crate::native_stream::{ListEntry, NativeStream, RawText};
    // Game.exe reads the record list (the screen-mask history) only past 0x92: in a v3.346
    // save (0x91) the `0x6f` marker follows the picture records directly.
    let mut stream =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    stream.list = vec![ListEntry {
        name: RawText::from_text("Picture/Mask.png", WolfEncoding::ShiftJis),
        words: [190, 250, 1],
    }];
    // No database: the marker, the type count, the closing zero and the container's trailer.
    let end: &[u8] = &[0x6f, 0, 0, 0, 0, 0, 0x19];
    // Before the marker: the pair and picture counts (both 0), or the entry's three words.
    let counts = vec![0_u8; 6];
    let words: Vec<u8> = [190_i32, 250, 1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    for (magic, kept, before) in [(0x92, 0, counts), (0x99, 1, words)] {
        let stamped = stream.clone().with_version_magic(magic);
        assert_eq!(stamped.version_magic, magic, "{magic:#x}");
        assert_eq!(stamped.list.len(), kept, "{magic:#x}");
        let bytes = stamped.write();
        let head = bytes
            .strip_suffix(end)
            .expect("the marker and the empty database");
        assert!(head.ends_with(&before), "{magic:#x}");
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        assert_eq!(reread, stamped, "{magic:#x}");
        assert_eq!(reread.write(), bytes, "{magic:#x}");
    }
    // `0x93` itself, which no layout lists (so the stream is stamped, not converted).
    stream.version_magic = 0x93;
    let bytes = stream.write();
    let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, 0x93).unwrap();
    assert_eq!(reread.list, stream.list);
    assert_eq!(reread.write(), bytes);
}

#[test]
fn a_system_block_counts_its_sound_tables_and_holds_the_bgm_pan_from_0x93() {
    use crate::native_stream::{BgsChannelState, NativeStream, RawText};
    // Before 0x93 Game.exe's system reader takes channel 0's number as one word, the music's
    // levels as three words (no pan), and channel 0's sound as one uncounted (name, three
    // words) entry; from 0x93 both tables are counted keyed lists and the pan follows.
    let mut stream =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    let rain = BgsChannelState {
        channel: 0,
        file: RawText::from_text("BGS/rain.ogg", WolfEncoding::ShiftJis),
        number: 3,
        volume: 80,
        pitch: 120,
        pan: 5,
        extra: 7,
    };
    stream.system.set_bgs_channels(std::slice::from_ref(&rain));
    for (magic, pan) in [(0x92, 0), (0x93, 5)] {
        let mut stamped = stream.clone();
        if magic == 0x92 {
            stamped = stamped.with_version_magic(magic);
        } else {
            stamped.version_magic = magic;
        }
        let bytes = stamped.write();
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        assert_eq!(
            reread.system.bgs_channels(),
            [BgsChannelState {
                pan,
                ..rain.clone()
            }],
            "{magic:#x}"
        );
        assert_eq!(reread.write(), bytes, "{magic:#x}");
    }
}

/// A picture with every run at its `0x9E` length, z order `z`.
fn full_picture(z: i32) -> crate::native_stream::Picture {
    use crate::native_stream::{Picture, Raw, RawText};
    let raw = |name, len| Raw {
        name,
        bytes: vec![0; len],
        text: false,
    };
    Picture {
        id: 1,
        raw_310_311_300: raw("+0x310 +0x311 +0x300", 4),
        is_text: 0,
        is_window: 0,
        text: RawText(b"Picture/A.png\0".to_vec()),
        position: [1, 2, 3, 4],
        window_size: (0, 0),
        pattern: 0,
        opacity: 255,
        opacity_start: 255,
        word_1f8: 0,
        frames_remaining: -1,
        duration: 0,
        zoom: [100; 4],
        angle: 0,
        angle_start: 0,
        raw_240_effects: raw("+0x240 … +0x254, colors, command 290 state", 4 * 24),
        raw_2fe_2ff: raw("+0x2fe +0x2ff", 2),
        transform: 0,
        corners: [0; 16],
        raw_effects_50: raw("+0x3f8 … +0x4d4 effect and shape words", 4 * 50),
        raw_4e0: raw("+0x4e0 vector of vectors", 4),
        raw_52c_548: raw("+0x52c +0x530 +0x538 +0x53c +0x540 +0x544 +0x548", 4 * 7),
        z_order: z,
        raw_564: raw("+0x564", 4),
        raw_flag_37c: raw("trailing flag +0x37c …", 1),
        raw_7d_rest: raw("0x7D picture, after the text", 0),
    }
}

#[test]
fn a_v305_to_v3651_picture_and_event_leave_out_the_fields_of_the_later_builds() {
    use crate::native_stream::{EventTail, MapEvent, NativeStream, RawText};
    let mut full =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    let mut event = full.hero_block.hero.clone();
    event.id = 1;
    full.map.events = vec![MapEvent {
        character: event,
        tail: Some(EventTail {
            flag: 1,
            name: RawText(b"E\0".to_vec()),
        }),
    }];
    full.pictures = vec![full_picture(5)];
    // The full stream reads back as it is.
    let bytes = full.write();
    assert_eq!(
        NativeStream::parse(&bytes, StateLayout::Version224).unwrap(),
        full
    );
    // (magic, z order kept, length, length, event tail kept)
    for (magic, z, w564, effects, tail) in [
        (0x8A, false, 0, 96, false),
        (0x8B, false, 0, 96, false),
        (0x8C, false, 0, 96, false),
        (0x8F, true, 0, 96, false),
        (0x90, true, 0, 96, false),
        (0x91, true, 4, 96, false),
        (0x92, true, 4, 96, false),
        (0x99, true, 4, 96, false),
        (0x9C, true, 4, 96, true),
    ] {
        let mut stream = full.clone().with_version_magic(magic);
        if magic < 0x9A {
            // These builds keep no start position: it reads back as the target.
            stream.pictures[0].position = [1, 2, 1, 2];
        }
        let bytes = stream.write();
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        assert_eq!(reread, stream, "{magic:#x}");
        assert_eq!(reread.write(), bytes, "{magic:#x}");
        let picture = &reread.pictures[0];
        assert_eq!(picture.z_order, if z { 5 } else { 0 }, "{magic:#x}");
        assert_eq!(picture.raw_564.bytes.len(), w564, "{magic:#x}");
        assert_eq!(picture.raw_240_effects.bytes.len(), effects, "{magic:#x}");
        // The trailing flag is the 0x9D builds'.
        assert!(picture.raw_flag_37c.bytes.is_empty(), "{magic:#x}");
        assert_eq!(reread.map.events[0].tail.is_some(), tail, "{magic:#x}");
        assert_eq!(reread.map.events[0].character.id, 1, "{magic:#x}");
    }
}

/// A picture whose every start field differs from its target.
fn picture_with_starts() -> crate::native_stream::Picture {
    let mut picture = full_picture(5);
    picture.position = [10, 20, 30, 40];
    picture.opacity = 200;
    picture.opacity_start = 100;
    picture.zoom = [150, 160, 50, 60];
    picture.angle = 900;
    picture.angle_start = 450;
    picture.corners = core::array::from_fn(|i| i32::try_from(i).unwrap() + 1);
    picture
}

#[test]
fn a_picture_record_keeps_its_start_fields_from_0x9a_and_0x9b_on() {
    use crate::native_stream::NativeStream;
    let mut base =
        NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    base.pictures.clear();
    let text = 14; // `u16` length is in the 423
    // (magic, record bytes past 423 + text, start place kept, start look kept)
    for (magic, extra, place, look) in [
        (0x8C, 0, false, false),
        (0x99, 8, false, false),
        (0x9A, 8 + 40, true, false),
        (0x9C, 8 + 56, true, true),
    ] {
        let empty = base.clone().with_version_magic(magic).write();
        let mut stream = base.clone().with_version_magic(magic);
        stream.pictures = vec![picture_with_starts()];
        let bytes = stream.write();
        assert_eq!(bytes.len() - empty.len(), 423 + text + extra, "{magic:#x}");
        let reread = NativeStream::parse_magic(&bytes, StateLayout::Version224, magic).unwrap();
        let picture = &reread.pictures[0];
        // Every target is kept; an absent start reads as its target.
        assert_eq!(
            picture.position,
            if place {
                [10, 20, 30, 40]
            } else {
                [10, 20, 10, 20]
            },
            "{magic:#x}"
        );
        let corners: [i32; 16] = core::array::from_fn(|i| {
            let i = if place { i } else { i % 8 };
            i32::try_from(i).unwrap() + 1
        });
        assert_eq!(picture.corners, corners, "{magic:#x}");
        assert_eq!(
            (picture.opacity, picture.opacity_start),
            (200, if look { 100 } else { 200 }),
            "{magic:#x}"
        );
        assert_eq!(
            picture.zoom,
            if look {
                [150, 160, 50, 60]
            } else {
                [150, 160, 150, 160]
            },
            "{magic:#x}"
        );
        assert_eq!(
            (picture.angle, picture.angle_start),
            (900, if look { 450 } else { 900 }),
            "{magic:#x}"
        );
        // What a build keeps writes back byte for byte.
        assert_eq!(reread.write(), bytes, "{magic:#x}");
    }
}

#[test]
fn every_layout_is_written_by_a_game_dat_length_or_an_executable() {
    let mut magics: Vec<_> = NATIVE_MAGICS.iter().map(|&(_, magic)| magic).collect();
    magics.extend(
        (0..=999).filter_map(|minor| executable_save_magic(ExeVersion { major: 3, minor })),
    );
    for layout in [
        StateLayout::Version200,
        StateLayout::Version300Utf8,
        StateLayout::Version224,
        StateLayout::Version300,
    ] {
        assert!(magics.contains(&layout.version_magic()), "{layout:?}");
    }
    // The v2 game's `Game.dat` settings are 21 bytes long.
    assert!(NATIVE_MAGICS.contains(&(0x15, 0x7D)));
}

// ---- the 0x7D layout (the v2 game) ---------------------------------------

/// A `0x7D` character; `rich` adds a move route command and
/// a word in the vector.
fn v200_character(w: &mut W, c: &Spec) {
    w.i32(c.id);
    w.i32(c.half.0);
    w.i32(c.half.1);
    w.i32(c.height); // The record's next fields
    w.u8(u8::from(c.erased)); // The record's next fields
    w.i32(-1); // The record's next fields
    w.s16(c.graphic);
    w.i16(255); // The record's next fields
    w.i16(0); // The record's next fields
    w.i16(c.direction); // The record's next fields
    w.i16(1); // The record's next fields
    w.zeros(2); // The record's next fields
    route(w, usize::from(c.rich));
    route(w, 0);
    w.zeros(8);
    w.i16(c.route_index); // The record's next fields
    w.zeros(5);
    w.i32(i32::from(c.rich)); // vector
    if c.rich {
        w.i32(7);
    }
    w.zeros(2 + 4 * 4);
    w.i32(2); // The record's next fields
}

/// A `0x7D` stream: the map record and its events, the system record,
/// the variable store (no keyed table) and the party, then bytes the
/// decoder never reads.
fn v200_stream(hero: &Spec, followers: &[Spec]) -> Vec<u8> {
    v200_stream_of(&events(), hero, followers)
}

/// [`v200_stream`] with the map events `events`.
fn v200_stream_of(events: &[Spec], hero: &Spec, followers: &[Spec]) -> Vec<u8> {
    let mut w = W::default();
    w.i32(4);
    w.i32(16);
    w.i32(32);
    w.i32(2);
    w.i32(3);
    for tile in 0..2 * 3 * 3 {
        w.i32(100_000 + tile);
    }
    w.s32("MapChip/base.png");
    for i in 0..15 {
        w.s32(&format!("MapChip/auto{i}.png"));
    }
    w.i32(2);
    w.zeros(8);
    w.i32(i32::try_from(events.len()).unwrap());
    for event in events {
        v200_character(&mut w, event);
    }
    w.zeros(11 * 4);
    w.i32(1);
    w.i32(9);
    // The system record.
    w.zeros(183);
    w.i32(1);
    w.s32("x");
    w.i32(1);
    w.i32(-1);
    w.zeros(4 * 11 + 2);
    w.s16("");
    w.s16("window");
    w.zeros(16);
    w.s16("");
    w.zeros(12);
    w.s16("Fog/a.png");
    w.zeros(12);
    w.s16("");
    w.s16("");
    w.zeros(2);
    for _ in 0..3 {
        w.s16("");
    }
    w.zeros(12);
    // The variable store, which ends with the common strings.
    let mut store = W::default();
    variable_block(&mut store);
    store.0.truncate(store.0.len() - 4 - 4 - 1);
    w.0.extend_from_slice(&store.0);
    v200_character(&mut w, hero);
    w.i32(i32::try_from(followers.len()).unwrap());
    for follower in followers {
        v200_character(&mut w, follower);
    }
    // The rest of the party, then records 5 to 7.
    w.zeros(2);
    w.i32(0);
    w.zeros(16);
    w.0
}

fn v200_save(state: Vec<u8>) -> NativeSave {
    NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"Fixture Game\0".to_vec(),
            version_magic: 0x7D,
        },
        state,
        [1, 2, 3],
    )
}

fn v200_hero() -> Spec {
    Spec {
        rich: true,
        ..spec(-2, (16, 14), "CharaChip/Hero.png", 8)
    }
}

#[test]
fn a_v200_stream_decodes() {
    let followers = followers();
    let state = v200_save(v200_stream(&v200_hero(), &followers))
        .native_state()
        .unwrap();
    assert_eq!(state.layout, StateLayout::Version200);
    assert_eq!(
        (state.map.id, state.map.camera, state.map.size),
        (4, (16, 32), (2, 3, 3))
    );
    let tiles = state.tiles.unwrap();
    assert_eq!(tiles.size, (2, 3, 3));
    assert_eq!(tiles.ids, (100_000..100_018).collect::<Vec<_>>());
    let seen: Vec<_> = state
        .map
        .events
        .iter()
        .map(|e| (e.id, e.half_tile, e.graphic.as_str(), e.direction))
        .collect();
    assert_eq!(
        seen,
        [
            (0, (10, 12), "CharaChip/Door.png", 4),
            (1, (21, 33), "", 8),
            (5, (74, 3), "CharaChip/Npc.png", 6),
        ]
    );
    assert_eq!(
        (state.hero.id, state.hero.half_tile, state.hero.direction),
        (-2, (16, 14), 8)
    );
    assert_eq!(state.hero.graphic, "CharaChip/Hero.png");
    let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
    assert_eq!(ids, [-3, -4, -5, -6, -7]);
    assert_eq!(state.followers[2].half_tile, (28, 46));
}

#[test]
fn a_v200_stream_decodes_erased_flags_and_route_pointers() {
    let events = [
        spec(0, (10, 12), "", 2),
        Spec {
            erased: true,
            ..spec(1, (11, 12), "", 2)
        },
        Spec {
            route_index: 1,
            ..spec(2, (12, 12), "", 2)
        },
        // A negative pointer reads as the start of the route.
        Spec {
            route_index: -1,
            ..spec(3, (13, 12), "", 2)
        },
        Spec {
            erased: true,
            route_index: 3,
            ..spec(4, (14, 12), "", 2)
        },
    ];
    let state = v200_save(v200_stream_of(&events, &v200_hero(), &followers()))
        .native_state()
        .unwrap();
    let erased: Vec<_> = state
        .map
        .events
        .iter()
        .filter(|e| e.erased)
        .map(|e| e.id)
        .collect();
    assert_eq!(erased, [1, 4]);
    let routes: Vec<_> = state.map.events.iter().map(|e| e.route_index).collect();
    assert_eq!(routes, [0, 0, 1, 0, 3]);
    assert!(!state.hero.erased);
    assert_eq!(state.hero.route_index, 0);
}

#[test]
fn every_truncation_of_a_v200_stream_is_an_error() {
    let stream = v200_stream(&v200_hero(), &followers());
    let needed = (0..=stream.len())
        .find(|&n| v200_save(stream[..n].to_vec()).native_state().is_ok())
        .unwrap();
    // The decoder stops after the followers.
    assert_eq!(needed, stream.len() - 2 - 4 - 16);
    for n in 0..needed {
        assert_eq!(
            v200_save(stream[..n].to_vec()).native_state(),
            Err(StateError::Truncated),
            "cut at {n}"
        );
    }
}

#[test]
fn a_v200_party_out_of_order_is_malformed() {
    let followers = followers();
    let not_the_hero = spec(-3, (16, 14), "", 8);
    assert_eq!(
        v200_save(v200_stream(&not_the_hero, &followers)).native_state(),
        Err(StateError::Malformed)
    );
    let swapped = [spec(-4, (0, 0), "", 2), spec(-3, (0, 0), "", 2)];
    assert_eq!(
        v200_save(v200_stream(&v200_hero(), &swapped)).native_state(),
        Err(StateError::Malformed)
    );
    // A later layout's stream does not read as the v2 game's by luck.
    assert!(v200_save(sample_stream()).native_state().is_err());
}

fn sample_stream() -> Vec<u8> {
    let events = events();
    let followers = followers();
    build(&Stream {
        layout: StateLayout::Version300,
        map_id: 1,
        camera: (0, 0),
        size: (2, 2, 1),
        events: &events,
        bgm: "",
        hero: &spec(-2, (4, 4), "", 2),
        followers: &followers,
    })
}

fn v3_save(state: Vec<u8>) -> NativeSave {
    NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: 0xA0,
        },
        state,
        [1, 2, 3],
    )
}

#[test]
fn every_truncation_is_an_error_not_a_panic() {
    let stream = sample_stream();
    assert!(v3_save(stream.clone()).native_state().is_ok());
    // The decoder stops after the followers, so cutting the unread tail
    // changes nothing; every shorter stream must fail cleanly.
    let needed = (0..=stream.len())
        .find(|&n| v3_save(stream[..n].to_vec()).native_state().is_ok())
        .unwrap();
    assert!(needed > stream.len() - 40);
    for n in 0..needed {
        assert_eq!(
            v3_save(stream[..n].to_vec()).native_state(),
            Err(StateError::Truncated),
            "cut at {n}"
        );
    }
}

#[test]
fn hostile_counts_and_sizes_fail_without_allocating() {
    // An event count far past the stream.
    let mut huge_events = sample_stream();
    // The map record follows the header maps: id, camera, size, tiles
    // (2x2x1), chip names, tag table, event count.
    let at = events_count_offset(&huge_events);
    huge_events[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(v3_save(huge_events).native_state().is_err());

    // A map whose tile area overflows.
    let mut huge_map = sample_stream();
    huge_map[HEADER_MAPS + 12..HEADER_MAPS + 24]
        .copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x7F].repeat(3));
    assert!(v3_save(huge_map).native_state().is_err());

    // Negative size.
    let mut negative = sample_stream();
    negative[HEADER_MAPS + 12..HEADER_MAPS + 16].copy_from_slice(&(-1i32).to_le_bytes());
    assert_eq!(v3_save(negative).native_state(), Err(StateError::Malformed));

    // Random garbage of every profile's magic.
    for magic in [0x9B, 0x9E, 0xA0] {
        let junk: Vec<u8> = (0..4096u32)
            .map(|i| u8::try_from(i.wrapping_mul(2_654_435_761) >> 24).unwrap())
            .collect();
        let mut save = v3_save(junk);
        save.header.version_magic = magic;
        assert!(save.native_state().is_err());
    }
    assert!(v3_save(Vec::new()).native_state().is_err());
}

/// The bytes of the two header maps `build` writes: a 20-byte entry in
/// the first, a 21-byte one in the second (a name and no key).
const HEADER_MAPS: usize = 20 + 21;

/// The offset of the map event count in a stream `sample_stream` built.
fn events_count_offset(stream: &[u8]) -> usize {
    let names: usize = 4
        + "MapChip/base.png".len()
        + 1
        + (0..31)
            .map(|i| 4 + format!("MapChip/auto{i}.png").len() + 1)
            .sum::<usize>();
    // Id, camera and size (24 bytes), 4 tiles, the names, the tag table.
    let at = HEADER_MAPS + 24 + 16 + names + 4 + 12;
    assert_eq!(
        i32::from_le_bytes(stream[at - 16..at - 12].try_into().unwrap()),
        3
    );
    at
}

#[test]
fn a_wrong_hero_id_means_the_walk_went_astray() {
    let events = events();
    let followers = followers();
    let bytes = build(&Stream {
        layout: StateLayout::Version300,
        map_id: 1,
        camera: (0, 0),
        size: (2, 2, 1),
        events: &events,
        bgm: "",
        hero: &spec(-9, (4, 4), "", 2),
        followers: &followers,
    });
    assert_eq!(v3_save(bytes).native_state(), Err(StateError::Malformed));
}

#[test]
fn the_wrong_layout_does_not_decode_by_luck() {
    // A 0xA0 stream read as 0x9B has no extended characters.
    let mut save = v3_save(sample_stream());
    save.header.version_magic = 0x9B;
    assert!(save.native_state().is_err());
}

fn native_character(
    id: i32,
    half_tile: (i32, i32),
    graphic: &str,
    direction: i16,
) -> NativeCharacter {
    NativeCharacter {
        id,
        half_tile,
        graphic: graphic.to_owned(),
        direction,
        erased: false,
        height: 0,
        kind: 0,
        route_index: 0,
        opacity: u8::MAX,
        move_speed: 3,
        forced_route: None,
        masked: false,
        tile: -1,
        attachments: Vec::new(),
    }
}

fn state(map_id: i32) -> NativeState {
    NativeState {
        layout: StateLayout::Version224,
        map: NativeMapState {
            id: map_id,
            camera: (0, 0),
            size: (40, 30, 3),
            events: vec![
                native_character(3, (21, 33), "CharaChip/Npc.png", 8),
                native_character(0, (10, 12), "", 4),
            ],
        },
        bgm: "BGM/Town.mid".to_owned(),
        bgm_volume: 80,
        bgm_pitch: 120,
        bgm_pan: -30,
        bgs: std::collections::BTreeMap::new(),
        play_seconds: Some(79),
        play_frames: Some(3622),
        tiles: None,
        hero: native_character(-2, (31, 47), "CharaChip/Hero.png", 6),
        followers: vec![
            native_character(-3, (30, 46), "CharaChip/Friend.png", 6),
            native_character(-4, (30, 44), "", 6),
        ],
    }
}

#[test]
fn a_decoded_state_sets_the_map_the_hero_and_the_party() {
    let mut data = SaveData::default();
    data.apply_state(&state(12));
    assert_eq!(data.map_id, 12);
    // Half tiles halve to the tile the hero stands on; an odd one rounds
    // down.
    assert_eq!(data.position, (15, 23));
    assert_eq!(data.direction, 6);
    let sprites: Vec<_> = (0..PARTY_SLOTS).map(|i| data.party.sprite(i)).collect();
    assert_eq!(
        sprites,
        ["CharaChip/Hero.png", "CharaChip/Friend.png", "", "", "", ""]
    );
}

#[test]
fn a_decoded_state_gives_the_opacity_the_hero_was_saved_with() {
    let mut data = SaveData::default();
    assert_eq!(data.hero_opacity, None, "an engine save says nothing");
    data.apply_state(&state(12));
    assert_eq!(data.hero_opacity, Some(u8::MAX));
    let mut hidden = state(12);
    hidden.hero.opacity = 0;
    data.apply_state(&hidden);
    assert_eq!(data.hero_opacity, Some(0));
}

#[test]
fn a_decoded_state_keeps_every_map_event_by_id_in_half_tiles() {
    let mut data = SaveData::default();
    data.apply_state(&state(12));
    assert_eq!(
        data.events,
        [
            SavedEvent {
                id: 3,
                position: (21, 33),
                graphic: "CharaChip/Npc.png".to_owned(),
                direction: 8,
                erased: false,
                live: None,
                route_index: Some(0),
                move_speed: Some(3),
                height: 0,
                tile: Some(-1),
                forced_route: None,
            },
            SavedEvent {
                id: 0,
                position: (10, 12),
                graphic: String::new(),
                direction: 4,
                erased: false,
                live: None,
                route_index: Some(0),
                move_speed: Some(3),
                height: 0,
                tile: Some(-1),
                forced_route: None,
            },
        ]
    );
}

#[test]
fn a_decoded_state_keeps_the_height_of_the_hero_and_each_event() {
    let mut data = SaveData::default();
    assert_eq!(data.hero_height, None, "an engine save says nothing");
    let mut raised = state(12);
    raised.hero.height = 24;
    raised.map.events[0].height = -5;
    data.apply_state(&raised);
    assert_eq!(data.hero_height, Some(24));
    let heights: Vec<_> = data.events.iter().map(|e| e.height).collect();
    assert_eq!(heights, [-5, 0]);
}

// ---- character height (in the 0x7D layout) ------------------

/// Two events, a hero and five followers, each at its own height.
fn raised_characters() -> ([Spec; 2], Spec, Vec<Spec>) {
    let events = [
        Spec {
            height: -5,
            ..spec(1, (11, 12), "", 2)
        },
        Spec {
            height: 70_000,
            erased: true,
            ..spec(2, (12, 12), "", 2)
        },
    ];
    let hero = Spec {
        height: 24,
        ..spec(-2, (16, 14), "CharaChip/Hero.png", 8)
    };
    let mut followers = followers();
    followers[0].height = 3;
    (events, hero, followers)
}

fn assert_raised(state: &NativeState) {
    assert_eq!(state.hero.height, 24, "{:?}", state.layout);
    let events: Vec<_> = state.map.events.iter().map(|e| e.height).collect();
    assert_eq!(events, [-5, 70_000], "{:?}", state.layout);
    let followers: Vec<_> = state.followers.iter().map(|f| f.height).collect();
    assert_eq!(followers, [3, 0, 0, 0, 0], "{:?}", state.layout);
}

#[test]
fn a_v200_stream_decodes_the_height_of_each_character() {
    let (events, hero, followers) = raised_characters();
    let state = v200_save(v200_stream_of(&events, &hero, &followers))
        .native_state()
        .unwrap();
    assert_eq!(state.layout, StateLayout::Version200);
    assert_raised(&state);
}

#[test]
fn a_v3_stream_decodes_the_height_of_each_character() {
    let (events, hero, followers) = raised_characters();
    for layout in [
        StateLayout::Version300Utf8,
        StateLayout::Version224,
        StateLayout::Version300,
    ] {
        let bytes = build(&Stream {
            layout,
            map_id: 12,
            camera: (0, 0),
            size: (2, 2, 1),
            events: &events,
            bgm: "",
            hero: &hero,
            followers: &followers,
        });
        let native = NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: layout.version_magic(),
            },
            bytes,
            [1, 2, 3],
        );
        let state = native.native_state().unwrap();
        assert_eq!(state.layout, layout);
        assert_raised(&state);
    }
}

/// Patches heights over a fresh stream of `layout` and checks the first four bytes of each run, the flag after them, and what a load of the written stream gives back.
/// Then does the same through a map rebuild.
fn check_height_round_trip(layout: StateLayout) {
    use crate::native_characters::EventRecord;
    use crate::native_stream::{EventTail, MapEvent, NativeStream, RawText};
    let encoding = WolfEncoding::ShiftJis;
    let mut base = NativeStream::fresh(layout, encoding, None).unwrap();
    let empty_map = base.clone();
    // The base holds another game's height, and an erased flag a patch leaves alone.
    base.hero_block.hero.raw_c0_ba.bytes = vec![9, 0, 0, 0, 1];
    let template = base.hero_block.hero.clone();
    base.map.events = [1, 2]
        .map(|id| {
            let mut character = template.clone();
            character.id = id;
            MapEvent {
                character,
                tail: layout.has_extended_characters().then(|| EventTail {
                    flag: 0,
                    name: RawText::default(),
                }),
            }
        })
        .into();
    let saved = |id, live: Option<i32>, height| SavedEvent {
        id,
        position: (2, 2),
        graphic: String::new(),
        direction: 2,
        erased: false,
        live: live.map(|height| LiveEvent {
            height,
            ..LiveEvent::of_page(None, None)
        }),
        route_index: None,
        move_speed: None,
        height,
        tile: None,
        forced_route: None,
    };
    // A fresh stream's map ID is the sentinel -1: give the base the game's map, so the first
    // patch writes over its characters instead of rebuilding them.
    base.map.id = 1;
    let data = SaveData {
        map_id: 1,
        // The engine's live value wins over the plain one.
        events: vec![saved(1, None, -5), saved(2, Some(70_000), 99)],
        hero_height: Some(24),
        ..SaveData::default()
    };
    let run = |height: i32, flag: u8| {
        let mut bytes = height.to_le_bytes().to_vec();
        bytes.push(flag);
        bytes
    };
    let reread = |stream: &NativeStream| NativeStream::parse(&stream.write(), layout).unwrap();
    let load = |stream: &NativeStream| {
        let native = NativeSave::new(
            SaveHeaderRecord {
                title_raw: b"T\0".to_vec(),
                version_magic: layout.version_magic(),
            },
            stream.write(),
            [1, 2, 3],
        );
        let mut loaded = SaveData::default();
        loaded.apply_state(&native.native_state().unwrap());
        loaded
    };

    let mut patched = base.clone();
    assert!(!patched.patch(&data, encoding).unwrap().rebuilt_map);
    let written = reread(&patched);
    assert_eq!(written.hero_block.hero.raw_c0_ba.bytes, run(24, 1));
    let events: Vec<_> = written
        .map
        .events
        .iter()
        .map(|e| e.character.raw_c0_ba.bytes.clone())
        .collect();
    assert_eq!(events, [run(-5, 1), run(70_000, 1)], "{layout:?}");
    let loaded = load(&patched);
    assert_eq!(loaded.hero_height, Some(24), "{layout:?}");
    let heights: Vec<_> = loaded.events.iter().map(|e| e.height).collect();
    assert_eq!(heights, [-5, 70_000], "{layout:?}");

    // A save that holds no hero height leaves the base's.
    let mut kept = base.clone();
    let silent = SaveData {
        hero_height: None,
        ..data.clone()
    };
    kept.patch(&silent, encoding).unwrap();
    assert_eq!(
        reread(&kept).hero_block.hero.raw_c0_ba.bytes,
        run(9, 1),
        "{layout:?}"
    );

    // A base without the events: the characters are built anew, with the same heights.
    let mut rebuilt = empty_map;
    let record = |id| EventRecord {
        id,
        name: String::new(),
        pages: Vec::new(),
    };
    let data = SaveData {
        tiles: Some(MapTiles {
            size: (0, 0, 0),
            ids: Vec::new(),
        }),
        tileset: Some(MapTileset {
            chip: String::new(),
            autotile_chips: vec![String::new(); rebuilt.map.autotile_chips.len()],
            passability: Vec::new(),
        }),
        event_pages: MapEventPages(std::sync::Arc::new(vec![record(1), record(2)])),
        ..data
    };
    assert!(rebuilt.patch(&data, encoding).unwrap().rebuilt_map);
    let heights: Vec<_> = load(&rebuilt).events.iter().map(|e| e.height).collect();
    assert_eq!(heights, [-5, 70_000], "{layout:?}");
}

#[test]
fn a_v200_save_round_trips_the_character_heights() {
    check_height_round_trip(StateLayout::Version200);
}

#[test]
fn a_v3_save_round_trips_the_character_heights() {
    for layout in [
        StateLayout::Version300Utf8,
        StateLayout::Version224,
        StateLayout::Version300,
    ] {
        check_height_round_trip(layout);
    }
}

#[test]
fn a_decoded_state_keeps_the_route_pointer_of_each_event() {
    let mut state = state(12);
    state.map.events[0].route_index = 4;
    let mut data = SaveData::default();
    data.apply_state(&state);
    let routes: Vec<_> = data.events.iter().map(|e| e.route_index).collect();
    assert_eq!(routes, [Some(4), Some(0)]);
}

#[test]
fn a_decoded_state_keeps_the_music_playing_and_its_levels() {
    let mut data = SaveData::default();
    data.apply_state(&state(12));
    assert_eq!(data.bgm_file, "BGM/Town.mid");
    assert_eq!(
        data.bgm_levels,
        Some(BgmLevels {
            volume: 80,
            pitch: 120,
            pan: -30
        })
    );
}

#[test]
fn a_decoded_state_keeps_the_erased_flag_of_kind_0_events_only() {
    // The original survives a load for a kind-0 character; a kind-1 event is set up again,
    // which clears it.
    let mut state = state(12);
    let flagged = |id, kind| NativeCharacter {
        erased: true,
        kind,
        ..native_character(id, (1, 1), "", 2)
    };
    state.map.events = vec![flagged(5, 0), flagged(6, 1)];
    state.map.events.push(native_character(7, (1, 1), "", 2));
    let mut data = SaveData::default();
    data.apply_state(&state);
    let erased: Vec<_> = data.events.iter().map(|e| (e.id, e.erased)).collect();
    assert_eq!(erased, [(5, true), (6, false), (7, false)]);
}

#[test]
fn a_state_restores_its_play_time_from_the_seconds_word() {
    // The original counts wall-clock seconds, not / 60 (79 s at 3622 frames).
    let mut data = SaveData::default();
    data.apply_state(&state(1));
    assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&79));
    let mut wrapped = state(1);
    wrapped.play_seconds = Some(-5);
    data.apply_state(&wrapped);
    assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&0));
    // A stream not read as far as its play time leaves the store's.
    data.variables.system.insert(SYSTEM_PLAY_TIME, 12);
    let mut unread = state(1);
    unread.play_seconds = None;
    data.apply_state(&unread);
    assert_eq!(data.variables.system.get(&SYSTEM_PLAY_TIME), Some(&12));
}

#[test]
fn a_state_takes_the_tiles_of_its_stream() {
    let mut data = SaveData::default();
    let mut with_tiles = state(1);
    with_tiles.tiles = Some(MapTiles {
        size: (1, 2, 1),
        ids: vec![7, 8],
    });
    data.apply_state(&with_tiles);
    assert_eq!(data.tiles, with_tiles.tiles);
    // A stream that takes its tiles from the map file leaves none.
    data.apply_state(&state(1));
    assert_eq!(data.tiles, None);
}

fn tiles(size: (u32, u32, u32), ids: Vec<i32>) -> MapTiles {
    MapTiles { size, ids }
}

#[test]
fn saved_tiles_replace_the_map_files_in_the_maps_own_order() {
    // 2 x 2, one layer. The stream runs column by column: (0,0) (0,1) (1,0) (1,1).
    let mut map = crate::test_support::map(2, 2, &[&[1, 2, 3, 4]]);
    tiles((2, 2, 1), vec![10, 30, 20, 40]).apply_to(&mut map);
    assert_eq!(map.tiles, [10, 20, 30, 40]);
    assert_eq!((map.width, map.height, map.layer_count), (2, 2, 1));
}

#[test]
fn a_saved_id_the_engine_cannot_hold_keeps_the_map_files_cell() {
    let mut map = crate::test_support::map(2, 1, &[&[5, 6], &[7, 8]]);
    tiles((2, 1, 2), vec![-1, 60, 70, -1]).apply_to(&mut map);
    assert_eq!(map.tiles, [5, 60, 70, 8]);
}

#[test]
fn the_saved_size_wins_over_the_map_files() {
    // The file is 2 x 1 with one layer; the save is 3 x 2 with two. The file's cells stay
    // where a saved id is negative; places the file has none for are empty.
    let mut map = crate::test_support::map(2, 1, &[&[5, 6]]);
    let saved = tiles(
        (3, 2, 2),
        // Layer 0: columns 0, 1, 2 (rows 0, 1); layer 1 the same.
        vec![-1, 1, -1, 2, -1, 3, 4, 5, 6, 7, 8, 9],
    );
    saved.apply_to(&mut map);
    assert_eq!((map.width, map.height, map.layer_count), (3, 2, 2));
    assert_eq!(
        map.tiles,
        // Layer 0 rows: [5 6 empty] [1 2 3]; layer 1 rows: [4 6 8] [5 7 9].
        [5, 6, NO_TILE, 1, 2, 3, 4, 6, 8, 5, 7, 9]
    );
}

#[test]
fn a_map_file_without_a_grid_has_empty_cells_where_a_saved_id_is_negative() {
    let mut map = crate::test_support::map(2, 1, &[]);
    map.width = 2;
    map.height = 1;
    map.layer_count = 1;
    tiles((2, 1, 1), vec![-1, 9]).apply_to(&mut map);
    assert_eq!(map.tiles, [NO_TILE, 9]);
}

#[test]
fn a_record_that_is_not_a_whole_grid_changes_nothing() {
    let mut map = crate::test_support::map(2, 1, &[&[5, 6]]);
    let before = map.clone();
    tiles((2, 2, 1), vec![1, 2, 3]).apply_to(&mut map);
    assert_eq!(map, before);
}

#[test]
fn a_state_without_a_map_leaves_the_save_as_it_was() {
    // Map id -1 is the stream's default: no map was ever entered.
    let mut data = SaveData::default();
    data.apply_state(&state(-1));
    assert_eq!(data, SaveData::default());
}

// ---- the tail: pictures and the changeable database (stage D2) ----------

/// A picture to write: the values a restore uses, the others zero.
struct Pic {
    id: i32,
    text: &'static str,
    is_text: bool,
    is_window: bool,
    window: (i32, i32),
    position: (i32, i32),
    pattern: i32,
    opacity: i32,
    zoom: (i32, i32),
    angle: i32,
    z_order: i32,
    corners: Option<[(i32, i32); 4]>,
    frames: i32,
    /// The start half of the position, when it is not the target's.
    start_position: Option<(i32, i32)>,
}

fn pic(id: i32, text: &'static str) -> Pic {
    Pic {
        id,
        text,
        is_text: false,
        is_window: false,
        window: (1, 1),
        position: (0, 0),
        pattern: 1,
        opacity: 255,
        zoom: (100, 100),
        angle: 0,
        z_order: 0,
        corners: None,
        frames: -1,
        start_position: None,
    }
}

fn picture(w: &mut W, layout: StateLayout, p: &Pic) {
    w.i32(p.id);
    w.zeros(2 + 2); // The record's next fields
    w.u8(u8::from(p.is_text));
    w.u8(u8::from(p.is_window));
    if layout == StateLayout::Version300 {
        w.s32(p.text);
    } else {
        w.s16(p.text);
    }
    let start = p.start_position.unwrap_or(p.position);
    for v in [p.position.0, p.position.1, start.0, start.1] {
        w.i32(v);
    }
    for v in [
        p.window.0, p.window.1, p.pattern, p.opacity, p.opacity, 0, p.frames, 1,
    ] {
        w.i32(v);
    }
    for v in [p.zoom.0, p.zoom.1, p.zoom.0, p.zoom.1] {
        w.i32(v);
    }
    w.i32(p.angle);
    w.i32(p.angle);
    w.zeros(6 * 4);
    w.i32(0x0064_6464);
    w.i32(0x0064_6464);
    w.zeros(8 * 4);
    w.zeros(8 * 4);
    w.zeros(2);
    w.u8(u8::from(p.corners.is_some()));
    let corners = p.corners.unwrap_or_default();
    for _ in 0..2 {
        for c in corners {
            w.i32(c.0);
        }
        for c in corners {
            w.i32(c.1);
        }
    }
    w.zeros(50 * 4);
    // A vector of two vectors, of one word and none.
    w.i32(2);
    w.i32(1);
    w.i32(9);
    w.i32(0);
    for v in [0, 0, 0, 0, 0, 0, 0, p.z_order, 1] {
        w.i32(v);
    }
    if layout != StateLayout::Version300Utf8 {
        // The flag, and the 13 words it announces.
        w.u8(1);
        w.zeros(13 * 4);
    }
}

/// One CDB type: its unknown word, its index infos and its rows (the
/// integer values, then the strings).
struct CdbType {
    unknown: i32,
    infos: Vec<i32>,
    rows: Vec<(Vec<i32>, Vec<&'static str>)>,
}

fn cdb_type(w: &mut W, t: &CdbType) {
    w.i32(-2);
    w.i32(t.unknown);
    w.i32(i32::try_from(t.infos.len()).unwrap());
    if t.unknown == 0x1D4C0 {
        w.s32("note");
    }
    for &info in &t.infos {
        w.i32(info);
    }
    w.i32(i32::try_from(t.rows.len()).unwrap());
    for (ints, strings) in &t.rows {
        for &v in ints {
            w.i32(v);
        }
        for s in strings {
            w.s32(s);
        }
    }
}

/// The party type and an actor type with a name, a level and a nested
/// string field.
fn cdb_types() -> Vec<CdbType> {
    vec![
        CdbType {
            unknown: 7,
            infos: vec![2000, 1000, 1001, 2001],
            rows: vec![
                (vec![5, 99], vec!["Wolfarl", "Guide"]),
                (vec![-1, 0], vec!["", "x"]),
            ],
        },
        CdbType {
            unknown: 0x1D4C0,
            infos: vec![1000, 1001, 1002],
            rows: vec![(vec![0, 12, -1], vec![])],
        },
    ]
}

/// The tail after the hero block: the picture section, the list, the
/// marker, the database and the closing bytes.
fn tail_bytes(layout: StateLayout, pictures: &[Pic], list: usize) -> Vec<u8> {
    let mut w = W::default();
    w.i16(i16::try_from(pictures.len()).unwrap());
    for p in pictures {
        picture(&mut w, layout, p);
    }
    w.i32(i32::try_from(list).unwrap());
    for _ in 0..list {
        w.s32("list entry");
        w.zeros(12);
    }
    w.u8(0x6f);
    let types = cdb_types();
    w.i32(i32::try_from(types.len()).unwrap());
    for t in &types {
        cdb_type(&mut w, t);
    }
    w.u8(0);
    w.u8(0x19);
    w.0
}

fn native_with_tail(layout: StateLayout, tail: &[u8]) -> NativeSave {
    let events = events();
    let followers = followers();
    let hero = spec(-2, (30, 46), "CharaChip/Hero.png", 2);
    let mut bytes = build(&Stream {
        layout,
        map_id: 12,
        camera: (352, 960),
        size: (2, 3, 2),
        events: &events,
        bgm: "",
        hero: &hero,
        followers: &followers,
    });
    // `build` ends with 16 bytes the decoder never reads.
    bytes.truncate(bytes.len() - 16);
    bytes.extend_from_slice(tail);
    let magic = match layout {
        StateLayout::Version200 => unreachable!("`build` writes the later layouts"),
        StateLayout::Version300Utf8 => 0x9B,
        StateLayout::Version224 => 0x9E,
        StateLayout::Version300 => 0xA0,
    };
    NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: magic,
        },
        bytes,
        [1, 2, 3],
    )
}

const LAYOUTS: [StateLayout; 3] = [
    StateLayout::Version300Utf8,
    StateLayout::Version224,
    StateLayout::Version300,
];

fn pictures_under_test() -> Vec<Pic> {
    vec![
        Pic {
            position: (12, -4),
            pattern: 3,
            opacity: 128,
            zoom: (50, 75),
            angle: 900,
            z_order: -7,
            ..pic(5000, "Picture/COM_Black.png")
        },
        Pic {
            is_text: true,
            ..pic(7, "Hello\\nworld")
        },
        Pic {
            is_window: true,
            window: (96, 32),
            ..pic(8, "SystemFile/WindowBase.png")
        },
        Pic {
            corners: Some([(1, 2), (30, 4), (5, 60), (70, 80)]),
            frames: 12,
            start_position: Some((3, 3)),
            ..pic(9, "Picture/Moving.png")
        },
    ]
}

#[test]
fn the_stream_writes_back_the_bytes_it_read_in_every_layout() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 2));
        let stream = native
            .native_stream()
            .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
        assert_eq!(stream.layout, layout);
        assert_eq!(stream.write(), native.state(), "{layout:?}");
        assert_eq!(stream.pictures.len(), 4);
        assert_eq!(stream.list.len(), 2);
        assert_eq!(stream.trailer, [0x19]);
    }
}

#[test]
fn a_typed_field_changes_only_its_own_bytes() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &[], 0));
        let mut stream = native.native_stream().expect("stream");
        stream.hero_block.hero.half_tile = (31, 47);
        stream.map.camera.0 += 4;
        let written = stream.write();
        assert_eq!(written.len(), native.state().len(), "{layout:?}");
        let changed = written
            .iter()
            .zip(native.state())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 3, "{layout:?}: two half tiles and one camera byte");
        let reread = NativeSave::new(native.header.clone(), written, native.keys)
            .native_state()
            .expect("state");
        assert_eq!(reread.hero.half_tile, (31, 47));
        assert_eq!(
            reread.map.camera.0,
            native.native_state().unwrap().map.camera.0 + 4
        );
    }
}

#[test]
fn the_hero_opacity_is_the_word_the_character_block_holds() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &[], 0));
        assert_eq!(
            native.native_state().expect("state").hero.opacity,
            u8::MAX,
            "{layout:?}: a fresh hero is opaque"
        );
        let mut stream = native.native_stream().expect("stream");
        stream.hero_block.hero.raw_48_4a.bytes[..2].copy_from_slice(&0i16.to_le_bytes());
        let hidden = NativeSave::new(native.header.clone(), stream.write(), native.keys)
            .native_state()
            .expect("state");
        assert_eq!(hidden.hero.opacity, 0, "{layout:?}");
        // A word past the byte range clamps to it.
        let mut stream = native.native_stream().expect("stream");
        stream.hero_block.hero.raw_48_4a.bytes[..2].copy_from_slice(&300i16.to_le_bytes());
        let clamped = NativeSave::new(native.header.clone(), stream.write(), native.keys)
            .native_state()
            .expect("state");
        assert_eq!(clamped.hero.opacity, u8::MAX, "{layout:?}: clamped");
    }
}

#[test]
fn a_stream_cut_anywhere_is_an_error_not_a_panic() {
    let native = native_with_tail(
        StateLayout::Version300,
        &tail_bytes(StateLayout::Version300, &pictures_under_test(), 1),
    );
    let full = native.state().to_vec();
    // The last byte is the container's `0x19`, after the closing zero.
    for len in 0..full.len() - 1 {
        let cut = NativeSave::new(native.header.clone(), full[..len].to_vec(), native.keys);
        assert!(cut.native_stream().is_err(), "cut at {len}");
    }
    let closed = NativeSave::new(
        native.header.clone(),
        full[..full.len() - 1].to_vec(),
        native.keys,
    );
    assert_eq!(closed.native_stream().expect("stream").trailer, []);
}

#[test]
fn the_tail_decodes_in_every_layout() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 2));
        let tail = native
            .native_tail()
            .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
        assert_eq!(tail.unread, 1, "{layout:?}");
        let [a, b, c, d] = &tail.pictures[..] else {
            panic!("{layout:?}: {} pictures", tail.pictures.len());
        };
        assert_eq!((a.id, a.text.as_str()), (5000, "Picture/COM_Black.png"));
        assert_eq!(a.position, (12, -4));
        assert_eq!(
            (a.pattern, a.opacity, a.zoom, a.angle),
            (3, 128, (50, 75), 900)
        );
        assert_eq!(a.z_order, -7);
        assert!(!a.is_moving() && !a.halves_differ && a.free_transform.is_none());
        assert!(b.is_text && !b.is_window);
        assert!(c.is_window && !c.is_text);
        assert_eq!(c.window_size, (96, 32));
        assert!(d.is_moving());
        assert!(d.halves_differ, "its position halves differ");
        assert_eq!(d.free_transform, Some([(1, 2), (30, 4), (5, 60), (70, 80)]));
        assert_eq!(tail.moving_pictures(), 1);
        assert_eq!(tail.cdb.len(), 2);
        let party = &tail.cdb[0];
        assert_eq!(party.index_infos, [2000, 1000, 1001, 2001]);
        assert_eq!(party.rows[0].int_values, [5, 99]);
        assert_eq!(party.rows[0].string_values[0].as_str(), "Wolfarl");
        assert_eq!(party.rows[1].int_values, [-1, 0]);
        assert_eq!(tail.cdb[1].rows[0].int_values, [0, 12, -1]);
    }
}

#[test]
fn a_picture_less_tail_is_empty_and_a_restored_picture_is_settled() {
    let native = native_with_tail(
        StateLayout::Version224,
        &tail_bytes(StateLayout::Version224, &[], 0),
    );
    assert!(native.native_tail().unwrap().pictures.is_empty());

    let native = native_with_tail(
        StateLayout::Version300,
        &tail_bytes(StateLayout::Version300, &pictures_under_test(), 0),
    );
    let tail = native.native_tail().unwrap();
    let restored: Vec<_> = tail.pictures.iter().map(NativePicture::restored).collect();
    assert_eq!(restored[0].look.x, 12);
    assert_eq!(restored[0].look.opacity, 128);
    assert_eq!(restored[0].pattern, 3);
    assert_eq!(restored[0].z_order, -7);
    assert_eq!(
        restored[0].source,
        PictureSource::File("Picture/COM_Black.png".into())
    );
    assert!(matches!(restored[1].source, PictureSource::Text(_)));
    assert_eq!(
        restored[2].source,
        PictureSource::Window {
            file: "SystemFile/WindowBase.png".into(),
            width: 96,
            height: 32
        }
    );
    // The moving picture is put at its target.
    assert_eq!(
        restored[3].look.free_transform,
        Some([(1, 2), (30, 4), (5, 60), (70, 80)])
    );
}

#[test]
fn every_truncation_of_the_tail_is_a_clean_error() {
    for layout in LAYOUTS {
        let tail = tail_bytes(layout, &pictures_under_test(), 1);
        let full = native_with_tail(layout, &tail);
        let stream = full.state().to_vec();
        let head = stream.len() - tail.len();
        let save = |n: usize| native_with_tail_state(layout, stream[..n].to_vec());
        // Without the container's last byte the section is still whole.
        assert_eq!(save(stream.len() - 1).native_tail().unwrap().unread, 0);
        for n in 0..stream.len() - 1 {
            assert_eq!(
                save(n).native_tail(),
                Err(StateError::Truncated),
                "{layout:?} cut at {n} (the tail starts at {head})"
            );
        }
    }
}

fn native_with_tail_state(layout: StateLayout, state: Vec<u8>) -> NativeSave {
    let mut native = native_with_tail(layout, &[]);
    native.state = state;
    native
}

/// `tail_bytes` with a few picture-less sections replaced.
fn hostile(layout: StateLayout, edit: impl FnOnce(&mut Vec<u8>)) -> Result<NativeTail, StateError> {
    let mut tail = tail_bytes(layout, &[], 0);
    edit(&mut tail);
    native_with_tail(layout, &tail).native_tail()
}

#[test]
fn hostile_tails_fail_without_allocating() {
    let layout = StateLayout::Version224;
    // The picture count is an i16: negative is not a count.
    assert_eq!(
        hostile(layout, |t| t[..2].copy_from_slice(&(-1i16).to_le_bytes())),
        Err(StateError::Malformed)
    );
    // 32767 pictures in a stream with none.
    assert_eq!(
        hostile(layout, |t| t[..2].copy_from_slice(&i16::MAX.to_le_bytes())),
        Err(StateError::Truncated)
    );
    // A list count far past the stream.
    assert_eq!(
        hostile(layout, |t| t[2..6].copy_from_slice(&i32::MAX.to_le_bytes())),
        Err(StateError::Truncated)
    );
    // The marker.
    assert_eq!(hostile(layout, |t| t[6] = 0x6e), Err(StateError::Malformed));
    // A type count far past the stream, and a negative one.
    for count in [i32::MAX, -1] {
        assert_eq!(
            hostile(layout, |t| t[7..11].copy_from_slice(&count.to_le_bytes())),
            Err(StateError::Truncated)
        );
    }
    // A type that is not announced by the separator.
    assert_eq!(
        hostile(layout, |t| t[11..15].copy_from_slice(&5i32.to_le_bytes())),
        Err(StateError::Malformed)
    );
    // The closing byte.
    assert_eq!(
        hostile(layout, |t| {
            let n = t.len();
            t[n - 2] = 1;
        }),
        Err(StateError::Malformed)
    );
}

#[test]
fn hostile_database_sizes_are_malformed() {
    let layout = StateLayout::Version300Utf8;
    let mut w = W::default();
    w.i16(0);
    w.i32(0);
    w.u8(0x6f);
    w.i32(1);
    w.i32(-2);
    w.i32(0);
    w.i32(1_000_000); // fields size
    let sized = native_with_tail(layout, &w.0).native_tail();
    assert_eq!(sized, Err(StateError::Malformed));

    let mut w = W::default();
    w.i16(0);
    w.i32(0);
    w.u8(0x6f);
    w.i32(1);
    w.i32(-2);
    w.i32(0);
    w.i32(0); // no fields
    w.i32(1_000_000); // rows
    assert_eq!(
        native_with_tail(layout, &w.0).native_tail(),
        Err(StateError::Malformed)
    );
}

#[test]
fn an_undecoded_build_has_no_tail() {
    let mut native = native_with_tail(
        StateLayout::Version224,
        &tail_bytes(StateLayout::Version224, &[], 0),
    );
    native.header.version_magic = 0xFE;
    assert_eq!(
        native.native_tail(),
        Err(StateError::UnsupportedVersion(0xFE))
    );
}

#[test]
fn a_cdb_cell_reads_by_type_row_and_field() {
    let native = native_with_tail(
        StateLayout::Version224,
        &tail_bytes(StateLayout::Version224, &[], 0),
    );
    let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
    // Field 1 of type 0 is its first number (slot 0), field 0 its first
    // string.
    assert_eq!(native.get_int(cell(0, 0, 1)), Some(5));
    assert_eq!(native.get_int(cell(0, 0, 2)), Some(99));
    assert_eq!(native.get_string(cell(0, 0, 0)).as_deref(), Some("Wolfarl"));
    assert_eq!(native.get_string(cell(0, 0, 3)).as_deref(), Some("Guide"));
    assert_eq!(native.get_int(cell(1, 0, 1)), Some(12));
    // Out of range, and the wrong kind, hold nothing.
    for var in [cell(2, 0, 0), cell(0, 2, 1), cell(0, 0, 4), cell(0, 0, 0)] {
        assert_eq!(native.get_int(var), None, "{var}");
    }
    assert_eq!(native.get_string(cell(0, 0, 1)), None);
    assert_eq!(native.get_string(cell(5, 0, 0)), None);
}

#[test]
fn a_native_save_reads_its_cdb_strings_as_the_given_encoding() {
    // The same record bytes: Shift-JIS "日本語" (the game's encoding) read as UTF-8 is not text.
    let sjis = wolf_parsers::text::encode_shift_jis("日本語");
    let mut tail = W::default();
    tail.i16(0);
    tail.i32(0);
    tail.u8(0x6f);
    tail.i32(1);
    tail.i32(-2);
    tail.i32(7);
    tail.i32(1); // one string field
    tail.i32(2000);
    tail.i32(1); // one row
    tail.i32(i32::try_from(sjis.len() + 1).unwrap());
    tail.0.extend_from_slice(&sjis);
    tail.u8(0);
    tail.u8(0); // the end of the types
    tail.u8(0x19);
    let native = native_with_tail(StateLayout::Version224, &tail.0);
    let cell = 1_100_000_000;
    let read = |encoding| {
        let files = MemorySaves::new();
        files.write("Save/SaveData01.sav", &native.to_bytes());
        Saves::new(Rc::new(files))
            .with_encoding(encoding)
            .string(1, DEFAULT_SAVE_PATH, cell)
    };
    assert_eq!(read(WolfEncoding::ShiftJis), "日本語");
    assert_ne!(read(WolfEncoding::Utf8), "日本語");
}

#[test]
fn the_slot_list_reads_the_cdb_of_a_native_save() {
    let native = native_with_tail(
        StateLayout::Version224,
        &tail_bytes(StateLayout::Version224, &[], 0),
    );
    let files = MemorySaves::new();
    files.write("Save/SaveData01.sav", &native.to_bytes());
    let saves = Saves::new(Rc::new(files));
    let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(1, 0, 1)), 12);
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, cell(0, 0, 0)), "Wolfarl");
    // Out of range reads 0 and "", the map and common self variables 0.
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(40, 0, 0)), 0);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(0, 9, 1)), 0);
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, cell(0, 0, 9)), "");
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_100_001), 0);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_600_001), 0);
    // A missing slot reads nothing.
    assert_eq!(saves.int(2, DEFAULT_SAVE_PATH, cell(1, 0, 1)), 0);
    // User and system database cells are not saved.
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_000_000_001), 0);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, 1_300_000_001), 0);
}

#[test]
fn a_native_save_load_carries_its_cdb_and_pictures() {
    let tail = tail_bytes(StateLayout::Version224, &[pic(5000, "")], 0);
    let bytes = native_with_tail(StateLayout::Version224, &tail).to_bytes();
    let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
    assert_eq!(data.cdb.as_ref().map(Vec::len), Some(cdb_types().len()));
    let ids: Vec<_> = data.pictures.iter().flatten().map(|p| p.id).collect();
    assert_eq!(ids, [5000]);
    // A save without a picture carries an empty list, not the engine's.
    let bytes = native_with_tail(
        StateLayout::Version224,
        &tail_bytes(StateLayout::Version224, &[], 0),
    )
    .to_bytes();
    let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
    assert_eq!(data.pictures.iter().flatten().count(), 0);
    // An engine save holds neither: the load keeps the engine's.
    let engine =
        SaveData::from_bytes(&SaveData::default().to_bytes(), WolfEncoding::ShiftJis).unwrap();
    assert_eq!((engine.cdb, engine.pictures), (None, None));
}

/// A `0x80` save of a fresh `0x7D`-layout stream with the eight bytes a v2.24z system record ends
/// in, and where the variable store's first sub-block then starts (after the generator state).
fn late_v200_save(magic: u16) -> (NativeSave, usize) {
    let bytes = NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None)
        .unwrap()
        .write();
    let fresh = 0x2eea_2b64_i32.to_le_bytes();
    let at = bytes.windows(4).position(|word| word == fresh).unwrap();
    let mut state = bytes;
    state.splice(at..at, [5, 0, 0, 0, 0, 0, 0, 0]);
    let header = SaveHeaderRecord {
        title_raw: b"T\0".to_vec(),
        version_magic: magic,
    };
    (NativeSave::new(header, state, [1, 2, 3]), at + 8 + 4)
}

#[test]
fn a_0x80_save_frames_its_variable_store_past_the_system_tail() {
    let (save, store_at) = late_v200_save(0x80);
    assert_eq!(save.framed_variable_record(), Some(store_at));
    assert!(save.native_stream().is_ok());
    assert!(save.native_state().is_ok());
    // The same bytes under 0x7D read the tail as the generator state: no framed store.
    let (v7d, _) = late_v200_save(0x7D);
    assert_eq!(v7d.framed_variable_record(), None);
}

#[test]
fn a_walk_that_lands_on_zero_bytes_frames_no_store() {
    // Regression: a 0x91 save's map record is not the one the walk reads, which
    // then reached a run of zero bytes that reads as an empty store, so every variable of
    // the save read 0. A walk that cannot go on through the party is no frame: the search
    // takes over (here it finds none, as a fresh store holds no banks to find).
    let fresh = NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None)
        .unwrap()
        .write();
    let header = || SaveHeaderRecord {
        title_raw: b"T\0".to_vec(),
        version_magic: 0x9E,
    };
    let clean = NativeSave::new(header(), fresh.clone(), [1, 2, 3]);
    let store_at = clean.framed_variable_record().unwrap();
    let state_at = store_at - RANDOM_STATE_LEN;
    let mut state = fresh;
    state.splice(state_at..state_at, [0u8; 64]);
    let shifted = NativeSave::new(header(), state, [1, 2, 3]);
    assert_eq!(shifted.framed_variable_record(), None);
    assert_ne!(shifted.locate_variable_record().ok(), Some(store_at));
}

#[test]
fn an_erased_picture_record_is_not_restored() {
    let layout = StateLayout::Version300;
    let mut native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 0));
    let mut stream = native.native_stream().expect("stream");
    assert!(!stream.pictures[0].is_erased());
    stream.pictures[0].raw_310_311_300.bytes = vec![1, 1, 0, 0];
    native.state = stream.write();

    let stream = native.native_stream().expect("stream");
    assert!(stream.pictures[0].is_erased());
    assert_eq!(stream.pictures.len(), 4, "the stream keeps the record");
    let tail = native.native_tail().expect("tail");
    assert_eq!(tail.pictures.len(), 3);
    assert!(tail.pictures.iter().all(|p| p.id != 5000 && !p.erased));
}

#[test]
fn a_tail_drops_erasing_pictures_and_writes_them_back_unchanged() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &pictures_under_test(), 0));
        let mut stream = native.native_stream().expect("stream");
        stream.pictures[0].raw_310_311_300.bytes = vec![1, 0, 3, 0];
        let flagged = NativeSave::new(native.header.clone(), stream.write(), [1, 2, 3]);
        let ids: Vec<_> = flagged
            .native_tail()
            .expect("tail")
            .pictures
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, [7, 8, 9], "{layout:?}");
        let again = flagged.native_stream().expect("stream");
        assert_eq!(again.write(), flagged.state(), "{layout:?}");
    }
}

#[test]
fn a_character_reads_and_writes_the_pictures_attached_to_it() {
    use crate::native_stream::NativeStream;
    let (bytes, mut stream) = hero_written_under(0x9E);
    assert!(stream.hero_block.hero.attachments().is_empty());
    let attached: Vec<_> = (4975..=4978)
        .map(|id| (AttachLayer::PictureLayer, id, false))
        .chain([(AttachLayer::UnderCharacters, 7, true)])
        .collect();
    stream.hero_block.hero.set_attachments(&attached);
    let written = stream.write();
    assert_eq!(written.len(), bytes.len() + 8 * attached.len());
    let reread = NativeStream::parse_magic(&written, StateLayout::Version224, 0x9E).unwrap();
    let mut wanted = attached.clone();
    wanted.sort_by_key(|&(layer, id, _)| (layer, id));
    assert_eq!(reread.hero_block.hero.attachments(), wanted);
    assert_eq!(reread.write(), written);
    // A set the record already holds leaves its bytes as they are.
    let mut same = reread.clone();
    same.hero_block.hero.maps_1a4.bytes[8 + 4..8 + 8].copy_from_slice(&2_i32.to_le_bytes());
    let kept = same.hero_block.hero.maps_1a4.bytes.clone();
    same.hero_block.hero.set_attachments(&wanted);
    assert_eq!(same.hero_block.hero.maps_1a4.bytes, kept);
}

#[test]
fn a_character_before_0x93_holds_no_attached_pictures() {
    use crate::native_stream::NativeStream;
    let fresh = NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
    let mut stream = fresh.with_version_magic(0x92);
    let bytes = stream.write();
    stream
        .hero_block
        .hero
        .set_attachments(&[(AttachLayer::PictureLayer, 1, false)]);
    assert!(stream.hero_block.hero.attachments().is_empty());
    assert_eq!(stream.write(), bytes);
}

#[test]
fn a_save_keeps_attached_pictures_and_event_tiles_through_a_write_and_a_load() {
    for layout in LAYOUTS {
        let native = native_with_tail(layout, &tail_bytes(layout, &[], 0));
        let mut stream = native.native_stream().expect("stream");
        let mut data = SaveData::default();
        data.apply_state(&native.native_state().expect("state"));
        data.events[0].tile = Some(400);
        let event = u32::try_from(data.events[0].id).unwrap();
        for (owner, picture) in [
            (RouteTarget::Hero, 10),
            (RouteTarget::Follower(1), 11),
            (RouteTarget::Event(event), 12),
        ] {
            data.attachments.apply(
                owner,
                PictureAttach {
                    picture,
                    op: AttachOp::Attach(AttachLayer::BehindCharacter),
                    no_map_zoom: true,
                },
            );
        }
        stream.patch(&data, WolfEncoding::Utf8).expect("patch");
        let written = NativeSave::new(native.header.clone(), stream.write(), [1, 2, 3]);
        let mut loaded = SaveData::default();
        loaded.apply_state(&written.native_state().expect("state"));
        assert_eq!(loaded.attachments, data.attachments, "{layout:?}");
        assert_eq!(loaded.events[0].tile, Some(400), "{layout:?}");
    }
}

#[test]
fn a_saved_forced_route_of_the_hero_is_read() {
    let hero = Spec {
        forced: true,
        ..spec(-2, (30, 46), "CharaChip/Hero.png", 2)
    };
    let (events, followers) = (events(), followers());
    let bytes = build(&Stream {
        layout: StateLayout::Version300,
        map_id: 12,
        camera: (352, 960),
        size: (2, 3, 2),
        events: &events,
        bgm: "",
        hero: &hero,
        followers: &followers,
    });
    let state = NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: 0xA0,
        },
        bytes,
        [1, 2, 3],
    )
    .native_state()
    .unwrap();
    let saved = state.hero.forced_route.expect("the hero is on a route");
    assert_eq!((saved.route.flags, saved.index), (1, 0));
    assert_eq!(saved.route.commands.len(), 1);
    assert_eq!(saved.route.commands[0].id, 36);
    assert!(state.followers.iter().all(|f| f.forced_route.is_none()));
}
