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
    idle_pattern, next_cycle_index,
};
use crate::character_effect::CharacterEffects;
use crate::character_path::{LARGE_BUDGET, Mover, Next, Plan, REPLAN};
use crate::collision::{CollisionWorld, MapCollision, PassThrough};
use crate::contact::{self, HalfPoint, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::find_path::{self, Entity};
use crate::follower::Follower;
use crate::player::Player;
use crate::system_info::FIND_PATH_LOOP_VERSION;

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
    pub target: RouteTarget,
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

/// Route command IDs (the editor's table order).
pub mod route {
    /// `0..=7`: move down, left, right, up, down-left, down-right, up-left,
    /// up-right.
    pub const MOVE_FIRST: u8 = 0;
    pub const MOVE_LAST: u8 = 7;
    /// `8..=15`: face, same order.
    pub const FACE_FIRST: u8 = 8;
    pub const FACE_LAST: u8 = 15;
    /// A step in a random direction.
    pub const RANDOM_MOVE: u8 = 16;
    pub const MOVE_TOWARD_LEADER: u8 = 17;
    pub const MOVE_AWAY_FROM_LEADER: u8 = 18;
    pub const STEP_FORWARD: u8 = 19;
    pub const STEP_BACKWARD: u8 = 20;
    /// Jump `args[0]` steps right and `args[1]` down (negative: left, up).
    pub const JUMP: u8 = 21;
    pub const TURN_RIGHT: u8 = 22;
    pub const TURN_LEFT: u8 = 23;
    /// A right or left turn, at random.
    pub const RANDOM_TURN: u8 = 24;
    /// Face a random direction.
    pub const RANDOM_FACE: u8 = 25;
    /// Face the hero.
    pub const FACE_TOWARD_LEADER: u8 = 26;
    pub const FACE_AWAY_FROM_LEADER: u8 = 27;
    /// Variable `args[0]` = value of `args[1]`.
    pub const SET_VARIABLE: u8 = 28;
    pub const SET_MOVE_SPEED: u8 = 29;
    pub const SET_MOVE_FREQUENCY: u8 = 30;
    pub const SET_ANIMATION_FREQUENCY: u8 = 31;
    /// `32..=41`: idle animation on / off, walk animation on / off, fixed
    /// direction on / off, pass-through on / off, above characters on / off.
    pub const OPTION_FIRST: u8 = 32;
    pub const OPTION_LAST: u8 = 41;
    /// The sprite of row `args[0]` of `SysDataBase` "Character Sprites".
    pub const SET_SPRITE: u8 = 44;
    /// Opacity `args[0]`, clamped to `0..=255`.
    pub const SET_OPACITY: u8 = 45;
    /// Row `args[0]` of the SE list.
    pub const PLAY_SOUND: u8 = 46;
    pub const WAIT: u8 = 47;
    /// Steps of one position unit (half a tile).
    pub const HALF_TILE_STEPS: u8 = 48;
    /// Steps of two position units (a tile).
    pub const FULL_TILE_STEPS: u8 = 49;
    /// Animation patterns 1, 2, 3 (columns 0, 1, 2).
    pub const PATTERN_1: u8 = 50;
    pub const PATTERN_2: u8 = 51;
    pub const PATTERN_3: u8 = 52;
    /// One step toward a position.
    pub const APPROACH_POSITION: u8 = 54;
    /// Variable `args[0]` += value of `args[1]`.
    pub const ADD_VARIABLE: u8 = 55;
    /// Animation patterns 4, 5 (columns 3, 4).
    pub const PATTERN_4: u8 = 56;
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
    pub const AUTO_MOVE_POSITION_ONCE: u8 = 160;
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
    let value = i64::from(start) * i64::from(remaining) / i64::from(total.max(1));
    u8::try_from(value.clamp(0, i64::from(OPAQUE))).unwrap_or(OPAQUE)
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
}

impl Default for CharacterSettings {
    /// Four directions and no diagonal sprites, until the host sets
    /// Game.dat's.
    fn default() -> Self {
        Self {
            diagonal_sprites: false,
            directions: 4,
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
    pub settings: CharacterSettings,
    /// Whether the map wraps on its x / y axis, which approach coordinates (route command 54) go
    /// the short way round.
    pub map_loop: (bool, bool),
    /// `Game.dat`'s adjusted version ([`crate::SystemInfo::adjusted_version`]):
    /// below [`FIND_PATH_LOOP_VERSION`] Auto Move plans without the map's
    /// loops.
    pub adjusted_version: i32,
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
    pub animation_frequency: u8,
    pub move_speed: u8,
    pub move_frequency: u8,
    /// Opacity `0..=255`: the page's, or route command 45's.
    pub opacity: u8,
    /// Sheet column drawn at rest without idle animation: the
    /// page's frame, or a pattern route command's (50..=52, 56, 57).
    pub pattern: u8,
    /// Height off the ground (route command 58): drawn as a
    /// [`Self::lift`], and shrinking the shadow.
    pub height: i32,
    /// Position units per step (see [`DEFAULT_STEP_UNITS`]).
    pub step_units: i32,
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
    pub refused: bool,
}

impl EventActor {
    /// `event` at rest on its map position; its page is chosen later with
    /// [`Self::show_page`].
    pub fn new(event: &WolfMapEvent) -> Self {
        Self {
            event_id: Some(event.id),
            body: Player::new(event.x, event.y),
            move_frequency: 3,
            ..Self::hero()
        }
    }

    /// The hero's settings, for its forced routes: the
    /// [`crate::EventRunner`] swaps the player in as the body while one
    /// runs. Provisional: move speed 3 (the hero's 8-tick walk) and move
    /// frequency 0 (every frame); Game.exe's defaults for the hero were not
    /// confirmed.
    pub fn hero() -> Self {
        Self {
            event_id: None,
            body: Player::new(0, 0),
            page: None,
            options: 0,
            animation_frequency: 3,
            move_speed: 3,
            move_frequency: 0,
            opacity: OPAQUE,
            pattern: 1,
            height: 0,
            step_units: DEFAULT_STEP_UNITS,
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
            self.sprite = None;
        }
    }

    pub fn has_option(&self, option: u8) -> bool {
        self.options & option != 0
    }

    /// The sheet drawn for `page`: route command 44's, else the page's.
    pub fn sprite_name<'p>(&'p self, page: &'p WolfEventPage) -> &'p str {
        self.sprite
            .as_deref()
            .unwrap_or_else(|| page.graphic_name.as_str())
    }

    /// Places the event half a tile up / left as `page` asks. The map load
    /// does it for the page shown then; [`Self::show_page`] does it again
    /// for a page shown later. Game.exe's exact rule for the later pages is
    /// not confirmed: this follows what the v200 captures show (a page with
    /// "Half-Tile Up" shown after the load is drawn half a tile up).
    pub fn place(&mut self, page: Option<&WolfEventPage>) {
        let at = contact::placed(0, 0, page);
        self.shift = (-at.x, -at.y);
    }

    /// Takes the shift of `page`, a page shown after the load. An event
    /// command 130 moved keeps its position: its body moves with the shift
    /// change. Which of the two Game.exe does for a moved event is not
    /// confirmed.
    fn refresh_shift(&mut self, page: &WolfEventPage) {
        let before = self.shift;
        self.place(Some(page));
        if self.moved {
            let (dx, dy) = (self.shift.0 - before.0, self.shift.1 - before.1);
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
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        self.render_position_at(tile_size, 0.0)
    }

    /// [`Self::render_position`] a fraction `alpha` (`0.0..=1.0`, clamped) of a tick after the
    /// last one ([`Player::render_position_at`]).
    pub fn render_position_at(&self, tile_size: f32, alpha: f32) -> (f32, f32) {
        let (x, y) = self.body.render_position_at(tile_size, alpha);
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
        let divisor = if tile_size > 0 { 160 / tile_size } else { 0 };
        let arc = if divisor > 0 {
            delta.wrapping_mul(3) / divisor
        } else {
            0
        };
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
            return idle_pattern(1, self.body.cycle_index);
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
        let dx = i64::from(here.x) - i64::from(hero.x);
        let dy = i64::from(here.y) - i64::from(hero.y);
        if (dx == 0 && dy == 0) || self.has_option(page_options::FIXED_DIRECTION) {
            return;
        }
        let (ax, ay) = (dx.abs(), dy.abs());
        let facing = self.body.facing;
        self.body.facing = if ax > 0 && ay > 0 && 3 * ax >= ay && 3 * ay >= ax {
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
        let step = context.frame_step.max(1);
        if std::mem::take(&mut self.pushing) && self.at_rest() {
            self.update_pushing_animation(step);
        }
        if self.body.is_moving && !self.body.advance_step_by(step) {
            return;
        }
        if self.jump > 0 {
            self.jump = self.jump.saturating_sub(step);
            if self.jump > 0 {
                return;
            }
        }
        if self.wait > 0 {
            self.wait = self.wait.saturating_sub(step);
            return;
        }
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
            self.body.cycle_index = next_cycle_index(self.body.cycle_index);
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
            self.body.cycle_index = next_cycle_index(self.body.cycle_index);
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
    /// ([`Self::step_toward_hero`]), 4 takes a random step, 5 a step
    /// forward; farther away, a random step. Not modelled: the shorter way
    /// round on looping maps.
    pub fn move_toward_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let here = self.position();
        let distance = (i64::from(here.x) - i64::from(context.hero.x)).abs()
            + (i64::from(here.y) - i64::from(context.hero.y)).abs();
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
        let dx = i64::from(here.x) - i64::from(context.hero.x);
        let dy = i64::from(here.y) - i64::from(context.hero.y);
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
                        ax += 1;
                    } else {
                        ay += 1;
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
                *index += 1;
            }
            if outcome != Outcome::Next || self.wait > 0 {
                return false;
            }
        }
    }

    /// Runs `command`.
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
                let direction = ROUTE_DIRECTIONS[usize::from(command.id - route::MOVE_FIRST)];
                done(self.step(direction, flags, context))
            }
            route::FACE_FIRST..=route::FACE_LAST => {
                self.face(ROUTE_DIRECTIONS[usize::from(command.id - route::FACE_FIRST)]);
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
                let units = (
                    dx.wrapping_mul(self.step_units),
                    dy.wrapping_mul(self.step_units),
                );
                let landing = (here.0.wrapping_add(dx), here.1.wrapping_add(dy));
                moved(self.jump(units, landing, context))
            }
            route::JUMP_TO_POSITION => {
                let (x, y) = (value(&*host, 0), value(&*host, 1));
                let at = self.position();
                let units = (
                    x.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.x),
                    y.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.y),
                );
                moved(self.jump(units, (x, y), context))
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
                let index = command.id - route::OPTION_FIRST;
                let option = [
                    page_options::IDLE_ANIMATION,
                    page_options::WALK_ANIMATION,
                    page_options::FIXED_DIRECTION,
                    page_options::PASS_THROUGH,
                    page_options::ABOVE_CHARACTERS,
                ][usize::from(index / 2)];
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
                Outcome::Next
            }
            route::FULL_TILE_STEPS => {
                self.step_units = 2;
                Outcome::Next
            }
            route::PATTERN_1 | route::PATTERN_2 | route::PATTERN_3 => {
                self.pattern = command.id - route::PATTERN_1;
                Outcome::Next
            }
            route::PATTERN_4 | route::PATTERN_5 => {
                self.pattern = command.id - route::PATTERN_4 + 3;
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
            loops: if context.adjusted_version >= FIND_PATH_LOOP_VERSION {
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
        (x, y): (i32, i32),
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
            if !context.world.can_land(x, y) {
                return false;
            }
        }
        let moved = (x, y) != (self.body.tile_x, self.body.tile_y);
        if ux == 0 && uy == 0 {
            // Nowhere to go: the character lands where it stands, half-tile
            // offset included (`warp` alone would snap it to its tile).
            self.body.warp_to(self.body.position());
        } else {
            self.body.warp(x, y);
        }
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
        if turn_first {
            self.face(direction);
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
            self.face(direction);
            self.idle_frames = 0;
        } else if turn_first {
            self.face(direction);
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
                        along_x += 1;
                    } else {
                        along_y += 1;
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
    i32::from(follower.step_progress) * (tile_size / UNITS_PER_TILE)
        / i32::from(follower.step_duration.max(1))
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
        n => STRAIGHT[usize::try_from(n).ok()?],
    })
}

/// A route setting value clamped to `0..=6`.
fn level(value: i32) -> u8 {
    u8::try_from(value.clamp(0, 6)).unwrap_or(3)
}

/// The cardinal direction from `from` toward `to` along the longer axis
/// (vertical on ties); `None` when they are the same tile. Provisional:
/// the axis choice is not confirmed in Game.exe.
fn toward(from: (i32, i32), to: (i32, i32)) -> Option<Direction> {
    let dx = i64::from(to.0) - i64::from(from.0);
    let dy = i64::from(to.1) - i64::from(from.1);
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
mod tests {
    use super::*;
    use crate::collision::{Occupant, UnitOccupants};
    use crate::system_info::LATEST_ADJUSTED_VERSION;
    use crate::test_support::{map, test_event, tileset};
    use pretty_assertions::assert_eq;
    use wolf_parsers::WolfMap;
    use wolf_parsers::WolfTileSet;
    use wolf_parsers::tileset::passability::ALL_BLOCKED;

    /// A 9 x 9 open floor with a wall at (4, 4).
    fn floor() -> (WolfMap, WolfTileSet) {
        let mut tiles = vec![0; 81];
        tiles[4 * 9 + 4] = 1;
        (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
    }

    #[test]
    fn render_position_at_interpolates_sub_tick_movement() {
        let event = test_event(0, 2, 3, 0, Vec::new());
        let mut actor = EventActor::new(&event);
        actor.body.begin_step_to(HalfPoint::of_tile(3, 3), 8);
        actor.body.advance_step_by(2);
        assert_eq!(actor.render_position(32.0), (72.0, 96.0));
        for (alpha, x) in [
            (0.0, 72.0),
            (0.25, 73.0),
            (0.5, 74.0),
            (0.75, 75.0),
            (1.0, 76.0),
        ] {
            assert_eq!(actor.render_position_at(32.0, alpha), (x, 96.0), "{alpha}");
        }
        // The half-tile shift of the event is applied to the interpolated position too.
        actor.shift = (1, 0);
        // One unit of shift is a half tile: 16 pixels at 32-pixel tiles.
        assert_eq!(actor.render_position_at(32.0, 0.5), (74.0 - 16.0, 96.0));
    }

    fn cmd(id: u8, args: &[i32]) -> RouteCommand {
        RouteCommand {
            id,
            args: args.to_vec(),
        }
    }

    /// An event at `(x, y)` whose page runs `route` with `flags`, every
    /// frame (move frequency 0).
    fn walker(x: i32, y: i32, route: Vec<RouteCommand>, flags: u8) -> (WolfMapEvent, EventActor) {
        let mut event = test_event(0, x, y, 0, Vec::new());
        let page = &mut event.pages[0];
        page.graphic_name = wolf_parsers::WolfString::new("CharaChip/Npc.png");
        (page.move_type, page.route, page.route_flags) = (MOVE_TYPE_CUSTOM, route, flags);
        page.movement_settings = [3, 3, 0];
        let mut actor = EventActor::new(&event);
        actor.show_page(Some(0), event.pages.first());
        (event, actor)
    }

    fn run(actor: &mut EventActor, event: &WolfMapEvent, leader: (i32, i32), ticks: usize) {
        run_with(actor, event, leader, ticks, &mut DetachedHost);
    }

    fn context<'a>(
        tiles: &'a MapCollision<'a>,
        leader: (i32, i32),
    ) -> RouteContext<'a, MapCollision<'a>> {
        RouteContext {
            map: tiles,
            world: tiles,
            leader,
            hero: HalfPoint::of_tile(leader.0, leader.1),
            settings: CharacterSettings::default(),
            map_loop: (false, false),
            adjusted_version: LATEST_ADJUSTED_VERSION,
            entities: &[],
            frame_step: 1,
            tile_size: 32,
            followers: &[],
        }
    }

    fn run_with(
        actor: &mut EventActor,
        event: &WolfMapEvent,
        leader: (i32, i32),
        ticks: usize,
        host: &mut impl RouteHost,
    ) {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, leader);
        for _ in 0..ticks {
            actor.tick(&event.pages[0], &context, host, true);
        }
    }

    fn at(actor: &EventActor) -> (i32, i32) {
        (actor.body.tile_x, actor.body.tile_y)
    }

    #[test]
    fn faces_the_leader_every_other_frame() {
        // Menu Man and Taiga: "Face Toward Leader", repeat + skip. The
        // facing command ends the frame, and the end of the list takes the
        // next one: the route turns every second frame.
        let (event, mut actor) = walker(4, 2, vec![cmd(26, &[])], 0x03);
        for (leader, facing) in [
            ((4, 6), Direction::Down),
            ((1, 2), Direction::Left),
            ((8, 3), Direction::Right),
            ((4, 0), Direction::Up),
        ] {
            run(&mut actor, &event, leader, 1);
            assert_eq!(actor.body.facing, facing, "leader at {leader:?}");
            assert_eq!(at(&actor), (4, 2), "never moves");
            run(&mut actor, &event, (4, 6), 1);
            assert_eq!(actor.body.facing, facing, "the frame at the end");
        }
    }

    #[test]
    fn moves_take_move_speed_ticks_and_routes_repeat() {
        // Right, then left, repeating: at speed 3 each step takes 8 ticks.
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(1, &[])], ROUTE_REPEAT);
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving);
        assert_eq!(actor.body.facing, Direction::Right);
        run(&mut actor, &event, (8, 8), 8);
        assert_eq!(at(&actor), (2, 1));
        assert_eq!(actor.body.facing, Direction::Left, "next step began");
        run(&mut actor, &event, (8, 8), 8);
        assert_eq!(at(&actor), (1, 1));
        // Arrived with the index at the end: that frame starts over,
        // and the step right begins on the next.
        assert!(!actor.body.is_moving);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.target_x, 2);
        run(&mut actor, &event, (8, 8), 8);
        assert_eq!(at(&actor), (2, 1), "started over");
    }

    #[test]
    fn blocked_moves_wait_unless_skipped() {
        // (4, 4) is a wall: moving right from (3, 4) is impossible.
        let route = vec![cmd(2, &[]), cmd(3, &[])];
        let (event, mut actor) = walker(3, 4, route.clone(), 0);
        run(&mut actor, &event, (8, 8), 20);
        assert_eq!((at(&actor), actor.body.is_moving), ((3, 4), false), "stuck");
        let (event, mut actor) = walker(3, 4, route, ROUTE_SKIP);
        run(&mut actor, &event, (8, 8), 2);
        assert_eq!(
            (actor.body.target_x, actor.body.target_y),
            (3, 3),
            "skipped to up"
        );
    }

    #[test]
    fn waits_count_frames() {
        // "Wait 5" in a page's route: the character step counts it down before the
        // runner looks, so the next command runs on the fifth frame after.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[5]), cmd(3, &[])], 0);
        run(&mut actor, &event, (8, 8), 5);
        assert!(!actor.body.is_moving);
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving);
    }

    /// Ticks `actor` `ticks` times at a frame step of `frame_step`.
    fn run_stepping(actor: &mut EventActor, event: &WolfMapEvent, frame_step: u32, ticks: usize) {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = RouteContext {
            frame_step,
            ..context(&tiles, (8, 8))
        };
        for _ in 0..ticks {
            actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
        }
    }

    #[test]
    fn steps_and_route_waits_count_by_the_frame_step() {
        // at 30 frames a second a step
        // gets twice the progress a frame and a wait drops two frames.
        // Speed 3: 8 ticks a step at the full rate, 4 at a step of 2.
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
        run_stepping(&mut actor, &event, 2, 1 + 3);
        assert!(actor.body.is_moving, "three of four progress ticks");
        run_stepping(&mut actor, &event, 2, 1);
        assert_eq!(at(&actor), (2, 1), "arrived");
        // "Wait 5" runs the next command on the 6th frame at the full rate
        // (above), on the 4th at a step of 2.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[5]), cmd(3, &[])], 0);
        run_stepping(&mut actor, &event, 2, 3);
        assert!(!actor.body.is_moving);
        run_stepping(&mut actor, &event, 2, 1);
        assert!(actor.body.is_moving);
    }

    #[test]
    fn auto_move_walks_around_walls_to_the_goal() {
        // From (4, 6) to (4, 2): the wall at (4, 4) forces a detour.
        let (event, mut actor) = walker(4, 6, vec![cmd(60, &[4, 2]), cmd(9, &[])], 0);
        run(&mut actor, &event, (0, 0), 6 * 8 + 2);
        assert_eq!(at(&actor), (4, 2));
        assert_eq!(actor.body.facing, Direction::Left, "then the next command");
    }

    #[test]
    fn auto_move_goes_around_a_character_in_the_way() {
        // The tiles are open, but a character stands on the tile to the
        // right: the path search sees it (`UnitOccupants`), so the actor
        // leaves by another side instead of pushing against it.
        let (event, mut actor) = walker(1, 1, vec![cmd(60, &[3, 1])], 0);
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let occupants = [Occupant {
            at: HalfPoint::of_tile(2, 1),
            full_hitbox: true,
            has_graphic: true,
            is_hero: false,
        }];
        let world = UnitOccupants {
            world: &tiles,
            occupants: &occupants,
            mover_is_hero: false,
            mover_has_graphic: true,
        };
        let entities = [blocker_entity((2, 1))];
        let context = RouteContext {
            map: &tiles,
            world: &world,
            leader: (8, 8),
            hero: HalfPoint::of_tile(8, 8),
            settings: CharacterSettings::default(),
            map_loop: (false, false),
            adjusted_version: LATEST_ADJUSTED_VERSION,
            entities: &entities,
            frame_step: 1,
            tile_size: 32,
            followers: &[],
        };
        actor.body.step_units = Some(contact::STEP_UNITS);
        assert_ne!(actor.body.facing, Direction::Right);
        for _ in 0..4 {
            actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
        }
        assert!(actor.body.is_moving, "a detour is under way");
        assert_ne!(actor.body.facing, Direction::Right);
        assert_ne!((actor.body.target_x, actor.body.target_y), (2, 1));
    }

    #[test]
    fn auto_move_completes_half_tile_traversal_before_turning_corners() {
        // An L-corner: the wall at (2, 2) sits below (2, 1). From (2, 1) to
        // (1, 2) the actor must reach (1, 1) before turning down; turning
        // down at (1.5, 1) would clip the wall at (2, 2).
        let mut tiles = vec![0; 81];
        tiles[2 * 9 + 2] = 1;
        let (m, t) = (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]));
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let (event, mut actor) = walker(2, 1, vec![cmd(60, &[1, 2])], 0);
        // Half-tile steps (one position unit each).
        actor.body.step_units = Some(1);

        let mut visited = Vec::new();
        for _ in 0..200 {
            if at(&actor) == (1, 2) && actor.body.half == (0, 0) {
                break;
            }
            actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
            visited.push((actor.body.tile_x, actor.body.tile_y, actor.body.half));
        }
        assert_eq!(
            (at(&actor), actor.body.half),
            ((1, 2), (0, 0)),
            "arrives cleanly at (1, 2): {visited:?}"
        );
    }

    /// A standing character on tile `(x, y)` as the path search sees it.
    fn blocker_entity((x, y): (i32, i32)) -> Entity {
        Entity {
            id: 99,
            half: (x * 2, y * 2),
            hidden: false,
            pass_through: false,
            has_graphic: true,
            full_hitbox: false,
            fraction: 0,
        }
    }

    /// A one-tile-wide corridor along row 4 of a 9x9 map (walls above and
    /// below), so no detour exists round a character standing in it.
    fn corridor() -> (WolfMap, WolfTileSet) {
        let mut tiles = vec![0; 81];
        for x in 0..9 {
            tiles[3 * 9 + x] = 1;
            tiles[5 * 9 + x] = 1;
        }
        (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
    }

    /// Ticks `actor` `ticks` times with a character standing on tile
    /// `blocker` (none when `None`), recording its tile and half-tile offset
    /// after each tick.
    fn run_blocked(
        actor: &mut EventActor,
        event: &WolfMapEvent,
        tiles: &MapCollision<'_>,
        blocker: Option<(i32, i32)>,
        ticks: usize,
    ) -> Vec<((i32, i32), (i32, i32))> {
        let occupants: Vec<Occupant> = blocker
            .map(|(x, y)| Occupant {
                at: HalfPoint::of_tile(x, y),
                full_hitbox: false,
                has_graphic: true,
                is_hero: false,
            })
            .into_iter()
            .collect();
        let world = UnitOccupants {
            world: tiles,
            occupants: &occupants,
            mover_is_hero: false,
            mover_has_graphic: true,
        };
        let entities: Vec<Entity> = blocker.map(blocker_entity).into_iter().collect();
        let context = RouteContext {
            map: tiles,
            world: &world,
            leader: (8, 8),
            hero: HalfPoint::of_tile(8, 8),
            settings: CharacterSettings::default(),
            map_loop: (false, false),
            adjusted_version: LATEST_ADJUSTED_VERSION,
            entities: &entities,
            frame_step: 1,
            tile_size: 32,
            followers: &[],
        };
        (0..ticks)
            .map(|_| {
                actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
                (at(actor), actor.body.half)
            })
            .collect()
    }

    #[test]
    fn auto_move_walks_in_place_against_a_character_that_blocks_the_only_path() {
        // Row 4 is the only way to (7, 4). A character steps onto (5, 4)
        // after the plan is made: the re-plan at (4, 4) finds no detour, so
        // the actor goes on along its own plan into the character:
        // it stays put, turned toward it, its legs still
        // cycling; once the way is clear it walks on to the goal.
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
        run_blocked(&mut actor, &event, &tiles, None, 1);
        let mut cycles = std::collections::BTreeSet::new();
        let blocked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 60);
        for _ in 0..40 {
            run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
            cycles.insert(actor.body.cycle_index);
        }
        assert!(
            blocked[20..].iter().all(|&pos| pos == ((4, 4), (0, 0))),
            "never moves nor backs off: {blocked:?}"
        );
        assert_eq!(actor.body.facing, Direction::Right, "faces the obstacle");
        assert!(cycles.len() > 1, "walks in place: {cycles:?}");

        let freed = run_blocked(&mut actor, &event, &tiles, None, 60);
        assert_eq!(freed.last(), Some(&((7, 4), (0, 0))), "{freed:?}");
    }

    #[test]
    fn auto_move_starts_on_the_tile_toward_the_goal_whatever_its_last_step() {
        // Stopped half a tile on from tile (4, 4) toward (5, 4), where a
        // character stands, in a one-wide corridor. `Game.exe` rounds the
        // start tile toward the goal: for
        // the goal (7, 4) that is (5, 4), a held tile a search may start
        // on, whichever way the last step or the facing points.
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let planned = |step: Direction, facing: Direction| {
            let (event, mut actor) = walker(4, 4, vec![cmd(61, &[7, 4])], 0);
            actor.body.step_units = Some(1);
            actor.body.half = (1, 0);
            actor.last_direction = Some(step);
            actor.body.facing = facing;
            run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
            actor.plan.is_some()
        };
        assert!(planned(Direction::Right, Direction::Left), "from (5, 4)");
        assert!(planned(Direction::Left, Direction::Right), "from (5, 4)");
    }

    #[test]
    fn auto_move_replans_around_a_character_that_steps_onto_its_path() {
        // Open floor; the plan runs along row 1. A character steps onto
        // (3, 1) once the actor has set off: the actor never stands on that
        // tile and still arrives.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(1, 1, vec![cmd(60, &[6, 1])], 0);
        let first = run_blocked(&mut actor, &event, &tiles, None, 1);
        assert_eq!(first[0].0, (1, 1), "the plan is made before the step");
        let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 120);
        assert!(
            walked.iter().all(|&(tile, _)| tile != (3, 1)),
            "walks round the character: {walked:?}"
        );
        assert_eq!(walked.last(), Some(&((6, 1), (0, 0))), "{walked:?}");
        assert!(
            walked.iter().any(|&(tile, _)| tile.1 != 1),
            "left row 1 to do it: {walked:?}"
        );
    }

    #[test]
    fn auto_move_59_follows_its_plan_without_a_detour() {
        // The same obstacle as above: route 59 never re-plans, so it walks
        // up to the character and waits there.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(1, 1, vec![cmd(59, &[6, 1])], 0);
        run_blocked(&mut actor, &event, &tiles, None, 1);
        let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 120);
        assert!(
            walked.iter().all(|&(tile, _)| tile.1 == 1 && tile.0 <= 2),
            "stays on row 1 before the character: {walked:?}"
        );
        assert_eq!(walked.last(), Some(&((2, 1), (0, 0))), "{walked:?}");
        assert_eq!(actor.body.facing, Direction::Right, "pressing on");

        let freed = run_blocked(&mut actor, &event, &tiles, None, 80);
        assert_eq!(freed.last(), Some(&((6, 1), (0, 0))), "{freed:?}");
    }

    #[test]
    fn auto_move_without_a_path_waits_unless_the_route_skips() {
        // A character already holds the corridor when the command starts:
        // route 61 plans among the characters (route 60 over the tiles
        // alone), so there is no plan. It keeps trying, and walks as soon as the way
        // clears; with "Skip" the command is dropped at once.
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(3, 4, vec![cmd(61, &[7, 4]), cmd(9, &[])], 0);
        let held = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 20);
        assert!(held.iter().all(|&pos| pos == ((3, 4), (0, 0))), "{held:?}");
        assert_ne!(actor.body.facing, Direction::Left, "still on the command");
        let freed = run_blocked(&mut actor, &event, &tiles, None, 80);
        assert_eq!(freed.last().map(|p| p.0), Some((7, 4)));

        let (event, mut skipping) = walker(3, 4, vec![cmd(61, &[7, 4]), cmd(9, &[])], ROUTE_SKIP);
        let held = run_blocked(&mut skipping, &event, &tiles, Some((5, 4)), 20);
        assert!(held.iter().all(|&pos| pos == ((3, 4), (0, 0))), "{held:?}");
        assert_eq!(skipping.body.facing, Direction::Left, "went on to the next");
    }

    #[test]
    fn auto_move_60_plans_over_the_tiles_when_a_character_holds_the_way_at_the_start() {
        // The first search of routes 59 and 60 ignores the characters
        // (the search with argument 2 0), so the trip starts: the actor
        // walks up to the character, faces it and walks in place, and goes
        // on once the way clears.
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
        let walked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 60);
        assert!(actor.plan.is_some(), "the plan was made");
        assert_eq!(walked.last(), Some(&((4, 4), (0, 0))), "{walked:?}");
        assert!(
            walked.iter().all(|&(tile, _)| tile.0 <= 4),
            "never into the character: {walked:?}"
        );
        assert_eq!(actor.body.facing, Direction::Right, "faces the character");

        let freed = run_blocked(&mut actor, &event, &tiles, None, 60);
        assert_eq!(freed.last(), Some(&((7, 4), (0, 0))), "{freed:?}");
    }

    #[test]
    fn a_character_pushing_against_an_obstacle_walks_at_the_normal_cadence() {
        // A refused step leaves the accumulator alone; the frame adds
        // 0.75 once, so the cycle moves on every `6 / 0.75` frames and a
        // little more (the accumulator must pass the threshold).
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
        actor.options = page_options::WALK_ANIMATION;
        actor.animation_frequency = 1;
        actor.body.animation_frequency = 1;
        run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 40);
        assert_eq!(at(&actor), (4, 4));
        let mut changes = Vec::new();
        let mut last = actor.body.cycle_index;
        for frame in 0..60 {
            run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
            if actor.body.cycle_index != last {
                last = actor.body.cycle_index;
                changes.push(frame);
            }
        }
        // 6.0 / 0.75 = 8 frames reach the threshold, one more passes it.
        let period = 9;
        assert!(changes.len() >= 5, "keeps cycling: {changes:?}");
        assert!(
            changes.windows(2).all(|pair| pair[1] - pair[0] == period),
            "every {period} frames, no speed-up: {changes:?}"
        );
    }

    #[test]
    fn auto_move_61_walks_like_60() {
        let (event, mut actor) = walker(4, 6, vec![cmd(61, &[4, 2]), cmd(9, &[])], 0);
        run(&mut actor, &event, (0, 0), 6 * 8 + 2);
        assert_eq!(at(&actor), (4, 2));
        assert_eq!(actor.body.facing, Direction::Left, "then the next command");
    }

    /// A map event standing at `half`, with `fraction` pixels past it.
    fn event_entity(id: i32, half: (i32, i32), fraction: i32) -> Entity {
        Entity {
            id,
            half,
            fraction,
            ..blocker_entity((0, 0))
        }
    }

    /// Runs `with` on a context over the open floor, the hero on tile
    /// `hero`, `entities` as the obstacle table and `directions` as Sys155.
    fn among<R>(
        entities: &[Entity],
        hero: (i32, i32),
        directions: u8,
        with: impl FnOnce(&RouteContext<'_, MapCollision<'_>>) -> R,
    ) -> R {
        among_sized(32, entities, hero, directions, with)
    }

    /// [`among`] in a project whose tiles are `tile_size` pixels.
    fn among_sized<R>(
        tile_size: i32,
        entities: &[Entity],
        hero: (i32, i32),
        directions: u8,
        with: impl FnOnce(&RouteContext<'_, MapCollision<'_>>) -> R,
    ) -> R {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, hero);
        context.entities = entities;
        context.settings.directions = directions;
        context.tile_size = tile_size;
        with(&context)
    }

    fn tick_among(
        actor: &mut EventActor,
        event: &WolfMapEvent,
        entities: &[Entity],
        hero: (i32, i32),
        directions: u8,
        ticks: usize,
    ) {
        among(entities, hero, directions, |context| {
            for _ in 0..ticks {
                actor.tick(&event.pages[0], context, &mut DetachedHost, true);
            }
        });
    }

    #[test]
    fn approach_event_aims_at_the_event_rounded_up_by_its_pixel_fraction() {
        // Mode 1: the event's half-tile position, plus one per
        // axis from a fraction of a quarter tile (32 / 4 = 8 pixels here),
        // read for both axes.
        let goal = |fraction| {
            let entities = [event_entity(5, (12, 6), fraction)];
            among(&entities, (0, 0), 4, |context| {
                approach_event_goal(5, context)
            })
        };
        assert_eq!(goal(0), Some((12, 6)));
        assert_eq!(goal(7), Some((12, 6)), "under the threshold");
        assert_eq!(goal(8), Some((13, 7)), "at the threshold, on both axes");
    }

    #[test]
    fn approach_event_rounds_from_a_quarter_of_the_project_tile_size() {
        // Spec 17.4: the threshold is `tile_size / 4`, signed division: 4, 8,
        // 10 and 12 pixels for the tile sizes 16, 32, 40 and 48.
        let goal = |tile_size, fraction| {
            let entities = [event_entity(5, (12, 6), fraction)];
            among_sized(tile_size, &entities, (0, 0), 4, |context| {
                approach_event_goal(5, context)
            })
        };
        for (tile_size, threshold) in [(16, 4), (32, 8), (40, 10), (48, 12)] {
            assert_eq!(
                goal(tile_size, threshold - 1),
                Some((12, 6)),
                "tile {tile_size}, under {threshold}"
            );
            assert_eq!(
                goal(tile_size, threshold),
                Some((13, 7)),
                "tile {tile_size}, at {threshold}"
            );
        }
        assert_eq!(goal(16, 4), Some((13, 7)), "4 rounds up at 16 pixels");
        assert_eq!(goal(48, 8), Some((12, 6)), "8 does not at 48 pixels");
        assert_eq!(goal(48, 12), Some((13, 7)), "12 does at 48 pixels");
    }

    #[test]
    fn approach_event_aims_at_the_hero_with_the_heros_fraction() {
        let hero = |fraction| event_entity(find_path::HERO, (0, 0), fraction);
        let other = event_entity(5, (12, 6), 0);
        let goal = |entities: &[Entity]| {
            among(entities, (3, 2), 4, |context| {
                approach_event_goal(-2, context)
            })
        };
        assert_eq!(goal(&[other]), Some((6, 4)), "the leader's position");
        assert_eq!(goal(&[hero(8), other]), Some((7, 5)));
        assert_eq!(goal(&[hero(3), other]), Some((6, 4)));
    }

    #[test]
    fn approach_event_has_no_goal_for_no_character() {
        let entities = [event_entity(5, (12, 6), 0)];
        let goal = |id, entities: &[Entity]| {
            among(entities, (3, 2), 4, |context| {
                approach_event_goal(id, context)
            })
        };
        assert_eq!(goal(-1, &entities), None, "-1");
        assert_eq!(goal(6, &entities), None, "no such event");
        assert_eq!(goal(-3, &entities), None, "no followers in the party");
        assert_eq!(goal(5, &[]), None, "a map with no events");
    }

    /// Route command 53's goal for `id` with `followers` in the party, an
    /// event on the map and the hero on tile `(3, 2)`.
    fn goal_with_followers(id: i32, followers: &[Follower]) -> Option<(i32, i32)> {
        let entities = [event_entity(5, (12, 6), 0)];
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = RouteContext {
            entities: &entities,
            followers,
            ..context(&tiles, (3, 2))
        };
        approach_event_goal(id, &context)
    }

    fn follower_at(slot: usize, tile: (i32, i32), half: (i32, i32)) -> Follower {
        let mut follower = Follower::new(slot);
        follower.warp_to(
            HalfPoint {
                x: tile.0 * 2 + half.0,
                y: tile.1 * 2 + half.1,
            },
            Direction::Down,
        );
        follower
    }

    #[test]
    fn approach_event_aims_at_the_follower_the_id_counts_from_minus_3() {
        // Spec 22.2: `-3` is the first follower, `-4` the second.
        let followers = [
            follower_at(1, (4, 3), (0, 0)),
            follower_at(2, (7, 1), (1, 0)),
        ];
        assert_eq!(goal_with_followers(-3, &followers), Some((8, 6)));
        assert_eq!(goal_with_followers(-4, &followers), Some((15, 2)));
    }

    #[test]
    fn approach_event_rounds_a_moving_follower_up_from_a_quarter_tile() {
        // A step half done is 8 of the 16 pixels of a position unit at 32
        // pixels a tile: the threshold (8) is reached. Under it, it is not.
        // The goal is the step's destination, as the hero's.
        let mut follower = follower_at(1, (4, 3), (0, 0));
        follower.start_step(HalfPoint { x: 9, y: 6 }, 10);
        follower.step_progress = 4;
        assert_eq!(goal_with_followers(-3, &[follower.clone()]), Some((9, 6)));
        follower.step_progress = 5;
        assert_eq!(goal_with_followers(-3, &[follower]), Some((10, 7)));
    }

    #[test]
    fn approach_event_ends_for_a_follower_the_party_does_not_have() {
        let followers = [follower_at(1, (4, 3), (0, 0))];
        assert_eq!(goal_with_followers(-4, &followers), None, "one follower");
        assert_eq!(goal_with_followers(-10, &followers), None, "far past it");
        assert_eq!(goal_with_followers(i32::MIN, &followers), None);
        assert_eq!(goal_with_followers(-3, &[]), None, "no followers");
        assert_eq!(goal_with_followers(-1, &followers), None, "-1 stays none");
    }

    #[test]
    fn approach_event_ends_for_every_id_on_a_map_with_no_events() {
        // Game.exe tests the empty event table before it looks at the id
        // (spec 17.4), so even the hero (-2) is no goal. The hero is in the
        // obstacle table all the same.
        let hero = event_entity(find_path::HERO, (0, 0), 8);
        let goal = |id| {
            among(&[hero], (3, 2), 4, |context| {
                approach_event_goal(id, context)
            })
        };
        for id in [-3, -2, -1, 0, 5] {
            assert_eq!(goal(id), None, "id {id}");
        }
        let with_event = [hero, event_entity(5, (12, 6), 0)];
        let goal = among(&with_event, (3, 2), 4, |context| {
            approach_event_goal(-2, context)
        });
        assert_eq!(goal, Some((7, 5)), "one event brings the hero back");
    }

    #[test]
    fn approach_event_walks_up_to_a_standing_event_and_stops_without_a_step() {
        // The hero repeats `53`; each run is one step (spec 12.2), and on
        // the event's position the call reports no step and does not move.
        let entities = [event_entity(5, (12, 4), 0)];
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.entities = &entities;
        let mut host = DetachedHost;
        let mut hero = hero_on(1, 1);
        hero.start_forced_route(
            forced(ROUTE_REPEAT, vec![cmd(route::APPROACH_EVENT, &[5])]),
            None,
            &context,
            &mut host,
        );
        for _ in 0..200 {
            hero.tick_hero(&context, &mut host);
        }
        assert_eq!(hero.position(), HalfPoint::of_tile(6, 2));
        assert!(!hero.body.is_moving, "no step under way");
        for _ in 0..20 {
            hero.tick_hero(&context, &mut host);
            assert_eq!(hero.position(), HalfPoint::of_tile(6, 2));
            assert!(!hero.body.is_moving, "stays without a step");
        }
    }

    #[test]
    fn approach_event_follows_the_hero() {
        // Event 0 repeats `53 -2` and ends on the hero's tile. The map has
        // that one event, so the id branch is reached (spec 17.4).
        let (event, mut actor) =
            walker(1, 1, vec![cmd(route::APPROACH_EVENT, &[-2])], ROUTE_REPEAT);
        let entities = [event_entity(0, (2, 2), 0)];
        tick_among(&mut actor, &event, &entities, (6, 1), 4, 100);
        assert_eq!(at(&actor), (6, 1));
        assert!(!actor.body.is_moving);
    }

    #[test]
    fn approach_event_with_a_missing_id_ends_the_command() {
        for id in [-1, 42, -3] {
            let (event, mut actor) = walker(
                1,
                1,
                vec![cmd(route::APPROACH_EVENT, &[id]), cmd(9, &[])],
                0,
            );
            let entities = [event_entity(5, (12, 4), 0)];
            tick_among(&mut actor, &event, &entities, (6, 1), 4, 2);
            assert_eq!(at(&actor), (1, 1), "id {id}: no step");
            assert!(!actor.body.is_moving, "id {id}: no step");
            assert_eq!(actor.body.facing, Direction::Left, "id {id}: next command");
        }
    }

    #[test]
    fn auto_move_once_takes_one_step_then_goes_on_to_the_next_command() {
        for id in [
            route::AUTO_MOVE_STRICT_ONCE,
            route::AUTO_MOVE_POSITION_ONCE,
            route::AUTO_MOVE_LARGE_ONCE,
        ] {
            let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1]), cmd(9, &[])], 0);
            tick_among(&mut actor, &event, &[], (8, 8), 4, 1);
            assert!(actor.body.is_moving, "{id}: a step is under way");
            assert_eq!((actor.body.target_x, actor.body.target_y), (2, 1), "{id}");
            assert!(actor.plan.is_none(), "{id}: the plan is dropped");
            tick_among(&mut actor, &event, &[], (8, 8), 4, 9);
            assert_eq!(at(&actor), (2, 1), "{id}: one step only");
            assert_eq!(actor.body.facing, Direction::Left, "{id}: next command");
        }
    }

    #[test]
    fn auto_move_once_plans_again_each_run_and_walks_round_a_new_obstacle() {
        // A repeating route: each run plans again from where the actor
        // stands. Only the large variant plans among the characters; the
        // position variant goes round one on the way by its detour searches,
        // and the strict one (neither) walks up to it.
        for id in [route::AUTO_MOVE_POSITION_ONCE, route::AUTO_MOVE_LARGE_ONCE] {
            let (m, t) = floor();
            let tiles = MapCollision::new(&m, &t);
            let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1])], ROUTE_REPEAT);
            run_blocked(&mut actor, &event, &tiles, None, 1);
            let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 160);
            assert!(
                walked.iter().all(|&(tile, _)| tile != (3, 1)),
                "{id}: walks round the character: {walked:?}"
            );
            assert!(
                walked.iter().any(|&(tile, _)| tile.1 != 1),
                "{id}: left row 1: {walked:?}"
            );
            assert_eq!(walked.last(), Some(&((6, 1), (0, 0))), "{id}: {walked:?}");
        }
    }

    #[test]
    fn auto_move_strict_once_walks_up_to_a_character_on_its_new_plan() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let id = route::AUTO_MOVE_STRICT_ONCE;
        let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1])], ROUTE_REPEAT);
        run_blocked(&mut actor, &event, &tiles, None, 1);
        let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 160);
        assert!(
            walked.iter().all(|&(tile, _)| tile.1 == 1 && tile.0 <= 2),
            "stays on row 1 before the character: {walked:?}"
        );
        assert_eq!(walked.last(), Some(&((2, 1), (0, 0))), "{walked:?}");
    }

    #[test]
    fn auto_move_once_waits_for_a_step_unless_the_route_skips() {
        // With Sys155 = 0 no step is ever made: the command waits (plan
        // dropped, planned again next try), and under "Skip" it ends.
        for id in [
            route::AUTO_MOVE_STRICT_ONCE,
            route::AUTO_MOVE_POSITION_ONCE,
            route::AUTO_MOVE_LARGE_ONCE,
        ] {
            let route = vec![cmd(id, &[6, 1]), cmd(9, &[])];
            let (event, mut waiting) = walker(1, 1, route.clone(), 0);
            tick_among(&mut waiting, &event, &[], (8, 8), 0, 20);
            assert_ne!(waiting.body.facing, Direction::Left, "{id}: still waiting");
            assert!(waiting.plan.is_none(), "{id}: no plan kept");
            assert_eq!(at(&waiting), (1, 1), "{id}");

            let (event, mut skipping) = walker(1, 1, route, ROUTE_SKIP);
            tick_among(&mut skipping, &event, &[], (8, 8), 0, 3);
            assert_eq!(skipping.body.facing, Direction::Left, "{id}: skipped on");
            assert!(skipping.plan.is_none(), "{id}: no plan kept");
        }
    }

    #[test]
    fn auto_move_does_not_back_off_a_seam_when_an_obstacle_blocks_the_way() {
        // Half-tile steps toward (6, 4). The actor rests on the seam between
        // (4, 4) and (5, 4) when a character steps onto (5, 4): finishing
        // the step is refused and it stays on the seam, facing on, instead
        // of stepping back and forth.
        let (m, t) = corridor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(4, 4, vec![cmd(61, &[6, 4])], 0);
        actor.body.step_units = Some(1);
        actor.body.warp_to(HalfPoint { x: 9, y: 8 });
        actor.face(Direction::Right);
        assert_eq!((at(&actor), actor.body.half), ((4, 4), (1, 0)));

        let blocked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 40);
        assert!(
            blocked.iter().all(|&pos| pos == ((4, 4), (1, 0))),
            "stays on the seam: {blocked:?}"
        );
        assert_eq!(actor.body.facing, Direction::Right);

        let freed = run_blocked(&mut actor, &event, &tiles, None, 400);
        assert_eq!(freed.last(), Some(&((6, 4), (0, 0))), "{freed:?}");
    }

    #[test]
    fn route_options_and_fixed_direction() {
        // Fixed direction on, then a move: walks right still facing down.
        let (event, mut actor) = walker(1, 1, vec![cmd(36, &[]), cmd(2, &[]), cmd(38, &[])], 0);
        run(&mut actor, &event, (8, 8), 2);
        assert_eq!(
            (actor.body.target_x, actor.body.facing),
            (2, Direction::Down)
        );
        assert!(actor.has_option(page_options::FIXED_DIRECTION));
        let page = &event.pages[0];
        assert!(actor.is_solid(page));
        run(&mut actor, &event, (8, 8), 8);
        assert!(!actor.is_solid(page), "pass-through on");
    }

    #[test]
    fn jumps_in_place_hold_the_route_for_their_frames() {
        // TitleMap's hero and SampleMapA event 4: "Jump" 0 right, 0 down.
        // At move speed 3 it lasts 2 * ((0 - 3 + 15) / 2) = 12 frames.
        let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0]), cmd(2, &[])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!((at(&actor), actor.jump), ((1, 1), 12));
        assert_eq!(actor.body.facing, Direction::Down, "no turn in place");
        run(&mut actor, &event, (8, 8), 11);
        assert!(!actor.body.is_moving, "still in the air");
        // Landed: the jump set the move frequency timer to 0 and the air
        // frames did not count, so the page waits one frame at rest.
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.jump, 0);
        assert!(!actor.body.is_moving, "the timer is still 0");
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving, "the next command ran");
        assert_eq!(actor.body.facing, Direction::Right);
        // Faster characters jump shorter: speed 6 gives 2 * (9 / 2) = 8.
        // The speed command runs the jump in the same frame.
        let (event, mut actor) = walker(1, 1, vec![cmd(29, &[6]), cmd(21, &[0, 0])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.jump, 8);
    }

    #[test]
    fn a_jump_in_place_keeps_a_half_tile_position() {
        // The UTF-8 3.x game map 151 event 11 ends the hero's look-around with `Jump 0,
        // 0` while it stands at half tile (25, 13): native keeps the hero
        // there (its sprite is drawn at 12.5, 6.5), so a jump in place lands
        // where it started rather than on the tile grid.
        let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0])], 0);
        actor.body.warp_to(HalfPoint { x: 3, y: 3 });
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.position(), HalfPoint { x: 3, y: 3 });
        assert_eq!(actor.jump, 12, "still a jump in the air");
        run(&mut actor, &event, (8, 8), 13);
        assert_eq!(actor.body.position(), HalfPoint { x: 3, y: 3 });
    }

    #[test]
    fn jumps_lift_the_drawn_character_along_an_arc() {
        // SampleMapA event 4 "Field Guy": a 12-frame jump in place. Its
        // arc rises to 3 * 36 / (160 / 16) = 10
        // pixels at frame 6 and lands at 0.
        let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0])], 0);
        assert_eq!(actor.lift(16), 0);
        run(&mut actor, &event, (8, 8), 1);
        let mut arc = vec![actor.lift(16)];
        for _ in 0..12 {
            run(&mut actor, &event, (8, 8), 1);
            arc.push(actor.lift(16));
        }
        assert_eq!(arc, [0, 3, 6, 8, 9, 10, 10, 10, 9, 8, 6, 3, 0]);
        // Landed, the height off the ground (route command 58) alone lifts
        // it, whatever the tile size.
        actor.height = 4;
        assert_eq!(actor.lift(32), 4);
        assert_eq!(actor.lift(200), 4, "160 / 200 is 0: no arc");
    }

    #[test]
    fn jumps_turn_toward_their_longer_axis_and_land_on_open_tiles() {
        // 3 right and 1 up lands at once, facing right; the distance
        // isqrt(10) = 3 gives 2 * ((3 - 3 + 15) / 2) = 14 frames.
        let (event, mut actor) = walker(2, 4, vec![cmd(21, &[3, -1])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(
            (at(&actor), actor.body.facing, actor.jump),
            ((5, 3), Direction::Right, 14)
        );
        assert!(!actor.body.is_moving);
        // A tie turns vertically. The wall at (4, 4) takes no landing: the
        // jump only turns, and like a blocked step it is tried again
        // (neither moving nor in the air) unless skipped.
        let route = vec![cmd(21, &[2, 2]), cmd(3, &[])];
        let (event, mut actor) = walker(2, 2, route.clone(), 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(
            (at(&actor), actor.body.facing, actor.jump),
            ((2, 2), Direction::Down, 0)
        );
        run(&mut actor, &event, (8, 8), 5);
        assert!(!actor.body.is_moving, "still trying the jump");
        let (event, mut actor) = walker(2, 2, route, ROUTE_SKIP);
        run(&mut actor, &event, (8, 8), 2);
        assert_eq!(actor.body.target_y, 1, "skipped: the step up began");
        // Off the map: no landing either.
        let (event, mut actor) = walker(1, 1, vec![cmd(21, &[-2, 1])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!((at(&actor), actor.body.facing), ((1, 1), Direction::Left));
        // A fixed direction lands without turning.
        let (event, mut actor) = walker(1, 1, vec![cmd(36, &[]), cmd(21, &[0, -1])], 0);
        run(&mut actor, &event, (8, 8), 2);
        assert_eq!((at(&actor), actor.body.facing), ((1, 0), Direction::Down));
    }

    #[test]
    fn forced_routes_last_until_their_jump_lands() {
        // TitleMap event 0 line 62 ends its hero route with a jump in place:
        // the route, and so a 202, lasts until the jump's 12 frames pass.
        let mut hero = EventActor::hero();
        hero.body.warp(1, 1);
        hero.force_route(forced(ROUTE_SKIP, vec![cmd(21, &[0, 0])]));
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (1, 1));
        for _ in 0..12 {
            hero.tick_hero(&context, &mut DetachedHost);
        }
        assert!(hero.has_forced_route());
        hero.tick_hero(&context, &mut DetachedHost);
        assert!(!hero.has_forced_route());
    }

    /// A hero at rest on tile `(4, 6)` of the test floor, and its context.
    fn resting_hero() -> EventActor {
        let mut hero = EventActor::hero();
        hero.body.warp(4, 6);
        hero
    }

    /// Next-only commands, CE 384's shape: speed, idle animation on, walk
    /// animation on.
    fn next_only() -> Vec<RouteCommand> {
        vec![cmd(29, &[5]), cmd(32, &[]), cmd(34, &[])]
    }

    #[test]
    fn a_next_only_route_ends_in_the_pass_that_installs_it() {
        // Game.exe runs the route runner before returning: a route of
        // Next commands without Repeat is consumed, and the flag cleared,
        // in the same call.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        let mut hero = resting_hero();
        hero.start_forced_route(
            forced(ROUTE_SKIP, next_only()),
            None,
            &context,
            &mut DetachedHost,
        );
        assert!(!hero.has_forced_route());
        assert_eq!(hero.move_speed, 5, "the commands did run");
    }

    #[test]
    fn a_repeating_route_stays_armed_after_the_install_pass() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        let mut hero = resting_hero();
        let flags = ROUTE_SKIP | ROUTE_REPEAT;
        hero.start_forced_route(
            forced(flags, next_only()),
            None,
            &context,
            &mut DetachedHost,
        );
        assert!(hero.has_forced_route());
        assert_eq!(hero.move_speed, 5);
    }

    #[test]
    fn an_empty_route_is_cleared_at_once_even_with_repeat() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        let mut hero = resting_hero();
        let flags = ROUTE_SKIP | ROUTE_REPEAT;
        hero.start_forced_route(forced(flags, Vec::new()), None, &context, &mut DetachedHost);
        assert!(!hero.has_forced_route());
    }

    #[test]
    fn a_restored_route_index_resumes_the_page_route_where_it_stood() {
        // One command: move speed 1. A fresh event runs it; one restored
        // past it (a save taken at the route's end) does not.
        let route = || vec![cmd(29, &[1])];
        let (event, mut fresh) = walker(2, 2, route(), 0);
        run(&mut fresh, &event, (0, 0), 2);
        assert_eq!((fresh.route_index(), fresh.move_speed), (1, 1));

        let (event, mut resumed) = walker(2, 2, route(), 0);
        let speed = resumed.move_speed;
        resumed.restore_route_index(1);
        assert_eq!(resumed.route_index(), 1);
        run(&mut resumed, &event, (0, 0), 2);
        assert_eq!(resumed.move_speed, speed);
    }

    #[test]
    fn a_route_with_a_step_holds_until_its_last_command_is_consumed() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        let mut hero = resting_hero();
        let mut commands = next_only();
        commands.push(cmd(2, &[]));
        commands.push(cmd(29, &[4]));
        hero.start_forced_route(
            forced(ROUTE_SKIP, commands),
            None,
            &context,
            &mut DetachedHost,
        );
        assert!(hero.body.is_moving, "the pass issued the first step");
        assert!(hero.has_forced_route());
        assert_eq!(hero.move_speed, 5, "the command after the step has not run");
        let mut ticks = 0;
        while hero.has_forced_route() {
            hero.tick_hero(&context, &mut DetachedHost);
            ticks += 1;
            assert!(ticks < 40, "the route never ends");
        }
        assert_eq!((hero.body.tile_x, hero.move_speed), (5, 4));
    }

    #[test]
    fn a_route_installed_mid_step_waits_for_the_arrival_pass() {
        // The runner's gate (not between tiles) fails: the
        // flag stays pending and the first pass is the arrival frame's.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        let mut hero = resting_hero();
        hero.start_forced_route(
            forced(ROUTE_SKIP, vec![cmd(2, &[])]),
            None,
            &context,
            &mut DetachedHost,
        );
        assert!(hero.body.is_moving);
        let route = forced(ROUTE_SKIP, next_only());
        hero.start_forced_route(route, None, &context, &mut DetachedHost);
        assert!(hero.has_forced_route());
        assert_eq!(hero.move_speed, 3, "nothing consumed while stepping");
        for _ in 0..40 {
            hero.tick_hero(&context, &mut DetachedHost);
            if !hero.has_forced_route() {
                break;
            }
        }
        assert!(!hero.has_forced_route());
        assert_eq!(hero.move_speed, 5, "consumed in the arrival frame's pass");
    }

    fn forced(flags: u8, commands: Vec<RouteCommand>) -> MovementRoute {
        MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags,
            commands,
        }
    }

    #[test]
    fn forced_routes_run_first_then_the_page_route_resumes() {
        // The page steps right, then up; a forced route of two steps down
        // arrives during the first step.
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(3, &[])], 0);
        run(&mut actor, &event, (8, 8), 1);
        actor.force_route(forced(ROUTE_SKIP, vec![cmd(0, &[]), cmd(0, &[])]));
        run(&mut actor, &event, (8, 8), 8);
        assert_eq!(at(&actor), (2, 1), "the page's step is finished");
        assert_eq!(
            (actor.body.target_y, actor.body.facing),
            (2, Direction::Down)
        );
        run(&mut actor, &event, (8, 8), 16);
        assert_eq!((at(&actor), actor.body.is_moving), ((2, 3), false));
        assert!(!actor.has_forced_route(), "ended after its last step");
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(
            (actor.body.target_y, actor.body.facing),
            (2, Direction::Up),
            "the page's route goes on where it was"
        );
    }

    /// A host that reads the variables of the common event a route was issued
    /// by: common self 54 / 55 of event 40 hold the tile `(6, 2)`, of any
    /// other event (or none) a tile elsewhere.
    struct CommonSelfHost;

    impl RouteHost for CommonSelfHost {
        fn random(&mut self) -> u32 {
            0
        }

        fn value(&self, raw: i32) -> i32 {
            self.value_in(raw, None)
        }

        fn value_in(&self, raw: i32, common_event: Option<u32>) -> i32 {
            match (raw, common_event) {
                (..=999_999, _) => raw,
                (1_600_054, Some(40)) => 6,
                (1_600_055, Some(40)) => 2,
                (1_600_054, _) => 0,
                (1_600_055, _) => 8,
                _ => 0,
            }
        }

        fn set_value(&mut self, _raw: i32, _value: i32) {}

        fn play_sound(&mut self, _row: i32) {}

        fn character_sprite(&self, _row: i32) -> Option<String> {
            None
        }
    }

    #[test]
    fn approach_position_steps_toward_the_tile_its_variables_hold() {
        // CE 40 steps the hero with `54 [CSelf54, CSelf55]`: the arguments
        // are variable references, not tiles. Read raw, they pointed at a
        // tile far down and right of the map, and the hero walked a diagonal.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let mut host = TestHost::default();
        host.vars.insert(1_600_054, 1);
        host.vars.insert(1_600_055, 8);
        let mut hero = EventActor::hero();
        hero.body.warp(1, 2);
        hero.force_route(forced(
            ROUTE_SKIP,
            vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
        ));
        hero.tick_hero(&context, &mut host);
        assert_eq!(
            (hero.body.target_x, hero.body.target_y),
            (1, 3),
            "straight down, toward (1, 8); the raw arguments pointed right"
        );
    }

    #[test]
    fn approach_position_goes_on_until_the_tile_centre_in_half_tile_steps() {
        // CE 40 reissues the step until the hero's position (in half tiles)
        // is twice the tile it approaches. A half-tile step to the left or
        // up changes the hero's tile one unit before the centre: stopping
        // there leaves it half a tile short.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let mut host = TestHost::default();
        host.vars.insert(1_600_054, 2);
        host.vars.insert(1_600_055, 3);
        let mut hero = EventActor::hero();
        hero.body.warp(3, 4);
        hero.body.step_units = Some(1);
        for _ in 0..60 {
            if !hero.has_forced_route() {
                hero.start_forced_route(
                    forced(
                        ROUTE_SKIP,
                        vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
                    ),
                    None,
                    &context,
                    &mut host,
                );
            }
            hero.tick_hero(&context, &mut host);
        }
        assert_eq!(hero.position(), HalfPoint::of_tile(2, 3));
    }

    /// A host whose random value is `0`'s or `1`'s parity, as set.
    struct Roll(u32);

    impl RouteHost for Roll {
        fn random(&mut self) -> u32 {
            self.0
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

    /// A 9 x 9 open floor with walls on `walls`.
    fn walled(walls: &[(i32, i32)]) -> (WolfMap, WolfTileSet) {
        let mut tiles = vec![0; 81];
        for &(x, y) in walls {
            tiles[usize::try_from(y * 9 + x).unwrap()] = 1;
        }
        (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
    }

    /// The hero after one `54` toward the tile `goal` at `Sys155 ==
    /// directions`, on a floor with `walls`.
    struct Approach {
        hero: EventActor,
    }

    fn approach_from(
        hero: EventActor,
        goal: (i32, i32),
        directions: u8,
        flags: u8,
        walls: &[(i32, i32)],
        host: &mut impl RouteHost,
    ) -> Approach {
        let (m, t) = walled(walls);
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.settings.directions = directions;
        let mut hero = hero;
        hero.start_forced_route(
            forced(
                flags,
                vec![cmd(route::APPROACH_POSITION, &[goal.0, goal.1])],
            ),
            None,
            &context,
            host,
        );
        Approach { hero }
    }

    fn hero_on(x: i32, y: i32) -> EventActor {
        let mut hero = EventActor::hero();
        hero.body.warp(x, y);
        hero
    }

    fn approach(
        from: (i32, i32),
        goal: (i32, i32),
        directions: u8,
        flags: u8,
        walls: &[(i32, i32)],
    ) -> Approach {
        approach_from(
            hero_on(from.0, from.1),
            goal,
            directions,
            flags,
            walls,
            &mut DetachedHost,
        )
    }

    impl Approach {
        fn target(&self) -> (i32, i32) {
            (self.hero.body.target_x, self.hero.body.target_y)
        }

        /// Whether the route moved on past its one command.
        fn consumed(&self) -> bool {
            self.hero
                .forced
                .as_ref()
                .is_some_and(|forced| forced.index > 0)
        }
    }

    #[test]
    fn approach_steps_diagonally_in_each_of_the_eight_directions() {
        // Sys155 == 8: any goal off both axes is a diagonal step, whether
        // or not the offsets are equal.
        for (goal, target) in [
            ((1, 5), (1, 5)),
            ((2, 5), (2, 5)),
            ((3, 5), (3, 5)),
            ((1, 6), (1, 6)),
            ((3, 6), (3, 6)),
            ((1, 7), (1, 7)),
            ((2, 7), (2, 7)),
            ((3, 7), (3, 7)),
            ((6, 1), (3, 5)),
            ((0, 8), (1, 7)),
            ((2, 0), (2, 5)),
        ] {
            let call = approach((2, 6), goal, 8, ROUTE_SKIP, &[]);
            assert_eq!(call.target(), target, "toward {goal:?}");
        }
    }

    #[test]
    fn approach_goes_diagonal_then_straight_when_the_offsets_differ() {
        // dx = -4, dy = -2 in half tiles: a diagonal step, then right.
        let (m, t) = walled(&[]);
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.settings.directions = 8;
        let mut hero = hero_on(2, 6);
        let route = forced(
            ROUTE_SKIP | ROUTE_REPEAT,
            vec![cmd(route::APPROACH_POSITION, &[4, 7])],
        );
        hero.start_forced_route(route, None, &context, &mut DetachedHost);
        let mut path = vec![(hero.body.target_x, hero.body.target_y)];
        for _ in 0..40 {
            hero.tick_hero(&context, &mut DetachedHost);
            let target = (hero.body.target_x, hero.body.target_y);
            if path.last() != Some(&target) {
                path.push(target);
            }
        }
        assert_eq!(path, [(3, 7), (4, 7)]);
    }

    #[test]
    fn a_diagonal_with_a_blocked_corner_neighbour_is_refused() {
        // Up-left from (2, 6): the left neighbour (1, 6) is a wall, so the
        // diagonal to the open (1, 5) is refused; the hero slides up.
        let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(1, 6)]);
        assert_eq!(call.target(), (2, 5));
        assert_eq!(call.hero.last_direction, Some(Direction::Up));
        // The same through the tile above.
        let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(2, 5)]);
        assert_eq!(call.target(), (1, 6), "slides left");
        assert_eq!(call.hero.last_direction, Some(Direction::Left));
    }

    #[test]
    fn a_blocked_diagonal_slides_vertically_unless_that_was_the_last_step() {
        // The diagonal's own tile (1, 5) is a wall.
        let walls = [(1, 5)];
        let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &walls);
        assert_eq!(call.target(), (2, 5), "vertical first");
        let mut hero = hero_on(2, 6);
        hero.last_direction = Some(Direction::Up);
        let call = approach_from(hero, (1, 5), 8, ROUTE_SKIP, &walls, &mut DetachedHost);
        assert_eq!(call.target(), (1, 6), "not into the same wall twice");
        // Nothing open to slide on: the hero stays.
        let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(1, 5), (1, 6), (2, 5)]);
        assert_eq!(call.target(), (2, 6));
        // When only the vertical part is open it is taken even as the last.
        let mut hero = hero_on(2, 6);
        hero.last_direction = Some(Direction::Up);
        let call = approach_from(
            hero,
            (1, 5),
            8,
            ROUTE_SKIP,
            &[(1, 5), (1, 6)],
            &mut DetachedHost,
        );
        assert_eq!(call.target(), (2, 5));
    }

    #[test]
    fn steps_record_the_last_direction() {
        let call = approach((2, 6), (3, 7), 8, ROUTE_SKIP, &[]);
        assert_eq!(call.hero.last_direction, Some(Direction::DownRight));
        let call = approach((2, 6), (2, 7), 8, ROUTE_SKIP, &[]);
        assert_eq!(call.hero.last_direction, Some(Direction::Down));
        let call = approach((2, 6), (2, 6), 8, ROUTE_SKIP, &[]);
        assert_eq!(call.hero.last_direction, None, "no step");
    }

    #[test]
    fn a_diagonal_step_faces_by_the_sprite_setting_and_the_current_side() {
        let facing_after = |facing, goal: (i32, i32), diagonal_sprites| {
            let (m, t) = walled(&[]);
            let tiles = MapCollision::new(&m, &t);
            let mut context = context(&tiles, (8, 8));
            context.settings = CharacterSettings {
                diagonal_sprites,
                directions: 8,
            };
            let mut hero = hero_on(2, 6);
            hero.body.facing = facing;
            hero.start_forced_route(
                forced(
                    ROUTE_SKIP,
                    vec![cmd(route::APPROACH_POSITION, &[goal.0, goal.1])],
                ),
                None,
                &context,
                &mut DetachedHost,
            );
            hero.body.facing
        };
        use Direction::{Down, DownRight, Left, Right, Up, UpLeft};
        // Diagonal sprites: the diagonal.
        assert_eq!(facing_after(Down, (1, 5), true), UpLeft);
        assert_eq!(facing_after(Down, (3, 7), true), DownRight);
        // Without: the vertical part...
        assert_eq!(facing_after(Down, (1, 5), false), Up);
        assert_eq!(facing_after(Right, (3, 5), false), Up);
        assert_eq!(facing_after(Left, (1, 7), false), Down);
        // ...unless the character faces the opposite side: that side's.
        assert_eq!(facing_after(Right, (1, 5), false), Left);
        assert_eq!(facing_after(Right, (1, 7), false), Left);
        assert_eq!(facing_after(Left, (3, 5), false), Right);
        assert_eq!(facing_after(Left, (3, 7), false), Right);
        assert_eq!(facing_after(Up, (3, 7), false), Down);
    }

    #[test]
    fn a_diagonal_step_does_not_turn_a_fixed_direction() {
        let mut hero = hero_on(2, 6);
        hero.options |= page_options::FIXED_DIRECTION;
        let call = approach_from(hero, (1, 5), 8, ROUTE_SKIP, &[], &mut DetachedHost);
        assert_eq!(call.target(), (1, 5));
        assert_eq!(call.hero.body.facing, Direction::Down);
    }

    #[test]
    fn four_directions_step_along_the_longer_axis_first() {
        // dx = 8, dy = 2: right; dx = 2, dy = 8: up.
        assert_eq!(
            approach((2, 6), (6, 5), 4, ROUTE_SKIP, &[]).target(),
            (3, 6)
        );
        assert_eq!(
            approach((2, 6), (3, 2), 4, ROUTE_SKIP, &[]).target(),
            (2, 5)
        );
        // Never diagonally.
        assert_eq!(
            approach((2, 6), (3, 4), 4, ROUTE_SKIP, &[]).target(),
            (2, 5)
        );
    }

    #[test]
    fn four_directions_use_the_other_axis_when_the_first_is_blocked() {
        // Right is a wall; the goal is also above.
        let call = approach((2, 6), (6, 5), 4, ROUTE_SKIP, &[(3, 6)]);
        assert_eq!(call.target(), (2, 5));
        // On the same row there is no other axis.
        let call = approach((2, 6), (6, 6), 4, ROUTE_SKIP, &[(3, 6)]);
        assert_eq!(call.target(), (2, 6));
        // Vertical first, blocked, then sideways.
        let call = approach((2, 6), (3, 2), 4, ROUTE_SKIP, &[(2, 5)]);
        assert_eq!(call.target(), (3, 6));
    }

    #[test]
    fn four_directions_break_a_tie_by_the_random_parity() {
        // dx = -2, dy = -2: an even roll adds to the horizontal difference
        // (horizontal first), an odd roll to the vertical (vertical first).
        let tie = |roll| {
            approach_from(hero_on(2, 6), (3, 7), 4, ROUTE_SKIP, &[], &mut Roll(roll)).target()
        };
        assert_eq!(tie(0), (3, 6));
        assert_eq!(tie(2), (3, 6));
        assert_eq!(tie(1), (2, 7));
        assert_eq!(tie(7), (2, 7));
    }

    #[test]
    fn other_movement_settings_do_not_approach() {
        for directions in [0, 2, 6] {
            let call = approach((2, 6), (6, 5), directions, 0, &[]);
            assert_eq!(call.target(), (2, 6));
            assert!(!call.consumed(), "not done at {directions}");
        }
        let call = approach((2, 6), (6, 5), 6, ROUTE_SKIP, &[]);
        assert!(call.consumed(), "skip consumes it");
    }

    #[test]
    fn arriving_ends_the_command_without_a_step() {
        for directions in [4, 8] {
            let call = approach((2, 6), (2, 6), directions, 0, &[]);
            assert_eq!(call.target(), (2, 6));
            assert!(call.consumed(), "done at {directions}");
        }
    }

    #[test]
    fn a_refused_approach_is_retried_unless_the_route_skips() {
        let walls = [(3, 6)];
        let kept = approach((2, 6), (6, 6), 4, 0, &walls);
        assert!(!kept.consumed(), "retried next frame");
        let kept = approach((2, 6), (6, 6), 8, 0, &walls);
        assert!(!kept.consumed(), "retried next frame");
        let spent = approach((2, 6), (6, 6), 8, ROUTE_SKIP, &walls);
        assert!(spent.consumed(), "flags 2 consume it");
        let stepped = approach((2, 6), (6, 6), 8, 0, &[]);
        assert!(stepped.hero.body.is_moving);
        assert!(stepped.consumed(), "the step took");
    }

    #[test]
    fn auto_move_loops_round_the_map_only_from_version_3730() {
        // On a 9-wide looping map, Auto Move from tile 0 to tile 8 steps
        // left over the edge; a game adjusted below 373 plans without the
        // loop and walks right.
        let facing = |adjusted_version, loops| {
            let (m, t) = walled(&[]);
            let tiles = MapCollision::new(&m, &t);
            let mut context = context(&tiles, (8, 8));
            context.map_loop = loops;
            context.adjusted_version = adjusted_version;
            let mut hero = hero_on(0, 4);
            hero.start_forced_route(
                forced(ROUTE_SKIP, vec![cmd(route::AUTO_MOVE_POSITION, &[8, 4])]),
                None,
                &context,
                &mut DetachedHost,
            );
            hero.body.facing
        };
        assert_eq!(facing(373, (true, false)), Direction::Left);
        assert_eq!(
            facing(LATEST_ADJUSTED_VERSION, (true, false)),
            Direction::Left
        );
        assert_eq!(facing(372, (true, false)), Direction::Right, "no loop");
        assert_eq!(facing(373, (false, false)), Direction::Right);
    }

    #[test]
    fn a_looping_axis_approaches_by_the_shorter_way() {
        // On a 9-wide map, from tile 0 to tile 8 is one tile to the left.
        let facing = |loops| {
            let (m, t) = walled(&[]);
            let tiles = MapCollision::new(&m, &t);
            let mut context = context(&tiles, (8, 8));
            context.settings.directions = 8;
            context.map_loop = loops;
            let mut hero = hero_on(0, 4);
            hero.start_forced_route(
                forced(ROUTE_SKIP, vec![cmd(route::APPROACH_POSITION, &[8, 4])]),
                None,
                &context,
                &mut DetachedHost,
            );
            hero.body.facing
        };
        assert_eq!(facing((false, false)), Direction::Right);
        assert_eq!(facing((true, false)), Direction::Left);
        assert_eq!(facing((false, true)), Direction::Right, "the other axis");
    }

    #[test]
    fn speed_and_frequency_commands_read_their_variable_arguments() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let mut host = TestHost::default();
        host.vars.insert(1_600_054, 5);
        let mut hero = EventActor::hero();
        let route = forced(
            ROUTE_SKIP,
            vec![
                cmd(route::SET_MOVE_SPEED, &[1_600_054]),
                cmd(route::SET_MOVE_FREQUENCY, &[1_600_054]),
                cmd(route::SET_ANIMATION_FREQUENCY, &[1_600_054]),
            ],
        );
        hero.start_forced_route(route, None, &context, &mut host);
        assert_eq!(
            (
                hero.move_speed,
                hero.move_frequency,
                hero.animation_frequency
            ),
            (5, 5, 5)
        );
    }

    #[test]
    fn auto_move_to_position_walks_to_the_tile_its_variables_hold() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let mut host = TestHost::default();
        host.vars.insert(1_600_054, 1);
        host.vars.insert(1_600_055, 8);
        let mut hero = EventActor::hero();
        hero.body.warp(1, 2);
        hero.force_route(forced(
            ROUTE_SKIP,
            vec![cmd(route::AUTO_MOVE_POSITION, &[1_600_054, 1_600_055])],
        ));
        for _ in 0..120 {
            hero.tick_hero(&context, &mut host);
        }
        assert_eq!((hero.body.tile_x, hero.body.tile_y), (1, 8));
    }

    #[test]
    fn a_forced_route_reads_variables_as_the_common_event_that_issued_it() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        let walk = |origin: Option<u32>| {
            let mut hero = EventActor::hero();
            hero.body.warp(1, 2);
            hero.start_forced_route(
                forced(
                    ROUTE_SKIP,
                    vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
                ),
                origin,
                &context,
                &mut CommonSelfHost,
            );
            (hero.body.target_x, hero.body.target_y)
        };
        assert_eq!(walk(Some(40)), (2, 2), "event 40's tile (6, 2): right");
        assert_eq!(walk(Some(7)), (1, 3), "another event's tile (0, 8): down");
        assert_eq!(walk(None), (1, 3), "no common event: the same");
    }

    #[test]
    fn a_pass_through_character_steps_over_walls_but_not_off_the_map() {
        // The v2 game's prologue walks the hero through a blocked tile with
        // route command 38 (pass-through on): only the map's edge refuses
        // the step.
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (3, 4));
        let walk = |commands: Vec<RouteCommand>, from: (i32, i32)| {
            let mut hero = EventActor::hero();
            hero.body.warp(from.0, from.1);
            hero.force_route(forced(ROUTE_SKIP, commands));
            for _ in 0..40 {
                hero.tick_hero(&context, &mut DetachedHost);
            }
            (hero.body.tile_x, hero.body.tile_y)
        };
        // Right into the wall at (4, 4): refused, then allowed.
        assert_eq!(walk(vec![cmd(2, &[])], (3, 4)), (3, 4));
        assert_eq!(walk(vec![cmd(38, &[]), cmd(2, &[])], (3, 4)), (4, 4));
        // Pass-through off again (39) before the step.
        assert_eq!(
            walk(vec![cmd(38, &[]), cmd(39, &[]), cmd(2, &[])], (3, 4)),
            (3, 4)
        );
        // The edge of the 9 x 9 map still stops it.
        assert_eq!(walk(vec![cmd(38, &[]), cmd(2, &[])], (8, 0)), (8, 0));
        assert_eq!(walk(vec![cmd(38, &[]), cmd(3, &[])], (0, 0)), (0, 0));
    }

    #[test]
    fn forced_routes_run_on_any_page_and_repeat() {
        let (mut event, mut actor) = walker(1, 1, Vec::new(), 0);
        event.pages[0].move_type = 0;
        actor.force_route(forced(ROUTE_REPEAT, vec![cmd(2, &[]), cmd(1, &[])]));
        run(&mut actor, &event, (8, 8), 9);
        assert_eq!(at(&actor), (2, 1));
        run(&mut actor, &event, (8, 8), 40);
        assert!(actor.has_forced_route(), "a repeating route never ends");
        // Forced routes need no page: the hero's.
        let mut hero = EventActor::hero();
        hero.body.warp(4, 6);
        hero.force_route(forced(ROUTE_SKIP, vec![cmd(29, &[5]), cmd(22, &[])]));
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (4, 6));
        for _ in 0..3 {
            hero.tick_hero(&context, &mut DetachedHost);
        }
        assert_eq!((hero.move_speed, hero.body.facing), (5, Direction::Left));
        assert!(!hero.has_forced_route());
    }

    #[test]
    fn non_custom_pages_stand_still() {
        let (mut event, mut actor) = walker(1, 1, vec![cmd(2, &[])], ROUTE_REPEAT);
        event.pages[0].move_type = 0;
        run(&mut actor, &event, (8, 8), 30);
        assert_eq!((at(&actor), actor.body.is_moving), ((1, 1), false));
    }

    #[test]
    fn a_new_page_restarts_from_its_settings() {
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
        run(&mut actor, &event, (8, 8), 9);
        assert_eq!(at(&actor), (2, 1));
        actor.show_page(None, None);
        actor.show_page(Some(0), event.pages.first());
        assert_eq!(actor.body.facing, Direction::Down, "the page's direction");
        run(&mut actor, &event, (8, 8), 9);
        assert_eq!(at(&actor), (3, 1), "the route ran again from the start");
    }

    #[test]
    fn occupies_its_tile_and_its_target() {
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
        assert_eq!(actor.occupied_tiles().collect::<Vec<_>>(), [(1, 1)]);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.occupied_tiles().collect::<Vec<_>>(), [(1, 1), (2, 1)]);
    }

    #[test]
    fn walking_and_idle_columns() {
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000]), cmd(2, &[])], 0);
        let page = &event.pages[0];
        // Standing with idle animation: the neutral pattern first.
        assert_eq!(actor.sheet_column(), 1);
        // Walking with walk animation: the walk cycle.
        actor.body.is_moving = true;
        assert_eq!(actor.sheet_column(), actor.body.animation_column());
        actor.body.is_moving = false;
        // Neither animation: the page's frame.
        actor.options = 0;
        assert_eq!(actor.sheet_column(), usize::from(page.frame));
    }

    /// The sheet columns of `actor` after each of `ticks` ticks.
    fn idle_columns(actor: &mut EventActor, event: &WolfMapEvent, ticks: usize) -> Vec<usize> {
        (0..ticks)
            .map(|_| {
                run(actor, event, (8, 8), 1);
                actor.sheet_column()
            })
            .collect()
    }

    #[test]
    fn idle_animation_steps_to_pattern_two_first() {
        // Frequency 3: threshold 16, passed once 22 ticks add 0.75 each
        // (16.5), and the accumulator starts over after each step.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
        let columns = idle_columns(&mut actor, &event, 88);
        let changes: Vec<(usize, usize)> = columns
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| pair[0] != pair[1])
            .map(|(tick, pair)| (tick + 2, pair[1]))
            .collect();
        // Tick numbers are 1-based; neutral, right foot, neutral, left foot,
        // neutral.
        assert_eq!(changes, [(22, 2), (44, 1), (66, 0), (88, 1)]);
    }

    #[test]
    fn a_resting_frame_of_zero_still_cycles_all_three_columns() {
        // The Sample Game's Inn Cat rests on column 0 yet breathes through
        // 1, 2, 1, 0: the idle cycle is anchored on the neutral column.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
        actor.pattern = 0;
        let columns = idle_columns(&mut actor, &event, 120);
        assert!(columns.contains(&2), "{columns:?}");
        assert!(columns.contains(&0), "{columns:?}");
    }

    #[test]
    fn idle_animation_threshold_follows_the_frequency() {
        // (frequency, ticks of 0.75 to pass its threshold 0 / 6 / 10 / 16 /
        // 24 / 60 / 84 strictly).
        let ticks = [(0, 1), (1, 9), (2, 14), (3, 22), (4, 33), (5, 81), (6, 113)];
        for (frequency, ticks) in ticks {
            let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
            actor.animation_frequency = frequency;
            let columns = idle_columns(&mut actor, &event, ticks);
            assert_eq!(columns[ticks - 1], 2, "frequency {frequency}");
            if ticks > 1 {
                assert_eq!(columns[ticks - 2], 1, "frequency {frequency}");
            }
        }
        // Out-of-range frequencies clamp to the slowest.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
        actor.animation_frequency = 200;
        assert_eq!(idle_columns(&mut actor, &event, 113).pop(), Some(2));
    }

    #[test]
    fn idle_animation_off_resets_and_restarts_from_neutral() {
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
        actor.animation_frequency = 2;
        run(&mut actor, &event, (8, 8), 14);
        assert_eq!(actor.sheet_column(), 2);
        actor.options &= !page_options::IDLE_ANIMATION;
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.sheet_column(), 1, "back to the base pattern");
        // On again: the accumulator and the cycle start from zero.
        actor.options |= page_options::IDLE_ANIMATION;
        run(&mut actor, &event, (8, 8), 13);
        assert_eq!(actor.sheet_column(), 1);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.sheet_column(), 2);
    }

    #[test]
    fn route_option_off_resets_the_idle_cycle() {
        // Idle on, 14 ticks to pattern 2, then Option Off (33).
        let route = vec![cmd(47, &[20]), cmd(33, &[]), cmd(47, &[1000])];
        let (event, mut actor) = walker(1, 1, route, 0);
        actor.animation_frequency = 2;
        run(&mut actor, &event, (8, 8), 18);
        assert_eq!(actor.sheet_column(), 2);
        run(&mut actor, &event, (8, 8), 10);
        assert!(!actor.has_option(page_options::IDLE_ANIMATION));
        assert_eq!(actor.sheet_column(), 1);
    }

    #[test]
    fn route_toggled_idle_animation_breathes_from_its_own_start() {
        // Event 12 of the v2 game's nursery (rabbit): idle off, move
        // frequency 3 (the route starts once the rest timer passes 180),
        // WAIT 50, Option On, WAIT 50, Option Off.
        let route = vec![cmd(47, &[50]), cmd(32, &[]), cmd(47, &[50]), cmd(33, &[])];
        let (event, mut actor) = walker(1, 1, route, 0);
        actor.options = 0x24;
        actor.animation_frequency = 2;
        actor.move_frequency = 3;
        let columns = idle_columns(&mut actor, &event, 300);
        assert_eq!(columns[240], 1, "idle animation still off or just on");
        assert_eq!(columns[250], 2, "first step is pattern 2");
        assert_eq!(columns[255], 2, "held for one more interval");
        assert_eq!(columns[299], 1, "idle animation off again");
    }

    /// The sheet columns drawn while the actor is stepping, each once per
    /// run of equal columns.
    fn walk_columns(actor: &mut EventActor, event: &WolfMapEvent, ticks: usize) -> Vec<usize> {
        let mut columns = Vec::new();
        for _ in 0..ticks {
            run(actor, event, (8, 8), 1);
            if actor.body.is_moving && columns.last() != Some(&actor.sheet_column()) {
                columns.push(actor.sheet_column());
            }
        }
        columns
    }

    #[test]
    fn walk_animation_runs_on_across_consecutive_steps() {
        // Move speed 3 is 8 ticks a step; frequency 2 passes its threshold
        // 10 on the 11th tick of walking, so the cycle only moves on if a
        // step's arrival leaves it alone.
        let route = vec![cmd(2, &[]); 6];
        let (event, mut actor) = walker(1, 1, route, 0);
        actor.options = page_options::WALK_ANIMATION;
        actor.animation_frequency = 2;
        actor.body.animation_frequency = 2;
        let columns = walk_columns(&mut actor, &event, 48);
        assert_eq!(columns, [1, 2, 1, 0, 1]);
        assert!(at(&actor).0 >= 6, "steps run back to back");
    }

    #[test]
    fn walk_animation_returns_to_neutral_after_resting_two_frames() {
        let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(2, &[]), cmd(47, &[1000])], 0);
        actor.options = page_options::WALK_ANIMATION;
        actor.animation_frequency = 2;
        actor.body.animation_frequency = 2;
        // One frame between the steps does not count as walking.
        let columns = walk_columns(&mut actor, &event, 12);
        assert_eq!(columns, [1, 2], "right foot after 11 ticks of walking");
        run(&mut actor, &event, (8, 8), 20);
        assert!(!actor.body.is_moving);
        assert_eq!(actor.body.cycle_index, 0);
        assert_eq!(actor.sheet_column(), 1);
    }

    #[test]
    fn a_page_and_its_route_set_the_walk_animation_frequency() {
        let (event, mut actor) = walker(1, 1, vec![cmd(31, &[5]), cmd(47, &[1000])], 0);
        assert_eq!(actor.body.animation_frequency, 3, "the page's");
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.animation_frequency, 5);
        assert_eq!(actor.body.animation_frequency, 5, "the route command's");
    }

    /// A [`RouteHost`] whose random values, variables, sounds and sprites
    /// a test sets and reads.
    #[derive(Default)]
    struct TestHost {
        /// Random values handed out in order, then 0.
        rolls: Vec<u32>,
        vars: std::collections::HashMap<i32, i32>,
        sounds: Vec<i32>,
    }

    impl RouteHost for TestHost {
        fn random(&mut self) -> u32 {
            if self.rolls.is_empty() {
                0
            } else {
                self.rolls.remove(0)
            }
        }

        fn value(&self, raw: i32) -> i32 {
            if raw < 1_000_000 {
                raw
            } else {
                self.vars.get(&raw).copied().unwrap_or(0)
            }
        }

        fn set_value(&mut self, raw: i32, value: i32) {
            self.vars.insert(raw, value);
        }

        fn play_sound(&mut self, row: i32) {
            self.sounds.push(row);
        }

        /// Row 2 is `CharaChip/New.png`; the others have none.
        fn character_sprite(&self, row: i32) -> Option<String> {
            (row == 2).then(|| "CharaChip/New.png".to_owned())
        }
    }

    /// Ticks `actor` `ticks` times with `settings`, the hero at `hero`.
    fn run_settings(
        actor: &mut EventActor,
        event: &WolfMapEvent,
        hero: (i32, i32),
        settings: CharacterSettings,
        ticks: usize,
        host: &mut TestHost,
    ) {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = RouteContext {
            settings,
            ..context(&tiles, hero)
        };
        for _ in 0..ticks {
            actor.tick(&event.pages[0], &context, host, true);
        }
    }

    const EIGHT: CharacterSettings = CharacterSettings {
        diagonal_sprites: true,
        directions: 8,
    };
    const V1: i32 = 2_000_001;
    const V2: i32 = 2_000_002;

    #[test]
    fn instant_commands_run_in_one_frame_up_to_a_move() {
        // each moves the index on and runs the next command.
        let route = vec![
            cmd(28, &[V1, 5]),
            cmd(55, &[V1, 3]),
            cmd(28, &[V2, V1]),
            cmd(45, &[300]),
            cmd(44, &[2]),
            cmd(46, &[1]),
            cmd(58, &[12]),
            cmd(51, &[]),
            cmd(49, &[]),
            cmd(2, &[]),
            cmd(45, &[-4]),
        ];
        let (event, mut actor) = walker(1, 1, route, 0);
        let mut host = TestHost::default();
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert_eq!(
            (host.vars[&V1], host.vars[&V2]),
            (8, 8),
            "set, add, by reference"
        );
        assert_eq!(actor.opacity, 255, "clamped");
        assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/New.png");
        assert_eq!(host.sounds, [1]);
        assert_eq!((actor.height, actor.pattern, actor.step_units), (12, 1, 2));
        assert_eq!(
            (actor.body.is_moving, actor.body.facing),
            (true, Direction::Right),
            "the move ends the frame"
        );
        run_with(&mut actor, &event, (8, 8), 8, &mut host);
        assert_eq!(actor.opacity, 0, "after the step: clamped up to 0");
        // Pattern 4 and 5 are columns 3 and 4; a sprite row without a file
        // keeps the sprite.
        let (event, mut actor) = walker(1, 1, vec![cmd(57, &[]), cmd(44, &[9])], 0);
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert_eq!(actor.pattern, 4);
        assert_eq!(
            actor.sheet_column(),
            1,
            "the page's idle animation still runs"
        );
        actor.options = 0;
        assert_eq!(actor.sheet_column(), 4);
        assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/Npc.png");
    }

    #[test]
    fn a_wait_ends_the_chain() {
        // "Wait 3" stops the frame; the opacity changes three frames later.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[V1]), cmd(45, &[10])], 0);
        let mut host = TestHost::default();
        host.vars.insert(V1, 3);
        run_with(&mut actor, &event, (8, 8), 3, &mut host);
        assert_eq!(actor.opacity, 255);
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert_eq!(actor.opacity, 10);
    }

    #[test]
    fn random_moves_follow_the_roll_and_the_direction_setting() {
        // Eight directions: `roll & 7`, 5 is down-right.
        let (event, mut actor) = walker(1, 1, vec![cmd(16, &[])], 0);
        let mut host = TestHost {
            rolls: vec![5],
            ..TestHost::default()
        };
        run_settings(&mut actor, &event, (8, 8), EIGHT, 1, &mut host);
        assert_eq!(
            (actor.body.target_x, actor.body.target_y, actor.body.facing),
            (2, 2, Direction::DownRight)
        );
        // Four directions: `roll & 3`, 5 & 3 = 1 is left.
        let (event, mut actor) = walker(3, 3, vec![cmd(16, &[])], 0);
        let mut host = TestHost {
            rolls: vec![5],
            ..TestHost::default()
        };
        let four = CharacterSettings::default();
        run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
        assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
        // Blocked (right into the wall at (4, 4)): tried again with a new
        // roll on the next frame, unless skipped.
        let (event, mut actor) = walker(3, 4, vec![cmd(16, &[]), cmd(47, &[50])], 0);
        let mut host = TestHost {
            rolls: vec![2, 3],
            ..TestHost::default()
        };
        run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
        assert!(!actor.body.is_moving, "refused");
        run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
        assert_eq!(actor.body.target_y, 3, "the next roll: up");
        // Any other setting moves nowhere: retried, or dropped with "Skip".
        let none = CharacterSettings {
            directions: 0,
            ..four
        };
        let (event, mut actor) = walker(1, 1, vec![cmd(16, &[]), cmd(45, &[7])], ROUTE_SKIP);
        run_settings(
            &mut actor,
            &event,
            (8, 8),
            none,
            1,
            &mut TestHost::default(),
        );
        assert_eq!((actor.body.is_moving, actor.opacity), (false, 255));
        run_settings(
            &mut actor,
            &event,
            (8, 8),
            none,
            1,
            &mut TestHost::default(),
        );
        assert_eq!(actor.opacity, 7, "skipped, then the next command");
    }

    #[test]
    fn random_turns_and_faces() {
        // 24: bit 0 set turns as 23, clear as 22.
        let facing_after = |route: Vec<RouteCommand>, rolls: Vec<u32>| {
            let (event, mut actor) = walker(1, 1, route, 0);
            let mut host = TestHost {
                rolls,
                ..TestHost::default()
            };
            run_settings(&mut actor, &event, (8, 8), EIGHT, 1, &mut host);
            actor.body.facing
        };
        let left = facing_after(vec![cmd(23, &[])], vec![]);
        let right = facing_after(vec![cmd(22, &[])], vec![]);
        assert_eq!(facing_after(vec![cmd(24, &[])], vec![3]), left);
        assert_eq!(facing_after(vec![cmd(24, &[])], vec![4]), right);
        // 25: up, right, left, down, then the diagonals.
        for (roll, facing) in [
            (0, Direction::Up),
            (1, Direction::Right),
            (2, Direction::Left),
            (3, Direction::Down),
            (12, Direction::DownLeft),
            (7, Direction::UpRight),
        ] {
            assert_eq!(
                facing_after(vec![cmd(25, &[])], vec![roll]),
                facing,
                "{roll}"
            );
        }
        // Without diagonal sprites a diagonal falls back to a straight
        // facing; with four directions only `roll & 3` counts.
        assert_eq!(
            random_facing(6, 8, Direction::Down, false),
            Some(Direction::Up)
        );
        assert_eq!(
            random_facing(6, 8, Direction::Right, false),
            Some(Direction::Left)
        );
        assert_eq!(
            random_facing(5, 8, Direction::Left, false),
            Some(Direction::Right)
        );
        assert_eq!(
            random_facing(7, 4, Direction::Down, true),
            Some(Direction::Down)
        );
        assert_eq!(random_facing(7, 0, Direction::Down, true), None);
        // A fixed direction keeps its facing.
        let fixed = facing_after(vec![cmd(36, &[]), cmd(25, &[])], vec![0]);
        assert_eq!(fixed, Direction::Down);
    }

    #[test]
    fn facing_the_hero_has_a_diagonal_band() {
        // offsets in half tiles from the event at (4, 6).
        let facing = |hero: (i32, i32), diagonal: bool, from: Direction| {
            let (event, mut actor) = walker(4, 6, Vec::new(), 0);
            let _ = event;
            actor.body.facing = from;
            actor.face_toward(HalfPoint::of_tile(hero.0, hero.1), diagonal);
            actor.body.facing
        };
        let down = Direction::Down;
        assert_eq!(facing((2, 5), true, down), Direction::UpLeft, "4 by 2");
        assert_eq!(
            facing((1, 5), true, down),
            Direction::UpLeft,
            "6 by 2: still"
        );
        assert_eq!(
            facing((0, 5), true, down),
            Direction::Left,
            "8 by 2: straight"
        );
        assert_eq!(facing((5, 8), true, down), Direction::DownRight);
        assert_eq!(facing((4, 3), true, down), Direction::Up);
        assert_eq!(
            facing((4, 6), true, Direction::Left),
            Direction::Left,
            "same place"
        );
        // Without diagonal sprites: vertical, or sideways when facing away.
        assert_eq!(facing((2, 5), false, down), Direction::Up);
        assert_eq!(facing((2, 5), false, Direction::Right), Direction::Left);
        assert_eq!(facing((6, 8), false, Direction::Left), Direction::Right);
        assert_eq!(facing((6, 8), false, Direction::Up), Direction::Down);
        // Route command 26 uses it.
        let (event, mut actor) = walker(4, 6, vec![cmd(26, &[])], 0);
        run_settings(
            &mut actor,
            &event,
            (2, 5),
            EIGHT,
            1,
            &mut TestHost::default(),
        );
        assert_eq!(actor.body.facing, Direction::UpLeft);
    }

    #[test]
    fn jumps_to_a_position() {
        // 62: from (2, 4) to (5, 3) is 6 right and 2 up in
        // half tiles: facing right, isqrt(40) = 6, 2 * ((6 - 3 + 15) / 2) =
        // 18 frames. Arguments are references.
        let (event, mut actor) = walker(2, 4, vec![cmd(62, &[V1, 3])], 0);
        let mut host = TestHost::default();
        host.vars.insert(V1, 5);
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert_eq!(
            (at(&actor), actor.body.facing, actor.jump),
            ((5, 3), Direction::Right, 18)
        );
        // Onto the wall at (4, 4): turned, not moved, tried again.
        let (event, mut actor) = walker(4, 6, vec![cmd(62, &[4, 4]), cmd(45, &[1])], 0);
        run(&mut actor, &event, (8, 8), 3);
        assert_eq!(
            (at(&actor), actor.body.facing, actor.opacity),
            ((4, 6), Direction::Up, 255)
        );
        // In place: no turn, a jump of 2 * ((0 - 3 + 15) / 2) = 12 frames.
        let (event, mut actor) = walker(1, 1, vec![cmd(62, &[1, 1])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!((at(&actor), actor.jump), ((1, 1), 12));
    }

    #[test]
    fn step_units_lengthen_jumps() {
        // 49 makes a step two units: "Jump 1 right" covers
        // isqrt(4) = 2 units, 2 * ((2 - 3 + 15) / 2) = 14 frames, not 12.
        let (event, mut actor) = walker(1, 1, vec![cmd(49, &[]), cmd(21, &[1, 0])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!((at(&actor), actor.jump), ((2, 1), 14));
        let (event, mut actor) = walker(1, 1, vec![cmd(48, &[]), cmd(21, &[1, 0])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.jump, 12);
    }

    #[test]
    fn a_new_page_resets_the_route_state() {
        let (mut event, mut actor) = walker(
            1,
            1,
            vec![cmd(45, &[9]), cmd(44, &[2]), cmd(50, &[]), cmd(49, &[])],
            0,
        );
        run_with(&mut actor, &event, (8, 8), 1, &mut TestHost::default());
        assert_eq!((actor.opacity, actor.pattern, actor.step_units), (9, 0, 2));
        assert!(actor.sprite.is_some());
        event.pages[0].opacity = 128;
        actor.show_page(None, None);
        actor.show_page(Some(0), event.pages.first());
        assert_eq!(
            (actor.opacity, actor.pattern, actor.step_units),
            (128, 1, 1)
        );
        assert_eq!(actor.sprite, None);
    }

    #[test]
    fn the_facing_saved_on_start_comes_back_unless_forgotten() {
        let hero = HalfPoint::of_tile(4, 2);
        let started = || {
            let (event, mut actor) = walker(4, 6, Vec::new(), 0);
            actor.turn_on_start(hero, true);
            assert_eq!(actor.body.facing, Direction::Up, "toward the hero");
            (event, actor)
        };
        let (_, mut actor) = started();
        actor.turn_on_start(HalfPoint::of_tile(0, 6), true);
        assert_eq!(actor.body.facing, Direction::Up, "turns once per start");
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Down);
        actor.body.facing = Direction::Left;
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Left, "only after a turn");
        // A forced route, a jump or a page with another facing forgets it.
        let (_, mut actor) = started();
        actor.force_route(forced(0, Vec::new()));
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Up);
        let (event, mut actor) = started();
        let mut page = event.pages[0].clone();
        page.direction = 4;
        actor.show_page(None, None);
        actor.show_page(Some(1), Some(&page));
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Left);
        let (event, mut actor) = started();
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        actor.forced = Some(ForcedRoute {
            route: forced(0, vec![cmd(21, &[0, 0])]),
            index: 0,
            common_event: None,
        });
        actor.tick(
            &event.pages[0],
            &context(&tiles, (8, 8)),
            &mut DetachedHost,
            true,
        );
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Up, "jumped");
        // With a fixed direction it neither turns nor comes back.
        let (_, mut actor) = walker(4, 6, Vec::new(), 0);
        actor.options |= page_options::FIXED_DIRECTION;
        actor.turn_on_start(hero, true);
        assert_eq!(actor.body.facing, Direction::Down);
        actor.options &= !page_options::FIXED_DIRECTION;
        actor.body.facing = Direction::Right;
        actor.options |= page_options::FIXED_DIRECTION;
        actor.restore_facing();
        assert_eq!(actor.body.facing, Direction::Right);
    }

    /// An event at `(x, y)` with move type `move_type` and move frequency
    /// `frequency`, facing down.
    fn mover(x: i32, y: i32, move_type: u8, frequency: u8) -> (WolfMapEvent, EventActor) {
        let mut event = test_event(0, x, y, 0, Vec::new());
        let page = &mut event.pages[0];
        page.graphic_name = wolf_parsers::WolfString::new("CharaChip/Npc.png");
        page.move_type = move_type;
        page.movement_settings = [3, 3, frequency];
        let mut actor = EventActor::new(&event);
        actor.show_page(Some(0), event.pages.first());
        (event, actor)
    }

    /// Whether a tick that `needs_route_world` says needs none is the same as
    /// the full tick, over a long run of every move type and frequency, with
    /// a route wait and a forced route thrown in.
    #[test]
    fn a_tick_without_route_world_matches_the_full_tick() {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        for move_type in [0, MOVE_TYPE_CUSTOM, MOVE_TYPE_RANDOM, MOVE_TYPE_TOWARD_HERO] {
            for frequency in 0..=6u8 {
                for autonomous in [false, true] {
                    for frame_step in [1u32, 2] {
                        let (event, mut actor) = mover(2, 2, move_type, frequency);
                        actor.wait = 3;
                        let mut skipped = 0;
                        for _ in 0..500 {
                            let page = event.pages.first();
                            let mut context = context(&tiles, (6, 6));
                            context.frame_step = frame_step;
                            let cheap = !actor.needs_route_world(page, autonomous, frame_step);
                            let mut light = actor.clone();
                            if cheap {
                                light.tick_without_world(page, autonomous, frame_step);
                            }
                            actor.tick(&event.pages[0], &context, &mut DetachedHost, autonomous);
                            if cheap {
                                skipped += 1;
                                assert_eq!(
                                    light, actor,
                                    "type {move_type} frequency {frequency} autonomous {autonomous}"
                                );
                            }
                        }
                        if move_type == 0 || !autonomous {
                            assert_eq!(skipped, 500, "a stationary actor never needs the world");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_actor_with_a_forced_route_or_mid_step_needs_the_route_world() {
        let (event, mut actor) = mover(2, 2, 0, 3);
        let page = event.pages.first();
        assert!(!actor.needs_route_world(page, true, 1));
        actor.body.is_moving = true;
        assert!(actor.needs_route_world(page, true, 1));
        actor.body.is_moving = false;
        actor.jump = 4;
        assert!(actor.needs_route_world(page, true, 1));
        actor.jump = 0;
        actor.forced = Some(ForcedRoute {
            route: forced(0, vec![cmd(21, &[0, 0])]),
            index: 0,
            common_event: None,
        });
        assert!(actor.needs_route_world(page, false, 1));
    }

    #[test]
    fn a_random_page_needs_the_route_world_only_on_the_frame_it_may_move() {
        // Frequency 3: moves once the timer is above 180.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 3);
        let page = event.pages.first();
        assert!(!actor.needs_route_world(page, true, 1));
        actor.idle_frames = 179;
        assert!(!actor.needs_route_world(page, true, 1), "181 not reached");
        actor.idle_frames = 180;
        assert!(
            actor.needs_route_world(page, true, 1),
            "this frame makes 181"
        );
        assert!(!actor.needs_route_world(page, false, 1), "not autonomous");
    }

    #[test]
    fn random_pages_move_once_twenty_frequency_squared_frames_pass() {
        // Frequency 3: 180 frames at rest are not enough (`> 20 * 3 * 3`).
        // Roll 0 (`% 6` below 4) takes a random step; its direction roll 0
        // is down.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 3);
        run(&mut actor, &event, (8, 8), 180);
        assert!(!actor.body.is_moving);
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving);
        assert_eq!(actor.body.target_y, 3);
        // Frequency 0 moves on the first frame at rest.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 0);
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving);
    }

    #[test]
    fn random_pages_wait_again_or_step_forward_by_the_roll() {
        // Roll 5 starts the wait over; roll 4 steps forward (facing left).
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 1);
        actor.body.facing = Direction::Left;
        let mut host = TestHost {
            rolls: vec![5, 4],
            ..TestHost::default()
        };
        run_with(&mut actor, &event, (8, 8), 21, &mut host);
        assert_eq!(host.rolls, [4], "one roll at frame 21");
        assert!(!actor.body.is_moving, "waits again");
        run_with(&mut actor, &event, (8, 8), 20, &mut host);
        assert!(!actor.body.is_moving);
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert!(actor.body.is_moving);
        assert_eq!(
            (actor.body.target_x, actor.body.facing),
            (1, Direction::Left)
        );
    }

    #[test]
    fn blocked_random_steps_neither_turn_nor_wait_again() {
        // Left of the wall at (4, 4): roll 0, then direction 2 (right).
        let (event, mut actor) = mover(3, 4, MOVE_TYPE_RANDOM, 0);
        let mut host = TestHost {
            rolls: vec![0, 2, 0, 2],
            ..TestHost::default()
        };
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert!(!actor.body.is_moving);
        assert_eq!(actor.body.facing, Direction::Down, "no turn");
        // The timer stayed above the threshold: it tries again next frame.
        run_with(&mut actor, &event, (8, 8), 1, &mut host);
        assert!(host.rolls.is_empty());
    }

    #[test]
    fn toward_hero_pages_head_for_the_hero_only_when_near() {
        // The hero 3 tiles right (6 half tiles): roll 0 steps toward it.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
        run(&mut actor, &event, (5, 2), 1);
        assert_eq!(
            (actor.body.target_x, actor.body.facing),
            (3, Direction::Right)
        );
        // 10 tiles away (20 half tiles): a random step, whose direction
        // roll 1 is left.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
        let mut host = TestHost {
            rolls: vec![1],
            ..TestHost::default()
        };
        run_with(&mut actor, &event, (7, 7), 1, &mut host);
        assert_eq!(actor.body.target_x, 1);
        // Near, roll 4 is a random step and roll 5 a step forward.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
        let mut host = TestHost {
            rolls: vec![5],
            ..TestHost::default()
        };
        run_with(&mut actor, &event, (5, 2), 1, &mut host);
        assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
    }

    #[test]
    fn toward_hero_steps_turn_first_and_try_the_other_axis() {
        // Left of the wall at (4, 4), the hero up and right: the longer
        // horizontal step is blocked but turns the event, then it steps up.
        let (event, mut actor) = mover(3, 4, MOVE_TYPE_TOWARD_HERO, 0);
        run(&mut actor, &event, (6, 3), 1);
        assert_eq!((actor.body.target_x, actor.body.target_y), (3, 3));
        assert_eq!(actor.body.facing, Direction::Up);
        // A tie (one tile each way) is broken by `random & 1`: 1 favours
        // the vertical.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
        let mut host = TestHost {
            rolls: vec![0, 1],
            ..TestHost::default()
        };
        run_with(&mut actor, &event, (3, 3), 1, &mut host);
        assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
        // Eight directions: the diagonal toward the hero.
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
        run_settings(
            &mut actor,
            &event,
            (5, 3),
            EIGHT,
            1,
            &mut TestHost::default(),
        );
        assert_eq!((actor.body.target_x, actor.body.target_y), (3, 3));
        assert_eq!(actor.body.facing, Direction::DownRight);
    }

    #[test]
    fn autonomous_movement_waits_while_the_main_event_runs() {
        let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 0);
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = context(&tiles, (8, 8));
        for _ in 0..30 {
            actor.tick(&event.pages[0], &context, &mut DetachedHost, false);
        }
        assert!(!actor.body.is_moving);
        actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
        assert!(actor.body.is_moving, "the timer kept counting");
    }

    #[test]
    fn route_frequencies_gate_custom_routes_but_not_forced_ones() {
        // A custom route at frequency 1 waits 20 frames after each turn.
        let (mut event, mut actor) = walker(2, 2, vec![cmd(9, &[]), cmd(10, &[])], ROUTE_REPEAT);
        event.pages[0].movement_settings = [3, 3, 1];
        actor.page = None;
        actor.show_page(Some(0), event.pages.first());
        run(&mut actor, &event, (8, 8), 21);
        assert_eq!(actor.body.facing, Direction::Left);
        run(&mut actor, &event, (8, 8), 20);
        assert_eq!(actor.body.facing, Direction::Left);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.facing, Direction::Right);
        // A forced route runs every frame whatever the page's frequency.
        actor.force_route(MovementRoute {
            unknown: [0; 5],
            flags: 0,
            commands: vec![cmd(11, &[]), cmd(8, &[])],
        });
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.facing, Direction::Up);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.facing, Direction::Down);
    }

    #[test]
    fn the_forced_route_can_be_read_and_is_replaced_whole() {
        let (_, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
        assert_eq!(actor.forced_route(), None);
        let first = forced(ROUTE_SKIP, vec![cmd(0, &[])]);
        let second = forced(ROUTE_SKIP | ROUTE_WAIT, vec![cmd(1, &[]), cmd(1, &[])]);
        actor.force_route(first.clone());
        assert_eq!(actor.forced_route(), Some(&first));
        actor.force_route(second.clone());
        assert_eq!(
            actor.forced_route(),
            Some(&second),
            "the new route took the slot"
        );
        actor.cancel_forced_route();
        assert_eq!(actor.forced_route(), None);
    }
}
