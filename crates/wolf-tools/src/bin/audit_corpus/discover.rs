//! Finding the games under a folder and telling their formats apart.

use crate::MAX_DEPTH;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// How a game's data is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub(crate) enum Format {
    /// Loose files in `Data/`.
    DataFolder,
    /// `Data.wolf` and the other archives beside it.
    Archive,
    /// `Data/` holding `BasicData.wolf` and the other archives of a split game.
    SplitArchive,
    /// `Data/` holding only per-file protected `.data` containers: it needs the unlock path and
    /// is not run.
    Locked,
}

impl Format {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::DataFolder => "Data folder",
            Self::Archive => "Archive",
            Self::SplitArchive => "Split archives",
            Self::Locked => "Protected data",
        }
    }

    /// The name of the layout in the results files.
    pub(crate) fn layout(self) -> &'static str {
        match self {
            Self::DataFolder => "data-folder",
            Self::Archive => "archive",
            Self::SplitArchive => "split-archive",
            Self::Locked => "locked-data",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Game {
    /// The folder's path below the folder searched, `/`-separated: tells two games of the same
    /// name apart.
    pub(crate) id: String,
    /// The game's folder name.
    pub(crate) name: String,
    pub(crate) folder: PathBuf,
    /// What the tools are given as `--data-dir`.
    pub(crate) data_dir: PathBuf,
    pub(crate) format: Format,
    /// A Pro game: its data is laid out as `format` says and is audited the same way; the flag is
    /// for the report.
    pub(crate) pro: bool,
}

pub(crate) fn has_entry(dir: &Path, wanted: impl Fn(&str) -> bool) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| wanted(&entry.file_name().to_string_lossy().to_lowercase()))
}

/// The entry of `dir` named `lower` in any letter case.
pub(crate) fn entry_named(dir: &Path, lower: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().to_lowercase() == lower)
        .map(|entry| entry.path())
}

/// Whether the (lower-case) file name `entry` is a per-file protected `.wolfx` file that does not
/// wrap a font.
pub(crate) fn is_wrapped_non_font(entry: &str) -> bool {
    entry.ends_with(".wolfx") && !wolf_parsers::protection::is_wolfx_font_name(entry)
}

/// `folder` as a game, if it is one.
pub(crate) fn classify(folder: &Path) -> Option<Game> {
    let name = folder.file_name()?.to_string_lossy().into_owned();
    let data = entry_named(folder, "data").unwrap_or_else(|| folder.join("Data"));
    let loose = entry_named(&data, "basicdata").is_some_and(|path| path.is_dir());
    let archive = has_entry(folder, |entry| {
        entry == "data.wolf" || entry == "basicdata.wolf"
    }) || has_entry(&data, |entry| entry == "basicdata.wolf");
    let pro = has_entry(folder, |entry| {
        // A wrapped font (`.ttf.wolfx`, `.otf.wolfx`, `.ttc.wolfx`) is no mark of the Pro
        // protection: a keyless wrapped font is decoded only in memory for text and never
        // written out, while any other wrapped file stays refused.
        entry == "gamepro.exe" || is_wrapped_non_font(entry)
    });
    let (data_dir, format) = if loose {
        (data, Format::DataFolder)
    } else if has_entry(&data, |entry| entry == "basicdata.wolf") {
        (data, Format::SplitArchive)
    } else if archive {
        (folder.to_path_buf(), Format::Archive)
    } else if has_entry(&data, |entry| {
        entry == "basicdata.data" || entry == "game.data"
    }) {
        (data, Format::Locked)
    } else {
        return None;
    };
    Some(Game {
        id: name.clone(),
        name,
        folder: folder.to_path_buf(),
        data_dir,
        format,
        pro,
    })
}

/// The games at or below `folder`: it is one when it holds a game, else its sub-folders are
/// looked at in name order. The search stops at a game and at `MAX_DEPTH`.
pub(crate) fn walk(folder: &Path, root: &Path, depth: usize, games: &mut Vec<Game>) {
    if let Some(mut game) = classify(folder) {
        let relative = folder
            .strip_prefix(root)
            .unwrap_or(folder)
            .to_string_lossy()
            .replace('\\', "/");
        if !relative.is_empty() {
            game.id = relative;
        }
        games.push(game);
        return;
    }
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(children) = std::fs::read_dir(folder) else {
        return;
    };
    let mut children: Vec<PathBuf> = children
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    children.sort();
    for child in children {
        walk(&child, root, depth + 1, games);
    }
}

/// The games under `dirs`, at any depth: a folder is one if it holds a game, else its children are
/// searched. Sorted by id, a folder met twice once.
pub(crate) fn discover(dirs: &[PathBuf], filter: Option<&str>) -> Vec<Game> {
    let mut seen = BTreeSet::new();
    let mut games = Vec::new();
    for dir in dirs {
        let mut found = Vec::new();
        walk(dir, dir, 0, &mut found);
        for game in found {
            let key = std::fs::canonicalize(&game.folder).unwrap_or_else(|_| game.folder.clone());
            if seen.insert(key) {
                games.push(game);
            }
        }
    }
    if let Some(filter) = filter {
        let filter = filter.to_lowercase();
        games.retain(|game| {
            game.name.to_lowercase().contains(&filter)
                || game
                    .folder
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
        });
    }
    games.sort_by_key(|game| game.id.to_lowercase());
    // The same id under two searched folders stays two games; their files must not clash.
    let mut used = BTreeSet::new();
    for game in &mut games {
        let base = game.id.clone();
        let mut n = 1;
        while !used.insert(game.id.to_lowercase()) {
            n += 1;
            game.id = format!("{base}~{n}");
        }
    }
    games
}

// ---------------------------------------------------------------------------
// The stages' results
// ---------------------------------------------------------------------------
