//! Map events as moving characters: position, facing, options and the
//! custom move route of their active page.
//!
//! Route command IDs follow the editor's route command table,
//! which matches the community `wolfrpg-map-parser` where both name a
//! command. Route option bits: [`ROUTE_REPEAT`], [`ROUTE_SKIP`],
//! [`ROUTE_WAIT`].
//!
//! Command 201 "Move Route" gives a character a route of its own, a forced
//! route, which runs instead of its page's route until it ends.
//! Game.exe keeps the page's route and its position, runs the
//! forced route from its first command, and at the end of a forced route
//! that does not repeat puts the page's route back where it was.
//! A forced route runs whatever the page's move type, and the
//! hero takes them too ([`EventActor::hero`]).
//!
//! The route runner runs commands from the route's
//! index on each call. Movement commands and facing commands
//! end the frame; the others ("instant": variables, speeds, options,
//! sprite, opacity, sound, wait, step units, patterns, height) move the
//! index on and run the next command in the same frame, unless
//! a wait was set. Reaching the end of the list (index = length) repeats
//! the route, ending the frame, or ends it.
//!
//! Each frame the map update moves the character
//! (which also runs a forced route), then, unless a main event
//! runs (command 230 lets them go on), moves it by its page's move type
//! once its move frequency allows: the custom route, random moves
//! or moves toward the hero. The frequency is a
//! frame count: it counts up at rest, is 0 between tiles, and
//! steps and turns reset it; the page moves once it is above
//! `20 * frequency^2`.

use std::collections::BTreeMap;

use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};
use wolf_parsers::{MovementRoute, RouteCommand};

use crate::animation::{
    DEFAULT_STEP_ACCUMULATION, IDLE_ACCUMULATION, WALK_ACCUMULATION, animation_threshold_for,
    idle_pattern, neutral_column, next_cycle_index,
};
use crate::character_effect::CharacterEffects;
use crate::character_path::{LARGE_BUDGET, Mover, Next, Plan, REPLAN};
use crate::collision::{CollisionWorld, MapCollision, Mover as LandMover, PassThrough};
use crate::compat::CompatProfile;
use crate::contact::{self, HalfPoint, StepUnit, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::find_path::{self, Entity};
use crate::follower::Follower;
use crate::player::Player;

mod autonomous;
mod body;
mod route_runner;
use self::autonomous::*;
mod stepping;
use self::stepping::*;

/// Page move type running [`WolfEventPage::route`] ("Custom").
pub const MOVE_TYPE_CUSTOM: u8 = 1;
/// Page move type "Random".
pub const MOVE_TYPE_RANDOM: u8 = 2;
/// Page move type "Toward Leader": toward the hero.
pub const MOVE_TYPE_TOWARD_HERO: u8 = 3;

/// Route option: start over after the last command ("Repeat Actions").
pub const ROUTE_REPEAT: u8 = 0x01;
/// Route option: a move that cannot be made is dropped instead of retried
/// ("Skip Impossible Moves"). The Sample Game's one-off routes (boot speed,
/// title spin, Field Guy's hop) all have only this bit, so `0x02` cannot be
/// "Repeat"; the looping Goblin patrol has only `0x01`.
pub const ROUTE_SKIP: u8 = 0x02;
/// Route option of command 201: the event waits until the route ends
/// ("Wait for Completion"; Game.exe tests route byte 5 bit 2, and
/// the event idles while the character's forced route runs).
pub const ROUTE_WAIT: u8 = 0x04;

/// The character a command 201 moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouteTarget {
    /// The hero (`-2`).
    Hero,
    /// The map event with this ID.
    Event(u32),
    /// A party follower, `0..=4` for the IDs `-3..=-7`.
    Follower(usize),
}

/// A route command 201 gave a character, applied by the
/// [`crate::EventRunner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRoute {
    /// The character the route is given to.
    pub target: RouteTarget,
    /// The route to run.
    pub route: MovementRoute,
    /// The common event whose command 201 gave it, if one did. The route
    /// keeps running after that command, in the character's own scope, but
    /// its variable arguments follow the common event's data: Common Event
    /// 40 hands the hero `54 [CSelf54, CSelf55]` and expects the tile its
    /// own state machine holds. Game.exe's scope for route variables is not
    /// confirmed; this follows CE 40's data.
    pub common_event: Option<u32>,
}

/// A forced route and the index of its next command.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ForcedRoute {
    route: MovementRoute,
    index: usize,
    /// [`MoveRoute::common_event`].
    common_event: Option<u32>,
}

/// Whether `route` only changes settings (move speed and frequency, animation, options, sprite
/// opacity, patterns, height) and so ends the frame it runs in, with no step, wait or jump.
fn is_settings_route(route: &MovementRoute) -> bool {
    route.flags & ROUTE_REPEAT == 0
        && !route.commands.is_empty()
        && route.commands.iter().all(|command| {
            matches!(
                command.id,
                route::SET_MOVE_SPEED
                    | route::SET_MOVE_FREQUENCY
                    | route::SET_ANIMATION_FREQUENCY
                    | route::OPTION_FIRST..=route::OPTION_LAST
                    | route::SET_OPACITY
                    | route::PATTERN_1..=route::PATTERN_3
                    | route::PATTERN_4..=route::PATTERN_5
                    | route::SET_HEIGHT
            )
        })
}

/// Whether route command `id` moves the character: a step, a jump, an approach or an auto move.
fn route_moves(id: u8) -> bool {
    matches!(
        id,
        route::MOVE_FIRST..=route::MOVE_LAST
            | route::RANDOM_MOVE..=route::STEP_BACKWARD
            | route::JUMP
            | route::APPROACH_EVENT
            | route::APPROACH_POSITION
            | route::AUTO_MOVE_STRICT..=route::AUTO_MOVE_LARGE
            | route::AUTO_MOVE_STRICT_ONCE..=route::AUTO_MOVE_LARGE_ONCE
            | route::JUMP_TO_POSITION
    )
}

/// Route command IDs (the editor's table order).
pub mod route {
    /// `0..=7`: move down, left, right, up, down-left, down-right, up-left,
    /// up-right.
    pub const MOVE_FIRST: u8 = 0;
    /// Last of the eight move commands (move up-right).
    pub const MOVE_LAST: u8 = 7;
    /// `8..=15`: face, same order.
    pub const FACE_FIRST: u8 = 8;
    /// Last of the eight face commands (face up-right).
    pub const FACE_LAST: u8 = 15;
    /// A step in a random direction.
    pub const RANDOM_MOVE: u8 = 16;
    /// A step toward the leader.
    pub const MOVE_TOWARD_LEADER: u8 = 17;
    /// A step away from the leader.
    pub const MOVE_AWAY_FROM_LEADER: u8 = 18;
    /// A step in the character's facing direction.
    pub const STEP_FORWARD: u8 = 19;
    /// A step against the character's facing direction.
    pub const STEP_BACKWARD: u8 = 20;
    /// Jump `args[0]` steps right and `args[1]` down (negative: left, up).
    pub const JUMP: u8 = 21;
    /// Turn 90 degrees clockwise.
    pub const TURN_RIGHT: u8 = 22;
    /// Turn 90 degrees counter-clockwise.
    pub const TURN_LEFT: u8 = 23;
    /// A right or left turn, at random.
    pub const RANDOM_TURN: u8 = 24;
    /// Face a random direction.
    pub const RANDOM_FACE: u8 = 25;
    /// Face the hero.
    pub const FACE_TOWARD_LEADER: u8 = 26;
    /// Face away from the hero.
    pub const FACE_AWAY_FROM_LEADER: u8 = 27;
    /// Variable `args[0]` = value of `args[1]`.
    pub const SET_VARIABLE: u8 = 28;
    /// Set the move speed to `args[0]`.
    pub const SET_MOVE_SPEED: u8 = 29;
    /// Set the move frequency to `args[0]`.
    pub const SET_MOVE_FREQUENCY: u8 = 30;
    /// Set the animation frequency to `args[0]`.
    pub const SET_ANIMATION_FREQUENCY: u8 = 31;
    /// `32..=41`: idle animation on / off, walk animation on / off, fixed
    /// direction on / off, pass-through on / off, above characters on / off.
    pub const OPTION_FIRST: u8 = 32;
    /// Last of the ten on/off option commands (above characters off).
    pub const OPTION_LAST: u8 = 41;
    /// The sprite of row `args[0]` of `SysDataBase` "Character Sprites".
    pub const SET_SPRITE: u8 = 44;
    /// Opacity `args[0]`, clamped to `0..=255`.
    pub const SET_OPACITY: u8 = 45;
    /// Row `args[0]` of the SE list.
    pub const PLAY_SOUND: u8 = 46;
    /// Wait `args[0]` ticks (60 UPS) before the next command.
    pub const WAIT: u8 = 47;
    /// Steps of one position unit (half a tile).
    pub const HALF_TILE_STEPS: u8 = 48;
    /// Steps of two position units (a tile).
    pub const FULL_TILE_STEPS: u8 = 49;
    /// Animation patterns 1, 2, 3 (columns 0, 1, 2).
    pub const PATTERN_1: u8 = 50;
    /// Animation pattern 2 (column 1).
    pub const PATTERN_2: u8 = 51;
    /// Animation pattern 3 (column 2).
    pub const PATTERN_3: u8 = 52;
    /// One step toward a position.
    pub const APPROACH_POSITION: u8 = 54;
    /// Variable `args[0]` += value of `args[1]`.
    pub const ADD_VARIABLE: u8 = 55;
    /// Animation patterns 4, 5 (columns 3, 4).
    pub const PATTERN_4: u8 = 56;
    /// Animation pattern 5 (column 4).
    pub const PATTERN_5: u8 = 57;
    /// Height off the ground `args[0]`.
    pub const SET_HEIGHT: u8 = 58;
    /// One step toward an event, or the hero (`-2`), as 54 steps toward a
    /// position (`0x35`, spec 17.1).
    pub const APPROACH_EVENT: u8 = 53;
    /// Auto Move to a position along a plan made once and never searched
    /// again (`0x3b`, options 0).
    pub const AUTO_MOVE_STRICT: u8 = 59;
    /// Auto Move to a position: walks a path until it arrives, searching
    /// again round what steps onto it (options 1).
    pub const AUTO_MOVE_POSITION: u8 = 60;
    /// [`AUTO_MOVE_POSITION`] with the large search budget (options 0x11).
    pub const AUTO_MOVE_LARGE: u8 = 61;
    /// `59..=61` that take one step along a fresh plan, drop the plan and
    /// end (`0x9f..=0xa1`, spec 17.2).
    pub const AUTO_MOVE_STRICT_ONCE: u8 = 159;
    /// [`AUTO_MOVE_POSITION`] taking one step along a fresh plan, then ending.
    pub const AUTO_MOVE_POSITION_ONCE: u8 = 160;
    /// [`AUTO_MOVE_LARGE`] taking one step along a fresh plan, then ending.
    pub const AUTO_MOVE_LARGE_ONCE: u8 = 161;
    /// Jump to map position `(args[0], args[1])`.
    pub const JUMP_TO_POSITION: u8 = 62;
}

/// Frames per squared move frequency the page waits at rest before it
/// moves (it moves once).
const FREQUENCY_FRAMES: i32 = 20;
/// "Toward Leader" heads for the hero only within this many half tiles,
/// `|dx| + |dy|`; farther, it moves at random.
const TOWARD_HERO_RANGE: i64 = 20;
/// Game.exe position units per step: 1, or 2 when Game.dat
/// settings byte 8 is 1 (boot default 0, Sample Game 0), set
/// again on every page switch; route commands 48 / 49 set 1 / 2. Steps and
/// jumps both move by it: with whole-tile movement (the engine's default) it
/// only shows in a jump's length; with the game's unit
/// ([`crate::StepUnit::Half`]) steps move by it too.
const DEFAULT_STEP_UNITS: i32 = 1;
/// The divisor of the tile size that gives the pixels past its position from
/// which route command 53 aims one position unit further on
/// (the project's tile size, divided by 4, signed; spec 17.4).
const FRACTION_ROUNDS_UP_DIVISOR: i32 = 4;
/// Added to a jump's distance in its duration.
const JUMP_FRAMES_BASE: i32 = 15;
/// Opacity of a character before its page sets one.
const OPAQUE: u8 = u8::MAX;

/// Game.exe's erase opacity `start · remaining / total` (a total of 0
/// divides by 1), as the drawn opacity: below 0 (after the last frame) is
/// 0.
fn fade_opacity(start: i32, remaining: i32, total: i32) -> u8 {
    let value = i64::from(start)
        .saturating_mul(i64::from(remaining))
        .checked_div(i64::from(total.max(1)))
        .unwrap_or(0);
    u8::try_from(value.clamp(0, i64::from(OPAQUE))).unwrap_or(OPAQUE)
}

/// `a - b` as an `i64`, which the difference of two `i32`s cannot overflow.
fn gap(a: i32, b: i32) -> i64 {
    i64::from(a).wrapping_sub(i64::from(b))
}

/// Movement directions of route commands `0..=7` and `8..=15`.
const ROUTE_DIRECTIONS: [Direction; 8] = [
    Direction::Down,
    Direction::Left,
    Direction::Right,
    Direction::Up,
    Direction::DownLeft,
    Direction::DownRight,
    Direction::UpLeft,
    Direction::UpRight,
];

/// Game.dat settings every character's routes read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterSettings {
    /// Settings byte 1 is 8, "Character Sprite Direction: 8-Directional":
    /// characters turn diagonally (set by the character
    /// constructor).
    pub diagonal_sprites: bool,
    /// Settings byte 2, "Character Movement Direction": 8 or 4;
    /// random moves and faces do nothing with any other value.
    pub directions: u8,
    /// Settings byte 7, patterns per facing of the character sheets: `3`
    /// (the default) or `5`. Sets the animation cycle's length (4 or 8
    /// steps) and the neutral column (1 or 2).
    pub pattern_count: u8,
}

impl Default for CharacterSettings {
    /// Four directions and no diagonal sprites, until the host sets
    /// Game.dat's.
    fn default() -> Self {
        Self {
            diagonal_sprites: false,
            directions: 4,
            pattern_count: crate::animation::DEFAULT_PATTERN_COUNT,
        }
    }
}

/// What a route command needs from the world around the actor.
pub struct RouteContext<'a, C> {
    /// The map's tiles, for Auto Move paths.
    pub map: &'a MapCollision<'a>,
    /// Tiles plus every other solid character, for actual steps.
    pub world: &'a C,
    /// The player's tile ("the leader").
    pub leader: (i32, i32),
    /// The hero's position in half tiles (as the original counts it, the tile
    /// being stepped to), which "Face Toward Leader" turns to.
    pub hero: HalfPoint,
    /// The movement settings (speed, frequencies, options) the page and routes start from.
    pub settings: CharacterSettings,
    /// Whether the map wraps on its x / y axis, which approach coordinates
    /// (route command 54) go the short way round.
    pub map_loop: (bool, bool),
    /// `Game.dat`'s era capabilities ([`crate::SystemInfo::compat`]): without
    /// [`CompatProfile::find_path_defaults_to_map_loop`] Auto Move plans without the map's
    /// loops.
    pub compat: CompatProfile,
    /// Every character as the path search's obstacle table sees it, the
    /// hero and the map events at their positions now (spec 7.5). Auto Move
    /// plans and re-plans around them.
    pub entities: &'a [Entity],
    /// Game.exe's frame step (`60 / fps`): a step's progress,
    /// a jump, a route wait and the move frequency timer count by it.
    pub frame_step: u32,
    /// The project's tile size in pixels ([`crate::SystemInfo::tile_size`]),
    /// a quarter of which is route command 53's rounding threshold.
    pub tile_size: i32,
    /// The party's followers in slot order: the characters
    /// route command 53 reaches with ids `-3` and below.
    pub followers: &'a [Follower],
}

/// What route commands reach beyond the map: variables, random
/// numbers, the system database and sound effects. The
/// [`crate::EventRunner`] gives each character one bound to it, so this
/// event's self variables are its own.
pub trait RouteHost {
    /// A raw random value.
    fn random(&mut self) -> u32;
    /// The value of `raw`: itself below 1,000,000, else the variable it
    /// refers to.
    fn value(&self, raw: i32) -> i32;
    /// [`Self::value`] for a route that a command of common event
    /// `common_event` issued ([`MoveRoute::common_event`]): references to
    /// that event's self variables read its own. Hosts with no common event
    /// data read as [`Self::value`].
    fn value_in(&self, raw: i32, common_event: Option<u32>) -> i32 {
        let _ = common_event;
        self.value(raw)
    }
    /// Writes `value` to the variable `raw` refers to.
    fn set_value(&mut self, raw: i32, value: i32);
    /// Plays row `row` of the SE list.
    fn play_sound(&mut self, row: i32);
    /// The file of row `row` of `SysDataBase` type 8, "Character Sprites"
    /// (field 0); `None` without one.
    fn character_sprite(&self, row: i32) -> Option<String>;
}

/// A [`RouteHost`] with no world: references read 0, writes, sounds and
/// sprites go nowhere, and random values are 0.
#[derive(Debug, Clone, Copy, Default)]
pub struct DetachedHost;

impl RouteHost for DetachedHost {
    fn random(&mut self) -> u32 {
        0
    }

    fn value(&self, raw: i32) -> i32 {
        if raw < 1_000_000 { raw } else { 0 }
    }

    fn set_value(&mut self, _raw: i32, _value: i32) {}

    fn play_sound(&mut self, _row: i32) {}

    fn character_sprite(&self, _row: i32) -> Option<String> {
        None
    }
}

/// How a route command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Done; the next command runs in the same frame.
    Next,
    /// Done; the frame ends.
    Done,
    /// Not done: tried again on a later frame.
    Retry,
}

/// A map event's live state.
#[derive(Debug, Clone, PartialEq)]
pub struct EventActor {
    /// The map event's ID; `None` for the hero.
    pub event_id: Option<u32>,
    /// Position, facing, steps and walk animation.
    pub body: Player,
    /// Index of the page the settings below come from.
    pub page: Option<usize>,
    /// [`page_options`] bits, changed by route commands.
    pub options: u8,
    /// Animation frequency, as set by the page or route command 31.
    pub animation_frequency: u8,
    /// Move speed, as set by the page or route command 29.
    pub move_speed: u8,
    /// Move frequency, as set by the page or route command 30.
    pub move_frequency: u8,
    /// Opacity `0..=255`: the page's, or route command 45's.
    pub opacity: u8,
    /// Sheet column drawn at rest without idle animation: the
    /// page's frame, or a pattern route command's (50..=52, 56, 57).
    pub pattern: u8,
    /// Height off the ground (route command 58): drawn as a
    /// [`Self::lift`], and shrinking the shadow.
    pub height: i32,
    /// The shadow graphic byte (`0..=255`, 255 none): the active page's, or
    /// the one a character variable write (field 5) set; 0 without a page.
    pub shadow: u8,
    /// Position units per step (see `DEFAULT_STEP_UNITS`).
    pub step_units: i32,
    /// Step units explicitly set by route commands 48 / 49, so a
    /// [`StepUnit::Whole`] game still honours half-tile steps during a route.
    route_step_units: Option<i32>,
    /// The sheet route command 44 set, drawn instead of the page's.
    pub sprite: Option<String>,
    route_index: usize,
    wait: u32,
    /// Frames since the character last stepped or turned (as in the
    /// original): counted up at rest and on the frame a step arrives, 0
    /// between tiles; the page moves once it is above
    /// `20 * move_frequency^2`.
    idle_frames: i32,
    /// The last frame's step toward an obstacle was refused and turned the
    /// character: it walks in place, and the next frame's animation update
    /// takes the walking rate (see [`Self::update_pushing_animation`]).
    pushing: bool,
    /// Frames left of a jump (route command 21); the route
    /// waits for it.
    jump: u32,
    /// Half the frames of the last jump, the top of its arc.
    jump_half: u32,
    finished: bool,
    /// The route of a command 201, run before the page's.
    forced: Option<ForcedRoute>,
    /// Half-tile units the event stands up and left of its tile, from the
    /// page it shows ([`crate::contact::placed`]); refreshed whenever a page
    /// is shown ([`Self::show_page`]).
    shift: (i32, i32),
    /// Command 130 put the body at a position of its own
    /// ([`Self::move_to`]): a later page's shift then leaves
    /// [`Self::position`] where it was moved to.
    moved: bool,
    /// The last step a route command tried, for the event's touch check.
    attempt: Option<StepAttempt>,
    /// The direction of the last step that started, which a
    /// blocked diagonal approach reads; its value at creation is not
    /// confirmed, so none.
    last_direction: Option<Direction>,
    /// The plan of the Auto Move command under way;
    /// none between commands.
    plan: Option<Plan>,
    /// The forced route running is the host's (a tap walk, [`Self::force_host_route`]), not a
    /// game's: only then does a route of only settings that a game gives not replace it.
    host_route: bool,
    /// Turned toward the hero when it started as the main event.
    turned_on_start: bool,
    /// The facing before that turn, put back when the event
    /// ends; forgotten (0) by a forced route, a jump and a page that changes
    /// the facing.
    saved_facing: Option<Direction>,
    /// Command 173 "Erase Event" under way or done;
    /// cleared only by a map load.
    erase: Option<Erase>,
    /// Flash and shake (command 290 on a character), stepped by
    /// the [`crate::EventRunner`] after the character moves.
    pub effects: CharacterEffects,
    /// A blocked diagonal step (a move command or a random move) slides along
    /// one axis, as the approach's diagonal does ([`Self::step_diagonal`]).
    /// The hero always has it; an event gets it with its first
    /// eight-direction step toward a goal and keeps it. Not part of the
    /// actor's saved fields: the [`crate::EventRunner`] restores it on load.
    pub(crate) diagonal_slide: bool,
    /// Clipped by the screen mask while it is active (command 290 target 3 types 7 / 8,
    /// Game.exe's character data). Saved in the savestate's masks section.
    pub mask_enabled: bool,
    /// Character sheets drawn over the base one, by layer slot (command 290 type 51 with a
    /// slot other than 0). Saved in the savestate's overlay section, not with the actor.
    overlay_layers: BTreeMap<i32, String>,
}

/// A map event being erased (command 173): Game.exe's countdown, total and starting opacity, and the
/// erased flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Erase {
    remaining: i32,
    total: i32,
    start_opacity: i32,
    done: bool,
}

/// A step a route command tried (Game.exe's step functions):
/// where it leads and whether the map or a character refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepAttempt {
    /// Where the step leads, in half tiles (less the event's shift).
    pub target: HalfPoint,
    /// Whether the map or another character refused the step.
    pub refused: bool,
}

impl EventActor {
    /// `event` at rest on its map position; its page is chosen later with
    /// [`Self::show_page`]. Like every character it starts with "Walk Animation" on, so an event
    /// without an active page that is given a sprite and a move route animates while it walks.
    pub fn new(event: &WolfMapEvent) -> Self {
        let animation_frequency = 2;
        let mut body = Player::new(event.x, event.y);
        body.animation_frequency = animation_frequency;
        Self {
            event_id: Some(event.id),
            body,
            options: page_options::WALK_ANIMATION,
            animation_frequency,
            move_frequency: 3,
            ..Self::follower()
        }
    }

    /// A party follower's settings: the hero's ([`Self::hero`]) without its
    /// diagonal slide, which Game.exe's hero constructor alone sets (the
    /// followers' own flag is not confirmed).
    pub fn follower() -> Self {
        Self {
            diagonal_slide: false,
            ..Self::hero()
        }
    }

    /// The hero's settings, for its forced routes: the
    /// [`crate::EventRunner`] swaps the player in as the body while one
    /// runs. Game.exe's character constructor gives it "Walk Animation" on, "Idle Animation"
    /// off and animation frequency 2; move speed 3 (the hero's 8-tick walk) and move
    /// frequency 0 (every frame) are provisional, not confirmed. It also sets the
    /// diagonal slide (`diagonal_slide`), so the hero's
    /// blocked diagonal move commands slide.
    pub fn hero() -> Self {
        Self {
            event_id: None,
            body: Player::new(0, 0),
            page: None,
            options: page_options::WALK_ANIMATION,
            animation_frequency: 2,
            move_speed: 3,
            move_frequency: 0,
            opacity: OPAQUE,
            pattern: 1,
            height: 0,
            shadow: 0,
            step_units: DEFAULT_STEP_UNITS,
            route_step_units: None,
            sprite: None,
            route_index: 0,
            wait: 0,
            idle_frames: 0,
            pushing: false,
            jump: 0,
            jump_half: 0,
            finished: false,
            forced: None,
            shift: (0, 0),
            moved: false,
            attempt: None,
            last_direction: None,
            plan: None,
            host_route: false,
            turned_on_start: false,
            saved_facing: None,
            erase: None,
            effects: CharacterEffects::default(),
            diagonal_slide: true,
            mask_enabled: false,
            overlay_layers: BTreeMap::new(),
        }
    }

    /// The character sheets drawn over the base sheet, by layer slot (lowest first). Empty
    /// when none was set; slot 0 is the base sheet itself ([`Self::sprite`]) and never here.
    pub const fn overlay_layers(&self) -> &BTreeMap<i32, String> {
        &self.overlay_layers
    }

    /// Draws sheet `path` over the base sheet in layer `slot`, replacing what the slot held;
    /// an empty `path` takes the slot's sheet off.
    pub fn set_overlay_layer(&mut self, slot: i32, path: &str) {
        if path.is_empty() {
            self.overlay_layers.remove(&slot);
        } else {
            self.overlay_layers.insert(slot, path.to_owned());
        }
    }

    /// Takes every overlay sheet off, leaving the base sheet.
    pub fn clear_overlay_layers(&mut self) {
        self.overlay_layers.clear();
    }

    /// Puts back the overlay sheets a savestate held.
    pub(crate) fn restore_overlay_layers(&mut self, layers: BTreeMap<i32, String>) {
        self.overlay_layers = layers;
    }

    /// Starts `route` as the forced route, from its first command,
    /// replacing any forced route running. The page's route stays where it
    /// is. The facing saved at the event's start is forgotten.
    pub fn force_route(&mut self, route: MovementRoute) {
        self.force_route_from(route, None);
    }

    /// [`Self::force_route`] for a route a command of common event
    /// `common_event` issued ([`MoveRoute::common_event`]).
    fn force_route_from(&mut self, route: MovementRoute, common_event: Option<u32>) {
        self.forced = Some(ForcedRoute {
            route,
            index: 0,
            common_event,
        });
        self.wait = 0;
        self.saved_facing = None;
        self.plan = None;
        self.host_route = false;
    }

    /// [`Self::force_route`] for a route the host runs for the player (a tap walk). An `EasyWolf`
    /// host rule, not Game.exe's behaviour: a game that gives the hero a route made only of
    /// settings while it runs (the dash common event sets the move speed after every step) has
    /// them applied at once and the walk goes on ([`Self::start_forced_route`]); any other route
    /// a game gives replaces it, as it replaces a route of its own.
    pub fn force_host_route(&mut self, route: MovementRoute) {
        self.force_route(route);
        self.host_route = true;
    }

    /// Command 201's setter: [`Self::force_route`],
    /// then the route runner once, before the setter returns, with the
    /// runner's entry test (no jump under way, not between
    /// tiles). A route of Next commands without "Repeat" thus ends here and
    /// is gone before the hero's input half; mid-step, the pass is the
    /// arrival frame's. A route of only settings replaces a game's route
    /// like any other; during the host's walk ([`Self::force_host_route`])
    /// its settings apply at once and the walk goes on.
    pub fn start_forced_route<C: CollisionWorld>(
        &mut self,
        route: MovementRoute,
        common_event: Option<u32>,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        if self.host_route && self.forced.is_some() && is_settings_route(&route) {
            // The host's walk goes on: the settings take effect now, whatever the character is doing.
            let mut index = 0;
            self.follow(
                &route.commands,
                route.flags,
                common_event,
                &mut index,
                context,
                host,
            );
            return;
        }
        self.force_route_from(route, common_event);
        if self.at_rest() {
            self.run_forced(context, host);
        }
    }

    /// Drops the forced route, if any, where the character stands: a step
    /// under way still finishes, and the plan of an Auto Move is forgotten.
    pub fn cancel_forced_route(&mut self) {
        self.forced = None;
        self.plan = None;
        self.host_route = false;
    }

    /// Puts the character back on the forced route a save held it on, at its command `index`,
    /// without running anything: the next tick goes on from there.
    pub fn restore_forced_route(&mut self, route: MovementRoute, index: usize) {
        self.forced = Some(ForcedRoute {
            route,
            index,
            common_event: None,
        });
        self.host_route = false;
    }

    /// The forced route a save keeps and the index of its next command. A route the host gave
    /// (a tap walk) is none of the game's and is left out.
    pub(crate) fn saved_route(&self) -> Option<(&MovementRoute, usize)> {
        self.forced
            .as_ref()
            .filter(|_| !self.host_route)
            .map(|forced| (&forced.route, forced.index))
    }

    /// The forced route running, if any, as it was given: a host that gave
    /// the route reads it to tell its own from one an event gave since.
    pub fn forced_route(&self) -> Option<&MovementRoute> {
        self.forced.as_ref().map(|forced| &forced.route)
    }

    /// The direction of the last step that started, which says which
    /// neighbour a character between tiles is entering.
    pub(crate) fn last_direction(&self) -> Option<Direction> {
        self.last_direction
    }

    /// Whether a forced route is running.
    pub fn has_forced_route(&self) -> bool {
        self.forced.is_some()
    }

    /// Whether the running forced route has a command that moves the character (a step, a jump,
    /// an approach or an auto move). A route of turns and settings, such as the repeating "face
    /// the leader" a game keeps on its follower, never leads the character anywhere.
    pub fn forced_route_moves(&self) -> bool {
        self.forced
            .as_ref()
            .is_some_and(|forced| forced.route.commands.iter().any(|c| route_moves(c.id)))
    }

    /// Command 173 on this event: the
    /// opacity drawn now is kept as the start, the countdown and the total
    /// become `frames` (negative frames count as 0), and the opacity
    /// becomes `opacity · frames / frames`: unchanged, or 0 at once for 0
    /// frames. An event already erased or being erased starts over.
    pub fn erase(&mut self, frames: i32) {
        let frames = frames.max(0);
        let start = i32::from(self.opacity);
        self.erase = Some(Erase {
            remaining: frames,
            total: frames,
            start_opacity: start,
            done: false,
        });
        self.opacity = fade_opacity(start, frames, frames);
    }

    /// The erase step at the head of the map update, each
    /// frame until the event is erased: when the countdown is down to 0
    /// the graphic goes and the event is erased, with no page from then on; the countdown then drops a
    /// frame and the opacity follows `start · remaining / total`. True on
    /// the frame the event is erased.
    pub fn step_erase(&mut self) -> bool {
        let Some(erase) = self.erase.as_mut().filter(|erase| !erase.done) else {
            return false;
        };
        let finished = erase.remaining <= 0;
        erase.done = finished;
        erase.remaining = erase.remaining.saturating_sub(1);
        self.opacity = fade_opacity(erase.start_opacity, erase.remaining, erase.total);
        if finished {
            self.show_page(None, None);
        }
        finished
    }

    /// Command 173 reached this event and its erase is
    /// still under way: it starts no more (no marks, autorun, parallel page
    /// or command 211), and keeps the page it shows until it is erased.
    pub fn is_erasing(&self) -> bool {
        self.erase.as_ref().is_some_and(|erase| !erase.done)
    }

    /// The erase finished: the event shows no page until the
    /// map loads again.
    pub fn is_erased(&self) -> bool {
        self.erase.as_ref().is_some_and(|erase| erase.done)
    }

    /// A load put back an event Game.exe saved as erased (read
    /// from the stream, the fade's counters not saved): it shows no page and
    /// starts nothing, as if its erase had just ended, until the map loads
    /// again.
    pub fn restore_erased(&mut self) {
        self.erase = Some(Erase {
            remaining: -1,
            total: -1,
            start_opacity: i32::from(self.opacity),
            done: true,
        });
        self.show_page(None, None);
        self.sprite = None;
    }

    /// One frame of the event in the map update. First the body: a step or a jump under way
    /// moves on, the move frequency timer counts, a route wait counts down,
    /// and at rest on a tile a forced route runs (not on the frame its wait
    /// ran out). Then, when `autonomous` (no main event runs, or command
    /// 230 let events move during one) and the timer is above
    /// `20 * move_frequency^2`, the page's move type moves it: "Custom" runs
    /// the route the character holds (the forced route while one runs, as
    /// Game.exe keeps it in the same list), "Random" and "Toward Leader"
    /// move as [`Self::move_randomly`] and [`Self::move_toward_hero`].
    pub fn tick<C: CollisionWorld>(
        &mut self,
        page: &WolfEventPage,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
        autonomous: bool,
    ) {
        self.tick_forced(context, host);
        let frequency = i32::from(self.move_frequency);
        let threshold = FREQUENCY_FRAMES
            .saturating_mul(frequency)
            .saturating_mul(frequency);
        if !autonomous || self.idle_frames <= threshold {
            return;
        }
        match page.move_type {
            MOVE_TYPE_CUSTOM => {
                // The runner returns while a step, a jump or a
                // wait runs.
                if !self.at_rest() || self.wait > 0 {
                    return;
                }
                if self.forced.is_some() {
                    self.run_forced(context, host);
                } else {
                    self.run_page_route(page, context, host);
                }
            }
            MOVE_TYPE_RANDOM => self.move_randomly(context, host),
            MOVE_TYPE_TOWARD_HERO => self.move_toward_hero(context, host),
            _ => {}
        }
    }

    /// Whether [`Self::tick`] with these arguments may read or write the world
    /// (obstacles, the random generator, variables) and so needs the route
    /// context. `false` means [`Self::tick_without_world`] gives the same
    /// result: the actor holds no forced route, is at rest on a tile, and
    /// either is not autonomous, shows a stationary page, or its move frequency
    /// timer, one frame step on, is still at or below `20 * move_frequency^2`.
    pub fn needs_route_world(
        &self,
        page: Option<&WolfEventPage>,
        autonomous: bool,
        frame_step: u32,
    ) -> bool {
        if self.forced.is_some() || self.body.is_moving || self.jump > 0 {
            return true;
        }
        if !autonomous {
            return false;
        }
        let Some(page) = page else {
            return false;
        };
        if !matches!(
            page.move_type,
            MOVE_TYPE_CUSTOM | MOVE_TYPE_RANDOM | MOVE_TYPE_TOWARD_HERO
        ) {
            return false;
        }
        let idle = i32::try_from(frame_step.max(1)).unwrap_or(i32::MAX);
        let frequency = i32::from(self.move_frequency);
        let threshold = FREQUENCY_FRAMES
            .saturating_mul(frequency)
            .saturating_mul(frequency);
        self.idle_frames.saturating_add(idle) > threshold
    }

    /// [`Self::tick`] for an actor [`Self::needs_route_world`] clears: the
    /// body moves on and a route wait counts down, which is all the tick does
    /// before the move frequency timer allows the page to move.
    pub fn tick_without_world(
        &mut self,
        page: Option<&WolfEventPage>,
        autonomous: bool,
        frame_step: u32,
    ) {
        debug_assert!(!self.needs_route_world(page, autonomous, frame_step));
        let step = frame_step.max(1);
        self.update_body(step);
        if self.wait > 0 {
            self.wait = self.wait.saturating_sub(step);
        }
    }

    /// The part of [`Self::tick`] that needs no page: the body moves on and
    /// the forced route runs. An event showing no page takes only this
    /// frame: the route belongs to the character, and may be what
    /// makes a page's conditions hold.
    pub fn tick_forced<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let step = context.frame_step.max(1);
        self.update_body(step);
        // a wait counted down this frame holds the forced route
        // until the next.
        let waited = self.wait > 0;
        if waited {
            self.wait = self.wait.saturating_sub(step);
        }
        if !waited && self.at_rest() {
            self.run_forced(context, host);
        }
    }

    /// One frame for the hero, which has only forced routes: a step under
    /// way moves on; at rest on a tile, after any wait or jump, the forced
    /// route runs.
    pub fn tick_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        if self.advance_motion(context.frame_step) {
            self.run_forced(context, host);
        }
    }

    /// The motion half of [`Self::tick_hero`]: a step under way advances,
    /// then a jump and a wait count down. Returns whether the character is
    /// ready for its forced route to run ([`Self::run_forced_route`]).
    pub fn advance_motion(&mut self, frame_step: u32) -> bool {
        let step = frame_step.max(1);
        if std::mem::take(&mut self.pushing) && self.at_rest() {
            self.update_pushing_animation(step);
        }
        if self.body.is_moving && !self.body.advance_step_by(step) {
            return false;
        }
        if self.jump > 0 {
            self.jump = self.jump.saturating_sub(step);
            if self.jump > 0 {
                return false;
            }
        }
        if self.wait > 0 {
            self.wait = self.wait.saturating_sub(step);
            return false;
        }
        true
    }

    /// The forced-route half of [`Self::tick_hero`]: one frame of the
    /// forced route, if any.
    pub fn run_forced_route<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        self.run_forced(context, host);
    }
}

crate::savestate::codec::persist_struct!(ForcedRoute {
    route,
    index,
    common_event
});
crate::savestate::codec::persist_struct!(Erase {
    remaining,
    total,
    start_opacity,
    done
});
crate::savestate::codec::persist_struct!(EventActor {
    event_id,
    body,
    page,
    options,
    animation_frequency,
    move_speed,
    move_frequency,
    opacity,
    pattern,
    height,
    shadow,
    step_units,
    route_step_units,
    sprite,
    route_index,
    wait,
    idle_frames,
    pushing,
    jump,
    jump_half,
    finished,
    forced,
    shift,
    moved,
    attempt,
    last_direction,
    plan,
    host_route,
    turned_on_start,
    saved_facing,
    erase,
    effects
} skip {
    diagonal_slide,
    mask_enabled,
    overlay_layers
});

#[cfg(test)]
mod tests;
