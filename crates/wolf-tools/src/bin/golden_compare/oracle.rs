//! The state oracle: the engine's variables against the save the original wrote.

use crate::save_golden::SeedSave;
use std::path::Path;
use wolf_core::{MemorySaves, SaveData, VariableStore};
use wolf_host::EngineHost;
use wolf_parsers::WolfEncoding;

/// The engine's V / S against the `.sav` Game.exe wrote, at one point of the replay.
pub(crate) struct OracleResult {
    /// Which capture the save came from: `golden` (the promoted run) or `run N`.
    pub(crate) source: String,
    pub(crate) file: String,
    pub(crate) tick: u64,
    /// The engine side is the save its own command 220 wrote, not the live
    /// variables at `tick` ([`engine_variables`]).
    pub(crate) snapshot: bool,
    pub(crate) numbers: usize,
    pub(crate) strings: usize,
    /// Non-zero numbers in the save, and in the engine's whole store.
    pub(crate) native_nonzero: usize,
    pub(crate) engine_nonzero: usize,
    /// `V[n]` / `S[n]` lines where the engine differs from the save.
    pub(crate) mismatches: Vec<String>,
    /// Why nothing was compared (no save, unreadable, no variable store).
    pub(crate) unavailable: Option<String>,
}

/// The variables the engine is compared by, and whether they are its own save.
///
/// Game.exe writes a `.sav` where the game's own command 220 runs (the v2 game's
/// `AutoSave.sav` at the end of the nursery intro event), so the file is the
/// state at that command, not at the oracle step several events later. When
/// the engine's 220 wrote `Save/<file>` into `saves`, that snapshot is what
/// the save is compared with; otherwise (no 220 yet, or a file that is not a
/// save) the live store is.
pub(crate) fn engine_variables(
    live: &VariableStore,
    saves: &MemorySaves,
    file: &str,
    seed: Option<&SeedSave>,
    encoding: WolfEncoding,
) -> (VariableStore, bool) {
    // The seed's own file in the saves is what the game started with, not something the engine wrote.
    saves
        .file(&format!("Save/{file}"))
        .filter(|bytes| seed.and_then(|seed| seed.bytes(file)) != Some(bytes.as_slice()))
        .and_then(|bytes| SaveData::from_bytes(&bytes, encoding))
        .map_or_else(|| (live.clone(), false), |data| (data.variables, true))
}

/// Reads `file` from the goldens' `Save/` and compares every number and string
/// variable it holds with the engine's. Map-event self variables, system
/// variables and the common events' self variables are not compared: the
/// numbers and strings of `NativeSave::parse_variables` are what a save holds
/// for them.
pub(crate) fn run_oracle(
    host: &EngineHost,
    saves: &MemorySaves,
    path: &Path,
    source: &str,
    file: &str,
    tick: u64,
    seed: Option<&SeedSave>,
) -> OracleResult {
    let (engine, snapshot) = engine_variables(
        &host.events.world.variables,
        saves,
        file,
        seed,
        host.events.world.text_encoding,
    );
    let mut result = OracleResult {
        source: source.to_owned(),
        file: file.to_owned(),
        tick,
        snapshot,
        numbers: 0,
        strings: 0,
        native_nonzero: 0,
        engine_nonzero: engine.globals.values().filter(|&&value| value != 0).count(),
        mismatches: Vec::new(),
        unavailable: None,
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            result.unavailable = Some(format!("{}: {error}", path.display()));
            return result;
        }
    };
    // The strings of a native save are in the game's text encoding (inferred).
    let parsed = wolf_core::save::NativeSave::parse(&bytes)
        .map(|save| save.with_encoding(host.events.world.text_encoding))
        .map_err(|error| error.to_string())
        .and_then(|save| save.parse_variables().map_err(|error| error.to_string()));
    let native = match parsed {
        Ok((native, _commons)) => native,
        Err(why) => {
            result.unavailable = Some(format!("{}: {why}", path.display()));
            return result;
        }
    };
    let engine = &engine;
    let mut numbers: Vec<_> = native.globals.iter().collect();
    numbers.sort_unstable();
    for (n, &value) in numbers {
        result.numbers += 1;
        result.native_nonzero += usize::from(value != 0);
        let ours = engine.globals.get(&n).copied().unwrap_or(0);
        if ours != value {
            result
                .mismatches
                .push(format!("V[{n}] native {value}, engine {ours}"));
        }
    }
    let mut strings: Vec<_> = native.strings.iter().collect();
    strings.sort_unstable();
    for (n, value) in strings {
        result.strings += 1;
        let ours = engine.strings.get(&n).map_or("", String::as_str);
        if ours != value {
            result
                .mismatches
                .push(format!("S[{n}] native {value:?}, engine {ours:?}"));
        }
    }
    // An empty comparison must not read as agreement.
    if result.numbers + result.strings == 0 && result.unavailable.is_none() {
        result.unavailable = Some(format!(
            "{}: NativeSave read no variables from this save",
            path.display()
        ));
    }
    result
}

/// Prints one oracle comparison; the number of failures it counts (0 or 1).
pub(crate) fn print_oracle(
    alias: &str,
    oracle: &OracleResult,
    previous: &mut Vec<String>,
) -> usize {
    const SHOWN: usize = 25;
    if let Some(why) = &oracle.unavailable {
        println!(
            "[oracle] {alias} {} ({}) at tick {}: not compared ({why})",
            oracle.file, oracle.source, oracle.tick
        );
        return 0;
    }
    let (real, run_dependent) = split_run_dependent(&oracle.mismatches);
    println!(
        "[oracle] {alias} {} ({}) at tick {}{}: {} number(s) and {} string(s) compared, {} mismatch(es), \
         {} run-dependent (non-zero numbers: save {}, engine {})",
        oracle.file,
        oracle.source,
        oracle.tick,
        if oracle.snapshot {
            " against the engine's own save"
        } else {
            ""
        },
        oracle.numbers,
        oracle.strings,
        real.len(),
        run_dependent.len(),
        oracle.native_nonzero,
        oracle.engine_nonzero
    );
    if !oracle.mismatches.is_empty() && *previous == oracle.mismatches {
        println!("           (the same mismatches as above)");
    } else {
        for line in real.iter().take(SHOWN) {
            println!("           {line}");
        }
        if real.len() > SHOWN {
            println!("           ... {} more", real.len() - SHOWN);
        }
        for line in &run_dependent {
            println!("           {line}  [run-dependent]");
        }
    }
    previous.clone_from(&oracle.mismatches);
    usize::from(!real.is_empty())
}

/// The variables that differ between native runs (the random number state and values
/// derived from the clock): a mismatch on one is reported, not counted as a failure.
pub(crate) const RUN_DEPENDENT_VARIABLES: [&str; 5] = ["V[0]", "V[1]", "V[2]", "V[3]", "V[44]"];

/// `mismatches` split into the real ones and those on [`RUN_DEPENDENT_VARIABLES`].
pub(crate) fn split_run_dependent(mismatches: &[String]) -> (Vec<&str>, Vec<&str>) {
    mismatches.iter().map(String::as_str).partition(|line| {
        !RUN_DEPENDENT_VARIABLES.iter().any(|name| {
            line.strip_prefix(name)
                .is_some_and(|rest| rest.starts_with(' '))
        })
    })
}
