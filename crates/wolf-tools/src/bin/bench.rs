//! Headless frame benchmark (`just bench`): plays a game without a window for a fixed number of
//! ticks, rendering after each one, and prints the latency percentiles of every phase the engine
//! measures (`EngineHost::phase_times`), then the time to read and decode every picture of the game
//! at once on the worker threads.
//!
//! ```text
//! bench [DATA_DIR] [--ticks N] [--warmup N] [--press-every N]
//! ```
//!
//! `DATA_DIR` is a game's `Data` folder (default: `EASYWOLF_DATA_DIR`, else the blank project
//! fixture). The run is deterministic: no clock drives the game, and with `--press-every N` the
//! confirm key is pressed for one tick every `N` ticks (past a title screen, through messages).
//! `--warmup` ticks (default 60) run before the measuring starts, so the boot's loads do not
//! count. Percentiles are by nearest rank; P99.9 is the "1% low" of a frame-time chart.
//!
//! The picture sweep reads (decrypting and unpacking a `.wolf` entry) and decodes every `.png` of
//! `Picture/` and `CharaChip/` on Rayon's threads. `RAYON_NUM_THREADS=1 just bench` gives the
//! single-thread figure to compare it with.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;
use wolf_core::InputSnapshot;
use wolf_host::assets::load_picture_texture;
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_tools::game_data;

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq)]
struct Options {
    data_dir: PathBuf,
    ticks: usize,
    warmup: usize,
    press_every: Option<usize>,
}

fn default_data_dir() -> PathBuf {
    std::env::var_os("EASYWOLF_DATA_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(
            || {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../wolf-parsers/tests/fixtures/blank_project/Data")
            },
            PathBuf::from,
        )
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        data_dir: default_data_dir(),
        ticks: 600,
        warmup: 60,
        press_every: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut number = |name: &str| -> Result<usize, String> {
            args.next()
                .and_then(|value| value.parse().ok())
                .ok_or_else(|| format!("{name} needs a number"))
        };
        match arg.as_str() {
            "--ticks" => options.ticks = number("--ticks")?.max(1),
            "--warmup" => options.warmup = number("--warmup")?,
            "--press-every" => options.press_every = Some(number("--press-every")?.max(2)),
            flag if flag.starts_with("--") => return Err(format!("unknown flag {flag}")),
            // `just bench` passes an empty game when none is set.
            "" => {}
            dir => options.data_dir = PathBuf::from(dir),
        }
    }
    Ok(options)
}

/// The value at `per_mille` thousandths (0..=1000: 500 is P50, 999 is P99.9) of `sorted`, by
/// nearest rank; 0 for no values.
fn percentile(sorted: &[u64], per_mille: usize) -> u64 {
    let rank = (per_mille.min(1000) * sorted.len()).div_ceil(1000);
    sorted
        .get(rank.clamp(1, sorted.len().max(1)) - 1)
        .copied()
        .unwrap_or(0)
}

/// One table row: the phase, then P50, P95, P99, P99.9 and the worst, in microseconds.
fn row(name: &str, mut samples: Vec<u64>) -> String {
    samples.sort_unstable();
    let at = |p| percentile(&samples, p);
    format!(
        "{name:<10} {:>9} {:>9} {:>9} {:>9} {:>9}",
        at(500),
        at(950),
        at(990),
        at(999),
        samples.last().copied().unwrap_or(0)
    )
}

/// The samples of a run, one per frame.
#[derive(Debug, Default)]
struct Samples {
    vm: Vec<u64>,
    prep: Vec<u64>,
    render: Vec<u64>,
    ui: Vec<u64>,
    frame: Vec<u64>,
}

fn micros(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Plays `ticks` ticks, a render after each, and returns what each frame took.
fn play(host: &mut EngineHost, ticks: usize, press_every: Option<usize>) -> Samples {
    let mut samples = Samples::default();
    for tick in 0..ticks {
        host.input = InputSnapshot {
            action: press_every.is_some_and(|every| tick % every == 0),
            ..InputSnapshot::default()
        };
        let began = Instant::now();
        host.step();
        host.render();
        samples.frame.push(micros(began));
        if let Some(phases) = host.phase_times() {
            samples.vm.push(phases.vm_us);
            samples.prep.push(phases.scene_prep_us);
            samples.render.push(phases.render_us);
            samples.ui.push(phases.ui_us);
        }
    }
    host.input = InputSnapshot::default();
    samples
}

/// The `.png` files directly inside `Picture/` and `CharaChip/` (and their first level of folders).
fn picture_files(files: &dyn GameFiles) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec!["Picture".to_owned(), "CharaChip".to_owned()];
    let mut depth = 0;
    while !folders.is_empty() && depth < 2 {
        let mut below = Vec::new();
        for folder in folders {
            for entry in files.list(&folder) {
                if entry.to_ascii_lowercase().ends_with(".png") {
                    found.push(entry);
                } else if !entry.contains('.') {
                    below.push(entry);
                }
            }
        }
        folders = below;
        depth += 1;
    }
    found
}

fn run(options: &Options) -> Result<(), String> {
    if !options.data_dir.is_dir() {
        return Err(format!("{}: not a folder", options.data_dir.display()));
    }
    let began = Instant::now();
    let files: Arc<dyn GameFiles> = open_dir_files(&options.data_dir);
    let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
    game_data::require_game(&loaded, &options.data_dir)?;
    let title = loaded.title.clone();
    let mut host = EngineHost::new(loaded);
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    let boot_ms = micros(began) / 1000;
    play(&mut host, options.warmup, options.press_every);
    let samples = play(&mut host, options.ticks, options.press_every);

    println!("game: {title} ({})", options.data_dir.display());
    println!(
        "boot: {boot_ms} ms | ticks: {} (+{} warm-up) | threads: {}",
        options.ticks,
        options.warmup,
        rayon::current_num_threads()
    );
    println!(
        "{:<10} {:>9} {:>9} {:>9} {:>9} {:>9}",
        "phase (us)", "P50", "P95", "P99", "P99.9", "max"
    );
    println!("{}", row("vm", samples.vm));
    println!("{}", row("scene_prep", samples.prep));
    println!("{}", row("render", samples.render));
    println!("{}", row("ui", samples.ui));
    println!("{}", row("frame", samples.frame));

    let pictures = picture_files(&*files);
    let began = Instant::now();
    let decoded = pictures
        .par_iter()
        .filter(|file| load_picture_texture(&*files, file).is_some())
        .count();
    println!(
        "picture sweep: {decoded}/{} decoded in {} ms",
        pictures.len(),
        micros(began) / 1000
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args).and_then(|options| run(&options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bench: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_by_nearest_rank() {
        let samples: Vec<u64> = (1..=1000).collect();
        assert_eq!(percentile(&samples, 500), 500);
        assert_eq!(percentile(&samples, 950), 950);
        assert_eq!(percentile(&samples, 990), 990);
        assert_eq!(percentile(&samples, 999), 999);
        assert_eq!(percentile(&samples, 1000), 1000);
        assert_eq!(percentile(&[7], 999), 7);
        assert_eq!(percentile(&[], 500), 0);
    }

    #[test]
    fn the_command_line_is_read() {
        let args = |list: &[&str]| list.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
        let options = parse(&args(&["Data", "--ticks", "30", "--press-every", "1"])).unwrap();
        assert_eq!(options.data_dir, PathBuf::from("Data"));
        assert_eq!((options.ticks, options.press_every), (30, Some(2)));
        assert!(parse(&args(&["--ticks"])).is_err());
        assert!(parse(&args(&["--fast"])).is_err());
    }

    #[test]
    fn the_blank_project_plays_and_every_phase_is_measured() {
        let options = Options {
            ticks: 20,
            warmup: 2,
            ..parse(&[]).unwrap()
        };
        let options = Options {
            data_dir: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data"),
            ..options
        };
        let files = open_dir_files(&options.data_dir);
        let mut host = EngineHost::new(AssetLoader::load_from(Some(files)));
        let samples = play(&mut host, options.ticks, Some(5));
        assert_eq!(samples.frame.len(), 20);
        assert_eq!(samples.vm.len(), 20, "a phase sample per frame");
        assert_eq!(samples.render.len(), 20);
    }
}
