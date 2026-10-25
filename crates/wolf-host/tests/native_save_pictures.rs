// crates/wolf-host/tests/native_save_pictures.rs
//! Pictures in the native writer for the Sample Game (layout `0x9E`) and the
//! v3 build (`0xA0`), against the
//! owner's saves in `.targets/owner_saves/{sample,v3}/saveA/`: `SaveData01`
//! shows no picture, `SaveData02` shows two made by command 150. Skipped
//! without `.targets/`.

use std::path::PathBuf;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::interpreter::{ControlInput, OPCODE_PICTURE, OPCODE_SAVE_LOAD};
use wolf_core::native_stream::{NativeStream, Picture};
use wolf_core::save::{NativeSave, SaveWrite};
use wolf_core::variables::EventScope;
use wolf_core::{InputSnapshot, MemorySaves, SaveFiles};
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_parsers::{EventCommand, WolfEncoding, WolfString};

/// The ticks the game boots for before the load command, as `write_seed` does.
const BOOT_TICKS: u32 = 5;
const LOAD_LIMIT: u32 = 1200;
const SAVE_MODE_SAVE: i32 = 0;
const SAVE_MODE_LOAD: i32 = 1;
/// The header of command 150: erase.
const ERASE: i32 = 2;

/// A game with the owner's saves: its `Data` folder (below `.targets`), and the folder of
/// `saveA`.
struct Game {
    name: &'static str,
    data: &'static str,
    saves: &'static str,
}

const SAMPLE: Game = Game {
    name: "sample",
    data: "wolf_game/Data",
    saves: "owner_saves/sample/saveA",
};
const V3: Game = Game {
    name: "v3",
    data: "wolf_game_v3/Data",
    saves: "owner_saves/v3/saveA",
};

/// The owner's two pictures: file, y, opacity (command 150 `(0,id,0,1,1,1,opacity,200,y,100,0)`).
const OWNER_PICTURES: [(i32, &str, i32, i32); 2] = [
    (1, "Picture/FaceGraphic_Wolfarl.png", 50, 255),
    (2, "Picture/FaceGraphic_Yuichi.png", 100, 100),
];

fn targets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets")
}

fn command(command_type: u32, int_args: Vec<i32>, str_args: Vec<WolfString>) -> EventCommand {
    EventCommand {
        command_type,
        int_args,
        branch_depth: 0,
        str_args,
        route: None,
    }
}

/// What a slot game does with `slot` of `game`: loads it, lets `edit` change the state, saves it
/// to the same slot with the native writer. Gives the stream of the source slot and of the
/// written one; `None` (with a note) when the files are absent.
fn load_edit_save(
    game: &Game,
    slot: i32,
    edit: impl FnOnce(&mut EngineHost, EventScope),
) -> Option<(NativeStream, NativeStream)> {
    let root = targets();
    let (data, saves) = (root.join(game.data), root.join(game.saves));
    if !data.is_dir() || !saves.is_dir() {
        eprintln!(
            "skipped: {} or {} not found",
            data.display(),
            saves.display()
        );
        return None;
    }
    let file = format!("SaveData{slot:02}.sav");
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(&data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    let files = Rc::new(MemorySaves::new());
    for entry in std::fs::read_dir(&saves).unwrap().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sav") {
            files.write(
                &format!("Save/{name}"),
                &std::fs::read(entry.path()).unwrap(),
            );
        }
    }
    host.set_save_files(files.clone());
    let source = std::fs::read(saves.join(&file)).unwrap();
    let map = NativeSave::parse(&source)
        .unwrap()
        .native_state()
        .unwrap()
        .map
        .id;
    let map = u32::try_from(map).unwrap();

    for _ in 0..BOOT_TICKS {
        host.step();
    }
    let scope = EventScope {
        map_id: host.events.map_id,
        event_id: 0,
    };
    host.input = InputSnapshot::default();
    host.events.interpreter.start(
        scope,
        &[command(
            OPCODE_SAVE_LOAD,
            vec![SAVE_MODE_LOAD, slot],
            Vec::new(),
        )],
    );
    let mut ticks = 0;
    while host.events.map_id != map {
        assert!(
            ticks < LOAD_LIMIT,
            "{}: the load did not reach map {map}",
            game.name
        );
        host.step();
        ticks += 1;
    }
    // The load's screen transition holds the event interpreters: the save command runs on the
    // first tick it is over.
    let mut held = 0;
    while host
        .events
        .world
        .screen_transition
        .holds_events(&host.events.world.transition)
    {
        assert!(
            held < LOAD_LIMIT,
            "{}: the load's transition did not end",
            game.name
        );
        host.step();
        held += 1;
    }

    edit(&mut host, scope);

    host.events.interpreter.start(
        scope,
        &[command(
            OPCODE_SAVE_LOAD,
            vec![SAVE_MODE_SAVE, slot],
            Vec::new(),
        )],
    );
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    let how = host.events.world.saves.last_write().map(|(how, _)| how);
    assert!(
        matches!(how, Some(SaveWrite::Native | SaveWrite::NativeRebuilt)),
        "{}: the slot was written as {how:?}",
        game.name
    );
    let written = files
        .read(&format!("Save/{file}"))
        .expect("the save was written");
    let encoding = host.events.world.text_encoding;
    let stream = |bytes: &[u8]| {
        NativeSave::parse(bytes)
            .unwrap()
            .with_encoding(encoding)
            .native_stream()
            .unwrap()
    };
    Some((stream(&source), stream(&written)))
}

/// Command 150 as the owner entered it, shown with 0 frames: `[150][11,1]` with the ints
/// `(0,id,0,1,1,1,opacity,200,y,100,0)` and the file.
fn show(host: &mut EngineHost, scope: EventScope, (id, file, y, opacity): (i32, &str, i32, i32)) {
    let show = command(
        OPCODE_PICTURE,
        vec![0, id, 0, 1, 1, 1, opacity, 200, y, 100, 0],
        vec![WolfString(file.to_owned())],
    );
    host.events.interpreter.start(scope, &[show]);
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    assert!(
        host.events.world.pictures.get(id).is_some(),
        "picture {id} is not shown"
    );
}

fn erase(host: &mut EngineHost, scope: EventScope, id: i32) {
    host.events.interpreter.start(
        scope,
        &[command(OPCODE_PICTURE, vec![ERASE, id, 0], Vec::new())],
    );
    host.events
        .interpreter
        .resume(ControlInput::NONE, &mut host.events.world);
    assert!(
        host.events.world.pictures.get(id).is_none(),
        "picture {id} stayed"
    );
}

fn picture(stream: &NativeStream, id: i32) -> &Picture {
    stream
        .pictures
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no picture {id}"))
}

fn a_save_with_pictures_saved_again_keeps_them(game: &Game) {
    let Some((source, written)) = load_edit_save(game, 2, |_, _| {}) else {
        return;
    };
    assert_eq!(source.pictures.len(), 2, "{}: the source", game.name);
    assert_eq!(written.pictures, source.pictures, "{}", game.name);
    let differences = source.differences(&written);
    assert!(
        !differences.iter().any(|name| name == "pictures"),
        "{}: {differences:?}",
        game.name
    );
}

#[test]
fn the_sample_owner_pictures_saved_again_are_the_same() {
    a_save_with_pictures_saved_again_keeps_them(&SAMPLE);
}

#[test]
fn the_v3_owner_pictures_saved_again_are_the_same() {
    a_save_with_pictures_saved_again_keeps_them(&V3);
}

/// Fields of two pictures that differ, by their name in `Picture`.
fn differing_fields(a: &Picture, b: &Picture) -> Vec<&'static str> {
    macro_rules! fields {
        ($($field:ident),* $(,)?) => {{
            let mut out = Vec::new();
            $(if a.$field != b.$field {
                out.push(stringify!($field));
            })*
            out
        }};
    }
    fields!(
        id,
        raw_310_311_300,
        is_text,
        is_window,
        text,
        position,
        window_size,
        pattern,
        opacity,
        opacity_start,
        word_1f8,
        frames_remaining,
        duration,
        zoom,
        angle,
        angle_start,
        raw_240_effects,
        raw_2fe_2ff,
        transform,
        corners,
        raw_effects_50,
        raw_4e0,
        raw_52c_548,
        z_order,
        raw_564,
        raw_flag_37c,
    )
}

fn pictures_shown_over_a_base_without_any_equal_the_owners(game: &Game) {
    let Some((base, written)) = load_edit_save(game, 1, |host, scope| {
        for owner in OWNER_PICTURES {
            show(host, scope, owner);
        }
    }) else {
        return;
    };
    assert!(base.pictures.is_empty(), "{}: the base", game.name);
    let owner = std::fs::read(targets().join(game.saves).join("SaveData02.sav")).unwrap();
    let owner = NativeSave::parse(&owner)
        .unwrap()
        .with_encoding(written_encoding(game))
        .native_stream()
        .unwrap();
    assert_eq!(written.pictures.len(), 2, "{}", game.name);
    for (id, ..) in OWNER_PICTURES {
        let (ours, theirs) = (picture(&written, id), picture(&owner, id));
        assert_eq!(
            differing_fields(ours, theirs),
            Vec::<&str>::new(),
            "{}: picture {id}",
            game.name
        );
        assert_eq!(ours, theirs, "{}: picture {id}", game.name);
    }
}

/// The text encoding of `game`'s saves (Shift-JIS, UTF-8 for the v3 build).
fn written_encoding(game: &Game) -> WolfEncoding {
    if game.name == "v3" {
        WolfEncoding::Utf8
    } else {
        WolfEncoding::ShiftJis
    }
}

#[test]
fn the_sample_pictures_shown_over_a_base_without_any_equal_the_owners() {
    pictures_shown_over_a_base_without_any_equal_the_owners(&SAMPLE);
}

#[test]
fn the_v3_pictures_shown_over_a_base_without_any_equal_the_owners() {
    pictures_shown_over_a_base_without_any_equal_the_owners(&V3);
}

fn an_erased_picture_is_not_written(game: &Game) {
    let Some((source, written)) = load_edit_save(game, 2, |host, scope| erase(host, scope, 1))
    else {
        return;
    };
    assert_eq!(written.pictures.len(), 1, "{}", game.name);
    assert_eq!(picture(&written, 2), picture(&source, 2), "{}", game.name);

    let Some((_, none)) = load_edit_save(game, 2, |host, scope| {
        erase(host, scope, 1);
        erase(host, scope, 2);
    }) else {
        return;
    };
    assert!(none.pictures.is_empty(), "{}", game.name);
}

#[test]
fn the_sample_erased_picture_is_not_written() {
    an_erased_picture_is_not_written(&SAMPLE);
}

#[test]
fn the_v3_erased_picture_is_not_written() {
    an_erased_picture_is_not_written(&V3);
}

/// A picture the owner did not make: its rows from the engine are its own, the rest is picture 1's
/// record (the template of an id other than 1 and 2).
fn another_picture_has_its_own_rows_and_the_first_pictures_rest(game: &Game) {
    let Some((_, written)) = load_edit_save(game, 1, |host, scope| {
        show(host, scope, (7, "Picture/FaceGraphic_Yuichi.png", 30, 180));
    }) else {
        return;
    };
    let owner = std::fs::read(targets().join(game.saves).join("SaveData02.sav")).unwrap();
    let owner = NativeSave::parse(&owner)
        .unwrap()
        .with_encoding(written_encoding(game))
        .native_stream()
        .unwrap();
    assert_eq!(written.pictures.len(), 1, "{}", game.name);
    let (ours, first) = (picture(&written, 7), picture(&owner, 1));
    assert_eq!(
        differing_fields(ours, first),
        ["id", "text", "position", "opacity"],
        "{}",
        game.name
    );
    assert_eq!(ours.position, [200, 30, 200, 30], "{}", game.name);
    assert_eq!(ours.opacity, 180, "{}", game.name);
    assert_eq!(
        ours.text.text(written_encoding(game)),
        "Picture/FaceGraphic_Yuichi.png",
        "{}",
        game.name
    );
}

#[test]
fn the_sample_picture_7_has_its_own_rows_and_the_first_pictures_rest() {
    another_picture_has_its_own_rows_and_the_first_pictures_rest(&SAMPLE);
}

#[test]
fn the_v3_picture_7_has_its_own_rows_and_the_first_pictures_rest() {
    another_picture_has_its_own_rows_and_the_first_pictures_rest(&V3);
}
