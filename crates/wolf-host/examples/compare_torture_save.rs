//! Compares the opcode torture map's results in `EasyWolf` against a save written by Windows
//! `Game.exe` after the same run (`tools/build_opcode_torture_map.py`).
//!
//! ```text
//! cargo run --release -p wolf-host --example compare_torture_save -- \
//!     --data-dir <DIR> --save <SaveData01.sav> [--ticks N]
//! ```
//!
//! Boots `<DIR>` (a game's `Data` folder) headless, steps `N` ticks (default 60) so the map's
//! auto-start `TortureRunner` event completes, reads `V[0..400]` and `S[0..10]` of the save
//! (`NativeSave::get_int`, `NativeSave::get_string`) and of the engine, and prints every index
//! that differs as `(index, easywolf, native)`, then the non-zero numbers of the native save.
//! Exits `0` when all match and `1` when any differ or an argument or file is bad.

use std::path::PathBuf;
use std::process::ExitCode;

use wolf_core::save::NativeSave;
use wolf_core::variables::EventScope;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Number variables compared, `V[0..NUMBERS]`.
const NUMBERS: u32 = 400;
/// String variables compared, `S[0..STRINGS]`.
const STRINGS: u32 = 10;
/// Ticks stepped when `--ticks` is absent.
const DEFAULT_TICKS: usize = 60;

struct Args {
    data_dir: PathBuf,
    save: PathBuf,
    ticks: usize,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let (mut data_dir, mut save, mut ticks) = (None, None, DEFAULT_TICKS);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--save" => save = Some(PathBuf::from(value("--save")?)),
            "--ticks" => {
                ticks = value("--ticks")?
                    .parse()
                    .map_err(|_| "--ticks needs a whole number".to_owned())?;
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        data_dir: data_dir.ok_or("--data-dir <DIR> is required")?,
        save: save.ok_or("--save <SaveData01.sav> is required")?,
        ticks,
    })
}

fn run(args: &[String]) -> Result<bool, String> {
    let args = parse_args(args)?;
    if !args.data_dir.is_dir() {
        return Err(format!("{} is not a directory", args.data_dir.display()));
    }
    let bytes =
        std::fs::read(&args.save).map_err(|error| format!("{}: {error}", args.save.display()))?;

    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&args.data_dir))));
    for _ in 0..args.ticks {
        host.step();
    }
    let save = NativeSave::parse(&bytes)
        .map_err(|error| format!("{}: not a native save: {error}", args.save.display()))?
        .with_encoding(host.events.world.text_encoding);

    let scope = EventScope {
        map_id: 0,
        event_id: 0,
    };
    let variables = &host.events.world.variables;
    let mut differing = 0usize;
    let mut nonzero = Vec::new();
    for i in 0..NUMBERS {
        let raw = 2_000_000 + i32::try_from(i).unwrap_or(0);
        let ours = variables.get_int(scope, raw);
        let native = save.get_int(raw).unwrap_or(0);
        if native != 0 {
            nonzero.push((i, native));
        }
        if ours != native {
            differing += 1;
            println!("V[{i}] differs: (idx {i}, easywolf {ours}, native {native})");
        }
    }
    for i in 0..STRINGS {
        let raw = 3_000_000 + i32::try_from(i).unwrap_or(0);
        let ours = variables.string(i);
        let native = save.get_string(raw).unwrap_or_default();
        if ours != native {
            differing += 1;
            println!("S[{i}] differs: (idx {i}, easywolf {ours:?}, native {native:?})");
        }
    }
    println!("native non-zero V[i]: {} of {NUMBERS}", nonzero.len());
    for (i, value) in &nonzero {
        println!("  V[{i}] = {value}");
    }
    println!(
        "{differing} difference(s) over V[0..{NUMBERS}] and S[0..{STRINGS}] after {} ticks",
        args.ticks
    );
    Ok(differing == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("compare_torture_save: {error}");
            ExitCode::FAILURE
        }
    }
}
