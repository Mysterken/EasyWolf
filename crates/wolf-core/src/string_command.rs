//! Command 122's special commands and files.
//!
//! The operation `0x40200` hands its text to Game.exe's special command
//! handler: a text starting `<<NAME>>` is replaced by the
//! command's answer ([`run_special_command`]). Load File (`0x500`) and Save
//! to File (`0x600`) read and write text files through the host
//! ([`StringHost`]); so does a speech command.

use std::fmt;
use std::rc::Rc;

use wolf_parsers::text::{decode_shift_jis, encode_shift_jis};

use crate::common_event::CommonEvents;
use crate::database::{Databases, DbKind};
use crate::find_path::{self, Entity, PathTiles, run_find_path_xy};
use crate::interpreter::parse_leading_int;
use crate::map_info::MapInfo;
use crate::picture::{PictureSource, Pictures};
use crate::xy_array::XyPath;

/// What command 122 asks of the host: text files and speech.
pub trait StringHost {
    /// The bytes of the file at `path` (relative to the game folder, `/` or
    /// `\` separated, as the event gives it); `None` when there is none.
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        let _ = path;
        None
    }

    /// Writes `bytes` to the file at `path`, creating or replacing it.
    /// False when it could not.
    fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        let _ = (path, bytes);
        false
    }

    /// The names of the entries in the folder at `folder_path` (same
    /// spelling as [`Self::read_file`]), without `.` and `..`; `None` when
    /// there is no such folder.
    fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        let _ = folder_path;
        None
    }

    /// Speaks `request` (Game.exe uses the Windows speech API). False when
    /// it cannot: the command then leaves its text as it was.
    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        let _ = request;
        false
    }

    /// The game's title from `Game.dat`: the main part and the added part
    /// (`<<GET_TITLE>>`, `<<GET_TITLE_PLUS>>`); `None` when unknown.
    fn game_title(&self) -> Option<(String, String)> {
        None
    }

    /// The playing time in milliseconds of the audio file at `path`
    /// (`<<GET_SOUNDTIME>>`); `None` when there is no such file or it
    /// cannot be measured.
    fn sound_duration_ms(&self, path: &str) -> Option<u64> {
        let _ = path;
        None
    }
}

/// The host's [`StringHost`], if it installed one; without one, every file
/// is missing, nothing is written and nothing is spoken. It holds no game
/// state, so any two compare equal.
#[derive(Clone, Default)]
pub struct StringServices(Option<Rc<dyn StringHost>>);

impl StringServices {
    pub fn new(host: Rc<dyn StringHost>) -> Self {
        Self(Some(host))
    }

    pub fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.as_ref()?.read_file(path)
    }

    pub fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        self.0
            .as_ref()
            .is_some_and(|host| host.write_file(path, bytes))
    }

    pub fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        self.0.as_ref()?.list_folder(folder_path)
    }

    pub fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0.as_ref().is_some_and(|host| host.speak(request))
    }

    pub fn game_title(&self) -> Option<(String, String)> {
        self.0.as_ref()?.game_title()
    }

    pub fn sound_duration_ms(&self, path: &str) -> Option<u64> {
        self.0.as_ref()?.sound_duration_ms(path)
    }
}

impl fmt::Debug for StringServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "StringServices(installed)"
        } else {
            "StringServices(none)"
        })
    }
}

impl PartialEq for StringServices {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for StringServices {}

/// A keyboard text input command 122 opened (source 3):
/// Game.exe shows `DxLib`'s input box and holds the event until
/// it ends (checked each frame before the event's commands).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInputRequest {
    /// The command's third number (a variable's value when it refers to
    /// one). Game.exe sizes its buffer from it, at least 4 and
    /// at most 5000 bytes (× 1.5 for Shift-JIS games,
    /// not modelled).
    pub max_chars: i32,
    /// Flag `0x2000`: the destination's text, shown in the box at first.
    pub initial: Option<String>,
    /// Flag `0x1000`: the cancel key ends the input.
    /// `DxLib`'s own cancel ends it either way.
    pub cancellable: bool,
}

/// How a keyboard text input ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInputAnswer {
    /// The text typed: appended to what the command stored.
    Entered(String),
    /// Cancelled: the destination keeps what the command stored.
    Cancelled,
}

/// The text input channel between the events and the host: the open
/// [`TextInputRequest`], and the host's answer to it. The event waiting
/// on it goes on, on its next turn, once the host answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    request: Option<TextInputRequest>,
    answer: Option<TextInputAnswer>,
    /// The text in the input box so far (`DxLib`'s input buffer).
    typed: String,
}

impl TextInput {
    /// The input waiting for the host, if any.
    pub fn request(&self) -> Option<&TextInputRequest> {
        self.request.as_ref()
    }

    /// Answers the open input; ignored when none is open.
    pub fn answer(&mut self, answer: TextInputAnswer) {
        if self.request.is_some() {
            self.answer = Some(answer);
        }
    }

    /// The text typed so far: system string 68 "Current Keyboard Input
    /// Text" while the input runs.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// The host's input box now holds `text`; ignored when no input is
    /// open. Game.exe copies the box into system string 68 every frame the
    /// event waits, before testing for the end.
    pub fn set_typed(&mut self, text: &str) {
        if self.request.is_some() {
            text.clone_into(&mut self.typed);
        }
    }

    pub(crate) fn open(&mut self, request: TextInputRequest) {
        self.typed = request.initial.clone().unwrap_or_default();
        self.request = Some(request);
        self.answer = None;
    }

    /// Drops the open input and any answer: the event waiting on it is gone.
    pub(crate) fn close(&mut self) {
        self.request = None;
        self.answer = None;
        self.typed.clear();
    }

    /// The host's answer, closing the input; `None` while it has not
    /// answered.
    pub(crate) fn take_answer(&mut self) -> Option<TextInputAnswer> {
        let answer = self.answer.take()?;
        self.request = None;
        Some(answer)
    }
}

/// `<<MS_VOICE_PLAY/SPEED=s/VOL=v/VOICE=name/ABS>>text`:
/// the text after `>>`, and the options given. Game.exe
/// speaks at speed 0 and volume 100 when an option is missing,
/// as SAPI's rate (-10..=10) and volume (clamped to 0..=100,
/// boosted ×0.01 above 100). It stops the voice still
/// speaking first and plays the new one without waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechRequest<'a> {
    pub text: &'a str,
    /// Spoken by the first voice whose name contains it (`wcsstr`);
    /// the default voice when none does, or when it is empty.
    pub voice: Option<&'a str>,
    pub speed: Option<i32>,
    pub volume: Option<i32>,
    /// `/ABS`: the volume as given; without it Game.exe scales it by the
    /// SE master volume. The engine has no
    /// master volume, so both are the same for now.
    pub absolute: bool,
}

/// What the special command handler reads besides its text.
pub struct SpecialSources<'a> {
    pub common_events: &'a CommonEvents,
    /// The map events of the map shown, `(id, name)` in map order.
    pub map_events: &'a [(u32, String)],
    pub databases: &'a Databases,
    pub host: &'a StringServices,
    /// The map the path search reads, and the map event running the command
    /// (`/MOVE_EV=-1`).
    pub map: &'a MapInfo,
    pub this_event: Option<u32>,
    /// The pictures shown (`<<GET_FILENAME_FROM_PICTURE>>`).
    pub pictures: &'a Pictures,
}

/// The `>>` every command needs.
const COMMAND_END: &str = ">>";
/// The answer of a name or ID that is not there.
const NOT_FOUND_ID: &str = "-1";
/// The answer of an ID that is not there.
const NOT_FOUND: &str = "<<NotFound>>";

/// Game.exe's special command handler on `text`: its answer,
/// which replaces the text, or `None` for `FIND_PATH_XY`, which is not
/// implemented. Without `>>` anywhere the answer is `<<Error>> Missing ">>"`.
/// Each command is matched as a prefix and reads the rest of
/// the text after its name:
///
/// - `<<GET_STRING_BYTE_COUNT>>text`: the UTF-8 byte length of `text`
///   (Game.exe turns the expander's markers back into codes,
///   which our strings never hold);
/// - `<<GET_STRING_WIDTH_COUNT>>text`: its width ([`text_width`]) after
///   each `\` becomes `X` and the line breaks go;
/// - `<<GET_MAPEVENT_ID_FROM_NAME>>name`, `<<GET_MAPEVENT_NAME_FROM_ID>>id`:
///   the map event of the map shown by name (the last of a name wins,
///   `-1` when none) or by ID (`<<NotFound>>`);
/// - `<<GET_COMMONEVENT_ID_FROM_NAME>>name`,
///   `<<GET_COMMONEVENT_NAME_FROM_ID>>id`: the same for common events (the
///   last event of a name wins and unnamed ones are left out);
/// - `<<GET_ISNUMBER_CDB/TYPE=t/ITEM=i>>` (also `SDB`, `UDB`): `1` when the
///   database field is a number, `0` when a string, or an error text
///   ([`is_number_field`]);
/// - `<<MS_VOICE_PLAY…>>text`: speaks through the host; `1` when it did,
///   else the text stays (the failure paths jump past the store);
/// - `<<MAKE_EVENT…>>`: `999`; any other command with its `>>` answers an
///   empty text, so the command that asked is never dropped.
pub fn run_special_command(text: &str, sources: &SpecialSources<'_>) -> Option<String> {
    run_special(text, sources, &mut None)
}

/// [`run_special_command`], also giving the path a `<<FIND_PATH_DIR…>>` with
/// `/XY=` or `/XYN=` stores in an XY array, for the caller to store.
pub fn run_special_command_xy(
    text: &str,
    sources: &SpecialSources<'_>,
) -> Option<(String, Option<XyPath>)> {
    let mut xy = None;
    let answer = run_special(text, sources, &mut xy)?;
    Some((answer, xy))
}

fn run_special(
    text: &str,
    sources: &SpecialSources<'_>,
    xy: &mut Option<XyPath>,
) -> Option<String> {
    const WIDTH: &str = "<<GET_STRING_WIDTH_COUNT>>";
    const BYTES: &str = "<<GET_STRING_BYTE_COUNT>>";
    const MAP_EVENT_ID: &str = "<<GET_MAPEVENT_ID_FROM_NAME>>";
    const MAP_EVENT_NAME: &str = "<<GET_MAPEVENT_NAME_FROM_ID>>";
    const COMMON_EVENT_ID: &str = "<<GET_COMMONEVENT_ID_FROM_NAME>>";
    const COMMON_EVENT_NAME: &str = "<<GET_COMMONEVENT_NAME_FROM_ID>>";
    const IS_NUMBER: &str = "<<GET_ISNUMBER_";
    const SPEECH: &str = "<<MS_VOICE_PLAY";
    const MAKE_EVENT: &str = "<<MAKE_EVENT";
    if !text.contains(COMMAND_END) {
        return Some("<<Error>> Missing \">>\"".to_owned());
    }
    if let Some(rest) = text.strip_prefix(WIDTH) {
        let rest: String = rest
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .map(|c| if c == '\\' { 'X' } else { c })
            .collect();
        return Some(text_width(&rest).to_string());
    }
    if let Some(rest) = text.strip_prefix(BYTES) {
        return Some(rest.len().to_string());
    }
    if let Some(name) = text.strip_prefix(MAP_EVENT_ID) {
        let id = sources
            .map_events
            .iter()
            .rev()
            .find(|(_, event)| event == name)
            .map(|&(id, _)| id);
        return Some(id.map_or_else(|| NOT_FOUND_ID.to_owned(), |id| id.to_string()));
    }
    if let Some(id) = text.strip_prefix(MAP_EVENT_NAME) {
        let id = parse_leading_int(id);
        let name = sources
            .map_events
            .iter()
            .find(|&&(event, _)| i64::from(event) == i64::from(id))
            .map(|(_, name)| name.clone());
        return Some(name.unwrap_or_else(|| NOT_FOUND.to_owned()));
    }
    if let Some(name) = text.strip_prefix(COMMON_EVENT_ID) {
        let id = sources.common_events.id_by_last_name(name);
        return Some(id.map_or_else(|| NOT_FOUND_ID.to_owned(), |id| id.to_string()));
    }
    if let Some(id) = text.strip_prefix(COMMON_EVENT_NAME) {
        let name = u32::try_from(parse_leading_int(id))
            .ok()
            .and_then(|id| sources.common_events.get(id))
            .map(|event| event.name.clone());
        return Some(name.unwrap_or_else(|| NOT_FOUND.to_owned()));
    }
    if let Some(rest) = text.strip_prefix(IS_NUMBER) {
        return Some(is_number_field(rest, sources.databases));
    }
    if text.starts_with(find_path::PREFIX) || text.starts_with(find_path::XY_PREFIX) {
        let tiles = sources.map.grid.unit_tiles();
        let tiles = tiles.as_ref().map(|tiles| tiles as &dyn PathTiles);
        let entities = Entity::of_map(sources.map);
        let found = run_find_path_xy(
            text,
            tiles,
            &entities,
            sources.this_event,
            sources.map.map_loop,
            sources.map.adjusted_version,
        );
        *xy = found.xy;
        return Some(found.answer);
    }
    if let Some(answer) = run_hidden_code(text, sources) {
        return Some(answer);
    }
    if let Some(rest) = text.strip_prefix(SPEECH) {
        let request = speech_request(rest);
        // Nothing to say renders no sound: the empty buffer fails the
        // command.
        let spoken = !request.text.is_empty() && sources.host.speak(&request);
        return Some(if spoken {
            "1".to_owned()
        } else {
            text.to_owned()
        });
    }
    if text.starts_with(MAKE_EVENT) {
        // The engine makes no events at run time; the new event's ID reads
        // 999.
        return Some("999".to_owned());
    }
    // A command this engine does not know answers nothing, and the command
    // that asked goes on.
    Some(String::new())
}

/// `<<GET_FILE_EXIST>>`: whether `path` is a file or a folder. A path ending in a separator is
/// neither. `?` (one character) and `*` (any run) in the last name match the entries of its
/// folder, ignoring case.
fn file_exists(host: &StringServices, path: &str) -> bool {
    if path.ends_with(['/', '\\']) {
        return false;
    }
    if host.read_file(path).is_some() || host.list_folder(path).is_some() {
        return true;
    }
    if !path.contains(['?', '*']) {
        return false;
    }
    let (folder, pattern) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
    host.list_folder(folder)
        .is_some_and(|names| names.iter().any(|name| wildcard_matches(pattern, name)))
}

/// Whether `name` matches `pattern`, where `?` is any one character and `*` any run of them
/// (none included), ignoring case as Windows file names do.
fn wildcard_matches(pattern: &str, name: &str) -> bool {
    let fold = |text: &str| {
        text.chars()
            .flat_map(char::to_lowercase)
            .collect::<Vec<_>>()
    };
    let (pattern, name) = (fold(pattern), fold(name));
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and the name position it has swallowed up to.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    star = Some((star_p, star_n + 1));
                    p = star_p + 1;
                    n = star_n + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The hidden codes of the manual's `04ev_string_specialcode` page that
/// read files, text, the databases, the XY arrays and the shown map and
/// pictures; `None` for a text that starts none of them.
fn run_hidden_code(text: &str, sources: &SpecialSources<'_>) -> Option<String> {
    let host = sources.host;
    let flag = |yes: bool| if yes { "1" } else { "0" }.to_owned();
    let (name, rest) = split_command(text)?;
    let answer = match name {
        "GET_FILE_EXIST" => flag(file_exists(host, rest)),
        "GET_DIRECTORY_EXIST" => flag(host.list_folder(rest).is_some()),
        "LOAD_CHECK_WOLFX_FILE" => {
            // The engine holds no `.wolfx` key, so a file that is there
            // cannot be read.
            let path = if rest.ends_with(".wolfx") {
                rest.to_owned()
            } else {
                format!("{rest}.wolfx")
            };
            if host.read_file(&path).is_some() {
                "<<Failed>>".to_owned()
            } else {
                NOT_FOUND.to_owned()
            }
        }
        "GET_TITLE" => host.game_title().map_or_else(String::new, |(main, _)| main),
        "GET_TITLE_PLUS" => host.game_title().map_or_else(String::new, |(_, plus)| plus),
        "GET_TYPENUM_CDB" => sources.databases.type_count(DbKind::Variable).to_string(),
        "GET_TYPENUM_UDB" => sources.databases.type_count(DbKind::User).to_string(),
        "GET_TYPENUM_SDB" => sources.databases.type_count(DbKind::System).to_string(),
        "GET_XY_LIST" => join_lines(sources.databases.xy_arrays.numeric_ids()),
        "GET_XYN_LIST" => join_lines(sources.databases.xy_arrays.named_keys()),
        // Nothing is cached between reads of a save here.
        "DELETE_SAVE_CACHE" => "1".to_owned(),
        "GET_IMAGE_SIZE" => image_size(host, rest)
            .map_or_else(|| NOT_FOUND.to_owned(), |(w, h)| format!("{w}\n{h}")),
        "GET_SOUNDTIME" => host
            .sound_duration_ms(rest)
            .map_or_else(|| "-1".to_owned(), |ms| ms.to_string()),
        "GET_FILENAME_FROM_PICTURE" => picture_file_name(sources.pictures, rest),
        "GET_TILE_FILENAME" => tile_file_name(sources.map, rest),
        "GET_MAPEV_FILENAME" => map_event_file_name(sources.map, rest),
        _ => return cut_or_wrap(name, rest),
    };
    Some(answer)
}

/// `<<NAME>>rest` split at the first `>>`: the name and the text after it.
fn split_command(text: &str) -> Option<(&str, &str)> {
    let (head, rest) = text.strip_prefix("<<")?.split_once(COMMAND_END)?;
    Some((head, rest))
}

fn join_lines<T: ToString>(items: Vec<T>) -> String {
    let lines: Vec<String> = items.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

/// The cutting and wrapping codes, whose numbers are in their names:
/// `CUT_STRING_WIDTH_COUNT=w`, `CUT_STRING_a_b`, `CUT_LINE_STRING_a_b` and
/// `AUTO_RETURN_STRING_WIDTH_COUNT=w`.
fn cut_or_wrap(name: &str, text: &str) -> Option<String> {
    if let Some(width) = name.strip_prefix("CUT_STRING_WIDTH_COUNT=") {
        return Some(cut_to_width(text, parse_leading_int(width)));
    }
    if let Some(width) = name.strip_prefix("AUTO_RETURN_STRING_WIDTH_COUNT=") {
        return Some(wrap_to_width(text, parse_leading_int(width)));
    }
    let (range, line_cut) = match name.strip_prefix("CUT_LINE_STRING_") {
        Some(range) => (range, true),
        None => (name.strip_prefix("CUT_STRING_")?, false),
    };
    let (from, to) = range.split_once('_')?;
    let (from, to) = (parse_leading_int(from), parse_leading_int(to));
    Some(if line_cut {
        cut_lines(text, from, to)
    } else {
        cut_bytes(text, from, to)
    })
}

/// The longest start of `text` that is at most `width` wide
/// ([`text_width`]); line breaks take no width.
fn cut_to_width(text: &str, width: i32) -> String {
    let limit = usize::try_from(width).unwrap_or(0);
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        let step = if matches!(c, '\r' | '\n') {
            0
        } else {
            text_width(c.encode_utf8(&mut [0; 4]))
        };
        if used + step > limit {
            break;
        }
        used += step;
        out.push(c);
    }
    out
}

/// `text` with a line break wherever the next character would pass `width`;
/// breaks already there restart the count. A line holds at least one
/// character, however wide.
fn wrap_to_width(text: &str, width: i32) -> String {
    let limit = usize::try_from(width).unwrap_or(0);
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        if c == '\n' {
            used = 0;
        } else if c != '\r' {
            let step = text_width(c.encode_utf8(&mut [0; 4]));
            if used > 0 && used + step > limit {
                out.push('\n');
                used = 0;
            }
            used += step;
        }
        out.push(c);
    }
    out
}

/// Bytes `from..to` of `text` (the end excluded); a cut inside a character
/// runs to the end of that character.
fn cut_bytes(text: &str, from: i32, to: i32) -> String {
    let snap = |at: i32| {
        let mut at = usize::try_from(at).unwrap_or(0).min(text.len());
        while !text.is_char_boundary(at) {
            at += 1;
        }
        at
    };
    let (from, to) = (snap(from), snap(to));
    text.get(from..to).unwrap_or_default().to_owned()
}

/// Lines `from..=to` of `text` (the first is 0).
fn cut_lines(text: &str, from: i32, to: i32) -> String {
    let from = usize::try_from(from).unwrap_or(0);
    let Ok(to) = usize::try_from(to) else {
        return String::new();
    };
    let wanted = to.saturating_add(1).saturating_sub(from);
    let lines: Vec<&str> = text.split('\n').skip(from).take(wanted).collect();
    lines.join("\n")
}

/// The width and height of the image at `path` (under `Data/`, which the
/// command does not need), from its PNG, BMP or JPEG header.
fn image_size(host: &StringServices, path: &str) -> Option<(u32, u32)> {
    let bytes = host
        .read_file(&format!("Data/{path}"))
        .or_else(|| host.read_file(path))?;
    png_size(&bytes)
        .or_else(|| bmp_size(&bytes))
        .or_else(|| jpeg_size(&bytes))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        bytes.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// The IHDR chunk, right after the 8-byte signature.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    Some((be32(bytes, 16)?, be32(bytes, 20)?))
}

/// The DIB header after the 14-byte file header: the 12-byte core header
/// holds 16-bit sizes, the others 32-bit ones (a negative height is a
/// top-down bitmap).
fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"BM") {
        return None;
    }
    if le32(bytes, 14)? == 12 {
        let word = |at: usize| {
            Some(u32::from(u16::from_le_bytes(
                bytes.get(at..at + 2)?.try_into().ok()?,
            )))
        };
        return Some((word(18)?, word(20)?));
    }
    Some((
        le32(bytes, 18)?.unsigned_abs(),
        le32(bytes, 22)?.unsigned_abs(),
    ))
}

/// The first start-of-frame marker, found by skipping the segments before.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            0xFF => at += 1,
            // Markers without a length.
            0x01 | 0xD0..=0xD8 => at += 2,
            // Start of frame (not the table / arithmetic markers).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                return Some((be16(bytes, at + 7)?, be16(bytes, at + 5)?));
            }
            0xD9 | 0xDA => return None,
            _ => at += 2 + usize::try_from(be16(bytes, at + 2)?).ok()?,
        }
    }
}

/// A shown picture's file, or its text for a text picture.
fn picture_file_name(pictures: &Pictures, id: &str) -> String {
    let picture = pictures.get(parse_leading_int(id));
    picture
        .map(|picture| match &picture.source {
            PictureSource::Text(text) => text.plain(),
            other => other.file().unwrap_or_default().to_owned(),
        })
        .unwrap_or_else(|| NOT_FOUND.to_owned())
}

/// Tile image `n` of the map's tileset: 0 the base chips, 1..=31 the
/// auto-tiles.
fn tile_file_name(map: &MapInfo, n: &str) -> String {
    let tileset = map.grid.tileset.as_ref();
    let file = usize::try_from(parse_leading_int(n))
        .ok()
        .zip(tileset)
        .and_then(|(n, tileset)| match n {
            0 => Some(&tileset.chip),
            _ => tileset.autotile_chips.get(n - 1),
        });
    file.cloned().unwrap_or_else(|| NOT_FOUND.to_owned())
}

/// The sheet map event `id` shows, `<TILE>n` for a map tile, empty when
/// it shows nothing.
fn map_event_file_name(map: &MapInfo, id: &str) -> String {
    let wanted = parse_leading_int(id);
    let found = map.events.iter().position(|character| {
        character
            .event
            .is_some_and(|event| i64::from(event.id) == i64::from(wanted))
    });
    let Some(at) = found else {
        return NOT_FOUND.to_owned();
    };
    let sheet = map.graphics.get(at).map_or("", String::as_str);
    if !sheet.is_empty() {
        return sheet.to_owned();
    }
    let tile = u32::try_from(wanted)
        .ok()
        .and_then(|id| map.pages.event(id))
        .zip(map.looks.get(at).and_then(|live| live.page))
        .and_then(|(event, page)| event.pages.get(page))
        .map(|page| page.tile_id)
        .filter(|&tile| tile >= 0);
    tile.map_or_else(String::new, |tile| format!("<TILE>{tile}"))
}

/// `<<GET_ISNUMBER_` + `rest`: the database from the first
/// letter (`C`, `S`, `U`; else `-1 <<Error>> Not DB type (CDB / SDB /
/// UDB)`), the type after `/TYPE=` and the field after `/ITEM=` (each read
/// with `atoi`; a missing key or one past the last gives an error text),
/// then whether that field holds numbers (Game.exe checks the field's
/// reference).
fn is_number_field(rest: &str, databases: &Databases) -> String {
    let kind = match rest.as_bytes().first() {
        Some(b'C') => DbKind::Variable,
        Some(b'S') => DbKind::System,
        Some(b'U') => DbKind::User,
        _ => return "-1 <<Error>> Not DB type (CDB / SDB / UDB)".to_owned(),
    };
    const TYPE: &str = "/TYPE=";
    const ITEM: &str = "/ITEM=";
    let Some(type_at) = rest.find(TYPE) else {
        return "-1 <<Error>> Not found \"/TYPE=\"".to_owned();
    };
    let type_index = parse_leading_int(&rest[type_at + TYPE.len()..]);
    let types = databases.type_count(kind);
    if i64::try_from(types).unwrap_or(i64::MAX) <= i64::from(type_index) {
        return format!(
            "-1 <<Error>> Type Overflow: max={}",
            i64::try_from(types).unwrap_or(i64::MAX) - 1
        );
    }
    // `/ITEM=` is searched from one past `/TYPE=`'s start.
    let Some(item_at) = rest
        .get(type_at + 1..)
        .and_then(|after| after.find(ITEM))
        .map(|at| at + type_at + 1)
    else {
        return "<<Error>> Not found \"/ITEM=\"".to_owned();
    };
    let item = parse_leading_int(&rest[item_at + ITEM.len()..]);
    let fields = usize::try_from(type_index)
        .ok()
        .and_then(|t| databases.field_count(kind, t))
        .unwrap_or(0);
    if i64::try_from(fields).unwrap_or(i64::MAX) <= i64::from(item) {
        return format!(
            "-1 <<Error>> Item Overflow: max={}",
            i64::try_from(fields).unwrap_or(i64::MAX) - 1
        );
    }
    let is_string = usize::try_from(type_index)
        .ok()
        .zip(usize::try_from(item).ok())
        .and_then(|(t, f)| databases.field_is_string(kind, t, f))
        .unwrap_or(false);
    if is_string { "0" } else { "1" }.to_owned()
}

/// The options after `<<MS_VOICE_PLAY` and the text after `>>`.
/// Each key is searched from the start of the
/// whole command, the spoken text included: `/SPEED=` and `/VOL=` read
/// with `atoi`, `/VOICE=` up to the next `/` or `>>` after it (or the
/// end), and `/ABS` anywhere.
fn speech_request(rest: &str) -> SpeechRequest<'_> {
    let text = rest.split_once(COMMAND_END).map_or("", |(_, text)| text);
    let after = |key: &str| rest.find(key).map(|at| &rest[at + key.len()..]);
    let voice = after("/VOICE=").map(|value| {
        let end = [value.find('/'), value.find(COMMAND_END)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(value.len());
        &value[..end]
    });
    SpeechRequest {
        text,
        voice,
        speed: after("/SPEED=").map(parse_leading_int),
        volume: after("/VOL=").map(parse_leading_int),
        absolute: rest.contains("/ABS"),
    }
}

/// Game.exe's width count: each one-byte UTF-8 character
/// counts 1, each longer one 2, except the half-width forms U+FF66..U+FF9F
/// and U+FFC0..U+FFDF, which count 1.
pub fn text_width(text: &str) -> usize {
    text.chars()
        .map(|c| match u32::from(c) {
            0..=0x7F | 0xFF66..=0xFF9F | 0xFFC0..=0xFFDF => 1,
            _ => 2,
        })
        .sum()
}

/// The text of a file Load File read: Shift-JIS
/// when `encoding` is 2 or the bytes are not UTF-8 (Game.exe checks), a
/// UTF-8 byte order mark dropped. `encoding` is the command's fourth
/// number (0 when absent). Not modelled: Shift-JIS games, which convert
/// every file.
pub fn decode_file(bytes: &[u8], encoding: i32) -> String {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let shift_jis = encoding == 2 || std::str::from_utf8(bytes).is_err();
    let text = if shift_jis {
        decode_shift_jis(bytes)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    match text.as_bytes().strip_prefix(BOM) {
        Some(_) => text[BOM.len()..].to_owned(),
        None => text,
    }
}

/// The bytes Save to File writes for `text`: with
/// `encoding` 1 a UTF-8 byte order mark first, with 2 Shift-JIS (code page
/// 932; Game.exe converts with a code page that is not
/// confirmed), else UTF-8.
pub fn encode_file(text: &str, encoding: i32) -> Vec<u8> {
    match encoding {
        1 => {
            let mut bytes = b"\xEF\xBB\xBF".to_vec();
            bytes.extend_from_slice(text.as_bytes());
            bytes
        }
        2 => encode_shift_jis(text),
        _ => text.as_bytes().to_vec(),
    }
}

/// Whether Save to File may write `path`: not empty,
/// no drive (`:` second or third), no `\\` start, no `..` step up, and not
/// a data file in `BasicData` (`.dat`, `.project`).
pub fn may_save_to(path: &str) -> bool {
    let bytes = path.as_bytes();
    if path.is_empty()
        || bytes.get(1) == Some(&b':')
        || bytes.get(2) == Some(&b':')
        || path.starts_with("\\\\")
        || path.contains("../")
        || path.contains("..\\")
    {
        return false;
    }
    let upper = path.to_ascii_uppercase();
    let in_basic_data = upper.contains("BASICDATA/") || upper.contains("BASICDATA\\");
    !(in_basic_data && (upper.contains(".DAT") || upper.contains(".PROJECT")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_common_event, test_database};
    use crate::xy_array::XyTarget;
    use pretty_assertions::assert_eq;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn run(text: &str, common: &CommonEvents, map_events: &[(u32, String)]) -> Option<String> {
        let databases = Databases::default();
        let host = StringServices::default();
        let sources = SpecialSources {
            common_events: common,
            map_events,
            databases: &databases,
            host: &host,
            map: &MapInfo::default(),
            this_event: None,
            pictures: &Pictures::default(),
        };
        run_special_command(text, &sources)
    }

    #[test]
    fn common_event_ids_and_names() {
        // Taiga (SampleMapA event 19) looks up "■Switch Pixel Movement".
        let common = CommonEvents::new(&[
            test_common_event(125, "■Other", 0, 0, None, vec![]),
            test_common_event(126, "■Switch Pixel Movement", 0, 0, None, vec![]),
            test_common_event(127, "", 0, 0, None, vec![]),
        ]);
        let name = "<<GET_COMMONEVENT_ID_FROM_NAME>>■Switch Pixel Movement";
        assert_eq!(run(name, &common, &[]).as_deref(), Some("126"));
        let missing = "<<GET_COMMONEVENT_ID_FROM_NAME>>Nobody";
        assert_eq!(run(missing, &common, &[]).as_deref(), Some("-1"));
        let unnamed = "<<GET_COMMONEVENT_ID_FROM_NAME>>";
        assert_eq!(run(unnamed, &common, &[]).as_deref(), Some("-1"));
        let by_id = "<<GET_COMMONEVENT_NAME_FROM_ID>>125";
        assert_eq!(run(by_id, &common, &[]).as_deref(), Some("■Other"));
        let past = "<<GET_COMMONEVENT_NAME_FROM_ID>>900";
        assert_eq!(run(past, &common, &[]).as_deref(), Some("<<NotFound>>"));
        // The last of a name wins.
        let twice = CommonEvents::new(&[
            test_common_event(3, "Twin", 0, 0, None, vec![]),
            test_common_event(8, "Twin", 0, 0, None, vec![]),
        ]);
        let twin = "<<GET_COMMONEVENT_ID_FROM_NAME>>Twin";
        assert_eq!(run(twin, &twice, &[]).as_deref(), Some("8"));
    }

    #[test]
    fn map_event_ids_and_names() {
        let common = CommonEvents::default();
        let events = [
            (0, "Sign".to_owned()),
            (4, "Taiga".to_owned()),
            (9, "Sign".to_owned()),
        ];
        let id = |name: &str| {
            run(
                &format!("<<GET_MAPEVENT_ID_FROM_NAME>>{name}"),
                &common,
                &events,
            )
        };
        assert_eq!(id("Taiga").as_deref(), Some("4"));
        assert_eq!(id("Sign").as_deref(), Some("9"), "the last wins");
        assert_eq!(id("Ghost").as_deref(), Some("-1"));
        let name = |id: &str| {
            run(
                &format!("<<GET_MAPEVENT_NAME_FROM_ID>>{id}"),
                &common,
                &events,
            )
        };
        assert_eq!(name("4").as_deref(), Some("Taiga"));
        assert_eq!(name("5").as_deref(), Some("<<NotFound>>"));
    }

    #[test]
    fn byte_and_width_counts() {
        let common = CommonEvents::default();
        let bytes = "<<GET_STRING_BYTE_COUNT>>あab";
        assert_eq!(run(bytes, &common, &[]).as_deref(), Some("5"));
        // Full-width 2, half-width katakana 1, `\` 1, line breaks 0.
        let width = "<<GET_STRING_WIDTH_COUNT>>あｱa\\\r\n";
        assert_eq!(run(width, &common, &[]).as_deref(), Some("5"));
        assert_eq!(
            run("<<GET_STRING_BYTE_COUNT", &common, &[]).as_deref(),
            Some("<<Error>> Missing \">>\"")
        );
        assert_eq!(
            run("<<NOT_A_COMMAND>>", &common, &[]),
            Some(String::new()),
            "an unknown command answers empty, it is not dropped"
        );
        assert_eq!(
            run("<<MAKE_EVENT/X=1/Y=2>>", &common, &[]).as_deref(),
            Some("999")
        );
    }

    #[test]
    fn database_field_kinds() {
        // The test database: type 1 "Items" has the string field 0 and the
        // number field 1.
        let databases = Databases {
            user: Some(test_database()),
            ..Databases::default()
        };
        let common = CommonEvents::default();
        let host = StringServices::default();
        let sources = SpecialSources {
            common_events: &common,
            map_events: &[],
            databases: &databases,
            host: &host,
            map: &MapInfo::default(),
            this_event: None,
            pictures: &Pictures::default(),
        };
        let ask = |text: &str| run_special_command(text, &sources).unwrap_or_default();
        assert_eq!(ask("<<GET_ISNUMBER_UDB/TYPE=1/ITEM=0>>"), "0");
        assert_eq!(ask("<<GET_ISNUMBER_UDB/TYPE=1/ITEM=1>>"), "1");
        assert_eq!(
            ask("<<GET_ISNUMBER_UDB/TYPE=1/ITEM=2>>"),
            "-1 <<Error>> Item Overflow: max=1"
        );
        assert_eq!(
            ask("<<GET_ISNUMBER_UDB/TYPE=2/ITEM=0>>"),
            "-1 <<Error>> Type Overflow: max=1"
        );
        assert_eq!(
            ask("<<GET_ISNUMBER_UDB/ITEM=0>>"),
            "-1 <<Error>> Not found \"/TYPE=\""
        );
        assert_eq!(
            ask("<<GET_ISNUMBER_UDB/TYPE=0>>"),
            "<<Error>> Not found \"/ITEM=\""
        );
        assert_eq!(
            ask("<<GET_ISNUMBER_XDB/TYPE=0/ITEM=0>>"),
            "-1 <<Error>> Not DB type (CDB / SDB / UDB)"
        );
    }

    /// What a speech request asked: text, voice, speed, volume, `/ABS`.
    type Spoken = (String, Option<String>, Option<i32>, Option<i32>, bool);

    /// A host that speaks and keeps files in memory.
    #[derive(Default)]
    struct MemoryHost {
        files: RefCell<HashMap<String, Vec<u8>>>,
        spoken: RefCell<Vec<Spoken>>,
    }

    impl StringHost for MemoryHost {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            self.files.borrow().get(path).cloned()
        }

        fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
            self.files
                .borrow_mut()
                .insert(path.to_owned(), bytes.to_vec());
            true
        }

        fn speak(&self, request: &SpeechRequest<'_>) -> bool {
            self.spoken.borrow_mut().push((
                request.text.to_owned(),
                request.voice.map(str::to_owned),
                request.speed,
                request.volume,
                request.absolute,
            ));
            true
        }
    }

    #[test]
    fn speech_needs_a_host_and_answers_1_when_spoken() {
        // The Voice Synth Witch (SampleMapA event 23).
        let text = "<<MS_VOICE_PLAY/SPEED=1/VOL=100/VOICE=Microsoft Zira Desktop - English (United States)>>Hi there!";
        let common = CommonEvents::default();
        assert_eq!(
            run(text, &common, &[]).as_deref(),
            Some(text),
            "no voice: unchanged"
        );
        let host = Rc::new(MemoryHost::default());
        let services = StringServices::new(host.clone());
        let databases = Databases::default();
        let sources = SpecialSources {
            common_events: &common,
            map_events: &[],
            databases: &databases,
            host: &services,
            map: &MapInfo::default(),
            this_event: None,
            pictures: &Pictures::default(),
        };
        assert_eq!(run_special_command(text, &sources).as_deref(), Some("1"));
        assert_eq!(
            host.spoken.borrow()[0],
            (
                "Hi there!".to_owned(),
                Some("Microsoft Zira Desktop - English (United States)".to_owned()),
                Some(1),
                Some(100),
                false,
            )
        );
        // Nothing to say: no sound, so the text stays and nothing is asked.
        let silent = "<<MS_VOICE_PLAY/VOL=100>>";
        assert_eq!(
            run_special_command(silent, &sources).as_deref(),
            Some(silent)
        );
        assert_eq!(host.spoken.borrow().len(), 1);
    }

    #[test]
    fn speech_options_parse_from_the_whole_command() {
        let request =
            |text: &'static str| speech_request(text.strip_prefix("<<MS_VOICE_PLAY").unwrap());
        assert_eq!(
            request("<<MS_VOICE_PLAY/SPEED=1/VOL=80/VOICE=Haruka/ABS>>Text"),
            SpeechRequest {
                text: "Text",
                voice: Some("Haruka"),
                speed: Some(1),
                volume: Some(80),
                absolute: true,
            }
        );
        // Missing options are left to the host's defaults (speed 0, volume
        // 100); a voice ends at `>>`.
        assert_eq!(
            request("<<MS_VOICE_PLAY/VOICE=Microsoft Haruka Desktop - Japanese>>こんにちは"),
            SpeechRequest {
                text: "こんにちは",
                voice: Some("Microsoft Haruka Desktop - Japanese"),
                speed: None,
                volume: None,
                absolute: false,
            }
        );
        // Game.exe searches every key from the command's start (it
        // finds `/ABS` from 0), so keys in the spoken text count too.
        assert_eq!(
            request("<<MS_VOICE_PLAY>>Say /ABS /VOL=30 /VOICE=Zira/x"),
            SpeechRequest {
                text: "Say /ABS /VOL=30 /VOICE=Zira/x",
                voice: Some("Zira"),
                speed: None,
                volume: Some(30),
                absolute: true,
            }
        );
        assert_eq!(request("<<MS_VOICE_PLAY/VOICE=>>Hi").voice, Some(""));
        assert_eq!(request("<<MS_VOICE_PLAY/SPEED=-3x>>Hi").speed, Some(-3));
    }

    #[test]
    fn files_decode_and_encode_by_their_setting() {
        assert_eq!(decode_file(b"\xEF\xBB\xBFline", 0), "line");
        // "テスト" in Shift-JIS is not UTF-8: decoded as Shift-JIS.
        assert_eq!(decode_file(b"\x83\x65\x83\x58\x83\x67", 0), "テスト");
        assert_eq!(encode_file("a", 1), b"\xEF\xBB\xBFa");
        assert_eq!(encode_file("テスト", 2), b"\x83\x65\x83\x58\x83\x67");
        assert_eq!(encode_file("a", 0), b"a");
        assert!(may_save_to("Save/notes.txt"));
        assert!(!may_save_to(""));
        assert!(!may_save_to("C:/notes.txt"));
        assert!(!may_save_to("../notes.txt"));
        assert!(!may_save_to("\\\\server\\notes.txt"));
        assert!(!may_save_to("Data/BasicData/Game.dat"));
        assert!(may_save_to("Data/BasicData/notes.txt"));
    }

    /// Everything a special command can read, owned, for the tests of the
    /// hidden codes.
    #[derive(Default)]
    struct Fixture {
        databases: Databases,
        host: Option<Rc<ProbeHost>>,
        map: MapInfo,
        pictures: Pictures,
        events: Vec<(u32, String)>,
    }

    impl Fixture {
        fn with_host(host: ProbeHost) -> Self {
            Self {
                host: Some(Rc::new(host)),
                ..Self::default()
            }
        }

        fn ask(&self, text: &str) -> String {
            let services = self
                .host
                .clone()
                .map_or_else(StringServices::default, |host| StringServices::new(host));
            let common = CommonEvents::default();
            let sources = SpecialSources {
                common_events: &common,
                map_events: &self.events,
                databases: &self.databases,
                host: &services,
                map: &self.map,
                this_event: None,
                pictures: &self.pictures,
            };
            run_special_command(text, &sources).expect("answered")
        }
    }

    /// A host with files, folders, a title and sound lengths.
    #[derive(Default)]
    struct ProbeHost {
        files: HashMap<String, Vec<u8>>,
        folders: HashMap<String, Vec<String>>,
        title: Option<(String, String)>,
        sounds: HashMap<String, u64>,
    }

    impl StringHost for ProbeHost {
        fn read_file(&self, path: &str) -> Option<Vec<u8>> {
            self.files.get(path).cloned()
        }

        fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
            self.folders.get(folder_path).cloned()
        }

        fn game_title(&self) -> Option<(String, String)> {
            self.title.clone()
        }

        fn sound_duration_ms(&self, path: &str) -> Option<u64> {
            self.sounds.get(path).copied()
        }
    }

    #[test]
    fn file_and_directory_existence() {
        let mut host = ProbeHost::default();
        host.files
            .insert("Data/Graphic/Edy.png".to_owned(), vec![1]);
        host.folders.insert("Data/Graphic".to_owned(), vec![]);
        let fixture = Fixture::with_host(host);
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/Edy.png"), "1");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/Nobody.png"), "0");
        // A folder counts, unless the path ends in a separator.
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic"), "1");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/"), "0");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic\\"), "0");
        assert_eq!(ask("<<GET_DIRECTORY_EXIST>>Data/Graphic"), "1");
        assert_eq!(ask("<<GET_DIRECTORY_EXIST>>Data/Graphic/Edy.png"), "0");
        assert_eq!(ask("<<GET_DIRECTORY_EXIST>>Data/Nothing"), "0");
        // Without a host nothing exists.
        let bare = Fixture::default();
        assert_eq!(bare.ask("<<GET_FILE_EXIST>>Data/Graphic"), "0");
        assert_eq!(bare.ask("<<GET_DIRECTORY_EXIST>>Data/Graphic"), "0");
    }

    #[test]
    fn file_existence_takes_wildcards() {
        let mut host = ProbeHost::default();
        host.folders.insert(
            "Data/Graphic".to_owned(),
            vec![
                "Edy.png".to_owned(),
                "Hero01.PNG".to_owned(),
                "sub".to_owned(),
            ],
        );
        host.folders
            .insert(String::new(), vec!["Game.exe".to_owned()]);
        let fixture = Fixture::with_host(host);
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/*.png"), "1");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/Hero??.png"), "1");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/Hero?.png"), "0");
        assert_eq!(
            ask("<<GET_FILE_EXIST>>Data/Graphic/s*"),
            "1",
            "a folder matches"
        );
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/*.jpg"), "0");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Nothing/*"), "0");
        assert_eq!(ask("<<GET_FILE_EXIST>>*.exe"), "1", "the game folder");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/*"), "1");
        assert_eq!(ask("<<GET_FILE_EXIST>>Data/Graphic/*/"), "0");
        assert!(wildcard_matches("*a*b*", "xxaxxbxx"));
        assert!(!wildcard_matches("*a*b*", "xxbxxaxx"));
        assert!(wildcard_matches("a*", "a"));
        assert!(!wildcard_matches("?", ""));
    }

    #[test]
    fn wolfx_check_finds_the_file_or_answers_not_found() {
        let mut host = ProbeHost::default();
        host.files.insert("Data/a.png.wolfx".to_owned(), vec![1]);
        let fixture = Fixture::with_host(host);
        // `.wolfx` is added when missing. The engine never holds a key, so
        // a file that is there cannot be read: `<<Failed>>`.
        assert_eq!(
            fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/a.png"),
            "<<Failed>>"
        );
        assert_eq!(
            fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/a.png.wolfx"),
            "<<Failed>>"
        );
        assert_eq!(
            fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/b.png"),
            "<<NotFound>>"
        );
    }

    #[test]
    fn game_title_and_database_type_counts() {
        let host = ProbeHost {
            title: Some(("My Game".to_owned(), "ver 2".to_owned())),
            ..ProbeHost::default()
        };
        let mut fixture = Fixture::with_host(host);
        assert_eq!(fixture.ask("<<GET_TITLE>>"), "My Game");
        assert_eq!(fixture.ask("<<GET_TITLE_PLUS>>"), "ver 2");
        assert_eq!(Fixture::default().ask("<<GET_TITLE>>"), "");
        assert_eq!(Fixture::default().ask("<<GET_TITLE_PLUS>>"), "");
        // The test database has 2 types.
        assert_eq!(fixture.ask("<<GET_TYPENUM_UDB>>"), "0");
        fixture.databases.user = Some(test_database());
        let types = fixture.databases.type_count(DbKind::User).to_string();
        assert_eq!(fixture.ask("<<GET_TYPENUM_UDB>>"), types);
        assert_ne!(types, "0");
        assert_eq!(fixture.ask("<<GET_TYPENUM_CDB>>"), "0");
        assert_eq!(fixture.ask("<<GET_TYPENUM_SDB>>"), "0");
        fixture.databases.system = Some(test_database());
        assert_eq!(fixture.ask("<<GET_TYPENUM_SDB>>"), types);
        fixture.databases.variable = Some(test_database());
        assert_eq!(fixture.ask("<<GET_TYPENUM_CDB>>"), types);
    }

    #[test]
    fn cut_by_width_keeps_whole_characters_inside_the_width() {
        let fixture = Fixture::default();
        let ask = |text: &str| fixture.ask(text);
        // The manual: width 8 keeps あああA (7) and not the next い.
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=8>>あああAいAAA"), "あああA");
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=2>>ABCD"), "AB");
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=9>>あああAい"), "あああAい");
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=0>>ABCD"), "");
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=-3>>ABCD"), "");
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=99>>ABCD"), "ABCD");
        // Half-width katakana count 1.
        assert_eq!(ask("<<CUT_STRING_WIDTH_COUNT=2>>ｱｲｳ"), "ｱｲ");
    }

    #[test]
    fn cut_by_bytes_snaps_to_the_next_character_boundary() {
        let fixture = Fixture::default();
        let ask = |text: &str| fixture.ask(text);
        // The manual's examples: bytes 5..8 of ABCDEGGHIJK, and 0..2.
        assert_eq!(ask("<<CUT_STRING_5_8>>ABCDEGGHIJK"), "GGH");
        assert_eq!(ask("<<CUT_STRING_0_2>>ABCDEGGHIJK"), "AB");
        assert_eq!(ask("<<CUT_STRING_2_4>>ABCDE"), "CD");
        // Each hiragana is 3 bytes; a cut inside one runs to its end.
        assert_eq!(ask("<<CUT_STRING_0_3>>あいう"), "あ");
        assert_eq!(ask("<<CUT_STRING_0_4>>あいう"), "あい");
        // A start inside a character moves on to the next boundary too.
        assert_eq!(ask("<<CUT_STRING_1_3>>あいう"), "");
        assert_eq!(ask("<<CUT_STRING_1_4>>あいう"), "い");
        assert_eq!(ask("<<CUT_STRING_0_100>>あい"), "あい");
        assert_eq!(ask("<<CUT_STRING_6_6>>あい"), "");
        assert_eq!(ask("<<CUT_STRING_4_2>>ABCDE"), "");
        assert_eq!(ask("<<CUT_STRING_-5_2>>ABCDE"), "AB");
    }

    #[test]
    fn cut_by_lines_is_inclusive_and_zero_based() {
        let fixture = Fixture::default();
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(ask("<<CUT_LINE_STRING_0_0>>ABC\nDEF"), "ABC");
        assert_eq!(ask("<<CUT_LINE_STRING_1_2>>ABC\nDEF\nGHI"), "DEF\nGHI");
        assert_eq!(ask("<<CUT_LINE_STRING_1_99>>ABC\nDEF\nGHI"), "DEF\nGHI");
        assert_eq!(ask("<<CUT_LINE_STRING_5_6>>ABC\nDEF"), "");
        assert_eq!(ask("<<CUT_LINE_STRING_2_1>>ABC\nDEF\nGHI"), "");
        assert_eq!(ask("<<CUT_LINE_STRING_-1_0>>ABC\nDEF"), "ABC");
    }

    #[test]
    fn auto_return_wraps_at_the_width() {
        let fixture = Fixture::default();
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(
            ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=8>>あいうえおかきくけこ"),
            "あいうえ\nおかきく\nけこ"
        );
        // A character that does not fit starts the next line.
        assert_eq!(
            ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=3>>aあいb"),
            "aあ\nいb"
        );
        // Existing breaks stay and restart the count.
        assert_eq!(
            ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=4>>abc\ndefgh"),
            "abc\ndefg\nh"
        );
        assert_eq!(ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=10>>short"), "short");
        // A character wider than the width still gets its own line.
        assert_eq!(ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=1>>あい"), "あ\nい");
        assert_eq!(ask("<<AUTO_RETURN_STRING_WIDTH_COUNT=0>>ab"), "a\nb");
    }

    #[test]
    fn xy_lists_name_every_array_in_order() {
        let mut fixture = Fixture::default();
        assert_eq!(fixture.ask("<<GET_XY_LIST>>"), "");
        assert_eq!(fixture.ask("<<GET_XYN_LIST>>"), "");
        let xy = &mut fixture.databases.xy_arrays;
        for id in [12, 3, 7] {
            xy.array_mut(&XyTarget::Numeric(id)).set(0, 0, 1);
        }
        for name in ["zeta", "Alpha", "mid"] {
            xy.array_mut(&XyTarget::Named(name.to_owned())).set(0, 0, 1);
        }
        assert_eq!(fixture.ask("<<GET_XY_LIST>>"), "3\n7\n12");
        assert_eq!(fixture.ask("<<GET_XYN_LIST>>"), "Alpha\nmid\nzeta");
    }

    #[test]
    fn deleting_the_save_cache_answers_1() {
        assert_eq!(Fixture::default().ask("<<DELETE_SAVE_CACHE>>"), "1");
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    fn bmp(width: i32, height: i32) -> Vec<u8> {
        let mut bytes = b"BM".to_vec();
        bytes.extend_from_slice(&[0; 12]);
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        // SOI, an APP0 segment to skip, then SOF2.
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        bytes.extend_from_slice(&[0xFF, 0xC2, 0x00, 0x0B, 0x08]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[1, 1, 0x11, 0]);
        bytes
    }

    #[test]
    fn image_size_reads_png_bmp_and_jpeg_headers() {
        let mut host = ProbeHost::default();
        host.files
            .insert("Data/CharaChip/a.png".to_owned(), png(144, 192));
        host.files
            .insert("Data/Picture/b.bmp".to_owned(), bmp(640, -480));
        host.files
            .insert("Data/Picture/c.jpg".to_owned(), jpeg(320, 240));
        host.files
            .insert("Data/Picture/bad.png".to_owned(), b"nope".to_vec());
        let fixture = Fixture::with_host(host);
        // The file name needs no `Data/`.
        assert_eq!(fixture.ask("<<GET_IMAGE_SIZE>>CharaChip/a.png"), "144\n192");
        assert_eq!(fixture.ask("<<GET_IMAGE_SIZE>>Picture/b.bmp"), "640\n480");
        assert_eq!(fixture.ask("<<GET_IMAGE_SIZE>>Picture/c.jpg"), "320\n240");
        assert_eq!(
            fixture.ask("<<GET_IMAGE_SIZE>>Picture/bad.png"),
            "<<NotFound>>"
        );
        assert_eq!(
            fixture.ask("<<GET_IMAGE_SIZE>>Picture/none.png"),
            "<<NotFound>>"
        );
    }

    #[test]
    fn sound_time_is_the_hosts_length_or_minus_one() {
        let mut host = ProbeHost::default();
        host.sounds
            .insert("Data/SystemFile/SE_Action.ogg".to_owned(), 1300);
        let fixture = Fixture::with_host(host);
        assert_eq!(
            fixture.ask("<<GET_SOUNDTIME>>Data/SystemFile/SE_Action.ogg"),
            "1300"
        );
        assert_eq!(fixture.ask("<<GET_SOUNDTIME>>Data/SE/none.ogg"), "-1");
        assert_eq!(Fixture::default().ask("<<GET_SOUNDTIME>>x.ogg"), "-1");
    }

    #[test]
    fn picture_file_names_or_text() {
        use crate::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
        let mut fixture = Fixture::default();
        let show = |id: i32, source: PictureSource| PictureCommand {
            ids: (id, id),
            delay: 0,
            action: PictureAction::Show {
                source,
                change: PictureChange::default(),
            },
        };
        fixture.pictures.apply(show(
            100,
            PictureSource::File("SystemFile/WindowBase.png".to_owned()),
        ));
        fixture.pictures.apply(show(
            101,
            PictureSource::Text(crate::text_codes::expand("Hello\nthere", |_, _| None)),
        ));
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(
            ask("<<GET_FILENAME_FROM_PICTURE>>100"),
            "SystemFile/WindowBase.png"
        );
        assert_eq!(ask("<<GET_FILENAME_FROM_PICTURE>>101"), "Hello\nthere");
        assert_eq!(ask("<<GET_FILENAME_FROM_PICTURE>>102"), "<<NotFound>>");
        assert_eq!(ask("<<GET_FILENAME_FROM_PICTURE>>-5"), "<<NotFound>>");
    }

    #[test]
    fn tile_file_names_come_from_the_maps_tileset() {
        let mut fixture = Fixture::default();
        let ask = |fixture: &Fixture, text: &str| fixture.ask(text);
        assert_eq!(ask(&fixture, "<<GET_TILE_FILENAME>>0"), "<<NotFound>>");
        let autotiles = (1..=31)
            .map(|n| format!("MapChip/[A]Auto{n}.png"))
            .collect();
        let grid = crate::map_info::MapGrid {
            tileset: Some(crate::save::MapTileset {
                chip: "MapChip/base.png".to_owned(),
                autotile_chips: autotiles,
                passability: vec![],
            }),
            ..crate::map_info::MapGrid::default()
        };
        fixture.map.grid = std::sync::Arc::new(grid);
        assert_eq!(ask(&fixture, "<<GET_TILE_FILENAME>>0"), "MapChip/base.png");
        assert_eq!(
            ask(&fixture, "<<GET_TILE_FILENAME>>1"),
            "MapChip/[A]Auto1.png"
        );
        assert_eq!(
            ask(&fixture, "<<GET_TILE_FILENAME>>31"),
            "MapChip/[A]Auto31.png"
        );
        assert_eq!(ask(&fixture, "<<GET_TILE_FILENAME>>32"), "<<NotFound>>");
        assert_eq!(ask(&fixture, "<<GET_TILE_FILENAME>>-1"), "<<NotFound>>");
    }

    #[test]
    fn map_event_graphics_are_a_sheet_a_tile_or_not_found() {
        use crate::map_info::{CharacterInfo, EventInfo};
        use crate::native_characters::{EventRecord, LiveEvent, MapEventPages, PageRecord};
        let info = |id: u32| CharacterInfo {
            event: Some(EventInfo {
                id,
                page: Some(0),
                trigger: 0,
                range: (0, 0),
                erased: false,
            }),
            ..CharacterInfo::default()
        };
        let page = |tile_id: i32| PageRecord {
            tile_id,
            opacity: 255,
            render_mode: 0,
            direction: 2,
            frame: 1,
            settings: [0; 3],
            move_type: 0,
            flags: 0,
            route_flags: 0,
            shadow_graphic: 0,
            route: Vec::new(),
            commands: std::sync::Arc::default(),
        };
        let mut fixture = Fixture::default();
        fixture.map.events = vec![info(1), info(2), info(3)];
        fixture.map.graphics = vec![
            "CharaChip/Doctor.png".to_owned(),
            String::new(),
            String::new(),
        ];
        fixture.map.looks = vec![
            LiveEvent::of_page(Some(0), Some(&page(-1))),
            LiveEvent::of_page(Some(0), Some(&page(15))),
            LiveEvent::of_page(None, None),
        ];
        let record = |id: u32, tile: i32| EventRecord {
            id,
            name: String::new(),
            pages: vec![page(tile)],
        };
        fixture.map.pages = MapEventPages(std::sync::Arc::new(vec![
            record(1, -1),
            record(2, 15),
            record(3, -1),
        ]));
        let ask = |text: &str| fixture.ask(text);
        assert_eq!(ask("<<GET_MAPEV_FILENAME>>1"), "CharaChip/Doctor.png");
        assert_eq!(ask("<<GET_MAPEV_FILENAME>>2"), "<TILE>15");
        assert_eq!(ask("<<GET_MAPEV_FILENAME>>3"), "");
        assert_eq!(ask("<<GET_MAPEV_FILENAME>>9"), "<<NotFound>>");
    }
}
