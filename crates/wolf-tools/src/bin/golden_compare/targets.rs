//! The reference games, and where their scripts and goldens are found.

use std::path::PathBuf;

/// The share of differing pixels above which `--compare-gpu` marks a checkpoint.
pub(crate) const PARITY_REPORT_PERCENT: f64 = 0.1;

pub(crate) const TARGETS_DIR: &str = ".targets";

/// The capture scripts shipped in this repository (`sample*.toml`, `typography_calibration.toml`).
pub(crate) const SCRIPTS_DIR: &str = "tools/golden_capture/scripts";

/// Where the scripts of the other reference games live, beside this checkout (looked up after [`SCRIPTS_DIR`]).
pub(crate) const PRIVATE_SCRIPTS_DIR: &str = "golden_scripts";

/// Names another folder to look in instead of [`PRIVATE_SCRIPTS_DIR`].
pub(crate) const PRIVATE_SCRIPTS_ENV: &str = "EASYWOLF_PRIVATE_SCRIPTS_DIR";

/// The folders a script is looked up in, in order: the public one, then the private one
/// (`EASYWOLF_PRIVATE_SCRIPTS_DIR` when set and not empty, else [`PRIVATE_SCRIPTS_DIR`]).
pub(crate) fn script_dirs() -> Vec<PathBuf> {
    let private = std::env::var_os(PRIVATE_SCRIPTS_ENV)
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from(PRIVATE_SCRIPTS_DIR), PathBuf::from);
    vec![PathBuf::from(SCRIPTS_DIR), private]
}

/// The first `<name>.toml` that exists in `dirs`; when none does, the path in the first folder, so an error
/// names the public location.
pub(crate) fn find_script(dirs: &[PathBuf], name: &str) -> PathBuf {
    let file = format!("{name}.toml");
    dirs.iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            dirs.first()
                .map_or_else(|| PathBuf::from(&file), |dir| dir.join(&file))
        })
}

/// Reference games: the alias and the reference-games folder.
pub(crate) const TARGETS: [(&str, &str); 4] = [
    ("sample", "wolf_game"),
    ("v200", "v200"),
    ("v3", "wolf_game_v3"),
    ("v300_utf8", "v300_utf8"),
];

/// Reference games named on request and left out of the default run: they have no goldens yet
/// (v3.735 is kept beside v3.733 to diff the two builds; `sample_ja` is the official v3.736 Japanese sample).
pub(crate) const OPT_IN_TARGETS: [(&str, &str); 2] = [
    ("v3735", "wolf_game_v3735_ja"),
    ("sample_ja", "sample_ja_raw"),
];

/// Scripts that start from a loaded save: the alias, the reference-games folder and the capture driver's target.
/// `--target` accepts them; the default run (no `--target`) does not include them.
pub(crate) const SCRIPT_TARGETS: [(&str, &str, &str); 10] = [
    ("sample_load", "wolf_game", "sample"),
    ("v3_load", "wolf_game_v3", "v3"),
    ("v300_utf8_load", "v300_utf8", "v300_utf8"),
    ("v300_utf8_load_z", "v300_utf8", "v300_utf8"),
    // The same scripts started from the engine-written seeds (`just write-seed`, `seeds_engine/`).
    ("sample_load_eng", "wolf_game", "sample"),
    ("v3_load_eng", "wolf_game_v3", "v3"),
    ("v300_utf8_load_eng", "v300_utf8", "v300_utf8"),
    // The seeds written after a map transfer (`just write-seed --map`, `seeds_xfer/`): the load lands on another map.
    ("sample_load_xfer", "wolf_game", "sample"),
    ("v3_load_xfer", "wolf_game_v3", "v3"),
    ("v300_utf8_load_xfer", "v300_utf8", "v300_utf8"),
];

pub(crate) fn target_folder(alias: &str) -> Option<&'static str> {
    TARGETS
        .iter()
        .chain(&OPT_IN_TARGETS)
        .find(|(name, _)| *name == alias)
        .map(|(_, folder)| *folder)
        .or_else(|| {
            SCRIPT_TARGETS
                .iter()
                .find(|(name, ..)| *name == alias)
                .map(|(_, folder, _)| *folder)
        })
}

/// The `just golden-capture` arguments that make an alias's goldens.
pub(crate) fn capture_command(alias: &str) -> String {
    SCRIPT_TARGETS
        .iter()
        .find(|(name, ..)| *name == alias)
        .map_or_else(
            || format!("just golden-capture {alias} {alias}"),
            |(name, _, capture)| format!("just golden-capture {capture} {name}"),
        )
}

// ---------------------------------------------------------------------------
// Save-state catalog
// ---------------------------------------------------------------------------
