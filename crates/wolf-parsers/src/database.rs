//! Database files: `<Name>.project` (schema) and `<Name>.dat` (row data).
//!
//! WOLF RPG keeps three databases in `Data/BasicData/`: the User DB (`DataBase`),
//! the Changeable DB (`CDataBase`) and the System DB (`SysDatabase`). Each is a
//! `.project` / `.dat` pair, parsed separately and joined with [`WolfDatabase::merge`].
//!
//! `.project` layout (little-endian, no header): `type_count: u32`, then per type
//! its name, field names, row names, description, a field-type byte list, and the
//! per-field unknown strings, string args, int args and default values.
//!
//! `.dat` layout: `u8` indicator (`0x00` = unencrypted), `b"W\0\0OL?FM\0"` magic
//! (byte 5 is `0x55` for UTF-8), `u8` version; with version `0xC4` an LZ4 envelope
//! follows. The payload is `type_count: u32`, then per type a `-2` separator,
//! an unknown `u32`, the field index infos, and the rows; it ends with the version byte.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::{read_count, read_lz4_envelope, u32_to_usize};
use crate::error::{ParserError, ParserResult};
use crate::legacy_cipher::{deobfuscate, plain_header};
use crate::protection::strip_notice;
use crate::text::{WolfEncoding, WolfString};

/// Text-mode byte value that marks a UTF-8 `.dat` (any other value is Shift-JIS).
pub const DATABASE_MODE_UTF8_BYTE: u8 = 0x55;
/// Version byte of the LZ4-compressed `.dat` format (`0xC4`).
pub const DATABASE_COMPRESSED_MARKER: u8 = 0xC4;
/// Separator (`-2` as little-endian `i32`) that opens each type record in a `.dat`.
pub const DATABASE_TYPE_SEPARATOR: [u8; 4] = [0xFE, 0xFF, 0xFF, 0xFF];
/// Name-source value after which an extra string follows in the type header.
pub const DATABASE_STRING_INDICATOR: u32 = 0x0001_D4C0;

/// Base added to an int value slot in a `.dat` index info.
pub const FIELD_INT_BASE: u32 = 1000;
/// Base added to a string value slot in a `.dat` index info.
pub const FIELD_STRING_BASE: u32 = 2000;

/// Where a field's value lives in a row: a slot in its int or string value list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbValueIndex {
    /// Slot in the row's integer value list.
    Int(usize),
    /// Slot in the row's string value list.
    String(usize),
    /// The `.dat` assigns this field no value slot.
    Unassigned,
}

impl DbValueIndex {
    /// Decodes a `.dat` index info: `1000..=1999` is int slot `info - 1000`
    /// ([`FIELD_INT_BASE`]), `2000..=2999` is string slot `info - 2000`
    /// ([`FIELD_STRING_BASE`]); any other value is unassigned.
    pub fn from_index_info(info: u32) -> Self {
        let slot = u32_to_usize(info % FIELD_INT_BASE);
        match info / FIELD_INT_BASE {
            1 => Self::Int(slot),
            2 => Self::String(slot),
            _ => Self::Unassigned,
        }
    }
}

/// The number of int values and of string values that each row of a type with
/// these index infos stores, in that order. An unassigned field
/// ([`DbValueIndex::Unassigned`]) adds to neither.
pub fn row_value_counts(index_infos: &[u32]) -> (usize, usize) {
    let slots = index_infos
        .iter()
        .map(|&info| DbValueIndex::from_index_info(info));
    let ints = slots
        .clone()
        .filter(|slot| matches!(slot, DbValueIndex::Int(_)))
        .count();
    let strings = slots
        .filter(|slot| matches!(slot, DbValueIndex::String(_)))
        .count();
    (ints, strings)
}

/// A borrowed database field value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbValue<'a> {
    /// An integer field value.
    Int(i32),
    /// A string field value, borrowed from the row.
    String(&'a str),
}

/// `.dat` magic with the mode byte (index 5) zeroed.
const DAT_MAGIC: [u8; 9] = *b"W\0\0OL\0FM\0";
const DAT_MAGIC_MODE_INDEX: usize = 5;

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
const MAX_TYPES: usize = 1024;
/// The most fields a type holds, and the most rows; a Game.exe save's
/// changeable database is read within the same bounds.
pub const MAX_FIELDS: usize = 4096;
/// Upper bound on the rows of one type, rejecting corrupt files before allocating.
pub const MAX_ROWS: usize = 65536;
const MAX_ARGS: usize = 65536;

const PROJECT_FILE: &str = "Database (.project)";
const DAT_FILE: &str = "Database (.dat)";

/// Field schema and metadata from `.project`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbFieldSchema {
    /// Field name.
    pub name: WolfString,
    /// Field type byte as stored in the `.project`.
    pub field_type: u8,
    /// Per-field string whose purpose is not decoded.
    pub unknown1: WolfString,
    /// Per-field string arguments (for example choice labels).
    pub string_args: Vec<WolfString>,
    /// Per-field integer arguments.
    pub int_args: Vec<u32>,
    /// Default value of the field, as stored (`u32`).
    pub default_value: u32,
    /// Set by [`WolfDatabase::merge`] from the `.dat`; `Unassigned` until then.
    pub value_index: DbValueIndex,
}

/// A Database Type schema definition from `.project`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTypeSchema {
    /// Type name.
    pub name: WolfString,
    /// Field definitions, in editor order.
    pub fields: Vec<DbFieldSchema>,
    /// Names of the data rows, in row order.
    pub data_names: Vec<WolfString>,
    /// Editor description text.
    pub description: WolfString,
}

/// Standalone parser for `<Name>.project` schema definitions.
///
/// The file has no mode byte; pass the encoding of the matching `.dat`
/// ([`WolfDatabaseDat::is_utf8`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabaseProject {
    /// The type schemas, in file order.
    pub types: Vec<DbTypeSchema>,
}

impl WolfDatabaseProject {
    /// Parses a `.project` image; `is_utf8` selects the text encoding, since the file has no mode byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when a count exceeds its bound or the data is truncated.
    pub fn from_bytes(bytes: &[u8], is_utf8: bool) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor, is_utf8)
    }

    /// Parses a `.project` from `reader`; `is_utf8` selects the text encoding.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when a count exceeds its bound or the data is truncated.
    pub fn from_reader<R: Read + Seek>(reader: &mut R, is_utf8: bool) -> ParserResult<Self> {
        let encoding = WolfEncoding::from_is_utf8(is_utf8);
        let count = |r: &mut R, what: &str, max: usize| read_count(r, PROJECT_FILE, what, max);

        let type_count = count(reader, "type count", MAX_TYPES)?;
        let mut types = Vec::with_capacity(type_count);
        for _ in 0..type_count {
            let name = read_str(reader, encoding)?;

            let field_count = count(reader, "field count", MAX_FIELDS)?;
            let field_names = read_strs(reader, field_count, encoding)?;

            let data_count = count(reader, "data row count", MAX_ROWS)?;
            let data_names = read_strs(reader, data_count, encoding)?;

            let description = read_str(reader, encoding)?;

            let type_list_size = count(reader, "field type list size", MAX_FIELDS)?;
            let mut field_types = vec![0u8; type_list_size];
            reader.read_exact(&mut field_types)?;

            let unknown1_count = count(reader, "unknown1 count", MAX_FIELDS)?;
            let unknown1 = read_strs(reader, unknown1_count, encoding)?;

            let string_args_count = count(reader, "string args count", MAX_FIELDS)?;
            let mut string_args = Vec::with_capacity(string_args_count);
            for _ in 0..string_args_count {
                let ac = count(reader, "string arg count", MAX_ARGS)?;
                string_args.push(read_strs(reader, ac, encoding)?);
            }

            let int_args_count = count(reader, "int args count", MAX_FIELDS)?;
            let mut int_args = Vec::with_capacity(int_args_count);
            for _ in 0..int_args_count {
                let ac = count(reader, "int arg count", MAX_ARGS)?;
                int_args.push(read_u32s(reader, ac)?);
            }

            let default_count = count(reader, "default value count", MAX_FIELDS)?;
            let defaults = read_u32s(reader, default_count)?;

            // Each list is indexed by field; a missing entry falls back to its default.
            let fields = field_names
                .into_iter()
                .enumerate()
                .map(|(i, name)| DbFieldSchema {
                    name,
                    field_type: field_types.get(i).copied().unwrap_or(0),
                    unknown1: unknown1.get(i).cloned().unwrap_or_default(),
                    string_args: string_args.get(i).cloned().unwrap_or_default(),
                    int_args: int_args.get(i).cloned().unwrap_or_default(),
                    default_value: defaults.get(i).copied().unwrap_or(0),
                    value_index: DbValueIndex::Unassigned,
                })
                .collect();

            types.push(DbTypeSchema {
                name,
                fields,
                data_names,
                description,
            });
        }

        Ok(Self { types })
    }
}

/// A single raw data row from `.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbRawDataRow {
    /// Integer values of the row, indexed by int slot.
    pub int_values: Vec<i32>,
    /// String values of the row, indexed by string slot.
    pub string_values: Vec<WolfString>,
}

/// A Database Type record set from `.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTypeDat {
    /// The `u32` after the separator: the type's name source, which Game.exe
    /// keeps in the type header and a save writes back as it is. It chooses
    /// where a row's name comes from (see [`DbType::name_source`]).
    pub name_source: u32,
    /// Number of fields, which is the length of `index_infos`.
    pub fields_size: u32,
    /// Per field: `FIELD_INT_BASE + slot` for an int value, `FIELD_STRING_BASE + slot`
    /// for a string value, where `slot` indexes the row's value list; any other value
    /// gives the field no slot (see [`DbValueIndex::from_index_info`]).
    pub index_infos: Vec<u32>,
    /// The data rows, in row order.
    pub rows: Vec<DbRawDataRow>,
}

impl DbTypeDat {
    /// Reads one type record, as the `.dat` stores it and as a Game.exe save
    /// stores the changeable database: the `-2` separator, an unknown `u32`
    /// (a string follows it when it is [`DATABASE_STRING_INDICATOR`]), the
    /// field index infos, the row count, then per row the int values and the
    /// string values. Counts are bounded before anything is allocated.
    pub fn read<R: Read + Seek>(p: &mut R, encoding: WolfEncoding) -> ParserResult<Self> {
        let mut separator = [0u8; 4];
        p.read_exact(&mut separator)?;
        if separator != DATABASE_TYPE_SEPARATOR {
            return Err(ParserError::InvalidMagic {
                file: DAT_FILE,
                expected: format!("{DATABASE_TYPE_SEPARATOR:02X?}"),
                found: format!("{separator:02X?}"),
            });
        }

        let name_source = u32::read_le(p)?;
        let fields_size = read_count(p, DAT_FILE, "fields size", MAX_FIELDS)?;
        if name_source == DATABASE_STRING_INDICATOR {
            let _unknown2 = read_str(p, encoding)?;
        }

        let index_infos = read_u32s(p, fields_size)?;
        let (int_count, string_count) = row_value_counts(&index_infos);

        let data_count = read_count(p, DAT_FILE, "data row count", MAX_ROWS)?;
        let mut rows = Vec::new();
        for _ in 0..data_count {
            let int_values = (0..int_count)
                .map(|_| i32::read_le(p))
                .collect::<Result<Vec<_>, _>>()?;
            let string_values = read_strs(p, string_count, encoding)?;
            rows.push(DbRawDataRow {
                int_values,
                string_values,
            });
        }

        Ok(Self {
            name_source,
            // Bounded by MAX_FIELDS above, so this cannot truncate.
            fields_size: u32::try_from(fields_size).unwrap_or(u32::MAX),
            index_infos,
            rows,
        })
    }
}

/// Standalone parser for `<Name>.dat` binary instance files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabaseDat {
    /// True when the file stores its text as UTF-8, false for Shift-JIS.
    pub is_utf8: bool,
    /// Version byte; `0xC4` marks the LZ4-compressed format.
    pub version: u8,
    /// The type records, in file order.
    pub types: Vec<DbTypeDat>,
}

impl WolfDatabaseDat {
    /// Parses a `.dat` image, removing the legacy obfuscation first when present.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic or a separator is wrong, a count
    /// exceeds its bound or the data is truncated.
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let bytes = strip_notice(bytes);
        if let Some(plain) = deobfuscate(bytes, [0, 3, 9], plain_header(DAT_MAGIC)) {
            return Self::from_reader(&mut Cursor::new(plain));
        }
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    /// Parses a plain `.dat` from `reader`, starting at its first byte.
    ///
    /// # Errors
    ///
    /// Returns a [`ParserError`] when the file is protected, the magic or a separator is wrong, a count
    /// exceeds its bound or the data is truncated.
    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let indicator = u8::read_le(reader)?;
        if indicator != 0 {
            return Err(ParserError::Protected { file: DAT_FILE });
        }

        let mut magic = [0u8; 9];
        reader.read_exact(&mut magic)?;
        let mode = magic[DAT_MAGIC_MODE_INDEX];
        let mut masked = magic;
        masked[DAT_MAGIC_MODE_INDEX] = 0;
        if masked != DAT_MAGIC {
            return Err(ParserError::InvalidMagic {
                file: DAT_FILE,
                expected: "W\\0\\0OL[U/\\0]FM\\0".into(),
                found: format!("{magic:02X?}"),
            });
        }
        let is_utf8 = mode == DATABASE_MODE_UTF8_BYTE;
        let encoding = WolfEncoding::from_is_utf8(is_utf8);

        let version = u8::read_le(reader)?;
        let payload = if version == DATABASE_COMPRESSED_MARKER {
            read_lz4_envelope(reader, DAT_FILE)?
        } else {
            let mut remaining = Vec::new();
            reader.read_to_end(&mut remaining)?;
            remaining
        };

        let p = &mut Cursor::new(payload.as_slice());
        let type_count = read_count(p, DAT_FILE, "type count", MAX_TYPES)?;
        let mut types = Vec::with_capacity(type_count);
        for _ in 0..type_count {
            types.push(DbTypeDat::read(p, encoding)?);
        }

        let footer = u8::read_le(p)?;
        if footer != version {
            return Err(ParserError::InvalidMagic {
                file: DAT_FILE,
                expected: format!("{version:#04X}"),
                found: format!("{footer:#04X}"),
            });
        }

        Ok(Self {
            is_utf8,
            version,
            types,
        })
    }
}

/// A single data entry with human-readable name and values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbDataEntry {
    /// Row name, taken from the `.project` row names.
    pub name: WolfString,
    /// Integer values of the row, indexed by int slot.
    pub int_values: Vec<i32>,
    /// String values of the row, indexed by string slot.
    pub string_values: Vec<WolfString>,
}

impl DbDataEntry {
    /// Int value at `slot` in this row's int list (a value slot, not a field index).
    pub fn get_raw_int(&self, slot: usize) -> Option<i32> {
        self.int_values.get(slot).copied()
    }

    /// String value at `slot` in this row's string list (a value slot, not a field index).
    pub fn get_raw_string(&self, slot: usize) -> Option<&str> {
        self.string_values.get(slot).map(WolfString::as_str)
    }

    /// Value of `field` in this row, if it is an int field.
    pub fn get_int(&self, field: &DbFieldSchema) -> Option<i32> {
        match self.get_value(field)? {
            DbValue::Int(value) => Some(value),
            DbValue::String(_) => None,
        }
    }

    /// Value of `field` in this row, if it is a string field.
    pub fn get_string<'a>(&'a self, field: &DbFieldSchema) -> Option<&'a str> {
        match self.get_value(field)? {
            DbValue::String(value) => Some(value),
            DbValue::Int(_) => None,
        }
    }

    /// Value of `field` in this row, of whichever kind the field holds.
    pub fn get_value<'a>(&'a self, field: &DbFieldSchema) -> Option<DbValue<'a>> {
        match field.value_index {
            DbValueIndex::Int(slot) => self.get_raw_int(slot).map(DbValue::Int),
            DbValueIndex::String(slot) => self.get_raw_string(slot).map(DbValue::String),
            DbValueIndex::Unassigned => None,
        }
    }
}

/// Merged high-level Database Type with schema names and row data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbType {
    /// Type name.
    pub name: WolfString,
    /// Editor description text.
    pub description: WolfString,
    /// Field definitions, in editor order, with their value slots resolved.
    pub fields: Vec<DbFieldSchema>,
    /// The data rows, in row order.
    pub data: Vec<DbDataEntry>,
    /// The `.dat`'s name source of this type ([`DbTypeDat::name_source`]); 0
    /// (stored row names) for a type that did not come from a `.dat`.
    ///
    /// Game.exe's row-name getter reads it: 0 the row's stored name; 1 the
    /// row's first string value; 2 the name of the same row of the type above
    /// (the nearest one whose source is not 2); `10000 + t` / `20000 + t` /
    /// `30000 + t` the name of the same row of type `t` of the system / user /
    /// changeable database; anything else no name.
    pub name_source: u32,
    /// The `.dat`'s index info of each field, as stored (a field the `.dat`
    /// assigns no slot keeps its raw value); empty for a type that did not
    /// come from a `.dat`.
    pub index_infos: Vec<u32>,
}

impl DbType {
    /// Returns the index of the field named `name`, if any.
    pub fn find_field_index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name.as_str() == name)
    }

    /// Returns the row at `index`, if in range.
    pub fn get_row(&self, index: usize) -> Option<&DbDataEntry> {
        self.data.get(index)
    }

    /// Returns the first row named `name`, if any.
    pub fn get_row_by_name(&self, name: &str) -> Option<&DbDataEntry> {
        self.data.iter().find(|d| d.name.as_str() == name)
    }

    /// Int value of field `field_idx` in row `row_idx`; `None` for a string field.
    pub fn get_int(&self, row_idx: usize, field_idx: usize) -> Option<i32> {
        self.data.get(row_idx)?.get_int(self.fields.get(field_idx)?)
    }

    /// String value of field `field_idx` in row `row_idx`; `None` for an int field.
    pub fn get_string(&self, row_idx: usize, field_idx: usize) -> Option<&str> {
        self.data
            .get(row_idx)?
            .get_string(self.fields.get(field_idx)?)
    }

    /// Int value of the field named `field_name` in row `row_idx`.
    pub fn get_int_by_name(&self, row_idx: usize, field_name: &str) -> Option<i32> {
        self.get_int(row_idx, self.find_field_index(field_name)?)
    }

    /// String value of the field named `field_name` in row `row_idx`.
    pub fn get_string_by_name(&self, row_idx: usize, field_name: &str) -> Option<&str> {
        self.get_string(row_idx, self.find_field_index(field_name)?)
    }

    /// Value of field `field_idx` in row `row_idx`, of whichever kind the field holds.
    pub fn get_value(&self, row_idx: usize, field_idx: usize) -> Option<DbValue<'_>> {
        self.data
            .get(row_idx)?
            .get_value(self.fields.get(field_idx)?)
    }
}

/// Merged high-level WOLF RPG Database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabase {
    /// True when the database stores its text as UTF-8, false for Shift-JIS.
    pub is_utf8: bool,
    /// The merged types, in file order.
    pub types: Vec<DbType>,
}

impl WolfDatabase {
    /// Parses a `.project` / `.dat` pair, decoding the project with the `.dat`'s encoding.
    pub fn from_bytes(project: &[u8], dat: &[u8]) -> ParserResult<Self> {
        let dat = WolfDatabaseDat::from_bytes(dat)?;
        let project = WolfDatabaseProject::from_bytes(project, dat.is_utf8)?;
        Self::merge(project, dat)
    }

    /// Joins a parsed `.project` with its `.dat`, resolving each field's value slot.
    ///
    /// # Errors
    ///
    /// Returns [`ParserError::CorruptedData`] when the two files hold a different number of types.
    pub fn merge(project: WolfDatabaseProject, dat: WolfDatabaseDat) -> ParserResult<Self> {
        if project.types.len() != dat.types.len() {
            return Err(ParserError::CorruptedData {
                file: "Database",
                details: format!(
                    "Type count mismatch: project has {}, dat has {}",
                    project.types.len(),
                    dat.types.len()
                ),
            });
        }

        let types = project
            .types
            .into_iter()
            .zip(dat.types)
            .map(|(mut schema, dat_type)| {
                // A field with no index info in the .dat stays Unassigned.
                for (field, &info) in schema.fields.iter_mut().zip(&dat_type.index_infos) {
                    field.value_index = DbValueIndex::from_index_info(info);
                }
                let data = dat_type
                    .rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, row)| DbDataEntry {
                        name: schema.data_names.get(i).cloned().unwrap_or_default(),
                        int_values: row.int_values,
                        string_values: row.string_values,
                    })
                    .collect();
                DbType {
                    name: schema.name,
                    description: schema.description,
                    fields: schema.fields,
                    data,
                    name_source: dat_type.name_source,
                    index_infos: dat_type.index_infos,
                }
            })
            .collect();

        Ok(Self {
            is_utf8: dat.is_utf8,
            types,
        })
    }

    /// Returns the type at `index`, if in range.
    pub fn get_type(&self, index: usize) -> Option<&DbType> {
        self.types.get(index)
    }

    /// Returns the first type named `name`, if any.
    pub fn get_type_by_name(&self, name: &str) -> Option<&DbType> {
        self.types.iter().find(|t| t.name.as_str() == name)
    }
}

fn read_str<R: Read + Seek>(reader: &mut R, encoding: WolfEncoding) -> ParserResult<WolfString> {
    Ok(WolfString::read_with_encoding(
        reader,
        Endian::Little,
        encoding,
    )?)
}

/// Reads `count` strings; `count` must already be bounded by the caller.
fn read_strs<R: Read + Seek>(
    reader: &mut R,
    count: usize,
    encoding: WolfEncoding,
) -> ParserResult<Vec<WolfString>> {
    (0..count).map(|_| read_str(reader, encoding)).collect()
}

/// Reads `count` `u32`s; `count` must already be bounded by the caller.
fn read_u32s<R: Read + Seek>(reader: &mut R, count: usize) -> ParserResult<Vec<u32>> {
    (0..count).map(|_| Ok(u32::read_le(reader)?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn u32le(v: u32) -> Vec<u8> {
        v.to_le_bytes().to_vec()
    }

    fn wolf_str(s: &str) -> Vec<u8> {
        let mut out = u32le(u32::try_from(s.len() + 1).unwrap());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
        out
    }

    /// One type "Items" with interleaved field kinds, so field indices and value
    /// slots differ: Name (string 0), HP (int 0), MP (int 1), Note (string 1), and
    /// Unused, which the `.dat` gives no index info. Rows "Potion" and "Ether".
    fn project() -> Vec<u8> {
        let mut b = u32le(1);
        b.extend(wolf_str("Items"));
        b.extend(u32le(5));
        for field in ["Name", "HP", "MP", "Note", "Unused"] {
            b.extend(wolf_str(field));
        }
        b.extend(u32le(2));
        b.extend(wolf_str("Potion"));
        b.extend(wolf_str("Ether"));
        b.extend(wolf_str("Consumables"));
        b.extend(u32le(5));
        b.extend([0x01, 0x00, 0x00, 0x01, 0x00]); // field types
        b.extend(u32le(0)); // name source
        b.extend(u32le(1)); // string args: Name has one
        b.extend(u32le(1));
        b.extend(wolf_str("choice"));
        b.extend(u32le(0)); // int args
        b.extend(u32le(2)); // defaults for Name, HP
        b.extend(u32le(0));
        b.extend(u32le(5));
        b
    }

    /// The `.dat` payload matching [`project`], ending with `footer`.
    fn dat_payload(footer: u8) -> Vec<u8> {
        let mut b = u32le(1);
        b.extend(DATABASE_TYPE_SEPARATOR);
        b.extend(u32le(0)); // name source
        b.extend(u32le(4)); // fields size: "Unused" has no index info
        b.extend(u32le(FIELD_STRING_BASE)); // Name
        b.extend(u32le(FIELD_INT_BASE)); // HP
        b.extend(u32le(FIELD_INT_BASE + 1)); // MP
        b.extend(u32le(FIELD_STRING_BASE + 1)); // Note
        b.extend(u32le(2)); // rows: ints, then strings
        for (hp, mp, name, note) in [(50, 0, "Potion", "heals"), (30, 20, "Ether", "restores MP")] {
            b.extend(u32le(hp));
            b.extend(u32le(mp));
            b.extend(wolf_str(name));
            b.extend(wolf_str(note));
        }
        b.push(footer);
        b
    }

    fn dat_header(version: u8) -> Vec<u8> {
        let mut b = vec![0x00];
        let mut magic = DAT_MAGIC;
        magic[DAT_MAGIC_MODE_INDEX] = DATABASE_MODE_UTF8_BYTE;
        b.extend(magic);
        b.push(version);
        b
    }

    /// An uncompressed `.dat` (marker 0xC1, i.e. not the LZ4 marker).
    fn plain_dat() -> Vec<u8> {
        let mut b = dat_header(0xC1);
        b.extend(dat_payload(0xC1));
        b
    }

    fn compressed_dat(payload: &[u8]) -> Vec<u8> {
        let compressed = lz4_flex::block::compress(payload);
        let mut b = dat_header(DATABASE_COMPRESSED_MARKER);
        b.extend(u32le(u32::try_from(payload.len()).unwrap()));
        b.extend(u32le(u32::try_from(compressed.len()).unwrap()));
        b.extend(compressed);
        b
    }

    fn assert_corrupted<T: std::fmt::Debug>(result: ParserResult<T>) {
        assert!(
            matches!(result, Err(ParserError::CorruptedData { .. })),
            "{result:?}"
        );
    }

    fn assert_invalid_magic<T: std::fmt::Debug>(result: ParserResult<T>) {
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn a_type_record_reads_alone_as_a_save_stores_it() {
        // The record of `dat_payload` after the type count, then a type with
        // the string indicator (a save writes both kinds).
        let payload = dat_payload(0xC1);
        let record = &payload[4..payload.len() - 1];
        let mut cursor = Cursor::new(record);
        let read = DbTypeDat::read(&mut cursor, WolfEncoding::Utf8).unwrap();
        assert_eq!(cursor.position(), u64::try_from(record.len()).unwrap());
        assert_eq!(read.fields_size, 4);
        assert_eq!(read.rows[1].int_values, [30, 20]);
        assert_eq!(read.rows[1].string_values[0].as_str(), "Ether");

        let mut indicated = DATABASE_TYPE_SEPARATOR.to_vec();
        indicated.extend(u32le(DATABASE_STRING_INDICATOR));
        indicated.extend(u32le(1));
        indicated.extend(wolf_str("extra"));
        indicated.extend(u32le(FIELD_INT_BASE));
        indicated.extend(u32le(1));
        indicated.extend(u32le(7));
        let read = DbTypeDat::read(&mut Cursor::new(&indicated), WolfEncoding::Utf8).unwrap();
        assert_eq!(read.rows[0].int_values, [7]);

        // Every shorter record ends inside a field: a truncation, never a
        // wrong value.
        for n in 0..record.len() {
            let error =
                DbTypeDat::read(&mut Cursor::new(&record[..n]), WolfEncoding::Utf8).unwrap_err();
            assert!(error.is_truncation(), "cut at {n}: {error:?}");
        }
        // A bad separator and an excessive row count are not.
        let mut bad = record.to_vec();
        bad[0] = 0;
        assert_invalid_magic(DbTypeDat::read(&mut Cursor::new(&bad), WolfEncoding::Utf8));
        let mut rows = DATABASE_TYPE_SEPARATOR.to_vec();
        rows.extend(u32le(0));
        rows.extend(u32le(0));
        rows.extend(u32le(u32::MAX));
        let error = DbTypeDat::read(&mut Cursor::new(&rows), WolfEncoding::Utf8).unwrap_err();
        assert!(!error.is_truncation(), "{error:?}");
    }

    #[test]
    fn parses_and_merges_plain_database() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        assert!(db.is_utf8);
        let items = db.get_type_by_name("Items").unwrap();
        assert_eq!(items.description.as_str(), "Consumables");
        assert_eq!(items.find_field_index("MP"), Some(2));
        assert_eq!(items.fields[0].string_args, vec![WolfString::new("choice")]);
        assert_eq!(items.fields[1].default_value, 5);
        assert_eq!(items.fields[3].field_type, 1);
        assert_eq!(
            items.get_row_by_name("Ether").unwrap().name.as_str(),
            "Ether"
        );
        assert!(items.get_row(2).is_none());
    }

    #[test]
    fn merge_assigns_value_indices() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        let slots: Vec<_> = db.types[0].fields.iter().map(|f| f.value_index).collect();
        assert_eq!(
            slots,
            vec![
                DbValueIndex::String(0),
                DbValueIndex::Int(0),
                DbValueIndex::Int(1),
                DbValueIndex::String(1),
                DbValueIndex::Unassigned,
            ]
        );

        // Before merge, nothing is assigned.
        let project = WolfDatabaseProject::from_bytes(&project(), true).unwrap();
        assert!(
            project.types[0]
                .fields
                .iter()
                .all(|f| f.value_index == DbValueIndex::Unassigned)
        );
    }

    #[test]
    fn decodes_index_infos() {
        assert_eq!(DbValueIndex::from_index_info(2003), DbValueIndex::String(3));
        assert_eq!(DbValueIndex::from_index_info(2000), DbValueIndex::String(0));
        assert_eq!(DbValueIndex::from_index_info(1999), DbValueIndex::Int(999));
        assert_eq!(DbValueIndex::from_index_info(1000), DbValueIndex::Int(0));
        assert_eq!(DbValueIndex::from_index_info(999), DbValueIndex::Unassigned);
        assert_eq!(DbValueIndex::from_index_info(0), DbValueIndex::Unassigned);
        assert_eq!(
            DbValueIndex::from_index_info(2999),
            DbValueIndex::String(999)
        );
        assert_eq!(
            DbValueIndex::from_index_info(3000),
            DbValueIndex::Unassigned
        );
        assert_eq!(
            DbValueIndex::from_index_info(u32::MAX),
            DbValueIndex::Unassigned
        );
    }

    #[test]
    fn unassigned_fields_take_no_row_bytes() {
        let type_record = |infos: &[u32], rows: u32, values: &[u8]| {
            let mut b = DATABASE_TYPE_SEPARATOR.to_vec();
            b.extend(u32le(0)); // name source
            b.extend(u32le(u32::try_from(infos.len()).unwrap()));
            b.extend(infos.iter().flat_map(|&info| u32le(info)));
            b.extend(u32le(rows));
            b.extend(values);
            b
        };
        let mut mixed_rows = Vec::new();
        for (number, text) in [(7, "a"), (8, "b")] {
            mixed_rows.extend(u32le(number));
            mixed_rows.extend(wolf_str(text));
        }
        let mut payload = u32le(3);
        payload.extend(type_record(&[0], 1, &[]));
        payload.extend(type_record(&[0, 1000, 2000, 3000], 2, &mixed_rows));
        payload.extend(type_record(&[1000], 1, &u32le(9)));
        payload.push(0xC1);
        let mut bytes = dat_header(0xC1);
        bytes.extend(payload);

        let types = WolfDatabaseDat::from_bytes(&bytes).unwrap().types;
        assert_eq!(types[0].fields_size, 1);
        assert_eq!(types[0].rows.len(), 1);
        assert!(types[0].rows[0].int_values.is_empty());
        assert!(types[0].rows[0].string_values.is_empty());
        assert_eq!(types[1].index_infos, [0, 1000, 2000, 3000]);
        for (row, (number, text)) in types[1].rows.iter().zip([(7, "a"), (8, "b")]) {
            assert_eq!(row.int_values, [number]);
            assert_eq!(row.string_values, [WolfString::new(text)]);
        }
        assert_eq!(types[2].rows[0].int_values, [9]);
    }

    #[test]
    fn raw_accessors_index_value_slots() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        let ether = db.types[0].get_row(1).unwrap();
        assert_eq!(ether.get_raw_int(0), Some(30));
        assert_eq!(ether.get_raw_int(1), Some(20));
        assert_eq!(ether.get_raw_int(2), None);
        assert_eq!(ether.get_raw_string(0), Some("Ether"));
        assert_eq!(ether.get_raw_string(1), Some("restores MP"));
        assert_eq!(ether.get_raw_string(2), None);
    }

    #[test]
    fn field_aware_accessors_resolve_mixed_fields() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        let items = &db.types[0];

        // Field 2 (MP) is int slot 1: a raw slot lookup by field index finds nothing.
        assert_eq!(items.get_int(1, 2), Some(20));
        assert_eq!(items.get_row(1).unwrap().get_raw_int(2), None);

        assert_eq!(items.get_string(0, 0), Some("Potion"));
        assert_eq!(items.get_int(0, 1), Some(50));
        assert_eq!(items.get_string(1, 3), Some("restores MP"));
        assert_eq!(items.get_int_by_name(1, "HP"), Some(30));
        assert_eq!(items.get_string_by_name(0, "Note"), Some("heals"));
        assert_eq!(items.get_value(1, 0), Some(DbValue::String("Ether")));
        assert_eq!(items.get_value(1, 2), Some(DbValue::Int(20)));

        let row = items.get_row(0).unwrap();
        assert_eq!(row.get_int(&items.fields[2]), Some(0));
        assert_eq!(row.get_string(&items.fields[3]), Some("heals"));
        assert_eq!(row.get_value(&items.fields[1]), Some(DbValue::Int(50)));
    }

    #[test]
    fn field_aware_accessors_reject_mismatches() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        let items = &db.types[0];

        // Kind mismatch.
        assert_eq!(items.get_int(0, 0), None);
        assert_eq!(items.get_string(0, 1), None);
        assert_eq!(items.get_int_by_name(0, "Name"), None);
        assert_eq!(items.get_string_by_name(0, "HP"), None);
        // Unassigned field.
        assert_eq!(items.get_value(0, 4), None);
        assert_eq!(items.get_int(0, 4), None);
        // Out-of-range row, field, or name.
        assert_eq!(items.get_value(2, 0), None);
        assert_eq!(items.get_value(0, 5), None);
        assert_eq!(items.get_int_by_name(0, "Missing"), None);

        // A slot beyond the row's values (corrupt index info) is None, not a panic.
        let mut field = items.fields[1].clone();
        field.value_index = DbValueIndex::Int(99);
        assert_eq!(items.get_row(0).unwrap().get_int(&field), None);
    }

    #[test]
    fn parses_compressed_dat() {
        let dat = WolfDatabaseDat::from_bytes(&compressed_dat(&dat_payload(0xC4))).unwrap();
        assert_eq!(dat.version, DATABASE_COMPRESSED_MARKER);
        assert_eq!(dat.types[0].index_infos, vec![2000, 1000, 1001, 2001]);
        assert_eq!(dat.types[0].rows.len(), 2);
    }

    #[test]
    fn rejects_corrupted_type_counts() {
        let mut project_bytes = project();
        project_bytes[..4].copy_from_slice(&u32le(u32::MAX));
        assert_corrupted(WolfDatabaseProject::from_bytes(&project_bytes, true));

        let mut payload = dat_payload(0xC4);
        payload[..4].copy_from_slice(&u32le(u32::MAX));
        assert_corrupted(WolfDatabaseDat::from_bytes(&compressed_dat(&payload)));

        // Within bounds but disagreeing between the two files.
        let mut two_types = project();
        two_types[..4].copy_from_slice(&u32le(2));
        two_types.extend(project()[4..].iter().copied());
        let project = WolfDatabaseProject::from_bytes(&two_types, true).unwrap();
        let dat = WolfDatabaseDat::from_bytes(&plain_dat()).unwrap();
        assert_corrupted(WolfDatabase::merge(project, dat));
    }

    #[test]
    fn rejects_bad_separator_magic() {
        let mut payload = dat_payload(0xC4);
        payload[4] = 0x00;
        assert_invalid_magic(WolfDatabaseDat::from_bytes(&compressed_dat(&payload)));
    }

    #[test]
    fn rejects_bad_dat_magic() {
        let mut bytes = plain_dat();
        bytes[1] = b'X';
        assert_invalid_magic(WolfDatabaseDat::from_bytes(&bytes));
    }

    #[test]
    fn rejects_bad_version_footer() {
        // Footer 0xC1 does not match the 0xC4 version marker.
        let bytes = compressed_dat(&dat_payload(0xC1));
        assert_invalid_magic(WolfDatabaseDat::from_bytes(&bytes));
    }

    #[test]
    fn rejects_implausible_lz4_sizes() {
        let mut bytes = dat_header(DATABASE_COMPRESSED_MARKER);
        bytes.extend(u32le(u32::MAX)); // dec_size
        bytes.extend(u32le(4)); // enc_size
        bytes.extend([0, 0, 0, 0]);
        assert_corrupted(WolfDatabaseDat::from_bytes(&bytes));

        // enc_size larger than the remaining file.
        let mut bytes = dat_header(DATABASE_COMPRESSED_MARKER);
        bytes.extend(u32le(16));
        bytes.extend(u32le(1000));
        bytes.extend([0, 0, 0, 0]);
        assert_corrupted(WolfDatabaseDat::from_bytes(&bytes));
    }

    #[test]
    fn rejects_encrypted_dat() {
        let mut bytes = plain_dat();
        bytes[0] = 0x01;
        assert!(matches!(
            WolfDatabaseDat::from_bytes(&bytes),
            Err(ParserError::Protected { .. })
        ));
    }

    #[test]
    fn rejects_truncated_input() {
        let project_bytes = project();
        for len in [0, 3, 10, project_bytes.len() - 1] {
            assert!(WolfDatabaseProject::from_bytes(&project_bytes[..len], true).is_err());
        }
        let dat = plain_dat();
        for len in [0, 5, 11, dat.len() - 1] {
            assert!(WolfDatabaseDat::from_bytes(&dat[..len]).is_err());
        }
    }
}
