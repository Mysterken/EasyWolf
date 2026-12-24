//! Static bytecode and asset linter: walks every command of every map page
//! and common event without running a tick, and checks what the data alone
//! can tell: opcodes the interpreter does not implement, variable
//! references and flags no editor writes, pictures, sounds and character
//! sheets that are not in the game folder, calls and transfers that name
//! nothing, database cells out of range and unbalanced branches or loops.
//!
//! ```text
//! cargo run -p wolf-tools --bin audit_game_static -- [--target sample|v200|v3|v3735|v300_utf8|v224|...]
//!     [--data-dir DIR] [--strict] [--verbose] [--interactions] [--corpus-profile] [--json FILE]
//! ```
//!
//! Exits with 1 when an error is found (or a warning, under `--strict`).
//! `--verbose` also lists the informational findings. `--interactions` also mines
//! which opcode follows which (`(A, B)` pairs of adjacent commands) and the
//! smallest and largest `int_args` / `str_args` counts per `(opcode, header)`.
//! `--corpus-profile` also mines anonymized distributions over every scanned list: the
//! `"A,B,C"` opcode triples, the observed `"opcode:header:int_len:str_len"` schemas and the
//! sub-mode histograms of commands 121, 122, 124, 150, 250 and 290 (counts only, never text or
//! names); with `--json FILE` they are written under `"corpus_profile"`. Line numbers are
//! the 0-based index in the command list, as the engine's own logs give
//! them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use wolf_core::audio::{BGM_LIST_TYPE, SE_LIST_TYPE, list_entry, map_music, parse_audio_spec};
use wolf_core::interpreter::{
    OPCODE_ABORT, OPCODE_AUDIO_LEGACY_DIALOG, OPCODE_BLANK, OPCODE_BRANCH_END, OPCODE_CALL,
    OPCODE_CALL_BY_NAME, OPCODE_CANCEL, OPCODE_CASE, OPCODE_CASE_402,
    OPCODE_CHANGE_TILE_PASSABILITY, OPCODE_CHANGE_TILESET, OPCODE_CHECKPOINT, OPCODE_CHOICES,
    OPCODE_CLEAR_DEBUG_TEXT, OPCODE_CLICK_MOVE, OPCODE_COMMENT, OPCODE_CONDITION, OPCODE_DATABASE,
    OPCODE_DB_DYNAMIC_ROW, OPCODE_DB_FILE_IO, OPCODE_DB_QUERY, OPCODE_DB_TEMP_EDIT,
    OPCODE_DEBUG_TEXT, OPCODE_EFFECT, OPCODE_ELSE, OPCODE_END_GAME, OPCODE_ERASE_EVENT,
    OPCODE_EVENTS_MOVE_OFF, OPCODE_EVENTS_MOVE_ON, OPCODE_EXECUTE_TRANSITION,
    OPCODE_FIRST_DISPATCHED, OPCODE_FORCE_CLOSE_CHOICE, OPCODE_FORCE_CLOSE_MESSAGE,
    OPCODE_JUMP_TO_LABEL, OPCODE_KEY_INPUT, OPCODE_KEY_PERMISSIONS, OPCODE_LABEL,
    OPCODE_LEGACY_COMMENT, OPCODE_LOOP, OPCODE_LOOP_BREAK, OPCODE_LOOP_CONTINUE, OPCODE_LOOP_COUNT,
    OPCODE_LOOP_END, OPCODE_MESSAGE, OPCODE_MOVE_ROUTE, OPCODE_NETWORK, OPCODE_OVERWRITE_MAP_CHIPS,
    OPCODE_PARTY, OPCODE_PICTURE, OPCODE_PLATFORM_EXT, OPCODE_PREPARE_TRANSITION, OPCODE_PRO_INIT,
    OPCODE_PRO_SKIP_MARKER, OPCODE_PRO_SYSTEM, OPCODE_READ_SAVE, OPCODE_RESERVE_EVENT,
    OPCODE_RESUME_NON_PIC, OPCODE_RETURN_TO_TITLE, OPCODE_SAVE_LOAD, OPCODE_SCREEN_SHAKE,
    OPCODE_SCREEN_TONE, OPCODE_SCROLL_SCREEN, OPCODE_SOUND, OPCODE_STOP_NON_PIC, OPCODE_STRING,
    OPCODE_STRING_CONDITION, OPCODE_TRANSFER, OPCODE_TRANSITION, OPCODE_VARIABLE,
    OPCODE_VARIABLE_PLUS, OPCODE_WAIT, OPCODE_WAIT_ROUTES, OPCODE_WRITE_SAVE,
};
use wolf_core::key_input::KeyInput;
use wolf_core::picture::{Anchor, BlendMode, picture_field};
use wolf_core::screen_position::SubMode;
use wolf_core::{Databases, VarRef, map_panorama};
use wolf_host::assets::{event_sheet_paths, load_databases};
use wolf_host::files::{data_path, join};
use wolf_host::open_dir_files;
use wolf_parsers::{
    EventCommand, WolfCommonEventData, WolfDatabase, WolfMap, WolfTileSet, WolfTileSetData,
};

use wolf_tools::verify_support::{
    Args, FileIndex, MapEntry, list_maps, map_chip_paths, resolve_target, write_json,
};

const USAGE: &str = "usage: audit_game_static [--target sample|v200|v3|v3735|v300_utf8|v224|...] \
                     [--data-dir DIR] [--strict] [--verbose] [--interactions] [--corpus-profile] \
                     [--json FILE]";

/// The most groups of equal findings the text report lists.
const MAX_GROUPS_PRINTED: usize = 60;

/// Command 140's kinds (header bits 4..8) and the system database type that
/// lists each kind's sounds (the interpreter's `SOUND_*` and `*_LIST_TYPE`).
const SOUND_BGM: i32 = 0;
const SOUND_BGS: i32 = 1;
const SOUND_SE: i32 = 2;
const BGS_LIST_TYPE: i32 = 2;
/// Command 140's row number meaning "none".
const SOUND_ROW_NONE: i32 = 0xFFFF;

/// Common events start at this reference, and the relative ones at the next.
const COMMON_EVENT_BASE: i32 = 500_000;
const RELATIVE_COMMON_EVENT_BASE: i32 = 600_000;
/// Command 250's data or field index meaning "count" in a read.
const DB_COUNT: i32 = -1;
/// Command 250's data or field index meaning "reset" in a write.
const DB_RESET: i32 = -2;
/// Command 250's field index meaning "the data row's name" in a read, and its
/// data index "the type's name".
const DB_NAME: i32 = -3;
/// The smallest variable reference; below it a number is a number.
const FIRST_REFERENCE: i32 = 1_000_000;

/// The variable database's rows are not bounded by the rows it stores
/// (`wolf_core::database::VARIABLE_DB_MAX_ROWS`).
const VARIABLE_DB_MAX_ROWS: usize = wolf_core::database::VARIABLE_DB_MAX_ROWS;

/// Whether the interpreter dispatches `opcode`.
fn is_known_opcode(opcode: u32) -> bool {
    // Every code below the first dispatched one is a silent no-op, not an unknown command.
    opcode < OPCODE_FIRST_DISPATCHED
        || matches!(
            opcode,
            OPCODE_BLANK
                | OPCODE_LEGACY_COMMENT
                | OPCODE_CHECKPOINT
                | OPCODE_MESSAGE
                | OPCODE_CHOICES
                | OPCODE_COMMENT
                | OPCODE_FORCE_CLOSE_CHOICE
                | OPCODE_FORCE_CLOSE_MESSAGE
                | OPCODE_DEBUG_TEXT
                | OPCODE_CLEAR_DEBUG_TEXT
                | OPCODE_CONDITION
                | OPCODE_STRING_CONDITION
                | OPCODE_VARIABLE
                | OPCODE_STRING
                | OPCODE_KEY_INPUT
                | OPCODE_VARIABLE_PLUS
                | OPCODE_KEY_PERMISSIONS
                | OPCODE_CLICK_MOVE
                | OPCODE_CHANGE_TILESET
                | OPCODE_TRANSFER
                | OPCODE_SOUND
                | OPCODE_PICTURE
                | OPCODE_SCREEN_TONE
                | OPCODE_AUDIO_LEGACY_DIALOG
                | OPCODE_TRANSITION
                | OPCODE_PREPARE_TRANSITION
                | OPCODE_EXECUTE_TRANSITION
                | OPCODE_LOOP
                | OPCODE_LOOP_BREAK
                | OPCODE_ABORT
                | OPCODE_ERASE_EVENT
                | OPCODE_RETURN_TO_TITLE
                | OPCODE_END_GAME
                | OPCODE_LOOP_CONTINUE
                | OPCODE_STOP_NON_PIC
                | OPCODE_RESUME_NON_PIC
                | OPCODE_LOOP_COUNT
                | OPCODE_WAIT
                | OPCODE_MOVE_ROUTE
                | OPCODE_WAIT_ROUTES
                | OPCODE_CALL
                | OPCODE_RESERVE_EVENT
                | OPCODE_LABEL
                | OPCODE_JUMP_TO_LABEL
                | OPCODE_SAVE_LOAD
                | OPCODE_READ_SAVE
                | OPCODE_WRITE_SAVE
                | OPCODE_EVENTS_MOVE_ON
                | OPCODE_EVENTS_MOVE_OFF
                | OPCODE_CHANGE_TILE_PASSABILITY
                | OPCODE_OVERWRITE_MAP_CHIPS
                | OPCODE_DATABASE
                | OPCODE_DB_FILE_IO
                | OPCODE_DB_DYNAMIC_ROW
                | OPCODE_DB_QUERY
                | OPCODE_DB_TEMP_EDIT
                | OPCODE_NETWORK
                | OPCODE_PARTY
                | OPCODE_SCREEN_SHAKE
                | OPCODE_SCROLL_SCREEN
                | OPCODE_EFFECT
                | OPCODE_CALL_BY_NAME
                | OPCODE_CASE
                | OPCODE_CASE_402
                | OPCODE_ELSE
                | OPCODE_CANCEL
                | OPCODE_LOOP_END
                | OPCODE_BRANCH_END
                | OPCODE_PRO_INIT
                | OPCODE_PRO_SYSTEM
                | OPCODE_PRO_SKIP_MARKER
                | OPCODE_PLATFORM_EXT
        )
}

// ---------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum FindingCategory {
    UnknownOpcode,
    InvalidFlag,
    MissingAsset,
    DanglingCall,
    DatabaseOutOfBounds,
    InvalidVariableRef,
    /// A multi-mode command (122, 123, 124, 150, 250, 290) whose sub-mode,
    /// field or kind the interpreter does not model.
    UnmodeledSubMode,
    UnclosedControlFlow,
    DeadCode,
}

#[derive(Debug, Clone, serde::Serialize)]
pub enum SourceLocation {
    Map {
        map_id: u32,
        map_name: String,
        event_id: u32,
        event_name: String,
        page_index: usize,
        line_number: usize,
    },
    CommonEvent {
        event_id: u32,
        event_name: String,
        line_number: usize,
    },
    Database {
        db_type: String,
        type_id: u32,
        data_id: u32,
        field_id: u32,
    },
    System {
        file: String,
    },
}

impl SourceLocation {
    fn describe(&self) -> String {
        match self {
            Self::Map {
                map_id,
                map_name,
                event_id,
                event_name,
                page_index,
                line_number,
            } => {
                // A map file the tree does not list has no ID.
                let id = if *map_id == u32::MAX {
                    String::new()
                } else {
                    format!("{map_id} ")
                };
                format!(
                    "Map {id}{map_name:?} event {event_id} {event_name:?} page {page_index} line {line_number}"
                )
            }
            Self::CommonEvent {
                event_id,
                event_name,
                line_number,
            } => format!("CE {event_id} {event_name:?} line {line_number}"),
            Self::Database {
                db_type,
                type_id,
                data_id,
                field_id,
            } => format!("{db_type} type {type_id} data {data_id} field {field_id}"),
            Self::System { file } => file.clone(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Finding {
    pub severity: Severity,
    pub category: FindingCategory,
    pub location: SourceLocation,
    pub message: String,
    pub context: Option<String>,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct StaticAuditReport {
    pub target_name: String,
    pub total_maps: usize,
    /// Map events and common events.
    pub total_events: usize,
    pub total_pages: usize,
    pub total_commands: usize,
    pub total_assets_checked: usize,
    pub findings: Vec<Finding>,
    pub duration_ms: u64,
    /// Mined under `--interactions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interactions: Option<Interactions>,
    /// Mined under `--corpus-profile`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corpus_profile: Option<CorpusProfile>,
}

/// What `--corpus-profile` mines across the corpus: anonymized counts only.
#[derive(Debug, Default, serde::Serialize)]
pub struct CorpusProfile {
    /// How often commands `A`, `B`, `C` are adjacent in one list, as `"A,B,C"` keys.
    pub triples: BTreeMap<String, u64>,
    /// How often each `"{opcode}:{header_hex}:{int_len}:{str_len}"` schema was seen.
    pub schemas: BTreeMap<String, u64>,
    /// Per opcode (`"121"`, `"122"`, `"124"`, `"150"`, `"250"`, `"290"`), how often each
    /// flag or sub-mode value was seen.
    pub submodes: BTreeMap<String, BTreeMap<String, u64>>,
}

impl CorpusProfile {
    /// The sub-mode key of `command`, if it is one of the commands profiled and has the
    /// argument: 121 `int_args[3]`, 122 `int_args[1] & 0x40F0F`, 124 `"{header:#x}:{field}"`,
    /// 150 `int_args[0] & 0x0F00_00FF`, 250 `int_args[3]`, 290 `int_args[0]`.
    fn submode(command: &EventCommand) -> Option<String> {
        let args = &command.int_args;
        match command.command_type {
            121 | 250 => args.get(3).map(|flags| format!("{flags:#x}")),
            122 => args.get(1).map(|flags| format!("{:#x}", flags & 0x40F0F)),
            124 => Some(format!("{:#x}:{}", args.get(1)?, args.get(3)?)),
            150 => args
                .first()
                .map(|flags| format!("{:#x}", flags & 0x0F00_00FF)),
            290 => args.first().map(|flags| format!("{flags:#x}")),
            _ => None,
        }
    }

    fn observe_list(&mut self, commands: &[EventCommand]) {
        for triple in commands.windows(3) {
            let key = format!(
                "{},{},{}",
                triple[0].command_type, triple[1].command_type, triple[2].command_type
            );
            *self.triples.entry(key).or_insert(0) += 1;
        }
        for command in commands {
            let header = match Interactions::header(command) {
                Some(header) => format!("{header:#x}"),
                None => "-".to_owned(),
            };
            let key = format!(
                "{}:{header}:{}:{}",
                command.command_type,
                command.int_args.len(),
                command.str_args.len()
            );
            *self.schemas.entry(key).or_insert(0) += 1;
            if let Some(mode) = Self::submode(command) {
                *self
                    .submodes
                    .entry(command.command_type.to_string())
                    .or_default()
                    .entry(mode)
                    .or_insert(0) += 1;
            }
        }
    }

    fn print(&self) {
        let submodes: usize = self.submodes.values().map(BTreeMap::len).sum();
        println!(
            "-- corpus profile: {} opcode triples, {} schemas, {submodes} sub-mode values --",
            self.triples.len(),
            self.schemas.len()
        );
    }
}

/// What `--interactions` mines across the corpus.
#[derive(Debug, Default, serde::Serialize)]
pub struct Interactions {
    /// How often command `B` directly follows command `A` in one list, as
    /// `"A,B"` keys.
    pub pairs: BTreeMap<String, usize>,
    /// The fewest and most arguments each `(opcode, header)` came with.
    pub arities: BTreeMap<String, ArityRange>,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct ArityRange {
    pub count: usize,
    pub min_int_args: usize,
    pub max_int_args: usize,
    pub min_str_args: usize,
    pub max_str_args: usize,
}

impl Interactions {
    /// The header of a command: the flags word, which is the second argument
    /// of the variable commands (121..=124) and the first of the others.
    fn header(command: &EventCommand) -> Option<i32> {
        let slot = usize::from((121..=124).contains(&command.command_type));
        command.int_args.get(slot).copied()
    }

    fn observe_list(&mut self, commands: &[EventCommand]) {
        for pair in commands.windows(2) {
            let key = format!("{},{}", pair[0].command_type, pair[1].command_type);
            *self.pairs.entry(key).or_insert(0) += 1;
        }
        for command in commands {
            let key = match Self::header(command) {
                Some(header) => format!("{}:{header:#x}", command.command_type),
                None => format!("{}:-", command.command_type),
            };
            let (ints, strs) = (command.int_args.len(), command.str_args.len());
            self.arities
                .entry(key)
                .and_modify(|range| {
                    range.count += 1;
                    range.min_int_args = range.min_int_args.min(ints);
                    range.max_int_args = range.max_int_args.max(ints);
                    range.min_str_args = range.min_str_args.min(strs);
                    range.max_str_args = range.max_str_args.max(strs);
                })
                .or_insert(ArityRange {
                    count: 1,
                    min_int_args: ints,
                    max_int_args: ints,
                    min_str_args: strs,
                    max_str_args: strs,
                });
        }
    }

    fn print(&self) {
        let mut pairs: Vec<_> = self.pairs.iter().collect();
        pairs.sort_by_key(|&(key, count)| (std::cmp::Reverse(*count), key.clone()));
        println!(
            "-- {} opcode pairs (A,B: count), most common first --",
            pairs.len()
        );
        for (key, count) in pairs.iter().take(MAX_GROUPS_PRINTED) {
            println!("  {key}: {count}");
        }
        println!("-- int/str argument counts per opcode:header --");
        for (key, range) in &self.arities {
            println!(
                "  {key}: x{} int {}..={} str {}..={}",
                range.count,
                range.min_int_args,
                range.max_int_args,
                range.min_str_args,
                range.max_str_args
            );
        }
    }
}

impl StaticAuditReport {
    fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    }

    /// 1 on an error, or on a warning when `strict`.
    fn exit_code(&self, strict: bool) -> u8 {
        let failed =
            self.count(Severity::Error) > 0 || (strict && self.count(Severity::Warning) > 0);
        u8::from(failed)
    }

    fn print(&self, verbose: bool) {
        println!(
            "== audit_game_static: {} ==\n{} maps, {} events, {} pages, {} commands, {} assets checked in {} ms",
            self.target_name,
            self.total_maps,
            self.total_events,
            self.total_pages,
            self.total_commands,
            self.total_assets_checked,
            self.duration_ms
        );
        // Equal findings from many places are listed once, with the first
        // place and how often they came.
        let mut groups: BTreeMap<_, (usize, &Finding)> = BTreeMap::new();
        for finding in &self.findings {
            if finding.severity == Severity::Info && !verbose {
                continue;
            }
            let key = (
                std::cmp::Reverse(finding.severity),
                format!("{:?}", finding.category),
                finding.message.clone(),
            );
            groups.entry(key).or_insert((0, finding)).0 += 1;
        }
        for ((severity, category, message), (count, first)) in
            groups.iter().take(MAX_GROUPS_PRINTED)
        {
            let times = if *count > 1 {
                format!(" (x{count})")
            } else {
                String::new()
            };
            println!(
                "[{:?}] {category}: {message}{times}\n        at {}",
                severity.0,
                first.location.describe()
            );
        }
        if groups.len() > MAX_GROUPS_PRINTED {
            println!(
                "... {} more kinds of finding (--json lists all)",
                groups.len() - MAX_GROUPS_PRINTED
            );
        }
        println!(
            "{} errors, {} warnings, {} info",
            self.count(Severity::Error),
            self.count(Severity::Warning),
            self.count(Severity::Info)
        );
    }
}

// ---------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------

/// The game's data the commands refer to.
struct Resources<'a> {
    index: &'a FileIndex,
    databases: &'a Databases,
    /// The IDs of the common events, and the names command 300 can call.
    common_ids: HashSet<u32>,
    common_names: HashSet<String>,
    /// Every map's size in tiles, by map ID.
    map_sizes: HashMap<u32, (u32, u32)>,
}

/// Where a list of commands belongs.
struct Place<'a> {
    /// The IDs of the events on the map the list belongs to; `None` in a
    /// common event, whose 210 target depends on who calls it.
    map_events: Option<&'a HashSet<u32>>,
}

type Locate<'l> = &'l dyn Fn() -> SourceLocation;

struct Checker<'a> {
    resources: &'a Resources<'a>,
    findings: Vec<Finding>,
    commands: usize,
    assets: usize,
    /// What the common self variables hold at the command being checked.
    constants: ConstScope,
    /// Mined while checking, under `--interactions`.
    interactions: Option<Interactions>,
    /// Mined while checking, under `--corpus-profile`.
    corpus_profile: Option<CorpusProfile>,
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
struct ConstScope {
    ints: HashMap<i32, i32>,
    strings: HashMap<i32, String>,
}

impl ConstScope {
    /// Command 121 flags this follows: all but the plain integer forms make
    /// the value unknown.
    const UNTRACKED_FLAGS: i32 = 0x01 | 0x02 | 0x10 | 0x20 | 0x40 | 0x0001_0000;
    const A_LITERAL: i32 = 0x04;
    const B_LITERAL: i32 = 0x08;

    fn clear(&mut self) {
        self.ints.clear();
        self.strings.clear();
    }

    fn slot(raw: i32) -> Option<i32> {
        match VarRef::decode(raw) {
            VarRef::CommonSelf(slot) => i32::try_from(slot).ok(),
            _ => None,
        }
    }

    /// The number `raw` stands for: a literal, or a `CSelf` set to one.
    fn int(&self, raw: i32) -> Option<i32> {
        if raw < FIRST_REFERENCE {
            return Some(raw);
        }
        self.ints.get(&Self::slot(raw)?).copied()
    }

    /// `text` with each `\cself[k]` replaced by what `CSelf[k]` holds; `None`
    /// when `text` has another value code, or a `CSelf` that is not known.
    fn expand(&self, text: &str) -> Option<String> {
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
    fn observe(&mut self, command: &EventCommand) {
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
    fn observe_variable(&mut self, command: &EventCommand) {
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
    fn fold(&self, a: i32, b: i32, flags: i32) -> Option<i32> {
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
    fn observe_string(&mut self, command: &EventCommand) {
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
fn has_value_code(text: &str) -> bool {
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

fn is_branch_opener(opcode: u32) -> bool {
    matches!(
        opcode,
        OPCODE_CHOICES | OPCODE_CONDITION | OPCODE_STRING_CONDITION
    )
}

fn is_loop_opener(opcode: u32) -> bool {
    matches!(opcode, OPCODE_LOOP | OPCODE_LOOP_COUNT)
}

fn is_branch_marker(opcode: u32) -> bool {
    matches!(
        opcode,
        OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL
    )
}

// ---------------------------------------------------------------------------
// Sub-modes of the multi-mode commands
// ---------------------------------------------------------------------------

/// Command 122's operation bits (the interpreter's `STRING_OPERATION`) and the
/// operations `apply_string_operation` runs: `=`, `+=`, copy and cut the first
/// line, cut the first and the last character, load file, save file, remove
/// all, replace, cut up to, cut after, special command, list folder, load
/// encrypted file, regex replace, regex extract all, remove special characters
/// (`0x40000`), cut source up to (`0x40300`) and regex extract one (`0x40600`).
const STRING_OPERATION_MASK: i32 = 0x40F00;
const STRING_OPERATIONS: [i32; 20] = [
    0x0, 0x100, 0x200, 0x300, 0x400, 0x40100, 0x500, 0x600, 0x800, 0x900, 0xA00, 0xB00, 0x40200,
    0x700, 0xE00, 0x40400, 0x40500, 0x4_0000, 0x4_0300, 0x4_0600,
];
/// Command 122's source 3, keyboard input: only `=` and `+=` open it.
const STRING_SOURCE_KEYBOARD: i32 = 3;
/// Command 123's flag bits the decoder reads (`key_input::KNOWN_FLAGS`).
const KEY_INPUT_KNOWN_FLAGS: i32 = 0xF_1FFF;
/// Command 124's last assignment operator (angle, sin, cos and sqrt are 9..=12).
const INFO_LAST_ASSIGN: i32 = 12;
/// Command 124's map-position sub-modes that read a tile.
const INFO_TILE_SUB_MODES: std::ops::RangeInclusive<i32> = 0..=10;
/// Command 124's map-position sub-modes that read the picture at a screen pixel.
const INFO_PICTURE_AT_SUB_MODES: std::ops::RangeInclusive<i32> = 0x9c..=0x9d;
/// Command 290's targets (header bits 0..4).
const EFFECT_TARGET_PICTURE: i32 = 0;
const EFFECT_TARGET_CHARACTER: i32 = 1;
const EFFECT_TARGET_MAP: i32 = 2;
const EFFECT_TARGET_SCREEN: i32 = 3;

/// What the interpreter cannot decode of a multi-mode command.
#[derive(Default)]
struct Issues(Vec<(Severity, String)>);

impl Issues {
    /// A form the interpreter skips.
    fn skipped(&mut self, message: impl std::fmt::Display) {
        self.0.push((
            Severity::Warning,
            format!("{message}; the interpreter skips the command"),
        ));
    }

    /// A form the interpreter accepts without modelling it.
    fn accepted(&mut self, message: String) {
        self.0.push((Severity::Info, message));
    }

    /// Whether `args` is shorter than `needed`, which Game.exe reads as zeroes and goes on
    /// (an informational finding, not a skip).
    fn short(&mut self, what: &str, args: &[i32], needed: usize) -> bool {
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
    fn lacks(&mut self, what: &str, args: &[i32], needed: usize) -> bool {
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
fn submode_issues(command: &EventCommand) -> Vec<(Severity, String)> {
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
fn scroll_issues(args: &[i32], issues: &mut Issues) {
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
fn string_issues(args: &[i32], issues: &mut Issues) {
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
            issues.lacks("string operation from a variable", args, 3);
        }
        other => issues.skipped(format!(
            "string source {other} is none of literal, variable, variable named by and keyboard"
        )),
    }
}

/// Command 123, `[dest, flags, ..]`: the decoder's refusals, told apart.
fn key_input_issues(args: &[i32], issues: &mut Issues) {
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
fn info_issues(args: &[i32], issues: &mut Issues) {
    if issues.lacks("information read", args, 2) {
        return;
    }
    // Game.exe ignores the header bits it does not read, and a missing field
    // argument reads as 0 with the assignment still run: neither is a skip.
    let header = args[1];
    let source = (header >> 12) & 0x0F;
    // Game.exe's handler writes nothing for the other sources.
    if !(1..=4).contains(&source) {
        return;
    }
    let assign = (header >> 8) & 0x0F;
    if assign > INFO_LAST_ASSIGN {
        issues.skipped(format!(
            "information assignment operator {assign} is past the thirteen"
        ));
    }
    // Character and system fields are all answered. The map sub-mode is in
    // the header; a picture's field is read as written, so a reference to a
    // variable is not a field number and is left to run time.
    match source {
        1 => {
            issues.short("character read", args, 4);
        }
        3 => {
            issues.short("system information read", args, 3);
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
fn picture_issues(args: &[i32], issues: &mut Issues) {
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
fn database_issues(args: &[i32], issues: &mut Issues) {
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
fn effect_issues(args: &[i32], issues: &mut Issues) {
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

impl<'a> Checker<'a> {
    fn new(resources: &'a Resources<'a>) -> Self {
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

    fn push(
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
    fn push_for(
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
    fn check_list(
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

    fn check_command(&mut self, command: &EventCommand, place: &Place<'_>, at: Locate<'_>) {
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
    fn exists(&mut self, candidates: &[String]) -> bool {
        self.assets += 1;
        self.resources.index.contains_any(candidates)
    }

    // ---- 121 ---------------------------------------------------------------

    /// Command 121, `[dest, a, b, flags, (count)]` (the interpreter's
    /// `apply_variable_operation`). The editor pads the list with zeroes, which
    /// are a count only when the range flag says so.
    fn check_variable(&mut self, command: &EventCommand, at: Locate<'_>) {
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
    fn check_reference(
        &mut self,
        command: &EventCommand,
        raw: i32,
        must_be_variable: bool,
        at: Locate<'_>,
    ) {
        let databases = &self.resources.databases;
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
    fn check_picture(&mut self, command: &EventCommand, at: Locate<'_>) {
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
    fn check_sound(&mut self, command: &EventCommand, at: Locate<'_>) {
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
    fn check_call(&mut self, command: &EventCommand, place: &Place<'_>, at: Locate<'_>) {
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
    fn check_database(&mut self, command: &EventCommand, at: Locate<'_>) {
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
    fn check_transfer(&mut self, command: &EventCommand, at: Locate<'_>) {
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
    fn check_balance(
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

    fn unclosed(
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
    fn check_dead_code(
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

/// Why cell `(type_index, data_index, field_index)` of `database` is not
/// there, if it is not.
fn cell_problem(
    database: Option<&WolfDatabase>,
    variable: bool,
    type_index: usize,
    data_index: usize,
    field_index: usize,
) -> Option<String> {
    let Some(database) = database else {
        return Some("the database is not in the game".to_owned());
    };
    let Some(db_type) = database.types.get(type_index) else {
        return Some(format!("it has {} types", database.types.len()));
    };
    let row_limit = if variable {
        VARIABLE_DB_MAX_ROWS.max(db_type.data.len())
    } else {
        db_type.data.len()
    };
    if data_index >= row_limit {
        return Some(format!("the type has {row_limit} rows"));
    }
    (field_index >= db_type.fields.len())
        .then(|| format!("the type has {} fields", db_type.fields.len()))
}

// ---------------------------------------------------------------------------
// The game
// ---------------------------------------------------------------------------

/// A map file read, or why it was not.
struct LoadedMap {
    entry: MapEntry,
    map: WolfMap,
}

/// The images of tileset `index` (base and autotiles), as the engine
/// resolves them: relative to the `Data` folder, then inside `MapChip/`.
fn check_tileset(checker: &mut Checker<'_>, index: usize, tileset: &WolfTileSet) {
    let file = "BasicData/TileSetData.dat";
    let named = std::iter::once(&tileset.base_tileset_file)
        .chain(&tileset.auto_tile_files)
        .map(|name| name.as_str())
        .filter(|name| !name.is_empty());
    for name in named {
        if !checker.exists(&map_chip_paths(name)) {
            checker.push(
                Severity::Error,
                FindingCategory::MissingAsset,
                SourceLocation::System {
                    file: file.to_owned(),
                },
                format!("tileset {index} image {name:?} not found"),
            );
        }
    }
}

/// The sound lists of the system database name files too.
fn check_sound_lists(checker: &mut Checker<'_>) {
    let Some(system) = checker.resources.databases.system.as_ref() else {
        return;
    };
    for (list, folder, db_type) in [
        (BGM_LIST_TYPE, "BGM", "SystemDB"),
        (BGS_LIST_TYPE, "BGS", "SystemDB"),
        (SE_LIST_TYPE, "SE", "SystemDB"),
    ] {
        let Some(sounds) = usize::try_from(list).ok().and_then(|t| system.types.get(t)) else {
            continue;
        };
        for row in 0..sounds.data.len() {
            let Some(file) = sounds.get_string(row, 0).filter(|file| !file.is_empty()) else {
                continue;
            };
            let spec = parse_audio_spec(file).map_or_else(|| file.to_owned(), |spec| spec.file);
            if !checker.exists(&[data_path(&spec), join(folder, &spec)]) {
                checker.push(
                    Severity::Warning,
                    FindingCategory::MissingAsset,
                    SourceLocation::Database {
                        db_type: db_type.to_owned(),
                        type_id: u32::try_from(list).unwrap_or(0),
                        data_id: u32::try_from(row).unwrap_or(0),
                        field_id: 0,
                    },
                    format!("{folder} list file {spec:?} not found"),
                );
            }
        }
    }
}

fn audit(
    label: &str,
    data_dir: &std::path::Path,
    mine_interactions: bool,
    mine_corpus_profile: bool,
) -> Result<StaticAuditReport, String> {
    let started = Instant::now();
    let files = open_dir_files(data_dir);
    let index = FileIndex::build(files.as_ref());
    let databases = load_databases(files.as_ref());
    let mut report = StaticAuditReport {
        target_name: label.to_owned(),
        ..StaticAuditReport::default()
    };
    let system_file = |file: &str| SourceLocation::System {
        file: file.to_owned(),
    };

    // The common events.
    let common = ["BasicData/CommonEvent.dat", "CommonEvent.dat"]
        .iter()
        .find_map(|path| files.read(path))
        .ok_or("CommonEvent.dat not found")?;
    let common = WolfCommonEventData::from_bytes(&common)
        .map_err(|error| format!("CommonEvent.dat: {error}"))?;

    // Every map is read first: transfers are checked against all of them.
    let entries = list_maps(&files, &index, databases.system.as_deref());
    let mut maps = Vec::new();
    let mut unreadable = Vec::new();
    for entry in entries {
        match files
            .read(&entry.path)
            .ok_or_else(|| "file missing".to_owned())
            .and_then(|bytes| WolfMap::from_bytes(&bytes).map_err(|error| error.to_string()))
        {
            Ok(map) => maps.push(LoadedMap { entry, map }),
            Err(error) => unreadable.push((entry.path, error)),
        }
    }
    let map_sizes = maps
        .iter()
        .filter_map(|loaded| Some((loaded.entry.id?, (loaded.map.width, loaded.map.height))))
        .collect();
    let resources = Resources {
        index: &index,
        databases: &databases,
        common_ids: common.events.iter().map(|event| event.id).collect(),
        common_names: common
            .events
            .iter()
            .map(|event| event.name.as_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        map_sizes,
    };
    let mut checker = Checker::new(&resources);
    if mine_interactions {
        checker.interactions = Some(Interactions::default());
    }
    if mine_corpus_profile {
        checker.corpus_profile = Some(CorpusProfile::default());
    }
    for (path, error) in unreadable {
        checker.push(
            Severity::Error,
            FindingCategory::MissingAsset,
            system_file(&path),
            format!("map cannot be read: {error}"),
        );
    }
    check_sound_lists(&mut checker);

    for event in &common.events {
        report.total_events += 1;
        let (id, name) = (event.id, event.name.as_str().to_owned());
        checker.check_list(&event.commands, &Place { map_events: None }, &|line| {
            SourceLocation::CommonEvent {
                event_id: id,
                event_name: name.clone(),
                line_number: line,
            }
        });
    }

    let tilesets = ["BasicData/TileSetData.dat", "TileSetData.dat"]
        .iter()
        .find_map(|path| files.read(path))
        .and_then(|bytes| WolfTileSetData::from_bytes(&bytes).ok());
    let mut tilesets_checked = HashSet::new();
    for loaded in &maps {
        let LoadedMap { entry, map } = loaded;
        report.total_maps += 1;
        let map_id = entry.id.unwrap_or(u32::MAX);
        let map_name = if map.name.as_str().is_empty() {
            entry.path.clone()
        } else {
            map.name.as_str().to_owned()
        };
        let map_location = || SourceLocation::Map {
            map_id,
            map_name: map_name.clone(),
            event_id: 0,
            event_name: String::new(),
            page_index: 0,
            line_number: 0,
        };

        // The map's tileset, background music and panorama.
        let tileset_id = map.tileset_id as usize;
        match tilesets.as_ref().map(|data| data.tilesets.get(tileset_id)) {
            Some(Some(tileset)) => {
                if tilesets_checked.insert(tileset_id) {
                    check_tileset(&mut checker, tileset_id, tileset);
                }
            }
            Some(None) => checker.push(
                Severity::Error,
                FindingCategory::MissingAsset,
                map_location(),
                format!("tileset {tileset_id} is not in TileSetData.dat"),
            ),
            None => {}
        }
        if let Some(id) = entry.id {
            if let Some(music) = map_music(&databases, id)
                && !checker.exists(&[data_path(&music.file), join("BGM", &music.file)])
            {
                checker.push(
                    Severity::Error,
                    FindingCategory::MissingAsset,
                    map_location(),
                    format!("map music {:?} not found", music.file),
                );
            }
            if let Some(Some(panorama)) = map_panorama(&databases, id)
                && !panorama.file.is_empty()
                && !checker.exists(&[data_path(&panorama.file)])
            {
                checker.push(
                    Severity::Error,
                    FindingCategory::MissingAsset,
                    map_location(),
                    format!("panorama {:?} not found", panorama.file),
                );
            }
        }

        let event_ids: HashSet<u32> = map.events.iter().map(|event| event.id).collect();
        let place = Place {
            map_events: Some(&event_ids),
        };
        for event in &map.events {
            report.total_events += 1;
            for (page_index, page) in event.pages.iter().enumerate() {
                report.total_pages += 1;
                let location = |line: usize| SourceLocation::Map {
                    map_id,
                    map_name: map_name.clone(),
                    event_id: event.id,
                    event_name: event.name.as_str().to_owned(),
                    page_index,
                    line_number: line,
                };
                let sheet = page.graphic_name.as_str();
                if !sheet.is_empty() && !checker.exists(&event_sheet_paths(sheet)) {
                    checker.push(
                        Severity::Error,
                        FindingCategory::MissingAsset,
                        location(0),
                        format!("character sheet {sheet:?} not found"),
                    );
                }
                checker.check_list(&page.commands, &place, &location);
            }
        }
    }

    report.total_commands = checker.commands;
    report.total_assets_checked = checker.assets;
    report.findings = checker.findings;
    report.interactions = checker.interactions;
    report.corpus_profile = checker.corpus_profile;
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(report)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = Args::parse(
        &args,
        &["--target", "--data-dir", "--json"],
        &[
            "--strict",
            "--verbose",
            "--interactions",
            "--corpus-profile",
        ],
        USAGE,
    );
    let target = parsed.and_then(|parsed| resolve_target(&parsed, USAGE).map(|t| (parsed, t)));
    let (args, target) = match target {
        Ok(pair) => pair,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let report = match audit(
        &target.label,
        &target.data_dir,
        args.has("--interactions"),
        args.has("--corpus-profile"),
    ) {
        Ok(report) => report,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    report.print(args.has("--verbose"));
    if let Some(interactions) = &report.interactions {
        interactions.print();
    }
    if let Some(profile) = &report.corpus_profile {
        profile.print();
    }
    if let Some(file) = args.value("--json")
        && let Err(why) = write_json(&PathBuf::from(file), &report)
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    ExitCode::from(report.exit_code(args.has("--strict")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_parsers::database::DbValueIndex;
    use wolf_parsers::{DbDataEntry, DbFieldSchema, DbType, WolfString};

    fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: opcode,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    fn with_text(mut command: EventCommand, text: &str) -> EventCommand {
        command.str_args.push(WolfString::new(text));
        command
    }

    fn at(depth: u8, mut command: EventCommand) -> EventCommand {
        command.branch_depth = depth;
        command
    }

    /// A database of one type with two rows and two fields.
    fn database() -> WolfDatabase {
        let field = |name: &str, slot| DbFieldSchema {
            name: WolfString::new(name),
            field_type: 0,
            unknown1: WolfString::default(),
            string_args: Vec::new(),
            int_args: Vec::new(),
            default_value: 0,
            value_index: DbValueIndex::Int(slot),
        };
        let row = |name: &str| DbDataEntry {
            name: WolfString::new(name),
            int_values: vec![0, 0],
            string_values: Vec::new(),
        };
        WolfDatabase {
            is_utf8: false,
            types: vec![DbType {
                name: WolfString::new("Items"),
                description: WolfString::default(),
                fields: vec![field("Price", 0), field("Stock", 1)],
                data: vec![row("Stone"), row("Herb")],
                name_source: 0,
                index_infos: Vec::new(),
            }],
        }
    }

    /// Findings for `commands` in a game with `files`, the common events 3
    /// and "Heal", the map events 1 and 2, map 5 (10 x 8) and the test
    /// database as the user and variable databases.
    fn run(files: &[&str], commands: &[EventCommand]) -> Vec<Finding> {
        let index = FileIndex::from_paths(files.iter().map(|path| path.to_string()));
        let databases = Databases::new(Some(database()), Some(database()), None);
        let resources = Resources {
            index: &index,
            databases: &databases,
            common_ids: HashSet::from([3]),
            common_names: HashSet::from(["Heal".to_owned()]),
            map_sizes: HashMap::from([(5, (10, 8))]),
        };
        let events = HashSet::from([1, 2]);
        let mut checker = Checker::new(&resources);
        checker.check_list(
            commands,
            &Place {
                map_events: Some(&events),
            },
            &|line| SourceLocation::System {
                file: format!("line {line}"),
            },
        );
        checker.findings
    }

    fn categories(findings: &[Finding]) -> Vec<(Severity, FindingCategory)> {
        findings
            .iter()
            .map(|finding| (finding.severity, finding.category.clone()))
            .collect()
    }

    #[test]
    fn an_opcode_the_interpreter_lacks_is_an_error() {
        let findings = run(&[], &[command(9999, &[1])]);
        assert_eq!(
            categories(&findings),
            [(Severity::Error, FindingCategory::UnknownOpcode)]
        );
        assert!(run(&[], &[command(OPCODE_WAIT, &[1])]).is_empty());
    }

    #[test]
    fn a_stray_code_below_101_is_not_an_unknown_opcode() {
        let findings = run(
            &[],
            &[command(13, &[]), command(29, &[]), command(49, &[1])],
        );
        assert!(findings.is_empty(), "{:?}", categories(&findings));
    }

    #[test]
    fn the_pro_and_platform_extension_opcodes_are_known() {
        for opcode in [1000, 1002, 10001] {
            assert!(is_known_opcode(opcode), "{opcode}");
            assert!(run(&[], &[command(opcode, &[])]).is_empty(), "{opcode}");
        }
    }

    #[test]
    fn the_picture_color_fields_are_modelled_reads() {
        for field in 27..=29 {
            let found = run(&[], &[command(124, &[2_000_001, 0x4000, 1, field])]);
            assert!(found.is_empty(), "{field}: {found:?}");
        }
        let past = run(&[], &[command(124, &[2_000_001, 0x4000, 1, 36])]);
        assert_eq!(categories(&past), [UNMODELED]);
    }

    #[test]
    fn modelled_picture_and_character_effect_types_raise_no_finding() {
        let effect = |header: i32| command(290, &[header, 10, 1, 1, 0, 0, 0]);
        // Picture types 11..=14, 21..=27 (filters and resets), character opacity (type 4).
        for header in [
            0xB0, 0xC0, 0xD0, 0xE0, 0x150, 0x160, 0x170, 0x180, 0x190, 0x1A0, 0x1B0, 0x41,
        ] {
            assert!(run(&[], &[effect(header)]).is_empty(), "{header:#x}");
        }
        // Picture 17 and 20 stay accepted without being modelled; so does character 5.
        for header in [0x110, 0x140, 0x51] {
            assert_eq!(
                categories(&run(&[], &[effect(header)])),
                [ACCEPTED],
                "{header:#x}"
            );
        }
        // Character opacity needs five arguments.
        let short = command(290, &[0x41, 10, 1, 1]);
        assert_eq!(categories(&run(&[], &[short])), [UNMODELED]);
    }

    const UNMODELED: (Severity, FindingCategory) =
        (Severity::Warning, FindingCategory::UnmodeledSubMode);
    const ACCEPTED: (Severity, FindingCategory) =
        (Severity::Info, FindingCategory::UnmodeledSubMode);

    #[test]
    fn string_operations_must_be_ones_the_interpreter_runs() {
        // = from a literal, += from a variable, regex replace, keyboard =, and the
        // remove-special-characters, cut-source-up-to and regex-extract-one forms.
        for flags in [0, 0x101, 0x40400, 0x3, 0x40000, 0x40300, 0x40600] {
            assert!(run(&[], &[command(122, &[3_000_001, flags, 3_000_002])]).is_empty());
        }
        // 0xC00 is no operation at all.
        let found = run(&[], &[command(122, &[3_000_001, 0xC00])]);
        assert_eq!(categories(&found), [UNMODELED]);
        // Keyboard input only opens for = and +=; a bad source is skipped too.
        let keyboard = run(&[], &[command(122, &[3_000_001, 0x303])]);
        assert_eq!(categories(&keyboard), [UNMODELED]);
        let source = run(&[], &[command(122, &[3_000_001, 0x4])]);
        assert_eq!(categories(&source), [UNMODELED]);
        // A variable source needs its number.
        let lacking = run(&[], &[command(122, &[3_000_001, 0x1])]);
        assert_eq!(categories(&lacking), [UNMODELED]);
    }

    #[test]
    fn key_inputs_must_decode() {
        // Basic keys, the keyboard, the mouse wheel, the analog stick's modes 1 and 14, the POV hat.
        for flags in [
            0x11, 0x100, 0x1_0103, 0x303, 0x401, 0x40E, 0x500, 0x50F, 0x581,
        ] {
            assert!(run(&[], &[command(123, &[2_000_001, flags])]).is_empty());
        }
        // Stick modes 0 and 15, the touch device, a read past frames held, a
        // mouse mode past the wheel, an unread bit, a direction mode past the
        // eight, a lone basic key.
        for (args, bit) in [
            (vec![2_000_001, 0x400], "stick mode 0"),
            (vec![2_000_001, 0x40F], "stick mode 15"),
            (vec![2_000_001, 0x600], "device"),
            (vec![2_000_001, 0x5_0000], "read"),
            (vec![2_000_001, 0x304], "mouse"),
            (vec![2_000_001, 0x20_0000], "bits"),
            (vec![2_000_001, 0x9], "direction"),
            (vec![2_000_001, 0x1000, 65], "single"),
        ] {
            let found = run(&[], &[command(123, &args)]);
            assert_eq!(categories(&found), [UNMODELED], "{bit}");
        }
    }

    #[test]
    fn information_reads_must_name_a_modelled_field() {
        // Character, system field 0, tile terrain tag, screen conversion
        // 0x98, picture fields 23, 24, 30 and 35: all modelled.
        for args in [
            vec![2_000_001, 0x1000, 10, 4],
            vec![2_000_001, 0x3000, 0],
            vec![2_000_001, 0x2000, 3, 4],
            vec![2_000_001, 0x98_2000, 3, 4],
            // The picture at a screen pixel, by Z order and by ID.
            vec![2_000_001, 0x9c_2000, 3, 4],
            vec![2_000_001, 0x9d_2000, 3, 4],
            // Header bits Game.exe does not read are ignored.
            vec![2_000_001, 0x100_3000, 0],
            vec![2_000_001, 0x4000, 1, 23],
            vec![2_000_001, 0x4000, 1, 24],
            vec![2_000_001, 0x4000, 1, 30],
            vec![2_000_001, 0x4000, 1, 35],
        ] {
            assert!(run(&[], &[command(124, &args)]).is_empty(), "{args:?}");
        }
        // Map sub-modes 0x40 and 0x9e, picture field 36 and -1, and an assignment
        // operator past the thirteen.
        for args in [
            vec![2_000_001, 0x40_2000, 3, 4],
            vec![2_000_001, 0x9e_2000, 3, 4],
            vec![2_000_001, 0x4000, 1, 36],
            vec![2_000_001, 0x4000, 1, -1],
            vec![2_000_001, 0x0D00 | 0x3000, 0],
        ] {
            let found = run(&[], &[command(124, &args)]);
            assert_eq!(categories(&found), [UNMODELED], "{args:?}");
        }
        // A field that is a variable reference is left to run time.
        let dynamic = command(124, &[2_000_001, 0x4000, 1, 2_000_005]);
        assert!(run(&[], &[dynamic]).is_empty());
    }

    #[test]
    fn relaxed_commands_only_need_what_they_read() {
        // 281: return, lock and unlock need the header alone; a scroll needs x and y.
        for header in [1, 2, 3] {
            assert!(run(&[], &[command(281, &[header])]).is_empty());
        }
        assert_eq!(categories(&run(&[], &[command(281, &[0])])), [UNMODELED]);
        assert_eq!(categories(&run(&[], &[command(281, &[4])])), [UNMODELED]);
        // 151 and 141 are known; 256 has no dispatch arm.
        assert!(run(&[], &[command(151, &[0x0064_6464])]).is_empty());
        assert!(run(&[], &[command(141, &[])]).is_empty());
    }

    #[test]
    fn interactions_count_pairs_and_argument_ranges() {
        let mut mined = Interactions::default();
        mined.observe_list(&[
            command(121, &[1, 2]),
            command(124, &[1, 0x4000]),
            command(124, &[1, 0x4000, 7]),
        ]);
        assert_eq!(mined.pairs["121,124"], 1);
        assert_eq!(mined.pairs["124,124"], 1);
        let range = mined.arities["124:0x4000"];
        assert_eq!(
            (range.count, range.min_int_args, range.max_int_args),
            (2, 2, 3)
        );
    }

    #[test]
    fn corpus_profile_counts_triples_schemas_and_submodes() {
        let mut profile = CorpusProfile::default();
        profile.observe_list(&[
            command(121, &[1, 2, 0, 0x100]),
            command(121, &[1, 2, 0, 0x100]),
            command(121, &[1, 2, 0, 0x100]),
            command(122, &[3, 0x40F0F | 0x10, 0, 0]),
            with_text(command(150, &[0x1234_5678, 1]), "t"),
            command(124, &[1, 0x4000, 0, 7]),
            command(250, &[0, 0, 0, 0x1200]),
            command(290, &[0x60, 10]),
        ]);
        // Three 121s in a row make one window of three.
        assert_eq!(profile.triples["121,121,121"], 1);
        assert_eq!(profile.triples["121,121,122"], 1);
        assert_eq!(profile.triples["121,122,150"], 1);
        assert_eq!(profile.triples.len(), 6);
        // The header of 121..=124 is the second argument, of the others the first.
        assert_eq!(profile.schemas["121:0x2:4:0"], 3);
        assert_eq!(profile.schemas["150:0x12345678:2:1"], 1);
        assert_eq!(profile.schemas["290:0x60:2:0"], 1);
        assert_eq!(profile.submodes["121"]["0x100"], 3);
        assert_eq!(profile.submodes["122"]["0x40f0f"], 1);
        assert_eq!(profile.submodes["124"]["0x4000:7"], 1);
        assert_eq!(profile.submodes["150"]["0x2000078"], 1);
        assert_eq!(profile.submodes["250"]["0x1200"], 1);
        assert_eq!(profile.submodes["290"]["0x60"], 1);
    }

    #[test]
    fn corpus_profile_skips_submodes_the_command_lacks_arguments_for() {
        let mut profile = CorpusProfile::default();
        profile.observe_list(&[
            command(121, &[1]),
            command(124, &[1, 0x4000]),
            command(150, &[]),
            command(101, &[0]),
        ]);
        assert!(profile.submodes.is_empty());
        // Every command still has a schema, and a command with no header has "-".
        assert_eq!(profile.schemas["150:-:0:0"], 1);
        assert_eq!(profile.schemas["101:0x0:1:0"], 1);
        // Fewer than three commands make no triple.
        let mut short = CorpusProfile::default();
        short.observe_list(&[command(101, &[]), command(101, &[])]);
        assert!(short.triples.is_empty());
    }

    #[test]
    fn corpus_profile_is_emitted_in_json_only_when_mined() {
        let mut profile = CorpusProfile::default();
        profile.observe_list(&vec![command(121, &[1, 2, 0, 0x100]); 3]);
        let report = StaticAuditReport {
            corpus_profile: Some(profile),
            ..StaticAuditReport::default()
        };
        let json = serde_json::to_value(&report).unwrap();
        let mined = &json["corpus_profile"];
        assert_eq!(mined["triples"]["121,121,121"], 1);
        assert_eq!(mined["schemas"]["121:0x2:4:0"], 3);
        assert_eq!(mined["submodes"]["121"]["0x100"], 3);
        assert!(json.get("interactions").is_none());
        // Without the flag the report keeps its schema.
        let plain = serde_json::to_value(StaticAuditReport::default()).unwrap();
        assert!(plain.get("corpus_profile").is_none());
    }

    #[test]
    fn picture_forms_need_their_arguments() {
        // Show a file (type 0), text (2) and a named window (4 + args).
        let show = |header: i32, len: usize| {
            let mut args = vec![header, 1];
            args.resize(len, 0);
            command(150, &args)
        };
        assert!(
            run(
                &["picture/a.png"],
                &[with_text(show(0x1000, 12), "Picture/A.png")]
            )
            .is_empty()
        );
        assert!(run(&[], &[with_text(show(0x1020, 12), "text")]).is_empty());
        // Show type 5 is none of the four forms: an invalid flag, and not modelled.
        assert_eq!(
            categories(&run(&[], &[show(0x1050, 12)])),
            [(Severity::Error, FindingCategory::InvalidFlag), UNMODELED]
        );
        // A named file with no variable, a free transform with no corners.
        for found in [
            run(&[], &[show(0x1010, 8)]),
            run(
                &["Picture/a.png"],
                &[with_text(show(0x0400_1000, 12), "Picture/a.png")],
            ),
        ] {
            assert_eq!(categories(&found), [UNMODELED]);
        }
    }

    #[test]
    fn database_modes_are_read_write_and_literal_write() {
        // Read (0x1000), write a number (0), write a literal string (2).
        for flags in [0x1200, 0x0200, 0x0202] {
            let found = run(&[], &[command(250, &[0, 0, 0, flags, 5])]);
            assert!(found.is_empty(), "{flags:#x}: {found:?}");
        }
        // Writing through "Use Variable[X]" (form 1) is modelled too.
        let indirect = run(&[], &[command(250, &[0, 0, 0, 0x0201, 5])]);
        assert!(indirect.is_empty(), "{indirect:?}");
        // A mode past read, and a number write of another form.
        for flags in [0x2200, 0x0203] {
            let found = run(&[], &[command(250, &[0, 0, 0, flags, 5])]);
            assert_eq!(categories(&found), [UNMODELED], "{flags:#x}");
        }
        // A reset ends the command before its mode matters.
        assert!(run(&[], &[command(250, &[0, -2, 0, 0x0203, 5])]).is_empty());
        // A read with no destination.
        let lacking = run(&[], &[command(250, &[0, 0, 0, 0x1200])]);
        assert_eq!(categories(&lacking), [UNMODELED]);
    }

    #[test]
    fn effects_need_a_decoded_target_and_type() {
        let effect = |header: i32| command(290, &[header, 10, 1, 1, 0, 0, 0]);
        // Picture flash (0), blink B (6), Z-order (28 << 4), the map zoom,
        // the screen reset and a character shake.
        for header in [0x00, 0x60, 0x1C0, 0x2, 0x3, 0x11] {
            assert!(run(&[], &[effect(header)]).is_empty(), "{header:#x}");
        }
        // A picture type past 28, a target 4 and a short effect.
        for header in [0x1D0, 0x4] {
            assert_eq!(
                categories(&run(&[], &[effect(header)])),
                [UNMODELED],
                "{header:#x}"
            );
        }
        let short = run(&[], &[command(290, &[0x00, 10])]);
        assert_eq!(categories(&short), [UNMODELED]);
        // Accepted but not modelled: an extended picture type (17), a
        // character type 5, and the map types other than the zoom (1, 10, 12, 16).
        for header in [0x110, 0x51, 0x12, 0xA2, 0xC2, 0x102] {
            assert_eq!(
                categories(&run(&[], &[effect(header)])),
                [ACCEPTED],
                "{header:#x}"
            );
        }
    }

    #[test]
    fn variable_operations_tolerate_the_editors_trailing_zeroes() {
        // V1 = 5 (b literal), padded as the editor writes it.
        let padded = command(121, &[2_000_001, 5, 0, 0x08, 0, 0, 0]);
        assert!(run(&[], &[padded]).is_empty());
        // The same padding past the range flag is a count of 0: fine; a
        // negative count is not.
        assert!(run(&[], &[command(121, &[2_000_001, 5, 0, 0x1_0008, 0])]).is_empty());
        let found = run(&[], &[command(121, &[2_000_001, 5, 0, 0x1_0008, -1])]);
        assert_eq!(
            categories(&found),
            [(Severity::Warning, FindingCategory::InvalidFlag)]
        );
    }

    #[test]
    fn the_unary_operators_mark_their_missing_second_operation_with_combine_15() {
        // `flags = 0xF900`: assignment operator 9 (angle), combine 15 (no second operation).
        let none = run(&[], &[command(121, &[2_000_001, 1, 1, 0xF900])]);
        assert!(none.is_empty(), "{none:?}");
        // 10..=14 are still past the ten calculation operators.
        for combine in 10..=14 {
            let found = run(&[], &[command(121, &[2_000_001, 1, 1, combine << 12])]);
            assert_eq!(found.len(), 1, "combine {combine}");
        }
    }

    #[test]
    fn variable_operations_check_operators_and_references() {
        let bad_assign = run(&[], &[command(121, &[2_000_001, 1, 0, 0x0D00])]);
        assert_eq!(bad_assign.len(), 1);
        let bad_combine = run(&[], &[command(121, &[2_000_001, 1, 1, 0xA000])]);
        assert_eq!(bad_combine.len(), 1);
        // A number as the destination, a reference in no range.
        let literal = run(&[], &[command(121, &[7, 1, 1, 0x0C])]);
        assert_eq!(
            categories(&literal),
            [(Severity::Error, FindingCategory::InvalidVariableRef)]
        );
        let stray = run(&[], &[command(121, &[2_000_001, 1_999_999, 0, 0x08])]);
        assert_eq!(
            categories(&stray),
            [(Severity::Error, FindingCategory::InvalidVariableRef)]
        );
        // Self, common self, normal, system and database references are fine;
        // a user database cell past the last row is not.
        let fine = command(121, &[1_600_003, 1_100_002, 2_000_005, 0x00]);
        assert!(run(&[], &[fine]).is_empty());
        let in_range = command(121, &[2_000_001, 1_000_000_000 + 100, 0, 0x08]);
        assert!(run(&[], &[in_range]).is_empty());
        let past_rows = command(121, &[2_000_001, 1_000_000_000 + 2 * 100, 0, 0x08]);
        assert_eq!(
            categories(&run(&[], &[past_rows])),
            [(Severity::Warning, FindingCategory::DatabaseOutOfBounds)]
        );
    }

    #[test]
    fn pictures_must_exist_unless_they_are_drawn() {
        let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
        assert!(run(&["picture/a.png"], &[show("Picture\\A.png")]).is_empty());
        let missing = run(&["picture/a.png"], &[show("Picture/B.png")]);
        assert_eq!(
            categories(&missing),
            [(Severity::Error, FindingCategory::MissingAsset)]
        );
        assert!(run(&[], &[show("<SQUARE>")]).is_empty());
        assert!(run(&[], &[show("Picture/\\cself[3].png")]).is_empty());
        // Text pictures (type 2) hold no file.
        let text = with_text(command(150, &[0x1020, 1, 0]), "Hello");
        assert!(run(&[], &[text]).is_empty());
        // The editor's picture numbers run past 99,999 and below 0: no check.
        let mut high = show("Picture/A.png");
        high.int_args[1] = 900_000;
        assert!(run(&["picture/a.png"], &[high]).is_empty());
        // An unknown anchor skips the command.
        let anchor = with_text(command(150, &[0x9000, 1, 0]), "<SQUARE>");
        assert_eq!(
            categories(&run(&[], &[anchor])),
            [(Severity::Error, FindingCategory::InvalidFlag)]
        );
    }

    #[test]
    fn sounds_are_looked_up_in_their_folder() {
        // Source 2, kind SE (0x20), playing.
        let se = |file: &str| with_text(command(140, &[0x0200_0020]), file);
        assert!(run(&["se/hit.ogg"], &[se("SE/hit.ogg")]).is_empty());
        assert!(run(&["se/hit.ogg"], &[se("hit.ogg")]).is_empty());
        assert_eq!(
            categories(&run(&["se/hit.ogg"], &[se("SE/miss.ogg")])),
            [(Severity::Error, FindingCategory::MissingAsset)]
        );
        // A stop (action 1) and an empty name need no file.
        assert!(run(&[], &[with_text(command(140, &[0x0200_0021]), "SE/x.ogg")]).is_empty());
        assert!(run(&[], &[se("")]).is_empty());
        // A row of a list the game does not have.
        let row = command(140, &[0x0000_0400]);
        assert_eq!(
            categories(&run(&[], &[row])),
            [(Severity::Warning, FindingCategory::DatabaseOutOfBounds)]
        );
    }

    #[test]
    fn calls_name_events_that_exist() {
        assert!(run(&[], &[command(210, &[500_003, 0])]).is_empty());
        assert_eq!(
            categories(&run(&[], &[command(210, &[500_004, 0])])),
            [(Severity::Error, FindingCategory::DanglingCall)]
        );
        // Relative targets and variables are decided at run time.
        assert!(run(&[], &[command(210, &[600_100, 0])]).is_empty());
        assert!(run(&[], &[command(210, &[2_000_001, 0])]).is_empty());
        // A map event of the map, and one it lacks.
        assert!(run(&[], &[command(210, &[2, 0])]).is_empty());
        assert_eq!(run(&[], &[command(210, &[9, 0])]).len(), 1);
        assert!(run(&[], &[with_text(command(300, &[0]), "Heal")]).is_empty());
        assert_eq!(
            categories(&run(&[], &[with_text(command(300, &[0]), "Harm")])),
            [(Severity::Error, FindingCategory::DanglingCall)]
        );
        assert!(run(&[], &[with_text(command(300, &[0]), "\\cself[1]")]).is_empty());
    }

    #[test]
    fn database_cells_stay_inside_the_database() {
        // [type, data, field, flags (user database, read), value].
        let user = |t, d, f| command(250, &[t, d, f, 0x1200, 2_000_001]);
        assert!(run(&[], &[user(0, 1, 1)]).is_empty());
        for bad in [user(1, 0, 0), user(0, 2, 0), user(0, 0, 2)] {
            assert_eq!(
                categories(&run(&[], &[bad])),
                [(Severity::Error, FindingCategory::DatabaseOutOfBounds)]
            );
        }
        // -1 counts, -2 resets, a variable reference is decided at run time.
        assert!(run(&[], &[user(0, -1, -1)]).is_empty());
        assert!(run(&[], &[user(0, -2, -2)]).is_empty());
        assert!(run(&[], &[user(2_000_001, 5, 5)]).is_empty());
        // The variable database holds rows past the stored ones.
        assert!(run(&[], &[command(250, &[0, 5000, 0, 0x1000, 2_000_001])]).is_empty());
        // The system database is not loaded in this game.
        assert_eq!(
            run(&[], &[command(250, &[0, 0, 0, 0x1100, 2_000_001])]).len(),
            1
        );
    }

    /// `CSelf[slot] = value`.
    fn set_cself(slot: i32, value: i32) -> EventCommand {
        command(121, &[1_600_000 + slot, value, 0, 0x0C])
    }

    /// `CSelf[slot] = "text"`.
    fn set_cself_text(slot: i32, text: &str) -> EventCommand {
        with_text(command(122, &[1_600_000 + slot, 0]), text)
    }

    #[test]
    fn a_common_self_set_to_a_file_name_is_checked_where_a_picture_reads_it() {
        let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
        let set = set_cself_text(5, "Picture/Gone.png");
        let reads = show("\\cself[5]");
        let findings = run(&["picture/a.png"], &[set, reads.clone()]);
        assert_eq!(
            categories(&findings),
            [(Severity::Error, FindingCategory::MissingAsset)]
        );
        assert!(findings[0].message.contains("Gone.png"), "{findings:?}");
        // A file the game holds passes; so does a name built around it.
        let set = set_cself_text(5, "A");
        assert!(run(&["picture/a.png"], &[set, show("Picture/\\cself[5].png")]).is_empty());
        // The number in a name is the one the variable was set to.
        let set = set_cself(2, 7);
        let findings = run(&["picture/a.png"], &[set, show("Picture/\\cself[2].png")]);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("Picture/7.png"));
        // Unknown before: left to run time, as before.
        assert!(run(&[], &[reads]).is_empty());
    }

    #[test]
    fn a_picture_named_by_a_common_self_string_variable_is_checked() {
        // Type 1 (0x10): the string variable is argument 11.
        let mut args = vec![0x1010, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1_600_005];
        args.resize(12, 0);
        let by_variable = command(150, &args);
        let set = set_cself_text(5, "Picture/Gone.png");
        assert_eq!(
            categories(&run(&[], &[set, by_variable.clone()])),
            [(Severity::Error, FindingCategory::MissingAsset)]
        );
        assert!(
            run(
                &["picture/gone.png"],
                &[set_cself_text(5, "Picture/Gone.png"), by_variable.clone()]
            )
            .is_empty()
        );
        assert!(run(&[], &[by_variable]).is_empty());
    }

    #[test]
    fn what_a_join_or_another_writer_may_change_is_forgotten() {
        let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
        let bad = || set_cself_text(5, "Picture/Gone.png");
        let reads = || show("\\cself[5]");
        let missing = |commands: &[EventCommand]| {
            run(&["picture/a.png"], commands)
                .iter()
                .filter(|finding| finding.category == FindingCategory::MissingAsset)
                .count()
        };
        assert_eq!(missing(&[bad(), reads()]), 1, "straight-line code");
        // A label, a loop, a branch marker and the end of a branch.
        for join in [212, 170, 179, 401, 420, 499] {
            assert_eq!(missing(&[bad(), command(join, &[]), reads()]), 0, "{join}");
        }
        // A command that may write a variable, and a later assignment.
        assert_eq!(
            missing(&[bad(), command(250, &[0, 0, 0, 0x1000, 1_600_005]), reads()]),
            0
        );
        assert_eq!(
            missing(&[bad(), set_cself_text(5, "Picture/A.png"), reads()]),
            0
        );
        assert_eq!(
            missing(&[
                bad(),
                with_text(command(122, &[1_600_005, 0x100]), "x"),
                reads()
            ]),
            0,
            "a string operation is not an assignment"
        );
        // Commands that write nothing keep it.
        assert_eq!(missing(&[bad(), command(180, &[1]), reads()]), 1);
        // Inside a branch it holds until the branch ends.
        let one = vec![
            command(111, &[0]),
            at(1, bad()),
            at(1, reads()),
            command(499, &[]),
            reads(),
        ];
        assert_eq!(missing(&one), 1, "{one:?}");
        // The table does not carry over to the next list.
        assert_eq!(missing(&[bad()]), 0);
    }

    #[test]
    fn a_call_or_database_index_held_by_a_common_self_is_checked() {
        // Call target 500004 does not exist; 500003 does.
        let set = set_cself(1, 500_004);
        let call = command(210, &[1_600_001, 0]);
        assert_eq!(
            categories(&run(&[], &[set, call.clone()])),
            [(Severity::Error, FindingCategory::DanglingCall)]
        );
        assert!(run(&[], &[set_cself(1, 500_003), call.clone()]).is_empty());
        assert!(run(&[], &[call]).is_empty(), "unknown stays open");
        // A row past the user database's two.
        let read = command(250, &[0, 1_600_002, 0, 0x1200, 2_000_001]);
        assert_eq!(
            categories(&run(&[], &[set_cself(2, 9), read.clone()])),
            [(Severity::Error, FindingCategory::DatabaseOutOfBounds)]
        );
        assert!(run(&[], &[set_cself(2, 1), read]).is_empty());
        // The sum of two known numbers, and a copy.
        let sum = command(121, &[1_600_003, 1_600_004, 1, 0x08]);
        let findings = run(
            &[],
            &[
                set_cself(4, 1),
                sum,
                command(250, &[0, 1_600_003, 0, 0x1200, 2_000_001]),
            ],
        );
        assert_eq!(
            categories(&findings),
            [(Severity::Error, FindingCategory::DatabaseOutOfBounds)],
            "1 + 1 is row 2, past the two rows"
        );
    }

    #[test]
    fn transfers_land_on_maps_of_the_game() {
        assert!(run(&[], &[command(130, &[-1, 3, 3, 5, 0])]).is_empty());
        assert_eq!(
            categories(&run(&[], &[command(130, &[-1, 3, 3, 6, 0])])),
            [(Severity::Error, FindingCategory::DanglingCall)]
        );
        assert_eq!(
            categories(&run(&[], &[command(130, &[-1, 10, 3, 5, 0])])),
            [(Severity::Warning, FindingCategory::DanglingCall)]
        );
        // Half tiles: 10 is tile 5. The current map and variables pass.
        assert!(run(&[], &[command(130, &[-1, 10, 6, 5, 1])]).is_empty());
        assert!(run(&[], &[command(130, &[-1, 99, 99, -1, 0])]).is_empty());
        assert!(run(&[], &[command(130, &[-1, 3, 3, 2_000_001, 0])]).is_empty());
    }

    #[test]
    fn branches_and_loops_must_close() {
        let balanced = [
            command(111, &[0]),
            at(0, command(401, &[0])),
            at(1, command(179, &[3])),
            at(1, command(498, &[])),
            at(0, command(420, &[])),
            at(0, command(499, &[])),
            command(0, &[]),
        ];
        // The 179 and 498 sit at the same depth in a real list.
        let mut list = balanced.to_vec();
        list[2].branch_depth = 1;
        list[3].branch_depth = 1;
        assert!(run(&[], &list).is_empty(), "{:?}", run(&[], &list));

        let no_end = [
            command(111, &[0]),
            at(1, command(121, &[2_000_001, 1, 0, 0x04])),
        ];
        assert_eq!(
            categories(&run(&[], &no_end)),
            [(Severity::Error, FindingCategory::UnclosedControlFlow)]
        );
        let no_loop_end = [command(170, &[]), command(499, &[])];
        assert_eq!(run(&[], &no_loop_end).len(), 2);
        let stray = [command(498, &[])];
        assert_eq!(run(&[], &stray).len(), 1);
    }

    #[test]
    fn commands_after_an_abort_are_dead_until_a_label() {
        let dead = [
            at(1, command(172, &[])),
            at(1, command(0, &[])),
            at(1, command(121, &[2_000_001, 1, 0, 0x04])),
        ];
        let findings = run(
            &[],
            &[
                command(111, &[0]),
                dead[0].clone(),
                dead[1].clone(),
                dead[2].clone(),
                at(0, command(499, &[])),
            ],
        );
        assert_eq!(
            categories(&findings),
            [(Severity::Info, FindingCategory::DeadCode)]
        );
        let reachable = run(
            &[],
            &[
                command(111, &[0]),
                at(1, command(172, &[])),
                at(1, with_text(command(212, &[]), "again")),
                at(1, command(121, &[2_000_001, 1, 0, 0x04])),
                at(0, command(499, &[])),
            ],
        );
        assert!(reachable.is_empty());
    }

    #[test]
    fn value_codes_are_found_by_their_brackets() {
        assert!(has_value_code("Picture/\\cself[3].png"));
        assert!(has_value_code("\\v[10]"));
        assert!(!has_value_code("Picture\\Face.png"));
        assert!(!has_value_code("plain"));
    }

    #[test]
    fn the_exit_code_follows_errors_and_strict_warnings() {
        let mut report = StaticAuditReport::default();
        assert_eq!(report.exit_code(true), 0);
        let finding = |severity| Finding {
            severity,
            category: FindingCategory::DeadCode,
            location: SourceLocation::System {
                file: String::new(),
            },
            message: String::new(),
            context: None,
        };
        report.findings.push(finding(Severity::Info));
        assert_eq!(report.exit_code(true), 0);
        report.findings.push(finding(Severity::Warning));
        assert_eq!((report.exit_code(false), report.exit_code(true)), (0, 1));
        report.findings.push(finding(Severity::Error));
        assert_eq!(report.exit_code(false), 1);
    }
}
