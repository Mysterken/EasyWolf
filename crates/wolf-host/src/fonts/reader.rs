//! Readers for the fonts the engine reads only when a glyph first needs them.

use wolf_render::FontReader;

/// How many bytes of a font held in memory identify it in a [`FontReader`]'s key: its table
/// directory, which holds a checksum of every table, is at the start.
const FONT_KEY_PREFIX: usize = 64 << 10;

/// A reader of face `index` of the font `source`. A font file is read from disk when the reader
/// runs, so none of its bytes are held before; a font in memory is shared, not copied.
pub(super) fn font_reader(source: &fontdb::Source, index: u32) -> FontReader {
    match source.clone() {
        fontdb::Source::Binary(data) => {
            let bytes: &[u8] = (*data).as_ref();
            let head = bytes.get(..FONT_KEY_PREFIX).unwrap_or(bytes);
            let key = format!("data:{}:{:016x}#{index}", bytes.len(), stable_hash(head));
            FontReader::new(key, move |load| load((*data).as_ref(), index))
        }
        #[cfg(not(target_arch = "wasm32"))]
        fontdb::Source::File(path) => {
            FontReader::new(format!("file:{}#{index}", path.display()), move |load| {
                match std::fs::read(&path) {
                    Ok(bytes) => load(&bytes, index),
                    Err(error) => log::info!("{}: not read ({error})", path.display()),
                }
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        fontdb::Source::SharedFile(path, data) => {
            FontReader::new(format!("file:{}#{index}", path.display()), move |load| {
                load((*data).as_ref(), index);
            })
        }
    }
}

/// A hash of `bytes` that is the same in every process (FNV-1a).
fn stable_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
