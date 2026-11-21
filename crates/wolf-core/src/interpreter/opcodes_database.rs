//! Database commands: cell assignment and lookup (250), CSV import and export (251), dynamic rows (252),
//! queries (255) and made-up type edits (257).

use super::*;

/// The database a command 251 / 252 changes: bits 8..12 of its flags, the
/// variable database (the one that changes at run time) when they name none
/// of the three.
pub(super) fn write_kind(flags: i32) -> DbKind {
    DbKind::from_code((flags >> 8) & 0x0F).unwrap_or(DbKind::Variable)
}
/// The type name of a command 251 / 252 / 255: `str_args[1] ` when bit
/// 16 of the flags gives the type by name.
pub(super) fn type_name_arg(command: &EventCommand, flags: i32) -> Option<&str> {
    (flags & (1 << 16) != 0)
        .then(|| command.str_args.get(1).map(|s| s.as_str()))
        .flatten()
}
/// A cell address of `type_index` (resolved by the caller), with no names but
/// the type's.
pub(super) fn indexed_address(
    type_name: Option<&str>,
    type_index: i32,
    data: i32,
    field: i32,
) -> DbAddress<'_> {
    DbAddress {
        type_name,
        type_index,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: field,
    }
}
/// Most rows command 252 inserts or deletes at once.
pub(super) const MAX_DYNAMIC_ROWS: i32 = 100;
/// Command 252: `[type, row, column, flags, count]` (confirmed in Game.exe). The
/// action is `(flags >> 12) & 0x0F`: `0` inserts `count` default rows at
/// `row` (a row past the last appends), `1` deletes up to `count` rows from
/// `row`, `2` copies row `count` (the fifth argument is the *source row* here,
/// not held to `1..=100`; the third argument is ignored) over row `row` (a
/// destination past the last row grows the type), `3` sorts `count` rows from
/// `row` by the field `column` (see `Databases::sort_rows`). For actions 0 and
/// 1 `count` is held to `1..=100`. The type is given by name (bit 16, `str_args[1]`) or
/// index; the database is the one in bits 8..12 (the variable database
/// otherwise; a 3.3 game's CE 8 `[1, 1600015, 0, 69632, 1]` deletes the row
/// `C[15]` of type `InputTarget`, whose flags are `0x11000`).
/// Other actions are skipped (false).
pub(super) fn apply_dynamic_rows(command: &EventCommand, scope: &mut Scope<'_>) -> bool {
    let [type_index, row, column, flags, count, ..] = command.int_args.as_slice() else {
        return false;
    };
    let kind = write_kind(*flags);
    let address = indexed_address(
        type_name_arg(command, *flags),
        scope.get_int(*type_index),
        -1,
        -1,
    );
    let Some(type_index) = scope.dbs.type_index(kind, &address) else {
        return false;
    };
    // The fifth argument is a row count (0, 1, 3) or the source row (2).
    let wanted = scope.get_int(*count);
    let count = usize::try_from(wanted.clamp(1, MAX_DYNAMIC_ROWS)).unwrap_or(1);
    // A negative row names none: an insert appends, a delete does nothing.
    let row = usize::try_from(scope.get_int(*row)).unwrap_or(usize::MAX);
    match (*flags >> 12) & 0x0F {
        0 => scope.dbs.insert_rows(kind, type_index, row, count),
        1 => scope.dbs.remove_rows(kind, type_index, row, count),
        2 => {
            let source = usize::try_from(wanted).ok();
            let target = (row != usize::MAX).then_some(row);
            // A source or target row that is missing copies nothing and
            // is not an error.
            if let Some((source, target)) = source.zip(target) {
                scope.dbs.copy_row(kind, type_index, source, target);
            }
            true
        }
        // Sort `count` rows from `row` by field `column` (not held to
        // `MAX_DYNAMIC_ROWS`; the rows there are bound it). Bits 20..24 of
        // the flags give the order: 1 descending, else ascending.
        3 => {
            let column = usize::try_from(scope.get_int(*column)).unwrap_or(usize::MAX);
            let descending = (*flags >> 20) & 0x0F == 1;
            let rows = usize::try_from(wanted).unwrap_or(0);
            // A negative start names no row, so there is nothing to sort.
            row == usize::MAX
                || scope
                    .dbs
                    .sort_rows(kind, type_index, row, rows, column, descending)
        }
        _ => false,
    }
}
/// The flag a CSV cell starts with when it holds the row's name (the export adds it at the end
/// of each row).
pub(super) const CSV_DATA_NAME_FLAG: &str = "<<!--DATANAME--!>>";
/// What the export writes for a comma inside a row's name.
pub(super) const CSV_COMMA: &str = "<<COMMA>>";
/// Command 251: `[type, _, _, flags, dest]` with the file in `str_args[0]`
/// (value codes expanded). Loads a `.csv` file into the type: the first
/// record is a header of field names and is skipped, then record `r`, column
/// `c` sets field `c` of row `r` (a number field takes the cells that parse
/// as numbers), the type growing to hold the rows. Cells follow RFC 4180
/// (quotes, doubled quotes, line breaks inside quotes), as a Pro game's
/// language files do. `dest` reads 0 once loaded, and -1 when the file is
/// missing, not a `.csv`, or no host reads files: the game goes on, as with
/// an optional translation file. A cell holding `<<!--DATANAME--!>>` gives its row a name (the text
/// after the flag, `<<COMMA>>` read as a comma) instead of setting a field. Provisional: how Game.exe treats surplus
/// stored rows, row names and the flags' other bits is not confirmed.
pub(super) fn apply_database_file_io(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    strings: &StringServices,
) -> bool {
    let [type_index, _, _, flags, dest, ..] = command.int_args.as_slice() else {
        return false;
    };
    let path = command.str_args.first().map_or("", |s| s.as_str());
    let path = expand_values(path, |name, arg| scope.value(name, arg));
    let bytes = Some(&path)
        .filter(|path| path.to_ascii_lowercase().ends_with(".csv"))
        .and_then(|path| strings.read_file(path));
    let Some(bytes) = bytes else {
        scope.set_int(*dest, -1);
        return true;
    };
    let kind = write_kind(*flags);
    let type_name = type_name_arg(command, *flags);
    let type_index = scope.get_int(*type_index);
    let text = decode_file(&bytes, 0);
    // The header line names the fields; the records after it are the rows.
    for (row, record) in parse_csv(&text).iter().skip(1).enumerate() {
        let Ok(row) = i32::try_from(row) else {
            break;
        };
        let address = |field: i32| indexed_address(type_name, type_index, row, field);
        let Some(type_slot) = scope.dbs.type_index(kind, &address(0)) else {
            break;
        };
        // The type grows to hold the file's rows.
        let rows = scope.dbs.row_count(kind, type_slot).unwrap_or(0);
        let wanted = usize::try_from(row).map_or(0, |row| row.saturating_add(1));
        if wanted > rows {
            scope
                .dbs
                .insert_rows(kind, type_slot, rows, wanted.saturating_sub(rows));
        }
        // The cell flagged `<<!--DATANAME--!>>` is the row's name, not a field's: the cells
        // around it keep their field numbers.
        let mut cells = Vec::with_capacity(record.len());
        for cell in record {
            match cell.split_once(CSV_DATA_NAME_FLAG) {
                Some((_, name)) => {
                    let name = name.replace(CSV_COMMA, ",");
                    if let Ok(row) = usize::try_from(row) {
                        scope.dbs.set_data_name(kind, type_slot, row, &name);
                    }
                }
                None => cells.push(cell),
            }
        }
        for (field, cell) in cells.into_iter().enumerate() {
            let Some(is_string) = scope.dbs.field_is_string(kind, type_slot, field) else {
                break;
            };
            let value = if is_string {
                Some(DbCell::Str(cell.clone()))
            } else {
                cell.trim().parse().ok().map(DbCell::Int)
            };
            if let (Some(value), Ok(field)) = (value, i32::try_from(field)) {
                scope.dbs.set(kind, &address(field), value);
            }
        }
    }
    scope.set_int(*dest, 0);
    true
}
/// The records of CSV `text` (RFC 4180): cells split at commas, records at
/// line breaks, a quoted cell holding commas, line breaks and `""` for `"`.
/// A trailing line break ends the last record; it does not start another.
pub(super) fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut pending = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        pending = true;
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, _) => cell.push(c),
            (false, '"') => quoted = true,
            (false, ',') => record.push(std::mem::take(&mut cell)),
            (false, '\r') => {}
            (false, '\n') => {
                record.push(std::mem::take(&mut cell));
                records.push(std::mem::take(&mut record));
                pending = false;
            }
            (false, _) => cell.push(c),
        }
    }
    if pending {
        record.push(cell);
        records.push(record);
    }
    records
}
/// Command 257: `[type, row, field, flags, count]` on a made-up (`TempDB`)
/// type (confirmed in Game.exe 3.691 and a 3.x game's own build; other eras are
/// unconfirmed). The type is `str_args[1]` (value codes
/// expanded) when bit 16 of the flags is set, else the string variable
/// `type` names, else the number `type` reads, as text. The action is
/// `(flags >> 12) & 0x0F`: `0` inserts `count` empty rows, `1` deletes up to
/// `count` rows, `2` copies row `count` over row `row`, `3` sorts `count`
/// rows from `row` by the field `field` (descending when bits 20..24 are
/// not 0). Bits 24..28 other than 0 make it act on the cells of row `row`
/// instead, from the field `field` (a sort orders the cells by value). A
/// negative `row` (or `field` in cell mode) changes nothing; `count` below 1
/// makes an insert, delete or sort do nothing. Other actions are skipped
/// (false).
pub(super) fn apply_temp_db_edit(command: &EventCommand, scope: &mut Scope<'_>) -> bool {
    let [type_arg, row, field, flags, count, ..] = command.int_args.as_slice() else {
        return false;
    };
    let name = if let Some(name) = type_name_arg(command, *flags) {
        expand_values(name, |name, arg| scope.value(name, arg))
    } else {
        scope
            .get_string(*type_arg)
            .unwrap_or_else(|| scope.get_int(*type_arg).to_string())
    };
    let count = scope.get_int(*count);
    let on_cells = (*flags >> 24) & 0x0F != 0;
    let wanted = usize::try_from(count).unwrap_or(0);
    let edit = match (*flags >> 12) & 0x0F {
        0 => DynamicEdit::Insert(wanted),
        1 => DynamicEdit::Delete(wanted),
        2 => DynamicEdit::Copy(wanted),
        3 => DynamicEdit::Sort {
            count: wanted,
            descending: (*flags >> 20) & 0x0F != 0,
        },
        _ => return false,
    };
    // Counts of 0 or less do nothing (a copy's `count` is a row, held to 0).
    if wanted == 0 && !matches!(edit, DynamicEdit::Copy(_)) {
        return true;
    }
    let (Ok(row), field) = (usize::try_from(scope.get_int(*row)), scope.get_int(*field)) else {
        return true;
    };
    let field = usize::try_from(field);
    let dynamic = &mut scope.dbs.dynamic;
    if on_cells {
        if let Ok(field) = field {
            dynamic.edit_cells(&name, row, field, edit);
        }
    } else {
        dynamic.edit_rows(&name, row, edit, field.unwrap_or(0));
    }
    true
}
/// Command 250's data or field index meaning "all" in a write.
pub(super) const DB_RESET: i32 = -2;
/// Command 250's data index that reads a name instead of a cell.
pub(super) const DB_FIELD_NAME_DATA: i32 = -3;
/// A command 250 write whose data or field is `-2`:
/// a reset to the field defaults, whatever the value,
/// operator and field. Data `-2` resets the whole type
/// ([`Databases::reset_variable_type`]), else field `-2` resets the row
/// ([`Databases::reset_variable_row`]). Both act on the variable database,
/// at the type index resolved in the database the flags
/// name. Sample Game CE 82 line 4 `[16, -2, 47, ..]` "empties the shop's
/// goods"; CE 144 line 11 `[10, C0, -2, ..]` clears a battle slot before
/// filling it.
pub(super) fn reset_database(address: &DbAddress<'_>, kind: DbKind, dbs: &mut Databases) -> bool {
    let Some(type_index) = dbs.type_index(kind, address) else {
        return false;
    };
    if address.data_index == DB_RESET {
        dbs.reset_variable_type(type_index)
    } else {
        dbs.data_index(kind, address)
            .is_some_and(|row| dbs.reset_variable_row(type_index, row))
    }
}
/// `=` or `+=` (append) on a string cell.
pub(super) fn string_op(op: i32, current: String, text: &str) -> Option<DbCell> {
    match op {
        0 => Some(DbCell::Str(text.to_owned())),
        1 => Some(DbCell::Str(current + text)),
        _ => None,
    }
}
/// What a command 140 asks for.
pub(super) enum Sound {
    Effect(SoundEffect),
    /// A BGM change, with the BGM list row now playing (`None`: not a
    /// list row).
    Music(BgmChange, Option<i32>),
    /// A sound-effect stop.
    Request(AudioRequest),
    /// A BGS change, with the BGS list row now playing on its channel
    /// (`None`: a stop, or a file named by the game).
    Background(AudioRequest, Option<i32>),
    /// Nothing the engine does: preloading (action 1), freeing (2, 3), a
    /// row below -1.
    Nothing,
}
