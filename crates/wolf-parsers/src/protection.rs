//! What the player does not read: data the editor's Pro protection locks.
//!
//! The recognition is by outcome, never by decoding: a file or archive the
//! free editor's own scheme does not open is refused. Nothing here reads
//! protected data, and nothing derives or stores a key.

use crate::legacy_cipher;

/// What a player is told when a game uses the Pro protection.
pub const PROTECTED_MESSAGE: &str =
    "This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support.";

/// The notice the editor writes before the indicator byte of the data files
/// of an archive: 62 bytes.
const NOTICE: &[u8] = b"Extracting data from encrypted files violates the guidelines.\0";

/// The magic that opens a per-file protected `.wolfx` file.
const WOLFX_MAGIC: &[u8] = b"WOLFX";

/// `bytes` without the notice before a data file's indicator, if it has one.
pub fn strip_notice(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(NOTICE).unwrap_or(bytes)
}

/// Whether the file called `name` whose first bytes are `head` is a
/// per-file protected `.wolfx` file: by its `"WOLFX"` magic, or by its
/// suffix when `head` is empty or too short to say.
pub fn is_wolfx(name: &str, head: &[u8]) -> bool {
    if head.starts_with(WOLFX_MAGIC) {
        return true;
    }
    head.len() < WOLFX_MAGIC.len()
        && name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("wolfx"))
}

/// Whether the bytes of a data file that can be protected (`Game.dat`,
/// `CommonEvent.dat`, `TileSetData.dat`, the databases, `MapTree*.dat`) carry
/// an indicator the free editor never writes: a non-zero one before the
/// readable magic of the 3.x format, where the 2.0x format hides its magic.
pub fn dat_is_protected(bytes: &[u8]) -> bool {
    legacy_cipher::has_foreign_indicator(strip_notice(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_the_one_players_see() {
        assert_eq!(
            PROTECTED_MESSAGE,
            "This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support."
        );
        assert_eq!(NOTICE.len(), 62);
    }

    #[test]
    fn the_notice_is_stripped_when_present_only() {
        let mut bytes = NOTICE.to_vec();
        bytes.extend_from_slice(&[0, b'W']);
        assert_eq!(strip_notice(&bytes), [0, b'W']);
        assert_eq!(strip_notice(&[0, b'W']), [0, b'W']);
        assert_eq!(strip_notice(&NOTICE[..40]), &NOTICE[..40]);
    }

    #[test]
    fn wolfx_is_recognised_by_magic_or_by_suffix() {
        assert!(is_wolfx("Font.ttf", b"WOLFX\x01\x02"));
        assert!(is_wolfx("a/b/Font.ttf.wolfx", b""));
        assert!(is_wolfx("FONT.WOLFX", b"WO"));
        // A readable head that is not the magic settles it, whatever the name.
        assert!(!is_wolfx("Font.ttf.wolfx", b"\x00\x01\x00\x00\x00"));
        assert!(!is_wolfx("Font.ttf", b""));
    }

    #[test]
    fn a_flagged_readable_data_file_is_protected_and_the_rest_is_not() {
        let mut flagged = vec![0x01, 0x57, 0x00, 0x00, 0x4F];
        flagged.extend_from_slice(&[0; 8]);
        assert!(dat_is_protected(&flagged));
        let mut with_notice = NOTICE.to_vec();
        with_notice.extend_from_slice(&flagged);
        assert!(dat_is_protected(&with_notice));
        // The plain format, and the 2.0x format whose magic is hidden.
        flagged[0] = 0;
        assert!(!dat_is_protected(&flagged));
        assert!(!dat_is_protected(&[
            0xC1, 0x10, 0x20, 0x30, 0x40, 0, 0, 0, 0, 0, 0
        ]));
        assert!(!dat_is_protected(&[]));
    }
}
