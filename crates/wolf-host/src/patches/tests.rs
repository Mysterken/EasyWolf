use super::*;
use crate::import::test_support::MemorySource;
use crate::sideload::test_support::{ZipFile, zip_files};
use crate::zip_source::ZipSource;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// A fresh empty folder under the system temp folder, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-patches-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self) -> PatchStore {
        PatchStore::new(self.0.join("Patches"))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ROOMY: &(dyn Fn(&Path) -> Option<u64> + Sync) = &|_| Some(u64::MAX);

fn import(
    store: &PatchStore,
    files: &[(&str, &[u8])],
    name: &str,
) -> Result<ImportedPatch, PatchError> {
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 3,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    store.import(&MemorySource::new(files), "game", name, &options, &|_| {})
}

fn files_below(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &format!("{name}/"), out);
            } else {
                out.push(name);
            }
        }
    }
    let mut out = Vec::new();
    if dir.exists() {
        walk(dir, "", &mut out);
    }
    out.sort();
    out
}

fn plan(paths: &[&str]) -> Result<PatchPlan, PatchError> {
    let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
    patch_plan(&paths)
}

fn destinations(plan: &PatchPlan) -> Vec<&str> {
    let mut names: Vec<&str> = plan.copies.iter().map(|(_, to)| to.as_str()).collect();
    names.sort_unstable();
    names
}

// ----- the list -----

#[test]
fn a_list_survives_a_round_trip_through_the_text_and_the_disk() {
    let list = PatchList {
        entries: vec![
            PatchEntry {
                id: "english".into(),
                name: "English (v1.2) 日本語".into(),
                enabled: true,
            },
            PatchEntry {
                id: "fix-2".into(),
                name: "Fix".into(),
                enabled: false,
            },
        ],
        unknown: Vec::new(),
    };
    assert_eq!(
        list.to_text(),
        "patch=on\tenglish\tEnglish (v1.2) 日本語\npatch=off\tfix-2\tFix\n"
    );
    assert_eq!(PatchList::parse(&list.to_text()), list);
    let temp = TempDir::new();
    let file = temp.0.join("game/patches.txt");
    list.save(&file).unwrap();
    assert_eq!(PatchList::load(&file), list);
    let names: Vec<String> = std::fs::read_dir(temp.0.join("game"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["patches.txt"], "no temporary file is left");
}

#[test]
fn a_missing_or_corrupt_list_is_no_patches() {
    let temp = TempDir::new();
    let file = temp.0.join("patches.txt");
    assert_eq!(PatchList::load(&file), PatchList::default());
    for corrupt in [
        &b""[..],
        b"\x00\xff\xfe garbage",
        b"patch=",
        b"patch=on",
        b"patch=on\t",
        b"patch=on\t..\tx",
        b"patch=on\ta/b\tx",
        b"patch=on\t.hidden\tx",
        b"no equals sign\n\n=\n#=x",
    ] {
        std::fs::write(&file, corrupt).unwrap();
        assert_eq!(PatchList::load(&file).entries, vec![], "{corrupt:?}");
    }
}

#[test]
fn a_good_line_among_bad_ones_is_kept_and_unknown_keys_are_written_back() {
    let text = "future=a=b\r\npatch=on\tok\tFine\r\nbad line\r\npatch=maybe\tsecond\tTwo\r\n\
                patch=on\tOK\tduplicate by case\r\npatch=on\tthird\t\r\n";
    let list = PatchList::parse(text);
    let summary: Vec<(&str, &str, bool)> = list
        .entries
        .iter()
        .map(|e| (e.id.as_str(), e.name.as_str(), e.enabled))
        .collect();
    assert_eq!(
        summary,
        [
            ("ok", "Fine", true),
            ("second", "Two", false),
            ("third", "third", true)
        ]
    );
    assert!(list.to_text().ends_with("future=a=b\n"));
}

#[test]
fn a_name_with_a_tab_or_a_line_break_stays_one_line() {
    let list = PatchList {
        entries: vec![PatchEntry {
            id: "x".into(),
            name: "a\tb\nc".into(),
            enabled: true,
        }],
        unknown: Vec::new(),
    };
    let back = PatchList::parse(&list.to_text());
    assert_eq!(back.entries[0].name, "a b c");
    assert_eq!(back.entries.len(), 1);
}

#[test]
fn the_name_shown_for_a_pick_drops_the_archive_extension() {
    assert_eq!(display_name_for("English Patch.ZIP"), "English Patch");
    assert_eq!(display_name_for("English Patch.7z"), "English Patch");
    assert_eq!(display_name_for("English Patch.RaR"), "English Patch");
    assert_eq!(display_name_for("v1.2.7z"), "v1.2");
    assert_eq!(display_name_for(".7z"), ".7z");
    assert_eq!(display_name_for(".rar"), ".rar");
    assert_eq!(display_name_for("English Patch"), "English Patch");
    assert_eq!(display_name_for("日本語.zip"), "日本語");
    assert_eq!(display_name_for(".zip"), ".zip");
    assert_eq!(display_name_for(""), "Patch");
}

// ----- what of a pick is a patch -----

#[test]
fn data_nested_in_a_folder_is_found_at_any_depth() {
    let found = plan(&[
        "MyPatch/Data/MapData/Town.mps",
        "MyPatch/Data/BasicData/CommonEvent.dat",
        "MyPatch/Data/Pictures/Title.png",
        "MyPatch/readme.txt",
    ])
    .unwrap();
    assert_eq!(
        destinations(&found),
        [
            "BasicData/CommonEvent.dat",
            "MapData/Town.mps",
            "Pictures/Title.png"
        ]
    );
    assert_eq!(found.ignored_outside, 1);
    let deep = plan(&["a/b/c/data/MapData/Town.mps"]).unwrap();
    assert_eq!(destinations(&deep), ["MapData/Town.mps"]);
}

#[test]
fn the_contents_of_a_data_folder_at_the_top_are_a_patch() {
    let found = plan(&["MapData/Town.mps", "BasicData/CommonEvent.dat", "SE/a.ogg"]).unwrap();
    assert_eq!(
        destinations(&found),
        ["BasicData/CommonEvent.dat", "MapData/Town.mps", "SE/a.ogg"]
    );
    assert_eq!(found.ignored_outside, 0);
    // One wrapper folder around them.
    let wrapped = plan(&["Fix/MapData/Town.mps", "Fix/readme.txt"]).unwrap();
    assert_eq!(destinations(&wrapped), ["MapData/Town.mps"]);
    // A game's own folder named Data inside one of the standard folders is not the root.
    let inside = plan(&["Picture/Data/x.png", "MapData/Town.mps"]).unwrap();
    assert_eq!(
        destinations(&inside),
        ["MapData/Town.mps", "Picture/Data/x.png"]
    );
}

#[test]
fn a_patch_with_a_full_game_data_folder_is_placed_as_a_dropped_game_is() {
    let found = plan(&[
        "Game/Data/BasicData/Game.dat",
        "Game/Data/MapData/a.mps",
        "Game/Game.exe",
    ])
    .unwrap();
    assert_eq!(
        destinations(&found),
        ["BasicData/Game.dat", "MapData/a.mps"]
    );
}

#[test]
fn files_outside_data_and_archives_are_ignored_and_counted() {
    let found = plan(&[
        "Data/MapData/Town.mps",
        "Data/SE.wolf",
        "Data/Extra/Pack.WOLF",
        "Game.exe",
        "Font.ttf",
        "readme.txt",
        "__MACOSX/Data/MapData/._Town.mps",
    ])
    .unwrap();
    assert_eq!(destinations(&found), ["MapData/Town.mps"]);
    assert_eq!(found.ignored_outside, 3);
    assert_eq!(found.ignored_archives, 2);
}

#[test]
fn a_pick_with_no_data_file_is_not_a_patch() {
    for paths in [
        &["readme.txt", "Game.exe"][..],
        &[],
        &["Data/"],
        &["Whatever/x.png"],
        &["Data.wolf"],
    ] {
        assert!(
            matches!(plan(paths), Err(PatchError::NotAPatch { .. })),
            "{paths:?}"
        );
    }
    assert_eq!(
        plan(&["Data/SE.wolf", "Data/BGM.wolf"]),
        Err(PatchError::NotAPatch { archives: 2 })
    );
    assert!(
        PatchError::NotAPatch { archives: 0 }
            .to_string()
            .starts_with("This does not look like a patch")
    );
}

#[test]
fn names_that_leave_the_patch_refuse_it_whole() {
    for evil in [
        "../evil.txt",
        "Data/../../evil.txt",
        "Data\\..\\evil.txt",
        "/etc/passwd",
        "C:/Windows/x",
        "Data/MapData/a:stream",
    ] {
        assert_eq!(
            plan(&["Data/MapData/Town.mps", evil]),
            Err(PatchError::UnsafeName(evil.to_owned())),
            "{evil}"
        );
    }
}

#[test]
fn folders_and_names_that_differ_by_case_become_one() {
    let found = plan(&[
        "Data/mapdata/town.mps",
        "Data/MapData/Town.mps",
        "Data/MAPDATA/Cave.mps",
    ])
    .unwrap();
    // The first in sorted order gives the spelling: the folder `MAPDATA`, and of the two
    // Towns the one that sorts first.
    assert_eq!(
        destinations(&found),
        ["MAPDATA/Cave.mps", "MAPDATA/Town.mps"]
    );
    assert_eq!(found.ignored_duplicates, 1);
}

// ----- import -----

#[test]
fn an_import_writes_the_layer_and_lists_it_on_top_turned_on() {
    let temp = TempDir::new();
    let store = temp.store();
    let first = import(
        &store,
        &[
            ("Fan/Data/MapData/Town.mps", b"town"),
            ("Fan/Data/BasicData/CommonEvent.dat", b"common"),
            ("Fan/Game.exe", b"MZ"),
        ],
        "Fan Translation",
    )
    .unwrap();
    assert_eq!(first.entry.id, "fan-translation");
    assert_eq!(first.entry.name, "Fan Translation");
    assert!(first.entry.enabled);
    assert_eq!((first.files, first.ignored_outside), (2, 1));
    let layer = store.layer_dir("game", "fan-translation").unwrap();
    assert_eq!(
        files_below(&layer),
        ["BasicData/CommonEvent.dat", "MapData/Town.mps"]
    );
    assert_eq!(
        files_below(&store.game_dir("game").unwrap()),
        [
            "fan-translation/BasicData/CommonEvent.dat",
            "fan-translation/MapData/Town.mps",
            "patches.txt"
        ],
        "no staging folder is left"
    );

    let second = import(&store, &[("MapData/Cave.mps", b"cave")], "Second").unwrap();
    assert_eq!(second.entry.id, "second");
    let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["second", "fan-translation"], "the newest is on top");
    assert!(
        first
            .summary()
            .contains("Added patch Fan Translation (2 files).")
    );
    assert!(first.summary().contains("1 file outside the Data folder"));
}

#[test]
fn a_taken_name_gets_a_number_in_the_id_and_the_name() {
    let temp = TempDir::new();
    let store = temp.store();
    let files: &[(&str, &[u8])] = &[("MapData/a.mps", b"a")];
    let a = import(&store, files, "English").unwrap();
    let b = import(&store, files, "English").unwrap();
    let c = import(&store, files, "english").unwrap();
    assert_eq!(
        (a.entry.id.as_str(), a.entry.name.as_str()),
        ("english", "English")
    );
    assert_eq!(
        (b.entry.id.as_str(), b.entry.name.as_str()),
        ("english-2", "English (2)")
    );
    assert_eq!(c.entry.id, "english-3");
    // A name with no Latin letter still gets a folder name.
    let d = import(&store, files, "日本語").unwrap();
    assert_eq!(
        (d.entry.id.as_str(), d.entry.name.as_str()),
        ("patch", "日本語")
    );
    // A folder left in the store by hand is not overwritten either.
    std::fs::create_dir_all(store.layer_dir("game", "stray").unwrap()).unwrap();
    assert_eq!(import(&store, files, "Stray").unwrap().entry.id, "stray-2");
}

#[test]
fn a_pick_with_no_data_file_writes_nothing() {
    let temp = TempDir::new();
    let store = temp.store();
    let error = import(
        &store,
        &[("readme.txt", b"hi"), ("Game.exe", b"MZ")],
        "Nothing",
    )
    .unwrap_err();
    assert!(matches!(error, PatchError::NotAPatch { .. }));
    assert!(!store.root().exists(), "not even the store folder");
    // A zip-slip name is refused before anything is written, too.
    let error = import(
        &store,
        &[("Data/MapData/a.mps", b"a"), ("../evil", b"x")],
        "Evil",
    )
    .unwrap_err();
    assert_eq!(error, PatchError::UnsafeName("../evil".into()));
    assert!(!store.root().exists());
    assert!(!temp.0.join("evil").exists());
}

#[test]
fn a_failed_copy_leaves_no_folder_and_no_entry() {
    let temp = TempDir::new();
    let store = temp.store();
    import(&store, &[("MapData/keep.mps", b"k")], "Keep").unwrap();
    let before = files_below(store.root());
    let mut source = MemorySource::new(&[
        ("MapData/a.mps", b"a"),
        ("MapData/b.mps", b"b"),
        ("SE/c.ogg", b"c"),
    ]);
    source.fail_on = Some("MapData/b.mps".into());
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 2,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    let error = store
        .import(&source, "game", "Broken", &options, &|_| {})
        .unwrap_err();
    assert!(
        matches!(&error, PatchError::Failed(why) if why.contains("b.mps")),
        "{error}"
    );
    assert_eq!(files_below(store.root()), before);
    assert_eq!(store.list("game").len(), 1);
}

#[test]
fn a_cancelled_import_leaves_no_folder_and_no_entry() {
    let temp = TempDir::new();
    let store = temp.store();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut source = MemorySource::new(&[("MapData/a.mps", b"a"), ("MapData/b.mps", b"b")]);
    let flag = cancel.clone();
    source.on_open = Some(Box::new(move |_| flag.store(true, Ordering::Relaxed)));
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    let error = store
        .import(&source, "game", "Cancelled", &options, &|_| {})
        .unwrap_err();
    assert_eq!(error, PatchError::Cancelled);
    assert_eq!(files_below(store.root()), Vec::<String>::new());
    assert!(
        !store.root().exists(),
        "no folder is left, not even an empty one"
    );
    assert!(store.list("game").is_empty());
}

#[test]
fn too_little_room_is_refused_before_a_file_is_written() {
    let temp = TempDir::new();
    let store = temp.store();
    let source = MemorySource::new(&[("MapData/a.mps", b"twelve bytes")]);
    let cancel = AtomicBool::new(false);
    let low: &(dyn Fn(&Path) -> Option<u64> + Sync) = &|_| Some(3);
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: low,
    };
    let error = store
        .import(&source, "game", "Big", &options, &|_| {})
        .unwrap_err();
    assert_eq!(
        error,
        PatchError::NoSpace {
            needed: 12,
            free: 3
        }
    );
    assert!(
        !store.root().exists(),
        "no folder is left, not even an empty one"
    );
}

#[test]
fn a_zip_with_shift_jis_names_imports_with_the_game_importers_rules() {
    // `Data/MapData/マップ.mps` and `Data/画像/a.png`, in Shift-JIS without the UTF-8 flag.
    let (map, _, _) = encoding_rs::SHIFT_JIS.encode("Data/MapData/マップ.mps");
    let (picture, _, _) = encoding_rs::SHIFT_JIS.encode("Data/画像/a.png");
    let archive = zip_files(&[
        ZipFile::new(&map, b"sjis map", true),
        ZipFile::new(&picture, b"sjis picture", false),
        ZipFile::new("Data/Pic/utf8.png".as_bytes(), b"utf8", true),
        ZipFile::new(b"Game.exe", b"MZ", true),
    ]);
    let len = archive.len() as u64;
    let source = ZipSource::new(Arc::new(archive), len).unwrap();
    let temp = TempDir::new();
    let store = temp.store();
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 2,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    let done = store
        .import(&source, "game", "Sjis", &options, &|_| {})
        .unwrap();
    assert_eq!(done.files, 3);
    let layer = store.layer_dir("game", "sjis").unwrap();
    assert_eq!(
        files_below(&layer),
        ["MapData/マップ.mps", "Pic/utf8.png", "画像/a.png"]
    );
    assert_eq!(
        std::fs::read(layer.join("MapData/マップ.mps")).unwrap(),
        b"sjis map"
    );
}

#[test]
fn a_patch_opens_its_files_in_the_order_of_the_source_not_of_their_names() {
    // A solid archive is read forward: a file listed late and named early must not send the
    // import back to the start of the stream.
    let source = MemorySource::new(&[
        ("Data/Z/listed-first.bin", b"1"),
        ("Data/M/listed-second.bin", b"2"),
        ("Data/A/listed-third.bin", b"3"),
    ]);
    let temp = TempDir::new();
    let store = temp.store();
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    store
        .import(&source, "game", "Order", &options, &|_| {})
        .unwrap();
    assert_eq!(
        source.opened(),
        [
            "Data/Z/listed-first.bin",
            "Data/M/listed-second.bin",
            "Data/A/listed-third.bin"
        ]
    );
}

#[test]
#[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
fn a_7z_or_rar_patch_imports_with_the_game_importers_rules() {
    use crate::archive_fixtures::{rar, sevenz};
    use crate::rar_source::RarSource;
    use crate::sevenz_source::SevenZSource;
    let files = [
        ("Patch/Data/MapData/Town.mps", b"town".to_vec()),
        (
            "Patch/Data/Pictures/deep/Title.png",
            crate::archive_fixtures::patterned(5, 20_000),
        ),
        ("Patch/Data/Pictures/deep/Back.png", b"back".to_vec()),
        ("Patch/Data/BGM.wolf", b"archive".to_vec()),
        ("Patch/readme.txt", b"hi".to_vec()),
    ];
    let v5 = rars::ArchiveVersion::Rar50;
    let sources: Vec<(&str, Box<dyn GameSource>)> = vec![
        ("7z solid", Box::new(sevenz_source(sevenz(&files, true)))),
        ("7z", Box::new(sevenz_source(sevenz(&files, false)))),
        ("rar5 solid", Box::new(rar_source(rar(&files, v5, true)))),
        ("rar5", Box::new(rar_source(rar(&files, v5, false)))),
    ];
    fn sevenz_source(bytes: Vec<u8>) -> SevenZSource<Vec<u8>> {
        let len = bytes.len() as u64;
        SevenZSource::new(Arc::new(bytes), len).unwrap()
    }
    fn rar_source(bytes: Vec<u8>) -> RarSource<Vec<u8>> {
        let len = bytes.len() as u64;
        RarSource::new(Arc::new(bytes), len).unwrap()
    }
    for (kind, source) in sources {
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let done = store
            .import(source.as_ref(), "game", "Archive", &options, &|_| {})
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert_eq!(done.files, 3, "{kind}");
        assert_eq!(done.ignored_archives, 1, "{kind}");
        let layer = store.layer_dir("game", "archive").unwrap();
        assert_eq!(
            files_below(&layer),
            [
                "MapData/Town.mps",
                "Pictures/deep/Back.png",
                "Pictures/deep/Title.png"
            ],
            "{kind}"
        );
        assert_eq!(
            std::fs::read(layer.join("Pictures/deep/Title.png")).unwrap(),
            crate::archive_fixtures::patterned(5, 20_000),
            "{kind}"
        );
    }
}

#[test]
#[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
fn a_zip_slip_7z_is_refused_and_writes_nothing() {
    use crate::archive_fixtures::sevenz;
    use crate::sevenz_source::SevenZSource;
    let archive = sevenz(
        &[
            ("Data/MapData/Town.mps", b"town".to_vec()),
            ("Data/../../evil.txt", b"evil".to_vec()),
        ],
        true,
    );
    let len = archive.len() as u64;
    let source = SevenZSource::new(Arc::new(archive), len).unwrap();
    let temp = TempDir::new();
    let store = temp.store();
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    let error = store
        .import(&source, "game", "Slip", &options, &|_| {})
        .unwrap_err();
    assert!(matches!(error, PatchError::UnsafeName(_)), "{error}");
    assert_eq!(files_below(&temp.0), Vec::<String>::new());
}

#[test]
fn a_zip_slip_zip_is_refused_and_writes_nothing() {
    let archive = zip_files(&[
        ZipFile::new(b"Data/MapData/Town.mps", b"town", true),
        ZipFile::new(b"Data/../../evil.txt", b"evil", true),
    ]);
    let len = archive.len() as u64;
    let source = ZipSource::new(Arc::new(archive), len).unwrap();
    let temp = TempDir::new();
    let store = temp.store();
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 2,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    let error = store
        .import(&source, "game", "Slip", &options, &|_| {})
        .unwrap_err();
    assert!(matches!(error, PatchError::UnsafeName(_)), "{error}");
    assert_eq!(files_below(&temp.0), Vec::<String>::new());
}

// ----- the store -----

/// Three patches of game `game`, `top` first, all on.
fn three(store: &PatchStore) {
    for name in ["Low", "Mid", "Top"] {
        import(
            store,
            &[
                ("MapData/Town.mps", name.as_bytes()),
                (&format!("MapData/{name}.mps"), b"own"),
            ],
            name,
        )
        .unwrap();
    }
}

fn base() -> Arc<dyn GameFiles> {
    let mut base = crate::files::MemoryFiles::new();
    base.insert("MapData/Town.mps", b"base".to_vec());
    base.insert("MapData/Base.mps", b"base only".to_vec());
    Arc::new(base)
}

fn snapshot(files: &dyn GameFiles) -> Vec<(String, Option<Vec<u8>>)> {
    let mut paths = files.list("MapData");
    paths.push("MapData/Missing.mps".into());
    paths
        .into_iter()
        .map(|path| {
            let bytes = files.read(&path);
            (path, bytes)
        })
        .collect()
}

#[test]
fn patches_that_are_on_read_before_the_base_in_the_players_order() {
    let temp = TempDir::new();
    let store = temp.store();
    three(&store);
    let files = store.with_patches("game", base());
    assert_eq!(files.read("MapData/Town.mps"), Some(b"Top".to_vec()));
    assert_eq!(files.read("MapData/Low.mps"), Some(b"own".to_vec()));
    assert_eq!(files.read("MapData/Base.mps"), Some(b"base only".to_vec()));
    store.move_patch("game", "top", false).unwrap();
    store.move_patch("game", "top", false).unwrap();
    let files = store.with_patches("game", base());
    assert_eq!(
        files.read("MapData/Town.mps"),
        Some(b"Mid".to_vec()),
        "Mid is on top now; reordering flipped the winner"
    );
    store.set_enabled("game", "mid", false).unwrap();
    let files = store.with_patches("game", base());
    assert_eq!(files.read("MapData/Town.mps"), Some(b"Low".to_vec()));
}

#[test]
fn a_patch_whose_files_differ_by_case_replaces_the_base_without_a_duplicate() {
    let temp = TempDir::new();
    let store = temp.store();
    import(&store, &[("Data/mapdata/TOWN.MPS", b"patched")], "Windows").unwrap();
    let files = store.with_patches("game", base());
    assert_eq!(files.read("MapData/Town.mps"), Some(b"patched".to_vec()));
    assert_eq!(
        files.list("MapData"),
        ["MapData/Base.mps", "MapData/TOWN.MPS"]
    );
}

#[test]
fn off_removed_and_reset_read_byte_for_byte_as_the_base() {
    let temp = TempDir::new();
    let store = temp.store();
    let plain = base();
    let original = snapshot(plain.as_ref());
    three(&store);
    assert_ne!(
        snapshot(store.with_patches("game", base()).as_ref()),
        original
    );

    // Off, one by one.
    for id in ["top", "mid", "low"] {
        store.set_enabled("game", id, false).unwrap();
    }
    assert_eq!(
        snapshot(store.with_patches("game", base()).as_ref()),
        original
    );
    assert_eq!(store.enabled_count("game"), 0);
    assert_eq!(store.list("game").len(), 3, "kept");

    // On again, then all off in one action.
    for id in ["top", "mid", "low"] {
        store.set_enabled("game", id, true).unwrap();
    }
    assert_eq!(store.enabled_count("game"), 3);
    assert_eq!(store.reset("game").unwrap(), 3);
    assert_eq!(
        snapshot(store.with_patches("game", base()).as_ref()),
        original
    );
    assert_eq!(store.list("game").len(), 3, "kept, can be turned on again");

    // Removed.
    for id in ["top", "mid", "low"] {
        store.set_enabled("game", id, true).unwrap();
        store.remove("game", id).unwrap();
    }
    assert_eq!(
        snapshot(store.with_patches("game", base()).as_ref()),
        original
    );
    assert!(store.list("game").is_empty());
    assert_eq!(
        files_below(&store.game_dir("game").unwrap()),
        ["patches.txt"]
    );
}

#[test]
fn a_game_with_no_patch_on_gets_its_own_files_back() {
    let temp = TempDir::new();
    let store = temp.store();
    let plain = base();
    let same = store.with_patches("game", plain.clone());
    assert!(Arc::ptr_eq(&plain, &same));
}

#[test]
fn a_missing_folder_is_not_a_patch_and_a_bad_id_changes_nothing() {
    let temp = TempDir::new();
    let store = temp.store();
    three(&store);
    std::fs::remove_dir_all(store.layer_dir("game", "mid").unwrap()).unwrap();
    let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["top", "low"]);
    assert_eq!(store.enabled_layers("game").len(), 2);
    assert!(store.set_enabled("game", "mid", false).is_err());
    assert!(store.set_enabled("game", "../x", false).is_err());
    assert!(store.remove("game", "..").is_err());
    assert!(store.move_patch("game", "nope", true).is_err());
    assert!(store.list("../game").is_empty());
    assert!(store.set_enabled("a/b", "top", false).is_err());
    // The ends of the list stay where they are.
    store.move_patch("game", "top", true).unwrap();
    store.move_patch("game", "low", false).unwrap();
    let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
    assert_eq!(ids, ["top", "low"]);
}

#[test]
fn removing_a_game_removes_its_patches_and_only_its_own() {
    let temp = TempDir::new();
    let store = temp.store();
    three(&store);
    let cancel = AtomicBool::new(false);
    let options = ImportOptions {
        workers: 1,
        cancel: &cancel,
        free_bytes: ROOMY,
    };
    store
        .import(
            &MemorySource::new(&[("MapData/a.mps", b"a")]),
            "other",
            "Other",
            &options,
            &|_| {},
        )
        .unwrap();
    store.remove_game("game").unwrap();
    assert!(!store.game_dir("game").unwrap().exists());
    assert_eq!(store.list("other").len(), 1);
    // A game that never had patches is no error.
    store.remove_game("never").unwrap();
    store.remove_game("..").unwrap();
}

#[test]
fn a_corrupt_list_next_to_patches_reads_as_no_patches() {
    let temp = TempDir::new();
    let store = temp.store();
    three(&store);
    std::fs::write(
        store.game_dir("game").unwrap().join(STATE_FILE),
        b"\xff\x00junk",
    )
    .unwrap();
    assert!(store.list("game").is_empty());
    let plain = base();
    assert!(Arc::ptr_eq(
        &plain,
        &store.with_patches("game", plain.clone())
    ));
}

#[test]
fn patches_lie_over_a_game_packed_in_a_container_and_nothing_is_extracted() {
    use crate::stub_container::{container, registry};
    let registry = registry();
    let temp = TempDir::new();
    let data = temp.0.join("Game/Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("Data.stub"),
        container(&[
            ("MapData/Town.mps", b"packed town"),
            ("MapData/Cave.mps", b"packed cave"),
        ]),
    )
    .unwrap();
    let before = files_below(&temp.0);
    let packed = crate::open_dir_files_with(&data, &registry);
    assert_eq!(
        packed.read("MapData/Town.mps"),
        Some(b"packed town".to_vec())
    );
    let original = snapshot(packed.as_ref());

    let store = temp.store();
    import(&store, &[("Data/mapdata/town.mps", b"patched town")], "Fix").unwrap();
    let files = store.with_patches("game", crate::open_dir_files_with(&data, &registry));
    assert_eq!(
        files.read("MapData/Town.mps"),
        Some(b"patched town".to_vec())
    );
    assert_eq!(
        files.read("MapData/Cave.mps"),
        Some(b"packed cave".to_vec())
    );
    assert_eq!(
        files.list("MapData"),
        ["MapData/Cave.mps", "MapData/town.mps"],
        "no duplicate beside the packed file"
    );
    // Nothing of the archive was written out beside it.
    assert_eq!(
        files_below(&data),
        ["Data.stub"],
        "the game's folder is as it was"
    );
    assert!(files_below(&temp.0).len() > before.len());

    store.reset("game").unwrap();
    let files = store.with_patches("game", crate::open_dir_files_with(&data, &registry));
    assert_eq!(snapshot(files.as_ref()), original);
}
