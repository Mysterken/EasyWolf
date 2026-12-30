//! The system's Japanese font, for the Japanese letters the interface face lacks: which file and
//! which face of a collection, per system.

use std::path::{Path, PathBuf};

use wolf_render::FontFace;

use super::mapped;

/// A letter every Japanese face has; a face without it is passed over.
const PROBE: char = 'あ';

/// More faces than any collection of the lists below holds.
const MOST_FACES: u32 = 32;

/// A font file looked for in the system's font folders, and the faces of it wanted.
pub(super) struct Candidate {
    /// The file, below one of the system's font folders.
    file: &'static str,
    /// What the full name of the wanted face starts with, best first; empty takes any face with
    /// Japanese letters. A CJK collection holds one face per language, with other shapes for
    /// the shared characters.
    faces: &'static [&'static str],
}

const fn candidate(file: &'static str, faces: &'static [&'static str]) -> Candidate {
    Candidate { file, faces }
}

/// Where one system keeps its fonts and which of them are Japanese, best first.
pub(super) struct System {
    folders: &'static [&'static str],
    candidates: &'static [Candidate],
}

const CJK_JP: &[&str] = &["Noto Sans CJK JP"];

// The full faces come before the interface ones ("Yu Gothic UI"), whose kana are narrower than
// the menus' own.
pub(super) const WINDOWS: System = System {
    folders: &["C:\\Windows\\Fonts"],
    candidates: &[
        candidate("YuGothM.ttc", &["Yu Gothic Medium", "Yu Gothic"]),
        candidate("meiryo.ttc", &["Meiryo"]),
        candidate("msgothic.ttc", &["MS Gothic", "MS UI Gothic"]),
    ],
};

pub(super) const ANDROID: System = System {
    folders: &["/system/fonts", "/product/fonts"],
    candidates: &[
        candidate("NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("NotoSansCJKjp-Regular.otf", CJK_JP),
        candidate("NotoSansJP-Regular.otf", &["Noto Sans JP"]),
        candidate("MTLmr3m.ttf", &[]),
        candidate("DroidSansJapanese.ttf", &[]),
    ],
};

pub(super) const MACOS: System = System {
    folders: &["/System/Library/Fonts"],
    candidates: &[candidate(
        "ヒラギノ角ゴシック W3.ttc",
        &["Hiragino Sans W3", "Hiragino"],
    )],
};

/// Linux, with the places the large distributions keep Noto's CJK collection, and the C: drive a
/// WSL or MSYS host mounts.
pub(super) const LINUX: System = System {
    folders: &[
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/mnt/c/Windows/Fonts",
        "/c/Windows/Fonts",
    ],
    candidates: &[
        candidate("opentype/noto/NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("noto-cjk/NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("google-noto-cjk/NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("noto/NotoSansCJK-Regular.ttc", CJK_JP),
        candidate("truetype/noto/NotoSansJP-Regular.ttf", &["Noto Sans JP"]),
        candidate("opentype/ipafont-gothic/ipagp.ttf", &[]),
        candidate("truetype/vlgothic/VL-PGothic-Regular.ttf", &[]),
        candidate("truetype/fonts-japanese-gothic.ttf", &[]),
        candidate("YuGothM.ttc", &["Yu Gothic Medium", "Yu Gothic"]),
        candidate("meiryo.ttc", &["Meiryo"]),
        candidate("msgothic.ttc", &["MS Gothic", "MS UI Gothic"]),
    ],
};

/// The system this build runs on.
pub(super) const fn this_system() -> System {
    if cfg!(windows) {
        WINDOWS
    } else if cfg!(target_os = "android") {
        ANDROID
    } else if cfg!(target_os = "macos") {
        MACOS
    } else {
        LINUX
    }
}

/// The Japanese face of this system, mapped; `None` when it has none.
pub(super) fn system_face() -> Option<FontFace> {
    let system = this_system();
    let folders: Vec<PathBuf> = system.folders.iter().map(PathBuf::from).collect();
    let face = choose(&folders, system.candidates);
    match &face {
        Some(face) => log::info!("Japanese letters drawn with {}", face.name().unwrap_or("?")),
        None => log::info!("no Japanese system font"),
    }
    face
}

/// The wanted face of the first of `candidates` found in `folders`.
fn choose(folders: &[PathBuf], candidates: &[Candidate]) -> Option<FontFace> {
    candidates.iter().find_map(|candidate| {
        folders
            .iter()
            .find_map(|folder| face_of(&folder.join(candidate.file), candidate.faces))
    })
}

/// The face of the file at `path` that `wanted` names, read through a mapping: a system font is
/// tens of megabytes, of which a title draws a few letters.
fn face_of(path: &Path, wanted: &[&str]) -> Option<FontFace> {
    let data = mapped::map(path)?;
    let faces: Vec<FontFace> = (0..MOST_FACES)
        .map_while(|index| FontFace::from_data(data.clone(), index).ok())
        .filter(|face| face.has_glyph(PROBE))
        .collect();
    if wanted.is_empty() {
        return faces.into_iter().next();
    }
    let at = wanted.iter().find_map(|start| {
        faces
            .iter()
            .position(|face| face.name().is_some_and(|name| name.starts_with(start)))
    })?;
    faces.into_iter().nth(at)
}

#[cfg(test)]
mod tests;
