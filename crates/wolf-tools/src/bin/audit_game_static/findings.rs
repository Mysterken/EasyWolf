//! What the audit reports: findings, their places and the game's profile.

use crate::MAX_GROUPS_PRINTED;
use std::collections::BTreeMap;
use wolf_parsers::EventCommand;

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
    pub(crate) fn describe(&self) -> String {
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
    pub(crate) fn submode(command: &EventCommand) -> Option<String> {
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

    pub(crate) fn observe_list(&mut self, commands: &[EventCommand]) {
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

    pub(crate) fn print(&self) {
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
    pub(crate) fn header(command: &EventCommand) -> Option<i32> {
        let slot = usize::from((121..=124).contains(&command.command_type));
        command.int_args.get(slot).copied()
    }

    pub(crate) fn observe_list(&mut self, commands: &[EventCommand]) {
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

    pub(crate) fn print(&self) {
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
    pub(crate) fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    }

    /// 1 on an error, or on a warning when `strict`.
    pub(crate) fn exit_code(&self, strict: bool) -> u8 {
        let failed =
            self.count(Severity::Error) > 0 || (strict && self.count(Severity::Warning) > 0);
        u8::from(failed)
    }

    pub(crate) fn print(&self, verbose: bool) {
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
