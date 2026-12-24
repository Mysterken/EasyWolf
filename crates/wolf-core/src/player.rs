//! Player entity: grid movement, sub-tile interpolation, and the walking animation cycle.

use crate::animation::{
    DEFAULT_PATTERN_COUNT, DEFAULT_STEP_ACCUMULATION, WALK_CYCLE_SEQUENCE, WIDE_PATTERN_COUNT,
    animation_threshold_for, idle_pattern, neutral_column, next_cycle_index,
};
use crate::collision::{CollisionWorld, Mover};
use crate::contact::{HalfPoint, STEP_UNITS, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::follower::{FOLLOWER_COUNT, Follower};
use crate::input::InputSnapshot;
use crate::motion_history::MotionHistory;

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
            return if forward {
                0
            } else {
                pixel.wrapping_add(left.max(pixel.wrapping_neg()))
            };
        }
        let total = pixel.saturating_add(left);
        if (forward && total < half) || (!forward && total >= 0) {
            return total;
        }
        if forward {
            *at = along(*at, 1);
            left = left.wrapping_sub(half);
        } else {
            *at = along(*at, -1);
            left = left.wrapping_add(half);
        }
        if left == 0 {
            break;
        }
    }
    pixel
}

/// Sprite sheet column of the neutral standing pose.
pub(crate) const NEUTRAL_COLUMN: usize = 1;
/// Entries the step history holds at most: the longest follower spacing (4 steps) for every
/// follower, plus the entry a step pushes before the oldest is dropped.
const STEP_HISTORY_CAPACITY: usize = 4 * FOLLOWER_COUNT + 1;
/// The walk animation's frequency: a pattern change
/// after 11 frame steps.
const DEFAULT_ANIMATION_FREQUENCY: u8 = 2;
/// Hero steps between party members before system variable 37 is read (its boot value).
const DEFAULT_FOLLOWER_SPACING_STEPS: usize = 2;

/// A jump as the drawing sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leap {
    /// Where the jump started, from the landing, in half tiles.
    pub back: (i32, i32),
    /// Frames still to fly.
    pub left: u32,
    /// Frames of the whole jump.
    pub total: u32,
}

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
    /// The tile row holding the position.
    pub tile_y: i32,
    /// Destination of the current step; equals the tile position when idle.
    pub target_x: i32,
    /// The destination tile row of the current step.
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
    /// The jump under way, for the drawing only: the position is on the landing from the first
    /// frame, and the sprite travels there.
    pub leap: Option<Leap>,
    /// Animates as if walking while at rest (as in the original,
    /// command 290 type 8): the walk cycle goes on instead of returning to
    /// the standing pose.
    pub walking_pose: bool,
    /// The direction the hero faces.
    pub facing: Direction,
    /// Whether a step is under way.
    pub is_moving: bool,
    /// What the last movement phases did (command 124's "Moving?" field).
    pub motion: MotionHistory,
    /// Ticks elapsed in the current step, `0..step_duration`.
    pub step_progress: u8,
    /// Length of the current step in ticks (60 UPS).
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
    /// stood some steps ago when it starts a step (`Self::lead_followers`).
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
    /// Hero steps between one party member and the next (system variable 37), at least 1.
    follower_spacing: usize,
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
    /// Patterns per facing of the character sheets, `3` or `5` (`Game.dat`
    /// settings byte 7): sets the walk cycle's length and neutral column.
    pub pattern_count: u8,
    /// Whether the walk cycle runs while the hero steps ("Walk Animation", route commands 34 and
    /// 35); off, the steps leave the cycle where it stands. The runner keeps it equal to the
    /// hero's option ([`crate::actor::EventActor::hero`]).
    pub walk_animation: bool,
    /// Whether the hero's sheet has diagonal facings (`Game.dat` settings byte 1 = 8). Off, a
    /// diagonal step faces a cardinal direction ([`Direction::resolve_step_facing`]). The runner
    /// keeps it equal to its character settings; a bare player defaults to on.
    pub diagonal_sprites: bool,
}

impl Player {
    /// Creates a hero standing at rest on tile `(tile_x, tile_y)`.
    pub fn new(tile_x: i32, tile_y: i32) -> Self {
        Self {
            tile_x,
            tile_y,
            target_x: tile_x,
            target_y: tile_y,
            half: (0, 0),
            target_half: (0, 0),
            step_units: None,
            follower_spacing: DEFAULT_FOLLOWER_SPACING_STEPS,
            full_hitbox: false,
            pixel: (0, 0),
            leap: None,
            walking_pose: false,
            facing: Direction::Down,
            is_moving: false,
            motion: MotionHistory::default(),
            step_progress: 0,
            step_duration: DEFAULT_WALK_TICKS,
            move_speed: DEFAULT_MOVE_SPEED,
            speed_table: DEFAULT_SPEED_TABLE,
            tile_size: DEFAULT_TILE_SIZE,
            following: true,
            synchro: false,
            followers: std::array::from_fn(|i| {
                let mut follower = Follower::new(i.saturating_add(1));
                follower.warp(tile_x, tile_y, Direction::Down);
                follower
            }),
            step_history: {
                // Room for the longest trail, so a walk never grows it.
                let mut history = Vec::with_capacity(STEP_HISTORY_CAPACITY);
                history.push(HalfPoint::of_tile(tile_x, tile_y));
                history
            },
            pushed_out: None,
            arrived: false,
            chained_step: false,
            accumulator: 0.0,
            cycle_index: 0,
            animation_frequency: DEFAULT_ANIMATION_FREQUENCY,
            pattern_count: DEFAULT_PATTERN_COUNT,
            walk_animation: true,
            diagonal_sprites: true,
        }
    }

    /// Sets the patterns per facing of the hero's and every follower's
    /// sheet ([`Self::pattern_count`]; `5`, else the standard `3`).
    pub fn set_pattern_count(&mut self, raw: u8) {
        let count = crate::animation::normalize_pattern_count(raw);
        self.pattern_count = count;
        for follower in &mut self.followers {
            follower.pattern_count = count;
        }
    }

    /// Ticks a step takes at the move speed ([`Self::move_speed`]); a speed
    /// past the table's end is the fastest.
    pub fn step_ticks(&self) -> u8 {
        self.step_ticks_at(self.move_speed)
    }

    /// Ticks a whole-tile step takes at `move_speed`, from the speed table
    /// and the tile size, rounded up: the last tick stops at the target.
    pub fn step_ticks_at(&self, move_speed: u8) -> u8 {
        // A speed past the table's end reads its last entry.
        let speed = self
            .speed_table
            .get(usize::from(move_speed))
            .or(self.speed_table.last())
            .copied()
            .unwrap_or(1);
        let advance = i32::from(speed.max(1));
        let distance = self.tile_size.saturating_mul(4);
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`advance` is at least 1 (`max(1)` above), so neither a zero division nor `MIN / -1` can occur"
        )]
        let ticks = distance.saturating_add(advance - 1) / advance;
        u8::try_from(ticks.max(1)).unwrap_or(u8::MAX)
    }

    /// Whether the character stands: no step under way and not in the
    /// walking pose ([`Self::walking_pose`]).
    pub fn is_idle(&self) -> bool {
        !self.is_moving && !self.walking_pose
    }

    /// Sprite sheet column to draw (3 patterns: 0 left foot, 1 neutral,
    /// 2 right foot; 5 patterns: the ping-pong `2 3 4 3 2 1 0 1` around the
    /// neutral column 2); the neutral column while [`Self::walk_animation`] is off.
    pub fn animation_column(&self) -> usize {
        if (self.is_moving || self.walking_pose) && self.walk_animation {
            if self.pattern_count == WIDE_PATTERN_COUNT {
                return idle_pattern(self.pattern_count, 2, self.cycle_index);
            }
            WALK_CYCLE_SEQUENCE
                .get(usize::from(self.cycle_index % 4))
                .copied()
                .unwrap_or(NEUTRAL_COLUMN)
        } else {
            usize::from(neutral_column(self.pattern_count))
        }
    }

    /// Pixel position for rendering, interpolated between tiles while
    /// moving, plus the [`Self::pixel`] offsets.
    #[allow(
        clippy::as_conversions,
        reason = "half-tile positions and their differences are far below 2^24, so the i32 to f32 conversions are exact"
    )]
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        let unit = tile_size / UNITS_PER_TILE as f32;
        let at = self.position();
        let (mut x, mut y) = (at.x as f32, at.y as f32);
        if self.is_moving && self.step_duration > 0 {
            let to = self.target_position();
            let t = f32::from(self.step_progress) / f32::from(self.step_duration);
            x += to.x.wrapping_sub(at.x) as f32 * t;
            y += to.y.wrapping_sub(at.y) as f32 * t;
        }
        let drawn = (
            x * unit + self.pixel.0 as f32,
            y * unit + self.pixel.1 as f32,
        );
        let Some(leap) = self.leap.filter(|leap| leap.total > 0) else {
            return drawn;
        };
        let short = leap.left.min(leap.total) as f32 / leap.total as f32;
        (
            drawn.0 + leap.back.0 as f32 * unit * short,
            drawn.1 + leap.back.1 as f32 * unit * short,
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
        self.restart_history(at);
    }

    /// Puts the followers at rest where a save left them: follower `k` at `places[k]` facing
    /// the direction given (its own when `None`), and the step history through those places, so
    /// the party sets off from where it stands rather than from the hero's tile. A follower the
    /// list does not name stays where it is.
    pub fn place_followers(&mut self, places: &[(HalfPoint, Option<Direction>)]) {
        for (follower, &(at, facing)) in self.followers.iter_mut().zip(places) {
            follower.warp_to(at, facing.unwrap_or(follower.facing));
        }
        let spacing = self.follower_spacing();
        let hero = self.position();
        // The hero, then each follower: the points the trail runs through. A follower stays
        // behind the one before it, `spacing` steps of the hero apart.
        let anchors: Vec<HalfPoint> = std::iter::once(hero)
            .chain(self.followers.iter().map(Follower::position))
            .collect();
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "the operands are an i32 difference widened to i64 times a step below the spacing (at most 32767), far inside i64, and `whole` is that spacing, never 0"
        )]
        let lerp = |from: i32, to: i32, step: usize| {
            let (step, whole) = (
                i64::try_from(step).unwrap_or(0),
                i64::try_from(spacing).unwrap_or(1),
            );
            let moved = (i64::from(to) - i64::from(from)) * step / whole;
            i32::try_from(i64::from(from) + moved).unwrap_or(from)
        };
        self.step_history.clear();
        // Entry `j` is where the hero stood `j + 1` steps ago, so a follower `k` reaches its own
        // place at entry `spacing * (k + 1) - 1`.
        #[allow(
            clippy::arithmetic_side_effects,
            clippy::indexing_slicing,
            reason = "`spacing` is at most 32767 and `FOLLOWER_COUNT` 5, so the products and `j + 1` stay far inside usize and the divisor is never 0; `m` is at most `FOLLOWER_COUNT`, and `anchors` holds the hero and the `FOLLOWER_COUNT` followers"
        )]
        for j in 0..spacing * FOLLOWER_COUNT {
            let (m, r) = ((j + 1) / spacing, (j + 1) % spacing);
            let from = anchors[m];
            let to = anchors.get(m + 1).copied().unwrap_or(from);
            self.step_history.push(HalfPoint {
                x: lerp(from.x, to.x, r),
                y: lerp(from.y, to.y, r),
            });
        }
    }

    /// Starts the step history over from `at`, keeping its room.
    fn restart_history(&mut self, at: HalfPoint) {
        self.step_history.clear();
        self.step_history.push(at);
    }

    /// Steps of the hero between one follower and the next (the spacing
    /// multiplies the follower's index by): system variable 37, whatever the
    /// movement unit.
    pub fn follower_spacing(&self) -> usize {
        self.follower_spacing
    }

    /// Takes system variable 37 "Distance Between Members (Steps)": Game.exe reads it as a
    /// 16-bit word and uses at least 1.
    pub fn set_follower_spacing(&mut self, sys_var_37: i32) {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "the 16-bit truncation is Game.exe's"
        )]
        let word = i32::from(sys_var_37 as i16);
        self.follower_spacing = usize::try_from(word.max(1)).unwrap_or(1);
    }

    /// The hero starts a step from `from`: follower `k` (from 0) steps to
    /// where the hero started the step `spacing * (k + 1) - 1` steps back,
    /// all for [`Self::step_duration`] ticks. A party
    /// longer than the walk so far stays on the oldest position.
    fn lead_followers(&mut self, from: HalfPoint) {
        let spacing = self.follower_spacing();
        self.step_history.insert(0, from);
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`spacing` is at most 32767 and `FOLLOWER_COUNT` 5, so the product is at most 163835"
        )]
        let kept = spacing * FOLLOWER_COUNT;
        self.pushed_out = self.step_history.get(kept).copied();
        self.step_history.truncate(kept);
        if !self.following {
            return;
        }
        let step = (
            self.target_position().x.wrapping_sub(from.x),
            self.target_position().y.wrapping_sub(from.y),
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
                // The follower's place in the trail, the oldest one when the trail is shorter.
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "`spacing` is at most 32767 and `k` is below `FOLLOWER_COUNT`, so `spacing * (k + 1)` is between 1 and 163835"
                )]
                let place = spacing * (k + 1) - 1;
                let Some(&to) = self
                    .step_history
                    .get(place)
                    .or_else(|| self.step_history.last())
                else {
                    continue;
                };
                to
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
        let scaled = i32::from(duration)
            .wrapping_mul(units)
            .wrapping_add(STEP_UNITS - 1)
            / STEP_UNITS;
        u8::try_from(scaled.max(1)).unwrap_or(u8::MAX)
    }

    /// Places the player at rest on tile `(x, y)`, keeping its facing.
    pub fn warp(&mut self, x: i32, y: i32) {
        self.leap = None;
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
        self.restart_history(HalfPoint::of_tile(tile.0, tile.1));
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
        self.walk_toward(input.direction(), collision, false)
    }

    /// [`Self::walk`] toward `direction`: the event
    /// runner's hero walks by the frame's settled code
    /// ([`crate::input::DirectionCodes::hero`]).
    ///
    /// Returns the position the touch check reads, if the step tried asks
    /// for one: a refused step's target, and with `check_open_steps`
    /// ([`CompatProfile::touch_checks_every_step`]) every step's.
    ///
    /// [`CompatProfile::touch_checks_every_step`]:
    /// crate::compat::CompatProfile::touch_checks_every_step
    pub fn walk_toward<C: CollisionWorld>(
        &mut self,
        direction: Option<Direction>,
        collision: &C,
        check_open_steps: bool,
    ) -> Option<HalfPoint> {
        let mut bumped = None;
        if let Some(direction) = direction.filter(|_| !self.is_moving) {
            if check_open_steps || !self.step_open(direction, collision) {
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

    /// `Self::step_open` from `at`, a position the character is not at:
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

    /// The half-tile distance between two positions along their longer axis.
    fn distance_units(from: HalfPoint, to: HalfPoint) -> i32 {
        let dx = to.x.wrapping_sub(from.x).unsigned_abs();
        let dy = to.y.wrapping_sub(from.y).unsigned_abs();
        i32::try_from(dx.max(dy)).unwrap_or(i32::MAX)
    }

    /// Slides the player to `to` (half tiles), as a write to the hero's
    /// position character variables does: the drawn position moves toward
    /// the new target at the move speed, a tile in [`Self::step_ticks`]
    /// ticks. A slide under way is retargeted from where it has got to.
    pub fn slide_to(&mut self, to: HalfPoint) {
        if self.is_moving && self.step_duration > 0 && self.step_progress > 0 {
            let from = self.position();
            let target = self.target_position();
            let progress = i32::from(self.step_progress);
            let duration = i32::from(self.step_duration);
            let along = |from: i32, target: i32| {
                let moved = i64::from(target.wrapping_sub(from))
                    .wrapping_mul(i64::from(progress))
                    .checked_div(i64::from(duration))
                    .unwrap_or(0);
                from.saturating_add(i32::try_from(moved).unwrap_or(0))
            };
            let now = HalfPoint {
                x: along(from.x, target.x),
                y: along(from.y, target.y),
            };
            self.tile_x = now.x.div_euclid(UNITS_PER_TILE);
            self.tile_y = now.y.div_euclid(UNITS_PER_TILE);
            self.half = (
                now.x.rem_euclid(UNITS_PER_TILE),
                now.y.rem_euclid(UNITS_PER_TILE),
            );
        }
        let from = self.position();
        self.set_target(to);
        let units = Self::distance_units(from, to);
        if units == 0 {
            self.tile_x = self.target_x;
            self.tile_y = self.target_y;
            self.half = self.target_half;
            self.is_moving = false;
            self.step_progress = 0;
        } else {
            self.is_moving = true;
            self.step_progress = 0;
            self.step_duration = Self::unit_duration(self.step_ticks(), units);
            self.chained_step = false;
            self.arrived = false;
        }
    }

    /// Sets the move speed, and times a step that has not yet run a tick by
    /// it: a speed set on the tick a slide started applies to that slide.
    pub fn set_move_speed(&mut self, speed: u8) {
        self.move_speed = speed;
        if self.is_moving && self.step_progress == 0 {
            let units = Self::distance_units(self.position(), self.target_position());
            self.step_duration = Self::unit_duration(self.step_ticks(), units);
        }
    }

    /// Restarts the walk cycle at its neutral pose, as on coming to rest;
    /// not while [`Self::walking_pose`] keeps it going.
    pub fn reset_animation(&mut self) {
        for follower in self
            .followers
            .iter_mut()
            .filter(|f| !f.is_moving && !f.walking_pose)
        {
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
        for follower in &mut self.followers {
            follower.tick_walking_pose_by(frame_step);
        }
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
        if !self.walk_animation {
            return;
        }
        self.accumulator += f64::from(frame_step.max(1)) * DEFAULT_STEP_ACCUMULATION;
        if self.accumulator > animation_threshold_for(self.pattern_count, self.animation_frequency)
        {
            self.accumulator = 0.0;
            self.cycle_index = next_cycle_index(self.pattern_count, self.cycle_index);
        }
    }

    /// Faces `direction` and starts a step if the way is open; a blocked step
    /// turns the player in place. A blocked diagonal slides along whichever
    /// of its cardinal parts is open (vertical first), still facing the
    /// diagonal (Game.exe walks the diagonal sprite along the wall). The
    /// facing follows [`Direction::resolve_step_facing`]: without diagonal
    /// sprites it is never a diagonal.
    fn try_step<C: CollisionWorld>(&mut self, direction: Direction, collision: &C) {
        self.facing = direction.resolve_step_facing(self.facing, self.diagonal_sprites);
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

crate::savestate::codec::persist_struct!(Player {
    tile_x,
    tile_y,
    target_x,
    target_y,
    half,
    target_half,
    step_units,
    full_hitbox,
    pixel,
    walking_pose,
    facing,
    is_moving,
    step_progress,
    step_duration,
    move_speed,
    speed_table,
    tile_size,
    followers,
    following,
    synchro,
    step_history,
    follower_spacing,
    pushed_out,
    arrived,
    chained_step,
    accumulator,
    cycle_index,
    animation_frequency,
    pattern_count,
    walk_animation,
    diagonal_sprites
} skip {
    motion,
    leap
});

#[cfg(test)]
mod tests;
