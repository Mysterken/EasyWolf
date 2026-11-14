//! `NativeStream` against every native save of the frozen fixtures: parse then write
//! gives the decoded state back byte for byte, and a `NativeSave` of the
//! rewritten stream parses back to the same state and tail, in every decoded
//! layout, the v2 game's (`0x7D`) among them. Skipped when the fixtures are absent.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use wolf_core::save::{NativeSave, StateLayout};
use wolf_parsers::WolfEncoding;

fn saves_under(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            saves_under(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "sav") {
            found.push(path);
        }
    }
}

/// The first offset at which two streams differ, or the shorter length.
fn first_difference(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()))
}

/// What one `.sav` file came to.
enum FileResult {
    Success,
    OtherLayout,
    NotNative,
    Failure(String),
}

/// Parses `file`, writes its stream back and reopens it, in every way the test pins.
fn check_file(targets: &Path, file: &Path) -> FileResult {
    let name = file
        .strip_prefix(targets)
        .unwrap_or(file)
        .display()
        .to_string();
    // A frozen save that differs from the manifest panics here, naming it.
    let _ = crate::fixtures::path(&name.replace('\\', "/"));
    let Ok(bytes) = std::fs::read(file) else {
        return FileResult::Failure(format!("{name}: unreadable"));
    };
    let Ok(save) = NativeSave::parse(&bytes) else {
        return FileResult::NotNative;
    };
    let Some(layout) = StateLayout::from_magic(save.header.version_magic) else {
        return FileResult::OtherLayout;
    };
    let save = save.with_encoding(WolfEncoding::Utf8);
    let stream = match save.native_stream() {
        Ok(stream) => stream,
        Err(error) => return FileResult::Failure(format!("{name}: parse failed: {error}")),
    };
    if stream.layout != layout {
        return FileResult::Failure(format!("{name}: layout {:?}", stream.layout));
    }
    let written = stream.write();
    if written != save.state() {
        return FileResult::Failure(format!(
            "{name}: rewritten stream differs from offset {} ({} and {} bytes)",
            first_difference(&written, save.state()),
            written.len(),
            save.state().len()
        ));
    }
    let rewritten = NativeSave::new(save.header.clone(), written.clone(), save.keys)
        .with_container(save.container)
        .with_encoding(WolfEncoding::Utf8);
    let reopened = match NativeSave::parse(&rewritten.to_bytes()) {
        Ok(reopened) => reopened.with_encoding(WolfEncoding::Utf8),
        Err(error) => {
            return FileResult::Failure(format!("{name}: rewritten container: {error:?}"));
        }
    };
    if reopened.state() != written {
        FileResult::Failure(format!("{name}: container changed the stream"))
    } else if reopened.native_state() != save.native_state() {
        FileResult::Failure(format!("{name}: NativeState differs after the container"))
    } else if reopened.native_tail() != save.native_tail() {
        FileResult::Failure(format!("{name}: NativeTail differs after the container"))
    } else if reopened.native_stream() != Ok(stream) {
        FileResult::Failure(format!("{name}: stream differs after the container"))
    } else {
        FileResult::Success
    }
}

#[test]
fn every_native_stream_survives_parse_and_write() {
    let targets = crate::fixtures::root();
    let mut files = Vec::new();
    saves_under(&targets, &mut files);
    files.sort();
    if files.is_empty() {
        eprintln!("skipped: no frozen saves under {}", targets.display());
        return;
    }
    let results: Vec<FileResult> = files
        .par_iter()
        .map(|file| check_file(&targets, file))
        .collect();
    let (mut round_trips, mut other_layout, mut not_native) = (0, 0, 0);
    let mut failures = Vec::new();
    for result in results {
        match result {
            FileResult::Success => round_trips += 1,
            FileResult::OtherLayout => other_layout += 1,
            FileResult::NotNative => not_native += 1,
            FileResult::Failure(message) => failures.push(message),
        }
    }
    eprintln!(
        "native streams: {round_trips} round trip, {other_layout} of another layout (skipped), \
         {not_native} not a native container, {} failed, of {} .sav files",
        failures.len(),
        files.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(round_trips > 0, "no native stream was checked");
}
