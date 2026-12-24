//! Save and load opcodes of the event interpreter: what a load purges, restores and keeps.

use crate::common::*;
use pretty_assertions::assert_eq;
use std::rc::Rc;
use wolf_core::MemorySaves;
use wolf_core::save::{SaveData, Saves};

#[test]
fn load_file_of_a_special_command_runs_it() {
    // A game's `122 [S0, 0x500, 0, 1]` names `<<MAKE_EVENT..>>`, which
    // answers the new event's ID; a command the engine does not know
    // answers nothing, and neither is skipped.
    let load = |dest: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0x500, 0, 1])
    };
    let (mut interpreter, mut world) = run(&[
        load(3_000_000, "<<MAKE_EVENT/X=3/Y=4>>"),
        load(3_000_001, "<<NOT_A_COMMAND>>x"),
    ]);
    world.variables.set_string(1, "stale");
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(0), "999");
    assert_eq!(world.variables.string(1), "");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn files_load_into_and_save_from_string_variables() {
    let named = |op: i32, dest: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[dest, op, 0])
    };
    let files = Rc::new(MemoryFiles::default());
    let (mut interpreter, mut world) = run(&[
        named(0x600, 3_000_000, "Save/note.txt"),
        named(0x600, 3_000_000, "../escape.txt"),
        named(0x500, 3_000_001, "Save/note.txt"),
        named(0x500, 3_000_002, "Save/missing.txt"),
    ]);
    world.strings = StringServices::new(files.clone());
    world.variables.set_string(3_000_000, "line \\v[3]");
    world.variables.set_string(3_000_002, "kept");
    world.variables.set_int(SCOPE, 2_000_003, 7);
    interpreter.resume(&NONE, &mut world);
    let stored = files.0.borrow();
    assert_eq!(
        stored.get("Save/note.txt").map(Vec::as_slice),
        Some(&b"line \\v[3]"[..])
    );
    assert!(!stored.contains_key("../escape.txt"), "refused");
    // Loading expands the value codes; a missing file answers `<NoFile>`.
    assert_eq!(world.variables.string(1), "line 7");
    assert_eq!(world.variables.string(2), "<NoFile>");
    assert_eq!(
        world.variables.string(0),
        "line \\v[3]",
        "saving stores nothing"
    );
}

#[test]
fn load_file_reads_windows_line_breaks_as_line_feeds() {
    // A page written in Notepad ends its lines `\r\n`; the fake-desktop
    // fixture cuts it line by line and tests for the empty line with `== ""`,
    // which a lone `\r` would fail. The loaded text then goes through the
    // string expander, which drops every remaining `\r` (a lone one too).
    let load = EventCommand {
        str_args: vec![WolfString::new("Data/page.txt")],
        ..command(122, &[3_000_001, 0x500, 0, 1])
    };
    let files = Rc::new(MemoryFiles::default());
    files
        .0
        .borrow_mut()
        .insert("Data/page.txt".to_owned(), b"a\r\n\r\nb\rc\n".to_vec());
    let (mut interpreter, mut world) = run(&[load]);
    world.strings = StringServices::new(files);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(1), "a\n\nbc\n");
}

/// Command 122 Load File (`0x500`) of `file` into `S[0]`, which held
/// "original", with the adjusted version (system variable 114) `version`.
fn load_file_into_original(file: &str, version: i32) -> String {
    let load = EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[3_000_000, 0x500, 0])
    };
    let (mut interpreter, mut world) = run(&[load]);
    world.strings = StringServices::new(Rc::new(MemoryFolders::default()));
    world.variables.set_string(3_000_000, "original");
    world.variables.set_int(SCOPE, 9_000_114, version);
    interpreter.resume(&NONE, &mut world);
    assert!(interpreter.take_unsupported().is_empty());
    world.variables.string(0).to_owned()
}

#[test]
fn load_file_empty_path_writes_no_file_at_every_version() {
    // Game.exe 3.735's handler tests the name before opening it and has
    // no version compare besides 340: the Game.dat version does not
    // matter (3730 would not be a version of this scale anyway: 3.730
    // is 373).
    for version in [330, 372, 373, 3729, 3730] {
        assert_eq!(
            load_file_into_original("", version),
            "<NoFile>",
            "{version}"
        );
    }
}

#[test]
fn load_file_missing_named_path_writes_no_file_across_versions() {
    for version in [330, 373, 3729, 3730] {
        assert_eq!(
            load_file_into_original("nonexistent_file.txt", version),
            "<NoFile>",
            "{version}"
        );
    }
}

#[test]
fn decrypting_loads_replace_the_destination_or_answer_no_file() {
    // Game.exe: the destination is not read first; a file
    // that cannot be opened answers `<NoFile>`.
    let named = |dest: i32, file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(122, &[dest, 0xe00, 0])
    };
    let mut host = MemoryFolders::default();
    host.files
        .insert("Save/note.txt".to_owned(), b"hello".to_vec());
    let (mut interpreter, mut world) =
        run(&[named(3_000_000, "Save/note.txt"), named(3_000_001, "gone")]);
    world.strings = StringServices::new(Rc::new(host));
    world.variables.set_string(3_000_000, "old");
    world.variables.set_string(3_000_001, "old");
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.variables.string(0), "hello");
    assert_eq!(world.variables.string(1), "<NoFile>");
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn save_file_reads_cost_ten_extra_steps_like_writes() {
    let (empty, _) = frame_cost_of(&[]);
    let read = command(221, &[2_000_001, 3, 2_000_000, 0]);
    let write = command(222, &[2_000_001, 3, 2_000_000, 0]);
    assert_eq!(frame_cost_of(&[read]).0, empty + 1 + 10);
    assert_eq!(frame_cost_of(&[write]).0, empty + 1 + 10, "as a write");
}

#[test]
fn party_operations_5_to_8_make_transparent_opaque_save_and_load() {
    // The v2 game: headers `0x54`,
    // `0x64`, `0x74` and `0x84`.
    let mut world = EventWorld::default();
    world.party.insert(1, "CharaChip/Hero.png");
    world.party.insert(2, "CharaChip/Friend.png");
    let commands = [
        command(270, &[0x54]),
        command(270, &[0x74]),
        command(270, &[0x14]),
        command(270, &[0x64]),
        command(270, &[0x84]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported(), []);
    let changes: Vec<_> = world
        .character_changes
        .iter()
        .map(|request| (request.target, request.change.clone()))
        .collect();
    assert_eq!(
        changes,
        [
            (RouteTarget::Hero, CharacterChange::Opacity(0)),
            (RouteTarget::Hero, CharacterChange::Opacity(255)),
        ]
    );
    // Erased in between, restored by the load.
    assert_eq!(world.party.leader(), "CharaChip/Hero.png");
    assert_eq!(world.party.sprite(1), "CharaChip/Friend.png");
}

/// Sample Game CE 48 lines 18-20, with `C[5]` / `C[20]` as `S[5]` /
/// `V[20]`: the last-used save slot from `System.sav`'s `V[0]` into
/// system variable 25.
fn last_used_slot() -> [EventCommand; 3] {
    let name = EventCommand {
        str_args: vec![WolfString::new("Save/System.sav")],
        ..command(122, &[3_000_005, 0])
    };
    [
        name,
        command(221, &[2_000_020, 3_000_005, 2_000_000, 0]),
        command(121, &[9_000_025, 2_000_020, 0, 0]),
    ]
}

#[test]
fn save_reads_of_missing_files_store_zero() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_020, 99);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &last_used_slot());
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed),
        "221 does not end the turn"
    );
    assert_eq!(v(&world, 20), 0);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 0);
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn a_loaded_save_purges_the_call_stack_and_the_reservations() {
    // Command 220 inside a called common event: the load drops the
    // whole stack, and the common event and map events reserved before
    // it are forgotten.
    let memory = wolf_core::save::MemorySaves::new();
    let saved = wolf_core::save::SaveData {
        map_id: 2,
        position: (3, 4),
        ..wolf_core::save::SaveData::default()
    };
    wolf_core::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
    let mut world = world_with(vec![wolf_core::test_support::test_common_event(
        1,
        "Loader",
        0,
        0,
        None,
        vec![command(220, &[1, 1]), add(1, 1)],
    )]);
    world.saves = wolf_core::save::Saves::new(std::rc::Rc::new(memory));
    world.reserved_common_event = Some(9);
    world.start_requests.push(3);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(210, &[500_001, 0]), add(2, 1)]);
    assert!(matches!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::GameLoaded { .. })
    ));
    assert!(!interpreter.is_running(), "no frame is left to resume");
    assert_eq!(world.reserved_common_event, None);
    assert_eq!(world.start_requests, Vec::<u32>::new());
    assert_eq!((v(&world, 1), v(&world, 2)), (0, 0));
}

/// `S[5] = name`, as CE 131 keeps the file name in `C[5]`.
fn save_name(name: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(name)],
        ..command(122, &[3_000_005, 0])
    }
}

#[test]
fn saves_written_read_back_and_loaded() {
    // CE 131 "Execute Save Menu": 220 [0, C5] saves, 222 [C12, C5, V0]
    // writes into it, 221 reads it back, 220 [1, C5] loads it.
    let memory = wolf_core::save::MemorySaves::new();
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone())),
        ..EventWorld::default()
    };
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    world.map_info.map_id = 2;
    world.map_info.hero.position = wolf_core::contact::HalfPoint::of_tile(3, 4);
    world.map_info.hero.direction = 6;
    world.party.insert(1, "CharaChip/hero.png");
    world.set_playing_bgm(Some(1), "BGM/Battle.ogg");
    world.variables.set_int(SCOPE, 2_000_001, 7);
    world.variables.set_int(SCOPE, 2_000_009, 42);
    world.variables.set_string(3_000_002, "inn");
    let commands = [
        save_name("Save/Slot.sav"),
        command(220, &[0, 3_000_005]),
        command(222, &[2_000_009, 3_000_005, 2_000_000, 0]),
        command(221, &[2_000_010, 3_000_005, 2_000_000, 0]),
        command(221, &[3_000_003, 3_000_005, 3_000_002, 0]),
        // Slot 3 has no save: 222 creates it, and 221 reads the value back.
        command(222, &[2_000_009, 3, 2_000_000, 0]),
        command(221, &[2_000_011, 3, 2_000_000, 0]),
        // Self variables are never written.
        command(222, &[2_000_009, 3_000_005, 1_100_000, 0]),
    ];
    let mut world = run_to_end(&commands, world);
    assert_eq!(v(&world, 10), 42, "222 wrote V[0], 221 read it");
    assert_eq!(world.variables.string(3), "inn");
    assert_eq!(v(&world, 11), 42, "the created slot 3 holds what 222 wrote");
    assert!(memory.file("Save/SaveData03.sav").is_some(), "created");
    let saved = SaveData::from_bytes(
        &memory.file("Save/Slot.sav").unwrap(),
        WolfEncoding::ShiftJis,
    )
    .unwrap();
    assert_eq!(
        (
            saved.map_id,
            saved.position,
            saved.direction,
            saved.bgm_number
        ),
        (2, (3, 4), 6, Some(1))
    );
    assert_eq!(saved.variables.self_vars.len(), 0);
    // Change the world, then load: the saved state comes back, the
    // event ends, the screen freezes and fades, the music returns.
    world.variables.set_int(SCOPE, 2_000_001, 0);
    world.party.erase_all();
    world.audio_requests.clear();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            save_name("Save/Slot.sav"),
            command(220, &[1, 3_000_005]),
            add(1, 100),
        ],
    );
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::GameLoaded {
            map_id: 2,
            x: 3,
            y: 4,
            direction: 6,
            events: Vec::new(),
            tiles: None,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route: None,
            hero_height: None,
            attachments: Default::default(),
            hero_half_tile: Some(wolf_core::HalfPoint { x: 6, y: 8 }),
            followers: Vec::new(),
            masked_characters: None,
            panorama: None,
        })
    );
    assert!(!interpreter.is_running());
    assert_eq!((v(&world, 1), v(&world, 0)), (7, 42));
    assert_eq!(world.party.leader(), "CharaChip/hero.png");
    assert!(world.screen_transition.is_running());
    assert_eq!(world.playing_bgm, Some(1));
    // The save held no background sound: the load stops the ones playing.
    assert_eq!(
        world.audio_requests,
        [
            AudioRequest::Bgm(BgmChange::Play {
                file: "BGM/Battle.ogg".into(),
                volume: 110,
                pitch: 90,
                fade: 20,
                start: 0,
                loop_start: 0,
                pan: 0,
            }),
            AudioRequest::Bgs {
                channel: -1,
                change: BgmChange::Stop { fade: 20 },
            },
        ]
    );
    // A missing save loads nothing; the event goes on in the same turn.
    let (mut interpreter, mut world) = run(&[command(220, &[1, 5]), add(1, 1)]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(v(&world, 1), 1);
}

#[test]
fn save_data_read_check_tells_a_save_from_none() {
    // CE 94 lines 259..263: `221 [C59, C8, 9000024]`, then "No
    // Data" when `C[59]` is 0.
    let memory = wolf_core::save::MemorySaves::new();
    let world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone())),
        ..EventWorld::default()
    };
    let world = run_to_end(
        &[
            command(220, &[0, 1]),
            command(221, &[2_000_020, 1, 9_000_024, 0]),
            command(221, &[2_000_021, 2, 9_000_024, 0]),
        ],
        world,
    );
    assert_eq!(v(&world, 20), 1, "slot 1 was saved");
    assert_eq!(v(&world, 21), 0, "slot 2 has no save");
    // Reading leaves the running game's own variable 24 alone.
    assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 0);
    assert!(memory.file("Save/SaveData01.sav").is_some());
    // A loaded game reads 1, even from a save that never stored it.
    let mut stale = SaveData::default();
    stale.variables.globals.insert(0, 5);
    wolf_core::save::SaveFiles::write(&memory, "Save/SaveData02.sav", &stale.to_bytes());
    let (mut interpreter, mut world) = run(&[command(220, &[1, 2])]);
    world.saves = Saves::new(Rc::new(memory));
    interpreter.resume(&NONE, &mut world);
    assert_eq!(v(&world, 0), 5, "loaded");
    assert_eq!(world.variables.get_int(SCOPE, 9_000_024), 1);
}

#[test]
fn parallel_events_cannot_load() {
    let memory = wolf_core::save::MemorySaves::new();
    wolf_core::save::SaveFiles::write(
        &memory,
        "Save/SaveData01.sav",
        &SaveData::default().to_bytes(),
    );
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory)),
        ..EventWorld::default()
    };
    let mut interpreter = EventInterpreter::parallel();
    interpreter.start(SCOPE, &[command(220, &[1, 1]), add(1, 1)]);
    // The handler still returns 1: the event goes on.
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(interpreter.take_unsupported().len(), 1, "an error window");
    // Replay (mode 2) is not modelled.
    let (mut interpreter, mut world) = run(&[command(220, &[2, 1])]);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(interpreter.take_unsupported().len(), 1);
}

#[test]
fn parallel_common_events_can_load() {
    // A poison swamp can be a parallel common event whose game over event ends in a
    // load: only a parallel map page's interpreter refuses one.
    let memory = wolf_core::save::MemorySaves::new();
    wolf_core::save::SaveFiles::write(
        &memory,
        "Save/SaveData01.sav",
        &SaveData::default().to_bytes(),
    );
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory)),
        ..EventWorld::default()
    };
    let mut interpreter = EventInterpreter::parallel_common();
    interpreter.start(SCOPE, &[command(220, &[1, 1]), add(1, 1)]);
    assert!(matches!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::GameLoaded { .. })
    ));
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn a_load_signals_the_panorama_the_save_itself_holds() {
    // The running game's variable 66 reads -1 (no panorama) when the load runs. A save that
    // records the variable hands its own value on; one that holds none hands on nothing, so the
    // running game's -1 is not mistaken for the save's.
    let load = |saved: SaveData| {
        let memory = wolf_core::save::MemorySaves::new();
        wolf_core::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
        let mut world = EventWorld {
            saves: Saves::new(Rc::new(memory)),
            ..EventWorld::default()
        };
        world
            .variables
            .system
            .insert(wolf_core::SYSTEM_PANORAMA_NUMBER, -1);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(220, &[1, 1])]);
        let Some(InterpreterSignal::GameLoaded { panorama, .. }) =
            interpreter.resume(&NONE, &mut world)
        else {
            panic!("the save did not load");
        };
        panorama
    };
    let mut recording = SaveData::default();
    recording
        .variables
        .system
        .insert(wolf_core::SYSTEM_PANORAMA_NUMBER, 3);
    assert_eq!(load(recording), Some(3));
    let mut clearing = SaveData::default();
    clearing
        .variables
        .system
        .insert(wolf_core::SYSTEM_PANORAMA_NUMBER, -1);
    assert_eq!(load(clearing), Some(-1));
    assert_eq!(load(SaveData::default()), None);
}

#[test]
fn pictures_of_a_save_that_cannot_hold_them_are_kept_beside_it() {
    // The engine's snapshot (and a `0x7D` Game.exe save) holds no pictures; a load replaces them
    // all, so a stage's black cover picture was gone after a Retry. They are kept in a file
    // next to the save, which a later write of a variable (command 222, as the auto-save
    // event does right after saving) carries on.
    let cover = RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 50_000,
        source: PictureSource::Window {
            file: "<SQUARE>".to_owned(),
            width: 400,
            height: 250,
        },
        pattern: 0,
        look: PictureLook {
            x: -10,
            y: -10,
            color: [0, 0, 0],
            ..PictureLook::default()
        },
        z_order: 0,
        show_order: 0,
        traits: wolf_core::PictureTraits {
            anchor: wolf_core::Anchor::Center,
            ..wolf_core::PictureTraits::default()
        },
    };
    let memory = Rc::new(wolf_core::save::MemorySaves::new());
    let saves = Saves::new(memory.clone());
    let data = SaveData {
        camera: Some((0, 0)),
        pictures: Some(vec![cover.clone()]),
        ..SaveData::default()
    };
    assert!(saves.save(0, "Save/autosave.sav", &data));
    let kept = |saves: &Saves| saves.load(0, "Save/autosave.sav").unwrap().pictures;
    assert_eq!(kept(&saves), Some(vec![cover.clone()]));
    assert!(saves.set_int(0, "Save/autosave.sav", 2_100_003, 1));
    assert_eq!(kept(&saves), Some(vec![cover.clone()]), "after a 222");
    // Another program's save over it does not take the pictures.
    wolf_core::save::SaveFiles::write(
        &*memory,
        "Save/autosave.sav",
        &SaveData::default().to_bytes(),
    );
    assert_eq!(kept(&saves), None);
}

// ---- a native load replaces the changeable database and the pictures ----

/// The state of a 3.x game's first frame, on a two by two map.
fn first_frame() -> SaveData {
    SaveData {
        map_id: 1,
        position: (15, 23),
        direction: 2,
        camera: Some((352, 960)),
        party: Party::from_sprites(["CharaChip/Hero.png", "", "", "", "", ""].map(str::to_owned)),
        tiles: Some(MapTiles {
            size: (2, 2, 3),
            ids: (0..12).collect(),
        }),
        tileset: Some(MapTileset {
            chip: "MapChip/Base.png".to_owned(),
            autotile_chips: vec!["MapChip/Auto.png".to_owned(); 31],
            passability: vec![0, 1, 2],
        }),
        ..SaveData::default()
    }
}

/// The native save the engine writes for `data` in a 3.x game: the first save of an empty folder.
fn engine_native_save(data: &SaveData) -> Vec<u8> {
    let memory = MemorySaves::new();
    let saves = Saves::new(Rc::new(memory.clone()))
        .with_encoding(WolfEncoding::Utf8)
        .with_native_magic(Some(0xA0));
    assert_eq!(
        saves.write_save(1, wolf_core::save::DEFAULT_SAVE_PATH, data),
        wolf_core::save::SaveWrite::NativeRebuilt
    );
    memory
        .file("Save/SaveData01.sav")
        .expect("the slot was written")
}

#[test]
fn loading_a_native_save_signals_its_hero_and_map() {
    let bytes = engine_native_save(&first_frame());
    let memory = wolf_core::save::MemorySaves::new();
    wolf_core::save::SaveFiles::write(&memory, "Save/Slot.sav", &bytes);
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory)).with_encoding(WolfEncoding::Utf8),
        ..EventWorld::default()
    };
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
    );
    let Some(InterpreterSignal::GameLoaded {
        map_id,
        x,
        y,
        direction,
        hero_opacity,
        ..
    }) = interpreter.resume(&NONE, &mut world)
    else {
        panic!("the native save did not load");
    };
    assert_eq!((map_id, x, y, direction), (1, 15, 23, 2));
    assert_eq!(
        hero_opacity,
        Some(u8::MAX),
        "a native save holds her opaque"
    );
}

/// The changeable database of the sample game of `role`: the one its first frame starts from.
fn sample_cdb(role: &str) -> Option<wolf_parsers::WolfDatabase> {
    let dir = crate::fixtures::path(&format!("{role}/Data/BasicData"))?;
    let read = |name: &str| std::fs::read(dir.join(name)).ok();
    let (project, dat) = (read("CDataBase.project")?, read("CDataBase.dat")?);
    wolf_parsers::WolfDatabase::from_bytes(&project, &dat).ok()
}

/// The records a save holds for `cdb`: every type with its index infos, name source and rows.
fn cdb_records(cdb: &wolf_parsers::WolfDatabase) -> Vec<wolf_parsers::DbTypeDat> {
    cdb.types
        .iter()
        .map(|ty| wolf_parsers::DbTypeDat {
            name_source: ty.name_source,
            fields_size: u32::try_from(ty.index_infos.len()).unwrap(),
            index_infos: ty.index_infos.clone(),
            rows: ty
                .data
                .iter()
                .map(|row| wolf_parsers::DbRawDataRow {
                    int_values: row.int_values.clone(),
                    string_values: row.string_values.clone(),
                })
                .collect(),
        })
        .collect()
}

/// The engine's native save of a game that holds `cdb` and shows `pictures`.
fn native_save_of(cdb: &wolf_parsers::WolfDatabase, pictures: Vec<RestoredPicture>) -> Vec<u8> {
    engine_native_save(&SaveData {
        cdb: Some(cdb_records(cdb)),
        pictures: Some(pictures),
        ..first_frame()
    })
}

/// `world`, with the native save `bytes` loaded by command 220.
fn load_native(mut world: EventWorld, bytes: &[u8]) -> EventWorld {
    let memory = wolf_core::save::MemorySaves::new();
    wolf_core::save::SaveFiles::write(&memory, "Save/Slot.sav", bytes);
    world.saves = Saves::new(Rc::new(memory)).with_encoding(WolfEncoding::Utf8);
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
    );
    let signal = interpreter.resume(&NONE, &mut world);
    assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
    world
}

fn cdb_cell(world: &EventWorld, type_index: i32, row: i32, field: i32) -> Option<DbCell> {
    world.databases.get(
        DbKind::Variable,
        &DbAddress {
            type_name: None,
            type_index,
            data_name: None,
            data_index: row,
            field_name: None,
            field_index: field,
        },
    )
}

/// A world holding `cdb` and the title screen's pictures.
fn world_before_load(cdb: wolf_parsers::WolfDatabase) -> EventWorld {
    let mut world = EventWorld {
        databases: Databases::new(None, Some(cdb), None),
        ..EventWorld::default()
    };
    for id in [19_999, 12_000] {
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/TitleGraphic.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    assert_eq!(world.pictures.len(), 2);
    world
}

#[test]
fn a_loaded_native_save_brings_its_cdb_and_clears_the_pictures() {
    let Some(cdb) = sample_cdb("sample_ja") else {
        return;
    };
    let bytes = native_save_of(&cdb, Vec::new());
    // The game moved on since the save: another party, level and name.
    let mut played = cdb.clone();
    played.types[6].data[0].int_values[1] = 3;
    played.types[0].data[12].int_values[0] = 9;
    played.types[0].data[12].string_values[0] = WolfString::new("Edy");
    let before = world_before_load(played);
    assert_eq!(cdb_cell(&before, 6, 0, 1), Some(DbCell::Int(3)));
    let world = load_native(before.clone(), &bytes);
    // Party slot 1 is actor 12, whose level is 5 and whose name the sample game gives.
    assert_eq!(cdb_cell(&world, 6, 0, 1), Some(DbCell::Int(12)));
    assert_eq!(cdb_cell(&world, 0, 12, 4), Some(DbCell::Int(5)));
    assert_eq!(
        cdb_cell(&world, 0, 12, 0),
        Some(DbCell::Str(
            cdb.types[0].data[12].string_values[0].as_str().to_owned()
        ))
    );
    // The save's row counts: 17 actors, 200 rows in the last type.
    let rows =
        |w: &EventWorld, t: usize| w.databases.variable.as_ref().unwrap().types[t].data.len();
    assert_eq!((rows(&world, 0), rows(&world, 19)), (17, 200));
    // Nothing else of the databases moved.
    assert_eq!(world.databases.user, before.databases.user);
    assert_eq!(
        world.databases.variable_rows,
        before.databases.variable_rows
    );
    // The title's pictures are gone; the save holds none.
    assert!(world.pictures.is_empty());
}

#[test]
fn a_loaded_save_whose_schema_differs_leaves_the_cdb_alone() {
    let Some(cdb) = sample_cdb("sample_ja") else {
        return;
    };
    let bytes = native_save_of(&cdb, Vec::new());
    // Another type count.
    let mut fewer = cdb.clone();
    fewer.types.pop();
    let world = load_native(world_before_load(fewer.clone()), &bytes);
    assert_eq!(world.databases.variable.as_deref(), Some(&fewer));
    // Another field count in one type.
    let mut narrower = cdb.clone();
    narrower.types[3].fields.pop();
    let world = load_native(world_before_load(narrower.clone()), &bytes);
    assert_eq!(world.databases.variable.as_deref(), Some(&narrower));
    // The pictures are the save's all the same.
    assert!(world.pictures.is_empty());
}

#[test]
fn a_loaded_save_adopts_its_own_row_counts() {
    let Some(cdb) = sample_cdb("sample_ja") else {
        return;
    };
    let bytes = native_save_of(&cdb, Vec::new());
    let mut engine = cdb.clone();
    // Fewer rows than the save in type 0, more in type 19; the rows that stay keep their names.
    engine.types[0].data.truncate(3);
    let extra = engine.types[19].data[0].clone();
    engine.types[19].data.extend(vec![extra; 5]);
    let name = engine.types[0].data[1].name.clone();
    let world = load_native(world_before_load(engine), &bytes);
    let types = &world.databases.variable.as_ref().unwrap().types;
    assert_eq!((types[0].data.len(), types[19].data.len()), (17, 200));
    assert_eq!(types[0].data[1].name, name);
    assert_eq!(cdb_cell(&world, 0, 16, 4), Some(DbCell::Int(1)));
}

#[test]
fn a_loaded_native_save_puts_its_picture_back() {
    let Some(cdb) = sample_cdb("sample_ja") else {
        return;
    };
    let black = RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 5000,
        source: PictureSource::File("Picture/COM_Black.png".to_owned()),
        pattern: 1,
        look: PictureLook::default(),
        z_order: 0,
        show_order: 0,
        traits: wolf_core::PictureTraits::default(),
    };
    let bytes = native_save_of(&cdb, vec![black]);
    let world = load_native(world_before_load(cdb.clone()), &bytes);
    let ids: Vec<_> = world.pictures.iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [5000]);
    let black = world.pictures.get(5000).unwrap();
    assert_eq!(
        black.source,
        PictureSource::File("Picture/COM_Black.png".to_owned())
    );
    assert_eq!(black.pattern, 1);
    assert_eq!(
        (black.look.x, black.look.y, black.look.opacity),
        (0, 0, 255)
    );
    assert_eq!((black.look.zoom_width, black.look.zoom_height), (100, 100));
    assert_eq!((black.look.angle, black.z_order), (0, 0));
    assert!(!black.is_moving());
    assert_eq!(
        world.databases.variable.as_ref().map(|db| db.types.len()),
        Some(cdb.types.len())
    );
}

#[test]
fn db_file_io_loads_csv_rows_into_the_type_and_reports_success() {
    // The shape of a Pro game's language file: a BOM and a
    // header line of field names, then quoted cells that hold line
    // breaks and doubled quotes.
    let csv =
        "\u{feff}Name,Price\r\n\"Axe\nthe \"\"big\"\" one\",10\r\nBow,20\r\nMap,notanumber\r\n";
    let files = Rc::new(MemoryFiles::default());
    files
        .0
        .borrow_mut()
        .insert("Data/Talk_2.csv".to_owned(), csv.as_bytes().to_vec());
    let mut world = csv_world(&files);
    world.variables.set_int(SCOPE, 2_000_003, 2);
    let load = file_io("Data/Talk_\\v[3].csv");
    assert_eq!(skipped_running(&mut world, &[load]), []);
    assert_eq!(v(&world, 6), 0);
    let items = &world.databases.variable.as_ref().expect("cdb").types[1];
    let cells: Vec<_> = items
        .data
        .iter()
        .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
        .collect();
    // The third row grew the type; its price did not parse and kept the
    // field's default (5).
    assert_eq!(
        cells,
        [
            ("Axe\nthe \"big\" one".into(), 10),
            ("Bow".into(), 20),
            ("Map".into(), 5)
        ]
    );
}

/// A background sound `command 140` started, as the interpreter's `playing_bgs` and a save hold it.
fn rain(volume: i32) -> wolf_core::SavedBgs {
    wolf_core::SavedBgs {
        file: "BGS/rain.ogg".to_owned(),
        volume,
        pitch: 100,
        pan: 0,
        number: None,
    }
}

#[test]
fn the_background_sounds_playing_are_saved_and_come_back_on_a_load() {
    let sound = |args: &[i32], file: &str| EventCommand {
        str_args: vec![WolfString::new(file)],
        ..command(140, args)
    };
    let memory = wolf_core::save::MemorySaves::new();
    let world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone())),
        ..EventWorld::default()
    };
    let commands = [
        // BGS files on channels 0 and 2, then channel 0 stops again.
        sound(&[0x0200_0010, 5, 0, 0, 60, 100, 0, 0, 0], "BGS/wind.ogg"),
        sound(&[0x0200_0010, 5, 0, 0, 80, 100, 0, 0, 2], "BGS/rain.ogg"),
        sound(&[0x00FF_FF10, 5, 0, 0, 0, 0, 0, 0, 0], ""),
        save_name("Save/Slot.sav"),
        command(220, &[0, 3_000_005]),
    ];
    let mut world = run_to_end(&commands, world);
    assert_eq!(world.playing_bgs.keys().copied().collect::<Vec<_>>(), [2]);
    let saved = SaveData::from_bytes(
        &memory.file("Save/Slot.sav").unwrap(),
        WolfEncoding::ShiftJis,
    )
    .unwrap();
    assert_eq!(saved.bgs.into_iter().collect::<Vec<_>>(), [(2, rain(80))]);

    // The sounds change, then the load puts the saved ones back: every channel stops, then
    // channel 2 plays again over the load's 20 frames.
    world.playing_bgs.insert(1, rain(10));
    world.audio_requests.clear();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[save_name("Save/Slot.sav"), command(220, &[1, 3_000_005])],
    );
    assert!(matches!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::GameLoaded { .. })
    ));
    assert_eq!(
        world.playing_bgs.into_iter().collect::<Vec<_>>(),
        [(2, rain(80))]
    );
    assert_eq!(
        world.audio_requests[1..],
        [
            AudioRequest::Bgs {
                channel: -1,
                change: BgmChange::Stop { fade: 20 },
            },
            AudioRequest::Bgs {
                channel: 2,
                change: BgmChange::Play {
                    file: "BGS/rain.ogg".into(),
                    volume: 80,
                    pitch: 100,
                    fade: 20,
                    start: 0,
                    loop_start: 0,
                    pan: 0,
                },
            },
        ]
    );
}

#[test]
fn a_map_load_stops_the_other_channels_and_sets_channel_0() {
    use wolf_core::audio::MAP_BGS_FADE;
    let databases = |maps: &[(i32, &str)]| wolf_core::Databases {
        system: Some(
            wolf_core::test_support::test_system_database_with_bgs(
                maps,
                &[("BGS/rain.ogg", 80, 100)],
            )
            .into(),
        ),
        ..wolf_core::Databases::default()
    };
    let play = |file: &str, volume| AudioRequest::Bgs {
        channel: 0,
        change: BgmChange::Play {
            file: file.into(),
            volume,
            pitch: 100,
            fade: MAP_BGS_FADE,
            start: 0,
            loop_start: 0,
            pan: 0,
        },
    };
    let stop = |channel| AudioRequest::Bgs {
        channel,
        change: BgmChange::Stop { fade: MAP_BGS_FADE },
    };
    // Maps: 0 "no change", 1 none, 2 list row 0, 3 the file field.
    let mut world = EventWorld {
        databases: databases(&[(-2, ""), (-1, ""), (0, ""), (-3, "SE/ka.ogg\r\n70")]),
        ..EventWorld::default()
    };
    world.playing_bgs.insert(0, rain(80));
    world.playing_bgs.insert(3, rain(20));
    assert_eq!(world.start_map_bgs(0), []);
    assert_eq!(world.playing_bgs.len(), 2, "no change keeps both");
    assert_eq!(
        world.start_map_bgs(9),
        [],
        "a map without settings keeps them"
    );
    // No sound: channel 3 stops, then channel 0.
    assert_eq!(world.start_map_bgs(1), [stop(3), stop(0)]);
    assert!(world.playing_bgs.is_empty());
    assert_eq!(world.start_map_bgs(1), [], "nothing is playing to stop");
    // A list row: plays on channel 0, and a second load of the same map leaves it alone.
    assert_eq!(world.start_map_bgs(2), [play("BGS/rain.ogg", 80)]);
    assert_eq!(world.playing_bgs.get(&0).map(|b| b.number), Some(Some(0)));
    assert_eq!(world.start_map_bgs(2), []);
    // The file field replaces it.
    assert_eq!(world.start_map_bgs(3), [play("SE/ka.ogg", 70)]);
    assert_eq!(
        world
            .playing_bgs
            .into_iter()
            .map(|(c, b)| (c, b.file))
            .collect::<Vec<_>>(),
        [(0, "SE/ka.ogg".to_owned())]
    );
}

// ---- system variable 36, the hero's shadow ----

#[test]
fn a_native_save_keeps_the_hero_shadow_through_both_of_its_readers() {
    let mut saved = first_frame();
    // Command 121 writes it as the hero's character variable 5.
    let (_, world) = run_with(&[command(121, &[9_180_005, 6, 0, 0])]);
    saved.variables = world.variables;
    let bytes = engine_native_save(&saved);

    let (variables, _) = wolf_core::save::NativeSave::parse(&bytes)
        .unwrap()
        .parse_variables()
        .unwrap();
    assert_eq!(variables.get_int(SCOPE, 9_000_036), 6);
    assert_eq!(variables.get_int(SCOPE, 9_180_005), 6);

    // Command 220: the running game shows another shadow before the load.
    let mut before = EventWorld::default();
    before.variables.set_int(SCOPE, 9_000_036, 2);
    let world = load_native(before, &bytes);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_036), 6);
    assert_eq!(world.variables.get_int(SCOPE, 9_180_005), 6);
}

/// `commands` run to their end in an empty world.
fn run_with(commands: &[EventCommand]) -> (EventInterpreter, EventWorld) {
    let (mut interpreter, mut world) = run(commands);
    interpreter.resume(&NONE, &mut world);
    (interpreter, world)
}

// ---- a native save carries the screen mask ----

/// `bytes` (an engine-written native save) as Game.exe would have written it with a screen mask
/// on: the history (a hiding fill, then an image shown at (190, -5)) in its record list, and the
/// mask flag on its first picture and on its hero.
fn with_screen_mask(bytes: &[u8]) -> Vec<u8> {
    use wolf_core::native_stream::{ListEntry, RawText};
    let save = NativeSave::parse(bytes)
        .expect("a native save")
        .with_encoding(WolfEncoding::Utf8);
    let mut stream = save
        .native_stream()
        .expect("the engine's stream reads back");
    let entry = |name: &str, words| ListEntry {
        name: RawText::from_text(name, WolfEncoding::Utf8),
        words,
    };
    stream.list = vec![
        entry("", [-9999, -1, 0xFF]),
        entry("Picture/Hole.png", [190, -5, 0]),
    ];
    stream.pictures[0].raw_52c_548.bytes[0] = 1;
    stream.hero_block.hero.raw_144_50.bytes[4] = 1;
    NativeSave::new(save.header.clone(), stream.write(), save.keys)
        .with_container(save.container)
        .to_bytes()
}

#[test]
fn a_loaded_native_save_puts_its_screen_mask_back() {
    use wolf_core::screen_mask::MaskOp;
    let shown = RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 5,
        source: PictureSource::File("Picture/Cover.png".to_owned()),
        pattern: 0,
        look: PictureLook::default(),
        z_order: 0,
        show_order: 0,
        traits: PictureTraits::default(),
    };
    let bytes = with_screen_mask(&engine_native_save(&SaveData {
        pictures: Some(vec![shown]),
        ..first_frame()
    }));
    // The game that loads has its own mask and has the map clipped.
    let mut world = EventWorld::default();
    world.mask.push(MaskOp::FillShow);
    world.mask.map_mask = true;

    let world = load_native(world, &bytes);

    assert!(world.mask.active);
    assert_eq!(
        world.mask.ops,
        vec![
            MaskOp::FillHide,
            MaskOp::Write {
                file: "Picture/Hole.png".to_owned(),
                x: 190,
                y: -5,
                center: false,
                hide: false,
            },
        ]
    );
    assert!(world.mask.map_mask, "no save holds the map's flag");
    assert_eq!(world.pictures.mask_flags()[0], vec![5]);
}

#[test]
fn a_loaded_native_save_without_a_mask_drops_the_running_one() {
    use wolf_core::screen_mask::MaskOp;
    let bytes = engine_native_save(&first_frame());
    let mut world = EventWorld::default();
    world.mask.push(MaskOp::FillHide);

    let world = load_native(world, &bytes);

    assert!(!world.mask.active);
    assert!(world.mask.ops.is_empty());
}

#[test]
fn a_native_save_writes_the_games_mask_over_its_bases() {
    use wolf_core::screen_mask::{MaskRecord, SavedMask};
    let bytes = with_screen_mask(&engine_native_save(&SaveData {
        pictures: Some(vec![RestoredPicture {
            auto_pattern: None,
            shift: Default::default(),
            id: 5,
            source: PictureSource::File("Picture/Cover.png".to_owned()),
            pattern: 0,
            look: PictureLook::default(),
            z_order: 0,
            show_order: 0,
            traits: PictureTraits::default(),
        }]),
        ..first_frame()
    }));
    let memory = MemorySaves::new();
    wolf_core::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &bytes);
    let saves = Saves::new(Rc::new(memory))
        .with_encoding(WolfEncoding::Utf8)
        .with_native_magic(Some(0xA0));
    let written_over_the_base = |mask: SavedMask| {
        let mut data = saves
            .load(1, wolf_core::save::DEFAULT_SAVE_PATH)
            .expect("the base loads");
        data.mask = Some(mask);
        saves.write_save(2, wolf_core::save::DEFAULT_SAVE_PATH, &data);
        saves
            .load(2, wolf_core::save::DEFAULT_SAVE_PATH)
            .expect("the new slot loads")
            .mask
            .expect("a native save holds a mask")
    };
    // The base masks its picture and its hero; the game has since changed all of it.
    let changed = SavedMask {
        records: vec![MaskRecord::Fill { hide: false }],
        pictures: [].into(),
        characters: [-3].into(),
    };
    assert_eq!(written_over_the_base(changed.clone()), changed);
    // And a game without a mask screen lists nothing.
    assert_eq!(
        written_over_the_base(SavedMask::default()),
        SavedMask::default()
    );
}

/// The raw id of a changeable database cell (`1100000000 + type * 1000000 + row * 100 + field`).
fn cdb_ref(ty: i32, row: i32, field: i32) -> i32 {
    1_100_000_000 + ty * 1_000_000 + row * 100 + field
}

/// Type 0 holds `[string, int, int]`, type 1 `[int, string]`, each with two rows.
fn cdb_types() -> Vec<wolf_parsers::DbTypeDat> {
    let ty = |index_infos: Vec<u32>, ints: usize, text: &str| wolf_parsers::DbTypeDat {
        name_source: 0,
        fields_size: u32::try_from(index_infos.len()).unwrap(),
        index_infos,
        rows: (0..2)
            .map(|_| wolf_parsers::DbRawDataRow {
                int_values: vec![0; ints],
                string_values: vec![WolfString::new(text)],
            })
            .collect(),
    };
    vec![
        ty(vec![2000, 1000, 1001], 2, "1.00"),
        ty(vec![1000, 2000], 1, "tail"),
    ]
}

/// The engine's native save of [`cdb_types`].
fn native_cdb_save() -> wolf_core::save::NativeSave {
    let bytes = engine_native_save(&SaveData {
        cdb: Some(cdb_types()),
        ..first_frame()
    });
    wolf_core::save::NativeSave::parse(&bytes)
        .unwrap()
        .with_encoding(WolfEncoding::Utf8)
}

/// `save` written out and read again.
fn reread(save: &wolf_core::save::NativeSave) -> wolf_core::save::NativeSave {
    wolf_core::save::NativeSave::parse(&save.to_bytes())
        .unwrap()
        .with_encoding(WolfEncoding::Utf8)
}

#[test]
fn a_cdb_int_cell_of_a_native_save_writes_and_reads_back() {
    let mut save = native_cdb_save();
    assert!(save.set_int(cdb_ref(0, 1, 2), 42));
    let save = reread(&save);
    assert_eq!(save.get_int(cdb_ref(0, 1, 2)), Some(42));
    assert_eq!(save.get_int(cdb_ref(0, 1, 1)), Some(0));
    assert_eq!(save.get_int(cdb_ref(0, 0, 2)), Some(0));
    assert_eq!(save.get_string(cdb_ref(0, 1, 0)).as_deref(), Some("1.00"));
}

#[test]
fn a_cdb_string_cell_of_a_native_save_writes_and_reads_back() {
    let mut save = native_cdb_save();
    assert!(save.set_string(cdb_ref(0, 0, 0), "a much longer version"));
    let save = reread(&save);
    assert_eq!(
        save.get_string(cdb_ref(0, 0, 0)).as_deref(),
        Some("a much longer version")
    );
    assert_eq!(save.get_string(cdb_ref(0, 1, 0)).as_deref(), Some("1.00"));
    assert_eq!(save.get_string(cdb_ref(1, 1, 1)).as_deref(), Some("tail"));
}

#[test]
fn a_cdb_write_of_the_wrong_kind_or_out_of_range_changes_nothing() {
    let mut save = native_cdb_save();
    let before = save.to_bytes();
    for var in [
        cdb_ref(2, 0, 0),
        cdb_ref(0, 2, 1),
        cdb_ref(0, 0, 3),
        cdb_ref(0, 0, 0),
    ] {
        assert!(!save.set_int(var, 1), "{var}");
    }
    for var in [cdb_ref(2, 0, 0), cdb_ref(0, 2, 0), cdb_ref(0, 0, 1)] {
        assert!(!save.set_string(var, "x"), "{var}");
    }
    assert_eq!(save.to_bytes(), before);
}

/// The live changeable database holding [`cdb_types`].
fn live_cdb() -> wolf_parsers::WolfDatabase {
    let field = |value_index| wolf_parsers::database::DbFieldSchema {
        name: WolfString::new(""),
        field_type: 0,
        unknown1: WolfString::new(""),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index,
    };
    let types = cdb_types()
        .into_iter()
        .map(|ty| wolf_parsers::database::DbType {
            name: WolfString::new(""),
            description: WolfString::new(""),
            fields: ty
                .index_infos
                .iter()
                .map(|&info| field(wolf_parsers::DbValueIndex::from_index_info(info)))
                .collect(),
            data: ty
                .rows
                .into_iter()
                .map(|row| wolf_parsers::database::DbDataEntry {
                    name: WolfString::new(""),
                    int_values: row.int_values,
                    string_values: row.string_values,
                })
                .collect(),
            name_source: ty.name_source,
            index_infos: ty.index_infos,
        })
        .collect();
    wolf_parsers::WolfDatabase {
        is_utf8: true,
        types,
    }
}

#[test]
fn command_222_on_a_missing_slot_saves_the_live_game_first() {
    // A title map keeps its settings in a save it never made with 220: 222
    // writes a database cell into a missing slot, and 221 reads it back.
    let data = first_frame();
    let memory = MemorySaves::new();
    let mut world = EventWorld {
        saves: Saves::new(Rc::new(memory.clone()))
            .with_encoding(WolfEncoding::Utf8)
            .with_native_magic(Some(0xA0)),
        databases: Databases::new(
            Some(wolf_core::test_support::test_system_database()),
            Some(live_cdb()),
            None,
        ),
        ..EventWorld::default()
    };
    world.map_info.map_id = 1;
    world.map_info.grid = std::sync::Arc::new(wolf_core::MapGrid {
        size: (2, 2),
        layers: 3,
        tiles: (0..12).collect(),
        tileset: data.tileset,
        ..wolf_core::MapGrid::default()
    });
    world.variables.set_int(SCOPE, 2_000_000, 7);
    world.variables.set_int(SCOPE, 2_000_001, 9);
    let world = run_to_end(
        &[
            command(222, &[2_000_000, 1000, cdb_ref(0, 0, 1), 0]),
            command(221, &[2_000_010, 1000, cdb_ref(0, 0, 1), 0]),
            command(221, &[3_000_001, 1000, cdb_ref(0, 0, 0), 0]),
            // A second write goes into the file as it stands.
            command(222, &[2_000_001, 1000, cdb_ref(0, 0, 2), 0]),
            command(221, &[2_000_011, 1000, cdb_ref(0, 0, 1), 0]),
            command(221, &[2_000_012, 1000, cdb_ref(0, 0, 2), 0]),
            // Self variables are refused before any file is made.
            command(222, &[2_000_000, 1001, 1_100_000, 0]),
        ],
        world,
    );
    assert_eq!(v(&world, 10), 7);
    assert_eq!(world.variables.string(1), "1.00");
    assert_eq!((v(&world, 11), v(&world, 12)), (7, 9));
    assert!(memory.file("Save/SaveData1001.sav").is_none());
    let bytes = memory.file("Save/SaveData1000.sav").unwrap();
    assert!(wolf_core::save::NativeSave::parse(&bytes).is_ok());
    let saved = SaveData::from_bytes(&bytes, WolfEncoding::Utf8).unwrap();
    assert_eq!(saved.map_id, 1);
    assert_eq!(
        world.variables.system.get(&24),
        None,
        "the running game keeps its own"
    );
}

/// The engine's own format keeps the hero's forced route; a save on no route has none.
#[test]
fn an_engine_save_keeps_the_heros_forced_route() {
    let route = wolf_core::SavedRoute {
        route: wolf_parsers::MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: 1,
            commands: vec![wolf_parsers::RouteCommand {
                id: 29,
                args: vec![-2],
            }],
        },
        index: 1,
    };
    let plain = SaveData::default();
    let mut routed = SaveData {
        hero_route: Some(Box::new(route)),
        ..SaveData::default()
    };
    for random_state in [None, Some(7)] {
        routed.random_state = random_state;
        let loaded = SaveData::from_bytes(&routed.to_bytes(), WolfEncoding::ShiftJis).unwrap();
        assert_eq!(loaded.hero_route, routed.hero_route);
        assert_eq!(loaded.random_state, random_state);
    }
    let loaded = SaveData::from_bytes(&plain.to_bytes(), WolfEncoding::ShiftJis).unwrap();
    assert_eq!(loaded.hero_route, None);
}

#[test]
fn a_load_reads_the_databases_afresh_before_the_save_goes_over_them() {
    use wolf_core::database::{DbAddress, DbCell, DbKind};
    let system = wolf_core::test_support::test_system_database();
    let boot = Databases::new(Some(system.clone()), None, Some(system));
    // The number of the first track of the list.
    let cell = DbAddress {
        type_name: None,
        type_index: 1,
        data_name: None,
        data_index: 0,
        field_name: None,
        field_index: 1,
    };
    let memory = MemorySaves::new();
    let data = SaveData::default();
    memory.write("Save/SaveData01.sav", &data.to_bytes());
    let mut world = EventWorld {
        databases: boot.clone(),
        databases_at_boot: Some(Rc::new(boot.clone())),
        saves: Saves::new(Rc::new(memory)),
        ..EventWorld::default()
    };
    assert!(world.databases.set(DbKind::User, &cell, DbCell::Int(5)));
    world.databases.dynamic.set("made up", 0, 0, DbCell::Int(1));
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[command(220, &[1, 1])]);
    interpreter.resume(&NONE, &mut world);
    assert_eq!(world.databases.user, boot.user);
    // Only a return to the title drops the types made as the game ran.
    assert_eq!(world.databases.dynamic.row_count("made up"), Some(1));
}
