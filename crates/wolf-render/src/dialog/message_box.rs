//! The message window: its layout, rectangle and text origin, the message render and
//! the continue icon.

use super::*;

/// Placement of the message window on a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogLayout {
    /// Left edge of the window, in pixels.
    pub x: u32,
    /// Top edge of the window, in pixels.
    pub y: u32,
    /// Window width, in pixels.
    pub width: u32,
    /// Window height, in pixels.
    pub height: u32,
    /// The wrapped lines that fit in the box, top first, without their
    /// icons and images.
    pub lines: Vec<String>,
    /// The wrapped lines placed, relative to the top-left of the text: one
    /// pixel below the padding.
    pub text: TextLayout,
}

impl DialogLayout {
    /// The box for `text` on a `screen_width` x `screen_height` screen: as
    /// wide as the message picture, as tall as the wrapped text (at least
    /// [`MIN_LINES`] lines) and at most down to the screen's bottom. Lines
    /// beyond that are dropped. Icons and images take their width and raise their line to
    /// their height (`image_size`, see `layout_with_images`); the layout codes
    /// (`\space`, `\-`, `\m`, `\ax`, `\ay`, `\mx`, `\my`) take no room when
    /// the lines wrap and are applied by the layout. `None` when the screen
    /// cannot fit one character.
    pub fn new(
        fonts: &FontEngine,
        screen_width: u32,
        screen_height: u32,
        text: &ExpandedText,
        image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
    ) -> Option<Self> {
        Self::scaled(fonts, screen_width, screen_height, text, image_size, 1)
    }

    /// [`Self::new`] on a screen `scale` times the logical one: the padding
    /// and the text (its font, line pitch and spacing) are that many times
    /// larger, so the lines wrap where the logical ones do.
    pub fn scaled(
        fonts: &FontEngine,
        screen_width: u32,
        screen_height: u32,
        text: &ExpandedText,
        image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
        scale: u32,
    ) -> Option<Self> {
        let origin = MessageOrigin::default();
        Self::anchored(
            fonts,
            (screen_width, screen_height),
            text,
            image_size,
            (scale, origin),
        )
    }

    /// [`Self::scaled`] with the text started where `origin` says: system variable 1 times
    /// `scale` plus the picture's inset from the left, centered while it is
    /// -1; system variable 2 times `scale` plus the inset from the top, or
    /// [`MESSAGE_TEXT_FROM_BOTTOM`] above the screen's bottom while it is
    /// -1. It never wraps (Game.exe's message window has its wrap flag at 0): lines break
    /// only on explicit newlines, and the box is [`MESSAGE_TEXT_WIDTH`] wide (scaled) or as wide as
    /// its widest line, whichever is more.
    pub fn anchored(
        fonts: &FontEngine,
        screen: (u32, u32),
        text: &ExpandedText,
        image_size: impl Fn(&InlineImage) -> Option<(u32, u32)>,
        (scale, origin): (u32, MessageOrigin),
    ) -> Option<Self> {
        let (screen_width, screen_height) = screen;
        let scale = scale.max(1);
        let padding = DIALOG_PADDING * scale;
        let line = line_height_px(fonts, scale);
        // The default box is 584 wide at 640 wide screens even at scale 1; a wider line widens it.
        let width_scale = (screen_width / 320).max(scale).max(1);
        let default_width = (MESSAGE_TEXT_WIDTH * width_scale).min(screen_width);
        let text_y = match u32::try_from(origin.y) {
            Ok(y) => y
                .saturating_mul(scale)
                .saturating_add(MESSAGE_TEXT_INSET.1 * scale),
            Err(_) => screen_height.saturating_sub(MESSAGE_TEXT_FROM_BOTTOM * scale),
        }
        .max(padding + 1);
        let max_lines = screen_height.checked_sub(text_y)? / line.max(1);
        if max_lines == 0 {
            return None;
        }
        // Game.exe's message window never wraps on its own (its wrap flag is 0): lines break only
        // where the text does.
        let mut lines = wrap_lines(fonts, text, u32::MAX, &image_size, scale);
        // Every line is at least one line height tall.
        lines.truncate(max_lines as usize);
        let max_height = max_lines * line;
        let (laid_out, content) = loop {
            let laid_out = layout_with_images_scaled(
                fonts,
                &ExpandedText {
                    lines: lines.clone(),
                    ruby_size: text.ruby_size,
                },
                &image_size,
                scale,
            );
            let content = laid_out.height + message_spacing_px(fonts, scale).unsigned_abs();
            if content <= max_height || lines.len() <= 1 {
                break (laid_out, content);
            }
            lines.pop();
        };
        let wanted = default_width.max(laid_out.width).min(screen_width);
        let text_x = match u32::try_from(origin.x) {
            Ok(x) => x
                .saturating_mul(scale)
                .saturating_add(MESSAGE_TEXT_INSET.0 * scale),
            Err(_) => (screen_width - wanted) / 2,
        }
        .max(padding);
        let text_width = wanted.min(screen_width.saturating_sub(text_x));
        if text_width < base_text_size_px(fonts, scale) {
            return None;
        }
        let height = content.clamp(MIN_LINES.min(max_lines) * line, max_height) + 2 * padding;
        Some(Self {
            x: text_x - padding,
            y: text_y - padding - 1,
            width: text_width + 2 * padding,
            height,
            lines: lines.into_iter().map(|line| line.text).collect(),
            text: laid_out,
        })
    }

    /// The box for plain `text`, without icons or images.
    pub fn plain(
        fonts: &FontEngine,
        screen_width: u32,
        screen_height: u32,
        text: &str,
    ) -> Option<Self> {
        let lines = text
            .split('\n')
            .map(|line| TextLine::plain(line, Default::default()))
            .collect();
        let text = ExpandedText {
            lines,
            ..ExpandedText::default()
        };
        Self::new(fonts, screen_width, screen_height, &text, |_| None)
    }
}

/// The box of the message window [`render_message`] draws `text` in on a
/// `screen` of this size, as `(left, top, width, height)` in that screen's
/// pixels. `None` when the screen cannot fit the text.
pub fn message_window_rect(
    screen: (u32, u32),
    text: &ExpandedText,
    origin: MessageOrigin,
    style: WindowStyle<'_>,
) -> Option<(i32, i32, u32, u32)> {
    let layout = DialogLayout::anchored(
        style.fonts,
        screen,
        text,
        |image| image_size(style.images, image),
        (style.scale, origin),
    )?;
    Some((
        to_i32(layout.x),
        to_i32(layout.y),
        layout.width,
        layout.height,
    ))
}

/// Where the message text's first glyph is drawn: `origin` (the frame plus the confirmed
/// padding) moved by the calibrated correction of the typography fit
/// ([`CALIBRATED_MESSAGE_PADDING_X`], [`CALIBRATED_MESSAGE_PADDING_Y`], in logical pixels,
/// so `scale` times larger on a presentation surface). The frame, the wrap width and the
/// layout stay as confirmed; only the ink moves.
pub(super) fn calibrated_text_origin(origin: (i32, i32), scale: u32) -> (i32, i32) {
    shifted_origin(
        origin,
        (CALIBRATED_MESSAGE_PADDING_X, CALIBRATED_MESSAGE_PADDING_Y),
        scale,
    )
}

/// `origin` moved by `offset` logical pixels at presentation `scale`.
pub(super) fn shifted_origin(origin: (i32, i32), offset: (i32, i32), scale: u32) -> (i32, i32) {
    let scale = to_i32(scale.max(1));
    (
        origin.0.saturating_add(offset.0.saturating_mul(scale)),
        origin.1.saturating_add(offset.1.saturating_mul(scale)),
    )
}

/// Draws the message window for `text` over `dest`, and the continue icon
/// when `waiting` (the message waits for the confirm key): the skin's
/// `Text_Pause` frame where Game.exe puts it ([`continue_icon_position`]),
/// or without one a triangle at the window's bottom-right (hosts blink
/// it). It draws the text, rubies and icons only: the window behind them is
/// the game's picture. The text starts where [`MessageOrigin`]
/// says, by default at the bottom center.
pub fn render_dialog(
    dest: &mut FrameBuffer,
    text: &ExpandedText,
    waiting: Option<ContinueLook>,
    style: WindowStyle<'_>,
) {
    render_message(dest, text, (None, MessageOrigin::default()), waiting, style);
}

/// [`render_dialog`] with only what the message's typewriter has shown
/// (`None`: all of it) and the text started at `origin`
/// The window keeps the size of the whole text.
pub fn render_message(
    dest: &mut FrameBuffer,
    text: &ExpandedText,
    (shown, origin): (Option<Reveal>, MessageOrigin),
    waiting: Option<ContinueLook>,
    style: WindowStyle<'_>,
) {
    let (images, fonts) = (style.images, style.fonts);
    let Some(layout) = DialogLayout::anchored(
        fonts,
        (dest.width, dest.height),
        text,
        |image| image_size(images, image),
        (style.scale, origin),
    ) else {
        return;
    };
    let (x, y) = (to_i32(layout.x), to_i32(layout.y));
    let (right, bottom) = (
        to_i32(layout.x + layout.width - 1),
        to_i32(layout.y + layout.height - 1),
    );
    let padding = to_i32(DIALOG_PADDING * style.scale.max(1));
    let (text_x, text_y) = calibrated_text_origin((x + padding, y + padding + 1), style.scale);
    let (glyphs, icons) = layout.text.shown(shown);
    for icon in icons {
        if let Some(texture) = images.get(&icon.image) {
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
    for glyph in glyphs {
        let at = (text_x + glyph.x, text_y + glyph.y);
        let face_color = style.skin.text_color(glyph.style.font_color);
        let paint = fonts.paint_for(&glyph.style, face_color);
        fonts.draw_glyph_painted(dest, at, glyph.font, glyph.c, glyph.size, &paint);
    }
    // Each ruby in one pass, once its base is shown.
    for ruby in layout.text.shown_rubies(shown) {
        let color = style.skin.text_color(ruby.color);
        for (c, gx, gy) in ruby.glyphs() {
            fonts.draw_glyph(
                dest,
                (text_x + gx, text_y + gy),
                ruby.font,
                c,
                ruby.size,
                color,
            );
        }
    }

    let Some(waiting) = waiting else {
        return;
    };
    if let Some(pause) = &style.skin.pause {
        draw_continue_icon(dest, pause, style.skin.pause_frames, waiting, style.scale);
    } else {
        // A downward triangle: 5, 3, then 1 pixels wide.
        let size = to_i32(INDICATOR_SIZE.saturating_mul(style.scale.max(1)));
        let left = right - padding - size + 1;
        let top = bottom - padding - size / 2;
        for row in 0..=size / 2 {
            for col in row..size - row {
                dest.blend_pixel(left + col, top + row, DIALOG_TEXT);
            }
        }
    }
}

/// Draws frame `look.frame` of the continue icon `image` (`frames` frames
/// stacked) where Game.exe puts it, `scale` times larger on a presentation
/// surface: Game.exe multiplies the frame's size by the resolution
/// multiplier.
pub(super) fn draw_continue_icon(
    dest: &mut FrameBuffer,
    image: &Texture,
    frames: u32,
    look: ContinueLook,
    scale: u32,
) {
    let frames = frames.max(1);
    let frame_height = image.height / frames;
    let frame = look.frame.min(frames - 1);
    let scale = scale.max(1);
    let size = (
        image.width.saturating_mul(scale),
        frame_height.saturating_mul(scale),
    );
    let (x, y) = continue_icon_position((dest.width, dest.height), size, look.placement);
    image.blit_rect_stretched(
        dest,
        (
            x,
            y,
            x.saturating_add(to_i32(size.0)),
            y.saturating_add(to_i32(size.1)),
        ),
        Rect::new(0, frame * frame_height, image.width, frame_height),
        u8::MAX,
    );
}
