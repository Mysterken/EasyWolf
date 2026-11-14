//! Finding the cursor of a script screen (an `EASYWolf` host prototype, not Game.exe behaviour).
//!
//! A script screen draws its selection with pictures, and a probe ([`crate::probe`]) learns which
//! picture by pressing each direction on a copy of the game and comparing the screen before and
//! after. Two kinds of cursor are told apart:
//!
//! - **A picture that moves** ([`CursorKind::Moved`]): the start menu's bar, a list's cursor. The
//!   cursor's place is where the picture stands.
//! - **A row that is set apart** ([`CursorKind::Selected`]): nothing moves, the pictures of the rows
//!   change their effects (colour ease, flash, blink), opacity, colour, pattern or order. The
//!   selected row is the *odd one out* among its siblings, the pictures of the same source kind and
//!   size, and its place is that picture's drawn rectangle.
//!
//! The screen also changes by itself (an animated status element), so one copy of the game runs with
//! no key for as long as the longest press, and every picture that differs there is left out of the
//! comparison. A picture's state is compared by its real values, never by what it shows now: a
//! picture on its way to a place counts by where it ends, and an effect counts by the state it
//! comes to rest in (a blink by being on, not by its phase).
//!
//! Reading a key that changes a value in place (a setting's text, with the selected row where it
//! was) is how [`Discovery::value_keys`] tells those keys apart; they are never pressed on the real
//! game.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use wolf_core::EventRunner;
use wolf_core::picture::{Anchor, Picture, PictureLook, PictureMetrics, PictureSource};
use wolf_core::picture_effect::PictureEffects;

use crate::pointer::Swipe;

/// What of a picture's state changed, or is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fields(u16);

impl Fields {
    /// No field.
    pub const NONE: Self = Self(0);
    /// Where the picture ends up.
    pub const POSITION: Self = Self(1);
    /// Its text, image file or kind of source.
    pub const SOURCE: Self = Self(1 << 1);
    /// Its anchor or a window's size.
    pub const SIZE: Self = Self(1 << 2);
    /// Its opacity.
    pub const OPACITY: Self = Self(1 << 3);
    /// Its color tone.
    pub const COLOR: Self = Self(1 << 4);
    /// Its zoom.
    pub const ZOOM: Self = Self(1 << 5);
    /// Its rotation angle.
    pub const ANGLE: Self = Self(1 << 6);
    /// Its animation pattern.
    pub const PATTERN: Self = Self(1 << 7);
    /// Its effects, as they rest.
    pub const EFFECTS: Self = Self(1 << 8);
    /// Its drawing order.
    pub const ORDER: Self = Self(1 << 9);
    /// The fields a selection may show itself in.
    pub const STYLE: Self = Self(
        Self::OPACITY.0
            | Self::COLOR.0
            | Self::ZOOM.0
            | Self::ANGLE.0
            | Self::PATTERN.0
            | Self::EFFECTS.0
            | Self::ORDER.0,
    );

    /// Returns whether every field of `other` is in `self`.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Returns whether `self` and `other` have a field in common.
    pub fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Returns whether no field is set.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn only(self, mask: Self) -> Self {
        Self(self.0 & mask.0)
    }
}

/// Ticks an effect is run on to find the state it rests in: longer than any ease or flash.
const REST_TICKS: u32 = 256;

/// An effect's resting state: what it draws once its eases and flashes are over. A blink has
/// no resting tint, only whether it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rest {
    blinking: bool,
    tint: [i32; 3],
    offset: (i32, i32),
    /// The auto scale's swell in thousandths of a percent point.
    zoom: (i64, i64),
}

impl Rest {
    const NEUTRAL: Self = Self {
        blinking: false,
        tint: [0; 3],
        offset: (0, 0),
        zoom: (0, 0),
    };

    #[allow(clippy::cast_possible_truncation)]
    fn of(effects: &PictureEffects) -> Self {
        if *effects == PictureEffects::default() {
            return Self::NEUTRAL;
        }
        let mut rested = *effects;
        for _ in 0..REST_TICKS {
            rested.tick();
        }
        let blinking = rested.is_blinking();
        let (zoom_x, zoom_y) = rested.zoom_delta();
        Self {
            blinking,
            tint: if blinking { [0; 3] } else { rested.tint() },
            offset: rested.offset(),
            zoom: (
                (zoom_x * 1000.0).round() as i64,
                (zoom_y * 1000.0).round() as i64,
            ),
        }
    }
}

/// A picture's state as a probe compares it.
#[derive(Debug, Clone, PartialEq)]
struct PictureState {
    /// Where its motion ends.
    look: PictureLook,
    anchor: Anchor,
    pattern: i32,
    order: i32,
    source: PictureSource,
    rest: Rest,
}

impl PictureState {
    fn of(picture: &Picture) -> Self {
        Self {
            look: picture.target(),
            anchor: picture.anchor,
            pattern: picture.pattern,
            order: picture.z_order,
            source: picture.source.clone(),
            rest: Rest::of(&picture.effects),
        }
    }

    /// What differs between `self` and `other`.
    fn differs(&self, other: &Self) -> Fields {
        let (a, b) = (&self.look, &other.look);
        let mut fields = Fields::NONE;
        let mut note = |changed: bool, field: Fields| {
            if changed {
                fields = fields.with(field);
            }
        };
        note(
            (a.x, a.y, a.free_transform) != (b.x, b.y, b.free_transform),
            Fields::POSITION,
        );
        note(
            same_kind_of_source(&self.source, &other.source).is_none(),
            Fields::SIZE,
        );
        note(
            self.source != other.source
                && same_kind_of_source(&self.source, &other.source).is_some(),
            Fields::SOURCE,
        );
        note(self.anchor != other.anchor, Fields::SIZE);
        note(a.opacity != b.opacity, Fields::OPACITY);
        note(a.color != b.color, Fields::COLOR);
        note(
            (a.zoom_width, a.zoom_height) != (b.zoom_width, b.zoom_height),
            Fields::ZOOM,
        );
        note(a.angle != b.angle, Fields::ANGLE);
        note(self.pattern != other.pattern, Fields::PATTERN);
        note(self.rest != other.rest, Fields::EFFECTS);
        note(self.order != other.order, Fields::ORDER);
        // A window that changed size is a size change, not a source change.
        if let (
            PictureSource::Window {
                width: w1,
                height: h1,
                ..
            },
            PictureSource::Window {
                width: w2,
                height: h2,
                ..
            },
        ) = (&self.source, &other.source)
            && (w1, h1) != (w2, h2)
        {
            fields = fields.with(Fields::SIZE);
        }
        fields
    }
}

/// `Some` when two sources are of the same kind (text and text, the same window file, ...);
/// the pictures' contents may still differ.
fn same_kind_of_source(a: &PictureSource, b: &PictureSource) -> Option<()> {
    (std::mem::discriminant(a) == std::mem::discriminant(b)).then_some(())
}

/// Every picture of a screen by id.
type Pictures = BTreeMap<i32, PictureState>;

fn capture(runner: &EventRunner) -> Pictures {
    runner
        .world
        .pictures
        .iter()
        .map(|(id, picture)| (id, PictureState::of(picture)))
        .collect()
}

/// A picture's size in game pixels at the end of its motion: a window's own, an image's cell or a
/// text's extent as the host measures it, times the zoom.
pub(crate) fn size_of(runner: &EventRunner, id: i32) -> Option<(i32, i32)> {
    let picture = runner.world.pictures.get(id)?;
    let look = picture.target();
    let (width, height) = match &picture.source {
        PictureSource::Window { width, height, .. } => (*width, *height),
        _ => picture.base_size(runner.world.metrics.get()? as &dyn PictureMetrics)?,
    };
    let scale = |size: i32, percent: i32| {
        i32::try_from(i64::from(size) * i64::from(percent) / 100).unwrap_or(i32::MAX)
    };
    Some((
        scale(width, look.zoom_width),
        scale(height, look.zoom_height),
    ))
}

/// A picture's rectangle in game pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// The left edge, in pixels.
    pub left: i32,
    /// The top edge, in pixels.
    pub top: i32,
    /// The right edge, in pixels.
    pub right: i32,
    /// The bottom edge, in pixels.
    pub bottom: i32,
}

impl Rect {
    pub(crate) fn of(look: &PictureLook, anchor: Anchor, (width, height): (i32, i32)) -> Self {
        let (dx, dy) = anchor.top_left_offset(width, height);
        let left = look.x.saturating_add(dx);
        let top = look.y.saturating_add(dy);
        Self {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        }
    }

    /// Whether `(x, y)` is strictly inside.
    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        self.left < x && x < self.right && self.top < y && y < self.bottom
    }

    /// The middle of the rectangle.
    pub fn middle(&self) -> (i32, i32) {
        (
            self.left.saturating_add((self.right - self.left) / 2),
            self.top.saturating_add((self.bottom - self.top) / 2),
        )
    }

    /// How far the middle is from `(x, y)`, in pixels along both axes.
    pub fn distance_to(&self, (x, y): (i32, i32)) -> i64 {
        let (middle_x, middle_y) = self.middle();
        (i64::from(middle_x) - i64::from(x)).abs() + (i64::from(middle_y) - i64::from(y)).abs()
    }
}

/// Where a picture is drawn: its look where the motion ends and the offset of the effects at rest.
fn drawn_rect(runner: &EventRunner, id: i32) -> Option<Rect> {
    let picture = runner.world.pictures.get(id)?;
    let size = size_of(runner, id)?;
    let mut look = picture.target();
    let (dx, dy) = Rest::of(&picture.effects).offset;
    look.x = look.x.saturating_add(dx);
    look.y = look.y.saturating_add(dy);
    Some(Rect::of(&look, picture.anchor, size))
}

/// A cursor position: the picture that marks it and where that picture stands. The picture of a
/// moving cursor is the same everywhere, its place changes; a selected row is a picture of its
/// own, which stands still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProbeCursor {
    /// The picture number that marks the cursor.
    pub picture: i32,
    /// The picture's position (where its motion ends).
    pub at: (i32, i32),
}

/// A cursor position and the rectangle that is its hit area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seat {
    /// The cursor position.
    pub cursor: ProbeCursor,
    /// The hit area of the position.
    pub rect: Rect,
}

/// What of a picture a sibling comparison reads, the fields a selection changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Style {
    opacity: Option<i32>,
    color: Option<[i32; 3]>,
    zoom: Option<(i32, i32)>,
    angle: Option<i32>,
    pattern: Option<i32>,
    order: Option<i32>,
    rest: Option<Rest>,
}

impl Style {
    fn of(picture: &Picture, fields: Fields) -> Self {
        let look = picture.target();
        let pick = |field: Fields| fields.contains(field);
        Self {
            opacity: pick(Fields::OPACITY).then_some(look.opacity),
            color: pick(Fields::COLOR).then_some(look.color),
            zoom: pick(Fields::ZOOM).then_some((look.zoom_width, look.zoom_height)),
            angle: pick(Fields::ANGLE).then_some(look.angle),
            pattern: pick(Fields::PATTERN).then_some(picture.pattern),
            order: pick(Fields::ORDER).then_some(picture.z_order),
            rest: pick(Fields::EFFECTS).then(|| Rest::of(&picture.effects)),
        }
    }

    fn blinking(&self) -> bool {
        self.rest.is_some_and(|rest| rest.blinking)
    }
}

/// Which of a group of siblings is set apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Odd {
    /// All alike, or none left to compare.
    Nobody,
    One(i32),
    /// Several styles, none of them held by a lone picture.
    Unclear,
}

/// The sibling that differs from the rest: the only one of its style when the rest share another.
/// Of two siblings the one that blinks. The ids are in the picture list's order.
fn odd_one_out(siblings: &[(i32, Style)]) -> Odd {
    let mut classes: Vec<(Style, Vec<i32>)> = Vec::new();
    for &(id, style) in siblings {
        match classes.iter_mut().find(|(known, _)| *known == style) {
            Some((_, ids)) => ids.push(id),
            None => classes.push((style, vec![id])),
        }
    }
    match classes.as_slice() {
        [] | [_] => Odd::Nobody,
        [(a, left), (b, right)] => match (left.as_slice(), right.as_slice()) {
            // Two siblings, one blinking: the blinking one is the highlight.
            ([one], [other]) => match (a.blinking(), b.blinking()) {
                (true, false) => Odd::One(*one),
                (false, true) => Odd::One(*other),
                _ => Odd::Unclear,
            },
            ([one], _) => Odd::One(*one),
            (_, [one]) => Odd::One(*one),
            _ => Odd::Unclear,
        },
        _ => Odd::Unclear,
    }
}

/// How a group of siblings is told: pictures of one source kind that are the same size (a window's
/// own, a file's name; text pictures are all of one group, their extent follows their text).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GroupKey {
    Window(i32, i32),
    File(String),
    Text,
}

impl GroupKey {
    fn of(source: &PictureSource) -> Self {
        match source {
            PictureSource::Window { width, height, .. } => Self::Window(*width, *height),
            PictureSource::File(file) => Self::File(file.clone()),
            PictureSource::Text(_) => Self::Text,
        }
    }
}

/// Which kind of cursor a screen has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorKind {
    /// One picture moves with the keys; its place is the cursor's.
    Moved {
        /// The picture number of the cursor.
        picture: i32,
    },
    /// One of these sibling pictures is set apart from the rest in the `style` fields.
    Selected {
        /// The picture numbers of the siblings.
        members: Vec<i32>,
        /// The fields the selection shows itself in.
        style: Fields,
    },
}

/// Reads the cursor of a screen of the kind `discover` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorReader {
    kind: CursorKind,
}

impl CursorReader {
    /// Returns the kind of cursor the screen has.
    pub fn kind(&self) -> &CursorKind {
        &self.kind
    }

    /// The cursor position `runner`'s screen shows and its hit area; `None` when the cursor is
    /// gone, cannot be measured or cannot be told.
    pub fn read(&self, runner: &EventRunner) -> Option<Seat> {
        let (picture, at) = match &self.kind {
            CursorKind::Moved { picture } => {
                let look = runner.world.pictures.get(*picture)?.target();
                (*picture, (look.x, look.y))
            }
            CursorKind::Selected { members, style } => {
                let siblings: Vec<(i32, Style)> = members
                    .iter()
                    .filter_map(|&id| {
                        let picture = runner.world.pictures.get(id)?;
                        Some((id, Style::of(picture, *style)))
                    })
                    .collect();
                let Odd::One(id) = odd_one_out(&siblings) else {
                    return None;
                };
                let look = runner.world.pictures.get(id)?.target();
                (id, (look.x, look.y))
            }
        };
        Some(Seat {
            cursor: ProbeCursor { picture, at },
            rect: drawn_rect(runner, picture)?,
        })
    }
}

/// Why no cursor was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoCursor {
    /// No key changed anything that is not changing anyway.
    Nothing,
    /// Pictures changed their look with a key, but no row stands out among its siblings.
    NoneSetApart,
    /// Left or Right changes a text in place and no cursor can be followed: a settings-style
    /// screen, left alone.
    ValueScreen,
    /// No key changed any picture that is not changing anyway, and every key was tried: there is
    /// nothing to select.
    NothingToChoose,
    /// More than one picture, or more than one kind of cursor, qualifies.
    Ambiguous {
        /// How many pictures or kinds qualify.
        candidates: usize,
    },
    /// The cursor's size cannot be measured (no metrics or an image that does not load).
    Unmeasured,
}

impl fmt::Display for NoCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("nothing but the screen's own animation changed"),
            Self::NoneSetApart => {
                f.write_str("pictures changed their look but no row stands out among its siblings")
            }
            Self::ValueScreen => f.write_str("Left / Right change a value in place (unsupported)"),
            Self::NothingToChoose => f.write_str("no key changes anything"),
            Self::Ambiguous { candidates } => {
                write!(f, "{candidates} candidates for the cursor")
            }
            Self::Unmeasured => f.write_str("the cursor picture cannot be measured"),
        }
    }
}

/// What the first presses of a screen told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub reader: CursorReader,
    /// The keys that changed a value in place (the cursor stayed, something else changed): never
    /// pressed on the real game and not explored.
    pub value_keys: Vec<Swipe>,
}

/// How many pictures each key changed, for a report: the screens that redraw everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changed {
    /// The most pictures one key changed (the screen's own animation left out).
    pub most: usize,
    /// Pictures that changed with no key.
    pub animated: usize,
}

/// One key pressed on a clone of the start: its settled screen.
pub struct Outcome<'a> {
    pub key: Swipe,
    pub runner: &'a EventRunner,
}

/// What one key did to the screen, with the screen's own animation left out.
struct KeyChange<'a> {
    key: Swipe,
    runner: &'a EventRunner,
    after: Pictures,
    /// The pictures that differ from the start, and in what.
    changes: BTreeMap<i32, Fields>,
    /// A picture appeared or went.
    reshaped: bool,
}

/// Finds the cursor of the screen `start` shows from what each key did to it, with `baseline` the
/// same screen left alone for as long as the longest press.
pub fn discover(
    start: &EventRunner,
    baseline: &EventRunner,
    outcomes: &[Outcome<'_>],
) -> (Result<Discovery, NoCursor>, Changed) {
    let before = capture(start);
    let alone = capture(baseline);
    let animated: BTreeSet<i32> = before
        .keys()
        .chain(alone.keys())
        .copied()
        .filter(|id| match (before.get(id), alone.get(id)) {
            (Some(a), Some(b)) => !a.differs(b).is_empty(),
            _ => true,
        })
        .collect();

    let keyed: Vec<KeyChange<'_>> = outcomes
        .iter()
        .map(|outcome| {
            let after = capture(outcome.runner);
            let changes = before
                .iter()
                .filter(|(id, _)| !animated.contains(id))
                .filter_map(|(id, old)| {
                    let fields = old.differs(after.get(id)?);
                    (!fields.is_empty()).then_some((*id, fields))
                })
                .collect();
            let reshaped = before.keys().chain(after.keys()).any(|id| {
                !animated.contains(id) && before.contains_key(id) != after.contains_key(id)
            });
            KeyChange {
                key: outcome.key,
                runner: outcome.runner,
                after,
                changes,
                reshaped,
            }
        })
        .collect();
    let changed = Changed {
        most: keyed.iter().map(|k| k.changes.len()).max().unwrap_or(0),
        animated: animated.len(),
    };
    (find_reader(start, &before, &animated, &keyed), changed)
}

fn find_reader(
    start: &EventRunner,
    before: &Pictures,
    animated: &BTreeSet<i32>,
    keyed: &[KeyChange<'_>],
) -> Result<Discovery, NoCursor> {
    let mover = pick_mover(before, keyed)?;
    let selected = pick_selected(start, before, animated, keyed)?;
    let kind = match (mover, selected) {
        (Some(picture), None) => CursorKind::Moved { picture },
        (None, Some((members, style))) => CursorKind::Selected { members, style },
        (Some(_), Some(_)) => return Err(NoCursor::Ambiguous { candidates: 2 }),
        (None, None) => {
            // Every key tried, and not one changed a picture or reshaped the screen.
            if keyed.len() == 4 && keyed.iter().all(|k| k.changes.is_empty() && !k.reshaped) {
                return Err(NoCursor::NothingToChoose);
            }
            // A horizontal key that only changes texts is a value being set.
            let sets_a_value = keyed.iter().any(|k| {
                matches!(k.key, Swipe::Left | Swipe::Right)
                    && !k.changes.is_empty()
                    && k.changes.values().all(|f| *f == Fields::SOURCE)
            });
            if sets_a_value {
                return Err(NoCursor::ValueScreen);
            }
            let styled = keyed
                .iter()
                .any(|k| k.changes.values().any(|f| f.intersects(Fields::STYLE)));
            return Err(if styled {
                NoCursor::NoneSetApart
            } else {
                NoCursor::Nothing
            });
        }
    };
    let reader = CursorReader { kind };
    let here = reader.read(start).ok_or(NoCursor::Unmeasured)?;
    let value_keys = keyed
        .iter()
        .filter(|k| {
            matches!(k.key, Swipe::Left | Swipe::Right)
                && reader
                    .read(k.runner)
                    .is_some_and(|seat| seat.cursor == here.cursor)
                && (!k.changes.is_empty() || k.reshaped)
        })
        .map(|k| k.key)
        .collect();
    Ok(Discovery { reader, value_keys })
}

/// Whether a picture's moves are a cursor's: each key moves it along its own axis, and only along
/// it. The side is not tested: a list that wraps round sends the cursor the long way. (A grid that
/// wraps from one column to the other breaks the rule too, so it only tells apart several movers.)
fn moves_like_a_cursor(moves: &[KeyMove]) -> bool {
    moves.iter().all(|&(key, (dx, dy))| match key {
        Swipe::Up | Swipe::Down => dx == 0 && dy != 0,
        Swipe::Left | Swipe::Right => dy == 0 && dx != 0,
    })
}

/// A key and how far a picture moved with it.
type KeyMove = (Swipe, (i32, i32));

/// The picture that moved with its size kept: of one, that is the cursor, however it wraps round;
/// of several, the ones that move along the key's own axis.
fn pick_mover(before: &Pictures, keyed: &[KeyChange<'_>]) -> Result<Option<i32>, NoCursor> {
    let mut moved: BTreeMap<i32, Vec<KeyMove>> = BTreeMap::new();
    for k in keyed {
        for (id, fields) in &k.changes {
            if fields.contains(Fields::POSITION)
                && !fields.intersects(Fields::SIZE.with(Fields::ZOOM))
            {
                let (old, new) = (&before[id].look, &k.after[id].look);
                moved
                    .entry(*id)
                    .or_default()
                    .push((k.key, (new.x - old.x, new.y - old.y)));
            }
        }
    }
    let movers: Vec<i32> = moved.keys().copied().collect();
    let candidates = match movers.as_slice() {
        [_] => movers,
        _ => movers
            .into_iter()
            .filter(|id| moves_like_a_cursor(&moved[id]))
            .collect(),
    };
    match candidates.as_slice() {
        [] if moved.is_empty() => Ok(None),
        [] => Err(NoCursor::Ambiguous {
            candidates: moved.len(),
        }),
        [id] => Ok(Some(*id)),
        many => Err(NoCursor::Ambiguous {
            candidates: many.len(),
        }),
    }
}

/// The group of sibling pictures one of which a key sets apart, with the style fields it shows
/// itself in: a group in which the odd one out is a different picture after some key than at the
/// start. `None` when no group does; more than one is ambiguous.
fn pick_selected(
    start: &EventRunner,
    before: &Pictures,
    animated: &BTreeSet<i32>,
    keyed: &[KeyChange<'_>],
) -> Result<Option<(Vec<i32>, Fields)>, NoCursor> {
    // The groups holding a picture that a key changed in style.
    let mut groups: BTreeMap<GroupKey, Fields> = BTreeMap::new();
    for k in keyed {
        for (id, fields) in &k.changes {
            let style = fields.only(Fields::STYLE);
            if !style.is_empty() && !fields.contains(Fields::POSITION) {
                let group = GroupKey::of(&before[id].source);
                let known = groups.entry(group).or_default();
                *known = known.with(style);
            }
        }
    }
    let mut plausible = Vec::new();
    for (group, style) in groups {
        let members: Vec<i32> = before
            .iter()
            .filter(|(id, state)| !animated.contains(id) && GroupKey::of(&state.source) == group)
            .map(|(id, _)| *id)
            .collect();
        if members.len() < 2 {
            continue;
        }
        let odd_in = |runner: &EventRunner| {
            let siblings: Vec<(i32, Style)> = members
                .iter()
                .filter_map(|&id| Some((id, Style::of(runner.world.pictures.get(id)?, style))))
                .collect();
            odd_one_out(&siblings)
        };
        let Odd::One(here) = odd_in(start) else {
            continue;
        };
        if keyed
            .iter()
            .any(|k| matches!(odd_in(k.runner), Odd::One(there) if there != here))
        {
            plausible.push((members, style));
        }
    }
    match plausible.len() {
        0 => Ok(None),
        1 => Ok(plausible.pop()),
        candidates => Err(NoCursor::Ambiguous { candidates }),
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use wolf_core::picture_effect::PictureEffect;

    use super::*;

    /// The style of a sibling that differs from a plain one by its opacity.
    fn opacity(value: i32) -> Style {
        Style {
            opacity: Some(value),
            color: None,
            zoom: None,
            angle: None,
            pattern: None,
            order: None,
            rest: None,
        }
    }

    fn blinking() -> Style {
        Style {
            rest: Some(Rest {
                blinking: true,
                ..Rest::NEUTRAL
            }),
            ..opacity(255)
        }
    }

    #[test]
    fn the_odd_one_out_is_the_lone_picture_of_a_style_among_siblings_that_share_another() {
        let rows = [(1, opacity(128)), (2, opacity(255)), (3, opacity(255))];
        assert_eq!(odd_one_out(&rows), Odd::One(1));
        let rows = [(1, opacity(255)), (2, opacity(255)), (3, opacity(128))];
        assert_eq!(odd_one_out(&rows), Odd::One(3));
    }

    #[test]
    fn siblings_alike_or_alone_have_nobody_set_apart() {
        assert_eq!(odd_one_out(&[]), Odd::Nobody);
        assert_eq!(odd_one_out(&[(1, opacity(255))]), Odd::Nobody);
        let rows = [(1, opacity(255)), (2, opacity(255))];
        assert_eq!(odd_one_out(&rows), Odd::Nobody);
    }

    #[test]
    fn three_looks_or_two_and_two_leave_nobody_clear() {
        let rows = [(1, opacity(0)), (2, opacity(128)), (3, opacity(255))];
        assert_eq!(odd_one_out(&rows), Odd::Unclear);
        let rows = [
            (1, opacity(128)),
            (2, opacity(128)),
            (3, opacity(255)),
            (4, opacity(255)),
        ];
        assert_eq!(odd_one_out(&rows), Odd::Unclear);
    }

    #[test]
    fn of_two_siblings_the_one_that_blinks_is_the_highlight() {
        assert_eq!(
            odd_one_out(&[(1, opacity(255)), (2, blinking())]),
            Odd::One(2)
        );
        assert_eq!(
            odd_one_out(&[(1, blinking()), (2, opacity(255))]),
            Odd::One(1)
        );
        // Neither, or both: the two cannot be told apart.
        assert_eq!(
            odd_one_out(&[(1, opacity(255)), (2, opacity(128))]),
            Odd::Unclear
        );
    }

    fn effects(effect: PictureEffect) -> PictureEffects {
        let mut effects = PictureEffects::default();
        effects.apply(effect);
        effects
    }

    #[test]
    fn effects_that_end_are_compared_at_rest_so_their_phase_is_ignored() {
        let shake = PictureEffect::Shake {
            x: 5,
            y: 5,
            times: 4,
            half_period: 2,
        };
        let early = effects(shake);
        let mut late = early;
        for _ in 0..3 {
            late.tick();
        }
        assert_ne!(early, late, "the two are at different phases");
        assert_eq!(Rest::of(&early), Rest::of(&late));
    }

    #[test]
    fn an_endless_shake_has_no_rest_which_is_what_the_idle_baseline_is_for() {
        let endless = PictureEffect::Shake {
            x: 5,
            y: 5,
            times: 100_000,
            half_period: 6,
        };
        let early = effects(endless);
        let mut late = early;
        for _ in 0..7 {
            late.tick();
        }
        assert_ne!(Rest::of(&early), Rest::of(&late));
    }

    #[test]
    fn a_blink_counts_as_blinking_whatever_its_tint_at_the_moment() {
        let blink = PictureEffect::Blink {
            color: [200, 0, 0],
            interval: 10,
            auto_flash: true,
        };
        let early = effects(blink);
        let mut later = early;
        for _ in 0..4 {
            later.tick();
        }
        let (early, later) = (Rest::of(&early), Rest::of(&later));
        assert!(early.blinking);
        assert_eq!(early, later);
        assert_eq!(early.tint, [0; 3]);
    }

    #[test]
    fn a_shift_moves_the_rest_offset_and_no_effects_is_neutral() {
        assert_eq!(Rest::of(&PictureEffects::default()), Rest::NEUTRAL);
        let shifted = effects(PictureEffect::Shift {
            x: 12,
            y: -3,
            duration: 5,
        });
        assert_eq!(Rest::of(&shifted).offset, (12, -3));
    }

    #[test]
    fn a_rectangle_holds_the_points_strictly_inside_it() {
        let rect = Rect {
            left: 10,
            top: 20,
            right: 50,
            bottom: 40,
        };
        assert!(rect.contains((30, 30)));
        assert!(rect.contains((11, 21)));
        assert!(!rect.contains((10, 30)), "the left edge");
        assert!(!rect.contains((50, 30)), "the right edge");
        assert!(!rect.contains((30, 20)) && !rect.contains((30, 40)));
        assert_eq!(rect.middle(), (30, 30));
        assert_eq!(rect.distance_to((30, 30)), 0);
        assert_eq!(rect.distance_to((0, 0)), 60);
    }
}
