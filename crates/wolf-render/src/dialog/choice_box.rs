//! The choice window: its placement and layout, the legacy frame classes, the colored and
//! image choices, the cursor and the highlight.

use super::*;

/// The selected row without a cursor image.
pub const CHOICE_HIGHLIGHT: Color = Color::rgba(255, 255, 255, 56);

/// The most the cursor reaches past the text on each side, in
/// presentation pixels: Game.exe divides it by the multiplier before its
/// vertices are multiplied back, so it does not scale.
pub(super) const CURSOR_MAX_MARGIN: i32 = 4;

/// Pixels the cursor reaches above and below its row, fixed in
/// presentation pixels like [`CURSOR_MAX_MARGIN`].
pub(super) const CURSOR_OVERHANG: i32 = 3;

/// The legacy (below 2.30) choice window's frame around its text, in all, per
/// axis, before the presentation scale.
pub(super) const LEGACY_FRAME: u32 = 26;

/// The size class of a tile in the legacy choice window's drawing: 2 for 40,
/// 1 for 32, else 0 (Game.exe tests the tile size against those two).
pub(super) fn legacy_class(tile: i32) -> i32 {
    match tile {
        40 => 2,
        32 => 1,
        _ => 0,
    }
}

/// The rectangle a legacy choice window's frame is drawn in, for the layout
/// `window` (`X`, `Y`, `W`, `H`) of tile size `tile` on a screen `scale` times
/// the logical one. At tile 32 the frame is `W + 3` by `H + 2` and at tile 40
/// `W + 13` by `H + 2`, both from `(X, Y)`. Any other tile size spans `X - 1`
/// to `X + W - 8` and `Y` to `Y + H - 10`.
pub(super) fn legacy_frame_rect(
    window: (i32, i32, u32, u32),
    tile: i32,
    scale: u32,
) -> (i32, i32, u32, u32) {
    let (x, y, width, height) = window;
    let at = |n: i32| n.saturating_mul(to_i32(scale.max(1)));
    let (left, wider, taller) = match legacy_class(tile) {
        1 => (0, 3, 2),
        2 => (0, 13, 2),
        _ => (-1, -7, -10),
    };
    let size =
        |length: u32, add: i32| u32::try_from(to_i32(length).saturating_add(at(add))).unwrap_or(0);
    (
        x.saturating_add(at(left)),
        y,
        size(width, wider),
        size(height, taller),
    )
}

/// `n * tile / 10` in integer arithmetic: the legacy window's tile-size
/// fractions (`4 T / 10` is 12 at tile 32).
pub(super) fn legacy_tenths(tile: i32, n: i32) -> i32 {
    n.saturating_mul(tile) / 10
}

/// The system variables and game settings that place the choice window
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoicePlacement {
    /// System variable 3 "Choice Window X": the text's center x; -1 centers
    /// it on `center.0`.
    pub x: i32,
    /// System variable 4 "Choice Window Y": the text's top; -1 centers it
    /// on `center.1`.
    pub y: i32,
    /// Where automatic windows are centered (`wolf_core`'s
    /// `SystemInfo::choice_center`).
    pub center: (i32, i32),
    /// System variables 26 / 27 "Choice Window X / Y Margin": the window
    /// reaches this far past the text on each side.
    pub margin: (i32, i32),
    /// System variable 159 "Choice Separation": the gap between option
    /// rows, which replaces the message line spacing,
    /// in units of half the draw multiplier: [`ChoiceLayout::scaled`] turns it
    /// into pixels ([`FontEngine::line_spacing_px`]), so [`Self::scaled`]
    /// leaves it.
    pub separation: i32,
    /// The tile size when the game's data version is below 2.30: Game.exe
    /// then sizes and draws the window from it and ignores the margins.
    /// `None` from 2.30 on.
    pub legacy_tile: Option<i32>,
}

impl ChoicePlacement {
    /// The placement on a screen `scale` times the logical one: the
    /// coordinates, center and margins scale, the automatic marker -1
    /// stays; the separation is not pixels yet.
    #[must_use]
    pub fn scaled(self, scale: u32) -> Self {
        let scale = to_i32(scale.max(1));
        let at = |value: i32| {
            if value == -1 {
                -1
            } else {
                value.saturating_mul(scale)
            }
        };
        Self {
            x: at(self.x),
            y: at(self.y),
            center: (
                self.center.0.saturating_mul(scale),
                self.center.1.saturating_mul(scale),
            ),
            margin: (
                self.margin.0.saturating_mul(scale),
                self.margin.1.saturating_mul(scale),
            ),
            separation: self.separation,
            legacy_tile: self.legacy_tile,
        }
    }
}

/// Placement of the choice window (version 2.30 and later).
///
/// The text block is `W` x `H` (the options in the built-in font, rows a font
/// size plus Sys 159 apart). Its left is `X = Sys 3 - W / 2` and its top
/// `Y = Sys 4` (-1: the center point less `W / 2`, `H / 2`).
/// The window is `(X - Sys 26, Y)`, `W + 2 Sys 26` x `H + 2 Sys 27`,
/// the text drawn at `(X, Y + Sys 27)`.
///
/// Below 2.30 (`ChoicePlacement::legacy_tile`) the window is `W` =
/// the text's width + 26 by `H` = the last row's top + its height + 26,
/// at `X = Sys 3 - W / 2` (-1: `10 T - W / 2`, from the
/// center) and `Y = Sys 4` (-1: the center's height itself, 170 over the draw
/// scale, which Game.exe stores for a -1), the text at `(X + 4 T / 10 + 2,
/// Y + 4 T / 10 + 2)`; the margins play no part. The rows are
/// [`FontEngine::choice_spacing_px`] apart.
/// Its cursor bar is [`Self::cursor_box`]'s legacy branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceLayout {
    /// The window: left, top, width, height.
    pub window: (i32, i32, u32, u32),
    /// The rectangle the window's frame is drawn in: the window's own, but
    /// below 2.30, where it depends on the tile size and may reach past the
    /// window (`legacy_frame_rect`).
    pub frame: (i32, i32, u32, u32),
    /// Top-left of the text.
    pub text: (i32, i32),
    /// Width of the text block.
    pub text_width: u32,
    /// Index of the first option shown (the list scrolls to keep the cursor
    /// visible when the options do not all fit on the screen).
    pub first: usize,
    /// Options shown, truncated to the screen width, without their
    /// `<L>` / `<C>` / `<R>` tags.
    pub rows: Vec<String>,
    /// Each shown row's alignment tag and width, for [`Self::row_x`].
    pub(super) row_places: Vec<(Align, u32)>,
    /// Left margin as placed: Sys 26.
    pub(super) margin_x: i32,
    /// The tile size and presentation scale of a window sized below 2.30.
    pub(super) legacy: Option<(i32, i32)>,
    /// Distance between rows, and the height of the text on them.
    pub(super) row_pitch: i32,
    pub(super) text_height: u32,
    /// Each shown row's top below the text's, and its height: the largest size on that row
    /// (the base size at least), the rows a spacing apart.
    pub(super) row_boxes: Vec<(i32, u32)>,
}

impl ChoiceLayout {
    /// The window for `options` on a `screen_width` x `screen_height`
    /// screen. Engine limits (not confirmed): the window is kept no wider and
    /// no taller than the screen, options truncated and the list scrolled to
    /// the cursor. `None` when not even one character fits.
    pub fn new(
        fonts: &FontEngine,
        screen: (u32, u32),
        options: &[String],
        cursor: usize,
        placement: ChoicePlacement,
    ) -> Option<Self> {
        Self::scaled(fonts, screen, options, cursor, placement, 1)
    }

    /// [`Self::new`] on a screen `scale` times the logical one, with the
    /// `placement` already [`ChoicePlacement::scaled`]: the options are
    /// drawn at `base font size × scale` on rows that far plus the
    /// `placement`'s separation apart; the cursor keeps its fixed
    /// presentation metrics.
    pub fn scaled(
        fonts: &FontEngine,
        screen: (u32, u32),
        options: &[String],
        cursor: usize,
        placement: ChoicePlacement,
        scale: u32,
    ) -> Option<Self> {
        Self::scaled_with_images(fonts, screen, options, (&[], &[]), cursor, placement, scale)
    }

    /// [`Self::scaled`] for options that hold icons, images and font codes: `image_widths[i]` is
    /// the width in pixels the images of option `i` take on its row, beside its text, and
    /// `styles[i]` the `\font[n]` and `\f[n]` codes of its text (an option past the end of either
    /// has none). The rows are as tall as the largest size a code asks for.
    pub fn scaled_with_images(
        fonts: &FontEngine,
        (screen_width, screen_height): (u32, u32),
        options: &[String],
        (image_widths, styles): (&[u32], &[Vec<ChoiceStyle>]),
        cursor: usize,
        placement: ChoicePlacement,
        scale: u32,
    ) -> Option<Self> {
        let image_width = |option: usize| image_widths.get(option).copied().unwrap_or(0);
        let styles_of = |option: usize| styles.get(option).map_or(&[][..], Vec::as_slice);
        let (margin_x, margin_y) = placement.margin;
        let legacy_frame = LEGACY_FRAME.saturating_mul(scale.max(1));
        let (frame_x, frame_y) = match placement.legacy_tile {
            Some(_) => (legacy_frame, legacy_frame),
            None => (
                2 * margin_x.max(0).unsigned_abs(),
                2 * margin_y.max(0).unsigned_abs(),
            ),
        };
        let max_width = screen_width.checked_sub(frame_x)?;
        // Rows of the base size, Sys 159 apart: n rows are n pitches less
        // the gap after the last one.
        let base_cell = base_text_size_px(fonts, scale);
        let scale_px = to_i32(scale.max(1));
        let cell = (styles.iter())
            .map(|runs| row_height(runs, base_cell, scale_px))
            .fold(base_cell, u32::max);
        let spacing = fonts
            .choice_spacing_px(
                placement.separation.max(0),
                to_i32(scale.max(1)),
                placement.legacy_tile,
            )
            .unsigned_abs();
        let pitch = cell.saturating_add(spacing);
        let max_rows = (screen_height.checked_sub(frame_y)? + spacing) / pitch.max(1);
        if max_width < base_cell || max_rows == 0 || options.is_empty() {
            return None;
        }
        let options = split_rows(options);
        let longest = options
            .iter()
            .enumerate()
            .map(|(i, (_, o))| {
                let used = styled_width(fonts, o, styles_of(i), (to_i32(base_cell), scale_px));
                u32::try_from(used)
                    .unwrap_or(0)
                    .saturating_add(image_width(i))
            })
            .max()
            .unwrap_or(0);
        let width = longest.min(max_width);
        let shown = u32::try_from(options.len())
            .unwrap_or(u32::MAX)
            .min(max_rows);
        let first = cursor.saturating_sub(shown as usize - 1);
        let (aligns, rows): (Vec<Align>, Vec<String>) = options
            .iter()
            .skip(first)
            .take(shown as usize)
            .enumerate()
            .map(|(row, (align, o))| {
                let runs = styles_of(first.saturating_add(row));
                let fit = if runs.is_empty() {
                    fit_width(fonts, o, width, to_i32(base_cell))
                } else {
                    fit_styled(fonts, o, runs, width, (to_i32(base_cell), scale_px))
                };
                (*align, fit)
            })
            .unzip();
        let row_places = aligns
            .into_iter()
            .zip(&rows)
            .enumerate()
            .map(|(row_index, (align, row))| {
                let runs = styles_of(first.saturating_add(row_index));
                let used = styled_width(fonts, row, runs, (to_i32(base_cell), scale_px));
                let used = u32::try_from(used)
                    .unwrap_or(0)
                    .saturating_add(image_width(first.saturating_add(row_index)));
                (align, used)
            })
            .collect();
        let heights = (0..shown as usize)
            .map(|row| row_height(styles_of(first.saturating_add(row)), base_cell, scale_px));
        let (row_boxes, height) = stack_rows(heights, spacing);
        let size = (to_i32(width), to_i32(height));
        let (window, text) = choice_window_place(&placement, size, legacy_frame, scale);
        let frame = match placement.legacy_tile {
            Some(tile) => legacy_frame_rect(window, tile, scale),
            None => window,
        };
        Some(Self {
            window,
            frame,
            text,
            text_width: width,
            first,
            rows,
            row_places,
            margin_x,
            legacy: placement
                .legacy_tile
                .map(|tile| (tile, to_i32(scale.max(1)))),
            row_pitch: to_i32(pitch),
            text_height: cell,
            row_boxes,
        })
    }

    /// Shown row `row`'s top below the text's top, and its height.
    pub(super) fn row_box(&self, row: usize) -> (i32, u32) {
        self.row_boxes.get(row).copied().unwrap_or_else(|| {
            let top = self
                .row_pitch
                .saturating_mul(i32::try_from(row).unwrap_or(i32::MAX));
            (top, self.text_height)
        })
    }

    /// Left of shown row `row`'s text: the block's left, or for a `<C>` /
    /// `<R>` option the row centered / right aligned within the block
    pub fn row_x(&self, row: usize) -> i32 {
        let left = self.text.0;
        let Some(&(align, used)) = self.row_places.get(row) else {
            return left;
        };
        let spare = to_i32(self.text_width.saturating_sub(used));
        match align {
            Align::Left => left,
            Align::Center => left.wrapping_add(spare / 2),
            Align::Right => left.wrapping_add(spare),
        }
    }

    /// The cursor's box over shown row `row`: past
    /// the text by `min(Sys 26, 4)` on each side, and 3 pixels above and
    /// below the row.
    pub fn cursor_box(&self, row: usize) -> ((i32, i32), (u32, u32)) {
        if let Some((tile, scale)) = self.legacy {
            return self.legacy_cursor_box(row, tile, scale);
        }
        let margin = self.margin_x.min(CURSOR_MAX_MARGIN);
        let overhang = CURSOR_OVERHANG;
        let (row_top, row_height) = self.row_box(row);
        let width = to_i32(self.text_width).saturating_add(margin.saturating_mul(2));
        (
            (
                self.text.0.wrapping_sub(margin),
                self.text.1 - overhang + row_top,
            ),
            (
                u32::try_from(width).unwrap_or(0),
                row_height + 2 * overhang.unsigned_abs(),
            ),
        )
    }
}

impl ChoiceLayout {
    /// The shown rows as the mouse hits them ([`wolf_core::ChoiceHitLayout`]),
    /// in pixels of the game's screen: this layout's pixels divided by
    /// `scale`, the factor the screen was drawn larger by.
    ///
    /// The text's left and width serve a window with margins, the window's
    /// own a window sized below 2.30; the top is the window's either way
    /// (the text's margin is added by the hit test). The drawn frame's sides
    /// go along for the host's wider hit test.
    pub fn hit_layout(&self, scale: u32) -> ChoiceHitLayout {
        let scale = to_i32(scale.max(1));
        let (form, x, width) = match self.legacy {
            Some((tile, _)) => (
                ChoiceHitForm::Legacy { tile },
                self.window.0,
                to_i32(self.window.2),
            ),
            None => (ChoiceHitForm::Modern, self.text.0, to_i32(self.text_width)),
        };
        let rows = (0..self.rows.len())
            .map(|row| {
                let (top, height) = self.row_box(row);
                ChoiceHitRow {
                    option: self.first + row,
                    offset: top / scale,
                    height: to_i32(height) / scale,
                }
            })
            .collect();
        ChoiceHitLayout {
            form,
            x: x / scale,
            y: self.window.1 / scale,
            width: width / scale,
            window_left: self.frame.0 / scale,
            window_width: to_i32(self.frame.2) / scale,
            rows,
        }
    }

    /// The cursor bar of a window sized below 2.30, for
    /// tile size `tile` on a screen `scale` times the logical one, with `T`
    /// the tile size and `class` 2 for 40, 1 for 32, else 0 (the drawing
    /// code's terms, which the mouse hit test shares):
    /// - left `X + 2 T / 10 + 4 T / 10 - 8`, `- 3` when `class` is 0;
    /// - right `X + W - 4 T / 10` plus 3 (`class` 1), 13 (`class` 2) or
    ///   -9 (`class` 0); at tile 32 that is `X + W - 9`, the v2 game's
    ///   measured bar;
    /// - top `Y + rowTop + 4 T / 10`, one more when `class` is 0;
    /// - bottom `Y + rowTop + rowH + 4 T / 10 + 3`.
    pub(super) fn legacy_cursor_box(
        &self,
        row: usize,
        tile: i32,
        scale: i32,
    ) -> ((i32, i32), (u32, u32)) {
        let (x, y, width, _) = self.window;
        let at = |n: i32| n.saturating_mul(scale);
        let inset = legacy_tenths(tile, 4);
        let class = legacy_class(tile);
        let (row_top, row_height) = self.row_box(row);
        let left_trim = if class == 0 { 3 } else { 8 };
        let right_reach = match class {
            0 => -9,
            1 => 3,
            _ => 13,
        };
        let left = x.saturating_add(at(legacy_tenths(tile, 2) + inset - left_trim));
        let right = x
            .saturating_add(to_i32(width))
            .saturating_add(at(right_reach - inset));
        let top = y
            .saturating_add(row_top)
            .saturating_add(at(inset + i32::from(class == 0)));
        let bottom = y
            .saturating_add(row_top)
            .saturating_add(to_i32(row_height))
            .saturating_add(at(inset + 3));
        (
            (left, top),
            (
                u32::try_from(right.saturating_sub(left)).unwrap_or(0),
                u32::try_from(bottom.saturating_sub(top)).unwrap_or(0),
            ),
        )
    }
}

/// Where a choice window of text size `(w, h)` goes, and its text: `(window, text origin)`.
/// A window sized below 2.30 (`legacy_tile`) is the text and the frame, placed by its own
/// width and height; a window with margins is the text and the margins.
fn choice_window_place(
    placement: &ChoicePlacement,
    (w, h): (i32, i32),
    legacy_frame: u32,
    scale: u32,
) -> ((i32, i32, u32, u32), (i32, i32)) {
    let (margin_x, margin_y) = placement.margin;
    let size = |text: i32, margin: i32| {
        u32::try_from(text.saturating_add(margin.saturating_mul(2))).unwrap_or(0)
    };
    match placement.legacy_tile {
        Some(tile) => {
            // the window is the text and the
            // frame, placed by its own width and height.
            let (full_w, full_h) = (
                w.saturating_add(to_i32(legacy_frame)),
                h.saturating_add(to_i32(legacy_frame)),
            );
            let left = match placement.x {
                -1 => placement.center.0,
                x => x,
            }
            .wrapping_sub(full_w / 2);
            // Game.exe resolves a Sys 4 of -1 when it is written: to the
            // window's top, 170 over the draw scale, not to a center.
            let top = match placement.y {
                -1 => placement.center.1,
                y => y,
            };
            let inset = legacy_tenths(tile, 4)
                .saturating_add(2)
                .saturating_mul(to_i32(scale.max(1)));
            (
                (left, top, size(full_w, 0), size(full_h, 0)),
                (left.wrapping_add(inset), top.wrapping_add(inset)),
            )
        }
        None => {
            let left = match placement.x {
                -1 => placement.center.0,
                x => x,
            }
            .wrapping_sub(w / 2);
            let top = match placement.y {
                -1 => placement.center.1.wrapping_sub(h / 2),
                y => y,
            };
            (
                (
                    left.wrapping_sub(margin_x),
                    top,
                    size(w, margin_x),
                    size(h, margin_y),
                ),
                (left, top.wrapping_add(margin_y)),
            )
        }
    }
}

/// Draws the choice window over `dest` as `look` says: the window and its
/// options at the fade's opacity, then the row at `cursor` covered by the
/// cursor image, or without one highlighted. Every option is drawn in the default color, row 0
/// of the "Text Colors" ([`render_choices_colored`] draws their `\c[n]` colors).
pub fn render_choices(
    dest: &mut FrameBuffer,
    options: &[String],
    cursor: usize,
    placement: ChoicePlacement,
    style: WindowStyle<'_>,
    look: ChoiceLook,
) {
    render_choices_colored(dest, (options, &[]), cursor, placement, style, look);
}

/// [`render_choices`] with the `\c[n]` codes of the options: `colors[i]` are the codes of
/// `options[i]` ([`wolf_core::ChoiceColor`]; an option past the end of `colors` has none). A
/// color holds from its code to the end of the row or the next `\c`, and every row starts in the
/// default color. The options are the visible texts: the codes are not in them, and the
/// layout (and so the hit rows) measures them as drawn.
pub fn render_choices_colored(
    dest: &mut FrameBuffer,
    (options, colors): (&[String], &[Vec<ChoiceColor>]),
    cursor: usize,
    placement: ChoicePlacement,
    style: WindowStyle<'_>,
    look: ChoiceLook,
) {
    render_choices_with_images(dest, (options, colors, &[]), cursor, placement, style, look);
}

/// The size an inline `image` is drawn at in a choice row: its own, times the screen's scale
/// (`None` while it is not loaded).
/// Draws `image` of a choice row at the pen, its bottom on the row's text bottom (`row_y` plus
/// the text `size`), and moves the pen past it; nothing for an image the window does not have.
fn draw_row_image(
    dest: &mut FrameBuffer,
    pen: &mut i32,
    image: &ChoiceImage,
    style: WindowStyle<'_>,
    (row_y, size): (i32, i32),
) {
    let (Some((width, height)), Some(texture)) = (
        choice_image_size(style, image),
        style.images.get(&image.image),
    ) else {
        return;
    };
    let top = row_y.saturating_add(size).saturating_sub(height);
    texture.blit_rect_stretched(
        dest,
        (
            *pen,
            top,
            pen.saturating_add(width),
            top.saturating_add(height),
        ),
        Rect::new(0, 0, texture.width, texture.height),
        u8::MAX,
    );
    *pen = pen.saturating_add(width);
}

pub(super) fn choice_image_size(style: WindowStyle<'_>, image: &ChoiceImage) -> Option<(i32, i32)> {
    let (width, height) = image_size(style.images, &image.image)?;
    let scale = to_i32(style.scale.max(1));
    Some((
        to_i32(width).saturating_mul(scale),
        to_i32(height).saturating_mul(scale),
    ))
}

/// The width the images of each option take on its row ([`ChoiceLayout::scaled_with_images`]).
pub fn choice_image_widths(images: &[Vec<ChoiceImage>], style: WindowStyle<'_>) -> Vec<u32> {
    images
        .iter()
        .map(|row| {
            row.iter()
                .filter_map(|image| choice_image_size(style, image))
                .fold(0u32, |sum, (width, _)| {
                    sum.saturating_add(u32::try_from(width).unwrap_or(0))
                })
        })
        .collect()
}

/// [`render_choices_colored`] with the icons and images of the options (`\i[n]`, `\img[path]`):
/// `images[i]` are those of `options[i]` ([`wolf_core::ChoiceImage`]; an option past the end of
/// `images` has none). An image is drawn at its own size, scaled with the screen, on the row's
/// bottom line before the character it stands at, and moves the text after it along.
pub fn render_choices_with_images(
    dest: &mut FrameBuffer,
    (options, colors, images): (&[String], &[Vec<ChoiceColor>], &[Vec<ChoiceImage>]),
    cursor: usize,
    placement: ChoicePlacement,
    style: WindowStyle<'_>,
    look: ChoiceLook,
) {
    render_choices_part(
        dest,
        (options, colors, images, &[]),
        cursor,
        placement,
        style,
        (look, ChoicePart::Whole),
    );
}

/// What [`render_choices_part`] draws of the choice window. The parts other than
/// [`Self::Whole`] leave the cursor out, for a caller that composites it between them: everything
/// under it, then the cursor, then the text over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoicePart {
    /// The window, the cursor and every row.
    Whole,
    /// The window under the cursor.
    BelowCursor {
        /// Also the rows before the selected one, which the cursor is drawn over.
        earlier_rows: bool,
    },
    /// The rows from the selected one on, which are drawn over the cursor.
    AboveCursor {
        /// Also the rows before the selected one (text drawn after every window, as retro text
        /// is).
        earlier_rows: bool,
    },
}

impl ChoicePart {
    /// Whether the text of the row `index` is drawn, with the row `cursor` selected.
    fn draws_row(self, index: usize, cursor: usize) -> bool {
        match self {
            Self::Whole => true,
            Self::BelowCursor { earlier_rows } => earlier_rows && index < cursor,
            Self::AboveCursor { earlier_rows } => earlier_rows || index >= cursor,
        }
    }
}

/// The `part` of [`render_choices_with_images`]' window, with the `\font[n]` and `\f[n]` codes of
/// the options (`styles[i]` are those of `options[i]`, [`wolf_core::ChoiceStyle`]).
pub fn render_choices_part(
    dest: &mut FrameBuffer,
    (options, colors, images, styles): ChoiceRows<'_>,
    cursor: usize,
    placement: ChoicePlacement,
    style: WindowStyle<'_>,
    (look, part): (ChoiceLook, ChoicePart),
) {
    let fonts = style.fonts;
    let widths = choice_image_widths(images, style);
    let Some(layout) = ChoiceLayout::scaled_with_images(
        fonts,
        (dest.width, dest.height),
        options,
        (&widths, styles),
        cursor,
        placement,
        style.scale,
    ) else {
        return;
    };
    let frame_drawn = !matches!(part, ChoicePart::AboveCursor { .. });
    if frame_drawn && look.opacity > 0 && !style.skin.window_unnamed {
        let (x, y, width, height) = layout.frame;
        draw_window_faded(
            dest,
            style.skin,
            (x, y),
            (width, height),
            (look.opacity, style.scale),
        );
    }
    // Game.exe draws the choice text at full opacity whatever the window's:
    // with system variable 14 at 0 there is none. An option without a `\c`
    // code takes row 0 of the "Text Colors", as a message does (white when
    // the game has no table).
    let text_color = style.skin.text_color(0);
    for (row, (index, line)) in (0..).zip((layout.first..).zip(&layout.rows)) {
        if index == cursor && look.cursor_shown && part == ChoicePart::Whole {
            let row_box = layout.cursor_box(row);
            match &style.skin.cursor {
                Some(image) => {
                    draw_cursor(
                        dest,
                        image,
                        style.skin.cursor_frames,
                        row_box,
                        (look.cursor, style.scale),
                    );
                }
                None => draw_highlight(dest, row_box),
            }
        }
        let (row_top, row_height) = layout.row_box(row);
        let row_y = layout.text.1 + row_top;
        if text_color.a > 0 && part.draws_row(index, cursor) {
            let size = to_i32(row_height);
            let base_size = base_text_size_px(fonts, style.scale);
            let font_runs = styles.get(index).map_or(&[][..], Vec::as_slice);
            let runs = colors.get(index).map_or(&[][..], Vec::as_slice);
            let row_images = images.get(index).map_or(&[][..], Vec::as_slice);
            let mut pen = layout.row_x(row);
            // Draws the images that come before character `at`, moving the pen past each.
            let mut next_image = 0;
            let mut draw_images_before = |dest: &mut FrameBuffer, pen: &mut i32, at: usize| {
                while let Some(image) = row_images.get(next_image).filter(|i| i.at <= at) {
                    next_image += 1;
                    draw_row_image(dest, pen, image, style, (row_y, size));
                }
            };
            for (at, c) in line.chars().enumerate() {
                draw_images_before(dest, &mut pen, at);
                // The last code at or before this character holds.
                let color = runs
                    .iter()
                    .rfind(|run| run.from <= at)
                    .map_or(text_color, |run| style.skin.text_color(run.row));
                let (slot, glyph_size) = style_at(
                    font_runs,
                    at,
                    (to_i32(base_size), to_i32(style.scale.max(1))),
                );
                fonts.draw_glyph(dest, (pen, row_y), slot, c, glyph_size, color);
                pen = pen.saturating_add(fonts.advance(slot, c, glyph_size));
            }
            // Those after the last character.
            draw_images_before(dest, &mut pen, usize::MAX);
        }
    }
}

/// The font slot and pixel size the character `at` of a choice row is drawn in: the last
/// `\font[n]` and the last `\f[n]` at or before it (`\f` sizes scale with the screen), else the
/// primary font at the base size.
pub(super) fn style_at(
    styles: &[ChoiceStyle],
    at: usize,
    (base_size, scale): (i32, i32),
) -> (usize, i32) {
    let last = |wanted: fn(&ChoiceStyle) -> Option<i32>| {
        styles
            .iter()
            .rfind(|run| run.from <= at && wanted(run).is_some())
            .and_then(wanted)
    };
    let slot = last(|run| run.font)
        .and_then(|slot| usize::try_from(slot).ok())
        .unwrap_or(0);
    let size = last(|run| run.size).map_or(base_size, |size| size.saturating_mul(scale));
    (slot, size)
}

/// The width of `text` in the fonts and sizes `styles` ask for ([`style_at`]).
fn styled_width(fonts: &FontEngine, text: &str, styles: &[ChoiceStyle], sizes: (i32, i32)) -> i32 {
    text.chars().enumerate().fold(0i32, |sum, (at, c)| {
        let (slot, size) = style_at(styles, at, sizes);
        sum.saturating_add(fonts.advance(slot, c, size))
    })
}

/// The longest start of `text` whose [`styled_width`] is at most `width` pixels.
fn fit_styled(
    fonts: &FontEngine,
    text: &str,
    styles: &[ChoiceStyle],
    width: u32,
    sizes: (i32, i32),
) -> String {
    let mut used = 0i32;
    let mut fit = String::new();
    for (at, c) in text.chars().enumerate() {
        let (slot, size) = style_at(styles, at, sizes);
        used = used.saturating_add(fonts.advance(slot, c, size));
        if u32::try_from(used).unwrap_or(u32::MAX) > width {
            break;
        }
        fit.push(c);
    }
    fit
}

/// `options` without their tags, each with its alignment. A tag holds for the rows after it
/// until another one: the rows are one text.
fn split_rows(options: &[String]) -> Vec<(Align, String)> {
    let mut sticky = Align::Left;
    options
        .iter()
        .map(|option| {
            let (align, text) = split_align(option, sticky);
            sticky = align;
            (align, text)
        })
        .collect()
}

/// A row's height: the largest size drawn on it. The base size counts only where the row has
/// characters in it, so a row sized from its first character is as tall as its codes say.
fn row_height(runs: &[ChoiceStyle], base_cell: u32, scale_px: i32) -> u32 {
    let sized_from_start = runs.iter().any(|run| run.from == 0 && run.size.is_some());
    runs.iter()
        .filter_map(|run| run.size)
        .map(|size| u32::try_from(size.saturating_mul(scale_px)).unwrap_or(0))
        .fold(if sized_from_start { 0 } else { base_cell }, u32::max)
}

/// The top and height of each row of the heights given, `spacing` apart, and the height of them
/// all.
fn stack_rows(heights: impl Iterator<Item = u32>, spacing: u32) -> (Vec<(i32, u32)>, u32) {
    let mut next_top = 0_u32;
    let boxes = heights
        .map(|height| {
            let top = next_top;
            next_top = top.saturating_add(height).saturating_add(spacing);
            (to_i32(top), height)
        })
        .collect();
    (boxes, next_top.saturating_sub(spacing))
}

/// `option` without its `<L>`, `<C>` and `<R>` tags, and the alignment the
/// last of them asks for (`sticky`, the alignment the rows before it left, without any).
pub(super) fn split_align(option: &str, sticky: Align) -> (Align, String) {
    const TAGS: [(&str, Align); 3] = [
        ("<L>", Align::Left),
        ("<C>", Align::Center),
        ("<R>", Align::Right),
    ];
    let mut align = sticky;
    let mut text = String::with_capacity(option.len());
    let mut rest = option;
    while let Some(c) = rest.chars().next() {
        match TAGS.iter().find(|(tag, _)| rest.starts_with(tag)) {
            Some(&(tag, tag_align)) => {
                align = tag_align;
                rest = &rest[tag.len()..];
            }
            None => {
                text.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    (align, text)
}

/// The longest start of `text` at `size` that is at most `width` pixels wide.
pub(super) fn fit_width(fonts: &FontEngine, text: &str, width: u32, size: i32) -> String {
    fit_width_in(fonts, 0, text, width, size)
}

/// [`fit_width`] measured in the font of `slot`.
pub(super) fn fit_width_in(
    fonts: &FontEngine,
    slot: usize,
    text: &str,
    width: u32,
    size: i32,
) -> String {
    let mut used = 0u32;
    text.chars()
        .take_while(|&c| {
            used = used.saturating_add(advance_px(fonts, slot, c, size));
            used <= width
        })
        .collect()
}

/// Where [`render_choices_with_images`] draws the cursor on a `surface` of that size: its box's
/// top-left corner and size. `None` when the selected row is not shown.
#[must_use]
pub fn choice_cursor_box(
    surface: (u32, u32),
    (options, images, styles): (&[String], &[Vec<ChoiceImage>], &[Vec<ChoiceStyle>]),
    cursor: usize,
    placement: ChoicePlacement,
    style: WindowStyle<'_>,
) -> Option<((i32, i32), (u32, u32))> {
    let widths = choice_image_widths(images, style);
    let layout = ChoiceLayout::scaled_with_images(
        style.fonts,
        surface,
        options,
        (&widths, styles),
        cursor,
        placement,
        style.scale,
    )?;
    let row = cursor
        .checked_sub(layout.first)
        .filter(|&row| row < layout.rows.len())?;
    Some(layout.cursor_box(row))
}

/// Frame `frame` of the cursor `image` (`frames` frames stacked) as the window of `size` the
/// cursor is drawn as, on a transparent image of that size: drawing it at the cursor's box, with
/// the cursor's opacity and blend, gives the pixels [`render_choices_with_images`] gives.
/// `None` for an empty box.
#[must_use]
pub fn choice_cursor_image(
    image: &Texture,
    (frames, frame): (u32, u32),
    size: (u32, u32),
    scale: u32,
) -> Option<Texture> {
    if size.0 == 0 || size.1 == 0 {
        return None;
    }
    let mut canvas = FrameBuffer::new(size.0, size.1);
    canvas.clear(Color::TRANSPARENT);
    let unpainted = CursorLook {
        frame,
        ..CursorLook::default()
    };
    draw_cursor(
        &mut canvas,
        image,
        frames,
        ((0, 0), size),
        (unpainted, scale),
    );
    Texture::from_rgba(size.0, size.1, canvas.pixels).ok()
}

/// Draws frame `look.frame` of the cursor `image` (`frames` frames
/// stacked) as a window over `row_box`.
pub(super) fn draw_cursor(
    dest: &mut FrameBuffer,
    image: &Texture,
    frames: u32,
    (at, size): ((i32, i32), (u32, u32)),
    (look, scale): (CursorLook, u32),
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
    draw_window_image(dest, image, cell, at, size, (look.opacity, blend), scale);
}

/// The selected row without a cursor image: a translucent white over the
/// cursor's box.
pub(super) fn draw_highlight(dest: &mut FrameBuffer, ((x, y), (w, h)): ((i32, i32), (u32, u32))) {
    for py in y..y.saturating_add(to_i32(h)) {
        for px in x..x.saturating_add(to_i32(w)) {
            dest.blend_pixel(px, py, CHOICE_HIGHLIGHT);
        }
    }
}
