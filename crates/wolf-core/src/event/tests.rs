//! Unit tests of the `event` module.

use super::*;
use crate::actor::{ROUTE_REPEAT, ROUTE_SKIP, ROUTE_WAIT};
use crate::collision::MapCollision;
use crate::common_event::CommonEvents;
use crate::key_input::BasicKeyRead;
use crate::motion_history::MotionHistory;
use crate::parallel::NO_MAP_EVENT;
use crate::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use crate::player::DEFAULT_WALK_TICKS;
use crate::screen::SCROLL_INSTANT;
use crate::system_info::V230_GAME_DAT_FOOTER;
use crate::test_support::{
    at, command, map, message, move_route, test_common_event, test_event, tileset,
    triggered_common_event,
};
use pretty_assertions::assert_eq;
use std::rc::Rc;
use wolf_parsers::tileset::passability::{self, ALL_BLOCKED};
use wolf_parsers::{EventCommand, WolfMap, WolfString, WolfTileSet};

/// A 9 x 9 open floor (tile 0) with a wall (tile 1) at (6, 2).
fn floor() -> (WolfMap, WolfTileSet) {
    let mut tiles = vec![0; 81];
    tiles[2 * 9 + 6] = 1;
    (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
}

fn held(direction: Option<Direction>, action: bool) -> InputSnapshot {
    InputSnapshot {
        up: direction == Some(Direction::Up),
        down: direction == Some(Direction::Down),
        left: direction == Some(Direction::Left),
        right: direction == Some(Direction::Right),
        action,
        ..InputSnapshot::default()
    }
}

fn shown(text: &str) -> Option<InterpreterSignal> {
    Some(InterpreterSignal::ShowMessage(text.to_owned()))
}

/// Presses confirm: the hero's input half (after the main event) marks
/// the action-key events, and the first one marked starts on the next
/// tick, whose signal this returns.
/// Ticks without keys (at least once) until the open message's
/// typewriter has shown it all.
fn type_out(
    runner: &mut EventRunner,
    player: &mut Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
) {
    for _ in 0..100 {
        runner.tick(player, &held(None, false), events, world);
        if runner.shown_message().is_none_or(ShownMessage::is_complete) {
            return;
        }
    }
    panic!("the message does not finish typing");
}

/// Ticks without keys until a choice window that just opened reads them.
fn idle_choice_opening(
    runner: &mut EventRunner,
    player: &mut Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
) {
    for _ in 0..4 {
        runner.tick(player, &held(None, false), events, world);
    }
}

fn talk(
    runner: &mut EventRunner,
    player: &mut Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
) -> Option<InterpreterSignal> {
    let press = held(None, true);
    assert_eq!(runner.tick(player, &press, events, world), None, "marks");
    runner.tick(player, &press, events, world)
}

#[test]
fn action_key_starts_the_faced_event_and_locks_movement() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi"), message("Bye")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4); // faces down, at the event

    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
    assert_eq!(runner.interpreter.event_id(), Some(3));
    assert!(runner.is_busy());
    // Held confirm does not dismiss; directions do not move the player.
    for _ in 0..20 {
        let input = held(Some(Direction::Left), true);
        assert_eq!(runner.tick(&mut player, &input, &events, &world), None);
    }
    assert_eq!(
        (player.tile_x, player.tile_y, player.is_moving),
        (4, 4, false)
    );
    assert_eq!(runner.message(), Some("Hi"));
    // Release, press: the window closes after the hero's input,
    // and the event goes on at the next tick.
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(
        runner.tick(&mut player, &held(None, true), &events, &world),
        None
    );
    assert_eq!(runner.message(), None, "closed");
    assert_eq!(
        runner.tick(&mut player, &held(None, false), &events, &world),
        shown("Bye")
    );
    // The window waits one frame (Sys[10] boots at 1) before it takes a key.
    runner.tick(&mut player, &held(None, false), &events, &world);
    // Closing the last message: the press is still down when the event
    // ends on the next tick, but it is not a new press.
    runner.tick(&mut player, &held(None, true), &events, &world);
    let done = runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(done, Some(InterpreterSignal::Completed));
    assert!(!runner.is_busy());
    for _ in 0..3 {
        let held_down = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(held_down, None, "the closing press does not restart it");
    }
    assert!(!runner.is_busy());
}

#[test]
fn an_action_event_polling_the_keys_on_its_first_command_sees_the_held_keys() {
    // An action-key event whose first command polls the sub key (command 123, flag 0x40) while
    // the sub key is held with the press: the poll is made on the tick the event starts, which
    // sees the keys as they are, not as released (a game's Shift + action opens its load menu).
    const SUB: i32 = 0x40;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![command(123, &[2_000_000, SUB]), message("Hi")],
    ))];
    for sub_held in [true, false] {
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let press = InputSnapshot {
            sub: sub_held,
            ..held(None, true)
        };
        assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
        assert_eq!(
            runner.tick(&mut player, &press, &events, &world),
            shown("Hi")
        );
        let polled = runner
            .world
            .variables
            .get_int(trigger_scope(runner.map_id), 2_000_000);
        assert_eq!(polled != 0, sub_held, "sub held: {sub_held}");
    }
}

fn five_pattern_settings() -> CharacterSettings {
    CharacterSettings {
        pattern_count: 5,
        ..CharacterSettings::default()
    }
}

#[test]
fn a_five_pattern_hero_stands_on_the_neutral_column_2() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    assert_eq!(runner.hero.pattern, 1, "three patterns: column 1");
    runner.set_character_settings(five_pattern_settings());
    assert_eq!(
        (runner.hero.pattern, runner.hero.body.pattern_count),
        (2, 5)
    );
    // A route command's column stays while the hero stands; its own step brings column 2 back.
    runner.hero.pattern = 0;
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.hero.pattern, 0, "standing keeps the route's column");
    runner.tick(
        &mut player,
        &held(Some(Direction::Left), false),
        &[],
        &world,
    );
    runner.tick(
        &mut player,
        &held(Some(Direction::Left), false),
        &[],
        &world,
    );
    assert!(player.is_moving);
    assert_eq!(runner.hero.pattern, 2, "a step: the neutral column");
    // Restarting the game puts a fresh hero on it too.
    runner.hero.pattern = 4;
    runner.reset_game();
    assert_eq!(
        (runner.hero.pattern, runner.hero.body.pattern_count),
        (2, 5)
    );
}

#[test]
fn a_restart_of_the_game_keeps_how_its_version_moves_pictures() {
    let mut runner = EventRunner::new();
    // What a host sets for a version 2 game, once, at boot.
    runner.world.pictures.set_legacy_move(true);
    runner.reset_game();
    let mut expected = crate::picture::Pictures::new();
    expected.set_legacy_move(true);
    assert_eq!(runner.world.pictures, expected);
}

#[test]
fn action_key_needs_an_event_and_a_resting_player() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        6,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    // Nothing in front: the press is spent.
    assert_eq!(
        runner.tick(&mut player, &held(None, true), &events, &world),
        None
    );
    // Walking down toward the event: a press mid-step does nothing.
    runner.tick(
        &mut player,
        &held(Some(Direction::Down), false),
        &events,
        &world,
    );
    assert!(player.is_moving);
    let mid_step = runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(mid_step, None);
    for _ in 0..DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!((player.tile_y, player.is_moving), (5, false));
    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
}

#[test]
fn command_126_stops_the_heros_directions_and_action_key() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    // CE 39 line 53 `[496]`: directions off for movement, so no step
    // and no turn.
    assert!(runner.world.key_permissions.apply(496));
    for _ in 0..3 {
        runner.tick(
            &mut player,
            &held(Some(Direction::Left), false),
            &events,
            &world,
        );
    }
    assert_eq!(
        (player.tile_x, player.is_moving, player.facing),
        (4, false, Direction::Down)
    );
    // Confirm off for movement: the action key marks nothing.
    assert!(runner.world.key_permissions.apply(0x101));
    assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
    assert!(!runner.is_busy());
    // `[240]` and confirm back on: the hero walks and talks again.
    runner.world.key_permissions.apply(0xF1);
    runner.tick(
        &mut player,
        &held(Some(Direction::Left), false),
        &events,
        &world,
    );
    assert!(player.is_moving);
    for _ in 0..DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    player.warp(4, 4);
    player.facing = Direction::Down;
    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
}

/// The direction of the step `player` started, if any.
fn step_of(player: &Player) -> Option<Direction> {
    player
        .is_moving
        .then(|| {
            Direction::from_delta(
                player.target_x - player.tile_x,
                player.target_y - player.tile_y,
            )
        })
        .flatten()
}

#[test]
fn the_hero_walks_by_the_settled_code() {
    // settings byte 2 picks the 8-dir or the 4-dir
    // code, settled from the keys, not the keys netted out.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let keys = |held: &str| InputSnapshot {
        up: held.contains('U'),
        down: held.contains('D'),
        left: held.contains('L'),
        right: held.contains('R'),
        ..InputSnapshot::default()
    };
    use Direction::{Down, Left, UpLeft};
    for (directions, held, step) in [
        // Up and down pressed together: down, the later key.
        (8, "UD", Some(Down)),
        (4, "UD", Some(Down)),
        (8, "UL", Some(UpLeft)),
        // 4-Dir from rest: the horizontal key.
        (4, "UL", Some(Left)),
        // Neither 8 nor 4: the hero does not walk.
        (0, "UL", None),
        (2, "D", None),
    ] {
        let mut runner = EventRunner::new();
        runner.character_settings.directions = directions;
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &keys(held), &[], &world);
        assert_eq!(step_of(&player), step, "{directions} {held}");
    }
    // 4-Dir: up held on, then left pressed: left takes over (no
    // continuity lock).
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    hold_for(&mut runner, &mut player, keys("U"), &[], &world, 1);
    assert_eq!(step_of(&player), Some(Direction::Up));
    let ticks = DEFAULT_WALK_TICKS - 1;
    hold_for(&mut runner, &mut player, keys("U"), &[], &world, ticks);
    // The step arrives on this tick, and the next starts from (4, 3).
    runner.tick(&mut player, &keys("UL"), &[], &world);
    assert_eq!((player.tile_x, player.tile_y), (4, 3));
    assert_eq!(step_of(&player), Some(Direction::Left));
}

#[test]
fn the_hero_walks_the_enabled_half_of_a_diagonal() {
    // a diagonal with one half disabled for
    // movement (command 126) walks the other; a cardinal disabled does
    // nothing, even while the opposite key is held.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let up_left = InputSnapshot {
        up: true,
        left: true,
        ..InputSnapshot::default()
    };
    let left_right = InputSnapshot {
        left: true,
        right: true,
        ..InputSnapshot::default()
    };
    let runner = |disabled: i32| {
        let mut runner = EventRunner::new();
        runner.character_settings.directions = 8;
        runner.world.key_permissions.apply(disabled);
        runner
    };
    // Up off (`[0x180]`): up-left walks left.
    let mut up_off = runner(0x180);
    let mut player = Player::new(4, 4);
    up_off.tick(&mut player, &up_left, &[], &world);
    assert_eq!(
        (step_of(&player), player.facing),
        (Some(Direction::Left), Direction::Left)
    );
    // Left off: up.
    let mut left_off = runner(0x120);
    let mut player = Player::new(4, 4);
    left_off.tick(&mut player, &up_left, &[], &world);
    assert_eq!(step_of(&player), Some(Direction::Up));
    // Both off: nothing.
    let mut both_off = runner(0x1A0);
    let mut player = Player::new(4, 4);
    both_off.tick(&mut player, &up_left, &[], &world);
    assert_eq!((step_of(&player), player.facing), (None, Direction::Down));
    // Right off, left and right pressed together: the code is right,
    // which is off, so the hero neither steps nor turns, though left
    // is held.
    let mut right_off = runner(0x140);
    let mut player = Player::new(4, 4);
    right_off.tick(&mut player, &left_right, &[], &world);
    assert_eq!((step_of(&player), player.facing), (None, Direction::Down));
}

#[test]
fn key_waits_repeat_by_system_variables_15_and_16() {
    // An autorun 4-Dir key wait (`123 [V0, 0x81]`) over and over, down
    // held from the first tick: the press answers, then the repeat at
    // the first wait (system variable 15) and every next wait (16)
    // after it.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        0,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![command(123, &[2_000_000, 0x81])],
    )];
    let answers = |runner: &mut EventRunner| -> Vec<usize> {
        let mut player = Player::new(4, 4);
        // The autorun event starts in its wait; down is pressed next.
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert!(runner.is_busy());
        let down = held(Some(Direction::Down), false);
        (1..=24)
            .filter(|_| {
                runner.tick(&mut player, &down, &events, &world);
                let answered = v(runner, 0) != 0;
                runner
                    .world
                    .variables
                    .set_int(trigger_scope(1), 2_000_000, 0);
                answered
            })
            .collect()
    };
    let mut runner = runner_with(&[]);
    let scope = trigger_scope(1);
    runner.world.variables.set_int(scope, 9_000_015, 3);
    runner.world.variables.set_int(scope, 9_000_016, 2);
    assert_eq!(
        answers(&mut runner),
        [1, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24]
    );
    // Game.exe's defaults, 16 and 5.
    assert_eq!(answers(&mut runner_with(&[])), [1, 17, 22]);
}

#[test]
fn character_changes_apply_to_the_hero_and_map_events() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(3, 2, 2, TRIGGER_ACTION_KEY, Vec::new()))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    let changes = [
        (
            RouteTarget::Hero,
            CharacterChange::PixelMove { x: 11, y: -2 },
        ),
        (RouteTarget::Hero, CharacterChange::WalkingPose(true)),
        (RouteTarget::Hero, CharacterChange::MoveSpeed(5)),
        (
            RouteTarget::Event(3),
            CharacterChange::Facing(Direction::Left),
        ),
        (RouteTarget::Event(3), CharacterChange::MoveSpeed(5)),
        (
            RouteTarget::Event(3),
            CharacterChange::Option {
                option: page_options::FIXED_DIRECTION,
                on: true,
            },
        ),
        // Not on the map: nothing.
        (RouteTarget::Event(9), CharacterChange::MoveSpeed(1)),
    ];
    runner
        .world
        .character_changes
        .extend(changes.map(
            |(target, change)| crate::character_effect::CharacterChangeRequest { target, change },
        ));
    runner.tick(&mut player, &held(None, false), &events, &world);
    // 11 pixels right: one half tile (8) and 3 pixels; 2 up: half a
    // tile up with 6 pixels.
    assert_eq!(player.position(), HalfPoint { x: 9, y: 7 });
    assert_eq!(player.pixel, (3, 6));
    assert!(player.walking_pose);
    assert_eq!(player.move_speed, 5, "route command 29 reaches the hero");
    assert_eq!(player.step_ticks(), 2);
    let actor = &runner.actors[0];
    assert_eq!((actor.body.facing, actor.move_speed), (Direction::Left, 5));
    assert!(actor.has_option(page_options::FIXED_DIRECTION));
    assert!(runner.world.character_changes.is_empty());
}

#[test]
fn marked_events_start_in_map_order_one_after_another() {
    // Game.exe marks every action-key event on the hero's tile and the
    // first on the faced tile, then starts
    // the first marked by map index; the others keep their marks and
    // start in turn, each as soon as the one before
    // ends, in the same tick.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            0,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("front")],
        )),
        test_event(1, 4, 4, TRIGGER_ACTION_KEY, vec![message("under")]),
        visible(test_event(
            2,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("behind")],
        )),
    ];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4); // faces down
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("front")
    );
    let release = held(None, false);
    // One more released frame than at Sys[10] = 0: the window waits one frame
    // before it takes a key.
    runner.tick(&mut player, &release, &events, &world);
    runner.tick(&mut player, &release, &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    // Event 0 ends, and event 1 (own tile, marked too) starts in the
    // same tick; event 2 (faced, but after event 0) was not marked.
    assert_eq!(
        runner.tick(&mut player, &release, &events, &world),
        shown("under")
    );
    assert_eq!(runner.interpreter.event_id(), Some(1));
    type_out(&mut runner, &mut player, &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    let done = runner.tick(&mut player, &release, &events, &world);
    assert_eq!(done, Some(InterpreterSignal::Completed));
    assert_eq!(runner.tick(&mut player, &release, &events, &world), None);
    assert!(!runner.is_busy());
}

#[test]
fn touch_fires_on_arrival_and_holds_the_player() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        0,
        4,
        2,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Ouch")],
    )];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let up = held(Some(Direction::Up), false);
    // Step onto (4, 3): nothing. Arriving on (4, 2) fires the event, and
    // the step chained toward (4, 1) is cancelled.
    let mut signals = Vec::new();
    for _ in 0..=2 * DEFAULT_WALK_TICKS {
        signals.extend(runner.tick(&mut player, &up, &events, &world));
    }
    assert_eq!(
        signals,
        vec![InterpreterSignal::ShowMessage("Ouch".to_owned())]
    );
    assert_eq!(
        (player.tile_x, player.tile_y, player.is_moving),
        (4, 2, false)
    );
    assert!(runner.is_busy());
}

#[test]
fn touch_fires_when_blocked_by_the_area() {
    // The event's area covers the wall at (6, 2): bumping into it fires.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut event = test_event(0, 6, 2, TRIGGER_PLAYER_TOUCH, vec![message("My field!")]);
    event.pages[0].contact_width = 0;
    let events = [event];
    let mut runner = EventRunner::new();
    let mut player = Player::new(5, 2);
    let right = held(Some(Direction::Right), false);
    // The bump marks it; it starts on the next tick.
    assert_eq!(runner.tick(&mut player, &right, &events, &world), None);
    assert_eq!(
        runner.tick(&mut player, &right, &events, &world),
        shown("My field!")
    );
    assert_eq!((player.tile_x, player.facing), (5, Direction::Right));
}

#[test]
fn no_clip_lets_the_hero_walk_through_walls() {
    // The wall at (6, 2) stops the hero at (5, 2); with no-clip it
    // walks through it, as far as the map's last column.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let right = held(Some(Direction::Right), false);
    let mut runner = EventRunner::new();
    let mut player = Player::new(5, 2);
    assert_eq!(
        hold_for(&mut runner, &mut player, right, &[], &world, 30),
        (5, 2)
    );
    runner.world.no_clip = true;
    assert_eq!(
        hold_for(&mut runner, &mut player, right, &[], &world, 60).0,
        8
    );
    // The map's edge still holds the hero.
    let mut runner = EventRunner::new();
    runner.world.no_clip = true;
    let mut player = Player::new(8, 2);
    let x = hold_for(&mut runner, &mut player, right, &[], &world, 60).0;
    assert_eq!(x, 8, "the map is 9 tiles wide");
}

/// `event` shown as a character sheet.
fn visible(mut event: WolfMapEvent) -> WolfMapEvent {
    event.pages[0].graphic_name = WolfString::new("CharaChip/Npc.png");
    event
}

/// Holds `input` for `ticks` ticks; returns the player's final tile.
fn hold_for(
    runner: &mut EventRunner,
    player: &mut Player,
    input: InputSnapshot,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
    ticks: u8,
) -> (i32, i32) {
    for _ in 0..ticks {
        runner.tick(player, &input, events, world);
    }
    (player.tile_x, player.tile_y)
}

#[test]
fn stationary_events_tick_without_building_the_obstacle_tables() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events: Vec<WolfMapEvent> = (0..150)
        .map(|id| {
            visible(test_event(
                id,
                i32::try_from(id % 9).unwrap(),
                5,
                0,
                Vec::new(),
            ))
        })
        .collect();
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    // The hero's own step builds its tables; the 150 events' must not.
    runner.scratch = TickScratch::default();
    for _ in 0..10 {
        runner.update_map_events(&mut player, &events, &world, &ControlInput::default());
    }
    assert_eq!(runner.scratch.occupants.capacity(), 0);
    assert_eq!(runner.scratch.tiles.capacity(), 0);
    assert_eq!(runner.scratch.entities.capacity(), 0);
}

#[test]
fn indexed_lookups_agree_with_the_search_by_id() {
    let events = [
        visible(test_event(7, 1, 1, 0, Vec::new())),
        visible(test_event(3, 2, 2, 0, Vec::new())),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(
            runner.shown_page_index_at(index, event),
            runner.shown_page_index(event)
        );
        assert_eq!(
            runner.active_page_at(index, event),
            runner.active_page(event)
        );
    }
    // A wrong index falls back to the search by ID.
    assert_eq!(
        runner.active_page_at(1, &events[0]),
        runner.active_page(&events[0])
    );
    assert_eq!(
        runner.active_page_at(9, &events[0]),
        runner.active_page(&events[0])
    );
}

#[test]
fn visible_events_are_solid() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let up = held(Some(Direction::Up), false);
    // An NPC (character sheet) and a chest (tile chip) both stop the
    // player one tile short.
    let mut chest = test_event(0, 4, 2, 0, vec![message("Hi")]);
    chest.pages[0].graphic_tile_id = 863;
    for events in [
        [visible(test_event(0, 4, 2, 0, vec![message("Hi")]))],
        [chest],
    ] {
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let end = hold_for(&mut runner, &mut player, up, &events, &world, 40);
        assert_eq!(end, (4, 3));
        assert_eq!(player.facing, Direction::Up);
    }
}

#[test]
fn a_half_tile_up_event_with_a_full_hitbox_holds_both_tiles_in_whole_steps() {
    // A sleeper drawn half a tile up: it lies over row 3 and row 4.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut sleeper = visible(test_event(0, 4, 4, 0, Vec::new()));
    sleeper.pages[0].flags |= page_options::HALF_TILE_UP | page_options::HITBOX_1X1;
    let events = [sleeper];
    for (full, from, key, stops) in [
        (true, (4, 1), Direction::Down, (4, 2)),
        (true, (4, 6), Direction::Up, (4, 5)),
        // A hero with the half-height hitbox gets onto the lower row.
        (false, (4, 6), Direction::Up, (4, 4)),
        (false, (4, 1), Direction::Down, (4, 2)),
    ] {
        let mut runner = EventRunner::new();
        runner.hero_full_hitbox = full;
        let mut player = Player::new(from.0, from.1);
        let end = hold_for(
            &mut runner,
            &mut player,
            held(Some(key), false),
            &events,
            &world,
            80,
        );
        assert_eq!(end, stops, "full {full} from {from:?}");
    }
}

#[test]
fn pass_through_invisible_and_hidden_events_are_not_solid() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let up = held(Some(Direction::Up), false);
    let mut pass_through = visible(test_event(0, 4, 3, 0, Vec::new()));
    pass_through.pages[0].flags |= page_options::PASS_THROUGH;
    let invisible = test_event(0, 4, 3, 0, Vec::new());
    let mut hidden = visible(test_event(0, 4, 3, 0, Vec::new()));
    require(&mut hidden, 0, 2_000_000, 1);
    for event in [pass_through, invisible, hidden] {
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let events = [event];
        let end = hold_for(&mut runner, &mut player, up, &events, &world, 9);
        assert_eq!(end, (4, 3));
    }
}

#[test]
fn diagonals_slide_past_a_solid_event() {
    // An NPC right of the player: up-right would cut its corner, so the
    // player slides up, still facing the diagonal.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(0, 5, 4, 0, Vec::new()))];
    let up_right = InputSnapshot {
        up: true,
        right: true,
        ..InputSnapshot::default()
    };
    let mut runner = EventRunner::new();
    runner.character_settings.directions = 8;
    runner.character_settings.diagonal_sprites = true;
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &up_right, &events, &world);
    assert_eq!((player.target_x, player.target_y), (4, 3));
    assert_eq!(player.facing, Direction::UpRight);
    // Walking by the 4-dir code, the same keys from rest give
    // right, the later key: blocked, the hero turns in place.
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &up_right, &events, &world);
    assert!(!player.is_moving);
    assert_eq!(player.facing, Direction::Right);
}

#[test]
fn touch_npcs_fire_when_bumped() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        3,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Hey!")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let up = held(Some(Direction::Up), false);
    assert_eq!(runner.tick(&mut player, &up, &events, &world), None);
    assert_eq!(
        runner.tick(&mut player, &up, &events, &world),
        shown("Hey!")
    );
    assert_eq!((player.tile_x, player.tile_y), (4, 4));
}

#[test]
fn before_3_26_a_step_the_map_allows_still_checks_the_target_for_touch() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut events = [visible(test_event(
        0,
        4,
        2,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Hey!")],
    ))];
    // The area reaches the tile the step runs into, one tile short of the event.
    events[0].pages[0].contact_height = 2;
    let up = held(Some(Direction::Up), false);
    let walk = |adjusted_version: i32| {
        let mut runner = EventRunner::new();
        runner.compat = CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
        let mut player = Player::new(4, 4);
        assert_eq!(runner.tick(&mut player, &up, &events, &world), None);
        assert!(player.is_moving, "the step itself is open");
        runner.tick(&mut player, &up, &events, &world)
    };
    assert_eq!(walk(325), shown("Hey!"));
    assert_eq!(walk(326), None);
}

/// The hero's forced route of `ids` (route commands), "Skip" when blocked.
fn hero_route(ids: &[u8]) -> wolf_parsers::MovementRoute {
    wolf_parsers::MovementRoute {
        unknown: [3, 3, 3, 0, 3],
        flags: ROUTE_SKIP,
        commands: ids
            .iter()
            .map(|&id| wolf_parsers::RouteCommand {
                id,
                args: Vec::new(),
            })
            .collect(),
    }
}

#[test]
fn a_settings_only_route_during_a_keyboard_walk_waits_for_arrival_and_keeps_the_walk_cycle() {
    // A parallel dash common event gives the hero `ChangeMoveSpeed` (route command 29) while
    // the keys walk it. With no forced route running, the route is installed like any other:
    // mid-step it waits for the arrival frame (see
    // `a_route_pending_mid_step_ends_in_the_arrival_frames_move_half`), applies the speed
    // there, and the keys drive the hero again. The walk cycle is never reset.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    hold_for(&mut runner, &mut player, right, &[], &world, 3);
    assert!(player.is_moving, "walking by the keys");
    assert!(!runner.hero.has_forced_route());
    let speed = player.move_speed.wrapping_add(1);
    let mut route = hero_route(&[]);
    route.commands = vec![wolf_parsers::RouteCommand {
        id: 29,
        args: vec![i32::from(speed)],
    }];
    route.flags = 0;
    let request = MoveRoute {
        target: RouteTarget::Hero,
        route,
        common_event: None,
    };
    runner.step_hero(&mut player, &[], &world, Some(request));
    assert!(
        runner.hero.has_forced_route(),
        "mid-step the route waits for the arrival"
    );
    // Step through the arrival: the route runs there, applies the speed and is gone.
    let mut applied = false;
    let mut previous = (player.accumulator, player.cycle_index);
    let mut advanced = false;
    for _ in 0..60 {
        runner.tick(&mut player, &right, &[], &world);
        if !runner.hero.has_forced_route() {
            applied = true;
        }
        let now = (player.accumulator, player.cycle_index);
        advanced |= now != previous;
        previous = now;
        if applied {
            break;
        }
    }
    assert!(applied, "the route ran at the arrival");
    assert_eq!(player.move_speed, speed, "the speed applied");
    assert!(advanced, "the walk cycle kept advancing up to the arrival");
    // The keys still drive the hero afterwards, and the cycle keeps running.
    let x = player.tile_x;
    let mut cycle = Vec::new();
    for _ in 0..60 {
        runner.tick(&mut player, &right, &[], &world);
        cycle.push((player.accumulator, player.cycle_index));
    }
    assert!(player.tile_x > x, "the walk goes on");
    assert!(!runner.hero.has_forced_route());
    assert!(
        cycle.windows(2).any(|w| w[0] != w[1]),
        "the walk cycle keeps advancing"
    );
    assert_eq!(player.move_speed, speed, "the speed stays");
}

#[test]
fn a_refused_hero_route_step_bumps_only_when_the_host_asks() {
    // The hero's route steps up into the NPC's tile. The route marks nothing by itself (the
    // key path does); the host's bump entry marks the touch event the refused step ran into.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        3,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Hey!")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.hero.force_route(hero_route(&[3]));
    let idle = held(None, false);
    for _ in 0..4 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(
        (player.tile_x, player.tile_y),
        (4, 4),
        "the step is refused"
    );
    assert_eq!(
        runner.find_marked_event(&events),
        None,
        "the route marks nothing"
    );
    assert!(runner.bump_refused_hero_step(&events, &world));
    assert_eq!(runner.find_marked_event(&events), Some(0));
    assert!(
        !runner.bump_refused_hero_step(&events, &world),
        "the refused step is read once"
    );
}

#[test]
fn a_hero_route_waiting_survives_a_map_transfer_and_finishes() {
    // A non-waiting hero route keeps running across a transfer: the actors are placed again
    // for the new map, the hero's route is not touched. The route here waits 5 frames, then
    // sets the hero's opacity (the sprite change needs a database, the opacity does not).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events: [WolfMapEvent; 0] = [];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let route = wolf_parsers::MovementRoute {
        unknown: [3, 3, 3, 0, 3],
        flags: ROUTE_SKIP,
        commands: vec![
            wolf_parsers::RouteCommand {
                id: crate::actor::route::WAIT,
                args: vec![5],
            },
            wolf_parsers::RouteCommand {
                id: crate::actor::route::SET_OPACITY,
                args: vec![100],
            },
        ],
    };
    runner.hero.force_route(route);
    let idle = held(None, false);
    runner.tick(&mut player, &idle, &events, &world);
    assert_ne!(runner.hero.opacity, 100, "still waiting");
    runner.reset_actors(&events);
    assert!(runner.hero.has_forced_route(), "the transfer keeps it");
    for _ in 0..10 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(runner.hero.opacity, 100, "the route ran on after the wait");
}

#[test]
fn a_hero_route_step_that_took_bumps_nothing() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        1,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Hey!")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.hero.force_route(hero_route(&[3]));
    let idle = held(None, false);
    for _ in 0..4 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert!(!runner.bump_refused_hero_step(&events, &world));
    assert_eq!(runner.find_marked_event(&events), None);
}

#[test]
fn the_bump_entry_marks_nothing_while_an_event_runs() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        3,
        TRIGGER_PLAYER_TOUCH,
        vec![message("Hey!")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.hero.force_route(hero_route(&[3]));
    let idle = held(None, false);
    for _ in 0..4 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    let scope = EventScope {
        map_id: 0,
        event_id: NO_MAP_EVENT,
    };
    runner.interpreter.start(scope, &[message("Busy")]);
    assert!(!runner.bump_refused_hero_step(&events, &world));
    assert_eq!(runner.find_marked_event(&events), None);
}

#[test]
fn action_key_passes_over_floor_events_in_front() {
    // A graphic-less event on an open tile is "on the floor":
    // only standing on it reaches it. The same event on
    // a wall is reached from in front.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        test_event(0, 4, 5, TRIGGER_ACTION_KEY, vec![message("floor")]),
        test_event(1, 6, 2, TRIGGER_ACTION_KEY, vec![message("wall")]),
    ];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4); // faces down, at event 0
    let press = held(None, true);
    assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
    assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
    assert!(!runner.is_busy());
    let mut runner = EventRunner::new();
    let mut player = Player::new(5, 2);
    player.facing = Direction::Right;
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("wall")
    );
}

#[test]
fn action_key_reaches_past_counters_but_not_walls() {
    // A shop counter at (4, 3) and a plain wall at (6, 3), each with a
    // clerk behind it.
    const COUNTER: u32 = 2;
    let mut tiles = vec![0; 81];
    tiles[3 * 9 + 4] = COUNTER;
    tiles[3 * 9 + 6] = 1;
    let map = map(9, 9, &[&tiles]);
    let tileset = tileset(&[
        (1, ALL_BLOCKED),
        (COUNTER, ALL_BLOCKED | passability::COUNTER),
    ]);
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            0,
            4,
            2,
            TRIGGER_ACTION_KEY,
            vec![message("Welcome!")],
        )),
        visible(test_event(
            1,
            6,
            2,
            TRIGGER_ACTION_KEY,
            vec![message("Psst")],
        )),
    ];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    player.facing = Direction::Up;
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("Welcome!")
    );

    let mut runner = EventRunner::new();
    let mut player = Player::new(6, 4);
    player.facing = Direction::Up;
    let press = held(None, true);
    assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
    assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
    assert!(!runner.is_busy(), "a wall is no counter");
}

#[test]
fn action_targets_list_the_events_the_press_would_mark_without_marking() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            0,
            4,
            4,
            TRIGGER_ACTION_KEY,
            vec![message("here")],
        )),
        visible(test_event(
            1,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("ahead")],
        )),
        visible(test_event(
            2,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("second")],
        )),
        visible(test_event(
            3,
            5,
            4,
            TRIGGER_PLAYER_TOUCH,
            vec![message("touch")],
        )),
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // At the hero first, then the first one in front, in map order.
    assert_eq!(runner.action_targets(&events, &world, &player), vec![0, 1]);
    assert_eq!(runner.find_marked_event(&events), None, "read-only");
    // Facing away: only the one the hero stands on.
    player.facing = Direction::Left;
    assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
}

#[test]
fn action_targets_pass_over_events_on_the_floor() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        test_event(0, 4, 5, TRIGGER_ACTION_KEY, vec![message("floor")]),
        test_event(1, 6, 2, TRIGGER_ACTION_KEY, vec![message("wall")]),
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let player = Player::new(4, 4);
    assert_eq!(runner.action_targets(&events, &world, &player), vec![]);
    let mut player = Player::new(5, 2);
    player.facing = Direction::Right;
    assert_eq!(runner.action_targets(&events, &world, &player), vec![1]);
}

#[test]
fn action_targets_reach_past_a_counter_but_not_a_wall() {
    const COUNTER: u32 = 2;
    let mut tiles = vec![0; 81];
    tiles[3 * 9 + 4] = COUNTER;
    tiles[3 * 9 + 6] = 1;
    let map = map(9, 9, &[&tiles]);
    let tileset = tileset(&[
        (1, ALL_BLOCKED),
        (COUNTER, ALL_BLOCKED | passability::COUNTER),
    ]);
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            0,
            4,
            2,
            TRIGGER_ACTION_KEY,
            vec![message("Welcome!")],
        )),
        visible(test_event(
            1,
            6,
            2,
            TRIGGER_ACTION_KEY,
            vec![message("Psst")],
        )),
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    player.facing = Direction::Up;
    assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
    let mut player = Player::new(6, 4);
    player.facing = Direction::Up;
    assert_eq!(runner.action_targets(&events, &world, &player), vec![]);
}

#[test]
fn action_targets_are_what_the_action_key_marks() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
}

#[test]
fn event_tiles_are_the_cells_the_path_search_holds_for_the_event() {
    let mut events = [
        visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, Vec::new())),
        visible(test_event(1, 6, 5, TRIGGER_ACTION_KEY, Vec::new())),
        visible(test_event(2, 8, 5, TRIGGER_ACTION_KEY, Vec::new())),
    ];
    events[0].pages[0].flags = 0;
    events[1].pages[0].flags = page_options::HALF_TILE_UP;
    events[2].pages[0].flags =
        page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT | page_options::HITBOX_1X1;
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let tiles = |index| {
        let mut tiles = runner.event_tiles(&events, index);
        tiles.sort_unstable();
        tiles
    };
    assert_eq!(tiles(0), vec![(4, 5)]);
    // Half a tile up with the standard hitbox: the row below its position.
    assert_eq!(tiles(1), vec![(6, 5)]);
    // Half a tile up and left with the 1x1 hitbox: two columns, two rows.
    assert_eq!(tiles(2), vec![(7, 4), (7, 5), (8, 4), (8, 5)]);
    assert_eq!(tiles(3), vec![], "no such event");
}

#[test]
fn hero_walk_length_is_the_plan_auto_move_would_follow() {
    // A wall across row 3 with a gap at x = 8: the way to (4, 2) goes
    // round it. Tile (0, 6) is walled in.
    let mut tiles = vec![0; 81];
    for x in 0..8 {
        tiles[3 * 9 + x] = 1;
    }
    for (x, y) in [(1, 6), (0, 5), (0, 7)] {
        tiles[y * 9 + x] = 1;
    }
    let map = map(9, 9, &[&tiles]);
    let tileset = tileset(&[(1, ALL_BLOCKED)]);
    let world = MapCollision::new(&map, &tileset);
    let runner = EventRunner::new();
    let player = Player::new(4, 4);
    let near = runner.hero_walk_length(&[], &world, &player, (4, 6));
    let far = runner.hero_walk_length(&[], &world, &player, (4, 2));
    assert!(near.is_some_and(|near| far.is_some_and(|far| far > near + 4)));
    assert_eq!(runner.hero_walk_length(&[], &world, &player, (0, 6)), None);
}

#[test]
fn half_tile_movement_steps_half_tiles_in_half_the_move_speed_ticks() {
    // With "0.5 Tile" movement a step moves one unit, and takes half a
    // tile step's ticks: the drawn speed is the same.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    runner.step_unit = StepUnit::Half;
    runner.hero_full_hitbox = true;
    let mut player = Player::new(2, 2);
    let right = held(Some(Direction::Right), false);
    runner.tick(&mut player, &right, &[], &world);
    assert_eq!(player.target_position(), HalfPoint { x: 5, y: 4 });
    assert_eq!(player.step_duration, DEFAULT_WALK_TICKS / 2);
    let idle = held(None, false);
    for _ in 0..DEFAULT_WALK_TICKS / 2 {
        runner.tick(&mut player, &idle, &[], &world);
    }
    assert!(!player.is_moving);
    assert_eq!(player.position(), HalfPoint { x: 5, y: 4 });
    assert_eq!((player.tile_x, player.half), (2, (1, 0)));
    // Drawn half a tile right of tile 2.
    assert_eq!(player.render_position(16.0), (40.0, 32.0));
    // The wall at (6, 2): the feet reach x = 10 at the most (columns
    // 10, 11 on tile 5), then the next half step is refused.
    let steps = hold_for(&mut runner, &mut player, right, &[], &world, 60);
    assert_eq!(steps, (5, 2));
    assert_eq!(player.position(), HalfPoint { x: 10, y: 4 });
    // Whole-tile movement is unchanged.
    let mut whole = EventRunner::new();
    let mut player = Player::new(2, 2);
    whole.tick(&mut player, &right, &[], &world);
    assert_eq!(player.target_position(), HalfPoint { x: 6, y: 4 });
    assert_eq!(player.step_duration, DEFAULT_WALK_TICKS);
}

#[test]
fn half_tile_action_key_reads_six_counter_positions() {
    // A desk at (4, 3) and a clerk at (5, 2). From tile (5, 4)
    // facing up, the faced position (10, 6) is over tile (5, 3), not
    // the desk; Game.exe's six-point test (settings byte
    // 8 = 0) also reads x − 1, on the desk, and reaches past it.
    const DESK: u32 = 2;
    let mut tiles = vec![0; 81];
    tiles[3 * 9 + 4] = DESK;
    let map = map(9, 9, &[&tiles]);
    let tileset = tileset(&[(DESK, ALL_BLOCKED | passability::COUNTER)]);
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        5,
        2,
        TRIGGER_ACTION_KEY,
        vec![message("Welcome!")],
    ))];
    let mut whole = EventRunner::new();
    whole.hero_full_hitbox = true;
    let mut player = Player::new(5, 4);
    player.facing = Direction::Up;
    let press = held(None, true);
    whole.tick(&mut player, &press, &events, &world);
    whole.tick(&mut player, &press, &events, &world);
    assert!(!whole.is_busy(), "whole tiles: no counter in front");
    let mut half = EventRunner::new();
    half.step_unit = StepUnit::Half;
    half.hero_full_hitbox = true;
    let mut player = Player::new(5, 4);
    player.facing = Direction::Up;
    assert_eq!(
        talk(&mut half, &mut player, &events, &world),
        shown("Welcome!")
    );
}

#[test]
fn event_touch_starts_when_an_npc_walks_into_the_player() {
    // The NPC steps down twice; the second step runs into the player,
    // which marks it.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let npc = test_event(0, 2, 1, TRIGGER_EVENT_TOUCH, vec![message("Gotcha!")]);
    let events = [routed(npc, &[0, 0], 0)];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(2, 3);
    let idle = held(None, false);
    let mut shown_at = None;
    for tick in 1..=30 {
        if runner.tick(&mut player, &idle, &events, &world) == shown("Gotcha!") {
            shown_at = Some(tick);
            break;
        }
    }
    assert!(shown_at.is_some(), "the NPC's touch starts it");
    assert_eq!(runner.event_position(0, &events[0]), (2, 2));
    assert_eq!((player.tile_x, player.tile_y), (2, 3));
}

#[test]
fn event_touch_starts_when_bumped_or_stood_on() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let up = held(Some(Direction::Up), false);
    // A solid NPC: walking into it marks it.
    let events = [visible(test_event(
        0,
        4,
        3,
        TRIGGER_EVENT_TOUCH,
        vec![message("Oof")],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    assert_eq!(runner.tick(&mut player, &up, &events, &world), None);
    assert_eq!(runner.tick(&mut player, &up, &events, &world), shown("Oof"));

    // A floor event: the hero standing on it marks it every frame,
    // so it starts again each time it ends.
    let events = [test_event(0, 4, 3, TRIGGER_EVENT_TOUCH, Vec::new())];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let idle = held(None, false);
    let mut starts = 0;
    for tick in 0..DEFAULT_WALK_TICKS + 6 {
        let input = if tick == 0 { &up } else { &idle };
        if runner.tick(&mut player, input, &events, &world) == Some(InterpreterSignal::Completed) {
            starts += 1;
        }
    }
    assert_eq!(
        (player.tile_x, player.tile_y, player.is_moving),
        (4, 3, false)
    );
    assert_eq!(starts, 6, "once per tick while stood on");
}

/// `event` walking `route` (move type "Custom", every frame).
fn routed(mut event: WolfMapEvent, route: &[u8], flags: u8) -> WolfMapEvent {
    let page = &mut event.pages[0];
    page.move_type = crate::actor::MOVE_TYPE_CUSTOM;
    page.movement_settings = [3, 3, 0];
    page.route_flags = flags;
    page.route = route
        .iter()
        .map(|&id| wolf_parsers::RouteCommand {
            id,
            args: Vec::new(),
        })
        .collect();
    visible(event)
}

#[test]
fn npcs_walk_their_routes_and_take_their_triggers_along() {
    // An NPC at (2, 2) steps right once (route command 2).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [routed(
        test_event(0, 2, 2, 0, vec![message("Moved!")]),
        &[2],
        0,
    )];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(3, 4);
    let idle = held(None, false);
    let end = hold_for(&mut runner, &mut player, idle, &events, &world, 9);
    assert_eq!(end, (3, 4), "the player stayed");
    assert_eq!(runner.event_position(0, &events[0]), (3, 2));
    // Its tile is solid where it now stands, not where it started.
    assert_eq!(runner.solid_event_tiles(&events), [(3, 2)]);
    // Facing it from below starts it.
    player.warp(3, 3);
    player.facing = Direction::Up;
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("Moved!")
    );
}

#[test]
fn npcs_do_not_walk_into_the_player() {
    // The route steps down into the player's tile and does not skip.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [routed(test_event(0, 2, 2, 0, Vec::new()), &[0], 0)];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(2, 3);
    let idle = held(None, false);
    hold_for(&mut runner, &mut player, idle, &events, &world, 30);
    assert_eq!(runner.event_position(0, &events[0]), (2, 2));
    // Once the player leaves, it goes.
    player.warp(5, 5);
    hold_for(&mut runner, &mut player, idle, &events, &world, 9);
    assert_eq!(runner.event_position(0, &events[0]), (2, 3));
}

#[test]
fn a_pass_through_hero_does_not_block_events_in_either_step_unit() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let idle = held(None, false);
    // One tile down into the hero's: one whole step, or two half steps.
    for (step_unit, route) in [(StepUnit::Whole, &[0][..]), (StepUnit::Half, &[0, 0][..])] {
        for (pass_through, expected) in [(false, (2, 2)), (true, (2, 3))] {
            let events = [routed(test_event(0, 2, 2, 0, Vec::new()), route, 0)];
            let mut runner = EventRunner::new();
            runner.step_unit = step_unit;
            runner.reset_actors(&events);
            if pass_through {
                runner.hero.options |= page_options::PASS_THROUGH;
            }
            let mut player = Player::new(2, 3);
            hold_for(&mut runner, &mut player, idle, &events, &world, 30);
            assert_eq!(
                runner.event_position(0, &events[0]),
                expected,
                "{step_unit:?}, pass-through {pass_through}"
            );
        }
    }
}

#[test]
fn npcs_stand_still_while_a_main_event_runs_unless_230_lets_them_move() {
    // A walker at (1, 6) steps right forever; the player talks to the
    // event at (3, 3) from below.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let walker = routed(
        test_event(1, 1, 6, 0, Vec::new()),
        &[2],
        crate::actor::ROUTE_REPEAT,
    );
    let idle = held(None, false);
    let walked = |talker: Vec<wolf_parsers::EventCommand>| {
        let events = [visible(test_event(0, 3, 3, 0, talker)), walker.clone()];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(3, 4);
        player.facing = Direction::Up;
        let press = held(None, true);
        runner.tick(&mut player, &press, &events, &world);
        runner.tick(&mut player, &press, &events, &world);
        // A step under way finishes; then the page's route may wait.
        hold_for(&mut runner, &mut player, idle, &events, &world, 9);
        let before = runner.event_position(1, &events[1]);
        hold_for(&mut runner, &mut player, idle, &events, &world, 24);
        assert!(runner.interpreter.is_running(), "the message is up");
        runner.event_position(1, &events[1]).0 - before.0
    };
    assert_eq!(walked(vec![message("Hi")]), 0);
    let allow = crate::test_support::command(crate::interpreter::OPCODE_EVENTS_MOVE_ON, &[]);
    // 9 frames a tile: the step's 8, and the frame the repeating route
    // spends at its end.
    assert_eq!(walked(vec![allow, message("Hi")]), 2);
}

#[test]
fn opacity_changes_apply_to_the_hero() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    assert_eq!(runner.hero.opacity, 255);
    for opacity in [0, 255] {
        runner
            .world
            .character_changes
            .push(crate::character_effect::CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: CharacterChange::Opacity(opacity),
            });
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(runner.hero.opacity, opacity);
    }
}

#[test]
fn a_character_graphic_change_sets_the_party_leader_or_the_events_sheet() {
    // Command 290 type 50: the hero's sheet is the party leader's, a
    // map event's is its route sprite; the no-op type changes nothing.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(3, 4, 5, TRIGGER_AUTORUN, Vec::new())];
    let mut runner = EventRunner::new();
    runner.world.party.insert(1, "CharaChip/Old.png");
    runner.world.party.insert(2, "CharaChip/Second.png");
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let request =
        |target, change| crate::character_effect::CharacterChangeRequest { target, change };
    runner.world.character_changes.extend([
        request(
            RouteTarget::Hero,
            CharacterChange::Graphic("Mask".to_owned()),
        ),
        request(
            RouteTarget::Event(3),
            CharacterChange::Graphic("Npc".to_owned()),
        ),
        request(RouteTarget::Hero, CharacterChange::NoOp),
        request(RouteTarget::Event(3), CharacterChange::NoOp),
    ]);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.party.leader(), "Mask");
    assert_eq!(runner.world.party.sprite(1), "CharaChip/Second.png");
    assert_eq!(runner.actors[0].sprite.as_deref(), Some("Npc"));
}

#[test]
fn character_overlay_changes_set_replace_remove_and_clear_layers() {
    // Command 290 type 51: layers other than 0 are extra sheets kept per character (the hero,
    // a follower or a map event); an empty name removes one layer, `ClearOverlays` all of them.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(3, 4, 5, TRIGGER_AUTORUN, Vec::new())];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let overlay = |slot, path: &str| CharacterChange::OverlayLayer {
        slot,
        path: path.to_owned(),
    };
    let request =
        |target, change| crate::character_effect::CharacterChangeRequest { target, change };
    runner.world.character_changes.extend([
        request(RouteTarget::Hero, overlay(-1, "Back.png")),
        request(RouteTarget::Hero, overlay(2, "Front.png")),
        request(RouteTarget::Hero, overlay(2, "Front2.png")),
        request(RouteTarget::Event(3), overlay(1, "Hat.png")),
        request(RouteTarget::Follower(0), overlay(1, "Scarf.png")),
    ]);
    runner.tick(&mut player, &held(None, false), &events, &world);
    fn slots(actor: &EventActor) -> Vec<(i32, &str)> {
        actor
            .overlay_layers()
            .iter()
            .map(|(&slot, path)| (slot, path.as_str()))
            .collect()
    }
    assert_eq!(
        slots(&runner.hero),
        [(-1, "Back.png"), (2, "Front2.png")],
        "a later name replaces the layer, in slot order"
    );
    assert_eq!(slots(&runner.actors[0]), [(1, "Hat.png")]);
    assert_eq!(slots(&runner.follower_actors[0]), [(1, "Scarf.png")]);

    runner.world.character_changes.extend([
        request(RouteTarget::Hero, overlay(-1, "")),
        request(RouteTarget::Event(3), CharacterChange::ClearOverlays),
    ]);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(slots(&runner.hero), [(2, "Front2.png")]);
    assert!(runner.actors[0].overlay_layers().is_empty());
    assert_eq!(slots(&runner.follower_actors[0]), [(1, "Scarf.png")]);
}

#[test]
fn a_string_written_to_a_character_graphic_variable_changes_its_sheet() {
    // Field 9 of the character variables (`9100009 + 10 * event`, `9180009`, `9190009`) is the
    // graphic file: a "change character chip" common event of a game writes the sheet of a map
    // event, found by `V = 9100009 + 10 * id`, through a string operation on the variable
    // that holds that number (flag `0x10`).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let write = |dest: i32, flags: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..crate::test_support::command(122, &[dest, flags])
    };
    let commands = vec![
        crate::test_support::command(121, &[2_000_001, 9_100_049, 0, 4]),
        write(2_000_001, 0x10, "CharaChip/Bomb.png"),
        write(9_190_009, 0, "CharaChip/Self.png"),
        write(9_180_009, 0, "CharaChip/Mask.png"),
    ];
    let events = [
        test_event(3, 4, 5, TRIGGER_AUTORUN, commands),
        test_event(4, 6, 6, TRIGGER_ACTION_KEY, Vec::new()),
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    for _ in 0..3 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!(
        runner.actors[0].sprite.as_deref(),
        Some("CharaChip/Self.png")
    );
    assert_eq!(
        runner.actors[1].sprite.as_deref(),
        Some("CharaChip/Bomb.png")
    );
    assert_eq!(runner.world.party.leader(), "CharaChip/Mask.png");
}

#[test]
fn a_character_graphic_variable_reads_the_sheet_the_character_is_drawn_with() {
    // A game reads field 9 to load a character's sheet as a hidden picture and measure it (a
    // message box that opens above the speaker's head). No file reads "", not the error text.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let read = |dest: i32, source: i32| crate::test_support::command(122, &[dest, 1, source]);
    let write = |dest: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..crate::test_support::command(122, &[dest, 0])
    };
    let commands = vec![
        read(3_000_001, 9_100_049),
        read(3_000_002, 9_190_009),
        read(3_000_003, 9_180_009),
        read(3_000_004, 9_180_019),
        read(3_000_005, 9_100_059),
        write(9_100_069, "CharaChip/Bomb.png"),
        read(3_000_006, 9_100_069),
    ];
    let mut events = [
        test_event(3, 4, 5, TRIGGER_AUTORUN, commands),
        test_event(4, 6, 6, TRIGGER_ACTION_KEY, Vec::new()),
        test_event(5, 7, 7, TRIGGER_ACTION_KEY, Vec::new()),
        test_event(6, 8, 8, TRIGGER_ACTION_KEY, Vec::new()),
    ];
    events[0].pages[0].graphic_name = WolfString::new("CharaChip/Self.png");
    events[1].pages[0].graphic_name = WolfString::new("CharaChip/Npc.png");
    // Drawn as a map chip: the sheet name the editor keeps beside it is not one.
    events[2].pages[0].graphic_name = WolfString::new("MapChip/Base.png");
    events[2].pages[0].graphic_tile_id = 3;
    let mut runner = EventRunner::new();
    runner.world.party.insert(1, "CharaChip/Hero.png");
    runner.world.party.insert(2, "CharaChip/Friend.png");
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    let strings = |n| runner.world.variables.string(n).to_owned();
    assert_eq!(strings(1), "CharaChip/Npc.png");
    assert_eq!(strings(2), "CharaChip/Self.png");
    assert_eq!(strings(3), "CharaChip/Hero.png");
    assert_eq!(strings(4), "CharaChip/Friend.png");
    assert_eq!(strings(5), "");
    assert_eq!(strings(6), "CharaChip/Bomb.png");

    // The names of events that are gone are dropped.
    let other = [test_event(9, 1, 1, TRIGGER_ACTION_KEY, Vec::new())];
    runner.reset_actors(&other);
    runner.tick(&mut player, &held(None, false), &other, &world);
    let kept: Vec<u32> = runner.world.variables.event_sprites.keys().collect();
    assert_eq!(kept, [9]);
}

#[test]
fn a_hero_set_graphic_route_command_sets_the_party_leader() {
    // Route command 44 on the hero and party slot 0 are one field in
    // Game.exe: row 1 of "Character Sprites".
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(44, &[1])]),
        message("done"),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    runner.world.party.insert(1, "CharaChip/Old.png");
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // The route's settings apply while command 201 runs and end it there, so its wait does not
    // hold the event: the message after it opens on the same tick.
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    let right = held(Some(Direction::Right), false);
    assert_eq!(runner.world.party.leader(), "CharaChip/Mask.png");
    // The route's graphic is not forced on later changes of the party.
    runner.world.party.set(1, "CharaChip/Hero.png");
    runner.tick(&mut player, &right, &events, &world);
    assert_eq!(runner.world.party.leader(), "CharaChip/Hero.png");
}

#[test]
fn a_hero_set_move_speed_route_command_speeds_up_the_hero_walking_by_keys() {
    // Route command 29 on the hero sets its one move speed: the dash common event sets 4 while a
    // key is held, so the steps the direction keys take at once are shorter.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(29, &[5])]),
        message("done"),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let slow = player.step_ticks();
    assert_eq!(player.move_speed, 3);
    // The speed is set while command 201 runs, which then ends: the message opens the same tick.
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    assert_eq!(player.move_speed, 5, "the route's speed is the hero's");
    assert!(player.step_ticks() < slow);
}

#[test]
fn move_routes_walk_the_hero_and_events_and_can_be_waited_for() {
    // Event 3 below the player: the hero steps left and the event waits
    // for it, then the event steps right on a route of its own.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(1, &[])]),
        move_route(-1, ROUTE_SKIP, &[(2, &[])]),
        message("done"),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // Tick 2 starts the event, whose 201 hands the hero its route; the
    // hero follows it in its movement half, from tick 3 on.
    assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
    // Command 201 runs the first pass at once: the step is under way when the tick ends.
    assert!(player.is_moving);
    assert_eq!(runner.world.routes_running, [RouteTarget::Hero]);
    // Held right meanwhile does not move the hero.
    let right = held(Some(Direction::Right), false);
    let mut shown_at = None;
    for tick in 3..=20 {
        if runner.tick(&mut player, &right, &events, &world) == shown("done") {
            shown_at = Some(tick);
            break;
        }
    }
    // The step began in tick 2's 201 and ends on tick 10
    // before the main event, which runs the event's 201 and its message
    // that tick.
    assert_eq!(shown_at, Some(10));
    assert_eq!((player.tile_x, player.tile_y), (3, 4));
    assert_eq!(runner.world.routes_running, [RouteTarget::Event(3)]);
    // Arrived after its 8-tick step from tick 12; the route ends once
    // the pause of the page's move frequency (16 ticks) after its
    // command is over.
    for _ in 0..9 {
        runner.tick(&mut player, &right, &events, &world);
    }
    assert_eq!(runner.event_position(0, &events[0]), (5, 5));
    for _ in 0..16 {
        runner.tick(&mut player, &right, &events, &world);
    }
    assert_eq!(runner.world.routes_running, []);
}

#[test]
fn a_follower_route_walks_the_follower_and_can_be_waited_for() {
    // Command 201 on `-4`, follower 1: the event waits for the
    // route, the follower steps right off the stack, the hero stays.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-4, ROUTE_SKIP | ROUTE_WAIT, &[(2, &[])]),
        message("done"),
    ];
    let events = [visible(test_event(3, 1, 3, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(1, 2);
    assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
    assert_eq!(runner.world.routes_running, [RouteTarget::Follower(1)]);
    assert!(player.followers[1].is_moving);
    let mut shown_at = None;
    for tick in 3..=30 {
        if runner.tick(&mut player, &held(None, false), &events, &world) == shown("done") {
            shown_at = Some(tick);
            break;
        }
    }
    assert!(shown_at.is_some(), "the wait ended");
    assert!(runner.world.routes_running.is_empty());
    assert_eq!((player.tile_x, player.tile_y), (1, 2));
    assert_eq!(
        player
            .followers
            .iter()
            .map(|f| (f.tile_x, f.tile_y))
            .collect::<Vec<_>>(),
        [(1, 2), (2, 2), (1, 2), (1, 2), (1, 2)]
    );
    assert!(player.followers.iter().all(|f| !f.routed), "released");
}

#[test]
fn a_repeating_turn_route_leaves_the_follower_on_the_hero_trail() {
    // A game keeps a repeating "face the leader" route on its follower (command 201 on `-3`,
    // route command 26). It never moves her, so she still trails the hero's steps.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![move_route(-3, ROUTE_SKIP | ROUTE_REPEAT, &[(26, &[])])];
    let events = [visible(test_event(3, 1, 3, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.world.variables.system.insert(37, 1);
    runner.reset_actors(&events);
    let mut player = Player::new(1, 2);
    talk(&mut runner, &mut player, &events, &world);
    assert_eq!(runner.world.routes_running, [RouteTarget::Follower(0)]);
    let right = held(Some(Direction::Right), false);
    for _ in 0..30 {
        runner.tick(&mut player, &right, &events, &world);
    }
    for _ in 0..30 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert!(player.tile_x >= 3, "the hero walked on");
    assert_eq!(
        (player.followers[0].tile_x, player.followers[0].tile_y),
        (player.tile_x - 1, player.tile_y),
        "one tile behind the hero"
    );
    assert!(!player.followers[0].routed);
    assert_eq!(runner.world.routes_running, [RouteTarget::Follower(0)]);
}
#[test]
fn follower_actors_are_readable_by_slot() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(1, 2);
    assert_eq!(runner.follower_actor(0).map(|a| a.opacity), Some(255));
    assert!(runner.follower_actor(FOLLOWER_COUNT).is_none());
    runner
        .world
        .character_changes
        .push(crate::CharacterChangeRequest {
            target: RouteTarget::Follower(1),
            change: CharacterChange::Opacity(40),
        });
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.follower_actor(1).map(|a| a.opacity), Some(40));
    assert_eq!(runner.follower_actor(0).map(|a| a.opacity), Some(255));
}

#[test]
fn a_follower_route_with_command_44_sets_follower_sprite() {
    // Route command 44 on a follower (target -3) picks row 1 of
    // "Character Sprites" for that follower alone.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-3, ROUTE_SKIP | ROUTE_WAIT, &[(44, &[1])]),
        message("done"),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        runner.follower_actor(0).and_then(|a| a.sprite.as_deref()),
        None
    );
    // The route's settings apply while command 201 runs and end it there, so its wait does not
    // hold the event: the message after it opens on the same tick.
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    // The sheet is written to party slot 2 (follower 0), taken once from the actor.
    assert_eq!(runner.world.party.sprite(1), "CharaChip/Mask.png");
    assert_eq!(runner.world.party.sprite(2), "");
    assert_eq!(
        runner.follower_actor(0).and_then(|a| a.sprite.as_deref()),
        None
    );
    // A later party change replaces it (as a game does: Blank -> Akari).
    runner.world.party.set(2, "CharaChip/Akari.png");
    assert_eq!(runner.world.party.sprite(1), "CharaChip/Akari.png");
}

#[test]
fn the_runner_hands_system_variable_37_to_the_player() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(1, 1);
    let idle = held(None, false);
    runner.tick(&mut player, &idle, &[], &world);
    assert_eq!(runner.world.variables.system_var(37), 2, "boot value");
    assert_eq!(player.follower_spacing(), 2);
    runner.world.variables.system.insert(37, 5);
    runner.tick(&mut player, &idle, &[], &world);
    assert_eq!(player.follower_spacing(), 5);
    runner.world.variables.system.insert(37, -4);
    runner.tick(&mut player, &idle, &[], &world);
    assert_eq!(player.follower_spacing(), 1);
}

#[test]
fn the_runner_gives_the_pictures_the_eras_show_over_rule() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let show = |file: &str, x, duration| PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File(file.to_owned()),
            change: PictureChange {
                x,
                duration,
                ..PictureChange::default()
            },
        },
    };
    // A Show of another file at no position over 2 frames: below 350 its transition starts
    // at 0, from 350 where the old picture was.
    for (version, x) in [(349, 0), (350, 50)] {
        let mut runner = EventRunner::new();
        runner.compat = CompatProfile::from_adjusted_version(version, V230_GAME_DAT_FOOTER);
        let mut player = Player::new(1, 1);
        runner.tick(&mut player, &held(None, false), &[], &world);
        runner.world.pictures.apply(show("A.png", Some(50), 0));
        runner.world.pictures.apply(show("B.png", None, 2));
        assert_eq!(runner.world.pictures.get(1).unwrap().look.x, x, "{version}");
    }
}

#[test]
fn a_hero_step_does_not_lead_a_follower_under_a_route() {
    // A repeating route that steps keeps follower 0 under route (it stays near where it started)
    // while the hero walks away; the others still trail the hero.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        2,
        0,
        0,
        TRIGGER_PARALLEL,
        vec![move_route(-3, ROUTE_REPEAT, &[(1, &[]), (2, &[])])],
    )];
    let mut runner = EventRunner::new();
    runner.world.variables.system.insert(37, 1);
    runner.reset_actors(&events);
    let mut player = Player::new(1, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..40 {
        runner.tick(&mut player, &right, &events, &world);
    }
    assert!(player.tile_x >= 4, "the hero walked");
    assert_eq!(runner.world.routes_running, [RouteTarget::Follower(0)]);
    assert!(player.followers[0].tile_x <= 2, "the route holds it back");
    assert!(player.followers[1].tile_x > 2, "the others trail");
}

#[test]
fn party_synchro_and_following_changes_reach_the_players_followers() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let change = |change| crate::character_effect::CharacterChangeRequest {
        target: RouteTarget::Hero,
        change,
    };
    runner.world.character_changes.extend([
        change(CharacterChange::PartySynchro(true)),
        change(CharacterChange::PartyFollowing(false)),
    ]);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert!(player.synchro);
    assert!(!player.following);
    runner.world.character_changes.extend([
        change(CharacterChange::PartySynchro(false)),
        change(CharacterChange::PartyFollowing(true)),
    ]);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert!(!player.synchro);
    assert!(player.following);
}

/// Next-only hero route of a command 201, CE 384's shape: speed, idle
/// animation on, walk animation on.
fn rearm(flags: u8) -> Vec<EventCommand> {
    vec![move_route(-2, flags, &[(29, &[3]), (32, &[]), (34, &[])])]
}

/// Holds right for `ticks` ticks under a parallel event running
/// `commands` on the hero; the player's tile at the end.
fn walk_under_parallel(commands: Vec<EventCommand>, ticks: usize) -> (i32, i32) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(2, 0, 0, TRIGGER_PARALLEL, commands)];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(1, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..ticks {
        runner.tick(&mut player, &right, &events, &world);
    }
    (player.tile_x, player.tile_y)
}

#[test]
fn a_rearmed_next_only_route_never_blocks_the_hero() {
    // The UTF-8 3.x game's CE 384 re-arms such a route every frame; its first
    // pass runs inside the 201, so the input half never sees the flag
    let (x, y) = walk_under_parallel(rearm(ROUTE_SKIP), 40);
    assert_eq!((x >= 5, y), (true, 4), "the hero walked right");
}

#[test]
fn a_rearmed_repeating_route_blocks_the_hero_for_ever() {
    assert_eq!(
        walk_under_parallel(rearm(ROUTE_SKIP | ROUTE_REPEAT), 40),
        (1, 4)
    );
}

#[test]
fn a_route_with_a_step_blocks_the_hero_until_its_last_command() {
    let steps = vec![move_route(-2, ROUTE_SKIP, &[(29, &[3]), (1, &[])])];
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, steps))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    talk(&mut runner, &mut player, &events, &world);
    assert_eq!(runner.world.routes_running, [RouteTarget::Hero]);
    let right = held(Some(Direction::Right), false);
    for _ in 0..40 {
        runner.tick(&mut player, &right, &events, &world);
        if runner.world.routes_running.is_empty() {
            break;
        }
        assert!(player.tile_x <= 4, "input moved the hero during the route");
    }
    assert!(runner.world.routes_running.is_empty());
    assert_eq!(player.tile_x, 3, "the route's step left, not the input");
}

#[test]
fn a_route_pending_mid_step_ends_in_the_arrival_frames_move_half() {
    // A walk under way when the 201 comes: the runner's gate fails, the
    // flag is pending, and the arrival frame's move half runs the pass
    // before the input half (decision table row 5).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(2, 0, 0, TRIGGER_PARALLEL, rearm(ROUTE_SKIP))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(1, 4);
    let right = held(Some(Direction::Right), false);
    let mut pending = false;
    for _ in 0..40 {
        runner.tick(&mut player, &right, &events, &world);
        if player.is_moving {
            pending |= runner.hero.has_forced_route();
        } else {
            assert!(!runner.hero.has_forced_route(), "armed at rest");
        }
    }
    assert!(pending, "a route installed mid-step waits for the arrival");
}

#[test]
fn forced_routes_step_events_that_show_no_page() {
    // The v2 game's bookshelf routes the gem, whose page waits
    // for the self variable the route itself sets. The route is the
    // character's own, so it runs with no page shown.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![move_route(8, ROUTE_SKIP, &[(2, &[])]), message("done")];
    let mut gem = visible(test_event(8, 6, 6, 0, Vec::new()));
    require(&mut gem, 0, 1_100_000, 1);
    let events = [
        visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands)),
        gem,
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    talk(&mut runner, &mut player, &events, &world);
    assert!(runner.active_page(&events[1]).is_none());
    let idle = held(None, false);
    for _ in 0..40 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(runner.event_position(1, &events[1]), (7, 6));
    assert_eq!(runner.world.routes_running, []);
}

#[test]
fn a_pageless_events_idle_animation_runs_on_after_its_route_ends() {
    // The idle animation belongs to the character: an event with no page
    // keeps cycling once the route that turned it on is over.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    use crate::actor::route;
    let settings: &[(u8, &[i32])] = &[(route::SET_SPRITE, &[1]), (route::OPTION_FIRST, &[])];
    let commands = vec![move_route(8, ROUTE_SKIP, settings), message("done")];
    let mut pageless = test_event(8, 6, 6, 0, Vec::new());
    pageless.pages = vec![];
    let events = [
        visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands)),
        pageless,
    ];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    talk(&mut runner, &mut player, &events, &world);
    assert_eq!(
        runner.actors[1].sprite.as_deref(),
        Some("CharaChip/Mask.png")
    );
    assert!(!runner.actors[1].has_forced_route());

    let idle = held(None, false);
    let mut columns = vec![runner.actors[1].sheet_column()];
    for _ in 0..100 {
        runner.tick(&mut player, &idle, &events, &world);
        columns.push(runner.actors[1].sheet_column());
    }
    columns.dedup();
    assert_eq!(columns.get(..5), Some([1, 2, 1, 0, 1].as_slice()));
    assert_eq!(runner.event_position(1, &events[1]), (6, 6));
}

#[test]
fn pageless_events_do_not_wander_without_a_forced_route() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut gem = routed(test_event(8, 6, 6, 0, Vec::new()), &[2], 0);
    require(&mut gem, 0, 1_100_000, 1);
    let events = [gem];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    for _ in 0..60 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!(runner.event_position(0, &events[0]), (6, 6));
}

#[test]
fn the_mouse_position_is_shown_in_system_variables_71_and_72() {
    // CE 40 turns "Mouse X / Y" into the tile that was clicked.
    use crate::input::MouseState;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let scope = trigger_scope(runner.map_id);
    let click = InputSnapshot {
        mouse: MouseState {
            x: 123,
            y: 45,
            left: true,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    runner.tick(&mut player, &click, &[], &world);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_071), 123);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_072), 45);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_071), 0);
}

#[test]
fn the_wheel_of_each_tick_is_added_for_system_variable_76_to_take() {
    use crate::input::MouseState;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let scope = trigger_scope(runner.map_id);
    let wheel = |notches| InputSnapshot {
        mouse: MouseState {
            wheel: notches,
            ..MouseState::default()
        },
        ..InputSnapshot::default()
    };
    runner.tick(&mut player, &wheel(2), &[], &world);
    runner.tick(&mut player, &wheel(-1), &[], &world);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_076), 1);
    runner.tick(&mut player, &wheel(0), &[], &world);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_076), 0, "taken");
}

#[test]
fn the_hero_moving_variable_follows_the_hero() {
    // System variable 35, "Hero Moving? (1=YES)".
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let scope = trigger_scope(runner.map_id);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 0);
    runner.tick(&mut player, &held(Some(Direction::Up), false), &[], &world);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert!(player.is_moving);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 1);
    for _ in 0..DEFAULT_WALK_TICKS + 2 {
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert!(!player.is_moving);
    assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 0);
}

#[test]
fn touch_events_that_finish_at_once_do_not_stop_walking() {
    // A Sample Game encounter: a touch area whose only command (a common
    // event call) is skipped.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut event = test_event(0, 4, 4, TRIGGER_PLAYER_TOUCH, vec![]);
    event.pages[0].commands = vec![command(210, &[500037])];
    (event.pages[0].contact_width, event.pages[0].contact_height) = (8, 8);
    let events = [event];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    let mut signals = Vec::new();
    for _ in 0..=DEFAULT_WALK_TICKS {
        signals.extend(runner.tick(&mut player, &right, &events, &world));
    }
    // Arrived on (5, 4) and chained the next step without a pause.
    assert_eq!(signals, vec![InterpreterSignal::Completed]);
    assert_eq!(
        (player.tile_x, player.target_x, player.is_moving),
        (5, 6, true)
    );
}

#[test]
fn a_key_let_go_on_the_tick_after_an_arrival_stops_the_hero_on_that_tile() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    runner.walk_release_stops = true;
    runner.world.variables.system.insert(37, 1);
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..=DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &right, &[], &world);
    }
    // Arrived on (5, 4) and committed the next step, which has not run a tick.
    assert_eq!(
        (player.tile_x, player.target_x, player.is_moving),
        (5, 6, true)
    );
    assert!(player.is_unstarted_chained_step());
    assert!(player.followers[0].is_moving);

    // The key is up on the next tick: the step is taken back before it runs.
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert!(!player.is_moving);
    assert_eq!(
        (player.tile_x, player.target_x, player.step_progress),
        (5, 5, 0)
    );
    assert_eq!(player.animation_column(), crate::player::NEUTRAL_COLUMN);
    assert!(player.followers.iter().all(|follower| !follower.is_moving));
    for _ in 0..DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert_eq!(player.position(), HalfPoint::of_tile(5, 4));
}

#[test]
fn a_keyboard_release_on_the_tick_after_an_arrival_keeps_the_next_step() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..=DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &right, &[], &world);
    }
    assert!(player.is_unstarted_chained_step());

    for _ in 0..DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert_eq!(player.position(), HalfPoint::of_tile(6, 4));
}

#[test]
fn a_held_key_or_a_tap_still_walks_whole_steps() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // A key held on: the chain goes on past the arrival.
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..=2 * DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &right, &[], &world);
    }
    assert_eq!(
        (player.tile_x, player.target_x, player.is_moving),
        (6, 7, true)
    );
    // A tap of one tick from standstill walks its whole step after the key is up.
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &right, &[], &world);
    for _ in 0..=DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert_eq!(player.position(), HalfPoint::of_tile(5, 4));
    assert!(!player.is_moving);
}

#[test]
fn a_step_chained_toward_a_direction_command_126_disables_is_taken_back() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let right = held(Some(Direction::Right), false);
    for _ in 0..=DEFAULT_WALK_TICKS {
        runner.tick(&mut player, &right, &[], &world);
    }
    assert!(player.is_unstarted_chained_step());
    // The key is still down, but the hero may no longer walk that way: nothing steers it.
    runner.world.key_permissions.movement.right = false;
    runner.tick(&mut player, &right, &[], &world);
    assert_eq!(
        (player.tile_x, player.is_moving, player.step_progress),
        (5, false, 0)
    );
}

#[test]
fn transfers_pause_the_event_for_the_host() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let transfer = command(130, &[-1, 12, 24, 2, 16]);
    let events = [test_event(6, 4, 3, TRIGGER_PLAYER_TOUCH, vec![transfer])];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let mut signals = Vec::new();
    for _ in 0..=DEFAULT_WALK_TICKS {
        signals.extend(runner.tick(
            &mut player,
            &held(Some(Direction::Up), false),
            &events,
            &world,
        ));
    }
    let expected = InterpreterSignal::MapTransfer {
        target: -1,
        map_id: 2,
        x: 24,
        y: 48,
        flags: 16,
        direction: None,
    };
    assert_eq!(signals, vec![expected]);
    assert_eq!((player.tile_y, player.is_moving), (3, false));
    // The host warps the player; the event then finishes.
    player.warp(12, 24);
    let next = runner.tick(&mut player, &InputSnapshot::default(), &events, &world);
    assert_eq!(next, Some(InterpreterSignal::Completed));
    assert_eq!((player.tile_x, player.tile_y), (12, 24));
}

/// Page `page` of `event` shows while `variable == value`.
fn require(event: &mut WolfMapEvent, page: usize, variable: i32, value: i32) {
    let page = &mut event.pages[page];
    page.condition_operators[0] = 0x21;
    page.condition_variables[0] = variable;
    page.condition_values[0] = value;
}

#[test]
fn the_highest_page_whose_conditions_hold_is_active() {
    // Sample Game "Chest": page 1 (opened) while self variable 0 is 1.
    let mut chest = test_event(12, 7, 15, TRIGGER_ACTION_KEY, vec![]);
    chest.pages.push(chest.pages[0].clone());
    require(&mut chest, 1, 1_100_000, 1);
    let mut vars = VariableStore::new();
    assert_eq!(active_page_index(&chest, &vars, 1), Some(0));
    let scope = EventScope {
        map_id: 1,
        event_id: 12,
    };
    vars.set_int(scope, 1_100_000, 1);
    assert_eq!(active_page_index(&chest, &vars, 1), Some(1));
    // Self variables are per map: the same event ID elsewhere is closed.
    assert_eq!(active_page_index(&chest, &vars, 2), Some(0));
    // The town chest stores the condition as 1000000.
    require(&mut chest, 1, 1_000_000, 1);
    assert_eq!(active_page_index(&chest, &vars, 1), Some(1));
}

#[test]
fn events_without_a_valid_page_are_hidden() {
    // Sample Game "Yuichi": shown while self variable 0 is 0.
    let mut yuichi = test_event(0, 9, 15, TRIGGER_ACTION_KEY, vec![message("Hi")]);
    require(&mut yuichi, 0, 1_100_000, 0);
    let mut runner = EventRunner::new();
    runner.map_id = 1;
    let events = [yuichi];
    assert!(runner.active_page(&events[0]).is_some());
    let scope = EventScope {
        map_id: 1,
        event_id: 0,
    };
    runner.world.variables.set_int(scope, 1_100_000, 1);
    assert!(runner.active_page(&events[0]).is_none());
    // Unknown comparisons and other operators.
    let mut odd = test_event(1, 0, 0, TRIGGER_ACTION_KEY, vec![]);
    odd.pages[0].condition_operators[0] = 0x91;
    assert_eq!(active_page_index(&odd, &VariableStore::new(), 1), None);
    odd.pages[0].condition_operators[0] = 0x01; // '>' 0
    odd.pages[0].condition_variables[0] = 2_000_000;
    let mut vars = VariableStore::new();
    assert_eq!(active_page_index(&odd, &vars, 1), None);
    vars.set_int(scope, 2_000_000, 1);
    assert_eq!(active_page_index(&odd, &vars, 1), Some(0));
}

#[test]
fn opening_a_chest_switches_its_page() {
    // Sample Game town "Chest": page 0 sets self variable 0 and shows a
    // message; page 1 (open) has no commands.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let open_it = vec![
        command(121, &[1_100_000, 1, 0, 0]),
        message("The chest contained the Dungeon Key!"),
    ];
    let mut chest = test_event(12, 4, 5, TRIGGER_ACTION_KEY, open_it);
    chest.pages.push(
        test_event(12, 4, 5, TRIGGER_ACTION_KEY, vec![])
            .pages
            .remove(0),
    );
    chest.pages[0].graphic_tile_id = 863;
    chest.pages[1].graphic_tile_id = 871;
    require(&mut chest, 1, 1_000_000, 1);
    let events = [chest];
    let mut runner = EventRunner::new();
    runner.map_id = 1;
    let mut player = Player::new(4, 4);
    assert_eq!(
        runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
        Some(863)
    );
    let opened = talk(&mut runner, &mut player, &events, &world);
    assert_eq!(opened, shown("The chest contained the Dungeon Key!"));
    // The page switches as soon as the variable is set.
    assert_eq!(
        runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
        Some(871)
    );
    type_out(&mut runner, &mut player, &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    let done = runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(done, Some(InterpreterSignal::Completed));
    // Talking to it again runs page 1: nothing to show.
    runner.tick(&mut player, &held(None, false), &events, &world);
    let again = talk(&mut runner, &mut player, &events, &world);
    assert_eq!(again, Some(InterpreterSignal::Completed));
}

#[test]
fn choices_take_cursor_and_cancel_presses() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut prompt = command(102, &[0x32]);
    prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
    let mut yes = message("Yes!");
    yes.branch_depth = 1;
    let mut no = message("No!");
    no.branch_depth = 1;
    let script = vec![
        prompt,
        command(401, &[2]),
        yes,
        command(401, &[3]),
        no,
        command(499, &[]),
    ];
    let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let started = talk(&mut runner, &mut player, &events, &world);
    assert!(matches!(
        started,
        Some(InterpreterSignal::ShowChoices { .. })
    ));
    idle_choice_opening(&mut runner, &mut player, &events, &world);
    // Holding down moves the cursor once, not every tick.
    for _ in 0..5 {
        runner.tick(
            &mut player,
            &held(Some(Direction::Down), false),
            &events,
            &world,
        );
    }
    assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(1));
    assert_eq!(
        (player.tile_x, player.tile_y),
        (4, 4),
        "movement stays locked"
    );
    // The choice window takes the press after the hero's input;
    // the picked case runs on the next tick.
    let pressed = runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(pressed, None);
    assert_eq!(runner.interpreter.choices(), None);
    let picked = runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(picked, shown("No!"));
    // A host is told the pick and both messages, in the order the player met them.
    assert_eq!(
        runner.world.said.take(),
        [
            crate::Said::Choice("No".to_owned()),
            crate::Said::Message("No!".to_owned()),
        ]
    );
}

#[test]
fn a_choice_below_a_message_opens_once_the_message_is_all_shown() {
    // The question stops at a `\!`: there is no choice window until the rest of it
    // has shown, and a press that passes a stop cannot answer.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut prompt = command(102, &[0x32]);
    prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
    let script = vec![
        message("Ready?\\!\nReally?\\!"),
        prompt,
        command(401, &[2]),
        command(401, &[3]),
        command(499, &[]),
    ];
    let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
    let open = |adjusted_version: i32| {
        let mut runner = EventRunner::new();
        runner.compat = CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
        let mut player = Player::new(4, 4);
        talk(&mut runner, &mut player, &events, &world);
        for _ in 0..60 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        (runner, player)
    };
    let (mut runner, mut player) = open(224);
    assert_eq!(runner.shown_choices(), None, "held at the stop");
    // Past the first stop, then past the one that ends the message.
    for _ in 0..2 {
        runner.tick(&mut player, &held(None, true), &events, &world);
        for _ in 0..60 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
    }
    assert_eq!(runner.shown_choices().map(|p| p.cursor), Some(0));
    assert_eq!(open(300).0.shown_choices(), None, "in every version");
    // The window only starts to open then: a press two updates later is not an answer yet.
    let (mut runner, mut player) = open(224);
    runner.tick(&mut player, &held(None, true), &events, &world);
    for _ in 0..60 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    for confirm in [true, false, true, false] {
        runner.tick(&mut player, &held(None, confirm), &events, &world);
    }
    assert!(runner.shown_choices().is_some());
}

#[test]
fn held_choice_cursors_repeat_by_the_key_repeat_and_the_frame_step() {
    // The cursor reads the 4-dir code with key repeat:
    // the press, then system variable 15's wait (16),
    // then every 16's (5), both divided by the frame step; each move
    // plays system variable 18's sound.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut prompt = command(102, &[0x03]);
    prompt.str_args = ["A", "B", "C"].map(wolf_parsers::WolfString::new).to_vec();
    let script = vec![prompt, command(499, &[])];
    let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
    for (frame_step, ticks, moves) in [(1, 27, 4), (2, 15, 5)] {
        let mut runner = EventRunner::new();
        runner.world.frame_step = frame_step;
        runner.world.databases.system = Some(crate::test_support::test_system_database().into());
        runner.world.variables.system.insert(18, 1);
        let mut player = Player::new(4, 4);
        talk(&mut runner, &mut player, &events, &world);
        idle_choice_opening(&mut runner, &mut player, &events, &world);
        runner.take_sounds();
        let down = held(Some(Direction::Down), false);
        for _ in 0..ticks {
            runner.tick(&mut player, &down, &events, &world);
        }
        // At a step of 1: ticks 0, 16, 21, 26; at 2: 0, 8, 10, 12, 14.
        let sounds = runner.take_sounds();
        assert_eq!(sounds.len(), moves, "step {frame_step}");
        assert!(
            sounds
                .iter()
                .all(|s| s.file == "SystemFile/SE_Cursor.ogg" && s.channel == -1)
        );
        let cursor = runner.interpreter.choices().map(|p| p.cursor);
        assert_eq!(cursor, Some(moves % 3), "step {frame_step}");
    }
}

/// A message followed by a Yes / No choice, as an action-key event.
fn asked(question: &str) -> Vec<wolf_parsers::command::EventCommand> {
    let mut prompt = command(102, &[0x32]);
    prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
    let mut yes = message("Yes!");
    yes.branch_depth = 1;
    let mut no = message("No!");
    no.branch_depth = 1;
    vec![
        message(question),
        prompt,
        command(401, &[2]),
        yes,
        command(401, &[3]),
        no,
        command(499, &[]),
    ]
}

#[test]
fn a_message_before_choices_shows_with_them_and_they_wait_for_the_typewriter() {
    // a 101 whose next command is a 102 sets that one up at
    // once, so both windows are open together; the choice window reads
    // no keys until the message is all shown.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        asked("Stay here a while longer?"),
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let opened = talk(&mut runner, &mut player, &events, &world);
    assert!(matches!(
        opened,
        Some(InterpreterSignal::ShowChoices { .. })
    ));
    assert_eq!(runner.message(), Some("Stay here a while longer?"));
    assert!(!runner.shown_message().unwrap().is_complete());
    // A press of down while the text types does nothing...
    let down = held(Some(Direction::Down), false);
    for _ in 0..3 {
        runner.tick(&mut player, &down, &events, &world);
        assert!(!runner.shown_message().unwrap().is_complete());
        assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(0));
    }
    // ...and once it is all shown the window answers new presses.
    type_out(&mut runner, &mut player, &events, &world);
    idle_choice_opening(&mut runner, &mut player, &events, &world);
    runner.tick(&mut player, &down, &events, &world);
    assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(1));
    runner.tick(&mut player, &held(None, false), &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(runner.interpreter.choices(), None);
    assert_eq!(runner.message(), None, "the answer closes the message too");
    let picked = runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(picked, shown("No!"));
}

#[test]
fn finishing_the_message_reveal_shows_it_without_the_typewriter() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            message("A fairly long line of text that types slowly\\.\\.\\!then more"),
            message("Bye"),
        ],
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.finish_message_reveal();
    assert!(runner.shown_message().is_none(), "no message, nothing done");
    talk(&mut runner, &mut player, &events, &world);
    assert!(!runner.shown_message().unwrap().is_complete());
    runner.finish_message_reveal();
    let held_message = runner.shown_message().unwrap();
    assert!(held_message.awaits_confirm(), "held at the `\\!`");
    assert!(!held_message.is_complete());
    // A fresh press releases the bang; finishing again completes the text.
    runner.tick(&mut player, &held(None, false), &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    runner.finish_message_reveal();
    assert!(runner.shown_message().unwrap().is_complete());
    // A press closes it and the next message opens.
    runner.tick(&mut player, &held(None, false), &events, &world);
    let next = runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(next, None);
}

#[test]
fn system_variable_20_follows_the_choice_cursor() {
    // the cursor row while a choice is
    // open, -1 before the first one and again after it closes.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        asked("Well?"),
    ))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    assert_eq!(runner.world.variables.system_var(20), -1, "at boot");
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.variables.system_var(20), -1, "no window");
    talk(&mut runner, &mut player, &events, &world);
    assert_eq!(runner.world.variables.system_var(20), -1, "below the text");
    type_out(&mut runner, &mut player, &events, &world);
    idle_choice_opening(&mut runner, &mut player, &events, &world);
    assert_eq!(runner.world.variables.system_var(20), 0, "opened");
    runner.tick(
        &mut player,
        &held(Some(Direction::Down), false),
        &events,
        &world,
    );
    assert_eq!(runner.world.variables.system_var(20), 1, "moved");
    runner.tick(&mut player, &held(None, false), &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(runner.world.variables.system_var(20), -1, "closed");
}

#[test]
fn the_frame_step_scales_the_screen_countdowns_the_runner_ticks() {
    // at 30 frames a second the screen
    // tone and the transition finish in half the ticks.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let idle = |frame_step: u32, ticks: usize| {
        let mut runner = EventRunner::new();
        runner.world.frame_step = frame_step;
        runner.world.screen_tone.change([200, 100, 100], 3);
        let settings = crate::transition::Transition {
            image: None,
            frames: 4,
            wait: false,
        };
        runner.world.screen_transition.execute(&settings);
        let mut player = Player::new(4, 4);
        for _ in 0..ticks {
            runner.tick(&mut player, &held(None, false), &[], &world);
        }
        (
            runner.world.screen_tone.offsets(),
            runner.world.screen_transition.is_running(),
        )
    };
    assert_eq!(idle(1, 2), ([64, 0, 0], true));
    assert_eq!(idle(2, 2), ([128, 0, 0], false));
    assert_eq!(idle(2, 3), ([255, 0, 0], false), "arrived a tick later");
    assert_eq!(idle(1, 5), ([255, 0, 0], false));
}

#[test]
fn events_cannot_write_system_variable_20() {
    // A write to variable 20 does nothing.
    let mut variables = crate::variables::VariableStore::default();
    let scope = EventScope {
        map_id: 1,
        event_id: 1,
    };
    assert!(!variables.set_int(scope, 9_000_020, 5));
    assert_eq!(variables.system_var(20), -1);
}

// ---- autorun and parallel map events -----------------------------------

#[test]
fn autorun_map_events_start_by_themselves_and_restart_while_shown() {
    // Event 4 (autorun) counts its passes in V[0]; on the third pass it
    // sets its self variable 0, which hides the page. Event 2 is also
    // autorun but its page needs V[9] == 1: the first shown by map order
    // wins, and map events go before autorun common events. Each end
    // starts the next in the same tick, pages brought up to date first.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut counter = test_event(
        4,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![
            command(121, &[2_000_000, 1, 0, 0x100]),
            command(111, &[1, 2_000_000, 3, 2]),
            command(401, &[1]),
            at(1, command(121, &[1_100_000, 1, 0, 0])),
            command(499, &[]),
        ],
    );
    require(&mut counter, 0, 1_100_000, 0);
    let mut later = test_event(2, 2, 1, TRIGGER_AUTORUN, vec![message("second")]);
    require(&mut later, 0, 2_000_009, 1);
    let events = [later, counter];
    let common = triggered_common_event(
        5,
        0x21,
        2_000_001,
        0,
        vec![command(121, &[2_000_002, 1, 0, 0x100]), command(180, &[1])],
    );
    let mut runner = runner_with(&[common]);
    let mut player = Player::new(4, 4);
    let left = held(Some(Direction::Left), false);
    let signal = runner.tick(&mut player, &left, &events, &world);
    assert_eq!(signal, Some(InterpreterSignal::Completed));
    assert_eq!(v(&runner, 0), 3, "three passes, restarted at each end");
    assert_eq!(v(&runner, 2), 1, "then, hidden, the common event");
    assert!(runner.is_busy(), "in its wait");
    assert_eq!((player.tile_x, player.is_moving), (4, false), "held");
    // The other autorun event shows its page once V[9] == 1; it starts
    // when the common event's pass ends, before the common event again.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_009, 1);
    assert_eq!(runner.find_autorun_event(&events), Some(0));
    assert_eq!(
        runner.tick(&mut player, &left, &events, &world),
        shown("second")
    );
    assert_eq!(runner.interpreter.event_id(), Some(2));
    assert_eq!(v(&runner, 2), 1);
}

#[test]
fn autorun_pages_that_end_at_once_stop_at_the_frame_limit() {
    // An empty autorun page ends and restarts at once, as long as it is
    // shown; Game.exe gives up on the frame at 5,000,000 commands.
    // Each run counts one command, its list end.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(0, 1, 1, TRIGGER_AUTORUN, Vec::new())];
    let mut runner = EventRunner::new();
    runner.frame_command_limit = 50;
    let mut player = Player::new(4, 4);
    let before = runner.interpreter.executed();
    let signal = runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(signal, Some(InterpreterSignal::Completed));
    assert_eq!(runner.interpreter.executed() - before, 50);
    assert!(!runner.is_busy());
    assert_eq!((player.tile_x, player.is_moving), (4, false), "held");
}

#[test]
fn system_variable_108_counts_each_frame_from_zero() {
    // Game.exe resets its command counter at the start of every frame;
    // the count of the frame just run stays readable until the next.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(0, 1, 1, TRIGGER_AUTORUN, Vec::new())];
    let mut runner = EventRunner::new();
    runner.frame_command_limit = 50;
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.variables.system_var(108), 50);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.variables.system_var(108), 50, "reset, not 100");
    let idle = &mut EventRunner::new();
    idle.world.variables.frame_commands = 9;
    idle.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(idle.world.variables.system_var(108), 0);
}

#[test]
fn parallel_map_events_run_beside_the_main_event_until_their_page_changes() {
    // Event 7 adds 1 to V[0] and waits a tick: one pass every 2 ticks,
    // also while a message is shown. Page 1 (self variable 0 == 1) adds
    // 10 instead and starts from its first command.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut pulse = test_event(
        7,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[1])],
    );
    pulse.pages.push(pulse.pages[0].clone());
    pulse.pages[1].commands = vec![command(121, &[2_000_000, 10, 0, 0x100]), command(180, &[5])];
    require(&mut pulse, 1, 1_100_000, 1);
    let greeter = visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")]));
    let events = [pulse, greeter];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    let none = held(None, false);
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(v(&runner, 0), 1);
    assert!(runner.parallel_events.is_running(7), "waiting its tick");
    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
    hold_for(&mut runner, &mut player, none, &events, &world, 3);
    assert_eq!(v(&runner, 0), 3, "beside the message");
    assert!(runner.is_busy());

    // Mid-wait the page switches: the run starts over on page 1.
    let scope = EventScope {
        map_id: 1,
        event_id: 7,
    };
    runner.world.variables.set_int(scope, 1_100_000, 1);
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(v(&runner, 0), 13);
    hold_for(&mut runner, &mut player, none, &events, &world, 5);
    assert_eq!(v(&runner, 0), 13, "in its 5-tick wait");
    // Hidden: the run stops.
    runner.world.variables.set_int(scope, 1_100_000, 2);
    let mut hidden = events.clone();
    require(&mut hidden[0], 0, 1_100_000, 0);
    require(&mut hidden[0], 1, 1_100_000, 1);
    hold_for(&mut runner, &mut player, none, &hidden, &world, 10);
    assert_eq!(v(&runner, 0), 13);
    assert!(!runner.parallel_events.is_running(7));
}

#[test]
fn a_choice_window_reads_no_keys_on_the_four_updates_after_it_opens() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![choice_command(["A", "B"])],
    ))];
    for (idle, answered) in [(3, false), (4, true)] {
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        talk(&mut runner, &mut player, &events, &world);
        for _ in 0..idle {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(
            runner.interpreter.choices().is_none(),
            answered,
            "confirm on update {}",
            idle + 1
        );
    }
}

/// A choice command over `options`.
fn choice_command(options: [&str; 2]) -> EventCommand {
    let mut prompt = command(102, &[0x32]);
    prompt.str_args = options.map(wolf_parsers::WolfString::new).to_vec();
    prompt
}

#[test]
fn a_parallel_map_events_choices_are_the_choice_window_and_answer_to_the_keys() {
    // A parallel page asks and the main event is idle: the host draws the prompt the parallel run
    // holds, its cursor follows the keys, and the sound of the answer is the run's own.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let asker = test_event(
        7,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![
            choice_command(["Continue", "Bad end"]),
            command(401, &[2]),
            at(1, command(121, &[2_000_000, 1, 0, 0x100])),
            command(401, &[3]),
            at(1, command(121, &[2_000_000, 2, 0, 0x100])),
            command(499, &[]),
        ],
    );
    let events = [asker];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.interpreter.choices(), None, "not the main event's");
    let prompt = runner.shown_choices().expect("the parallel run's prompt");
    assert_eq!(prompt.options, ["Continue", "Bad end"]);
    assert_eq!(prompt.cursor, 0);
    assert_eq!(
        runner.world.variables.system_var(SYSTEM_CHOICE_CURSOR),
        0,
        "the cursor row is the shown prompt's"
    );
    // The host's own pointing at a row moves that prompt's cursor.
    assert!(runner.set_choice_cursor(1));
    assert_eq!(runner.shown_choices().map(|p| p.cursor), Some(1));
    assert!(!runner.set_choice_cursor(2), "no such option");
    // Confirm answers it; the picked case runs and the window closes.
    idle_choice_opening(&mut runner, &mut player, &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(v(&runner, 0), 2, "the second case");
    // The page is parallel, so it asks again from the top: a fresh prompt on its first row.
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.shown_choices().map(|p| p.cursor), Some(0));
}

#[test]
fn a_background_message_above_a_question_is_typed_before_the_window_opens() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let list = vec![
        message("Take the tutorial?"),
        choice_command(["Yes", "No"]),
        command(401, &[2]),
        at(1, command(121, &[2_000_000, 1, 0, 0x100])),
        command(401, &[3]),
        command(499, &[]),
    ];
    let page = [test_event(7, 1, 1, TRIGGER_PARALLEL, list.clone())];
    let common = triggered_common_event(5, 0x23, 2_000_001, 0, list);
    for (events, common) in [(&page[..], Vec::new()), (&[][..], vec![common])] {
        let mut runner = runner_with(&common);
        runner.compat = CompatProfile::from_adjusted_version(224, 0xC4);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), events, &world);
        assert!(!runner.shown_message().expect("shown").is_complete());
        assert_eq!(runner.shown_choices(), None, "held below the message");
        for _ in 0..200 {
            if runner.shown_choices().is_some() {
                break;
            }
            runner.tick(&mut player, &held(None, false), events, &world);
        }
        assert!(runner.shown_message().expect("still shown").is_complete());
        assert!(runner.shown_choices().is_some());
        idle_choice_opening(&mut runner, &mut player, events, &world);
        runner.tick(&mut player, &held(None, true), events, &world);
        runner.tick(&mut player, &held(None, false), events, &world);
        assert_eq!(v(&runner, 0), 1, "the answer reached the run");
    }
}

#[test]
fn a_background_question_holds_the_hero() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        7,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![choice_command(["Yes", "No"]), command(499, &[])],
    )];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert!(runner.shown_choices().is_some());
    for _ in 0..30 {
        runner.tick(
            &mut player,
            &held(Some(Direction::Down), false),
            &events,
            &world,
        );
    }
    assert_eq!((player.tile_x, player.tile_y), (4, 4));
}

#[test]
fn a_second_question_waits_for_the_window_the_first_one_holds() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let asker = triggered_common_event(
        5,
        0x23,
        2_000_001,
        0,
        vec![choice_command(["Parallel A", "Parallel B"])],
    );
    let talker = test_event(
        3,
        4,
        5,
        TRIGGER_AUTORUN,
        vec![
            message("Main?"),
            choice_command(["Main A", "Main B"]),
            command(401, &[2]),
            at(1, command(121, &[2_000_000, 1, 0, 0x100])),
            command(401, &[3]),
            command(499, &[]),
        ],
    );
    let events = [talker];
    let mut runner = runner_with(&[asker]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.message(), Some("Main?"));
    assert!(runner.interpreter.choices().is_some());
    assert!(
        runner.parallel.choosing().is_none(),
        "one choice window for every event"
    );
    type_out(&mut runner, &mut player, &events, &world);
    idle_choice_opening(&mut runner, &mut player, &events, &world);
    runner.tick(&mut player, &held(None, true), &events, &world);
    assert_eq!(
        runner.interpreter.choices(),
        None,
        "the press answers it alone"
    );
    // The window is free: the main event goes on and the other question opens.
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(v(&runner, 0), 1);
}

#[test]
fn a_parallel_common_events_choices_are_shown_too() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let asker = triggered_common_event(
        5,
        0x23,
        2_000_001,
        0,
        vec![choice_command(["Yes", "No"]), command(499, &[])],
    );
    let mut runner = runner_with(&[asker]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.interpreter.choices(), None);
    assert_eq!(
        runner.shown_choices().map(|p| p.options[1].as_str()),
        Some("No")
    );
    assert!(runner.set_choice_cursor(1));
    assert_eq!(runner.shown_choices().map(|p| p.cursor), Some(1));
}

// ---- a window whose background event stopped ---------------------------

/// Runs only while V[1] == 0, turns V[1] on, then does `rest`.
fn self_stopping(rest: Vec<EventCommand>) -> Vec<EventCommand> {
    let mut list = vec![command(121, &[2_000_001, 1, 0, 0])];
    list.extend(rest);
    list
}

/// The window of an event that has stopped holds the hero and takes a confirm; the commands
/// after it never run.
fn closes_the_left_window(
    runner: &mut EventRunner,
    player: &mut Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
) {
    let down = held(Some(Direction::Down), false);
    for _ in 0..30 {
        runner.tick(player, &down, events, world);
    }
    assert_eq!(runner.message(), Some("Still here?"));
    assert_eq!((player.tile_x, player.tile_y), (4, 4), "the hero is held");
    type_out(runner, player, events, world);
    runner.tick(player, &held(None, true), events, world);
    runner.tick(player, &held(None, false), events, world);
    assert_eq!(runner.message(), None, "confirm closes it");
    for _ in 0..30 {
        runner.tick(player, &down, events, world);
    }
    assert_ne!((player.tile_x, player.tile_y), (4, 4), "the hero is free");
    assert_eq!(v(runner, 0), 0, "nothing after the window runs");
}

fn after_the_window() -> EventCommand {
    command(121, &[2_000_000, 9, 0, 0])
}

#[test]
fn a_message_stays_open_when_its_common_events_condition_turns_false() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let list = self_stopping(vec![message("Still here?"), after_the_window()]);
    let mut runner = runner_with(&[triggered_common_event(5, 0x22, 2_000_001, 0, list)]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &[], &world);
    closes_the_left_window(&mut runner, &mut player, &[], &world);
}

/// A parallel page that stops being the event's page once it has set V[1].
fn page_that_leaves(rest: Vec<EventCommand>) -> WolfMapEvent {
    let mut event = test_event(7, 1, 1, TRIGGER_PARALLEL, self_stopping(rest));
    event.pages.push(
        test_event(7, 1, 1, TRIGGER_ACTION_KEY, vec![])
            .pages
            .remove(0),
    );
    require(&mut event, 1, 2_000_001, 1);
    event
}

#[test]
fn a_message_stays_open_when_its_map_event_changes_page() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [page_that_leaves(vec![
        message("Still here?"),
        after_the_window(),
    ])];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    closes_the_left_window(&mut runner, &mut player, &events, &world);
}

#[test]
fn a_message_stays_open_over_a_map_change() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        7,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![message("Still here?"), after_the_window()],
    )];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    runner.map_id = 2;
    runner.reset_actors(&[]);
    closes_the_left_window(&mut runner, &mut player, &[], &world);
}

#[test]
fn a_left_question_opens_takes_an_answer_and_lets_the_waiting_event_ask() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let leaver = triggered_common_event(
        5,
        0x22,
        2_000_001,
        0,
        self_stopping(vec![
            message("Still here?"),
            choice_command(["Yes", "No"]),
            command(401, &[2]),
            at(1, after_the_window()),
            command(499, &[]),
        ]),
    );
    let waiter = triggered_common_event(6, 0x22, 2_000_001, 1, vec![message("Next")]);
    let mut runner = runner_with(&[leaver, waiter]);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &[], &world);
    for _ in 0..200 {
        if runner.shown_choices().is_some() {
            break;
        }
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert_eq!(runner.message(), Some("Still here?"), "the waiter waits");
    assert!(runner.set_choice_cursor(1));
    assert!(runner.set_choice_cursor(0));
    idle_choice_opening(&mut runner, &mut player, &[], &world);
    runner.tick(&mut player, &held(None, true), &[], &world);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(runner.shown_choices(), None);
    assert_eq!(runner.message(), Some("Next"));
    assert_eq!(v(&runner, 0), 0, "the answer goes nowhere");
}

#[test]
fn a_load_drops_a_left_window() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [page_that_leaves(vec![message("Still here?")])];
    let list = self_stopping(vec![message("Still here?")]);
    let common = triggered_common_event(5, 0x22, 2_000_001, 0, list);
    for (events, common) in [(&events[..], Vec::new()), (&[][..], vec![common])] {
        let mut runner = runner_with(&common);
        let mut player = Player::new(4, 4);
        for _ in 0..3 {
            runner.tick(&mut player, &held(None, false), events, &world);
        }
        assert_eq!(runner.message(), Some("Still here?"));
        runner.purge_execution_state();
        assert_eq!(runner.message(), None);
    }
}

// ---- autorun and parallel common events --------------------------------

fn runner_with(events: &[wolf_parsers::CommonEvent]) -> EventRunner {
    let mut runner = EventRunner::new();
    runner.map_id = 1;
    runner.world.common_events = CommonEvents::new(events);
    runner
}

fn v(runner: &EventRunner, n: i32) -> i32 {
    runner
        .world
        .variables
        .get_int(trigger_scope(1), 2_000_000 + n)
}

#[test]
fn autorun_common_events_hold_the_player_while_their_condition_holds() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Autorun while V[1] == 1 (0x21); counts its passes in V[0].
    let autorun = triggered_common_event(
        5,
        0x21,
        2_000_001,
        1,
        vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[1])],
    );
    let mut runner = runner_with(&[autorun]);
    let mut player = Player::new(4, 4);
    let left = held(Some(Direction::Left), false);
    hold_for(
        &mut runner,
        &mut player,
        left,
        &[],
        &world,
        DEFAULT_WALK_TICKS,
    );
    hold_for(&mut runner, &mut player, held(None, false), &[], &world, 20);
    let x = player.tile_x;
    assert!(x < 4 && !runner.is_busy(), "off: walks");
    assert_eq!(v(&runner, 0), 0);

    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_001, 1);
    hold_for(&mut runner, &mut player, left, &[], &world, 10);
    // Each pass ends one tick after it starts, and its end starts the
    // next pass at once: one pass per tick.
    assert_eq!(v(&runner, 0), 10, "restarts after each pass");
    assert_eq!((player.tile_x, player.is_moving), (x, false), "held");
    runner.tick(&mut player, &left, &[], &world);
    assert!(runner.is_busy());
    assert_eq!(runner.interpreter.root_common_event(), Some(5));
    assert_eq!(
        runner.interpreter.scope().map(|scope| scope.event_id),
        Some(NO_MAP_EVENT)
    );

    // Off: the pass running ends, and the player walks again.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_001, 0);
    hold_for(&mut runner, &mut player, left, &[], &world, 2);
    assert!(!runner.is_busy() && player.is_moving);
    assert_eq!(v(&runner, 0), 11);
}

#[test]
fn a_hero_route_reads_the_common_selves_of_the_common_event_that_issued_it() {
    // CE 40's shape: a parallel common event steps the hero with
    // `54 [CSelf54, CSelf55]`. The route runs later, in the hero's own
    // scope, yet its variables follow the common event: read raw they
    // pointed far right, read as 0 up and left; here they say (4, 8),
    // straight down from the hero.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let step = triggered_common_event(
        5,
        0x23,
        2_000_000,
        0,
        vec![move_route(-2, ROUTE_SKIP, &[(54, &[1_600_054, 1_600_055])])],
    );
    let mut runner = runner_with(&[step]);
    runner.world.common_selves.get_mut(5).set_int(54, 4);
    runner.world.common_selves.get_mut(5).set_int(55, 8);
    // Another common event's variables are not the ones read.
    runner.world.common_selves.get_mut(6).set_int(54, 0);
    runner.world.common_selves.get_mut(6).set_int(55, 0);
    let mut player = Player::new(4, 4);
    hold_for(&mut runner, &mut player, held(None, false), &[], &world, 40);
    assert_eq!(player.tile_x, 4, "never sideways");
    assert!(player.tile_y > 4, "down, not up: y = {}", player.tile_y);
}

#[test]
fn system_variable_12_follows_the_open_message() {
    // "Message Showing?" is 1 from the tick a message opens
    // until the tick it closes, and "Event Active?" holds meanwhile.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    let showing = |runner: &EventRunner| runner.world.variables.system_var(12);

    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(showing(&runner), 0);
    runner.tick(&mut player, &confirm, &events, &world);
    assert_eq!(
        runner.tick(&mut player, &none, &events, &world),
        shown("Hi")
    );
    assert_eq!(showing(&runner), 1, "the tick the message opens");
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(showing(&runner), 1);
    assert_eq!(runner.world.variables.system_var(13), 1);
    // The press closes the window within its tick.
    runner.tick(&mut player, &confirm, &events, &world);
    assert_eq!(showing(&runner), 0, "the tick the window closes");
    runner.tick(&mut player, &none, &events, &world);
    runner.tick(&mut player, &none, &events, &world);
    assert!(!runner.is_busy());
    assert_eq!(
        (showing(&runner), runner.world.variables.system_var(13)),
        (0, 0)
    );
}

#[test]
fn an_old_games_system_variable_12_is_the_open_flag_sampled_before_its_update() {
    // Ver2.01 Game.exe: the message window writes sysvar 12 at the start of its update, before
    // that update opens the message a command 101 queued or closes the open one. A parallel
    // event therefore sees the message a tick after it opens, and sees the window closed in the
    // tick after the close, which a message window that sizes itself to the next message needs.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    runner.world.message_showing_is_sampled = true;
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    let showing = |runner: &EventRunner| runner.world.variables.system_var(12);

    runner.tick(&mut player, &none, &events, &world);
    runner.tick(&mut player, &confirm, &events, &world);
    assert_eq!(
        runner.tick(&mut player, &none, &events, &world),
        shown("Hi")
    );
    assert_eq!(showing(&runner), 0, "the tick the message opens");
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(showing(&runner), 1, "the tick after");
    // The press closes the window in its tick, after the sample.
    runner.tick(&mut player, &confirm, &events, &world);
    assert!(runner.message().is_none(), "the message closed");
    assert_eq!(showing(&runner), 1, "the tick the window closes");
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(showing(&runner), 0, "the tick after the close");
}

/// Opens the message "Hi" on an action-key event, then presses confirm
/// while command 126 disables it for key input; returns whether the
/// message is still open, then whether it closes on a press once the key is
/// enabled again.
fn confirm_while_disabled_for_key_input(old_game: bool) -> (bool, bool) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    runner.world.basic_keys_follow_key_input = old_game;
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &none, &events, &world);
    runner.tick(&mut player, &confirm, &events, &world);
    runner.tick(&mut player, &none, &events, &world);
    assert!(runner.message().is_some(), "the message opened");
    // Sys[10] boots at 1: the window waits one more frame before it takes a key.
    runner.tick(&mut player, &none, &events, &world);
    // 0x201: the confirm key off for movement and key input.
    assert!(runner.world.key_permissions.apply(0x201));
    runner.tick(&mut player, &confirm, &events, &world);
    runner.tick(&mut player, &none, &events, &world);
    let open_while_disabled = runner.message().is_some();
    assert!(runner.world.key_permissions.apply(0x001));
    runner.tick(&mut player, &confirm, &events, &world);
    (open_while_disabled, runner.message().is_none())
}

#[test]
fn an_old_games_message_misses_a_confirm_command_126_disabled() {
    // Game.exe Ver2.00 zeroes the disabled confirm key at the source: the
    // press never reaches the message window, and it closes on the next one.
    assert_eq!(confirm_while_disabled_for_key_input(true), (true, true));
}

#[test]
fn a_newer_games_message_reads_every_key_whatever_command_126_set() {
    // From 3.63 the message window reads the keys unfiltered: the press
    // closes it even while confirm is disabled.
    let (open_while_disabled, _) = confirm_while_disabled_for_key_input(false);
    assert!(!open_while_disabled);
}

#[test]
fn system_variable_12_ignores_a_choice_prompt() {
    // Only a message writes "Message Showing?": the
    // title screen's choices must not wake the message-window picture.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut prompt = command(102, &[0x32]);
    prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
    let script = vec![
        prompt,
        command(401, &[2]),
        command(401, &[3]),
        command(499, &[]),
    ];
    let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    let started = talk(&mut runner, &mut player, &events, &world);
    assert!(matches!(
        started,
        Some(InterpreterSignal::ShowChoices { .. })
    ));
    for _ in 0..3 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert!(runner.interpreter.has_prompt());
    assert_eq!(runner.world.variables.system_var(12), 0);
}

#[test]
fn character_variables_move_the_hero() {
    // Sample Game CE 39 turns the hero by writing 9180006 and clears its
    // pixel offset through 9180007; the hero's fields read back.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            command(121, &[9_180_006, 6, 0, 0]),
            command(121, &[9_180_007, 1, 0, 0]),
            command(121, &[9_180_008, -1, 0, 0]),
            command(121, &[2_000_005, 9_180_000, 0, 0]),
            command(121, &[2_000_006, 9_180_001, 0, 0]),
            command(121, &[2_000_007, 9_180_006, 0, 0]),
            command(121, &[2_000_008, 9_180_007, 0, 0]),
        ],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..3 {
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(!runner.is_busy());
    assert_eq!((v(&runner, 5), v(&runner, 6)), (4, 4), "the hero's tile");
    assert_eq!((v(&runner, 7), v(&runner, 8)), (6, 1), "read back at once");
    assert_eq!(player.facing, Direction::Right);
    assert_eq!(player.pixel, (1, -1));
    // The fields follow the player on.
    player.facing = Direction::Up;
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(runner.world.variables.hero.facing, 8);
}

#[test]
fn an_events_own_character_variables_read_its_tile() {
    // A common event measures its caller's distance to the hero as the hero's tile less the
    // caller's (`9180000 - 9190000`); the caller's fields must not read 0, or an enemy far
    // from the origin never counts as near.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            command(121, &[2_000_005, 9_190_000, 0, 0]),
            command(121, &[2_000_006, 9_190_001, 0, 0]),
            // The same event, named by its ID: field 0 of event 3.
            command(121, &[2_000_007, 9_100_030, 0, 0]),
            command(121, &[2_000_008, 9_180_000, 9_190_000, 0x1800]),
        ],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..3 {
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(!runner.is_busy());
    assert_eq!((v(&runner, 5), v(&runner, 6), v(&runner, 7)), (4, 5, 4));
    assert_eq!(v(&runner, 8), 0, "the hero stands in the same column");
}

#[test]
fn command_124_reads_an_events_shadow_as_soon_as_it_is_written() {
    // A client placement takes the first event whose shadow is the free mark, then writes the
    // client's shadow on it: the next search of the same tick must pass it over.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let mut slot = visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            command(124, &[2_000_005, 4096, 3, 8]),
            command(121, &[9_100_035, 7, 0, 0]),
            command(124, &[2_000_006, 4096, 3, 8]),
            command(121, &[9_100_035, 255, 0, 0]),
            command(124, &[2_000_007, 4096, 3, 8]),
        ],
    ));
    slot.pages[0].shadow_graphic = 99;
    let events = [slot];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..3 {
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(!runner.is_busy());
    assert_eq!((v(&runner, 5), v(&runner, 6), v(&runner, 7)), (99, 7, -1));
}

#[test]
fn an_events_character_field_5_reads_its_active_pages_shadow_graphic() {
    // Field 5 is the page's raw shadow byte (255 stays 255), the way a ghost chase scans
    // `9100005 + 10 * e` for shadow 2; a page-less event reads 0.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let mut shadowed = visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            command(121, &[2_000_005, 9_190_005, 0, 0]),
            command(121, &[2_000_006, 9_100_035, 0, 0]),
        ],
    ));
    shadowed.pages[0].shadow_graphic = 255;
    let events = [shadowed];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..3 {
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(!runner.is_busy());
    assert_eq!((v(&runner, 5), v(&runner, 6)), (255, 255));
}

#[test]
fn character_variable_writes_set_a_map_events_fields_and_slide_it() {
    // Fields 0..=8 of `9190000 + f` (the running event) and `9100000 + 10 * e + f` (event
    // `e`): the tile and half-tile columns / rows slide the event, the others are set as they
    // are, and a read right after the write sees the value.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let events = [
        visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![
                command(121, &[9_190_000, 6, 0, 0]),
                command(121, &[9_190_004, 4, 0, 0]),
                command(121, &[9_190_005, 0x1FF, 0, 0]),
                command(121, &[9_190_006, 6, 0, 0]),
                command(121, &[9_190_007, -3, 0, 0]),
                command(121, &[9_190_008, 2, 0, 0]),
                command(121, &[2_000_005, 9_190_004, 0, 0]),
                // Event 7: half-tile row 9 (field 3), shadow 2, facing 8 (up).
                command(121, &[9_100_073, 9, 0, 0]),
                command(121, &[9_100_075, 2, 0, 0]),
                command(121, &[9_100_076, 8, 0, 0]),
                // Event 99 is not on the map: nothing happens.
                command(121, &[9_100_990, 3, 0, 0]),
            ],
        )),
        visible(test_event(7, 1, 1, TRIGGER_ACTION_KEY, Vec::new())),
    ];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..40 {
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(!runner.is_busy());
    assert_eq!(v(&runner, 5), 4, "read back at once");
    let (own, other) = (&runner.actors[0], &runner.actors[1]);
    assert_eq!(
        own.position(),
        HalfPoint { x: 12, y: 10 },
        "tile column 6, row kept"
    );
    assert!(!own.body.is_moving, "the slide ended");
    assert_eq!(
        (own.height, own.shadow, own.body.facing, own.body.pixel),
        (4, 0xFF, Direction::Right, (-3, 2))
    );
    assert_eq!(
        other.position(),
        HalfPoint { x: 2, y: 9 },
        "half-tile row 9, column kept"
    );
    assert_eq!((other.shadow, other.body.facing), (2, Direction::Up));
    // The mirror the reads use follows the actors.
    let mirror = &runner.world.variables.event_fields;
    assert_eq!(mirror[&3].position, (12, 10));
    assert_eq!(mirror[&3].tile, (6, 5));
    assert_eq!(
        (
            mirror[&3].height,
            mirror[&3].shadow,
            mirror[&3].facing,
            mirror[&3].pixel
        ),
        (4, 255, 6, (-3, 2))
    );
    assert_eq!((mirror[&7].shadow, mirror[&7].facing), (2, 8));
}

#[test]
fn indirect_position_writes_slide_the_hero_at_its_move_speed() {
    // A board game's camera move: V[10] and V[11] hold the character
    // variable numbers of the hero's tile, and the destination-indirect
    // writes through them (`DEST_INDIRECT`) set the tile it slides to.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![
            command(121, &[2_000_010, 9_180_000, 0, 4]),
            command(121, &[2_000_011, 9_180_001, 0, 4]),
            command(121, &[2_000_012, 6, 0, 0]),
            command(121, &[2_000_013, 4, 0, 0]),
            command(121, &[2_000_010, 2_000_012, 0, 16]),
            command(121, &[2_000_011, 2_000_013, 0, 16]),
        ],
    ))];
    let mut player = Player::new(4, 4);
    player.move_speed = 3;
    assert_eq!(player.step_ticks(), 8, "8 ticks a tile at speed 3");
    let scope = trigger_scope(runner.map_id);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &confirm, &events, &world);
    for _ in 0..3 {
        if player.is_moving {
            break;
        }
        runner.tick(&mut player, &none, &events, &world);
    }
    assert!(player.is_moving, "the writes started a slide");
    assert_eq!(player.target_position(), HalfPoint { x: 12, y: 8 });
    assert_eq!(player.step_duration, 16, "two tiles, 4 ticks a half tile");
    assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 1);
    // The fields read the target at once, the drawn position lags behind.
    assert_eq!(runner.world.variables.get_int(scope, 9_180_000), 6);
    assert_eq!(runner.world.variables.get_int(scope, 9_180_002), 12);
    let mut x = player.render_position(16.0).0;
    let mut ticks = 0;
    while player.is_moving {
        runner.tick(&mut player, &none, &events, &world);
        ticks += 1;
        let next = player.render_position(16.0).0;
        assert!(next > x || !player.is_moving, "slides a little each tick");
        x = next;
        let moving = runner.world.variables.get_int(scope, 9_000_035);
        assert_eq!(moving, i32::from(player.is_moving));
        assert!(ticks <= 40, "the slide never ends");
    }
    assert_eq!(ticks, 16, "16 ticks for the 2 tile step");
    assert_eq!((player.tile_x, player.tile_y), (6, 4));
    assert_eq!(player.position(), HalfPoint { x: 12, y: 8 });
    assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 0);
}

// ---- reads of the basic keys, by where the command ran -----------------

const POLL_BASIC: i32 = 0x01;
const WAIT_BASIC: i32 = 0x81;

fn key_reads_of(runner: &mut EventRunner, input: &InputSnapshot) -> BasicKeyReads {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.tick(&mut Player::new(4, 4), input, &[], &world);
    runner.world.basic_key_reads
}

#[test]
fn a_plain_map_reads_no_basic_keys() {
    let mut runner = runner_with(&[]);
    assert_eq!(
        key_reads_of(&mut runner, &held(None, false)),
        BasicKeyReads::default()
    );
}

#[test]
fn a_parallel_common_event_polling_the_keys_is_not_the_main_event() {
    // Parallel while V[9] == 0, polling the basic keys each tick.
    let poll = triggered_common_event(
        1,
        0x23,
        2_000_009,
        0,
        vec![command(123, &[2_000_000, POLL_BASIC])],
    );
    let mut runner = runner_with(&[poll]);
    for _ in 0..3 {
        assert_eq!(
            key_reads_of(&mut runner, &held(None, false)),
            BasicKeyReads {
                main: None,
                parallel: Some(BasicKeyRead::Polled),
            }
        );
    }
    assert!(!runner.is_busy());
}

#[test]
fn the_mouse_is_polled_only_by_the_ticks_that_read_it() {
    // Parallel while V[9] == 0, polling the mouse's left button.
    const POLL_MOUSE_LEFT: i32 = 0x20310;
    let poll = triggered_common_event(
        1,
        0x22,
        2_000_009,
        0,
        vec![command(123, &[2_000_000, POLL_MOUSE_LEFT])],
    );
    let mut runner = runner_with(&[poll]);
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let tick = |runner: &mut EventRunner| {
        runner.tick(&mut Player::new(4, 4), &held(None, false), &[], &world);
        runner.world.mouse_polled
    };
    assert!(tick(&mut runner));
    assert!(tick(&mut runner));
    // The game stops reading it: the flag is down within a tick, and stays down.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_009, 1);
    tick(&mut runner);
    assert!(!tick(&mut runner));
    assert!(!tick(&mut runner));
}

/// System variable 73 (allow the mouse on windows), as an event writes it.
const ALLOW_MOUSE_RAW: i32 = 9_000_073;

/// A parallel mouse wait and a main event that opens a message; `allow_mouse` is V73.
/// Returns the parallel wait's variable after a click on the open main message.
fn click_on_open_message_wakes_parallel_wait(allow_mouse: i32) -> i32 {
    const WAIT_MOUSE_LEFT: i32 = 912;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi"), command(499, &[])],
    ))];
    let click = InputSnapshot {
        mouse: crate::input::MouseState {
            left: true,
            ..crate::input::MouseState::NONE
        },
        ..InputSnapshot::default()
    };
    let wait = triggered_common_event(
        1,
        0x23,
        2_000_009,
        0,
        vec![command(123, &[2_000_000, WAIT_MOUSE_LEFT])],
    );
    let mut runner = runner_with(&[wait]);
    runner
        .world
        .variables
        .set_int(trigger_scope(1), ALLOW_MOUSE_RAW, allow_mouse);
    let mut player = Player::new(4, 4);
    talk(&mut runner, &mut player, &events, &world);
    for _ in 0..3 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert!(runner.interpreter.shown_message().is_some());
    assert_eq!(v(&runner, 0), 0);
    runner.tick(&mut player, &click, &events, &world);
    v(&runner, 0)
}

#[test]
fn a_click_answering_the_main_prompt_still_wakes_a_parallel_mouse_wait() {
    // V73 == 1: a parallel common event still sees the click that answers the message.
    assert_eq!(click_on_open_message_wakes_parallel_wait(1), 20);
}

#[test]
fn a_click_still_wakes_a_parallel_mouse_wait_when_windows_ignore_the_mouse() {
    // V73 == 0: the message window does not read the click, so the wait does.
    assert_eq!(click_on_open_message_wakes_parallel_wait(0), 20);
}

#[test]
fn a_click_closing_a_parallel_message_still_wakes_a_sibling_parallel_mouse_wait() {
    // CE 1 (parallel while V[9] == 0) opens a message, then sets V[9]; CE 2 (parallel
    // always) waits on the mouse's left button. With V73 == 1 the click closes CE 1's
    // message, and CE 2 must see the same press edge instead of having it stripped.
    const WAIT_MOUSE_LEFT: i32 = 912;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let click = InputSnapshot {
        mouse: crate::input::MouseState {
            left: true,
            ..crate::input::MouseState::NONE
        },
        ..InputSnapshot::default()
    };
    let dialogue = triggered_common_event(
        1,
        0x22,
        2_000_009,
        0,
        vec![message("Hi"), command(121, &[2_000_009, 1, 0, 0x100])],
    );
    let waiter = triggered_common_event(
        2,
        0x23,
        2_000_009,
        0,
        vec![command(123, &[2_000_001, WAIT_MOUSE_LEFT])],
    );
    let mut runner = runner_with(&[dialogue, waiter]);
    runner
        .world
        .variables
        .set_int(trigger_scope(1), ALLOW_MOUSE_RAW, 1);
    let mut player = Player::new(4, 4);
    for _ in 0..3 {
        runner.tick(&mut player, &held(None, false), &[], &world);
    }
    assert!(runner.parallel.has_prompt(), "CE 1's message is open");
    assert_eq!(v(&runner, 9), 0);
    assert_eq!(v(&runner, 1), 0, "CE 2 is still waiting");
    runner.tick(&mut player, &click, &[], &world);
    // The window closes at the end of the click's tick; CE 1 goes on the next one.
    assert!(
        !runner.parallel.has_prompt(),
        "the click closed CE 1's message"
    );
    assert_eq!(v(&runner, 1), 20, "the click woke CE 2's mouse wait");
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(v(&runner, 9), 1, "CE 1 went on after its message");
}

#[test]
fn the_main_event_waiting_for_a_basic_key_is_told_until_the_wait_ends() {
    // Autorun while V[9] == 0: one 4-Dir key wait.
    let wait = triggered_common_event(
        1,
        0x21,
        2_000_009,
        0,
        vec![command(123, &[2_000_000, WAIT_BASIC])],
    );
    let mut runner = runner_with(&[wait]);
    let waiting = BasicKeyReads {
        main: Some(BasicKeyRead::Waiting),
        parallel: None,
    };
    assert_eq!(key_reads_of(&mut runner, &held(None, false)), waiting);
    // The wait holds the event: every tick is a read.
    assert_eq!(key_reads_of(&mut runner, &held(None, false)), waiting);
    assert!(runner.is_busy());
    // The autorun must not restart once it ends; the press answers the
    // wait (a read of this tick) and the next tick reads nothing.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_009, 1);
    let down = held(Some(Direction::Down), false);
    assert_eq!(key_reads_of(&mut runner, &down), waiting);
    assert_eq!(
        key_reads_of(&mut runner, &held(None, false)),
        BasicKeyReads::default()
    );
    assert!(!runner.is_busy());
}

#[test]
fn command_125_basic_key_flags_answer_a_cancel_wait_on_the_next_tick() {
    // Autorun while V[9] == 0: `125 [2]` simulates Cancel, then a Cancel key wait.
    let menu = triggered_common_event(
        1,
        0x21,
        2_000_009,
        0,
        vec![command(125, &[2]), command(123, &[2_000_000, 0xA0])],
    );
    let mut runner = runner_with(&[menu]);
    let idle = held(None, false);
    key_reads_of(&mut runner, &idle);
    assert_eq!(runner.world.simulated_basic_keys, 2);
    assert_eq!(v(&runner, 0), 0, "the simulated key is not held yet");
    key_reads_of(&mut runner, &idle);
    assert_eq!(v(&runner, 0), 11, "the wait reads Cancel pressed");
    assert_eq!(
        runner.world.simulated_basic_keys, 0,
        "cleared after one tick"
    );
}

/// Ticks a bare runner once with `keys` held and gives the buttons it saw.
fn buttons_seen_holding(runner: &mut EventRunner, keys: &[u8]) -> (bool, bool, bool) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut input = held(None, false);
    for &key in keys {
        input.keys.set(key, true);
    }
    runner.tick(&mut Player::new(4, 4), &input, &[], &world);
    let seen = runner.keys.previous;
    (seen.action, seen.cancel, seen.sub)
}

const DIK_Z: u8 = 0x2C;
const DIK_X: u8 = 0x2D;
const DIK_C: u8 = 0x2E;
const DIK_A: u8 = 0x1E;

#[test]
fn the_default_key_config_reads_z_x_c_as_confirm_cancel_sub() {
    // A bare runner has no `SystemInfo::apply`: 52..=54 read as Z, X, C.
    let mut runner = runner_with(&[]);
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_Z]),
        (true, false, false)
    );
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_X]),
        (false, true, false)
    );
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_C]),
        (false, false, true)
    );
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_A]),
        (false, false, false)
    );
}

#[test]
fn rebinding_the_key_config_moves_confirm_cancel_sub() {
    let mut runner = runner_with(&[]);
    // Confirm on A (100 + DIK_A): A confirms, and Z no longer does.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 9_000_052, 100 + i32::from(DIK_A));
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_A]),
        (true, false, false)
    );
    // Z was swapped over to Cancel's slot is not the case: Z is free, X still cancels.
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_Z]),
        (false, false, false)
    );
    assert_eq!(
        buttons_seen_holding(&mut runner, &[DIK_X]),
        (false, true, false)
    );
}

#[test]
fn a_press_is_confirm_or_cancel_once_whatever_the_pad_key_config_holds() {
    let mut runner = runner_with(&[]);
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let seen = |runner: &mut EventRunner, input: InputSnapshot| {
        runner.tick(&mut Player::new(4, 4), &input, &[], &world);
        let seen = runner.keys.previous;
        (seen.action, seen.cancel, seen.pad_buttons)
    };
    // A key or an on-screen button: the host sends a pad button beside it.
    let confirm = InputSnapshot {
        action: true,
        pad_buttons: 0b001,
        keyed_pad_buttons: 0b001,
        ..InputSnapshot::default()
    };
    // The first button of a real controller, which hosts also read as Confirm.
    let first = InputSnapshot {
        keyed_pad_buttons: 0,
        ..confirm
    };
    assert_eq!(seen(&mut runner, confirm), (true, false, 0b001));
    assert_eq!(seen(&mut runner, first), (true, false, 0b001));
    // A game that binds Confirm to pad button 2, and so Cancel to button 1.
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 9_000_055, 302);
    // The key stays Confirm, and the button beside it follows.
    assert_eq!(seen(&mut runner, confirm), (true, false, 0b010));
    // The controller's button stays itself, and is what the game binds to it.
    assert_eq!(seen(&mut runner, first), (false, true, 0b001));
}

#[test]
fn command_125_basic_key_flags_map_to_the_buttons_and_last_one_tick() {
    let mut runner = runner_with(&[]);
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.world.simulated_basic_keys = 0xF7;
    runner.tick(&mut Player::new(4, 4), &held(None, false), &[], &world);
    assert_eq!(runner.world.simulated_basic_keys, 0);
    let seen = runner.keys.previous;
    assert!(seen.action && seen.cancel && seen.sub);
    assert!(seen.down && seen.left && seen.right && seen.up);
    runner.tick(&mut Player::new(4, 4), &held(None, false), &[], &world);
    let seen = runner.keys.previous;
    assert!(!seen.action && !seen.cancel && !seen.sub && !seen.up);
}

#[test]
fn a_main_poll_and_a_parallel_poll_of_one_tick_are_kept_apart() {
    let main = triggered_common_event(
        1,
        0x21,
        2_000_009,
        0,
        vec![command(123, &[2_000_000, POLL_BASIC])],
    );
    let side = triggered_common_event(
        2,
        0x23,
        2_000_009,
        0,
        vec![command(123, &[2_000_001, POLL_BASIC])],
    );
    let mut runner = runner_with(&[main, side]);
    assert_eq!(
        key_reads_of(&mut runner, &held(None, false)),
        BasicKeyReads {
            main: Some(BasicKeyRead::Polled),
            parallel: Some(BasicKeyRead::Polled),
        }
    );
}

#[test]
fn a_keyboard_or_mouse_read_is_not_a_basic_key_read() {
    // Device 1 (keyboard), any key; device 3 (mouse), left button.
    for flags in [0x101, 0x20310] {
        let poll = triggered_common_event(
            1,
            0x23,
            2_000_009,
            0,
            vec![command(123, &[2_000_000, flags])],
        );
        let mut runner = runner_with(&[poll]);
        assert_eq!(
            key_reads_of(&mut runner, &held(None, false)),
            BasicKeyReads::default(),
            "{flags:#x}"
        );
    }
}

#[test]
fn parallel_common_events_run_beside_the_main_event() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Copies "Event Active?" into V[5] and counts ticks in V[6].
    let watch = triggered_common_event(
        1,
        0x23,
        2_000_000,
        0,
        vec![
            command(121, &[2_000_005, SYSTEM_EVENT_ACTIVE, 0, 0]),
            command(121, &[2_000_006, 1, 0, 0x100]),
        ],
    );
    let mut runner = runner_with(&[watch]);
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![message("Hi")],
    ))];
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));

    runner.tick(&mut player, &none, &events, &world);
    assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 1));
    // The press marks the event; it starts on the next tick. System
    // variable 13 follows the main event as it starts and ends, so the
    // parallel event after the main event's step sees both on that tick.
    assert_eq!(runner.tick(&mut player, &confirm, &events, &world), None);
    assert_eq!(
        runner.tick(&mut player, &none, &events, &world),
        shown("Hi")
    );
    assert_eq!((v(&runner, 5), v(&runner, 6)), (1, 3), "the tick it starts");
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!((v(&runner, 5), v(&runner, 6)), (1, 4), "beside the message");
    // The press closes the window; the event ends on the next tick.
    assert_eq!(runner.tick(&mut player, &confirm, &events, &world), None);
    assert_eq!(
        runner.tick(&mut player, &none, &events, &world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 6), "the tick it ends");
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 7));
}

#[test]
fn an_autorun_event_reads_event_active_from_its_first_frame() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Copies "Event Active?" into V[5] on its first command.
    let events = [test_event(
        3,
        4,
        5,
        TRIGGER_AUTORUN,
        vec![command(121, &[2_000_005, SYSTEM_EVENT_ACTIVE, 0, 0])],
    )];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_005, -1);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(v(&runner, 5), 1, "frame 1 of the autorun");
}

#[test]
fn a_parallel_key_wait_skipped_while_an_event_runs_does_not_reopen_the_menu() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    const CANCEL_WAIT: i32 = 0xA0;
    const CANCEL_CODE: i32 = 11;
    // The menu: an autorun while V[1] is 1 that waits for cancel, then clears V[1].
    let menu = triggered_common_event(
        1,
        0x21,
        2_000_001,
        1,
        vec![
            command(123, &[2_000_002, CANCEL_WAIT]),
            command(121, &[2_000_001, 0, 0, 0]),
        ],
    );
    // The opener: a parallel event that, only while no event runs, waits for cancel and sets V[1].
    let opener = triggered_common_event(
        2,
        0x23,
        2_000_009,
        0,
        vec![
            command(111, &[1, SYSTEM_EVENT_ACTIVE, 0, 2]),
            command(401, &[1]),
            at(1, command(123, &[2_000_003, CANCEL_WAIT])),
            at(1, command(111, &[1, 2_000_003, CANCEL_CODE, 2])),
            at(1, command(401, &[1])),
            at(2, command(121, &[2_000_001, 1, 0, 0])),
            at(1, command(499, &[])),
            command(499, &[]),
        ],
    );
    let mut runner = runner_with(&[menu, opener]);
    let mut player = Player::new(4, 4);
    let none = held(None, false);
    let cancel = InputSnapshot {
        cancel: true,
        ..held(None, false)
    };
    let mut tick = |runner: &mut EventRunner, input: &InputSnapshot, times: usize| {
        for _ in 0..times {
            runner.tick(&mut player, input, &[], &world);
        }
    };
    tick(&mut runner, &none, 3);
    tick(&mut runner, &cancel, 3);
    tick(&mut runner, &none, 10);
    assert_eq!(v(&runner, 1), 1, "the menu is open");
    assert!(runner.is_busy());
    // The press that closes the menu is the one the opener's own wait would answer, were it
    // waiting: it must not open the menu again.
    tick(&mut runner, &cancel, 3);
    tick(&mut runner, &none, 10);
    assert_eq!(v(&runner, 1), 0, "the menu stays closed");
    assert!(!runner.is_busy());
}

#[test]
fn map_info_gives_command_124_the_screen_shadow_and_tag() {
    // A 320 x 240 screen over the 9 x 9 floor, whose 144-pixel
    // map sits in the top-left corner (camera 0, 0); the wall at (6, 2) is tagged 7.
    let (map, mut tileset) = floor();
    tileset.tag_numbers[crate::collision::BASE_TILE_SLOT_OFFSET + 1] = 7;
    let world = MapCollision::new(&map, &tileset);
    let mut shadowed = test_event(3, 6, 2, 0, vec![]);
    shadowed.pages[0].shadow_graphic = 3;
    let mut unshadowed = test_event(4, 1, 1, 0, vec![]);
    unshadowed.pages[0].shadow_graphic = 0xFF;
    let events = [shadowed, unshadowed];
    let mut runner = runner_with(&[]);
    runner.tile_size = 16;
    runner.world.variables.system.insert(116, 320);
    runner.world.variables.system.insert(117, 240);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    let info = &runner.world.map_info;
    assert_eq!((info.tile_size, info.camera), (16, (0, 0)));
    let read = |c: &CharacterInfo, f| info.character_field(c, f);
    // The hero's tile (4, 4) is x 64..80, y 64..80 on the map.
    assert_eq!(read(&info.hero, 6), Some(72));
    assert_eq!(read(&info.hero, 7), Some(80));
    assert_eq!([8, 9].map(|f| read(&info.hero, f)), [Some(0), Some(0)]);
    assert_eq!([8, 9].map(|f| read(&info.events[0], f)), [Some(3), Some(7)]);
    assert_eq!(read(&info.events[1], 8), Some(-1), "255 is no shadow");
    // A suppressed hero shadow reads -1 as well.
    assert!(runner.world.variables.set_int(
        EventScope {
            map_id: 0,
            event_id: 0
        },
        9_180_005,
        255
    ));
    runner.tick(&mut player, &held(None, false), &events, &world);
    let info = &runner.world.map_info;
    assert_eq!(info.character_field(&info.hero, 8), Some(-1));
}

#[test]
fn a_system_variable_36_write_is_drawn_from_the_next_tick() {
    // A write to system variable 36 in Game.exe only stores the word; the hero's update copies it
    // (and the follower values) to the drawn shadow once a frame. Command 124 field 8 in the tick
    // of the write reads the old shadow, after a one-tick wait the new one.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let command = crate::test_support::command;
    let events = [test_event(
        3,
        4,
        5,
        TRIGGER_AUTORUN,
        vec![
            command(121, &[9_000_036, 0x1_0003, 0, 0x04]),
            command(124, &[2_000_000, 0x1000, -2, 8]),
            command(180, &[1]),
            command(124, &[2_000_001, 0x1000, -2, 8]),
            command(121, &[2_000_002, 1, 0, 0x04]),
        ],
    )];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(v(&runner, 0), 0, "same tick: the boot shadow");
    assert_eq!(
        runner.world.variables.hero_shadow(),
        3,
        "the variable is written at once"
    );
    // The followers inherit the drawn hero shadow, so they wait for the copy too.
    assert_eq!((runner.hero_shadow(), runner.follower_shadow(0)), (0, 0));
    for _ in 0..3 {
        if v(&runner, 2) == 1 {
            break;
        }
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!(v(&runner, 1), 3, "after the wait: the written shadow");
    assert_eq!((runner.hero_shadow(), runner.follower_shadow(0)), (3, 3));
}

#[test]
fn a_character_shadow_variable_write_is_drawn_at_once_as_its_low_byte() {
    // A character variable write in Game.exe stores the low byte in the drawn shadow itself; the
    // next frame's copy then resolves a follower's -1 (the hero's) and lower (none).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let command = crate::test_support::command;
    let events = [test_event(
        3,
        4,
        5,
        TRIGGER_AUTORUN,
        vec![
            command(121, &[9_180_005, 3, 0, 0x04]),
            command(121, &[9_180_015, -2, 0, 0x04]),
            command(124, &[2_000_000, 0x1000, -2, 8]),
            command(124, &[2_000_001, 0x1000, -3, 8]),
            command(180, &[1]),
            command(124, &[2_000_002, 0x1000, -2, 8]),
            command(124, &[2_000_003, 0x1000, -3, 8]),
            command(121, &[2_000_004, 1, 0, 0x04]),
            // Holds the autorun event before it can write again.
            command(180, &[100]),
        ],
    )];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!((v(&runner, 0), v(&runner, 1)), (3, 254), "same tick");
    assert_eq!((runner.hero_shadow(), runner.follower_shadow(0)), (3, 254));
    for _ in 0..3 {
        if v(&runner, 4) == 1 {
            break;
        }
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!((v(&runner, 2), v(&runner, 3)), (3, -1), "after the copy");
    assert_eq!(
        (runner.hero_shadow(), runner.follower_shadow(0)),
        (3, crate::NO_SHADOW)
    );
}

/// A runner on the 9 x 9 floor with 16-pixel tiles and a 320 x 240 screen,
/// ticked once so the snapshot holds the characters at rest.
fn floor_runner(events: &[WolfMapEvent], player: &mut Player) -> EventRunner {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[]);
    runner.tile_size = 16;
    runner.world.variables.system.insert(116, 320);
    runner.world.variables.system.insert(117, 240);
    runner.reset_actors(events);
    runner.tick(player, &held(None, false), events, &world);
    runner
}

#[test]
fn a_hero_mid_step_is_read_at_its_drawn_pixel_in_quarter_pixels() {
    // A half-tile step right over 3 ticks is 8 / 3 pixels a tick: after
    // one tick the hero is drawn at 64 + 2.67 px, which is 266.67 quarter
    // pixels and reads as 267 (rounded to the nearest), while its
    // half-tile position already is the destination.
    let mut player = Player::new(4, 4);
    let mut runner = floor_runner(&[], &mut player);
    let at_rest = runner.world.map_info.clone();
    assert_eq!(at_rest.hero.quarter_pixel, (256, 256));
    assert!(player.begin_step_to(HalfPoint { x: 9, y: 8 }, 3));
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.tick(&mut player, &held(None, false), &[], &world);
    let info = &runner.world.map_info;
    assert_eq!(info.hero.position, HalfPoint { x: 9, y: 8 });
    assert_eq!(info.hero.quarter_pixel, (267, 256));
    let camera = info.camera;
    assert_eq!(
        info.character_field(&info.hero, 6),
        Some((267 - 4 * camera.0) / 4 + 8)
    );
    assert_eq!(
        info.character_field(&info.hero, 7),
        Some((256 - 4 * camera.1) / 4 + 16)
    );
}

#[test]
fn a_walking_map_event_is_read_at_its_drawn_pixel_in_quarter_pixels() {
    // The same for a map event, which Game.exe draws and reads by the
    // same position as the hero: 12 half tiles is 96 px, a third of a
    // half-tile step later 98.67 px, which is 394.67 quarter pixels.
    let events = [visible(test_event(5, 6, 6, 0, Vec::new()))];
    let mut player = Player::new(1, 1);
    let mut runner = floor_runner(&events, &mut player);
    assert_eq!(runner.world.map_info.events[0].quarter_pixel, (384, 384));
    assert!(
        runner.actors[0]
            .body
            .begin_step_to(HalfPoint { x: 13, y: 12 }, 3)
    );
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.tick(&mut player, &held(None, false), &events, &world);
    let info = &runner.world.map_info;
    assert_eq!(info.events[0].position, HalfPoint { x: 13, y: 12 });
    assert_eq!(info.events[0].quarter_pixel, (395, 384));
    let camera = info.camera;
    assert_eq!(
        info.character_field(&info.events[0], 6),
        Some((395 - 4 * camera.0) / 4 + 8)
    );
}

#[test]
fn the_scroll_moves_the_camera_and_a_lock_pins_it() {
    // A 640 x 480 map under a 320 x 240 screen, so the camera follows.
    let tiles = vec![0; 40 * 30];
    let big = map(40, 30, &[&tiles]);
    let tileset = tileset(&[]);
    let world = MapCollision::new(&big, &tileset);
    let mut runner = runner_with(&[]);
    runner.tile_size = 16;
    runner.world.variables.system.insert(116, 320);
    runner.world.variables.system.insert(117, 240);
    let mut player = Player::new(20, 15);
    let none = held(None, false);
    runner.tick(&mut player, &none, &[], &world);
    // Centered on tile (20, 15): (328 - 160, 248 - 120).
    assert_eq!(runner.world.map_info.camera, (168, 128));
    runner.world.screen_scroll.scroll_by(0, -32, SCROLL_INSTANT);
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (168, 96));
    runner.world.screen_scroll.lock();
    runner.tick(&mut player, &none, &[], &world);
    player.tile_x = 22;
    player.target_x = 22;
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (168, 96), "pinned");
    runner.world.screen_scroll.unlock();
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (200, 96));
}

/// The UTF-8 3.x game map 187's event 5 ("かめらくん"): X starts at 240, drifts one
/// pixel left every 3 frames; Y starts at 2.
fn camera_loop() -> WolfMapEvent {
    let label = || EventCommand {
        str_args: vec![WolfString::new("a")],
        ..command(212, &[])
    };
    test_event(
        5,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![
            command(121, &[1_100_000, 240, 0, 0]),
            command(121, &[1_100_001, 2, 0, 0]),
            label(),
            command(121, &[1_100_000, 1, 0, 0x200]),
            command(121, &[9_000_104, 1_100_000, 0, 0]),
            command(121, &[9_000_105, 1_100_001, 0, 0]),
            command(180, &[3]),
            EventCommand {
                str_args: vec![WolfString::new("a")],
                ..command(213, &[])
            },
        ],
    )
}

fn big_map_runner() -> (EventRunner, WolfMap, WolfTileSet) {
    let tiles = vec![0; 40 * 30];
    let mut runner = runner_with(&[]);
    runner.tile_size = 16;
    runner.world.variables.system.insert(116, 320);
    runner.world.variables.system.insert(117, 240);
    (runner, map(40, 30, &[&tiles]), tileset(&[]))
}

/// The scroll of command 281 never takes the camera past the map's edges on an axis that does
/// not wrap (a map no bigger than the screen pins it at 0), and leaves a wrapping axis alone.
#[test]
fn the_screen_scroll_is_clamped_to_the_map() {
    use crate::screen::SCROLL_INSTANT;
    let camera_after = |loops: (bool, bool), (dx, dy): (i32, i32), (w, h): (u32, u32)| {
        let tiles = vec![0; usize::try_from(w * h).unwrap()];
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.map_loop = loops;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        let (big, tileset) = (map(w, h, &[&tiles]), tileset(&[]));
        let world = MapCollision::new(&big, &tileset);
        let mut player = Player::new(10, 8);
        runner.world.screen_scroll.scroll_by(dx, dy, SCROLL_INSTANT);
        runner.tick(&mut player, &held(None, false), &[], &world);
        runner.world.map_info.camera
    };
    let still = camera_after((false, false), (0, 0), (20, 17));
    assert_eq!(still.1, 16, "centered on the hero, 16 px of slack");
    assert_eq!(camera_after((false, false), (0, -80), (20, 17)).1, 0);
    assert_eq!(camera_after((false, false), (0, 100), (20, 17)).1, 32);
    assert_eq!(camera_after((false, false), (-500, 0), (24, 17)).0, 0);
    assert_eq!(camera_after((false, false), (500, 0), (24, 17)).0, 64);
    // A wrapping axis is not clamped.
    assert_eq!(camera_after((false, true), (0, -80), (20, 17)).1, -64);
    // A map no bigger than the screen pins the camera at 0 (Windows-confirmed 2026-12-18,
    // confirmed on v3.691 only, other eras unverified).
    assert_eq!(camera_after((false, false), (0, -80), (20, 15)).1, 0);
}

/// Command 281 moves the camera that command 124 measures screen positions from at once: an
/// instant scroll, then (a frame later) an instant return to the hero, each followed in the same
/// frame by a read of the hero's screen Y.
#[test]
fn an_instant_scroll_or_return_moves_the_screen_positions_read_in_the_same_frame() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let hero_screen_y = |dest: i32| command(124, &[2_000_000 + dest, 0x1000, -2, 7]);
    let events = [test_event(
        11,
        2,
        2,
        TRIGGER_AUTORUN,
        vec![
            // Up 14 tiles, instant, "(Wait)": the map's top edge stops it 128 px up.
            command(281, &[0x180, 0, -14]),
            hero_screen_y(0),
            command(180, &[1]),
            // Back to the hero, instant.
            command(281, &[0x181]),
            hero_screen_y(1),
            command(123, &[0]),
        ],
    )];
    runner.reset_actors(&events);
    // The hero's tile (20, 15) is drawn at y 240: centered, the camera's top is at 128.
    let mut player = Player::new(20, 15);
    for _ in 0..4 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    let scope = trigger_scope(runner.map_id);
    let v = |n: i32| runner.world.variables.get_int(scope, 2_000_000 + n);
    // Scrolled to the map's top: 240 - 0 + 16.
    assert_eq!(
        v(0),
        256,
        "the scrolled camera, not the one the frame started with"
    );
    // Returned: 240 - 128 + 16.
    assert_eq!(v(1), 128, "the returned camera, not the scrolled one");
}

/// A camera write (system variable 105) moves the camera command 124 reads in the same frame.
#[test]
fn a_camera_write_moves_the_screen_positions_read_in_the_same_frame() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let events = [test_event(
        11,
        2,
        2,
        TRIGGER_AUTORUN,
        vec![
            command(121, &[9_000_105, 40, 0, 0]),
            command(124, &[2_000_000, 0x1000, -2, 7]),
            command(123, &[0]),
        ],
    )];
    runner.reset_actors(&events);
    let mut player = Player::new(20, 15);
    for _ in 0..2 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    let scope = trigger_scope(runner.map_id);
    // 240 - 40 + 16.
    assert_eq!(runner.world.variables.get_int(scope, 2_000_000), 216);
}

/// On a looping map the runner's camera (system variables 104 / 105) follows the hero past the
/// map's edge on each looping axis, zoomed in or not, while the other axis keeps its clamp.
#[test]
fn the_followed_camera_is_not_clamped_on_a_looping_axis() {
    let camera = |loops: (bool, bool), zoom: i32| {
        let tiles = vec![0; 40 * 30];
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.map_loop = loops;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        runner.world.map_zoom.change(160, 120, zoom, 0);
        let (big, tileset) = (map(40, 30, &[&tiles]), tileset(&[]));
        let world = MapCollision::new(&big, &tileset);
        // The hero's tile (1, 1) is centered at (24, 24).
        let mut player = Player::new(1, 1);
        runner.tick(&mut player, &held(None, false), &[], &world);
        runner.world.map_info.camera
    };
    for zoom in [100, 300] {
        assert_eq!(camera((false, false), zoom), (0, 0), "zoom {zoom}");
        assert_eq!(camera((true, true), zoom), (-136, -96), "zoom {zoom}");
        assert_eq!(camera((true, false), zoom), (-136, 0), "zoom {zoom}");
        assert_eq!(camera((false, true), zoom), (0, -96), "zoom {zoom}");
    }
}

/// The scroll keeps its own offset on the map too (not only the camera it is drawn at), so a
/// return to the hero after a scroll far past the edge does not first walk back over the excess.
#[test]
fn the_screen_scroll_offset_is_bounded_by_the_map_once_the_runner_knows_it() {
    use crate::screen::SCROLL_INSTANT;
    let tiles = vec![0; 20 * 17];
    let mut runner = runner_with(&[]);
    runner.tile_size = 16;
    runner.world.variables.system.insert(116, 320);
    runner.world.variables.system.insert(117, 240);
    let (small, tileset) = (map(20, 17, &[&tiles]), tileset(&[]));
    let world = MapCollision::new(&small, &tileset);
    let mut player = Player::new(10, 8);
    let none = held(None, false);
    runner.tick(&mut player, &none, &[], &world);
    // The camera sits at y = 16 of 32 spare pixels: shifts live in [-16, 16].
    runner
        .world
        .screen_scroll
        .scroll_by(0, -800, SCROLL_INSTANT);
    assert_eq!(runner.world.screen_scroll.offset(), (0, -16));
    runner.world.screen_scroll.scroll_by(0, 800, SCROLL_INSTANT);
    assert_eq!(runner.world.screen_scroll.offset(), (0, 16));
}

#[test]
fn a_locked_camera_follows_the_camera_variables_a_loop_writes() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let events = [camera_loop()];
    let mut player = Player::new(20, 15);
    let none = held(None, false);
    runner.world.screen_scroll.lock();
    runner.tick(&mut player, &none, &events, &world);
    // The write lands in the tick it is made: 240 - 1.
    assert_eq!(runner.world.map_info.camera, (239, 2));
    let mut seen = vec![runner.world.map_info.camera.0];
    for _ in 0..8 {
        runner.tick(&mut player, &none, &events, &world);
        seen.push(runner.world.map_info.camera.0);
    }
    // One pixel every 3 frames.
    assert_eq!(seen, [239, 239, 239, 238, 238, 238, 237, 237, 237]);
    // The hero walking does not move a locked camera.
    player.tile_x = 25;
    player.target_x = 25;
    runner.tick(&mut player, &none, &events, &world);
    assert_eq!(runner.world.map_info.camera.0, 236);
    // The variables read the camera back.
    assert_eq!(runner.world.variables.system_var(104), 236);
    assert_eq!(runner.world.variables.system_var(105), 2);
}

#[test]
fn an_unlocked_camera_write_lasts_one_frame_and_the_hero_takes_over() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let mut player = Player::new(20, 15);
    let none = held(None, false);
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (168, 128));
    let scope = trigger_scope(1);
    runner.world.variables.set_int(scope, 9_000_104, 100);
    runner.world.variables.set_int(scope, 9_000_105, 9_999);
    assert_eq!(runner.world.variables.system_var(104), 100, "read at once");
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (100, 241));
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (168, 128));
    assert_eq!(runner.world.variables.system_var(104), 168);
}

#[test]
fn a_locked_camera_goes_back_to_the_hero_after_an_unlock() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let mut player = Player::new(20, 15);
    let none = held(None, false);
    runner.tick(&mut player, &none, &[], &world);
    runner.world.screen_scroll.lock();
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 9_000_104, 10);
    runner.tick(&mut player, &none, &[], &world);
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (10, 128));
    runner.world.screen_scroll.unlock();
    runner.tick(&mut player, &none, &[], &world);
    assert_eq!(runner.world.map_info.camera, (168, 128));
}

#[test]
fn resetting_the_game_drops_events_and_state_but_keeps_the_settings() {
    // Command 174: the game restarts from its boot state; what
    // the host configured stays.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let autorun = triggered_common_event(
        5,
        0x21,
        2_000_001,
        1,
        vec![message("Hi"), command(121, &[2_000_000, 1, 0, 0])],
    );
    let mut runner = runner_with(&[autorun]);
    runner.tile_size = 32;
    runner.world.frame_step = 2;
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_001, 1);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert!(runner.is_busy());
    runner.reset_game();
    assert!(!runner.is_busy());
    assert_eq!(v(&runner, 1), 0, "variables are gone");
    assert_eq!(runner.world.common_events.len(), 1);
    assert_eq!((runner.tile_size, runner.world.frame_step), (32, 2));
}

#[test]
fn a_parallel_event_force_closes_the_main_events_message() {
    // Command 105 closes the one message window, whichever
    // event opened it; the autorun event then goes on without a press.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let autorun = triggered_common_event(
        5,
        0x21,
        2_000_001,
        1,
        vec![
            message("Hi"),
            command(121, &[2_000_000, 1, 0, 0]),
            command(121, &[2_000_001, 0, 0, 0]),
        ],
    );
    let closer = triggered_common_event(
        6,
        0x23,
        2_000_002,
        0,
        vec![command(180, &[3]), command(105, &[0])],
    );
    let mut runner = runner_with(&[autorun, closer]);
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_001, 1);
    let mut player = Player::new(4, 4);
    let mut shown_ticks = 0;
    for _ in 0..12 {
        runner.tick(&mut player, &held(None, false), &[], &world);
        if runner.message().is_some() {
            shown_ticks += 1;
        }
    }
    assert!(shown_ticks > 0, "the message opened");
    assert_eq!(runner.message(), None);
    assert_eq!(v(&runner, 0), 1, "the event went on without a press");
}

#[test]
fn a_close_request_lets_the_message_finish_opening() {
    // Command 105 runs every tick from the one the message opens in: the window
    // still counts its open delay (system variable 10) before it closes.
    for (delay, ticks) in [(0, 1), (5, 6)] {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let autorun = triggered_common_event(
            5,
            0x21,
            2_000_001,
            1,
            vec![message("Hi"), command(121, &[2_000_001, 0, 0, 0])],
        );
        let closer = triggered_common_event(
            6,
            0x23,
            2_000_002,
            0,
            vec![command(105, &[0]), command(180, &[1])],
        );
        let mut runner = runner_with(&[autorun, closer]);
        runner.world.variables.system.insert(10, delay);
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, 1);
        let mut player = Player::new(4, 4);
        let shown_ticks = (0..20)
            .filter(|_| {
                runner.tick(&mut player, &held(None, false), &[], &world);
                runner.message().is_some()
            })
            .count();
        assert_eq!(shown_ticks, ticks, "open delay {delay}");
    }
}

#[test]
fn parallel_transfers_reach_the_host() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mover = triggered_common_event(
        1,
        0x23,
        2_000_000,
        0,
        vec![command(130, &[-1, 7, 2, 3, 0]), command(180, &[100])],
    );
    let mut runner = runner_with(&[mover]);
    let mut player = Player::new(4, 4);
    assert_eq!(
        runner.tick(&mut player, &held(None, false), &[], &world),
        Some(InterpreterSignal::MapTransfer {
            target: -1,
            map_id: 3,
            x: 14,
            y: 4,
            flags: 0,
            direction: None,
        })
    );
    assert_eq!(
        runner.tick(&mut player, &held(None, false), &[], &world),
        None
    );
}

/// Closes the open message (release until it is typed out, then a
/// press the window takes after the hero's input) and returns the next
/// tick's signal.
fn confirm(
    runner: &mut EventRunner,
    player: &mut Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
) -> Option<InterpreterSignal> {
    type_out(runner, player, events, world);
    assert_eq!(runner.tick(player, &held(None, true), events, world), None);
    runner.tick(player, &held(None, false), events, world)
}

#[test]
fn reserved_common_events_start_next_and_drop_waiting_marks() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Event 3 marks event 4 (`211 [4]`), reserves common event 5, then
    // speaks; the reserved event runs when it ends, before event 4,
    // whose action-key mark it drops.
    let events = [
        visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![command(211, &[4]), command(211, &[500_005]), message("A")],
        )),
        test_event(4, 0, 0, TRIGGER_ACTION_KEY, vec![message("Marked")]),
    ];
    let reserved = test_common_event(5, "Reserved", 0, 0, None, vec![message("Reserved")]);
    let mut runner = runner_with(&[reserved]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // Both 211 run on to the message in one turn.
    assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("A"));
    assert_eq!(runner.world.reserved_common_event, Some(5));
    let idle = held(None, false);
    assert_eq!(
        confirm(&mut runner, &mut player, &events, &world),
        shown("Reserved"),
        "started in the same tick"
    );
    assert_eq!(runner.interpreter.root_common_event(), Some(5));
    assert_eq!(runner.world.reserved_common_event, None);
    assert_eq!(
        confirm(&mut runner, &mut player, &events, &world),
        Some(InterpreterSignal::Completed)
    );
    for _ in 0..3 {
        assert_eq!(runner.tick(&mut player, &idle, &events, &world), None);
    }
    assert!(!runner.is_busy(), "event 4's mark was dropped");
}

#[test]
fn reservations_relative_to_the_running_common_event() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Event 3 calls common event 10, which reserves "the next one"
    // (600101, as CE 126 opens the menu): 11.
    let events = [visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![command(210, &[500_010, 0])],
    ))];
    let caller = test_common_event(10, "Caller", 0, 0, None, vec![command(211, &[600_101])]);
    let next = test_common_event(11, "Next", 0, 0, None, vec![message("Next")]);
    let filler: Vec<_> = (0..10)
        .map(|id| test_common_event(id, "Filler", 0, 0, None, Vec::new()))
        .collect();
    let mut common = filler;
    common.extend([caller, next]);
    let mut runner = runner_with(&common);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // The 211 runs on and the caller ends; the reserved event starts
    // in the same tick.
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("Next")
    );
    assert_eq!(runner.world.reserved_common_event, None);
}

#[test]
fn scripts_read_the_facing_a_started_or_ended_event_has_now() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Event 3 below the hero turns up (8) as it starts and back down (2) as it ends; it reads its
    // own facing, and event 7, started the moment it ends, reads it again.
    for (adjusted_version, during, after) in [(360, 8, 2), (359, 2, 8)] {
        let events = [
            visible(test_event(
                3,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![
                    command(124, &[2_000_000, 0x1000, -1, 5]),
                    message("Hi"),
                    command(211, &[7]),
                ],
            )),
            visible(test_event(
                7,
                2,
                3,
                TRIGGER_ACTION_KEY,
                vec![command(124, &[2_000_001, 0x1000, 3, 5]), message("Seven")],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.compat = CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let scope = trigger_scope(runner.map_id);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
        assert_eq!(
            runner.world.variables.get_int(scope, 2_000_000),
            during,
            "version {adjusted_version}"
        );
        assert_eq!(
            confirm(&mut runner, &mut player, &events, &world),
            shown("Seven")
        );
        assert_eq!(
            runner.world.variables.get_int(scope, 2_000_001),
            after,
            "version {adjusted_version}"
        );
    }
}

#[test]
fn command_211_marks_map_events_to_start() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Event 7, far from the hero, starts after event 3 ends; missing
    // and negative IDs mark nothing.
    let events = [
        visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![command(211, &[7]), command(211, &[99]), command(211, &[-1])],
        )),
        visible(test_event(
            7,
            2,
            3,
            TRIGGER_ACTION_KEY,
            vec![message("Seven")],
        )),
    ];
    let mut runner = runner_with(&[]);
    runner.character_settings.diagonal_sprites = true;
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    // The three 211 run in one turn and event 7 starts as
    // event 3 ends.
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("Seven")
    );
    assert_eq!(runner.interpreter.event_id(), Some(7));
    // It turned toward the hero, down-right of it.
    assert_eq!(runner.actors[1].body.facing, Direction::DownRight);
    assert_eq!(
        confirm(&mut runner, &mut player, &events, &world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(runner.actors[1].body.facing, Direction::Down, "put back");
}

#[test]
fn started_events_face_the_hero_until_they_end() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let talker = visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")]));
    let mut fixed = talker.clone();
    fixed.pages[0].flags |= page_options::FIXED_DIRECTION;
    for (event, during) in [(talker, Direction::Up), (fixed, Direction::Down)] {
        let events = [event];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
        assert_eq!(runner.actors[0].body.facing, during);
        assert_eq!(
            confirm(&mut runner, &mut player, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(
            runner.actors[0].body.facing,
            Direction::Down,
            "its own again"
        );
    }
    // Autorun events do not turn.
    let mut autorun = visible(test_event(3, 4, 5, TRIGGER_AUTORUN, vec![message("Auto")]));
    autorun.pages[0].direction = 4;
    let events = [autorun];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let idle = held(None, false);
    assert_eq!(
        runner.tick(&mut player, &idle, &events, &world),
        shown("Auto")
    );
    assert_eq!(runner.actors[0].body.facing, Direction::Left);
}

/// Command 121 adding `by` to `V[n]`.
fn add(n: i32, by: i32) -> wolf_parsers::EventCommand {
    command(121, &[2_000_000 + n, by, 0, 0x100])
}

#[test]
fn erased_events_fade_out_stop_starting_and_come_back_on_map_load() {
    // Event 3 erases event 7 over 4 frames (`173 [7, 4]`).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![command(173, &[7, 4]), command(211, &[7])],
        )),
        visible(test_event(
            7,
            5,
            4,
            TRIGGER_ACTION_KEY,
            vec![message("Seven")],
        )),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
    assert!(runner.actors[1].is_erasing());
    assert_eq!(runner.actors[1].opacity, 255, "4 · 255 / 4");
    // The map update of each later frame steps the fade
    // (`start · remaining / total`); 211 marks nothing meanwhile.
    let idle = held(None, false);
    let mut opacities = Vec::new();
    for _ in 0..4 {
        runner.tick(&mut player, &idle, &events, &world);
        opacities.push(runner.actors[1].opacity);
    }
    assert_eq!(opacities, [191, 127, 63, 0]);
    assert!(!runner.is_busy(), "211 marked nothing");
    assert!(runner.active_page(&events[1]).is_some(), "still shown");
    assert!(runner.solid_event_tiles(&events).contains(&(5, 4)));
    // Facing it, the action key starts nothing.
    player.facing = Direction::Right;
    let start = |runner: &mut EventRunner, player: &mut Player| {
        runner.tick(player, &idle, &events, &world);
        talk(runner, player, &events, &world)
    };
    assert!(runner.actors[1].is_erasing() && !runner.actors[1].is_erased());
    assert_eq!(start(&mut runner, &mut player), None);
    assert!(!runner.is_busy());
    // At 0 the next map update erased it: no page, not solid.
    assert!(runner.actors[1].is_erased());
    assert_eq!(runner.active_page(&events[1]), None);
    assert_eq!(runner.shown_page_index_at(1, &events[1]), None);
    assert!(!runner.may_start(1), "an erased event starts nothing");
    assert!(!runner.solid_event_tiles(&events).contains(&(5, 4)));
    assert_eq!(start(&mut runner, &mut player), None);
    // Loading the map again brings it back.
    runner.reset_actors(&events);
    assert!(!runner.actors[1].is_erasing());
    runner.tick(&mut player, &idle, &events, &world);
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("Seven")
    );
}

#[test]
fn erasing_an_event_stops_its_forced_route_from_version_3692_on() {
    // Event 3 erases event 7 (`173 [7, 60]`) while 7 walks a forced
    // route up the map. From Ver 3.692 the route stops at the command;
    // below, it plays on while the event fades.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(
            3,
            1,
            1,
            TRIGGER_ACTION_KEY,
            vec![command(173, &[7, 60])],
        )),
        visible(test_event(7, 5, 6, TRIGGER_PARALLEL, Vec::new())),
    ];
    let walked = |adjusted_version: i32| {
        let mut runner = runner_with(&[]);
        runner.compat = CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
        runner.reset_actors(&events);
        runner.actors[1].force_route(hero_route(&[3, 3, 3, 3, 3, 3]));
        let mut player = Player::new(2, 1);
        player.facing = Direction::Left;
        let idle = held(None, false);
        runner.tick(&mut player, &idle, &events, &world);
        talk(&mut runner, &mut player, &events, &world);
        assert!(runner.actors[1].is_erasing(), "the erase was applied");
        for _ in 0..40 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        (
            runner.actors[1].has_forced_route(),
            runner.actors[1].position(),
        )
    };
    let start = {
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        runner.actors[1].position()
    };
    let (still_forced, at) = walked(369);
    assert!(!still_forced, "the route is gone");
    assert!(at.y >= start.y - 2, "stopped within a step or two: {at:?}");
    let (_, old) = walked(368);
    assert!(
        old.y < at.y,
        "an older game's route plays on: {old:?} vs {at:?}"
    );
}

#[test]
fn events_erasing_themselves_end_and_never_restart() {
    // An autorun event erasing itself at once (`173 [-1, 0]`): the event
    // ends there, its opacity is 0 at once, and it is not
    // started again while its page holds.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        3,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![add(1, 1), command(173, &[-1, 0]), add(2, 1)],
    ))];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let idle = held(None, false);
    assert_eq!(
        runner.tick(&mut player, &idle, &events, &world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!((v(&runner, 1), v(&runner, 2)), (1, 0), "ended at 173");
    assert_eq!(runner.actors[0].opacity, 0);
    for _ in 0..5 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(v(&runner, 1), 1, "never restarted");
    assert!(runner.actors[0].is_erased());
}

#[test]
fn erasing_stops_a_parallel_page() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    // Event 3 counts each frame and erases itself on its third pass.
    let events = [test_event(
        3,
        1,
        1,
        TRIGGER_PARALLEL,
        vec![
            add(1, 1),
            command(111, &[1, 2_000_001, 3, 2]),
            at(0, command(401, &[1])),
            at(1, command(173, &[-1, 2])),
            at(1, command(0, &[])),
            at(0, command(499, &[])),
        ],
    )];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    for _ in 0..8 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!(v(&runner, 1), 3, "no pass after the erase");
    assert!(runner.actors[0].is_erased());
}

#[test]
fn transitions_freeze_then_fade_holding_waiting_events() {
    // 160 sets 3 frames with "(Wait)" (bit 16), 161 freezes, 162 fades,
    // all in one turn; the next command's check holds the
    // event until the fade has ended.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(
        3,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![
            command(160, &[-1, 0x1_0003]),
            command(161, &[]),
            command(162, &[]),
            add(1, 1),
            command(173, &[-1, 0]),
        ],
    )];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let idle = held(None, false);
    let mut states = Vec::new();
    for _ in 0..5 {
        let signal = runner.tick(&mut player, &idle, &events, &world);
        let screen = runner.world.screen_transition;
        states.push((
            screen.frozen,
            screen.overlay().map(|o| o.alpha),
            v(&runner, 1),
            signal == Some(InterpreterSignal::Completed),
        ));
    }
    assert_eq!(
        states,
        [
            (false, Some(85), 0, false), // 160, 161, 162: drawn 1 of 3
            (false, Some(0), 0, false),  // held
            (false, None, 0, false),     // held; the fade ends
            (false, None, 1, true),      // goes on
            (false, None, 1, false),
        ]
    );
}

#[test]
fn loading_a_save_ends_the_event_and_moves_the_hero() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let memory = crate::save::MemorySaves::new();
    let mut saved = crate::save::SaveData {
        map_id: 4,
        position: (2, 3),
        direction: 8,
        ..crate::save::SaveData::default()
    };
    saved.variables.globals.insert(5, 1);
    crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
    let events = [test_event(
        3,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![command(220, &[1, 1]), add(1, 1)],
    )];
    let mut runner = runner_with(&[]);
    runner.world.saves = crate::save::Saves::new(Rc::new(memory));
    // The load runs a transition with command 160's settings.
    runner.world.transition.set(-1, 20, false);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        runner.tick(&mut player, &held(None, false), &events, &world),
        Some(InterpreterSignal::GameLoaded {
            map_id: 4,
            x: 2,
            y: 3,
            direction: 8,
            events: Vec::new(),
            tiles: None,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_half_tile: None,
            followers: Vec::new(),
            hero_height: None,
            attachments: Default::default(),
            masked_characters: None,
            panorama: None,
        })
    );
    assert_eq!((v(&runner, 5), v(&runner, 1)), (1, 0));
    assert!(runner.world.screen_transition.is_running());
}

#[test]
fn loading_a_save_leaves_every_interpreter_idle() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let memory = crate::save::MemorySaves::new();
    let saved = crate::save::SaveData {
        map_id: 4,
        position: (2, 3),
        ..crate::save::SaveData::default()
    };
    crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
    // A parallel common event and a parallel map event, both in a long
    // wait; the main event loads the save when talked to.
    let waiting = vec![command(180, &[100])];
    let parallel_common = triggered_common_event(1, 0x23, 2_000_000, 0, waiting.clone());
    let parallel_map = test_event(7, 1, 1, TRIGGER_PARALLEL, waiting);
    let talk_to_load = visible(test_event(
        3,
        4,
        5,
        TRIGGER_ACTION_KEY,
        vec![command(220, &[1, 1]), add(1, 1)],
    ));
    let events = [parallel_map, talk_to_load];
    let mut runner = runner_with(&[parallel_common]);
    runner.world.saves = crate::save::Saves::new(Rc::new(memory));
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let (none, confirm) = (held(None, false), held(None, true));
    runner.tick(&mut player, &none, &events, &world);
    assert!(runner.parallel.is_running(1), "waiting");
    assert!(runner.parallel_events.is_running(7), "waiting");
    // Reservations pending when the load comes go with it.
    runner.world.reserved_common_event = Some(9);
    runner.world.start_requests.push(3);
    runner.tick(&mut player, &confirm, &events, &world);
    let signal = runner.tick(&mut player, &none, &events, &world);
    assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
    assert!(!runner.interpreter.is_running());
    assert!(!runner.parallel.is_running(1), "the common run is dropped");
    assert!(!runner.parallel_events.is_running(7), "the map run too");
    assert_eq!(runner.world.reserved_common_event, None);
    assert_eq!(runner.world.start_requests, Vec::<u32>::new());
    assert_eq!(v(&runner, 1), 0, "the event did not go on");
    // The next ticks start the parallel events over, from their first
    // command, not from the wait they were in.
    runner.tick(&mut player, &none, &events, &world);
    assert!(runner.parallel.is_running(1));
}

#[test]
fn saved_events_go_back_where_a_save_had_them_by_id() {
    let events = [
        test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new()),
        test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new()),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let saved = |id, position, graphic: &str, direction| crate::save::SavedEvent {
        id,
        position,
        graphic: graphic.to_owned(),
        direction,
        erased: false,
        live: None,
        route_index: None,
        move_speed: None,
        height: 0,
        tile: None,
        forced_route: None,
    };
    runner.restore_events(
        &[
            saved(7, (9, 5), "CharaChip/Moved.png", 6),
            // An ID the map does not have, and the hero's.
            saved(99, (1, 1), "", 2),
            saved(-2, (1, 1), "", 2),
        ],
        &events,
    );
    let moved = &runner.actors[1];
    assert_eq!(moved.position(), HalfPoint { x: 9, y: 5 });
    assert_eq!(moved.body.facing, Direction::Right);
    assert_eq!(moved.sprite.as_deref(), Some("CharaChip/Moved.png"));
    let kept = &runner.actors[0];
    assert_eq!(kept.position(), HalfPoint::of_tile(1, 1));
    assert_eq!(kept.sprite, None);
}

#[test]
fn a_saved_tile_event_keeps_its_tile_over_the_sheet_name_the_save_holds() {
    let mut chip = test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new());
    chip.pages[0].graphic_tile_id = 366;
    chip.pages[0].graphic_name = wolf_parsers::WolfString::new("MapChip/Base.png");
    let sheet = test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new());
    let events = [chip, sheet];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let saved = |id, graphic: &str, tile| crate::save::SavedEvent {
        id,
        position: (4, 4),
        graphic: graphic.to_owned(),
        direction: 2,
        erased: false,
        live: None,
        route_index: None,
        move_speed: None,
        height: 0,
        tile,
        forced_route: None,
    };
    runner.restore_events(
        &[
            saved(3, "MapChip/Base.png", Some(366)),
            saved(7, "CharaChip/Other.png", Some(-1)),
        ],
        &events,
    );
    assert_eq!(runner.actors[0].sprite, None);
    assert_eq!(
        runner.actors[1].sprite.as_deref(),
        Some("CharaChip/Other.png")
    );
}

#[test]
fn the_map_snapshot_names_the_chip_of_each_tile_event() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut chip = test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new());
    chip.pages[0].graphic_tile_id = 366;
    let events = [chip, test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new())];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    runner.tick(&mut Player::new(4, 4), &held(None, false), &events, &world);
    assert_eq!(runner.world.map_info.tile_graphics, [366, -1]);
}

#[test]
fn a_saved_event_resumes_its_route_where_the_save_had_it() {
    let events = [
        test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new()),
        test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new()),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let saved = |id, route_index| crate::save::SavedEvent {
        id,
        position: (4, 4),
        graphic: String::new(),
        direction: 2,
        erased: false,
        live: None,
        route_index,
        move_speed: None,
        height: 0,
        tile: None,
        forced_route: None,
    };
    runner.restore_events(&[saved(3, Some(4)), saved(7, None)], &events);
    assert_eq!(runner.actors[0].route_index(), 4);
    // A save without the pointer leaves the route at its start.
    assert_eq!(runner.actors[1].route_index(), 0);
}

#[test]
fn a_saved_events_forced_route_goes_on_after_the_load() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(3, 1, 1, TRIGGER_ACTION_KEY, Vec::new()))];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut route = hero_route(&[0]); // one step down
    route.flags = 1; // repeating
    runner.restore_events(
        &[crate::save::SavedEvent {
            id: 3,
            position: (4, 4),
            graphic: String::new(),
            direction: 2,
            erased: false,
            live: None,
            route_index: Some(0),
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: Some(crate::save::SavedRoute { route, index: 0 }),
        }],
        &events,
    );
    let mut player = Player::new(4, 8);
    let start = runner.actors[0].position();
    for _ in 0..30 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert!(runner.actors[0].position().y > start.y, "{start:?}");
}

#[test]
fn a_saved_event_keeps_the_page_graphic_and_a_facing_it_cannot_hold() {
    let mut events = [test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new())];
    events[0].pages[0].graphic_name = WolfString::new("CharaChip/Page.png");
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let before = runner.actors[0].body.facing;
    runner.restore_events(
        &[crate::save::SavedEvent {
            id: 3,
            position: (2, 2),
            graphic: "CharaChip/Page.png".to_owned(),
            direction: 0,
            erased: false,
            live: None,
            route_index: None,
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: None,
        }],
        &events,
    );
    // The page's own sheet is not a route command 44 override.
    assert_eq!(runner.actors[0].sprite, None);
    assert_eq!(runner.actors[0].body.facing, before);
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 2, y: 2 });
}

#[test]
fn an_event_saved_erased_stays_erased_shows_no_page_and_never_starts() {
    // Event 3 is an autorun that adds 1 to V[1]; event 7 is a talk event.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(3, 1, 1, TRIGGER_AUTORUN, vec![add(1, 1)])),
        visible(test_event(
            7,
            5,
            4,
            TRIGGER_ACTION_KEY,
            vec![message("Seven")],
        )),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let saved = |id, erased| crate::save::SavedEvent {
        id,
        position: (2, 2),
        graphic: String::new(),
        direction: 2,
        erased,
        live: None,
        route_index: None,
        move_speed: None,
        height: 0,
        tile: None,
        forced_route: None,
    };
    runner.restore_events(&[saved(3, true), saved(7, true)], &events);
    assert!(runner.actors[0].is_erased() && runner.actors[1].is_erased());
    assert_eq!(runner.actors[1].page, None);
    assert!(!runner.solid_event_tiles(&events).contains(&(5, 4)));
    let mut player = Player::new(4, 4);
    player.facing = Direction::Right;
    let idle = held(None, false);
    for _ in 0..4 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!((v(&runner, 1), runner.active_page(&events[0])), (0, None));
    assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
    // A map update refreshes no page for it either.
    runner.update_map(&events);
    assert!(runner.actors[1].is_erased() && runner.active_page(&events[1]).is_none());
}

#[test]
fn an_event_saved_not_erased_runs_as_before() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        3,
        1,
        1,
        TRIGGER_AUTORUN,
        vec![add(1, 1)],
    ))];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    runner.restore_events(
        &[crate::save::SavedEvent {
            id: 3,
            position: (2, 2),
            graphic: String::new(),
            direction: 2,
            erased: false,
            live: None,
            route_index: None,
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: None,
        }],
        &events,
    );
    assert!(!runner.actors[0].is_erased());
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert!(v(&runner, 1) > 0, "the autorun page ran");
}

/// A map with event 10 (half a tile up, at tile (6, 10)) and an autorun
/// event 11 that runs `transfer` once; returns the runner after one tick.
fn run_event_transfer(transfer: EventCommand) -> (EventRunner, Vec<WolfMapEvent>) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut chandelier = visible(test_event(10, 6, 10, 0, Vec::new()));
    chandelier.pages[0].flags |= page_options::HALF_TILE_UP;
    let events = vec![
        chandelier,
        visible(test_event(
            11,
            2,
            2,
            TRIGGER_AUTORUN,
            vec![transfer, command(123, &[0])],
        )),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    (runner, events)
}

#[test]
fn a_transfer_lands_the_map_event_on_the_requested_half_tile_whatever_its_page_shift() {
    // The v2.0 game's `130 [10, 13, 20, 0, 1]`: the chandelier read at
    // (12, 19) is read at (13, 20) and drawn 8 pixels right and 8 down.
    let before = {
        let mut chandelier = visible(test_event(10, 6, 10, 0, Vec::new()));
        chandelier.pages[0].flags |= page_options::HALF_TILE_UP;
        let mut runner = runner_with(&[]);
        runner.reset_actors(&[chandelier]);
        (
            runner.actors[0].position(),
            runner.actors[0].render_position(16.0),
        )
    };
    assert_eq!(before.0, HalfPoint { x: 12, y: 19 });
    let (runner, _) = run_event_transfer(command(130, &[10, 13, 20, 0, 1]));
    let actor = &runner.actors[0];
    assert_eq!(actor.position(), HalfPoint { x: 13, y: 20 });
    let (x, y) = actor.render_position(16.0);
    assert!((x - 13.0 * 8.0).abs() < 1e-3, "{x}");
    assert!((y - 20.0 * 8.0).abs() < 1e-3, "{y}");
    assert!((x - before.1.0 - 8.0).abs() < 1e-3, "{x} vs {}", before.1.0);
    assert!((y - before.1.1 - 8.0).abs() < 1e-3, "{y} vs {}", before.1.1);
}

#[test]
fn a_new_map_places_its_events_without_reading_the_previous_maps_actors() {
    // Measured on v200: map 047's event 6 erases itself, then a transfer
    // to map 007, whose event 6 is a half-tile-up clock: it stood at
    // the whole tile on the first visit.
    let mut zombie_trigger = visible(test_event(6, 2, 2, 0, Vec::new()));
    zombie_trigger.pages[0].flags |= page_options::HALF_TILE_UP;
    let mut clock = visible(test_event(6, 6, 10, 0, Vec::new()));
    clock.pages[0].flags |= page_options::HALF_TILE_UP;
    let fresh = {
        let mut runner = runner_with(&[]);
        runner.reset_actors(std::slice::from_ref(&clock));
        (
            runner.actors[0].position(),
            runner.actors[0].render_position(32.0),
        )
    };
    assert_eq!(fresh.0, HalfPoint { x: 12, y: 19 });

    let mut runner = runner_with(&[]);
    runner.reset_actors(&[zombie_trigger]);
    // The erase finished: the old actor shows no page.
    runner.actors[0].restore_erased();
    runner.reset_actors(std::slice::from_ref(&clock));
    assert_eq!(runner.actors[0].position(), fresh.0);
    let (x, y) = runner.actors[0].render_position(32.0);
    assert!((x - fresh.1.0).abs() < 1e-3 && (y - fresh.1.1).abs() < 1e-3);
    assert_eq!(
        runner.actors[0].page,
        Some(0),
        "the new event shows its page"
    );
}

/// Event 16 at tile (8, 12) with two pages: page 0 while variable
/// `2_000_001` is 1, page 1 while it is 2 (`later_flags` added to its
/// options). With the variable at 0 the event shows no page.
fn crow(later_flags: u8) -> WolfMapEvent {
    let mut crow = visible(test_event(16, 8, 12, 0, Vec::new()));
    crow.pages.push(crow.pages[0].clone());
    require(&mut crow, 0, 2_000_001, 1);
    require(&mut crow, 1, 2_000_001, 2);
    crow.pages[1].flags |= later_flags;
    crow
}

fn set_trigger_variable(runner: &mut EventRunner, value: i32) {
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_001, value);
}

#[test]
fn a_page_shown_after_the_load_shifts_the_event_half_a_tile() {
    // Measured on v200: map 004's crow (event 16) has no page at load and
    // shows its Half-Tile Up page after the autorun; it was drawn half a
    // tile low until the map reloaded.
    let events = [crow(page_options::HALF_TILE_UP)];
    let mut runner = runner_with(&[]);
    runner.map_id = 1;
    runner.reset_actors(&events);
    assert_eq!(runner.actors[0].page, None);
    let hidden = runner.actors[0].render_position(32.0);

    set_trigger_variable(&mut runner, 2);
    runner.update_map(&events);
    assert_eq!(runner.actors[0].page, Some(1));
    let (x, y) = runner.actors[0].render_position(32.0);
    assert!((x - hidden.0).abs() < 1e-3, "{x} vs {}", hidden.0);
    assert!((y - (hidden.1 - 16.0)).abs() < 1e-3, "{y} vs {}", hidden.1);

    // It stands where a load that showed the page at once puts it.
    let mut loaded = runner_with(&[]);
    loaded.map_id = 1;
    set_trigger_variable(&mut loaded, 2);
    loaded.reset_actors(&events);
    assert_eq!(runner.actors[0].position(), loaded.actors[0].position());
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 16, y: 23 });
}

#[test]
fn a_page_shown_after_the_load_with_the_same_options_changes_nothing() {
    for flags in [0, page_options::HALF_TILE_UP] {
        let mut event = crow(0);
        event.pages[0].flags |= flags;
        event.pages[1].flags |= flags;
        let events = [event];
        let mut runner = runner_with(&[]);
        runner.map_id = 1;
        set_trigger_variable(&mut runner, 1);
        runner.reset_actors(&events);
        let before = (
            runner.actors[0].position(),
            runner.actors[0].render_position(32.0),
        );
        set_trigger_variable(&mut runner, 2);
        runner.update_map(&events);
        assert_eq!(runner.actors[0].page, Some(1));
        assert_eq!(
            (
                runner.actors[0].position(),
                runner.actors[0].render_position(32.0)
            ),
            before,
            "flags {flags:#x}"
        );
    }
}

#[test]
fn a_page_shown_later_leaves_an_event_moved_by_command_130_where_it_was_moved() {
    let events = [crow(page_options::HALF_TILE_UP)];
    let mut runner = runner_with(&[]);
    runner.map_id = 1;
    runner.reset_actors(&events);
    runner.actors[0].move_to(HalfPoint { x: 21, y: 30 });
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 21, y: 30 });
    let drawn = runner.actors[0].render_position(32.0);
    set_trigger_variable(&mut runner, 2);
    runner.update_map(&events);
    assert_eq!(runner.actors[0].page, Some(1));
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 21, y: 30 });
    assert_eq!(runner.actors[0].render_position(32.0), drawn);
}

#[test]
fn a_whole_tile_transfer_of_a_map_event_is_doubled() {
    let (runner, _) = run_event_transfer(command(130, &[10, 7, 10, 0, 0]));
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 14, y: 20 });
}

/// Event 10 on both half-tile options at tile (6, 10), moved by `transfer`
/// from autorun event 11, which reads event 10's precise X and Y on the
/// transfer tick and again after a wait. Returns the runner and the four reads.
fn run_shifted_transfer(transfer: EventCommand) -> (EventRunner, Vec<i32>) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut shifted = visible(test_event(10, 6, 10, 0, Vec::new()));
    shifted.pages[0].flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
    let fields = [
        crate::map_info::character_field::PRECISE_X,
        crate::map_info::character_field::PRECISE_Y,
    ];
    let mut commands = vec![transfer];
    commands.extend(character_reads(10, &fields, 0));
    commands.push(command(180, &[1]));
    commands.extend(character_reads(10, &fields, 2));
    commands.push(command(180, &[600]));
    let events = [
        shifted,
        visible(test_event(11, 2, 2, TRIGGER_AUTORUN, commands)),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 11, y: 19 });
    let mut player = Player::new(4, 4);
    for _ in 0..4 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    let scope = trigger_scope(runner.map_id);
    let reads = (0..4)
        .map(|n| runner.world.variables.get_int(scope, 2_000_000 + n))
        .collect();
    (runner, reads)
}

#[test]
fn a_transfer_of_a_doubly_shifted_map_event_reads_back_exactly_on_both_ticks() {
    for (transfer, target) in [
        (command(130, &[10, 13, 15, 0, 1]), (13, 15)),
        (command(130, &[10, 7, 8, 0, 0]), (14, 16)),
    ] {
        let (runner, reads) = run_shifted_transfer(transfer);
        let at = HalfPoint {
            x: target.0,
            y: target.1,
        };
        assert_eq!(runner.actors[0].position(), at);
        let (x, y) = runner.actors[0].render_position(16.0);
        assert!((x - target.0 as f32 * 8.0).abs() < 1e-3, "{x}");
        assert!((y - target.1 as f32 * 8.0).abs() < 1e-3, "{y}");
        assert_eq!(
            reads,
            [target.0, target.1, target.0, target.1],
            "{target:?}"
        );
    }
}

#[test]
fn a_page_switch_keeps_a_doubly_shifted_event_where_command_130_put_it() {
    let mut event = visible(test_event(16, 8, 12, 0, Vec::new()));
    event.pages[0].flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
    event.pages.push(event.pages[0].clone());
    require(&mut event, 0, 2_000_001, 1);
    require(&mut event, 1, 2_000_001, 2);
    for later_flags in [0, page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT] {
        let mut event = event.clone();
        event.pages[1].flags &= !(page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT);
        event.pages[1].flags |= later_flags;
        let events = [event];
        let mut runner = runner_with(&[]);
        runner.map_id = 1;
        set_trigger_variable(&mut runner, 1);
        runner.reset_actors(&events);
        runner.actors[0].move_to(HalfPoint { x: 21, y: 30 });
        let drawn = runner.actors[0].render_position(32.0);
        assert_eq!(drawn, (21.0 * 16.0, 30.0 * 16.0));
        set_trigger_variable(&mut runner, 2);
        runner.update_map(&events);
        assert_eq!(runner.actors[0].page, Some(1));
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 21, y: 30 });
        assert_eq!(runner.actors[0].render_position(32.0), drawn);
    }
}

#[test]
fn a_transfer_of_minus_two_moves_the_running_map_event() {
    let (runner, _) = run_event_transfer(command(130, &[-2, 9, 8, 5, 1]));
    assert_eq!(runner.actors[1].position(), HalfPoint { x: 9, y: 8 });
    assert_eq!(
        runner.actors[0].position(),
        HalfPoint { x: 12, y: 19 },
        "the other event stays"
    );
}

#[test]
fn a_map_event_transfer_keeps_the_facing_and_the_animation() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(10, 6, 10, 0, Vec::new())),
        visible(test_event(
            11,
            2,
            2,
            TRIGGER_AUTORUN,
            vec![command(130, &[10, 13, 20, 0, 1]), command(123, &[0])],
        )),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    runner.actors[0].body.facing = Direction::Left;
    runner.actors[0].body.cycle_index = 3;
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 13, y: 20 });
    assert_eq!(runner.actors[0].body.facing, Direction::Left);
    assert_eq!(runner.actors[0].body.cycle_index, 3);
}

#[test]
fn out_of_range_or_unknown_map_event_transfers_are_ignored() {
    for transfer in [
        command(130, &[10, -4, 8, 0, 1]),
        command(130, &[10, 8, -4, 0, 1]),
        command(130, &[10, 500_000, 8, 0, 1]),
        command(130, &[10, 20_000, 20_000, 0, 0]),
        command(130, &[99, 8, 8, 0, 1]),
        command(130, &[-5, 8, 8, 0, 1]),
    ] {
        let (runner, _) = run_event_transfer(transfer);
        assert_eq!(
            runner.actors[0].position(),
            HalfPoint { x: 12, y: 19 },
            "stays"
        );
    }
}

#[test]
fn a_follower_is_transferred_and_read_back_on_the_current_map() {
    // Command 130 on `-4` (party slot 2, follower index 1) with a map ID of another map warps the
    // follower on the current map and leaves the hero; command 124 then reads her tile and facing,
    // as `Game.exe`'s five followers exist with or without a sprite.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let read = |dest: i32, field: i32| command(124, &[2_000_000 + dest, 0x1000, -4, field]);
    let events = [visible(test_event(
        11,
        2,
        2,
        TRIGGER_AUTORUN,
        vec![
            command(130, &[-4, 8, 7, 99, 0]),
            command(180, &[1]),
            read(0, 0),
            read(1, 1),
            read(2, 5),
            command(123, &[0]),
        ],
    ))];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let facing = player.followers[1].facing;
    for _ in 0..6 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!((player.tile_x, player.tile_y), (4, 4), "the hero stays");
    let follower = &player.followers[1];
    assert_eq!((follower.tile_x, follower.tile_y), (8, 7));
    assert_eq!(follower.facing, facing, "the facing is kept");
    let scope = trigger_scope(runner.map_id);
    let v = |n: u32| {
        runner
            .world
            .variables
            .get_int(scope, 2_000_000 + i32::try_from(n).unwrap())
    };
    assert_eq!((v(0), v(1)), (8, 7));
    assert_ne!(v(0), -1, "not the missing character");
}

/// Runs `commands` as an autorun event 11 on the floor map and returns the value of variable
/// `2_000_000 + n` for each `n` after `ticks` ticks.
fn run_reads(commands: Vec<EventCommand>, ticks: usize, count: u32) -> Vec<i32> {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(10, 1, 1, 0, Vec::new())),
        visible(test_event(11, 2, 2, TRIGGER_AUTORUN, commands)),
    ];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    for _ in 0..ticks {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    let scope = trigger_scope(runner.map_id);
    (0..count)
        .map(|n| {
            runner
                .world
                .variables
                .get_int(scope, 2_000_000 + i32::try_from(n).unwrap())
        })
        .collect()
}

/// `124` reads of `fields` of `character` into variables from `first`.
fn character_reads(character: i32, fields: &[i32], first: i32) -> Vec<EventCommand> {
    (first..)
        .zip(fields)
        .map(|(dest, &field)| command(124, &[2_000_000 + dest, 0x1000, character, field]))
        .collect()
}

#[test]
fn a_follower_transfer_is_read_by_the_next_command_in_the_same_script() {
    // Command 130 then 124 with no wait between (a battle script moving a party member and
    // reading her screen position): the reads match those taken a frame later.
    let fields = [0, 1, 6, 7];
    let mut commands = vec![command(130, &[-4, 8, 7, 99, 0])];
    commands.extend(character_reads(-4, &fields, 0));
    commands.push(command(180, &[1]));
    commands.extend(character_reads(-4, &fields, 4));
    // Held here, so the autorun page does not start over and read the new state again.
    commands.push(command(180, &[600]));
    let reads = run_reads(commands, 4, 8);
    assert_eq!(reads[..2], [8, 7], "the new tile at once");
    assert_eq!(reads[..4], reads[4..], "as the next frame reads it");
}

#[test]
fn a_map_event_transfer_is_read_by_the_next_command_in_the_same_script() {
    let fields = [0, 1, 6, 7];
    let mut commands = vec![command(130, &[10, 9, 6, 0, 1])];
    commands.extend(character_reads(10, &fields, 0));
    // The event's own character variables, `9100000 + 10 * event + field`.
    commands.push(command(121, &[2_000_004, 9_100_100, 0, 0]));
    commands.push(command(121, &[2_000_005, 9_100_102, 0, 0]));
    commands.push(command(121, &[2_000_006, 9_100_103, 0, 0]));
    commands.push(command(180, &[1]));
    commands.extend(character_reads(10, &fields, 7));
    // Held here, so the autorun page does not start over and read the new state again.
    commands.push(command(180, &[600]));
    let reads = run_reads(commands, 4, 11);
    // Half tile (9, 6) is on tile (4, 3).
    assert_eq!(reads[..2], [4, 3], "the new tile at once");
    assert_eq!(reads[4..7], [4, 9, 6], "the event variables follow");
    assert_eq!(reads[..4], reads[7..], "as the next frame reads it");
}

#[test]
fn a_follower_transfer_out_of_range_is_ignored() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        11,
        2,
        2,
        TRIGGER_AUTORUN,
        vec![command(130, &[-3, -4, 8, 0, 1]), command(123, &[0])],
    ))];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let before = player.followers[0].clone();
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(player.followers[0], before);
}

#[test]
fn a_half_tile_event_is_restored_to_its_saved_position() {
    let mut events = [test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new())];
    events[0].pages[0].flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    // The shifted event stands half a tile up / left of its tile.
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 1, y: 1 });
    runner.restore_events(
        &[crate::save::SavedEvent {
            id: 3,
            position: (5, 7),
            graphic: String::new(),
            direction: 2,
            erased: false,
            live: None,
            route_index: None,
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: None,
        }],
        &events,
    );
    assert_eq!(runner.actors[0].position(), HalfPoint { x: 5, y: 7 });
}

#[test]
fn a_moving_character_holds_where_it_started_and_where_it_is_going() {
    // Half-tile movement: a character midway between two positions is in
    // the way at both, so a path never routes into its back.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [test_event(3, 1, 1, 0, Vec::new())];
    let mut runner = runner_with(&[]);
    runner.step_unit = StepUnit::Half;
    runner.reset_actors(&events);
    runner.hero_full_hitbox = true;
    let spots = |runner: &EventRunner, player: &Player| {
        let mut spots: Vec<(bool, HalfPoint)> = runner
            .unit_occupants(&events, None, Some(player))
            .iter()
            .map(|occupant| (occupant.is_hero, occupant.at))
            .collect();
        spots.sort_by_key(|&(hero, at)| (hero, at.x, at.y));
        spots
    };
    let (event_at, hero_at) = (HalfPoint { x: 2, y: 2 }, HalfPoint { x: 4, y: 4 });
    let mut player = Player::new(2, 2);
    assert_eq!(
        spots(&runner, &player),
        [(false, event_at), (true, hero_at)],
        "at rest, one position each"
    );

    // The hero steps a half tile right.
    let right = held(Some(Direction::Right), false);
    runner.tick(&mut player, &right, &events, &world);
    assert!(player.is_moving);
    let hero_to = HalfPoint { x: 5, y: 4 };
    assert_eq!(
        spots(&runner, &player),
        [(false, event_at), (true, hero_at), (true, hero_to)],
    );

    // The event steps a half tile down.
    let tile = &world;
    assert!(runner.actors[0].body.begin_step(Direction::Down, 8, tile));
    let event_to = HalfPoint { x: 2, y: 3 };
    assert_eq!(
        spots(&runner, &player),
        [
            (false, event_at),
            (false, event_to),
            (true, hero_at),
            (true, hero_to)
        ],
    );
}

#[test]
fn half_tile_route_steps_work_in_whole_tile_games() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        test_event(
            0,
            4,
            4,
            1,
            vec![
                // Hero (-2): half-tile steps (48), step left (1), full-tile steps (49), step left (1).
                move_route(-2, ROUTE_WAIT, &[(48, &[]), (1, &[]), (49, &[]), (1, &[])]),
                // Event 1: half-tile steps (48), step right (2), full-tile steps (49), step right (2).
                move_route(1, ROUTE_WAIT, &[(48, &[]), (2, &[]), (49, &[]), (2, &[])]),
                command(173, &[-1, 0]),
            ],
        ),
        test_event(1, 2, 2, 0, Vec::new()),
    ];
    let mut runner = runner_with(&[]);
    assert_eq!(runner.step_unit, StepUnit::Whole);
    runner.reset_actors(&events);
    let mut player = Player::new(5, 5);
    let idle = InputSnapshot::default();
    for _ in 0..80 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(
        player.position(),
        HalfPoint { x: 7, y: 10 },
        "hero moved 1 half-tile left (10 -> 9) then 1 full tile left (9 -> 7)"
    );
    assert_eq!(
        runner.actors[1].position(),
        HalfPoint { x: 7, y: 4 },
        "event moved 1 half-tile right (4 -> 5) then 1 full tile right (5 -> 7)"
    );
}

/// A 9 x 9 map whose column 4, rows 0..=4, is autotile slot 1 (a canopy),
/// under a tileset whose slot 1 holds `canopy_flags`.
fn canopy(canopy_flags: u32) -> (WolfMap, WolfTileSet) {
    let mut tiles = vec![0; 81];
    for row in 0..5 {
        tiles[row * 9 + 4] = 2 * crate::collision::AUTOTILE_ID_BASE + 4444;
    }
    let mut tileset = tileset(&[]);
    tileset.passability_flags[1] = canopy_flags;
    (map(9, 9, &[&tiles]), tileset)
}

/// The tick (from 1) on which the hero, standing below the canopy, starts the
/// step up that an autorun event's `commands` end with, after `ticks`.
fn hero_step_tick(
    commands: Vec<EventCommand>,
    (map, tileset): &(WolfMap, WolfTileSet),
    ticks: usize,
) -> (Option<usize>, EventRunner) {
    let world = MapCollision::new(map, tileset);
    let events = [visible(test_event(0, 0, 0, TRIGGER_AUTORUN, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 5);
    let idle = held(None, false);
    for tick in 1..=ticks {
        runner.tick(&mut player, &idle, &events, &world);
        if player.is_moving {
            return (Some(tick), runner);
        }
    }
    (None, runner)
}

#[test]
fn command_240_opens_the_canopy_for_a_route_of_the_same_tick() {
    let walk_up = || move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(3, &[])]);
    let open = hero_step_tick(vec![walk_up()], &canopy(0), 8).0;
    let first = open.expect("the hero walks over open ground");
    // Blocked as the tileset loaded, the skipped step never starts ...
    let blocked = hero_step_tick(vec![walk_up()], &canopy(ALL_BLOCKED), 8);
    assert_eq!(blocked.0, None);
    // ... until command 240 made slot 1 STAR_ABOVE just before it, which takes the
    // step on the very tick the open ground does: no tick passes in between.
    let (opened, runner) = hero_step_tick(
        vec![command(240, &[1, 16]), walk_up()],
        &canopy(ALL_BLOCKED),
        8,
    );
    assert_eq!(opened, Some(first));
    assert_eq!(runner.world.tile_passability.live()[1], 0x10);
}

#[test]
fn command_240_reset_blocks_the_canopy_again_within_the_tick() {
    let walk_up = || move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(3, &[])]);
    let commands = vec![
        command(240, &[1, 16]),
        command(240, &[-1_000_000, 0]),
        walk_up(),
    ];
    let (step, runner) = hero_step_tick(commands, &canopy(ALL_BLOCKED), 8);
    assert_eq!(step, None, "the reset is as immediate as the change");
    assert_eq!(runner.world.tile_passability.live()[1], ALL_BLOCKED);
}

#[test]
fn command_240_slots_follow_the_tilesets_autotile_count() {
    // A tileset of 31 autotile files (the test tileset names none: the same layout).
    let (map, tileset) = canopy(0);
    let commands = vec![
        command(240, &[8, 100]),
        command(240, &[-11, 101]),
        command(240, &[-19, 102]),
    ];
    let (_, runner) = hero_step_tick(commands.clone(), &(map.clone(), tileset), 3);
    let live = runner.world.tile_passability.live();
    assert_eq!(
        (
            live[crate::collision::BASE_TILE_SLOT_OFFSET],
            live[8],
            live[16]
        ),
        (100, 101, 102)
    );
    // Fifteen files leave the upper autotiles out and variable 0 (16: base tile 0) moves up.
    let mut v2 = canopy(0).1;
    v2.auto_tile_files = vec![WolfString::default(); 15];
    let mut commands = commands;
    commands.push(command(121, &[2_000_000, 16, 0, 0]));
    commands.push(command(240, &[2_000_000, 1_000_001]));
    let (_, runner) = hero_step_tick(commands, &(map, v2), 3);
    let live = runner.world.tile_passability.live();
    assert_eq!(live[16], 0, "-19 is no chip of 15 files");
    assert_eq!(live[crate::collision::BASE_TILE_SLOT_OFFSET], 1_000_001);
}

#[test]
fn the_map_grid_follows_the_flags_command_240_changed() {
    let (map, mut tileset) = canopy(ALL_BLOCKED);
    tileset.auto_tile_files = vec![WolfString::new("auto.png"); 31];
    let world = MapCollision::new(&map, &tileset);
    let events = [visible(test_event(
        0,
        0,
        0,
        TRIGGER_AUTORUN,
        vec![command(240, &[1, 16])],
    ))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 5);
    let idle = held(None, false);
    runner.tick(&mut player, &idle, &events, &world);
    let held_flag = |runner: &EventRunner| {
        let grid = &runner.world.map_info.grid;
        grid.tileset.as_ref().map(|tileset| tileset.passability[1])
    };
    assert_eq!(held_flag(&runner), Some(ALL_BLOCKED.cast_signed()));
    // The tick after the one that ran 240 shows the flags it left, even where the
    // host (as here) has not copied them into its tileset.
    for _ in 0..2 {
        runner.tick(&mut player, &idle, &events, &world);
    }
    assert_eq!(runner.world.tile_passability.live()[1], 0x10);
    assert_eq!(held_flag(&runner), Some(0x10));
}

#[test]
fn a_parallel_events_message_types_on_and_a_held_confirm_does_not_close_it_at_once() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let long = "A fairly long line of text that types slowly, one character after another";
    let barrier = test_event(7, 1, 1, TRIGGER_PARALLEL, vec![message(long)]);
    let events = [barrier];
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    let confirm = held(None, true);
    // The message opens on the first tick, with the confirm key already held.
    runner.tick(&mut player, &confirm, &events, &world);
    assert!(runner.parallel_events.has_prompt(), "the message is open");
    let mut last = runner.shown_message().expect("shown").reveal().chars;
    let mut grew = 0;
    for _ in 0..40 {
        runner.tick(&mut player, &confirm, &events, &world);
        let Some(shown) = runner.shown_message() else {
            break;
        };
        let chars = shown.reveal().chars;
        assert!(chars >= last, "the reveal never goes back");
        if chars > last {
            grew += 1;
        }
        last = chars;
        if shown.is_complete() {
            break;
        }
    }
    assert!(grew > 3, "the typewriter advances every tick: {grew}");
    // Pressing confirm on a fresh edge after the text is complete closes it.
    runner.tick(&mut player, &held(None, false), &events, &world);
    runner.tick(&mut player, &confirm, &events, &world);
    assert!(
        runner.shown_message().is_none() || runner.shown_message().unwrap().reveal().chars == 0,
        "a fresh confirm answers the completed message"
    );
}

#[test]
fn replaying_this_ticks_overwrites_updates_the_snapshot_without_touching_the_cached_grid() {
    let (map, tileset) = floor();
    let collision = MapCollision::new(&map, &tileset);
    let cached = Arc::new(collision.grid());
    let mut snapshot = Arc::clone(&cached);
    let overwrite = ChipOverwrite {
        layer: 0,
        x: 1,
        y: 1,
        width: 2,
        height: 1,
        tile: 1,
    };
    replay_overwrites(&mut snapshot, &[]);
    assert!(Arc::ptr_eq(&snapshot, &cached), "nothing pending: no copy");
    replay_overwrites(&mut snapshot, &[overwrite]);
    assert_eq!(snapshot.tiles[9 + 1], 1);
    assert_eq!(snapshot.tiles[9 + 2], 1);
    assert_eq!(snapshot.tiles[9], 0);
    assert_eq!(
        cached.tiles[9 + 1],
        0,
        "the cache still mirrors the host's map"
    );
}

#[test]
fn a_same_frame_erase_and_show_keeps_picture_effects_only_below_version_330() {
    // A parallel event fades picture 70 (`RelOpacity(-255)`), then in the
    // same frame erases 0..=3000 at once and shows it again.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let run = |adjusted_version: i32| {
        let mut runner = runner_with(&[]);
        runner.compat = CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
        let mut player = Player::new(2, 1);
        let idle = held(None, false);
        let pictures = |runner: &mut EventRunner, action| {
            runner.world.pictures.apply(crate::picture::PictureCommand {
                ids: (70, 70),
                delay: 0,
                action,
            });
        };
        runner.tick(&mut player, &idle, &[], &world);
        pictures(
            &mut runner,
            crate::picture::PictureAction::Show {
                source: crate::picture::PictureSource::File("Picture/A.png".to_owned()),
                change: crate::picture::PictureChange::default(),
            },
        );
        runner.tick(&mut player, &idle, &[], &world);
        pictures(
            &mut runner,
            crate::picture::PictureAction::Effect(
                crate::picture_effect::PictureEffect::RelOpacity {
                    opacity: -255,
                    duration: 0,
                },
            ),
        );
        runner.world.pictures.apply(crate::picture::PictureCommand {
            ids: (0, 3000),
            delay: 0,
            action: crate::picture::PictureAction::Erase { duration: 0 },
        });
        pictures(
            &mut runner,
            crate::picture::PictureAction::Show {
                source: crate::picture::PictureSource::File("Picture/A.png".to_owned()),
                change: crate::picture::PictureChange::default(),
            },
        );
        runner
            .world
            .pictures
            .get(70)
            .map(|p| p.effects.opacity_delta())
    };
    assert_eq!(run(329), Some(-255), "an old game keeps the fade");
    assert_eq!(run(330), Some(0), "a newer game resets it");
}

#[test]
fn a_forced_route_arriving_on_a_player_touch_event_marks_it_before_the_next_step() {
    // the player-touch check of the tile the hero came to rest on
    // runs before the forced route steps again, so the route does not chain
    // on to the next tile and the event's step backward leaves (4, 4) for (3, 4).
    use crate::actor::route;
    use wolf_parsers::{MovementRoute, RouteCommand};
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let barrier = vec![
        move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(route::STEP_BACKWARD, &[])]),
        message("blocked"),
    ];
    let mut barrier = test_event(3, 4, 4, TRIGGER_PLAYER_TOUCH, barrier);
    (
        barrier.pages[0].contact_width,
        barrier.pages[0].contact_height,
    ) = (1, 1);
    let events = [barrier];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(1, 4);
    let walk = MovementRoute {
        unknown: [0; 5],
        flags: ROUTE_SKIP,
        commands: vec![
            RouteCommand {
                id: route::AUTO_MOVE_LARGE,
                args: vec![8, 4],
            };
            1
        ],
    };
    runner.hero.force_host_route(walk);
    let idle = held(None, false);
    let mut beyond = false;
    let mut pushed_back = false;
    let mut shown_at = None;
    for tick in 0..200 {
        let signal = runner.tick(&mut player, &idle, &events, &world);
        beyond |= player.tile_x > 4;
        // The step backward starts from the arrived tile, not the next one.
        if player.is_moving && player.target_x < player.tile_x {
            pushed_back = true;
            assert_eq!(player.tile_x, 4);
            assert_eq!(player.target_x, 3);
        }
        if signal == shown("blocked") {
            shown_at = Some(tick);
            break;
        }
    }
    assert!(shown_at.is_some(), "the barrier event ran");
    assert!(!beyond, "the route did not chain past the barrier tile");
    assert!(pushed_back || player.tile_x <= 4);
}

/// Row 1 of the test "Character Sprites" list ("CharaChip/Mask.png"), as a route command 44
/// argument that reads `V[0]`.
const SPRITE_FROM_V0: i32 = 2_000_000;

/// Command 121 setting `V[0]` to `value`.
fn set_v0(value: i32) -> EventCommand {
    command(121, &[2_000_000, value, 0, 0])
}

#[test]
fn command_201_runs_its_route_settings_before_the_next_command_changes_a_variable() {
    // Event 0 sets V[0] = 1, gives event 1 a route whose first command takes its sheet from V[0]
    // (row 1), clears V[0] and gives itself the same route: Game.exe runs the route's first pass
    // within the command, so event 1 keeps row 1 and event 0 gets row 0.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        set_v0(1),
        move_route(1, ROUTE_SKIP, &[(44, &[SPRITE_FROM_V0])]),
        set_v0(0),
        move_route(-1, ROUTE_SKIP, &[(44, &[SPRITE_FROM_V0])]),
        message("done"),
    ];
    let events = [
        visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, commands)),
        visible(test_event(1, 1, 1, 0, Vec::new())),
    ];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    assert_eq!(
        runner.actors[1].sprite.as_deref(),
        Some("CharaChip/Mask.png"),
        "the route read V[0] at the 201"
    );
    assert_eq!(
        runner.actors[0].sprite.as_deref(),
        Some("CharaChip/Hero.png")
    );
    assert_eq!(runner.world.move_routes, [], "nothing is left to start");
    assert_eq!(runner.world.routes_running, []);
}

#[test]
fn command_201_reads_a_variable_after_a_wait_when_the_wait_is_over() {
    // The route waits, then takes its sheet from V[0]: the wait stops the first pass at the
    // 201, so the sheet is read once the wait is over, not at the 201 (V[0] = 0 then, row 0).
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        set_v0(0),
        move_route(1, ROUTE_SKIP, &[(47, &[1]), (44, &[SPRITE_FROM_V0])]),
        set_v0(1),
        message("done"),
    ];
    let events = [
        visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, commands)),
        visible(test_event(1, 1, 1, 0, Vec::new())),
    ];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    // The route is still waiting when the 201 returns, and it is what runs on.
    assert_eq!(runner.actors[1].sprite, None);
    assert_eq!(runner.world.routes_running, [RouteTarget::Event(1)]);
    for _ in 0..10 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    assert_eq!(
        runner.actors[1].sprite.as_deref(),
        Some("CharaChip/Mask.png"),
        "V[0] was 1 by the time the wait ended"
    );
    assert_eq!(runner.world.routes_running, []);
}

#[test]
fn a_route_that_ends_inside_command_201_does_not_hold_commands_202_or_the_wait_flag() {
    // A route of settings only ends in its first pass and is gone when the 201 returns: neither
    // its "Wait for Completion" nor a 202 after it holds the event.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(1, ROUTE_SKIP | ROUTE_WAIT, &[(29, &[5])]),
        command(202, &[]),
        message("done"),
    ];
    let events = [
        visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, commands)),
        visible(test_event(1, 1, 1, 0, Vec::new())),
    ];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    assert_eq!(runner.actors[1].move_speed, 5);
    assert_eq!(runner.world.routes_running, []);
}

#[test]
fn a_route_that_blocks_in_command_201_still_holds_the_wait_and_commands_202() {
    // A walk goes on past the 201 over later ticks: the event waits for it, with the walk
    // listed as running as soon as the 201 returns.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    for wait_flag in [ROUTE_WAIT, 0] {
        let mut commands = vec![move_route(1, ROUTE_SKIP | wait_flag, &[(2, &[])])];
        if wait_flag == 0 {
            commands.push(command(202, &[]));
        }
        commands.push(message("done"));
        let events = [
            visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, commands)),
            visible(test_event(1, 1, 1, 0, Vec::new())),
        ];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        assert_eq!(runner.world.routes_running, [RouteTarget::Event(1)]);
        let mut shown_at = None;
        for tick in 3..=40 {
            if runner.tick(&mut player, &held(None, false), &events, &world) == shown("done") {
                shown_at = Some(tick);
                break;
            }
        }
        assert!(shown_at.is_some(), "the message follows the walk");
        assert_eq!(runner.world.routes_running, []);
        assert_eq!(runner.actors[1].position().x, 2 * UNITS_PER_TILE);
    }
}

#[test]
fn a_hero_route_start_shows_the_hero_moving_to_the_next_command() {
    // Command 201 on the hero starts its first step at once; the command after it reads
    // "Hero Moving?" (system variable 35) as 1, not the 0 of the tick before.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-2, ROUTE_SKIP, &[(1, &[]), (1, &[])]),
        command(121, &[2_000_000, 9_000_035, 0, 0x08]),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.variables.system_var(35), 0, "standing");
    talk(&mut runner, &mut player, &events, &world);
    assert!(player.is_moving);
    let scope = trigger_scope(runner.map_id);
    assert_eq!(runner.world.variables.get_int(scope, 2_000_000), 1);
}

/// The hero's 5-pattern sheet column on each tick of a walk of `steps` left steps started by
/// a main event whose route is `setup` then the walk.
fn walk_columns(setup: &[(u8, &[i32])], steps: usize) -> Vec<usize> {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let walk = vec![(1u8, &[][..]); steps];
    let commands = vec![
        move_route(-2, ROUTE_SKIP, setup),
        move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &walk),
    ];
    let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    player.set_pattern_count(5);
    talk(&mut runner, &mut player, &events, &world);
    let mut columns = Vec::new();
    for _ in 0..steps * 8 {
        runner.tick(&mut player, &held(None, false), &events, &world);
        columns.push(player.animation_column());
    }
    assert_eq!(
        player.tile_x,
        4 - i32::try_from(steps).unwrap(),
        "the walk was taken"
    );
    columns
}

#[test]
fn a_hero_with_walk_animation_off_walks_a_route_on_its_neutral_column() {
    // Route command 35 ("Walk Animation" off) on the hero: three steps (24 ticks, past the
    // 11-tick pattern length) never leave column 2 of a 5-pattern sheet.
    assert!(
        walk_columns(&[(35, &[])], 3)
            .iter()
            .all(|&column| column == 2)
    );
}

#[test]
fn a_hero_walks_a_route_through_its_walk_cycle_by_default() {
    assert!(walk_columns(&[], 3).iter().any(|&column| column != 2));
}

// ---- Pro skip marker (1002) -------------------------------------------------

/// Common events for the skip marker tests, their ID the list index: 0 waits (the Main Event's
/// call), 1 is a parallel one that runs `1002` once, 2 is the autorun skip-recovery one.
fn skip_marker_runner() -> EventRunner {
    let waiter = test_common_event(0, "Waiter", 0, 0, None, vec![command(180, &[600])]);
    // Runs while V[9] == 0: the marker, then V[8] = 1 (starts the recovery), V[9] = 1.
    let skipper = triggered_common_event(
        1,
        0x23,
        2_000_009,
        0,
        vec![
            command(1002, &[]),
            command(121, &[2_000_008, 1, 0, 0]),
            command(121, &[2_000_009, 1, 0, 0]),
        ],
    );
    // Autorun while V[8] == 1: V[7] = 1, V[8] = 0.
    let recovery = triggered_common_event(
        2,
        0x21,
        2_000_008,
        1,
        vec![
            command(121, &[2_000_007, 1, 0, 0]),
            command(121, &[2_000_008, 0, 0, 0]),
        ],
    );
    runner_with(&[waiter, skipper, recovery])
}

#[test]
fn a_parallel_skip_marker_unwinds_the_main_events_common_event() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = skip_marker_runner();
    let mut player = Player::new(4, 4);
    let waiter = Arc::clone(runner.world.common_events.get(0).unwrap());
    runner.interpreter.start_common(trigger_scope(1), &waiter);
    let idle = held(None, false);

    runner.tick(&mut player, &idle, &[], &world);
    // The parallel common event went on past the marker, and the Main Event still waits.
    assert_eq!((v(&runner, 8), v(&runner, 9)), (1, 1));
    assert_eq!(runner.interpreter.root_common_event(), Some(0));
    assert_eq!(v(&runner, 7), 0, "the recovery waits for the unwind");

    // The next Main Event step unwinds the call, so the autorun recovery runs at once.
    runner.tick(&mut player, &idle, &[], &world);
    assert_eq!(v(&runner, 7), 1, "the recovery common event ran");
    assert_ne!(runner.interpreter.root_common_event(), Some(0));
    assert!(!runner.world.abort_main_event);
}

#[test]
fn a_parallel_skip_marker_does_nothing_without_a_main_common_event() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let idle = held(None, false);
    // Idle Main Event, then one running a map event's page only.
    for map_event in [false, true] {
        let mut runner = skip_marker_runner();
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_AUTORUN,
            vec![command(180, &[600])],
        ))];
        let mut player = Player::new(4, 4);
        if map_event {
            runner.reset_actors(&events);
        }
        let events: &[WolfMapEvent] = if map_event { &events } else { &[] };
        for _ in 0..3 {
            runner.tick(&mut player, &idle, events, &world);
        }
        assert_eq!(v(&runner, 9), 1, "the parallel event ran: {map_event}");
        assert!(!runner.world.abort_main_event, "no unwind: {map_event}");
        // The map event's page is still the Main Event (idle: the autorun recovery ran).
        assert_eq!(runner.interpreter.event_id(), map_event.then_some(3));
    }
}

#[test]
fn the_main_events_own_skip_marker_ends_its_common_event_call() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let own = test_common_event(
        0,
        "Own",
        0,
        0,
        None,
        vec![
            command(121, &[2_000_003, 1, 0, 0]),
            command(1002, &[]),
            command(121, &[2_000_004, 1, 0, 0]),
        ],
    );
    let mut runner = runner_with(&[own]);
    let mut player = Player::new(4, 4);
    let event = Arc::clone(runner.world.common_events.get(0).unwrap());
    runner.interpreter.start_common(trigger_scope(1), &event);
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!(
        (v(&runner, 3), v(&runner, 4)),
        (1, 0),
        "ended at the marker"
    );
    assert!(!runner.interpreter.is_running());
}

#[test]
fn a_rearmed_option_off_route_keeps_the_keyboard_walk_cycle_going() {
    // A parallel event re-arms `Set Sprite, Idle Animation Off, Animation Frequency` on the hero
    // every frame while a key is held. Game.exe's neutral reset for a character without Idle
    // Animation is the standing update's, so the walk's accumulator keeps counting across the
    // arrivals (every 8 ticks here) and the cycle advances once it passes the threshold. Confirmed
    // on v3.691; universal.
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let route = move_route(-2, ROUTE_SKIP, &[(44, &[1]), (33, &[]), (31, &[2])]);
    let events = [test_event(2, 0, 0, TRIGGER_PARALLEL, vec![route])];
    let mut runner = EventRunner::new();
    runner.reset_actors(&events);
    let mut player = Player::new(1, 4);
    let right = held(Some(Direction::Right), false);
    let mut peak = 0.0_f64;
    let mut previous = 0.0_f64;
    let mut cycled = false;
    for _ in 0..30 {
        runner.tick(&mut player, &right, &events, &world);
        if player.cycle_index > 0 {
            cycled = true;
        }
        if player.cycle_index == 0 && !cycled {
            assert!(
                player.accumulator >= previous,
                "the accumulator started over at an arrival: {previous} -> {}",
                player.accumulator
            );
        }
        previous = player.accumulator;
        peak = peak.max(player.accumulator);
    }
    assert!(cycled, "the walk cycle never advanced (peak {peak})");
}

#[test]
fn character_mask_requests_reach_followers_hero_this_event_and_map_events() {
    use crate::screen_mask::CharacterMaskRequest;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let events = [
        visible(test_event(3, 2, 2, TRIGGER_ACTION_KEY, Vec::new())),
        visible(test_event(8, 5, 2, TRIGGER_ACTION_KEY, Vec::new())),
    ];
    let mut runner = EventRunner::new();
    let mut player = Player::new(4, 4);
    runner.tick(&mut player, &held(None, false), &events, &world);
    // Type 7 over -4..=-1 run by event 8 (`-1` this event), then type 7 on 3 and type 8 on 3.
    let request = |lo, hi, on| CharacterMaskRequest {
        lo,
        hi,
        this_event: Some(8),
        on,
    };
    runner.world.character_masks.extend([
        request(-4, -1, true),
        request(3, 3, true),
        request(3, 3, false),
    ]);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert!(runner.hero.mask_enabled);
    let followers: Vec<bool> = runner
        .follower_actors
        .iter()
        .map(|a| a.mask_enabled)
        .collect();
    assert_eq!(followers.first(), Some(&true), "-3 is follower 0");
    assert_eq!(followers.get(1), Some(&true), "-4 is follower 1");
    assert!(followers.iter().skip(2).all(|&on| !on));
    assert!(
        !runner.actors[0].mask_enabled,
        "event 3 turned on, then off"
    );
    assert!(
        runner.actors[1].mask_enabled,
        "event 8 ran the command (-1)"
    );
    assert!(runner.world.character_masks.is_empty());
}

#[test]
fn a_map_load_takes_attached_pictures_off_the_events_but_not_the_party() {
    use crate::picture::{AttachOp, PictureAttach};
    let mut runner = EventRunner::new();
    let attach = |picture| PictureAttach {
        picture,
        op: AttachOp::from_layer(0),
        no_map_zoom: false,
    };
    let attachments = runner.world.pictures.attachments_mut();
    attachments.apply(RouteTarget::Hero, attach(1));
    attachments.apply(RouteTarget::Follower(2), attach(2));
    attachments.apply(RouteTarget::Event(4), attach(3));
    runner.reset_actors(&[]);
    let left: Vec<i32> = runner
        .world
        .pictures
        .attachments()
        .iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(left, [1, 2]);
}

#[test]
fn a_settings_route_after_a_transfer_replaces_the_leftover_event_route() {
    // A route given without "Wait" is still running when its event transfers the hero. The
    // next event's settings-only route takes its place, so none of the old steps remain.
    use crate::actor::route;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let step: (u8, &[i32]) = (2, &[]);
    let before = [visible(test_event(
        1,
        0,
        0,
        TRIGGER_AUTORUN,
        vec![
            move_route(-2, ROUTE_SKIP, &[step; 4]),
            command(130, &[-1, 4, 12, -1, 1]),
        ],
    ))];
    let after = [visible(test_event(
        2,
        0,
        0,
        TRIGGER_AUTORUN,
        vec![
            move_route(-2, ROUTE_SKIP, &[(route::SET_MOVE_SPEED, &[2])]),
            message("arrived"),
        ],
    ))];
    let destination = HalfPoint { x: 4, y: 12 };
    // A runner and hero just after the host has placed them, the old route still running.
    let transfer = || {
        let mut runner = EventRunner::new();
        runner.reset_actors(&before);
        let mut player = Player::new(1, 4);
        let idle = held(None, false);
        let mut transferred = false;
        for _ in 0..60 {
            let signal = runner.tick(&mut player, &idle, &before, &world);
            if matches!(signal, Some(InterpreterSignal::MapTransfer { .. })) {
                // The host's part: the hero is placed.
                player.warp_to(destination);
                transferred = true;
                break;
            }
        }
        assert!(transferred, "the transfer never happens");
        assert!(runner.hero.has_forced_route(), "the old route is left over");
        (runner, player)
    };
    let idle = held(None, false);

    // The same map: only the map update runs.
    let (mut runner, mut player) = transfer();
    runner.update_map(&after);
    // The leftover route has already issued one step when the next event's route arrives; that
    // step ends, and the route it came from is gone.
    assert_eq!(
        runner.tick(&mut player, &idle, &after, &world),
        shown("arrived")
    );
    assert!(player.is_moving);
    for _ in 0..100 {
        runner.tick(&mut player, &idle, &after, &world);
    }
    assert!(!runner.hero.has_forced_route());
    assert_eq!(runner.hero.move_speed, 2);
    assert_eq!(
        player.position(),
        HalfPoint {
            x: destination.x + 2,
            ..destination
        },
        "no extra steps"
    );

    // Another map: loading its actors leaves the hero's route running, so the next event's
    // settings-only route replaces it exactly as on the same map.
    let (mut runner, mut player) = transfer();
    runner.reset_actors(&after);
    assert!(
        runner.hero.has_forced_route(),
        "the transfer keeps the route"
    );
    assert_eq!(
        runner.tick(&mut player, &idle, &after, &world),
        shown("arrived")
    );
    for _ in 0..100 {
        runner.tick(&mut player, &idle, &after, &world);
    }
    assert!(!runner.hero.has_forced_route());
    assert_eq!(runner.hero.move_speed, 2);
    assert_eq!(
        player.position(),
        HalfPoint {
            x: destination.x + 2,
            ..destination
        },
        "no extra steps"
    );
}

#[test]
fn a_loaded_saves_mask_flags_replace_every_characters() {
    // A save flags its characters one by one: a load sets them all, and the next
    // snapshot lists them for the save after.
    let events = [
        test_event(1, 1, 1, TRIGGER_AUTORUN, vec![]),
        test_event(4, 2, 2, TRIGGER_AUTORUN, vec![]),
    ];
    let mut player = Player::new(4, 4);
    let mut runner = floor_runner(&events, &mut player);
    runner.hero.mask_enabled = true;

    runner.restore_character_masks(&[-3, 4].into(), &events);

    assert!(!runner.hero.mask_enabled);
    assert!(runner.follower_actors[0].mask_enabled);
    assert!(!runner.follower_actors[1].mask_enabled);
    assert_eq!(
        runner
            .actors
            .iter()
            .map(|a| a.mask_enabled)
            .collect::<Vec<_>>(),
        [false, true]
    );
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.tick(&mut player, &held(None, false), &events, &world);
    assert_eq!(runner.world.map_info.masked_characters, [-3, 4].into());
}

#[test]
fn an_applied_mask_request_is_in_the_snapshot_a_later_event_saves() {
    // The runner applies command 290's character flags between events, and the snapshot is
    // rebuilt only at its own points: an event saving in between must still see the flag.
    let mut player = Player::new(4, 4);
    let mut runner = floor_runner(&[], &mut player);
    runner
        .world
        .character_masks
        .push(crate::screen_mask::CharacterMaskRequest {
            lo: -2,
            hi: -2,
            this_event: None,
            on: true,
        });

    runner.apply_character_effects(&[]);

    assert!(runner.world.character_masks.is_empty());
    assert_eq!(runner.world.map_info.masked_characters, [-2].into());
}

/// A parallel common event keeping command 124's "Moving?" of the hero in V[0] and of the first
/// follower in V[1]: it runs between the arrival of a step and the start of the next.
fn moving_reader() -> wolf_parsers::CommonEvent {
    let command = crate::test_support::command;
    triggered_common_event(
        5,
        0x03,
        0,
        0,
        vec![
            command(124, &[2_000_000, 0x1000, -2, 17]),
            command(124, &[2_000_001, 0x1000, -3, 17]),
        ],
    )
}

/// Walks the hero left to right and releases mid-step; returns how many ticks after the last
/// movement read 1.
fn walk_and_stop_reading_moving(compat: CompatProfile) -> usize {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut runner = runner_with(&[moving_reader()]);
    runner.compat = compat;
    let mut player = Player::new(0, 4);
    let walk = held(Some(Direction::Right), false);
    // The input phase starts the first step after the events have read.
    runner.tick(&mut player, &walk, &[], &world);
    assert_eq!(v(&runner, 0), 0, "not yet moved");
    let mut boundaries = 0;
    for tick in 0..40 {
        let tile = player.tile_x;
        runner.tick(&mut player, &walk, &[], &world);
        boundaries += i32::from(player.tile_x != tile);
        assert_eq!(v(&runner, 0), 1, "hero, tick {tick}");
    }
    assert!(boundaries >= 2, "the walk crossed {boundaries} tiles");
    assert_eq!(v(&runner, 1), 1, "the follower trails");
    while player.step_progress == 0 {
        runner.tick(&mut player, &walk, &[], &world);
    }
    while player.is_moving {
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(v(&runner, 0), 1, "still finishing the step");
    }
    let tail = (0..10)
        .take_while(|_| {
            runner.tick(&mut player, &held(None, false), &[], &world);
            v(&runner, 0) == 1
        })
        .count();
    runner.tick(&mut player, &held(None, false), &[], &world);
    assert_eq!((v(&runner, 0), v(&runner, 1)), (0, 0), "at rest");
    tail
}

#[test]
fn a_continuous_walk_reads_moving_across_tile_boundaries_then_decays() {
    // The first 0 is 2 ticks after the arrival below the grace version, 4 from it on.
    assert_eq!(walk_and_stop_reading_moving(CompatProfile::v330()), 1);
    assert_eq!(walk_and_stop_reading_moving(CompatProfile::latest()), 3);
}

#[test]
fn a_map_event_reads_moving_by_its_page_and_erasure() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let shown = test_event(3, 1, 1, TRIGGER_ACTION_KEY, Vec::new());
    let mut hidden = test_event(4, 3, 3, TRIGGER_ACTION_KEY, Vec::new());
    require(&mut hidden, 0, 2_000_009, 1);
    let events = [shown, hidden];
    let mut runner = runner_with(&[]);
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    let tick = |runner: &mut EventRunner, player: &mut Player| {
        runner.tick(player, &held(None, false), &events, &world);
    };
    let moving = |runner: &EventRunner, index: usize| {
        let info = &runner.world.map_info;
        info.character_field(&info.events[index], 17)
    };
    tick(&mut runner, &mut player);
    assert_eq!(moving(&runner, 0), Some(0));
    assert_eq!(moving(&runner, 1), Some(-1), "no active page");
    // A history left over from a walk counts only its newest delta on an active event.
    runner.actors[0].body.motion.record(true, true);
    runner.refresh_map_info(
        &player,
        &events,
        &world,
        Arc::clone(&runner.world.map_info.grid),
    );
    assert_eq!(moving(&runner, 0), Some(1));
    tick(&mut runner, &mut player);
    assert_eq!(moving(&runner, 0), Some(0));
    // Erased, the same event counts the whole history, as the hero does.
    runner.actors[0].body.motion.record(true, true);
    runner.actors[0].erase(0);
    tick(&mut runner, &mut player);
    assert_eq!(moving(&runner, 0), Some(1));
}

#[test]
fn a_savestate_keeps_the_movement_history_and_an_older_one_restores_none() {
    let mut runner = runner_with(&[]);
    let mut player = Player::new(4, 4);
    player.motion.record(true, true);
    player.followers[0].motion.record(true, false);
    let events = [test_event(3, 1, 1, TRIGGER_ACTION_KEY, Vec::new())];
    runner.reset_actors(&events);
    runner.actors[0].body.motion.record(false, true);
    let meta = crate::savestate::StateMeta::default();
    let mut builder = crate::savestate::StateBuilder::new(&meta);
    builder.core(&runner, &player);
    let bytes = builder.finish();
    // The movement section comes before the overlays section, the last one: cut off both, the
    // state is one written before the movement history existed.
    let file = crate::savestate::StateFile::parse(&bytes).unwrap();
    let motion_len = file
        .section(crate::savestate::tags::MOTION_HISTORY)
        .unwrap()
        .len();
    let overlays_len = file
        .section(crate::savestate::tags::OVERLAYS)
        .unwrap()
        .len();
    // Each section has a 6-byte header: a 2-byte tag and a 4-byte length.
    let older = bytes.len() - 12 - motion_len - overlays_len;
    for (cut, kept) in [(bytes.len(), true), (older, false)] {
        let file = crate::savestate::StateFile::parse(&bytes[..cut]).unwrap();
        let mut restored = runner.clone();
        let mut hero = player.clone();
        file.restore_core(&mut restored, &mut hero, &events, &mut |_| None)
            .unwrap();
        let motion = (
            hero.motion,
            hero.followers[0].motion,
            restored.actors[0].body.motion,
        );
        let saved = (
            player.motion,
            player.followers[0].motion,
            runner.actors[0].body.motion,
        );
        let none = MotionHistory::default();
        assert_eq!(motion, if kept { saved } else { (none, none, none) });
    }
}

/// A picture linked to the scroll reads against the camera the scroll gives at once (an instant
/// scroll, an instant return) and on every frame of a timed scroll, not the previous frame's.
/// Windows-confirmed 2026-12-18; confirmed on v3.691 only, other eras unverified.
#[test]
fn a_linked_picture_reads_the_live_camera_after_a_scroll() {
    let (mut runner, big, tileset) = big_map_runner();
    let world = MapCollision::new(&big, &tileset);
    let mut show = command(150, &[0x0200_0020, 7, 0, 0, 0, 1, 255, 40, 30, 100, 0]);
    show.str_args = vec![WolfString::new("x")];
    // V[2n] = camera X, V[2n + 1] = the picture's X read in the same frame.
    let read = |n: i32| {
        [
            command(121, &[2_000_000 + 2 * n, 9_000_104, 0, 0x0008]),
            command(124, &[2_000_001 + 2 * n, 0x4000, 7, 0]),
        ]
    };
    // V[6] = the camera X the picture was shown against.
    let mut commands = vec![show, command(121, &[2_000_006, 9_000_104, 0, 0x0008])];
    commands.push(command(281, &[0x180, 2, 1]));
    commands.extend(read(0));
    commands.push(command(281, &[0x181]));
    commands.extend(read(1));
    commands.extend([command(281, &[0x20, 2, 1]), command(180, &[4])]);
    commands.extend(read(2));
    commands.push(command(123, &[0]));
    let events = [test_event(11, 2, 2, TRIGGER_AUTORUN, commands)];
    runner.reset_actors(&events);
    let mut player = Player::new(20, 15);
    for _ in 0..12 {
        runner.tick(&mut player, &held(None, false), &events, &world);
    }
    let scope = trigger_scope(runner.map_id);
    let v = |n: i32| runner.world.variables.get_int(scope, 2_000_000 + n);
    for n in 0..3 {
        assert_eq!(
            v(2 * n + 1),
            40 + v(6) - v(2 * n),
            "picture X against camera X {} (read {n})",
            v(2 * n)
        );
    }
    assert_ne!(v(0), v(2), "the instant scroll and the return differ");
}

/// Command 281's camera and a linked picture on a map that fits the view (20x15), is smaller
/// than it (10x10) and is wider than it (40x30), at 320x240 with 16-pixel tiles: the values a
/// real Windows run of the 3.691 runtime gives (confirmed 2026-12-18), for an instant scroll of
/// (+2, +1) tiles, a picture declared at (40, 30) linked to the scroll, and an instant return.
/// Confirmed on v3.691 only, other eras unverified.
#[test]
fn windows_confirmed_scroll_camera_and_linked_picture_on_v3691() {
    // (map size, camera before, camera after the scroll, the picture after it, camera after
    // the return)
    type Row = ((u32, u32), (i32, i32), (i32, i32), (i32, i32), (i32, i32));
    let rows: [Row; 3] = [
        ((20, 15), (0, 0), (0, 0), (40, 30), (0, 0)),
        ((10, 10), (0, 0), (0, 0), (40, 30), (0, 0)),
        ((40, 30), (168, 128), (200, 144), (8, 14), (168, 128)),
    ];
    for ((w, h), before, scrolled, picture, returned) in rows {
        let tiles = vec![0; usize::try_from(w * h).unwrap()];
        let (big, tileset) = (map(w, h, &[&tiles]), tileset(&[]));
        let world = MapCollision::new(&big, &tileset);
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        let mut show = command(150, &[0x0200_0020, 7, 0, 0, 0, 1, 255, 40, 30, 100, 0]);
        show.str_args = vec![WolfString::new("x")];
        let camera = |n: i32| {
            [
                command(121, &[2_000_000 + n, 9_000_104, 0, 0x0008]),
                command(121, &[2_000_001 + n, 9_000_105, 0, 0x0008]),
            ]
        };
        let mut commands = vec![show];
        commands.extend(camera(0));
        commands.push(command(281, &[0x180, 2, 1]));
        commands.extend(camera(2));
        commands.push(command(124, &[2_000_004, 0x4000, 7, 0]));
        commands.push(command(124, &[2_000_005, 0x4000, 7, 1]));
        commands.push(command(281, &[0x181]));
        commands.extend(camera(6));
        let events = [test_event(11, 2, 2, TRIGGER_AUTORUN, commands)];
        runner.reset_actors(&events);
        let mut player = Player::new(i32::try_from(w / 2).unwrap(), i32::try_from(h / 2).unwrap());
        for _ in 0..12 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        let scope = trigger_scope(runner.map_id);
        let v = |n: i32| runner.world.variables.get_int(scope, 2_000_000 + n);
        let got = ((v(0), v(1)), (v(2), v(3)), (v(4), v(5)), (v(6), v(7)));
        assert_eq!(got, (before, scrolled, picture, returned), "map {w}x{h}");
    }
}

#[test]
fn route_set_sprite_reads_a_database_reference() {
    // The variable database cell type 0, data 0, field 0 holds row 1 of
    // "Character Sprites".
    const CELL: i32 = 1_100_000_000;
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let commands = vec![
        move_route(-1, ROUTE_SKIP, &[(44, &[CELL])]),
        message("done"),
    ];
    let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, commands))];
    let mut runner = EventRunner::new();
    runner.world.databases.system = Some(crate::test_support::test_system_database().into());
    let cells = crate::test_support::db_type(
        "cells",
        vec![crate::test_support::field(
            "sheet",
            0,
            wolf_parsers::database::DbValueIndex::Int(0),
        )],
        vec![crate::test_support::row(vec![1], &[])],
    );
    runner.world.databases.variable = Some(
        wolf_parsers::database::WolfDatabase {
            is_utf8: true,
            types: vec![cells],
        }
        .into(),
    );
    runner.reset_actors(&events);
    let mut player = Player::new(4, 4);
    assert_eq!(
        talk(&mut runner, &mut player, &events, &world),
        shown("done")
    );
    assert_eq!(
        runner.actors[0].sprite.as_deref(),
        Some("CharaChip/Mask.png")
    );
}

/// Parallel common event 1 (while `V[10] == 0`) with `commands`, and autorun common event 2
/// (while `V[30] == 1`) that clears `V[30]` first and so runs `main` once.
fn parallel_and_one_shot_main(commands: Vec<EventCommand>, main: &[EventCommand]) -> EventRunner {
    let parallel = triggered_common_event(1, 0x22, 2_000_010, 0, commands);
    let mut once = vec![command(121, &[2_000_030, 0, 0, 0])];
    once.extend_from_slice(main);
    let once = triggered_common_event(2, 0x21, 2_000_030, 1, once);
    let mut runner = runner_with(&[parallel, once]);
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_030, 1);
    runner
}

fn set_v(n: i32, value: i32) -> EventCommand {
    command(121, &[2_000_000 + n, value, 0, 0])
}

fn add_one(n: i32) -> EventCommand {
    command(121, &[2_000_000 + n, 1, 0, 0x100])
}

fn tick_idle(runner: &mut EventRunner) {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    runner.tick(&mut Player::new(4, 4), &held(None, false), &[], &world);
}

#[test]
fn parallel_ce_not_started_same_tick_when_main_calls_and_waits() {
    let wait = command(180, &[1]);
    let mut runner = parallel_and_one_shot_main(
        vec![
            wait.clone(),
            add_one(20),
            wait,
            set_v(10, 1),
            command(172, &[]),
        ],
        &[set_v(10, 0), command(210, &[500_001, 0])],
    );
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_010, 1);

    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 0);
    assert!(!runner.parallel.is_running(1), "not until the next tick");
    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 1);
    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 1, "the waiting copy is gone before it runs");
    assert!(!runner.parallel.is_running(1));
}

#[test]
fn parallel_ce_turned_off_by_waiting_main_event_still_runs_that_frame() {
    let wait = command(180, &[1]);
    let mut runner =
        parallel_and_one_shot_main(vec![add_one(20)], &[wait.clone(), set_v(10, 1), wait]);

    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 1);
    tick_idle(&mut runner);
    assert_eq!(v(&runner, 10), 1);
    assert_eq!(v(&runner, 20), 2, "its slot lasts until the next refresh");
    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 2);
}

#[test]
fn parallel_ce_enabling_and_calling_without_wait_runs_parallel_after_return() {
    let mut runner = parallel_and_one_shot_main(
        vec![add_one(20)],
        &[set_v(10, 0), command(210, &[500_001, 0])],
    );
    runner
        .world
        .variables
        .set_int(trigger_scope(1), 2_000_010, 1);

    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 2, "called once, then run in parallel");
}

#[test]
fn parallel_ce_turning_self_off_and_waiting_is_purged_next_tick() {
    let pass = triggered_common_event(
        1,
        0x22,
        2_000_010,
        0,
        vec![add_one(20), set_v(10, 1), command(180, &[5]), add_one(21)],
    );
    let mut runner = runner_with(&[pass]);

    tick_idle(&mut runner);
    assert_eq!(v(&runner, 20), 1);
    for _ in 0..10 {
        tick_idle(&mut runner);
    }
    assert_eq!((v(&runner, 20), v(&runner, 21)), (1, 0));
}

#[test]
fn an_event_shifted_off_the_top_row_is_also_listed_at_the_bottom_before_ver_3_73_9() {
    let (map, tileset) = floor();
    let world = MapCollision::new(&map, &tileset);
    let mut shifted = test_event(3, 2, 0, 0, Vec::new());
    shifted.pages[0].flags |= page_options::HALF_TILE_UP;
    let events = [shifted];
    for (version, expected) in [
        (
            372,
            vec![HalfPoint { x: 4, y: -1 }, HalfPoint { x: 4, y: 17 }],
        ),
        (373, vec![HalfPoint { x: 4, y: -1 }]),
    ] {
        let mut runner = runner_with(&[]);
        runner.compat = CompatProfile::from_adjusted_version(version, 0xC4);
        runner.step_unit = StepUnit::Half;
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        let at: Vec<HalfPoint> = runner
            .unit_occupants(&events, None, None)
            .iter()
            .map(|occupant| occupant.at)
            .collect();
        assert_eq!(at, expected, "version {version}");
    }
}
