//! Variable, string, key-input and system-information opcodes of the event interpreter.

use crate::common::*;
use pretty_assertions::assert_eq;
use wolf_core::text_codes::{LayoutCode, TextSpan};

/// Runs one 121 command on `dest` = `initial` and returns `dest`.
fn operate(initial: i32, a: i32, b: i32, flags: i32) -> i32 {
    operate_at(wolf_core::CompatProfile::latest(), initial, a, b, flags)
}

/// [`operate`] for data of the era `compat`.
fn operate_at(compat: wolf_core::CompatProfile, initial: i32, a: i32, b: i32, flags: i32) -> i32 {
    let mut vars = EventWorld::default();
    vars.map_info.compat = compat;
    vars.variables.set_int(SCOPE, 1_100_000, initial);
    vars.variables.set_int(SCOPE, 2_000_001, 6);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
    interpreter.resume(&NONE, &mut vars);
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
    // 9: the angle of the raw operands (a, b) in tenths of a degree,
    // 0..3600, whatever the combine operator and the destination.
    assert_eq!(operate(99, 1, 0, 0x900), 0, "east");
    assert_eq!(operate(99, 0, 1, 0x900), 900, "north");
    assert_eq!(operate(99, -1, 0, 0x900), 1800, "west");
    assert_eq!(operate(99, -1, -1, 0x900), 2250, "(-1, -1)");
    assert_eq!(operate(99, 0, 0, 0x900), 0, "the origin");
    assert_eq!(operate(99, 7, -1, 0x900), 3519, "(7, -1)");
    assert_eq!(operate(99, 7, -1, 0x2900), 3519, "the product is dropped");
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
    // Real numbers: the sine of 900 tenths.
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
    // The other unary codes with combine operator 15 (Game.exe reads an
    // uninitialized slot in integers, which the editor never writes) take
    // the first operand alone here: Abs, sin, cos and the square root.
    assert_eq!(operate(5, -7, 99, 0xF800), 7, "abs");
    assert_eq!(operate(5, 900, 99, 0xFA00), 1000, "sin 90 degrees");
    assert_eq!(operate(5, 0, 99, 0xFB00), 1000, "cos 0");
    assert_eq!(operate(5, 4, 99, 0xFC00), 2000, "sqrt");
    // The real-number flag keeps the angle reading X and Y.
    assert_eq!(operate(7, 0, 1, 0xF902), 900, "real angle");
    assert_eq!(operate(7, -1, 0, 0xF902), 1800);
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
fn real_angle_adds_the_full_turn_before_truncating_from_ver_3_73() {
    let at = |version| wolf_core::CompatProfile::from_adjusted_version(version, 0xC4);
    // `atan2(-1, 300)` is -1.9 tenths: integers (every era) and real
    // numbers before 3.73 give `3600 - trunc(1.9)`, real numbers from 3.73
    // `trunc(3598.09)`.
    assert_eq!(operate_at(at(373), 0, 300, -1, 0xF900), 3599, "integer");
    assert_eq!(operate_at(at(372), 0, 300, -1, 0xF902), 3599, "real, 3.72");
    assert_eq!(operate_at(at(373), 0, 300, -1, 0xF902), 3598, "real, 3.73");
    // Just short of -1800 tenths.
    let (a, b) = (-1_500_000_000, -1);
    assert_eq!(operate_at(at(369), 0, a, b, 0xF902), 1801, "real, 3.69");
    assert_eq!(operate_at(at(373), 0, a, b, 0xF902), 1800, "real, 3.73");
    assert_eq!(operate_at(at(373), 0, a, b, 0xF900), 1801, "integer, 3.73");
    // Positive angles agree in both formulas.
    assert_eq!(operate_at(at(373), 0, 0, 1, 0x0902), 900);
    assert_eq!(operate_at(at(372), 0, 0, 1, 0x0902), 900);
}

#[test]
fn divide_and_modulo_replace_a_zero_divisor_before_the_angle_reads_it() {
    let at = |version| wolf_core::CompatProfile::from_adjusted_version(version, 0xC4);
    // Combine `/` (3) and `%` (4) turn `b == 0` into 1 in place, and the
    // angle (9) then reads `(300, 1)`: 1.9 tenths, truncated to 1. Real
    // numbers with literal operands (flags 0x0E), before and from 3.73.
    for compat in [at(372), at(373)] {
        assert_eq!(operate_at(compat, -50, 300, 0, 0x390E), 1, "real /");
        assert_eq!(operate_at(compat, -50, 300, 0, 0x490E), 1, "real %");
        assert_eq!(operate_at(compat, -50, 300, 0, 0x3900), 1, "integer /");
        assert_eq!(operate_at(compat, -50, 300, 0, 0x4900), 1, "integer %");
        // The other combines leave the divisor alone: `(300, 0)` is east.
        assert_eq!(operate_at(compat, -50, 300, 0, 0xF900), 0, "integer, none");
        assert_eq!(operate_at(compat, -50, 300, 0, 0xF90E), 0, "real, none");
        assert_eq!(operate_at(compat, -50, 300, 0, 0x190E), 0, "real -");
    }
}

#[test]
fn real_assignments_cover_the_whole_table() {
    // 5: the integer remainder by the truncated value (not a float `%`).
    assert_eq!(
        operate(17, 5, 2, 0x3502),
        1,
        "17 % trunc(2.5), not 17 % 2.5"
    );
    assert_eq!(operate(17, 1, 2, 0x3502), 0, "17 % trunc(0.5): by 1");
    // 6 / 7: at least / at most, compared in doubles.
    assert_eq!(operate(2, 5, 2, 0x3602), 2, "max(2, 2.5) keeps 2");
    assert_eq!(operate(2, 7, 2, 0x3602), 3, "max(2, 3.5) is 3");
    assert_eq!(operate(3, 7, 2, 0x3702), 3, "min(3, 3.5) keeps 3");
    assert_eq!(operate(3, 5, 2, 0x3702), 2, "min(3, 2.5) is 2");
    assert_eq!(operate(3, -5, 2, 0x3702), -2, "min(3, -2.5) is -2");
    // 8: the absolute value of the truncated value.
    assert_eq!(operate(0, -7, 2, 0x3802), 3, "abs(-3.5)");
    assert_eq!(operate(0, 7, 2, 0x3802), 3, "abs(3.5)");
    // 10 / 11: on the value itself, not truncated first.
    assert_eq!(operate(0, 1801, 2, 0x3A02), 999, "sin 90.05 degrees");
    assert_eq!(operate(0, 1801, 2, 0x3A00), 1000, "integer: sin 90 degrees");
    assert_eq!(operate(0, 1, 2, 0x3B02), 999, "cos 0.05 degrees");
    assert_eq!(operate(0, 1, 2, 0x3B00), 1000, "integer: cos 0");
    // 12: the square root of the value times 1,000; 0 below 0.
    assert_eq!(operate(0, 9, 4, 0x3C02), 1500, "sqrt(2.25)");
    assert_eq!(operate(0, -9, 4, 0x3C02), 0);
}

#[test]
fn combine_operators_past_the_table_are_zero_in_real_numbers() {
    // Combine 15 with an assignment other than the angle: Game.exe clears
    // the real value (`xorps`); in integers we keep operand `a`.
    assert_eq!(operate(5, 42, 99, 0xF002), 0, "real = 0.0");
    assert_eq!(operate(5, 42, 99, 0xF102), 5, "real += 0.0");
    assert_eq!(operate(5, 42, 99, 0xF000), 42, "integer");
}

#[test]
fn ver_3_50_gates_the_bit_operators_and_the_square_root() {
    let (v349, v350) = (
        wolf_core::CompatProfile::from_adjusted_version(349, 0xC4),
        wolf_core::CompatProfile::from_adjusted_version(350, 0xC4),
    );
    // Or, xor and shift (7..=9) came with 3.50; before it they are past
    // the table: operand `a` in integers, 0.0 in real numbers.
    for (op, value) in [(0x7000, 14), (0x8000, 6), (0x9000, 12 << 10)] {
        assert_eq!(operate_at(v350, 0, 12, 10, op), value, "{op:#x} at 3.50");
        assert_eq!(operate_at(v349, 0, 12, 10, op), 12, "{op:#x} before 3.50");
        assert_eq!(operate_at(v349, 5, 12, 10, op | 0x02), 0, "{op:#x} real");
    }
    // Random (6) is still in the old table.
    assert_eq!(operate_at(v349, 0, 4, 4, 0x6000), 4);
    // The square root (12) came with 3.50; before it the destination is
    // left as it is, and the command still runs.
    assert_eq!(operate_at(v350, 5, 4, 0, 0xC00), 2000);
    assert_eq!(operate_at(v349, 5, 4, 0, 0xC00), 5);
    assert_eq!(operate_at(v349, 5, 4, 0, 0xC02), 5, "real");
    assert_eq!(
        operate_at(v349, 5_000_000, 4, 0, 0xC01),
        5_000_000,
        "not clamped"
    );
    // The angle reads the raw operands before 3.50 too.
    assert_eq!(operate_at(v349, 5, 0, 1, 0xF900), 900);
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
    interpreter.resume(&NONE, &mut vars);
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
    interpreter.resume(&NONE, &mut vars);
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
    interpreter.resume(&NONE, &mut vars);
    assert_eq!(vars.variables.string(0), "xy");
}

#[test]
fn sys_s_text_code_expands_system_strings_with_the_default_key_names() {
    // `\sysS[n]` reads system string `n` (confirmed on 3.714 and 3.691);
    // strings 1..=3 are the Confirm / Cancel / Sub keyboard key names,
    // `SPACE` / `ESC` / `S` by default. Universal: the text-code table
    // does not depend on the build era.
    let set = EventCommand {
        str_args: vec![WolfString::new(
            "A:\\sysS[1] B:\\sysS[2] C:\\sysS[3] D:\\sysS[4]",
        )],
        ..command(122, &[3_000_000, 0, 0])
    };
    let (mut interpreter, mut vars) = run(&[set]);
    interpreter.resume(&NONE, &mut vars);
    assert_eq!(vars.variables.string(0), "A:SPACE B:ESC C:S D:");
    // A stored binding wins over the default.
    vars.variables.set_system_string(1, "Enter".to_owned());
    let set = EventCommand {
        str_args: vec![WolfString::new("\\sysS[1]")],
        ..command(122, &[3_000_000, 0, 0])
    };
    interpreter.start(SCOPE, &[set]);
    interpreter.resume(&NONE, &mut vars);
    assert_eq!(vars.variables.string(0), "Enter");
}

#[test]
fn a_source_two_that_names_no_string_variable_writes_the_error_text() {
    // A common event's `122` on a variable that holds a number:
    // `[S0, 2, 1600023]` where 1600023 holds a number.
    let (mut interpreter, mut world) = run(&[command(122, &[3_000_000, 2, 1_600_023])]);
    world.variables.set_int(SCOPE, 1_600_023, 100);
    world.variables.set_string(3_000_000, "old");
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.string(0), "<<ERROR>>");
}

#[test]
fn a_source_one_on_a_number_variable_writes_the_error_text_and_runs() {
    // `[S0, 1, 1600023]` where 1600023 holds a number: the command is not skipped.
    let (mut interpreter, mut world) = run(&[command(122, &[3_000_000, 1, 1_600_023])]);
    world.variables.set_int(SCOPE, 1_600_023, 100);
    world.variables.set_string(3_000_000, "old");
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.string(0), "<<ERROR>>");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn a_destination_reading_operation_on_a_number_variable_runs_on_the_error_text() {
    // `+=` (0x100) and Replace (0x900) read the destination first; a number variable reads
    // as the error text, and what comes of it is stored by `atoi` (0).
    for flags in [0x100, 0x900] {
        let mut set = command(122, &[1_600_023, flags]);
        set.str_args = vec![WolfString::new("5")];
        let (mut interpreter, mut world) = run(&[set]);
        world.variables.set_int(SCOPE, 1_600_023, 7);
        assert_eq!(
            interpreter.resume(&NONE, &mut world),
            Some(InterpreterSignal::Completed),
            "flags {flags:#x}"
        );
        assert!(
            interpreter.take_unsupported().is_empty(),
            "flags {flags:#x} must not skip"
        );
        assert_eq!(
            world.variables.get_int(SCOPE, 1_600_023),
            0,
            "flags {flags:#x}"
        );
    }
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
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.text_input.typed(), "Ed", "the initial text (0x2000)");
    interpreter.resume(&NONE, &mut world);
    let sys68 = |world: &EventWorld| {
        world
            .variables
            .system_string(SYSTEM_STRING_KEYBOARD_INPUT)
            .to_owned()
    };
    assert_eq!(sys68(&world), "Ed");
    world.text_input.set_typed("Edy");
    interpreter.resume(&NONE, &mut world);
    assert_eq!(sys68(&world), "Edy");
    world
        .text_input
        .answer(TextInputAnswer::Entered("Edy".to_owned()));
    interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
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

/// A 6 x 3 floor of real tiles as a `MapInfo`: the hero on (0, 1) and
/// event 5, with a graphic, on (3, 1).
fn find_path_map() -> MapInfo {
    use wolf_core::collision::MapCollision;
    use wolf_core::contact::HalfPoint;
    use wolf_core::map_info::{CharacterInfo, EventInfo};
    use wolf_core::native_characters::LiveEvent;
    use wolf_core::test_support::{map, tileset};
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
    interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(0), "a.sav\nb.sav");
    assert_eq!(world.variables.string(1), "a.sav\nb.sav");
    assert_eq!(world.variables.string(2), "");
    assert_eq!(world.variables.string(3), "<<ERROR>>");
    assert_eq!(world.variables.string(4), "<<ERROR>>");
    assert_eq!(world.variables.string(5), "<<ERROR>>");
    assert!(interpreter.take_unsupported().is_empty());

    // Without a host nothing can be listed.
    let (mut interpreter, mut world) = run(&commands[..1]);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(0), "<<ERROR>>");
}

#[test]
fn folder_listings_use_the_upper_cased_name_order() {
    let command = EventCommand {
        str_args: vec![WolfString::new("Data/")],
        ..command(122, &[3_000_000, 0x700, 0])
    };
    let mut host = MemoryFolders::default();
    // Bytewise order, as a host may answer it.
    let names = [
        "A1",
        "A_1",
        "Ab",
        "BGM.wolf",
        "BasicData.wolf",
        "SE.wolf",
        "SystemFile.wolf",
        "dotH.wolf",
    ];
    host.folders
        .insert("Data".to_owned(), names.map(str::to_owned).to_vec());
    let (mut interpreter, mut world) = run(&[command]);
    world.strings = StringServices::new(Rc::new(host));
    interpreter.resume(&NONE, &mut world);
    assert_eq!(
        world.variables.string(0),
        "A1\nAb\nA_1\nBasicData.wolf\nBGM.wolf\ndotH.wolf\nSE.wolf\nSystemFile.wolf"
    );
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
        Some(
            "\u{1}\u{5}\u{7}\u{f}\u{1c}\u{17}\u{1}\u{2}\u{13}\u{1}\u{2}\u{5}\u{1}\u{5}\u{3}\u{f}\u{1c}\u{22}Slime\nHP \
             \u{1}\u{5}\u{11}\u{f}\u{1c}\u{17}35"
        ),
        "value codes expanded, the codes Game.exe compiles turned into markers"
    );
}

#[test]
fn string_operations_copy_string_variables() {
    // CE 182 line 49 copies `C[5]` into `C[9]`; CE 188 line 11 keeps
    // the playing BGM's file (system string 33).
    let body = vec![
        command(122, &[1_600_009, 1, 1_600_005]),
        command(122, &[1_600_008, 1, 9_900_033]),
        command(122, &[1_600_008, 0x101, 3_000_000]),
        // A number is not read as a string: it reads as the error text.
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
    interpreter.resume(&NONE, &mut world);
    let cself = world.common_selves.get(182).unwrap();
    assert_eq!(cself.string(9), "Wolfarl attacks");
    assert_eq!(cself.string(8), "BGM/Battle.mid!");
    assert_eq!(cself.string(7), "<<ERROR>>");
    assert!(interpreter.take_unsupported().is_empty());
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
    // The `\r` of a CRLF break does not stay with the line.
    assert_eq!(s(2), "Slime appeared!");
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
    // Game.exe's search finds no empty needle: contains, starts with and ends with fail, does not
    // contain holds.
    assert!(!test(2, "") && !test(3, "") && !test(5, "") && test(4, ""));
    assert!(!test(0, "") && test(1, ""));
}

#[test]
fn string_operators_4_to_6_never_hold_before_ver_3_50() {
    // Ver 3.50 added "does not contain", "ends with" and the regular
    // expression; before it they are past the table: false, and the
    // branch takes its else case.
    let test = |version: i32, op: i32, literal: &str| {
        let branch = string_branch(0x11, &[(op << 28) | 3_000_000], &[literal]);
        let mut world = with_s0("Wolf RPG");
        world.map_info.compat = wolf_core::CompatProfile::from_adjusted_version(version, 0xC4);
        messages_with(&branch, world)
    };
    for (op, literal) in [(4, "Editor"), (5, "RPG"), (6, "W.*")] {
        assert_eq!(test(350, op, literal), ["yes"], "op {op} at 3.50");
        assert_eq!(test(349, op, literal), ["no"], "op {op} before 3.50");
    }
    // An empty needle does not make operator 4 hold before 3.50 either.
    assert_eq!(test(349, 4, ""), ["no"]);
    assert_eq!(test(350, 4, ""), ["yes"]);
    // Operators 0..=3 are the same in both eras.
    assert_eq!(test(349, 3, "Wolf"), ["yes"]);
}

#[test]
fn expanded_strings_drop_carriage_returns_before_a_cut_and_a_comparison() {
    // A literal "\r\nTail" is stored as "\nTail"; cutting its first
    // character with 122 0x400 leaves "\n", and a 112 against the literal
    // "\r\n" matches because that literal drops its `\r` too.
    let mut commands = vec![
        EventCommand {
            str_args: vec![WolfString::new("\r\nTail")],
            ..command(122, &[3_000_001, 0])
        },
        command(122, &[3_000_000, 0x401, 3_000_001]),
    ];
    commands.extend(string_branch(0x11, &[3_000_000], &["\r\n"]));
    assert_eq!(messages_with(&commands, EventWorld::default()), ["yes"]);

    let world = run_to_end(&commands[..2], EventWorld::default());
    assert_eq!(world.variables.string(0), "\n");
    assert_eq!(world.variables.string(1), "Tail");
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
    // The whole left side must match.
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
fn calls_take_string_arguments_and_leave_other_numbers_alone() {
    // "Say": message "\cself[5] x\cself[0] (\cself[1])"; C[1] declares the default 1,
    // which a call never applies: it stays 0.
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
        ["Herb x7 (0)", "Bread x2 (0)"]
    );
}

#[test]
fn calls_compile_the_text_codes_of_literal_string_arguments() {
    // "Tag" (CE 6) keeps its argument, then cuts it after the first "]": the
    // one ending the tag, as `\-[n]` compiled to a marker has none.
    let tag = test_common_event(
        6,
        "Tag",
        0,
        1,
        None,
        vec![
            command(122, &[1_600_006, 1, 1_600_005]),
            string_op(1_600_005, 0xB00, &["]"]),
        ],
    );
    let literal = vec![WolfString::new("Tag"), WolfString::new("\\-[-20][TAG]")];
    for (opcode, target) in [(300, 0), (210, 500_006)] {
        let mut call = command(opcode, &[target, 0x1010, 0]);
        call.str_args.clone_from(&literal);
        let world = run_to_end(&[call], world_with(vec![tag.clone()]));
        let cself = world.common_selves.get(6).expect("the callee ran");
        assert_eq!(cself.string(5), "", "command {opcode}");
        assert_eq!(
            wolf_core::text_codes::expand(cself.string(6), |_, _| None).lines[0].spans,
            [
                TextSpan::Code(LayoutCode::LetterSpacing(-20)),
                TextSpan::Text("[TAG]".to_owned()),
            ],
            "command {opcode}"
        );
    }
}

#[test]
fn calls_write_only_the_given_numbers() {
    // "Show" (CE 4) declares the defaults 0, 1, 2, 3, 4 and prints C[0..3]. A Game.exe call writes
    // only the numbers the call gives, so a call that gives fewer leaves the rest as they were, and
    // one that gives none leaves all of them (never the declared defaults).
    let show = test_common_event(
        4,
        "Show",
        5,
        0,
        None,
        vec![message("\\cself[0] \\cself[1] \\cself[2]")],
    );
    let all = command(210, &[500_004, 0x05, 10, 20, 30, 40, 50]);
    let two = command(210, &[500_004, 0x02, 1, 2]);
    let none = command(210, &[500_004, 0x00]);
    assert_eq!(
        messages_with(&[none.clone(), all, two, none], world_with(vec![show])),
        ["0 0 0", "10 20 30", "1 2 30", "1 2 30"]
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
            interpreter.resume(&input, &mut world),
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
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    // Held from before, other keys, and keys outside the mask: no.
    let still = [
        held(keys(|k| k.action = true)),
        ControlInput::press(keys(|k| k.up = true)),
        ControlInput::press(keys(|k| k.sub = true)),
    ];
    for input in still {
        assert_eq!(interpreter.resume(&input, &mut world), None, "{input:?}");
    }
    // The press answers it and the turn ends there; the
    // event goes on next frame.
    let cancel = ControlInput::press(keys(|k| k.cancel = true));
    assert_eq!(interpreter.resume(&cancel, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_000), 11);
    // Pressed on the command's own frame, the key answers at once, and
    // the turn ends all the same.
    let (mut interpreter, mut world) = run(&[command(123, &[2_000_001, 176]), message("after")]);
    assert_eq!(interpreter.resume(&cancel, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 11);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
}

#[test]
fn pov_hat_poll_stores_zero_and_is_not_skipped() {
    let (mut interpreter, mut world) = run(&[command(123, &[2_000_001, 0x501]), message("after")]);
    world.variables.set_int(SCOPE, 2_000_001, 777);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 0);
    assert!(!interpreter.is_waiting_for_key());
}

#[test]
fn pov_hat_wait_never_answers_while_centered() {
    let (mut interpreter, mut world) = run(&[command(123, &[2_000_001, 0x581]), message("after")]);
    for _ in 0..5 {
        assert_eq!(interpreter.resume(&NONE, &mut world), None);
        assert!(interpreter.is_waiting_for_key());
    }
    let pressed = ControlInput::press(keys(|k| k.up = true));
    assert_eq!(interpreter.resume(&pressed, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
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
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("Pausing"));
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    let held_confirm = held(keys(|k| k.action = true));
    assert_eq!(interpreter.resume(&held_confirm, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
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
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    for _ in 0..4 {
        assert_eq!(interpreter.resume(&repeating_confirm(), &mut world), None);
        assert!(interpreter.is_waiting_for_key());
        assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
    }
    // Let go, and the next press answers the second wait.
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert!(interpreter.is_waiting_for_key());
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert!(!interpreter.is_waiting_for_key());
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 10);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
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
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert_eq!(interpreter.resume(&repeating_confirm(), &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_003), 1);
    assert!(interpreter.is_waiting_for_key());
    let mut both = held(keys(|k| {
        k.action = true;
        k.cancel = true;
    }));
    both.wait.confirm = true;
    both.pressed.cancel = true;
    assert_eq!(interpreter.resume(&both, &mut world), None);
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
    assert_eq!(interpreter.resume(&NONE, &mut world), None);
    assert_eq!(interpreter.resume(&ControlInput::CONFIRM, &mut world), None);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 10);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
    assert_eq!(
        interpreter.resume(&held(keys(|k| k.action = true)), &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(world.variables.get_int(SCOPE, 2_000_002), 0);
}

#[test]
fn a_wait_on_one_named_keyboard_key_answers_every_pass_while_it_is_held() {
    // The dash common event: `123 wait, key A (code 130)` in a loop. The held key answers each
    // pass, so a game can poll a held key; a basic-key wait would be consumed instead.
    const WAIT_KEYBOARD_KEY: i32 = 0x1000 | 0x100 | 0x80;
    let commands = [
        command(123, &[2_000_001, WAIT_KEYBOARD_KEY, 130]),
        command(123, &[2_000_002, WAIT_KEYBOARD_KEY, 130]),
        command(123, &[2_000_003, WAIT_KEYBOARD_KEY, 130]),
    ];
    let (mut interpreter, mut world) = run(&commands);
    let held_a = held(keys(|k| k.keys.set(0x1E, true)));
    for _ in 0..4 {
        interpreter.resume(&held_a, &mut world);
    }
    for dest in [2_000_001, 2_000_002, 2_000_003] {
        assert_eq!(world.variables.get_int(SCOPE, dest), 130, "{dest}");
    }
}

#[test]
fn held_directions_are_not_consumed_so_they_keep_repeating() {
    assert!(!key_input::consumable(2));
    assert!(!key_input::consumable(9));
    assert!(key_input::consumable(wolf_core::key_input::KEY_CONFIRM));
    assert!(key_input::consumable(100 + 0x2C));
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
        interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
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
        interpreter.resume(&NONE, &mut world);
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

#[test]
fn info_reads_a_kept_followers_own_id() {
    use wolf_core::map_info::CharacterInfo;
    // The runner keeps the five followers on the map: field 10 reads their
    // own ID (-3..=-7), not the absent event's; the hero and map events
    // read as before.
    let mut map = info_map();
    map.follower_characters = vec![CharacterInfo::default(); 5];
    let read = |i: i32, character, field| command(124, &[2_000_000 + i, 0x1000, character, field]);
    let (values, skipped) = read_info_on(
        map,
        &[
            read(0, -7, 10),
            read(1, -3, 10),
            read(2, -5, 10),
            read(3, -2, 10),
            read(4, 7, 10),
            read(5, -3, 5),
        ],
        6,
    );
    // The hero's event ID is not answered: 0.
    assert_eq!(values, [-7, -3, -5, 0, 7, 0]);
    assert_eq!(skipped, [] as [usize; 0]);
}

/// [`info_map`] with a 4 x 3 grid of 2 layers: tile `100 + cell` on
/// layer 0, `7` on layer 1 at (1, 1) only (`NO_TILE` elsewhere), tag 3 at (1, 1), a wall at
/// (2, 1); event 7 stands on tile (4, 3) off the grid, and event 12 on
/// (2, 2) is solid.
fn gridded_info_map() -> MapInfo {
    use wolf_core::map_info::MapGrid;
    let mut tiles: Vec<u32> = (0..12).map(|cell| 100 + cell).collect();
    tiles.extend((0..12).map(|cell| if cell == 5 { 7 } else { u32::MAX }));
    let mut tags = vec![0; 12];
    tags[5] = 3;
    // Layer 0 tags (1, 1) with 2, layer 1 with 3.
    let mut layer_tags = vec![0; 24];
    layer_tags[5] = 2;
    layer_tags[12 + 5] = 3;
    let mut passable = vec![true; 12];
    passable[6] = false;
    let mut map = info_map();
    map.events[1].position = wolf_core::contact::HalfPoint::of_tile(3, 0);
    map.events[1].solid = true;
    map.grid = std::sync::Arc::new(MapGrid {
        size: (4, 3),
        layers: 2,
        tiles,
        tags,
        layer_tags,
        passable,
        tag_numbers: std::sync::Arc::default(),
        tileset: None,
        past_end_passes: false,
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
            read(10, 10, 1, 1), // no third layer: 0
            read(11, 2, 2, 1),  // tile only: wall
            read(12, 2, 3, 0),  // tile only: open under a solid event
            read(13, 4, 1, 1),  // top chip: layer 1's
            read(14, 4, 0, 0),  // top chip: layer 0's
            read(15, 5, 1, 1),  // layer 1 chip
            read(16, 6, 1, 1),  // layer 2 chip
            read(17, 7, 1, 1),  // no third layer: 0
            read(18, 4, 9, 9),  // off the map: the sibling reads' 0
            read(19, 6, -1, 0),
            read(20, 9, 9, 9),
        ],
        21,
    );
    assert_eq!(
        values[..17],
        // v3.00+ (the latest profile): base tile n reads slot n + 32.
        [3, 0, 12, -1, 0, 1, 1, 1, 2, 3, 0, 1, 0, 39, 132, 137, 39]
    );
    assert_eq!(values[18..], [0, 0, 0]);
    // Game.exe pre-initializes the value to 0: a missing layer still runs the assignment.
    assert_eq!(values[10], 0);
    assert_eq!(values[17], 0);
    assert_eq!(skipped, [] as [usize; 0]);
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
    assert_eq!(values, [137, 0]);
    assert_eq!(skipped, [] as [usize; 0]);
}

#[test]
fn v2_info_reads_map_chips_past_16_autotile_slots() {
    // A v2.x tileset has 16 autotile slots: base tile n reads slot n + 16.
    let read = |i: i32, sub_mode: i32, x, y| {
        command(124, &[2_000_000 + i, 0x2000 | (sub_mode << 16), x, y])
    };
    let map = MapInfo {
        compat: wolf_core::CompatProfile::v224(),
        ..gridded_info_map()
    };
    let (values, skipped) = read_info_on(
        map,
        &[
            read(0, 4, 1, 1), // top chip: layer 1's
            read(1, 4, 0, 0), // top chip: layer 0's
            read(2, 5, 1, 1), // layer 1 chip
            read(3, 6, 1, 1), // layer 2 chip
        ],
        4,
    );
    assert_eq!(values, [23, 116, 121, 23]);
    assert_eq!(skipped, [] as [usize; 0]);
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
    interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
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
    interpreter.resume(&NONE, &mut world);
    let values: Vec<i32> = (0..4)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    // Tile (5, 3) is centred at screen (64, 40), and that point is in it.
    assert_eq!(values, [64, 40, 5, 3]);
}

#[test]
fn info_stores_0_for_a_sub_mode_the_engine_cannot_read() {
    // Sub-mode 0x1f is outside 0..=30 + 150..=162's modelled set: Game.exe pre-initializes the
    // value to 0 and runs the assignment (`v3.691`).
    let (values, skipped) = read_info_on(
        screen_info_map(),
        &[command(124, &[2_000_000, 0x2000 | (0x1f << 16), 1, 1])],
        1,
    );
    assert_eq!((values[0], skipped), (0, vec![]));
}

#[test]
fn info_reads_the_map_size_and_id_with_the_header_bit_common_event_40_sets() {
    // CE 40's `124 [C40, 0x3040, 0]`, `[C44, 0x3040, 15]` and `[C45, 0x3040, 16]` (native
    // click-move notes, section 2) read the map ID and size. Sources 1..3 never read bit 0x40: it
    // changes none of these reads, and Game.exe does not reject a field read with it (`124
    // [1600012, 12352, 26]` reads a character field).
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
fn info_reads_audio_positions_and_untraced_fields_as_zero() {
    // Map 120's CE 392 reads the BGM position (field 3); the BGS
    // position and the table's other cases read 0; the lengths read -1 with
    // nothing playing.
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
    let fields = [3, 4, 5, 6, 8, 35];
    let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
    let (values, skipped) = read_info(&commands, 6);
    assert_eq!(values, [0, 0, -1, -1, 0, 0]);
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
    let scope = wolf_core::parallel::trigger_scope(3);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(scope, &body);
    interpreter.resume(&NONE, &mut world);
    let v = |n| world.variables.get_int(scope, 2_000_000 + n);
    assert_eq!((v(0), v(1), v(2)), (-1, -1, -1));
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

/// The icon marker of `\i[708]`: `01 05 16` and three digits plus 14.
const ICON_708: &str = "\u{1}\u{5}\u{16}\u{e}\u{19}\u{12}";

#[test]
fn string_literals_compile_text_codes_and_cut_first_character_takes_a_marker() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 708);
    let commands = [
        string_op(3_000_000, 0, &[r"\i[\v[0]]\!\w[20]"]),
        string_op(3_000_003, 0, &[r"\\"]),
        command(122, &[3_000_001, 0x401, 3_000_000]),
        command(122, &[3_000_002, 0x401, 3_000_000]),
    ];
    let world = run_to_end(&commands, world);
    assert_eq!(world.variables.string(1), ICON_708);
    assert_eq!(world.variables.string(2), "\u{1}\u{2}\u{f}");
    assert_eq!(world.variables.string(0), r"\w[20]");
    assert_eq!(world.variables.string(3), "\u{1}\u{2}\u{1}");
}

#[test]
fn string_conditions_compare_compiled_markers_with_literal_codes() {
    let world = with_s0("\u{1}\u{2}\u{f}");
    let branch = string_branch(0x11, &[3_000_000], &[r"\!"]);
    assert_eq!(messages_with(&branch, world.clone()), ["yes"]);
    let branch = string_branch(0x11, &[3_000_000], &[r"\."]);
    assert_eq!(messages_with(&branch, world), ["no"]);
}

#[test]
fn load_file_of_a_missing_file_stores_no_file() {
    let load = command(122, &[3_000_000, 0x500, 0, 0]);
    let load = EventCommand {
        str_args: vec![WolfString::new("Save/config.sys")],
        ..load
    };
    let mut host = MemoryFolders::default();
    host.files
        .insert("Save/there.txt".to_owned(), br"a\!b".to_vec());
    let (mut interpreter, mut world) = run(&[
        load.clone(),
        EventCommand {
            str_args: vec![WolfString::new("Save/there.txt")],
            ..command(122, &[3_000_001, 0x500, 0, 0])
        },
    ]);
    world.strings = StringServices::new(Rc::new(host));
    world.variables.set_string(3_000_000, "stale");
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(0), "<NoFile>");
    assert_eq!(world.variables.string(1), "a\u{1}\u{2}\u{f}b");
}

#[test]
fn commands_121_and_124_see_one_hero_shadow_under_both_its_names() {
    // Command 121 writes one name and reads the other at once: system variable 36 holds
    // a signed 16-bit word, the hero shows its low byte. Command 124 reads field 8 of the
    // hero (-2) from the drawn shadow. A character variable write draws at once; system
    // variable 36 waits for the copy Game.exe makes once a frame, so in the run of the
    // write it still reads the boot shadow 0 (the runner's next tick shows the new one:
    // `event::tests::a_system_variable_36_write_is_drawn_from_the_next_tick`).
    for (dest, written, held, shown, read_at_once) in [
        (9_000_036, 6, 6, 6, 0),
        (9_180_005, 6, 6, 6, 6),
        (9_000_036, -1, -1, 255, 0),
        (9_180_005, -1, -1, 255, -1),
        (9_180_005, 0x1_0102, 0x0102, 2, 2),
    ] {
        let (mut interpreter, mut world) = run(&[
            command(121, &[dest, written, 0, 0]),
            command(121, &[2_000_000, 9_000_036, 0, 0]),
            command(121, &[2_000_001, 9_180_005, 0, 0]),
            command(124, &[2_000_002, 0x1000, -2, 8]),
        ]);
        interpreter.resume(&NONE, &mut world);
        assert_eq!(
            (v(&world, 0), v(&world, 1), v(&world, 2)),
            (held, shown, read_at_once),
            "{dest} = {written}"
        );
        assert_eq!(i32::from(world.variables.hero_shadow()), shown);
        world.variables.latch_shadows();
        assert_eq!(i32::from(world.variables.drawn_hero_shadow()), shown);
    }
}

#[test]
fn a_real_result_next_to_a_whole_number_is_that_number_from_ver_3_69() {
    let at = |version| wolf_core::CompatProfile::from_adjusted_version(version, 0xC4);
    // `100000 *= 115 / 100` in real numbers (combine `/`, assign `*=`, literal operands).
    let scaled = |version| operate_at(at(version), 100_000, 115, 100, 0x330E);
    assert_eq!(scaled(368), 114_999);
    assert_eq!(scaled(369), 115_000);
    assert_eq!(scaled(373), 115_000);
    // A 3.691 runtime reading such data does not snap.
    let older = wolf_parsers::ExeVersion {
        major: 3,
        minor: 691,
    };
    let older = at(373).with_executable(Some(older));
    assert_eq!(operate_at(older, 100_000, 115, 100, 0x330E), 114_999);
}

#[test]
fn a_huge_real_result_changes_sign_only_on_builds_3_694_to_3_739() {
    use wolf_parsers::ExeVersion;
    let data = wolf_core::CompatProfile::from_adjusted_version(373, 0xC4);
    let build = |minor| data.with_executable(Some(ExeVersion { major: 3, minor }));
    // `2,000,000,000 += 2,000,000,000` and its negative.
    let add = |compat, sign: i32| {
        let limit = sign * 2_000_000_000;
        operate_at(compat, limit, limit, 0, 0x010E)
    };
    assert_eq!(add(build(736), 1), -2_000_000_000);
    assert_eq!(add(build(736), -1), 2_000_000_000);
    for compat in [data, build(740)] {
        assert_eq!(add(compat, 1), 2_000_000_000);
        assert_eq!(add(compat, -1), -2_000_000_000);
    }
}

#[test]
fn command_124_reads_the_effect_option_from_3_739() {
    use wolf_parsers::ExeVersion;
    let mut map = info_map();
    map.hero.opacity = 200;
    map.hero.opacity_offset = -50;
    map.hero.shake = (3, 0);
    map.tile_size = 32;
    let read = |i: i32, header: i32, field| command(124, &[2_000_000 + i, header, -2, field]);
    let commands = [
        read(0, 0x1000, 26),
        read(1, 0x1080, 26),
        read(2, 0x1008, 26),
        read(3, 0x1000, 6),
        read(4, 0x1080, 6),
        read(5, 0x1008, 6),
    ];
    let (values, _) = read_info_on(map.clone(), &commands, 6);
    assert_eq!(values, [200, 150, 200, 19, 19, 16]);
    map.compat = map.compat.with_executable(Some(ExeVersion {
        major: 3,
        minor: 736,
    }));
    let (values, _) = read_info_on(map, &commands, 6);
    assert_eq!(values, [200, 200, 200, 19, 19, 19]);
}

#[test]
fn command_124_reads_fixed_direction_and_above_characters_from_3_736() {
    let mut map = info_map();
    map.hero.direction_fixed = true;
    map.events[0].above_characters = true;
    let read = |i: i32, character, field| command(124, &[2_000_000 + i, 0x1000, character, field]);
    let commands = [
        read(0, -2, 31),
        read(1, -2, 32),
        read(2, -1, 31),
        read(3, -1, 32),
    ];
    let (values, _) = read_info_on(map.clone(), &commands, 4);
    assert_eq!(values, [1, 0, 0, 1]);
    map.compat = map.compat.with_executable(Some(wolf_parsers::ExeVersion {
        major: 3,
        minor: 691,
    }));
    let (values, _) = read_info_on(map, &commands, 4);
    assert_eq!(values, [0, 0, 0, 0]);
}
