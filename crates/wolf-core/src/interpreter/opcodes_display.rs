//! Message and choice windows (101, 102, 104), screen tone and flash (151, 290), map zoom and scrolling.

use super::*;
use crate::screen_mask::MaskOp;

/// Command 242: the rectangle to overwrite, or
/// `None` when the layer is not 1..=3 or the rectangle is empty,
/// where Game.exe passes the command over.
///
/// A chip given as a number (below 1,000,000) is an editor chip number,
/// converted to a slot by [`literal_chip_slot`]; one given as
/// a variable is the slot itself. `extended_autotiles`
/// ([`crate::CompatProfile::extended_autotile_slots`]) picks 32 autotile slots
/// (v3.00+) over 16.
pub(super) fn overwrite_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    extended_autotiles: bool,
) -> Option<ChipOverwrite> {
    let &[layer, x, y, width, height, chip, ..] = command.int_args.as_slice() else {
        return None;
    };
    let layer = usize::try_from(scope.get_int(layer).checked_sub(1)?)
        .ok()
        .filter(|&layer| layer < OVERWRITE_LAYERS)?;
    let (width, height) = (scope.get_int(width), scope.get_int(height));
    if width <= 0 || height <= 0 {
        return None;
    }
    let slot = if chip < LITERAL_LIMIT {
        literal_chip_slot(chip, extended_autotiles)
    } else {
        scope.get_int(chip)
    };
    Some(ChipOverwrite {
        layer,
        x: scope.get_int(x),
        y: scope.get_int(y),
        width,
        height,
        tile: slot_tile(slot, extended_autotiles)?,
    })
}
/// The layers of a map.
pub(super) const OVERWRITE_LAYERS: usize = 3;
/// References start here; below is a literal.
pub(super) const LITERAL_LIMIT: i32 = 1_000_000;
/// Command 281: `[header, x, y]`. Header bits 0..4
/// pick the operation (0 scroll by `(x, y)`, 1 back to the hero, 2 lock, 3
/// unlock), bits 4..8 the speed (8 is instant), bit 8 "(Wait)", bit 9 pixels
/// instead of tiles. `Some(true)` if the event should wait for the scroll,
/// `None` for the operations not decoded.
///
/// Game.exe switches on the operation first (`v3.691`): only the scroll reads
/// `int_args[1..=2]` (a scroll without them is not decoded); return, lock and unlock need just
/// the header.
pub(super) fn scroll_screen(
    command: &EventCommand,
    scope: &Scope<'_>,
    scroll: &mut ScreenScroll,
) -> Option<bool> {
    let header = *command.int_args.first()?;
    let speed = (header >> 4) & 0x0F;
    let wait = header & SCROLL_WAIT_FLAG != 0;
    match header & 0x0F {
        0 => {
            let (&x, &y) = (command.int_args.get(1)?, command.int_args.get(2)?);
            let (x, y) = (scope.get_int(x), scope.get_int(y));
            let unit = if header & SCROLL_PIXELS_FLAG != 0 {
                1
            } else {
                match scope.vars.system_var(SYSTEM_TILE_SIZE) {
                    size if size > 0 => size,
                    _ => DEFAULT_TILE_SIZE,
                }
            };
            scroll.scroll_by(x.wrapping_mul(unit), y.wrapping_mul(unit), speed);
        }
        1 => scroll.return_to_hero(speed),
        2 => scroll.lock(),
        3 => scroll.unlock(),
        _ => return None,
    }
    Some(wait && scroll.is_moving())
}
/// Command 281 header bit 8: wait for the scroll to end.
pub(super) const SCROLL_WAIT_FLAG: i32 = 0x100;
/// Command 281 header bit 9: the amounts are pixels, not tiles.
pub(super) const SCROLL_PIXELS_FLAG: i32 = 0x200;
/// The tile size of a game whose system variable 118 was never set.
pub(super) const DEFAULT_TILE_SIZE: i32 = 16;
/// The name command 300 calls, its value codes expanded in the caller's
/// scope: "Room\\v[1]" calls "Room2" when V[1] is 2.
pub(super) fn called_name(command: &EventCommand, caller: &Scope<'_>) -> Option<String> {
    let raw = command.str_args.first()?.as_str();
    Some(expand_values(raw, |name, arg| caller.value(name, arg)))
}
/// The choice window's frame, each step
/// in turn:
///
/// 1. up or down, as the 4-dir code with key repeat reads it
///    ([`WaitCodes::four`] = 8 / 2), moves the cursor,
///    wrapping (the empty choices are not options: Game.exe skips them),
///    and plays system variable 18's sound, even
///    when the cursor stays on a single choice;
/// 2. confirm pressed picks the cursor's branch and plays
///    17's;
/// 3. cancel pressed, when the prompt has a cancel,
///    picks the cancel's branch over a confirm of the
///    same frame and plays 19's;
/// 4. with the mouse on ([`MouseFrame`]): the row under it becomes the
///    cursor row, silently; a left click picks the cursor's branch and
///    plays 17's; a right click, when the prompt has a cancel, picks it and
///    plays 19's.
///
/// `sounds` gets the system variables of the sounds played, in order.
/// The window's opening fade, which holds the keys until it ends,
/// is not modelled.
pub(super) fn answer_choice(
    prompt: &mut ChoicePrompt,
    input: &ControlInput,
    mouse: Option<MouseFrame>,
    sounds: &mut Vec<u32>,
) -> Option<CaseTarget> {
    let count = prompt.options.len().max(1);
    let moved = match input.wait.four {
        Some(Direction::Up) => prompt
            .cursor
            .saturating_add(count)
            .saturating_sub(1)
            .checked_rem(count),
        Some(Direction::Down) => prompt.cursor.saturating_add(1).checked_rem(count),
        _ => None,
    };
    if let Some(cursor) = moved {
        prompt.cursor = cursor;
        sounds.push(SYSTEM_CHOICE_CURSOR_SE);
    }
    let mut target = None;
    if input.pressed.action
        && let Some(&case) = prompt.cases.get(prompt.cursor)
    {
        target = Some(CaseTarget::Case(case));
        sounds.push(SYSTEM_CHOICE_CONFIRM_SE);
    }
    let cancel = match prompt.cancel {
        ChoiceCancel::Branch => Some(CaseTarget::Cancel),
        ChoiceCancel::AsChoice(index) => Some(CaseTarget::Case(
            FIRST_CHOICE_CASE.saturating_add(i32::try_from(index).unwrap_or(0)),
        )),
        ChoiceCancel::Disabled => None,
    };
    if input.pressed.cancel
        && let Some(cancel) = cancel
    {
        target = Some(cancel);
        sounds.push(SYSTEM_CHOICE_CANCEL_SE);
    }
    if let Some(mouse) = mouse {
        if let Some(row) = mouse.hover {
            prompt.cursor = row;
        }
        if mouse.left
            && let Some(&case) = prompt.cases.get(prompt.cursor)
        {
            target = Some(CaseTarget::Case(case));
            sounds.push(SYSTEM_CHOICE_CONFIRM_SE);
        }
        if mouse.right
            && let Some(cancel) = cancel
        {
            target = Some(cancel);
            sounds.push(SYSTEM_CHOICE_CANCEL_SE);
        }
    }
    target
}
/// Bit of a condition's operator word (`op & 0x10`): the right side is a plain number, never read
/// as a variable, as 121's `0x04` / `0x08` do for their operands. A v2.01 game's save screen (CE 15)
/// ends its loop with `111 [17, C10, 1103000100, 17]`: operator 1 (at least) with this bit, the
/// right side being a database cell reference used as a number.
///
/// Inferred from that data (without the bit the 1103000100 would read the cell's value, and the
/// loop, whose only exit this test is, never ends); not confirmed in Game.exe.
const CONDITION_RIGHT_LITERAL: i32 = 0x10;

/// Command 111: `int_args[0]` holds the condition count (low nibble) and the
/// else flag (`0x10`); then `(left, right, operator)` per condition, both
/// sides resolved as references unless the operator word says the right side
/// is a literal ([`CONDITION_RIGHT_LITERAL`]); its low nibble is the comparison.
/// The first condition that holds picks case
/// `n` (1-based); with none, the else case. The flag is not required: the
/// Woditor 3.733 sample's common event 40 has `420` else markers under
/// headers without it, and its comments describe them running. A branch with
/// no `420` marker continues past its `499` either way ([`jump_to_case`]).
pub(super) fn evaluate_condition(command: &EventCommand, scope: &Scope<'_>) -> Option<CaseTarget> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for (n, &[left, right, op]) in (1..).zip(
        args.get(1..)
            .unwrap_or_default()
            .as_chunks::<3>()
            .0
            .iter()
            .take(count),
    ) {
        let left = scope.get_int(left);
        let right = if op & CONDITION_RIGHT_LITERAL != 0 {
            right
        } else {
            scope.get_int(right)
        };
        if Comparison::from_code(op & !CONDITION_RIGHT_LITERAL)
            .is_some_and(|op| op.holds(left, right))
        {
            return Some(CaseTarget::Case(n));
        }
    }
    Some(CaseTarget::Else)
}
/// Command 151, confirmed in Game.exe (`v3.691`):
/// `(flash, percent, frames)`, for [`ScreenTone::flash`] when `flash`, else
/// [`ScreenTone::change`]; `None` when there is no header.
///
/// With five or more arguments, `[header, frames, red, green, blue, ..]`, the colors are
/// references (any padded argument past the fifth is ignored). With fewer, `[colors, frames]`:
/// bytes 0, 1, 2 of `colors` are red, green, blue in percent (Sample Game Dungeon event 3 dims
/// to `0x281E1E`, red 30, green 30, blue 40, then back to `0x646464`). The frames resolve as a
/// reference, `0` when absent (a header-only command reads the packed colors with no fade).
/// Bit 24 of the header makes it a flash (the healing events' `0x0196C896`); both forms read
/// the same way.
pub(super) fn screen_tone_command(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<(bool, [i32; 3], i32)> {
    let args = &command.int_args;
    let header = *args.first()?;
    let frames = args.get(1).map_or(0, |&raw| scope.get_int(raw));
    let percent = match args[..] {
        [_, _, red, green, blue, ..] => [red, green, blue].map(|raw| scope.get_int(raw)),
        _ => [0, 8, 16].map(|shift| (header >> shift) & 0xFF),
    };
    Some((header & SCREEN_TONE_FLASH != 0, percent, frames))
}
/// Command 270, confirmed in Game.exe, on the party's
/// sprites ([`Party`]). Bits 0..4 of `int_args[0]`:
///
/// - `1`: insert the sprite at position `int_args[1]` (1 the leader): the
///   literal `str_args[0]`, or with bit `0x100` the string `int_args[2]`
///   refers to (CE 80 "Update Party Sprites" inserts each member's `C[9]`
///   at `C[10]`);
/// - `4`: a party operation, bits 4..8 in the editor's order ("Push Members
///   to Front; Erase All Members; Warp All Followers to Leader; ..."): `1`
///   erases every slot (CE 80 line 12), `2` warps the followers to the
///   leader (CE 39, [`CharacterChange::WarpFollowers`]), `5` / `6`
///   make the hero transparent / opaque, `7` / `8` save and load the slots
///   `3` / `4` switch the followers' synchro with the hero on /
///   off and `9` / `10` their following.
///
/// Skipped (false): removing (`0`) and the other member operations (`2`,
/// `3`), the other party operations, positions outside 1..=6.
/// Command 160: `[kind, options]` or `[kind,
/// options, frames]`. `kind` is read as written; the frames are the low 16
/// bits of `options`, or the third argument resolved; bit 16 of `options`
/// is "(Wait)". Returns `(kind, frames, wait)`.
pub(super) fn transition_command(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<(i32, i32, bool)> {
    let (&kind, &options) = (command.int_args.first()?, command.int_args.get(1)?);
    let frames = command
        .int_args
        .get(2)
        .map_or(options & TRANSITION_FRAMES, |&raw| scope.get_int(raw));
    Some((kind, frames, options & TRANSITION_WAIT != 0))
}
/// Header bits 0..4 of command 290: the screen and all pictures.
pub(super) const EFFECT_TARGET_SCREEN_ALL: i32 = 3;
/// What command 290 target 3 does: the screen mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ScreenEffect {
    /// Type 0: every picture's mask flag cleared and the mask buffer all shown again; picture
    /// effects are left alone.
    Reset,
    /// Types 1 / 2: the mask flag of the pictures `lo..=hi`.
    PictureMask { lo: i32, hi: i32, on: bool },
    /// Types 3..=6: a write to the mask buffer.
    Mask(MaskOp),
    /// Types 7 / 8: the mask flag of the characters `lo..=hi`.
    CharacterMask { lo: i32, hi: i32, on: bool },
    /// Types 9 / 10: the map's mask flag.
    MapMask(bool),
    /// Another type: accepted, nothing changes.
    Ignored,
}
/// Lowest screen x a mask image is written at (Game.exe clamps to `0xffffd8f2`).
const MASK_MIN_X: i32 = -9998;
/// Command 290 on the screen and all pictures (handler, target 3, `kind = (header >> 4) & 0xFF`),
/// resolved in `scope`; `None` for other targets. Confirmed in Game.exe `v3.691`:
///
/// - `0` resets every picture's effects and mask flag and the mask buffer;
/// - `1` / `2` turn the mask flag of the pictures `minmax(int_args[2], int_args[3])` on / off;
/// - `3` / `4` fill the mask shown / hidden;
/// - `5` / `6` write the image `str_args[0]` (value codes expanded) at
///   `(int_args[4], int_args[5])` (`x` at least `-9998`), centered when `int_args[6] == 1`:
///   its dark pixels show (`5`), its bright pixels hide (`6`);
/// - `7` / `8` turn the mask flag of the characters `minmax(int_args[2], int_args[3])` on / off;
/// - `9` / `10` turn the map's mask flag on / off.
///
/// Every integer but `int_args[6]` resolves as a reference.
pub(super) fn screen_effect_command(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<ScreenEffect> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != EFFECT_TARGET_SCREEN_ALL {
        return None;
    }
    let value = |index: usize| args.get(index).map_or(0, |&raw| scope.get_int(raw));
    let range = || {
        let (a, b) = (value(2), value(3));
        (a.min(b), a.max(b))
    };
    let write = |hide: bool| {
        let raw = command.str_args.first().map_or("", |s| s.as_str());
        ScreenEffect::Mask(MaskOp::Write {
            file: picture_file(scope.expanded(raw).plain()),
            x: value(4).max(MASK_MIN_X),
            y: value(5),
            center: args.get(6).copied().unwrap_or(0) == 1,
            hide,
        })
    };
    Some(match (header >> 4) & 0xFF {
        0 => ScreenEffect::Reset,
        kind @ (1 | 2) => {
            let (lo, hi) = range();
            ScreenEffect::PictureMask {
                lo,
                hi,
                on: kind == 1,
            }
        }
        3 => ScreenEffect::Mask(MaskOp::FillShow),
        4 => ScreenEffect::Mask(MaskOp::FillHide),
        5 => write(false),
        6 => write(true),
        kind @ (7 | 8) => {
            let (lo, hi) = range();
            ScreenEffect::CharacterMask {
                lo,
                hi,
                on: kind == 7,
            }
        }
        9 => ScreenEffect::MapMask(true),
        10 => ScreenEffect::MapMask(false),
        _ => ScreenEffect::Ignored,
    })
}
/// Header bits 0..4 of command 290: the map.
pub(super) const EFFECT_TARGET_MAP: i32 = 2;
/// Header bits 4..12 of command 290: the effect type.
pub(super) const EFFECT_TYPE_MASK: i32 = 0xFF0;
/// Command 290 on the map, resolved in `scope`: `[x, y, percent, frames]`
/// for [`MapZoom::change`], or `None` for other targets. Confirmed in Game.exe
/// (reached from the handler when header bits 0..4
/// are `2`).
///
/// The map has one effect type, `0` (bits 4..12), the zoom; Game.exe does
/// nothing for other types, which are reported here. `[header, frames, _,
/// _, x, y, percent]`, each resolved as a reference: `(x, y)`
/// the screen point the zoom is centered on, `percent` the zoom (100 actual
/// size; below 1 taken as 1), `frames` the duration, passed to
/// the map object's zoom as `(x, y, percent, frames)`.
/// Sample Game `TitleMap` event 0: `[2, 10, 0, 0, 160, 120, 200]`, then
/// `[2, 10, 0, 0, 160, 120, 100]`.
pub(super) fn map_zoom_command(command: &EventCommand, scope: &Scope<'_>) -> Option<[i32; 4]> {
    let args = &command.int_args;
    let header = *args.first()?;
    if header & 0x0F != EFFECT_TARGET_MAP || header & EFFECT_TYPE_MASK != 0 {
        return None;
    }
    let value = |index: usize| args.get(index).map(|&raw| scope.get_int(raw));
    let frames = value(1)?;
    let percent = value(6)?.max(1);
    let (x, y) = (value(4)?, value(5)?);
    Some([x, y, percent, frames])
}
/// Whether command 290 targets the map with an effect type other than `0` (the zoom). Game.exe
/// accepts every such command and changes nothing, so the VM runs it as a no-op instead of
/// skipping it.
pub(super) fn map_effect_ignored(command: &EventCommand) -> bool {
    command
        .int_args
        .first()
        .is_some_and(|&header| header & 0x0F == EFFECT_TARGET_MAP && header & EFFECT_TYPE_MASK != 0)
}
