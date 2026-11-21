//! Shared helpers of the interpreter's opcode integration tests.
#![allow(dead_code, unused_imports)]

pub use std::rc::Rc;
pub use wolf_core::actor::RouteTarget;
pub use wolf_core::database::DbAddress;
pub use wolf_core::input::WaitCodes;
pub use wolf_core::interpreter::*;
pub use wolf_core::map_edit::ChipOverwrite;
pub use wolf_core::party::Party;
pub use wolf_core::picture::{Metrics, PictureAction, PictureChange, PictureMetrics, SAME};
pub use wolf_core::picture_effect::PictureEffect;
pub use wolf_core::save::{SYSTEM_CURRENT_SAVE, SYSTEM_SAVE_READ_CHECK};
pub use wolf_core::screen::ScreenTone;
pub use wolf_core::system_info::{SYSTEM_SCREEN_HEIGHT, SYSTEM_SCREEN_WIDTH};
pub use wolf_core::test_support::{command, message, move_route, test_common_event, test_database};
pub use wolf_core::text_codes::expand_values;
pub use wolf_core::variables::SYSTEM_STRING_MESSAGE_TEXT;
pub use wolf_core::*;
pub use wolf_parsers::map::page_options;
pub use wolf_parsers::{EventCommand, WolfEncoding, WolfString};

pub const SCOPE: EventScope = EventScope {
    map_id: 1,
    event_id: 7,
};
pub const NONE: ControlInput = ControlInput::NONE;
pub const CANCEL: ControlInput = ControlInput::press(InputSnapshot {
    cancel: true,
    ..InputSnapshot::NONE
});
pub const DOWN: ControlInput = ControlInput::press(InputSnapshot {
    down: true,
    ..InputSnapshot::NONE
});
pub const UP: ControlInput = ControlInput::press(InputSnapshot {
    up: true,
    ..InputSnapshot::NONE
});

/// `command` at branch depth `depth`.
pub fn at(depth: u8, mut command: EventCommand) -> EventCommand {
    command.branch_depth = depth;
    command
}

pub fn choices(header: i32, options: &[&str]) -> EventCommand {
    EventCommand {
        str_args: options.iter().map(|o| WolfString::new(*o)).collect(),
        ..command(OPCODE_CHOICES, &[header])
    }
}

pub fn shown(text: &str) -> Option<InterpreterSignal> {
    Some(InterpreterSignal::ShowMessage(text.to_owned()))
}

/// Starts `commands` and returns the interpreter and a fresh store.
pub fn run(commands: &[EventCommand]) -> (EventInterpreter, EventWorld) {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    (interpreter, EventWorld::default())
}

/// Resumes until the event completes, confirming every message, and
/// returns the messages shown.
pub fn messages(interpreter: &mut EventInterpreter, vars: &mut EventWorld) -> Vec<String> {
    let mut shown = Vec::new();
    let mut input = NONE;
    for _ in 0..1_000 {
        match interpreter.resume(&input, vars) {
            Some(InterpreterSignal::ShowMessage(text)) => shown.push(text),
            Some(InterpreterSignal::Completed) | None => return shown,
            Some(other) => panic!("unexpected {other:?}"),
        }
        input = ControlInput::CONFIRM;
    }
    panic!("event did not finish: {shown:?}")
}

/// Runs `commands` with `vars` and returns the messages shown.
pub fn messages_with(commands: &[EventCommand], mut vars: EventWorld) -> Vec<String> {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    messages(&mut interpreter, &mut vars)
}

/// Files in memory.
#[derive(Default)]
pub struct MemoryFiles(pub std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>);

impl wolf_core::string_command::StringHost for MemoryFiles {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(path).cloned()
    }

    fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        self.0.borrow_mut().insert(path.to_owned(), bytes.to_vec());
        true
    }
}

/// Folders in memory: each path lists its entries.
#[derive(Default)]
pub struct MemoryFolders {
    pub folders: std::collections::HashMap<String, Vec<String>>,
    pub files: std::collections::HashMap<String, Vec<u8>>,
}

impl wolf_core::string_command::StringHost for MemoryFolders {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }

    fn list_folder(&self, folder_path: &str) -> Option<Vec<String>> {
        self.folders.get(folder_path).cloned()
    }
}

/// The frame command count after `commands` run to their end on a
/// store whose `S[0]` holds "abc" and whose host has "Save/note.txt".
pub fn frame_cost_of(commands: &[EventCommand]) -> (u32, u64) {
    let mut host = MemoryFolders::default();
    host.files
        .insert("Save/note.txt".to_owned(), b"hello".to_vec());
    let (mut interpreter, mut world) = run(commands);
    world.strings = StringServices::new(Rc::new(host));
    world.variables.set_string(3_000_000, "abc");
    interpreter.resume(&NONE, &mut world);
    (world.variables.frame_commands, interpreter.executed())
}

/// A pointer at `(x, y)` with the buttons pressed this tick.
pub fn pointer(x: i32, y: i32, left: bool, right: bool) -> ControlInput {
    ControlInput::press(InputSnapshot {
        mouse: wolf_core::input::MouseState {
            x,
            y,
            left,
            right,
            middle: false,
            wheel: 0,
            ..wolf_core::input::MouseState::NONE
        },
        ..InputSnapshot::NONE
    })
}

// ---- loops -------------------------------------------------------------

/// `V[n] += by`.
pub fn add(n: i32, by: i32) -> EventCommand {
    command(121, &[2_000_000 + n, by, 0, 0x100])
}

pub fn v(world: &EventWorld, n: i32) -> i32 {
    world.variables.get_int(SCOPE, 2_000_000 + n)
}

/// Runs `commands` without input until they complete; returns the world.
pub fn run_to_end(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    for _ in 0..1_000 {
        if interpreter.resume(&NONE, &mut world) == Some(InterpreterSignal::Completed) {
            return world;
        }
    }
    panic!("event did not finish");
}

// ---- common events -----------------------------------------------------

pub fn world_with(events: Vec<wolf_parsers::CommonEvent>) -> EventWorld {
    EventWorld {
        common_events: wolf_core::common_event::CommonEvents::new(&events),
        ..EventWorld::default()
    }
}

// ---- databases ---------------------------------------------------------

pub fn db_world() -> EventWorld {
    EventWorld {
        databases: wolf_core::database::Databases::new(
            Some(test_database()),
            Some(test_database()),
            None,
        ),
        ..EventWorld::default()
    }
}

pub fn keys(f: impl FnOnce(&mut InputSnapshot)) -> InputSnapshot {
    let mut keys = InputSnapshot::NONE;
    f(&mut keys);
    keys
}

pub fn held(keys: InputSnapshot) -> ControlInput {
    ControlInput::between(&keys, &keys)
}

pub fn picture(int_args: &[i32], text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(150, int_args)
    }
}

/// Map 3, 20 x 15 tiles: the hero on (7, 11) facing up; event 7 (the
/// running event, [`SCOPE`]) half a tile left of (5, 3) on page 1
/// (trigger 1, range 2 x 0); event 12 on (2, 2) with no page.
pub fn info_map() -> MapInfo {
    use wolf_core::contact::HalfPoint;
    use wolf_core::map_info::{CharacterInfo, EventInfo};
    let event = |id, x, y, page| CharacterInfo {
        position: HalfPoint { x, y },
        direction: 4,
        event: Some(EventInfo {
            id,
            page,
            trigger: 1,
            range: (2, 0),
            erased: false,
        }),
        ..CharacterInfo::default()
    };
    MapInfo {
        map_id: 3,
        size: (20, 15),
        hero: CharacterInfo {
            position: HalfPoint::of_tile(7, 11),
            direction: 8,
            event: None,
            ..CharacterInfo::default()
        },
        events: vec![event(7, 9, 6, Some(0)), event(12, 4, 4, None)],
        ..MapInfo::default()
    }
}

/// Runs `commands` as event 7 on [`info_map`]; returns `V[0..n]` and the
/// indices of the commands skipped.
pub fn read_info(commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
    read_info_on(info_map(), commands, n)
}

/// Like [`read_info`], on `map`.
pub fn read_info_on(map: MapInfo, commands: &[EventCommand], n: i32) -> (Vec<i32>, Vec<usize>) {
    let mut world = EventWorld {
        map_info: map,
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_090, 12);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    interpreter.resume(&NONE, &mut world);
    let values = (0..n)
        .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
        .collect();
    let skipped = interpreter.take_unsupported();
    (values, skipped.iter().map(|s| s.index).collect())
}

/// [`info_map`] resized to a 20 x 15 map of 32 px tiles with the camera
/// at (64, 32), as CE 40's conversions see it.
pub fn screen_info_map() -> MapInfo {
    MapInfo {
        tile_size: 32,
        camera: (64, 32),
        ..info_map()
    }
}

/// Runs `commands` in `SCOPE` to the end; returns the skipped
/// commands' `(opcode, index)`.
pub fn skipped_running(world: &mut EventWorld, commands: &[EventCommand]) -> Vec<(u32, usize)> {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    while interpreter.resume(&NONE, world) != Some(InterpreterSignal::Completed) {}
    interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect()
}

pub fn label(opcode: u32, name: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(opcode, &[])
    }
}

// ---- corpus bytecode compatibility (Pro and 3.3 games) ------------------

/// Flags of a database command: kind in bits 8..12, the read mode in
/// bit 12 and the type given by name in bit 16.
pub fn db_flags(kind: i32, read: bool, by_name: bool) -> i32 {
    (kind << 8) | (i32::from(read) << 12) | (i32::from(by_name) << 16)
}

pub fn csv_world(files: &Rc<MemoryFiles>) -> EventWorld {
    let mut world = db_world();
    world.strings = StringServices::new(files.clone());
    world
}

pub fn file_io(path: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(path)],
        ..command(
            OPCODE_DB_FILE_IO,
            &[1, 0, 0, db_flags(0, false, false), 2_000_006],
        )
    }
}
