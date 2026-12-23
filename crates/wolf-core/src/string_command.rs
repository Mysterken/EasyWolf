//! Command 122's special commands and files.
//!
//! The operation `0x40200` hands its text to Game.exe's special command
//! handler: a text starting `<<NAME>>` is replaced by the
//! command's answer ([`run_special_command`]). Load File (`0x500`) and Save
//! to File (`0x600`) read and write text files through the host
//! ([`StringHost`]); so does a speech command.

use std::fmt;
use std::rc::Rc;

use wolf_parsers::protection::is_wolfx;
use wolf_parsers::text::{decode_shift_jis, encode_shift_jis};

use crate::common_event::CommonEvents;
use crate::database::{Databases, DbKind};
use crate::find_path::{self, Entity, PathTiles, run_find_path_xy};
use crate::interpreter::parse_leading_int;
use crate::map_info::MapInfo;
use crate::picture::{PictureSource, Pictures};
use crate::speech;
use crate::text_codes::without_markers;
use crate::xy_array::XyPath;

mod image_pixel;
pub use image_pixel::ImagePixel;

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

    /// The pixel at `(x, y)` of the image at `path` (`<<GET_IMAGE_ARGB_X=`),
    /// looked for under `Data/` first, then as given; `None` when there is no
    /// such file or it cannot be decoded.
    fn image_pixel(&self, path: &str, x: i32, y: i32) -> Option<ImagePixel> {
        let _ = (path, x, y);
        None
    }
}

/// The host's [`StringHost`], if it installed one; without one, every file
/// is missing, nothing is written and nothing is spoken. It holds no game
/// state, so any two compare equal.
#[derive(Clone, Default)]
pub struct StringServices(Option<Rc<dyn StringHost>>);

impl StringServices {
    /// Wraps `host` as the installed services.
    pub fn new(host: Rc<dyn StringHost>) -> Self {
        Self(Some(host))
    }

    /// Returns the bytes of the file at `path`, or `None` when there is no host or no such file.
    pub fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.as_ref()?.read_file(path)
    }

    /// Writes `bytes` to the file at `path`; returns whether it was written (`false` without a host).
    pub fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        self.0
            .as_ref()
            .is_some_and(|host| host.write_file(path, bytes))
    }

    /// Lists the entries of `folder_path`, or `None` when there is no host or no such folder.
    pub fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        self.0.as_ref()?.list_folder(folder_path)
    }

    /// Speaks `request`; returns whether a voice was started (`false` without a host).
    pub fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        self.0.as_ref().is_some_and(|host| host.speak(request))
    }

    /// Returns the game's title and version strings, if the host knows them.
    pub fn game_title(&self) -> Option<(String, String)> {
        self.0.as_ref()?.game_title()
    }

    /// Returns the playing time in milliseconds of the audio file at `path`, if it can be measured.
    pub fn sound_duration_ms(&self, path: &str) -> Option<u64> {
        self.0.as_ref()?.sound_duration_ms(path)
    }

    /// Returns the pixel at `(x, y)` of the image at `path`, if the host can decode it.
    pub fn image_pixel(&self, path: &str, x: i32, y: i32) -> Option<ImagePixel> {
        self.0.as_ref()?.image_pixel(path, x, y)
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

    /// Enter was pressed for the open input: answers it with the text typed
    /// so far unless the host already answered.
    pub(crate) fn simulate_enter(&mut self) {
        if self.request.is_some() && self.answer.is_none() {
            self.answer = Some(TextInputAnswer::Entered(self.typed.clone()));
        }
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
    /// The text to speak.
    pub text: &'a str,
    /// Spoken by the first voice whose name contains it (`wcsstr`);
    /// the default voice when none does, or when it is empty.
    pub voice: Option<&'a str>,
    /// The `SPEED` option: the speech rate, if given.
    pub speed: Option<i32>,
    /// The volume to speak at. With `/ABS`, the `VOL` option as written
    /// (`None` when missing). Without it, the command hands the host the
    /// option (100 when missing) already scaled by the SE master volume,
    /// system variable 102.
    pub volume: Option<i32>,
    /// `/ABS`: the volume is not to be scaled, neither by the SE master
    /// volume nor by the player's volume settings.
    pub absolute: bool,
}

/// What the special command handler reads besides its text.
pub struct SpecialSources<'a> {
    /// The common events, for the name lookups.
    pub common_events: &'a CommonEvents,
    /// The map events of the map shown, `(id, name)` in map order.
    pub map_events: &'a [(u32, String)],
    /// The databases, for the name lookups.
    pub databases: &'a Databases,
    /// The host services (files, speech, sound lengths).
    pub host: &'a StringServices,
    /// The map the path search reads, and the map event running the command
    /// (`/MOVE_EV=-1`).
    pub map: &'a MapInfo,
    /// The map event running the command, if a map event does.
    pub this_event: Option<u32>,
    /// The pictures shown (`<<GET_FILENAME_FROM_PICTURE>>`).
    pub pictures: &'a Pictures,
    /// The SE master volume in percent (system variable 102), which scales
    /// `<<MS_VOICE_PLAY>>` without `/ABS`.
    pub se_master_volume: i32,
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
///   each `\` becomes `X` and the line breaks and compiled text codes go;
/// - `<<GET_MAPEVENT_ID_FROM_NAME>>name`, `<<GET_MAPEVENT_NAME_FROM_ID>>id`:
///   the map event of the map shown by name (the last of a name wins,
///   `-1` when none) or by ID (`<<NotFound>>`);
/// - `<<GET_COMMONEVENT_ID_FROM_NAME>>name`,
///   `<<GET_COMMONEVENT_NAME_FROM_ID>>id`: the same for common events (the
///   last event of a name wins and unnamed ones are left out);
/// - `<<GET_ISNUMBER_CDB/TYPE=t/ITEM=i>>` (also `SDB`, `UDB`): `1` when the
///   database field is a number, `0` when a string, or an error text
///   (`is_number_field`);
/// - `<<MS_VOICE_PLAY…>>text`: speaks through the host; `1` when it did,
///   else the text stays (the failure paths jump past the store);
/// - `<<GET_IMAGE_ARGB_X=x/Y=y>>file`: `alpha`, `red`, `green`, `blue` of that
///   pixel on four lines ([`StringHost::image_pixel`]), or an error text;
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
        // A backslash counts, written out or compiled; no other code does.
        let rest: String = without_markers(&rest.replace("\u{1}\u{2}\u{1}", "X"))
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
        let tiles = tiles.as_ref().map(|tiles| -> &dyn PathTiles { tiles });
        let entities = Entity::of_map(sources.map);
        let found = run_find_path_xy(
            text,
            tiles,
            &entities,
            sources.this_event,
            sources.map.map_loop,
            sources.map.compat,
        );
        *xy = found.xy;
        return Some(found.answer);
    }
    if let Some(rest) = text.strip_prefix(image_pixel::PREFIX) {
        return Some(image_pixel::answer(sources.host, rest));
    }
    if let Some(answer) = run_hidden_code(text, sources) {
        return Some(answer);
    }
    if let Some(rest) = text.strip_prefix(SPEECH) {
        let mut request = speech_request(rest);
        if !request.absolute {
            let scaled = speech::under_se_master(request.volume, sources.se_master_volume);
            request.volume = Some(scaled);
        }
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
    while let Some(&current) = name.get(n) {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p = p.saturating_add(1);
            }
            Some(&c) if c == '?' || c == current => {
                p = p.saturating_add(1);
                n = n.saturating_add(1);
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    star = Some((star_p, star_n.saturating_add(1)));
                    p = star_p.saturating_add(1);
                    n = star_n.saturating_add(1);
                }
                None => return false,
            },
        }
    }
    pattern.iter().skip(p).all(|&c| c == '*')
}

/// `<<LOAD_CHECK_WOLFX_FILE>>`: `<<NotFound>>` when the `.wolfx` file of `path` (the name with
/// `.wolfx` added when it lacks it) is not there, else `<<Failed>>`. The engine does not read
/// protected files, so the file is only looked for by name among the entries of its folder:
/// its bytes are never read, let alone decoded.
fn wolfx_file_check(host: &StringServices, path: &str) -> String {
    let path = if is_wolfx(path, &[]) {
        path.to_owned()
    } else {
        format!("{path}.wolfx")
    };
    let (folder, name) = path.rsplit_once(['/', '\\']).unwrap_or(("", &path));
    let listed = host
        .list_folder(folder)
        .is_some_and(|names| names.iter().any(|entry| entry.eq_ignore_ascii_case(name)));
    if listed {
        "<<Failed>>".to_owned()
    } else {
        NOT_FOUND.to_owned()
    }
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
        "LOAD_CHECK_WOLFX_FILE" => wolfx_file_check(host, rest),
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
    let mut used: usize = 0;
    let mut out = String::new();
    for c in text.chars() {
        let step = if matches!(c, '\r' | '\n') {
            0
        } else {
            text_width(c.encode_utf8(&mut [0; 4]))
        };
        if used.saturating_add(step) > limit {
            break;
        }
        used = used.saturating_add(step);
        out.push(c);
    }
    out
}

/// `text` with a line break wherever the next character would pass `width`;
/// breaks already there restart the count. A line holds at least one
/// character, however wide.
fn wrap_to_width(text: &str, width: i32) -> String {
    let limit = usize::try_from(width).unwrap_or(0);
    let mut used: usize = 0;
    let mut out = String::new();
    for c in text.chars() {
        if c == '\n' {
            used = 0;
        } else if c != '\r' {
            let step = text_width(c.encode_utf8(&mut [0; 4]));
            if used > 0 && used.saturating_add(step) > limit {
                out.push('\n');
                used = 0;
            }
            used = used.saturating_add(step);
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
            at = at.saturating_add(1);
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

/// The `len` bytes of `bytes` from `at`; `None` past the end.
fn bytes_at(bytes: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(len)?)
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes_at(bytes, at, 4)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(bytes_at(bytes, at, 4)?.try_into().ok()?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        bytes_at(bytes, at, 2)?.try_into().ok()?,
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
                bytes_at(bytes, at, 2)?.try_into().ok()?,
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
        let marker = *bytes.get(at.checked_add(1)?)?;
        match marker {
            0xFF => at = at.checked_add(1)?,
            // Markers without a length.
            0x01 | 0xD0..=0xD8 => at = at.checked_add(2)?,
            // Start of frame (not the table / arithmetic markers).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                return Some((
                    be16(bytes, at.checked_add(7)?)?,
                    be16(bytes, at.checked_add(5)?)?,
                ));
            }
            0xD9 | 0xDA => return None,
            _ => {
                let length = usize::try_from(be16(bytes, at.checked_add(2)?)?).ok()?;
                at = at.checked_add(2)?.checked_add(length)?;
            }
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
            _ => tileset.autotile_chips.get(n.saturating_sub(1)),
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
    let type_index = parse_leading_int(&rest[type_at.saturating_add(TYPE.len())..]);
    let types = databases.type_count(kind);
    if i64::try_from(types).unwrap_or(i64::MAX) <= i64::from(type_index) {
        return format!(
            "-1 <<Error>> Type Overflow: max={}",
            i64::try_from(types).unwrap_or(i64::MAX).saturating_sub(1)
        );
    }
    // `/ITEM=` is searched from one past `/TYPE=`'s start.
    let Some(item_at) = rest
        .get(type_at.saturating_add(1)..)
        .and_then(|after| after.find(ITEM))
        .map(|at| at.saturating_add(type_at).saturating_add(1))
    else {
        return "<<Error>> Not found \"/ITEM=\"".to_owned();
    };
    let item = parse_leading_int(&rest[item_at.saturating_add(ITEM.len())..]);
    let fields = usize::try_from(type_index)
        .ok()
        .and_then(|t| databases.field_count(kind, t))
        .unwrap_or(0);
    if i64::try_from(fields).unwrap_or(i64::MAX) <= i64::from(item) {
        return format!(
            "-1 <<Error>> Item Overflow: max={}",
            i64::try_from(fields).unwrap_or(i64::MAX).saturating_sub(1)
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
    let after = |key: &str| {
        rest.find(key)
            .map(|at| &rest[at.saturating_add(key.len())..])
    };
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

crate::savestate::codec::persist_struct!(TextInput {
    request,
    answer,
    typed
});

#[cfg(test)]
mod tests;
