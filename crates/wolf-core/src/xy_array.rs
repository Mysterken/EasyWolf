//! XY arrays: the editor's two-dimensional number arrays (manual
//! `04ev_db.html`), addressed by array, column `x` and row `y`.
//!
//! Arrays are named by number (`\xy[A:X:Y]`, `/XY=A`) or by name
//! (`\xyN[Name:X:Y]`, `/XYN=Name`). The two namespaces are separate stores: a
//! name never reaches a numbered array. Columns and rows run `0..10_000`; a
//! cell never written reads 0. A row from 10 000 on carries into the columns
//! after it: `(x, y)` is `(x + y / 10_000, y % 10_000)`.

use std::collections::{BTreeMap, HashMap};

/// Columns and rows run `0..GRID_LIMIT`.
const GRID_LIMIT: i32 = 10_000;

/// One array: signed numbers by `(x, y)`. Zero cells are not kept, so the
/// column count is that of the last non-zero cell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XyArray {
    /// Sorted by column, then row.
    cells: BTreeMap<(u16, u16), i32>,
}

/// A cell's key, if it is inside the grid once the row's excess is carried
/// into the column: `x' = x + y / 10_000`, `y' = y % 10_000`.
fn key(x: i32, y: i32) -> Option<(u16, u16)> {
    if x < 0 || y < 0 {
        return None;
    }
    let x = x.checked_add(y / GRID_LIMIT)?;
    let y = y % GRID_LIMIT;
    if x >= GRID_LIMIT {
        return None;
    }
    Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?))
}

impl XyArray {
    /// The number at column `x`, row `y`; 0 for a cell never written or
    /// outside the grid.
    pub fn get(&self, x: i32, y: i32) -> i32 {
        key(x, y)
            .and_then(|key| self.cells.get(&key))
            .copied()
            .unwrap_or(0)
    }

    /// Stores `value` at column `x`, row `y`; a cell outside the grid is not
    /// there to store.
    pub fn set(&mut self, x: i32, y: i32, value: i32) {
        let Some(key) = key(x, y) else {
            return;
        };
        if value == 0 {
            self.cells.remove(&key);
        } else {
            self.cells.insert(key, value);
        }
    }

    /// Columns up to the last one holding a number.
    pub fn column_count(&self) -> usize {
        self.cells
            .last_key_value()
            .map_or(0, |(&(x, _), _)| usize::from(x) + 1)
    }

    /// The rows of column `x`, from row 0 up to the last one holding a
    /// number; empty for a column holding none.
    pub fn column(&self, x: i32) -> Vec<i32> {
        let Some((first, _)) = key(x, 0) else {
            return Vec::new();
        };
        let rows = self.cells.range((first, 0)..=(first, u16::MAX));
        let Some((&(_, last), _)) = rows.clone().next_back() else {
            return Vec::new();
        };
        let mut out = vec![0; usize::from(last) + 1];
        for (&(_, y), &value) in rows {
            if let Some(slot) = out.get_mut(usize::from(y)) {
                *slot = value;
            }
        }
        out
    }

    /// The whole matrix as text (`\xy[A]`): one line a row, from row 0 up
    /// to the last one holding a number, each with a number for every
    /// column up to the last one holding one, tab separated. Empty for an
    /// array holding none.
    pub fn dump(&self) -> String {
        let rows = self.cells.keys().map(|&(_, y)| usize::from(y)).max();
        let Some(last) = rows else {
            return String::new();
        };
        let columns = self.column_count();
        let mut lines = vec![vec![0; columns]; last.saturating_add(1)];
        for (&(x, y), &value) in &self.cells {
            if let Some(slot) = lines
                .get_mut(usize::from(y))
                .and_then(|line| line.get_mut(usize::from(x)))
            {
                *slot = value;
            }
        }
        lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Empties the array.
    pub fn clear(&mut self) {
        self.cells.clear();
    }
}

/// An array a command names: by number or by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XyTarget {
    /// An array by number.
    Numeric(u32),
    /// An array by name.
    Named(String),
}

/// A path to store in an array (`/XY=`, `/XYN=`): step `s` goes to column
/// `s`, its `x` to row 0 and its `y` to row 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XyPath {
    /// The array to store the path in.
    pub target: XyTarget,
    /// The path's steps as `(x, y)` pairs, in order.
    pub steps: Vec<(i32, i32)>,
}

/// Every array, in the two namespaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XyArrayStore {
    numeric: HashMap<u32, XyArray>,
    named: HashMap<String, XyArray>,
}

impl XyArrayStore {
    /// Array number `id`, if anything made it.
    pub fn numeric(&self, id: u32) -> Option<&XyArray> {
        self.numeric.get(&id)
    }

    /// The array called `name`, if anything made it.
    pub fn named(&self, name: &str) -> Option<&XyArray> {
        self.named.get(name)
    }

    /// The numbers of the numbered arrays, ascending.
    pub fn numeric_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.numeric.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// The names of the named arrays, in byte order.
    pub fn named_keys(&self) -> Vec<String> {
        let mut names: Vec<String> = self.named.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    /// The array `target` names, if anything made it.
    pub fn array(&self, target: &XyTarget) -> Option<&XyArray> {
        match target {
            XyTarget::Numeric(id) => self.numeric(*id),
            XyTarget::Named(name) => self.named(name),
        }
    }

    /// The array `target` names, made empty if it was not there.
    pub fn array_mut(&mut self, target: &XyTarget) -> &mut XyArray {
        match target {
            XyTarget::Numeric(id) => self.numeric.entry(*id).or_default(),
            XyTarget::Named(name) => self.named.entry(name.clone()).or_default(),
        }
    }

    /// Replaces the array `target` names with `path`'s steps.
    pub fn store_path(&mut self, path: &XyPath) {
        let array = self.array_mut(&path.target);
        array.clear();
        for (column, &(x, y)) in (0..).zip(&path.steps) {
            array.set(column, 0, x);
            array.set(column, 1, y);
        }
    }
}

crate::savestate::codec::persist_struct!(XyArray { cells });
crate::savestate::codec::persist_struct!(XyArrayStore { numeric, named });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn unset_cells_read_zero_and_set_cells_read_back() {
        let mut array = XyArray::default();
        assert_eq!(array.get(3, 4), 0);
        array.set(3, 4, -7);
        assert_eq!(array.get(3, 4), -7);
        assert_eq!(array.get(4, 3), 0);
        array.set(3, 4, 0);
        assert_eq!(array.get(3, 4), 0);
    }

    #[test]
    fn cells_outside_the_grid_read_zero_and_are_not_stored() {
        let mut array = XyArray::default();
        array.set(10_000, 0, 1);
        array.set(-1, 0, 1);
        array.set(0, -1, 1);
        // A row past the last column's carry is still outside.
        array.set(9_999, 10_000, 1);
        assert_eq!(array.column_count(), 0);
        array.set(9_999, 9_999, 5);
        assert_eq!(array.get(9_999, 9_999), 5);
        assert_eq!(array.get(10_000, 0), 0);
        assert_eq!(array.get(-1, 0), 0);
        assert_eq!(array.column_count(), 10_000);
    }

    #[test]
    fn rows_from_10000_carry_into_the_next_columns() {
        // Effective X = X + Y / 10000, effective Y = Y % 10000.
        let mut array = XyArray::default();
        array.set(2, 10_005, 7);
        assert_eq!(array.get(3, 5), 7, "stored where the carry puts it");
        assert_eq!(array.get(2, 10_005), 7, "read through the same carry");
        assert_eq!(array.get(2, 5), 0);
        array.set(0, 30_001, -2);
        assert_eq!(array.get(3, 1), -2);
        assert_eq!(array.get(0, 30_001), -2);
        array.set(2, 10_005, 0);
        assert_eq!(array.get(3, 5), 0);
        // The carried column is a column like any: a query lists it.
        assert_eq!(array.column(3), [0, -2]);
    }

    #[test]
    fn a_matrix_dumps_tab_separated_columns_one_row_to_a_line() {
        let mut array = XyArray::default();
        assert_eq!(array.dump(), "", "nothing stored");
        array.set(0, 0, 1);
        array.set(1, 0, 2);
        array.set(2, 1, -3);
        assert_eq!(array.dump(), "1\t2\t0\n0\t0\t-3");
    }

    #[test]
    fn the_column_count_is_the_last_stored_column_plus_one() {
        let mut array = XyArray::default();
        assert_eq!(array.column_count(), 0);
        array.set(0, 0, 1);
        array.set(4, 2, 9);
        assert_eq!(array.column_count(), 5);
        array.set(4, 2, 0);
        assert_eq!(array.column_count(), 1);
        array.clear();
        assert_eq!(array.column_count(), 0);
        assert_eq!(array.get(0, 0), 0);
    }

    #[test]
    fn a_column_lists_its_rows_up_to_the_last_one_stored() {
        let mut array = XyArray::default();
        array.set(2, 0, 4);
        array.set(2, 2, -1);
        assert_eq!(array.column(2), [4, 0, -1]);
        assert_eq!(array.column(3), Vec::<i32>::new());
        assert_eq!(array.column(-1), Vec::<i32>::new());
    }

    #[test]
    fn numbered_and_named_arrays_are_separate() {
        let mut store = XyArrayStore::default();
        store.array_mut(&XyTarget::Numeric(1)).set(0, 0, 11);
        store
            .array_mut(&XyTarget::Named("1".to_owned()))
            .set(0, 0, 22);
        assert_eq!(store.numeric(1).map(|a| a.get(0, 0)), Some(11));
        assert_eq!(store.named("1").map(|a| a.get(0, 0)), Some(22));
        assert!(store.numeric(2).is_none());
        assert!(store.named("2").is_none());
    }

    #[test]
    fn listing_arrays_sorts_ids_and_names() {
        let mut store = XyArrayStore::default();
        assert_eq!(store.numeric_ids(), Vec::<u32>::new());
        assert_eq!(store.named_keys(), Vec::<String>::new());
        for id in [10, 2, 33] {
            store.array_mut(&XyTarget::Numeric(id));
        }
        for name in ["b", "B", "a"] {
            store.array_mut(&XyTarget::Named(name.to_owned()));
        }
        assert_eq!(store.numeric_ids(), [2, 10, 33]);
        assert_eq!(store.named_keys(), ["B", "a", "b"]);
    }

    #[test]
    fn storing_a_path_replaces_the_array_with_one_column_per_step() {
        let mut store = XyArrayStore::default();
        let target = XyTarget::Numeric(5);
        store.array_mut(&target).set(9, 9, 99);
        store.store_path(&XyPath {
            target,
            steps: vec![(1, 0), (0, -1), (-1, 1)],
        });
        let array = store.numeric(5).expect("array");
        assert_eq!(array.column(0), [1]);
        assert_eq!(array.column(1), [0, -1]);
        assert_eq!(array.column(2), [-1, 1]);
        assert_eq!(array.get(9, 9), 0, "the old contents are gone");
        assert_eq!(array.column_count(), 3);
    }
}
