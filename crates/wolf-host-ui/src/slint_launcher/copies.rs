//! What the game sheet lists of a game's saves and their earlier copies, and what it says when a
//! copy was put back. The same words on every front end.

use wolf_text::tr;
use std::io;

use wolf_host::calendar::Civil;
use wolf_host::save_history::{CurrentSave, KeptSave, save_name, save_number};

use super::{SaveCopyData, SaveRowData, SavesShown};

/// The saves the sheet lists: every save the game has now (`current`) with its earlier `copies`
/// (the newest first, as the history lists them), and every file that only has copies left. The
/// numbered saves come first, then the autosave and the other files, and the system data last. A
/// restore names a copy by its place in `copies`. Dates are read on the clock `utc_offset` seconds
/// east of UTC, `now` in Unix seconds.
#[must_use]
pub fn saves_shown(
    current: &[CurrentSave],
    copies: &[KeptSave],
    utc_offset: i32,
    now: i64,
) -> SavesShown {
    let mut files: Vec<&str> = Vec::new();
    for file in current
        .iter()
        .map(|save| save.file.as_str())
        .chain(copies.iter().map(|copy| copy.file.as_str()))
    {
        if !files.iter().any(|known| known.eq_ignore_ascii_case(file)) {
            files.push(file);
        }
    }
    let rank = |file: &str| {
        let name = save_name(file);
        let group = match (save_number(file), name.as_str()) {
            (Some(_), _) => 0,
            (None, name) if name == tr::messages_autosave() => 1,
            (None, name) if name == tr::messages_system_data() => 3,
            (None, _) => 2,
        };
        (group, save_number(file).unwrap_or_default(), name)
    };
    files.sort_by_cached_key(|file| rank(file));
    let now_of = |file: &str| {
        current
            .iter()
            .find(|save| save.file.eq_ignore_ascii_case(file))
            .map(|save| save.saved_millis)
    };
    // The system data is written without the player saving: it is no save of theirs.
    let is_system = |file: &str| save_name(file) == tr::messages_system_data();
    let newest = current
        .iter()
        .filter(|save| !is_system(&save.file))
        .max_by_key(|save| save.saved_millis)
        .map(|save| save.file.as_str());
    let rows = files
        .into_iter()
        .map(|file| {
            let earlier: Vec<SaveCopyData> = copies
                .iter()
                .enumerate()
                .filter(|(_, copy)| copy.file.eq_ignore_ascii_case(file))
                .map(|(at, copy)| SaveCopyData {
                    when: when_text(copy.saved_millis, utc_offset, now),
                    at,
                })
                .collect();
            SaveRowData {
                name: save_name(file),
                when: now_of(file).map_or_else(
                    || tr::game_not_there_now().to_owned(),
                    |millis| when_text(millis, utc_offset, now),
                ),
                newest: newest.is_some_and(|newest| newest.eq_ignore_ascii_case(file)),
                copies: earlier,
            }
        })
        // The system data shows only to put a copy of it back.
        .filter(|row| row.name != tr::messages_system_data() || !row.copies.is_empty())
        .collect();
    SavesShown {
        rows,
        can_export: !current.is_empty(),
    }
}

/// "Today 02:51", "Yesterday 22:40", "26 Dec", or "26 Dec 2025" for another year.
#[must_use]
pub fn when_text(millis: u64, utc_offset: i32, now: i64) -> String {
    let months: [fn() -> &'static str; 12] = [
        tr::game_month_1,
        tr::game_month_2,
        tr::game_month_3,
        tr::game_month_4,
        tr::game_month_5,
        tr::game_month_6,
        tr::game_month_7,
        tr::game_month_8,
        tr::game_month_9,
        tr::game_month_10,
        tr::game_month_11,
        tr::game_month_12,
    ];
    let unix = i64::try_from(millis / 1000).unwrap_or(i64::MAX);
    let (then, today) = (
        Civil::from_unix(unix, utc_offset),
        Civil::from_unix(now, utc_offset),
    );
    let day = |seconds: i64| {
        seconds
            .saturating_add(i64::from(utc_offset))
            .div_euclid(86_400)
    };
    let time = format!("{:02}:{:02}", then.hour, then.minute);
    let month = usize::try_from(then.month.saturating_sub(1))
        .ok()
        .and_then(|at| months.get(at))
        .map_or("", |month| month());
    match day(now) - day(unix) {
        0 => tr::game_today_at(time),
        1 => tr::game_yesterday_at(time),
        _ if then.year == today.year => tr::game_day_month(then.day, month),
        _ => tr::game_day_month_year(then.day, month, then.year),
    }
}

/// What to tell the player after `copy` was restored, or why it was not.
///
/// # Errors
///
/// The text of a restore that failed.
pub fn restore_text(
    copy: &KeptSave,
    utc_offset: i32,
    restored: io::Result<()>,
) -> Result<String, String> {
    let name = copy.name();
    match restored {
        Ok(()) => Ok(tr::game_save_restored(name, copy.date_text(utc_offset))),
        Err(error) => Err(tr::game_restore_failed(name, error)),
    }
}

#[cfg(test)]
mod tests;
