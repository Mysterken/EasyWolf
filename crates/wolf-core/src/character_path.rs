//! Auto Move along a stored plan: the character path API of Game.exe 3.733
//! (spec `native_click_move_trace.md` section 15).
//!
//! A character plans once, when the command starts: the shared grid search
//! of [`crate::find_path`] from its tile (the tile ahead, between tiles) to
//! the goal, against the obstacle table of the characters on the map when
//! the large budget is on. It then follows the plan a step at a
//! time. With the plan's re-plan option on, every tick at a tile centre
//! searches again, from the character to a waypoint a few tiles ahead, so a
//! character that steps onto the path is walked round; without it the plan
//! is followed blindly. When the plan runs out the character steps onto the
//! goal if it is within two half tiles, or turns toward it.

use std::cell::OnceCell;
use std::collections::VecDeque;

use crate::direction::Direction;
use crate::find_path::{Answer, Entity, ObstacleTable, PathTiles, Query, footprint, solve};

/// Plan option bit 0: search again round obstacles on the way (routes 60
/// and 61).
pub(crate) const REPLAN: u8 = 0x01;
/// Plan option bit 4: the large search budget (route 61).
pub(crate) const LARGE_BUDGET: u8 = 0x10;

/// The look-ahead index: the waypoint a detour aims for, if
/// nothing stands on it.
const LOOK_AHEAD: usize = 5;
/// Waypoints from this index on are not tried as a replacement for a
/// blocked look-ahead waypoint.
const LOOK_AHEAD_END: usize = 10;
/// What bit 4 adds to the search budget.
const LARGE_BUDGET_EXTRA: i64 = 0x396c;
/// What the budget loses without bit 4.
const SMALL_BUDGET_CUT: i64 = 300;
/// The goal counts as reached within this many half tiles per axis.
const ARRIVAL_RANGE: i32 = 2;

/// A character's stored plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    options: u8,
    goal: (i32, i32),
    waypoints: VecDeque<(i32, i32)>,
}

/// What the follower reads of the character and its world.
pub(crate) struct Mover<'a> {
    /// The ID the obstacle table knows the character by, so that it never
    /// blocks itself: a map event's, [`crate::find_path::HERO`] for the hero.
    pub id: i32,
    /// Position in half tiles; the tile being stepped to during a step.
    pub position: (i32, i32),
    /// The direction of the step in progress or of the last one, which says
    /// which neighbour a character between tiles is entering.
    pub heading: (i32, i32),
    /// "1x1 Hitbox": its footprint has two rows at an odd half y,
    /// and it takes no half-step axis rule.
    pub full_hitbox: bool,
    pub eight_directions: bool,
    pub loops: (bool, bool),
    pub tiles: &'a dyn PathTiles,
    pub entities: &'a [Entity],
}

/// What the character does this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// One step toward this tile; the plan goes on.
    Step((i32, i32)),
    /// The plan is spent: one step onto the goal, which ends the command.
    Arrive((i32, i32)),
    /// The plan is spent and the goal is out of reach: turn toward it,
    /// which ends the command.
    Turn(Direction),
}

/// The search budget: twice the distance between
/// the tiles plus 500, `0x396c` more with [`LARGE_BUDGET`], 300 less
/// without.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the operands are i64 sums of two u32 distances plus small constants, far below i64::MAX"
)]
pub(crate) fn budget(options: u8, from: (i32, i32), to: (i32, i32)) -> i64 {
    let distance = i64::from(from.0.abs_diff(to.0)) + i64::from(from.1.abs_diff(to.1));
    let base = 2 * distance + 500;
    if options & LARGE_BUDGET != 0 {
        base + LARGE_BUDGET_EXTRA
    } else {
        base - SMALL_BUDGET_CUT
    }
}

impl Plan {
    /// The tiles the plan has left to walk.
    pub(crate) fn len(&self) -> usize {
        self.waypoints.len()
    }

    /// Mode 1 of the character path search: plans to `goal` with a single search from the
    /// start tile of [`seam_start`]: between
    /// tiles the character plans from the tile ahead toward the goal, never
    /// from the one behind. `None`: no path. Only [`LARGE_BUDGET`] (routes
    /// 61 and 161) searches among the characters; the others plan over the
    /// tiles alone (the search skips the obstacle table when its argument 2
    /// is 0), and meet a character on the way as a detour that finds no way
    /// round.
    pub(crate) fn start(mover: &Mover<'_>, goal: (i32, i32), options: u8) -> Option<Self> {
        let (width, height) = mover.tiles.size();
        let start = if mover.full_hitbox {
            tile_of(mover.position)
        } else {
            (
                seam_start(mover.position.0, goal.0, width, mover.loops.0),
                seam_start(mover.position.1, goal.1, height, mover.loops.1),
            )
        };
        let entities = if options & LARGE_BUDGET != 0 {
            mover.entities
        } else {
            &[]
        };
        mover
            .search_among(entities, start, goal, options)
            .map(|waypoints| Self {
                options,
                goal,
                waypoints: waypoints.into(),
            })
    }

    /// The waypoint follower, one tick. `planning` is the tick
    /// the plan was made on.
    pub(crate) fn follow(&mut self, mover: &Mover<'_>, planning: bool) -> Next {
        let position = mover.position;
        let at = |tile: (i32, i32)| half_tile(tile) == position;
        while self.waypoints.front().is_some_and(|&tile| at(tile)) {
            self.waypoints.pop_front();
        }
        let Some(&next) = self.waypoints.front() else {
            return self.arrive(mover);
        };
        let replan = self.options & REPLAN != 0;
        // Built at most once a tick, and only if something asks.
        let table = OnceCell::new();
        let obstacles = || table.get_or_init(|| mover.obstacles(self.goal));
        let blocked = |tile: (i32, i32)| obstacles().blocks(tile.0, tile.1);
        let footprint_blocked = || mover.footprint().any(blocked);

        // Between tiles: finish the step in progress unless it is refused.
        if mover.between_tiles() {
            let entering = mover.entering();
            let refused =
                (planning && !mover.passable(entering)) || (replan && footprint_blocked());
            if !refused {
                return Next::Step(entering);
            }
        }
        if !replan {
            return Next::Step(mover.aim(next));
        }

        // Re-sync: forget the plan up to the waypoint the character stands on.
        if let Some(index) = self.waypoints.iter().position(|&tile| at(tile)) {
            self.waypoints.drain(..=index);
        }
        let Some(&next) = self.waypoints.front() else {
            return self.arrive(mover);
        };

        let target = look_ahead(self.waypoints.len(), |index| {
            self.waypoints
                .get(index)
                .is_some_and(|&tile| !blocked(tile))
        });
        let here = tile_of(position);
        let goal = self.waypoints.get(target).copied().unwrap_or(next);
        let mut detour = mover.search(here, goal, self.options).unwrap_or_default();
        if detour.first().is_some_and(|&tile| at(tile)) {
            detour.remove(0);
        }
        if detour.is_empty() {
            // No way round: on along the plan, into whatever is there.
            return Next::Step(mover.aim(next));
        }
        let cell = mover.entering();
        let (Some(&head), second) = (detour.first(), detour.get(1).copied()) else {
            return Next::Step(mover.aim(next));
        };
        if let Some(second) = second
            && planning
            && footprint_blocked()
            && mover.footprint().any(|tile| tile == head)
        {
            return Next::Step(second);
        }
        Next::Step(mover.aim(match second {
            Some(second) if second == cell && head != cell => second,
            _ => head,
        }))
    }

    /// The plan is spent.
    fn arrive(&mut self, mover: &Mover<'_>) -> Next {
        self.waypoints.clear();
        let (width, height) = mover.tiles.size();
        let (goal_x, goal_y) = half_tile(self.goal);
        let dx = reach(mover.position.0, goal_x, width, mover.loops.0);
        let dy = reach(mover.position.1, goal_y, height, mover.loops.1);
        if dx.abs() <= ARRIVAL_RANGE && dy.abs() <= ARRIVAL_RANGE {
            return Next::Arrive(self.goal);
        }
        // The dominant axis; vertical on a tie only when there is no
        // horizontal distance.
        Next::Turn(if dy.abs() > dx.abs() || dx == 0 {
            if dy < 0 {
                Direction::Up
            } else {
                Direction::Down
            }
        } else if dx < 0 {
            Direction::Left
        } else {
            Direction::Right
        })
    }
}

impl Mover<'_> {
    /// The shared search from `start` to `goal` with the budget of
    /// [`budget`]; the tiles from `start` to `goal`, or `None`.
    fn search(&self, start: (i32, i32), goal: (i32, i32), options: u8) -> Option<Vec<(i32, i32)>> {
        self.search_among(self.entities, start, goal, options)
    }

    /// [`Self::search`] with `entities` as the characters in the way.
    fn search_among(
        &self,
        entities: &[Entity],
        start: (i32, i32),
        goal: (i32, i32),
        options: u8,
    ) -> Option<Vec<(i32, i32)>> {
        let query = Query {
            eight: self.eight_directions,
            v2: false,
            loops: self.loops,
            start,
            goal,
            pop_limit: budget(options, start, goal),
        };
        match solve(&query, self.tiles, entities, self.id) {
            Answer::Path(path) => Some(path),
            Answer::NoPath | Answer::TooFar => None,
        }
    }

    /// The obstacle table with the character's own cells free.
    fn obstacles(&self, goal: (i32, i32)) -> ObstacleTable {
        ObstacleTable::build(self.entities, self.id, self.tiles.size(), goal)
    }

    /// The tiles the character covers now.
    fn footprint(&self) -> impl Iterator<Item = (i32, i32)> {
        footprint(&Entity {
            id: self.id,
            half: self.position,
            hidden: false,
            pass_through: false,
            has_graphic: true,
            full_hitbox: self.full_hitbox,
            fraction: 0,
        })
    }

    /// An odd half coordinate on either axis.
    fn between_tiles(&self) -> bool {
        self.position.0.rem_euclid(2) != 0 || self.position.1.rem_euclid(2) != 0
    }

    /// The tile the character stands on, or the one it is entering when it
    /// is between tiles: the neighbour on the side it is heading to.
    fn entering(&self) -> (i32, i32) {
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "div_euclid(2) is at most i32::MAX / 2, so adding 1 cannot overflow"
        )]
        let axis = |half: i32, heading: i32| match (half.rem_euclid(2), heading < 0) {
            (0, _) => half / 2,
            (_, true) => half.div_euclid(2),
            (_, false) => half.div_euclid(2) + 1,
        };
        (
            axis(self.position.0, self.heading.0),
            axis(self.position.1, self.heading.1),
        )
    }

    /// Whether the map lets a character onto `tile`.
    fn passable(&self, tile: (i32, i32)) -> bool {
        let (x, y) = half_tile(tile);
        self.tiles.tile_open(x, y, 10, 0, false, self.loops)
    }

    /// The step target for `tile`: a character that can walk
    /// half tiles and is midway through one finishes that step first, by
    /// keeping to the other axis' own tile.
    fn aim(&self, tile: (i32, i32)) -> (i32, i32) {
        let (x, y) = self.position;
        if self.full_hitbox {
            tile
        } else if x.rem_euclid(2) != 0 && half_tile(tile).0 != x {
            (tile.0, y / 2)
        } else if y.rem_euclid(2) != 0 && half_tile(tile).1 != y {
            (x / 2, tile.1)
        } else {
            tile
        }
    }
}

/// The waypoint a detour aims for: index 5, or the last one of
/// a shorter plan. When something stands on it, the first free waypoint
/// after it up to index 9; failing that, the nearest free one before it;
/// failing that, it anyway. `free` tells whether a waypoint is clear.
fn look_ahead(count: usize, free: impl Fn(usize) -> bool) -> usize {
    let ahead = count.saturating_sub(1).min(LOOK_AHEAD);
    if free(ahead) {
        return ahead;
    }
    (ahead.saturating_add(1)..count.min(LOOK_AHEAD_END))
        .find(|&index| free(index))
        .or_else(|| (0..ahead).rev().find(|&index| free(index)))
        .unwrap_or(ahead)
}

/// The half-tile distance from `from` to `to` on an axis of `size` tiles,
/// the short way round when the map loops on it.
fn reach(from: i32, to: i32, size: i32, looped: bool) -> i32 {
    let delta = to.wrapping_sub(from);
    let span = size.saturating_mul(2);
    let half_span = span / 2;
    if !looped {
        delta
    } else if delta > half_span {
        delta.wrapping_sub(span)
    } else if delta < half_span.wrapping_neg() {
        delta.wrapping_add(span)
    } else {
        delta
    }
}

/// The start tile on one axis: on an odd half
/// coordinate the tile ahead toward the goal (the goal counts as ahead when
/// it is level or beyond), else the tile behind. An even one is on its tile.
fn seam_start(pos: i32, goal: i32, size: i32, looped: bool) -> i32 {
    let base = pos.div_euclid(2);
    if pos.rem_euclid(2) == 0 {
        return base;
    }
    if reach(pos, goal.saturating_mul(2), size, looped) >= 0 {
        // `base` is at most i32::MAX / 2, so this cannot saturate.
        base.saturating_add(1)
    } else {
        base
    }
}

/// A tile as half-tile coordinates. Wraps at 32 bits like the original's
/// integer arithmetic.
fn half_tile((x, y): (i32, i32)) -> (i32, i32) {
    (x.wrapping_mul(2), y.wrapping_mul(2))
}

fn tile_of((x, y): (i32, i32)) -> (i32, i32) {
    (x.div_euclid(2), y.div_euclid(2))
}

crate::savestate::codec::persist_struct!(Plan {
    options,
    goal,
    waypoints
});

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// An open map of `size` tiles with whole-tile walls.
    struct Floor {
        size: (i32, i32),
        walls: Vec<(i32, i32)>,
    }

    impl PathTiles for Floor {
        fn size(&self) -> (i32, i32) {
            self.size
        }

        fn tile_open(
            &self,
            x: i32,
            y: i32,
            _dir: i32,
            _units: i32,
            _full_hitbox: bool,
            _loops: (bool, bool),
        ) -> bool {
            let (width, height) = self.size;
            (0..width * 2 - 1).contains(&x)
                && (0..height * 2 - 1).contains(&y)
                && !self
                    .walls
                    .contains(&(x.div_euclid(2), (y + 1).div_euclid(2)))
        }
    }

    fn character(id: i32, tile: (i32, i32)) -> Entity {
        Entity {
            id,
            half: (tile.0 * 2, tile.1 * 2),
            hidden: false,
            pass_through: false,
            has_graphic: true,
            full_hitbox: false,
            fraction: 0,
        }
    }

    fn mover<'a>(floor: &'a Floor, entities: &'a [Entity], position: (i32, i32)) -> Mover<'a> {
        Mover {
            id: 1,
            position,
            heading: (1, 0),
            full_hitbox: false,
            eight_directions: false,
            loops: (false, false),
            tiles: floor,
            entities,
        }
    }

    fn plan(options: u8, goal: (i32, i32), waypoints: &[(i32, i32)]) -> Plan {
        Plan {
            options,
            goal,
            waypoints: waypoints.iter().copied().collect(),
        }
    }

    fn floor(width: i32, height: i32) -> Floor {
        Floor {
            size: (width, height),
            walls: Vec::new(),
        }
    }

    #[test]
    fn the_budget_is_twice_the_distance_plus_500_less_300_unless_large() {
        assert_eq!(budget(0, (0, 0), (3, 4)), 2 * 7 + 500 - 300);
        assert_eq!(budget(REPLAN, (5, 5), (5, 5)), 200);
        assert_eq!(
            budget(REPLAN | LARGE_BUDGET, (0, 0), (3, 4)),
            2 * 7 + 500 + 0x396c
        );
    }

    #[test]
    fn a_plan_runs_from_the_tile_the_character_stands_on_to_the_goal() {
        let floor = floor(8, 3);
        let me = mover(&floor, &[], (2, 2));
        let plan = Plan::start(&me, (4, 1), REPLAN).expect("a path");
        assert_eq!(plan.waypoints.front(), Some(&(1, 1)));
        assert_eq!(plan.waypoints.back(), Some(&(4, 1)));
        assert_eq!(plan.goal, (4, 1));
    }

    #[test]
    fn a_goal_behind_a_wall_of_characters_has_no_plan() {
        let floor = floor(8, 1);
        let held = [character(7, (3, 0))];
        let me = mover(&floor, &held, (2, 0));
        assert_eq!(Plan::start(&me, (6, 0), REPLAN | LARGE_BUDGET), None);
    }

    #[test]
    fn only_the_large_budget_plans_among_the_characters() {
        // The search skips the obstacle table without it: the same
        // wall of characters is no obstacle to the first search.
        let floor = floor(8, 1);
        let held = [character(7, (3, 0))];
        let me = mover(&floor, &held, (2, 0));
        for options in [0, REPLAN] {
            let plan = Plan::start(&me, (6, 0), options).expect("a path over the tiles");
            assert_eq!(plan.waypoints.back(), Some(&(6, 0)), "options {options}");
        }
        assert_eq!(Plan::start(&me, (6, 0), LARGE_BUDGET), None);
    }

    #[test]
    fn between_tiles_a_plan_starts_on_the_tile_ahead_and_never_steps_back() {
        // Midway from tile 1 to tile 2 on a one-wide row, a character holds
        // tile 2. Route 60 plans over the tiles alone from the
        // tile ahead, and with no way round walks on into the character
        // rather than back to tile 1.
        let floor = floor(6, 1);
        let held = [character(7, (2, 0))];
        let mut me = mover(&floor, &held, (3, 0));
        for heading in [(1, 0), (-1, 0)] {
            me.heading = heading;
            let mut plan = Plan::start(&me, (5, 0), REPLAN).expect("a path from tile 2");
            assert_eq!(plan.waypoints.front(), Some(&(2, 0)), "heading {heading:?}");
            assert_eq!(
                plan.follow(&me, true),
                Next::Step((2, 0)),
                "heading {heading:?}"
            );
        }
    }

    #[test]
    fn a_seam_plan_starts_toward_the_goal_on_each_odd_axis() {
        let floor = floor(8, 8);
        let start = |position, goal| {
            let me = mover(&floor, &[], position);
            Plan::start(&me, goal, REPLAN).map(|plan| plan.waypoints[0])
        };
        // Goal ahead (or level): the tile ahead; goal behind: the tile behind.
        assert_eq!(start((3, 4), (5, 2)), Some((2, 2)));
        assert_eq!(start((3, 4), (1, 2)), Some((1, 2)));
        assert_eq!(start((4, 3), (2, 5)), Some((2, 2)));
        assert_eq!(start((4, 3), (2, 1)), Some((2, 1)));
        // Both axes odd: each axis is rounded on its own.
        assert_eq!(start((3, 3), (5, 1)), Some((2, 1)));
        assert_eq!(start((3, 3), (1, 5)), Some((1, 2)));
    }

    #[test]
    fn a_full_hitbox_plans_from_the_tile_behind_on_a_seam() {
        // "1x1 Hitbox" skips the rounding.
        let floor = floor(8, 8);
        let mut me = mover(&floor, &[], (3, 4));
        me.full_hitbox = true;
        let plan = Plan::start(&me, (5, 2), REPLAN).expect("a path");
        assert_eq!(plan.waypoints.front(), Some(&(1, 2)));
    }

    #[test]
    fn a_seam_start_takes_the_short_way_round_a_looping_map() {
        // Tile 7 of 8 to the goal on tile 0: ahead across the seam.
        assert_eq!(seam_start(13, 0, 8, true), 7);
        assert_eq!(seam_start(13, 0, 8, false), 6);
        assert_eq!(seam_start(2, 7, 8, true), 1);
    }

    #[test]
    fn the_neighbour_entered_is_on_the_side_the_character_heads_to() {
        let floor = floor(6, 6);
        let mut me = mover(&floor, &[], (3, 4));
        me.heading = (1, 0);
        assert_eq!(me.entering(), (2, 2));
        me.heading = (-1, 0);
        assert_eq!(me.entering(), (1, 2));
        me.position = (4, 5);
        me.heading = (0, 1);
        assert_eq!(me.entering(), (2, 3));
        me.heading = (0, -1);
        assert_eq!(me.entering(), (2, 2));
    }

    #[test]
    fn a_half_step_in_progress_is_finished_first() {
        let floor = floor(6, 3);
        let mut plan = plan(REPLAN, (4, 1), &[(2, 1), (3, 1), (4, 1)]);
        let mut me = mover(&floor, &[], (3, 2));
        me.heading = (1, 0);
        assert_eq!(plan.follow(&me, false), Next::Step((2, 1)));
    }

    #[test]
    fn a_half_step_in_progress_is_dropped_when_the_footprint_is_held_and_replanning() {
        // Midway between tiles 1 and 2 with a character on tile 2: with
        // re-planning on the character does not push on into it.
        let floor = floor(6, 2);
        let held = [character(7, (2, 0))];
        let mut me = mover(&floor, &held, (3, 0));
        me.heading = (1, 0);
        let waypoints = [(2, 0), (3, 0), (4, 0), (5, 0)];
        let mut replanning = plan(REPLAN, (5, 0), &waypoints);
        assert_ne!(replanning.follow(&me, false), Next::Step((2, 0)));
        // Without it, the step in progress is finished.
        let mut blind = plan(0, (5, 0), &waypoints);
        assert_eq!(blind.follow(&me, false), Next::Step((2, 0)));
    }

    #[test]
    fn only_the_planning_tick_refuses_a_half_step_into_a_closed_tile() {
        let mut floor = floor(6, 2);
        floor.walls.push((2, 0));
        let mut me = mover(&floor, &[], (3, 0));
        me.heading = (1, 0);
        let waypoints = [(2, 0), (3, 0), (4, 0), (5, 0)];
        let mut planning = plan(REPLAN, (5, 0), &waypoints);
        assert_ne!(planning.follow(&me, true), Next::Step((2, 0)));
        let mut later = plan(REPLAN, (5, 0), &waypoints);
        assert_eq!(later.follow(&me, false), Next::Step((2, 0)));
    }

    #[test]
    fn a_blind_plan_walks_on_into_what_stands_on_it() {
        let floor = floor(6, 1);
        let held = [character(7, (2, 0))];
        let me = mover(&floor, &held, (2, 0));
        let mut plan = plan(0, (5, 0), &[(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]);
        assert_eq!(plan.follow(&me, false), Next::Step((2, 0)));
    }

    #[test]
    fn a_replanning_character_detours_round_what_stands_on_its_path() {
        let floor = floor(6, 3);
        let held = [character(7, (2, 1))];
        let me = mover(&floor, &held, (2, 2));
        let mut plan = plan(REPLAN, (5, 1), &[(2, 1), (3, 1), (4, 1), (5, 1)]);
        let Next::Step(tile) = plan.follow(&me, false) else {
            panic!("expected a step");
        };
        assert_ne!(tile, (2, 1), "not into the character");
        assert_eq!(tile.0, 1, "to the right of x = 1 only; got {tile:?}");
    }

    #[test]
    fn with_no_way_round_a_replanning_character_goes_on_along_its_plan() {
        let floor = floor(6, 1);
        let held = [character(7, (2, 0))];
        let me = mover(&floor, &held, (2, 0));
        let mut plan = plan(REPLAN, (5, 0), &[(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]);
        assert_eq!(plan.follow(&me, false), Next::Step((2, 0)));
    }

    #[test]
    fn the_look_ahead_waypoint_is_the_sixth_or_the_last() {
        assert_eq!(look_ahead(20, |_| true), 5);
        assert_eq!(look_ahead(3, |_| true), 2);
        assert_eq!(look_ahead(1, |_| true), 0);
    }

    #[test]
    fn a_blocked_look_ahead_waypoint_is_replaced_by_a_free_one_after_it() {
        assert_eq!(look_ahead(20, |index| index != 5), 6);
        assert_eq!(look_ahead(20, |index| !(5..=7).contains(&index)), 8);
        // Only up to index 9, and only within the plan.
        assert_eq!(look_ahead(20, |index| !(5..=9).contains(&index)), 4);
        assert_eq!(look_ahead(8, |index| !(5..=7).contains(&index)), 4);
    }

    #[test]
    fn with_nothing_free_after_it_the_nearest_free_waypoint_before_it_is_taken() {
        assert_eq!(look_ahead(20, |index| !(3..=9).contains(&index)), 2);
        assert_eq!(look_ahead(20, |_| false), 5);
    }

    #[test]
    fn standing_on_a_later_waypoint_forgets_the_ones_before_it() {
        let floor = floor(8, 1);
        let me = mover(&floor, &[], (12, 0));
        let mut plan = plan(
            REPLAN,
            (7, 0),
            &[(1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0)],
        );
        assert_eq!(plan.follow(&me, false), Next::Step((7, 0)));
        assert_eq!(plan.waypoints.front(), Some(&(7, 0)));
    }

    #[test]
    fn a_half_step_on_x_keeps_to_the_own_row_until_it_is_done() {
        let floor = floor(6, 4);
        let me = mover(&floor, &[], (3, 4));
        assert_eq!(me.aim((2, 3)), (2, 2), "x first");
        let mut tall = mover(&floor, &[], (3, 4));
        tall.full_hitbox = true;
        assert_eq!(tall.aim((2, 3)), (2, 3), "a 1x1 hitbox has no such rule");
        let on_y = mover(&floor, &[], (4, 5));
        assert_eq!(on_y.aim((3, 3)), (2, 3), "y first");
        let aligned = mover(&floor, &[], (4, 4));
        assert_eq!(aligned.aim((3, 3)), (3, 3));
    }

    #[test]
    fn a_spent_plan_steps_onto_a_goal_within_two_half_tiles() {
        let floor = floor(6, 3);
        let me = mover(&floor, &[], (7, 2));
        let mut plan = plan(REPLAN, (4, 1), &[]);
        assert_eq!(plan.follow(&me, false), Next::Arrive((4, 1)));
        let on_it = mover(&floor, &[], (8, 2));
        assert_eq!(
            super::Plan {
                waypoints: VecDeque::new(),
                ..plan
            }
            .follow(&on_it, false),
            Next::Arrive((4, 1))
        );
    }

    #[test]
    fn a_spent_plan_turns_toward_a_goal_out_of_reach() {
        let floor = floor(8, 8);
        let at = |position| mover(&floor, &[], position);
        let spent = |goal| plan(REPLAN, goal, &[]);
        assert_eq!(
            spent((6, 2)).follow(&at((2, 4)), false),
            Next::Turn(Direction::Right)
        );
        assert_eq!(
            spent((0, 2)).follow(&at((8, 4)), false),
            Next::Turn(Direction::Left)
        );
        assert_eq!(
            spent((3, 0)).follow(&at((6, 8)), false),
            Next::Turn(Direction::Up)
        );
        assert_eq!(
            spent((3, 6)).follow(&at((6, 4)), false),
            Next::Turn(Direction::Down)
        );
        // Equal distances turn along x; straight above or below, along y.
        assert_eq!(
            spent((5, 5)).follow(&at((2, 2)), false),
            Next::Turn(Direction::Right)
        );
        assert_eq!(
            spent((2, 0)).follow(&at((2, 6)), false),
            Next::Turn(Direction::Up)
        );
    }

    #[test]
    fn a_goal_across_the_seam_of_a_looping_map_is_near() {
        let floor = floor(6, 3);
        let mut me = mover(&floor, &[], (0, 2));
        me.loops = (true, false);
        let mut plan = plan(REPLAN, (5, 1), &[]);
        assert_eq!(plan.follow(&me, false), Next::Arrive((5, 1)));
    }
}
