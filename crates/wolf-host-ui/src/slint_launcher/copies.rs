//! What the saves sheet lists of a game's earlier copies, and what it says when one was put back.
//! The same words on every front end.

use std::io;

use wolf_host::save_history::KeptSave;

use super::SaveCopyData;

/// The rows of `copies`, dated on the clock `utc_offset` seconds east of UTC.
#[must_use]
pub fn copy_rows(copies: &[KeptSave], utc_offset: i32) -> Vec<SaveCopyData> {
    copies
        .iter()
        .map(|copy| SaveCopyData {
            slot: copy.slot_name(),
            when: copy.date_text(utc_offset),
        })
        .collect()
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
    let name = copy.slot_name();
    match restored {
        Ok(()) => Ok(format!(
            "{name} is back as saved {}. The save it replaced is kept as a copy.",
            copy.date_text(utc_offset)
        )),
        Err(error) => Err(format!("{name} could not be restored: {error}")),
    }
}
