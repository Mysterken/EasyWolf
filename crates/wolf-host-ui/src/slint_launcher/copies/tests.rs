use pretty_assertions::assert_eq;

use super::*;

/// 2026-12-28 04:00:00 UTC.
const NOW: i64 = 1_798_430_400;

fn save(file: &str, unix: i64) -> CurrentSave {
    CurrentSave {
        file: file.to_owned(),
        saved_millis: unix.unsigned_abs() * 1000,
    }
}

fn copy(file: &str, unix: i64) -> KeptSave {
    KeptSave {
        file: file.to_owned(),
        saved_millis: unix.unsigned_abs() * 1000,
        bytes: 1,
    }
}

#[test]
fn a_date_is_worded_by_how_far_back_it_is() {
    let at = |unix: i64| when_text(unix.unsigned_abs() * 1000, 0, NOW);
    assert_eq!(at(NOW - 3600), "Today 03:00");
    assert_eq!(at(NOW - 5 * 3600), "Yesterday 23:00");
    assert_eq!(at(NOW - 2 * 86_400), "26 Dec");
    assert_eq!(at(NOW - 400 * 86_400), "23 Nov 2025");
    // Nine hours east, an hour before midnight UTC is already today.
    assert_eq!(
        when_text((NOW - 5 * 3600).unsigned_abs() * 1000, 9 * 3600, NOW),
        "Today 08:00"
    );
}

#[test]
fn the_saves_are_listed_by_number_with_their_copies_and_the_newest_marked() {
    let current = [
        save("Save/SaveData10.sav", NOW - 500),
        save("Save/SaveData02.sav", NOW - 90_000),
        save("Save/AutoSave.sav", NOW - 700),
        save("Save/System.sav", NOW - 10),
    ];
    let copies = [
        copy("Save/SaveData02.sav", NOW - 100_000),
        copy("Save/SaveData03.sav", NOW - 200_000),
        copy("Save/SaveData02.sav", NOW - 300_000),
    ];
    let shown = saves_shown(&current, &copies, 0, NOW);
    let names: Vec<&str> = shown.rows.iter().map(|row| row.name.as_str()).collect();
    // The system data has no copy, so it has no row; Save 3 is gone but can be put back.
    assert_eq!(names, ["Save 2", "Save 3", "Save 10", "Autosave"]);
    let places: Vec<usize> = shown.rows[0].copies.iter().map(|copy| copy.at).collect();
    assert_eq!(places, [0, 2]);
    assert_eq!(shown.rows[1].when, "Not there now");
    let newest: Vec<bool> = shown.rows.iter().map(|row| row.newest).collect();
    assert_eq!(newest, [false, false, true, false]);
    assert!(shown.can_export);
}

#[test]
fn a_game_with_only_system_data_has_no_row_but_can_still_export() {
    let shown = saves_shown(&[save("Save/System.sav", NOW)], &[], 0, NOW);
    assert!(shown.rows.is_empty());
    assert!(shown.can_export);
    let none = saves_shown(&[], &[], 0, NOW);
    assert!(none.rows.is_empty() && !none.can_export);
    let kept = saves_shown(&[], &[copy("Save/System.sav", NOW)], 0, NOW);
    assert_eq!(kept.rows[0].name, "System data");
}
