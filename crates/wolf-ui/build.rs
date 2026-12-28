use std::collections::BTreeSet;
use std::path::PathBuf;

use skrifa::{FontRef, MetadataProvider};
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

/// The face `ui/main.slint` imports, and its family name.
const FONT: &str = "fonts/EasyWolfUI-Regular.ttf";
const FAMILY: &str = "EasyWolf UI";

fn main() {
    let config = CompilerConfiguration::new()
        .with_style("material".into())
        .embed_resources(EmbedResourcesKind::EmbedForSoftwareRenderer)
        .with_sdf_fonts(true);
    slint_build::compile_with_config("ui/main.slint", config).expect("slint compilation failed");
    println!("cargo:rerun-if-changed={FONT}");
    check_embedded_glyphs();
}

/// Fails the build if the generated code holds a glyph that is not from [`FONT`], and writes the
/// characters it does hold for `menu_face_covers`. Slint takes a
/// character the face lacks, or another face altogether (`SLINT_DEFAULT_FONT`, a window with no
/// `default-font-family`), from the fonts of the build machine.
fn check_embedded_glyphs() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let code = std::fs::read_to_string(out.join("main.rs")).expect("the generated main.rs");
    let bytes = std::fs::read(FONT).expect("the menu font");
    let font = FontRef::new(&bytes).expect("the menu font parses");
    let charmap = font.charmap();

    let mut faces = code.split("family_name").skip(1).peekable();
    assert!(
        faces.peek().is_some(),
        "no embedded font found in the generated code: update the glyph check in build.rs"
    );
    // What every embedded size of the face has.
    let mut held: Option<BTreeSet<char>> = None;
    for face in faces {
        let family = face.split('"').nth(1).unwrap_or_default();
        assert_eq!(
            family, FAMILY,
            "the build embeds a font of this machine: give every window \
             `default-font-family: \"{FAMILY}\"` and unset SLINT_DEFAULT_FONT"
        );
        let characters: BTreeSet<char> = character_map(face).into_iter().collect();
        for &character in &characters {
            assert!(
                charmap.map(character).is_some(),
                "{FONT} lacks U+{:04X}, which a system font would supply",
                u32::from(character)
            );
        }
        held = Some(match held {
            Some(held) => &held & &characters,
            None => characters,
        });
    }
    let held: Vec<char> = held.unwrap_or_default().into_iter().collect();
    std::fs::write(
        out.join("menu_chars.rs"),
        format!("const MENU_CHARS: &[char] = &{held:?};\n"),
    )
    .expect("writes the menu characters");
}

/// The characters of the `[char; N]` literal that follows a face's name.
fn character_map(face: &str) -> Vec<char> {
    let (_, list) = face
        .split_once("[char")
        .and_then(|(_, rest)| rest.split_once('['))
        .expect("the face's character map: update the glyph check in build.rs");
    let mut chars = list.chars();
    let mut found = Vec::new();
    loop {
        match chars.find(|c| !c.is_whitespace() && *c != ',') {
            Some('\'') => {}
            Some(']') => return found,
            other => panic!("unexpected {other:?} in a character map: update build.rs"),
        }
        let character = match chars.next() {
            Some('\\') => match chars.next() {
                Some('u') => {
                    let digits: String = chars.by_ref().skip(1).take_while(|&c| c != '}').collect();
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                Some('n') => Some('\n'),
                Some('r') => Some('\r'),
                Some('t') => Some('\t'),
                Some('0') => Some('\0'),
                other => other,
            },
            other => other,
        };
        found.push(character.expect("a character literal"));
        assert_eq!(
            chars.next(),
            Some('\''),
            "a character literal: update build.rs"
        );
    }
}
