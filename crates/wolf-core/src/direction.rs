//! The 8 movement directions in WOLF RPG numpad notation.

/// Direction, valued by its numpad key (1 down-left, 2 down, 3 down-right,
/// 4 left, 6 right, 7 up-left, 8 up, 9 up-right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Direction {
    /// Numpad 1: down-left.
    DownLeft = 1,
    #[default]
    /// Numpad 2: down.
    Down = 2,
    /// Numpad 3: down-right.
    DownRight = 3,
    /// Numpad 4: left.
    Left = 4,
    /// Numpad 6: right.
    Right = 6,
    /// Numpad 7: up-left.
    UpLeft = 7,
    /// Numpad 8: up.
    Up = 8,
    /// Numpad 9: up-right.
    UpRight = 9,
}

impl Direction {
    /// The four cardinal directions.
    pub const CARDINAL: [Self; 4] = [Self::Down, Self::Left, Self::Right, Self::Up];
    /// The four diagonal directions.
    pub const DIAGONAL: [Self; 4] = [Self::DownLeft, Self::DownRight, Self::UpLeft, Self::UpRight];
    /// All eight directions, in numpad order.
    pub const ALL: [Self; 8] = [
        Self::DownLeft,
        Self::Down,
        Self::DownRight,
        Self::Left,
        Self::Right,
        Self::UpLeft,
        Self::Up,
        Self::UpRight,
    ];

    /// The direction of numpad key `key`, or `None` for `0`, `5` and values
    /// above `9`.
    pub const fn from_numpad(key: u8) -> Option<Self> {
        Some(match key {
            1 => Self::DownLeft,
            2 => Self::Down,
            3 => Self::DownRight,
            4 => Self::Left,
            6 => Self::Right,
            7 => Self::UpLeft,
            8 => Self::Up,
            9 => Self::UpRight,
            _ => return None,
        })
    }

    /// The direction of tile offset `(dx, dy)` (+x right, +y down), each
    /// component taken by sign; `None` for `(0, 0)`.
    pub const fn from_delta(dx: i32, dy: i32) -> Option<Self> {
        Some(match (dx.signum(), dy.signum()) {
            (-1, 1) => Self::DownLeft,
            (0, 1) => Self::Down,
            (1, 1) => Self::DownRight,
            (-1, 0) => Self::Left,
            (1, 0) => Self::Right,
            (-1, -1) => Self::UpLeft,
            (0, -1) => Self::Up,
            (1, -1) => Self::UpRight,
            _ => return None,
        })
    }

    /// Tile offset `(dx, dy)`, with +x right and +y down.
    pub const fn to_delta(self) -> (i32, i32) {
        match self {
            Self::DownLeft => (-1, 1),
            Self::Down => (0, 1),
            Self::DownRight => (1, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::UpLeft => (-1, -1),
            Self::Up => (0, -1),
            Self::UpRight => (1, -1),
        }
    }

    /// Returns the direction pointing the other way.
    pub const fn opposite(self) -> Self {
        match self {
            Self::DownLeft => Self::UpRight,
            Self::Down => Self::Up,
            Self::DownRight => Self::UpLeft,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::UpLeft => Self::DownRight,
            Self::Up => Self::Down,
            Self::UpRight => Self::DownLeft,
        }
    }

    /// Returns whether the direction is one of the four diagonals.
    pub const fn is_diagonal(self) -> bool {
        matches!(
            self,
            Self::DownLeft | Self::DownRight | Self::UpLeft | Self::UpRight
        )
    }

    /// The horizontal and vertical cardinal parts of a diagonal (`DownRight`
    /// is `(Right, Down)`); `None` for a cardinal direction.
    pub const fn components(self) -> Option<(Self, Self)> {
        match self {
            Self::DownLeft => Some((Self::Left, Self::Down)),
            Self::DownRight => Some((Self::Right, Self::Down)),
            Self::UpLeft => Some((Self::Left, Self::Up)),
            Self::UpRight => Some((Self::Right, Self::Up)),
            Self::Down | Self::Left | Self::Right | Self::Up => None,
        }
    }

    /// The facing a step toward `self` leaves a character that faces `current`.
    /// With diagonal sprites the step's own direction; with 4-direction
    /// sheets never a diagonal: the horizontal part when `current` is its
    /// opposite, else the vertical part. A cardinal step always faces itself.
    pub const fn resolve_step_facing(self, current: Self, diagonal_sprites: bool) -> Self {
        if diagonal_sprites {
            return self;
        }
        match self.components() {
            Some((horizontal, vertical)) => {
                if matches!(
                    (current, horizontal.opposite()),
                    (Self::Left, Self::Left) | (Self::Right, Self::Right)
                ) {
                    horizontal
                } else {
                    vertical
                }
            }
            None => self,
        }
    }

    /// Row of this facing in a character sprite sheet, within its half (see
    /// [`Self::sheet_facing`]): 0 down, 1 left, 2 right, 3 up in the cardinal
    /// half; 0 down-left, 1 down-right, 2 up-left, 3 up-right in the diagonal half.
    pub const fn sprite_row(self) -> usize {
        self.sheet_facing().1
    }

    /// `(diagonal, row)`: whether the facing is drawn from the diagonal (right)
    /// half of an 8-direction sheet, and its row there. The Sample Game's
    /// 6-column sheets hold down-left, down-right, up-left, up-right in their
    /// right half, top to bottom.
    pub const fn sheet_facing(self) -> (bool, usize) {
        match self {
            Self::Down => (false, 0),
            Self::Left => (false, 1),
            Self::Right => (false, 2),
            Self::Up => (false, 3),
            Self::DownLeft => (true, 0),
            Self::DownRight => (true, 1),
            Self::UpLeft => (true, 2),
            Self::UpRight => (true, 3),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn numpad_values() {
        let values: Vec<u8> = Direction::ALL.iter().map(|&d| d as u8).collect();
        assert_eq!(values, vec![1, 2, 3, 4, 6, 7, 8, 9]);
        assert_eq!(Direction::default(), Direction::Down);
        for d in Direction::ALL {
            assert_eq!(Direction::from_numpad(d as u8), Some(d));
        }
        for key in [0, 5, 10, u8::MAX] {
            assert_eq!(Direction::from_numpad(key), None, "{key}");
        }
    }

    #[test]
    fn deltas_round_trip() {
        for d in Direction::ALL {
            let (dx, dy) = d.to_delta();
            assert_eq!(Direction::from_delta(dx, dy), Some(d));
            assert_eq!(Direction::from_delta(dx * 5, dy * 3), Some(d), "by sign");
        }
        assert_eq!(Direction::from_delta(0, 0), None);
    }

    #[test]
    fn deltas() {
        assert_eq!(Direction::Down.to_delta(), (0, 1));
        assert_eq!(Direction::Left.to_delta(), (-1, 0));
        assert_eq!(Direction::Right.to_delta(), (1, 0));
        assert_eq!(Direction::Up.to_delta(), (0, -1));
        assert_eq!(Direction::DownLeft.to_delta(), (-1, 1));
        assert_eq!(Direction::DownRight.to_delta(), (1, 1));
        assert_eq!(Direction::UpLeft.to_delta(), (-1, -1));
        assert_eq!(Direction::UpRight.to_delta(), (1, -1));
    }

    #[test]
    fn diagonals_split_into_their_components() {
        for d in Direction::DIAGONAL {
            assert!(d.is_diagonal());
            let (h, v) = d.components().unwrap();
            let ((hx, hy), (vx, vy)) = (h.to_delta(), v.to_delta());
            assert_eq!((hx + vx, hy + vy), d.to_delta(), "{d:?}");
            assert_eq!((hy, vx), (0, 0), "{d:?}: horizontal then vertical");
        }
        for d in Direction::CARDINAL {
            assert!(!d.is_diagonal());
            assert_eq!(d.components(), None);
        }
    }

    #[test]
    fn opposites() {
        assert_eq!(Direction::Down.opposite(), Direction::Up);
        assert_eq!(Direction::Left.opposite(), Direction::Right);
        assert_eq!(Direction::Right.opposite(), Direction::Left);
        assert_eq!(Direction::Up.opposite(), Direction::Down);
        assert_eq!(Direction::DownLeft.opposite(), Direction::UpRight);
        assert_eq!(Direction::DownRight.opposite(), Direction::UpLeft);
        assert_eq!(Direction::UpLeft.opposite(), Direction::DownRight);
        assert_eq!(Direction::UpRight.opposite(), Direction::DownLeft);
        for d in Direction::ALL {
            assert_eq!(d.opposite().opposite(), d);
            let ((dx, dy), (ox, oy)) = (d.to_delta(), d.opposite().to_delta());
            assert_eq!((dx + ox, dy + oy), (0, 0));
        }
    }

    #[test]
    fn sprite_rows() {
        let rows: Vec<usize> = Direction::CARDINAL.iter().map(|d| d.sprite_row()).collect();
        assert_eq!(rows, vec![0, 1, 2, 3]);
        let facings: Vec<_> = Direction::DIAGONAL
            .iter()
            .map(|d| d.sheet_facing())
            .collect();
        assert_eq!(facings, vec![(true, 0), (true, 1), (true, 2), (true, 3)]);
        for d in Direction::CARDINAL {
            assert_eq!(d.sheet_facing(), (false, d.sprite_row()));
        }
    }
}
