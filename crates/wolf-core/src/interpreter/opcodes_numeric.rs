//! Variable commands (121): the assignment and arithmetic of numbers and reals, the
//! operand flags and the shared number helpers (saturation, truncation, angles).

use super::*;
use crate::camera_axes::{CameraAxes, NO_AXES, difference, sum};

/// The angle of the point `(x, y)` in tenths of a degree, `0..3600`, 0 for
/// the origin: `(3600 - t) % 3600` for `t = atan2(y, x) / -π * 1800`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`truncate` saturates to the 2,000,000,000 bound, so `3600 - t` fits an i32"
)]
pub(super) fn angle_of(x: i32, y: i32) -> i32 {
    (3600 - truncate(f64::from(y).atan2(f64::from(x)) / -ANGLE_PI * 1800.0)).rem_euclid(3600)
}
/// [`angle_of`] as command 121's real-number angle computes it from Ver 3.73
/// ([`CompatProfile::real_angle_adds_full_turn`]): `trunc(t + 3600) % 3600` for
/// `t = atan2(y, x) / π * 1800`, in `0..3600`. Truncating after the full turn is added drops a
/// negative angle one tenth lower than [`angle_of`] does: `(300, -1)` is 3598, not 3599.
pub(super) fn angle_of_full_turn(x: i32, y: i32) -> i32 {
    truncate(f64::from(y).atan2(f64::from(x)) / ANGLE_PI * 1800.0 + 3600.0).rem_euclid(3600)
}
/// The angle functions of assignment codes 9..12 (as in Game.exe), on the destination `current` and
/// the operand `value`; `None` for other codes. Angles are in tenths of a degree, and every result
/// is truncated toward 0 (as Game.exe truncates), so `sin 300` is 499 for the 0.49999999998 the
/// game's π gives:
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
/// The last combine operator of command 121's table (shift); Ver 3.50 added 7..=9.
const LAST_COMBINE_OPERATOR: i32 = 9;
/// The last combine operator before Ver 3.50 (random).
const LAST_COMBINE_OPERATOR_BEFORE_350: i32 = 6;
/// Command 121's assignment code 9: the angle of the point `(a, b)`.
const ASSIGN_ANGLE: i32 = 9;
/// Command 121's combine code 3 (`/`): a zero divisor becomes 1 in place.
const COMBINE_DIVIDE: i32 = 3;
/// Command 121's combine code 4 (`%`): a zero divisor becomes 1 in place.
const COMBINE_REMAINDER: i32 = 4;
/// Command 121's assignment code 12: the square root (Ver 3.50).
const ASSIGN_SQRT: i32 = 12;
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
/// How close to the next whole number (away from 0) a real-number result counts as it.
const REAL_SNAP: f64 = 0.999_999_999;
/// The real-number result `x` as a variable holds it: truncated toward 0 and saturated,
/// except that games from 3.69 take a result within a billionth of the next whole number as
/// that number, so that `100000 *= 115/100` gives 115000 and not 114999. Builds 3.694 to
/// 3.739 take the whole part through 32 bits first, so a result beyond them changes sign.
fn real_to_int(x: f64, compat: CompatProfile) -> i32 {
    if !compat.real_results_snap || x.is_nan() {
        return truncate(x);
    }
    #[allow(
        clippy::as_conversions,
        reason = "an i64 bound of two thousand million is exact in f64"
    )]
    let limit = VARIABLE_LIMIT as f64;
    let x = if compat.real_results_flip {
        x
    } else {
        x.clamp(-limit, limit)
    };
    // The 32-bit conversion answers the lowest value for anything it cannot hold.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "the range is checked first"
    )]
    let whole = if x < 2_147_483_648.0 && x > -2_147_483_649.0 {
        x as i32
    } else {
        i32::MIN
    };
    let fraction = x - f64::from(whole);
    let whole = if x >= 0.0 && fraction > REAL_SNAP {
        whole.wrapping_add(1)
    } else if x < 0.0 && fraction < -REAL_SNAP {
        whole.wrapping_sub(1)
    } else {
        whole
    };
    saturate(i64::from(whole))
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
        // The operators end at 9: a larger one (the editor writes 15 for "no second operation")
        // bypasses it; Game.exe then reads an uninitialized slot in integers, and `a` stands in for
        // it.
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
/// [`assign_variable`] in real numbers (as Game.exe assigns real numbers), the value `value` a
/// double, every result truncated toward 0 and saturated ([`real_to_int`] takes one next to a
/// whole number as that number):
///
/// - `0..=4` `= += -= *= /=` in doubles (a `*=` by a factor that saturates multiplies by 1, a
///   `/=` by 0 divides by 1);
/// - `5` the integer remainder `current % trunc(value)` (a divisor of 0 acts as 1);
/// - `6` / `7` at least / at most, compared in doubles: `trunc(value)` when it wins, else
///   `current`;
/// - `8` the absolute value: `trunc(value)`, negated for a negative `value`;
/// - `10` / `11` the sine / cosine of the angle `value` (not truncated first), times 1,000;
/// - `12` the square root of `value` times 1,000, 0 below 0.
///
/// `None` for the other codes. The angle (9) reads the raw operands instead of `value`
/// ([`apply_variable_operation`]).
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`wrapping_rem` panics only on a zero divisor, which `nonzero` rules out"
)]
pub(super) fn assign_real(op: i32, current: i32, value: f64, compat: CompatProfile) -> Option<i32> {
    let current_real = f64::from(current);
    let radians = value * ANGLE_PI / 1800.0;
    let held = |x| real_to_int(x, compat);
    Some(match op {
        0 => held(value),
        1 => held(current_real + value),
        2 => held(current_real - value),
        3 => {
            let factor = if i64::from(truncate(value)).abs() == VARIABLE_LIMIT {
                1.0
            } else {
                value
            };
            held(current_real * factor)
        }
        4 => held(current_real / if value == 0.0 { 1.0 } else { value }),
        // The remainder keeps the dividend's sign; a divisor of 0 acts as 1.
        5 => current.wrapping_rem(nonzero(truncate(value))),
        6 if value > current_real => held(value),
        7 if current_real > value => held(value),
        6 | 7 => current,
        8 if value < 0.0 => held(-value),
        8 => held(value),
        10 => held(radians.sin() * 1000.0),
        11 => held(radians.cos() * 1000.0),
        12 if value < 0.0 => 0,
        12 => held(value.sqrt() * 1000.0),
        _ => return None,
    })
}
/// The integer value of operand `raw`: a number, a variable, or a string variable read as a decimal
/// number (read as C's `atoi` reads it, as in Game.exe).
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

/// The camera axes of the number [`flagged_operand`] gives.
fn operand_axes(scope: &Scope<'_>, raw: i32, literal: bool, indirect: bool) -> CameraAxes {
    match (indirect, literal) {
        (false, true) => NO_AXES,
        (false, false) => scope.camera_axes(raw),
        (true, _) => {
            let reference = if literal { raw } else { operand(scope, raw) };
            scope.camera_axes(reference)
        }
    }
}

/// The camera axes of what [`assign_variable`] gives: only `=`, `+=` and `-=` keep a position.
pub(super) const fn assigned_axes(op: i32, current: CameraAxes, value: CameraAxes) -> CameraAxes {
    match op {
        0 => value,
        1 => sum(current, value),
        2 => difference(current, value),
        _ => NO_AXES,
    }
}

/// Destination sentinel of command 121 for a CDB cell addressed by index.
const DYNAMIC_CELL_DEST: i32 = 1_100_000_000;

/// Range count of a variable operation: 0 without the range flag, else the
/// first extra argument, `None` when it is out of range.
fn variable_range_count(flags: i32, extra: &[i32]) -> Option<i32> {
    if flags & VARIABLE_RANGE_FLAG == 0 {
        return Some(0);
    }
    extra
        .first()
        .copied()
        .filter(|n| (0..MAX_VARIABLE_RANGE).contains(n))
}

/// Decoded operators of one variable operation.
struct VariableOps {
    combine_op: i32,
    assign_op: i32,
    combine_known: bool,
}

impl VariableOps {
    /// The camera axes of the result, from those of `a`, `b` and the destination.
    const fn camera_axes(&self, a: CameraAxes, b: CameraAxes, current: CameraAxes) -> CameraAxes {
        let combined = match (self.combine_known, self.combine_op) {
            // `a` stands in for an operator past the table.
            (false, _) => a,
            (true, 0) => sum(a, b),
            (true, 1) => difference(a, b),
            (true, _) => NO_AXES,
        };
        assigned_axes(self.assign_op, current, combined)
    }

    /// The `b` the angle ([`ASSIGN_ANGLE`]) reads: `/` and `%` have
    /// already turned a zero divisor into 1 in place, in integers and real
    /// numbers alike; any other combine leaves it alone.
    fn angle_b(&self, b: i32) -> i32 {
        if matches!(self.combine_op, COMBINE_DIVIDE | COMBINE_REMAINDER) {
            nonzero(b)
        } else {
            b
        }
    }

    /// Real-number result; `xorps`: a combine past the table is 0.0.
    fn real_result(
        &self,
        a: i32,
        b: i32,
        current: i32,
        random: &mut dyn RandomSource,
        compat: CompatProfile,
    ) -> Option<i32> {
        let value = if self.combine_known {
            combine_real(self.combine_op, a, b, random)
        } else {
            Some(0.0)
        };
        value.and_then(|value| match self.assign_op {
            ASSIGN_ANGLE if compat.real_angle_adds_full_turn => {
                Some(angle_of_full_turn(a, self.angle_b(b)))
            }
            ASSIGN_ANGLE => Some(angle_of(a, self.angle_b(b))),
            _ => assign_real(self.assign_op, current, value, compat),
        })
    }

    /// Integer result; past the table Game.exe reads an uninitialized slot,
    /// `a` stands in for it.
    fn int_result(
        &self,
        a: i32,
        b: i32,
        current: i32,
        random: &mut dyn RandomSource,
    ) -> Option<i32> {
        let value = if self.combine_known {
            combine(self.combine_op, a, b, random)
        } else {
            Some(a)
        };
        value.and_then(|value| match self.assign_op {
            ASSIGN_ANGLE => Some(angle_of(a, self.angle_b(b))),
            _ => assign_variable(self.assign_op, current, value),
        })
    }
}

/// Command 121: `[dest, a, b, flags]`, matched against the comments next to the Sample Game's 4,148
/// variable operations. Bits 12..16 of `flags` combine `a` and `b` ([`combine`]); bits 8..12 apply
/// the result to `dest` ([`assign_variable`]); the low byte holds [`variable_flags`]:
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
/// The angle (assignment 9) reads the operands as X = `a` and Y = `b`, not
/// the combined value (the editor writes combine 15, "no second operation",
/// for it); the combine stage still runs first, so a random operator draws
/// its roll, and `/` (3) and `%` (4) have already replaced a zero `b` with 1
/// in place, in integers and real numbers alike. In real numbers it is [`angle_of_full_turn`]
/// from Ver 3.73 ([`CompatProfile::real_angle_adds_full_turn`]), else
/// [`angle_of`].
///
/// The combine table ends at 9 (at 6 before Ver 3.50,
/// [`CompatProfile::variable_bit_operators_and_sqrt`]); for an operator past
/// it Game.exe skips the stage. In real numbers the value is then 0.0 (the
/// register is cleared); in integers Game.exe reads an uninitialized stack
/// slot (undefined behaviour the editor never emits but for the angle), and
/// we use operand `a`. Before Ver 3.50 the square root (12) is past the
/// assignment table: the destination is left as it is.
///
/// Skipped (false): bit 7 and bits above 16, the other-event `dest` form,
/// the assignment codes 13..=15, and indirect references below 1,000,000.
pub(super) fn apply_variable_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    random: &mut dyn RandomSource,
    compat: CompatProfile,
) -> bool {
    use variable_flags::{
        A_INDIRECT, A_LITERAL, B_INDIRECT, B_LITERAL, CLAMP, DEST_INDIRECT, KNOWN, REAL,
    };
    let Some((&[dest, a, b, flags], extra)) = command.int_args.split_first_chunk::<4>() else {
        return false;
    };
    // The editor pads the arguments with trailing zeroes; Game.exe reads the
    // count only when the range flag is set, and ignores the rest.
    let Some(count) = variable_range_count(flags, extra) else {
        return false;
    };
    if flags & !(0xFF00 | VARIABLE_RANGE_FLAG | KNOWN) != 0 {
        return false;
    }
    let has = |flag: i32| flags & flag != 0;
    let (combine_op, assign_op) = ((flags >> 12) & 0x0F, (flags >> 8) & 0x0F);
    let combine_known = combine_op
        <= if compat.variable_bit_operators_and_sqrt {
            LAST_COMBINE_OPERATOR
        } else {
            LAST_COMBINE_OPERATOR_BEFORE_350
        };
    // `dest == 1_100_000_000` names a CDB cell by index: the (type, row,
    // field) triple comes from `int_args[4..=6]` and the range offset is
    // ignored (wrapping 32-bit arithmetic, before `DEST_INDIRECT`).
    let dynamic_cell = (dest == DYNAMIC_CELL_DEST)
        .then(|| command.int_args.first_chunk::<7>())
        .flatten()
        .map(|&[_, _, _, _, type_idx, row_idx, field_idx]| {
            let [type_idx, row_idx, field_idx] =
                [type_idx, row_idx, field_idx].map(|v| scope.get_int(v));
            DYNAMIC_CELL_DEST
                .wrapping_add(
                    type_idx
                        .wrapping_mul(10_000)
                        .wrapping_add(row_idx)
                        .wrapping_mul(100),
                )
                .wrapping_add(field_idx)
        });
    for offset in 0..=count {
        let mut target = dynamic_cell.unwrap_or_else(|| dest.saturating_add(offset));
        if has(DEST_INDIRECT) {
            target = scope.get_int(target);
            if target < FIRST_REFERENCE {
                return false;
            }
        }
        let a_axes = operand_axes(scope, a, has(A_LITERAL), has(A_INDIRECT));
        let b_axes = operand_axes(scope, b, has(B_LITERAL), has(B_INDIRECT));
        let (Some(a), Some(b)) = (
            flagged_operand(scope, a, has(A_LITERAL), has(A_INDIRECT)),
            flagged_operand(scope, b, has(B_LITERAL), has(B_INDIRECT)),
        ) else {
            return false;
        };
        let current = scope.get_int(target);
        let ops = VariableOps {
            combine_op,
            assign_op,
            combine_known,
        };
        let result = if has(REAL) {
            ops.real_result(a, b, current, random, compat)
        } else {
            ops.int_result(a, b, current, random)
        };
        if assign_op == ASSIGN_SQRT && !compat.variable_bit_operators_and_sqrt {
            // Past the assignment table before Ver 3.50: nothing is written.
            continue;
        }
        let Some(mut result) = result else {
            return false;
        };
        if has(CLAMP) {
            result = result.clamp(-VARIABLE_CLAMP_LIMIT, VARIABLE_CLAMP_LIMIT);
        }
        let axes = ops.camera_axes(a_axes, b_axes, scope.camera_axes(target));
        scope.set_int(target, result);
        scope.set_camera_axes(target, axes);
    }
    true
}
