//! The three game databases at runtime, read and written by command 250.

use crate::audio::{MAP_SETTINGS_TYPE, system_cell};
pub use crate::database_index::LoadedDatabase;
use crate::database_index::{INDEXED_MIN_LEN, NameList, walk};
use crate::interpreter::parse_leading_int;
use crate::xy_array::XyArrayStore;
use wolf_parsers::database::{FIELD_INT_BASE, FIELD_STRING_BASE};
use wolf_parsers::{
    DbDataEntry, DbRawDataRow, DbType, DbTypeDat, DbValueIndex, WolfDatabase, WolfString,
};

/// Map settings field holding the loop setting (`Loop: 1 Horz/2 Vert/3 Both`).
const MAP_LOOP_FIELD: i32 = 3;

/// Whether map `map_id` wraps on its x / y axis: its "Map Settings" row's
/// loop field, 1 for x, 2 for y, 3 for both, anything else for neither
/// (Game.exe's map loader, spec 20.1).
pub fn map_loop(databases: &Databases, map_id: u32) -> (bool, bool) {
    let Ok(row) = i32::try_from(map_id) else {
        return (false, false);
    };
    match system_cell(databases, MAP_SETTINGS_TYPE, row, MAP_LOOP_FIELD) {
        Some(DbCell::Int(1)) => (true, false),
        Some(DbCell::Int(2)) => (false, true),
        Some(DbCell::Int(3)) => (true, true),
        _ => (false, false),
    }
}

/// A value slot as the `u32` an index info adds to its base.
fn slot_info(slot: usize) -> u32 {
    u32::try_from(slot).unwrap_or(u32::MAX)
}

/// Rows a variable database type can grow to on write. The Sample Game's
/// inventory type ("┣ Owned Items") stores 10 rows while its items reach
/// ID 20 (the Dungeon Key is 19), and its item events reject IDs only above
/// 9999 ("An abnormal Item ID is specified!"). So rows past the stored
/// ones read as field defaults and are created when written, up to this
/// count. Provisional: not confirmed in Game.exe.
pub const VARIABLE_DB_MAX_ROWS: usize = 10_000;

/// Name source values of a type (`DbType::name_source`).
const NAME_SOURCE_STORED: u32 = 0;
const NAME_SOURCE_FIRST_STRING: u32 = 1;
const NAME_SOURCE_TYPE_ABOVE: u32 = 2;
/// `10000 + t`, `20000 + t`, `30000 + t` borrow the names of type `t` of the
/// system, user, changeable database.
const NAME_SOURCE_BORROW_STEP: u32 = 10_000;
const NAME_SOURCE_BORROW_FIRST: u32 = NAME_SOURCE_BORROW_STEP;
const NAME_SOURCE_BORROW_LAST: u32 = 4 * NAME_SOURCE_BORROW_STEP - 1;
/// A chain of borrows longer than this gives no name.
const NAME_BORROW_DEPTH_LIMIT: u32 = 10;

/// A data or field index of `-1` in a read: the type's row or field count.
const DB_COUNT: i32 = -1;
/// Field `-3` reads the data row's name, data `-3` the type's name.
const DB_NAME: i32 = -3;
/// `SysDataBase` types BGM, BGS and SE lists, whose row count reads 10
/// less.
const SYSTEM_SOUND_LISTS: std::ops::RangeInclusive<usize> = 1..=3;
const SYSTEM_SOUND_LIST_RESERVED_ROWS: usize = 10;

/// Which database a command addresses: bits 8..12 of 250's flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbKind {
    /// `CDataBase`, the variable database (code 0, and code 3 the
    /// "changeable database" flag of the extended database commands).
    Variable,
    /// `SysDataBase` (code 1).
    System,
    /// `DataBase`, the user database (code 2).
    User,
}

impl DbKind {
    /// Returns the database kind a command's code names, or `None` for an unknown code.
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 | 3 => Self::Variable,
            1 => Self::System,
            2 => Self::User,
            _ => return None,
        })
    }
}

/// A database cell's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbCell {
    /// An integer cell.
    Int(i32),
    /// A string cell.
    Str(String),
}

/// What command 250's read of the special index `-3` (`DB_NAME`) gives
/// ([`Databases::name_read`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameRead {
    /// The index of the type, row or field: the part is addressed by name
    /// (flag bits 16, 17, 18), and the destination is a number.
    Index(i32),
    /// The name of the type, row or field: the part is addressed by index,
    /// and the destination is a string.
    Name(String),
    /// The type, row or field is not there: nothing is written.
    Missing,
}

/// A cell address: type, data (row) and field, each by name or by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbAddress<'a> {
    /// The type's name, when addressed by name.
    pub type_name: Option<&'a str>,
    /// The type's index, used when no name is given.
    pub type_index: i32,
    /// The data (row) name, when addressed by name.
    pub data_name: Option<&'a str>,
    /// The data (row) index, used when no name is given.
    pub data_index: i32,
    /// The field's name, when addressed by name.
    pub field_name: Option<&'a str>,
    /// The field's index, used when no name is given.
    pub field_index: i32,
}

/// Why a save's changeable database could not replace the engine's: the
/// schemas disagree ([`Databases::restore_variable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdbMismatch {
    /// The engine has no variable database.
    NoDatabase,
    /// The save has another number of types.
    TypeCount {
        /// Number of types in the engine's database.
        engine: usize,
        /// Number of types in the save's database.
        save: usize,
    },
    /// A type has another number of fields.
    FieldCount {
        /// Index of the type whose field count differs.
        type_index: usize,
        /// Number of fields the engine's type has.
        engine: usize,
        /// Number of fields the save's type has.
        save: usize,
    },
    /// A field's value slot (number or string, and which) differs.
    ValueSlot {
        /// Index of the type holding the field.
        type_index: usize,
        /// Index of the field whose value slot differs.
        field: usize,
    },
}

/// The index of the system database type that sizes variable bank 0; the
/// nine types after it size banks 1 to 9.
const FIRST_BANK_TYPE: usize = 14;

/// The user, variable and system databases, each absent when not loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Databases {
    /// The user database (`DataBase`).
    pub user: Option<LoadedDatabase>,
    /// The variable database (`CDataBase`).
    pub variable: Option<LoadedDatabase>,
    /// The system database (`SysDataBase`).
    pub system: Option<LoadedDatabase>,
    /// Rows of each variable database type as loaded, which a type reset
    /// restores.
    pub variable_rows: Vec<usize>,
    /// The XY arrays (`\xy[..]`, `\xyN[..]`, `/XY=`, `/XYN=`); not saved.
    pub xy_arrays: XyArrayStore,
    /// The types a game makes up as it runs, found by name ([`DynamicTypes`]);
    /// not saved.
    pub dynamic: DynamicTypes,
}

impl Databases {
    /// The user, variable and system databases become `boot`'s again, as a load reads them
    /// from the game's files before the save goes over them. The XY arrays and the dynamic
    /// types stay.
    pub fn reload_files(&mut self, boot: &Databases) {
        self.user.clone_from(&boot.user);
        self.variable.clone_from(&boot.variable);
        self.system.clone_from(&boot.system);
        self.variable_rows.clone_from(&boot.variable_rows);
    }
}

/// Most data rows and fields a [`DynamicTypes`] type grows to.
const DYNAMIC_MAX_ROWS: usize = 100_000;
const DYNAMIC_MAX_FIELDS: usize = 4_096;

/// The database commands' fourth kind (flags `0x300`): types a game names and
/// fills as it runs, which no database file holds. A write makes the type, the
/// row and the field it names (new cells are 0); a data of `-2` drops the
/// type, a field of `-2` empties the row.
///
/// Inferred from the fake-desktop fixture, which keeps its window and page
/// state in types such as "temporary variables" and "content pictures" that
/// none of the three databases has; Game.exe's code for this kind was not
/// confirmed. Not saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DynamicTypes {
    types: std::collections::BTreeMap<String, Vec<Vec<DbCell>>>,
}

impl DynamicTypes {
    /// The cell, `None` when the type, row or field was never written.
    pub fn get(&self, name: &str, row: i32, field: i32) -> Option<DbCell> {
        let (row, field) = (usize::try_from(row).ok()?, usize::try_from(field).ok()?);
        self.types.get(name)?.get(row)?.get(field).cloned()
    }

    /// Writes `cell`, making the type, row and field first. False for a
    /// negative or too large place.
    pub fn set(&mut self, name: &str, row: i32, field: i32, cell: DbCell) -> bool {
        let (Ok(row), Ok(field)) = (usize::try_from(row), usize::try_from(field)) else {
            return false;
        };
        if row >= DYNAMIC_MAX_ROWS || field >= DYNAMIC_MAX_FIELDS {
            return false;
        }
        let rows = self.types.entry(name.to_owned()).or_default();
        if rows.len() <= row {
            rows.resize_with(row.saturating_add(1), Vec::new);
        }
        let Some(cells) = rows.get_mut(row) else {
            return false;
        };
        if cells.len() <= field {
            cells.resize(field.saturating_add(1), DbCell::Int(0));
        }
        let Some(slot) = cells.get_mut(field) else {
            return false;
        };
        *slot = cell;
        true
    }

    /// Drops the type.
    pub fn reset_type(&mut self, name: &str) {
        self.types.remove(name);
    }

    /// Empties one row of the type.
    pub fn reset_row(&mut self, name: &str, row: i32) {
        let Ok(row) = usize::try_from(row) else {
            return;
        };
        if let Some(cells) = self.types.get_mut(name).and_then(|rows| rows.get_mut(row)) {
            cells.clear();
        }
    }

    /// Number of rows of the type, `None` when it does not exist.
    pub fn row_count(&self, name: &str) -> Option<usize> {
        self.types.get(name).map(Vec::len)
    }

    /// Applies `edit` to the rows of the type, `at` being the row it starts
    /// at; `key` is the field a [`DynamicEdit::Sort`] orders by (a missing
    /// cell sorts as 0). An insert, copy or sort makes the type; a delete of a
    /// missing type does nothing.
    pub fn edit_rows(&mut self, name: &str, at: usize, edit: DynamicEdit, key: usize) {
        if !edit.needs_type(self.types.contains_key(name)) {
            return;
        }
        let rows = self.types.entry(name.to_owned()).or_default();
        let cell_at = |cells: &Vec<DbCell>| cells.get(key).cloned().unwrap_or(DbCell::Int(0));
        edit.apply(rows, at, Vec::new(), |a, b| {
            compare_cells(&cell_at(a), &cell_at(b))
        });
    }

    /// Applies `edit` to the cells of `row`, `at` being the field it starts
    /// at (a [`DynamicEdit::Sort`] orders the cells by value). New cells are
    /// `0`; an insert, copy or sort makes the type and the row.
    pub fn edit_cells(&mut self, name: &str, row: usize, at: usize, edit: DynamicEdit) {
        if row >= DYNAMIC_EDIT_CAP {
            return;
        }
        let exists = self.types.get(name).is_some_and(|rows| row < rows.len());
        if !edit.needs_type(exists) {
            return;
        }
        let rows = self.types.entry(name.to_owned()).or_default();
        if rows.len() <= row {
            rows.resize_with(row.saturating_add(1), Vec::new);
        }
        if let Some(cells) = rows.get_mut(row) {
            edit.apply(cells, at, DbCell::Int(0), compare_cells);
        }
    }
}

/// Most rows (or fields of a row) command 257 grows a [`DynamicTypes`] type to.
pub const DYNAMIC_EDIT_CAP: usize = 10_000;

/// One command 257 change to the rows of a [`DynamicTypes`] type, or to the
/// cells of one of its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicEdit {
    /// Inserts this many empty items at the start place (appending past the
    /// end), up to [`DYNAMIC_EDIT_CAP`] items in all.
    Insert(usize),
    /// Removes up to this many items from the start place.
    Delete(usize),
    /// Copies the item at this place over the item at the start place, the
    /// list growing to hold both.
    Copy(usize),
    /// Sorts `count` items from the start place, the list growing to hold
    /// them.
    Sort {
        /// How many items.
        count: usize,
        /// Largest first.
        descending: bool,
    },
}

impl DynamicEdit {
    /// Whether the edit goes ahead: only a delete needs the list to exist.
    fn needs_type(self, exists: bool) -> bool {
        exists || !matches!(self, Self::Delete(_))
    }

    /// Does the edit on `items`; `fill` makes the new items.
    fn apply<T: Clone>(
        self,
        items: &mut Vec<T>,
        at: usize,
        fill: T,
        cmp: impl Fn(&T, &T) -> std::cmp::Ordering,
    ) {
        match self {
            Self::Insert(count) => {
                let at = at.min(items.len());
                let room = DYNAMIC_EDIT_CAP.saturating_sub(items.len());
                items.splice(at..at, std::iter::repeat_n(fill, count.min(room)));
            }
            Self::Delete(count) => {
                let end = at.saturating_add(count).min(items.len());
                if at < end {
                    items.drain(at..end);
                }
            }
            Self::Copy(source) => {
                let last = at.max(source);
                if last >= DYNAMIC_EDIT_CAP {
                    return;
                }
                if items.len() <= last {
                    items.resize(last.saturating_add(1), fill);
                }
                if let Some(copied) = items.get(source).cloned()
                    && let Some(slot) = items.get_mut(at)
                {
                    *slot = copied;
                }
            }
            Self::Sort { count, descending } => {
                let end = at.saturating_add(count);
                if count <= 1 || end > DYNAMIC_EDIT_CAP {
                    return;
                }
                if items.len() < end {
                    items.resize(end, fill);
                }
                if let Some(span) = items.get_mut(at..end) {
                    span.sort_by(|a, b| if descending { cmp(b, a) } else { cmp(a, b) });
                }
            }
        }
    }
}

/// Whether `saved` field infos cover every field of `ty` that holds a value: all of them, or a
/// first part of them when the rest have no value slot.
fn holds_fields(ty: &DbType, saved: usize) -> bool {
    ty.fields.get(saved..).is_some_and(|rest| {
        rest.iter()
            .all(|field| field.value_index == DbValueIndex::Unassigned)
    })
}

/// Numbers by value, strings by text, a number before a string.
fn compare_cells(a: &DbCell, b: &DbCell) -> std::cmp::Ordering {
    match (a, b) {
        (DbCell::Int(a), DbCell::Int(b)) => a.cmp(b),
        (DbCell::Str(a), DbCell::Str(b)) => a.cmp(b),
        (DbCell::Int(_), DbCell::Str(_)) => std::cmp::Ordering::Less,
        (DbCell::Str(_), DbCell::Int(_)) => std::cmp::Ordering::Greater,
    }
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
            user: user.map(LoadedDatabase::from),
            variable: variable.map(LoadedDatabase::from),
            system: system.map(LoadedDatabase::from),
            variable_rows,
            xy_arrays: XyArrayStore::default(),
            dynamic: DynamicTypes::default(),
        }
    }

    /// Whether the variable database has a type called `name`.
    pub fn variable_has_type(&self, name: &str) -> bool {
        self.variable
            .as_ref()
            .is_some_and(|db| db.types.iter().any(|t| t.name.as_str() == name))
    }

    /// The capacities the system database declares for the ten variable
    /// banks: the data rows of its types 14 to 23, at least 1 each (a type it
    /// lacks counts as 1). `None` without a system database. A fresh save is
    /// sized by them.
    pub fn bank_capacities(&self) -> Option<[usize; 10]> {
        let database = self.system.as_ref()?;
        Some(std::array::from_fn(|bank| {
            database
                .types
                .get(FIRST_BANK_TYPE.saturating_add(bank))
                .map_or(1, |ty| ty.data.len().max(1))
        }))
    }

    /// Replaces the values of the variable database (CDB) with `saved`, the
    /// records of a Game.exe save, as a load does: the save's row count wins
    /// (a type can hold more or fewer rows than `CDataBase.dat`), and a
    /// row keeps its name when the engine has a row there. Nothing changes
    /// unless the save has the engine's types, each with its fields and
    /// their value slots, and the engine has a variable database. A saved
    /// type may stop short of the engine's fields when the ones it leaves out
    /// hold no value slot (the project declares them, the `.dat` does not).
    pub fn restore_variable(&mut self, saved: &[DbTypeDat]) -> Result<(), CdbMismatch> {
        let database = self.variable.as_mut().ok_or(CdbMismatch::NoDatabase)?;
        if database.types.len() != saved.len() {
            return Err(CdbMismatch::TypeCount {
                engine: database.types.len(),
                save: saved.len(),
            });
        }
        for (type_index, (engine, record)) in database.types.iter().zip(saved).enumerate() {
            if !holds_fields(engine, record.index_infos.len()) {
                return Err(CdbMismatch::FieldCount {
                    type_index,
                    engine: engine.fields.len(),
                    save: record.index_infos.len(),
                });
            }
            let slots = engine.fields.iter().zip(&record.index_infos);
            for (field, (schema, &info)) in slots.enumerate() {
                if schema.value_index != DbValueIndex::from_index_info(info) {
                    return Err(CdbMismatch::ValueSlot { type_index, field });
                }
            }
        }
        for (engine, record) in database.types.iter_mut().zip(saved) {
            let mut names = std::mem::take(&mut engine.data).into_iter().map(|d| d.name);
            engine.data = record
                .rows
                .iter()
                .map(|row| DbDataEntry {
                    name: names.next().unwrap_or_default(),
                    int_values: row.int_values.clone(),
                    string_values: row.string_values.clone(),
                })
                .collect();
        }
        Ok(())
    }

    /// The variable database (CDB) as the records a save holds, one per type,
    /// with the `.dat`'s unknown value and index infos
    /// ([`Self::restore_variable`] reads the same shape); `None` without a
    /// variable database. A type that did not come from a `.dat` has its
    /// infos derived from its fields' value slots.
    pub fn variable_records(&self) -> Option<Vec<DbTypeDat>> {
        let database = self.variable.as_ref()?;
        Some(
            database
                .types
                .iter()
                .map(|ty| {
                    let index_infos = if holds_fields(ty, ty.index_infos.len()) {
                        ty.index_infos.clone()
                    } else {
                        ty.fields
                            .iter()
                            .map(|field| match field.value_index {
                                DbValueIndex::Int(slot) => {
                                    FIELD_INT_BASE.saturating_add(slot_info(slot))
                                }
                                DbValueIndex::String(slot) => {
                                    FIELD_STRING_BASE.saturating_add(slot_info(slot))
                                }
                                DbValueIndex::Unassigned => 0,
                            })
                            .collect()
                    };
                    DbTypeDat {
                        name_source: ty.name_source,
                        fields_size: u32::try_from(index_infos.len()).unwrap_or(u32::MAX),
                        index_infos,
                        rows: ty
                            .data
                            .iter()
                            .map(|row| DbRawDataRow {
                                int_values: row.int_values.clone(),
                                string_values: row.string_values.clone(),
                            })
                            .collect(),
                    }
                })
                .collect(),
        )
    }

    fn database(&self, kind: DbKind) -> Option<&WolfDatabase> {
        self.loaded(kind).map(|db| &**db)
    }

    fn loaded(&self, kind: DbKind) -> Option<&LoadedDatabase> {
        match kind {
            DbKind::Variable => self.variable.as_ref(),
            DbKind::System => self.system.as_ref(),
            DbKind::User => self.user.as_ref(),
        }
    }

    /// `kind`'s database to change; the borrow restamps it, so its names are looked up afresh.
    fn database_mut(&mut self, kind: DbKind) -> Option<&mut WolfDatabase> {
        self.loaded_mut(kind).map(|db| &mut **db)
    }

    fn loaded_mut(&mut self, kind: DbKind) -> Option<&mut LoadedDatabase> {
        match kind {
            DbKind::Variable => self.variable.as_mut(),
            DbKind::System => self.system.as_mut(),
            DbKind::User => self.user.as_mut(),
        }
    }

    /// The stamps of the user, variable and system databases (0 for one not loaded): what a
    /// kept name lookup was answered under.
    fn stamps(&self) -> [u64; 3] {
        [&self.user, &self.variable, &self.system].map(|db| db.as_ref().map_or(0, |db| db.stamp()))
    }

    /// The first type of `kind` named `name`, as a walk of the type names finds it.
    fn find_type(&self, kind: DbKind, name: Option<&str>) -> Option<usize> {
        let name = name?;
        let db = self.loaded(kind)?;
        if db.types.len() < INDEXED_MIN_LEN {
            return walk(name, db.types.iter().map(|t| &t.name));
        }
        db.names().find(self.stamps(), NameList::Types, name, || {
            db.types.iter().map(|t| t.name.as_str())
        })
    }

    /// The first field of type `type_index` (`db_type`) of `kind` named `name`, as a walk of
    /// the field names finds it.
    fn find_field(
        &self,
        kind: DbKind,
        type_index: usize,
        db_type: &DbType,
        name: Option<&str>,
    ) -> Option<usize> {
        let name = name?;
        if db_type.fields.len() < INDEXED_MIN_LEN {
            return walk(name, db_type.fields.iter().map(|f| &f.name));
        }
        let db = self.loaded(kind)?;
        db.names()
            .find(self.stamps(), NameList::Fields(type_index), name, || {
                db_type.fields.iter().map(|f| f.name.as_str())
            })
    }

    /// The number of types in `kind` (0 without the database).
    pub fn type_count(&self, kind: DbKind) -> usize {
        self.database(kind).map_or(0, |db| db.types.len())
    }

    /// The name of type `type_index` in `kind` (the 1-part `\udb[A]` value code); `None` for a
    /// type that is not there.
    pub fn type_name(&self, kind: DbKind, type_index: usize) -> Option<String> {
        Some(
            self.database(kind)?
                .types
                .get(type_index)?
                .name
                .as_str()
                .to_owned(),
        )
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
        let type_index = self
            .find_type(kind, address.type_name)
            .or_else(|| index(address.type_index))?;
        let db_type = database.types.get(type_index)?;
        let (data_index, field_index) = self.locate_cell(kind, type_index, db_type, address)?;
        Some((type_index, data_index, field_index))
    }

    /// `(data, field)` indices of `address` within the already located
    /// `db_type` (index `type_index`), `None` when either is out of range.
    fn locate_cell(
        &self,
        kind: DbKind,
        type_index: usize,
        db_type: &DbType,
        address: &DbAddress<'_>,
    ) -> Option<(usize, usize)> {
        let index = |raw: i32| usize::try_from(raw).ok();
        let data_index = self
            .find_row(kind, type_index, address.data_name)
            .or_else(|| index(address.data_index))?;
        let field_index = self
            .find_field(kind, type_index, db_type, address.field_name)
            .or_else(|| index(address.field_index))?;
        let row_limit = match kind {
            DbKind::Variable => VARIABLE_DB_MAX_ROWS.max(db_type.data.len()),
            DbKind::System | DbKind::User => db_type.data.len(),
        };
        (data_index < row_limit && field_index < db_type.fields.len())
            .then_some((data_index, field_index))
    }

    /// The cell at `address`, or `None` when it does not exist.
    ///
    /// A field of `-1` reads the type's field count, else a
    /// data of `-1` its row count (`SysDataBase` types 1..=3,
    /// the BGM / BGS / SE lists, 10 rows less), as command 250's reads do.
    /// A type of `-1` names no
    /// type: Game.exe shows an error.
    ///
    /// The special index `-3` reads a name, as a string; both together read
    /// the type's index, as a number: a field of `-3` the
    /// data row's name and a data of `-3` the name of the field when one is
    /// given, else the type's name (the v2 game's
    /// CE 5 and CE 21 read an item name with `[1, 1600000, -3, ..]`).
    /// A name given for the part wins over the index, as it does for a cell.
    /// The field name read of `-2` is not decoded: the spec's form names no
    /// field to read.
    pub fn get(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<DbCell> {
        let database = self.database(kind)?;
        let index = |raw: i32| usize::try_from(raw).ok();
        let type_index = self
            .find_type(kind, address.type_name)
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
        let name = |name: &WolfString| Some(DbCell::Str(name.as_str().to_owned()));
        // Data and field both -3: the type's index, as a number.
        if address.data_index == DB_NAME
            && address.field_index == DB_NAME
            && address.data_name.is_none()
            && address.field_name.is_none()
        {
            return Some(DbCell::Int(i32::try_from(type_index).unwrap_or(0)));
        }
        if address.data_index == DB_NAME && address.data_name.is_none() {
            // A field that is there names itself (command 250 reading the
            // field names of a type); the other fields read the type's name.
            if let Ok(field) = usize::try_from(address.field_index)
                && address.field_name.is_none()
            {
                return self.field_name(kind, type_index, field).map(DbCell::Str);
            }
            return name(&db_type.name);
        }
        if address.field_index == DB_NAME && address.field_name.is_none() {
            let data_index = self
                .find_row(kind, type_index, address.data_name)
                .or_else(|| index(address.data_index))?;
            let row_name = self.data_name(kind, type_index, data_index)?;
            return Some(DbCell::Str(row_name));
        }
        let (d, f) = self.locate_cell(kind, type_index, db_type, address)?;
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

    /// The name of row `data_index` of type `type_index` in `kind`, its
    /// `\d[X]` macros read as the row's index plus `X`; `None` for a row
    /// that is not there.
    pub fn data_name(&self, kind: DbKind, type_index: usize, data_index: usize) -> Option<String> {
        self.database(kind)?
            .types
            .get(type_index)?
            .data
            .get(data_index)?;
        Some(expand_index_macro(
            self.resolved_row_name(kind, type_index, data_index, 0),
            data_index,
        ))
    }

    /// The name row `row` of type `type_index` in `kind` has, by the type's
    /// name source (Game.exe's row-name getter): 0 the stored name; 1 the
    /// row's first string value, as it is now (the memo list items of a game
    /// keep their titles there); 2 the name of the same row of the nearest
    /// type above whose source is not 2; `10000 + t`, `20000 + t`,
    /// `30000 + t` the name of that row of type `t` of the system, user,
    /// changeable database. Anything else, a missing type or row, a borrow
    /// from a type with the same source and a chain of ten borrows give an
    /// empty name.
    fn resolved_row_name(&self, kind: DbKind, type_index: usize, row: usize, depth: u32) -> &str {
        let Some(db_type) = self
            .database(kind)
            .and_then(|database| database.types.get(type_index))
        else {
            return "";
        };
        let Some(entry) = db_type.data.get(row) else {
            return "";
        };
        match db_type.name_source {
            NAME_SOURCE_STORED => entry.name.as_str(),
            NAME_SOURCE_FIRST_STRING => entry.string_values.first().map_or("", WolfString::as_str),
            NAME_SOURCE_TYPE_ABOVE => {
                // The walk ends at a type whose source is not 2 or runs off the
                // first type. Game.exe restarts the borrow count here; keeping it
                // makes a malformed chain end instead of recursing for ever.
                let above = self.database(kind).and_then(|database| {
                    database
                        .types
                        .get(..type_index)?
                        .iter()
                        .rposition(|t| t.name_source != NAME_SOURCE_TYPE_ABOVE)
                });
                above.map_or("", |above| self.resolved_row_name(kind, above, row, depth))
            }
            source @ NAME_SOURCE_BORROW_FIRST..=NAME_SOURCE_BORROW_LAST => {
                let other = match source / NAME_SOURCE_BORROW_STEP {
                    1 => DbKind::System,
                    2 => DbKind::User,
                    _ => DbKind::Variable,
                };
                let Ok(other_type) = usize::try_from(source % NAME_SOURCE_BORROW_STEP) else {
                    return "";
                };
                let same_source = self
                    .database(other)
                    .and_then(|database| database.types.get(other_type))
                    .is_none_or(|t| t.name_source == source);
                if same_source || depth >= NAME_BORROW_DEPTH_LIMIT {
                    return "";
                }
                self.resolved_row_name(other, other_type, row, depth.saturating_add(1))
            }
            _ => "",
        }
    }

    /// Gives row `data_index` of type `type_index` in `kind` the name `name`
    /// (a CSV load's `<<!--DATANAME--!>>` cell). False when the row is not
    /// there.
    pub fn set_data_name(
        &mut self,
        kind: DbKind,
        type_index: usize,
        data_index: usize,
        name: &str,
    ) -> bool {
        self.database_mut(kind)
            .and_then(|db| db.types.get_mut(type_index))
            .and_then(|db_type| db_type.data.get_mut(data_index))
            .map(|row| row.name = WolfString::new(name.to_owned()))
            .is_some()
    }

    /// The name of field `field` of type `type_index` in `kind`, its `\d[X]`
    /// macros read as the field's column plus `X`; `None` for a field that
    /// is not there.
    pub fn field_name(&self, kind: DbKind, type_index: usize, field: usize) -> Option<String> {
        let db_type = self.database(kind)?.types.get(type_index)?;
        let name = db_type.fields.get(field)?.name.as_str();
        Some(expand_index_macro(name, field))
    }

    /// The index of `address`'s type in `kind`: its name when given and
    /// found, else its index.
    pub fn type_index(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<usize> {
        self.database(kind)?;
        self.find_type(kind, address.type_name)
            .or_else(|| usize::try_from(address.type_index).ok())
    }

    /// The index of `address`'s data (row) in `kind`: its name when given
    /// and found, else its index.
    pub fn data_index(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<usize> {
        let type_index = self.type_index(kind, address)?;
        self.database(kind)?.types.get(type_index)?;
        self.find_row(kind, type_index, address.data_name)
            .or_else(|| usize::try_from(address.data_index).ok())
    }

    /// The index of the field of type `type_index` in `kind` that `name`
    /// (when given) names; `None` without a name or without such a field.
    pub fn field_index(
        &self,
        kind: DbKind,
        type_index: usize,
        name: Option<&str>,
    ) -> Option<usize> {
        let db_type = self.database(kind)?.types.get(type_index)?;
        self.find_field(kind, type_index, db_type, name)
    }

    /// Command 250's read with `-3` (`DB_NAME`) in the data or the field,
    /// where the by-name flag of the part read decides what is
    /// given:
    ///
    /// - data and field both `-3`: the type; its index when the type is
    ///   addressed by name, else its name;
    /// - field `-3`: the data row; its index when the row is addressed by
    ///   name (a name no row has reads [`NameRead::Missing`]), else its name;
    /// - data `-3`: the field; its index when the field is addressed by
    ///   name (likewise), else its name.
    ///
    /// `None` when `address` is not such a read, or is one [`Self::get`]
    /// answers differently (a count with `-1`, the type's name with a
    /// negative field): the caller reads the cell instead.
    pub fn name_read(&self, kind: DbKind, address: &DbAddress<'_>) -> Option<NameRead> {
        let counts = (address.field_index == DB_COUNT && address.field_name.is_none())
            || (address.data_index == DB_COUNT && address.data_name.is_none());
        let data_sentinel = address.data_index == DB_NAME && address.data_name.is_none();
        let field_sentinel = address.field_index == DB_NAME && address.field_name.is_none();
        if counts || !(data_sentinel || field_sentinel) {
            return None;
        }
        let index = |n: usize| NameRead::Index(i32::try_from(n).unwrap_or(i32::MAX));
        let Some(type_index) = self.type_index(kind, address) else {
            return Some(NameRead::Missing);
        };
        let Some(db_type) = self
            .database(kind)
            .and_then(|database| database.types.get(type_index))
        else {
            return Some(NameRead::Missing);
        };
        let named = |found: Option<usize>| found.map_or(NameRead::Missing, index);
        let called = |found: Option<String>| found.map_or(NameRead::Missing, NameRead::Name);
        Some(match (data_sentinel, field_sentinel) {
            (true, true) if address.type_name.is_some() => index(type_index),
            (true, true) => NameRead::Name(db_type.name.as_str().to_owned()),
            (false, true) if address.data_name.is_some() => {
                named(self.find_row(kind, type_index, address.data_name))
            }
            (false, true) => called(
                usize::try_from(address.data_index)
                    .ok()
                    .and_then(|row| self.data_name(kind, type_index, row)),
            ),
            (true, false) if address.field_name.is_some() => {
                named(self.field_index(kind, type_index, address.field_name))
            }
            (true, false) => match usize::try_from(address.field_index) {
                Ok(field) => called(self.field_name(kind, type_index, field)),
                // A field that is no index and no name: `get` reads the
                // type's name.
                Err(_) => return None,
            },
            (false, false) => return None,
        })
    }

    /// The first row of type `type_index` whose resolved name (see
    /// [`Self::resolved_row_name`]) is `name`. Game.exe builds its name-to-row
    /// map from the same getter after a database load; this reads the names as
    /// they are now.
    ///
    /// A long type's names are kept by name ([`crate::database_index`]), the first row of each
    /// name answering, until a database changes.
    fn find_row(&self, kind: DbKind, type_index: usize, name: Option<&str>) -> Option<usize> {
        let name = name?;
        let db = self.loaded(kind)?;
        let rows = db.types.get(type_index)?.data.len();
        let resolved = move |row| self.resolved_row_name(kind, type_index, row, 0);
        if rows < INDEXED_MIN_LEN {
            return (0..rows).find(|&row| resolved(row) == name);
        }
        db.names()
            .find(self.stamps(), NameList::Rows(type_index), name, || {
                (0..rows).map(resolved)
            })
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
    /// `type_index` of the variable database gets its field defaults.
    /// A row past the last is left alone without a word
    /// (the Sample Game's CE 144 resets enemy slots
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

    /// The number of rows of type `type_index` in `kind`.
    pub fn row_count(&self, kind: DbKind, type_index: usize) -> Option<usize> {
        Some(self.database(kind)?.types.get(type_index)?.data.len())
    }

    /// Inserts `count` default rows at row `at` of type `type_index` in
    /// `kind` (an `at` past the last row appends). False when there is no
    /// such type.
    pub fn insert_rows(
        &mut self,
        kind: DbKind,
        type_index: usize,
        at: usize,
        count: usize,
    ) -> bool {
        let Some(db_type) = self
            .database_mut(kind)
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        let at = at.min(db_type.data.len());
        let blank = blank_row(&db_type.fields);
        db_type
            .data
            .splice(at..at, std::iter::repeat_n(blank, count));
        true
    }

    /// Removes up to `count` rows from row `from` of type `type_index` in
    /// `kind`; rows past the last are not there to remove. False when there
    /// is no such type.
    pub fn remove_rows(
        &mut self,
        kind: DbKind,
        type_index: usize,
        from: usize,
        count: usize,
    ) -> bool {
        let Some(db_type) = self
            .database_mut(kind)
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        let from = from.min(db_type.data.len());
        let to = from.saturating_add(count).min(db_type.data.len());
        db_type.data.drain(from..to);
        true
    }

    /// Copies every value (not the name) of row `from` over row `to` of type `type_index`
    /// in `kind`; a `to` past the last row grows the type with default rows
    /// first. False when the type or the source row is not there.
    pub fn copy_row(&mut self, kind: DbKind, type_index: usize, from: usize, to: usize) -> bool {
        let Some(db_type) = self
            .database_mut(kind)
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        let Some(source) = db_type.data.get(from).cloned() else {
            return false;
        };
        if to >= VARIABLE_DB_MAX_ROWS {
            return false;
        }
        while db_type.data.len() <= to {
            db_type.data.push(blank_row(&db_type.fields));
        }
        let Some(target) = db_type.data.get_mut(to) else {
            return false;
        };
        let name = target.name.clone();
        *target = DbDataEntry { name, ..source };
        true
    }

    /// Sorts up to `count` rows from row `start_row` of type `type_index` in
    /// `kind` by field `column` (command 252 action 3, as confirmed in Game.exe):
    /// numbers by value, strings by their UTF-8 bytes, ascending or
    /// `descending`. Whole rows move, names included; equal keys keep their
    /// order. A `count` past the last row sorts what is there; fewer than two
    /// rows, or a start past the last row, is a valid no-op. False when the
    /// type or the column does not exist.
    pub fn sort_rows(
        &mut self,
        kind: DbKind,
        type_index: usize,
        start_row: usize,
        count: usize,
        column: usize,
        descending: bool,
    ) -> bool {
        let Some(db_type) = self
            .database_mut(kind)
            .and_then(|db| db.types.get_mut(type_index))
        else {
            return false;
        };
        let Some(value_index) = db_type.fields.get(column).map(|f| f.value_index) else {
            return false;
        };
        let total = db_type.data.len();
        let end = start_row.saturating_add(count).min(total);
        if start_row >= total || end.saturating_sub(start_row) <= 1 {
            return true;
        }
        let Some(rows) = db_type.data.get_mut(start_row..end) else {
            return true;
        };
        let order = |ordering: std::cmp::Ordering| {
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        };
        match value_index {
            DbValueIndex::Int(slot) => {
                rows.sort_by(|a, b| order(a.int_values.get(slot).cmp(&b.int_values.get(slot))));
            }
            DbValueIndex::String(slot) => {
                rows.sort_by(|a, b| order(string_key(a, slot).cmp(&string_key(b, slot))));
            }
            DbValueIndex::Unassigned => {}
        }
        true
    }

    /// Stores `cell` at `address`; false (and nothing changes) when the cell
    /// does not exist or holds the other kind of value.
    pub fn set(&mut self, kind: DbKind, address: &DbAddress<'_>, cell: DbCell) -> bool {
        let Some((t, d, f)) = self.locate(kind, address) else {
            return false;
        };
        // A value write leaves the names alone, so the database keeps its stamp (and its name
        // lookups) unless the write adds rows or changes a first string, which a type whose
        // names are its first strings reads (name source 1, also through a borrow).
        let Some(db) = self.loaded_mut(kind) else {
            return false;
        };
        let Some(db_type) = db.untracked_mut().types.get_mut(t) else {
            return false;
        };
        let Some(value_index) = db_type.fields.get(f).map(|field| field.value_index) else {
            return false;
        };
        let rows = db_type.data.len();
        let Some(row) = row_mut(&mut db_type.data, &db_type.fields, d) else {
            return false;
        };
        let (written, renames) = match (value_index, cell) {
            (DbValueIndex::Int(slot), DbCell::Int(value)) => (
                row.int_values.get_mut(slot).map(|v| *v = value).is_some(),
                false,
            ),
            (DbValueIndex::String(slot), DbCell::Str(value)) => (
                row.string_values
                    .get_mut(slot)
                    .map(|v| *v = WolfString::new(value))
                    .is_some(),
                slot == 0,
            ),
            _ => (false, false),
        };
        if renames || db_type.data.len() != rows {
            db.touch();
        }
        written
    }
}

/// The string a row holds in value slot `slot`, if it has one.
fn string_key(row: &DbDataEntry, slot: usize) -> Option<&str> {
    row.string_values.get(slot).map(WolfString::as_str)
}

/// Resets every value of `row` as Game.exe does: numbers to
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
/// `name` with each `\d[X]` replaced by the decimal `index + X` (the
/// editor's "content number + X": in row 12, `\d[4]` reads 16). `X` is read
/// like `atoi`. A macro without its `]` and an escaped backslash's `d[`
/// stay as written. Other codes, a nested `\udb[3:\d[0]]` included, stay
/// for the text expander, which then finds `\udb[3:12]`.
pub fn expand_index_macro(name: &str, index: usize) -> String {
    let index = i64::try_from(index).unwrap_or(i64::MAX);
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let after = &rest[at.saturating_add(1)..];
        if let Some(tail) = after.strip_prefix('\\') {
            out.push_str("\\\\");
            rest = tail;
        } else if let Some(arg) = after.strip_prefix("d[")
            && let Some(end) = arg.find(']')
        {
            let by = i64::from(parse_leading_int(&arg[..end]));
            out.push_str(&index.saturating_add(by).to_string());
            rest = &arg[end.saturating_add(1)..];
        } else {
            out.push('\\');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A row holding every field's default: numbers at their default, strings
/// empty.
fn blank_row(fields: &[wolf_parsers::DbFieldSchema]) -> DbDataEntry {
    let mut int_values = Vec::new();
    let mut string_values = Vec::new();
    for field in fields {
        match field.value_index {
            DbValueIndex::Int(slot) => {
                if int_values.len() <= slot {
                    int_values.resize(slot.saturating_add(1), 0);
                }
                if let Some(cell) = int_values.get_mut(slot) {
                    *cell = i32::from_ne_bytes(field.default_value.to_ne_bytes());
                }
            }
            DbValueIndex::String(slot) => {
                if string_values.len() <= slot {
                    string_values.resize(slot.saturating_add(1), WolfString::default());
                }
            }
            DbValueIndex::Unassigned => {}
        }
    }
    DbDataEntry {
        name: WolfString::default(),
        int_values,
        string_values,
    }
}

/// Row `index` of `data`, growing with default rows up to it.
fn row_mut<'a>(
    data: &'a mut Vec<DbDataEntry>,
    fields: &[wolf_parsers::DbFieldSchema],
    index: usize,
) -> Option<&'a mut DbDataEntry> {
    while data.len() <= index {
        data.push(blank_row(fields));
    }
    data.get_mut(index)
}

crate::savestate::codec::persist_struct!(DynamicTypes { types });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_database;
    use pretty_assertions::assert_eq;

    #[test]
    fn database_kind_codes_0_and_3_both_name_the_variable_database() {
        assert_eq!(DbKind::from_code(0), Some(DbKind::Variable));
        assert_eq!(DbKind::from_code(3), Some(DbKind::Variable));
        assert_eq!(DbKind::from_code(1), Some(DbKind::System));
        assert_eq!(DbKind::from_code(2), Some(DbKind::User));
        assert_eq!(DbKind::from_code(4), None);
    }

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

    /// A system database whose "Map Settings" rows (maps 0..) have the loop
    /// values `loops` in the "Loop" field (field 3, the third integer).
    fn databases_looping(loops: &[i32]) -> Databases {
        use crate::test_support::{db_type, field, row};
        use wolf_parsers::{DbValueIndex, WolfDatabase};
        let fields = vec![
            field("Map Filename", 0, DbValueIndex::String(0)),
            field("BGM", 0, DbValueIndex::Int(0)),
            field("BGS", 0, DbValueIndex::Int(1)),
            field("Loop", 0, DbValueIndex::Int(2)),
        ];
        let rows = loops
            .iter()
            .map(|&looping| row(vec![-1, -1, looping], &["MapData/x.mps"]))
            .collect();
        Databases {
            system: Some(
                WolfDatabase {
                    is_utf8: true,
                    types: vec![db_type("Map Settings", fields, rows)],
                }
                .into(),
            ),
            ..Databases::default()
        }
    }

    #[test]
    fn copying_a_row_keeps_the_destination_name_and_copies_the_cells() {
        use wolf_parsers::WolfString;
        let mut dbs = databases();
        // "Items" rows: "Stone" / 1 and "Herb" / 8; give them row names.
        {
            let ty = &mut dbs.variable.as_mut().expect("cdb").types[1];
            ty.data[0].name = WolfString::new("row-a");
            ty.data[1].name = WolfString::new("row-b");
        }
        assert!(dbs.copy_row(DbKind::Variable, 1, 1, 0));
        let ty = &dbs.variable.as_ref().expect("cdb").types[1];
        assert_eq!(ty.data[0].name.as_str(), "row-a", "name stays");
        assert_eq!(ty.data[0].int_values, [8]);
        assert_eq!(ty.data[0].string_values[0].as_str(), "Herb");
        assert_eq!(ty.data[1].name.as_str(), "row-b", "source untouched");
        // A source past the last row is refused and changes nothing.
        assert!(!dbs.copy_row(DbKind::Variable, 1, 9, 0));
    }

    /// The "Items" type (field 0 a string, field 1 an integer) holding
    /// `rows` as `(name, price, row name)`.
    fn items_with(dbs: &mut Databases, rows: &[(&str, i32, &str)]) {
        use crate::test_support::row;
        use wolf_parsers::WolfString;
        let ty = &mut dbs.variable.as_mut().expect("cdb").types[1];
        ty.data = rows
            .iter()
            .map(|&(name, price, label)| {
                let mut entry = row(vec![price], &[name]);
                entry.name = WolfString::new(label);
                entry
            })
            .collect();
    }

    fn items_summary(dbs: &Databases) -> Vec<(String, i32, String)> {
        dbs.variable.as_ref().expect("cdb").types[1]
            .data
            .iter()
            .map(|r| {
                (
                    r.string_values[0].as_str().to_owned(),
                    r.int_values[0],
                    r.name.as_str().to_owned(),
                )
            })
            .collect()
    }

    fn summary(rows: &[(&str, i32, &str)]) -> Vec<(String, i32, String)> {
        rows.iter()
            .map(|&(a, b, c)| (a.to_owned(), b, c.to_owned()))
            .collect()
    }

    #[test]
    fn sorting_an_integer_column_moves_whole_rows_stably() {
        let mut dbs = databases();
        items_with(
            &mut dbs,
            &[
                ("c", 5, "r0"),
                ("a", 9, "r1"),
                ("b", 5, "r2"),
                ("d", 1, "r3"),
            ],
        );
        // Field 1 is the integer "Price": ascending, ties keep their order.
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 4, 1, false));
        assert_eq!(
            items_summary(&dbs),
            summary(&[
                ("d", 1, "r3"),
                ("c", 5, "r0"),
                ("b", 5, "r2"),
                ("a", 9, "r1")
            ])
        );
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 4, 1, true));
        assert_eq!(
            items_summary(&dbs),
            summary(&[
                ("a", 9, "r1"),
                ("c", 5, "r0"),
                ("b", 5, "r2"),
                ("d", 1, "r3")
            ])
        );
    }

    #[test]
    fn sorting_a_string_column_compares_text_in_both_orders() {
        let mut dbs = databases();
        items_with(
            &mut dbs,
            &[("pear", 1, "r0"), ("Zed", 2, "r1"), ("apple", 3, "r2")],
        );
        // Field 0 is the string "Item Name"; UTF-8 byte order puts "Zed" first.
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 3, 0, false));
        assert_eq!(
            items_summary(&dbs),
            summary(&[("Zed", 2, "r1"), ("apple", 3, "r2"), ("pear", 1, "r0")])
        );
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 3, 0, true));
        assert_eq!(
            items_summary(&dbs),
            summary(&[("pear", 1, "r0"), ("apple", 3, "r2"), ("Zed", 2, "r1")])
        );
    }

    #[test]
    fn sorting_only_touches_the_requested_window_and_clamps_the_count() {
        let mut dbs = databases();
        items_with(
            &mut dbs,
            &[
                ("a", 4, "r0"),
                ("b", 3, "r1"),
                ("c", 2, "r2"),
                ("d", 1, "r3"),
            ],
        );
        // Rows 1..3 only.
        assert!(dbs.sort_rows(DbKind::Variable, 1, 1, 2, 1, false));
        assert_eq!(
            items_summary(&dbs),
            summary(&[
                ("a", 4, "r0"),
                ("c", 2, "r2"),
                ("b", 3, "r1"),
                ("d", 1, "r3")
            ])
        );
        // A count past the end sorts what exists.
        assert!(dbs.sort_rows(DbKind::Variable, 1, 2, 100, 1, false));
        assert_eq!(
            items_summary(&dbs),
            summary(&[
                ("a", 4, "r0"),
                ("c", 2, "r2"),
                ("d", 1, "r3"),
                ("b", 3, "r1")
            ])
        );
    }

    #[test]
    fn sorting_a_single_row_or_a_start_past_the_end_is_a_valid_no_op() {
        let mut dbs = databases();
        items_with(&mut dbs, &[("b", 2, "r0"), ("a", 1, "r1")]);
        let before = items_summary(&dbs);
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 1, 1, false));
        assert!(dbs.sort_rows(DbKind::Variable, 1, 5, 3, 1, false));
        assert!(dbs.sort_rows(DbKind::Variable, 1, 0, 0, 1, false));
        assert_eq!(items_summary(&dbs), before);
    }

    #[test]
    fn sorting_refuses_a_missing_type_or_column() {
        let mut dbs = databases();
        items_with(&mut dbs, &[("b", 2, "r0"), ("a", 1, "r1")]);
        let before = items_summary(&dbs);
        assert!(!dbs.sort_rows(DbKind::Variable, 9, 0, 2, 1, false));
        assert!(!dbs.sort_rows(DbKind::Variable, 1, 0, 2, 7, false));
        assert!(!dbs.sort_rows(DbKind::System, 1, 0, 2, 1, false));
        assert_eq!(items_summary(&dbs), before);
    }

    #[test]
    fn a_maps_loop_field_picks_the_looping_axes() {
        // Spec 20.1: 1 loops x, 2 loops y, 3 both; anything else neither.
        let dbs = databases_looping(&[0, 1, 2, 3, 4, -1]);
        let loops = |map| map_loop(&dbs, map);
        assert_eq!(loops(0), (false, false));
        assert_eq!(loops(1), (true, false));
        assert_eq!(loops(2), (false, true));
        assert_eq!(loops(3), (true, true));
        assert_eq!(loops(4), (false, false), "an unknown value");
        assert_eq!(loops(5), (false, false), "a negative value");
        assert_eq!(loops(6), (false, false), "no such map row");
        assert_eq!(loops(u32::MAX), (false, false), "an id past i32");
        assert_eq!(map_loop(&Databases::default(), 1), (false, false));
    }

    #[test]
    fn the_system_database_types_14_to_23_declare_the_bank_capacities() {
        use wolf_parsers::database::WolfDatabase;
        let empty = test_database().types.remove(0);
        let with_rows = |rows: usize| {
            let mut ty = empty.clone();
            ty.data = vec![ty.data[0].clone(); rows];
            ty
        };
        assert_eq!(Databases::default().bank_capacities(), None);
        // 14 types before the banks, then 50, 0 (counts as 1) and 3 rows.
        let mut types = vec![with_rows(9); 14];
        types.extend([with_rows(50), with_rows(0), with_rows(3)]);
        let system = WolfDatabase {
            is_utf8: true,
            types: types.clone(),
        };
        let dbs = Databases::new(None, None, Some(system));
        // The types the database lacks count as 1.
        assert_eq!(dbs.bank_capacities(), Some([50, 1, 3, 1, 1, 1, 1, 1, 1, 1]));
        types.extend(vec![with_rows(4); 7]);
        let dbs = Databases::new(
            None,
            None,
            Some(WolfDatabase {
                is_utf8: true,
                types,
            }),
        );
        assert_eq!(dbs.bank_capacities(), Some([50, 1, 3, 4, 4, 4, 4, 4, 4, 4]));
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
    fn a_row_name_reads_its_d_macro_as_its_own_index_plus_x() {
        // `\d[X]` in a data name is the row's index plus X: in row 1,
        // `\d[4]` reads 5.
        let mut database = test_database();
        database.types[1].data[0].name = WolfString::new("Row \\d[0]");
        database.types[1].data[1].name = WolfString::new("No.\\d[4]-\\d[-1]");
        let dbs = Databases::new(None, Some(database), None);
        let name = |data: i32| {
            dbs.get(
                DbKind::Variable,
                &DbAddress {
                    type_name: None,
                    type_index: 1,
                    data_name: None,
                    data_index: data,
                    field_name: None,
                    field_index: -3,
                },
            )
        };
        assert_eq!(name(0), Some(DbCell::Str("Row 0".to_owned())));
        assert_eq!(name(1), Some(DbCell::Str("No.5-0".to_owned())));
    }

    #[test]
    fn a_row_name_keeps_a_d_macro_nested_in_a_db_code_resolvable() {
        // Row 12 named `\udb[3:\d[0]]` reads `\udb[3:12]`, which the text
        // expander then resolves; `\d[4]` there reads 16.
        let mut database = test_database();
        let data = &mut database.types[1].data;
        let template = data[0].clone();
        data.resize(13, template);
        data[12].name = WolfString::new("\\udb[3:\\d[0]]/\\d[4]");
        let dbs = Databases::new(None, Some(database), None);
        let name = dbs.data_name(DbKind::Variable, 1, 12);
        assert_eq!(name.as_deref(), Some("\\udb[3:12]/16"));
        // A name without the macro, a malformed one, and a bad index.
        assert_eq!(dbs.data_name(DbKind::Variable, 1, 99), None);
        assert_eq!(expand_index_macro("a\\d[x]b\\d[", 7), "a7b\\d[");
        assert_eq!(expand_index_macro("plain", 7), "plain");
        assert_eq!(expand_index_macro("\\\\d[1]", 7), "\\\\d[1]", "escaped");
    }

    #[test]
    fn a_field_name_reads_its_d_macro_as_its_column_plus_x() {
        let mut database = test_database();
        database.types[1].fields[1].name = WolfString::new("Col \\d[10]");
        let dbs = Databases::new(None, Some(database), None);
        assert_eq!(
            dbs.field_name(DbKind::Variable, 1, 1).as_deref(),
            Some("Col 11")
        );
        assert_eq!(dbs.field_name(DbKind::Variable, 1, 99), None);
    }

    /// A database of `types` types of two rows each: type `i` row `r` is
    /// stored as `s{i}r{r}` and holds the string `v{i}r{r}`.
    fn named_database(sources: &[u32]) -> WolfDatabase {
        use crate::test_support::{db_type, field, row};
        let types = sources
            .iter()
            .enumerate()
            .map(|(i, &source)| {
                let rows = (0..2)
                    .map(|r| {
                        let mut entry = row(vec![], &[&format!("v{i}r{r}")]);
                        entry.name = WolfString::new(format!("s{i}r{r}"));
                        entry
                    })
                    .collect();
                let mut ty = db_type(
                    &format!("T{i}"),
                    vec![field("Text", 0, DbValueIndex::String(0))],
                    rows,
                );
                ty.name_source = source;
                ty
            })
            .collect();
        WolfDatabase {
            is_utf8: true,
            types,
        }
    }

    fn row_name(dbs: &Databases, kind: DbKind, type_index: usize, row: usize) -> Option<String> {
        dbs.data_name(kind, type_index, row)
    }

    /// Long enough for the name lookups to be indexed: `sources` types of
    /// [`INDEXED_MIN_LEN`] + 8 rows, row `r` of type `i` named `s{i}r{r}` with first
    /// string `v{i}r{r}`; rows 10 and 20 of every type repeat row 5's names.
    fn long_database(sources: &[u32]) -> WolfDatabase {
        let mut database = named_database(sources);
        for (i, ty) in database.types.iter_mut().enumerate() {
            ty.data = (0..INDEXED_MIN_LEN + 8)
                .map(|r| {
                    let r = if r == 10 || r == 20 { 5 } else { r };
                    let mut entry = crate::test_support::row(vec![], &[&format!("v{i}r{r}")]);
                    entry.name = WolfString::new(format!("s{i}r{r}"));
                    entry
                })
                .collect();
        }
        database
    }

    fn row_by_name(dbs: &Databases, kind: DbKind, type_index: i32, name: &str) -> Option<usize> {
        dbs.data_index(
            kind,
            &DbAddress {
                type_name: None,
                type_index,
                data_name: Some(name),
                data_index: -1,
                field_name: None,
                field_index: 0,
            },
        )
    }

    #[test]
    fn indexed_row_names_answer_the_first_match_as_the_walk_does() {
        let dbs = Databases::new(Some(long_database(&[0, 1])), None, None);
        for (ty, prefix) in [(0, "s0"), (1, "v1")] {
            for r in 0..INDEXED_MIN_LEN + 8 {
                let expected = (r != 10 && r != 20).then_some(r);
                let found = row_by_name(&dbs, DbKind::User, ty, &format!("{prefix}r{r}"));
                assert_eq!(found, expected, "type {ty} row {r}");
            }
            // Rows 10 and 20 repeat row 5's name: the first, row 5, answers.
            assert_eq!(
                row_by_name(&dbs, DbKind::User, ty, &format!("{prefix}r5")),
                Some(5)
            );
        }
        // An unknown name falls back to the data index (-1: none).
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "nobody"), None);
    }

    #[test]
    fn indexed_row_names_follow_every_change_to_the_names() {
        let mut dbs = Databases::new(Some(long_database(&[0, 1])), None, None);
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "s0r7"), Some(7));
        // A rename through the databases.
        assert!(dbs.set_data_name(DbKind::User, 0, 30, "s0r7"));
        assert!(dbs.set_data_name(DbKind::User, 0, 7, "renamed"));
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "s0r7"), Some(30));
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "renamed"), Some(7));
        // A rename reaching into the fields.
        dbs.user.as_mut().expect("db").types[0].data[3].name = WolfString::new("direct");
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "direct"), Some(3));
        // Name source 1: a write of the first string renames, through `set` too.
        let first_string = DbAddress {
            type_name: None,
            type_index: 1,
            data_name: None,
            data_index: 12,
            field_name: None,
            field_index: 0,
        };
        assert_eq!(row_by_name(&dbs, DbKind::User, 1, "v1r12"), Some(12));
        assert!(dbs.set(DbKind::User, &first_string, DbCell::Str("written".into())));
        assert_eq!(row_by_name(&dbs, DbKind::User, 1, "written"), Some(12));
        assert_eq!(row_by_name(&dbs, DbKind::User, 1, "v1r12"), None);
        // Rows inserted before shift the answers.
        assert!(dbs.insert_rows(DbKind::User, 0, 0, 2));
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "direct"), Some(5));
        // A whole new database.
        dbs.user = Some(long_database(&[0]).into());
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "s0r3"), Some(3));
    }

    #[test]
    fn indexed_borrowed_row_names_follow_the_database_they_borrow_from() {
        // User type 0 takes its row names from system type 0 (10000 + 0).
        let mut dbs = Databases::new(
            Some(long_database(&[10_000])),
            None,
            Some(long_database(&[0])),
        );
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "s0r9"), Some(9));
        dbs.system.as_mut().expect("system").types[0].data[9].name = WolfString::new("moved");
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "moved"), Some(9));
        assert_eq!(row_by_name(&dbs, DbKind::User, 0, "s0r9"), None);
    }

    #[test]
    fn a_name_source_of_0_reads_the_stored_name_and_1_the_first_string() {
        let mut database = named_database(&[0, 1]);
        // A row with no string value has no name under source 1.
        database.types[1].data[1].string_values.clear();
        let dbs = Databases::new(None, Some(database), None);
        let name = |ty, row| row_name(&dbs, DbKind::Variable, ty, row);
        assert_eq!(name(0, 0).as_deref(), Some("s0r0"));
        assert_eq!(name(1, 0).as_deref(), Some("v1r0"), "stored name ignored");
        assert_eq!(name(1, 1).as_deref(), Some(""));
        assert_eq!(name(1, 2), None, "no such row");
        assert_eq!(name(9, 0), None, "no such type");
    }

    #[test]
    fn a_name_source_of_1_follows_the_string_as_it_changes() {
        let mut dbs = Databases::new(None, Some(named_database(&[1])), None);
        dbs.variable.as_mut().expect("cdb").types[0].data[0].string_values[0] =
            WolfString::new("Basic Controls");
        assert_eq!(
            dbs.data_name(DbKind::Variable, 0, 0).as_deref(),
            Some("Basic Controls")
        );
    }

    #[test]
    fn a_name_source_of_2_takes_the_names_of_the_nearest_type_above_that_is_not_2() {
        let dbs = Databases::new(None, Some(named_database(&[1, 2, 2, 0, 2])), None);
        let name = |ty, row| row_name(&dbs, DbKind::Variable, ty, row);
        assert_eq!(name(1, 1).as_deref(), Some("v0r1"));
        assert_eq!(name(2, 0).as_deref(), Some("v0r0"), "chain of two");
        assert_eq!(name(4, 1).as_deref(), Some("s3r1"), "stored names above");
        // A first type with source 2 has no type above it.
        let first = Databases::new(None, Some(named_database(&[2, 2])), None);
        assert_eq!(
            row_name(&first, DbKind::Variable, 1, 0).as_deref(),
            Some("")
        );
    }

    #[test]
    fn a_name_source_of_10000_20000_30000_plus_t_borrows_from_another_database() {
        // Changeable type 0 borrows from system (10001), user (20001) and
        // changeable (30002) types.
        let borrowing = |source| {
            let mut cdb = named_database(&[source, 0, 0]);
            cdb.types[0].name_source = source;
            Databases::new(
                Some(named_database(&[0, 1])),
                Some(cdb),
                Some(named_database(&[0, 0])),
            )
        };
        let name = |dbs: &Databases| row_name(dbs, DbKind::Variable, 0, 1);
        assert_eq!(name(&borrowing(10_001)).as_deref(), Some("s1r1"), "system");
        assert_eq!(
            name(&borrowing(20_001)).as_deref(),
            Some("v1r1"),
            "user, source 1"
        );
        assert_eq!(
            name(&borrowing(30_002)).as_deref(),
            Some("s2r1"),
            "changeable"
        );
        // The type borrowed from is not there; a source out of every range.
        assert_eq!(name(&borrowing(20_009)).as_deref(), Some(""));
        assert_eq!(name(&borrowing(40_001)).as_deref(), Some(""));
        assert_eq!(name(&borrowing(5)).as_deref(), Some(""));
    }

    #[test]
    fn a_borrow_chain_ends_at_the_same_source_and_after_ten_borrows() {
        let build = |cdb_source, udb_source| {
            let cdb = named_database(&[cdb_source, 0]);
            let udb = named_database(&[udb_source, 0]);
            Databases::new(Some(udb), Some(cdb), None)
        };
        let name = |dbs: &Databases| row_name(dbs, DbKind::Variable, 0, 1);
        // Both types borrow user type 0: the same source, so no name.
        assert_eq!(name(&build(20_000, 20_000)).as_deref(), Some(""));
        // Changeable 0 -> user 0 -> changeable 1 (stored): two hops.
        assert_eq!(name(&build(20_000, 30_001)).as_deref(), Some("s1r1"));
        // Changeable 0 -> user 0 -> changeable 0 -> ...: the sources differ,
        // so only the depth limit ends the cycle.
        assert_eq!(name(&build(20_000, 30_000)).as_deref(), Some(""));
    }

    #[test]
    fn rows_are_found_by_their_resolved_name() {
        let mut database = named_database(&[1]);
        database.types[0].data[1].string_values[0] = WolfString::new("Basic Controls");
        let dbs = Databases::new(None, Some(database), None);
        let address = |name| DbAddress {
            type_name: None,
            type_index: 0,
            data_name: Some(name),
            data_index: 0,
            field_name: None,
            field_index: 0,
        };
        // The stored name "s0r1" is not the row's name under source 1.
        assert_eq!(
            dbs.data_index(DbKind::Variable, &address("Basic Controls")),
            Some(1)
        );
        assert_eq!(dbs.data_index(DbKind::Variable, &address("s0r1")), Some(0));
        assert_eq!(
            dbs.get(DbKind::Variable, &address("Basic Controls")),
            Some(DbCell::Str("Basic Controls".to_owned()))
        );
    }

    #[test]
    fn a_special_index_of_minus_3_reads_a_name() {
        let mut database = test_database();
        database.types[1].data[0].name = WolfString::new("Stone");
        database.types[1].data[1].name = WolfString::new("Herb");
        let dbs = Databases::new(None, Some(database), None);
        let items = |data: i32, field: i32| DbAddress {
            type_name: None,
            type_index: 1,
            data_name: None,
            data_index: data,
            field_name: None,
            field_index: field,
        };
        // Field -3: the data row's name (the v2 game's CE 5: `[1, V, -3, ..]`).
        assert_eq!(
            dbs.get(DbKind::Variable, &items(1, -3)),
            Some(DbCell::Str("Herb".to_owned()))
        );
        // Data -3 with a field of -2: the type's name.
        assert_eq!(
            dbs.get(DbKind::Variable, &items(-3, -2)),
            Some(DbCell::Str("Items".to_owned()))
        );
        // Data -3 with a field that is there: the field's name (a
        // game's voice and sprite names are built from the field names this way).
        assert_eq!(
            dbs.get(DbKind::Variable, &items(-3, 1)),
            dbs.field_name(DbKind::Variable, 1, 1).map(DbCell::Str)
        );
        assert_eq!(
            dbs.get(DbKind::Variable, &items(-3, 1)),
            Some(DbCell::Str("Price".to_owned()))
        );
        // A field that is not there reads nothing, not the type's name.
        assert_eq!(dbs.get(DbKind::Variable, &items(-3, 99)), None);
        // Both -3: the type's own index (a game finds its type `[9, -3, -3, ..]`
        // by name), as a number.
        assert_eq!(
            dbs.get(DbKind::Variable, &items(-3, -3)),
            Some(DbCell::Int(1))
        );
        let by_name = DbAddress {
            type_name: Some("Owned Items"),
            type_index: 9,
            ..items(-3, -3)
        };
        assert_eq!(dbs.get(DbKind::Variable, &by_name), Some(DbCell::Int(0)));
        // A data row or type that is not there reads nothing.
        assert_eq!(dbs.get(DbKind::Variable, &items(9, -3)), None);
        let no_type = DbAddress {
            type_index: 9,
            ..items(0, -3)
        };
        assert_eq!(dbs.get(DbKind::Variable, &no_type), None);
        // A data row given by name wins over its index.
        let named = DbAddress {
            data_name: Some("Stone"),
            ..items(1, -3)
        };
        assert_eq!(
            dbs.get(DbKind::Variable, &named),
            Some(DbCell::Str("Stone".to_owned()))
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

    // ---- the save's values replace the variable database ---------------------

    fn dat_type(infos: &[u32], rows: &[(&[i32], &[&str])]) -> DbTypeDat {
        DbTypeDat {
            name_source: 0,
            fields_size: u32::try_from(infos.len()).unwrap(),
            index_infos: infos.to_vec(),
            rows: rows
                .iter()
                .map(|(ints, strings)| wolf_parsers::DbRawDataRow {
                    int_values: ints.to_vec(),
                    string_values: strings.iter().map(|s| WolfString::new(*s)).collect(),
                })
                .collect(),
        }
    }

    /// The records of [`test_database`]'s schema, with other values and row
    /// counts: three owned items, no item.
    fn saved() -> Vec<DbTypeDat> {
        vec![
            dat_type(&[1000], &[(&[4], &[]), (&[5], &[]), (&[6], &[])]),
            dat_type(&[2000, 1000], &[]),
        ]
    }

    #[test]
    fn a_save_replaces_the_values_and_the_row_counts() {
        let mut dbs = databases();
        dbs.variable.as_mut().unwrap().types[0].data[1].name = WolfString::new("second");
        let user = dbs.user.clone();
        assert_eq!(dbs.restore_variable(&saved()), Ok(()));
        let types = &dbs.variable.as_ref().unwrap().types;
        let owned: Vec<_> = types[0].data.iter().map(|d| d.int_values[0]).collect();
        assert_eq!(owned, [4, 5, 6]);
        assert!(types[1].data.is_empty());
        // A row keeps its name while the engine has a row there.
        assert_eq!(types[0].data[1].name.as_str(), "second");
        assert_eq!(types[0].data[2].name.as_str(), "");
        assert_eq!(
            dbs.get(DbKind::Variable, &at("Owned Items", 2, "Owned Quantity")),
            Some(DbCell::Int(6))
        );
        // The other databases and the reset row counts stay.
        assert_eq!(dbs.user, user);
        assert_eq!(dbs.variable_rows, [2, 2]);
    }

    #[test]
    fn the_variable_database_exports_the_records_a_save_holds() {
        let mut dbs = databases();
        let exported = dbs.variable_records().unwrap();
        // The test types carry no `.dat` index infos, so they come from the
        // value slots.
        assert_eq!(exported[0].index_infos, [1000]);
        assert_eq!(exported[1].index_infos, [2000, 1000]);
        assert_eq!(exported[1].rows[0].string_values[0].as_str(), "Stone");
        // What a save put in is what comes out, with the `.dat`'s own infos
        // and unknown value kept per type.
        let types = &mut dbs.variable.as_mut().unwrap().types;
        types[0].name_source = 20_002;
        types[0].index_infos = vec![1000];
        assert_eq!(dbs.restore_variable(&saved()), Ok(()));
        let exported = dbs.variable_records().unwrap();
        assert_eq!(exported[0].name_source, 20_002);
        assert_eq!(exported[0].rows.len(), 3);
        assert_eq!(exported[0].rows[2].int_values, [6]);
        assert_eq!(Databases::default().variable_records(), None);
    }

    /// Type A has one field the project declares and the `.dat` does not (no value slot, no
    /// index info); type B one number.
    fn with_extra_project_field(a: DbValueIndex) -> Databases {
        use crate::test_support::{db_type, field, row};
        let types = vec![
            db_type("A", vec![field("Extra", 0, a)], vec![row(vec![], &[])]),
            db_type(
                "B",
                vec![field("Number", 0, DbValueIndex::Int(0))],
                vec![row(vec![1], &[])],
            ),
        ];
        let database = WolfDatabase {
            is_utf8: true,
            types,
        };
        Databases::new(None, Some(database), None)
    }

    fn saved_without_the_extra_field() -> Vec<DbTypeDat> {
        vec![
            dat_type(&[], &[(&[], &[])]),
            dat_type(&[1000], &[(&[200], &[])]),
        ]
    }

    #[test]
    fn a_saved_type_without_the_projects_extra_field_restores() {
        let mut dbs = with_extra_project_field(DbValueIndex::Unassigned);
        assert_eq!(
            dbs.restore_variable(&saved_without_the_extra_field()),
            Ok(())
        );
        let types = &dbs.variable.as_ref().unwrap().types;
        assert_eq!(types[1].get_int(0, 0), Some(200));
        let exported = dbs.variable_records().unwrap();
        assert!(exported[0].index_infos.is_empty());
        assert_eq!(exported[0].fields_size, 0);
        assert_eq!(exported[1].index_infos, [1000]);
    }

    #[test]
    fn a_saved_type_missing_an_assigned_field_is_refused() {
        let mut dbs = with_extra_project_field(DbValueIndex::Int(0));
        let unchanged = dbs.clone();
        assert_eq!(
            dbs.restore_variable(&saved_without_the_extra_field()),
            Err(CdbMismatch::FieldCount {
                type_index: 0,
                engine: 1,
                save: 0
            })
        );
        assert_eq!(dbs, unchanged);
    }

    #[test]
    fn a_save_with_another_schema_changes_nothing() {
        let unchanged = databases();
        let attempt = |records: Vec<DbTypeDat>| {
            let mut dbs = databases();
            let result = dbs.restore_variable(&records);
            assert_eq!(dbs, unchanged, "{result:?}");
            result
        };
        let mut types = saved();
        types.pop();
        assert_eq!(
            attempt(types),
            Err(CdbMismatch::TypeCount { engine: 2, save: 1 })
        );
        let mut fields = saved();
        fields[1] = dat_type(&[2000], &[]);
        assert_eq!(
            attempt(fields),
            Err(CdbMismatch::FieldCount {
                type_index: 1,
                engine: 2,
                save: 1
            })
        );
        // The number and the string swapped places.
        let mut slots = saved();
        slots[1] = dat_type(&[1000, 2000], &[]);
        assert_eq!(
            attempt(slots),
            Err(CdbMismatch::ValueSlot {
                type_index: 1,
                field: 0
            })
        );
        let mut without = Databases::default();
        assert_eq!(
            without.restore_variable(&saved()),
            Err(CdbMismatch::NoDatabase)
        );
    }

    #[test]
    fn name_reads_choose_index_or_name_by_the_by_name_flags() {
        let mut database = test_database();
        database.types[1].data[0].name = WolfString::new("Stone");
        database.types[1].data[1].name = WolfString::new("Herb");
        let dbs = Databases::new(None, Some(database), None);
        let at = |data: i32, field: i32| DbAddress {
            type_name: None,
            type_index: 1,
            data_name: None,
            data_index: data,
            field_name: None,
            field_index: field,
        };
        let read = |address: &DbAddress<'_>| dbs.name_read(DbKind::Variable, address);
        let text = |s: &str| Some(NameRead::Name(s.to_owned()));
        assert_eq!(read(&at(-3, -3)), text("Items"));
        let typed = DbAddress {
            type_name: Some("Owned Items"),
            ..at(-3, -3)
        };
        assert_eq!(read(&typed), Some(NameRead::Index(0)));
        assert_eq!(read(&at(1, -3)), text("Herb"));
        let row = DbAddress {
            data_name: Some("Herb"),
            ..at(0, -3)
        };
        assert_eq!(read(&row), Some(NameRead::Index(1)));
        let no_row = DbAddress {
            data_name: Some("Nope"),
            ..at(0, -3)
        };
        assert_eq!(read(&no_row), Some(NameRead::Missing));
        assert_eq!(read(&at(-3, 1)), text("Price"));
        let field = DbAddress {
            field_name: Some("Price"),
            ..at(-3, -1)
        };
        assert_eq!(read(&field), Some(NameRead::Index(1)));
        assert_eq!(dbs.field_index(DbKind::Variable, 1, Some("Price")), Some(1));
        assert_eq!(dbs.field_index(DbKind::Variable, 1, Some("Nope")), None);
        assert_eq!(dbs.field_index(DbKind::Variable, 1, None), None);
        // Counts, ordinary cells and the type's name for a negative field are `get`'s.
        assert_eq!(read(&at(-1, -3)), None);
        assert_eq!(read(&at(-3, -1)), None);
        assert_eq!(read(&at(0, 1)), None);
        assert_eq!(read(&at(-3, -2)), None);
        assert_eq!(read(&at(-3, 99)), Some(NameRead::Missing));
    }
}
