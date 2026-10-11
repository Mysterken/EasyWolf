//! Cardinal directions in WOLF RPG numpad notation.

/// Cardinal direction, valued by its numpad key (2 = down, 4 = left, 6 = right, 8 = up).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Direction {
    #[default]
    Down = 2,
    Left = 4,
    Right = 6,
    Up = 8,
}

impl Direction {
    /// All four directions.
    pub const ALL: [Self; 4] = [Self::Down, Self::Left, Self::Right, Self::Up];

    /// Tile offset `(dx, dy)`, with +x right and +y down.
    pub const fn to_delta(self) -> (i32, i32) {
        match self {
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::Up => (0, -1),
        }
    }

    pub const fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Up => Self::Down,
        }
    }

    /// Row of this facing in a character sprite sheet (0: down, 1: left, 2: right, 3: up).
    pub const fn sprite_row(self) -> usize {
        match self {
            Self::Down => 0,
            Self::Left => 1,
            Self::Right => 2,
            Self::Up => 3,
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
        assert_eq!(values, vec![2, 4, 6, 8]);
        assert_eq!(Direction::default(), Direction::Down);
    }

    #[test]
    fn deltas() {
        assert_eq!(Direction::Down.to_delta(), (0, 1));
        assert_eq!(Direction::Left.to_delta(), (-1, 0));
        assert_eq!(Direction::Right.to_delta(), (1, 0));
        assert_eq!(Direction::Up.to_delta(), (0, -1));
    }

    #[test]
    fn opposites() {
        assert_eq!(Direction::Down.opposite(), Direction::Up);
        assert_eq!(Direction::Left.opposite(), Direction::Right);
        assert_eq!(Direction::Right.opposite(), Direction::Left);
        assert_eq!(Direction::Up.opposite(), Direction::Down);
        for d in Direction::ALL {
            assert_eq!(d.opposite().opposite(), d);
            let ((dx, dy), (ox, oy)) = (d.to_delta(), d.opposite().to_delta());
            assert_eq!((dx + ox, dy + oy), (0, 0));
        }
    }

    #[test]
    fn sprite_rows() {
        let rows: Vec<usize> = Direction::ALL.iter().map(|d| d.sprite_row()).collect();
        assert_eq!(rows, vec![0, 1, 2, 3]);
    }
}
