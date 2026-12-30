use super::test_support::zip;
use super::*;
use crate::files::GameFiles;
use pretty_assertions::assert_eq;

fn deflated<'a>(files: &[(&'a str, &'a [u8])]) -> Vec<u8> {
    let entries: Vec<(&[u8], &[u8], bool)> = files
        .iter()
        .map(|(name, content)| (name.as_bytes(), *content, true))
        .collect();
    zip(&entries)
}

fn root_of(paths: &[&str]) -> DataRoot {
    find_data_root(paths.iter().copied())
}

fn files_of(sideloaded: &Sideloaded) -> Vec<String> {
    let mut names = sideloaded.files.list("");
    names.sort();
    names
}

#[test]
fn the_five_topologies_find_their_data_root() {
    let cases = [
        (
            vec!["MyGame/Game.exe", "MyGame/Data/BasicData/Game.dat"],
            "MyGame/Data/",
            RootKind::Loose,
        ),
        (
            vec!["Data/BasicData/Game.dat", "Data/MapData/a.mps"],
            "Data/",
            RootKind::Loose,
        ),
        (
            vec!["BasicData/Game.dat", "MapData/a.mps"],
            "",
            RootKind::Loose,
        ),
        (
            vec!["MyGame/Game.exe", "MyGame/Data.wolf"],
            "MyGame/",
            RootKind::Archive,
        ),
        (
            vec!["Release_v1.0/Game/Data/BasicData/Game.dat"],
            "Release_v1.0/Game/Data/",
            RootKind::Loose,
        ),
    ];
    for (paths, prefix, kind) in cases {
        assert_eq!(
            root_of(&paths),
            DataRoot {
                prefix: prefix.to_owned(),
                kind
            },
            "{paths:?}"
        );
    }
}

#[test]
fn root_discovery_ignores_case_and_partial_names() {
    assert_eq!(root_of(&["g/DATA/basicdata/GAME.DAT"]).prefix, "g/DATA/");
    assert_eq!(root_of(&["g/data.WOLF"]).prefix, "g/");
    // `MyBasicData/Game.dat` and `NotData.wolf` are other names.
    assert_eq!(root_of(&["a/MyBasicData/Game.dat"]).kind, RootKind::Unknown);
    assert_eq!(root_of(&["a/NotData.wolf"]).kind, RootKind::Unknown);
    assert_eq!(root_of(&[]).prefix, "");
}

#[test]
fn the_shallowest_game_dat_and_loose_data_over_an_archive_win() {
    let paths = [
        "G/Data/AutoBackup1/BasicData/Game.dat",
        "G/Data/BasicData/Game.dat",
        "G/Data.wolf",
    ];
    assert_eq!(root_of(&paths).prefix, "G/Data/");
    assert_eq!(root_of(&paths).kind, RootKind::Loose);
    // Equal depth: the folder named Data, else the first in sorted order.
    assert_eq!(
        root_of(&["b/BasicData/Game.dat", "a/BasicData/Game.dat"]).prefix,
        "a/"
    );
    assert_eq!(
        root_of(&[
            "Editor/Data-empty/BasicData/Game.dat",
            "Editor/Data/BasicData/Game.dat",
        ])
        .prefix,
        "Editor/Data/"
    );
}

#[test]
fn wrapper_folders_of_any_depth_are_stripped() {
    let cases = [
        ("A/B/Data/BasicData/Game.dat", "A/B/Data/", RootKind::Loose),
        (
            "A/B/C/Data/BasicData/Game.dat",
            "A/B/C/Data/",
            RootKind::Loose,
        ),
        ("A/B/Game/Data.wolf", "A/B/Game/", RootKind::Archive),
        (
            "Release/Bundle/MyGame/Data.wolf",
            "Release/Bundle/MyGame/",
            RootKind::Archive,
        ),
        (
            "mygame/DATA/basicdata/game.dat",
            "mygame/DATA/",
            RootKind::Loose,
        ),
        (
            "1/2/3/4/5/6/7/8/Data/BasicData/Game.dat",
            "1/2/3/4/5/6/7/8/Data/",
            RootKind::Loose,
        ),
    ];
    for (marker, prefix, kind) in cases {
        // Beside other files of the game, as in a real archive.
        let beside = format!("{}Game.exe", parent_dir(prefix));
        let paths = [beside.as_str(), marker, "Z/readme.txt"];
        assert_eq!(
            root_of(&paths),
            DataRoot {
                prefix: prefix.to_owned(),
                kind
            },
            "{marker}"
        );
    }
}

#[test]
fn the_folder_beside_game_exe_wins_over_a_shallower_stray_copy() {
    // A stray copy one folder down is shallower than the game's own
    // `Data`, but the game is the one `Game.exe` sits beside.
    assert_eq!(
        root_of(&[
            "Backup/BasicData/Game.dat",
            "Game/Game.exe",
            "Game/Data/BasicData/Game.dat",
        ])
        .prefix,
        "Game/Data/"
    );
    assert_eq!(
        root_of(&["Other/Data.wolf", "A/B/Game/game.EXE", "A/B/Game/Data.wolf"]).prefix,
        "A/B/Game/"
    );
    // An executable inside the data folder's own parent or the root.
    assert_eq!(
        root_of(&["x/BasicData/Game.dat", "Game.exe", "BasicData/Game.dat"]).prefix,
        ""
    );
    // Without an executable the shallowest still wins, an editor's
    // `AutoBackup` copy being deeper.
    assert_eq!(
        root_of(&[
            "G/Data/AutoBackup1/BasicData/Game.dat",
            "G/Data/BasicData/Game.dat",
        ])
        .prefix,
        "G/Data/"
    );
    // With one, an `Editor.exe` is not a `Game.exe`.
    assert_eq!(
        root_of(&[
            "b/Editor.exe",
            "b/BasicData/Game.dat",
            "a/BasicData/Game.dat"
        ])
        .prefix,
        "a/"
    );
}

#[test]
fn a_game_zipped_under_wrapper_folders_loads() {
    for (marker, layout) in [
        ("A/B/Data/BasicData/Game.dat", "A/B/Data/"),
        ("A/B/C/Game/Data/BasicData/Game.dat", "A/B/C/Game/Data/"),
    ] {
        let map = format!("{layout}MapData/Map001.mps");
        let bytes = deflated(&[("A/readme.txt", b"hi"), (marker, &[1, 2, 3]), (&map, &[4])]);
        let loaded = load_zip(&bytes).unwrap();
        assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![1, 2, 3]));
        assert_eq!(loaded.files.read("MapData/Map001.mps"), Some(vec![4]));
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "MapData"].map(String::from)
        );
    }
    let bytes = deflated(&[
        ("Release/Bundle/MyGame/Game.exe", b"MZ"),
        ("Release/Bundle/MyGame/Data.wolf", b"wolf"),
        ("Release/Bundle/MyGame/SE.wolf", b"se"),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(
        files_of(&loaded),
        ["Data.wolf", "SE.wolf"].map(String::from)
    );
}

#[test]
fn paths_normalize_and_non_data_entries_are_skipped() {
    assert_eq!(normalize_path(r"a\b/c.png").as_deref(), Some("a/b/c.png"));
    assert_eq!(normalize_path("./a.png").as_deref(), Some("a.png"));
    assert_eq!(normalize_path("/a.png").as_deref(), Some("a.png"));
    for skipped in [
        "",
        "dir/",
        "../a.png",
        "a/../b.png",
        "__MACOSX/a/._b.png",
        r"..\a.png",
        "a//b.png",
        "a/./b.png",
        "/./a.png",
        "C:/a.png",
        r"C:\a.png",
        "Data/C:a.png",
        "a.png:stream",
        "a\0.png",
    ] {
        assert_eq!(normalize_path(skipped), None, "{skipped:?}");
    }
}

#[test]
fn a_nested_archive_is_stripped_to_its_data_folder() {
    let bytes = deflated(&[
        ("Release/readme.txt", b"hi"),
        ("Release/Game/Game.exe", b"MZ junk"),
        ("Release/Game/Data/BasicData/Game.dat", &[1, 2, 3]),
        ("Release/Game/Data/MapData/Map001.mps", &[4]),
        ("Release/Game/Data/Fonts.ttf", b"in-data"),
        ("Release/Game/Beside.TTF", b"beside"),
        ("Release/Game/notes.txt", b"not data"),
        ("Release/Other.otf", b"elsewhere"),
        ("Release/Game/Data/", b""),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(
        files_of(&loaded),
        ["BasicData", "Fonts.ttf", "MapData"].map(String::from)
    );
    assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![1, 2, 3]));
    assert_eq!(loaded.files.read("MapData/Map001.mps"), Some(vec![4]));
    // Only the font beside the Data folder is collected; the one in it is
    // already a file of the folder.
    assert_eq!(loaded.fonts, vec![b"beside".to_vec()]);
    assert_eq!(loaded.icon, None);
}

#[test]
fn stored_and_deflated_entries_read_alike() {
    let content: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    let bytes = zip(&[
        (b"BasicData/Game.dat", &content, true),
        (b"MapData/stored.mps", &content, false),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(
        loaded.files.read("BasicData/Game.dat"),
        Some(content.clone())
    );
    assert_eq!(loaded.files.read("MapData/stored.mps"), Some(content));
    assert_eq!(loaded.files.len(), 2);
}

#[test]
fn archive_roots_keep_the_wolf_files_for_mounting() {
    let bytes = deflated(&[
        ("Game/Game.exe", b"MZ"),
        ("Game/Data.wolf", b"wolf"),
        ("Game/SE.wolf", b"se"),
        ("Game/Extra/other.bin", b"x"),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(
        files_of(&loaded),
        ["Data.wolf", "Extra", "SE.wolf"].map(String::from)
    );
}

#[test]
fn a_container_with_no_game_is_taken_whole() {
    let loaded = load_zip(&deflated(&[("a.txt", b"1"), ("dir/b.txt", b"2")])).unwrap();
    assert_eq!(files_of(&loaded), ["a.txt", "dir"].map(String::from));
}

#[test]
fn shift_jis_and_utf8_names_decode() {
    // 画像/a.png in Shift-JIS without the UTF-8 flag, and in UTF-8.
    let sjis = encoding_rs::SHIFT_JIS
        .encode("BasicData/Game.dat")
        .0
        .into_owned();
    let (picture, _, _) = encoding_rs::SHIFT_JIS.encode("Graphic/画像.png");
    let bytes = zip(&[
        (&sjis, b"dat", true),
        (&picture, b"sjis", true),
        ("Graphic/絵.png".as_bytes(), b"utf8", true),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(
        loaded.files.read("Graphic/画像.png"),
        Some(b"sjis".to_vec())
    );
    assert_eq!(loaded.files.read("Graphic/絵.png"), Some(b"utf8".to_vec()));
}

#[test]
fn icon_png_beside_the_data_folder_beats_the_executable() {
    let bytes = deflated(&[
        ("G/Game.exe", b"MZ not a real image"),
        ("G/icon.png", b"\x89PNG icon"),
        ("G/Data/BasicData/Game.dat", b"dat"),
        ("G/Data/icon.png", b"\x89PNG inner"),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(loaded.icon, Some(b"\x89PNG icon".to_vec()));
    // The Data folder's own icon.png stays a file of the folder.
    assert_eq!(
        loaded.files.read("icon.png"),
        Some(b"\x89PNG inner".to_vec())
    );
    // Without the outer one the inner is the game's.
    let bytes = deflated(&[
        ("G/Data/BasicData/Game.dat", b"dat"),
        ("G/Data/icon.png", b"\x89PNG inner"),
    ]);
    assert_eq!(
        load_zip(&bytes).unwrap().icon,
        Some(b"\x89PNG inner".to_vec())
    );
}

/// The icons of the plan, as the paths of the listing, best first.
fn plan_icons(listing: &[String]) -> Vec<(&str, bool)> {
    import_plan(listing)
        .unwrap()
        .icons
        .iter()
        .map(|icon| (listing[icon.index].as_str(), icon.executable))
        .collect()
}

#[test]
fn a_loose_game_ico_beats_the_executable_in_the_plan_and_icon_png_beats_both() {
    // An unpacked `Data` folder: the icon files lie beside it.
    let listing = paths(&["G/Game.exe", "G/game.ICO", "G/Data/BasicData/Game.dat"]);
    assert_eq!(
        plan_icons(&listing),
        [("G/game.ICO", false), ("G/Game.exe", true)]
    );
    // The `Game.ico` is not a game file to copy.
    assert!(
        import_plan(&listing)
            .unwrap()
            .copies
            .iter()
            .all(|(_, to)| !to.to_ascii_lowercase().ends_with(".ico"))
    );
    let listing = paths(&[
        "G/Game.exe",
        "G/Game.ico",
        "G/icon.png",
        "G/Data/BasicData/Game.dat",
    ]);
    assert_eq!(
        plan_icons(&listing),
        [
            ("G/icon.png", false),
            ("G/Game.ico", false),
            ("G/Game.exe", true)
        ]
    );
}

#[test]
fn a_game_ico_beside_a_data_wolf_is_found_though_it_is_not_copied() {
    // The shape of an archive: `Game.exe`, `Game.ico` and `Data.wolf` in one folder.
    let listing = paths(&["G/Game.exe", "G/Game.ico", "G/Data.wolf"]);
    assert_eq!(
        plan_icons(&listing),
        [("G/Game.ico", false), ("G/Game.exe", true)]
    );
    assert_eq!(destinations(&listing), ["Data.wolf"]);
    // `Game.ico` before `icon.ico`.
    let listing = paths(&["G/icon.ico", "G/Game.ico", "G/Data.wolf"]);
    assert_eq!(
        plan_icons(&listing),
        [("G/Game.ico", false), ("G/icon.ico", false)]
    );
}

#[test]
fn ingest_prefers_a_loose_game_ico_to_the_executable_icon() {
    let ico = b"\x00\x00\x01\x00 the authors icon".to_vec();
    for files in [
        // Beside an unpacked `Data` folder, and beside a `Data.wolf`.
        [
            ("G/Game.exe", &b"MZ not a real image"[..]),
            ("G/Game.ico", &ico[..]),
            ("G/Data/BasicData/Game.dat", &b"dat"[..]),
        ],
        [
            ("G/Game.exe", &b"MZ not a real image"[..]),
            ("G/Game.ico", &ico[..]),
            ("G/Data.wolf", &b"archive"[..]),
        ],
    ] {
        let loaded = ingest(
            files
                .iter()
                .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec())),
            Ok,
        )
        .unwrap();
        assert_eq!(loaded.icon, Some(ico.clone()));
    }
}

#[test]
fn executables_are_never_data_files() {
    let bytes = deflated(&[
        ("Data/BasicData/Game.dat", b"dat"),
        ("Data/Tool.exe", b"MZ"),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    assert_eq!(files_of(&loaded), ["BasicData"].map(String::from));
}

/// A `Game.exe` whose resources hold an icon is harvested from inside a packed game.
#[test]
#[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
fn the_icon_of_a_game_exe_is_harvested() {
    let exe = wolf_parsers::pe_icon::fixture::synthetic_pe(b"icon image", 4, 4);
    let dat = fixture_game_dat();
    let bytes = zip(&[
        (b"Sample/Game.exe", &exe, true),
        (b"Sample/Data/BasicData/Game.dat", &dat, true),
    ]);
    let loaded = load_zip(&bytes).unwrap();
    let ico = loaded.icon.expect("an icon");
    assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
    assert!(ico.ends_with(b"icon image"));
    let files = crate::open_memory_files(loaded.files);
    assert_eq!(files.read("BasicData/Game.dat"), Some(dat));
    assert!(crate::game_title(files.as_ref()).is_some());
}

/// The same small game packed as every archive format the sideloader reads.
fn packed_games() -> Vec<(&'static str, Vec<u8>)> {
    use crate::archive_fixtures::{rar, sevenz};
    let files = [
        ("A/readme.txt", vec![9; 40]),
        ("A/Data/BasicData/Game.dat", vec![1, 2, 3]),
        ("A/Data/MapData/Map001.mps", vec![4]),
        (
            "A/Data/CommonEvent.dat",
            crate::archive_fixtures::patterned(1, 9000),
        ),
    ];
    vec![
        ("7z solid", sevenz(&files, true)),
        ("7z", sevenz(&files, false)),
        ("rar5 solid", rar(&files, rars::ArchiveVersion::Rar50, true)),
        ("rar5", rar(&files, rars::ArchiveVersion::Rar50, false)),
        ("rar4 solid", rar(&files, rars::ArchiveVersion::Rar29, true)),
    ]
}

#[test]
fn a_game_in_a_7z_or_rar_archive_loads_like_a_zipped_one() {
    for (kind, bytes) in packed_games() {
        let loaded = if kind.starts_with("7z") {
            load_7z(bytes.clone())
        } else {
            load_rar(bytes.clone())
        }
        .unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert_eq!(
            loaded.files.read("BasicData/Game.dat"),
            Some(vec![1, 2, 3]),
            "{kind}"
        );
        assert_eq!(
            loaded.files.read("MapData/Map001.mps"),
            Some(vec![4]),
            "{kind}"
        );
        assert_eq!(
            loaded.files.read("CommonEvent.dat"),
            Some(crate::archive_fixtures::patterned(1, 9000)),
            "{kind}"
        );
        assert_eq!(
            files_of(&loaded),
            ["BasicData", "CommonEvent.dat", "MapData"].map(String::from),
            "{kind}"
        );
        // The format is told from the bytes, not from a name.
        let sniffed = load_archive(&bytes).unwrap();
        assert_eq!(files_of(&sniffed), files_of(&loaded), "{kind}");
    }
}

#[test]
fn load_archive_tells_the_formats_apart_by_their_signatures() {
    let zipped = deflated(&[("BasicData/Game.dat", &[7])]);
    let loaded = load_archive(&zipped).unwrap();
    assert_eq!(loaded.files.read("BasicData/Game.dat"), Some(vec![7]));
    assert!(load_archive(&[]).is_err());
    assert!(load_archive(b"not an archive at all").is_err());
}

/// Where each block of a RAR 4 archive starts.
fn rar4_block_starts(bytes: &[u8]) -> Vec<usize> {
    let word = |at: usize| usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
    let mut starts = Vec::new();
    let mut at = 7; // past the signature
    while at < bytes.len() {
        starts.push(at);
        // Flag 0x8000: a 32-bit data size follows the 7-byte block header.
        let data = if word(at + 3) & 0x8000 == 0 {
            0
        } else {
            word(at + 7) + (word(at + 9) << 16)
        };
        at += word(at + 5) + data;
    }
    starts
}

#[test]
fn a_cut_7z_or_rar_is_an_error_not_a_panic() {
    for (kind, bytes) in packed_games() {
        let whole = load_archive(&bytes).unwrap();
        for len in 0..bytes.len() {
            let Ok(loaded) = load_archive(&bytes[..len]) else {
                continue;
            };
            assert!(kind.starts_with("rar"), "{kind} cut at {len} loaded");
            let complete = files_of(&loaded) == files_of(&whole)
                && [
                    "BasicData/Game.dat",
                    "MapData/Map001.mps",
                    "CommonEvent.dat",
                ]
                .iter()
                .all(|path| loaded.files.read(path) == whole.files.read(path));
            // A cut that only damages the end-of-archive block loads the whole game. Part of
            // it loads only from RAR 4 cut between two blocks, which no reader can tell from
            // an archive written without an end-of-archive block.
            assert!(
                complete || (kind.starts_with("rar4") && rar4_block_starts(&bytes).contains(&len)),
                "{kind} cut at {len} loaded part of the game"
            );
        }
    }
}

#[test]
fn broken_archives_are_errors_not_panics() {
    assert!(load_zip(b"").is_err());
    assert!(load_zip(b"not a zip at all").is_err());
    let bytes = deflated(&[
        ("BasicData/Game.dat", b"0123456789".repeat(50).as_slice()),
        ("MapData/a.mps", b"abc"),
    ]);
    assert!(load_zip(&bytes).is_ok());
    for len in 0..bytes.len() {
        assert!(load_zip(&bytes[..len]).is_err(), "cut at {len}");
    }
    // A directory pointing outside the file.
    let mut wild = bytes.clone();
    let eocd = wild.len() - EOCD_LEN;
    wild[eocd + 16..eocd + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(load_zip(&wild).is_err());
}

#[test]
fn unsupported_entries_are_named_in_the_error() {
    let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
    // Encrypted: bit 0 of the central directory's flags.
    let central = bytes
        .windows(4)
        .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
        .unwrap();
    bytes[central + 8] |= 1;
    let error = load_zip(&bytes).unwrap_err();
    assert!(
        error.to_string().starts_with("BasicData/Game.dat:"),
        "{error}"
    );
    // An unknown method (bzip2).
    let mut bytes = zip(&[(b"BasicData/Game.dat", b"dat", false)]);
    bytes[central + 10] = 12;
    assert!(load_zip(&bytes).unwrap_err().to_string().contains("method"));
}

#[test]
fn a_size_that_lies_is_an_error() {
    let mut bytes = deflated(&[("BasicData/Game.dat", b"0123456789".repeat(10).as_slice())]);
    let central = bytes
        .windows(4)
        .position(|window| window == CENTRAL_SIGNATURE.to_le_bytes())
        .unwrap();
    bytes[central + 24..central + 28].copy_from_slice(&5u32.to_le_bytes());
    assert!(load_zip(&bytes).is_err());
}

#[test]
fn a_renamed_data_file_beside_gamepro_is_refused_without_reading_anything() {
    let items = |names: &[&str]| -> Vec<(String, ())> {
        names.iter().map(|name| ((*name).to_owned(), ())).collect()
    };
    let read = |()| -> Result<Vec<u8>, SideloadError> { panic!("nothing is read") };
    let error = ingest(items(&["Game/GamePro.exe", "Game/Data.assets"]), read).unwrap_err();
    assert_eq!(error.to_string(), Refusal::Protected.to_string());

    let names = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        refusal_for_paths(&names(&["G\\GamePro.exe", "G\\Data.bin"])),
        Some(Refusal::Protected)
    );
    assert_eq!(
        refusal_for_paths(&names(&["G/GamePro.exe", "G/Data.bin", "G/Data.wolf"])),
        None
    );
    assert_eq!(
        refusal_for_paths(&names(&["G/Game.exe", "G/Data.bin"])),
        None
    );
}

#[test]
fn a_protected_file_that_is_not_a_font_refuses_the_game_by_its_name() {
    let names = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
    for protected in [
        "G/Data/Pic/deep/a.png.wolfx",
        "G\\Data\\Pic\\a.png.WOLFX",
        "G/Data/script.WolfX",
    ] {
        assert_eq!(
            refusal_for_paths(&names(&["G/Data/BasicData/Game.dat", protected])),
            Some(Refusal::Protected),
            "{protected}"
        );
        let items: Vec<(String, ())> = vec![(protected.to_owned(), ())];
        let read = |()| -> Result<Vec<u8>, SideloadError> { panic!("nothing is read") };
        let error = ingest(items, read).unwrap_err();
        assert_eq!(error.to_string(), Refusal::Protected.to_string());
    }
    // A wrapped font does not refuse the game.
    assert_eq!(
        refusal_for_paths(&names(&[
            "G/Data/BasicData/Game.dat",
            "G/Data/Fonts/a.ttf.wolfx",
            "G/Data/Fonts/b.OTF.WOLFX",
            "G/Data/Fonts/c.ttc.wolfx",
        ])),
        None
    );
}

#[test]
fn a_wrapped_font_is_ingested_untouched_and_collected_when_beside_the_data_folder() {
    let wrapped = b"WOLFX\x00\x01\x02".to_vec();
    let items = vec![
        ("G/Data/BasicData/Game.dat".to_owned(), b"dat".to_vec()),
        ("G/Data/Fonts/a.ttf.wolfx".to_owned(), wrapped.clone()),
        ("G/Fancy.otf.wolfx".to_owned(), wrapped.clone()),
    ];
    let loaded = ingest(items, Ok).unwrap();
    assert_eq!(
        loaded.files.read("Fonts/a.ttf.wolfx"),
        Some(wrapped.clone()),
        "the bytes are kept as they are"
    );
    // The wrapped font beside the Data folder is the game's own font, kept as it is: the font
    // library unwraps it in memory. The one inside `Data` is already a file of the folder.
    assert_eq!(loaded.fonts, vec![wrapped]);
}

#[test]
fn a_payload_with_the_protected_magic_refuses_the_game_unless_it_is_a_font() {
    let wrapped = b"WOLFX\x00\x01\x02".to_vec();
    let items = |name: &str| {
        vec![
            ("G/Data/BasicData/Game.dat".to_owned(), b"dat".to_vec()),
            (format!("G/Data/{name}"), wrapped.clone()),
        ]
    };
    let error = ingest(items("Pic/a.png"), Ok).unwrap_err();
    assert_eq!(error.to_string(), Refusal::Protected.to_string());
    // A font name does not make the game protected: a wrapped font is decoded only in memory
    // for text rendering and never written out. Wrapped non-fonts stay refused.
    assert!(ingest(items("Fonts/a.ttf"), Ok).is_ok());
    assert!(ingest(items("Fonts/a.otf.wolfx"), Ok).is_ok());
}

#[test]
fn a_folder_of_a_renamed_protected_archive_is_refused_by_its_names() {
    let root = std::env::temp_dir().join(format!("easywolf-pro-{}", std::process::id()));
    let game = root.join("MyGame");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("GamePro.exe"), b"MZ").unwrap();
    std::fs::write(game.join("Data.assets"), b"opaque").unwrap();
    assert_eq!(disk_refusal(&root), Some(Refusal::Protected));
    assert!(locate_game_dir(&root).is_none());

    std::fs::write(game.join("Data.wolf"), b"x").unwrap();
    assert_eq!(disk_refusal(&root), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_what_the_game_uses_of_a_folder_is_needed() {
    let paths: Vec<String> = [
        "Dist/Editor.exe",                   // 0: not the game's
        "Dist/Game/Game.exe",                // 1: may hold the icon
        "Dist/Game/Other.exe",               // 2: may hold it too
        "Dist/Game/Font.ttf",                // 3: beside the Data folder
        "Dist/Game/Extras/big.bin",          // 4: not data
        "Dist/Game/Data/BasicData/Game.dat", // 5
        "Dist/Game/Data/Extra/tool.exe",     // 6: an executable below
        "Dist/Game/Data/MapData/a.mps",      // 7
        "Dist/Game/icon.png",                // 8
        "__MACOSX/x",                        // 9
        "Dist/Game/Data/",                   // 10: a folder
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(needed_entries(&paths), vec![1, 2, 3, 5, 7, 8]);
    // Without a game nothing is worth reading.
    let none: Vec<String> = ["a/b.txt", "a/Game.exe"].map(String::from).to_vec();
    assert_eq!(needed_entries(&none), Vec::<usize>::new());
    assert_eq!(needed_entries(&[]), Vec::<usize>::new());
}

#[test]
fn folder_entries_go_through_the_same_discovery() {
    let items = vec![
        ("Game/Data/BasicData/Game.dat".to_owned(), vec![1u8]),
        (r"Game\Data\MapData\a.mps".to_owned(), vec![2]),
        ("Game/Game.exe".to_owned(), vec![3]),
        ("Game/icon.png".to_owned(), vec![4]),
    ];
    let loaded = ingest(items, Ok).unwrap();
    assert_eq!(
        files_of(&loaded),
        ["BasicData", "MapData"].map(String::from)
    );
    assert_eq!(loaded.icon, Some(vec![4]));
    assert!(ingest(Vec::<(String, Vec<u8>)>::new(), Ok).is_err());
}

/// The blank project's `Game.dat`, titled "`EasyWolf` Blank Project" (checked in).
fn fixture_game_dat() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat");
    std::fs::read(path).unwrap()
}

/// A fresh empty directory under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-sideload-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn slugs_are_lower_case_ascii_runs() {
    assert_eq!(slugify("Fixture Game"), "fixture-game");
    assert_eq!(slugify("  Sample_Game (v1.2)! "), "sample-game-v1-2");
    assert_eq!(slugify("星降る庭"), "");
    assert_eq!(slugify("---"), "");
}

#[test]
fn a_folder_is_described_by_its_game_dat() {
    let temp = TempDir::new();
    temp.write("Fixture Game/Data/BasicData/Game.dat", &fixture_game_dat());
    temp.write("Fixture Game/Data/MapData/a.mps", b"map");
    temp.write("Fixture Game/icon.png", b"png");
    let path = temp.0.join("Fixture Game");
    assert_eq!(
        GameDescriptor::from_dir(&path),
        Some(GameDescriptor {
            title: "EasyWolf Blank Project".to_owned(),
            slug: "fixture-game".to_owned(),
            icon: Some(b"png".to_vec()),
            source_path: path,
            is_archive: false,
            engine_version: "WOLF RPG v3.50".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
    );
}

#[test]
fn an_unextracted_7z_or_rar_is_an_installable_card() {
    let temp = TempDir::new();
    let seven = temp.write("Fixture Game.7z", b"7z");
    let rar = temp.write("Other v1.2.RAR", b"rar");
    assert_eq!(
        GameDescriptor::from_unextracted_archive(&seven),
        Some(GameDescriptor {
            title: "Fixture Game".to_owned(),
            slug: "fixture-game".to_owned(),
            icon: None,
            source_path: seven,
            is_archive: true,
            engine_version: "Archive (.7z)".to_owned(),
            game_version: None,
            is_installable: true,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
    );
    let card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
    assert_eq!(
        (
            card.title.as_str(),
            card.slug.as_str(),
            card.engine_version.as_str()
        ),
        ("Other (v1.2)", "other-v1-2", "Archive (.rar)")
    );
}

#[test]
fn humanize_slug_title_cases_kebab_and_snake_slugs() {
    for (raw, want) in [
        ("lantern-keepers-silver-gate", "Lantern Keepers Silver Gate"),
        ("some_snake_case_game", "Some Snake Case Game"),
        (
            "paper-lantern-maiden-and-the-lost",
            "Paper Lantern Maiden and the Lost",
        ),
        ("the-last-stand", "The Last Stand"),
    ] {
        assert_eq!(humanize_slug(raw), want, "{raw}");
    }
}

#[test]
fn humanize_slug_formats_version_tokens() {
    for (raw, want) in [
        ("quiet-orchard-keeper-v1-05", "Quiet Orchard Keeper (v1.05)"),
        ("quiet_orchard_keeper_v1_05", "Quiet Orchard Keeper (v1.05)"),
        ("lamp-seller-v0-85t", "Lamp Seller (v0.85t)"),
        ("pennys-adventure-ver1-4-002", "Pennys Adventure (v1.4)"),
        ("Other v1.2", "Other (v1.2)"),
        ("tiny-quest-v2", "Tiny Quest (v2)"),
        ("tiny-quest-Ver.1.05", "Tiny Quest (v1.05)"),
        ("tiny-quest-version-3-1", "Tiny Quest (v3.1)"),
        ("tiny-quest-v1-2-3", "Tiny Quest (v1.2.3)"),
    ] {
        assert_eq!(humanize_slug(raw), want, "{raw}");
    }
}

#[test]
fn humanize_slug_does_not_mistake_words_for_versions() {
    assert_eq!(humanize_slug("vampire-vault-2"), "Vampire Vault 2");
    assert_eq!(humanize_slug("very-good-game"), "Very Good Game");
}

#[test]
fn humanize_slug_keeps_existing_capitals_cjk_and_authored_titles() {
    for (raw, want) in [
        ("Fixture Game", "Fixture Game"),
        ("Wolfarl's Sample Game", "Wolfarl's Sample Game"),
        ("WOLF-rpg-demo", "WOLF Rpg Demo"),
        ("星の庭-v1-02", "星の庭 (v1.02)"),
        ("ゲーム_体験版", "ゲーム 体験版"),
        ("Game (Final)", "Game (Final)"),
        ("Game (v1.2)", "Game (v1.2)"),
        ("", ""),
        ("---", "---"),
    ] {
        assert_eq!(humanize_slug(raw), want, "{raw:?}");
    }
}

#[test]
fn the_game_version_is_deduced_from_the_name_of_the_folder_or_archive() {
    for (stem, want) in [
        ("Keeper_of_the_Orchard_1.01_DEMO", Some("v1.01")),
        ("Sample_Game_v2.0", Some("v2.0")),
        ("quiet-orchard-keeper-v1-05", Some("v1.05")),
        ("Game Ver.1.4.2", Some("v1.4.2")),
        ("ゲーム (v1.2)", Some("v1.2")),
        ("lamp-seller-v0-85t", Some("v0.85t")),
        ("SampleGame", None),
        ("Ox", None),
        ("very-good-game", None),
        ("vampire-vault-2", None),
        ("Report_2024.11.05", None),
        ("", None),
    ] {
        assert_eq!(deduce_game_version(stem).as_deref(), want, "{stem:?}");
    }
}

#[test]
fn a_card_starts_with_the_version_of_its_name_and_the_player_may_replace_it() {
    let temp = TempDir::new();
    let rar = temp.write("Sample_Game_v2.0.rar", b"rar");
    let mut card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
    assert_eq!(card.game_version.as_deref(), Some("v2.0"));
    let plain = temp.write("Ox.7z", b"7z");
    let plain = GameDescriptor::from_unextracted_archive(&plain).unwrap();
    assert_eq!(plain.game_version, None);

    let folder = GameDescriptor::new(
        Path::new("games/Keeper_of_the_Orchard_1.01_DEMO"),
        None,
        None,
        false,
        "WOLF RPG".to_owned(),
    );
    assert_eq!(folder.game_version.as_deref(), Some("v1.01"));
    let zip = GameDescriptor::new(
        Path::new("games/Keeper_v1.01.zip"),
        None,
        None,
        true,
        "WOLF RPG".to_owned(),
    );
    assert_eq!(zip.game_version.as_deref(), Some("v1.01"));

    let metadata = crate::game_metadata::GameMetadata {
        version: Some("v9".to_owned()),
        ..Default::default()
    };
    metadata.apply(&mut card);
    assert_eq!(card.game_version.as_deref(), Some("v9"));
}

#[test]
fn a_game_without_a_title_is_titled_by_its_humanized_name_but_keeps_the_raw_slug() {
    let temp = TempDir::new();
    let rar = temp.write("quiet-orchard-keeper-v1-05.rar", b"rar");
    let card = GameDescriptor::from_unextracted_archive(&rar).unwrap();
    assert_eq!(card.title, "Quiet Orchard Keeper (v1.05)");
    assert_eq!(card.slug, "quiet-orchard-keeper-v1-05");

    let untitled = GameDescriptor::new(
        Path::new("lamp-seller-v0-85t"),
        None,
        None,
        false,
        String::new(),
    );
    assert_eq!(untitled.title, "Lamp Seller (v0.85t)");
    assert_eq!(untitled.slug, "lamp-seller-v0-85t");
    let titled = GameDescriptor::new(
        Path::new("lamp-seller-v0-85t"),
        Some("my-title".to_owned()),
        None,
        false,
        String::new(),
    );
    assert_eq!(titled.title, "my-title");
}

#[test]
fn only_7z_and_rar_files_become_installable_cards() {
    let temp = TempDir::new();
    let zip = temp.write("a.zip", b"zip");
    let text = temp.write("b.txt", b"txt");
    let bare = temp.write("7z", b"x");
    assert_eq!(GameDescriptor::from_unextracted_archive(&zip), None);
    assert_eq!(GameDescriptor::from_unextracted_archive(&text), None);
    assert_eq!(GameDescriptor::from_unextracted_archive(&bare), None);
    assert_eq!(
        GameDescriptor::from_unextracted_archive(&temp.0.join("missing.7z")),
        None
    );
}

#[test]
fn a_game_dat_titled_by_its_suffix_field_names_the_folder() {
    let bytes = wolf_parsers::game_dat::game_dat_with_titles("", " 箱庭の時計屋 ");
    assert_eq!(game_dat_title(&bytes).as_deref(), Some("箱庭の時計屋"));
    let bytes = wolf_parsers::game_dat::game_dat_with_titles("", "");
    assert_eq!(game_dat_title(&bytes), None);
}

#[test]
fn the_settings_of_a_game_dat_name_the_engine_version() {
    use wolf_parsers::game_dat::game_dat_with_era;
    // (settings length, UTF-8, footer byte) -> the editor generation.
    for (len, utf8, footer, label) in [
        (0x14, false, 0xC2, "WOLF RPG v2.00"),
        (0x15, false, 0xC3, "WOLF RPG v2.10"),
        (0x16, false, 0xC4, "WOLF RPG v2.24"),
        (0x26, true, 0xC4, "WOLF RPG v3.00"),
        (0x20, true, 0xC4, "WOLF RPG v3.00"),
        (0x23, true, 0xC4, "WOLF RPG v3.31"),
        (0x29, true, 0xC4, "WOLF RPG v3.50"),
        (0x2B, true, 0xC4, "WOLF RPG v3.70"),
        // A Shift-JIS v3 game is still v3: the length decides before the encoding.
        (0x23, false, 0xC4, "WOLF RPG v3.31"),
        // Any other UTF-8 file is the v3.00 family.
        (0x24, true, 0xC4, "WOLF RPG v3.00"),
    ] {
        let bytes = game_dat_with_era(len, utf8, footer);
        assert_eq!(
            detect_engine_version(Some(&bytes), None),
            label,
            "settings {len:#x}"
        );
    }
}

#[test]
fn the_header_of_a_packed_archive_names_the_engine_version() {
    let mut header = vec![0u8; 64];
    header[..4].copy_from_slice(b"DX\x08\x00");
    for (crypt_version, label) in [
        (0x15E_u32, "WOLF RPG v3.50"),
        (0x14B, "WOLF RPG v3.31"),
        (0x12C, "WOLF RPG v3.00"),
        (0x000, "WOLF RPG v2.24"),
    ] {
        header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
        assert_eq!(detect_engine_version(None, Some(&header)), label);
    }
}

#[test]
fn an_unreadable_game_keeps_the_generic_engine_label() {
    assert_eq!(detect_engine_version(None, None), "WOLF RPG");
    assert_eq!(
        detect_engine_version(Some(b"not a game dat"), Some(b"nor an archive")),
        "WOLF RPG"
    );
}

#[test]
fn a_described_folder_carries_its_engine_version() {
    use wolf_parsers::game_dat::game_dat_with_era;
    let temp = TempDir::new();
    temp.write(
        "Loose/BasicData/Game.dat",
        &game_dat_with_era(0x29, true, 0xC4),
    );
    let loose = GameDescriptor::from_dir(&temp.0.join("Loose")).unwrap();
    assert_eq!(loose.engine_version, "WOLF RPG v3.50");

    let mut header = vec![0u8; 64];
    header[..4].copy_from_slice(b"DX\x08\x00");
    header[44..48].copy_from_slice(&(0x14B_u32 << 16).to_le_bytes());
    temp.write("Packed/Data.wolf", &header);
    let packed = GameDescriptor::from_dir(&temp.0.join("Packed")).unwrap();
    assert_eq!(packed.engine_version, "WOLF RPG v3.31");

    temp.write("Split/BasicData.wolf", &header);
    let split = GameDescriptor::from_dir(&temp.0.join("Split")).unwrap();
    assert_eq!(split.engine_version, "WOLF RPG v3.31");

    temp.write("Broken/Data.wolf", b"x");
    let broken = GameDescriptor::from_dir(&temp.0.join("Broken")).unwrap();
    assert_eq!(broken.engine_version, "WOLF RPG");
}

#[test]
fn a_folder_without_a_title_is_named_by_its_stem() {
    let temp = TempDir::new();
    // A game packed in `Data.wolf`, or whose `Game.dat` does not parse.
    temp.write("Packed/Data.wolf", b"x");
    temp.write("Broken/BasicData/Game.dat", b"not a game dat");
    for (name, slug) in [("Packed", "packed"), ("Broken", "broken")] {
        let described = GameDescriptor::from_dir(&temp.0.join(name)).unwrap();
        assert_eq!(
            (described.title.as_str(), described.slug.as_str()),
            (name, slug)
        );
        assert_eq!(described.icon, None);
    }
    // No game at all.
    temp.write("Docs/readme.txt", b"x");
    assert_eq!(GameDescriptor::from_dir(&temp.0.join("Docs")), None);
    assert_eq!(GameDescriptor::from_dir(&temp.0.join("Missing")), None);
}

#[test]
fn a_folder_of_a_title_with_no_latin_letters_keeps_a_slug() {
    let temp = TempDir::new();
    temp.write("星降る庭/BasicData/Game.dat", &fixture_game_dat());
    let described = GameDescriptor::from_dir(&temp.0.join("星降る庭")).unwrap();
    // The folder's name has none, the title's do.
    assert_eq!(described.slug, "easywolf-blank-project");
    temp.write("ゲーム/Data.wolf", b"x");
    let described = GameDescriptor::from_dir(&temp.0.join("ゲーム")).unwrap();
    assert_eq!(described.slug, "game");
}

#[test]
fn the_five_topologies_are_found_on_disk() {
    let cases = [
        ("a/MyGame/Game.exe", "a/MyGame/Data/BasicData/Game.dat"),
        ("b/Data/x.txt", "b/Data/BasicData/Game.dat"),
        ("c/x.txt", "c/BasicData/Game.dat"),
        ("d/MyGame/Game.exe", "d/MyGame/Data.wolf"),
        (
            "e/Release_v1.0/Game/Game.exe",
            "e/Release_v1.0/Game/Data/BasicData/Game.dat",
        ),
    ];
    let temp = TempDir::new();
    for (other, marker) in cases {
        temp.write(other, b"x");
        temp.write(marker, b"x");
    }
    let found = |top: &str| locate_game_dir(&temp.0.join(top)).unwrap();
    let (a, b, c) = (found("a"), found("b"), found("c"));
    assert_eq!(a.data_dir, temp.0.join("a/MyGame/Data"));
    assert_eq!(
        a.game_dirs,
        [temp.0.join("a/MyGame"), temp.0.join("a/MyGame/Data")]
    );
    assert_eq!(
        (a.kind, b.kind, c.kind),
        (RootKind::Loose, RootKind::Loose, RootKind::Loose)
    );
    assert_eq!(b.data_dir, temp.0.join("b/Data"));
    assert_eq!(c.data_dir, temp.0.join("c"));
    assert_eq!(c.game_dirs, [temp.0.join("c")]);
    let d = found("d");
    assert_eq!(
        (d.data_dir, d.kind),
        (temp.0.join("d/MyGame"), RootKind::Archive)
    );
    assert_eq!(found("e").data_dir, temp.0.join("e/Release_v1.0/Game/Data"));
}

#[test]
fn the_search_is_case_blind_shallowest_first_and_bounded() {
    let temp = TempDir::new();
    // An editor's backup copy is deeper than the game.
    temp.write("g/DATA/basicdata/GAME.DAT", b"x");
    temp.write("g/DATA/AutoBackup/Data/BasicData/Game.dat", b"x");
    assert_eq!(
        locate_game_dir(&temp.0.join("g")).unwrap().data_dir,
        temp.0.join("g/DATA")
    );
    // Too deep: more than MAX_SEARCH_DEPTH folders down.
    temp.write("deep/1/2/3/4/5/6/7/8/9/BasicData/Game.dat", b"x");
    assert_eq!(locate_game_dir(&temp.0.join("deep")), None);
    temp.write("ok/1/2/3/4/5/6/7/8/BasicData/Game.dat", b"x");
    assert!(locate_game_dir(&temp.0.join("ok")).is_some());
    // A release folder wrapped in a few more folders is found.
    temp.write("wrapped/Release/Bundle/MyGame/Game.exe", b"x");
    temp.write("wrapped/Release/Bundle/MyGame/Data.wolf", b"x");
    let wrapped = locate_game_dir(&temp.0.join("wrapped")).unwrap();
    assert_eq!(
        (wrapped.data_dir, wrapped.kind),
        (
            temp.0.join("wrapped/Release/Bundle/MyGame"),
            RootKind::Archive
        )
    );
}

#[test]
fn the_icon_comes_from_the_png_else_the_executable() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Game.dat", b"x");
    assert_eq!(dir_icon(&temp.0.join("Game")), None);
    temp.write("Game/Game.exe", b"MZ not a pe");
    assert_eq!(dir_icon(&temp.0.join("Game")), None);
    temp.write("Game/Icon.PNG", b"png");
    assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"png".to_vec()));
    let described = GameDescriptor::from_dir(&temp.0.join("Game")).unwrap();
    assert_eq!(described.icon, Some(b"png".to_vec()));
}

#[test]
fn a_loose_game_ico_beside_the_exe_is_the_icon() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Game.dat", b"x");
    temp.write("Game/Game.exe", b"MZ not a pe");
    temp.write("Game/Game.ico", b"ico");
    assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"ico".to_vec()));
    let described = GameDescriptor::from_dir(&temp.0.join("Game")).unwrap();
    assert_eq!(described.icon, Some(b"ico".to_vec()));
    // The name is matched whatever its case.
    temp.write("Other/Data/BasicData/Game.dat", b"x");
    temp.write("Other/GAME.ICO", b"upper");
    assert_eq!(dir_icon(&temp.0.join("Other")), Some(b"upper".to_vec()));
}

#[test]
fn an_icon_png_beats_a_game_ico_and_a_game_ico_beats_an_import_sidecar() {
    let temp = TempDir::new();
    temp.write("Game/Data/BasicData/Game.dat", b"x");
    temp.write("Game/icon.ico", b"sidecar");
    assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"sidecar".to_vec()));
    temp.write("Game/Game.ico", b"loose");
    assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"loose".to_vec()));
    temp.write("Game/icon.png", b"png");
    assert_eq!(dir_icon(&temp.0.join("Game")), Some(b"png".to_vec()));
}

#[test]
fn a_loose_game_ico_in_a_zip_is_the_icon_before_the_exe() {
    let temp = TempDir::new();
    let dat = fixture_game_dat();
    let path = temp.write(
        "Ico Game.zip",
        &zip(&[
            (b"Ico/Data/BasicData/Game.dat", &dat, true),
            (b"Ico/Game.exe", b"MZ not a pe", false),
            (b"Ico/Game.ico", b"ico", false),
        ]),
    );
    assert_eq!(
        GameDescriptor::from_zip(&path).and_then(|game| game.icon),
        Some(b"ico".to_vec())
    );
    let with_png = temp.write(
        "Png Game.zip",
        &zip(&[
            (b"Png/Data/BasicData/Game.dat", &dat, true),
            (b"Png/Game.ico", b"ico", false),
            (b"Png/icon.png", b"png", false),
        ]),
    );
    assert_eq!(
        GameDescriptor::from_zip(&with_png).and_then(|game| game.icon),
        Some(b"png".to_vec())
    );
}

#[test]
fn the_icon_of_a_folder_is_the_games_exe() {
    let temp = TempDir::new();
    temp.write(
        "Game.exe",
        &wolf_parsers::pe_icon::fixture::synthetic_pe(b"icon image", 4, 4),
    );
    temp.write("Data/BasicData/Game.dat", &fixture_game_dat());
    let described = GameDescriptor::from_dir(&temp.0).unwrap();
    assert_eq!(&described.icon.expect("an icon")[..6], &[0, 0, 1, 0, 1, 0]);
    assert!(!described.title.is_empty());
}

#[test]
fn a_zip_is_described_from_its_directory_and_two_entries() {
    let temp = TempDir::new();
    let dat = fixture_game_dat();
    let path = temp.write(
        "Sample Game.zip",
        &zip(&[
            (b"Sample/Data/BasicData/Game.dat", &dat, true),
            (b"Sample/Data/MapData/big.mps", &[7; 4096], false),
            (b"Sample/icon.png", b"png", false),
        ]),
    );
    assert_eq!(
        GameDescriptor::from_zip(&path),
        Some(GameDescriptor {
            title: "EasyWolf Blank Project".to_owned(),
            slug: "sample-game".to_owned(),
            icon: Some(b"png".to_vec()),
            source_path: path.clone(),
            is_archive: true,
            engine_version: "WOLF RPG v3.50".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        })
    );
    // A damaged entry that is not read does not matter.
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.windows(4).position(|w| w == [7, 7, 7, 7]).unwrap();
    bytes[at..at + 4].fill(0);
    let damaged = temp.write("Other.zip", &bytes);
    assert_eq!(
        GameDescriptor::from_zip(&damaged).map(|game| game.title),
        Some("EasyWolf Blank Project".to_owned())
    );
}

#[test]
fn a_zip_without_a_game_or_a_title_falls_back() {
    let temp = TempDir::new();
    let none = temp.write("none.zip", &zip(&[(b"readme.txt", b"hi", true)]));
    assert_eq!(GameDescriptor::from_zip(&none), None);
    assert_eq!(GameDescriptor::from_zip(&temp.0.join("missing.zip")), None);
    let junk = temp.write("junk.zip", b"not a zip");
    assert_eq!(GameDescriptor::from_zip(&junk), None);
    let packed = temp.write("Packed Game.zip", &zip(&[(b"Data.wolf", b"x", false)]));
    let described = GameDescriptor::from_zip(&packed).unwrap();
    assert_eq!(
        (
            described.title.as_str(),
            described.slug.as_str(),
            described.icon
        ),
        ("Packed Game", "packed-game", None)
    );
}

#[test]
fn a_zips_directory_is_read_from_its_end_alone() {
    let bytes = deflated(&[
        ("BasicData/Game.dat", b"0123456789".repeat(50).as_slice()),
        ("MapData/a.mps", b"abc"),
    ]);
    let from_bytes = read_zip_directory(&bytes).unwrap();
    let mut cursor = std::io::Cursor::new(&bytes);
    let from_reader = read_zip_directory_from(&mut cursor).unwrap();
    assert_eq!(from_reader, from_bytes);
    for entry in &from_reader {
        assert_eq!(
            read_zip_entry_from(&mut cursor, entry).unwrap(),
            read_zip_entry(&bytes, entry).unwrap()
        );
    }
    for len in 0..bytes.len() {
        let mut cut = std::io::Cursor::new(&bytes[..len]);
        let outcome = read_zip_directory_from(&mut cut).and_then(|entries| {
            entries
                .iter()
                .try_for_each(|entry| read_zip_entry_from(&mut cut, entry).map(drop))
        });
        assert!(outcome.is_err(), "cut at {len}");
    }
}

#[test]
fn a_zip_file_on_disk_is_loaded_like_its_bytes() {
    let temp = TempDir::new();
    let bytes = deflated(&[
        ("Data/BasicData/Game.dat", b"dat"),
        ("Data/MapData/a.mps", b"m"),
    ]);
    let path = temp.write("game.zip", &bytes);
    let loaded = open_zip_file(&path).unwrap();
    assert_eq!(files_of(&loaded), files_of(&load_zip(&bytes).unwrap()));
    assert_eq!(
        files_of(&loaded),
        ["BasicData", "MapData"].map(String::from)
    );
    let missing = open_zip_file(&temp.0.join("missing.zip")).unwrap_err();
    assert!(missing.to_string().contains("missing.zip"), "{missing}");
    let junk = temp.write("junk.zip", b"nope");
    assert!(open_zip_file(&junk).is_err());
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|path| (*path).to_owned()).collect()
}

/// The WOLF editor package: the game, a sample game in `Extras/`, and
/// blank project templates that hold `Data` folders only.
const EDITOR_PACKAGE: [&str; 11] = [
    "editor_package/Game.exe",
    "editor_package/Data/BasicData/Game.dat",
    "editor_package/Data/MapData/a.mps",
    "editor_package/Data/AutoBackup1/BasicData/Game.dat",
    "editor_package/Extras/SaveMapEvPos(Dev)/Game.exe",
    "editor_package/Extras/SaveMapEvPos(Dev)/Data/BasicData/Game.dat",
    "editor_package/Extras/SaveMapEvPos(Dev)/Data/MapData/b.mps",
    "editor_package/Extras/SaveMapEvPos(Dev)/Data/AutoBackup1/BasicData/Game.dat",
    "editor_package/Other Data Collection/(Blank Data [With Base System])/Data/BasicData/Game.dat",
    "editor_package/Other Data Collection/(Completely Blank Data)/Data/BasicData/Game.dat",
    "editor_package/Other Data Collection/(Completely Blank Data)/Data/AutoBackup1/BasicData/Game.dat",
];

#[test]
fn a_game_bundling_other_games_inside_its_folder_is_one_game() {
    assert_eq!(game_count(&paths(&EDITOR_PACKAGE)), 1);
}

#[test]
fn the_outer_game_is_found_whatever_the_case_and_separators() {
    let listing = paths(&[
        "Pack\\Game.exe",
        "Pack\\Data\\BasicData\\Game.dat",
        "pack\\extras\\Sample\\Game.exe",
        "pack\\extras\\Sample\\Data\\BasicData\\Game.dat",
    ]);
    assert_eq!(game_count(&listing), 1);
}

#[test]
fn two_sibling_games_are_still_two() {
    let listing = paths(&[
        "Games/One/Game.exe",
        "Games/One/Data/BasicData/Game.dat",
        "Games/Two/Game.exe",
        "Games/Two/Data/BasicData/Game.dat",
    ]);
    assert_eq!(game_count(&listing), 2);
}

#[test]
fn a_bundling_game_beside_an_unrelated_game_is_still_two() {
    let mut listing = paths(&EDITOR_PACKAGE);
    listing.extend(paths(&[
        "other_game/Game.exe",
        "other_game/Data/BasicData/Game.dat",
    ]));
    assert_eq!(game_count(&listing), 3);
    // Even when the third game sits in no folder of the first.
    let listing = paths(&[
        "a/Game.exe",
        "a/Data/BasicData/Game.dat",
        "a/Extras/Game.exe",
        "a/Extras/Data/BasicData/Game.dat",
        "b/Game.exe",
        "b/Data/BasicData/Game.dat",
    ]);
    assert_eq!(game_count(&listing), 3);
}

#[test]
fn a_folder_that_only_starts_with_the_others_name_is_not_inside_it() {
    let listing = paths(&[
        "game/Game.exe",
        "game/Data/BasicData/Game.dat",
        "game2/Game.exe",
        "game2/Data/BasicData/Game.dat",
    ]);
    assert_eq!(game_count(&listing), 2);
}

#[test]
fn a_bundled_game_without_an_executable_changes_nothing() {
    let listing = paths(&[
        "Game/Game.exe",
        "Game/Data/BasicData/Game.dat",
        "Game/Other Data Collection/Blank/Data/BasicData/Game.dat",
    ]);
    assert_eq!(game_count(&listing), 1);
    let siblings = paths(&[
        "Games/One/Game.exe",
        "Games/One/Data/BasicData/Game.dat",
        "Games/Two/Game.exe",
        "Games/Two/Data/BasicData/Game.dat",
        "Games/Two/Blank/Data/BasicData/Game.dat",
    ]);
    assert_eq!(game_count(&siblings), 2);
}

/// The destinations `import_plan` gives the files of `listing`, by listing order.
fn destinations(listing: &[String]) -> Vec<String> {
    import_plan(listing)
        .unwrap()
        .copies
        .into_iter()
        .map(|(_, destination)| destination)
        .collect()
}

#[test]
fn a_soundfont_in_the_data_folder_is_copied_with_it_and_one_beside_it_is_too() {
    let loose = paths(&[
        "Dist/Game/Game.exe",
        "Dist/Game/Data/BasicData/Game.dat",
        "Dist/Game/Data/Piano.SF2",
        "Dist/Game/Data/Music/Organ.sf2",
        "Dist/Game/GM.sf2",
        "Dist/Game/Extras/Other.sf2",
        "Dist/Other.sf2",
        "Dist/Game/readme.txt",
    ]);
    assert_eq!(
        destinations(&loose),
        [
            "Data/BasicData/Game.dat",
            "Data/Piano.SF2",
            "Data/Music/Organ.sf2",
            "GM.sf2"
        ]
    );
}

#[test]
fn a_basic_data_archive_names_the_data_root_like_a_data_wolf() {
    let root = |list: &[&str]| find_data_root(list.iter().copied());
    assert_eq!(
        root(&["Data/BasicData.wolf", "Data/MapData.wolf"]),
        DataRoot {
            prefix: "Data/".to_owned(),
            kind: RootKind::Archive
        }
    );
    assert_eq!(
        root(&["MyGame/Game.exe", "MyGame/Data/BasicData.wolf"]),
        DataRoot {
            prefix: "MyGame/Data/".to_owned(),
            kind: RootKind::Archive
        }
    );
    assert_eq!(
        root(&["BasicData.wolf"]),
        DataRoot {
            prefix: String::new(),
            kind: RootKind::Archive
        }
    );
}

#[test]
fn a_basic_data_archive_makes_a_game_that_is_needed_and_counted() {
    let listing = paths(&[
        "Game/Game.exe",
        "Game/Data/BasicData.wolf",
        "Game/Data/MapData.wolf",
    ]);
    assert_eq!(needed_entries(&listing), [0, 1, 2]);
    assert_eq!(game_count(&listing), 1);
    let two = paths(&["a/Data/BasicData.wolf", "b/Data/BasicData.wolf"]);
    assert_eq!(game_count(&two), 2);
}

#[test]
fn locate_game_dir_finds_a_folder_holding_a_basic_data_archive() {
    let temp = TempDir::new();
    temp.write("g/MyGame/Game.exe", b"x");
    temp.write("g/MyGame/Data/BasicData.wolf", b"x");
    temp.write("g/MyGame/Data/MapData.wolf", b"x");
    let found = locate_game_dir(&temp.0.join("g")).expect("a game");
    assert_eq!(found.kind, RootKind::Archive);
    assert_eq!(found.data_dir, temp.0.join("g/MyGame/Data"));
}

#[test]
fn fonts_beside_a_basic_data_archive_are_not_stray() {
    let archive = paths(&[
        "Game/Game.exe",
        "Game/Data/BasicData.wolf",
        "Game/Data/keifont.ttf",
        "Game/Data/Other.OTF",
        "Game/Data/readme.txt",
    ]);
    assert_eq!(
        destinations(&archive),
        ["BasicData.wolf", "keifont.ttf", "Other.OTF"]
    );
}

#[test]
fn fonts_in_a_container_root_are_fonts_not_data() {
    let layout = Layout::new(find_data_root([
        "wrapped/Game.exe",
        "wrapped/Data.wolf",
        "wrapped/Bold.ttf",
    ]));
    assert!(matches!(layout.role("wrapped/Bold.ttf"), Some(Role::Font)));
    assert!(matches!(
        layout.role("wrapped/Data.wolf"),
        Some(Role::Data("Data.wolf"))
    ));
}

#[test]
fn wrapped_fonts_in_a_container_root_are_fonts_and_other_wrapped_files_are_not() {
    let layout = Layout::new(find_data_root([
        "wrapped/Game.exe",
        "wrapped/Data.wolf",
        "wrapped/Bold.ttf.wolfx",
    ]));
    for font in [
        "wrapped/Bold.ttf.wolfx",
        "wrapped/Light.OTF.WOLFX",
        "wrapped/Fancy.ttc.wolfx",
    ] {
        assert!(matches!(layout.role(font), Some(Role::Font)), "{font}");
    }
    for other in [
        "wrapped/Pic.png.wolfx",
        "wrapped/Fancy.fnt.wolfx",
        "wrapped/a.wolfx",
    ] {
        assert!(!matches!(layout.role(other), Some(Role::Font)), "{other}");
    }
}

#[test]
fn wrapped_fonts_beside_a_data_archive_are_copied_with_the_fonts() {
    let archive = paths(&[
        "Game/Game.exe",
        "Game/Data/BasicData.wolf",
        "Game/Data/Bold.ttf.wolfx",
        "Game/Data/Light.OTF.WOLFX",
        "Game/Data/readme.txt",
    ]);
    assert_eq!(
        destinations(&archive),
        ["BasicData.wolf", "Bold.ttf.wolfx", "Light.OTF.WOLFX"]
    );
}

#[test]
fn a_soundfont_beside_a_data_wolf_is_kept_and_the_other_files_there_are_not() {
    let archive = paths(&[
        "Game/Game.exe",
        "Game/Data.wolf",
        "Game/GM.sf2",
        "Game/readme.txt",
    ]);
    assert_eq!(destinations(&archive), ["Data.wolf", "GM.sf2"]);
}

#[test]
fn needed_entries_leaves_a_soundfont_beside_the_data_folder_to_the_importer() {
    // The page that reads a dropped folder into memory takes what is in `Data`; the
    // importer alone copies a SoundFont beside it.
    let listing = paths(&[
        "Game/Game.exe",
        "Game/Data/BasicData/Game.dat",
        "Game/Data/Piano.sf2",
        "Game/GM.sf2",
    ]);
    let needed: Vec<&str> = needed_entries(&listing)
        .into_iter()
        .map(|index| listing[index].as_str())
        .collect();
    assert_eq!(
        needed,
        [
            "Game/Game.exe",
            "Game/Data/BasicData/Game.dat",
            "Game/Data/Piano.sf2"
        ]
    );
}

#[test]
fn the_plan_of_a_bundling_game_copies_only_the_outer_game() {
    let listing = paths(&EDITOR_PACKAGE);
    let plan = import_plan(&listing).unwrap();
    let copied: Vec<&str> = plan
        .copies
        .iter()
        .map(|(index, _)| listing[*index].as_str())
        .collect();
    assert_eq!(
        copied,
        [
            "editor_package/Data/BasicData/Game.dat",
            "editor_package/Data/MapData/a.mps",
            "editor_package/Data/AutoBackup1/BasicData/Game.dat",
        ]
    );
    let outer = ["editor_package/Game.exe"];
    assert_eq!(
        plan.icons
            .iter()
            .map(|icon| listing[icon.index].as_str())
            .collect::<Vec<_>>(),
        outer
    );
    let needed: Vec<&str> = needed_entries(&listing)
        .into_iter()
        .map(|index| listing[index].as_str())
        .collect();
    assert!(
        needed
            .iter()
            .all(|path| !path.contains("Extras") && !path.contains("Other Data Collection")),
        "{needed:?}"
    );
}

fn blank_game_dat() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
    )
    .unwrap()
}

fn identity_of(files: &[(&str, &[u8])]) -> Option<GameFingerprint> {
    probe_game_identity(&crate::import::test_support::MemorySource::new(files))
}

#[test]
fn the_same_game_packed_under_another_name_has_the_same_fingerprint() {
    let dat = blank_game_dat();
    let one = identity_of(&[
        ("One/Data/BasicData/Game.dat", &dat),
        ("One/Data/BasicData/DataBase.dat", b"12345"),
    ])
    .unwrap();
    let other = identity_of(&[
        ("Other Name/Data/BasicData/Game.dat", &dat),
        ("Other Name/Data/BasicData/DataBase.dat", b"12345"),
    ])
    .unwrap();
    assert_eq!(one, other);
    assert_eq!(one.raw_title, "EasyWolf Blank Project");
    assert_eq!(one.title_slug, "easywolf-blank-project");
}

#[test]
fn another_build_keeps_the_title_and_changes_the_hash() {
    let dat = blank_game_dat();
    let old = identity_of(&[
        ("Data/BasicData/Game.dat", &dat),
        ("Data/BasicData/DataBase.dat", b"12345"),
    ])
    .unwrap();
    let new = identity_of(&[
        ("Data/BasicData/Game.dat", &dat),
        ("Data/BasicData/DataBase.dat", b"1234567"),
    ])
    .unwrap();
    assert_eq!(old.title_slug, new.title_slug);
    assert_ne!(old.content_hash, new.content_hash);
    assert_ne!(old.core_bytes, new.core_bytes);
}

#[test]
fn a_source_with_no_game_has_no_fingerprint() {
    assert_eq!(identity_of(&[("notes/readme.txt", b"hi")]), None);
    assert_eq!(fingerprint_from_bytes(&CoreFiles::default()), None);
}

#[test]
fn a_packed_game_is_told_apart_by_the_head_of_its_archive() {
    let head_a = [1u8; 64];
    let head_b = [2u8; 64];
    let packed = |head: &[u8]| {
        fingerprint_from_bytes(&CoreFiles {
            archive_head: Some(head),
            archive_len: Some(5000),
            ..CoreFiles::default()
        })
        .unwrap()
    };
    let (a, b) = (packed(&head_a), packed(&head_b));
    assert_eq!(a, packed(&head_a));
    assert_ne!(a.content_hash, b.content_hash);
    assert_eq!((a.raw_title.as_str(), a.title_slug.as_str()), ("", ""));
    assert_eq!(a.core_bytes, 5000);
}

#[test]
fn a_zip_on_disk_and_its_folder_have_the_same_fingerprint() {
    let dir = std::env::temp_dir().join(format!("wolf-host-print-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let loose = dir.join("loose/Data/BasicData");
    std::fs::create_dir_all(&loose).unwrap();
    let dat = blank_game_dat();
    std::fs::write(loose.join("Game.dat"), &dat).unwrap();
    std::fs::write(loose.join("DataBase.dat"), b"12345").unwrap();
    std::fs::write(
        dir.join("packed.zip"),
        zip(&[
            (b"Data/BasicData/Game.dat", &dat, true),
            (b"Data/BasicData/DataBase.dat", b"12345", false),
        ]),
    )
    .unwrap();
    let from_folder = probe_disk_identity(&dir.join("loose"));
    let from_zip = probe_zip_identity(&dir.join("packed.zip"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(from_folder.is_some());
    assert_eq!(from_folder, from_zip);
}

/// Bytes read through [`ByteSource`], with the end of the furthest byte asked for.
struct Watched {
    bytes: Vec<u8>,
    furthest: std::sync::atomic::AtomicUsize,
}

impl Watched {
    fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            furthest: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn furthest(&self) -> usize {
        self.furthest.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl ByteSource for Watched {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let end = usize::try_from(offset).unwrap() + buf.len();
        self.furthest
            .fetch_max(end, std::sync::atomic::Ordering::SeqCst);
        ByteSource::read_at(&self.bytes, offset, buf)
    }
}

/// [`ingest_sources_reading`] of `items`.
fn ingest_watched(items: &[(&str, Arc<Watched>)]) -> Result<Sideloaded, SideloadError> {
    ingest_sources_reading(
        items
            .iter()
            .map(|(path, source)| ((*path).to_owned(), source.clone())),
        |source| Ok(source as Arc<dyn ByteSource>),
        ArchiveNames::BUILTIN,
    )
}

#[test]
fn a_protected_source_is_refused_from_its_head() {
    let mut wrapped = b"WOLFX".to_vec();
    wrapped.resize(4096, 7);
    let wrapped = Watched::new(wrapped);
    let error = ingest_watched(&[
        (
            "Game/Data/BasicData/Game.dat",
            Watched::new(blank_game_dat()),
        ),
        ("Game/Data/Picture/a.png", wrapped.clone()),
    ])
    .unwrap_err();
    assert_eq!(error.to_string(), Refusal::Protected.to_string());
    assert!(wrapped.furthest() <= 8, "{}", wrapped.furthest());
}

#[test]
fn a_data_archive_stays_in_its_source_beside_the_executables() {
    use crate::archive_fixtures::{V3_PLACEHOLDER_PASSWORD, patterned, v3_archive};
    use wolf_parsers::pe_icon::fixture::synthetic_pe;
    use wolf_parsers::pe_version::fixture::synthetic_version_pe;

    let dat = blank_game_dat();
    let large = patterned(2, 300_000);
    let archive = Watched::new(v3_archive(
        &V3_PLACEHOLDER_PASSWORD,
        &[("BasicData/Game.dat", &dat), ("BGM/Song.ogg", &large)],
    ));
    let loaded = ingest_watched(&[
        ("Game/Data.wolf", archive.clone()),
        ("Game/Game.exe", Watched::new(synthetic_version_pe(3, 599))),
        (
            "Game/GamePro.exe",
            Watched::new(synthetic_pe(b"icon image", 4, 4)),
        ),
    ])
    .unwrap();

    assert!(archive.furthest() <= 8, "{}", archive.furthest());
    assert!(loaded.files.open_source("Data.wolf").is_some());
    assert!(loaded.files.open_executable("Game.exe").is_some());
    assert!(loaded.files.open_executable("GamePro.exe").is_some());
    assert!(loaded.files.read(EXE_VERSION_RECORD).is_some());
    assert!(loaded.icon.is_some());

    let keyed =
        crate::ContainerRegistry::builtin().with_game_passphrase(V3_PLACEHOLDER_PASSWORD.to_vec());
    let files = crate::files::open_memory_files_with(loaded.files, &keyed);
    assert_eq!(files.read("BasicData/Game.dat"), Some(dat));
    assert_eq!(files.read("BGM/Song.ogg"), Some(large));
}

/// The game in `archive` read by ranges, and the length of each file handed to the store.
fn load_by_ranges(archive: Vec<u8>) -> Result<(Sideloaded, Vec<usize>), SideloadError> {
    let mut stored = Vec::new();
    let loaded = load_archive_source_reading(Arc::new(archive), ArchiveNames::BUILTIN, |bytes| {
        stored.push(bytes.len());
        Arc::new(bytes)
    })?;
    Ok((loaded, stored))
}

#[test]
fn an_archive_read_by_ranges_holds_each_file_in_the_stores_source() {
    use crate::archive_fixtures::{patterned, rar5, sevenz};

    let dat = blank_game_dat();
    let large = patterned(3, 200_000);
    let entries: [(&str, &[u8]); 3] = [
        ("Game/Data/BasicData/Game.dat", &dat),
        ("Game/Data/BGM/Song.ogg", &large),
        ("Game/Data/BasicData/DataBase.dat", b"12345"),
    ];
    let zipped = zip(&[
        (entries[0].0.as_bytes(), entries[0].1, true),
        (entries[1].0.as_bytes(), entries[1].1, false),
        (entries[2].0.as_bytes(), entries[2].1, true),
    ]);
    for (kind, archive) in [
        ("zip", zipped),
        ("7z", sevenz(&entries, false)),
        ("solid 7z", sevenz(&entries, true)),
        ("rar", rar5(&entries, false)),
        ("solid rar", rar5(&entries, true)),
    ] {
        let expected = load_archive(&archive).unwrap();
        let (loaded, mut stored) = load_by_ranges(archive).unwrap();
        assert_eq!(loaded.files, expected.files, "{kind}");
        assert!(loaded.files.open_source("BGM/Song.ogg").is_some(), "{kind}");
        stored.sort_unstable();
        assert_eq!(stored, [5, dat.len(), large.len()], "{kind}");
    }
}

#[test]
fn an_archive_read_by_ranges_refuses_what_is_damaged() {
    let error = load_by_ranges(b"not an archive at all".to_vec()).unwrap_err();
    assert_eq!(error.to_string(), "this is not a ZIP archive");

    let dat = blank_game_dat();
    let entry = super::test_support::ZipFile::new(b"Data/BasicData/Game.dat", &dat, false);
    let error = load_by_ranges(super::test_support::zip_files(&[entry.with_crc(1)])).unwrap_err();
    assert!(error.to_string().contains("BasicData/Game.dat"), "{error}");
}

#[test]
fn one_zip_entry_is_read_by_name_from_a_source() {
    let archive = zip(&[(b"a.txt", b"first", false), (b"b.txt", b"second", true)]);
    let source: Arc<dyn ByteSource> = Arc::new(archive);
    let named =
        |wanted: &'static str| move |names: &[&str]| names.iter().position(|&name| name == wanted);
    assert_eq!(
        read_zip_file_from(source.clone(), named("b.txt")),
        Some(b"second".to_vec())
    );
    assert_eq!(read_zip_file_from(source.clone(), named("c.txt")), None);
    assert_eq!(read_zip_file_from(source, |_| Some(9)), None);
}

#[test]
fn the_saves_beside_the_data_folder_come_with_an_added_game() {
    let listing = [
        "Game/Data/BasicData/Game.dat",
        "Game/Save/SaveData01.sav",
        "Game/save/System.sav",
        "Game/Save/notes.txt",
        "Game/Other/SaveData02.sav",
    ]
    .map(str::to_owned);
    let copied = destinations(&listing);
    assert_eq!(
        copied,
        [
            "Data/BasicData/Game.dat",
            "Save/SaveData01.sav",
            "Save/System.sav"
        ]
    );
}
