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
//! Two sources with one title are taken for one game (a `.zip` and the folder it was unpacked
//! into, an update).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::path::{Path, PathBuf};

const REGISTRY_FILE: &str = "game_names.txt";
const SPLITS_FILE: &str = "game_splits.txt";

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
                ["dir", dir] => {
                    registry.dirs.insert((*dir).to_owned());
                }
                ["game", identity, base, title, name, removed] => registry.records.push(Record {
                    identity: (*identity).to_owned(),
                    base: (*base).to_owned(),
                    title: (*title).to_owned(),
                    name: (*name).to_owned(),
                    removed: *removed == "removed",
                }),
                _ => {}
            }
        }
        registry
    }

    fn text(&self) -> String {
        let dirs = self.dirs.iter().map(|dir| format!("dir\t{dir}\n"));
        let games = self.records.iter().map(|record| {
            format!(
                "game\t{}\t{}\t{}\t{}\t{}\n",
                record.identity,
                record.base,
                record.title,
                record.name,
                if record.removed { "removed" } else { "" }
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
    fn relative(&self, entry: &Entry, present: &HashSet<&str>) -> Option<String> {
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
        same_game
            .or_else(unpacked)
            .map(|record| record.identity.clone())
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
        removed: false,
    }
}

fn write_atomically(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, dir.join(name))
}

impl Identities {
    fn load(&self) -> io::Result<Registry> {
        match std::fs::read_to_string(self.state_dir.join(REGISTRY_FILE)) {
            Ok(text) => Ok(Registry::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(error),
        }
    }

    fn store(&self, registry: &Registry) {
        if let Err(error) = write_atomically(&self.state_dir, REGISTRY_FILE, &registry.text()) {
            log::warn!("The names of the games could not be saved: {error}");
        }
    }

    /// The identity of each of `entries`, in their order. A registry that cannot be read leaves
    /// every game under the name it suggests, and writes nothing.
    pub fn assign(&self, entries: &[Entry]) -> Vec<String> {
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
        let mut identities: Vec<Option<String>> = vec![None; entries.len()];
        for (at, entry) in entries.iter().enumerate() {
            let namesakes = entries
                .iter()
                .filter(|other| other.name == entry.name)
                .count();
            if let Some(found) = registry.by_name(entry, namesakes) {
                let known = &mut registry.records[found];
                known.title.clone_from(&entry.title);
                known.removed = false;
                identities[at] = Some(known.identity.clone());
            }
        }
        let mut newcomers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (at, entry) in entries.iter().enumerate() {
            if identities[at].is_some() {
                continue;
            }
            if let Some(identity) = registry.relative(entry, &present) {
                registry.records.push(record(entry, identity.clone()));
                identities[at] = Some(identity);
            } else {
                newcomers.entry(entry.base.as_str()).or_default().push(at);
            }
        }
        for (base, group) in newcomers {
            self.name_newcomers(&mut registry, &entries, base, &group, &mut identities);
        }
        registry.dirs.extend(
            entries
                .iter()
                .filter_map(|entry| Some(field(&entry.dir.as_ref()?.to_string_lossy()))),
        );
        if registry != before {
            self.store(&registry);
        }
        identities
            .into_iter()
            .zip(entries)
            .map(|(identity, entry)| identity.unwrap_or(entry.base))
            .collect()
    }

    /// Names the games that suggest `base` and have no record yet.
    fn name_newcomers(
        &self,
        registry: &mut Registry,
        entries: &[Entry],
        base: &str,
        group: &[usize],
        identities: &mut [Option<String>],
    ) {
        let taken = registry.claims(base);
        let titles: BTreeSet<&str> = group.iter().map(|&at| entries[at].title.as_str()).collect();
        let mixed = !taken && titles.len() > 1;
        for &at in group {
            let entry = &entries[at];
            if !taken && !mixed {
                registry.records.push(record(entry, base.to_owned()));
                identities[at] = Some(base.to_owned());
                continue;
            }
            let own = registry.own_name(base, &entry.title);
            // A folder looked in for the first time holds games that were here before, which may
            // have written under the shared name.
            let was_here = entry
                .dir
                .as_ref()
                .is_some_and(|dir| !registry.dirs.contains(&field(&dir.to_string_lossy())));
            if (mixed || was_here)
                && let Err(error) = self.copy(base, &own)
            {
                // Nothing is decided: the game stays where it was, and is tried again.
                log::warn!("The files of {base} could not be copied for {own}: {error}");
                continue;
            }
            registry.records.push(record(entry, own.clone()));
            identities[at] = Some(own);
        }
        if mixed {
            // Nobody writes the shared files again.
            registry.records.push(Record {
                identity: base.to_owned(),
                base: base.to_owned(),
                ..Record::default()
            });
        }
    }

    /// Copies what is kept under `from` to `to`, where `to` has nothing yet. Each entry appears
    /// whole or not at all; `from` is only read.
    fn copy(&self, from: &str, to: &str) -> io::Result<()> {
        for dir in &self.data_dirs {
            let listing = match std::fs::read_dir(dir) {
                Ok(listing) => listing,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in listing {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(rest) = name.strip_prefix(from) else {
                    continue;
                };
                if !rest.is_empty() && !rest.starts_with('.') {
                    continue;
                }
                let target = dir.join(format!("{to}{rest}"));
                if target.exists() {
                    continue;
                }
                let staging = dir.join(format!(".copying-{to}{rest}"));
                remove(&staging)?;
                copy_tree(&entry.path(), &staging)?;
                std::fs::rename(&staging, &target)?;
            }
        }
        self.copy_marks(from, to)
    }

    /// The "new" and "last played" marks, and a note for the favorite one, which the app keeps.
    fn copy_marks(&self, from: &str, to: &str) -> io::Result<()> {
        let state = super::LibraryState::new(self.state_dir.clone());
        if state.new_slugs().contains(from) {
            state.mark_new(to);
        }
        if let Some(&played) = state.last_played().get(from) {
            state.record_played(to, played);
        }
        let path = self.state_dir.join(SPLITS_FILE);
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&format!("{from}\t{to}\n"));
        write_atomically(&self.state_dir, SPLITS_FILE, &text)
    }

    /// The games given a name of their own since the last call, as `(shared, own)`.
    pub fn take_splits(&self) -> Vec<(String, String)> {
        let path = self.state_dir.join(SPLITS_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        if let Err(error) = std::fs::remove_file(&path) {
            log::warn!("{} could not be removed: {error}", path.display());
        }
        text.lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
            .collect()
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

/// Copies a file or a folder, keeping the times the games' lists of saves show. `to` must not
/// be there yet.
///
/// # Errors
///
/// Something cannot be read or written; `to` may then hold a part of the copy.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to)?;
    if let Ok(modified) = std::fs::metadata(from).and_then(|meta| meta.modified()) {
        std::fs::File::options()
            .write(true)
            .open(to)?
            .set_modified(modified)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
