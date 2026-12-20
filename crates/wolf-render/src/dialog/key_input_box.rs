//! The text entry and key input windows: the preedit, the entry colors and the entry line.

use super::*;

/// Text the input method is composing for the keyboard input box, not yet committed: shown at
/// the cursor with an underline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Preedit<'a> {
    /// The text being composed, drawn inline at the cursor.
    pub text: &'a str,
    /// The input method's caret or selection (the clause being converted), as byte offsets into
    /// `text`: a selection is underlined twice as thick, and the bar stands at its start.
    pub selected: Option<(usize, usize)>,
}

/// The keyboard input box the desktop host shows for command 122's
/// keyboard input (source 3): a two-line window where the message window
/// sits, `hint` above the typed `text`, and a bar cursor before the
/// `cursor`-th character when `show_cursor`. The `preedit` text the input
/// method is composing goes in at the cursor, underlined (its selected part
/// twice as thick), and the bar moves to the start of that selection (the
/// input method's caret), or to the end of the composition. A text wider than the box scrolls to keep
/// the cursor in view. It is drawn like the other windows (`skin`).
///
/// Game.exe's own code draws no such box (it keeps the text in system
/// string 68, for the game to show); this is the host's.
#[allow(clippy::too_many_arguments)]
pub fn render_text_entry(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    hint: &str,
    text: &str,
    cursor: usize,
    preedit: Preedit<'_>,
    show_cursor: bool,
    skin: &WindowSkin,
    scale: u32,
) {
    let (margin, padding) = (DIALOG_MARGIN * scale.max(1), DIALOG_PADDING * scale.max(1));
    let frame = 2 * (margin + padding);
    let Some(avail) = dest.width.checked_sub(frame) else {
        return;
    };
    let (cell, line) = (
        base_text_size_px(fonts, scale),
        line_height_px(fonts, scale),
    );
    let height = 2 * line + 2 * padding;
    if avail < 2 * cell || dest.height < height + 2 * margin {
        return;
    }
    let (x, y) = (to_i32(margin), to_i32(dest.height - margin - height));
    draw_window(dest, skin, (x, y), (dest.width - 2 * margin, height), scale);
    let (padding, size) = (to_i32(padding), to_i32(cell));
    let hint = fit_width(fonts, hint, avail, size);
    fonts.draw_text(
        dest,
        (x + padding, y + padding + 1),
        &hint,
        size,
        DIALOG_TEXT,
    );
    let line_y = y + padding + to_i32(line) + 1;
    let line = EntryLine {
        origin: (x + padding, line_y),
        avail,
        size,
        slot: 0,
        colors: EntryColors {
            text: DIALOG_TEXT,
            ime_bg: None,
            underline: DIALOG_TEXT,
            cursor: DIALOG_TEXT,
        },
    };
    draw_entry_line(dest, fonts, &line, (text, cursor), preedit, show_cursor);
}

/// The caret's width in pixels.
const CARET_WIDTH: i32 = 2;

/// The colors a typed line is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryColors {
    /// The typed and composed characters.
    pub text: Color,
    /// A fill behind the composition, when the game defines one.
    pub ime_bg: Option<Color>,
    /// The composition's underline.
    pub underline: Color,
    /// The caret.
    pub cursor: Color,
}

/// Where and how wide a typed line goes, and in what.
pub(super) struct EntryLine {
    /// Top-left of the text.
    pub(super) origin: (i32, i32),
    /// The width the text may take, in pixels.
    pub(super) avail: u32,
    /// The glyph size, in pixels.
    pub(super) size: i32,
    /// The font slot the line is measured and drawn in.
    pub(super) slot: usize,
    pub(super) colors: EntryColors,
}

/// The typed text of a keyboard input as Game.exe draws it for command 122 source 3
/// (`DrawKeyInputString`): no window, the text starting at (`x`, `y`) in logical pixels
/// (times `scale`), in the game's base font size, running to the right edge of `dest`.
/// `text` has the caret before its `cursor`-th character when `show_cursor`; `preedit` is
/// the input method's composition, underlined at the cursor.
#[allow(clippy::too_many_arguments)]
pub fn render_key_input_at(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    at: (i32, i32),
    text: &str,
    cursor: usize,
    preedit: Preedit<'_>,
    show_cursor: bool,
    colors: EntryColors,
    scale: u32,
) {
    let scale = to_i32(scale.max(1));
    let origin = (at.0.saturating_mul(scale), at.1.saturating_mul(scale));
    let Some(avail) = u32::try_from(to_i32(dest.width).saturating_sub(origin.0))
        .ok()
        .filter(|&avail| avail > 0)
    else {
        return;
    };
    let line = EntryLine {
        origin,
        avail,
        size: to_i32(base_text_size_px(fonts, scale.unsigned_abs())),
        slot: fonts.default_ui_slot(),
        colors,
    };
    draw_entry_line(dest, fonts, &line, (text, cursor), preedit, show_cursor);
}

/// Draws one typed line with its composition, underline and caret, scrolled to keep the
/// caret in view. The caret is 2 pixels wide and one glyph cell tall, as `DrawKeyInputString`
/// draws it.
pub(super) fn draw_entry_line(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    line: &EntryLine,
    (text, cursor): (&str, usize),
    preedit: Preedit<'_>,
    show_cursor: bool,
) {
    let EntryLine {
        origin: (left, line_y),
        avail,
        size,
        slot,
        colors,
    } = *line;
    // The composition sits at the cursor, among the typed characters.
    let mut chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let composing: Vec<char> = preedit.text.chars().filter(|c| !c.is_control()).collect();
    chars.splice(cursor..cursor, composing.iter().copied());
    let composed = cursor..cursor + composing.len();
    // The selection in characters of the composition, then of the whole text.
    let selected = preedit.selected.and_then(|(from, to)| {
        let count = |end: usize| preedit.text.get(..end).map(|head| head.chars().count());
        let (from, to) = (count(from.min(to))?, count(from.max(to))?);
        let (from, to) = (from.min(composing.len()), to.min(composing.len()));
        Some(cursor + from..cursor + to)
    });
    // The bar stands where the next committed character would go.
    let bar = match (&selected, composing.is_empty()) {
        (Some(selected), _) => selected.start,
        (None, true) => cursor,
        (None, false) => composed.end,
    };
    // The text scrolls to keep a pixel for the cursor at its end.
    let width_of = |chars: &[char]| {
        chars
            .iter()
            .map(|&c| advance_px(fonts, slot, c, size))
            .fold(0u32, u32::saturating_add)
    };
    let first = (0..=bar)
        .find(|&first| width_of(&chars[first..bar]) < avail)
        .unwrap_or(bar);
    let rest: String = chars[first..].iter().collect();
    let shown = fit_width_in(fonts, slot, &rest, avail, size);
    if let (Some(bg), true) = (colors.ime_bg, !composing.is_empty()) {
        let start = left + to_i32(width_of(&chars[first..composed.start.max(first)]));
        let end = (left + to_i32(width_of(&chars[first..composed.end.max(first)])))
            .min(left + to_i32(avail));
        for py in line_y..line_y + size {
            for px in start..end {
                dest.blend_pixel(px, py, bg);
            }
        }
    }
    fonts.draw_text_in_slot(dest, (left, line_y), slot, &shown, size, colors.text);
    let right = left + to_i32(avail);
    let underline = |dest: &mut FrameBuffer, span: &std::ops::Range<usize>, rows: i32| {
        let (from, to) = (span.start.max(first), span.end.max(first));
        let start = left + to_i32(width_of(&chars[first..from]));
        let end = (left + to_i32(width_of(&chars[first..to]))).min(right);
        for row in 0..rows {
            for px in start..end {
                dest.blend_pixel(px, line_y + size + row, colors.underline);
            }
        }
    };
    if !composing.is_empty() {
        underline(dest, &composed, 1);
    }
    // An empty selection is only the input method's caret.
    if let Some(selected) = selected.as_ref().filter(|selected| !selected.is_empty()) {
        underline(dest, selected, 2);
    }
    if show_cursor {
        let cursor_x = left + to_i32(width_of(&chars[first..bar.max(first)]));
        for row in 0..size {
            for column in 0..CARET_WIDTH {
                dest.blend_pixel(cursor_x + column, line_y + row, colors.cursor);
            }
        }
    }
}
