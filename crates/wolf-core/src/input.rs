//! Platform-agnostic input snapshot.
//!
//! Hosts (desktop, web, Android) translate their own events into an
//! [`InputSnapshot`] each tick; the core never sees platform input types.

use std::cmp::Ordering;

use crate::direction::Direction;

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
    /// The Sub key (key code 12 of command 123).
    pub sub: bool,
}

impl InputSnapshot {
    /// Nothing held.
    pub const NONE: Self = Self {
        up: false,
        down: false,
        left: false,
        right: false,
        action: false,
        cancel: false,
        run: false,
        sub: false,
    };

    /// The buttons held in `self` that were not held in `before`.
    pub fn pressed_since(&self, before: &Self) -> Self {
        let pressed = |now: bool, was: bool| now && !was;
        Self {
            up: pressed(self.up, before.up),
            down: pressed(self.down, before.down),
            left: pressed(self.left, before.left),
            right: pressed(self.right, before.right),
            action: pressed(self.action, before.action),
            cancel: pressed(self.cancel, before.cancel),
            run: pressed(self.run, before.run),
            sub: pressed(self.sub, before.sub),
        }
    }

    /// True if `direction`'s key is held; for a diagonal, both of its
    /// cardinal keys.
    pub fn is_held(&self, direction: Direction) -> bool {
        let key = |delta: i32, negative: bool, positive: bool| match delta.cmp(&0) {
            Ordering::Less => negative,
            Ordering::Equal => true,
            Ordering::Greater => positive,
        };
        let (dx, dy) = direction.to_delta();
        key(dx, self.left, self.right) && key(dy, self.up, self.down)
    }

    /// The direction to move in, or `None` when idle.
    ///
    /// Each axis nets out on its own (left + right, or up + down, cancel), and
    /// the remaining horizontal and vertical parts combine: a perpendicular
    /// pair gives a diagonal.
    pub fn direction(&self) -> Option<Direction> {
        let axis = |negative: bool, positive: bool| i32::from(positive) - i32::from(negative);
        Direction::from_delta(axis(self.left, self.right), axis(self.up, self.down))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn held(directions: &[Direction]) -> InputSnapshot {
        let mut input = InputSnapshot::default();
        for d in directions {
            let (dx, dy) = d.to_delta();
            input.left |= dx < 0;
            input.right |= dx > 0;
            input.up |= dy < 0;
            input.down |= dy > 0;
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
        // Every direction, diagonals included, reads back from its own keys.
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
        assert_eq!(held(&[UpLeft, DownLeft]).direction(), Some(Left));
    }

    #[test]
    fn perpendicular_keys_move_diagonally() {
        use Direction::*;
        assert_eq!(held(&[Down, Left]).direction(), Some(DownLeft));
        assert_eq!(held(&[Down, Right]).direction(), Some(DownRight));
        assert_eq!(held(&[Left, Up]).direction(), Some(UpLeft));
        assert_eq!(held(&[Right, Up]).direction(), Some(UpRight));
    }

    #[test]
    fn diagonals_are_held_through_both_keys() {
        use Direction::*;
        let input = held(&[Down, Right]);
        assert!(input.is_held(DownRight) && input.is_held(Down) && input.is_held(Right));
        assert!(!input.is_held(DownLeft) && !input.is_held(UpRight) && !input.is_held(Up));
        assert!(!held(&[Down]).is_held(DownRight));
    }
}
