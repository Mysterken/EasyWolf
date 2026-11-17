//! What the player does not read: data the editor's Pro protection locks.
//!
//! The recognition is by outcome, never by decoding: a file or archive the
//! free editor's own scheme does not open is refused. Nothing here reads
//! protected data, and nothing derives or stores a key. The one exception
//! is a keyless wrapped font, which [`crate::wolfx`] opens in memory.

use crate::legacy_cipher;

/// What a player is told when a game uses the Pro protection.
pub const PROTECTED_MESSAGE: &str =
    "This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.";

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

/// The font containers a wrapped (`.wolfx`) font can be.
const FONT_EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// The suffix of a protected file after the name it wraps.
const WOLFX_SUFFIX: &str = ".wolfx";

/// What a per-file protected file wraps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WolfxKind {
    /// A wrapped commercial font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`):
    /// a keyless one is unwrapped in memory ([`crate::unwrap_wolfx_font`]);
    /// any other, or one that fails to unwrap, gives way to a fallback font.
    Font,
    /// Any other protected file: the game is refused.
    Other,
}

/// Whether `name` (which may hold directories) is a wrapped font: it ends in
/// `.ttf.wolfx`, `.otf.wolfx` or `.ttc.wolfx`, in any letter case.
pub fn is_wolfx_font_name(name: &str) -> bool {
    let Some(stem) = strip_suffix_ignore_case(name, WOLFX_SUFFIX) else {
        return false;
    };
    has_font_extension(stem)
}

/// Whether `name` is a font file: a `.ttf`, `.otf` or `.ttc`, plain or
/// wrapped ([`is_wolfx_font_name`]), in any letter case.
pub fn is_font_file_name(name: &str) -> bool {
    let stem = strip_suffix_ignore_case(name, WOLFX_SUFFIX).unwrap_or(name);
    has_font_extension(stem)
}

/// The kind of protected file the file called `name` whose first bytes are
/// `head` is ([`is_wolfx`]); `None` when it is not one. A file under a font
/// name is a [`WolfxKind::Font`], by its suffix or, for a plain font name,
/// by the magic in `head`; any other protected file is [`WolfxKind::Other`].
pub fn wolfx_kind(name: &str, head: &[u8]) -> Option<WolfxKind> {
    if !is_wolfx(name, head) {
        return None;
    }
    if is_font_file_name(name) {
        Some(WolfxKind::Font)
    } else {
        Some(WolfxKind::Other)
    }
}

/// `name` without the `suffix`, when it ends with it in any letter case.
fn strip_suffix_ignore_case<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = name.len().checked_sub(suffix.len())?;
    let tail = name.as_bytes().get(cut..)?;
    if tail.eq_ignore_ascii_case(suffix.as_bytes()) {
        name.get(..cut)
    } else {
        None
    }
}

/// Whether `stem` ends in a font extension.
fn has_font_extension(stem: &str) -> bool {
    stem.rsplit_once('.').is_some_and(|(_, extension)| {
        FONT_EXTENSIONS
            .iter()
            .any(|font| extension.eq_ignore_ascii_case(font))
    })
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
            "This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support."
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
    fn a_wrapped_font_is_told_by_its_suffix_in_any_case() {
        for name in [
            "a.ttf.wolfx",
            "Fonts/B.OTF.WOLFX",
            "dir.v2/c.TtC.WolfX",
            "x/.ttf.wolfx",
        ] {
            assert!(is_wolfx_font_name(name), "{name}");
        }
        for name in [
            "a.png.wolfx",
            "a.wolfx",
            "a.ttf",
            "a.ttf.wolfx.bak",
            "a.ttfwolfx",
            "ttf.wolfx",
            "a.fon.wolfx",
            "é.wolfx",
            "",
        ] {
            assert!(!is_wolfx_font_name(name), "{name}");
        }
    }

    #[test]
    fn a_font_file_is_plain_or_wrapped() {
        for name in ["a.ttf", "A.OTF", "d/e.ttc", "a.ttf.wolfx"] {
            assert!(is_font_file_name(name), "{name}");
        }
        for name in ["a.png", "a.wolfx", "ttf", "a.ttf.png", "a.ttfx"] {
            assert!(!is_font_file_name(name), "{name}");
        }
    }

    #[test]
    fn the_kind_of_a_protected_file_is_font_or_other() {
        assert_eq!(wolfx_kind("a.ttf.wolfx", b""), Some(WolfxKind::Font));
        assert_eq!(
            wolfx_kind("a.ttf.wolfx", b"WOLFX\x01"),
            Some(WolfxKind::Font)
        );
        // A plain font name whose bytes open with the magic.
        assert_eq!(wolfx_kind("a.otf", b"WOLFX\x01"), Some(WolfxKind::Font));
        assert_eq!(wolfx_kind("a.png.wolfx", b""), Some(WolfxKind::Other));
        assert_eq!(wolfx_kind("a.png", b"WOLFX"), Some(WolfxKind::Other));
        assert_eq!(wolfx_kind("a.dat", b"WOLFX\x01"), Some(WolfxKind::Other));
        // Not protected: a readable head that is not the magic, or no mark.
        assert_eq!(wolfx_kind("a.ttf.wolfx", b"\x00\x01\x00\x00\x00"), None);
        assert_eq!(wolfx_kind("a.ttf", b"\x00\x01\x00\x00\x00"), None);
        assert_eq!(wolfx_kind("a.png", b""), None);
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
