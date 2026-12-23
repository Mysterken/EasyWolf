//! Unit tests of the `string_command` module.

use super::*;
use crate::test_support::{test_common_event, test_database};
use crate::xy_array::XyTarget;
use pretty_assertions::assert_eq;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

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
        se_master_volume: 100,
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
    // Text codes count nothing, so a game can size a window to the text it shows.
    let coded = crate::text_codes::encode_markers(
        "<<GET_STRING_WIDTH_COUNT>>\\f[20]\\my[-3]\\c[4]ab\\\\c",
        |_, _| None,
    );
    assert_eq!(run(&coded, &common, &[]).as_deref(), Some("4"));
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
        user: Some(test_database().into()),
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
        se_master_volume: 100,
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
        se_master_volume: 100,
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
fn the_se_master_scales_speech_unless_abs() {
    let common = CommonEvents::default();
    let databases = Databases::default();
    let host = Rc::new(MemoryHost::default());
    let services = StringServices::new(host.clone());
    let volume_at = |text: &str, se_master_volume: i32| {
        let sources = SpecialSources {
            common_events: &common,
            map_events: &[],
            databases: &databases,
            host: &services,
            map: &MapInfo::default(),
            this_event: None,
            pictures: &Pictures::default(),
            se_master_volume,
        };
        assert_eq!(run_special_command(text, &sources).as_deref(), Some("1"));
        host.spoken.borrow().last().unwrap().3
    };
    let scaled = "<<MS_VOICE_PLAY/VOL=80>>Hi";
    assert_eq!(volume_at(scaled, 100), Some(80));
    assert_eq!(volume_at(scaled, 50), Some(40));
    assert_eq!(volume_at(scaled, -1), Some(0));
    assert_eq!(volume_at(scaled, 150), Some(120));
    assert_eq!(volume_at("<<MS_VOICE_PLAY>>Hi", 25), Some(25));
    // `/ABS`: as written, a missing volume staying missing.
    assert_eq!(volume_at("<<MS_VOICE_PLAY/VOL=80/ABS>>Hi", 0), Some(80));
    assert_eq!(volume_at("<<MS_VOICE_PLAY/ABS>>Hi", 0), None);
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
            se_master_volume: 100,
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
    /// How many files were read.
    reads: Rc<Cell<usize>>,
}

impl StringHost for ProbeHost {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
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
fn wolfx_check_finds_the_file_by_name_without_reading_it() {
    let mut host = ProbeHost::default();
    host.files.insert("Data/a.ttf.wolfx".to_owned(), vec![1]);
    host.folders.insert(
        "Data".to_owned(),
        vec!["a.ttf.wolfx".to_owned(), "other.png".to_owned()],
    );
    let reads = Rc::clone(&host.reads);
    let fixture = Fixture::with_host(host);
    // `.wolfx` is added when missing. The engine does not read a protected
    // file, so one that is there answers `<<Failed>>` and is never read.
    assert_eq!(
        fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/a.ttf"),
        "<<Failed>>"
    );
    assert_eq!(
        fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/a.ttf.wolfx"),
        "<<Failed>>"
    );
    assert_eq!(
        fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data\\A.TTF.WOLFX"),
        "<<Failed>>"
    );
    assert_eq!(
        fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/b.ttf"),
        "<<NotFound>>"
    );
    assert_eq!(
        fixture.ask("<<LOAD_CHECK_WOLFX_FILE>>Data/other.png"),
        "<<NotFound>>"
    );
    assert_eq!(reads.get(), 0, "no file was read");
    // Without a host nothing is there.
    assert_eq!(
        Fixture::default().ask("<<LOAD_CHECK_WOLFX_FILE>>Data/a.ttf"),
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
    fixture.databases.user = Some(test_database().into());
    let types = fixture.databases.type_count(DbKind::User).to_string();
    assert_eq!(fixture.ask("<<GET_TYPENUM_UDB>>"), types);
    assert_ne!(types, "0");
    assert_eq!(fixture.ask("<<GET_TYPENUM_CDB>>"), "0");
    assert_eq!(fixture.ask("<<GET_TYPENUM_SDB>>"), "0");
    fixture.databases.system = Some(test_database().into());
    assert_eq!(fixture.ask("<<GET_TYPENUM_SDB>>"), types);
    fixture.databases.variable = Some(test_database().into());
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
        conditions: Default::default(),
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

/// A host that implements none of the trait's methods.
struct SilentHost;

impl StringHost for SilentHost {}

#[test]
fn a_host_that_implements_nothing_answers_like_no_host() {
    let speech = SpeechRequest {
        text: "hello",
        voice: None,
        speed: None,
        volume: None,
        absolute: false,
    };
    for services in [
        StringServices::default(),
        StringServices::new(Rc::new(SilentHost)),
    ] {
        assert_eq!(services.read_file("a.txt"), None);
        assert!(!services.write_file("a.txt", b"x"));
        assert_eq!(services.list_folder("Data"), None);
        assert!(!services.speak(&speech));
        assert_eq!(services.game_title(), None);
        assert_eq!(services.sound_duration_ms("Data/BGM/a.ogg"), None);
    }
    assert_eq!(
        format!("{:?}", StringServices::default()),
        "StringServices(none)"
    );
    assert_eq!(
        format!("{:?}", StringServices::new(Rc::new(SilentHost))),
        "StringServices(installed)"
    );
}

/// One 4 by 3 image, `Picture/body.png`, transparent black but for (2, 1).
struct PixelHost;

impl StringHost for PixelHost {
    fn image_pixel(&self, path: &str, x: i32, y: i32) -> Option<ImagePixel> {
        if path != "Picture/body.png" {
            return None;
        }
        Some(match (x, y) {
            (2, 1) => ImagePixel::Color([10, 20, 30, 40]),
            (0..4, 0..3) => ImagePixel::Color([0; 4]),
            _ => ImagePixel::OutOfBounds {
                width: 4,
                height: 3,
            },
        })
    }
}

fn ask_pixel(text: &str) -> String {
    let host = StringServices::new(Rc::new(PixelHost));
    let fixture = Fixture::default();
    let common = CommonEvents::default();
    let sources = SpecialSources {
        common_events: &common,
        map_events: &fixture.events,
        databases: &fixture.databases,
        host: &host,
        map: &fixture.map,
        this_event: None,
        pictures: &fixture.pictures,
        se_master_volume: 100,
    };
    run_special_command(text, &sources).expect("answered")
}

#[test]
fn image_argb_answers_alpha_first_on_four_lines() {
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=2/Y=1>>Picture/body.png"),
        "40\n10\n20\n30"
    );
    // The coordinates are the numbers the texts start with.
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=2px/Y=1px>>Picture/body.png"),
        "40\n10\n20\n30"
    );
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=/Y=0>>Picture/body.png"),
        "0\n0\n0\n0"
    );
}

#[test]
fn image_argb_reports_points_outside_and_missing_files() {
    for point in ["-1/Y=0", "0/Y=-1", "4/Y=0", "0/Y=3"] {
        assert_eq!(
            ask_pixel(&format!("<<GET_IMAGE_ARGB_X={point}>>Picture/body.png")),
            "<<X_Y_Over>> maxX=4/maxY=3",
            "{point}"
        );
    }
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=0/Y=0>>Picture/none.png"),
        "<<NotFound>>"
    );
}

#[test]
fn image_argb_reports_a_missing_part_and_refuses_outside_paths() {
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=1>>Picture/body.png"),
        "<<ERROR>> Missing \"/Y=\""
    );
    // The only `>>` comes before the Y coordinate.
    assert_eq!(
        ask_pixel("<<GET_IMAGE_ARGB_X=1>>/Y=2"),
        "<<ERROR>> Missing \">>\""
    );
    for file in [
        "",
        "../secret.png",
        "Picture\\..\\..\\x.png",
        "/etc/x.png",
        "\\x.png",
        "C:\\x.png",
    ] {
        assert_eq!(
            ask_pixel(&format!("<<GET_IMAGE_ARGB_X=0/Y=0>>{file}")),
            "<<InvalidFileName>>",
            "{file}"
        );
    }
}
