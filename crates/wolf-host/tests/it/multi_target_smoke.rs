//! Headless smoke step on each official sample game.
//!
//! Each sample is loaded through the same path the desktop and explorer hosts use, then simulated
//! for a few ticks with no input. A sample that is not installed is skipped.

use std::sync::Arc;

use wolf_host::{AssetLoader, EngineHost, open_dir_files};

/// Simulation ticks run on each sample.
const SMOKE_TICKS: u32 = 30;

fn smoke(sample: &str) {
    let Some(data_dir) = crate::fixtures::path(&format!("{sample}/Data")) else {
        return;
    };

    let files = open_dir_files(&data_dir);
    let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
    let mut host = EngineHost::new(loaded);
    for _ in 0..SMOKE_TICKS {
        host.step();
    }

    let skipped: Vec<String> = host
        .skipped()
        .iter()
        .map(|command| host.describe(command))
        .collect();
    assert!(
        skipped.is_empty(),
        "{sample}: skipped opcodes within {SMOKE_TICKS} ticks: {skipped:?}"
    );
}

#[test]
fn the_ja_sample_smoke() {
    smoke("sample_ja");
}

#[test]
fn the_en_sample_smoke() {
    smoke("sample_en");
}
