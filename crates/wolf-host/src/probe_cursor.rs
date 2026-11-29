//! Finding the cursor of a script screen (an `EASYWolf` host prototype, not Game.exe behaviour).
//!
//! A script screen draws its selection with pictures, and a probe ([`crate::probe`]) learns which
//! picture by pressing each direction on a copy of the game and comparing the screen before and
//! after. Two kinds of cursor are told apart:
//!
//! - **A picture that moves** ([`CursorKind::Moved`]): the start menu's bar, a list's cursor. The
//!   cursor's place is where the picture stands. It wins over rows that change their style along
//!   with it. A small one (an arrow beside a label) also takes in the label on its row as its hit
//!   area.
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

use std::cmp::Ordering;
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

    fn prominence(&self) -> Prominence {
        (
            self.opacity,
            // A negative zoom mirrors the picture: it covers as much.
            self.zoom
                .map(|(w, h)| u64::from(w.unsigned_abs()) * u64::from(h.unsigned_abs())),
            self.color
                .map(|color| color.into_iter().map(i64::from).sum()),
            self.order,
        )
    }
}

/// How much a style stands out as the highlighted one, the greater the more; the signals in the
/// order they decide: opacity, zoomed area, brightness of the colour tone, drawing order.
type Prominence = (Option<i32>, Option<u64>, Option<i64>, Option<i32>);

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
/// Of two siblings the one that blinks; when neither does, the more prominent one
/// ([`Prominence`]). The ids are in the picture list's order.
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
            // Two siblings, one blinking: the blinking one is the highlight. With no blink the
            // one drawn more strongly is.
            ([one], [other]) => match (a.blinking(), b.blinking()) {
                (true, false) => Odd::One(*one),
                (false, true) => Odd::One(*other),
                (true, true) => Odd::Unclear,
                (false, false) => match a.prominence().cmp(&b.prominence()) {
                    Ordering::Greater => Odd::One(*one),
                    Ordering::Less => Odd::One(*other),
                    Ordering::Equal => Odd::Unclear,
                },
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
        let mut rect = drawn_rect(runner, picture)?;
        if matches!(self.kind, CursorKind::Moved { .. }) {
            rect = with_row_label(runner, picture, rect);
        }
        Some(Seat {
            cursor: ProbeCursor { picture, at },
            rect,
        })
    }
}

/// The widest and tallest a moving cursor is, in game pixels, to be a mark beside its row's label
/// (an arrow) and not the row itself.
const SMALL_CURSOR_MAX: i32 = 48;
/// The most empty space between a small cursor and the label it marks.
const ROW_LABEL_MAX_GAP: i32 = 32;
/// A label may be twice as tall as its cursor, and this tall beside a smaller one.
const ROW_LABEL_MIN_HEIGHT_LIMIT: i32 = 24;

/// `cursor`, the rectangle of the moving cursor `picture`, widened over the label of its row when
/// the cursor is small: the text, else a narrow image or window, that starts at the cursor's right
/// and shares its row, the nearest one. A label shares the row when each of the two holds the
/// other's middle height. One tall enough to cover further rows (a backdrop, a block of several
/// lines) is never taken.
fn with_row_label(runner: &EventRunner, picture: i32, cursor: Rect) -> Rect {
    let (width, height) = (
        cursor.right.saturating_sub(cursor.left),
        cursor.bottom.saturating_sub(cursor.top),
    );
    if width > SMALL_CURSOR_MAX || height > SMALL_CURSOR_MAX {
        return cursor;
    }
    let (screen_width, screen_height) = runner.world.variables.screen_size();
    let tallest = height
        .saturating_mul(2)
        .max(ROW_LABEL_MIN_HEIGHT_LIMIT)
        .min(screen_height / 4);
    let (middle_x, middle_y) = cursor.middle();
    let label = runner
        .world
        .pictures
        .iter()
        .filter_map(|(id, other)| {
            let look = other.target();
            // The anchor point is inside the box, so a label of the row has it this near: the
            // cheap test comes before the measuring.
            if id == picture
                || look.opacity <= 0
                || look.y.abs_diff(middle_y) > tallest.unsigned_abs()
            {
                return None;
            }
            let is_text = match &other.source {
                PictureSource::Text(text) => {
                    let lines = text
                        .lines
                        .iter()
                        .filter(|line| !line.text.trim().is_empty());
                    if lines.count() != 1 {
                        return None;
                    }
                    true
                }
                PictureSource::File(_) | PictureSource::Window { .. } => false,
            };
            let rect = drawn_rect(runner, id)?;
            let wide = rect.right.saturating_sub(rect.left);
            let tall = rect.bottom.saturating_sub(rect.top);
            let sized =
                wide > 0 && tall > 0 && tall <= tallest && (is_text || wide <= screen_width / 2);
            let beside = rect.left >= middle_x
                && rect.right > cursor.right
                && rect.left <= cursor.right.saturating_add(ROW_LABEL_MAX_GAP);
            let (_, label_middle) = rect.middle();
            let on_the_row = cursor.top < label_middle
                && label_middle < cursor.bottom
                && rect.top < middle_y
                && middle_y < rect.bottom;
            (sized && beside && on_the_row).then_some(((!is_text, rect.left, id), rect))
        })
        .min_by_key(|(rank, _)| *rank);
    label.map_or(cursor, |(_, label)| Rect {
        left: cursor.left,
        top: cursor.top.min(label.top),
        right: label.right,
        bottom: cursor.bottom.max(label.bottom),
    })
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
    // A picture that moves is the cursor, whatever rows change their style along with it (a bar
    // that moves while the row under it lights up), so rows are looked at only without one.
    let kind = match pick_mover(before, keyed)? {
        Some(picture) => CursorKind::Moved { picture },
        None => match pick_selected(start, before, animated, keyed)? {
            Some((members, style)) => CursorKind::Selected { members, style },
            None => return Err(why_no_cursor(keyed)),
        },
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

/// What the keys of a screen with no cursor did.
fn why_no_cursor(keyed: &[KeyChange<'_>]) -> NoCursor {
    // Every key tried, and not one changed a picture or reshaped the screen.
    if keyed.len() == 4 && keyed.iter().all(|k| k.changes.is_empty() && !k.reshaped) {
        return NoCursor::NothingToChoose;
    }
    // A horizontal key that only changes texts is a value being set.
    let sets_a_value = keyed.iter().any(|k| {
        matches!(k.key, Swipe::Left | Swipe::Right)
            && !k.changes.is_empty()
            && k.changes.values().all(|f| *f == Fields::SOURCE)
    });
    if sets_a_value {
        return NoCursor::ValueScreen;
    }
    let styled = keyed
        .iter()
        .any(|k| k.changes.values().any(|f| f.intersects(Fields::STYLE)));
    if styled {
        NoCursor::NoneSetApart
    } else {
        NoCursor::Nothing
    }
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
/// of several, the ones that move along the key's own axis. When that still does not name one, the
/// movers whose text or image a key changed too are left out: a preview or a description that
/// follows the cursor.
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
    match movers.as_slice() {
        [] => return Ok(None),
        [id] => return Ok(Some(*id)),
        _ => {}
    }
    let along: Vec<i32> = movers
        .iter()
        .copied()
        .filter(|id| moves_like_a_cursor(&moved[id]))
        .collect();
    if let [id] = along.as_slice() {
        return Ok(Some(*id));
    }
    let keeps_its_source = |id: &i32| {
        !keyed.iter().any(|k| {
            k.changes
                .get(id)
                .is_some_and(|fields| fields.contains(Fields::SOURCE))
        })
    };
    // First of all the movers (a lone one may wrap round), then of those along the axis.
    for among in [&movers, &along] {
        let mut kept = among.iter().copied().filter(keeps_its_source);
        if let (Some(id), None) = (kept.next(), kept.next()) {
            return Ok(Some(id));
        }
    }
    Err(NoCursor::Ambiguous {
        candidates: if along.is_empty() {
            movers.len()
        } else {
            along.len()
        },
    })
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
    use std::rc::Rc;

    use pretty_assertions::assert_eq;
    use wolf_core::picture::{Metrics, PictureAction, PictureChange, PictureCommand};
    use wolf_core::picture_effect::PictureEffect;
    use wolf_core::text_codes::{Align, ExpandedText, TextLine};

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
        // The blink counts before anything it is drawn with.
        let faint = Style {
            opacity: Some(64),
            ..blinking()
        };
        assert_eq!(odd_one_out(&[(1, opacity(255)), (2, faint)]), Odd::One(2));
        // Both: the two cannot be told apart.
        assert_eq!(odd_one_out(&[(1, blinking()), (2, faint)]), Odd::Unclear);
    }

    #[test]
    fn of_two_steady_siblings_the_one_drawn_more_strongly_is_the_highlight() {
        let plain = Style {
            opacity: Some(200),
            color: Some([100; 3]),
            zoom: Some((100, 100)),
            angle: Some(0),
            pattern: Some(1),
            order: Some(0),
            rest: None,
        };
        // Each pair: the one that stands out, then the one it beats. The earlier signal wins
        // over every later one.
        let pairs = [
            (
                Style {
                    opacity: Some(255),
                    zoom: Some((50, 50)),
                    color: Some([0; 3]),
                    order: Some(-1),
                    ..plain
                },
                plain,
            ),
            (
                Style {
                    zoom: Some((120, 90)),
                    color: Some([0; 3]),
                    order: Some(-1),
                    ..plain
                },
                plain,
            ),
            // A mirrored picture is as large as the same one the right way round.
            (
                Style {
                    zoom: Some((-120, 120)),
                    ..plain
                },
                plain,
            ),
            (
                Style {
                    color: Some([100, 101, 100]),
                    order: Some(-1),
                    ..plain
                },
                plain,
            ),
            (
                Style {
                    order: Some(1),
                    ..plain
                },
                plain,
            ),
        ];
        for (strong, weak) in pairs {
            assert_eq!(
                odd_one_out(&[(1, strong), (2, weak)]),
                Odd::One(1),
                "{strong:?}"
            );
            assert_eq!(
                odd_one_out(&[(1, weak), (2, strong)]),
                Odd::One(2),
                "{strong:?}"
            );
        }
        // A difference none of the signals reads says nothing.
        let turned = Style {
            angle: Some(900),
            pattern: Some(2),
            ..plain
        };
        assert_eq!(odd_one_out(&[(1, plain), (2, turned)]), Odd::Unclear);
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

    /// 8 pixels a character and 12 a line; every image is 16 x 16.
    struct FixedMetrics;

    impl PictureMetrics for FixedMetrics {
        fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
            Some((16, 16))
        }

        fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
            let widest = text.lines.iter().map(|line| line.text.len()).max();
            let width = u32::try_from(widest.unwrap_or(0)).unwrap() * 8;
            (width, u32::try_from(text.lines.len()).unwrap() * 12)
        }
    }

    fn window(width: i32, height: i32) -> PictureSource {
        PictureSource::Window {
            file: "SystemFile/WindowBase.png".to_owned(),
            width,
            height,
        }
    }

    fn text(content: &str) -> PictureSource {
        PictureSource::Text(ExpandedText {
            lines: content
                .split('\n')
                .map(|line| TextLine::plain(line, Align::Left))
                .collect(),
            ruby_size: 0,
        })
    }

    fn apply(runner: &mut EventRunner, id: i32, action: PictureAction) {
        runner.world.pictures.apply(PictureCommand {
            ids: (id, id),
            delay: 0,
            action,
        });
    }

    fn show(runner: &mut EventRunner, id: i32, source: PictureSource, (x, y): (i32, i32)) {
        let change = PictureChange {
            x: Some(x),
            y: Some(y),
            ..PictureChange::default()
        };
        apply(runner, id, PictureAction::Show { source, change });
    }

    fn change(runner: &mut EventRunner, id: i32, change: PictureChange) {
        apply(runner, id, PictureAction::Move(change));
    }

    fn move_to_y(runner: &mut EventRunner, id: i32, y: i32) {
        change(
            runner,
            id,
            PictureChange {
                y: Some(y),
                ..PictureChange::default()
            },
        );
    }

    fn fade_to(runner: &mut EventRunner, id: i32, value: i32) {
        change(
            runner,
            id,
            PictureChange {
                opacity: Some(value),
                ..PictureChange::default()
            },
        );
    }

    fn screen(pictures: &[(i32, PictureSource, (i32, i32))]) -> EventRunner {
        let mut runner = EventRunner::new();
        runner.world.metrics = Metrics::new(Rc::new(FixedMetrics));
        for (id, source, at) in pictures {
            show(&mut runner, *id, source.clone(), *at);
        }
        runner
    }

    /// What discovery makes of `start` when Down leads to `down` and the other keys do nothing.
    fn found(start: &EventRunner, down: &EventRunner) -> Result<CursorKind, NoCursor> {
        let outcomes = [
            (Swipe::Up, start),
            (Swipe::Down, down),
            (Swipe::Left, start),
            (Swipe::Right, start),
        ]
        .map(|(key, runner)| Outcome { key, runner });
        discover(start, start, &outcomes)
            .0
            .map(|discovery| discovery.reader.kind)
    }

    #[test]
    fn a_picture_that_moves_is_the_cursor_though_the_rows_change_their_style_too() {
        let mut start = screen(&[
            (1, window(70, 12), (40, 10)),
            (10, text("Items"), (40, 10)),
            (11, text("Save"), (40, 22)),
            (12, text("Quit"), (40, 34)),
        ]);
        fade_to(&mut start, 11, 128);
        fade_to(&mut start, 12, 128);
        let mut down = start.clone();
        move_to_y(&mut down, 1, 22);
        fade_to(&mut down, 10, 128);
        fade_to(&mut down, 11, 255);
        assert_eq!(found(&start, &down), Ok(CursorKind::Moved { picture: 1 }));
    }

    #[test]
    fn a_mover_whose_text_changes_too_is_a_preview_and_not_the_cursor() {
        let start = screen(&[
            (1, window(70, 12), (40, 10)),
            (2, text("A potion"), (150, 10)),
        ]);
        let mut down = start.clone();
        move_to_y(&mut down, 1, 22);
        show(&mut down, 2, text("An ether"), (150, 22));
        assert_eq!(found(&start, &down), Ok(CursorKind::Moved { picture: 1 }));
        // The preview slides along the key's axis and the cursor does not (a grid wrapping to
        // its next column): the text still gives the preview away.
        let mut wrapped = start.clone();
        change(
            &mut wrapped,
            1,
            PictureChange {
                x: Some(120),
                y: Some(22),
                ..PictureChange::default()
            },
        );
        show(&mut wrapped, 2, text("An ether"), (170, 22));
        assert_eq!(
            found(&start, &wrapped),
            Ok(CursorKind::Moved { picture: 1 })
        );
    }

    #[test]
    fn movers_that_no_text_tells_apart_stay_ambiguous() {
        let ambiguous = Err(NoCursor::Ambiguous { candidates: 2 });
        // Neither changes its source.
        let start = screen(&[
            (1, window(70, 12), (40, 10)),
            (2, window(30, 30), (150, 10)),
        ]);
        let mut down = start.clone();
        move_to_y(&mut down, 1, 22);
        move_to_y(&mut down, 2, 22);
        assert_eq!(found(&start, &down), ambiguous);
        // Both do.
        let start = screen(&[(1, text("one"), (40, 10)), (2, text("two"), (150, 10))]);
        let mut down = start.clone();
        show(&mut down, 1, text("uno"), (40, 22));
        show(&mut down, 2, text("dos"), (150, 22));
        assert_eq!(found(&start, &down), ambiguous);
    }

    #[test]
    fn a_lone_mover_is_the_cursor_even_when_its_text_changes() {
        let start = screen(&[(1, text("> one"), (40, 10))]);
        let mut down = start.clone();
        show(&mut down, 1, text("> two"), (40, 22));
        assert_eq!(found(&start, &down), Ok(CursorKind::Moved { picture: 1 }));
    }

    #[test]
    fn a_two_item_menu_dimmed_without_a_blink_has_a_cursor() {
        let mut start = screen(&[(10, text("Yes"), (40, 10)), (11, text("No"), (40, 22))]);
        fade_to(&mut start, 11, 100);
        let mut down = start.clone();
        fade_to(&mut down, 10, 100);
        fade_to(&mut down, 11, 255);
        assert_eq!(
            found(&start, &down),
            Ok(CursorKind::Selected {
                members: vec![10, 11],
                style: Fields::OPACITY
            })
        );
        let reader = CursorReader {
            kind: found(&start, &down).unwrap(),
        };
        assert_eq!(reader.read(&start).unwrap().cursor.picture, 10);
        assert_eq!(reader.read(&down).unwrap().cursor.picture, 11);
    }

    /// The hit area of a moving cursor, picture 1 of `pictures`.
    fn hit_area(pictures: &[(i32, PictureSource, (i32, i32))]) -> Rect {
        let reader = CursorReader {
            kind: CursorKind::Moved { picture: 1 },
        };
        reader.read(&screen(pictures)).expect("a seat").rect
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// A 12 x 12 arrow beside the second of three rows.
    fn arrow() -> (i32, PictureSource, (i32, i32)) {
        (1, window(12, 12), (20, 100))
    }

    #[test]
    fn a_small_cursor_takes_in_the_label_of_its_row_and_no_other_row() {
        let rows = [
            arrow(),
            (10, text("Items"), (36, 86)),
            (11, text("Equipment"), (36, 101)),
            (12, text("Save"), (36, 114)),
        ];
        assert_eq!(hit_area(&rows), rect(20, 100, 108, 113));
        // A label on a window plate or an image works the same way.
        for source in [window(60, 14), PictureSource::File("label.png".to_owned())] {
            let wide = match source {
                PictureSource::Window { width, .. } => width,
                _ => 16,
            };
            let area = hit_area(&[arrow(), (10, source, (34, 99))]);
            assert_eq!((area.left, area.right), (20, 34 + wide));
        }
    }

    #[test]
    fn the_nearest_text_of_the_row_wins_over_an_icon_and_a_further_column() {
        let area = hit_area(&[
            arrow(),
            (5, PictureSource::File("icon.png".to_owned()), (34, 98)),
            (10, text("Potion"), (52, 100)),
            (11, text("Ether"), (60, 100)),
        ]);
        assert_eq!(area, rect(20, 100, 100, 112));
    }

    #[test]
    fn a_small_cursor_takes_in_nothing_that_is_not_its_rows_label() {
        let alone = rect(20, 100, 32, 112);
        let others = [
            ("a backdrop", window(200, 200), (30, 10)),
            ("a screen-wide panel", window(320, 20), (30, 96)),
            ("a window too wide to be a label", window(200, 14), (36, 99)),
            ("a block of two rows", text("Items\nSave"), (36, 100)),
            ("a blank text", text("    "), (36, 100)),
            ("the row below", text("Save"), (36, 112)),
            ("the row above", text("Items"), (36, 88)),
            ("a text far to the right", text("100 G"), (65, 100)),
            ("a text to the left", text("HP"), (2, 100)),
        ];
        for (what, source, at) in others {
            assert_eq!(hit_area(&[arrow(), (10, source, at)]), alone, "{what}");
        }
        // A hidden label is not there.
        let mut hidden = screen(&[arrow(), (10, text("Items"), (36, 100))]);
        fade_to(&mut hidden, 10, 0);
        let reader = CursorReader {
            kind: CursorKind::Moved { picture: 1 },
        };
        assert_eq!(reader.read(&hidden).unwrap().rect, alone);
    }

    #[test]
    fn a_cursor_as_wide_as_its_row_is_left_as_it_is() {
        for (width, height) in [(70, 12), (12, 70)] {
            let area = hit_area(&[
                (1, window(width, height), (20, 100)),
                (10, text("Items"), (20 + width + 4, 100)),
            ]);
            assert_eq!(area, rect(20, 100, 20 + width, 100 + height));
        }
    }
}
