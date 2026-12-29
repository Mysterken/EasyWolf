use std::collections::BTreeSet;
use std::path::PathBuf;

use skrifa::{FontRef, MetadataProvider};
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

/// The faces `ui/main.slint` imports, each with its weight, and their family name.
const FACES: [(&str, u16); 2] = [
    ("fonts/EasyWolfUI-Regular.ttf", 400),
    ("fonts/EasyWolfUI-Semibold.ttf", 600),
];
const FAMILY: &str = "EasyWolf UI";

fn main() {
    let config = CompilerConfiguration::new()
        // `tr.slint`, the text of the menus, is written from `wolf-text`'s table.
        .with_include_paths(vec![write_text()])
        .with_style("material".into())
        .embed_resources(EmbedResourcesKind::EmbedForSoftwareRenderer)
        .with_sdf_fonts(true);
    slint_build::compile_with_config("ui/main.slint", config).expect("slint compilation failed");
    for (font, _) in FACES {
        println!("cargo:rerun-if-changed={font}");
    }
    check_embedded_glyphs();
}

/// Writes `tr.slint` into the build's folder, which it returns.
fn write_text() -> PathBuf {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let table = wolf_text::Table::parse(wolf_text::ENGLISH).expect("the English table");
    std::fs::write(out.join("tr.slint"), table.slint_global()).expect("writes tr.slint");
    out
}

/// Fails the build if the generated code holds a glyph that is not from [`FACES`], or not each of
/// those faces, and writes the characters every one holds for `menu_face_covers`. Slint takes a
/// character the face lacks, or another face altogether (`SLINT_DEFAULT_FONT`, a window with no
/// `default-font-family`), from the fonts of the build machine.
fn check_embedded_glyphs() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let code = std::fs::read_to_string(out.join("main.rs")).expect("the generated main.rs");
    let bytes = FACES.map(|(path, _)| std::fs::read(path).expect("the menu font"));
    let fonts = bytes
        .each_ref()
        .map(|bytes| FontRef::new(bytes).expect("the menu font parses"));
    // The weight of every face embedded, to see that each of the menu font's is.
    let mut weights = Vec::new();

    let mut faces = code.split("family_name").skip(1).peekable();
    assert!(
        faces.peek().is_some(),
        "no embedded font found in the generated code: update the glyph check in build.rs"
    );
    // What every embedded face has.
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
            for ((path, _), font) in FACES.iter().zip(&fonts) {
                assert!(
                    font.charmap().map(character).is_some(),
                    "{path} lacks U+{:04X}, which a system font would supply",
                    u32::from(character)
                );
            }
        }
        weights.push(weight(face));
        held = Some(match held {
            Some(held) => &held & &characters,
            None => characters,
        });
    }
    weights.sort_unstable();
    assert_eq!(
        weights,
        FACES.map(|(_, weight)| weight),
        "not every face of the menu font is embedded: see the order of the imports in ui/main.slint"
    );
    let held: Vec<char> = held.unwrap_or_default().into_iter().collect();
    std::fs::write(
        out.join("menu_chars.rs"),
        format!("const MENU_CHARS: &[char] = &{held:?};\n"),
    )
    .expect("writes the menu characters");
}

/// The `weight : Nu16` of a face.
fn weight(face: &str) -> u16 {
    face.split_once("weight : ")
        .and_then(|(_, rest)| rest.split_once("u16"))
        .and_then(|(digits, _)| digits.parse().ok())
        .expect("the face's weight: update the glyph check in build.rs")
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
