//! The three game databases at runtime, read and written by command 250.

use wolf_parsers::{DbDataEntry, DbValueIndex, WolfDatabase, WolfString};

/// Rows a variable database type can grow to on write. The Sample Game's
/// inventory type ("┣ Owned Items") stores 10 rows while its items reach
/// ID 20 (the Dungeon Key is 19), and its item events reject IDs only above
/// 9999 ("An abnormal Item ID is specified!"). So rows past the stored
/// ones read as field defaults and are created when written, up to this
/// count. Provisional: not confirmed in Game.exe.
pub const VARIABLE_DB_MAX_ROWS: usize = 10_000;

/// A data or field index of `-1` in a read: the type's row or field count.
const DB_COUNT: i32 = -1;
/// `SysDataBase` types BGM, BGS and SE lists, whose row count reads 10
/// less.
const SYSTEM_SOUND_LISTS: std::ops::RangeInclusive<usize> = 1..=3;
const SYSTEM_SOUND_LIST_RESERVED_ROWS: usize = 10;

/// Which database a command addresses: bits 8..12 of 250's flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbKind {
    /// `CDataBase`, the variable database (code 0).
    Variable,
    /// `SysDataBase` (code 1).
    System,
    /// `DataBase`, the user database (code 2).
    User,
}

impl DbKind {
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => Self::Variable,
            1 => Self::System,
            2 => Self::User,
            _ => return None,
        })
    }
}

/// A database cell's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbCell {
    Int(i32),
    Str(String),
}

/// A cell address: type, data (row) and field, each by name or by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbAddress<'a> {
    pub type_name: Option<&'a str>,
    pub type_index: i32,
    pub data_name: Option<&'a str>,
    pub data_index: i32,
    pub field_name: Option<&'a str>,
    pub field_index: i32,
}

/// The user, variable and system databases, each absent when not loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Databases {
    pub user: Option<WolfDatabase>,
    pub variable: Option<WolfDatabase>,
    pub system: Option<WolfDatabase>,
    /// Rows of each variable database type as loaded (Game.exe's, filled), which a type reset restores.
    pub variable_rows: Vec<usize>,
}

impl Databases {
    /// The three databases, remembering the variable database's row counts.
    pub fn new(
        user: Option<WolfDatabase>,
        variable: Option<WolfDatabase>,
        system: Option<WolfDatabase>,
    ) -> Self {
        let variable_rows = variable
            .iter()
            .flat_map(|db| db.types.iter().map(|t| t.data.len()))
            .collect();
        Self {
            user,
            variable,
            system,
            variable_rows,
        }
    }

    fn database(&self, kind: DbKind) -> Option<&WolfDatabase> {
        match kind {
            DbKind::Variable => self.variable.as_ref(),
            DbKind::System => self.system.as_ref(),
            DbKind::User => self.user.as_ref(),
        }
    }

    fn database_mut(&mut self, kind: DbKind) -> Option<&mut WolfDatabase> {
        match kind {
            DbKind::Variable => self.variable.as_mut(),
            DbKind::System => self.system.as_mut(),
            DbKind::User => self.user.as_mut(),
        }
    }

    /// The number of types in `kind` (0 without the database).
    pub fn type_count(&self, kind: DbKind) -> usize {
        self.database(kind).map_or(0, |db| db.types.len())
    }

    /// The number of fields of type `type_index` in `kind`.
    pub fn field_count(&self, kind: DbKind, type_index: usize) -> Option<usize> {
        Some(self.database(kind)?.types.get(type_index)?.fields.len())
    }

    /// Whether field `field` of type `type_index` in `kind` holds strings.
    pub fn field_is_string(&self, kind: DbKind, type_index: usize, field: usize) -> Option<bool> {
        let field = self
            .database(kind)?
            .types
            .get(type_index)?
            .fields
            .get(field)?;
        Some(matches!(field.value_index, DbValueIndex::String(_)))
    }

    /// `(type, data, field)` indices of `address`. A name, when given and
    /// found, wins over the index; data rows past the stored ones resolve in
    /// the variable database only (see [`VARIABLE_DB_MAX_ROWS`]).
    fn locate(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<(usize, usize, usize)> {
        let database = self.database(kind)?;
        let index = |raw: i32| usize::try_from(raw).ok();
        let type_index = find_name(address.type_name, database.types.iter().map(|t| &t.name))
            .or_else(|| index(address.type_index))?;
        let db_type = database.types.get(type_index)?;
        let data_index = find_name(address.data_name, db_type.data.iter().map(|d| &d.name))
            .or_else(|| index(address.data_index))?;
        let field_index = find_name(address.field_name, db_type.fields.iter().map(|f| &f.name))
            .or_else(|| index(address.field_index))?;
        let row_limit = match kind {
            DbKind::Variable => VARIABLE_DB_MAX_ROWS.max(db_type.data.len()),
            DbKind::System | DbKind::User => db_type.data.len(),
        };
        (data_index < row_limit && field_index < db_type.fields.len()).then_some((
            type_index,
            data_index,
            field_index,
        ))
    }

    /// The cell at `address`, or `None` when it does not exist.
    ///
    /// A field of `-1` reads the type's field count, else a
    /// data of `-1` its row count (`SysDataBase` types 1..=3,
    /// the BGM / BGS / SE lists, 10 rows less), as command 250's reads do
    /// (Game.exe → ). A type of `-1` names no
    /// type: Game.exe shows an error.
    pub fn get(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<DbCell> {
        let database = self.database(kind)?;
        let index = |raw: i32| usize::try_from(raw).ok();
        let type_index = find_name(address.type_name, database.types.iter().map(|t| &t.name))
            .or_else(|| index(address.type_index))?;
        let db_type = database.types.get(type_index)?;
        let count = |n: usize| Some(DbCell::Int(i32::try_from(n).unwrap_or(i32::MAX)));
        if address.field_index == DB_COUNT && address.field_name.is_none() {
            return count(db_type.fields.len());
        }
        if address.data_index == DB_COUNT && address.data_name.is_none() {
            let reserved = match kind {
                DbKind::System if SYSTEM_SOUND_LISTS.contains(&type_index) => {
                    SYSTEM_SOUND_LIST_RESERVED_ROWS
                }
                _ => 0,
            };
            return count(db_type.data.len().saturating_sub(reserved));
        }
        let (t, d, f) = self.locate(kind, address)?;
        let db_type = self.database(kind)?.types.get(t)?;
        let field = db_type.fields.get(f)?;
        let row = db_type.data.get(d);
        match field.value_index {
            DbValueIndex::Int(slot) => {
                let stored = row.and_then(|row| row.int_values.get(slot)).copied();
                // Field defaults are stored as u32 bit patterns.
                let default = i32::from_ne_bytes(field.default_value.to_ne_bytes());
                Some(DbCell::Int(stored.unwrap_or(default)))
            }
            DbValueIndex::String(slot) => {
                let stored = row.and_then(|row| row.string_values.get(slot));
                Some(DbCell::Str(
                    stored.map_or_else(String::new, |s| s.as_str().to_owned()),
                ))
            }
            DbValueIndex::Unassigned => None,
        }
    }

    /// The index of `address`'s type in `kind`: its name when given and
    /// found, else its index.
    pub fn type_index(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<usize> {
        let database = self.database(kind)?;
        find_name(address.type_name, database.types.iter().map(|t| &t.name))
            .or_else(|| usize::try_from(address.type_index).ok())
    }

    /// The index of `address`'s data (row) in `kind`: its name when given
    /// and found, else its index.
    pub fn data_index(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<usize> {
        let db_type = self
            .database(kind)?
            .types
            .get(self.type_index(kind, address)?)?;
        find_name(address.data_name, db_type.data.iter().map(|d| &d.name))
            .or_else(|| usize::try_from(address.data_index).ok())
    }

    /// Command 250's "reset type" (data `-2`): type `type_index` of
    /// the variable database gets back the rows it was loaded with
    /// (default rows added, or the rows past them dropped), then
    /// every row its field defaults. False when there is no
    /// such type (Game.exe shows an error).
    pub fn reset_variable_type(&mut self, type_index: usize) -> bool {
        let Some(&rows) = self.variable_rows.get(type_index) else {
            return false;
        };
        let Some(db_type) = self
            .variable
            .as_mut()
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        db_type.data.truncate(rows);
        if let Some(index) = rows.checked_sub(1) {
            row_mut(&mut db_type.data, &db_type.fields, index);
        }
        for row in &mut db_type.data {
            reset_entry(&db_type.fields, row);
        }
        true
    }

    /// Command 250's "reset data" (field `-2`): row `row` of type
    /// `type_index` of the variable database gets its field defaults. A row past the last is left alone without a word
    /// (→: the Sample Game's CE 144 resets enemy slots
    /// up to 17 in 11-row types). False when there is no such type (Game.exe
    /// shows an error).
    pub fn reset_variable_row(&mut self, type_index: usize, row: usize) -> bool {
        let Some(db_type) = self
            .variable
            .as_mut()
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        if let Some(entry) = db_type.data.get_mut(row) {
            reset_entry(&db_type.fields, entry);
        }
        true
    }

    /// Stores `cell` at `address`; false (and nothing changes) when the cell
    /// does not exist or holds the other kind of value.
    pub fn set(&mut self, kind: DbKind, address: &DbAddress<'_>, cell: DbCell) -> bool {
        let Some((t, d, f)) = self.locate(kind, address) else {
            return false;
        };
        let Some(db_type) = self.database_mut(kind).and_then(|db| db.types.get_mut(t)) else {
            return false;
        };
        let Some(value_index) = db_type.fields.get(f).map(|field| field.value_index) else {
            return false;
        };
        let Some(row) = row_mut(&mut db_type.data, &db_type.fields, d) else {
            return false;
        };
        match (value_index, cell) {
            (DbValueIndex::Int(slot), DbCell::Int(value)) => {
                row.int_values.get_mut(slot).map(|v| *v = value).is_some()
            }
            (DbValueIndex::String(slot), DbCell::Str(value)) => row
                .string_values
                .get_mut(slot)
                .map(|v| *v = WolfString::new(value))
                .is_some(),
            _ => false,
        }
    }
}

/// Resets every value of `row` as Game.exe's does: numbers to
/// their field's default, strings empty.
fn reset_entry(fields: &[wolf_parsers::DbFieldSchema], row: &mut DbDataEntry) {
    for field in fields {
        match field.value_index {
            DbValueIndex::Int(slot) => {
                if let Some(val) = row.int_values.get_mut(slot) {
                    *val = i32::from_ne_bytes(field.default_value.to_ne_bytes());
                }
            }
            DbValueIndex::String(slot) => {
                if let Some(val) = row.string_values.get_mut(slot) {
                    *val = WolfString::default();
                }
            }
            DbValueIndex::Unassigned => {}
        }
    }
}

/// Position of `name` (when given) among `names`.
fn find_name<'a>(
    name: Option<&str>,
    mut names: impl Iterator<Item = &'a WolfString>,
) -> Option<usize> {
    let name = name?;
    names.position(|candidate| candidate.as_str() == name)
}

/// Row `index` of `data`, growing with default rows up to it.
fn row_mut<'a>(
    data: &'a mut Vec<DbDataEntry>,
    fields: &[wolf_parsers::DbFieldSchema],
    index: usize,
) -> Option<&'a mut DbDataEntry> {
    while data.len() <= index {
        let mut int_values = Vec::new();
        let mut string_values = Vec::new();
        for field in fields {
            match field.value_index {
                DbValueIndex::Int(slot) => {
                    if int_values.len() <= slot {
                        int_values.resize(slot + 1, 0);
                    }
                    int_values[slot] = i32::from_ne_bytes(field.default_value.to_ne_bytes());
                }
                DbValueIndex::String(slot) => {
                    if string_values.len() <= slot {
                        string_values.resize(slot + 1, WolfString::default());
                    }
                }
                DbValueIndex::Unassigned => {}
            }
        }
        data.push(DbDataEntry {
            name: WolfString::default(),
            int_values,
            string_values,
        });
    }
    data.get_mut(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_database;
    use pretty_assertions::assert_eq;

    fn at<'a>(type_name: &'a str, data: i32, field: &'a str) -> DbAddress<'a> {
        DbAddress {
            type_name: Some(type_name),
            type_index: 99,
            data_name: None,
            data_index: data,
            field_name: Some(field),
            field_index: 99,
        }
    }

    fn databases() -> Databases {
        Databases::new(Some(test_database()), Some(test_database()), None)
    }

    #[test]
    fn reads_cells_by_name_or_index() {
        let dbs = databases();
        let quantity = at("Owned Items", 1, "Owned Quantity");
        assert_eq!(dbs.get(DbKind::Variable, &quantity), Some(DbCell::Int(3)));
        let by_index = DbAddress {
            type_name: None,
            type_index: 0,
            field_name: None,
            field_index: 0,
            ..quantity
        };
        assert_eq!(dbs.get(DbKind::Variable, &by_index), Some(DbCell::Int(3)));
        let name = at("Items", 1, "Item Name");
        assert_eq!(
            dbs.get(DbKind::User, &name),
            Some(DbCell::Str("Herb".into()))
        );
        // Unknown names fall back to the index; missing cells are None.
        assert_eq!(dbs.get(DbKind::User, &at("Nope", 1, "Item Name")), None);
        assert_eq!(dbs.get(DbKind::System, &quantity), None, "not loaded");
        assert_eq!(dbs.get(DbKind::User, &at("Items", 2, "Item Name")), None);
    }

    #[test]
    fn variable_rows_grow_on_write() {
        let mut dbs = databases();
        let bread = at("Owned Items", 17, "Owned Quantity");
        // Past the 2 stored rows: the field default until written.
        assert_eq!(dbs.get(DbKind::Variable, &bread), Some(DbCell::Int(0)));
        assert!(dbs.set(DbKind::Variable, &bread, DbCell::Int(2)));
        assert_eq!(dbs.get(DbKind::Variable, &bread), Some(DbCell::Int(2)));
        assert_eq!(dbs.variable.as_ref().unwrap().types[0].data.len(), 18);
        // Not in the user database, nor past the limit, nor the wrong kind.
        assert!(!dbs.set(
            DbKind::User,
            &at("Items", 17, "Item Name"),
            DbCell::Str("x".into())
        ));
        let far = at("Owned Items", 10_000, "Owned Quantity");
        assert!(!dbs.set(DbKind::Variable, &far, DbCell::Int(1)));
        assert!(!dbs.set(DbKind::Variable, &bread, DbCell::Str("x".into())));
        let renamed = at("Items", 0, "Item Name");
        assert!(dbs.set(DbKind::User, &renamed, DbCell::Str("Stone".into())));
        assert_eq!(
            dbs.get(DbKind::User, &renamed),
            Some(DbCell::Str("Stone".into()))
        );
    }

    #[test]
    fn queries_counts() {
        let dbs = databases();
        let owned = |data: i32, field: i32| DbAddress {
            type_name: Some("Owned Items"),
            type_index: 0,
            data_name: None,
            data_index: data,
            field_name: None,
            field_index: field,
        };
        // Data -1: the rows; field -1: the fields, also when both are -1.
        assert_eq!(
            dbs.get(DbKind::Variable, &owned(-1, 0)),
            Some(DbCell::Int(2))
        );
        assert_eq!(
            dbs.get(DbKind::Variable, &owned(0, -1)),
            Some(DbCell::Int(1))
        );
        assert_eq!(
            dbs.get(DbKind::Variable, &owned(-1, -1)),
            Some(DbCell::Int(1))
        );
        // A type of -1 names no type.
        let no_type = DbAddress {
            type_name: None,
            type_index: -1,
            ..owned(-1, 0)
        };
        assert_eq!(dbs.get(DbKind::Variable, &no_type), None);
        // SysDataBase types 1..=3 (the sound lists) count 10 rows less.
        let system = Databases::new(None, None, Some(test_database()));
        let rows = |type_index| DbAddress {
            type_name: None,
            type_index,
            ..owned(-1, 0)
        };
        assert_eq!(system.get(DbKind::System, &rows(0)), Some(DbCell::Int(2)));
        assert_eq!(system.get(DbKind::System, &rows(1)), Some(DbCell::Int(0)));
    }

    #[test]
    fn resets_restore_defaults_and_loaded_rows() {
        let mut dbs = databases();
        assert_eq!(dbs.variable_rows, [2, 2]);
        let price = |dbs: &Databases, row| dbs.variable.as_ref().unwrap().types[1].get_int(row, 1);
        let name = |dbs: &Databases, row: usize| {
            dbs.variable.as_ref().unwrap().types[1]
                .get_string(row, 0)
                .map(str::to_owned)
        };
        // A row reset: numbers to their defaults (Price 5), strings empty.
        assert!(dbs.reset_variable_row(1, 1));
        assert_eq!(
            (price(&dbs, 1), name(&dbs, 1)),
            (Some(5), Some(String::new()))
        );
        assert_eq!(
            (price(&dbs, 0), name(&dbs, 0)),
            (Some(1), Some("Stone".into()))
        );
        // Rows past the stored ones are left alone; missing types fail.
        assert!(dbs.reset_variable_row(1, 2));
        assert_eq!(dbs.variable.as_ref().unwrap().types[1].data.len(), 2);
        assert!(!dbs.reset_variable_row(5, 0));

        // A type reset drops the rows grown since loading, and resets the
        // others.
        let owned = at("Owned Items", 6, "Owned Quantity");
        assert!(dbs.set(DbKind::Variable, &owned, DbCell::Int(4)));
        assert_eq!(dbs.variable.as_ref().unwrap().types[0].data.len(), 7);
        assert!(dbs.reset_variable_type(0));
        let owned_type = &dbs.variable.as_ref().unwrap().types[0];
        assert_eq!(owned_type.data.len(), 2);
        assert_eq!(
            (owned_type.get_int(0, 0), owned_type.get_int(1, 0)),
            (Some(0), Some(0))
        );
        assert!(!dbs.reset_variable_type(2));

        // A type that lost rows gets them back, with the defaults.
        dbs.variable.as_mut().unwrap().types[1].data.truncate(1);
        assert!(dbs.reset_variable_type(1));
        assert_eq!((price(&dbs, 0), price(&dbs, 1)), (Some(5), Some(5)));
    }
}
