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

use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};
use wolf_parsers::{MovementRoute, RouteCommand};

use crate::animation::{
    DEFAULT_STEP_ACCUMULATION, IDLE_ACCUMULATION, WALK_ACCUMULATION, animation_threshold,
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
    /// The hero's position in half tiles (Game.exe's, the tile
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
    /// Position units per step (see `DEFAULT_STEP_UNITS`).
    pub step_units: i32,
    /// Step units explicitly set by route commands 48 / 49, so a
    /// [`StepUnit::Whole`] game still honours half-tile steps during a route.
    route_step_units: Option<i32>,
    /// The sheet route command 44 set, drawn instead of the page's.
    pub sprite: Option<String>,
    route_index: usize,
    wait: u32,
    /// Frames since the character last stepped or turned (Game.exe's): counted up at rest and on the frame a step arrives, 0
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
    /// game's: a route of only settings that a game gives meanwhile does not replace it.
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
    /// [`Self::show_page`].
    pub fn new(event: &WolfMapEvent) -> Self {
        Self {
            event_id: Some(event.id),
            body: Player::new(event.x, event.y),
            options: 0,
            animation_frequency: 3,
            move_frequency: 3,
            ..Self::hero()
        }
    }

    /// The hero's settings, for its forced routes: the
    /// [`crate::EventRunner`] swaps the player in as the body while one
    /// runs. Game.exe's character constructor gives it "Walk Animation" on, "Idle Animation"
    /// off and animation frequency 2; move speed 3 (the hero's 8-tick walk) and move
    /// frequency 0 (every frame) are provisional, not confirmed.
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
        }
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

    /// [`Self::force_route`] for a route the host runs for the player (a tap walk). An `EASYWolf`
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
    /// arrival frame's.
    pub fn start_forced_route<C: CollisionWorld>(
        &mut self,
        route: MovementRoute,
        common_event: Option<u32>,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        if self.forced.is_some() && is_settings_route(&route) {
            // The running route goes on (the host's walk or an event's): the settings take effect now, whatever the character is doing.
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

    /// Switches to page `index` (`page` being that page): a new page brings
    /// its facing, options, speeds, opacity, pattern and sprite, resets the
    /// step units, and restarts its route. A new facing
    /// forgets the facing saved at the event's start. A shown page also
    /// brings its half-tile shift ([`Self::place`]): an event that had no page
    /// when the map loaded stands half a tile up / left once its page shows,
    /// as if the page had been there at the load. The body is not moved, so
    /// [`Self::position`] follows the shift, except for an event command 130
    /// moved, which keeps the position it was moved to. The same page again
    /// changes nothing.
    pub fn show_page(&mut self, index: Option<usize>, page: Option<&WolfEventPage>) {
        if index == self.page {
            return;
        }
        self.page = index;
        self.reset_idle_animation();
        self.route_index = 0;
        self.wait = 0;
        self.finished = false;
        self.plan = None;
        if let Some(page) = page {
            self.refresh_shift(page);
            let facing = Direction::from_numpad(page.direction).unwrap_or(Direction::Down);
            if facing != self.body.facing {
                self.body.facing = facing;
                self.saved_facing = None;
            }
            self.options = page.flags;
            self.animation_frequency = page.animation_frequency();
            self.body.animation_frequency = self.animation_frequency;
            self.move_speed = page.move_speed();
            self.move_frequency = page.move_frequency();
            self.opacity = page.opacity;
            self.pattern = page.frame;
            self.step_units = DEFAULT_STEP_UNITS;
            self.route_step_units = None;
            self.sprite = None;
        }
    }

    /// Step units to apply to [`Self::body`] for `step_unit`: in
    /// [`StepUnit::Half`] always `Some(self.step_units)`; in [`StepUnit::Whole`]
    /// `Some(1)` while route command 48 ("Half-Tile Steps") is active, else `None`.
    pub fn effective_step_units(&self, step_unit: StepUnit) -> Option<i32> {
        match step_unit {
            StepUnit::Half => Some(self.step_units),
            StepUnit::Whole => (self.route_step_units == Some(1)).then_some(1),
        }
    }

    /// Returns whether any bit of the `option` mask is set in the character's option bits.
    pub fn has_option(&self, option: u8) -> bool {
        self.options & option != 0
    }

    /// The sheet drawn for `page`: route command 44's, else the page's;
    /// `""` for a page drawn as a base tile (its tile id wins over the sheet
    /// name the editor writes beside it).
    pub fn sprite_name<'p>(&'p self, page: &'p WolfEventPage) -> &'p str {
        if let Some(sprite) = self.sprite.as_deref() {
            sprite
        } else if page.graphic_tile_id >= 0 {
            ""
        } else {
            page.graphic_name.as_str()
        }
    }

    /// Places the event half a tile up / left as `page` asks. The map load
    /// does it for the page shown then; [`Self::show_page`] does it again
    /// for a page shown later. Game.exe's exact rule for the later pages is
    /// not confirmed: this follows what the v200 captures show (a page with
    /// "Half-Tile Up" shown after the load is drawn half a tile up).
    pub fn place(&mut self, page: Option<&WolfEventPage>) {
        let at = contact::placed(0, 0, page);
        self.shift = (at.x.wrapping_neg(), at.y.wrapping_neg());
    }

    /// Takes the shift of `page`, a page shown after the load. An event
    /// command 130 moved keeps its position: its body moves with the shift
    /// change. Which of the two Game.exe does for a moved event is not
    /// confirmed.
    fn refresh_shift(&mut self, page: &WolfEventPage) {
        let before = self.shift;
        self.place(Some(page));
        if self.moved {
            let (dx, dy) = (
                self.shift.0.wrapping_sub(before.0),
                self.shift.1.wrapping_sub(before.1),
            );
            self.translate_body(dx, dy);
        }
    }

    /// Moves the body, and the step it is on, by `(dx, dy)` half-tile units.
    fn translate_body(&mut self, dx: i32, dy: i32) {
        let body = &mut self.body;
        let split = |at: HalfPoint| {
            (
                (
                    at.x.div_euclid(contact::UNITS_PER_TILE),
                    at.y.div_euclid(contact::UNITS_PER_TILE),
                ),
                (
                    at.x.rem_euclid(contact::UNITS_PER_TILE),
                    at.y.rem_euclid(contact::UNITS_PER_TILE),
                ),
            )
        };
        let moved = |at: HalfPoint| HalfPoint {
            x: at.x.saturating_add(dx),
            y: at.y.saturating_add(dy),
        };
        ((body.tile_x, body.tile_y), body.half) = split(moved(body.position()));
        ((body.target_x, body.target_y), body.target_half) = split(moved(body.target_position()));
    }

    /// Puts the event back where a Game.exe save had it: at rest at
    /// `position` (as [`Self::position`] reports it, so the half-tile shift
    /// is added back), facing `facing` when the save holds one, drawing
    /// `sprite` in place of its page's sheet.
    pub fn restore(
        &mut self,
        position: HalfPoint,
        facing: Option<Direction>,
        sprite: Option<String>,
    ) {
        self.body.warp_to(HalfPoint {
            x: position.x.saturating_add(self.shift.0),
            y: position.y.saturating_add(self.shift.1),
        });
        if let Some(facing) = facing {
            self.body.facing = facing;
            self.saved_facing = None;
        }
        self.sprite = sprite;
    }

    /// Puts the event's body at rest at `at`, in half tiles, as command 130
    /// does; the page's half-tile shift stays, so [`Self::position`] reads
    /// `at` less that shift, and a page shown later keeps that position
    /// ([`Self::show_page`]). The facing and the walk animation are left as
    /// they were (unlike [`Player::warp_to`], which restarts the cycle).
    pub fn move_to(&mut self, at: HalfPoint) {
        let body = &mut self.body;
        let (tile_x, tile_y) = (
            at.x.div_euclid(contact::UNITS_PER_TILE),
            at.y.div_euclid(contact::UNITS_PER_TILE),
        );
        let half = (
            at.x.rem_euclid(contact::UNITS_PER_TILE),
            at.y.rem_euclid(contact::UNITS_PER_TILE),
        );
        (body.tile_x, body.tile_y) = (tile_x, tile_y);
        (body.target_x, body.target_y) = (tile_x, tile_y);
        body.half = half;
        body.target_half = half;
        body.is_moving = false;
        body.step_progress = 0;
        self.moved = true;
    }

    /// The index of the page route command to run next.
    pub fn route_index(&self) -> usize {
        self.route_index
    }

    /// Resumes the page route at command `index`, as a save held the pointer.
    pub fn restore_route_index(&mut self, index: usize) {
        self.route_index = index;
    }

    /// Where Game.exe has the event, in half tiles: its tile, or the tile
    /// it is stepping to (a step moves the position at once and the drawing
    /// follows), less its half-tile shift.
    pub fn position(&self) -> HalfPoint {
        let at = if self.body.is_moving {
            self.body.target_position()
        } else {
            self.body.position()
        };
        self.shifted_point(at)
    }

    /// Where the event is drawn, in pixels for tiles of `tile_size` pixels:
    /// the body's interpolated position ([`Player::render_position`]) less
    /// the half-tile shift, which Game.exe applies to the drawing as it does
    /// to [`Self::position`].
    #[allow(
        clippy::as_conversions,
        reason = "the shift is 0 or 1 half tile and `UNITS_PER_TILE` is 2, so the i32 to f32 conversions are exact"
    )]
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        let (x, y) = self.body.render_position(tile_size);
        let unit = tile_size / contact::UNITS_PER_TILE as f32;
        (
            x - self.shift.0 as f32 * unit,
            y - self.shift.1 as f32 * unit,
        )
    }

    /// Tile `(x, y)` in half tiles, less the event's half-tile shift.
    pub fn shifted(&self, x: i32, y: i32) -> HalfPoint {
        self.shifted_point(HalfPoint::of_tile(x, y))
    }

    /// The body's position `at`, less the event's half-tile shift.
    pub(crate) fn shifted_point(&self, at: HalfPoint) -> HalfPoint {
        HalfPoint {
            x: at.x.saturating_sub(self.shift.0),
            y: at.y.saturating_sub(self.shift.1),
        }
    }

    /// Pixels the character is drawn above its position, for tiles of
    /// `tile_size` pixels (Game.exe's sprite Y): the
    /// jump's arc, `3 * (half^2 - (left - half)^2) / (160 / tile_size)`
    /// with `half` the jump's half and `left` its frames left, 10 pixels at the top of a 12-frame jump with 16-pixel
    /// tiles; plus the height off the ground (route command 58).
    /// Its shadow stays on the ground. In 32-bit arithmetic,
    /// as Game.exe's; a tile size over 160 lifts by the height alone.
    pub fn lift(&self, tile_size: i32) -> i32 {
        let left = i32::try_from(self.jump).unwrap_or(i32::MAX);
        let half = i32::try_from(self.jump_half).unwrap_or(i32::MAX);
        let diff = left.wrapping_sub(half);
        let delta = half
            .wrapping_mul(half)
            .wrapping_sub(diff.wrapping_mul(diff));
        let divisor = 160_i32.checked_div(tile_size.max(0)).unwrap_or(0);
        let arc = delta.wrapping_mul(3).checked_div(divisor).unwrap_or(0);
        arc.wrapping_add(self.height)
    }

    /// Whether a jump is under way (Game.exe's): the trigger
    /// checks pass over the event meanwhile.
    pub fn is_jumping(&self) -> bool {
        self.jump > 0
    }

    /// The step a route command tried since the last call, if any.
    pub fn take_step_attempt(&mut self) -> Option<StepAttempt> {
        self.attempt.take()
    }

    /// Whether the player and other events cannot walk through the actor
    /// shown as `page`: it shows a graphic and is not pass-through.
    pub fn is_solid(&self, page: &WolfEventPage) -> bool {
        page.has_graphic() && !self.has_option(page_options::PASS_THROUGH)
    }

    /// Tiles the actor occupies: its tile, and its target while stepping.
    pub fn occupied_tiles(&self) -> impl Iterator<Item = (i32, i32)> {
        let here = (self.body.tile_x, self.body.tile_y);
        let target = (self.body.target_x, self.body.target_y);
        std::iter::once(here).chain((self.body.is_moving && target != here).then_some(target))
    }

    /// The animation's progress: the accumulator and the step
    /// of the cycle, which walking and idling share.
    pub fn idle_progress(&self) -> (f64, u8) {
        (self.body.accumulator, self.body.cycle_index)
    }

    /// The sheet column to draw on tick `tick`: the walk cycle while
    /// stepping (or in the walking pose, command 290 type 8) with "Walk
    /// Animation", the idle cycle while standing with "Idle Animation", else
    /// [`Self::pattern`].
    pub fn sheet_column(&self) -> usize {
        if self.body.is_moving || self.body.walking_pose {
            if self.has_option(page_options::WALK_ANIMATION) {
                return self.body.animation_column();
            }
        } else if self.has_option(page_options::IDLE_ANIMATION) {
            let pattern_count = self.body.pattern_count;
            return idle_pattern(
                pattern_count,
                neutral_column(pattern_count),
                self.body.cycle_index,
            );
        }
        usize::from(self.pattern)
    }

    /// Turns toward the hero at `hero` as Game.exe does (route
    /// command 26, and an event starting as the main event). The offset is
    /// the event's position less the hero's, in half tiles. None: no turn.
    /// Both axes off and neither more than three times the other: a
    /// diagonal facing with diagonal sprites; without, the vertical one
    /// unless the character faces sideways toward that side already, then
    /// the horizontal one. Otherwise the longer axis (vertical on ties).
    /// A fixed direction never turns. Not modelled: the hero's diagonal
    /// pixel offsets and looping maps.
    pub fn face_toward(&mut self, hero: HalfPoint, diagonal_sprites: bool) {
        let here = self.position();
        let dx = gap(here.x, hero.x);
        let dy = gap(here.y, hero.y);
        if (dx == 0 && dy == 0) || self.has_option(page_options::FIXED_DIRECTION) {
            return;
        }
        let (ax, ay) = (dx.abs(), dy.abs());
        let facing = self.body.facing;
        self.body.facing =
            if ax > 0 && ay > 0 && ax.saturating_mul(3) >= ay && ay.saturating_mul(3) >= ax {
                // The hero is left of the event (dx > 0) or right of it, and
                // above it (dy > 0) or below.
                let (side, diagonal) = match (dx > 0, dy > 0) {
                    (true, true) => (Direction::Left, Direction::UpLeft),
                    (true, false) => (Direction::Left, Direction::DownLeft),
                    (false, true) => (Direction::Right, Direction::UpRight),
                    (false, false) => (Direction::Right, Direction::DownRight),
                };
                let vertical = if dy > 0 {
                    Direction::Up
                } else {
                    Direction::Down
                };
                if diagonal_sprites {
                    diagonal
                } else if facing == side.opposite() {
                    side
                } else {
                    vertical
                }
            } else if ax > ay {
                if dx > 0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if dy > 0 {
                Direction::Up
            } else {
                Direction::Down
            };
    }

    /// The event starts as the main event (any trigger but
    /// autorun): unless already turned, it saves its facing and
    /// turns toward the hero ([`Self::face_toward`]).
    pub fn turn_on_start(&mut self, hero: HalfPoint, diagonal_sprites: bool) {
        if self.turned_on_start {
            return;
        }
        self.saved_facing = Some(self.body.facing);
        self.face_toward(hero, diagonal_sprites);
        self.turned_on_start = true;
    }

    /// The main event that started this event ended: if it
    /// turned on start, the saved facing comes back, unless the direction
    /// is fixed or the facing was forgotten meanwhile.
    pub fn restore_facing(&mut self) {
        if !std::mem::take(&mut self.turned_on_start) {
            return;
        }
        if !self.has_option(page_options::FIXED_DIRECTION)
            && let Some(facing) = self.saved_facing
        {
            self.body.facing = facing;
        }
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

    /// The movement part of the character step: a jump counts down, a
    /// step moves on, and the move frequency timer counts up at
    /// rest and on the frame a step arrives and is
    /// 0 between tiles.
    fn update_body(&mut self, step: u32) {
        let idle = i32::try_from(step).unwrap_or(i32::MAX);
        let pushing = std::mem::take(&mut self.pushing);
        if self.jump > 0 {
            self.jump = self.jump.saturating_sub(step);
        } else if self.body.is_moving {
            if self.body.advance_step_by(step) {
                self.idle_frames = self.idle_frames.saturating_add(idle);
            } else {
                self.idle_frames = 0;
            }
        } else {
            self.idle_frames = self.idle_frames.saturating_add(idle);
            if pushing {
                self.update_pushing_animation(step);
                return;
            }
            // The walk cycle runs on across the steps of a route and is
            // back at neutral once the character has rested.
            if !self.has_option(page_options::IDLE_ANIMATION) && self.idle_frames > 1 {
                self.body.reset_animation();
            }
            self.update_idle_animation(step);
        }
    }

    /// The walk cycle of a character that tried to step into an obstacle
    /// last frame: a refused step never touches the accumulator,
    /// so the one update of the frame is all it
    /// gains, `1.0` per frame step with "Idle Animation" and `0.75`
    /// otherwise, and above the frequency's threshold the cycle takes its
    /// next step and the accumulator starts over.
    fn update_pushing_animation(&mut self, step: u32) {
        let rate = if self.has_option(page_options::IDLE_ANIMATION) {
            DEFAULT_STEP_ACCUMULATION
        } else {
            WALK_ACCUMULATION
        };
        self.body.accumulator += rate * f64::from(step);
        if self.body.accumulator > animation_threshold(self.animation_frequency) {
            self.body.cycle_index =
                next_cycle_index(self.body.pattern_count, self.body.cycle_index);
            self.body.accumulator = 0.0;
        }
    }

    /// The idle animation of a character at rest:
    /// with "Idle Animation" the accumulator gains
    /// `0.75` per frame, and above the animation frequency's threshold the
    /// cycle takes its next step and the accumulator starts over; without
    /// it, the cycle is back at the base pattern.
    fn update_idle_animation(&mut self, step: u32) {
        if !self.has_option(page_options::IDLE_ANIMATION) {
            self.reset_idle_animation();
            return;
        }
        self.body.accumulator += IDLE_ACCUMULATION * f64::from(step);
        if self.body.accumulator > animation_threshold(self.animation_frequency) {
            self.body.cycle_index =
                next_cycle_index(self.body.pattern_count, self.body.cycle_index);
            self.body.accumulator = 0.0;
        }
    }

    /// The cycle back at its base pattern and no progress.
    fn reset_idle_animation(&mut self) {
        self.body.cycle_index = 0;
        self.body.accumulator = 0.0;
    }

    /// On a tile with no jump under way (the runners' entry test).
    fn at_rest(&self) -> bool {
        !self.body.is_moving && self.jump == 0
    }

    /// One frame of the forced route, if any; one that ends
    /// without "Repeat" gives the page's route back.
    fn run_forced<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let Some(mut forced) = self.forced.take() else {
            return;
        };
        let flags = forced.route.flags;
        // A route with no command is dropped at once,
        // "Repeat" or not.
        if forced.route.commands.is_empty() {
            return;
        }
        let end = self.follow(
            &forced.route.commands,
            flags,
            forced.common_event,
            &mut forced.index,
            context,
            host,
        );
        if !end || flags & ROUTE_REPEAT != 0 {
            self.forced = Some(forced);
        }
    }

    /// One frame of the page's custom route; it stays at its end once it
    /// ends without "Repeat".
    fn run_page_route<C: CollisionWorld>(
        &mut self,
        page: &WolfEventPage,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        if self.finished {
            return;
        }
        let mut index = self.route_index;
        if self.follow(
            &page.route,
            page.route_flags,
            None,
            &mut index,
            context,
            host,
        ) && page.route_flags & ROUTE_REPEAT == 0
        {
            self.finished = true;
        }
        self.route_index = index;
    }

    /// Move type "Random": `random % 6` below 4 takes a
    /// random step (route command 16), 4 a step forward,
    /// 5 waits again (the timer back to 0). Steps that cannot
    /// be made do not turn the character, and the timer stays, so it tries
    /// again next frame.
    pub fn move_randomly<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        match host.random() % 6 {
            0..=3 => {
                self.random_step(context, host);
            }
            4 => {
                self.try_step(self.body.facing, false, context);
            }
            _ => self.idle_frames = 0,
        }
    }

    /// Move type "Toward Leader": within 20 half tiles of the
    /// hero (`|dx| + |dy|`), `random % 6` below 4 steps toward the hero
    /// (`Self::step_toward_hero`), 4 takes a random step, 5 a step
    /// forward; farther away, a random step. Not modelled: the shorter way
    /// round on looping maps.
    pub fn move_toward_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let here = self.position();
        let distance = gap(here.x, context.hero.x)
            .abs()
            .saturating_add(gap(here.y, context.hero.y).abs());
        if distance >= TOWARD_HERO_RANGE {
            self.random_step(context, host);
            return;
        }
        match host.random() % 6 {
            0..=3 => {
                self.step_toward_hero(context, host);
            }
            4 => {
                self.random_step(context, host);
            }
            _ => {
                self.try_step(self.body.facing, false, context);
            }
        }
    }

    /// Random Move: a step the setting's random direction
    /// picks ([`random_direction`]), not turning when it cannot be made.
    /// True when a step started.
    fn random_step<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        random_direction(host.random(), context.settings.directions)
            .is_some_and(|direction| self.try_step(direction, false, context))
    }

    /// A step toward the hero (route command 17 and "Toward Leader"),
    /// from the offset `(dx, dy)` of the event's position less
    /// the hero's, in half tiles; none when they are the same. With eight
    /// directions: straight along the one axis that is off, else the
    /// diagonal toward the hero. With four: along the longer axis (a tie
    /// is broken by `random & 1`: 0 favours the horizontal), and if that
    /// step cannot be made, along the other axis when it is off. Each step
    /// turns first, even when it cannot be made. True when a step started.
    fn step_toward_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        let here = self.position();
        let dx = gap(here.x, context.hero.x);
        let dy = gap(here.y, context.hero.y);
        if dx == 0 && dy == 0 {
            return false;
        }
        // The event right of the hero (dx > 0) steps left, below it up.
        let horizontal = if dx < 1 {
            Direction::Right
        } else {
            Direction::Left
        };
        let vertical = if dy < 1 {
            Direction::Down
        } else {
            Direction::Up
        };
        match context.settings.directions {
            8 => {
                let direction = match (dx != 0, dy != 0) {
                    (false, _) => vertical,
                    (true, false) => horizontal,
                    (true, true) => match (dx < 1, dy < 1) {
                        (true, true) => Direction::DownRight,
                        (true, false) => Direction::UpRight,
                        (false, true) => Direction::DownLeft,
                        (false, false) => Direction::UpLeft,
                    },
                };
                self.try_step(direction, true, context)
            }
            4 => {
                let (mut ax, mut ay) = (dx.abs(), dy.abs());
                if ax == ay {
                    if host.random() & 1 == 0 {
                        ax = ax.saturating_add(1);
                    } else {
                        ay = ay.saturating_add(1);
                    }
                }
                let (first, second, second_off) = if ax > ay {
                    (horizontal, vertical, dy != 0)
                } else {
                    (vertical, horizontal, dx != 0)
                };
                self.try_step(first, true, context)
                    || (second_off && self.try_step(second, true, context))
            }
            _ => false,
        }
    }

    /// One frame of the route runner over `commands` from `index`: runs
    /// commands until one ends the frame. True when it reached the end of
    /// the list (`index` back to 0 with "Repeat"); a route ending this way
    /// spends the frame on it, and one ending without "Repeat"
    /// sets the move frequency timer back to 0.
    fn follow<C: CollisionWorld>(
        &mut self,
        commands: &[RouteCommand],
        flags: u8,
        common_event: Option<u32>,
        index: &mut usize,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        loop {
            let Some(command) = commands.get(*index) else {
                if flags & ROUTE_REPEAT != 0 {
                    *index = 0;
                } else {
                    self.idle_frames = 0;
                }
                return true;
            };
            let outcome = self.run(command, flags, common_event, context, host);
            if outcome != Outcome::Retry {
                *index = index.saturating_add(1);
            }
            if outcome != Outcome::Next || self.wait > 0 {
                return false;
            }
        }
    }

    /// Runs `command`.
    #[allow(
        clippy::too_many_lines,
        reason = "a flat match over the route command table, one short arm per command, mirroring Game.exe's dispatch"
    )]
    fn run<C: CollisionWorld>(
        &mut self,
        command: &RouteCommand,
        flags: u8,
        common_event: Option<u32>,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Outcome {
        let arg = |i: usize| command.args.get(i).copied().unwrap_or(0);
        // An argument that is a value: a variable reference is read for the
        // common event that issued the route, at each try. The destination
        // operand of commands 28 / 55 stays `arg(0)`.
        let value = |host: &dyn RouteHost, i: usize| host.value_in(arg(i), common_event);
        let here = (self.body.tile_x, self.body.tile_y);
        let skip = flags & ROUTE_SKIP != 0;
        // The movement commands' end: done with "Skip", or
        // when a step or a jump got under way.
        let moved = |started: bool| {
            if started || skip {
                Outcome::Done
            } else {
                Outcome::Retry
            }
        };
        let done = |done: bool| if done { Outcome::Done } else { Outcome::Retry };
        match command.id {
            route::MOVE_FIRST..=route::MOVE_LAST => {
                let direction = route_direction(command.id, route::MOVE_FIRST);
                done(self.step(direction, flags, context))
            }
            route::FACE_FIRST..=route::FACE_LAST => {
                self.face(route_direction(command.id, route::FACE_FIRST));
                Outcome::Done
            }
            route::RANDOM_MOVE => {
                let started = self.random_step(context, host);
                moved(started)
            }
            route::MOVE_TOWARD_LEADER => {
                let started = self.step_toward_hero(context, host);
                // done once a step got under way, or with "Skip";
                // at the hero's position there is nothing to do.
                if self.position() == context.hero {
                    Outcome::Done
                } else {
                    moved(started)
                }
            }
            route::MOVE_AWAY_FROM_LEADER => {
                let Some(toward) = toward(here, context.leader) else {
                    return Outcome::Done;
                };
                done(self.step(toward.opposite(), flags, context))
            }
            route::STEP_FORWARD => done(self.step(self.body.facing, flags, context)),
            route::JUMP => {
                let (dx, dy) = (value(&*host, 0), value(&*host, 1));
                let step_units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
                let units = (dx.wrapping_mul(step_units), dy.wrapping_mul(step_units));
                let at = self.body.position();
                let target = HalfPoint {
                    x: at.x.wrapping_add(units.0),
                    y: at.y.wrapping_add(units.1),
                };
                moved(self.jump(units, target, context))
            }
            route::JUMP_TO_POSITION => {
                let (x, y) = (value(&*host, 0), value(&*host, 1));
                let at = self.position();
                let units = (
                    x.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.x),
                    y.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.y),
                );
                moved(self.jump(units, HalfPoint::of_tile(x, y), context))
            }
            route::STEP_BACKWARD => {
                let facing = self.body.facing;
                let started = self.step(facing.opposite(), flags, context);
                self.body.facing = facing;
                done(started)
            }
            route::TURN_RIGHT | route::TURN_LEFT => {
                self.turn(command.id == route::TURN_RIGHT);
                Outcome::Done
            }
            route::RANDOM_TURN => {
                // bit 0 set turns left (23), else right (22).
                self.turn(host.random() & 1 == 0);
                Outcome::Done
            }
            route::RANDOM_FACE => {
                let facing = self.body.facing;
                let diagonal = context.settings.diagonal_sprites;
                if let Some(direction) =
                    random_facing(host.random(), context.settings.directions, facing, diagonal)
                {
                    self.face(direction);
                }
                Outcome::Done
            }
            route::FACE_TOWARD_LEADER => {
                self.face_toward(context.hero, context.settings.diagonal_sprites);
                Outcome::Done
            }
            route::FACE_AWAY_FROM_LEADER => {
                if let Some(direction) = toward(here, context.leader) {
                    self.face(direction.opposite());
                }
                Outcome::Done
            }
            route::SET_VARIABLE => {
                host.set_value(arg(0), value(&*host, 1));
                Outcome::Next
            }
            route::ADD_VARIABLE => {
                let sum = value(&*host, 1).wrapping_add(value(&*host, 0));
                host.set_value(arg(0), sum);
                Outcome::Next
            }
            route::SET_MOVE_SPEED => {
                self.move_speed = level(value(&*host, 0));
                Outcome::Next
            }
            route::SET_MOVE_FREQUENCY => {
                self.move_frequency = level(value(&*host, 0));
                Outcome::Next
            }
            route::SET_ANIMATION_FREQUENCY => {
                self.animation_frequency = level(value(&*host, 0));
                self.body.animation_frequency = self.animation_frequency;
                Outcome::Next
            }
            route::OPTION_FIRST..=route::OPTION_LAST => {
                let index = command.id.saturating_sub(route::OPTION_FIRST);
                // Five options, each set by an even command and cleared by the odd one after it.
                let option = [
                    page_options::IDLE_ANIMATION,
                    page_options::WALK_ANIMATION,
                    page_options::FIXED_DIRECTION,
                    page_options::PASS_THROUGH,
                    page_options::ABOVE_CHARACTERS,
                ]
                .get(usize::from(index / 2))
                .copied()
                .unwrap_or(0);
                if index.is_multiple_of(2) {
                    self.options |= option;
                } else {
                    self.options &= !option;
                    if option == page_options::IDLE_ANIMATION {
                        self.reset_idle_animation();
                    }
                }
                Outcome::Next
            }
            route::SET_SPRITE => {
                if let Some(file) = host.character_sprite(value(&*host, 0)) {
                    self.sprite = Some(file);
                }
                Outcome::Next
            }
            route::SET_OPACITY => {
                let opacity = value(&*host, 0).clamp(0, i32::from(u8::MAX));
                self.opacity = u8::try_from(opacity).unwrap_or(OPAQUE);
                Outcome::Next
            }
            route::PLAY_SOUND => {
                host.play_sound(value(&*host, 0));
                Outcome::Next
            }
            route::WAIT => {
                self.wait = u32::try_from(value(&*host, 0)).unwrap_or(0);
                Outcome::Next
            }
            route::HALF_TILE_STEPS => {
                self.step_units = 1;
                self.route_step_units = Some(1);
                self.body.step_units = Some(1);
                Outcome::Next
            }
            route::FULL_TILE_STEPS => {
                self.step_units = 2;
                self.route_step_units = Some(2);
                if self.body.step_units.is_some() {
                    self.body.step_units = Some(2);
                }
                Outcome::Next
            }
            route::PATTERN_1 | route::PATTERN_2 | route::PATTERN_3 => {
                self.pattern = command.id.saturating_sub(route::PATTERN_1);
                Outcome::Next
            }
            route::PATTERN_4 | route::PATTERN_5 => {
                self.pattern = command
                    .id
                    .saturating_sub(route::PATTERN_4)
                    .saturating_add(3);
                Outcome::Next
            }
            route::SET_HEIGHT => {
                self.height = value(&*host, 0);
                Outcome::Next
            }
            route::APPROACH_POSITION | route::APPROACH_EVENT => {
                // Compared in position units, not tiles: with half-tile
                // steps the tile changes a unit before its centre, and CE 40
                // reissues the step until the hero stands on the centre
                // (spec 12.3).
                let goal = if command.id == route::APPROACH_EVENT {
                    // No character to approach is no step (spec 17.1).
                    approach_event_goal(value(&*host, 0), context)
                } else {
                    Some(tile_units((value(&*host, 0), value(&*host, 1))))
                };
                match goal.and_then(|goal| self.approach(goal, context, host)) {
                    None => Outcome::Done,
                    // a step that took ends the command, and
                    // so does "Skip" (flags 2) whatever happened.
                    Some(took) => done(took || skip),
                }
            }
            route::AUTO_MOVE_STRICT
            | route::AUTO_MOVE_POSITION
            | route::AUTO_MOVE_LARGE
            | route::AUTO_MOVE_STRICT_ONCE
            | route::AUTO_MOVE_POSITION_ONCE
            | route::AUTO_MOVE_LARGE_ONCE => {
                let goal = (value(&*host, 0), value(&*host, 1));
                // 159..=161 are 59..=61 that drop their plan after the step.
                let (options, once) = match command.id {
                    route::AUTO_MOVE_STRICT => (0, false),
                    route::AUTO_MOVE_POSITION => (REPLAN, false),
                    route::AUTO_MOVE_LARGE => (REPLAN | LARGE_BUDGET, false),
                    route::AUTO_MOVE_STRICT_ONCE => (0, true),
                    route::AUTO_MOVE_POSITION_ONCE => (REPLAN, true),
                    _ => (REPLAN | LARGE_BUDGET, true),
                };
                self.auto_move(options, once, goal, skip, context, host)
            }
            // Commands the runner has no case for (42, 43, above 58) move on
            // in the same frame.
            _ => Outcome::Next,
        }
    }

    /// Auto Move to `goal` (route commands 59..=61, spec 15):
    /// plans on the command's first try, then follows the plan a step a
    /// try ([`Plan::follow`]), each step made as route command 54 makes it
    /// ([`Self::approach`]). The command ends when the plan is spent. A
    /// goal with no path, or a step that did not take, ends it only under
    /// "Skip"; otherwise the next try plans again or steps again.
    ///
    /// `once` is commands 159..=161 (spec 17.2): the plan is dropped right
    /// after the step, which ends the command like route command 54's
    /// does, so the next run plans again.
    fn auto_move<C: CollisionWorld>(
        &mut self,
        options: u8,
        once: bool,
        goal: (i32, i32),
        skip: bool,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Outcome {
        let tiles = context.map.unit_tiles();
        let at = self.position();
        let mover = Mover {
            id: self
                .event_id
                .map_or(find_path::HERO, |id| i32::try_from(id).unwrap_or(-1)),
            position: (at.x, at.y),
            heading: self.last_direction.unwrap_or(self.body.facing).to_delta(),
            full_hitbox: self.body.full_hitbox,
            eight_directions: context.settings.directions == 8,
            loops: if context.compat.find_path_defaults_to_map_loop {
                context.map_loop
            } else {
                (false, false)
            },
            tiles: &tiles,
            entities: context.entities,
        };
        let planning = self.plan.is_none();
        if planning {
            match Plan::start(&mover, goal, options) {
                Some(plan) => self.plan = Some(plan),
                None => return if skip { Outcome::Done } else { Outcome::Retry },
            }
        }
        let Some(next) = self.plan.as_mut().map(|plan| plan.follow(&mover, planning)) else {
            return Outcome::Retry;
        };
        match next {
            Next::Step(tile) => {
                // a step that did not move the character
                // drops the command under "Skip".
                let took = self.approach(tile_units(tile), context, host) == Some(true);
                if once {
                    self.plan = None;
                    if took || skip {
                        Outcome::Done
                    } else {
                        Outcome::Retry
                    }
                } else if took {
                    Outcome::Retry
                } else if skip {
                    self.plan = None;
                    Outcome::Done
                } else {
                    Outcome::Retry
                }
            }
            Next::Arrive(tile) => {
                self.plan = None;
                let _ = self.approach(tile_units(tile), context, host);
                Outcome::Done
            }
            Next::Turn(direction) => {
                self.plan = None;
                self.face(direction);
                Outcome::Done
            }
        }
    }

    /// A 90-degree turn (route commands 22 / 23).
    fn turn(&mut self, right: bool) {
        let (dx, dy) = self.body.facing.to_delta();
        // Screen y points down: a right turn maps (dx, dy) to (-dy, dx).
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "a direction's delta is -1, 0 or 1, so negating it cannot overflow"
        )]
        let turned = if right {
            Direction::from_delta(-dy, dx)
        } else {
            Direction::from_delta(dy, -dx)
        };
        if let Some(direction) = turned {
            self.face(direction);
        }
    }

    /// A jump by `units` position units (Game.exe's jump for route
    /// command 21, whose steps are multiplied by [`Self::step_units`], and
    /// its jump to a position for 62, `2 * target - position`), landing on tile
    /// `landing`. A real jump turns toward its longer axis (vertical on
    /// ties) unless the direction is fixed, then lands only on a tile that
    /// takes it ([`CollisionWorld::can_land`]); otherwise it stays, turned.
    /// A jump in place checks nothing. Landing moves at once and forgets
    /// the facing saved on start; the jump lasts
    /// `2 * ((isqrt(ux^2 + uy^2) - move speed + 15) / 2)` frames, with
    /// Game.exe's 32-bit arithmetic. True when it landed somewhere else or
    /// its frames are under way, which ends the command.
    fn jump<C: CollisionWorld>(
        &mut self,
        (ux, uy): (i32, i32),
        target: HalfPoint,
        context: &RouteContext<'_, C>,
    ) -> bool {
        if ux != 0 || uy != 0 {
            let facing = if ux.unsigned_abs() > uy.unsigned_abs() {
                if ux < 0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if uy < 0 {
                Direction::Up
            } else {
                Direction::Down
            };
            self.face(facing);
            let mover = LandMover {
                units: self.body.step_units.unwrap_or(contact::STEP_UNITS),
                full_hitbox: self.body.full_hitbox,
            };
            if !context.world.can_land_at(target, mover) {
                return false;
            }
        }
        let moved = target != self.body.position();
        // Half-tile offsets survive the landing (`warp` would snap to the tile).
        self.body.warp_to(target);
        self.saved_facing = None;
        self.idle_frames = 0;
        let squared = ux.wrapping_mul(ux).wrapping_add(uy.wrapping_mul(uy));
        // `cvttsd2si` of the square root: a wrapped negative sum is NaN,
        // which converts to `i32::MIN`.
        let distance = squared.checked_isqrt().unwrap_or(i32::MIN);
        let half = distance
            .wrapping_sub(i32::from(self.move_speed))
            .wrapping_add(JUMP_FRAMES_BASE)
            / 2;
        self.jump = u32::try_from(half.wrapping_mul(2)).unwrap_or(0);
        self.jump_half = u32::try_from(half).unwrap_or(0);
        moved || self.jump > 0
    }

    /// Turns to `direction` unless the direction is fixed; a turn sets the
    /// move frequency timer back to 0 (route commands 8..=15).
    fn face(&mut self, direction: Direction) {
        if !self.has_option(page_options::FIXED_DIRECTION) {
            self.body.facing = direction;
            self.idle_frames = 0;
        }
    }

    /// A one-tile move command: turns and steps. Done when the step started,
    /// or when it cannot and "Skip" is on; otherwise it is retried.
    fn step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        flags: u8,
        context: &RouteContext<'_, C>,
    ) -> bool {
        self.try_step(direction, true, context) || flags & ROUTE_SKIP != 0
    }

    /// A step toward `direction` (Game.exe's step functions): with
    /// `turn_first` (their argument 1, the move
    /// commands) the character turns before the test, so it turns even when
    /// the step cannot be made; without (random moves and steps forward) it
    /// turns only with the step. A step that starts resets the move
    /// frequency timer. A refused `turn_first` step still turns the
    /// character toward it and keeps its walk cycle going, so it walks in
    /// place against the obstacle; the cycle runs on in the frame's
    /// animation update, once (Game.exe leaves the accumulator alone, and
    /// the timer keeps counting). A refused step without `turn_first`
    /// changes nothing. True when it started.
    fn try_step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        turn_first: bool,
        context: &RouteContext<'_, C>,
    ) -> bool {
        // Resolved once, from the facing before the step: with 4-direction sheets a diagonal
        // step never faces a diagonal.
        let facing =
            direction.resolve_step_facing(self.body.facing, context.settings.diagonal_sprites);
        if turn_first {
            self.face(facing);
        }
        let duration = self.step_ticks();
        // A pass-through character is held by the map's edge only.
        let started = if self.has_option(page_options::PASS_THROUGH) {
            let world = PassThrough {
                world: context.world,
            };
            self.body.begin_step(direction, duration, &world)
        } else {
            self.body.begin_step(direction, duration, context.world)
        };
        if started {
            self.face(facing);
            self.idle_frames = 0;
        } else if turn_first {
            self.face(facing);
            self.pushing = true;
        }
        self.record_step(direction, started);
        started
    }

    /// Notes the step toward `direction` that was tried, for the touch
    /// check, and its direction when it started.
    fn record_step(&mut self, direction: Direction, started: bool) {
        let units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
        self.attempt = Some(StepAttempt {
            target: self.shifted_point(self.body.position().toward_units(direction, units)),
            refused: !started,
        });
        if started {
            self.last_direction = Some(direction);
        }
    }

    /// Whether the step toward `direction` from the position `at` is open
    /// to this character (`CanMove`).
    fn can_step_from<C: CollisionWorld>(
        &self,
        at: HalfPoint,
        direction: Direction,
        context: &RouteContext<'_, C>,
    ) -> bool {
        if self.has_option(page_options::PASS_THROUGH) {
            let world = PassThrough {
                world: context.world,
            };
            self.body.step_open_from(at, direction, &world)
        } else {
            self.body.step_open_from(at, direction, context.world)
        }
    }

    /// Route commands 53 and 54 (spec 12.3 and 17.1): one step
    /// toward `goal`, in position units, by the setting "Character
    /// Movement Direction". `None` when the character is on the goal;
    /// otherwise whether the step took (the setting being neither 4 nor 8,
    /// it never does).
    fn approach<C: CollisionWorld>(
        &mut self,
        goal: (i32, i32),
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Option<bool> {
        let at = self.position();
        let (width, height) = (context.map.map.width, context.map.map.height);
        let extent = |tiles: u32| i32::try_from(tiles).unwrap_or(i32::MAX).wrapping_mul(2);
        let difference = |here: i32, goal: i32, looping: bool, tiles: u32| {
            let delta = here.wrapping_sub(goal);
            let mut best = delta;
            if looping {
                let size = extent(tiles);
                let candidates = [
                    here.wrapping_sub(size).wrapping_sub(goal),
                    here.wrapping_add(size).wrapping_sub(goal),
                ];
                for candidate in candidates {
                    if candidate.unsigned_abs() < best.unsigned_abs() {
                        best = candidate;
                    }
                }
            }
            best
        };
        let dx = difference(at.x, goal.0, context.map_loop.0, width);
        let dy = difference(at.y, goal.1, context.map_loop.1, height);
        if dx == 0 && dy == 0 {
            return None;
        }
        Some(match context.settings.directions {
            8 => {
                let direction = match (dx.signum(), dy.signum()) {
                    (-1, 1) => Direction::UpRight,
                    (-1, -1) => Direction::DownRight,
                    (1, 1) => Direction::UpLeft,
                    (1, -1) => Direction::DownLeft,
                    (-1, _) => Direction::Right,
                    (1, _) => Direction::Left,
                    (_, -1) => Direction::Down,
                    _ => Direction::Up,
                };
                match direction.components() {
                    Some((side, vertical)) => {
                        self.step_diagonal(direction, side, vertical, context)
                    }
                    None => self.try_step(direction, true, context),
                }
            }
            4 => {
                // The longer axis first, a tie by the roll's parity; the
                // other axis when that step cannot be made.
                let (mut along_x, mut along_y) = (dx.unsigned_abs(), dy.unsigned_abs());
                if along_x == along_y {
                    if host.random() & 1 == 0 {
                        along_x = along_x.saturating_add(1);
                    } else {
                        along_y = along_y.saturating_add(1);
                    }
                }
                let horizontal = if dx < 1 {
                    Direction::Right
                } else {
                    Direction::Left
                };
                let vertical = if dy < 1 {
                    Direction::Down
                } else {
                    Direction::Up
                };
                let (first, second, second_off) = if along_x <= along_y {
                    (vertical, horizontal, dx != 0)
                } else {
                    (horizontal, vertical, dy != 0)
                };
                self.try_step(first, true, context)
                    || (second_off && self.try_step(second, true, context))
            }
            _ => false,
        })
    }

    /// A diagonal step of the approach
    /// (spec 12.4) toward `direction`, made of `side` and
    /// `vertical`: taken when the four cardinal steps around it are open;
    /// otherwise the character slides along one axis, the vertical one
    /// unless that was its last step. True when a step started.
    fn step_diagonal<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        side: Direction,
        vertical: Direction,
        context: &RouteContext<'_, C>,
    ) -> bool {
        // The turn comes first, as a cardinal step's does: with diagonal
        // sprites the diagonal, else the vertical part, or the side when
        // the character faces the opposite one.
        self.face(if context.settings.diagonal_sprites {
            direction
        } else if self.body.facing == side.opposite() {
            side
        } else {
            vertical
        });
        let units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
        let at = self.body.position();
        let toward = |from: HalfPoint, direction: Direction| from.toward_units(direction, units);
        let open = |from, direction| self.can_step_from(from, direction, context);
        let clear = open(at, vertical)
            && open(toward(at, vertical), side)
            && open(at, side)
            && open(toward(at, side), vertical);
        if clear {
            let started = self
                .body
                .begin_step_to(toward(at, direction), self.step_ticks());
            self.record_step(direction, started);
            return started;
        }
        let slide = if self.last_direction != Some(vertical) && open(at, vertical) {
            Some(vertical)
        } else if open(at, side) {
            Some(side)
        } else if open(at, vertical) {
            Some(vertical)
        } else {
            None
        };
        match slide {
            Some(axis) => self.try_step(axis, true, context),
            None => {
                self.record_step(direction, false);
                false
            }
        }
    }

    /// Ticks a whole-tile step takes at the character's move speed.
    fn step_ticks(&self) -> u8 {
        self.body.step_ticks_at(self.move_speed)
    }
}

/// The position of tile `tile`, in position units.
fn tile_units((x, y): (i32, i32)) -> (i32, i32) {
    (
        x.wrapping_mul(UNITS_PER_TILE),
        y.wrapping_mul(UNITS_PER_TILE),
    )
}

/// Route command 53's goal in position units (mode 1, spec
/// 17.1, 22): the position of the map event `id`, of the hero for `-2`
/// (the leader's) or of the party follower `-3 - id` for `-3` and below,
/// each axis one unit on when the character's pixel fraction is a quarter
/// of the tile size or more (both axes read the x fraction).
/// `None` for a map with no events (tested before the id, so for the hero
/// too), `-1`, a follower the party does not have and an event the map does
/// not have, which end the command like a step that is not needed.
fn approach_event_goal<C>(id: i32, context: &RouteContext<'_, C>) -> Option<(i32, i32)> {
    if !context.entities.iter().any(|entity| entity.id >= 0) {
        return None;
    }
    let (x, y, fraction) = match id {
        find_path::HERO => {
            let fraction = context
                .entities
                .iter()
                .find(|entity| entity.id == find_path::HERO)
                .map_or(0, |entity| entity.fraction);
            (context.hero.x, context.hero.y, fraction)
        }
        0.. => {
            let event = context.entities.iter().find(|entity| entity.id == id)?;
            (event.half.0, event.half.1, event.fraction)
        }
        ..=-3 => {
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "`id` is at most -3 in this arm, so `-3 - id` is between 0 and `i32::MAX - 2`"
            )]
            let index = usize::try_from(-3 - id).ok()?;
            let follower = context.followers.get(index)?;
            let at = follower.target_position();
            (at.x, at.y, follower_fraction(follower, context.tile_size))
        }
        _ => return None,
    };
    let threshold = context.tile_size / FRACTION_ROUNDS_UP_DIVISOR;
    let round = i32::from(fraction >= threshold);
    Some((x.wrapping_add(round), y.wrapping_add(round)))
}

/// The pixels a follower is past its position: how far its step under way
/// has come over one position unit, 0 at rest.
fn follower_fraction(follower: &Follower, tile_size: i32) -> i32 {
    if !follower.is_moving {
        return 0;
    }
    i32::from(follower.step_progress)
        .wrapping_mul(tile_size / UNITS_PER_TILE)
        .checked_div(i32::from(follower.step_duration.max(1)))
        .unwrap_or(0)
}

/// Random Move's direction from the raw value `roll`: with
/// eight directions `roll & 7` picks one of the eight move commands' (down,
/// left, right, up, then the diagonals), with four `roll & 3` one of the
/// first four; with any other setting none.
fn random_direction(roll: u32, directions: u8) -> Option<Direction> {
    let mask = match directions {
        8 => 7,
        4 => 3,
        _ => return None,
    };
    ROUTE_DIRECTIONS
        .get(usize::try_from(roll & mask).ok()?)
        .copied()
}

/// Random Face's facing from the raw value `roll`, for a
/// character facing `facing`: `roll & 7` (eight directions) or `roll & 3`
/// (four) picks up, right, left, down, then (eight only) down-left,
/// down-right, up-left, up-right; without diagonal sprites those fall back
/// to a straight facing as [`EventActor::face_toward`] does. Any other
/// setting: none.
fn random_facing(
    roll: u32,
    directions: u8,
    facing: Direction,
    diagonal: bool,
) -> Option<Direction> {
    const STRAIGHT: [Direction; 4] = [
        Direction::Up,
        Direction::Right,
        Direction::Left,
        Direction::Down,
    ];
    let pick = match directions {
        8 => roll & 7,
        4 => roll & 3,
        _ => return None,
    };
    let fallback = |diagonal_facing, side: Direction, vertical| {
        if diagonal {
            diagonal_facing
        } else if facing == side.opposite() {
            side
        } else {
            vertical
        }
    };
    Some(match pick {
        4 => fallback(Direction::DownLeft, Direction::Left, Direction::Down),
        5 => fallback(Direction::DownRight, Direction::Right, Direction::Down),
        6 => fallback(Direction::UpLeft, Direction::Left, Direction::Up),
        7 => fallback(Direction::UpRight, Direction::Right, Direction::Up),
        n => *STRAIGHT.get(usize::try_from(n).ok()?)?,
    })
}

/// The direction of the movement or turn command `id`, `first` being the first command of its
/// range of eight (the arm that calls this matches that range).
fn route_direction(id: u8, first: u8) -> Direction {
    ROUTE_DIRECTIONS
        .get(usize::from(id.saturating_sub(first)))
        .copied()
        .unwrap_or_default()
}

/// A route setting value clamped to `0..=6`.
fn level(value: i32) -> u8 {
    u8::try_from(value.clamp(0, 6)).unwrap_or(3)
}

/// The cardinal direction from `from` toward `to` along the longer axis
/// (vertical on ties); `None` when they are the same tile. Provisional:
/// the axis choice is not confirmed in Game.exe.
fn toward(from: (i32, i32), to: (i32, i32)) -> Option<Direction> {
    let dx = gap(to.0, from.0);
    let dy = gap(to.1, from.1);
    if dx == 0 && dy == 0 {
        None
    } else if dx.abs() > dy.abs() {
        Some(if dx > 0 {
            Direction::Right
        } else {
            Direction::Left
        })
    } else {
        Some(if dy > 0 {
            Direction::Down
        } else {
            Direction::Up
        })
    }
}

#[cfg(test)]
mod tests;
