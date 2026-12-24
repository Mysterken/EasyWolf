//! Branching, loops, labels, calls and the other control-flow opcodes of the event interpreter.

use crate::common::*;
use pretty_assertions::assert_eq;

/// Sample Game "Dungeon Door": two cases, `self0 >= 1` and `self0 == 0`.
fn door() -> Vec<EventCommand> {
    vec![
        command(111, &[2, 1_100_000, 1, 1, 1_100_000, 0, 2]),
        command(401, &[1]),
        at(1, message("open")),
        at(1, command(0, &[])),
        command(401, &[2]),
        at(1, message("locked")),
        at(1, command(0, &[])),
        command(499, &[]),
        message("after"),
    ]
}

#[test]
fn conditions_run_the_first_case_that_holds() {
    assert_eq!(
        messages_with(&door(), EventWorld::default()),
        ["locked", "after"]
    );
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 1_100_000, 3);
    assert_eq!(messages_with(&door(), vars), ["open", "after"]);
    // Neither holds: straight to the end.
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 1_100_000, -1);
    assert_eq!(messages_with(&door(), vars), ["after"]);
}

#[test]
fn an_else_marker_runs_when_the_header_does_not_flag_it() {
    // The Woditor 3.733 sample's common event 40 holds `111 [1, ..]`
    // (count 1, no 0x10) followed by a `420` else case, and its comments
    // describe that case running: the marker, not the flag, makes it.
    let branch = vec![
        command(111, &[0x01, 2_000_000, 1, 2]),
        command(401, &[1]),
        at(1, message("yes")),
        command(420, &[0]),
        at(1, message("no")),
        command(499, &[]),
        message("after"),
    ];
    for (value, expected) in [(1, ["yes", "after"]), (0, ["no", "after"])] {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, value);
        assert_eq!(messages_with(&branch, vars), expected, "V0 = {value}");
    }
}

#[test]
fn the_literal_bit_of_the_operator_reads_the_right_side_as_a_number() {
    // A v2.01 game's save screen ends its loop with `111 [17, C10, 1103000100, 17]`: operator 1 plus
    // 0x10, the right side a database cell reference used as a plain number. Read as a variable
    // the test never held and the loop never ended.
    let branch = |operator: i32| {
        vec![
            command(111, &[0x01, 2_000_000, 2_000_001, operator]),
            command(401, &[1]),
            at(1, message("yes")),
            command(420, &[0]),
            at(1, message("no")),
            command(499, &[]),
        ]
    };
    let world = || {
        let mut world = EventWorld::default();
        // V0 = 3,000,000, V1 = 5,000,000.
        world.variables.set_int(SCOPE, 2_000_000, 3_000_000);
        world.variables.set_int(SCOPE, 2_000_001, 5_000_000);
        world
    };
    // Variable: 3,000,000 >= V1 (5,000,000) fails.
    assert_eq!(messages_with(&branch(1), world()), ["no"]);
    // Literal: 3,000,000 >= 2,000,001 holds.
    assert_eq!(messages_with(&branch(0x11), world()), ["yes"]);
    // The comparison is still the low nibble: 3,000,000 < 2,000,001 fails.
    assert_eq!(messages_with(&branch(0x14), world()), ["no"]);
}
#[test]
fn conditions_compare_with_each_operator() {
    // One condition on V0 against 1 per operator code, with an else case.
    let branch = |operator: i32| {
        vec![
            command(111, &[0x11, 2_000_000, 1, operator]),
            command(401, &[1]),
            at(1, message("yes")),
            command(420, &[0]),
            at(1, message("no")),
            command(499, &[]),
        ]
    };
    let cases = [
        (0, [false, false, true]),
        (1, [false, true, true]),
        (2, [false, true, false]),
    ];
    let more = [
        (3, [true, true, false]),
        (4, [true, false, false]),
        (5, [true, false, true]),
    ];
    for (operator, expected) in cases.into_iter().chain(more) {
        for (value, &holds) in [0, 1, 2].iter().zip(&expected) {
            let mut vars = EventWorld::default();
            vars.variables.set_int(SCOPE, 2_000_000, *value);
            let got = messages_with(&branch(operator), vars);
            assert_eq!(
                got,
                [if holds { "yes" } else { "no" }],
                "op {operator}, V0 = {value}"
            );
        }
    }
    // Both sides resolve references: V0 > V1.
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 2_000_000, 5);
    vars.variables.set_int(SCOPE, 2_000_001, 4);
    let compare = [
        command(111, &[1, 2_000_000, 2_000_001, 0]),
        command(401, &[1]),
        at(1, message("greater")),
        command(499, &[]),
    ];
    assert_eq!(messages_with(&compare, vars), ["greater"]);
    // Unknown operators never hold.
    assert_eq!(messages_with(&branch(9), EventWorld::default()), ["no"]);
}

#[test]
fn nested_branches_skip_inner_bodies() {
    // Outer V0 == 0, inner V1 == 1; only the outer case runs fully.
    let commands = [
        command(111, &[0x11, 2_000_000, 0, 2]),
        command(401, &[1]),
        at(1, command(111, &[1, 2_000_001, 1, 2])),
        at(1, command(401, &[1])),
        at(2, message("inner")),
        at(1, command(499, &[])),
        at(1, message("outer")),
        command(420, &[0]),
        at(1, message("else")),
        command(499, &[]),
        message("end"),
    ];
    assert_eq!(
        messages_with(&commands, EventWorld::default()),
        ["outer", "end"]
    );
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 2_000_001, 1);
    assert_eq!(messages_with(&commands, vars), ["inner", "outer", "end"]);
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 2_000_000, 1);
    assert_eq!(messages_with(&commands, vars), ["else", "end"]);
}

#[test]
fn go_to_loop_start_ends_the_pass() {
    // CE 163 "Get Enemy/Ally Target": skip the targets coded -1.
    let at = |depth: u8, mut c: EventCommand| {
        c.branch_depth = depth;
        c
    };
    let commands = [
        command(179, &[3]),
        at(1, command(121, &[2_000_001, 1, 0, 0x100])),
        at(1, command(111, &[1, 2_000_001, 2, 1])),
        at(1, command(401, &[1])),
        at(2, command(176, &[])),
        at(1, command(499, &[])),
        at(1, command(121, &[2_000_002, 1, 0, 0x100])),
        command(498, &[]),
        command(176, &[]),
        command(121, &[2_000_003, 1, 0, 0x100]),
    ];
    let world = run_to_end(&commands, EventWorld::default());
    let v = |n: i32| world.variables.get_int(SCOPE, 2_000_000 + n);
    // Passes 2 and 3 skip their tail; the last one leaves the loop.
    assert_eq!((v(1), v(2), v(3)), (3, 1, 1));
}

#[test]
fn counted_loops_repeat_their_body() {
    // Sample Game "Change Members" loops 179 over the party size.
    let commands = [
        command(179, &[3]),
        at(1, add(0, 1)),
        command(498, &[]),
        add(1, 1),
    ];
    let world = run_to_end(&commands, EventWorld::default());
    assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
    // The count resolves as a reference; 0 or less skips the body.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_005, 4);
    let by_variable = [
        command(179, &[2_000_005]),
        at(1, add(0, 1)),
        command(498, &[]),
    ];
    assert_eq!(v(&run_to_end(&by_variable, world), 0), 4);
    for count in [0, -2] {
        let skipped = [
            command(179, &[count]),
            at(1, add(0, 1)),
            command(498, &[]),
            add(1, 1),
        ];
        let world = run_to_end(&skipped, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (0, 1), "count {count}");
    }
}

#[test]
fn breaks_leave_the_innermost_loop() {
    // 170 forever: V0 += 1; if V0 >= 3, break (171 from inside a branch).
    let forever = [
        command(170, &[]),
        at(1, add(0, 1)),
        at(1, command(111, &[1, 2_000_000, 3, 1])),
        at(1, command(401, &[1])),
        at(2, command(171, &[])),
        at(1, command(499, &[])),
        command(498, &[]),
        add(1, 1),
    ];
    let world = run_to_end(&forever, EventWorld::default());
    assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
    // Nested: the inner loop breaks after one pass of 2, the outer runs 3.
    let nested = [
        command(179, &[3]),
        at(1, command(179, &[2])),
        at(2, add(0, 1)),
        at(2, command(171, &[])),
        at(1, command(498, &[])),
        at(1, add(1, 1)),
        command(498, &[]),
    ];
    let world = run_to_end(&nested, EventWorld::default());
    assert_eq!((v(&world, 0), v(&world, 1)), (3, 3));
}

#[test]
fn endless_loops_yield_to_the_host() {
    let spin = [command(170, &[]), at(1, add(0, 1)), command(498, &[])];
    let (mut interpreter, mut world) = run(&spin);
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert!(interpreter.is_running());
    // 100,000 commands per resume: the body's add and the loop end.
    let after_one = v(&world, 0);
    assert_eq!(
        after_one,
        i32::try_from(MAX_COMMANDS_PER_RESUME / 2).unwrap()
    );
    interpreter.resume(&NONE, &mut world);
    assert_eq!(v(&world, 0), 2 * after_one);
}

/// How many resumes a `Wait frames` holds the event before the next command shows, at `step`
/// frames per tick.
fn ticks_held_by_wait(frames: i32, step: u32) -> usize {
    let (mut interpreter, mut world) = run(&[command(180, &[frames]), message("done")]);
    world.frame_step = step;
    let mut held = 0;
    while interpreter.resume(&NONE, &mut world).is_none() {
        held += 1;
        assert!(held < 100, "the wait never ended");
    }
    held
}

#[test]
fn a_wait_of_n_holds_the_event_for_n_ticks() {
    // `Wait 0` (and a negative count) holds nothing.
    for (frames, held) in [(0, 0), (1, 1), (2, 2), (3, 3), (-5, 0)] {
        assert_eq!(ticks_held_by_wait(frames, 1), held, "Wait {frames}");
    }
    let (mut interpreter, mut world) = run(&[command(180, &[3]), message("done")]);
    for tick in 0..3 {
        assert_eq!(interpreter.resume(&NONE, &mut world), None, "tick {tick}");
    }
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("done"));
}

#[test]
fn a_loop_with_a_wait_of_1_runs_one_pass_a_tick() {
    // `Loop { add; Wait 1 }` ends its turn after the wait, so each resume runs the body once.
    let body = [
        command(170, &[]),
        at(1, add(0, 1)),
        at(1, command(180, &[1])),
        command(498, &[]),
    ];
    let (mut interpreter, mut world) = run(&body);
    for tick in 1..=3 {
        assert_eq!(interpreter.resume(&NONE, &mut world), None);
        assert!(interpreter.is_running());
        assert_eq!(v(&world, 0), tick, "after tick {tick}");
    }
}

#[test]
fn a_mouse_poll_loop_with_a_wait_of_1_sees_every_one_frame_press() {
    // `Loop { V0 = mouse left; V1 += 1; Wait 1 }` runs one pass on every tick, so a press that
    // lasts one frame (read as 2) is never skipped.
    let body = [
        command(170, &[]),
        at(1, command(124, &[2_000_000, 0x3000, 7])),
        at(1, add(1, 1)),
        at(1, command(180, &[1])),
        command(498, &[]),
    ];
    let (mut interpreter, mut world) = run(&body);
    let mouse = |left| InputSnapshot {
        mouse: wolf_core::input::MouseState {
            left,
            inside: true,
            ..wolf_core::input::MouseState::NONE
        },
        ..InputSnapshot::NONE
    };
    // Up, down for one frame, up again, then a press every other frame.
    let lefts = [false, true, false, false, true, false, true, false];
    let mut before = mouse(false);
    for (tick, &left) in lefts.iter().enumerate() {
        let now = mouse(left);
        interpreter.resume(&ControlInput::between(&now, &before), &mut world);
        let pressed = left && !before.mouse.left;
        assert_eq!(
            v(&world, 0),
            if pressed { 2 } else { i32::from(left) },
            "tick {tick}"
        );
        assert_eq!(
            v(&world, 1),
            i32::try_from(tick + 1).unwrap(),
            "pass on tick {tick}"
        );
        before = now;
    }
}

#[test]
fn waits_count_down_by_the_frame_step() {
    // At 30 frames a second (a step of 2) the count falls by 2 a tick: a wait of 3 or 4 holds
    // 2 turns.
    assert_eq!(ticks_held_by_wait(3, 2), 2);
    assert_eq!(ticks_held_by_wait(4, 2), 2);
    // At 15 (a step of 4), a wait of 4 holds 1 turn and a wait of 5 holds 2.
    assert_eq!(ticks_held_by_wait(4, 4), 1);
    assert_eq!(ticks_held_by_wait(5, 4), 2);
}

#[test]
fn command_175_ends_the_game_and_the_event() {
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(OPCODE_END_GAME, &[]), add(1, 100)]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::ExitGame)
    );
    assert!(!interpreter.is_running());
    assert_eq!(v(&world, 1), 0, "nothing runs after the end");
}

#[test]
fn calls_pass_arguments_and_return_values() {
    // CE 17: C[10] = C[0] * 2, returned. Called like the Sample Game's
    // "Yuichi": 210 [500017, 0x01000001, 17, 1100001].
    let double = command(121, &[1_600_010, 1_600_000, 2, 0x2000]);
    let events = vec![test_common_event(
        17,
        "Double",
        1,
        0,
        Some(10),
        vec![double],
    )];
    let call = command(210, &[500_017, 0x0100_0001, 17, 1_100_001]);
    let world = run_to_end(&[call], world_with(events));
    assert_eq!(world.variables.self_var(SCOPE, 1), 34);
}

#[test]
fn calls_name_the_callee_by_reference_or_relative_offset() {
    // CE n sets V[n] to 1, but CE 2, which calls its next event the way
    // the Sample Game's CE 126 reserves CE 127: relative to itself
    // (600100 is itself).
    let mark = |id: u32| {
        let var = 2_000_000 + i32::try_from(id).unwrap();
        test_common_event(id, "", 0, 0, None, vec![command(121, &[var, 1, 0, 0])])
    };
    let relative = test_common_event(2, "", 0, 0, None, vec![command(210, &[600_101, 0])]);
    let events = vec![mark(0), mark(1), relative, mark(3)];
    // CE 127 "Start Menu" line 136: the ID is in a variable, already
    // offset by 500000 (here V[20]).
    let calls = [
        command(121, &[2_000_020, 500_001, 0, 0]),
        command(210, &[2_000_020, 0]),
        command(210, &[500_000, 0]),
        command(210, &[500_002, 0]),
    ];
    let world = run_to_end(&calls, world_with(events));
    assert_eq!(
        [v(&world, 0), v(&world, 1), v(&world, 2), v(&world, 3)],
        [1, 1, 0, 1]
    );
}

#[test]
fn calls_to_missing_common_events_are_skipped_but_map_events_are_not() {
    let events = vec![test_common_event(3, "", 0, 0, None, Vec::new())];
    let mut world = world_with(events);
    // No CE 99 is an error; a map event the map does not have (here the
    // running one, on a map with no events) is passed over cleanly.
    let calls = [command(210, &[500_099, 0]), command(210, &[-1, 0])];
    assert_eq!(skipped_running(&mut world, &calls), [(210, 0)]);
}

#[test]
fn calls_by_id_skip_the_leading_event_name_slot() {
    // The editor writes 210's `str_args` as ["", text], like 300's
    // [name, text]; literal `j` is `str_args[j + 1]`.
    let say = test_common_event(0, "Say", 0, 1, None, vec![message("\\cself[5]")]);
    let mut call = command(210, &[500_000, 0x1010]);
    call.str_args = vec![WolfString::new(""), WolfString::new("Hello")];
    assert_eq!(messages_with(&[call], world_with(vec![say])), ["Hello"]);
}

#[test]
fn aborts_return_to_the_caller() {
    // Sample Game "Get Item Quantity": an invalid ID shows an error and
    // aborts (172); the caller goes on.
    let checker = test_common_event(
        4,
        "Check",
        1,
        0,
        Some(10),
        vec![
            command(121, &[1_600_010, 9, 0, 0]),
            command(172, &[]),
            command(121, &[1_600_010, 99, 0, 0]),
        ],
    );
    let commands = [
        command(210, &[500_004, 0x0100_0001, 0, 2_000_000]),
        add(1, 1),
    ];
    let world = run_to_end(&commands, world_with(vec![checker]));
    assert_eq!((v(&world, 0), v(&world, 1)), (9, 1), "returned C[10] = 9");
    // At the top level, 172 ends the event.
    let world = run_to_end(&[command(172, &[]), add(1, 1)], EventWorld::default());
    assert_eq!(v(&world, 1), 0);
}

#[test]
fn unknown_calls_are_skipped() {
    let mut by_name = command(300, &[0, 0]);
    by_name.str_args = vec![WolfString::new("Nobody")];
    let commands = [
        command(210, &[500_099, 0]),
        command(210, &[600_100, 3, 1, 2, 3]),
        command(210, &[17, 0]),
        by_name,
        add(0, 1),
    ];
    assert_eq!(v(&run_to_end(&commands, EventWorld::default()), 0), 1);
}

#[test]
fn recursion_stops_at_the_call_depth_limit() {
    // CE 5 adds 1 to V0 and calls itself.
    let recurse = test_common_event(
        5,
        "Recurse",
        0,
        0,
        None,
        vec![add(0, 1), command(210, &[500_005, 0])],
    );
    let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0])]);
    world.common_events = wolf_core::common_event::CommonEvents::new(&[recurse]);
    let mut depth = 0;
    let mut done = None;
    for _ in 0..10 {
        depth = depth.max(interpreter.call_depth());
        done = interpreter.resume(&NONE, &mut world);
        if done.is_some() {
            break;
        }
    }
    assert_eq!(done, Some(InterpreterSignal::Completed));
    // The map frame plus 63 common event frames.
    assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
}

#[test]
fn pro_thumbnail_and_skip_marker_opcodes_are_silent_no_ops() {
    for opcode in [OPCODE_PRO_SYSTEM, OPCODE_PRO_SKIP_MARKER] {
        let commands = [command(opcode, &[]), command(121, &[2_000_001, 7, 0, 0])];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(
            interpreter.resume(&NONE, &mut world),
            Some(InterpreterSignal::Completed),
            "opcode {opcode}"
        );
        assert_eq!(v(&world, 1), 7, "opcode {opcode}");
        assert!(interpreter.take_unsupported().is_empty(), "opcode {opcode}");
    }
    assert_eq!((OPCODE_PRO_SYSTEM, OPCODE_PRO_SKIP_MARKER), (1000, 1002));
}

#[test]
fn the_platform_extension_opcode_is_a_silent_no_op() {
    let commands = [
        command(OPCODE_PLATFORM_EXT, &[19]),
        command(121, &[2_000_001, 7, 0, 0]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(v(&world, 1), 7);
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!(OPCODE_PLATFORM_EXT, 10001);
}

#[test]
fn the_pro_skip_marker_in_a_common_event_ends_the_whole_call_stack() {
    // CE 5 adds 1, runs the marker and would add 10; the map event would add 1 to V1 after the
    // call. `GamePro.exe` unwinds the Main Event's call stack, so neither add runs.
    let skipped = test_common_event(
        5,
        "Skip",
        0,
        0,
        None,
        vec![add(0, 1), command(OPCODE_PRO_SKIP_MARKER, &[]), add(0, 10)],
    );
    let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0]), add(1, 1)]);
    world.common_events = wolf_core::common_event::CommonEvents::new(&[skipped]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!((v(&world, 0), v(&world, 1)), (1, 0));
    assert!(!interpreter.is_running());
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn editor_debug_commands_are_silent_no_ops() {
    // CE 112 "Create Equipment List" runs 107 at line 11:
    // Game.exe's two handlers only set a flag and report success.
    let mut world = EventWorld::default();
    let commands = [command(106, &[]), command(107, &[])];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(&NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!((OPCODE_DEBUG_TEXT, OPCODE_CLEAR_DEBUG_TEXT), (106, 107));
}

/// Collects every warning logged in this process. The only installer of the global logger in this
/// binary: a second one (a plain `cargo test` runs the whole binary in one process) goes in its own
/// file beside `tests/it`, like `vm_telemetry`.
struct WarningLog(std::sync::Mutex<Vec<String>>);

impl log::Log for WarningLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if let Ok(mut lines) = self.0.lock() {
            lines.push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

static WARNINGS: WarningLog = WarningLog(std::sync::Mutex::new(Vec::new()));

#[test]
fn a_skipped_command_logs_a_warning() {
    // A command 124 without its header (Game.exe reads two arguments); the forms with an
    // unknown sub-mode used to be skipped too, but now store 0 like Game.exe.
    log::set_logger(&WARNINGS).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let unknown = command(124, &[77_001]);
    let (_, skipped) = read_info_on(screen_info_map(), &[unknown], 1);
    assert_eq!(skipped, [0]);
    let lines = WARNINGS.0.lock().expect("log lock").clone();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("unsupported command 124") && line.contains("77001")),
        "{lines:?}"
    );
}

#[test]
fn call_depth_limit_does_not_report_unsupported_opcode() {
    // CE 5 adds 1 to V0 and calls itself, past the call depth limit.
    let recurse = test_common_event(
        5,
        "Recurse",
        0,
        0,
        None,
        vec![add(0, 1), command(210, &[500_005, 0])],
    );
    let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0])]);
    world.common_events = wolf_core::common_event::CommonEvents::new(&[recurse]);
    for _ in 0..10 {
        if interpreter.resume(&NONE, &mut world).is_some() {
            break;
        }
    }
    assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn unsupported_commands_are_reported_once_per_place() {
    let inner = test_common_event(
        5,
        "inner",
        0,
        0,
        None,
        vec![command(222, &[]), command(103, &[]), command(0, &[])],
    );
    let mut world = world_with(vec![inner]);
    let commands = [
        command(210, &[500_005, 0]),
        command(210, &[500_005, 0]),
        command(999, &[1, 2]),
        // A show with an anchor code past 6 is skipped (a free transform missing its corner
        // arguments is a plain move instead).
        command(150, &[0x7000, 1]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    let skipped: Vec<(u32, Option<u32>, usize)> = interpreter
        .take_unsupported()
        .into_iter()
        .map(|u| (u.opcode, u.common_event, u.index))
        .collect();
    assert_eq!(skipped, [(222, Some(5), 0), (999, None, 2), (150, None, 3)]);
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    assert!(
        interpreter.take_unsupported().is_empty(),
        "already reported"
    );
}

#[test]
fn jumps_go_to_the_named_label() {
    // CE 63 "Message Window": "Return Point \cself[40]".
    let body = vec![
        command(121, &[1_600_040, 2, 0, 0]),
        label(213, "Return Point \\cself[40]"),
        label(212, "Return Point 1"),
        message("one"),
        label(212, "Return Point 2"),
        message("two"),
    ];
    let events = vec![test_common_event(63, "window", 0, 0, None, body)];
    assert_eq!(
        messages_with(&[command(210, &[500_063, 0])], world_with(events)),
        ["two"]
    );
    // Backward out of a loop: the loop is left behind.
    let commands = [
        label(212, "top"),
        command(121, &[2_000_000, 1, 0, 0x100]),
        command(170, &[]),
        at(1, command(111, &[1, 2_000_000, 3, 4])),
        at(1, command(401, &[1])),
        at(2, label(213, "top")),
        at(1, command(499, &[])),
        at(1, command(171, &[])),
        command(498, &[]),
        message("done"),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("done"));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 3);
    // A missing label is a silent no-op: nothing is reported.
    let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("on"));
    assert!(interpreter.take_unsupported().is_empty());
}

/// `loop` around a subroutine call shaped like CE 86 "Update Shop
/// Internal Data" (lines 18..76, 72 → 179, 299 → 73): out of the loop
/// to a label after it, then back in.
fn subroutine_loop(opener: EventCommand) -> Vec<EventCommand> {
    vec![
        opener,
        at(1, add(0, 1)),
        // V0 >= 3: break.
        at(1, command(111, &[1, 2_000_000, 3, 1])),
        at(1, command(401, &[1])),
        at(2, command(171, &[])),
        at(1, command(499, &[])),
        at(1, label(213, "sub")),
        at(1, label(212, "back")),
        at(1, add(2, 1)),
        command(498, &[]),
        message("done"),
        command(172, &[]),
        label(212, "sub"),
        add(1, 1),
        label(213, "back"),
    ]
}

#[test]
fn jumps_back_into_a_loop_enter_it_again() {
    // Game.exe pops the loop on the way out and pushes it on
    // the way back: a 170 loops on, and the shop lists every row.
    let (mut interpreter, mut world) = run(&subroutine_loop(command(170, &[])));
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("done"));
    assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [3, 2, 2]);
    // A 179 entered by a jump has count 0: its `498` ends it, whatever
    // passes it had left.
    let (mut interpreter, mut world) = run(&subroutine_loop(command(179, &[5])));
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("done"));
    assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [1, 1, 1]);
    // Jumps within one loop leave it alone.
    let commands = [
        command(179, &[2]),
        at(1, label(213, "skip")),
        at(1, add(0, 1)),
        at(1, label(212, "skip")),
        at(1, add(1, 1)),
        command(498, &[]),
        message("done"),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("done"));
    assert_eq!([v(&world, 0), v(&world, 1)], [0, 2]);
}

#[test]
fn missing_labels_are_skipped() {
    let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("on"));
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn erasing_itself_without_a_map_event_holds_the_command() {
    // A common event a trigger started has no map event (is
    // -1): Game.exe runs the command again each frame.
    let erase = test_common_event(4, "Erase", 0, 0, None, vec![command(173, &[-1, 0])]);
    let events = CommonEvents::new(&[erase]);
    let mut world = EventWorld {
        common_events: events.clone(),
        ..EventWorld::default()
    };
    let mut interpreter = EventInterpreter::new();
    let scope = EventScope {
        map_id: 1,
        event_id: NO_MAP_EVENT,
    };
    interpreter.start_common(scope, events.get(4).unwrap());
    for _ in 0..3 {
        assert_eq!(interpreter.resume(&NONE, &mut world), None);
    }
    assert!(interpreter.is_running());
    assert!(world.erase_requests.is_empty());
    assert_eq!(interpreter.take_unsupported().len(), 1, "reported once");
}

// ---- the v2 game (WOLF v2.0x) commands --------------------------

#[test]
fn calls_by_name_expand_the_name_and_skip_missing_events() {
    // CE 4 "Room2" sets V[5]. `300 "Room\v[1]"` reaches it through V[1] = 2;
    // `300 "Gone"` names no event: Game.exe goes on without an error,
    // where a missing 210 target is skipped.
    let events = vec![test_common_event(
        4,
        "Room2",
        0,
        0,
        None,
        vec![command(121, &[2_000_005, 1, 0, 0])],
    )];
    let by_name = |name: &str| EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(300, &[0, 0])
    };
    let mut world = world_with(events);
    world.variables.set_int(SCOPE, 2_000_001, 2);
    let commands = [by_name("Room\\v[1]"), by_name("Gone"), by_name("Room9")];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 5), 1);
}

#[test]
fn return_to_title_ends_the_event_and_signals_the_host() {
    let commands = [
        message("Game over"),
        command(OPCODE_RETURN_TO_TITLE, &[0]),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let (mut interpreter, mut world) = run(&commands[1..]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::ReturnToTitle)
    );
    assert!(!interpreter.is_running());
    assert_eq!(v(&world, 0), 0, "the list is cleared");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn legacy_comments_and_pro_init_are_silent_no_ops() {
    let commands = [
        EventCommand {
            str_args: vec![WolfString::new("old note")],
            ..command(OPCODE_LEGACY_COMMENT, &[])
        },
        command(OPCODE_PRO_INIT, &[]),
        command(121, &[2_000_001, 7, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 1), 7);
}

#[test]
fn codes_below_the_first_dispatched_one_are_silent_no_ops() {
    let commands = [
        command(13, &[]),
        command(29, &[]),
        command(49, &[1, 2, 3]),
        command(1, &[]),
        command(50, &[]),
        command(98, &[]),
        command(100, &[]),
        command(121, &[2_000_001, 7, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 1), 7);
    // The first dispatched code is not swallowed by the same rule.
    assert_eq!(
        messages_with(&[message("shown")], EventWorld::default()),
        ["shown"]
    );
}

#[test]
fn case_402_ends_the_body_that_ran_like_a_case_marker() {
    let commands = [
        command(OPCODE_CASE_402, &[2]),
        at(1, command(121, &[2_000_001, 7, 0, 0])),
        command(OPCODE_BRANCH_END, &[]),
        command(121, &[2_000_002, 9, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!((v(&world, 1), v(&world, 2)), (0, 9));
}

/// [`info_map`] whose events 7 (the running one) and 12 have pages that
/// run `commands`.
fn callable_map(commands: &[Vec<EventCommand>; 2]) -> MapInfo {
    use wolf_core::native_characters::{EventRecord, MapEventPages, PageRecord};
    let page = |commands: &Vec<EventCommand>| PageRecord {
        tile_id: -1,
        opacity: 255,
        render_mode: 0,
        direction: 2,
        frame: 1,
        settings: [3, 3, 3],
        move_type: 0,
        flags: 0,
        route_flags: 0,
        shadow_graphic: 0,
        route: Vec::new(),
        commands: std::sync::Arc::new(commands.clone().into()),
        conditions: Default::default(),
    };
    let record = |id, commands: &Vec<EventCommand>| EventRecord {
        id,
        name: String::new(),
        pages: vec![page(commands)],
    };
    MapInfo {
        pages: MapEventPages(std::sync::Arc::new(vec![
            record(7, &commands[0]),
            record(12, &commands[1]),
        ])),
        ..info_map()
    }
}

#[test]
fn calling_a_map_event_runs_its_page_and_a_missing_one_is_a_no_op() {
    // 210 `[event, header, page]`: map event IDs are below 500,000, -1
    // is the running event.
    let called = [
        vec![command(121, &[2_000_002, 5, 0, 0])],
        vec![command(121, &[2_000_001, 77, 0, 0])],
    ];
    let call = |target: i32, page: i32| command(OPCODE_CALL, &[target, 0, page]);
    let after = command(121, &[2_000_000, 1, 0, 0]);
    let mut world = EventWorld {
        map_info: callable_map(&called),
        ..EventWorld::default()
    };
    let commands = [
        call(12, 0), // event 12's page 1
        call(-1, 0), // this event's page 1
        call(99, 0), // no such event: nothing happens
        call(12, 4), // no such page: nothing happens
        after,
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(
        [v(&world, 0), v(&world, 1), v(&world, 2)],
        [1, 77, 5],
        "both pages ran, and the event went on past the missing ones"
    );
}

#[test]
fn a_called_map_event_and_its_common_events_run_as_the_callee() {
    // `This Event` (-1) is the tile column of the event running: event 7
    // stands at column 4, event 12 at column 2. Event 12's page reads it
    // itself and through common event 5 it calls, and event 7 reads it
    // again after the call returns.
    let read = |dest: i32| command(124, &[2_000_000 + dest, 0x1000, -1, 0]);
    let called = [
        Vec::new(),
        vec![read(1), command(210, &[500_005, 0]), read(3)],
    ];
    let mut world = EventWorld {
        map_info: callable_map(&called),
        common_events: wolf_core::common_event::CommonEvents::new(&[test_common_event(
            5,
            "Reader",
            0,
            0,
            None,
            vec![read(2)],
        )]),
        ..EventWorld::default()
    };
    let commands = [read(0), command(OPCODE_CALL, &[12, 0, 0]), read(4)];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let columns: Vec<i32> = (0..5).map(|n| v(&world, n)).collect();
    assert_eq!(columns, [4, 2, 2, 2, 4]);
}

#[test]
fn network_commands_report_offline() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_004, 9);
    let network = command(OPCODE_NETWORK, &[0, 2_000_004, 0]);
    assert_eq!(skipped_running(&mut world, &[network]), []);
    assert_eq!(v(&world, 4), 0);
}
