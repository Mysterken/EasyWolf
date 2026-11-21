//! A battle movie common event ends by counting frames, not by polling the video. The shape of the
//! game's own one (a synthetic copy, with no game files): it reads the clip's name and its length
//! in frames from row `C[0]` of user database type 20, shows the clip as picture 790000, waits
//! `Wait [C10]` and erases the picture. The host draws a video clip as a 1x1 transparent stand-in,
//! so the picture has no duration of its own to wait for: the event must complete after exactly
//! the database's number of wait ticks.

use wolf_core::interpreter::{ControlInput, OPCODE_CALL, OPCODE_DB_QUERY, OPCODE_PICTURE};
use wolf_core::variables::EventScope;
use wolf_core::{CommonEvents, Databases, EventInterpreter, EventWorld, InterpreterSignal};
use wolf_parsers::{
    CommonEvent, CommonEventReturnValue, DbDataEntry, DbFieldSchema, DbType, DbValueIndex,
    EventCommand, WolfDatabase, WolfString,
};

/// The common event that plays a clip, and the user database type that lists them.
const MOVIE_EVENT: u32 = 325;
const MOVIE_LIST_TYPE: i32 = 20;
/// The picture the clip is shown as.
const MOVIE_PICTURE: i32 = 790_000;
/// The clip row the test plays, and its length in frames.
const CLIP_ROW: i32 = 1;
const CLIP_FRAMES: i32 = 95;
/// The same length as a tick count.
const CLIP_TICKS: u32 = 95;
/// The call target of the movie event (`500000 +` its id).
const MOVIE_CALL: i32 = 500_325;
/// `C[0]` and `C[10]` of the common event, and its string variable `S[5]`.
const ARG_0: i32 = 1_600_000;
const SELF_VAR_10: i32 = 1_600_010;
const SELF_STRING_5: i32 = 1_660_005;
/// Flags of a database read: the user database (2) in bits 8..12, the read mode in bit 12.
const USER_DB_READ: i32 = (2 << 8) | (1 << 12);
/// Ticks the event may take before the test gives up.
const TICK_LIMIT: u32 = 1_000;

fn command(opcode: u32, ints: &[i32], strings: &[&str]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: ints.to_vec(),
        branch_depth: 0,
        str_args: strings.iter().map(|s| WolfString::new(*s)).collect(),
        route: None,
    }
}

fn field(name: &str, value_index: DbValueIndex) -> DbFieldSchema {
    DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    }
}

fn db_type(name: &str, fields: Vec<DbFieldSchema>, data: Vec<DbDataEntry>) -> DbType {
    DbType {
        name: WolfString::new(name),
        description: WolfString::default(),
        fields,
        data,
        name_source: 0,
        index_infos: Vec::new(),
    }
}

/// A user database whose type 20 lists clips: a file name, then a length in frames.
fn user_database() -> WolfDatabase {
    let clip = |file: &str, frames: i32| DbDataEntry {
        name: WolfString::default(),
        int_values: vec![frames],
        string_values: vec![WolfString::new(file)],
    };
    let clips = db_type(
        "clips",
        vec![
            field("file", DbValueIndex::String(0)),
            field("frames", DbValueIndex::Int(0)),
        ],
        vec![
            clip("Movie/none.ogv", 0),
            clip("Movie/clip.ogv", CLIP_FRAMES),
        ],
    );
    let mut types: Vec<_> = (0..MOVIE_LIST_TYPE)
        .map(|n| db_type(&format!("filler {n}"), Vec::new(), Vec::new()))
        .collect();
    types.push(clips);
    WolfDatabase {
        is_utf8: true,
        types,
    }
}

/// The movie event: read the clip, show it, wait for its length, erase it.
fn movie_event() -> CommonEvent {
    let read_name = command(
        OPCODE_DB_QUERY,
        &[MOVIE_LIST_TYPE, ARG_0, 0, USER_DB_READ, SELF_STRING_5],
        &[],
    );
    let read_frames = command(
        OPCODE_DB_QUERY,
        &[MOVIE_LIST_TYPE, ARG_0, 1, USER_DB_READ, SELF_VAR_10],
        &[],
    );
    let show = command(OPCODE_PICTURE, &[0, MOVIE_PICTURE], &["Movie/clip.ogv"]);
    let wait = command(180, &[SELF_VAR_10], &[]);
    let erase = command(OPCODE_PICTURE, &[2, MOVIE_PICTURE, 0, 0], &[]);
    CommonEvent {
        id: MOVIE_EVENT,
        condition_flags: 0,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 1,
        arg_str_count: 0,
        name: WolfString::new("movie"),
        commands: vec![read_name, read_frames, show, wait, erase],
        description: WolfString::default(),
        memo: WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0, 1, 2, 3, 4],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: WolfString::default(),
        return_value: Some(CommonEventReturnValue {
            label: WolfString::default(),
            cself_index: u32::MAX,
        }),
    }
}

/// What one run of the movie event left behind.
struct Played {
    world: EventWorld,
    /// The ticks the event took, `None` if it did not complete.
    ticks: Option<u32>,
    /// Whether a picture was on screen at the end of any tick, i.e. across a frame boundary.
    showing: bool,
}

/// Plays clip row `row` through a call like the battle's: `210 [500325, 1, row]`.
fn play(row: i32) -> Played {
    let mut world = EventWorld {
        common_events: CommonEvents::new(&[movie_event()]),
        databases: Databases::new(Some(user_database()), None, None),
        ..EventWorld::default()
    };
    let scope = EventScope {
        map_id: 0,
        event_id: 0,
    };
    let call = command(OPCODE_CALL, &[MOVIE_CALL, 1, row], &[]);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(scope, &[call]);
    let mut showing = false;
    let mut ticks = None;
    for tick in 1..=TICK_LIMIT {
        let signal = interpreter.resume(&ControlInput::NONE, &mut world);
        showing |= !world.pictures.restorable().is_empty();
        if signal == Some(InterpreterSignal::Completed) {
            ticks = Some(tick);
            break;
        }
    }
    Played {
        world,
        ticks,
        showing,
    }
}

#[test]
fn a_clip_event_waits_its_listed_frames_then_completes() {
    let Played {
        world,
        ticks,
        showing,
    } = play(CLIP_ROW);
    assert!(showing, "the clip was never shown as a picture");
    // The first tick runs the reads and the show and sets the wait; the wait then holds the event
    // for the listed frames, and the tick after the last one erases the picture and ends it.
    assert_eq!(ticks, Some(CLIP_TICKS + 1));
    assert!(
        world.pictures.restorable().is_empty(),
        "the clip's picture is erased at the end"
    );
}

#[test]
fn a_longer_clip_row_waits_longer() {
    let short = play(CLIP_ROW);
    let none = play(0);
    // `Wait 0` does not yield: the show, the wait and the erase all run inside the first tick, so
    // the picture never survives a frame boundary.
    assert_eq!(none.ticks, Some(1));
    assert!(
        !none.showing,
        "a 0-frame clip is erased in the tick it is shown"
    );
    assert!(
        short.showing,
        "a listed-length clip stays shown while it waits"
    );
    assert!(none.ticks < short.ticks);
}
