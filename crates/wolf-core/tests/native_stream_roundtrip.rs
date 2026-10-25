// crates/wolf-core/tests/native_stream_roundtrip.rs
//! `NativeStream` against every native save under `.targets`
//! (E.5 steps 1 and 2): parse then write
//! gives the decoded state back byte for byte, and a `NativeSave` of the
//! rewritten stream parses back to the same state and tail. a v2.x Wolf game's
//! layout (`0x7D`) is skipped. Skipped when `.targets` is absent.

use std::path::{Path, PathBuf};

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

#[test]
fn every_native_stream_survives_parse_and_write() {
    let targets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets");
    let mut files = Vec::new();
    saves_under(&targets, &mut files);
    files.sort();
    if files.is_empty() {
        eprintln!("skipped: no saves under {}", targets.display());
        return;
    }
    let (mut round_trips, mut other_layout, mut not_native) = (0, 0, 0);
    let mut failures = Vec::new();
    for file in &files {
        let name = file
            .strip_prefix(&targets)
            .unwrap_or(file)
            .display()
            .to_string();
        let Ok(bytes) = std::fs::read(file) else {
            failures.push(format!("{name}: unreadable"));
            continue;
        };
        let Ok(save) = NativeSave::parse(&bytes) else {
            not_native += 1;
            continue;
        };
        let Some(layout) = StateLayout::from_magic(save.header.version_magic)
            .filter(|layout| layout.has_native_stream())
        else {
            other_layout += 1;
            continue;
        };
        let save = save.with_encoding(WolfEncoding::Utf8);
        let stream = match save.native_stream() {
            Ok(stream) => stream,
            Err(error) => {
                failures.push(format!("{name}: parse failed: {error}"));
                continue;
            }
        };
        if stream.layout != layout {
            failures.push(format!("{name}: layout {:?}", stream.layout));
        }
        let written = stream.write();
        if written != save.state() {
            failures.push(format!(
                "{name}: rewritten stream differs from offset {} ({} and {} bytes)",
                first_difference(&written, save.state()),
                written.len(),
                save.state().len()
            ));
            continue;
        }
        let rewritten = NativeSave::new(save.header.clone(), written.clone(), save.keys)
            .with_container(save.container)
            .with_encoding(WolfEncoding::Utf8);
        let reopened = match NativeSave::parse(&rewritten.to_bytes()) {
            Ok(reopened) => reopened.with_encoding(WolfEncoding::Utf8),
            Err(error) => {
                failures.push(format!("{name}: rewritten container: {error:?}"));
                continue;
            }
        };
        if reopened.state() != written {
            failures.push(format!("{name}: container changed the stream"));
        } else if reopened.native_state() != save.native_state() {
            failures.push(format!("{name}: NativeState differs after the container"));
        } else if reopened.native_tail() != save.native_tail() {
            failures.push(format!("{name}: NativeTail differs after the container"));
        } else if reopened.native_stream() != Ok(stream) {
            failures.push(format!("{name}: stream differs after the container"));
        } else {
            round_trips += 1;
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
