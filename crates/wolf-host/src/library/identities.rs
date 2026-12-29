//! Which name each game's saves, settings, details and patches are kept under.
//!
//! The name a folder or file suggests ([`crate::sideload::GameDescriptor::slug_for`]) keeps only
//! Latin letters and digits, so two games can suggest one name. What was decided for a game is
//! remembered in one file, and a game keeps it whatever is added or removed later:
//!
//! - a game that is alone with its suggested name is kept under it;
//! - games that already shared one are each given a name of their own, starting from a copy of
//!   what they shared, and the shared files are left as they are;
//! - a game added later under a name that is taken gets a name of its own.
//!
//! What a game is owed a copy of is written down, flushed to disk, before anything is copied, and
//! the copy is tried at every scan until it succeeds. Until then a game of a mixed group keeps
//! using the shared files, as before; a game that found its name taken uses its own, and the copy
//! later adds only the files it does not have. A game starts using a copy only once that is
//! written down too.
//!
//! Two sources with one title are taken for one game (a `.zip` and the folder it was unpacked
//! into, an update).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use crate::settings::write_atomically;

const REGISTRY_FILE: &str = "game_names.txt";
const SPLITS_FILE: &str = "game_splits.txt";
/// Ends every line of the registry, so that one cut short is not read.
const LINE_END: &str = ".";

/// One game to name.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    /// The folder or file name of the game; the whole path of one used where it is.
    pub name: String,
    /// The name it suggests.
    pub base: String,
    /// The title the game gives itself.
    pub title: String,
    /// The games folder it lies in; `None` for one used where it is.
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Record {
    identity: String,
    base: String,
    title: String,
    name: String,
    removed: bool,
    /// The name this game's files are still to be copied from; empty when nothing is owed.
    owes: String,
    /// Whether the game goes on using `owes` until the copy is made.
    stays: bool,
}

impl Record {
    /// The name the game uses now.
    fn in_use(&self) -> &str {
        if self.stays && !self.owes.is_empty() {
            &self.owes
        } else {
            &self.identity
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Registry {
    records: Vec<Record>,
    dirs: BTreeSet<String>,
}

/// The registry of a library and the folders that hold what is kept by name.
#[derive(Debug, Clone)]
pub(super) struct Identities {
    pub state_dir: PathBuf,
    /// Folders whose entries `<name>` and `<name>.<extension>` belong to a game.
    pub data_dirs: Vec<PathBuf>,
}

/// One field of a line: no tab and no line break.
fn field(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Whether `name` says nothing about the game: what an import calls a game with no Latin name.
fn is_generic(name: &str) -> bool {
    name.strip_prefix("game").is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    })
}

fn short_hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

impl Registry {
    fn parse(text: &str) -> Self {
        let mut registry = Self::default();
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.as_slice() {
                ["dir", dir, LINE_END] => {
                    registry.dirs.insert((*dir).to_owned());
                }
                [
                    "game",
                    identity,
                    base,
                    title,
                    name,
                    removed,
                    waits,
                    owes,
                    LINE_END,
                ] => registry.records.push(Record {
                    identity: (*identity).to_owned(),
                    base: (*base).to_owned(),
                    title: (*title).to_owned(),
                    name: (*name).to_owned(),
                    removed: *removed == "removed",
                    stays: *waits == "stays",
                    owes: (*owes).to_owned(),
                }),
                _ => {}
            }
        }
        registry
    }

    fn text(&self) -> String {
        let dirs = self
            .dirs
            .iter()
            .map(|dir| format!("dir\t{dir}\t{LINE_END}\n"));
        let games = self.records.iter().map(|record| {
            format!(
                "game\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{LINE_END}\n",
                record.identity,
                record.base,
                record.title,
                record.name,
                if record.removed { "removed" } else { "" },
                if record.stays { "stays" } else { "" },
                record.owes,
            )
        });
        dirs.chain(games).collect()
    }

    fn claims(&self, identity: &str) -> bool {
        self.records
            .iter()
            .any(|record| record.identity == identity)
    }

    /// The record of a game seen before under its own name.
    fn by_name(&self, entry: &Entry, namesakes: usize) -> Option<usize> {
        let named = |record: &Record| record.name == entry.name;
        self.records
            .iter()
            .position(|record| named(record) && record.title == entry.title)
            .or_else(|| {
                // The same folder with another title: the game was updated. A folder whose name
                // says nothing, filled again after the app removed it, is another game.
                self.records
                    .iter()
                    .position(|record| {
                        named(record) && !(record.removed && is_generic(&record.name))
                    })
                    .filter(|_| namesakes == 1)
            })
    }

    /// The identity of a game known under another name: an archive unpacked into a folder, a game
    /// added again or replaced.
    fn relative(&self, entry: &Entry, present: &HashSet<&str>) -> Option<Record> {
        let gone = |record: &Record| !present.contains(record.name.as_str());
        let same_game = self.records.iter().find(|record| {
            record.title == entry.title
                && (record.identity == entry.base || record.base == entry.base)
                && (record.identity == entry.name || gone(record))
        });
        let unpacked = || {
            self.records.iter().find(|record| {
                record.identity == entry.name
                    && !is_generic(&entry.name)
                    && !record.name.is_empty()
                    && !record.removed
                    && gone(record)
            })
        };
        same_game.or_else(unpacked).map(|known| Record {
            base: entry.base.clone(),
            title: entry.title.clone(),
            name: entry.name.clone(),
            removed: false,
            ..known.clone()
        })
    }

    /// `base-<hash of the title>`, or the next one nobody has.
    fn own_name(&self, base: &str, title: &str) -> String {
        let hashed = format!("{base}-{:08x}", short_hash(title));
        (1..)
            .map(|n| {
                if n == 1 {
                    hashed.clone()
                } else {
                    format!("{hashed}-{n}")
                }
            })
            .find(|name| {
                !self
                    .records
                    .iter()
                    .any(|record| record.identity == *name && record.title != title)
            })
            .unwrap_or_else(|| hashed.clone())
    }
}

fn record(entry: &Entry, identity: String) -> Record {
    Record {
        identity,
        base: entry.base.clone(),
        title: entry.title.clone(),
        name: entry.name.clone(),
        ..Record::default()
    }
}

impl Identities {
    fn load(&self) -> io::Result<Registry> {
        match std::fs::read_to_string(self.state_dir.join(REGISTRY_FILE)) {
            Ok(text) => Ok(Registry::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(error),
        }
    }

    /// Writes the registry, flushed to disk; `false` when it could not be.
    fn store(&self, registry: &Registry) -> bool {
        let path = self.state_dir.join(REGISTRY_FILE);
        let stored =
            step("store", &path).and_then(|()| write_atomically(&path, registry.text().as_bytes()));
        if let Err(error) = &stored {
            log::warn!("The names of the games could not be saved: {error}");
        }
        stored.is_ok()
    }

    /// The identity of each of `entries`, in their order. A registry that cannot be read leaves
    /// every game under the name it suggests, and writes nothing.
    pub fn assign(&self, entries: &[Entry]) -> Vec<String> {
        self.name(entries, true)
    }

    /// The names [`Identities::assign`] would give, writing and copying nothing.
    pub fn preview(&self, entries: &[Entry]) -> Vec<String> {
        self.name(entries, false)
    }

    fn name(&self, entries: &[Entry], keep: bool) -> Vec<String> {
        let suggested = || entries.iter().map(|entry| entry.base.clone()).collect();
        let Ok(mut registry) = self.load() else {
            log::warn!("The names of the games cannot be read; games are not told apart.");
            return suggested();
        };
        let before = registry.clone();
        let entries: Vec<Entry> = entries
            .iter()
            .map(|entry| Entry {
                name: field(&entry.name),
                title: field(&entry.title),
                ..entry.clone()
            })
            .collect();
        let present: HashSet<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        let mut records: Vec<Option<usize>> = vec![None; entries.len()];
        for (at, entry) in entries.iter().enumerate() {
            let namesakes = entries
                .iter()
                .filter(|other| other.name == entry.name)
                .count();
            if let Some(found) = registry.by_name(entry, namesakes) {
                let known = &mut registry.records[found];
                known.title.clone_from(&entry.title);
                known.removed = false;
                records[at] = Some(found);
            }
        }
        let mut newcomers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (at, entry) in entries.iter().enumerate() {
            if records[at].is_some() {
                continue;
            }
            if let Some(known) = registry.relative(entry, &present) {
                records[at] = Some(registry.records.len());
                registry.records.push(known);
            } else {
                newcomers.entry(entry.base.as_str()).or_default().push(at);
            }
        }
        for (base, group) in newcomers {
            self.name_newcomers(&mut registry, &entries, base, &group, &mut records);
        }
        registry.dirs.extend(
            entries
                .iter()
                .filter_map(|entry| Some(field(&entry.dir.as_ref()?.to_string_lossy()))),
        );
        // What is owed is written down before anything is copied.
        if keep && (registry == before || self.store(&registry)) {
            self.pay(&mut registry);
        }
        records
            .into_iter()
            .zip(entries)
            .map(|(found, entry)| {
                found.map_or(entry.base, |at| registry.records[at].in_use().to_owned())
            })
            .collect()
    }

    /// Names the games that suggest `base` and have no record yet.
    fn name_newcomers(
        &self,
        registry: &mut Registry,
        entries: &[Entry],
        base: &str,
        group: &[usize],
        records: &mut [Option<usize>],
    ) {
        let taken = registry.claims(base);
        let titles: BTreeSet<&str> = group.iter().map(|&at| entries[at].title.as_str()).collect();
        let mixed = !taken && titles.len() > 1;
        for &at in group {
            let entry = &entries[at];
            let own = registry.own_name(base, &entry.title);
            // Files under its own name and no record of it: the registry was lost, and they are
            // the game's.
            let found = self.holds_files(&own);
            let named = if found || taken || mixed {
                own
            } else {
                base.to_owned()
            };
            // A folder looked in for the first time holds games that were here before, which may
            // have written under the shared name.
            let was_here = entry
                .dir
                .as_ref()
                .is_some_and(|dir| !registry.dirs.contains(&field(&dir.to_string_lossy())));
            let mut new = record(entry, named);
            if !found && (mixed || (taken && was_here)) {
                base.clone_into(&mut new.owes);
                new.stays = mixed;
            }
            records[at] = Some(registry.records.len());
            registry.records.push(new);
        }
        if mixed {
            // Only a game still waiting for its copy writes the shared files again.
            registry.records.push(Record {
                identity: base.to_owned(),
                base: base.to_owned(),
                ..Record::default()
            });
        }
    }

    /// Makes the copies that are owed. One that fails is left owed; one that is made counts only
    /// once the registry says so.
    fn pay(&self, registry: &mut Registry) {
        let before = registry.clone();
        let owed: BTreeMap<String, (String, bool)> = registry
            .records
            .iter()
            .filter(|record| !record.owes.is_empty())
            .map(|record| (record.identity.clone(), (record.owes.clone(), record.stays)))
            .collect();
        for (own, (from, stays)) in owed {
            // A game that stayed on the shared files has written nothing under its own name:
            // what is there is left from an attempt that did not finish.
            if let Err(error) = self.copy(&from, &own, stays) {
                log::warn!("The files of {from} could not be copied for {own}: {error}");
                continue;
            }
            self.copy_marks(&from, &own);
            for record in registry.records.iter_mut().filter(|r| r.identity == own) {
                record.owes.clear();
                record.stays = false;
            }
        }
        if *registry != before && !self.store(registry) {
            *registry = before;
        }
    }

    /// Whether anything is kept under `name`.
    fn holds_files(&self, name: &str) -> bool {
        self.data_dirs.iter().any(|dir| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| rest_of(&entry.file_name().to_string_lossy(), name).is_some())
        })
    }

    /// Whether `identity` names files that games shared.
    pub fn is_shared(&self, identity: &str) -> bool {
        self.load().is_ok_and(|registry| {
            registry
                .records
                .iter()
                .any(|record| record.name.is_empty() && record.identity == identity)
        })
    }

    /// Copies what is kept under `from` to `to`; `from` is only read. With `replace`, each entry
    /// of `to` is made anew and appears whole or not at all; without, only the files `to` lacks
    /// are added, each of them whole.
    fn copy(&self, from: &str, to: &str, replace: bool) -> io::Result<()> {
        for dir in &self.data_dirs {
            let listing = match std::fs::read_dir(dir) {
                Ok(listing) => listing,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let listing = listing.collect::<io::Result<Vec<_>>>()?;
            for entry in listing {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(rest) = rest_of(&name, from) else {
                    continue;
                };
                let target = dir.join(format!("{to}{rest}"));
                let staging = dir.join(format!(".copying-{to}{rest}"));
                if replace {
                    put_copy(&entry.path(), &staging, &target)?;
                } else {
                    fill_in(&entry.path(), &staging, &target)?;
                }
            }
            sync_folder(dir);
        }
        Ok(())
    }

    /// The "new" and "last played" marks, and a note for the favorite one, which the app keeps.
    fn copy_marks(&self, from: &str, to: &str) {
        let state = super::LibraryState::new(self.state_dir.clone());
        if state.new_slugs().contains(from) {
            state.mark_new(to);
        }
        if let Some(&played) = state.last_played().get(from) {
            state.record_played(to, played);
        }
        let mut notes = self.splits();
        notes.push((from.to_owned(), to.to_owned()));
        self.write_splits(&notes);
    }

    /// The games given a name of their own whose favorite mark is still to be carried over, as
    /// `(shared, own)`.
    pub fn splits(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.state_dir.join(SPLITS_FILE))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
            .collect()
    }

    /// Forgets `carried`, once the app has stored their marks.
    pub fn splits_carried(&self, carried: &[(String, String)]) {
        let mut notes = self.splits();
        notes.retain(|note| !carried.contains(note));
        self.write_splits(&notes);
    }

    fn write_splits(&self, notes: &[(String, String)]) {
        let path = self.state_dir.join(SPLITS_FILE);
        let text: String = notes
            .iter()
            .map(|(from, to)| format!("{from}\t{to}\n"))
            .collect();
        let written = step("note", &path).and_then(|()| write_atomically(&path, text.as_bytes()));
        if let Err(error) = written {
            log::warn!("{} could not be written: {error}", path.display());
        }
    }

    /// Every identity a game has or had, but those of the game called `name`.
    pub fn taken_by_others(&self, name: &str) -> HashSet<String> {
        let name = field(name);
        self.load()
            .unwrap_or_default()
            .records
            .into_iter()
            .filter(|record| record.name != name)
            .map(|record| record.identity)
            .collect()
    }

    /// Notes that the app removed the game called `name`. Its identity stays its own.
    pub fn removed(&self, name: &str) {
        let Ok(mut registry) = self.load() else {
            return;
        };
        let name = field(name);
        for record in registry.records.iter_mut().filter(|r| r.name == name) {
            record.removed = true;
        }
        self.store(&registry);
    }
}

fn remove(path: &Path) -> io::Result<()> {
    step("remove", path)?;
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// What follows `name` in `entry` when the entry is `name` itself or `name.<extension>`.
fn rest_of<'a>(entry: &'a str, name: &str) -> Option<&'a str> {
    entry
        .strip_prefix(name)
        .filter(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Replaces `target` with a copy of `from`, made in `staging` first.
fn put_copy(from: &Path, staging: &Path, target: &Path) -> io::Result<()> {
    remove(staging)?;
    let copied = copy_tree(from, staging)
        .and_then(|()| remove(target))
        .and_then(|()| step("rename", target))
        .and_then(|()| std::fs::rename(staging, target));
    if copied.is_err() {
        // The room it took is worth more than a part of a copy.
        let _ = remove(staging);
    }
    copied
}

/// Adds to `target` the files of `from` it lacks; nothing in it is replaced.
fn fill_in(from: &Path, staging: &Path, target: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return if target.exists() {
            Ok(())
        } else {
            put_copy(from, staging, target)
        };
    }
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let mut beside = std::ffi::OsString::from(".copying-");
        beside.push(&name);
        fill_in(&entry.path(), &target.join(beside), &target.join(&name))?;
    }
    sync_folder(target);
    Ok(())
}

/// Flushes the names in `dir` to disk, where the system has a way to.
fn sync_folder(dir: &Path) {
    #[cfg(unix)]
    if let Err(error) = std::fs::File::open(dir).and_then(|dir| dir.sync_all()) {
        log::debug!("{} was not synced: {error}", dir.display());
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Copies a file or a folder to disk, keeping the times the games' lists of saves show. `to` must
/// not be there yet.
///
/// # Errors
///
/// Something cannot be read or written; `to` may then hold a part of the copy.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    step("copy", to)?;
    if from.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        sync_folder(to);
        return Ok(());
    }
    std::fs::copy(from, to)?;
    let file = std::fs::File::options().write(true).open(to)?;
    if let Ok(modified) = std::fs::metadata(from).and_then(|meta| meta.modified()) {
        file.set_modified(modified)?;
    }
    file.sync_all()
}

/// A step that changes the disk; a test can make it fail, or stop the program there.
#[cfg_attr(not(test), expect(clippy::unnecessary_wraps))]
fn step(what: &str, path: &Path) -> io::Result<()> {
    #[cfg(test)]
    fault::reach(what, path)?;
    #[cfg(not(test))]
    let _ = (what, path);
    Ok(())
}

#[cfg(test)]
mod fault;
#[cfg(test)]
mod tests;
