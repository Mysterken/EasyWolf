//! `NativeStream` against the native saves the engine writes for every decoded layout, the v2
//! game's (`0x7D`) among them: parse then write gives the decoded state back byte for byte, and
//! a `NativeSave` of the rewritten stream parses back to the same state and tail.

use wolf_core::save::{NativeSave, StateLayout};

use crate::native_writer::{Slot, slots};

/// The first offset at which two streams differ, or the shorter length.
fn first_difference(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()))
}

/// Parses `slot`, writes its stream back and reopens it, in every way the test pins.
fn check_slot(slot: &Slot) -> Result<(), String> {
    let name = &slot.name;
    let save = NativeSave::parse(&slot.bytes)
        .map_err(|error| format!("{name}: not a native save: {error}"))?
        .with_encoding(slot.encoding);
    assert_eq!(
        StateLayout::from_magic(save.header.version_magic),
        Some(slot.layout),
        "{name}"
    );
    let stream = save
        .native_stream()
        .map_err(|error| format!("{name}: parse failed: {error}"))?;
    if stream.layout != slot.layout {
        return Err(format!("{name}: layout {:?}", stream.layout));
    }
    let written = stream.write();
    if written != save.state() {
        return Err(format!(
            "{name}: rewritten stream differs from offset {} ({} and {} bytes)",
            first_difference(&written, save.state()),
            written.len(),
            save.state().len()
        ));
    }
    let rewritten = NativeSave::new(save.header.clone(), written.clone(), save.keys)
        .with_container(save.container)
        .with_encoding(slot.encoding);
    let reopened = NativeSave::parse(&rewritten.to_bytes())
        .map_err(|error| format!("{name}: rewritten container: {error:?}"))?
        .with_encoding(slot.encoding);
    if reopened.state() != written {
        Err(format!("{name}: container changed the stream"))
    } else if reopened.native_state() != save.native_state() {
        Err(format!("{name}: NativeState differs after the container"))
    } else if reopened.native_tail() != save.native_tail() {
        Err(format!("{name}: NativeTail differs after the container"))
    } else if reopened.native_stream() != Ok(stream) {
        Err(format!("{name}: stream differs after the container"))
    } else {
        Ok(())
    }
}

#[test]
fn every_native_stream_survives_parse_and_write() {
    let slots = slots();
    assert_eq!(slots.len(), 4, "one save per decoded layout");
    let failures: Vec<String> = slots
        .iter()
        .filter_map(|slot| check_slot(slot).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
