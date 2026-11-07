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

use crate::picture_effect::{PictureEffect, PictureEffects};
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
        file: String,
        width: i32,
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
    #[default]
    TopLeft,
    Center,
    BottomLeft,
    TopRight,
    BottomRight,
    TopCenter,
    BottomCenter,
}

impl Anchor {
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

    /// Offset from the anchor point to the top-left corner of a `width` x
    /// `height` box.
    pub fn top_left_offset(self, width: i32, height: i32) -> (i32, i32) {
        let x = match self {
            Self::TopLeft | Self::BottomLeft => 0,
            Self::Center | Self::TopCenter | Self::BottomCenter => -(width / 2),
            Self::TopRight | Self::BottomRight => -width,
        };
        let y = match self {
            Self::TopLeft | Self::TopRight | Self::TopCenter => 0,
            Self::Center => -(height / 2),
            Self::BottomLeft | Self::BottomRight | Self::BottomCenter => -height,
        };
        (x, y)
    }
}

/// How a picture is composited (header bits 8..12; `0xF` keeps the current
/// mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Add,
    Subtract,
    Multiply,
}

impl BlendMode {
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Normal,
            1 => Self::Add,
            2 => Self::Subtract,
            3 => Self::Multiply,
            _ => return None,
        })
    }
}

/// A free-transform picture's corners in Game.exe's slot order (
/// X, Y): top-left, top-right, bottom-left, bottom-right.
pub type Corners = [(i32, i32); 4];

/// The interpolated part of a picture's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureLook {
    pub x: i32,
    pub y: i32,
    /// 0 (invisible) to 255.
    pub opacity: i32,
    /// Percent.
    pub zoom_width: i32,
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
        let lerp = |a: i32, b: i32| {
            let step =
                (i64::from(b) - i64::from(a)) * i64::from(elapsed) / i64::from(duration.max(1));
            i32::try_from(i64::from(a) + step).unwrap_or(b)
        };
        Self {
            x: lerp(self.x, to.x),
            y: lerp(self.y, to.y),
            opacity: lerp(self.opacity, to.opacity),
            zoom_width: lerp(self.zoom_width, to.zoom_width),
            zoom_height: lerp(self.zoom_height, to.zoom_height),
            angle: lerp(self.angle, to.angle),
            color: [0, 1, 2].map(|i| lerp(self.color[i], to.color[i])),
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
fn corners_toward(from: Corners, dest: Corners, elapsed: u32, duration: u32) -> Corners {
    let duration = i64::from(duration.max(1));
    let remaining = (duration - i64::from(elapsed)).max(0);
    let lerp = |a: i32, b: i32| {
        let step = (i64::from(a) - i64::from(b)) * remaining / duration;
        i32::try_from(i64::from(b) + step).unwrap_or(b)
    };
    [0, 1, 2, 3].map(|i| (lerp(from[i].0, dest[i].0), lerp(from[i].1, dest[i].1)))
}

/// `corners` moved by `(dx, dy)`, saturating.
pub fn offset_corners(corners: Corners, (dx, dy): (i32, i32)) -> Corners {
    corners.map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
}

/// A picture on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub source: PictureSource,
    pub anchor: Anchor,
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
    motion: Option<Motion>,
    /// Removed when its motion ends.
    erasing: bool,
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
        let pick = |corners: Corners| {
            let (x, y) = corners[index / 2];
            if index.is_multiple_of(2) { x } else { y }
        };
        let Some(dest) = self.target().free_transform.map(pick) else {
            return -1;
        };
        let Some((motion, start)) = self
            .motion
            .and_then(|m| m.from.free_transform.map(|from| (m, pick(from))))
        else {
            return dest;
        };
        let duration = f64::from(motion.duration.max(1));
        let remaining = f64::from(motion.duration.saturating_sub(motion.elapsed));
        let value = f64::from(dest) + (f64::from(start) - f64::from(dest)) * remaining / duration;
        trunc_to_i32(value)
    }

    /// Changes the look to `to` over `duration` ticks (at once for 0).
    fn transition(&mut self, to: PictureLook, duration: u32) {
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

    /// Advances the motion and the effects one tick; true when an erase
    /// finished.
    fn tick(&mut self, step: u32) -> bool {
        self.effects.tick();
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
    pub anchor: Keep<Anchor>,
    pub blend: Keep<BlendMode>,
    pub divisions: Keep<(u32, u32)>,
    pub pattern: Keep<i32>,
    pub opacity: Keep<i32>,
    pub x: Keep<i32>,
    pub y: Keep<i32>,
    /// `x` and `y` are added to the current position.
    pub relative: bool,
    pub zoom_width: Keep<i32>,
    pub zoom_height: Keep<i32>,
    pub angle: Keep<i32>,
    pub color: Keep<[i32; 3]>,
    /// Free transform corners (header bit 26): replace the position, zoom
    /// and angle of a file picture; `relative` adds them to the current
    /// corners. Other pictures take `x` and `y` instead.
    pub free_transform: Keep<Corners>,
    pub link_to_scroll: bool,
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
    pub action: PictureAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureAction {
    Show {
        source: PictureSource,
        change: PictureChange,
    },
    Move(PictureChange),
    /// Fades out over `duration` ticks, then removes the picture.
    Erase {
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
}

/// A picture as a loaded Game.exe save puts it back: the settled state, at
/// its target. What a save does not hold keeps a new picture's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredPicture {
    pub id: i32,
    pub source: PictureSource,
    pub pattern: i32,
    /// Position, opacity, zoom, angle and free transform corners; the color
    /// is the default (unchanged).
    pub look: PictureLook,
    pub z_order: i32,
    /// The order the pictures were shown in: what a load reads from the
    /// save, and [`Pictures::restorable`] gives as the rank among the
    /// pictures held (0 for the first shown). It is saved in the
    /// word, which Game.exe uses as debug caller metadata and never to draw.
    pub show_order: i32,
}

impl Pictures {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes `pictures` the whole table, as a load does: Game.exe's picture
    /// list is the save's, so the pictures shown before, and the commands still
    /// waiting for their delay, are gone. A restored picture is idle: no
    /// motion, no effect.
    pub fn replace(&mut self, pictures: impl IntoIterator<Item = RestoredPicture>) {
        self.shown.clear();
        self.pending.clear();
        self.next_shown = 0;
        for restored in pictures {
            let shown_at = i64::from(restored.show_order);
            self.next_shown = self.next_shown.max(shown_at + 1);
            self.shown.insert(
                restored.id,
                Picture {
                    source: restored.source,
                    anchor: Anchor::default(),
                    blend: BlendMode::default(),
                    divisions: (1, 1),
                    pattern: restored.pattern,
                    link_to_scroll: false,
                    look: restored.look,
                    effects: PictureEffects::default(),
                    z_order: restored.z_order,
                    motion: None,
                    erasing: false,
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
            })
            .collect()
    }

    /// Tells the pictures where the map camera is, in whole pixels
    /// (truncated toward 0): a picture linked to the scroll is set in
    /// screen coordinates and stored in map coordinates.
    pub fn set_camera(&mut self, camera: (i32, i32)) {
        self.camera = camera;
    }

    pub fn get(&self, id: i32) -> Option<&Picture> {
        self.shown.get(&id)
    }

    /// Clears the command 290 effects of every shown picture (target 3,
    /// type 0).
    pub fn reset_effects(&mut self) {
        for picture in self.shown.values_mut() {
            picture.effects = PictureEffects::default();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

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
    pub fn apply_measured(
        &mut self,
        command: PictureCommand,
        metrics: Option<&dyn PictureMetrics>,
    ) {
        if command.delay > 0 && command.action != PictureAction::ResetDelay {
            self.pending.push((command.delay, command));
            return;
        }
        let (lo, hi) = (
            command.ids.0.min(command.ids.1),
            command.ids.0.max(command.ids.1),
        );
        match command.action {
            PictureAction::Show { source, change } => {
                let shown_hi = (i64::from(lo) + MAX_SHOW_RANGE - 1).min(i64::from(hi));
                for id in lo..=i32::try_from(shown_hi).unwrap_or(hi) {
                    self.show(id, source.clone(), &change, metrics);
                }
            }
            PictureAction::Move(change) => {
                let camera = self.camera;
                for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
                    let linked = change.linked_for(picture.link_to_scroll, camera);
                    move_picture(picture, &linked, metrics);
                    picture.link_to_scroll = change.link_to_scroll;
                }
            }
            PictureAction::Erase { duration } => {
                if duration == 0 {
                    self.shown.retain(|id, _| !(lo..=hi).contains(id));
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
            }
            PictureAction::ResetDelay => {
                self.pending.retain(|(_, pending)| {
                    let (a, b) = pending.ids;
                    b.max(a) < lo || a.min(b) > hi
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
        // The link conversion of the setter, against
        // the linked state of the picture shown under this ID, if any.
        let was_linked = self.shown.get(&id).is_some_and(|p| p.link_to_scroll);
        let shifted = change.linked_for(was_linked, self.camera);
        let change = &shifted;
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
                    effects: PictureEffects::default(),
                    z_order: 0,
                    motion: None,
                    erasing: false,
                    shown_at: self.next_shown,
                };
                self.next_shown += 1;
                picture.transition(full, change.duration);
                picture
            }
        };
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
    pub fn tick_measured_by(&mut self, metrics: Option<&dyn PictureMetrics>, frame_step: u32) {
        let step = frame_step.max(1);
        let mut due = Vec::new();
        self.pending.retain_mut(|(remaining, command)| {
            *remaining = remaining.saturating_sub(step);
            if *remaining == 0 {
                due.push(command.clone());
                false
            } else {
                true
            }
        });
        for mut command in due {
            command.delay = 0;
            self.apply_measured(command, metrics);
        }
        self.shown.retain(|_, picture| !picture.tick(step));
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
            [0, 1, 2, 3].map(|i| {
                (
                    start[i].0.saturating_add(corners[i].0),
                    start[i].1.saturating_add(corners[i].1),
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
    #[allow(clippy::cast_possible_truncation)]
    let truncated = value as i32;
    truncated
}

/// Pixel sizes the engine cannot work out alone: the host loads the images
/// and lays out the text.
pub trait PictureMetrics {
    /// Width and height of image file `file` (as a picture names it), or
    /// `None` when it cannot be loaded.
    fn image_size(&self, file: &str) -> Option<(u32, u32)>;
    /// Width and height of `text` as a text picture lays it out.
    fn text_size(&self, text: &ExpandedText) -> (u32, u32);
}

/// The host's [`PictureMetrics`], if it installed one. It measures and
/// holds no game state, so any two compare equal.
#[derive(Clone, Default)]
pub struct Metrics(Option<Rc<dyn PictureMetrics>>);

impl Metrics {
    pub fn new(metrics: Rc<dyn PictureMetrics>) -> Self {
        Self(Some(metrics))
    }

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
    pub const X: i32 = 0;
    pub const Y: i32 = 1;
    pub const WIDTH: i32 = 2;
    pub const HEIGHT: i32 = 3;
    pub const PATTERN: i32 = 4;
    pub const OPACITY: i32 = 5;
    pub const ANGLE: i32 = 6;
    pub const SCALE: i32 = 7;
    pub const MOUSE_HOVER: i32 = 8;
    pub const IN_USE: i32 = 9;
    pub const STRING_DONE: i32 = 10;
    pub const SCALE_WIDTH: i32 = 11;
    pub const SCALE_HEIGHT: i32 = 12;
    /// Free transform corners: top-left X, Y (13, 14), top-right (15, 16),
    /// bottom-left (17, 18), bottom-right (19, 20).
    pub const TOP_LEFT_X: i32 = 13;
    pub const BOTTOM_RIGHT_Y: i32 = 20;
    /// A video picture's playback position; the engine plays none.
    pub const VIDEO_POSITION: i32 = 21;
    /// A video picture's length; the engine plays none.
    pub const VIDEO_DURATION: i32 = 22;
    /// The drawing order, [`super::Picture::z_order`] (case 23).
    pub const Z_ORDER: i32 = 23;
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
/// - 13..=20, the free transform corners ([`Picture::corner_field`]): -1
///   when the picture has none (clear);
/// - "String Display Done?": -1 for file and window pictures (set only by the string picture show, is clear);
/// - 21 and 22, a video's position and length: 0, the engine plays none;
/// - 23, the Z-order ([`Picture::z_order`]).
///
/// A size the host cannot measure (no [`PictureMetrics`], or an image that
/// does not load) reads 0, and a string picture's "String Display Done?"
/// reads 1 (gradual display is not modelled, the text is all there): none of
/// these end the command.
///
/// - 8, "Mouse Pointer Hover?": 1 when `mouse` (system variables 71 / 72)
///   lies on the picture ([`Picture::is_under`]), else 0. Provisional: the
///   hit test is not confirmed in Game.exe.
///
/// `None` (not answered) for the fields after 23.
pub fn picture_info(
    picture: Option<&Picture>,
    field: i32,
    metrics: Option<&dyn PictureMetrics>,
    mouse: (i32, i32),
) -> Option<i32> {
    use picture_field::{
        ANGLE, BOTTOM_RIGHT_Y, HEIGHT, IN_USE, MOUSE_HOVER, OPACITY, PATTERN, SCALE, SCALE_HEIGHT,
        SCALE_WIDTH, STRING_DONE, TOP_LEFT_X, VIDEO_DURATION, VIDEO_POSITION, WIDTH, X, Y, Z_ORDER,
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
            PictureSource::Text(_) => 1,
            PictureSource::File(_) | PictureSource::Window { .. } => -1,
        },
        VIDEO_POSITION | VIDEO_DURATION => 0,
        SCALE_WIDTH => look.zoom_width,
        SCALE_HEIGHT => look.zoom_height,
        TOP_LEFT_X..=BOTTOM_RIGHT_Y => {
            picture.corner_field(usize::try_from(field - TOP_LEFT_X).unwrap_or(0))
        }
        Z_ORDER => picture.z_order,
        MOUSE_HOVER => i32::from(picture.is_under(mouse, metrics)),
        _ => return None,
    })
}

/// Whether `point` lies in the triangle `a`, `b`, `c` (edges included).
fn in_triangle(point: (i32, i32), [a, b, c]: [(i32, i32); 3]) -> bool {
    let side = |from: (i32, i32), to: (i32, i32)| {
        let cross = i64::from(to.0 - from.0) * i64::from(point.1 - from.1)
            - i64::from(to.1 - from.1) * i64::from(point.0 - from.0);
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

impl Picture {
    /// Whether the screen point `mouse` is on the picture. Provisional (the
    /// hit test is not confirmed in Game.exe; rotation is ignored): a
    /// free-transformed picture is the quad of its current corners
    /// (edges included); any other is its anchored box, the cell scaled by
    /// the current zoom, with the left and top edges in and the right and
    /// bottom edges out. A picture the host cannot measure has no box.
    pub fn is_under(&self, mouse: (i32, i32), metrics: Option<&dyn PictureMetrics>) -> bool {
        let look = &self.look;
        if let Some([top_left, top_right, bottom_left, bottom_right]) = look.free_transform {
            return in_triangle(mouse, [top_left, top_right, bottom_right])
                || in_triangle(mouse, [top_left, bottom_right, bottom_left]);
        }
        let Some((width, height)) = metrics.and_then(|metrics| self.base_size(metrics)) else {
            return false;
        };
        let scale = |size: i32, percent: i32| {
            let scaled = i64::from(size) * i64::from(percent) / i64::from(FULL_PERCENT);
            i32::try_from(scaled).unwrap_or(i32::MAX)
        };
        let (width, height) = (
            scale(width, look.zoom_width),
            scale(height, look.zoom_height),
        );
        let (dx, dy) = self.anchor.top_left_offset(width, height);
        let (left, top) = (look.x.saturating_add(dx), look.y.saturating_add(dy));
        mouse.0 >= left
            && mouse.1 >= top
            && i64::from(mouse.0) < i64::from(left) + i64::from(width)
            && i64::from(mouse.1) < i64::from(top) + i64::from(height)
    }

    /// The size Game.exe keeps for a file or text picture: one cell of the
    /// image (the image cut into `divisions`; Game.exe reads it from the
    /// loaded cell's handle), or the laid-out text. A window's is its own
    /// width and height. `None` when the image cannot be measured.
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
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn file(name: &str) -> PictureSource {
        PictureSource::File(name.to_owned())
    }

    fn show(id: i32, x: i32, y: i32) -> PictureCommand {
        PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange {
                    x: Some(x),
                    y: Some(y),
                    ..PictureChange::default()
                },
            },
        }
    }

    fn moved(id: i32, change: PictureChange) -> PictureCommand {
        PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Move(change),
        }
    }

    fn erase(ids: (i32, i32), duration: u32) -> PictureCommand {
        PictureCommand {
            ids,
            delay: 0,
            action: PictureAction::Erase { duration },
        }
    }

    fn look(pictures: &Pictures, id: i32) -> PictureLook {
        pictures.get(id).unwrap().look
    }

    fn linked(x: i32, y: i32) -> PictureChange {
        PictureChange {
            x: Some(x),
            y: Some(y),
            link_to_scroll: true,
            ..PictureChange::default()
        }
    }

    fn show_with(id: i32, change: PictureChange) -> PictureCommand {
        PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change,
            },
        }
    }

    fn at(pictures: &Pictures, id: i32) -> (i32, i32) {
        (look(pictures, id).x, look(pictures, id).y)
    }

    #[test]
    fn a_linked_show_stores_the_given_position_plus_the_camera() {
        // The UTF-8 3.x game: screen coordinates in, map
        // coordinates stored.
        let mut pictures = Pictures::new();
        pictures.set_camera((0, 48));
        pictures.apply(show_with(1, linked(0, -16)));
        assert_eq!(at(&pictures, 1), (0, 32));
        assert!(pictures.get(1).unwrap().link_to_scroll);
        // Map 187's event 0 on a later run, the camera elsewhere: the same
        // stored position.
        pictures.set_camera((229, 2));
        pictures.apply(show_with(1, linked(-229, 30)));
        assert_eq!(at(&pictures, 1), (0, 32));
    }

    #[test]
    fn a_show_without_the_link_stores_the_given_position() {
        let mut pictures = Pictures::new();
        pictures.set_camera((50, 60));
        pictures.apply(show(1, 10, 20));
        assert_eq!(at(&pictures, 1), (10, 20));
        assert!(!pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn an_absolute_linked_move_gives_the_position_plus_the_camera() {
        // Only a relative offset of a picture that is already
        // linked is kept as it is.
        let mut pictures = Pictures::new();
        pictures.set_camera((100, 10));
        pictures.apply(show_with(1, linked(0, 0)));
        pictures.set_camera((300, 40));
        pictures.apply(moved(1, linked(150, 25)));
        assert_eq!(at(&pictures, 1), (450, 65));
        assert!(pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn a_relative_linked_move_of_a_linked_picture_keeps_its_offset() {
        let mut pictures = Pictures::new();
        pictures.set_camera((100, 10));
        pictures.apply(show_with(1, linked(0, 0)));
        assert_eq!(at(&pictures, 1), (100, 10));
        pictures.set_camera((130, 15));
        pictures.apply(moved(
            1,
            PictureChange {
                relative: true,
                ..linked(5, 7)
            },
        ));
        assert_eq!(at(&pictures, 1), (105, 17));
        assert!(pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn a_relative_linked_move_of_an_unlinked_picture_adds_the_camera() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 5, 5));
        pictures.set_camera((100, 10));
        pictures.apply(moved(
            1,
            PictureChange {
                relative: true,
                ..linked(2, 3)
            },
        ));
        assert_eq!(at(&pictures, 1), (107, 18));
        assert!(pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn a_move_with_the_link_of_an_unlinked_picture_links_it_at_the_camera() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 5, 5));
        pictures.set_camera((100, 10));
        pictures.apply(moved(1, linked(20, 30)));
        assert_eq!(at(&pictures, 1), (120, 40));
        assert!(pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn an_absolute_move_that_clears_the_link_stores_the_given_position() {
        let mut pictures = Pictures::new();
        pictures.set_camera((100, 10));
        pictures.apply(show_with(1, linked(0, 0)));
        pictures.set_camera((130, 15));
        let unlink = PictureChange {
            x: Some(250),
            y: Some(50),
            ..PictureChange::default()
        };
        pictures.apply(moved(1, unlink));
        assert_eq!(at(&pictures, 1), (250, 50));
        assert!(!pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn a_relative_move_that_clears_the_link_keeps_the_picture_on_screen() {
        // The UTF-8 3.x game map 187 event 2, "自販機明かり": `150` relative, no link,
        // x and y not given, on picture -1945 shown linked at map (0, 32).
        // The offset is 0, so the picture goes to `0 - cam` from (0, 32):
        // the screen position it had, (-cam_x, 32 - cam_y).
        let mut pictures = Pictures::new();
        pictures.set_camera((0, 48));
        pictures.apply(show_with(1, linked(0, -16)));
        assert_eq!(at(&pictures, 1), (0, 32));
        pictures.set_camera((141, 26));
        pictures.apply(moved(
            1,
            PictureChange {
                relative: true,
                ..PictureChange::default()
            },
        ));
        assert_eq!(at(&pictures, 1), (-141, 6));
        assert!(!pictures.get(1).unwrap().link_to_scroll);
        // It stays where it is while the camera moves on.
        pictures.set_camera((229, 2));
        pictures.tick();
        assert_eq!(at(&pictures, 1), (-141, 6));
    }

    #[test]
    fn a_relative_move_that_clears_the_link_converts_the_offset() {
        let mut pictures = Pictures::new();
        pictures.set_camera((100, 10));
        pictures.apply(show_with(1, linked(0, 0)));
        pictures.set_camera((130, 15));
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(4),
                y: Some(6),
                relative: true,
                ..PictureChange::default()
            },
        ));
        assert_eq!(at(&pictures, 1), (100 + 4 - 130, 10 + 6 - 15));
    }

    #[test]
    fn a_show_over_a_linked_picture_follows_the_same_rules() {
        let mut pictures = Pictures::new();
        pictures.set_camera((100, 10));
        pictures.apply(show_with(1, linked(0, 0)));
        pictures.set_camera((130, 15));
        pictures.apply(show(1, 7, 8));
        assert_eq!(at(&pictures, 1), (7, 8), "absolute: as given");
        assert!(!pictures.get(1).unwrap().link_to_scroll);
    }

    #[test]
    fn a_delayed_linked_show_uses_the_camera_when_it_runs() {
        let mut pictures = Pictures::new();
        pictures.set_camera((10, 10));
        let mut command = show_with(1, linked(1, 2));
        command.delay = 2;
        pictures.apply(command);
        pictures.set_camera((40, 50));
        pictures.tick();
        pictures.tick();
        assert_eq!(at(&pictures, 1), (41, 52));
    }

    #[test]
    fn z_order_survives_shows_and_moves_until_erased() {
        let mut pictures = Pictures::new();
        pictures.apply(show(5, 10, 20));
        assert_eq!(pictures.get(5).unwrap().z_order, 0, "a new picture");
        pictures.apply(PictureCommand {
            ids: (4, 6),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::ZOrder(3)),
        });
        assert_eq!(pictures.get(4), None, "not shown: not created");
        let x = |x| PictureChange {
            x: Some(x),
            ..PictureChange::default()
        };
        // Neither a move (command 150) nor a show over the picture writes
        // Game.exe's.
        pictures.apply(moved(5, x(30)));
        pictures.apply(show(5, 0, 0));
        assert_eq!(pictures.get(5).unwrap().z_order, 3);
        // Erased and shown again: a new picture.
        pictures.apply(erase((5, 5), 0));
        pictures.apply(show(5, 0, 0));
        assert_eq!(pictures.get(5).unwrap().z_order, 0);
    }

    #[test]
    fn shows_moves_and_erases() {
        let mut pictures = Pictures::new();
        pictures.apply(show(5, 10, 20));
        assert_eq!((look(&pictures, 5).x, look(&pictures, 5).y), (10, 20));
        assert_eq!(look(&pictures, 5).opacity, 255);
        pictures.apply(moved(
            5,
            PictureChange {
                x: Some(30),
                ..PictureChange::default()
            },
        ));
        assert_eq!(look(&pictures, 5).x, 30, "a 0-tick move is instant");
        assert_eq!(look(&pictures, 5).y, 20, "unset values are kept");
        pictures.apply(erase((5, 5), 0));
        assert!(pictures.is_empty());
        // Moving or erasing a missing picture does nothing.
        pictures.apply(moved(9, PictureChange::default()));
        pictures.apply(erase((9, 9), 4));
        assert!(pictures.is_empty());
    }

    #[test]
    fn moves_interpolate_over_their_ticks() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 100));
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(40),
                opacity: Some(55),
                duration: 4,
                ..PictureChange::default()
            },
        ));
        assert!(pictures.get(1).unwrap().is_moving());
        let mut xs = Vec::new();
        for _ in 0..5 {
            pictures.tick();
            xs.push((look(&pictures, 1).x, look(&pictures, 1).opacity));
        }
        assert_eq!(xs, [(10, 205), (20, 155), (30, 105), (40, 55), (40, 55)]);
        assert!(!pictures.get(1).unwrap().is_moving());
        // Relative moves add to the position; a later move starts from the
        // target of an unfinished one.
        let step = PictureChange {
            x: Some(-5),
            y: Some(5),
            relative: true,
            duration: 10,
            ..PictureChange::default()
        };
        pictures.apply(moved(1, step.clone()));
        pictures.apply(moved(1, step));
        assert_eq!(pictures.get(1).unwrap().target().x, 30);
        assert_eq!(pictures.get(1).unwrap().target().y, 110);
    }

    #[test]
    fn moves_delays_and_effects_count_down_by_the_frame_step() {
        // 30 frames a second halve
        // every picture countdown.
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 100));
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(40),
                duration: 4,
                ..PictureChange::default()
            },
        ));
        let mut xs = Vec::new();
        for _ in 0..3 {
            pictures.tick_measured_by(None, 2);
            xs.push(look(&pictures, 1).x);
        }
        assert_eq!(xs, [20, 40, 40], "four frames in two ticks");
        assert!(!pictures.get(1).unwrap().is_moving());
        // A delay of 4 frames runs on the second tick, not the fourth.
        let mut delayed = erase((1, 1), 0);
        delayed.delay = 4;
        pictures.apply(delayed);
        pictures.tick_measured_by(None, 2);
        assert!(pictures.get(1).is_some());
        pictures.tick_measured_by(None, 2);
        assert!(pictures.get(1).is_none());
        // A step of 0 counts as 1, as the engine never divides by it.
        pictures.apply(show(2, 0, 0));
        pictures.apply(erase((2, 2), 2));
        pictures.tick_measured_by(None, 0);
        assert!(pictures.get(2).is_some());
        pictures.tick_measured_by(None, 0);
        assert!(pictures.get(2).is_none());
    }

    #[test]
    fn auto_pattern_switches_the_shown_pattern_of_existing_pictures_in_range() {
        use crate::picture_effect::{PatternMode, PictureEffect};
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 0));
        pictures.apply(show(2, 0, 0));
        // Pictures 1..=3, 3 not shown: it gets nothing, and shows later
        // as it would have anyway.
        pictures.apply(PictureCommand {
            ids: (1, 3),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::AutoPattern {
                first: 2,
                last: 4,
                interval: 2,
                mode: PatternMode::Loop,
            }),
        });
        pictures.apply(show(3, 0, 0));
        let shown = |pictures: &Pictures, id| pictures.get(id).unwrap().shown_pattern();
        assert_eq!(
            (
                shown(&pictures, 1),
                shown(&pictures, 2),
                shown(&pictures, 3)
            ),
            (2, 2, 1)
        );
        for _ in 0..2 {
            pictures.tick();
        }
        assert_eq!(
            (
                shown(&pictures, 1),
                shown(&pictures, 2),
                shown(&pictures, 3)
            ),
            (3, 3, 1)
        );
        // An erase removes the effect with the picture.
        pictures.apply(erase((1, 1), 0));
        pictures.apply(show(1, 0, 0));
        assert_eq!(shown(&pictures, 1), 1);
        // A move's pattern is kept under the switch, which still shows.
        pictures.apply(moved(
            2,
            PictureChange {
                pattern: Some(7),
                ..PictureChange::default()
            },
        ));
        assert_eq!(pictures.get(2).unwrap().pattern, 7);
        assert_eq!(shown(&pictures, 2), 3);
    }

    #[test]
    fn timed_erase_fades_then_removes() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 0));
        pictures.apply(erase((1, 1), 2));
        pictures.tick();
        assert_eq!(look(&pictures, 1).opacity, 128);
        pictures.tick();
        assert!(pictures.get(1).is_none());
    }

    #[test]
    fn a_move_does_not_bring_back_a_picture_that_is_fading_out() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 0));
        pictures.apply(erase((1, 1), 2));
        pictures.apply(moved(
            1,
            PictureChange {
                duration: 4,
                ..PictureChange::default()
            },
        ));
        pictures.tick();
        assert_eq!(look(&pictures, 1).opacity, 128, "the fade goes on");
        pictures.tick();
        assert!(pictures.get(1).is_none(), "erased all the same");
    }

    #[test]
    fn ranges_and_delays() {
        let mut pictures = Pictures::new();
        for id in [10, 11, 12, 20] {
            pictures.apply(show(id, id, 0));
        }
        pictures.apply(erase((12, 10), 0));
        let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [20], "ranges include both ends, in either order");
        // A delayed erase waits its ticks; reset delay cancels it.
        let mut delayed = erase((20, 20), 0);
        delayed.delay = 2;
        pictures.apply(delayed.clone());
        pictures.tick();
        assert!(pictures.get(20).is_some());
        pictures.tick();
        assert!(pictures.get(20).is_none());
        pictures.apply(show(20, 0, 0));
        pictures.apply(delayed);
        pictures.apply(PictureCommand {
            ids: (0, 99),
            delay: 0,
            action: PictureAction::ResetDelay,
        });
        for _ in 0..5 {
            pictures.tick();
        }
        assert!(pictures.get(20).is_some());
    }

    #[test]
    fn erase_move_effect_and_reset_delay_reach_pictures_past_the_show_cap() {
        let mut pictures = Pictures::new();
        for id in [100, 250_000, 3_900_000] {
            pictures.apply(show(id, 1, 1));
        }
        pictures.apply(show(5, 1, 1));
        // A wide move and effect reach every existing picture in the range.
        pictures.apply(PictureCommand {
            ids: (100, 3_999_999),
            delay: 0,
            action: PictureAction::Move(PictureChange {
                x: Some(77),
                ..PictureChange::default()
            }),
        });
        pictures.apply(PictureCommand {
            ids: (100, 3_999_999),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::ZOrder(9)),
        });
        for id in [100, 250_000, 3_900_000] {
            let picture = pictures.get(id).unwrap();
            assert_eq!(picture.target().x, 77, "moved {id}");
            assert_eq!(picture.z_order, 9, "effect {id}");
        }
        assert_ne!(pictures.get(5).unwrap().target().x, 77, "outside the range");
        // A delayed command on a far picture is cancelled by a wide reset.
        let mut delayed = erase((3_900_000, 3_900_000), 0);
        delayed.delay = 2;
        pictures.apply(delayed);
        pictures.apply(PictureCommand {
            ids: (100, 3_999_999),
            delay: 0,
            action: PictureAction::ResetDelay,
        });
        for _ in 0..3 {
            pictures.tick();
        }
        assert!(pictures.get(3_900_000).is_some());
        // A wide erase removes them all, and nothing outside it.
        pictures.apply(erase((100, 3_999_999), 0));
        let ids: Vec<i32> = pictures.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [5]);
    }

    #[test]
    fn a_range_show_stays_bounded() {
        let mut pictures = Pictures::new();
        let mut command = show(0, 0, 0);
        command.ids = (0, 3_000_000);
        pictures.apply(command);
        assert_eq!(pictures.len(), 100_000, "only Show creates pictures");
    }

    #[test]
    fn shows_fade_in_and_keep_values_over_an_existing_picture() {
        let mut pictures = Pictures::new();
        let mut command = show(3, 8, 8);
        if let PictureAction::Show { change, .. } = &mut command.action {
            change.duration = 2;
            change.anchor = Some(Anchor::Center);
        }
        pictures.apply(command);
        assert_eq!(look(&pictures, 3).opacity, 0);
        assert_eq!(pictures.get(3).unwrap().anchor, Anchor::Center);
        pictures.tick();
        pictures.tick();
        assert_eq!(look(&pictures, 3).opacity, 255);
        // Shown again with "same" values: position and anchor stay, the
        // source changes.
        pictures.apply(PictureCommand {
            ids: (3, 3),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/B.png"),
                change: PictureChange::default(),
            },
        });
        let picture = pictures.get(3).unwrap();
        assert_eq!((picture.look.x, picture.anchor), (8, Anchor::Center));
        assert_eq!(picture.source, file("Picture/B.png"));
    }

    #[test]
    fn effects_reach_shown_pictures_and_end_with_them() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 0));
        pictures.apply(show(2, 0, 0));
        let mut shift = PictureCommand {
            ids: (1, 5),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::Shift {
                x: 7,
                y: 3,
                duration: 0,
            }),
        };
        pictures.apply(shift.clone());
        assert_eq!(pictures.get(1).unwrap().effects.offset(), (7, 3));
        assert_eq!(pictures.get(2).unwrap().effects.offset(), (7, 3));
        // Delayed like any picture command.
        shift.ids = (1, 1);
        shift.delay = 1;
        shift.action = PictureAction::Effect(PictureEffect::Shift {
            x: 0,
            y: 0,
            duration: 0,
        });
        pictures.apply(shift);
        assert_eq!(pictures.get(1).unwrap().effects.offset(), (7, 3));
        pictures.tick();
        assert_eq!(pictures.get(1).unwrap().effects.offset(), (0, 0));
        // Erased and shown again: a fresh picture without effects.
        pictures.apply(erase((2, 2), 0));
        pictures.apply(show(2, 0, 0));
        assert!(pictures.get(2).unwrap().effects.is_idle());
    }

    /// Field 8 over a centered 64 x 32 picture at (100, 50) zoomed to 50 %:
    /// the box is x 84..116, y 42..58.
    fn hover_pictures(free: Option<Corners>) -> Pictures {
        let mut pictures = Pictures::new();
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange {
                    anchor: Some(Anchor::Center),
                    x: Some(100),
                    y: Some(50),
                    zoom_width: Some(50),
                    zoom_height: Some(50),
                    ..PictureChange::default()
                },
            },
        });
        if let Some(corners) = free {
            pictures.apply_measured(moved(1, self::free(corners, 0)), Some(&FixedMetrics));
        }
        pictures
    }

    fn hover(pictures: &Pictures, id: i32, mouse: (i32, i32)) -> Option<i32> {
        picture_info(
            pictures.get(id),
            picture_field::MOUSE_HOVER,
            Some(&FixedMetrics),
            mouse,
        )
    }

    #[test]
    fn hover_is_one_inside_the_anchored_zoomed_box() {
        let pictures = hover_pictures(None);
        assert_eq!(hover(&pictures, 1, (100, 50)), Some(1));
        // The top-left edge is in, the bottom-right edge is out.
        assert_eq!(hover(&pictures, 1, (84, 42)), Some(1));
        assert_eq!(hover(&pictures, 1, (115, 57)), Some(1));
        assert_eq!(hover(&pictures, 1, (116, 50)), Some(0));
        assert_eq!(hover(&pictures, 1, (100, 58)), Some(0));
        assert_eq!(hover(&pictures, 1, (83, 50)), Some(0));
        assert_eq!(hover(&pictures, 1, (100, 41)), Some(0));
    }

    #[test]
    fn hover_reads_minus_one_without_a_picture() {
        let pictures = hover_pictures(None);
        assert_eq!(hover(&pictures, 2, (100, 50)), Some(-1));
    }

    #[test]
    fn hover_is_zero_when_the_picture_cannot_be_measured() {
        let pictures = hover_pictures(None);
        let blind = picture_info(pictures.get(1), picture_field::MOUSE_HOVER, None, (100, 50));
        assert_eq!(blind, Some(0));
    }

    #[test]
    fn hover_follows_the_corners_of_a_free_transform() {
        // A parallelogram: top edge 0..40 at y 0, bottom edge 20..60 at y 30.
        let pictures = hover_pictures(Some([(0, 0), (40, 0), (20, 30), (60, 30)]));
        assert_eq!(hover(&pictures, 1, (30, 15)), Some(1));
        assert_eq!(hover(&pictures, 1, (45, 15)), Some(1));
        // Inside the bounding box but outside the slanted left edge.
        assert_eq!(hover(&pictures, 1, (5, 25)), Some(0));
        assert_eq!(hover(&pictures, 1, (100, 15)), Some(0));
    }

    #[test]
    fn anchors_offset_the_box() {
        assert_eq!(Anchor::TopLeft.top_left_offset(10, 6), (0, 0));
        assert_eq!(Anchor::Center.top_left_offset(10, 6), (-5, -3));
        assert_eq!(Anchor::BottomLeft.top_left_offset(10, 6), (0, -6));
        assert_eq!(Anchor::TopRight.top_left_offset(10, 6), (-10, 0));
        assert_eq!(Anchor::BottomRight.top_left_offset(10, 6), (-10, -6));
        assert_eq!(Anchor::TopCenter.top_left_offset(10, 6), (-5, 0));
        assert_eq!(Anchor::BottomCenter.top_left_offset(10, 6), (-5, -6));
        assert_eq!(Anchor::from_code(7), None);
    }

    /// Images 64 x 32 ("Picture/A.png") and nothing else; text 8 px per
    /// character, 8 px per line.
    struct FixedMetrics;

    impl PictureMetrics for FixedMetrics {
        fn image_size(&self, file: &str) -> Option<(u32, u32)> {
            (file == "Picture/A.png").then_some((64, 32))
        }

        fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
            let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
            let width = u32::try_from(widest).unwrap() * 8;
            (width, u32::try_from(text.lines.len()).unwrap() * 8)
        }
    }

    fn info(pictures: &Pictures, id: i32, field: i32) -> Option<i32> {
        picture_info(pictures.get(id), field, Some(&FixedMetrics), (0, 0))
    }

    #[test]
    fn info_reads_a_missing_picture_as_minus_one_but_not_in_use() {
        let pictures = Pictures::new();
        assert_eq!(info(&pictures, 5, picture_field::X), Some(-1));
        assert_eq!(info(&pictures, 5, picture_field::WIDTH), Some(-1));
        assert_eq!(info(&pictures, 5, picture_field::IN_USE), Some(0));
        // Answered without metrics too.
        assert_eq!(
            picture_info(None, picture_field::HEIGHT, None, (0, 0)),
            Some(-1)
        );
    }

    #[test]
    fn info_reads_the_current_look() {
        use picture_field::{
            ANGLE, IN_USE, OPACITY, PATTERN, SCALE, SCALE_HEIGHT, SCALE_WIDTH, X, Y,
        };
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 10, 20));
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(30),
                pattern: Some(3),
                zoom_width: Some(100),
                zoom_height: Some(50),
                angle: Some(90),
                duration: 2,
                ..PictureChange::default()
            },
        ));
        pictures.tick();
        // Halfway through the move.
        let read = |field| info(&pictures, 1, field);
        assert_eq!((read(X), read(Y)), (Some(20), Some(20)));
        assert_eq!(
            (read(PATTERN), read(OPACITY), read(ANGLE)),
            (Some(3), Some(255), Some(45))
        );
        assert_eq!(
            (read(SCALE_WIDTH), read(SCALE_HEIGHT)),
            (Some(100), Some(75))
        );
        // The width scale is 100: the height scale is read instead.
        assert_eq!(read(SCALE), Some(75));
        assert_eq!(read(IN_USE), Some(1));
        // Not a string picture.
        assert_eq!(read(picture_field::STRING_DONE), Some(-1));
    }

    #[test]
    fn info_sizes_cells_and_text_unscaled_and_windows_by_their_target_zoom() {
        use picture_field::{HEIGHT, WIDTH};
        let mut pictures = Pictures::new();
        let zoomed = PictureChange {
            divisions: Some((4, 2)),
            zoom_width: Some(200),
            zoom_height: Some(50),
            ..PictureChange::default()
        };
        let show_source = |id, source| PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source,
                change: zoomed.clone(),
            },
        };
        pictures.apply(show_source(1, file("Picture/A.png")));
        pictures.apply(show_source(2, file("Picture/Missing.png")));
        let text = crate::text_codes::expand("HP\n2000", |_, _| None);
        pictures.apply(show_source(3, PictureSource::Text(text)));
        let window = PictureSource::Window {
            file: "SystemFile/WindowBase.png".to_owned(),
            width: 120,
            height: 33,
        };
        pictures.apply(show_source(4, window));
        let size = |id| (info(&pictures, id, WIDTH), info(&pictures, id, HEIGHT));
        // One cell of 64 x 32 cut 4 x 2, zoom ignored.
        assert_eq!(size(1), (Some(16), Some(16)));
        assert_eq!(size(2), (Some(0), Some(0)), "image not measured");
        // Two lines, the widest 4 characters.
        assert_eq!(size(3), (Some(32), Some(16)));
        // "String Display Done?": -1 unless a string picture, whose
        // gradual display is not modelled: always done.
        let done = |id| info(&pictures, id, picture_field::STRING_DONE);
        assert_eq!((done(1), done(3), done(4)), (Some(-1), Some(1), Some(-1)));
        // 120 x 200 % and 33 x 50 %, truncated.
        assert_eq!(size(4), (Some(240), Some(16)));
        // No host to measure with: 0, not an unanswered read.
        assert_eq!(picture_info(pictures.get(1), WIDTH, None, (0, 0)), Some(0));
        assert_eq!(picture_info(pictures.get(1), HEIGHT, None, (0, 0)), Some(0));
    }

    #[test]
    fn info_reads_the_z_order_at_23_and_no_video_state() {
        use picture_field::{VIDEO_DURATION, VIDEO_POSITION, Z_ORDER};
        assert_eq!(
            (VIDEO_POSITION, VIDEO_DURATION, Z_ORDER),
            (21, 22, 23),
            "the editor's order"
        );
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 0, 0));
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Effect(PictureEffect::ZOrder(7)),
        });
        assert_eq!(info(&pictures, 1, Z_ORDER), Some(7));
        // The engine plays no video: its position and length read 0.
        assert_eq!(info(&pictures, 1, VIDEO_POSITION), Some(0));
        assert_eq!(info(&pictures, 1, VIDEO_DURATION), Some(0));
        // Past the table: still unanswered.
        assert_eq!(info(&pictures, 1, 24), None);
    }

    const QUAD: Corners = [(0, 0), (40, 0), (0, 30), (40, 30)];

    fn free(corners: Corners, duration: u32) -> PictureChange {
        PictureChange {
            free_transform: Some(corners),
            duration,
            ..PictureChange::default()
        }
    }

    fn corner_fields(pictures: &Pictures, id: i32) -> Vec<Option<i32>> {
        (13..=20).map(|field| info(pictures, id, field)).collect()
    }

    #[test]
    fn a_new_free_transform_picture_fades_in_with_its_corners_in_place() {
        let mut pictures = Pictures::new();
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: free(QUAD, 4),
            },
        });
        let picture = pictures.get(1).unwrap();
        assert_eq!(picture.look.free_transform, Some(QUAD));
        assert_eq!(picture.look.opacity, 0);
        assert_eq!(
            corner_fields(&pictures, 1),
            [0, 0, 40, 0, 0, 30, 40, 30].map(Some)
        );
        // X and Y: the middle of the corners.
        assert_eq!(info(&pictures, 1, picture_field::X), Some(20));
        assert_eq!(info(&pictures, 1, picture_field::Y), Some(15));
        // A plain picture reads -1 there.
        pictures.apply(show(2, 5, 5));
        assert_eq!(corner_fields(&pictures, 2), [Some(-1); 8]);
    }

    #[test]
    fn free_transform_moves_interpolate_every_corner_toward_the_target() {
        let mut pictures = Pictures::new();
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: free(QUAD, 0),
            },
        });
        let target = [(-3, 0), (43, 0), (0, 33), (40, 30)];
        pictures.apply(moved(1, free(target, 2)));
        pictures.tick();
        // Drawn: `dest + (start - dest) * 1 / 2` in integers (toward the
        // target); read by 124 in floating point, then truncated.
        let picture = pictures.get(1).unwrap();
        assert_eq!(
            picture.look.free_transform,
            Some([(-2, 0), (42, 0), (0, 32), (40, 30)])
        );
        assert_eq!(
            corner_fields(&pictures, 1),
            [-1, 0, 41, 0, 0, 31, 40, 30].map(Some)
        );
        pictures.tick();
        assert_eq!(pictures.get(1).unwrap().look.free_transform, Some(target));
        assert_eq!(
            corner_fields(&pictures, 1),
            [-3, 0, 43, 0, 0, 33, 40, 30].map(Some)
        );
    }

    #[test]
    fn a_picture_turned_free_transform_starts_from_its_box() {
        let mut pictures = Pictures::new();
        // 64 x 32 centered at (100, 50), zoomed 50 %: a 32 x 16 box.
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange {
                    anchor: Some(Anchor::Center),
                    x: Some(100),
                    y: Some(50),
                    zoom_width: Some(50),
                    zoom_height: Some(50),
                    ..PictureChange::default()
                },
            },
        });
        let command = moved(1, free(QUAD, 4));
        pictures.apply_measured(command, Some(&FixedMetrics));
        let picture = pictures.get(1).unwrap();
        // Far edges half a pixel further, truncated: 100 - 16 + 32 + 0.5.
        assert_eq!(
            picture.look.free_transform,
            Some([(84, 42), (116, 42), (84, 58), (116, 58)])
        );
        assert_eq!(picture.target().free_transform, Some(QUAD));
        // The position, zoom and angle stay.
        assert_eq!((picture.target().x, picture.target().zoom_width), (100, 50));
    }

    #[test]
    fn free_transform_boxes_follow_game_exe_anchor_rules() {
        // The box a 64 x 32 picture at (100, 50) starts a 1-tick move from.
        let start_box = |anchor| {
            let mut pictures = Pictures::new();
            pictures.apply(PictureCommand {
                ids: (1, 1),
                delay: 0,
                action: PictureAction::Show {
                    source: file("Picture/A.png"),
                    change: PictureChange {
                        anchor: Some(anchor),
                        x: Some(100),
                        y: Some(50),
                        ..PictureChange::default()
                    },
                },
            });
            pictures.apply_measured(moved(1, free(QUAD, 1)), Some(&FixedMetrics));
            pictures.get(1).unwrap().look.free_transform.unwrap()
        };
        let corners = |(l, t), (r, b)| [(l, t), (r, t), (l, b), (r, b)];
        assert_eq!(start_box(Anchor::TopLeft), corners((100, 50), (164, 82)));
        assert_eq!(start_box(Anchor::BottomLeft), corners((100, 18), (164, 50)));
        assert_eq!(start_box(Anchor::TopRight), corners((36, 50), (100, 82)));
        assert_eq!(start_box(Anchor::BottomRight), corners((36, 18), (100, 50)));
        // The centered-top and -bottom anchors take the top-right branch.
        assert_eq!(start_box(Anchor::TopCenter), corners((36, 50), (100, 82)));
        assert_eq!(
            start_box(Anchor::BottomCenter),
            corners((36, 50), (100, 82))
        );
    }

    #[test]
    fn plain_moves_keep_free_transform_and_plain_shows_end_it() {
        let mut pictures = Pictures::new();
        let show_free = PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: free(QUAD, 0),
            },
        };
        pictures.apply(show_free);
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(500),
                opacity: Some(100),
                ..PictureChange::default()
            },
        ));
        let picture = pictures.get(1).unwrap();
        assert_eq!(picture.look.free_transform, Some(QUAD));
        assert_eq!(picture.look.opacity, 100);
        assert_eq!(info(&pictures, 1, picture_field::X), Some(20));
        // A show without corners: the position becomes their middle.
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: file("Picture/A.png"),
                change: PictureChange::default(),
            },
        });
        let picture = pictures.get(1).unwrap();
        assert_eq!(picture.look.free_transform, None);
        assert_eq!((picture.look.x, picture.look.y), (20, 15));
        assert_eq!(corner_fields(&pictures, 1), [Some(-1); 8]);
    }

    #[test]
    fn text_and_window_pictures_move_instead_of_taking_corners() {
        let mut pictures = Pictures::new();
        let text = crate::text_codes::expand("Hi", |_, _| None);
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::Text(text),
                change: PictureChange::default(),
            },
        });
        pictures.apply(moved(
            1,
            PictureChange {
                x: Some(12),
                y: Some(34),
                ..free(QUAD, 0)
            },
        ));
        let picture = pictures.get(1).unwrap();
        assert_eq!(picture.look.free_transform, None);
        assert_eq!((picture.look.x, picture.look.y), (12, 34));
    }

    #[test]
    fn restorable_pictures_are_the_settled_state_at_their_targets() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 5, 6));
        pictures.apply(show(2, 0, 0));
        pictures.apply(moved(
            2,
            PictureChange {
                x: Some(100),
                duration: 20,
                ..PictureChange::default()
            },
        ));
        pictures.tick();
        assert!(pictures.get(2).unwrap().is_moving());
        // A picture on its way out is going away, so a save leaves it out.
        pictures.apply(show(3, 1, 1));
        pictures.apply(erase((3, 3), 10));
        let restorable = pictures.restorable();
        let summary: Vec<_> = restorable
            .iter()
            .map(|p| (p.id, p.look.x, p.look.y, p.pattern, p.z_order))
            .collect();
        assert_eq!(summary, [(1, 5, 6, 1, 0), (2, 100, 0, 1, 0)]);
        // Putting them back and asking again gives the same list.
        let mut again = Pictures::new();
        again.replace(restorable.clone());
        assert_eq!(again.restorable(), restorable);
    }

    #[test]
    fn replace_makes_the_restored_pictures_the_whole_table() {
        let mut pictures = Pictures::new();
        pictures.apply(show(1, 5, 6));
        pictures.apply(PictureCommand {
            delay: 30,
            ..show(2, 0, 0)
        });
        pictures.replace([RestoredPicture {
            id: 5000,
            source: file("Picture/COM_Black.png"),
            pattern: 2,
            look: PictureLook {
                x: -3,
                opacity: 128,
                ..PictureLook::default()
            },
            z_order: 4,
            show_order: 10,
        }]);
        assert_eq!(pictures.len(), 1);
        let black = pictures.get(5000).unwrap();
        assert_eq!(black.pattern, 2);
        assert_eq!(
            (black.look.x, black.look.opacity, black.z_order),
            (-3, 128, 4)
        );
        assert!(!black.is_moving());
        // The delayed show of the old table never runs.
        for _ in 0..40 {
            pictures.tick();
        }
        assert_eq!(pictures.len(), 1);
        pictures.replace([]);
        assert!(pictures.is_empty());
    }
    fn orders(pictures: &Pictures) -> Vec<(i32, i32)> {
        pictures
            .restorable()
            .iter()
            .map(|p| (p.id, p.show_order))
            .collect()
    }

    #[test]
    fn the_show_order_is_the_rank_of_creation_and_the_list_is_by_id() {
        let mut pictures = Pictures::new();
        pictures.apply(show(7, 0, 0));
        pictures.apply(show(3, 0, 0));
        assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
        // A show over a shown picture keeps its place.
        pictures.apply(show(7, 5, 5));
        assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
        // The order is among the pictures held: an erased one leaves none,
        // and a new picture is the last.
        pictures.apply(erase((7, 7), 0));
        pictures.apply(show(1, 0, 0));
        assert_eq!(orders(&pictures), [(1, 1), (3, 0)]);
    }

    #[test]
    fn a_loaded_picture_keeps_the_order_its_save_gives() {
        let restored = |id, show_order| RestoredPicture {
            id,
            source: file("Picture/A.png"),
            pattern: 1,
            look: PictureLook::default(),
            z_order: 0,
            show_order,
        };
        let mut pictures = Pictures::new();
        pictures.replace([restored(3, 1), restored(7, 0)]);
        assert_eq!(orders(&pictures), [(3, 1), (7, 0)]);
        // A picture shown after the load is the last shown.
        pictures.apply(show(1, 0, 0));
        assert_eq!(orders(&pictures), [(1, 2), (3, 1), (7, 0)]);
    }
}
