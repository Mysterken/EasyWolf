// crates/wolf-core/examples/list_save_pictures.rs
//! Lists the pictures a native `Game.exe` save holds (`NativeStream::pictures`): id, kind, file or
//! text, position, pattern, opacity, zoom and z order. Tooling only; it interprets nothing.
//!
//! ```text
//! list_save_pictures FILE.sav [FILE.sav ...] [--utf8] [--events]
//! ```
//!
//! `--utf8` reads the strings as UTF-8 (v3 and the UTF-8 3.x game saves), Shift-JIS otherwise. `--events` also
//! lists the map's event characters: id, half tile, the bytes, the opacity bytes, the string table and the kind, and the map's self variables
//! (the variable block's per-map table).

use std::process::ExitCode;

use wolf_core::save::NativeSave;
use wolf_parsers::WolfEncoding;

fn main() -> ExitCode {
    let mut files = Vec::new();
    let mut encoding = WolfEncoding::ShiftJis;
    let mut events = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--utf8" => encoding = WolfEncoding::Utf8,
            "--events" => events = true,
            _ => files.push(arg),
        }
    }
    if files.is_empty() {
        eprintln!("usage: list_save_pictures FILE.sav [FILE.sav ...] [--utf8] [--events]");
        return ExitCode::FAILURE;
    }
    for file in &files {
        let report = std::fs::read(file)
            .map_err(|error| error.to_string())
            .and_then(|bytes| NativeSave::parse(&bytes).map_err(|error| error.to_string()))
            .and_then(|save| {
                let save = save.with_encoding(encoding);
                let stream = save.native_stream().map_err(|error| error.to_string())?;
                Ok((save.header.version_magic, stream))
            });
        let (magic, stream) = match report {
            Ok(parsed) => parsed,
            Err(error) => {
                eprintln!("{file}: {error}");
                return ExitCode::FAILURE;
            }
        };
        println!(
            "{file}: layout magic {magic:#x}, {} picture(s)",
            stream.pictures.len()
        );
        if events {
            println!(
                "  map {}: {} event(s)",
                stream.map.id,
                stream.map.events.len()
            );
            let selves = usize::try_from(stream.map.id)
                .ok()
                .and_then(|map| stream.variables.map_selves.get(map));
            for event in &stream.map.events {
                let character = &event.character;
                let own = usize::try_from(character.id)
                    .ok()
                    .and_then(|id| selves.and_then(|events| events.get(id)));
                println!(
                    "  event {:>3}: half tile {:?} c0/ba {:02x?} 48/4a {:02x?} strings_08 {:02x?} kind {} self vars {:?}",
                    character.id,
                    character.half_tile,
                    character.raw_c0_ba.bytes,
                    character.raw_48_4a.bytes,
                    character.strings_08.bytes,
                    character.kind,
                    own,
                );
            }
        }
        for picture in &stream.pictures {
            let kind = match (picture.is_text, picture.is_window) {
                (0, 0) => "file",
                (_, 0) => "text",
                (0, _) => "window",
                _ => "text+window",
            };
            println!(
                "  {:>6}: {kind} {:?} pos {:?} pattern {} opacity {} (start {}) zoom {:?} angle {} z {} frames_remaining {}",
                picture.id,
                picture.text.text(encoding),
                picture.position,
                picture.pattern,
                picture.opacity,
                picture.opacity_start,
                picture.zoom,
                picture.angle,
                picture.z_order,
                picture.frames_remaining,
            );
        }
    }
    ExitCode::SUCCESS
}
