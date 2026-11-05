//! Finding the fonts a game names.
//!
//! `Game.dat` names four font families: the primary font and three
//! sub-fonts. Game.exe registers the `*.ttf`, `*.otf` and `*.ttc` files of
//! the game folder and its `Data` folder with Windows (`FindFirstFileW` and
//! `AddFontResourceExW`), so a family name finds
//! them before the installed fonts. Here a [`FontLibrary`] holds the
//! game's fonts, and on platforms with a disk another the host's;
//! [`assign_fonts`] gives each slot of a [`FontEngine`] the family it names.
//! A slot whose family is nowhere stays empty and draws as the primary
//! font, which falls back to a stand-in family; text no font covers is
//! drawn by the engine's bitmap font.
//!
//! Encrypted fonts (`*.ttf.wolfx`) and bitmap fonts (`*.fnt`) are not read.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, OnceLock};

use wolf_render::{FONT_SLOTS, FontEngine};

use crate::files::GameFiles;

/// File extensions of the fonts a game folder may hold.
const FONT_EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// The weight of the primary font: system variable 125 defaults to 5, which
/// `DxLib` passes to GDI as `lfWeight` 500 (`Thick * 100`).
/// GDI takes the face of the family closest to it, the heavier on a tie: the
/// Semibold face of a family that has one (`seguisb.ttf`, 600 and 400 are both
/// 100 away), the Regular face of a family with only Regular and Bold
/// (Meiryo, 400 against 700). The Japanese fallbacks stay Regular: GDI
/// font linking of Segoe UI points to `YuGothR.ttc` and `meiryo.ttc`, whose
/// Regular faces are narrower than Yu Gothic UI Semibold.
pub const DEFAULT_UI_FONT_WEIGHT: fontdb::Weight = fontdb::Weight(500);

/// Families tried for the primary font when the game's is nowhere, the
/// ones that also draw Japanese first (provisional: what Game.exe shows
/// without its font is not confirmed).
const PRIMARY_FALLBACKS: [&str; 25] = [
    "Meiryo",
    "Yu Gothic",
    "MS Gothic",
    "Hiragino Sans",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "IPAexGothic",
    "IPAGothic",
    "TakaoPGothic",
    "VL Gothic",
    "MotoyaLMaru",
    "Droid Sans Fallback",
    "Noto Serif CJK JP",
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Sans CJK KR",
    "Segoe UI",
    "Liberation Sans",
    "Arial",
    "Arimo",
    "Noto Sans",
    "Roboto",
    "DejaVu Sans",
    "Helvetica",
    "Ubuntu",
];

/// The Windows sans-serif families (compared by [`family_key`]) whose
/// absence is made up by [`SANS_ALIASES`].
/// The families that stand in for an Arabic font the game ships encrypted (`.wolfx` is refused) or
/// the host lacks, best first: the Noto Arabic faces (Android's `/system/fonts`, or a font the user
/// dropped in), then the Windows faces that cover the Arabic Presentation Forms the games' pre-shaped
/// text is written in.
const ARABIC_FALLBACKS: [&str; 5] = [
    "Noto Naskh Arabic",
    "Noto Sans Arabic",
    "Arial",
    "Segoe UI",
    "Tahoma",
];

const WINDOWS_SANS: [&str; 7] = [
    "segoeui",
    "arial",
    "arialblack",
    "helvetica",
    "tahoma",
    "verdana",
    "calibri",
];

/// Stand-ins for a missing Windows sans-serif, the ones with the same
/// advance widths first (Liberation Sans and Arimo are metric-compatible
/// with Arial) and the wide `DejaVu Sans` only as a last resort of the
/// primary font's list.
const SANS_ALIASES: [&str; 5] = ["Liberation Sans", "Arial", "Arimo", "Noto Sans", "Roboto"];

/// Families that draw the kana and kanji Latin fonts lack, in the order
/// Windows links them from Segoe UI (Meiryo UI, then MS UI Gothic, before
/// Yu Gothic UI, whose kana are condensed): Game.exe's wrapping and spacing
/// follow them, so a line of Japanese is as wide as the authentic one.
const JAPANESE_FALLBACKS: [&str; 18] = [
    "Meiryo UI",
    "MS UI Gothic",
    "MS PGothic",
    "Meiryo",
    "MS Gothic",
    "Yu Gothic",
    "Yu Gothic UI",
    "BIZ-UDGothic",
    "Hiragino Sans",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "IPAexGothic",
    "IPAGothic",
    "TakaoPGothic",
    "VL Gothic",
    "Noto Serif CJK JP",
    "MotoyaLMaru",
    "MotoyaGothic",
];

/// Families that draw symbols Latin and Japanese UI fonts lack, such as the
/// shop's `✔` (U+2714): Windows links them from Segoe UI Symbol.
const SYMBOL_FALLBACKS: [&str; 6] = [
    "Segoe UI Symbol",
    "DejaVu Sans",
    "Noto Sans Symbols 2",
    "Noto Sans Symbols",
    "Segoe UI Emoji",
    "Apple Symbols",
];

/// Where a Unix host mounts the Windows fonts: WSL puts the C: drive at
/// `/mnt/c`, MSYS-style layouts at `/c`. They give Meiryo, MS Gothic and
/// BIZ `UDGothic`, whose glyphs would otherwise be the 8 x 8 bitmap font's.
#[cfg(not(target_arch = "wasm32"))]
const HOST_WINDOWS_FONT_DIRS: [&str; 2] = ["/mnt/c/Windows/Fonts", "/c/Windows/Fonts"];

/// Where Android keeps its fonts: the system partition, the updatable
/// fonts, and the vendor partitions. `fontdb` loads no system fonts on
/// Android, so [`FontLibrary::system`] scans these itself; without them every
/// text falls back to the 8 x 8 bitmap font.
#[cfg(target_os = "android")]
const ANDROID_FONT_DIRS: [&str; 5] = [
    "/system/fonts",
    "/system/font",
    "/data/fonts/files",
    "/product/fonts",
    "/system_ext/fonts",
];

/// The faces the player's own UI (the settings modal, the HUD, the catalogue) is drawn with,
/// the platform's UI font first. Android's Roboto is a few hundred kilobytes; the Noto Sans CJK
/// collection is there for a device without Roboto, and [`UI_FONT_MAX_BYTES`] decides whether it
/// is small enough to build.
#[cfg(not(target_arch = "wasm32"))]
const UI_FONT_FILES: &[&str] = &[
    // Android.
    "/system/fonts/Roboto-Regular.ttf",
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/DroidSans.ttf",
    // Windows, and the C: drive a WSL or MSYS host mounts.
    "C:\\Windows\\Fonts\\segoeui.ttf",
    "/mnt/c/Windows/Fonts/segoeui.ttf",
    "/c/Windows/Fonts/segoeui.ttf",
    // macOS.
    "/System/Library/Fonts/SFPro.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    // Linux.
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
];

/// The largest font file [`FontLibrary::system_ui_font`] builds. `fontdue` outlines every glyph of
/// a face when it opens it (330 MiB for Android's Noto Sans CJK), which is a price the UI's
/// handful of strings does not warrant; a larger file is passed over for the next candidate, and
/// the built-in 8 x 8 font draws what no face covers.
#[cfg(not(target_arch = "wasm32"))]
const UI_FONT_MAX_BYTES: u64 = 8 << 20;

/// The first of `candidates` that is a font of at most [`UI_FONT_MAX_BYTES`] and parses.
#[cfg(not(target_arch = "wasm32"))]
fn load_ui_font(candidates: &[&Path]) -> Option<Arc<fontdue::Font>> {
    candidates.iter().find_map(|path| {
        let size = std::fs::metadata(path).ok()?.len();
        if size > UI_FONT_MAX_BYTES {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        if wolf_parsers::protection::is_wolfx("", &bytes) {
            return None;
        }
        fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .ok()
            .map(Arc::new)
    })
}

/// The files of a Windows font folder the games and the fallback tables
/// name. Scanning the whole folder (hundreds of files, ~500 MB) over WSL's
/// 9P bridge takes ~15 s, so [`FontLibrary::system`] reads only these and
/// scans a folder in full when none of them is there.
#[cfg(not(target_arch = "wasm32"))]
const HOST_WINDOWS_FONT_FILES: [&str; 25] = [
    "segoeui.ttf",
    "seguisb.ttf",
    "segoeuib.ttf",
    "segoeuii.ttf",
    "seguisym.ttf",
    "seguiemj.ttf",
    "arial.ttf",
    "arialbd.ttf",
    "ariali.ttf",
    "ariblk.ttf",
    "tahoma.ttf",
    "tahomabd.ttf",
    "verdana.ttf",
    "verdanab.ttf",
    "calibri.ttf",
    "calibrib.ttf",
    "YuGothR.ttc",
    "YuGothM.ttc",
    "YuGothB.ttc",
    "meiryo.ttc",
    "meiryob.ttc",
    "msgothic.ttc",
    "msmincho.ttc",
    "BIZ-UDGothicR.ttc",
    "BIZ-UDGothicB.ttc",
];

/// Japanese family names the editor writes, and the names fonts give
/// themselves (compared without spaces, in lower case, full-width
/// characters narrowed).
const FAMILY_ALIASES: [(&str, &str); 8] = [
    ("msゴシック", "ms gothic"),
    ("msPゴシック", "ms pgothic"),
    ("ms明朝", "ms mincho"),
    ("msP明朝", "ms pmincho"),
    ("メイリオ", "meiryo"),
    ("游ゴシック", "yu gothic"),
    ("游明朝", "yu mincho"),
    ("ヒラギノ角ゴ", "hiragino sans"),
];

/// A font face found by family: the file's bytes, and which face of a
/// collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFace {
    pub bytes: Vec<u8>,
    pub index: u32,
    /// The family name the face goes by.
    pub family: String,
    /// The face's weight (400 Regular, 600 Semibold, 700 Bold).
    pub weight: u16,
}

/// Font files, searched by family name.
#[derive(Debug, Clone, Default)]
pub struct FontLibrary {
    db: fontdb::Database,
}

impl FontLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds every face of the font file `bytes` (a font that does not
    /// parse adds none, and neither does a `.wolfx` file, which the player
    /// refuses by its magic).
    pub fn add_font_data(&mut self, bytes: Vec<u8>) {
        if wolf_parsers::protection::is_wolfx("", &bytes) {
            return;
        }
        self.db.load_font_data(bytes);
    }

    /// The fonts installed on the host: the platform's font folders and
    /// fontconfig's, on Android the folders of [`ANDROID_FONT_DIRS`], and on a Unix host the Windows fonts a mounted C:
    /// drive holds ([`HOST_WINDOWS_FONT_FILES`] of [`HOST_WINDOWS_FONT_DIRS`]).
    /// The library is indexed once per process and cloned on later calls
    #[cfg(not(target_arch = "wasm32"))]
    pub fn system() -> Self {
        static SYSTEM: std::sync::OnceLock<FontLibrary> = std::sync::OnceLock::new();
        SYSTEM
            .get_or_init(|| {
                let mut library = Self::new();
                library.db.load_system_fonts();
                #[cfg(target_os = "android")]
                {
                    for dir in ANDROID_FONT_DIRS
                        .map(std::path::Path::new)
                        .iter()
                        .filter(|dir| dir.is_dir())
                    {
                        library.db.load_fonts_dir(dir);
                    }
                }
                for dir in HOST_WINDOWS_FONT_DIRS
                    .map(std::path::Path::new)
                    .iter()
                    .filter(|dir| dir.is_dir())
                {
                    library.add_known_windows_fonts(dir);
                }
                library
            })
            .clone()
    }

    /// The device's own UI face, for the player's overlay and catalogue: the first of
    /// [`UI_FONT_FILES`] that exists (Roboto on Android, Segoe UI on Windows, `DejaVu` Sans on
    /// Linux) and is small enough to build ([`UI_FONT_MAX_BYTES`]); `None` when the host has
    /// none, and the UI then draws with the built-in 8 x 8 font alone. Read once per process and
    /// shared afterwards.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn system_ui_font() -> Option<Arc<fontdue::Font>> {
        static UI_FONT: OnceLock<Option<Arc<fontdue::Font>>> = OnceLock::new();
        UI_FONT
            .get_or_init(|| {
                let candidates: Vec<&Path> = UI_FONT_FILES.iter().map(Path::new).collect();
                load_ui_font(&candidates)
            })
            .clone()
    }

    /// Adds the known files of a Windows font folder, or the whole folder
    /// when it holds none of them.
    #[cfg(not(target_arch = "wasm32"))]
    fn add_known_windows_fonts(&mut self, dir: &std::path::Path) {
        let mut found = false;
        for file in HOST_WINDOWS_FONT_FILES {
            let path = dir.join(file);
            if path.is_file() {
                found |= self.db.load_font_file(&path).is_ok();
            }
        }
        if !found {
            self.db.load_fonts_dir(dir);
        }
    }

    /// Adds the `*.ttf`, `*.otf` and `*.ttc` files found under each of
    /// `dirs`; folders that do not exist add nothing.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn add_font_dirs(&mut self, dirs: &[&std::path::Path]) {
        for dir in dirs.iter().filter(|dir| dir.is_dir()) {
            self.db.load_fonts_dir(dir);
        }
    }

    /// The number of faces.
    pub fn len(&self) -> usize {
        self.db.len()
    }

    pub fn is_empty(&self) -> bool {
        self.db.is_empty()
    }

    /// The regular face of `family` (the names compare ignoring case and
    /// spaces, and the editor's Japanese names count), else the closest
    /// weight and style.
    pub fn find(&self, family: &str) -> Option<FontFace> {
        self.find_near(family, fontdb::Weight::NORMAL)
    }

    /// The face of `family` closest to `weight`, as GDI matches a font by
    /// its `lfWeight`.
    pub fn find_with_weight(&self, family: &str, weight: fontdb::Weight) -> Option<FontFace> {
        self.find_near(family, weight)
    }

    /// The heaviest face of `family`: the closest weight to black. A host
    /// without "Arial Black" stands in its sans families' bold faces for it
    pub fn find_heavy(&self, family: &str) -> Option<FontFace> {
        self.find_near(family, fontdb::Weight::BLACK)
    }

    /// The face of `family` closest to `weight`, upright and of normal width
    /// first. A face is also found by its PostScript name without hyphens,
    /// as `Arial-Black` for "Arial Black": `ariblk.ttf` lists it under that
    /// name.
    fn find_near(&self, family: &str, weight: fontdb::Weight) -> Option<FontFace> {
        let wanted = family_key(family);
        if wanted.is_empty() {
            return None;
        }
        let face = self
            .db
            .faces()
            .filter(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| family_key(name) == wanted)
                    || family_key(&face.post_script_name.replace(['-', '_'], "")) == wanted
            })
            .min_by_key(|face| {
                (
                    face.style != fontdb::Style::Normal,
                    face.stretch != fontdb::Stretch::Normal,
                    face.weight.0.abs_diff(weight.0),
                    // A tie goes to the heavier face, as GDI's matcher does (Segoe UI at
                    // 500: Regular and Semibold are both 100 away, Semibold is drawn).
                    std::cmp::Reverse(face.weight.0),
                )
            })?;
        let name = face.families.first().map(|(name, _)| name.clone())?;
        let weight = face.weight.0;
        self.db.with_face_data(face.id, |bytes, index| FontFace {
            bytes: bytes.to_vec(),
            index,
            family: name,
            weight,
        })
    }
}

/// `name` as compared: full-width ASCII narrowed, white space dropped, lower
/// case, the editor's Japanese family names turned into the fonts' own.
fn family_key(name: &str) -> String {
    let narrowed: String = name
        .chars()
        .map(|c| match u32::from(c) {
            0xFF01..=0xFF5E => char::from_u32(u32::from(c) - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .filter(|c| !c.is_whitespace() && *c != '\u{3000}')
        .collect();
    // `@Name` is the vertical writing version of `Name`, the same font file
    // (the full-width `＠` is narrowed above).
    let lower = narrowed.trim_start_matches('@').to_lowercase();
    for (japanese, own) in FAMILY_ALIASES {
        if lower == japanese.to_lowercase() {
            return own.split_whitespace().collect();
        }
    }
    lower
}

/// How many folders below the one it starts in the font search descends.
const FONT_SEARCH_DEPTH: usize = 4;

/// The folders the font search starts in: the root, which reaches every
/// folder to [`FONT_SEARCH_DEPTH`], and the usual homes of a game's fonts,
/// which are searched to that depth on their own.
const FONT_FOLDERS: [&str; 6] = ["", "fonts", "Font", "System", "Data/Font", "Data/fonts"];

/// The font files of the game's `Data` folder and its subfolders, sorted.
///
/// A folder is searched [`FONT_SEARCH_DEPTH`] levels down, from the root and
/// from each of [`FONT_FOLDERS`]. [`GameFiles::list`] does not tell folders
/// from files, so an entry whose name has an extension is a file and one
/// without is listed as a folder; a folder named like `v1.2` is not entered.
pub fn font_file_paths(files: &dyn GameFiles) -> Vec<String> {
    let mut found = Vec::new();
    for folder in FONT_FOLDERS {
        collect_font_files(files, folder, 0, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// Adds the font files of `folder`, `depth` folders below the search's start.
fn collect_font_files(files: &dyn GameFiles, folder: &str, depth: usize, found: &mut Vec<String>) {
    for entry in files.list(folder) {
        let name = entry.rsplit('/').next().unwrap_or(&entry);
        match name.rsplit_once('.') {
            Some((_, extension)) => {
                if FONT_EXTENSIONS
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
                {
                    found.push(entry);
                }
            }
            None if depth < FONT_SEARCH_DEPTH => {
                collect_font_files(files, &entry, depth + 1, found);
            }
            None => {}
        }
    }
}

/// The fonts of the game's `Data` folder and its subfolders.
pub fn game_font_library(files: &dyn GameFiles) -> FontLibrary {
    let mut library = FontLibrary::new();
    for path in font_file_paths(files) {
        if let Some(bytes) = files.read(&path) {
            library.add_font_data(bytes);
        }
    }
    library
}

/// Which font a slot of the engine got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontAssignment {
    /// The slot, `None` for the engine's fallback fonts (Japanese, symbol).
    pub slot: Option<usize>,
    /// The family loaded.
    pub family: String,
}

/// The weight `slot` asks of the family `name`: the primary font's own, and
/// the sub-fonts' what their names say, "Arial Black" being the heaviest
fn slot_target_weight(slot: usize, name: &str, primary: fontdb::Weight) -> fontdb::Weight {
    if slot == 0 {
        return primary;
    }
    let key = family_key(name);
    if key.contains("black") || key.contains("heavy") {
        fontdb::Weight::BLACK
    } else if key.contains("semibold") {
        // Checked before "bold", which it contains.
        fontdb::Weight::SEMIBOLD
    } else if key.contains("bold") {
        fontdb::Weight::BOLD
    } else {
        fontdb::Weight::NORMAL
    }
}

/// The face `name` gets in `slot`, as `assign_fonts` finds it: the family in
/// the weight the slot takes, else its Windows alias, else (the primary font)
/// a stand-in family. `libraries` are searched in order.
fn find_slot_face(slot: usize, name: &str, libraries: &[&FontLibrary]) -> Option<FontFace> {
    find_slot_face_weighted(slot, name, libraries, DEFAULT_UI_FONT_WEIGHT)
}

/// [`find_slot_face`] with `primary` as the weight the primary font takes
/// (system variable 125 times 100, the engine's constant being
/// [`DEFAULT_UI_FONT_WEIGHT`]); a sub-font takes the weight its name says
/// ([`slot_target_weight`]).
fn find_slot_face_weighted(
    slot: usize,
    name: &str,
    libraries: &[&FontLibrary],
    primary: fontdb::Weight,
) -> Option<FontFace> {
    let name = name.trim();
    // An unnamed sub-font is none; an unnamed primary font is a stand-in.
    if name.is_empty() && slot != 0 {
        return None;
    }
    let weight = slot_target_weight(slot, name, primary);
    let find = |family: &str, weight: fontdb::Weight| {
        libraries
            .iter()
            .find_map(|library| library.find_with_weight(family, weight))
    };
    find(name, weight)
        .or_else(|| {
            // "Segoe UI Bold" is Segoe UI's Bold face, and Arial Black is
            // Arial in its heaviest weight.
            let (base, weight) = style_suffix(name).unwrap_or((name, weight));
            (base != name)
                .then(|| find(base, weight))
                .flatten()
                .or_else(|| {
                    WINDOWS_SANS
                        .contains(&family_key(base).as_str())
                        .then(|| SANS_ALIASES.iter().find_map(|family| find(family, weight)))
                        .flatten()
                })
        })
        .or_else(|| {
            // "Noto Naskh Arabic Regular 2" is a copy of "Noto Naskh Arabic": the family without
            // its instance number and style, in that style's weight.
            let (base, weight) = normalize_variant(name)?;
            find(base, weight)
        })
        .or_else(|| {
            // An Arabic font nowhere on the host is replaced by a face that has the script's
            // glyphs; the Japanese stand-ins have none, and every Arabic letter would draw as `?`.
            let (_, weight) = normalize_variant(name).unwrap_or((name, weight));
            family_key(name)
                .contains("arabic")
                .then(|| {
                    ARABIC_FALLBACKS
                        .iter()
                        .find_map(|family| find(family, weight))
                })
                .flatten()
        })
        .or_else(|| {
            PRIMARY_FALLBACKS
                .iter()
                .find_map(|family| find(family, weight))
        })
}

/// The family of a name that ends in an instance number ("Noto Naskh Arabic Regular 2"), a style
/// ("Bold") or both, and the weight the style says (Regular when it names none); `None` when the
/// name has neither.
fn normalize_variant(name: &str) -> Option<(&str, fontdb::Weight)> {
    const SEPARATORS: [char; 4] = [' ', '\u{3000}', '-', '_'];
    let trimmed = name.trim();
    let without_number = trimmed.trim_end_matches(|c: char| c.is_ascii_digit());
    // A number is an instance marker only when set off from the name ("Font 2", not "Font2").
    let numbered = without_number.len() < trimmed.len()
        && without_number.ends_with(SEPARATORS)
        && !without_number.trim_end_matches(SEPARATORS).is_empty();
    let stem = if numbered {
        without_number.trim_end_matches(SEPARATORS)
    } else {
        trimmed
    };
    if let Some((base, weight)) = style_suffix(stem) {
        return Some((base, weight));
    }
    let lower = stem.to_ascii_lowercase();
    for style in ["regular", "normal"] {
        if lower.ends_with(style) {
            let base = stem[..stem.len() - style.len()].trim_end_matches(SEPARATORS);
            if !base.is_empty() {
                return Some((base, fontdb::Weight::NORMAL));
            }
        }
    }
    (numbered && stem != trimmed).then_some((stem, fontdb::Weight::NORMAL))
}

/// The base family and the weight of a name that ends in a style, such as
/// "Segoe UI Bold".
fn style_suffix(name: &str) -> Option<(&str, fontdb::Weight)> {
    const STYLES: [(&str, fontdb::Weight); 4] = [
        ("semibold", fontdb::Weight::SEMIBOLD),
        ("bold", fontdb::Weight::BOLD),
        ("black", fontdb::Weight::BLACK),
        ("heavy", fontdb::Weight::BLACK),
    ];
    let lower = name.to_ascii_lowercase();
    let (style, weight) = STYLES.iter().find(|(style, _)| lower.ends_with(style))?;
    let base = name[..name.len() - style.len()].trim_end_matches([' ', '\u{3000}', '-', '_']);
    (!base.is_empty()).then_some((base, *weight))
}

/// The face the primary font would get for `name` at `weight`, the
/// game's fonts before the host's: what `assign_fonts` loads at
/// [`DEFAULT_UI_FONT_WEIGHT`], and what it would load were the weight read
/// from system variable 125.
pub fn primary_face(
    name: &str,
    game: &FontLibrary,
    system: Option<&FontLibrary>,
    weight: fontdb::Weight,
) -> Option<FontFace> {
    let libraries: Vec<&FontLibrary> = std::iter::once(game).chain(system).collect();
    find_slot_face_weighted(0, name, &libraries, weight)
}

/// Loads into `engine` the fonts `names` ask for, as Game.exe finds them:
/// the game's own fonts before the host's. The primary font falls back to a
/// stand-in family when its own is nowhere, and a fallback font is added for
/// the Japanese text the loaded fonts lack. Slots whose family is nowhere
/// are left as they were. Returns what was loaded.
pub fn assign_fonts(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    system: Option<&FontLibrary>,
) -> Vec<FontAssignment> {
    let libraries: Vec<&FontLibrary> = std::iter::once(game).chain(system).collect();
    let find_weighted = |family: &str, weight: fontdb::Weight| {
        libraries
            .iter()
            .find_map(|library| library.find_with_weight(family, weight))
    };
    let mut assigned = Vec::new();
    for (slot, name) in names.iter().enumerate() {
        let found = find_slot_face(slot, name, &libraries);
        if let Some(face) = found
            && engine.load_font_face(slot, &face.bytes, face.index).is_ok()
        {
            assigned.push(FontAssignment {
                slot: Some(slot),
                family: face.family,
            });
        }
    }
    if !engine.covers('あ')
        && let Some(face) = JAPANESE_FALLBACKS
            .iter()
            .find_map(|family| find_weighted(family, fontdb::Weight::NORMAL))
        && engine.load_fallback_bytes(&face.bytes, face.index).is_ok()
    {
        assigned.push(FontAssignment {
            slot: None,
            family: face.family,
        });
    }
    if !engine.covers('✔')
        && let Some(face) = SYMBOL_FALLBACKS
            .iter()
            .find_map(|family| find_weighted(family, fontdb::Weight::NORMAL))
        && engine
            .load_symbol_fallback_bytes(&face.bytes, face.index)
            .is_ok()
    {
        assigned.push(FontAssignment {
            slot: None,
            family: face.family,
        });
    }
    assigned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;
    use wolf_render::test_font::{
        TEST_GLYPHS, TestGlyph, synthetic_font, synthetic_font_with, synthetic_font_with_tables,
    };

    fn library(families: &[&str]) -> FontLibrary {
        let mut library = FontLibrary::new();
        for family in families {
            library.add_font_data(synthetic_font(family));
        }
        library
    }

    /// A font of `family` whose OS/2 table gives it `weight`.
    fn weighted_font(family: &str, weight: u16) -> Vec<u8> {
        let mut os2 = vec![0u8; 78];
        os2[4..6].copy_from_slice(&weight.to_be_bytes());
        synthetic_font_with_tables(family, &TEST_GLYPHS, 800, vec![(*b"OS/2", os2)])
    }

    /// A library holding `family` in each of `weights`.
    fn weighted_library(faces: &[(&str, &[u16])]) -> FontLibrary {
        let mut library = FontLibrary::new();
        for (family, weights) in faces {
            for weight in *weights {
                library.add_font_data(weighted_font(family, *weight));
            }
        }
        library
    }

    fn names(names: [&str; FONT_SLOTS]) -> [String; FONT_SLOTS] {
        names.map(str::to_owned)
    }

    #[test]
    fn families_are_found_ignoring_case_spaces_and_editor_spellings() {
        let library = library(&["Segoe UI", "MS Gothic", "Meiryo"]);
        assert_eq!(library.len(), 3);
        assert_eq!(library.find("segoe ui").unwrap().family, "Segoe UI");
        assert_eq!(library.find("SegoeUI").unwrap().family, "Segoe UI");
        // The editor writes MS Gothic in full-width letters and katakana.
        assert_eq!(library.find("ＭＳ ゴシック").unwrap().family, "MS Gothic");
        assert_eq!(library.find("メイリオ").unwrap().family, "Meiryo");
        assert_eq!(library.find("Arial Black"), None);
        assert_eq!(library.find(""), None);
    }

    #[test]
    fn font_files_are_found_by_extension_in_the_data_folder() {
        let mut files = MemoryFiles::new();
        for path in [
            "Fonts.TTF",
            "a.otf",
            "b.ttc",
            "c.fnt",
            "d.ttf.wolfx",
            "readme.txt",
        ] {
            files.insert(path, Vec::new());
        }
        assert_eq!(font_file_paths(&files), ["Fonts.TTF", "a.otf", "b.ttc"]);
        assert!(font_file_paths(&MemoryFiles::new()).is_empty());
    }

    #[test]
    fn font_files_are_found_in_nested_folders() {
        let mut files = MemoryFiles::new();
        for path in [
            "root.ttf",
            "fonts/a.ttf",
            "Font/sub/deep/B.OTF",
            "System/c.ttc",
            "Data/Font/d.ttf",
            "Data/fonts/x/e.TtF",
            "BasicData/f.ttf",
            // Four folders below the root; five is one too many.
            "Other/p/q/r/g.ttf",
            "Other/p/q/r/s/h.ttf",
            // The same depth is reached from a font folder, not from the root.
            "System/a/b/c/d/i.ttf",
            "System/a/b/c/d/e/j.ttf",
            "fonts/notes.txt",
            "fonts/sub/k.ttf.bak",
        ] {
            files.insert(path, Vec::new());
        }
        assert_eq!(
            font_file_paths(&files),
            [
                "BasicData/f.ttf",
                "Data/Font/d.ttf",
                "Data/fonts/x/e.TtF",
                "Font/sub/deep/B.OTF",
                "Other/p/q/r/g.ttf",
                "System/a/b/c/d/i.ttf",
                "System/c.ttc",
                "fonts/a.ttf",
                "root.ttf",
            ]
        );
    }

    #[test]
    fn nested_game_fonts_are_registered_once() {
        // `fonts/` is reached from the root walk and as a folder of its own:
        // its font is registered once.
        let mut files = MemoryFiles::new();
        files.insert("fonts/Custom.ttf", synthetic_font("Nested Face"));
        assert_eq!(font_file_paths(&files), ["fonts/Custom.ttf"]);
        let library = game_font_library(&files);
        assert_eq!(library.len(), 1);
        assert_eq!(library.find("Nested Face").unwrap().family, "Nested Face");
    }

    #[test]
    fn game_fonts_load_from_the_data_folder() {
        let mut files = MemoryFiles::new();
        files.insert("Custom.ttf", synthetic_font("Custom Face"));
        files.insert("Broken.ttf", b"not a font".to_vec());
        let library = game_font_library(&files);
        assert_eq!(library.len(), 1);
        assert_eq!(library.find("Custom Face").unwrap().index, 0);
    }

    #[test]
    fn a_wolfx_file_is_refused_even_under_a_font_name() {
        let mut files = MemoryFiles::new();
        files.insert("Custom.ttf", synthetic_font("Custom Face"));
        let mut disguised = b"WOLFX".to_vec();
        disguised.extend(synthetic_font("Locked Face"));
        files.insert("Locked.ttf", disguised);
        let library = game_font_library(&files);
        assert_eq!(library.len(), 1);
        assert!(library.find("Locked Face").is_none());
    }

    #[test]
    fn the_primary_face_is_what_assign_fonts_loads_at_the_given_weight() {
        let game = library(&["Primary"]);
        let face = primary_face("primary", &game, None, DEFAULT_UI_FONT_WEIGHT).unwrap();
        assert_eq!(face.family, "Primary");
        // The synthetic font has the one face, whatever the weight asked.
        assert_eq!(
            primary_face("Primary", &game, None, fontdb::Weight(700)).map(|f| f.bytes),
            Some(face.bytes.clone())
        );
        assert_eq!(face.weight, 400, "the face's own weight");
        let mut engine = FontEngine::new();
        assign_fonts(&mut engine, &names(["Primary", "", "", ""]), &game, None);
        assert_eq!(engine.font_name(0), Some(face.family.as_str()));
        assert!(
            primary_face("Missing", &FontLibrary::new(), None, DEFAULT_UI_FONT_WEIGHT).is_none()
        );
    }

    #[test]
    fn each_slot_gets_the_family_it_names() {
        let game = library(&["Primary", "Sub One", "Unused"]);
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Primary", "sub one", "Missing", ""]),
            &game,
            None,
        );
        assert_eq!(engine.loaded_slots(), [0, 1]);
        assert_eq!(engine.font_name(1), Some("Sub One"));
        assert_eq!(assigned.len(), 2);
        assert_eq!(assigned[0].slot, Some(0));
    }

    #[test]
    fn the_games_fonts_win_over_the_hosts() {
        let game = library(&["Shared"]);
        let system = library(&["Shared", "Other"]);
        let mut engine = FontEngine::new();
        // Both libraries hold "Shared": it is taken from the game's, and
        // "Other", which only the host has, from the host's.
        let assigned = assign_fonts(
            &mut engine,
            &names(["Shared", "Other", "", ""]),
            &game,
            Some(&system),
        );
        assert_eq!(
            assigned
                .iter()
                .map(|a| (a.slot, a.family.as_str()))
                .collect::<Vec<_>>(),
            [(Some(0), "Shared"), (Some(1), "Other")]
        );
    }

    #[test]
    fn windows_sans_serifs_alias_to_metric_compatible_fonts_before_wide_ones() {
        // DejaVu Sans is wider than Segoe UI and Arial; Liberation Sans, Arial
        // itself, Arimo and Noto Sans match them closely.
        let wanted = |installed: &[&str], asked: &str| {
            let mut engine = FontEngine::new();
            assign_fonts(
                &mut engine,
                &names([asked, "", "", ""]),
                &FontLibrary::new(),
                Some(&library(installed)),
            );
            engine.font_name(0).map(str::to_owned)
        };
        let dejavu_first = ["DejaVu Sans", "Noto Sans", "Liberation Sans"];
        assert_eq!(
            wanted(&dejavu_first, "Segoe UI").as_deref(),
            Some("Liberation Sans")
        );
        assert_eq!(
            wanted(&dejavu_first, "Arial").as_deref(),
            Some("Liberation Sans")
        );
        assert_eq!(
            wanted(&["DejaVu Sans", "Noto Sans"], "Segoe UI").as_deref(),
            Some("Noto Sans")
        );
        assert_eq!(
            wanted(&["DejaVu Sans", "Arimo"], "Tahoma").as_deref(),
            Some("Arimo")
        );
        // An installed Segoe UI is the game's own font.
        assert_eq!(
            wanted(&["Liberation Sans", "Segoe UI"], "Segoe UI").as_deref(),
            Some("Segoe UI")
        );
        // Other families do not alias; the stand-ins still prefer the
        // narrow fonts to DejaVu Sans.
        assert_eq!(
            wanted(&["Liberation Sans"], "Comic Sans MS").as_deref(),
            Some("Liberation Sans")
        );
        assert_eq!(
            wanted(&["DejaVu Sans", "Liberation Sans"], "Comic Sans MS").as_deref(),
            Some("Liberation Sans")
        );
    }

    #[test]
    fn roboto_stands_in_for_a_windows_sans_on_android() {
        // Android ships Roboto, not Liberation Sans or Arial; the wide DejaVu
        // Sans is still the last resort.
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "Arial", "", ""]),
            &FontLibrary::new(),
            Some(&library(&["DejaVu Sans", "Roboto"])),
        );
        assert_eq!(engine.font_name(0), Some("Roboto"));
        assert_eq!(engine.font_name(1), Some("Roboto"));
    }

    #[test]
    fn android_cjk_families_stand_in_for_a_missing_primary() {
        for family in ["Noto Serif CJK JP", "Noto Sans CJK KR", "MotoyaLMaru"] {
            let mut engine = FontEngine::new();
            assign_fonts(
                &mut engine,
                &names(["Missing", "", "", ""]),
                &FontLibrary::new(),
                Some(&library(&[family])),
            );
            assert_eq!(engine.font_name(0), Some(family));
        }
    }

    #[test]
    fn a_named_sub_font_aliases_too() {
        let system = library(&["DejaVu Sans", "Liberation Sans"]);
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "Arial", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.font_name(1), Some("Liberation Sans"));
    }

    #[test]
    fn a_face_is_also_found_by_its_postscript_name() {
        // `ariblk.ttf` is "Arial Black" by its PostScript name "Arial-Black";
        // the synthetic font has the one name for both.
        let library = library(&["Arial-Black", "Segoe UI"]);
        assert_eq!(library.find("Arial Black").unwrap().family, "Arial-Black");
        assert_eq!(library.find("arial-black").unwrap().family, "Arial-Black");
        assert_eq!(library.find("Arial"), None);
        assert_eq!(library.find("Segoe UI").unwrap().family, "Segoe UI");
    }

    #[test]
    fn arial_black_falls_back_to_a_metric_compatible_arial() {
        // A sub-font "Arial Black" absent from the host draws in
        // Arial's stand-in rather than the primary font.
        let system = library(&["Noto Sans CJK JP", "Liberation Sans"]);
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "Arial Black", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.font_name(1), Some("Liberation Sans"));
    }

    #[test]
    fn the_primary_font_falls_back_to_a_stand_in_family() {
        let system = library(&["DejaVu Sans", "Noto Sans CJK JP"]);
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Segoe UI", "Arial Black", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        // Japanese-capable families come first; a missing sub-font takes
        // the same stand-in rather than staying empty.
        assert_eq!(engine.loaded_slots(), [0, 1]);
        assert_eq!(engine.font_name(0), Some("Noto Sans CJK JP"));
        assert_eq!(engine.font_name(1), Some("Noto Sans CJK JP"));
        // (The synthetic DejaVu Sans has no `✔`, so it is also the symbol
        // fallback; the real one has it.)
        assert_eq!(assigned.iter().filter(|a| a.slot.is_some()).count(), 2);
    }

    #[test]
    fn sub_font_target_weights_follow_the_family_name() {
        let primary = DEFAULT_UI_FONT_WEIGHT;
        let weight = |slot, name| slot_target_weight(slot, name, primary);
        assert_eq!(weight(0, "Arial Black"), primary);
        assert_eq!(weight(1, "Arial Black"), fontdb::Weight::BLACK);
        assert_eq!(weight(2, "Segoe UI Heavy"), fontdb::Weight::BLACK);
        assert_eq!(weight(3, "Segoe UI Bold"), fontdb::Weight::BOLD);
        assert_eq!(weight(1, "Segoe UI Semibold"), fontdb::Weight::SEMIBOLD);
        assert_eq!(weight(1, "Meiryo"), fontdb::Weight::NORMAL);
        assert_eq!(weight(2, ""), fontdb::Weight::NORMAL);
    }

    #[test]
    fn sub_font_arial_black_resolves_heavy_weight_when_aliasing_or_falling_back() {
        // Aliased to a sans family: its heaviest face, not the Regular one.
        let sans = weighted_library(&[("Liberation Sans", &[400, 700])]);
        let face = find_slot_face(1, "Arial Black", &[&sans]).unwrap();
        assert_eq!(
            (face.family.as_str(), face.weight),
            ("Liberation Sans", 700)
        );
        // Falling back to a primary stand-in: its Black face when it has one.
        let cjk = weighted_library(&[("Noto Sans CJK JP", &[400, 700, 900])]);
        let face = find_slot_face(1, "Arial Black", &[&cjk]).unwrap();
        assert_eq!(
            (face.family.as_str(), face.weight),
            ("Noto Sans CJK JP", 900)
        );
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "Arial Black", "", ""]),
            &FontLibrary::new(),
            Some(&cjk),
        );
        assert_eq!(engine.loaded_slots(), [0, 1]);
        // The primary font stays at its own weight.
        let primary = find_slot_face(0, "Segoe UI", &[&cjk]).unwrap();
        assert_eq!(primary.weight, 400);
    }

    #[test]
    fn style_suffixes_in_a_family_name_select_that_weight_of_the_base_family() {
        let segoe = weighted_library(&[("Segoe UI", &[400, 600, 700])]);
        let weight = |slot, name| find_slot_face(slot, name, &[&segoe]).unwrap().weight;
        assert_eq!(weight(1, "Segoe UI Bold"), 700);
        assert_eq!(weight(1, "Segoe UI Semibold"), 600);
        assert_eq!(weight(0, "Segoe UI Bold"), 700);
        assert_eq!(weight(1, "Segoe UI"), 400);
        // A missing base family still aliases at the suffix's weight.
        let liberation = weighted_library(&[("Liberation Sans", &[400, 700])]);
        let face = find_slot_face(1, "Segoe UI Bold", &[&liberation]).unwrap();
        assert_eq!(
            (face.family.as_str(), face.weight),
            ("Liberation Sans", 700)
        );
    }

    /// A font of `family` with a glyph for each of `chars`.
    fn font_covering(family: &str, chars: &[char]) -> Vec<u8> {
        let glyphs: Vec<TestGlyph> = TEST_GLYPHS
            .iter()
            .copied()
            .chain(chars.iter().map(|&c| TestGlyph {
                c,
                advance: 600,
                bottom: 0,
            }))
            .collect();
        synthetic_font_with(family, &glyphs, 800)
    }

    /// Yeh final, Beh initial, Reh final and Ain initial: the pre-shaped "Arabic" of a game's
    /// language menu.
    const ARABIC_FORMS: [char; 4] = ['\u{FEF2}', '\u{FE91}', '\u{FEAE}', '\u{FECB}'];

    #[test]
    fn variant_markers_are_stripped_from_a_family_name() {
        let normalized = |name| normalize_variant(name).map(|(base, weight)| (base, weight.0));
        assert_eq!(
            normalized("Noto Naskh Arabic Regular 2"),
            Some(("Noto Naskh Arabic", 400))
        );
        assert_eq!(
            normalized("Noto Naskh Arabic Bold 2"),
            Some(("Noto Naskh Arabic", 700))
        );
        assert_eq!(
            normalized("Noto Naskh Arabic 3"),
            Some(("Noto Naskh Arabic", 400))
        );
        assert_eq!(normalized("Segoe UI Regular"), Some(("Segoe UI", 400)));
        assert_eq!(normalized("Segoe UI Semibold"), Some(("Segoe UI", 600)));
        // Nothing to strip, or nothing left of the name, or a digit that belongs to it.
        assert_eq!(normalized("Noto Naskh Arabic"), None);
        assert_eq!(normalized("Font2"), None);
        assert_eq!(normalized("Regular"), None);
        assert_eq!(normalized("2"), None);
    }

    #[test]
    fn an_arabic_font_the_host_lacks_resolves_to_a_face_with_arabic_glyphs() {
        // The game's own "Noto Naskh Arabic Regular 2" is a `.wolfx` and never loads, and the host
        // has no Noto Arabic either: Arial has the presentation forms, Meiryo has none.
        let mut system = FontLibrary::new();
        system.add_font_data(font_covering("Meiryo", &[]));
        system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Meiryo", "", "", "Noto Naskh Arabic Regular 2"]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.font_name(3), Some("Arial"));
        assert!(assigned.iter().any(|a| a.slot == Some(3)));
        for c in ARABIC_FORMS {
            assert!(engine.covers(c), "{c:?}");
        }
    }

    #[test]
    fn the_noto_arabic_family_wins_over_the_windows_faces() {
        let mut system = FontLibrary::new();
        system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
        system.add_font_data(font_covering("Noto Sans Arabic", &ARABIC_FORMS));
        let regular = find_slot_face(3, "Noto Naskh Arabic Regular 2", &[&system]).unwrap();
        assert_eq!(regular.family, "Noto Sans Arabic");
        let mut system = FontLibrary::new();
        system.add_font_data(font_covering("Arial", &ARABIC_FORMS));
        system.add_font_data(font_covering("Segoe UI", &ARABIC_FORMS));
        let face = find_slot_face(3, "Noto Naskh Arabic Regular 2", &[&system]).unwrap();
        assert_eq!(face.family, "Arial");
    }

    #[test]
    fn a_numbered_font_name_finds_its_base_family_in_the_named_weight() {
        let naskh = weighted_library(&[("Noto Naskh Arabic", &[400, 700])]);
        let weight = |name| find_slot_face(3, name, &[&naskh]).unwrap();
        let regular = weight("Noto Naskh Arabic Regular 2");
        assert_eq!(
            (regular.family.as_str(), regular.weight),
            ("Noto Naskh Arabic", 400)
        );
        let bold = weight("Noto Naskh Arabic Bold 2");
        assert_eq!(
            (bold.family.as_str(), bold.weight),
            ("Noto Naskh Arabic", 700)
        );
    }

    #[test]
    fn the_arabic_chain_serves_arabic_names_only() {
        // Tahoma is on the Arabic chain and on no other.
        let mut system = FontLibrary::new();
        system.add_font_data(font_covering("Tahoma", &ARABIC_FORMS));
        let face = find_slot_face(3, "Droid Arabic Kufi", &[&system]).unwrap();
        assert_eq!(face.family, "Tahoma");
        assert_eq!(find_slot_face(3, "onryou", &[&system]), None);
    }

    #[test]
    fn vertical_at_prefix_in_font_family_is_stripped_to_match_base_family() {
        let library = library(&["MS Mincho"]);
        assert_eq!(library.find("@ＭＳ 明朝").unwrap().family, "MS Mincho");
        assert_eq!(library.find("＠ＭＳ 明朝").unwrap().family, "MS Mincho");
        assert_eq!(library.find("@MS Mincho").unwrap().family, "MS Mincho");
        assert_eq!(library.find("@"), None);
        let found = find_slot_face(2, "@ＭＳ 明朝", &[&library]).unwrap();
        assert_eq!(found.family, "MS Mincho");
    }

    #[test]
    fn empty_sub_font_slots_remain_unassigned() {
        let system = library(&["Noto Sans CJK JP"]);
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", " "]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.loaded_slots(), [0]);
        for slot in 1..FONT_SLOTS {
            assert_eq!(find_slot_face(slot, "", &[&system]), None);
        }
        assert_eq!(find_slot_face(3, " ", &[&system]), None);
    }

    #[test]
    fn named_sub_font_missing_from_host_falls_back_to_primary_fallbacks() {
        let system = library(&["Noto Sans CJK JP"]);
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "onryou", "Meiryo"]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.loaded_slots(), [0, 2, 3]);
        assert_eq!(engine.font_name(2), Some("Noto Sans CJK JP"));
        // A bold sub-font takes the stand-in's bold face.
        let cjk = weighted_library(&[("Noto Sans CJK JP", &[400, 700])]);
        let face = find_slot_face(2, "onryou Bold", &[&cjk]).unwrap();
        assert_eq!(face.weight, 700);
        // Nothing to stand in: the slot stays empty.
        assert_eq!(find_slot_face(2, "onryou", &[&FontLibrary::new()]), None);
    }

    #[test]
    fn nothing_is_loaded_without_fonts() {
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&FontLibrary::new()),
        );
        assert_eq!(assigned, []);
        assert!(engine.loaded_slots().is_empty());
        assert!(!engine.covers('a'));
    }

    #[test]
    fn the_fallback_font_is_added_only_when_no_loaded_font_covers_kana() {
        // The synthetic fonts all have kana, so a game font that covers it
        // needs no fallback...
        let game = library(&["Primary"]);
        let system = library(&["Noto Sans CJK JP"]);
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Primary", "", "", ""]),
            &game,
            Some(&system),
        );
        assert_eq!(engine.fallback_name(), None);
        // ...and neither does the stand-in that replaces a missing primary.
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Missing", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.font_name(0), Some("Noto Sans CJK JP"));
        assert_eq!(engine.fallback_name(), None);
    }

    #[test]
    fn every_japanese_family_is_a_fallback_for_kana() {
        // Nothing is named and the primary's stand-ins (Meiryo, Yu Gothic...)
        // are absent, so no font covers kana; the fallback is the family the
        // host has.
        for family in ["BIZ-UDGothic", "MS PGothic", "MS UI Gothic", "Meiryo UI"] {
            let mut engine = FontEngine::new();
            let system = library(&[family]);
            let assigned = assign_fonts(
                &mut engine,
                &names(["", "", "", ""]),
                &FontLibrary::new(),
                Some(&system),
            );
            assert_eq!(
                assigned,
                [FontAssignment {
                    slot: None,
                    family: family.to_owned()
                }]
            );
            assert!(engine.covers('あ'), "{family}");
        }
    }

    #[test]
    fn proportional_ui_japanese_fonts_are_preferred_as_fallbacks() {
        // Game.exe's wrapping and spacing follow the order Windows links the
        // faces from Segoe UI: Meiryo UI and MS UI Gothic before Yu Gothic UI.
        assert_eq!(
            JAPANESE_FALLBACKS,
            [
                "Meiryo UI",
                "MS UI Gothic",
                "MS PGothic",
                "Meiryo",
                "MS Gothic",
                "Yu Gothic",
                "Yu Gothic UI",
                "BIZ-UDGothic",
                "Hiragino Sans",
                "Noto Sans CJK JP",
                "Noto Sans JP",
                "IPAexGothic",
                "IPAGothic",
                "TakaoPGothic",
                "VL Gothic",
                "Noto Serif CJK JP",
                "MotoyaLMaru",
                "MotoyaGothic",
            ]
        );
        for (installed, expected) in [
            (&["Meiryo UI", "Yu Gothic UI"][..], "Meiryo UI"),
            (&["Yu Gothic UI", "MS UI Gothic"][..], "MS UI Gothic"),
            (&["Yu Gothic UI"][..], "Yu Gothic UI"),
        ] {
            let system = library(installed);
            let assigned = assign_fonts(
                &mut FontEngine::new(),
                &names(["", "", "", ""]),
                &FontLibrary::new(),
                Some(&system),
            );
            assert_eq!(
                assigned,
                [FontAssignment {
                    slot: None,
                    family: expected.to_owned()
                }],
                "{installed:?}"
            );
        }
    }

    /// A font of `family` whose only glyph is `✔`.
    fn checkmark_font(family: &str) -> Vec<u8> {
        let glyph = TestGlyph {
            c: '✔',
            advance: 1000,
            bottom: 0,
        };
        synthetic_font_with(family, &[glyph], 800)
    }

    fn symbol_assignments(assigned: &[FontAssignment]) -> Vec<&str> {
        assigned
            .iter()
            .filter(|a| a.slot.is_none())
            .map(|a| a.family.as_str())
            .collect()
    }

    #[test]
    fn a_symbol_font_supplies_the_shop_checkmark() {
        assert_eq!(
            SYMBOL_FALLBACKS,
            [
                "Segoe UI Symbol",
                "DejaVu Sans",
                "Noto Sans Symbols 2",
                "Noto Sans Symbols",
                "Segoe UI Emoji",
                "Apple Symbols",
            ]
        );
        // CE 86 prints U+2714, which Segoe UI lacks; Windows links it from
        // Segoe UI Symbol.
        let mut system = library(&["Segoe UI"]);
        system.add_font_data(checkmark_font("Segoe UI Symbol"));
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert!(!engine.has_font(1));
        assert_eq!(engine.font_name(0), Some("Segoe UI"));
        assert!(engine.covers('✔'));
        assert_eq!(symbol_assignments(&assigned), ["Segoe UI Symbol"]);
    }

    #[test]
    fn the_first_listed_symbol_family_is_loaded() {
        let mut system = FontLibrary::new();
        system.add_font_data(checkmark_font("Noto Sans Symbols"));
        system.add_font_data(checkmark_font("DejaVu Sans"));
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        // DejaVu Sans stands in for the primary font and already has it.
        assert_eq!(engine.font_name(0), Some("DejaVu Sans"));
        assert_eq!(symbol_assignments(&assigned), Vec::<&str>::new());

        let mut system = FontLibrary::new();
        system.add_font_data(checkmark_font("Noto Sans Symbols"));
        system.add_font_data(checkmark_font("Noto Sans Symbols 2"));
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(symbol_assignments(&assigned), ["Noto Sans Symbols 2"]);
    }

    #[test]
    fn no_symbol_font_is_loaded_when_a_font_already_has_the_checkmark() {
        let mut system = FontLibrary::new();
        system.add_font_data(checkmark_font("Segoe UI Symbol"));
        let mut game = FontLibrary::new();
        game.add_font_data(checkmark_font("Own"));
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Own", "", "", ""]),
            &game,
            Some(&system),
        );
        assert_eq!(symbol_assignments(&assigned), Vec::<&str>::new());
        assert!(engine.covers('✔'));
    }

    #[test]
    fn windows_font_folders_are_probed_on_unix_hosts() {
        // WSL mounts the C: drive at /mnt/c, MSYS-style layouts at /c.
        assert_eq!(
            HOST_WINDOWS_FONT_DIRS,
            ["/mnt/c/Windows/Fonts", "/c/Windows/Fonts"]
        );
    }

    #[test]
    fn the_primary_font_is_loaded_in_the_semibold_weight() {
        // SysVar 125 = 5 reaches GDI as `lfWeight` 500, which picks
        // `seguisb.ttf` for Segoe UI.
        let system = FontLibrary::system();
        let (Some(regular), Some(semibold)) = (
            system.find("Segoe UI"),
            system.find_with_weight("Segoe UI", DEFAULT_UI_FONT_WEIGHT),
        ) else {
            return; // no Windows fonts on this host
        };
        if regular.bytes == semibold.bytes {
            return; // the host has no Semibold face
        }
        let line = "make any sound. I'm sorry if you didn't hear anything.";
        let width = |face: &FontFace| {
            let mut engine = FontEngine::new();
            engine.load_font_face(0, &face.bytes, face.index).unwrap();
            engine.text_width(0, line, 24)
        };
        let mut engine = FontEngine::new();
        assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        assert_eq!(engine.text_width(0, line, 24), width(&semibold));
        assert_ne!(width(&semibold), width(&regular));
    }

    #[test]
    fn the_primary_weight_is_what_gdi_matches_for_lf_weight_500() {
        // SysVar 125 = 5 is `lfWeight` 500: 100 from both Segoe UI's Regular and
        // Semibold (the heavier wins the tie), but 100 from Meiryo's Regular and 200
        // from its Bold.
        let system = FontLibrary::system();
        let same = |a: &FontFace, b: &FontFace| (&a.bytes, a.index) == (&b.bytes, b.index);
        if let (Some(regular), Some(weighted)) = (
            system.find("Meiryo"),
            system.find_with_weight("Meiryo", DEFAULT_UI_FONT_WEIGHT),
        ) {
            assert!(same(&regular, &weighted), "Meiryo stays Regular");
        }
        if let (Some(regular), Some(weighted)) = (
            system.find("Segoe UI"),
            system.find_with_weight("Segoe UI", DEFAULT_UI_FONT_WEIGHT),
        ) && system
            .find_with_weight("Segoe UI", fontdb::Weight::SEMIBOLD)
            .is_some_and(|semibold| !same(&regular, &semibold))
        {
            assert!(!same(&regular, &weighted), "Segoe UI takes Semibold");
        }
    }

    #[test]
    fn the_japanese_fallback_is_loaded_in_the_regular_weight() {
        // GDI font linking of Segoe UI points to the Regular faces; the Semibold
        // of a UI face is wider and overflows CE 143's 584 px lines.
        let system = FontLibrary::system();
        let mut engine = FontEngine::new();
        let assigned = assign_fonts(
            &mut engine,
            &names(["Segoe UI", "", "", ""]),
            &FontLibrary::new(),
            Some(&system),
        );
        let Some(family) = assigned
            .iter()
            .find(|a| a.slot.is_none() && JAPANESE_FALLBACKS.contains(&a.family.as_str()))
            .map(|a| a.family.clone())
        else {
            return; // no Windows fonts on this host
        };
        let (Some(regular), Some(semibold)) = (
            system.find(&family),
            system.find_with_weight(&family, DEFAULT_UI_FONT_WEIGHT),
        ) else {
            return;
        };
        if regular.bytes == semibold.bytes {
            return; // the host has no Semibold face
        }
        let line = "\u{3000}ユーザデータベースのタイプ「防具」が更新されていません。";
        let width = |face: &FontFace| {
            let mut engine = FontEngine::new();
            engine.load_font_face(0, &face.bytes, face.index).unwrap();
            engine.text_width(0, line, 24)
        };
        assert_eq!(engine.text_width(0, line, 24), width(&regular), "{family}");
        assert_ne!(width(&semibold), width(&regular), "{family}");
    }

    #[test]
    fn the_ui_font_is_the_first_candidate_that_builds() {
        let dir = std::env::temp_dir().join(format!("easywolf-ui-font-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (absent, junk, good) = (
            dir.join("absent.ttf"),
            dir.join("junk.ttf"),
            dir.join("Roboto-Regular.ttf"),
        );
        std::fs::write(&junk, b"not a font").unwrap();
        std::fs::write(&good, synthetic_font("Roboto")).unwrap();
        let font = load_ui_font(&[absent.as_path(), junk.as_path(), good.as_path()])
            .expect("the third candidate builds");
        assert!(font.lookup_glyph_index('m') != 0);
        assert!(load_ui_font(&[absent.as_path(), junk.as_path()]).is_none());
        assert!(load_ui_font(&[]).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_font_file_too_large_to_build_is_passed_over() {
        let dir = std::env::temp_dir().join(format!("easywolf-big-font-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big, small) = (dir.join("big.ttf"), dir.join("small.ttf"));
        // A valid font followed by padding past the limit: still too large to build.
        let mut bytes = synthetic_font("Big");
        bytes.resize(usize::try_from(UI_FONT_MAX_BYTES).unwrap() + 1, 0);
        std::fs::write(&big, bytes).unwrap();
        std::fs::write(&small, synthetic_font("Small")).unwrap();
        assert!(load_ui_font(&[big.as_path()]).is_none());
        assert!(load_ui_font(&[big.as_path(), small.as_path()]).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_host_ui_font_is_read_once_and_shared() {
        let (first, second) = (FontLibrary::system_ui_font(), FontLibrary::system_ui_font());
        assert_eq!(first.is_some(), second.is_some());
        if let (Some(first), Some(second)) = (first, second) {
            assert!(Arc::ptr_eq(&first, &second));
        }
    }

    #[test]
    fn fonts_are_loaded_from_extra_folders_that_exist() {
        let dir = std::env::temp_dir().join(format!("easywolf-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meiryo.ttf"), synthetic_font("Meiryo")).unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a font").unwrap();
        let missing = dir.join("absent");
        let mut library = FontLibrary::new();
        library.add_font_dirs(&[missing.as_path(), dir.as_path()]);
        assert_eq!(library.len(), 1);
        assert_eq!(library.find("Meiryo").unwrap().family, "Meiryo");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
