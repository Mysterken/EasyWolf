//! Pictures (command 150): images, text and windows drawn over the map,
//! keyed by picture ID.
//!
//! They belong to the engine, not the map, so they stay up across map
//! transfers. Commands resolve their arguments when they run and are applied
//! here, at once or after their delay; [`Pictures::tick`], once per
//! simulation tick, runs delays, moves, fades and erases. for the command layout and what is
//! provisional.

use std::collections::BTreeMap;

use crate::picture_effect::{PictureEffect, PictureEffects};
use crate::text_codes::ExpandedText;

/// Argument value meaning "keep the current value" ("Same" in the editor).
pub const SAME: i32 = -1_000_000;
/// Default zoom and color percentages.
pub const FULL_PERCENT: i32 = 100;
/// Most pictures one range command touches.
const MAX_RANGE: i64 = 100_000;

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
    /// Tenths of a degree (not drawn yet).
    pub angle: i32,
    /// Red, green, blue percentages (100 unchanged).
    pub color: [i32; 3],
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
        }
    }
}

impl PictureLook {
    /// `self` moved `elapsed / duration` of the way to `to`, each value
    /// linearly, rounded toward `self`.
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
        }
    }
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
    motion: Option<Motion>,
    /// Removed when its motion ends.
    erasing: bool,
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

    /// Advances the motion and the effects one tick; true when an erase
    /// finished.
    fn tick(&mut self) -> bool {
        self.effects.tick();
        let Some(motion) = &mut self.motion else {
            return self.erasing;
        };
        motion.elapsed += 1;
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
    pub link_to_scroll: bool,
    /// Ticks the change takes.
    pub duration: u32,
}

impl PictureChange {
    /// `look` with this change's values.
    fn apply_to(&self, look: &PictureLook) -> PictureLook {
        let position = |current: i32, value: Keep<i32>| match (value, self.relative) {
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

/// Every picture, by ID, drawn in ascending ID order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pictures {
    shown: BTreeMap<i32, Picture>,
    /// Delayed commands with the ticks they still wait, in issue order.
    pending: Vec<(u32, PictureCommand)>,
}

impl Pictures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: i32) -> Option<&Picture> {
        self.shown.get(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    /// Pictures in drawing order: ascending ID.
    pub fn iter(&self) -> impl Iterator<Item = (i32, &Picture)> {
        self.shown.iter().map(|(&id, picture)| (id, picture))
    }

    /// Runs `command` now, or queues it for its delay.
    pub fn apply(&mut self, command: PictureCommand) {
        if command.delay > 0 && command.action != PictureAction::ResetDelay {
            self.pending.push((command.delay, command));
            return;
        }
        let (lo, hi) = (
            command.ids.0.min(command.ids.1),
            command.ids.0.max(command.ids.1),
        );
        let hi = i32::try_from((i64::from(lo) + MAX_RANGE - 1).min(i64::from(hi))).unwrap_or(hi);
        match command.action {
            PictureAction::Show { source, change } => {
                for id in lo..=hi {
                    self.show(id, source.clone(), &change);
                }
            }
            PictureAction::Move(change) => {
                for picture in self.shown.range_mut(lo..=hi).map(|(_, p)| p) {
                    move_picture(picture, &change);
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
                    picture.effects.apply(effect);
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
    /// change's duration (provisional, not confirmed).
    fn show(&mut self, id: i32, source: PictureSource, change: &PictureChange) {
        let mut picture = match self.shown.remove(&id) {
            Some(mut picture) => {
                move_picture(&mut picture, change);
                picture
            }
            None => {
                let full = change.apply_to(&PictureLook::default());
                let mut picture = Picture {
                    source: source.clone(),
                    anchor: change.anchor.unwrap_or_default(),
                    blend: change.blend.unwrap_or_default(),
                    divisions: (1, 1),
                    pattern: change.pattern.unwrap_or(1),
                    link_to_scroll: false,
                    look: PictureLook { opacity: 0, ..full },
                    effects: PictureEffects::default(),
                    motion: None,
                    erasing: false,
                };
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

    /// Advances one tick: delayed commands whose time came run, then every
    /// motion steps, and finished erases are removed.
    pub fn tick(&mut self) {
        let mut due = Vec::new();
        self.pending.retain_mut(|(remaining, command)| {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                due.push(command.clone());
                false
            } else {
                true
            }
        });
        for mut command in due {
            command.delay = 0;
            self.apply(command);
        }
        self.shown.retain(|_, picture| !picture.tick());
    }
}

/// Applies a move's settings: anchor, blend and pattern at once, the look
/// over the duration.
fn move_picture(picture: &mut Picture, change: &PictureChange) {
    if let Some(anchor) = change.anchor {
        picture.anchor = anchor;
    }
    if let Some(blend) = change.blend {
        picture.blend = blend;
    }
    if let Some(pattern) = change.pattern {
        picture.pattern = pattern;
    }
    let to = change.apply_to(&picture.target());
    picture.transition(to, change.duration);
    picture.erasing = false;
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
}
