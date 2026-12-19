//! String commands (122): the operation costs, the special sources, the string
//! operations and their results, and the text input window.

use super::*;
use crate::ecma_regex;
use crate::text_codes;
use std::cmp::Ordering;

/// Counts `cost` more commands for this interpreter and for the frame
/// (`sys 108`, Game.exe's global counter, which every interpreter feeds).
pub(super) fn charge_commands(executed: &mut u64, variables: &mut VariableStore, cost: u64) {
    *executed = executed.saturating_add(cost);
    let cost = u32::try_from(cost).unwrap_or(u32::MAX);
    variables.frame_commands = variables.frame_commands.saturating_add(cost);
}

/// The extra commands command 122 counts for its operation: the file and
/// regex forms are heavy ([`HEAVY_IO_COMMAND_COST`]).
pub(super) fn string_operation_cost(command: &EventCommand) -> u64 {
    let flags = command.int_args.get(1).copied().unwrap_or(0);
    match flags & STRING_OPERATION {
        STRING_LOAD_FILE
        | STRING_SAVE_FILE
        | STRING_LOAD_DECRYPT
        | STRING_REGEX_REPLACE
        | STRING_REGEX_EXTRACT_ALL
        | STRING_REGEX_EXTRACT_ONE => HEAVY_IO_COMMAND_COST,
        _ => 0,
    }
}

/// What command 122 reads besides the scope: the special commands' sources
/// without the databases, which the scope holds.
pub(super) struct StringSources<'a> {
    pub(super) common_events: &'a CommonEvents,
    pub(super) map_events: &'a [(u32, String)],
    pub(super) host: &'a StringServices,
    /// The map the path search reads, and the map event running.
    pub(super) map: &'a MapInfo,
    pub(super) this_event: Option<u32>,
    pub(super) pictures: &'a Pictures,
}

/// Runs the special command `text` (string-op source `<<…>>`) and gives its
/// answer; the path a `FIND_PATH_DIR` stores in an XY array (`/XY=`,
/// `/XYN=`) is stored here, once the command has read the databases.
pub(super) fn run_special(
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
    text: &str,
) -> Option<String> {
    let special = SpecialSources {
        common_events: sources.common_events,
        map_events: sources.map_events,
        databases: scope.databases(),
        host: sources.host,
        map: sources.map,
        this_event: sources.this_event,
        pictures: sources.pictures,
        se_master_volume: scope.vars.system_var(SYSTEM_SE_MASTER_VOLUME),
    };
    let (answer, path) = run_special_command_xy(text, &special)?;
    if let Some(path) = path {
        scope.dbs.xy_arrays.store_path(&path);
    }
    Some(answer)
}

/// What Game.exe reads from a command 122 source "variable named by" when the
/// variable it lands on is not a string one.
pub(super) const STRING_SOURCE_ERROR: &str = "<<ERROR>>";

/// Command 122, `[dest, flags, ..]`. The low nibble of `flags` picks the source:
///
/// - `0`: the literal `str_args[0]` (empty without one), its value codes
///   expanded first and its text codes compiled to markers
///   ([`encode_markers`]; what a string operation stores is compiled the same way):
///   Sample Game "Cook" sets a choice text,
///   CE 179 adds "\n\cself[8] ..." to the enemy name;
/// - `1`: the string variable `int_args[2]`, as it is: CE 182
///   copies `C[5]` into `C[9]`, CE 70 / 186 cut the first line of `C[7]`;
/// - `2`: the same, or, when `int_args[2]` is a number variable,
///   the string variable its value names.
///
/// `flags & 0x40F00` is the operation ([`string_result`]); `0x10` makes
/// the destination the variable `dest`'s value names. The result is
/// stored in `dest` ([`store_string_result`]): as a string,
/// or, for a number variable, read with `atoi`. The cutting
/// operations also store what is left in a source variable.
///
/// Three operations reach beyond the variables:
/// - `0x40200`: the source must start `<<` (else it becomes `<<Error>>
///   Missing "<<"`, a line break and the source, with an error window
///   not shown); the special command handler replaces it
///   ([`run_special_command`]); then (version 340 and up) its value codes
///   are expanded again, and it is stored;
/// - Load File `0x500`: the file the source names, decoded by the fourth
///   number ([`decode_file`], each `\r\n` read as `\n`) and value-expanded,
///   is stored; an empty name, or a file the host does not have,
///   stores `<NoFile>`. A
///   name starting `<<` goes to the special commands, as `0x40200` does;
/// - Save to File `0x600`: the destination's text is written to the file
///   the source names ([`encode_file`]), unless [`may_save_to`] refuses
///   it; nothing is stored.
///
/// - Regex Replace `0x40400` and Regex Extract `0x40500` search the
///   destination's text for the pattern (the source, its `<<..>>` values
///   filled in, `\d` and the like left alone): [`ecma_regex::replace_all`] puts
///   `str_args[1]` for every match, [`ecma_regex::extract`] answers the
///   capture groups line by line; the answer's value codes are expanded and it
///   replaces the destination; Regex Extract (Single Entry) `0x40600` does the same but
///   answers only the first group of the first match ([`ecma_regex::extract_one`]);
/// - Remove Special Characters `0x40000` and Cut Source Up To `0x40300` do not read the
///   destination ([`string_result`]).
///
/// Not modelled (the command is skipped, false): special commands the
/// engine does not know, and the `\` markers Game.exe puts in place before
/// searching. Source 3 (keyboard input) is
/// [`open_text_input`]'s.
pub(super) fn apply_string_operation(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
) -> bool {
    let (Some(&dest), Some(flags)) = (command.int_args.first(), command.int_args.get(1).copied())
    else {
        return false;
    };
    let operation = flags & STRING_OPERATION;
    if !is_string_operation(operation) {
        return false;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    // The source, and the string variable it came from (for the cuts).
    let Some(source) = string_source(command, scope, flags) else {
        return false;
    };
    // `+=`, Save to File, Remove All, Replace and the cuts by a string read
    // the destination first; the result is appended to it.
    let current = if reads_destination(operation) {
        // A destination that is not a string variable reads as the error text.
        scope
            .get_string(dest)
            .unwrap_or_else(|| STRING_SOURCE_ERROR.to_string())
    } else {
        String::new()
    };
    match string_value(command, scope, sources, operation, source, current) {
        StringValue::Store(value) => {
            store_string_result(scope, dest, &value);
            true
        }
        StringValue::Done => true,
        StringValue::Skip => false,
    }
}

/// Whether the data's era knows `command`'s operation: Cut Source Up To `0x40300`, Regex
/// Replace `0x40400` and Regex Extract `0x40500` came with Ver 3.50
/// ([`CompatProfile::string_cut_regex_and_temp_db_enabled`]), Regex Extract (Single Entry)
/// `0x40600` with Ver 3.671 ([`CompatProfile::regex_extract_one_enabled`]).
pub(super) fn string_operation_in_era(command: &EventCommand, compat: CompatProfile) -> bool {
    let operation = command
        .int_args
        .get(1)
        .map_or(0, |flags| flags & STRING_OPERATION);
    match operation {
        STRING_CUT_SOURCE_UP_TO | STRING_REGEX_REPLACE | STRING_REGEX_EXTRACT_ALL => {
            compat.string_cut_regex_and_temp_db_enabled
        }
        STRING_REGEX_EXTRACT_ONE => compat.regex_extract_one_enabled,
        _ => true,
    }
}

/// Whether `operation` (flags bits 8..20) is a command 122 operation the engine runs.
fn is_string_operation(operation: i32) -> bool {
    matches!(
        operation,
        STRING_ASSIGN
            | STRING_APPEND
            | STRING_COPY_FIRST_LINE
            | STRING_CUT_FIRST_LINE
            | STRING_CUT_FIRST_CHARACTER
            | STRING_CUT_LAST_CHARACTER
            | STRING_LOAD_FILE
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
            | STRING_SPECIAL
            | STRING_LIST_FOLDER
            | STRING_LOAD_DECRYPT
            | STRING_REGEX_REPLACE
            | STRING_REGEX_EXTRACT_ALL
            | STRING_REGEX_EXTRACT_ONE
            | STRING_STRIP_MARKERS
            | STRING_CUT_SOURCE_UP_TO
    )
}

/// Whether `operation` reads the destination's text first.
fn reads_destination(operation: i32) -> bool {
    matches!(
        operation,
        STRING_APPEND
            | STRING_SAVE_FILE
            | STRING_REMOVE_ALL
            | STRING_REPLACE
            | STRING_CUT_UP_TO
            | STRING_CUT_AFTER
            | STRING_REGEX_REPLACE
            | STRING_REGEX_EXTRACT_ALL
            | STRING_REGEX_EXTRACT_ONE
    )
}

/// `str_args[slot]` with its value codes expanded and its text codes compiled.
fn literal_arg(command: &EventCommand, scope: &Scope<'_>, slot: usize) -> String {
    let raw = command.str_args.get(slot).map_or("", |s| s.as_str());
    encode_markers(raw, |name, arg| scope.value(name, arg))
}

/// The text of a command 122 source (flags bits 0..4) and the string variable it came
/// from (for the cuts); `None` when the source is missing, which skips the command.
fn string_source(
    command: &EventCommand,
    scope: &Scope<'_>,
    flags: i32,
) -> Option<(String, Option<i32>)> {
    let operation = flags & STRING_OPERATION;
    let regex_form = matches!(
        operation,
        STRING_REGEX_REPLACE | STRING_REGEX_EXTRACT_ALL | STRING_REGEX_EXTRACT_ONE
    );
    let raw = || command.str_args.first().map_or("", |s| s.as_str());
    Some(match flags & 0x0F {
        // The regex forms read their pattern through the expander that only
        // takes the values inside `<<..>>`, so `\d` reaches the regex.
        0 if regex_form => (
            expand_regex_values(raw(), |name, arg| scope.value(name, arg)),
            None,
        ),
        // A file name or a special command is read as written, value codes
        // expanded and no text code compiled.
        0 if matches!(
            operation,
            STRING_SPECIAL
                | STRING_LOAD_FILE
                | STRING_SAVE_FILE
                | STRING_LIST_FOLDER
                | STRING_LOAD_DECRYPT
        ) =>
        {
            (
                expand_values(raw(), |name, arg| scope.value(name, arg)),
                None,
            )
        }
        // A literal also reads its line breaks as `\n` (`\r\n` -> `\n`, a lone
        // `\r` dropped), as the expander does.
        0 => (
            text_codes::normalize_line_breaks(&literal_arg(command, scope, 0)),
            None,
        ),
        1 => {
            let src = *command.int_args.get(2)?;
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => (STRING_SOURCE_ERROR.to_string(), None),
            }
        }
        2 => {
            let src = *command.int_args.get(2)?;
            let src = match scope.get_string(src) {
                Some(_) => src,
                None => variable_named_by(scope, src),
            };
            // A variable that is not a string one reads as Game.exe's error
            // text, and the command still runs.
            match scope.get_string(src) {
                Some(text) => (text, Some(src)),
                None => (STRING_SOURCE_ERROR.to_string(), None),
            }
        }
        _ => return None,
    })
}

/// What a command 122 operation leaves.
enum StringValue {
    /// The text the destination takes.
    Store(String),
    /// The operation ran and stores nothing (Save to File).
    Done,
    /// The operation is not modelled: the command is skipped.
    Skip,
}

/// The order of two names in a folder listing: by their UTF-16 units, each upper-cased
/// where the upper case is one unit too. Names equal that way keep a fixed order by
/// their spelling, for disks that tell them apart.
fn folder_name_order(a: &str, b: &str) -> Ordering {
    fn units(name: &str) -> impl Iterator<Item = u16> + '_ {
        name.chars().flat_map(|c| {
            let mut upper = c.to_uppercase();
            let c = match (upper.next(), upper.next()) {
                (Some(one), None) if c.len_utf16() == 1 && one.len_utf16() == 1 => one,
                _ => c,
            };
            let mut buffer = [0; 2];
            let length = c.encode_utf16(&mut buffer).len();
            buffer.into_iter().take(length)
        })
    }
    units(a).cmp(units(b)).then_with(|| a.cmp(b))
}

/// The value command 122's `operation` gives from `source` (and the string variable it
/// came from) and the destination's `current` text.
fn string_value(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
    operation: i32,
    (source, origin): (String, Option<i32>),
    current: String,
) -> StringValue {
    // The fourth number: a file's encoding.
    let encoding = command.int_args.get(3).copied().unwrap_or(0);
    let expanded =
        |scope: &Scope<'_>, text: &str| encode_markers(text, |name, arg| scope.value(name, arg));
    let value = match operation {
        STRING_SPECIAL => {
            let answer = if source.starts_with("<<") {
                match run_special(scope, sources, &source) {
                    Some(answer) => answer,
                    None => return StringValue::Skip,
                }
            } else {
                format!("<<Error>> Missing \"<<\"\n{source}")
            };
            current + &expanded(scope, &answer)
        }
        STRING_LOAD_FILE => match load_file(scope, sources, &source, current, encoding) {
            Some(value) => value,
            None => return StringValue::Skip,
        },
        STRING_LIST_FOLDER => {
            let folder = source.trim_end_matches(['/', '\\']);
            let names = (!folder.is_empty())
                .then(|| sources.host.list_folder(folder))
                .flatten();
            names.map_or_else(
                || STRING_FOLDER_ERROR.to_owned(),
                |mut names| {
                    // The order is the file system's, so no host has to provide it.
                    names.sort_by(|a, b| folder_name_order(a, b));
                    names.join("\n")
                },
            )
        }
        STRING_LOAD_DECRYPT => sources.host.read_file(&source).map_or_else(
            || STRING_NO_FILE.to_owned(),
            |bytes| decode_file(&bytes, encoding),
        ),
        STRING_SAVE_FILE => {
            if may_save_to(&source) {
                sources
                    .host
                    .write_file(&source, &encode_file(&current, encoding));
            }
            return StringValue::Done;
        }
        // The destination's text searched for the pattern; the answer, its
        // value codes expanded, replaces the destination.
        STRING_REGEX_EXTRACT_ALL => expanded(scope, &ecma_regex::extract(&current, &source)),
        // Only the first group of the first match.
        STRING_REGEX_EXTRACT_ONE => expanded(scope, &ecma_regex::extract_one(&current, &source)),
        STRING_REGEX_REPLACE => {
            // The replacement is taken as written, not value-expanded.
            let replacement = command.str_args.get(1).map_or("", |s| s.as_str());
            expanded(
                scope,
                &ecma_regex::replace_all(&current, &source, replacement),
            )
        }
        _ => {
            let replacement = literal_arg(command, scope, 1);
            let (value, rest) = string_result(operation, current, source, &replacement);
            if let (Some(rest), Some(origin)) = (rest, origin) {
                scope.set_string(origin, &rest);
            }
            value
        }
    };
    StringValue::Store(value)
}

/// Load from File `0x200`: a name starting `<<` is a special command, as for `0x40200`;
/// an empty name, or a file the host does not have, answers `<NoFile>`; a file's text
/// (Windows line breaks read as line feeds) is appended to `current`. `None` for a special
/// command the engine does not know.
fn load_file(
    scope: &mut Scope<'_>,
    sources: &StringSources<'_>,
    source: &str,
    current: String,
    encoding: i32,
) -> Option<String> {
    let expanded =
        |scope: &Scope<'_>, text: &str| encode_markers(text, |name, arg| scope.value(name, arg));
    if source.starts_with("<<") {
        let answer = run_special(scope, sources, source)?;
        return Some(current + &expanded(scope, &answer));
    }
    if source.is_empty() {
        // An empty name answers `<NoFile>` (Game.exe 3.730 and up test the name before
        // opening it, with no version gate in the handler; before 3.730 it was a "path
        // too long" error).
        return Some(STRING_NO_FILE.to_owned());
    }
    Some(match sources.host.read_file(source) {
        Some(bytes) => {
            let text = decode_file(&bytes, encoding).replace("\r\n", "\n");
            current + &expanded(scope, &text)
        }
        None => STRING_NO_FILE.to_owned(),
    })
}

/// Command 122's store: `value` into the string `dest`
/// refers to, or `atoi(value)` into a number variable.
pub(super) fn store_string_result(scope: &mut Scope<'_>, dest: i32, value: &str) {
    if !scope.set_string(dest, value) {
        scope.set_int(dest, parse_leading_int(value));
    }
}

/// Command 122 with source 3, keyboard input, for `=` and `+=`: the destination (`0x10`: the one its value
/// names) gets what the operation makes of an empty source, its text
/// before (`+=`) or nothing (`=`); the input opens, and the event waits
/// until the host answers ([`TextInput`]), then the typed text is appended
/// (a cancel leaves it). The third number is the length (a variable's
/// value when it refers to one); flag `0x1000` lets the cancel key end the
/// input, `0x2000` shows the destination's text first. `None` (skipped)
/// for the other operations, which Game.exe would also run on the empty
/// source.
pub(super) fn open_text_input(
    command: &EventCommand,
    scope: &mut Scope<'_>,
) -> Option<(TextWait, TextInputRequest)> {
    let (&dest, &flags) = (command.int_args.first()?, command.int_args.get(1)?);
    let operation = flags & STRING_OPERATION;
    if !matches!(operation, STRING_ASSIGN | STRING_APPEND) {
        return None;
    }
    let dest = if flags & STRING_INDIRECT_DEST != 0 {
        variable_named_by(scope, dest)
    } else {
        dest
    };
    let before = scope.get_string(dest);
    let stored = if operation == STRING_APPEND {
        before.clone()?
    } else {
        String::new()
    };
    let max_chars = command
        .int_args
        .get(2)
        .map_or(0, |&raw| operand(scope, raw));
    let request = TextInputRequest {
        max_chars,
        initial: (flags & STRING_INPUT_INITIAL_TEXT != 0).then(|| before.unwrap_or_default()),
        cancellable: flags & STRING_INPUT_CANCELLABLE != 0,
    };
    store_string_result(scope, dest, &stored);
    Some((TextWait { dest, stored }, request))
}

/// The variable a reference names: the value of variable `raw`, or `raw`
/// itself below the variable references.
pub(super) fn variable_named_by(scope: &Scope<'_>, raw: i32) -> i32 {
    if raw >= FIRST_REFERENCE {
        scope.get_int(raw)
    } else {
        raw
    }
}

/// Command 122's operation `operation` on the destination's text
/// `current` (empty unless the operation reads it) and the source text:
/// the destination's new text, and for the cuts what is left of the
/// source.
///
/// - `=` / `+=`: `current + source`;
/// - Copy / Cut First Line: the source up to its first `\n` without the
///   `\r` before it (a CRLF break), all of it without a `\n`; the cut leaves
///   what follows the `\n` (nothing without one);
/// - Cut First Character: its first character (UTF-8: 1 to 4
///   bytes by the lead byte), or a whole marker of the compiled text; the cut
///   leaves the rest;
/// - Cut Last Character: its last character; the cut leaves the rest;
/// - Remove All ([`remove_all`]);
/// - Replace: each occurrence of the source, searched from
///   the start and then from past the text put in, becomes `replacement`
///   (`str_args[1]`, value codes expanded);
/// - Cut Up To / Cut After: the text before / after
///   the first occurrence of the source, else `<<NotFound>>`;
/// - Remove Special Characters ([`crate::text_codes::strip_markers`]) of the source;
/// - Cut Source Up To: the source before the first occurrence of `replacement` (`str_args[1]`),
///   the source left holding what follows it; else `<<NotFound>>` and the source untouched.
///
/// An empty search text leaves Remove All and Replace as they are (Game.exe
/// would search forever); the cuts find it at the start, as `find` does.
pub(super) fn string_result(
    operation: i32,
    current: String,
    source: String,
    replacement: &str,
) -> (String, Option<String>) {
    match operation {
        STRING_COPY_FIRST_LINE | STRING_CUT_FIRST_LINE => {
            let (line, rest) = match source.find('\n') {
                Some(at) => {
                    let line = &source[..at];
                    let line = line.strip_suffix('\r').unwrap_or(line);
                    (line.to_owned(), source[at.saturating_add(1)..].to_owned())
                }
                None => (source, String::new()),
            };
            let rest = (operation == STRING_CUT_FIRST_LINE).then_some(rest);
            (line, rest)
        }
        STRING_CUT_FIRST_CHARACTER => {
            let at = first_character_end(&source);
            (source[..at].to_owned(), Some(source[at..].to_owned()))
        }
        STRING_CUT_LAST_CHARACTER => {
            let at = source
                .char_indices()
                .last()
                .map_or(source.len(), |(i, _)| i);
            (source[at..].to_owned(), Some(source[..at].to_owned()))
        }
        STRING_REMOVE_ALL => (remove_all(current, &source), None),
        STRING_REPLACE => (replace_all(current, &source, replacement), None),
        // An empty needle is never found, unlike `str::find("")` which matches at 0.
        STRING_CUT_UP_TO => match find_needle(&current, &source) {
            Some(at) => (current[..at].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        STRING_CUT_AFTER => match find_needle(&current, &source) {
            Some(at) => (current[at.saturating_add(source.len())..].to_owned(), None),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        STRING_STRIP_MARKERS => (text_codes::strip_markers(&source), None),
        STRING_CUT_SOURCE_UP_TO => match find_needle(&source, replacement) {
            Some(at) => (
                source[..at].to_owned(),
                Some(source[at.saturating_add(replacement.len())..].to_owned()),
            ),
            None => (STRING_NOT_FOUND.to_owned(), None),
        },
        _ => (current + &source, None),
    }
}

/// The byte offset of the first `needle` in `text`, where an empty needle is never found,
/// as the cut operations of Command 122 treat it.
fn find_needle(text: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        None
    } else {
        text.find(needle)
    }
}

/// Where the first character of `text` ends: a character, or a whole marker of the compiled text
/// (`0x01`, its length less one, then that many bytes: `01 02 0f` is `\!`, an icon is
/// six bytes), which the compiled text of Command 122 and of system string 25 holds. A
/// marker cut short by the end of the text takes all that is left, and one that ends inside
/// a character takes it whole.
pub(super) fn first_character_end(text: &str) -> usize {
    let mut chars = text.char_indices();
    let Some((_, first)) = chars.next() else {
        return 0;
    };
    if first == '\u{1}'
        && let Some((_, length)) = chars.next()
    {
        let total = usize::try_from(u32::from(length))
            .unwrap_or(0)
            .saturating_add(1);
        return (total..=text.len())
            .find(|&end| text.is_char_boundary(end))
            .unwrap_or(text.len());
    }
    first.len_utf8()
}

/// `text` with every `part` replaced by `with`, as Game.exe's "Replace"
/// does it: find from the start, replace, find again from just
/// past the text put in. An empty `part` leaves `text` as it is.
pub(super) fn replace_all(mut text: String, part: &str, with: &str) -> String {
    if part.is_empty() {
        return text;
    }
    let mut from = 0;
    while let Some(found) = text.get(from..).and_then(|tail| tail.find(part)) {
        let at = from.saturating_add(found);
        text.replace_range(at..at.saturating_add(part.len()), with);
        from = at.saturating_add(with.len());
    }
    text
}

/// `text` without `part`, as Game.exe's "Remove All" removes
/// it: search from the start, remove, search again, so an occurrence formed
/// by a removal goes too. An empty `part` leaves `text` as it is (Game.exe
/// would search forever).
pub(super) fn remove_all(mut text: String, part: &str) -> String {
    if part.is_empty() {
        return text;
    }
    while let Some(at) = text.find(part) {
        text.replace_range(at..at.saturating_add(part.len()), "");
    }
    text
}
