use std::io::Cursor;

use super::*;
use pretty_assertions::assert_eq;

/// A `0x7D` record that holds the volume and the pitch but not the third word after the
/// music's text is left as it is (it used to panic).
#[test]
fn a_v200_record_without_the_third_music_word_is_not_rewritten() {
    let music = V200Music {
        at: 1,
        text: RawText(b"a\0".to_vec()),
        words_at: 5,
        volume: 50,
        pitch: 100,
    };
    let file = RawText(b"bb\0".to_vec());
    let mut record = vec![9, 2, 0, b'a', 0];
    record.extend(50i32.to_le_bytes());
    record.extend(100i32.to_le_bytes());
    assert_eq!(music.rewritten(&record, &file, None), None);
    record.extend([1, 2, 3, 4]);
    let mut expected = vec![9, 3, 0, b'b', b'b', 0];
    expected.extend(7i32.to_le_bytes());
    expected.extend(8i32.to_le_bytes());
    expected.extend([1, 2, 3, 4]);
    assert_eq!(
        music.rewritten(&record, &file, Some((7, 8))),
        Some(expected)
    );
}

#[test]
fn a_word_run_is_all_or_none() {
    let mut bytes = [1u8, 0, 0, 0, 2, 0, 0, 0, 3];
    assert_eq!(
        word_run(&bytes, 0, 2),
        Some(&[[1, 0, 0, 0], [2, 0, 0, 0]][..])
    );
    assert_eq!(
        word_run(&bytes, 1, 2),
        Some(&[[0, 0, 0, 2], [0, 0, 0, 3]][..])
    );
    assert_eq!(word_run(&bytes, 0, 3), None);
    assert_eq!(word_run(&bytes, usize::MAX, 1), None);
    assert_eq!(word_run(&bytes, 0, usize::MAX), None);
    assert!(word_run_mut(&mut bytes, 6, 1).is_none());
    assert!(word_run_mut(&mut bytes, 5, 1).is_some());
    assert!(word_run_mut(&mut bytes, 9, 0).is_some());
}

/// The `0x7D` record holds the fog (system variables 61 to 65) as five `i32` from byte 110.
#[test]
fn the_v200_system_record_gives_the_fog_variables_at_bytes_110_to_126() {
    let record = |len: usize| {
        let mut bytes = vec![0u8; len];
        for (n, value) in [-1, 20, -30, 1, 255].into_iter().enumerate() {
            if let Some(at) = bytes.get_mut(110 + 4 * n..114 + 4 * n) {
                at.copy_from_slice(&i32::to_le_bytes(value));
            }
        }
        SystemBlock {
            parts: vec![SystemPart::Raw(Raw {
                name: V200_SYSTEM_RUN,
                bytes,
                text: false,
            })],
        }
    };
    let values: std::collections::BTreeMap<u32, i32> =
        record(338).system_variables().into_iter().collect();
    assert_eq!(
        [61, 62, 63, 64, 65].map(|n| values.get(&n).copied()),
        [-1, 20, -30, 1, 255].map(Some)
    );
    // A record too short to hold all five gives none of them.
    let short: Vec<u32> = record(126)
        .system_variables()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert!(short.iter().all(|n| *n < 61), "{short:?}");
}

/// The `0x7D` record holds the key repeat's waits as `i32` at bytes 133 and 137.
#[test]
fn the_v200_system_record_gives_the_key_repeat_waits_at_bytes_133_and_137() {
    let block = |len: usize| {
        let mut bytes = vec![0u8; len];
        bytes[133..137].copy_from_slice(&24i32.to_le_bytes());
        bytes[137..141].copy_from_slice(&(-7i32).to_le_bytes());
        SystemBlock {
            parts: vec![SystemPart::Raw(Raw {
                name: V200_SYSTEM_RUN,
                bytes,
                text: false,
            })],
        }
    };
    let values: std::collections::BTreeMap<u32, i32> =
        block(338).system_variables().into_iter().collect();
    assert_eq!(values.get(&15), Some(&24));
    assert_eq!(values.get(&16), Some(&-7));
    // A record that ends inside the second word gives only the first.
    let values: std::collections::BTreeMap<u32, i32> =
        block(141).system_variables().into_iter().collect();
    assert_eq!((values.get(&15), values.get(&16)), (Some(&24), Some(&-7)));
    let mut short = block(141);
    if let SystemPart::Raw(raw) = &mut short.parts[0] {
        raw.bytes.truncate(139);
    }
    let values: std::collections::BTreeMap<u32, i32> =
        short.system_variables().into_iter().collect();
    assert_eq!((values.get(&15), values.get(&16)), (Some(&24), None));
}

#[test]
fn the_system_block_gives_the_system_variables_it_holds() {
    let run = |name: &'static str, bytes: Vec<u8>| {
        SystemPart::Raw(Raw {
            name,
            bytes,
            text: false,
        })
    };
    let mut window = vec![0u8; 44];
    for (n, value) in [
        (2, 1),
        (3, 20),
        (4, 172),
        (5, 160),
        (6, 70),
        (7, 3),
        (8, 4),
        (9, 5),
        (10, 6),
    ] {
        window[4 * n..4 * n + 4].copy_from_slice(&i32::to_le_bytes(value));
    }
    let mut message = vec![0u8; 32];
    message[1..3].copy_from_slice(&(-2i16).to_le_bytes());
    message[3..7].copy_from_slice(&16i32.to_le_bytes());
    message[7..11].copy_from_slice(&5i32.to_le_bytes());
    message[11..13].copy_from_slice(&(-160i16).to_le_bytes());
    message[13..15].copy_from_slice(&60i16.to_le_bytes());
    message[19..23].copy_from_slice(&9i32.to_le_bytes());
    message[23..27].copy_from_slice(&11i32.to_le_bytes());
    message[27..31].copy_from_slice(&10i32.to_le_bytes());
    message[31] = 0xff;
    let block = SystemBlock {
        parts: vec![
            run(WINDOW_WORDS_RUN, window),
            run(FONT_WORDS_RUN, 24i32.to_le_bytes().to_vec()),
            run(MESSAGE_WORDS_RUN, message),
        ],
    };
    let values: std::collections::BTreeMap<u32, i32> =
        block.system_variables().into_iter().collect();
    // The variables read: 10 is and 11 is, 15 and 16 are, 17..=19.
    let want = [
        (0, 1),
        (1, 20),
        (2, 172),
        (3, 160),
        (4, 70),
        (5, -160),
        (6, 60),
        (7, 6),
        (8, 24),
        (9, 9),
        (10, 10),
        (11, 11),
        (14, -1),
        (15, 16),
        (16, 5),
        (17, 3),
        (18, 4),
        (19, 5),
        (36, -2),
    ];
    assert_eq!(values, want.into_iter().collect());

    // A missing or short run leaves its variables out.
    let short = SystemBlock {
        parts: vec![run(WINDOW_WORDS_RUN, vec![0; 12])],
    };
    assert_eq!(short.system_variables(), [(0, 0)]);
    assert!(SystemBlock { parts: vec![] }.system_variables().is_empty());
}

#[test]
fn the_master_volume_words_are_system_variables_100_to_102() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version300, WolfEncoding::ShiftJis, None).unwrap();
    let held = |stream: &NativeStream| -> std::collections::BTreeMap<u32, i32> {
        stream.system.system_variables().into_iter().collect()
    };
    for (n, value) in [(100, 90), (101, -5), (102, 123_456)] {
        assert!(stream.system.set_system_variable(n, value), "{n}");
    }
    let reread = NativeStream::parse(&stream.write(), StateLayout::Version300).unwrap();
    let values = held(&reread);
    assert_eq!(
        [100, 101, 102].map(|n| values.get(&n).copied()),
        [Some(90), Some(-5), Some(123_456)]
    );
    // Patching one variable changes only its four bytes of the stream.
    let before = stream.write();
    assert!(stream.system.set_system_variable(101, 7));
    let after = stream.write();
    assert_eq!(before.len(), after.len());
    let changed: Vec<usize> = (0..before.len())
        .filter(|&i| before[i] != after[i])
        .collect();
    assert!(!changed.is_empty() && changed.len() <= 4, "{changed:?}");
    assert_eq!(
        held(&NativeStream::parse(&after, StateLayout::Version300).unwrap())[&101],
        7
    );
    // A variable the block does not hold is refused.
    assert!(!stream.system.set_system_variable(13, 1));
    assert_eq!(stream.write(), after);
}

#[test]
fn a_0x7d_record_takes_its_fog_window_key_repeat_and_play_time_words() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    let written = [
        (61, 3),
        (65, 200),
        (1, 11),
        (4, 44),
        (15, 9),
        (16, 8),
        (29, 99),
        (37, -2),
    ];
    for (n, value) in written {
        assert!(stream.system.set_system_variable(n, value), "{n}");
    }
    let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
    let values: std::collections::BTreeMap<u32, i32> =
        reread.system.system_variables().into_iter().collect();
    for (n, value) in written.into_iter().filter(|&(n, _)| n != 29) {
        assert_eq!(values.get(&n), Some(&value), "{n}");
    }
    assert_eq!(reread.system.play_seconds(), Some(99));
}

#[test]
fn a_0x7d_record_holds_the_master_volumes_before_the_music() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    let held = |stream: &NativeStream| -> std::collections::BTreeMap<u32, i32> {
        stream.system.system_variables().into_iter().collect()
    };
    let music_before = stream.system.bgm();
    for (n, value) in [(100, 90), (101, -5), (102, 123_456)] {
        assert!(stream.system.set_system_variable(n, value), "{n}");
    }
    let before = stream.write();
    let reread = NativeStream::parse(&before, StateLayout::Version200).unwrap();
    let values = held(&reread);
    assert_eq!(
        [100, 101, 102].map(|n| values.get(&n).copied()),
        [Some(90), Some(-5), Some(123_456)]
    );
    // The words sit in the twelve bytes right before the music's text, which stays as it was.
    assert_eq!(reread.system.bgm(), music_before);
    let SystemPart::Raw(raw) = &reread.system.parts[0] else {
        panic!("the 0x7D system block is one raw run");
    };
    let at = v200_master_volumes_at(&raw.bytes).unwrap();
    assert_eq!(at + 12, V200Music::find(&raw.bytes).unwrap().at);
    assert_eq!(raw.bytes[at..at + 4], 90i32.to_le_bytes());
    assert_eq!(raw.bytes[at + 8..at + 12], 123_456i32.to_le_bytes());
    // Writing one changes only its four bytes of the stream.
    assert!(stream.system.set_system_variable(101, 7));
    let after = stream.write();
    assert_eq!(before.len(), after.len());
    let changed: Vec<usize> = (0..before.len())
        .filter(|&i| before[i] != after[i])
        .collect();
    assert!(!changed.is_empty() && changed.len() <= 4, "{changed:?}");
    assert_eq!(
        held(&NativeStream::parse(&after, StateLayout::Version200).unwrap())[&101],
        7
    );
    // A record that does not walk holds no volumes.
    let mut broken = SystemBlock {
        parts: vec![SystemPart::Raw(Raw {
            name: V200_SYSTEM_RUN,
            bytes: vec![0; 8],
            text: false,
        })],
    };
    assert!(!broken.set_system_variable(100, 1));
    assert!(!broken.system_variables().iter().any(|&(n, _)| n >= 100));
}

#[test]
fn the_0x978_word_gives_the_follower_spacing_in_the_224_and_300_layouts() {
    for layout in [StateLayout::Version224, StateLayout::Version300] {
        let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
        let mut found = false;
        for part in &mut stream.system.parts {
            if let SystemPart::Raw(raw) = part
                && raw.name == "+0x978"
            {
                raw.bytes[..2].copy_from_slice(&(-3i16).to_le_bytes());
                found = true;
            }
        }
        assert!(found, "{layout:?}");
        assert!(
            stream
                .system
                .system_variables()
                .contains(&(SYSTEM_FOLLOWER_SPACING, -3)),
            "{layout:?}"
        );
    }
}

#[test]
fn the_0x954_word_gives_the_follower_spacing_in_the_0x7d_layout() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    for value in [4i16, 2, -3] {
        let mut found = false;
        for part in &mut stream.system.parts {
            if let SystemPart::Raw(raw) = part
                && raw.name == V200_SYSTEM_RUN
                && let Some(at) = v200_follower_spacing_at(&raw.bytes)
            {
                raw.bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
                found = true;
            }
        }
        assert!(found);
        let values = stream.system.system_variables();
        assert!(values.contains(&(SYSTEM_FOLLOWER_SPACING, i32::from(value))));
        // Written and read back through the stream.
        let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
        assert!(
            reread
                .system
                .system_variables()
                .contains(&(SYSTEM_FOLLOWER_SPACING, i32::from(value)))
        );
    }
}

#[test]
fn raw_text_keeps_its_bytes_and_decodes_up_to_the_terminator() {
    let text = RawText::from_text("CharaChip/a.png", WolfEncoding::Utf8);
    assert_eq!(text.0.last(), Some(&0));
    assert_eq!(text.text(WolfEncoding::Utf8), "CharaChip/a.png");
    // Bytes after the terminator are kept but not read.
    let padded = RawText(b"ab\0cd\0".to_vec());
    assert_eq!(padded.text(WolfEncoding::Utf8), "ab");
    assert_eq!(padded.0.len(), 6);
    let sjis = RawText::from_text("マップ", WolfEncoding::ShiftJis);
    assert_eq!(sjis.0, [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76, 0]);
    assert_eq!(sjis.text(WolfEncoding::ShiftJis), "マップ");
}

#[test]
fn a_cdb_record_reads_the_same_in_the_stream_and_in_the_database_parser() {
    let mut record = DATABASE_TYPE_SEPARATOR.to_vec();
    record.extend_from_slice(&7u32.to_le_bytes());
    record.extend_from_slice(&3u32.to_le_bytes());
    for info in [1000u32, 2000, 1001] {
        record.extend_from_slice(&info.to_le_bytes());
    }
    record.extend_from_slice(&2u32.to_le_bytes());
    for row in 0..2i32 {
        record.extend_from_slice(&row.to_le_bytes());
        record.extend_from_slice(&(row + 10).to_le_bytes());
        record.extend_from_slice(&3u32.to_le_bytes());
        record.extend_from_slice(b"ab\0");
    }
    let mut reader = StateReader::new(&record, StateLayout::Version224);
    let ty = reader.cdb_type(true).expect("record");
    assert!(reader.rest.is_empty());
    let mut cursor = Cursor::new(&record);
    let from_parser = DbTypeDat::read(&mut cursor, WolfEncoding::Utf8).expect("database parser");
    assert_eq!(usize::try_from(cursor.position()), Ok(record.len()));
    assert_eq!(ty.decode(WolfEncoding::Utf8), from_parser);
    let mut w = StreamWriter::new(false);
    ty.write(&mut w);
    assert_eq!(w.out, record);
}

#[test]
fn a_cdb_record_stores_no_value_for_an_unassigned_field() {
    let type_record = |infos: &[u32], rows: u32, values: &[u8]| {
        let mut bytes = DATABASE_TYPE_SEPARATOR.to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(infos.len()).unwrap().to_le_bytes());
        for info in infos {
            bytes.extend_from_slice(&info.to_le_bytes());
        }
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(values);
        bytes
    };
    let mut mixed_rows = Vec::new();
    for number in [7i32, 8] {
        mixed_rows.extend_from_slice(&number.to_le_bytes());
        mixed_rows.extend_from_slice(&3u32.to_le_bytes());
        mixed_rows.extend_from_slice(b"ab\0");
    }
    let records = [
        type_record(&[0], 1, &[]),
        type_record(&[0, 1000, 2000, 3000], 2, &mixed_rows),
        type_record(&[1000], 1, &9i32.to_le_bytes()),
    ];
    let bytes = records.concat();
    let mut reader = StateReader::new(&bytes, StateLayout::Version224);
    let mut cursor = Cursor::new(&bytes);
    let mut w = StreamWriter::new(false);
    for (index, record) in records.iter().enumerate() {
        let is_last = index + 1 == records.len();
        let ty = reader.cdb_type(is_last).expect("record");
        let from_parser =
            DbTypeDat::read(&mut cursor, WolfEncoding::Utf8).expect("database parser");
        assert_eq!(ty.decode(WolfEncoding::Utf8), from_parser);
        let before = w.out.len();
        ty.write(&mut w);
        assert_eq!(&w.out[before..], record);
    }
    assert!(reader.rest.is_empty(), "{} bytes left", reader.rest.len());
}

/// A type record of one row with the given field infos and row bytes.
fn one_row_type(infos: &[u32], row: &[u8]) -> Vec<u8> {
    let mut bytes = DATABASE_TYPE_SEPARATOR.to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&u32::try_from(infos.len()).unwrap().to_le_bytes());
    for info in infos {
        bytes.extend_from_slice(&info.to_le_bytes());
    }
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(row);
    bytes
}

#[test]
fn a_cdb_stream_with_padding_for_unassigned_fields_is_read_and_cleaned() {
    let padding = 0u32.to_le_bytes();
    let number = 9u32.to_le_bytes();
    let types = [
        one_row_type(&[0], &padding),
        one_row_type(&[0, 1000], &[padding, number].concat()),
        one_row_type(&[0], &padding),
    ];
    let clean = [
        one_row_type(&[0], &[]),
        one_row_type(&[0, 1000], &number),
        one_row_type(&[0], &[]),
    ];
    let bytes = [types.concat(), vec![0, CONTAINER_TRAILER]].concat();
    let mut reader = StateReader::new(&bytes, StateLayout::Version224);
    for (index, expected) in clean.iter().enumerate() {
        let ty = reader.cdb_type(index + 1 == clean.len()).expect("record");
        let ints = &ty.decode(WolfEncoding::Utf8).rows[0].int_values;
        assert_eq!(ints.len(), usize::from(index == 1));
        let mut w = StreamWriter::new(false);
        ty.write(&mut w);
        assert_eq!(&w.out, expected);
    }
    assert_eq!(reader.rest, [0, CONTAINER_TRAILER]);
}

#[test]
fn a_cdb_stream_that_neither_layout_ends_cleanly_is_malformed() {
    let bytes = [
        one_row_type(&[0], &[1, 2, 3, 4, 5, 6, 7, 8]),
        one_row_type(&[0], &[]),
    ]
    .concat();
    let mut reader = StateReader::new(&bytes, StateLayout::Version224);
    reader.cdb_type(false).expect("the rows as laid out today");
    assert_eq!(reader.cdb_type(true).unwrap_err(), StateError::Malformed);
}

/// `groups` as the header maps store a value: `u16 outer`, then per group
/// `u16 inner` and `inner` words.
fn push_groups(bytes: &mut Vec<u8>, groups: &[&[i32]]) {
    bytes.extend_from_slice(&u16::try_from(groups.len()).unwrap().to_le_bytes());
    for group in groups {
        bytes.extend_from_slice(&u16::try_from(group.len()).unwrap().to_le_bytes());
        for word in *group {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
}

/// The two header maps with one entry each: the first keyed by a `u32`,
/// the second by a name only, with no key before it.
fn header_map_bytes() -> Vec<u8> {
    let mut bytes = 1i32.to_le_bytes().to_vec(); // n1
    bytes.extend_from_slice(&7u32.to_le_bytes()); // the key
    push_groups(&mut bytes, &[&[10, 11], &[]]);
    bytes.extend_from_slice(&1i32.to_le_bytes()); // n2
    bytes.extend_from_slice(&3i32.to_le_bytes()); // the name's length, terminator included
    bytes.extend_from_slice(b"ab\0");
    push_groups(&mut bytes, &[&[-5]]);
    bytes
}

#[test]
fn the_second_header_map_has_a_name_and_no_key() {
    let bytes = header_map_bytes();
    let mut reader = StateReader::new(&bytes, StateLayout::Version224);
    let maps = reader.header_maps().expect("two maps");
    assert!(reader.rest.is_empty(), "{} bytes left", reader.rest.len());
    assert_eq!(
        maps.by_key,
        [HeaderEntry {
            key: HeaderKey::Key(7),
            groups: vec![vec![10, 11], vec![]],
        }]
    );
    assert_eq!(
        maps.by_name,
        [HeaderEntry {
            key: HeaderKey::Name(RawText(b"ab\0".to_vec())),
            groups: vec![vec![-5]],
        }]
    );
    let mut w = StreamWriter::new(false);
    maps.write(&mut w);
    assert_eq!(w.out, bytes);
}

#[test]
fn a_cdb_record_with_too_many_rows_is_malformed() {
    let mut record = DATABASE_TYPE_SEPARATOR.to_vec();
    record.extend_from_slice(&0u32.to_le_bytes());
    record.extend_from_slice(&0u32.to_le_bytes());
    record.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut reader = StateReader::new(&record, StateLayout::Version224);
    assert_eq!(reader.cdb_type(true).unwrap_err(), StateError::Malformed);
}

const BUILT_LAYOUTS: [StateLayout; 3] = [
    StateLayout::Version300Utf8,
    StateLayout::Version224,
    StateLayout::Version300,
];

#[test]
fn a_fresh_stream_reads_back_as_itself_in_every_decoded_layout() {
    for layout in BUILT_LAYOUTS {
        for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
            let fresh = NativeStream::fresh(layout, encoding, None).expect("a fresh stream");
            let bytes = fresh.write();
            let parsed = NativeStream::parse(&bytes, layout)
                .unwrap_or_else(|e| panic!("{layout:?} does not parse: {e}"));
            assert_eq!(parsed, fresh, "{layout:?}");
            assert_eq!(parsed.write(), bytes, "{layout:?}");
        }
    }
}

#[test]
fn a_0x7d_record_reads_and_writes_its_music() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    assert_eq!(stream.system.bgm(), Some(RawText(vec![0])));
    let before = stream.write().len();
    let file = RawText::from_text("BGM/town.ogg", WolfEncoding::ShiftJis);
    stream.system.set_v200_music(file.clone(), Some((50, 120)));
    assert_eq!(stream.system.bgm(), Some(file.clone()));
    assert_eq!(
        stream.system.bgm_levels(),
        Some(BgmLevels {
            volume: 50,
            pitch: 120,
            pan: 0
        })
    );
    let bytes = stream.write();
    assert_eq!(bytes.len(), before + file.0.len() - 1);
    let parsed = NativeStream::parse(&bytes, StateLayout::Version200).unwrap();
    assert_eq!(parsed, stream);
    assert_eq!(parsed.system.bgm(), Some(file));
}

#[test]
fn the_fresh_v300_utf8_stream_is_the_size_the_spec_measured() {
    // "Stage E7n": 6,688 bytes, the container's closing `0x19` among them.
    let stream =
        NativeStream::fresh(StateLayout::Version300Utf8, WolfEncoding::Utf8, None).unwrap();
    assert_eq!(stream.write().len(), 6688);
}

#[test]
fn a_fresh_stream_holds_the_invariants_of_a_game_at_its_first_frame() {
    for layout in BUILT_LAYOUTS {
        let stream = NativeStream::fresh(layout, WolfEncoding::Utf8, None).unwrap();
        assert_eq!(stream.map.id, -1, "{layout:?}");
        assert_eq!(stream.map.autotile_chips.len(), AUTOTILE_CHIPS);
        assert_eq!(stream.system.play_seconds(), Some(0), "{layout:?}");
        assert_eq!(stream.system.play_frames(), Some(0), "{layout:?}");
        assert_eq!(
            stream.system.bgm().map(|b| b.text(WolfEncoding::Utf8)),
            Some(String::new())
        );
        // The levels of a save with no music playing: the UTF-8 3.x game's block
        // holds 0 for the volume and the pitch, the others 100 and 0.
        let (volume, pitch) = if layout == StateLayout::Version300Utf8 {
            (0, 0)
        } else {
            (100, 0)
        };
        assert_eq!(
            stream.system.bgm_levels(),
            Some(BgmLevels {
                volume,
                pitch,
                pan: 0
            }),
            "{layout:?}"
        );
        let hero = &stream.hero_block.hero;
        assert_eq!((hero.id, hero.direction), (-2, 2), "{layout:?}");
        let ids: Vec<_> = stream.hero_block.followers.iter().map(|c| c.id).collect();
        assert_eq!(ids, [-3, -4, -5, -6, -7], "{layout:?}");
        assert_eq!(stream.hero_block.raw_128.bytes.len(), 404);
        assert_eq!(stream.variables.random_state, 0x2eea_2b64);
        assert_eq!(stream.variables.banks.len(), 10);
        assert!(stream.variables.banks.iter().flatten().all(|&v| v == 0));
        assert_eq!(
            stream.hero_block.hero.raw_flag_d8.bytes.len(),
            if layout.has_extended_characters() {
                33
            } else {
                0
            },
            "{layout:?}"
        );
        assert!(stream.cdb.is_empty() && stream.pictures.is_empty());
    }
}

#[test]
fn a_fresh_v200_stream_reads_back_as_itself() {
    for encoding in [WolfEncoding::ShiftJis, WolfEncoding::Utf8] {
        let fresh = NativeStream::fresh(StateLayout::Version200, encoding, None)
            .expect("a fresh 0x7D stream");
        let bytes = fresh.write();
        let parsed = NativeStream::parse(&bytes, StateLayout::Version200)
            .unwrap_or_else(|e| panic!("0x7D does not parse: {e}"));
        assert_eq!(parsed, fresh);
        assert_eq!(parsed.write(), bytes);
        // Record 7 is one zero byte, then the container's closing delimiter.
        assert_eq!(bytes.last_chunk::<2>(), Some(&[0, CONTAINER_TRAILER]));
    }
}

#[test]
fn a_fresh_v200_stream_holds_the_invariants_of_its_layout() {
    let stream = NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None).unwrap();
    assert_eq!(stream.layout, StateLayout::Version200);
    // No header maps; a sentinel map of 15 auto-tile chips, no tiles.
    assert_eq!(stream.header_maps, HeaderMaps::default());
    assert_eq!(stream.map.id, -1);
    assert_eq!(stream.map.autotile_chips.len(), V200_AUTOTILES);
    assert!(stream.map.tiles.is_empty());
    // The variable store ends with the common strings: no keyed table.
    assert!(stream.variables.keyed.is_empty());
    assert_eq!(stream.variables.banks.len(), 10);
    let hero = &stream.hero_block.hero;
    assert_eq!((hero.id, hero.direction), (-2, 2));
    let ids: Vec<_> = stream.hero_block.followers.iter().map(|c| c.id).collect();
    assert_eq!(ids, [-3, -4, -5, -6, -7]);
    assert_eq!(stream.hero_block.raw_128.bytes.len(), 404);
    // The layout has no record list and no pair lists in the party.
    assert!(stream.list.is_empty() && stream.hero_block.raw_188_194.bytes.is_empty());
    assert!(stream.pictures.is_empty() && stream.cdb.is_empty());
    assert_eq!(stream.trailer, [CONTAINER_TRAILER]);
}

#[test]
fn a_v200_character_is_the_shorter_record_of_its_layout() {
    let stream = NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None).unwrap();
    // 12 bytes of id and position, 5 + 4, the graphic (`u16`
    // length, here the terminator alone), 4 + 2 + 4, two move routes of
    // 10 bytes, 15, an empty vector (4) and 22.
    let hero = &stream.hero_block.hero;
    let mut w = StreamWriter::new(false);
    hero.write_0x7d(&mut w);
    assert_eq!(
        w.out.len(),
        12 + 5 + 4 + (2 + 1) + 4 + 2 + 4 + 10 + 10 + 15 + 4 + 22
    );
    let mut reader = StateReader::new(&w.out, StateLayout::Version200);
    assert_eq!(reader.v200_character().unwrap(), *hero);
    assert!(reader.rest.is_empty());
}

#[test]
fn a_v200_stream_with_events_and_a_picture_reads_back_as_itself() {
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    stream.map.id = 4;
    stream.map.size = (2, 2, V200_LAYERS);
    stream.map.tiles = (0..2 * 2 * 3).collect();
    stream.map.tag_table = vec![0, 1, 2];
    let mut event = stream.hero_block.hero.clone();
    event.id = 0;
    event.half_tile = (28, 12);
    stream.map.events = vec![MapEvent {
        character: event,
        tail: None,
    }];
    // A picture record: the id, 4 bytes, the two flags, the text, the rest.
    let mut record = 500i32.to_le_bytes().to_vec();
    record.extend([0, 0, 1, 0, 0, 0]);
    record.extend(10u16.to_le_bytes());
    record.extend(b"Fog/a.png\0");
    record.extend([7; V200_PICTURE_REST]);
    stream.pictures = vec![Picture::from_record(&record, StateLayout::Version200).unwrap()];
    assert_eq!(stream.pictures[0].record(StateLayout::Version200), record);
    let bytes = stream.write();
    let parsed = NativeStream::parse(&bytes, StateLayout::Version200).unwrap();
    assert_eq!(parsed, stream);
    assert_eq!(parsed.write(), bytes);
}

#[test]
fn every_truncation_of_a_fresh_v200_stream_is_an_error() {
    let bytes = NativeStream::fresh(StateLayout::Version200, WolfEncoding::Utf8, None)
        .unwrap()
        .write();
    // The last byte is the container's trailer, which a stream may lack.
    for n in 0..bytes.len() - 1 {
        assert!(
            NativeStream::parse(&bytes[..n], StateLayout::Version200).is_err(),
            "{n} bytes parse"
        );
    }
}

#[test]
fn a_fresh_stream_takes_the_bank_capacities_the_game_declares() {
    let banks = |layout, declared: Option<&[usize]>| {
        let stream = NativeStream::fresh(layout, WolfEncoding::Utf8, declared).unwrap();
        let lengths: Vec<_> = stream.variables.banks.iter().map(Vec::len).collect();
        // Whatever the banks, the stream still reads back as itself.
        let bytes = stream.write();
        assert_eq!(NativeStream::parse(&bytes, layout).unwrap(), stream);
        lengths
    };
    for layout in BUILT_LAYOUTS {
        // A bank of no entries holds one; more than ten are not read.
        assert_eq!(
            banks(layout, Some(&[0, 3, 1, 1, 1, 1, 1, 1, 1, 2, 99])),
            [1, 3, 1, 1, 1, 1, 1, 1, 1, 2],
            "{layout:?}"
        );
        // Fewer than ten leaves the build's.
        assert_eq!(
            banks(layout, Some(&[50, 10])),
            banks(layout, None),
            "{layout:?}"
        );
    }
    assert_eq!(
        banks(StateLayout::Version224, None),
        [18, 4, 5, 4, 1, 1, 1, 1, 1, 10]
    );
    assert_eq!(
        banks(StateLayout::Version300Utf8, None),
        [999, 1, 1, 1, 1, 1, 1, 1, 1, 1]
    );
}

/// A fresh `0x7D`-layout stream and where its variable block's generator state starts, which is where a
/// `0x80` stream's system record gets its eight extra bytes.
fn v200_stream_and_token_at() -> (Vec<u8>, usize) {
    let bytes = NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None)
        .unwrap()
        .write();
    let fresh = FRESH_RANDOM_STATE.to_le_bytes();
    let at = bytes.windows(4).position(|word| word == fresh).unwrap();
    (bytes, at)
}

#[test]
fn a_0x80_system_record_takes_its_eight_byte_tail() {
    let (plain, at) = v200_stream_and_token_at();
    let mut late = plain.clone();
    late.splice(at..at, V200_LATE_SYSTEM_TAIL);
    // Under the magic 0x80 the tail belongs to the system record, and the stream round-trips.
    let stream = NativeStream::parse_build(&late, StateLayout::Version200, true).unwrap();
    assert_eq!(stream.write(), late);
    assert_eq!(
        stream.variables.random_state, FRESH_RANDOM_STATE,
        "the generator state follows the tail"
    );
    // Without the magic the same bytes read the tail as the generator state and the stream does not hold.
    assert!(NativeStream::parse_build(&late, StateLayout::Version200, false).is_err());
    // A `0x80` stream written without the tail still reads.
    let short = NativeStream::parse_build(&plain, StateLayout::Version200, true).unwrap();
    assert_eq!(short.write(), plain);
}

#[test]
fn the_late_tail_is_not_taken_by_the_other_v2_magics() {
    let (plain, at) = v200_stream_and_token_at();
    let mut late = plain;
    late.splice(at..at, V200_LATE_SYSTEM_TAIL);
    let mut reader = StateReader::new(&late, StateLayout::Version200);
    reader.v200_map().unwrap();
    reader.v200_system().unwrap();
    let to_token = late.len() - reader.rest.len();
    assert_eq!(to_token, at, "a 0x7D reader stops before the tail");
    let mut reader = StateReader::new(&late, StateLayout::Version200).with_v200_late(true);
    reader.v200_map().unwrap();
    reader.v200_system().unwrap();
    assert_eq!(
        late.len() - reader.rest.len(),
        at + V200_LATE_SYSTEM_TAIL.len()
    );
}

/// A `0x7D` stream with `word` spliced in before the variable block's generator state.
fn v200_stream_with(word: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (plain, at) = v200_stream_and_token_at();
    let mut longer = plain.clone();
    longer.splice(at..at, word.iter().copied());
    (plain, longer)
}

#[test]
fn a_v220_system_record_ends_in_one_more_word() {
    for word in [[10, 0, 0, 0], [5, 0, 0, 0]] {
        let (_, longer) = v200_stream_with(&word);
        let stream = NativeStream::parse_magic(&longer, StateLayout::Version200, 0x7F).unwrap();
        assert_eq!(stream.write(), longer);
        assert_eq!(stream.variables.random_state, FRESH_RANDOM_STATE);
        assert!(NativeStream::parse_magic(&longer, StateLayout::Version200, 0x7D).is_err());
    }
}

/// The record words a fresh stream gains under `magic` on a screen `width` wide: the written
/// bytes are the `0x7D` stream's with those words before the generator state.
fn v200_words_added(stream: NativeStream, magic: u16, width: i32) -> Vec<u8> {
    let (plain, at) = v200_stream_and_token_at();
    let longer = stream.with_version_magic_on(magic, width).write();
    let added = longer.len() - plain.len();
    assert_eq!(longer[..at], plain[..at]);
    assert_eq!(longer[at + added..], plain[at..]);
    longer[at..at + added].to_vec()
}

#[test]
fn a_fresh_record_takes_every_word_its_magic_reads() {
    let fresh =
        || NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    for (magic, width, words) in [
        (0x7D, 640, &[][..]),
        (0x7F, 640, &[10, 0, 0, 0][..]),
        (0x7F, 320, &[5, 0, 0, 0][..]),
        (0x80, 640, &[10, 0, 0, 0, 0, 0, 0, 0][..]),
        (0x80, 320, &[5, 0, 0, 0, 0, 0, 0, 0][..]),
    ] {
        assert_eq!(
            v200_words_added(fresh(), magic, width),
            words,
            "{magic:#x} on {width}"
        );
    }
}

#[test]
fn a_record_keeps_the_word_it_holds_and_is_fitted_once() {
    let (_, longer) = v200_stream_with(&[5, 0, 0, 0]);
    let held = NativeStream::parse_magic(&longer, StateLayout::Version200, 0x7F).unwrap();
    assert_eq!(
        v200_words_added(held.clone(), 0x80, 640),
        [5, 0, 0, 0, 0, 0, 0, 0]
    );
    let twice = held.with_version_magic_on(0x80, 640);
    assert_eq!(v200_words_added(twice, 0x80, 640), [5, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn a_0x80_stream_without_its_tail_is_read_and_given_one() {
    let (plain, at) = v200_stream_and_token_at();
    let mut stream = NativeStream::parse_build(&plain, StateLayout::Version200, true).unwrap();
    stream.version_magic = 0x80;
    stream.fit_v200_record(640);
    let mut whole = plain;
    whole.splice(at..at, [10, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(stream.write(), whole);
    let again = NativeStream::parse_build(&whole, StateLayout::Version200, true).unwrap();
    assert_eq!(again.write(), whole);
    assert_eq!(again.variables.random_state, FRESH_RANDOM_STATE);
}

#[test]
fn an_engine_v220_stream_without_the_word_still_reads() {
    let (plain, _) = v200_stream_and_token_at();
    let stream = NativeStream::parse_magic(&plain, StateLayout::Version200, 0x7F).unwrap();
    assert_eq!(stream.write(), plain);
}

#[test]
fn stamping_a_fresh_stream_v220_adds_the_word() {
    let fresh =
        || NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    for (width, word) in [(640, 10), (800, 10), (320, 5)] {
        let (plain, longer) = v200_stream_with(&[word, 0, 0, 0]);
        let stamped = fresh().with_version_magic_on(0x7F, width);
        assert_eq!(stamped.write(), longer, "{width}");
        assert_eq!(stamped.with_version_magic(0x7D).write(), plain, "{width}");
    }
    // With no screen given, the engine's default one (320 wide) is taken.
    assert_eq!(
        fresh().with_version_magic(0x7F).write(),
        v200_stream_with(&[5, 0, 0, 0]).1
    );
}

#[test]
fn a_v224_tail_is_read_whatever_its_first_word() {
    let (plain, late) = v200_stream_with(&[10, 0, 0, 0, 0, 0, 0, 0]);
    let stream = NativeStream::parse_build(&late, StateLayout::Version200, true).unwrap();
    assert_eq!(stream.write(), late);
    assert_eq!(stream.variables.random_state, FRESH_RANDOM_STATE);
    let short = NativeStream::parse_build(&plain, StateLayout::Version200, true).unwrap();
    assert_eq!(short.variables.random_state, FRESH_RANDOM_STATE);
}

#[test]
fn the_play_time_of_a_v220_save_reads() {
    use crate::save::NativeSave;
    use wolf_parsers::save_cipher::SaveHeaderRecord;
    let (_, mut state) = v200_stream_with(&[10, 0, 0, 0]);
    let mut reader = StateReader::new(&state, StateLayout::Version200);
    reader.v200_map().unwrap();
    let at = state.len() - reader.rest.len() + V200_PLAY_SECONDS_AT;
    state[at..at + 4].copy_from_slice(&803_i32.to_le_bytes());
    let header = SaveHeaderRecord {
        title_raw: RawText::from_text("T", WolfEncoding::ShiftJis).0,
        version_magic: 0x7F,
    };
    let native = NativeSave::new(header, state, [0; 3]);
    assert_eq!(native.get_int(9_000_029), Some(803));
}

/// A stored color word Game.exe wrote stays when the engine's percent is the one it stands
/// for (`25` and `-254` read as 110 and 0, which the writer would store as `26` and `-255`);
/// a changed percent is stored anew.
#[test]
fn a_stored_color_word_of_the_same_percent_is_kept() {
    let mut picture = Picture::v200(
        1,
        Raw {
            name: "",
            bytes: vec![0; 4],
            text: false,
        },
        [0, 0],
        RawText(b"\0".to_vec()),
        Raw {
            name: V200_PICTURE_RUN,
            bytes: vec![0; V200_PICTURE_REST],
            text: false,
        },
    );
    picture.raw_7d_rest.bytes.clear();
    let mut words = Vec::new();
    for value in [25, -254, 0, 25, -254, 0] {
        words.extend(i32::to_le_bytes(value));
    }
    picture.raw_240_effects = Raw {
        name: "",
        bytes: words.clone(),
        text: false,
    };
    assert_eq!(picture.rgb_color(), [110, 0, 100]);
    picture.set_rgb_color([110, 0, 100]);
    assert_eq!(picture.raw_240_effects.bytes, words);
    picture.set_rgb_color([110, 0, 150]);
    assert_eq!(picture.rgb_color(), [110, 0, 150]);
    assert_eq!(&picture.raw_240_effects.bytes[..8], &words[..8]);
}

#[test]
fn the_0x7d_layout_gives_the_message_and_choice_window_variables() {
    // (variable, byte in the record, width)
    let fields = [
        (0, 26, 4),
        (5, 141, 2),
        (6, 143, 2),
        (7, 58, 4),
        (8, 94, 4),
        (9, 149, 4),
        (10, 157, 4),
        (11, 153, 4),
        (14, 161, 1),
        (17, 46, 4),
        (18, 50, 4),
        (19, 54, 4),
    ];
    let mut stream =
        NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
    for part in &mut stream.system.parts {
        if let SystemPart::Raw(raw) = part
            && raw.name == V200_SYSTEM_RUN
        {
            for (value, &(_, at, width)) in (21i32..).zip(&fields) {
                raw.bytes[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
            }
        }
    }
    let held: std::collections::BTreeMap<u32, i32> =
        stream.system.system_variables().into_iter().collect();
    for (value, &(n, _, _)) in (21i32..).zip(&fields) {
        assert_eq!(held.get(&n), Some(&value), "variable {n}");
    }
    // Each is written where it is read.
    for (value, &(n, _, _)) in (41i32..).zip(&fields) {
        assert!(stream.system.set_system_variable(n, value), "variable {n}");
    }
    let held: std::collections::BTreeMap<u32, i32> =
        stream.system.system_variables().into_iter().collect();
    for (value, &(n, _, _)) in (41i32..).zip(&fields) {
        assert_eq!(held.get(&n), Some(&value), "variable {n}");
    }
}
