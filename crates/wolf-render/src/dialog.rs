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
    draw_box(dest, x, y, layout.width, layout.height);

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

/// Width of the cursor column left of each choice.
pub const CHOICE_CURSOR_WIDTH: u32 = 10;
/// Gap between the choice window and the message window below it.
pub const CHOICE_GAP: u32 = 2;
pub const CHOICE_HIGHLIGHT: Color = Color::rgba(255, 255, 255, 56);

/// Placement of the choice window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceLayout {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Index of the first option shown (the list scrolls to keep the cursor
    /// visible when the options do not all fit).
    pub first: usize,
    /// Options shown, truncated to the window width.
    pub rows: Vec<String>,
}

impl ChoiceLayout {
    /// A right-aligned window as wide as the longest option, standing on
    /// `bottom` (the screen's bottom margin, or the top of the message
    /// window), and at most as tall as the space above it. `None` when not
    /// even one row fits.
    pub fn new(screen_width: u32, bottom: u32, options: &[String], cursor: usize) -> Option<Self> {
        let frame = 2 * DIALOG_PADDING + CHOICE_CURSOR_WIDTH;
        let max_width = screen_width.checked_sub(2 * DIALOG_MARGIN)?;
        let max_columns = max_width.checked_sub(frame)? / GLYPH_SIZE;
        let max_rows = bottom.checked_sub(DIALOG_MARGIN + 2 * DIALOG_PADDING)? / LINE_HEIGHT;
        if max_columns == 0 || max_rows == 0 || options.is_empty() {
            return None;
        }
        let longest = options.iter().map(|o| o.chars().count()).max().unwrap_or(0);
        let columns = u32::try_from(longest)
            .unwrap_or(u32::MAX)
            .clamp(1, max_columns);
        let shown = u32::try_from(options.len())
            .unwrap_or(u32::MAX)
            .min(max_rows);
        let first = cursor.saturating_sub(shown as usize - 1);
        let rows = options
            .iter()
            .skip(first)
            .take(shown as usize)
            .map(|o| o.chars().take(columns as usize).collect())
            .collect();
        let (width, height) = (
            columns * GLYPH_SIZE + frame,
            shown * LINE_HEIGHT + 2 * DIALOG_PADDING,
        );
        Some(Self {
            x: screen_width - DIALOG_MARGIN - width,
            y: bottom - height,
            width,
            height,
            first,
            rows,
        })
    }
}

/// Draws the choice window over `dest`: above the message window for
/// `message` if one is shown, else at the bottom of the screen. The row at
/// `cursor` is highlighted and marked with a right-pointing triangle.
pub fn render_choices(
    dest: &mut FrameBuffer,
    options: &[String],
    cursor: usize,
    message: Option<&str>,
) {
    let bottom = match message.and_then(|text| DialogLayout::new(dest.width, dest.height, text)) {
        Some(below) => below.y.saturating_sub(CHOICE_GAP),
        None => dest.height.saturating_sub(DIALOG_MARGIN),
    };
    let Some(layout) = ChoiceLayout::new(dest.width, bottom, options, cursor) else {
        return;
    };
    let (x, y) = (to_i32(layout.x), to_i32(layout.y));
    draw_box(dest, x, y, layout.width, layout.height);
    let padding = to_i32(DIALOG_PADDING);
    let text_x = x + padding + to_i32(CHOICE_CURSOR_WIDTH);
    for (row, (index, line)) in (0..).zip((layout.first..).zip(&layout.rows)) {
        let row_y = y + padding + row * to_i32(LINE_HEIGHT);
        if index == cursor {
            let right = x + to_i32(layout.width) - 2;
            for py in row_y..row_y + to_i32(LINE_HEIGHT) {
                for px in x + 2..right {
                    dest.blend_pixel(px, py, CHOICE_HIGHLIGHT);
                }
            }
            // A right-pointing triangle: columns 5, 3 and 1 pixels tall.
            let center = row_y + to_i32(LINE_HEIGHT) / 2;
            for col in 0..3 {
                let half = 2 - col;
                for py in center - half..=center + half {
                    dest.blend_pixel(x + padding + col, py, DIALOG_TEXT);
                }
            }
        }
        draw_text(dest, text_x, row_y + 1, line, DIALOG_TEXT);
    }
}

/// A filled, bordered box.
/// The keyboard input box the desktop host shows for command 122's
/// keyboard input (source 3): a two-line window where the message window
/// sits, `hint` above the typed `text`, and a bar cursor before the
/// `cursor`-th character when `show_cursor`. A text wider than the box
/// scrolls to keep the cursor in view.
///
/// Game.exe's own code draws no such box (it keeps the text in system
/// string 68, for the game to show); this is the host's.
pub fn render_text_entry(
    dest: &mut FrameBuffer,
    hint: &str,
    text: &str,
    cursor: usize,
    show_cursor: bool,
) {
    let frame = 2 * (DIALOG_MARGIN + DIALOG_PADDING);
    let Some(columns) = dest
        .width
        .checked_sub(frame)
        .map(|w| (w / GLYPH_SIZE) as usize)
    else {
        return;
    };
    let height = 2 * LINE_HEIGHT + 2 * DIALOG_PADDING;
    if columns < 2 || dest.height < height + 2 * DIALOG_MARGIN {
        return;
    }
    let (x, y) = (
        to_i32(DIALOG_MARGIN),
        to_i32(dest.height - DIALOG_MARGIN - height),
    );
    draw_box(dest, x, y, dest.width - 2 * DIALOG_MARGIN, height);
    let padding = to_i32(DIALOG_PADDING);
    let hint: String = hint.chars().take(columns).collect();
    draw_text(dest, x + padding, y + padding + 1, &hint, DIALOG_TEXT);
    // One column stays free for the cursor at the end.
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let first = (cursor + 1).saturating_sub(columns);
    let shown: String = chars.iter().skip(first).take(columns).collect();
    let line_y = y + padding + to_i32(LINE_HEIGHT) + 1;
    draw_text(dest, x + padding, line_y, &shown, DIALOG_TEXT);
    if show_cursor {
        let column = i32::try_from(cursor - first).unwrap_or(0);
        let cursor_x = x + padding + column * to_i32(GLYPH_SIZE);
        for row in -1..to_i32(GLYPH_SIZE) + 1 {
            dest.blend_pixel(cursor_x, line_y + row, DIALOG_TEXT);
        }
    }
}

fn draw_box(dest: &mut FrameBuffer, x: i32, y: i32, width: u32, height: u32) {
    let (right, bottom) = (x + to_i32(width) - 1, y + to_i32(height) - 1);
    for py in y..=bottom {
        for px in x..=right {
            let edge = px == x || px == right || py == y || py == bottom;
            dest.blend_pixel(px, py, if edge { DIALOG_BORDER } else { DIALOG_FILL });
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

    fn options(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn choices_stand_on_the_message_window() {
        // "Welcome!" fills y 194..236; the choices end 2 px above it.
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let layout = ChoiceLayout::new(320, 192, &innkeeper, 0).unwrap();
        // 13 columns + padding + cursor column: 126 x 32, right-aligned.
        assert_eq!(
            (layout.x, layout.y, layout.width, layout.height),
            (190, 160, 126, 32)
        );
        assert_eq!((layout.first, layout.rows), (0, innkeeper.clone()));
        assert_eq!(ChoiceLayout::new(320, 236, &innkeeper, 1).unwrap().y, 204);
    }

    #[test]
    fn choices_scroll_and_truncate() {
        let seven = options(&["a", "b", "c", "d", "e", "f", "g"]);
        // Room for 3 rows: the cursor's row is the last one shown.
        let layout = ChoiceLayout::new(320, 50, &seven, 5).unwrap();
        assert_eq!((layout.first, layout.rows), (3, options(&["d", "e", "f"])));
        assert_eq!(ChoiceLayout::new(320, 50, &seven, 0).unwrap().first, 0);
        let long = vec!["x".repeat(100)];
        let layout = ChoiceLayout::new(320, 236, &long, 0).unwrap();
        assert_eq!((layout.x, layout.width, layout.rows[0].len()), (6, 310, 36));
        assert_eq!(ChoiceLayout::new(320, 20, &seven, 0), None);
        assert_eq!(ChoiceLayout::new(320, 236, &[], 0), None);
        assert_eq!(ChoiceLayout::new(20, 236, &seven, 0), None);
    }

    #[test]
    fn draws_choices_with_the_cursor_row_marked() {
        let mut fb = FrameBuffer::new(320, 240);
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        render_choices(&mut fb, &innkeeper, 0, Some("Welcome!"));
        let fill = DIALOG_FILL.blend_over(Color::BLACK);
        let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
        assert_eq!(fb.get_pixel(190, 160), Some(DIALOG_BORDER));
        assert_eq!(fb.get_pixel(315, 191), Some(DIALOG_BORDER));
        // Row 0 (y 166..176) is highlighted, row 1 is not.
        assert_eq!(fb.get_pixel(193, 167), Some(highlight));
        assert_eq!(fb.get_pixel(193, 177), Some(fill));
        // The cursor: a 5 px column at x 196 narrowing to 1 px at x 198.
        for (x, y) in [(196, 169), (196, 173), (198, 171)] {
            assert_eq!(fb.get_pixel(x, y), Some(DIALOG_TEXT), "({x}, {y})");
        }
        assert_eq!(fb.get_pixel(198, 170), Some(highlight));
        // 'F' row 0 is 0x7F: columns 0..=6 from x 206 on y 167.
        assert_eq!(fb.get_pixel(206, 167), Some(DIALOG_TEXT));
        // Without a message the window sits at the bottom.
        let mut fb = FrameBuffer::new(320, 240);
        render_choices(&mut fb, &innkeeper, 1, None);
        assert_eq!(fb.get_pixel(190, 204), Some(DIALOG_BORDER));
        // Nothing to show: nothing drawn.
        let mut fb = FrameBuffer::new(320, 240);
        render_choices(&mut fb, &[], 0, None);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn text_entry_box_shows_the_text_and_scrolls_to_the_cursor() {
        let mut fb = FrameBuffer::new(120, 80);
        render_text_entry(&mut fb, "Enter: OK", "abc", 3, true);
        let height = 2 * LINE_HEIGHT + 2 * DIALOG_PADDING;
        let top = 80 - DIALOG_MARGIN - height;
        // The box sits at the bottom, over the margin's width.
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top), Some(DIALOG_BORDER));
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top - 1), Some(Color::BLACK));
        // The cursor bar after the third character.
        let cursor_x = DIALOG_MARGIN + DIALOG_PADDING + 3 * GLYPH_SIZE;
        let line_y = top + DIALOG_PADDING + LINE_HEIGHT + 1;
        assert_eq!(fb.get_pixel(cursor_x, line_y + 2), Some(DIALOG_TEXT));
        // A long text scrolls: the cursor stays inside the box.
        let mut long = FrameBuffer::new(120, 80);
        let text = "x".repeat(40);
        render_text_entry(&mut long, "", &text, 40, true);
        let columns = (120 - 2 * (DIALOG_MARGIN + DIALOG_PADDING)) / GLYPH_SIZE;
        let last_x = DIALOG_MARGIN + DIALOG_PADDING + (columns - 1) * GLYPH_SIZE;
        assert_eq!(long.get_pixel(last_x, line_y + 2), Some(DIALOG_TEXT));
    }
}
