// crates/wolf-parsers/src/wolf_archive/entry_case_tests.rs
//! Looking an entry up by a name that differs in case: ASCII letters, and the letters of other
//! scripts that have a lower-case form. Synthetic tables only; no game data.

use super::*;

fn archive_of(names: &[&str]) -> WolfArchive {
    let entries = names
        .iter()
        .map(|name| WolfArchiveEntry {
            name: (*name).to_owned(),
            attributes: 0,
            data_address: 0,
            data_size: 0,
            press_data_size: None,
            huff_press_data_size: None,
            file_key: None,
        })
        .collect();
    WolfArchive {
        entries,
        data_start: 0,
        cipher: Cipher::V3 {
            key: [0; DXA_KEY_LEN],
        },
    }
}

fn found(archive: &WolfArchive, name: &str) -> Option<String> {
    archive.entry(name).map(|entry| entry.name.clone())
}

#[test]
fn an_ascii_name_is_found_in_any_case() {
    let archive = archive_of(&["MapChip/Tree.png", "Data/CommonEvent.dat"]);
    assert_eq!(
        found(&archive, "mapchip/TREE.PNG").as_deref(),
        Some("MapChip/Tree.png")
    );
    assert_eq!(found(&archive, "Data/Missing.dat"), None);
}

#[test]
fn the_ascii_match_wins_over_a_later_spelling() {
    let archive = archive_of(&["se/a.ogg", "SE/A.ogg"]);
    assert_eq!(found(&archive, "SE/a.OGG").as_deref(), Some("se/a.ogg"));
}

#[test]
fn a_name_with_other_cased_letters_is_found_in_any_case() {
    let archive = archive_of(&[
        "Picture/\u{00C9}t\u{00E9}.png",
        "Picture/\u{0416}.png",
        "Picture/\u{4E2D}.png",
    ]);
    assert_eq!(
        found(&archive, "picture/\u{00E9}T\u{00C9}.PNG").as_deref(),
        Some("Picture/\u{00C9}t\u{00E9}.png")
    );
    assert_eq!(
        found(&archive, "PICTURE/\u{0436}.png").as_deref(),
        Some("Picture/\u{0416}.png")
    );
    // A letter without case matches only itself.
    assert_eq!(
        found(&archive, "picture/\u{4E2D}.PNG").as_deref(),
        Some("Picture/\u{4E2D}.png")
    );
    assert_eq!(found(&archive, "picture/\u{4E2D}.jpg"), None);
}

#[test]
fn a_lower_case_ascii_name_finds_an_entry_in_another_script_form() {
    // The Kelvin sign lower-cases to `k`.
    let archive = archive_of(&["Data/\u{212A}ey.dat"]);
    assert_eq!(
        found(&archive, "data/key.dat").as_deref(),
        Some("Data/\u{212A}ey.dat")
    );
}
