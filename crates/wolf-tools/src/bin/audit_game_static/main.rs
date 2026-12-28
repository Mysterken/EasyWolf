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

mod checker;
mod findings;
mod issues;
#[cfg(test)]
mod tests;

use crate::checker::{Checker, Place, Resources};
use crate::findings::{
    CorpusProfile, FindingCategory, Interactions, Severity, SourceLocation, StaticAuditReport,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use wolf_core::audio::{BGM_LIST_TYPE, SE_LIST_TYPE, map_music, parse_audio_spec};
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
use wolf_core::map_panorama;
use wolf_host::assets::{event_sheet_paths, load_databases};
use wolf_host::files::{data_path, join};
use wolf_host::open_dir_files;
use wolf_parsers::{WolfCommonEventData, WolfDatabase, WolfMap, WolfTileSet, WolfTileSetData};
use wolf_tools::verify_support::{
    Args, FileIndex, MapEntry, list_maps, map_chip_paths, resolve_target, write_json,
};

pub(crate) const USAGE: &str = "usage: audit_game_static [--target sample|v200|v3|v3735|v300_utf8|v224|...] \
                     [--data-dir DIR] [--strict] [--verbose] [--interactions] [--corpus-profile] \
                     [--json FILE]";

/// The most groups of equal findings the text report lists.
pub(crate) const MAX_GROUPS_PRINTED: usize = 60;

/// Command 140's kinds (header bits 4..8) and the system database type that
/// lists each kind's sounds (the interpreter's `SOUND_*` and `*_LIST_TYPE`).
pub(crate) const SOUND_BGM: i32 = 0;

pub(crate) const SOUND_BGS: i32 = 1;

pub(crate) const SOUND_SE: i32 = 2;

pub(crate) const BGS_LIST_TYPE: i32 = 2;

/// Command 140's row number meaning "none".
pub(crate) const SOUND_ROW_NONE: i32 = 0xFFFF;

/// Common events start at this reference, and the relative ones at the next.
pub(crate) const COMMON_EVENT_BASE: i32 = 500_000;

pub(crate) const RELATIVE_COMMON_EVENT_BASE: i32 = 600_000;

/// Command 250's data or field index meaning "count" in a read.
pub(crate) const DB_COUNT: i32 = -1;

/// Command 250's data or field index meaning "reset" in a write.
pub(crate) const DB_RESET: i32 = -2;

/// Command 250's field index meaning "the data row's name" in a read, and its
/// data index "the type's name".
pub(crate) const DB_NAME: i32 = -3;

/// The smallest variable reference; below it a number is a number.
pub(crate) const FIRST_REFERENCE: i32 = 1_000_000;

/// The variable database's rows are not bounded by the rows it stores
/// (`wolf_core::database::VARIABLE_DB_MAX_ROWS`).
pub(crate) const VARIABLE_DB_MAX_ROWS: usize = wolf_core::database::VARIABLE_DB_MAX_ROWS;

/// Whether the interpreter dispatches `opcode`.
pub(crate) fn is_known_opcode(opcode: u32) -> bool {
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

/// Why cell `(type_index, data_index, field_index)` of `database` is not
/// there, if it is not.
pub(crate) fn cell_problem(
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
pub(crate) struct LoadedMap {
    pub(crate) entry: MapEntry,
    pub(crate) map: WolfMap,
}

/// The images of tileset `index` (base and autotiles), as the engine
/// resolves them: relative to the `Data` folder, then inside `MapChip/`.
pub(crate) fn check_tileset(checker: &mut Checker<'_>, index: usize, tileset: &WolfTileSet) {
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
pub(crate) fn check_sound_lists(checker: &mut Checker<'_>) {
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

pub(crate) fn audit(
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
