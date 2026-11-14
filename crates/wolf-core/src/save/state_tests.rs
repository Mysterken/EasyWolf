use super::*;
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
}

const fn spec(id: i32, half: (i32, i32), graphic: &'static str, direction: i16) -> Spec {
    Spec {
        id,
        half,
        graphic,
        direction,
        rich: false,
        route_index: 0,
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
    w.i32(0xC0); // The record's next fields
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
    w.zeros(2); // The record's next fields
    route(w, usize::from(c.rich));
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
    assert_eq!(StateLayout::from_magic(0x9C), None);
    let native = NativeSave::new(
        SaveHeaderRecord {
            title_raw: b"T\0".to_vec(),
            version_magic: 0x9C,
        },
        vec![0; 64],
        [1, 2, 3],
    );
    assert_eq!(
        native.native_state(),
        Err(StateError::UnsupportedVersion(0x9C))
    );
}

#[test]
fn all_multi_era_magics_resolve_valid_layouts() {
    for (magic, layout) in [
        (0x7B, StateLayout::Version200),
        (0x7D, StateLayout::Version200),
        (0x80, StateLayout::Version200),
        (0x9B, StateLayout::Version300Utf8),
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
fn every_layout_names_the_game_dat_settings_length_that_writes_it() {
    let magics: Vec<_> = NATIVE_MAGICS.iter().map(|&(_, magic)| magic).collect();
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
    w.zeros(4 + 1); // The record's next fields
    w.i32(-1); // The record's next fields
    w.s16(c.graphic);
    w.i16(255); // The record's next fields
    w.i16(0); // The record's next fields
    w.i16(c.direction); // The record's next fields
    w.i16(1); // The record's next fields
    w.zeros(2); // The record's next fields
    route(w, usize::from(c.rich));
    route(w, 0);
    w.zeros(2 * 6 + 3);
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
    let events = events();
    w.i32(i32::try_from(events.len()).unwrap());
    for event in &events {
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

/// A save under `.targets`; `None`, with a note, when absent.
fn target_save(path: &str) -> Option<NativeSave> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(path);
    let Ok(file) = std::fs::read(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return None;
    };
    Some(NativeSave::parse(&file).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

/// The numbers the spec's probe reports for a real save.
struct Expected {
    layout: StateLayout,
    map: i32,
    camera: (i32, i32),
    size: (u32, u32, u32),
    events: usize,
    hero: (i32, i32),
    graphic: Option<&'static str>,
    /// The hero's direction digit (2 = facing down).
    direction: i16,
}

fn check_target(path: &str, want: &Expected) {
    let Some(native) = target_save(path) else {
        return;
    };
    let state = native
        .native_state()
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(state.layout, want.layout, "{path}");
    assert_eq!(state.map.id, want.map, "{path}");
    assert_eq!(state.map.camera, want.camera, "{path}");
    assert_eq!(state.map.events.len(), want.events, "{path}");
    assert_eq!(state.hero.id, -2, "{path}");
    assert_eq!(state.hero.half_tile, want.hero, "{path}");
    assert_eq!(state.hero.direction, want.direction, "{path}");
    if let Some(graphic) = want.graphic {
        assert_eq!(state.hero.graphic, graphic, "{path}");
    }
    let ids: Vec<_> = state.followers.iter().map(|f| f.id).collect();
    assert_eq!(ids, [-3, -4, -5, -6, -7], "{path}");
    assert_eq!(state.map.size, want.size, "{path}");
}

#[test]
fn the_sample_golden_save_decodes() {
    check_target(
        "wolf_game/goldens/Save/SaveData01.sav",
        &Expected {
            layout: StateLayout::Version224,
            map: 1,
            camera: (352, 960),
            size: (40, 30, 3),
            events: 24,
            hero: (30, 46),
            graphic: Some("CharaChip/Special_Wolfarl.png"),
            direction: 2,
        },
    );
}

#[test]
fn the_owner_save_of_the_sample_game_decodes_with_the_v3_layout() {
    // The owner's hand-made save of the 3.733 sample (`.targets/owner_saves/v3/saveA`), not the
    // live `wolf_game/Save` folder: a Game.exe run rewrites that one.
    check_target(
        "owner_saves/v3/saveA/SaveData01.sav",
        &Expected {
            layout: StateLayout::Version300,
            map: 1,
            camera: (96, 960),
            size: (40, 30, 3),
            events: 25,
            hero: (22, 50),
            graphic: Some("CharaChip/Special_Wolfarl.png"),
            direction: 4,
        },
    );
}

#[test]
fn the_v3_golden_save_decodes() {
    check_target(
        "wolf_game_v3/goldens/Save/SaveData01.sav",
        &Expected {
            layout: StateLayout::Version300,
            map: 1,
            camera: (352, 960),
            size: (40, 30, 3),
            events: 25,
            hero: (30, 46),
            graphic: None,
            direction: 2,
        },
    );
}

#[test]
fn the_v300_utf8_golden_save_decodes() {
    check_target(
        "v300_utf8/goldens/Save/SaveData01.sav",
        &Expected {
            layout: StateLayout::Version300Utf8,
            map: 190,
            camera: (0, 0),
            size: (20, 15, 3),
            events: 1,
            hero: (22, 16),
            graphic: Some("CharaChip/PC_Izumi.png"),
            direction: 2,
        },
    );
    let state = target_save("v300_utf8/goldens/Save/SaveData01.sav")
        .map(|native| native.native_state().unwrap());
    if let Some(state) = state {
        assert!(state.followers.iter().all(|f| f.half_tile == (22, 16)));
    }
}

#[test]
fn the_owner_save_names_the_music_the_system_block_holds() {
    let Some(native) = target_save("wolf_game/Save/SaveData01.sav") else {
        return;
    };
    assert_eq!(
        native.native_state().unwrap().bgm,
        "BGM/Town05_Kagamiyomi.mid"
    );
    // The golden saves hold no music name.
    let Some(golden) = target_save("wolf_game/goldens/Save/SaveData01.sav") else {
        return;
    };
    assert_eq!(golden.native_state().unwrap().bgm, "");
}

#[test]
fn v200_save_decodes_erased_flags_and_route_pointers() {
    let Some(native) = target_save("owner_saves/v200/SaveData01.sav") else {
        return;
    };
    let state = native.native_state().unwrap();
    // Only event 21 was erased; events 19 and 20 are mid-route.
    let erased: Vec<_> = state
        .map
        .events
        .iter()
        .filter(|e| e.erased)
        .map(|e| e.id)
        .collect();
    assert_eq!(erased, [21]);
    let routes: Vec<_> = state
        .map
        .events
        .iter()
        .filter(|e| e.route_index != 0)
        .map(|e| (e.id, e.route_index))
        .collect();
    assert_eq!(routes, [(19, 1), (20, 1)]);
    assert!(!state.hero.erased);
    assert_eq!(state.hero.route_index, 0);
}

#[test]
fn v200_save_decodes_state() {
    let Some(native) = target_save("owner_saves/v200/SaveData01.sav") else {
        return;
    };
    let state = native.native_state().unwrap();
    assert_eq!(state.layout, StateLayout::Version200);
    assert_eq!(state.map.id, 4);
    assert_eq!(state.map.camera, (0, 0));
    assert_eq!(state.map.size, (20, 15, 3));
    let ids: Vec<_> = state.map.events.iter().map(|e| e.id).collect();
    assert_eq!(ids, (0..24).collect::<Vec<_>>());
    assert_eq!(
        (state.map.events[0].half_tile, state.map.events[0].direction),
        ((28, 12), 2)
    );
    assert_eq!(
        state.map.events[0].graphic,
        "CharaChip/[オブジェクト]扉.png"
    );
    assert_eq!(state.hero.id, -2);
    assert_eq!(state.hero.half_tile, (16, 14));
    assert_eq!(state.hero.direction, 8);
    assert_eq!(state.hero.graphic, "CharaChip/[キャラ]アヤ.png");
    assert_eq!(state.hero.opacity, 255, "Game.exe saved her visible");
    let followers: Vec<_> = state
        .followers
        .iter()
        .map(|f| (f.id, f.half_tile, f.direction, f.graphic.as_str()))
        .collect();
    assert_eq!(
        followers,
        [
            (-3, (16, 16), 4, ""),
            (-4, (18, 16), 4, ""),
            (-5, (20, 16), 4, ""),
            (-6, (22, 16), 4, ""),
            (-7, (24, 16), 4, ""),
        ]
    );
    assert!(state.tiles.is_some());
    // The system record is kept whole: no music, and the play time is its `u32` at byte 2.
    assert_eq!((state.bgm.as_str(), state.play_seconds), ("", Some(81)));
    assert_eq!(
        native.native_stream().unwrap().layout,
        StateLayout::Version200
    );
    // The pictures and the 12 database types decode for a restore.
    let tail = native.native_tail().expect("a v200 tail");
    assert_eq!(
        tail.pictures.len(),
        native.native_stream().unwrap().pictures.len()
    );
    assert_eq!(tail.cdb.len(), 12);
}

#[test]
fn the_v200_save_holds_the_tiles_of_its_map_file() {
    let Some(native) = target_save("owner_saves/v200/SaveData01.sav") else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/v200/Data/MapData/004二階東廊下.mps");
    let Ok(file) = std::fs::read(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return;
    };
    let map = WolfMap::from_bytes(&file).unwrap();
    let tiles = native.native_state().unwrap().tiles.unwrap();
    let size = (map.width, map.height, map.layer_count);
    assert_eq!(MapTiles::from_rows(size, &map.tiles), Some(tiles));
}

#[test]
fn the_v200_store_is_found_by_the_stream_walk() {
    let Some(native) = target_save("owner_saves/v200/SaveData01.sav") else {
        return;
    };
    // Records 1 and 2 end at 0x24e1, then the store's token.
    assert_eq!(native.framed_variable_record(), Some(0x24e1 + 4));
    assert!(native.parse_variables().is_ok());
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
        kind: 0,
        route_index: 0,
        opacity: u8::MAX,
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
            },
            SavedEvent {
                id: 0,
                position: (10, 12),
                graphic: String::new(),
                direction: 4,
                erased: false,
                live: None,
                route_index: Some(0),
            },
        ]
    );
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

#[test]
fn a_native_save_restores_its_state_through_from_bytes() {
    let Some(bytes) = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav"),
    )
    .ok() else {
        eprintln!("skipped: the Sample golden save is absent");
        return;
    };
    let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
    assert_eq!(data.map_id, 1);
    // Half tile (30, 46) is tile (15, 23).
    assert_eq!(data.position, (15, 23));
    assert_eq!(data.direction, 2);
    assert_eq!(data.party.leader(), "CharaChip/Special_Wolfarl.png");
    assert_eq!(data.events.len(), 24);
    assert!(data.events.iter().all(|e| e.id >= 0));
    // The variables still come from the store, and the play time (43 seconds at
    // 1993 frames) from the system block.
    let native = NativeSave::parse(&bytes).unwrap();
    let (mut variables, commons) = native.parse_variables().unwrap();
    variables.system.insert(SYSTEM_PLAY_TIME, 43);
    assert_eq!(data.variables, variables);
    assert_eq!(data.common_selves, commons);
}

#[test]
fn a_v200_save_restores_its_map_hero_and_variables() {
    let Some(bytes) = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/owner_saves/v200/SaveData01.sav"),
    )
    .ok() else {
        eprintln!("skipped: Fixture Game save is absent");
        return;
    };
    let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
    // Half tile (16, 14) is tile (8, 7).
    assert_eq!((data.map_id, data.position, data.direction), (4, (8, 7), 8));
    assert_eq!(data.party.leader(), "CharaChip/[キャラ]アヤ.png");
    assert_eq!(data.events.len(), 24);
    assert!(data.tiles.is_some());
    // The tail restores the pictures and the changeable database.
    assert!(data.pictures.is_some());
    assert!(data.cdb.is_some());
    assert_eq!(
        data.screen_tone.map(|t| t.offsets()),
        Some([-127, -127, -51])
    );
    // The variables come from the store; the play time (system variable 29, 81 seconds) is
    // the state stream's.
    let native = NativeSave::parse(&bytes).unwrap();
    let (variables, commons) = native.parse_variables().unwrap();
    let mut restored = data.variables.clone();
    assert_eq!(restored.system.remove(&SYSTEM_PLAY_TIME), Some(81));
    assert_eq!(restored, variables);
    assert_eq!(data.common_selves, commons);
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
    native.header.version_magic = 0x9C;
    assert_eq!(
        native.native_tail(),
        Err(StateError::UnsupportedVersion(0x9C))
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

/// The golden or reference save `path` of `.targets` as the one slot-1 file of a
/// [`Saves`] reading strings as `encoding`; `None` when absent.
fn saves_of(path: &str, encoding: WolfEncoding) -> Option<Saves> {
    let file = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets")
            .join(path),
    )
    .ok()?;
    let files = MemorySaves::new();
    files.write("Save/SaveData01.sav", &file);
    Some(Saves::new(Rc::new(files)).with_encoding(encoding))
}

/// Cell `field` of row `row` of CDB type `type_id`.
fn cdb_cell(type_id: i32, row: i32, field: i32) -> i32 {
    1_100_000_000 + type_id * 1_000_000 + row * 100 + field
}

#[test]
fn the_cdb_strings_of_a_utf8_game_read_as_utf8() {
    // Type 0 row 0 of the v3 and the UTF-8 3.x game golden saves (the slot list's name, class and
    // sprite); under the default Shift-JIS they are mojibake.
    for path in [
        "wolf_game_v3/goldens/Save/SaveData01.sav",
        "v300_utf8/goldens/Save/SaveData01.sav",
    ] {
        let Some(saves) = saves_of(path, WolfEncoding::Utf8) else {
            eprintln!("skipped: {path} is absent");
            continue;
        };
        let row = |field| saves.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, field));
        assert_eq!(row(0), "ヒーローさん", "{path}");
        assert_eq!(row(1), "勇者", "{path}");
        assert_eq!(row(2), "CharaChip/Chara_Hero3_USM.png", "{path}");
        assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 5)), 99);
        let unaware = saves_of(path, WolfEncoding::ShiftJis).unwrap();
        assert_ne!(
            unaware.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 0)),
            "ヒーローさん",
            "{path}"
        );
    }
}

#[test]
fn a_string_variable_of_a_utf8_save_reads_as_utf8() {
    // `S[8]` of the UTF-8 3.x game golden save; no v3 save holds a non-empty string variable.
    let Some(saves) = saves_of("v300_utf8/goldens/Save/SaveData01.sav", WolfEncoding::Utf8) else {
        return;
    };
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_008), "ﾌﾛｰﾄﾁｬﾝ");
    assert_eq!(saves.encoding(), WolfEncoding::Utf8);
}

#[test]
fn the_sample_and_v200_saves_keep_reading_their_encoding() {
    // Sample: UTF-8, English strings; the v2 game: Shift-JIS.
    if let Some(saves) = saves_of("wolf_game/goldens/Save/SaveData01.sav", WolfEncoding::Utf8) {
        let name = |s: &Saves| s.string(1, DEFAULT_SAVE_PATH, cdb_cell(0, 0, 0));
        assert_eq!(name(&saves), "The Hero");
        assert_eq!(
            name(&saves.clone().with_encoding(WolfEncoding::ShiftJis)),
            "The Hero"
        );
    }
    let Some(saves) = saves_of("owner_saves/v200/SaveData01.sav", WolfEncoding::ShiftJis) else {
        return;
    };
    assert_eq!(
        saves.string(1, DEFAULT_SAVE_PATH, 3_000_002),
        "2F:East Hall"
    );
    // Writing a Japanese string stores Shift-JIS bytes and reads back through the same encoding.
    assert!(saves.set_string(1, DEFAULT_SAVE_PATH, 3_000_004, "日本語"));
    assert_eq!(saves.string(1, DEFAULT_SAVE_PATH, 3_000_004), "日本語");
    let raw = saves.read(1, DEFAULT_SAVE_PATH).unwrap();
    let stored = NativeSave::parse(&raw).unwrap();
    assert!(
        stored
            .state()
            .windows(6)
            .any(|w| w == encode_shift_jis("日本語").as_slice())
    );
}

#[test]
fn a_load_decodes_the_strings_of_a_utf8_save() {
    // `SaveData::from_bytes` takes the encoding: the CDB of the loaded data holds the UTF-8 text.
    let Ok(bytes) = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game_v3/goldens/Save/SaveData01.sav"),
    ) else {
        return;
    };
    let name = |encoding| {
        let data = SaveData::from_bytes(&bytes, encoding).unwrap();
        let cdb = data.cdb.unwrap();
        assert_eq!(cdb.len(), 20);
        cdb[0].rows[0].string_values[0].to_string()
    };
    assert_eq!(name(WolfEncoding::Utf8), "ヒーローさん");
    assert_ne!(name(WolfEncoding::ShiftJis), "ヒーローさん");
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
    // The Sample golden holds no picture; the UTF-8 3.x game one holds the
    // black one.
    for (path, types, picture_ids) in [
        ("wolf_game/goldens/Save/SaveData01.sav", 20, Vec::new()),
        ("v300_utf8/goldens/Save/SaveData01.sav", 80, vec![5000]),
    ] {
        let Ok(bytes) = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.targets")
                .join(path),
        ) else {
            eprintln!("skipped: {path} is absent");
            continue;
        };
        let data = SaveData::from_bytes(&bytes, WolfEncoding::ShiftJis).unwrap();
        assert_eq!(data.cdb.as_ref().map(Vec::len), Some(types), "{path}");
        let ids: Vec<_> = data.pictures.iter().flatten().map(|p| p.id).collect();
        assert_eq!(ids, picture_ids, "{path}");
    }
    // An engine save holds neither: the load keeps the engine's.
    let engine =
        SaveData::from_bytes(&SaveData::default().to_bytes(), WolfEncoding::ShiftJis).unwrap();
    assert_eq!((engine.cdb, engine.pictures), (None, None));
}

/// The numbers the spec gives for the real saves' tails.
fn check_tail(path: &str, types: usize) -> Option<NativeTail> {
    let native = target_save(path)?;
    let tail = native
        .native_tail()
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(tail.cdb.len(), types, "{path}");
    // The walk ends on exactly `00 19`.
    assert_eq!(tail.unread, 1, "{path}");
    assert_eq!(
        &native.state()[native.state().len() - 2..],
        [0, 0x19],
        "{path}"
    );
    let rows = |t: usize| tail.cdb[t].rows.len();
    assert_eq!((rows(0), rows(19)), (17, 200), "{path}");
    assert_eq!(tail.cdb[0].index_infos.len(), 59, "{path}");
    assert_eq!(tail.cdb[6].rows[0].int_values[0], 0, "{path}");
    Some(tail)
}

#[test]
fn the_sample_golden_tail_holds_the_cdb_and_no_pictures() {
    let Some(tail) = check_tail("wolf_game/goldens/Save/SaveData01.sav", 20) else {
        return;
    };
    assert!(tail.pictures.is_empty());
    assert_eq!(tail.cdb[6].rows[0].int_values, [0, 12, -1, -1, -1, -1, -1]);
    assert_eq!(
        &tail.cdb[0].rows[0].int_values[..6],
        [1, 99, 50, 50, 20, 20]
    );
    // Actor 12 (party slot 1): level 5, "Wolfarl".
    let wolfarl = &tail.cdb[0].rows[12];
    assert_eq!(wolfarl.int_values[0], 5);
    assert_eq!(wolfarl.string_values[0].as_str(), "Wolfarl");
}

#[test]
fn the_owner_and_v3_golden_tails_hold_the_same_database_shape() {
    for path in [
        "wolf_game/Save/SaveData01.sav",
        "wolf_game_v3/goldens/Save/SaveData01.sav",
    ] {
        if let Some(tail) = check_tail(path, 20) {
            assert!(tail.pictures.is_empty(), "{path}");
            assert_eq!(tail.cdb[6].rows[0].int_values[1], 12, "{path}");
        }
    }
}

#[test]
fn the_v300_utf8_golden_tail_holds_one_picture_and_80_types() {
    let Some(tail) = check_tail("v300_utf8/goldens/Save/SaveData01.sav", 80) else {
        return;
    };
    let [black] = &tail.pictures[..] else {
        panic!("{} pictures", tail.pictures.len());
    };
    assert_eq!(black.id, 5000);
    assert_eq!(black.text, "Picture/COM_Black.png");
    assert!(!black.is_text && !black.is_window);
    assert_eq!(
        (black.pattern, black.opacity, black.zoom, black.angle),
        (1, 255, (100, 100), 0)
    );
    assert_eq!((black.position, black.z_order), ((0, 0), 0));
    assert_eq!(black.free_transform, None);
    assert!(!black.is_moving() && !black.halves_differ);
    assert_eq!(tail.moving_pictures(), 0);
}

#[test]
fn the_real_saves_cdb_reads_through_the_slot_list() {
    let Ok(bytes) = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav"),
    ) else {
        eprintln!("skipped: the Sample golden save is absent");
        return;
    };
    let files = MemorySaves::new();
    files.write("Save/SaveData01.sav", &bytes);
    let saves = Saves::new(Rc::new(files));
    let cell = |t: i32, r: i32, f: i32| 1_100_000_000 + t * 1_000_000 + r * 100 + f;
    // Party slot 1 is actor 12: its level and name.
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(6, 0, 1)), 12);
    assert_eq!(saves.int(1, DEFAULT_SAVE_PATH, cell(0, 12, 4)), 5);
    assert_eq!(
        saves.string(1, DEFAULT_SAVE_PATH, cell(0, 12, 0)),
        "Wolfarl"
    );
}
