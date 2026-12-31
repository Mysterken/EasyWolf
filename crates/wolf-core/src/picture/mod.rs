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

use crate::compat::{InlineSpeedOvershoot, PictureBox};
use crate::message::{Reveal, ShownMessage, Typewriter};
use crate::picture_effect::{
    AutoPatternState, PictureEffect, PictureEffects, PictureFilter, ShiftState,
};
use crate::system_info::DEFAULT_PICTURE_TEXT_SPEED;
use crate::text_codes::{ExpandedText, FormatCode, TextSpan};

mod types;
pub use self::types::*;
mod commands;
use self::commands::*;
mod info;
pub use self::info::*;
mod attachment;
pub use self::attachment::*;

/// Argument value meaning "keep the current value" ("Same" in the editor).
pub const SAME: i32 = -1_000_000;
/// What the picture-at-a-point reads give when no picture is there.
pub const NO_PICTURE_AT: i32 = -2_000_000_000;
/// Default zoom and color percentages.
pub const FULL_PERCENT: i32 = 100;
/// Most pictures one range Show creates. Erase, move, effect and reset
/// delay only visit pictures that exist, so Game.exe's wide ranges (map 151
/// erases millions of IDs) are not capped.
const MAX_SHOW_RANGE: i64 = 100_000;

/// A text picture's typewriter: the message window's, run at the speed the picture captured
/// when it was shown (system variable 11, [`Pictures::set_text_typewriter`]).
///
/// Its position is a finite `f64` that never reaches NaN, so equality is reflexive.
#[derive(Debug, Clone, PartialEq)]
struct TextTyping(Box<ShownMessage>);

impl Eq for TextTyping {}

/// The most filters one picture stacks. An engine bound, not a confirmed limit of the
/// original: an event that adds a filter every frame without a reset must not grow the
/// stack, and what a renderer does for it, without end.
pub const MAX_PICTURE_FILTERS: usize = 64;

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
    /// Scaled nearest-neighbour whatever the picture filter setting: system variable 123 was 1 when
    /// the picture was shown (Game.exe keeps it per picture); a move keeps it. Not part of a save
    /// here: a restored picture is false.
    pub nearest_scaling: bool,
    /// How it looks this tick.
    pub look: PictureLook,
    /// How many times the camera's origin went into the position, per axis `(x, y)`: `(1, 1)`
    /// for a picture placed from a position read off the map, `(0, 0)` for a plain screen
    /// position. A front end that draws the map through another camera than the game's moves a
    /// screen picture by that much. Presentation only: not saved.
    pub screen_camera_axes: (i8, i8),
    /// Command 290 effects: offset and tint drawn over the look.
    pub effects: PictureEffects,
    /// The image filters of a file picture (command 290 types 21..=24 and 26), in the
    /// order added, at most [`MAX_PICTURE_FILTERS`]; empty for every other picture. A
    /// move keeps them; a Show, an effect reset and a filter reset empty them. Saved in
    /// the savestate's filter section, not with the picture; a native save has none.
    pub filters: Vec<PictureFilter>,
    /// Drawing order (command 290 type 28):
    /// pictures draw by ascending `(z_order, id)` (the comparator),
    /// so a higher value draws above. 0 for a new picture (an
    /// erase removes the picture; Game.exe's instant erase clears it);
    /// a show over a shown picture and a move keep it (neither
    /// writes the order).
    pub z_order: i32,
    /// Frames the picture's last show, move or erase was given to run (command 124 field 32).
    /// It is kept after the transition finishes, and is 0 for a restored picture and for a
    /// change that took no frames.
    pub duration: u32,
    /// Clipped by the screen mask while it is active (command 290 target 3 types 1 / 2).
    /// A new picture is not; a show over a shown picture, a move and
    /// an effect reset keep it. Saved in the savestate's masks section, not with the picture.
    pub mask_enabled: bool,
    motion: Option<Motion>,
    /// Removed when its motion ends.
    erasing: bool,
    /// The typewriter of a text picture shown at a speed below the boot one; `None` once
    /// nothing is held back (every other picture, and a text shown at the boot speed).
    typing: Option<TextTyping>,
    /// Whether a tick has passed since the last show: until then Game.exe's typed count is 0, so
    /// "String Display Done?" reads 0 even for a text shown at once. A restored picture is true.
    ticked_since_show: bool,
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

    /// The frames left of the move, fade or erase under way; `None` when none is.
    pub fn motion_remaining(&self) -> Option<u32> {
        self.motion
            .map(|motion| motion.duration.saturating_sub(motion.elapsed))
    }

    /// Takes [`Self::screen_camera_axes`] of the coordinates `change` gives: a relative one
    /// adds to the picture's, the others replace them.
    fn take_camera_axes(&mut self, change: &PictureChange) {
        let take = |current: i8, new: Option<i8>| match new {
            Some(new) if change.relative => current.saturating_add(new),
            Some(new) => new,
            None => current,
        };
        let (x, y) = self.screen_camera_axes;
        let (new_x, new_y) = change.screen_camera_axes;
        self.screen_camera_axes = (take(x, new_x), take(y, new_y));
    }

    /// Adds `filter` to a file picture's stack; any other picture takes none. A full
    /// stack takes no more.
    fn push_filter(&mut self, filter: PictureFilter) {
        if matches!(self.source, PictureSource::File(_)) && self.filters.len() < MAX_PICTURE_FILTERS
        {
            self.filters.push(filter);
        }
    }

    /// Only file pictures take a free transform: Game.exe's text and window shows never test header
    /// bit 26 (those show types ignore it), and a free-transform move on them is a plain move.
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

    /// Makes the motion under way start as a new picture's would: transparent, at
    /// `(x, y)`, and otherwise already looking as its target does. Without a motion the
    /// picture is at its target and stays there.
    fn restart_transition_at(&mut self, x: i32, y: i32) {
        if let Some(motion) = &mut self.motion {
            motion.from = PictureLook {
                x,
                y,
                opacity: 0,
                ..motion.to
            };
            self.look = motion.from;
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

    /// Whether a text picture has typed all its text: never before the first tick after its
    /// show (Game.exe's typed count is still 0, even at the boot speed), then always for one
    /// that does not type.
    fn text_done(&self) -> bool {
        self.ticked_since_show
            && self
                .typing
                .as_ref()
                .is_none_or(|typing| typing.0.is_complete())
    }

    /// What Game.exe does to a motion before a Show or a Move interrupts it: it takes one
    /// frame step off the frames left, so the interrupting command starts from the next
    /// look, or from the target when no frame is left. Call it once a command.
    pub(super) fn advance_motion_before_interrupt(&mut self, step: u32) {
        self.advance_motion(step.max(1));
    }

    /// Moves the motion under way `step` frames on, and ends it at its target once no
    /// frame is left; true when it ended. False without a motion.
    fn advance_motion(&mut self, step: u32) -> bool {
        let Some(motion) = &mut self.motion else {
            return false;
        };
        motion.elapsed = motion.elapsed.saturating_add(step);
        if motion.elapsed >= motion.duration {
            self.look = motion.to;
            self.motion = None;
            return true;
        }
        self.look = motion
            .from
            .toward(&motion.to, motion.elapsed, motion.duration);
        false
    }

    /// Advances the motion, the effects and the typewriter one tick; true when an erase
    /// finished.
    fn tick(&mut self, step: u32) -> bool {
        self.ticked_since_show = true;
        if let Some(pattern) = self.effects.tick() {
            self.pattern = pattern;
        }
        if let Some(typing) = &mut self.typing {
            // A picture has no key to answer a `\!`: it holds the text.
            typing.0.update(false);
        }
        // An erase is over when no motion is left of it.
        let ended = self.motion.is_none() || self.advance_motion(step);
        ended && self.erasing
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
    /// [`Picture::screen_camera_axes`] of the new `x` and `y`; `None` with no new
    /// coordinate. A relative change adds them to the picture's.
    pub screen_camera_axes: (Option<i8>, Option<i8>),
    /// Ticks the change takes.
    pub duration: u32,
}

impl PictureChange {
    /// This change with its position converted between screen and map coordinates, for a picture
    /// whose linked state is `was_linked` and a camera at `(cx, cy)` (a show or a move; `L` is the
    /// link bit, `R` the relative flag):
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

    /// `look` with this change's values; the position stays when `positions` is false (a free
    /// transform: Game.exe leaves it alone).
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

impl PictureCommand {
    /// Whether picture `id` is among the command's IDs, whichever end of the range comes first.
    fn targets(&self, id: i32) -> bool {
        (self.ids.0.min(self.ids.1)..=self.ids.0.max(self.ids.1)).contains(&id)
    }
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
    /// Whether a 0-frame Erase leaves the slot's last state for command 124 to read
    /// ([`Self::set_keep_erased_slots`]); off (the default) is the latest behaviour, the slot reads
    /// -1.
    keep_erased_slots: bool,
    /// The pictures a 0-frame Erase emptied while `keep_erased_slots` is set, as they were:
    /// frozen, never drawn, ticked, moved or saved, and not "in use". Only command 124 reads
    /// them ([`Self::info`]); a Show of the ID, or a load, takes the slot over, and the end of a
    /// tick drops those no delayed command names.
    erased_slots: BTreeMap<i32, Picture>,
    /// The `(effects, z_order)` command 290 gave an ID whose delayed Show has
    /// not run yet: Game.exe allocates the slot when the Show is queued, so
    /// the effects wait there and the picture takes them when the Show runs.
    pending_effects: BTreeMap<i32, (PictureEffects, i32)>,
    /// The IDs of `pending_effects` whose mask flag is on: a delayed Show's picture takes it.
    pending_masks: std::collections::BTreeSet<i32>,
    /// The IDs of `erased_in_tick` whose mask flag was on.
    erased_masks: std::collections::BTreeSet<i32>,
    /// Whether command 124's mouse hover counts the right and bottom edges
    /// ([`Self::set_hover_includes_far_edges`]).
    hover_includes_far_edges: bool,
    /// How the box of a zoomed file picture is rounded ([`Self::set_picture_box`]).
    picture_box: PictureBox,
    /// The inverse of [`Self::set_show_preserves_motion`], so that the default preserves.
    show_resets_motion: bool,
    /// The highest command 124 field the data's era answers when lower than the latest's
    /// ([`Self::set_info_max_field`]); `None` is the latest.
    info_max_field: Option<i32>,
    /// [`Self::set_inline_speed_overshoot`].
    inline_speed_overshoot: InlineSpeedOvershoot,
    /// The typewriter a text picture takes when it is shown
    /// ([`Self::set_text_typewriter`]); `None` is the boot speed, everything at once.
    text_typewriter: Option<Typewriter>,
    /// Whether a picture shown now is scaled nearest
    /// ([`Self::set_next_picture_nearest`], system variable 123).
    next_picture_nearest: bool,
    /// The pictures attached to characters (command 290 type 52): an erase takes a picture off
    /// its character.
    attachments: PictureAttachments,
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
    /// The automatic pattern switch the picture was saved running, if any.
    pub auto_pattern: Option<AutoPatternState>,
    /// The "Shift" offset the picture was saved with, settled or still easing.
    pub shift: ShiftState,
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

/// Whether the text changes the typewriter's speed itself (`\sp[n]`).
fn has_speed_code(lines: &ExpandedText) -> bool {
    lines
        .lines
        .iter()
        .flat_map(|line| &line.spans)
        .any(|span| matches!(span, TextSpan::Format(FormatCode::Speed(_))))
}

impl Pictures {
    /// An empty table for a game that starts over: nothing of the old one stays but what the
    /// game's version decides and the host set once, at boot ([`Self::set_legacy_move`]). The
    /// other version settings are set again every tick.
    pub(crate) fn for_a_new_game(&self) -> Self {
        Self {
            legacy_move: self.legacy_move,
            ..Self::default()
        }
    }

    /// Creates an empty picture table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the typewriter the text pictures shown from now on take: system variable 11
    /// ([`crate::system_info::SYSTEM_PICTURE_TEXT_SPEED`]) as `speed`, the game's text
    /// `encoding` and the `frame_step`. A text picture keeps the one it was shown with
    /// (a delayed show takes it when the delay ends). `speed` at or above
    /// [`DEFAULT_PICTURE_TEXT_SPEED`] shows the whole text at once, unless the text has a
    /// `\sp` of its own.
    pub fn set_text_typewriter(&mut self, typewriter: Typewriter) {
        self.text_typewriter = Some(Typewriter {
            open_delay: 0,
            ..typewriter
        });
    }

    /// Sets whether the pictures shown from now on are scaled nearest whatever the picture
    /// filter setting: system variable 123 ([`crate::system_info::SYSTEM_NEXT_PICTURE_NEAREST`])
    /// was not 0. A shown picture keeps what it was shown with.
    pub const fn set_next_picture_nearest(&mut self, nearest: bool) {
        self.next_picture_nearest = nearest;
    }

    /// The typewriter of a text picture shown now, or `None` when its text shows at once.
    fn typing_for(&self, source: &PictureSource) -> Option<TextTyping> {
        let PictureSource::Text(lines) = source else {
            return None;
        };
        let typewriter = self.text_typewriter.filter(|typewriter| {
            typewriter.speed < DEFAULT_PICTURE_TEXT_SPEED || has_speed_code(lines)
        })?;
        let mut message = ShownMessage::from_expanded(lines.clone(), typewriter);
        message.set_inline_overshoot(self.inline_speed_overshoot);
        Some(TextTyping(Box::new(message)))
    }

    /// Makes `pictures` the whole table, as a load does: Game.exe's picture
    /// list is the save's, so the pictures shown before, and the commands still
    /// waiting for their delay, are gone. A restored picture is idle: no
    /// motion, no effect.
    pub fn replace(&mut self, pictures: impl IntoIterator<Item = RestoredPicture>) {
        self.shown.clear();
        self.pending.clear();
        self.erased_in_tick.clear();
        self.erased_slots.clear();
        self.pending_effects.clear();
        self.pending_masks.clear();
        self.erased_masks.clear();
        self.next_shown = 0;
        for restored in pictures {
            let shown_at = i64::from(restored.show_order);
            let mut effects = PictureEffects::default();
            effects.set_auto_pattern(restored.auto_pattern);
            effects.set_shift(restored.shift);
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
                    nearest_scaling: false,
                    look: restored.look,
                    screen_camera_axes: (0, 0),
                    effects,
                    filters: Vec::new(),
                    z_order: restored.z_order,
                    duration: 0,
                    mask_enabled: false,
                    motion: None,
                    erasing: false,
                    typing: None,
                    ticked_since_show: true,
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
                auto_pattern: picture.effects.auto_pattern_state(),
                shift: picture.effects.shift_state(),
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
            self.erased_masks.clear();
        }
    }

    /// Sets whether a 0-frame Erase leaves the slot's last geometry for command 124 to read
    /// (`adjusted_version` below
    /// [`crate::compat::CompatProfile::erased_picture_reads_minus_one`]): the erased picture stays
    /// out of every list, draw and save, but its position, zoom, angle, opacity and the like read
    /// as they were (less the camera when it was linked to the scroll), while "in use" and mouse
    /// hover read 0. This lasts until the end of the tick ([`Self::tick_measured_by`]), longer
    /// only while a delayed command names the ID. Off, every field of an erased slot reads -1.
    pub fn set_keep_erased_slots(&mut self, keep: bool) {
        self.keep_erased_slots = keep;
        if !keep {
            self.erased_slots.clear();
        }
    }

    /// Sets whether command 124's mouse hover counts a picture's right and bottom edges as on it
    /// (`Game.dat` version below
    /// [`crate::compat::PICTURE_HOVER_EXCLUSIVE_VERSION`]; see
    /// [`crate::compat::CompatProfile::picture_hover_excludes_far_edges`]).
    pub fn set_hover_includes_far_edges(&mut self, includes: bool) {
        self.hover_includes_far_edges = includes;
    }

    /// Sets how the mouse tests round a zoomed file picture's box
    /// ([`crate::compat::CompatProfile::picture_box`]), matching the draw.
    pub fn set_picture_box(&mut self, picture_box: PictureBox) {
        self.picture_box = picture_box;
    }

    /// Sets whether a Show over a shown picture always goes on from where its motion is (the
    /// default). Off (`adjusted_version` below 350, see
    /// [`crate::compat::CompatProfile::picture_show_preserves_motion`]), a Show of a text picture
    /// or of another source over a picture that is not fading out still ends where it would,
    /// but its transition starts transparent, at the given position, with the rest of the
    /// target's look.
    pub fn set_show_preserves_motion(&mut self, preserve: bool) {
        self.show_resets_motion = !preserve;
    }

    /// Sets what a `\\sp[n]` does with the typewriter's overshoot in the text pictures shown
    /// from now on ([`crate::compat::CompatProfile::inline_speed_overshoot`]).
    pub fn set_inline_speed_overshoot(&mut self, mode: InlineSpeedOvershoot) {
        self.inline_speed_overshoot = mode;
    }

    /// Sets the highest command 124 field [`Self::info`] answers
    /// ([`crate::compat::CompatProfile::picture_info_max_field`]): a field above it, up to 35,
    /// reads -1.
    pub fn set_info_max_field(&mut self, max_field: i32) {
        self.info_max_field = (max_field < picture_field::MAX_DELAY).then_some(max_field);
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
        use picture_field::{IN_USE, MAX_DELAY, MIN_DELAY, MOUSE_HOVER};
        // An older era's table stops short: a field past its end reads -1.
        if let Some(max_field) = self.info_max_field
            && field > max_field
            && field <= MAX_DELAY
        {
            return Some(-1);
        }
        let picture = self.get(id);
        if picture.is_some() && matches!(field, MIN_DELAY | MAX_DELAY) {
            // The pending commands that name this picture, with their delay still to run.
            let delays = self
                .pending
                .iter()
                .filter(|(remaining, command)| *remaining >= 1 && command.targets(id))
                .map(|(remaining, _)| *remaining);
            let delay = if field == MIN_DELAY {
                delays.min()
            } else {
                delays.max()
            };
            return Some(delay.map_or(-1, |d| i32::try_from(d).unwrap_or(i32::MAX)));
        }
        // A delayed Show takes its slot when it is queued, so the ID is in use while it waits.
        // An erased slot still reads as not in use.
        if field == IN_USE
            && picture.is_none()
            && !self.erased_slots.contains_key(&id)
            && self.pending_effects.contains_key(&id)
        {
            return Some(1);
        }
        let view = HoverView {
            camera: self.camera,
            inclusive_far_edges: self.hover_includes_far_edges,
            picture_box: self.picture_box,
        };
        // An emptied slot still answers the fields that read the picture itself; it is never in
        // use (0, as ever) nor under the mouse (0, where an empty slot reads -1), and has no
        // pending delay.
        let retained = picture
            .is_none()
            .then(|| self.erased_slots.get(&id))
            .flatten();
        if retained.is_some() && field == MOUSE_HOVER {
            return Some(0);
        }
        let retained = retained.filter(|_| !matches!(field, IN_USE | MIN_DELAY | MAX_DELAY));
        picture_info_with(id, picture.or(retained), field, metrics, mouse, view)
    }

    /// The ID of the topmost shown picture under the screen point `point`, or
    /// [`NO_PICTURE_AT`] when none is. Only pictures shown count (an emptied slot or a Show
    /// still waiting on its delay is not hit).
    ///
    /// With `by_z_order` the winner has the highest Z order, a tie going to the higher ID;
    /// without it the highest ID wins whatever the Z orders.
    pub(crate) fn top_picture_at(
        &self,
        point: (i32, i32),
        metrics: Option<&dyn PictureMetrics>,
        by_z_order: bool,
    ) -> i32 {
        let view = HoverView {
            camera: self.camera,
            inclusive_far_edges: self.hover_includes_far_edges,
            picture_box: self.picture_box,
        };
        let mut best_z = i32::MIN.saturating_add(1);
        let mut winner = NO_PICTURE_AT;
        // `shown` runs by ascending ID, so a later hit wins every tie.
        for (&id, picture) in &self.shown {
            if !picture.is_under(point, metrics, view) {
                continue;
            }
            if !by_z_order {
                winner = id;
            } else if picture.z_order >= best_z {
                best_z = picture.z_order;
                winner = id;
            }
        }
        winner
    }

    /// The filter stacks of the shown pictures that have one, by ID, as a savestate holds
    /// them.
    pub(crate) fn filter_stacks(&self) -> BTreeMap<i32, Vec<PictureFilter>> {
        self.shown
            .iter()
            .filter(|(_, picture)| !picture.filters.is_empty())
            .map(|(&id, picture)| (id, picture.filters.clone()))
            .collect()
    }

    /// Puts the stacks [`Self::filter_stacks`] gave back on the pictures shown.
    pub(crate) fn restore_filter_stacks(&mut self, stacks: BTreeMap<i32, Vec<PictureFilter>>) {
        for (id, filters) in stacks {
            if let Some(picture) = self.shown.get_mut(&id) {
                filters
                    .into_iter()
                    .for_each(|filter| picture.push_filter(filter));
            }
        }
    }

    /// Returns the picture shown under `id`, if any.
    pub fn get(&self, id: i32) -> Option<&Picture> {
        self.shown.get(&id)
    }

    /// The seek, in milliseconds, that command 290 type 19 asked of the video shown under `id`
    /// since the last call; `None` when there is none or no picture is shown there.
    pub fn take_video_seek_ms(&mut self, id: i32) -> Option<i32> {
        self.shown
            .get_mut(&id)
            .and_then(|picture| picture.effects.take_video_seek_ms())
    }

    /// The pictures attached to characters (command 290 type 52).
    pub fn attachments(&self) -> &PictureAttachments {
        &self.attachments
    }

    /// The pictures attached to characters, to change: command 290 type 52, a map transfer, a
    /// load. An erase takes a picture off its character by itself.
    pub fn attachments_mut(&mut self) -> &mut PictureAttachments {
        &mut self.attachments
    }

    /// Sets the mask flag of the pictures of `lo..=hi` (`lo <= hi`) to `on` (command 290 target
    /// 3 types 1 / 2): those shown, those a delayed Show waits for, and those erased this tick
    /// when their effects are kept, as an effect reaches them.
    pub fn set_mask_range(&mut self, lo: i32, hi: i32, on: bool) {
        for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
            picture.mask_enabled = on;
        }
        let set = |ids: &mut std::collections::BTreeSet<i32>, keys: Vec<i32>| {
            for id in keys {
                if on {
                    ids.insert(id);
                } else {
                    ids.remove(&id);
                }
            }
        };
        let pending: Vec<i32> = self
            .pending_effects
            .range(lo..=hi)
            .map(|(&id, _)| id)
            .collect();
        set(&mut self.pending_masks, pending);
        if self.keep_erased_effects {
            let erased: Vec<i32> = self
                .erased_in_tick
                .range(lo..=hi)
                .map(|(&id, _)| id)
                .collect();
            set(&mut self.erased_masks, erased);
        }
    }

    /// Turns every picture's mask flag off (command 290 target 3 type 0).
    pub fn reset_masks(&mut self) {
        for picture in self.shown.values_mut() {
            picture.mask_enabled = false;
        }
        self.pending_masks.clear();
        self.erased_masks.clear();
    }

    /// The IDs whose mask flag is on: the shown pictures, then the delayed Shows' and the
    /// erased-this-tick slots' (a savestate's masks section).
    pub fn mask_flags(&self) -> [Vec<i32>; 3] {
        [
            self.shown
                .iter()
                .filter(|(_, picture)| picture.mask_enabled)
                .map(|(&id, _)| id)
                .collect(),
            self.pending_masks.iter().copied().collect(),
            self.erased_masks.iter().copied().collect(),
        ]
    }

    /// Puts back what [`Self::mask_flags`] gave.
    pub fn restore_mask_flags(&mut self, [shown, pending, erased]: [Vec<i32>; 3]) {
        for picture in self.shown.values_mut() {
            picture.mask_enabled = false;
        }
        for id in shown {
            if let Some(picture) = self.shown.get_mut(&id) {
                picture.mask_enabled = true;
            }
        }
        self.pending_masks = pending.into_iter().collect();
        self.erased_masks = erased.into_iter().collect();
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

    /// Advances one tick without image sizes ([`Pictures::tick_measured`]).
    pub fn tick(&mut self) {
        self.tick_measured(None);
    }

    /// Advances one tick at the full 60 frames a second.
    pub fn tick_measured(&mut self, metrics: Option<&dyn PictureMetrics>) {
        self.tick_measured_by(metrics, 1);
    }

    /// Advances one tick: delayed commands whose time came run (sized by
    /// `metrics`), then every motion steps, and finished erases are removed,
    /// as are the retained 0-frame erased slots no pending command names.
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
            self.apply_measured_by(command, metrics, step);
        }
        let attachments = &mut self.attachments;
        self.shown.retain(|&id, picture| {
            let erased = picture.tick(step);
            if erased {
                // A timed Erase that ends takes the picture off its character.
                attachments.forget(id);
            }
            !erased
        });
        self.erased_in_tick.clear();
        self.erased_masks.clear();
        // As Game.exe, an erased slot goes at the end of the tick unless a delayed command
        // still waits for it.
        let pending = &self.pending;
        self.erased_slots
            .retain(|&id, _| pending.iter().any(|(_, command)| command.targets(id)));
    }
}

crate::savestate::codec::persist_enum!(PictureSource {
    0 => File(file),
    1 => Text(text),
    2 => Window { file, width, height },
});
crate::savestate::codec::persist_enum!(Anchor {
    0 => TopLeft {},
    1 => Center {},
    2 => BottomLeft {},
    3 => TopRight {},
    4 => BottomRight {},
    5 => TopCenter {},
    6 => BottomCenter {},
});
crate::savestate::codec::persist_enum!(BlendMode {
    0 => Normal {},
    1 => Add {},
    2 => Subtract {},
    3 => Multiply {},
});
crate::savestate::codec::persist_struct!(PictureLook {
    x,
    y,
    opacity,
    zoom_width,
    zoom_height,
    angle,
    color,
    free_transform
});
crate::savestate::codec::persist_struct!(PictureChange {
    anchor,
    blend,
    divisions,
    pattern,
    opacity,
    x,
    y,
    relative,
    zoom_width,
    zoom_height,
    angle,
    color,
    free_transform,
    link_to_scroll,
    preserve_link,
    duration
} skip {
    screen_camera_axes
});
crate::savestate::codec::persist_enum!(PictureAction {
    0 => Show { source, change },
    1 => Move(change),
    2 => Erase { duration },
    3 => Effect(effect),
    4 => ResetDelay {},
});
crate::savestate::codec::persist_struct!(PictureCommand { ids, delay, action });
crate::savestate::codec::persist_struct!(Motion {
    from,
    to,
    elapsed,
    duration
});
crate::savestate::codec::persist_tuple!(TextTyping(message));
crate::savestate::codec::persist_struct!(Picture {
    source,
    anchor,
    blend,
    divisions,
    pattern,
    link_to_scroll,
    nearest_scaling,
    look,
    effects,
    z_order,
    duration,
    motion,
    erasing,
    typing,
    ticked_since_show,
    shown_at
} skip {
    filters,
    mask_enabled,
    screen_camera_axes
});
crate::savestate::codec::persist_struct!(Pictures {
    shown,
    pending,
    camera,
    next_shown,
    legacy_move,
    screenshot_requests,
    keep_erased_effects,
    erased_in_tick,
    keep_erased_slots,
    erased_slots,
    pending_effects,
    hover_includes_far_edges,
    info_max_field,
    inline_speed_overshoot,
    text_typewriter,
    next_picture_nearest,
    attachments
} skip {
    pending_masks,
    erased_masks,
    show_resets_motion,
    picture_box
});

#[cfg(test)]
mod tests;
