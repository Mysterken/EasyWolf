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
    assert_eq!(kept.identities().take_splits(), []);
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
    let splits = kept.identities().take_splits();
    assert_eq!(splits.len(), 2);
    assert!(splits.iter().all(|(shared, _)| shared == "game"));
    assert_eq!(kept.identities().take_splits(), []);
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
    assert_eq!(kept.identities().take_splits(), []);
}
