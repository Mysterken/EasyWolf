//! Variable and string commands (121, 122), key-input helpers and the system information queries (124).

use super::*;
use crate::ecma_regex;
use crate::text_codes;

/// The angle of the point `(x, y)` in tenths of a degree, `0..3600`, 0 for
/// the origin: `(3600 - t) % 3600` for `t = atan2(y, x) / -π * 1800`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`truncate` saturates to the 2,000,000,000 bound, so `3600 - t` fits an i32"
)]
pub(super) fn angle_of(x: i32, y: i32) -> i32 {
    (3600 - truncate(f64::from(y).atan2(f64::from(x)) / -ANGLE_PI * 1800.0)).rem_euclid(3600)
}
/// The angle functions of assignment codes 9..12 (Game.exe, jump
/// tables), on the destination `current` and the
/// operand `value`; `None` for other codes. Angles are in tenths of a
/// degree, and every result is truncated toward 0 (`cvttsd2si`), so
/// `sin 300` is 499 for the 0.49999999998 the game's π gives:
///
/// - `9` the angle of the point `(current, value)`: `(3600 - t) % 3600` for
///   `t = atan2(value, current) / -π * 1800`, in `0..3600`, 0
///   for the origin;
/// - `10` / `11` the sine / cosine of the angle `value`, times 1,000;
/// - `12` the square root of `value` times 1,000, 0 below 0.
pub(super) fn angle_function(op: i32, current: i32, value: i32) -> Option<i32> {
    let y = f64::from(value);
    let radians = y * ANGLE_PI / 1800.0;
    Some(match op {
        9 => angle_of(current, value),
        10 => truncate(radians.sin() * 1000.0),
        11 => truncate(radians.cos() * 1000.0),
        12 if value < 0 => 0,
        12 => truncate(y.sqrt() * 1000.0),
        _ => return None,
    })
}
/// `current ?= value` for assignment code `op` of a 250 command (bits 4..8):
/// `0` =, `1` +=, `2` -=, `3` *=, `4` /=, `5` %=, `6` at least, `7` at
/// most, `8` absolute value, `9..=12` the angle functions
/// ([`angle_function`]). `None` for other codes and division by 0.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`wrapping_div` and `wrapping_rem` panic only on a zero divisor, which the `value != 0` test rules out"
)]
pub(super) fn assign(op: i32, current: i32, value: i32) -> Option<i32> {
    match op {
        0 => Some(value),
        1 => Some(current.wrapping_add(value)),
        2 => Some(current.wrapping_sub(value)),
        3 => Some(current.wrapping_mul(value)),
        4 => (value != 0).then(|| current.wrapping_div(value)),
        5 => (value != 0).then(|| current.wrapping_rem(value)),
        6 => Some(current.max(value)),
        7 => Some(current.min(value)),
        8 => Some(value.wrapping_abs()),
        _ => angle_function(op, current, value),
    }
}
/// Command 121 low-byte flags.
mod variable_flags {
    /// Limit the result to ±999,999.
    pub const CLAMP: i32 = 0x01;
    /// Real-number calculation, truncated toward 0.
    pub const REAL: i32 = 0x02;
    /// `a` is a number, never read as a variable.
    pub const A_LITERAL: i32 = 0x04;
    /// `b` is a number, never read as a variable.
    pub const B_LITERAL: i32 = 0x08;
    /// Store into the variable whose reference `dest` holds.
    pub const DEST_INDIRECT: i32 = 0x10;
    /// Read `a` once more: its value is a variable reference.
    pub const A_INDIRECT: i32 = 0x20;
    /// Read `b` once more: its value is a variable reference.
    pub const B_INDIRECT: i32 = 0x40;
    /// Every low-byte flag Game.exe reads.
    pub const KNOWN: i32 = 0x7F;
}
/// Integer results of 121 saturate to `±LIMIT` (Game.exe computes in 64
/// bits and clamps every `+ - *`).
pub(super) const VARIABLE_LIMIT: i64 = 2_000_000_000;
/// The bound of [`variable_flags::CLAMP`].
pub(super) const VARIABLE_CLAMP_LIMIT: i32 = 999_999;
/// Smallest variable reference; an indirect read of anything lower is an
/// error in Game.exe.
pub(super) const FIRST_REFERENCE: i32 = 1_000_000;
/// `value` saturated to `±VARIABLE_LIMIT`.
pub(super) fn saturate(value: i64) -> i32 {
    i32::try_from(value.clamp(-VARIABLE_LIMIT, VARIABLE_LIMIT)).unwrap_or(0)
}
/// `value` truncated toward 0 and saturated (Game.exe converts with
/// `vcvttpd2qq`, then clamps).
pub(super) fn truncate(value: f64) -> i32 {
    // `as` saturates out-of-range doubles and maps NaN to 0.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "the float to integer `as` saturates and maps NaN to 0, which is the conversion wanted"
    )]
    saturate(value.trunc() as i64)
}
/// The divisor Game.exe uses for `divisor`: 0 divides by 1.
pub(super) fn nonzero(divisor: i32) -> i32 {
    if divisor == 0 { 1 } else { divisor }
}
/// `a ? b` for operator code `op` (bits 12..16 of a 121 command): `0` +,
/// `1` -, `2` *, `3` /, `4` %, `5` bitwise and, `6` a random value from `a`
/// to `b` (both included, either order), `7` or, `8` xor, `9` shift `a` left
/// by `b` (right by `-b`), modulo 32, anything above that `a` alone. `+ - *`
/// saturate; dividing by 0 divides by 1.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the operands are i32 values widened to i64, so their sum, difference and product cannot overflow an i64"
)]
pub(super) fn combine(op: i32, a: i32, b: i32, random: &mut dyn RandomSource) -> Option<i32> {
    let (wide_a, wide_b) = (i64::from(a), i64::from(b));
    Some(match op {
        0 => saturate(wide_a + wide_b),
        1 => saturate(wide_a - wide_b),
        2 => saturate(wide_a * wide_b),
        3 => saturate(wide_a / i64::from(nonzero(b))),
        4 => saturate(wide_a % i64::from(nonzero(b))),
        5 => a & b,
        6 => random.range_inclusive(a, b),
        7 => a | b,
        8 => a ^ b,
        9 => shift(a, b),
        // Game.exe's table ends at 9: a larger operator (the editor writes 15
        // for "no second operation") bypasses it and the value is `a`.
        _ => a,
    })
}
/// `a << b` for `b >= 0`, else the arithmetic `a >> -b`, the count modulo
/// 32.
pub(super) fn shift(a: i32, b: i32) -> i32 {
    let count = b.unsigned_abs() % 32;
    if b < 0 {
        a >> count
    } else {
        a.wrapping_shl(count)
    }
}
/// [`combine`] in real numbers (flag [`variable_flags::REAL`]): `+ - * /`
/// keep fractions, the product saturates; the other operators are integer.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the product is of two i32 values widened to i64, which cannot overflow"
)]
pub(super) fn combine_real(op: i32, a: i32, b: i32, random: &mut dyn RandomSource) -> Option<f64> {
    let (real_a, real_b) = (f64::from(a), f64::from(b));
    Some(match op {
        0 => real_a + real_b,
        1 => real_a - real_b,
        2 => f64::from(saturate(i64::from(a) * i64::from(b))),
        3 => real_a / f64::from(nonzero(b)),
        _ => f64::from(combine(op, a, b, random)?),
    })
}
/// `current ?= value` for assignment code `op` (bits 8..12 of a 121
/// command): `0` =, `1` +=, `2` -=, `3` *=, `4` /=, `5` %=, `6` at least,
/// `7` at most, `8` absolute value, `9..=12` the angle functions
/// ([`angle_function`]). Saturates; dividing by 0 divides by 1. `None` for
/// other codes.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the operands are i32 values widened to i64, so their sum, difference and product cannot overflow an i64"
)]
pub(super) fn assign_variable(op: i32, current: i32, value: i32) -> Option<i32> {
    let (wide_current, wide_value) = (i64::from(current), i64::from(value));
    Some(match op {
        0 => value,
        1 => saturate(wide_current + wide_value),
        2 => saturate(wide_current - wide_value),
        3 => saturate(wide_current * wide_value),
        4 => saturate(wide_current / i64::from(nonzero(value))),
        5 => saturate(wide_current % i64::from(nonzero(value))),
        6 => current.max(value),
        7 => current.min(value),
        8 => value.wrapping_abs(),
        _ => return angle_function(op, current, value),
    })
}
/// [`assign_variable`] in real numbers, truncated toward 0: `= += -= *= /= %=`
/// (a `*=` by a factor that saturates multiplies by 1, a `/=` or `%=` by 0
/// divides by 1, as Game.exe does); the angle functions 9..=12 take the value
/// truncated, as their integer reads do (not confirmed for real numbers).
/// `None` for the other codes (not decoded).
pub(super) fn assign_real(op: i32, current: i32, value: f64) -> Option<i32> {
    let current_real = f64::from(current);
    Some(match op {
        0 => truncate(value),
        1 => truncate(current_real + value),
        2 => truncate(current_real - value),
        3 => {
            let factor = if i64::from(truncate(value)).abs() == VARIABLE_LIMIT {
                1.0
            } else {
                value
            };
            truncate(current_real * factor)
        }
        4 => truncate(current_real / if value == 0.0 { 1.0 } else { value }),
        // The remainder keeps the dividend's sign; a divisor of 0 acts as 1.
        5 => truncate(current_real % if value == 0.0 { 1.0 } else { value }),
        9..=12 => return angle_function(op, current, truncate(value)),
        _ => return None,
    })
}
/// The integer value of operand `raw`: a number, a variable, or a string
/// variable read as a decimal number (Game.exe parses it with `atoi`).
pub(super) fn operand(scope: &Scope<'_>, raw: i32) -> i32 {
    scope
        .get_string(raw)
        .map_or_else(|| scope.get_int(raw), |text| parse_leading_int(&text))
}
/// `text` as C's `atoi` reads it: leading white space, an optional sign,
/// then digits up to the first other character; 0 without digits.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the running value is held to 2^31 before each step, so `n * 10 + digit` and the negation fit an i64"
)]
pub(crate) fn parse_leading_int(text: &str) -> i32 {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i64, |n, d| {
            (n * 10 + i64::from(d - b'0')).min(i64::from(i32::MAX) + 1)
        });
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).unwrap_or(if negative { i32::MIN } else { i32::MAX })
}
/// Operand `raw` under its literal (`literal`) and indirect (`indirect`)
/// flags; `None` for an indirect value below the variable references.
pub(super) fn flagged_operand(
    scope: &Scope<'_>,
    raw: i32,
    literal: bool,
    indirect: bool,
) -> Option<i32> {
    let value = if literal { raw } else { operand(scope, raw) };
    if !indirect {
        return Some(value);
    }
    (value >= FIRST_REFERENCE).then(|| operand(scope, value))
}
/// Command 121: `[dest, a, b, flags]`, confirmed in Game.exe and
/// matched against the comments next to the Sample Game's 4,148 variable
/// operations. Bits 12..16 of `flags` combine `a` and `b` ([`combine`]);
/// bits 8..12 apply the result to `dest` ([`assign_variable`]); the low
/// byte holds [`variable_flags`]:
///
/// - `0x04` / `0x08`: `a` / `b` is a plain number ("1100000000" and
///   "1000000" in CE 79, `C[11] = 1600000 + C[0]` in CE 37);
/// - `0x10` / `0x20` / `0x40`: `dest` / `a` / `b` hold a variable reference
///   to read or write through (CE 37 "Select an enemy group at random":
///   `C[12] = *C[11]`; CE 39 sets the leader's direction `*C[10] = 4`); an
///   indirect value below 1,000,000 is an error in Game.exe, skipped here;
/// - `0x02`: real-number calculation, truncated toward 0 ("C[34] *= Attack
///   / 100" in CE 165);
/// - `0x01`: limit the result to ±999,999 (HP / SP recovery in CE 165).
///
/// Operands that name a string variable are parsed as numbers.
///
/// Bit 16 with a fifth argument `n` applies the operation to the `n + 1`
/// variables `dest..=dest + n`: the Base System divides positions kept in
/// tenths that way ("X, Y, width, height" is `[C22, 10, 0, 0x10400, 3]`)
/// and sets "Color R, G, B" to 100 with `[C53, 100, 0, 0x10000, 2]`; each of
/// its 72 range operations covers exactly the variables named for it.
/// Operands are read, and random values rolled, once per variable (Game.exe
/// loops over the whole operation).
///
/// Game.exe also keeps a precompiled fast path for plain operations that
/// wraps instead of saturating; which commands take it is not confirmed.
///
/// A combine operator above 9 is the editor's "no second operation" (it
/// writes 15 for the unary assignments 8..12): the value is operand A, and
/// Angle (9) then reads A and B as X and Y.
///
/// Skipped (false): bit 7 and bits above 16, the other-event `dest` form,
/// real-number `%=` and the rest (the angle assignments 9..12 take the
/// truncated value), and indirect references below 1,000,000.
pub(super) fn apply_variable_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    random: &mut dyn RandomSource,
) -> bool {
    use variable_flags::{
        A_INDIRECT, A_LITERAL, B_INDIRECT, B_LITERAL, CLAMP, DEST_INDIRECT, KNOWN, REAL,
    };
    let Some((&[dest, a, b, flags], extra)) = command.int_args.split_first_chunk::<4>() else {
        return false;
    };
    // The editor pads the arguments with trailing zeroes; Game.exe reads the
    // count only when the range flag is set, and ignores the rest.
    let count = if flags & VARIABLE_RANGE_FLAG != 0 {
        match extra.first().copied() {
            Some(n) if (0..MAX_VARIABLE_RANGE).contains(&n) => n,
            _ => return false,
        }
    } else {
        0
    };
    if flags & !(0xFF00 | VARIABLE_RANGE_FLAG | KNOWN) != 0 {
        return false;
    }
    let has = |flag: i32| flags & flag != 0;
    let (combine_op, assign_op) = ((flags >> 12) & 0x0F, (flags >> 8) & 0x0F);
    for offset in 0..=count {
        let mut target = dest.saturating_add(offset);
        if has(DEST_INDIRECT) {
            target = scope.get_int(target);
            if target < FIRST_REFERENCE {
                return false;
            }
        }
        let (Some(a), Some(b)) = (
            flagged_operand(scope, a, has(A_LITERAL), has(A_INDIRECT)),
            flagged_operand(scope, b, has(B_LITERAL), has(B_INDIRECT)),
        ) else {
            return false;
        };
        let current = scope.get_int(target);
        let result = if assign_op == 9 && combine_op > 9 {
            // Angle with no second operation: `a` and `b` are X and Y, and
            // the destination only receives the angle.
            Some(angle_of(a, b))
        } else if has(REAL) {
            combine_real(combine_op, a, b, random)
                .and_then(|value| assign_real(assign_op, current, value))
        } else {
            combine(combine_op, a, b, random)
                .and_then(|value| assign_variable(assign_op, current, value))
        };
        let Some(mut result) = result else {
            return false;
        };
        if has(CLAMP) {
            result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
        }
        scope.set_int(target, result);
    }
    true
}
/// Counts `cost` more commands for this interpreter and for the frame
/// (`sys 108`, Game.exe's global counter, which every interpreter feeds).
pub(super) fn charge_commands(executed: &mut u64, variables: &mut VariableStore, cost: u64) {
    *executed = executed.saturating_add(cost);
    let cost = u32::try_from(cost).unwrap_or(u32::MAX);
    variables.frame_commands = variables.frame_commands.saturating_add(cost);
}
/// The extra commands command 122 counts for its operation: the file and
/// regex forms are heavy ([`HEAVY_IO_COMMAND_COST`]).
pub(super) fn string_operation_cost(command: &EventCommand) -> u64 {
    let flags = command.int_args.get(1).copied().unwrap_or(0);
    match flags & STRING_OPERATION {
        STRING_LOAD_FILE
        | STRING_SAVE_FILE
        | STRING_LOAD_DECRYPT
        | STRING_REGEX_REPLACE
        | STRING_REGEX_EXTRACT_ALL
        | STRING_REGEX_EXTRACT_ONE => HEAVY_IO_COMMAND_COST,
        _ => 0,
    }
}
/// What command 122 reads besides the scope: the special commands' sources
/// without the databases, which the scope holds.
pub(super) struct StringSources<'a> {
    pub(super) common_events: &'a CommonEvents,
    pub(super) map_events: &'a [(u32, String)],
    pub(super) host: &'a StringServices,
    /// The map the path search reads, and the map event running.
    pub(super) map: &'a MapInfo,
    pub(super) this_event: Option<u32>,
    pub(super) pictures: &'a Pictures,
}
/// Runs the special command `text` (string-op source `<<…>>`) and gives its
/// answer; the path a `FIND_PATH_DIR` stores in an XY array (`/XY=`,
/// `/XYN=`) is stored here, once the command has read the databases.
pub(super) fn run_special(
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
    text: &str,
) -> Option<String> {
    let special = SpecialSources {
        common_events: sources.common_events,
        map_events: sources.map_events,
        databases: scope.databases(),
        host: sources.host,
        map: sources.map,
        this_event: sources.this_event,
        pictures: sources.pictures,
    };
    let (answer, path) = run_special_command_xy(text, &special)?;
    if let Some(path) = path {
        scope.dbs.xy_arrays.store_path(&path);
    }
    Some(answer)
}
/// Command 122, `[dest, flags, ..]`. The low nibble of `flags` picks the source:
///
/// - `0`: the literal `str_args[0]` (empty without one), its value codes
///   expanded first and its text codes compiled to markers
///   ([`encode_markers`]; what a string operation stores is compiled the same way):
///   Sample Game "Cook" sets a choice text,
///   CE 179 adds "\n\cself[8] ..." to the enemy name;
/// - `1`: the string variable `int_args[2]`, as it is: CE 182
///   copies `C[5]` into `C[9]`, CE 70 / 186 cut the first line of `C[7]`;
/// - `2`: the same, or, when `int_args[2]` is a number variable,
///   the string variable its value names.
///
/// `flags & 0x40F00` is the operation ([`string_result`]); `0x10` makes
/// the destination the variable `dest`'s value names. The result is
/// stored in `dest` ([`store_string_result`]): as a string,
/// or, for a number variable, read with `atoi`. The cutting
/// operations also store what is left in a source variable.
///
/// Three operations reach beyond the variables:
/// - `0x40200`: the source must start `<<` (else it becomes `<<Error>>
///   Missing "<<"`, a line break and the source, with an error window
///   not shown); the special command handler replaces it
///   ([`run_special_command`]); then (version 340 and up) its value codes
///   are expanded again, and it is stored;
/// - Load File `0x500`: the file the source names, decoded by the fourth
///   number ([`decode_file`], each `\r\n` read as `\n`) and value-expanded,
///   is stored; an empty name, or a file the host does not have,
///   stores `<NoFile>`. A
///   name starting `<<` goes to the special commands, as `0x40200` does;
/// - Save to File `0x600`: the destination's text is written to the file
///   the source names ([`encode_file`]), unless [`may_save_to`] refuses
///   it; nothing is stored.
///
/// - Regex Replace `0x40400` and Regex Extract `0x40500` search the
///   destination's text for the pattern (the source, its `<<..>>` values
///   filled in, `\d` and the like left alone): [`ecma_regex::replace_all`] puts
///   `str_args[1]` for every match, [`ecma_regex::extract`] answers the
///   capture groups line by line; the answer's value codes are expanded and it
///   replaces the destination; Regex Extract (Single Entry) `0x40600` does the same but
///   answers only the first group of the first match ([`ecma_regex::extract_one`]);
/// - Remove Special Characters `0x40000` and Cut Source Up To `0x40300` do not read the
///   destination ([`string_result`]).
///
/// Not modelled (the command is skipped, false): special commands the
/// engine does not know, and the `\` markers Game.exe puts in place before
/// searching. Source 3 (keyboard input) is
/// [`open_text_input`]'s.
/// What Game.exe reads from a command 122 source "variable named by" when the
/// variable it lands on is not a string one.
pub(super) const STRING_SOURCE_ERROR: &str = "<<\"ERROR\">>";
#[allow(
    clippy::too_many_lines,
    reason = "one flat sequence that mirrors Game.exe's command 122 handler: read the source, read the destination, then a match with one short arm per operation"
)]
pub(super) fn apply_string_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
) -> bool {
    let (Some(&dest), Some(flags)) = (command.int_args.first(), command.int_args.get(1).copied())
    else {
        return false;
    };
    let operation = flags & STRING_OPERATION;
    if !matches!(
        operation,
        STRING_ASSIGN
            | STRING_APPEND
            | STRING_COPY_FIRST_LINE
            | STRING_CUT_FIRST_LINE
            | STRING_CUT_FIRST_CHARACTER
            | STRING_CUT_LAST_CHARACTER
            | STRING_LOAD_FILE
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
            | STRING_SPECIAL
            | STRING_LIST_FOLDER
            | STRING_LOAD_DECRYPT
            | STRING_REGEX_REPLACE
            | STRING_REGEX_EXTRACT_ALL
            | STRING_REGEX_EXTRACT_ONE
            | STRING_STRIP_MARKERS
            | STRING_CUT_SOURCE_UP_TO
    ) {
        return false;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    let literal = |scope: &Scope<'_>, slot: usize| {
        let raw = command.str_args.get(slot).map_or("", |s| s.as_str());
        encode_markers(raw, |name, arg| scope.value(name, arg))
    };
    // The source, and the string variable it came from (for the cuts).
    let regex_form = matches!(
        operation,
        STRING_REGEX_REPLACE | STRING_REGEX_EXTRACT_ALL | STRING_REGEX_EXTRACT_ONE
    );
    let (source, origin) = match flags & 0x0F {
        // The regex forms read their pattern through the expander that only
        // takes the values inside `<<..>>`, so `\d` reaches the regex.
        0 if regex_form => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            (
                expand_regex_values(raw, |name, arg| scope.value(name, arg)),
                None,
            )
        }
        // A file name or a special command is read as written, value codes
        // expanded and no text code compiled.
        0 if matches!(
            operation,
            STRING_SPECIAL
                | STRING_LOAD_FILE
                | STRING_SAVE_FILE
                | STRING_LIST_FOLDER
                | STRING_LOAD_DECRYPT
        ) =>
        {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            (expand_values(raw, |name, arg| scope.value(name, arg)), None)
        }
        0 => (literal(scope, 0), None),
        1 => {
            let Some(&src) = command.int_args.get(2) else {
                return false;
            };
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => return false,
            }
        }
        2 => {
            let Some(&src) = command.int_args.get(2) else {
                return false;
            };
            let src = match scope.get_string(src) {
                Some(_) => src,
                None => variable_named_by(scope, src),
            };
            // A variable that is not a string one reads as Game.exe's error
            // text, and the command still runs.
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => (STRING_SOURCE_ERROR.to_string(), None),
            }
        }
        _ => return false,
    };
    // `+=`, Save to File, Remove All, Replace and the cuts by a string read
    // the destination first; the result is appended to it.
    let reads_dest = matches!(
        operation,
        STRING_APPEND
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
            | STRING_REGEX_REPLACE
            | STRING_REGEX_EXTRACT_ALL
            | STRING_REGEX_EXTRACT_ONE
    );
    let current = if reads_dest {
        match scope.get_string(dest) {
            Some(text) => text,
            None => return false,
        }
    } else {
        String::new()
    };
    // The fourth number: a file's encoding.
    let encoding = command.int_args.get(3).copied().unwrap_or(0);
    let expanded =
        |scope: &Scope<'_>, text: &str| encode_markers(text, |name, arg| scope.value(name, arg));
    let value = match operation {
        STRING_SPECIAL => {
            let answer = if source.starts_with("<<") {
                match run_special(scope, sources, &source) {
                    Some(answer) => answer,
                    None => return false,
                }
            } else {
                format!("<<Error>> Missing \"<<\"\n{source}")
            };
            current + &expanded(scope, &answer)
        }
        STRING_LOAD_FILE => {
            if source.starts_with("<<") {
                // A name starting `<<` is a special command, as for `0x40200`.
                let Some(answer) = run_special(scope, sources, &source) else {
                    return false;
                };
                current + &expanded(scope, &answer)
            } else if source.is_empty() {
                // An empty name answers `<NoFile>` (Game.exe 3.730 and up
                // test the name before opening it, with no version gate in
                // the handler; before 3.730 it was a "path too long" error).
                STRING_NO_FILE.to_owned()
            } else {
                match sources.host.read_file(&source) {
                    Some(bytes) => {
                        // Windows line breaks come in as line feeds (see the doc).
                        let text = decode_file(&bytes, encoding).replace("\r\n", "\n");
                        current + &expanded(scope, &text)
                    }
                    // A file the host does not have answers `<NoFile>`, as an
                    // empty name does.
                    None => STRING_NO_FILE.to_owned(),
                }
            }
        }
        STRING_LIST_FOLDER => {
            let folder = source.trim_end_matches(['/', '\\']);
            let names = (!folder.is_empty())
                .then(|| sources.host.list_folder(folder))
                .flatten();
            names.map_or_else(|| STRING_FOLDER_ERROR.to_owned(), |names| names.join("\n"))
        }
        STRING_LOAD_DECRYPT => sources.host.read_file(&source).map_or_else(
            || STRING_NO_FILE.to_owned(),
            |bytes| decode_file(&bytes, encoding),
        ),
        STRING_SAVE_FILE => {
            if may_save_to(&source) {
                sources
                    .host
                    .write_file(&source, &encode_file(&current, encoding));
            }
            return true;
        }
        // The destination's text searched for the pattern; the answer, its
        // value codes expanded, replaces the destination.
        STRING_REGEX_EXTRACT_ALL => expanded(scope, &ecma_regex::extract(&current, &source)),
        // Only the first group of the first match.
        STRING_REGEX_EXTRACT_ONE => expanded(scope, &ecma_regex::extract_one(&current, &source)),
        STRING_REGEX_REPLACE => {
            // The replacement is taken as written, not value-expanded.
            let replacement = command.str_args.get(1).map_or("", |s| s.as_str());
            expanded(
                scope,
                &ecma_regex::replace_all(&current, &source, replacement),
            )
        }
        _ => {
            let replacement = literal(scope, 1);
            let (value, rest) = string_result(operation, current, source, &replacement);
            if let (Some(rest), Some(origin)) = (rest, origin) {
                scope.set_string(origin, &rest);
            }
            value
        }
    };
    store_string_result(scope, dest, &value);
    true
}
/// Command 122's store: `value` into the string `dest`
/// refers to, or `atoi(value)` into a number variable.
pub(super) fn store_string_result(scope: &mut Scope<'_>, dest: i32, value: &str) {
    if !scope.set_string(dest, value) {
        scope.set_int(dest, parse_leading_int(value));
    }
}
/// Command 122 with source 3, keyboard input, for `=` and `+=`: the destination (`0x10`: the one its value
/// names) gets what the operation makes of an empty source, its text
/// before (`+=`) or nothing (`=`); the input opens, and the event waits
/// until the host answers ([`TextInput`]), then the typed text is appended
/// (a cancel leaves it). The third number is the length (a variable's
/// value when it refers to one); flag `0x1000` lets the cancel key end the
/// input, `0x2000` shows the destination's text first. `None` (skipped)
/// for the other operations, which Game.exe would also run on the empty
/// source.
pub(super) fn open_text_input(
    command: &EventCommand,
    scope: &mut Scope<'_>,
) -> Option<(TextWait, TextInputRequest)> {
    let (&dest, &flags) = (command.int_args.first()?, command.int_args.get(1)?);
    let operation = flags & STRING_OPERATION;
    if !matches!(operation, STRING_ASSIGN | STRING_APPEND) {
        return None;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    let before = scope.get_string(dest);
    let stored = if operation == STRING_APPEND {
        before.clone()?
    } else {
        String::new()
    };
    let max_chars = command
        .int_args
        .get(2)
        .map_or(0, |&raw| operand(scope, raw));
    let request = TextInputRequest {
        max_chars,
        initial: (flags & STRING_INPUT_INITIAL_TEXT != 0).then(|| before.unwrap_or_default()),
        cancellable: flags & STRING_INPUT_CANCELLABLE != 0,
    };
    store_string_result(scope, dest, &stored);
    Some((TextWait { dest, stored }, request))
}
/// The variable a reference names: the value of variable `raw`, or `raw`
/// itself below the variable references.
pub(super) fn variable_named_by(scope: &Scope<'_>, raw: i32) -> i32 {
    if raw >= FIRST_REFERENCE {
        scope.get_int(raw)
    } else {
        raw
    }
}
/// Command 122's operation `operation` on the destination's text
/// `current` (empty unless the operation reads it) and the source text:
/// the destination's new text, and for the cuts what is left of the
/// source.
///
/// - `=` / `+=`: `current + source`;
/// - Copy / Cut First Line: the source up to its first `\n` without the
///   `\r` before it (a CRLF break), all of it without a `\n`; the cut leaves
///   what follows the `\n` (nothing without one);
/// - Cut First Character: its first character (UTF-8: 1 to 4
///   bytes by the lead byte), or a whole marker of the compiled text; the cut
///   leaves the rest;
/// - Cut Last Character: its last character; the cut leaves the rest;
/// - Remove All ([`remove_all`]);
/// - Replace: each occurrence of the source, searched from
///   the start and then from past the text put in, becomes `replacement`
///   (`str_args[1]`, value codes expanded);
/// - Cut Up To / Cut After: the text before / after
///   the first occurrence of the source, else `<<NotFound>>`;
/// - Remove Special Characters ([`crate::text_codes::strip_markers`]) of the source;
/// - Cut Source Up To: the source before the first occurrence of `replacement` (`str_args[1]`),
///   the source left holding what follows it; else `<<NotFound>>` and the source untouched.
///
/// An empty search text leaves Remove All and Replace as they are (Game.exe
/// would search forever); the cuts find it at the start, as `find` does.
pub(super) fn string_result(
    operation: i32,
    current: String,
    source: String,
    replacement: &str,
) -> (String, Option<String>) {
    match operation {
        STRING_COPY_FIRST_LINE | STRING_CUT_FIRST_LINE => {
            let (line, rest) = match source.find('\n') {
                Some(at) => {
                    let line = &source[..at];
                    let line = line.strip_suffix('\r').unwrap_or(line);
                    (line.to_owned(), source[at.saturating_add(1)..].to_owned())
                }
                None => (source, String::new()),
            };
            let rest = (operation == STRING_CUT_FIRST_LINE).then_some(rest);
            (line, rest)
        }
        STRING_CUT_FIRST_CHARACTER => {
            let at = first_character_end(&source);
            (source[..at].to_owned(), Some(source[at..].to_owned()))
        }
        STRING_CUT_LAST_CHARACTER => {
            let at = source
                .char_indices()
                .last()
                .map_or(source.len(), |(i, _)| i);
            (source[at..].to_owned(), Some(source[..at].to_owned()))
        }
        STRING_REMOVE_ALL => (remove_all(current, &source), None),
        STRING_REPLACE => (replace_all(current, &source, replacement), None),
        STRING_CUT_UP_TO => match current.find(&source) {
            Some(at) => (current[..at].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        STRING_CUT_AFTER => match current.find(&source) {
            Some(at) => (current[at.saturating_add(source.len())..].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        STRING_STRIP_MARKERS => (text_codes::strip_markers(&source), None),
        STRING_CUT_SOURCE_UP_TO => match source.find(replacement) {
            Some(at) => (
                source[..at].to_owned(),
                Some(source[at.saturating_add(replacement.len())..].to_owned()),
            ),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        _ => (current + &source, None),
    }
}
/// Where the first character of `text` ends: a character, or a whole marker of the compiled text
/// (`0x01`, its length less one, then that many bytes: `01 02 0f` is `\!`, an icon is
/// six bytes), which the compiled text of Command 122 and of system string 25 holds. A
/// marker cut short by the end of the text takes all that is left, and one that ends inside
/// a character takes it whole.
fn first_character_end(text: &str) -> usize {
    let mut chars = text.char_indices();
    let Some((_, first)) = chars.next() else {
        return 0;
    };
    if first == '\u{1}'
        && let Some((_, length)) = chars.next()
    {
        let total = usize::try_from(u32::from(length))
            .unwrap_or(0)
            .saturating_add(1);
        return (total..=text.len())
            .find(|&end| text.is_char_boundary(end))
            .unwrap_or(text.len());
    }
    first.len_utf8()
}
/// `text` with every `part` replaced by `with`, as Game.exe's "Replace"
/// does it: find from the start, replace, find again from just
/// past the text put in. An empty `part` leaves `text` as it is.
pub(super) fn replace_all(mut text: String, part: &str, with: &str) -> String {
    if part.is_empty() {
        return text;
    }
    let mut from = 0;
    while let Some(found) = text.get(from..).and_then(|tail| tail.find(part)) {
        let at = from.saturating_add(found);
        text.replace_range(at..at.saturating_add(part.len()), with);
        from = at.saturating_add(with.len());
    }
    text
}
/// `text` without `part`, as Game.exe's "Remove All" removes
/// it: search from the start, remove, search again, so an occurrence formed
/// by a removal goes too. An empty `part` leaves `text` as it is (Game.exe
/// would search forever).
pub(super) fn remove_all(mut text: String, part: &str) -> String {
    if part.is_empty() {
        return text;
    }
    while let Some(at) = text.find(part) {
        text.replace_range(at..at.saturating_add(part.len()), "");
    }
    text
}
/// Command 250: `[type, data, field, flags, value]`, with names in
/// `str_args[1..4]`. Decoded from the Sample Game's 3,000-odd database
/// operations against the databases that hold each named type:
///
/// - bits 8..12: the database ([`DbKind`]: 0 variable, 1 system, 2 user);
/// - bits 12..16: `1` reads the cell into reference `value` (applying the
///   [`assign`] operator to it), `0` writes `value` to the cell (applying the
///   operator to the cell);
/// - bits 4..8: the [`assign`] operator ("between 0 and the maximum
///   quantity" is `6` with 0, then `7` with the maximum);
/// - bits 0..4: `0` numbers, `1` the same through "Use Variable[X]" (a write's
///   `value` is first read as a variable number, `X`, and the cell takes what
///   variable `X` holds), or `2` writing the literal `str_args[0]` to a
///   string cell (`=` or `+=`);
/// - bits 16, 17, 18: type, data, field given by name (else by index; the
///   indices resolve as references).
///
/// Other forms are skipped (false).
pub(super) fn apply_database_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    compat: CompatProfile,
) -> bool {
    let args = &command.int_args;
    let (Some(&flags), Some(kind)) = (
        args.get(3),
        args.get(3)
            .and_then(|flags| DbKind::from_code((flags >> 8) & 0x0F)),
    ) else {
        return false;
    };
    if flags >> 19 != 0 {
        return false;
    }
    // Each address slot: the literal name when its flag is set, else a string
    // variable operand names it (index 0), else the operand is an index.
    let slot = |mask: i32, int_slot: usize, str_slot: usize| -> (Option<String>, i32) {
        if flags & mask != 0 {
            let literal = command
                .str_args
                .get(str_slot)
                .map(|s| s.as_str().to_owned());
            let index = args.get(int_slot).map_or(-1, |&raw| scope.get_int(raw));
            return (literal, index);
        }
        match args.get(int_slot) {
            Some(&raw) => match scope.get_string(raw) {
                Some(text) => (Some(text), 0),
                None => (None, scope.get_int(raw)),
            },
            None => (None, -1),
        }
    };
    let (type_name, type_index) = slot(1 << 16, 0, 1);
    // Command 255 expands value codes in a literal type name (`\cself[9]`).
    let type_name = if command.command_type == OPCODE_DB_QUERY
        && flags & (1 << 16) != 0
        && let Some(name) = type_name.as_deref()
        && name.contains('\\')
    {
        Some(expand_values(name, |name, arg| scope.value(name, arg)))
    } else {
        type_name
    };
    let (data_name, data_index) = slot(1 << 17, 1, 2);
    let (field_name, field_index) = slot(1 << 18, 2, 3);
    let address = DbAddress {
        type_name: type_name.as_deref(),
        type_index,
        data_name: data_name.as_deref(),
        data_index,
        field_name: field_name.as_deref(),
        field_index,
    };
    let op = (flags >> 4) & 0x0F;
    let mode = (flags >> 12) & 0x0F;
    // Kind 3 with a type no database has: the types the game makes up.
    if (flags >> 8) & 0x0F == DYNAMIC_KIND
        && let Some(name) = address.type_name
        && !scope.dbs.variable_has_type(name)
    {
        return apply_dynamic_operation(command, scope, name, &address, (op, mode, flags & 0x0F));
    }
    if mode == 0 && [args.get(1), args.get(2)].contains(&Some(&DB_RESET)) {
        return reset_database(&address, kind, scope.dbs);
    }
    match (mode, flags & 0x0F) {
        // Read the cell into `value`; with the low nibble 1 ("Use Variable[X]")
        // `value` is the variable whose value names the one that takes the read.
        (1, low) => {
            return read_database_cell(command, scope, kind, &address, (op, low), compat);
        }
        // Write `value` (a number, or a string reference) to the cell; with the low nibble 1
        // ("Use Variable[X]") `value` names the variable whose value names the one written.
        (0, low @ (0 | 1)) => {
            let Some(&raw) = args.get(4) else {
                return false;
            };
            let raw = if low == 1 { scope.get_int(raw) } else { raw };
            let cell = match scope.dbs.get(kind, &address) {
                Some(DbCell::Int(cell)) => assign(op, cell, scope.get_int(raw)).map(DbCell::Int),
                Some(DbCell::Str(cell)) => scope.get_string(raw).and_then(|text| {
                    let text = expand_values(&text, |name, arg| scope.value(name, arg));
                    string_op(op, cell, &text)
                }),
                None => None,
            };
            if let Some(cell) = cell {
                scope.dbs.set(kind, &address, cell);
            }
        }
        // Write the literal string.
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            let text = expand_values(text, |name, arg| scope.value(name, arg));
            if let Some(DbCell::Str(cell)) = scope.dbs.get(kind, &address)
                && let Some(cell) = string_op(op, cell, &text)
            {
                scope.dbs.set(kind, &address, cell);
            }
        }
        _ => return false,
    }
    true
}
/// The read of command 250 (`mode` 1): the cell into reference `value`.
/// False when the command has no `value`.
fn read_database_cell(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    kind: DbKind,
    address: &DbAddress<'_>,
    (op, low): (i32, i32),
    compat: CompatProfile,
) -> bool {
    let args = &command.int_args;
    let Some(&dest) = args.get(4) else {
        return false;
    };
    let dest = if low == 1 {
        let reference = scope.get_int(dest);
        if reference < FIRST_REFERENCE {
            reference.saturating_add(NORMAL_VARIABLE_BASE)
        } else {
            reference
        }
    } else {
        dest
    };
    if let Some(mut read) = scope.dbs.name_read(kind, address) {
        // Ver 3.40+: a by-name `-3` read that finds nothing gives -1 to a number.
        let by_name = match (
            address.data_index == DB_FIELD_NAME_DATA && address.data_name.is_none(),
            address.field_index == DB_FIELD_NAME_DATA && address.field_name.is_none(),
        ) {
            (true, true) => address.type_name.is_some(),
            (false, true) => address.data_name.is_some(),
            (true, false) => address.field_name.is_some(),
            (false, false) => false,
        };
        if matches!(read, NameRead::Missing) && compat.missing_name_reads_minus_one && by_name {
            read = NameRead::Index(-1);
        }
        if store_name_read(scope, dest, op, read) {
            return true;
        }
    }
    match scope.dbs.get(kind, address) {
        Some(DbCell::Int(cell)) => {
            if let Some(result) = assign(op, scope.get_int(dest), cell) {
                scope.set_int(dest, result);
            }
        }
        Some(DbCell::Str(cell)) => match op {
            0 => {
                // A number takes the index of the field whose name a
                // read of data `-3` gives (Game.exe, command 250).
                let field = (address.data_index == DB_FIELD_NAME_DATA
                    && address.data_name.is_none()
                    && address.field_name.is_none())
                .then_some(address.field_index)
                .filter(|field| *field >= 0);
                if !scope.set_string(dest, &cell)
                    && let Some(field) = field
                {
                    scope.set_int(dest, field);
                }
            }
            1 => {
                let mut current = scope.get_string(dest).unwrap_or_default();
                current.push_str(&cell);
                scope.set_string(dest, &current);
            }
            _ => {}
        },
        _ => {}
    }
    true
}
/// Command 250's read of a `-3` name ([`Databases::name_read`]) into
/// `dest`: an index goes to a number variable through the [`assign`] operator
/// `op` (a string variable takes none); a name goes to a string variable
/// through `=` (`0`) or `+=` (`1`). False when a name is read into a number
/// variable, which the caller then serves from the cell as it always did.
fn store_name_read(scope: &mut Scope<'_>, dest: i32, op: i32, read: NameRead) -> bool {
    let current = scope.get_string(dest);
    match read {
        NameRead::Missing => {}
        NameRead::Index(index) => {
            if current.is_none()
                && let Some(result) = assign(op, scope.get_int(dest), index)
            {
                scope.set_int(dest, result);
            }
        }
        NameRead::Name(name) => {
            let Some(current) = current else {
                return false;
            };
            match op {
                0 => scope.set_string(dest, &name),
                1 => scope.set_string(dest, &(current + &name)),
                _ => false,
            };
        }
    }
    true
}
/// The database kind code (flags bits 8..12) of the types a game makes up
/// ([`crate::database::DynamicTypes`]) when no database has the named type.
const DYNAMIC_KIND: i32 = 3;
/// Command 250 or 255 on a type of [`crate::database::DynamicTypes`]:
/// the tuple is the operator (bits 4..8), the mode (bit 12, `1` reads) and the
/// low nibble (`1` writes through "Use Variable[X]", `2` writes the literal `str_args[0]`). A write makes the cell,
/// an operator reading a missing cell as 0 (or empty); a read of a cell
/// never written gives a number 0 (a string destination is left); data `-2` drops the type and field
/// `-2` empties the row.
fn apply_dynamic_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    name: &str,
    address: &DbAddress<'_>,
    (op, mode, low): (i32, i32, i32),
) -> bool {
    let (row, field) = (address.data_index, address.field_index);
    if mode == 0 && row == DB_RESET {
        scope.dbs.dynamic.reset_type(name);
        return true;
    }
    if mode == 0 && field == DB_RESET {
        scope.dbs.dynamic.reset_row(name, row);
        return true;
    }
    let current = scope.dbs.dynamic.get(name, row, field);
    match (mode, low) {
        (1, _) => {
            let Some(&dest) = command.int_args.get(4) else {
                return false;
            };
            match current {
                Some(DbCell::Int(cell)) => {
                    if let Some(result) = assign(op, scope.get_int(dest), cell) {
                        scope.set_int(dest, result);
                    }
                }
                Some(DbCell::Str(cell)) => {
                    let text = match op {
                        1 => scope.get_string(dest).unwrap_or_default() + &cell,
                        _ => cell,
                    };
                    scope.set_string(dest, &text);
                }
                // A missing cell reads as 0 into a number.
                None if scope.get_string(dest).is_none() => {
                    if let Some(result) = assign(op, scope.get_int(dest), 0) {
                        scope.set_int(dest, result);
                    }
                }
                None => {}
            }
        }
        (0, low @ (0 | 1)) => {
            let Some(&raw) = command.int_args.get(4) else {
                return false;
            };
            let raw = if low == 1 { scope.get_int(raw) } else { raw };
            let cell = match scope.get_string(raw) {
                Some(text) => {
                    let text = expand_values(&text, |name, arg| scope.value(name, arg));
                    let old = match current {
                        Some(DbCell::Str(old)) => old,
                        _ => String::new(),
                    };
                    string_op(op, old, &text)
                }
                None => {
                    let old = match current {
                        Some(DbCell::Int(old)) => old,
                        _ => 0,
                    };
                    assign(op, old, scope.get_int(raw)).map(DbCell::Int)
                }
            };
            if let Some(cell) = cell {
                scope.dbs.dynamic.set(name, row, field, cell);
            }
        }
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            let text = expand_values(text, |name, arg| scope.value(name, arg));
            let old = match current {
                Some(DbCell::Str(old)) => old,
                _ => String::new(),
            };
            if let Some(cell) = string_op(op, old, &text) {
                scope.dbs.dynamic.set(name, row, field, cell);
            }
        }
        _ => return false,
    }
    true
}
/// What command 124 reads from besides variables.
pub(super) struct InfoSources<'a> {
    pub(super) map: &'a MapInfo,
    /// The map event whose scope the command runs in (Game.exe's
    /// interpreter; `None` for a common event a trigger started).
    pub(super) this_event: Option<u32>,
    /// The common event the command is in.
    pub(super) common_event: Option<u32>,
    pub(super) playing_bgm: Option<i32>,
    /// The background sounds playing, by channel (fields 2 and 6 read
    /// channel 0).
    pub(super) playing_bgs: &'a BTreeMap<i32, SavedBgs>,
    pub(super) pictures: &'a Pictures,
    pub(super) metrics: Option<&'a dyn PictureMetrics>,
    /// The camera, tile size and zoom the screen conversions read.
    pub(super) screen: ScreenSpace,
    /// The pointer as the frame's input holds it.
    pub(super) mouse: MouseState,
    /// The pointer as the frame before held it, for the click that began
    /// this frame ([`mouse_button_state`]).
    pub(super) mouse_before: MouseState,
}
/// Command 124 header bits other than the source (bits 12..16) and the
/// assignment (bits 8..12).
mod info_flags {
    /// Limit the result to ±999,999.
    pub const CLAMP: i32 = 0x01;
    /// Store into the variable whose reference `dest` holds.
    pub const DEST_INDIRECT: i32 = 0x10;
    /// Coordinates are in half tiles.
    pub const HALF_UNIT: i32 = 0x20;
    /// What the map coordinate source reads, bits 16..24: Game.exe's handler
    /// reads `(header >> 16) & 0xFF`, valid 0..=30 and 150..=162
    pub const SUB_MODE_MASK: i32 = 0x00FF_0000;
    /// Set by games' reads of the map ID and size (`0x3040`) and of
    /// characters (`124 [1600012, 12352, 26]`); Game.exe's handler has no
    /// check on the header's other bits and sources 1..3 never read it, so
    /// it is accepted everywhere.
    pub const UNTRACED_BIT_40: i32 = 0x40;
    /// Every bit Game.exe reads.
    pub const KNOWN: i32 = 0x00FF_FF31 | UNTRACED_BIT_40;
}
/// An indirect 124 destination below the references names `V[n]`.
pub(super) const NORMAL_VARIABLE_BASE: i32 = 2_000_000;
/// Command 124, `[dest, header, ..]`, confirmed in Game.exe. Bits 12..16 of the header pick what is read ([`info_value`]);
/// bits 8..12 apply it to `dest` with [`assign_variable`] (Game.exe's table
/// has the same nine operators as 121's, saturating, dividing by
/// 1 for 0); `0x01` limits the result to ±999,999; `0x10` makes `dest` hold
/// the reference to write (a value below 1,000,000 is `V[n]`). CE 63 halves
/// a picture's size with `/=` (header `0x4400`).
///
/// Sources other than 1..4 write nothing. Skipped (false):
/// other header bits, and what [`info_value`] does not answer.
pub(super) fn apply_info_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &InfoSources<'_>,
) -> bool {
    let Some((&[dest, header], rest)) = command.int_args.split_first_chunk::<2>() else {
        return false;
    };
    let source = (header >> 12) & 0x0F;
    if header & !info_flags::KNOWN != 0 {
        return false;
    }
    // Sources 0 and 5..15 leave the handler without a write.
    if !(1..=4).contains(&source) {
        return true;
    }
    let Some(value) = info_value(header, rest, scope, sources) else {
        return false;
    };
    let target = if header & info_flags::DEST_INDIRECT != 0 {
        let reference = scope.get_int(dest);
        if reference < FIRST_REFERENCE {
            reference.saturating_add(NORMAL_VARIABLE_BASE)
        } else {
            reference
        }
    } else {
        dest
    };
    let Some(mut result) = assign_variable((header >> 8) & 0x0F, scope.get_int(target), value)
    else {
        return false;
    };
    if header & info_flags::CLAMP != 0 {
        result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
    }
    scope.set_int(target, result);
    true
}
/// The value command 124 reads for the source in `header` (bits 12..16,
/// Game.exe table) from arguments `args` (those after the
/// header; the field is read as is):
///
/// - `1` character `[char, field]`: `char` is read as a
///   reference twice (by the handler, then by the lookup), see
///   [`MapInfo::character`]; no such character reads -1, else
///   [`MapInfo::character_field`];
/// - `3` system information `[field]` (table): `0`
///   "Current Map ID", `1` "Playing BGM Number (Only BGM
///   Selected from `SysDB`)" (the list row playing or -1), `14`
///   "This Map Event ID (In Common, Caller's ID)" (the interpreter's, -1 outside a map event's scope), `15` / `16` the map's width
///   / height, `17` "This Common Event ID" (-1 outside a common
///   event); fields above 35 (and below 0) read 0;
/// - `2` map coordinates `[x, y]`, both read as references, halved when
///   the header has [`info_flags::HALF_UNIT`]; the
///   sub-mode in bits 16..24 (table): `0` the terrain tag, `1`
///   the ID of the map event on the tile (-1 for none), `2` the passability
///   of the tiles alone and `3` of the tiles and the solid map events
///   (0 open, 1 blocked), `4` the ID of the top chip (the highest layer's
///   that is not 0), `5..=7` the chip ID of layer 0..2, `8..=10` the tag of
///   layer 0..2. The screen
///   conversions of [`SubMode`] (`0x16` / `0x17` tile to screen, `0x98..=0x9b`,
///   `0xa1`, `0xa2` screen point to tile, half tile and world pixel) read
///   the camera and zoom ([`ScreenSpace`]). A tile ID off the map or its
///   layers, and the other sub-modes, read nothing;
/// - `4` picture `[id, field]`, the ID read as a reference: [`Pictures::info`].
///
/// `None` for the fields that need state the core does not keep (BGS, sound positions and
/// lengths, the mouse, the main event's ID and line, memory).
pub(super) fn info_value(
    header: i32,
    args: &[i32],
    scope: &Scope<'_>,
    sources: &InfoSources<'_>,
) -> Option<i32> {
    let map = sources.map;
    match ((header >> 12) & 0x0F, args) {
        (1, &[character, field, ..]) => {
            let id = scope.get_int(scope.get_int(character));
            match map.character(id, sources.this_event) {
                CharacterLookup::Found(found) => map.character_field(found, field),
                CharacterLookup::Missing => Some(-1),
                // The followers are not kept on the map: they read as absent.
                CharacterLookup::Follower => Some(-1),
            }
        }
        (3, &[field, ..]) => system_info(field, scope, sources),
        (2, &[raw_x, raw_y, ..]) => {
            let (mut x, mut y) = (scope.get_int(raw_x), scope.get_int(raw_y));
            let sub_mode = (header & info_flags::SUB_MODE_MASK) >> 16;
            // The screen conversions (spec section 6): the
            // half-tile flag only changes the units of the tile-to-screen
            // pair, and the screen-point reads ignore it.
            if let Some(mode) = SubMode::from_code(sub_mode) {
                return match mode {
                    SubMode::TileToScreenX | SubMode::TileToScreenY => {
                        let half = header & info_flags::HALF_UNIT != 0;
                        let (sx, sy) = sources.screen.tile_to_screen(half, x, y);
                        Some(if mode == SubMode::TileToScreenX {
                            sx
                        } else {
                            sy
                        })
                    }
                    _ => sources.screen.read_screen_point(mode, x, y),
                };
            }
            if header & info_flags::HALF_UNIT != 0 {
                (x, y) = (x.div_euclid(2), y.div_euclid(2));
            }
            match sub_mode {
                0 => Some(map.terrain_tag(x, y)),
                1 => Some(
                    map.event_at(x, y)
                        .map_or(-1, |id| i32::try_from(id).unwrap_or(-1)),
                ),
                2 => Some(i32::from(!map.is_raw_tile_passable(x, y))),
                3 => Some(i32::from(!map.is_tile_passable(x, y))),
                // A tile off the map reads 0 like the terrain tag: Game.exe's
                // range check of the coordinates logs and does not stop the
                // command (provisional: what it then writes is not confirmed).
                4 => Some(map.top_tile_id(x, y).unwrap_or(0)),
                layer @ 5..=7 => {
                    let layer = usize::try_from(layer.saturating_sub(5)).ok()?;
                    (layer < map.grid.layers).then(|| map.tile_id(x, y, layer).unwrap_or(0))
                }
                layer @ 8..=10 => {
                    let layer = usize::try_from(layer.saturating_sub(8)).ok()?;
                    (layer < map.grid.layers).then(|| map.tile_tag_layer(x, y, layer).unwrap_or(0))
                }
                _ => None,
            }
        }
        (4, &[id, field, ..]) => sources.pictures.info(
            scope.get_int(id),
            field,
            sources.metrics,
            (scope.get_int(MOUSE_X_REF), scope.get_int(MOUSE_Y_REF)),
        ),
        _ => None,
    }
}
/// Command 124 source 3, the system fields (see [`info_value`]).
fn system_info(field: i32, scope: &Scope<'_>, sources: &InfoSources<'_>) -> Option<i32> {
    let map = sources.map;
    let or_none = |id: Option<u32>| id.map_or(Some(-1), |id| i32::try_from(id).ok());
    match field {
        system_field::MAP_ID => i32::try_from(map.map_id).ok(),
        system_field::PLAYING_BGM => Some(sources.playing_bgm.unwrap_or(-1)),
        // The row of channel 0's list sound if it still names a row.
        system_field::PLAYING_BGS => Some(
            sources
                .playing_bgs
                .get(&0)
                .and_then(|bgs| bgs.number)
                .filter(|&row| list_entry(scope.databases(), BGS_LIST_TYPE, row).is_some())
                .unwrap_or(-1),
        ),
        // No playback position is known (Game.exe leaves 0 when nothing
        // plays).
        system_field::BGM_POSITION | system_field::BGS_POSITION => Some(0),
        // The track's real length is not known to the core: any sound
        // playing, by list row or by file name, reads a positive
        // placeholder, a stopped channel -1 (games test `>= 1`).
        system_field::BGM_LENGTH => {
            let playing = sources.playing_bgm.is_some()
                || !scope
                    .vars
                    .system_string(SYSTEM_STRING_PLAYING_BGM)
                    .is_empty();
            Some(if playing { PLAYING_LENGTH_MS } else { -1 })
        }
        system_field::BGS_LENGTH => Some(if sources.playing_bgs.contains_key(&0) {
            PLAYING_LENGTH_MS
        } else {
            -1
        }),
        system_field::MAP_ZOOM_PERCENT => Some(sources.screen.zoom_percent),
        system_field::MAP_ZOOM_X => Some(sources.screen.zoom_center.0),
        system_field::MAP_ZOOM_Y => Some(sources.screen.zoom_center.1),
        system_field::THIS_EVENT => or_none(sources.this_event),
        system_field::MAP_WIDTH => Some(map.size.0),
        system_field::MAP_HEIGHT => Some(map.size.1),
        system_field::THIS_COMMON_EVENT => or_none(sources.common_event),
        system_field::MOUSE_LEFT => Some(mouse_button_state(
            sources.mouse.left,
            sources.mouse_before.left,
        )),
        system_field::MOUSE_RIGHT => Some(mouse_button_state(
            sources.mouse.right,
            sources.mouse_before.right,
        )),
        system_field::MOUSE_MIDDLE => Some(mouse_button_state(
            sources.mouse.middle,
            sources.mouse_before.middle,
        )),
        system_field::MOUSE_WHEEL => Some(sources.mouse.wheel),
        system_field::MOUSE_DX => Some(sources.mouse.dx),
        system_field::MOUSE_DY => Some(sources.mouse.dy),
        system_field::MOUSE_EVENT => Some(event_under_mouse(sources)),
        system_field::MOUSE_X => Some(mouse_in_screen(
            sources.mouse.x,
            scope.get_int(SCREEN_WIDTH_REF),
        )),
        system_field::MOUSE_Y => Some(mouse_in_screen(
            sources.mouse.y,
            scope.get_int(SCREEN_HEIGHT_REF),
        )),
        system_field::MOUSE_INSIDE => Some(i32::from(sources.mouse.inside)),
        // The other cases of the table (0..=35) and the
        // fields past it read 0.
        _ => Some(0),
    }
}
/// The variable holding the screen width.
const SCREEN_WIDTH_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_SCREEN_WIDTH.cast_signed();
/// The variable holding the screen height.
const SCREEN_HEIGHT_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_SCREEN_HEIGHT.cast_signed();
/// The variable holding the mouse's X position.
const MOUSE_X_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_X.cast_signed();
/// The variable holding the mouse's Y position.
const MOUSE_Y_REF: i32 = SYSTEM_VARIABLE_REF + SYSTEM_MOUSE_Y.cast_signed();
/// A mouse button as command 124 reads it (Game.exe's system information
/// fields 7..=9): 2 on the frame the button goes down, 1 while it stays down
/// and 0 up. Game.exe checks the press of this frame first, then the held
/// state, so a game that tells a click from a hold tests for 2.
pub(super) fn mouse_button_state(now: bool, before: bool) -> i32 {
    match (now, before) {
        (true, false) => 2,
        (true, true) => 1,
        (false, _) => 0,
    }
}
/// Whether command 124 `command` reads the pointer (system information
/// fields 7..=13, 20, 21 and 29): the game then handles the mouse itself.
pub(super) fn reads_mouse_info(command: &EventCommand) -> bool {
    use system_field as f;
    let source = command.int_args.get(1).map(|header| (header >> 12) & 0x0F);
    let field = command.int_args.get(2).copied();
    source == Some(3)
        && field.is_some_and(|field| {
            (f::MOUSE_LEFT..=f::MOUSE_EVENT).contains(&field)
                || [f::MOUSE_X, f::MOUSE_Y, f::MOUSE_INSIDE].contains(&field)
        })
}
/// The ID of the map event on the tile under the pointer, 0 for the hero when no
/// event stands there, -1 for no one (the pointer off the map included).
///
/// Provisional: the event is looked for before the hero, on the tile the
/// screen point lands on ([`ScreenSpace`], so the camera and zoom count).
pub(super) fn event_under_mouse(sources: &InfoSources<'_>) -> i32 {
    let (x, y) = (sources.mouse.x, sources.mouse.y);
    let tile = |mode| sources.screen.read_screen_point(mode, x, y);
    let (Some(tile_x), Some(tile_y)) = (tile(SubMode::TileX), tile(SubMode::TileY)) else {
        return -1;
    };
    if let Some(id) = sources.map.event_at(tile_x, tile_y) {
        return i32::try_from(id).unwrap_or(-1);
    }
    let hero = sources.map.hero.position;
    if (hero.x.div_euclid(2), hero.y.div_euclid(2)) == (tile_x, tile_y) {
        0
    } else {
        -1
    }
}
/// `position` held to `0..size` pixels (`size` unknown, 0 or less: as it is).
pub(super) fn mouse_in_screen(position: i32, size: i32) -> i32 {
    if size > 0 {
        position.clamp(0, size.saturating_sub(1))
    } else {
        position
    }
}
/// Command 124 system information fields, in the editor's order ("Current
/// Map ID; Playing BGM Number; Playing BGS Number; BGM Playback Position;
/// BGS Playback Position; Current BGM Length; Current BGS Length; Mouse
/// Left / Right / Middle Click; Mouse Wheel / X / Y Delta; Event ID at Mouse
/// Position; This Map Event ID; Map Width; Map Height; This Common Event
/// ID; Active Event ID; Active Event Line; ...").
mod system_field {
    pub const MAP_ID: i32 = 0;
    pub const PLAYING_BGM: i32 = 1;
    pub const PLAYING_BGS: i32 = 2;
    pub const BGM_POSITION: i32 = 3;
    pub const BGS_POSITION: i32 = 4;
    pub const BGM_LENGTH: i32 = 5;
    pub const BGS_LENGTH: i32 = 6;
    /// The buttons held (1) or not (0).
    pub const MOUSE_LEFT: i32 = 7;
    pub const MOUSE_RIGHT: i32 = 8;
    pub const MOUSE_MIDDLE: i32 = 9;
    /// The wheel notches this frame, positive up.
    pub const MOUSE_WHEEL: i32 = 10;
    /// How far the pointer moved this frame.
    pub const MOUSE_DX: i32 = 11;
    pub const MOUSE_DY: i32 = 12;
    /// The ID of the map event under the pointer.
    pub const MOUSE_EVENT: i32 = 13;
    pub const THIS_EVENT: i32 = 14;
    pub const MAP_WIDTH: i32 = 15;
    pub const MAP_HEIGHT: i32 = 16;
    pub const THIS_COMMON_EVENT: i32 = 17;
    /// The pointer's position in the game's pixels.
    pub const MOUSE_X: i32 = 20;
    pub const MOUSE_Y: i32 = 21;
    /// 1 while the pointer is over the game's window.
    pub const MOUSE_INSIDE: i32 = 29;
    /// The map zoom's percent and center.
    pub const MAP_ZOOM_PERCENT: i32 = 31;
    pub const MAP_ZOOM_X: i32 = 32;
    pub const MAP_ZOOM_Y: i32 = 33;
}
/// What fields 5 and 6 read for a sound that is playing: the engine does not
/// know the track's length, and games only test it against 1.
const PLAYING_LENGTH_MS: i32 = 1000;
/// Command 130's arguments: target, x, y, map ID, flags. Checked on the
/// Sample Game's hero transfers, each of which lands next to the destination
/// map's way back (for example `[-1, 12, 24, 2, 16]` into `SampleMapB`, whose
/// "Transfer to A" sits at (11, 26)). `int_args[5]`, when present, is the
/// facing (resolved, kept when it is not 1..=9 or is 5).
///
/// Game.exe's handler:
/// - target `-1` is the hero; `-10001` the hero, to the row `int_args[1]`
///   (resolved) of `SysDataBase` type 7, whose fields 0, 1 and 2 are the
///   map ID, x and y, each resolved as a reference, the coordinates in
///   tiles; `-2` the running map event; any other
///   value is resolved: `-2` then is the hero on the current map, at
///   or below `-1000` no one (the command does nothing), and from 0 up a
///   map event ID (a request for the runner; the map argument is ignored);
/// - x, y and the map ID are resolved; a map ID of `-1` is the current map;
/// - x and y are doubled into half tiles unless flags bit 0 says they are
///   half tiles already (`2 - (flags & 1)`).
///
/// `None` for a missing argument, map or position-list cell, which skips
/// the command.
pub(super) fn transfer_signal(
    command: &EventCommand,
    scope: &Scope<'_>,
    databases: &Databases,
    current_map: u32,
) -> Option<Transfer> {
    let [raw_target, raw_x, raw_y, raw_map, ..] = command.int_args[..] else {
        return None;
    };
    let flags = command.int_args.get(4).copied().unwrap_or(0);
    let direction = command
        .int_args
        .get(5)
        .and_then(|&raw| u8::try_from(scope.get_int(raw)).ok())
        .filter(|&d| (1..=9).contains(&d) && d != 5);
    let half = |raw: i32, unit: i32| scope.get_int(raw).wrapping_mul(unit);
    let unit = if flags & TRANSFER_HALF_TILES != 0 {
        1
    } else {
        2
    };
    let map = |raw: i32| match scope.get_int(raw) {
        TRANSFER_CURRENT_MAP => Some(current_map),
        id => u32::try_from(id).ok(),
    };
    // A map event moves on the map shown: the map argument is ignored.
    let event_move = |event_id: u32| {
        Some(Transfer::Event(EventTransferRequest {
            event_id,
            x: half(raw_x, unit),
            y: half(raw_y, unit),
        }))
    };
    let (target, map_id, x, y) = match raw_target {
        TRANSFER_TARGET_POSITION_LIST => {
            let row = scope.get_int(raw_x);
            let field = |field_index| {
                let address = DbAddress {
                    type_name: None,
                    type_index: POSITION_LIST_TYPE,
                    data_name: None,
                    data_index: row,
                    field_name: None,
                    field_index,
                };
                match databases.get(DbKind::System, &address)? {
                    DbCell::Int(value) => Some(scope.get_int(value)),
                    DbCell::Str(_) => None,
                }
            };
            let map_id = u32::try_from(field(0)?).ok()?;
            let (x, y) = (field(1)?.wrapping_mul(2), field(2)?.wrapping_mul(2));
            (TRANSFER_TARGET_HERO, map_id, x, y)
        }
        TRANSFER_TARGET_HERO => (
            TRANSFER_TARGET_HERO,
            map(raw_map)?,
            half(raw_x, unit),
            half(raw_y, unit),
        ),
        TRANSFER_TARGET_THIS_EVENT => {
            return match scope.event.event_id {
                NO_MAP_EVENT => Some(Transfer::Nobody),
                running => event_move(running),
            };
        }
        _ => match scope.get_int(raw_target) {
            TRANSFER_RESOLVED_HERO => (
                TRANSFER_TARGET_HERO,
                current_map,
                half(raw_x, unit),
                half(raw_y, unit),
            ),
            target if target <= TRANSFER_NO_TARGET => return Some(Transfer::Nobody),
            target => {
                return match u32::try_from(target) {
                    Ok(event_id) => event_move(event_id),
                    Err(_) => Some(Transfer::Nobody),
                };
            }
        },
    };
    Some(Transfer::Move(InterpreterSignal::MapTransfer {
        target,
        map_id,
        x,
        y,
        flags,
        direction,
    }))
}
