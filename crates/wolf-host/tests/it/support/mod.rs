//! Builders for the synthetic games the integration tests run: a `Data` folder held in memory, a
//! native save slot folder, and the event pages and commands a test scripts. Nothing here reads a
//! file, so every test built on it runs without the reference games.

pub mod map_file;

use std::rc::Rc;
use std::sync::Arc;

use wolf_core::collision::{BLANK_AUTOTILE_ID, NO_TILE};
use wolf_core::event::{TRIGGER_AUTORUN, TRIGGER_PARALLEL};
use wolf_core::interpreter::{ControlInput, OPCODE_SAVE_LOAD};
use wolf_core::save::{SaveWrite, StateLayout};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves};
use wolf_host::{AssetLoader, EngineHost, LoadedGame, MemoryFiles};
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::tileset::AUTOTILE_COUNT_V209;
use wolf_parsers::{CommonEvent, EventCommand, WolfString};

/// The build the synthetic games are saved as: the layout of a v3 save (31 auto-tiles, 16-pixel
/// tiles, as the synthetic game has), which the engine's native writer and loader decode.
pub const NATIVE_MAGIC: u16 = 0xA0;
/// The map the synthetic game starts on.
pub const START_MAP: u32 = 1;
/// The ticks a load's screen transition takes at most to hand the interpreters back.
pub const SETTLE_LIMIT: u32 = 600;

/// A command with integer arguments only.
pub fn command(opcode: u32, ints: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: ints.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// A command with integer and string arguments.
pub fn command_with_strings(opcode: u32, ints: &[i32], strings: &[&str]) -> EventCommand {
    EventCommand {
        str_args: strings.iter().map(|text| WolfString::new(*text)).collect(),
        ..command(opcode, ints)
    }
}

/// The condition flags of a parallel common event that ignores its condition (trigger 3).
const PARALLEL_ALWAYS: u8 = 0x23;

/// A common event named `name` that takes no arguments and returns nothing, started only by a
/// call.
pub fn common_event(id: u32, name: &str, commands: Vec<EventCommand>) -> CommonEvent {
    CommonEvent {
        id,
        condition_flags: 0,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new(name),
        commands,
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
        return_value: None,
    }
}

/// A common event that runs beside the main event every tick, whatever its condition.
pub fn parallel_common_event(id: u32, name: &str, commands: Vec<EventCommand>) -> CommonEvent {
    CommonEvent {
        condition_flags: PARALLEL_ALWAYS,
        ..common_event(id, name, commands)
    }
}

/// One event page with no graphic that runs `commands` on `trigger`.
pub fn page(trigger: u8, commands: Vec<EventCommand>) -> WolfEventPage {
    WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type: trigger,
        condition_operators: [0x20; 4],
        condition_variables: [0; 4],
        condition_values: [0; 4],
        movement_settings: [3; 3],
        move_type: 0,
        flags: 0x23,
        route_flags: 0,
        route: Vec::new(),
        commands,
        shadow_graphic: 0,
        contact_width: 0,
        contact_height: 0,
        extra_settings: Vec::new(),
    }
}

/// An event with one page.
pub fn event(id: u32, (x, y): (i32, i32), page: WolfEventPage) -> WolfMapEvent {
    WolfMapEvent {
        id,
        name: WolfString::new(format!("event {id}")),
        x,
        y,
        pages: vec![page],
    }
}

/// An event whose only page runs `commands` once on its own at the start of the map.
pub fn autorun_event(id: u32, at: (i32, i32), commands: Vec<EventCommand>) -> WolfMapEvent {
    event(id, at, page(TRIGGER_AUTORUN, commands))
}

/// An event whose only page runs `commands` over and over beside the hero.
pub fn parallel_event(id: u32, at: (i32, i32), commands: Vec<EventCommand>) -> WolfMapEvent {
    event(id, at, page(TRIGGER_PARALLEL, commands))
}

/// A synthetic game on map [`START_MAP`] whose `Data` folder is `files`, saved as a native game:
/// the engine's own writer puts its saves in the returned folder in the layout of [`NATIVE_MAGIC`].
pub fn native_host(files: MemoryFiles) -> (EngineHost, Rc<MemorySaves>) {
    native_host_as(files, NATIVE_MAGIC)
}

/// [`native_host`] saved as the build whose save magic is `magic` (`wolf_core::save::NATIVE_MAGICS`).
pub fn native_host_as(files: MemoryFiles, magic: u16) -> (EngineHost, Rc<MemorySaves>) {
    native_host_with(files, magic, |_| {})
}

/// [`native_host_as`] with `customize` run on the loaded game before the host is built from it:
/// the place to give it common events or a database.
pub fn native_host_with(
    files: MemoryFiles,
    magic: u16,
    customize: impl FnOnce(&mut LoadedGame),
) -> (EngineHost, Rc<MemorySaves>) {
    let mut game = AssetLoader::load_from(None);
    customize(&mut game);
    game.files = Some(Arc::new(files));
    game.map_id = Some(START_MAP);
    game.system_info.native_save_magic = Some(magic);
    // The v2 line saves 15 auto-tile chips, the later builds 31.
    if StateLayout::from_magic(magic) == Some(StateLayout::Version200) {
        game.tileset.auto_tile_files.truncate(AUTOTILE_COUNT_V209);
        game.autotile_textures.truncate(AUTOTILE_COUNT_V209);
    }
    // A cell with no tile is the blank autotile: a native save cannot hold the engine's -1.
    for tile in &mut game.map.tiles {
        if *tile == NO_TILE {
            *tile = BLANK_AUTOTILE_ID;
        }
    }
    let mut host = EngineHost::new(game);
    host.events.map_id = START_MAP;
    let saves = Rc::new(MemorySaves::new());
    host.set_save_files(saves.clone());
    (host, saves)
}

/// Gives the host's map the events `events` and starts them.
pub fn place_events(host: &mut EngineHost, events: Vec<WolfMapEvent>) {
    host.map.events = events;
    host.events.reset_actors(&host.map.events);
}

/// Steps the host `ticks` times.
pub fn run(host: &mut EngineHost, ticks: u32) {
    for _ in 0..ticks {
        host.step();
    }
}

/// Steps until a screen transition no longer holds the event interpreters, as a load leaves one.
pub fn settle(host: &mut EngineHost) {
    let mut ticks = 0;
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        assert!(ticks < SETTLE_LIMIT, "the screen transition never ended");
        host.step();
        ticks += 1;
    }
}

/// Runs `commands` as an event of the current map would, right now, to the first wait. What the
/// commands ask of the host (a transfer, a load's map) waits for a step: see [`start`].
pub fn fire(host: &mut EngineHost, commands: &[EventCommand]) {
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.interpreter.start(scope, commands);
    host.events
        .interpreter
        .resume(&ControlInput::NONE, &mut host.events.world);
}

/// The game's own save command (`220 [0, slot]`).
pub fn save_to(host: &mut EngineHost, slot: i32) {
    fire(host, &[command(OPCODE_SAVE_LOAD, &[0, slot])]);
}

/// Asserts the last save the host wrote is a Game.exe save, not the engine's own snapshot.
pub fn assert_native_write(host: &EngineHost) {
    let (written, _) = host
        .events
        .world
        .saves
        .last_write()
        .expect("the game saved");
    assert!(
        matches!(written, SaveWrite::Native | SaveWrite::NativeRebuilt),
        "the save is not native: {written:?}"
    );
}

/// Starts `commands` as an event of the current map would; the next tick runs them, and the host
/// carries out what they ask of it (a load's transfer to the saved map).
pub fn start(host: &mut EngineHost, commands: &[EventCommand]) {
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.events.interpreter.start(scope, commands);
}

/// The game's own load command (`220 [1, slot]`), then the ticks the load takes to put the saved
/// map back, its transition included.
pub fn load_from(host: &mut EngineHost, slot: i32) {
    start(host, &[command(OPCODE_SAVE_LOAD, &[1, slot])]);
    host.step();
    settle(host);
}

/// Holds the action key for three ticks, as a tap: down, down, up.
pub fn tap_action(host: &mut EngineHost) {
    for held in [true, true, false] {
        host.input = InputSnapshot {
            action: held,
            ..InputSnapshot::NONE
        };
        host.step();
    }
    host.input = InputSnapshot::NONE;
}
