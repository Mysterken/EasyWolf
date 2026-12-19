//! Loads native `.sav` files and reports what each one is, one JSON object per line.
//!
//! ```text
//! check_saves FILE...
//! ```
//!
//! Per file: the container (`V2`, `V3ThreePass`, `V3`), the version magic of its header record, the
//! title, the size of the state records, and whether it opens, writes back and opens again to the
//! same content (`roundtrip`). The exit code is 1 when a file fails to load, 2 for a usage error.
//! Saves are read only; nothing is written.

use std::process::ExitCode;

use serde_json::json;
use wolf_core::save::{NativeContainer, NativeSave};

fn container_name(container: NativeContainer) -> &'static str {
    match container {
        NativeContainer::V2 => "V2",
        NativeContainer::V3ThreePass => "V3ThreePass",
        NativeContainer::V3 { .. } => "V3",
    }
}

fn check(path: &str) -> (bool, serde_json::Value) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                false,
                json!({"file": path, "ok": false, "error": error.to_string()}),
            );
        }
    };
    let save = match NativeSave::parse(&bytes) {
        Ok(save) => save,
        Err(error) => {
            return (
                false,
                json!({"file": path, "ok": false, "size": bytes.len(), "error": format!("{error:?}")}),
            );
        }
    };
    let again = NativeSave::parse(&save.to_bytes());
    let roundtrip = again.is_ok_and(|other| other.state() == save.state());
    (
        roundtrip,
        json!({
            "file": path,
            "ok": roundtrip,
            "size": bytes.len(),
            "container": container_name(save.container),
            "version_magic": save.header.version_magic,
            "title": save.header.title(),
            "state_len": save.state().len(),
            "roundtrip": roundtrip,
        }),
    )
}

fn main() -> ExitCode {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: check_saves FILE...");
        return ExitCode::from(2);
    }
    let mut all_ok = true;
    for file in &files {
        let (ok, line) = check(file);
        all_ok &= ok;
        println!("{line}");
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
