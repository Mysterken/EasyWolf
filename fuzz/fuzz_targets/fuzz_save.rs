// fuzz/fuzz_targets/fuzz_save.rs
#![no_main]

use libfuzzer_sys::fuzz_target;
use wolf_parsers::save_cipher::{NativeSaveCipher, SaveHeaderRecord};

fuzz_target!(|data: &[u8]| {
    // The save container: the v2 and v3 envelopes, then the header record inside the
    // payload they open, and the same record read straight from the raw bytes.
    if let Ok(payload) = NativeSaveCipher::decrypt_v2(data) {
        let _ = SaveHeaderRecord::parse(&payload);
    }
    if let Ok(payload) = NativeSaveCipher::decrypt_v3(data) {
        let _ = SaveHeaderRecord::parse(&payload);
    }
    let _ = NativeSaveCipher::decrypt_v2_payload(data);
    let _ = NativeSaveCipher::decrypt_v3_payload(data);
    let _ = SaveHeaderRecord::parse(data);
});
