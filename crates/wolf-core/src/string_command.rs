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
    if text.starts_with(find_path::PREFIX) {
        let tiles = sources.map.grid.unit_tiles();
        let tiles = tiles.as_ref().map(|tiles| tiles as &dyn PathTiles);
        let entities = Entity::of_map(sources.map);
        let found = run_find_path_xy(
            text,
            tiles,
            &entities,
            sources.this_event,
            sources.map.map_loop,
        );
        *xy = found.xy;
        return Some(found.answer);
    }
    if text.starts_with(find_path::XY_PREFIX) {
        log::warn!("{} is not implemented: {text}", find_path::XY_PREFIX);
        return None;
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
}
