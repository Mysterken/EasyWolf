//! Database commands: cell assignment and lookup (250), CSV import and export (251), dynamic rows (252),
//! queries (255) and made-up type edits (257).

use super::*;
use crate::database::VARIABLE_DB_MAX_ROWS;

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
/// Command 252: `[type, row, column, flags, count]` (confirmed in Game.exe). The
/// action is `(flags >> 12) & 0x0F`: `0` inserts `count` default rows at
/// `row` (a row past the last appends), stopping at [`VARIABLE_DB_MAX_ROWS`]
/// rows, `1` deletes up to `count` rows from `row`, `2` copies row `count` (the
/// fifth argument is the *source row* here, a negative one row 0; the third
/// argument is ignored) over row `row` (a destination past the last row grows
/// the type), `3` sorts `count` rows from `row` by the field `column` (see
/// `Databases::sort_rows`). A `count` of 0 or less inserts, deletes and sorts
/// nothing. The type is given by name (bit 16, `str_args[1]`) or index; the
/// database is the one in bits 8..12 (the variable database otherwise; a 3.3
/// game's CE 8 `[1, 1600015, 0, 69632, 1]` deletes the row `C[15]` of type
/// `InputTarget`, whose flags are `0x11000`).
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
    let count = usize::try_from(wanted).unwrap_or(0);
    // A negative row names none: an insert appends, a delete does nothing.
    let row = usize::try_from(scope.get_int(*row)).unwrap_or(usize::MAX);
    match (*flags >> 12) & 0x0F {
        0 => {
            let rows = scope.dbs.row_count(kind, type_index).unwrap_or(0);
            let count = count.min(VARIABLE_DB_MAX_ROWS.saturating_sub(rows));
            count == 0 || scope.dbs.insert_rows(kind, type_index, row, count)
        }
        1 => count == 0 || scope.dbs.remove_rows(kind, type_index, row, count),
        2 => {
            // A source or target row that is missing copies nothing and
            // is not an error.
            if row != usize::MAX {
                scope.dbs.copy_row(kind, type_index, count, row);
            }
            true
        }
        // Sort `count` rows from `row` by field `column` (the rows there are
        // bound it). Bits 20..24 of the flags give the order: 1 descending,
        // else ascending.
        3 => {
            let column = usize::try_from(scope.get_int(*column)).unwrap_or(usize::MAX);
            let descending = (*flags >> 20) & 0x0F == 1;
            // A negative start names no row, so there is nothing to sort.
            row == usize::MAX
                || scope
                    .dbs
                    .sort_rows(kind, type_index, row, count, column, descending)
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
        if !load_csv_record(scope, kind, (type_name, type_index), row, record) {
            break;
        }
    }
    scope.set_int(*dest, 0);
    true
}
/// CSV record `record` into row `row` of the type `(name, index)` of database `kind`
/// (command 251), the type growing to hold it; `false` when the type is missing, which
/// ends the load.
fn load_csv_record(
    scope: &mut Scope<'_>,
    kind: DbKind,
    (type_name, type_index): (Option<&str>, i32),
    row: i32,
    record: &[String],
) -> bool {
    let address = |field: i32| indexed_address(type_name, type_index, row, field);
    let Some(type_slot) = scope.dbs.type_index(kind, &address(0)) else {
        return false;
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

/// Command 250: `[type, data, field, flags, value]`, with names in
/// `str_args[1..4]`. Decoded from the Sample Game's 3,000-odd database
/// operations against the databases that hold each named type:
///
/// - bits 8..12: the database ([`DbKind`]: 0 variable, 1 system, 2 user);
/// - bits 12..16: `1` reads the cell into reference `value` (applying the
///   [`assign`] operator to it), `0` writes `value` to the cell (applying the
///   operator to the cell);
/// - bits 4..8: the [`assign`] operator ("between 0 and the maximum
///   quantity" is `6` with 0, then `7` with the maximum);
/// - bits 0..4: `0` numbers, `1` the same through "Use Variable[X]" (a write's
///   `value` is first read as a variable number, `X`, and the cell takes what
///   variable `X` holds), or `2` writing the literal `str_args[0]` to a
///   string cell (`=` or `+=`);
/// - bits 16, 17, 18: type, data, field given by name (else by index; the
///   indices resolve as references).
///
/// Other forms are skipped (false).
///
/// `miss` is set when the type, row or field the command names is not in the database and the
/// command took its fallback ([`BehaviorAnomaly::DatabaseLookupMiss`]).
pub(super) fn apply_database_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    compat: CompatProfile,
    miss: &mut bool,
) -> bool {
    let args = &command.int_args;
    let (Some(&flags), Some(kind)) = (
        args.get(3),
        args.get(3)
            .and_then(|flags| DbKind::from_code((flags >> 8) & 0x0F)),
    ) else {
        return false;
    };
    if flags >> 19 != 0 {
        return false;
    }
    let slot = |mask: i32, int_slot: usize, str_slot: usize| {
        address_slot(command, scope, flags & mask != 0, int_slot, str_slot)
    };
    let (type_name, type_index) = slot(1 << 16, 0, 1);
    // Command 255 expands value codes in a literal type name (`\cself[9]`).
    let type_name = if command.command_type == OPCODE_DB_QUERY
        && flags & (1 << 16) != 0
        && let Some(name) = type_name.as_deref()
        && name.contains('\\')
    {
        Some(expand_values(name, |name, arg| scope.value(name, arg)))
    } else {
        type_name
    };
    let (data_name, data_index) = slot(1 << 17, 1, 2);
    let (field_name, field_index) = slot(1 << 18, 2, 3);
    let address = DbAddress {
        type_name: type_name.as_deref(),
        type_index,
        data_name: data_name.as_deref(),
        data_index,
        field_name: field_name.as_deref(),
        field_index,
    };
    let op = (flags >> 4) & 0x0F;
    let mode = (flags >> 12) & 0x0F;
    // Kind 3 with a type no database has: the types the game makes up.
    if (flags >> 8) & 0x0F == DYNAMIC_KIND
        && let Some(name) = address.type_name
        && !scope.dbs.variable_has_type(name)
    {
        return apply_dynamic_operation(command, scope, name, &address, (op, mode, flags & 0x0F));
    }
    if mode == 0 && [args.get(1), args.get(2)].contains(&Some(&DB_RESET)) {
        return reset_database(&address, kind, scope.dbs);
    }
    match (mode, flags & 0x0F) {
        // Read the cell into `value`; with the low nibble 1 ("Use Variable[X]")
        // `value` is the variable whose value names the one that takes the read.
        (1, low) => {
            return read_database_cell(command, scope, kind, &address, (op, low), (compat, miss));
        }
        // Write `value` (a number, or a string reference) to the cell; with the low nibble 1
        // ("Use Variable[X]") `value` names the variable whose value names the one written.
        (0, low @ (0 | 1)) => {
            let Some(&raw) = args.get(4) else {
                return false;
            };
            let raw = if low == 1 { scope.get_int(raw) } else { raw };
            *miss |= !write_database_cell(scope, kind, &address, op, raw);
        }
        // Write the literal string.
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            let text = expand_values(text, |name, arg| scope.value(name, arg));
            if let Some(found) = scope.dbs.get(kind, &address)
                && let Some(cell) = text_into_cell(op, found, &text)
            {
                scope.dbs.set(kind, &address, cell);
            }
        }
        _ => return false,
    }
    true
}

/// One address slot of command 250 / 255: the literal name `str_args[str_slot]` when its
/// flag is set (`literal`), else a string variable operand names it (index 0), else the
/// operand `int_args[int_slot]` is an index (-1 when missing).
fn address_slot(
    command: &EventCommand,
    scope: &Scope<'_>,
    literal: bool,
    int_slot: usize,
    str_slot: usize,
) -> (Option<String>, i32) {
    let args = &command.int_args;
    if literal {
        let name = command
            .str_args
            .get(str_slot)
            .map(|s| s.as_str().to_owned());
        let index = args.get(int_slot).map_or(-1, |&raw| scope.get_int(raw));
        return (name, index);
    }
    match args.get(int_slot) {
        Some(&raw) => match scope.get_string(raw) {
            Some(text) => (Some(text), 0),
            None => (None, scope.get_int(raw)),
        },
        None => (None, -1),
    }
}

/// Command 250's write of reference `raw` into the cell at `address` through operator
/// `op`. A string source has its value codes expanded; the cell takes the source
/// converted to its own type. False when the cell is not there.
fn write_database_cell(
    scope: &mut Scope<'_>,
    kind: DbKind,
    address: &DbAddress<'_>,
    op: i32,
    raw: i32,
) -> bool {
    let Some(found) = scope.dbs.get(kind, address) else {
        return false;
    };
    let cell = match scope.get_string(raw) {
        Some(text) => {
            let text = expand_values(&text, |name, arg| scope.value(name, arg));
            text_into_cell(op, found, &text)
        }
        None => {
            let value = scope.get_int(raw);
            match found {
                DbCell::Int(cell) => assign(op, cell, value).map(DbCell::Int),
                DbCell::Str(cell) => string_op(op, cell, &value.to_string()),
            }
        }
    };
    if let Some(cell) = cell {
        scope.dbs.set(kind, address, cell);
    }
    true
}

/// `cell` after operator `op` with the string source `text`: a number cell takes
/// the number `text` starts with.
fn text_into_cell(op: i32, cell: DbCell, text: &str) -> Option<DbCell> {
    match cell {
        DbCell::Int(cell) => assign(op, cell, parse_leading_int(text)).map(DbCell::Int),
        DbCell::Str(cell) => string_op(op, cell, text),
    }
}

/// The read of command 250 (`mode` 1): the cell into reference `value`.
/// False when the command has no `value`.
pub(super) fn read_database_cell(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    kind: DbKind,
    address: &DbAddress<'_>,
    (op, low): (i32, i32),
    (compat, miss): (CompatProfile, &mut bool),
) -> bool {
    let args = &command.int_args;
    let Some(&dest) = args.get(4) else {
        return false;
    };
    let dest = if low == 1 {
        let reference = scope.get_int(dest);
        if reference < FIRST_REFERENCE {
            reference.saturating_add(NORMAL_VARIABLE_BASE)
        } else {
            reference
        }
    } else {
        dest
    };
    if let Some(mut read) = scope.dbs.name_read(kind, address) {
        // Ver 3.40+: a by-name `-3` read that finds nothing gives -1 to a number.
        if matches!(read, NameRead::Missing) {
            *miss = true;
            if compat.missing_name_reads_minus_one && reads_by_name(address) {
                read = NameRead::Index(-1);
            }
        }
        if store_name_read(scope, dest, op, read) {
            return true;
        }
    }
    match scope.dbs.get(kind, address) {
        Some(DbCell::Int(cell)) => {
            if let Some(result) = assign(op, scope.get_int(dest), cell) {
                scope.set_int(dest, result);
            }
        }
        Some(DbCell::Str(cell)) => read_string_cell(scope, address, dest, op, &cell),
        None => {
            *miss = true;
            // Command 250 reads a missing user or system cell as 0 into a number.
            if command.command_type == OPCODE_DATABASE
                && matches!(kind, DbKind::User | DbKind::System)
                && [address.type_index, address.data_index, address.field_index]
                    .iter()
                    .all(|&index| index >= 0)
                && scope.get_string(dest).is_none()
                && let Some(result) = assign(op, scope.get_int(dest), 0)
            {
                scope.set_int(dest, result);
            }
        }
    }
    true
}

/// Whether a `-3` read of `address` reads by name: the slots that read `-3` without a
/// name leave the one before them to name the read.
fn reads_by_name(address: &DbAddress<'_>) -> bool {
    match (
        address.data_index == DB_FIELD_NAME_DATA && address.data_name.is_none(),
        address.field_index == DB_FIELD_NAME_DATA && address.field_name.is_none(),
    ) {
        (true, true) => address.type_name.is_some(),
        (false, true) => address.data_name.is_some(),
        (true, false) => address.field_name.is_some(),
        (false, false) => false,
    }
}

/// Command 250's read of the string cell `cell` into `dest`: `=` (`op` 0) or `+=` (1).
/// The cell's value codes are expanded as the reader sees them.
fn read_string_cell(
    scope: &mut Scope<'_>,
    address: &DbAddress<'_>,
    dest: i32,
    op: i32,
    cell: &str,
) {
    let cell = &expand_values(cell, |name, arg| scope.value(name, arg));
    match op {
        0 => {
            // A number takes the index of the field whose name a
            // read of data `-3` gives (Game.exe, command 250).
            let field = (address.data_index == DB_FIELD_NAME_DATA
                && address.data_name.is_none()
                && address.field_name.is_none())
            .then_some(address.field_index)
            .filter(|field| *field >= 0);
            if !scope.set_string(dest, cell)
                && let Some(field) = field
            {
                scope.set_int(dest, field);
            }
        }
        1 => {
            let mut current = scope.get_string(dest).unwrap_or_default();
            current.push_str(cell);
            scope.set_string(dest, &current);
        }
        _ => {}
    }
}

/// Command 250's read of a `-3` name ([`Databases::name_read`]) into
/// `dest`: an index goes to a number variable through the [`assign`] operator
/// `op` (a string variable takes none); a name goes to a string variable
/// through `=` (`0`) or `+=` (`1`). False when a name is read into a number
/// variable, which the caller then serves from the cell as it always did.
pub(super) fn store_name_read(scope: &mut Scope<'_>, dest: i32, op: i32, read: NameRead) -> bool {
    let current = scope.get_string(dest);
    match read {
        NameRead::Missing => {}
        NameRead::Index(index) => {
            if current.is_none()
                && let Some(result) = assign(op, scope.get_int(dest), index)
            {
                scope.set_int(dest, result);
            }
        }
        NameRead::Name(name) => {
            let Some(current) = current else {
                return false;
            };
            let name = expand_values(&name, |name, arg| scope.value(name, arg));
            match op {
                0 => scope.set_string(dest, &name),
                1 => scope.set_string(dest, &(current + &name)),
                _ => false,
            };
        }
    }
    true
}

/// The database kind code (flags bits 8..12) of the types a game makes up
/// ([`crate::database::DynamicTypes`]) when no database has the named type.
pub(super) const DYNAMIC_KIND: i32 = 3;

/// Command 250 or 255 on a type of [`crate::database::DynamicTypes`]:
/// the tuple is the operator (bits 4..8), the mode (bit 12, `1` reads) and the
/// low nibble (`1` writes through "Use Variable[X]", `2` writes the literal `str_args[0]`). A write makes the cell,
/// an operator reading a missing cell as 0 (or empty); a read of a cell
/// never written gives a number 0 (a string destination is left); data `-2` drops the type and field
/// `-2` empties the row.
pub(super) fn apply_dynamic_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    name: &str,
    address: &DbAddress<'_>,
    (op, mode, low): (i32, i32, i32),
) -> bool {
    let (row, field) = (address.data_index, address.field_index);
    if mode == 0 && row == DB_RESET {
        scope.dbs.dynamic.reset_type(name);
        return true;
    }
    if mode == 0 && field == DB_RESET {
        scope.dbs.dynamic.reset_row(name, row);
        return true;
    }
    let current = scope.dbs.dynamic.get(name, row, field);
    match (mode, low) {
        (1, _) => {
            let Some(&dest) = command.int_args.get(4) else {
                return false;
            };
            read_dynamic_cell(scope, dest, op, current);
        }
        (0, low @ (0 | 1)) => {
            let Some(&raw) = command.int_args.get(4) else {
                return false;
            };
            let raw = if low == 1 { scope.get_int(raw) } else { raw };
            if let Some(cell) = dynamic_write(scope, raw, op, current) {
                scope.dbs.dynamic.set(name, row, field, cell);
            }
        }
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            let text = expand_values(text, |name, arg| scope.value(name, arg));
            let old = match current {
                Some(DbCell::Str(old)) => old,
                _ => String::new(),
            };
            if let Some(cell) = string_op(op, old, &text) {
                scope.dbs.dynamic.set(name, row, field, cell);
            }
        }
        _ => return false,
    }
    true
}

/// The read of a made-up type's cell `current` into `dest` through operator `op`; a
/// missing cell reads as 0 into a number (a string destination is left).
fn read_dynamic_cell(scope: &mut Scope<'_>, dest: i32, op: i32, current: Option<DbCell>) {
    match current {
        Some(DbCell::Int(cell)) => {
            if let Some(result) = assign(op, scope.get_int(dest), cell) {
                scope.set_int(dest, result);
            }
        }
        Some(DbCell::Str(cell)) => {
            let cell = expand_values(&cell, |name, arg| scope.value(name, arg));
            let text = match op {
                1 => scope.get_string(dest).unwrap_or_default() + &cell,
                _ => cell,
            };
            scope.set_string(dest, &text);
        }
        None if scope.get_string(dest).is_none() => {
            if let Some(result) = assign(op, scope.get_int(dest), 0) {
                scope.set_int(dest, result);
            }
        }
        None => {}
    }
}

/// The cell a write of reference `raw` through operator `op` leaves in a made-up type,
/// from its `current` cell (a missing one reads as 0 or empty): a string reference writes
/// a string (value codes expanded), a number reference a number.
fn dynamic_write(scope: &Scope<'_>, raw: i32, op: i32, current: Option<DbCell>) -> Option<DbCell> {
    match scope.get_string(raw) {
        Some(text) => {
            let text = expand_values(&text, |name, arg| scope.value(name, arg));
            let old = match current {
                Some(DbCell::Str(old)) => old,
                _ => String::new(),
            };
            string_op(op, old, &text)
        }
        None => {
            let old = match current {
                Some(DbCell::Int(old)) => old,
                _ => 0,
            };
            assign(op, old, scope.get_int(raw)).map(DbCell::Int)
        }
    }
}
