//! The sub-mode and flag checks of single commands.

use crate::findings::Severity;
use crate::{DB_RESET, FIRST_REFERENCE};
use wolf_core::VarRef;
use wolf_core::interpreter::{
    OPCODE_DATABASE, OPCODE_EFFECT, OPCODE_KEY_INPUT, OPCODE_PICTURE, OPCODE_SCREEN_TONE,
    OPCODE_SCROLL_SCREEN, OPCODE_STRING, OPCODE_VARIABLE_PLUS,
};
use wolf_core::key_input::KeyInput;
use wolf_core::picture::picture_field;
use wolf_core::screen_position::SubMode;
use wolf_parsers::EventCommand;

/// Command 122's operation bits (the interpreter's `STRING_OPERATION`) and the
/// operations `apply_string_operation` runs: `=`, `+=`, copy and cut the first
/// line, cut the first and the last character, load file, save file, remove
/// all, replace, cut up to, cut after, special command, list folder, load
/// encrypted file, regex replace, regex extract all, remove special characters
/// (`0x40000`), cut source up to (`0x40300`) and regex extract one (`0x40600`).
pub(crate) const STRING_OPERATION_MASK: i32 = 0x40F00;

pub(crate) const STRING_OPERATIONS: [i32; 20] = [
    0x0, 0x100, 0x200, 0x300, 0x400, 0x40100, 0x500, 0x600, 0x800, 0x900, 0xA00, 0xB00, 0x40200,
    0x700, 0xE00, 0x40400, 0x40500, 0x4_0000, 0x4_0300, 0x4_0600,
];

/// Command 122's source 3, keyboard input: only `=` and `+=` open it.
pub(crate) const STRING_SOURCE_KEYBOARD: i32 = 3;

/// Command 123's flag bits the decoder reads (`key_input::KNOWN_FLAGS`).
pub(crate) const KEY_INPUT_KNOWN_FLAGS: i32 = 0xF_1FFF;

/// Command 124's last assignment operator (angle, sin, cos and sqrt are 9..=12).
pub(crate) const INFO_LAST_ASSIGN: i32 = 12;

/// Command 124's map-position sub-modes that read a tile.
pub(crate) const INFO_TILE_SUB_MODES: std::ops::RangeInclusive<i32> = 0..=10;

/// Command 124's map-position sub-modes that read the picture at a screen pixel.
pub(crate) const INFO_PICTURE_AT_SUB_MODES: std::ops::RangeInclusive<i32> = 0x9c..=0x9d;

/// Command 124's character fields the engine reads as 0 without knowing what they hold.
pub(crate) const UNANSWERED_CHARACTER_FIELDS: [i32; 9] = [21, 22, 23, 24, 25, 27, 28, 29, 30];

/// Command 124's system fields the engine reads as 0: the playback positions, the active
/// event and line, memory use, the tileset and the camera position.
pub(crate) const UNANSWERED_SYSTEM_FIELDS: [i32; 13] =
    [3, 4, 18, 19, 22, 23, 24, 25, 27, 28, 30, 34, 35];

/// Why a variable operand reading `reference` gets 0 although the game has a value there.
pub(crate) fn unsupported_read(reference: VarRef) -> Option<String> {
    match reference {
        // A follower's shadow (5) is kept, and its sheet name (9) is read as a string.
        VarRef::Character {
            character: character @ 1..=5,
            field: field @ (0..=4 | 6..=8),
        } => Some(format!(
            "follower {character}'s character variable field {field} reads 0"
        )),
        _ => None,
    }
}

/// Command 290's targets (header bits 0..4).
pub(crate) const EFFECT_TARGET_PICTURE: i32 = 0;

pub(crate) const EFFECT_TARGET_CHARACTER: i32 = 1;

pub(crate) const EFFECT_TARGET_MAP: i32 = 2;

pub(crate) const EFFECT_TARGET_SCREEN: i32 = 3;

/// What the interpreter cannot decode of a multi-mode command.
#[derive(Default)]
pub(crate) struct Issues(Vec<(Severity, String)>);

impl Issues {
    /// A form the interpreter skips.
    pub(crate) fn skipped(&mut self, message: impl std::fmt::Display) {
        self.0.push((
            Severity::Warning,
            format!("{message}; the interpreter skips the command"),
        ));
    }

    /// A field the interpreter answers with 0 for lack of support.
    pub(crate) fn unanswered(&mut self, what: &str, field: i32) {
        self.0.push((
            Severity::Warning,
            format!("{what} {field} is not supported and reads 0"),
        ));
    }

    /// A form the interpreter accepts without modelling it.
    pub(crate) fn accepted(&mut self, message: String) {
        self.0.push((Severity::Info, message));
    }

    /// Whether `args` is shorter than `needed`, which Game.exe reads as zeroes and goes on
    /// (an informational finding, not a skip).
    pub(crate) fn short(&mut self, what: &str, args: &[i32], needed: usize) -> bool {
        let short = args.len() < needed;
        if short {
            self.accepted(format!(
                "{what} has {} arguments, {needed} are read (the rest count as 0)",
                args.len()
            ));
        }
        short
    }

    /// Whether `args` is shorter than `needed`, which the interpreter skips.
    pub(crate) fn lacks(&mut self, what: &str, args: &[i32], needed: usize) -> bool {
        let lacking = args.len() < needed;
        if lacking {
            self.skipped(format!(
                "{what} has {} arguments, it needs {needed}",
                args.len()
            ));
        }
        lacking
    }
}

/// What the literal operands of `command` show the interpreter cannot decode:
/// the sub-mode, field or kind of 122, 123, 124, 150, 250 and 290. A
/// reference to a variable (>= `1_000_000`) is decided at run time and passes.
/// Mirrors the interpreter's decoders; what `check_picture` and
/// `check_database` already report is left to them.
pub(crate) fn submode_issues(command: &EventCommand) -> Vec<(Severity, String)> {
    let args = &command.int_args;
    let mut issues = Issues::default();
    match command.command_type {
        OPCODE_STRING => string_issues(args, &mut issues),
        OPCODE_KEY_INPUT => key_input_issues(args, &mut issues),
        OPCODE_VARIABLE_PLUS => info_issues(args, &mut issues),
        OPCODE_PICTURE => picture_issues(args, &mut issues),
        OPCODE_DATABASE => database_issues(args, &mut issues),
        OPCODE_EFFECT => effect_issues(args, &mut issues),
        OPCODE_SCROLL_SCREEN => scroll_issues(args, &mut issues),
        OPCODE_SCREEN_TONE => {
            // Every header runs; the colour comes from the header or from the arguments.
            if args.is_empty() {
                issues.skipped("screen tone has no header");
            }
        }
        _ => {}
    }
    issues.0
}

/// Command 281, `[header, x, y]`: only the scroll operation (0) reads `x` and `y`; return,
/// lock and unlock (1..=3) need the header alone.
pub(crate) fn scroll_issues(args: &[i32], issues: &mut Issues) {
    let Some(&header) = args.first() else {
        issues.skipped("scroll has no header");
        return;
    };
    match header & 0x0F {
        0 => {
            issues.lacks("scroll", args, 3);
        }
        1..=3 => {}
        other => issues.skipped(format!(
            "scroll operation {other} is none of scroll, return, lock and unlock"
        )),
    }
}

/// Command 122, `[dest, flags, ..]`.
pub(crate) fn string_issues(args: &[i32], issues: &mut Issues) {
    if issues.lacks("string operation", args, 2) {
        return;
    }
    let (operation, source) = (args[1] & STRING_OPERATION_MASK, args[1] & 0x0F);
    if source == STRING_SOURCE_KEYBOARD {
        if !matches!(operation, 0 | 0x100) {
            issues.skipped(format!(
                "string operation {operation:#x} on keyboard input: only = and += open the input"
            ));
        }
        return;
    }
    if !STRING_OPERATIONS.contains(&operation) {
        issues.skipped(format!("string operation {operation:#x} is not modelled"));
    }
    match source {
        0 => {}
        1 | 2 => {
            // System string 34, the playing BGS file, is never filled in.
            if !issues.lacks("string operation from a variable", args, 3) && args[2] == 9_900_034 {
                issues.unanswered("system string", 34);
            }
        }
        other => issues.skipped(format!(
            "string source {other} is none of literal, variable, variable named by and keyboard"
        )),
    }
}

/// Command 123, `[dest, flags, ..]`: the decoder's refusals, told apart.
pub(crate) fn key_input_issues(args: &[i32], issues: &mut Issues) {
    if issues.lacks("key input", args, 2) {
        return;
    }
    // A single key's code, which a reference gives, does not change what
    // decodes.
    if KeyInput::decode(args, |raw| raw).is_some() {
        return;
    }
    let flags = args[1];
    let (device, read) = ((flags >> 8) & 0x0F, (flags >> 16) & 0x0F);
    if flags & !KEY_INPUT_KNOWN_FLAGS != 0 {
        issues.skipped(format!(
            "key input flags {flags:#x} carry bits the decoder does not read ({:#x})",
            flags & !KEY_INPUT_KNOWN_FLAGS
        ));
    } else if read > 4 {
        issues.skipped(format!(
            "key input read {read} is past held, pressed, released and frames held"
        ));
    } else if device == 0 {
        issues.skipped("key input of a single basic key is not decoded");
    } else if device == 3 {
        issues.skipped(format!(
            "mouse read mode {} is past buttons, x, y and wheel",
            flags & 0x0F
        ));
    } else if device == 4 {
        issues.skipped(format!(
            "stick read mode {} is outside 1..=14",
            flags & 0x0F
        ));
    } else if device > 5 {
        issues.skipped(format!(
            "key input device {device} (touch or later) is not decoded"
        ));
    } else {
        issues.skipped(format!(
            "key input direction mode {} is past the eight",
            flags & 0x0F
        ));
    }
}

/// Command 124, `[dest, header, ..]`.
pub(crate) fn info_issues(args: &[i32], issues: &mut Issues) {
    if issues.lacks("information read", args, 2) {
        return;
    }
    // Game.exe ignores the header bits it does not read, and a missing field
    // argument reads as 0 with the assignment still run: neither is a skip.
    let header = args[1];
    let source = (header >> 12) & 0x0F;
    // Game.exe writes nothing for the other sources.
    if !(1..=4).contains(&source) {
        return;
    }
    let assign = (header >> 8) & 0x0F;
    if assign > INFO_LAST_ASSIGN {
        issues.skipped(format!(
            "information assignment operator {assign} is past the thirteen"
        ));
    }
    // The map sub-mode is in the header; a field is read as written, so a
    // reference to a variable is not a field number and is left to run time.
    match source {
        1 => {
            if !issues.short("character read", args, 4)
                && UNANSWERED_CHARACTER_FIELDS.contains(&args[3])
            {
                issues.unanswered("character field", args[3]);
            }
        }
        3 => {
            if !issues.short("system information read", args, 3)
                && UNANSWERED_SYSTEM_FIELDS.contains(&args[2])
            {
                issues.unanswered("system information field", args[2]);
            }
        }
        2 => {
            if issues.short("map coordinate read", args, 4) {
                return;
            }
            let sub_mode = (header & 0x00FF_0000) >> 16;
            let modelled = SubMode::from_code(sub_mode).is_some()
                || INFO_TILE_SUB_MODES.contains(&sub_mode)
                || INFO_PICTURE_AT_SUB_MODES.contains(&sub_mode);
            if !modelled {
                issues.skipped(format!(
                    "map coordinate sub-mode {sub_mode:#x} is not modelled"
                ));
            }
        }
        _ => {
            if issues.short("picture read", args, 4) {
                return;
            }
            let field = args[3];
            if field < FIRST_REFERENCE
                && !(picture_field::X..=picture_field::MAX_DELAY).contains(&field)
            {
                issues.skipped(format!(
                    "picture field {field} is none of the 0..=35 the interpreter answers"
                ));
            }
        }
    }
}

/// Command 150, `[header, id, ..]`: the forms `check_picture` leaves.
pub(crate) fn picture_issues(args: &[i32], issues: &mut Issues) {
    const FREE_TRANSFORM: i32 = 0x0400_0000;
    /// A free transform reads the corners up to `int_args[24]`.
    const CORNER_ARGS: usize = 25;
    let Some(&header) = args.first() else {
        return;
    };
    let (operation, show_type) = (header & 0x0F, (header >> 4) & 0x0F);
    if operation > 1 {
        return;
    }
    if operation == 0 {
        if show_type > 4 {
            issues.skipped(format!(
                "picture show type {show_type} is past file, named file, text, window and named window"
            ));
        } else if matches!(show_type, 1 | 4) && args.len() < 12 {
            issues.skipped(format!(
                "picture show type {show_type} names its file by int_args[11], the command has {} arguments",
                args.len()
            ));
        }
    }
    let file_show = operation == 0 && matches!(show_type, 0 | 1);
    if header & FREE_TRANSFORM != 0 && (operation == 1 || file_show) {
        issues.lacks("free transform picture", args, CORNER_ARGS);
    }
}

/// Command 250, `[type, data, field, flags, value]`: the mode and form, past
/// the database and flag checks of `check_database`.
pub(crate) fn database_issues(args: &[i32], issues: &mut Issues) {
    let Some(&flags) = args.get(3) else {
        return;
    };
    if flags >> 19 != 0 || !(0..=3).contains(&((flags >> 8) & 0x0F)) {
        return;
    }
    let (mode, low) = ((flags >> 12) & 0x0F, flags & 0x0F);
    // A reset names data or field -2 as written and ends the command there.
    if mode == 0 && [args.get(1), args.get(2)].contains(&Some(&DB_RESET)) {
        return;
    }
    match (mode, low) {
        (1, _) | (0, 0 | 1) => {
            issues.lacks("database read or write", args, 5);
        }
        (0, 2) => {}
        _ => issues.skipped(format!(
            "database mode {mode} with form {low} is none of read, write a number or a variable's value and write a literal string"
        )),
    }
}

/// Command 290, `[header, frames, first, last, p1, p2, p3, delay]`: the target
/// (bits 0..4) and the effect type (bits 4..12).
pub(crate) fn effect_issues(args: &[i32], issues: &mut Issues) {
    let Some(&header) = args.first() else {
        issues.skipped("effect has no header");
        return;
    };
    let (target, kind) = (header & 0x0F, (header & 0xFF0) >> 4);
    match target {
        EFFECT_TARGET_PICTURE => {
            issues.lacks("picture effect", args, 7);
            match kind {
                0..=16 | 21..=28 => {}
                17..=20 => issues.accepted(format!(
                    "picture effect type {kind} is accepted without being modelled"
                )),
                _ => issues.skipped(format!(
                    "picture effect type {kind} is past the 28 the interpreter decodes"
                )),
            }
        }
        EFFECT_TARGET_CHARACTER => {
            let needed = match kind {
                0..=3 => 7,
                7 => 6,
                4 | 8..=16 => 5,
                _ => 3,
            };
            issues.lacks("character effect", args, needed);
            if matches!(kind, 5..=6 | 17..=49 | 51..) {
                issues.accepted(format!(
                    "character effect type {kind} is accepted and changes nothing (not modelled)"
                ));
            }
        }
        EFFECT_TARGET_MAP if kind != 0 => issues.accepted(format!(
            "map effect type {kind} is accepted and changes nothing (only 0, the zoom, is modelled)"
        )),
        EFFECT_TARGET_MAP => {
            issues.lacks("map zoom", args, 7);
        }
        // Type 0 resets the effects, the others are passed over: understood.
        EFFECT_TARGET_SCREEN => {}
        other => issues.skipped(format!(
            "effect target {other} is none of picture, character, map and screen"
        )),
    }
}
