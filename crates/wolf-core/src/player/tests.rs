//! Unit tests of the `player` module.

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

const IDLE: InputSnapshot = InputSnapshot::NONE;

fn ticks<C: CollisionWorld>(player: &mut Player, input: InputSnapshot, n: usize, world: &C) {
    for _ in 0..n {
        player.tick(&input, world);
    }
}

#[test]
fn steps_advance_by_the_frame_step() {
    // The progress grows by `speed × frame step`.
    const FLOOR: u32 = 1;
    let ground = [FLOOR; 16];
    let m = map(4, 4, &[&ground, &[0; 16], &[u32::MAX; 16]]);
    let t = tileset(&[(2, ALL_BLOCKED)]);
    let world = MapCollision::new(&m, &t);
    let mut player = Player::new(1, 1);
    assert!(player.begin_step(Direction::Right, 8, &world));
    assert!(!player.advance_step_by(2));
    assert_eq!(player.step_progress, 2);
    assert!(!player.advance_step_by(2) && !player.advance_step_by(2));
    assert!(player.advance_step_by(2), "four ticks instead of eight");
    assert_eq!((player.tile_x, player.is_moving), (2, false));
    // A step of 0 acts as 1.
    assert!(player.begin_step(Direction::Right, 8, &world));
    assert!(!player.advance_step_by(0));
    assert_eq!(player.step_progress, 1);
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
fn run_input_does_not_speed_up_steps() {
    let world = open_grid();
    let mut player = Player::new(2, 2);
    let run = InputSnapshot {
        run: true,
        ..hold(Direction::Right)
    };
    player.tick(&run, &world);
    assert_eq!(player.step_duration, DEFAULT_WALK_TICKS);
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!((player.tile_x, player.is_moving), (3, false));
}

/// Holds `Right` until the hero has arrived on tile 1 and chained the step to tile 2.
fn hero_with_a_chained_step(world: &Grid) -> Player {
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    ticks(&mut player, hold(Direction::Right), 9, world);
    assert_eq!((player.tile_x, player.target_x), (1, 2));
    assert!(player.is_unstarted_chained_step());
    player
}

#[test]
fn a_step_chained_on_the_arrival_tick_is_taken_back_by_a_released_key() {
    let world = open_grid();
    let mut player = hero_with_a_chained_step(&world);
    let history = player.step_history.clone();
    let follower_before = player.followers[0].clone();
    assert!(player.followers[0].is_moving, "led after the hero");

    // The key is let go on the tick after the arrival: the step never begins.
    player.tick(&IDLE, &world);
    assert!(!player.is_moving);
    assert!(!player.is_unstarted_chained_step());
    assert_eq!(player.position(), HalfPoint::of_tile(1, 0));
    assert_eq!(player.target_position(), HalfPoint::of_tile(1, 0));
    assert_eq!(player.step_progress, 0);
    assert_eq!((player.cycle_index, player.accumulator), (0, 0.0));
    assert_eq!(player.animation_column(), NEUTRAL_COLUMN);
    // The step's origin leaves the history the followers trail along.
    assert_eq!(player.step_history.len(), history.len() - 1);
    assert_eq!(player.step_history[0], HalfPoint::of_tile(0, 0));
    // A follower that was sent after it stays where it stood.
    assert!(!player.followers[0].is_moving);
    assert_eq!(player.followers[0].position(), follower_before.position());
    // And the hero stays put.
    ticks(&mut player, IDLE, 20, &world);
    assert_eq!(player.position(), HalfPoint::of_tile(1, 0));
}

#[test]
fn a_taken_back_step_gives_the_history_its_oldest_position_back() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    // Seven steps fill the history (five followers) and push the oldest out.
    ticks(&mut player, hold(Direction::Right), 7 * 8 + 1, &world);
    assert!(player.is_unstarted_chained_step());
    let full = player.step_history.clone();
    assert_eq!(full.len(), FOLLOWER_COUNT);
    player.tick(&IDLE, &world);
    assert!(!player.is_moving);
    assert_eq!(player.step_history.len(), FOLLOWER_COUNT);
    // The step before the cancelled one is the newest again, and nothing is lost behind it.
    assert_eq!(player.step_history[0], full[1]);
    assert_eq!(player.step_history[1..FOLLOWER_COUNT - 1], full[2..]);
    let oldest = full[FOLLOWER_COUNT - 1];
    assert_eq!(
        player.step_history[FOLLOWER_COUNT - 1],
        HalfPoint {
            x: oldest.x - STEP_UNITS,
            ..oldest
        },
        "the position the cancelled step had pushed out is back"
    );
    // A new step from the rest leads the followers as it would have.
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(player.step_history.len(), FOLLOWER_COUNT);
    assert_eq!(player.step_history[0], player.position());
}

#[test]
fn a_step_started_from_standstill_is_never_taken_back() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    // A tap of one tick: the step starts at rest, the key is up on the next tick.
    player.tick(&hold(Direction::Right), &world);
    assert!(player.is_moving);
    assert!(
        !player.is_unstarted_chained_step(),
        "not chained from standstill"
    );
    ticks(&mut player, IDLE, 7, &world);
    assert_eq!(player.position(), HalfPoint::of_tile(0, 0));
    player.tick(&IDLE, &world);
    assert_eq!(
        player.position(),
        HalfPoint::of_tile(1, 0),
        "the whole step"
    );
    assert!(!player.is_moving);
}

#[test]
fn a_step_that_has_run_a_tick_is_not_taken_back() {
    let world = open_grid();
    let mut player = hero_with_a_chained_step(&world);
    // Held on: the chained step runs, and it is no longer an unstarted one.
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(player.step_progress, 1);
    assert!(!player.is_unstarted_chained_step());
    assert!(!player.begin_tick(false), "a step under way is finished");
    ticks(&mut player, IDLE, 8, &world);
    assert_eq!(player.position(), HalfPoint::of_tile(2, 0));
}

#[test]
fn a_held_key_keeps_the_chain_and_a_step_after_a_rest_is_not_chained() {
    let world = open_grid();
    let mut player = hero_with_a_chained_step(&world);
    assert!(
        !player.begin_tick(true),
        "something steers: nothing is taken back"
    );
    assert!(player.is_unstarted_chained_step());
    // Arrived with nothing held, then a key: the new step starts from standstill.
    let mut player = Player::new(0, 0);
    ticks(&mut player, hold(Direction::Right), 8, &world);
    ticks(&mut player, IDLE, 1, &world);
    assert!(!player.is_moving);
    player.tick(&hold(Direction::Right), &world);
    assert!(player.is_moving && !player.is_unstarted_chained_step());
    // A blocked step on the arrival tick leaves nothing stale for the next one.
    let walled = Grid {
        walls: vec![(2, 0)],
        ..open_grid()
    };
    let mut player = Player::new(0, 0);
    ticks(&mut player, hold(Direction::Right), 9, &walled);
    assert!(!player.is_moving, "blocked by the wall at (2, 0)");
    player.tick(&IDLE, &walled);
    player.tick(&hold(Direction::Down), &walled);
    assert!(player.is_moving && !player.is_unstarted_chained_step());
}

#[test]
fn route_and_warp_steps_are_never_chained() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    assert!(player.begin_step_to(HalfPoint::of_tile(1, 0), 4));
    assert!(!player.is_unstarted_chained_step());
    let mut player = hero_with_a_chained_step(&world);
    player.warp(5, 5);
    assert!(!player.is_unstarted_chained_step());
    assert!(!player.begin_tick(false));
    assert_eq!(player.position(), HalfPoint::of_tile(5, 5));
}

#[test]
fn half_tile_steps_round_their_ticks_up() {
    // (whole-tile ticks, ticks of a half tile): even counts halve exactly, odd ones take
    // the tick the half leaves over.
    for (whole, half) in [(8u8, 4u8), (4, 2), (2, 1), (6, 3), (5, 3), (3, 2), (1, 1)] {
        assert_eq!(Player::unit_duration(whole, 1), half, "{whole}");
        assert_eq!(Player::unit_duration(whole, 2), whole, "{whole} whole");
        let mut player = Player::new(1, 1);
        player.step_units = Some(1);
        assert!(player.begin_step_to(HalfPoint { x: 3, y: 2 }, whole));
        assert_eq!(player.step_duration, half, "{whole} by a route");
    }
    // A 40 pixel tile at move speed 4 takes 5 ticks; the keyboard's half tile takes 3.
    let world = open_grid();
    let mut player = Player::new(1, 1);
    player.step_units = Some(1);
    player.tile_size = 40;
    player.step_duration = 0;
    let ticks_of_a_tile = player.step_ticks();
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(
        player.step_duration,
        Player::unit_duration(ticks_of_a_tile, 1)
    );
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
    assert_eq!(player.animation_frequency, 2);
    let columns: Vec<usize> = (0..43)
        .map(|_| {
            player.tick(&hold(Direction::Right), &world);
            player.animation_column()
        })
        .collect();
    // The count passes the threshold of 10 on the 11th frame step, so
    // each pattern lasts 11 ticks: 1 -> 2 -> 1 -> 0.
    let expected: Vec<usize> = [(1, 11), (2, 11), (1, 11), (0, 10)]
        .into_iter()
        .flat_map(|(column, ticks)| vec![column; ticks])
        .collect();
    assert_eq!(columns, expected);

    // Releasing finishes the current step, then returns to neutral.
    ticks(&mut player, IDLE, 8, &world);
    assert!(!player.is_moving);
    assert_eq!(player.animation_column(), 1);

    // The next walk starts the cycle from the beginning, with the right foot.
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(player.animation_column(), 1);
    ticks(&mut player, hold(Direction::Right), 10, &world);
    assert_eq!(player.animation_column(), 1);
    ticks(&mut player, hold(Direction::Right), 1, &world);
    assert_eq!(player.animation_column(), 2);
}

#[test]
fn a_blocked_chain_keeps_the_animation_cycle_while_a_direction_is_held() {
    let world = Grid {
        walls: vec![(2, 0)],
        ..open_grid()
    };
    let mut player = Player::new(0, 0);
    // Step to x = 1; on the arrival tick the chained step hits the wall,
    // with the count at 8. Holding a direction never restarts the cycle,
    // so the next walk changes pattern on its fourth tick, not its twelfth.
    ticks(&mut player, hold(Direction::Right), 12, &world);
    assert_eq!((player.tile_x, player.is_moving), (1, false));
    player.tick(&hold(Direction::Down), &world);
    assert_eq!(player.animation_column(), 1);
    ticks(&mut player, hold(Direction::Down), 2, &world);
    assert_eq!(player.animation_column(), 1, "no change yet");
    ticks(&mut player, hold(Direction::Down), 1, &world);
    assert_eq!(player.animation_column(), 2, "cycle kept: right foot");
}

#[test]
fn releasing_every_direction_restarts_the_animation_cycle() {
    let world = Grid {
        walls: vec![(2, 0)],
        ..open_grid()
    };
    let mut player = Player::new(0, 0);
    ticks(&mut player, hold(Direction::Right), 12, &world);
    assert_eq!((player.tile_x, player.is_moving), (1, false));
    // Nothing held and at rest: back to neutral.
    player.tick(&IDLE, &world);
    player.tick(&hold(Direction::Down), &world);
    assert_eq!(player.animation_column(), 1);
    ticks(&mut player, hold(Direction::Down), 10, &world);
    assert_eq!(player.animation_column(), 1, "no early change");
    ticks(&mut player, hold(Direction::Down), 1, &world);
    assert_eq!(player.animation_column(), 2, "cycle restarted: right foot");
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
fn half_tile_diagonals_slide_only_along_an_open_axis() {
    // The same wall corner in half-tile units: a diagonal past it is
    // refused whole, and the player slides along the cardinal part that
    // is open by itself.
    const FLOOR: u32 = 1;
    const WALL: u32 = 2;
    #[rustfmt::skip]
    let ground = [
        FLOOR, WALL, FLOOR,
        FLOOR, FLOOR, FLOOR,
    ];
    // One layer: a padding raw `-1` would read as an open slot-31 tile above
    // the wall (half-tile reads take the topmost defined layer).
    let m = map(3, 2, &[&ground]);
    let t = tileset(&[(WALL, ALL_BLOCKED)]);
    let world = MapCollision::new(&m, &t);
    for units in [1, 2] {
        let mut player = Player::new(0, 0);
        player.step_units = Some(units);
        player.tick(&hold(Direction::DownRight), &world);
        assert_eq!(
            player.target_position(),
            HalfPoint { x: 0, y: units },
            "down-right slides down, {units} unit(s)"
        );
        assert_eq!(player.facing, Direction::DownRight);
    }
    let mut player = Player::new(1, 1);
    player.step_units = Some(2);
    player.tick(&hold(Direction::UpLeft), &world);
    assert_eq!(
        player.target_position(),
        HalfPoint { x: 0, y: 2 },
        "up-left slides left, never through the wall's tile"
    );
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

/// Half tiles in a 20 x 20 square with blocked half cells: a step is
/// open when the half cell it enters is.
struct HalfGrid {
    walls: Vec<(i32, i32)>,
}

impl CollisionWorld for HalfGrid {
    fn is_passable(&self, _: i32, _: i32, _: Direction) -> bool {
        true
    }

    fn can_land(&self, _: i32, _: i32) -> bool {
        true
    }

    fn is_unit_step_open(&self, from: HalfPoint, direction: Direction, _: Mover) -> bool {
        let to = from.toward_units(direction, 1);
        (0..20).contains(&to.x) && (0..20).contains(&to.y) && !self.walls.contains(&(to.x, to.y))
    }
}

/// The position in half tiles and the pixel offsets.
fn spot(player: &Player) -> (HalfPoint, (i32, i32)) {
    (player.position(), player.pixel)
}

fn half(x: i32, y: i32) -> HalfPoint {
    HalfPoint { x, y }
}

#[test]
fn pixel_movement_crosses_half_tiles() {
    // Tiles of 16 pixels: half tiles of 8.
    let world = HalfGrid { walls: Vec::new() };
    let mut player = Player::new(2, 2);
    player.pixel_move(5, 0, 16, &world);
    assert_eq!(spot(&player), (half(4, 4), (5, 0)));
    assert_eq!(player.render_position(16.0), (37.0, 32.0));
    // 5 + 5 crosses into the next half tile with 2 pixels left over.
    player.pixel_move(5, 3, 16, &world);
    assert_eq!(spot(&player), (half(5, 4), (2, 3)));
    // Left past the half tile: one half tile back, 8 - 3 + 2 pixels.
    player.pixel_move(-5, -6, 16, &world);
    assert_eq!(spot(&player), (half(4, 3), (5, 5)));
    // Whole half tiles leave the pixels as they were.
    player.pixel_move(16, 0, 16, &world);
    assert_eq!(spot(&player), (half(6, 3), (5, 5)));
    assert_eq!((player.tile_x, player.tile_y, player.half), (3, 1, (0, 1)));
}

#[test]
fn blocked_pixel_movement_snaps_back_or_stops_at_the_half_tile() {
    let world = HalfGrid {
        walls: vec![(5, 4), (3, 4)],
    };
    // Right into a wall: the pixels on that axis are dropped.
    let mut player = Player::new(2, 2);
    player.pixel = (3, 0);
    player.pixel_move(2, 0, 16, &world);
    assert_eq!(spot(&player), (half(4, 4), (0, 0)));
    // Left into a wall: at most back to the half tile.
    player.pixel = (5, 0);
    player.pixel_move(-7, 0, 16, &world);
    assert_eq!(spot(&player), (half(4, 4), (0, 0)));
    player.pixel = (5, 0);
    player.pixel_move(-2, 0, 16, &world);
    assert_eq!(spot(&player), (half(4, 4), (3, 0)));
    // Standing some pixels into the next row, moving right also needs
    // the step down from the half tile entered: (5, 4) -> (5, 5).
    let world = HalfGrid {
        walls: vec![(5, 5)],
    };
    let mut player = Player::new(2, 2);
    player.pixel = (0, 2);
    player.pixel_move(3, 0, 16, &world);
    assert_eq!(
        spot(&player),
        (half(4, 4), (0, 2)),
        "blocked by the side test"
    );
    player.pixel = (0, 0);
    player.pixel_move(3, 0, 16, &world);
    assert_eq!(
        spot(&player),
        (half(4, 4), (3, 0)),
        "no pixels below: no side test"
    );
}

#[test]
fn walking_pose_animates_at_rest() {
    let mut player = Player::new(2, 2);
    player.walking_pose = true;
    let columns: Vec<usize> = (0..44)
        .map(|_| {
            player.tick_walking_pose();
            player.reset_animation();
            player.animation_column()
        })
        .collect();
    assert!(columns.contains(&0) && columns.contains(&2), "{columns:?}");
    player.walking_pose = false;
    player.reset_animation();
    assert_eq!(player.animation_column(), 1);
}

/// The tiles of the five followers.
fn follower_tiles(player: &Player) -> Vec<(i32, i32)> {
    player
        .followers
        .iter()
        .map(|f| (f.tile_x, f.tile_y))
        .collect()
}

#[test]
fn followers_start_stacked_on_the_player() {
    let player = Player::new(3, 4);
    assert_eq!(
        player.followers.iter().map(|f| f.slot).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert_eq!(follower_tiles(&player), vec![(3, 4); 5]);
    assert!(player.followers.iter().all(|f| !f.is_moving));
}

#[test]
fn followers_trail_the_player_over_three_steps() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    let steps = |player: &mut Player| {
        player.tick(&hold(Direction::Right), &world);
        ticks(player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    };

    // The first step: the first follower is told to stand where the hero
    // stood, which is where it already is, so the stack stays at rest.
    player.tick(&hold(Direction::Right), &world);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!(player.tile_x, 1);
    assert_eq!(follower_tiles(&player), vec![(0, 0); 5]);

    // The second: the first follower steps to the hero's old tile, the
    // others to where their predecessor stood, so they stay.
    player.tick(&hold(Direction::Right), &world);
    assert!(player.followers[0].is_moving);
    assert_eq!(player.followers[0].facing, Direction::Right);
    assert!(player.followers[1..].iter().all(|f| !f.is_moving));
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!(player.tile_x, 2);
    assert_eq!(
        follower_tiles(&player),
        vec![(1, 0), (0, 0), (0, 0), (0, 0), (0, 0)]
    );

    // The third: the second follower sets off too.
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(
        player
            .followers
            .iter()
            .map(|f| f.is_moving)
            .collect::<Vec<_>>(),
        [true, true, false, false, false]
    );
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!(
        follower_tiles(&player),
        vec![(2, 0), (1, 0), (0, 0), (0, 0), (0, 0)]
    );

    // Three more: the whole party is strung out behind the hero.
    for _ in 0..3 {
        steps(&mut player);
    }
    assert_eq!(player.tile_x, 6);
    assert_eq!(
        follower_tiles(&player),
        vec![(5, 0), (4, 0), (3, 0), (2, 0), (1, 0)]
    );
}

#[test]
fn followers_stay_put_while_following_is_off() {
    // Command 270 "Following OFF".
    let world = open_grid();
    let mut player = Player::new(2, 0);
    player.following = false;
    for _ in 0..3 {
        player.tick(&hold(Direction::Right), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    assert_eq!(player.tile_x, 5);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    assert_eq!(follower_tiles(&player), vec![(2, 0); 5]);
    player.following = true;
    player.tick(&hold(Direction::Right), &world);
    assert!(player.followers[0].is_moving, "trailing resumes");
}

#[test]
fn placed_followers_resume_the_trail_from_where_they_stand() {
    // A load puts the party where the save left it: the hero at half tile 12 and the
    // followers behind it as a walk of half-tile steps strings them.
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(4);
    player.step_units = Some(1);
    player.warp_to(HalfPoint { x: 12, y: 0 });
    let places: Vec<_> = [8, 4, 0, 0, 0]
        .into_iter()
        .map(|x| (HalfPoint { x, y: 0 }, Some(Direction::Right)))
        .collect();
    player.place_followers(&places);
    assert_eq!(follower_units(&player), [8, 4, 0, 0, 0]);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    assert!(
        player
            .followers
            .iter()
            .all(|f| f.facing == Direction::Right)
    );

    // The next steps lead each follower as if the party had walked here.
    player.tick(&hold(Direction::Right), &world);
    while player.is_moving {
        player.advance_step();
    }
    assert_eq!(player.position().x, 13);
    assert_eq!(follower_units(&player), [9, 5, 1, 0, 0]);
}

#[test]
fn placed_followers_in_whole_tiles_step_onto_their_predecessor() {
    let world = open_grid();
    let mut player = Player::new(4, 0);
    player.set_follower_spacing(1);
    let places: Vec<_> = [(3, 0), (2, 0), (2, 0), (1, 0), (1, 0)]
        .into_iter()
        .map(|(x, y)| (HalfPoint::of_tile(x, y), None))
        .collect();
    player.place_followers(&places);
    assert_eq!(
        follower_tiles(&player),
        vec![(3, 0), (2, 0), (2, 0), (1, 0), (1, 0)]
    );
    player.tick(&hold(Direction::Right), &world);
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!(player.tile_x, 5);
    assert_eq!(
        follower_tiles(&player),
        vec![(4, 0), (3, 0), (2, 0), (2, 0), (1, 0)]
    );
}

#[test]
fn synchro_followers_step_with_the_hero_in_its_direction() {
    // Command 270 "Party Synchro ON": the same step
    // at the same time, keeping the offsets between the characters.
    let world = open_grid();
    let mut player = Player::new(2, 2);
    player.followers[1].warp(1, 2, Direction::Down);
    player.synchro = true;
    player.tick(&hold(Direction::Right), &world);
    assert!(player.followers.iter().all(|f| f.is_moving));
    assert!(
        player
            .followers
            .iter()
            .all(|f| f.facing == Direction::Right)
    );
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    assert_eq!(
        follower_tiles(&player),
        vec![(3, 2), (2, 2), (3, 2), (3, 2), (3, 2)]
    );
}

#[test]
fn a_follower_under_a_route_is_not_led_by_the_hero() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    for _ in 0..2 {
        player.tick(&hold(Direction::Right), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    player.followers[0].routed = true;
    player.tick(&hold(Direction::Right), &world);
    assert!(!player.followers[0].is_moving, "the route moves it");
    assert!(player.followers[1].is_moving);
    // A routed follower's step is advanced by its route, not the hero.
    player.followers[0].start_step(HalfPoint::of_tile(5, 5), 8);
    player.advance_step_by(1);
    assert_eq!(player.followers[0].step_progress, 0);
}

/// The half-tile `x` of each follower.
fn follower_units(player: &Player) -> Vec<i32> {
    player.followers.iter().map(|f| f.position().x).collect()
}

/// Walks `steps` half-tile steps right with system variable 37 set to `sys_var_37`.
fn half_tile_party(sys_var_37: Option<i32>, steps: usize) -> Player {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.step_units = Some(1);
    if let Some(value) = sys_var_37 {
        player.set_follower_spacing(value);
    }
    for _ in 0..steps {
        player.tick(&hold(Direction::Right), &world);
        while player.is_moving {
            player.advance_step();
        }
    }
    player
}

#[test]
fn followers_keep_one_tile_behind_in_half_tile_steps_by_default() {
    // System variable 37 is 2 at boot: two half-tile steps, one tile, between members.
    let player = half_tile_party(None, 2);
    assert_eq!(player.position().x, 2);
    assert_eq!(follower_units(&player), [0; 5]);

    let player = half_tile_party(None, 3);
    assert_eq!(follower_units(&player), [1, 0, 0, 0, 0]);

    let player = half_tile_party(None, 18);
    assert_eq!(player.position().x, 18);
    assert_eq!(follower_units(&player), [16, 14, 12, 10, 8]);
}

#[test]
fn followers_follow_system_variable_37_in_half_tile_steps() {
    let player = half_tile_party(Some(4), 18);
    assert_eq!(follower_units(&player), [14, 10, 6, 2, 0]);
    let player = half_tile_party(Some(1), 18);
    assert_eq!(follower_units(&player), [17, 16, 15, 14, 13]);
}

#[test]
fn system_variable_37_below_one_spaces_followers_by_one_step() {
    for value in [0, -3, i32::from(i16::MIN), 65536] {
        let player = half_tile_party(Some(value), 18);
        assert_eq!(
            follower_units(&player),
            [17, 16, 15, 14, 13],
            "value {value}"
        );
    }
    // Game.exe reads the 16-bit word: 65538 is 2.
    let player = half_tile_party(Some(65538), 18);
    assert_eq!(follower_units(&player), [16, 14, 12, 10, 8]);
}

#[test]
fn whole_tile_followers_honor_system_variable_37() {
    let world = open_grid();
    let walk = |sys_var_37: Option<i32>| {
        let mut player = Player::new(0, 0);
        if let Some(value) = sys_var_37 {
            player.set_follower_spacing(value);
        }
        for _ in 0..8 {
            player.tick(&hold(Direction::Right), &world);
            while player.is_moving {
                player.advance_step();
            }
        }
        player
    };
    let tiles = |player: &Player| {
        follower_units(player)
            .into_iter()
            .map(|units| units / UNITS_PER_TILE)
            .collect::<Vec<_>>()
    };
    assert_eq!(tiles(&walk(None)), vec![6, 4, 2, 0, 0]);
    assert_eq!(tiles(&walk(Some(1))), vec![7, 6, 5, 4, 3]);
    assert_eq!(tiles(&walk(Some(0))), vec![7, 6, 5, 4, 3]);
}

#[test]
fn warping_the_followers_restarts_their_half_tile_trail() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(4);
    player.step_units = Some(1);
    let half_step = |player: &mut Player| {
        player.tick(&hold(Direction::Right), &world);
        while player.is_moving {
            player.advance_step();
        }
    };
    for _ in 0..6 {
        half_step(&mut player);
    }
    player.warp_followers_to_leader();
    assert_eq!(follower_units(&player), [6; 5]);
    for _ in 0..4 {
        half_step(&mut player);
    }
    // Not drawn back to where the party walked before the warp.
    assert_eq!(player.position().x, 10);
    assert_eq!(follower_units(&player), [6; 5]);
    half_step(&mut player);
    assert_eq!(follower_units(&player), [7, 6, 6, 6, 6]);
}

#[test]
fn followers_step_in_time_with_the_player() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    for _ in 0..2 {
        player.tick(&hold(Direction::Right), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    player.tick(&hold(Direction::Right), &world);
    let follower = &player.followers[0];
    assert_eq!(follower.step_duration, player.step_duration);
    assert_eq!(follower.step_progress, player.step_progress);
    ticks(&mut player, IDLE, 4, &world);
    // Half way: one tile behind the hero, 16 px apart at 32 px tiles.
    let (hero, behind) = (
        player.render_position(32.0),
        player.followers[0].render_position(32.0),
    );
    assert_eq!(hero.0 - behind.0, 64.0 - 32.0);
    assert_eq!(
        player.followers[0].animation_column(),
        player.animation_column()
    );
}

#[test]
fn followers_walk_the_same_cycle_as_the_player() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    // The first follower has nowhere to go on the hero's first step; from
    // its first step on it counts like the hero.
    let mut columns = Vec::new();
    for _ in 0..42 {
        player.tick(&hold(Direction::Right), &world);
        if player.followers[0].is_moving {
            columns.push(player.followers[0].animation_column());
        }
    }
    let expected: Vec<usize> = [(1, 11), (2, 11), (1, 11)]
        .into_iter()
        .flat_map(|(column, ticks)| vec![column; ticks])
        .collect();
    assert_eq!(columns[..33], expected);
}

#[test]
fn followers_stop_neutral_on_their_tiles() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    for _ in 0..3 {
        player.tick(&hold(Direction::Down), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    player.tick(&IDLE, &world);
    assert!(!player.is_moving);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    assert!(player.followers.iter().all(|f| f.animation_column() == 1));
    assert_eq!(player.followers[0].facing, Direction::Down);
}

#[test]
fn a_blocked_step_does_not_move_the_followers() {
    let world = Grid {
        walls: vec![(4, 4)],
        ..open_grid()
    };
    let mut player = Player::new(3, 4);
    ticks(&mut player, hold(Direction::Right), 5, &world);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    assert_eq!(follower_tiles(&player), vec![(3, 4); 5]);
}

#[test]
fn warping_stacks_the_followers_on_the_player() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_follower_spacing(1);
    for _ in 0..4 {
        player.tick(&hold(Direction::Right), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    assert_ne!(follower_tiles(&player), vec![(4, 0); 5]);

    player.facing = Direction::Up;
    player.warp(7, 2);
    assert_eq!(follower_tiles(&player), vec![(7, 2); 5]);
    assert!(
        player
            .followers
            .iter()
            .all(|f| !f.is_moving && f.facing == Direction::Up)
    );

    player.warp_to(HalfPoint { x: 11, y: 5 });
    for follower in &player.followers {
        assert_eq!(follower.position(), HalfPoint { x: 11, y: 5 });
    }

    // After a warp they unfold behind the hero again.
    player.tick(&hold(Direction::Left), &world);
    ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    player.tick(&hold(Direction::Left), &world);
    assert!(player.followers[0].is_moving);
    assert!(player.followers[1..].iter().all(|f| !f.is_moving));
}

#[test]
fn warp_followers_to_leader_leaves_the_player_alone() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    for _ in 0..3 {
        player.tick(&hold(Direction::Right), &world);
        ticks(&mut player, IDLE, usize::from(DEFAULT_WALK_TICKS), &world);
    }
    player.tick(&hold(Direction::Down), &world);
    assert!(player.is_moving && player.followers[0].is_moving);
    player.warp_followers_to_leader();
    assert!(player.is_moving, "the leader's step goes on");
    assert_eq!(follower_tiles(&player), vec![(3, 0); 5]);
    assert!(player.followers.iter().all(|f| !f.is_moving));
    assert!(player.followers.iter().all(|f| f.facing == Direction::Down));
}
#[test]
fn step_ticks_follow_the_speed_table_and_the_tile_size() {
    let mut player = Player::new(0, 0);
    let standard: Vec<u8> = (0..=7).map(|speed| player.step_ticks_at(speed)).collect();
    assert_eq!(standard, [64, 32, 16, 8, 4, 2, 1, 1], "past 6 is the last");
    // A table whose speed 3 advances 4 quarter pixels a frame: twice
    // the ticks of the standard one.
    player.speed_table = [1, 2, 3, 4, 12, 16, 32];
    assert_eq!(player.step_ticks(), 16);
    player.step_units = Some(1);
    player.tick(&hold(Direction::Right), &open_grid());
    assert_eq!(player.step_duration, 8, "half a tile at that table");
    // 32 pixel tiles cover twice the distance.
    let mut big = Player::new(0, 0);
    big.tile_size = 32;
    big.speed_table = [1, 2, 4, 16, 32, 64, 128];
    assert_eq!(big.step_ticks(), 8);
    // A zero advance does not divide by zero; it counts as 1.
    big.speed_table = [0; 7];
    assert_eq!(big.step_ticks(), 128);
    // A step too long for a byte saturates.
    big.tile_size = 1_000;
    assert_eq!(big.step_ticks(), u8::MAX);
}

#[test]
fn step_ticks_round_up_when_the_speed_does_not_divide_the_distance() {
    let mut player = Player::new(0, 0);
    player.tile_size = 32;
    player.speed_table = [1, 2, 4, 24, 32, 64, 128];
    // 128 quarter pixels at 24 a tick: 5.33, so the last, shorter tick counts.
    assert_eq!(player.step_ticks_at(3), 6, "whole tile");
    assert_eq!(player.step_ticks_at(4), 4, "a divisible speed stays exact");
    // A half tile (64 quarter pixels, 2.67 ticks) takes 3.
    player.step_units = Some(1);
    player.tick(&hold(Direction::Right), &open_grid());
    assert_eq!(player.step_duration, 3, "half tile");
}

#[test]
fn a_half_tile_step_takes_half_the_move_speed_ticks() {
    let world = open_grid();
    let mut player = Player::new(0, 0);
    assert_eq!(player.move_speed, 3, "Game.exe's default");
    assert_eq!(player.step_ticks(), DEFAULT_WALK_TICKS);
    player.step_units = Some(1);
    player.tick(&hold(Direction::Right), &world);
    assert_eq!(player.step_duration, 4, "half a tile is half the time");
    // The keyboard steps as fast as a route or a tap-to-walk step does.
    let mut routed = Player::new(0, 0);
    routed.step_units = Some(1);
    assert!(routed.begin_step_to(HalfPoint { x: 1, y: 0 }, routed.step_ticks()));
    assert_eq!(routed.step_duration, player.step_duration);
    // A whole-tile step takes the move speed's ticks.
    let mut whole = Player::new(0, 0);
    whole.tick(&hold(Direction::Right), &world);
    assert_eq!(whole.step_duration, 8);
}

#[test]
fn the_move_speed_sets_the_step_duration() {
    let world = open_grid();
    for (speed, ticks) in [
        (0u8, 64u8),
        (1, 32),
        (2, 16),
        (3, 8),
        (4, 4),
        (5, 2),
        (6, 1),
    ] {
        let mut player = Player::new(0, 0);
        player.move_speed = speed;
        assert_eq!(player.step_ticks(), ticks, "speed {speed}");
        player.step_units = Some(2);
        player.tick(&hold(Direction::Right), &world);
        assert_eq!(player.step_duration, ticks, "speed {speed}, a tile");
    }
    // A speed past the table's end is the fastest.
    let mut player = Player::new(0, 0);
    player.move_speed = 200;
    assert_eq!(player.step_ticks(), 1);
}

#[test]
fn a_walk_cycle_index_at_the_top_of_its_range_wraps_to_the_first_pose() {
    // A saved body can hold any index; one past 255 must not overflow.
    let mut player = Player::new(0, 0);
    player.cycle_index = u8::MAX;
    player.accumulator = f64::MAX;
    player.advance_animation(1);
    assert_eq!(player.cycle_index, 0);
    assert_eq!(player.accumulator, 0.0);
}

#[test]
fn a_player_with_walk_animation_off_walks_on_its_neutral_column() {
    // "Walk Animation" off (route command 35, command 290): the steps leave the cycle where it
    // stands, so a 5-pattern sheet keeps drawing its neutral column 2 while the hero walks.
    let world = open_grid();
    let mut player = Player::new(0, 0);
    player.set_pattern_count(5);
    player.walk_animation = false;
    for _ in 0..43 {
        player.tick(&hold(Direction::Right), &world);
        assert!(player.is_moving || player.tile_x > 0);
        assert_eq!(player.animation_column(), 2);
        assert_eq!((player.cycle_index, player.accumulator), (0, 0.0));
    }
}

#[test]
fn a_new_player_animates_its_walk() {
    assert!(Player::new(0, 0).walk_animation);
}

#[test]
fn four_direction_sheets_never_face_a_diagonal() {
    // (diagonal, facing before, facing after): the horizontal part when the hero faces its
    // opposite, else the vertical part.
    use Direction::{Down, DownLeft, DownRight, Left, Right, Up, UpLeft, UpRight};
    let cases = [
        (DownLeft, Right, Left),
        (DownLeft, Down, Down),
        (DownLeft, Left, Down),
        (DownLeft, Up, Down),
        (DownRight, Left, Right),
        (DownRight, Up, Down),
        (DownRight, Right, Down),
        (UpLeft, Right, Left),
        (UpLeft, Down, Up),
        (UpLeft, Left, Up),
        (UpRight, Left, Right),
        (UpRight, Up, Up),
        (UpRight, Right, Up),
    ];
    for (diagonal, before, after) in cases {
        let mut player = Player::new(5, 5);
        player.diagonal_sprites = false;
        player.facing = before;
        ticks(&mut player, hold(diagonal), 1, &open_grid());
        assert!(player.is_moving);
        assert_eq!(player.facing, after, "{diagonal:?} from {before:?}");
    }
}

#[test]
fn four_direction_sheets_face_a_cardinal_while_sliding_along_a_wall() {
    let world = Grid {
        width: 9,
        height: 9,
        walls: vec![(2, 1), (2, 2)],
    };
    let mut player = Player::new(1, 1);
    player.diagonal_sprites = false;
    player.facing = Direction::Left;
    // DownRight into the wall slides down; facing Left (opposite of Right) turns to Right.
    ticks(&mut player, hold(Direction::DownRight), 1, &world);
    assert_eq!(
        (player.is_moving, player.target_x, player.target_y),
        (true, 1, 2)
    );
    assert_eq!(player.facing, Direction::Right);
}

#[test]
fn eight_direction_sheets_keep_the_diagonal_facing() {
    let mut player = Player::new(5, 5);
    assert!(player.diagonal_sprites);
    player.facing = Direction::Left;
    ticks(&mut player, hold(Direction::DownRight), 1, &open_grid());
    assert_eq!(player.facing, Direction::DownRight);
}

#[test]
fn walk_animation_steps_every_threshold_by_pattern_count() {
    // (pattern count, frequency 0..=6) -> frame steps one pattern lasts: threshold + 1.
    let thresholds = [
        (3, [1, 7, 11, 17, 25, 61, 85]),
        (5, [1, 4, 6, 9, 13, 41, 64]),
    ];
    for (count, expected) in thresholds {
        for (frequency, steps) in (0..=6_u8).zip(expected) {
            let mut player = Player::new(0, 0);
            player.set_pattern_count(count);
            player.animation_frequency = frequency;
            let mut taken = 0;
            while player.cycle_index == 0 {
                player.advance_animation(1);
                taken += 1;
            }
            assert_eq!(taken, steps, "{count} patterns, frequency {frequency}");
        }
    }
}
