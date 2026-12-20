//! Picture and picture-effect opcodes of the event interpreter.

use crate::common::*;
use pretty_assertions::assert_eq;

#[test]
fn screen_tone_commands_change_the_tone_and_run_on() {
    // Sample Game Dungeon event 3: 30 %, 30 %, 40 % over 15 frames.
    // Game.exe returns 1 on every path: the event goes on.
    let commands = [command(151, &[0x0028_1E1E, 15]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    for _ in 0..17 {
        world.screen_tone.tick();
    }
    assert_eq!(world.screen_tone.offsets(), [-178, -178, -153]);
    // Colors from variables (`V[0..3]`), frames 0.
    let mut world = EventWorld::default();
    for (n, value) in [(0, 0), (1, 100), (2, 150)] {
        world.variables.set_int(SCOPE, 2_000_000 + n, value);
    }
    let colors = command(151, &[0, 0, 2_000_000, 2_000_001, 2_000_002]);
    let mut world = run_to_end(&[colors], world);
    world.screen_tone.tick();
    world.screen_tone.tick();
    assert_eq!(world.screen_tone.offsets(), [-255, 0, 127]);
    // Bit 24 flashes (SampleMapA event 1 "Innkeeper" line 4), leaving
    // the tone, and runs on too.
    let commands = [command(151, &[0x0196_C896, 20]), message("after")];
    let (mut interpreter, mut world) = run(&commands);
    assert_eq!(interpreter.resume(&NONE, &mut world), shown("after"));
    assert!(interpreter.take_unsupported().is_empty());
    let mut flashed = ScreenTone::default();
    flashed.flash([150, 200, 150], 20);
    assert_eq!(world.screen_tone, flashed);
    // Its colors may be references as well.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 40);
    let flash = command(151, &[0x0100_0000, 2_000_000, 100, 0, 50]);
    let world = run_to_end(&[flash], world);
    let mut flashed = ScreenTone::default();
    flashed.flash([100, 0, 50], 40);
    assert_eq!(world.screen_tone, flashed);
}

/// Runs `commands` to the end and returns the world.
fn world_after(commands: &[EventCommand]) -> EventWorld {
    run_to_end(commands, EventWorld::default())
}

#[test]
fn a_window_from_a_string_variable_expands_the_stored_template() {
    use wolf_core::picture::PictureSource;
    use wolf_core::test_support::{db_type, field, row};
    use wolf_parsers::{DbValueIndex, WolfDatabase};
    // The UTF-8 3.x game CE 429, the name tag: `122 [C9 <- UDB type 16 data 0
    // field 0]` stores the text `\udb[41:\v[70]:0]`, and the type-4 show
    // `150 [4160, 12050, ...]` takes the window image from C9; the
    // nested codes expand to the menu type's window file (type 41 data
    // `V[70]`).
    let string_type = |text: &str| {
        db_type(
            "Strings",
            vec![field("File", 0, DbValueIndex::String(0))],
            vec![row(vec![], &[text])],
        )
    };
    let mut types: Vec<_> = (0..42).map(|_| string_type("")).collect();
    types[16] = string_type("\\udb[41:\\v[70]:0]");
    types[41] = db_type(
        "Menu types",
        vec![field("Window", 0, DbValueIndex::String(0))],
        vec![
            row(vec![], &["SystemFile/Window_blue.png"]),
            row(vec![], &["SystemFile/Window_tropical.png"]),
        ],
    );
    let body = vec![
        command(122, &[1_600_009, 1, 1_016_000_000]),
        picture(
            &[4160, 12050, 0, 120, 20, 1, 255, 70, 153, 100, 0, 1_600_009],
            "",
        ),
    ];
    let events = vec![test_common_event(429, "name tag", 0, 0, None, body)];
    let mut world = world_with(events);
    world.databases = wolf_core::database::Databases::new(
        Some(WolfDatabase {
            is_utf8: true,
            types,
        }),
        None,
        None,
    );
    let call = [command(210, &[500_429, 0])];
    let window = |world: &EventWorld| {
        world
            .pictures
            .get(12050)
            .expect("picture 12050")
            .source
            .clone()
    };
    let file = |name: &str| PictureSource::Window {
        file: name.to_owned(),
        width: 120,
        height: 20,
    };
    let mut world = run_to_end(&call, world);
    assert_eq!(window(&world), file("SystemFile/Window_blue.png"));
    // The menu type index is read when the picture is shown.
    world.variables.set_int(SCOPE, 2_000_070, 1);
    let world = run_to_end(&call, world);
    assert_eq!(window(&world), file("SystemFile/Window_tropical.png"));
}

#[test]
fn a_file_picture_from_a_string_variable_expands_its_codes_too() {
    use wolf_core::picture::PictureSource;
    let mut world = EventWorld::default();
    world
        .variables
        .set_string(3_000_000, "Picture/Face_\\v[3].png");
    world.variables.set_int(SCOPE, 2_000_003, 4);
    let show = picture(&[4112, 7, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[show]);
    while interpreter.resume(&NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    assert_eq!(
        world.pictures.get(7).expect("picture").source,
        PictureSource::File("Picture/Face_4.png".to_owned())
    );
}

#[test]
fn a_picture_file_loses_the_line_end_a_windows_editor_left_on_it() {
    use wolf_core::picture::PictureSource;
    // A name typed on Windows can end in CR LF.
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_000, "Picture/B.png\r\n ");
    let literal = picture(&[0, 3, 0, 1, 1, 1, 255, 0, 0, 100, 0], "Picture/A.png\r\n");
    let from_variable = picture(&[16, 4, 0, 1, 1, 1, 255, 0, 0, 100, 0, 3_000_000], "");
    let world = run_to_end(&[literal, from_variable], world);
    let file = |id| world.pictures.get(id).expect("picture").source.clone();
    assert_eq!(file(3), PictureSource::File("Picture/A.png".to_owned()));
    assert_eq!(file(4), PictureSource::File("Picture/B.png".to_owned()));
}

#[test]
fn a_shown_picture_is_white_unless_the_color_is_given_or_kept() {
    // CE 93: an empty slot shows 12040 + slot in [60, 60, 100]; the
    // equipped item shows the same picture with 11 arguments and is
    // white again.
    let blue = [
        32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 33_554_432, 0, 0, 60, 60, 100,
    ];
    let white = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0];
    let same = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 16_777_216, 0];
    let color = |world: &EventWorld| {
        let shown = world.pictures.get(12_040).unwrap();
        (shown.look.color, shown.target().color)
    };
    let world = world_after(&[picture(&blue, "Hi")]);
    assert_eq!(color(&world), ([60, 60, 100], [60, 60, 100]));
    // Omitted, or a color flag of 0: reset to white.
    let world = run_to_end(&[picture(&white, "Hi")], world);
    assert_eq!(color(&world), ([100; 3], [100; 3]));
    let world = world_after(&[picture(&blue, "Hi"), picture(&white, "Hi")]);
    assert_eq!(color(&world).1, [100; 3]);
    // A flag byte of 0 without `COLORS_GIVEN` is a packed `0x00RRGGBB`, here black.
    let zero_flag = [
        32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, 0, 0, 0, 60, 60, 100,
    ];
    let world = world_after(&[picture(&blue, "Hi"), picture(&zero_flag, "Hi")]);
    assert_eq!(color(&world).1, [0; 3]);
    // COLOR_SAME keeps what the picture had.
    let world = world_after(&[picture(&blue, "Hi"), picture(&same, "Hi")]);
    assert_eq!(color(&world).1, [60, 60, 100]);
}

#[test]
fn a_legacy_packed_rgb_color_in_the_flags_word_sets_the_picture_color() {
    let show = |flags: i32, given: [i32; 3]| {
        let [r, g, b] = given;
        [
            32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0, 0, flags, 0, 0, r, g, b,
        ]
    };
    let color = |world: &EventWorld| world.pictures.get(12_040).unwrap().target().color;
    let blue = show(0x0200_0000, [60, 60, 100]);
    // `0x00RRGGBB` unpacks to percent channels (a legacy options menu's toggle highlights).
    let world = world_after(&[picture(&show(0x0032_3232, [7, 7, 7]), "Hi")]);
    assert_eq!(color(&world), [50, 50, 50]);
    let world = world_after(&[picture(&show(0x0050_5050, [7, 7, 7]), "Hi")]);
    assert_eq!(color(&world), [80, 80, 80]);
    // Each channel is its own byte, and above 200 clamps to 200.
    let world = world_after(&[picture(&show(0x0064_FF0A, [7, 7, 7]), "Hi")]);
    assert_eq!(color(&world), [100, 200, 10]);
    // `COLOR_SAME` keeps the picture's color, `COLORS_GIVEN` reads `[15..=17]`.
    let world = world_after(&[
        picture(&blue, "Hi"),
        picture(&show(0x0100_0000, [7, 7, 7]), "Hi"),
    ]);
    assert_eq!(color(&world), [60, 60, 100]);
    let world = world_after(&[picture(&show(0x0200_0000, [20, 30, 40]), "Hi")]);
    assert_eq!(color(&world), [20, 30, 40]);
    // Fewer than 13 arguments: white again.
    let short = [32, 12_040, 0, 1, 1, 1, 255, 0, 0, 100, 0];
    let world = world_after(&[picture(&blue, "Hi"), picture(&short, "Hi")]);
    assert_eq!(color(&world), [100; 3]);
}

#[test]
fn a_text_picture_types_at_system_variable_11_as_it_is_shown() {
    use wolf_core::system_info::{DEFAULT_PICTURE_TEXT_SPEED, SYSTEM_PICTURE_TEXT_SPEED};
    let chars = |world: &EventWorld, id| {
        world
            .pictures
            .get(id)
            .expect("picture")
            .text_reveal()
            .map(|reveal| reveal.chars)
    };
    let text = |id| picture(&[32, id, 0, 1, 1, 1, 255, 0, 0, 100, 0], "ABC");
    // Boot value: every text is shown at once.
    let mut world = EventWorld::default();
    assert_eq!(DEFAULT_PICTURE_TEXT_SPEED, 1_000_000);
    assert_eq!(
        world.variables.system_var(SYSTEM_PICTURE_TEXT_SPEED),
        1_000_000
    );
    world = run_to_end(&[text(1)], world);
    assert_eq!(chars(&world, 1), None);
    // 30 characters a second: one a frame, from the speed the picture was shown with.
    world.variables.system.insert(SYSTEM_PICTURE_TEXT_SPEED, 30);
    let mut world = run_to_end(&[text(2)], world);
    assert_eq!(chars(&world, 2), Some(0));
    world
        .variables
        .system
        .insert(SYSTEM_PICTURE_TEXT_SPEED, 999_999);
    world.pictures.tick();
    assert_eq!(chars(&world, 2), Some(1));
    world.pictures.tick();
    assert_eq!(chars(&world, 2), Some(2));
}

#[test]
fn text_pictures_expand_their_codes() {
    use wolf_core::picture::PictureSource;
    // CE 39 "Switch Pixel Movement" debug text, C11 = 3, C12 = -4
    // (passed as call arguments 0 and 1 here).
    let debug = picture(
        &[32, 999_888, 0, 1, 1, 1, 255, 0, 0, 100, 0],
        "\\E\\f[12]Speed X \\cself[0] Y \\cself[1]",
    );
    let events = vec![test_common_event(39, "debug", 2, 0, None, vec![debug])];
    let world = run_to_end(&[command(210, &[500_039, 2, 3, -4])], world_with(events));
    let Some(PictureSource::Text(text)) = world.pictures.get(999_888).map(|p| &p.source) else {
        panic!("text picture 999888");
    };
    assert_eq!(text.plain(), "Speed X 3 Y -4");
    // Erase, reset delay and a delayed move.
    let world = world_after(&[
        picture(&[32, 1, 0, 1, 1, 1, 255, 0, 0, 100, 0], "<C>Hi"),
        command(150, &[67, 1]),
        command(150, &[2, 1, 0, 3]),
    ]);
    assert!(world.pictures.get(1).is_some(), "erase waits its delay");
    let mut world = world;
    // The delay counts down at the end of the frame that queued it, then
    // runs three frames later.
    for _ in 0..3 {
        world.pictures.tick();
    }
    assert!(world.pictures.get(1).is_some(), "not before its delay");
    world.pictures.tick();
    assert!(world.pictures.get(1).is_none());
}

#[test]
fn a_delayed_erase_fires_on_the_frame_the_same_length_wait_resumes() {
    // A fade-out move, an `Erase` with a delay of 60, a wait, then the next show of the
    // same picture. The picture tick (the end of the frame, after the interpreter) tests the
    // remaining delay before counting down, so the erase runs at the end of frame 60. A
    // `Wait 59` holds the event for 60 turns, so it resumes on that frame: the new show is
    // erased at once instead of staying on the screen.
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    interpreter.start(
        SCOPE,
        &[
            picture(&[0, 1, 0, 1, 1, 0, 255, 0, 0, 100, 0], "Picture/Black.png"),
            // Erase: `[header, id, ticks, delay]`.
            command(150, &[2, 1, 0, 60]),
            command(180, &[59]),
            picture(&[0, 1, 80, 1, 1, 0, 255, 0, 0, 100, 0], "Picture/Black.png"),
        ],
    );
    for frame in 0..=60 {
        interpreter.resume(&NONE, &mut world);
        assert!(
            world.pictures.get(1).is_some(),
            "frame {frame}: shown until the end-of-frame tick"
        );
        // The end of the frame, as `EventRunner::step` ticks the pictures.
        world.pictures.tick();
        assert_eq!(
            world.pictures.get(1).is_some(),
            frame < 60,
            "after the tick of frame {frame}"
        );
    }
    assert!(!interpreter.is_running());
}

#[test]
fn pictures_take_files_and_variable_arguments() {
    use wolf_core::picture::PictureSource;
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_005, 42);
    world
        .variables
        .set_string(3_000_001, "Picture/FaceGraphic_Edy.png");
    let world = run_to_end(
        &[
            // File by string variable S1, at (V5, 8), anchor bottom-right.
            command(
                150,
                &[0x4010, 3, 0, 1, 1, 1, 128, 2_000_005, 8, 50, 0, 3_000_001],
            ),
            picture(&[0, 4, 0, 2, 3, 2, 255, 0, 0, 100, 0], "Picture/Test.png"),
        ],
        world,
    );
    let face = world.pictures.get(3).unwrap();
    assert_eq!(
        face.source,
        PictureSource::File("Picture/FaceGraphic_Edy.png".to_owned())
    );
    assert_eq!((face.look.x, face.look.y, face.look.opacity), (42, 8, 128));
    assert_eq!((face.look.zoom_width, face.look.zoom_height), (50, 50));
    assert_eq!(face.anchor, wolf_core::picture::Anchor::BottomRight);
    let sheet = world.pictures.get(4).unwrap();
    assert_eq!((sheet.divisions, sheet.pattern), ((2, 3), 2));
}

/// A linked file show (`0x0200_1010`, name from S1) of picture 5 at screen
/// `(100, 200)` followed by a move (`1`, bit 25 clear) to `(300, 400)`, on
/// a map of `adjusted_version` with the camera at `(64, 32)`.
fn linked_show_then_move(adjusted_version: i32) -> EventWorld {
    let mut world = EventWorld::default();
    world.map_info.compat = wolf_core::CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
    world.pictures.set_camera((64, 32));
    world.variables.set_string(3_000_001, "Picture/Actor.png");
    let keep = -1_000_000;
    run_to_end(
        &[
            command(
                150,
                &[0x0200_1010, 5, 0, 1, 1, 1, 255, 100, 200, 100, 0, 3_000_001],
            ),
            command(150, &[1, 5, 0, keep, keep, keep, keep, 300, 400]),
        ],
        world,
    )
}

#[test]
fn a_move_of_a_3_3x_game_keeps_the_picture_linked_without_the_camera() {
    // The 3.3x move function ignores the link bit and the camera: the
    // picture stays linked and goes to the map position given.
    let world = linked_show_then_move(334);
    let actor = world.pictures.get(5).unwrap();
    assert!(actor.link_to_scroll);
    assert_eq!((actor.look.x, actor.look.y), (300, 400));
}

#[test]
fn a_move_of_a_3_00_game_still_follows_the_link_bit() {
    // Before 3.30 a move without the link bit unlinks the picture and
    // stores the position as given.
    let world = linked_show_then_move(300);
    let actor = world.pictures.get(5).unwrap();
    assert!(!actor.link_to_scroll);
    assert_eq!((actor.look.x, actor.look.y), (300, 400));
}

/// Images 96 x 64; text 6 px per character, 12 px per line.
struct TestMetrics;

impl PictureMetrics for TestMetrics {
    fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
        Some((96, 64))
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        let widest = text.lines.iter().map(|l| l.text.len()).max().unwrap_or(0);
        let lines = text.lines.len();
        (
            u32::try_from(widest * 6).unwrap(),
            u32::try_from(lines * 12).unwrap(),
        )
    }
}

#[test]
fn info_reads_pictures() {
    let mut world = EventWorld {
        metrics: Metrics::new(Rc::new(TestMetrics)),
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_021, 7);
    let commands = [
        // CE 181: a damage popup, text picture 7 (`V[21]` holds the ID).
        picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
        command(124, &[2_000_000, 0x4000, 2_000_021, 2]),
        command(124, &[2_000_001, 0x4000, 2_000_021, 3]),
        command(124, &[2_000_002, 0x4000, 2_000_021, 9]),
        command(124, &[2_000_003, 0x4000, 2_000_021, 0]),
        // CE 63: a size halved by `/=` (header 0x4400).
        command(121, &[2_000_004, 50, 0, 0]),
        command(124, &[2_000_004, 0x4400, 7, 2]),
        // No picture 8: -1, or 0 for "Picture in Use?".
        command(124, &[2_000_005, 0x4000, 8, 2]),
        command(124, &[2_000_006, 0x4000, 8, 9]),
        // Indirect destination: `V[7]` names `V[30]` (below 1,000,000
        // is `V[n]`), the result clamped to ±999,999.
        command(121, &[2_000_007, 30, 0, 0]),
        command(124, &[2_000_007, 0x4211, 7, 2]),
        // Mouse hover: the pointer (0, 0) is off the picture at (40, 30).
        command(124, &[2_000_008, 0x4000, 7, 8]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!((v(0), v(1), v(2), v(3)), (24, 12, 1, 40));
    assert_eq!(v(4), 50 / 24);
    assert_eq!((v(5), v(6)), (-1, 0));
    // V[30] = 0 - 24.
    assert_eq!((v(7), v(30)), (30, -24));
    assert_eq!(v(8), 0);
    assert_eq!(interpreter.take_unsupported().len(), 0);
}

#[test]
fn info_reads_the_picture_color_percentages_in_fields_27_to_29() {
    use wolf_core::picture::PictureChange;
    let mut world = EventWorld::default();
    // A shown picture whose color is already at `[200, 0, 50]`.
    world.pictures.apply(wolf_core::picture::PictureCommand {
        ids: (3, 3),
        delay: 0,
        action: wolf_core::picture::PictureAction::Show {
            source: wolf_core::picture::PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange {
                color: Some([200, 0, 50]),
                ..PictureChange::default()
            },
        },
    });
    let commands = [
        // `=` (0x4000): the channel as is.
        command(124, &[2_000_000, 0x4000, 3, 27]),
        command(124, &[2_000_001, 0x4000, 3, 28]),
        command(124, &[2_000_002, 0x4000, 3, 29]),
        // `-=` (0x4200) from 1000.
        command(121, &[2_000_003, 1000, 0, 0]),
        command(121, &[2_000_004, 1000, 0, 0]),
        command(121, &[2_000_005, 1000, 0, 0]),
        command(124, &[2_000_003, 0x4200, 3, 27]),
        command(124, &[2_000_004, 0x4200, 3, 28]),
        command(124, &[2_000_005, 0x4200, 3, 29]),
        // A missing picture reads -1.
        command(124, &[2_000_006, 0x4000, 8, 27]),
    ];
    let mut world = run_to_end(&commands, world);
    let v = |world: &EventWorld, n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [200, 0, 50]);
    assert_eq!([v(&world, 3), v(&world, 4), v(&world, 5)], [800, 1000, 950]);
    assert_eq!(v(&world, 6), -1);
    // A picture shown without a color change reads 100 for each channel.
    world = run_to_end(
        &[
            picture(&[0x20, 4, 0, 0, 0, 1, 255, 0, 0], "x"),
            command(124, &[2_000_000, 0x4000, 4, 27]),
            command(124, &[2_000_001, 0x4000, 4, 28]),
            command(124, &[2_000_002, 0x4000, 4, 29]),
        ],
        world,
    );
    assert_eq!([v(&world, 0), v(&world, 1), v(&world, 2)], [100; 3]);
}

#[test]
fn info_field_8_hit_tests_the_picture_at_the_mouse_position() {
    // A text picture "1234" at (40, 30): 24 x 12 pixels, top-left anchor.
    let hover_at = |mouse: (i32, i32), id: i32| {
        let mut world = EventWorld {
            metrics: Metrics::new(Rc::new(TestMetrics)),
            ..EventWorld::default()
        };
        world.variables.system.insert(71, mouse.0);
        world.variables.system.insert(72, mouse.1);
        let commands = [
            picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
            command(124, &[2_000_000, 0x4000, id, 8]),
        ];
        let world = run_to_end(&commands, world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(hover_at((40, 30), 7), 1);
    assert_eq!(hover_at((63, 41), 7), 1);
    assert_eq!(hover_at((64, 41), 7), 0);
    assert_eq!(hover_at((63, 42), 7), 0);
    assert_eq!(hover_at((39, 30), 7), 0);
    assert_eq!(hover_at((40, 30), 8), -1, "no picture 8");
}

#[test]
fn a_move_of_the_same_run_changes_where_the_pointer_hits_the_picture() {
    // A text picture "1234" (24 x 12) at (40, 30), moved to (100, 80) and zoomed to 200 % in the
    // same run: the pointer test of the next command sees the moved, scaled screen bounds
    // (48 x 24 from the top-left anchor) and no longer the first place.
    let hover_at = |mouse: (i32, i32)| {
        let mut world = EventWorld {
            metrics: Metrics::new(Rc::new(TestMetrics)),
            ..EventWorld::default()
        };
        world.variables.system.insert(71, mouse.0);
        world.variables.system.insert(72, mouse.1);
        let commands = [
            picture(&[0x20, 7, 0, 0, 0, 1, 255, 40, 30], "1234"),
            picture(&[1, 7, 0, SAME, SAME, SAME, SAME, 100, 80, 200], ""),
            command(124, &[2_000_000, 0x4000, 7, 8]),
        ];
        let world = run_to_end(&commands, world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(hover_at((100, 80)), 1, "the new corner");
    assert_eq!(hover_at((147, 103)), 1, "the far corner at double size");
    assert_eq!(hover_at((148, 103)), 0, "past the scaled width");
    assert_eq!(hover_at((147, 104)), 0, "past the scaled height");
    assert_eq!(hover_at((45, 35)), 0, "the place before the move");
}

#[test]
fn free_transform_pictures_take_their_corners_and_read_them_back() {
    use wolf_core::picture::Corners;
    let mut world = EventWorld {
        metrics: Metrics::new(Rc::new(TestMetrics)),
        ..EventWorld::default()
    };
    world.variables.set_int(SCOPE, 2_000_040, 90);
    // Show (header bit 26, file): top-left `[7, 8]` (`V[40]` = 90),
    // top-right `[19, 20]`, bottom-left `[21, 22]`, bottom-right
    // `[23, 24]`; zoom 200 and angle 450 are left alone.
    let mut show = vec![0x0400_0000, 3, 0, 1, 1, 1, 255, 10, 20, 200, 450];
    show.extend([0, 0, 0, 3, 100, 100, 100, 100]);
    show.extend([2_000_040, 30, 20, 120, 100, 120]);
    let read = |dest: i32, field: i32| command(124, &[2_000_000 + dest, 0x4000, 3, field]);
    let mut commands = vec![picture(&show, "Picture/A.png")];
    commands.extend((13..=20).map(|field| read(field, field)));
    commands.extend([read(0, 0), read(1, 1), read(6, 6), read(11, 11)]);
    let world = run_to_end(&commands, world);
    let corners: Corners = [(10, 20), (90, 30), (20, 120), (100, 120)];
    let shown = world.pictures.get(3).unwrap();
    assert_eq!(shown.look.free_transform, Some(corners));
    let v = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    let fields: Vec<i32> = (13..=20).map(v).collect();
    assert_eq!(fields, [10, 20, 90, 30, 20, 120, 100, 120]);
    // X and Y: the middle of the corners; angle and zoom untouched.
    assert_eq!((v(0), v(1)), (220 / 4, 290 / 4));
    assert_eq!((v(6), v(11)), (0, 100));

    // A relative move (bit 16) adds to the current corners.
    let mut moved = vec![0x0401_0001, 3, 0, 0, 0, SAME, SAME, -10, 0, SAME, SAME];
    moved.extend([0, 0, 0, 3, 100, 100, 100, 100]);
    moved.extend([0, 5, 0, 0, 10, 10]);
    let world = run_to_end(&[picture(&moved, "")], world);
    assert_eq!(
        world.pictures.get(3).unwrap().look.free_transform,
        Some([(0, 20), (90, 35), (20, 120), (110, 130)])
    );

    // Text pictures do not test the bit: shown as usual.
    let mut text = vec![0x0400_0020, 4, 0, 0, 0, 1, 255, 7, 8, 100, 0];
    text.extend([0; 14]);
    let world = run_to_end(&[picture(&text, "Hi")], world);
    let text = world.pictures.get(4).unwrap();
    assert_eq!((text.look.x, text.look.free_transform), (7, None));
}

#[test]
fn free_transform_move_without_corner_args_is_a_plain_move() {
    let mut world = EventWorld {
        metrics: Metrics::new(Rc::new(TestMetrics)),
        ..EventWorld::default()
    };
    world.pictures.apply(wolf_core::picture::PictureCommand {
        ids: (3, 3),
        delay: 0,
        action: wolf_core::picture::PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange {
                x: Some(10),
                y: Some(20),
                ..PictureChange::default()
            },
        },
    });
    // Header bit 26 with only 13 `int_args`: corners `19..=24` are missing.
    let short = [
        0x0400_0001,
        3,
        0,
        SAME,
        SAME,
        SAME,
        SAME,
        50,
        60,
        SAME,
        SAME,
        0,
        0,
    ];
    let world = run_to_end(&[picture(&short, "")], world);
    let moved = world.pictures.get(3).unwrap();
    assert_eq!(
        (moved.look.x, moved.look.y),
        (50, 60),
        "the move still runs"
    );
    assert_eq!(moved.look.free_transform, None);
}

#[test]
fn effects_shift_and_tint_pictures_in_a_range() {
    let mut world = EventWorld::default();
    for id in [21, 22] {
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    world.variables.set_int(SCOPE, 2_000_021, 21);
    world.variables.set_int(SCOPE, 2_000_066, 140);
    world.variables.set_int(SCOPE, 2_000_067, 36);
    let commands = [
        // CE 178 "Ally Box: Draw One": HP at its place, instantly.
        command(290, &[32, 0, 2_000_021, 2_000_021, 2_000_066, 2_000_067, 0]),
        // A red damage tint on both pictures.
        command(290, &[16, 0, 22, 21, 200, -100, -100]),
        // A checkpoint does nothing.
        command(99, &[0]),
        // Character effect type 4 changes nothing.
        command(290, &[65, 0, -2, 0, 4, 4, 0]),
        // The map's zoom: 200 % around V[66], 120, at once; a zoom
        // below 1 % is 1 %. Map type 1 does not exist.
        command(290, &[2, 0, 0, 0, 2_000_066, 120, 200]),
        command(290, &[2, 0, 0, 0, 160, 120, -5]),
        command(290, &[18, 0, 0, 0, 160, 120, 100]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(&NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    let picture = |id| world.pictures.get(id).unwrap();
    assert_eq!(picture(21).effects.offset(), (140, 36));
    assert_eq!(picture(22).effects.offset(), (0, 0));
    assert_eq!(picture(21).effects.tint(), [509, -254, -254]);
    assert_eq!(picture(22).effects.tint(), [509, -254, -254]);
    assert_eq!(
        (world.map_zoom.center(), world.map_zoom.percent()),
        ((160, 120), 1)
    );
    let skipped: Vec<(u32, usize)> = interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect();
    assert_eq!(skipped, []);
}

#[test]
fn effects_types_8_to_10_switch_picture_patterns_by_mode() {
    // The UTF-8 3.x game map 151 event 0: `[128, 2, -1510, -1510, 1, 4, 0]` (type 8)
    // and `[144, 5, -1520, -1520, 1, 4, 0]` (type 9); type 10 is the
    // round trip.
    let mut world = EventWorld::default();
    for id in [-1520, -1510, 5] {
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    world.variables.set_int(SCOPE, 2_000_010, 3);
    let commands = [
        command(290, &[128, 2, -1510, -1510, 1, 4, 0]),
        command(290, &[144, 5, -1520, -1520, 1, 4, 0]),
        // Operands as references: last pattern from V[10].
        command(290, &[160, 1, 5, 5, 1, 2_000_010, 0]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let tour = |world: &mut EventWorld, ticks: usize| {
        let mut seen = Vec::new();
        for _ in 0..ticks {
            world.pictures.tick();
            seen.push([-1510, -1520, 5].map(|id| world.pictures.get(id).unwrap().shown_pattern()));
        }
        seen
    };
    let seen = tour(&mut world, 12);
    // One (interval 2) stops at 4, Loop (interval 5) is on 2 after the
    // 5th tick and 3 after the 10th, Round Trip (interval 1) bounces
    // between 1 and 3.
    assert_eq!(seen[0], [1, 1, 2]);
    assert_eq!(seen[1], [2, 1, 3]);
    assert_eq!(seen[4], [3, 2, 2]);
    assert_eq!(seen[11], [4, 3, 1]);
}

#[test]
fn effects_type_7_pulses_the_pictures_in_its_range_only() {
    // CE 40's click-move marker: `[112, 10, 1600090, 1600090, 12, 12, 2]`.
    // CE 40 line 172: the picture ID is the event's own `C[90]`.
    let marker = test_common_event(
        40,
        "Click move",
        0,
        0,
        None,
        vec![
            command(121, &[1_600_090, 7, 0, 0]),
            command(290, &[112, 10, 1_600_090, 1_600_090, 12, 12, 2]),
        ],
    );
    let mut world = world_with(vec![marker]);
    for id in [6, 7] {
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    let commands = [command(210, &[500_040, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    for _ in 0..10 {
        world.pictures.tick();
    }
    let delta = |id| world.pictures.get(id).unwrap().effects.zoom_delta();
    assert_eq!(delta(7), (12.0, 12.0));
    assert_eq!(delta(6), (0.0, 0.0));
    // Type 29 is not decoded.
    let commands = [command(290, &[464, 10, 7, 7, 12, 12, 2])];
    assert_eq!(skipped_running(&mut world, &commands), [(290, 0)]);
}

#[test]
fn effects_type_4_zooms_the_pictures_in_its_range_about_a_point() {
    // `[header, duration, first, last, X, Y, percent]`, header `0x40`.
    let mut world = EventWorld::default();
    for id in [6, 7, 8] {
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (id, id),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
    }
    let commands = [command(290, &[64, 10, 8, 7, 160, 120, 300])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let zoom = |world: &EventWorld, id| world.pictures.get(id).unwrap().effects.zoom();
    assert_eq!(zoom(&world, 6), None, "outside the range");
    for _ in 0..10 {
        world.pictures.tick();
    }
    let wanted = Some(wolf_core::picture_effect::ZoomLook {
        centre: (160, 120),
        percent: 300,
    });
    assert_eq!(zoom(&world, 7), wanted);
    assert_eq!(zoom(&world, 8), wanted);
    assert_eq!(zoom(&world, 6), None);
}

#[test]
fn every_effect_type_takes_a_duration_divided_by_the_frame_step() {
    // Game.exe divides a duration of 2 or more by the frame step
    // before any type reads it (spec 21.2); 0 and 1 are left alone.
    let zoom_percent = |frame_step: u32, duration: i32, ticks: usize| {
        let mut world = EventWorld::default();
        world.pictures.apply(wolf_core::picture::PictureCommand {
            ids: (7, 7),
            delay: 0,
            action: wolf_core::picture::PictureAction::Show {
                source: PictureSource::File("Picture/A.png".to_owned()),
                change: PictureChange::default(),
            },
        });
        world.frame_step = frame_step;
        let commands = [command(290, &[64, duration, 7, 7, 160, 120, 300])];
        assert_eq!(skipped_running(&mut world, &commands), []);
        (0..ticks).for_each(|_| world.pictures.tick());
        world
            .pictures
            .get(7)
            .unwrap()
            .effects
            .zoom()
            .map(|zoom| zoom.percent)
    };
    assert_eq!(zoom_percent(1, 10, 5), Some(200), "halfway at full speed");
    assert_eq!(zoom_percent(2, 10, 5), Some(300), "done after 10 / 2");
    assert_eq!(zoom_percent(2, 10, 4), Some(260));
    assert_eq!(zoom_percent(4, 10, 2), Some(300), "10 / 4 = 2");
    assert_eq!(zoom_percent(2, 1, 1), Some(300), "1 is not divided");
}

#[test]
fn auto_pattern_intervals_of_two_or_more_are_divided_by_the_frame_step() {
    let mut world = EventWorld::default();
    world.pictures.apply(wolf_core::picture::PictureCommand {
        ids: (5, 5),
        delay: 0,
        action: wolf_core::picture::PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    world.frame_step = 2;
    // 5 / 2 = 2 frames between changes.
    let commands = [command(290, &[144, 5, 5, 5, 1, 4, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let mut seen = Vec::new();
    for _ in 0..4 {
        world.pictures.tick_measured_by(None, 2);
        seen.push(world.pictures.get(5).unwrap().shown_pattern());
    }
    assert_eq!(seen, [1, 2, 2, 3]);
    // An interval of 1 is not divided (and not made 0).
    let commands = [command(290, &[144, 1, 5, 5, 1, 4, 0])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    world.pictures.tick_measured_by(None, 2);
    assert_eq!(world.pictures.get(5).unwrap().shown_pattern(), 2);
}

#[test]
fn command_290_target_3_is_supported() {
    let mut world = EventWorld::default();
    world.pictures.apply(wolf_core::picture::PictureCommand {
        ids: (4, 4),
        delay: 0,
        action: wolf_core::picture::PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    // A shift and a tint, then type 0, which leaves them.
    let commands = [
        command(290, &[32, 0, 4, 4, 30, 20, 0]),
        command(290, &[16, 0, 4, 4, 200, -100, -100]),
        command(290, &[3, 0, 0, 0, 0, 0, 0]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    while interpreter.resume(&NONE, &mut world) != Some(InterpreterSignal::Completed) {}
    let effects = &world.pictures.get(4).unwrap().effects;
    assert_eq!(
        (effects.offset(), effects.tint()),
        ((30, 20), [509, -254, -254])
    );
    assert_eq!(interpreter.take_unsupported(), []);
}

#[test]
fn a_screen_mask_reset_keeps_picture_effects() {
    let commands = [
        picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x"),
        // Relative opacity -255 on picture 1, then target 3 type 0.
        command(290, &[224, 0, 1, 1, -255, 0, 0]),
        command(290, &[3, 0, 0, 0, 0, 0, 0]),
    ];
    let world = world_after(&commands);
    let effects = &world.pictures.get(1).unwrap().effects;
    assert_eq!(effects.opacity_delta(), -255);
}

#[test]
fn a_screen_mask_reset_clears_picture_masks() {
    let commands = [
        picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x"),
        command(290, &[0x13, 0, 1, 1]),
        command(290, &[3, 0, 0, 0, 0, 0, 0]),
    ];
    let world = world_after(&commands);
    assert!(!world.pictures.get(1).unwrap().mask_enabled);
}

#[test]
fn picture_z_order_is_set_by_effect_28_and_read_by_field_23() {
    // SampleMapA event 20: `[448, 0, 10, 10, 1, 0, 0]` lifts picture 10
    // over 11 and 12.
    let mut world = EventWorld::default();
    let show = |id| picture(&[0x20, id, 0, 0, 0, 1, 255, 40, 30], "x");
    let commands = [
        show(10),
        show(11),
        show(12),
        command(290, &[448, 0, 10, 10, 1, 0, 0]),
        // A range, from variables: pictures 11..12 to -2.
        command(121, &[2_000_001, 11, 0, 0]),
        command(121, &[2_000_002, -2, 0, 0]),
        command(290, &[448, 0, 2_000_001, 12, 2_000_002, 0, 0]),
        command(124, &[2_000_010, 0x4000, 10, 23]),
        command(124, &[2_000_011, 0x4000, 11, 23]),
        // No picture 13: -1.
        command(124, &[2_000_013, 0x4000, 13, 23]),
        // Field 22 is a video's length, which reads 0 (21 its position).
        command(124, &[2_000_014, 0x4000, 10, 22]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&NONE, &mut world);
    let z = |id| world.pictures.get(id).map(|p| p.z_order);
    assert_eq!((z(10), z(11), z(12)), (Some(1), Some(-2), Some(-2)));
    assert_eq!((v(&world, 10), v(&world, 11), v(&world, 13)), (1, -2, -1));
    assert_eq!(v(&world, 14), 0);
    assert!(interpreter.take_unsupported().is_empty());
}

#[test]
fn non_picture_updates_and_command_240_run_on() {
    // 177 / 178 set Game.exe's flag and return 1; 240 without a tileset to
    // change (or short of its flags) changes nothing and goes on.
    let commands = [
        command(OPCODE_STOP_NON_PIC, &[0]),
        command(OPCODE_RESUME_NON_PIC, &[0]),
        command(OPCODE_CHANGE_TILE_PASSABILITY, &[0]),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let mut world = EventWorld::default();
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(v(&world, 0), 1);
}

/// Command 290 target 3 (`header & 0x0F == 3`, type `(header >> 4) & 0xFF`): the screen mask.
#[test]
fn screen_mask_commands_set_pictures_mask_ops_characters_and_map() {
    let show = |id| picture(&[0, id, 0, 1, 1, 1, 255, 0, 0, 100, 0], "A.png");
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 30);
    world.variables.set_int(SCOPE, 2_000_001, 250);
    let mut write = command(290, &[0x53, 0, 0, 0, 2_000_000, 2_000_001, 1]);
    write.str_args = vec![WolfString::new("Picture/Mask.png")];
    let mut hide = command(290, &[0x63, 0, 0, 0, -20_000, 5, 0]);
    hide.str_args = vec![WolfString::new("M2.png")];
    let commands = [
        show(10),
        show(20),
        show(30),
        // Type 1 on `int_args[2..=3]` 30..=10, the range swapped: 10, 20 and 30.
        command(290, &[0x13, 0, 30, 10]),
        // Type 2 on 20 only.
        command(290, &[0x23, 0, 20, 20]),
        // Type 4 (fill hide), then a centered type 5 from variables, then type 6.
        command(290, &[0x43]),
        write,
        hide,
        // Type 7 on the hero and this event (`-2..=-1`), type 8 on the map events 0..=3.
        command(290, &[0x73, 0, -1, -2]),
        command(290, &[0x83, 0, 0, 3]),
        // Type 9 then 10, then 9 again.
        command(290, &[0x93]),
        command(290, &[0xA3]),
        command(290, &[0x93]),
        // Unknown types are accepted.
        command(290, &[0xF3]),
    ];
    assert_eq!(skipped_running(&mut world, &commands), []);
    let masked = |world: &EventWorld, id| world.pictures.get(id).is_some_and(|p| p.mask_enabled);
    assert!(masked(&world, 10) && !masked(&world, 20) && masked(&world, 30));
    assert!(world.mask.active && world.mask.map_mask);
    assert_eq!(
        world.mask.ops,
        [
            screen_mask::MaskOp::FillHide,
            screen_mask::MaskOp::Write {
                file: "Picture/Mask.png".into(),
                x: 30,
                y: 250,
                center: true,
                hide: false,
            },
            screen_mask::MaskOp::Write {
                file: "M2.png".into(),
                x: -9998,
                y: 5,
                center: false,
                hide: true,
            },
        ]
    );
    let this = i32::try_from(SCOPE.event_id).ok();
    assert_eq!(
        world.character_masks,
        [
            screen_mask::CharacterMaskRequest {
                lo: -2,
                hi: -1,
                this_event: this,
                on: true,
            },
            screen_mask::CharacterMaskRequest {
                lo: 0,
                hi: 3,
                this_event: this,
                on: false,
            },
        ]
    );
    // Type 0: every picture's flag off, the writes forgotten, the mask still active.
    let world = run_to_end(&[command(290, &[0x03])], world);
    assert!(!masked(&world, 10) && !masked(&world, 30));
    assert!(world.mask.active && world.mask.ops.is_empty());
}

/// Before 3.00 `\wE[n]` is no code: v2.24 and v2.2961 show `\wE[3]` as its six characters
/// (a 14-character line measured natively), v3.05 on set the border with it
///. A text picture and a message show it alike; `\E` borders in
/// both eras.
#[test]
fn the_border_width_code_is_text_in_v2_data() {
    use wolf_core::CompatProfile;
    use wolf_core::picture::PictureSource;
    let world_at = |version: i32| {
        let mut world = EventWorld::default();
        world.map_info.compat = CompatProfile::from_adjusted_version(version, 0xC2);
        world
    };
    let raw = "\\wE[3]ab\\Ec";
    let picture_text = |version: i32| {
        let shown = picture(&[32, 7, 0, 1, 1, 1, 255, 0, 0, 100, 0], raw);
        let world = run_to_end(&[shown], world_at(version));
        let Some(PictureSource::Text(text)) = world.pictures.get(7).map(|p| &p.source) else {
            panic!("text picture 7");
        };
        text.plain()
    };
    assert_eq!(picture_text(229), "\\wE[3]abc");
    assert_eq!(picture_text(300), "abc");
    assert_eq!(
        messages_with(&[message(raw)], world_at(229)),
        ["\\wE[3]abc"]
    );
    assert_eq!(messages_with(&[message(raw)], world_at(373)), ["abc"]);
}

/// Runs `commands`, ticks the pictures `ticks` times and returns the world.
fn world_ticked(commands: &[EventCommand], ticks: usize) -> EventWorld {
    let mut world = world_after(commands);
    for _ in 0..ticks {
        world.pictures.tick();
    }
    world
}

fn show_at_x(id: i32, x: i32) -> EventCommand {
    picture(&[0, id, 0, 1, 1, 0, 255, x, 0, 100, 0], "A.png")
}

/// `Erase` of pictures 10..=20 after 10 ticks: `[header, id, ticks, delay, _, last ID]`.
fn delayed_range_erase() -> EventCommand {
    command(150, &[0x100_0002, 10, 0, 10, 0, 20])
}

#[test]
fn a_delayed_erase_skips_pictures_shown_after_it() {
    let world = world_ticked(&[delayed_range_erase(), show_at_x(15, 0)], 30);
    assert!(world.pictures.get(15).is_some());
}

#[test]
fn a_delayed_erase_takes_the_pictures_shown_before_it() {
    let commands = [show_at_x(11, 0), delayed_range_erase(), show_at_x(15, 0)];
    let world = world_ticked(&commands, 30);
    assert!(world.pictures.get(11).is_none());
    assert!(world.pictures.get(15).is_some());
}

#[test]
fn a_delayed_erase_reaches_a_waiting_show() {
    // The show's delay (argument 13) is 5 ticks.
    let show = picture(&[0, 12, 0, 1, 1, 0, 255, 0, 0, 100, 0, 0, 0, 5], "A.png");
    let world = world_ticked(&[show, delayed_range_erase()], 30);
    assert!(world.pictures.get(12).is_none());
}

#[test]
fn a_delayed_move_skips_pictures_shown_after_it() {
    // Move 10..=20 to x 50 after 10 ticks.
    let delayed = command(
        150,
        &[0x100_0001, 10, 0, 1, 1, 0, 255, 50, 0, 100, 0, 0, 0, 10, 20],
    );
    let commands = [show_at_x(11, 0), delayed, show_at_x(15, 7)];
    let world = world_ticked(&commands, 30);
    assert_eq!(world.pictures.get(11).map(|p| p.look.x), Some(50));
    assert_eq!(world.pictures.get(15).map(|p| p.look.x), Some(7));
}
