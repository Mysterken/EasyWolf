//! The 2.24 Auto Move search: the first step of a shortest path over tile
//! edges the world lets a character cross.
//!
//! The engine no longer walks Auto Move with it: 3.733 plans with the one
//! shared search ([`crate::find_path`]) and follows the plan
//! ([`crate::character_path`]). Only the `explore_game` example still
//! steps with this one.

use std::collections::{HashMap, VecDeque};

use crate::collision::CollisionWorld;
use crate::direction::Direction;

/// Tiles searched before giving up, bounding the work on huge maps.
const MAX_SEARCHED_TILES: usize = 1 << 16;

/// The order the search tries a tile's neighbours in with four directions, so ties between equally short paths go to the first.
pub const AUTO_MOVE_DIRECTIONS_4: [Direction; 4] = [
    Direction::Up,
    Direction::Right,
    Direction::Down,
    Direction::Left,
];

/// The order with eight directions: clockwise from up.
pub const AUTO_MOVE_DIRECTIONS_8: [Direction; 8] = [
    Direction::Up,
    Direction::UpRight,
    Direction::Right,
    Direction::DownRight,
    Direction::Down,
    Direction::DownLeft,
    Direction::Left,
    Direction::UpLeft,
];

/// The first step from `from` toward `to` along a shortest path, over [`AUTO_MOVE_DIRECTIONS_8`] when `allow_diagonals`
/// and [`AUTO_MOVE_DIRECTIONS_4`] otherwise. Each step must leave its tile
/// and enter the next through the edges between them
/// ([`CollisionWorld::is_passable`], which refuses a diagonal past a blocked
/// corner), so a `world` that holds the solid characters routes around
/// them. `None` when already there or when no path exists.
///
/// The first path found in direction order wins ties.
pub fn auto_move_step<C: CollisionWorld>(
    world: &C,
    from: (i32, i32),
    to: (i32, i32),
    allow_diagonals: bool,
) -> Option<Direction> {
    let directions: &[Direction] = if allow_diagonals {
        &AUTO_MOVE_DIRECTIONS_8
    } else {
        &AUTO_MOVE_DIRECTIONS_4
    };
    if from == to || !world.on_map(to.0, to.1) {
        return None;
    }
    // The first step of the way to each tile reached.
    let mut first: HashMap<(i32, i32), Direction> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(tile) = queue.pop_front() {
        if first.len() > MAX_SEARCHED_TILES {
            return None;
        }
        for &direction in directions {
            let (dx, dy) = direction.to_delta();
            let (Some(x), Some(y)) = (tile.0.checked_add(dx), tile.1.checked_add(dy)) else {
                continue;
            };
            let next = (x, y);
            if next == from || first.contains_key(&next) || !world.on_map(x, y) {
                continue;
            }
            if !world.is_passable(tile.0, tile.1, direction) {
                continue;
            }
            // Every step, the one out of `from` included, was just checked.
            let step = if tile == from {
                direction
            } else {
                first[&tile]
            };
            if next == to {
                return Some(step);
            }
            first.insert(next, step);
            queue.push_back(next);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::{MapCollision, WithOccupants};
    use crate::test_support::{map, tileset};
    use pretty_assertions::assert_eq;
    use wolf_parsers::tileset::passability::{ALL_BLOCKED, DOWN_BLOCKED};

    const F: u32 = 1;
    const W: u32 = 2;
    /// Passable except through its bottom edge.
    const L: u32 = 3;

    fn step_with(
        cells: &[u32],
        width: u32,
        from: (i32, i32),
        to: (i32, i32),
        allow_diagonals: bool,
    ) -> Option<Direction> {
        let height = u32::try_from(cells.len()).unwrap() / width;
        let m = map(width, height, &[cells]);
        let t = tileset(&[(W, ALL_BLOCKED), (L, DOWN_BLOCKED)]);
        auto_move_step(&MapCollision::new(&m, &t), from, to, allow_diagonals)
    }

    fn step(cells: &[u32], width: u32, from: (i32, i32), to: (i32, i32)) -> Option<Direction> {
        step_with(cells, width, from, to, false)
    }

    #[test]
    fn walks_straight_when_open() {
        let open = [F; 25];
        assert_eq!(step(&open, 5, (0, 0), (4, 0)), Some(Direction::Right));
        assert_eq!(step(&open, 5, (2, 4), (2, 0)), Some(Direction::Up));
        assert_eq!(step(&open, 5, (2, 2), (2, 2)), None, "already there");
    }

    #[test]
    fn detours_around_walls_and_partial_tiles() {
        #[rustfmt::skip]
        let cells = [
            F, W, F,
            F, W, F,
            F, F, F,
        ];
        // From (0, 0) to (2, 0): down and around the wall.
        assert_eq!(step(&cells, 3, (0, 0), (2, 0)), Some(Direction::Down));
        assert_eq!(step(&cells, 3, (2, 2), (2, 0)), Some(Direction::Up));
        // A tile blocked on one edge can still be crossed through the others.
        #[rustfmt::skip]
        let ledge = [
            F, L, F,
            F, W, F,
            F, F, F,
        ];
        assert_eq!(step(&ledge, 3, (0, 0), (2, 0)), Some(Direction::Right));
    }

    #[test]
    fn ties_go_up_right_down_left() {
        let open = [F; 25];
        // Both Right-then-Down and Down-then-Right are shortest.
        assert_eq!(step(&open, 5, (0, 0), (2, 2)), Some(Direction::Right));
        assert_eq!(step(&open, 5, (4, 4), (2, 2)), Some(Direction::Up));
        assert_eq!(step(&open, 5, (0, 4), (2, 2)), Some(Direction::Up));
    }

    #[test]
    fn detours_around_solid_characters() {
        let open = [F; 9];
        let m = map(3, 3, &[&open]);
        let t = tileset(&[(W, ALL_BLOCKED), (L, DOWN_BLOCKED)]);
        let tiles = MapCollision::new(&m, &t);
        // Straight along the top row, until someone stands on it.
        assert_eq!(
            auto_move_step(&tiles, (0, 0), (2, 0), false),
            Some(Direction::Right)
        );
        let occupied = [(1, 0)];
        let world = WithOccupants {
            world: &tiles,
            occupied: &occupied,
        };
        assert_eq!(
            auto_move_step(&world, (0, 0), (2, 0), false),
            Some(Direction::Down)
        );
        // Boxed in by characters: no way, and no step into one.
        let boxed = [(1, 0), (0, 1)];
        let world = WithOccupants {
            world: &tiles,
            occupied: &boxed,
        };
        assert_eq!(auto_move_step(&world, (0, 0), (2, 2), false), None);
    }

    #[test]
    fn never_steps_through_a_shut_edge_of_the_start() {
        // `from` cannot be left downward, so the way round is the long one.
        #[rustfmt::skip]
        let cells = [
            L, F,
            F, F,
        ];
        assert_eq!(step(&cells, 2, (0, 0), (0, 1)), Some(Direction::Right));
    }

    #[test]
    fn unreachable_goals_have_no_step() {
        #[rustfmt::skip]
        let walled = [
            F, W, F,
            W, W, F,
            F, F, F,
        ];
        assert_eq!(step(&walled, 3, (0, 0), (2, 2)), None);
        // The goal itself must be enterable, and on the map.
        assert_eq!(step(&walled, 3, (2, 2), (1, 1)), None);
        assert_eq!(step(&walled, 3, (2, 2), (5, 5)), None);
    }

    #[test]
    fn diagonal_search_steps_diagonally_when_open() {
        let open = [F; 25];
        assert_eq!(
            step_with(&open, 5, (0, 0), (4, 4), true),
            Some(Direction::DownRight)
        );
        assert_eq!(
            step_with(&open, 5, (4, 4), (0, 0), true),
            Some(Direction::UpLeft)
        );
        assert_eq!(
            step_with(&open, 5, (0, 4), (4, 0), true),
            Some(Direction::UpRight)
        );
        // Straight lines stay straight, and the first shortest path in the
        // eight-direction order wins: Up before UpRight before Right.
        assert_eq!(
            step_with(&open, 5, (0, 0), (4, 0), true),
            Some(Direction::Right)
        );
        assert_eq!(
            step_with(&open, 5, (0, 2), (2, 0), true),
            Some(Direction::UpRight)
        );
    }

    #[test]
    fn diagonal_search_does_not_cut_a_blocked_corner() {
        // The wall at (1, 0) sits beside the diagonal (0, 0) -> (1, 1).
        #[rustfmt::skip]
        let cells = [
            F, W,
            F, F,
        ];
        assert_eq!(
            step_with(&cells, 2, (0, 0), (1, 1), true),
            Some(Direction::Down),
            "round the corner instead of through it"
        );
        // A solid character on a corner tile refuses it too.
        let open = [F; 4];
        let m = map(2, 2, &[&open]);
        let t = tileset(&[(W, ALL_BLOCKED)]);
        let tiles = MapCollision::new(&m, &t);
        let world = WithOccupants {
            world: &tiles,
            occupied: &[(1, 0)],
        };
        assert_eq!(
            auto_move_step(&world, (0, 0), (1, 1), true),
            Some(Direction::Down)
        );
    }

    #[test]
    fn four_directions_never_step_diagonally() {
        let open = [F; 25];
        assert_eq!(
            step_with(&open, 5, (0, 0), (4, 4), false),
            Some(Direction::Right)
        );
    }
}
