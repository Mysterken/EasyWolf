use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use pretty_assertions::{assert_eq, assert_ne};

/// A library's private folders, removed on drop.
struct Kept(PathBuf);

impl Kept {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wolf-host-identities-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn identities(&self) -> Identities {
        Identities {
            state_dir: self.0.join("state"),
            data_dirs: ["Saves", "SavesBackup", "GameSettings", "Patches"]
                .map(|dir| self.0.join(dir))
                .to_vec(),
        }
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(relative)).ok()
    }

    /// Everything a game called `game` had kept before games were told apart.
    fn shared_files(&self) {
        self.write("Saves/game/Save/SaveData01.sav", "shared save");
        self.write("Saves/game.easywolf-history/1/SaveData01.sav", "older");
        self.write("SavesBackup/game/Save/SaveData01.sav", "backup");
        self.write("GameSettings/game.ini", "volume=3");
        self.write("Patches/game/one/patched", "patch");
    }

    fn assign(&self, games: &[(&str, &str, &str)]) -> Vec<String> {
        let entries: Vec<Entry> = games
            .iter()
            .map(|(name, base, title)| Entry {
                name: (*name).to_owned(),
                base: (*base).to_owned(),
                title: (*title).to_owned(),
                dir: Some(self.0.join("Games")),
            })
            .collect();
        self.identities().assign(&entries)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const STAR: (&str, &str, &str) = ("星の庭", "game", "星の庭");
const MOON: (&str, &str, &str) = ("月の庭", "game", "月の庭");

#[test]
fn a_game_alone_keeps_the_name_it_had() {
    let kept = Kept::new();
    kept.shared_files();
    assert_eq!(
        kept.assign(&[STAR, ("Fixture Game", "fixture-game", "Fixture")]),
        ["game", "fixture-game"]
    );
    assert_eq!(kept.identities().splits(), []);
}

#[test]
fn a_game_added_later_takes_nothing_from_the_one_that_was_there() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[STAR]), ["game"]);
    kept.shared_files();
    let both = kept.assign(&[MOON, STAR]);
    assert_eq!(both[1], "game");
    assert_ne!(both[0], "game");
    assert_eq!(
        kept.read(&format!("Saves/{}/Save/SaveData01.sav", both[0])),
        None
    );
    // Neither removing one nor the order of the scan changes the other's name.
    assert_eq!(kept.assign(&[STAR]), ["game"]);
    assert_eq!(kept.assign(&[MOON]), [both[0].clone()]);
    assert_eq!(
        kept.assign(&[STAR, MOON]),
        ["game".to_owned(), both[0].clone()]
    );
}

#[test]
fn games_that_shared_a_name_each_start_from_a_copy_and_the_shared_files_stay() {
    let kept = Kept::new();
    kept.shared_files();
    let names = kept.assign(&[STAR, MOON]);
    assert_ne!(names[0], names[1]);
    assert!(names.iter().all(|name| name.starts_with("game-")));
    for name in &names {
        for (file, text) in [
            (format!("Saves/{name}/Save/SaveData01.sav"), "shared save"),
            (
                format!("Saves/{name}.easywolf-history/1/SaveData01.sav"),
                "older",
            ),
            (format!("SavesBackup/{name}/Save/SaveData01.sav"), "backup"),
            (format!("GameSettings/{name}.ini"), "volume=3"),
            (format!("Patches/{name}/one/patched"), "patch"),
        ] {
            assert_eq!(kept.read(&file).as_deref(), Some(text), "{file}");
        }
    }
    assert_eq!(
        kept.read("Saves/game/Save/SaveData01.sav").as_deref(),
        Some("shared save")
    );
    let splits = kept.identities().splits();
    assert_eq!(splits.len(), 2);
    assert!(splits.iter().all(|(shared, _)| shared == "game"));
    // Kept until the app has stored the marks.
    assert_eq!(kept.identities().splits(), splits);
    kept.identities().splits_carried(&splits[..1]);
    assert_eq!(kept.identities().splits(), splits[1..]);
    // Decided once, and whatever the order.
    assert_eq!(
        kept.assign(&[MOON, STAR]),
        [names[1].clone(), names[0].clone()]
    );
    assert_eq!(kept.assign(&[MOON]), [names[1].clone()]);
}

#[test]
fn a_third_game_does_not_get_the_shared_files() {
    let kept = Kept::new();
    kept.shared_files();
    kept.assign(&[STAR, MOON]);
    let third = kept.assign(&[STAR, MOON, ("海の庭", "game", "海の庭")]);
    assert_ne!(third[2], "game");
    assert_eq!(
        kept.read(&format!("Saves/{}/Save/SaveData01.sav", third[2])),
        None
    );
}

#[test]
fn names_that_meet_after_being_cut_down_are_two_games() {
    let kept = Kept::new();
    let names = kept.assign(&[
        ("Game A!", "game-a", "Game A!"),
        ("game-a", "game-a", "Another"),
    ]);
    assert_ne!(names[0], names[1]);
}

#[test]
fn an_archive_and_the_folder_it_was_unpacked_into_are_one_game() {
    let kept = Kept::new();
    let zip = ("My Game.zip", "my-game", "My Game");
    let folder = ("my-game", "my-game", "My Game");
    assert_eq!(kept.assign(&[zip]), ["my-game"]);
    assert_eq!(kept.assign(&[zip, folder]), ["my-game", "my-game"]);
    assert_eq!(kept.assign(&[folder]), ["my-game"]);
}

#[test]
fn a_japanese_archive_and_its_folder_keep_the_saves() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[("庭.zip", "game", "庭")]), ["game"]);
    let both = kept.assign(&[("庭.zip", "game", "庭"), ("game", "game", "庭")]);
    assert_eq!(both, ["game", "game"]);
}

#[test]
fn an_updated_game_keeps_its_name() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[("game", "game", "庭 1.0")]), ["game"]);
    assert_eq!(kept.assign(&[("game", "game", "庭 1.1")]), ["game"]);
}

#[test]
fn another_game_in_a_folder_name_that_says_nothing_is_told_apart_after_a_removal() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[("game", "game", "星")]), ["game"]);
    kept.identities().removed("game");
    let other = kept.assign(&[("game", "game", "月")]);
    assert_ne!(other, ["game"]);
    // The first one, added again, finds its saves.
    kept.identities().removed("game");
    assert_eq!(kept.assign(&[("game", "game", "星")]), ["game"]);
    assert_eq!(kept.assign(&[("game", "game", "月")]), other);
}

#[test]
fn a_game_in_a_folder_looked_in_for_the_first_time_starts_from_a_copy() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[STAR]), ["game"]);
    kept.shared_files();
    let moved = kept.identities().assign(&[Entry {
        name: "月の庭".to_owned(),
        base: "game".to_owned(),
        title: "月の庭".to_owned(),
        dir: Some(kept.0.join("OtherGames")),
    }]);
    assert_ne!(moved[0], "game");
    let copy = format!("Saves/{}/Save/SaveData01.sav", moved[0]);
    assert_eq!(kept.read(&copy).as_deref(), Some("shared save"));
}

#[test]
fn a_registry_that_cannot_be_read_changes_nothing() {
    let kept = Kept::new();
    std::fs::create_dir_all(kept.0.join("state/game_names.txt")).unwrap();
    assert_eq!(kept.assign(&[STAR, MOON]), ["game", "game"]);
    assert_eq!(kept.identities().splits(), []);
}

const SHARED_SAVE: &str = "Saves/game/Save/SaveData01.sav";

fn save_of(kept: &Kept, name: &str) -> Option<String> {
    kept.read(&format!("Saves/{name}/Save/SaveData01.sav"))
}

/// The names [`STAR`] and [`MOON`] get when nothing goes wrong.
fn split_names() -> Vec<String> {
    let kept = Kept::new();
    kept.shared_files();
    kept.assign(&[STAR, MOON])
}

/// Every file a split game is to have, as the shared one had it.
fn assert_has_the_shared_files(kept: &Kept, name: &str) {
    for (file, text) in [
        (format!("Saves/{name}/Save/SaveData01.sav"), "shared save"),
        (
            format!("Saves/{name}.easywolf-history/1/SaveData01.sav"),
            "older",
        ),
        (format!("SavesBackup/{name}/Save/SaveData01.sav"), "backup"),
        (format!("GameSettings/{name}.ini"), "volume=3"),
        (format!("Patches/{name}/one/patched"), "patch"),
    ] {
        assert_eq!(kept.read(&file).as_deref(), Some(text), "{file}");
    }
}

#[test]
fn a_game_whose_copy_fails_stays_on_the_shared_files_until_one_succeeds() {
    let [star, moon] = <[String; 2]>::try_from(split_names()).unwrap();
    for failing in [&star, &moon] {
        let kept = Kept::new();
        kept.shared_files();
        fault::fail("copy", failing);
        // Scan after scan, the one that failed sees its saves; the other has its own.
        for _ in 0..3 {
            let names = kept.assign(&[STAR, MOON]);
            for (name, wanted) in names.iter().zip([&star, &moon]) {
                if wanted == failing {
                    assert_eq!(name, "game");
                } else {
                    assert_eq!(name, wanted);
                    assert_has_the_shared_files(&kept, name);
                }
            }
        }
        // It saves where it is, and the copy made later has that.
        kept.write(SHARED_SAVE, "newer");
        fault::clear();
        assert_eq!(kept.assign(&[STAR, MOON]), [star.clone(), moon.clone()]);
        assert_eq!(save_of(&kept, failing).as_deref(), Some("newer"));
    }
}

#[test]
fn a_copy_that_always_fails_leaves_both_games_where_they_were() {
    let kept = Kept::new();
    kept.shared_files();
    fault::fail("copy", "game-");
    for _ in 0..4 {
        assert_eq!(kept.assign(&[STAR, MOON]), ["game", "game"]);
    }
    assert_eq!(save_of(&kept, "game").as_deref(), Some("shared save"));
    assert_eq!(kept.identities().splits(), []);
    fault::clear();
}

#[test]
fn a_copy_is_owed_however_many_scans_pass_and_whether_the_game_is_there() {
    let [star, moon] = <[String; 2]>::try_from(split_names()).unwrap();
    let kept = Kept::new();
    kept.shared_files();
    fault::fail("copy", &moon);
    kept.assign(&[STAR, MOON]);
    fault::clear();
    assert_eq!(kept.assign(&[STAR]), [star]);
    assert_has_the_shared_files(&kept, &moon);
    assert_eq!(kept.assign(&[MOON]), [moon]);
}

#[test]
fn an_unwritable_registry_copies_nothing() {
    let kept = Kept::new();
    kept.shared_files();
    fault::fail("store", "game_names");
    assert_eq!(kept.assign(&[STAR, MOON]), ["game", "game"]);
    fault::clear();
    assert!(!kept.identities().holds_files(&split_names()[0]));
    assert_eq!(kept.assign(&[STAR, MOON]), split_names());
}

#[test]
fn a_game_that_found_its_name_taken_is_filled_in_later_and_keeps_what_it_saved() {
    let kept = Kept::new();
    assert_eq!(kept.assign(&[STAR]), ["game"]);
    kept.shared_files();
    let moved = [Entry {
        name: "月の庭".to_owned(),
        base: "game".to_owned(),
        title: "月の庭".to_owned(),
        dir: Some(kept.0.join("OtherGames")),
    }];
    fault::fail("copy", "game-");
    let own = kept.identities().assign(&moved)[0].clone();
    // Not the shared name: that is another game's.
    assert_ne!(own, "game");
    assert_eq!(kept.identities().assign(&moved), std::slice::from_ref(&own));
    let mine = format!("Saves/{own}/Save/SaveData01.sav");
    kept.write(&mine, "played meanwhile");
    fault::clear();
    assert_eq!(kept.identities().assign(&moved), std::slice::from_ref(&own));
    assert_eq!(kept.read(&mine).as_deref(), Some("played meanwhile"));
    assert_eq!(
        kept.read(&format!("GameSettings/{own}.ini")).as_deref(),
        Some("volume=3")
    );
    assert_eq!(save_of(&kept, "game").as_deref(), Some("shared save"));
}

/// Runs a scan that is stopped at step `steps`; `false` when it ended before that.
fn stopped_scan(kept: &Kept, steps: usize) -> bool {
    fault::stop_in(steps);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| kept.assign(&[STAR, MOON])));
    fault::clear();
    ran.is_err()
}

#[test]
fn a_scan_stopped_at_any_step_ends_the_same_after_a_restart() {
    let wanted = split_names();
    let mut steps = 0;
    loop {
        let kept = Kept::new();
        kept.shared_files();
        if !stopped_scan(&kept, steps) {
            break;
        }
        assert_eq!(save_of(&kept, "game").as_deref(), Some("shared save"));
        assert_eq!(kept.assign(&[STAR, MOON]), wanted, "stopped at {steps}");
        for name in &wanted {
            assert_has_the_shared_files(&kept, name);
        }
        assert!(!kept.identities().splits().is_empty());
        steps += 1;
    }
    assert!(steps > 20, "only {steps} steps were reached");
}

#[test]
fn what_a_stopped_scan_left_does_not_hide_a_newer_save() {
    let wanted = split_names();
    let mut steps = 0;
    loop {
        let kept = Kept::new();
        kept.shared_files();
        if !stopped_scan(&kept, steps) {
            break;
        }
        // The disk is full at the next start, and the game is played on the shared files.
        fault::fail("copy", "game-");
        let names = kept.assign(&[STAR, MOON]);
        fault::clear();
        for (name, wanted) in names.iter().zip(&wanted) {
            if name == "game" {
                kept.write(SHARED_SAVE, "newer");
                let after = kept.assign(&[STAR, MOON]);
                assert!(after.contains(wanted), "stopped at {steps}");
                assert_eq!(
                    save_of(&kept, wanted).as_deref(),
                    Some("newer"),
                    "at {steps}"
                );
                kept.write(SHARED_SAVE, "shared save");
                break;
            }
        }
        steps += 1;
    }
}

#[test]
fn an_empty_or_cut_registry_is_rebuilt_without_touching_the_games_own_files() {
    let wanted = split_names();
    let kept = Kept::new();
    kept.shared_files();
    kept.assign(&[STAR, MOON]);
    for name in &wanted {
        kept.write(&format!("Saves/{name}/Save/SaveData01.sav"), name);
    }
    let registry = kept.read("state/game_names.txt").unwrap();
    for (cut, _) in registry.char_indices().step_by(3) {
        kept.write("state/game_names.txt", &registry[..cut]);
        for games in [&[STAR, MOON][..], &[MOON]] {
            let names = kept.assign(games);
            assert_eq!(names.last(), wanted.last(), "cut at {cut}");
        }
        for name in &wanted {
            assert_eq!(
                save_of(&kept, name).as_deref(),
                Some(name.as_str()),
                "{cut}"
            );
        }
        assert_eq!(save_of(&kept, "game").as_deref(), Some("shared save"));
    }
}
