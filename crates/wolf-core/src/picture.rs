//! Pictures (command 150): images, text and windows drawn over the map,
//! keyed by picture ID.
//!
//! They belong to the engine, not the map, so they stay up across map
//! transfers. Commands resolve their arguments when they run and are applied
//! here, at once or after their delay; [`Pictures::tick`], once per
//! simulation tick, runs delays, moves, fades and erases.
//!
//! Command 124 reads pictures back ([`picture_info`]); the sizes it needs
//! come from the host through [`PictureMetrics`].

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use crate::message::{Reveal, ShownMessage, Typewriter};
use crate::picture_effect::{PictureEffect, PictureEffects};
use crate::system_info::DEFAULT_PICTURE_TEXT_SPEED;
use crate::text_codes::ExpandedText;

/// Argument value meaning "keep the current value" ("Same" in the editor).
pub const SAME: i32 = -1_000_000;
/// Default zoom and color percentages.
pub const FULL_PERCENT: i32 = 100;
/// Most pictures one range Show creates. Erase, move, effect and reset
/// delay only visit pictures that exist, so Game.exe's wide ranges (map 151
/// erases millions of IDs) are not capped.
const MAX_SHOW_RANGE: i64 = 100_000;

/// Where a picture's image comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    /// An image file under `Data`, such as `Picture/FaceGraphic_Edy.png`.
    File(String),
    /// Text, drawn in the game font.
    Text(ExpandedText),
    /// A window of `width` x `height` pixels stretched from a 3 x 3 base
    /// image (`SystemFile/WindowBase.png`).
    Window {
        /// The image file the window's base is stretched from.
        file: String,
        /// Window width in pixels.
        width: i32,
        /// Window height in pixels.
        height: i32,
    },
}

impl PictureSource {
    /// The image file to load, if any.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::File(file) | Self::Window { file, .. } => Some(file),
            Self::Text(_) => None,
        }
    }
}

/// Which point of a picture sits at its position (header bits 12..16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    /// The picture's top-left corner sits at its position.
    #[default]
    TopLeft,
    /// The picture's center sits at its position.
    Center,
    /// The picture's bottom-left corner sits at its position.
    BottomLeft,
    /// The picture's top-right corner sits at its position.
    TopRight,
    /// The picture's bottom-right corner sits at its position.
    BottomRight,
    /// The middle of the picture's top edge sits at its position.
    TopCenter,
    /// The middle of the picture's bottom edge sits at its position.
    BottomCenter,
}

impl Anchor {
    /// Returns the anchor the header's code names (0 to 6), or `None` for another code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::TopLeft,
            1 => Self::Center,
            2 => Self::BottomLeft,
            3 => Self::TopRight,
            4 => Self::BottomRight,
            5 => Self::TopCenter,
            6 => Self::BottomCenter,
            _ => return None,
        })
    }

    /// The code command 124's "Origin" field (24) reads: `10 * column + row`, with the column
    /// (0 left, 1 center, 2 right) and the row (0 top, 1 center, 2 bottom) of the anchor point.
    pub fn origin_code(self) -> i32 {
        match self {
            Self::TopLeft => 0,
            Self::Center => 11,
            Self::BottomLeft => 2,
            Self::TopRight => 20,
            Self::BottomRight => 22,
            Self::TopCenter => 10,
            Self::BottomCenter => 12,
        }
    }

    /// Offset from the anchor point to the top-left corner of a `width` x
    /// `height` box.
    pub fn top_left_offset(self, width: i32, height: i32) -> (i32, i32) {
        let x = match self {
            Self::TopLeft | Self::BottomLeft => 0,
            Self::Center | Self::TopCenter | Self::BottomCenter => (width / 2).wrapping_neg(),
            Self::TopRight | Self::BottomRight => width.wrapping_neg(),
        };
        let y = match self {
            Self::TopLeft | Self::TopRight | Self::TopCenter => 0,
            Self::Center => (height / 2).wrapping_neg(),
            Self::BottomLeft | Self::BottomRight | Self::BottomCenter => height.wrapping_neg(),
        };
        (x, y)
    }

    /// [`Self::top_left_offset`] for a box that a negative zoom mirrors on the `flip` axes.
    ///
    /// Game.exe places the box with the zoom's sign: the anchor's share of the size is taken from
    /// the signed size, so the mirrored image stands on the other side of the anchor point (a
    /// bottom-right picture at `x` with zoom -100 % fills `x..x + width`, not `x - width..x`).
    pub fn mirrored_top_left_offset(
        self,
        width: i32,
        height: i32,
        flip: (bool, bool),
    ) -> (i32, i32) {
        let (x, y) = self.top_left_offset(width, height);
        (
            if flip.0 {
                width.wrapping_neg().wrapping_sub(x)
            } else {
                x
            },
            if flip.1 {
                height.wrapping_neg().wrapping_sub(y)
            } else {
                y
            },
        )
    }
}

/// How a picture is composited (header bits 8..12; `0xF` keeps the current
/// mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    /// Plain alpha blending.
    #[default]
    Normal,
    /// Additive blending.
    Add,
    /// Subtractive blending.
    Subtract,
    /// Multiplicative blending.
    Multiply,
}

impl BlendMode {
    /// Returns the blend mode the header's code names (0 to 3), or `None` for another code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Normal,
            1 => Self::Add,
            2 => Self::Subtract,
            3 => Self::Multiply,
            _ => return None,
        })
    }

    /// The code command 124's "Blend Mode" field (30) reads, the inverse of [`Self::from_code`].
    pub fn code(self) -> i32 {
        match self {
            Self::Normal => 0,
            Self::Add => 1,
            Self::Subtract => 2,
            Self::Multiply => 3,
        }
    }
}

/// A free-transform picture's corners in Game.exe's slot order (
/// X, Y): top-left, top-right, bottom-left, bottom-right.
pub type Corners = [(i32, i32); 4];

/// The interpolated part of a picture's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureLook {
    /// Horizontal position in pixels.
    pub x: i32,
    /// Vertical position in pixels.
    pub y: i32,
    /// 0 (invisible) to 255.
    pub opacity: i32,
    /// Percent.
    pub zoom_width: i32,
    /// Vertical zoom in percent.
    pub zoom_height: i32,
    /// Tenths of a degree, clockwise (drawn on file pictures).
    pub angle: i32,
    /// Red, green, blue percentages (100 unchanged).
    pub color: [i32; 3],
    /// The four corners the image is stretched to (command 150 header bit
    /// 26; file pictures only), in place of the position, zoom and angle.
    pub free_transform: Option<Corners>,
}

impl Default for PictureLook {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            opacity: 255,
            zoom_width: FULL_PERCENT,
            zoom_height: FULL_PERCENT,
            angle: 0,
            color: [FULL_PERCENT; 3],
            free_transform: None,
        }
    }
}

impl PictureLook {
    /// `self` moved `elapsed / duration` of the way to `to`, each value
    /// linearly, rounded toward `self`; corners as Game.exe draws them
    /// ([`corners_toward`]).
    fn toward(&self, to: &Self, elapsed: u32, duration: u32) -> Self {
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "the difference is of `i32`s widened to `i64` and the divisor is at least 1; the product and the sum wrap explicitly"
        )]
        let lerp = |a: i32, b: i32| {
            let step = (i64::from(b) - i64::from(a)).wrapping_mul(i64::from(elapsed))
                / i64::from(duration.max(1));
            i32::try_from(i64::from(a).wrapping_add(step)).unwrap_or(b)
        };
        let ([r, g, b], [to_r, to_g, to_b]) = (self.color, to.color);
        Self {
            x: lerp(self.x, to.x),
            y: lerp(self.y, to.y),
            opacity: lerp(self.opacity, to.opacity),
            zoom_width: lerp(self.zoom_width, to.zoom_width),
            zoom_height: lerp(self.zoom_height, to.zoom_height),
            angle: lerp(self.angle, to.angle),
            color: [lerp(r, to_r), lerp(g, to_g), lerp(b, to_b)],
            free_transform: match (self.free_transform, to.free_transform) {
                (Some(from), Some(dest)) => Some(corners_toward(from, dest, elapsed, duration)),
                (_, dest) => dest,
            },
        }
    }
}

/// Corners `elapsed / duration` of the way from `from` to `dest`, as the
/// draw and the moves work them out:
/// `dest + (from - dest) * remaining / duration` in integers, truncated
/// toward zero, so rounding goes toward `dest`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`duration` and `elapsed` are widened `u32`s, the divisor is at least 1, and `remaining <= duration` keeps the step within the `i32` difference; the product wraps explicitly"
)]
fn corners_toward(from: Corners, dest: Corners, elapsed: u32, duration: u32) -> Corners {
    let duration = i64::from(duration.max(1));
    let remaining = (duration - i64::from(elapsed)).max(0);
    let lerp = |a: i32, b: i32| {
        let step = (i64::from(a) - i64::from(b)).wrapping_mul(remaining) / duration;
        i32::try_from(i64::from(b) + step).unwrap_or(b)
    };
    map_corners(from, dest, |from, dest| {
        (lerp(from.0, dest.0), lerp(from.1, dest.1))
    })
}

/// The corners `f(a, b)` of each slot of `a` and `b`.
fn map_corners(
    a: Corners,
    b: Corners,
    f: impl Fn((i32, i32), (i32, i32)) -> (i32, i32),
) -> Corners {
    let mut out = [(0, 0); 4];
    for ((slot, a), b) in out.iter_mut().zip(a).zip(b) {
        *slot = f(a, b);
    }
    out
}

/// `corners` moved by `(dx, dy)`, saturating.
pub fn offset_corners(corners: Corners, (dx, dy): (i32, i32)) -> Corners {
    corners.map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
}

/// A text picture's typewriter: the message window's, run at the speed the picture captured
/// when it was shown (system variable 11, [`Pictures::set_text_typewriter`]).
///
/// Its position is a finite `f64` that never reaches NaN, so equality is reflexive.
#[derive(Debug, Clone, PartialEq)]
struct TextTyping(Box<ShownMessage>);

impl Eq for TextTyping {}

/// A picture on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Where the picture's image comes from.
    pub source: PictureSource,
    /// Which point of the picture sits at its position.
    pub anchor: Anchor,
    /// How the picture is composited.
    pub blend: BlendMode,
    /// Cells across and down a file picture's image.
    pub divisions: (u32, u32),
    /// 1-based cell shown, row by row.
    pub pattern: i32,
    /// Drawn in map coordinates (scrolls with the map) instead of screen
    /// coordinates.
    pub link_to_scroll: bool,
    /// How it looks this tick.
    pub look: PictureLook,
    /// Command 290 effects: offset and tint drawn over the look.
    pub effects: PictureEffects,
    /// Drawing order (command 290 type 28):
    /// pictures draw by ascending `(z_order, id)` (the comparator),
    /// so a higher value draws above. 0 for a new picture (an
    /// erase removes the picture; Game.exe's instant erase clears it);
    /// a show over a shown picture and a move keep it (neither
    /// writes).
    pub z_order: i32,
    /// Frames the picture's last show, move or erase was given to run (command 124 field 32).
    /// It is kept after the transition finishes, and is 0 for a restored picture and for a
    /// change that took no frames.
    pub duration: u32,
    motion: Option<Motion>,
    /// Removed when its motion ends.
    erasing: bool,
    /// The typewriter of a text picture shown at a speed below the boot one; `None` once
    /// nothing is held back (every other picture, and a text shown at the boot speed).
    typing: Option<TextTyping>,
    /// When the picture was created, counted in the pictures shown: a show
    /// over a shown picture keeps it. A loaded picture has the order its
    /// save gives.
    shown_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Motion {
    from: PictureLook,
    to: PictureLook,
    elapsed: u32,
    duration: u32,
}

impl Picture {
    /// Where the current motion ends, or the current look.
    pub fn target(&self) -> PictureLook {
        self.motion.map_or(self.look, |m| m.to)
    }

    /// True while a move, fade or erase is under way.
    pub fn is_moving(&self) -> bool {
        self.motion.is_some()
    }

    /// Only file pictures take a free transform: Game.exe's text and
    /// window shows never test header bit 26 (the show type switch
    /// sends them past it), and a free-transform move
    /// on them is a plain move.
    fn takes_free_transform(&self) -> bool {
        matches!(self.source, PictureSource::File(_))
    }

    /// The corners a picture that is not free-transformed starts a free
    /// transform from: its anchored, zoomed box, as Game.exe's
    /// free-transform move works it out for a picture that is not moving
    /// (left, right, top, bottom). With `w`, `h` the cell zoomed, the box's
    /// top-left is the position less `(w/2, h/2)` (center), `(0, h)`
    /// (bottom-left), `(w, 0)` (top-right, and the centered-top and
    /// centered-bottom anchors, which take this branch too) or `(w, h)`
    /// (bottom-right); at resolution multiplier 1 the far
    /// edges get half a pixel more; each edge is truncated toward zero.
    ///
    /// Provisional: a picture caught mid-move starts from its current
    /// look and anchor here (Game.exe also eases the box between the old
    /// and new anchors); without `metrics` (or an image that
    /// does not load) the cell counts as empty.
    fn box_corners(&self, metrics: Option<&dyn PictureMetrics>) -> Corners {
        let (width, height) = metrics.and_then(|m| self.base_size(m)).unwrap_or((0, 0));
        let look = &self.look;
        let zoomed = |size: i32, percent: i32| f64::from(size) * f64::from(percent) / 100.0;
        let (w, h) = (
            zoomed(width, look.zoom_width),
            zoomed(height, look.zoom_height),
        );
        let (dx, dy) = match self.anchor {
            Anchor::TopLeft => (0.0, 0.0),
            Anchor::Center => (w * 0.5, h * 0.5),
            Anchor::BottomLeft => (0.0, h),
            Anchor::TopRight | Anchor::TopCenter | Anchor::BottomCenter => (w, 0.0),
            Anchor::BottomRight => (w, h),
        };
        let (left, top) = (f64::from(look.x) - dx, f64::from(look.y) - dy);
        let (right, bottom) = (left + w + 0.5, top + h + 0.5);
        let (left, top, right, bottom) = (
            trunc_to_i32(left),
            trunc_to_i32(top),
            trunc_to_i32(right),
            trunc_to_i32(bottom),
        );
        [(left, top), (right, top), (left, bottom), (right, bottom)]
    }

    /// Ends a free transform for a show without one:
    /// the position, current and target, becomes the middle of the current
    /// corners (their sum times 0.25, truncated).
    fn end_free_transform(&mut self) {
        let Some(corners) = self.look.free_transform else {
            return;
        };
        let (x, y) = corner_middle(corners);
        let clear = |look: &mut PictureLook| {
            look.x = x;
            look.y = y;
            look.free_transform = None;
        };
        clear(&mut self.look);
        if let Some(motion) = &mut self.motion {
            clear(&mut motion.from);
            clear(&mut motion.to);
        }
    }

    /// Command 124 fields 13..=20: one
    /// corner coordinate, `dest + (start - dest) * remaining / duration`
    /// in floating point then truncated (the draw truncates first, so the
    /// two can differ by one mid-move), or -1 without a free transform.
    fn corner_field(&self, index: usize) -> i32 {
        // A field past the eighth names no corner coordinate, like no free
        // transform.
        let pick = |corners: Corners| {
            let &(x, y) = corners.get(index / 2)?;
            Some(if index.is_multiple_of(2) { x } else { y })
        };
        let Some(dest) = self.target().free_transform.and_then(pick) else {
            return -1;
        };
        let Some((motion, start)) = self.motion.and_then(|m| {
            let start = m.from.free_transform.and_then(pick)?;
            Some((m, start))
        }) else {
            return dest;
        };
        let duration = f64::from(motion.duration.max(1));
        let remaining = f64::from(motion.duration.saturating_sub(motion.elapsed));
        let value = f64::from(dest) + (f64::from(start) - f64::from(dest)) * remaining / duration;
        trunc_to_i32(value)
    }

    /// Changes the look to `to` over `duration` ticks (at once for 0).
    fn transition(&mut self, to: PictureLook, duration: u32) {
        self.duration = duration;
        if duration == 0 {
            self.look = to;
            self.motion = None;
        } else {
            self.motion = Some(Motion {
                from: self.look,
                to,
                elapsed: 0,
                duration,
            });
        }
    }

    /// The cell shown: an auto pattern switch's pattern (command 290 types
    /// 8..=10, [`PictureEffects::pattern`]) over the picture's own.
    pub fn shown_pattern(&self) -> i32 {
        self.effects.pattern().unwrap_or(self.pattern)
    }

    /// What the typewriter of a text picture has shown so far, or `None` when the picture is
    /// not typing: every other picture, and a text shown at the boot speed
    /// ([`DEFAULT_PICTURE_TEXT_SPEED`]), whose glyphs all show at once.
    pub fn text_reveal(&self) -> Option<Reveal> {
        self.typing.as_ref().map(|typing| typing.0.reveal())
    }

    /// Whether a text picture has typed all its text: always for one that does not type.
    fn text_done(&self) -> bool {
        self.typing
            .as_ref()
            .is_none_or(|typing| typing.0.is_complete())
    }

    /// Advances the motion, the effects and the typewriter one tick; true when an erase
    /// finished.
    fn tick(&mut self, step: u32) -> bool {
        self.effects.tick();
        if let Some(typing) = &mut self.typing {
            // A picture has no key to answer a `\!`: it holds the text.
            typing.0.update(false);
        }
        let Some(motion) = &mut self.motion else {
            return self.erasing;
        };
        motion.elapsed = motion.elapsed.saturating_add(step);
        self.look = motion
            .from
            .toward(&motion.to, motion.elapsed, motion.duration);
        if motion.elapsed >= motion.duration {
            self.look = motion.to;
            self.motion = None;
            return self.erasing;
        }
        false
    }
}

/// An optional new value: `None` keeps the current one.
pub type Keep<T> = Option<T>;

/// The settings a show or move command gives; `None` fields keep the
/// picture's value (or the default for a new picture).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PictureChange {
    /// The new anchor.
    pub anchor: Keep<Anchor>,
    /// The new blend mode.
    pub blend: Keep<BlendMode>,
    /// The new cell grid (columns, rows) of a file picture's image.
    pub divisions: Keep<(u32, u32)>,
    /// The new 1-based cell shown.
    pub pattern: Keep<i32>,
    /// The new opacity, `0..=255`.
    pub opacity: Keep<i32>,
    /// The new horizontal position in pixels.
    pub x: Keep<i32>,
    /// The new vertical position in pixels.
    pub y: Keep<i32>,
    /// `x` and `y` are added to the current position.
    pub relative: bool,
    /// The new horizontal zoom in percent.
    pub zoom_width: Keep<i32>,
    /// The new vertical zoom in percent.
    pub zoom_height: Keep<i32>,
    /// The new angle in tenths of a degree, clockwise.
    pub angle: Keep<i32>,
    /// The new color tint (red, green, blue).
    pub color: Keep<[i32; 3]>,
    /// Free transform corners (header bit 26): replace the position, zoom
    /// and angle of a file picture; `relative` adds them to the current
    /// corners. Other pictures take `x` and `y` instead.
    pub free_transform: Keep<Corners>,
    /// Whether the picture scrolls with the map.
    pub link_to_scroll: bool,
    /// A move only: leave the picture's link to the scroll as it is and
    /// apply the position as given, without the camera conversion of
    /// [`link_to_scroll`](Self::link_to_scroll). The move function of
    /// 3.3x games ignores the link bit this way.
    pub preserve_link: bool,
    /// Ticks the change takes.
    pub duration: u32,
}

impl PictureChange {
    /// This change with its position converted between screen and map
    /// coordinates, for a picture whose linked state is `was_linked` and a
    /// camera at `(cx, cy)` (the setter and the move function
    /// `L` is the link bit, `R` the relative flag):
    ///
    /// - `L`: the position gives screen coordinates and is stored plus the
    ///   camera, unless it is an offset (`R`) of a picture that is already
    ///   linked, which is kept as it is;
    /// - not `L` on a linked picture: an offset becomes `offset - camera`
    ///   (missing coordinates count as offset 0), so the picture stays
    ///   where it was on screen; an absolute position is stored as given;
    /// - neither: as given.
    fn linked_for(&self, was_linked: bool, (cx, cy): (i32, i32)) -> Self {
        let add = |value: Keep<i32>, delta: i32| value.map(|v| v.saturating_add(delta));
        match (self.link_to_scroll, was_linked, self.relative) {
            (true, false, _) | (true, true, false) => Self {
                x: add(self.x, cx),
                y: add(self.y, cy),
                ..self.clone()
            },
            (false, true, true) => Self {
                x: Some(self.x.unwrap_or(0).saturating_sub(cx)),
                y: Some(self.y.unwrap_or(0).saturating_sub(cy)),
                ..self.clone()
            },
            _ => self.clone(),
        }
    }

    /// `look` with this change's values; the position stays when
    /// `positions` is false (a free transform: Game.exe's setters
    /// leave alone).
    fn apply_to(&self, look: &PictureLook, positions: bool) -> PictureLook {
        let position = |current: i32, value: Keep<i32>| match (value, self.relative) {
            _ if !positions => current,
            (Some(value), true) => current.saturating_add(value),
            (Some(value), false) => value,
            (None, _) => current,
        };
        PictureLook {
            x: position(look.x, self.x),
            y: position(look.y, self.y),
            opacity: self.opacity.map_or(look.opacity, |o| o.clamp(0, 255)),
            zoom_width: self.zoom_width.unwrap_or(look.zoom_width),
            zoom_height: self.zoom_height.unwrap_or(look.zoom_height),
            angle: self.angle.unwrap_or(look.angle),
            color: self.color.unwrap_or(look.color),
            free_transform: look.free_transform,
        }
    }
}

/// One decoded picture command, applied to every ID in `ids`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureCommand {
    /// First and last picture ID (equal for a single picture).
    pub ids: (i32, i32),
    /// Ticks before it takes effect.
    pub delay: u32,
    /// What the command does to the pictures.
    pub action: PictureAction,
}

/// What a picture command does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureAction {
    /// Shows a picture, replacing any shown under the same ID.
    Show {
        /// The picture's image source.
        source: PictureSource,
        /// The settings the picture starts with.
        change: PictureChange,
    },
    /// Changes the settings of pictures already shown.
    Move(PictureChange),
    /// Fades out over `duration` ticks, then removes the picture.
    Erase {
        /// Ticks the fade-out takes.
        duration: u32,
    },
    /// Starts an effect on every shown picture of the range (command 290).
    Effect(PictureEffect),
    /// Cancels the delayed commands waiting for these pictures.
    ResetDelay,
}

/// Every picture, by ID, drawn by ascending `(z_order, id)`
/// ([`Picture::z_order`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pictures {
    shown: BTreeMap<i32, Picture>,
    /// Delayed commands with the ticks they still wait, in issue order.
    pending: Vec<(u32, PictureCommand)>,
    /// The map camera in whole pixels, which pictures linked to the scroll
    /// are set against ([`Self::set_camera`]).
    camera: (i32, i32),
    /// The creation index the next new picture takes.
    next_shown: i64,
    /// Whether a Move keeps the picture's link to the scroll instead of
    /// taking it from the header (a v2.x game, [`Self::set_legacy_move`]).
    legacy_move: bool,
    /// Screenshot sources (`<SCREENSHOT>`, `<MAP_SCREENSHOT>`) a Show asked to
    /// capture again since the last [`Self::take_screenshot_requests`].
    screenshot_requests: Vec<String>,
    /// Whether a 0-frame Erase keeps the slot's effects and Z order until the
    /// end of the frame ([`Self::set_keep_erased_effects`]).
    keep_erased_effects: bool,
    /// The `(effects, z_order)` of the pictures a 0-frame Erase removed during
    /// the current tick, while `keep_erased_effects` is set.
    erased_in_tick: BTreeMap<i32, (PictureEffects, i32)>,
    /// The `(effects, z_order)` command 290 gave an ID whose delayed Show has
    /// not run yet: Game.exe allocates the slot when the Show is queued, so
    /// the effects wait there and the picture takes them when the Show runs.
    pending_effects: BTreeMap<i32, (PictureEffects, i32)>,
    /// Whether command 124's mouse hover counts the right and bottom edges
    /// ([`Self::set_hover_includes_far_edges`]).
    hover_includes_far_edges: bool,
    /// The typewriter a text picture takes when it is shown
    /// ([`Self::set_text_typewriter`]); `None` is the boot speed, everything at once.
    text_typewriter: Option<Typewriter>,
}

/// A picture as a loaded Game.exe save puts it back: the settled state, at
/// its target. What a save does not hold keeps a new picture's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredPicture {
    /// The picture's ID.
    pub id: i32,
    /// The picture's image source.
    pub source: PictureSource,
    /// The cell shown.
    pub pattern: i32,
    /// Position, opacity, zoom, angle and free transform corners; the color
    /// is the default (unchanged).
    pub look: PictureLook,
    /// The draw order key; pictures are drawn by ascending `(z_order, id)`.
    pub z_order: i32,
    /// The order the pictures were shown in: what a load reads from the
    /// save, and [`Pictures::restorable`] gives as the rank among the
    /// pictures held (0 for the first shown). It is saved in the
    /// word, which Game.exe uses as debug caller metadata and never to draw.
    pub show_order: i32,
    /// What a Game.exe save's picture record does not give: the default
    /// for a picture read from one, the picture's own for one the engine
    /// kept beside its save ([`crate::save`]).
    pub traits: PictureTraits,
}

/// How a picture is placed and composited, apart from its [`PictureLook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureTraits {
    /// Which point of the picture sits at its position.
    pub anchor: Anchor,
    /// How the picture is composited.
    pub blend: BlendMode,
    /// Cells across and down a file picture's image.
    pub divisions: (u32, u32),
    /// Drawn in map coordinates instead of screen coordinates.
    pub link_to_scroll: bool,
}

impl Default for PictureTraits {
    fn default() -> Self {
        Self {
            anchor: Anchor::default(),
            blend: BlendMode::default(),
            divisions: (1, 1),
            link_to_scroll: false,
        }
    }
}

impl Pictures {
    /// Creates an empty picture table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the typewriter the text pictures shown from now on take: system variable 11
    /// ([`crate::system_info::SYSTEM_PICTURE_TEXT_SPEED`]) as `speed`, the game's text
    /// `encoding` and the `frame_step`. A text picture keeps the one it was shown with
    /// (a delayed show takes it when the delay ends). `speed` at or above
    /// [`DEFAULT_PICTURE_TEXT_SPEED`] shows the whole text at once.
    pub fn set_text_typewriter(&mut self, typewriter: Typewriter) {
        self.text_typewriter = Some(Typewriter {
            open_delay: 0,
            ..typewriter
        });
    }

    /// The typewriter of a text picture shown now, or `None` when its text shows at once.
    fn typing_for(&self, source: &PictureSource) -> Option<TextTyping> {
        let PictureSource::Text(lines) = source else {
            return None;
        };
        let typewriter = self
            .text_typewriter
            .filter(|typewriter| typewriter.speed < DEFAULT_PICTURE_TEXT_SPEED)?;
        Some(TextTyping(Box::new(ShownMessage::from_expanded(
            lines.clone(),
            typewriter,
        ))))
    }

    /// Makes `pictures` the whole table, as a load does: Game.exe's picture
    /// list is the save's, so the pictures shown before, and the commands still
    /// waiting for their delay, are gone. A restored picture is idle: no
    /// motion, no effect.
    pub fn replace(&mut self, pictures: impl IntoIterator<Item = RestoredPicture>) {
        self.shown.clear();
        self.pending.clear();
        self.erased_in_tick.clear();
        self.pending_effects.clear();
        self.next_shown = 0;
        for restored in pictures {
            let shown_at = i64::from(restored.show_order);
            self.next_shown = self.next_shown.max(shown_at.saturating_add(1));
            self.shown.insert(
                restored.id,
                Picture {
                    source: restored.source,
                    anchor: restored.traits.anchor,
                    blend: restored.traits.blend,
                    divisions: restored.traits.divisions,
                    pattern: restored.pattern,
                    link_to_scroll: restored.traits.link_to_scroll,
                    look: restored.look,
                    effects: PictureEffects::default(),
                    z_order: restored.z_order,
                    duration: 0,
                    motion: None,
                    erasing: false,
                    typing: None,
                    shown_at,
                },
            );
        }
    }

    /// The pictures as a save holds them: each at the target of its move or
    /// fade, by ascending ID, with the order they were shown in among
    /// themselves. A picture on its way out is left out.
    pub fn restorable(&self) -> Vec<RestoredPicture> {
        let mut by_creation: Vec<_> = self
            .shown
            .iter()
            .filter(|(_, picture)| !picture.erasing)
            .map(|(&id, picture)| (picture.shown_at, id))
            .collect();
        by_creation.sort_unstable();
        self.shown
            .iter()
            .filter(|(_, picture)| !picture.erasing)
            .map(|(&id, picture)| RestoredPicture {
                id,
                source: picture.source.clone(),
                pattern: picture.pattern,
                look: picture.target(),
                z_order: picture.z_order,
                show_order: by_creation
                    .iter()
                    .position(|&(_, other)| other == id)
                    .and_then(|rank| i32::try_from(rank).ok())
                    .unwrap_or(0),
                traits: PictureTraits {
                    anchor: picture.anchor,
                    blend: picture.blend,
                    divisions: picture.divisions,
                    link_to_scroll: picture.link_to_scroll,
                },
            })
            .collect()
    }

    /// Tells the pictures where the map camera is, in whole pixels
    /// (truncated toward 0): a picture linked to the scroll is set in
    /// screen coordinates and stored in map coordinates.
    pub fn set_camera(&mut self, camera: (i32, i32)) {
        self.camera = camera;
    }

    /// Sets whether a Move preserves the picture's link to the scroll
    /// (a v2.x game) instead of overwriting it from header bit 25.
    pub fn set_legacy_move(&mut self, legacy: bool) {
        self.legacy_move = legacy;
    }

    /// Sets whether a 0-frame Erase keeps the slot's effects and Z order until
    /// the end of the frame (`adjusted_version` below
    /// [`crate::compat::CompatProfile::erase_resets_effects`]), so a Show of the same ID in that
    /// frame inherits them.
    pub fn set_keep_erased_effects(&mut self, keep: bool) {
        self.keep_erased_effects = keep;
        if !keep {
            self.erased_in_tick.clear();
        }
    }

    /// Sets whether command 124's mouse hover counts a picture's right and bottom edges as on it
    /// (`Game.dat` version below
    /// [`crate::compat::PICTURE_HOVER_EXCLUSIVE_VERSION`]; see
    /// [`crate::compat::CompatProfile::picture_hover_excludes_far_edges`]).
    pub fn set_hover_includes_far_edges(&mut self, includes: bool) {
        self.hover_includes_far_edges = includes;
    }

    /// Drains the screenshot sources (`<SCREENSHOT>`, `<MAP_SCREENSHOT>`) that
    /// a Show asked to capture again, even over a picture already showing
    /// them; each name appears once, in request order.
    pub fn take_screenshot_requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.screenshot_requests)
    }

    /// What command 124 reads of picture `id`'s `field` ([`picture_info`]), with a picture
    /// linked to the scroll read in screen coordinates: its stored map position less the
    /// camera, for X and Y and for the free transform corners (the same "less the scroll"
    /// Game.exe applies to them). A fog layer that tiles the map relies on it: it reads
    /// a cloud's position, adds the camera back and wraps it at the map's size.
    pub fn info(
        &self,
        id: i32,
        field: i32,
        metrics: Option<&dyn PictureMetrics>,
        mouse: (i32, i32),
    ) -> Option<i32> {
        use picture_field::{BOTTOM_RIGHT_Y, MAX_DELAY, MIN_DELAY, TOP_LEFT_X, X, Y};
        let picture = self.get(id);
        if picture.is_some() && matches!(field, MIN_DELAY | MAX_DELAY) {
            // The pending commands that name this picture, with their delay still to run.
            let delays = self
                .pending
                .iter()
                .filter(|(remaining, command)| {
                    *remaining >= 1
                        && (command.ids.0.min(command.ids.1)..=command.ids.0.max(command.ids.1))
                            .contains(&id)
                })
                .map(|(remaining, _)| *remaining);
            let delay = if field == MIN_DELAY {
                delays.min()
            } else {
                delays.max()
            };
            return Some(delay.map_or(-1, |d| i32::try_from(d).unwrap_or(i32::MAX)));
        }
        let view = HoverView {
            camera: self.camera,
            inclusive_far_edges: self.hover_includes_far_edges,
        };
        let value = picture_info_with(id, picture, field, metrics, mouse, view)?;
        let linked = picture.is_some_and(|p| p.link_to_scroll);
        let corner = (TOP_LEFT_X..=BOTTOM_RIGHT_Y).contains(&field)
            && picture.is_some_and(|p| p.look.free_transform.is_some());
        let (camera_x, camera_y) = self.camera;
        Some(match field {
            X if linked => value.saturating_sub(camera_x),
            Y if linked => value.saturating_sub(camera_y),
            _ if linked && corner => {
                // Corner fields alternate X, Y from field 13.
                let camera = if field.saturating_sub(TOP_LEFT_X) % 2 == 0 {
                    camera_x
                } else {
                    camera_y
                };
                value.saturating_sub(camera)
            }
            _ => value,
        })
    }

    /// Returns the picture shown under `id`, if any.
    pub fn get(&self, id: i32) -> Option<&Picture> {
        self.shown.get(&id)
    }

    /// Clears the command 290 effects of every shown picture (target 3,
    /// type 0).
    pub fn reset_effects(&mut self) {
        for picture in self.shown.values_mut() {
            picture.effects = PictureEffects::default();
        }
        self.erased_in_tick.clear();
    }

    /// Returns whether no picture is shown.
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    /// Returns the number of pictures shown.
    pub fn len(&self) -> usize {
        self.shown.len()
    }

    /// Pictures by ascending ID; the renderer orders them by
    /// [`Picture::z_order`] first.
    pub fn iter(&self) -> impl Iterator<Item = (i32, &Picture)> {
        self.shown.iter().map(|(&id, picture)| (id, picture))
    }

    /// The pictures whose ID is in `bounds`, by ascending ID.
    pub fn range(
        &self,
        bounds: impl std::ops::RangeBounds<i32>,
    ) -> impl DoubleEndedIterator<Item = (i32, &Picture)> {
        self.shown.range(bounds).map(|(&id, picture)| (id, picture))
    }

    /// Runs `command` now, or queues it for its delay, without image
    /// sizes ([`Pictures::apply_measured`]).
    pub fn apply(&mut self, command: PictureCommand) {
        self.apply_measured(command, None);
    }

    /// Runs `command` now, or queues it for its delay. `metrics` sizes the
    /// box a picture starts a free transform from.
    #[allow(clippy::too_many_lines)]
    pub fn apply_measured(
        &mut self,
        command: PictureCommand,
        metrics: Option<&dyn PictureMetrics>,
    ) {
        if command.delay > 0 && command.action != PictureAction::ResetDelay {
            if matches!(command.action, PictureAction::Show { .. }) {
                let (lo, hi) = (
                    command.ids.0.min(command.ids.1),
                    command.ids.0.max(command.ids.1),
                );
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "an `i32` widened to `i64` plus the constant 100,000 cannot overflow"
                )]
                let shown_hi = (i64::from(lo) + MAX_SHOW_RANGE - 1).min(i64::from(hi));
                for id in lo..=i32::try_from(shown_hi).unwrap_or(hi) {
                    if !self.shown.contains_key(&id) {
                        let inherited = self.erased_in_tick.get(&id).copied();
                        self.pending_effects
                            .entry(id)
                            .or_insert_with(|| inherited.unwrap_or((PictureEffects::default(), 0)));
                    }
                }
            }
            self.pending.push((command.delay, command));
            return;
        }
        let (lo, hi) = (
            command.ids.0.min(command.ids.1),
            command.ids.0.max(command.ids.1),
        );
        match command.action {
            PictureAction::Show { source, change } => {
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "an `i32` widened to `i64` plus the constant 100,000 cannot overflow"
                )]
                let shown_hi = (i64::from(lo) + MAX_SHOW_RANGE - 1).min(i64::from(hi));
                for id in lo..=i32::try_from(shown_hi).unwrap_or(hi) {
                    self.show(id, source.clone(), &change, metrics);
                }
            }
            PictureAction::Move(change) => {
                let (camera, legacy) = (self.camera, self.legacy_move);
                for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
                    // A legacy (v2.x) Move has no header link bit, and the move
                    // function of 3.3x games ignores it: the change is applied
                    // as given and the picture keeps its link.
                    if legacy || change.preserve_link {
                        move_picture(picture, &change, metrics);
                    } else {
                        let linked = change.linked_for(picture.link_to_scroll, camera);
                        move_picture(picture, &linked, metrics);
                        picture.link_to_scroll = change.link_to_scroll;
                    }
                }
            }
            PictureAction::Erase { duration } => {
                if duration == 0 {
                    let keep = self.keep_erased_effects;
                    let erased = &mut self.erased_in_tick;
                    self.shown.retain(|id, picture| {
                        let erase = (lo..=hi).contains(id);
                        if erase && keep {
                            erased.insert(*id, (picture.effects, picture.z_order));
                        }
                        !erase
                    });
                } else {
                    for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
                        let to = PictureLook {
                            opacity: 0,
                            ..picture.target()
                        };
                        picture.transition(to, duration);
                        picture.erasing = true;
                    }
                }
            }
            PictureAction::Effect(effect) => {
                for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
                    match effect {
                        PictureEffect::ZOrder(z_order) => picture.z_order = z_order,
                        _ => picture.effects.apply(effect),
                    }
                }
                for (effects, z_order) in self.pending_effects.range_mut(lo..=hi).map(|(_, e)| e) {
                    match effect {
                        PictureEffect::ZOrder(z) => *z_order = z,
                        _ => effects.apply(effect),
                    }
                }
                if self.keep_erased_effects {
                    for (effects, z_order) in self.erased_in_tick.range_mut(lo..=hi).map(|(_, e)| e)
                    {
                        match effect {
                            PictureEffect::ZOrder(z) => *z_order = z,
                            _ => effects.apply(effect),
                        }
                    }
                }
            }
            PictureAction::ResetDelay => {
                // Only the IDs inside `lo..=hi` lose their pending commands;
                // a queued range that overlaps keeps its outside parts.
                let queued = std::mem::take(&mut self.pending);
                for (delay, pending) in queued {
                    let (a, b) = (
                        pending.ids.0.min(pending.ids.1),
                        pending.ids.0.max(pending.ids.1),
                    );
                    if b < lo || a > hi {
                        self.pending.push((delay, pending));
                        continue;
                    }
                    if a < lo {
                        let mut below = pending.clone();
                        below.ids = (a, lo.saturating_sub(1));
                        self.pending.push((delay, below));
                    }
                    if b > hi {
                        let mut above = pending;
                        above.ids = (hi.saturating_add(1), b);
                        self.pending.push((delay, above));
                    }
                }
                let queued = &self.pending;
                self.pending_effects.retain(|id, _| {
                    queued.iter().any(|(_, command)| {
                        matches!(command.action, PictureAction::Show { .. })
                            && (command.ids.0.min(command.ids.1)..=command.ids.0.max(command.ids.1))
                                .contains(id)
                    })
                });
            }
        }
    }

    /// Shows picture `id`. A picture already shown under that ID changes
    /// from its current look; a new one fades in from transparent over the
    /// change's duration (provisional, not confirmed), its free transform
    /// corners in place at once (Game.exe sets both ends).
    ///
    /// Over a picture shown before, a free transform starts from the old
    /// picture's box or corners; a show without one ends it
    /// ([`Picture::end_free_transform`]).
    fn show(
        &mut self,
        id: i32,
        source: PictureSource,
        change: &PictureChange,
        metrics: Option<&dyn PictureMetrics>,
    ) {
        if let PictureSource::File(name) = &source
            && matches!(name.as_str(), "<SCREENSHOT>" | "<MAP_SCREENSHOT>")
            && !self.screenshot_requests.contains(name)
        {
            self.screenshot_requests.push(name.clone());
        }
        // The link conversion of the setter, against
        // the linked state of the picture shown under this ID, if any.
        let was_linked = self.shown.get(&id).is_some_and(|p| p.link_to_scroll);
        let shifted = change.linked_for(was_linked, self.camera);
        let change = &shifted;
        // A picture fading out (command 150 erase with a duration) is brought back by a new show
        // as a new picture would appear, not left to finish its erase: a save screen that fades
        // its pictures out, saves, and shows them again a few frames later, inside the fade. It
        // keeps its effects, drawing order and age, as a show over a shown picture does.
        let waiting = self.pending_effects.remove(&id);
        let revived = self
            .shown
            .get(&id)
            .filter(|picture| picture.erasing)
            .map(|picture| (picture.effects, picture.z_order, picture.shown_at));
        if revived.is_some() {
            self.shown.remove(&id);
        }
        let mut picture = match self.shown.remove(&id) {
            Some(mut picture) => {
                if change.free_transform.is_none() {
                    picture.end_free_transform();
                } else if picture.look.free_transform.is_none() {
                    picture.look.free_transform = Some(picture.box_corners(metrics));
                }
                picture.source = source.clone();
                move_picture(&mut picture, change, metrics);
                picture
            }
            None => {
                let (effects, z_order) = revived.map_or_else(
                    || {
                        let erased = self.erased_in_tick.remove(&id);
                        waiting.or(erased).unwrap_or((PictureEffects::default(), 0))
                    },
                    |(effects, z_order, _)| (effects, z_order),
                );
                let mut full =
                    change.apply_to(&PictureLook::default(), change.free_transform.is_none());
                full.free_transform = change.free_transform;
                let mut picture = Picture {
                    source: source.clone(),
                    anchor: change.anchor.unwrap_or_default(),
                    blend: change.blend.unwrap_or_default(),
                    divisions: (1, 1),
                    pattern: change.pattern.unwrap_or(1),
                    link_to_scroll: false,
                    look: PictureLook { opacity: 0, ..full },
                    effects,
                    z_order,
                    duration: 0,
                    motion: None,
                    erasing: false,
                    typing: None,
                    shown_at: revived.map_or(self.next_shown, |(_, _, at)| at),
                };
                if revived.is_none() {
                    self.next_shown = self.next_shown.saturating_add(1);
                }
                picture.transition(full, change.duration);
                picture
            }
        };
        picture.typing = self.typing_for(&source);
        picture.source = source;
        picture.link_to_scroll = change.link_to_scroll;
        if let Some(divisions) = change.divisions {
            picture.divisions = divisions;
        }
        self.shown.insert(id, picture);
    }

    /// Advances one tick without image sizes ([`Pictures::tick_measured`]).
    pub fn tick(&mut self) {
        self.tick_measured(None);
    }

    /// Advances one tick at the full 60 frames a second.
    pub fn tick_measured(&mut self, metrics: Option<&dyn PictureMetrics>) {
        self.tick_measured_by(metrics, 1);
    }

    /// Advances one tick: delayed commands whose time came run (sized by
    /// `metrics`), then every motion steps, and finished erases are removed.
    /// Delays, moves and effects count down by `frame_step`, Game.exe's
    /// frame step.
    ///
    /// Like Game.exe (`WolfPicture::Tick`, which tests the remaining delay
    /// before subtracting the step), a command runs only when its delay is
    /// already `0` at the start of the tick, and the others count down. A
    /// command queued with `delay = n` therefore counts down at the end of
    /// the frame that queued it and runs `n` frames later, the same frame an
    /// event's `Wait(n)` resumes on.
    pub fn tick_measured_by(&mut self, metrics: Option<&dyn PictureMetrics>, frame_step: u32) {
        let step = frame_step.max(1);
        let mut due = Vec::new();
        self.pending.retain_mut(|(remaining, command)| {
            if *remaining == 0 {
                due.push(command.clone());
                false
            } else {
                *remaining = remaining.saturating_sub(step);
                true
            }
        });
        for mut command in due {
            command.delay = 0;
            self.apply_measured(command, metrics);
        }
        self.shown.retain(|_, picture| !picture.tick(step));
        self.erased_in_tick.clear();
    }
}

/// Applies a move's settings: anchor, blend and pattern at once, the look
/// over the duration.
///
/// Free transform: the corners start from the current
/// ones, or from the picture's box ([`Picture::box_corners`]) when it was
/// not free-transformed; relative corners are added to the current ones.
/// A move without corners keeps a free transform, its corners going on to
/// the same target over the new duration.
fn move_picture(
    picture: &mut Picture,
    change: &PictureChange,
    metrics: Option<&dyn PictureMetrics>,
) {
    // A picture fading out (command 150 erase) is not brought back by a
    // move: only a new show does.
    if picture.erasing {
        return;
    }
    let corners = change
        .free_transform
        .filter(|_| picture.takes_free_transform());
    let start = corners.map(|_| {
        let start = picture
            .look
            .free_transform
            .unwrap_or_else(|| picture.box_corners(metrics));
        picture.look.free_transform = Some(start);
        start
    });
    if let Some(anchor) = change.anchor {
        picture.anchor = anchor;
    }
    if let Some(blend) = change.blend {
        picture.blend = blend;
    }
    if let Some(pattern) = change.pattern {
        picture.pattern = pattern;
    }
    let mut to = change.apply_to(&picture.target(), corners.is_none());
    if let (Some(corners), Some(start)) = (corners, start) {
        to.free_transform = Some(if change.relative {
            map_corners(start, corners, |start, shift| {
                (
                    start.0.saturating_add(shift.0),
                    start.1.saturating_add(shift.1),
                )
            })
        } else {
            corners
        });
    }
    picture.transition(to, change.duration);
}

/// The middle of `corners`: each coordinate's sum over 4, truncated toward
/// zero (Game.exe's `(sum + (sum >> 31 & 3)) >> 2`).
fn corner_middle(corners: Corners) -> (i32, i32) {
    let middle = |pick: fn(&(i32, i32)) -> i32| {
        let sum: i64 = corners.iter().map(|c| i64::from(pick(c))).sum();
        i32::try_from(sum / 4).unwrap_or(0)
    };
    (middle(|c| c.0), middle(|c| c.1))
}

/// `value` truncated toward zero, saturating at `i32`'s bounds (NaN is 0),
/// as Game.exe's `cvttsd2si` casts.
fn trunc_to_i32(value: f64) -> i32 {
    // `as` from a float truncates and saturates, which is the intent.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the `cvttsd2si` behavior mirrored here"
    )]
    let truncated = value as i32;
    truncated
}

/// `value * percent / 100` in `i64`, saturated to `i32`'s bounds.
fn percent_of(value: i32, percent: i32) -> i32 {
    let product = i64::from(value)
        .saturating_mul(i64::from(percent))
        .checked_div(i64::from(FULL_PERCENT))
        .unwrap_or(0);
    i32::try_from(product).unwrap_or(if product < 0 { i32::MIN } else { i32::MAX })
}

/// Pixel sizes the engine cannot work out alone: the host loads the images
/// and lays out the text.
pub trait PictureMetrics {
    /// Width and height of image file `file` (as a picture names it), or
    /// `None` when it cannot be loaded.
    fn image_size(&self, file: &str) -> Option<(u32, u32)>;
    /// Width and height of `text` as a text picture lays it out.
    fn text_size(&self, text: &ExpandedText) -> (u32, u32);
    /// Playback `(position_ms, duration_ms)` of the video picture `id` showing
    /// `file`, or `None` when the host plays no video under that ID (the
    /// default: command 124 fields 21 and 22 then read 0).
    fn video_timing(&self, _id: i32, _file: &str) -> Option<(i32, i32)> {
        None
    }
}

/// The host's [`PictureMetrics`], if it installed one. It measures and
/// holds no game state, so any two compare equal.
#[derive(Clone, Default)]
pub struct Metrics(Option<Rc<dyn PictureMetrics>>);

impl Metrics {
    /// Wraps `metrics` as the installed measurer.
    pub fn new(metrics: Rc<dyn PictureMetrics>) -> Self {
        Self(Some(metrics))
    }

    /// Returns the installed measurer, if the host gave one.
    pub fn get(&self) -> Option<&dyn PictureMetrics> {
        self.0.as_deref()
    }
}

impl fmt::Debug for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Metrics(installed)"
        } else {
            "Metrics(none)"
        })
    }
}

impl PartialEq for Metrics {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Metrics {}

/// Command 124 picture fields, in the editor's order ("Picture: X Position;
/// Y Position; Image Width; Image Height; Pattern; Opacity; Angle; Scale
/// (Not 100; for older versions); Mouse Pointer Hover?; Picture in Use?;
/// String Display Done?; Scale (Width); Scale (Height); ...").
pub mod picture_field {
    /// Picture X position in pixels.
    pub const X: i32 = 0;
    /// Picture Y position in pixels.
    pub const Y: i32 = 1;
    /// Image width.
    pub const WIDTH: i32 = 2;
    /// Image height.
    pub const HEIGHT: i32 = 3;
    /// Pattern (cell) shown.
    pub const PATTERN: i32 = 4;
    /// Opacity.
    pub const OPACITY: i32 = 5;
    /// Angle.
    pub const ANGLE: i32 = 6;
    /// Scale (older versions' single scale value).
    pub const SCALE: i32 = 7;
    /// Whether the mouse pointer hovers over the picture.
    pub const MOUSE_HOVER: i32 = 8;
    /// Whether the picture is in use.
    pub const IN_USE: i32 = 9;
    /// Whether the string display is done.
    pub const STRING_DONE: i32 = 10;
    /// Scale (width).
    pub const SCALE_WIDTH: i32 = 11;
    /// Scale (height).
    pub const SCALE_HEIGHT: i32 = 12;
    /// Free transform corners: top-left X, Y (13, 14), top-right (15, 16),
    /// bottom-left (17, 18), bottom-right (19, 20).
    pub const TOP_LEFT_X: i32 = 13;
    /// Free transform bottom-right corner Y.
    pub const BOTTOM_RIGHT_Y: i32 = 20;
    /// A video picture's playback position in milliseconds (0 without a
    /// playing video, see [`super::PictureMetrics::video_timing`]).
    pub const VIDEO_POSITION: i32 = 21;
    /// A video picture's length in milliseconds (0 without a playing video).
    pub const VIDEO_DURATION: i32 = 22;
    /// The drawing order, [`super::Picture::z_order`] (case 23).
    pub const Z_ORDER: i32 = 23;
    /// The anchor as `10 * column + row` ([`super::Anchor::origin_code`], case 24).
    pub const ORIGIN: i32 = 24;
    /// The cell grid's columns (case 25; 1 for a window picture).
    pub const DIVISIONS_X: i32 = 25;
    /// The cell grid's rows (case 26; 1 for a window picture).
    pub const DIVISIONS_Y: i32 = 26;
    /// The picture's red color percentage, [`super::PictureLook::color`]`[0]`
    /// (case 27, `100` unchanged).
    pub const COLOR_R: i32 = 27;
    /// The picture's green color percentage (case 28).
    pub const COLOR_G: i32 = 28;
    /// The picture's blue color percentage (case 29).
    pub const COLOR_B: i32 = 29;
    /// The blend mode's code ([`super::BlendMode::code`], case 30).
    pub const BLEND_MODE: i32 = 30;
    /// Whether the picture scrolls with the map (case 31, 0 or 1).
    pub const SCROLL_LINK: i32 = 31;
    /// The frames the picture's last transition was given ([`super::Picture::duration`], case 32).
    pub const DURATION: i32 = 32;
    /// The frames its transition has left to run (case 33, 0 when idle).
    pub const REMAINING_FRAMES: i32 = 33;
    /// The shortest delay still pending on a command for the picture (case 34, `-1` for none).
    pub const MIN_DELAY: i32 = 34;
    /// The longest delay still pending on a command for the picture (case 35, `-1` for none).
    pub const MAX_DELAY: i32 = 35;
}

/// What field `field` of command 124 reads from `picture` (`None`: no
/// picture under the ID), confirmed in Game.exe (the handler looks the picture
/// up, the picture object reads the field):
///
/// - no picture: `0` for "Picture in Use?", `-1` for every other field;
/// - X, Y, opacity, angle, scales: the current (interpolated) values; X
///   and Y of a free-transform picture are the middle of its current
///   corners (cases 0 and 1: the four truncated corners
///   summed, over 4);
/// - width and height: a window's size times its target zoom / 100,
///   truncated; for files and text the unscaled size of the loaded image
///   cell or laid-out text ([`Picture::base_size`]);
/// - "Scale (Not 100)": the width scale, or the height scale when the width
///   scale is 100;
/// - "Picture in Use?": 1;
/// - 13..=20, the free transform corners (`Picture::corner_field`): -1
///   when the picture has none (clear);
/// - "String Display Done?": -1 for file and window pictures (set only by the string picture show, is clear);
/// - 21 and 22, a video's position and length in milliseconds, as the host's
///   [`PictureMetrics::video_timing`] gives them for a file picture; 0 when it
///   plays no video under `id`;
/// - 23, the Z-order ([`Picture::z_order`]);
/// - 27..=29, the current interpolated color percentages red, green and blue
///   (`0..=200`, `100` unchanged), without the active command 290 flash /
///   color adjustment offsets.
///
/// A size the host cannot measure (no [`PictureMetrics`], or an image that
/// does not load) reads 0, and a string picture's "String Display Done?"
/// reads 1 once its typewriter has shown all the text ([`Picture::text_reveal`]), else 0:
/// none of these end the command.
///
/// - 8, "Mouse Pointer Hover?": 1 when `mouse` (system variables 71 / 72)
///   lies on the picture as drawn ([`Picture::is_under`], with the default
///   [`HoverView`]: no camera, far edges out), else 0.
///
/// - 24, the anchor as `10 * column + row` ([`Anchor::origin_code`]);
/// - 25 and 26, the cell grid's columns and rows (1 for a window picture);
/// - 30 and 31, the blend mode's code and whether the picture scrolls with the map;
/// - 32 and 33, the frames the last transition was given ([`Picture::duration`], kept after it
///   ends) and the frames it has left (0 when idle);
/// - 34 and 35, the shortest and longest delay pending on a command for the picture: `-1` here,
///   as a lone picture knows nothing of the queue ([`Pictures::info`] answers them).
///
/// `None` (not answered) for fields after 35.
pub fn picture_info(
    id: i32,
    picture: Option<&Picture>,
    field: i32,
    metrics: Option<&dyn PictureMetrics>,
    mouse: (i32, i32),
) -> Option<i32> {
    picture_info_with(id, picture, field, metrics, mouse, HoverView::default())
}

/// [`picture_info`] with the camera and the edge rule field 8 hit-tests with (`view`).
pub fn picture_info_with(
    id: i32,
    picture: Option<&Picture>,
    field: i32,
    metrics: Option<&dyn PictureMetrics>,
    mouse: (i32, i32),
    view: HoverView,
) -> Option<i32> {
    use picture_field::{
        ANGLE, BLEND_MODE, BOTTOM_RIGHT_Y, COLOR_B, COLOR_G, COLOR_R, DIVISIONS_X, DIVISIONS_Y,
        DURATION, HEIGHT, IN_USE, MAX_DELAY, MIN_DELAY, MOUSE_HOVER, OPACITY, ORIGIN, PATTERN,
        REMAINING_FRAMES, SCALE, SCALE_HEIGHT, SCALE_WIDTH, SCROLL_LINK, STRING_DONE, TOP_LEFT_X,
        VIDEO_DURATION, VIDEO_POSITION, WIDTH, X, Y, Z_ORDER,
    };
    let Some(picture) = picture else {
        return Some(if field == IN_USE { 0 } else { -1 });
    };
    let look = &picture.look;
    let (x, y) = look.free_transform.map_or((look.x, look.y), corner_middle);
    Some(match field {
        X => x,
        Y => y,
        WIDTH => measured(picture, metrics).0,
        HEIGHT => measured(picture, metrics).1,
        PATTERN => picture.pattern,
        OPACITY => look.opacity,
        ANGLE => look.angle,
        SCALE if look.zoom_width != FULL_PERCENT => look.zoom_width,
        SCALE => look.zoom_height,
        IN_USE => 1,
        STRING_DONE => match picture.source {
            PictureSource::Text(_) => i32::from(picture.text_done()),
            PictureSource::File(_) | PictureSource::Window { .. } => -1,
        },
        VIDEO_POSITION | VIDEO_DURATION => {
            let timing = match (&picture.source, metrics) {
                (PictureSource::File(file), Some(metrics)) => metrics.video_timing(id, file),
                _ => None,
            };
            let (position, duration) = timing.unwrap_or((0, 0));
            if field == VIDEO_POSITION {
                position
            } else {
                duration
            }
        }
        SCALE_WIDTH => look.zoom_width,
        SCALE_HEIGHT => look.zoom_height,
        TOP_LEFT_X..=BOTTOM_RIGHT_Y => {
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "the match arm keeps `field` within `TOP_LEFT_X..=BOTTOM_RIGHT_Y`, a small range"
            )]
            let corner = usize::try_from(field - TOP_LEFT_X).unwrap_or(0);
            picture.corner_field(corner)
        }
        Z_ORDER => picture.z_order,
        COLOR_R => look.color[0],
        COLOR_G => look.color[1],
        COLOR_B => look.color[2],
        MOUSE_HOVER => i32::from(picture.is_under(mouse, metrics, view)),
        ORIGIN => picture.anchor.origin_code(),
        DIVISIONS_X => {
            if matches!(picture.source, PictureSource::Window { .. }) {
                1
            } else {
                i32::try_from(picture.divisions.0).unwrap_or(1)
            }
        }
        DIVISIONS_Y => {
            if matches!(picture.source, PictureSource::Window { .. }) {
                1
            } else {
                i32::try_from(picture.divisions.1).unwrap_or(1)
            }
        }
        BLEND_MODE => picture.blend.code(),
        SCROLL_LINK => i32::from(picture.link_to_scroll),
        DURATION => i32::try_from(picture.duration).unwrap_or(i32::MAX),
        REMAINING_FRAMES => picture.motion.map_or(0, |m| {
            i32::try_from(m.duration.saturating_sub(m.elapsed)).unwrap_or(i32::MAX)
        }),
        MIN_DELAY | MAX_DELAY => -1,
        _ => return None,
    })
}

/// Whether `point` lies in the triangle `a`, `b`, `c` (edges included).
fn in_triangle(point: (i32, i32), [a, b, c]: [(i32, i32); 3]) -> bool {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the products are of two `i32`s widened to `i64` (below 2^62), so their difference cannot overflow; the `i32` differences wrap explicitly"
    )]
    let side = |from: (i32, i32), to: (i32, i32)| {
        let cross = i64::from(to.0.wrapping_sub(from.0)) * i64::from(point.1.wrapping_sub(from.1))
            - i64::from(to.1.wrapping_sub(from.1)) * i64::from(point.0.wrapping_sub(from.0));
        cross.signum()
    };
    let signs = [side(a, b), side(b, c), side(c, a)];
    !(signs.contains(&1) && signs.contains(&-1))
}

/// `picture`'s width and height as command 124 reads them, `(0, 0)` when
/// they cannot be measured.
fn measured(picture: &Picture, metrics: Option<&dyn PictureMetrics>) -> (i32, i32) {
    metrics
        .and_then(|metrics| picture.size(metrics))
        .unwrap_or((0, 0))
}

/// What a mouse hit test needs besides the picture: the map camera (for a picture linked to the
/// scroll) and the edge rule of the game's era.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HoverView {
    /// The map camera in whole pixels, subtracted from a picture linked to the scroll.
    pub camera: (i32, i32),
    /// The right and bottom edges of the box count as on the picture (`Game.dat` version below
    /// 364); otherwise they are out.
    pub inclusive_far_edges: bool,
}

/// One axis of a position `p` under a zoom of `percent` about `centre`:
/// `(p - centre) * (percent - 100) / 100` is added. The fraction is rounded to the nearest
/// pixel; the draw's rounding is not confirmed.
fn spread(p: i32, centre: i32, percent: i32) -> i32 {
    let gap = f64::from(p) - f64::from(centre);
    let add = gap * f64::from(percent.saturating_sub(FULL_PERCENT)) / f64::from(FULL_PERCENT);
    p.saturating_add(trunc_to_i32(add.round()))
}

impl Picture {
    /// The picture's look with its effects folded in, as the draw and the hit test use it: the
    /// auto scale added to the zoom percents, the zoom effect's percent multiplied in (the size
    /// scale times `percent / 100`; where the position moves is [`Self::to_screen`]), the
    /// relative zoom multiplied in, and the relative angle and opacity added. The draw sums in a
    /// double; where those sums are cut to whole percents is not confirmed, so they are rounded to
    /// the nearest percent here.
    pub fn effect_look(&self) -> PictureLook {
        let mut look = self.look;
        let (dx, dy) = self.effects.zoom_delta();
        if (dx, dy) != (0.0, 0.0) {
            let add = |percent: i32, delta: f64| trunc_to_i32((f64::from(percent) + delta).round());
            look.zoom_width = add(look.zoom_width, dx);
            look.zoom_height = add(look.zoom_height, dy);
        }
        if let Some(zoom) = self.effects.zoom() {
            let times = |percent: i32| percent_of(percent, zoom.percent);
            look.zoom_width = times(look.zoom_width);
            look.zoom_height = times(look.zoom_height);
        }
        // The relative effects (types 12..=14) scale and turn the picture on its own, without
        // spreading it about a screen point as type 4 does.
        let (rel_x, rel_y) = self.effects.rel_zoom();
        let scaled = |percent: i32, rel: i32| percent_of(percent, rel);
        look.zoom_width = scaled(look.zoom_width, rel_x);
        look.zoom_height = scaled(look.zoom_height, rel_y);
        look.angle = look.angle.saturating_add(self.effects.angle_delta());
        look.opacity = look.opacity.saturating_add(self.effects.opacity_delta());
        look
    }

    /// A point of the picture's coordinates (its position, a free-transform corner) on the
    /// game's screen: moved by the effect offset (shift, shake, relative position), less the
    /// camera `scroll` when the picture is linked to the map scroll, then spread from the zoom
    /// effect's centre (a point of the game's screen).
    pub fn to_screen(&self, (px, py): (i32, i32), scroll: (i32, i32)) -> (i32, i32) {
        let (shift_x, shift_y) = self.effects.offset();
        let (px, py) = (px.saturating_add(shift_x), py.saturating_add(shift_y));
        let (px, py) = if self.link_to_scroll {
            (px.saturating_sub(scroll.0), py.saturating_sub(scroll.1))
        } else {
            (px, py)
        };
        match self.effects.zoom() {
            Some(zoom) => (
                spread(px, zoom.centre.0, zoom.percent),
                spread(py, zoom.centre.1, zoom.percent),
            ),
            None => (px, py),
        }
    }

    /// Whether the screen point `mouse` is on the picture, in the screen coordinates it is
    /// drawn at (Game.exe's `IsMouseOver` runs the draw without painting): the effective look
    /// ([`Self::effect_look`]) placed by [`Self::to_screen`] with `view.camera`. Rotation is
    /// ignored. A free-transformed picture is the quad of its corners (edges included); any
    /// other is its anchored box, the cell scaled by the zoom, normalized when a zoom is
    /// negative, with the left and top edges in and the right and bottom edges in or out as
    /// `view.inclusive_far_edges` says. A picture the host cannot measure has no box.
    pub fn is_under(
        &self,
        mouse: (i32, i32),
        metrics: Option<&dyn PictureMetrics>,
        view: HoverView,
    ) -> bool {
        let look = self.effect_look();
        if let Some(corners) = look.free_transform {
            let [top_left, top_right, bottom_left, bottom_right] =
                corners.map(|corner| self.to_screen(corner, view.camera));
            return in_triangle(mouse, [top_left, top_right, bottom_right])
                || in_triangle(mouse, [top_left, bottom_right, bottom_left]);
        }
        let Some((width, height)) = metrics.and_then(|metrics| self.base_size(metrics)) else {
            return false;
        };
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "two `i32`s widened to `i64` multiply below 2^62, and `FULL_PERCENT` is a non-zero constant"
        )]
        let scale = |size: i32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent) / i64::from(FULL_PERCENT);
            i32::try_from(scaled).unwrap_or(if scaled < 0 { i32::MIN } else { i32::MAX })
        };
        // The sizes keep the zoom's sign: the anchor's share is taken from the signed size, so a
        // negative zoom puts the box on the other side of the anchor point.
        let (width, height) = (
            scale(width, look.zoom_width),
            scale(height, look.zoom_height),
        );
        let (dx, dy) = self.anchor.top_left_offset(width, height);
        let (x, y) = self.to_screen((look.x, look.y), view.camera);
        let (first_x, first_y) = (
            i64::from(x).saturating_add(i64::from(dx)),
            i64::from(y).saturating_add(i64::from(dy)),
        );
        let (second_x, second_y) = (
            first_x.saturating_add(i64::from(width)),
            first_y.saturating_add(i64::from(height)),
        );
        let within = |point: i32, a: i64, b: i64| {
            let point = i64::from(point);
            let (low, high) = (a.min(b), a.max(b));
            point >= low
                && if view.inclusive_far_edges {
                    point <= high
                } else {
                    point < high
                }
        };
        within(mouse.0, first_x, second_x) && within(mouse.1, first_y, second_y)
    }

    /// The size Game.exe keeps for a file or text picture: one cell of the
    /// image (the image cut into `divisions`; Game.exe reads it from the
    /// loaded cell's handle), or the laid-out text. A window's is its own
    /// width and height. `None` when the image cannot be measured.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the divisors are `across.max(1)` and `down.max(1)`, at least 1"
    )]
    pub fn base_size(&self, metrics: &dyn PictureMetrics) -> Option<(i32, i32)> {
        let to_i32 = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        match &self.source {
            PictureSource::File(file) => {
                let (width, height) = metrics.image_size(file)?;
                let (across, down) = self.divisions;
                Some((to_i32(width / across.max(1)), to_i32(height / down.max(1))))
            }
            PictureSource::Text(text) => {
                let (width, height) = metrics.text_size(text);
                Some((to_i32(width), to_i32(height)))
            }
            PictureSource::Window { width, height, .. } => Some((*width, *height)),
        }
    }

    /// Width and height as command 124 reads them: a window scaled by its
    /// target zoom (Game.exe: size × zoom / 100), other pictures
    /// unscaled.
    fn size(&self, metrics: &dyn PictureMetrics) -> Option<(i32, i32)> {
        let (width, height) = self.base_size(metrics)?;
        if !matches!(self.source, PictureSource::Window { .. }) {
            return Some((width, height));
        }
        let target = self.target();
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "two `i32`s widened to `i64` multiply below 2^62, and `FULL_PERCENT` is a non-zero constant"
        )]
        let scale = |size: i32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent) / i64::from(FULL_PERCENT);
            i32::try_from(scaled).unwrap_or(if scaled < 0 { i32::MIN } else { i32::MAX })
        };
        Some((
            scale(width, target.zoom_width),
            scale(height, target.zoom_height),
        ))
    }
}

#[cfg(test)]
mod tests;
