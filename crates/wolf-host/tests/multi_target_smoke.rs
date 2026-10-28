//! Headless smoke step on every reference game in `.targets/`.
//!
//! Each target is loaded through the same path the desktop and explorer hosts
//! use, then simulated for a few ticks with no input. A target whose folder is
//! absent (a synthetic CI checkout has no `.targets/`) is skipped.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Simulation ticks run on each target.
const SMOKE_TICKS: u32 = 30;

/// Alias and `Data` folder (relative to `.targets/`) of each reference game.
const TARGETS: [(&str, &str); 4] = [
    ("sample", "wolf_game/Data"),
    ("mf", "mad_father/Data"),
    ("v3", "wolf_game_v3/Data"),
    ("mayoroba", "mayoroba/Data"),
];

fn smoke(alias: &str, data: &str) {
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(data);
    if !data_dir.is_dir() {
        eprintln!("skipped {alias}: {} not found", data_dir.display());
        return;
    }

    let files = open_dir_files(&data_dir);
    let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
    let mut host = EngineHost::new(loaded);
    for _ in 0..SMOKE_TICKS {
        host.step();
    }

    let skipped: Vec<String> = host
        .skipped
        .iter()
        .map(|command| host.describe(command))
        .collect();
    assert!(
        skipped.is_empty(),
        "{alias}: skipped opcodes within {SMOKE_TICKS} ticks: {skipped:?}"
    );
}

#[test]
fn sample_game_smoke() {
    smoke(TARGETS[0].0, TARGETS[0].1);
}

#[test]
fn v200_layout_smoke() {
    smoke(TARGETS[1].0, TARGETS[1].1);
}

#[test]
fn woditor_v3_smoke() {
    smoke(TARGETS[2].0, TARGETS[2].1);
}

#[test]
fn v300_utf8_smoke() {
    smoke(TARGETS[3].0, TARGETS[3].1);
}
