//! Synthetic (Tier 1) savestate tests of the host: a restored game runs on bit for bit as the
//! uninterrupted one, a state of another map loads that map, a state of another game is refused.

use pretty_assertions::assert_eq;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
use wolf_core::savestate::FORMAT_VERSION;
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::{EventCommand, WolfString};

use super::*;
use crate::files::MemoryFiles;

pub(crate) fn command(command_type: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// `V[dest] += a random value 0..=n` (`2_000_000 + n` is `V[n]`, `8_000_000 + n` a roll).
fn roll_into(dest: i32, n: i32) -> EventCommand {
    command(121, &[2_000_000 + dest, 8_000_000 + n, 0, 0x100])
}

fn parallel_page(commands: Vec<EventCommand>) -> WolfEventPage {
    WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type: wolf_core::event::TRIGGER_PARALLEL,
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

/// A synthetic game with a parallel map event and a parallel common event that roll the
/// random generator and wait, and a picture on a long move.
pub(crate) fn busy_game() -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    host.map.events = vec![WolfMapEvent {
        id: 7,
        name: WolfString::new("roller"),
        x: 1,
        y: 1,
        pages: vec![parallel_page(vec![roll_into(1, 100), command(180, &[3])])],
    }];
    host.events.map_id = 7;
    host.events.reset_actors(&host.map.events);
    let common = wolf_parsers::CommonEvent {
        id: 1,
        // Parallel (2), while V[9] == 0 (2).
        condition_flags: 0x22,
        condition_variable: 2_000_009,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("Ticker"),
        commands: vec![roll_into(2, 50), command(180, &[5])],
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
    };
    host.events.world.common_events = wolf_core::CommonEvents::new(&[common]);
    let pictures = &mut host.events.world.pictures;
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/none.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Move(PictureChange {
            x: Some(200),
            y: Some(120),
            duration: 300,
            ..PictureChange::default()
        }),
    });
    host
}

/// The input of tick `t`: the hero walks right, then down, by turns.
fn input_at(host: &mut EngineHost, t: u32) {
    host.input.right = (t / 24).is_multiple_of(2);
    host.input.down = !(t / 24).is_multiple_of(2);
}

pub(crate) fn run(host: &mut EngineHost, ticks: std::ops::Range<u32>) {
    for t in ticks {
        input_at(host, t);
        host.step();
    }
}

/// What two runs are compared on: the state without the wall clock (system variables 77 to
/// 82 read the date), and the frame drawn.
pub(crate) fn fingerprint(host: &mut EngineHost) -> (Vec<u8>, Vec<Color>) {
    for n in SYSTEM_DATE_TIME {
        host.events.world.variables.system.insert(n, 0);
    }
    host.render();
    (host.capture_state_raw(), host.framebuffer.pixels.clone())
}

#[test]
fn a_restored_game_runs_on_bit_for_bit_as_the_uninterrupted_one() {
    const K: u32 = 37;
    const N: u32 = 150;
    let mut host = busy_game();
    run(&mut host, 0..K);
    let state = host.capture_state_bytes();
    let tick_at_k = host.tick_count;
    let at_k = (host.player.tile_x, host.player.tile_y);
    run(&mut host, K..N);
    let uninterrupted = fingerprint(&mut host);
    let rng = host.events.world.random().state();
    let picture = host.events.world.pictures.get(1).cloned();
    // The run did what the test means to cover.
    assert_ne!(
        (host.player.tile_x, host.player.tile_y),
        at_k,
        "the hero walked"
    );
    assert!(
        host.events.world.variables.globals.get(&1).is_some(),
        "V[1] was rolled"
    );
    assert!(
        host.events.world.variables.globals.get(&2).is_some(),
        "V[2] was rolled"
    );

    let report = host.restore_state_bytes(&state).unwrap();
    assert!(!report.map_reloaded);
    assert_eq!(report.meta.tick_count, tick_at_k);
    assert_eq!(host.tick_count, tick_at_k);
    assert_eq!((host.player.tile_x, host.player.tile_y), at_k);
    run(&mut host, K..N);
    assert_eq!(host.events.world.random().state(), rng);
    assert_eq!(host.events.world.pictures.get(1).cloned(), picture);
    let restored = fingerprint(&mut host);
    assert_eq!(restored.0, uninterrupted.0, "the states differ");
    assert!(restored.1 == uninterrupted.1, "the frames differ");
}

#[test]
fn the_state_peeks_and_an_uncompressed_state_restores() {
    let mut host = busy_game();
    run(&mut host, 0..10);
    let meta = EngineHost::peek_state_meta(&host.capture_state_bytes()).unwrap();
    assert_eq!(meta.tick_count, host.tick_count);
    assert_eq!(meta.map_id, 7);
    let raw = host.capture_state_raw();
    run(&mut host, 10..20);
    host.restore_state_bytes(&raw).unwrap();
    assert_eq!(host.tick_count, meta.tick_count);
}

#[test]
fn a_broken_state_changes_nothing() {
    let mut host = busy_game();
    run(&mut host, 0..10);
    let state = host.capture_state_bytes();
    run(&mut host, 10..20);
    let before = host.capture_state_raw();
    let mut cut = state.clone();
    cut.truncate(state.len() / 2);
    assert!(host.restore_state_bytes(&cut).is_err());
    assert!(host.restore_state_bytes(b"garbage").is_err());
    assert_eq!(host.capture_state_raw(), before);
}

/// A host whose game folder holds the blank map as maps 7 and 8.
fn host_with_two_maps() -> EngineHost {
    let mut files = MemoryFiles::new();
    let blank = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data/MapData/Courtyard.mps"),
    )
    .unwrap();
    files.insert("MapData/Map007.mps", blank.clone());
    files.insert("MapData/Map008.mps", blank);
    let mut game = AssetLoader::load_from(None);
    game.files = Some(Arc::new(files));
    EngineHost::new(game)
}

#[test]
fn a_state_of_another_map_loads_that_map() {
    let mut host = host_with_two_maps();
    assert_eq!(host.transfer(7, 3, 4), Ok(()));
    host.events.world.variables.globals.insert(5, 55);
    host.step();
    let state = host.capture_state_bytes();
    let at = (host.player.tile_x, host.player.tile_y);
    assert_eq!(host.transfer(8, 1, 1), Ok(()));
    host.events.world.variables.globals.insert(5, 99);
    host.step();
    assert_eq!(host.events.map_id, 8);

    let report = host.restore_state_bytes(&state).unwrap();
    assert!(report.map_reloaded);
    assert_eq!(host.events.map_id, 7);
    assert_eq!((host.player.tile_x, host.player.tile_y), at);
    assert_eq!(host.events.world.variables.globals.get(&5), Some(&55));
    // The restored game goes on.
    host.step();
    assert_eq!(host.events.map_id, 7);
}

#[test]
fn a_state_of_another_game_is_refused_unless_unchecked() {
    let mut host = busy_game();
    host.start.title = "First Game".to_owned();
    run(&mut host, 0..5);
    let state = host.capture_state_bytes();
    let tick_at_capture = host.tick_count;
    host.start.title = "Second Game".to_owned();
    run(&mut host, 5..10);
    let tick_now = host.tick_count;
    assert_eq!(
        host.restore_state_bytes(&state),
        Err(StateRestoreError::GameMismatch {
            expected: "Second Game".to_owned(),
            found: "First Game".to_owned(),
        })
    );
    assert_eq!(host.tick_count, tick_now, "a refused state changes nothing");
    let report = host.restore_state_bytes_unchecked(&state).unwrap();
    assert_eq!(report.meta.game_title, "First Game");
    assert_eq!(host.tick_count, tick_at_capture);
}

/// A state of [`busy_game`] after 30 ticks, as format version [`FIXTURE_VERSION`] wrote it.
/// When the layout changes this stops restoring: raise `wolf_core::savestate::FORMAT_VERSION`
/// (moments saved before then say so in their row) and write the file again by running this
/// test with `EASYWOLF_WRITE_FIXTURE=1`.
#[test]
fn the_layout_changes_only_with_the_format_version() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/state-v{FORMAT_VERSION}.ewstate"));
    let mut host = busy_game();
    run(&mut host, 0..30);
    // The date is the wall clock's.
    fingerprint(&mut host);
    if std::env::var_os("EASYWOLF_WRITE_FIXTURE").is_some() {
        std::fs::write(&path, host.capture_state_raw()).unwrap();
    }
    let fixture = std::fs::read(&path).unwrap();
    let mut restored = busy_game();
    restored.restore_state_bytes(&fixture).unwrap();
    assert_eq!(restored.capture_state_raw(), fixture);
}
