//! Transfers, party, move-route, map-edit and scroll opcodes of the event interpreter.

use crate::common::*;
use pretty_assertions::assert_eq;

#[test]
fn idle_interpreter_does_nothing() {
    let mut interpreter = EventInterpreter::new();
    let mut vars = EventWorld::default();
    assert!(!interpreter.is_running());
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut vars), None);
    assert_eq!(
        (interpreter.message(), interpreter.event_id()),
        (None, None)
    );
    assert!(interpreter.choices().is_none());
}

#[test]
fn extracts_transfer_arguments() {
    // Sample Game, SampleMapA "Dungeon Door": mode 2, with the fade.
    let (mut interpreter, mut vars) = run(&[command(130, &[-1, 7, 27, 3, 32]), message("after")]);
    vars.transition.frames = 2;
    assert_eq!(
        interpreter.resume(&NONE, &mut vars),
        Some(InterpreterSignal::MapTransfer {
            target: TRANSFER_TARGET_HERO,
            map_id: 3,
            x: 14,
            y: 54,
            flags: 32,
            direction: None,
        })
    );
    assert!(vars.screen_transition.is_running());
    assert!(vars.screen_transition.holds_events(&vars.transition));
    assert!(interpreter.is_running());
    // The first run holds the event; the second does not.
    vars.screen_transition.tick();
    assert_eq!(interpreter.resume(&NONE, &mut vars), None);
    vars.screen_transition.tick();
    vars.screen_transition.tick();
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("after"));
}

#[test]
fn transfers_set_the_facing_and_wait_for_a_drawing_transition() {
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 2_000_000, 8);
    vars.transition.frames = 2;
    let commands = [
        // Mode 1, facing up from V0.
        command(130, &[-1, 1, 2, 4, 16, 2_000_000]),
        // Facing 5 and 0 keep it.
        command(130, &[-1, 1, 2, 4, 0, 5]),
        command(130, &[-1, 1, 2, 4, 0, 0]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    let direction = |signal: Option<InterpreterSignal>| match signal {
        Some(InterpreterSignal::MapTransfer { direction, .. }) => Some(direction),
        _ => None,
    };
    assert_eq!(
        direction(interpreter.resume(&NONE, &mut vars)),
        Some(Some(8))
    );
    assert!(vars.screen_transition.is_running());
    assert!(!vars.screen_transition.holds_events(&vars.transition));
    // The next hero transfer waits for the transition to end.
    assert_eq!(interpreter.resume(&NONE, &mut vars), None);
    vars.screen_transition.tick();
    assert_eq!(interpreter.resume(&NONE, &mut vars), None);
    vars.screen_transition.tick();
    assert!(!vars.screen_transition.is_running());
    assert_eq!(direction(interpreter.resume(&NONE, &mut vars)), Some(None));
    assert_eq!(direction(interpreter.resume(&NONE, &mut vars)), Some(None));
    assert!(!vars.screen_transition.is_running(), "mode 0: none");
}

#[test]
fn skips_malformed_transfers() {
    let short = command(130, &[-1, 7, 27]);
    let negative_map = command(130, &[-1, 7, 27, -5, 0]);
    let (mut interpreter, mut vars) = run(&[short, negative_map, command(130, &[-1, 1, 2, 4])]);
    assert_eq!(
        interpreter.resume(&NONE, &mut vars),
        Some(InterpreterSignal::MapTransfer {
            target: -1,
            map_id: 4,
            x: 2,
            y: 4,
            flags: 0,
            direction: None,
        })
    );
    assert_eq!(interpreter.take_unsupported().len(), 2);
    let done = interpreter.resume(&NONE, &mut vars);
    assert_eq!(done, Some(InterpreterSignal::Completed));
}

#[test]
fn transfers_resolve_their_place_in_half_tiles() {
    // x, y and the map are resolved; flags bit 0
    // keeps half tiles, else they are doubled; map -1 is this map.
    let mut world = EventWorld::default();
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.map_info.map_id = 5;
    world.variables.set_int(SCOPE, 2_000_000, 8);
    world.variables.set_int(SCOPE, 2_000_001, -2);
    world.variables.set_int(SCOPE, 2_000_002, -1000);
    let place = |signal: Option<InterpreterSignal>| match signal {
        Some(InterpreterSignal::MapTransfer {
            target,
            map_id,
            x,
            y,
            ..
        }) => Some((target, map_id, x, y)),
        _ => None,
    };
    let commands = [
        command(130, &[-1, 2_000_000, 3, -1, 0]),
        command(130, &[-1, 7, 2_000_000, 2, 1]),
        // -10001: `SysDataBase` type 7 row 1, its map from `V[0]`,
        // its tiles doubled whatever bit 0 says.
        command(130, &[-10001, 1, 0, 0, 1]),
        // A target resolved to -2 is the hero on this map.
        command(130, &[2_000_001, 1, 1, 9, 0]),
        // One resolved to -1000 or less is no one: nothing happens.
        command(130, &[2_000_002, 1, 1, 9, 0]),
        command(130, &[-2, 4, 4, 9, 0]),
        command(130, &[-1, 1, 1, 9, 0]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    let mut resume = || place(interpreter.resume(&NONE, &mut world));
    assert_eq!(resume(), Some((-1, 5, 16, 6)));
    assert_eq!(resume(), Some((-1, 2, 7, 8)), "half tiles");
    assert_eq!(resume(), Some((-1, 8, 6, 18)), "row 1 of type 7");
    assert_eq!(resume(), Some((-1, 5, 2, 2)), "resolved -2");
    // The -1000 target runs on to the next: the running map event, which
    // the host is not asked to move.
    assert_eq!(resume(), Some((-1, 9, 2, 2)));
    assert!(interpreter.take_unsupported().is_empty());
    // A row the list does not have skips the command.
    let mut world = EventWorld::default();
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    let (mut interpreter, _) = run(&[command(130, &[-10001, 7, 0, 0, 0])]);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

/// Runs `commands` as map event 7 and gives the transfers it asked for.
fn event_transfers(
    commands: &[EventCommand],
    scope: EventScope,
) -> (Vec<EventTransferRequest>, Option<InterpreterSignal>, usize) {
    let mut world = EventWorld::default();
    world.variables.set_int(scope, 2_000_000, 13);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(scope, commands);
    let signal = interpreter.resume(&NONE, &mut world);
    let skipped = interpreter.take_unsupported().len();
    (world.event_transfers, signal, skipped)
}

#[test]
fn transfers_of_a_map_event_become_requests_and_do_not_wait() {
    // The v2.0 game's `130 [10, 13, 20, 0, 1]`: flags bit 0 keeps half
    // tiles. The map argument (0 here) is ignored, no transition starts,
    // and the next command runs in the same frame.
    let (requests, signal, _) = event_transfers(
        &[command(130, &[10, 13, 20, 0, 1]), message("after")],
        SCOPE,
    );
    assert_eq!(
        requests,
        [EventTransferRequest {
            event_id: 10,
            x: 13,
            y: 20
        }]
    );
    assert_eq!(signal, shown("after"));
}

#[test]
fn whole_tile_transfers_of_a_map_event_are_doubled() {
    let (requests, _, _) = event_transfers(&[command(130, &[10, 2_000_000, 4, 99, 0])], SCOPE);
    assert_eq!(
        requests,
        [EventTransferRequest {
            event_id: 10,
            x: 26,
            y: 8
        }]
    );
}

#[test]
fn transfers_of_a_follower_become_requests_and_do_not_wait() {
    // Targets `-3..=-7` are the party followers: the map argument is ignored and the hero
    // does not move. Whole tiles are doubled.
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            command(130, &[-4, 6, 8, 99, 0]),
            command(130, &[-7, 3, 5, -1, 1]),
            command(130, &[-8, 3, 5, -1, 1]),
            message("after"),
        ],
    );
    let signal = interpreter.resume(&NONE, &mut world);
    assert_eq!(signal, shown("after"));
    assert_eq!(
        world.follower_transfers,
        [
            FollowerTransferRequest {
                follower: 1,
                x: 12,
                y: 16
            },
            FollowerTransferRequest {
                follower: 4,
                x: 3,
                y: 5
            }
        ]
    );
    assert!(world.event_transfers.is_empty());
}

#[test]
fn a_transfer_of_minus_two_moves_the_running_event() {
    let (requests, _, _) = event_transfers(&[command(130, &[-2, 3, 5, -1, 1])], SCOPE);
    assert_eq!(
        requests,
        [EventTransferRequest {
            event_id: SCOPE.event_id,
            x: 3,
            y: 5
        }]
    );
    // A common event has no map event to move: nothing is asked.
    let common = EventScope {
        map_id: 1,
        event_id: NO_MAP_EVENT,
    };
    let (requests, signal, skipped) = event_transfers(&[command(130, &[-2, 3, 5, -1, 1])], common);
    assert!(requests.is_empty());
    assert_eq!(signal, Some(InterpreterSignal::Completed));
    assert_eq!(skipped, 0);
}

#[test]
fn a_map_event_transfer_to_a_negative_id_is_dropped() {
    // -5 is no map event ID: the command is done, nothing moves.
    let (requests, signal, skipped) = event_transfers(&[command(130, &[-5, 3, 5, 0, 1])], SCOPE);
    assert!(requests.is_empty());
    assert_eq!(signal, Some(InterpreterSignal::Completed));
    assert_eq!(skipped, 0);
}

#[test]
fn the_click_move_splits_the_next_cell_from_a_route_string() {
    // Woditor 3.733 sample, common event 40 lines 312..317: C[8] and
    // C[9] copy C[5], then keep what is before and after the ",", and
    // the numeric copies read "19/" and "19/END" as 19.
    let cut = |dest, mode| EventCommand {
        str_args: vec![WolfString::new(",")],
        ..command(122, &[dest, mode, 0])
    };
    let body = vec![
        command(122, &[1_600_008, 1, 1_600_005]),
        cut(1_600_008, 2560),
        command(122, &[1_600_009, 1, 1_600_005]),
        cut(1_600_009, 2816),
        command(121, &[1_600_054, 1_600_008, 0, 0]),
        command(121, &[1_600_055, 1_600_009, 0, 0]),
    ];
    for (route, cell) in [("14,19/", (14, 19)), ("14,19/END", (14, 19))] {
        let mut world = world_with(vec![test_common_event(
            40,
            "move",
            0,
            0,
            None,
            body.clone(),
        )]);
        world.common_selves.get_mut(40).set_string(5, route);
        let world = run_to_end(&[command(210, &[500_040, 0])], world);
        let cself = world.common_selves.get(40).unwrap();
        assert_eq!(
            (cself.int(54), cself.int(55)),
            cell,
            "{route:?}: {:?} / {:?}",
            cself.string(8),
            cself.string(9)
        );
    }
}

#[test]
fn start_replaces_the_running_event() {
    let (mut interpreter, mut vars) = run(&[message("one")]);
    interpreter.resume(&NONE, &mut vars);
    let other = EventScope {
        event_id: 2,
        ..SCOPE
    };
    interpreter.start(other, &[message("two")]);
    assert_eq!(
        (interpreter.event_id(), interpreter.message()),
        (Some(2), None)
    );
    assert_eq!(interpreter.resume(&NONE, &mut vars), shown("two"));
}

#[test]
fn party_commands_set_the_sprites() {
    // CE 80 "Update Party Sprites": erase all (line 12), then insert
    // each member's sprite `C[9]` at `C[10]` (line 30); here `S[0]` at
    // `V[0]`.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 1);
    world
        .variables
        .set_string(3_000_000, "CharaChip/Special_Wolfarl.png");
    world.party.insert(1, "CharaChip/Old.png");
    let literal = EventCommand {
        str_args: vec![WolfString::new("CharaChip/Follower.png")],
        ..command(270, &[1, 2])
    };
    let commands = [
        command(270, &[20]),
        command(270, &[0x101, 2_000_000, 3_000_000]),
        literal,
        // CE 39: warp the followers to the leader.
        command(270, &[36]),
        // "Save Party Members" (party operation 7) keeps the slots.
        command(270, &[0x74]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    // Game.exe returns 1: all of them run in one turn.
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.party.leader(), "CharaChip/Special_Wolfarl.png");
    assert_eq!(world.party.sprite(1), "CharaChip/Follower.png");
    assert_eq!(world.party.sprite(2), "");
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn party_operation_2_asks_the_hero_to_warp_the_followers() {
    // CE 39: "Warp All Followers to Leader", header `0x24`.
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(270, &[0x24])]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported(), []);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    assert_eq!(
        changes,
        [(RouteTarget::Hero, CharacterChange::WarpFollowers)]
    );
}

#[test]
fn party_operations_3_4_9_and_10_ask_the_hero_to_switch_synchro_and_following() {
    // Game.exe: headers `0x34` / `0x44` set the synchro flag,
    // `0x94` / `0xa4` the following flag.
    let mut world = EventWorld::default();
    let commands = [0x34, 0x44, 0x94, 0xa4].map(|header| command(270, &[header]));
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported(), []);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    assert_eq!(
        changes,
        [
            (RouteTarget::Hero, CharacterChange::PartySynchro(true)),
            (RouteTarget::Hero, CharacterChange::PartySynchro(false)),
            (RouteTarget::Hero, CharacterChange::PartyFollowing(true)),
            (RouteTarget::Hero, CharacterChange::PartyFollowing(false)),
        ]
    );
}

#[test]
fn party_remove_replace_and_remove_by_sprite() {
    // The v2 game: 0 empties the slot at the position, 2 sets it without moving the others (`[2,
    // 1]` swaps the hero's sheet all over the game), 3 empties every slot holding the sprite; the
    // follower operations 3..=6, 9 and 10 change nothing here.
    let mut world = EventWorld::default();
    for (position, file) in [(1, "C.png"), (1, "B.png"), (1, "A.png")] {
        world.party.insert(position, file);
    }
    let sprite = |n: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(270, &[n, 1])
    };
    let commands = [
        sprite(2, "Run.png"),
        command(270, &[0, 2]),
        EventCommand {
            str_args: vec![WolfString::new("C.png")],
            ..command(270, &[3])
        },
        command(270, &[0x54]),
        command(270, &[0x64]),
        command(270, &[0x34]),
        command(270, &[0x44]),
        command(270, &[0x94]),
        command(270, &[0xA4]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported(), []);
    let slots: Vec<&str> = (0..6).map(|i| world.party.sprite(i)).collect();
    assert_eq!(slots, ["Run.png", "", "", "", "", ""]);
    // A position outside 1..=6 is passed over.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(270, &[0, 7])]);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn transition_commands_keep_the_settings_and_run_on() {
    // Sample Game CE 48 line 162: no image, 10 frames, "(Wait)". Game.exe stores them and goes on.
    let commands = [command(160, &[-1, 0x0001_000A]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    let expected = Transition {
        image: None,
        frames: 10,
        wait: true,
    };
    assert_eq!(world.transition, expected);
    // A third argument gives the frames from a variable; the kind is
    // read as written; -2 keeps the settings.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 25);
    let world = run_to_end(&[command(160, &[4, 7, 2_000_000])], world);
    assert_eq!(
        world.transition,
        Transition {
            image: Some(4),
            frames: 25,
            wait: false
        }
    );
    let world = run_to_end(&[command(160, &[-2, 0x0001_0003])], world);
    assert_eq!(world.transition.frames, 25);
    // One argument is not a form Game.exe writes.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(160, &[-1])]);
    interpreter.resume(&NONE, &mut EventWorld::default());
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn move_routes_name_their_character_and_run_on() {
    // Sample Game CE 48 line 163: the hero's move speed set to 3, Skip.
    let speed = move_route(-2, 0x02, &[(29, &[3])]);
    let commands = [
        speed.clone(),
        move_route(-1, 0x02, &[(26, &[])]),
        move_route(5, 0x01, &[]),
        // A follower and no character: nothing.
        move_route(-3, 0x02, &[]),
        move_route(-8, 0x02, &[]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    let mut world = EventWorld::default();
    // Game.exe returns 1: all of them run in one turn.
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    let targets: Vec<_> = world.move_routes.iter().map(|m| m.target).collect();
    assert_eq!(
        targets,
        [
            RouteTarget::Hero,
            RouteTarget::Event(7),
            RouteTarget::Event(5),
            RouteTarget::Follower(0),
        ]
    );
    assert_eq!(Some(&world.move_routes[0].route), speed.route.as_ref());
    // "This event" in a triggered common event names no map event.
    let mut interpreter = EventInterpreter::new();
    let trigger = EventScope {
        map_id: 1,
        event_id: NO_MAP_EVENT,
    };
    interpreter.start(trigger, &[move_route(-1, 0x02, &[])]);
    let mut world = EventWorld::default();
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.move_routes, []);
    // A 201 without its route is skipped.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(201, &[-2])]);
    interpreter.resume(&NONE, &mut EventWorld::default());
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn move_routes_with_wait_hold_the_event_until_they_end() {
    // The route is given and the next command's check holds the event.
    let commands = [move_route(3, 0x04, &[(19, &[])]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(world.move_routes.len(), 1);
    assert_eq!(interpreter.resume(&NONE, &mut world), None, "not applied");
    // The runner applied it and the route runs.
    world.move_routes.clear();
    world.routes_running = vec![RouteTarget::Event(3)];
    assert_eq!(interpreter.resume(&NONE, &mut world), None, "running");
    world.routes_running = vec![RouteTarget::Hero];
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    // Without the flag the event goes on in the same turn.
    let commands = [move_route(3, 0x02, &[(19, &[])]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
}

#[test]
fn wait_for_move_routes_holds_the_event_until_none_runs() {
    // TitleMap event 0 lines 62-63: a hero route, then 202.
    let commands = [
        move_route(-2, 0x02, &[(22, &[]), (21, &[0, 0])]),
        command(202, &[]),
        message("after"),
    ];
    let (mut interpreter, mut world) = run(&commands);
    // 201 and 202 run in one turn; 202's flag holds the event at the
    // next command's check.
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(world.move_routes.len(), 1, "201 ran");
    assert_eq!(interpreter.resume(&NONE, &mut world), None, "not applied");
    // Applied: any character's forced route holds it, not only the
    // one given by this event.
    world.move_routes.clear();
    world.routes_running = vec![RouteTarget::Hero];
    assert_eq!(interpreter.resume(&NONE, &mut world), None, "running");
    world.routes_running = vec![RouteTarget::Event(9)];
    assert_eq!(interpreter.resume(&NONE, &mut world), None, "another one");
    world.routes_running.clear();
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    // With no route at all the event goes on in the same turn.
    let (mut interpreter, mut world) = run(&[command(202, &[]), message("after")]);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn pictures_show_move_and_erase() {
    use wolf_core::picture::{Anchor, PictureSource};
    // CE 63 "Message Window": a window from string variable C9 at
    // (C32, C33), centered, sized C38 x C39, over 5 ticks.
    let window = picture(
        &[
            4160, 1_600_020, 5, 1_600_038, 1_600_039, 1, 255, 1_600_032, 1_600_033, 100, 0,
            1_600_009,
        ],
        "",
    );
    let set = |n: i32, v: i32| command(121, &[1_600_000 + n, v, 0, 0]);
    let file = EventCommand {
        str_args: vec![WolfString::new("SystemFile/WindowBase.png")],
        ..command(122, &[1_600_009, 0])
    };
    let body = vec![
        set(20, 7),
        set(38, 200),
        set(39, 60),
        set(32, 160),
        set(33, 120),
        file,
        window,
    ];
    let events = vec![test_common_event(63, "window", 0, 0, None, body)];
    let world = run_to_end(&[command(210, &[500_063, 0])], world_with(events));
    let shown = world.pictures.get(7).expect("picture 7");
    assert_eq!(
        shown.source,
        PictureSource::Window {
            file: "SystemFile/WindowBase.png".to_owned(),
            width: 200,
            height: 60
        }
    );
    assert_eq!(
        (shown.anchor, shown.target().x, shown.target().y),
        (Anchor::Center, 160, 120)
    );
    assert_eq!(shown.look.opacity, 0, "fades in over 5 ticks");

    // Move: "same" for everything but the position, over 5 ticks, then
    // erase pictures 7..=8 at once.
    let mut world = world;
    world.pictures.apply(wolf_core::picture::PictureCommand {
        ids: (8, 8),
        delay: 0,
        action: wolf_core::picture::PictureAction::Erase { duration: 0 },
    });
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[picture(
            &[
                4_198_145, 7, 5, 0, 0, SAME, SAME, 10, 20, SAME, SAME, 0, 16_777_216, 0,
            ],
            "",
        )],
    );
    interpreter.resume(&NONE, &mut world);
    let moved = world.pictures.get(7).unwrap();
    assert_eq!((moved.target().x, moved.target().y), (10, 20));
    assert_eq!(moved.anchor, Anchor::Center, "moves keep the anchor");
    assert!(moved.is_moving());
    for _ in 0..5 {
        world.pictures.tick();
    }
    assert_eq!(world.pictures.get(7).unwrap().look.x, 10);
    let world = run_to_end(&[command(150, &[16_777_218, 7, 0, 0, 0, 8])], world);
    assert!(world.pictures.is_empty());
}

#[test]
fn screen_shake_commands_start_and_stop() {
    let mut world = EventWorld::default();
    // SampleMapA event 14 line 16: strength 4, speed 4, mode 0
    // (vertical), 30 frames.
    assert_eq!(skipped_running(&mut world, &[command(280, &[68, 30])]), []);
    world.screen_shake.tick();
    world.screen_shake.tick();
    assert_eq!(world.screen_shake.offset(16), (0, 25));
    // Mode 1 shakes horizontally beside it; its frames are a reference.
    world.variables.set_int(SCOPE, 2_000_003, 30);
    let horizontal = command(280, &[0x144, 2_000_003]);
    assert_eq!(skipped_running(&mut world, &[horizontal]), []);
    world.screen_shake.tick();
    assert_eq!(world.screen_shake.offset(16), (12, 12));
    // Mode 2 stops both: each settles back to 0. Mode 3 does nothing.
    let stop = command(280, &[0x200]);
    assert_eq!(
        skipped_running(&mut world, &[stop, command(280, &[0x344, 30])]),
        [(280, 1)]
    );
    for _ in 0..3 {
        world.screen_shake.tick();
    }
    assert!(world.screen_shake.is_still());
}

#[test]
fn character_graphic_expands_its_name_and_other_types_are_accepted() {
    // The UTF-8 3.x game's map 8 event 8: `[801, 0, -2, 0, 0, 0, 0]`, type 50 with
    // the sheet in `str_args`.
    let mut world = EventWorld::default();
    world.variables.globals.insert(5, 3);
    let graphic = |name: &str, target| EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(290, &[801, 0, target, 0, 0, 0, 0])
    };
    let commands = [
        graphic("CharaChip/Mask.png", -2),
        graphic("CharaChip/Npc\\v[5].png", 4),
        graphic("", -1),
        // Types 6, 17, 49 and 53: accepted, nothing changes. Type 51 with slot 0 and no sheet
        // is the base sheet emptied, like type 50 (see the overlay layer test below).
        command(290, &[0x61, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x111, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x311, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x331, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x351, 0, -2, 0, 0, 0, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    let no_op = |_| (RouteTarget::Hero, CharacterChange::NoOp);
    let mut expected = vec![
        (
            RouteTarget::Hero,
            CharacterChange::Graphic("CharaChip/Mask.png".to_owned()),
        ),
        (
            RouteTarget::Event(4),
            CharacterChange::Graphic("CharaChip/Npc3.png".to_owned()),
        ),
        (
            RouteTarget::Event(SCOPE.event_id),
            CharacterChange::Graphic(String::new()),
        ),
    ];
    expected.extend((0..3).map(no_op));
    expected.push((RouteTarget::Hero, CharacterChange::Graphic(String::new())));
    expected.push(no_op(0));
    assert_eq!(changes, expected);
}

#[test]
fn character_sheet_layer_picks_the_base_sheet_an_overlay_or_a_clear_by_slot_and_name() {
    // Type 51 (`0x331`): `str_args[0]` is the sheet and `p1` the layer slot.
    let mut world = EventWorld::default();
    world.variables.globals.insert(5, 2);
    let layer = |name: &str, slot, target| EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(290, &[0x331, 0, target, 0, slot, 0, 0])
    };
    let commands = [
        layer("CharaChip/Hat.png", 1, -2),
        layer("CharaChip/Cape\\v[5].png", -1, 4),
        layer("", 1, -2),
        layer("CharaChip/Body.png", 0, -2),
        layer("<CLEAR>", 3, -2),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    assert_eq!(
        changes,
        [
            (
                RouteTarget::Hero,
                CharacterChange::OverlayLayer {
                    slot: 1,
                    path: "CharaChip/Hat.png".to_owned(),
                },
            ),
            (
                RouteTarget::Event(4),
                CharacterChange::OverlayLayer {
                    slot: -1,
                    path: "CharaChip/Cape2.png".to_owned(),
                },
            ),
            // An empty name takes that layer off.
            (
                RouteTarget::Hero,
                CharacterChange::OverlayLayer {
                    slot: 1,
                    path: String::new(),
                },
            ),
            // Layer 0 is the base sheet itself.
            (
                RouteTarget::Hero,
                CharacterChange::Graphic("CharaChip/Body.png".to_owned()),
            ),
            (RouteTarget::Hero, CharacterChange::ClearOverlays),
        ]
    );
}

#[test]
fn attach_picture_resolves_the_picture_and_reads_layer_and_flag_as_they_are() {
    use wolf_core::picture::AttachLayer;
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_005, 7);
    world.variables.set_int(SCOPE, 2_000_006, 1);
    world.variables.set_int(SCOPE, 2_000_007, 0);
    let commands = [
        // Header 0x341: target 1 (character), type 52. The picture is a reference (7); the
        // flag is read as it is, so a reference to a variable holding 0 still sets it.
        command(290, &[0x341, 0, -2, 0, 2_000_005, 1, 2_000_007]),
        // A layer that is a reference to a variable holding 1 is not a layer: nothing changes.
        command(290, &[0x341, 0, -2, 0, 2_000_005, 2_000_006, 0]),
        // This event, under the characters, scaled with the map zoom.
        command(290, &[0x341, 0, -1, 0, 8, -1, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let attachments = world.pictures.attachments();
    let seven = attachments.get(7).copied().expect("picture 7 attached");
    assert_eq!(seven.owner, RouteTarget::Hero);
    assert_eq!(seven.layer, AttachLayer::InFrontOfCharacter);
    assert!(seven.no_map_zoom);
    let eight = attachments.get(8).copied().expect("picture 8 attached");
    assert_eq!(eight.owner, RouteTarget::Event(SCOPE.event_id));
    assert_eq!(eight.layer, AttachLayer::UnderCharacters);
    assert!(!eight.no_map_zoom);
    assert!(world.character_changes.is_empty(), "no setting changes");
    // `-99` takes one picture off its character, `-100` all of them.
    let detach = [
        command(290, &[0x341, 0, -2, 0, 7, -99, 0]),
        command(290, &[0x341, 0, -1, 0, 0, -100, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &detach), []);
    assert!(world.pictures.attachments().is_empty());
}

#[test]
fn character_changes_read_their_arguments_as_game_exe_does() {
    use CharacterChange::{Facing, MoveFrequency, MoveSpeed, Option, PixelMove, WalkingPose};
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_017, -3);
    world.variables.set_int(SCOPE, 2_000_018, 7);
    let commands = [
        // CE 39 line 130: pixel movement by references.
        command(290, &[113, 0, -2, 0, 2_000_017, 2_000_018, 0]),
        // CE 39 line 160: the walking pose, on the hero and a follower.
        command(290, &[129, 0, -2, 0, 1, 0, 0]),
        command(290, &[129, 0, -3, 0, 1, 0, 0]),
        // Facing left; 5 and 10 change nothing.
        command(290, &[145, 0, 4, 0, 4, 0, 0]),
        command(290, &[145, 0, 4, 0, 5, 0, 0]),
        command(290, &[145, 0, 4, 0, 10, 0, 0]),
        // CE 39 line 140: fixed direction. Types 8 and 10..=14 take
        // int_args[4] as it is, clamped: V[17] reads 1, -4 reads 0.
        command(290, &[193, 0, -2, 0, 1, 0, 0]),
        command(290, &[209, 0, -1, 0, 2_000_017, 0, 0]),
        command(290, &[161, 0, -1, 0, -4, 0, 0]),
        // Speed and frequency resolve, clamped to 0..=6.
        command(290, &[241, 0, -2, 0, 2_000_018, 0, 0]),
        command(290, &[257, 0, -2, 0, 2_000_017, 0, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let this = RouteTarget::Event(SCOPE.event_id);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    assert_eq!(
        changes,
        [
            (RouteTarget::Hero, PixelMove { x: -3, y: 7 }),
            (RouteTarget::Hero, WalkingPose(true)),
            (RouteTarget::Follower(0), WalkingPose(true)),
            (RouteTarget::Event(4), Facing(Direction::Left)),
            (
                RouteTarget::Hero,
                Option {
                    option: page_options::FIXED_DIRECTION,
                    on: true
                }
            ),
            (
                this,
                Option {
                    option: page_options::PASS_THROUGH,
                    on: true
                }
            ),
            (
                this,
                Option {
                    option: page_options::IDLE_ANIMATION,
                    on: false
                }
            ),
            (RouteTarget::Hero, MoveSpeed(6)),
            (RouteTarget::Hero, MoveFrequency(0)),
        ]
    );
}

#[test]
fn command_241_asks_for_the_tileset() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_004, 3);
    assert_eq!(skipped_running(&mut world, &[command(241, &[1])]), []);
    assert_eq!(world.tileset_request, Some(1));
    let commands = [command(241, &[2_000_004])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(world.tileset_request, Some(3));
    // A negative ID names no tileset: skipped, nothing requested.
    world.tileset_request = None;
    let commands = [command(241, &[-1])];
    assert_eq!(skipped_running(&mut world, &commands), [(241, 0)]);
    assert_eq!(world.tileset_request, None);
}

#[test]
fn character_effect_commands_name_their_characters() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_004, 12);
    let commands = [
        // SampleMapA event 14 lines 4 and 7, on the event itself.
        command(290, &[1, 40, -1, 0, 100, 100, 100]),
        command(290, &[17, 1, -1, 0, 2, 0, 100]),
        // The hero, frames from V[4]; map event 7.
        command(290, &[1, 2_000_004, -2, 0, -150, 0, 50]),
        command(290, &[17, 0, 7, 0, 0, 3, 2]),
        // Below -7 names nobody: nothing happens.
        command(290, &[1, 5, -8, 0, 0, 0, 0]),
        // The followers are characters like the others (`v3.691`).
        command(290, &[1, 5, -3, 0, 0, 0, 0]),
        // The UTF-8 3.x game map 151 event 4: Blink A (type 2) and Blink B (type 3,
        // interval 0 = off) on the hero; the colour from V[4] too.
        command(290, &[33, 5, -2, 0, -40, -40, -35]),
        command(290, &[49, 0, -2, 0, -30, -30, 2_000_004]),
        // Type 4, the opacity offset: frames 5, offset 4 (Game.exe keeps it unclamped).
        command(290, &[65, 5, -2, 0, 4, 4, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let this = RouteTarget::Event(SCOPE.event_id);
    assert_eq!(
        world.character_effects,
        [
            CharacterEffectRequest {
                target: this,
                effect: CharacterEffect::Flash {
                    color: [100; 3],
                    frames: 40,
                },
            },
            CharacterEffectRequest {
                target: this,
                effect: CharacterEffect::Shake {
                    x: 2,
                    y: 0,
                    times: 100,
                    half_period: 1,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Hero,
                effect: CharacterEffect::Flash {
                    color: [-150, 0, 50],
                    frames: 12,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Event(7),
                effect: CharacterEffect::Shake {
                    x: 0,
                    y: 3,
                    times: 2,
                    half_period: 0,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Follower(0),
                effect: CharacterEffect::Flash {
                    color: [0; 3],
                    frames: 5,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Hero,
                effect: CharacterEffect::Blink {
                    color: [-40, -40, -35],
                    interval: 5,
                    auto_flash: false,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Hero,
                effect: CharacterEffect::Blink {
                    color: [-30, -30, 12],
                    interval: 0,
                    auto_flash: true,
                },
            },
            CharacterEffectRequest {
                target: RouteTarget::Hero,
                effect: CharacterEffect::Opacity {
                    offset: 4,
                    frames: 5,
                },
            },
        ]
    );
}

#[test]
fn erase_event_targets_and_frames() {
    // `173 [V0, V1]`: the target and frames resolve; negative frames
    // count as 0; the turn ends after an erase of another event.
    let mut world = EventWorld::default();
    world.variables.globals.insert(0, 12);
    world.variables.globals.insert(1, -5);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            command(OPCODE_ERASE_EVENT, &[2_000_000, 2_000_001]),
            command(OPCODE_ERASE_EVENT, &[2_000_001, 4]),
            command(OPCODE_ERASE_EVENT, &[-1, 30]),
            add(0, 1),
        ],
    );
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(
        world.erase_requests,
        [EraseRequest {
            event_id: 12,
            frames: 0,
            map_id: None
        }]
    );
    // A negative resolved target names no event.
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(world.erase_requests.len(), 1);
    // -1 is the running event, which ends there.
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(
        world.erase_requests[1],
        EraseRequest {
            event_id: SCOPE.event_id,
            frames: 30,
            map_id: Some(SCOPE.map_id)
        }
    );
    assert_eq!(v(&world, 0), 12, "ended before the 121");
}

#[test]
fn party_push_to_front_packs_the_members() {
    let world = EventWorld {
        party: Party::from_sprites(["", "A.png", "", "B.png", "", "C.png"].map(str::to_owned)),
        ..EventWorld::default()
    };
    let world = run_to_end(&[command(270, &[4])], world);
    let slots: Vec<&str> = (0..6).map(|i| world.party.sprite(i)).collect();
    assert_eq!(slots, ["A.png", "B.png", "C.png", "", "", ""]);
}

#[test]
fn scroll_screen_adds_tiles_or_pixels() {
    // The v2 game `[384, 0, -2]`: speed 8 (instant), "(Wait)", 2 tiles up.
    let mut world = EventWorld::default();
    world.variables.system.insert(118, 32);
    let world = run_to_end(
        &[
            command(OPCODE_SCROLL_SCREEN, &[0x180, 1, -2]),
            // Pixels (header bit 9), instant.
            command(OPCODE_SCROLL_SCREEN, &[0x280, 5, -3]),
        ],
        world,
    );
    assert_eq!(world.screen_scroll.offset(), (37, -67));
    assert!(!world.screen_scroll.is_moving());
}

#[test]
fn scroll_screen_with_wait_holds_the_event_until_it_stops() {
    // Speed 1 is a pixel a frame; 3 pixels take 3 frames.
    let commands = [
        command(OPCODE_SCROLL_SCREEN, &[0x310, 0, 3]),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert!(world.screen_scroll.is_moving());
    for _ in 0..2 {
        world.screen_scroll.tick();
        assert_eq!(interpreter.resume(&NONE, &mut world), None, "still moving");
    }
    assert_eq!(v(&world, 0), 0);
    world.screen_scroll.tick();
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!((v(&world, 0), world.screen_scroll.offset()), (1, (0, 3)));

    // Without the wait flag the event runs on while the screen moves.
    let commands = [
        command(OPCODE_SCROLL_SCREEN, &[0x210, 0, 3]),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let world = run_to_end(&commands, EventWorld::default());
    assert_eq!(v(&world, 0), 1);
    assert!(world.screen_scroll.is_moving());
}

#[test]
fn scroll_screen_locks_unlocks_and_returns_to_the_hero() {
    let mut world = EventWorld::default();
    let commands = [
        command(OPCODE_SCROLL_SCREEN, &[0x282, 0, 0]),
        command(OPCODE_SCROLL_SCREEN, &[0x280, 0, 8]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    assert!(world.screen_scroll.is_locked());
    assert_eq!(world.screen_scroll.offset(), (0, 8));
    let unlock = [command(OPCODE_SCROLL_SCREEN, &[3, 0, 0])];
    let world = run_to_end(&unlock, world);
    assert!(!world.screen_scroll.is_locked());
    assert_eq!(
        world.screen_scroll.offset(),
        (0, 8),
        "unlock keeps the shift"
    );
    let back = [command(OPCODE_SCROLL_SCREEN, &[0x181, 0, -3])];
    let world = run_to_end(&back, world);
    assert_eq!(world.screen_scroll.offset(), (0, 0));
}

#[test]
fn scroll_screen_skips_the_modes_it_does_not_know() {
    let mut world = EventWorld::default();
    let commands = [command(OPCODE_SCROLL_SCREEN, &[4, 0, 0])];
    assert_eq!(skipped_running(&mut world, &commands), [(281, 0)]);
}

#[test]
fn overwrite_map_chips_queues_the_rectangle_for_the_host() {
    // The v2 game `[2, 14, 4, 1, 3, 0]` (erase) and `[2, 14, 4, 1, 1, 77]`:
    // the layer counts from 1, a literal chip converts.
    let overwrite = |layer, x, y, w, h, tile| ChipOverwrite {
        layer,
        x,
        y,
        width: w,
        height: h,
        tile,
    };
    let commands = [
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 14, 4, 1, 3, 0]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[2, 14, 4, 1, 1, 77]),
        // The place and size by reference (V[1] = 5, V[2] = 2), and the
        // internal slot 17 from a variable (V[0]): base tile 1.
        command(
            OPCODE_OVERWRITE_MAP_CHIPS,
            &[3, 2_000_001, 0, 2_000_002, 1, 2_000_000],
        ),
        // Layers 0 and 4 do not exist; an empty rectangle fills nothing.
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[0, 1, 1, 1, 1, 0]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[4, 1, 1, 1, 1, 0]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 1, 1, 0, 1, 0]),
    ];
    let mut world = EventWorld::default();
    world.map_info.compat = wolf_core::CompatProfile::v224();
    world.variables.set_int(SCOPE, 2_000_000, 17);
    world.variables.set_int(SCOPE, 2_000_001, 5);
    world.variables.set_int(SCOPE, 2_000_002, 2);
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(
        world.map_chip_overwrites,
        [
            overwrite(1, 14, 4, 1, 3, 104_444),
            overwrite(1, 14, 4, 1, 1, 69),
            overwrite(2, 5, 0, 2, 1, 1),
        ]
    );
}

#[test]
fn v3_overwrite_map_chips_counts_32_autotile_slots() {
    // From v3.00 a literal chip 77 is slot 101 (base tile 69), -34 the
    // last autotile (slot 31), and a variable's slot 33 base tile 1.
    let overwrite = |x, tile| ChipOverwrite {
        layer: 0,
        x,
        y: 0,
        width: 1,
        height: 1,
        tile,
    };
    let commands = [
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 0, 0, 1, 1, 77]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 1, 0, 1, 1, -34]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 2, 0, 1, 1, 8]),
        command(OPCODE_OVERWRITE_MAP_CHIPS, &[1, 3, 0, 1, 1, 2_000_000]),
    ];
    let mut world = EventWorld::default();
    world.map_info.compat = wolf_core::CompatProfile::v300();
    world.variables.set_int(SCOPE, 2_000_000, 33);
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(
        world.map_chip_overwrites,
        [
            overwrite(0, 69),
            overwrite(1, 3_204_444),
            overwrite(2, 0),
            overwrite(3, 1),
        ]
    );
}

/// A 4 x 3, one-layer map of blank autotiles (slot 0, fully blocked) whose
/// tileset leaves base tile 0 (slot 32) open and tagged 5.
fn blank_map_with_open_tagged_base_tile() -> MapInfo {
    use std::sync::Arc;
    use wolf_core::map_info::MapGrid;
    use wolf_core::save::MapTileset;
    let mut passability = vec![0; 33];
    passability[0] = 0x0F;
    let mut tag_numbers = vec![0; 33];
    tag_numbers[32] = 5;
    MapInfo {
        size: (4, 3),
        grid: Arc::new(MapGrid {
            size: (4, 3),
            layers: 1,
            tiles: vec![104_444; 12],
            tags: vec![0; 12],
            layer_tags: vec![0; 12],
            passable: vec![false; 12],
            tag_numbers: Arc::from(tag_numbers),
            tileset: Some(MapTileset {
                chip: String::new(),
                autotile_chips: Vec::new(),
                passability,
            }),
            past_end_passes: false,
        }),
        ..info_map()
    }
}

#[test]
fn overwrite_map_chips_is_visible_to_command_124_in_the_same_tick() {
    let read = |i: i32, header: i32, x, y| command(124, &[2_000_000 + i, header, x, y]);
    // Source 2 (`0x2000`) with sub-mode 0 (terrain tag), 2 (tile-only
    // passability), 4 (top chip) and 5 (layer 0 chip).
    let (tag, open, top, chip) = (0x02000, 0x22000, 0x42000, 0x52000);
    let reads = |first: i32, x, y| {
        [
            read(first, chip, x, y),
            read(first + 1, top, x, y),
            read(first + 2, tag, x, y),
            read(first + 3, open, x, y),
        ]
    };
    let mut commands = Vec::new();
    // Before: the blank autotile reads slot 0 and blocks.
    commands.extend(reads(0, 1, 1));
    // Slot 32 (V[90], base tile 0 with v3.00+'s 32 autotile slots) over
    // the 2 x 1 rectangle at (1, 1), same tick.
    commands.push(command(
        OPCODE_OVERWRITE_MAP_CHIPS,
        &[1, 1, 1, 2, 1, 2_000_090],
    ));
    commands.extend(reads(4, 1, 1));
    commands.extend(reads(8, 2, 1));
    commands.extend(reads(12, 0, 1));
    let mut world = EventWorld {
        map_info: blank_map_with_open_tagged_base_tile(),
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_090, 32);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    let values: Vec<i32> = (0..16)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    assert_eq!(
        values,
        [
            // The passability read is 1 for a blocked tile.
            0, 0, 0, 1, // before: blank autotile, no tag, blocked
            32, 32, 5, 0, // (1, 1) after: base tile 0 = slot 32, tag 5, open
            32, 32, 5, 0, // (2, 1), the rectangle's second cell
            0, 0, 0, 1, // (0, 1), outside the rectangle
        ]
    );
    assert_eq!(
        world.map_chip_overwrites.len(),
        1,
        "still queued for the host"
    );
}

/// A 2 x 2 map of `layers` layers (`tiles` holds the raw IDs layer by layer) whose tileset
/// gives slot `n` the flags `passability[n]`, with `events` standing on it. The per-cell
/// whole-tile passability is `passable`.
fn quarter_map(
    layers: usize,
    tiles: Vec<u32>,
    passability: Vec<i32>,
    passable: Vec<bool>,
    events: Vec<wolf_core::map_info::CharacterInfo>,
) -> MapInfo {
    use std::sync::Arc;
    use wolf_core::map_info::MapGrid;
    use wolf_core::save::MapTileset;
    MapInfo {
        size: (2, 2),
        grid: Arc::new(MapGrid {
            size: (2, 2),
            layers,
            tiles,
            tags: vec![0; 4],
            layer_tags: vec![0; 4 * layers],
            passable,
            tag_numbers: Arc::from(vec![0; passability.len()]),
            tileset: Some(MapTileset {
                chip: String::new(),
                autotile_chips: Vec::new(),
                passability,
            }),
            past_end_passes: false,
        }),
        events,
        ..info_map()
    }
}

/// Reads command 124's map coordinate form (source 2, sub-mode `sub_mode`, with the half-tile
/// flag when `half`) at `(x, y)` on `map`.
fn read_passability(map: &MapInfo, sub_mode: i32, half: bool, x: i32, y: i32) -> i32 {
    let header = 0x2000 | (sub_mode << 16) | if half { 0x20 } else { 0 };
    read_info_on(map.clone(), &[command(124, &[2_000_000, header, x, y])], 1)
        .0
        .first()
        .copied()
        .unwrap_or(-99)
}

/// Passability flags with slot 32 (base tile 0) set to `flags`.
fn flags_for_base_tile(flags: i32) -> Vec<i32> {
    let mut passability = vec![0; 34];
    passability[32] = flags;
    passability
}

#[test]
fn half_tile_passability_reads_each_quarter_of_a_quarter_tile() {
    // Base tile 0 (slot 32) as a quarter tile (0x20) blocking one quarter at a time:
    // 0x08 upper left, 0x04 upper right, 0x02 lower left, 0x01 lower right.
    for (bit, blocked) in [
        (0x08, (0, 0)),
        (0x04, (1, 0)),
        (0x02, (0, 1)),
        (0x01, (1, 1)),
    ] {
        let map = quarter_map(
            1,
            vec![0; 4],
            flags_for_base_tile(0x20 | bit),
            vec![false; 4],
            Vec::new(),
        );
        for sub_mode in [2, 3] {
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                assert_eq!(
                    read_passability(&map, sub_mode, true, x, y),
                    i32::from((x, y) == blocked),
                    "sub-mode {sub_mode}, quarter bit {bit:#x}, half tile ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn half_tile_passability_reads_neighbouring_tiles_by_their_half_coordinates() {
    // Tile (1, 0) is the quarter tile; half tiles (2..=3, 0..=1) lie on it.
    let mut map = quarter_map(
        1,
        vec![104_444, 0, 104_444, 104_444],
        flags_for_base_tile(0x20 | 0x04),
        vec![true; 4],
        Vec::new(),
    );
    // Slot 0 (the blank autotile) is open here.
    map.grid = std::sync::Arc::new({
        let mut grid = (*map.grid).clone();
        let tileset = grid.tileset.as_mut().expect("tileset");
        tileset.passability[0] = 0;
        grid
    });
    assert_eq!(
        read_passability(&map, 2, true, 2, 0),
        0,
        "upper left of (1, 0)"
    );
    assert_eq!(
        read_passability(&map, 2, true, 3, 0),
        1,
        "upper right of (1, 0)"
    );
    assert_eq!(
        read_passability(&map, 2, true, 0, 0),
        0,
        "tile (0, 0) is open"
    );
}

#[test]
fn half_tile_passability_blocks_off_the_map_unless_the_axis_loops() {
    let mut map = quarter_map(
        1,
        vec![0; 4],
        flags_for_base_tile(0x20 | 0x08),
        vec![false; 4],
        Vec::new(),
    );
    for (x, y) in [(4, 0), (0, 4), (-1, 0), (0, -1)] {
        assert_eq!(
            read_passability(&map, 2, true, x, y),
            1,
            "half tile ({x}, {y})"
        );
    }
    // A map looping on x wraps half column 4 to 0, the blocked upper left quarter, and 5 to 1.
    map.map_loop = (true, false);
    assert_eq!(read_passability(&map, 2, true, 4, 0), 1);
    assert_eq!(read_passability(&map, 2, true, 5, 0), 0);
    assert_eq!(read_passability(&map, 2, true, 0, 4), 1, "y does not loop");
}

#[test]
fn half_tile_passability_looks_through_blank_and_match_below_layers() {
    // Layer 1 is the blank autotile (slot 0): skipped. Layer 0 blocks the upper left quarter.
    let mut passability = flags_for_base_tile(0x20 | 0x08);
    passability[33] = 0x200; // base tile 1: takes its passability from the layer below
    let blank = vec![100_000; 4];
    let skipped = quarter_map(
        2,
        [vec![0; 4], blank].concat(),
        passability.clone(),
        vec![false; 4],
        Vec::new(),
    );
    assert_eq!(read_passability(&skipped, 2, true, 0, 0), 1);
    assert_eq!(read_passability(&skipped, 2, true, 1, 0), 0);
    let below = quarter_map(
        2,
        [vec![0; 4], vec![1; 4]].concat(),
        passability,
        vec![false; 4],
        Vec::new(),
    );
    assert_eq!(read_passability(&below, 2, true, 0, 0), 1);
    assert_eq!(read_passability(&below, 2, true, 1, 1), 0);
}

#[test]
fn half_tile_event_collision_checks_the_half_tiles_at_the_events_feet() {
    use wolf_core::contact::HalfPoint;
    use wolf_core::map_info::{CharacterInfo, EventInfo};
    let event = |erased| CharacterInfo {
        position: HalfPoint { x: 1, y: 0 },
        solid: true,
        event: Some(EventInfo {
            id: 5,
            page: Some(0),
            trigger: 0,
            range: (0, 0),
            erased,
        }),
        ..CharacterInfo::default()
    };
    let map = |erased| {
        quarter_map(
            1,
            vec![0; 4],
            flags_for_base_tile(0x20 | 0x08),
            vec![true; 4],
            vec![event(erased)],
        )
    };
    let blocked = map(false);
    // The event's feet row is the half row below it: the lower right quarter of tile (0, 0).
    assert_eq!(read_passability(&blocked, 3, true, 1, 1), 1, "solid event");
    assert_eq!(
        read_passability(&blocked, 3, true, 1, 0),
        0,
        "same tile, other quarter"
    );
    assert_eq!(
        read_passability(&blocked, 2, true, 1, 1),
        0,
        "tiles alone ignore it"
    );
    assert_eq!(
        read_passability(&map(true), 3, true, 1, 1),
        0,
        "erased events do not block"
    );
}

#[test]
fn whole_tile_passability_is_unchanged_without_the_half_tile_flag() {
    // A quarter tile blocking one quarter: the whole-tile read follows the cell's
    // `passable` flag (computed from all four edges), not the quarter bits.
    let blocked = quarter_map(
        1,
        vec![0; 4],
        flags_for_base_tile(0x20 | 0x08),
        vec![false, true, true, true],
        Vec::new(),
    );
    assert_eq!(read_passability(&blocked, 2, false, 0, 0), 1);
    assert_eq!(read_passability(&blocked, 2, false, 1, 0), 0);
    assert_eq!(read_passability(&blocked, 3, false, 1, 1), 0);
    assert_eq!(read_passability(&blocked, 2, false, 2, 0), 1, "off the map");
}
