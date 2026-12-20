//! Opcode interaction ("torture") tests: commands whose handlers meet in one event, checked
//! against what `Game.exe` does with them (`v3.691`): every combination must run (nothing is
//! skipped), and a read that finds nothing stores its fallback and is counted as an anomaly.

use crate::common::*;
use pretty_assertions::assert_eq;
use wolf_core::picture::PictureCommand;

/// The commands run in `SCOPE` on `info_map`'s world; returns the world, the commands skipped
/// (`(opcode, index)`) and the anomalies counted.
fn torture(
    mut world: EventWorld,
    commands: &[EventCommand],
) -> (EventWorld, Vec<(u32, usize)>, AnomalyCounters) {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    for _ in 0..100 {
        if interpreter.resume(&NONE, &mut world) == Some(InterpreterSignal::Completed) {
            break;
        }
    }
    let skipped = interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect();
    (world, skipped, interpreter.take_anomalies())
}

/// Images 96 x 64; text 6 px per character, 12 px per line.
struct TestMetrics;

impl PictureMetrics for TestMetrics {
    fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
        Some((96, 64))
    }

    fn text_size(&self, text: &wolf_core::text_codes::ExpandedText) -> (u32, u32) {
        let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
        (
            u32::try_from(widest * 6).unwrap_or(0),
            u32::try_from(text.lines.len() * 12).unwrap_or(0),
        )
    }
}

fn info_world() -> EventWorld {
    let mut world = EventWorld {
        map_info: info_map(),
        ..EventWorld::default()
    };
    world.variables.system.insert(SYSTEM_SCREEN_WIDTH, 640);
    world.variables.system.insert(SYSTEM_SCREEN_HEIGHT, 480);
    world
}

fn out(world: &EventWorld, n: i32) -> i32 {
    world.variables.get_int(SCOPE, 2_000_000 + n)
}

#[test]
fn pictures_shown_shifted_and_read_back_in_one_event() {
    // 150 Show, 290 Shift + Zoom of the picture and of the map, 124 readbacks of the picture.
    let commands = [
        picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "x"),
        command(290, &[32, 0, 7, 7, 10, 4, 0]),
        command(290, &[2, 0, 0, 0, 160, 120, 200]),
        command(124, &[2_000_000, 0x4000, 7, 9]),
        command(124, &[2_000_001, 0x4000, 7, 0]),
        // Hover with the pointer off the picture.
        command(124, &[2_000_002, 0x4000, 7, 8]),
    ];
    let (world, skipped, anomalies) = torture(info_world(), &commands);
    assert_eq!(skipped, []);
    assert_eq!(world.pictures.get(7).unwrap().effects.offset(), (10, 4));
    assert_eq!(world.map_zoom.percent(), 200);
    assert_eq!((out(&world, 0), out(&world, 1), out(&world, 2)), (1, 40, 0));
    assert_eq!(
        anomalies.total(),
        0,
        "{:?}",
        anomalies.iter().collect::<Vec<_>>()
    );
}

#[test]
fn a_delayed_show_is_read_back_without_a_skip() {
    let mut world = info_world();
    world.pictures.apply(PictureCommand {
        ids: (3, 3),
        delay: 5,
        action: PictureAction::Show {
            source: wolf_core::picture::PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    let commands = [
        command(290, &[32, 0, 3, 3, 10, 4, 0]),
        command(124, &[2_000_000, 0x4000, 3, 9]),
        command(124, &[2_000_001, 0x4000, 3, 8]),
    ];
    let (_, skipped, _) = torture(world, &commands);
    assert_eq!(skipped, []);
}

#[test]
fn an_offscreen_picture_hover_read_is_counted() {
    // Shown wholly outside the 640 x 480 screen: the hover read answers, and is flagged.
    let commands = [
        picture(&[0x20, 7, 0, 0, 0, 1, 255, -900, -900], "x"),
        command(124, &[2_000_000, 0x4000, 7, 8]),
    ];
    let mut world = info_world();
    world.metrics = Metrics::new(Rc::new(TestMetrics));
    let (world, skipped, anomalies) = torture(world, &commands);
    assert_eq!(skipped, []);
    assert_eq!(out(&world, 0), 0);
    assert_eq!(
        anomalies.get(BehaviorAnomaly::OffscreenInteractivePicture),
        1
    );
    // The same picture on the screen is not.
    let commands = [
        picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "x"),
        command(124, &[2_000_000, 0x4000, 7, 8]),
    ];
    let mut world = info_world();
    world.metrics = Metrics::new(Rc::new(TestMetrics));
    let (_, _, anomalies) = torture(world, &commands);
    assert_eq!(
        anomalies.get(BehaviorAnomaly::OffscreenInteractivePicture),
        0
    );
}

#[test]
fn followers_minus_3_to_minus_7_take_routes_effects_and_transfers() {
    // 130 + 201 + 290 on every follower; the 124 read of one is "absent" (-1) and counted.
    let mut commands = Vec::new();
    for id in -7..=-3 {
        commands.push(command(130, &[id, 1, 2, 3, 0]));
        commands.push(move_route(id, 0x02, &[]));
        commands.push(command(290, &[1, 5, id, 0, 1, 2, 3]));
    }
    commands.push(command(124, &[2_000_000, 0x1000, -3, 0]));
    commands.push(command(124, &[2_000_001, 0x1000, -8, 0]));
    let (world, skipped, anomalies) = torture(info_world(), &commands);
    assert_eq!(skipped, []);
    let mut followers: Vec<usize> = world
        .follower_transfers
        .iter()
        .map(|t| t.follower)
        .collect();
    followers.sort_unstable();
    assert_eq!(followers, [0, 1, 2, 3, 4]);
    let route_targets: Vec<_> = world.move_routes.iter().map(|m| m.target).collect();
    assert_eq!(route_targets.len(), 5);
    for follower in 0..5 {
        assert!(
            route_targets.contains(&RouteTarget::Follower(follower)),
            "route {follower}"
        );
        assert!(
            world
                .character_effects
                .iter()
                .any(|e| e.target == RouteTarget::Follower(follower)),
            "effect {follower}"
        );
    }
    assert_eq!((out(&world, 0), out(&world, 1)), (-1, -1));
    assert_eq!(anomalies.get(BehaviorAnomaly::UnresolvedTarget), 2);
}

#[test]
fn command_281_lock_unlock_and_return_need_only_the_header() {
    for header in [1, 2, 3, 0x111, 0x113] {
        let (_, skipped, anomalies) = torture(EventWorld::default(), &[command(281, &[header])]);
        assert_eq!(skipped, [], "header {header:#x}");
        assert_eq!(anomalies.total(), 0);
    }
    // A scroll needs its two amounts; Game.exe reads none of them without.
    let (_, skipped, anomalies) = torture(EventWorld::default(), &[command(281, &[0])]);
    assert_eq!(skipped, [(281, 0)]);
    assert_eq!(anomalies.get(BehaviorAnomaly::SilentGuardDrop), 1);
    let (_, skipped, _) = torture(EventWorld::default(), &[command(281, &[0, 1, 2])]);
    assert_eq!(skipped, []);
    // An operation Game.exe has no case for.
    let (_, skipped, _) = torture(EventWorld::default(), &[command(281, &[4])]);
    assert_eq!(skipped, [(281, 0)]);
}

#[test]
fn command_151_reads_by_its_argument_count() {
    let tone_of = |args: &[i32]| {
        let (mut world, skipped, _) = torture(EventWorld::default(), &[command(151, args)]);
        assert_eq!(skipped, [], "{args:?}");
        world.screen_tone.tick();
        world.screen_tone.tick();
        world.screen_tone.offsets()
    };
    // Packed colors (fewer than five arguments): the header alone, no fade; frames as a second.
    let packed = tone_of(&[0x0028_1E1E, 0]);
    assert_eq!(packed, [-178, -178, -153]);
    assert_eq!(tone_of(&[0x0028_1E1E]), packed, "the header alone");
    assert_eq!(
        tone_of(&[0x0028_1E1E, 0, 7]),
        packed,
        "three arguments are still packed"
    );
    assert_eq!(tone_of(&[0x0028_1E1E, 0, 7, 8]), packed, "so are four");
    // Five or more: references. The arguments past the fifth are ignored.
    let by_reference = tone_of(&[0, 0, 100, 0, 50]);
    assert_eq!(tone_of(&[0, 0, 100, 0, 50, 999, 12]), by_reference);
    assert_ne!(by_reference, packed);
    // No header at all is skipped, and with no arguments it is not a guard drop.
    let (_, skipped, anomalies) = torture(EventWorld::default(), &[command(151, &[])]);
    assert_eq!(skipped, [(151, 0)]);
    assert_eq!(anomalies.total(), 0);
}

#[test]
fn command_124_ignores_unknown_header_bits_and_defaults_what_it_cannot_read() {
    let mut world = info_world();
    world.variables.set_int(SCOPE, 2_000_000, 55);
    world.variables.set_int(SCOPE, 2_000_001, 55);
    world.variables.set_int(SCOPE, 2_000_002, 55);
    world.variables.set_int(SCOPE, 2_000_003, 55);
    let commands = [
        // The hero's tile x, plain and with bits the handler does not read.
        command(124, &[2_000_000, 0x1000, -2, 0]),
        command(124, &[2_000_001, 0x0400_1000 | 0x40, -2, 0]),
        // A tile sub-mode that does not exist: 0, still written.
        command(124, &[2_000_002, 0x2000 | (0x1f << 16), 0, 0]),
        // A map event that does not exist: -1.
        command(124, &[2_000_003, 0x1000, 99, 0]),
    ];
    let (world, skipped, anomalies) = torture(world, &commands);
    assert_eq!(skipped, []);
    assert_eq!(out(&world, 0), 7);
    assert_eq!(out(&world, 1), 7, "unknown header bits change nothing");
    assert_eq!(out(&world, 2), 0, "an out-of-range sub-field reads 0");
    assert_eq!(out(&world, 3), -1, "a missing character reads -1");
    assert_eq!(anomalies.get(BehaviorAnomaly::UnresolvedTarget), 1);
    assert_eq!(anomalies.get(BehaviorAnomaly::SilentGuardDrop), 1);
    // A read without its two arguments still does nothing, and is skipped.
    let (_, skipped, _) = torture(info_world(), &[command(124, &[2_000_000])]);
    assert_eq!(skipped, [(124, 0)]);
}

#[test]
fn a_key_simulated_by_command_125_is_read_by_command_123_next_tick() {
    const DIK_Z: u8 = 0x2C;
    // `flags >> 28 == 1`: the key code (100 + DIK) is the second argument.
    let (done, skipped, _) = torture(
        EventWorld::default(),
        &[command(125, &[0x1000_0000, 100 + i32::from(DIK_Z)])],
    );
    assert_eq!(skipped, []);
    let mut world = done;
    assert!(
        world.simulated_keys.is_held(DIK_Z),
        "held for the next tick"
    );
    // The next tick folds the simulated keys into the held ones.
    let input = held(keys(|snapshot| {
        snapshot.keys = world.simulated_keys;
    }));
    // Poll one named keyboard key (device 1, single-key flag, key code in the third argument).
    let poll = command(123, &[2_000_000, 0x1100, 100 + i32::from(DIK_Z)]);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, std::slice::from_ref(&poll));
    interpreter.resume(&input, &mut world);
    assert_ne!(out(&world, 0), 0, "the simulated key reads as held");
    // Without the injection the same poll reads nothing.
    let mut idle = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[poll]);
    interpreter.resume(&NONE, &mut idle);
    assert_eq!(out(&idle, 0), 0);
    // A flags nibble other than 0 or 1 simulates nothing.
    let (world, skipped, _) = torture(
        EventWorld::default(),
        &[command(125, &[0x2000_0000, 100 + i32::from(DIK_Z)])],
    );
    assert_eq!(skipped, []);
    assert!(!world.simulated_keys.is_held(DIK_Z));
}

#[test]
fn the_runner_sums_the_anomalies_of_its_three_interpreters_and_drains_them() {
    use wolf_core::parallel::ParallelPage;
    use wolf_core::test_support::triggered_common_event;
    // 0x23: a parallel common event that runs every tick, whatever its condition.
    const ALWAYS: u8 = 0x23;
    let missing = |out: i32| command(124, &[out, 0x1000, 999, 0]);

    // A parallel common event: two reads of a map event that is not there.
    let common = triggered_common_event(
        1,
        ALWAYS,
        0,
        0,
        vec![missing(2_000_000), missing(2_000_001), command(180, &[1])],
    );
    let mut world = info_world();
    world.metrics = Metrics::new(Rc::new(TestMetrics));
    world.common_events = CommonEvents::new(&[common]);

    // A parallel map event page: a picture wholly off the screen, hovered.
    let page_commands = [
        picture(&[0x20, 7, 0, 0, 0, 1, 255, -900, -900], "x"),
        command(124, &[2_000_002, 0x4000, 7, 8]),
        command(180, &[1]),
    ];
    let page = ParallelPage {
        event_id: 5,
        page: 0,
        commands: &page_commands,
    };

    let mut runner = EventRunner::new();
    // The main interpreter: one read of a map event that is not there.
    runner.interpreter.start(SCOPE, &[missing(2_000_003)]);
    runner.interpreter.resume(&NONE, &mut world);
    runner.parallel.refresh(&world, SCOPE.map_id);
    runner.parallel.tick(&NONE, &mut world, SCOPE.map_id);
    runner
        .parallel_events
        .tick(&[page], &NONE, &mut world, SCOPE.map_id);

    let anomalies = runner.take_anomalies();
    assert_eq!(
        anomalies.get(BehaviorAnomaly::UnresolvedTarget),
        3,
        "{:?}",
        anomalies.iter().collect::<Vec<_>>()
    );
    assert_eq!(
        anomalies.get(BehaviorAnomaly::OffscreenInteractivePicture),
        1
    );
    assert_eq!(anomalies.total(), 4, "the sum over the three interpreters");
    assert_eq!(
        runner.take_anomalies().total(),
        0,
        "drained by the first call"
    );
}
