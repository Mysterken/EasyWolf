use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use skrifa::{FontRef, MetadataProvider};
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

/// The faces `ui/main.slint` imports, each with its weight, and their family name.
const FACES: [(&str, u16); 2] = [
    ("fonts/EasyWolfUI-Japanese-Regular.ttf", 400),
    ("fonts/EasyWolfUI-Japanese-Semibold.ttf", 600),
];
const FAMILY: &str = "EasyWolf UI";

fn main() {
    let text = write_text();
    check_menu_characters(&text);
    let config = CompilerConfiguration::new()
        // `tr.slint`, the text of the menus, is written from `wolf-text`'s tables.
        .with_include_paths(vec![text])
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
    let read = |source| wolf_text::Table::parse(source).expect("a table of the menus' text");
    let text = read(wolf_text::ENGLISH).slint_global(&read(wolf_text::JAPANESE));
    std::fs::write(out.join("tr.slint"), text).expect("writes tr.slint");
    out
}

/// Fails the build if the menus' text holds a character a face of [`FACES`] lacks: the faces hold
/// only the characters in use, so a new word can need them made again.
fn check_menu_characters(text: &Path) {
    let mut sources = vec![text.join("tr.slint")];
    let mut folders = vec![PathBuf::from("ui")];
    while let Some(folder) = folders.pop() {
        println!("cargo:rerun-if-changed={}", folder.display());
        for entry in std::fs::read_dir(folder).expect("the UI folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "slint")
            {
                sources.push(path);
            }
        }
    }
    let mut used = BTreeSet::new();
    for source in sources {
        let source = std::fs::read_to_string(source).expect("a .slint file");
        for line in source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            // What stands between an odd quote and the next is a string.
            for literal in line.split('"').skip(1).step_by(2) {
                used.extend(literal.chars().filter(|c| !c.is_ascii()));
            }
        }
    }
    for (path, _) in FACES {
        let bytes = std::fs::read(path).expect("the menu font");
        let font = FontRef::new(&bytes).expect("the menu font parses");
        let lacked: String = used
            .iter()
            .filter(|&&c| font.charmap().map(c).is_none())
            .collect();
        assert!(
            lacked.is_empty(),
            "{path} lacks {lacked:?}, which the menus' text uses. Make the faces again: \
             python3 tools/make_ui_font.py --japanese NotoSansJP.ttf (see \
             crates/wolf-ui/fonts/README.md)"
        );
    }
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
