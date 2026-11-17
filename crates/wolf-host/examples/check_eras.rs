//! Multi-era matrix check: boots each reference build the repository keeps (the editor releases of
//! `.targets/woditor_versions` and the frozen Sample Games of `.targets/fixtures`) and checks that
//! it loads, keeps the era invariants and runs its first ticks without a skipped opcode.
//!
//! ```text
//! check_eras [ROOT]
//! ```
//!
//! `ROOT` is the folder holding `.targets` (default: the current directory). A folder that is
//! absent is skipped with a notice. Per era, one table line: `name`, `footer_byte`,
//! `adjusted_version`, `magic` (the save version magic), `tile_size`, `legacy_choice` (the
//! pre-2.30 choice window), `sysvar_37` (the follower spacing), the ticks run and `ok`/`FAIL`.
//! Exits 1 when a present era fails to load, skips an opcode, records a fault or breaks an
//! invariant, 0 otherwise.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use wolf_core::InputSnapshot;
use wolf_core::system_info::SYSTEM_FOLLOWER_SPACING;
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
    ("v2.2961_ja", ".targets/woditor_versions/v2.2961_ja"),
    ("v3.06_ja", ".targets/woditor_versions/v3.06_ja"),
    ("v3.396_ja", ".targets/woditor_versions/v3.396_ja"),
    ("sample_en", ".targets/fixtures/sample_en"),
    ("sample_ja", ".targets/fixtures/sample_ja"),
];

/// What one era measured.
struct Row {
    footer_byte: Option<u8>,
    adjusted_version: i32,
    magic: Option<u16>,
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
    let (adjusted_version, magic, tile_size, legacy_choice) = (
        info.adjusted_version,
        info.native_save_magic,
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
    for skipped in &host.skipped {
        problems.push(format!("skipped opcode: {skipped:?}"));
    }
    for fault in &host.faults {
        problems.push(format!("fault: {fault:?}"));
    }
    Row {
        footer_byte,
        adjusted_version,
        magic,
        tile_size,
        legacy_choice,
        sysvar_37,
        ticks,
        problems,
    }
}

fn main() -> ExitCode {
    let root = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    println!(
        "{:<12} {:>6} {:>8} {:>7} {:>5} {:>13} {:>9} {:>5}  ok",
        "era", "footer", "adjusted", "magic", "tile", "legacy_choice", "sysvar_37", "ticks"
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
            Ok(row) => {
                println!(
                    "{name:<12} {:>6} {:>8} {:>7} {:>5} {:>13} {:>9} {:>5}  {}",
                    row.footer_byte
                        .map_or_else(|| "-".to_owned(), |b| format!("{b:#04X}")),
                    row.adjusted_version,
                    row.magic
                        .map_or_else(|| "-".to_owned(), |m| format!("{m:#06X}")),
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
