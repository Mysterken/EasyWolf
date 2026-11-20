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

use wolf_core::choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow};
use wolf_core::message::Reveal;
use wolf_core::picture::BlendMode;
use wolf_core::text_codes::{
    Align, DialogControl, ExpandedText, FormatCode, InlineImage, LayoutCode, TextLine, TextSpan,
};
use wolf_core::{ChoiceColor, ChoiceImage};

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
/// (`message_spacing_px`).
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
    /// System variable 1 "Message Window X"; `-1` places the text automatically.
    pub x: i32,
    /// System variable 2 "Message Window Y"; `-1` places the text automatically.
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
/// Default text color of dialog text: opaque white.
pub const DIALOG_TEXT: Color = Color::WHITE;
/// Width in logical pixels of the downward-triangle continue marker drawn when the skin has no pause image.
pub const INDICATOR_SIZE: u32 = 5;

/// The images of `SysDataBase` type 10 "Window Images" the windows are drawn
/// with, and the colors of type 12 "Text Colors".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowSkin {
    /// Data 1 "Choice Window" (`SystemFile/WindowBase.png`).
    pub window: Option<Texture>,
    /// Data 1 names no image (an empty file name): Game.exe draws the choice
    /// window without any frame, so the fallback frame of a skin that is not
    /// loaded from a game is not drawn behind the options.
    pub window_unnamed: bool,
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
    /// The window skin (frame and fill images) the windows are drawn with.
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
    /// The system variables that place the icon.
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
    /// How the choice cursor is drawn.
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
    /// Cursor opacity, `0` invisible to `255` opaque.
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
/// The size class of a tile in the legacy choice window's drawing: 2 for 40,
/// 1 for 32, else 0 (Game.exe tests the tile size against those two).
fn legacy_class(tile: i32) -> i32 {
    match tile {
        40 => 2,
        32 => 1,
        _ => 0,
    }
}

/// The rectangle a legacy choice window's frame is drawn in, for the layout
/// `window` of tile size `tile` on a screen `scale` times the logical one.
/// Confirmed in a v2.01 executable at tile 16: the frame spans `X - 1` to `X +
/// W - 8` and `Y` to `Y + H - 10`, where `X`, `Y`, `W` and `H` are the
/// layout's. The code has terms for tiles 32 and 40 as well (`W + 3`, `H +
/// 2` and `W + 13`), which no capture of those has confirmed: their frame
/// stays the window.
fn legacy_frame_rect(window: (i32, i32, u32, u32), tile: i32, scale: u32) -> (i32, i32, u32, u32) {
    if legacy_class(tile) != 0 {
        return window;
    }
    let (x, y, width, height) = window;
    let at = |n: i32| n.saturating_mul(to_i32(scale.max(1)));
    (
        x.saturating_sub(at(1)),
        y,
        u32::try_from(to_i32(width).saturating_sub(at(7))).unwrap_or(0),
        u32::try_from(to_i32(height).saturating_sub(at(10))).unwrap_or(0),
    )
}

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
    /// for a tile 16 window below 2.30, whose frame is 1 pixel further left
    /// and 7 narrower, 10 shorter (`legacy_frame_rect`).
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
        screen: (u32, u32),
        options: &[String],
        cursor: usize,
        placement: ChoicePlacement,
        scale: u32,
    ) -> Option<Self> {
        Self::scaled_with_images(fonts, screen, options, &[], cursor, placement, scale)
    }

    /// [`Self::scaled`] for options that hold icons and images: `image_widths[i]` is the width in
    /// pixels the images of option `i` take on its row, beside its text (an option past the end
    /// has none).
    pub fn scaled_with_images(
        fonts: &FontEngine,
        (screen_width, screen_height): (u32, u32),
        options: &[String],
        image_widths: &[u32],
        cursor: usize,
        placement: ChoicePlacement,
        scale: u32,
    ) -> Option<Self> {
        let image_width = |option: usize| image_widths.get(option).copied().unwrap_or(0);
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
            .choice_spacing_px(
                placement.separation.max(0),
                to_i32(scale.max(1)),
                placement.legacy_tile,
            )
            .unsigned_abs();
        let pitch = cell.saturating_add(spacing);
        let max_rows = (screen_height.checked_sub(frame_y)? + spacing) / pitch.max(1);
        if max_width < cell || max_rows == 0 || options.is_empty() {
            return None;
        }
        let options: Vec<(Align, String)> = options.iter().map(|o| split_align(o)).collect();
        let longest = options
            .iter()
            .enumerate()
            .map(|(i, (_, o))| {
                u32::try_from(fonts.text_width(0, o, to_i32(cell)))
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
            .map(|(align, o)| (*align, fit_width(fonts, o, width, to_i32(cell))))
            .unzip();
        let row_places = aligns
            .into_iter()
            .zip(&rows)
            .enumerate()
            .map(|(row_index, (align, row))| {
                let used = fonts.text_width(0, row, to_i32(cell));
                let used = u32::try_from(used)
                    .unwrap_or(0)
                    .saturating_add(image_width(first.saturating_add(row_index)));
                (align, used)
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
        };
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
    /// the tile size and `class` 2 for 40, 1 for 32, else 0 (the drawing
    /// code's terms, which the mouse hit test shares):
    /// - left `X + 2 T / 10 + 4 T / 10 - 8`, `- 3` when `class` is 0;
    /// - right `X + W - 4 T / 10` plus 3 (`class` 1), 13 (`class` 2) or
    ///   -9 (`class` 0); at tile 32 that is `X + W - 9`, the v2 game's
    ///   measured bar;
    /// - top `Y + rowTop + 4 T / 10`, one more when `class` is 0;
    /// - bottom `Y + rowTop + rowH + 4 T / 10 + 3`.
    fn legacy_cursor_box(&self, row: usize, tile: i32, scale: i32) -> ((i32, i32), (u32, u32)) {
        let (x, y, width, _) = self.window;
        let at = |n: i32| n.saturating_mul(scale);
        let inset = legacy_tenths(tile, 4);
        let class = legacy_class(tile);
        let row_top = self
            .row_pitch
            .saturating_mul(i32::try_from(row).unwrap_or(i32::MAX));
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
fn choice_image_size(style: WindowStyle<'_>, image: &ChoiceImage) -> Option<(i32, i32)> {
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
    let fonts = style.fonts;
    let widths = choice_image_widths(images, style);
    let Some(layout) = ChoiceLayout::scaled_with_images(
        fonts,
        (dest.width, dest.height),
        options,
        &widths,
        cursor,
        placement,
        style.scale,
    ) else {
        return;
    };
    if look.opacity > 0 && !style.skin.window_unnamed {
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
            let row_images = images.get(index).map_or(&[][..], Vec::as_slice);
            let mut pen = layout.row_x(row);
            // Draws the images that come before character `at`, moving the pen past each.
            let mut next_image = 0;
            let mut draw_images_before = |dest: &mut FrameBuffer, pen: &mut i32, at: usize| {
                while let Some(image) = row_images.get(next_image).filter(|i| i.at <= at) {
                    next_image += 1;
                    let (Some((width, height)), Some(texture)) = (
                        choice_image_size(style, image),
                        style.images.get(&image.image),
                    ) else {
                        continue;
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
            };
            for (at, c) in line.chars().enumerate() {
                draw_images_before(dest, &mut pen, at);
                // The last code at or before this character holds.
                let color = runs
                    .iter()
                    .rfind(|run| run.from <= at)
                    .map_or(text_color, |run| style.skin.text_color(run.row));
                fonts.draw_glyph(dest, (pen, row_y), 0, c, size, color);
                pen = pen.saturating_add(fonts.advance(0, c, size));
            }
            // Those after the last character.
            draw_images_before(dest, &mut pen, usize::MAX);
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
        colors: EntryColors {
            text: DIALOG_TEXT,
            ime_bg: None,
            underline: DIALOG_TEXT,
        },
    };
    draw_entry_line(dest, fonts, &line, (text, cursor), preedit, show_cursor);
}

/// The colors a typed line is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryColors {
    /// The typed and composed characters.
    pub text: Color,
    /// A fill behind the composition, when the game defines one.
    pub ime_bg: Option<Color>,
    /// The composition's underline and the bar cursor.
    pub underline: Color,
}

/// Where and how wide a typed line goes, and in what.
struct EntryLine {
    /// Top-left of the text.
    origin: (i32, i32),
    /// The width the text may take, in pixels.
    avail: u32,
    /// The glyph size, in pixels.
    size: i32,
    colors: EntryColors,
}

/// The typed text of a keyboard input as Game.exe draws it for command 122 source 3
/// (`DrawKeyInputString`): no window, the text starting at (`x`, `y`) in logical pixels
/// (times `scale`), in the game's base font size, running to the right edge of `dest`.
/// `text` has the bar `cursor` before its `cursor`-th character when `show_cursor`; `preedit` is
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
        colors,
    };
    draw_entry_line(dest, fonts, &line, (text, cursor), preedit, show_cursor);
}

/// Draws one typed line with its composition, underline and cursor bar, scrolled to keep the
/// bar in view.
fn draw_entry_line(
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
            .map(|&c| advance_px(fonts, 0, c, size))
            .fold(0u32, u32::saturating_add)
    };
    let first = (0..=bar)
        .find(|&first| width_of(&chars[first..bar]) < avail)
        .unwrap_or(bar);
    let rest: String = chars[first..].iter().collect();
    let shown = fit_width(fonts, &rest, avail, size);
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
    fonts.draw_text(dest, (left, line_y), &shown, size, colors.text);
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
        for row in -1..size + 1 {
            dest.blend_pixel(cursor_x, line_y + row, colors.underline);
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
mod tests;
