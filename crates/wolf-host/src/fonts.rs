//! Finding the fonts a game names.
//!
//! `Game.dat` names four font families: the primary font and three
//! sub-fonts. Game.exe registers the `*.ttf`, `*.otf` and `*.ttc` files of
//! the game folder and its `Data` folder with Windows (`FindFirstFileW` and
//! `AddFontResourceExW`), so a family name finds
//! them before the installed fonts. Here a [`FontLibrary`] holds the
//! game's fonts, and on platforms with a disk another the host's;
//! [`assign_fonts`] gives each slot of a [`FontEngine`] the family it names.
//! A name is a family name or a face's full name; the game's own fonts are also found by a name
//! with a font file extension. A slot whose name finds nothing takes a stand-in: MS Gothic, which
//! Windows' font mapper picks, before Ver 3.00, and Yu Gothic UI from it; text no
//! font covers is drawn by the engine's bitmap font.
//!
//! Wrapped fonts (`*.ttf.wolfx`, `*.otf.wolfx`, `*.ttc.wolfx`) are found like plain ones and
//! unwrapped in memory by [`FontLibrary::add_font_data`] when they are keyless
//! ([`wolf_parsers::unwrap_wolfx_font`]): the plain font bytes live in RAM only, are never
//! written anywhere, and reach the font parser only after they pass a font-header check. A
//! wrapped font that is keyed, corrupt, wraps something other than a font, or cannot be read in
//! a build without the `default-framing` feature is passed over for the fallback font. Bitmap
//! fonts (`*.fnt`) are not read.

mod stand_in;

use std::borrow::Cow;
use std::cell::OnceCell;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashSet;
use std::ops::Range;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, OnceLock};

use wolf_core::{ANSI_FACE_FALLBACK, CompatProfile};
#[cfg(not(target_arch = "wasm32"))]
use wolf_parsers::protection::is_wolfx_font_name;
use wolf_parsers::protection::{is_font_file_name, is_wolfx};
use wolf_render::{FONT_SLOTS, FontEngine, FontReader};

use crate::files::GameFiles;
use stand_in::{SEGOE_UI_STAND_IN_FAMILY, cover_default_ui, cover_slot, segoe_ui_stand_in};

/// The weight of the primary font: system variable 125 defaults to 5, which
/// `DxLib` passes to GDI as `lfWeight` 500 (`Thick * 100`).
/// GDI takes the face of the family closest to it, the lighter on a tie: the
/// Regular face of Segoe UI (`segoeui.ttf` 400 and `seguisb.ttf` 600 are both
/// 100 away) and of a family with only Regular and Bold (Meiryo, 400 against 700). The Japanese fallbacks stay Regular: GDI
/// font linking of Segoe UI points to `YuGothR.ttc` and `meiryo.ttc`, whose
/// Regular faces are narrower than Yu Gothic UI Semibold.
pub const DEFAULT_UI_FONT_WEIGHT: fontdb::Weight = fontdb::Weight(500);

/// The family Windows' font mapper picks for a face name it has no family of (8 pixels per
/// Latin character at size 16): what a slot naming an unknown family draws in.
const UNKNOWN_FAMILY_FACE: &str = "MS Gothic";

/// Probe order for an unknown family from Ver 3.34: `Yu Gothic UI`, then [`UNKNOWN_FAMILY_FACE`].
/// Below it the order is reversed.
const UNKNOWN_FAMILY_PROBES: [&str; 2] = ["Yu Gothic UI", UNKNOWN_FAMILY_FACE];

/// What a primary font the game does not name takes, ahead of [`PRIMARY_FALLBACKS`].
const UNNAMED_PRIMARY_FACES: [&str; 3] = ["MS UI Gothic", "Meiryo UI", "MS Gothic"];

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
/// The families that stand in for an Arabic font the host lacks or the game ships wrapped
/// (`.wolfx`) in a form that cannot be unwrapped, best first: the Noto Arabic faces (Android's `/system/fonts`, or a font the user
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

/// Families that draw the Hangul Latin and Japanese fonts lack: Windows
/// links Malgun Gothic from Segoe UI.
const HANGUL_FALLBACKS: [&str; 9] = [
    "Malgun Gothic",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "Apple SD Gothic Neo",
    "NanumGothic",
    "Nanum Gothic",
    "Gulim",
    "Batang",
    "Droid Sans Fallback",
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

/// The largest font file [`FontLibrary::system_ui_font`] opens. A face keeps its whole file in
/// memory (31 MiB for Android's Noto Sans CJK), which is a price the UI's handful of strings does
/// not warrant; a larger file is passed over for the next candidate, and the built-in 8 x 8 font
/// draws what no face covers.
#[cfg(not(target_arch = "wasm32"))]
const UI_FONT_MAX_BYTES: u64 = 8 << 20;

/// The first of `candidates` that is a font of at most [`UI_FONT_MAX_BYTES`] and parses.
#[cfg(not(target_arch = "wasm32"))]
fn load_ui_font(candidates: &[&Path]) -> Option<Arc<wolf_render::FontFace>> {
    candidates.iter().find_map(|path| {
        let size = std::fs::metadata(path).ok()?.len();
        if size > UI_FONT_MAX_BYTES {
            return None;
        }
        if is_wolfx_font_name(&path.to_string_lossy()) {
            log::info!("{}: a wrapped font is not read", path.display());
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        if is_wolfx("", &bytes) {
            log::info!("{}: a wrapped font is not read", path.display());
            return None;
        }
        wolf_render::FontFace::from_vec(bytes, 0).ok().map(Arc::new)
    })
}

/// The files of a Windows font folder the games and the fallback tables
/// name. Reading the whole folder (hundreds of files, ~500 MB; ~15 s over
/// WSL's 9P bridge) is slow, so [`FontLibrary::system`] reads only these:
/// on Windows until a game names a family they lack, and through a mounted
/// drive unless none of them is there.
#[cfg(not(target_arch = "wasm32"))]
const HOST_WINDOWS_FONT_FILES: [&str; 29] = [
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
    "mingliub.ttc",
    "simsun.ttc",
    "BIZ-UDGothicR.ttc",
    "BIZ-UDGothicB.ttc",
    "malgun.ttf",
    "malgunbd.ttf",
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
    /// The font file's bytes.
    pub bytes: Vec<u8>,
    /// The face's index in a font collection; 0 for a single font.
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
    /// The `nameID 1` family of each face (what GDI matches besides `nameID 16`, which
    /// `fontdb` keeps instead of it when a font has both).
    gdi_families: std::collections::HashMap<fontdb::ID, Vec<String>>,
    /// The `nameID 4` (full) names of each face, every localized record.
    full_names: std::collections::HashMap<fontdb::ID, Vec<String>>,
    /// Where this library holds only part of the host's fonts: the rest of them, known by
    /// family and read only when a lookup asks for one of their families.
    #[cfg(not(target_arch = "wasm32"))]
    rest: Option<HostFiles>,
}

/// How the host's fonts are got, when and if a lookup needs them.
pub(crate) type HostFonts = fn() -> &'static FontLibrary;

/// How the families of every font file of the host are got, when a lookup first needs them.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type HostFiles = fn() -> &'static HostFontFiles;

impl FontLibrary {
    /// Creates an empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds every face of the font file `bytes`. A font that does not parse adds none.
    ///
    /// A wrapped (`WOLFX`) font is first unwrapped in memory
    /// ([`wolf_parsers::unwrap_wolfx_font`]); the plain bytes go straight to the parser and are
    /// never written out. A wrapped font that cannot be unwrapped (keyed, corrupt, not a font,
    /// or a build without the `default-framing` feature) adds none, and a fallback font stands
    /// in for it.
    pub fn add_font_data(&mut self, mut bytes: Vec<u8>) {
        if is_wolfx("", &bytes) {
            match wolf_parsers::unwrap_wolfx_font(&bytes) {
                Ok(font) => bytes = font,
                Err(error) => {
                    log::info!(
                        "a wrapped font is not read ({error}); a fallback font stands in for it"
                    );
                    return;
                }
            }
        }
        self.db.load_font_data(bytes);
        self.index_gdi_families();
    }

    /// Reads the `nameID 1` families of the faces added since the last call.
    fn index_gdi_families(&mut self) {
        let ids: Vec<fontdb::ID> = self
            .db
            .faces()
            .map(|face| face.id)
            .filter(|id| !self.gdi_families.contains_key(id))
            .collect();
        for id in ids {
            let (families, full) = self
                .db
                .with_face_data(id, |data, index| {
                    (face_names(data, index, &[1]), face_names(data, index, &[4]))
                })
                .unwrap_or_default();
            self.gdi_families.insert(id, families);
            self.full_names.insert(id, full);
        }
    }

    /// The fonts installed on the host: the platform's font folders and
    /// fontconfig's, on Android the folders of `ANDROID_FONT_DIRS`, and on a Unix host the Windows
    /// fonts a mounted C: drive holds (`HOST_WINDOWS_FONT_FILES` of `HOST_WINDOWS_FONT_DIRS`).
    ///
    /// On Windows only the files of `HOST_WINDOWS_FONT_FILES` are read here. When a game names
    /// a family that neither it nor they have, [`assign_fonts`] reads the name tables of the
    /// other installed fonts (`HostFontFiles`) and adds just the files of the families the
    /// assignment can ask for, rather than parsing every installed font.
    /// The library is indexed once per process and cloned on later calls.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn system() -> Self {
        Self::system_ref().clone()
    }

    /// [`Self::system`] without the copy.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn system_ref() -> &'static Self {
        #[cfg(target_os = "windows")]
        {
            static QUICK: OnceLock<FontLibrary> = OnceLock::new();
            QUICK.get_or_init(|| {
                let windows = std::env::var_os("WINDIR")
                    .map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from);
                Self::quick_index(&windows.join("Fonts"), HostFontFiles::windows)
                    .unwrap_or_else(|| Self::system_full().clone())
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self::system_full()
        }
    }

    /// Every font installed on the host, indexed once per process.
    #[cfg(not(target_arch = "wasm32"))]
    fn system_full() -> &'static Self {
        static FULL: OnceLock<FontLibrary> = OnceLock::new();
        FULL.get_or_init(|| {
            let mut library = Self::new();
            library.db.load_system_fonts();
            library.index_gdi_families();
            #[cfg(target_os = "android")]
            {
                for dir in ANDROID_FONT_DIRS
                    .map(std::path::Path::new)
                    .iter()
                    .filter(|dir| dir.is_dir())
                {
                    library.db.load_fonts_dir(dir);
                }
                library.index_gdi_families();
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
    }

    /// Builds the host font indexes a later lookup of a family the game lacks would otherwise
    /// build on the spot: every installed font (`system_full`) where that is what
    /// [`Self::system`] holds, and on Windows the name tables of the installed font files that
    /// complete the quick index of the common files. Each index is built once per process; a
    /// second call returns at once.
    #[cfg(not(target_arch = "wasm32"))]
    fn warm_system_indexes() {
        let _ = Self::system_ref();
        #[cfg(target_os = "windows")]
        let _ = HostFontFiles::windows();
    }

    /// The `HOST_WINDOWS_FONT_FILES` of the font folder `dir`, to be completed from `rest`;
    /// `None` when the folder holds none of them.
    #[cfg(any(target_os = "windows", all(test, not(target_arch = "wasm32"))))]
    fn quick_index(dir: &Path, rest: HostFiles) -> Option<Self> {
        let mut library = Self::new();
        if !library.load_known_windows_files(dir) {
            return None;
        }
        library.index_gdi_families();
        library.rest = Some(rest);
        Some(library)
    }

    /// This library, completed for `names` when it is a part of the host's fonts and one of the
    /// families `names` asks for is neither here nor among `game`'s.
    ///
    /// The completion holds, besides this library's faces, every host face of every family an
    /// assignment of `names` can look up ([`lookup_families`]), so each lookup finds the face
    /// it would find among all the host's fonts. Only the name tables of the other font files
    /// are read to find them ([`HostFontFiles`]), and only the matching files are added: a
    /// family installed nowhere costs that one name-table pass, never a parse of every font.
    fn completed_for<N: AsRef<str>>(&self, names: &[N], game: &Self) -> Cow<'_, Self> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rest) = self.rest {
            let lacking = |name: &str| {
                !name.trim().is_empty() && !game.has_family(name) && !self.has_family(name)
            };
            if names.iter().any(|name| lacking(name.as_ref()))
                && let Some(completed) = self.with_files_of(rest(), &lookup_families(names))
            {
                return Cow::Owned(completed);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (names, game);
        Cow::Borrowed(self)
    }

    /// This library with the files of `host` that hold a face of one of `wanted` (as
    /// [`family_key`]s) and are not here yet; `None` when there is no such file.
    #[cfg(not(target_arch = "wasm32"))]
    fn with_files_of(&self, host: &HostFontFiles, wanted: &HashSet<String>) -> Option<Self> {
        let held: HashSet<String> = self
            .db
            .faces()
            .filter_map(|face| match &face.source {
                fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => {
                    Some(path_key(path))
                }
                fontdb::Source::Binary(_) => None,
            })
            .collect();
        let mut files = host
            .files_of(wanted)
            .filter(|path| !held.contains(&path_key(path)))
            .peekable();
        files.peek()?;
        let mut library = Self {
            rest: None,
            ..self.clone()
        };
        for path in files {
            if let Err(error) = library.db.load_font_file(path) {
                log::info!("{}: not read ({error})", path.display());
            }
        }
        library.index_gdi_families();
        Some(library)
    }

    /// The device's own UI face, for the player's overlay and catalogue: the first of
    /// `UI_FONT_FILES` that exists (Roboto on Android, Segoe UI on Windows, `DejaVu` Sans on
    /// Linux) and is small enough to build (`UI_FONT_MAX_BYTES`); `None` when the host has
    /// none, and the UI then draws with the built-in 8 x 8 font alone. Read once per process and
    /// shared afterwards.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn system_ui_font() -> Option<Arc<wolf_render::FontFace>> {
        static UI_FONT: OnceLock<Option<Arc<wolf_render::FontFace>>> = OnceLock::new();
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
        if !self.load_known_windows_files(dir) {
            self.db.load_fonts_dir(dir);
        }
        self.index_gdi_families();
    }

    /// Loads the `HOST_WINDOWS_FONT_FILES` that `dir` holds; whether there was any.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_known_windows_files(&mut self, dir: &std::path::Path) -> bool {
        let mut found = false;
        for file in HOST_WINDOWS_FONT_FILES {
            let path = dir.join(file);
            if path.is_file() {
                found |= self.db.load_font_file(&path).is_ok();
            }
        }
        found
    }

    /// Adds the `*.ttf`, `*.otf` and `*.ttc` files found under each of
    /// `dirs`; folders that do not exist add nothing.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn add_font_dirs(&mut self, dirs: &[&std::path::Path]) {
        for dir in dirs.iter().filter(|dir| dir.is_dir()) {
            self.db.load_fonts_dir(dir);
        }
        self.index_gdi_families();
    }

    /// The number of faces.
    pub fn len(&self) -> usize {
        self.db.len()
    }

    /// Returns whether the library holds no face.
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

    /// Whether `face` goes by the family whose [`family_key`] is `wanted`.
    fn is_of_family(&self, face: &fontdb::FaceInfo, wanted: &str) -> bool {
        face.families
            .iter()
            .any(|(name, _)| family_key(name) == wanted)
            || self
                .gdi_families
                .get(&face.id)
                .is_some_and(|names| names.iter().any(|name| family_key(name) == wanted))
    }

    /// Whether the library has a face of `family`.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_family(&self, family: &str) -> bool {
        let wanted = family_key(family);
        !wanted.is_empty() && self.db.faces().any(|face| self.is_of_family(face, &wanted))
    }

    /// The face of `family` closest to `weight`, upright and of normal width
    /// first. Only a family name finds a face here; a game's own fonts are also
    /// found by [`Self::find_by_file_or_full_name`].
    fn find_near(&self, family: &str, weight: fontdb::Weight) -> Option<FontFace> {
        self.read(self.nearest(family, weight)?)
    }

    /// `face` with its bytes.
    fn read(&self, face: &fontdb::FaceInfo) -> Option<FontFace> {
        let name = face.families.first().map(|(name, _)| name.clone())?;
        let weight = face.weight.0;
        self.db.with_face_data(face.id, |bytes, index| FontFace {
            bytes: bytes.to_vec(),
            index,
            family: name,
            weight,
        })
    }

    /// The face a game's own font answers to beyond its family: its full name (`nameID 4`, as
    /// GDI matches a registered font), or either name followed by `.ttf`, `.otf` or `.ttc`. A
    /// `PostScript` name (`nameID 6`) finds nothing.
    fn find_by_file_or_full_name(&self, name: &str, weight: fontdb::Weight) -> Option<FontFace> {
        let stem = without_font_extension(name);
        let wanted = family_key(stem);
        if wanted.is_empty() {
            return None;
        }
        let face = self.nearest_where(weight, |face| {
            (stem != name && self.is_of_family(face, &wanted)) || self.has_full_name(face, &wanted)
        })?;
        self.read(face)
    }

    /// [`Self::find_with_weight`] as a reader that gets the font's bytes only when it runs,
    /// with the family name the face goes by: for a fallback font the engine reads at the
    /// first glyph that needs it ([`FontEngine::defer_symbol_fallback`]).
    fn find_deferred(&self, family: &str, weight: fontdb::Weight) -> Option<(FontReader, String)> {
        let face = self.nearest(family, weight)?;
        let name = face.families.first().map(|(name, _)| name.clone())?;
        Some((font_reader(&face.source, face.index), name))
    }

    /// The face [`Self::find_near`] takes, not read.
    fn nearest(&self, family: &str, weight: fontdb::Weight) -> Option<&fontdb::FaceInfo> {
        let wanted = family_key(family);
        if wanted.is_empty() {
            return None;
        }
        self.nearest_where(weight, |face| self.is_of_family(face, &wanted))
    }

    /// The face whose full name (`nameID 4`) is `name`, that exact face: GDI finds an installed
    /// font by it as well as by its family.
    fn find_by_full_name(&self, name: &str, weight: fontdb::Weight) -> Option<FontFace> {
        let wanted = family_key(name);
        if wanted.is_empty() {
            return None;
        }
        self.read(self.nearest_where(weight, |face| self.has_full_name(face, &wanted))?)
    }

    /// Whether `face` has the full name whose [`family_key`] is `wanted`.
    fn has_full_name(&self, face: &fontdb::FaceInfo, wanted: &str) -> bool {
        self.full_names
            .get(&face.id)
            .is_some_and(|names| names.iter().any(|name| family_key(name) == wanted))
    }

    /// The face closest to `weight` of those `matches` takes, upright and of normal width first.
    fn nearest_where(
        &self,
        weight: fontdb::Weight,
        matches: impl Fn(&fontdb::FaceInfo) -> bool,
    ) -> Option<&fontdb::FaceInfo> {
        self.db
            .faces()
            .filter(|face| matches(face))
            .min_by_key(|face| {
                (
                    face.style != fontdb::Style::Normal,
                    face.stretch != fontdb::Stretch::Normal,
                    face.weight.0.abs_diff(weight.0),
                    // A tie goes to the lighter face: Game.exe's unadorned Segoe UI draws
                    // Regular (400, 44 px), not Semibold (600, 45 px), at lfWeight 500.
                    face.weight.0,
                )
            })
    }
}

/// How many bytes of a font held in memory identify it in a [`FontReader`]'s key: its table
/// directory, which holds a checksum of every table, is at the start.
const FONT_KEY_PREFIX: usize = 64 << 10;

/// A reader of face `index` of the font `source`. A font file is read from disk when the reader
/// runs, so none of its bytes are held before; a font in memory is shared, not copied.
fn font_reader(source: &fontdb::Source, index: u32) -> FontReader {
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

/// The font files of the host beyond a partial [`FontLibrary`], each known by the families of
/// its faces. Only a file's table directory and `name` tables are read to list it, never its
/// glyphs; [`FontLibrary::completed_for`] adds the files of the families a lookup asks for.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub(crate) struct HostFontFiles {
    files: Vec<ProbedFile>,
}

/// A font file and the families of its faces.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct ProbedFile {
    path: PathBuf,
    /// The `nameID 1`, `nameID 4` and `nameID 16` names of every face, as [`family_key`]s: what a
    /// lookup can find the file by.
    families: Vec<String>,
    /// Whether a family name could not be read as `fontdb` reads it (a Macintosh name beyond
    /// ASCII): the file is then added for any lookup.
    unsure: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl HostFontFiles {
    /// The font files under `dirs` and their subfolders, with the extensions `fontdb` reads.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn probe(dirs: &[PathBuf]) -> Self {
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for dir in dirs {
            probe_dir(dir, &mut seen, &mut files);
        }
        Self { files }
    }

    /// Every font file of the Windows host: the folders `fontdb` reads for the installed fonts
    /// (the system's, and the user's own), probed once per process.
    #[cfg(target_os = "windows")]
    fn windows() -> &'static Self {
        static FILES: OnceLock<HostFontFiles> = OnceLock::new();
        FILES.get_or_init(|| {
            let root = std::env::var_os("SYSTEMROOT")
                .map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
            let mut dirs = vec![root.join("Fonts")];
            if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
                dirs.push(home.join("AppData\\Local\\Microsoft\\Windows\\Fonts"));
                dirs.push(home.join("AppData\\Roaming\\Microsoft\\Windows\\Fonts"));
            }
            Self::probe(&dirs)
        })
    }

    /// The number of font files listed.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }

    /// The files with a face of one of `wanted` ([`family_key`]s), and those whose families are
    /// unsure.
    fn files_of<'a>(&'a self, wanted: &'a HashSet<String>) -> impl Iterator<Item = &'a Path> {
        self.files
            .iter()
            .filter(|file| file.unsure || file.families.iter().any(|key| wanted.contains(key)))
            .map(|file| file.path.as_path())
    }
}

/// Lists the font files of `dir` and its subfolders into `files`; `seen` holds the folders
/// already walked, so that a link back to one ends the walk.
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "windows", test)))]
fn probe_dir(dir: &Path, seen: &mut HashSet<PathBuf>, files: &mut Vec<ProbedFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    if let Ok(real) = dir.canonicalize()
        && !seen.insert(real)
    {
        return;
    }
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let kind = if kind.is_symlink() {
            match std::fs::metadata(&path) {
                Ok(meta) => meta.file_type(),
                Err(_) => continue,
            }
        } else {
            kind
        };
        if kind.is_dir() {
            probe_dir(&path, seen, files);
        } else if kind.is_file()
            && let Some(file) = probe_file(&path)
        {
            files.push(file);
        }
    }
}

/// The families of the font file at `path`, read from its `name` tables alone; `None` for a
/// file `fontdb` does not read (by extension, as it does) or whose header cannot be read.
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "windows", test)))]
fn probe_file(path: &Path) -> Option<ProbedFile> {
    use std::io::{Read, Seek, SeekFrom};

    /// A `name` table is at most this long (its offsets are 16-bit); a longer span is corrupt.
    const MAX_NAME_TABLE: usize = 1 << 20;
    /// The most faces read from a collection.
    const MAX_FACES: usize = 1 << 10;

    let extension = path.extension()?.to_str()?;
    if !matches!(
        extension,
        "ttf" | "ttc" | "TTF" | "TTC" | "otf" | "otc" | "OTF" | "OTC"
    ) {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut read = |at: usize, len: usize| -> Option<Vec<u8>> {
        file.seek(SeekFrom::Start(u64::try_from(at).ok()?)).ok()?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let head = read(0, 12)?;
    let faces = if head.starts_with(b"ttcf") {
        u32_at(&head, 8)?.min(MAX_FACES)
    } else {
        1
    };
    let mut families = Vec::new();
    let mut unsure = false;
    for index in 0..faces {
        let Some(span) = u32::try_from(index)
            .ok()
            .and_then(|index| name_table_span(&mut read, index))
            .filter(|span| span.len() <= MAX_NAME_TABLE)
        else {
            continue;
        };
        let Some(table) = read(span.start, span.len()) else {
            continue;
        };
        let (names, partly) = name_strings(&table, &[1, 4, 16]);
        unsure |= partly;
        for key in names.iter().map(|name| family_key(name)) {
            if !key.is_empty() && !families.contains(&key) {
                families.push(key);
            }
        }
    }
    Some(ProbedFile {
        path: path.to_path_buf(),
        families,
        unsure,
    })
}

/// `path` as compared with the files a library holds: without case on Windows, whose file
/// names are compared so.
#[cfg(not(target_arch = "wasm32"))]
fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(target_os = "windows") {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// Every family an assignment of `names` can look up, as [`family_key`]s: each name, its family
/// without a style or an instance number, and every family of the stand-in and fallback tables.
#[cfg(not(target_arch = "wasm32"))]
fn lookup_families<N: AsRef<str>>(names: &[N]) -> HashSet<String> {
    let mut wanted = HashSet::new();
    for name in names.iter().map(|name| name.as_ref().trim()) {
        wanted.insert(family_key(name));
        if let Some((base, _)) = style_suffix(name) {
            wanted.insert(family_key(base));
        }
        if let Some((base, _)) = normalize_variant(name) {
            wanted.insert(family_key(base));
        }
    }
    let tables: [&[&str]; 10] = [
        MINCHO_STAND_INS,
        PMINCHO_STAND_INS,
        &SANS_ALIASES,
        &ARABIC_FALLBACKS,
        &UNKNOWN_FAMILY_PROBES,
        &UNNAMED_PRIMARY_FACES,
        &PRIMARY_FALLBACKS,
        &JAPANESE_FALLBACKS,
        &SYMBOL_FALLBACKS,
        &HANGUL_FALLBACKS,
    ];
    wanted.extend(
        tables
            .into_iter()
            .chain(DEFAULT_UI_TABLES)
            .flatten()
            .map(|family| family_key(family)),
    );
    wanted.remove("");
    wanted
}

/// The strings of face `index` of the font file `data` whose name ID is one of `ids`, from its
/// `name` table ([`name_strings`]).
fn face_names(data: &[u8], index: u32, ids: &[u16]) -> Vec<String> {
    let mut read = |at: usize, len: usize| data.get(at..at.checked_add(len)?).map(<[u8]>::to_vec);
    name_table_span(&mut read, index)
        .and_then(|span| data.get(span))
        .map(|table| name_strings(table, ids).0)
        .unwrap_or_default()
}

/// The big-endian `u16` of `data` at `at`.
fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
}

/// The big-endian `u32` of `data` at `at`.
fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).ok()
}

/// Where in its font file the `name` table of face `index` is. `read(at, len)` gives the `len`
/// bytes of the file at `at`; only the headers are read through it.
fn name_table_span(
    read: &mut dyn FnMut(usize, usize) -> Option<Vec<u8>>,
    index: u32,
) -> Option<Range<usize>> {
    let font = if read(0, 4)?.starts_with(b"ttcf") {
        let at = 12usize.checked_add(usize::try_from(index).ok()?.checked_mul(4)?)?;
        u32_at(&read(at, 4)?, 0)?
    } else {
        0
    };
    let tables = u16_at(&read(font.checked_add(4)?, 2)?, 0)?;
    let records = read(font.checked_add(12)?, tables.checked_mul(16)?)?;
    let record = records
        .as_chunks::<16>()
        .0
        .iter()
        .find(|record| record.starts_with(b"name"))?;
    let (start, length) = (u32_at(record, 8)?, u32_at(record, 12)?);
    Some(start..start.checked_add(length)?)
}

/// The strings of the `name` table `table` whose name ID is one of `ids`, each once: UTF-16BE of
/// the Unicode and Windows platforms, and the ASCII of the Macintosh one. A malformed table gives
/// what was read. Also whether a Macintosh string held more than ASCII, which is then dropped.
fn name_strings(table: &[u8], ids: &[u16]) -> (Vec<String>, bool) {
    let mut names: Vec<String> = Vec::new();
    let mut beyond_ascii = false;
    let _: Option<()> = (|| {
        let count = u16_at(table, 2)?;
        let strings = u16_at(table, 4)?;
        for n in 0..count {
            let record = 6 + n * 12;
            let id = u16_at(table, record + 6)?;
            if !ids.iter().any(|&wanted| usize::from(wanted) == id) {
                continue;
            }
            let (platform, encoding) = (u16_at(table, record)?, u16_at(table, record + 2)?);
            let (len, offset) = (u16_at(table, record + 8)?, u16_at(table, record + 10)?);
            let Some(raw) = table.get(strings + offset..strings + offset + len) else {
                continue;
            };
            let text = match (platform, encoding) {
                (0 | 3, _) => {
                    let units: Vec<u16> = raw
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_be_bytes(*pair))
                        .collect();
                    String::from_utf16_lossy(&units)
                }
                (1, 0) => {
                    beyond_ascii |= !raw.is_ascii();
                    raw.iter()
                        .map(|&b| char::from(b))
                        .filter(char::is_ascii)
                        .collect()
                }
                _ => continue,
            };
            if !text.is_empty() && !names.contains(&text) {
                names.push(text);
            }
        }
        Some(())
    })();
    (names, beyond_ascii)
}

/// `name` without one trailing font file extension (`.ttf`, `.otf` or `.ttc`, any case).
fn without_font_extension(name: &str) -> &str {
    name.len()
        .checked_sub(4)
        .and_then(|at| name.split_at_checked(at))
        .filter(|(_, extension)| {
            [".ttf", ".otf", ".ttc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        .map_or(name, |(stem, _)| stem)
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

/// The font files of the game's `Data` folder and its subfolders, sorted: plain `.ttf`, `.otf`
/// and `.ttc` files and their keyless wrapped forms (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`,
/// [`is_font_file_name`]). A `.wolfx` file that is not a font is never listed.
///
/// A folder is searched `FONT_SEARCH_DEPTH` levels down, from the root and
/// from each of `FONT_FOLDERS`. [`GameFiles::list`] does not tell folders
/// from files, so an entry whose name has an extension is a file and one
/// without is listed as a folder; a folder named like `v1.2` is not entered.
pub fn font_file_paths(files: &dyn GameFiles) -> Vec<String> {
    let mut found = Vec::new();
    for folder in FONT_FOLDERS {
        collect_font_files(files, folder, 0, &mut found);
    }
    found.sort();
    // A case-insensitive `list` returns one font under each folder casing.
    let mut seen = std::collections::HashSet::new();
    found.retain(|path| seen.insert(path.to_lowercase()));
    found
}

/// Adds the font files of `folder`, `depth` folders below the search's start.
fn collect_font_files(files: &dyn GameFiles, folder: &str, depth: usize, found: &mut Vec<String>) {
    for entry in files.list(folder) {
        let name = entry.rsplit('/').next().unwrap_or(&entry);
        match name.rsplit_once('.') {
            Some(_) => {
                if is_font_file_name(name) {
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

/// A library a font is looked up in.
trait FaceSource {
    fn library(&self) -> &FontLibrary;
}

impl FaceSource for FontLibrary {
    fn library(&self) -> &FontLibrary {
        self
    }
}

/// The host's library, got at the first lookup that reaches it: a lookup the game's own fonts
/// answer never does.
struct OnDemand<'a> {
    host: &'a dyn Fn() -> &'a FontLibrary,
    names: Vec<String>,
    game: &'a FontLibrary,
    found: OnceCell<Cow<'a, FontLibrary>>,
}

impl FaceSource for OnDemand<'_> {
    fn library(&self) -> &FontLibrary {
        self.found
            .get_or_init(|| (self.host)().completed_for(&self.names, self.game))
    }
}

/// The serif faces Windows draws a missing MS Mincho in (fixed pitch) and a missing MS `PMincho`
/// in (proportional), in the order tried.
const MINCHO_STAND_INS: &[&str] = &["MingLiU-ExtB", "MingLiU", "SimSun"];
const PMINCHO_STAND_INS: &[&str] = &["PMingLiU-ExtB", "PMingLiU", "SimSun"];

/// The serif stand-ins of `name`, none unless it is a Mincho of Windows.
fn serif_stand_ins(name: &str) -> &'static [&'static str] {
    match family_key(name).as_str() {
        "msmincho" => MINCHO_STAND_INS,
        "mspmincho" => PMINCHO_STAND_INS,
        _ => &[],
    }
}

/// Loads `face`, found for `name`, into `slot`; false when it does not load.
fn load_slot(engine: &mut FontEngine, slot: usize, name: &str, face: &FontFace) -> bool {
    let substitute = serif_stand_ins(name)
        .iter()
        .any(|family| family_key(family) == family_key(&face.family));
    if needs_half_width_latin(name, &face.family) {
        engine.load_half_width_face(slot, &face.bytes, face.index, substitute)
    } else if substitute {
        engine.load_substitute_face(slot, &face.bytes, face.index)
    } else {
        engine.load_font_face(slot, &face.bytes, face.index)
    }
    .is_ok()
}

/// The Japanese families of Windows whose Latin letters are all half an em wide. Games place
/// text by that width, down to drawing one letter at a time.
const HALF_WIDTH_LATIN_FAMILIES: [&str; 4] = ["msgothic", "msmincho", "bizudgothic", "bizudmincho"];

/// Whether `found` stands in for one of the [`HALF_WIDTH_LATIN_FAMILIES`] asked for as `name`,
/// so has to draw its letters that wide.
fn needs_half_width_latin(name: &str, found: &str) -> bool {
    let base = normalize_variant(name).map_or(name, |(base, _)| base);
    let is_one = |family: &str| HALF_WIDTH_LATIN_FAMILIES.contains(&family_key(family).as_str());
    is_one(base) && !is_one(found)
}

/// The Japanese faces of the Windows of the Shift-JIS era, whose font files also name them the way
/// an ANSI code page other than 932 reads their Shift-JIS name.
const LEGACY_JAPANESE_FACES: [&str; 4] = ["MS Gothic", "MS PGothic", "MS Mincho", "MS PMincho"];

/// Whether `family` is one of [`LEGACY_JAPANESE_FACES`].
fn is_legacy_japanese_face(family: &str) -> bool {
    LEGACY_JAPANESE_FACES
        .iter()
        .any(|legacy| legacy.eq_ignore_ascii_case(family))
}

/// The names a host library is completed for: `names`, and the fixed-pitch face an ANSI font call
/// falls to when `compat` has a non-ASCII name draw it ([`ANSI_FACE_FALLBACK`]).
fn completion_names<N: AsRef<str>>(names: &[N], compat: &CompatProfile) -> Vec<String> {
    let mut wanted: Vec<String> = names.iter().map(|name| name.as_ref().to_owned()).collect();
    let ansi =
        compat.ansi_face_falls_to_fixed_pitch() && wanted.iter().any(|name| !name.is_ascii());
    if ansi || (compat.missing_named_face_falls_to_fixed_pitch() && !wanted.is_empty()) {
        wanted.push(ANSI_FACE_FALLBACK.to_owned());
    }
    wanted
}

/// Whether a font asked for as `name` draws the [`ANSI_FACE_FALLBACK`]: `compat` has a non-ASCII
/// name read as no face, and `named` (the face the name finds) is not a legacy Japanese face.
fn draws_ansi_fallback(
    name: &str,
    compat: &CompatProfile,
    named: impl FnOnce() -> Option<FontFace>,
) -> bool {
    compat.ansi_face_falls_to_fixed_pitch()
        && !name.is_ascii()
        && !named().is_some_and(|face| is_legacy_japanese_face(&face.family))
}

/// Whether the font in `slot`, asked for as `name`, draws the [`ANSI_FACE_FALLBACK`] and reads
/// its text's Shift-JIS bytes as Windows-1252 ([`CompatProfile::ansi_text_reads_as_code_page`]).
/// A legacy Japanese face is created in the Shift-JIS character set and keeps reading Shift-JIS.
fn slot_reads_code_page<S: FaceSource + ?Sized>(
    slot: usize,
    name: &str,
    libraries: &[&S],
    compat: &CompatProfile,
) -> bool {
    let name = name.trim();
    let weight = slot_target_weight(slot, name, DEFAULT_UI_FONT_WEIGHT);
    compat.ansi_text_reads_as_code_page()
        && draws_ansi_fallback(name, compat, || {
            libraries
                .iter()
                .find_map(|source| source.library().find_with_weight(name, weight))
        })
}

/// The face `name` gets in `slot`, as `assign_fonts` finds it: the family in
/// the weight the slot takes, else one of the `game`'s own faces by its full or file name, else
/// any library's face of that full name, else its Windows alias, else a stand-in family (the
/// one `compat` orders first). `libraries` are searched in order.
fn find_slot_face<S: FaceSource + ?Sized>(
    slot: usize,
    name: &str,
    game: &FontLibrary,
    libraries: &[&S],
    compat: &CompatProfile,
) -> Option<FontFace> {
    find_slot_face_weighted(slot, name, game, libraries, DEFAULT_UI_FONT_WEIGHT, compat)
}

/// [`find_slot_face`] with `primary` as the weight the primary font takes
/// (system variable 125 times 100, the engine's constant being
/// [`DEFAULT_UI_FONT_WEIGHT`]); a sub-font takes the weight its name says
/// ([`slot_target_weight`]).
fn find_slot_face_weighted<S: FaceSource + ?Sized>(
    slot: usize,
    name: &str,
    game: &FontLibrary,
    libraries: &[&S],
    primary: fontdb::Weight,
    compat: &CompatProfile,
) -> Option<FontFace> {
    let name = name.trim();
    // An unnamed sub-font is none, or the data language's UI font where the runtime fills it
    // in; an unnamed primary font is a stand-in.
    if name.is_empty() && slot != 0 {
        let families = compat
            .empty_sub_font_default
            .then(|| default_ui_families(compat.font_language))?;
        return families.iter().find_map(|family| {
            libraries.iter().find_map(|source| {
                source
                    .library()
                    .find_with_weight(family, slot_target_weight(slot, family, primary))
            })
        });
    }
    let weight = slot_target_weight(slot, name, primary);
    let find = |family: &str, weight: fontdb::Weight| {
        libraries
            .iter()
            .find_map(|source| source.library().find_with_weight(family, weight))
    };
    // A pre-v2.20 build on an English host asks GDI for a face by its Shift-JIS bytes, which that
    // host's code page reads as no face: the mapper draws the fixed-pitch face instead. The
    // legacy Japanese faces are the exception: their font files carry the name as that code page
    // reads it, so GDI still finds them.
    let ansi_fallback = draws_ansi_fallback(name, compat, || find(name, weight))
        .then(|| find(ANSI_FACE_FALLBACK, weight))
        .flatten();
    ansi_fallback
        .or_else(|| find(name, weight))
        .or_else(|| game.find_by_file_or_full_name(name, weight))
        .or_else(|| {
            libraries
                .iter()
                .find_map(|source| source.library().find_by_full_name(name, weight))
        })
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
            serif_stand_ins(name)
                .iter()
                .find_map(|family| find(family, weight))
        })
        .or_else(|| {
            // A family name GDI does not know is mapped to a stand-in. Only a named slot: what an
            // unnamed primary font draws in is not confirmed.
            (!name.is_empty())
                .then(|| unknown_family_stand_in(weight, compat, &find))
                .flatten()
        })
        .or_else(|| {
            // A primary font the game does not name: the runtime asks for MS UI Gothic, then
            // Meiryo UI. A Japanese-language interface asks for MS Gothic instead, which the
            // engine does not tell apart.
            name.is_empty()
                .then(|| {
                    UNNAMED_PRIMARY_FACES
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

/// The UI fonts the runtime tries, in order, for each data language: Japanese, Korean,
/// Traditional Chinese, Simplified Chinese, and Western with Tahoma or with Segoe UI first.
const DEFAULT_UI_TABLES: [&[&str]; 6] = [
    &["Yu Gothic UI", "Meiryo", "MS Gothic"],
    &["Malgun Gothic", "Batang", "Gulim"],
    &["Microsoft JhengHei", "PMingLiu"],
    &[
        "Microsoft YaHei",
        "SimHei",
        "KaiTi",
        "SimSun",
        "SimSun-ExtB",
    ],
    &[
        "Tahoma",
        "Segoe UI",
        "Times New Roman",
        "MS Serif",
        "System",
        "Arial",
    ],
    &["Segoe UI", "Times New Roman", "MS Serif", "System", "Arial"],
];

/// The families the runtime tries, in order, as the UI font of data language `language`
/// (`Game.dat` settings byte 17 modulo 100), which it gives every sub-font the game leaves
/// unnamed. A language it has no table for fills nothing.
fn default_ui_families(language: u8) -> &'static [&'static str] {
    match language {
        0 | 1 => DEFAULT_UI_TABLES[0],
        2 => DEFAULT_UI_TABLES[1],
        3 => DEFAULT_UI_TABLES[2],
        4 => DEFAULT_UI_TABLES[3],
        5 => DEFAULT_UI_TABLES[4],
        6 | 7 => DEFAULT_UI_TABLES[5],
        _ => &[],
    }
}

/// The stand-in for a family name the host does not know. Below Ver 3.34 the runtime asks for a
/// fixed-pitch font, so GDI's mapper gives `MS Gothic` on a Japanese host; from Ver 3.34 the
/// Japanese-locale UI probe (`Yu Gothic UI`) comes first.
fn unknown_family_stand_in(
    weight: fontdb::Weight,
    compat: &CompatProfile,
    find: &impl Fn(&str, fontdb::Weight) -> Option<FontFace>,
) -> Option<FontFace> {
    if compat.missing_named_face_falls_to_fixed_pitch()
        && let Some(face) = find(ANSI_FACE_FALLBACK, weight)
    {
        return Some(face);
    }
    let mut probes = UNKNOWN_FAMILY_PROBES;
    if !compat.unknown_font_takes_ui_face {
        probes.reverse();
    }
    probes.iter().find_map(|family| find(family, weight))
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
    compat: &CompatProfile,
) -> Option<FontFace> {
    let system =
        system.map(|system| system.completed_for(&completion_names(&[name], compat), game));
    let libraries: Vec<&FontLibrary> = std::iter::once(game).chain(system.as_deref()).collect();
    find_slot_face_weighted(0, name, game, &libraries, weight, compat)
}

/// Loads into `engine` the fonts `names` ask for, as Game.exe finds them:
/// the game's own fonts before the host's. The primary font falls back to a
/// stand-in family when its own is nowhere, and a fallback font is added for
/// the Japanese text the loaded fonts lack. Slots whose family is nowhere
/// are left as they were. Returns what was loaded, and the symbol and Hangul fallbacks
/// registered to be read at the first glyph that needs them (a font that then turns out
/// unreadable leaves its place empty). `compat` is the game data's profile: it decides what a
/// name found nowhere takes.
pub fn assign_fonts(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    system: Option<&FontLibrary>,
    compat: &CompatProfile,
) -> Vec<FontAssignment> {
    let stand_in = segoe_ui_stand_in();
    match system {
        Some(system) => assign_with(engine, names, game, Some(&move || system), compat, stand_in),
        None => assign_with(engine, names, game, None, compat, stand_in),
    }
}

/// Loads the face named `name`, from the game's fonts or else the host's, as the default UI
/// font; a name neither has leaves the engine's own pick.
pub(crate) fn assign_default_ui_font(
    engine: &mut FontEngine,
    name: &str,
    game: &FontLibrary,
    host: Option<HostFonts>,
    compat: &CompatProfile,
) {
    let found = find_slot_face(1, name, game, &[game], compat)
        .or_else(|| find_slot_face(1, name, game, &[host?()], compat));
    if let Some(face) = found {
        // A face that does not load leaves the engine's pick.
        let _ = engine.load_default_ui_font_face(&face.bytes, face.index);
    }
    cover_default_ui(engine, name, game, host, compat);
}

/// [`assign_fonts`] with the host's fonts got only if a lookup misses the game's own.
pub(crate) fn assign_fonts_on_demand(
    engine: &mut FontEngine,
    names: &[String; FONT_SLOTS],
    game: &FontLibrary,
    host: Option<HostFonts>,
    compat: &CompatProfile,
) -> Vec<FontAssignment> {
    match host {
        Some(host) => assign_with(
            engine,
            names,
            game,
            Some(&move || host()),
            compat,
            segoe_ui_stand_in(),
        ),
        None => assign_with(engine, names, game, None, compat, segoe_ui_stand_in()),
    }
}

fn assign_with<'a>(
    engine: &mut FontEngine,
    names: &'a [String; FONT_SLOTS],
    game: &'a FontLibrary,
    host: Option<&'a dyn Fn() -> &'a FontLibrary>,
    compat: &CompatProfile,
    stand_in: Option<&[u8]>,
) -> Vec<FontAssignment> {
    let host = host.map(|host| OnDemand {
        host,
        names: completion_names(names, compat),
        game,
        found: OnceCell::new(),
    });
    let libraries: Vec<&dyn FaceSource> = std::iter::once(game as &dyn FaceSource)
        .chain(host.as_ref().map(|host| host as &dyn FaceSource))
        .collect();
    let find_weighted = |family: &str, weight: fontdb::Weight| {
        libraries
            .iter()
            .find_map(|source| source.library().find_with_weight(family, weight))
    };
    // The first family of `table` any library has, as a reader of its bytes.
    let find_deferred = |table: &[&str]| {
        table.iter().find_map(|family| {
            libraries.iter().find_map(|source| {
                source
                    .library()
                    .find_deferred(family, fontdb::Weight::NORMAL)
            })
        })
    };
    let mut assigned = Vec::new();
    for (slot, name) in names.iter().enumerate() {
        let found = find_slot_face(slot, name, game, &libraries, compat);
        let mut family = None;
        if let Some(face) = found
            && load_slot(engine, slot, name, &face)
        {
            engine.set_slot_reads_code_page(
                slot,
                face.family.eq_ignore_ascii_case(ANSI_FACE_FALLBACK)
                    && slot_reads_code_page(slot, name, &libraries, compat),
            );
            family = Some(face.family);
        }
        // The face found above stays beneath the stand-in, for what the stand-in lacks.
        if let Some(bytes) = stand_in
            && cover_slot(engine, bytes, slot, name, game, &libraries, compat)
        {
            family = Some(SEGOE_UI_STAND_IN_FAMILY.to_owned());
        }
        if let Some(family) = family {
            assigned.push(FontAssignment {
                slot: Some(slot),
                family,
            });
        }
    }
    // DxLib's default font, which the key input box draws in, is the runtime's own pick whatever
    // the game names for its primary font.
    if let Some(face) = UNNAMED_PRIMARY_FACES
        .iter()
        .find_map(|family| find_weighted(family, fontdb::Weight::NORMAL))
    {
        // A missing default font leaves the box on the primary one.
        let _ = engine.load_default_ui_font_face(&face.bytes, face.index);
    }
    // Coverage is asked of the fonts in memory only: a symbol or Hangul fallback registered by
    // an earlier assignment and not read yet stays unread (and is registered again below).
    if !engine.covers_held('あ')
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
    // The symbol and Hangul fallbacks are several megabytes most games never draw from: the
    // engine reads them at the first glyph no font before them has.
    if !(engine.covers_held('✔') && engine.covers_held('✨'))
        && let Some((reader, family)) = find_deferred(&SYMBOL_FALLBACKS)
    {
        engine.defer_symbol_fallback(reader);
        assigned.push(FontAssignment { slot: None, family });
    }
    if !engine.covers_held('한')
        && let Some((reader, family)) = find_deferred(&HANGUL_FALLBACKS)
    {
        engine.defer_hangul_fallback(reader);
        assigned.push(FontAssignment { slot: None, family });
    }
    assigned
}

/// Indexes the host's installed fonts on a background thread, so that the first text asking for a
/// family the game does not ship (a fallback glyph, a sub-font slot) does not wait for the index
/// in the middle of play. Meant to be called once the first frame is on screen; the indexes are
/// the ones [`FontLibrary::system`] and the fallback lookups share, built once per process.
///
/// Returns whether this call started the thread: `false` when an earlier call already did, or
/// when the system refused a new thread (the indexes are then built on first use, as without this
/// call).
#[cfg(not(target_arch = "wasm32"))]
pub fn prewarm_system_fonts() -> bool {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    start_once(&STARTED, "font-prewarm", FontLibrary::warm_system_indexes)
}

/// Runs `work` on a new thread named `name` unless `started` says an earlier call did; whether
/// this call started it. A thread the system refuses leaves `started` clear for a later try.
#[cfg(not(target_arch = "wasm32"))]
fn start_once(
    started: &std::sync::atomic::AtomicBool,
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> bool {
    use std::sync::atomic::Ordering;
    if started.swap(true, Ordering::AcqRel) {
        return false;
    }
    match std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
    {
        Ok(_) => true,
        Err(error) => {
            log::debug!("{name} thread not started ({error}); fonts are indexed on first use");
            started.store(false, Ordering::Release);
            false
        }
    }
}

#[cfg(test)]
mod tests;
