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
//! that does not repeat puts the page's route back where it was. A forced route runs whatever the page's move type, and the
//! hero takes them too ([`EventActor::hero`]).

use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};
use wolf_parsers::{MovementRoute, RouteCommand};

use crate::animation::idle_column;
use crate::collision::{CollisionWorld, MapCollision};
use crate::contact::{self, HalfPoint};
use crate::direction::Direction;
use crate::path::auto_move_step;
use crate::player::Player;

/// Page move type running [`WolfEventPage::route`] ("Custom").
pub const MOVE_TYPE_CUSTOM: u8 = 1;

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
}

/// A route command 201 gave a character, applied by the
/// [`crate::EventRunner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRoute {
    pub target: RouteTarget,
    pub route: MovementRoute,
}

/// A forced route and the index of its next command.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ForcedRoute {
    route: MovementRoute,
    index: usize,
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
    pub const MOVE_TOWARD_LEADER: u8 = 17;
    pub const MOVE_AWAY_FROM_LEADER: u8 = 18;
    pub const STEP_FORWARD: u8 = 19;
    pub const STEP_BACKWARD: u8 = 20;
    /// Jump `args[0]` steps right and `args[1]` down (negative: left, up).
    pub const JUMP: u8 = 21;
    pub const TURN_RIGHT: u8 = 22;
    pub const TURN_LEFT: u8 = 23;
    pub const FACE_TOWARD_LEADER: u8 = 26;
    pub const FACE_AWAY_FROM_LEADER: u8 = 27;
    pub const SET_MOVE_SPEED: u8 = 29;
    pub const SET_MOVE_FREQUENCY: u8 = 30;
    pub const SET_ANIMATION_FREQUENCY: u8 = 31;
    /// `32..=41`: idle animation on / off, walk animation on / off, fixed
    /// direction on / off, pass-through on / off, above characters on / off.
    pub const OPTION_FIRST: u8 = 32;
    pub const OPTION_LAST: u8 = 41;
    pub const WAIT: u8 = 47;
    /// One step toward a position.
    pub const APPROACH_POSITION: u8 = 54;
    /// Auto Move to a position: walks a path until it arrives.
    pub const AUTO_MOVE_POSITION: u8 = 60;
}

/// Ticks per tile by move speed `0..=6` ("0: Slowest" .. "6: Fastest").
/// Provisional: standard (3) matches the hero's 8-tick walk; the doubling
/// per level is not confirmed.
const MOVE_SPEED_TICKS: [u8; 7] = [64, 32, 16, 8, 4, 2, 1];
/// Ticks between route commands by move frequency `0..=6` ("0: Every
/// Frame" .. "6: Extra Long"). Provisional beyond `0`, the only value the
/// Sample Game's routes use.
const MOVE_FREQUENCY_TICKS: [u32; 7] = [0, 4, 8, 16, 32, 64, 128];
/// Game.exe position units per step: 1, or 2 when Game.dat
/// settings byte 8 is 1 (boot default 0, Sample Game 0). Steps
/// and jumps both move by it, so it only shows in a jump's length;
/// settings byte 8 = 1 is not modelled.
const JUMP_UNIT: i32 = 1;
/// Added to a jump's distance in its duration.
const JUMP_FRAMES_BASE: i32 = 15;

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

/// What a route command needs from the world around the actor.
pub struct RouteContext<'a, C> {
    /// The map's tiles, for Auto Move paths.
    pub map: &'a MapCollision<'a>,
    /// Tiles plus every other solid character, for actual steps.
    pub world: &'a C,
    /// The player's tile ("the leader").
    pub leader: (i32, i32),
}

/// A map event's live state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventActor {
    /// Position, facing, steps and walk animation.
    pub body: Player,
    /// Index of the page the settings below come from.
    pub page: Option<usize>,
    /// [`page_options`] bits, changed by route commands.
    pub options: u8,
    pub animation_frequency: u8,
    pub move_speed: u8,
    pub move_frequency: u8,
    route_index: usize,
    wait: u32,
    /// Frames left of a jump (route command 21); the route waits for it.
    jump: u32,
    finished: bool,
    /// The route of a command 201, run before the page's.
    forced: Option<ForcedRoute>,
    /// Half-tile units the event stands up and left of its tile, from the
    /// page shown when the map loaded ([`crate::contact::placed`]).
    shift: (i32, i32),
    /// The last step a route command tried, for the event's touch check.
    attempt: Option<StepAttempt>,
}

/// A step a route command tried (Game.exe's step functions..):
/// where it leads and whether the map or a character refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepAttempt {
    pub target: (i32, i32),
    pub refused: bool,
}

impl EventActor {
    /// `event` at rest on its map position; its page is chosen later with
    /// [`Self::show_page`].
    pub fn new(event: &WolfMapEvent) -> Self {
        Self {
            body: Player::new(event.x, event.y),
            page: None,
            options: 0,
            animation_frequency: 3,
            move_speed: 3,
            move_frequency: 3,
            route_index: 0,
            wait: 0,
            jump: 0,
            finished: false,
            forced: None,
            shift: (0, 0),
            attempt: None,
        }
    }

    /// The hero's settings, for its forced routes: the
    /// [`crate::EventRunner`] swaps the player in as the body while one
    /// runs. Provisional: move speed 3 (the hero's 8-tick walk) and move
    /// frequency 0 (every frame); Game.exe's defaults for the hero were not
    /// confirmed.
    pub fn hero() -> Self {
        Self {
            body: Player::new(0, 0),
            page: None,
            options: 0,
            animation_frequency: 3,
            move_speed: 3,
            move_frequency: 0,
            route_index: 0,
            wait: 0,
            jump: 0,
            finished: false,
            forced: None,
            shift: (0, 0),
            attempt: None,
        }
    }

    /// Starts `route` as the forced route, from its first command,
    /// replacing any forced route running. The page's route stays where it
    /// is.
    pub fn force_route(&mut self, route: MovementRoute) {
        self.forced = Some(ForcedRoute { route, index: 0 });
        self.wait = 0;
    }

    /// Whether a forced route is running.
    pub fn has_forced_route(&self) -> bool {
        self.forced.is_some()
    }

    /// Switches to page `index` (`page` being that page): a new page brings
    /// its facing, options and speeds and restarts its route. The position
    /// is kept. The same page again changes nothing.
    pub fn show_page(&mut self, index: Option<usize>, page: Option<&WolfEventPage>) {
        if index == self.page {
            return;
        }
        self.page = index;
        self.route_index = 0;
        self.wait = 0;
        self.finished = false;
        if let Some(page) = page {
            self.body.facing = Direction::from_numpad(page.direction).unwrap_or(Direction::Down);
            self.options = page.flags;
            self.animation_frequency = page.animation_frequency();
            self.move_speed = page.move_speed();
            self.move_frequency = page.move_frequency();
        }
    }

    pub fn has_option(&self, option: u8) -> bool {
        self.options & option != 0
    }

    /// Places the event half a tile up / left as `page` asks (Game.exe does
    /// it once, when the map loads).
    pub fn place(&mut self, page: Option<&WolfEventPage>) {
        let at = contact::placed(0, 0, page);
        self.shift = (-at.x, -at.y);
    }

    /// Where Game.exe has the event, in half tiles: its tile, or the tile
    /// it is stepping to (a step moves the position at once and the drawing
    /// follows), less its half-tile shift.
    pub fn position(&self) -> HalfPoint {
        let (x, y) = if self.body.is_moving {
            (self.body.target_x, self.body.target_y)
        } else {
            (self.body.tile_x, self.body.tile_y)
        };
        self.shifted(x, y)
    }

    /// Tile `(x, y)` in half tiles, less the event's half-tile shift.
    pub fn shifted(&self, x: i32, y: i32) -> HalfPoint {
        let at = HalfPoint::of_tile(x, y);
        HalfPoint {
            x: at.x.saturating_sub(self.shift.0),
            y: at.y.saturating_sub(self.shift.1),
        }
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

    /// The sheet column to draw on tick `tick` for `page`: the walk cycle
    /// while stepping with "Walk Animation", the idle cycle while standing
    /// with "Idle Animation", else the page's frame.
    pub fn sheet_column(&self, page: &WolfEventPage, tick: u64) -> usize {
        if self.body.is_moving {
            if self.has_option(page_options::WALK_ANIMATION) {
                return self.body.animation_column();
            }
        } else if self.has_option(page_options::IDLE_ANIMATION) {
            return idle_column(self.animation_frequency, tick);
        }
        usize::from(page.frame)
    }

    /// Advances one tick: a step under way moves on; at rest on a tile, the
    /// forced route, or else a "Custom" page's route, runs at most one
    /// command per tick, then waits per its move frequency.
    pub fn tick<C: CollisionWorld>(&mut self, page: &WolfEventPage, context: &RouteContext<'_, C>) {
        self.advance(Some(page), context);
    }

    /// [`Self::tick`] for the hero, which has only forced routes.
    pub fn tick_hero<C: CollisionWorld>(&mut self, context: &RouteContext<'_, C>) {
        self.advance(None, context);
    }

    fn advance<C: CollisionWorld>(
        &mut self,
        page: Option<&WolfEventPage>,
        context: &RouteContext<'_, C>,
    ) {
        if self.body.is_moving {
            if !self.body.advance_step() {
                return;
            }
            self.body.reset_animation();
        }
        // Game.exe counts a jump down each frame and runs no
        // route command while it lasts.
        if self.jump > 0 {
            self.jump -= 1;
            if self.jump > 0 {
                return;
            }
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        if let Some(forced) = self.forced.take() {
            self.forced = self.follow_forced(forced, context);
            return;
        }
        let Some(page) = page.filter(|page| page.move_type == MOVE_TYPE_CUSTOM) else {
            return;
        };
        if self.finished {
            return;
        }
        let Some(command) = page.route.get(self.route_index) else {
            self.end_of_route(page.route_flags);
            return;
        };
        if self.run(command, page.route_flags, context) {
            self.route_index += 1;
            self.wait_after_command();
            if self.route_index >= page.route.len() {
                self.end_of_route(page.route_flags);
            }
        }
    }

    /// Runs the forced route's next command; the route, or `None` once it
    /// ended. It ends when its next command is asked for and there is none,
    /// so after its last step is walked; with "Repeat" it starts over.
    fn follow_forced<C: CollisionWorld>(
        &mut self,
        mut forced: ForcedRoute,
        context: &RouteContext<'_, C>,
    ) -> Option<ForcedRoute> {
        let flags = forced.route.flags;
        let Some(command) = forced.route.commands.get(forced.index) else {
            forced.index = 0;
            return (flags & ROUTE_REPEAT != 0).then_some(forced);
        };
        if self.run(command, flags, context) {
            forced.index += 1;
            self.wait_after_command();
        }
        Some(forced)
    }

    /// The pause after a route command, per the move frequency.
    fn wait_after_command(&mut self) {
        let level = usize::from(self.move_frequency).min(MOVE_FREQUENCY_TICKS.len() - 1);
        self.wait = self.wait.max(MOVE_FREQUENCY_TICKS[level]);
    }

    fn end_of_route(&mut self, flags: u8) {
        if flags & ROUTE_REPEAT != 0 {
            self.route_index = 0;
        } else {
            self.finished = true;
        }
    }

    /// Runs `command`; true when it is done and the route moves on.
    fn run<C: CollisionWorld>(
        &mut self,
        command: &RouteCommand,
        flags: u8,
        context: &RouteContext<'_, C>,
    ) -> bool {
        let arg = |i: usize| command.args.get(i).copied().unwrap_or(0);
        let here = (self.body.tile_x, self.body.tile_y);
        match command.id {
            route::MOVE_FIRST..=route::MOVE_LAST => {
                let direction = ROUTE_DIRECTIONS[usize::from(command.id - route::MOVE_FIRST)];
                self.step(direction, flags, context)
            }
            route::FACE_FIRST..=route::FACE_LAST => {
                self.face(ROUTE_DIRECTIONS[usize::from(command.id - route::FACE_FIRST)]);
                true
            }
            route::MOVE_TOWARD_LEADER | route::MOVE_AWAY_FROM_LEADER => {
                let Some(toward) = toward(here, context.leader) else {
                    return true;
                };
                let direction = if command.id == route::MOVE_TOWARD_LEADER {
                    toward
                } else {
                    toward.opposite()
                };
                self.step(direction, flags, context)
            }
            route::STEP_FORWARD => self.step(self.body.facing, flags, context),
            route::JUMP => {
                self.jump_by(arg(0), arg(1), context);
                true
            }
            route::STEP_BACKWARD => {
                let facing = self.body.facing;
                let done = self.step(facing.opposite(), flags, context);
                self.body.facing = facing;
                done
            }
            route::TURN_RIGHT | route::TURN_LEFT => {
                let (dx, dy) = self.body.facing.to_delta();
                // Screen y points down: a right turn maps (dx, dy) to (-dy, dx).
                let turned = if command.id == route::TURN_RIGHT {
                    Direction::from_delta(-dy, dx)
                } else {
                    Direction::from_delta(dy, -dx)
                };
                if let Some(direction) = turned {
                    self.face(direction);
                }
                true
            }
            route::FACE_TOWARD_LEADER | route::FACE_AWAY_FROM_LEADER => {
                if let Some(direction) = toward(here, context.leader) {
                    self.face(if command.id == route::FACE_TOWARD_LEADER {
                        direction
                    } else {
                        direction.opposite()
                    });
                }
                true
            }
            route::SET_MOVE_SPEED => {
                self.move_speed = level(arg(0));
                true
            }
            route::SET_MOVE_FREQUENCY => {
                self.move_frequency = level(arg(0));
                true
            }
            route::SET_ANIMATION_FREQUENCY => {
                self.animation_frequency = level(arg(0));
                true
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
                }
                true
            }
            route::WAIT => {
                self.wait = u32::try_from(arg(0)).unwrap_or(0);
                true
            }
            route::APPROACH_POSITION => match toward(here, (arg(0), arg(1))) {
                Some(direction) => self.step(direction, flags, context),
                None => true,
            },
            route::AUTO_MOVE_POSITION => {
                let goal = (arg(0), arg(1));
                if here == goal {
                    return true;
                }
                let moved = auto_move_step(context.map, here, goal)
                    .is_some_and(|direction| self.try_step(direction, context));
                // Runs until it arrives; only "Skip" drops a stuck one.
                !moved && flags & ROUTE_SKIP != 0
            }
            // Not implemented yet (random moves, jump to position, variables, sprite,
            // opacity, sound, patterns, half-tile movement, height, approach
            // event): skipped.
            _ => true,
        }
    }

    /// Route command 21: jumps `dx` steps right and `dy` down.
    /// A real jump turns toward its longer axis (vertical on ties) unless
    /// the direction is fixed, then lands only on a tile that takes it
    /// ([`CollisionWorld::can_land`]); otherwise it stays, turned. A jump in
    /// place checks nothing. Landing moves at once; the jump lasts
    /// `2 * ((isqrt(dx^2 + dy^2) - move speed + 15) / 2)` frames, in
    /// Game.exe's position units ([`JUMP_UNIT`]), with its 32-bit
    /// arithmetic. Either way the route goes on: the command is done.
    fn jump_by<C: CollisionWorld>(&mut self, dx: i32, dy: i32, context: &RouteContext<'_, C>) {
        let (x, y) = (
            self.body.tile_x.wrapping_add(dx),
            self.body.tile_y.wrapping_add(dy),
        );
        if dx != 0 || dy != 0 {
            let facing = if dx.unsigned_abs() > dy.unsigned_abs() {
                if dx < 0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if dy < 0 {
                Direction::Up
            } else {
                Direction::Down
            };
            self.face(facing);
            if !context.world.can_land(x, y) {
                return;
            }
        }
        self.body.warp(x, y);
        let (ux, uy) = (dx.wrapping_mul(JUMP_UNIT), dy.wrapping_mul(JUMP_UNIT));
        let squared = ux.wrapping_mul(ux).wrapping_add(uy.wrapping_mul(uy));
        // `cvttsd2si` of the square root: a wrapped negative sum is NaN,
        // which converts to `i32::MIN`.
        let distance = squared.checked_isqrt().unwrap_or(i32::MIN);
        let half = distance
            .wrapping_sub(i32::from(self.move_speed))
            .wrapping_add(JUMP_FRAMES_BASE)
            / 2;
        self.jump = u32::try_from(half.wrapping_mul(2)).unwrap_or(0);
    }

    /// Turns to `direction` unless the direction is fixed.
    fn face(&mut self, direction: Direction) {
        if !self.has_option(page_options::FIXED_DIRECTION) {
            self.body.facing = direction;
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
        self.try_step(direction, context) || flags & ROUTE_SKIP != 0
    }

    fn try_step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        context: &RouteContext<'_, C>,
    ) -> bool {
        self.face(direction);
        let level = usize::from(self.move_speed).min(MOVE_SPEED_TICKS.len() - 1);
        let started = self
            .body
            .begin_step(direction, MOVE_SPEED_TICKS[level], context.world);
        let (dx, dy) = direction.to_delta();
        self.attempt = Some(StepAttempt {
            target: (
                self.body.tile_x.saturating_add(dx),
                self.body.tile_y.saturating_add(dy),
            ),
            refused: !started,
        });
        started
    }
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
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let context = RouteContext {
            map: &tiles,
            world: &tiles,
            leader,
        };
        for _ in 0..ticks {
            actor.tick(&event.pages[0], &context);
        }
    }

    fn at(actor: &EventActor) -> (i32, i32) {
        (actor.body.tile_x, actor.body.tile_y)
    }

    #[test]
    fn faces_the_leader_every_frame() {
        // Menu Man and Taiga: "Face Toward Leader", repeat + skip.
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
        // "Wait 5": five idle ticks after its own, then the next command.
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[5]), cmd(3, &[])], 0);
        run(&mut actor, &event, (8, 8), 6);
        assert!(!actor.body.is_moving);
        run(&mut actor, &event, (8, 8), 1);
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
        run(&mut actor, &event, (8, 8), 1);
        assert!(actor.body.is_moving, "the next command ran");
        assert_eq!(actor.body.facing, Direction::Right);
        // Faster characters jump shorter: speed 6 gives 2 * (9 / 2) = 8.
        let (event, mut actor) = walker(1, 1, vec![cmd(29, &[6]), cmd(21, &[0, 0])], 0);
        run(&mut actor, &event, (8, 8), 2);
        assert_eq!(actor.jump, 8);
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
        // jump only turns, and the route goes on at once.
        let (event, mut actor) = walker(2, 2, vec![cmd(21, &[2, 2]), cmd(3, &[])], 0);
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(
            (at(&actor), actor.body.facing, actor.jump),
            ((2, 2), Direction::Down, 0)
        );
        run(&mut actor, &event, (8, 8), 1);
        assert_eq!(actor.body.target_y, 1, "the step up began");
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
        let context = RouteContext {
            map: &tiles,
            world: &tiles,
            leader: (1, 1),
        };
        for _ in 0..12 {
            hero.tick_hero(&context);
        }
        assert!(hero.has_forced_route());
        hero.tick_hero(&context);
        assert!(!hero.has_forced_route());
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
        let context = RouteContext {
            map: &tiles,
            world: &tiles,
            leader: (4, 6),
        };
        for _ in 0..3 {
            hero.tick_hero(&context);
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
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[100]), cmd(2, &[])], 0);
        let page = &event.pages[0];
        // Standing with idle animation (0x23): the idle cycle.
        assert_eq!(actor.sheet_column(page, 0), 1);
        assert_eq!(actor.sheet_column(page, 30), 0);
        // Walking with walk animation: the walk cycle.
        run(&mut actor, &event, (8, 8), 103);
        assert!(actor.body.is_moving);
        assert_eq!(actor.sheet_column(page, 0), actor.body.animation_column());
        // Neither animation: the page's frame.
        actor.options = 0;
        assert_eq!(actor.sheet_column(page, 30), usize::from(page.frame));
    }
}
