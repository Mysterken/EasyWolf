use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use pretty_assertions::assert_eq;
use wolf_core::SaveFiles;

use super::*;
use crate::files::DiskGameFolder;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-history-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SLOT: &str = "Save/SaveData01.sav";
const DAY: u64 = 86_400;

fn write_dated(path: &Path, bytes: &[u8], unix: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(unix))
        .unwrap();
}

/// Writes `bytes` as a running game does, and waits for the copy.
fn game_writes(game: &Path, file: &str, bytes: &[u8]) -> bool {
    let folder = DiskGameFolder::new(game).keeping_history(SaveHistory::of_game_folder(game));
    folder.write(file, bytes)
}

fn contents(history: &SaveHistory) -> Vec<Vec<u8>> {
    history
        .copies()
        .iter()
        .map(|copy| {
            let folder = history.folder_of(&copy.file).unwrap();
            fs::read(copy_path(&folder, copy.saved_millis)).unwrap()
        })
        .collect()
}

#[test]
fn a_replaced_save_is_kept_and_an_unchanged_one_is_not_kept_again() {
    let temp = Temp::new();
    let game = &temp.0;
    let history = SaveHistory::of_game_folder(game);
    assert!(game_writes(game, SLOT, b"one"));
    assert_eq!(history.copies(), [], "nothing was replaced");
    assert!(game_writes(game, SLOT, b"one"));
    assert_eq!(history.copies(), [], "the same bytes lose nothing");
    assert!(game_writes(game, SLOT, b"two"));
    assert_eq!(contents(&history), [b"one".to_vec()]);
    assert_eq!(fs::read(game.join(SLOT)).unwrap(), b"two");
    // The newest copy already holds these bytes: a crash-free retry adds nothing.
    let again = Earlier {
        file: SLOT.to_owned(),
        saved_millis: 1,
        bytes: b"one".to_vec(),
    };
    assert!(!history.keep(&again).unwrap());
    assert_eq!(history.copies().len(), 1);
}

#[test]
fn the_copies_are_beside_the_save_folder_and_not_in_it() {
    let temp = Temp::new();
    let game = &temp.0;
    game_writes(game, SLOT, b"one");
    game_writes(game, SLOT, b"two");
    let listed: Vec<_> = DiskGameFolder::new(game)
        .list("Save")
        .into_iter()
        .map(|file| file.name)
        .collect();
    assert_eq!(listed, [SLOT]);
    assert_eq!(crate::saves::folder_summary(&game.join("Save")).files, 1);
    assert!(game.join("Save.easywolf-history").is_dir());
}

#[test]
fn a_tool_that_only_runs_a_game_keeps_nothing() {
    let temp = Temp::new();
    let folder = DiskGameFolder::new(&temp.0);
    folder.write(SLOT, b"one");
    folder.write(SLOT, b"two");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
}

#[test]
fn only_saves_are_kept() {
    for (file, kept) in [
        ("Save/SaveData01.sav", true),
        ("save/System.sav", true),
        ("Save/flags.txt", true),
        ("SaveData/slot1.SAV", true),
        ("quick.sav", true),
        ("Log.txt", false),
        ("Data/memo.txt", false),
        ("Save", false),
        ("../Save/a.sav", false),
        ("Save/.SaveData01.sav.ew-tmp", false),
    ] {
        assert_eq!(SaveHistory::keeps(file), kept, "{file}");
    }
}

#[test]
fn a_slot_keeps_the_last_five_copies_and_the_newest_of_three_days() {
    let temp = Temp::new();
    let history = SaveHistory::of_game_folder(&temp.0);
    let keep = |day: u64, minute: u64| {
        let earlier = Earlier {
            file: SLOT.to_owned(),
            saved_millis: (day * DAY + minute * 60) * 1000,
            bytes: format!("{day}-{minute}").into_bytes(),
        };
        history.keep(&earlier).unwrap();
    };
    keep(1, 0);
    keep(2, 0);
    keep(3, 0);
    // A game that saves by itself every minute of a fourth day.
    for minute in 0..30 {
        keep(4, minute);
    }
    let kept: Vec<String> = contents(&history)
        .into_iter()
        .map(|bytes| String::from_utf8(bytes).unwrap())
        .collect();
    assert_eq!(kept, ["4-29", "4-28", "4-27", "4-26", "4-25", "3-0", "2-0"]);
}

#[test]
fn days_begin_where_the_local_clock_says() {
    let history = SaveHistory::of_game_folder("game").at_utc_offset(9 * 3600);
    assert_eq!(history.day_of((DAY - 3600) * 1000), 1);
    assert_eq!(history.at_utc_offset(0).day_of((DAY - 3600) * 1000), 0);
}

#[test]
fn a_restore_keeps_the_current_save_and_leaves_the_system_data() {
    let temp = Temp::new();
    let game = &temp.0;
    let history = SaveHistory::of_game_folder(game);
    write_dated(&game.join(SLOT), b"yesterday", DAY);
    write_dated(&game.join("Save/System.sav"), b"system", DAY);
    game_writes(game, SLOT, b"today");
    let copy = history.copies()[0].clone();
    assert_eq!(copy.saved_millis, DAY * 1000, "when that content was saved");
    history.restore(&copy).unwrap();
    assert_eq!(fs::read(game.join(SLOT)).unwrap(), b"yesterday");
    assert_eq!(fs::read(game.join("Save/System.sav")).unwrap(), b"system");
    // The restore can be undone.
    let today = history
        .copies()
        .into_iter()
        .find(|copy| copy.saved_millis != DAY * 1000)
        .unwrap();
    history.restore(&today).unwrap();
    assert_eq!(fs::read(game.join(SLOT)).unwrap(), b"today");
}

#[test]
fn a_copy_that_cannot_be_written_never_stops_the_save() {
    let temp = Temp::new();
    let game = &temp.0;
    // A file where the folder of the copies would be.
    fs::write(game.join("Save.easywolf-history"), b"in the way").unwrap();
    assert!(game_writes(game, SLOT, b"one"));
    assert!(game_writes(game, SLOT, b"two"));
    assert_eq!(fs::read(game.join(SLOT)).unwrap(), b"two");
}

#[test]
fn a_restore_that_cannot_keep_the_current_save_changes_nothing() {
    let temp = Temp::new();
    let game = &temp.0;
    let history = SaveHistory::of_game_folder(game);
    game_writes(game, SLOT, b"old");
    game_writes(game, SLOT, b"new");
    let copy = history.copies()[0].clone();
    // The save changes again, and its copy's name is taken by a folder that cannot be a file.
    write_dated(&game.join(SLOT), b"newest", 5);
    fs::create_dir_all(
        history
            .folder_of(SLOT)
            .unwrap()
            .join(".000000000005000.bak.ew-tmp/x"),
    )
    .unwrap();
    assert!(history.restore(&copy).is_err());
    assert_eq!(fs::read(game.join(SLOT)).unwrap(), b"newest");
}

#[test]
fn a_half_written_copy_is_not_listed() {
    let temp = Temp::new();
    let game = &temp.0;
    let history = SaveHistory::of_game_folder(game);
    game_writes(game, SLOT, b"old");
    game_writes(game, SLOT, b"new");
    let folder = history.folder_of(SLOT).unwrap();
    fs::write(folder.join(".000000000009000.bak.ew-tmp"), b"ha").unwrap();
    assert_eq!(contents(&history), [b"old".to_vec()]);
}

#[test]
fn saves_kept_apart_from_the_game_have_their_copies_beside_them() {
    let temp = Temp::new();
    let saves = temp.0.join("Game.saves");
    let history = SaveHistory::of_saves_folder(&saves);
    let folder = DiskGameFolder::new(&saves).keeping_history(history.clone());
    folder.write(SLOT, b"one");
    folder.write(SLOT, b"two");
    drop(folder);
    assert_eq!(contents(&history), [b"one".to_vec()]);
    assert!(temp.0.join("Game.saves.easywolf-history").is_dir());
}

#[test]
fn saves_are_named_as_players_know_them() {
    let named = |file: &str| {
        KeptSave {
            file: file.to_owned(),
            saved_millis: 0,
            bytes: 0,
        }
        .name()
    };
    assert_eq!(named("Save/SaveData01.sav"), "Save 1");
    assert_eq!(named("Save/AutoSave.sav"), "Autosave");
    assert_eq!(named("Save/System.sav"), "System data");
    assert_eq!(named("Save/flags.txt"), "flags.txt");
    assert_eq!(named("Extra/data.sav"), "Extra/data.sav");
}
