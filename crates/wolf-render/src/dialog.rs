//! Message window overlay: a translucent box across the bottom of the screen,
//! word-wrapped text in the built-in font, and a "continue" marker.

use crate::color::Color;
use crate::font::{GLYPH_SIZE, draw_text};
use crate::framebuffer::FrameBuffer;

/// Gap between the box and the screen edges.
pub const DIALOG_MARGIN: u32 = 4;
/// Gap between the box border and its text.
pub const DIALOG_PADDING: u32 = 6;
/// Vertical advance per text line.
pub const LINE_HEIGHT: u32 = GLYPH_SIZE + 2;
/// The box is never shorter than this many lines.
pub const MIN_LINES: u32 = 3;

pub const DIALOG_FILL: Color = Color::rgba(16, 16, 48, 200);
pub const DIALOG_BORDER: Color = Color::rgb(230, 230, 240);
pub const DIALOG_TEXT: Color = Color::WHITE;
pub const INDICATOR_SIZE: u32 = 5;

/// Placement of the message window on a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogLayout {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The wrapped lines that fit in the box, top first.
    pub lines: Vec<String>,
}

impl DialogLayout {
    /// The box for `text` on a `screen_width` x `screen_height` screen: full
    /// width less the margins, as tall as the wrapped text (at least
    /// [`MIN_LINES`]) and at most the screen. Lines beyond that are dropped.
    /// `None` when the screen cannot fit one character.
    pub fn new(screen_width: u32, screen_height: u32, text: &str) -> Option<Self> {
        let frame = 2 * (DIALOG_MARGIN + DIALOG_PADDING);
        let columns = screen_width.checked_sub(frame)? / GLYPH_SIZE;
        let max_lines = screen_height.checked_sub(frame)? / LINE_HEIGHT;
        if columns == 0 || max_lines == 0 {
            return None;
        }
        let mut lines = wrap_text(text, columns as usize);
        lines.truncate(max_lines as usize);
        let shown = u32::try_from(lines.len())
            .unwrap_or(u32::MAX)
            .clamp(MIN_LINES.min(max_lines), max_lines);
        let height = shown * LINE_HEIGHT + 2 * DIALOG_PADDING;
        Some(Self {
            x: DIALOG_MARGIN,
            y: screen_height - DIALOG_MARGIN - height,
            width: screen_width - 2 * DIALOG_MARGIN,
            height,
            lines,
        })
    }
}

/// Splits `text` at newlines, then wraps each line to at most `columns`
/// characters, breaking at the last space that fits (which is dropped) or,
/// for longer words, mid-word. Leading spaces are kept.
pub fn wrap_text(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut rest: Vec<char> = paragraph.chars().collect();
        while rest.len() > columns {
            let space = rest[..=columns].iter().rposition(|&c| c == ' ');
            let (end, skip) = match space {
                Some(index) if index > 0 => (index, 1),
                _ => (columns, 0),
            };
            lines.push(rest[..end].iter().collect());
            rest.drain(..end + skip);
        }
        lines.push(rest.into_iter().collect());
    }
    lines
}

/// Draws the message window for `text` over `dest`, with the continue
/// marker at its bottom-right when `show_indicator` is set (hosts blink it).
pub fn render_dialog(dest: &mut FrameBuffer, text: &str, show_indicator: bool) {
    let Some(layout) = DialogLayout::new(dest.width, dest.height, text) else {
        return;
    };
    let (x, y) = (to_i32(layout.x), to_i32(layout.y));
    let (right, bottom) = (
        to_i32(layout.x + layout.width - 1),
        to_i32(layout.y + layout.height - 1),
    );
    for py in y..=bottom {
        for px in x..=right {
            let edge = px == x || px == right || py == y || py == bottom;
            dest.blend_pixel(px, py, if edge { DIALOG_BORDER } else { DIALOG_FILL });
        }
    }

    let padding = to_i32(DIALOG_PADDING);
    for (row, line) in (0..).zip(&layout.lines) {
        let line_y = y + padding + row * to_i32(LINE_HEIGHT) + 1;
        draw_text(dest, x + padding, line_y, line, DIALOG_TEXT);
    }

    if show_indicator {
        // A downward triangle: 5, 3, then 1 pixels wide.
        let size = to_i32(INDICATOR_SIZE);
        let left = right - padding - size + 1;
        let top = bottom - padding - size / 2;
        for row in 0..=size / 2 {
            for col in row..size - row {
                dest.blend_pixel(left + col, top + row, DIALOG_TEXT);
            }
        }
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn wraps_at_spaces_and_newlines() {
        assert_eq!(
            wrap_text("Hey there, I am Yuichi!", 10),
            vec!["Hey there,", "I am", "Yuichi!"]
        );
        assert_eq!(wrap_text("a\n\n  b", 10), vec!["a", "", "  b"]);
        assert_eq!(wrap_text("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        // A space just past the limit still breaks there.
        assert_eq!(wrap_text("abcd efg", 4), vec!["abcd", "efg"]);
        assert_eq!(wrap_text("", 4), vec![""]);
        assert_eq!(wrap_text("ab", 0), vec!["a", "b"]);
        // Columns count characters, not bytes.
        assert_eq!(wrap_text("→→→ é", 3), vec!["→→→", "é"]);
    }

    #[test]
    fn lays_out_at_the_bottom_of_the_screen() {
        let layout = DialogLayout::new(320, 240, "Welcome!").unwrap();
        // 3 lines minimum: 30 + 12 px tall, 4 px above the bottom edge.
        assert_eq!(
            (layout.x, layout.y, layout.width, layout.height),
            (4, 194, 312, 42)
        );
        assert_eq!(layout.lines, vec!["Welcome!"]);
        // 312 - 12 = 300 px of text: 37 columns.
        let long = "x".repeat(80);
        let layout = DialogLayout::new(320, 240, &long).unwrap();
        assert_eq!(
            layout.lines.iter().map(String::len).collect::<Vec<_>>(),
            [37, 37, 6]
        );
        // Taller text grows the box, up to the screen height.
        let layout = DialogLayout::new(320, 240, &"x\n".repeat(50)).unwrap();
        assert_eq!((layout.y, layout.height, layout.lines.len()), (4, 232, 22));
    }

    #[test]
    fn skips_screens_too_small_for_text() {
        assert_eq!(DialogLayout::new(27, 240, "x"), None);
        assert_eq!(DialogLayout::new(320, 29, "x"), None);
        // One column, one line: "xy" wraps to two lines, one of which fits.
        let tiny = DialogLayout::new(28, 30, "xy").unwrap();
        assert_eq!((tiny.width, tiny.height), (20, 22));
        assert_eq!(tiny.lines, vec!["x"]);
        let mut fb = FrameBuffer::new(10, 10);
        render_dialog(&mut fb, "x", true);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn draws_box_text_and_indicator() {
        let mut fb = FrameBuffer::new(320, 240);
        fb.clear(Color::rgb(0, 200, 0));
        render_dialog(&mut fb, "I", true);
        // Border corners, translucent fill over the green scene.
        assert_eq!(fb.get_pixel(4, 194), Some(DIALOG_BORDER));
        assert_eq!(fb.get_pixel(315, 235), Some(DIALOG_BORDER));
        let fill = fb.get_pixel(200, 215).unwrap();
        assert_eq!(fill, DIALOG_FILL.blend_over(Color::rgb(0, 200, 0)));
        // 'I' row 0 is 0x1E (columns 1..=4) at (10, 201).
        let text_row: Vec<bool> = (10..18)
            .map(|x| fb.get_pixel(x, 201) == Some(DIALOG_TEXT))
            .collect();
        assert_eq!(
            text_row,
            [false, true, true, true, true, false, false, false]
        );
        // Indicator tip, 1 px, above the bottom padding.
        let tip = (315 - 6 - 2, 235 - 6);
        assert_eq!(fb.get_pixel(tip.0, tip.1), Some(DIALOG_TEXT));
        assert_eq!(fb.get_pixel(tip.0 + 1, tip.1), Some(fill));

        let mut hidden = FrameBuffer::new(320, 240);
        hidden.clear(Color::rgb(0, 200, 0));
        render_dialog(&mut hidden, "I", false);
        assert_eq!(hidden.get_pixel(tip.0, tip.1), Some(fill));
        // Outside the box nothing changes.
        assert_eq!(hidden.get_pixel(160, 100), Some(Color::rgb(0, 200, 0)));
    }
}
