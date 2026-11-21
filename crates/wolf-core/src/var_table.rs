// crates/wolf-core/src/var_table.rs
//! [`VarTable`]: a variable table indexed by number, a slot per index for the low numbers games
//! use and a hash map above them.
//!
//! The variable tables are read and written by nearly every event command; a lookup by index
//! into a vector costs a bounds check, where the standard map hashes the key (`SipHash`) first.
//! The table keeps the map's meaning: an index is either unset or holds a value (a value of 0
//! is not the same as none), and two tables are equal when they hold the same entries.

use std::collections::hash_map;
use std::fmt;
use std::ops::{Index, RangeFrom};
use std::slice;

use rustc_hash::FxHashMap;

/// Indices below this live in the table's vector, the rest in its hash map. Normal, string and
/// system variables, map event IDs and common event IDs of real games are below it.
pub const DENSE_LIMIT: u32 = 10_000;

/// A map from a variable's index to its value (see the [module](self) documentation).
#[derive(Clone)]
pub struct VarTable<V> {
    /// The entries of the indices below [`DENSE_LIMIT`], by index; only as long as the
    /// highest index set so far needs.
    dense: Vec<Option<V>>,
    /// How many of `dense` are set.
    dense_len: usize,
    /// The entries at [`DENSE_LIMIT`] and above.
    sparse: FxHashMap<u32, V>,
}

impl<V> Default for VarTable<V> {
    fn default() -> Self {
        Self {
            dense: Vec::new(),
            dense_len: 0,
            sparse: FxHashMap::default(),
        }
    }
}

/// Where `key` lives in the vector, if it does.
fn slot(key: u32) -> Option<usize> {
    (key < DENSE_LIMIT)
        .then(|| usize::try_from(key).ok())
        .flatten()
}

impl<V> VarTable<V> {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// The value at `key`, if it is set.
    pub fn get(&self, key: &u32) -> Option<&V> {
        match slot(*key) {
            Some(index) => self.dense.get(index)?.as_ref(),
            None => self.sparse.get(key),
        }
    }

    /// The value at `key`, if it is set, to change.
    pub fn get_mut(&mut self, key: &u32) -> Option<&mut V> {
        match slot(*key) {
            Some(index) => self.dense.get_mut(index)?.as_mut(),
            None => self.sparse.get_mut(key),
        }
    }

    /// True if `key` is set.
    pub fn contains_key(&self, key: &u32) -> bool {
        self.get(key).is_some()
    }

    /// Sets `key` to `value`; the value it held, if any.
    pub fn insert(&mut self, key: u32, value: V) -> Option<V> {
        let Some(index) = slot(key) else {
            return self.sparse.insert(key, value);
        };
        if index >= self.dense.len() {
            self.dense.resize_with(index.saturating_add(1), || None);
        }
        let old = self.dense.get_mut(index)?.replace(value);
        if old.is_none() {
            self.dense_len = self.dense_len.saturating_add(1);
        }
        old
    }

    /// The value at `key`, set to `default()` first when it is unset.
    pub fn get_or_insert_with(&mut self, key: u32, default: impl FnOnce() -> V) -> &mut V {
        let Self {
            dense,
            dense_len,
            sparse,
        } = self;
        if let Some(index) = slot(key) {
            if index >= dense.len() {
                dense.resize_with(index.saturating_add(1), || None);
            }
            if let Some(cell) = dense.get_mut(index) {
                if cell.is_none() {
                    *dense_len = dense_len.saturating_add(1);
                }
                return cell.get_or_insert_with(default);
            }
        }
        sparse.entry(key).or_insert_with(default)
    }

    /// Unsets `key`; the value it held, if any.
    pub fn remove(&mut self, key: &u32) -> Option<V> {
        let Some(index) = slot(*key) else {
            return self.sparse.remove(key);
        };
        let old = self.dense.get_mut(index)?.take();
        if old.is_some() {
            self.dense_len = self.dense_len.saturating_sub(1);
        }
        old
    }

    /// How many indices are set.
    pub fn len(&self) -> usize {
        self.dense_len.saturating_add(self.sparse.len())
    }

    /// True if no index is set.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Unsets every index (the table keeps its memory for the next entries).
    pub fn clear(&mut self) {
        self.dense.clear();
        self.dense_len = 0;
        self.sparse.clear();
    }

    /// Keeps the entries `keep` answers true for, unsetting the others.
    pub fn retain(&mut self, mut keep: impl FnMut(&u32, &mut V) -> bool) {
        for (cell, key) in self.dense.iter_mut().zip(0_u32..) {
            if cell.as_mut().is_some_and(|value| !keep(&key, value)) {
                *cell = None;
                self.dense_len = self.dense_len.saturating_sub(1);
            }
        }
        self.sparse.retain(keep);
    }

    /// Every set index and its value: the low indices in order, then the others in no
    /// particular order.
    pub fn iter(&self) -> Iter<'_, V> {
        Iter {
            dense: self.dense.iter().zip(0_u32..),
            sparse: self.sparse.iter(),
        }
    }

    /// Every set value, as [`Self::iter`] orders them.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// Every set index, as [`Self::iter`] orders them.
    pub fn keys(&self) -> impl Iterator<Item = u32> {
        self.iter().map(|(key, _)| key)
    }
}

/// The entries of a [`VarTable`] ([`VarTable::iter`]).
#[derive(Debug, Clone)]
pub struct Iter<'a, V> {
    dense: std::iter::Zip<slice::Iter<'a, Option<V>>, RangeFrom<u32>>,
    sparse: hash_map::Iter<'a, u32, V>,
}

impl<'a, V> Iterator for Iter<'a, V> {
    type Item = (u32, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        for (value, key) in self.dense.by_ref() {
            if let Some(value) = value {
                return Some((key, value));
            }
        }
        self.sparse.next().map(|(&key, value)| (key, value))
    }
}

impl<'a, V> IntoIterator for &'a VarTable<V> {
    type Item = (u32, &'a V);
    type IntoIter = Iter<'a, V>;

    fn into_iter(self) -> Iter<'a, V> {
        self.iter()
    }
}

impl<V> Index<&u32> for VarTable<V> {
    type Output = V;

    /// The value at `key`, as a map's index reads it.
    ///
    /// # Panics
    ///
    /// When `key` is not set.
    fn index(&self, key: &u32) -> &V {
        match self.get(key) {
            Some(value) => value,
            None => panic!("variable {key} is not set"),
        }
    }
}

impl<V, const N: usize> From<[(u32, V); N]> for VarTable<V> {
    fn from(entries: [(u32, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<V> Extend<(u32, V)> for VarTable<V> {
    fn extend<I: IntoIterator<Item = (u32, V)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}

impl<V> FromIterator<(u32, V)> for VarTable<V> {
    fn from_iter<I: IntoIterator<Item = (u32, V)>>(entries: I) -> Self {
        let mut table = Self::new();
        table.extend(entries);
        table
    }
}

impl<V: PartialEq> PartialEq for VarTable<V> {
    /// Equal when the same indices are set to equal values, however the tables grew.
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(key, value)| other.get(&key) == Some(value))
    }
}

impl<V: Eq> Eq for VarTable<V> {}

impl<V: fmt::Debug> fmt::Debug for VarTable<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_table_answers_as_a_map_does() {
        let mut table = VarTable::new();
        let mut model = HashMap::new();
        let mut state: u32 = 0x2545_F491;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        // Keys on both sides of the limit, often repeated.
        let keys = [
            0,
            1,
            7,
            255,
            DENSE_LIMIT - 1,
            DENSE_LIMIT,
            99_999,
            1_000_000,
        ];
        for _ in 0..5_000 {
            let key = keys[(next() % 8) as usize];
            let value = (next() % 5) as i32;
            match next() % 4 {
                0 | 1 => assert_eq!(table.insert(key, value), model.insert(key, value)),
                2 => assert_eq!(table.remove(&key), model.remove(&key)),
                _ => {
                    *table.get_or_insert_with(key, || 7) += 1;
                    *model.entry(key).or_insert(7) += 1;
                }
            }
            assert_eq!(table.len(), model.len());
            for key in keys {
                assert_eq!(table.get(&key), model.get(&key));
                assert_eq!(table.contains_key(&key), model.contains_key(&key));
            }
            let mut entries: Vec<_> = table.iter().map(|(k, &v)| (k, v)).collect();
            entries.sort_unstable();
            let mut expected: Vec<_> = model.iter().map(|(&k, &v)| (k, v)).collect();
            expected.sort_unstable();
            assert_eq!(entries, expected);
        }
    }

    #[test]
    fn set_to_zero_is_not_unset_and_equality_ignores_growth() {
        let mut a = VarTable::new();
        let b: VarTable<i32> = VarTable::new();
        a.insert(5, 0);
        assert_ne!(a, b, "a 0 that was written is an entry");
        assert_eq!(a.remove(&5), Some(0));
        // `a` keeps a longer vector of unset slots: still equal.
        assert_eq!(a, b);
        assert!(a.is_empty());
        let c: VarTable<i32> = [(3, 1), (DENSE_LIMIT + 3, 2)].into_iter().collect();
        let mut d = VarTable::new();
        d.insert(DENSE_LIMIT + 3, 2);
        d.insert(3, 1);
        assert_eq!(c, d);
        assert_eq!(format!("{c:?}"), "{3: 1, 10003: 2}");
        d.clear();
        assert!(d.is_empty() && d.get(&3).is_none());
    }
}
