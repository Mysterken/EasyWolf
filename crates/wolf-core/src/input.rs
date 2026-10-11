//! Platform-agnostic input snapshot.
//!
//! Hosts (desktop, web, Android) translate their own events into an
//! [`InputSnapshot`] each tick; the core never sees platform input types.

use crate::direction::Direction;

/// Resolution order when perpendicular directions are held together.
const DIRECTION_PRIORITY: [Direction; 4] = [
    Direction::Down,
    Direction::Left,
    Direction::Right,
    Direction::Up,
];

/// Held state of every logical button for a single game tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputSnapshot {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// Confirm / interact.
    pub action: bool,
    /// Cancel / menu.
    pub cancel: bool,
    /// Sprint.
    pub run: bool,
}

impl InputSnapshot {
    pub fn is_held(&self, direction: Direction) -> bool {
        match direction {
            Direction::Down => self.down,
            Direction::Left => self.left,
            Direction::Right => self.right,
            Direction::Up => self.up,
        }
    }

    /// The single direction to move in, or `None` when idle.
    ///
    /// Opposing directions held together cancel out; among the rest,
    /// Down > Left > Right > Up.
    pub fn direction(&self) -> Option<Direction> {
        DIRECTION_PRIORITY
            .into_iter()
            .find(|&d| self.is_held(d) && !self.is_held(d.opposite()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn held(directions: &[Direction]) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        for d in directions {
            match d {
                Direction::Down => input.down = true,
                Direction::Left => input.left = true,
                Direction::Right => input.right = true,
                Direction::Up => input.up = true,
            }
        }
        input
    }

    #[test]
    fn idle_is_none() {
        assert_eq!(InputSnapshot::default().direction(), None);
        // Non-directional buttons do not move.
        let buttons = InputSnapshot {
            action: true,
            cancel: true,
            run: true,
            ..InputSnapshot::default()
        };
        assert_eq!(buttons.direction(), None);
    }

    #[test]
    fn single_directions() {
        for d in Direction::ALL {
            assert_eq!(held(&[d]).direction(), Some(d));
        }
    }

    #[test]
    fn opposing_directions_cancel() {
        use Direction::*;
        assert_eq!(held(&[Up, Down]).direction(), None);
        assert_eq!(held(&[Left, Right]).direction(), None);
        assert_eq!(held(&[Up, Down, Left, Right]).direction(), None);
        // A cancelled axis leaves the other one in charge.
        assert_eq!(held(&[Up, Down, Right]).direction(), Some(Right));
        assert_eq!(held(&[Left, Right, Up]).direction(), Some(Up));
    }

    #[test]
    fn perpendicular_priority() {
        use Direction::*;
        assert_eq!(held(&[Down, Left]).direction(), Some(Down));
        assert_eq!(held(&[Down, Right]).direction(), Some(Down));
        assert_eq!(held(&[Left, Up]).direction(), Some(Left));
        assert_eq!(held(&[Right, Up]).direction(), Some(Right));
    }
}
