//! The memory gate (feature `mem-stats`): plays 300 ticks of each reference game headlessly and
//! checks the heap and the process's resident peak against hard ceilings.
//!
//! ```text
//! cargo run -p wolf-tools --profile audit --features mem-stats --bin audit_memory
//! cargo run -p wolf-tools --profile audit --features mem-stats --bin audit_memory -- \
//!     [--targets DIR] [--only NAME]...
//! ```
//!
//! Each game of [`wolf_host::mem_budget::TARGETS`] is read from `DIR/<name>/Data` (default
//! the reference-games folder, beside the workspace) and played in a process of its own, because the heap peak and
//! `VmHWM` never go down and would carry one game's peak into the next. A game that is not there is
//! skipped. The table at the end shows each game's figures against its ceilings; the exit code is 0
//! when none is over, 1 when one is over or its session crashed.
//!
//! A session follows the Android library's start (the files read on demand, the host's fonts) and
//! then plays 300 ticks, a render with each: 60 at the title, 120 cycling the menu (down and up
//! presses), then the confirm key pulsed until the hero is on another map, and the rest idle.
//! The figures are the same kind `mem_report` prints: the exact heap peak of the counting
//! allocator and the kernel's `VmHWM`. Run `mem_report` to see where a game's bytes go.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::rc::Rc;
use std::sync::Arc;

use wolf_core::InputSnapshot;
use wolf_host::mem_budget::{
    Measurement, Outcome, Row, TARGETS, format_result, gate_passes, parse_result, render_table,
};
use wolf_host::mem_stats::{CountingAlloc, ProcessMemory};
use wolf_host::{AssetLoader, ContainerRegistry, EngineHost};
use wolf_tools::game_data;

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc::new();

/// Ticks a session plays.
const SESSION_TICKS: u32 = 300;
/// Ticks at the title before the menu is touched.
const TITLE_TICKS: u32 = 60;
/// Ticks spent moving the menu cursor before the confirm key is pulsed.
const MENU_TICKS: u32 = 120;

/// The keys held at `tick` of a session.
fn input_at(tick: u32, on_map: bool) -> InputSnapshot {
    if tick < TITLE_TICKS || on_map {
        return InputSnapshot::default();
    }
    if tick < TITLE_TICKS + MENU_TICKS {
        // Down for two ticks, up for two, a pause between: the cursor goes to and fro.
        let phase = (tick - TITLE_TICKS) % 40;
        return InputSnapshot {
            down: phase < 2,
            up: (20..22).contains(&phase),
            ..InputSnapshot::default()
        };
    }
    InputSnapshot {
        action: tick % 10 < 2,
        ..InputSnapshot::default()
    }
}

/// Plays a session of the game whose `Data` folder is `data_dir`.
fn play(data_dir: &Path) -> Result<Measurement, String> {
    let registry = ContainerRegistry::builtin();
    let files = wolf_host::open_dir_files_with(data_dir, &registry);
    let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
    game_data::require_complete(&loaded, data_dir)?;
    let mut host = EngineHost::new(loaded);
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    host.use_system_fonts();
    drop(files);

    let start_map = host.events.map_id;
    let mut map_entered_at = None;
    for tick in 0..SESSION_TICKS {
        host.input = input_at(tick, map_entered_at.is_some());
        host.step();
        host.render();
        if map_entered_at.is_none() && host.events.map_id != start_map {
            map_entered_at = Some(tick);
        }
    }
    Ok(Measurement {
        peak_heap: ALLOCATOR.peak() as u64,
        hwm: ProcessMemory::current().map(|memory| memory.hwm),
        map_entered_at,
    })
}

/// Measures one game in a child process: this program run again with `--session DATA_DIR`.
fn measure(data_dir: &Path) -> Result<Measurement, String> {
    let exe = std::env::current_exe().map_err(|error| format!("cannot find itself: {error}"))?;
    let output = Command::new(exe)
        .arg("--session")
        .arg(data_dir)
        .output()
        .map_err(|error| format!("cannot start: {error}"))?;
    if !output.status.success() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return Err(output.status.to_string());
    }
    parse_result(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "no result line".to_owned())
}

struct Options {
    targets: PathBuf,
    only: Vec<String>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut targets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let mut only = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--targets" => targets = PathBuf::from(value()?),
            "--only" => only.push(value()?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    for name in &only {
        if !TARGETS.iter().any(|target| target.name == name) {
            return Err(format!("--only {name}: not a reference game"));
        }
    }
    Ok(Options { targets, only })
}

fn audit(options: &Options) -> bool {
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for target in &TARGETS {
        if !options.only.is_empty() && !options.only.iter().any(|name| name == target.name) {
            continue;
        }
        let data = game_data::data_dir(&options.targets.join(target.name));
        let outcome = if data.is_dir() {
            eprintln!("audit_memory: playing {} ...", target.name);
            match measure(&data) {
                Ok(measurement) => {
                    notes.push(match measurement.map_entered_at {
                        Some(tick) => {
                            format!("{}: reached another map at tick {tick}", target.name)
                        }
                        None => format!("{}: stayed at the title", target.name),
                    });
                    Outcome::Measured {
                        peak_heap: measurement.peak_heap,
                        hwm: measurement.hwm,
                    }
                }
                Err(why) => Outcome::Crashed(why),
            }
        } else {
            Outcome::Absent
        };
        rows.push(Row {
            name: target.name.to_owned(),
            budget: target.budget,
            outcome,
        });
    }
    println!("{}", render_table(&rows));
    if !notes.is_empty() {
        println!();
        for note in &notes {
            println!("  {note}");
        }
    }
    if rows.iter().all(|row| row.outcome == Outcome::Absent) {
        println!(
            "\nno reference game found under {}: nothing was measured",
            options.targets.display()
        );
    }
    let passed = gate_passes(&rows);
    println!(
        "\nmemory gate: {}",
        if passed { "PASSED" } else { "FAILED" }
    );
    passed
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, data_dir] = args.as_slice()
        && flag == "--session"
    {
        match play(Path::new(data_dir)) {
            Ok(measurement) => println!("{}", format_result(&measurement)),
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::from(2);
            }
        }
        return ExitCode::SUCCESS;
    }
    match parse(&args) {
        Ok(options) => {
            if audit(&options) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(message) => {
            eprintln!("audit_memory: {message}");
            ExitCode::from(2)
        }
    }
}
