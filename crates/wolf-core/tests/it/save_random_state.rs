//! The random generator's state in a save: a save holds it, a load puts it back, and nothing
//! else about the save or the generator changes.

use crate::common::*;
use crate::native_writer::fresh_game;
use pretty_assertions::assert_eq;
use wolf_core::MemorySaves;
use wolf_core::random::{SeededRandom, TapeRandom};
use wolf_core::save::{DEFAULT_SAVE_PATH, NativeSave, SaveData, SaveWrite, Saves};

const SLOT: &str = "Save/SaveData01.sav";

/// A v2.0x build and a v3 one.
const BUILDS: [(u16, WolfEncoding); 2] =
    [(0x7D, WolfEncoding::ShiftJis), (0x9B, WolfEncoding::Utf8)];

/// What a save of a game that never stored the state holds in its place.
const UNSET_NATIVE_STATE: u32 = 0x2eea_2b64;

fn saves_of(memory: &MemorySaves, magic: u16, encoding: WolfEncoding) -> Saves {
    Saves::new(Rc::new(memory.clone()))
        .with_encoding(encoding)
        .with_native_magic(Some(magic))
}

fn game(magic: u16, random_state: Option<u32>) -> SaveData {
    let mut data = fresh_game();
    if magic == 0x7D {
        data.tileset.as_mut().unwrap().autotile_chips = vec![String::new(); 15];
    }
    data.variables.globals.insert(5, 77);
    data.random_state = random_state;
    data
}

fn native(memory: &MemorySaves, encoding: WolfEncoding) -> NativeSave {
    NativeSave::parse(&memory.file(SLOT).expect("the slot was written"))
        .expect("a native save")
        .with_encoding(encoding)
}

/// `world` after command 220 loaded slot 1 of `saves`.
fn loaded(mut world: EventWorld, saves: Saves) -> EventWorld {
    world.saves = saves;
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(220, &[1, 1])]);
    assert!(matches!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::GameLoaded { .. })
    ));
    world
}

fn running_at(seed: u32) -> EventWorld {
    let world = EventWorld::default();
    world.random().set_seed(seed);
    world
}

fn rolls(world: &EventWorld) -> [u32; 4] {
    std::array::from_fn(|_| world.random().next_u32())
}

fn rolls_from(state: u32) -> [u32; 4] {
    let mut random = SeededRandom::at_state(state);
    std::array::from_fn(|_| random.next_u32())
}

#[test]
fn a_new_native_save_holds_the_state_and_a_load_gives_its_rolls() {
    for (magic, encoding) in BUILDS {
        let memory = MemorySaves::new();
        let saves = saves_of(&memory, magic, encoding);
        assert_eq!(
            saves.write_save(1, DEFAULT_SAVE_PATH, &game(magic, Some(123_456))),
            SaveWrite::NativeRebuilt,
            "{magic:#x}"
        );
        let stream = native(&memory, encoding).native_stream().unwrap();
        assert_eq!(stream.variables.random_state, 123_456, "{magic:#x}");
        // Two loads of one save roll the same, whatever ran before.
        for running in [1, 999] {
            let world = loaded(running_at(running), saves_of(&memory, magic, encoding));
            assert_eq!(rolls(&world), rolls_from(123_456), "{magic:#x}");
        }
    }
}

#[test]
fn a_snapshot_save_holds_the_state_and_a_load_gives_its_rolls() {
    let memory = MemorySaves::new();
    let data = SaveData {
        random_state: Some(123_456),
        ..SaveData::default()
    };
    memory.write(SLOT, &data.to_bytes());
    for running in [1, 999] {
        let world = loaded(running_at(running), Saves::new(Rc::new(memory.clone())));
        assert_eq!(rolls(&world), rolls_from(123_456));
    }
}

#[test]
fn a_save_then_a_load_repeats_the_next_roll() {
    let memory = MemorySaves::new();
    let mut world = running_at(31);
    world.saves = Saves::new(Rc::new(memory.clone()));
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.map_info.map_id = 1;
    let world = run_to_end(&[command(220, &[0, 1])], world);
    let after_save = rolls(&world);
    let world = loaded(world, Saves::new(Rc::new(memory)));
    assert_eq!(rolls(&world), after_save);
}

#[test]
fn a_save_with_no_state_or_zero_leaves_the_running_generator() {
    for random_state in [None, Some(0)] {
        let memory = MemorySaves::new();
        let data = SaveData {
            random_state,
            ..SaveData::default()
        };
        memory.write(SLOT, &data.to_bytes());
        let running = running_at(31);
        let held = running.random().share();
        let world = loaded(running, Saves::new(Rc::new(memory)));
        assert!(world.random().is_shared_with(&held), "{random_state:?}");
        assert_eq!(rolls(&world), rolls_from(31), "{random_state:?}");
    }
    for (magic, encoding) in BUILDS {
        let memory = MemorySaves::new();
        let saves = saves_of(&memory, magic, encoding);
        saves.write_save(1, DEFAULT_SAVE_PATH, &game(magic, Some(0)));
        let world = loaded(running_at(31), saves_of(&memory, magic, encoding));
        assert_eq!(rolls(&world), rolls_from(31), "{magic:#x}");
    }
}

/// A save written before the state was stored loads, and its stored value is used as the state.
#[test]
fn a_native_save_without_a_written_state_still_loads() {
    for (magic, encoding) in BUILDS {
        let memory = MemorySaves::new();
        let saves = saves_of(&memory, magic, encoding);
        saves.write_save(1, DEFAULT_SAVE_PATH, &game(magic, None));
        let data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
        assert_eq!(data.variables.globals.get(&5), Some(&77), "{magic:#x}");
        assert_eq!(data.position, (3, 4), "{magic:#x}");
        assert_eq!(data.random_state, Some(UNSET_NATIVE_STATE), "{magic:#x}");
    }
}

#[test]
fn an_overwrite_changes_only_the_state_bytes_for_the_state() {
    for (magic, encoding) in BUILDS {
        // The same overwrite of the same base, with and without the state.
        let write = |random_state| {
            let memory = MemorySaves::new();
            saves_of(&memory, magic, encoding).write_save(
                1,
                DEFAULT_SAVE_PATH,
                &game(magic, Some(42)),
            );
            let saves = saves_of(&memory, magic, encoding);
            let mut data = saves.load(1, DEFAULT_SAVE_PATH).expect("the slot loads");
            data.variables.globals.insert(5, 78);
            data.random_state = random_state;
            assert_eq!(
                saves.write_save(1, DEFAULT_SAVE_PATH, &data),
                SaveWrite::Native,
                "{magic:#x}"
            );
            native(&memory, encoding)
        };
        let (without, with) = (write(None), write(Some(0x7654_3210)));
        assert_eq!(without.header, with.header, "{magic:#x}");
        assert_eq!(without.state().len(), with.state().len(), "{magic:#x}");
        let changed: Vec<usize> = without
            .state()
            .iter()
            .zip(with.state())
            .enumerate()
            .filter_map(|(at, (a, b))| (a != b).then_some(at))
            .collect();
        assert_eq!(changed.len(), 4, "{magic:#x}");
        assert_eq!(changed[3] - changed[0], 3, "{magic:#x}");
        assert_eq!(
            with.state()[changed[0]..=changed[3]],
            0x7654_3210_u32.to_le_bytes(),
            "{magic:#x}"
        );
        assert_eq!(
            without.state()[changed[0]..=changed[3]],
            42_u32.to_le_bytes(),
            "{magic:#x}: without a state the base's stays"
        );
    }
}

#[test]
fn reading_a_variable_of_a_save_leaves_the_generator_alone() {
    for (magic, encoding) in BUILDS {
        let memory = MemorySaves::new();
        saves_of(&memory, magic, encoding).write_save(
            1,
            DEFAULT_SAVE_PATH,
            &game(magic, Some(123_456)),
        );
        let mut world = running_at(31);
        world.saves = saves_of(&memory, magic, encoding);
        let world = run_to_end(&[command(221, &[2_000_010, 1, 2_000_005, 0])], world);
        assert_eq!(v(&world, 10), 77, "{magic:#x}");
        assert_eq!(rolls(&world), rolls_from(31), "{magic:#x}");
    }
}

#[test]
fn a_load_of_a_save_with_a_state_keeps_the_rng_tape_and_its_place() {
    let memory = MemorySaves::new();
    let data = SaveData {
        random_state: Some(123_456),
        ..SaveData::default()
    };
    memory.write(SLOT, &data.to_bytes());
    let world = EventWorld::default();
    world.set_random_tape(TapeRandom::new(vec![11, 22], 99));
    assert_eq!(world.random().next_u32(), 11);
    let world = loaded(world, Saves::new(Rc::new(memory)));
    assert_eq!(world.random().tape_stats(), Some((1, 2, 0)));
    assert_eq!(world.random().next_u32(), 22);
}
