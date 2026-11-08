// crates/wolf-host/src/patches.rs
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
use std::rc::Rc;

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
/// without a `.zip`, `.7z` or `.rar` extension, on one line; [`UNNAMED`] when nothing is left.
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
    NotAPatch { archives: usize },
    /// A file name points outside the patch (`../x`, `/x`, `C:/x`).
    UnsafeName(String),
    /// The source lists more than [`MAX_ENTRIES`] files.
    TooManyFiles,
    /// The device has too little room for the copy.
    NoSpace { needed: u64, free: u64 },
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
/// like are skipped). The `Data` folder is found as [`patch_root`] says; the files below it are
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
    pub entry: PatchEntry,
    /// How many files it holds.
    pub files: usize,
    pub ignored_outside: usize,
    pub ignored_archives: usize,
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
    pub fn with_patches(&self, slug: &str, base: Rc<dyn GameFiles>) -> Rc<dyn GameFiles> {
        let mut layers: Vec<Rc<dyn GameFiles>> = self
            .enabled_layers(slug)
            .iter()
            .map(|dir| Rc::new(DirFiles::new(dir)) as Rc<dyn GameFiles>)
            .collect();
        if layers.is_empty() {
            return base;
        }
        layers.push(base);
        Rc::new(LayeredFiles::new(layers))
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
mod tests {
    use super::*;
    use crate::import::test_support::MemorySource;
    use crate::sideload::test_support::{ZipFile, zip_files};
    use crate::zip_source::ZipSource;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    /// A fresh empty folder under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-host-patches-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn store(&self) -> PatchStore {
            PatchStore::new(self.0.join("Patches"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ROOMY: &(dyn Fn(&Path) -> Option<u64> + Sync) = &|_| Some(u64::MAX);

    fn import(
        store: &PatchStore,
        files: &[(&str, &[u8])],
        name: &str,
    ) -> Result<ImportedPatch, PatchError> {
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 3,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        store.import(&MemorySource::new(files), "game", name, &options, &|_| {})
    }

    fn files_below(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path(), &format!("{name}/"), out);
                } else {
                    out.push(name);
                }
            }
        }
        let mut out = Vec::new();
        if dir.exists() {
            walk(dir, "", &mut out);
        }
        out.sort();
        out
    }

    fn plan(paths: &[&str]) -> Result<PatchPlan, PatchError> {
        let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
        patch_plan(&paths)
    }

    fn destinations(plan: &PatchPlan) -> Vec<&str> {
        let mut names: Vec<&str> = plan.copies.iter().map(|(_, to)| to.as_str()).collect();
        names.sort_unstable();
        names
    }

    // ----- the list -----

    #[test]
    fn a_list_survives_a_round_trip_through_the_text_and_the_disk() {
        let list = PatchList {
            entries: vec![
                PatchEntry {
                    id: "english".into(),
                    name: "English (v1.2) 日本語".into(),
                    enabled: true,
                },
                PatchEntry {
                    id: "fix-2".into(),
                    name: "Fix".into(),
                    enabled: false,
                },
            ],
            unknown: Vec::new(),
        };
        assert_eq!(
            list.to_text(),
            "patch=on\tenglish\tEnglish (v1.2) 日本語\npatch=off\tfix-2\tFix\n"
        );
        assert_eq!(PatchList::parse(&list.to_text()), list);
        let temp = TempDir::new();
        let file = temp.0.join("game/patches.txt");
        list.save(&file).unwrap();
        assert_eq!(PatchList::load(&file), list);
        let names: Vec<String> = std::fs::read_dir(temp.0.join("game"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["patches.txt"], "no temporary file is left");
    }

    #[test]
    fn a_missing_or_corrupt_list_is_no_patches() {
        let temp = TempDir::new();
        let file = temp.0.join("patches.txt");
        assert_eq!(PatchList::load(&file), PatchList::default());
        for corrupt in [
            &b""[..],
            b"\x00\xff\xfe garbage",
            b"patch=",
            b"patch=on",
            b"patch=on\t",
            b"patch=on\t..\tx",
            b"patch=on\ta/b\tx",
            b"patch=on\t.hidden\tx",
            b"no equals sign\n\n=\n#=x",
        ] {
            std::fs::write(&file, corrupt).unwrap();
            assert_eq!(PatchList::load(&file).entries, vec![], "{corrupt:?}");
        }
    }

    #[test]
    fn a_good_line_among_bad_ones_is_kept_and_unknown_keys_are_written_back() {
        let text = "future=a=b\r\npatch=on\tok\tFine\r\nbad line\r\npatch=maybe\tsecond\tTwo\r\n\
                    patch=on\tOK\tduplicate by case\r\npatch=on\tthird\t\r\n";
        let list = PatchList::parse(text);
        let summary: Vec<(&str, &str, bool)> = list
            .entries
            .iter()
            .map(|e| (e.id.as_str(), e.name.as_str(), e.enabled))
            .collect();
        assert_eq!(
            summary,
            [
                ("ok", "Fine", true),
                ("second", "Two", false),
                ("third", "third", true)
            ]
        );
        assert!(list.to_text().ends_with("future=a=b\n"));
    }

    #[test]
    fn a_name_with_a_tab_or_a_line_break_stays_one_line() {
        let list = PatchList {
            entries: vec![PatchEntry {
                id: "x".into(),
                name: "a\tb\nc".into(),
                enabled: true,
            }],
            unknown: Vec::new(),
        };
        let back = PatchList::parse(&list.to_text());
        assert_eq!(back.entries[0].name, "a b c");
        assert_eq!(back.entries.len(), 1);
    }

    #[test]
    fn the_name_shown_for_a_pick_drops_the_archive_extension() {
        assert_eq!(display_name_for("English Patch.ZIP"), "English Patch");
        assert_eq!(display_name_for("English Patch.7z"), "English Patch");
        assert_eq!(display_name_for("English Patch.RaR"), "English Patch");
        assert_eq!(display_name_for("v1.2.7z"), "v1.2");
        assert_eq!(display_name_for(".7z"), ".7z");
        assert_eq!(display_name_for(".rar"), ".rar");
        assert_eq!(display_name_for("English Patch"), "English Patch");
        assert_eq!(display_name_for("日本語.zip"), "日本語");
        assert_eq!(display_name_for(".zip"), ".zip");
        assert_eq!(display_name_for(""), "Patch");
    }

    // ----- what of a pick is a patch -----

    #[test]
    fn data_nested_in_a_folder_is_found_at_any_depth() {
        let found = plan(&[
            "MyPatch/Data/MapData/Town.mps",
            "MyPatch/Data/BasicData/CommonEvent.dat",
            "MyPatch/Data/Pictures/Title.png",
            "MyPatch/readme.txt",
        ])
        .unwrap();
        assert_eq!(
            destinations(&found),
            [
                "BasicData/CommonEvent.dat",
                "MapData/Town.mps",
                "Pictures/Title.png"
            ]
        );
        assert_eq!(found.ignored_outside, 1);
        let deep = plan(&["a/b/c/data/MapData/Town.mps"]).unwrap();
        assert_eq!(destinations(&deep), ["MapData/Town.mps"]);
    }

    #[test]
    fn the_contents_of_a_data_folder_at_the_top_are_a_patch() {
        let found = plan(&["MapData/Town.mps", "BasicData/CommonEvent.dat", "SE/a.ogg"]).unwrap();
        assert_eq!(
            destinations(&found),
            ["BasicData/CommonEvent.dat", "MapData/Town.mps", "SE/a.ogg"]
        );
        assert_eq!(found.ignored_outside, 0);
        // One wrapper folder around them.
        let wrapped = plan(&["Fix/MapData/Town.mps", "Fix/readme.txt"]).unwrap();
        assert_eq!(destinations(&wrapped), ["MapData/Town.mps"]);
        // A game's own folder named Data inside one of the standard folders is not the root.
        let inside = plan(&["Picture/Data/x.png", "MapData/Town.mps"]).unwrap();
        assert_eq!(
            destinations(&inside),
            ["MapData/Town.mps", "Picture/Data/x.png"]
        );
    }

    #[test]
    fn a_patch_with_a_full_game_data_folder_is_placed_as_a_dropped_game_is() {
        let found = plan(&[
            "Game/Data/BasicData/Game.dat",
            "Game/Data/MapData/a.mps",
            "Game/Game.exe",
        ])
        .unwrap();
        assert_eq!(
            destinations(&found),
            ["BasicData/Game.dat", "MapData/a.mps"]
        );
    }

    #[test]
    fn files_outside_data_and_archives_are_ignored_and_counted() {
        let found = plan(&[
            "Data/MapData/Town.mps",
            "Data/SE.wolf",
            "Data/Extra/Pack.WOLF",
            "Game.exe",
            "Font.ttf",
            "readme.txt",
            "__MACOSX/Data/MapData/._Town.mps",
        ])
        .unwrap();
        assert_eq!(destinations(&found), ["MapData/Town.mps"]);
        assert_eq!(found.ignored_outside, 3);
        assert_eq!(found.ignored_archives, 2);
    }

    #[test]
    fn a_pick_with_no_data_file_is_not_a_patch() {
        for paths in [
            &["readme.txt", "Game.exe"][..],
            &[],
            &["Data/"],
            &["Whatever/x.png"],
            &["Data.wolf"],
        ] {
            assert!(
                matches!(plan(paths), Err(PatchError::NotAPatch { .. })),
                "{paths:?}"
            );
        }
        assert_eq!(
            plan(&["Data/SE.wolf", "Data/BGM.wolf"]),
            Err(PatchError::NotAPatch { archives: 2 })
        );
        assert!(
            PatchError::NotAPatch { archives: 0 }
                .to_string()
                .starts_with("This does not look like a patch")
        );
    }

    #[test]
    fn names_that_leave_the_patch_refuse_it_whole() {
        for evil in [
            "../evil.txt",
            "Data/../../evil.txt",
            "Data\\..\\evil.txt",
            "/etc/passwd",
            "C:/Windows/x",
            "Data/MapData/a:stream",
        ] {
            assert_eq!(
                plan(&["Data/MapData/Town.mps", evil]),
                Err(PatchError::UnsafeName(evil.to_owned())),
                "{evil}"
            );
        }
    }

    #[test]
    fn folders_and_names_that_differ_by_case_become_one() {
        let found = plan(&[
            "Data/mapdata/town.mps",
            "Data/MapData/Town.mps",
            "Data/MAPDATA/Cave.mps",
        ])
        .unwrap();
        // The first in sorted order gives the spelling: the folder `MAPDATA`, and of the two
        // Towns the one that sorts first.
        assert_eq!(
            destinations(&found),
            ["MAPDATA/Cave.mps", "MAPDATA/Town.mps"]
        );
        assert_eq!(found.ignored_duplicates, 1);
    }

    // ----- import -----

    #[test]
    fn an_import_writes_the_layer_and_lists_it_on_top_turned_on() {
        let temp = TempDir::new();
        let store = temp.store();
        let first = import(
            &store,
            &[
                ("Fan/Data/MapData/Town.mps", b"town"),
                ("Fan/Data/BasicData/CommonEvent.dat", b"common"),
                ("Fan/Game.exe", b"MZ"),
            ],
            "Fan Translation",
        )
        .unwrap();
        assert_eq!(first.entry.id, "fan-translation");
        assert_eq!(first.entry.name, "Fan Translation");
        assert!(first.entry.enabled);
        assert_eq!((first.files, first.ignored_outside), (2, 1));
        let layer = store.layer_dir("game", "fan-translation").unwrap();
        assert_eq!(
            files_below(&layer),
            ["BasicData/CommonEvent.dat", "MapData/Town.mps"]
        );
        assert_eq!(
            files_below(&store.game_dir("game").unwrap()),
            [
                "fan-translation/BasicData/CommonEvent.dat",
                "fan-translation/MapData/Town.mps",
                "patches.txt"
            ],
            "no staging folder is left"
        );

        let second = import(&store, &[("MapData/Cave.mps", b"cave")], "Second").unwrap();
        assert_eq!(second.entry.id, "second");
        let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["second", "fan-translation"], "the newest is on top");
        assert!(
            first
                .summary()
                .contains("Added patch Fan Translation (2 files).")
        );
        assert!(first.summary().contains("1 file outside the Data folder"));
    }

    #[test]
    fn a_taken_name_gets_a_number_in_the_id_and_the_name() {
        let temp = TempDir::new();
        let store = temp.store();
        let files: &[(&str, &[u8])] = &[("MapData/a.mps", b"a")];
        let a = import(&store, files, "English").unwrap();
        let b = import(&store, files, "English").unwrap();
        let c = import(&store, files, "english").unwrap();
        assert_eq!(
            (a.entry.id.as_str(), a.entry.name.as_str()),
            ("english", "English")
        );
        assert_eq!(
            (b.entry.id.as_str(), b.entry.name.as_str()),
            ("english-2", "English (2)")
        );
        assert_eq!(c.entry.id, "english-3");
        // A name with no Latin letter still gets a folder name.
        let d = import(&store, files, "日本語").unwrap();
        assert_eq!(
            (d.entry.id.as_str(), d.entry.name.as_str()),
            ("patch", "日本語")
        );
        // A folder left in the store by hand is not overwritten either.
        std::fs::create_dir_all(store.layer_dir("game", "stray").unwrap()).unwrap();
        assert_eq!(import(&store, files, "Stray").unwrap().entry.id, "stray-2");
    }

    #[test]
    fn a_pick_with_no_data_file_writes_nothing() {
        let temp = TempDir::new();
        let store = temp.store();
        let error = import(
            &store,
            &[("readme.txt", b"hi"), ("Game.exe", b"MZ")],
            "Nothing",
        )
        .unwrap_err();
        assert!(matches!(error, PatchError::NotAPatch { .. }));
        assert!(!store.root().exists(), "not even the store folder");
        // A zip-slip name is refused before anything is written, too.
        let error = import(
            &store,
            &[("Data/MapData/a.mps", b"a"), ("../evil", b"x")],
            "Evil",
        )
        .unwrap_err();
        assert_eq!(error, PatchError::UnsafeName("../evil".into()));
        assert!(!store.root().exists());
        assert!(!temp.0.join("evil").exists());
    }

    #[test]
    fn a_failed_copy_leaves_no_folder_and_no_entry() {
        let temp = TempDir::new();
        let store = temp.store();
        import(&store, &[("MapData/keep.mps", b"k")], "Keep").unwrap();
        let before = files_below(store.root());
        let mut source = MemorySource::new(&[
            ("MapData/a.mps", b"a"),
            ("MapData/b.mps", b"b"),
            ("SE/c.ogg", b"c"),
        ]);
        source.fail_on = Some("MapData/b.mps".into());
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 2,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = store
            .import(&source, "game", "Broken", &options, &|_| {})
            .unwrap_err();
        assert!(
            matches!(&error, PatchError::Failed(why) if why.contains("b.mps")),
            "{error}"
        );
        assert_eq!(files_below(store.root()), before);
        assert_eq!(store.list("game").len(), 1);
    }

    #[test]
    fn a_cancelled_import_leaves_no_folder_and_no_entry() {
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut source = MemorySource::new(&[("MapData/a.mps", b"a"), ("MapData/b.mps", b"b")]);
        let flag = cancel.clone();
        source.on_open = Some(Box::new(move |_| flag.store(true, Ordering::Relaxed)));
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = store
            .import(&source, "game", "Cancelled", &options, &|_| {})
            .unwrap_err();
        assert_eq!(error, PatchError::Cancelled);
        assert_eq!(files_below(store.root()), Vec::<String>::new());
        assert!(
            !store.root().exists(),
            "no folder is left, not even an empty one"
        );
        assert!(store.list("game").is_empty());
    }

    #[test]
    fn too_little_room_is_refused_before_a_file_is_written() {
        let temp = TempDir::new();
        let store = temp.store();
        let source = MemorySource::new(&[("MapData/a.mps", b"twelve bytes")]);
        let cancel = AtomicBool::new(false);
        let low: &(dyn Fn(&Path) -> Option<u64> + Sync) = &|_| Some(3);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: low,
        };
        let error = store
            .import(&source, "game", "Big", &options, &|_| {})
            .unwrap_err();
        assert_eq!(
            error,
            PatchError::NoSpace {
                needed: 12,
                free: 3
            }
        );
        assert!(
            !store.root().exists(),
            "no folder is left, not even an empty one"
        );
    }

    #[test]
    fn a_zip_with_shift_jis_names_imports_with_the_game_importers_rules() {
        // `Data/MapData/マップ.mps` and `Data/画像/a.png`, in Shift-JIS without the UTF-8 flag.
        let (map, _, _) = encoding_rs::SHIFT_JIS.encode("Data/MapData/マップ.mps");
        let (picture, _, _) = encoding_rs::SHIFT_JIS.encode("Data/画像/a.png");
        let archive = zip_files(&[
            ZipFile::new(&map, b"sjis map", true),
            ZipFile::new(&picture, b"sjis picture", false),
            ZipFile::new("Data/Pic/utf8.png".as_bytes(), b"utf8", true),
            ZipFile::new(b"Game.exe", b"MZ", true),
        ]);
        let len = archive.len() as u64;
        let source = ZipSource::new(Arc::new(archive), len).unwrap();
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 2,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let done = store
            .import(&source, "game", "Sjis", &options, &|_| {})
            .unwrap();
        assert_eq!(done.files, 3);
        let layer = store.layer_dir("game", "sjis").unwrap();
        assert_eq!(
            files_below(&layer),
            ["MapData/マップ.mps", "Pic/utf8.png", "画像/a.png"]
        );
        assert_eq!(
            std::fs::read(layer.join("MapData/マップ.mps")).unwrap(),
            b"sjis map"
        );
    }

    #[test]
    fn a_patch_opens_its_files_in_the_order_of_the_source_not_of_their_names() {
        // A solid archive is read forward: a file listed late and named early must not send the
        // import back to the start of the stream.
        let source = MemorySource::new(&[
            ("Data/Z/listed-first.bin", b"1"),
            ("Data/M/listed-second.bin", b"2"),
            ("Data/A/listed-third.bin", b"3"),
        ]);
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        store
            .import(&source, "game", "Order", &options, &|_| {})
            .unwrap();
        assert_eq!(
            source.opened(),
            [
                "Data/Z/listed-first.bin",
                "Data/M/listed-second.bin",
                "Data/A/listed-third.bin"
            ]
        );
    }

    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn a_7z_or_rar_patch_imports_with_the_game_importers_rules() {
        use crate::archive_fixtures::{rar, sevenz};
        use crate::rar_source::RarSource;
        use crate::sevenz_source::SevenZSource;
        let files = [
            ("Patch/Data/MapData/Town.mps", b"town".to_vec()),
            (
                "Patch/Data/Pictures/deep/Title.png",
                crate::archive_fixtures::patterned(5, 20_000),
            ),
            ("Patch/Data/Pictures/deep/Back.png", b"back".to_vec()),
            ("Patch/Data/BGM.wolf", b"archive".to_vec()),
            ("Patch/readme.txt", b"hi".to_vec()),
        ];
        let v5 = rars::ArchiveVersion::Rar50;
        let sources: Vec<(&str, Box<dyn GameSource>)> = vec![
            ("7z solid", Box::new(sevenz_source(sevenz(&files, true)))),
            ("7z", Box::new(sevenz_source(sevenz(&files, false)))),
            ("rar5 solid", Box::new(rar_source(rar(&files, v5, true)))),
            ("rar5", Box::new(rar_source(rar(&files, v5, false)))),
        ];
        fn sevenz_source(bytes: Vec<u8>) -> SevenZSource<Vec<u8>> {
            let len = bytes.len() as u64;
            SevenZSource::new(Arc::new(bytes), len).unwrap()
        }
        fn rar_source(bytes: Vec<u8>) -> RarSource<Vec<u8>> {
            let len = bytes.len() as u64;
            RarSource::new(Arc::new(bytes), len).unwrap()
        }
        for (kind, source) in sources {
            let temp = TempDir::new();
            let store = temp.store();
            let cancel = AtomicBool::new(false);
            let options = ImportOptions {
                workers: 1,
                cancel: &cancel,
                free_bytes: ROOMY,
            };
            let done = store
                .import(source.as_ref(), "game", "Archive", &options, &|_| {})
                .unwrap_or_else(|error| panic!("{kind}: {error}"));
            assert_eq!(done.files, 3, "{kind}");
            assert_eq!(done.ignored_archives, 1, "{kind}");
            let layer = store.layer_dir("game", "archive").unwrap();
            assert_eq!(
                files_below(&layer),
                [
                    "MapData/Town.mps",
                    "Pictures/deep/Back.png",
                    "Pictures/deep/Title.png"
                ],
                "{kind}"
            );
            assert_eq!(
                std::fs::read(layer.join("Pictures/deep/Title.png")).unwrap(),
                crate::archive_fixtures::patterned(5, 20_000),
                "{kind}"
            );
        }
    }

    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn a_zip_slip_7z_is_refused_and_writes_nothing() {
        use crate::archive_fixtures::sevenz;
        use crate::sevenz_source::SevenZSource;
        let archive = sevenz(
            &[
                ("Data/MapData/Town.mps", b"town".to_vec()),
                ("Data/../../evil.txt", b"evil".to_vec()),
            ],
            true,
        );
        let len = archive.len() as u64;
        let source = SevenZSource::new(Arc::new(archive), len).unwrap();
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = store
            .import(&source, "game", "Slip", &options, &|_| {})
            .unwrap_err();
        assert!(matches!(error, PatchError::UnsafeName(_)), "{error}");
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_zip_slip_zip_is_refused_and_writes_nothing() {
        let archive = zip_files(&[
            ZipFile::new(b"Data/MapData/Town.mps", b"town", true),
            ZipFile::new(b"Data/../../evil.txt", b"evil", true),
        ]);
        let len = archive.len() as u64;
        let source = ZipSource::new(Arc::new(archive), len).unwrap();
        let temp = TempDir::new();
        let store = temp.store();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 2,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = store
            .import(&source, "game", "Slip", &options, &|_| {})
            .unwrap_err();
        assert!(matches!(error, PatchError::UnsafeName(_)), "{error}");
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    // ----- the store -----

    /// Three patches of game `game`, `top` first, all on.
    fn three(store: &PatchStore) {
        for name in ["Low", "Mid", "Top"] {
            import(
                store,
                &[
                    ("MapData/Town.mps", name.as_bytes()),
                    (&format!("MapData/{name}.mps"), b"own"),
                ],
                name,
            )
            .unwrap();
        }
    }

    fn base() -> Rc<dyn GameFiles> {
        let mut base = crate::files::MemoryFiles::new();
        base.insert("MapData/Town.mps", b"base".to_vec());
        base.insert("MapData/Base.mps", b"base only".to_vec());
        Rc::new(base)
    }

    fn snapshot(files: &dyn GameFiles) -> Vec<(String, Option<Vec<u8>>)> {
        let mut paths = files.list("MapData");
        paths.push("MapData/Missing.mps".into());
        paths
            .into_iter()
            .map(|path| {
                let bytes = files.read(&path);
                (path, bytes)
            })
            .collect()
    }

    #[test]
    fn patches_that_are_on_read_before_the_base_in_the_players_order() {
        let temp = TempDir::new();
        let store = temp.store();
        three(&store);
        let files = store.with_patches("game", base());
        assert_eq!(files.read("MapData/Town.mps"), Some(b"Top".to_vec()));
        assert_eq!(files.read("MapData/Low.mps"), Some(b"own".to_vec()));
        assert_eq!(files.read("MapData/Base.mps"), Some(b"base only".to_vec()));
        store.move_patch("game", "top", false).unwrap();
        store.move_patch("game", "top", false).unwrap();
        let files = store.with_patches("game", base());
        assert_eq!(
            files.read("MapData/Town.mps"),
            Some(b"Mid".to_vec()),
            "Mid is on top now; reordering flipped the winner"
        );
        store.set_enabled("game", "mid", false).unwrap();
        let files = store.with_patches("game", base());
        assert_eq!(files.read("MapData/Town.mps"), Some(b"Low".to_vec()));
    }

    #[test]
    fn a_patch_whose_files_differ_by_case_replaces_the_base_without_a_duplicate() {
        let temp = TempDir::new();
        let store = temp.store();
        import(&store, &[("Data/mapdata/TOWN.MPS", b"patched")], "Windows").unwrap();
        let files = store.with_patches("game", base());
        assert_eq!(files.read("MapData/Town.mps"), Some(b"patched".to_vec()));
        assert_eq!(
            files.list("MapData"),
            ["MapData/Base.mps", "MapData/TOWN.MPS"]
        );
    }

    #[test]
    fn off_removed_and_reset_read_byte_for_byte_as_the_base() {
        let temp = TempDir::new();
        let store = temp.store();
        let plain = base();
        let original = snapshot(plain.as_ref());
        three(&store);
        assert_ne!(
            snapshot(store.with_patches("game", base()).as_ref()),
            original
        );

        // Off, one by one.
        for id in ["top", "mid", "low"] {
            store.set_enabled("game", id, false).unwrap();
        }
        assert_eq!(
            snapshot(store.with_patches("game", base()).as_ref()),
            original
        );
        assert_eq!(store.enabled_count("game"), 0);
        assert_eq!(store.list("game").len(), 3, "kept");

        // On again, then all off in one action.
        for id in ["top", "mid", "low"] {
            store.set_enabled("game", id, true).unwrap();
        }
        assert_eq!(store.enabled_count("game"), 3);
        assert_eq!(store.reset("game").unwrap(), 3);
        assert_eq!(
            snapshot(store.with_patches("game", base()).as_ref()),
            original
        );
        assert_eq!(store.list("game").len(), 3, "kept, can be turned on again");

        // Removed.
        for id in ["top", "mid", "low"] {
            store.set_enabled("game", id, true).unwrap();
            store.remove("game", id).unwrap();
        }
        assert_eq!(
            snapshot(store.with_patches("game", base()).as_ref()),
            original
        );
        assert!(store.list("game").is_empty());
        assert_eq!(
            files_below(&store.game_dir("game").unwrap()),
            ["patches.txt"]
        );
    }

    #[test]
    fn a_game_with_no_patch_on_gets_its_own_files_back() {
        let temp = TempDir::new();
        let store = temp.store();
        let plain = base();
        let same = store.with_patches("game", plain.clone());
        assert!(Rc::ptr_eq(&plain, &same));
    }

    #[test]
    fn a_missing_folder_is_not_a_patch_and_a_bad_id_changes_nothing() {
        let temp = TempDir::new();
        let store = temp.store();
        three(&store);
        std::fs::remove_dir_all(store.layer_dir("game", "mid").unwrap()).unwrap();
        let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["top", "low"]);
        assert_eq!(store.enabled_layers("game").len(), 2);
        assert!(store.set_enabled("game", "mid", false).is_err());
        assert!(store.set_enabled("game", "../x", false).is_err());
        assert!(store.remove("game", "..").is_err());
        assert!(store.move_patch("game", "nope", true).is_err());
        assert!(store.list("../game").is_empty());
        assert!(store.set_enabled("a/b", "top", false).is_err());
        // The ends of the list stay where they are.
        store.move_patch("game", "top", true).unwrap();
        store.move_patch("game", "low", false).unwrap();
        let ids: Vec<String> = store.list("game").into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["top", "low"]);
    }

    #[test]
    fn removing_a_game_removes_its_patches_and_only_its_own() {
        let temp = TempDir::new();
        let store = temp.store();
        three(&store);
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        store
            .import(
                &MemorySource::new(&[("MapData/a.mps", b"a")]),
                "other",
                "Other",
                &options,
                &|_| {},
            )
            .unwrap();
        store.remove_game("game").unwrap();
        assert!(!store.game_dir("game").unwrap().exists());
        assert_eq!(store.list("other").len(), 1);
        // A game that never had patches is no error.
        store.remove_game("never").unwrap();
        store.remove_game("..").unwrap();
    }

    #[test]
    fn a_corrupt_list_next_to_patches_reads_as_no_patches() {
        let temp = TempDir::new();
        let store = temp.store();
        three(&store);
        std::fs::write(
            store.game_dir("game").unwrap().join(STATE_FILE),
            b"\xff\x00junk",
        )
        .unwrap();
        assert!(store.list("game").is_empty());
        let plain = base();
        assert!(Rc::ptr_eq(
            &plain,
            &store.with_patches("game", plain.clone())
        ));
    }

    #[test]
    fn patches_lie_over_a_game_packed_in_a_wolf_archive_and_nothing_is_extracted() {
        use wolf_parsers::archive_fixture::stored_v3_archive;
        let temp = TempDir::new();
        let data = temp.0.join("Game/Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("Data.wolf"),
            stored_v3_archive(&[
                ("MapData/Town.mps", b"packed town"),
                ("MapData/Cave.mps", b"packed cave"),
            ]),
        )
        .unwrap();
        let before = files_below(&temp.0);
        let packed = crate::open_dir_files(&data);
        assert_eq!(
            packed.read("MapData/Town.mps"),
            Some(b"packed town".to_vec())
        );
        let original = snapshot(packed.as_ref());

        let store = temp.store();
        import(&store, &[("Data/mapdata/town.mps", b"patched town")], "Fix").unwrap();
        let files = store.with_patches("game", crate::open_dir_files(&data));
        assert_eq!(
            files.read("MapData/Town.mps"),
            Some(b"patched town".to_vec())
        );
        assert_eq!(
            files.read("MapData/Cave.mps"),
            Some(b"packed cave".to_vec())
        );
        assert_eq!(
            files.list("MapData"),
            ["MapData/Cave.mps", "MapData/town.mps"],
            "no duplicate beside the packed file"
        );
        // Nothing of the archive was written out beside it.
        assert_eq!(
            files_below(&data),
            ["Data.wolf"],
            "the game's folder is as it was"
        );
        assert!(files_below(&temp.0).len() > before.len());

        store.reset("game").unwrap();
        let files = store.with_patches("game", crate::open_dir_files(&data));
        assert_eq!(snapshot(files.as_ref()), original);
    }
}
