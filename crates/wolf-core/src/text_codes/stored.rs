//! Text codes as Game.exe keeps them in its saves.

use super::{
    BARE_MARKERS, DIGIT_BIAS, DIGIT_COUNT, MARKER_START, MAX_LETTER_SPACING, MAX_NATIVE_FONT,
    NATIVE_LINE_SPACING_BIAS, NATIVE_SPACING_BIAS, SIGNED_BIAS, atoi, bracketed, bracketed_arg,
    compile_at, decode_marker, marker, marker_argument, marker_tag,
};

/// The codes a save holds as markers that take a number, with their marker tags.
const STORED_MARKERS: [(&str, u8); 19] = [
    ("c", marker_tag::COLOR),
    ("sp", marker_tag::SPEED),
    ("f", marker_tag::FONT_SIZE),
    ("m", marker_tag::LINE_SIZE),
    ("-", marker_tag::LETTER_SPACING),
    ("font", marker_tag::FONT),
    ("space", marker_tag::LINE_SPACING),
    ("i", marker_tag::ICON),
    ("iS", marker_tag::ICON_S),
    ("mx", marker_tag::MOVE_X),
    ("my", marker_tag::MOVE_Y),
    ("ax", marker_tag::PEN_X),
    ("ay", marker_tag::PEN_Y),
    ("cE", marker_tag::BORDER_COLOR),
    ("wE", marker_tag::BORDER_WIDTH),
    ("cS", marker_tag::SHADOW_COLOR),
    ("isize", marker_tag::ICON_SIZE),
    ("bx", marker_tag::LINE_START),
    ("f+", marker_tag::FONT_UP),
];

/// `text` as Game.exe keeps a string in its saves. A save's text is drawn as it stands, so a
/// code left as typed would show as letters.
///
/// A marker [`encode_markers`] made with a number in three digits is written again in the
/// original's form; with `typed`, so is each typed code the original has a marker for. A code
/// without a marker, a number its marker cannot hold and every other marker stay as they are,
/// so text a game saved is returned unchanged. `short_font_size` is the v2.0x layout, which
/// writes a `\f` below 64 in one digit.
pub(crate) fn stored_markers(text: &str, typed: bool, short_font_size: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find([MARKER_START, '\\', '<']) {
        let (before, tail) = rest.split_at(index);
        out.push_str(before);
        let (marker, used) = if tail.starts_with(MARKER_START) {
            match decode_marker(tail) {
                Some((_, used)) => (
                    tail.get(..used)
                        .and_then(|old| restored_marker(old, short_font_size)),
                    used,
                ),
                None => (None, 1),
            }
        } else {
            typed
                .then(|| typed_marker(tail, short_font_size))
                .flatten()
                .map_or((None, 1), |(marker, used)| (Some(marker), used))
        };
        let (taken, after) = tail.split_at(used);
        out.push_str(marker.as_deref().unwrap_or(taken));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The original's form of `old`, a marker holding a number as [`encode_markers`] writes it;
/// `None` for any other marker.
fn restored_marker(old: &str, short_font_size: bool) -> Option<String> {
    let tag = *old.as_bytes().get(2)?;
    let payload = old.get(3..)?;
    let three = payload.len() == DIGIT_COUNT && !payload.ends_with(MARKER_START);
    if !three || matches!(tag, marker_tag::ICON | marker_tag::ICON_S) {
        return None;
    }
    stored_marker(tag, marker_argument(tag, payload)?, short_font_size)
}

/// The stored marker for the typed code at the start of `tail` (a backslash or `<`) and the
/// bytes of `tail` it takes.
fn typed_marker(tail: &str, short_font_size: bool) -> Option<(String, usize)> {
    let Some(after) = tail.strip_prefix('\\') else {
        return compile_at(tail);
    };
    if BARE_MARKERS
        .iter()
        .any(|(escape, _)| after.starts_with(escape))
    {
        return compile_at(tail);
    }
    let (name, arg, rest) = match after.strip_prefix("f+") {
        Some(bracket) if bracket.starts_with('[') => {
            let (arg, rest) = bracketed_arg(bracket)?;
            ("f+", arg, rest)
        }
        _ => bracketed(after)?,
    };
    let &(_, tag) = STORED_MARKERS.iter().find(|(code, _)| *code == name)?;
    let marker = stored_marker(tag, atoi(arg), short_font_size)?;
    Some((marker, tail.len().saturating_sub(rest.len())))
}

/// The marker a save holds for the code of `tag` with argument `n`: each code has its own
/// number of digits, bias and closing byte. `None` when the marker cannot hold `n`.
// lint-complexity: allow(reason = "flat table: one arm per compiled text-code marker tag")
fn stored_marker(tag: u8, n: i32, short_font_size: bool) -> Option<String> {
    use marker_tag as t;
    if tag == t::LETTER_SPACING {
        // One byte, which text holds only below 0x80.
        let byte = n
            .clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING)
            .saturating_add(NATIVE_SPACING_BIAS);
        let byte = u8::try_from(byte).ok().filter(u8::is_ascii)?;
        return marker(tag, char::from(byte).encode_utf8(&mut [0; 4]));
    }
    let (value, count, closed) = match tag {
        t::COLOR | t::SPEED | t::ICON_SIZE => (n, 3, true),
        t::ICON | t::ICON_S => (n, 3, false),
        t::BORDER_COLOR | t::SHADOW_COLOR => (n.checked_add(1)?, 3, true),
        t::FONT_SIZE if short_font_size && n < 64 => (n, 1, true),
        t::FONT_SIZE | t::LINE_SIZE | t::BORDER_WIDTH => (n, 2, true),
        t::FONT => (n.min(MAX_NATIVE_FONT), 1, true),
        t::MOVE_X | t::MOVE_Y | t::PEN_X | t::PEN_Y | t::LINE_START | t::FONT_UP => {
            (n.checked_add(SIGNED_BIAS)?, 2, true)
        }
        t::LINE_SPACING => (n.checked_add(NATIVE_LINE_SPACING_BIAS)?, 2, false),
        _ => return None,
    };
    let value = u32::try_from(value).ok()?;
    let mut payload = String::with_capacity(4);
    for place in (0..count).rev() {
        let shifted = value >> (6u32.saturating_mul(place));
        // The first digit holds what is left over, past 63 too.
        let digit = if place.saturating_add(1) == count {
            shifted
        } else {
            shifted & 0x3f
        };
        let byte = u8::try_from(digit.saturating_add(u32::from(DIGIT_BIAS)))
            .ok()
            .filter(u8::is_ascii)?;
        payload.push(char::from(byte));
    }
    if closed {
        payload.push(MARKER_START);
    }
    marker(tag, &payload)
}
