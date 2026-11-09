// fuzz/fuzz_targets/fuzz_map.rs
#![no_main]

use libfuzzer_sys::fuzz_target;
use wolf_parsers::WolfMap;

fuzz_target!(|data: &[u8]| {
    // An error is the right answer for bytes that are not a map; only a panic is a finding.
    let _ = WolfMap::from_bytes(data);
});
