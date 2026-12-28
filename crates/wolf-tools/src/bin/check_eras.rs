//! Multi-era matrix check: boots each reference build the repository keeps (the editor releases of
//! the editor-release folders and the frozen Sample Games fixtures) and checks that
//! it loads, keeps the era invariants and runs its first ticks without a skipped opcode.
//!
//! ```text
//! check_eras [ROOT]
//! check_eras --survey GAMES_DIR
//! ```
//!
//! `ROOT` is the folder holding the reference-games folder (default: the current directory). A folder that is
//! absent is skipped with a notice. Per era, one table line: `name`, `footer_byte`,
//! `adjusted_version`, `magic` (the save version magic), `tile_size`, `legacy_choice` (the
//! pre-2.30 choice window), `sysvar_37` (the follower spacing), the ticks run and `ok`/`FAIL`.
//! Exits 1 when a present era fails to load, skips an opcode, records a fault or breaks an
//! invariant, 0 otherwise.
//!
//! `--survey GAMES_DIR` boots nothing. For every game folder under `GAMES_DIR` it reads
//! `BasicData/Game.dat` (a `.wolf` pack is read in memory only, nothing is written) and prints the
//! footer, the text mode, the raw words 15 and 18, the `adjusted_version` the rule before the
//! header-byte resolution gave, the one it gives now, and the `CompatProfile` flags that differ.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::system_info::SYSTEM_FOLLOWER_SPACING;
use wolf_core::system_info::{
    LATEST_ADJUSTED_VERSION, PRE_V230_ADJUSTED_VERSION, V230_GAME_DAT_FOOTER,
};
use wolf_core::{CompatProfile, InputSnapshot, SystemInfo};
use wolf_host::{AssetLoader, EngineHost, MemoryGameFolder, open_dir_files};
use wolf_parsers::WolfGameDat;

/// Headless ticks run per era.
const TICKS: u32 = 120;
/// The tick on which confirm is pressed once (released on the next).
const CONFIRM_TICK: u32 = 10;
/// Follower spacing (system variable 37) every era starts with.
const EXPECTED_SPACING: i32 = 2;

/// The editor releases, then the Sample Games: (name, folder under the root).
const ERAS: &[(&str, &str)] = &[
    ("v2.02a_ja", ".targets/woditor_versions/v2.02a_ja"),
    ("v2.10_ja", ".targets/woditor_versions/v2.10_ja"),
    ("v2.20_ja", ".targets/woditor_versions/v2.20_ja"),
    ("v2.24_ja", ".targets/woditor_versions/v2.24_ja"),
    ("v2.24z_en", ".targets/wolf_game_v224z_en"),
    ("v2.281_ja", ".targets/woditor_versions/v2.281_ja"),
    ("v2.2961_ja", ".targets/woditor_versions/v2.2961_ja"),
    ("v3.05_ja", ".targets/woditor_versions/v3.05_ja"),
    ("v3.06_ja", ".targets/woditor_versions/v3.06_ja"),
    ("v3.113_ja", ".targets/woditor_versions/v3.113_ja"),
    ("v3.303_ja", ".targets/woditor_versions/v3.303_ja"),
    ("v3.311_ja", ".targets/woditor_versions/v3.311_ja"),
    ("v3.331_ja", ".targets/woditor_versions/v3.331_ja"),
    ("v3.346_ja", ".targets/woditor_versions/v3.346_ja"),
    ("v3.382_ja", ".targets/woditor_versions/v3.382_ja"),
    ("v3.396_ja", ".targets/woditor_versions/v3.396_ja"),
    ("v3.599_ja", ".targets/woditor_versions/v3.599_ja"),
    ("v3.651_ja", ".targets/woditor_versions/v3.651_ja"),
    ("v3.736_ja", ".targets/woditor_versions/v3.736_ja"),
    ("sample_en", ".targets/fixtures/sample_en"),
    ("sample_ja", ".targets/fixtures/sample_ja"),
];

/// The save magic the `Game.exe` of each v3 editor release writes, which a game in its folder
/// must be loaded with.
const SAVE_MAGICS: &[(&str, u16)] = &[
    ("v3.05_ja", 0x8A),
    ("v3.06_ja", 0x8A),
    ("v3.113_ja", 0x8B),
    ("v3.303_ja", 0x8F),
    ("v3.311_ja", 0x90),
    ("v3.331_ja", 0x90),
    ("v3.346_ja", 0x91),
    ("v3.382_ja", 0x92),
    ("v3.396_ja", 0x92),
    ("v3.599_ja", 0x99),
    ("v3.651_ja", 0x9C),
    ("v3.736_ja", 0xA0),
];

/// The editor releases whose `Game.exe` (file version `1.0`) reads system variables 113 and up
/// as -1; every other era must not (`CompatProfile::pre_v220_system_variables`).
const PRE_V220_EXECUTABLES: &[&str] = &["v2.02a_ja", "v2.10_ja"];

/// What one era measured.
struct Row {
    footer_byte: Option<u8>,
    adjusted_version: i32,
    magic: Option<u16>,
    exe_magic: Option<u16>,
    pre_v220_system_variables: bool,
    tile_size: i32,
    legacy_choice: bool,
    sysvar_37: i32,
    ticks: u32,
    problems: Vec<String>,
}

/// The `Game.dat` footer byte, read from the files the engine loads.
fn footer_byte(files: &dyn wolf_host::GameFiles) -> Option<u8> {
    let bytes = ["BasicData/Game.dat", "Game.dat"]
        .iter()
        .find_map(|path| files.read(path))?;
    WolfGameDat::from_bytes(&bytes)
        .ok()
        .map(|dat| dat.footer_byte)
}

fn check(data_dir: &Path) -> Row {
    let files = open_dir_files(data_dir);
    let footer_byte = footer_byte(files.as_ref());
    let loaded = AssetLoader::load_from(Some(files));
    let mut problems = Vec::new();
    // `synthetic` lists what the loader had to make up because the file did not parse.
    for part in ["game settings", "tileset"] {
        if loaded.synthetic.contains(&part) {
            problems.push(format!("{part} did not load"));
        }
    }
    if let Some(refusal) = &loaded.refusal {
        problems.push(format!("refused: {refusal:?}"));
    }
    let info = &loaded.system_info;
    let pre_v220_system_variables = info.compat.pre_v220_system_variables;
    let (adjusted_version, magic, exe_magic, tile_size, legacy_choice) = (
        info.adjusted_version,
        info.native_save_magic,
        info.executable_save_magic,
        info.tile_size,
        info.legacy_choice_window,
    );
    let mut host = EngineHost::new(loaded);
    // Saves stay in memory: the reference folders are read-only copies.
    host.set_game_folder(Rc::new(MemoryGameFolder::new(host.files.clone())));
    let sysvar_37 = host
        .events
        .world
        .variables
        .system_var(SYSTEM_FOLLOWER_SPACING);
    if sysvar_37 != EXPECTED_SPACING {
        problems.push(format!("system variable 37 is {sysvar_37}"));
    }
    if host.player.follower_spacing() != 2 {
        problems.push(format!(
            "the hero's follower spacing is {}",
            host.player.follower_spacing()
        ));
    }
    let mut ticks = 0;
    for tick in 0..TICKS {
        host.input = InputSnapshot {
            action: tick == CONFIRM_TICK,
            ..InputSnapshot::default()
        };
        host.step();
        ticks += 1;
    }
    for skipped in host.skipped() {
        problems.push(format!("skipped opcode: {skipped:?}"));
    }
    for fault in host.faults() {
        problems.push(format!("fault: {fault:?}"));
    }
    Row {
        footer_byte,
        adjusted_version,
        magic,
        exe_magic,
        pre_v220_system_variables,
        tile_size,
        legacy_choice,
        sysvar_37,
        ticks,
        problems,
    }
}

/// The `adjusted_version` the footer-based rule resolved before the header byte decided it.
fn footer_rule_version(dat: &WolfGameDat, raw: i32) -> i32 {
    if dat.footer_byte != V230_GAME_DAT_FOOTER && raw >= LATEST_ADJUSTED_VERSION {
        PRE_V230_ADJUSTED_VERSION
    } else {
        raw
    }
}

/// The folder a game's loader is given, for the three layouts the corpus holds.
fn survey_data_dir(folder: &Path) -> Option<PathBuf> {
    let data = folder.join("Data");
    let has = |dir: &Path, wanted: &str| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                name == wanted
            })
    };
    if data.join("BasicData").is_dir()
        || data.join("basicdata").is_dir()
        || has(&data, "basicdata.wolf")
    {
        Some(data)
    } else if has(folder, "data.wolf") || has(folder, "basicdata.wolf") {
        Some(folder.to_path_buf())
    } else {
        None
    }
}

/// The compat flags that differ between two profiles, as `+name` (opened) or `-name` (closed).
fn profile_diff(old: &CompatProfile, new: &CompatProfile) -> String {
    let flags: [(&str, bool, bool); 7] = [
        (
            "erase_halts",
            old.erase_halts_move_route,
            new.erase_halts_move_route,
        ),
        (
            "erase_resets",
            old.erase_resets_effects,
            new.erase_resets_effects,
        ),
        (
            "pic_link",
            old.picture_move_preserves_link,
            new.picture_move_preserves_link,
        ),
        (
            "path_loop",
            old.find_path_defaults_to_map_loop,
            new.find_path_defaults_to_map_loop,
        ),
        (
            "choice_keys",
            old.choice_reads_key_input,
            new.choice_reads_key_input,
        ),
        (
            "choice_margins",
            old.choice_margins_enabled,
            new.choice_margins_enabled,
        ),
        (
            "v2_tile_slots",
            old.shift_v2_tile_passability_slots,
            new.shift_v2_tile_passability_slots,
        ),
    ];
    let diff: Vec<String> = flags
        .iter()
        .filter(|(_, was, now)| was != now)
        .map(|(name, _, now)| format!("{}{name}", if *now { '+' } else { '-' }))
        .collect();
    if diff.is_empty() {
        "-".to_owned()
    } else {
        diff.join(" ")
    }
}

fn survey(games_dir: &Path) -> ExitCode {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(games_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    println!(
        "{:<26} {:>6} {:>5} {:>6} {:>5} {:>5} {:>5}  gates old -> new",
        "game", "footer", "utf8", "raw15", "w18", "old", "new"
    );
    for folder in folders {
        let name = folder
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let Some(data_dir) = survey_data_dir(&folder) else {
            continue;
        };
        let outcome = std::panic::catch_unwind(|| {
            let files = open_dir_files(&data_dir);
            let bytes = ["BasicData/Game.dat", "Game.dat"]
                .iter()
                .find_map(|path| files.read(path))?;
            WolfGameDat::from_bytes(&bytes).ok()
        });
        let Ok(Some(dat)) = outcome else {
            println!("{name:<26} unreadable (refused, packed with a key, or no Game.dat)");
            continue;
        };
        let raw = dat
            .words
            .get(15)
            .map_or(LATEST_ADJUSTED_VERSION, |&w| i32::from(w));
        let w18 = dat.words.get(18).map_or(-1, |&w| i32::from(w));
        let old = footer_rule_version(&dat, raw);
        let new = SystemInfo::from_game_dat(&dat).adjusted_version;
        let diff = profile_diff(
            &CompatProfile::from_adjusted_version(old, dat.footer_byte),
            &CompatProfile::from_adjusted_version(new, dat.footer_byte),
        );
        println!(
            "{name:<26} {:>#6X} {:>5} {raw:>6} {w18:>5} {old:>5} {new:>5}  {diff}{}",
            dat.footer_byte,
            dat.is_utf8,
            if old == new { "" } else { "   <- changed" },
        );
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--survey") {
        return survey(Path::new(&args.next().unwrap_or_else(|| ".".to_owned())));
    }
    let root = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    println!(
        "{:<12} {:>6} {:>8} {:>7} {:>7} {:>5} {:>13} {:>9} {:>5}  ok",
        "era",
        "footer",
        "adjusted",
        "magic",
        "saves",
        "tile",
        "legacy_choice",
        "sysvar_37",
        "ticks"
    );
    let (mut present, mut failed) = (0, 0);
    for &(name, folder) in ERAS {
        let data_dir = root.join(folder).join("Data");
        if !data_dir.is_dir() {
            println!("{name:<12} skipped: {} not found", data_dir.display());
            continue;
        }
        present += 1;
        // A panic in an era is that era's failure, not the matrix's.
        let outcome = std::panic::catch_unwind(|| check(&data_dir));
        let ok = match outcome {
            Ok(mut row) => {
                if let Some(&(_, expected)) = SAVE_MAGICS.iter().find(|(era, _)| *era == name)
                    && row.exe_magic != Some(expected)
                {
                    row.problems.push(format!(
                        "its Game.exe should write saves of magic {expected:#06X}"
                    ));
                }
                if row.pre_v220_system_variables != PRE_V220_EXECUTABLES.contains(&name) {
                    row.problems.push(format!(
                        "the pre-2.20 system variable gate is {}",
                        row.pre_v220_system_variables
                    ));
                }
                let magic_text = |magic: Option<u16>| {
                    magic.map_or_else(|| "-".to_owned(), |m| format!("{m:#06X}"))
                };
                println!(
                    "{name:<12} {:>6} {:>8} {:>7} {:>7} {:>5} {:>13} {:>9} {:>5}  {}",
                    row.footer_byte
                        .map_or_else(|| "-".to_owned(), |b| format!("{b:#04X}")),
                    row.adjusted_version,
                    magic_text(row.magic),
                    magic_text(row.exe_magic),
                    row.tile_size,
                    row.legacy_choice,
                    row.sysvar_37,
                    row.ticks,
                    if row.problems.is_empty() {
                        "ok"
                    } else {
                        "FAIL"
                    },
                );
                for problem in &row.problems {
                    println!("    - {problem}");
                }
                row.problems.is_empty()
            }
            Err(_) => {
                println!("{name:<12} FAIL: panicked while loading or running");
                false
            }
        };
        failed += usize::from(!ok);
    }
    if present == 0 {
        println!("no era folder present under {}", root.display());
    }
    if failed > 0 {
        eprintln!("{failed} of {present} eras failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
