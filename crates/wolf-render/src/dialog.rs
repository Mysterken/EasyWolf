//! Message window overlay: a box across the bottom of the screen, the
//! message wrapped by character in the built-in font with its icons and images,
//! and the continue icon; the choice window.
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
//!
//! The dialog also draws Game.exe's continue icon, Data 0 `Text_Pause`, drawn
//! while the message waits for the confirm key
//! ([`continue_icon_position`], [`ContinueIconState`]), and the choice
//! window's placement, margins, cursor
//! box and fade
//! ([`ChoiceFade`]).
//!
//! The dialog draws the rubies of `\r[base,ruby]` over their base
//! ([`crate::text_layout`]) once the typewriter has shown the base, in their
//! `SysDataBase` type 12 "Text Colors" row ([`WindowSkin::text_colors`]).

use wolf_core::ChoiceColor;
use wolf_core::choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow};
use wolf_core::message::Reveal;
use wolf_core::picture::BlendMode;
use wolf_core::text_codes::{
    Align, DialogControl, ExpandedText, FormatCode, InlineImage, LayoutCode, TextLine, TextSpan,
};

use crate::color::Color;
use crate::font::GLYPH_SIZE;
use crate::font_engine::FontEngine;
use crate::framebuffer::FrameBuffer;
use crate::picture::{InlineImages, draw_window_image, image_size};
use crate::text_layout::{
    DEFAULT_ICON_SIZE, DEFAULT_LINE_SPACING, TextLayout, font_slot, layout_with_images_scaled,
};
use crate::texture::{Rect, Texture};
use crate::typography_constants::{CALIBRATED_MESSAGE_PADDING_X, CALIBRATED_MESSAGE_PADDING_Y};

/// Gap between the box and the screen edges.
pub const DIALOG_MARGIN: u32 = 4;
/// Gap between the box border and its text.
pub const DIALOG_PADDING: u32 = 6;

/// The size of the window's text before any `\f`: the base font size, `scale`
/// times larger in a window drawn at presentation size.
fn base_text_size(fonts: &FontEngine, scale: u32) -> i32 {
    fonts.scaled_layout_size(fonts.base_size(), scale_i32(scale))
}

/// Vertical advance per text line: the base font size and the line spacing
/// ([`message_spacing_px`]).
pub fn line_height(fonts: &FontEngine) -> i32 {
    line_height_scaled(fonts, 1)
}

/// [`line_height`] in a window drawn `scale` times larger: the font and the
/// spacing both scale.
fn line_height_scaled(fonts: &FontEngine, scale: u32) -> i32 {
    base_text_size(fonts, scale).saturating_add(message_spacing_px(fonts, scale))
}

/// What a line break of message text adds to the line height in a window
/// drawn `scale` times larger: settings byte 11 through the draw multiplier,
/// or the engine's constant where the executable is not confirmed.
fn message_spacing_px(fonts: &FontEngine, scale: u32) -> i32 {
    fonts.line_spacing_px(
        fonts.message_line_spacing(DEFAULT_LINE_SPACING),
        scale_i32(scale),
    )
}

fn line_height_px(fonts: &FontEngine, scale: u32) -> u32 {
    u32::try_from(line_height_scaled(fonts, scale)).unwrap_or(0)
}

fn base_text_size_px(fonts: &FontEngine, scale: u32) -> u32 {
    u32::try_from(base_text_size(fonts, scale)).unwrap_or(0)
}

fn scale_i32(scale: u32) -> i32 {
    i32::try_from(scale.max(1)).unwrap_or(i32::MAX)
}
/// The box is never shorter than this many lines.
pub const MIN_LINES: u32 = 3;
/// The width message text wraps at, before the presentation scale: the
/// inner 300-pixel message picture less 8 of clearance on the right
pub const MESSAGE_TEXT_WIDTH: u32 = 292;
/// Where the text starts in the message picture, from its left and top,
/// before the presentation scale.
pub const MESSAGE_TEXT_INSET: (u32, u32) = (0, 2);
/// The text's distance from the screen's bottom while system variable 2 is
/// -1, before the presentation scale: the 68-pixel picture less the inset.
pub const MESSAGE_TEXT_FROM_BOTTOM: u32 = 62;

/// Where the message text starts: system variables 1 and 2 "Message Window
/// X / Y", each -1 to place the text by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageOrigin {
    pub x: i32,
    pub y: i32,
}

impl Default for MessageOrigin {
    fn default() -> Self {
        Self { x: -1, y: -1 }
    }
}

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
/// with, and the colors of type 12 "Text Colors".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowSkin {
    /// Data 1 "Choice Window" (`SystemFile/WindowBase.png`).
    pub window: Option<Texture>,
    /// Data 2 "Choice Cursor" (`SystemFile/CursorBase.png`), its frames
    /// stacked.
    pub cursor: Option<Texture>,
    /// Data 2's "Vertical Divisions", at least 1.
    pub cursor_frames: u32,
    /// Data 0 `Text_Pause` (`SystemFile/Text_Pause.png`), the continue
    /// icon, its frames stacked.
    pub pause: Option<Texture>,
    /// Data 0's "Vertical Divisions", at least 1.
    pub pause_frames: u32,
    /// Type 12 "Text Colors", by row (the rubies' row 13, `\cR[n]` row
    /// `n`); a row not here draws in [`DIALOG_TEXT`].
    pub text_colors: Vec<Color>,
}

impl WindowSkin {
    /// The color of row `row` of type 12 "Text Colors".
    pub fn text_color(&self, row: i32) -> Color {
        usize::try_from(row)
            .ok()
            .and_then(|row| self.text_colors.get(row))
            .copied()
            .unwrap_or(DIALOG_TEXT)
    }
}

/// What the message and choice windows are drawn with.
#[derive(Debug, Clone, Copy)]
pub struct WindowStyle<'a> {
    pub skin: &'a WindowSkin,
    /// The texts' icons (`\i[n]`) and images (`\img[path]`).
    pub images: &'a InlineImages,
    /// The fonts the texts are measured and drawn with.
    pub fonts: &'a FontEngine,
    /// How many times larger than the game's logical resolution the screen
    /// drawn on is (1: the logical screen). Game.exe draws its windows and
    /// text at the window's resolution, not in the 2x upscaled scene:
    /// margins, paddings and placements scale with
    /// it, the font does not.
    pub scale: u32,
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

/// The continue icon's animation, stepped every frame by the message
/// window's update: a counter modulo 5 x frames;
/// frame `counter / 5` is drawn, each for 5 frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContinueIconState {
    counter: u32,
}

impl ContinueIconState {
    /// One frame for an icon of `frames` frames (`(counter + 1) % (5 x
    /// frames)`).
    pub fn step(&mut self, frames: u32) {
        self.counter = (self.counter + 1) % (FRAME_TICKS * frames.max(1));
    }

    /// The frame shown, `0..frames`.
    pub fn frame(&self, frames: u32) -> u32 {
        (self.counter / FRAME_TICKS).min(frames.max(1) - 1)
    }
}

/// The system variables that place the continue icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinueIconPlacement {
    /// System variable 2 "Message Window Y" (-1: the icon sits on the
    /// screen's bottom).
    pub window_y: i32,
    /// System variable 5 "Message Continue Icon X": the icon's center.
    pub x: i32,
    /// System variable 6 "Message Continue Icon Y", added to system
    /// variable 2 when that is not -1.
    pub y: i32,
}

impl ContinueIconPlacement {
    /// The placement on a screen `scale` times the logical one: the
    /// coordinates scale, the automatic marker -1 stays.
    #[must_use]
    pub fn scaled(self, scale: u32) -> Self {
        let scale = to_i32(scale.max(1));
        Self {
            window_y: if self.window_y == -1 {
                -1
            } else {
                self.window_y.saturating_mul(scale)
            },
            x: self.x.saturating_mul(scale),
            y: self.y.saturating_mul(scale),
        }
    }
}

/// The continue icon drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinueLook {
    pub placement: ContinueIconPlacement,
    /// [`ContinueIconState::frame`].
    pub frame: u32,
}

/// Top-left of a `frame` (width, height) continue icon on a `screen`
/// (multiplier 1): centered on system variable 5; at the
/// screen's bottom while system variable 2 is -1, else at Sys 2 + Sys 6
/// kept within `0..=screen height - frame height / 2` (0 when that is
/// negative). System variable 1 is not read.
pub fn continue_icon_position(
    screen: (u32, u32),
    frame: (u32, u32),
    placement: ContinueIconPlacement,
) -> (i32, i32) {
    let (screen_height, (frame_width, frame_height)) = (to_i32(screen.1), frame);
    let x = placement.x.wrapping_sub(to_i32(frame_width / 2));
    let y = if placement.window_y == -1 {
        screen_height.wrapping_sub(to_i32(frame_height))
    } else {
        let lowest = screen_height.wrapping_sub(to_i32(frame_height / 2));
        placement
            .window_y
            .wrapping_add(placement.y)
            .min(lowest)
            .max(0)
    };
    (x, y)
}

/// The choice window's fade and whether it is drawn, stepped every frame after the events.
///
/// When choices open, system variable 14 "Show Choice
/// Window?" 0 hides the window and clears the opacity, 1 shows it (other
/// values keep the last setting). While choices are shown with the window
/// the opacity rises by 64 a frame to 255, else it falls by 60 to 0.
/// Closing the choices stops the drawing at once
/// (Game.exe clears the opacity), so the fall shows only as a lower start
/// when choices open again within 5 frames. The cursor waits for the full
/// opacity while the window is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChoiceFade {
    opacity: u8,
    window: bool,
    open: bool,
}

/// Opacity steps of [`ChoiceFade`].
const FADE_IN: u8 = 64;
const FADE_OUT: u8 = 60;

impl ChoiceFade {
    /// One frame: `open` while choices are shown; `show_window` is system
    /// variable 14.
    pub fn step(&mut self, open: bool, show_window: i32) {
        if open && !self.open {
            match show_window {
                0 => (self.window, self.opacity) = (false, 0),
                1 => self.window = true,
                _ => {}
            }
        }
        self.open = open;
        self.opacity = if open && self.window {
            self.opacity.saturating_add(FADE_IN)
        } else {
            self.opacity.saturating_sub(FADE_OUT)
        };
    }

    /// The window's and its text's opacity.
    pub fn opacity(&self) -> u8 {
        self.opacity
    }

    /// Whether the cursor is drawn: without the window always, else once
    /// the window has faded in.
    pub fn cursor_shown(&self) -> bool {
        !self.window || self.opacity == u8::MAX
    }
}

/// How the choice window is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceLook {
    pub cursor: CursorLook,
    /// [`ChoiceFade::opacity`].
    pub opacity: u8,
    /// [`ChoiceFade::cursor_shown`].
    pub cursor_shown: bool,
}

impl Default for ChoiceLook {
    fn default() -> Self {
        Self {
            cursor: CursorLook::default(),
            opacity: u8::MAX,
            cursor_shown: true,
        }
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
    /// their height (`image_size`, see [`layout_with_images`]); the layout codes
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
    /// -1. It wraps at [`MESSAGE_TEXT_WIDTH`], however many lines it has.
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
        // A 640 wide game wraps at 584 even at scale 1.
        let width_scale = (screen_width / 320).max(scale).max(1);
        let wanted = (MESSAGE_TEXT_WIDTH * width_scale).min(screen_width);
        let text_x = match u32::try_from(origin.x) {
            Ok(x) => x
                .saturating_mul(scale)
                .saturating_add(MESSAGE_TEXT_INSET.0 * scale),
            Err(_) => (screen_width - wanted) / 2,
        }
        .max(padding);
        let text_y = match u32::try_from(origin.y) {
            Ok(y) => y
                .saturating_mul(scale)
                .saturating_add(MESSAGE_TEXT_INSET.1 * scale),
            Err(_) => screen_height.saturating_sub(MESSAGE_TEXT_FROM_BOTTOM * scale),
        }
        .max(padding + 1);
        let text_width = wanted.min(screen_width.saturating_sub(text_x));
        let max_lines = screen_height.checked_sub(text_y)? / line.max(1);
        if text_width < base_text_size_px(fonts, scale) || max_lines == 0 {
            return None;
        }
        let mut lines = wrap_lines(fonts, text, text_width, &image_size, scale);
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

/// A piece of a line being wrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    /// A character and its advance.
    Char(char, u32),
    /// An icon or image that loaded, and its width.
    Image(InlineImage, u32),
    /// `\isize`, no width.
    IconSize(i32),
    /// A message control, no width.
    Control(DialogControl),
    /// A ruby and its base, kept on one row, and the width of the wider.
    Ruby {
        base: String,
        ruby: String,
        width: u32,
    },
    /// `\font[n]`, no width.
    Font(i32),
    /// `\cR`, no width.
    RubyColor(i32),
    /// `\fR`, no width.
    RubySize(i32),
    /// A code that sizes, paints or spaces the characters after it (`\f`, `\f+`,
    /// `\E`, `\wE`, `\cE`, `\sh+`, `\cS`, `\A+` and their kin, and the layout
    /// codes `\space`, `\-`, `\m`, `\ax`, `\ay`, `\mx`, `\my`), no width.
    Style(TextSpan),
}

impl Piece {
    fn width(&self) -> u32 {
        match self {
            Self::Char(_, width) | Self::Ruby { width, .. } => *width,
            Self::Image(_, width) => *width,
            Self::IconSize(_)
            | Self::Control(_)
            | Self::RubyColor(_)
            | Self::RubySize(_)
            | Self::Style(_)
            | Self::Font(_) => 0,
        }
    }
}

/// The lines of `text` wrapped to `width` pixels as [`wrap_text`] wraps
/// characters (each as wide as its font's advance at the base size, the
/// sub-font `\font[n]` selected), icons and images as wide as their image
/// (`\isize` applied), and rubies as wide as the wider of base and ruby
/// (`\fR` applied), left aligned. A character is as wide as the font and
/// size the codes before it chose: `\font`, `\f` and `\f+`.
/// Icons and images that did not load and the format codes other than
/// `\cR`, `\fR`, `\font` and the color, border, shadow and smoothing codes
/// are left out. The layout codes are kept, with no width, for the layout
/// to apply: wrapping measures the characters as if they had no effect.
fn wrap_lines(
    fonts: &FontEngine,
    text: &ExpandedText,
    width: u32,
    image_size: &impl Fn(&InlineImage) -> Option<(u32, u32)>,
    scale: u32,
) -> Vec<TextLine> {
    let scale = scale_i32(scale);
    let mut size = fonts.scaled_layout_size(fonts.base_size(), scale);
    let mut percent = DEFAULT_ICON_SIZE;
    let mut ruby_size = None;
    let mut slot = 0;
    let mut lines = Vec::new();
    for line in &text.lines {
        let mut pieces = Vec::new();
        for span in &line.spans {
            match span {
                TextSpan::Text(text) => pieces.extend(
                    text.chars()
                        .map(|c| Piece::Char(c, advance_px(fonts, slot, c, size))),
                ),
                TextSpan::Ruby { base, ruby } => {
                    let ruby_size = ruby_size.unwrap_or((size / 2).max(1));
                    let base_width = fonts.text_width(slot, base, size);
                    let ruby_width = fonts.text_width(slot, ruby, ruby_size);
                    pieces.push(Piece::Ruby {
                        base: base.clone(),
                        ruby: ruby.clone(),
                        width: u32::try_from(base_width.max(ruby_width)).unwrap_or(0),
                    });
                }
                &TextSpan::Control(control) => pieces.push(Piece::Control(control)),
                &TextSpan::Format(FormatCode::RubyColor(row)) => pieces.push(Piece::RubyColor(row)),
                &TextSpan::Format(FormatCode::RubyFontSize(size)) => {
                    ruby_size = Some(size.saturating_mul(scale));
                    pieces.push(Piece::RubySize(size));
                }
                &TextSpan::Format(FormatCode::Font(n)) => {
                    slot = font_slot(n);
                    pieces.push(Piece::Font(n));
                }
                &TextSpan::Format(FormatCode::FontSizeUp(delta)) => {
                    size = fonts.scaled_layout_size((size / scale).saturating_add(delta), scale);
                    pieces.push(Piece::Style(span.clone()));
                }
                TextSpan::Format(
                    FormatCode::Color(_)
                    | FormatCode::Border(_)
                    | FormatCode::BorderWidth(_)
                    | FormatCode::BorderColor(_)
                    | FormatCode::Shadow(_)
                    | FormatCode::ShadowColor(_)
                    | FormatCode::AntiAlias(_),
                ) => pieces.push(Piece::Style(span.clone())),
                &TextSpan::Code(LayoutCode::FontSize(new)) => {
                    size = fonts.scaled_layout_size(new, scale);
                    pieces.push(Piece::Style(span.clone()));
                }
                TextSpan::Image(image) => {
                    if let Some((w, _)) = image_size(image) {
                        let scaled = i64::from(w) * i64::from(percent.max(0)) / 100;
                        let scaled = u32::try_from(scaled).unwrap_or(0);
                        let scaled = scaled.saturating_mul(scale.unsigned_abs());
                        pieces.push(Piece::Image(image.clone(), scaled));
                    }
                }
                &TextSpan::Code(LayoutCode::IconSize(size)) => {
                    percent = size;
                    pieces.push(Piece::IconSize(size));
                }
                // The layout codes that move the pen or set the spacing (`\space`, `\-`,
                // `\m`, `\ax`, `\ay`, `\mx`, `\my`) have no width here: they ride along to
                // the layout, which applies them.
                TextSpan::Code(_) => pieces.push(Piece::Style(span.clone())),
                TextSpan::Format(_) => {}
            }
        }
        for row in wrap_pieces(pieces, width) {
            lines.push(text_line(&row));
        }
    }
    lines
}

/// The advance of `c` in `slot` at `size`, never negative.
fn advance_px(fonts: &FontEngine, slot: usize, c: char, size: i32) -> u32 {
    u32::try_from(fonts.advance(slot, c, size)).unwrap_or(0)
}

/// `pieces` broken into rows of at most `width` pixels, each break right
/// before the piece that overflows (at least one piece a row). Game.exe adds
/// each character's advance to the line and breaks when the sum passes the
/// window's width; it never looks back for a
/// space.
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
        let end = fits.max(1);
        rows.push(rest[..end].to_vec());
        rest.drain(..end);
    }
}

/// The text line of a wrapped row.
fn text_line(row: &[Piece]) -> TextLine {
    let mut line = TextLine::default();
    for piece in row {
        match *piece {
            Piece::Ruby {
                ref base, ref ruby, ..
            } => {
                line.text.push_str(base);
                line.spans.push(TextSpan::Ruby {
                    base: base.clone(),
                    ruby: ruby.clone(),
                });
            }
            Piece::RubyColor(row) => line
                .spans
                .push(TextSpan::Format(FormatCode::RubyColor(row))),
            Piece::RubySize(size) => line
                .spans
                .push(TextSpan::Format(FormatCode::RubyFontSize(size))),
            Piece::Font(n) => line.spans.push(TextSpan::Format(FormatCode::Font(n))),
            Piece::Char(c, _) => {
                line.text.push(c);
                match line.spans.last_mut() {
                    Some(TextSpan::Text(text)) => text.push(c),
                    _ => line.spans.push(TextSpan::Text(c.to_string())),
                }
            }
            Piece::Image(ref image, _) => line.spans.push(TextSpan::Image(image.clone())),
            Piece::IconSize(size) => line.spans.push(TextSpan::Code(LayoutCode::IconSize(size))),
            Piece::Control(control) => line.spans.push(TextSpan::Control(control)),
            Piece::Style(ref span) => line.spans.push(span.clone()),
        }
    }
    line
}

/// Splits `text` at newlines, then wraps each line to at most `columns`
/// characters, breaking before the character that overflows. Spaces are
/// kept.
pub fn wrap_text(text: &str, columns: usize) -> Vec<String> {
    let width = u32::try_from(columns.max(1))
        .unwrap_or(u32::MAX)
        .saturating_mul(GLYPH_SIZE);
    text.split('\n')
        .flat_map(|line| {
            wrap_pieces(
                line.chars().map(|c| Piece::Char(c, GLYPH_SIZE)).collect(),
                width,
            )
        })
        .map(|row| text_line(&row).text)
        .collect()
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
fn calibrated_text_origin(origin: (i32, i32), scale: u32) -> (i32, i32) {
    shifted_origin(
        origin,
        (CALIBRATED_MESSAGE_PADDING_X, CALIBRATED_MESSAGE_PADDING_Y),
        scale,
    )
}

/// `origin` moved by `offset` logical pixels at presentation `scale`.
fn shifted_origin(origin: (i32, i32), offset: (i32, i32), scale: u32) -> (i32, i32) {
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
fn draw_continue_icon(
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

/// The selected row without a cursor image.
pub const CHOICE_HIGHLIGHT: Color = Color::rgba(255, 255, 255, 56);
/// The most the cursor reaches past the text on each side, in
/// presentation pixels: Game.exe divides it by the multiplier before its
/// vertices are multiplied back, so it does not scale.
const CURSOR_MAX_MARGIN: i32 = 4;
/// Pixels the cursor reaches above and below its row, fixed in
/// presentation pixels like [`CURSOR_MAX_MARGIN`].
const CURSOR_OVERHANG: i32 = 3;
/// The legacy (below 2.30) choice window's frame around its text, in all, per
/// axis, before the presentation scale.
const LEGACY_FRAME: u32 = 26;
/// How far inside the legacy window's right edge its cursor bar ends.
const LEGACY_BAR_RIGHT: i32 = 9;

/// `n * tile / 10` in integer arithmetic: the legacy window's tile-size
/// fractions (`4 T / 10` is 12 at tile 32).
fn legacy_tenths(tile: i32, n: i32) -> i32 {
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
/// center) and `Y = Sys 4` (-1: the center less `H / 2`), the text at `(X +
/// 4 T / 10 + 2, Y + 4 T / 10 + 2)`; the margins play no part.
/// Its cursor bar is [`Self::cursor_box`]'s legacy branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceLayout {
    /// The window: left, top, width, height.
    pub window: (i32, i32, u32, u32),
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
    row_places: Vec<(Align, u32)>,
    /// Left margin as placed: Sys 26.
    margin_x: i32,
    /// The tile size and presentation scale of a window sized below 2.30.
    legacy: Option<(i32, i32)>,
    /// Distance between rows, and the height of the text on them.
    row_pitch: i32,
    text_height: u32,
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
        (screen_width, screen_height): (u32, u32),
        options: &[String],
        cursor: usize,
        placement: ChoicePlacement,
        scale: u32,
    ) -> Option<Self> {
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
        let cell = base_text_size_px(fonts, scale);
        let spacing = fonts
            .line_spacing_px(placement.separation.max(0), to_i32(scale.max(1)))
            .unsigned_abs();
        let pitch = cell.saturating_add(spacing);
        let max_rows = (screen_height.checked_sub(frame_y)? + spacing) / pitch.max(1);
        if max_width < cell || max_rows == 0 || options.is_empty() {
            return None;
        }
        let options: Vec<(Align, String)> = options.iter().map(|o| split_align(o)).collect();
        let longest = options
            .iter()
            .map(|(_, o)| u32::try_from(fonts.text_width(0, o, to_i32(cell))).unwrap_or(0))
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
            .map(|(align, o)| (*align, fit_width(fonts, o, width, to_i32(cell))))
            .unzip();
        let row_places = aligns
            .into_iter()
            .zip(&rows)
            .map(|(align, row)| {
                let used = fonts.text_width(0, row, to_i32(cell));
                (align, u32::try_from(used).unwrap_or(0))
            })
            .collect();
        let height = (shown * pitch).saturating_sub(spacing);
        let (w, h) = (to_i32(width), to_i32(height));
        let size = |text: i32, margin: i32| {
            u32::try_from(text.saturating_add(margin.saturating_mul(2))).unwrap_or(0)
        };
        let (window, text) = match placement.legacy_tile {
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
                let top = match placement.y {
                    -1 => placement.center.1.wrapping_sub(full_h / 2),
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
        };
        Some(Self {
            window,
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
        let row_top = self
            .row_pitch
            .saturating_mul(i32::try_from(row).unwrap_or(i32::MAX));
        let width = to_i32(self.text_width).saturating_add(margin.saturating_mul(2));
        (
            (
                self.text.0.wrapping_sub(margin),
                self.text.1 - overhang + row_top,
            ),
            (
                u32::try_from(width).unwrap_or(0),
                self.text_height + 2 * overhang.unsigned_abs(),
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
    /// (the text's margin is added by the hit test).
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
            .map(|row| ChoiceHitRow {
                option: self.first + row,
                offset: self
                    .row_pitch
                    .saturating_mul(i32::try_from(row).unwrap_or(i32::MAX))
                    / scale,
                height: to_i32(self.text_height) / scale,
            })
            .collect();
        ChoiceHitLayout {
            form,
            x: x / scale,
            y: self.window.1 / scale,
            width: width / scale,
            rows,
        }
    }

    /// The cursor bar of a window sized below 2.30, for
    /// tile size `tile` on a screen `scale` times the logical one, with `T`
    /// the tile size and `sz` 2 for 40, 1 for 32, else 0:
    /// - left `X + 2 T / 10 + 4 T / 10 - 8`;
    /// - right `X + W - 9` (the measured the v2 game bar; the trace's formula
    ///   `X + W - 4 T / 10 - 9` gives 12 pixels less at tile 32);
    /// - top `Y + rowTop + 4 T / 10`, one more when `sz` is 0;
    /// - bottom `Y + rowTop + rowH + 4 T / 10 + 3`.
    fn legacy_cursor_box(&self, row: usize, tile: i32, scale: i32) -> ((i32, i32), (u32, u32)) {
        let (x, y, width, _) = self.window;
        let at = |n: i32| n.saturating_mul(scale);
        let inset = legacy_tenths(tile, 4);
        let row_top = self
            .row_pitch
            .saturating_mul(i32::try_from(row).unwrap_or(i32::MAX));
        let left = x.saturating_add(at(legacy_tenths(tile, 2) + inset - 8));
        let right = x
            .saturating_add(to_i32(width))
            .saturating_sub(at(LEGACY_BAR_RIGHT));
        let top = y
            .saturating_add(row_top)
            .saturating_add(at(inset + i32::from(tile != 32 && tile != 40)));
        let bottom = y
            .saturating_add(row_top)
            .saturating_add(to_i32(self.text_height))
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

/// Draws the choice window over `dest` as `look` says: the window and its
/// options at the fade's opacity, then the row at `cursor` covered by the
/// cursor image, or without one highlighted. Every option is drawn in the default color
/// ([`render_choices_colored`] draws their `\c[n]` colors).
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
    let fonts = style.fonts;
    let Some(layout) = ChoiceLayout::scaled(
        fonts,
        (dest.width, dest.height),
        options,
        cursor,
        placement,
        style.scale,
    ) else {
        return;
    };
    if look.opacity > 0 {
        let (x, y, width, height) = layout.window;
        draw_window_faded(
            dest,
            style.skin,
            (x, y),
            (width, height),
            (look.opacity, style.scale),
        );
    }
    // Game.exe draws the choice text at full opacity whatever the window's:
    // with system variable 14 at 0 there is none.
    let text_color = DIALOG_TEXT;
    for (row, (index, line)) in (0..).zip((layout.first..).zip(&layout.rows)) {
        if index == cursor && look.cursor_shown {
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
        let row_y = layout.text.1 + layout.row_pitch * i32::try_from(row).unwrap_or(0);
        if text_color.a > 0 {
            let size = to_i32(layout.text_height);
            let runs = colors.get(index).map_or(&[][..], Vec::as_slice);
            let mut pen = layout.row_x(row);
            for (at, c) in line.chars().enumerate() {
                // The last code at or before this character holds.
                let color = runs
                    .iter()
                    .rfind(|run| run.from <= at)
                    .map_or(text_color, |run| style.skin.text_color(run.row));
                fonts.draw_glyph(dest, (pen, row_y), 0, c, size, color);
                pen = pen.saturating_add(fonts.advance(0, c, size));
            }
        }
    }
}

/// `option` without its `<L>`, `<C>` and `<R>` tags, and the alignment the
/// last of them asks for (left without any).
fn split_align(option: &str) -> (Align, String) {
    const TAGS: [(&str, Align); 3] = [
        ("<L>", Align::Left),
        ("<C>", Align::Center),
        ("<R>", Align::Right),
    ];
    let mut align = Align::Left;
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
fn fit_width(fonts: &FontEngine, text: &str, width: u32, size: i32) -> String {
    let mut used = 0u32;
    text.chars()
        .take_while(|&c| {
            used = used.saturating_add(advance_px(fonts, 0, c, size));
            used <= width
        })
        .collect()
}

/// Draws frame `look.frame` of the cursor `image` (`frames` frames
/// stacked) as a window over `row_box`.
fn draw_cursor(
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
fn draw_highlight(dest: &mut FrameBuffer, ((x, y), (w, h)): ((i32, i32), (u32, u32))) {
    for py in y..y.saturating_add(to_i32(h)) {
        for px in x..x.saturating_add(to_i32(w)) {
            dest.blend_pixel(px, py, CHOICE_HIGHLIGHT);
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
#[allow(clippy::too_many_arguments)]
pub fn render_text_entry(
    dest: &mut FrameBuffer,
    fonts: &FontEngine,
    hint: &str,
    text: &str,
    cursor: usize,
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
    // The text scrolls to keep a pixel for the cursor at its end.
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let width_of = |chars: &[char]| {
        chars
            .iter()
            .map(|&c| advance_px(fonts, 0, c, size))
            .fold(0u32, u32::saturating_add)
    };
    let first = (0..=cursor)
        .find(|&first| width_of(&chars[first..cursor]) < avail)
        .unwrap_or(cursor);
    let rest: String = chars[first..].iter().collect();
    let shown = fit_width(fonts, &rest, avail, size);
    let line_y = y + padding + to_i32(line) + 1;
    fonts.draw_text(dest, (x + padding, line_y), &shown, size, DIALOG_TEXT);
    if show_cursor {
        let cursor_x = x + padding + to_i32(width_of(&chars[first..cursor]));
        for row in -1..size + 1 {
            dest.blend_pixel(cursor_x, line_y + row, DIALOG_TEXT);
        }
    }
}

/// Draws a window of `size` at `at`: the skin's window image as a 3 x 3
/// window, or without one a black 1-pixel frame, a white one inside it,
/// and a translucent blue middle.
pub fn draw_window(
    dest: &mut FrameBuffer,
    skin: &WindowSkin,
    at: (i32, i32),
    size: (u32, u32),
    scale: u32,
) {
    draw_window_faded(dest, skin, at, size, (u8::MAX, scale));
}

/// Draws a window like [`draw_window`] at `opacity`, its image's corners
/// `scale` times their size.
fn draw_window_faded(
    dest: &mut FrameBuffer,
    skin: &WindowSkin,
    at: (i32, i32),
    size: (u32, u32),
    (opacity, scale): (u8, u32),
) {
    if let Some(image) = &skin.window {
        let whole = Rect::new(0, 0, image.width, image.height);
        draw_window_image(
            dest,
            image,
            whole,
            at,
            size,
            (opacity, BlendMode::Normal),
            scale,
        );
        return;
    }
    let faded = |color: Color| Color {
        a: u8::try_from(u32::from(color.a) * u32::from(opacity) / 255).unwrap_or(u8::MAX),
        ..color
    };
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
            dest.blend_pixel(px, py, faded(color));
        }
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{bitmap_fonts as bitmap, vector_fonts};
    use pretty_assertions::assert_eq;
    use wolf_core::system_info::LineSpacing;
    use wolf_core::text_codes::expand;

    #[test]
    fn the_calibrated_origin_moves_by_the_offset_times_the_scale() {
        assert_eq!(shifted_origin((10, 20), (2, -1), 1), (12, 19));
        assert_eq!(shifted_origin((10, 20), (2, -1), 3), (16, 17));
        // A scale of 0 is read as 1, as the padding's is.
        assert_eq!(shifted_origin((10, 20), (2, -1), 0), (12, 19));
        assert_eq!(shifted_origin((i32::MAX, 0), (5, 0), 2), (i32::MAX, 0));
    }

    #[test]
    fn the_shipped_calibration_leaves_the_traced_origin() {
        // Until a fit against authentic captures says otherwise.
        assert_eq!(calibrated_text_origin((14, 9), 2), (14, 9));
    }

    const GREEN: Color = Color::rgb(0, 200, 0);
    const NO_SKIN: WindowSkin = WindowSkin {
        window: None,
        cursor: None,
        cursor_frames: 1,
        pause: None,
        pause_frames: 1,
        text_colors: Vec::new(),
    };
    /// [`NO_SKIN`], borrowed for any lifetime.
    static PLAIN_SKIN: WindowSkin = NO_SKIN;
    /// The Sample Game's defaults: Sys 2 -1, Sys 5 160, Sys 6 68.
    const WAITING: ContinueLook = ContinueLook {
        placement: ContinueIconPlacement {
            window_y: -1,
            x: 160,
            y: 68,
        },
        frame: 0,
    };

    fn text(raw: &str) -> ExpandedText {
        expand(raw, |_, _| None)
    }

    /// The 8-pixel bitmap fonts, for the life of the test.
    fn fonts() -> &'static FontEngine {
        Box::leak(Box::new(bitmap()))
    }

    fn plain_style(images: &InlineImages) -> WindowStyle<'_> {
        WindowStyle {
            skin: &PLAIN_SKIN,
            images,
            fonts: fonts(),
            scale: 1,
        }
    }

    fn no_images() -> InlineImages {
        InlineImages::new()
    }

    fn solid(width: u32, height: u32, color: Color) -> Texture {
        Texture::from_rgba(width, height, vec![color; (width * height) as usize]).unwrap()
    }

    #[test]
    fn wraps_before_the_overflowing_character_and_at_newlines() {
        // Game.exe breaks before the character that overflows, never at an
        // earlier space: a leading space stays.
        assert_eq!(
            wrap_text("Hey there, I am Yuichi!", 10),
            vec!["Hey there,", " I am Yuic", "hi!"]
        );
        assert_eq!(wrap_text("a\n\n  b", 10), vec!["a", "", "  b"]);
        assert_eq!(wrap_text("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap_text("abcd efg", 4), vec!["abcd", " efg"]);
        assert_eq!(wrap_text("", 4), vec![""]);
        assert_eq!(wrap_text("ab", 0), vec!["a", "b"]);
        // Columns count characters, not bytes.
        assert_eq!(wrap_text("→→→ é", 3), vec!["→→→", " é"]);
    }

    #[test]
    fn lays_out_at_the_bottom_of_the_screen() {
        let layout = DialogLayout::plain(&bitmap(), 320, 240, "Welcome!").unwrap();
        // The text is 292 px wide, centered, and starts 62 px above the
        // bottom edge (system variables 1 and 2 at -1): the box is
        // the text and a padding of 6, 3 lines minimum (30 + 12 px tall).
        assert_eq!(
            (layout.x, layout.y, layout.width, layout.height),
            (8, 171, 304, 42)
        );
        assert_eq!(layout.lines, vec!["Welcome!"]);
        // 36 columns of 8 px.
        let long = "x".repeat(80);
        let layout = DialogLayout::plain(&bitmap(), 320, 240, &long).unwrap();
        assert_eq!(
            layout.lines.iter().map(String::len).collect::<Vec<_>>(),
            [36, 36, 8]
        );
        // Taller text grows the box, down to the screen's bottom: 6 lines.
        let layout = DialogLayout::plain(&bitmap(), 320, 240, &"x\n".repeat(50)).unwrap();
        assert_eq!((layout.y, layout.height, layout.lines.len()), (171, 72, 6));
    }

    #[test]
    fn skips_screens_too_small_for_text() {
        // The text starts a padding in: 13 - 6 pixels fit no character.
        assert_eq!(DialogLayout::plain(&bitmap(), 13, 240, "x"), None);
        assert_eq!(DialogLayout::plain(&bitmap(), 320, 7, "x"), None);
        // One column, one line: "xy" wraps to two lines, one of which fits.
        let tiny = DialogLayout::plain(&bitmap(), 21, 20, "xy").unwrap();
        assert_eq!((tiny.width, tiny.height), (27, 22));
        assert_eq!(tiny.lines, vec!["x"]);
        let mut fb = FrameBuffer::new(10, 10);
        render_dialog(
            &mut fb,
            &text("x"),
            Some(WAITING),
            plain_style(&no_images()),
        );
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn draws_box_text_and_indicator() {
        let mut fb = FrameBuffer::new(320, 240);
        fb.clear(GREEN);
        render_dialog(
            &mut fb,
            &text("I"),
            Some(WAITING),
            plain_style(&no_images()),
        );
        // The message draws no window of its own (the Base System's picture
        // does): the green scene shows through where a frame was,
        // the box being (8, 171) to (311, 212).
        let fill = GREEN;
        for (x, y) in [(8, 171), (311, 212), (9, 172), (310, 200), (200, 190)] {
            assert_eq!(fb.get_pixel(x, y), Some(fill), "({x}, {y})");
        }
        // 'I' row 0 is 0x1E (columns 1..=4) at (14, 178).
        let text_row: Vec<bool> = (14..22)
            .map(|x| fb.get_pixel(x, 178) == Some(DIALOG_TEXT))
            .collect();
        assert_eq!(
            text_row,
            [false, true, true, true, true, false, false, false]
        );
        // Without Text_Pause: the triangle's tip, 1 px, above the bottom
        // padding.
        let tip = (311 - 6 - 2, 212 - 6);
        assert_eq!(fb.get_pixel(tip.0, tip.1), Some(DIALOG_TEXT));
        assert_eq!(fb.get_pixel(tip.0 + 1, tip.1), Some(fill));

        let mut hidden = FrameBuffer::new(320, 240);
        hidden.clear(GREEN);
        render_dialog(&mut hidden, &text("I"), None, plain_style(&no_images()));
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
        draw_window(&mut fb, &skin, (4, 194), (312, 42), 1);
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

        // At presentation scale 2 the corners are 12 pixels.
        let mut fb = FrameBuffer::new(320, 240);
        draw_window(&mut fb, &skin, (4, 194), (312, 42), 2);
        let at = |x, y| fb.get_pixel(x, y).unwrap();
        assert_eq!(at(15, 205), cell(0, 0));
        assert_eq!(at(16, 194), cell(0, 1));
        assert_eq!(at(4, 206), cell(1, 0));
        assert_eq!(at(315, 235), cell(2, 2));
    }

    #[test]
    fn rubies_draw_over_their_base_in_their_text_color() {
        // Row 13 (the default) red, row 2 green: "a" at (10, 201), its ruby
        // a line's glyph above it, drawn once "a" shows.
        let red = Color::rgb(255, 0, 0);
        let skin = WindowSkin {
            text_colors: [vec![DIALOG_TEXT; 13], vec![red]].concat(),
            ..NO_SKIN
        };
        assert_eq!(skin.text_color(2), DIALOG_TEXT);
        assert_eq!(skin.text_color(13), red);
        assert_eq!(skin.text_color(-1), DIALOG_TEXT, "no such row");
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let ruby_pixels = |fb: &FrameBuffer, color: Color| {
            (18..26)
                .flat_map(|x| (170..178).map(move |y| (x, y)))
                .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
                .count()
        };
        let draw = |raw: &str, chars: usize| {
            let mut fb = FrameBuffer::new(320, 240);
            let shown = Reveal { chars, images: 0 };
            render_message(
                &mut fb,
                &text(raw),
                (Some(shown), MessageOrigin::default()),
                None,
                style,
            );
            fb
        };
        assert_eq!(ruby_pixels(&draw("\\r[a,b]", 0), red), 0, "not yet");
        assert!(ruby_pixels(&draw("\\r[a,b]", 1), red) > 0);
        let mut green = skin.clone();
        green.text_colors[2] = GREEN;
        let mut fb = FrameBuffer::new(320, 240);
        let style = WindowStyle {
            skin: &green,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        render_dialog(&mut fb, &text("\\cR[2]\\r[a,b]"), None, style);
        assert!(ruby_pixels(&fb, GREEN) > 0);
        assert_eq!(ruby_pixels(&fb, red), 0);
    }

    #[test]
    fn color_codes_paint_the_glyphs_after_them() {
        // `\c[1]` is row 1 of the text colors, `\c[0]` the first.
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let skin = WindowSkin {
            text_colors: vec![DIALOG_TEXT, red],
            ..NO_SKIN
        };
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let count = |raw: &str, color: Color| {
            let mut fb = FrameBuffer::new(320, 240);
            render_dialog(&mut fb, &text(raw), None, style);
            fb.pixels.iter().filter(|&&p| p == color).count()
        };
        assert!(count("I", DIALOG_TEXT) > 0);
        assert_eq!(count("I", red), 0);
        assert!(count("\\c[1]I", red) > 0);
        assert_eq!(count("\\c[1]I", DIALOG_TEXT), 0);
        assert_eq!(count("\\c[1]I\\c[0]I", red), count("\\c[1]I", red));
        assert_eq!(count("\\c[1]I", blue), 0);
    }

    #[test]
    fn rubies_wrap_as_one_piece_as_wide_as_the_wider_part() {
        // 8 columns: "abcde" then a ruby 4 wide over "f" goes to the next
        // row whole.
        let lines = wrap_lines(&bitmap(), &text("abcde\\r[f,wxyz]g"), 64, &|_| None, 1);
        let rows: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(rows, ["abcde", "fg"]);
        assert_eq!(
            lines[1].spans,
            [
                TextSpan::Ruby {
                    base: "f".to_owned(),
                    ruby: "wxyz".to_owned()
                },
                TextSpan::Text("g".to_owned())
            ]
        );
        // `\fR` is kept for the layout and widens the rubies after
        // it: "wx" at 16 pixels a character is 32 wide.
        let lines = wrap_lines(
            &bitmap(),
            &text("abcde\\fR[16]\\r[f,wx]g"),
            64,
            &|_| None,
            1,
        );
        let rows: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(rows, ["abcde", "fg"]);
        assert_eq!(
            lines[0].spans.last(),
            Some(&TextSpan::Format(FormatCode::RubyFontSize(16)))
        );
    }

    #[test]
    fn icons_sit_in_the_message_line() {
        // Icon 2 a 12 x 12 red square; icon 7 has no image.
        let red = Color::rgb(255, 0, 0);
        let icons = InlineImages::from([(InlineImage::Icon(2), solid(12, 12, red))]);
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(&mut fb, &text("A\\i[2]B\\i[7]C"), None, plain_style(&icons));
        // The text starts at (14, 178): 'A', the icon at x 22..34 (the line
        // now 12 tall), then 'B' on the line's bottom and 'C' right after
        // it, the missing icon taking no room.
        assert_eq!(fb.get_pixel(22, 178), Some(red));
        assert_eq!(fb.get_pixel(33, 189), Some(red));
        assert_ne!(fb.get_pixel(34, 178), Some(red));
        let size = |image: &InlineImage| image_size(&icons, image);
        let layout =
            DialogLayout::new(&bitmap(), 320, 240, &text("A\\i[2]B\\i[7]C"), size).unwrap();
        let glyphs: Vec<(char, i32, i32)> =
            layout.text.glyphs.iter().map(|g| (g.c, g.x, g.y)).collect();
        assert_eq!(glyphs, [('A', 0, 0), ('B', 20, 4), ('C', 28, 4)]);
        assert_eq!(layout.lines, ["ABC"]);
        // An icon counts its width when lines wrap: 36 characters (288
        // pixels) and the icon (12) do not fit in 292 pixels.
        let raw = format!("{}\\i[2]x", "y".repeat(36));
        let layout = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), size).unwrap();
        assert_eq!(layout.lines, ["y".repeat(36), "x".to_owned()]);
        assert_eq!(layout.text.images[0].y, 10);
        // A line raised by an icon pushes the next one down: 12 + 2.
        let layout = DialogLayout::new(&bitmap(), 320, 240, &text("\\i[2]\nz"), size).unwrap();
        assert_eq!(layout.text.glyphs[0].y, 14);
    }

    /// The distinct line rows of `raw` laid out by the message window on the 8-pixel font.
    fn message_rows(raw: &str) -> Vec<i32> {
        let layout = DialogLayout::new(&bitmap(), 320, 240, &text(raw), |_| None).unwrap();
        let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
        rows.dedup();
        rows
    }

    #[test]
    fn a_space_override_in_a_message_sets_the_pitch_below_its_line() {
        // The default gap is 2 under an 8 pixel line: a pitch of 10.
        assert_eq!(message_rows("a\nb\nc\nd"), [0, 10, 20, 30]);
        // Calibration card C: the override opens the line whose break it changes, and a
        // later one replaces it: 1 -> 2 default, 2 -> 3 by `\space[4]`, 3 -> 4 by `\space[8]`.
        assert_eq!(
            message_rows("a\n\\space[4]b\n\\space[8]c\nd"),
            [0, 10, 22, 38]
        );
    }

    #[test]
    fn a_space_override_survives_the_wrapping_of_its_line() {
        let long = "y".repeat(40);
        let plain = DialogLayout::new(&bitmap(), 320, 240, &text(&long), |_| None).unwrap();
        let raw = format!("\\space[6]{long}\nz");
        let spaced = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), |_| None).unwrap();
        // 36 characters fit 292 pixels: the code takes none of them.
        assert_eq!(plain.lines, ["y".repeat(36), "y".repeat(4)]);
        assert_eq!(
            spaced.lines,
            ["y".repeat(36), "y".repeat(4), "z".to_owned()]
        );
        let rows = |layout: &DialogLayout| {
            let mut rows: Vec<i32> = layout.text.glyphs.iter().map(|g| g.y).collect();
            rows.dedup();
            rows
        };
        // Every break after the code adds its 6, the wrapped row's and the authored one's.
        assert_eq!(rows(&plain), [0, 10]);
        assert_eq!(rows(&spaced), [0, 14, 28]);
    }

    #[test]
    fn a_pen_move_in_a_message_reaches_the_layout_without_changing_the_wrap() {
        let layout = DialogLayout::new(&bitmap(), 320, 240, &text("a\\mx[5]b"), |_| None).unwrap();
        let glyphs: Vec<(char, i32)> = layout.text.glyphs.iter().map(|g| (g.c, g.x)).collect();
        assert_eq!(glyphs, [('a', 0), ('b', 13)]);
        assert_eq!(layout.lines, ["ab"]);
        // The 36th character is the last that fits whatever the pen moves.
        let raw = format!("{}\\mx[50]{}", "y".repeat(35), "zz");
        let moved = DialogLayout::new(&bitmap(), 320, 240, &text(&raw), |_| None).unwrap();
        assert_eq!(moved.lines, ["y".repeat(35) + "z", "z".to_owned()]);
    }

    #[test]
    fn images_sit_in_the_message_line_like_icons() {
        // `\img` at `\isize[50]`: a 20 x 30 green image drawn 10 x 15 on
        // the line's bottom, after 'A'; it wraps with its width.
        let images = InlineImages::from([(
            InlineImage::File("Picture/face.png".to_owned()),
            solid(20, 30, GREEN),
        )]);
        let raw = "A\\isize[50]\\img[Picture/face.png]B\\img[none.png]";
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(&mut fb, &text(raw), None, plain_style(&images));
        let size = |image: &InlineImage| image_size(&images, image);
        let layout = DialogLayout::new(&bitmap(), 320, 240, &text(raw), size).unwrap();
        assert_eq!(
            layout.text.images,
            [crate::PlacedImage {
                image: InlineImage::File("Picture/face.png".to_owned()),
                x: 8,
                y: 0,
                width: 10,
                height: 15,
            }]
        );
        // The text starts at (14, 178).
        assert_eq!(fb.get_pixel(22, 178), Some(GREEN));
        assert_eq!(fb.get_pixel(31, 192), Some(GREEN));
        assert_ne!(fb.get_pixel(32, 178), Some(GREEN));
        assert_eq!(layout.text.glyphs[1].x, 18);
    }

    #[test]
    fn the_continue_icon_animates_every_five_frames() {
        let mut icon = ContinueIconState::default();
        assert_eq!(icon.frame(6), 0);
        let frames: Vec<u32> = (0..30)
            .map(|_| {
                icon.step(6);
                icon.frame(6)
            })
            .collect();
        // Counter 1..=29 then 0: frames 0 x 4, 1..=5 x 5 each, then 0.
        let mut expected = vec![0; 4];
        for frame in 1..6 {
            expected.extend([frame; 5]);
        }
        expected.push(0);
        assert_eq!(frames, expected);
        assert_eq!(icon, ContinueIconState::default(), "30-frame period");
        // A single-frame (or zero) icon stays on frame 0.
        icon.step(0);
        assert_eq!(icon.frame(0), 0);
    }

    #[test]
    fn the_continue_icon_is_placed_from_system_variables_2_5_and_6() {
        let at = |window_y: i32, x: i32, y: i32| {
            let placement = ContinueIconPlacement { window_y, x, y };
            continue_icon_position((320, 240), (17, 15), placement)
        };
        // Sys 2 = -1: centered on Sys 5 (160 - 17 / 2), on the bottom.
        assert_eq!(at(-1, 160, 68), (152, 225));
        assert_eq!(at(-1, 40, 0), (32, 225));
        // Sys 2 + Sys 6, within 0..=240 - 15 / 2.
        assert_eq!(at(100, 160, 68), (152, 168));
        assert_eq!(at(200, 160, 68), (152, 233));
        assert_eq!(at(-50, 160, 10), (152, 0));
        // Only -1 is automatic.
        assert_eq!(at(-2, 160, 68), (152, 66));
        // A screen shorter than half the frame: 0.
        let placement = ContinueIconPlacement {
            window_y: 5,
            x: 0,
            y: 0,
        };
        assert_eq!(continue_icon_position((8, 4), (17, 15), placement), (-8, 0));
    }

    /// A 17 x 90 `Text_Pause` of six 15-pixel frames, frame `n` colored
    /// `(n * 40 + 1, 0, 0)`.
    fn pause_image() -> Texture {
        let pixels = (0..17 * 90)
            .map(|i: u32| Color::rgb(u8::try_from(i / 17 / 15 * 40 + 1).unwrap(), 0, 0))
            .collect();
        Texture::from_rgba(17, 90, pixels).unwrap()
    }

    #[test]
    fn the_text_pause_frame_is_drawn_while_waiting() {
        let skin = WindowSkin {
            pause: Some(pause_image()),
            pause_frames: 6,
            ..NO_SKIN
        };
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let draw = |waiting: Option<ContinueLook>| {
            let mut fb = FrameBuffer::new(320, 240);
            render_dialog(&mut fb, &text("I"), waiting, style);
            fb
        };
        let frame_2 = Color::rgb(81, 0, 0);
        let fb = draw(Some(ContinueLook {
            frame: 2,
            ..WAITING
        }));
        // 17 x 15 at (152, 225), over the window's bottom edge.
        assert_eq!(fb.get_pixel(152, 225), Some(frame_2));
        assert_eq!(fb.get_pixel(168, 239), Some(frame_2));
        assert_ne!(fb.get_pixel(151, 225), Some(frame_2));
        assert_ne!(fb.get_pixel(152, 224), Some(frame_2));
        // No triangle with the image.
        assert_ne!(fb.get_pixel(315 - 6 - 2, 235 - 6), Some(DIALOG_TEXT));
        // Not waiting: no icon.
        assert_ne!(draw(None).get_pixel(152, 225), Some(frame_2));
    }

    #[test]
    fn the_text_pause_frame_scales_with_the_presentation() {
        // at 2 x the 17 x 15 frame is drawn 34 x 30.
        let skin = WindowSkin {
            pause: Some(pause_image()),
            pause_frames: 6,
            ..NO_SKIN
        };
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 2,
        };
        let waiting = ContinueLook {
            placement: ContinueIconPlacement {
                window_y: -1,
                x: 320,
                y: 136,
            },
            frame: 2,
        };
        let mut fb = FrameBuffer::new(640, 480);
        render_dialog(&mut fb, &text("I"), Some(waiting), style);
        let frame_2 = Color::rgb(81, 0, 0);
        // Centered on x 320 by its scaled width, standing on the bottom.
        let painted = |x, y| fb.get_pixel(x, y) == Some(frame_2);
        assert!(painted(303, 450) && painted(336, 479));
        assert!(painted(320, 465));
        assert!(!painted(302, 450) && !painted(337, 450));
        assert!(!painted(303, 449));
    }

    #[test]
    fn the_fallback_indicator_scales_with_the_presentation() {
        let indicator_width = |scale: u32| {
            let size = (320 * scale, 240 * scale);
            let images = no_images();
            let style = WindowStyle {
                scale,
                ..plain_style(&images)
            };
            let draw = |waiting| {
                let mut fb = FrameBuffer::new(size.0, size.1);
                render_dialog(&mut fb, &text("I"), waiting, style);
                fb
            };
            let (with, without) = (draw(Some(WAITING)), draw(None));
            let xs: Vec<u32> = (0..size.1)
                .flat_map(|y| (0..size.0).map(move |x| (x, y)))
                .filter(|&(x, y)| with.get_pixel(x, y) != without.get_pixel(x, y))
                .map(|(x, _)| x)
                .collect();
            xs.iter().max().unwrap() - xs.iter().min().unwrap() + 1
        };
        assert_eq!(indicator_width(1), INDICATOR_SIZE);
        assert_eq!(indicator_width(2), INDICATOR_SIZE * 2);
    }

    fn options(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    /// The Sample Game's: automatic, centered on (160, 48), margins 8. Its
    /// rows are 2 apart so the layouts below stay small; the Sample Game's
    /// own separation of 5 has its own test.
    const SAMPLE_PLACEMENT: ChoicePlacement = ChoicePlacement {
        x: -1,
        y: -1,
        center: (160, 48),
        margin: (8, 8),
        separation: 2,
        legacy_tile: None,
    };

    #[test]
    fn the_choice_window_reaches_past_its_text_by_the_margins() {
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let layout =
            ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, SAMPLE_PLACEMENT).unwrap();
        // Text 13 x 8 = 104 by 2 rows (18): left 160 - 52, top 48 - 9.
        assert_eq!((layout.text, layout.text_width), ((108, 47), 104));
        // (X - Sys 26, Y, W + 2 Sys 26, H + 2 Sys 27).
        assert_eq!(layout.window, (100, 39, 120, 34));
        assert_eq!((layout.first, &layout.rows), (0, &innkeeper));
        // The cursor: min(Sys 26, 4) past the text, 3 px above and below.
        assert_eq!(layout.cursor_box(0), ((104, 44), (112, 14)));
        assert_eq!(layout.cursor_box(1), ((104, 54), (112, 14)));
        // Sys 3 centers the text, Sys 4 is its window's top.
        let placed = ChoicePlacement {
            x: 200,
            y: 10,
            margin: (3, 5),
            ..SAMPLE_PLACEMENT
        };
        let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, placed).unwrap();
        assert_eq!(layout.window, (145, 10, 110, 28));
        assert_eq!(layout.text, (148, 15));
        assert_eq!(layout.cursor_box(1), ((145, 22), (110, 14)));
        // No margins: the window is the text, the cursor no wider.
        let tight = ChoicePlacement {
            margin: (0, 0),
            ..SAMPLE_PLACEMENT
        };
        let layout = ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, tight).unwrap();
        assert_eq!(layout.window, (108, 39, 104, 18));
        assert_eq!(layout.cursor_box(0), ((108, 36), (104, 14)));
    }

    /// The v2 game's placement (data version 2.08): text centered on 310,
    /// window top 360, rows 29 apart; the 8-pixel test font stands in for
    /// its 20-pixel one.
    const LEGACY_PLACEMENT: ChoicePlacement = ChoicePlacement {
        x: 310,
        y: 360,
        center: (320, 170),
        margin: (-999, -999),
        separation: 21,
        legacy_tile: Some(32),
    };

    #[test]
    fn legacy_choice_windows_are_sized_and_placed_from_the_tile_size() {
        // Two rows of 15 characters: 120 px of text. W = 120 + 26,
        // H = 29 + 8 + 26; X = Sys 3 - W / 2, Y = Sys 4, the
        // text at (X + 14, Y + 14) for tile 32.
        let rows = options(&["View the prolog", "Skip the prolog"]);
        let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, LEGACY_PLACEMENT).unwrap();
        assert_eq!(layout.window, (237, 360, 146, 63));
        assert_eq!(layout.text, (251, 374));
        assert_eq!(layout.row_pitch, 29, "the second row's text is at y 403");
        // The same window ignores the margin system variables.
        let margins = ChoicePlacement {
            margin: (8, 8),
            ..LEGACY_PLACEMENT
        };
        let same = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, margins).unwrap();
        assert_eq!(same.window, layout.window);
        // Sys 3 and 4 at -1 center it: X = 10 T - W / 2, Y = 170 - H / 2.
        let centered = ChoicePlacement {
            x: -1,
            y: -1,
            ..LEGACY_PLACEMENT
        };
        let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, centered).unwrap();
        assert_eq!(layout.window, (247, 139, 146, 63));
    }

    #[test]
    fn legacy_choice_cursor_bar_follows_the_tile_size() {
        let rows = options(&["View the prolog", "Skip the prolog"]);
        let bar = |tile, row| {
            let placement = ChoicePlacement {
                legacy_tile: Some(tile),
                ..LEGACY_PLACEMENT
            };
            ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, placement)
                .unwrap()
                .cursor_box(row)
        };
        // Tile 32, window (237, 360, 146, 63): left X + 10, right X + W - 9,
        // top Y + rowTop + 12, bottom Y + rowTop + rowH + 15.
        assert_eq!(bar(32, 0), ((247, 372), (127, 11)));
        assert_eq!(bar(32, 1), ((247, 401), (127, 11)));
        // Tile 40 shifts the top by 16 and the left by 16 instead.
        let wide = ChoicePlacement {
            legacy_tile: Some(40),
            ..LEGACY_PLACEMENT
        };
        let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, wide).unwrap();
        assert_eq!(layout.text, (237 + 18, 360 + 18));
        let ((left, top), (_, height)) = layout.cursor_box(0);
        assert_eq!((left - layout.window.0, top - layout.window.1), (16, 16));
        assert_eq!(height, 8 + 16 + 3 - 16);
        // Tile 16 is the one size whose top takes one pixel more.
        let small = ChoicePlacement {
            legacy_tile: Some(16),
            ..LEGACY_PLACEMENT
        };
        let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, small).unwrap();
        let ((_, top), (_, height)) = layout.cursor_box(0);
        assert_eq!(top - layout.window.1, 64 / 10 + 1);
        assert_eq!(
            height,
            u32::try_from(8 + 64 / 10 + 3 - (64 / 10 + 1)).unwrap()
        );
    }

    /// Asserts that `hit` holds exactly the inside of `layout`'s cursor box
    /// over shown row `row`, edges excluded (a neighbouring row's box may
    /// still hold an edge).
    fn assert_hit_matches_cursor_box(
        layout: &ChoiceLayout,
        hit: &wolf_core::ChoiceHitLayout,
        settings: wolf_core::ChoiceHitSettings,
        row: usize,
    ) {
        let ((left, top), (width, height)) = layout.cursor_box(row);
        let (right, bottom) = (left + to_i32(width), top + to_i32(height));
        let at = |x, y| hit.option_at((x, y), settings);
        let option = layout.first + row;
        // The bottom corners: the row above's box reaches into the top.
        assert_eq!(at(left + 1, bottom - 1), Some(option), "row {row}, inside");
        assert_eq!(at(right - 1, bottom - 1), Some(option), "row {row}, inside");
        assert_ne!(at(left, top + 1), Some(option), "row {row}, left edge");
        assert_ne!(at(right, top + 1), Some(option), "row {row}, right edge");
        assert_ne!(at(left + 1, top), Some(option), "row {row}, top edge");
        assert_ne!(at(left + 1, bottom), Some(option), "row {row}, bottom edge");
    }

    #[test]
    fn the_hit_rows_of_a_modern_window_are_the_cursor_boxes() {
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let layout =
            ChoiceLayout::new(&bitmap(), (320, 240), &innkeeper, 0, SAMPLE_PLACEMENT).unwrap();
        let hit = layout.hit_layout(1);
        assert_eq!(hit.form, wolf_core::ChoiceHitForm::Modern);
        assert_eq!((hit.x, hit.y, hit.width), (108, 39, 104));
        let settings = wolf_core::ChoiceHitSettings {
            margin: SAMPLE_PLACEMENT.margin,
            multiplier: 1,
        };
        for row in 0..2 {
            assert_hit_matches_cursor_box(&layout, &hit, settings, row);
        }
    }

    #[test]
    fn the_hit_rows_name_the_options_of_a_scrolled_list() {
        let many: Vec<String> = (0..40).map(|n| format!("Option {n}")).collect();
        let layout = ChoiceLayout::new(&bitmap(), (320, 240), &many, 39, SAMPLE_PLACEMENT).unwrap();
        assert!(layout.first > 0);
        let hit = layout.hit_layout(1);
        assert_eq!(hit.rows.len(), layout.rows.len());
        assert_eq!(hit.rows[0].option, layout.first);
        assert_eq!(hit.rows.last().map(|row| row.option), Some(39));
    }

    #[test]
    fn the_hit_rows_are_in_pixels_of_the_game_screen() {
        // Drawn twice as large, the rows divide back by the scale.
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let drawn = ChoiceLayout::scaled(
            &bitmap(),
            (640, 480),
            &innkeeper,
            0,
            SAMPLE_PLACEMENT.scaled(2),
            2,
        )
        .unwrap();
        let hit = drawn.hit_layout(2);
        assert_eq!((hit.x, hit.y), (drawn.text.0 / 2, drawn.window.1 / 2));
        assert_eq!(hit.width, to_i32(drawn.text_width) / 2);
        assert_eq!(hit.rows[0].height, to_i32(drawn.text_height) / 2);
        assert_eq!(hit.rows[1].offset, drawn.row_pitch / 2);
    }

    #[test]
    fn the_hit_rows_of_a_legacy_window_follow_its_tile_size() {
        let rows = options(&["View the prolog", "Skip the prolog"]);
        // Tile 32 is the size whose cursor bar the hit box agrees with.
        let layout = ChoiceLayout::new(&bitmap(), (640, 480), &rows, 0, LEGACY_PLACEMENT).unwrap();
        let hit = layout.hit_layout(1);
        assert_eq!(hit.form, wolf_core::ChoiceHitForm::Legacy { tile: 32 });
        assert_eq!(
            (hit.x, hit.y, hit.width),
            (layout.window.0, layout.window.1, to_i32(layout.window.2))
        );
        let settings = wolf_core::ChoiceHitSettings {
            margin: (-999, -999),
            multiplier: 1,
        };
        for row in 0..2 {
            assert_hit_matches_cursor_box(&layout, &hit, settings, row);
        }
    }

    #[test]
    fn the_message_window_rect_holds_everything_the_message_draws() {
        let images = no_images();
        let message = text("A line of the message,\nand a second one.");
        for scale in [1, 2] {
            let style = WindowStyle {
                scale,
                ..plain_style(&images)
            };
            let screen = (320 * scale, 240 * scale);
            let (left, top, width, height) =
                message_window_rect(screen, &message, MessageOrigin::default(), style).unwrap();
            assert!(width > 0 && height > 0);
            let blank = FrameBuffer::new(screen.0, screen.1);
            let mut fb = blank.clone();
            render_message(
                &mut fb,
                &message,
                (None, MessageOrigin::default()),
                None,
                style,
            );
            let mut painted = 0;
            for y in 0..screen.1 {
                for x in 0..screen.0 {
                    if fb.get_pixel(x, y) != blank.get_pixel(x, y) {
                        painted += 1;
                        let (x, y) = (to_i32(x), to_i32(y));
                        assert!(
                            (left..left + to_i32(width)).contains(&x)
                                && (top..top + to_i32(height)).contains(&y),
                            "({x}, {y}) is outside {left},{top} {width}x{height} at {scale}x"
                        );
                    }
                }
            }
            assert!(painted > 0, "the message draws something");
        }
        // Moving the text moves the box.
        let style = plain_style(&images);
        let at = |x, y| {
            message_window_rect((320, 240), &message, MessageOrigin { x, y }, style).unwrap()
        };
        assert!(at(0, 0).1 < at(-1, -1).1);
    }

    #[test]
    fn legacy_choices_draw_the_cursor_over_the_bar() {
        let mut fb = FrameBuffer::new(640, 480);
        let rows = options(&["View the prolog", "Skip the prolog"]);
        let images = no_images();
        let style = plain_style(&images);
        render_choices(
            &mut fb,
            &rows,
            1,
            LEGACY_PLACEMENT,
            style,
            ChoiceLook::default(),
        );
        // The window starts at (237, 360); row 1's bar is (247, 401) to
        // (373, 411) inclusive and the row above has none.
        let fill = WINDOW_FILL.blend_over(Color::BLACK);
        let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
        assert_eq!(fb.get_pixel(237, 360), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(247, 401), Some(highlight));
        assert_eq!(fb.get_pixel(373, 411), Some(highlight));
        assert_eq!(fb.get_pixel(246, 401), Some(fill));
        assert_eq!(fb.get_pixel(374, 401), Some(fill));
        assert_eq!(fb.get_pixel(247, 372), Some(fill), "row 0 is not marked");
    }

    #[test]
    fn choices_scroll_and_truncate() {
        let seven = options(&["a", "b", "c", "d", "e", "f", "g"]);
        // 50 - 16 px: room for 3 rows (28 px); the cursor's row is the last
        // one shown.
        let layout = ChoiceLayout::new(&bitmap(), (320, 50), &seven, 5, SAMPLE_PLACEMENT).unwrap();
        assert_eq!((layout.first, layout.rows), (3, options(&["d", "e", "f"])));
        let first = |cursor| {
            ChoiceLayout::new(&bitmap(), (320, 50), &seven, cursor, SAMPLE_PLACEMENT)
                .unwrap()
                .first
        };
        assert_eq!(first(0), 0);
        // (320 - 16) / 8 = 38 columns.
        let long = vec!["x".repeat(100)];
        let layout = ChoiceLayout::new(&bitmap(), (320, 240), &long, 0, SAMPLE_PLACEMENT).unwrap();
        assert_eq!((layout.window.0, layout.window.2), (0, 320));
        assert_eq!(layout.rows[0].len(), 38);
        let none = |screen, options: &[String]| {
            ChoiceLayout::new(&bitmap(), screen, options, 0, SAMPLE_PLACEMENT).is_none()
        };
        assert!(none((320, 10), &seven));
        assert!(none((320, 240), &[]));
        assert!(none((20, 240), &seven));
    }

    /// Count of `color` pixels in `fb` between rows `top..bottom`.
    fn pixels_of(fb: &FrameBuffer, color: Color, (top, bottom): (u32, u32)) -> usize {
        (top..bottom)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(color))
            .count()
    }

    #[test]
    fn a_choice_row_with_a_color_draws_its_glyphs_in_it_and_the_next_row_in_the_default() {
        let red = Color::rgb(255, 0, 0);
        let green = Color::rgb(0, 200, 0);
        let skin = WindowSkin {
            text_colors: vec![DIALOG_TEXT, green, red],
            ..NO_SKIN
        };
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let rows = options(&["Aaaa", "Bbbb"]);
        let layout = ChoiceLayout::new(&bitmap(), (320, 240), &rows, 0, SAMPLE_PLACEMENT).unwrap();
        let (first, second) = (
            (
                layout.text.1 as u32,
                layout.text.1 as u32 + layout.text_height,
            ),
            (
                layout.text.1 as u32 + layout.row_pitch as u32,
                layout.text.1 as u32 + layout.row_pitch as u32 + layout.text_height,
            ),
        );
        let draw = |colors: &[Vec<ChoiceColor>]| {
            let mut fb = FrameBuffer::new(320, 240);
            let look = ChoiceLook {
                cursor_shown: false,
                ..ChoiceLook::default()
            };
            render_choices_colored(&mut fb, (&rows, colors), 0, SAMPLE_PLACEMENT, style, look);
            fb
        };
        let plain = draw(&[]);
        let drawn = pixels_of(&plain, DIALOG_TEXT, first);
        assert!(drawn > 0);
        assert_eq!(pixels_of(&plain, red, first), 0);
        // `\c[2]Aaaa` and a plain second row.
        let painted = draw(&[vec![ChoiceColor { from: 0, row: 2 }]]);
        assert_eq!(pixels_of(&painted, red, first), drawn, "all glyph pixels");
        assert_eq!(pixels_of(&painted, DIALOG_TEXT, first), 0);
        assert_eq!(pixels_of(&painted, red, second), 0, "the next row");
        assert_eq!(
            pixels_of(&painted, DIALOG_TEXT, second),
            pixels_of(&plain, DIALOG_TEXT, second)
        );
        // A color holds up to the next code: `A\c[1]aa\c[0]a`.
        let runs = vec![
            ChoiceColor { from: 1, row: 1 },
            ChoiceColor { from: 3, row: 0 },
        ];
        let mixed = draw(&[runs]);
        let (white, others) = (
            pixels_of(&mixed, DIALOG_TEXT, first),
            pixels_of(&mixed, green, first),
        );
        assert!(white > 0 && others > 0);
        assert_eq!(white + others, drawn, "no glyph pixel moved or was lost");
        // Colors change no pixel but the glyphs': the layout and the plain frame agree elsewhere.
        let no_text = |fb: &FrameBuffer| {
            fb.pixels
                .iter()
                .filter(|&&p| p != DIALOG_TEXT && p != red && p != green)
                .count()
        };
        assert_eq!(no_text(&plain), no_text(&painted));
    }

    #[test]
    fn draws_choices_with_the_cursor_row_marked() {
        let mut fb = FrameBuffer::new(320, 240);
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let images = no_images();
        let style = plain_style(&images);
        let look = ChoiceLook::default();
        render_choices(&mut fb, &innkeeper, 0, SAMPLE_PLACEMENT, style, look);
        let fill = WINDOW_FILL.blend_over(Color::BLACK);
        let highlight = CHOICE_HIGHLIGHT.blend_over(fill);
        assert_eq!(fb.get_pixel(100, 39), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(219, 72), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(101, 40), Some(WINDOW_INNER));
        // Row 0's cursor box (104..216, 44..58) is highlighted, row 1 not.
        assert_eq!(fb.get_pixel(104, 44), Some(highlight));
        assert_eq!(fb.get_pixel(215, 57), Some(highlight));
        assert_eq!(fb.get_pixel(103, 44), Some(fill));
        assert_eq!(fb.get_pixel(104, 58), Some(fill));
        // 'F' row 0 is 0x7F: columns 0..=6 from the text's left at y 47.
        assert_eq!(fb.get_pixel(108, 47), Some(DIALOG_TEXT));
        // Nothing to show: nothing drawn.
        let mut fb = FrameBuffer::new(320, 240);
        render_choices(&mut fb, &[], 0, SAMPLE_PLACEMENT, style, look);
        assert!(fb.pixels.iter().all(|&p| p == Color::BLACK));
    }

    #[test]
    fn choices_fade_in_before_the_cursor_shows() {
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let images = no_images();
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            opacity: 128,
            cursor_shown: false,
            ..ChoiceLook::default()
        };
        render_choices(
            &mut fb,
            &innkeeper,
            0,
            SAMPLE_PLACEMENT,
            plain_style(&images),
            look,
        );
        let faded = |color: Color, alpha: u8| Color { a: alpha, ..color }.blend_over(Color::BLACK);
        assert_eq!(fb.get_pixel(100, 39), Some(faded(WINDOW_OUTER, 128)));
        // 204 x 128 / 255 = 102; no highlight under the hidden cursor.
        assert_eq!(fb.get_pixel(104, 44), Some(faded(WINDOW_FILL, 102)));
        // The text does not fade with the window.
        assert_eq!(fb.get_pixel(108, 47), Some(DIALOG_TEXT));
        // Opacity 0 (windowless choices, system variable 14 = 0): no
        // window, but the text stays at full opacity and a cursor still
        // shows.
        let mut fb = FrameBuffer::new(320, 240);
        let look = ChoiceLook {
            opacity: 0,
            ..ChoiceLook::default()
        };
        render_choices(
            &mut fb,
            &innkeeper,
            1,
            SAMPLE_PLACEMENT,
            plain_style(&images),
            look,
        );
        assert_eq!(fb.get_pixel(100, 39), Some(Color::BLACK));
        // Left of the glyphs, which are now drawn over the highlight.
        assert_eq!(
            fb.get_pixel(104, 57),
            Some(CHOICE_HIGHLIGHT.blend_over(Color::BLACK))
        );
        // Row 0's 'F' (0x7F at columns 0..=6) is drawn without a window.
        assert_eq!(
            fb.get_pixel(108, 47),
            Some(DIALOG_TEXT),
            "choice text ignores the window's opacity"
        );
    }

    #[test]
    fn the_choice_fade_rises_by_64_and_falls_by_60() {
        let mut fade = ChoiceFade::default();
        let steps = |fade: &mut ChoiceFade, open: bool, n: usize| -> Vec<(u8, bool)> {
            (0..n)
                .map(|_| {
                    fade.step(open, 1);
                    (fade.opacity(), fade.cursor_shown())
                })
                .collect()
        };
        assert_eq!(
            steps(&mut fade, true, 5),
            [
                (64, false),
                (128, false),
                (192, false),
                (255, true),
                (255, true)
            ]
        );
        let falling: Vec<u8> = steps(&mut fade, false, 6).iter().map(|s| s.0).collect();
        assert_eq!(falling, [195, 135, 75, 15, 0, 0]);
        // Choices opening again within the fall start where it got to.
        steps(&mut fade, true, 4);
        steps(&mut fade, false, 2);
        assert_eq!(steps(&mut fade, true, 1), [(199, false)]);
        // System variable 14 at 0 when they open: no window, no fade, and
        // the cursor at once; a change while they are open waits for the
        // next opening, and values other than 0 and 1 keep the setting.
        let mut hidden = ChoiceFade::default();
        hidden.step(true, 1);
        hidden.step(false, 1);
        hidden.step(true, 0);
        assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
        hidden.step(true, 1);
        assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
        hidden.step(false, 1);
        hidden.step(true, 2);
        assert_eq!((hidden.opacity(), hidden.cursor_shown()), (0, true));
        hidden.step(false, 1);
        hidden.step(true, 1);
        assert_eq!((hidden.opacity(), hidden.cursor_shown()), (64, false));
    }

    #[test]
    fn the_cursor_image_covers_the_selected_row() {
        // Two 12 x 12 frames: red over blue.
        let (red, blue) = (Color::rgb(200, 0, 0), Color::rgb(0, 0, 200));
        let mut pixels = vec![red; 144];
        pixels.extend(vec![blue; 144]);
        let skin = WindowSkin {
            cursor: Some(Texture::from_rgba(12, 24, pixels).unwrap()),
            cursor_frames: 2,
            ..NO_SKIN
        };
        let images = no_images();
        let style = WindowStyle {
            skin: &skin,
            images: &images,
            fonts: fonts(),
            scale: 1,
        };
        let innkeeper = options(&["Full recovery", "Do nothing"]);
        let draw = |cursor: CursorLook| {
            let mut fb = FrameBuffer::new(320, 240);
            let look = ChoiceLook {
                cursor,
                ..ChoiceLook::default()
            };
            render_choices(&mut fb, &innkeeper, 0, SAMPLE_PLACEMENT, style, look);
            fb
        };
        // Row 0's cursor box spans x 104..216, y 44..58.
        let fill = WINDOW_FILL.blend_over(Color::BLACK);
        let fb = draw(CursorLook::default());
        assert_eq!(fb.get_pixel(104, 44), Some(red));
        assert_eq!(fb.get_pixel(215, 57), Some(red));
        assert_eq!(fb.get_pixel(103, 44), Some(fill));
        assert_eq!(fb.get_pixel(104, 58), Some(fill));
        // The second frame, at the pulse's opacity, added.
        let fb = draw(CursorLook {
            frame: 1,
            ..CursorLook::default()
        });
        assert_eq!(fb.get_pixel(105, 45), Some(blue));
        let fb = draw(CursorLook {
            opacity: 185,
            frame: 1,
            additive: false,
        });
        assert_eq!(
            fb.get_pixel(105, 45),
            Some(Color::rgba(0, 0, 200, 185).blend_over(fill))
        );
        let fb = draw(CursorLook {
            opacity: 255,
            frame: 1,
            additive: true,
        });
        assert_eq!(
            fb.get_pixel(105, 45).map(|c| (c.r, c.b)),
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
        render_text_entry(&mut fb, &bitmap(), "Enter: OK", "abc", 3, true, &NO_SKIN, 1);
        let height = 2 * line_height_px(&bitmap(), 1) + 2 * DIALOG_PADDING;
        let top = 80 - DIALOG_MARGIN - height;
        // The box sits at the bottom, over the margin's width.
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top), Some(WINDOW_OUTER));
        assert_eq!(fb.get_pixel(DIALOG_MARGIN, top - 1), Some(Color::BLACK));
        // The cursor bar after the third character.
        let cursor_x = DIALOG_MARGIN + DIALOG_PADDING + 3 * GLYPH_SIZE;
        let line_y = top + DIALOG_PADDING + line_height_px(&bitmap(), 1) + 1;
        assert_eq!(fb.get_pixel(cursor_x, line_y + 2), Some(DIALOG_TEXT));
        // A long text scrolls: the cursor stays inside the box.
        let mut long = FrameBuffer::new(120, 80);
        let text = "x".repeat(40);
        render_text_entry(&mut long, &bitmap(), "", &text, 40, true, &NO_SKIN, 1);
        let columns = (120 - 2 * (DIALOG_MARGIN + DIALOG_PADDING)) / GLYPH_SIZE;
        let last_x = DIALOG_MARGIN + DIALOG_PADDING + (columns - 1) * GLYPH_SIZE;
        assert_eq!(long.get_pixel(last_x, line_y + 2), Some(DIALOG_TEXT));
    }

    #[test]
    fn windows_scale_with_the_base_font_size() {
        // Sample Game defaults: 16-pixel text, 18 pixels a line; the box is
        // at least three lines and a padding on each side tall.
        let fonts = FontEngine::new();
        assert_eq!(line_height(&fonts), 18);
        let layout = DialogLayout::plain(&fonts, 320, 240, "Welcome!").unwrap();
        assert_eq!(layout.height, 3 * 18 + 2 * DIALOG_PADDING);
        // 292 pixels of text: 18 bitmap glyphs of 16 per row.
        let long = "x".repeat(40);
        let layout = DialogLayout::plain(&fonts, 320, 240, &long).unwrap();
        let lengths: Vec<usize> = layout.lines.iter().map(String::len).collect();
        assert_eq!(lengths, [18, 18, 4]);
    }

    #[test]
    fn proportional_fonts_wrap_by_width_not_by_count() {
        let fonts = vector_fonts();
        // 292 pixels: 22 'm' of 13 fit, 50 'i' of 5 do.
        let wide = DialogLayout::plain(&fonts, 320, 240, &"m".repeat(30)).unwrap();
        assert_eq!(wide.lines, ["m".repeat(22), "m".repeat(8)]);
        let narrow = DialogLayout::plain(&fonts, 320, 240, &"i".repeat(50)).unwrap();
        assert_eq!(narrow.lines, ["i".repeat(50)]);
    }

    #[test]
    fn font_size_codes_change_the_advances_the_message_wraps_by() {
        let fonts = vector_fonts();
        let wrapped = |raw: &str| {
            // From the screen's top, where tall lines fit.
            let top = MessageOrigin { x: -1, y: 0 };
            let layout =
                DialogLayout::anchored(&fonts, (320, 240), &text(raw), |_| None, (1, top)).unwrap();
            let sizes: Vec<i32> = layout.text.glyphs.iter().map(|g| g.size).collect();
            (layout.lines, sizes)
        };
        // 292 pixels: 58 `i` of 5 fit at 16, 32 of 9 at 32.
        let (lines, sizes) = wrapped(&format!("\\f[32]{}", "i".repeat(40)));
        assert_eq!(lines, ["i".repeat(32), "i".repeat(8)]);
        assert!(sizes.iter().all(|&size| size == 32), "{sizes:?}");
        // Relative: 16 + 16, from the point it is written.
        let (lines, sizes) = wrapped(&format!("{}\\f+[16]{}", "i".repeat(10), "i".repeat(30)));
        // 10 x 5 pixels, then the 242 left take 26 of 9.
        assert_eq!(lines, ["i".repeat(36), "i".repeat(4)]);
        assert_eq!((sizes[9], sizes[10]), (16, 32));
        // The size is the same in a row wrapped under it, and clamps at 4.
        let (_, sizes) = wrapped(&format!("\\f+[-99]{}", "i".repeat(3)));
        assert_eq!(sizes, [4, 4, 4]);
    }

    #[test]
    fn style_codes_survive_wrapping_and_reach_the_drawn_glyphs() {
        let fonts = vector_fonts();
        let raw = format!("\\wE[2]\\cS[1]\\A-{}", "m".repeat(30));
        let layout = DialogLayout::new(&fonts, 320, 240, &text(&raw), |_| None).unwrap();
        assert_eq!(layout.lines.len(), 2);
        let last = layout.text.glyphs.last().unwrap().style;
        assert_eq!(
            (last.border_width, last.shadow_color, last.smooth),
            (2, 1, false)
        );

        let images = no_images();
        let style = WindowStyle {
            skin: &PLAIN_SKIN,
            images: &images,
            fonts: &fonts,
            scale: 1,
        };
        let draw = |raw: &str| {
            let mut fb = FrameBuffer::new(320, 240);
            fb.clear(GREEN);
            render_dialog(&mut fb, &text(raw), None, style);
            fb
        };
        let (plain, bordered) = (draw("m"), draw("\\wE[3]m"));
        let layout = DialogLayout::plain(&fonts, 320, 240, "m").unwrap();
        let (left, top) = (layout.x + DIALOG_PADDING, layout.y + DIALOG_PADDING + 1);
        // 'm' at 16 puts ink from about x = 1.6 into its cell, which three
        // pixels of border push in by three; the border darkens the scene's
        // green just left of the ink.
        let at = |fb: &FrameBuffer| fb.get_pixel(left + 3, top + 8).unwrap();
        assert!(
            at(&bordered).g < at(&plain).g,
            "{:?} {:?}",
            at(&bordered),
            at(&plain)
        );
    }

    #[test]
    fn a_scaled_window_scales_margins_padding_and_the_font() {
        let fonts = vector_fonts();
        // 'a' is 8 pixels at 16 and 16 at 32: 36 of them fit the 584
        // pixels of text.
        let line = "a".repeat(36);
        let wide = DialogLayout::scaled(&fonts, 640, 480, &text(&line), |_| None, 2).unwrap();
        assert_eq!(wide.lines, [line]);
        let over = "a".repeat(37);
        let wrapped = DialogLayout::scaled(&fonts, 640, 480, &text(&over), |_| None, 2).unwrap();
        assert_eq!(wrapped.lines, ["a".repeat(36), "a".to_owned()]);
        // Lines are the 32-pixel font and a spacing of 4 apart: three of
        // them and the padding, the text starting 124 pixels above the
        // bottom.
        assert_eq!(
            (wide.x, wide.y, wide.width, wide.height),
            (16, 480 - 124 - 13, 608, 3 * 36 + 24)
        );
        assert!(wide.text.glyphs.iter().all(|glyph| glyph.size == 32));
        assert_eq!(wrapped.text.glyphs[36].y, 36, "the second line");
        // At scale 1 it is the layout it always was.
        let one = DialogLayout::scaled(&fonts, 320, 240, &text("a"), |_| None, 1).unwrap();
        assert_eq!(
            one,
            DialogLayout::new(&fonts, 320, 240, &text("a"), |_| None).unwrap()
        );
        assert!(one.text.glyphs.iter().all(|glyph| glyph.size == 16));
    }

    #[test]
    fn message_text_starts_at_system_variables_1_and_2() {
        // CE 63 of the Sample Game: Sys 1 = 20, Sys 2 = 172 at 2x already
        // include the picture's margins, so the text starts at (40, 348), 584
        // wide, its first glyph row at 349.
        let fonts = vector_fonts();
        let anchored = |raw: &str, x, y| {
            let origin = MessageOrigin { x, y };
            DialogLayout::anchored(&fonts, (640, 480), &text(raw), |_| None, (2, origin)).unwrap()
        };
        let set = anchored("a", 20, 172);
        let (text_x, text_y) = (set.x + 12, set.y + 12 + 1);
        assert_eq!((text_x, text_y, set.width - 24), (40, 348, 584));
        // -1 centers the text and puts it 124 pixels above the bottom.
        let unset = anchored("a", -1, -1);
        assert_eq!((unset.x + 12, unset.y + 13), (28, 356));
        // The number of lines does not move the text.
        assert_eq!(anchored("a\nb\nc", 20, 172).y, set.y);
    }

    #[test]
    fn message_text_wraps_at_the_screen_width_scale() {
        // 292 pixels on a 320 wide screen, 584 on a
        // 640 wide one drawn at scale 1 (the v2 game).
        let fonts = vector_fonts();
        let top = MessageOrigin { x: -1, y: 0 };
        let first_line = |screen: (u32, u32), scale| {
            let layout = DialogLayout::anchored(
                &fonts,
                screen,
                &text(&"m".repeat(60)),
                |_| None,
                (scale, top),
            )
            .unwrap();
            layout.lines[0].chars().count()
        };
        // Characters of 13 pixels: 292 / 13 = 22, 584 / 13 = 44. (Scale 2
        // keeps its 584 pixels, see `message_text_starts_at_system_variables_1_and_2`.)
        assert_eq!(first_line((320, 240), 1), 22);
        assert_eq!(first_line((640, 480), 1), 44);
    }

    #[test]
    fn size_codes_and_images_scale_with_the_window() {
        let fonts = vector_fonts();
        let size = |image: &InlineImage| match image {
            InlineImage::Icon(_) => Some((12, 12)),
            _ => None,
        };
        let layout = |raw: &str, scale| {
            DialogLayout::scaled(&fonts, 640, 480, &text(raw), size, scale).unwrap()
        };
        // `\f[24]` is 24 logical pixels: 48 at scale 2; `\f+` adds
        // logical pixels to the logical size.
        let sizes = |raw: &str, scale| -> Vec<i32> {
            layout(raw, scale)
                .text
                .glyphs
                .iter()
                .map(|g| g.size)
                .collect()
        };
        assert_eq!(sizes("a\\f[24]b\\f+[4]c", 2), [32, 48, 56]);
        assert_eq!(sizes("a\\f[24]b\\f+[4]c", 1), [16, 24, 28]);
        // The clamp is on the logical size.
        assert_eq!(sizes("\\f[200]a\\f[1]b", 2), [256, 8]);
        // Icons are drawn as much larger as the text around them.
        let icon = layout("\\i[2]", 2).text.images[0].clone();
        assert_eq!((icon.width, icon.height), (24, 24));
        // Letter spacing and line spacing are logical pixels, too.
        // (The dialog drops these codes when it wraps; the layout keeps them.)
        let spaced = layout_with_images_scaled(&fonts, &text("\\-[3]ab\\space[5]\nc"), |_| None, 2);
        assert_eq!(spaced.glyphs[1].x, 16 - 2 * 3);
        assert_eq!(spaced.glyphs[2].y, 32 + 2 * 5);
    }

    #[test]
    fn placements_scale_their_positions_but_keep_the_automatic_markers() {
        let choice = ChoicePlacement {
            x: -1,
            y: 70,
            center: (160, 120),
            margin: (8, 6),
            separation: 5,
            legacy_tile: Some(32),
        }
        .scaled(2);
        assert_eq!(
            choice,
            ChoicePlacement {
                x: -1,
                y: 140,
                center: (320, 240),
                margin: (16, 12),
                // The separation is in units, not pixels: the layout turns
                // it into pixels with the draw multiplier.
                separation: 5,
                legacy_tile: Some(32),
            }
        );
        let icon = ContinueIconPlacement {
            window_y: -1,
            x: 160,
            y: 68,
        }
        .scaled(2);
        assert_eq!(
            icon,
            ContinueIconPlacement {
                window_y: -1,
                x: 320,
                y: 136,
            }
        );
        assert_eq!(ChoicePlacement { x: 5, ..choice }.scaled(1).x, 5);
    }

    #[test]
    fn scaled_choices_use_the_scaled_font_pitch_and_center() {
        let fonts = vector_fonts();
        let names = options(&["mm", "iiii"]);
        let placement = SAMPLE_PLACEMENT.scaled(2);
        let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, 2).unwrap();
        // 32-pixel text, 36 apart (32 + 2 x 2); the widest option at 32.
        let widest = u32::try_from(fonts.text_width(0, "mm", 32)).unwrap();
        assert_eq!((layout.text_height, layout.row_pitch), (32, 36));
        assert_eq!(layout.text_width, widest);
        // Two rows: 2 pitches less the gap, centered on y = 96.
        let height = 2 * 36 - 4;
        assert_eq!(layout.text.0, 320 - to_i32(widest) / 2);
        assert_eq!(layout.text.1, 96 - height / 2 + placement.margin.1);
        // The cursor's overhang and margin cap are fixed presentation pixels.
        let ((_, y), (w, h)) = layout.cursor_box(0);
        assert_eq!((y, h), (layout.text.1 - 3, 32 + 6));
        assert_eq!(w, widest + 2 * 4);
        // Scale 1 is the layout it always was.
        let one = ChoiceLayout::scaled(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT, 1);
        assert_eq!(
            one,
            ChoiceLayout::new(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT)
        );
        assert_eq!(one.unwrap().text_height, 16);
    }

    #[test]
    fn choice_rows_are_a_separation_apart_and_the_cursor_keeps_fixed_pixels() {
        // The Sample Game at 2x: separation 5 -> 10, margins 8 -> 16. Three
        // rows are three pitches less the last gap, and the window adds two
        // margins (spec 2.15: 92 + 32 = 124 for 24-pixel text).
        let fonts = vector_fonts();
        let names = options(&["Start", "Continue", "Quit"]);
        let placement = ChoicePlacement {
            separation: 5,
            ..SAMPLE_PLACEMENT
        }
        .scaled(2);
        let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, 2).unwrap();
        let cell = layout.text_height;
        let pitch = cell + 10;
        assert_eq!(layout.row_pitch, to_i32(pitch));
        assert_eq!(layout.window.3, 3 * pitch - 10 + 32);
        // The cursor: 3 px above and below the row, 4 px past the text, at
        // any scale.
        let ((x, y), (w, h)) = layout.cursor_box(1);
        assert_eq!(x, layout.text.0 - 4);
        assert_eq!(y, layout.text.1 + to_i32(pitch) - 3);
        assert_eq!((w, h), (layout.text_width + 8, cell + 6));
        // A margin under 4 caps the cursor's reach.
        let tight = ChoicePlacement {
            margin: (2, 2),
            ..placement
        };
        let layout = ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, tight, 2).unwrap();
        assert_eq!(layout.cursor_box(0).0.0, layout.text.0 - 2);
    }

    #[test]
    fn choice_rows_are_the_separation_times_half_the_draw_multiplier_apart() {
        // Section 10.1: byte 12 (system variable 159) in choice mode. Screen
        // branch `trunc(e0 * separation / 2)`; legacy branch the separation
        // scaled by the tile first: the UTF-8 3.x game's 9 at tile 16 is 4 logical
        // pixels, so rows 16 apart where `12 + 9` was 21.
        let names = options(&["Start", "Continue", "Quit"]);
        let pitch = |rule: LineSpacing, separation, scale: u32| {
            let mut fonts = vector_fonts();
            fonts.set_line_spacing(rule);
            let placement = ChoicePlacement {
                separation,
                ..SAMPLE_PLACEMENT
            }
            .scaled(scale);
            let layout =
                ChoiceLayout::scaled(&fonts, (640, 480), &names, 0, placement, scale).unwrap();
            layout.row_pitch - to_i32(layout.text_height)
        };
        let screen = LineSpacing::GameDat {
            tile: 16,
            legacy: false,
        };
        let legacy = LineSpacing::GameDat {
            tile: 16,
            legacy: true,
        };
        // The Sample Game at 2x: 5 -> 10, as before.
        assert_eq!(pitch(screen, 5, 2), 10);
        assert_eq!(pitch(screen, 9, 1), 9);
        assert_eq!(pitch(legacy, 9, 1), 4, "The UTF-8 3.x game");
        // The v2 game, v2.24: the constant.
        assert_eq!(pitch(LineSpacing::Fixed, 9, 1), 9);
    }

    #[test]
    fn message_lines_are_a_font_and_the_spacing_apart() {
        let mut fonts = vector_fonts().with_base_size(12);
        assert_eq!(line_height_scaled(&fonts, 2), 24 + 2 * 2, "the constant");
        fonts.set_line_spacing(LineSpacing::GameDat {
            tile: 16,
            legacy: false,
        });
        fonts.set_message_spacing(3);
        assert_eq!(line_height_scaled(&fonts, 2), 24 + 6, "Sample: pitch 30");
    }

    #[test]
    fn aligned_options_lose_their_tag_and_sit_within_the_text_block() {
        // `<C>`, `<R>` and `<L>` before an option place its row within the
        // block as wide as the widest option; the tag is neither measured nor
        // drawn.
        let fonts = vector_fonts();
        let names = options(&["<C>ii", "mmmm", "<R>ii", "<L>ii"]);
        let layout = ChoiceLayout::new(&fonts, (320, 240), &names, 0, SAMPLE_PLACEMENT).unwrap();
        assert_eq!(layout.rows, ["ii", "mmmm", "ii", "ii"]);
        let wide = u32::try_from(fonts.text_width(0, "mmmm", 16)).unwrap();
        let narrow = u32::try_from(fonts.text_width(0, "ii", 16)).unwrap();
        assert_eq!(layout.text_width, wide);
        assert!(narrow < wide);
        let left = layout.text.0;
        assert_eq!(layout.row_x(0), left + to_i32(wide - narrow) / 2);
        assert_eq!(layout.row_x(1), left);
        assert_eq!(layout.row_x(2), left + to_i32(wide - narrow));
        assert_eq!(layout.row_x(3), left);
    }

    #[test]
    fn a_centered_option_is_drawn_centered() {
        let fonts = vector_fonts();
        let images = no_images();
        let ink_left = |names: &[&str]| {
            let style = WindowStyle {
                skin: &PLAIN_SKIN,
                images: &images,
                fonts: &fonts,
                scale: 1,
            };
            let mut fb = FrameBuffer::new(320, 240);
            let look = ChoiceLook {
                opacity: 255,
                cursor_shown: false,
                ..ChoiceLook::default()
            };
            render_choices(&mut fb, &options(names), 0, SAMPLE_PLACEMENT, style, look);
            // The first row's leftmost text pixel.
            let layout =
                ChoiceLayout::new(&fonts, (320, 240), &options(names), 0, SAMPLE_PLACEMENT)
                    .unwrap();
            let (top, height) = (layout.text.1, to_i32(layout.text_height));
            (0..fb.width).find(|&x| {
                (top..top + height).any(|y| fb.get_pixel(x, y.unsigned_abs()) == Some(DIALOG_TEXT))
            })
        };
        let left = ink_left(&["ii", "mmmm"]).unwrap();
        let centered = ink_left(&["<C>ii", "mmmm"]).unwrap();
        assert!(centered > left + 4, "{left} {centered}");
        // The tag itself is never drawn: a lone tagged option is the same
        // as an untagged one.
        assert_eq!(ink_left(&["<C>ii"]), ink_left(&["ii"]));
    }

    #[test]
    fn scaled_choices_are_drawn_at_the_scaled_font_size() {
        let fonts = vector_fonts();
        let images = no_images();
        let draw = |scale: u32| {
            let style = WindowStyle {
                skin: &PLAIN_SKIN,
                images: &images,
                fonts: &fonts,
                scale,
            };
            let mut fb = FrameBuffer::new(320 * scale, 240 * scale);
            let look = ChoiceLook {
                opacity: 255,
                cursor_shown: false,
                ..ChoiceLook::default()
            };
            let names = options(&["mm"]);
            render_choices(
                &mut fb,
                &names,
                0,
                SAMPLE_PLACEMENT.scaled(scale),
                style,
                look,
            );
            fb
        };
        let ink = |fb: &FrameBuffer| {
            let rows: Vec<u32> = (0..fb.height)
                .filter(|&y| (0..fb.width).any(|x| fb.get_pixel(x, y) == Some(DIALOG_TEXT)))
                .collect();
            (
                rows.first().copied().unwrap(),
                rows.last().copied().unwrap(),
            )
        };
        let (small, large) = (ink(&draw(1)), ink(&draw(2)));
        // 'm' at 32 is about twice as tall as at 16.
        let (small_h, large_h) = (small.1 - small.0, large.1 - large.0);
        assert!(large_h >= 2 * small_h - 1, "{small_h} {large_h}");
    }

    #[test]
    fn a_scaled_message_window_is_drawn_at_presentation_size() {
        let fonts = vector_fonts();
        let images = no_images();
        let style = WindowStyle {
            skin: &PLAIN_SKIN,
            images: &images,
            fonts: &fonts,
            scale: 2,
        };
        let mut fb = FrameBuffer::new(640, 480);
        render_dialog(&mut fb, &text("m"), None, style);
        let layout = DialogLayout::scaled(&fonts, 640, 480, &text("m"), |_| None, 2).unwrap();
        // No frame: only the text is drawn, inside the layout.
        assert_eq!(fb.get_pixel(layout.x, layout.y), Some(Color::BLACK));
        assert_eq!(fb.get_pixel(layout.x + 1, layout.y + 1), Some(Color::BLACK));
        let inside = |x: u32, y: u32| {
            (layout.x..layout.x + layout.width).contains(&x)
                && (layout.y..layout.y + layout.height).contains(&y)
        };
        let ink: Vec<(u32, u32)> = (0..fb.height)
            .flat_map(|y| (0..fb.width).map(move |x| (x, y)))
            .filter(|&(x, y)| fb.get_pixel(x, y) == Some(DIALOG_TEXT))
            .collect();
        assert!(!ink.is_empty());
        assert!(ink.iter().all(|&(x, y)| inside(x, y)));
    }

    #[test]
    fn sub_font_markers_survive_wrapping() {
        let fonts = vector_fonts();
        let expanded = text("\\font[1]abc");
        let layout = DialogLayout::new(&fonts, 320, 240, &expanded, |_| None).unwrap();
        assert_eq!(layout.lines, ["abc"]);
        let slots: Vec<usize> = layout.text.glyphs.iter().map(|g| g.font).collect();
        assert_eq!(slots, [1, 1, 1]);
    }

    #[test]
    fn vector_text_is_antialiased_into_the_window() {
        let fonts = vector_fonts();
        let images = no_images();
        let style = WindowStyle {
            skin: &PLAIN_SKIN,
            images: &images,
            fonts: &fonts,
            scale: 1,
        };
        let mut fb = FrameBuffer::new(320, 240);
        render_dialog(&mut fb, &text("m"), None, style);
        let layout = DialogLayout::plain(&fonts, 320, 240, "m").unwrap();
        let (left, top) = (
            to_i32(layout.x + DIALOG_PADDING),
            to_i32(layout.y + DIALOG_PADDING) + 1,
        );
        let colors: Vec<Color> = (0..16)
            .flat_map(|dy| (0..16).map(move |dx| (dx, dy)))
            .filter_map(|(dx, dy)| {
                fb.get_pixel((left + dx).unsigned_abs(), (top + dy).unsigned_abs())
            })
            .collect();
        assert!(colors.contains(&DIALOG_TEXT), "fully covered pixels");
        let partial = colors
            .iter()
            .filter(|&&c| c != DIALOG_TEXT && c != WINDOW_FILL && c.r > 20)
            .count();
        assert!(partial > 0, "edge pixels blend the glyph into the window");
    }

    #[test]
    fn choices_are_as_wide_as_their_longest_option_in_pixels() {
        let fonts = vector_fonts();
        let placement = ChoicePlacement {
            x: 160,
            y: 100,
            center: (160, 120),
            margin: (0, 0),
            separation: 2,
            legacy_tile: None,
        };
        let layout =
            ChoiceLayout::new(&fonts, (320, 240), &options(&["mm", "iiii"]), 0, placement).unwrap();
        // 'mm' is 26 pixels, 'iiii' 20; two rows 18 apart less the 2 gap.
        assert_eq!((layout.text_width, layout.window.3), (26, 34));
        assert_eq!(layout.text, (160 - 13, 100));
        // The cursor box is a font size and two overhangs tall.
        assert_eq!(layout.cursor_box(1).1, (26, 16 + 6));
        assert_eq!(layout.cursor_box(1).0.1, 100 - 3 + 18);
    }

    #[test]
    fn the_text_entry_cursor_follows_proportional_widths() {
        let fonts = vector_fonts();
        let mut fb = FrameBuffer::new(320, 240);
        render_text_entry(&mut fb, &fonts, "", "mi", 2, true, &NO_SKIN, 1);
        // Cursor after 'm' (13) and 'i' (5) in the second line of a box at
        // the screen's bottom.
        let height = 2 * line_height_px(&fonts, 1) + 2 * DIALOG_PADDING;
        let top = 240 - DIALOG_MARGIN - height;
        let line_y = top + DIALOG_PADDING + line_height_px(&fonts, 1) + 1;
        let x = DIALOG_MARGIN + DIALOG_PADDING + 18;
        assert_eq!(fb.get_pixel(x, line_y), Some(DIALOG_TEXT));
        assert_eq!(fb.get_pixel(x, line_y + 15), Some(DIALOG_TEXT));
    }
}
