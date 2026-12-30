use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

/// The faces `ui/main.slint` imports, each with its weight, and their family name.
const FACES: [(&str, u16); 2] = [
    ("fonts/EasyWolfUI-Japanese-Regular.ttf", 400),
    ("fonts/EasyWolfUI-Japanese-Semibold.ttf", 600),
];
const FAMILY: &str = "EasyWolf UI";
/// The least pixels to the em the glyphs are embedded at. A phone draws the menus some 40 pixels
/// tall; from far fewer, the strokes of a dense character run into each other.
const FIELD_PIXELS: u16 = 32;

fn main() {
    let text = write_text();
    let used = menu_characters(&text);
    check_menu_characters(&used);
    check_outlines(&used);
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

/// The characters past ASCII in the menus' text: the tables' and the `.slint` files' own.
fn menu_characters(text: &Path) -> BTreeSet<char> {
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
    used
}

/// Fails the build if the menus' text holds a character a face of [`FACES`] lacks: the faces hold
/// only the characters in use, so a new word can need them made again.
fn check_menu_characters(used: &BTreeSet<char>) {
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

/// Fails the build if a glyph the menus draw has contours that overlap. A build embeds each glyph
/// as its distance to the nearest edge, so an edge buried in the ink shows as a grey blot in the
/// middle of a stroke, though a face that fills the outline itself draws it right.
fn check_outlines(used: &BTreeSet<char>) {
    for (path, _) in FACES {
        let bytes = std::fs::read(path).expect("the menu font");
        let font = FontRef::new(&bytes).expect("the menu font parses");
        let em = f32::from(
            font.metrics(Size::unscaled(), LocationRef::default())
                .units_per_em,
        );
        let blotted: String = (' '..='~')
            .chain(used.iter().copied())
            .filter(|&c| has_buried_edge(&edges(&font, c), em / 500.0))
            .collect();
        assert!(
            blotted.is_empty(),
            "{path} has overlapping contours in {blotted:?}, which a build draws as blots. Make \
             the faces again: python3 tools/make_ui_font.py --japanese NotoSansJP.ttf \
             (see crates/wolf-ui/fonts/README.md)"
        );
    }
}

type Point = (f32, f32);

/// The outline of a character as straight edges, in font units.
fn edges(font: &FontRef<'_>, character: char) -> Vec<(Point, Point)> {
    let mut outline = Edges::default();
    let glyph = font
        .charmap()
        .map(character)
        .and_then(|id| font.outline_glyphs().get(id));
    if let Some(glyph) = glyph {
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        glyph.draw(settings, &mut outline).expect("the glyph draws");
    }
    outline.edges
}

/// Whether an edge lies buried where strokes overlap: there is ink `reach` units out on both
/// sides of its middle, wound a different number of times. (A notch narrower than the reach has
/// ink on both sides too, wound the same.)
fn has_buried_edge(edges: &[(Point, Point)], reach: f32) -> bool {
    edges.iter().any(|&((x0, y0), (x1, y1))| {
        let length = (x1 - x0).hypot(y1 - y0);
        if length < 4.0 * reach {
            return false;
        }
        let (middle_x, middle_y) = (f32::midpoint(x0, x1), f32::midpoint(y0, y1));
        let (out_x, out_y) = ((y0 - y1) / length * reach, (x1 - x0) / length * reach);
        let one = winding(edges, (middle_x + out_x, middle_y + out_y));
        let other = winding(edges, (middle_x - out_x, middle_y - out_y));
        one != 0 && other != 0 && one != other
    })
}

/// How many times the edges wind around `point`: not at all outside the glyph.
fn winding(edges: &[(Point, Point)], (x, y): Point) -> i32 {
    let mut winding = 0;
    for &((x0, y0), (x1, y1)) in edges {
        if (y0 <= y) != (y1 <= y) && x < x0 + (y - y0) / (y1 - y0) * (x1 - x0) {
            winding += if y1 > y0 { 1 } else { -1 };
        }
    }
    winding
}

/// Collects a glyph's outline, each curve cut into straight edges.
#[derive(Default)]
struct Edges {
    edges: Vec<(Point, Point)>,
    start: Point,
    at: Point,
}

impl Edges {
    const STEPS: u8 = 8;

    fn curve(&mut self, point: impl Fn(f32) -> Point) {
        for step in 1..=Self::STEPS {
            let (x, y) = point(f32::from(step) / f32::from(Self::STEPS));
            self.line_to(x, y);
        }
    }
}

impl OutlinePen for Edges {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = (x, y);
        self.at = (x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.edges.push((self.at, (x, y)));
        self.at = (x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (ax, ay) = self.at;
        self.curve(|t| {
            let u = 1.0 - t;
            (
                u * u * ax + 2.0 * u * t * cx0 + t * t * x,
                u * u * ay + 2.0 * u * t * cy0 + t * t * y,
            )
        });
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (ax, ay) = self.at;
        self.curve(|t| {
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            (
                a * ax + b * cx0 + c * cx1 + d * x,
                a * ay + b * cy0 + c * cy1 + d * y,
            )
        });
    }

    fn close(&mut self) {
        if self.at != self.start {
            self.line_to(self.start.0, self.start.1);
        }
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
        let pixels = field_pixels(face);
        assert!(
            pixels >= FIELD_PIXELS,
            "the glyphs are embedded at {pixels} pixels, under {FIELD_PIXELS}: see the hidden \
             `Text` of ui/launcher/window.slint"
        );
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

/// The `pixel_size : Ni16` a face's glyphs are embedded at.
fn field_pixels(face: &str) -> u16 {
    face.split_once("pixel_size : ")
        .and_then(|(_, rest)| rest.split_once("i16"))
        .and_then(|(pixels, _)| pixels.parse().ok())
        .expect("a face has a pixel size: update the glyph check in build.rs")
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
