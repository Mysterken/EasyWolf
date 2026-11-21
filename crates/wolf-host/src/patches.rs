//! Overlay patches: files a player lays over a game's `Data` folder without touching the game.
//!
//! A patch is a folder of loose files kept at `<root>/<game slug>/<patch id>/`, where `<root>` is
//! the `Patches` folder of the library, and holds the patch's files named as they are inside the
//! game's `Data` folder (`MapData/Town.mps`). Beside the folders of a game, `patches.txt` lists
//! them: the order they are laid in, the top one first, and whether each is on ([`PatchList`]).
//! When a game starts, [`PatchStore::with_patches`] lays the patches that are on over the game's
//! files ([`LayeredFiles`]); a patch that is off, or gone, leaves the game's files as they are.
//!
//! [`PatchStore::import`] makes a patch out of what the player picked, a folder or a `.zip`
//! archive read through a [`GameSource`]: only the files that belong in a `Data` folder are copied
//! ([`patch_plan`]), into a hidden folder that becomes the patch in one rename, so a failed or
//! cancelled import leaves neither a folder nor an entry in the list.
//!
//! The type knows no platform: it is paths and `std::fs`, and the front end picks the root.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::files::{DirFiles, GameFiles, LayeredFiles};
use crate::import::{
    GameSource, ImportError, ImportOptions, MAX_ENTRIES, Progress, copy_into, failed, size_text,
};
use crate::settings::{is_plain_file_name, write_atomically};
use crate::sideload::{RootKind, find_data_root, normalize_path, slugify};

/// The name of the file listing a game's patches, in the game's folder of the store.
pub const STATE_FILE: &str = "patches.txt";

/// The key of a patch's line in [`STATE_FILE`].
const PATCH_KEY: &str = "patch";

/// The name a patch with no name of its own is given.
const UNNAMED: &str = "Patch";

/// The folders a `Data` folder holds in every game, by their names in the files the engine reads.
/// A patch that carries the contents of a `Data` folder directly, with no `Data` folder around
/// them, is recognised by one of these.
const DATA_FOLDERS: [&str; 8] = [
    "BasicData",
    "MapData",
    "BGM",
    "SE",
    "CharaChip",
    "MapChip",
    "Picture",
    "SystemFile",
];

/// A patch of a game: its folder name, the name the player sees, and whether it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchEntry {
    /// The folder of the patch below the game's folder in the store: one plain file name.
    pub id: String,
    /// What the player sees; one line.
    pub name: String,
    /// Whether the patch is applied.
    pub enabled: bool,
}

/// The patches of one game, in the order they are laid: the first is the top one and wins where
/// two patches carry the same file.
///
/// The text form is one line per patch, `patch=<on|off>`, a tab, the id, a tab and the name. Like
/// the settings file it is forgiving in both directions: a line that makes no sense is skipped,
/// a missing or corrupt file is no patches, and a line this version does not know is kept and
/// written back as it was.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatchList {
    /// The patches, in the order they apply.
    pub entries: Vec<PatchEntry>,
    /// The `key=value` lines of keys this version does not know, in file order.
    unknown: Vec<String>,
}

impl PatchList {
    /// The list in `text`. A patch line with an id that is no plain file name, or one an earlier
    /// line has (names compare ignoring case, as a Windows disk does), is skipped.
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        let mut seen: HashSet<String> = HashSet::new();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || key.starts_with('#') {
                continue;
            }
            if key != PATCH_KEY {
                list.unknown.push(format!("{key}={value}"));
                continue;
            }
            let mut parts = value.splitn(3, '\t');
            let (Some(state), Some(id)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !is_plain_file_name(id) || !seen.insert(id.to_lowercase()) {
                continue;
            }
            list.entries.push(PatchEntry {
                id: id.to_owned(),
                name: clean_name(parts.next().unwrap_or_default(), id),
                enabled: matches!(state.trim(), "on" | "1" | "true"),
            });
        }
        list
    }

    /// The list as the text of the file.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for entry in &self.entries {
            let state = if entry.enabled { "on" } else { "off" };
            text.push_str(&format!(
                "{PATCH_KEY}={state}\t{}\t{}\n",
                entry.id,
                clean_name(&entry.name, &entry.id)
            ));
        }
        for line in &self.unknown {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    /// The list in the file at `path`; no patches when it is missing, unreadable or corrupt.
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            // A byte that is no UTF-8 cannot stop the app: it is replaced and the line, if it
            // still reads, is kept.
            Ok(bytes) => Self::parse(&String::from_utf8_lossy(&bytes)),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("cannot read {}: {error}; no patches", path.display());
                }
                Self::default()
            }
        }
    }

    /// Writes the list to `path` in one step, as the settings are ([`crate::Settings::save`]).
    ///
    /// # Errors
    ///
    /// The folder cannot be made or written to.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomically(path, self.to_text().as_bytes())
    }
}

/// `name` on one line, with no control character, trimmed; `fallback` when nothing is left.
fn clean_name(name: &str, fallback: &str) -> String {
    let one_line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = one_line.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The name a patch is shown by when the player picked `picked` (a folder name or a file name):
/// without a `.zip`, `.7z` or `.rar` extension, on one line; `UNNAMED` when nothing is left.
pub fn display_name_for(picked: &str) -> String {
    let stem = strip_archive_extension(picked);
    clean_name(stem, UNNAMED)
}

/// `name` without a `.zip`, `.7z` or `.rar` extension (any case); as it is when nothing would
/// be left of it.
pub fn strip_archive_extension(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(stem, extension)| {
            !stem.is_empty()
                && ["zip", "7z", "rar"]
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
        })
        .map_or(name, |(stem, _)| stem)
}

/// Why something picked does not become a patch. `Display` is for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    /// No file for a game's `Data` folder is among the files. `archives` counts the `.wolf` files
    /// that were found and cannot be used.
    NotAPatch {
        /// The `.wolf` files found.
        archives: usize,
    },
    /// A file name points outside the patch (`../x`, `/x`, `C:/x`).
    UnsafeName(String),
    /// The source lists more than [`MAX_ENTRIES`] files.
    TooManyFiles,
    /// The device has too little room for the copy.
    NoSpace {
        /// Bytes the copy needs.
        needed: u64,
        /// Bytes the device has free.
        free: u64,
    },
    /// The player cancelled.
    Cancelled,
    /// The source or the storage failed.
    Failed(String),
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPatch { archives: 0 } => f.write_str(
                "This does not look like a patch: it holds no file for the game's Data folder. \
                 Pick a folder or a .zip with a Data folder in it.",
            ),
            Self::NotAPatch { .. } => f.write_str(
                "This does not look like a patch: it holds no loose file for the game's Data \
                 folder, and a .wolf archive cannot be used as a patch.",
            ),
            Self::UnsafeName(name) => write!(
                f,
                "The patch was refused: \"{name}\" points outside the patch. Nothing was added."
            ),
            Self::TooManyFiles => write!(
                f,
                "That holds more than {MAX_ENTRIES} files. Pick the patch's own folder."
            ),
            Self::NoSpace { needed, free } => write!(
                f,
                "Not enough free space: the patch needs {} and {} is free.",
                size_text(*needed),
                size_text(*free)
            ),
            Self::Cancelled => f.write_str("Cancelled."),
            Self::Failed(why) => write!(f, "The patch could not be added: {why}"),
        }
    }
}

impl std::error::Error for PatchError {}

impl From<ImportError> for PatchError {
    fn from(error: ImportError) -> Self {
        match error {
            ImportError::Cancelled => Self::Cancelled,
            ImportError::NoSpace { needed, free } => Self::NoSpace { needed, free },
            ImportError::TooManyFiles => Self::TooManyFiles,
            other => Self::Failed(other.to_string()),
        }
    }
}

/// What of a pick becomes a patch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatchPlan {
    /// The files to copy: the index into the listing and the destination, relative to the patch
    /// folder (the path inside the game's `Data` folder).
    pub copies: Vec<(usize, String)>,
    /// How many files lie outside the `Data` folder (a `Game.exe`, a font, a readme) and are
    /// left out.
    pub ignored_outside: usize,
    /// How many `.wolf` archives are left out: a patch is loose files only.
    pub ignored_archives: usize,
    /// How many files are left out because another file of the patch has the same name but for
    /// its case; the first in sorted order is kept.
    pub ignored_duplicates: usize,
}

/// Whether `path` (a name from a container's listing) leaves the folder it is copied into or
/// names another place: absolute, with a `..` component, a drive or stream (`:`) or a NUL.
pub(crate) fn escapes(path: &str) -> bool {
    let path = path.replace('\\', "/");
    path.starts_with('/')
        || path
            .split('/')
            .any(|part| part == ".." || part.contains([':', '\0']))
}

/// Where the `Data` folder is among `paths` (normalized names).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PatchRoot {
    /// The folder: empty, or `/`-terminated.
    prefix: String,
    /// The folder is not named `Data`: it holds the contents of one, and only what lies in a
    /// folder of it is a game file (a loose `readme.txt` beside them is not).
    contents_only: bool,
}

/// The folder of `paths` that is the game's `Data` folder. `None` when no file is recognisably
/// one of a `Data` folder.
///
/// 1. A patch holding `BasicData/Game.dat` is placed as a dropped game is ([`find_data_root`]).
/// 2. Otherwise the shallowest folder named `Data` (ignoring case) that is not itself inside a
///    folder of a `Data` folder (a `Picture/Data/` is a game's own folder, not the root).
/// 3. Otherwise the shallowest folder holding one of the folders every `Data` folder has
///    ([`DATA_FOLDERS`]): the patch carries the contents of a `Data` folder directly.
fn patch_root(paths: &[&str]) -> Option<PatchRoot> {
    let found = find_data_root(paths.iter().copied());
    if found.kind == RootKind::Loose {
        return Some(PatchRoot {
            prefix: found.prefix,
            contents_only: false,
        });
    }
    let known = |part: &str| {
        DATA_FOLDERS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(part))
    };
    let mut named: Option<(usize, String)> = None;
    let mut holding: Option<(usize, String)> = None;
    let better = |best: &Option<(usize, String)>, depth: usize, prefix: &str| {
        best.as_ref()
            .is_none_or(|(d, p)| (depth, prefix.to_lowercase()) < (*d, p.to_lowercase()))
    };
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        let folders = &parts[..parts.len() - 1];
        for (at, part) in folders.iter().enumerate() {
            let inside_data_folder = folders[..at].iter().any(|outer| known(outer));
            if part.eq_ignore_ascii_case("Data") && !inside_data_folder {
                let prefix = format!("{}/", parts[..=at].join("/"));
                if better(&named, at + 1, &prefix) {
                    named = Some((at + 1, prefix));
                }
            }
            if known(part) {
                let prefix = if at == 0 {
                    String::new()
                } else {
                    format!("{}/", parts[..at].join("/"))
                };
                if better(&holding, at, &prefix) {
                    holding = Some((at, prefix));
                }
            }
        }
    }
    match (named, holding) {
        (Some((_, prefix)), _) => Some(PatchRoot {
            prefix,
            contents_only: false,
        }),
        (None, Some((_, prefix))) => Some(PatchRoot {
            prefix,
            contents_only: true,
        }),
        (None, None) => None,
    }
}

/// What of the listing `paths` of a picked folder or archive becomes a patch ([`PatchPlan`]).
///
/// Names are normalized as a game's are ([`normalize_path`]: folders, macOS shadow files and the
/// like are skipped). The `Data` folder is found as `patch_root` says; the files below it are
/// copied, named relative to it, `.wolf` archives excepted, and everything else is counted as
/// ignored. A folder that two files spell with different case is one folder, in the spelling of
/// the first.
///
/// # Errors
///
/// A name points outside the patch ([`PatchError::UnsafeName`]), or no file of a `Data` folder is
/// among them ([`PatchError::NotAPatch`]).
pub fn patch_plan(paths: &[String]) -> Result<PatchPlan, PatchError> {
    if let Some(path) = paths.iter().find(|path| escapes(path)) {
        return Err(PatchError::UnsafeName(path.clone()));
    }
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let root = patch_root(
        &normalized
            .iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    let mut plan = PatchPlan::default();
    let mut inside: Vec<(usize, String)> = Vec::new();
    for (index, path) in normalized.iter().enumerate() {
        let Some(path) = path.as_deref() else {
            continue;
        };
        let relative = root.as_ref().and_then(|root| {
            let head = path.get(..root.prefix.len())?;
            let rest = path.get(root.prefix.len()..)?;
            (head.eq_ignore_ascii_case(&root.prefix)
                && !rest.is_empty()
                && (!root.contents_only || rest.contains('/')))
            .then_some(rest)
        });
        match relative {
            None => plan.ignored_outside += 1,
            Some(relative) if crate::files::is_archive_name(relative) => {
                plan.ignored_archives += 1;
            }
            Some(relative) => inside.push((index, relative.to_owned())),
        }
    }
    // A fixed order makes the choice among names that differ by case the same every time.
    inside.sort_by(|a, b| (a.1.to_lowercase(), &a.1).cmp(&(b.1.to_lowercase(), &b.1)));
    let mut folders: HashMap<String, String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    for (index, relative) in inside {
        let parts: Vec<&str> = relative.split('/').collect();
        let mut spelled = String::new();
        for (at, part) in parts.iter().enumerate() {
            if !spelled.is_empty() {
                spelled.push('/');
            }
            if at + 1 == parts.len() {
                spelled.push_str(part);
                break;
            }
            let key = format!("{}/{}", spelled.to_lowercase(), part.to_lowercase());
            let folder = folders.entry(key).or_insert_with(|| (*part).to_owned());
            spelled.push_str(folder);
        }
        if taken.insert(spelled.to_lowercase()) {
            plan.copies.push((index, spelled));
        } else {
            plan.ignored_duplicates += 1;
        }
    }
    if plan.copies.is_empty() {
        return Err(PatchError::NotAPatch {
            archives: plan.ignored_archives,
        });
    }
    Ok(plan)
}

/// A patch that was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedPatch {
    /// The patch's list entry.
    pub entry: PatchEntry,
    /// How many files it holds.
    pub files: usize,
    /// Files skipped because they lie outside the game's `Data` folder.
    pub ignored_outside: usize,
    /// `.wolf` archives skipped.
    pub ignored_archives: usize,
    /// Files skipped because the patch already holds a file of that name.
    pub ignored_duplicates: usize,
}

impl ImportedPatch {
    /// What the player is told: the patch added, and what of the pick was left out.
    pub fn summary(&self) -> String {
        let mut text = format!(
            "Added patch {} ({} file{}).",
            self.entry.name,
            self.files,
            if self.files == 1 { "" } else { "s" }
        );
        let mut notes = Vec::new();
        if self.ignored_outside > 0 {
            notes.push(format!(
                "{} file{} outside the Data folder",
                self.ignored_outside,
                if self.ignored_outside == 1 { "" } else { "s" }
            ));
        }
        if self.ignored_archives > 0 {
            notes.push(format!(
                "{} .wolf archive{} (a patch is loose files only)",
                self.ignored_archives,
                if self.ignored_archives == 1 { "" } else { "s" }
            ));
        }
        if self.ignored_duplicates > 0 {
            notes.push(format!(
                "{} file{} named like another one",
                self.ignored_duplicates,
                if self.ignored_duplicates == 1 {
                    ""
                } else {
                    "s"
                }
            ));
        }
        if !notes.is_empty() {
            text.push_str(&format!(" Ignored {}.", notes.join(", ")));
        }
        text
    }
}

/// The patches of every game, kept below one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchStore {
    root: PathBuf,
}

impl PatchStore {
    /// The store in the folder `root` (`<library root>/Patches`), which need not exist yet.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the folder every game's patches live below.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of game `slug`, holding its patches and its list; `None` when `slug` is no
    /// plain folder name.
    pub fn game_dir(&self, slug: &str) -> Option<PathBuf> {
        is_plain_file_name(slug).then(|| self.root.join(slug))
    }

    /// The folder of patch `id` of game `slug`.
    pub fn layer_dir(&self, slug: &str, id: &str) -> Option<PathBuf> {
        is_plain_file_name(id).then(|| self.game_dir(slug).map(|dir| dir.join(id)))?
    }

    fn state_file(&self, slug: &str) -> Option<PathBuf> {
        self.game_dir(slug).map(|dir| dir.join(STATE_FILE))
    }

    /// The patches of game `slug`, top first. Those whose folder is gone are left out; a missing
    /// or corrupt list is no patches.
    pub fn list(&self, slug: &str) -> Vec<PatchEntry> {
        let Some(file) = self.state_file(slug) else {
            return Vec::new();
        };
        let mut list = PatchList::load(&file);
        list.entries.retain(|entry| {
            self.layer_dir(slug, &entry.id)
                .is_some_and(|dir| dir.is_dir())
        });
        list.entries
    }

    /// How many patches of game `slug` are on.
    pub fn enabled_count(&self, slug: &str) -> usize {
        self.list(slug).iter().filter(|entry| entry.enabled).count()
    }

    /// The folders of the patches of game `slug` that are on, top first.
    pub fn enabled_layers(&self, slug: &str) -> Vec<PathBuf> {
        self.list(slug)
            .into_iter()
            .filter(|entry| entry.enabled)
            .filter_map(|entry| self.layer_dir(slug, &entry.id))
            .collect()
    }

    /// `base`, the files of game `slug`, with its patches that are on laid over them, the top
    /// one first. With none on it is `base` itself, so that a game with its patches off reads
    /// as it always did.
    pub fn with_patches(&self, slug: &str, base: Arc<dyn GameFiles>) -> Arc<dyn GameFiles> {
        let mut layers: Vec<Arc<dyn GameFiles>> = self
            .enabled_layers(slug)
            .iter()
            .map(|dir| Arc::new(DirFiles::new(dir)) as Arc<dyn GameFiles>)
            .collect();
        if layers.is_empty() {
            return base;
        }
        layers.push(base);
        Arc::new(LayeredFiles::new(layers))
    }

    /// Reads game `slug`'s list, changes it with `change`, and writes it back.
    fn update<T>(
        &self,
        slug: &str,
        change: impl FnOnce(&mut Vec<PatchEntry>) -> io::Result<T>,
    ) -> io::Result<T> {
        let file = self
            .state_file(slug)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no such game"))?;
        let mut list = PatchList::load(&file);
        let all = std::mem::take(&mut list.entries);
        list.entries = all
            .into_iter()
            .filter(|entry| {
                self.layer_dir(slug, &entry.id)
                    .is_some_and(|dir| dir.is_dir())
            })
            .collect();
        let result = change(&mut list.entries)?;
        list.save(&file)?;
        Ok(result)
    }

    /// Turns patch `id` of game `slug` on or off.
    ///
    /// # Errors
    ///
    /// There is no such patch, or the list cannot be written.
    pub fn set_enabled(&self, slug: &str, id: &str, enabled: bool) -> io::Result<()> {
        self.update(slug, |entries| {
            entries
                .iter_mut()
                .find(|entry| entry.id == id)
                .ok_or_else(no_such_patch)?
                .enabled = enabled;
            Ok(())
        })
    }

    /// Moves patch `id` of game `slug` one place up (towards the top, where it wins more) or one
    /// down. At the end of the list it stays.
    ///
    /// # Errors
    ///
    /// There is no such patch, or the list cannot be written.
    pub fn move_patch(&self, slug: &str, id: &str, up: bool) -> io::Result<()> {
        self.update(slug, |entries| {
            let at = entries
                .iter()
                .position(|entry| entry.id == id)
                .ok_or_else(no_such_patch)?;
            let to = if up { at.checked_sub(1) } else { Some(at + 1) };
            if let Some(to) = to.filter(|to| *to < entries.len()) {
                entries.swap(at, to);
            }
            Ok(())
        })
    }

    /// Deletes patch `id` of game `slug`, its files and its place in the list. The list is
    /// written first, so that a folder that cannot be deleted is not a patch any more.
    ///
    /// # Errors
    ///
    /// There is no such patch, or the list cannot be written, or the folder cannot be deleted.
    pub fn remove(&self, slug: &str, id: &str) -> io::Result<()> {
        let dir = self.layer_dir(slug, id).ok_or_else(no_such_patch)?;
        self.update(slug, |entries| {
            let at = entries
                .iter()
                .position(|entry| entry.id == id)
                .ok_or_else(no_such_patch)?;
            entries.remove(at);
            Ok(())
        })?;
        match std::fs::remove_dir_all(dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Turns every patch of game `slug` off, in one write: "Reset to original". The patches stay.
    /// Returns how many were on.
    ///
    /// # Errors
    ///
    /// The list cannot be written.
    pub fn reset(&self, slug: &str) -> io::Result<usize> {
        self.update(slug, |entries| {
            let was_on = entries.iter().filter(|entry| entry.enabled).count();
            for entry in entries.iter_mut() {
                entry.enabled = false;
            }
            Ok(was_on)
        })
    }

    /// Deletes everything kept for game `slug`: its patches and its list. A game that has none is
    /// not an error.
    ///
    /// # Errors
    ///
    /// The folder cannot be deleted.
    pub fn remove_game(&self, slug: &str) -> io::Result<()> {
        let Some(dir) = self.game_dir(slug) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Makes a patch of game `slug` out of the files in `source`, shown as `name`, and puts it on
    /// top of the list, turned on. The id and the name get a number when they are taken.
    ///
    /// The files are copied into a hidden folder of the game's, which is renamed into place and
    /// listed only once everything is in; on any error or a cancel nothing is left.
    ///
    /// # Errors
    ///
    /// See [`PatchError`].
    pub fn import(
        &self,
        source: &dyn GameSource,
        slug: &str,
        name: &str,
        options: &ImportOptions,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<ImportedPatch, PatchError> {
        let game_dir = self
            .game_dir(slug)
            .ok_or_else(|| PatchError::Failed(format!("\"{slug}\" is no game name")))?;
        let entries = source.list().map_err(PatchError::Failed)?;
        if entries.len() > MAX_ENTRIES {
            return Err(PatchError::TooManyFiles);
        }
        let paths: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
        let plan = patch_plan(&paths)?;
        let total = Progress {
            files_total: plan.copies.len(),
            bytes_total: plan
                .copies
                .iter()
                .map(|(index, _)| entries[*index].size)
                .sum(),
            ..Progress::default()
        };
        std::fs::create_dir_all(&game_dir).map_err(|e| PatchError::from(failed(e)))?;
        // The folders made for this import go again when it fails: only empty ones, so the
        // patches already there stay.
        let tidy = |error: PatchError| {
            let _ = std::fs::remove_dir(&game_dir);
            let _ = std::fs::remove_dir(&self.root);
            error
        };
        if let Some(free) = (options.free_bytes)(&game_dir)
            && free < total.bytes_total
        {
            return Err(tidy(PatchError::NoSpace {
                needed: total.bytes_total,
                free,
            }));
        }

        let state_file = game_dir.join(STATE_FILE);
        let mut list = PatchList::load(&state_file);
        let (id, name) = unique_names(&list, &game_dir, name);
        let (staging, target) = (
            game_dir.join(format!(".importing-{id}")),
            game_dir.join(&id),
        );
        // A copy a crash left behind.
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| tidy(PatchError::from(failed(e))))?;
        let entry = PatchEntry {
            id,
            name,
            enabled: true,
        };
        let outcome = copy_into(
            source,
            &staging,
            &plan.copies,
            &entries,
            total,
            options,
            progress,
        )
        .map_err(PatchError::from)
        .and_then(|()| std::fs::rename(&staging, &target).map_err(|e| PatchError::from(failed(e))))
        .and_then(|()| {
            list.entries.insert(0, entry.clone());
            list.save(&state_file).map_err(|error| {
                let _ = std::fs::remove_dir_all(&target);
                PatchError::Failed(format!("the list of patches cannot be written: {error}"))
            })
        });
        if outcome.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        outcome.map_err(tidy).map(|()| ImportedPatch {
            files: plan.copies.len(),
            ignored_outside: plan.ignored_outside,
            ignored_archives: plan.ignored_archives,
            ignored_duplicates: plan.ignored_duplicates,
            entry,
        })
    }
}

fn no_such_patch() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no such patch")
}

/// The id and the display name for a patch called `name`, new to `list`: the id is the name as a
/// folder name (`Fan Translation` is `fan-translation`), and both get `-2`, `(2)`, ... while the
/// id is one of the list's or a folder of `game_dir` already.
fn unique_names(list: &PatchList, game_dir: &Path, name: &str) -> (String, String) {
    let name = clean_name(name, UNNAMED);
    let stem = Some(slugify(&name))
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| "patch".to_owned());
    let taken = |id: &str| {
        list.entries
            .iter()
            .any(|entry| entry.id.eq_ignore_ascii_case(id))
            || game_dir.join(id).exists()
    };
    (1..)
        .map(|n| {
            if n == 1 {
                (stem.clone(), name.clone())
            } else {
                (format!("{stem}-{n}"), format!("{name} ({n})"))
            }
        })
        .find(|(id, _)| !taken(id))
        .unwrap_or((stem, name))
}

#[cfg(test)]
mod tests;
