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

use crate::bounded::{read_count, read_lz4_envelope};
use crate::error::{ParserError, ParserResult};
use crate::text::{WolfEncoding, WolfString};

pub const DATABASE_MODE_UTF8_BYTE: u8 = 0x55;
pub const DATABASE_COMPRESSED_MARKER: u8 = 0xC4;
pub const DATABASE_TYPE_SEPARATOR: [u8; 4] = [0xFE, 0xFF, 0xFF, 0xFF];
pub const DATABASE_STRING_INDICATOR: u32 = 0x0001_D4C0;

pub const FIELD_INT_BASE: u32 = 1000;
pub const FIELD_STRING_BASE: u32 = 2000;

/// `.dat` magic with the mode byte (index 5) zeroed.
const DAT_MAGIC: [u8; 9] = *b"W\0\0OL\0FM\0";
const DAT_MAGIC_MODE_INDEX: usize = 5;

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
const MAX_TYPES: usize = 1024;
const MAX_FIELDS: usize = 4096;
const MAX_ROWS: usize = 65536;
const MAX_ARGS: usize = 65536;

const PROJECT_FILE: &str = "Database (.project)";
const DAT_FILE: &str = "Database (.dat)";

/// Field schema and metadata from `.project`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbFieldSchema {
    pub name: WolfString,
    pub field_type: u8,
    pub unknown1: WolfString,
    pub string_args: Vec<WolfString>,
    pub int_args: Vec<u32>,
    pub default_value: u32,
}

/// A Database Type schema definition from `.project`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTypeSchema {
    pub name: WolfString,
    pub fields: Vec<DbFieldSchema>,
    pub data_names: Vec<WolfString>,
    pub description: WolfString,
}

/// Standalone parser for `<Name>.project` schema definitions.
///
/// The file has no mode byte; pass the encoding of the matching `.dat`
/// ([`WolfDatabaseDat::is_utf8`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabaseProject {
    pub types: Vec<DbTypeSchema>,
}

impl WolfDatabaseProject {
    pub fn from_bytes(bytes: &[u8], is_utf8: bool) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor, is_utf8)
    }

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
    pub int_values: Vec<i32>,
    pub string_values: Vec<WolfString>,
}

/// A Database Type record set from `.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTypeDat {
    pub fields_size: u32,
    /// Per field: `FIELD_INT_BASE + slot` for an int value, `FIELD_STRING_BASE + slot`
    /// for a string value, where `slot` indexes the row's value list.
    pub index_infos: Vec<u32>,
    pub rows: Vec<DbRawDataRow>,
}

/// Standalone parser for `<Name>.dat` binary instance files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabaseDat {
    pub is_utf8: bool,
    pub version: u8,
    pub types: Vec<DbTypeDat>,
}

impl WolfDatabaseDat {
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let indicator = u8::read_le(reader)?;
        if indicator != 0 {
            return Err(ParserError::Unsupported {
                file: DAT_FILE,
                details: format!(
                    "Encrypted Database files (indicator {indicator:#04X}) are not supported"
                ),
            });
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
        let count =
            |r: &mut Cursor<&[u8]>, what: &str, max: usize| read_count(r, DAT_FILE, what, max);

        let type_count = count(p, "type count", MAX_TYPES)?;
        let mut types = Vec::with_capacity(type_count);
        for _ in 0..type_count {
            let mut separator = [0u8; 4];
            p.read_exact(&mut separator)?;
            if separator != DATABASE_TYPE_SEPARATOR {
                return Err(ParserError::InvalidMagic {
                    file: DAT_FILE,
                    expected: format!("{DATABASE_TYPE_SEPARATOR:02X?}"),
                    found: format!("{separator:02X?}"),
                });
            }

            let unknown1 = u32::read_le(p)?;
            let fields_size = count(p, "fields size", MAX_FIELDS)?;
            if unknown1 == DATABASE_STRING_INDICATOR {
                let _unknown2 = read_str(p, encoding)?;
            }

            let index_infos = read_u32s(p, fields_size)?;
            let int_count = index_infos
                .iter()
                .filter(|&&info| info < FIELD_STRING_BASE)
                .count();
            let string_count = index_infos.len() - int_count;

            let data_count = count(p, "data row count", MAX_ROWS)?;
            let mut rows = Vec::with_capacity(data_count);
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

            types.push(DbTypeDat {
                // Bounded by MAX_FIELDS above, so this cannot truncate.
                fields_size: u32::try_from(fields_size).unwrap_or(u32::MAX),
                index_infos,
                rows,
            });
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
    pub name: WolfString,
    pub int_values: Vec<i32>,
    pub string_values: Vec<WolfString>,
}

impl DbDataEntry {
    /// Int value at `index` in this row's int list (a value slot, not a field index).
    pub fn get_int(&self, index: usize) -> Option<i32> {
        self.int_values.get(index).copied()
    }

    /// String value at `index` in this row's string list (a value slot, not a field index).
    pub fn get_string(&self, index: usize) -> Option<&str> {
        self.string_values.get(index).map(WolfString::as_str)
    }
}

/// Merged high-level Database Type with schema names and row data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbType {
    pub name: WolfString,
    pub description: WolfString,
    pub fields: Vec<DbFieldSchema>,
    pub data: Vec<DbDataEntry>,
}

impl DbType {
    pub fn find_field_index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name.as_str() == name)
    }

    pub fn get_row(&self, index: usize) -> Option<&DbDataEntry> {
        self.data.get(index)
    }

    pub fn get_row_by_name(&self, name: &str) -> Option<&DbDataEntry> {
        self.data.iter().find(|d| d.name.as_str() == name)
    }
}

/// Merged high-level WOLF RPG Database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfDatabase {
    pub is_utf8: bool,
    pub types: Vec<DbType>,
}

impl WolfDatabase {
    /// Parses a `.project` / `.dat` pair, decoding the project with the `.dat`'s encoding.
    pub fn from_bytes(project: &[u8], dat: &[u8]) -> ParserResult<Self> {
        let dat = WolfDatabaseDat::from_bytes(dat)?;
        let project = WolfDatabaseProject::from_bytes(project, dat.is_utf8)?;
        Self::merge(project, dat)
    }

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
            .map(|(schema, dat_type)| {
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
                }
            })
            .collect();

        Ok(Self {
            is_utf8: dat.is_utf8,
            types,
        })
    }

    pub fn get_type(&self, index: usize) -> Option<&DbType> {
        self.types.get(index)
    }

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

    /// One type "Items": fields HP (int slot 0) and Name (string slot 0), rows
    /// "Potion" and "Ether", one choice string on HP.
    fn project() -> Vec<u8> {
        let mut b = u32le(1);
        b.extend(wolf_str("Items"));
        b.extend(u32le(2));
        b.extend(wolf_str("HP"));
        b.extend(wolf_str("Name"));
        b.extend(u32le(2));
        b.extend(wolf_str("Potion"));
        b.extend(wolf_str("Ether"));
        b.extend(wolf_str("Consumables"));
        b.extend(u32le(2));
        b.extend([0x00, 0x01]); // field types
        b.extend(u32le(0)); // unknown1
        b.extend(u32le(1)); // string args: HP has one
        b.extend(u32le(1));
        b.extend(wolf_str("choice"));
        b.extend(u32le(0)); // int args
        b.extend(u32le(2)); // defaults
        b.extend(u32le(5));
        b.extend(u32le(0));
        b
    }

    /// The `.dat` payload matching [`project`], ending with `footer`.
    fn dat_payload(footer: u8) -> Vec<u8> {
        let mut b = u32le(1);
        b.extend(DATABASE_TYPE_SEPARATOR);
        b.extend(u32le(0)); // unknown1
        b.extend(u32le(2)); // fields size
        b.extend(u32le(FIELD_INT_BASE));
        b.extend(u32le(FIELD_STRING_BASE));
        b.extend(u32le(2)); // rows
        b.extend(u32le(50));
        b.extend(wolf_str("Potion"));
        b.extend(u32le(30));
        b.extend(wolf_str("Ether"));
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
    fn parses_and_merges_plain_database() {
        let db = WolfDatabase::from_bytes(&project(), &plain_dat()).unwrap();
        assert!(db.is_utf8);
        let items = db.get_type_by_name("Items").unwrap();
        assert_eq!(items.description.as_str(), "Consumables");
        assert_eq!(items.find_field_index("Name"), Some(1));
        assert_eq!(items.fields[0].string_args, vec![WolfString::new("choice")]);
        assert_eq!(items.fields[0].default_value, 5);
        assert_eq!(items.fields[1].field_type, 1);

        let ether = items.get_row_by_name("Ether").unwrap();
        assert_eq!(ether.get_int(0), Some(30));
        assert_eq!(ether.get_string(0), Some("Ether"));
        assert_eq!(items.get_row(0).unwrap().get_int(0), Some(50));
        assert!(items.get_row(2).is_none());
    }

    #[test]
    fn parses_compressed_dat() {
        let dat = WolfDatabaseDat::from_bytes(&compressed_dat(&dat_payload(0xC4))).unwrap();
        assert_eq!(dat.version, DATABASE_COMPRESSED_MARKER);
        assert_eq!(dat.types[0].index_infos, vec![1000, 2000]);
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
            Err(ParserError::Unsupported { .. })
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
