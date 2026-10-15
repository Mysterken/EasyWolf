//! Player entity: grid movement, sub-tile interpolation, and the walking animation cycle.

use crate::collision::{CollisionWorld, Mover};
use crate::contact::{HalfPoint, STEP_UNITS, UNITS_PER_TILE};
use crate::direction::Direction;
use crate::input::InputSnapshot;

/// Ticks per tile step when walking (at 60 Hz: 7.5 tiles/s).
pub const DEFAULT_WALK_TICKS: u8 = 8;
/// Ticks per tile step when sprinting (at 60 Hz: 15 tiles/s).
pub const DEFAULT_SPRINT_TICKS: u8 = 4;

/// Sprite sheet column of the neutral standing pose.
const NEUTRAL_COLUMN: usize = 1;
/// Walking frames by sprite sheet column: neutral, left foot, neutral, right foot.
pub(crate) const ANIM_SEQUENCE: [u8; 4] = [1, 0, 1, 2];

/// The player character on the tile grid.
///
/// Movement is tile-locked: a step starts only from rest on a tile, runs for
/// `step_duration` ticks, and always completes. Holding a direction chains the
/// next step on the arrival tick, so continuous movement never pauses.
///
/// With [`Self::step_units`] set the character moves in Game.exe's units of
/// half a tile instead: it may stand half a tile right of or below
/// its tile ([`Self::half`]), steps by that many units, and asks
/// [`CollisionWorld::is_unit_step_open`] (Game.exe's).
#[derive(Debug, Clone, PartialEq, Eq)]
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
    pub facing: Direction,
    pub is_moving: bool,
    /// Ticks elapsed in the current step, `0..step_duration`.
    pub step_progress: u8,
    pub step_duration: u8,
    anim_index: usize,
    anim_tick: u8,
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
            facing: Direction::Down,
            is_moving: false,
            step_progress: 0,
            step_duration: DEFAULT_WALK_TICKS,
            anim_index: 0,
            anim_tick: 0,
        }
    }

    /// Sprite sheet column to draw (0: left foot, 1: neutral, 2: right foot).
    pub fn animation_column(&self) -> usize {
        if self.is_moving {
            usize::from(ANIM_SEQUENCE[self.anim_index % ANIM_SEQUENCE.len()])
        } else {
            NEUTRAL_COLUMN
        }
    }

    /// Pixel position for rendering, interpolated between tiles while moving.
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        let unit = tile_size / UNITS_PER_TILE as f32;
        let at = self.position();
        let (x, y) = (at.x as f32, at.y as f32);
        if !self.is_moving || self.step_duration == 0 {
            return (x * unit, y * unit);
        }
        let to = self.target_position();
        let t = f32::from(self.step_progress) / f32::from(self.step_duration);
        let px = x + (to.x - at.x) as f32 * t;
        let py = y + (to.y - at.y) as f32 * t;
        (px * unit, py * unit)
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
        let scaled = i32::from(duration) * units / STEP_UNITS;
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
        self.anim_index = 0;
        self.anim_tick = 0;
    }

    /// Advances the player by one 60 Hz tick: [`Self::advance_step`], then
    /// [`Self::walk`].
    pub fn tick<C: CollisionWorld>(&mut self, input: &InputSnapshot, collision: &C) {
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
        let mut bumped = None;
        if let Some(direction) = input.direction().filter(|_| !self.is_moving) {
            if !self.step_open(direction, collision) {
                bumped = Some(self.step_target(direction));
            }
            self.try_step(direction, input.run, collision);
        }
        if !self.is_moving {
            self.reset_animation();
        }
        bumped
    }

    /// Advances a step under way by one tick, with its walk animation.
    /// Returns true when the step arrived on its target this tick.
    pub fn advance_step(&mut self) -> bool {
        if !self.is_moving {
            return false;
        }
        self.step_progress = self.step_progress.saturating_add(1);
        self.advance_animation();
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

    /// Where a step toward `direction` leads, in half tiles.
    pub fn step_target(&self, direction: Direction) -> HalfPoint {
        self.position()
            .toward_units(direction, self.step_units.unwrap_or(STEP_UNITS))
    }

    /// Whether a step toward `direction` is open: the whole-tile test, or
    /// Game.exe's in half-tile units.
    fn step_open<C: CollisionWorld>(&self, direction: Direction, collision: &C) -> bool {
        match self.step_units {
            None => collision.is_passable(self.tile_x, self.tile_y, direction),
            Some(units) => {
                collision.is_unit_step_open(self.position(), direction, self.mover(units))
            }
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
        self.set_target(self.step_target(direction));
        self.is_moving = true;
        self.step_progress = 0;
        self.step_duration = match self.step_units {
            None => duration.max(1),
            Some(units) => Self::unit_duration(duration, units),
        };
        true
    }

    /// Restarts the walk cycle at its neutral pose, as on coming to rest.
    pub fn reset_animation(&mut self) {
        self.anim_index = 0;
        self.anim_tick = 0;
    }

    /// Two animation frames per step, so a full cycle spans two steps.
    fn advance_animation(&mut self) {
        self.anim_tick = self.anim_tick.saturating_add(1);
        if self.anim_tick >= (self.step_duration / 2).max(1) {
            self.anim_tick = 0;
            self.anim_index = (self.anim_index + 1) % ANIM_SEQUENCE.len();
        }
    }

    /// Faces `direction` and starts a step if the way is open; a blocked step
    /// turns the player in place. A blocked diagonal slides along whichever
    /// of its cardinal parts is open (vertical first), still facing the
    /// diagonal (Game.exe walks the diagonal sprite along the wall).
    fn try_step<C: CollisionWorld>(&mut self, direction: Direction, run: bool, collision: &C) {
        self.facing = direction;
        let slides = direction
            .components()
            .map(|(horizontal, vertical)| [vertical, horizontal]);
        let mut candidates = std::iter::once(direction).chain(slides.into_iter().flatten());
        let Some(step) = candidates.find(|&step| self.step_open(step, collision)) else {
            return;
        };
        self.set_target(self.step_target(step));
        self.is_moving = true;
        self.step_progress = 0;
        let duration = if run {
            DEFAULT_SPRINT_TICKS
        } else {
            DEFAULT_WALK_TICKS
        };
        self.step_duration = match self.step_units {
            None => duration,
            Some(units) => Self::unit_duration(duration, units),
        };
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

    const IDLE: InputSnapshot = InputSnapshot {
        up: false,
        down: false,
        left: false,
        right: false,
        action: false,
        cancel: false,
        run: false,
        sub: false,
    };

    fn ticks<C: CollisionWorld>(player: &mut Player, input: InputSnapshot, n: usize, world: &C) {
        for _ in 0..n {
            player.tick(&input, world);
        }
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
    fn sprint_halves_step_duration() {
        let world = open_grid();
        let mut player = Player::new(2, 2);
        let sprint = InputSnapshot {
            run: true,
            ..hold(Direction::Right)
        };
        player.tick(&sprint, &world);
        assert_eq!(player.step_duration, DEFAULT_SPRINT_TICKS);
        ticks(&mut player, IDLE, usize::from(DEFAULT_SPRINT_TICKS), &world);
        assert_eq!((player.tile_x, player.is_moving), (3, false));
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
        let columns: Vec<usize> = (0..20)
            .map(|_| {
                player.tick(&hold(Direction::Right), &world);
                player.animation_column()
            })
            .collect();
        // Each frame holds for half a step (4 ticks): 1 -> 0 -> 1 -> 2 -> 1.
        let expected: Vec<usize> = [1, 0, 1, 2, 1].into_iter().flat_map(|c| [c; 4]).collect();
        assert_eq!(columns, expected);

        // Releasing finishes the current step, then returns to neutral.
        ticks(&mut player, IDLE, 8, &world);
        assert!(!player.is_moving);
        assert_eq!(player.animation_column(), 1);

        // The next walk starts the cycle from the beginning.
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Right), 4, &world);
        assert_eq!(player.animation_column(), 0);
    }

    #[test]
    fn blocked_chain_resets_the_animation_cycle() {
        let world = Grid {
            walls: vec![(2, 0)],
            ..open_grid()
        };
        let mut player = Player::new(0, 0);
        // Step to x = 1; on the arrival tick the chained step hits the wall, with
        // the cycle at index 2. Without a reset the next walk would start mid-cycle.
        ticks(&mut player, hold(Direction::Right), 12, &world);
        assert_eq!((player.tile_x, player.is_moving), (1, false));
        player.tick(&hold(Direction::Down), &world);
        assert_eq!(player.animation_column(), 1);
        ticks(&mut player, hold(Direction::Down), 4, &world);
        assert_eq!(player.animation_column(), 0, "cycle restarted");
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
}
