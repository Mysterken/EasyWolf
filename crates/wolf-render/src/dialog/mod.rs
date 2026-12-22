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
use wolf_core::{ChoiceColor, ChoiceImage, ChoiceRows, ChoiceStyle};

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

mod message_box;
pub use self::message_box::*;
mod wrap;
pub use self::wrap::*;
mod choice_box;
pub use self::choice_box::*;
mod key_input_box;
pub use self::key_input_box::*;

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
/// Where the text starts from the position given by system variables 1 and 2,
/// before the presentation scale. Both variables already give the exact text
/// origin, so there is no extra inset.
pub const MESSAGE_TEXT_INSET: (u32, u32) = (0, 0);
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
    /// `n`); a row outside the table draws black ([`Self::text_color`]).
    pub text_colors: Vec<Color>,
}

impl WindowSkin {
    /// The color of row `row` of type 12 "Text Colors": black for a row outside
    /// the table, and [`DIALOG_TEXT`] when the game has no table.
    pub fn text_color(&self, row: i32) -> Color {
        usize::try_from(row)
            .ok()
            .and_then(|row| self.text_colors.get(row))
            .copied()
            .unwrap_or(if self.text_colors.is_empty() {
                DIALOG_TEXT
            } else {
                Color::BLACK
            })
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

    /// The pulse's phase and frame counter, as a savestate keeps them.
    pub const fn raw(&self) -> (u32, u32) {
        (self.phase, self.counter)
    }

    /// The pulse at a `(phase, counter)` [`Self::raw`] read.
    pub const fn from_raw((phase, counter): (u32, u32)) -> Self {
        Self { phase, counter }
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

    /// The animation's counter, as a savestate keeps it.
    pub const fn raw(&self) -> u32 {
        self.counter
    }

    /// The animation at a counter [`Self::raw`] read.
    pub const fn from_raw(counter: u32) -> Self {
        Self { counter }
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

    /// The opacity, the window flag and the open flag, as a savestate keeps them.
    pub const fn raw(&self) -> (u8, bool, bool) {
        (self.opacity, self.window, self.open)
    }

    /// The fade at an `(opacity, window, open)` [`Self::raw`] read.
    pub const fn from_raw((opacity, window, open): (u8, bool, bool)) -> Self {
        Self {
            opacity,
            window,
            open,
        }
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
