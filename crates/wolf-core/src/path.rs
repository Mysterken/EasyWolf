//! Auto Move pathfinding for route commands: the first step of a shortest
//! path over fully passable tiles.

use std::collections::{HashMap, VecDeque};

use crate::collision::MapCollision;
use crate::direction::Direction;

/// Tiles searched before giving up, bounding the work on huge maps.
const MAX_SEARCHED_TILES: usize = 1 << 16;

/// The first step from `from` toward `to` along a shortest 4-directional
/// path whose tiles (after `from`) are all fully passable
/// ([`MapCollision::is_fully_passable`]). Events are ignored, as in the
/// editor's "Short/Simple (Ignores Events)" mode. `None` when already there
/// or when no path exists.
///
/// Neighbours are tried down, left, right, up, so ties go to that order.
/// Provisional: neither the search nor the tie order is confirmed in Game.exe.
pub fn auto_move_step(
    map: &MapCollision<'_>,
    from: (i32, i32),
    to: (i32, i32),
) -> Option<Direction> {
    if from == to || !map.is_fully_passable(to.0, to.1) {
        return None;
    }
    // Search backwards from the goal, so each tile's parent is its next step.
    let mut next: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    let mut queue = VecDeque::from([to]);
    next.insert(to, to);
    while let Some(tile) = queue.pop_front() {
        if next.len() > MAX_SEARCHED_TILES {
            return None;
        }
        for direction in Direction::CARDINAL {
            let (dx, dy) = direction.to_delta();
            let (Some(x), Some(y)) = (tile.0.checked_add(dx), tile.1.checked_add(dy)) else {
                continue;
            };
            if next.contains_key(&(x, y)) {
                continue;
            }
            if (x, y) == from {
                // The step from `from` goes to `tile`, opposite `direction`.
                return Some(direction.opposite());
            }
            if map.is_fully_passable(x, y) {
                next.insert((x, y), tile);
                queue.push_back((x, y));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{map, tileset};
    use pretty_assertions::assert_eq;
    use wolf_parsers::tileset::passability::{ALL_BLOCKED, DOWN_BLOCKED};

    const F: u32 = 1;
    const W: u32 = 2;
    /// Passable except through its bottom edge: not fully passable.
    const L: u32 = 3;

    fn step(cells: &[u32], width: u32, from: (i32, i32), to: (i32, i32)) -> Option<Direction> {
        let height = u32::try_from(cells.len()).unwrap() / width;
        let m = map(width, height, &[cells]);
        let t = tileset(&[(W, ALL_BLOCKED), (L, DOWN_BLOCKED)]);
        auto_move_step(&MapCollision::new(&m, &t), from, to)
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
        // A tile blocked on one edge is not fully passable: never on a path.
        #[rustfmt::skip]
        let ledge = [
            F, L, F,
            F, W, F,
            F, F, F,
        ];
        assert_eq!(step(&ledge, 3, (0, 0), (2, 0)), Some(Direction::Down));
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
        // The goal itself must be fully passable, and on the map.
        assert_eq!(step(&walled, 3, (2, 2), (1, 1)), None);
        assert_eq!(step(&walled, 3, (2, 2), (5, 5)), None);
    }
}
