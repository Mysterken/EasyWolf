#[test]
fn data_path_drops_a_leading_separator() {
    assert_eq!(
        data_path(r"\Material\Disclaimer.png"),
        "Material/Disclaimer.png"
    );
    assert_eq!(data_path(r"\\Material\Title.png"), "Material/Title.png");
    assert_eq!(data_path("./Material/Title.png"), "Material/Title.png");
    assert_eq!(data_path(r"MapChip\a.png"), "MapChip/a.png");
    assert_eq!(data_path(""), "");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_rooted_path_reads_inside_the_data_folder() {
    let root = std::env::temp_dir().join(format!("easywolf-rooted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Material")).unwrap();
    std::fs::write(root.join("Material/Disclaimer.png"), b"png").unwrap();
    let files = DirFiles::new(&root);
    assert_eq!(
        files.read("/Material/Disclaimer.png"),
        Some(b"png".to_vec())
    );
    assert_eq!(
        files.read(&data_path(r"\Material\Disclaimer.png")),
        Some(b"png".to_vec())
    );
    assert!(files.open_source("/Material/Disclaimer.png").is_some());
    assert_eq!(files.list("/Material"), ["Material/Disclaimer.png"]);
    let _ = std::fs::remove_dir_all(&root);
}

use super::*;
use pretty_assertions::assert_eq;

#[test]
fn a_refused_archive_is_noted_and_the_rest_of_the_game_still_reads() {
    use crate::stub_container::{container, locked_container, registry};
    let mut memory = MemoryFiles::new();
    memory.insert("BasicData/Game.dat", b"loose".to_vec());
    memory.insert("SE.stub", container(&[("Step.ogg", b"OggS")]));
    memory.insert(
        "BGM.stub",
        locked_container(&[("Song.ogg", b"OggS")], b"synthetic"),
    );
    let files = open_memory_files_with(memory.clone(), &registry());
    assert_eq!(files.refusal(), Some(Refusal::NeedsKey));
    assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
    assert_eq!(files.read("BGM/Song.ogg"), None);

    let registry = registry().with_game_passphrase(b"synthetic".to_vec());
    let files = open_memory_files_with(memory, &registry);
    assert_eq!(files.refusal(), None);
    assert_eq!(files.read("BGM/Song.ogg"), Some(b"OggS".to_vec()));
}

fn version_files() -> Arc<dyn GameFiles> {
    let mut memory = MemoryFiles::new();
    memory.insert("BGM/Version.txt", b"07569\r\n".to_vec());
    memory.insert("Items/Version.txt", b"07606\r\n".to_vec());
    Arc::new(memory)
}

#[test]
fn safe_relative_paths_stay_inside_the_folder() {
    assert_eq!(
        safe_relative_path("Data\\BGM\\a.txt").unwrap(),
        "Data/BGM/a.txt"
    );
    assert_eq!(safe_relative_path("./Save//x.sav").unwrap(), "Save/x.sav");
    assert_eq!(safe_relative_path("../x"), None);
    assert_eq!(safe_relative_path("C:/x"), None);
    assert_eq!(
        data_rest("data/BGM/Version.txt").as_deref(),
        Some("BGM/Version.txt")
    );
    assert_eq!(data_rest("Data"), None);
    assert_eq!(data_rest("Data/"), None);
    assert_eq!(data_rest("Save/Data/x"), None);
}

#[test]
fn rooted_paths_are_refused_whatever_they_name() {
    for rooted in [
        "/etc/passwd",
        "\\Save\\x.sav",
        "C:\\x.sav",
        "c:x",
        "\\\\host\\share\\x",
    ] {
        assert!(is_rooted_path(rooted), "{rooted}");
        assert_eq!(safe_relative_path(rooted), None, "{rooted}");
    }
    for relative in ["Save/x.sav", "Save\\x.sav", "x", "", "a"] {
        assert!(!is_rooted_path(relative), "{relative}");
    }
}

#[test]
fn the_manuals_forbidden_tokens_stop_a_write() {
    for token in [
        "//", "\\\\", "..", "./", ".\\", "%", ":", "*", "?", "\"", "<", ">", "|",
    ] {
        assert!(
            is_forbidden_write_path(&format!("Save/a{token}b.sav")),
            "{token:?}"
        );
    }
    for path in ["/x.sav", "\\x.sav", "C:\\x.sav", "../x.sav", "Save/../x"] {
        assert!(is_forbidden_write_path(path), "{path}");
    }
    for path in ["Save/x.sav", "Save\\システム.sav", "system.sav", "a.b/c.d"] {
        assert!(!is_forbidden_write_path(path), "{path}");
    }
}

#[test]
fn a_memory_folder_refuses_to_write_outside_or_with_forbidden_tokens() {
    use wolf_core::SaveFiles;
    let folder = MemoryGameFolder::new(None);
    for path in [
        "/x.sav",
        "C:\\x.sav",
        "../x.sav",
        "Save//x.sav",
        "a|b.sav",
        "Save/*.sav",
    ] {
        assert!(!folder.write(path, b"x"), "{path}");
    }
    assert!(folder.write("Save\\ok.sav", b"x"));
    assert_eq!(folder.read("Save/ok.sav").as_deref(), Some(&b"x"[..]));
    // A read stays forgiving about a leading ./ and doubled slashes.
    assert!(folder.write("Save/y.sav", b"y"));
    assert_eq!(folder.read("./Save//y.sav").as_deref(), Some(&b"y"[..]));
    assert_eq!(folder.read("/Save/y.sav"), None, "rooted");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_disk_folder_never_leaves_its_root() {
    use wolf_core::SaveFiles;
    let root = std::env::temp_dir().join(format!("easywolf-vfs-{}", std::process::id()));
    let outside = std::env::temp_dir().join(format!("easywolf-vfs-out-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&outside, b"secret").unwrap();
    let folder = DiskGameFolder::new(&root);
    let absolute = outside.to_string_lossy().into_owned();
    for path in [
        absolute.as_str(),
        "../easywolf-escape.sav",
        "Save/../../x",
        "C:\\x",
    ] {
        assert!(!folder.write(path, b"pwned"), "{path}");
        assert_eq!(folder.read(path), None, "{path}");
    }
    assert_eq!(std::fs::read(&outside).unwrap(), b"secret");
    assert!(folder.write("Save/ok.sav", b"fine"));
    assert_eq!(folder.read("Save/ok.sav").as_deref(), Some(&b"fine"[..]));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&outside);
}

#[test]
fn the_basic_folder_flags_swap_basic_data_for_the_first_folder_that_exists() {
    let mut memory = MemoryFiles::new();
    memory.insert("BasicData/Game.dat", b"original".to_vec());
    memory.insert("BasicData/Only.dat", b"only".to_vec());
    memory.insert("BasicD2/Game.dat", b"patched".to_vec());
    memory.insert("Other/Game.dat", b"other".to_vec());
    memory.insert("MapData/a.mps", b"map".to_vec());
    let files: Arc<dyn GameFiles> = Arc::new(memory);
    let read = |files: &Arc<dyn GameFiles>, path: &str| files.read(path);

    // `-basic` names a folder that exists: BasicData reads from it.
    let swapped = use_basic_folder(files.clone(), &["BasicD2", "Other", "BasicData"]);
    assert_eq!(
        read(&swapped, "BasicData/Game.dat").as_deref(),
        Some(&b"patched"[..])
    );
    assert_eq!(
        read(&swapped, "basicdata/Game.dat").as_deref(),
        Some(&b"patched"[..])
    );
    // A file only the original holds is not found: the folder replaces it.
    assert_eq!(read(&swapped, "BasicData/Only.dat"), None);
    // Other folders are untouched, and the listing keeps the name asked.
    assert_eq!(
        read(&swapped, "MapData/a.mps").as_deref(),
        Some(&b"map"[..])
    );
    assert_eq!(swapped.list("BasicData"), ["BasicData/Game.dat"]);
    // The folder spelled as itself still reads.
    assert_eq!(
        read(&swapped, "BasicD2/Game.dat").as_deref(),
        Some(&b"patched"[..])
    );

    // `-basic` is missing, `-basic2` exists.
    let second = use_basic_folder(files.clone(), &["Missing", "Other", "BasicData"]);
    assert_eq!(
        read(&second, "BasicData/Game.dat").as_deref(),
        Some(&b"other"[..])
    );

    // Both missing, or none given: BasicData itself.
    for candidates in [
        &["Missing", "AlsoMissing", "BasicData"][..],
        &["BasicData"][..],
        &[][..],
    ] {
        let same = use_basic_folder(files.clone(), candidates);
        assert_eq!(
            read(&same, "BasicData/Game.dat").as_deref(),
            Some(&b"original"[..])
        );
    }
}

#[test]
fn a_disk_folder_reads_packed_data_files_unless_a_loose_one_exists() {
    use wolf_core::StringHost;
    let root = std::env::temp_dir().join(format!("easywolf-data-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Data/Items")).unwrap();
    std::fs::write(root.join("Data/Items/Version.txt"), b"loose").unwrap();
    let folder = DiskGameFolder::with_data(&root, Some(version_files()));
    assert_eq!(
        folder.read_file("Data/BGM/Version.txt"),
        Some(b"07569\r\n".to_vec()),
        "absent on disk: from the game's files"
    );
    assert_eq!(
        folder.read_file("data\\BGM\\Version.txt"),
        Some(b"07569\r\n".to_vec()),
        "WOLF spelling"
    );
    assert_eq!(
        folder.read_file("Data/Items/Version.txt"),
        Some(b"loose".to_vec()),
        "a loose file wins"
    );
    assert_eq!(folder.read_file("Data/Nope.txt"), None);
    assert_eq!(folder.read_file("Other/BGM/Version.txt"), None);
    assert_eq!(
        DiskGameFolder::new(&root).read_file("Data/BGM/Version.txt"),
        None
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_memory_folder_keeps_writes_and_reads_packed_data_files() {
    use wolf_core::{SaveFiles, StringHost};
    let folder = MemoryGameFolder::new(Some(version_files()));
    assert_eq!(
        folder.read_file("Data/Items/Version.txt"),
        Some(b"07606\r\n".to_vec())
    );
    assert!(folder.write_file("Save/SaveData01.sav", b"save"));
    assert!(folder.write_file("Data/Items/Version.txt", b"override"));
    assert_eq!(
        StringHost::read_file(&folder, "Save\\SaveData01.sav"),
        Some(b"save".to_vec())
    );
    assert_eq!(
        folder.read_file("Data/Items/Version.txt"),
        Some(b"override".to_vec()),
        "a written file wins"
    );
    assert!(!folder.write_file("../escape", b"x"));
    assert!(!folder.write_file("", b"x"));
    let listed: Vec<_> = SaveFiles::list(&folder, "Save")
        .into_iter()
        .map(|info| info.name)
        .collect();
    assert_eq!(listed, ["Save/SaveData01.sav"]);
    assert_eq!(
        folder.list_folder("Save"),
        Some(vec!["SaveData01.sav".to_owned()])
    );
    assert_eq!(
        folder.list_folder("Data"),
        Some(vec!["BGM".to_owned(), "Items".to_owned()])
    );
    assert_eq!(folder.list_folder("Missing"), None);
    assert_eq!(
        MemoryGameFolder::default().read_file("Data/BGM/Version.txt"),
        None
    );
}

#[test]
#[cfg(target_os = "linux")]
fn paths_resolve_ignoring_case_on_a_case_sensitive_disk() {
    // The v2 game asks for `SystemFile/タイトル1.png` where the
    // disk has `Systemfile/タイトル1.PNG` (Windows never minded).
    let root = std::env::temp_dir().join(format!("easywolf-case-paths-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Systemfile")).unwrap();
    std::fs::write(root.join("Systemfile/Title.PNG"), b"x").unwrap();
    std::fs::write(root.join("Exact.dat"), b"x").unwrap();
    let resolve = |path| resolve_ignoring_case(&root, path);
    assert_eq!(resolve("Exact.dat"), Some(root.join("Exact.dat")));
    assert_eq!(
        resolve("SystemFile/title.png"),
        Some(root.join("Systemfile/Title.PNG"))
    );
    assert_eq!(resolve("SystemFile/Missing.png"), None);
    assert_eq!(resolve("Nowhere/Title.png"), None);
    assert_eq!(resolve("../Exact.dat"), None, "stays inside the folder");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A player edits a shared folder by hand, on a case-sensitive disk: a patch copied beside the
/// original with other casing makes two files whose names differ only in case.
#[test]
#[cfg(target_os = "linux")]
fn two_spellings_of_one_name_read_and_list_deterministically() {
    let root = std::env::temp_dir().join(format!("easywolf-twin-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Data")).unwrap();
    std::fs::write(root.join("Data/CommonEvent.dat"), b"original").unwrap();
    std::fs::write(root.join("Data/commonevent.dat"), b"patch").unwrap();
    std::fs::write(root.join("Data/Other.dat"), b"x").unwrap();
    let files = DirFiles::new(&root);
    // The exact spelling wins, whichever it is.
    assert_eq!(
        files.read("Data/CommonEvent.dat"),
        Some(b"original".to_vec())
    );
    assert_eq!(files.read("Data/commonevent.dat"), Some(b"patch".to_vec()));
    // A third spelling takes the first by sorted name, the same every time.
    for _ in 0..3 {
        assert_eq!(
            files.read("Data/COMMONEVENT.DAT"),
            Some(b"original".to_vec())
        );
    }
    // The listing has one entry per name folded to lower case, in the first sorted spelling.
    assert_eq!(
        files.list("Data"),
        vec!["Data/CommonEvent.dat", "Data/Other.dat"]
    );
    // The folder itself in two spellings: the exact one lists its own files, and the root
    // lists the name once.
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("data/Extra.dat"), b"y").unwrap();
    assert_eq!(files.list(""), vec!["Data"]);
    assert_eq!(files.list("data"), vec!["data/Extra.dat"]);
    assert_eq!(
        files.list("DATA"),
        vec!["DATA/CommonEvent.dat", "DATA/Other.dat"]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn normalizes_wolf_paths() {
    assert_eq!(
        data_path(r"MapChip\[Base]Chip.png"),
        "MapChip/[Base]Chip.png"
    );
    assert_eq!(join("MapChip", r"Sub\A.png"), "MapChip/Sub/A.png");
}

#[test]
fn memory_files_read_back_by_normalized_path() {
    let mut files = MemoryFiles::new();
    assert!(files.is_empty());
    files.insert(r"BasicData\Game.dat", vec![1, 2]);
    files.insert("./MapData/A.mps", vec![3]);
    files.insert("/MapData/A.mps", vec![4]);
    assert_eq!(files.len(), 2);
    assert_eq!(files.read("BasicData/Game.dat"), Some(vec![1, 2]));
    assert_eq!(files.read("MapData/A.mps"), Some(vec![4]), "replaced");
    assert_eq!(files.read("MapData/B.mps"), None);
    assert_eq!(
        format!("{files:?}"),
        r#"{"BasicData/Game.dat", "MapData/A.mps"}"#
    );
}

#[test]
fn memory_files_list_one_level() {
    let mut files = MemoryFiles::new();
    for path in [
        "MapData/B.mps",
        "MapData/A.mps",
        "MapData/Old/C.mps",
        "MapData/Old/D.mps",
        "MapDataX/E.mps",
        "Picture/F.png",
    ] {
        files.insert(path, Vec::new());
    }
    assert_eq!(
        files.list("MapData"),
        vec!["MapData/A.mps", "MapData/B.mps", "MapData/Old"]
    );
    assert_eq!(files.list("MapData/"), files.list("MapData"));
    assert!(files.list("CharaChip").is_empty());
}

#[test]
fn memory_files_list_the_root() {
    let mut files = MemoryFiles::new();
    for path in ["B.ttf", "A.ttf", "MapData/C.mps", "MapData/D.mps"] {
        files.insert(path, Vec::new());
    }
    assert_eq!(files.list(""), vec!["A.ttf", "B.ttf", "MapData"]);
}

fn memory(paths: &[&str]) -> MemoryFiles {
    let mut files = MemoryFiles::new();
    for path in paths {
        files.insert(path, path.as_bytes().to_vec());
    }
    files
}

#[test]
fn fallback_reads_the_first_layer_that_has_the_file() {
    let mut files = FallbackFiles::new();
    files.push(Arc::new(memory(&["Loose/a.txt"])));
    let mut shadow = memory(&["Loose/b.txt"]);
    shadow.insert("Loose/a.txt", b"shadowed".to_vec());
    files.push(Arc::new(shadow));
    assert_eq!(files.read("Loose/a.txt"), Some(b"Loose/a.txt".to_vec()));
    assert_eq!(files.read("Loose/b.txt"), Some(b"Loose/b.txt".to_vec()));
    assert_eq!(files.read("Loose/c.txt"), None);
    assert_eq!(FallbackFiles::new().read("Loose/a.txt"), None);
}

#[test]
fn fallback_lists_merge_sorted_without_duplicates() {
    let mut files = FallbackFiles::new();
    files.push(Arc::new(memory(&["SE/b.ogg", "SE/a.ogg", "Font.ttf"])));
    files.push(Arc::new(memory(&["SE/c.ogg", "SE/a.ogg", "MapData/A.mps"])));
    assert_eq!(files.list("SE"), ["SE/a.ogg", "SE/b.ogg", "SE/c.ogg"]);
    assert_eq!(files.list(""), ["Font.ttf", "MapData", "SE"]);
    assert!(files.list("Picture").is_empty());
}

#[test]
fn memory_without_archives_is_served_as_it_is() {
    let files = open_memory_files(memory(&["BasicData/Game.dat", "SE/a.ogg"]));
    assert_eq!(
        files.read("BasicData/Game.dat"),
        Some(b"BasicData/Game.dat".to_vec())
    );
    assert_eq!(files.list("SE"), ["SE/a.ogg"]);
}

#[test]
fn unreadable_memory_archives_are_skipped_and_loose_files_still_read() {
    let mut files = memory(&["MapChip/Loose.png"]);
    files.insert("Broken.WOLF", b"not an archive".to_vec());
    files.insert("Sub/Data.wolf", b"nor this".to_vec());
    let files = open_memory_files(files);
    assert_eq!(
        files.read("MapChip/Loose.png"),
        Some(b"MapChip/Loose.png".to_vec())
    );
    assert_eq!(files.read("Broken/anything.ogg"), None);
}

const SOUND: &str = "SE/rain.ogg";

/// A container holding `SOUND` (as `rain.ogg`, below its mount folder), with the registry that reads it.
fn se_container() -> (Vec<u8>, ContainerRegistry) {
    let archive = crate::stub_container::container(&[("rain.ogg", b"OggS rain")]);
    (archive, crate::stub_container::registry())
}

#[test]
fn memory_archives_mount_by_file_stem_below_loose_files() {
    let (archive, registry) = se_container();
    for path in ["SE.stub", "Data/SE.STUB"] {
        let mut files = memory(&["BasicData/Game.dat"]);
        files.insert(path, archive.clone());
        let files = open_memory_files_with(files, &registry);
        assert!(files.read(SOUND).unwrap().starts_with(b"OggS"), "{path}");
        assert!(files.list("SE").contains(&SOUND.to_owned()), "{path}");
        assert_eq!(
            files.read("BasicData/Game.dat"),
            Some(b"BasicData/Game.dat".to_vec())
        );
    }
    // A loose file shadows the same file inside the archive.
    let mut files = memory(&[]);
    files.insert("SE.stub", archive);
    files.insert(SOUND, b"loose".to_vec());
    assert_eq!(
        open_memory_files_with(files, &registry).read(SOUND),
        Some(b"loose".to_vec())
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_folder_lists_its_files_with_their_times_and_stays_inside_the_root() {
    let dir = std::env::temp_dir().join(format!("easywolf-savelist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Save/Nested")).unwrap();
    std::fs::write(dir.join("Save/SaveData01.sav"), b"a").unwrap();
    std::fs::write(dir.join("Save/System.sav"), b"b").unwrap();
    let mut listed = list_save_folder(&dir, "Save");
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<_> = listed.iter().map(|info| info.name.as_str()).collect();
    assert_eq!(names, ["Save/SaveData01.sav", "Save/System.sav"]);
    assert!(listed.iter().all(|info| info.modified.is_some()));
    // The root itself lists without a prefix; a folder that steps out, or
    // names a drive, lists nothing.
    assert!(list_save_folder(&dir, "").is_empty());
    assert!(list_save_folder(&dir, "../Save").is_empty());
    assert!(list_save_folder(&dir, "C:/Save").is_empty());
    assert!(list_save_folder(&dir, "Missing").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saves_are_written_under_the_folder_and_read_back() {
    use wolf_core::SaveFiles;
    let dir = std::env::temp_dir().join(format!("easywolf-diskgame-{}", std::process::id()));
    let folder = DiskGameFolder::new(dir.clone());
    assert_eq!(folder.root(), dir);
    assert_eq!(SaveFiles::read(&folder, "Save/SaveData01.sav"), None);
    assert!(SaveFiles::write(&folder, "Save\\SaveData01.sav", b"slot"));
    assert_eq!(
        std::fs::read(dir.join("Save/SaveData01.sav")).unwrap(),
        b"slot"
    );
    assert_eq!(
        SaveFiles::read(&folder, "Save/SaveData01.sav"),
        Some(b"slot".to_vec())
    );
    let listed = SaveFiles::list(&folder, "Save");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Save/SaveData01.sav");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn names_outside_the_folder_are_refused() {
    use wolf_core::{SaveFiles, StringHost};
    let dir = std::env::temp_dir().join(format!("easywolf-diskjail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = DiskGameFolder::new(dir.join("game"));
    for name in [
        "../escape.sav",
        "Save/../../escape.sav",
        "..\\escape.sav",
        "/etc/passwd",
        "C:\\Windows\\win.ini",
        "C:evil",
    ] {
        assert!(!SaveFiles::write(&folder, name, b"x"), "{name}");
        assert_eq!(SaveFiles::read(&folder, name), None, "{name}");
        assert!(!folder.write_file(name, b"x"), "{name}");
        assert_eq!(folder.read_file(name), None, "{name}");
    }
    assert!(!dir.join("escape.sav").exists());
    assert!(!dir.join("game").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn text_files_share_the_folder() {
    use wolf_core::StringHost;
    let dir = std::env::temp_dir().join(format!("easywolf-disktext-{}", std::process::id()));
    let folder = DiskGameFolder::new(dir.clone());
    assert!(folder.write_file("Data\\note.txt", b"hello"));
    assert_eq!(folder.read_file("Data/note.txt"), Some(b"hello".to_vec()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_measures_the_sound_files_it_reads() {
    use wolf_core::StringHost;
    let folder = MemoryGameFolder::new(None);
    // 8-bit mono at 8 kHz: 8000 bytes a second, 12000 bytes of samples.
    let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(8000u32.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend([1, 0, 8, 0]);
    wav.extend(b"data");
    wav.extend(12_000u32.to_le_bytes());
    wav.extend(vec![0; 12_000]);
    assert!(folder.write_file("Sound/beep.wav", &wav));
    assert_eq!(folder.sound_duration_ms("Sound/beep.wav"), Some(1500));
    assert_eq!(folder.sound_duration_ms("Sound/none.wav"), None);
    // Without a `Game.dat` there is no title.
    assert_eq!(folder.game_title(), None);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn folders_list_their_entries_by_name_and_refuse_the_rest() {
    use wolf_core::StringHost;
    let dir = std::env::temp_dir().join(format!("easywolf-disklist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Save/Sub")).unwrap();
    std::fs::create_dir_all(dir.join("Empty")).unwrap();
    std::fs::write(dir.join("Save/b.sav"), b"b").unwrap();
    std::fs::write(dir.join("Save/a.sav"), b"a").unwrap();
    let folder = DiskGameFolder::new(dir.clone());
    assert_eq!(
        folder.list_folder("Save"),
        Some(vec![
            "Sub".to_owned(),
            "a.sav".to_owned(),
            "b.sav".to_owned()
        ])
    );
    assert_eq!(folder.list_folder("Save\\Sub"), Some(Vec::new()));
    assert_eq!(folder.list_folder("Empty"), Some(Vec::new()));
    assert_eq!(folder.list_folder("Missing"), None);
    assert_eq!(folder.list_folder("Save/a.sav"), None, "a file");
    assert_eq!(folder.list_folder("../"), None, "outside the folder");
    assert_eq!(folder.list_folder("/etc"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn directory_archives_mount_below_the_loose_files() {
    let dir = std::env::temp_dir().join(format!("easywolf-hostdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("MapChip")).unwrap();
    std::fs::write(dir.join("MapChip/Loose.png"), b"png").unwrap();
    std::fs::write(dir.join("Broken.WOLF"), b"not an archive").unwrap();
    let files = open_dir_files(&dir);
    assert_eq!(files.read("mapchip/loose.png"), Some(b"png".to_vec()));
    assert_eq!(files.read("Broken/anything.ogg"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn root_archives_mount_below_any_files() {
    let plain: Arc<dyn GameFiles> = Arc::new(memory(&["BasicData/Game.dat"]));
    let same = mount_archives(plain);
    assert_eq!(same.list(""), ["BasicData"]);
    let (archive, registry) = se_container();
    let mut loose = memory(&["Sub/Nested.wolf"]);
    loose.insert("SE.stub", archive);
    loose.insert("Broken.wolf", b"not an archive".to_vec());
    let files = mount_archives_with(Arc::new(loose), &registry);
    assert!(files.read(SOUND).unwrap().starts_with(b"OggS"));
    assert_eq!(files.read("Broken/anything.ogg"), None);
}

/// A folder under the system temp folder, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-layered-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn base_game() -> MemoryFiles {
    let mut base = MemoryFiles::new();
    base.insert("BasicData/Game.dat", b"base game".to_vec());
    base.insert("BasicData/CommonEvent.dat", b"base common".to_vec());
    base.insert("MapData/Town.mps", b"base town".to_vec());
    base.insert("MapData/Cave.mps", b"base cave".to_vec());
    base
}

fn layered(layers: Vec<Arc<dyn GameFiles>>) -> LayeredFiles {
    LayeredFiles::new(layers)
}

#[test]
fn a_layer_whose_names_differ_by_case_replaces_the_file_and_adds_no_duplicate() {
    let patch = Scratch::new("case");
    patch.write("basicdata/commonevent.DAT", b"patched common");
    patch.write("mapdata/TOWN.mps", b"patched town");
    patch.write("mapdata/New.mps", b"new map");
    let files = layered(vec![
        Arc::new(DirFiles::new(&patch.0)),
        Arc::new(base_game()),
    ]);
    assert_eq!(
        files.read("BasicData/CommonEvent.dat"),
        Some(b"patched common".to_vec())
    );
    assert_eq!(
        files.read("MapData/Town.mps"),
        Some(b"patched town".to_vec())
    );
    assert_eq!(files.read("MapData/Cave.mps"), Some(b"base cave".to_vec()));
    assert_eq!(files.read("MapData/New.mps"), Some(b"new map".to_vec()));
    assert_eq!(files.read("MapData/Missing.mps"), None);
    // Every spelling reaches the patch.
    assert_eq!(
        files.read("MAPDATA/town.MPS"),
        Some(b"patched town".to_vec())
    );
    // One entry per file, in the highest layer's spelling.
    assert_eq!(
        files.list("BasicData"),
        ["BasicData/Game.dat", "BasicData/commonevent.DAT"]
    );
    assert_eq!(
        files.list("MapData"),
        ["MapData/Cave.mps", "MapData/New.mps", "MapData/TOWN.mps"]
    );
}

#[test]
fn the_listing_of_a_folder_in_the_spelling_of_the_top_layer_still_shows_the_lower_layers() {
    let patch = Scratch::new("dirs");
    patch.write("mapdata/New.mps", b"new map");
    let files = layered(vec![
        Arc::new(DirFiles::new(&patch.0)),
        Arc::new(base_game()),
    ]);
    // The root lists `mapdata` (the patch) once, not beside `MapData` (the base)...
    let root = files.list("");
    assert_eq!(root, ["BasicData", "mapdata"]);
    // ...and listing it by that name reaches the base's `MapData` as well.
    assert_eq!(
        files.list("mapdata"),
        ["mapdata/Cave.mps", "mapdata/New.mps", "mapdata/Town.mps"]
    );
    // The path listed reads, whichever layer holds it.
    assert_eq!(
        files.read("mapdata/Town.mps"),
        Some(b"base town".to_vec()),
        "the base's file is reached through the spelling its listing showed"
    );
    assert_eq!(files.read("mapdata/New.mps"), Some(b"new map".to_vec()));
}

#[test]
fn the_higher_of_two_layers_wins_and_reordering_flips_it() {
    let (low, high) = (Scratch::new("low"), Scratch::new("high"));
    low.write("MapData/Town.mps", b"low");
    low.write("MapData/OnlyLow.mps", b"only low");
    high.write("mapdata/town.mps", b"high");
    let dirs = |first: &Scratch, second: &Scratch| -> Vec<Arc<dyn GameFiles>> {
        vec![
            Arc::new(DirFiles::new(&first.0)),
            Arc::new(DirFiles::new(&second.0)),
            Arc::new(base_game()),
        ]
    };
    let files = layered(dirs(&high, &low));
    assert_eq!(files.read("MapData/Town.mps"), Some(b"high".to_vec()));
    assert_eq!(
        files.read("MapData/OnlyLow.mps"),
        Some(b"only low".to_vec())
    );
    assert_eq!(
        files.list("MapData"),
        [
            "MapData/Cave.mps",
            "MapData/OnlyLow.mps",
            "MapData/town.mps"
        ],
    );
    let flipped = layered(dirs(&low, &high));
    assert_eq!(flipped.read("MapData/Town.mps"), Some(b"low".to_vec()));
    assert_eq!(
        flipped.list("MapData"),
        [
            "MapData/Cave.mps",
            "MapData/OnlyLow.mps",
            "MapData/Town.mps"
        ],
    );
}

#[test]
fn a_layer_with_nothing_in_it_serves_the_base_as_the_base_does() {
    let empty = Scratch::new("empty");
    let base = Arc::new(base_game());
    let files = layered(vec![Arc::new(DirFiles::new(&empty.0)), base.clone()]);
    for dir in ["", "BasicData", "MapData", "Nowhere"] {
        assert_eq!(files.list(dir), base.list(dir), "{dir:?}");
    }
    for path in [
        "BasicData/Game.dat",
        "BasicData/CommonEvent.dat",
        "MapData/Town.mps",
        "MapData/Cave.mps",
        "MapData/Gone.mps",
    ] {
        assert_eq!(files.read(path), base.read(path), "{path}");
    }
    // Before any listing showed a spelling, a base that matches exactly is asked what it was
    // asked without the layer.
    let fresh = layered(vec![Arc::new(DirFiles::new(&empty.0)), base.clone()]);
    assert_eq!(
        fresh.read("mapdata/town.mps"),
        base.read("mapdata/town.mps")
    );
}

#[test]
fn pending_files_and_refusals_come_from_the_layers() {
    #[derive(Debug)]
    struct Refusing;
    impl GameFiles for Refusing {
        fn read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
        fn list(&self, _: &str) -> Vec<String> {
            Vec::new()
        }
        fn is_pending(&self, path: &str) -> bool {
            path == "Later.png"
        }
        fn refusal(&self) -> Option<Refusal> {
            Some(Refusal::NeedsKey)
        }
    }
    let files = layered(vec![Arc::new(MemoryFiles::new()), Arc::new(Refusing)]);
    assert!(files.is_pending("Later.png"));
    assert!(!files.is_pending("Now.png"));
    assert_eq!(files.refusal(), Some(Refusal::NeedsKey));
}

/// A set of files whose answer to [`GameFiles::has_protected_name`] is chosen, and that counts
/// the folders listed.
#[derive(Debug)]
struct Probe {
    inner: MemoryFiles,
    knows_names: bool,
    lists: std::sync::atomic::AtomicUsize,
}

impl Probe {
    fn new(paths: &[&str], knows_names: bool) -> Self {
        Self {
            inner: memory(paths),
            knows_names,
            lists: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl GameFiles for Probe {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.inner.read(path)
    }

    fn list(&self, dir: &str) -> Vec<String> {
        self.lists
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.list(dir)
    }

    fn has_protected_name(&self) -> Option<bool> {
        self.knows_names.then(|| self.inner.has_protected_name())?
    }
}

#[test]
fn a_table_of_files_knows_its_protected_names_by_every_part_of_a_path() {
    let has = |paths: &[&str]| memory(paths).has_protected_name();
    assert_eq!(has(&[]), Some(false));
    assert_eq!(
        has(&["Pic/a.png", "Fonts/a.ttf.wolfx", "wolfx.txt"]),
        Some(false)
    );
    assert_eq!(has(&["Pic/Hero/Deep/a.png.WOLFX"]), Some(true));
    assert_eq!(has(&["a.wolfx"]), Some(true));
    // Like the walk by listing, a folder called like a protected file counts.
    assert_eq!(has(&["Pic/b.png.wolfx/c.png"]), Some(true));
}

#[test]
fn a_layer_that_knows_its_names_is_not_listed_and_one_that_cannot_is_walked() {
    let clean = || Probe::new(&["Pic/a.png", "Pic/Hero/b.png"], true);
    let walked_clean = || Probe::new(&["Pic/a.png", "Pic/Hero/b.png"], false);
    let walked_protected = || Probe::new(&["Pic/Hero/Deep/c.png.wolfx"], false);

    let (known, walked) = (Arc::new(clean()), Arc::new(walked_clean()));
    let mut fallback = FallbackFiles::new();
    fallback.push(known.clone());
    fallback.push(walked.clone());
    assert_eq!(fallback.has_protected_name(), Some(false));
    assert_eq!(
        known.lists.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "it answered by its names"
    );
    assert!(
        walked.lists.load(std::sync::atomic::Ordering::Relaxed) > 1,
        "the other was walked"
    );

    // A protected name in a layer that is walked, or in one that knows its names.
    let mut fallback = FallbackFiles::new();
    fallback.push(Arc::new(clean()));
    fallback.push(Arc::new(walked_protected()));
    assert_eq!(fallback.has_protected_name(), Some(true));
    assert_eq!(
        crate::refusal::refusal_of(&fallback),
        Some(Refusal::Protected)
    );
    let mut fallback = FallbackFiles::new();
    fallback.push(Arc::new(Probe::new(&["Pic/c.png.wolfx"], true)));
    fallback.push(Arc::new(walked_clean()));
    assert_eq!(fallback.has_protected_name(), Some(true));

    // The layers of a patched game answer the same way.
    let (known, walked) = (Arc::new(clean()), Arc::new(walked_protected()));
    let layered = LayeredFiles::new(vec![known.clone(), walked.clone()]);
    assert_eq!(layered.has_protected_name(), Some(true));
    assert_eq!(known.lists.load(std::sync::atomic::Ordering::Relaxed), 0);
    let layered = LayeredFiles::new(vec![Arc::new(clean()), Arc::new(walked_clean())]);
    assert_eq!(layered.has_protected_name(), Some(false));
    assert_eq!(FallbackFiles::new().has_protected_name(), Some(false));
}

#[test]
fn the_folder_swapped_for_basic_data_is_checked_by_name_or_by_its_listing() {
    let paths = ["BasicData/old.png.wolfx", "BasicData-basic/Game.dat"];
    // Files that know their names are checked in every folder, the hidden one too.
    let known: Arc<dyn GameFiles> = Arc::new(Probe::new(&paths, true));
    let swapped = use_basic_folder(known, &["BasicData-basic"]);
    assert_eq!(swapped.has_protected_name(), Some(true));
    // Files that do not are walked as the swapped files list them: the hidden folder is not seen.
    let walked: Arc<dyn GameFiles> = Arc::new(Probe::new(&paths, false));
    let swapped = use_basic_folder(walked, &["BasicData-basic"]);
    assert_eq!(swapped.has_protected_name(), Some(false));
    let walked: Arc<dyn GameFiles> = Arc::new(Probe::new(
        &["BasicData-basic/x.png.wolfx", "BasicData/Game.dat"],
        false,
    ));
    let swapped = use_basic_folder(walked, &["BasicData-basic"]);
    assert_eq!(swapped.has_protected_name(), Some(true));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_folder_on_disk_knows_its_protected_names_without_listing_each_file() {
    let (clean, protected, absent) = (
        Scratch::new("wolfx-clean"),
        Scratch::new("wolfx-found"),
        Scratch::new("wolfx-absent"),
    );
    clean.write("Pic/Hero/a.png", b"png");
    clean.write("Fonts/b.ttf.wolfx", b"font");
    clean.write("wolfx.txt", b"x");
    protected.write("Pic/Hero/Deep/a.png.wolfx", b"x");
    assert_eq!(DirFiles::new(&clean.0).has_protected_name(), Some(false));
    assert_eq!(DirFiles::new(&protected.0).has_protected_name(), Some(true));
    assert_eq!(DirFiles::new(&absent.0).has_protected_name(), Some(false));
    assert_eq!(
        DirFiles::new(&absent.0.join("Nowhere")).has_protected_name(),
        Some(false)
    );
    assert_eq!(
        crate::refusal::refusal_of(&DirFiles::new(&protected.0)),
        Some(Refusal::Protected)
    );
    assert_eq!(crate::refusal::refusal_of(&DirFiles::new(&clean.0)), None);
}

#[cfg(unix)]
mod folder_index {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::time::{Duration, SystemTime};

    /// A scratch folder, or `None` where the filesystem ignores case: the exact path then
    /// opens any spelling, so no folder is listed and two spellings name one file.
    fn case_sensitive_scratch(tag: &str) -> Option<Scratch> {
        let scratch = Scratch::new(tag);
        scratch.write("case-probe", b"");
        let ignores_case = scratch.0.join("CASE-PROBE").exists();
        std::fs::remove_file(scratch.0.join("case-probe")).unwrap();
        (!ignores_case).then_some(scratch)
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn remembered(files: &DirFiles) -> Vec<bool> {
        let folders = files.folders.lock().unwrap();
        let mut all: Vec<_> = folders.iter().collect();
        all.sort_by_key(|(path, _)| (*path).clone());
        all.into_iter().map(|(_, index)| index.settled).collect()
    }

    #[test]
    fn a_settled_folder_is_listed_once_and_listed_again_when_it_changes() {
        let Some(scratch) = case_sensitive_scratch("index-settled") else {
            return;
        };
        scratch.write("Systemfile/Title.PNG", b"title");
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        for folder in [scratch.0.clone(), scratch.0.join("Systemfile")] {
            set_mtime(&folder, long_ago);
        }
        let files = DirFiles::new(&scratch.0);
        assert_eq!(files.read("SystemFile/title.png"), Some(b"title".to_vec()));
        assert_eq!(
            remembered(&files),
            [true, true],
            "both folders were listed once"
        );
        assert!(files.open_source("systemfile/TITLE.png").is_some());
        assert_eq!(files.read("systemfile/Missing.png"), None);
        assert_eq!(files.read("Nowhere/Title.png"), None);

        // A file that appears without the folder's time moving is not seen: the remembered
        // listing stands in for the folder...
        scratch.write("Systemfile/New.PNG", b"new");
        set_mtime(&scratch.0.join("Systemfile"), long_ago);
        assert_eq!(files.read("SystemFile/new.png"), None);
        assert_eq!(
            files.list("SYSTEMFILE"),
            ["SYSTEMFILE/New.PNG", "SYSTEMFILE/Title.PNG"]
        );
        // ...and once the time moves the folder is listed afresh.
        set_mtime(
            &scratch.0.join("Systemfile"),
            long_ago + Duration::from_secs(10),
        );
        assert_eq!(files.read("SystemFile/new.png"), Some(b"new".to_vec()));
        assert_eq!(files.read("SystemFile/title.png"), Some(b"title".to_vec()));
    }

    #[test]
    fn a_folder_that_was_just_written_is_never_trusted() {
        let Some(scratch) = case_sensitive_scratch("index-fresh") else {
            return;
        };
        scratch.write("Systemfile/Title.PNG", b"title");
        let files = DirFiles::new(&scratch.0);
        assert_eq!(files.read("SystemFile/title.png"), Some(b"title".to_vec()));
        assert_eq!(
            remembered(&files),
            [false, false],
            "listed, but not settled"
        );
        // A file made at once after the listing is found, whatever its spelling.
        scratch.write("Systemfile/New.PNG", b"new");
        assert_eq!(files.read("SystemFile/new.png"), Some(b"new".to_vec()));
        scratch.write("Other/Extra.dat", b"extra");
        assert_eq!(files.read("OTHER/extra.DAT"), Some(b"extra".to_vec()));
    }

    #[test]
    fn two_spellings_still_take_the_first_sorted_and_the_exact_one_wins() {
        let Some(scratch) = case_sensitive_scratch("index-twins") else {
            return;
        };
        scratch.write("Data/CommonEvent.dat", b"original");
        scratch.write("Data/commonevent.dat", b"patch");
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        for folder in [scratch.0.clone(), scratch.0.join("Data")] {
            set_mtime(&folder, long_ago);
        }
        let files = DirFiles::new(&scratch.0);
        for _ in 0..2 {
            assert_eq!(
                files.read("DATA/COMMONEVENT.DAT"),
                Some(b"original".to_vec())
            );
            assert_eq!(files.read("data/commonevent.dat"), Some(b"patch".to_vec()));
        }
        assert!(remembered(&files).iter().all(|settled| *settled));
    }

    #[test]
    fn a_copy_of_the_files_starts_with_no_folder_remembered() {
        let Some(scratch) = case_sensitive_scratch("index-clone") else {
            return;
        };
        scratch.write("Systemfile/Title.PNG", b"title");
        let files = DirFiles::new(&scratch.0);
        assert!(files.read("SystemFile/title.png").is_some());
        assert!(!remembered(&files).is_empty());
        let copy = files.clone();
        assert!(remembered(&copy).is_empty());
        assert_eq!(copy, files);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_tables_of_a_folders_archives_are_read_once_and_mounted_again() {
    use crate::archive_fixtures::{V3_PLACEHOLDER_PASSWORD, v3_archive};
    fn assert_send<T: Send>() {}
    assert_send::<DirLayers>();

    let dir = Scratch::new("layers");
    dir.write("Pic/Loose.png", b"loose");
    dir.write(
        "SE.wolf",
        &v3_archive(&V3_PLACEHOLDER_PASSWORD, &[("Step.ogg", b"step")]),
    );
    dir.write(
        "BGM.wolf",
        &v3_archive(b"another password", &[("Song.ogg", b"song")]),
    );
    dir.write("Broken.wolf", b"not an archive");
    let keyed = ContainerRegistry::builtin().with_game_passphrase(V3_PLACEHOLDER_PASSWORD.to_vec());

    let layers = DirLayers::open(&dir.0, &keyed);
    assert_eq!(layers.data_dir(), dir.0);
    // The first mount is what `open_dir_files_with` makes.
    let plain = open_dir_files_with(&dir.0, &keyed);
    let first = layers.files(&keyed);
    for files in [&plain, &first] {
        assert_eq!(files.read("Pic/loose.png"), Some(b"loose".to_vec()));
        assert_eq!(files.read("SE/Step.ogg"), Some(b"step".to_vec()));
        assert_eq!(
            files.read("BGM/Song.ogg"),
            None,
            "locked with another password"
        );
        assert_eq!(files.read("Broken/anything.ogg"), None);
        assert_eq!(files.refusal(), Some(Refusal::WrongKey));
        // The archive files themselves are loose files of the folder.
        assert_eq!(
            files.list(""),
            ["BGM.wolf", "Broken.wolf", "Pic", "SE", "SE.wolf"]
        );
    }
    // Mounted again with a registry that holds no passphrase, so that an archive opened afresh
    // would be refused: the table read the first time is the one mounted.
    let unkeyed = ContainerRegistry::builtin();
    let again = layers.files(&unkeyed);
    assert_eq!(again.read("SE/Step.ogg"), Some(b"step".to_vec()));
    assert_eq!(
        again.refusal(),
        Some(Refusal::WrongKey),
        "the refusal is kept"
    );
    assert_eq!(
        open_dir_files_with(&dir.0, &unkeyed).read("SE/Step.ogg"),
        None
    );

    // The mounts are independent: each holds its own copy of the table and its own file.
    drop(first);
    assert_eq!(again.read("SE/step.OGG"), Some(b"step".to_vec()));
}

#[test]
#[cfg(target_os = "linux")]
fn a_path_found_ignoring_case_is_remembered_while_it_is_there() {
    let folder = Scratch::new("resolved");
    folder.write("Picture/Face.PNG", b"first");
    let files = DirFiles::new(&folder.0);
    assert_eq!(
        files.read("picture/face.png").as_deref(),
        Some(&b"first"[..])
    );
    assert_eq!(
        files.resolved.lock().unwrap().get("picture/face.png"),
        Some(&folder.0.join("Picture/Face.PNG"))
    );
    // Read again from the remembered path.
    assert_eq!(
        files.read("picture/face.png").as_deref(),
        Some(&b"first"[..])
    );
    // The file renamed: the remembered path is gone, and the walk finds the new one.
    std::fs::rename(
        folder.0.join("Picture/Face.PNG"),
        folder.0.join("Picture/FACE.png"),
    )
    .unwrap();
    assert_eq!(
        files.read("picture/face.png").as_deref(),
        Some(&b"first"[..])
    );
    // Removed: nothing.
    std::fs::remove_file(folder.0.join("Picture/FACE.png")).unwrap();
    assert_eq!(files.read("picture/face.png"), None);
}

/// The file table every backend of the parity test serves, relative to the data root: a folder
/// spelled two ways, a name in Japanese, and one name in two spellings.
#[cfg(target_os = "linux")]
const PARITY_FILES: [&str; 6] = [
    "BasicData/Game.dat",
    "MapChip/EXb_04太古の森_at水01.png",
    "Data/CommonEvent.dat",
    "Data/commonevent.dat",
    "Data/Other.dat",
    "data/Extra.dat",
];

/// Every backend of one game, each holding [`PARITY_FILES`] whose content is the path itself:
/// a folder on disk, a memory table, a ZIP file read when asked, and a streamed archive with
/// everything fetched. The scratch folders live as long as the backends.
#[cfg(target_os = "linux")]
type BackendList = Vec<(&'static str, Arc<dyn GameFiles>)>;

#[cfg(target_os = "linux")]
fn parity_backends() -> (BackendList, Vec<Scratch>) {
    use crate::sideload::test_support::zip;
    use crate::sideload::{read_zip_directory, test_support};
    let _ = test_support::crc32;
    let folder = Scratch::new("parity-dir");
    let mut memory = MemoryFiles::new();
    for path in PARITY_FILES {
        folder.write(path, path.as_bytes());
        memory.insert(path, path.as_bytes().to_vec());
    }
    let names: Vec<String> = PARITY_FILES
        .iter()
        .map(|path| format!("Game/Data/{path}"))
        .collect();
    let entries: Vec<(&[u8], &[u8], bool)> = names
        .iter()
        .zip(PARITY_FILES)
        .map(|(name, path)| (name.as_bytes(), path.as_bytes(), false))
        .collect();
    let archive = zip(&entries);
    let zip_folder = Scratch::new("parity-zip");
    zip_folder.write("game.zip", &archive);
    let (zip_files, _fonts) = crate::zip_files::open_zip_parts(
        &zip_folder.0.join("game.zip"),
        crate::ArchiveNames::BUILTIN,
    )
    .unwrap();
    let index = StreamingIndex::new(read_zip_directory(&archive).unwrap(), archive.len() as u64);
    let streamed = StreamingVfs::new(Some(index));
    for path in PARITY_FILES {
        streamed.insert(path, path.as_bytes().to_vec());
    }
    let backends: Vec<(&'static str, Arc<dyn GameFiles>)> = vec![
        ("dir", Arc::new(DirFiles::new(&folder.0))),
        ("memory", Arc::new(memory)),
        ("zip", Arc::new(zip_files)),
        ("streaming", Arc::new(streamed)),
    ];
    (backends, vec![folder, zip_folder])
}

#[cfg(target_os = "linux")]
use crate::streaming::{StreamingIndex, StreamingVfs};

/// A game's paths come from a case-insensitive Windows disk, so every way of serving a game
/// answers a path in any spelling, with the `\` of WOLF paths, and lists a folder in any
/// spelling alike: the same bytes, and the same entries named as the caller spelled the folder.
#[test]
#[cfg(target_os = "linux")]
fn every_backend_resolves_and_lists_ignoring_case_alike() {
    let (backends, _scratch) = parity_backends();
    let reads = [
        "MapChip/EXb_04太古の森_at水01.png",
        "Mapchip/EXb_04太古の森_at水01.png",
        r"\mapchip\EXb_04太古の森_at水01.png",
        "/MAPCHIP/exb_04太古の森_AT水01.PNG",
        "Data/CommonEvent.dat",
        "Data/commonevent.dat",
        "Data/COMMONEVENT.DAT",
        "Data/Missing.dat",
    ];
    for probe in reads {
        let expected = backends[0].1.read(&data_path(probe));
        for (name, files) in &backends {
            assert_eq!(
                files.read(&data_path(probe)),
                expected,
                "{name} read {probe}"
            );
        }
    }
    let one = |path: &str| backends[1].1.read(path);
    assert_eq!(
        one("Data/COMMONEVENT.DAT"),
        Some(b"Data/CommonEvent.dat".to_vec())
    );
    assert_eq!(
        one("Data/commonevent.dat"),
        Some(b"Data/commonevent.dat".to_vec())
    );
    assert_eq!(one("Data/Missing.dat"), None);
    for dir in [
        "", "mapchip", "MapChip", "Data", "data", "DATA", "Missing", "/data/",
    ] {
        let expected = backends[0].1.list(dir);
        for (name, files) in &backends {
            assert_eq!(files.list(dir), expected, "{name} list {dir:?}");
        }
    }
    let list = |dir: &str| backends[1].1.list(dir);
    assert_eq!(list(""), ["BasicData", "Data", "MapChip"]);
    assert_eq!(list("mapchip"), ["mapchip/EXb_04太古の森_at水01.png"]);
    assert_eq!(list("data"), ["data/Extra.dat"]);
    assert_eq!(list("DATA"), ["DATA/CommonEvent.dat", "DATA/Other.dat"]);
    assert_eq!(list("Missing"), Vec::<String>::new());
}

/// Bytes read through [`ByteSource`], counting how many were asked for.
struct Counted {
    bytes: Vec<u8>,
    read: std::sync::atomic::AtomicUsize,
}

impl Counted {
    fn new(bytes: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            bytes: bytes.to_vec(),
            read: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn read_so_far(&self) -> usize {
        self.read.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl ByteSource for Counted {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.read
            .fetch_add(buf.len(), std::sync::atomic::Ordering::SeqCst);
        self.bytes.read_at(offset, buf)
    }
}

#[test]
fn a_file_held_by_a_source_reads_and_compares_as_a_held_one() {
    let mut sourced = MemoryFiles::new();
    sourced.insert_source("Pic/A.png", Counted::new(b"abc"));
    sourced.insert_executable_source("Game.exe", Counted::new(b"exe"));
    sourced.insert("Pic/B.png", b"held".to_vec());

    assert_eq!(sourced.read("pic/a.png"), Some(b"abc".to_vec()));
    assert_eq!(sourced.list("Pic"), ["Pic/A.png", "Pic/B.png"]);
    assert!(sourced.open_source("pic/a.png").is_some());
    assert!(sourced.open_source("Pic/B.png").is_none());
    assert_eq!(
        sourced.open_executable("game.EXE").map(|exe| exe.len()),
        Some(3)
    );

    let mut held = MemoryFiles::new();
    held.insert("Pic/A.png", b"abc".to_vec());
    held.insert("Pic/B.png", b"held".to_vec());
    assert_eq!(sourced, held);
    assert_eq!(sourced.clone(), sourced);
    held.insert("Pic/A.png", b"ab!".to_vec());
    assert_ne!(sourced, held);
}

#[test]
fn an_archive_held_by_a_source_is_mounted_without_being_read_whole() {
    use crate::archive_fixtures::{V3_PLACEHOLDER_PASSWORD, patterned, v3_archive};

    let large = patterned(1, 300_000);
    let archive = v3_archive(
        &V3_PLACEHOLDER_PASSWORD,
        &[("Step.ogg", b"step"), ("Large.ogg", &large)],
    );
    let source = Counted::new(&archive);
    let mut memory = MemoryFiles::new();
    memory.insert_source("SE.wolf", source.clone());
    let keyed = ContainerRegistry::builtin().with_game_passphrase(V3_PLACEHOLDER_PASSWORD.to_vec());

    let files = open_shared_memory_files_with(Arc::new(memory), &keyed);
    assert_eq!(files.read("SE/Step.ogg"), Some(b"step".to_vec()));
    assert_eq!(files.refusal(), None);
    assert!(
        source.read_so_far() < large.len(),
        "{} of {} bytes read",
        source.read_so_far(),
        archive.len()
    );
    assert_eq!(files.read("SE/Large.ogg"), Some(large));
}

#[test]
fn a_memory_folder_lists_an_archive_as_its_file_and_not_as_its_folder() {
    // The layers of a mounted game: the files as stored, then each archive as a folder.
    let mut files = FallbackFiles::new();
    files.push(Arc::new(memory(&["BGM.wolf", "SE.WOLF", "Loose/a.png"])));
    files.push(Arc::new(memory(&["BGM/song.ogg", "se/step.ogg"])));
    let folder = MemoryGameFolder::new(Some(Arc::new(files)));
    assert_eq!(
        wolf_core::StringHost::list_folder(&folder, "Data"),
        Some(vec![
            "BGM.wolf".to_owned(),
            "Loose".to_owned(),
            "SE.WOLF".to_owned()
        ])
    );
}

#[test]
fn game_folders_ignore_the_case_of_a_save_name() {
    use wolf_core::SaveFiles;
    let root = std::env::temp_dir().join(format!("easywolf-case-saves-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folders: [Box<dyn SaveFiles>; 2] = [
        Box::new(MemoryGameFolder::new(None)),
        Box::new(DiskGameFolder::new(root.clone())),
    ];
    for folder in folders {
        assert!(folder.write("Save/System.sav", b"one"));
        assert_eq!(folder.read("save/system.sav").as_deref(), Some(&b"one"[..]));
        assert!(folder.write("save/SYSTEM.sav", b"two"));
        assert_eq!(folder.read("Save/System.sav").as_deref(), Some(&b"two"[..]));
        let names: Vec<String> = folder.list("Save").into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Save/System.sav"]);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// An empty folder for a test of how saves are written.
#[cfg(not(target_arch = "wasm32"))]
fn scratch_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("easywolf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(not(target_arch = "wasm32"))]
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_is_replaced_whole_and_nothing_is_left_behind() {
    use wolf_core::{SaveFiles, StringHost};
    let dir = scratch_folder("swap-save");
    let folder = DiskGameFolder::new(&dir);
    assert!(SaveFiles::write(
        &folder,
        "Save/SaveData01.sav",
        &[1; 70_000]
    ));
    assert!(SaveFiles::write(&folder, "Save/SaveData01.sav", b"short"));
    assert!(folder.write_file("Save/note.txt", b"text"));
    assert_eq!(
        std::fs::read(dir.join("Save/SaveData01.sav")).unwrap(),
        b"short"
    );
    assert_eq!(names_in(&dir.join("Save")), ["SaveData01.sav", "note.txt"]);
    // A save written under another case keeps its name, on any disk.
    assert!(SaveFiles::write(&folder, "Save/SAVEDATA01.SAV", b"upper"));
    assert_eq!(names_in(&dir.join("Save")), ["SaveData01.sav", "note.txt"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_old_save_survives_a_write_that_runs_out_of_room() {
    let dir = scratch_folder("full-disk");
    let save = dir.join("SaveData01.sav");
    std::fs::write(&save, b"old").unwrap();
    let full = |_: &Path, _: &[u8]| Err(std::io::Error::from(std::io::ErrorKind::StorageFull));

    assert!(write_save_with(&save, b"much longer", full).is_err());
    assert_eq!(std::fs::read(&save).unwrap(), b"old");
    assert!(write_save_with(&dir.join("new.sav"), b"new", full).is_err());
    assert_eq!(names_in(&dir), ["SaveData01.sav"]);
    // Bytes that fit where the old ones were are written over them, as before.
    assert!(write_save_with(&save, b"two", full).is_ok());
    assert_eq!(std::fs::read(&save).unwrap(), b"two");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_is_written_over_where_the_swap_cannot_work() {
    let dir = scratch_folder("no-swap");
    let save = dir.join("SaveData01.sav");
    std::fs::write(&save, b"old").unwrap();
    let refused =
        |_: &Path, _: &[u8]| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    write_save_with(&save, b"new and longer", refused).unwrap();
    assert_eq!(std::fs::read(&save).unwrap(), b"new and longer");

    // The temporary file cannot be made: a folder has its name.
    std::fs::create_dir(dir.join(".SaveData01.sav.ew-tmp")).unwrap();
    write_save(&save, b"again").unwrap();
    assert_eq!(std::fs::read(&save).unwrap(), b"again");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_read_only_save_is_not_replaced() {
    let dir = scratch_folder("read-only-save");
    let save = dir.join("SaveData01.sav");
    std::fs::write(&save, b"old").unwrap();
    let mut permissions = std::fs::metadata(&save).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&save, permissions.clone()).unwrap();
    // The superuser may write a read-only file; anyone else may not.
    let may_write = std::fs::File::options().write(true).open(&save).is_ok();
    assert_eq!(write_save(&save, b"new").is_ok(), may_write);
    assert!(std::fs::metadata(&save).unwrap().permissions().readonly());
    assert_eq!(names_in(&dir), ["SaveData01.sav"]);
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "to delete the folder"
    )]
    permissions.set_readonly(false);
    std::fs::set_permissions(&save, permissions).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program that holds the save open without sharing its deletion, as most do.
#[cfg(windows)]
#[test]
fn a_save_another_program_holds_open_is_written_over() {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ: u32 = 1;
    const SHARE_WRITE: u32 = 2;
    let dir = scratch_folder("held-save");
    let save = dir.join("SaveData01.sav");
    std::fs::write(&save, b"old").unwrap();
    let held = |share| {
        std::fs::File::options()
            .read(true)
            .share_mode(share)
            .open(&save)
            .unwrap()
    };
    let holder = held(SHARE_READ | SHARE_WRITE);
    write_save(&save, b"new").unwrap();
    drop(holder);
    assert_eq!(std::fs::read(&save).unwrap(), b"new");
    // One that forbids writing too: the save fails, as it did, and the file stays.
    let holder = held(SHARE_READ);
    assert!(write_save(&save, b"lost").is_err());
    drop(holder);
    assert_eq!(std::fs::read(&save).unwrap(), b"new");
    assert_eq!(names_in(&dir), ["SaveData01.sav"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_linked_save_stays_a_link_and_keeps_its_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = scratch_folder("linked-save");
    let real = dir.join("real.sav");
    let link = dir.join("SaveData01.sav");
    std::fs::write(&real, b"old").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&real, &link).unwrap();
    write_save(&link, b"new").unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read(&real).unwrap(), b"new");
    assert_eq!(
        std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // A link that leads nowhere yet is written through.
    std::fs::remove_file(&real).unwrap();
    write_save(&link, b"made").unwrap();
    assert_eq!(std::fs::read(&real).unwrap(), b"made");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_temporary_file_a_crash_left_is_in_no_listing() {
    use wolf_core::{SaveFiles, StringHost};
    let dir = scratch_folder("left-over");
    std::fs::create_dir_all(dir.join("Save")).unwrap();
    std::fs::write(dir.join("Save/SaveData01.sav"), b"a").unwrap();
    std::fs::write(dir.join("Save/.SaveData02.sav.ew-tmp"), b"half").unwrap();
    let folder = DiskGameFolder::new(&dir);
    let listed: Vec<String> = SaveFiles::list(&folder, "Save")
        .into_iter()
        .map(|info| info.name)
        .collect();
    assert_eq!(listed, ["Save/SaveData01.sav"]);
    assert_eq!(folder.list_folder("Save").unwrap(), ["SaveData01.sav"]);
    assert_eq!(SaveFiles::read(&folder, "Save/SaveData02.sav"), None);
    let _ = std::fs::remove_dir_all(&dir);
}
