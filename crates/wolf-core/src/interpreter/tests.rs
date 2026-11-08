use super::*;
use crate::audio::BgmChange;
use crate::screen::ScreenTone;
use crate::test_support::{command, message, move_route, test_common_event, test_database};
use pretty_assertions::assert_eq;
use wolf_parsers::WolfString;

const SCOPE: EventScope = EventScope {
    map_id: 1,
    event_id: 7,
};
const NONE: ControlInput = ControlInput::NONE;
const CANCEL: ControlInput = ControlInput::press(InputSnapshot {
    cancel: true,
    ..InputSnapshot::NONE
});
const DOWN: ControlInput = ControlInput::press(InputSnapshot {
    down: true,
    ..InputSnapshot::NONE
});
const UP: ControlInput = ControlInput::press(InputSnapshot {
    up: true,
    ..InputSnapshot::NONE
});

/// `command` at branch depth `depth`.
fn at(depth: u8, mut command: EventCommand) -> EventCommand {
    command.branch_depth = depth;
    command
}

fn choices(header: i32, options: &[&str]) -> EventCommand {
    EventCommand {
        str_args: options.iter().map(|o| WolfString::new(*o)).collect(),
        ..command(OPCODE_CHOICES, &[header])
    }
}

fn shown(text: &str) -> Option<InterpreterSignal> {
    Some(InterpreterSignal::ShowMessage(text.to_owned()))
}

/// Starts `commands` and returns the interpreter and a fresh store.
fn run(commands: &[EventCommand]) -> (EventInterpreter, EventWorld) {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    (interpreter, EventWorld::default())
}

/// Resumes until the event completes, confirming every message, and
/// returns the messages shown.
fn messages(interpreter: &mut EventInterpreter, vars: &mut EventWorld) -> Vec<String> {
    let mut shown = Vec::new();
    let mut input = NONE;
    for _ in 0..1_000 {
        match interpreter.resume(input, vars) {
            Some(InterpreterSignal::ShowMessage(text)) => shown.push(text),
            Some(InterpreterSignal::Completed) | None => return shown,
            Some(other) => panic!("unexpected {other:?}"),
        }
        input = ControlInput::CONFIRM;
    }
    panic!("event did not finish: {shown:?}")
}

/// Runs `commands` with `vars` and returns the messages shown.
fn messages_with(commands: &[EventCommand], mut vars: EventWorld) -> Vec<String> {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    messages(&mut interpreter, &mut vars)
}

#[test]
fn idle_interpreter_does_nothing() {
    let mut interpreter = EventInterpreter::new();
    let mut vars = EventWorld::default();
    assert!(!interpreter.is_running());
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut vars), None);
    assert_eq!(
        (interpreter.message(), interpreter.event_id()),
        (None, None)
    );
    assert!(interpreter.choices().is_none());
}

#[test]
fn messages_block_until_confirm() {
    let (mut interpreter, mut vars) = run(&[message("@3\nYuichi\n  Hi!"), message("Bye")]);
    assert_eq!(
        (interpreter.is_running(), interpreter.scope()),
        (true, Some(SCOPE))
    );
    assert_eq!(interpreter.message(), None, "nothing runs before resume");
    assert_eq!(interpreter.resume(NONE, &mut vars), shown("Yuichi\n  Hi!"));
    for input in [NONE, CANCEL, DOWN] {
        assert_eq!(interpreter.resume(input, &mut vars), None, "still waiting");
    }
    assert_eq!(interpreter.message(), Some("Yuichi\n  Hi!"));
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut vars),
        shown("Bye")
    );
    let done = interpreter.resume(ControlInput::CONFIRM, &mut vars);
    assert_eq!(done, Some(InterpreterSignal::Completed));
    assert!(!interpreter.is_running());
}

#[test]
fn message_sounds_play_as_the_window_reaches_them() {
    // The window's frame plays a `\se` once its draw reaches it.
    let (mut interpreter, mut vars) = run(&[message("Hi\\se[SE/Bell.ogg]!")]);
    assert_eq!(interpreter.resume(NONE, &mut vars), shown("Hi!"));
    assert!(interpreter.take_sounds().is_empty(), "nothing drawn yet");
    assert!(!interpreter.answer_prompt(NONE, &vars));
    let sounds = interpreter.take_sounds();
    assert_eq!(
        sounds.iter().map(|s| s.file.as_str()).collect::<Vec<_>>(),
        ["SE/Bell.ogg"]
    );
    assert!(!interpreter.answer_prompt(NONE, &vars));
    assert!(interpreter.take_sounds().is_empty(), "once");
}

#[test]
fn a_message_is_written_to_system_string_25() {
    let (mut interpreter, mut vars) = run(&[message("First"), message("Second")]);
    assert_eq!(vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT), "");
    assert_eq!(interpreter.resume(NONE, &mut vars), shown("First"));
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "First"
    );
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut vars),
        shown("Second")
    );
    assert_eq!(
        vars.variables.system_string(SYSTEM_STRING_MESSAGE_TEXT),
        "Second"
    );
}

#[test]
fn messages_take_the_ruby_size_as_they_open() {
    // System variable 23 as the window opens,
    // negatives as 0; 0 until an event sets it.
    let ruby_size = |set: Option<i32>| {
        let (mut interpreter, mut vars) = run(&[message("\\r[a,b]")]);
        if let Some(value) = set {
            vars.variables.set_int(SCOPE, 9_000_023, value);
        }
        interpreter.resume(NONE, &mut vars);
        let size = interpreter.shown_message().map(|m| m.lines.ruby_size);
        vars.variables.set_int(SCOPE, 9_000_023, 40);
        assert_eq!(
            interpreter.shown_message().map(|m| m.lines.ruby_size),
            size,
            "kept while open"
        );
        size
    };
    assert_eq!(ruby_size(None), Some(0));
    assert_eq!(ruby_size(Some(12)), Some(12));
    assert_eq!(ruby_size(Some(-3)), Some(0));
}

#[test]
fn messages_substitute_variables() {
    // Sample Game "Edy": "...already at\nLevel \self[1]."
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 1_100_001, 12);
    vars.variables.set_int(SCOPE, 2_000_003, -5);
    vars.variables.set_string(3_000_000, "Wolfarl");
    let text = message("\\s[0] is at Level \\self[1]. V3=\\v[3], \\self[9]");
    assert_eq!(
        messages_with(&[text], vars),
        ["Wolfarl is at Level 12. V3=-5, 0"]
    );
}

#[test]
fn a_face_prefix_is_stripped_and_written_to_system_variable_0() {
    // The v2 game: every line starts `@<face>\n`.
    let shown_with_face = |raw: &str| {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 9_000_000, 7);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[message(raw)]);
        let texts = messages(&mut interpreter, &mut vars);
        (texts, vars.variables.get_int(SCOPE, 9_000_000))
    };
    assert_eq!(
        shown_with_face("@34\nHello"),
        (vec!["Hello".to_owned()], 34)
    );
    assert_eq!(shown_with_face("@0\r\nA\nB"), (vec!["A\nB".to_owned()], 0));
    assert_eq!(
        shown_with_face("@999999999\nx"),
        (vec!["x".to_owned()], 999_999_999)
    );
    // Not a prefix: left in the text, system variable 0 untouched.
    for raw in ["@\nHi", "@x\nHi", "@12 \nHi", "@1234567890\nHi", "Hi\n@5\n"] {
        assert_eq!(shown_with_face(raw), (vec![raw.to_owned()], 7), "{raw:?}");
    }
}

#[test]
fn extracts_transfer_arguments() {
    // Sample Game, SampleMapA "Dungeon Door": mode 2, with the fade.
    let (mut interpreter, mut vars) = run(&[command(130, &[-1, 7, 27, 3, 32]), message("after")]);
    vars.transition.frames = 2;
    assert_eq!(
        interpreter.resume(NONE, &mut vars),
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
    assert_eq!(interpreter.resume(NONE, &mut vars), None);
    vars.screen_transition.tick();
    vars.screen_transition.tick();
    assert_eq!(interpreter.resume(NONE, &mut vars), shown("after"));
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
        direction(interpreter.resume(NONE, &mut vars)),
        Some(Some(8))
    );
    assert!(vars.screen_transition.is_running());
    assert!(!vars.screen_transition.holds_events(&vars.transition));
    // The next hero transfer waits for the transition to end.
    assert_eq!(interpreter.resume(NONE, &mut vars), None);
    vars.screen_transition.tick();
    assert_eq!(interpreter.resume(NONE, &mut vars), None);
    vars.screen_transition.tick();
    assert!(!vars.screen_transition.is_running());
    assert_eq!(direction(interpreter.resume(NONE, &mut vars)), Some(None));
    assert_eq!(direction(interpreter.resume(NONE, &mut vars)), Some(None));
    assert!(!vars.screen_transition.is_running(), "mode 0: none");
}

#[test]
fn skips_malformed_transfers() {
    let short = command(130, &[-1, 7, 27]);
    let negative_map = command(130, &[-1, 7, 27, -5, 0]);
    let (mut interpreter, mut vars) = run(&[short, negative_map, command(130, &[-1, 1, 2, 4])]);
    assert_eq!(
        interpreter.resume(NONE, &mut vars),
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
    let done = interpreter.resume(NONE, &mut vars);
    assert_eq!(done, Some(InterpreterSignal::Completed));
}

#[test]
fn transfers_resolve_their_place_in_half_tiles() {
    // x, y and the map are resolved; flags bit 0
    // keeps half tiles, else they are doubled; map -1 is this map.
    let mut world = EventWorld::default();
    world.databases.system = Some(crate::test_support::test_system_database());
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
    let mut resume = || place(interpreter.resume(NONE, &mut world));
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
    world.databases.system = Some(crate::test_support::test_system_database());
    let (mut interpreter, _) = run(&[command(130, &[-10001, 7, 0, 0, 0])]);
    interpreter.resume(NONE, &mut world);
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
    let signal = interpreter.resume(NONE, &mut world);
    let skipped = interpreter.take_unsupported().len();
    (world.event_transfers, signal, skipped)
}

#[test]
fn transfers_of_a_map_event_become_requests_and_do_not_wait() {
    // a v2.x Wolf game's `130 [10, 13, 20, 0, 1]`: flags bit 0 keeps half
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

/// Runs one 121 command on `dest` = `initial` and returns `dest`.
fn operate(initial: i32, a: i32, b: i32, flags: i32) -> i32 {
    let mut vars = EventWorld::default();
    vars.variables.set_int(SCOPE, 1_100_000, initial);
    vars.variables.set_int(SCOPE, 2_000_001, 6);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
    interpreter.resume(NONE, &mut vars);
    vars.variables.get_int(SCOPE, 1_100_000)
}

#[test]
fn variable_operations_assign_and_update() {
    // Assignment operators (bits 8..12) with a literal operand.
    assert_eq!(operate(10, 3, 0, 0x000), 3, "=");
    assert_eq!(operate(10, 3, 0, 0x100), 13, "+=");
    assert_eq!(operate(10, 3, 0, 0x200), 7, "-=");
    assert_eq!(operate(10, 3, 0, 0x300), 30, "*=");
    assert_eq!(operate(10, 3, 0, 0x400), 3, "/=");
    assert_eq!(operate(10, 3, 0, 0x500), 1, "%=");
    assert_eq!(operate(0, 1, 0, 0x600), 1, "at least 1");
    assert_eq!(operate(5, 1, 0, 0x600), 5);
    assert_eq!(operate(5, 3, 0, 0x700), 3, "at most 3");
    assert_eq!(operate(5, -2, 0, 0x800), 2, "absolute value");
    // Operands combine first (bits 12..16), and resolve references:
    // V1 = 6.
    assert_eq!(operate(0, 2_000_001, 1, 0x1000), 5, "V1 - 1");
    assert_eq!(operate(0, -2, 2_000_001, 0x2000), -12, "-2 * V1");
    assert_eq!(operate(0, 2_000_001, 4, 0x3000), 1, "V1 / 4");
    assert_eq!(operate(0, 2_000_001, 4, 0x4000), 2, "V1 % 4");
    assert_eq!(operate(100, 2_000_001, 4, 0x3200), 99, "-= V1 / 4");
    // Sample Game "Taiga": add 1, then % 2 toggles 0 and 1.
    assert_eq!(operate(operate(0, 1, 0, 0x100), 2, 0, 0x500), 1);
    // Game.exe computes in 64 bits and saturates at ±2,000,000,000.
    assert_eq!(operate(i32::MAX, 1, 0, 0x100), 2_000_000_000, "+=");
    assert_eq!(operate(0, -2_000_000, 2_000, 0x2000), -2_000_000_000, "*");
}

#[test]
fn variable_operators_cover_bits_and_division_by_zero() {
    assert_eq!(operate(0, 12, 10, 0x5000), 8, "and");
    assert_eq!(operate(0, 12, 10, 0x7000), 14, "or");
    assert_eq!(operate(0, 12, 10, 0x8000), 6, "xor");
    assert_eq!(operate(0, 1, 4, 0x9000), 16, "shift left");
    assert_eq!(operate(0, -16, -2, 0x9000), -4, "negative shifts right");
    // Dividing by 0 divides by 1.
    assert_eq!(operate(0, 7, 0, 0x3000), 7, "7 / 0");
    assert_eq!(operate(5, 7, 0, 0x4000), 0, "7 % 0");
    assert_eq!(operate(10, 0, 0, 0x400), 10, "/= 0");
    assert_eq!(operate(10, 0, 0, 0x500), 0, "%= 0");
}

#[test]
fn variable_assignments_9_to_12_are_the_angle_functions() {
    // 9: the angle of (dest, operand) in tenths of a degree, 0..3600.
    assert_eq!(operate(1, 0, 0, 0x900), 0, "east");
    assert_eq!(operate(0, 1, 0, 0x900), 900, "operand 1 above dest 0");
    assert_eq!(operate(-1, 0, 0, 0x900), 1800, "west");
    assert_eq!(operate(-1, -1, 0, 0x900), 2250, "(-1, -1)");
    assert_eq!(operate(0, 0, 0, 0x900), 0, "the origin");
    assert_eq!(operate(7, -1, 0, 0x900), 3519, "(7, -1)");
    // 10 / 11: sine and cosine of the operand, times 1,000, truncated.
    assert_eq!(operate(5, 0, 0, 0xA00), 0);
    assert_eq!(operate(5, 900, 0, 0xA00), 1000);
    assert_eq!(operate(5, 2700, 0, 0xA00), -1000);
    assert_eq!(operate(5, 300, 0, 0xA00), 499, "sin 30 degrees is 0.49999");
    assert_eq!(operate(5, -300, 0, 0xA00), -499);
    assert_eq!(operate(5, 0, 0, 0xB00), 1000);
    assert_eq!(operate(5, 900, 0, 0xB00), 0);
    assert_eq!(operate(5, 1800, 0, 0xB00), -1000);
    // 12: the square root times 1,000, rounded down; 0 below 0.
    assert_eq!(operate(5, 4, 0, 0xC00), 2000);
    assert_eq!(operate(5, 2, 0, 0xC00), 1414);
    assert_eq!(operate(5, -4, 0, 0xC00), 0);
    // After the operands combine: sqrt(3 + 1).
    assert_eq!(operate(5, 3, 1, 0xC00), 2000);
    // Real-number calculation takes the value truncated.
    assert_eq!(operate(5, 900, 0, 0xA02), 1000);
    // Operator 15 (and above) of the second operation is the editor's
    // "none": the value is the first operand. Angle (9) then takes the
    // two operands as X and Y, and the destination is not an input:
    // `121 [.., a, b, 0xF900]`.
    assert_eq!(operate(7, 0, 1, 0xF900), 900, "north: x 0, y 1");
    assert_eq!(operate(7, 1, 0, 0xF900), 0, "east");
    assert_eq!(operate(7, -1, 0, 0xF900), 1800, "west");
    assert_eq!(operate(7, -1, -1, 0xF900), 2250);
    assert_eq!(operate(7, 0, 0, 0xF900), 0, "the origin");
    assert_eq!(operate(7, 42, 99, 0xF000), 42, "no second operation");
    assert_eq!(operate(7, 42, 99, 0xA000), 42, "any operator above 9");
    assert_eq!(operate(5, 4, 0, 0xC02), 2000);
    // The other unary codes with the editor's "none" combine operator
    // (`0xF`) take the first operand alone, and the destination is not
    // an input either: Abs, sin, cos and the square root.
    assert_eq!(operate(5, -7, 99, 0xF800), 7, "abs");
    assert_eq!(operate(5, 900, 99, 0xFA00), 1000, "sin 90 degrees");
    assert_eq!(operate(5, 0, 99, 0xFB00), 1000, "cos 0");
    assert_eq!(operate(5, 4, 99, 0xFC00), 2000, "sqrt");
    // The real-number flag keeps the angle reading X and Y.
    assert_eq!(operate(7, 0, 1, 0xF902), 900, "real angle");
    assert_eq!(operate(7, -1, 0, 0xF902), 1800);
}

#[test]
fn angle_assignments_work_in_the_database_and_information_commands() {
    assert_eq!(assign(12, 0, 9), Some(3000));
    assert_eq!(assign(9, 1, 0), Some(0));
    assert_eq!(assign(9, -1, 0), Some(1800));
    assert_eq!(assign(13, 1, 0), None);
    assert_eq!(assign_variable(11, 0, 1800), Some(-1000));
    assert_eq!(assign_variable(13, 0, 0), None);
}

#[test]
fn variable_flags_clamp_compute_real_numbers_and_read_literals() {
    // 0x01: "Limit Result to ±999999" (CE 165 HP recovery).
    assert_eq!(operate(999_990, 20, 0, 0x101), 999_999);
    assert_eq!(operate(0, -5_000_000, 0, 0x001), -999_999);
    // 0x02: real numbers, truncated toward 0. CE 165 "Attack influence"
    // is C[34] *= Attack / 100; in integers 30 / 100 would be 0.
    assert_eq!(operate(50, 30, 100, 0x3302), 15);
    assert_eq!(operate(50, 30, 100, 0x3300), 0, "integer");
    assert_eq!(operate(-7, 2, 0, 0x0402), -3, "truncated toward 0");
    assert_eq!(operate(10, 1, 4, 0x1102), 7, "+= 1 - 4");
    // Assignment 5 in real numbers is the remainder (a game's
    // `121 [.., 4, 0, 1282]`); a divisor of 0 divides by 1.
    assert_eq!(operate(17, 5, 0, 0x0502), 2, "17 % 5");
    assert_eq!(operate(-7, 2, 0, 0x0502), -1, "sign of the dividend");
    assert_eq!(operate(17, 0, 0, 0x0502), 0, "% 0 acts as % 1");
    // 0x04 / 0x08: operands that look like references are numbers
    // (V1 = 6).
    assert_eq!(operate(0, 2_000_001, 0, 0x000), 6);
    assert_eq!(operate(0, 2_000_001, 0, 0x004), 2_000_001);
    assert_eq!(operate(0, 2, 2_000_001, 0x2000), 12);
    assert_eq!(operate(0, 2, 1_000_000, 0x2008), 2_000_000);
}

#[test]
fn variable_flags_read_and_write_through_references() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_002, 77);
    world.variables.set_int(SCOPE, 2_000_010, 2);
    world.variables.set_string(3_000_000, " 42 apples");
    let commands = [
        // CE 37 "Select an enemy group at random": the roll plus the
        // first reference names the variable, read through with 0x20.
        command(121, &[2_000_010, 2_000_000, 0, 0x104]),
        command(121, &[2_000_011, 2_000_010, 0, 0x20]),
        // CE 39: the leader's field reference, then *ref = 4 (0x10).
        command(121, &[2_000_012, 2_000_005, 0, 0x04]),
        command(121, &[2_000_012, 9, 0, 0x10]),
        // 0x40: b read through V10 (2000002 -> 77).
        command(121, &[2_000_013, 1, 2_000_010, 0x2040]),
        // A string variable reads as a number.
        command(121, &[2_000_014, 3_000_000, 1, 0x1000]),
        // An indirect value below 1,000,000 is an error: skipped.
        command(121, &[2_000_015, 5, 0, 0x20]),
        command(121, &[2_000_016, 0, 0, 0x10]),
    ];
    let world = run_to_end(&commands, world);
    let v = |n: i32| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!((v(10), v(11)), (2_000_002, 77));
    assert_eq!((v(12), v(5)), (2_000_005, 9));
    assert_eq!(v(13), 77);
    assert_eq!(v(14), 41);
    assert_eq!((v(15), v(16)), (0, 0));
}

#[test]
fn trailing_padding_after_the_flags_is_ignored() {
    // The editor pads the arguments with zeroes up to seven; the count is
    // read only under the range flag.
    let world = run_to_end(
        &[command(121, &[2_000_000, 42, 0, 0, 0, 0, 0])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 42);
}

#[test]
fn undecoded_variable_operations_change_nothing() {
    for flags in [0x0080, 0x0D00, 0x0D02, 0x20000] {
        assert_eq!(operate(10, 3, 1, flags), 10, "{flags:#x}");
    }
    assert_eq!(operate(10, 3, 1, 0x20), 10, "indirect below 1,000,000");
    let mut vars = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    let odd = command(121, &[1_100_000, 5, 0, 0x10000]);
    let negative = command(121, &[1_100_000, 5, 0, 0x10000, -1]);
    interpreter.start(SCOPE, &[odd, negative, command(121, &[1_600_000, 5, 0, 0])]);
    interpreter.resume(NONE, &mut vars);
    // Only the frame's command count moved (one per command and one
    // for the list end).
    assert_eq!(vars.variables.frame_commands, 5);
    vars.variables.frame_commands = 0;
    assert_eq!(vars, EventWorld::default());
}

#[test]
fn string_operations_assign_literals() {
    // Sample Game "Cook (Bakery)".
    let text = |s: &str| vec![WolfString::new(s)];
    let set = EventCommand {
        str_args: text("Eat here (Learn a skill)"),
        ..command(122, &[3_000_000, 0, 0])
    };
    let (mut interpreter, mut vars) = run(&[set]);
    interpreter.resume(NONE, &mut vars);
    assert_eq!(vars.variables.string(0), "Eat here (Learn a skill)");
    let clear = EventCommand {
        str_args: text(""),
        ..command(122, &[3_000_000, 0])
    };
    let append = |s: &str| EventCommand {
        str_args: text(s),
        ..command(122, &[3_000_000, 256])
    };
    interpreter.start(SCOPE, &[clear, append("x"), append("y")]);
    interpreter.resume(NONE, &mut vars);
    assert_eq!(vars.variables.string(0), "xy");
}

#[test]
fn a_source_two_that_names_no_string_variable_writes_the_error_text() {
    // A common event's `122` on a variable that holds a number:
    // `[S0, 2, 1600023]` where 1600023 holds a number.
    let (mut interpreter, mut world) = run(&[command(122, &[3_000_000, 2, 1_600_023])]);
    world.variables.set_int(SCOPE, 1_600_023, 100);
    world.variables.set_string(3_000_000, "old");
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.string(0), "<<\"ERROR\">>");
}

#[test]
fn keyboard_input_waits_for_the_host_and_appends_or_cancels() {
    // SampleMapA event 7 line 38: `[S0, 0x1003, 30]`, then a message.
    let input = command(122, &[3_000_000, 0x1003, 30]);
    let then = message("done");
    let (mut interpreter, mut world) = run(&[input.clone(), then.clone()]);
    world.variables.set_string(3_000_000, "old");
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(
        world.text_input.request(),
        Some(&TextInputRequest {
            max_chars: 30,
            initial: None,
            cancellable: true,
        })
    );
    assert_eq!(world.variables.string(0), "", "`=` stores the empty source");
    // Unanswered: the event waits.
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    world
        .text_input
        .answer(TextInputAnswer::Entered("Taro\u{1}".to_owned()));
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::ShowMessage("done".to_owned())),
        "the event goes on in the same turn"
    );
    assert_eq!(world.variables.string(0), "Taro");
    assert_eq!(world.text_input.request(), None);
    // `+=` with the initial text shown (0x2000), cancelled: the text
    // before stays.
    let append = command(122, &[3_000_000, 0x2103, 8]);
    let (mut interpreter, mut world) = run(&[append]);
    world.variables.set_string(3_000_000, "Hero");
    interpreter.resume(NONE, &mut world);
    let request = world.text_input.request().cloned();
    assert_eq!(
        request.map(|r| (r.initial, r.cancellable)),
        Some((Some("Hero".to_owned()), false))
    );
    world.text_input.answer(TextInputAnswer::Cancelled);
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.string(0), "Hero");
}

#[test]
fn system_string_68_mirrors_the_input_box_while_it_runs() {
    // Game.exe copies the box into system string 68 every frame
    // the event waits, the last text staying after the end.
    let input = command(122, &[3_000_000, 0x2003, 30]);
    let (mut interpreter, mut world) = run(&[input]);
    world.variables.set_string(3_000_000, "Ed");
    world.text_input.set_typed("ignored: no input open");
    assert_eq!(world.text_input.typed(), "");
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.text_input.typed(), "Ed", "the initial text (0x2000)");
    interpreter.resume(NONE, &mut world);
    let sys68 = |world: &EventWorld| {
        world
            .variables
            .system_string(SYSTEM_STRING_KEYBOARD_INPUT)
            .to_owned()
    };
    assert_eq!(sys68(&world), "Ed");
    world.text_input.set_typed("Edy");
    interpreter.resume(NONE, &mut world);
    assert_eq!(sys68(&world), "Edy");
    world
        .text_input
        .answer(TextInputAnswer::Entered("Edy".to_owned()));
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "Edy");
    assert_eq!(sys68(&world), "Edy");
}

#[test]
fn special_commands_answer_into_strings_and_numbers() {
    // SampleMapA event 19 (Taiga): `[S0, 0x40200, 0]`.
    let special = |dest: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0x40200, 0])
    };
    let lookup = "<<GET_COMMONEVENT_ID_FROM_NAME>>■Switch Pixel Movement";
    let (mut interpreter, mut world) = run(&[
        special(3_000_000, lookup),
        special(2_000_000, lookup),
        special(3_000_001, "<<GET_MAPEVENT_ID_FROM_NAME>>Taiga"),
        special(3_000_002, "<<GET_STRING_BYTE_COUNT>>abc"),
        special(3_000_003, "no command"),
    ]);
    world.common_events = CommonEvents::new(&[test_common_event(
        126,
        "■Switch Pixel Movement",
        0,
        0,
        None,
        vec![],
    )]);
    world.map_event_names = vec![(19, "Taiga".to_owned())];
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "126");
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 126, "atoi");
    assert_eq!(world.variables.string(1), "19");
    assert_eq!(world.variables.string(2), "3");
    assert_eq!(
        world.variables.string(3),
        "<<Error>> Missing \"<<\"\nno command"
    );
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn load_file_of_a_special_command_runs_it() {
    // A game's `122 [S0, 0x500, 0, 1]` names `<<MAKE_EVENT..>>`, which
    // answers the new event's ID; a command the engine does not know
    // answers nothing, and neither is skipped.
    let load = |dest: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0x500, 0, 1])
    };
    let (mut interpreter, mut world) = run(&[
        load(3_000_000, "<<MAKE_EVENT/X=3/Y=4>>"),
        load(3_000_001, "<<NOT_A_COMMAND>>x"),
    ]);
    world.variables.set_string(1, "stale");
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "999");
    assert_eq!(world.variables.string(1), "");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn speech_without_a_voice_leaves_its_text() {
    // SampleMapA event 23 (Voice Synth Witch): no speech host, so the
    // command's text stays in the variable, and nothing is skipped.
    let text = "<<MS_VOICE_PLAY/SPEED=1/VOL=100/VOICE=Microsoft Zira Desktop - English (United States)>>Hi there!";
    let speak = EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[3_000_000, 0x40200, 0])
    };
    let (mut interpreter, mut world) = run(&[speak]);
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), text);
    assert!(interpreter.take_unsupported().is_empty());
}

/// Files in memory.
#[derive(Default)]
struct MemoryFiles(std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>);

impl crate::string_command::StringHost for MemoryFiles {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(path).cloned()
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        self.0.borrow_mut().insert(path.to_owned(), bytes.to_vec());
        true
    }
}

/// A 6 x 3 floor of real tiles as a `MapInfo`: the hero on (0, 1) and
/// event 5, with a graphic, on (3, 1).
fn find_path_map() -> MapInfo {
    use crate::collision::MapCollision;
    use crate::contact::HalfPoint;
    use crate::map_info::{CharacterInfo, EventInfo};
    use crate::native_characters::LiveEvent;
    use crate::test_support::{map, tileset};
    let ground = [1u32; 18];
    let layout = map(6, 3, &[&ground]);
    let mut tiles = tileset(&[]);
    tiles.auto_tile_files = (1..=31)
        .map(|n| WolfString::new(format!("MapChip/Auto{n}.png")))
        .collect();
    let grid = MapCollision::new(&layout, &tiles).grid();
    let character = |x, y| CharacterInfo {
        position: HalfPoint::of_tile(x, y),
        ..CharacterInfo::default()
    };
    let mut npc = character(3, 1);
    npc.solid = true;
    npc.event = Some(EventInfo {
        id: 5,
        page: Some(0),
        trigger: 0,
        range: (0, 0),
        erased: false,
    });
    MapInfo {
        size: (6, 3),
        hero: character(0, 1),
        events: vec![npc],
        graphics: vec!["CharaChip/npc.png".to_owned()],
        looks: vec![LiveEvent::of_page(Some(0), None)],
        tile_size: 32,
        grid: std::sync::Arc::new(grid),
        ..MapInfo::default()
    }
}

#[test]
fn find_path_dir_answers_through_command_122() {
    // CE 40's form: the string command with the hidden-code flag 0x40200.
    let ask = |dest, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 262_656, 0])
    };
    let (mut interpreter, mut world) = run(&[
        ask(
            3_000_000,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=5/EY=1/LEN=1/EXE=20000/MOVE_EV=-999>>",
        ),
        ask(
            3_000_001,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=5/EY=1/POS/EXE=20000/MOVE_EV=-2>>",
        ),
        ask(
            3_000_002,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=3/EY=1/LEN=1/EXE=20000/MOVE_EV=-2>>",
        ),
        ask(3_000_003, "<<XY_FIND_PATH_DIR8/SX=0/SY=0/EX=1/EY=1>>"),
    ]);
    world.map_info = find_path_map();
    interpreter.resume(NONE, &mut world);
    // No mover: the NPC is ignored and the way is straight.
    assert_eq!(world.variables.string(0), "6");
    // The hero walks around the NPC on (3, 1) and still arrives.
    let route = world.variables.string(1).to_owned();
    assert!(
        route.starts_with("1,1/") && route.ends_with("5,1/END"),
        "{route}"
    );
    assert!(!route.contains("3,1/"), "{route}");
    // The NPC's own tile can be a destination (the 2x2 rule).
    assert_eq!(world.variables.string(2), "6");
    // The sibling command is read like the plain one.
    let skipped = interpreter.take_unsupported();
    assert_eq!(skipped.iter().map(|c| c.index).collect::<Vec<_>>(), []);
    assert_eq!(world.variables.string(3), "3/END");
}

#[test]
fn find_path_dir_stores_its_path_in_the_xy_array_it_names() {
    let ask = |dest, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 262_656, 0])
    };
    let assign = |dest, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0, 0])
    };
    let (mut interpreter, mut world) = run(&[
        ask(
            3_000_000,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=3/EY=1/POS/XY=4/MOVE_EV=-999>>",
        ),
        ask(
            3_000_001,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=2/EY=1/XYN=Route/MOVE_EV=-999>>",
        ),
        assign(
            3_000_002,
            "\\xy[4:0:0],\\xy[4:2:0],\\xy[4:2:1],\\xyN[Route:1:0],\\xyN[Route:1:1],\\xyN[4:0:0]",
        ),
        // A path that is not found leaves the array as it is.
        ask(
            3_000_003,
            "<<FIND_PATH_DIR8/v2/NO_LOOP/SX=0/SY=1/EX=99/EY=99/XY=4/MOVE_EV=-999>>",
        ),
    ]);
    world.map_info = find_path_map();
    interpreter.resume(NONE, &mut world);
    // The answers are the usual ones.
    assert_eq!(world.variables.string(0), "1,1/2,1/3,1/END");
    assert_eq!(world.variables.string(1), "66/END");
    // Array 4 holds the tiles; array "Route" the moves; the two
    // namespaces do not meet (`\xyN[4:..]` is a name, not array 4).
    assert_eq!(world.variables.string(2), "1,3,1,1,0,0");
    let numbered = world.databases.xy_arrays.numeric(4).expect("array 4");
    assert_eq!(numbered.column_count(), 3);
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!(numbered.get(2, 0), 3);
}

#[test]
fn files_load_into_and_save_from_string_variables() {
    let named = |op: i32, dest: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[dest, op, 0])
    };
    let files = Rc::new(MemoryFiles::default());
    let (mut interpreter, mut world) = run(&[
        named(0x600, 3_000_000, "Save/note.txt"),
        named(0x600, 3_000_000, "../escape.txt"),
        named(0x500, 3_000_001, "Save/note.txt"),
        named(0x500, 3_000_002, "Save/missing.txt"),
    ]);
    world.strings = StringServices::new(files.clone());
    world.variables.set_string(3_000_000, "line \\v[3]");
    world.variables.set_string(3_000_002, "kept");
    world.variables.set_int(SCOPE, 2_000_003, 7);
    interpreter.resume(NONE, &mut world);
    let stored = files.0.borrow();
    assert_eq!(
        stored.get("Save/note.txt").map(Vec::as_slice),
        Some(&b"line \\v[3]"[..])
    );
    assert!(!stored.contains_key("../escape.txt"), "refused");
    // Loading expands the value codes; a missing file changes nothing.
    assert_eq!(world.variables.string(1), "line 7");
    assert_eq!(world.variables.string(2), "kept");
    assert_eq!(
        world.variables.string(0),
        "line \\v[3]",
        "saving stores nothing"
    );
}

/// Folders in memory: each path lists its entries.
#[derive(Default)]
struct MemoryFolders {
    folders: std::collections::HashMap<String, Vec<String>>,
    files: std::collections::HashMap<String, Vec<u8>>,
}

impl crate::string_command::StringHost for MemoryFolders {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }

    fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        self.folders.get(folder_path).cloned()
    }
}

#[test]
fn folder_listings_join_the_names_and_flag_missing_folders() {
    // Game.exe: names joined by "\n"; an empty path, a path
    // that is no folder and a host that cannot list answer `<<ERROR>>`;
    // trailing slashes are trimmed; an empty folder lists as "".
    let named = |dest: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[dest, 0x700, 0])
    };
    let commands = [
        named(3_000_000, "Save/"),
        named(3_000_001, "Save\\\\"),
        named(3_000_002, "Empty"),
        named(3_000_003, "Missing"),
        named(3_000_004, ""),
        named(3_000_005, "/"),
    ];
    let mut host = MemoryFolders::default();
    host.folders.insert(
        "Save".to_owned(),
        vec!["a.sav".to_owned(), "b.sav".to_owned()],
    );
    host.folders.insert("Empty".to_owned(), Vec::new());
    let (mut interpreter, mut world) = run(&commands);
    world.strings = StringServices::new(Rc::new(host));
    for dest in 0..6 {
        world.variables.set_string(3_000_000 + dest, "stale");
    }
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "a.sav\nb.sav");
    assert_eq!(world.variables.string(1), "a.sav\nb.sav");
    assert_eq!(world.variables.string(2), "");
    assert_eq!(world.variables.string(3), "<<ERROR>>");
    assert_eq!(world.variables.string(4), "<<ERROR>>");
    assert_eq!(world.variables.string(5), "<<ERROR>>");
    assert!(interpreter.take_unsupported().is_empty());

    // Without a host nothing can be listed.
    let (mut interpreter, mut world) = run(&commands[..1]);
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "<<ERROR>>");
}

/// Command 122 Load File (`0x500`) of `file` into `S[0]`, which held
/// "original", with the adjusted version (system variable 114) `version`.
fn load_file_into_original(file: &str, version: i32) -> String {
    let load = EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[3_000_000, 0x500, 0])
    };
    let (mut interpreter, mut world) = run(&[load]);
    world.strings = StringServices::new(Rc::new(MemoryFolders::default()));
    world.variables.set_string(3_000_000, "original");
    world.variables.set_int(SCOPE, 9_000_114, version);
    interpreter.resume(NONE, &mut world);
    assert!(interpreter.take_unsupported().is_empty());
    world.variables.string(0).to_owned()
}

#[test]
fn load_file_empty_path_writes_no_file_at_every_version() {
    // Game.exe 3.735's handler tests the name before opening it and has
    // no version compare besides 340: the Game.dat version does not
    // matter (3730 would not be a version of this scale anyway: 3.730
    // is 373).
    for version in [330, 372, 373, 3729, 3730] {
        assert_eq!(
            load_file_into_original("", version),
            "<NoFile>",
            "{version}"
        );
    }
}

#[test]
fn load_file_missing_named_path_leaves_dest_unchanged_across_versions() {
    for version in [330, 373, 3729, 3730] {
        assert_eq!(
            load_file_into_original("nonexistent_file.txt", version),
            "original",
            "{version}"
        );
    }
}

#[test]
fn decrypting_loads_replace_the_destination_or_answer_no_file() {
    // Game.exe: the destination is not read first; a file
    // that cannot be opened answers `<NoFile>`.
    let named = |dest: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[dest, 0xe00, 0])
    };
    let mut host = MemoryFolders::default();
    host.files
        .insert("Save/note.txt".to_owned(), b"hello".to_vec());
    let (mut interpreter, mut world) =
        run(&[named(3_000_000, "Save/note.txt"), named(3_000_001, "gone")]);
    world.strings = StringServices::new(Rc::new(host));
    world.variables.set_string(3_000_000, "old");
    world.variables.set_string(3_000_001, "old");
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.variables.string(0), "hello");
    assert_eq!(world.variables.string(1), "<NoFile>");
    assert!(interpreter.take_unsupported().is_empty());
}

/// The frame command count after `commands` run to their end on a
/// store whose `S[0]` holds "abc" and whose host has "Save/note.txt".
fn frame_cost_of(commands: &[EventCommand]) -> (u32, u64) {
    let mut host = MemoryFolders::default();
    host.files
        .insert("Save/note.txt".to_owned(), b"hello".to_vec());
    let (mut interpreter, mut world) = run(commands);
    world.strings = StringServices::new(Rc::new(host));
    world.variables.set_string(3_000_000, "abc");
    interpreter.resume(NONE, &mut world);
    (world.variables.frame_commands, interpreter.executed())
}

/// A command 122 of `flags` over "Save/note.txt".
fn string_cost_op(flags: i32) -> EventCommand {
    string_op(3_000_000, flags, &["Save/note.txt"])
}

#[test]
fn plain_string_commands_cost_one_step_each() {
    // The step, the list end and the step that finds nothing left.
    assert_eq!(frame_cost_of(&[string_cost_op(0)]), (3, 3));
}

#[test]
fn file_and_regex_string_operations_cost_fifty_extra_steps() {
    // Game.exe adds 50 on Load File, Save to File, Load (Decrypt) and
    // the regex replace / extract forms (the last three are not
    // modelled, the cost is still charged).
    let (plain, _) = frame_cost_of(&[string_cost_op(0)]);
    for flags in [0x500, 0x600, 0xe00, 0x40400, 0x40500, 0x40600] {
        assert_eq!(
            frame_cost_of(&[string_cost_op(flags)]),
            (plain + 50, u64::from(plain) + 50),
            "flags {flags:#x}"
        );
    }
    // The other operations stay at one step.
    for flags in [0x100, 0x200, 0x900, 0x700] {
        assert_eq!(
            frame_cost_of(&[string_cost_op(flags)]).0,
            plain,
            "{flags:#x}"
        );
    }
}

#[test]
fn save_file_reads_cost_ten_extra_steps_like_writes() {
    let (empty, _) = frame_cost_of(&[]);
    let read = command(221, &[2_000_001, 3, 2_000_000, 0]);
    let write = command(222, &[2_000_001, 3, 2_000_000, 0]);
    assert_eq!(frame_cost_of(&[read]).0, empty + 1 + 10);
    assert_eq!(frame_cost_of(&[write]).0, empty + 1 + 10, "as a write");
}

#[test]
fn the_frame_count_is_what_system_variable_108_reads() {
    let mut world = EventWorld::default();
    assert_eq!(world.variables.system_var(108), 0);
    world.variables.frame_commands = 77;
    assert_eq!(world.variables.system_var(108), 77);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_108), 77);
}

#[test]
fn string_operations_expand_value_codes_first() {
    // Sample Game CE 179 "Enemy: Draw One" lines 197 / 203: C[7] holds
    // the enemy name, then becomes the picture text built around it.
    let text = |s: &str| vec![WolfString::new(s)];
    let name = EventCommand {
        str_args: text("Slime"),
        ..command(122, &[1_600_007, 0])
    };
    let label = EventCommand {
        str_args: text("\\-[1]<C>\\E\\f[\\cself[17]]\\cself[7]"),
        ..command(122, &[1_600_007, 0])
    };
    let hp = EventCommand {
        str_args: text("\n\\cself[8] \\font[1]\\cself[90]"),
        ..command(122, &[1_600_007, 256])
    };
    let hp_name = EventCommand {
        str_args: text("HP"),
        ..command(122, &[1_600_008, 0])
    };
    let body = vec![
        command(121, &[1_600_017, 12, 0, 0]),
        command(121, &[1_600_090, 35, 0, 0]),
        name,
        label,
        hp_name,
        hp,
    ];
    let events = vec![test_common_event(179, "enemy", 0, 0, None, body)];
    let world = run_to_end(&[command(210, &[500_179, 0])], world_with(events));
    assert_eq!(
        world.common_selves.get(179).map(|c| c.string(7)),
        Some("\\-[1]<C>\\E\\f[12]Slime\nHP \\font[1]35"),
        "value codes expanded, formatting codes kept"
    );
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
fn string_operations_copy_string_variables() {
    // CE 182 line 49 copies `C[5]` into `C[9]`; CE 188 line 11 keeps
    // the playing BGM's file (system string 33).
    let body = vec![
        command(122, &[1_600_009, 1, 1_600_005]),
        command(122, &[1_600_008, 1, 9_900_033]),
        command(122, &[1_600_008, 0x101, 3_000_000]),
        // A number is not read as a string: skipped.
        command(122, &[1_600_007, 1, 2_000_000]),
    ];
    let mut world = world_with(vec![test_common_event(182, "msg", 0, 1, None, body)]);
    world.variables.set_string(3_000_000, "!");
    world
        .variables
        .system_strings
        .insert(33, "BGM/Battle.mid".to_owned());
    world.variables.set_string(3_000_002, "Wolfarl attacks");
    // One string argument, by reference (`S[2]`), into `C[5]`.
    let call = command(210, &[500_182, 0x10, 3_000_002]);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[call]);
    interpreter.resume(NONE, &mut world);
    let cself = world.common_selves.get(182).unwrap();
    assert_eq!(cself.string(9), "Wolfarl attacks");
    assert_eq!(cself.string(8), "BGM/Battle.mid!");
    assert_eq!(cself.string(7), "");
    assert_eq!(interpreter.take_unsupported().len(), 1);
    // Remove All (CE 188 lines 236 / 237), again after each removal.
    let strip = |part: &str| EventCommand {
        str_args: vec![WolfString::new(part)],
        ..command(122, &[3_000_000, 0x800])
    };
    let world = run_to_end(
        &[strip("Data\\"), strip("Data/"), strip("")],
        with_s0("Data\\BGM/DaData/ta/Battle.mid"),
    );
    assert_eq!(world.variables.string(0), "BGM/Battle.mid");
    // System strings are not written by events.
    let world = run_to_end(&[command(122, &[9_900_033, 1, 3_000_000])], with_s0("x"));
    assert_eq!(world.variables.system_string(33), "");
}

/// Command 122 with flags `flags` on `S[0]`, a literal `texts`.
fn string_op(dest: i32, flags: i32, texts: &[&str]) -> EventCommand {
    EventCommand {
        str_args: texts.iter().map(|t| WolfString::new(*t)).collect(),
        ..command(122, &[dest, flags, 0])
    }
}

#[test]
fn string_operations_take_first_lines_and_characters() {
    // CE 70 line 333 / CE 186 line 362: `C[8]` takes the first line
    // cut off `C[7]` (`[dest, 0x301, src]`).
    let mut world = with_s0("Slime appeared!\r\nSlime B appeared!\nEnd");
    world.variables.set_string(3_000_001, "no break");
    let world = run_to_end(
        &[
            command(122, &[3_000_002, 0x301, 3_000_000]),
            command(122, &[3_000_003, 0x201, 3_000_000]),
            command(122, &[3_000_004, 0x301, 3_000_001]),
            command(122, &[3_000_005, 0x401, 3_000_004]),
        ],
        world,
    );
    let s = |n| world.variables.string(n).to_owned();
    // The `\r` before the break stays with the line.
    assert_eq!(s(2), "Slime appeared!\r");
    // Copy reads the cut source again: its next line, uncut.
    assert_eq!(s(3), "Slime B appeared!");
    assert_eq!(s(0), "Slime B appeared!\nEnd");
    // No line break: all of it, and the source is left empty; then its
    // first character is cut off in turn.
    assert_eq!(s(1), "");
    assert_eq!((s(5).as_str(), s(4).as_str()), ("n", "o break"));
    // First characters are whole UTF-8 characters.
    let world = run_to_end(
        &[command(122, &[3_000_001, 0x401, 3_000_000])],
        with_s0("ウルフ"),
    );
    assert_eq!(
        (world.variables.string(1), world.variables.string(0)),
        ("ウ", "ルフ")
    );
}

#[test]
fn cut_last_character_takes_the_last_character_off_the_source() {
    // A text-input loop's `122 [C8, 0x40101, C7]` takes the
    // last character of the typed text, a backspace.
    let mut world = with_s0("abc");
    world.variables.set_string(3_000_002, "");
    let world = run_to_end(
        &[
            command(122, &[3_000_001, 0x40101, 3_000_000]),
            command(122, &[3_000_003, 0x40101, 3_000_002]),
        ],
        world,
    );
    let s = |n| world.variables.string(n).to_owned();
    assert_eq!((s(1).as_str(), s(0).as_str()), ("c", "ab"));
    // An empty source gives an empty character and stays empty.
    assert_eq!((s(3).as_str(), s(2).as_str()), ("", ""));
    // The last character is a whole UTF-8 character.
    let world = run_to_end(
        &[command(122, &[3_000_001, 0x40101, 3_000_000])],
        with_s0("ウルフ"),
    );
    assert_eq!(
        (world.variables.string(1), world.variables.string(0)),
        ("フ", "ウル")
    );
}

#[test]
fn string_operations_replace_and_cut_around_a_text() {
    // CE 101 / 184 / 186 line 35: the typed `\n` becomes a line break
    // (`0x900`, the replacement in `str_args[1]`).
    let world = run_to_end(
        &[string_op(3_000_000, 0x900, &["\\n", "\n"])],
        with_s0("Line 1\\nLine 2\\n"),
    );
    assert_eq!(world.variables.string(0), "Line 1\nLine 2\n");
    // The search goes on past the text put in, so it cannot loop.
    let world = run_to_end(&[string_op(3_000_000, 0x900, &["a", "aa"])], with_s0("aba"));
    assert_eq!(world.variables.string(0), "aabaa");
    // Cut Up To / Cut After: the text before / after the first match.
    let cut = |flags, part: &str| {
        run_to_end(
            &[string_op(3_000_000, flags, &[part])],
            with_s0("key=value=2"),
        )
        .variables
        .string(0)
        .to_owned()
    };
    assert_eq!(cut(0xA00, "="), "key");
    assert_eq!(cut(0xB00, "="), "value=2");
    assert_eq!(cut(0xA00, "?"), "<<NotFound>>");
    assert_eq!(cut(0xB00, "?"), "<<NotFound>>");
}

#[test]
fn string_operations_follow_variables_and_fill_numbers() {
    // Source 2: V[0] names the string variable to read;
    // flag 0x10: V[1] names the destination.
    let mut world = with_s0("from S0");
    world.variables.set_int(SCOPE, 2_000_000, 3_000_000);
    world.variables.set_int(SCOPE, 2_000_001, 3_000_004);
    world.variables.set_string(3_000_002, "direct");
    let world = run_to_end(
        &[
            command(122, &[3_000_003, 2, 2_000_000]),
            command(122, &[2_000_001, 0x12, 3_000_002]),
            // A number destination takes the text read with `atoi`.
            string_op(2_000_005, 0, &[" -42 apples"]),
        ],
        world,
    );
    assert_eq!(world.variables.string(3), "from S0");
    assert_eq!(world.variables.string(4), "direct");
    assert_eq!(world.variables.get_int(SCOPE, 2_000_005), -42);
}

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

/// A string condition on its own: case 1 says "yes", the else case
/// "no".
fn string_branch(header: i32, args: &[i32], literals: &[&str]) -> Vec<EventCommand> {
    let mut int_args = vec![header];
    int_args.extend_from_slice(args);
    vec![
        EventCommand {
            str_args: literals.iter().map(|s| WolfString::new(*s)).collect(),
            ..command(112, &int_args)
        },
        command(401, &[1]),
        at(1, message("yes")),
        command(420, &[0]),
        at(1, message("no")),
        command(499, &[]),
    ]
}

/// The world with string variable `S[0]` set to `text`.
fn with_s0(text: &str) -> EventWorld {
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_000, text);
    world
}

#[test]
fn string_conditions_compare_with_each_operator() {
    // Operator in bits 28..32, `S[0]` against a literal.
    let test = |op: i32, literal: &str| {
        let branch = string_branch(0x11, &[(op << 28) | 3_000_000], &[literal]);
        messages_with(&branch, with_s0("Wolf RPG")) == ["yes"]
    };
    assert!(test(0, "Wolf RPG") && !test(0, "Wolf"));
    assert!(test(1, "Wolf") && !test(1, "Wolf RPG"));
    assert!(test(2, "f R") && !test(2, "wolf"));
    assert!(test(3, "Wolf") && !test(3, "RPG"));
    assert!(test(4, "Editor") && !test(4, "RPG"));
    assert!(test(5, "RPG") && !test(5, "Wolf"));
    // An empty literal is in every string (`find("")` is 0).
    assert!(test(2, "") && test(3, "") && test(5, "") && !test(4, ""));
}

#[test]
fn string_conditions_run_the_first_case_that_holds() {
    // Sample Game CE 94 line 370: `C[7] != ""`, then `C[7] == ""`.
    let commands = [
        EventCommand {
            str_args: vec![WolfString::new(""), WolfString::new("")],
            ..command(112, &[2, 0x1000_0000 | 1_600_007, 1_600_007])
        },
        command(401, &[1]),
        at(1, message("named")),
        command(401, &[2]),
        at(1, message("unnamed")),
        command(499, &[]),
    ];
    let call = |name: &str| {
        let mut body = vec![EventCommand {
            str_args: vec![WolfString::new(name)],
            ..command(122, &[1_600_007, 0])
        }];
        body.extend(commands.iter().cloned());
        let mut world = world_with(vec![test_common_event(94, "ce", 0, 0, None, body)]);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(210, &[500_094, 0])]);
        messages(&mut interpreter, &mut world)
    };
    assert_eq!(call("Wolfarl"), ["named"]);
    assert_eq!(call(""), ["unnamed"]);
    // Sample Game CE 80 line 28: `C[9] != ""` without else, in a map
    // event, whose `C[9]` reads as no string: skipped, no case runs.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &string_branch(1, &[0x1000_0000 | 1_600_009], &[""]));
    let mut world = EventWorld::default();
    assert!(messages(&mut interpreter, &mut world).is_empty());
    assert_eq!(interpreter.take_unsupported().len(), 1);
    // Else flag: no condition holds.
    assert_eq!(
        messages_with(&string_branch(0x11, &[3_000_000], &["x"]), with_s0("y")),
        ["no"]
    );
    // Neither holds nor else: straight past the end.
    assert!(messages_with(&string_branch(1, &[3_000_000], &["x"]), with_s0("y")).is_empty());
}

#[test]
fn string_conditions_expand_the_right_side_only() {
    let mut world = with_s0("\\v[0]");
    world.variables.set_int(SCOPE, 2_000_000, 7);
    world.variables.set_string(3_000_001, "\\v[0]");
    // The literal expands to "7"; `S[0]` is compared as it is.
    let literal = string_branch(0x11, &[3_000_000], &["\\v[0]"]);
    assert_eq!(messages_with(&literal, world.clone()), ["no"]);
    world.variables.set_string(3_000_000, "7");
    assert_eq!(messages_with(&literal, world.clone()), ["yes"]);
    // So is a right side read from a variable (bits 24..28 set, the
    // reference in `int_args[count + 1 + i]`).
    let variable = string_branch(0x11, &[0x0100_0000 | 3_000_000, 3_000_001], &[""]);
    assert_eq!(messages_with(&variable, world), ["yes"]);
}

/// `S[0] = text` tested by one operator-6 condition against `pattern`,
/// with the else case.
fn regex_holds(text: &str, pattern: &str) -> bool {
    let branch = string_branch(0x11, &[0x6000_0000 | 3_000_000], &[pattern]);
    messages_with(&branch, with_s0(text)) == ["yes"]
}

#[test]
fn regex_string_conditions_match_the_whole_string() {
    // `std::regex_match` (`_Full` set): the whole left side.
    assert!(regex_holds("Wolf", "W.*") && !regex_holds("Wolf", "ol"));
    assert!(regex_holds("Wolf", "Wolf|RPG") && !regex_holds("Wolf RPG", "Wolf|RPG"));
    assert!(regex_holds("Wolf", "^Wolf$") && !regex_holds("Wolfarl", "^Wolf$"));
    // Character classes and counts.
    assert!(regex_holds("2024", r"\d+") && !regex_holds("20a4", r"\d+"));
    assert!(regex_holds("Wolf", "[A-Z][a-z]{3}") && !regex_holds("wolf", "[A-Z][a-z]{3}"));
    // Characters, not Shift-JIS bytes (`std::wregex` on widened text).
    assert!(regex_holds("ウルフ", ".{3}") && regex_holds("ウルフRPG", "ウルフ.*"));
    // An empty pattern matches only an empty string.
    assert!(regex_holds("", "") && !regex_holds("Wolf", ""));
}

#[test]
fn invalid_regex_patterns_do_not_hold() {
    // `regex_error` is caught: the condition does not
    // hold and the next one is tested.
    for pattern in ["(Wolf", "Wolf)", "[W", "*W", r"W\"] {
        assert!(!regex_holds("Wolf", pattern), "{pattern}");
    }
    // Wrapping must not repair an unbalanced pattern.
    assert!(!regex_holds("a", "a)|(b"));
    // Not supported by the `regex` crate: does not hold either.
    assert!(!regex_holds("aa", r"(a)\1"));
    let mut next = string_branch(2, &[0x6000_0000 | 3_000_000, 3_000_000], &["(Wolf", "Wolf"]);
    next.insert(3, command(401, &[2]));
    next.insert(4, at(1, message("second")));
    assert_eq!(messages_with(&next, with_s0("Wolf")), ["second"]);
}

#[test]
fn regex_patterns_expand_only_bracketed_values() {
    // `<<\v[0]>>` becomes V[0]; `\d` stays a class.
    let mut world = with_s0("37");
    world.variables.set_int(SCOPE, 2_000_000, 7);
    let literal = string_branch(0x11, &[0x6000_0000 | 3_000_000], &[r"\d<<\v[0]>>"]);
    assert_eq!(messages_with(&literal, world.clone()), ["yes"]);
    world.variables.set_string(3_000_000, "38");
    assert_eq!(messages_with(&literal, world.clone()), ["no"]);
    // A right side read from a string variable is read the same way.
    world.variables.set_string(3_000_001, r"3<<\v[0]>>");
    world.variables.set_string(3_000_000, "37");
    let variable = string_branch(0x11, &[0x6100_0000 | 3_000_000, 3_000_001], &[""]);
    assert_eq!(messages_with(&variable, world), ["yes"]);
}

#[test]
fn string_operators_above_six_are_skipped() {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &string_branch(0x11, &[0x7000_0000 | 3_000_000], &["W"]),
    );
    let mut world = with_s0("Wolf");
    assert!(messages(&mut interpreter, &mut world).is_empty());
    let skipped = interpreter.take_unsupported();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].opcode, 112);
}

/// Sample Game "Innkeeper": a message, then two choices; cancel acts as
/// the second ("Do nothing", header `0x32`).
fn innkeeper() -> Vec<EventCommand> {
    vec![
        message("Welcome!"),
        choices(0x32, &["Full recovery", "Do nothing"]),
        command(401, &[2]),
        at(1, message("A full recovery it is!")),
        command(401, &[3]),
        at(1, command(0, &[])),
        command(499, &[]),
        message("Bye"),
    ]
}

#[test]
fn choices_open_with_the_message_before_them() {
    // the 101 sets the 102 after it up at once.
    let (mut interpreter, mut vars) = run(&innkeeper());
    let signal = interpreter.resume(NONE, &mut vars);
    assert_eq!(
        signal,
        Some(InterpreterSignal::ShowChoices {
            choices: vec!["Full recovery".to_owned(), "Do nothing".to_owned()],
            cancel: ChoiceCancel::AsChoice(1),
        })
    );
    assert_eq!(
        interpreter.message(),
        Some("Welcome!"),
        "shown with the choices"
    );
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
    assert_eq!(interpreter.resume(NONE, &mut vars), None);
    // The cursor wraps both ways.
    interpreter.resume(UP, &mut vars);
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(1));
    interpreter.resume(DOWN, &mut vars);
    assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
    let picked = interpreter.resume(ControlInput::CONFIRM, &mut vars);
    assert_eq!(picked, shown("A full recovery it is!"));
    assert!(interpreter.choices().is_none());
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut vars),
        shown("Bye")
    );
}

/// Runs the typewriter of the message above an open choice window to
/// its end, as the runner's ticks do.
fn finish_typing(interpreter: &mut EventInterpreter, world: &EventWorld) {
    for _ in 0..100 {
        if interpreter
            .shown_message()
            .is_none_or(crate::message::ShownMessage::is_complete)
        {
            return;
        }
        interpreter.answer_prompt(NONE, world);
    }
    panic!("the message does not finish typing");
}

#[test]
fn the_choice_window_reads_no_keys_until_the_message_is_all_shown() {
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(NONE, &mut world);
    // "Welcome!" shows 4 characters a frame.
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    assert_eq!(cursor(&interpreter), Some(0), "still typing");
    assert!(interpreter.choices().is_some());
    finish_typing(&mut interpreter, &world);
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    assert_eq!(cursor(&interpreter), Some(1), "typed out");
    assert!(interpreter.answer_prompt(ControlInput::CONFIRM, &world));
    assert!(interpreter.choices().is_none());
    assert_eq!(interpreter.message(), None, "the answer closes it");
}

#[test]
fn cancel_follows_the_prompt_rule() {
    // 0x32: cancel = the second choice.
    let (mut interpreter, mut vars) = run(&innkeeper());
    interpreter.resume(NONE, &mut vars);
    assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("Bye"));

    // 0x02: cancel runs the 421 case (Sample Game "Yuichi").
    let branch = [
        choices(0x02, &["Give Tasty Bread", "Some other time"]),
        command(401, &[2]),
        at(1, message("Yaaay!")),
        command(401, &[3]),
        command(421, &[0]),
        at(1, message("cancelled")),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&branch);
    assert!(matches!(
        interpreter.resume(NONE, &mut vars),
        Some(InterpreterSignal::ShowChoices {
            cancel: ChoiceCancel::Branch,
            ..
        })
    ));
    assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("cancelled"));

    // 0x13: cancel is ignored (Sample Game title menu).
    let menu = [
        choices(0x13, &["<C>Start", "<C>Continue", "<C>Quit"]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&menu);
    interpreter.resume(NONE, &mut vars);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(
        options,
        Some(vec![
            "<C>Start".into(),
            "<C>Continue".into(),
            "<C>Quit".into()
        ])
    );
    assert_eq!(interpreter.resume(CANCEL, &mut vars), None);
    assert!(interpreter.choices().is_some());
}

/// `four` as the 4-dir wait code with key repeat, nothing pressed.
fn four(direction: Direction) -> ControlInput {
    ControlInput {
        wait: WaitCodes {
            four: Some(direction),
            ..WaitCodes::NONE
        },
        ..NONE
    }
}

/// A choice over `options` opened with system variable 7 at `initial`:
/// the cursor it opens on, and the variable afterwards.
fn open_choice(initial: i32, options: &[&str]) -> (Option<usize>, i32) {
    let header = i32::try_from(options.len()).unwrap();
    let (mut interpreter, mut world) = run(&[choices(header, options)]);
    world.variables.system.insert(7, initial);
    interpreter.resume(NONE, &mut world);
    let cursor = interpreter.choices().map(|prompt| prompt.cursor);
    (cursor, world.variables.system_var(7))
}

#[test]
fn system_variable_7_is_a_one_shot_initial_cursor() {
    // the cursor takes it and the slot goes back to 0.
    let three = ["NEW GAME", "CONTINUE", "GALLERY"];
    assert_eq!(open_choice(0, &three), (Some(0), 0));
    assert_eq!(open_choice(1, &three), (Some(1), 0));
    assert_eq!(open_choice(2, &three), (Some(2), 0));
    // Past the last option it sits on the last one, below 0 on the first.
    assert_eq!(open_choice(99, &three), (Some(2), 0));
    assert_eq!(open_choice(-5, &three), (Some(0), 0));
}

#[test]
fn the_initial_cursor_skips_empty_choices_and_wraps() {
    // Blank choices are disabled options: the cursor moves on to the next
    // enabled one, wrapping, and counts only the shown choices.
    let gap = ["", "Two", "", "Four"];
    assert_eq!(open_choice(0, &gap).0, Some(0), "0 -> Two");
    assert_eq!(open_choice(1, &gap).0, Some(0));
    assert_eq!(open_choice(2, &gap).0, Some(1), "2 -> Four");
    assert_eq!(open_choice(3, &gap).0, Some(1));
    let trailing = ["One", "Two", ""];
    assert_eq!(open_choice(2, &trailing).0, Some(0), "2 wraps to One");
}

#[test]
fn the_initial_cursor_is_consumed_even_without_a_shown_choice() {
    assert_eq!(open_choice(1, &["", ""]), (None, 0));
}

#[test]
fn the_next_choice_opens_on_the_first_row_again() {
    let (mut interpreter, mut world) = run(&[
        choices(2, &["One", "Two"]),
        command(401, &[1]),
        command(499, &[]),
        choices(2, &["One", "Two"]),
    ]);
    world.variables.system.insert(7, 1);
    interpreter.resume(NONE, &mut world);
    assert_eq!(cursor(&interpreter), Some(1));
    // Confirming goes on into the second choice.
    interpreter.resume(ControlInput::CONFIRM, &mut world);
    assert_eq!(cursor(&interpreter), Some(0));
}

/// The innkeeper's prompt open, with SE list rows 0 / 1 for system
/// variables `confirm`, `cursor` and `cancel` (17 / 18 / 19).
fn innkeeper_prompt(sounds: [(u32, i32); 3]) -> (EventInterpreter, EventWorld) {
    let (mut interpreter, mut world) = run(&innkeeper());
    world.databases.system = Some(crate::test_support::test_system_database());
    for (n, row) in sounds {
        world.variables.system.insert(n, row);
    }
    interpreter.resume(NONE, &mut world);
    finish_typing(&mut interpreter, &world);
    assert!(interpreter.choices().is_some());
    (interpreter, world)
}

fn cursor(interpreter: &EventInterpreter) -> Option<usize> {
    interpreter.choices().map(|p| p.cursor)
}

fn sound_files(interpreter: &mut EventInterpreter) -> Vec<String> {
    interpreter
        .take_sounds()
        .into_iter()
        .map(|s| s.file)
        .collect()
}

#[test]
fn choice_cursors_follow_the_repeating_4_dir_code() {
    // The cursor reads the repeating 4-dir code, which the
    // key repeat sets on the frames a held key repeats, not the raw
    // presses.
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(NONE, &mut world);
    finish_typing(&mut interpreter, &world);
    let repeated_down = four(Direction::Down);
    assert_eq!(interpreter.resume(repeated_down, &mut world), None);
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(repeated_down, &world));
    assert_eq!(cursor(&interpreter), Some(0), "wraps");
    assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
    assert_eq!(cursor(&interpreter), Some(1), "wraps back");
    // A press the code does not read moves nothing; left and right
    // neither.
    let raw_only = ControlInput {
        wait: WaitCodes::NONE,
        ..DOWN
    };
    assert!(!interpreter.answer_prompt(raw_only, &world));
    assert!(!interpreter.answer_prompt(four(Direction::Left), &world));
    assert_eq!(cursor(&interpreter), Some(1));
}

#[test]
fn choice_cursors_keep_off_the_keys_command_126_disables() {
    // the "Key
    // Input" table gates up, down, confirm and cancel.
    let (mut interpreter, mut world) = run(&innkeeper());
    interpreter.resume(NONE, &mut world);
    finish_typing(&mut interpreter, &world);
    world.key_permissions.key_input.up = false;
    world.key_permissions.key_input.confirm = false;
    world.key_permissions.key_input.cancel = false;
    assert_eq!(interpreter.resume(UP, &mut world), None);
    assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
    assert_eq!(cursor(&interpreter), Some(0), "up is disabled");
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    assert_eq!(cursor(&interpreter), Some(1), "down is not");
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert!(!interpreter.answer_prompt(CANCEL, &world));
    world.key_permissions.key_input.down = false;
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    assert_eq!(cursor(&interpreter), Some(1));
    // Below version 3.63 the
    // window lets every key through.
    world.choice_ignores_key_input = true;
    assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert!(interpreter.answer_prompt(ControlInput::CONFIRM, &world));
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        shown("A full recovery it is!")
    );
}

#[test]
fn choices_play_the_sounds_of_system_variables_17_to_19() {
    // 18 on each move, 17 on confirm,
    // 19 on cancel: SE list rows, centered
    // on channel -1.
    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    let sounds = interpreter.take_sounds();
    assert_eq!(
        sounds,
        [SoundEffect {
            channel: -1,
            ..SoundEffect::from_percents("SystemFile/SE_Cursor.ogg".into(), 50, 120, 0.0)
        }]
    );
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut world),
        shown("Bye"),
        "\"Do nothing\" picked"
    );
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);

    let (mut interpreter, world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    assert!(interpreter.answer_prompt(CANCEL, &world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);

    // A single choice still plays 18 when the cursor stays on it.
    let single = [choices(0x01, &["Only"]), command(499, &[])];
    let (mut interpreter, mut world) = run(&single);
    world.databases.system = Some(crate::test_support::test_system_database());
    world.variables.system.insert(18, 1);
    interpreter.resume(NONE, &mut world);
    assert!(!interpreter.answer_prompt(four(Direction::Up), &world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
}

#[test]
fn choices_play_nothing_for_negative_or_missing_rows() {
    // 17..=19 start at -1, and a negative row
    // plays nothing; nor does a row the list lacks.
    let (mut interpreter, world) = innkeeper_prompt([(17, -1), (18, -5), (19, 9)]);
    assert_eq!(world.variables.system_var(17), -1);
    assert!(!interpreter.answer_prompt(four(Direction::Down), &world));
    assert!(interpreter.answer_prompt(CANCEL, &world));
    assert!(interpreter.take_sounds().is_empty());
    let unset = VariableStore::default();
    assert_eq!([17, 18, 19].map(|n| unset.system_var(n)), [-1; 3]);
}

#[test]
fn choices_move_before_confirm_and_cancel_wins_the_same_frame() {
    // up / down first, then confirm on the new
    // cursor, then cancel, which overrides a confirm of the same frame.
    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 0)]);
    let down_and_confirm = ControlInput {
        wait: four(Direction::Down).wait,
        ..ControlInput::CONFIRM
    };
    assert!(interpreter.answer_prompt(down_and_confirm, &world));
    assert_eq!(
        sound_files(&mut interpreter),
        ["SystemFile/SE_Cursor.ogg", "SystemFile/SE_Enter.ogg"]
    );
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));

    let (mut interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    let both = ControlInput::press(InputSnapshot {
        action: true,
        cancel: true,
        ..InputSnapshot::NONE
    });
    assert!(interpreter.answer_prompt(both, &world));
    assert_eq!(
        sound_files(&mut interpreter),
        ["SystemFile/SE_Enter.ogg", "SystemFile/SE_Cursor.ogg"]
    );
    // The cancel picks the second choice, "Do nothing".
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));
}

/// A pointer at `(x, y)` with the buttons pressed this tick.
fn pointer(x: i32, y: i32, left: bool, right: bool) -> ControlInput {
    ControlInput::press(InputSnapshot {
        mouse: crate::input::MouseState {
            x,
            y,
            left,
            right,
            middle: false,
            wheel: 0,
            ..crate::input::MouseState::NONE
        },
        ..InputSnapshot::NONE
    })
}

/// Two rows 22 pixels apart, 16 tall: row 0 holds `y` 48..=68 at
/// `x = 140`, row 1 holds 70..=90.
fn two_rows() -> crate::choice_hit::ChoiceHitLayout {
    use crate::choice_hit::{ChoiceHitForm, ChoiceHitLayout, ChoiceHitRow};
    ChoiceHitLayout {
        form: ChoiceHitForm::Modern,
        x: 100,
        y: 50,
        width: 80,
        rows: (0..2)
            .map(|option| ChoiceHitRow {
                option,
                offset: 22 * i32::try_from(option).unwrap(),
                height: 16,
            })
            .collect(),
    }
}

const ROW_0: (i32, i32) = (140, 58);
const ROW_1: (i32, i32) = (140, 80);
const OFF_ROWS: (i32, i32) = (10, 10);

/// The innkeeper's prompt with the mouse allowed or not, the rows laid
/// out, and the confirm sound `SE_Enter`, the cursor and cancel
/// sounds `SE_Cursor`.
fn mouse_prompt(allow: i32) -> (EventInterpreter, EventWorld) {
    let (interpreter, mut world) = innkeeper_prompt([(17, 0), (18, 1), (19, 1)]);
    world
        .variables
        .system
        .insert(crate::system_info::SYSTEM_ALLOW_MOUSE_ON_WINDOWS, allow);
    world.choice_hit = Some(two_rows());
    (interpreter, world)
}

#[test]
fn the_windows_ignore_the_mouse_while_system_variable_73_is_0() {
    let (mut interpreter, world) = mouse_prompt(0);
    assert_eq!(world.variables.system_var(73), 0, "the boot value");
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(0), "no hover");
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
    assert_eq!(cursor(&interpreter), Some(0));
    assert!(interpreter.take_sounds().is_empty());
}

#[test]
fn hovering_a_row_moves_the_cursor_without_a_sound() {
    let (mut interpreter, world) = mouse_prompt(1);
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(interpreter.take_sounds().is_empty(), "a hover is silent");
    // Past every row the cursor stays where it was.
    assert!(!interpreter.answer_prompt(pointer(OFF_ROWS.0, OFF_ROWS.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn a_left_click_answers_the_hovered_row_with_the_confirm_sound() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));

    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, true, false), &world));
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        shown("A full recovery it is!")
    );
}

#[test]
fn a_click_past_every_row_answers_the_current_row() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(pointer(OFF_ROWS.0, OFF_ROWS.1, true, false), &world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        shown("A full recovery it is!"),
        "the cursor was on the first row"
    );
}

#[test]
fn a_right_click_takes_the_cancel_case_with_the_cancel_sound() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    assert!(interpreter.answer_prompt(pointer(ROW_0.0, ROW_0.1, false, true), &world));
    // The hover moved the cursor, silently; the sound is 19's.
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Cursor.ogg"]);
    // The innkeeper's cancel picks "Do nothing".
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Bye"));
}

#[test]
fn a_right_click_does_nothing_without_a_cancel_case() {
    let prompt = [choices(0x12, &["One", "Two"]), command(499, &[])];
    let (mut interpreter, mut world) = run(&prompt);
    world.databases.system = Some(crate::test_support::test_system_database());
    world.variables.system.insert(19, 1);
    world.variables.system.insert(73, 1);
    world.choice_hit = Some(two_rows());
    interpreter.resume(NONE, &mut world);
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
    assert!(interpreter.take_sounds().is_empty());
    assert_eq!(cursor(&interpreter), Some(1), "the hover still moved it");
}

#[test]
fn a_row_without_height_is_never_hovered() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    if let Some(layout) = &mut world.choice_hit {
        layout.rows[1].height = 0;
    }
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn without_a_layout_the_mouse_cannot_hover() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.choice_hit = None;
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(0));
}

#[test]
fn the_mouse_permission_gates_the_clicks_from_version_363() {
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.key_permissions.key_input.mouse = false;
    // Hovering is not a click.
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, false), &world));
    assert_eq!(cursor(&interpreter), Some(1));
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
    assert!(!interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
    assert!(interpreter.take_sounds().is_empty());
    // Below version 363 the table is not read.
    world.choice_ignores_key_input = true;
    assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, true, false), &world));
    assert_eq!(sound_files(&mut interpreter), ["SystemFile/SE_Enter.ogg"]);
    // And with the permission on, 363 answers.
    let (mut interpreter, mut world) = mouse_prompt(1);
    world.choice_ignores_key_input = false;
    assert!(interpreter.answer_prompt(pointer(ROW_1.0, ROW_1.1, false, true), &world));
}

#[test]
fn a_left_click_releases_a_bang_hold_and_closes_a_shown_message() {
    let (mut interpreter, mut world) = run(&[message("Wait\\!for it")]);
    interpreter.resume(NONE, &mut world);
    for _ in 0..40 {
        interpreter.answer_prompt(NONE, &world);
    }
    let held = |interpreter: &EventInterpreter| {
        interpreter
            .shown_message()
            .is_some_and(|m| m.awaits_confirm())
    };
    assert!(held(&interpreter), "the `\\!` holds the text");
    // Variable 73 at 0: the click is not read.
    assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
    assert!(held(&interpreter));
    world.variables.system.insert(73, 1);
    // The right click is not read by the message window; the left click
    // needs no hit test.
    assert!(!interpreter.answer_prompt(pointer(3, 4, false, true), &world));
    assert!(held(&interpreter));
    assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
    assert!(!held(&interpreter), "released");
    finish_typing(&mut interpreter, &world);
    assert!(!interpreter.answer_prompt(pointer(3, 4, false, true), &world));
    world.variables.system.insert(73, 0);
    assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
    world.variables.system.insert(73, 1);
    assert!(interpreter.answer_prompt(pointer(3, 4, true, false), &world));
    assert_eq!(interpreter.shown_message(), None, "closed");
}

#[test]
fn a_click_releases_a_bang_hold_above_the_choices() {
    let commands = [
        message("Pick\\!one of the two choices below, please"),
        choices(0x12, &["One", "Two"]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.variables.system.insert(73, 1);
    interpreter.resume(NONE, &mut world);
    for _ in 0..40 {
        interpreter.answer_prompt(NONE, &world);
    }
    assert!(interpreter.shown_message().unwrap().awaits_confirm());
    assert!(!interpreter.answer_prompt(pointer(3, 4, true, false), &world));
    assert!(!interpreter.shown_message().unwrap().awaits_confirm());
    assert!(interpreter.choices().is_some(), "the click did not answer");
}

#[test]
fn choices_keep_their_alignment_tags() {
    // The Title menu's "<C>Start" rows: the window places a row
    // by its tag, so the choice keeps it; left is the default and stays
    // untagged. A tag over blank text is still blank.
    let prompt = [
        choices(0x04, &["<C>Start", "<R>Quit", "<L>Load", "<C>"]),
        command(401, &[2]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(NONE, &mut vars);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(
        options,
        Some(vec![
            "<C>Start".to_owned(),
            "<R>Quit".to_owned(),
            "Load".to_owned()
        ])
    );
}

#[test]
fn choices_keep_their_color_codes_beside_the_plain_text() {
    // a v2.x Wolf game's title: the third row is `\c[\self[6]]GALLERY`, self variable 6 set from the
    // gallery flag. The text shown is the plain word; the color is kept for the window, from
    // the character the code stands before.
    let prompt = [
        choices(
            0x03,
            &["<C>Start", "\\c[2]<C>Load", "\\c[\\self[6]]GALLERY"],
        ),
        command(401, &[2]),
        command(401, &[3]),
        command(401, &[4]),
        command(499, &[]),
    ];
    let open = |flag: i32| {
        let (mut interpreter, mut vars) = run(&prompt);
        vars.variables.set_int(SCOPE, 1_100_006, flag);
        interpreter.resume(NONE, &mut vars);
        interpreter.choices().cloned().unwrap()
    };
    for flag in [0, 5] {
        let shown = open(flag);
        assert_eq!(shown.options, ["<C>Start", "<C>Load", "GALLERY"]);
        assert_eq!(shown.colors[0], []);
        assert_eq!(shown.colors[1], [ChoiceColor { from: 0, row: 2 }]);
        assert_eq!(shown.colors[2], [ChoiceColor { from: 0, row: flag }]);
    }
}

#[test]
fn a_color_code_in_the_middle_of_a_choice_starts_at_the_next_character() {
    let prompt = [choices(0x01, &["ab\\c[3]cd\\c[0]e"]), command(499, &[])];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(NONE, &mut vars);
    let shown = interpreter.choices().unwrap();
    assert_eq!(shown.options, ["abcde"]);
    assert_eq!(
        shown.colors[0],
        [
            ChoiceColor { from: 2, row: 3 },
            ChoiceColor { from: 4, row: 0 }
        ]
    );
}

#[test]
fn a_choice_is_resolved_when_it_opens_not_when_a_variable_changes() {
    // As the message window's text: the choice command keeps its text as written, the prompt
    // its values as they were when it opened.
    let prompt = [choices(0x01, &["\\c[\\self[6]]x"]), command(499, &[])];
    let (mut interpreter, mut vars) = run(&prompt);
    vars.variables.set_int(SCOPE, 1_100_006, 4);
    interpreter.resume(NONE, &mut vars);
    vars.variables.set_int(SCOPE, 1_100_006, 9);
    interpreter.resume(NONE, &mut vars);
    assert_eq!(
        interpreter.choices().unwrap().colors[0],
        [ChoiceColor { from: 0, row: 4 }]
    );
}

#[test]
fn blank_choices_are_hidden() {
    // Sample Game "Cook (Bakery)": choice 0 is "\s[0]", blank once learned.
    let prompt = [
        choices(0x02, &["\\s[0]", "I'll have it to go"]),
        command(401, &[2]),
        at(1, message("eat here")),
        command(401, &[3]),
        at(1, message("to go")),
        command(421, &[0]),
        command(499, &[]),
    ];
    let (mut interpreter, mut vars) = run(&prompt);
    interpreter.resume(NONE, &mut vars);
    let options = interpreter.choices().map(|p| p.options.clone());
    assert_eq!(options, Some(vec!["I'll have it to go".to_owned()]));
    // The one shown keeps its own case.
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut vars),
        shown("to go")
    );

    let mut vars = EventWorld::default();
    vars.variables.set_string(3_000_000, "Eat here");
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &prompt);
    interpreter.resume(NONE, &mut vars);
    assert_eq!(interpreter.choices().map(|p| p.options.len()), Some(2));
    assert_eq!(
        interpreter.resume(ControlInput::CONFIRM, &mut vars),
        shown("eat here")
    );

    // All blank: the prompt is skipped.
    let empty = [
        choices(0x01, &[""]),
        command(401, &[2]),
        at(1, message("x")),
        command(499, &[]),
    ];
    assert_eq!(
        messages_with(&empty, EventWorld::default()),
        Vec::<String>::new()
    );
}

#[test]
fn start_replaces_the_running_event() {
    let (mut interpreter, mut vars) = run(&[message("one")]);
    interpreter.resume(NONE, &mut vars);
    let other = EventScope {
        event_id: 2,
        ..SCOPE
    };
    interpreter.start(other, &[message("two")]);
    assert_eq!(
        (interpreter.event_id(), interpreter.message()),
        (Some(2), None)
    );
    assert_eq!(interpreter.resume(NONE, &mut vars), shown("two"));
}

// ---- loops -------------------------------------------------------------

/// `V[n] += by`.
fn add(n: i32, by: i32) -> EventCommand {
    command(121, &[2_000_000 + n, by, 0, 0x100])
}

fn v(world: &EventWorld, n: i32) -> i32 {
    world.variables.get_int(SCOPE, 2_000_000 + n)
}

/// Runs `commands` without input until they complete; returns the world.
fn run_to_end(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    for _ in 0..1_000 {
        if interpreter.resume(NONE, &mut world) == Some(InterpreterSignal::Completed) {
            return world;
        }
    }
    panic!("event did not finish");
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
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert!(interpreter.is_running());
    // 100,000 commands per resume: the body's add and the loop end.
    let after_one = v(&world, 0);
    assert_eq!(
        after_one,
        i32::try_from(MAX_COMMANDS_PER_RESUME / 2).unwrap()
    );
    interpreter.resume(NONE, &mut world);
    assert_eq!(v(&world, 0), 2 * after_one);
}

#[test]
fn waits_pause_for_ticks() {
    let (mut interpreter, mut world) = run(&[command(180, &[3]), message("done")]);
    for tick in 0..3 {
        assert_eq!(interpreter.resume(NONE, &mut world), None, "tick {tick}");
    }
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    // A wait of 0 still ends the frame, and holds no longer.
    let (mut interpreter, mut world) = run(&[command(180, &[0]), message("now")]);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("now"));
}

#[test]
fn a_loop_with_a_wait_of_0_runs_once_a_frame() {
    // A footstep loop `Loop { SE; Wait 0 }` played its sound 50,000 times a
    // frame before the wait ended the frame.
    let body = [
        command(170, &[]),
        at(1, add(0, 1)),
        at(1, command(180, &[0])),
        command(498, &[]),
    ];
    let (mut interpreter, mut world) = run(&body);
    for frame in 1..=3 {
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert_eq!(v(&world, 0), frame, "frame {frame}");
    }
}

#[test]
fn waits_count_down_by_the_frame_step() {
    // Game.exe subtracts the frame step; at 30 frames a second (a step
    // of 2) a wait of 3 or 4 holds 2 ticks.
    for frames in [3, 4] {
        let (mut interpreter, mut world) = run(&[command(180, &[frames]), message("done")]);
        world.frame_step = 2;
        for tick in 0..2 {
            assert_eq!(interpreter.resume(NONE, &mut world), None, "tick {tick}");
        }
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    }
    // At 15 (a step of 4), a wait of 5 holds 2.
    let (mut interpreter, mut world) = run(&[command(180, &[5]), message("done")]);
    world.frame_step = 4;
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
}

#[test]
fn sounds_are_decoded_and_queued_for_the_host() {
    let sound = |args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, args)
    };
    let commands = [
        // Sample Game "Yuichi": a file at 100 % / 100 %.
        sound(&[0x0200_0020, 0, 0, 0, 100, 100], "SE/System_Get2_wolf.ogg"),
        // "Explosion sound": 60 % volume, 70 % pitch.
        sound(
            &[0x0200_0020, 0, 0, 0, 60, 70, 0],
            "SE/Effect_Bomb1_panop.ogg",
        ),
        // SE list row 1 (50 % / 120 %) in header bits 8..24, pan from
        // Self 0 as "Panning Parrot" does (its row is 0).
        sound(&[0x120, 0, 0, 0, 0, 0, 0, 1_100_000], ""),
        // Source 1: the row from `int_args[2]` (`V[0]` = 1).
        sound(&[0x0100_0020, 9, 2_000_000, 0], ""),
        // An empty file name, a BGM command and a stop are not sounds.
        sound(&[0x0200_0020, 0, 0, 0, 100, 100], ""),
        sound(&[0x0200_0000, 10, 0, 0, 100, 100, 0], "BGM/x.mid"),
        sound(&[0x00ff_ff00, 10, 0, 0], ""),
        // An SE list row that does not exist.
        sound(&[0x920, 0, 0, 0, 0, 0, 0, 0], ""),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.databases.system = Some(crate::test_support::test_system_database());
    world.variables.set_int(SCOPE, 1_100_000, -255);
    world.variables.set_int(SCOPE, 2_000_000, 1);
    interpreter.resume(NONE, &mut world);
    let gain = |percent| crate::audio::volume_gain(percent, 2.0);
    let effect = |file: &str, volume, pitch, pan, delay| SoundEffect {
        file: file.to_owned(),
        volume,
        pitch,
        pan,
        delay,
        channel: 0,
    };
    assert_eq!(
        interpreter.take_sounds(),
        [
            effect("SE/System_Get2_wolf.ogg", 1.0, 1.0, 0.0, 0),
            effect("SE/Effect_Bomb1_panop.ogg", gain(60), 0.7, 0.0, 0),
            effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, -1.0, 0),
            // `int_args[1]` is a sound effect's delay.
            effect("SystemFile/SE_Cursor.ogg", gain(50), 1.2, 0.0, 9),
        ]
    );
    assert!(interpreter.take_sounds().is_empty());
}

#[test]
fn bgm_commands_play_rows_and_files_and_stop() {
    let music = |int_args: &[i32], file: &str| {
        let mut world = EventWorld::default();
        world.databases.system = Some(crate::test_support::test_system_database());
        world.variables.set_int(SCOPE, 2_000_000, 0);
        world.variables.set_int(SCOPE, 2_000_001, 80);
        world
            .variables
            .set_string(3_000_000, "BGM/Dungeon02_Koya.mid");
        let command = EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, int_args)
        };
        let world = run_to_end(&[command], world);
        let file33 = world.variables.system_string(33).to_owned();
        let change = world.audio_requests.into_iter().find_map(|r| match r {
            AudioRequest::Bgm(change) => Some(change),
            _ => None,
        });
        (change, world.playing_bgm, file33)
    };
    let play = |file: &str, volume, pitch, fade| {
        Some(BgmChange::Play {
            file: file.to_owned(),
            volume,
            pitch,
            fade,
            start: 0,
            loop_start: 0,
            pan: 0,
        })
    };
    // Source 0: row 1 in header bits 8..24 (SampleMapA event 13).
    assert_eq!(
        music(&[0x100, 10, 0, 0], ""),
        (
            play("BGM/Battle.ogg", 110, 90, 10),
            Some(1),
            "BGM/Battle.ogg".into()
        )
    );
    // Source 1: the row from `int_args[2]` (CE 188 line 31, `V[0]` = 0).
    assert_eq!(
        music(&[0x0100_0000, 0, 2_000_000, 0], ""),
        (
            play("BGM/Town.ogg", 80, 100, 0),
            Some(0),
            "BGM/Town.ogg".into()
        )
    );
    // Source 2: a file by name (CE 188 line 238), not a list row.
    assert_eq!(
        music(&[0x0200_0000, 0, 0, 0, 2_000_001, 100, 0], "\\s[0]"),
        (
            play("BGM/Dungeon02_Koya.mid", 80, 100, 0),
            None,
            "BGM/Dungeon02_Koya.mid".into()
        )
    );
    // Row 0xFFFF is -1: stop.
    assert_eq!(
        music(&[0x00FF_FF00, 10, 0, 0], ""),
        (Some(BgmChange::Stop { fade: 10 }), None, String::new())
    );
    // A row the list does not have is skipped; BGS is not a BGM.
    assert_eq!(music(&[0x900, 0, 0, 0], "").0, None);
    assert_eq!(music(&[0x110, 0, 0, 0], "").0, None);
}

#[test]
fn screen_tone_commands_change_the_tone_and_run_on() {
    // Sample Game Dungeon event 3: 30 %, 30 %, 40 % over 15 frames.
    // Game.exe returns 1 on every path: the event goes on.
    let commands = [command(151, &[0x0028_1E1E, 15]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    for _ in 0..17 {
        world.screen_tone.tick();
    }
    assert_eq!(world.screen_tone.offsets(), [-178, -178, -153]);
    // Colors from variables (`V[0..3]`), frames 0.
    let mut world = EventWorld::default();
    for (n, value) in [(0, 0), (1, 100), (2, 150)] {
        world.variables.set_int(SCOPE, 2_000_000 + n, value);
    }
    let colors = command(151, &[0, 0, 2_000_000, 2_000_001, 2_000_002]);
    let mut world = run_to_end(&[colors], world);
    world.screen_tone.tick();
    world.screen_tone.tick();
    assert_eq!(world.screen_tone.offsets(), [-255, 0, 127]);
    // Bit 24 flashes (SampleMapA event 1 "Innkeeper" line 4), leaving
    // the tone, and runs on too.
    let commands = [command(151, &[0x0196_C896, 20]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    assert!(interpreter.take_unsupported().is_empty());
    let mut flashed = ScreenTone::default();
    flashed.flash([150, 200, 150], 20);
    assert_eq!(world.screen_tone, flashed);
    // Its colors may be references as well.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 40);
    let flash = command(151, &[0x0100_0000, 2_000_000, 100, 0, 50]);
    let world = run_to_end(&[flash], world);
    let mut flashed = ScreenTone::default();
    flashed.flash([100, 0, 50], 40);
    assert_eq!(world.screen_tone, flashed);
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
        interpreter.resume(NONE, &mut world),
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
        interpreter.resume(NONE, &mut world),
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
        interpreter.resume(NONE, &mut world),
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
fn route_targets_minus_3_to_minus_7_name_the_followers() {
    // Game.exe: `-3` is follower 0, `-7` follower 4, `-8`
    // nothing.
    let running = EventScope {
        map_id: 1,
        event_id: 4,
    };
    for (id, follower) in [(-3, 0), (-4, 1), (-5, 2), (-6, 3), (-7, 4)] {
        assert_eq!(
            route_target(id, running),
            Some(RouteTarget::Follower(follower)),
            "{id}"
        );
    }
    assert_eq!(route_target(-8, running), None);
    assert_eq!(route_target(i32::MIN, running), None);
    assert_eq!(route_target(-2, running), Some(RouteTarget::Hero));
}

#[test]
fn party_operations_5_to_8_make_transparent_opaque_save_and_load() {
    // The v2 game: headers `0x54`,
    // `0x64`, `0x74` and `0x84`.
    let mut world = EventWorld::default();
    world.party.insert(1, "CharaChip/Hero.png");
    world.party.insert(2, "CharaChip/Friend.png");
    let commands = [
        command(270, &[0x54]),
        command(270, &[0x74]),
        command(270, &[0x14]),
        command(270, &[0x64]),
        command(270, &[0x84]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    assert_eq!(
        interpreter.resume(NONE, &mut world),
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
            (RouteTarget::Hero, CharacterChange::Opacity(0)),
            (RouteTarget::Hero, CharacterChange::Opacity(255)),
        ]
    );
    // Erased in between, restored by the load.
    assert_eq!(world.party.leader(), "CharaChip/Hero.png");
    assert_eq!(world.party.sprite(1), "CharaChip/Friend.png");
}

#[test]
fn party_remove_replace_and_remove_by_sprite() {
    // The v2 game (handler): 0 empties the slot at
    // the position, 2 sets it without moving the others (`[2, 1]` swaps
    // the hero's sheet all over the game), 3 empties every slot holding
    // the sprite; the follower operations 3..=6, 9 and 10 change nothing
    // here.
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
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported(), []);
    let slots: Vec<&str> = (0..6).map(|i| world.party.sprite(i)).collect();
    assert_eq!(slots, ["Run.png", "", "", "", "", ""]);
    // A position outside 1..=6 is passed over.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(270, &[0, 7])]);
    interpreter.resume(NONE, &mut world);
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn transition_commands_keep_the_settings_and_run_on() {
    // Sample Game CE 48 line 162: no image, 10 frames, "(Wait)".
    // Game.exe stores them and returns 1.
    let commands = [command(160, &[-1, 0x0001_000A]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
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
    interpreter.resume(NONE, &mut EventWorld::default());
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
        interpreter.resume(NONE, &mut world),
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
    interpreter.resume(NONE, &mut world);
    assert_eq!(world.move_routes, []);
    // A 201 without its route is skipped.
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(201, &[-2])]);
    interpreter.resume(NONE, &mut EventWorld::default());
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn move_routes_with_wait_hold_the_event_until_they_end() {
    // The route is given and the next command's check holds the event.
    let commands = [move_route(3, 0x04, &[(19, &[])]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(world.move_routes.len(), 1);
    assert_eq!(interpreter.resume(NONE, &mut world), None, "not applied");
    // The runner applied it and the route runs.
    world.move_routes.clear();
    world.routes_running = vec![RouteTarget::Event(3)];
    assert_eq!(interpreter.resume(NONE, &mut world), None, "running");
    world.routes_running = vec![RouteTarget::Hero];
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    // Without the flag the event goes on in the same turn.
    let commands = [move_route(3, 0x02, &[(19, &[])]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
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
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(world.move_routes.len(), 1, "201 ran");
    assert_eq!(interpreter.resume(NONE, &mut world), None, "not applied");
    // Applied: any character's forced route holds it, not only the
    // one given by this event.
    world.move_routes.clear();
    world.routes_running = vec![RouteTarget::Hero];
    assert_eq!(interpreter.resume(NONE, &mut world), None, "running");
    world.routes_running = vec![RouteTarget::Event(9)];
    assert_eq!(interpreter.resume(NONE, &mut world), None, "another one");
    world.routes_running.clear();
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    // With no route at all the event goes on in the same turn.
    let (mut interpreter, mut world) = run(&[command(202, &[]), message("after")]);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    assert_eq!(interpreter.take_unsupported(), []);
}

/// `Save/System.sav` holding `V[0] = 4` and `S[0] = "Slot 4"`; the
/// names of the files read are logged.
struct SystemSav(std::cell::RefCell<Vec<String>>);

impl crate::save::SaveFiles for SystemSav {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.0.borrow_mut().push(file.to_owned());
        let mut data = SaveData::default();
        data.variables.globals.insert(0, 4);
        data.variables.strings.insert(0, "Slot 4".to_owned());
        (file == "Save/System.sav").then(|| data.to_bytes())
    }

    fn write(&self, _file: &str, _bytes: &[u8]) -> bool {
        false
    }
}

/// Sample Game CE 48 lines 18-20, with `C[5]` / `C[20]` as `S[5]` /
/// `V[20]`: the last-used save slot from `System.sav`'s `V[0]` into
/// system variable 25.
fn last_used_slot() -> [EventCommand; 3] {
    let name = EventCommand {
        str_args: vec![WolfString::new("Save/System.sav")],
        ..command(122, &[3_000_005, 0])
    };
    [
        name,
        command(221, &[2_000_020, 3_000_005, 2_000_000, 0]),
        command(121, &[9_000_025, 2_000_020, 0, 0]),
    ]
}

#[test]
fn save_reads_of_missing_files_store_zero() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_020, 99);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &last_used_slot());
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed),
        "221 does not end the turn"
    );
    assert_eq!(v(&world, 20), 0);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 0);
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn save_reads_take_numbers_strings_and_slots() {
    let files = Rc::new(SystemSav(std::cell::RefCell::default()));
    let mut world = EventWorld {
        saves: Saves::new(files.clone()),
        ..EventWorld::default()
    };
    world = run_to_end(&last_used_slot(), world);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 4);
    // A string destination; slot 2 from `V[1]` reads `SaveData02.sav`,
    // which is missing; with flags bit 0 the variable read is `V[2]`'s
    // value.
    world.variables.set_int(SCOPE, 2_000_001, 2);
    world.variables.set_int(SCOPE, 2_000_002, 1_100_000);
    let commands = [
        command(221, &[3_000_001, 3_000_005, 3_000_000, 0]),
        command(221, &[2_000_030, 2_000_001, 2_000_000, 0]),
        command(221, &[2_000_031, 3_000_005, 2_000_002, 1]),
    ];
    world.variables.set_int(SCOPE, 2_000_030, 99);
    world.variables.set_int(SCOPE, 2_000_031, 99);
    let world = run_to_end(&commands, world);
    assert_eq!(world.variables.string(1), "Slot 4");
    assert_eq!(v(&world, 30), 0);
    assert_eq!(v(&world, 31), 0, "self variables are not read");
    assert_eq!(
        *files.0.borrow(),
        ["Save/System.sav", "Save/System.sav", "Save/SaveData02.sav"]
    );
    assert_eq!(save_path("Save\\\\x.sav".to_owned()), "Save\\x.sav");
}

#[test]
fn sound_files_are_substituted_and_clamped() {
    // A common event playing its string argument (C[5]) as the file, as
    // the Sample Game passes `\cself[9]`.
    let play = EventCommand {
        str_args: vec![WolfString::new("\\cself[5]")],
        ..command(140, &[0x0200_0020, 0, 0, 0, 300, 20, 0, 999])
    };
    let mut caller = command(300, &[0, 0x1010, 0]);
    caller.str_args = vec![WolfString::new("Play"), WolfString::new("SE/Hit.ogg")];
    let events = vec![test_common_event(1, "Play", 0, 1, None, vec![play])];
    let (mut interpreter, mut world) = run(&[caller]);
    world.common_events = crate::common_event::CommonEvents::new(&events);
    interpreter.resume(NONE, &mut world);
    let sounds = interpreter.take_sounds();
    assert_eq!(sounds.len(), 1);
    assert_eq!(sounds[0].file, "SE/Hit.ogg");
    // 300 % volume caps at 2.0 (then the volume curve), 20 % pitch at 0.5,
    // pan 999 at 1.0.
    assert_eq!(
        (sounds[0].volume, sounds[0].pitch, sounds[0].pan),
        (2.0_f32.sqrt(), 0.5, 1.0)
    );
}

#[test]
fn command_175_ends_the_game_and_the_event() {
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(OPCODE_END_GAME, &[]), add(1, 100)]);
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::ExitGame)
    );
    assert!(!interpreter.is_running());
    assert_eq!(v(&world, 1), 0, "nothing runs after the end");
}

// ---- common events -----------------------------------------------------

fn world_with(events: Vec<wolf_parsers::CommonEvent>) -> EventWorld {
    EventWorld {
        common_events: crate::common_event::CommonEvents::new(&events),
        ..EventWorld::default()
    }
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
fn common_self_variables_outlive_the_call() {
    // CE 5 counts its calls in C[20] and returns the count; C[0] is its
    // argument, refreshed by each call.
    let count = [
        command(121, &[1_600_020, 1, 0, 0x100]),
        command(121, &[1_600_010, 1_600_020, 1_600_000, 0]),
    ];
    let events = vec![test_common_event(
        5,
        "Count",
        1,
        0,
        Some(10),
        count.to_vec(),
    )];
    let calls = [
        command(210, &[500_005, 0x0100_0001, 100, 2_000_001]),
        command(210, &[500_005, 0x0100_0001, 200, 2_000_002]),
    ];
    let world = run_to_end(&calls, world_with(events));
    assert_eq!((v(&world, 1), v(&world, 2)), (101, 202));
    let cself = world.common_selves.get(5).expect("written");
    assert_eq!((cself.int(20), cself.int(0)), (2, 200));
}

#[test]
fn calls_resolve_arguments_in_the_callers_scope() {
    // Outer (CE 1) calls Inner (CE 2) by name with its own C[0] + 1,
    // and returns what Inner returns.
    let inner = test_common_event(
        2,
        "Inner",
        1,
        0,
        Some(10),
        vec![command(121, &[1_600_010, 1_600_000, 100, 0])],
    );
    let mut by_name = command(300, &[0, 0x0100_0001, 1_600_001, 1_600_011]);
    by_name.str_args = vec![WolfString::new("Inner")];
    let outer = test_common_event(
        1,
        "Outer",
        1,
        0,
        Some(11),
        vec![command(121, &[1_600_001, 1_600_000, 1, 0]), by_name],
    );
    let call = command(210, &[500_001, 0x0100_0001, 5, 2_000_000]);
    let world = run_to_end(&[call], world_with(vec![inner, outer]));
    assert_eq!(v(&world, 0), 106);
}

#[test]
fn calls_take_string_arguments_and_defaults() {
    // "Say": message "\cself[5] x\cself[0] (\cself[1])"; C[1] defaults to 1.
    let say = test_common_event(
        3,
        "Say",
        2,
        1,
        None,
        vec![message("\\cself[5] x\\cself[0] (\\cself[1])")],
    );
    // One number (7), one literal string (bit 12) after the name.
    let mut literal = command(300, &[0, 0x1011, 7, 0]);
    literal.str_args = vec![WolfString::new("Say"), WolfString::new("Herb")];
    // One number, one string by reference (S[0]).
    let by_reference = command(210, &[500_003, 0x0011, 2, 3_000_000]);
    let mut world = world_with(vec![say]);
    world.variables.set_string(3_000_000, "Bread");
    assert_eq!(
        messages_with(&[literal, by_reference], world),
        ["Herb x7 (1)", "Bread x2 (1)"]
    );
}

#[test]
fn literal_string_arguments_expand_in_the_callers_scope() {
    // Outer (CE 1, one string) passes "\\cself[5]!" to Say (CE 3);
    // Say's own C[5] is its argument, so only an expansion in Outer's
    // scope gives "Herb!".
    let say = test_common_event(3, "Say", 0, 1, None, vec![message("\\cself[5]")]);
    let mut pass = command(300, &[0, 0x1010]);
    pass.str_args = vec![WolfString::new("Say"), WolfString::new("\\cself[5]!")];
    let outer = test_common_event(1, "Outer", 0, 1, None, vec![pass]);
    let mut call = command(210, &[500_001, 0x1010]);
    call.str_args = vec![WolfString::new("Herb")];
    assert_eq!(
        messages_with(&[call], world_with(vec![outer, say])),
        ["Herb!"]
    );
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
    world.common_events = crate::common_event::CommonEvents::new(&[recurse]);
    let mut depth = 0;
    let mut done = None;
    for _ in 0..10 {
        depth = depth.max(interpreter.call_depth());
        done = interpreter.resume(NONE, &mut world);
        if done.is_some() {
            break;
        }
    }
    assert_eq!(done, Some(InterpreterSignal::Completed));
    // The map frame plus 63 common event frames.
    assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
}

// ---- databases ---------------------------------------------------------

fn db_world() -> EventWorld {
    EventWorld {
        databases: crate::database::Databases::new(
            Some(test_database()),
            Some(test_database()),
            None,
        ),
        ..EventWorld::default()
    }
}

/// Command 250 on "Owned Items" (type and field by name) row `data`.
fn owned(data: i32, flags: i32, value: i32) -> EventCommand {
    EventCommand {
        str_args: ["", "Owned Items", "", "Owned Quantity"]
            .map(WolfString::new)
            .to_vec(),
        ..command(250, &[4, data, 0, 0x50000 | flags, value])
    }
}

fn quantity(world: &EventWorld, data: i32) -> Option<crate::database::DbCell> {
    let address = crate::database::DbAddress {
        type_name: Some("Owned Items"),
        type_index: 0,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: 0,
    };
    world
        .databases
        .get(crate::database::DbKind::Variable, &address)
}

/// A string-valued 122 with source `source`: `S[0]` from `int_arg`.
fn assign_string(dest: i32, text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0, 0])
    }
}

#[test]
fn command_250_reads_a_field_name_with_data_minus_3() {
    // A common event reading field names: `[type, -3, field, 0x1000, dest]`.
    let name = db_world()
        .databases
        .field_name(crate::database::DbKind::Variable, 0, 0)
        .expect("field 0 of type 0");
    let into_string = command(250, &[0, -3, 0, 0x1000, 3_000_000]);
    let world = run_to_end(&[into_string], db_world());
    assert_eq!(world.variables.string(0), name);
    // A number takes the field's index instead.
    let into_number = command(250, &[0, -3, 0, 0x1000, 2_000_000]);
    let mut start = db_world();
    start.variables.set_int(SCOPE, 2_000_000, 77);
    let world = run_to_end(&[into_number], start);
    assert_eq!(v(&world, 0), 0);
    let into_number = command(250, &[1, -3, 1, 0x1000, 2_000_000]);
    let world = run_to_end(&[into_number], db_world());
    assert_eq!(v(&world, 0), 1);
}

#[test]
fn database_references_read_as_operands() {
    // CDB "Owned Items" row 1 quantity 3; UDB "Items" row 1 price 8.
    let mut world = db_world();
    for n in 0..5 {
        world.variables.set_int(SCOPE, 2_000_000 + n, 5);
    }
    let commands = [
        command(121, &[2_000_000, 1_100_000_100, 0, 0]),
        command(121, &[2_000_001, 1_001_000_101, 0, 0]),
        // No type 7, no system database, a string field read as a number.
        command(121, &[2_000_002, 1_107_000_000, 0, 0]),
        command(121, &[2_000_003, 1_300_000_000, 0, 0]),
        command(121, &[2_000_004, 1_001_000_100, 0, 0]),
    ];
    let world = run_to_end(&commands, world);
    let read: Vec<i32> = (0..5).map(|n| v(&world, n)).collect();
    assert_eq!(read, [3, 8, 0, 0, 0]);
}

#[test]
fn database_references_are_destinations() {
    use crate::database::DbCell::Int;
    let before = db_world();
    let commands = [
        command(121, &[1_100_000_100, 9, 0, 0]),
        command(121, &[1_001_000_101, 20, 0, 0]),
        // Out of range, and a number into a string field: ignored.
        command(121, &[1_107_000_000, 9, 0, 0]),
        command(121, &[1_300_000_000, 9, 0, 0]),
        command(121, &[1_001_000_100, 9, 0, 0]),
    ];
    let world = run_to_end(&commands, before.clone());
    assert_eq!(quantity(&world, 1), Some(Int(9)));
    let price = |world: &EventWorld| world.databases.user.as_ref().unwrap().types[1].get_int(1, 1);
    assert_eq!(price(&world), Some(20));
    let mut expected = before;
    expected.databases.variable.as_mut().unwrap().types[0].data[1].int_values[0] = 9;
    expected.databases.user.as_mut().unwrap().types[1].data[1].int_values[0] = 20;
    assert_eq!(world.databases, expected.databases, "nothing else changed");
}

#[test]
fn the_first_variable_database_cell_is_a_destination() {
    use crate::database::DbCell::Int;
    let world = run_to_end(&[command(121, &[1_100_000_000, 100, 0, 0])], db_world());
    let cell = crate::database::DbAddress {
        type_name: None,
        type_index: 0,
        data_name: None,
        data_index: 0,
        field_name: None,
        field_index: 0,
    };
    assert_eq!(
        world
            .databases
            .get(crate::database::DbKind::Variable, &cell),
        Some(Int(100))
    );
}

#[test]
fn database_references_compare_in_conditions() {
    let commands = [
        command(111, &[1, 1_100_000_100, 3, 2]),
        command(401, &[1]),
        at(1, message("three")),
        command(499, &[]),
    ];
    assert_eq!(messages_with(&commands, db_world()), ["three"]);
    let commands = [
        command(111, &[0x11, 1_107_000_000, 0, 2]),
        command(401, &[1]),
        at(1, message("out of range reads 0")),
        command(420, &[0]),
        at(1, message("else")),
        command(499, &[]),
    ];
    assert_eq!(
        messages_with(&commands, db_world()),
        ["out of range reads 0"]
    );
}

#[test]
fn database_references_read_and_write_strings() {
    use crate::database::DbCell::Str;
    // S[0] = UDB "Items" row 1 name (source 2, a variable reference);
    // a CDB string reference as destination takes a literal.
    let copy = command(122, &[3_000_000, 2, 1_001_000_100]);
    let world = run_to_end(&[copy], db_world());
    assert_eq!(world.variables.string(0), "Herb");
    // An out-of-range reference reads as the empty string.
    let mut world = db_world();
    world.variables.strings.insert(0, "kept?".into());
    let copy = command(122, &[3_000_000, 2, 1_107_000_000]);
    let world = run_to_end(&[copy], world);
    assert_eq!(world.variables.string(0), "");
    let write = assign_string(1_101_000_100, "Moss");
    let world = run_to_end(&[write], db_world());
    let address = crate::database::DbAddress {
        type_name: None,
        type_index: 1,
        data_name: None,
        data_index: 1,
        field_name: None,
        field_index: 0,
    };
    assert_eq!(
        world
            .databases
            .get(crate::database::DbKind::Variable, &address),
        Some(Str("Moss".into()))
    );
}

#[test]
fn database_operations_write_and_read_cells() {
    use crate::database::DbCell::Int;
    // Sample Game "Change Items": += amount, at least 0, at most max;
    // then read back (bit 12) into V0.
    let commands = [
        owned(17, 0x10, 5),
        owned(17, 0x60, 0),
        owned(17, 0x70, 3),
        owned(17, 0x1000, 2_000_000),
        owned(1, 0x1010, 2_000_000),
    ];
    let world = run_to_end(&commands, db_world());
    assert_eq!(quantity(&world, 17), Some(Int(3)));
    assert_eq!(v(&world, 0), 6, "3 read, then += row 1's 3");
    // A read does not need the low nibble to be 0 (a game's
    // `250 [.., 4609, ..]` reads with 0x1201).
    let world = run_to_end(&[owned(1, 0x1001, 2_000_000)], db_world());
    assert_eq!(v(&world, 0), 3, "row 1's quantity, read with nibble 1");
    // Data indices resolve as references.
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_009, 1);
    let world = run_to_end(&[owned(2_000_009, 0x20, 1)], world);
    assert_eq!(quantity(&world, 1), Some(Int(2)));
}

#[test]
fn database_writes_to_minus_two_reset_to_defaults() {
    use crate::database::DbCell::Int;
    let price = |world: &EventWorld, row| {
        world.databases.variable.as_ref().unwrap().types[1].get_int(row, 1)
    };
    // CE 144 line 11 `[10, C0, -2, 0x10000, ..]`: the field is -2, so
    // the row goes back to its defaults (Price 5); the value is unused.
    let row = command(250, &[1, 1, -2, 0, 999]);
    let world = run_to_end(&[row], db_world());
    assert_eq!((price(&world, 0), price(&world, 1)), (Some(1), Some(5)));
    // CE 82 line 4 `[16, -2, 47, 0x10000, C20]`: data -2 resets the
    // whole type, dropping rows written past the loaded ones, whatever
    // the field and operator (here `+=`).
    let commands = [
        owned(5, 0, 7),
        command(250, &[1, -2, 1, 0x10, 999]),
        EventCommand {
            str_args: ["", "Owned Items"].map(WolfString::new).to_vec(),
            ..command(250, &[4, -2, 0, 0x10000, 0])
        },
    ];
    let world = run_to_end(&commands, db_world());
    assert_eq!((price(&world, 0), price(&world, 1)), (Some(5), Some(5)));
    assert_eq!(quantity(&world, 1), Some(Int(0)));
    let variable = world.databases.variable.as_ref().unwrap();
    assert_eq!(variable.types[0].data.len(), 2);
    // A read of -2 is no reset: it reads nothing.
    let mut world = db_world();
    let read = command(250, &[1, 1, -2, 0x1000, 2_000_000]);
    assert_eq!(skipped_running(&mut world, &[read]), []);
    assert_eq!(price(&world, 1), Some(8));
}

#[test]
fn database_operations_handle_strings_and_names() {
    // Sample Game "Change Items" reads the user database's item name
    // into C[8]; here into S[0], with the data row given by name too.
    let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
    name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let mut world = run_to_end(&[name.clone()], db_world());
    assert_eq!(world.variables.string(0), "Herb");
    // Literal string writes to the user database (low nibble 2): = then
    // += append.
    let mut write = command(250, &[1, 0, 0, 0x50202]);
    write.str_args = ["Bread", "Items", "", "Item Name"]
        .map(WolfString::new)
        .to_vec();
    let mut append = write.clone();
    append.int_args[3] = 0x50212;
    append.str_args[0] = WolfString::new(" Roll");
    let read_row_0 = EventCommand {
        int_args: vec![2, 0, 0, 0x51200, 3_000_001],
        ..name
    };
    world = run_to_end(&[write, append, read_row_0], world);
    assert_eq!(world.variables.string(1), "Bread Roll");
    // Reading with op 1 appends the cell to the variable (Sample Game CE 185
    // appends an ally's title to its name).
    let mut append_read = command(250, &[2, 1, 0, 0x51210, 3_000_001]);
    append_read.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let world = run_to_end(&[append_read], world);
    assert_eq!(world.variables.string(1), "Bread RollHerb");
    // Not loaded (system database) or undecoded flags: nothing happens.
    let mut system = owned(17, 0, 5);
    system.int_args[3] = 0x51100;
    let mut odd = owned(17, 0, 5);
    odd.int_args[3] = 0x90000;
    let world = run_to_end(&[system, odd], db_world());
    assert_eq!(quantity(&world, 17), Some(crate::database::DbCell::Int(0)));
}

#[test]
fn database_string_writes_expand_value_codes_in_the_callers_scope() {
    // Sample Game CE 86 line 39 writes " \cself[7]" into a shop item's
    // string cell: the code is the caller's C[7] ("Gold") at write time,
    // not the common event that later reads the cell.
    let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
    name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let mut literal = command(250, &[1, 1, 0, 0x50202]);
    literal.str_args = [" \\cself[7]", "Items", "", "Item Name"]
        .map(WolfString::new)
        .to_vec();
    let mut copy = command(250, &[1, 0, 0, 0x50200, 3_000_001]);
    copy.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let set_string = |index: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[index, 0])
    };
    let mut read_copy = name.clone();
    read_copy.int_args[1] = 0;
    read_copy.int_args[4] = 3_000_003;
    let body = vec![
        set_string(1_600_007, "Gold"),
        set_string(3_000_001, "<\\cself[7]>"),
        literal,
        copy,
        name,
        read_copy,
    ];
    let events = vec![test_common_event(86, "shop", 0, 0, None, body)];
    let mut world = world_with(events);
    world.databases = db_world().databases;
    let world = run_to_end(&[command(210, &[500_086, 0])], world);
    assert_eq!(
        world.variables.string(0),
        " Gold",
        "literal write expands \\cself in the caller"
    );
    assert_eq!(
        world.variables.string(3),
        "<Gold>",
        "string variable write expands too"
    );
}

fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
    let mut keys = InputSnapshot::NONE;
    f(&mut keys);
    keys
}

fn held(keys: InputSnapshot) -> ControlInput {
    ControlInput::between(&keys, &keys)
}

#[test]
fn key_polls_read_held_keys() {
    // Town Exit: 123 [1100001, 48], "key input is 0" when neither
    // confirm nor cancel is held.
    let poll = [command(123, &[1_100_001, 48])];
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    for (input, expected) in [
        (NONE, 0),
        (held(keys(|k| k.action = true)), 10),
        (held(keys(|k| k.cancel = true)), 11),
        (held(keys(|k| k.up = true)), 0),
    ] {
        interpreter.start(SCOPE, &poll);
        assert_eq!(
            interpreter.resume(input, &mut world),
            Some(InterpreterSignal::Completed),
            "a poll never waits"
        );
        assert_eq!(world.variables.get_int(SCOPE, 1_100_001), expected);
    }
}

#[test]
fn key_waits_block_until_a_masked_key_is_pressed() {
    // "Pausing Message": 123 [C10, 176] waits for confirm or cancel.
    let pause = test_common_event(
        30,
        "pause",
        0,
        0,
        Some(10),
        vec![command(123, &[1_600_010, 176])],
    );
    let mut world = world_with(vec![pause]);
    let mut interpreter = EventInterpreter::new();
    let call = command(210, &[500_030, 0x0100_0000, 2_000_000]);
    interpreter.start(SCOPE, &[call, message("after")]);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    // Held from before, other keys, and keys outside the mask: no.
    let still = [
        held(keys(|k| k.action = true)),
        ControlInput::press(keys(|k| k.up = true)),
        ControlInput::press(keys(|k| k.sub = true)),
    ];
    for input in still {
        assert_eq!(interpreter.resume(input, &mut world), None, "{input:?}");
    }
    // The press answers it and the turn ends there; the
    // event goes on next frame.
    let cancel = ControlInput::press(keys(|k| k.cancel = true));
    assert_eq!(interpreter.resume(cancel, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 11);
    // Pressed on the command's own frame, the key answers at once, and
    // the turn ends all the same.
    let (mut interpreter, mut world) = run(&[command(123, &[2_000_001, 176]), message("after")]);
    assert_eq!(interpreter.resume(cancel, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 11);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
}

#[test]
fn a_press_is_spent_once() {
    // The confirm that closes a message does not also answer the key
    // wait right after it.
    let commands = [
        message("Pausing"),
        command(123, &[2_000_001, 176]),
        message("after"),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Pausing"));
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    let held_confirm = held(keys(|k| k.action = true));
    assert_eq!(interpreter.resume(held_confirm, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
}

/// Confirm held on a tick where system variable 59 makes it repeat.
fn repeating_confirm() -> ControlInput {
    let mut input = held(keys(|k| k.action = true));
    input.wait.confirm = true;
    input
}

#[test]
fn key_wait_held_key_does_not_skip_subsequent_wait() {
    // Two back-to-back waits for confirm or cancel (a page-by-page text
    // engine): the press that answers the first one, still held and
    // repeating when the second starts, does not answer it too.
    let commands = [
        command(123, &[2_000_001, 176]),
        command(123, &[2_000_002, 176]),
        message("after"),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    for _ in 0..4 {
        assert_eq!(interpreter.resume(repeating_confirm(), &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
    }
    // Let go, and the next press answers the second wait.
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 10);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("after"));
}

#[test]
fn key_wait_held_key_does_not_answer_a_wait_that_starts_later() {
    // The consumed key is also refused by a wait that starts while it
    // is still repeating, but another key answers it at once.
    let commands = [
        command(123, &[2_000_001, 176]),
        command(121, &[2_000_003, 1, 0, 0]),
        command(123, &[2_000_002, 176]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert_eq!(interpreter.resume(repeating_confirm(), &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_003), 1);
    assert!(interpreter.is_waiting_for_key());
    let mut both = held(keys(|k| {
        k.action = true;
        k.cancel = true;
    }));
    both.wait.confirm = true;
    both.pressed.cancel = true;
    assert_eq!(interpreter.resume(both, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 11);
}

#[test]
fn key_wait_consumes_press_edge() {
    // The press that answers a wait ends the turn: a command after it
    // (a "pressed" poll) runs on the next tick and sees none of it.
    let poll_pressed = command(123, &[2_000_002, 0x2_0010]);
    let commands = [command(123, &[2_000_001, 176]), poll_pressed];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
    assert_eq!(
        interpreter.resume(held(keys(|k| k.action = true)), &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
}

#[test]
fn held_directions_are_not_consumed_so_they_keep_repeating() {
    assert!(!key_input::consumable(2));
    assert!(!key_input::consumable(9));
    assert!(key_input::consumable(crate::key_input::KEY_CONFIRM));
    assert!(key_input::consumable(100 + 0x2C));
}

#[test]
fn pro_thumbnail_and_skip_marker_opcodes_are_silent_no_ops() {
    for opcode in [OPCODE_PRO_SAVE_THUMBNAIL, OPCODE_PRO_SKIP_MARKER] {
        let commands = [command(opcode, &[]), command(121, &[2_000_001, 7, 0, 0])];
        let (mut interpreter, mut world) = run(&commands);
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed),
            "opcode {opcode}"
        );
        assert_eq!(v(&world, 1), 7, "opcode {opcode}");
        assert!(interpreter.take_unsupported().is_empty(), "opcode {opcode}");
    }
    assert_eq!(
        (OPCODE_PRO_SAVE_THUMBNAIL, OPCODE_PRO_SKIP_MARKER),
        (1000, 1002)
    );
}

#[test]
fn a_loaded_save_purges_the_call_stack_and_the_reservations() {
    // Command 220 inside a called common event: the load drops the
    // whole stack, and the common event and map events reserved before
    // it are forgotten.
    let memory = crate::save::MemorySaves::new();
    let saved = crate::save::SaveData {
        map_id: 2,
        position: (3, 4),
        ..crate::save::SaveData::default()
    };
    crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
    let mut world = world_with(vec![crate::test_support::test_common_event(
        1,
        "Loader",
        0,
        0,
        None,
        vec![command(220, &[1, 1]), add(1, 1)],
    )]);
    world.saves = crate::save::Saves::new(std::rc::Rc::new(memory));
    world.reserved_common_event = Some(9);
    world.start_requests.push(3);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(210, &[500_001, 0]), add(2, 1)]);
    assert!(matches!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::GameLoaded { .. })
    ));
    assert!(!interpreter.is_running(), "no frame is left to resume");
    assert_eq!(world.reserved_common_event, None);
    assert_eq!(world.start_requests, Vec::<u32>::new());
    assert_eq!((v(&world, 1), v(&world, 2)), (0, 0));
}

#[test]
fn events_and_random_references_draw_from_one_generator() {
    // Command 121 `V[0] = rand(0..=999_999)` and a read of
    // `8_000_000 + 999_999` step the one generator: the same seed
    // written to system variable 110 replays both.
    const SEED: i32 = 9_000_110;
    let run = |seed: i32| {
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, SEED, seed);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(
            SCOPE,
            &[
                command(121, &[2_000_000, 0, 999_999, 0x6000]),
                command(121, &[2_000_001, 8_999_999, 0, 0]),
                command(121, &[2_000_002, 0, 999_999, 0x6000]),
            ],
        );
        interpreter.resume(NONE, &mut world);
        let at = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
        (at(0), at(1), at(2), world.variables.get_int(SCOPE, SEED))
    };
    assert_eq!(run(1234), run(1234), "one seed, one sequence");
    assert_ne!(run(1234), run(4321));
    let (a, b, c, _) = run(1234);
    assert!(
        a != 0 && b != 0 && c != 0,
        "the rolls are not all zero: {a} {b} {c}"
    );
    // The event rolls and the reference read are three steps of one
    // sequence.
    let mut walk = SeededRandom::new(0);
    walk.set_seed(1234);
    assert_eq!(a, walk.range_inclusive(0, 999_999));
    assert_eq!(b, walk.range_inclusive(0, 999_999));
    assert_eq!(c, walk.range_inclusive(0, 999_999));
    // The event roll moved the generator the variable reads.
    let (_, _, _, state) = run(1234);
    assert_ne!(state, 1234);
    // Writing 110 from an event re-seeds what the next event roll uses.
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            command(121, &[SEED, 77, 0, 0]),
            command(121, &[2_000_000, 0, 999_999, 0x6000]),
        ],
    );
    interpreter.resume(NONE, &mut world);
    let mut expected = SeededRandom::new(0);
    expected.set_seed(77);
    assert_eq!(
        world.variables.get_int(SCOPE, 2_000_000),
        expected.range_inclusive(0, 999_999)
    );
    assert!(world.random().is_shared_with(world.variables.random()));
}

#[test]
fn random_operations_roll_inside_the_range() {
    // "Select an enemy group at random": 121 [C11, 1, 3, 0x6000];
    // "±20,000 range"; percentage checks with -=.
    let roll = |a: i32, b: i32, flags: i32, seed: u64| {
        let mut world = EventWorld::default();
        world.set_random(SeededRandom::new(seed));
        world.variables.set_int(SCOPE, 2_000_000, 1_000);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(121, &[2_000_000, a, b, flags])]);
        interpreter.resume(NONE, &mut world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    let groups: Vec<i32> = (0..300).map(|seed| roll(1, 3, 0x6000, seed)).collect();
    assert!(groups.iter().all(|g| (1..=3).contains(g)));
    for group in 1..=3 {
        assert!(groups.contains(&group), "group {group} is picked");
    }
    let spread: Vec<i32> = (0..300)
        .map(|seed| roll(-20_000, 20_000, 0x6000, seed))
        .collect();
    assert!(spread.iter().all(|v| (-20_000..=20_000).contains(v)));
    let checks: Vec<i32> = (0..300).map(|seed| roll(0, 99, 0x6200, seed)).collect();
    assert!(
        checks.iter().all(|v| (901..=1_000).contains(v)),
        "1000 -= 0..=99"
    );
    assert_eq!(roll(0, 99, 0x6000, 7), roll(0, 99, 0x6000, 7), "same seed");
    assert_eq!(roll(4, 4, 0x6000, 1), 4);
}

/// Runs `commands` to the end and returns the world.
fn world_after(commands: &[EventCommand]) -> EventWorld {
    run_to_end(commands, EventWorld::default())
}

fn picture(int_args: &[i32], text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(150, int_args)
    }
}

#[test]
fn a_window_from_a_string_variable_expands_the_stored_template() {
    use crate::picture::PictureSource;
    use crate::test_support::{db_type, field, row};
    use wolf_parsers::{DbValueIndex, WolfDatabase};
    // The UTF-8 3.x game CE 429, the name tag: `122 [C9 <- UDB type 16 data 0
    // field 0]` stores the text `\udb[41:\v[70]:0]`, and the type-4 show
    // `150 [4160, 12050, ...]` takes the window image from C9; the
    // nested codes expand to the menu type's window file (type 41 data
    // `V[70]`).
    let string_type = |text: &str| {
        db_type(
            "Strings",
            vec![field("File", 0, DbValueIndex::String(0))],
            vec![row(vec![], &[text])],
        )
    };
    let mut types: Vec<_> = (0..42).map(|_| string_type("")).collect();
    types[16] = string_type("\\udb[41:\\v[70]:0]");
    types[41] = db_type(
        "Menu types",
        vec![field("Window", 0, DbValueIndex::String(0))],
        vec![
            row(vec![], &["SystemFile/Window_blue.png"]),
            row(vec![], &["SystemFile/Window_tropical.png"]),
        ],
    );
    let body = vec![
        command(122, &[1_600_009, 1, 1_016_000_000]),
        picture(
            &[4160, 12050, 0, 120, 20, 1, 255, 70, 153, 100, 0, 1_600_009],
            "",
        ),
    ];
    let events = vec![test_common_event(429, "name tag", 0, 0, None, body)];
    let mut world = world_with(events);
    world.databases = crate::database::Databases::new(
        Some(WolfDatabase {
            is_utf8: true,
            types,
        }),
        None,
        None,
    );
    let call = [command(210, &[500_429, 0])];
    let window = |world: &EventWorld| {
        world
            .pictures
            .get(12050)
            .expect("picture 12050")
            .source
            .clone()
    };
    let file = |name: &str| PictureSource::Window {
        file: name.to_owned(),
        width: 120,
        height: 20,
    };
    let mut world = run_to_end(&call, world);
    assert_eq!(window(&world), file("SystemFile/Window_blue.png"));
    // The menu type index is read when the picture is shown.
    world.variables.set_int(SCOPE, 2_000_070, 1);
    let world = run_to_end(&call, world);
    assert_eq!(window(&world), file("SystemFile/Window_tropical.png"));
}

#[test]
fn a_file_picture_from_a_string_variable_expands_its_codes_too() {
    use crate::picture::PictureSource;
    let mut world = EventWorld::default();
    world
        .variables
        .set_string(3_000_000, "Picture/Face_\\v[3].png");
    world.variables.set_int(SCOPE, 2_000_003, 4);
    let show = picture(&[4112, 7, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[show]);
    while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    assert_eq!(
        world.pictures.get(7).expect("picture").source,
        PictureSource::File("Picture/Face_4.png".to_owned())
    );
}

#[test]
fn a_picture_file_loses_the_line_end_a_windows_editor_left_on_it() {
    use crate::picture::PictureSource;
    // A name typed on Windows can end in CR LF.
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_000, "Picture/B.png\r\n ");
    let literal = picture(&[0, 3, 0, 1, 1, 1, 255, 0, 0, 100, 0], "Picture/A.png\r\n");
    let from_variable = picture(&[16, 4, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
    let world = run_to_end(&[literal, from_variable], world);
    let file = |id| world.pictures.get(id).expect("picture").source.clone();
    assert_eq!(file(3), PictureSource::File("Picture/A.png".to_owned()));
    assert_eq!(file(4), PictureSource::File("Picture/B.png".to_owned()));
}

#[test]
fn pictures_show_move_and_erase() {
    use crate::picture::{Anchor, PictureSource};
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
    world.pictures.apply(crate::picture::PictureCommand {
        ids: (8, 8),
        delay: 0,
        action: crate::picture::PictureAction::Erase { duration: 0 },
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
    interpreter.resume(NONE, &mut world);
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
fn editor_debug_commands_are_silent_no_ops() {
    // CE 112 "Create Equipment List" runs 107 at line 11:
    // Game.exe's two handlers only set a flag and report success.
    let mut world = EventWorld::default();
    let commands = [command(106, &[]), command(107, &[])];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!((OPCODE_DEBUG_TEXT, OPCODE_CLEAR_DEBUG_TEXT), (106, 107));
}

#[test]
fn a_shown_picture_is_white_unless_the_color_is_given_or_kept() {
    // CE 93: an empty slot shows 12040 + slot in [60, 60, 100]; the
    // equipped item shows the same picture with 11 arguments and is
    // white again.
    let blue = [
        32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 33_554_432, 0, 0, 60, 60, 100,
    ];
    let white = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0];
    let same = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 16_777_216, 0];
    let color = |world: &EventWorld| {
        let shown = world.pictures.get(12_040).unwrap();
        (shown.look.color, shown.target().color)
    };
    let world = world_after(&[picture(&blue, "Hi")]);
    assert_eq!(color(&world), ([60, 60, 100], [60, 60, 100]));
    // Omitted, or a color flag of 0: reset to white.
    let world = run_to_end(&[picture(&white, "Hi")], world);
    assert_eq!(color(&world), ([100; 3], [100; 3]));
    let world = world_after(&[picture(&blue, "Hi"), picture(&white, "Hi")]);
    assert_eq!(color(&world).1, [100; 3]);
    let zero_flag = [
        32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 0, 0, 0, 60, 60, 100,
    ];
    let world = world_after(&[picture(&blue, "Hi"), picture(&zero_flag, "Hi")]);
    assert_eq!(color(&world).1, [100; 3]);
    // COLOR_SAME keeps what the picture had.
    let world = world_after(&[picture(&blue, "Hi"), picture(&same, "Hi")]);
    assert_eq!(color(&world).1, [60, 60, 100]);
}

#[test]
fn text_pictures_expand_their_codes() {
    use crate::picture::PictureSource;
    // CE 39 "Switch Pixel Movement" debug text, C11 = 3, C12 = -4
    // (passed as call arguments 0 and 1 here).
    let debug = picture(
        &[32, 999_888, 0, 1, 1, 1, 255, 0, 0, 100, 0],
        "\\E\\f[12]Speed X \\cself[0] Y \\cself[1]",
    );
    let events = vec![test_common_event(39, "debug", 2, 0, None, vec![debug])];
    let world = run_to_end(&[command(210, &[500_039, 2, 3, -4])], world_with(events));
    let Some(PictureSource::Text(text)) = world.pictures.get(999_888).map(|p| &p.source) else {
        panic!("text picture 999888");
    };
    assert_eq!(text.plain(), "Speed X 3 Y -4");
    // Erase, reset delay and a delayed move.
    let world = world_after(&[
        picture(&[32, 1, 0, 1, 1, 1, 255, 0, 0, 100, 0], "<C>Hi"),
        command(150, &[67, 1]),
        command(150, &[2, 1, 0, 3]),
    ]);
    assert!(world.pictures.get(1).is_some(), "erase waits its delay");
    let mut world = world;
    for _ in 0..3 {
        world.pictures.tick();
    }
    assert!(world.pictures.get(1).is_none());
}

#[test]
fn pictures_take_files_and_variable_arguments() {
    use crate::picture::PictureSource;
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_005, 42);
    world
        .variables
        .set_string(3_000_001, "Picture/FaceGraphic_Edy.png");
    let world = run_to_end(
        &[
            // File by string variable S1, at (V5, 8), anchor bottom-right.
            command(
                150,
                &[0x4010, 3, 0, 1, 1, 1, 128, 2_000_005, 8, 50, 0, 3_000_001],
            ),
            picture(&[0, 4, 0, 2, 3, 2, 255, 0, 0, 100, 0], "Picture/Test.png"),
        ],
        world,
    );
    let face = world.pictures.get(3).unwrap();
    assert_eq!(
        face.source,
        PictureSource::File("Picture/FaceGraphic_Edy.png".to_owned())
    );
    assert_eq!((face.look.x, face.look.y, face.look.opacity), (42, 8, 128));
    assert_eq!((face.look.zoom_width, face.look.zoom_height), (50, 50));
    assert_eq!(face.anchor, crate::picture::Anchor::BottomRight);
    let sheet = world.pictures.get(4).unwrap();
    assert_eq!((sheet.divisions, sheet.pattern), ((2, 3), 2));
}

/// Map 3, 20 x 15 tiles: the hero on (7, 11) facing up; event 7 (the
/// running event, [`SCOPE`]) half a tile left of (5, 3) on page 1
/// (trigger 1, range 2 x 0); event 12 on (2, 2) with no page.
fn info_map() -> MapInfo {
    use crate::contact::HalfPoint;
    use crate::map_info::{CharacterInfo, EventInfo};
    let event = |id, x, y, page| CharacterInfo {
        position: HalfPoint { x, y },
        direction: 4,
        event: Some(EventInfo {
            id,
            page,
            trigger: 1,
            range: (2, 0),
            erased: false,
        }),
        ..CharacterInfo::default()
    };
    MapInfo {
        map_id: 3,
        size: (20, 15),
        hero: CharacterInfo {
            position: HalfPoint::of_tile(7, 11),
            direction: 8,
            event: None,
            ..CharacterInfo::default()
        },
        events: vec![event(7, 9, 6, Some(0)), event(12, 4, 4, None)],
        ..MapInfo::default()
    }
}

/// Runs `commands` as event 7 on [`info_map`]; returns `V[0..n]` and the
/// indices of the commands skipped.
fn read_info(commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
    read_info_on(info_map(), commands, n)
}

/// Like [`read_info`], on `map`.
fn read_info_on(map: MapInfo, commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
    let mut world = EventWorld {
        map_info: map,
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_090, 12);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    interpreter.resume(NONE, &mut world);
    let values = (0..n)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    let skipped = interpreter.take_unsupported();
    (values, skipped.iter().map(|s| s.index).collect())
}

#[test]
fn info_reads_characters() {
    let read = |i: i32, character, field| command(124, &[2_000_000 + i, 0x1000, character, field]);
    let (values, skipped) = read_info(
        &[
            // The hero: tile, precise position, direction (Sample Game
            // "Random Encounter" reads fields 0 and 1).
            read(0, -2, 0),
            read(1, -2, 1),
            read(2, -2, 2),
            read(3, -2, 3),
            read(4, -2, 5),
            // This event (-1): its half-tile position truncates.
            read(5, -1, 0),
            read(6, -1, 1),
            read(7, -1, 2),
            read(8, -1, 10),
            read(9, -1, 12),
            read(10, -1, 13),
            read(11, -1, 14),
            read(12, -1, 15),
            // Event 12 by reference (`V[90]`): no page.
            read(13, 2_000_090, 12),
            read(14, 2_000_090, 13),
            // No event 99: -1; past the field switch: 0.
            read(15, 99, 0),
            read(16, -2, 31),
            // A follower is not kept on the map: -1; the hero's height
            // off the ground is 0.
            read(17, -3, 0),
            read(18, -2, 4),
        ],
        19,
    );
    assert_eq!(
        values,
        [
            7, 11, 14, 22, 8, // hero
            4, 3, 9, 7, 1, 1, 2, 0, // event 7
            0, -1, // event 12
            -1, 0, // missing, beyond
            -1, 0, // follower, height
        ]
    );
    assert_eq!(skipped, [] as [usize; 0]);
}

/// [`info_map`] with a 4 x 3 grid of 2 layers: tile `100 + cell` on
/// layer 0, `7` on layer 1 at (1, 1) only, tag 3 at (1, 1), a wall at
/// (2, 1); event 7 stands on tile (4, 3) off the grid, and event 12 on
/// (2, 2) is solid.
fn gridded_info_map() -> MapInfo {
    use crate::map_info::MapGrid;
    let mut tiles: Vec<u32> = (0..12).map(|cell| 100 + cell).collect();
    tiles.extend((0..12).map(|cell| if cell == 5 { 7 } else { 0 }));
    let mut tags = vec![0; 12];
    tags[5] = 3;
    // Layer 0 tags (1, 1) with 2, layer 1 with 3.
    let mut layer_tags = vec![0; 24];
    layer_tags[5] = 2;
    layer_tags[12 + 5] = 3;
    let mut passable = vec![true; 12];
    passable[6] = false;
    let mut map = info_map();
    map.events[1].position = crate::contact::HalfPoint::of_tile(3, 0);
    map.events[1].solid = true;
    map.grid = std::sync::Arc::new(MapGrid {
        size: (4, 3),
        layers: 2,
        tiles,
        tags,
        layer_tags,
        passable,
        tileset: None,
    });
    map
}

#[test]
fn info_reads_map_coordinates() {
    // Header: source 2 (`0x2000`) with the sub-mode in bits 16..20.
    let read = |i: i32, sub_mode: i32, x, y| {
        command(124, &[2_000_000 + i, 0x2000 | (sub_mode << 16), x, y])
    };
    let (values, skipped) = read_info_on(
        gridded_info_map(),
        &[
            read(0, 0, 1, 1),   // terrain tag
            read(1, 0, 0, 0),   // no tag
            read(2, 1, 3, 0),   // event 12 stands there
            read(3, 1, 0, 2),   // nobody
            read(4, 3, 0, 0),   // open
            read(5, 3, 2, 1),   // wall
            read(6, 3, 3, 0),   // solid event
            read(7, 3, 9, 9),   // off the map
            read(8, 8, 1, 1),   // layer 1 tag
            read(9, 9, 1, 1),   // layer 2 tag
            read(10, 10, 1, 1), // no third layer: skipped
            read(11, 2, 2, 1),  // tile only: wall
            read(12, 2, 3, 0),  // tile only: open under a solid event
            read(13, 4, 1, 1),  // top chip: layer 1's
            read(14, 4, 0, 0),  // top chip: layer 0's
            read(15, 5, 1, 1),  // layer 1 chip
            read(16, 6, 1, 1),  // layer 2 chip
            read(17, 7, 1, 1),  // no third layer: skipped
            read(18, 4, 9, 9),  // off the map: the sibling reads' 0
            read(19, 6, -1, 0),
            read(20, 9, 9, 9),
        ],
        21,
    );
    assert_eq!(
        values[..17],
        [3, 0, 12, -1, 0, 1, 1, 1, 2, 3, 0, 1, 0, 7, 100, 105, 7]
    );
    assert_eq!(values[18..], [0, 0, 0]);
    assert_eq!(skipped, [10, 17]);
}

#[test]
fn info_reads_map_coordinates_in_half_tiles_through_references() {
    // `0x0020` halves the coordinates; they are references like any
    // other (`V[90]` is 12, so (12 / 2, ..) is off this 4 x 3 grid).
    let (values, skipped) = read_info_on(
        gridded_info_map(),
        &[
            command(124, &[2_000_000, 0x2000 | (5 << 16) | 0x20, 2, 2]),
            command(124, &[2_000_001, 0x2000 | (5 << 16), 2_000_090, 0]),
        ],
        2,
    );
    // The second tile is off the grid: the chip reads 0.
    assert_eq!(values, [105, 0]);
    assert_eq!(skipped, [] as [usize; 0]);
}

/// [`info_map`] resized to a 20 x 15 map of 32 px tiles with the camera
/// at (64, 32), as CE 40's conversions see it.
fn screen_info_map() -> MapInfo {
    MapInfo {
        tile_size: 32,
        camera: (64, 32),
        ..info_map()
    }
}

#[test]
fn info_converts_a_screen_point_to_a_tile_with_the_wide_sub_mode_field() {
    // CE 40's headers `0x982000` / `0x992000` (sub-modes 0x98 / 0x99),
    // read at the mouse position held in system variables 71 / 72.
    let mut world = EventWorld {
        map_info: screen_info_map(),
        ..EventWorld::default()
    };
    world.variables.system.insert(71, 100);
    world.variables.system.insert(72, 70);
    let commands = [
        command(124, &[2_000_000, 9_969_664, 9_000_071, 9_000_072]),
        command(124, &[2_000_001, 10_035_200, 9_000_071, 9_000_072]),
        // Half tiles and world pixels, 154 / 155 and 161 / 162.
        command(
            124,
            &[2_000_002, 0x2000 | (0x9a << 16), 9_000_071, 9_000_072],
        ),
        command(
            124,
            &[2_000_003, 0x2000 | (0x9b << 16), 9_000_071, 9_000_072],
        ),
        command(
            124,
            &[2_000_004, 0x2000 | (0xa1 << 16), 9_000_071, 9_000_072],
        ),
        command(
            124,
            &[2_000_005, 0x2000 | (0xa2 << 16), 9_000_071, 9_000_072],
        ),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let values: Vec<i32> = (0..6)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    assert_eq!(values, [5, 3, 10, 6, 164, 102]);
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn info_converts_a_tile_to_its_screen_centre() {
    // CE 40's headers `0x162000` / `0x172000` (sub-modes 0x16 / 0x17),
    // tile units; with `0x20` the arguments are half tiles.
    let mut world = EventWorld {
        map_info: screen_info_map(),
        ..EventWorld::default()
    };
    let commands = [
        command(124, &[2_000_000, 1_449_984, 5, 3]),
        command(124, &[2_000_001, 1_515_520, 5, 3]),
        command(124, &[2_000_002, 1_449_984 | 0x20, 10, 6]),
        command(124, &[2_000_003, 1_515_520 | 0x20, 10, 6]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let values: Vec<i32> = (0..4)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    assert_eq!(values, [112, 80, 104, 72]);
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn info_conversions_follow_the_map_zoom() {
    let mut world = EventWorld {
        map_info: screen_info_map(),
        ..EventWorld::default()
    };
    world.map_zoom.change(160, 120, 200, 0);
    world.variables.system.insert(71, 64);
    world.variables.system.insert(72, 40);
    let commands = [
        command(124, &[2_000_000, 1_449_984, 5, 3]),
        command(124, &[2_000_001, 1_515_520, 5, 3]),
        command(124, &[2_000_002, 9_969_664, 9_000_071, 9_000_072]),
        command(124, &[2_000_003, 10_035_200, 9_000_071, 9_000_072]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let values: Vec<i32> = (0..4)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    // Tile (5, 3) is centred at screen (64, 40), and that point is in it.
    assert_eq!(values, [64, 40, 5, 3]);
}

/// Collects every warning logged in this process.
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
    // The command 124 form CE 40 used to lose without a trace.
    log::set_logger(&WARNINGS).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let unknown = command(124, &[2_000_000, 0x2000 | (0x1f << 16), 77_001, 77_002]);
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
fn info_still_skips_a_sub_mode_the_engine_cannot_read() {
    // Sub-mode 0x1f is outside 0..=30 + 150..=162's modelled set.
    let (values, skipped) = read_info_on(
        screen_info_map(),
        &[command(124, &[2_000_000, 0x2000 | (0x1f << 16), 1, 1])],
        1,
    );
    assert_eq!((values[0], skipped), (0, vec![0]));
}

#[test]
fn info_reads_the_map_size_and_id_with_the_header_bit_common_event_40_sets() {
    // CE 40's `124 [C40, 0x3040, 0]`, `[C44, 0x3040, 15]` and `[C45,
    // 0x3040, 16]` (native click-move notes, section 2) read the map ID
    // and size. Sources 1..3 never read bit 0x40: it changes none of
    // these reads, and Game.exe has no check that rejects a field read
    // with it (`124 [1600012, 12352, 26]` reads a character field).
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3040, field]);
    let (values, skipped) = read_info(&[read(0, 0), read(1, 15), read(2, 16), read(3, 14)], 4);
    assert_eq!(values, [3, 20, 15, 7]);
    assert_eq!(skipped, [] as [usize; 0]);
}

#[test]
fn info_reads_system_information() {
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
    let (values, skipped) = read_info(
        &[
            read(0, 0),
            read(1, 14),
            read(2, 15),
            read(3, 16),
            read(4, 17),
            read(5, 36),
            // Playing BGS Number: -1 when none plays.
            read(6, 2),
            // Sources 0 and 5..15 write nothing.
            command(124, &[2_000_007, 0x5000, 0]),
        ],
        8,
    );
    assert_eq!(values, [3, 7, 20, 15, -1, 0, -1, 0]);
    assert_eq!(skipped, []);
}

#[test]
fn info_reads_the_mouse() {
    // A mouse-driven game polls the pointer with source 3 fields
    // 7..=13, 20, 21 and 29.
    let map = MapInfo {
        tile_size: 32,
        ..info_map()
    };
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
    let fields = [7, 8, 9, 10, 11, 12, 13, 20, 21, 29];
    let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
    let run = |mouse: MouseState| {
        let mut world = EventWorld {
            map_info: map.clone(),
            ..EventWorld::default()
        };
        world.variables.system.insert(SYSTEM_SCREEN_WIDTH, 640);
        world.variables.system.insert(SYSTEM_SCREEN_HEIGHT, 480);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        let input = ControlInput::press(InputSnapshot {
            mouse,
            ..InputSnapshot::NONE
        });
        interpreter.resume(input, &mut world);
        let values: Vec<i32> = (0..10)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        (
            values,
            interpreter.take_unsupported().len(),
            world.mouse_polled,
        )
    };
    // Over map event 7's tile (4, 3): the buttons, wheel, moves, event, the
    // position and "inside".
    let on_event = MouseState {
        x: 4 * 32 + 5,
        y: 3 * 32 + 5,
        left: true,
        right: false,
        middle: true,
        wheel: -2,
        dx: 6,
        dy: -3,
        inside: true,
    };
    let (values, skipped, polled) = run(on_event);
    assert_eq!(values, [1, 0, 1, -2, 6, -3, 7, 133, 101, 1]);
    assert_eq!((skipped, polled), (0, true));
    // Event 12's tile (2, 2), the hero's tile (7, 11), and a tile of no one.
    let at = |tile: (i32, i32)| MouseState {
        x: tile.0 * 32 + 1,
        y: tile.1 * 32 + 1,
        ..MouseState::NONE
    };
    assert_eq!(run(at((2, 2))).0[6], 12);
    assert_eq!(run(at((7, 11))).0[6], 0);
    assert_eq!(run(at((18, 0))).0[6], -1);
    // Outside the window: the position held to the screen, "inside" 0.
    let (values, ..) = run(MouseState {
        x: 700,
        y: -5,
        ..MouseState::NONE
    });
    assert_eq!((values[7], values[8], values[9]), (639, 0, 0));
    // A read of another field is not a read of the mouse.
    assert!(!reads_mouse_info(&read(0, 14)));
    assert!(reads_mouse_info(&read(0, 29)));
}

#[test]
fn info_reads_audio_positions_and_untraced_fields_as_zero() {
    // Map 120's CE 392 reads the BGM position (field 3); the BGS
    // position and the lengths, and the table's other cases, read 0.
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
    let fields = [3, 4, 5, 6, 8, 35];
    let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
    let (values, skipped) = read_info(&commands, 6);
    assert_eq!(values, [0; 6]);
    assert_eq!(skipped, []);
}

#[test]
fn info_reads_the_caller_and_common_event() {
    // CE 40 called by event 7 reads its caller's ID and its own.
    let body = vec![
        command(124, &[2_000_000, 0x3000, 14]),
        command(124, &[2_000_001, 0x3000, 17]),
        command(124, &[2_000_002, 0x1000, -1, 10]),
    ];
    let mut world = world_with(vec![test_common_event(40, "ce", 0, 0, None, body.clone())]);
    world.map_info = info_map();
    let world = run_to_end(&[command(210, &[500_040, 0])], world);
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!((v(0), v(1), v(2)), (7, 40, 7));
    // A common event a trigger started has no map event: -1.
    let mut world = EventWorld {
        map_info: info_map(),
        ..EventWorld::default()
    };
    let scope = crate::parallel::trigger_scope(3);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(scope, &body);
    interpreter.resume(NONE, &mut world);
    let v = |n| world.variables.get_int(scope, 2_000_000 + n);
    assert_eq!((v(0), v(1), v(2)), (-1, -1, -1));
}

/// Images 96 x 64; text 6 px per character, 12 px per line.
struct TestMetrics;

impl PictureMetrics for TestMetrics {
    fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
        Some((96, 64))
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
        let lines = text.lines.len();
        (
            u32::try_from(widest * 6).unwrap(),
            u32::try_from(lines * 12).unwrap(),
        )
    }
}

#[test]
fn info_reads_pictures() {
    let mut world = EventWorld {
        metrics: Metrics::new(Rc::new(TestMetrics)),
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_021, 7);
    let commands = [
        // CE 181: a damage popup, text picture 7 (`V[21]` holds the ID).
        picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
        command(124, &[2_000_000, 0x4000, 2_000_021, 2]),
        command(124, &[2_000_001, 0x4000, 2_000_021, 3]),
        command(124, &[2_000_002, 0x4000, 2_000_021, 9]),
        command(124, &[2_000_003, 0x4000, 2_000_021, 0]),
        // CE 63: a size halved by `/=` (header 0x4400).
        command(121, &[2_000_004, 50, 0, 0]),
        command(124, &[2_000_004, 0x4400, 7, 2]),
        // No picture 8: -1, or 0 for "Picture in Use?".
        command(124, &[2_000_005, 0x4000, 8, 2]),
        command(124, &[2_000_006, 0x4000, 8, 9]),
        // Indirect destination: `V[7]` names `V[30]` (below 1,000,000
        // is `V[n]`), the result clamped to ±999,999.
        command(121, &[2_000_007, 30, 0, 0]),
        command(124, &[2_000_007, 0x4211, 7, 2]),
        // Mouse hover: the pointer (0, 0) is off the picture at (40, 30).
        command(124, &[2_000_008, 0x4000, 7, 8]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!((v(0), v(1), v(2), v(3)), (24, 12, 1, 40));
    assert_eq!(v(4), 50 / 24);
    assert_eq!((v(5), v(6)), (-1, 0));
    // V[30] = 0 - 24.
    assert_eq!((v(7), v(30)), (30, -24));
    assert_eq!(v(8), 0);
    assert_eq!(interpreter.take_unsupported().len(), 0);
}

#[test]
fn info_field_8_hit_tests_the_picture_at_the_mouse_position() {
    // A text picture "1234" at (40, 30): 24 x 12 pixels, top-left anchor.
    let hover_at = |mouse: (i32, i32), id: i32| {
        let mut world = EventWorld {
            metrics: Metrics::new(Rc::new(TestMetrics)),
            ..EventWorld::default()
        };
        world.variables.system.insert(71, mouse.0);
        world.variables.system.insert(72, mouse.1);
        let commands = [
            picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
            command(124, &[2_000_000, 0x4000, id, 8]),
        ];
        let world = run_to_end(&commands, world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(hover_at((40, 30), 7), 1);
    assert_eq!(hover_at((63, 41), 7), 1);
    assert_eq!(hover_at((64, 41), 7), 0);
    assert_eq!(hover_at((63, 42), 7), 0);
    assert_eq!(hover_at((39, 30), 7), 0);
    assert_eq!(hover_at((40, 30), 8), -1, "no picture 8");
}

#[test]
fn free_transform_pictures_take_their_corners_and_read_them_back() {
    use crate::picture::Corners;
    let mut world = EventWorld {
        metrics: Metrics::new(Rc::new(TestMetrics)),
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_040, 90);
    // Show (header bit 26, file): top-left `[7, 8]` (`V[40]` = 90),
    // top-right `[19, 20]`, bottom-left `[21, 22]`, bottom-right
    // `[23, 24]`; zoom 200 and angle 450 are left alone.
    let mut show = vec![0x0400_0000, 3, 0, 1, 1, 1, 255, 10, 20, 200, 450];
    show.extend([0, 0, 0, 3, 100, 100, 100, 100]);
    show.extend([2_000_040, 30, 20, 120, 100, 120]);
    let read = |dest: i32, field: i32| command(124, &[2_000_000 + dest, 0x4000, 3, field]);
    let mut commands = vec![picture(&show, "Picture/A.png")];
    commands.extend((13..=20).map(|field| read(field, field)));
    commands.extend([read(0, 0), read(1, 1), read(6, 6), read(11, 11)]);
    let world = run_to_end(&commands, world);
    let corners: Corners = [(10, 20), (90, 30), (20, 120), (100, 120)];
    let shown = world.pictures.get(3).unwrap();
    assert_eq!(shown.look.free_transform, Some(corners));
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    let fields: Vec<i32> = (13..=20).map(v).collect();
    assert_eq!(fields, [10, 20, 90, 30, 20, 120, 100, 120]);
    // X and Y: the middle of the corners; angle and zoom untouched.
    assert_eq!((v(0), v(1)), (220 / 4, 290 / 4));
    assert_eq!((v(6), v(11)), (0, 100));

    // A relative move (bit 16) adds to the current corners.
    let mut moved = vec![0x0401_0001, 3, 0, 0, 0, SAME, SAME, -10, 0, SAME, SAME];
    moved.extend([0, 0, 0, 3, 100, 100, 100, 100]);
    moved.extend([0, 5, 0, 0, 10, 10]);
    let world = run_to_end(&[picture(&moved, "")], world);
    assert_eq!(
        world.pictures.get(3).unwrap().look.free_transform,
        Some([(0, 20), (90, 35), (20, 120), (110, 130)])
    );

    // Text pictures do not test the bit: shown as usual.
    let mut text = vec![0x0400_0020, 4, 0, 0, 0, 1, 255, 7, 8, 100, 0];
    text.extend([0; 14]);
    let world = run_to_end(&[picture(&text, "Hi")], world);
    let text = world.pictures.get(4).unwrap();
    assert_eq!((text.look.x, text.look.free_transform), (7, None));
}

#[test]
fn info_reads_the_playing_bgm_number() {
    // CE 188 line 10 keeps the BGM playing before the battle.
    let read = |playing_bgm| {
        let world = EventWorld {
            playing_bgm,
            ..EventWorld::default()
        };
        let world = run_to_end(&[command(124, &[2_000_000, 0x3000, 1])], world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(read(Some(12)), 12);
    assert_eq!(read(None), -1);
}

#[test]
fn effects_shift_and_tint_pictures_in_a_range() {
    let mut world = EventWorld::default();
    for id in [21, 22] {
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    world.variables.set_int(SCOPE, 2_000_021, 21);
    world.variables.set_int(SCOPE, 2_000_066, 140);
    world.variables.set_int(SCOPE, 2_000_067, 36);
    let commands = [
        // CE 178 "Ally Box: Draw One": HP at its place, instantly.
        command(290, &[32, 0, 2_000_021, 2_000_021, 2_000_066, 2_000_067, 0]),
        // A red damage tint on both pictures.
        command(290, &[16, 0, 22, 21, 200, -100, -100]),
        // A checkpoint does nothing.
        command(99, &[0]),
        // Character effect type 4 changes nothing.
        command(290, &[65, 0, -2, 0, 4, 4, 0]),
        // The map's zoom: 200 % around V[66], 120, at once; a zoom
        // below 1 % is 1 %. Map type 1 does not exist.
        command(290, &[2, 0, 0, 0, 2_000_066, 120, 200]),
        command(290, &[2, 0, 0, 0, 160, 120, -5]),
        command(290, &[18, 0, 0, 0, 160, 120, 100]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    let picture = |id| world.pictures.get(id).unwrap();
    assert_eq!(picture(21).effects.offset(), (140, 36));
    assert_eq!(picture(22).effects.offset(), (0, 0));
    assert_eq!(picture(21).effects.tint(), [509, -254, -254]);
    assert_eq!(picture(22).effects.tint(), [509, -254, -254]);
    assert_eq!(
        (world.map_zoom.center(), world.map_zoom.percent()),
        ((160, 120), 1)
    );
    let skipped: Vec<(u32, usize)> = interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect();
    assert_eq!(skipped, [(290, 6)]);
}

#[test]
fn effects_types_8_to_10_switch_picture_patterns_by_mode() {
    // The UTF-8 3.x game map 151 event 0: `[128, 2, -1510, -1510, 1, 4, 0]` (type 8)
    // and `[144, 5, -1520, -1520, 1, 4, 0]` (type 9); type 10 is the
    // round trip.
    let mut world = EventWorld::default();
    for id in [-1520, -1510, 5] {
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    world.variables.set_int(SCOPE, 2_000_010, 3);
    let commands = [
        command(290, &[128, 2, -1510, -1510, 1, 4, 0]),
        command(290, &[144, 5, -1520, -1520, 1, 4, 0]),
        // Operands as references: last pattern from V[10].
        command(290, &[160, 1, 5, 5, 1, 2_000_010, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let tour = |world: &mut EventWorld, ticks: usize| {
        let mut seen = Vec::new();
        for _ in 0..ticks {
            world.pictures.tick();
            seen.push([-1510, -1520, 5].map(|id| world.pictures.get(id).unwrap().shown_pattern()));
        }
        seen
    };
    let seen = tour(&mut world, 12);
    // One (interval 2) stops at 4, Loop (interval 5) is on 2 after the
    // 5th tick and 3 after the 10th, Round Trip (interval 1) bounces
    // between 1 and 3.
    assert_eq!(seen[0], [1, 1, 2]);
    assert_eq!(seen[1], [2, 1, 3]);
    assert_eq!(seen[4], [3, 2, 2]);
    assert_eq!(seen[11], [4, 3, 1]);
}

#[test]
fn effects_type_7_pulses_the_pictures_in_its_range_only() {
    // CE 40's click-move marker: `[112, 10, 1600090, 1600090, 12, 12, 2]`.
    // CE 40 line 172: the picture ID is the event's own `C[90]`.
    let marker = test_common_event(
        40,
        "Click move",
        0,
        0,
        None,
        vec![
            command(121, &[1_600_090, 7, 0, 0]),
            command(290, &[112, 10, 1_600_090, 1_600_090, 12, 12, 2]),
        ],
    );
    let mut world = world_with(vec![marker]);
    for id in [6, 7] {
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    let commands = [command(210, &[500_040, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    for _ in 0..10 {
        world.pictures.tick();
    }
    let delta = |id| world.pictures.get(id).unwrap().effects.zoom_delta();
    assert_eq!(delta(7), (12.0, 12.0));
    assert_eq!(delta(6), (0.0, 0.0));
    // Type 29 is not decoded.
    let commands = [command(290, &[464, 10, 7, 7, 12, 12, 2])];
    assert_eq!(skipped_running(&mut world, &commands), [(290, 0)]);
}

#[test]
fn effects_type_4_zooms_the_pictures_in_its_range_about_a_point() {
    // `[header, duration, first, last, X, Y, percent]`, header `0x40`.
    let mut world = EventWorld::default();
    for id in [6, 7, 8] {
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    let commands = [command(290, &[64, 10, 8, 7, 160, 120, 300])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let zoom = |world: &EventWorld, id| world.pictures.get(id).unwrap().effects.zoom();
    assert_eq!(zoom(&world, 6), None, "outside the range");
    for _ in 0..10 {
        world.pictures.tick();
    }
    let wanted = Some(crate::picture_effect::ZoomLook {
        centre: (160, 120),
        percent: 300,
    });
    assert_eq!(zoom(&world, 7), wanted);
    assert_eq!(zoom(&world, 8), wanted);
    assert_eq!(zoom(&world, 6), None);
}

#[test]
fn every_effect_type_takes_a_duration_divided_by_the_frame_step() {
    // Game.exe divides a duration of 2 or more by the frame step
    // before any type reads it (spec 21.2); 0 and 1 are left alone.
    let zoom_percent = |frame_step: u32, duration: i32, ticks: usize| {
        let mut world = EventWorld::default();
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (7, 7),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        world.frame_step = frame_step;
        let commands = [command(290, &[64, duration, 7, 7, 160, 120, 300])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        (0..ticks).for_each(|_| world.pictures.tick());
        world
            .pictures
            .get(7)
            .unwrap()
            .effects
            .zoom()
            .map(|zoom| zoom.percent)
    };
    assert_eq!(zoom_percent(1, 10, 5), Some(200), "halfway at full speed");
    assert_eq!(zoom_percent(2, 10, 5), Some(300), "done after 10 / 2");
    assert_eq!(zoom_percent(2, 10, 4), Some(260));
    assert_eq!(zoom_percent(4, 10, 2), Some(300), "10 / 4 = 2");
    assert_eq!(zoom_percent(2, 1, 1), Some(300), "1 is not divided");
}

#[test]
fn auto_pattern_intervals_of_two_or_more_are_divided_by_the_frame_step() {
    let mut world = EventWorld::default();
    world.pictures.apply(crate::picture::PictureCommand {
        ids: (5, 5),
        delay: 0,
        action: crate::picture::PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    world.frame_step = 2;
    // 5 / 2 = 2 frames between changes.
    let commands = [command(290, &[144, 5, 5, 5, 1, 4, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let mut seen = Vec::new();
    for _ in 0..4 {
        world.pictures.tick_measured_by(None, 2);
        seen.push(world.pictures.get(5).unwrap().shown_pattern());
    }
    assert_eq!(seen, [1, 2, 2, 3]);
    // An interval of 1 is not divided (and not made 0).
    let commands = [command(290, &[144, 1, 5, 5, 1, 4, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    world.pictures.tick_measured_by(None, 2);
    assert_eq!(world.pictures.get(5).unwrap().shown_pattern(), 2);
}

#[test]
fn command_290_target_3_is_supported() {
    let mut world = EventWorld::default();
    world.pictures.apply(crate::picture::PictureCommand {
        ids: (4, 4),
        delay: 0,
        action: crate::picture::PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    // A shift and a tint, then the UTF-8 3.x game CE 349's reset of every picture.
    let commands = [
        command(290, &[32, 0, 4, 4, 30, 20, 0]),
        command(290, &[16, 0, 4, 4, 200, -100, -100]),
        command(290, &[3, 0, 0, 0, 0, 0, 0]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    let effects = &world.pictures.get(4).unwrap().effects;
    assert_eq!((effects.offset(), effects.tint()), ((0, 0), [0; 3]));
    assert_eq!(interpreter.take_unsupported(), []);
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
    world.common_events = crate::common_event::CommonEvents::new(&[recurse]);
    for _ in 0..10 {
        if interpreter.resume(NONE, &mut world).is_some() {
            break;
        }
    }
    assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
    assert_eq!(interpreter.take_unsupported(), []);
}

/// Runs `commands` in `SCOPE` to the end; returns the skipped
/// commands' `(opcode, index)`.
fn skipped_running(world: &mut EventWorld, commands: &[EventCommand]) -> Vec<(u32, usize)> {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    while interpreter.resume(NONE, world) != Some(InterpreterSignal::Completed) {}
    interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect()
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
        // Types 4, 6, 17, 49, 51, 52 and 53: accepted, nothing changes.
        command(290, &[0x41, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x61, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x111, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x311, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x331, 0, -2, 0, 0, 0, 0]),
        command(290, &[0x341, 0, -2, 0, 0, 0, 0]),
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
    expected.extend((0..7).map(no_op));
    assert_eq!(changes, expected);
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
fn command_126_sets_the_key_permissions() {
    let mut world = EventWorld::default();
    let commands = [command(126, &[496]), command(126, &[0x2000_0001])];
    assert_eq!(skipped_running(&mut world, &commands), [(126, 1)]);
    assert!(!world.key_permissions.movement.left);
    assert!(world.key_permissions.key_input.left);
    assert_eq!(skipped_running(&mut world, &[command(126, &[240])]), []);
    assert_eq!(world.key_permissions, KeyPermissions::default());
}

#[test]
fn command_126_mode_one_switches_devices_without_a_skip() {
    let mut world = EventWorld::default();
    let commands = [
        command(126, &[0x1000_0100, 165]),
        command(126, &[0x1000_0100, 167]),
        command(126, &[0x1000_0101]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let keys = world.key_permissions.key_input;
    assert!(!keys.dik[65] && !keys.dik[67] && keys.dik[66]);
    assert!(!keys.mouse && keys.pad);
    // A variable reference names the key: the 2_000_000 range is the
    // event's own variables.
    world.variables.set_int(SCOPE, 2_000_001, 150);
    let commands = [command(126, &[0x1000_0100, 2_000_001])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert!(!world.key_permissions.key_input.dik[50]);
    let commands = [
        command(126, &[0x1000_0000, -1]),
        command(126, &[0x1000_0003]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(world.key_permissions, KeyPermissions::default());
}

#[test]
fn command_125_keeps_the_click_move_flags() {
    let mut world = EventWorld::default();
    assert_eq!(world.click_move, None);
    assert_eq!(skipped_running(&mut world, &[command(125, &[1])]), []);
    assert_eq!(world.click_move, Some(1));
    assert_eq!(skipped_running(&mut world, &[command(125, &[0])]), []);
    assert_eq!(world.click_move, Some(0));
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
fn extended_picture_effect_kinds_are_accepted() {
    let mut world = EventWorld::default();
    let show = picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x");
    // The UTF-8 3.x game: kinds 16 (Map 1 event 36), 14 (CE 400) and 21 (Map 136),
    // and the others of 11..=27.
    let mut commands = vec![show];
    commands.extend((11..=27).map(|kind| command(290, &[kind << 4, 0, 1, 1, 255, 0, 0])));
    assert_eq!(skipped_running(&mut world, &commands), []);
    let mut found = |kind: i32| {
        let command = command(290, &[kind << 4, 3, 1, 1, 255, 0, 0]);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut CommonSelves::default(),
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
        };
        effect_command(&command, &scope, 1).map(|picture| picture.action)
    };
    assert_eq!(found(16), Some(PictureAction::Effect(PictureEffect::NoOp)));
    assert_eq!(
        found(14),
        Some(PictureAction::Effect(PictureEffect::Extended {
            kind: 14,
            value: 255,
            duration: 3,
        }))
    );
    assert!(found(29).is_none());
}

#[test]
fn scope_reads_and_writes_another_common_events_self_variables() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    // Running CE 217, as the Title's line 69 does.
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: Some(217),
        event: SCOPE,
        dbs: &mut dbs,
    };
    // CE 218's string slot 5 is unwritten: the empty string.
    assert_eq!(scope.get_string(15_021_805), Some(String::new()));
    assert!(scope.set_string(15_021_805, "Title"));
    assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
    // Numbers and strings do not cross: a string slot is no number, a
    // number slot no string.
    assert_eq!(scope.get_int(15_021_805), 0);
    assert!(!scope.set_int(15_021_805, 4));
    assert!(!scope.set_string(15_025_103, "x"));
    assert_eq!(scope.get_string(15_025_103), None);
    // CE 251's slot 3.
    assert!(scope.set_int(15_025_103, 42));
    assert_eq!(scope.get_int(15_025_103), 42);
    // The running event's own set is separate (`1_600_000 + n`).
    assert_eq!(scope.get_int(1_600_003), 0);
    assert!(scope.set_int(1_600_003, 9));
    assert_eq!(scope.get_int(1_600_003), 9);
    assert_eq!(scope.get_int(15_021_703), 9);
    // The event reference names the same set as the relative one.
    assert_eq!(scope.get_int(15_021_703), scope.get_int(1_600_003));
    assert_eq!(selves.get(218).map(|c| c.string(5)), Some("Title"));
    assert_eq!(selves.int(251, 3), 42);
    assert_eq!(selves.int(217, 3), 9);
    // A map event has no set of its own, but still reaches others'.
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
    };
    assert_eq!(scope.get_int(1_600_003), 0);
    assert!(!scope.set_int(1_600_003, 1));
    assert_eq!(scope.get_int(15_025_103), 42);
    assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
}

#[test]
fn scope_expands_xy_array_codes_from_the_numbered_and_named_arrays() {
    use crate::xy_array::XyTarget;
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let numbered = XyTarget::Numeric(3);
    let named = XyTarget::Named("Route".to_owned());
    dbs.xy_arrays.array_mut(&numbered).set(2, 0, 11);
    dbs.xy_arrays.array_mut(&numbered).set(2, 1, -4);
    dbs.xy_arrays.array_mut(&named).set(0, 0, 5);
    let scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
    };
    let value = |name: &str, arg: &str| scope.value(name, arg);
    assert_eq!(value("xy", "3:2:0").as_deref(), Some("11"));
    assert_eq!(value("xy", "3:2:1").as_deref(), Some("-4"));
    // A cell never written reads 0, so does an array never made.
    assert_eq!(value("xy", "3:2:2").as_deref(), Some("0"));
    assert_eq!(value("xy", "9:0:0").as_deref(), Some("0"));
    // Without a row the whole column comes, one row to a line.
    assert_eq!(value("xy", "3:2").as_deref(), Some("11\n-4"));
    assert_eq!(value("xy", "3:7").as_deref(), Some(""));
    // The named store is its own namespace.
    assert_eq!(value("xyN", "Route:0:0").as_deref(), Some("5"));
    assert_eq!(value("xyN", "3:2:0").as_deref(), Some("0"));
    assert_eq!(value("xyN", "Route:0").as_deref(), Some("5"));
    // With the array alone, the matrix: columns by tabs, rows by lines.
    assert_eq!(value("xy", "3").as_deref(), Some("0\t0\t11\n0\t0\t-4"));
    assert_eq!(value("xyN", "Route").as_deref(), Some("5"));
    assert_eq!(value("xy", "9").as_deref(), Some(""), "never made");
    // Malformed arguments stay as written.
    assert_eq!(value("xy", "a"), None);
    assert_eq!(value("xy", "a:b:c"), None);
    assert_eq!(value("xy", "3:1:2:3"), None);
    // Through the text expander, beside other codes.
    assert_eq!(
        expand_values(r"\xy[3:2:0]/\xyN[Route:0:0]", |n, a| scope.value(n, a)),
        "11/5"
    );
}

#[test]
fn scope_reads_a_random_reference_and_refuses_to_write_it() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
    };
    assert_eq!(scope.get_int(8_000_000), 0);
    assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
    assert!(!scope.set_int(8_000_003, 9));
    assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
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
        // The followers are not simulated: nothing happens.
        command(290, &[1, 5, -3, 0, 0, 0, 0]),
        // The UTF-8 3.x game map 151 event 4: Blink A (type 2) and Blink B (type 3,
        // interval 0 = off) on the hero; the colour from V[4] too.
        command(290, &[33, 5, -2, 0, -40, -40, -35]),
        command(290, &[49, 0, -2, 0, -30, -30, 2_000_004]),
        // Type 4 is accepted and changes nothing.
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
        ]
    );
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
        command(150, &[0x0400_0000, 1]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let skipped: Vec<(u32, Option<u32>, usize)> = interpreter
        .take_unsupported()
        .into_iter()
        .map(|u| (u.opcode, u.common_event, u.index))
        .collect();
    assert_eq!(skipped, [(222, Some(5), 0), (999, None, 2), (150, None, 3)]);
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    assert!(
        interpreter.take_unsupported().is_empty(),
        "already reported"
    );
}

fn label(opcode: u32, name: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(opcode, &[])
    }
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
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 3);
    // A missing label is skipped and reported.
    let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("on"));
    assert_eq!(interpreter.take_unsupported().len(), 1);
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
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [3, 2, 2]);
    // A 179 entered by a jump has count 0: its `498` ends it, whatever
    // passes it had left.
    let (mut interpreter, mut world) = run(&subroutine_loop(command(179, &[5])));
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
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
    assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
    assert_eq!([v(&world, 0), v(&world, 1)], [0, 2]);
}

#[test]
fn missing_labels_are_skipped() {
    let (mut interpreter, mut world) = run(&[label(213, "nowhere"), message("on")]);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("on"));
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn variable_ranges_cover_dest_to_dest_plus_n() {
    // CE 85: "X, Y, width, height" in tenths, divided by 10.
    let mut world = EventWorld::default();
    for (i, v) in [100, 250, 3_000, 75, 9].into_iter().enumerate() {
        world
            .variables
            .set_int(SCOPE, 2_000_022 + i32::try_from(i).unwrap(), v);
    }
    let world = run_to_end(&[command(121, &[2_000_022, 10, 0, 0x10400, 3])], world);
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!([v(22), v(23), v(24), v(25), v(26)], [10, 25, 300, 7, 9]);
    // Random per variable: CE 74 adds 0..=9 to ten growth rates.
    let world = run_to_end(
        &[command(121, &[2_000_033, 0, 9, 0x16100, 9])],
        EventWorld::default(),
    );
    let rolled: Vec<i32> = (33..=42)
        .map(|n| world.variables.get_int(SCOPE, 2_000_000 + n))
        .collect();
    assert!(rolled.iter().all(|r| (0..=9).contains(r)));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_043), 0);
}

#[test]
fn command_211_targets() {
    use EventTarget::{CommonEvent, MapEvent};
    // Map events below 500,000; negative IDs name none.
    assert_eq!(event_target(7, None, 10), MapEvent(7));
    assert_eq!(event_target(-1, Some(3), 10), EventTarget::None);
    // Common events by ID, not checked against the list.
    assert_eq!(event_target(500_004, None, 10), CommonEvent(4));
    assert_eq!(event_target(599_999, None, 10), CommonEvent(99_999));
    // Relative: 600100 is the running common event (CE 126 opens the
    // menu with 600101, its next one); clamped into the list.
    assert_eq!(event_target(600_101, Some(126), 200), CommonEvent(127));
    assert_eq!(event_target(600_100, Some(126), 200), CommonEvent(126));
    assert_eq!(event_target(600_000, Some(5), 200), CommonEvent(0));
    assert_eq!(event_target(600_150, Some(190), 200), CommonEvent(199));
    // Outside a common event the running one is -1.
    assert_eq!(event_target(600_101, None, 200), CommonEvent(0));
    assert_eq!(event_target(600_103, None, 200), CommonEvent(2));
    // No common events: the clamp gives -1, and `% 500000` 499999.
    assert_eq!(event_target(600_101, None, 0), CommonEvent(499_999));
    assert_eq!(event_target(i32::MAX, Some(1), 3), CommonEvent(2));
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
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(
        world.erase_requests,
        [EraseRequest {
            event_id: 12,
            frames: 0,
            map_id: None
        }]
    );
    // A negative resolved target names no event.
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert_eq!(world.erase_requests.len(), 1);
    // -1 is the running event, which ends there.
    assert_eq!(
        interpreter.resume(NONE, &mut world),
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
        assert_eq!(interpreter.resume(NONE, &mut world), None);
    }
    assert!(interpreter.is_running());
    assert!(world.erase_requests.is_empty());
    assert_eq!(interpreter.take_unsupported().len(), 1, "reported once");
}

#[test]
fn sound_command_forms_of_the_trace() {
    // BGS on channel `int_args[8]`, SE delay `[1]` / channel
    // `[6]` / pan `[7]`, stops by row -1, settings byte 39, actions
    // 1..3 doing nothing the engine models.
    let sound = |args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, args)
    };
    let commands = [
        // BGS file on channel 3, fade 20, start 500 ms, pan -255.
        sound(
            &[0x0200_0010, 20, 0, 500, 70, 0, 0, -255, 3],
            "BGS/rain.ogg",
        ),
        // BGS row 0xFFFF on channel -1: stop every channel over 5.
        sound(&[0x00FF_FF10, 5, 0, 0, 0, 0, 0, 0, -1], ""),
        // SE file, delay `C`-like 4 frames, channel 2, pan 255; volume
        // 0 under settings byte 39.
        sound(
            &[0x0200_0020, 4, 0, 0, 0, 0, 2, 255],
            "SE/Effect_Healing1_panop.ogg",
        ),
        // SE row -1 by `int_args[2]`: stop channel 2 after 1 frame.
        sound(&[0x0100_0020, 1, -1, 0, 0, 0, 2], ""),
        // Preload, free, unload: nothing to do, not skipped.
        sound(&[0x0200_0021, 0, 0, 0, 100, 100], "SE/a.ogg"),
        sound(&[0x0100_0022, 0, -1, 0], ""),
        sound(&[0x0000_0003, 0, 0, 0], ""),
        // A BGM row below -1 changes nothing.
        sound(&[0x0100_0000, 0, -5, 0], ""),
    ];
    let (mut interpreter, mut world) = run(&commands);
    world.zero_volume_is_full = true;
    interpreter.resume(NONE, &mut world);
    assert_eq!(
        world.audio_requests,
        [
            AudioRequest::Bgs {
                channel: 3,
                change: BgmChange::Play {
                    file: "BGS/rain.ogg".into(),
                    volume: 70,
                    pitch: 100,
                    fade: 20,
                    start: 500,
                    loop_start: 0,
                    pan: -255,
                },
            },
            AudioRequest::Bgs {
                channel: -1,
                change: BgmChange::Stop { fade: 5 },
            },
            AudioRequest::StopSounds {
                channel: 2,
                delay: 1
            },
        ]
    );
    assert_eq!(
        interpreter.take_sounds(),
        [SoundEffect {
            delay: 4,
            channel: 2,
            ..SoundEffect::from_percents("SE/Effect_Healing1_panop.ogg".into(), 100, 100, 1.0)
        }]
    );
    assert!(interpreter.take_unsupported().is_empty());
    // Without byte 39 a volume of 0 stays 0; pitch 0 reads 100 anyway.
    let (mut interpreter, mut world) = run(&[sound(&[0x0200_0020, 0, 0, 0, 0, 0], "SE/a.ogg")]);
    interpreter.resume(NONE, &mut world);
    let quiet = interpreter.take_sounds();
    assert_eq!((quiet[0].volume, quiet[0].pitch), (0.0, 1.0));
}

#[test]
fn database_sound_rows_play_at_full_without_settings_byte_39() {
    // SE list row 2 stores volume 0 and pitch 0, which read 100 %
    // whatever `zero_volume_is_full` says (it only governs the literal
    // volume of command 140).
    let row = EventCommand {
        str_args: vec![WolfString::new("")],
        ..command(140, &[0x0100_0020, 0, 2, 0, 0, 0])
    };
    let (mut interpreter, mut world) = run(&[row]);
    world.databases.system = Some(crate::test_support::test_system_database());
    assert!(!world.zero_volume_is_full);
    interpreter.resume(NONE, &mut world);
    let sounds = interpreter.take_sounds();
    assert_eq!(sounds.len(), 1);
    assert_eq!(
        (sounds[0].volume, sounds[0].pitch),
        (1.0, 1.0),
        "{:?}",
        sounds[0]
    );
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn sound_files_with_lines_override_volume_and_pitch() {
    // Game.exe splits the file string, as the menu common
    // events' `\cself[9]` files from the system database are.
    let se = |file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, &[0x0200_0020, 0, 0, 0, 90, 110])
    };
    let (mut interpreter, mut world) = run(&[
        se("SystemFile/SE_MenuOpen.ogg"),
        se("SystemFile/SE_MenuOpen.ogg\r\n80\r\n108"),
        se("SystemFile/SE_MenuOpen.ogg\r\n0"),
    ]);
    interpreter.resume(NONE, &mut world);
    let file = "SystemFile/SE_MenuOpen.ogg";
    assert_eq!(
        interpreter.take_sounds(),
        [
            SoundEffect::from_percents(file.into(), 90, 110, 0.0),
            SoundEffect::from_percents(file.into(), 80, 108, 0.0),
            // Line 1 alone: volume 0 as written (no 0 → 100 rule),
            // the command's pitch.
            SoundEffect::from_percents(file.into(), 0, 110, 0.0),
        ]
    );
    assert!(interpreter.take_unsupported().is_empty());
    // A refused string registers as -1: row -1 stops (SE channel
    // `int_args[6]`, music over the fade `int_args[1]`).
    let refused = |header: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, &[header, 4, 0, 0, 100, 100, 2])
    };
    let (mut interpreter, mut world) =
        run(&[refused(0x0200_0020, "x\r\n80"), refused(0x0200_0000, "")]);
    interpreter.resume(NONE, &mut world);
    assert!(interpreter.take_sounds().is_empty());
    assert!(interpreter.take_unsupported().is_empty());
    assert_eq!(
        world.audio_requests,
        [
            AudioRequest::StopSounds {
                channel: 2,
                delay: 4
            },
            AudioRequest::Bgm(BgmChange::Stop { fade: 4 }),
        ]
    );
    // Music too: the loop start line is kept for the player, and
    // `int_args[6]` is the loop start when the string has no such line.
    let bgm = EventCommand {
        str_args: vec![WolfString::new("BGM/a.mid\r\n60\r\n120\r\n3")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 0])
    };
    let plain = EventCommand {
        str_args: vec![WolfString::new("BGM/b.ogg")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 100, 100, 2500])
    };
    let (mut interpreter, mut world) = run(&[bgm, plain]);
    interpreter.resume(NONE, &mut world);
    let play = |file: &str, volume, pitch, loop_start| {
        AudioRequest::Bgm(BgmChange::Play {
            file: file.into(),
            volume,
            pitch,
            fade: 0,
            start: 0,
            loop_start,
            pan: 0,
        })
    };
    assert_eq!(
        world.audio_requests,
        [
            play("BGM/a.mid", 60, 120, 3),
            play("BGM/b.ogg", 100, 100, 2500)
        ]
    );
}

#[test]
fn a_loaded_save_resumes_its_music_at_the_levels_it_held() {
    let databases = Databases::new(None, None, None);
    let mut data = SaveData {
        bgm_file: "BGM/Town.mid".into(),
        ..SaveData::default()
    };
    let play = |volume, pitch, pan| BgmChange::Play {
        file: "BGM/Town.mid".into(),
        volume,
        pitch,
        fade: 0,
        start: 0,
        loop_start: 0,
        pan,
    };
    // An engine save holds no levels: the file plays at 100 %.
    assert_eq!(load_music(&data, &databases), play(100, 100, 0));
    // A Game.exe save holds the volume, the pitch and the pan.
    data.bgm_levels = Some(crate::save::BgmLevels {
        volume: 80,
        pitch: 120,
        pan: -30,
    });
    assert_eq!(load_music(&data, &databases), play(80, 120, -30));
    // A pitch of 0, as the Sample and v3 saves hold, plays at 100 %.
    data.bgm_levels = Some(crate::save::BgmLevels {
        volume: 100,
        pitch: 0,
        pan: 0,
    });
    assert_eq!(load_music(&data, &databases), play(100, 100, 0));
    data.bgm_file.clear();
    assert_eq!(load_music(&data, &databases), BgmChange::Stop { fade: 0 });
}

#[test]
fn a_load_without_saved_pictures_clears_the_shown_ones() {
    let mut pictures = Pictures::new();
    pictures.replace([crate::picture::RestoredPicture {
        id: 3,
        source: PictureSource::File("Picture/title.png".into()),
        pattern: 0,
        look: crate::picture::PictureLook::default(),
        z_order: 0,
        show_order: 0,
    }]);
    assert!(!pictures.is_empty());
    // A save whose tail does not decode holds no picture table; the
    // title's pictures must not outlive the load.
    let data = SaveData {
        pictures: None,
        ..SaveData::default()
    };
    restore_save(
        data,
        0,
        &mut VariableStore::new(),
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::new(None, None, None),
        &mut pictures,
        &mut ScreenTone::default(),
    );
    assert!(pictures.is_empty());
}

#[test]
fn a_load_restores_the_saved_screen_tone_and_keeps_the_shown_one_without() {
    let mut tone = ScreenTone::default();
    tone.change([50, 50, 80], 0);
    tone.tick();
    tone.tick();
    let mut shown = ScreenTone::default();
    let restore = |data: SaveData, shown: &mut ScreenTone| {
        restore_save(
            data,
            0,
            &mut VariableStore::new(),
            &mut CommonSelves::default(),
            &mut Party::default(),
            &mut Databases::new(None, None, None),
            &mut Pictures::new(),
            shown,
        );
    };
    let saved = SaveData {
        screen_tone: Some(tone),
        ..SaveData::default()
    };
    restore(saved, &mut shown);
    assert_eq!(shown.offsets(), [-127, -127, -51]);
    restore(SaveData::default(), &mut shown);
    assert_eq!(shown, tone);
}

/// `S[5] = name`, as CE 131 keeps the file name in `C[5]`.
fn save_name(name: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(122, &[3_000_005, 0])
    }
}

#[test]
fn saves_written_read_back_and_loaded() {
    // CE 131 "Execute Save Menu": 220 [0, C5] saves, 222 [C12, C5, V0]
    // writes into it, 221 reads it back, 220 [1, C5] loads it.
    let memory = crate::save::MemorySaves::new();
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone())),
        ..EventWorld::default()
    };
    world.databases.system = Some(crate::test_support::test_system_database());
    world.map_info.map_id = 2;
    world.map_info.hero.position = crate::contact::HalfPoint::of_tile(3, 4);
    world.map_info.hero.direction = 6;
    world.party.insert(1, "CharaChip/hero.png");
    world.set_playing_bgm(Some(1), "BGM/Battle.ogg");
    world.variables.set_int(SCOPE, 2_000_001, 7);
    world.variables.set_int(SCOPE, 2_000_009, 42);
    world.variables.set_string(3_000_002, "inn");
    let commands = [
        save_name("Save/Slot.sav"),
        command(220, &[0, 3_000_005]),
        command(222, &[2_000_009, 3_000_005, 2_000_000, 0]),
        command(221, &[2_000_010, 3_000_005, 2_000_000, 0]),
        command(221, &[3_000_003, 3_000_005, 3_000_002, 0]),
        // Slot 3 has no save: 222 creates it, and 221 reads the value back.
        command(222, &[2_000_009, 3, 2_000_000, 0]),
        command(221, &[2_000_011, 3, 2_000_000, 0]),
        // Self variables are never written.
        command(222, &[2_000_009, 3_000_005, 1_100_000, 0]),
    ];
    let mut world = run_to_end(&commands, world);
    assert_eq!(v(&world, 10), 42, "222 wrote V[0], 221 read it");
    assert_eq!(world.variables.string(3), "inn");
    assert_eq!(v(&world, 11), 42, "the created slot 3 holds what 222 wrote");
    assert!(memory.file("Save/SaveData03.sav").is_some(), "created");
    let saved = SaveData::from_bytes(
        &memory.file("Save/Slot.sav").unwrap(),
        WolfEncoding::ShiftJis,
    )
    .unwrap();
    assert_eq!(
        (
            saved.map_id,
            saved.position,
            saved.direction,
            saved.bgm_number
        ),
        (2, (3, 4), 6, Some(1))
    );
    assert_eq!(saved.variables.self_vars.len(), 0);
    // Change the world, then load: the saved state comes back, the
    // event ends, the screen freezes and fades, the music returns.
    world.variables.set_int(SCOPE, 2_000_001, 0);
    world.party.erase_all();
    world.audio_requests.clear();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            save_name("Save/Slot.sav"),
            command(220, &[1, 3_000_005]),
            add(1, 100),
        ],
    );
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::GameLoaded {
            map_id: 2,
            x: 3,
            y: 4,
            direction: 6,
            events: Vec::new(),
            tiles: None,
            hero_opacity: None,
        })
    );
    assert!(!interpreter.is_running());
    assert_eq!((v(&world, 1), v(&world, 0)), (7, 42));
    assert_eq!(world.party.leader(), "CharaChip/hero.png");
    assert!(world.screen_transition.is_running());
    assert_eq!(world.playing_bgm, Some(1));
    assert_eq!(
        world.audio_requests,
        [AudioRequest::Bgm(BgmChange::Play {
            file: "BGM/Battle.ogg".into(),
            volume: 110,
            pitch: 90,
            fade: 0,
            start: 0,
            loop_start: 0,
            pan: 0,
        })]
    );
    // A missing save loads nothing; the event goes on in the same turn.
    let (mut interpreter, mut world) = run(&[command(220, &[1, 5]), add(1, 1)]);
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(v(&world, 1), 1);
}

#[test]
fn a_load_keeps_the_system_variables_the_save_does_not_hold() {
    // The v2.x Wolf game game over: CE 37 set variable 8 (Base Font Size) at start-up and the
    // `0x7D` layout's system record gives no variable back, so CONTINUE's load must not
    // zero it (message and choice windows then draw at size 0).
    let mut data = SaveData::default();
    data.variables.system.insert(0, 5);
    data.variables.system.insert(84, 9);
    let mut vars = VariableStore::default();
    for (n, value) in [(0, 1), (8, 20), (23, 6), (84, 2), (125, 4)] {
        vars.system.insert(n, value);
    }
    restore_save(
        data,
        3,
        &mut vars,
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::default(),
        &mut Pictures::default(),
        &mut ScreenTone::default(),
    );
    let system = |n: u32| vars.system.get(&n).copied();
    assert_eq!(system(0), Some(5), "the save's own value wins");
    assert_eq!(system(8), Some(20), "base font size stays");
    assert_eq!(system(23), Some(6), "ruby font size stays");
    assert_eq!(system(125), Some(4), "font thickness stays");
    assert_eq!(system(84), Some(2), "a read-only variable is the host's");
    assert_eq!(system(SYSTEM_SAVE_READ_CHECK), Some(1), "marked as loaded");
    assert_eq!(system(SYSTEM_CURRENT_SAVE), Some(3), "the slot loaded");
}

#[test]
fn save_data_read_check_tells_a_save_from_none() {
    // CE 94 lines 259..263: `221 [C59, C8, 9000024]`, then "No
    // Data" when `C[59]` is 0.
    let memory = crate::save::MemorySaves::new();
    let world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone())),
        ..EventWorld::default()
    };
    let world = run_to_end(
        &[
            command(220, &[0, 1]),
            command(221, &[2_000_020, 1, 9_000_024, 0]),
            command(221, &[2_000_021, 2, 9_000_024, 0]),
        ],
        world,
    );
    assert_eq!(v(&world, 20), 1, "slot 1 was saved");
    assert_eq!(v(&world, 21), 0, "slot 2 has no save");
    // Reading leaves the running game's own variable 24 alone.
    assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 0);
    assert!(memory.file("Save/SaveData01.sav").is_some());
    // A loaded game reads 1, even from a save that never stored it.
    let mut stale = SaveData::default();
    stale.variables.globals.insert(0, 5);
    crate::save::SaveFiles::write(&memory, "Save/SaveData02.sav", &stale.to_bytes());
    let (mut interpreter, mut world) = run(&[command(220, &[1, 2])]);
    world.saves = Saves::new(Rc::new(memory));
    interpreter.resume(NONE, &mut world);
    assert_eq!(v(&world, 0), 5, "loaded");
    assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 1);
}

#[test]
fn parallel_events_cannot_load() {
    let memory = crate::save::MemorySaves::new();
    crate::save::SaveFiles::write(
        &memory,
        "Save/SaveData01.sav",
        &SaveData::default().to_bytes(),
    );
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory)),
        ..EventWorld::default()
    };
    let mut interpreter = EventInterpreter::parallel();
    interpreter.start(SCOPE, &[command(220, &[1, 1]), add(1, 1)]);
    // The handler still returns 1: the event goes on.
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported().len(), 1, "an error window");
    // Replay (mode 2) is not modelled.
    let (mut interpreter, mut world) = run(&[command(220, &[2, 1])]);
    interpreter.resume(NONE, &mut world);
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

/// System variables 95 / 96 ("Playing BGM Volume / Tempo/Pitch (%)").
fn bgm_levels(world: &EventWorld) -> (i32, i32) {
    (
        world.variables.get_int(SCOPE, 9_000_095),
        world.variables.get_int(SCOPE, 9_000_096),
    )
}

#[test]
fn bgm_commands_set_the_playing_volume_and_pitch() {
    // 140 records the music it starts in system variables 95
    // and 96.
    let bgm = |int_args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, int_args)
    };
    let mut world = EventWorld::default();
    world.databases.system = Some(crate::test_support::test_system_database());
    assert_eq!(bgm_levels(&world), (100, 100), "before any music");
    // List row 1 "BGM/Battle.ogg" (110 %, 90 %).
    let mut world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (110, 90));
    // The row playing again changes neither.
    world.variables.set_int(SCOPE, 9_000_095, 50);
    let world = run_to_end(&[bgm(&[0x100, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (50, 90));
    // A file at 80 % volume, 120 % pitch.
    let file = |volume, pitch| bgm(&[0x0200_0000, 0, 0, 0, volume, pitch, 0], "BGM/x.ogg");
    let world = run_to_end(&[file(80, 120)], world);
    assert_eq!(bgm_levels(&world), (80, 120));
    // The same file is changed in place: the levels as given, a
    // volume of 0 too (the pitch of 0 reads 100 before).
    let world = run_to_end(&[file(0, 0)], world);
    assert_eq!(bgm_levels(&world), (0, 100));
    // A stop changes neither.
    let world = run_to_end(&[bgm(&[0x00FF_FF00, 0, 0, 0], "")], world);
    assert_eq!(bgm_levels(&world), (0, 100));
    // New music at volume 0 reads 100 (settings byte 39 or not).
    let world = run_to_end(
        &[bgm(&[0x0200_0000, 0, 0, 0, 0, 70, 0], "BGM/y.ogg")],
        world,
    );
    assert_eq!(bgm_levels(&world), (100, 70));
    // Events may write both (setter cases 95 and 96).
    let mut world = world;
    assert!(world.variables.set_int(SCOPE, 9_000_096, 150));
    assert_eq!(bgm_levels(&world), (100, 150));
}

#[test]
fn map_music_sets_the_playing_volume_and_pitch() {
    // Game.exe's map load: the music as 140 starts it,
    // then 95 once more to the map's volume.
    let mut world = EventWorld::default();
    world.databases.system = Some(crate::test_support::test_system_database());
    // Map 1: BGM list row 1 (110 %, 90 %).
    let battle = world.start_map_bgm(1).unwrap();
    assert_eq!(
        (battle.file.as_str(), battle.volume),
        ("BGM/Battle.ogg", crate::audio::volume_gain(110, 4.0))
    );
    assert_eq!(bgm_levels(&world), (110, 90));
    assert_eq!(world.playing_bgm, Some(1));
    assert_eq!(world.variables.system_string(33), "BGM/Battle.ogg");
    // Back on a map with the row playing: 95 is the row's volume again,
    // 96 stays.
    world.variables.set_int(SCOPE, 9_000_095, 40);
    world.variables.set_int(SCOPE, 9_000_096, 70);
    assert!(world.start_map_bgm(1).is_some());
    assert_eq!(bgm_levels(&world), (110, 70));
    // Map 0: a file by name, "BGM/Field01_Juno.mid" at 100 % / 100 %.
    assert!(world.start_map_bgm(0).is_some());
    assert_eq!(bgm_levels(&world), (100, 100));
    assert_eq!(world.playing_bgm, None);
    // Map 2 names no music (-1): nothing changes.
    world.variables.set_int(SCOPE, 9_000_095, 30);
    assert_eq!(world.start_map_bgm(2), None);
    assert_eq!(bgm_levels(&world), (30, 100));
    assert_eq!(world.variables.system_string(33), "BGM/Field01_Juno.mid");
}

#[test]
fn battle_end_restores_the_music_at_its_volume() {
    // CE 188 "X◆Battle Process": lines 12 / 13 keep system variables 95
    // / 96 in C99 / C98 and line 11 the file (system string 33) in C9;
    // line 238 plays the file back with them. Reading 0 there muted the
    // music after every battle.
    let restore = EventCommand {
        str_args: vec![WolfString::new("\\cself[9]")],
        ..command(140, &[0x0200_0000, 0, 0, 0, 1_600_099, 1_600_098, 0])
    };
    let battle = test_common_event(
        188,
        "X◆Battle Process",
        0,
        0,
        None,
        vec![
            command(124, &[1_600_025, 0x3000, 1]),
            command(122, &[1_600_009, 1, 9_900_033]),
            command(121, &[1_600_099, 9_000_095, 0, 0]),
            command(121, &[1_600_098, 9_000_096, 0, 0]),
            // The battle's music: list row 0, "BGM/Town.ogg" (80 %).
            command(140, &[0x0100_0000, 0, 0, 0]),
            restore,
        ],
    );
    for (map_id, file, volume, pitch) in [
        (0, "BGM/Field01_Juno.mid", 100, 100),
        (1, "BGM/Battle.ogg", 110, 90),
    ] {
        let events = CommonEvents::new(std::slice::from_ref(&battle));
        let mut world = EventWorld {
            common_events: events.clone(),
            ..EventWorld::default()
        };
        world.databases.system = Some(crate::test_support::test_system_database());
        world.start_map_bgm(map_id).unwrap();
        let mut interpreter = EventInterpreter::new();
        interpreter.start_common(SCOPE, events.get(188).unwrap());
        assert_eq!(
            interpreter.resume(NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        let music: Vec<_> = world
            .audio_requests
            .iter()
            .filter_map(|request| match request {
                AudioRequest::Bgm(BgmChange::Play {
                    file,
                    volume,
                    pitch,
                    ..
                }) => Some((file.as_str(), *volume, *pitch)),
                _ => None,
            })
            .collect();
        assert_eq!(
            music,
            [("BGM/Town.ogg", 80, 100), (file, volume, pitch)],
            "map {map_id}"
        );
        assert_eq!(bgm_levels(&world), (volume, pitch));
        assert!(interpreter.take_unsupported().is_empty());
    }
}

#[test]
fn picture_z_order_is_set_by_effect_28_and_read_by_field_23() {
    // SampleMapA event 20: `[448, 0, 10, 10, 1, 0, 0]` lifts picture 10
    // over 11 and 12.
    let mut world = EventWorld::default();
    let show = |id| picture(&[0x20, id, 0, 0, 0, 1, 255, 40, 30], "x");
    let commands = [
        show(10),
        show(11),
        show(12),
        command(290, &[448, 0, 10, 10, 1, 0, 0]),
        // A range, from variables: pictures 11..12 to -2.
        command(121, &[2_000_001, 11, 0, 0]),
        command(121, &[2_000_002, -2, 0, 0]),
        command(290, &[448, 0, 2_000_001, 12, 2_000_002, 0, 0]),
        command(124, &[2_000_010, 0x4000, 10, 23]),
        command(124, &[2_000_011, 0x4000, 11, 23]),
        // No picture 13: -1.
        command(124, &[2_000_013, 0x4000, 13, 23]),
        // Field 22 is a video's length, which reads 0 (21 its position).
        command(124, &[2_000_014, 0x4000, 10, 22]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(NONE, &mut world);
    let z = |id| world.pictures.get(id).map(|p| p.z_order);
    assert_eq!((z(10), z(11), z(12)), (Some(1), Some(-2), Some(-2)));
    assert_eq!((v(&world, 10), v(&world, 11), v(&world, 13)), (1, -2, -1));
    assert_eq!(v(&world, 14), 0);
    assert!(interpreter.take_unsupported().is_empty());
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
fn force_close_message_ends_the_open_message() {
    let (mut interpreter, mut world) =
        run(&[message("Hello"), command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
    assert_eq!(interpreter.resume(NONE, &mut world), shown("Hello"));
    world
        .variables
        .system
        .insert(crate::system_info::SYSTEM_MESSAGE_SHOWING, 1);
    // A parallel event's 105 reaches this interpreter through the world.
    let mut other = EventInterpreter::parallel();
    other.start(SCOPE, &[command(OPCODE_FORCE_CLOSE_MESSAGE, &[0])]);
    assert_eq!(
        other.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert!(std::mem::take(&mut world.close_message_request));
    assert_eq!(world.variables.system_var(12), 0);
    assert!(interpreter.force_close_message());
    assert_eq!(interpreter.message(), None);
    // The event goes on without a confirm.
    assert_eq!(
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert!(!interpreter.force_close_message(), "no message to close");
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
        interpreter.resume(NONE, &mut world),
        Some(InterpreterSignal::ReturnToTitle)
    );
    assert!(!interpreter.is_running());
    assert_eq!(v(&world, 0), 0, "the list is cleared");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn non_picture_updates_and_command_240_run_on() {
    // 177 / 178 set Game.exe's flag and return 1; 240 is the
    // dispatcher's default continuation.
    let commands = [
        command(OPCODE_STOP_NON_PIC, &[0]),
        command(OPCODE_RESUME_NON_PIC, &[0]),
        command(OPCODE_DEPRECATED_240, &[0]),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 0), 1);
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
    assert_eq!(interpreter.resume(NONE, &mut world), None);
    assert!(world.screen_scroll.is_moving());
    for _ in 0..2 {
        world.screen_scroll.tick();
        assert_eq!(interpreter.resume(NONE, &mut world), None, "still moving");
    }
    assert_eq!(v(&world, 0), 0);
    world.screen_scroll.tick();
    assert_eq!(
        interpreter.resume(NONE, &mut world),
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
    interpreter.resume(NONE, &mut world);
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
fn loading_a_game_exe_save_signals_its_hero_and_map_events() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/wolf_game/goldens/Save/SaveData01.sav");
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return;
    };
    let memory = crate::save::MemorySaves::new();
    crate::save::SaveFiles::write(&memory, "Save/Slot.sav", &bytes);
    let world = EventWorld {
        saves: Saves::new(Rc::new(memory)),
        ..EventWorld::default()
    };
    let mut world = world;
    world.databases.system = Some(crate::test_support::test_system_database());
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
    );
    let Some(InterpreterSignal::GameLoaded {
        map_id,
        x,
        y,
        direction,
        events,
        hero_opacity,
        ..
    }) = interpreter.resume(NONE, &mut world)
    else {
        panic!("the Sample golden save did not load");
    };
    assert_eq!((map_id, x, y, direction), (1, 15, 23, 2));
    assert_eq!(events.len(), 24);
    assert_eq!(
        hero_opacity,
        Some(u8::MAX),
        "a Game.exe save holds her opaque"
    );
}

// ---- a native load replaces the changeable database and the pictures ----

/// A game's CDB from `.targets/<game>/Data/BasicData`, if present.
fn target_cdb(game: &str) -> Option<wolf_parsers::WolfDatabase> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(game)
        .join("Data/BasicData");
    let read = |name: &str| std::fs::read(dir.join(name)).ok();
    let (project, dat) = (read("CDataBase.project")?, read("CDataBase.dat")?);
    wolf_parsers::WolfDatabase::from_bytes(&project, &dat).ok()
}

/// The Game.exe save of `game` (`goldens/Save/SaveData01.sav`).
fn target_save_bytes(game: &str) -> Option<Vec<u8>> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets")
            .join(game)
            .join("goldens/Save/SaveData01.sav"),
    )
    .ok()
}

/// `world`, with the Game.exe save `bytes` loaded by command 220.
fn load_native(mut world: EventWorld, bytes: &[u8]) -> EventWorld {
    let memory = crate::save::MemorySaves::new();
    crate::save::SaveFiles::write(&memory, "Save/Slot.sav", bytes);
    world.saves = Saves::new(Rc::new(memory));
    world.databases.system = Some(crate::test_support::test_system_database());
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
    );
    let signal = interpreter.resume(NONE, &mut world);
    assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
    world
}

fn cdb_cell(world: &EventWorld, type_index: i32, row: i32, field: i32) -> Option<DbCell> {
    world.databases.get(
        DbKind::Variable,
        &DbAddress {
            type_name: None,
            type_index,
            data_name: None,
            data_index: row,
            field_name: None,
            field_index: field,
        },
    )
}

/// A world holding `cdb` and the title screen's pictures.
fn world_before_load(cdb: wolf_parsers::WolfDatabase) -> EventWorld {
    let mut world = EventWorld {
        databases: Databases::new(None, Some(cdb), None),
        ..EventWorld::default()
    };
    for id in [19_999, 12_000] {
        world.pictures.apply(crate::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: crate::picture::PictureAction::Show {
                source: PictureSource::File("Picture/TitleGraphic.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    assert_eq!(world.pictures.len(), 2);
    world
}

#[test]
fn a_loaded_sample_save_brings_its_cdb_and_clears_the_pictures() {
    let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game")) else {
        eprintln!("skipped: the Sample game or its golden save is absent");
        return;
    };
    // The game moved on since the save: another party, level and name.
    let mut played = cdb;
    played.types[6].data[0].int_values[1] = 3;
    played.types[0].data[12].int_values[0] = 9;
    played.types[0].data[12].string_values[0] = WolfString::new("Edy");
    let before = world_before_load(played);
    assert_eq!(cdb_cell(&before, 6, 0, 1), Some(DbCell::Int(3)));
    let world = load_native(before.clone(), &bytes);
    // Party slot 1 is actor 12, whose level is 5 and whose name is
    // "Wolfarl" (the preview of the save slot list).
    assert_eq!(cdb_cell(&world, 6, 0, 1), Some(DbCell::Int(12)));
    assert_eq!(cdb_cell(&world, 0, 12, 4), Some(DbCell::Int(5)));
    assert_eq!(
        cdb_cell(&world, 0, 12, 0),
        Some(DbCell::Str("Wolfarl".to_owned()))
    );
    // The save's row counts: 17 actors, 200 rows in the last type.
    let rows =
        |w: &EventWorld, t: usize| w.databases.variable.as_ref().unwrap().types[t].data.len();
    assert_eq!((rows(&world, 0), rows(&world, 19)), (17, 200));
    // Nothing else of the databases moved.
    assert_eq!(world.databases.user, before.databases.user);
    assert_eq!(
        world.databases.variable_rows,
        before.databases.variable_rows
    );
    // The title's pictures are gone; the Sample save holds none.
    assert!(world.pictures.is_empty());
}

#[test]
fn a_loaded_save_whose_schema_differs_leaves_the_cdb_alone() {
    let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game")) else {
        eprintln!("skipped: the Sample game or its golden save is absent");
        return;
    };
    // Another type count.
    let mut fewer = cdb.clone();
    fewer.types.pop();
    let world = load_native(world_before_load(fewer.clone()), &bytes);
    assert_eq!(world.databases.variable, Some(fewer));
    // Another field count in one type.
    let mut narrower = cdb.clone();
    narrower.types[3].fields.pop();
    let world = load_native(world_before_load(narrower.clone()), &bytes);
    assert_eq!(world.databases.variable, Some(narrower));
    // The pictures are the save's all the same.
    assert!(world.pictures.is_empty());
}

#[test]
fn a_loaded_save_adopts_its_own_row_counts() {
    let (Some(cdb), Some(bytes)) = (target_cdb("wolf_game"), target_save_bytes("wolf_game")) else {
        eprintln!("skipped: the Sample game or its golden save is absent");
        return;
    };
    let mut engine = cdb.clone();
    // Fewer rows than the save in type 0, more in type 19; the rows
    // that stay keep their names.
    engine.types[0].data.truncate(3);
    let extra = engine.types[19].data[0].clone();
    engine.types[19].data.extend(vec![extra; 5]);
    let name = engine.types[0].data[1].name.clone();
    let world = load_native(world_before_load(engine), &bytes);
    let types = &world.databases.variable.as_ref().unwrap().types;
    assert_eq!((types[0].data.len(), types[19].data.len()), (17, 200));
    assert_eq!(types[0].data[1].name, name);
    assert_eq!(cdb_cell(&world, 0, 16, 4), Some(DbCell::Int(1)));
}

#[test]
fn a_loaded_v300_utf8_save_puts_its_black_picture_back() {
    let (Some(cdb), Some(bytes)) = (target_cdb("v300_utf8"), target_save_bytes("v300_utf8")) else {
        eprintln!("skipped: the UTF-8 3.x game or its golden save is absent");
        return;
    };
    let world = load_native(world_before_load(cdb), &bytes);
    let ids: Vec<_> = world.pictures.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [5000]);
    let black = world.pictures.get(5000).unwrap();
    assert_eq!(
        black.source,
        PictureSource::File("Picture/COM_Black.png".to_owned())
    );
    assert_eq!(black.pattern, 1);
    assert_eq!(
        (black.look.x, black.look.y, black.look.opacity),
        (0, 0, 255)
    );
    assert_eq!((black.look.zoom_width, black.look.zoom_height), (100, 100));
    assert_eq!((black.look.angle, black.z_order), (0, 0));
    assert!(!black.is_moving());
    assert_eq!(
        world.databases.variable.as_ref().map(|db| db.types.len()),
        Some(80)
    );
}

// ---- corpus bytecode compatibility (Pro and 3.3 games) ------------------

/// Flags of a database command: kind in bits 8..12, the read mode in
/// bit 12 and the type given by name in bit 16.
fn db_flags(kind: i32, read: bool, by_name: bool) -> i32 {
    (kind << 8) | (i32::from(read) << 12) | (i32::from(by_name) << 16)
}

fn named_type(name: &str, int_args: &[i32]) -> EventCommand {
    EventCommand {
        str_args: ["", name, "", ""].map(WolfString::new).to_vec(),
        ..command(0, int_args)
    }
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
fn force_close_choice_is_dispatched_and_the_event_goes_on() {
    let commands = [
        command(OPCODE_FORCE_CLOSE_CHOICE, &[0]),
        command(121, &[2_000_001, 5, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 1), 5);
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

#[test]
fn db_query_reads_a_cell_into_a_number_or_a_string() {
    // [field, row, type, flags, dest]: User database (kind 2) "Items".
    let flags = db_flags(2, true, true);
    let query = |args: &[i32]| EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", args)
    };
    let price = query(&[1, 1, 1, flags, 2_000_005]);
    let name = query(&[0, 0, 1, flags, 3_000_000]);
    let mut world = db_world();
    assert_eq!(skipped_running(&mut world, &[price, name]), []);
    assert_eq!(v(&world, 5), 8);
    assert_eq!(world.variables.string(0), "Stone");
}

#[test]
fn db_query_with_an_unknown_kind_reads_the_user_database() {
    // A 3.3 game's CE 78: flags 70400 hold kind 3, which the spec reads
    // as the user database.
    let query = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", &[1, 0, 1, 70_400, 2_000_005])
    };
    let mut world = db_world();
    assert_eq!(skipped_running(&mut world, &[query]), []);
    assert_eq!(v(&world, 5), 1);
}

#[test]
fn db_query_of_a_missing_cell_leaves_the_destination() {
    let query = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Nope", &[1, 0, 99, db_flags(2, true, true), 2_000_005])
    };
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_005, 42);
    assert_eq!(skipped_running(&mut world, &[query]), []);
    assert_eq!(v(&world, 5), 42);
}

fn rows_of(world: &EventWorld, name: &str) -> Vec<i32> {
    let db = world.databases.variable.as_ref().expect("cdb");
    let ty = db
        .types
        .iter()
        .find(|t| t.name.as_str() == name)
        .expect("type");
    ty.data.iter().map(|row| row.int_values[0]).collect()
}

fn dynamic_row(args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: OPCODE_DB_DYNAMIC_ROW,
        ..named_type("Owned Items", args)
    }
}

/// Command 252's flags: the action in bits 12..16 (0 insert, 1 delete,
/// 2 copy, 3 sort), the type by name in bit 16.
fn rows_flags(action: i32) -> i32 {
    db_flags(0, false, true) | (action << 12)
}

#[test]
fn dynamic_rows_are_inserted_with_defaults_and_deleted() {
    // `[type, row, source, flags, count]`; the type is named.
    let mut world = db_world();
    // "Owned Items" holds rows [0, 3]: insert two blank rows at 1.
    let insert = dynamic_row(&[7, 1, 0, rows_flags(0), 2]);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 0, 0, 3]);
    // Delete two rows from 0: the last two remain.
    let delete = dynamic_row(&[7, 0, 0, rows_flags(1), 2]);
    assert_eq!(skipped_running(&mut world, &[delete]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A count past the end deletes what exists; a count of 0 acts once.
    let delete_all = dynamic_row(&[7, 1, 0, rows_flags(1), 100]);
    assert_eq!(skipped_running(&mut world, &[delete_all]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0]);
    let once = dynamic_row(&[7, 5, 0, rows_flags(0), 0]);
    assert_eq!(skipped_running(&mut world, &[once]), []);
    assert_eq!(
        rows_of(&world, "Owned Items"),
        [0, 0],
        "appended past the end"
    );
}

#[test]
fn dynamic_rows_take_the_type_from_the_first_argument_not_the_action() {
    // `252 [1, 0, 0, 0, 1]` without a type name is type 1 (an action of
    // insert from the flags), where the first argument was once read as
    // the action.
    use crate::database::DbKind;
    let mut world = db_world();
    let before = world.databases.row_count(DbKind::Variable, 1).unwrap();
    let by_index = command(
        OPCODE_DB_DYNAMIC_ROW,
        &[1, 0, 0, rows_flags(0) & !(1 << 16), 1],
    );
    assert_eq!(skipped_running(&mut world, &[by_index]), []);
    assert_eq!(
        world.databases.row_count(DbKind::Variable, 1),
        Some(before + 1)
    );
}

#[test]
fn dynamic_rows_copy_a_row_and_expand_the_type() {
    let mut world = db_world();
    // Copy row 1 (quantity 3) over row 0.
    let copy = dynamic_row(&[7, 0, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 3]);
    // A destination past the last row grows the type.
    let grow = dynamic_row(&[7, 3, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[grow]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 3, 0, 3]);
}

#[test]
fn copying_a_missing_source_row_is_not_a_skipped_command() {
    // A negative source names no row: nothing is copied, and the
    // command is not reported as skipped.
    let mut world = db_world();
    let copy = dynamic_row(&[7, 0, -1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A negative target names none either.
    let copy = dynamic_row(&[7, -1, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
}

/// Rows of "Items" as `(name, price)`.
fn items_of(world: &EventWorld) -> Vec<(String, i32)> {
    let db = world.databases.variable.as_ref().expect("cdb");
    db.types[1]
        .data
        .iter()
        .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
        .collect()
}

fn sort_items(args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: OPCODE_DB_DYNAMIC_ROW,
        ..named_type("Items", args)
    }
}

fn pair(name: &str, price: i32) -> (String, i32) {
    (name.to_owned(), price)
}

#[test]
fn dynamic_rows_sort_an_integer_column_in_both_orders() {
    // `[type, start, column, flags, count]`; the sort order is bits 20..24.
    let mut world = db_world();
    let descending = rows_flags(3) | (1 << 20);
    let sort = dynamic_row(&[7, 0, 0, descending, 2]);
    assert_eq!(skipped_running(&mut world, &[sort]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
    let ascending = dynamic_row(&[7, 0, 0, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[ascending]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
}

#[test]
fn dynamic_rows_sort_a_string_column_by_the_column_argument() {
    let mut world = db_world();
    assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
    // Column 0 is the item name: "Herb" sorts before "Stone".
    let by_name = sort_items(&[7, 0, 0, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[by_name]), []);
    assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
    // Column 1 is the price: the whole rows move together.
    let by_price_up = sort_items(&[7, 0, 1, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[by_price_up]), []);
    assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
    let by_price = sort_items(&[7, 0, 1, rows_flags(3) | (1 << 20), 2]);
    assert_eq!(skipped_running(&mut world, &[by_price]), []);
    assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
}

#[test]
fn dynamic_rows_sort_reads_start_column_and_count_through_variables() {
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_001, 0);
    world.variables.set_int(SCOPE, 2_000_002, 0);
    world.variables.set_int(SCOPE, 2_000_003, 2);
    let sort = dynamic_row(&[
        7,
        2_000_001,
        2_000_002,
        rows_flags(3) | (1 << 20),
        2_000_003,
    ]);
    assert_eq!(skipped_running(&mut world, &[sort]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
}

#[test]
fn dynamic_rows_sort_of_one_row_or_a_missing_column_changes_nothing() {
    let mut world = db_world();
    let one = dynamic_row(&[7, 0, 0, rows_flags(3) | (1 << 20), 1]);
    assert_eq!(skipped_running(&mut world, &[one]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A column the type lacks leaves the rows where they are.
    let bad_column = dynamic_row(&[7, 0, 9, rows_flags(3) | (1 << 20), 2]);
    let _ = skipped_running(&mut world, &[bad_column]);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
}

fn csv_world(files: &Rc<MemoryFiles>) -> EventWorld {
    let mut world = db_world();
    world.strings = StringServices::new(files.clone());
    world
}

fn file_io(path: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(path)],
        ..command(
            OPCODE_DB_FILE_IO,
            &[1, 0, 0, db_flags(0, false, false), 2_000_006],
        )
    }
}

#[test]
fn db_file_io_loads_csv_rows_into_the_type_and_reports_success() {
    // The shape of a Pro game's language file: a BOM and a
    // header line of field names, then quoted cells that hold line
    // breaks and doubled quotes.
    let csv =
        "\u{feff}Name,Price\r\n\"Axe\nthe \"\"big\"\" one\",10\r\nBow,20\r\nMap,notanumber\r\n";
    let files = Rc::new(MemoryFiles::default());
    files
        .0
        .borrow_mut()
        .insert("Data/Talk_2.csv".to_owned(), csv.as_bytes().to_vec());
    let mut world = csv_world(&files);
    world.variables.set_int(SCOPE, 2_000_003, 2);
    let load = file_io("Data/Talk_\\v[3].csv");
    assert_eq!(skipped_running(&mut world, &[load]), []);
    assert_eq!(v(&world, 6), 0);
    let items = &world.databases.variable.as_ref().expect("cdb").types[1];
    let cells: Vec<_> = items
        .data
        .iter()
        .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
        .collect();
    // The third row grew the type; its price did not parse and kept the
    // field's default (5).
    assert_eq!(
        cells,
        [
            ("Axe\nthe \"big\" one".into(), 10),
            ("Bow".into(), 20),
            ("Map".into(), 5)
        ]
    );
}

#[test]
fn db_file_io_names_rows_from_the_dataname_cell() {
    // The export adds the flagged name at the end of each row; a comma in a name is
    // `<<COMMA>>`. A flagged cell in front of the fields moves none of them.
    let csv = "Name,Price,\r\n\
               Axe,10,<<!--DATANAME--!>>Big<<COMMA>> Axe\r\n\
               <<!--DATANAME--!>>Bow Row,Bow,20\r\n";
    let files = Rc::new(MemoryFiles::default());
    files
        .0
        .borrow_mut()
        .insert("Data/Names.csv".to_owned(), csv.as_bytes().to_vec());
    let mut world = csv_world(&files);
    assert_eq!(
        skipped_running(&mut world, &[file_io("Data/Names.csv")]),
        []
    );
    let items = &world.databases.variable.as_ref().expect("cdb").types[1];
    let rows: Vec<_> = items
        .data
        .iter()
        .map(|r| {
            (
                r.name.as_str().to_owned(),
                r.string_values[0].as_str().to_owned(),
                r.int_values[0],
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Big, Axe".into(), "Axe".into(), 10),
            ("Bow Row".into(), "Bow".into(), 20)
        ]
    );
}

#[test]
fn spare_variable_text_codes_read_the_slot_of_their_digit() {
    // `\v1[3]` reads global 100_003 (spare variable 1, number 3), `\v[3]` global 3.
    let files = Rc::new(MemoryFiles::default());
    files.0.borrow_mut().insert(
        "Data/Talk_2.csv".to_owned(),
        b"Name,Price\r\nAxe,10\r\n".to_vec(),
    );
    let mut world = csv_world(&files);
    world.variables.set_int(SCOPE, 2_000_003, 1);
    world.variables.set_int(SCOPE, 2_100_003, 2);
    let loaded = |world: &mut EventWorld, path: &str| {
        skipped_running(world, &[file_io(path)]);
        v(world, 6)
    };
    assert_eq!(loaded(&mut world, "Data/Talk_\\v1[3].csv"), 0);
    assert_eq!(loaded(&mut world, "Data/Talk_\\v[3].csv"), -1);
    assert_eq!(loaded(&mut world, "Data/Talk_\\v0[3].csv"), -1);
    assert_eq!(loaded(&mut world, "Data/Talk_\\v2[3].csv"), -1);
}

#[test]
fn db_file_io_of_a_missing_file_reports_minus_one_and_goes_on() {
    let files = Rc::new(MemoryFiles::default());
    let mut world = csv_world(&files);
    assert_eq!(skipped_running(&mut world, &[file_io("Data/none.csv")]), []);
    assert_eq!(v(&world, 6), -1);
    // No host at all behaves the same.
    let mut bare = db_world();
    assert_eq!(skipped_running(&mut bare, &[file_io("Data/none.csv")]), []);
    assert_eq!(v(&bare, 6), -1);
}

fn lottery(weight_field: i32) -> EventCommand {
    EventCommand {
        command_type: OPCODE_DB_LOTTERY,
        ..named_type(
            "Owned Items",
            &[2_000_007, weight_field, 0, db_flags(0, false, true), 1],
        )
    }
}

#[test]
fn db_lottery_picks_a_row_by_weight() {
    // "Owned Items" weights are [0, 3]: only row 1 can win.
    for seed in 0..20 {
        let mut world = db_world();
        world.set_random(crate::random::SeededRandom::new(seed));
        assert_eq!(skipped_running(&mut world, &[lottery(0)]), []);
        assert_eq!(v(&world, 7), 1, "seed {seed}");
    }
}

#[test]
fn db_lottery_without_weight_picks_nothing() {
    let mut world = db_world();
    // Field 9 does not exist: every weight reads 0.
    assert_eq!(skipped_running(&mut world, &[lottery(9)]), []);
    assert_eq!(v(&world, 7), -1);
}

/// [`info_map`] whose events 7 (the running one) and 12 have pages that
/// run `commands`.
fn callable_map(commands: &[Vec<EventCommand>; 2]) -> MapInfo {
    use crate::native_characters::{EventRecord, MapEventPages, PageRecord};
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
        commands: std::sync::Arc::new(commands.clone()),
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
fn network_commands_report_offline() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_004, 9);
    let network = command(OPCODE_NETWORK, &[0, 2_000_004, 0]);
    assert_eq!(skipped_running(&mut world, &[network]), []);
    assert_eq!(v(&world, 4), 0);
}
