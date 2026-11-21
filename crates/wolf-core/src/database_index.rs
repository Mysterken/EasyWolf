// crates/wolf-core/src/database_index.rs
//! The name lookups of the databases, kept between commands.
//!
//! Command 250 and its siblings name a type, a row or a field by text, and a game does so in
//! loops: each lookup walks the names until the first match. The walk's answer depends only on
//! the names, which change seldom, so it is kept: a [`NameIndex`] maps each name of a type list,
//! a field list or a row list to its first index (the walk's own answer, ties going to the
//! lowest index), and is dropped whenever a database may have changed.
//!
//! "May have changed" is tracked by the databases themselves: each one the runner holds is a
//! [`LoadedDatabase`], which takes a new stamp from a global counter every time it is borrowed
//! mutably. Whatever writes it, a command, a save load or a test reaching into the fields,
//! changes its stamp, and the index built under the old stamps is not used again. A row name
//! can be borrowed from another type or database (the name sources), so each database's index
//! is keyed by the stamps of all three.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rustc_hash::FxHashMap;
use wolf_parsers::{WolfDatabase, WolfString};

/// The next stamp a [`LoadedDatabase`] takes; 0 is left for "no database".
static NEXT_STAMP: AtomicU64 = AtomicU64::new(1);

fn next_stamp() -> u64 {
    NEXT_STAMP.fetch_add(1, Ordering::Relaxed)
}

/// A database as the runner holds it: it reads and writes as the [`WolfDatabase`] it wraps,
/// and every mutable borrow gives it a new stamp, which tells its name index the names may
/// have changed. Equal, cloned and printed as the database alone.
#[derive(Clone)]
pub struct LoadedDatabase {
    database: WolfDatabase,
    stamp: u64,
    /// The name lookups answered under the current stamps.
    names: NameIndex,
}

impl LoadedDatabase {
    /// `database`, with a stamp of its own.
    pub fn new(database: WolfDatabase) -> Self {
        Self {
            database,
            stamp: next_stamp(),
            names: NameIndex::default(),
        }
    }

    /// The database, unwrapped.
    pub fn into_inner(self) -> WolfDatabase {
        self.database
    }

    /// The stamp of the database's current contents.
    pub(crate) const fn stamp(&self) -> u64 {
        self.stamp
    }

    /// The database to change without a new stamp: for a write the caller knows leaves every
    /// name and row count as it was (it calls [`Self::touch`] when it does not).
    pub(crate) const fn untracked_mut(&mut self) -> &mut WolfDatabase {
        &mut self.database
    }

    /// Gives the database a new stamp.
    pub(crate) fn touch(&mut self) {
        self.stamp = next_stamp();
    }

    /// The name lookups of this database.
    pub(crate) const fn names(&self) -> &NameIndex {
        &self.names
    }
}

impl From<WolfDatabase> for LoadedDatabase {
    fn from(database: WolfDatabase) -> Self {
        Self::new(database)
    }
}

impl Deref for LoadedDatabase {
    type Target = WolfDatabase;

    fn deref(&self) -> &WolfDatabase {
        &self.database
    }
}

impl DerefMut for LoadedDatabase {
    fn deref_mut(&mut self) -> &mut WolfDatabase {
        self.touch();
        &mut self.database
    }
}

impl PartialEq for LoadedDatabase {
    fn eq(&self, other: &Self) -> bool {
        self.database == other.database
    }
}

impl Eq for LoadedDatabase {}

impl PartialEq<WolfDatabase> for LoadedDatabase {
    fn eq(&self, other: &WolfDatabase) -> bool {
        self.database == *other
    }
}

impl fmt::Debug for LoadedDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.database.fmt(f)
    }
}

/// Lists shorter than this are walked: the walk costs less than building and keeping a map.
pub(crate) const INDEXED_MIN_LEN: usize = 32;

/// Which name list of a database an index is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NameList {
    /// The type names.
    Types,
    /// The field names of a type.
    Fields(usize),
    /// The resolved row names of a type.
    Rows(usize),
}

/// The first index of each name of one list.
type FirstIndex = FxHashMap<Box<str>, usize>;

/// The name indices built under one set of database stamps (see the [module](self)
/// documentation). Never part of what two [`crate::Databases`] are equal by; a clone starts
/// empty.
#[derive(Default)]
pub(crate) struct NameIndex(Mutex<NameIndexState>);

#[derive(Default)]
struct NameIndexState {
    /// The stamps of the user, variable and system databases the indices were built under.
    stamps: [u64; 3],
    lists: FxHashMap<NameList, Arc<FirstIndex>>,
}

impl NameIndex {
    /// The first index whose name is `name` in list `list`, `stamps` being the databases'
    /// stamps now; `names` lists the names, read only when the list is not indexed under these
    /// stamps yet.
    pub(crate) fn find<'a, I>(
        &self,
        stamps: [u64; 3],
        list: NameList,
        name: &str,
        names: impl FnOnce() -> I,
    ) -> Option<usize>
    where
        I: Iterator<Item = &'a str>,
    {
        let index = {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.stamps != stamps {
                state.stamps = stamps;
                state.lists.clear();
            }
            match state.lists.get(&list) {
                Some(index) => Arc::clone(index),
                None => {
                    let mut index = FirstIndex::default();
                    for (position, candidate) in names().enumerate() {
                        index.entry(candidate.into()).or_insert(position);
                    }
                    let index = Arc::new(index);
                    state.lists.insert(list, Arc::clone(&index));
                    index
                }
            }
        };
        index.get(name).copied()
    }
}

impl Clone for NameIndex {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for NameIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for NameIndex {}

impl fmt::Debug for NameIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NameIndex")
    }
}

/// The first of `names` that is `name`, by walking them: what a [`NameIndex`] answers.
pub(crate) fn walk<'a>(
    name: &str,
    mut names: impl Iterator<Item = &'a WolfString>,
) -> Option<usize> {
    names.position(|candidate| candidate.as_str() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mutable_borrow_restamps_and_a_read_does_not() {
        let mut db = LoadedDatabase::from(WolfDatabase {
            is_utf8: true,
            types: Vec::new(),
        });
        let first = db.stamp();
        let _ = db.types.len();
        assert_eq!(db.stamp(), first);
        db.types.clear();
        assert_ne!(db.stamp(), first);
        let second = db.stamp();
        let _ = db.untracked_mut();
        assert_eq!(db.stamp(), second);
        assert_ne!(
            LoadedDatabase::from(WolfDatabase {
                is_utf8: true,
                types: Vec::new()
            })
            .stamp(),
            second
        );
    }

    #[test]
    fn the_index_answers_the_first_match_and_rebuilds_on_new_stamps() {
        let index = NameIndex::default();
        let names = ["a", "b", "a", "c"];
        let find = |stamps, list: &[&'static str], name| {
            index.find(stamps, NameList::Rows(0), name, || list.iter().copied())
        };
        assert_eq!(find([1, 0, 0], &names, "a"), Some(0));
        assert_eq!(find([1, 0, 0], &names, "c"), Some(3));
        assert_eq!(find([1, 0, 0], &names, "z"), None);
        // Same stamps: the old list is still answered from.
        assert_eq!(find([1, 0, 0], &["c"], "c"), Some(3));
        // A new stamp: rebuilt.
        assert_eq!(find([2, 0, 0], &["c"], "c"), Some(0));
    }
}
