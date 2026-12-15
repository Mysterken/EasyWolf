//! Party followers: the caterpillar of up to five characters trailing the hero
//! (Game.exe's follower characters).
//!
//! A follower never decides where to go. When the hero starts a step, each
//! follower starts a step of the same length to a position from the hero's
//! step history ([`crate::Player`] hands them out), a whole tile behind the
//! character ahead of it, so the party unfolds one tile at a time behind the
//! hero. Followers are non-solid: nothing in the
//! collision test consults them.

use crate::animation::{
    DEFAULT_PATTERN_COUNT, DEFAULT_STEP_ACCUMULATION, WALK_CYCLE_SEQUENCE, WIDE_PATTERN_COUNT,
    animation_threshold_for, idle_pattern, neutral_column, next_cycle_index,
};
use crate::contact::{HalfPoint, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::motion_history::MotionHistory;
use crate::player::{NEUTRAL_COLUMN, Player};

/// Followers in a party: slots 1..=5 behind the leader.
pub const FOLLOWER_COUNT: usize = 5;

/// One party follower, on the same tile grid as the hero.
#[derive(Debug, Clone, PartialEq)]
pub struct Follower {
    /// Party slot, 1..=5.
    pub slot: usize,
    /// The tile holding the position.
    pub tile_x: i32,
    /// The tile row holding the position.
    pub tile_y: i32,
    /// Destination of the current step; equals the tile position at rest.
    pub target_x: i32,
    /// The destination tile row of the current step.
    pub target_y: i32,
    /// Units (0 or 1) the position lies right of / below the tile.
    pub half: (i32, i32),
    /// The same for the step's destination.
    pub target_half: (i32, i32),
    /// The direction the follower faces.
    pub facing: Direction,
    /// Whether a step is under way.
    pub is_moving: bool,
    /// What the last movement phases did (command 124's "Moving?" field).
    pub motion: MotionHistory,
    /// Ticks elapsed in the current step, `0..step_duration`.
    pub step_progress: u8,
    /// Length of the current step in ticks (60 UPS).
    pub step_duration: u8,
    /// Frame steps counted toward the next walk pattern, as the hero's
    /// ([`crate::Player::accumulator`]).
    pub accumulator: f64,
    /// Step of the walk cycle, as the hero's [`crate::Player::cycle_index`].
    pub cycle_index: u8,
    /// Animation frequency picking the accumulator's threshold; 2, the hero's.
    pub animation_frequency: u8,
    /// Patterns per facing of the sheet, as the hero's
    /// [`crate::Player::pattern_count`].
    pub pattern_count: u8,
    /// A forced route (command 201) moves the follower: the hero's
    /// steps do not lead it and the route advances its steps.
    pub routed: bool,
    /// Command 290 type 8, "Walking Pose" (CE 39 sets it on `-3`): the walk cycle keeps
    /// animating at rest, as the hero's [`crate::Player::walking_pose`].
    pub walking_pose: bool,
}

impl Follower {
    /// A follower of party `slot` at rest on tile `(0, 0)`.
    pub fn new(slot: usize) -> Self {
        Self {
            slot,
            tile_x: 0,
            tile_y: 0,
            target_x: 0,
            target_y: 0,
            half: (0, 0),
            target_half: (0, 0),
            facing: Direction::Down,
            is_moving: false,
            motion: MotionHistory::default(),
            step_progress: 0,
            step_duration: 0,
            accumulator: 0.0,
            cycle_index: 0,
            animation_frequency: 2,
            pattern_count: DEFAULT_PATTERN_COUNT,
            routed: false,
            walking_pose: false,
        }
    }

    fn point(x: i32, y: i32, half: (i32, i32)) -> HalfPoint {
        HalfPoint {
            x: x.saturating_mul(UNITS_PER_TILE).saturating_add(half.0),
            y: y.saturating_mul(UNITS_PER_TILE).saturating_add(half.1),
        }
    }

    /// The position in half tiles: the tile and the half-tile offset.
    pub fn position(&self) -> HalfPoint {
        Self::point(self.tile_x, self.tile_y, self.half)
    }

    /// Where the step under way leads (the position at rest).
    pub fn target_position(&self) -> HalfPoint {
        Self::point(self.target_x, self.target_y, self.target_half)
    }

    /// Copies the follower's place and step into `body`, the [`Player`] an
    /// [`crate::EventActor`] runs the follower's forced route on.
    pub(crate) fn lend_to(&self, body: &mut Player) {
        body.tile_x = self.tile_x;
        body.tile_y = self.tile_y;
        body.target_x = self.target_x;
        body.target_y = self.target_y;
        body.half = self.half;
        body.target_half = self.target_half;
        body.facing = self.facing;
        body.is_moving = self.is_moving;
        body.step_progress = self.step_progress;
        body.step_duration = self.step_duration;
        body.accumulator = self.accumulator;
        body.cycle_index = self.cycle_index;
        body.pattern_count = self.pattern_count;
    }

    /// Takes back what a route did to `body` ([`Self::lend_to`]).
    pub(crate) fn take_from(&mut self, body: &Player) {
        self.tile_x = body.tile_x;
        self.tile_y = body.tile_y;
        self.target_x = body.target_x;
        self.target_y = body.target_y;
        self.half = body.half;
        self.target_half = body.target_half;
        self.facing = body.facing;
        self.is_moving = body.is_moving;
        self.step_progress = body.step_progress;
        self.step_duration = body.step_duration;
        self.accumulator = body.accumulator;
        self.cycle_index = body.cycle_index;
    }

    /// Places the follower at rest on tile `(x, y)`, facing `facing`.
    pub fn warp(&mut self, x: i32, y: i32, facing: Direction) {
        self.warp_to(HalfPoint::of_tile(x, y), facing);
    }

    /// Places the follower at rest at `at`, in half tiles, facing `facing`.
    pub fn warp_to(&mut self, at: HalfPoint, facing: Direction) {
        self.tile_x = at.x.div_euclid(UNITS_PER_TILE);
        self.tile_y = at.y.div_euclid(UNITS_PER_TILE);
        self.half = (
            at.x.rem_euclid(UNITS_PER_TILE),
            at.y.rem_euclid(UNITS_PER_TILE),
        );
        self.target_x = self.tile_x;
        self.target_y = self.tile_y;
        self.target_half = self.half;
        self.facing = facing;
        self.is_moving = false;
        self.step_progress = 0;
        self.reset_animation();
    }

    /// Starts a step of `duration` ticks to `to`, facing the way it leads
    /// (the facing stays when it does not change the position). A step to
    /// where the follower already stands leaves it at rest.
    pub fn start_step(&mut self, to: HalfPoint, duration: u8) {
        let from = self.position();
        if from == to {
            return;
        }
        if let Some(facing) =
            Direction::from_delta(to.x.wrapping_sub(from.x), to.y.wrapping_sub(from.y))
        {
            self.facing = facing;
        }
        self.target_x = to.x.div_euclid(UNITS_PER_TILE);
        self.target_y = to.y.div_euclid(UNITS_PER_TILE);
        self.target_half = (
            to.x.rem_euclid(UNITS_PER_TILE),
            to.y.rem_euclid(UNITS_PER_TILE),
        );
        self.is_moving = true;
        self.step_progress = 0;
        self.step_duration = duration.max(1);
    }

    /// Advances a step under way by `frame_step` ticks (a step of 0 acts as
    /// 1), with its walk animation, like [`crate::Player::advance_step_by`].
    /// Returns true when the step arrived on its target.
    pub fn advance_step_by(&mut self, frame_step: u32) -> bool {
        if !self.is_moving {
            return false;
        }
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
        true
    }

    /// Takes back a step that has not run a tick yet ([`crate::Player::cancel_unstarted_chained_step`]):
    /// the follower stays on the tile it stands on. A step that has begun is left alone.
    pub fn cancel_unstarted_step(&mut self) -> bool {
        if !self.is_moving || self.step_progress != 0 {
            return false;
        }
        self.target_x = self.tile_x;
        self.target_y = self.tile_y;
        self.target_half = self.half;
        self.is_moving = false;
        self.reset_animation();
        true
    }

    /// Counts `frame_step` toward the next walk pattern, as
    /// [`crate::Player`] does for the hero.
    fn advance_animation(&mut self, frame_step: u32) {
        self.accumulator += f64::from(frame_step.max(1)) * DEFAULT_STEP_ACCUMULATION;
        if self.accumulator > animation_threshold_for(self.pattern_count, self.animation_frequency)
        {
            self.accumulator = 0.0;
            self.cycle_index = next_cycle_index(self.pattern_count, self.cycle_index);
        }
    }

    /// One tick of [`Self::walking_pose`] at rest: the walk cycle goes on counting `frame_step`
    /// (a step under way animates itself).
    pub fn tick_walking_pose_by(&mut self, frame_step: u32) {
        if self.walking_pose && !self.is_moving {
            self.advance_animation(frame_step);
        }
    }

    /// Restarts the walk cycle at its neutral pose.
    pub fn reset_animation(&mut self) {
        self.cycle_index = 0;
        self.accumulator = 0.0;
    }

    /// Sprite sheet column to draw (3 patterns: 0 left foot, 1 neutral,
    /// 2 right foot; 5 patterns: the ping-pong around the neutral column 2).
    pub fn animation_column(&self) -> usize {
        if self.is_moving || self.walking_pose {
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

    /// Pixel position for rendering, interpolated between tiles while moving.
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
        (x * unit, y * unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn tile(x: i32, y: i32) -> HalfPoint {
        HalfPoint::of_tile(x, y)
    }

    #[test]
    fn starts_at_rest_and_neutral() {
        let follower = Follower::new(3);
        assert_eq!(follower.slot, 3);
        assert!(!follower.is_moving);
        assert_eq!(follower.animation_column(), 1);
        assert_eq!(follower.render_position(16.0), (0.0, 0.0));
    }

    #[test]
    fn warp_places_it_at_rest_facing() {
        let mut follower = Follower::new(1);
        follower.start_step(tile(1, 0), 8);
        follower.warp(4, 5, Direction::Up);
        assert_eq!(follower.position(), tile(4, 5));
        assert_eq!(follower.target_position(), tile(4, 5));
        assert_eq!(follower.facing, Direction::Up);
        assert!(!follower.is_moving);

        follower.warp_to(HalfPoint { x: 7, y: 3 }, Direction::Left);
        assert_eq!((follower.tile_x, follower.tile_y), (3, 1));
        assert_eq!(follower.half, (1, 1));
        assert_eq!(follower.position(), HalfPoint { x: 7, y: 3 });
    }

    #[test]
    fn a_step_to_its_own_position_stays_idle() {
        let mut follower = Follower::new(1);
        follower.warp(2, 2, Direction::Left);
        follower.start_step(tile(2, 2), 8);
        assert!(!follower.is_moving);
        assert_eq!(follower.facing, Direction::Left);
    }

    #[test]
    fn a_step_faces_its_way_and_arrives_after_its_duration() {
        let mut follower = Follower::new(1);
        follower.warp(2, 2, Direction::Down);
        follower.start_step(tile(3, 2), 8);
        assert!(follower.is_moving);
        assert_eq!(follower.facing, Direction::Right);
        assert_eq!(follower.target_position(), tile(3, 2));
        for _ in 1..8 {
            assert!(!follower.advance_step_by(1));
        }
        assert!(follower.advance_step_by(1));
        assert_eq!((follower.tile_x, follower.tile_y), (3, 2));
        assert!(!follower.is_moving);
        assert_eq!(follower.step_progress, 0);
        assert!(!follower.advance_step_by(1), "nothing left to advance");
    }

    #[test]
    fn steps_advance_by_the_frame_step() {
        let mut follower = Follower::new(1);
        follower.start_step(tile(0, 1), 8);
        assert!(!follower.advance_step_by(0));
        assert_eq!(follower.step_progress, 1);
        assert!(!follower.advance_step_by(3));
        assert!(follower.advance_step_by(4));
    }

    #[test]
    fn walking_cycles_the_animation_columns() {
        let mut follower = Follower::new(1);
        assert_eq!(follower.animation_frequency, 2);
        follower.start_step(tile(10, 0), 200);
        let mut columns = vec![follower.animation_column()];
        for _ in 0..43 {
            follower.advance_step_by(1);
            columns.push(follower.animation_column());
        }
        // The count passes the threshold of 10 on the 11th frame step, so a
        // pattern lasts 11 ticks: 1 -> 2 -> 1 -> 0, like the hero's.
        let expected: Vec<usize> = [(1, 11), (2, 11), (1, 11), (0, 11)]
            .into_iter()
            .flat_map(|(column, ticks)| vec![column; ticks])
            .collect();
        assert_eq!(columns, expected);

        follower.warp(0, 0, Direction::Down);
        assert_eq!(follower.animation_column(), 1);
        follower.start_step(tile(1, 0), 8);
        assert_eq!(follower.animation_column(), 1, "the cycle starts over");
    }

    #[test]
    fn render_position_interpolates() {
        let mut follower = Follower::new(1);
        follower.warp(2, 3, Direction::Down);
        follower.start_step(tile(3, 3), 8);
        assert_eq!(follower.render_position(32.0), (64.0, 96.0));
        follower.advance_step_by(2);
        assert_eq!(follower.render_position(32.0), (72.0, 96.0));
        follower.advance_step_by(6);
        assert_eq!(follower.render_position(32.0), (96.0, 96.0));

        follower.start_step(tile(3, 2), 8);
        follower.advance_step_by(4);
        assert_eq!(follower.render_position(32.0), (96.0, 80.0));
    }

    #[test]
    fn a_step_that_has_not_run_a_tick_can_be_taken_back_and_one_that_has_cannot() {
        let mut follower = Follower::new(1);
        follower.warp(2, 3, Direction::Down);
        // At rest: nothing to take back.
        assert!(!follower.cancel_unstarted_step());
        follower.start_step(HalfPoint::of_tile(3, 3), 8);
        follower.cycle_index = 2;
        assert!(follower.cancel_unstarted_step());
        assert!(!follower.is_moving);
        assert_eq!(follower.target_position(), follower.position());
        assert_eq!(follower.position(), HalfPoint::of_tile(2, 3));
        assert_eq!(follower.cycle_index, 0);
        // Once it has run a tick the step is its own.
        follower.start_step(HalfPoint::of_tile(3, 3), 8);
        follower.advance_step_by(1);
        assert!(!follower.cancel_unstarted_step());
        assert!(follower.is_moving);
    }

    #[test]
    fn a_walk_cycle_index_at_the_top_of_its_range_wraps_to_the_first_pose() {
        // A restored body can hold any index; one past 255 must not overflow.
        let mut follower = Follower::new(1);
        follower.cycle_index = u8::MAX;
        follower.accumulator = f64::MAX;
        follower.advance_animation(1);
        assert_eq!(follower.cycle_index, 0);
        assert_eq!(follower.accumulator, 0.0);
    }

    #[test]
    fn walk_animation_steps_every_threshold_by_pattern_count() {
        let thresholds = [
            (3, [1, 7, 11, 17, 25, 61, 85]),
            (5, [1, 4, 6, 9, 13, 41, 64]),
        ];
        for (count, expected) in thresholds {
            for (frequency, steps) in (0..=6_u8).zip(expected) {
                let mut follower = Follower::new(1);
                follower.pattern_count = count;
                follower.animation_frequency = frequency;
                let mut taken = 0;
                while follower.cycle_index == 0 {
                    follower.advance_animation(1);
                    taken += 1;
                }
                assert_eq!(taken, steps, "{count} patterns, frequency {frequency}");
            }
        }
    }
}
