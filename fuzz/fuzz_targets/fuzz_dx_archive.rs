// fuzz/fuzz_targets/fuzz_dx_archive.rs
#![no_main]

use libfuzzer_sys::fuzz_target;
use wolf_parsers::WolfArchive;

/// Entries read per input: enough to reach the decompressors, few enough that one run stays fast.
const READ_LIMIT: usize = 4;

fuzz_target!(|data: &[u8]| {
    // The archive is opened in memory only, as the engine does; nothing is written to disk.
    let Ok(archive) = WolfArchive::open(data) else {
        return;
    };
    let names: Vec<String> = archive
        .names()
        .take(READ_LIMIT)
        .map(str::to_owned)
        .collect();
    for name in &names {
        let _ = archive.read(data, name);
    }
});
