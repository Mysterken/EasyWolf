//! The walk over every command of a game, and what each one refers to.

use crate::findings::{
    CorpusProfile, Finding, FindingCategory, Interactions, Severity, SourceLocation,
};
use crate::issues::{submode_issues, unsupported_read};
use crate::{
    BGS_LIST_TYPE, COMMON_EVENT_BASE, DB_COUNT, DB_NAME, DB_RESET, FIRST_REFERENCE,
    RELATIVE_COMMON_EVENT_BASE, SOUND_BGM, SOUND_BGS, SOUND_ROW_NONE, SOUND_SE,
    VARIABLE_DB_MAX_ROWS, cell_problem, is_known_opcode,
};
use std::collections::{HashMap, HashSet};
use wolf_core::audio::{BGM_LIST_TYPE, SE_LIST_TYPE, list_entry, parse_audio_spec};
use wolf_core::interpreter::{
    OPCODE_ABORT, OPCODE_BLANK, OPCODE_BRANCH_END, OPCODE_CALL, OPCODE_CALL_BY_NAME, OPCODE_CANCEL,
    OPCODE_CASE, OPCODE_CASE_402, OPCODE_CHOICES, OPCODE_COMMENT, OPCODE_CONDITION,
    OPCODE_DATABASE, OPCODE_ELSE, OPCODE_END_GAME, OPCODE_LABEL, OPCODE_LEGACY_COMMENT,
    OPCODE_LOOP, OPCODE_LOOP_COUNT, OPCODE_LOOP_END, OPCODE_MESSAGE, OPCODE_PICTURE,
    OPCODE_RETURN_TO_TITLE, OPCODE_SOUND, OPCODE_STRING, OPCODE_STRING_CONDITION, OPCODE_TRANSFER,
    OPCODE_VARIABLE, OPCODE_WAIT,
};
use wolf_core::picture::{Anchor, BlendMode};
use wolf_core::{Databases, VarRef};
use wolf_host::files::{data_path, join};
use wolf_parsers::EventCommand;
use wolf_tools::verify_support::FileIndex;

/// The game's data the commands refer to.
pub(crate) struct Resources<'a> {
    pub(crate) index: &'a FileIndex,
    pub(crate) databases: &'a Databases,
    /// The IDs of the common events, and the names command 300 can call.
    pub(crate) common_ids: HashSet<u32>,
    pub(crate) common_names: HashSet<String>,
    /// Every map's size in tiles, by map ID.
    pub(crate) map_sizes: HashMap<u32, (u32, u32)>,
}

/// Where a list of commands belongs.
pub(crate) struct Place<'a> {
    /// The IDs of the events on the map the list belongs to; `None` in a
    /// common event, whose 210 target depends on who calls it.
    pub(crate) map_events: Option<&'a HashSet<u32>>,
}

pub(crate) type Locate<'l> = &'l dyn Fn() -> SourceLocation;

pub(crate) struct Checker<'a> {
    pub(crate) resources: &'a Resources<'a>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) commands: usize,
    pub(crate) assets: usize,
    /// What the common self variables hold at the command being checked.
    pub(crate) constants: ConstScope,
    /// Mined while checking, under `--interactions`.
    pub(crate) interactions: Option<Interactions>,
    /// Mined while checking, under `--corpus-profile`.
    pub(crate) corpus_profile: Option<CorpusProfile>,
}

/// The common self variables (`CSelf[k]`) a command list has set to a literal
/// before the command being checked, so that a picture, sound, call or
/// database command that reads them is checked with the value they hold.
///
/// It is built walking one list in order, within straight-line code: a
/// label, a loop, a branch marker or the end of a branch drops everything
/// (the commands before it may not have run, or others may have run since),
/// and so does any command that might write a variable and is not one of the
/// two this follows, so that what it holds is never a guess. Keys are the
/// variable's slot `k` of `CSelf[k]`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ConstScope {
    pub(crate) ints: HashMap<i32, i32>,
    pub(crate) strings: HashMap<i32, String>,
}

impl ConstScope {
    /// Command 121 flags this follows: all but the plain integer forms make
    /// the value unknown.
    const UNTRACKED_FLAGS: i32 = 0x01 | 0x02 | 0x10 | 0x20 | 0x40 | 0x0001_0000;
    const A_LITERAL: i32 = 0x04;
    const B_LITERAL: i32 = 0x08;

    pub(crate) fn clear(&mut self) {
        self.ints.clear();
        self.strings.clear();
    }

    pub(crate) fn slot(raw: i32) -> Option<i32> {
        match VarRef::decode(raw) {
            VarRef::CommonSelf(slot) => i32::try_from(slot).ok(),
            _ => None,
        }
    }

    /// The number `raw` stands for: a literal, or a `CSelf` set to one.
    pub(crate) fn int(&self, raw: i32) -> Option<i32> {
        if raw < FIRST_REFERENCE {
            return Some(raw);
        }
        self.ints.get(&Self::slot(raw)?).copied()
    }

    /// `text` with each `\cself[k]` replaced by what `CSelf[k]` holds; `None`
    /// when `text` has another value code, or a `CSelf` that is not known.
    pub(crate) fn expand(&self, text: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('\\') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            if let Some(after) = rest.strip_prefix("\\cself[")
                && let Some((digits, tail)) = after.split_once(']')
                && let Ok(slot) = digits.parse::<i32>()
            {
                if let Some(text) = self.strings.get(&slot) {
                    out.push_str(text);
                } else {
                    out.push_str(&self.ints.get(&slot)?.to_string());
                }
                rest = tail;
                continue;
            }
            // Another backslash: a value code is unknown, a lone one is text.
            if has_value_code(rest) {
                return None;
            }
            out.push('\\');
            rest = &rest[1..];
        }
        out.push_str(rest);
        Some(out)
    }

    /// Updates the table with `command`, which has been checked.
    pub(crate) fn observe(&mut self, command: &EventCommand) {
        match command.command_type {
            OPCODE_VARIABLE => self.observe_variable(command),
            OPCODE_STRING => self.observe_string(command),
            // The join points: what is known before them may not hold.
            OPCODE_LABEL | OPCODE_LOOP | OPCODE_LOOP_COUNT | OPCODE_CASE | OPCODE_CASE_402
            | OPCODE_ELSE | OPCODE_CANCEL | OPCODE_BRANCH_END => self.clear(),
            // Nothing they do writes a variable.
            OPCODE_BLANK
            | OPCODE_COMMENT
            | OPCODE_LEGACY_COMMENT
            | OPCODE_MESSAGE
            | OPCODE_PICTURE
            | OPCODE_SOUND
            | OPCODE_WAIT
            | OPCODE_CONDITION
            | OPCODE_STRING_CONDITION
            | OPCODE_CHOICES
            | OPCODE_TRANSFER => {}
            _ => self.clear(),
        }
    }

    /// Command 121, `[dest, a, b, flags, (count)]`: `dest = a op b` with the
    /// plain assignment operator, on numbers this knows.
    pub(crate) fn observe_variable(&mut self, command: &EventCommand) {
        let Some((&[dest, a, b, flags], extra)) = command.int_args.split_first_chunk::<4>() else {
            self.clear();
            return;
        };
        if flags & 0x10 != 0 {
            // The destination is named by a variable's value: any CSelf.
            self.clear();
            return;
        }
        let Some(slot) = Self::slot(dest) else {
            return;
        };
        let range = if flags & 0x0001_0000 != 0 {
            extra.first().copied().unwrap_or(0).clamp(0, 100)
        } else {
            0
        };
        let known = self.fold(a, b, flags);
        for offset in 0..=range {
            self.ints.remove(&(slot + offset));
            self.strings.remove(&(slot + offset));
        }
        if let Some(value) = known.filter(|_| range == 0) {
            self.ints.insert(slot, value);
        }
    }

    /// `a op b` for the plain assignment forms when both operands are known.
    pub(crate) fn fold(&self, a: i32, b: i32, flags: i32) -> Option<i32> {
        let (combine, assign) = ((flags >> 12) & 0x0F, (flags >> 8) & 0x0F);
        if assign != 0 || flags & Self::UNTRACKED_FLAGS != 0 {
            return None;
        }
        let operand = |raw: i32, literal: i32| {
            if flags & literal != 0 {
                Some(raw)
            } else {
                self.int(raw)
            }
        };
        let (a, b) = (operand(a, Self::A_LITERAL)?, operand(b, Self::B_LITERAL)?);
        let limit = 2_000_000_000_i64;
        let saturate = |value: i64| i32::try_from(value.clamp(-limit, limit)).ok();
        match combine {
            0 => saturate(i64::from(a) + i64::from(b)),
            1 => saturate(i64::from(a) - i64::from(b)),
            2 => saturate(i64::from(a) * i64::from(b)),
            5 => Some(a & b),
            7 => Some(a | b),
            8 => Some(a ^ b),
            _ => None,
        }
    }

    /// Command 122, `[dest, flags, ..]` with the literal `str_args[0]` as the
    /// source and no operation: a string whose value codes are all known.
    pub(crate) fn observe_string(&mut self, command: &EventCommand) {
        let Some(&[dest, flags]) = command.int_args.first_chunk::<2>() else {
            self.clear();
            return;
        };
        if flags & 0x10 != 0 {
            self.clear();
            return;
        }
        let Some(slot) = Self::slot(dest) else {
            return;
        };
        self.ints.remove(&slot);
        self.strings.remove(&slot);
        let literal = flags & 0x0F == 0 && flags & 0x0004_0F00 == 0;
        if literal
            && let Some(text) = command.str_args.first()
            && let Some(text) = self.expand(text.as_str())
        {
            self.strings.insert(slot, text);
        }
    }
}

/// Whether `text` holds a value code (`\v[0]`, `\cself[3]`): it is a template
/// the game fills in, not a name to look up.
pub(crate) fn has_value_code(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        rest = &rest[at + 1..];
        let letters = rest.chars().take_while(char::is_ascii_alphabetic).count();
        if letters > 0 && rest[letters..].starts_with('[') {
            return true;
        }
    }
    false
}

pub(crate) fn is_branch_opener(opcode: u32) -> bool {
    matches!(
        opcode,
        OPCODE_CHOICES | OPCODE_CONDITION | OPCODE_STRING_CONDITION
    )
}

pub(crate) fn is_loop_opener(opcode: u32) -> bool {
    matches!(opcode, OPCODE_LOOP | OPCODE_LOOP_COUNT)
}

pub(crate) fn is_branch_marker(opcode: u32) -> bool {
    matches!(
        opcode,
        OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL
    )
}

// ---------------------------------------------------------------------------
// Sub-modes of the multi-mode commands
// ---------------------------------------------------------------------------

impl<'a> Checker<'a> {
    pub(crate) fn new(resources: &'a Resources<'a>) -> Self {
        Self {
            resources,
            findings: Vec::new(),
            commands: 0,
            assets: 0,
            constants: ConstScope::default(),
            interactions: None,
            corpus_profile: None,
        }
    }

    pub(crate) fn push(
        &mut self,
        severity: Severity,
        category: FindingCategory,
        location: SourceLocation,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            severity,
            category,
            location,
            message: message.into(),
            context: None,
        });
    }

    /// Like [`Self::push`], with the command's arguments as the context.
    pub(crate) fn push_for(
        &mut self,
        severity: Severity,
        category: FindingCategory,
        command: &EventCommand,
        location: SourceLocation,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            severity,
            category,
            location,
            message: message.into(),
            context: Some(format!(
                "{} {:?} {:?}",
                command.command_type,
                command.int_args,
                command
                    .str_args
                    .iter()
                    .map(|text| text.as_str())
                    .collect::<Vec<_>>()
            )),
        });
    }

    /// Checks every command of `commands`; `locate` names the place of the
    /// command at an index.
    pub(crate) fn check_list(
        &mut self,
        commands: &[EventCommand],
        place: &Place<'_>,
        locate: &dyn Fn(usize) -> SourceLocation,
    ) {
        self.commands += commands.len();
        if let Some(interactions) = &mut self.interactions {
            interactions.observe_list(commands);
        }
        if let Some(profile) = &mut self.corpus_profile {
            profile.observe_list(commands);
        }
        self.constants.clear();
        for (index, command) in commands.iter().enumerate() {
            self.check_command(command, place, &|| locate(index));
            self.constants.observe(command);
        }
        self.constants.clear();
        self.check_balance(commands, locate);
        self.check_dead_code(commands, locate);
    }

    pub(crate) fn check_command(
        &mut self,
        command: &EventCommand,
        place: &Place<'_>,
        at: Locate<'_>,
    ) {
        if !is_known_opcode(command.command_type) {
            self.push_for(
                Severity::Error,
                FindingCategory::UnknownOpcode,
                command,
                at(),
                format!("opcode {} is not implemented", command.command_type),
            );
            return;
        }
        match command.command_type {
            OPCODE_VARIABLE => self.check_variable(command, at),
            OPCODE_PICTURE => self.check_picture(command, at),
            OPCODE_SOUND => self.check_sound(command, at),
            OPCODE_CALL | OPCODE_CALL_BY_NAME => self.check_call(command, place, at),
            OPCODE_DATABASE => self.check_database(command, at),
            OPCODE_TRANSFER => self.check_transfer(command, at),
            _ => {}
        }
        for (severity, message) in submode_issues(command) {
            self.push_for(
                severity,
                FindingCategory::UnmodeledSubMode,
                command,
                at(),
                message,
            );
        }
    }

    /// Whether one of `candidates` is a file of the game; counts the check.
    pub(crate) fn exists(&mut self, candidates: &[String]) -> bool {
        self.assets += 1;
        self.resources.index.contains_any(candidates)
    }

    // ---- 121 ---------------------------------------------------------------

    /// Command 121, `[dest, a, b, flags, (count)]` (the interpreter's
    /// `apply_variable_operation`). The editor pads the list with zeroes, which
    /// are a count only when the range flag says so.
    pub(crate) fn check_variable(&mut self, command: &EventCommand, at: Locate<'_>) {
        const RANGE: i32 = 0x0001_0000;
        const KNOWN_LOW: i32 = 0x7F;
        const DEST_INDIRECT: i32 = 0x10;
        const A_LITERAL: i32 = 0x04;
        const B_LITERAL: i32 = 0x08;
        const MAX_RANGE: i32 = 100_000;
        let Some((&[dest, a, b, flags], extra)) = command.int_args.split_first_chunk::<4>() else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!(
                    "variable operation has {} arguments, it needs 4",
                    command.int_args.len()
                ),
            );
            return;
        };
        // What the interpreter cannot decode it skips, with a fault at run time.
        let skipped = |this: &mut Self, message: String| {
            this.push_for(
                Severity::Warning,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("{message}; the interpreter skips the command"),
            );
        };
        if flags & !(0xFF00 | RANGE | KNOWN_LOW) != 0 {
            skipped(
                self,
                format!("flags {flags:#x} carry bits the interpreter does not read"),
            );
        }
        let (combine, assign) = ((flags >> 12) & 0x0F, (flags >> 8) & 0x0F);
        if assign > 12 {
            skipped(
                self,
                format!(
                    "assignment operator {assign} is past the thirteen (= += -= *= /= %= max min abs angle sin cos sqrt)"
                ),
            );
        }
        // 15 is the editor's "no second operation" mark of the unary operators.
        if combine > 9 && combine != 15 {
            skipped(
                self,
                format!(
                    "calculation operator {combine} is past the ten (+ - * / % & rand | ^ shift)"
                ),
            );
        }
        if flags & RANGE != 0 && !extra.first().is_some_and(|n| (0..MAX_RANGE).contains(n)) {
            skipped(
                self,
                format!("range count {:?} is outside 0..{MAX_RANGE}", extra.first()),
            );
        }
        self.check_reference(command, dest, flags & DEST_INDIRECT == 0, at);
        if flags & A_LITERAL == 0 {
            self.check_reference(command, a, false, at);
        }
        if flags & B_LITERAL == 0 {
            self.check_reference(command, b, false, at);
        }
    }

    /// A reference `raw` of command 121 against the ranges the engine reads
    /// ([`VarRef::decode`]) and the databases it names. A destination must be
    /// a variable; an operand may be a number.
    pub(crate) fn check_reference(
        &mut self,
        command: &EventCommand,
        raw: i32,
        must_be_variable: bool,
        at: Locate<'_>,
    ) {
        let databases = &self.resources.databases;
        if !must_be_variable && let Some(message) = unsupported_read(VarRef::decode(raw)) {
            self.push_for(
                Severity::Warning,
                FindingCategory::UnmodeledSubMode,
                command,
                at(),
                format!("reference {raw}: {message}"),
            );
        }
        let (db_name, database, cell) = match VarRef::decode(raw) {
            VarRef::Literal(_) if must_be_variable => {
                self.push_for(
                    Severity::Error,
                    FindingCategory::InvalidVariableRef,
                    command,
                    at(),
                    format!("destination {raw} is a number, not a variable"),
                );
                return;
            }
            VarRef::Unsupported(_) => {
                self.push_for(
                    Severity::Error,
                    FindingCategory::InvalidVariableRef,
                    command,
                    at(),
                    format!("reference {raw} is in no variable range"),
                );
                return;
            }
            VarRef::Udb(cell) => ("UserDB", &databases.user, cell),
            VarRef::Cdb(cell) => ("ChangeableDB", &databases.variable, cell),
            VarRef::Sdb(cell) => ("SystemDB", &databases.system, cell),
            _ => return,
        };
        if let Some(problem) = cell_problem(
            database.as_deref(),
            db_name == "ChangeableDB",
            cell.type_index as usize,
            cell.data_index as usize,
            cell.field_index as usize,
        ) {
            self.push_for(
                Severity::Warning,
                FindingCategory::DatabaseOutOfBounds,
                command,
                at(),
                format!("reference {raw} names {db_name} {cell:?}: {problem}"),
            );
        }
    }

    // ---- 150 ---------------------------------------------------------------

    /// Command 150, `[header, id, ..]` and `str_args[0]` (the interpreter's
    /// `picture_command`).
    pub(crate) fn check_picture(&mut self, command: &EventCommand, at: Locate<'_>) {
        let Some(&header) = command.int_args.first() else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                "picture command has no header",
            );
            return;
        };
        let operation = header & 0x0F;
        if operation > 3 {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("picture operation {operation} is past show, move, erase and reset delay"),
            );
            return;
        }
        if command.int_args.len() < 2 {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                "picture command has no picture number",
            );
        }
        if operation > 1 {
            return;
        }
        // 0xF keeps the picture's blend mode.
        let blend = (header >> 8) & 0x0F;
        if BlendMode::from_code(blend).is_none() && blend != 0x0F {
            self.push_for(
                Severity::Warning,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("blend mode {blend} is none of normal, add, subtract and multiply"),
            );
        }
        if operation == 1 {
            return;
        }
        if Anchor::from_code((header >> 12) & 0x0F).is_none() {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("anchor {} is none of the seven", (header >> 12) & 0x0F),
            );
        }
        // Type 0 and 3 name a file, 1 and 4 a string variable, 2 is text.
        match (header >> 4) & 0x0F {
            0 | 3 => {
                let written = command.str_args.first().map_or("", |s| s.as_str());
                // Names in angle brackets are drawn, not loaded.
                if written.is_empty() || written.starts_with('<') {
                    return;
                }
                // A name with value codes is a template, unless the common
                // self variables it reads are known here.
                let resolved = if has_value_code(written) {
                    match self.constants.expand(written) {
                        Some(file) => file,
                        None => return,
                    }
                } else {
                    written.to_owned()
                };
                let file = resolved.as_str();
                if file.is_empty() || file.starts_with('<') {
                    return;
                }
                if !self.exists(&[data_path(file)]) {
                    self.push_for(
                        Severity::Error,
                        FindingCategory::MissingAsset,
                        command,
                        at(),
                        format!("picture {file:?} not found"),
                    );
                }
            }
            // The file named by a string variable: known when it is a
            // common self set to a literal here.
            1 | 4 => {
                let Some(file) = command
                    .int_args
                    .get(11)
                    .and_then(|&raw| ConstScope::slot(raw))
                    .and_then(|slot| self.constants.strings.get(&slot))
                    .cloned()
                else {
                    return;
                };
                if file.is_empty() || file.starts_with('<') {
                    return;
                }
                if !self.exists(&[data_path(&file)]) {
                    self.push_for(
                        Severity::Error,
                        FindingCategory::MissingAsset,
                        command,
                        at(),
                        format!("picture {file:?} (a common self variable) not found"),
                    );
                }
            }
            2 => {}
            other => self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("picture type {other} is none of file, variable, text and window"),
            ),
        }
    }

    // ---- 140 ---------------------------------------------------------------

    /// Command 140, `[header, ..]` and `str_args[0]` (the interpreter's
    /// `sound_command`): the file is named by the command (source 2) or by a
    /// row of the system database's sound list (source 0).
    pub(crate) fn check_sound(&mut self, command: &EventCommand, at: Locate<'_>) {
        let Some(&header) = command.int_args.first() else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                "sound command has no header",
            );
            return;
        };
        let (action, kind, source) = (header & 0x0F, (header >> 4) & 0x0F, (header >> 24) & 0x0F);
        // Only playing needs a file.
        if action != 0 {
            return;
        }
        let (folder, list) = match kind {
            SOUND_BGM => ("BGM", BGM_LIST_TYPE),
            SOUND_BGS => ("BGS", BGS_LIST_TYPE),
            SOUND_SE => ("SE", SE_LIST_TYPE),
            other => {
                self.push_for(
                    Severity::Warning,
                    FindingCategory::InvalidFlag,
                    command,
                    at(),
                    format!("sound kind {other} is none of BGM, BGS and SE"),
                );
                return;
            }
        };
        let file = match source {
            2 => {
                let written = command.str_args.first().map_or("", |s| s.as_str());
                let raw = if has_value_code(written) {
                    match self.constants.expand(written) {
                        Some(raw) => raw,
                        None => return,
                    }
                } else {
                    written.to_owned()
                };
                match parse_audio_spec(&raw) {
                    Some(spec) => spec.file,
                    None => return,
                }
            }
            0 => {
                let row = (header >> 8) & 0xFFFF;
                if row == SOUND_ROW_NONE {
                    return;
                }
                match list_entry(self.resources.databases, list, row) {
                    Some((file, ..)) => file,
                    None => {
                        self.push_for(
                            Severity::Warning,
                            FindingCategory::DatabaseOutOfBounds,
                            command,
                            at(),
                            format!("{folder} list has no row {row}"),
                        );
                        return;
                    }
                }
            }
            _ => return,
        };
        if file.is_empty() {
            return;
        }
        if !self.exists(&[data_path(&file), join(folder, &file)]) {
            self.push_for(
                Severity::Error,
                FindingCategory::MissingAsset,
                command,
                at(),
                format!("{folder} file {file:?} not found"),
            );
        }
    }

    // ---- 210, 300 ----------------------------------------------------------

    /// Commands 210 (`[target, header, ..]`) and 300 (`str_args[0]` names the
    /// event).
    pub(crate) fn check_call(&mut self, command: &EventCommand, place: &Place<'_>, at: Locate<'_>) {
        if command.command_type == OPCODE_CALL_BY_NAME {
            let written = command.str_args.first().map_or("", |s| s.as_str());
            let name = if has_value_code(written) {
                match self.constants.expand(written) {
                    Some(name) => name,
                    None => return,
                }
            } else {
                written.to_owned()
            };
            let name = name.as_str();
            if !self.resources.common_names.contains(name) {
                self.push_for(
                    Severity::Error,
                    FindingCategory::DanglingCall,
                    command,
                    at(),
                    format!("no common event is named {name:?}"),
                );
            }
            return;
        }
        let Some(&written) = command.int_args.first() else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                "call has no target",
            );
            return;
        };
        // A common self variable set to a number here names its event.
        let target = if written >= FIRST_REFERENCE {
            self.constants.int(written).unwrap_or(written)
        } else {
            written
        };
        if (COMMON_EVENT_BASE..RELATIVE_COMMON_EVENT_BASE).contains(&target) {
            let id = u32::try_from(target - COMMON_EVENT_BASE).unwrap_or(0);
            if !self.resources.common_ids.contains(&id) {
                self.push_for(
                    Severity::Error,
                    FindingCategory::DanglingCall,
                    command,
                    at(),
                    format!("common event {id} does not exist"),
                );
            }
        } else if (0..COMMON_EVENT_BASE).contains(&target)
            && let Some(events) = place.map_events
            && !u32::try_from(target).is_ok_and(|id| events.contains(&id))
        {
            self.push_for(
                Severity::Warning,
                FindingCategory::DanglingCall,
                command,
                at(),
                format!("map event {target} does not exist on this map"),
            );
        }
    }

    // ---- 250 ---------------------------------------------------------------

    /// Command 250, `[type, data, field, flags, value]` (the interpreter's
    /// `apply_database_operation`): the indices that are numbers (not
    /// variable references, not names the database resolves) must name a
    /// cell. `-1` counts and `-2` resets.
    pub(crate) fn check_database(&mut self, command: &EventCommand, at: Locate<'_>) {
        let args = &command.int_args;
        let Some(&flags) = args.get(3) else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("database command has {} arguments, it needs 5", args.len()),
            );
            return;
        };
        let kind = (flags >> 8) & 0x0F;
        let (database, variable, db_name) = match kind {
            0 => (&self.resources.databases.variable, true, "ChangeableDB"),
            1 => (&self.resources.databases.system, false, "SystemDB"),
            2 => (&self.resources.databases.user, false, "UserDB"),
            other => {
                self.push_for(
                    Severity::Error,
                    FindingCategory::InvalidFlag,
                    command,
                    at(),
                    format!("database {other} is none of the changeable, system and user ones"),
                );
                return;
            }
        };
        if flags >> 19 != 0 {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!("database flags {flags:#x} carry bits no editor sets"),
            );
            return;
        }
        let Some(database) = database else {
            self.push_for(
                Severity::Error,
                FindingCategory::DatabaseOutOfBounds,
                command,
                at(),
                format!("{db_name} is not in the game"),
            );
            return;
        };
        // A component given by a name the database knows ignores its index.
        let by_name = |bit: i32, slot: usize, mut names: Vec<&str>| {
            let wanted = command.str_args.get(slot)?.as_str();
            (flags & (1 << (16 + bit)) != 0)
                .then(|| names.iter_mut().position(|name| *name == wanted))
                .flatten()
        };
        // A number, or a common self variable set to one here.
        let known: Vec<Option<i32>> = args
            .iter()
            .take(3)
            .map(|&raw| {
                Some(raw)
                    .filter(|&raw| raw < FIRST_REFERENCE)
                    .or_else(|| self.constants.int(raw).filter(|_| raw >= FIRST_REFERENCE))
            })
            .collect();
        let literal = |slot: usize| known.get(slot).copied().flatten();
        let type_names = database.types.iter().map(|t| t.name.as_str()).collect();
        let type_index = match by_name(0, 1, type_names) {
            Some(index) => Ok(index),
            // A variable reference is decided at run time.
            None => match literal(0) {
                Some(raw) => usize::try_from(raw).map_err(|_| raw),
                None => return,
            },
        };
        let Ok(type_index) = type_index else {
            self.push_for(
                Severity::Error,
                FindingCategory::DatabaseOutOfBounds,
                command,
                at(),
                format!("{db_name} type {} is negative", args[0]),
            );
            return;
        };
        let Some(db_type) = database.types.get(type_index) else {
            self.push_for(
                Severity::Error,
                FindingCategory::DatabaseOutOfBounds,
                command,
                at(),
                format!(
                    "{db_name} has no type {type_index} (it has {})",
                    database.types.len()
                ),
            );
            return;
        };
        let data_named =
            by_name(1, 2, db_type.data.iter().map(|d| d.name.as_str()).collect()).is_some();
        let field_named = by_name(
            2,
            3,
            db_type.fields.iter().map(|f| f.name.as_str()).collect(),
        )
        .is_some();
        let row_limit = if variable {
            VARIABLE_DB_MAX_ROWS.max(db_type.data.len())
        } else {
            db_type.data.len()
        };
        // A data or field of -1 reads a count, of -2 resets the type or row
        // and of -3 reads a name (`Databases::get`, `reset_database`): the
        // other index is not read.
        let special = |slot| matches!(literal(slot), Some(DB_COUNT | DB_RESET | DB_NAME));
        if special(1) || special(2) {
            return;
        }
        for (what, slot, named, limit) in [
            ("data", 1, data_named, row_limit),
            ("field", 2, field_named, db_type.fields.len()),
        ] {
            let Some(index) = literal(slot).filter(|_| !named) else {
                continue;
            };
            if index < 0 {
                self.push_for(
                    Severity::Warning,
                    FindingCategory::DatabaseOutOfBounds,
                    command,
                    at(),
                    format!(
                        "{db_name} type {type_index} {what} {index} is not one the interpreter reads (-1 counts, -2 resets, -3 names), it finds no cell"
                    ),
                );
            } else if usize::try_from(index).is_ok_and(|index| index >= limit) {
                self.push_for(
                    Severity::Error,
                    FindingCategory::DatabaseOutOfBounds,
                    command,
                    at(),
                    format!(
                        "{db_name} type {type_index} {what} {index} is out of range (limit {limit})"
                    ),
                );
            }
        }
    }

    // ---- 130 ---------------------------------------------------------------

    /// Command 130, `[target, x, y, map, flags, ..]`: a transfer to a map
    /// that is not in the game, or to a tile outside it.
    pub(crate) fn check_transfer(&mut self, command: &EventCommand, at: Locate<'_>) {
        const HALF_TILES: i32 = 0x01;
        let [target, x, y, map, ..] = command.int_args[..] else {
            self.push_for(
                Severity::Error,
                FindingCategory::InvalidFlag,
                command,
                at(),
                format!(
                    "transfer has {} arguments, it needs 4",
                    command.int_args.len()
                ),
            );
            return;
        };
        let flags = command.int_args.get(4).copied().unwrap_or(0);
        // The hero (-1) or the running event (-2), to a map given as a number.
        if !(-2..=-1).contains(&target) || map >= FIRST_REFERENCE || map == -1 {
            return;
        }
        let Some(&(width, height)) = u32::try_from(map)
            .ok()
            .and_then(|id| self.resources.map_sizes.get(&id))
        else {
            self.push_for(
                Severity::Error,
                FindingCategory::DanglingCall,
                command,
                at(),
                format!("transfer to map {map}, which is not in the game"),
            );
            return;
        };
        let unit = if flags & HALF_TILES != 0 { 2 } else { 1 };
        let inside = |raw: i32, len: u32| {
            raw >= FIRST_REFERENCE || u32::try_from(raw / unit).is_ok_and(|tile| tile < len)
        };
        if !inside(x, width) || !inside(y, height) {
            self.push_for(
                Severity::Warning,
                FindingCategory::DanglingCall,
                command,
                at(),
                format!("transfer to ({x}, {y}) is outside map {map} ({width} x {height})"),
            );
        }
    }

    // ---- control flow ------------------------------------------------------

    /// Branches (101..: choices, conditions) end with 499 and loops with 498,
    /// each at the depth of the command that opened it; `jump_to_case` and
    /// `loop_end` read the lists this way.
    pub(crate) fn check_balance(
        &mut self,
        commands: &[EventCommand],
        locate: &dyn Fn(usize) -> SourceLocation,
    ) {
        let mut open: Vec<(u32, u8, usize)> = Vec::new();
        for (index, command) in commands.iter().enumerate() {
            let (opcode, depth) = (command.command_type, command.branch_depth);
            if opcode == OPCODE_BLANK {
                continue;
            }
            // Blocks the list left without their end: this command is not
            // inside them and does not close them.
            while let Some(&(top, top_depth, opened)) = open.last() {
                let closes = depth == top_depth
                    && ((is_branch_opener(top)
                        && (is_branch_marker(opcode) || opcode == OPCODE_BRANCH_END))
                        || (is_loop_opener(top) && opcode == OPCODE_LOOP_END));
                if depth > top_depth || closes {
                    break;
                }
                open.pop();
                self.unclosed(commands, opened, locate);
            }
            if is_branch_opener(opcode) || is_loop_opener(opcode) {
                open.push((opcode, depth, index));
            } else if opcode == OPCODE_BRANCH_END || opcode == OPCODE_LOOP_END {
                if open.pop().is_none() {
                    self.push_for(
                        Severity::Error,
                        FindingCategory::UnclosedControlFlow,
                        command,
                        locate(index),
                        format!("{opcode} ends nothing that is open at its depth"),
                    );
                }
            } else if is_branch_marker(opcode) && open.last().is_none_or(|top| top.1 != depth) {
                self.push_for(
                    Severity::Error,
                    FindingCategory::UnclosedControlFlow,
                    command,
                    locate(index),
                    format!("case marker {opcode} is outside a branch"),
                );
            }
        }
        while let Some((_, _, opened)) = open.pop() {
            self.unclosed(commands, opened, locate);
        }
    }

    pub(crate) fn unclosed(
        &mut self,
        commands: &[EventCommand],
        opened: usize,
        locate: &dyn Fn(usize) -> SourceLocation,
    ) {
        let command = &commands[opened];
        let end = if is_loop_opener(command.command_type) {
            OPCODE_LOOP_END
        } else {
            OPCODE_BRANCH_END
        };
        self.push_for(
            Severity::Error,
            FindingCategory::UnclosedControlFlow,
            command,
            locate(opened),
            format!("{} is never closed by a {end}", command.command_type),
        );
    }

    /// Commands that follow an abort (172), a return to the title (174) or
    /// the end of the game (175) in the same block, up to a label (212),
    /// which a jump can reach.
    pub(crate) fn check_dead_code(
        &mut self,
        commands: &[EventCommand],
        locate: &dyn Fn(usize) -> SourceLocation,
    ) {
        for (index, command) in commands.iter().enumerate() {
            if !matches!(
                command.command_type,
                OPCODE_ABORT | OPCODE_RETURN_TO_TITLE | OPCODE_END_GAME
            ) {
                continue;
            }
            let dead = commands[index + 1..]
                .iter()
                .enumerate()
                .take_while(|(_, next)| {
                    next.branch_depth >= command.branch_depth && next.command_type != OPCODE_LABEL
                })
                .find(|(_, next)| !matches!(next.command_type, OPCODE_BLANK | OPCODE_COMMENT));
            if let Some((offset, next)) = dead {
                self.push_for(
                    Severity::Info,
                    FindingCategory::DeadCode,
                    next,
                    locate(index + 1 + offset),
                    format!(
                        "command {} can never run after the {} at line {index}",
                        next.command_type, command.command_type
                    ),
                );
            }
        }
    }
}
