//! Unit tests of the `actor` module.

use super::*;
use crate::collision::{Occupant, UnitOccupants};
use crate::system_info::{LATEST_ADJUSTED_VERSION, V230_GAME_DAT_FOOTER};
use crate::test_support::{map, test_event, tileset};
use pretty_assertions::assert_eq;
use wolf_parsers::WolfMap;
use wolf_parsers::WolfTileSet;
use wolf_parsers::tileset::passability::ALL_BLOCKED;

/// A 9 x 9 open floor with a wall at (4, 4).
fn floor() -> (WolfMap, WolfTileSet) {
    let mut tiles = vec![0; 81];
    tiles[4 * 9 + 4] = 1;
    (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
}

fn cmd(id: u8, args: &[i32]) -> RouteCommand {
    RouteCommand {
        id,
        args: args.to_vec(),
    }
}

/// An event at `(x, y)` whose page runs `route` with `flags`, every
/// frame (move frequency 0).
fn walker(x: i32, y: i32, route: Vec<RouteCommand>, flags: u8) -> (WolfMapEvent, EventActor) {
    let mut event = test_event(0, x, y, 0, Vec::new());
    let page = &mut event.pages[0];
    page.graphic_name = wolf_parsers::WolfString::new("CharaChip/Npc.png");
    (page.move_type, page.route, page.route_flags) = (MOVE_TYPE_CUSTOM, route, flags);
    page.movement_settings = [3, 3, 0];
    let mut actor = EventActor::new(&event);
    actor.show_page(Some(0), event.pages.first());
    (event, actor)
}

fn run(actor: &mut EventActor, event: &WolfMapEvent, leader: (i32, i32), ticks: usize) {
    run_with(actor, event, leader, ticks, &mut DetachedHost);
}

fn context<'a>(
    tiles: &'a MapCollision<'a>,
    leader: (i32, i32),
) -> RouteContext<'a, MapCollision<'a>> {
    RouteContext {
        map: tiles,
        world: tiles,
        leader,
        hero: HalfPoint::of_tile(leader.0, leader.1),
        settings: CharacterSettings::default(),
        map_loop: (false, false),
        compat: CompatProfile::latest(),
        entities: &[],
        frame_step: 1,
        tile_size: 32,
        followers: &[],
    }
}

fn run_with(
    actor: &mut EventActor,
    event: &WolfMapEvent,
    leader: (i32, i32),
    ticks: usize,
    host: &mut impl RouteHost,
) {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, leader);
    for _ in 0..ticks {
        actor.tick(&event.pages[0], &context, host, true);
    }
}

fn at(actor: &EventActor) -> (i32, i32) {
    (actor.body.tile_x, actor.body.tile_y)
}

#[test]
fn faces_the_leader_every_other_frame() {
    // Menu Man and Taiga: "Face Toward Leader", repeat + skip. The
    // facing command ends the frame, and the end of the list takes the
    // next one: the route turns every second frame.
    let (event, mut actor) = walker(4, 2, vec![cmd(26, &[])], 0x03);
    for (leader, facing) in [
        ((4, 6), Direction::Down),
        ((1, 2), Direction::Left),
        ((8, 3), Direction::Right),
        ((4, 0), Direction::Up),
    ] {
        run(&mut actor, &event, leader, 1);
        assert_eq!(actor.body.facing, facing, "leader at {leader:?}");
        assert_eq!(at(&actor), (4, 2), "never moves");
        run(&mut actor, &event, (4, 6), 1);
        assert_eq!(actor.body.facing, facing, "the frame at the end");
    }
}

#[test]
fn moves_take_move_speed_ticks_and_routes_repeat() {
    // Right, then left, repeating: at speed 3 each step takes 8 ticks.
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(1, &[])], ROUTE_REPEAT);
    run(&mut actor, &event, (8, 8), 1);
    assert!(actor.body.is_moving);
    assert_eq!(actor.body.facing, Direction::Right);
    run(&mut actor, &event, (8, 8), 8);
    assert_eq!(at(&actor), (2, 1));
    assert_eq!(actor.body.facing, Direction::Left, "next step began");
    run(&mut actor, &event, (8, 8), 8);
    assert_eq!(at(&actor), (1, 1));
    // Arrived with the index at the end: that frame starts over,
    // and the step right begins on the next.
    assert!(!actor.body.is_moving);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.body.target_x, 2);
    run(&mut actor, &event, (8, 8), 8);
    assert_eq!(at(&actor), (2, 1), "started over");
}

#[test]
fn blocked_moves_wait_unless_skipped() {
    // (4, 4) is a wall: moving right from (3, 4) is impossible.
    let route = vec![cmd(2, &[]), cmd(3, &[])];
    let (event, mut actor) = walker(3, 4, route.clone(), 0);
    run(&mut actor, &event, (8, 8), 20);
    assert_eq!((at(&actor), actor.body.is_moving), ((3, 4), false), "stuck");
    let (event, mut actor) = walker(3, 4, route, ROUTE_SKIP);
    run(&mut actor, &event, (8, 8), 2);
    assert_eq!(
        (actor.body.target_x, actor.body.target_y),
        (3, 3),
        "skipped to up"
    );
}

#[test]
fn waits_count_frames() {
    // "Wait 5" in a page's route: the character step counts it down before the
    // runner looks, so the next command runs on the fifth frame after.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[5]), cmd(3, &[])], 0);
    run(&mut actor, &event, (8, 8), 5);
    assert!(!actor.body.is_moving);
    run(&mut actor, &event, (8, 8), 1);
    assert!(actor.body.is_moving);
}

/// Ticks `actor` `ticks` times at a frame step of `frame_step`.
fn run_stepping(actor: &mut EventActor, event: &WolfMapEvent, frame_step: u32, ticks: usize) {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = RouteContext {
        frame_step,
        ..context(&tiles, (8, 8))
    };
    for _ in 0..ticks {
        actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
    }
}

#[test]
fn steps_and_route_waits_count_by_the_frame_step() {
    // at 30 frames a second a step
    // gets twice the progress a frame and a wait drops two frames.
    // Speed 3: 8 ticks a step at the full rate, 4 at a step of 2.
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
    run_stepping(&mut actor, &event, 2, 1 + 3);
    assert!(actor.body.is_moving, "three of four progress ticks");
    run_stepping(&mut actor, &event, 2, 1);
    assert_eq!(at(&actor), (2, 1), "arrived");
    // "Wait 5" runs the next command on the 6th frame at the full rate
    // (above), on the 4th at a step of 2.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[5]), cmd(3, &[])], 0);
    run_stepping(&mut actor, &event, 2, 3);
    assert!(!actor.body.is_moving);
    run_stepping(&mut actor, &event, 2, 1);
    assert!(actor.body.is_moving);
}

#[test]
fn auto_move_walks_around_walls_to_the_goal() {
    // From (4, 6) to (4, 2): the wall at (4, 4) forces a detour.
    let (event, mut actor) = walker(4, 6, vec![cmd(60, &[4, 2]), cmd(9, &[])], 0);
    run(&mut actor, &event, (0, 0), 6 * 8 + 2);
    assert_eq!(at(&actor), (4, 2));
    assert_eq!(actor.body.facing, Direction::Left, "then the next command");
}

#[test]
fn auto_move_goes_around_a_character_in_the_way() {
    // The tiles are open, but a character stands on the tile to the
    // right: the path search sees it (`UnitOccupants`), so the actor
    // leaves by another side instead of pushing against it.
    let (event, mut actor) = walker(1, 1, vec![cmd(60, &[3, 1])], 0);
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let occupants = [Occupant {
        at: HalfPoint::of_tile(2, 1),
        full_hitbox: true,
        has_graphic: true,
        is_hero: false,
    }];
    let world = UnitOccupants {
        world: &tiles,
        occupants: &occupants,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    let entities = [blocker_entity((2, 1))];
    let context = RouteContext {
        map: &tiles,
        world: &world,
        leader: (8, 8),
        hero: HalfPoint::of_tile(8, 8),
        settings: CharacterSettings::default(),
        map_loop: (false, false),
        compat: CompatProfile::latest(),
        entities: &entities,
        frame_step: 1,
        tile_size: 32,
        followers: &[],
    };
    actor.body.step_units = Some(contact::STEP_UNITS);
    assert_ne!(actor.body.facing, Direction::Right);
    for _ in 0..4 {
        actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
    }
    assert!(actor.body.is_moving, "a detour is under way");
    assert_ne!(actor.body.facing, Direction::Right);
    assert_ne!((actor.body.target_x, actor.body.target_y), (2, 1));
}

#[test]
fn auto_move_completes_half_tile_traversal_before_turning_corners() {
    // An L-corner: the wall at (2, 2) sits below (2, 1). From (2, 1) to
    // (1, 2) the actor must reach (1, 1) before turning down; turning
    // down at (1.5, 1) would clip the wall at (2, 2).
    let mut tiles = vec![0; 81];
    tiles[2 * 9 + 2] = 1;
    let (m, t) = (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]));
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let (event, mut actor) = walker(2, 1, vec![cmd(60, &[1, 2])], 0);
    // Half-tile steps (one position unit each).
    actor.body.step_units = Some(1);

    let mut visited = Vec::new();
    for _ in 0..200 {
        if at(&actor) == (1, 2) && actor.body.half == (0, 0) {
            break;
        }
        actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
        visited.push((actor.body.tile_x, actor.body.tile_y, actor.body.half));
    }
    assert_eq!(
        (at(&actor), actor.body.half),
        ((1, 2), (0, 0)),
        "arrives cleanly at (1, 2): {visited:?}"
    );
}

/// A standing character on tile `(x, y)` as the path search sees it.
fn blocker_entity((x, y): (i32, i32)) -> Entity {
    Entity {
        id: 99,
        half: (x * 2, y * 2),
        hidden: false,
        pass_through: false,
        has_graphic: true,
        full_hitbox: false,
        fraction: 0,
    }
}

/// A one-tile-wide corridor along row 4 of a 9x9 map (walls above and
/// below), so no detour exists round a character standing in it.
fn corridor() -> (WolfMap, WolfTileSet) {
    let mut tiles = vec![0; 81];
    for x in 0..9 {
        tiles[3 * 9 + x] = 1;
        tiles[5 * 9 + x] = 1;
    }
    (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
}

/// Ticks `actor` `ticks` times with a character standing on tile
/// `blocker` (none when `None`), recording its tile and half-tile offset
/// after each tick.
fn run_blocked(
    actor: &mut EventActor,
    event: &WolfMapEvent,
    tiles: &MapCollision<'_>,
    blocker: Option<(i32, i32)>,
    ticks: usize,
) -> Vec<((i32, i32), (i32, i32))> {
    let occupants: Vec<Occupant> = blocker
        .map(|(x, y)| Occupant {
            at: HalfPoint::of_tile(x, y),
            full_hitbox: false,
            has_graphic: true,
            is_hero: false,
        })
        .into_iter()
        .collect();
    let world = UnitOccupants {
        world: tiles,
        occupants: &occupants,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    let entities: Vec<Entity> = blocker.map(blocker_entity).into_iter().collect();
    let context = RouteContext {
        map: tiles,
        world: &world,
        leader: (8, 8),
        hero: HalfPoint::of_tile(8, 8),
        settings: CharacterSettings::default(),
        map_loop: (false, false),
        compat: CompatProfile::latest(),
        entities: &entities,
        frame_step: 1,
        tile_size: 32,
        followers: &[],
    };
    (0..ticks)
        .map(|_| {
            actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
            (at(actor), actor.body.half)
        })
        .collect()
}

#[test]
fn auto_move_walks_in_place_against_a_character_that_blocks_the_only_path() {
    // Row 4 is the only way to (7, 4). A character steps onto (5, 4)
    // after the plan is made: the re-plan at (4, 4) finds no detour, so
    // the actor goes on along its own plan into the character:
    // it stays put, turned toward it, its legs still
    // cycling; once the way is clear it walks on to the goal.
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
    run_blocked(&mut actor, &event, &tiles, None, 1);
    let mut cycles = std::collections::BTreeSet::new();
    let blocked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 60);
    for _ in 0..40 {
        run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
        cycles.insert(actor.body.cycle_index);
    }
    assert!(
        blocked[20..].iter().all(|&pos| pos == ((4, 4), (0, 0))),
        "never moves nor backs off: {blocked:?}"
    );
    assert_eq!(actor.body.facing, Direction::Right, "faces the obstacle");
    assert!(cycles.len() > 1, "walks in place: {cycles:?}");

    let freed = run_blocked(&mut actor, &event, &tiles, None, 60);
    assert_eq!(freed.last(), Some(&((7, 4), (0, 0))), "{freed:?}");
}

#[test]
fn auto_move_starts_on_the_tile_toward_the_goal_whatever_its_last_step() {
    // Stopped half a tile on from tile (4, 4) toward (5, 4), where a
    // character stands, in a one-wide corridor. `Game.exe` rounds the
    // start tile toward the goal: for
    // the goal (7, 4) that is (5, 4), a held tile a search may start
    // on, whichever way the last step or the facing points.
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let planned = |step: Direction, facing: Direction| {
        let (event, mut actor) = walker(4, 4, vec![cmd(61, &[7, 4])], 0);
        actor.body.step_units = Some(1);
        actor.body.half = (1, 0);
        actor.last_direction = Some(step);
        actor.body.facing = facing;
        run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
        actor.plan.is_some()
    };
    assert!(planned(Direction::Right, Direction::Left), "from (5, 4)");
    assert!(planned(Direction::Left, Direction::Right), "from (5, 4)");
}

#[test]
fn auto_move_replans_around_a_character_that_steps_onto_its_path() {
    // Open floor; the plan runs along row 1. A character steps onto
    // (3, 1) once the actor has set off: the actor never stands on that
    // tile and still arrives.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(1, 1, vec![cmd(60, &[6, 1])], 0);
    let first = run_blocked(&mut actor, &event, &tiles, None, 1);
    assert_eq!(first[0].0, (1, 1), "the plan is made before the step");
    let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 120);
    assert!(
        walked.iter().all(|&(tile, _)| tile != (3, 1)),
        "walks round the character: {walked:?}"
    );
    assert_eq!(walked.last(), Some(&((6, 1), (0, 0))), "{walked:?}");
    assert!(
        walked.iter().any(|&(tile, _)| tile.1 != 1),
        "left row 1 to do it: {walked:?}"
    );
}

#[test]
fn auto_move_59_follows_its_plan_without_a_detour() {
    // The same obstacle as above: route 59 never re-plans, so it walks
    // up to the character and waits there.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(1, 1, vec![cmd(59, &[6, 1])], 0);
    run_blocked(&mut actor, &event, &tiles, None, 1);
    let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 120);
    assert!(
        walked.iter().all(|&(tile, _)| tile.1 == 1 && tile.0 <= 2),
        "stays on row 1 before the character: {walked:?}"
    );
    assert_eq!(walked.last(), Some(&((2, 1), (0, 0))), "{walked:?}");
    assert_eq!(actor.body.facing, Direction::Right, "pressing on");

    let freed = run_blocked(&mut actor, &event, &tiles, None, 80);
    assert_eq!(freed.last(), Some(&((6, 1), (0, 0))), "{freed:?}");
}

#[test]
fn auto_move_without_a_path_waits_unless_the_route_skips() {
    // A character already holds the corridor when the command starts:
    // route 61 plans among the characters (route 60 over the tiles
    // alone), so there is no plan. It keeps trying, and walks as soon as the way
    // clears; with "Skip" the command is dropped at once.
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(3, 4, vec![cmd(61, &[7, 4]), cmd(9, &[])], 0);
    let held = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 20);
    assert!(held.iter().all(|&pos| pos == ((3, 4), (0, 0))), "{held:?}");
    assert_ne!(actor.body.facing, Direction::Left, "still on the command");
    let freed = run_blocked(&mut actor, &event, &tiles, None, 80);
    assert_eq!(freed.last().map(|p| p.0), Some((7, 4)));

    let (event, mut skipping) = walker(3, 4, vec![cmd(61, &[7, 4]), cmd(9, &[])], ROUTE_SKIP);
    let held = run_blocked(&mut skipping, &event, &tiles, Some((5, 4)), 20);
    assert!(held.iter().all(|&pos| pos == ((3, 4), (0, 0))), "{held:?}");
    assert_eq!(skipping.body.facing, Direction::Left, "went on to the next");
}

#[test]
fn auto_move_60_plans_over_the_tiles_when_a_character_holds_the_way_at_the_start() {
    // The first search of routes 59 and 60 ignores the characters
    // (the search with argument 2 0), so the trip starts: the actor
    // walks up to the character, faces it and walks in place, and goes
    // on once the way clears.
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
    let walked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 60);
    assert!(actor.plan.is_some(), "the plan was made");
    assert_eq!(walked.last(), Some(&((4, 4), (0, 0))), "{walked:?}");
    assert!(
        walked.iter().all(|&(tile, _)| tile.0 <= 4),
        "never into the character: {walked:?}"
    );
    assert_eq!(actor.body.facing, Direction::Right, "faces the character");

    let freed = run_blocked(&mut actor, &event, &tiles, None, 60);
    assert_eq!(freed.last(), Some(&((7, 4), (0, 0))), "{freed:?}");
}

#[test]
fn a_character_pushing_against_an_obstacle_walks_at_the_normal_cadence() {
    // A refused step leaves the accumulator alone; the frame adds
    // 0.75 once, so the cycle moves on every `6 / 0.75` frames and a
    // little more (the accumulator must pass the threshold).
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(3, 4, vec![cmd(60, &[7, 4])], 0);
    actor.options = page_options::WALK_ANIMATION;
    actor.animation_frequency = 1;
    actor.body.animation_frequency = 1;
    run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 40);
    assert_eq!(at(&actor), (4, 4));
    let mut changes = Vec::new();
    let mut last = actor.body.cycle_index;
    for frame in 0..60 {
        run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 1);
        if actor.body.cycle_index != last {
            last = actor.body.cycle_index;
            changes.push(frame);
        }
    }
    // 6.0 / 0.75 = 8 frames reach the threshold, one more passes it.
    let period = 9;
    assert!(changes.len() >= 5, "keeps cycling: {changes:?}");
    assert!(
        changes.windows(2).all(|pair| pair[1] - pair[0] == period),
        "every {period} frames, no speed-up: {changes:?}"
    );
}

#[test]
fn auto_move_61_walks_like_60() {
    let (event, mut actor) = walker(4, 6, vec![cmd(61, &[4, 2]), cmd(9, &[])], 0);
    run(&mut actor, &event, (0, 0), 6 * 8 + 2);
    assert_eq!(at(&actor), (4, 2));
    assert_eq!(actor.body.facing, Direction::Left, "then the next command");
}

/// A map event standing at `half`, with `fraction` pixels past it.
fn event_entity(id: i32, half: (i32, i32), fraction: i32) -> Entity {
    Entity {
        id,
        half,
        fraction,
        ..blocker_entity((0, 0))
    }
}

/// Runs `with` on a context over the open floor, the hero on tile
/// `hero`, `entities` as the obstacle table and `directions` as Sys155.
fn among<R>(
    entities: &[Entity],
    hero: (i32, i32),
    directions: u8,
    with: impl FnOnce(&RouteContext<'_, MapCollision<'_>>) -> R,
) -> R {
    among_sized(32, entities, hero, directions, with)
}

/// [`among`] in a project whose tiles are `tile_size` pixels.
fn among_sized<R>(
    tile_size: i32,
    entities: &[Entity],
    hero: (i32, i32),
    directions: u8,
    with: impl FnOnce(&RouteContext<'_, MapCollision<'_>>) -> R,
) -> R {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, hero);
    context.entities = entities;
    context.settings.directions = directions;
    context.tile_size = tile_size;
    with(&context)
}

fn tick_among(
    actor: &mut EventActor,
    event: &WolfMapEvent,
    entities: &[Entity],
    hero: (i32, i32),
    directions: u8,
    ticks: usize,
) {
    among(entities, hero, directions, |context| {
        for _ in 0..ticks {
            actor.tick(&event.pages[0], context, &mut DetachedHost, true);
        }
    });
}

#[test]
fn approach_event_aims_at_the_event_rounded_up_by_its_pixel_fraction() {
    // Mode 1: the event's half-tile position, plus one per
    // axis from a fraction of a quarter tile (32 / 4 = 8 pixels here),
    // read for both axes.
    let goal = |fraction| {
        let entities = [event_entity(5, (12, 6), fraction)];
        among(&entities, (0, 0), 4, |context| {
            approach_event_goal(5, context)
        })
    };
    assert_eq!(goal(0), Some((12, 6)));
    assert_eq!(goal(7), Some((12, 6)), "under the threshold");
    assert_eq!(goal(8), Some((13, 7)), "at the threshold, on both axes");
}

#[test]
fn approach_event_rounds_from_a_quarter_of_the_project_tile_size() {
    // Spec 17.4: the threshold is `tile_size / 4`, signed division: 4, 8,
    // 10 and 12 pixels for the tile sizes 16, 32, 40 and 48.
    let goal = |tile_size, fraction| {
        let entities = [event_entity(5, (12, 6), fraction)];
        among_sized(tile_size, &entities, (0, 0), 4, |context| {
            approach_event_goal(5, context)
        })
    };
    for (tile_size, threshold) in [(16, 4), (32, 8), (40, 10), (48, 12)] {
        assert_eq!(
            goal(tile_size, threshold - 1),
            Some((12, 6)),
            "tile {tile_size}, under {threshold}"
        );
        assert_eq!(
            goal(tile_size, threshold),
            Some((13, 7)),
            "tile {tile_size}, at {threshold}"
        );
    }
    assert_eq!(goal(16, 4), Some((13, 7)), "4 rounds up at 16 pixels");
    assert_eq!(goal(48, 8), Some((12, 6)), "8 does not at 48 pixels");
    assert_eq!(goal(48, 12), Some((13, 7)), "12 does at 48 pixels");
}

#[test]
fn approach_event_aims_at_the_hero_with_the_heros_fraction() {
    let hero = |fraction| event_entity(find_path::HERO, (0, 0), fraction);
    let other = event_entity(5, (12, 6), 0);
    let goal = |entities: &[Entity]| {
        among(entities, (3, 2), 4, |context| {
            approach_event_goal(-2, context)
        })
    };
    assert_eq!(goal(&[other]), Some((6, 4)), "the leader's position");
    assert_eq!(goal(&[hero(8), other]), Some((7, 5)));
    assert_eq!(goal(&[hero(3), other]), Some((6, 4)));
}

#[test]
fn approach_event_has_no_goal_for_no_character() {
    let entities = [event_entity(5, (12, 6), 0)];
    let goal = |id, entities: &[Entity]| {
        among(entities, (3, 2), 4, |context| {
            approach_event_goal(id, context)
        })
    };
    assert_eq!(goal(-1, &entities), None, "-1");
    assert_eq!(goal(6, &entities), None, "no such event");
    assert_eq!(goal(-3, &entities), None, "no followers in the party");
    assert_eq!(goal(5, &[]), None, "a map with no events");
}

/// Route command 53's goal for `id` with `followers` in the party, an
/// event on the map and the hero on tile `(3, 2)`.
fn goal_with_followers(id: i32, followers: &[Follower]) -> Option<(i32, i32)> {
    let entities = [event_entity(5, (12, 6), 0)];
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = RouteContext {
        entities: &entities,
        followers,
        ..context(&tiles, (3, 2))
    };
    approach_event_goal(id, &context)
}

fn follower_at(slot: usize, tile: (i32, i32), half: (i32, i32)) -> Follower {
    let mut follower = Follower::new(slot);
    follower.warp_to(
        HalfPoint {
            x: tile.0 * 2 + half.0,
            y: tile.1 * 2 + half.1,
        },
        Direction::Down,
    );
    follower
}

#[test]
fn approach_event_aims_at_the_follower_the_id_counts_from_minus_3() {
    // Spec 22.2: `-3` is the first follower, `-4` the second.
    let followers = [
        follower_at(1, (4, 3), (0, 0)),
        follower_at(2, (7, 1), (1, 0)),
    ];
    assert_eq!(goal_with_followers(-3, &followers), Some((8, 6)));
    assert_eq!(goal_with_followers(-4, &followers), Some((15, 2)));
}

#[test]
fn approach_event_rounds_a_moving_follower_up_from_a_quarter_tile() {
    // A step half done is 8 of the 16 pixels of a position unit at 32
    // pixels a tile: the threshold (8) is reached. Under it, it is not.
    // The goal is the step's destination, as the hero's.
    let mut follower = follower_at(1, (4, 3), (0, 0));
    follower.start_step(HalfPoint { x: 9, y: 6 }, 10);
    follower.step_progress = 4;
    assert_eq!(goal_with_followers(-3, &[follower.clone()]), Some((9, 6)));
    follower.step_progress = 5;
    assert_eq!(goal_with_followers(-3, &[follower]), Some((10, 7)));
}

#[test]
fn approach_event_ends_for_a_follower_the_party_does_not_have() {
    let followers = [follower_at(1, (4, 3), (0, 0))];
    assert_eq!(goal_with_followers(-4, &followers), None, "one follower");
    assert_eq!(goal_with_followers(-10, &followers), None, "far past it");
    assert_eq!(goal_with_followers(i32::MIN, &followers), None);
    assert_eq!(goal_with_followers(-3, &[]), None, "no followers");
    assert_eq!(goal_with_followers(-1, &followers), None, "-1 stays none");
}

#[test]
fn approach_event_ends_for_every_id_on_a_map_with_no_events() {
    // Game.exe tests the empty event table before it looks at the id
    // (spec 17.4), so even the hero (-2) is no goal. The hero is in the
    // obstacle table all the same.
    let hero = event_entity(find_path::HERO, (0, 0), 8);
    let goal = |id| {
        among(&[hero], (3, 2), 4, |context| {
            approach_event_goal(id, context)
        })
    };
    for id in [-3, -2, -1, 0, 5] {
        assert_eq!(goal(id), None, "id {id}");
    }
    let with_event = [hero, event_entity(5, (12, 6), 0)];
    let goal = among(&with_event, (3, 2), 4, |context| {
        approach_event_goal(-2, context)
    });
    assert_eq!(goal, Some((7, 5)), "one event brings the hero back");
}

#[test]
fn approach_event_walks_up_to_a_standing_event_and_stops_without_a_step() {
    // The hero repeats `53`; each run is one step (spec 12.2), and on
    // the event's position the call reports no step and does not move.
    let entities = [event_entity(5, (12, 4), 0)];
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, (8, 8));
    context.entities = &entities;
    let mut host = DetachedHost;
    let mut hero = hero_on(1, 1);
    hero.start_forced_route(
        forced(ROUTE_REPEAT, vec![cmd(route::APPROACH_EVENT, &[5])]),
        None,
        &context,
        &mut host,
    );
    for _ in 0..200 {
        hero.tick_hero(&context, &mut host);
    }
    assert_eq!(hero.position(), HalfPoint::of_tile(6, 2));
    assert!(!hero.body.is_moving, "no step under way");
    for _ in 0..20 {
        hero.tick_hero(&context, &mut host);
        assert_eq!(hero.position(), HalfPoint::of_tile(6, 2));
        assert!(!hero.body.is_moving, "stays without a step");
    }
}

#[test]
fn approach_event_follows_the_hero() {
    // Event 0 repeats `53 -2` and ends on the hero's tile. The map has
    // that one event, so the id branch is reached (spec 17.4).
    let (event, mut actor) = walker(1, 1, vec![cmd(route::APPROACH_EVENT, &[-2])], ROUTE_REPEAT);
    let entities = [event_entity(0, (2, 2), 0)];
    tick_among(&mut actor, &event, &entities, (6, 1), 4, 100);
    assert_eq!(at(&actor), (6, 1));
    assert!(!actor.body.is_moving);
}

#[test]
fn approach_event_with_a_missing_id_ends_the_command() {
    for id in [-1, 42, -3] {
        let (event, mut actor) = walker(
            1,
            1,
            vec![cmd(route::APPROACH_EVENT, &[id]), cmd(9, &[])],
            0,
        );
        let entities = [event_entity(5, (12, 4), 0)];
        tick_among(&mut actor, &event, &entities, (6, 1), 4, 2);
        assert_eq!(at(&actor), (1, 1), "id {id}: no step");
        assert!(!actor.body.is_moving, "id {id}: no step");
        assert_eq!(actor.body.facing, Direction::Left, "id {id}: next command");
    }
}

#[test]
fn auto_move_once_takes_one_step_then_goes_on_to_the_next_command() {
    for id in [
        route::AUTO_MOVE_STRICT_ONCE,
        route::AUTO_MOVE_POSITION_ONCE,
        route::AUTO_MOVE_LARGE_ONCE,
    ] {
        let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1]), cmd(9, &[])], 0);
        tick_among(&mut actor, &event, &[], (8, 8), 4, 1);
        assert!(actor.body.is_moving, "{id}: a step is under way");
        assert_eq!((actor.body.target_x, actor.body.target_y), (2, 1), "{id}");
        assert!(actor.plan.is_none(), "{id}: the plan is dropped");
        tick_among(&mut actor, &event, &[], (8, 8), 4, 9);
        assert_eq!(at(&actor), (2, 1), "{id}: one step only");
        assert_eq!(actor.body.facing, Direction::Left, "{id}: next command");
    }
}

#[test]
fn auto_move_once_plans_again_each_run_and_walks_round_a_new_obstacle() {
    // A repeating route: each run plans again from where the actor
    // stands. Only the large variant plans among the characters; the
    // position variant goes round one on the way by its detour searches,
    // and the strict one (neither) walks up to it.
    for id in [route::AUTO_MOVE_POSITION_ONCE, route::AUTO_MOVE_LARGE_ONCE] {
        let (m, t) = floor();
        let tiles = MapCollision::new(&m, &t);
        let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1])], ROUTE_REPEAT);
        run_blocked(&mut actor, &event, &tiles, None, 1);
        let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 160);
        assert!(
            walked.iter().all(|&(tile, _)| tile != (3, 1)),
            "{id}: walks round the character: {walked:?}"
        );
        assert!(
            walked.iter().any(|&(tile, _)| tile.1 != 1),
            "{id}: left row 1: {walked:?}"
        );
        assert_eq!(walked.last(), Some(&((6, 1), (0, 0))), "{id}: {walked:?}");
    }
}

#[test]
fn auto_move_strict_once_walks_up_to_a_character_on_its_new_plan() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let id = route::AUTO_MOVE_STRICT_ONCE;
    let (event, mut actor) = walker(1, 1, vec![cmd(id, &[6, 1])], ROUTE_REPEAT);
    run_blocked(&mut actor, &event, &tiles, None, 1);
    let walked = run_blocked(&mut actor, &event, &tiles, Some((3, 1)), 160);
    assert!(
        walked.iter().all(|&(tile, _)| tile.1 == 1 && tile.0 <= 2),
        "stays on row 1 before the character: {walked:?}"
    );
    assert_eq!(walked.last(), Some(&((2, 1), (0, 0))), "{walked:?}");
}

#[test]
fn auto_move_once_waits_for_a_step_unless_the_route_skips() {
    // With Sys155 = 0 no step is ever made: the command waits (plan
    // dropped, planned again next try), and under "Skip" it ends.
    for id in [
        route::AUTO_MOVE_STRICT_ONCE,
        route::AUTO_MOVE_POSITION_ONCE,
        route::AUTO_MOVE_LARGE_ONCE,
    ] {
        let route = vec![cmd(id, &[6, 1]), cmd(9, &[])];
        let (event, mut waiting) = walker(1, 1, route.clone(), 0);
        tick_among(&mut waiting, &event, &[], (8, 8), 0, 20);
        assert_ne!(waiting.body.facing, Direction::Left, "{id}: still waiting");
        assert!(waiting.plan.is_none(), "{id}: no plan kept");
        assert_eq!(at(&waiting), (1, 1), "{id}");

        let (event, mut skipping) = walker(1, 1, route, ROUTE_SKIP);
        tick_among(&mut skipping, &event, &[], (8, 8), 0, 3);
        assert_eq!(skipping.body.facing, Direction::Left, "{id}: skipped on");
        assert!(skipping.plan.is_none(), "{id}: no plan kept");
    }
}

#[test]
fn auto_move_does_not_back_off_a_seam_when_an_obstacle_blocks_the_way() {
    // Half-tile steps toward (6, 4). The actor rests on the seam between
    // (4, 4) and (5, 4) when a character steps onto (5, 4): finishing
    // the step is refused and it stays on the seam, facing on, instead
    // of stepping back and forth.
    let (m, t) = corridor();
    let tiles = MapCollision::new(&m, &t);
    let (event, mut actor) = walker(4, 4, vec![cmd(61, &[6, 4])], 0);
    actor.body.step_units = Some(1);
    actor.body.warp_to(HalfPoint { x: 9, y: 8 });
    actor.face(Direction::Right);
    assert_eq!((at(&actor), actor.body.half), ((4, 4), (1, 0)));

    let blocked = run_blocked(&mut actor, &event, &tiles, Some((5, 4)), 40);
    assert!(
        blocked.iter().all(|&pos| pos == ((4, 4), (1, 0))),
        "stays on the seam: {blocked:?}"
    );
    assert_eq!(actor.body.facing, Direction::Right);

    let freed = run_blocked(&mut actor, &event, &tiles, None, 400);
    assert_eq!(freed.last(), Some(&((6, 4), (0, 0))), "{freed:?}");
}

#[test]
fn route_options_and_fixed_direction() {
    // Fixed direction on, then a move: walks right still facing down.
    let (event, mut actor) = walker(1, 1, vec![cmd(36, &[]), cmd(2, &[]), cmd(38, &[])], 0);
    run(&mut actor, &event, (8, 8), 2);
    assert_eq!(
        (actor.body.target_x, actor.body.facing),
        (2, Direction::Down)
    );
    assert!(actor.has_option(page_options::FIXED_DIRECTION));
    let page = &event.pages[0];
    assert!(actor.is_solid(page));
    run(&mut actor, &event, (8, 8), 8);
    assert!(!actor.is_solid(page), "pass-through on");
}

#[test]
fn jumps_in_place_hold_the_route_for_their_frames() {
    // TitleMap's hero and SampleMapA event 4: "Jump" 0 right, 0 down.
    // At move speed 3 it lasts 2 * ((0 - 3 + 15) / 2) = 12 frames.
    let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0]), cmd(2, &[])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!((at(&actor), actor.jump), ((1, 1), 12));
    assert_eq!(actor.body.facing, Direction::Down, "no turn in place");
    run(&mut actor, &event, (8, 8), 11);
    assert!(!actor.body.is_moving, "still in the air");
    // Landed: the jump set the move frequency timer to 0 and the air
    // frames did not count, so the page waits one frame at rest.
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.jump, 0);
    assert!(!actor.body.is_moving, "the timer is still 0");
    run(&mut actor, &event, (8, 8), 1);
    assert!(actor.body.is_moving, "the next command ran");
    assert_eq!(actor.body.facing, Direction::Right);
    // Faster characters jump shorter: speed 6 gives 2 * (9 / 2) = 8.
    // The speed command runs the jump in the same frame.
    let (event, mut actor) = walker(1, 1, vec![cmd(29, &[6]), cmd(21, &[0, 0])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.jump, 8);
}

#[test]
fn a_jump_in_place_keeps_a_half_tile_position() {
    // The UTF-8 3.x game map 151 event 11 ends the hero's look-around with `Jump 0,
    // 0` while it stands at half tile (25, 13): native keeps the hero
    // there (its sprite is drawn at 12.5, 6.5), so a jump in place lands
    // where it started rather than on the tile grid.
    let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0])], 0);
    actor.body.warp_to(HalfPoint { x: 3, y: 3 });
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.body.position(), HalfPoint { x: 3, y: 3 });
    assert_eq!(actor.jump, 12, "still a jump in the air");
    run(&mut actor, &event, (8, 8), 13);
    assert_eq!(actor.body.position(), HalfPoint { x: 3, y: 3 });
}

#[test]
fn a_half_tile_jump_lands_on_a_half_tile_position() {
    // Half-tile steps (48) with the body at half position (12, 13): "Jump
    // 3, 3" adds three units each way and lands there, not on a tile.
    let (event, mut actor) = walker(6, 6, vec![cmd(48, &[]), cmd(21, &[3, 3])], 0);
    actor.body.warp_to(HalfPoint { x: 12, y: 13 });
    run(&mut actor, &event, (8, 8), 40);
    assert_eq!(actor.body.position(), HalfPoint { x: 15, y: 16 });
    assert_eq!(actor.body.facing, Direction::Down, "a tie turns vertically");
}

#[test]
fn a_half_tile_jump_is_tested_at_the_half_tile_landing() {
    // The wall is tile (4, 4), units (8..=9, 8..=9). From (7, 6) "Jump 1, 2"
    // would land on its upper-left unit; the whole-tile landing the jump
    // used to test, (4, 5), is open.
    let route = vec![cmd(48, &[]), cmd(2, &[]), cmd(21, &[1, 2]), cmd(3, &[])];
    let (event, mut actor) = walker(3, 3, route, 0);
    run(&mut actor, &event, (8, 8), 40);
    assert_eq!(actor.body.position(), HalfPoint { x: 7, y: 6 });
    assert_eq!(actor.jump, 0, "refused: no jump under way");
}

#[test]
fn a_half_tile_jump_is_refused_onto_an_occupant() {
    let route = vec![cmd(48, &[]), cmd(21, &[3, 3])];
    let blocker = Occupant {
        at: HalfPoint { x: 9, y: 9 },
        full_hitbox: false,
        has_graphic: true,
        is_hero: false,
    };
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let try_jump = |occupants: &[Occupant]| {
        let (event, mut actor) = walker(3, 3, route.clone(), 0);
        let world = UnitOccupants {
            world: &tiles,
            occupants,
            mover_is_hero: false,
            mover_has_graphic: true,
        };
        let context = RouteContext {
            map: &tiles,
            world: &world,
            leader: (8, 8),
            hero: HalfPoint::of_tile(8, 8),
            settings: CharacterSettings::default(),
            map_loop: (false, false),
            compat: CompatProfile::latest(),
            entities: &[],
            frame_step: 1,
            tile_size: 32,
            followers: &[],
        };
        // Only the actor's own half-tile step (48) runs before the jump.
        for _ in 0..4 {
            actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
        }
        actor.body.position()
    };
    // (6, 6) + (3, 3) = (9, 9) in the way: the jump stays put.
    assert_eq!(try_jump(&[blocker]), HalfPoint { x: 6, y: 6 });
    assert_eq!(try_jump(&[]), HalfPoint { x: 9, y: 9 });
}

#[test]
fn jumps_lift_the_drawn_character_along_an_arc() {
    // SampleMapA event 4 "Field Guy": a 12-frame jump in place. Its
    // arc rises to 3 * 36 / (160 / 16) = 10
    // pixels at frame 6 and lands at 0.
    let (event, mut actor) = walker(1, 1, vec![cmd(21, &[0, 0])], 0);
    assert_eq!(actor.lift(16), 0);
    run(&mut actor, &event, (8, 8), 1);
    let mut arc = vec![actor.lift(16)];
    for _ in 0..12 {
        run(&mut actor, &event, (8, 8), 1);
        arc.push(actor.lift(16));
    }
    assert_eq!(arc, [0, 3, 6, 8, 9, 10, 10, 10, 9, 8, 6, 3, 0]);
    // Landed, the height off the ground (route command 58) alone lifts
    // it, whatever the tile size.
    actor.height = 4;
    assert_eq!(actor.lift(32), 4);
    assert_eq!(actor.lift(200), 4, "160 / 200 is 0: no arc");
}

/// The position is on the landing from the first frame; the drawing travels there in even steps.
#[test]
fn a_jump_is_drawn_flying_from_where_it_started() {
    let (event, mut actor) = walker(1, 6, vec![cmd(21, &[0, -4])], 0);
    let before = actor.render_position(32.0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(at(&actor), (1, 2), "landed at once");
    let landing = (before.0, before.1 - 128.0);
    let mut drawn = vec![actor.render_position(32.0).1];
    while actor.body.leap.is_some_and(|leap| leap.left > 0) {
        run(&mut actor, &event, (8, 8), 1);
        drawn.push(actor.render_position(32.0).1);
    }
    assert!((drawn[0] - before.1).abs() < f32::EPSILON, "{drawn:?}");
    let frames = drawn.len() - 1;
    assert!(frames > 2, "{drawn:?}");
    let step = 128.0 / frames as f32;
    for (pair, frame) in drawn.windows(2).zip(1..) {
        assert!(
            (pair[0] - pair[1] - step).abs() < 0.001,
            "frame {frame}: {drawn:?}"
        );
    }
    assert_eq!(actor.render_position(32.0), landing);
}

#[test]
fn jumps_turn_toward_their_longer_axis_and_land_on_open_tiles() {
    // Full-tile steps (49): 3 right and 1 up lands at once, facing right; the distance
    // isqrt(6^2 + 2^2) = 6 units gives 2 * ((6 - 3 + 15) / 2) = 18 frames.
    let (event, mut actor) = walker(2, 4, vec![cmd(49, &[]), cmd(21, &[3, -1])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(
        (at(&actor), actor.body.facing, actor.jump),
        ((5, 3), Direction::Right, 18)
    );
    assert!(!actor.body.is_moving);
    // A tie turns vertically. The wall at (4, 4) takes no landing: the
    // jump only turns, and like a blocked step it is tried again
    // (neither moving nor in the air) unless skipped.
    let route = vec![cmd(49, &[]), cmd(21, &[2, 2]), cmd(3, &[])];
    let (event, mut actor) = walker(2, 2, route.clone(), 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(
        (at(&actor), actor.body.facing, actor.jump),
        ((2, 2), Direction::Down, 0)
    );
    run(&mut actor, &event, (8, 8), 5);
    assert!(!actor.body.is_moving, "still trying the jump");
    let (event, mut actor) = walker(2, 2, route, ROUTE_SKIP);
    run(&mut actor, &event, (8, 8), 2);
    assert_eq!(actor.body.target_y, 1, "skipped: the step up began");
    // Off the map: no landing either.
    let (event, mut actor) = walker(1, 1, vec![cmd(49, &[]), cmd(21, &[-2, 1])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!((at(&actor), actor.body.facing), ((1, 1), Direction::Left));
    // A fixed direction lands without turning.
    let (event, mut actor) = walker(1, 1, vec![cmd(49, &[]), cmd(36, &[]), cmd(21, &[0, -1])], 0);
    run(&mut actor, &event, (8, 8), 2);
    assert_eq!((at(&actor), actor.body.facing), ((1, 0), Direction::Down));
}

#[test]
fn forced_routes_last_until_their_jump_lands() {
    // TitleMap event 0 line 62 ends its hero route with a jump in place:
    // the route, and so a 202, lasts until the jump's 12 frames pass.
    let mut hero = EventActor::hero();
    hero.body.warp(1, 1);
    hero.force_route(forced(ROUTE_SKIP, vec![cmd(21, &[0, 0])]));
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (1, 1));
    for _ in 0..12 {
        hero.tick_hero(&context, &mut DetachedHost);
    }
    assert!(hero.has_forced_route());
    hero.tick_hero(&context, &mut DetachedHost);
    assert!(!hero.has_forced_route());
}

/// A hero at rest on tile `(4, 6)` of the test floor, and its context.
fn resting_hero() -> EventActor {
    let mut hero = EventActor::hero();
    hero.body.warp(4, 6);
    hero
}

/// Next-only commands, CE 384's shape: speed, idle animation on, walk
/// animation on.
fn next_only() -> Vec<RouteCommand> {
    vec![cmd(29, &[5]), cmd(32, &[]), cmd(34, &[])]
}

#[test]
fn a_next_only_route_ends_in_the_pass_that_installs_it() {
    // Game.exe runs the route runner before returning: a route of
    // Next commands without Repeat is consumed, and the flag cleared,
    // in the same call.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut hero = resting_hero();
    hero.start_forced_route(
        forced(ROUTE_SKIP, next_only()),
        None,
        &context,
        &mut DetachedHost,
    );
    assert!(!hero.has_forced_route());
    assert_eq!(hero.move_speed, 5, "the commands did run");
}

#[test]
fn a_repeating_route_stays_armed_after_the_install_pass() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut hero = resting_hero();
    let flags = ROUTE_SKIP | ROUTE_REPEAT;
    hero.start_forced_route(
        forced(flags, next_only()),
        None,
        &context,
        &mut DetachedHost,
    );
    assert!(hero.has_forced_route());
    assert_eq!(hero.move_speed, 5);
}

#[test]
fn an_empty_route_is_cleared_at_once_even_with_repeat() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut hero = resting_hero();
    let flags = ROUTE_SKIP | ROUTE_REPEAT;
    hero.start_forced_route(forced(flags, Vec::new()), None, &context, &mut DetachedHost);
    assert!(!hero.has_forced_route());
}

#[test]
fn an_empty_route_replaces_a_repeating_jump_route_after_the_jump_lands() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut host = DetachedHost;
    let mut hero = resting_hero();
    let jump = forced(ROUTE_SKIP | ROUTE_REPEAT, vec![cmd(route::JUMP, &[0, 0])]);
    hero.start_forced_route(jump, None, &context, &mut host);
    assert!(hero.jump > 0, "the repeating route is in the air");
    // Not a settings-only route: the empty route replaces the running one.
    let empty = forced(ROUTE_SKIP | ROUTE_WAIT, Vec::new());
    hero.start_forced_route(empty, None, &context, &mut host);
    assert!(hero.has_forced_route(), "held until the jump lands");
    assert_eq!(hero.forced_route().map(|r| r.commands.len()), Some(0));
    for _ in 0..40 {
        hero.tick_hero(&context, &mut host);
        if hero.jump == 0 {
            break;
        }
        assert!(hero.has_forced_route(), "still waiting in the air");
    }
    hero.tick_hero(&context, &mut host);
    assert_eq!(hero.jump, 0, "the repeat never jumped again");
    assert!(!hero.has_forced_route());
}

#[test]
fn a_restored_route_index_resumes_the_page_route_where_it_stood() {
    // One command: move speed 1. A fresh event runs it; one restored
    // past it (a save taken at the route's end) does not.
    let route = || vec![cmd(29, &[1])];
    let (event, mut fresh) = walker(2, 2, route(), 0);
    run(&mut fresh, &event, (0, 0), 2);
    assert_eq!((fresh.route_index(), fresh.move_speed), (1, 1));

    let (event, mut resumed) = walker(2, 2, route(), 0);
    let speed = resumed.move_speed;
    resumed.restore_route_index(1);
    assert_eq!(resumed.route_index(), 1);
    run(&mut resumed, &event, (0, 0), 2);
    assert_eq!(resumed.move_speed, speed);
}

#[test]
fn a_route_with_a_step_holds_until_its_last_command_is_consumed() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut hero = resting_hero();
    let mut commands = next_only();
    commands.push(cmd(2, &[]));
    commands.push(cmd(29, &[4]));
    hero.start_forced_route(
        forced(ROUTE_SKIP, commands),
        None,
        &context,
        &mut DetachedHost,
    );
    assert!(hero.body.is_moving, "the pass issued the first step");
    assert!(hero.has_forced_route());
    assert_eq!(hero.move_speed, 5, "the command after the step has not run");
    let mut ticks = 0;
    while hero.has_forced_route() {
        hero.tick_hero(&context, &mut DetachedHost);
        ticks += 1;
        assert!(ticks < 40, "the route never ends");
    }
    assert_eq!((hero.body.tile_x, hero.move_speed), (5, 4));
}

#[test]
fn a_settings_route_installed_mid_step_applies_at_once_and_the_step_route_goes_on() {
    // A settings-only route does not replace the host's tap walk under way:
    // its settings take effect now and the walk finishes.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    let mut hero = resting_hero();
    let walk = forced(ROUTE_SKIP, vec![cmd(2, &[])]);
    hero.force_host_route(walk.clone());
    hero.tick_hero(&context, &mut DetachedHost);
    assert!(hero.body.is_moving);
    let route = forced(ROUTE_SKIP, next_only());
    hero.start_forced_route(route, None, &context, &mut DetachedHost);
    assert_eq!(hero.forced_route(), Some(&walk), "the step route goes on");
    assert_eq!(hero.move_speed, 5, "the settings apply at once");
    for _ in 0..40 {
        hero.tick_hero(&context, &mut DetachedHost);
        if !hero.has_forced_route() {
            break;
        }
    }
    assert!(!hero.has_forced_route());
    assert_eq!(hero.move_speed, 5);
}

fn forced(flags: u8, commands: Vec<RouteCommand>) -> MovementRoute {
    MovementRoute {
        unknown: [3, 3, 3, 0, 3],
        flags,
        commands,
    }
}

#[test]
fn forced_routes_run_first_then_the_page_route_resumes() {
    // The page steps right, then up; a forced route of two steps down
    // arrives during the first step.
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(3, &[])], 0);
    run(&mut actor, &event, (8, 8), 1);
    actor.force_route(forced(ROUTE_SKIP, vec![cmd(0, &[]), cmd(0, &[])]));
    run(&mut actor, &event, (8, 8), 8);
    assert_eq!(at(&actor), (2, 1), "the page's step is finished");
    assert_eq!(
        (actor.body.target_y, actor.body.facing),
        (2, Direction::Down)
    );
    run(&mut actor, &event, (8, 8), 16);
    assert_eq!((at(&actor), actor.body.is_moving), ((2, 3), false));
    assert!(!actor.has_forced_route(), "ended after its last step");
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(
        (actor.body.target_y, actor.body.facing),
        (2, Direction::Up),
        "the page's route goes on where it was"
    );
}

/// A host that reads the variables of the common event a route was issued
/// by: common self 54 / 55 of event 40 hold the tile `(6, 2)`, of any
/// other event (or none) a tile elsewhere.
struct CommonSelfHost;

impl RouteHost for CommonSelfHost {
    fn random(&mut self) -> u32 {
        0
    }

    fn value(&self, raw: i32) -> i32 {
        self.value_in(raw, None)
    }

    fn value_in(&self, raw: i32, common_event: Option<u32>) -> i32 {
        match (raw, common_event) {
            (..=999_999, _) => raw,
            (1_600_054, Some(40)) => 6,
            (1_600_055, Some(40)) => 2,
            (1_600_054, _) => 0,
            (1_600_055, _) => 8,
            _ => 0,
        }
    }

    fn set_value(&mut self, _raw: i32, _value: i32) {}

    fn play_sound(&mut self, _row: i32) {}

    fn character_sprite(&self, _row: i32) -> Option<String> {
        None
    }
}

#[test]
fn approach_position_steps_toward_the_tile_its_variables_hold() {
    // CE 40 steps the hero with `54 [CSelf54, CSelf55]`: the arguments
    // are variable references, not tiles. Read raw, they pointed at a
    // tile far down and right of the map, and the hero walked a diagonal.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let mut host = TestHost::default();
    host.vars.insert(1_600_054, 1);
    host.vars.insert(1_600_055, 8);
    let mut hero = EventActor::hero();
    hero.body.warp(1, 2);
    hero.force_route(forced(
        ROUTE_SKIP,
        vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
    ));
    hero.tick_hero(&context, &mut host);
    assert_eq!(
        (hero.body.target_x, hero.body.target_y),
        (1, 3),
        "straight down, toward (1, 8); the raw arguments pointed right"
    );
}

#[test]
fn approach_position_goes_on_until_the_tile_centre_in_half_tile_steps() {
    // CE 40 reissues the step until the hero's position (in half tiles)
    // is twice the tile it approaches. A half-tile step to the left or
    // up changes the hero's tile one unit before the centre: stopping
    // there leaves it half a tile short.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let mut host = TestHost::default();
    host.vars.insert(1_600_054, 2);
    host.vars.insert(1_600_055, 3);
    let mut hero = EventActor::hero();
    hero.body.warp(3, 4);
    hero.body.step_units = Some(1);
    for _ in 0..60 {
        if !hero.has_forced_route() {
            hero.start_forced_route(
                forced(
                    ROUTE_SKIP,
                    vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
                ),
                None,
                &context,
                &mut host,
            );
        }
        hero.tick_hero(&context, &mut host);
    }
    assert_eq!(hero.position(), HalfPoint::of_tile(2, 3));
}

/// A host whose random value is `0`'s or `1`'s parity, as set.
struct Roll(u32);

impl RouteHost for Roll {
    fn random(&mut self) -> u32 {
        self.0
    }

    fn value(&self, raw: i32) -> i32 {
        if raw < 1_000_000 { raw } else { 0 }
    }

    fn set_value(&mut self, _raw: i32, _value: i32) {}

    fn play_sound(&mut self, _row: i32) {}

    fn character_sprite(&self, _row: i32) -> Option<String> {
        None
    }
}

/// A 9 x 9 open floor with walls on `walls`.
fn walled(walls: &[(i32, i32)]) -> (WolfMap, WolfTileSet) {
    let mut tiles = vec![0; 81];
    for &(x, y) in walls {
        tiles[usize::try_from(y * 9 + x).unwrap()] = 1;
    }
    (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
}

/// The hero after one `54` toward the tile `goal` at `Sys155 ==
/// directions`, on a floor with `walls`.
struct Approach {
    hero: EventActor,
}

fn approach_from(
    hero: EventActor,
    goal: (i32, i32),
    directions: u8,
    flags: u8,
    walls: &[(i32, i32)],
    host: &mut impl RouteHost,
) -> Approach {
    let (m, t) = walled(walls);
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, (8, 8));
    context.settings.directions = directions;
    let mut hero = hero;
    hero.start_forced_route(
        forced(
            flags,
            vec![cmd(route::APPROACH_POSITION, &[goal.0, goal.1])],
        ),
        None,
        &context,
        host,
    );
    Approach { hero }
}

fn hero_on(x: i32, y: i32) -> EventActor {
    let mut hero = EventActor::hero();
    hero.body.warp(x, y);
    hero
}

fn approach(
    from: (i32, i32),
    goal: (i32, i32),
    directions: u8,
    flags: u8,
    walls: &[(i32, i32)],
) -> Approach {
    approach_from(
        hero_on(from.0, from.1),
        goal,
        directions,
        flags,
        walls,
        &mut DetachedHost,
    )
}

impl Approach {
    fn target(&self) -> (i32, i32) {
        (self.hero.body.target_x, self.hero.body.target_y)
    }

    /// Whether the route moved on past its one command.
    fn consumed(&self) -> bool {
        self.hero
            .forced
            .as_ref()
            .is_some_and(|forced| forced.index > 0)
    }
}

#[test]
fn approach_steps_diagonally_in_each_of_the_eight_directions() {
    // Sys155 == 8: any goal off both axes is a diagonal step, whether
    // or not the offsets are equal.
    for (goal, target) in [
        ((1, 5), (1, 5)),
        ((2, 5), (2, 5)),
        ((3, 5), (3, 5)),
        ((1, 6), (1, 6)),
        ((3, 6), (3, 6)),
        ((1, 7), (1, 7)),
        ((2, 7), (2, 7)),
        ((3, 7), (3, 7)),
        ((6, 1), (3, 5)),
        ((0, 8), (1, 7)),
        ((2, 0), (2, 5)),
    ] {
        let call = approach((2, 6), goal, 8, ROUTE_SKIP, &[]);
        assert_eq!(call.target(), target, "toward {goal:?}");
    }
}

#[test]
fn approach_goes_diagonal_then_straight_when_the_offsets_differ() {
    // dx = -4, dy = -2 in half tiles: a diagonal step, then right.
    let (m, t) = walled(&[]);
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, (8, 8));
    context.settings.directions = 8;
    let mut hero = hero_on(2, 6);
    let route = forced(
        ROUTE_SKIP | ROUTE_REPEAT,
        vec![cmd(route::APPROACH_POSITION, &[4, 7])],
    );
    hero.start_forced_route(route, None, &context, &mut DetachedHost);
    let mut path = vec![(hero.body.target_x, hero.body.target_y)];
    for _ in 0..40 {
        hero.tick_hero(&context, &mut DetachedHost);
        let target = (hero.body.target_x, hero.body.target_y);
        if path.last() != Some(&target) {
            path.push(target);
        }
    }
    assert_eq!(path, [(3, 7), (4, 7)]);
}

#[test]
fn a_diagonal_with_a_blocked_corner_neighbour_is_refused() {
    // Up-left from (2, 6): the left neighbour (1, 6) is a wall, so the
    // diagonal to the open (1, 5) is refused; the hero slides up.
    let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(1, 6)]);
    assert_eq!(call.target(), (2, 5));
    assert_eq!(call.hero.last_direction, Some(Direction::Up));
    // The same through the tile above.
    let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(2, 5)]);
    assert_eq!(call.target(), (1, 6), "slides left");
    assert_eq!(call.hero.last_direction, Some(Direction::Left));
}

#[test]
fn a_blocked_diagonal_slides_vertically_unless_that_was_the_last_step() {
    // The diagonal's own tile (1, 5) is a wall.
    let walls = [(1, 5)];
    let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &walls);
    assert_eq!(call.target(), (2, 5), "vertical first");
    let mut hero = hero_on(2, 6);
    hero.last_direction = Some(Direction::Up);
    let call = approach_from(hero, (1, 5), 8, ROUTE_SKIP, &walls, &mut DetachedHost);
    assert_eq!(call.target(), (1, 6), "not into the same wall twice");
    // Nothing open to slide on: the hero stays.
    let call = approach((2, 6), (1, 5), 8, ROUTE_SKIP, &[(1, 5), (1, 6), (2, 5)]);
    assert_eq!(call.target(), (2, 6));
    // When only the vertical part is open it is taken even as the last.
    let mut hero = hero_on(2, 6);
    hero.last_direction = Some(Direction::Up);
    let call = approach_from(
        hero,
        (1, 5),
        8,
        ROUTE_SKIP,
        &[(1, 5), (1, 6)],
        &mut DetachedHost,
    );
    assert_eq!(call.target(), (2, 5));
}

/// `actor` at `(2, 6)` after starting a forced `Move up-left` route with
/// the diagonal `(1, 5)` and the tile above `(2, 5)` walled, so only the
/// left axis `(1, 6)` is open.
fn after_blocked_up_left(mut actor: EventActor) -> EventActor {
    let (m, t) = walled(&[(1, 5), (2, 5)]);
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, (8, 8));
    context.settings.directions = 8;
    actor.body.warp(2, 6);
    let up_left = cmd(route::MOVE_FIRST + 6, &[]);
    actor.start_forced_route(
        forced(ROUTE_SKIP, vec![up_left]),
        None,
        &context,
        &mut DetachedHost,
    );
    actor
}

#[test]
fn the_hero_slides_along_an_open_axis_on_a_blocked_diagonal_move() {
    let hero = after_blocked_up_left(EventActor::hero());
    assert!(hero.diagonal_slide);
    assert_eq!(
        (hero.body.target_x, hero.body.target_y),
        (1, 6),
        "slid left"
    );
}

#[test]
fn a_map_event_does_not_slide_on_a_blocked_diagonal_move() {
    let event = test_event(0, 2, 6, 0, Vec::new());
    let actor = after_blocked_up_left(EventActor::new(&event));
    assert!(!actor.diagonal_slide);
    assert_eq!((actor.body.target_x, actor.body.target_y), (2, 6), "stays");
}

#[test]
fn steps_record_the_last_direction() {
    let call = approach((2, 6), (3, 7), 8, ROUTE_SKIP, &[]);
    assert_eq!(call.hero.last_direction, Some(Direction::DownRight));
    let call = approach((2, 6), (2, 7), 8, ROUTE_SKIP, &[]);
    assert_eq!(call.hero.last_direction, Some(Direction::Down));
    let call = approach((2, 6), (2, 6), 8, ROUTE_SKIP, &[]);
    assert_eq!(call.hero.last_direction, None, "no step");
}

#[test]
fn a_diagonal_step_faces_by_the_sprite_setting_and_the_current_side() {
    let facing_after = |facing, goal: (i32, i32), diagonal_sprites| {
        let (m, t) = walled(&[]);
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.settings = CharacterSettings {
            diagonal_sprites,
            directions: 8,
            ..CharacterSettings::default()
        };
        let mut hero = hero_on(2, 6);
        hero.body.facing = facing;
        hero.start_forced_route(
            forced(
                ROUTE_SKIP,
                vec![cmd(route::APPROACH_POSITION, &[goal.0, goal.1])],
            ),
            None,
            &context,
            &mut DetachedHost,
        );
        hero.body.facing
    };
    use Direction::{Down, DownRight, Left, Right, Up, UpLeft};
    // Diagonal sprites: the diagonal.
    assert_eq!(facing_after(Down, (1, 5), true), UpLeft);
    assert_eq!(facing_after(Down, (3, 7), true), DownRight);
    // Without: the vertical part...
    assert_eq!(facing_after(Down, (1, 5), false), Up);
    assert_eq!(facing_after(Right, (3, 5), false), Up);
    assert_eq!(facing_after(Left, (1, 7), false), Down);
    // ...unless the character faces the opposite side: that side's.
    assert_eq!(facing_after(Right, (1, 5), false), Left);
    assert_eq!(facing_after(Right, (1, 7), false), Left);
    assert_eq!(facing_after(Left, (3, 5), false), Right);
    assert_eq!(facing_after(Left, (3, 7), false), Right);
    assert_eq!(facing_after(Up, (3, 7), false), Down);
}

#[test]
fn a_diagonal_step_does_not_turn_a_fixed_direction() {
    let mut hero = hero_on(2, 6);
    hero.options |= page_options::FIXED_DIRECTION;
    let call = approach_from(hero, (1, 5), 8, ROUTE_SKIP, &[], &mut DetachedHost);
    assert_eq!(call.target(), (1, 5));
    assert_eq!(call.hero.body.facing, Direction::Down);
}

#[test]
fn four_directions_step_along_the_longer_axis_first() {
    // dx = 8, dy = 2: right; dx = 2, dy = 8: up.
    assert_eq!(
        approach((2, 6), (6, 5), 4, ROUTE_SKIP, &[]).target(),
        (3, 6)
    );
    assert_eq!(
        approach((2, 6), (3, 2), 4, ROUTE_SKIP, &[]).target(),
        (2, 5)
    );
    // Never diagonally.
    assert_eq!(
        approach((2, 6), (3, 4), 4, ROUTE_SKIP, &[]).target(),
        (2, 5)
    );
}

#[test]
fn four_directions_use_the_other_axis_when_the_first_is_blocked() {
    // Right is a wall; the goal is also above.
    let call = approach((2, 6), (6, 5), 4, ROUTE_SKIP, &[(3, 6)]);
    assert_eq!(call.target(), (2, 5));
    // On the same row there is no other axis.
    let call = approach((2, 6), (6, 6), 4, ROUTE_SKIP, &[(3, 6)]);
    assert_eq!(call.target(), (2, 6));
    // Vertical first, blocked, then sideways.
    let call = approach((2, 6), (3, 2), 4, ROUTE_SKIP, &[(2, 5)]);
    assert_eq!(call.target(), (3, 6));
}

#[test]
fn four_directions_break_a_tie_by_the_random_parity() {
    // dx = -2, dy = -2: an even roll adds to the horizontal difference
    // (horizontal first), an odd roll to the vertical (vertical first).
    let tie =
        |roll| approach_from(hero_on(2, 6), (3, 7), 4, ROUTE_SKIP, &[], &mut Roll(roll)).target();
    assert_eq!(tie(0), (3, 6));
    assert_eq!(tie(2), (3, 6));
    assert_eq!(tie(1), (2, 7));
    assert_eq!(tie(7), (2, 7));
}

#[test]
fn other_movement_settings_do_not_approach() {
    for directions in [0, 2, 6] {
        let call = approach((2, 6), (6, 5), directions, 0, &[]);
        assert_eq!(call.target(), (2, 6));
        assert!(!call.consumed(), "not done at {directions}");
    }
    let call = approach((2, 6), (6, 5), 6, ROUTE_SKIP, &[]);
    assert!(call.consumed(), "skip consumes it");
}

#[test]
fn arriving_ends_the_command_without_a_step() {
    for directions in [4, 8] {
        let call = approach((2, 6), (2, 6), directions, 0, &[]);
        assert_eq!(call.target(), (2, 6));
        assert!(call.consumed(), "done at {directions}");
    }
}

#[test]
fn a_refused_approach_is_retried_unless_the_route_skips() {
    let walls = [(3, 6)];
    let kept = approach((2, 6), (6, 6), 4, 0, &walls);
    assert!(!kept.consumed(), "retried next frame");
    let kept = approach((2, 6), (6, 6), 8, 0, &walls);
    assert!(!kept.consumed(), "retried next frame");
    let spent = approach((2, 6), (6, 6), 8, ROUTE_SKIP, &walls);
    assert!(spent.consumed(), "flags 2 consume it");
    let stepped = approach((2, 6), (6, 6), 8, 0, &[]);
    assert!(stepped.hero.body.is_moving);
    assert!(stepped.consumed(), "the step took");
}

#[test]
fn auto_move_loops_round_the_map_only_from_version_3730() {
    // On a 9-wide looping map, Auto Move from tile 0 to tile 8 steps
    // left over the edge; a game adjusted below 373 plans without the
    // loop and walks right.
    let facing = |adjusted_version, loops| {
        let (m, t) = walled(&[]);
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.map_loop = loops;
        context.compat =
            CompatProfile::from_adjusted_version(adjusted_version, V230_GAME_DAT_FOOTER);
        let mut hero = hero_on(0, 4);
        hero.start_forced_route(
            forced(ROUTE_SKIP, vec![cmd(route::AUTO_MOVE_POSITION, &[8, 4])]),
            None,
            &context,
            &mut DetachedHost,
        );
        hero.body.facing
    };
    assert_eq!(facing(373, (true, false)), Direction::Left);
    assert_eq!(
        facing(LATEST_ADJUSTED_VERSION, (true, false)),
        Direction::Left
    );
    assert_eq!(facing(372, (true, false)), Direction::Right, "no loop");
    assert_eq!(facing(373, (false, false)), Direction::Right);
}

#[test]
fn a_looping_axis_approaches_by_the_shorter_way() {
    // On a 9-wide map, from tile 0 to tile 8 is one tile to the left.
    let facing = |loops| {
        let (m, t) = walled(&[]);
        let tiles = MapCollision::new(&m, &t);
        let mut context = context(&tiles, (8, 8));
        context.settings.directions = 8;
        context.map_loop = loops;
        let mut hero = hero_on(0, 4);
        hero.start_forced_route(
            forced(ROUTE_SKIP, vec![cmd(route::APPROACH_POSITION, &[8, 4])]),
            None,
            &context,
            &mut DetachedHost,
        );
        hero.body.facing
    };
    assert_eq!(facing((false, false)), Direction::Right);
    assert_eq!(facing((true, false)), Direction::Left);
    assert_eq!(facing((false, true)), Direction::Right, "the other axis");
}

#[test]
fn speed_and_frequency_commands_read_their_variable_arguments() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let mut host = TestHost::default();
    host.vars.insert(1_600_054, 5);
    let mut hero = EventActor::hero();
    let route = forced(
        ROUTE_SKIP,
        vec![
            cmd(route::SET_MOVE_SPEED, &[1_600_054]),
            cmd(route::SET_MOVE_FREQUENCY, &[1_600_054]),
            cmd(route::SET_ANIMATION_FREQUENCY, &[1_600_054]),
        ],
    );
    hero.start_forced_route(route, None, &context, &mut host);
    assert_eq!(
        (
            hero.move_speed,
            hero.move_frequency,
            hero.animation_frequency
        ),
        (5, 5, 5)
    );
}

#[test]
fn auto_move_to_position_walks_to_the_tile_its_variables_hold() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let mut host = TestHost::default();
    host.vars.insert(1_600_054, 1);
    host.vars.insert(1_600_055, 8);
    let mut hero = EventActor::hero();
    hero.body.warp(1, 2);
    hero.force_route(forced(
        ROUTE_SKIP,
        vec![cmd(route::AUTO_MOVE_POSITION, &[1_600_054, 1_600_055])],
    ));
    for _ in 0..120 {
        hero.tick_hero(&context, &mut host);
    }
    assert_eq!((hero.body.tile_x, hero.body.tile_y), (1, 8));
}

#[test]
fn a_forced_route_reads_variables_as_the_common_event_that_issued_it() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let walk = |origin: Option<u32>| {
        let mut hero = EventActor::hero();
        hero.body.warp(1, 2);
        hero.start_forced_route(
            forced(
                ROUTE_SKIP,
                vec![cmd(route::APPROACH_POSITION, &[1_600_054, 1_600_055])],
            ),
            origin,
            &context,
            &mut CommonSelfHost,
        );
        (hero.body.target_x, hero.body.target_y)
    };
    assert_eq!(walk(Some(40)), (2, 2), "event 40's tile (6, 2): right");
    assert_eq!(walk(Some(7)), (1, 3), "another event's tile (0, 8): down");
    assert_eq!(walk(None), (1, 3), "no common event: the same");
}

#[test]
fn a_pass_through_character_steps_over_walls_but_not_off_the_map() {
    // The v2 game's prologue walks the hero through a blocked tile with
    // route command 38 (pass-through on): only the map's edge refuses
    // the step.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (3, 4));
    let walk = |commands: Vec<RouteCommand>, from: (i32, i32)| {
        let mut hero = EventActor::hero();
        hero.body.warp(from.0, from.1);
        hero.force_route(forced(ROUTE_SKIP, commands));
        for _ in 0..40 {
            hero.tick_hero(&context, &mut DetachedHost);
        }
        (hero.body.tile_x, hero.body.tile_y)
    };
    // Right into the wall at (4, 4): refused, then allowed.
    assert_eq!(walk(vec![cmd(2, &[])], (3, 4)), (3, 4));
    assert_eq!(walk(vec![cmd(38, &[]), cmd(2, &[])], (3, 4)), (4, 4));
    // Pass-through off again (39) before the step.
    assert_eq!(
        walk(vec![cmd(38, &[]), cmd(39, &[]), cmd(2, &[])], (3, 4)),
        (3, 4)
    );
    // The edge of the 9 x 9 map still stops it.
    assert_eq!(walk(vec![cmd(38, &[]), cmd(2, &[])], (8, 0)), (8, 0));
    assert_eq!(walk(vec![cmd(38, &[]), cmd(3, &[])], (0, 0)), (0, 0));
}

#[test]
fn forced_routes_run_on_any_page_and_repeat() {
    let (mut event, mut actor) = walker(1, 1, Vec::new(), 0);
    event.pages[0].move_type = 0;
    actor.force_route(forced(ROUTE_REPEAT, vec![cmd(2, &[]), cmd(1, &[])]));
    run(&mut actor, &event, (8, 8), 9);
    assert_eq!(at(&actor), (2, 1));
    run(&mut actor, &event, (8, 8), 40);
    assert!(actor.has_forced_route(), "a repeating route never ends");
    // Forced routes need no page: the hero's.
    let mut hero = EventActor::hero();
    hero.body.warp(4, 6);
    hero.force_route(forced(ROUTE_SKIP, vec![cmd(29, &[5]), cmd(22, &[])]));
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (4, 6));
    for _ in 0..3 {
        hero.tick_hero(&context, &mut DetachedHost);
    }
    assert_eq!((hero.move_speed, hero.body.facing), (5, Direction::Left));
    assert!(!hero.has_forced_route());
}

#[test]
fn non_custom_pages_stand_still() {
    let (mut event, mut actor) = walker(1, 1, vec![cmd(2, &[])], ROUTE_REPEAT);
    event.pages[0].move_type = 0;
    run(&mut actor, &event, (8, 8), 30);
    assert_eq!((at(&actor), actor.body.is_moving), ((1, 1), false));
}

#[test]
fn a_new_page_restarts_from_its_settings() {
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
    run(&mut actor, &event, (8, 8), 9);
    assert_eq!(at(&actor), (2, 1));
    actor.show_page(None, None);
    actor.show_page(Some(0), event.pages.first());
    assert_eq!(actor.body.facing, Direction::Down, "the page's direction");
    run(&mut actor, &event, (8, 8), 9);
    assert_eq!(at(&actor), (3, 1), "the route ran again from the start");
}

#[test]
fn a_stepping_actor_occupies_only_the_tile_it_steps_to() {
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
    assert_eq!(actor.occupied_tile(), (1, 1));
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.occupied_tile(), (2, 1));
}

#[test]
fn walking_and_idle_columns() {
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000]), cmd(2, &[])], 0);
    let page = &event.pages[0];
    // Standing with idle animation: the neutral pattern first.
    assert_eq!(actor.sheet_column(), 1);
    // Walking with walk animation: the walk cycle.
    actor.body.is_moving = true;
    assert_eq!(actor.sheet_column(), actor.body.animation_column());
    actor.body.is_moving = false;
    // Neither animation: the page's frame.
    actor.options = 0;
    assert_eq!(actor.sheet_column(), usize::from(page.frame));
}

#[test]
fn a_new_event_actor_starts_with_walk_animation_on() {
    let actor = EventActor::new(&test_event(0, 1, 1, 0, Vec::new()));
    assert!(actor.has_option(page_options::WALK_ANIMATION));
    assert_eq!(actor.animation_frequency, 2);
    assert_eq!(actor.body.animation_frequency, 2);
}

#[test]
fn a_page_less_event_idle_animates_every_fourteen_ticks() {
    let mut actor = EventActor::new(&test_event(0, 1, 1, 0, Vec::new()));
    actor.show_page(None, None);
    actor.options |= page_options::IDLE_ANIMATION;
    // 0.75 a tick passes frequency 2's threshold 10 on the 14th.
    let changes: Vec<usize> = (1..=56)
        .filter(|_| {
            let before = actor.sheet_column();
            actor.tick_without_world(None, false, 1);
            actor.sheet_column() != before
        })
        .collect();
    assert_eq!(changes, [14, 28, 42, 56]);
}

#[test]
fn a_page_less_event_with_a_sprite_animates_along_a_move_route() {
    let mut actor = EventActor::new(&test_event(0, 0, 1, 0, Vec::new()));
    actor.show_page(None, None);
    actor.sprite = Some("CharaChip/Npc.png".to_owned());
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    // Command 201's setter: eight steps right, 8 ticks each. The cycle
    // takes its next pattern every 11 ticks of unbroken walking.
    let route = forced(0, vec![cmd(2, &[]); 8]);
    actor.start_forced_route(route, None, &context, &mut DetachedHost);
    let columns: Vec<usize> = (0..64)
        .map(|_| {
            actor.tick_forced(&context, &mut DetachedHost);
            actor.sheet_column()
        })
        .collect();
    assert!(columns.contains(&0), "{columns:?}");
    assert!(columns.contains(&2), "{columns:?}");
}

/// The sheet columns of `actor` after each of `ticks` ticks.
fn idle_columns(actor: &mut EventActor, event: &WolfMapEvent, ticks: usize) -> Vec<usize> {
    (0..ticks)
        .map(|_| {
            run(actor, event, (8, 8), 1);
            actor.sheet_column()
        })
        .collect()
}

#[test]
fn idle_animation_steps_to_pattern_two_first() {
    // Frequency 3: threshold 16, passed once 22 ticks add 0.75 each
    // (16.5), and the accumulator starts over after each step.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
    let columns = idle_columns(&mut actor, &event, 88);
    let changes: Vec<(usize, usize)> = columns
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] != pair[1])
        .map(|(tick, pair)| (tick + 2, pair[1]))
        .collect();
    // Tick numbers are 1-based; neutral, right foot, neutral, left foot,
    // neutral.
    assert_eq!(changes, [(22, 2), (44, 1), (66, 0), (88, 1)]);
}

#[test]
fn a_resting_frame_of_zero_still_cycles_all_three_columns() {
    // The Sample Game's Inn Cat rests on column 0 yet breathes through
    // 1, 2, 1, 0: the idle cycle is anchored on the neutral column.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
    actor.pattern = 0;
    let columns = idle_columns(&mut actor, &event, 120);
    assert!(columns.contains(&2), "{columns:?}");
    assert!(columns.contains(&0), "{columns:?}");
}

#[test]
fn idle_animation_threshold_follows_the_frequency() {
    // (frequency, ticks of 0.75 to pass its threshold 0 / 6 / 10 / 16 /
    // 24 / 60 / 84 strictly).
    let ticks = [(0, 1), (1, 9), (2, 14), (3, 22), (4, 33), (5, 81), (6, 113)];
    for (frequency, ticks) in ticks {
        let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
        actor.animation_frequency = frequency;
        let columns = idle_columns(&mut actor, &event, ticks);
        assert_eq!(columns[ticks - 1], 2, "frequency {frequency}");
        if ticks > 1 {
            assert_eq!(columns[ticks - 2], 1, "frequency {frequency}");
        }
    }
    // Out-of-range frequencies clamp to the slowest.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
    actor.animation_frequency = 200;
    assert_eq!(idle_columns(&mut actor, &event, 113).pop(), Some(2));
}

#[test]
fn idle_animation_threshold_follows_the_pattern_count() {
    // Ticks of 0.75 to pass each frequency's threshold, 3-pattern then 5-pattern sheets.
    let tables = [
        (3, [1, 9, 14, 22, 33, 81, 113]),
        (5, [1, 5, 7, 11, 17, 54, 85]),
    ];
    for (count, expected) in tables {
        for (frequency, ticks) in (0..=6_u8).zip(expected) {
            let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
            actor.body.pattern_count = count;
            actor.animation_frequency = frequency;
            let mut taken = 0;
            while actor.body.cycle_index == 0 {
                run(&mut actor, &event, (8, 8), 1);
                taken += 1;
            }
            assert_eq!(taken, ticks, "{count} patterns, frequency {frequency}");
        }
    }
}

#[test]
fn idle_animation_off_resets_and_restarts_from_neutral() {
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[1000])], 0);
    actor.animation_frequency = 2;
    run(&mut actor, &event, (8, 8), 14);
    assert_eq!(actor.sheet_column(), 2);
    actor.options &= !page_options::IDLE_ANIMATION;
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.sheet_column(), 1, "back to the base pattern");
    // On again: the accumulator and the cycle start from zero.
    actor.options |= page_options::IDLE_ANIMATION;
    run(&mut actor, &event, (8, 8), 13);
    assert_eq!(actor.sheet_column(), 1);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.sheet_column(), 2);
}

#[test]
fn route_option_off_resets_the_idle_cycle() {
    // Idle on, 14 ticks to pattern 2, then Option Off (33).
    let route = vec![cmd(47, &[20]), cmd(33, &[]), cmd(47, &[1000])];
    let (event, mut actor) = walker(1, 1, route, 0);
    actor.animation_frequency = 2;
    run(&mut actor, &event, (8, 8), 18);
    assert_eq!(actor.sheet_column(), 2);
    run(&mut actor, &event, (8, 8), 10);
    assert!(!actor.has_option(page_options::IDLE_ANIMATION));
    assert_eq!(actor.sheet_column(), 1);
}

#[test]
fn route_toggled_idle_animation_breathes_from_its_own_start() {
    // Event 12 of the v2 game's nursery (rabbit): idle off, move
    // frequency 3 (the route starts once the rest timer passes 180),
    // WAIT 50, Option On, WAIT 50, Option Off.
    let route = vec![cmd(47, &[50]), cmd(32, &[]), cmd(47, &[50]), cmd(33, &[])];
    let (event, mut actor) = walker(1, 1, route, 0);
    actor.options = 0x24;
    actor.animation_frequency = 2;
    actor.move_frequency = 3;
    let columns = idle_columns(&mut actor, &event, 300);
    assert_eq!(columns[240], 1, "idle animation still off or just on");
    assert_eq!(columns[250], 2, "first step is pattern 2");
    assert_eq!(columns[255], 2, "held for one more interval");
    assert_eq!(columns[299], 1, "idle animation off again");
}

/// The sheet columns drawn while the actor is stepping, each once per
/// run of equal columns.
fn walk_columns(actor: &mut EventActor, event: &WolfMapEvent, ticks: usize) -> Vec<usize> {
    let mut columns = Vec::new();
    for _ in 0..ticks {
        run(actor, event, (8, 8), 1);
        if actor.body.is_moving && columns.last() != Some(&actor.sheet_column()) {
            columns.push(actor.sheet_column());
        }
    }
    columns
}

#[test]
fn walk_animation_runs_on_across_consecutive_steps() {
    // Move speed 3 is 8 ticks a step; frequency 2 passes its threshold
    // 10 on the 11th tick of walking, so the cycle only moves on if a
    // step's arrival leaves it alone.
    let route = vec![cmd(2, &[]); 6];
    let (event, mut actor) = walker(1, 1, route, 0);
    actor.options = page_options::WALK_ANIMATION;
    actor.animation_frequency = 2;
    actor.body.animation_frequency = 2;
    let columns = walk_columns(&mut actor, &event, 48);
    assert_eq!(columns, [1, 2, 1, 0, 1]);
    assert!(at(&actor).0 >= 6, "steps run back to back");
}

#[test]
fn walk_animation_returns_to_neutral_after_resting_two_frames() {
    let (event, mut actor) = walker(1, 1, vec![cmd(2, &[]), cmd(2, &[]), cmd(47, &[1000])], 0);
    actor.options = page_options::WALK_ANIMATION;
    actor.animation_frequency = 2;
    actor.body.animation_frequency = 2;
    // One frame between the steps does not count as walking.
    let columns = walk_columns(&mut actor, &event, 12);
    assert_eq!(columns, [1, 2], "right foot after 11 ticks of walking");
    run(&mut actor, &event, (8, 8), 20);
    assert!(!actor.body.is_moving);
    assert_eq!(actor.body.cycle_index, 0);
    assert_eq!(actor.sheet_column(), 1);
}

#[test]
fn a_page_and_its_route_set_the_walk_animation_frequency() {
    let (event, mut actor) = walker(1, 1, vec![cmd(31, &[5]), cmd(47, &[1000])], 0);
    assert_eq!(actor.body.animation_frequency, 3, "the page's");
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.animation_frequency, 5);
    assert_eq!(actor.body.animation_frequency, 5, "the route command's");
}

/// A [`RouteHost`] whose random values, variables, sounds and sprites
/// a test sets and reads.
#[derive(Default)]
struct TestHost {
    /// Random values handed out in order, then 0.
    rolls: Vec<u32>,
    vars: std::collections::HashMap<i32, i32>,
    sounds: Vec<i32>,
}

impl RouteHost for TestHost {
    fn random(&mut self) -> u32 {
        if self.rolls.is_empty() {
            0
        } else {
            self.rolls.remove(0)
        }
    }

    fn value(&self, raw: i32) -> i32 {
        if raw < 1_000_000 {
            raw
        } else {
            self.vars.get(&raw).copied().unwrap_or(0)
        }
    }

    fn set_value(&mut self, raw: i32, value: i32) {
        self.vars.insert(raw, value);
    }

    fn play_sound(&mut self, row: i32) {
        self.sounds.push(row);
    }

    /// Row 2 is `CharaChip/New.png`; the others have none.
    fn character_sprite(&self, row: i32) -> Option<String> {
        (row == 2).then(|| "CharaChip/New.png".to_owned())
    }
}

/// Ticks `actor` `ticks` times with `settings`, the hero at `hero`.
fn run_settings(
    actor: &mut EventActor,
    event: &WolfMapEvent,
    hero: (i32, i32),
    settings: CharacterSettings,
    ticks: usize,
    host: &mut TestHost,
) {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = RouteContext {
        settings,
        ..context(&tiles, hero)
    };
    for _ in 0..ticks {
        actor.tick(&event.pages[0], &context, host, true);
    }
}

const EIGHT: CharacterSettings = CharacterSettings {
    diagonal_sprites: true,
    directions: 8,
    pattern_count: 3,
};
const V1: i32 = 2_000_001;
const V2: i32 = 2_000_002;

#[test]
fn instant_commands_run_in_one_frame_up_to_a_move() {
    // each moves the index on and runs the next command.
    let route = vec![
        cmd(28, &[V1, 5]),
        cmd(55, &[V1, 3]),
        cmd(28, &[V2, V1]),
        cmd(45, &[300]),
        cmd(44, &[2]),
        cmd(46, &[1]),
        cmd(58, &[12]),
        cmd(51, &[]),
        cmd(49, &[]),
        cmd(2, &[]),
        cmd(45, &[-4]),
    ];
    let (event, mut actor) = walker(1, 1, route, 0);
    let mut host = TestHost::default();
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert_eq!(
        (host.vars[&V1], host.vars[&V2]),
        (8, 8),
        "set, add, by reference"
    );
    assert_eq!(actor.opacity, 255, "clamped");
    assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/New.png");
    assert_eq!(host.sounds, [1]);
    assert_eq!((actor.height, actor.pattern, actor.step_units), (12, 1, 2));
    assert_eq!(
        (actor.body.is_moving, actor.body.facing),
        (true, Direction::Right),
        "the move ends the frame"
    );
    run_with(&mut actor, &event, (8, 8), 8, &mut host);
    assert_eq!(actor.opacity, 0, "after the step: clamped up to 0");
    // Pattern 4 and 5 are columns 3 and 4; a sprite row without a file
    // keeps the sprite.
    let (event, mut actor) = walker(1, 1, vec![cmd(57, &[]), cmd(44, &[9])], 0);
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert_eq!(actor.pattern, 4);
    assert_eq!(
        actor.sheet_column(),
        1,
        "the page's idle animation still runs"
    );
    actor.options = 0;
    assert_eq!(actor.sheet_column(), 4);
    assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/Npc.png");
}

#[test]
fn a_wait_ends_the_chain() {
    // "Wait 3" stops the frame; the opacity changes three frames later.
    let (event, mut actor) = walker(1, 1, vec![cmd(47, &[V1]), cmd(45, &[10])], 0);
    let mut host = TestHost::default();
    host.vars.insert(V1, 3);
    run_with(&mut actor, &event, (8, 8), 3, &mut host);
    assert_eq!(actor.opacity, 255);
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert_eq!(actor.opacity, 10);
}

#[test]
fn random_moves_follow_the_roll_and_the_direction_setting() {
    // Eight directions: `roll & 7`, 5 is down-right.
    let (event, mut actor) = walker(1, 1, vec![cmd(16, &[])], 0);
    let mut host = TestHost {
        rolls: vec![5],
        ..TestHost::default()
    };
    run_settings(&mut actor, &event, (8, 8), EIGHT, 1, &mut host);
    assert_eq!(
        (actor.body.target_x, actor.body.target_y, actor.body.facing),
        (2, 2, Direction::DownRight)
    );
    // Four directions: `roll & 3`, 5 & 3 = 1 is left.
    let (event, mut actor) = walker(3, 3, vec![cmd(16, &[])], 0);
    let mut host = TestHost {
        rolls: vec![5],
        ..TestHost::default()
    };
    let four = CharacterSettings::default();
    run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
    assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
    // Blocked (right into the wall at (4, 4)): tried again with a new
    // roll on the next frame, unless skipped.
    let (event, mut actor) = walker(3, 4, vec![cmd(16, &[]), cmd(47, &[50])], 0);
    let mut host = TestHost {
        rolls: vec![2, 3],
        ..TestHost::default()
    };
    run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
    assert!(!actor.body.is_moving, "refused");
    run_settings(&mut actor, &event, (8, 8), four, 1, &mut host);
    assert_eq!(actor.body.target_y, 3, "the next roll: up");
    // Any other setting moves nowhere: retried, or dropped with "Skip".
    let none = CharacterSettings {
        directions: 0,
        ..four
    };
    let (event, mut actor) = walker(1, 1, vec![cmd(16, &[]), cmd(45, &[7])], ROUTE_SKIP);
    run_settings(
        &mut actor,
        &event,
        (8, 8),
        none,
        1,
        &mut TestHost::default(),
    );
    assert_eq!((actor.body.is_moving, actor.opacity), (false, 255));
    run_settings(
        &mut actor,
        &event,
        (8, 8),
        none,
        1,
        &mut TestHost::default(),
    );
    assert_eq!(actor.opacity, 7, "skipped, then the next command");
}

#[test]
fn random_turns_and_faces() {
    // 24: bit 0 set turns as 23, clear as 22.
    let facing_after = |route: Vec<RouteCommand>, rolls: Vec<u32>| {
        let (event, mut actor) = walker(1, 1, route, 0);
        let mut host = TestHost {
            rolls,
            ..TestHost::default()
        };
        run_settings(&mut actor, &event, (8, 8), EIGHT, 1, &mut host);
        actor.body.facing
    };
    let left = facing_after(vec![cmd(23, &[])], vec![]);
    let right = facing_after(vec![cmd(22, &[])], vec![]);
    assert_eq!(facing_after(vec![cmd(24, &[])], vec![3]), left);
    assert_eq!(facing_after(vec![cmd(24, &[])], vec![4]), right);
    // 25: up, right, left, down, then the diagonals.
    for (roll, facing) in [
        (0, Direction::Up),
        (1, Direction::Right),
        (2, Direction::Left),
        (3, Direction::Down),
        (12, Direction::DownLeft),
        (7, Direction::UpRight),
    ] {
        assert_eq!(
            facing_after(vec![cmd(25, &[])], vec![roll]),
            facing,
            "{roll}"
        );
    }
    // Without diagonal sprites a diagonal falls back to a straight
    // facing; with four directions only `roll & 3` counts.
    assert_eq!(
        random_facing(6, 8, Direction::Down, false),
        Some(Direction::Up)
    );
    assert_eq!(
        random_facing(6, 8, Direction::Right, false),
        Some(Direction::Left)
    );
    assert_eq!(
        random_facing(5, 8, Direction::Left, false),
        Some(Direction::Right)
    );
    assert_eq!(
        random_facing(7, 4, Direction::Down, true),
        Some(Direction::Down)
    );
    assert_eq!(random_facing(7, 0, Direction::Down, true), None);
    // A fixed direction keeps its facing.
    let fixed = facing_after(vec![cmd(36, &[]), cmd(25, &[])], vec![0]);
    assert_eq!(fixed, Direction::Down);
}

#[test]
fn facing_the_hero_has_a_diagonal_band() {
    // offsets in half tiles from the event at (4, 6).
    let facing = |hero: (i32, i32), diagonal: bool, from: Direction| {
        let (event, mut actor) = walker(4, 6, Vec::new(), 0);
        let _ = event;
        actor.body.facing = from;
        actor.face_toward(HalfPoint::of_tile(hero.0, hero.1), diagonal);
        actor.body.facing
    };
    let down = Direction::Down;
    assert_eq!(facing((2, 5), true, down), Direction::UpLeft, "4 by 2");
    assert_eq!(
        facing((1, 5), true, down),
        Direction::UpLeft,
        "6 by 2: still"
    );
    assert_eq!(
        facing((0, 5), true, down),
        Direction::Left,
        "8 by 2: straight"
    );
    assert_eq!(facing((5, 8), true, down), Direction::DownRight);
    assert_eq!(facing((4, 3), true, down), Direction::Up);
    assert_eq!(
        facing((4, 6), true, Direction::Left),
        Direction::Left,
        "same place"
    );
    // Without diagonal sprites: vertical, or sideways when facing away.
    assert_eq!(facing((2, 5), false, down), Direction::Up);
    assert_eq!(facing((2, 5), false, Direction::Right), Direction::Left);
    assert_eq!(facing((6, 8), false, Direction::Left), Direction::Right);
    assert_eq!(facing((6, 8), false, Direction::Up), Direction::Down);
    // Route command 26 uses it.
    let (event, mut actor) = walker(4, 6, vec![cmd(26, &[])], 0);
    run_settings(
        &mut actor,
        &event,
        (2, 5),
        EIGHT,
        1,
        &mut TestHost::default(),
    );
    assert_eq!(actor.body.facing, Direction::UpLeft);
}

#[test]
fn jumps_to_a_position() {
    // 62: from (2, 4) to (5, 3) is 6 right and 2 up in
    // half tiles: facing right, isqrt(40) = 6, 2 * ((6 - 3 + 15) / 2) =
    // 18 frames. Arguments are references.
    let (event, mut actor) = walker(2, 4, vec![cmd(62, &[V1, 3])], 0);
    let mut host = TestHost::default();
    host.vars.insert(V1, 5);
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert_eq!(
        (at(&actor), actor.body.facing, actor.jump),
        ((5, 3), Direction::Right, 18)
    );
    // Onto the wall at (4, 4): turned, not moved, tried again.
    let (event, mut actor) = walker(4, 6, vec![cmd(62, &[4, 4]), cmd(45, &[1])], 0);
    run(&mut actor, &event, (8, 8), 3);
    assert_eq!(
        (at(&actor), actor.body.facing, actor.opacity),
        ((4, 6), Direction::Up, 255)
    );
    // In place: no turn, a jump of 2 * ((0 - 3 + 15) / 2) = 12 frames.
    let (event, mut actor) = walker(1, 1, vec![cmd(62, &[1, 1])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!((at(&actor), actor.jump), ((1, 1), 12));
}

/// Where `walker`'s first route command after `setup` leaves it, with an
/// optional solid character (the hero when `is_hero`) standing on tile (4, 2).
fn jump_past_occupant(
    start: (i32, i32),
    setup: &[u8],
    jump: RouteCommand,
    occupant: Option<bool>,
) -> (i32, i32) {
    let mut route: Vec<RouteCommand> = setup.iter().map(|&id| cmd(id, &[])).collect();
    route.push(jump);
    let (event, mut actor) = walker(start.0, start.1, route, 0);
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let occupants: Vec<Occupant> = occupant
        .map(|is_hero| Occupant {
            at: HalfPoint::of_tile(4, 2),
            full_hitbox: false,
            has_graphic: true,
            is_hero,
        })
        .into_iter()
        .collect();
    let world = UnitOccupants {
        world: &tiles,
        occupants: &occupants,
        mover_is_hero: false,
        mover_has_graphic: true,
    };
    let context = RouteContext {
        map: &tiles,
        world: &world,
        leader: (8, 8),
        hero: HalfPoint::of_tile(8, 8),
        settings: CharacterSettings::default(),
        map_loop: (false, false),
        compat: CompatProfile::latest(),
        entities: &[],
        frame_step: 1,
        tile_size: 32,
        followers: &[],
    };
    for _ in 0..=setup.len() {
        actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
    }
    at(&actor)
}

#[test]
fn pass_through_jumps_land_on_walls_and_characters() {
    // 49: full-tile steps; 38: pass-through on. The wall is at (4, 4).
    let wall = || cmd(21, &[0, 2]);
    assert_eq!(jump_past_occupant((4, 2), &[49], wall(), None), (4, 2));
    assert_eq!(jump_past_occupant((4, 2), &[49, 38], wall(), None), (4, 4));
    let onto_occupant = || cmd(21, &[2, 0]);
    for is_hero in [false, true] {
        let occupant = Some(is_hero);
        assert_eq!(
            jump_past_occupant((2, 2), &[49], onto_occupant(), occupant),
            (2, 2)
        );
        assert_eq!(
            jump_past_occupant((2, 2), &[49, 38], onto_occupant(), occupant),
            (4, 2)
        );
    }
}

#[test]
fn pass_through_jumps_to_a_position_land_on_walls_and_characters() {
    assert_eq!(
        jump_past_occupant((4, 6), &[38], cmd(62, &[4, 4]), None),
        (4, 4)
    );
    assert_eq!(
        jump_past_occupant((2, 2), &[38], cmd(62, &[4, 2]), Some(false)),
        (4, 2)
    );
}

#[test]
fn pass_through_jumps_still_refuse_to_land_off_the_map() {
    assert_eq!(
        jump_past_occupant((1, 1), &[49, 38], cmd(21, &[-2, 0]), None),
        (1, 1)
    );
    assert_eq!(
        jump_past_occupant((1, 1), &[38], cmd(62, &[9, 1]), None),
        (1, 1)
    );
}

#[test]
fn step_units_lengthen_jumps() {
    // 49 makes a step two units: "Jump 1 right" covers
    // isqrt(4) = 2 units, 2 * ((2 - 3 + 15) / 2) = 14 frames, not 12.
    let (event, mut actor) = walker(1, 1, vec![cmd(49, &[]), cmd(21, &[1, 0])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!((at(&actor), actor.jump), ((2, 1), 14));
    let (event, mut actor) = walker(1, 1, vec![cmd(48, &[]), cmd(21, &[1, 0])], 0);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.jump, 12);
}

/// Under `StepUnit::Whole` the host clears `body.step_units`, so a route jump counts whole tiles
/// (2 half tiles each), while `HALF_TILE_STEPS` (48) brings the half-tile unit back.
#[test]
fn route_jump_counts_whole_tiles_when_the_body_has_no_step_units() {
    let (event, mut actor) = walker(1, 6, vec![cmd(21, &[0, -1])], 0);
    actor.body.step_units = None;
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(at(&actor), (1, 5));
    let (event, mut actor) = walker(1, 6, vec![cmd(21, &[0, -2])], 0);
    actor.body.step_units = None;
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(at(&actor), (1, 4));
    // After 48 the unit is one half tile again: "Jump 0, -2" is one tile.
    let (event, mut actor) = walker(1, 6, vec![cmd(48, &[]), cmd(21, &[0, -2])], 0);
    actor.body.step_units = None;
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(at(&actor), (1, 5));
}

#[test]
fn a_new_page_resets_the_route_state() {
    let (mut event, mut actor) = walker(
        1,
        1,
        vec![cmd(45, &[9]), cmd(44, &[2]), cmd(50, &[]), cmd(49, &[])],
        0,
    );
    run_with(&mut actor, &event, (8, 8), 1, &mut TestHost::default());
    assert_eq!((actor.opacity, actor.pattern, actor.step_units), (9, 0, 2));
    assert!(actor.sprite.is_some());
    event.pages[0].opacity = 128;
    actor.show_page(None, None);
    actor.show_page(Some(0), event.pages.first());
    assert_eq!(
        (actor.opacity, actor.pattern, actor.step_units),
        (128, 1, 1)
    );
    assert_eq!(actor.sprite, None);
}

/// A page shown after the load that changes the half-tile shift carries a moved event's body
/// by the change of the shift, on both axes and in both directions (a mutation run found the
/// vertical sign unchecked: the first page had no shift, so a wrong sign gave the same answer).
#[test]
fn a_page_that_changes_the_shift_carries_a_moved_events_body_with_it() {
    let (event, mut actor) = walker(2, 2, Vec::new(), 0);
    let mut shifted = event.pages[0].clone();
    shifted.flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
    let mut plain = event.pages[0].clone();
    plain.flags &= !(page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT);
    // From a shifted page (shift != 0) to a plain one (shift 0), then back again.
    actor.show_page(None, None);
    actor.show_page(Some(1), Some(&shifted));
    actor.move_to(HalfPoint::of_tile(5, 6));
    for (index, page) in [(2, &plain), (1, &shifted)] {
        let (shift_before, body_before) = (actor.shift, actor.body.position());
        actor.show_page(None, None);
        actor.show_page(Some(index), Some(page));
        assert_ne!(actor.shift, shift_before, "the page changes the shift");
        let (dx, dy) = (
            actor.shift.0 - shift_before.0,
            actor.shift.1 - shift_before.1,
        );
        let body = actor.body.position();
        assert_eq!(
            (body.x - body_before.x, body.y - body_before.y),
            (dx, dy),
            "page {index}"
        );
    }
}

#[test]
fn a_shown_page_brings_its_shadow_and_a_page_less_event_has_none() {
    let (event, mut actor) = walker(2, 2, Vec::new(), 0);
    let mut shadowed = event.pages[0].clone();
    shadowed.shadow_graphic = 3;
    let mut other = event.pages[0].clone();
    other.shadow_graphic = 255;
    actor.show_page(Some(1), Some(&shadowed));
    assert_eq!(actor.shadow, 3);
    // A character variable write changes the byte until another page shows.
    actor.shadow = 9;
    actor.show_page(Some(1), Some(&shadowed));
    assert_eq!(actor.shadow, 9, "the same page changes nothing");
    actor.show_page(Some(2), Some(&other));
    assert_eq!(actor.shadow, 255);
    actor.show_page(None, None);
    assert_eq!(actor.shadow, 0);
}

#[test]
fn losing_the_page_drops_a_live_sheet_but_staying_page_less_keeps_it() {
    let (event, mut actor) = walker(2, 2, Vec::new(), 0);
    actor.show_page(Some(0), event.pages.first());
    actor.sprite = Some("CharaChip/Npc.png".to_owned());
    actor.show_page(None, None);
    assert_eq!(actor.sprite, None, "a page going away takes the sheet");
    // A route sets a sheet on the page-less event; it stays while no page shows.
    actor.sprite = Some("CharaChip/Npc.png".to_owned());
    actor.show_page(None, None);
    assert_eq!(actor.sprite.as_deref(), Some("CharaChip/Npc.png"));
}

#[test]
fn sliding_an_event_reports_the_target_position_whatever_the_page_shift() {
    let (event, mut actor) = walker(2, 2, Vec::new(), 0);
    let mut shifted = event.pages[0].clone();
    shifted.flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
    for page in [&event.pages[0], &shifted] {
        actor.show_page(None, None);
        actor.show_page(Some(1), Some(page));
        actor.moved = false;
        let to = HalfPoint { x: 13, y: 9 };
        actor.slide_to(to);
        assert_eq!(actor.position(), to);
        assert!(actor.moved, "a later page keeps the position");
    }
}
#[test]
fn the_facing_saved_on_start_comes_back_unless_forgotten() {
    let hero = HalfPoint::of_tile(4, 2);
    let started = || {
        let (event, mut actor) = walker(4, 6, Vec::new(), 0);
        actor.turn_on_start(hero, true);
        assert_eq!(actor.body.facing, Direction::Up, "toward the hero");
        (event, actor)
    };
    let (_, mut actor) = started();
    actor.turn_on_start(HalfPoint::of_tile(0, 6), true);
    assert_eq!(actor.body.facing, Direction::Up, "turns once per start");
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Down);
    actor.body.facing = Direction::Left;
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Left, "only after a turn");
    // A forced route, a jump or a page with another facing forgets it.
    let (_, mut actor) = started();
    actor.force_route(forced(0, Vec::new()));
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Up);
    let (event, mut actor) = started();
    let mut page = event.pages[0].clone();
    page.direction = 4;
    actor.show_page(None, None);
    actor.show_page(Some(1), Some(&page));
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Left);
    let (event, mut actor) = started();
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    actor.forced = Some(ForcedRoute {
        route: forced(0, vec![cmd(21, &[0, 0])]),
        index: 0,
        common_event: None,
    });
    actor.tick(
        &event.pages[0],
        &context(&tiles, (8, 8)),
        &mut DetachedHost,
        true,
    );
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Up, "jumped");
    // With a fixed direction it neither turns nor comes back.
    let (_, mut actor) = walker(4, 6, Vec::new(), 0);
    actor.options |= page_options::FIXED_DIRECTION;
    actor.turn_on_start(hero, true);
    assert_eq!(actor.body.facing, Direction::Down);
    actor.options &= !page_options::FIXED_DIRECTION;
    actor.body.facing = Direction::Right;
    actor.options |= page_options::FIXED_DIRECTION;
    actor.restore_facing();
    assert_eq!(actor.body.facing, Direction::Right);
}

/// An event at `(x, y)` with move type `move_type` and move frequency
/// `frequency`, facing down.
fn mover(x: i32, y: i32, move_type: u8, frequency: u8) -> (WolfMapEvent, EventActor) {
    let mut event = test_event(0, x, y, 0, Vec::new());
    let page = &mut event.pages[0];
    page.graphic_name = wolf_parsers::WolfString::new("CharaChip/Npc.png");
    page.move_type = move_type;
    page.movement_settings = [3, 3, frequency];
    let mut actor = EventActor::new(&event);
    actor.show_page(Some(0), event.pages.first());
    (event, actor)
}

/// Whether a tick that `needs_route_world` says needs none is the same as
/// the full tick, over a long run of every move type and frequency, with
/// a route wait and a forced route thrown in.
#[test]
fn a_tick_without_route_world_matches_the_full_tick() {
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    for move_type in [0, MOVE_TYPE_CUSTOM, MOVE_TYPE_RANDOM, MOVE_TYPE_TOWARD_HERO] {
        for frequency in 0..=6u8 {
            for autonomous in [false, true] {
                for frame_step in [1u32, 2] {
                    check_tick_without_route_world(
                        &tiles, move_type, frequency, autonomous, frame_step,
                    );
                }
            }
        }
    }
}

/// One case of [`a_tick_without_route_world_matches_the_full_tick`]: 500 ticks of a mover.
fn check_tick_without_route_world(
    tiles: &MapCollision<'_>,
    move_type: u8,
    frequency: u8,
    autonomous: bool,
    frame_step: u32,
) {
    let (event, mut actor) = mover(2, 2, move_type, frequency);
    actor.wait = 3;
    let mut skipped = 0;
    for _ in 0..500 {
        let page = event.pages.first();
        let mut context = context(tiles, (6, 6));
        context.frame_step = frame_step;
        let cheap = !actor.needs_route_world(page, autonomous, frame_step);
        let mut light = actor.clone();
        if cheap {
            light.tick_without_world(page, autonomous, frame_step);
        }
        actor.tick(&event.pages[0], &context, &mut DetachedHost, autonomous);
        if cheap {
            skipped += 1;
            assert_eq!(
                light, actor,
                "type {move_type} frequency {frequency} autonomous {autonomous}"
            );
        }
    }
    if move_type == 0 || !autonomous {
        assert_eq!(skipped, 500, "a stationary actor never needs the world");
    }
}

#[test]
fn an_actor_with_a_forced_route_or_mid_step_needs_the_route_world() {
    let (event, mut actor) = mover(2, 2, 0, 3);
    let page = event.pages.first();
    assert!(!actor.needs_route_world(page, true, 1));
    actor.body.is_moving = true;
    assert!(actor.needs_route_world(page, true, 1));
    actor.body.is_moving = false;
    actor.jump = 4;
    assert!(actor.needs_route_world(page, true, 1));
    actor.jump = 0;
    actor.forced = Some(ForcedRoute {
        route: forced(0, vec![cmd(21, &[0, 0])]),
        index: 0,
        common_event: None,
    });
    assert!(actor.needs_route_world(page, false, 1));
}

#[test]
fn a_random_page_needs_the_route_world_only_on_the_frame_it_may_move() {
    // Frequency 3: moves once the timer is above 180.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 3);
    let page = event.pages.first();
    assert!(!actor.needs_route_world(page, true, 1));
    actor.idle_frames = 179;
    assert!(!actor.needs_route_world(page, true, 1), "181 not reached");
    actor.idle_frames = 180;
    assert!(
        actor.needs_route_world(page, true, 1),
        "this frame makes 181"
    );
    assert!(!actor.needs_route_world(page, false, 1), "not autonomous");
}

#[test]
fn random_pages_move_once_twenty_frequency_squared_frames_pass() {
    // Frequency 3: 180 frames at rest are not enough (`> 20 * 3 * 3`).
    // Roll 0 (`% 6` below 4) takes a random step; its direction roll 0
    // is down.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 3);
    run(&mut actor, &event, (8, 8), 180);
    assert!(!actor.body.is_moving);
    run(&mut actor, &event, (8, 8), 1);
    assert!(actor.body.is_moving);
    assert_eq!(actor.body.target_y, 3);
    // Frequency 0 moves on the first frame at rest.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 0);
    run(&mut actor, &event, (8, 8), 1);
    assert!(actor.body.is_moving);
}

#[test]
fn random_pages_wait_again_or_step_forward_by_the_roll() {
    // Roll 5 starts the wait over; roll 4 steps forward (facing left).
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 1);
    actor.body.facing = Direction::Left;
    let mut host = TestHost {
        rolls: vec![5, 4],
        ..TestHost::default()
    };
    run_with(&mut actor, &event, (8, 8), 21, &mut host);
    assert_eq!(host.rolls, [4], "one roll at frame 21");
    assert!(!actor.body.is_moving, "waits again");
    run_with(&mut actor, &event, (8, 8), 20, &mut host);
    assert!(!actor.body.is_moving);
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert!(actor.body.is_moving);
    assert_eq!(
        (actor.body.target_x, actor.body.facing),
        (1, Direction::Left)
    );
}

#[test]
fn blocked_random_steps_neither_turn_nor_wait_again() {
    // Left of the wall at (4, 4): roll 0, then direction 2 (right).
    let (event, mut actor) = mover(3, 4, MOVE_TYPE_RANDOM, 0);
    let mut host = TestHost {
        rolls: vec![0, 2, 0, 2],
        ..TestHost::default()
    };
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert!(!actor.body.is_moving);
    assert_eq!(actor.body.facing, Direction::Down, "no turn");
    // The timer stayed above the threshold: it tries again next frame.
    run_with(&mut actor, &event, (8, 8), 1, &mut host);
    assert!(host.rolls.is_empty());
}

#[test]
fn toward_hero_pages_head_for_the_hero_only_when_near() {
    // The hero 3 tiles right (6 half tiles): roll 0 steps toward it.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
    run(&mut actor, &event, (5, 2), 1);
    assert_eq!(
        (actor.body.target_x, actor.body.facing),
        (3, Direction::Right)
    );
    // 10 tiles away (20 half tiles): a random step, whose direction
    // roll 1 is left.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
    let mut host = TestHost {
        rolls: vec![1],
        ..TestHost::default()
    };
    run_with(&mut actor, &event, (7, 7), 1, &mut host);
    assert_eq!(actor.body.target_x, 1);
    // Near, roll 4 is a random step and roll 5 a step forward.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
    let mut host = TestHost {
        rolls: vec![5],
        ..TestHost::default()
    };
    run_with(&mut actor, &event, (5, 2), 1, &mut host);
    assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
}

#[test]
fn toward_hero_steps_turn_first_and_try_the_other_axis() {
    // Left of the wall at (4, 4), the hero up and right: the longer
    // horizontal step is blocked but turns the event, then it steps up.
    let (event, mut actor) = mover(3, 4, MOVE_TYPE_TOWARD_HERO, 0);
    run(&mut actor, &event, (6, 3), 1);
    assert_eq!((actor.body.target_x, actor.body.target_y), (3, 3));
    assert_eq!(actor.body.facing, Direction::Up);
    // A tie (one tile each way) is broken by `random & 1`: 1 favours
    // the vertical.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
    let mut host = TestHost {
        rolls: vec![0, 1],
        ..TestHost::default()
    };
    run_with(&mut actor, &event, (3, 3), 1, &mut host);
    assert_eq!((actor.body.target_x, actor.body.target_y), (2, 3));
    // Eight directions: the diagonal toward the hero.
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_TOWARD_HERO, 0);
    run_settings(
        &mut actor,
        &event,
        (5, 3),
        EIGHT,
        1,
        &mut TestHost::default(),
    );
    assert_eq!((actor.body.target_x, actor.body.target_y), (3, 3));
    assert_eq!(actor.body.facing, Direction::DownRight);
}

/// The walls, the last step's direction, and the tile the step goes to.
type SlideCase = (&'static [(i32, i32)], Option<Direction>, (i32, i32));

/// The cases of an eight-direction step from `(2, 6)` toward a hero up
/// and left of it.
const BLOCKED_UP_LEFT: [SlideCase; 5] = [
    // The diagonal's own tile: the vertical axis first,
    (&[(1, 5)], None, (2, 5)),
    // unless that was the last step.
    (&[(1, 5)], Some(Direction::Up), (1, 6)),
    // A wall on the left or above: the other axis.
    (&[(1, 6)], None, (2, 5)),
    (&[(2, 5)], None, (1, 6)),
    // Only the vertical axis is open: taken even as the last step.
    (&[(1, 5), (1, 6)], Some(Direction::Up), (2, 5)),
];

/// `actor` at `(2, 6)` after one tick of `page` toward a hero at
/// `(0, 4)`, with eight directions, on a floor with `walls`.
fn ticked_up_left(mut actor: EventActor, event: &WolfMapEvent, walls: &[(i32, i32)]) -> EventActor {
    let (m, t) = walled(walls);
    let tiles = MapCollision::new(&m, &t);
    let context = RouteContext {
        settings: EIGHT,
        ..context(&tiles, (0, 4))
    };
    actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
    actor
}

#[test]
fn eight_direction_toward_hero_pages_slide_on_a_blocked_diagonal() {
    for (walls, last, target) in BLOCKED_UP_LEFT {
        let (event, mut actor) = mover(2, 6, MOVE_TYPE_TOWARD_HERO, 0);
        actor.last_direction = last;
        let actor = ticked_up_left(actor, &event, walls);
        assert_eq!(
            (actor.body.target_x, actor.body.target_y),
            target,
            "walls {walls:?}, last {last:?}"
        );
        assert!(actor.diagonal_slide, "the chase gives the slide");
    }
}

#[test]
fn eight_direction_toward_leader_commands_slide_on_a_blocked_diagonal() {
    for (walls, last, target) in BLOCKED_UP_LEFT {
        let route = vec![cmd(route::MOVE_TOWARD_LEADER, &[])];
        let (event, mut actor) = walker(2, 6, route, ROUTE_SKIP);
        actor.last_direction = last;
        let actor = ticked_up_left(actor, &event, walls);
        assert_eq!(
            (actor.body.target_x, actor.body.target_y),
            target,
            "walls {walls:?}, last {last:?}"
        );
    }
}

#[test]
fn eight_direction_diagonal_route_commands_do_not_slide_on_a_map_event() {
    for (walls, last, _) in BLOCKED_UP_LEFT {
        let up_left = vec![cmd(route::MOVE_FIRST + 6, &[])];
        let (event, mut actor) = walker(2, 6, up_left, ROUTE_SKIP);
        actor.last_direction = last;
        let actor = ticked_up_left(actor, &event, walls);
        assert_eq!(
            (actor.body.target_x, actor.body.target_y),
            (2, 6),
            "walls {walls:?}, last {last:?}"
        );
    }
}

#[test]
fn a_fixed_direction_diagonal_toward_the_hero_resets_the_move_frequency_timer() {
    // No turn resets the timer here: the started step has to.
    let (event, mut actor) = mover(2, 6, MOVE_TYPE_TOWARD_HERO, 0);
    actor.options |= page_options::FIXED_DIRECTION;
    actor.idle_frames = 100;
    let actor = ticked_up_left(actor, &event, &[]);
    assert_eq!((actor.body.target_x, actor.body.target_y), (1, 5));
    assert_eq!(actor.idle_frames, 0);
}

#[test]
fn autonomous_movement_waits_while_the_main_event_runs() {
    let (event, mut actor) = mover(2, 2, MOVE_TYPE_RANDOM, 0);
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    for _ in 0..30 {
        actor.tick(&event.pages[0], &context, &mut DetachedHost, false);
    }
    assert!(!actor.body.is_moving);
    actor.tick(&event.pages[0], &context, &mut DetachedHost, true);
    assert!(actor.body.is_moving, "the timer kept counting");
}

#[test]
fn route_frequencies_gate_custom_routes_but_not_forced_ones() {
    // A custom route at frequency 1 waits 20 frames after each turn.
    let (mut event, mut actor) = walker(2, 2, vec![cmd(9, &[]), cmd(10, &[])], ROUTE_REPEAT);
    event.pages[0].movement_settings = [3, 3, 1];
    actor.page = None;
    actor.show_page(Some(0), event.pages.first());
    run(&mut actor, &event, (8, 8), 21);
    assert_eq!(actor.body.facing, Direction::Left);
    run(&mut actor, &event, (8, 8), 20);
    assert_eq!(actor.body.facing, Direction::Left);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.body.facing, Direction::Right);
    // A forced route runs every frame whatever the page's frequency.
    actor.force_route(MovementRoute {
        unknown: [0; 5],
        flags: 0,
        commands: vec![cmd(11, &[]), cmd(8, &[])],
    });
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.body.facing, Direction::Up);
    run(&mut actor, &event, (8, 8), 1);
    assert_eq!(actor.body.facing, Direction::Down);
}

#[test]
fn the_forced_route_can_be_read_and_is_replaced_whole() {
    let (_, mut actor) = walker(1, 1, vec![cmd(2, &[])], 0);
    assert_eq!(actor.forced_route(), None);
    let first = forced(ROUTE_SKIP, vec![cmd(0, &[])]);
    let second = forced(ROUTE_SKIP | ROUTE_WAIT, vec![cmd(1, &[]), cmd(1, &[])]);
    actor.force_route(first.clone());
    assert_eq!(actor.forced_route(), Some(&first));
    actor.force_route(second.clone());
    assert_eq!(
        actor.forced_route(),
        Some(&second),
        "the new route took the slot"
    );
    actor.cancel_forced_route();
    assert_eq!(actor.forced_route(), None);
}

#[test]
fn a_settings_only_route_replaces_an_active_event_route() {
    // Only the host's tap walk outlives a settings-only route: an event's
    // route is replaced like by any other, so its remaining steps never run.
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    let mut hero = resting_hero();
    let start = hero.body.tile_x;
    hero.start_forced_route(
        forced(ROUTE_SKIP, vec![cmd(2, &[]), cmd(2, &[]), cmd(2, &[])]),
        None,
        &context,
        &mut DetachedHost,
    );
    assert!(hero.body.is_moving, "the first step is under way");
    let settings = forced(ROUTE_SKIP, vec![cmd(route::SET_MOVE_SPEED, &[5])]);
    hero.start_forced_route(settings.clone(), None, &context, &mut DetachedHost);
    assert_eq!(
        hero.forced_route(),
        Some(&settings),
        "mid-step, the new route took the slot and waits for the arrival"
    );
    for _ in 0..60 {
        hero.tick_hero(&context, &mut DetachedHost);
    }
    assert!(!hero.has_forced_route());
    assert!(!hero.body.is_moving);
    assert_eq!(hero.move_speed, 5);
    assert_eq!(hero.body.tile_x, start + 1, "only the step under way ended");
}

#[test]
fn a_page_tile_id_hides_the_tileset_image_name_from_sprite_name() {
    let (mut event, mut actor) = walker(1, 1, Vec::new(), 0);
    let page = &mut event.pages[0];
    page.graphic_name = wolf_parsers::WolfString::new("MapChip/Base_Tileset.png");
    page.graphic_tile_id = 366;
    assert_eq!(actor.sprite_name(&event.pages[0]), "");
    // A live sheet (route command 44) still wins; a sheet page names itself.
    actor.sprite = Some("CharaChip/New.png".to_owned());
    assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/New.png");
    actor.sprite = None;
    event.pages[0].graphic_tile_id = -1;
    assert_eq!(
        actor.sprite_name(&event.pages[0]),
        "MapChip/Base_Tileset.png"
    );
}

#[test]
fn an_event_given_a_sprite_at_runtime_becomes_solid() {
    // A page with no graphic in the map is not solid; route command 44 gives it a live sheet,
    // which the occupancy checks already count, so it blocks the way unless pass-through is on.
    let (mut event, mut actor) = walker(1, 1, vec![cmd(44, &[2])], 0);
    event.pages[0].graphic_name = wolf_parsers::WolfString::new("");
    event.pages[0].graphic_tile_id = -1;
    actor.show_page(Some(0), event.pages.first());
    assert!(!actor.is_solid(&event.pages[0]), "no graphic yet");
    let mut host = TestHost::default();
    let (m, t) = floor();
    let tiles = MapCollision::new(&m, &t);
    let context = context(&tiles, (8, 8));
    actor.tick(&event.pages[0], &context, &mut host, true);
    assert_eq!(actor.sprite_name(&event.pages[0]), "CharaChip/New.png");
    assert!(actor.is_solid(&event.pages[0]), "the live sheet blocks");
    actor.options |= page_options::PASS_THROUGH;
    assert!(!actor.is_solid(&event.pages[0]), "pass-through on");

    // The reverse: a page whose sheet a route blanked has no graphic left to block with.
    let (event, mut actor) = walker(1, 1, Vec::new(), 0);
    assert!(actor.is_solid(&event.pages[0]));
    actor.sprite = Some(String::new());
    assert!(!actor.is_solid(&event.pages[0]));
}

#[test]
fn the_hero_starts_with_walk_animation_on_and_idle_animation_off() {
    // Game.exe's character constructor: walk animation on, idle animation off, animation
    // frequency 2 (the `Player`'s own).
    let hero = EventActor::hero();
    assert!(hero.has_option(page_options::WALK_ANIMATION));
    assert!(!hero.has_option(page_options::IDLE_ANIMATION));
    assert_eq!(hero.animation_frequency, 2);
}

/// An event at (2, 2) on a floor with a wall at (3, 2), after a step toward a hero straight
/// below it with `chase_directions`, rolls a random diagonal down and to the right:
/// where it then heads and how it faces.
fn random_diagonal_past_a_wall(chase_directions: Option<u8>) -> ((i32, i32), Direction) {
    let (m, t) = walled(&[(3, 2)]);
    let tiles = MapCollision::new(&m, &t);
    let mut context = context(&tiles, (2, 8));
    let (_, mut actor) = walker(2, 2, Vec::new(), 0);
    if let Some(directions) = chase_directions {
        context.settings.directions = directions;
        assert!(actor.step_toward_hero(&context, &mut DetachedHost));
    }
    actor.body.warp(2, 2);
    actor.body.facing = Direction::Left;
    context.settings.directions = 8;
    let roll = (0..8)
        .find(|&roll| random_direction(roll, 8) == Some(Direction::DownRight))
        .unwrap();
    actor.random_step(&context, &mut Roll(roll));
    (
        (actor.body.target_x, actor.body.target_y),
        actor.body.facing,
    )
}

#[test]
fn an_event_that_has_chased_in_eight_directions_slides_past_a_blocked_diagonal() {
    assert_eq!(
        random_diagonal_past_a_wall(Some(8)),
        ((2, 3), Direction::Down)
    );
}

#[test]
fn an_event_that_never_chased_in_eight_directions_stays_and_does_not_turn() {
    for chase in [None, Some(4)] {
        assert_eq!(
            random_diagonal_past_a_wall(chase),
            ((2, 2), Direction::Left),
            "{chase:?}"
        );
    }
}
