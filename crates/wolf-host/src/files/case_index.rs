//! Case-insensitive lookup and listing over a table of `/`-separated paths.
//!
//! The WOLF RPG runtime resolves a game's paths on a case-insensitive disk, so a map that names
//! `Mapchip/a.png` finds `MapChip/a.png`. Every [`GameFiles`](super::GameFiles) layer that keeps
//! its paths in a table (memory, a ZIP directory, a remote archive's index) answers the way a
//! folder on disk does, through these helpers:
//!
//! * a lookup takes the exact spelling first, else the first in sorted order of the entries whose
//!   lower-cased path is the asked one's ([`CaseIndex`]);
//! * a listing resolves the folder's name a component at a time the same way, names the entries
//!   as the caller spelled the folder, and keeps one entry per lower-cased name, in its first
//!   spelling by sorted order ([`list_keys`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::data_path;

/// The first entry in sorted order of each lower-cased path of a table.
#[derive(Debug, Default, Clone)]
pub(crate) struct CaseIndex {
    first: HashMap<String, String>,
}

impl CaseIndex {
    /// The index of `keys`.
    pub(crate) fn from_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut index = Self::default();
        keys.into_iter().for_each(|key| index.insert(key));
        index
    }

    /// Records `key`, which replaces the entry of its lower-cased path when it sorts before it.
    pub(crate) fn insert(&mut self, key: &str) {
        let lower = key.to_lowercase();
        match self.first.get_mut(&lower) {
            Some(own) => {
                if key < own.as_str() {
                    key.clone_into(own);
                }
            }
            None => {
                self.first.insert(lower, key.to_owned());
            }
        }
    }

    /// The entry of `table` that `path` names: the exact spelling, whether as given or normalized
    /// ([`data_path`]), else the first in sorted order that differs only in case. The exact
    /// spelling as given costs no allocation.
    pub(crate) fn canonical<'a, V>(
        &'a self,
        table: &'a BTreeMap<String, V>,
        path: &str,
    ) -> Option<&'a str> {
        if let Some((key, _)) = table.get_key_value(path) {
            return Some(key);
        }
        let normal = data_path(path);
        if let Some((key, _)) = table.get_key_value(normal.as_str()) {
            return Some(key);
        }
        self.first.get(&normal.to_lowercase()).map(String::as_str)
    }
}

/// The names directly under `prefix` (empty, or `/`-terminated) among `keys`; with `folders`
/// only those that have entries below them.
fn children<'a>(
    keys: impl Iterator<Item = &'a str>,
    prefix: &str,
    folders: bool,
) -> impl Iterator<Item = &'a str> {
    keys.filter_map(move |key| {
        let rest = key.strip_prefix(prefix)?;
        match rest.split_once('/') {
            Some((folder, _)) => Some(folder),
            None => (!folders).then_some(rest),
        }
    })
    .filter(|name| !name.is_empty())
}

/// `dir` (without a trailing `/`) as the folder of `keys` it names, ignoring case a component at
/// a time: the component as spelled when the folder has it, else the first in sorted order that
/// differs only in case. `None` when there is no such folder.
fn resolve_dir<'a>(keys: &(impl Iterator<Item = &'a str> + Clone), dir: &str) -> Option<String> {
    let mut resolved = String::new();
    for component in dir.split('/').filter(|part| !part.is_empty()) {
        let prefix = if resolved.is_empty() {
            String::new()
        } else {
            format!("{resolved}/")
        };
        let folders: BTreeSet<&str> = children(keys.clone(), &prefix, true).collect();
        let lower = component.to_lowercase();
        let own = folders
            .contains(component)
            .then_some(component)
            .or_else(|| {
                folders
                    .iter()
                    .copied()
                    .find(|folder| folder.to_lowercase() == lower)
            })?;
        resolved = format!("{prefix}{own}");
    }
    Some(resolved)
}

/// [`GameFiles::list`](super::GameFiles::list) of the table whose paths are `keys`: the entries
/// directly inside `dir` (the files, and the first level of the folders), each named
/// `dir/name` as the caller spelled `dir`, sorted, one per lower-cased name. The empty `dir`
/// is the root, its entries named without a prefix.
pub(crate) fn list_keys<'a>(keys: impl Iterator<Item = &'a str> + Clone, dir: &str) -> Vec<String> {
    let normal = data_path(dir);
    let dir = normal.trim_matches('/');
    let exact = format!("{dir}/");
    let held = dir.is_empty() || keys.clone().any(|key| key.starts_with(&exact));
    let Some(resolved) = (if held {
        Some(dir.to_owned())
    } else {
        resolve_dir(&keys, dir)
    }) else {
        return Vec::new();
    };
    let source = if resolved.is_empty() {
        String::new()
    } else {
        format!("{resolved}/")
    };
    let caller = if dir.is_empty() { "" } else { &exact };
    let mut entries: Vec<String> = children(keys, &source, false)
        .map(|name| format!("{caller}{name}"))
        .collect();
    entries.sort();
    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert(entry.to_lowercase()));
    entries
}

/// [`list_keys`] of a table. A folder spelled as the table has it is listed from its own range
/// of entries, without a walk of the whole table.
pub(crate) fn list_table<V>(table: &BTreeMap<String, V>, dir: &str) -> Vec<String> {
    let normal = data_path(dir);
    let prefix = format!("{}/", normal.trim_matches('/'));
    let held = prefix.len() > 1
        && table
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(key, _)| key.starts_with(&prefix));
    if held {
        let inside = table
            .range(prefix.clone()..)
            .map(|(key, _)| key.as_str())
            .take_while(|key| key.starts_with(&prefix));
        return list_keys(inside, &normal);
    }
    list_keys(table.keys().map(String::as_str), &normal)
}
