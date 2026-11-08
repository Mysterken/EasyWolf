//! Player entity: grid movement, sub-tile interpolation, and the walking animation cycle.

use crate::animation::{DEFAULT_STEP_ACCUMULATION, WALK_CYCLE_SEQUENCE, animation_threshold};
use crate::collision::{CollisionWorld, Mover};
use crate::contact::{HalfPoint, STEP_UNITS, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::follower::{FOLLOWER_COUNT, Follower};
use crate::input::InputSnapshot;

/// Ticks per tile step when walking (at 60 Hz: 7.5 tiles/s).
pub const DEFAULT_WALK_TICKS: u8 = 8;
/// Advance per frame, in quarter pixels, by move speed `0..=6` ("0: Slowest"
/// .. "6: Fastest") when `Game.dat` carries no speed table: the doubling
/// per level of the standard sample.
pub const DEFAULT_SPEED_TABLE: [u16; 7] = [1, 2, 4, 8, 16, 32, 64];
/// Pixels per tile until the game's tile size is known.
pub const DEFAULT_TILE_SIZE: i32 = 16;
/// The move speed a character starts with: standard.
pub const DEFAULT_MOVE_SPEED: u8 = 3;
/// Ticks per tile step when sprinting (at 60 Hz: 15 tiles/s). Game.exe has no
/// sprint, so no input selects it; kept for API compatibility.
pub const DEFAULT_SPRINT_TICKS: u8 = 4;

/// Half tiles one pixel movement may cross on an axis; Game.exe has no
/// limit (a huge move on an open loop would never end).
const PIXEL_MOVE_LIMIT: i32 = 1 << 16;

/// `at` moved `x` / `y` half tiles.
fn offset(at: HalfPoint, x: i32, y: i32) -> HalfPoint {
    HalfPoint {
        x: at.x.saturating_add(x),
        y: at.y.saturating_add(y),
    }
}

/// One axis of [`Player::pixel_move`]: `moved` pixels (not 0) from `at`,
/// `pixel` pixels already past it, half tiles of `half` pixels. `blocked`
/// tests the way on from a position, `along` moves one along the axis.
/// Returns the pixels past the half tile reached. The sign of `moved`
/// picks the loop, which keeps going with what is left, whatever its sign.
fn pixel_axis(
    at: &mut HalfPoint,
    pixel: i32,
    moved: i32,
    half: i32,
    blocked: &dyn Fn(HalfPoint) -> bool,
    along: fn(HalfPoint, i32) -> HalfPoint,
) -> i32 {
    let forward = moved > 0;
    let mut left = moved;
    for _ in 0..PIXEL_MOVE_LIMIT {
        if blocked(*at) {
            // Back to the half tile going right / down; at most to it
            // going left / up.
            return if forward { 0 } else { pixel + left.max(-pixel) };
        }
        let total = pixel.saturating_add(left);
        if (forward && total < half) || (!forward && total >= 0) {
            return total;
        }
        if forward {
            *at = along(*at, 1);
            left -= half;
        } else {
            *at = along(*at, -1);
            left += half;
        }
        if left == 0 {
            break;
        }
    }
    pixel
}

/// Sprite sheet column of the neutral standing pose.
pub(crate) const NEUTRAL_COLUMN: usize = 1;
/// The walk animation's frequency: a pattern change
/// after 11 frame steps.
const DEFAULT_ANIMATION_FREQUENCY: u8 = 2;

/// The player character on the tile grid.
///
/// Movement is tile-locked: a step starts only from rest on a tile, runs for
/// `step_duration` ticks, and always completes. Holding a direction chains the
/// next step on the arrival tick, so continuous movement never pauses.
///
/// With [`Self::step_units`] set the character moves in Game.exe's units of
/// half a tile instead: it may stand half a tile right of or below
/// its tile ([`Self::half`]), steps by that many units, and asks
/// [`CollisionWorld::is_unit_step_open`].
#[derive(Debug, Clone, PartialEq)]
pub struct Player {
    /// The tile holding the position (Game.exe's position halved).
    pub tile_x: i32,
    pub tile_y: i32,
    /// Destination of the current step; equals the tile position when idle.
    pub target_x: i32,
    pub target_y: i32,
    /// Units (0 or 1) the position lies right of / below [`Self::tile_x`]
    /// / [`Self::tile_y`]; always 0 with whole-tile movement.
    pub half: (i32, i32),
    /// The same for the step's destination.
    pub target_half: (i32, i32),
    /// Game.exe's position units per step (1 or 2), when the
    /// character moves in half-tile units; `None` (the default) for the
    /// engine's whole-tile movement.
    pub step_units: Option<i32>,
    /// "1x1 Hitbox", for the half-tile passability test.
    pub full_hitbox: bool,
    /// Pixels the character stands right of / below its position, each
    /// less than half a tile (the sub-tile offset): what
    /// pixel movement ([`Self::pixel_move`]) leaves; `(0, 0)` otherwise.
    pub pixel: (i32, i32),
    /// Animates as if walking while at rest (as in the original,
    /// command 290 type 8): the walk cycle goes on instead of returning to
    /// the standing pose.
    pub walking_pose: bool,
    pub facing: Direction,
    pub is_moving: bool,
    /// Ticks elapsed in the current step, `0..step_duration`.
    pub step_progress: u8,
    pub step_duration: u8,
    /// The move speed `0..=6` ([`Self::speed_table`]; route command 29,
    /// command 290 type 15) a step starts with: its length in ticks is the
    /// same for a whole tile and a half.
    pub move_speed: u8,
    /// Advance per frame in quarter pixels by move speed (`Game.dat`
    /// speed words): a whole-tile step takes `tile_size * 4 / advance`
    /// ticks.
    pub speed_table: [u16; 7],
    /// Pixels per tile, the distance a whole-tile step covers.
    pub tile_size: i32,
    /// The party's followers, slots 1..=5: each steps to where the hero
    /// stood some steps ago when it starts a step ([`Self::lead_followers`]).
    pub followers: [Follower; FOLLOWER_COUNT],
    /// Whether the followers trail the hero (Game.exe, command
    /// 270 "Following ON / OFF"); off, they stay where they are.
    pub following: bool,
    /// Whether the followers step with the hero in its direction instead of
    /// trailing it (command 270 "Party Synchro ON / OFF",
    pub synchro: bool,
    /// Where the hero started its latest steps, newest first: the step
    /// history the followers trail along.
    step_history: Vec<HalfPoint>,
    /// The oldest position the latest step pushed out of [`Self::step_history`], put back if
    /// that step is cancelled ([`Self::cancel_unstarted_chained_step`]).
    pushed_out: Option<HalfPoint>,
    /// Whether the latest [`Self::advance_step_by`] brought a step to its target, so that a step
    /// the hero starts before the next advance follows on from it.
    arrived: bool,
    /// Whether the step under way started on the very tick the one before arrived (a held
    /// direction chaining steps), and has not yet run a tick.
    chained_step: bool,
    /// Frame steps counted toward the next walk pattern.
    pub accumulator: f64,
    /// Step of the walk cycle ([`WALK_CYCLE_SEQUENCE`]).
    pub cycle_index: u8,
    /// Animation frequency picking the accumulator's threshold.
    pub animation_frequency: u8,
}

impl Player {
    pub fn new(tile_x: i32, tile_y: i32) -> Self {
        Self {
            tile_x,
            tile_y,
            target_x: tile_x,
            target_y: tile_y,
            half: (0, 0),
            target_half: (0, 0),
            step_units: None,
            full_hitbox: false,
            pixel: (0, 0),
            walking_pose: false,
            facing: Direction::Down,
            is_moving: false,
            step_progress: 0,
            step_duration: DEFAULT_WALK_TICKS,
            move_speed: DEFAULT_MOVE_SPEED,
            speed_table: DEFAULT_SPEED_TABLE,
            tile_size: DEFAULT_TILE_SIZE,
            following: true,
            synchro: false,
            followers: std::array::from_fn(|i| {
                let mut follower = Follower::new(i + 1);
                follower.warp(tile_x, tile_y, Direction::Down);
                follower
            }),
            step_history: vec![HalfPoint::of_tile(tile_x, tile_y)],
            pushed_out: None,
            arrived: false,
            chained_step: false,
            accumulator: 0.0,
            cycle_index: 0,
            animation_frequency: DEFAULT_ANIMATION_FREQUENCY,
        }
    }

    /// Ticks a step takes at the move speed ([`Self::move_speed`]); a speed
    /// past the table's end is the fastest.
    pub fn step_ticks(&self) -> u8 {
        self.step_ticks_at(self.move_speed)
    }

    /// Ticks a whole-tile step takes at `move_speed`, from the speed table
    /// and the tile size.
    pub fn step_ticks_at(&self, move_speed: u8) -> u8 {
        let speed_idx = usize::from(move_speed).min(6);
        let advance = i32::from(self.speed_table[speed_idx].max(1));
        let distance = self.tile_size.saturating_mul(4);
        u8::try_from((distance / advance).max(1)).unwrap_or(u8::MAX)
    }

    /// Whether the character stands: no step under way and not in the
    /// walking pose ([`Self::walking_pose`]).
    pub fn is_idle(&self) -> bool {
        !self.is_moving && !self.walking_pose
    }

    /// Sprite sheet column to draw (0: left foot, 1: neutral, 2: right foot).
    pub fn animation_column(&self) -> usize {
        if self.is_moving || self.walking_pose {
            WALK_CYCLE_SEQUENCE[usize::from(self.cycle_index % 4)]
        } else {
            NEUTRAL_COLUMN
        }
    }

    /// Pixel position for rendering, interpolated between tiles while
    /// moving, plus the [`Self::pixel`] offsets.
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        let unit = tile_size / UNITS_PER_TILE as f32;
        let at = self.position();
        let (mut x, mut y) = (at.x as f32, at.y as f32);
        if self.is_moving && self.step_duration > 0 {
            let to = self.target_position();
            let t = f32::from(self.step_progress) / f32::from(self.step_duration);
            x += (to.x - at.x) as f32 * t;
            y += (to.y - at.y) as f32 * t;
        }
        (
            x * unit + self.pixel.0 as f32,
            y * unit + self.pixel.1 as f32,
        )
    }

    /// The position in half tiles: the tile and the half-tile offset.
    pub fn position(&self) -> HalfPoint {
        Self::point(self.tile_x, self.tile_y, self.half)
    }

    /// Where the step under way leads (the position at rest).
    pub fn target_position(&self) -> HalfPoint {
        Self::point(self.target_x, self.target_y, self.target_half)
    }

    /// Places the player at rest at `at`, in half tiles.
    pub fn warp_to(&mut self, at: HalfPoint) {
        self.warp(
            at.x.div_euclid(UNITS_PER_TILE),
            at.y.div_euclid(UNITS_PER_TILE),
        );
        self.half = (
            at.x.rem_euclid(UNITS_PER_TILE),
            at.y.rem_euclid(UNITS_PER_TILE),
        );
        self.target_half = self.half;
        self.warp_followers_to_leader();
    }

    /// Command 270 "Warp All Followers to Leader": every follower stands at
    /// rest on the player's position, facing as it does.
    pub fn warp_followers_to_leader(&mut self) {
        let (at, facing) = (self.position(), self.facing);
        for follower in &mut self.followers {
            follower.warp_to(at, facing);
        }
        self.step_history = vec![at];
    }

    /// Steps of the hero between one follower and the next: a whole tile,
    /// so 2 steps in half-tile units and 1 in whole-tile movement (the
    /// spacing multiplies the follower's index by).
    fn follower_spacing(&self) -> usize {
        match self.step_units {
            Some(1) => 2,
            _ => 1,
        }
    }

    /// The hero starts a step from `from`: follower `k` (from 0) steps to
    /// where the hero started the step `spacing * (k + 1) - 1` steps back,
    /// all for [`Self::step_duration`] ticks. A party
    /// longer than the walk so far stays on the oldest position.
    fn lead_followers(&mut self, from: HalfPoint) {
        let spacing = self.follower_spacing();
        self.step_history.insert(0, from);
        let kept = spacing * FOLLOWER_COUNT;
        self.pushed_out = self.step_history.get(kept).copied();
        self.step_history.truncate(kept);
        if !self.following {
            return;
        }
        let oldest = self.step_history.len() - 1;
        let step = (
            self.target_position().x - from.x,
            self.target_position().y - from.y,
        );
        for (k, follower) in self.followers.iter_mut().enumerate() {
            if follower.routed {
                continue;
            }
            let to = if self.synchro {
                let at = follower.position();
                HalfPoint {
                    x: at.x.saturating_add(step.0),
                    y: at.y.saturating_add(step.1),
                }
            } else {
                self.step_history[(spacing * (k + 1) - 1).min(oldest)]
            };
            follower.start_step(to, self.step_duration);
        }
    }

    fn point(x: i32, y: i32, half: (i32, i32)) -> HalfPoint {
        HalfPoint {
            x: x.saturating_mul(UNITS_PER_TILE).saturating_add(half.0),
            y: y.saturating_mul(UNITS_PER_TILE).saturating_add(half.1),
        }
    }

    fn set_target(&mut self, to: HalfPoint) {
        self.target_x = to.x.div_euclid(UNITS_PER_TILE);
        self.target_y = to.y.div_euclid(UNITS_PER_TILE);
        self.target_half = (
            to.x.rem_euclid(UNITS_PER_TILE),
            to.y.rem_euclid(UNITS_PER_TILE),
        );
    }

    /// How the half-tile passability test sees this character.
    fn mover(&self, units: i32) -> Mover {
        Mover {
            units,
            full_hitbox: self.full_hitbox,
        }
    }

    /// Ticks a step of `units` takes when a whole tile takes `duration`:
    /// the drawn position moves the same distance per frame whatever the
    /// unit, so half a tile takes half as long.
    fn unit_duration(duration: u8, units: i32) -> u8 {
        // Rounded up: a whole tile of an odd number of ticks (5 for a 40 pixel tile) takes the
        // 3rd tick for its half, as the walk of Game.exe does, and an even one halves exactly.
        let scaled = (i32::from(duration) * units + (STEP_UNITS - 1)) / STEP_UNITS;
        u8::try_from(scaled.max(1)).unwrap_or(u8::MAX)
    }

    /// Places the player at rest on tile `(x, y)`, keeping its facing.
    pub fn warp(&mut self, x: i32, y: i32) {
        self.tile_x = x;
        self.tile_y = y;
        self.target_x = x;
        self.target_y = y;
        self.half = (0, 0);
        self.target_half = (0, 0);
        self.is_moving = false;
        self.step_progress = 0;
        self.chained_step = false;
        self.arrived = false;
        self.cycle_index = 0;
        self.accumulator = 0.0;
        let (facing, tile) = (self.facing, (self.tile_x, self.tile_y));
        for follower in &mut self.followers {
            follower.warp(tile.0, tile.1, facing);
        }
        self.step_history = vec![HalfPoint::of_tile(tile.0, tile.1)];
    }

    /// Advances the player by one 60 Hz tick: [`Self::advance_step`], then
    /// [`Self::walk`].
    pub fn tick<C: CollisionWorld>(&mut self, input: &InputSnapshot, collision: &C) {
        self.begin_tick(input.direction().is_some());
        if self.is_moving && !self.advance_step() {
            return;
        }
        self.walk(input, collision);
    }

    /// The input half of a tick: at rest on a tile (possibly just arrived),
    /// starts the next step if a direction is held, so a held key chains
    /// steps with no idle tick. Returns the position (half tiles) the held
    /// direction faces when the step straight there is blocked (Game.exe
    /// checks the player-touch events there), even if a diagonal then slides along the wall.
    pub fn walk<C: CollisionWorld>(
        &mut self,
        input: &InputSnapshot,
        collision: &C,
    ) -> Option<HalfPoint> {
        self.walk_toward(input.direction(), collision)
    }

    /// [`Self::walk`] toward `direction`: the event
    /// runner's hero walks by the frame's settled code
    /// ([`crate::input::DirectionCodes::hero`]).
    pub fn walk_toward<C: CollisionWorld>(
        &mut self,
        direction: Option<Direction>,
        collision: &C,
    ) -> Option<HalfPoint> {
        let mut bumped = None;
        if let Some(direction) = direction.filter(|_| !self.is_moving) {
            if !self.step_open(direction, collision) {
                bumped = Some(self.step_target(direction));
            }
            self.try_step(direction, collision);
        }
        // The walk cycle runs on across the tile boundaries of a held
        // direction; it restarts only once the player has stopped with
        // nothing held.
        if !self.is_moving && direction.is_none() {
            self.reset_animation();
        }
        bumped
    }

    /// Advances a step under way by one tick, with its walk animation.
    /// Returns true when the step arrived on its target this tick.
    pub fn advance_step(&mut self) -> bool {
        self.advance_step_by(1)
    }

    /// [`Self::advance_step`] with the step taking `frame_step` ticks of
    /// progress at once, Game.exe; the walk animation counts the same.
    pub fn advance_step_by(&mut self, frame_step: u32) -> bool {
        self.arrived = false;
        for follower in self.followers.iter_mut().filter(|f| !f.routed) {
            follower.advance_step_by(frame_step);
        }
        if !self.is_moving {
            return false;
        }
        // The step runs: it is no longer one that has yet to start.
        self.chained_step = false;
        let step = u8::try_from(frame_step.max(1)).unwrap_or(u8::MAX);
        self.step_progress = self.step_progress.saturating_add(step);
        self.advance_animation(frame_step);
        if self.step_progress < self.step_duration {
            return false;
        }
        self.tile_x = self.target_x;
        self.tile_y = self.target_y;
        self.half = self.target_half;
        self.is_moving = false;
        self.step_progress = 0;
        self.arrived = true;
        true
    }

    /// Whether the step under way started on the tick the one before arrived (a held direction
    /// chaining steps) and has not run a tick yet: the hero stands on the tile it arrived on, with
    /// the next step already committed.
    pub const fn is_unstarted_chained_step(&self) -> bool {
        self.is_moving && self.step_progress == 0 && self.chained_step
    }

    /// Takes back the step [`Self::is_unstarted_chained_step`] says is committed but not begun,
    /// before the tick advances it: the hero stays on the tile it arrived on, at rest, and the
    /// followers that were sent after it stay where they are. Returns whether it did.
    ///
    /// A step started from standstill is never taken back, so a tap of one tick still walks its
    /// whole step.
    pub fn cancel_unstarted_chained_step(&mut self) -> bool {
        if !self.is_unstarted_chained_step() {
            return false;
        }
        self.target_x = self.tile_x;
        self.target_y = self.tile_y;
        self.target_half = self.half;
        self.is_moving = false;
        self.chained_step = false;
        // The step pushed its origin on the history the followers trail along.
        if !self.step_history.is_empty() {
            self.step_history.remove(0);
        }
        self.step_history.extend(self.pushed_out.take());
        for follower in self.followers.iter_mut().filter(|f| !f.routed) {
            follower.cancel_unstarted_step();
        }
        self.reset_animation();
        true
    }

    /// What a tick does before the step advances. The arrival of the tick before no longer
    /// counts, and a step committed on that tick that nothing steers now (`steered` false: no
    /// direction held, no forced route walking the hero) is taken back
    /// ([`Self::cancel_unstarted_chained_step`]). Returns whether it was.
    pub fn begin_tick(&mut self, steered: bool) -> bool {
        self.arrived = false;
        !steered && self.cancel_unstarted_chained_step()
    }

    /// Where a step toward `direction` leads, in half tiles.
    pub fn step_target(&self, direction: Direction) -> HalfPoint {
        self.position()
            .toward_units(direction, self.step_units.unwrap_or(STEP_UNITS))
    }

    /// Whether a step toward `direction` is open: the whole-tile test, or
    /// Game.exe's in half-tile units.
    fn step_open<C: CollisionWorld>(&self, direction: Direction, collision: &C) -> bool {
        self.step_open_from(self.position(), direction, collision)
    }

    /// [`Self::step_open`] from `at`, a position the character is not at:
    /// Game.exe's `CanMove(x, y, direction)`, which the
    /// diagonal steps ask of the positions around them.
    pub fn step_open_from<C: CollisionWorld>(
        &self,
        at: HalfPoint,
        direction: Direction,
        collision: &C,
    ) -> bool {
        match self.step_units {
            None => {
                let (x, y) = at.tile();
                collision.is_passable(x, y, direction)
            }
            Some(units) => collision.is_unit_step_open(at, direction, self.mover(units)),
        }
    }

    /// Starts a step of `duration` ticks toward `direction` when `collision`
    /// allows it, without sliding or turning. Returns whether it started.
    pub fn begin_step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        duration: u8,
        collision: &C,
    ) -> bool {
        if self.is_moving || !self.step_open(direction, collision) {
            return false;
        }
        self.begin_step_to(self.step_target(direction), duration)
    }

    /// Starts a step of `duration` ticks to `to` without asking the map:
    /// the caller has tested the way. Returns whether it started (not while
    /// a step is under way).
    pub fn begin_step_to(&mut self, to: HalfPoint, duration: u8) -> bool {
        if self.is_moving {
            return false;
        }
        let from = self.position();
        self.set_target(to);
        self.is_moving = true;
        self.step_progress = 0;
        self.chained_step = false;
        self.step_duration = match self.step_units {
            None => duration.max(1),
            Some(units) => Self::unit_duration(duration, units),
        };
        self.lead_followers(from);
        true
    }

    /// Restarts the walk cycle at its neutral pose, as on coming to rest;
    /// not while [`Self::walking_pose`] keeps it going.
    pub fn reset_animation(&mut self) {
        for follower in self.followers.iter_mut().filter(|f| !f.is_moving) {
            follower.reset_animation();
        }
        if self.walking_pose {
            return;
        }
        self.cycle_index = 0;
        self.accumulator = 0.0;
    }

    /// One frame of [`Self::walking_pose`] at rest: the walk cycle goes on
    /// (a step under way animates itself).
    pub fn tick_walking_pose(&mut self) {
        self.tick_walking_pose_by(1);
    }

    /// [`Self::tick_walking_pose`] counting `frame_step` animation ticks.
    pub fn tick_walking_pose_by(&mut self, frame_step: u32) {
        if self.walking_pose && !self.is_moving {
            self.advance_animation(frame_step);
        }
    }

    /// Command 290 type 7, pixel movement:
    /// moves `dx` then `dy` pixels, with tiles of `tile_size` pixels.
    ///
    /// The position moves in half tiles (`tile_size / 2` pixels), the rest
    /// staying in [`Self::pixel`]. Each half-tile crossing is tested with
    /// Game.exe's passability test for one-unit steps from the
    /// position reached, toward the move; a character standing some pixels
    /// into the next row (column) also needs the step down (right) from
    /// the half tile it moves into. Blocked moving right or down, the
    /// pixels on that axis are dropped (it moves back to the half tile);
    /// blocked moving left or up, it moves at most back to the half tile.
    /// Each loop is Game.exe's own, quirks included: a crossing tests the
    /// way on before taking the remaining pixels, even when they would not
    /// reach the next half tile.
    ///
    /// A step under way keeps going toward the moved target. Not modelled:
    /// the moved flags and pixel totals and the hero's scroll (the camera
    /// follows the drawn hero).
    pub fn pixel_move<C: CollisionWorld>(
        &mut self,
        dx: i32,
        dy: i32,
        tile_size: i32,
        collision: &C,
    ) {
        let half = tile_size / 2;
        if half <= 0 {
            return;
        }
        let mover = self.mover(1);
        let open = |at: HalfPoint, direction| collision.is_unit_step_open(at, direction, mover);
        let mut at = self.target_position();
        let (mut sx, mut sy) = self.pixel;
        // Horizontally, the side test going down;
        // then vertically, the side test going right.
        if dx != 0 {
            let (way, side) = if dx > 0 {
                (Direction::Right, 1)
            } else {
                (Direction::Left, -1)
            };
            let blocked = |p: HalfPoint| {
                !open(p, way) || (!open(offset(p, side, 0), Direction::Down) && sy >= 1)
            };
            sx = pixel_axis(&mut at, sx, dx, half, &blocked, |p, n| offset(p, n, 0));
        }
        if dy != 0 {
            let (way, side) = if dy > 0 {
                (Direction::Down, 1)
            } else {
                (Direction::Up, -1)
            };
            let blocked = |p: HalfPoint| {
                !open(p, way) || (!open(offset(p, 0, side), Direction::Right) && sx >= 1)
            };
            sy = pixel_axis(&mut at, sy, dy, half, &blocked, |p, n| offset(p, 0, n));
        }
        self.pixel = (sx, sy);
        self.set_target(at);
        if !self.is_moving {
            self.tile_x = self.target_x;
            self.tile_y = self.target_y;
            self.half = self.target_half;
        }
    }

    /// Counts `frame_step` toward the next walk pattern: past
    /// the frequency's threshold the cycle moves on and the count restarts,
    /// so at frequency 2 a pattern lasts 11 frame steps.
    pub(crate) fn advance_animation(&mut self, frame_step: u32) {
        self.accumulator += f64::from(frame_step.max(1)) * DEFAULT_STEP_ACCUMULATION;
        if self.accumulator > animation_threshold(self.animation_frequency) {
            self.accumulator = 0.0;
            self.cycle_index = (self.cycle_index + 1) % 4;
        }
    }

    /// Faces `direction` and starts a step if the way is open; a blocked step
    /// turns the player in place. A blocked diagonal slides along whichever
    /// of its cardinal parts is open (vertical first), still facing the
    /// diagonal (Game.exe walks the diagonal sprite along the wall).
    fn try_step<C: CollisionWorld>(&mut self, direction: Direction, collision: &C) {
        self.facing = direction;
        let slides = direction
            .components()
            .map(|(horizontal, vertical)| [vertical, horizontal]);
        let mut candidates = std::iter::once(direction).chain(slides.into_iter().flatten());
        let Some(step) = candidates.find(|&step| self.step_open(step, collision)) else {
            return;
        };
        let from = self.position();
        self.set_target(self.step_target(step));
        self.is_moving = true;
        self.step_progress = 0;
        // Started on the tick the last step arrived, it is one a released key can still take back.
        self.chained_step = std::mem::take(&mut self.arrived);
        // The drawn position moves the same distance per frame whatever the
        // unit, so a half-tile step takes half the ticks of a tile: the
        // keyboard walks at the speed of routes and tap-to-walk
        // ([`Self::begin_step_to`]).
        self.step_duration = match self.step_units {
            None => self.step_ticks(),
            Some(units) => Self::unit_duration(self.step_ticks(), units),
        };
        self.lead_followers(from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::MapCollision;
    use crate::test_support::{map, tileset};
    use pretty_assertions::assert_eq;
    use wolf_parsers::tileset::passability::ALL_BLOCKED;

    /// An open `width` x `height` grid with wall cells.
    struct Grid {
        width: i32,
        height: i32,
        walls: Vec<(i32, i32)>,
    }

    impl CollisionWorld for Grid {
        fn is_passable(&self, from_x: i32, from_y: i32, direction: Direction) -> bool {
            let (dx, dy) = direction.to_delta();
            let (x, y) = (from_x + dx, from_y + dy);
            (0..self.width).contains(&x)
                && (0..self.height).contains(&y)
                && !self.walls.contains(&(x, y))
        }

        fn can_land(&self, x: i32, y: i32) -> bool {
            (0..self.width).contains(&x)
                && (0..self.height).contains(&y)
                && !self.walls.contains(&(x, y))
        }
    }

    fn open_grid() -> Grid {
        Grid {
            width: 10,
            height: 10,
            walls: Vec::new(),
        }
    }

    /// Holds `direction`'s keys (both of them for a diagonal).
    fn hold(direction: Direction) -> InputSnapshot {
        let (dx, dy) = direction.to_delta();
        InputSnapshot {
            left: dx < 0,
            right: dx > 0,
            up: dy < 0,
            down: dy > 0,
            ..InputSnapshot::default()
        }
    }

    const IDLE: InputSnapshot = InputSnapshot::NONE;

    fn ticks<C: CollisionWorld>(player: &mut Player, input: InputSnapshot, n: usize, world: &C) {
        for _ in 0..n {
            player.tick(&input, world);
        }
    }

    #[test]
    fn steps_advance_by_the_frame_step() {
        // The progress grows by `speed × frame step`.
        const FLOOR: u32 = 1;
        let ground = [FLOOR; 16];
        let m = map(4, 4, &[&ground, &[0; 16], &[u32::MAX; 16]]);
        let t = tileset(&[(2, ALL_BLOCKED)]);
        let world = MapCollision::new(&m, &t);
        let mut player = Player::new(1, 1);
        assert!(player.begin_step(Direction::Right, 8, &world));
        assert!(!player.advance_step_by(2));
        assert_eq!(player.step_progress, 2);
        assert!(!player.advance_step_by(2) && !player.advance_step_by(2));
        assert!(player.advance_step_by(2), "four ticks instead of eight");
        assert_eq!((player.tile_x, player.is_moving), (2, false));
        // A step of 0 acts as 1.
        assert!(player.begin_step(Direction::Right, 8, &world));
        assert!(!player.advance_step_by(0));
        assert_eq!(player.step_progress, 1);
    }

    #[test]
    fn starts_idle_and_neutral() {
        let mut player = Player::new(3, 4);
        assert_eq!(player.facing, Direction::Down);
        assert!(!player.is_moving);
        assert_eq!(player.animation_column(), 1);
        assert_eq!(player.render_position(16.0), (48.0, 64.0));

        ticks(&mut player, IDLE, 10, &open_grid());
        assert_eq!(player, Player::new(3, 4));
    }

    #[test]
    fn blocked_step_turns_in_place() {
        let world = Grid {
            walls: vec![(4, 4)],
            ..open_grid()
        };
        let mut player = Player::new(3, 4);
        ticks(&mut player, hold(Direction::Right), 5, &world);
        assert_eq!(player.facing, Direction::Right);
        assert!(!player.is_moving);
        assert_eq!((player.tile_x, player.tile_y), (3, 4));
        assert_eq!((player.target_x, player.target_y), (3, 4));
        assert_eq!(player.animation_column(), 1);

        // The map edge blocks the same way.
        let mut player = Player::new(0, 0);
        player.tick(&hold(Direction::Up), &world);
        assert_eq!(player.facing, Direction::Up);
        assert!(!player.is_moving);
    }

    #[test]
    fn single_step_completes_after_step_duration() {
        let world = open_grid();
        let mut player = Player::new(2, 2);
        player.tick(&hold(Direction::Down), &world);
        assert!(player.is_moving);
        assert_eq!((player.target_x, player.target_y), (2, 3));

        // The step completes even after the key is released.
        for progress in 1..DEFAULT_WALK_TICKS {
            player.tick(&IDLE, &world);
            assert_eq!(player.step_progress, progress);
            assert_eq!((player.tile_x, player.tile_y), (2, 2));
        }
        player.tick(&IDLE, &world);
        assert!(!player.is_moving);
        assert_eq!(player.step_progress, 0);
        assert_eq!((player.tile_x, player.tile_y), (2, 3));
        assert_eq!((player.target_x, player.target_y), (2, 3));
    }

    #[test]
    fn run_input_does_not_speed_up_steps() {
        let world = open_grid();
        let mut player = Player::new(2, 2);
        let run = InputSnapshot {
            run: true,
            ..hold(Direction::Right)
        };
        player.tick(&run, &world);
        assert_eq!(player.step_duration, DEFAULT_WALK_TICKS);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        assert_eq!((player.tile_x, player.is_moving), (3, false));
    }

    /// Holds `Right` until the hero has arrived on tile 1 and chained the step to tile 2.
    fn hero_with_a_chained_step(world: &Grid) -> Player {
        let mut player = Player::new(0, 0);
        ticks(&mut player, hold(Direction::Right), 9, world);
        assert_eq!((player.tile_x, player.target_x), (1, 2));
        assert!(player.is_unstarted_chained_step());
        player
    }

    #[test]
    fn a_step_chained_on_the_arrival_tick_is_taken_back_by_a_released_key() {
        let world = open_grid();
        let mut player = hero_with_a_chained_step(&world);
        let history = player.step_history.clone();
        let follower_before = player.followers[0].clone();
        assert!(player.followers[0].is_moving, "led after the hero");

        // The key is let go on the tick after the arrival: the step never begins.
        player.tick(&IDLE, &world);
        assert!(!player.is_moving);
        assert!(!player.is_unstarted_chained_step());
        assert_eq!(player.position(), HalfPoint::of_tile(1, 0));
        assert_eq!(player.target_position(), HalfPoint::of_tile(1, 0));
        assert_eq!(player.step_progress, 0);
        assert_eq!((player.cycle_index, player.accumulator), (0, 0.0));
        assert_eq!(player.animation_column(), NEUTRAL_COLUMN);
        // The step's origin leaves the history the followers trail along.
        assert_eq!(player.step_history.len(), history.len() - 1);
        assert_eq!(player.step_history[0], HalfPoint::of_tile(0, 0));
        // A follower that was sent after it stays where it stood.
        assert!(!player.followers[0].is_moving);
        assert_eq!(player.followers[0].position(), follower_before.position());
        // And the hero stays put.
        ticks(&mut player, IDLE, 20, &world);
        assert_eq!(player.position(), HalfPoint::of_tile(1, 0));
    }

    #[test]
    fn a_taken_back_step_gives_the_history_its_oldest_position_back() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        // Seven steps fill the history (five followers) and push the oldest out.
        ticks(&mut player, hold(Direction::Right), 7 * 8 + 1, &world);
        assert!(player.is_unstarted_chained_step());
        let full = player.step_history.clone();
        assert_eq!(full.len(), FOLLOWER_COUNT);
        player.tick(&IDLE, &world);
        assert!(!player.is_moving);
        assert_eq!(player.step_history.len(), FOLLOWER_COUNT);
        // The step before the cancelled one is the newest again, and nothing is lost behind it.
        assert_eq!(player.step_history[0], full[1]);
        assert_eq!(player.step_history[1..FOLLOWER_COUNT - 1], full[2..]);
        let oldest = full[FOLLOWER_COUNT - 1];
        assert_eq!(
            player.step_history[FOLLOWER_COUNT - 1],
            HalfPoint {
                x: oldest.x - STEP_UNITS,
                ..oldest
            },
            "the position the cancelled step had pushed out is back"
        );
        // A new step from the rest leads the followers as it would have.
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.step_history.len(), FOLLOWER_COUNT);
        assert_eq!(player.step_history[0], player.position());
    }

    #[test]
    fn a_step_started_from_standstill_is_never_taken_back() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        // A tap of one tick: the step starts at rest, the key is up on the next tick.
        player.tick(&hold(Direction::Right), &world);
        assert!(player.is_moving);
        assert!(
            !player.is_unstarted_chained_step(),
            "not chained from standstill"
        );
        ticks(&mut player, IDLE, 7, &world);
        assert_eq!(player.position(), HalfPoint::of_tile(0, 0));
        player.tick(&IDLE, &world);
        assert_eq!(
            player.position(),
            HalfPoint::of_tile(1, 0),
            "the whole step"
        );
        assert!(!player.is_moving);
    }

    #[test]
    fn a_step_that_has_run_a_tick_is_not_taken_back() {
        let world = open_grid();
        let mut player = hero_with_a_chained_step(&world);
        // Held on: the chained step runs, and it is no longer an unstarted one.
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.step_progress, 1);
        assert!(!player.is_unstarted_chained_step());
        assert!(!player.begin_tick(false), "a step under way is finished");
        ticks(&mut player, IDLE, 8, &world);
        assert_eq!(player.position(), HalfPoint::of_tile(2, 0));
    }

    #[test]
    fn a_held_key_keeps_the_chain_and_a_step_after_a_rest_is_not_chained() {
        let world = open_grid();
        let mut player = hero_with_a_chained_step(&world);
        assert!(
            !player.begin_tick(true),
            "something steers: nothing is taken back"
        );
        assert!(player.is_unstarted_chained_step());
        // Arrived with nothing held, then a key: the new step starts from standstill.
        let mut player = Player::new(0, 0);
        ticks(&mut player, hold(Direction::Right), 8, &world);
        ticks(&mut player, IDLE, 1, &world);
        assert!(!player.is_moving);
        player.tick(&hold(Direction::Right), &world);
        assert!(player.is_moving && !player.is_unstarted_chained_step());
        // A blocked step on the arrival tick leaves nothing stale for the next one.
        let walled = Grid {
            walls: vec![(2, 0)],
            ..open_grid()
        };
        let mut player = Player::new(0, 0);
        ticks(&mut player, hold(Direction::Right), 9, &walled);
        assert!(!player.is_moving, "blocked by the wall at (2, 0)");
        player.tick(&IDLE, &walled);
        player.tick(&hold(Direction::Down), &walled);
        assert!(player.is_moving && !player.is_unstarted_chained_step());
    }

    #[test]
    fn route_and_warp_steps_are_never_chained() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        assert!(player.begin_step_to(HalfPoint::of_tile(1, 0), 4));
        assert!(!player.is_unstarted_chained_step());
        let mut player = hero_with_a_chained_step(&world);
        player.warp(5, 5);
        assert!(!player.is_unstarted_chained_step());
        assert!(!player.begin_tick(false));
        assert_eq!(player.position(), HalfPoint::of_tile(5, 5));
    }

    #[test]
    fn half_tile_steps_round_their_ticks_up() {
        // (whole-tile ticks, ticks of a half tile): even counts halve exactly, odd ones take
        // the tick the half leaves over.
        for (whole, half) in [(8u8, 4u8), (4, 2), (2, 1), (6, 3), (5, 3), (3, 2), (1, 1)] {
            assert_eq!(Player::unit_duration(whole, 1), half, "{whole}");
            assert_eq!(Player::unit_duration(whole, 2), whole, "{whole} whole");
            let mut player = Player::new(1, 1);
            player.step_units = Some(1);
            assert!(player.begin_step_to(HalfPoint { x: 3, y: 2 }, whole));
            assert_eq!(player.step_duration, half, "{whole} by a route");
        }
        // A 40 pixel tile at move speed 4 takes 5 ticks; the keyboard's half tile takes 3.
        let world = open_grid();
        let mut player = Player::new(1, 1);
        player.step_units = Some(1);
        player.tile_size = 40;
        player.step_duration = 0;
        let ticks_of_a_tile = player.step_ticks();
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(
            player.step_duration,
            Player::unit_duration(ticks_of_a_tile, 1)
        );
    }

    #[test]
    fn held_input_chains_steps_without_stopping() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        let steps = 3;
        let total = steps * usize::from(DEFAULT_WALK_TICKS);
        for tick in 0..total {
            player.tick(&hold(Direction::Right), &world);
            assert!(player.is_moving, "stopped at tick {tick}");
        }
        // Started at tick 0, arrived at x = 3 on tick 24 and chained a 4th step.
        assert_eq!(player.tile_x, 2);
        player.tick(&hold(Direction::Right), &world);
        assert_eq!((player.tile_x, player.target_x), (3, 4));
        assert_eq!(player.step_progress, 0);

        // Changing direction at an arrival turns without stopping.
        ticks(&mut player, hold(Direction::Down), 8, &world);
        assert!(player.is_moving);
        assert_eq!(player.facing, Direction::Down);
        assert_eq!((player.tile_x, player.tile_y), (4, 0));
        assert_eq!((player.target_x, player.target_y), (4, 1));
    }

    #[test]
    fn walking_cycles_animation_columns() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        assert_eq!(player.animation_frequency, 2);
        let columns: Vec<usize> = (0..43)
            .map(|_| {
                player.tick(&hold(Direction::Right), &world);
                player.animation_column()
            })
            .collect();
        // The count passes the threshold of 10 on the 11th frame step, so
        // each pattern lasts 11 ticks: 1 -> 2 -> 1 -> 0.
        let expected: Vec<usize> = [(1, 11), (2, 11), (1, 11), (0, 10)]
            .into_iter()
            .flat_map(|(column, ticks)| vec![column; ticks])
            .collect();
        assert_eq!(columns, expected);

        // Releasing finishes the current step, then returns to neutral.
        ticks(&mut player, IDLE, 8, &world);
        assert!(!player.is_moving);
        assert_eq!(player.animation_column(), 1);

        // The next walk starts the cycle from the beginning, with the right foot.
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Right), 10, &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Right), 1, &world);
        assert_eq!(player.animation_column(), 2);
    }

    #[test]
    fn a_blocked_chain_keeps_the_animation_cycle_while_a_direction_is_held() {
        let world = Grid {
            walls: vec![(2, 0)],
            ..open_grid()
        };
        let mut player = Player::new(0, 0);
        // Step to x = 1; on the arrival tick the chained step hits the wall,
        // with the count at 8. Holding a direction never restarts the cycle,
        // so the next walk changes pattern on its fourth tick, not its twelfth.
        ticks(&mut player, hold(Direction::Right), 12, &world);
        assert_eq!((player.tile_x, player.is_moving), (1, false));
        player.tick(&hold(Direction::Down), &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Down), 2, &world);
        assert_eq!(player.animation_column(), 1, "no change yet");
        ticks(&mut player, hold(Direction::Down), 1, &world);
        assert_eq!(player.animation_column(), 2, "cycle kept: right foot");
    }

    #[test]
    fn releasing_every_direction_restarts_the_animation_cycle() {
        let world = Grid {
            walls: vec![(2, 0)],
            ..open_grid()
        };
        let mut player = Player::new(0, 0);
        ticks(&mut player, hold(Direction::Right), 12, &world);
        assert_eq!((player.tile_x, player.is_moving), (1, false));
        // Nothing held and at rest: back to neutral.
        player.tick(&IDLE, &world);
        player.tick(&hold(Direction::Down), &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Down), 10, &world);
        assert_eq!(player.animation_column(), 1, "no early change");
        ticks(&mut player, hold(Direction::Down), 1, &world);
        assert_eq!(player.animation_column(), 2, "cycle restarted: right foot");
    }

    #[test]
    fn render_position_interpolates_exactly() {
        let world = open_grid();
        let mut player = Player::new(2, 3);
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.render_position(32.0), (64.0, 96.0));
        let expected_x = [68.0, 72.0, 76.0, 80.0, 84.0, 88.0, 92.0];
        for x in expected_x {
            player.tick(&IDLE, &world);
            assert_eq!(player.render_position(32.0), (x, 96.0));
        }
        player.tick(&IDLE, &world);
        assert_eq!(player.render_position(32.0), (96.0, 96.0));

        // Negative deltas interpolate toward smaller coordinates.
        player.tick(&hold(Direction::Up), &world);
        ticks(&mut player, IDLE, 2, &world);
        assert_eq!(player.render_position(32.0), (96.0, 88.0));
    }

    #[test]
    fn walks_a_synthetic_map_with_map_collision() {
        const FLOOR: u32 = 1;
        const WALL: u32 = 2;
        // 4 x 3, wall at (2, 1); upper layers empty (0 and -1).
        #[rustfmt::skip]
        let ground = [
            FLOOR, FLOOR, FLOOR, FLOOR,
            FLOOR, FLOOR, WALL,  FLOOR,
            FLOOR, FLOOR, FLOOR, FLOOR,
        ];
        let m = map(4, 3, &[&ground, &[0; 12], &[u32::MAX; 12]]);
        let t = tileset(&[(WALL, ALL_BLOCKED)]);
        let world = MapCollision::new(&m, &t);

        let mut player = Player::new(0, 1);
        ticks(&mut player, hold(Direction::Right), 16, &world);
        assert_eq!(player.tile_x, 1, "stopped before the wall");
        ticks(&mut player, hold(Direction::Right), 8, &world);
        assert_eq!((player.tile_x, player.is_moving), (1, false));
        assert_eq!(player.facing, Direction::Right);

        // Around the wall: down, right twice, up.
        ticks(&mut player, hold(Direction::Down), 8, &world);
        ticks(&mut player, hold(Direction::Right), 16, &world);
        ticks(&mut player, hold(Direction::Up), 8, &world);
        ticks(&mut player, IDLE, 8, &world);
        assert_eq!((player.tile_x, player.tile_y), (3, 1));

        // The map edge stops it.
        ticks(&mut player, hold(Direction::Right), 8, &world);
        assert_eq!((player.tile_x, player.is_moving), (3, false));
    }

    #[test]
    fn warp_places_the_player_at_rest() {
        let world = Grid {
            width: 9,
            height: 9,
            walls: Vec::new(),
        };
        let mut player = Player::new(1, 1);
        player.facing = Direction::Up;
        ticks(&mut player, hold(Direction::Right), 3, &world);
        assert!(player.is_moving);
        player.warp(7, 8);
        assert_eq!(
            (
                player.tile_x,
                player.tile_y,
                player.target_x,
                player.target_y
            ),
            (7, 8, 7, 8)
        );
        assert!(!player.is_moving);
        assert_eq!(player.facing, Direction::Right, "facing kept");
        assert_eq!(player.animation_column(), NEUTRAL_COLUMN);
        assert_eq!(player.render_position(16.0), (112.0, 128.0));
    }

    #[test]
    fn walk_reports_the_tile_a_blocked_step_runs_into() {
        let world = Grid {
            width: 9,
            height: 9,
            walls: vec![(2, 1), (2, 2)],
        };
        let mut player = Player::new(1, 1);
        assert_eq!(
            player.walk(&hold(Direction::Right), &world),
            Some(HalfPoint::of_tile(2, 1))
        );
        assert!(!player.is_moving);
        // A diagonal into the wall slides down, and still reports the wall.
        assert_eq!(
            player.walk(&hold(Direction::DownRight), &world),
            Some(HalfPoint::of_tile(2, 2))
        );
        assert_eq!(
            (player.is_moving, player.target_x, player.target_y),
            (true, 1, 2)
        );
        // Mid-step the input is ignored.
        assert_eq!(player.walk(&hold(Direction::Right), &world), None);
        let mut free = Player::new(5, 5);
        assert_eq!(free.walk(&hold(Direction::Up), &world), None);
        assert!(free.is_moving);
    }

    #[test]
    fn walks_diagonally_one_tile_per_step() {
        let mut player = Player::new(3, 3);
        ticks(&mut player, hold(Direction::DownRight), 1, &open_grid());
        assert_eq!(
            (player.is_moving, player.facing),
            (true, Direction::DownRight)
        );
        assert_eq!((player.target_x, player.target_y), (4, 4));
        // Halfway: both axes interpolate together.
        ticks(&mut player, hold(Direction::DownRight), 4, &open_grid());
        assert_eq!(player.render_position(16.0), (56.0, 56.0));
        // Released: the step completes after `step_duration` ticks in all.
        ticks(
            &mut player,
            IDLE,
            usize::from(DEFAULT_WALK_TICKS) - 4,
            &open_grid(),
        );
        assert_eq!(
            (player.tile_x, player.tile_y, player.is_moving),
            (4, 4, false)
        );
        assert_eq!(player.facing, Direction::DownRight);

        for d in Direction::DIAGONAL {
            let mut player = Player::new(5, 5);
            ticks(
                &mut player,
                hold(d),
                usize::from(DEFAULT_WALK_TICKS) + 1,
                &open_grid(),
            );
            let (dx, dy) = d.to_delta();
            assert_eq!((player.tile_x, player.tile_y), (5 + dx, 5 + dy), "{d:?}");
        }
    }

    #[test]
    fn blocked_diagonals_slide_along_the_open_axis() {
        // Down-right of (3, 3) is a wall: slide down (vertical first), still
        // facing the diagonal, as Game.exe draws the diagonal walk sprite.
        let world = Grid {
            walls: vec![(4, 4)],
            ..open_grid()
        };
        let mut player = Player::new(3, 3);
        ticks(&mut player, hold(Direction::DownRight), 1, &world);
        assert_eq!((player.target_x, player.target_y), (3, 4));
        assert_eq!(player.facing, Direction::DownRight);
        // The vertical part blocked too: slide right.
        let world = Grid {
            walls: vec![(4, 4), (3, 4)],
            ..open_grid()
        };
        let mut player = Player::new(3, 3);
        ticks(&mut player, hold(Direction::DownRight), 1, &world);
        assert_eq!((player.target_x, player.target_y), (4, 3));
        assert_eq!(player.facing, Direction::DownRight);
        // Everything blocked: turn to face the diagonal in place.
        let world = Grid {
            walls: vec![(4, 4), (3, 4), (4, 3)],
            ..open_grid()
        };
        let mut player = Player::new(3, 3);
        ticks(&mut player, hold(Direction::DownRight), 3, &world);
        assert_eq!(
            (player.is_moving, player.facing),
            (false, Direction::DownRight)
        );
    }

    #[test]
    fn diagonals_never_cut_across_a_wall_corner() {
        // A wall right of (0, 0); its down-right neighbour (1, 1) is floor.
        const FLOOR: u32 = 1;
        const WALL: u32 = 2;
        #[rustfmt::skip]
        let ground = [
            FLOOR, WALL, FLOOR,
            FLOOR, FLOOR, FLOOR,
        ];
        let m = map(3, 2, &[&ground, &[0; 6], &[u32::MAX; 6]]);
        let t = tileset(&[(WALL, ALL_BLOCKED)]);
        let world = MapCollision::new(&m, &t);
        // Down-right slides down instead of crossing the wall's corner.
        let mut player = Player::new(0, 0);
        ticks(&mut player, hold(Direction::DownRight), 1, &world);
        assert_eq!((player.target_x, player.target_y), (0, 1));
        assert_eq!(player.facing, Direction::DownRight);
        // Up-left from (1, 1) slides left, never through (1, 0).
        let mut player = Player::new(1, 1);
        ticks(&mut player, hold(Direction::UpLeft), 1, &world);
        assert_eq!((player.target_x, player.target_y), (0, 1));
        assert_eq!(player.facing, Direction::UpLeft);
    }

    #[test]
    fn half_tile_diagonals_slide_only_along_an_open_axis() {
        // The same wall corner in half-tile units: a diagonal past it is
        // refused whole, and the player slides along the cardinal part that
        // is open by itself.
        const FLOOR: u32 = 1;
        const WALL: u32 = 2;
        #[rustfmt::skip]
        let ground = [
            FLOOR, WALL, FLOOR,
            FLOOR, FLOOR, FLOOR,
        ];
        // One layer: a padding raw `-1` would read as an open slot-31 tile above
        // the wall (half-tile reads take the topmost defined layer).
        let m = map(3, 2, &[&ground]);
        let t = tileset(&[(WALL, ALL_BLOCKED)]);
        let world = MapCollision::new(&m, &t);
        for units in [1, 2] {
            let mut player = Player::new(0, 0);
            player.step_units = Some(units);
            player.tick(&hold(Direction::DownRight), &world);
            assert_eq!(
                player.target_position(),
                HalfPoint { x: 0, y: units },
                "down-right slides down, {units} unit(s)"
            );
            assert_eq!(player.facing, Direction::DownRight);
        }
        let mut player = Player::new(1, 1);
        player.step_units = Some(2);
        player.tick(&hold(Direction::UpLeft), &world);
        assert_eq!(
            player.target_position(),
            HalfPoint { x: 0, y: 2 },
            "up-left slides left, never through the wall's tile"
        );
    }

    #[test]
    fn corner_squeezes_stop_diagonal_movement() {
        // Walls left of and below (1, 0); its down-left neighbour (0, 1) is
        // floor, but the two wall corners meet between them.
        const FLOOR: u32 = 1;
        const WALL: u32 = 2;
        #[rustfmt::skip]
        let ground = [
            WALL, FLOOR, FLOOR,
            FLOOR, WALL, FLOOR,
        ];
        let m = map(3, 2, &[&ground, &[0; 6], &[u32::MAX; 6]]);
        let t = tileset(&[(WALL, ALL_BLOCKED)]);
        let world = MapCollision::new(&m, &t);
        let mut player = Player::new(0, 1);
        ticks(&mut player, hold(Direction::UpRight), 20, &world);
        assert_eq!(
            (player.tile_x, player.tile_y, player.is_moving),
            (0, 1, false)
        );
        assert_eq!(player.facing, Direction::UpRight);
        // From (1, 0) the other way round, the same.
        let mut player = Player::new(1, 0);
        ticks(&mut player, hold(Direction::DownLeft), 20, &world);
        assert_eq!((player.tile_x, player.tile_y), (1, 0));
    }

    /// Half tiles in a 20 x 20 square with blocked half cells: a step is
    /// open when the half cell it enters is.
    struct HalfGrid {
        walls: Vec<(i32, i32)>,
    }

    impl CollisionWorld for HalfGrid {
        fn is_passable(&self, _: i32, _: i32, _: Direction) -> bool {
            true
        }

        fn can_land(&self, _: i32, _: i32) -> bool {
            true
        }

        fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, _: Mover) -> bool {
            let to = from.toward_units(direction, 1);
            (0..20).contains(&to.x)
                && (0..20).contains(&to.y)
                && !self.walls.contains(&(to.x, to.y))
        }
    }

    /// The position in half tiles and the pixel offsets.
    fn spot(player: &Player) -> (HalfPoint, (i32, i32)) {
        (player.position(), player.pixel)
    }

    fn half(x: i32, y: i32) -> HalfPoint {
        HalfPoint { x, y }
    }

    #[test]
    fn pixel_movement_crosses_half_tiles() {
        // Tiles of 16 pixels: half tiles of 8.
        let world = HalfGrid { walls: Vec::new() };
        let mut player = Player::new(2, 2);
        player.pixel_move(5, 0, 16, &world);
        assert_eq!(spot(&player), (half(4, 4), (5, 0)));
        assert_eq!(player.render_position(16.0), (37.0, 32.0));
        // 5 + 5 crosses into the next half tile with 2 pixels left over.
        player.pixel_move(5, 3, 16, &world);
        assert_eq!(spot(&player), (half(5, 4), (2, 3)));
        // Left past the half tile: one half tile back, 8 - 3 + 2 pixels.
        player.pixel_move(-5, -6, 16, &world);
        assert_eq!(spot(&player), (half(4, 3), (5, 5)));
        // Whole half tiles leave the pixels as they were.
        player.pixel_move(16, 0, 16, &world);
        assert_eq!(spot(&player), (half(6, 3), (5, 5)));
        assert_eq!((player.tile_x, player.tile_y, player.half), (3, 1, (0, 1)));
    }

    #[test]
    fn blocked_pixel_movement_snaps_back_or_stops_at_the_half_tile() {
        let world = HalfGrid {
            walls: vec![(5, 4), (3, 4)],
        };
        // Right into a wall: the pixels on that axis are dropped.
        let mut player = Player::new(2, 2);
        player.pixel = (3, 0);
        player.pixel_move(2, 0, 16, &world);
        assert_eq!(spot(&player), (half(4, 4), (0, 0)));
        // Left into a wall: at most back to the half tile.
        player.pixel = (5, 0);
        player.pixel_move(-7, 0, 16, &world);
        assert_eq!(spot(&player), (half(4, 4), (0, 0)));
        player.pixel = (5, 0);
        player.pixel_move(-2, 0, 16, &world);
        assert_eq!(spot(&player), (half(4, 4), (3, 0)));
        // Standing some pixels into the next row, moving right also needs
        // the step down from the half tile entered: (5, 4) -> (5, 5).
        let world = HalfGrid {
            walls: vec![(5, 5)],
        };
        let mut player = Player::new(2, 2);
        player.pixel = (0, 2);
        player.pixel_move(3, 0, 16, &world);
        assert_eq!(
            spot(&player),
            (half(4, 4), (0, 2)),
            "blocked by the side test"
        );
        player.pixel = (0, 0);
        player.pixel_move(3, 0, 16, &world);
        assert_eq!(
            spot(&player),
            (half(4, 4), (3, 0)),
            "no pixels below: no side test"
        );
    }

    #[test]
    fn walking_pose_animates_at_rest() {
        let mut player = Player::new(2, 2);
        player.walking_pose = true;
        let columns: Vec<usize> = (0..44)
            .map(|_| {
                player.tick_walking_pose();
                player.reset_animation();
                player.animation_column()
            })
            .collect();
        assert!(columns.contains(&0) && columns.contains(&2), "{columns:?}");
        player.walking_pose = false;
        player.reset_animation();
        assert_eq!(player.animation_column(), 1);
    }

    /// The tiles of the five followers.
    fn follower_tiles(player: &Player) -> Vec<(i32, i32)> {
        player
            .followers
            .iter()
            .map(|f| (f.tile_x, f.tile_y))
            .collect()
    }

    #[test]
    fn followers_start_stacked_on_the_player() {
        let player = Player::new(3, 4);
        assert_eq!(
            player.followers.iter().map(|f| f.slot).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5]
        );
        assert_eq!(follower_tiles(&player), vec![(3, 4); 5]);
        assert!(player.followers.iter().all(|f| !f.is_moving));
    }

    #[test]
    fn followers_trail_the_player_over_three_steps() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        let steps = |player: &mut Player| {
            player.tick(&hold(Direction::Right), &world);
            ticks(player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        };

        // The first step: the first follower is told to stand where the hero
        // stood, which is where it already is, so the stack stays at rest.
        player.tick(&hold(Direction::Right), &world);
        assert!(player.followers.iter().all(|f| !f.is_moving));
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        assert_eq!(player.tile_x, 1);
        assert_eq!(follower_tiles(&player), vec![(0, 0); 5]);

        // The second: the first follower steps to the hero's old tile, the
        // others to where their predecessor stood, so they stay.
        player.tick(&hold(Direction::Right), &world);
        assert!(player.followers[0].is_moving);
        assert_eq!(player.followers[0].facing, Direction::Right);
        assert!(player.followers[1..].iter().all(|f| !f.is_moving));
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        assert_eq!(player.tile_x, 2);
        assert_eq!(
            follower_tiles(&player),
            vec![(1, 0), (0, 0), (0, 0), (0, 0), (0, 0)]
        );

        // The third: the second follower sets off too.
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(
            player
                .followers
                .iter()
                .map(|f| f.is_moving)
                .collect::<Vec<_>>(),
            [true, true, false, false, false]
        );
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        assert_eq!(
            follower_tiles(&player),
            vec![(2, 0), (1, 0), (0, 0), (0, 0), (0, 0)]
        );

        // Three more: the whole party is strung out behind the hero.
        for _ in 0..3 {
            steps(&mut player);
        }
        assert_eq!(player.tile_x, 6);
        assert_eq!(
            follower_tiles(&player),
            vec![(5, 0), (4, 0), (3, 0), (2, 0), (1, 0)]
        );
    }

    #[test]
    fn followers_stay_put_while_following_is_off() {
        // Command 270 "Following OFF".
        let world = open_grid();
        let mut player = Player::new(2, 0);
        player.following = false;
        for _ in 0..3 {
            player.tick(&hold(Direction::Right), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        assert_eq!(player.tile_x, 5);
        assert!(player.followers.iter().all(|f| !f.is_moving));
        assert_eq!(follower_tiles(&player), vec![(2, 0); 5]);
        player.following = true;
        player.tick(&hold(Direction::Right), &world);
        assert!(player.followers[0].is_moving, "trailing resumes");
    }

    #[test]
    fn synchro_followers_step_with_the_hero_in_its_direction() {
        // Command 270 "Party Synchro ON": the same step
        // at the same time, keeping the offsets between the characters.
        let world = open_grid();
        let mut player = Player::new(2, 2);
        player.followers[1].warp(1, 2, Direction::Down);
        player.synchro = true;
        player.tick(&hold(Direction::Right), &world);
        assert!(player.followers.iter().all(|f| f.is_moving));
        assert!(
            player
                .followers
                .iter()
                .all(|f| f.facing == Direction::Right)
        );
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        assert_eq!(
            follower_tiles(&player),
            vec![(3, 2), (2, 2), (3, 2), (3, 2), (3, 2)]
        );
    }

    #[test]
    fn a_follower_under_a_route_is_not_led_by_the_hero() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        for _ in 0..2 {
            player.tick(&hold(Direction::Right), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        player.followers[0].routed = true;
        player.tick(&hold(Direction::Right), &world);
        assert!(!player.followers[0].is_moving, "the route moves it");
        assert!(player.followers[1].is_moving);
        // A routed follower's step is advanced by its route, not the hero.
        player.followers[0].start_step(HalfPoint::of_tile(5, 5), 8);
        player.advance_step_by(1);
        assert_eq!(player.followers[0].step_progress, 0);
    }

    /// The half-tile `x` of each follower.
    fn follower_units(player: &Player) -> Vec<i32> {
        player.followers.iter().map(|f| f.position().x).collect()
    }

    #[test]
    fn followers_keep_a_whole_tile_behind_in_half_tile_steps() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        player.step_units = Some(1);
        let half_step = |player: &mut Player| {
            player.tick(&hold(Direction::Right), &world);
            while player.is_moving {
                player.advance_step();
            }
        };

        // Two half-tile steps: the first follower still has a tile to the
        // hero, so it stays.
        half_step(&mut player);
        half_step(&mut player);
        assert_eq!(player.position().x, 2);
        assert_eq!(follower_units(&player), [0; 5]);

        // From then on it trails the hero by two units, and each next one
        // by two more.
        half_step(&mut player);
        assert_eq!(player.position().x, 3);
        assert_eq!(follower_units(&player), [1, 0, 0, 0, 0]);
        for _ in 0..9 {
            half_step(&mut player);
        }
        assert_eq!(player.position().x, 12);
        assert_eq!(follower_units(&player), [10, 8, 6, 4, 2]);
    }

    #[test]
    fn warping_the_followers_restarts_their_half_tile_trail() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        player.step_units = Some(1);
        for _ in 0..6 {
            player.tick(&hold(Direction::Right), &world);
            while player.is_moving {
                player.advance_step();
            }
        }
        player.warp_followers_to_leader();
        assert_eq!(follower_units(&player), [6; 5]);
        for _ in 0..3 {
            player.tick(&hold(Direction::Right), &world);
            while player.is_moving {
                player.advance_step();
            }
        }
        // Not drawn back to where the party walked before the warp.
        assert_eq!(player.position().x, 9);
        assert_eq!(follower_units(&player), [7, 6, 6, 6, 6]);
    }

    #[test]
    fn followers_step_in_time_with_the_player() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        for _ in 0..2 {
            player.tick(&hold(Direction::Right), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        player.tick(&hold(Direction::Right), &world);
        let follower = &player.followers[0];
        assert_eq!(follower.step_duration, player.step_duration);
        assert_eq!(follower.step_progress, player.step_progress);
        ticks(&mut player, IDLE, 4, &world);
        // Half way: one tile behind the hero, 16 px apart at 32 px tiles.
        let (hero, behind) = (
            player.render_position(32.0),
            player.followers[0].render_position(32.0),
        );
        assert_eq!(hero.0 - behind.0, 64.0 - 32.0);
        assert_eq!(
            player.followers[0].animation_column(),
            player.animation_column()
        );
    }

    #[test]
    fn followers_walk_the_same_cycle_as_the_player() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        // The first follower has nowhere to go on the hero's first step; from
        // its first step on it counts like the hero.
        let mut columns = Vec::new();
        for _ in 0..42 {
            player.tick(&hold(Direction::Right), &world);
            if player.followers[0].is_moving {
                columns.push(player.followers[0].animation_column());
            }
        }
        let expected: Vec<usize> = [(1, 11), (2, 11), (1, 11)]
            .into_iter()
            .flat_map(|(column, ticks)| vec![column; ticks])
            .collect();
        assert_eq!(columns[..33], expected);
    }

    #[test]
    fn followers_stop_neutral_on_their_tiles() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        for _ in 0..3 {
            player.tick(&hold(Direction::Down), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        player.tick(&IDLE, &world);
        assert!(!player.is_moving);
        assert!(player.followers.iter().all(|f| !f.is_moving));
        assert!(player.followers.iter().all(|f| f.animation_column() == 1));
        assert_eq!(player.followers[0].facing, Direction::Down);
    }

    #[test]
    fn a_blocked_step_does_not_move_the_followers() {
        let world = Grid {
            walls: vec![(4, 4)],
            ..open_grid()
        };
        let mut player = Player::new(3, 4);
        ticks(&mut player, hold(Direction::Right), 5, &world);
        assert!(player.followers.iter().all(|f| !f.is_moving));
        assert_eq!(follower_tiles(&player), vec![(3, 4); 5]);
    }

    #[test]
    fn warping_stacks_the_followers_on_the_player() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        for _ in 0..4 {
            player.tick(&hold(Direction::Right), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        assert_ne!(follower_tiles(&player), vec![(4, 0); 5]);

        player.facing = Direction::Up;
        player.warp(7, 2);
        assert_eq!(follower_tiles(&player), vec![(7, 2); 5]);
        assert!(
            player
                .followers
                .iter()
                .all(|f| !f.is_moving && f.facing == Direction::Up)
        );

        player.warp_to(HalfPoint { x: 11, y: 5 });
        for follower in &player.followers {
            assert_eq!(follower.position(), HalfPoint { x: 11, y: 5 });
        }

        // After a warp they unfold behind the hero again.
        player.tick(&hold(Direction::Left), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        player.tick(&hold(Direction::Left), &world);
        assert!(player.followers[0].is_moving);
        assert!(player.followers[1..].iter().all(|f| !f.is_moving));
    }

    #[test]
    fn warp_followers_to_leader_leaves_the_player_alone() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        for _ in 0..3 {
            player.tick(&hold(Direction::Right), &world);
            ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
        }
        player.tick(&hold(Direction::Down), &world);
        assert!(player.is_moving && player.followers[0].is_moving);
        player.warp_followers_to_leader();
        assert!(player.is_moving, "the leader's step goes on");
        assert_eq!(follower_tiles(&player), vec![(3, 0); 5]);
        assert!(player.followers.iter().all(|f| !f.is_moving));
        assert!(player.followers.iter().all(|f| f.facing == Direction::Down));
    }
    #[test]
    fn step_ticks_follow_the_speed_table_and_the_tile_size() {
        let mut player = Player::new(0, 0);
        let standard: Vec<u8> = (0..=7).map(|speed| player.step_ticks_at(speed)).collect();
        assert_eq!(standard, [64, 32, 16, 8, 4, 2, 1, 1], "past 6 is the last");
        // A table whose speed 3 advances 4 quarter pixels a frame: twice
        // the ticks of the standard one.
        player.speed_table = [1, 2, 3, 4, 12, 16, 32];
        assert_eq!(player.step_ticks(), 16);
        player.step_units = Some(1);
        player.tick(&hold(Direction::Right), &open_grid());
        assert_eq!(player.step_duration, 8, "half a tile at that table");
        // 32 pixel tiles cover twice the distance.
        let mut big = Player::new(0, 0);
        big.tile_size = 32;
        big.speed_table = [1, 2, 4, 16, 32, 64, 128];
        assert_eq!(big.step_ticks(), 8);
        // A zero advance does not divide by zero; it counts as 1.
        big.speed_table = [0; 7];
        assert_eq!(big.step_ticks(), 128);
        // A step too long for a byte saturates.
        big.tile_size = 1_000;
        assert_eq!(big.step_ticks(), u8::MAX);
    }

    #[test]
    fn a_half_tile_step_takes_half_the_move_speed_ticks() {
        let world = open_grid();
        let mut player = Player::new(0, 0);
        assert_eq!(player.move_speed, 3, "Game.exe's default");
        assert_eq!(player.step_ticks(), DEFAULT_WALK_TICKS);
        player.step_units = Some(1);
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.step_duration, 4, "half a tile is half the time");
        // The keyboard steps as fast as a route or a tap-to-walk step does.
        let mut routed = Player::new(0, 0);
        routed.step_units = Some(1);
        assert!(routed.begin_step_to(HalfPoint { x: 1, y: 0 }, routed.step_ticks()));
        assert_eq!(routed.step_duration, player.step_duration);
        // A whole-tile step takes the move speed's ticks.
        let mut whole = Player::new(0, 0);
        whole.tick(&hold(Direction::Right), &world);
        assert_eq!(whole.step_duration, 8);
    }

    #[test]
    fn the_move_speed_sets_the_step_duration() {
        let world = open_grid();
        for (speed, ticks) in [
            (0u8, 64u8),
            (1, 32),
            (2, 16),
            (3, 8),
            (4, 4),
            (5, 2),
            (6, 1),
        ] {
            let mut player = Player::new(0, 0);
            player.move_speed = speed;
            assert_eq!(player.step_ticks(), ticks, "speed {speed}");
            player.step_units = Some(2);
            player.tick(&hold(Direction::Right), &world);
            assert_eq!(player.step_duration, ticks, "speed {speed}, a tile");
        }
        // A speed past the table's end is the fastest.
        let mut player = Player::new(0, 0);
        player.move_speed = 200;
        assert_eq!(player.step_ticks(), 1);
    }
}
