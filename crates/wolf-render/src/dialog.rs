//! Message window overlay: a box across the bottom of the screen, the
//! message word-wrapped in the built-in font with its icons, and a
//! "continue" marker; the choice window above it.
//!
//! Game.exe draws its choice window from `SysDataBase` type 10 "Window
//! Images": Data 1 "Choice Window" cut into 3 x 3 and
//! stretched, Data 2 "Choice Cursor" the same way over the
//! selected row (its V-Div frames stacked). The
//! cursor pulses (every frame): a phase steps by 3 modulo 140
//! and the cursor's opacity is `|phase - 70| + 185`; a counter steps modulo
//! 5 x frames and picks frame `counter / 5`. System variable 22 "Choice
//! Cursor Blend Mode" draws it added. The message window here
//! uses the choice window's image too (Game.exe's own message box drawing
//! is not confirmed). Without the images (synthetic games, tests) the windows
//! are a black and a white 1-pixel frame around a translucent blue, the
//! colors of the Sample Game's `WindowBase.png`.

use std::collections::HashMap;

use wolf_core::picture::BlendMode;
use wolf_core::text_codes::{ExpandedText, LayoutCode, TextLine, TextSpan};

use crate::color::Color;
use crate::font::{GLYPH_SIZE, draw_char, draw_text};
use crate::framebuffer::FrameBuffer;
use crate::picture::{draw_window_image, icon_size};
use crate::text_layout::{DEFAULT_ICON_SIZE, DEFAULT_LINE_SPACING, TextLayout, layout_with_icons};
use crate::texture::{Rect, Texture};

/// Gap between the box and the screen edges.
pub const DIALOG_MARGIN: u32 = 4;
/// Gap between the box border and its text.
pub const DIALOG_PADDING: u32 = 6;
/// Vertical advance per text line.
pub const LINE_HEIGHT: u32 = GLYPH_SIZE + 2;
/// The box is never shorter than this many lines.
pub const MIN_LINES: u32 = 3;

/// Outer frame of a window drawn without its image: `WindowBase.png`'s
/// outer pixel.
pub const WINDOW_OUTER: Color = Color::rgba(4, 4, 4, 255);
/// Inner frame of a window drawn without its image.
pub const WINDOW_INNER: Color = Color::rgba(234, 234, 234, 255);
/// Inside of a window drawn without its image: a translucent blue within
/// `WindowBase.png`'s middle gradient (`(0, 0, 0..=129, 204)`).
pub const WINDOW_FILL: Color = Color::rgba(0, 0, 36, 204);
pub const DIALOG_TEXT: Color = Color::WHITE;
pub const INDICATOR_SIZE: u32 = 5;

/// The images of `SysDataBase` type 10 "Window Images" the windows are drawn
/// with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowSkin {
    /// Data 1 "Choice Window" (`SystemFile/WindowBase.png`).
    pub window: Option<Texture>,
    /// Data 2 "Choice Cursor" (`SystemFile/CursorBase.png`), its frames
    /// stacked.
    pub cursor: Option<Texture>,
    /// Data 2's "Vertical Divisions", at least 1.
    pub cursor_frames: u32,
}

/// What the message and choice windows are drawn with.
#[derive(Debug, Clone, Copy)]
pub struct WindowStyle<'a> {
    pub skin: &'a WindowSkin,
    /// Icon images by icon number (`\i[n]`).
    pub icons: &'a HashMap<u32, Texture>,
}

/// The choice cursor's pulse and frame animation, stepped every frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CursorPulse {
    /// `0..140`.
    phase: u32,
    /// `0..5 x frames`.
    counter: u32,
}

/// Phase steps per frame of [`CursorPulse`], and its period.
const PULSE_STEP: u32 = 3;
const PULSE_PERIOD: u32 = 140;
/// Frames each cursor frame is shown.
const FRAME_TICKS: u32 = 5;

impl CursorPulse {
    /// One frame for a cursor image of `frames` frames.
    pub fn step(&mut self, frames: u32) {
        self.phase = (self.phase + PULSE_STEP) % PULSE_PERIOD;
        self.counter = (self.counter + 1) % (FRAME_TICKS * frames.max(1));
    }

    /// The cursor's opacity: `|phase - 70| + 185`, `185..=255`.
    pub fn opacity(&self) -> u8 {
        let distance = self.phase.abs_diff(PULSE_PERIOD / 2);
        u8::try_from(distance + 185).unwrap_or(u8::MAX)
    }

    /// The cursor frame shown, `0..frames`.
    pub fn frame(&self, frames: u32) -> u32 {
        (self.counter / FRAME_TICKS).min(frames.max(1) - 1)
    }
}

/// How the choice cursor is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorLook {
    pub opacity: u8,
    /// Frame of the cursor image.
    pub frame: u32,
    /// System variable 22 "Choice Cursor Blend Mode" is 1: added.
    pub additive: bool,
}

impl Default for CursorLook {
    fn default() -> Self {
        Self {
            opacity: u8::MAX,
            frame: 0,
            additive: false,
        }
    }
}

/// Placement of the message window on a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogLayout {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The wrapped lines that fit in the box, top first, without their
    /// icons.
    pub lines: Vec<String>,
    /// The wrapped lines placed, relative to the top-left of the text: one
    /// pixel below the padding.
    pub text: TextLayout,
}

impl DialogLayout {
    /// The box for `text` on a `screen_width` x `screen_height` screen: full
    /// width less the margins, as tall as the wrapped text (at least
    /// [`MIN_LINES`] lines) and at most the screen. Lines beyond that are
    /// dropped. Icons take their image's width and raise their line to
    /// their height (`icon_size`, see [`layout_with_icons`]); other layout
    /// codes are not applied. `None` when the screen cannot fit one
    /// character.
    pub fn new(
        screen_width: u32,
        screen_height: u32,
        text: &ExpandedText,
        icon_size: impl Fn(u32) -> Option<(u32, u32)>,
    ) -> Option<Self> {
        let frame = 2 * (DIALOG_MARGIN + DIALOG_PADDING);
        let text_width = screen_width.checked_sub(frame)?;
        let max_lines = screen_height.checked_sub(frame)? / LINE_HEIGHT;
        if text_width < GLYPH_SIZE || max_lines == 0 {
            return None;
        }
        let mut lines = wrap_lines(text, text_width, &icon_size);
        // Every line is at least one line height tall.
        lines.truncate(max_lines as usize);
        let max_height = max_lines * LINE_HEIGHT;
        let (laid_out, content) = loop {
            let laid_out = layout_with_icons(
                &ExpandedText {
                    lines: lines.clone(),
                },
                &icon_size,
            );
            let content = laid_out.height + DEFAULT_LINE_SPACING.unsigned_abs();
            if content <= max_height || lines.len() <= 1 {
                break (laid_out, content);
            }
            lines.pop();
        };
        let height =
            content.clamp(MIN_LINES.min(max_lines) * LINE_HEIGHT, max_height) + 2 * DIALOG_PADDING;
        Some(Self {
            x: DIALOG_MARGIN,
            y: screen_height - DIALOG_MARGIN - height,
            width: screen_width - 2 * DIALOG_MARGIN,
            height,
            lines: lines.into_iter().map(|line| line.text).collect(),
            text: laid_out,
        })
    }

    /// The box for plain `text`, without icons.
    pub fn plain(screen_width: u32, screen_height: u32, text: &str) -> Option<Self> {
        let lines = text
            .split('\n')
            .map(|line| TextLine::plain(line, Default::default()))
            .collect();
        Self::new(screen_width, screen_height, &ExpandedText { lines }, |_| {
            None
        })
    }
}

/// A piece of a line being wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Char(char),
    /// An icon with an image, and its width.
    Icon(u32, u32),
    /// `\isize`, no width.
    IconSize(i32),
}

impl Piece {
    fn width(self) -> u32 {
        match self {
            Self::Char(_) => GLYPH_SIZE,
            Self::Icon(_, width) => width,
            Self::IconSize(_) => 0,
        }
    }
}

/// The lines of `text` wrapped to `width` pixels as [`wrap_text`] wraps
/// characters, icons as wide as their image (`\isize` applied), left
/// aligned. Icons without an image and layout codes other than `\isize`
/// are left out.
fn wrap_lines(
    text: &ExpandedText,
    width: u32,
    icon_size: &impl Fn(u32) -> Option<(u32, u32)>,
) -> Vec<TextLine> {
    let mut percent = DEFAULT_ICON_SIZE;
    let mut lines = Vec::new();
    for line in &text.lines {
        let mut pieces = Vec::new();
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => pieces.extend(text.chars().map(Piece::Char)),
                &TextSpan::Icon(id) => {
                    if let Some((w, _)) = icon_size(id) {
                        let scaled = i64::from(w) * i64::from(percent.max(0)) / 100;
                        pieces.push(Piece::Icon(id, u32::try_from(scaled).unwrap_or(0)));
                    }
                }
                &TextSpan::Code(LayoutCode::IconSize(size)) => {
                    percent = size;
                    pieces.push(Piece::IconSize(size));
                }
                TextSpan::Code(_) => {}
            }
        }
        for row in wrap_pieces(pieces, width) {
            lines.push(text_line(&row));
        }
    }
    lines
}

/// `pieces` broken into rows of at most `width` pixels: at the last space
/// that fits (or the one just past the end; it is dropped), else after the
/// last piece that fits (at least one).
fn wrap_pieces(mut rest: Vec<Piece>, width: u32) -> Vec<Vec<Piece>> {
    let mut rows = Vec::new();
    loop {
        let mut used = 0u32;
        let fits = rest
            .iter()
            .take_while(|piece| {
                used = used.saturating_add(piece.width());
                used <= width
            })
            .count();
        if fits == rest.len() {
            rows.push(rest);
            return rows;
        }
        let space = rest[..=fits]
            .iter()
            .rposition(|&piece| piece == Piece::Char(' '));
        let (end, skip) = match space {
            Some(index) if index > 0 => (index, 1),
            _ => (fits.max(1), 0),
        };
        rows.push(rest[..end].to_vec());
        rest.drain(..end + skip);
    }
}

/// The text line of a wrapped row.
fn text_line(row: &[Piece]) -> TextLine {
    let mut line = TextLine::default();
    for &piece in row {
        match piece {
            Piece::Char(c) => {
                line.text.push(c);
                match line.spans.last_mut() {
                    Some(TextSpan::Text(text)) => text.push(c),
                    _ => line.spans.push(TextSpan::Text(c.to_string())),
                }
            }
            Piece::Icon(id, _) => line.spans.push(TextSpan::Icon(id)),
            Piece::IconSize(size) => line.spans.push(TextSpan::Code(LayoutCode::IconSize(size))),
        }
    }
    line
}

/// Splits `text` at newlines, then wraps each line to at most `columns`
/// characters, breaking at the last space that fits (which is dropped) or,
/// for longer words, mid-word. Leading spaces are kept.
pub fn wrap_text(text: &str, columns: usize) -> Vec<String> {
    let width = u32::try_from(columns.max(1))
        .unwrap_or(u32::MAX)
        .saturating_mul(GLYPH_SIZE);
    text.split('\n')
        .flat_map(|line| wrap_pieces(line.chars().map(Piece::Char).collect(), width))
        .map(|row| text_line(&row).text)
        .collect()
}

/// Draws the message window for `text` over `dest`, with the continue
/// marker at its bottom-right when `show_indicator` is set (hosts blink it).
pub fn render_dialog(
    dest: &mut FrameBuffer,
    text: &ExpandedText,
    show_indicator: bool,
    style: WindowStyle<'_>,
) {
    let icons = style.icons;
    let Some(layout) = DialogLayout::new(dest.width, dest.height, text, |id| icon_size(icons, id))
    else {
        return;
    };
    let (x, y) = (to_i32(layout.x), to_i32(layout.y));
    let (right, bottom) = (
        to_i32(layout.x + layout.width - 1),
        to_i32(layout.y + layout.height - 1),
    );
    draw_window(dest, style.skin, (x, y), (layout.width, layout.height));

    let padding = to_i32(DIALOG_PADDING);
    let (text_x, text_y) = (x + padding, y + padding + 1);
    for icon in &layout.text.icons {
        if let Some(texture) = icons.get(&icon.id) {
            let (left, top) = (text_x + icon.x, text_y + icon.y);
            texture.blit_rect_stretched(
                dest,
                (
                    left,
                    top,
                    left.saturating_add(to_i32(icon.width)),
                    top.saturating_add(to_i32(icon.height)),
                ),
                Rect::new(0, 0, texture.width, texture.height),
                u8::MAX,
            );
        }
    }
    for glyph in &layout.text.glyphs {
        draw_char(
            dest,
            text_x + glyph.x,
            text_y + glyph.y,
            glyph.c,
            DIALOG_TEXT,
        );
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
/// The selected row without a cursor image.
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
/// `cursor` is covered by the cursor image as `look` says, or, without one,
/// highlighted and marked with a right-pointing triangle.
pub fn render_choices(
    dest: &mut FrameBuffer,
    options: &[String],
    cursor: usize,
    message: Option<&ExpandedText>,
    style: WindowStyle<'_>,
    look: CursorLook,
) {
    let icons = style.icons;
    let below = message.and_then(|text| {
        DialogLayout::new(dest.width, dest.height, text, |id| icon_size(icons, id))
    });
    let bottom = match below {
        Some(below) => below.y.saturating_sub(CHOICE_GAP),
        None => dest.height.saturating_sub(DIALOG_MARGIN),
    };
    let Some(layout) = ChoiceLayout::new(dest.width, bottom, options, cursor) else {
        return;
    };
    let (x, y) = (to_i32(layout.x), to_i32(layout.y));
    draw_window(dest, style.skin, (x, y), (layout.width, layout.height));
    let padding = to_i32(DIALOG_PADDING);
    let text_x = x + padding + to_i32(CHOICE_CURSOR_WIDTH);
    for (row, (index, line)) in (0..).zip((layout.first..).zip(&layout.rows)) {
        let row_y = y + padding + row * to_i32(LINE_HEIGHT);
        if index == cursor {
            let row_box = (
                (x + 2, row_y),
                (layout.width.saturating_sub(4), LINE_HEIGHT),
            );
            match &style.skin.cursor {
                Some(image) => draw_cursor(dest, image, style.skin.cursor_frames, row_box, look),
                None => draw_highlight(dest, row_box, padding),
            }
        }
        draw_text(dest, text_x, row_y + 1, line, DIALOG_TEXT);
    }
}

/// Draws frame `look.frame` of the cursor `image` (`frames` frames
/// stacked) as a window over `row_box`.
fn draw_cursor(
    dest: &mut FrameBuffer,
    image: &Texture,
    frames: u32,
    (at, size): ((i32, i32), (u32, u32)),
    look: CursorLook,
) {
    let frames = frames.max(1);
    let cell_height = image.height / frames;
    let frame = look.frame.min(frames - 1);
    let cell = Rect::new(0, frame * cell_height, image.width, cell_height);
    let blend = if look.additive {
        BlendMode::Add
    } else {
        BlendMode::Normal
    };
    draw_window_image(dest, image, cell, at, size, (look.opacity, blend));
}

/// The selected row without a cursor image: a translucent white over the
/// row and a triangle (columns 5, 3 and 1 pixels tall) in the cursor
/// column.
fn draw_highlight(
    dest: &mut FrameBuffer,
    ((x, y), (w, h)): ((i32, i32), (u32, u32)),
    padding: i32,
) {
    for py in y..y + to_i32(h) {
        for px in x..x + to_i32(w) {
            dest.blend_pixel(px, py, CHOICE_HIGHLIGHT);
        }
    }
    let center = y + to_i32(h) / 2;
    for col in 0..3 {
        let half = 2 - col;
        for py in center - half..=center + half {
            dest.blend_pixel(x - 2 + padding + col, py, DIALOG_TEXT);
        }
    }
}

/// The keyboard input box the desktop host shows for command 122's
/// keyboard input (source 3): a two-line window where the message window
/// sits, `hint` above the typed `text`, and a bar cursor before the
/// `cursor`-th character when `show_cursor`. A text wider than the box
/// scrolls to keep the cursor in view. It is drawn like the other windows
/// (`skin`).
///
/// Game.exe's own code draws no such box (it keeps the text in system
/// string 68, for the game to show); this is the host's.
pub fn render_text_entry(
    dest: &mut FrameBuffer,
    hint: &str,
    text: &str,
    cursor: usize,
    show_cursor: bool,
    skin: &WindowSkin,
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
    draw_window(dest, skin, (x, y), (dest.width - 2 * DIALOG_MARGIN, height));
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

/// Draws a window of `size` at `at`: the skin's window image as a 3 x 3
/// window, or without one a black 1-pixel frame, a white one inside it,
/// and a translucent blue middle.
pub fn draw_window(dest: &mut FrameBuffer, skin: &WindowSkin, at: (i32, i32), size: (u32, u32)) {
    if let Some(image) = &skin.window {
        let whole = Rect::new(0, 0, image.width, image.height);
        draw_window_image(dest, image, whole, at, size, (u8::MAX, BlendMode::Normal));
        return;
    }
    let (x, y) = at;
    let (right, bottom) = (x + to_i32(size.0) - 1, y + to_i32(size.1) - 1);
    for py in y..=bottom {
        for px in x..=right {
            let ring = (px - x).min(right - px).min(py - y).min(bottom - py);
            let color = match ring {
                0 => WINDOW_OUTER,
                1 => WINDOW_INNER,
                _ => WINDOW_FILL,
            };
            dest.blend_pixel(px, py, color);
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
    use wolf_core::text_codes::expand;

    const GREEN: Color = Color::rgb(0, 200, 0);
    const NO_SKIN: WindowSkin = WindowSkin {
        window: None,
        cursor: None,
        cursor_frames: 1,
    };

    fn text(raw: &str) -> ExpandedText {
        expand(raw, |_, _| None)
    }

    fn plain_style(icons: &HashMap<u32, Texture>) -> WindowStyle<'_> {
        WindowStyle {
            skin: &NO_SKIN,
            icons,
        }
    }

    fn solid(width: u32, height: u32, color: Color) -> Texture {
        Texture::from_rgba(width, height, vec![color; (width * height) as usize]).unwrap()
    }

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
        let layout = DialogLayout::plain(320, 240, "Welcome!").unwrap();
        // 3 lines minimum: 30 + 12 px tall, 4 px above the bottom edge.
        assert_eq!(
            (layout.x, layout.y, layout.width, layout.height),
            (4, 194, 312, 42)
        );
        assert_eq!(layout.lines, vec!["Welcome!"]);
        // 312 - 12 = 300 px of text: 37 columns.
        let long = "x".repeat(80);
        let layout = DialogLayout::plain(320, 240, &long).unwrap();
        assert_eq!(
            layout.lines.iter().map(String::len).collect::<Vec<_>>(),
            [37, 37, 6]
        );
        // Taller text grows the box, up to the screen height.
        let layout = DialogLayout::plain(320, 240, &"x\n".repeat(50)).unwrap();
        assert_eq!((layout.y, layout.height, layout.lines.len()), (4, 232, 22));
    }

    #[test]
    fn skips_screens_too_small_for_text() {
        assert_eq!(DialogLayout::plain(27, 240, "x"), None);
        assert_eq!(DialogLayout::plain(320, 29, "x"), None);
        // One column, one line: "xy" wraps to two lines, one of which fits.
        let tiny = DialogLayout::plain(28, 30, "xy").unwrap();
        assert_eq!((tiny.width, tiny.height), (20, 22));
        assert_eq!(tiny.lines, vec!["x"]);
        let mut fb = FrameBuffer::new(10, 10);
        render_dialog(&mut fb, &text("x"), true, plain_style(&HashMap::new()));
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn draws_box_text_and_indicator() {
        let mut fb = FrameBuffer::new(320, 240);
        fb.clear(GREEN);
        render_dialog(&mut fb, &text("I"), true, plain_style(&HashMap::new()));
        // A black frame, a white one inside it, translucent blue over the
        // green scene.
        assert_eq!(fb.get_pixel(4, 194), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(315, 235), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(5, 195), Some(WINDOW_INNER));
        assert_eq!(fb.get_pixel(314, 220), Some(WINDOW_INNER));
        let fill = fb.get_pixel(200, 215).unwrap();
        assert_eq!(fill, WINDOW_FILL.blend_over(GREEN));
        assert_eq!(fb.get_pixel(6, 196), Some(fill));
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
        hidden.clear(GREEN);
        render_dialog(&mut hidden, &text("I"), false, plain_style(&HashMap::new()));
        assert_eq!(hidden.get_pixel(tip.0, tip.1), Some(fill));
        // Outside the box nothing changes.
        assert_eq!(hidden.get_pixel(160, 100), Some(GREEN));
    }

    /// An 18 x 18 window image: each 6 x 6 cell one color, `(row, column)`
    /// in the red and green channels.
    fn window_image() -> Texture {
        let cell = |x: u32, y: u32| {
            Color::rgb(
                u8::try_from(y / 6 * 10 + 1).unwrap(),
                u8::try_from(x / 6 * 10 + 1).unwrap(),
                0,
            )
        };
        let pixels = (0..18 * 18).map(|i| cell(i % 18, i / 18)).collect();
        Texture::from_rgba(18, 18, pixels).unwrap()
    }

    #[test]
    fn the_window_image_is_cut_into_nine_and_stretched() {
        let skin = WindowSkin {
            window: Some(window_image()),
            ..NO_SKIN
        };
        let mut fb = FrameBuffer::new(320, 240);
        let icons = HashMap::new();
        let style = WindowStyle {
            skin: &skin,
            icons: &icons,
        };
        render_dialog(&mut fb, &text(""), false, style);
        // The box is (4, 194) to (315, 235): 6-pixel corners as drawn, the
        // edges and middle stretched.
        let at = |x, y| fb.get_pixel(x, y).unwrap();
        let cell = |row: u8, column: u8| Color::rgb(row * 10 + 1, column * 10 + 1, 0);
        assert_eq!(at(4, 194), cell(0, 0));
        assert_eq!(at(9, 199), cell(0, 0));
        assert_eq!(at(10, 194), cell(0, 1));
        assert_eq!(at(309, 199), cell(0, 1));
        assert_eq!(at(310, 194), cell(0, 2));
        assert_eq!(at(4, 200), cell(1, 0));
        assert_eq!(at(160, 215), cell(1, 1));
        assert_eq!(at(315, 229), cell(1, 2));
        assert_eq!(at(4, 230), cell(2, 0));
        assert_eq!(at(315, 235), cell(2, 2));
        assert_eq!(fb.get_pixel(160, 193), Some(Color::BLACK));
    }

    #[test]
    fn icons_sit_in_the_message_line() {
        // Icon 2 a 12 x 12 red square; icon 7 has no image.
        let red = Color::rgb(255, 0, 0);
        let icons = HashMap::from([(2, solid(12, 12, red))]);
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(
            &mut fb,
            &text("A\\i[2]B\\i[7]C"),
            false,
            plain_style(&icons),
        );
        // The text starts at (10, 201): 'A', the icon at x 18..30 (the line
        // now 12 tall), then 'B' on the line's bottom and 'C' right after
        // it, the missing icon taking no room.
        assert_eq!(fb.get_pixel(18, 201), Some(red));
        assert_eq!(fb.get_pixel(29, 212), Some(red));
        assert_ne!(fb.get_pixel(30, 201), Some(red));
        let layout = DialogLayout::new(320, 240, &text("A\\i[2]B\\i[7]C"), |id| {
            icon_size(&icons, id)
        })
        .unwrap();
        let glyphs: Vec<(char, i32, i32)> =
            layout.text.glyphs.iter().map(|g| (g.c, g.x, g.y)).collect();
        assert_eq!(glyphs, [('A', 0, 0), ('B', 20, 4), ('C', 28, 4)]);
        assert_eq!(layout.lines, ["ABC"]);
        // An icon counts its width when lines wrap: 37 characters (296
        // pixels) and the icon (12) do not fit in 300 pixels.
        let raw = format!("{}\\i[2]x", "y".repeat(37));
        let layout = DialogLayout::new(320, 240, &text(&raw), |id| icon_size(&icons, id)).unwrap();
        assert_eq!(layout.lines, ["y".repeat(37), "x".to_owned()]);
        assert_eq!(layout.text.icons[0].y, 10);
        // A line raised by an icon pushes the next one down: 12 + 2.
        let layout =
            DialogLayout::new(320, 240, &text("\\i[2]\nz"), |id| icon_size(&icons, id)).unwrap();
        assert_eq!(layout.text.glyphs[0].y, 14);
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
        let icons = HashMap::new();
        let welcome = text("Welcome!");
        let look = CursorLook::default();
        render_choices(
            &mut fb,
            &innkeeper,
            0,
            Some(&welcome),
            plain_style(&icons),
            look,
        );
        let fill = WINDOW_FILL.blend_over(Color::BLACK);
        let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
        assert_eq!(fb.get_pixel(190, 160), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(315, 191), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(191, 161), Some(WINDOW_INNER));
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
        render_choices(&mut fb, &innkeeper, 1, None, plain_style(&icons), look);
        assert_eq!(fb.get_pixel(190, 204), Some(WINDOW_OUTER));
        // Nothing to show: nothing drawn.
        let mut fb = FrameBuffer::new(320, 240);
        render_choices(&mut fb, &[], 0, None, plain_style(&icons), look);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn the_cursor_image_covers_the_selected_row() {
        // Two 12 x 12 frames: red over blue.
        let (red, blue) = (Color::rgb(200, 0, 0), Color::rgb(0, 0, 200));
        let mut pixels = vec![red; 144];
        pixels.extend(vec![blue; 144]);
        let skin = WindowSkin {
            window: None,
            cursor: Some(Texture::from_rgba(12, 24, pixels).unwrap()),
            cursor_frames: 2,
        };
        let icons = HashMap::new();
        let style = WindowStyle {
            skin: &skin,
            icons: &icons,
        };
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let draw = |look: CursorLook| {
            let mut fb = FrameBuffer::new(320, 240);
            render_choices(&mut fb, &innkeeper, 0, None, style, look);
            fb
        };
        // The window is at (190, 204); row 0 spans x 192..314, y 210..220.
        let fill = WINDOW_FILL.blend_over(Color::BLACK);
        let fb = draw(CursorLook::default());
        assert_eq!(fb.get_pixel(192, 210), Some(red));
        assert_eq!(fb.get_pixel(313, 219), Some(red));
        assert_eq!(fb.get_pixel(191, 210), Some(WINDOW_INNER));
        assert_eq!(fb.get_pixel(200, 221), Some(fill));
        // No triangle over the image.
        assert_eq!(fb.get_pixel(196, 215), Some(red));
        // The second frame, at the pulse's opacity, added.
        let fb = draw(CursorLook {
            frame: 1,
            ..CursorLook::default()
        });
        assert_eq!(fb.get_pixel(200, 212), Some(blue));
        let fb = draw(CursorLook {
            opacity: 185,
            frame: 1,
            additive: false,
        });
        assert_eq!(
            fb.get_pixel(200, 212),
            Some(Color::rgba(0, 0, 200, 185).blend_over(fill))
        );
        let fb = draw(CursorLook {
            opacity: 255,
            frame: 1,
            additive: true,
        });
        assert_eq!(
            fb.get_pixel(200, 212).map(|c| (c.r, c.b)),
            Some((0, 200 + fill.b))
        );
    }

    #[test]
    fn the_cursor_pulses_and_steps_its_frames() {
        let mut pulse = CursorPulse::default();
        assert_eq!((pulse.opacity(), pulse.frame(2)), (255, 0));
        pulse.step(2);
        assert_eq!(pulse.opacity(), 252);
        // Phase 69 after 23 frames: the faintest but one; then back up.
        for _ in 1..23 {
            pulse.step(2);
        }
        assert_eq!(pulse.opacity(), 186);
        pulse.step(2);
        assert_eq!(pulse.opacity(), 187);
        // 24 frames: counter 24 % 10 = 4, frame 0; frame 1 from counter 5.
        assert_eq!(pulse.frame(2), 0);
        pulse.step(2);
        assert_eq!(pulse.frame(2), 1);
        // One frame: always 0.
        assert_eq!(CursorPulse::default().frame(0), 0);
    }

    #[test]
    fn text_entry_box_shows_the_text_and_scrolls_to_the_cursor() {
        let mut fb = FrameBuffer::new(120, 80);
        render_text_entry(&mut fb, "Enter: OK", "abc", 3, true, &NO_SKIN);
        let height = 2 * LINE_HEIGHT + 2 * DIALOG_PADDING;
        let top = 80 - DIALOG_MARGIN - height;
        // The box sits at the bottom, over the margin's width.
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top - 1), Some(Color::BLACK));
        // The cursor bar after the third character.
        let cursor_x = DIALOG_MARGIN + DIALOG_PADDING + 3 * GLYPH_SIZE;
        let line_y = top + DIALOG_PADDING + LINE_HEIGHT + 1;
        assert_eq!(fb.get_pixel(cursor_x, line_y + 2), Some(DIALOG_TEXT));
        // A long text scrolls: the cursor stays inside the box.
        let mut long = FrameBuffer::new(120, 80);
        let text = "x".repeat(40);
        render_text_entry(&mut long, "", &text, 40, true, &NO_SKIN);
        let columns = (120 - 2 * (DIALOG_MARGIN + DIALOG_PADDING)) / GLYPH_SIZE;
        let last_x = DIALOG_MARGIN + DIALOG_PADDING + (columns - 1) * GLYPH_SIZE;
        assert_eq!(long.get_pixel(last_x, line_y + 2), Some(DIALOG_TEXT));
    }
}
