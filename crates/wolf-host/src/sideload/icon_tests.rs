//! Which picture a game is listed with, for each way it can lie on a disk.

use wolf_parsers::extract_pe_icon;
use wolf_parsers::pe_icon::fixture::synthetic_pe;

use super::test_support::{ZipFile, zip_files};
use super::{
    EntryReader, GameDescriptor, ZipIcons, dir_icon, import_plan, read_zip_directory_from,
};

/// An executable whose icon is made of `mark`, and that icon.
fn program(mark: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let exe = synthetic_pe(mark, 32, 32);
    let icon = extract_pe_icon(&exe).expect("an icon");
    (exe, icon)
}

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ew-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a folder");
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The icon of a game holding `files` beside its `Data` folder, zipped and as a folder; the two
/// agree.
fn icon_of(name: &str, files: &[(&str, &[u8])]) -> Option<Vec<u8>> {
    let scratch = Scratch::new(name);
    let folder = scratch.0.join("Game");
    std::fs::create_dir_all(folder.join("Data/BasicData")).expect("a data folder");
    std::fs::write(folder.join("Data/BasicData/Game.dat"), b"").expect("Game.dat");
    let names: Vec<String> = files
        .iter()
        .map(|(file, _)| format!("Game/{file}"))
        .collect();
    let mut entries = vec![ZipFile::new(b"Game/Data/BasicData/Game.dat", b"", false)];
    for (entry, (file, content)) in names.iter().zip(files) {
        std::fs::write(folder.join(file), content).expect("a game file");
        entries.push(ZipFile::new(entry.as_bytes(), content, true));
    }
    let archive = scratch.0.join("Game.zip");
    std::fs::write(&archive, zip_files(&entries)).expect("an archive");
    let zipped = GameDescriptor::from_zip(&archive).expect("a game").icon;
    assert_eq!(
        zipped,
        dir_icon(&folder),
        "{name}: the folder and the zip differ"
    );
    zipped
}

#[test]
fn a_game_with_only_the_pro_executable_takes_its_icon() {
    let (pro, icon) = program(b"pro");
    let (config, _) = program(b"config");
    let found = icon_of("pro", &[("GamePro.exe", &pro), ("Config.exe", &config)]);
    assert_eq!(found, Some(icon));
}

#[test]
fn a_game_with_a_renamed_executable_takes_its_icon() {
    let (other, icon) = program(b"other");
    let found = icon_of("renamed", &[("\u{3046}\u{3055}\u{304e}.EXE", &other)]);
    assert_eq!(found, Some(icon));
}

#[test]
fn the_game_executable_comes_before_the_pro_one_and_that_before_any_other() {
    let (game, game_icon) = program(b"game");
    let (pro, pro_icon) = program(b"pro");
    let (other, _) = program(b"other");
    let all: [(&str, &[u8]); 3] = [
        ("A.exe", &other),
        ("GamePro.exe", &pro),
        ("Game.exe", &game),
    ];
    assert_eq!(icon_of("order", &all), Some(game_icon));
    assert_eq!(icon_of("order-pro", &all[..2]), Some(pro_icon));
}

#[test]
fn an_executable_without_an_icon_is_passed_over() {
    let (pro, icon) = program(b"pro");
    let found = icon_of(
        "bare",
        &[("Game.exe", b"MZ and no more"), ("GamePro.exe", &pro)],
    );
    assert_eq!(found, Some(icon));
}

#[test]
fn the_helpers_of_a_game_never_give_its_icon() {
    let (helper, _) = program(b"helper");
    let files: [(&str, &[u8]); 2] = [("Config.exe", &helper), ("Editor.exe", &helper)];
    assert_eq!(icon_of("helpers", &files), None);
}

#[test]
fn the_loose_game_icon_still_comes_before_every_executable() {
    let (game, _) = program(b"game");
    let found = icon_of("loose", &[("Game.ico", b"loose"), ("Game.exe", &game)]);
    assert_eq!(found, Some(b"loose".to_vec()));
}

#[test]
fn an_import_looks_for_the_icon_in_the_same_order() {
    let paths: Vec<String> = [
        "G/Data/BasicData/Game.dat",
        "G/A.exe",
        "G/Config.exe",
        "G/Editor.exe",
        "G/GamePro.exe",
        "G/Game.exe",
        "G/Game.ico",
    ]
    .map(str::to_owned)
    .to_vec();
    let plan = import_plan(&paths).expect("a game");
    let looked: Vec<&str> = plan
        .icons
        .iter()
        .map(|source| paths[source.index].as_str())
        .collect();
    assert_eq!(
        looked,
        ["G/Game.ico", "G/Game.exe", "G/GamePro.exe", "G/A.exe"]
    );
}

/// An archive of one game whose executable is stored as `exe` is.
fn stored_game(exe: &[u8]) -> Vec<u8> {
    zip_files(&[
        ZipFile::new(b"Data/BasicData/Game.dat", b"", false),
        ZipFile::new(b"Game.exe", exe, false),
    ])
}

fn written_at(path: &std::path::Path, when: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(when))
        .expect("a time of writing");
}

#[test]
fn a_picture_is_read_out_of_an_archive_once_until_the_archive_changes() {
    let scratch = Scratch::new("record");
    let kept = ZipIcons::new(scratch.0.join("records"));
    let archive = scratch.0.join("Game.zip");
    let (old, old_icon) = program(b"old");
    let (new, new_icon) = program(b"new");
    let listed = || {
        GameDescriptor::from_zip_keeping(&archive, crate::ArchiveNames::BUILTIN, Some(&kept))
            .expect("a game")
            .icon
    };
    let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::write(&archive, stored_game(&old)).expect("an archive");
    written_at(&archive, then);
    assert_eq!(listed(), Some(old_icon.clone()));
    // Another content that looks the same from outside: the record answers, nothing is read.
    std::fs::write(&archive, stored_game(&new)).expect("an archive");
    written_at(&archive, then);
    assert_eq!(listed(), Some(old_icon));
    written_at(&archive, then + std::time::Duration::from_secs(2));
    assert_eq!(listed(), Some(new_icon));
}

#[test]
fn an_archive_without_a_picture_is_recorded_as_such() {
    let scratch = Scratch::new("none");
    let kept = ZipIcons::new(scratch.0.join("records"));
    let archive = scratch.0.join("Game.zip");
    std::fs::write(&archive, b"anything").expect("a file");
    assert_eq!(kept.of(&archive, || None), None);
    assert_eq!(kept.of(&archive, || panic!("read again")), None);
}

#[test]
fn an_entry_is_inflated_only_as_far_as_it_is_read() {
    use std::io::{Read, Seek, SeekFrom};
    // Bytes that neither repeat soon nor deflate to nothing.
    let content: Vec<u8> = (0u32..600_000)
        .map(|at| (at.wrapping_mul(2_654_435_761) >> 27) as u8)
        .collect();
    for deflated in [true, false] {
        let bytes = zip_files(&[ZipFile::new(b"a", &content, deflated)]);
        let mut source = std::io::Cursor::new(bytes);
        let entries = read_zip_directory_from(&mut source).expect("a directory");
        let mut entry = EntryReader::new(&mut source, &entries[0], 1 << 20).expect("an entry");
        for at in [0, 70_000, 10, 599_900] {
            let mut read = [0; 100];
            entry.seek(SeekFrom::Start(at)).expect("a place");
            entry.read_exact(&mut read).expect("content");
            let at = usize::try_from(at).expect("small");
            assert_eq!(read[..], content[at..at + 100], "{deflated} {at}");
        }
        assert!(EntryReader::new(&mut source, &entries[0], 100).is_none());
    }
}

#[test]
fn an_entry_cut_short_is_an_error_and_not_a_picture() {
    let (exe, _) = program(&[7; 4000]);
    let mut bytes = zip_files(&[ZipFile::new(b"Game.exe", &exe, true)]);
    // The packed data begins after the header of 30 bytes and the name.
    bytes[38..60].fill(0xff);
    let mut source = std::io::Cursor::new(bytes);
    let entries = read_zip_directory_from(&mut source).expect("a directory");
    let mut entry = EntryReader::new(&mut source, &entries[0], 1 << 20).expect("an entry");
    assert_eq!(wolf_parsers::extract_pe_icon_from(&mut entry), None);
}
