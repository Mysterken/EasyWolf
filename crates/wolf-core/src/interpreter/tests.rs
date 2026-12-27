//! Unit tests of the `interpreter` module.

use super::*;
use crate::audio::BgmChange;
use crate::screen::{MapZoom, ScreenTone};
use crate::system_info::{SYSTEM_SCREEN_HEIGHT, SYSTEM_SCREEN_WIDTH};
use crate::test_support::command;
use pretty_assertions::assert_eq;
use std::rc::Rc;
use wolf_parsers::WolfString;

const SCOPE: EventScope = EventScope {
    map_id: 1,
    event_id: 7,
};
const NONE: ControlInput = ControlInput::NONE;

#[test]
fn angle_assignments_work_in_the_database_and_information_commands() {
    assert_eq!(assign(12, 0, 9), Some(3000));
    assert_eq!(assign(9, 1, 0), Some(0));
    assert_eq!(assign(9, -1, 0), Some(1800));
    assert_eq!(assign(13, 1, 0), None);
    assert_eq!(assign_variable(11, 0, 1800), Some(-1000));
    assert_eq!(assign_variable(13, 0, 0), None);
}

fn v(world: &EventWorld, n: i32) -> i32 {
    world.variables.get_int(SCOPE, 2_000_000 + n)
}

/// Runs `commands` without input until they complete; returns the world.
fn run_to_end(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    for _ in 0..1_000 {
        if interpreter.resume(&NONE, &mut world) == Some(InterpreterSignal::Completed) {
            return world;
        }
    }
    panic!("event did not finish");
}

#[test]
fn route_targets_minus_3_to_minus_7_name_the_followers() {
    // Game.exe: `-3` is follower 0, `-7` follower 4, `-8`
    // nothing.
    let running = EventScope {
        map_id: 1,
        event_id: 4,
    };
    for (id, follower) in [(-3, 0), (-4, 1), (-5, 2), (-6, 3), (-7, 4)] {
        assert_eq!(
            route_target(id, running),
            Some(RouteTarget::Follower(follower)),
            "{id}"
        );
    }
    assert_eq!(route_target(-8, running), None);
    assert_eq!(route_target(i32::MIN, running), None);
    assert_eq!(route_target(-2, running), Some(RouteTarget::Hero));
}

/// `Save/System.sav` holding `V[0] = 4` and `S[0] = "Slot 4"`; the
/// names of the files read are logged.
struct SystemSav(std::cell::RefCell<Vec<String>>);

impl crate::save::SaveFiles for SystemSav {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.0.borrow_mut().push(file.to_owned());
        let mut data = SaveData::default();
        data.variables.globals.insert(0, 4);
        data.variables.strings.insert(0, "Slot 4".to_owned());
        (file == "Save/System.sav").then(|| data.to_bytes())
    }

    fn write(&self, _file: &str, _bytes: &[u8]) -> bool {
        false
    }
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
fn save_reads_take_numbers_strings_and_slots() {
    let files = Rc::new(SystemSav(std::cell::RefCell::default()));
    let mut world = EventWorld {
        saves: Saves::new(files.clone()),
        ..EventWorld::default()
    };
    world = run_to_end(&last_used_slot(), world);
    assert_eq!(world.variables.get_int(SCOPE, 9_000_025), 4);
    // A string destination; slot 2 from `V[1]` reads `SaveData02.sav`,
    // which is missing; with flags bit 0 the variable read is `V[2]`'s
    // value.
    world.variables.set_int(SCOPE, 2_000_001, 2);
    world.variables.set_int(SCOPE, 2_000_002, 1_100_000);
    let commands = [
        command(221, &[3_000_001, 3_000_005, 3_000_000, 0]),
        command(221, &[2_000_030, 2_000_001, 2_000_000, 0]),
        command(221, &[2_000_031, 3_000_005, 2_000_002, 1]),
    ];
    world.variables.set_int(SCOPE, 2_000_030, 99);
    world.variables.set_int(SCOPE, 2_000_031, 99);
    let world = run_to_end(&commands, world);
    assert_eq!(world.variables.string(1), "Slot 4");
    assert_eq!(v(&world, 30), 0);
    assert_eq!(v(&world, 31), 0, "self variables are not read");
    assert_eq!(
        *files.0.borrow(),
        ["Save/System.sav", "Save/System.sav", "Save/SaveData02.sav"]
    );
    assert_eq!(save_path("Save\\\\x.sav".to_owned()), "Save\\x.sav");
}

fn picture(int_args: &[i32], text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(150, int_args)
    }
}

/// Map 3, 20 x 15 tiles: the hero on (7, 11) facing up; event 7 (the
/// running event, [`SCOPE`]) half a tile left of (5, 3) on page 1
/// (trigger 1, range 2 x 0); event 12 on (2, 2) with no page.
fn info_map() -> MapInfo {
    use crate::contact::HalfPoint;
    use crate::map_info::{CharacterInfo, EventInfo};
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

/// Command 210 reads the map event's page from `int_args[1]` (Game.exe
/// reads the second argument after the opcode): event 7's page 0 writes
/// `V[0] = 10`, its page 1 `V[0] = 20`.
#[test]
fn map_event_calls_take_the_page_from_the_second_argument() {
    use crate::native_characters::{EventRecord, MapEventPages, PageRecord};
    let page = |value: i32| PageRecord {
        tile_id: -1,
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
        commands: Arc::new(CommandList::from(vec![command(
            121,
            &[2_000_000, value, 0, 0],
        )])),
        conditions: Default::default(),
    };
    let map = MapInfo {
        pages: MapEventPages(Arc::new(vec![EventRecord {
            id: 7,
            name: String::new(),
            pages: vec![page(10), page(20)],
        }])),
        ..info_map()
    };
    let run = |args: &[i32]| {
        let world = EventWorld {
            map_info: map.clone(),
            ..EventWorld::default()
        };
        v(&run_to_end(&[command(210, args)], world), 0)
    };
    assert_eq!(run(&[-1, 1]), 20, "this event, page 1");
    assert_eq!(run(&[7, 1]), 20, "event 7, page 1");
    assert_eq!(run(&[-1, 0]), 10, "this event, page 0");
    assert_eq!(run(&[7]), 10, "page 0 when left out");
    assert_eq!(run(&[7, 0, 1]), 10, "int_args[2] is not the page");
}

/// A negative page index of command 210 calls the page the event shows now: page 1 while
/// its condition (V[5] == 1) holds, page 0 otherwise, and nothing when no page is in force.
#[test]
fn map_event_calls_with_a_negative_page_take_the_active_page() {
    use crate::native_characters::{EventRecord, MapEventPages, PageConditions, PageRecord};
    let page = |value: i32, conditions: PageConditions| PageRecord {
        tile_id: -1,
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
        commands: Arc::new(CommandList::from(vec![command(
            121,
            &[2_000_000, value, 0, 0],
        )])),
        conditions,
    };
    let when_v5_is_1 = PageConditions {
        operators: [0x21, 0, 0, 0],
        variables: [2_000_005, 0, 0, 0],
        values: [1, 0, 0, 0],
    };
    let run = |pages: Vec<PageRecord>, v5: i32| {
        let mut world = EventWorld {
            map_info: MapInfo {
                pages: MapEventPages(Arc::new(vec![EventRecord {
                    id: 7,
                    name: String::new(),
                    pages,
                }])),
                ..info_map()
            },
            ..EventWorld::default()
        };
        world.variables.set_int(
            EventScope {
                map_id: 0,
                event_id: 0,
            },
            2_000_005,
            v5,
        );
        let world = run_to_end(&[command(210, &[7, -1])], world);
        v(&world, 0)
    };
    let both = || vec![page(10, PageConditions::default()), page(20, when_v5_is_1)];
    assert_eq!(run(both(), 1), 20, "page 1 while its condition holds");
    assert_eq!(run(both(), 0), 10, "page 0 once it does not");
    assert_eq!(
        run(vec![page(20, when_v5_is_1)], 0),
        0,
        "no page in force: a no-op"
    );
}

#[test]
fn a_hero_position_write_shows_to_the_character_info_after_it() {
    // A board game writes the hero's tile through a variable and reads it
    // back with command 124 in the same tick.
    let mut world = EventWorld {
        map_info: info_map(),
        ..EventWorld::default()
    };
    world.variables.hero.tile = (7, 11);
    world.variables.hero.position = (14, 22);
    world.variables.hero.drawn_position = (14, 22);
    let commands = [
        command(121, &[2_000_010, 9_180_000, 0, 4]),
        command(121, &[2_000_010, 12, 0, 16]),
        command(124, &[2_000_000, 0x1000, -2, 0]),
        command(124, &[2_000_001, 0x1000, -2, 1]),
        command(124, &[2_000_002, 0x1000, -2, 17]),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&ControlInput::press(InputSnapshot::NONE), &mut world);
    let read = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!((read(0), read(1)), (12, 11), "the hero's tile");
    assert_eq!(read(2), 1, "moving toward the written tile");
}

#[test]
fn info_reads_the_mouse() {
    // A mouse-driven game polls the pointer with source 3 fields
    // 7..=13, 20, 21 and 29.
    let map = MapInfo {
        tile_size: 32,
        ..info_map()
    };
    let read = |i: i32, field| command(124, &[2_000_000 + i, 0x3000, field]);
    let fields = [7, 8, 9, 10, 11, 12, 13, 20, 21, 29];
    let commands: Vec<_> = (0..).zip(fields).map(|(i, field)| read(i, field)).collect();
    let run = |mouse: MouseState| {
        let mut world = EventWorld {
            map_info: map.clone(),
            ..EventWorld::default()
        };
        world.variables.system.insert(SYSTEM_SCREEN_WIDTH, 640);
        world.variables.system.insert(SYSTEM_SCREEN_HEIGHT, 480);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        let input = ControlInput::press(InputSnapshot {
            mouse,
            ..InputSnapshot::NONE
        });
        interpreter.resume(&input, &mut world);
        let values: Vec<i32> = (0..10)
            .map(|i| world.variables.get_int(SCOPE, 2_000_000 + i))
            .collect();
        (
            values,
            interpreter.take_unsupported().len(),
            world.mouse_polled,
        )
    };
    // Over map event 7's tile (4, 3): the buttons, wheel, moves, event, the
    // position and "inside".
    let on_event = MouseState {
        x: 4 * 32 + 5,
        y: 3 * 32 + 5,
        left: true,
        right: false,
        middle: true,
        wheel: -2,
        dx: 6,
        dy: -3,
        inside: true,
    };
    let (values, skipped, polled) = run(on_event);
    // The buttons went down this frame: 2, as Game.exe reads a click.
    assert_eq!(values, [2, 0, 2, -2, 6, -3, 7, 133, 101, 1]);
    assert_eq!((skipped, polled), (0, true));
    // Event 12's tile (2, 2), the hero's tile (7, 11), and a tile of no one.
    let at = |tile: (i32, i32)| MouseState {
        x: tile.0 * 32 + 1,
        y: tile.1 * 32 + 1,
        ..MouseState::NONE
    };
    assert_eq!(run(at((2, 2))).0[6], 12);
    assert_eq!(run(at((7, 11))).0[6], 0);
    assert_eq!(run(at((18, 0))).0[6], -1);
    // Outside the window: the position held to the screen, "inside" 0.
    let (values, ..) = run(MouseState {
        x: 700,
        y: -5,
        ..MouseState::NONE
    });
    assert_eq!((values[7], values[8], values[9]), (639, 0, 0));
    // A read of another field is not a read of the mouse.
    assert!(!reads_mouse_info(&read(0, 14)));
    assert!(reads_mouse_info(&read(0, 29)));
}

#[test]
fn info_reads_the_map_event_count() {
    // Source 3 field 26 counts the map's events, not the highest ID: a map
    // holding events 0 and 23 reads 2.
    use crate::map_info::{CharacterInfo, EventInfo};
    let event = |id| CharacterInfo {
        event: Some(EventInfo {
            id,
            page: Some(0),
            trigger: 0,
            range: (1, 1),
            erased: false,
        }),
        ..CharacterInfo::default()
    };
    let count = |events: Vec<CharacterInfo>| {
        let world = EventWorld {
            map_info: MapInfo {
                events,
                ..info_map()
            },
            ..EventWorld::default()
        };
        v(
            &run_to_end(&[command(124, &[2_000_000, 0x3000, 26])], world),
            0,
        )
    };
    assert_eq!(count(Vec::new()), 0, "no events");
    assert_eq!(count((0..5).map(event).collect()), 5, "events 0..=4");
    assert_eq!(count(vec![event(0), event(23)]), 2, "events 0 and 23");
}

#[test]
fn info_reads_a_click_as_2_and_a_hold_as_1() {
    // Game.exe's fields 7..=9: 2 on the frame the button goes down, 1 while it
    // stays down, 0 up. A game that detects its clicks tests for 2.
    let commands = [command(124, &[2_000_000, 0x3000, 7])];
    let down = MouseState {
        left: true,
        inside: true,
        ..MouseState::NONE
    };
    let up = MouseState {
        inside: true,
        ..MouseState::NONE
    };
    let read = |now: MouseState, before: MouseState| {
        let at = |mouse| InputSnapshot {
            mouse,
            ..InputSnapshot::NONE
        };
        let mut world = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(&ControlInput::between(&at(now), &at(before)), &mut world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    assert_eq!(read(down, up), 2, "the press");
    assert_eq!(read(down, down), 1, "the hold");
    assert_eq!(read(up, down), 0, "the release");
    assert_eq!(read(up, up), 0, "nothing");
}

/// Command 122 on string 1 with `flags` and the literals `strs`.
fn string_op(flags: i32, strs: &[&str]) -> EventCommand {
    EventCommand {
        str_args: strs.iter().map(|&text| WolfString::new(text)).collect(),
        ..command(122, &[3_000_001, flags, 0])
    }
}

#[test]
fn regex_extract_replaces_the_destination_with_the_groups_of_its_text() {
    // The homepage parser's `<br(\d+)`: the number of the tag in string 1.
    let world = run_to_end(
        &[string_op(0, &["<br2>"]), string_op(0x40500, &[r"<br(\d+)"])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "2");
    // Two matches of two groups: four lines, and no match: empty.
    let world = run_to_end(
        &[
            string_op(0, &["a=1,b=2"]),
            string_op(0x40500, &[r"(\w)=(\d)"]),
        ],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "a\n1\nb\n2");
    let world = run_to_end(
        &[string_op(0, &["abc"]), string_op(0x40500, &[r"x(\d)"])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "");
}

#[test]
fn regex_forms_cost_like_a_file_operation_and_are_not_skipped() {
    let mut world = EventWorld::default();
    let commands = [string_op(0, &["abc"]), string_op(0x40500, &[r"(b)"])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(string_operation_cost(&commands[1]), HEAVY_IO_COMMAND_COST);
}

#[test]
fn regex_replace_changes_every_match_and_expands_the_answer() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 7);
    let world = run_to_end(
        &[
            string_op(0, &["a1b22"]),
            string_op(0x40400, &[r"(\d+)", "<$1>"]),
        ],
        world,
    );
    assert_eq!(world.variables.string(1), "a<1>b<22>");
    // The replacement is not expanded, but the answer is: `\v[0]` is 7.
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 7);
    let world = run_to_end(
        &[string_op(0, &["xay"]), string_op(0x40400, &["a", r"\v[0]"])],
        world,
    );
    assert_eq!(world.variables.string(1), "x7y");
}

/// A world whose data is of the adjusted version `version`.
fn world_at(version: i32) -> EventWorld {
    let mut world = EventWorld::default();
    world.map_info.compat = CompatProfile::from_adjusted_version(version, 0xC4);
    world
}

#[test]
fn the_ver_3_50_string_operations_change_nothing_in_older_data() {
    // Cut Source Up To, Regex Replace and Regex Extract came with Ver 3.50, Regex Extract
    // (Single Entry) with Ver 3.671: before, the destination keeps its text.
    let run = |version: i32, flags: i32, strs: &[&str]| {
        let world = run_to_end(
            &[string_op(0, &["a1b2"]), string_op(flags, strs)],
            world_at(version),
        );
        world.variables.string(1).to_owned()
    };
    for (flags, strs) in [
        (0x40400, &[r"(\d)", "#"][..]),
        (0x40500, &[r"(\d)"][..]),
        (0x40600, &[r"(\d)"][..]),
    ] {
        assert_eq!(run(349, flags, strs), "a1b2", "{flags:#x} before 3.50");
        assert_ne!(run(373, flags, strs), "a1b2", "{flags:#x} latest");
    }
    assert_eq!(
        run(366, 0x40600, &[r"(\d)"]),
        "a1b2",
        "single entry before 3.671"
    );
    assert_eq!(run(367, 0x40600, &[r"(\d)"]), "1");
    assert_eq!(run(366, 0x40500, &[r"(\d)"]), "1\n2");
    // Cut Source Up To from S[2].
    let cut = |version: i32| {
        let mut world = world_at(version);
        world.variables.set_string(3_000_002, "k=v");
        let world = run_to_end(&[string_op_from_s2(0x40300, &["", "="])], world);
        (
            world.variables.string(1).to_owned(),
            world.variables.string(2).to_owned(),
        )
    };
    assert_eq!(cut(349), (String::new(), "k=v".to_owned()));
    assert_ne!(cut(350), cut(349));
}

#[test]
fn a_follower_reads_its_own_id_from_character_field_10() {
    // Game.exe reads the character's id field for every resolved character: -3..=-7 for the
    // followers, which the core keeps no other field of.
    let commands: Vec<EventCommand> = (-7..=-3)
        .enumerate()
        .map(|(n, id)| {
            let dest = 2_000_000 + i32::try_from(n).unwrap_or(0);
            command(124, &[dest, 0x1000, id, 10])
        })
        .chain([command(124, &[2_000_010, 0x1000, -3, 0])])
        .collect();
    let world = run_to_end(&commands, EventWorld::default());
    let read = |n| world.variables.get_int(SCOPE, 2_000_000 + n);
    assert_eq!(
        [read(0), read(1), read(2), read(3), read(4)],
        [-7, -6, -5, -4, -3]
    );
    assert_eq!(read(10), -1, "the other fields still read absent");
}

#[test]
fn temp_db_commands_255_and_257_are_unknown_before_ver_3_50() {
    for opcode in [255, 257] {
        let mut world = world_at(349);
        let commands = [command(opcode, &[0, 0, 0, 0, 0])];
        assert_eq!(skipped_running(&mut world, &commands), [(opcode, 0)]);
    }
}

/// Command 122 from the string variable `S[2]` (source 1) into `S[1]`, with `flags` and the
/// literal `strs`.
fn string_op_from_s2(flags: i32, strs: &[&str]) -> EventCommand {
    EventCommand {
        str_args: strs.iter().map(|&text| WolfString::new(text)).collect(),
        ..command(122, &[3_000_001, flags | 1, 3_000_002])
    }
}

#[test]
fn string_assign_literal_reads_crlf_as_line_feed() {
    // Command 122 source 0 runs the literal through the expander, which reads
    // `\r\n` as `\n` (confirmed on v3.691).
    let world = run_to_end(&[string_op(0, &["alpha\r\nbeta"])], EventWorld::default());
    assert_eq!(world.variables.string(1), "alpha\nbeta");
}

#[test]
fn remove_special_characters_keeps_text_ruby_bases_and_line_breaks() {
    // Colors, icons, alignment tags and the ruby's reading go; the ruby's base and
    // the text stay. The literal source reads `\r\n` as `\n` first.
    let source = "\\c[2]Red\\c[0] \\i[5]<C>mid<R>\\r[base,reading]!\r\nnext";
    let world = run_to_end(&[string_op(0x40000, &[source])], EventWorld::default());
    assert_eq!(world.variables.string(1), "Red midbase!\nnext");
    // A literal backslash comes out as the compiled escaped-backslash marker.
    let world = run_to_end(
        &[string_op(0x40000, &["a\\\\self[0]"])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "a\u{1}\u{2}\u{1}self[0]");
    // It does not read the destination: the old text is replaced, not appended to.
    let world = run_to_end(
        &[string_op(0, &["old"]), string_op(0x40000, &["new"])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "new");
    // The source can be a string variable.
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_002, "\\c[1]blue");
    let world = run_to_end(&[string_op_from_s2(0x40000, &[])], world);
    assert_eq!(world.variables.string(1), "blue");
}

#[test]
fn cut_source_up_to_splits_the_source_at_the_delimiter() {
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_001, "kept");
    world.variables.set_string(3_000_002, "key=value=more");
    let world = run_to_end(&[string_op_from_s2(0x40300, &["", "="])], world);
    assert_eq!(
        world.variables.string(1),
        "key",
        "the head replaces the destination"
    );
    assert_eq!(
        world.variables.string(2),
        "value=more",
        "the tail stays in the source"
    );
    // No delimiter: `<<NotFound>>`, and the source is untouched.
    let mut world = EventWorld::default();
    world.variables.set_string(3_000_002, "no delimiter");
    let world = run_to_end(&[string_op_from_s2(0x40300, &["", "#"])], world);
    assert_eq!(world.variables.string(1), "<<NotFound>>");
    assert_eq!(world.variables.string(2), "no delimiter");
    // A literal source is cut too, and no variable is written back.
    let world = run_to_end(&[string_op(0x40300, &["a,b", ","])], EventWorld::default());
    assert_eq!(world.variables.string(1), "a");
}

#[test]
fn copy_and_cut_first_line_strip_the_carriage_return_of_a_crlf_break() {
    // (flags, source, first line, source left): `0x200` copies, `0x300` also cuts.
    let cases = [
        (0x200, "onEnter\r\nonLeave", "onEnter", "onEnter\r\nonLeave"),
        (0x300, "onEnter\r\nonLeave", "onEnter", "onLeave"),
        (0x200, "onEnter\nonLeave", "onEnter", "onEnter\nonLeave"),
        (0x300, "onEnter\nonLeave", "onEnter", "onLeave"),
        (0x200, "onEnter", "onEnter", "onEnter"),
        (0x300, "onEnter", "onEnter", ""),
        // A lone `\r` is not a line break: it stays, as does one before the last line's end.
        (0x300, "a\rb\r\nc\r", "a\rb", "c\r"),
        (0x300, "last\r", "last\r", ""),
        // An empty first line, with either break.
        (0x300, "\r\nnext", "", "next"),
        (0x300, "\nnext", "", "next"),
    ];
    for (flags, source, line, left) in cases {
        let mut world = EventWorld::default();
        world.variables.set_string(3_000_001, "old");
        world.variables.set_string(3_000_002, source);
        let world = run_to_end(&[string_op_from_s2(flags, &[])], world);
        assert_eq!(world.variables.string(1), line, "{flags:#x} {source:?}");
        assert_eq!(
            world.variables.string(2),
            left,
            "{flags:#x} {source:?} left"
        );
    }
    // A literal source gives the same line.
    let world = run_to_end(
        &[string_op(0x300, &["onClick\r\nonUpdate"])],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "onClick");
}

#[test]
fn regex_extract_one_takes_only_the_first_group_of_the_first_match() {
    let world = run_to_end(
        &[
            string_op(0, &["a=1,b=2"]),
            string_op(0x40600, &[r"(\w)=(\d)"]),
        ],
        EventWorld::default(),
    );
    assert_eq!(world.variables.string(1), "a");
    // No match, and a pattern without a group: empty.
    for pattern in [r"x(\d)", r"b"] {
        let world = run_to_end(
            &[string_op(0, &["abc"]), string_op(0x40600, &[pattern])],
            EventWorld::default(),
        );
        assert_eq!(world.variables.string(1), "", "{pattern}");
    }
    // Charged like the other regex forms and not skipped.
    let mut world = EventWorld::default();
    let commands = [string_op(0, &["abc"]), string_op(0x40600, &[r"(b)"])];
    assert_eq!(skipped_running(&mut world, &commands), []);
    assert_eq!(string_operation_cost(&commands[1]), HEAVY_IO_COMMAND_COST);
}

#[test]
fn map_effects_of_another_type_than_the_zoom_are_accepted_and_change_nothing() {
    let mut world = EventWorld::default();
    // Type 0 (the zoom) and the other types, `0xA2` = type 10, `0xC2` = 12, `0x102` = 16.
    let commands: Vec<_> = [0x02, 0xA2, 0xC2, 0x102]
        .into_iter()
        .map(|header| command(290, &[header, 0, 0, 0, 160, 120, 100]))
        .collect();
    assert_eq!(skipped_running(&mut world, &commands), []);
    // The screen target's other types stay accepted; an unknown target is still skipped.
    assert_eq!(
        skipped_running(&mut world, &[command(290, &[0x0D, 0, 0, 0, 0, 0, 0])]),
        [(290, 0)]
    );
}

/// Runs `commands` in `SCOPE` to the end; returns the skipped
/// commands' `(opcode, index)`.
fn skipped_running(world: &mut EventWorld, commands: &[EventCommand]) -> Vec<(u32, usize)> {
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, commands);
    while interpreter.resume(&NONE, world) != Some(InterpreterSignal::Completed) {}
    interpreter
        .take_unsupported()
        .iter()
        .map(|c| (c.opcode, c.index))
        .collect()
}

#[test]
fn extended_picture_effect_kinds_are_accepted() {
    let mut world = EventWorld::default();
    let show = picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x");
    // The UTF-8 3.x game: kinds 16 (Map 1 event 36), 14 (CE 400) and 21 (Map 136),
    // and the others of 11..=27.
    let mut commands = vec![show];
    commands.extend((11..=27).map(|kind| command(290, &[kind << 4, 0, 1, 1, 255, 0, 0])));
    assert_eq!(skipped_running(&mut world, &commands), []);
    let mut found = |kind: i32| {
        let command = command(290, &[kind << 4, 3, 1, 1, 255, 0, 0]);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut CommonSelves::default(),
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
            party: &mut world.party,
            trace: None,
        };
        effect_command(&command, &scope, 1).map(|picture| picture.action)
    };
    assert_eq!(
        found(16),
        Some(PictureAction::Effect(PictureEffect::IdCopy {
            source: 255,
            remove_source: true,
        }))
    );
    assert_eq!(
        found(15),
        Some(PictureAction::Effect(PictureEffect::IdCopy {
            source: 255,
            remove_source: false,
        }))
    );
    assert_eq!(
        found(14),
        Some(PictureAction::Effect(PictureEffect::RelOpacity {
            opacity: 255,
            duration: 3,
        }))
    );
    assert_eq!(
        found(11),
        Some(PictureAction::Effect(PictureEffect::RelPos {
            x: 255,
            y: 0,
            duration: 3,
        }))
    );
    assert_eq!(
        found(12),
        Some(PictureAction::Effect(PictureEffect::RelZoom {
            x: 255,
            y: 0,
            duration: 3,
        }))
    );
    assert_eq!(
        found(13),
        Some(PictureAction::Effect(PictureEffect::RelAngle {
            angle: 255,
            duration: 3,
        }))
    );
    assert_eq!(
        found(25),
        Some(PictureAction::Effect(PictureEffect::ResetEffects))
    );
    assert_eq!(
        found(17),
        Some(PictureAction::Effect(PictureEffect::Extended {
            kind: 17,
            value: 255,
            duration: 3,
        }))
    );
    assert_eq!(
        found(21),
        Some(PictureAction::Effect(PictureEffect::Filter(
            // p1 255 wraps to -105 degrees.
            crate::picture_effect::PictureFilter::HsbRelative {
                hue: -105,
                saturation: 0,
                brightness: 0,
            }
        )))
    );
    assert_eq!(
        found(27),
        Some(PictureAction::Effect(PictureEffect::ResetFilters))
    );
    assert!(found(29).is_none());
}

#[test]
fn video_control_picture_effects_read_their_value_from_the_first_parameter() {
    let mut world = EventWorld::default();
    let mut found = |header: i32, p1: i32| {
        let command = command(290, &[header, 3, 1, 1, p1, 7, 9]);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut CommonSelves::default(),
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
            party: &mut world.party,
            trace: None,
        };
        effect_command(&command, &scope, 1).map(|picture| picture.action)
    };
    assert_eq!(
        found(288, 150),
        Some(PictureAction::Effect(PictureEffect::VideoSpeed(150)))
    );
    assert_eq!(
        found(288, 0),
        Some(PictureAction::Effect(PictureEffect::VideoSpeed(0)))
    );
    assert_eq!(
        found(304, 2500),
        Some(PictureAction::Effect(PictureEffect::VideoSeek(2500)))
    );
    assert_eq!(
        found(320, 80),
        Some(PictureAction::Effect(PictureEffect::VideoVolume(80)))
    );
    // Type 17 stays understood and unmodelled.
    assert_eq!(
        found(272, 5),
        Some(PictureAction::Effect(PictureEffect::Extended {
            kind: 17,
            value: 5,
            duration: 3,
        }))
    );
}

#[test]
fn scope_reads_and_writes_another_common_events_self_variables() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    // Running CE 217, as the Title's line 69 does.
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: Some(217),
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut Party::default(),
        trace: None,
    };
    // CE 218's string slot 5 is unwritten: the empty string.
    assert_eq!(scope.get_string(15_021_805), Some(String::new()));
    assert!(scope.set_string(15_021_805, "Title"));
    assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
    // Numbers and strings do not cross: a string slot is no number, a
    // number slot no string.
    assert_eq!(scope.get_int(15_021_805), 0);
    assert!(!scope.set_int(15_021_805, 4));
    assert!(!scope.set_string(15_025_103, "x"));
    assert_eq!(scope.get_string(15_025_103), None);
    // CE 251's slot 3.
    assert!(scope.set_int(15_025_103, 42));
    assert_eq!(scope.get_int(15_025_103), 42);
    // The running event's own set is separate (`1_600_000 + n`).
    assert_eq!(scope.get_int(1_600_003), 0);
    assert!(scope.set_int(1_600_003, 9));
    assert_eq!(scope.get_int(1_600_003), 9);
    assert_eq!(scope.get_int(15_021_703), 9);
    // The event reference names the same set as the relative one.
    assert_eq!(scope.get_int(15_021_703), scope.get_int(1_600_003));
    assert_eq!(selves.get(218).map(|c| c.string(5)), Some("Title"));
    assert_eq!(selves.int(251, 3), 42);
    assert_eq!(selves.int(217, 3), 9);
    // A map event has no set of its own, but still reaches others'.
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut Party::default(),
        trace: None,
    };
    assert_eq!(scope.get_int(1_600_003), 0);
    assert!(!scope.set_int(1_600_003, 1));
    assert_eq!(scope.get_int(15_025_103), 42);
    assert_eq!(scope.get_string(15_021_805).as_deref(), Some("Title"));
}

#[test]
fn scope_expands_xy_array_codes_from_the_numbered_and_named_arrays() {
    use crate::xy_array::XyTarget;
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let numbered = XyTarget::Numeric(3);
    let named = XyTarget::Named("Route".to_owned());
    dbs.xy_arrays.array_mut(&numbered).set(2, 0, 11);
    dbs.xy_arrays.array_mut(&numbered).set(2, 1, -4);
    dbs.xy_arrays.array_mut(&named).set(0, 0, 5);
    let scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut Party::default(),
        trace: None,
    };
    let value = |name: &str, arg: &str| scope.value(name, arg);
    assert_eq!(value("xy", "3:2:0").as_deref(), Some("11"));
    assert_eq!(value("xy", "3:2:1").as_deref(), Some("-4"));
    // A cell never written reads 0, so does an array never made.
    assert_eq!(value("xy", "3:2:2").as_deref(), Some("0"));
    assert_eq!(value("xy", "9:0:0").as_deref(), Some("0"));
    // Without a row the whole column comes, one row to a line.
    assert_eq!(value("xy", "3:2").as_deref(), Some("11\n-4"));
    assert_eq!(value("xy", "3:7").as_deref(), Some(""));
    // The named store is its own namespace.
    assert_eq!(value("xyN", "Route:0:0").as_deref(), Some("5"));
    assert_eq!(value("xyN", "3:2:0").as_deref(), Some("0"));
    assert_eq!(value("xyN", "Route:0").as_deref(), Some("5"));
    // With the array alone, the matrix: columns by tabs, rows by lines.
    assert_eq!(value("xy", "3").as_deref(), Some("0\t0\t11\n0\t0\t-4"));
    assert_eq!(value("xyN", "Route").as_deref(), Some("5"));
    assert_eq!(value("xy", "9").as_deref(), Some(""), "never made");
    // Malformed arguments stay as written.
    assert_eq!(value("xy", "a"), None);
    assert_eq!(value("xy", "a:b:c"), None);
    assert_eq!(value("xy", "3:1:2:3"), None);
    // Through the text expander, beside other codes.
    assert_eq!(
        expand_values(r"\xy[3:2:0]/\xyN[Route:0:0]", |n, a| scope.value(n, a)),
        "11/5"
    );
}

#[test]
fn scope_reads_a_random_reference_and_refuses_to_write_it() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut Party::default(),
        trace: None,
    };
    assert_eq!(scope.get_int(8_000_000), 0);
    assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
    assert!(!scope.set_int(8_000_003, 9));
    assert!((0..200).all(|_| (0..=3).contains(&scope.get_int(8_000_003))));
}

#[test]
fn system_strings_10_to_15_read_and_write_the_party_graphics() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let mut party = Party::default();
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut party,
        trace: None,
    };
    for n in 10..=15 {
        let raw = 9_900_000 + n;
        assert_eq!(scope.get_string(raw), Some(String::new()), "SysStr[{n}]");
        assert!(scope.set_string(raw, &format!("chara{n}")));
        assert_eq!(scope.get_string(raw), Some(format!("chara{n}")));
        assert_eq!(
            scope.value("sysS", &n.to_string()),
            Some(format!("chara{n}"))
        );
    }
    // Empty string clears the slot.
    assert!(scope.set_string(9_900_012, ""));
    assert_eq!(scope.get_string(9_900_012), Some(String::new()));
    // The neighbours are read-only system strings: the write is refused and nothing changes,
    // and the party is not touched.
    assert!(!scope.set_string(9_900_009, "plain"));
    assert!(!scope.set_string(9_900_016, "plain"));
    assert_eq!(scope.get_string(9_900_009).as_deref(), Some(""));
    assert_eq!(scope.get_string(9_900_016).as_deref(), Some(""));
    assert_eq!(party.sprite(0), "chara10");
    assert_eq!(party.sprite(1), "chara11");
    assert_eq!(party.sprite(2), "");
    assert_eq!(party.sprite(5), "chara15");
}

#[test]
fn system_string_10_expands_in_text_and_follows_the_party() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let mut party = Party::from_sprites([
        "hero.png".to_owned(),
        "friend.png".to_owned(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    ]);
    let scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut party,
        trace: None,
    };
    assert_eq!(scope.value("sysS", "10").as_deref(), Some("hero.png"));
    assert_eq!(scope.value("sysS", "11").as_deref(), Some("friend.png"));
    assert_eq!(scope.value("sysS", "12").as_deref(), Some(""));
    assert_eq!(
        expand_values(r"\sysS[10]/\sysS[11]", |n, a| scope.value(n, a)),
        "hero.png/friend.png"
    );
}

#[test]
fn party_system_strings_strip_parent_steps() {
    let mut vars = VariableStore::new();
    let mut selves = CommonSelves::default();
    let mut dbs = Databases::default();
    let mut party = Party::default();
    let mut scope = Scope {
        vars: &mut vars,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut dbs,
        party: &mut party,
        trace: None,
    };
    for (written, stored) in [
        ("..", ""),
        ("../hero.png", "hero.png"),
        ("..\\hero.png", "hero.png"),
        ("../../a/b.png", "a/b.png"),
        ("a/../b.png", "a/b.png"),
        ("Chara/hero.png", "Chara/hero.png"),
        ("my..file.png", "my..file.png"),
    ] {
        assert!(scope.set_string(9_900_010, written));
        assert_eq!(
            scope.get_string(9_900_010).as_deref(),
            Some(stored),
            "{written}"
        );
    }
}

#[test]
fn command_211_targets() {
    use EventTarget::{CommonEvent, MapEvent};
    // Map events below 500,000; negative IDs name none.
    assert_eq!(event_target(7, None, 10), MapEvent(7));
    assert_eq!(event_target(-1, Some(3), 10), EventTarget::None);
    // Common events by ID, not checked against the list.
    assert_eq!(event_target(500_004, None, 10), CommonEvent(4));
    assert_eq!(event_target(599_999, None, 10), CommonEvent(99_999));
    // Relative: 600100 is the running common event (CE 126 opens the
    // menu with 600101, its next one); clamped into the list.
    assert_eq!(event_target(600_101, Some(126), 200), CommonEvent(127));
    assert_eq!(event_target(600_100, Some(126), 200), CommonEvent(126));
    assert_eq!(event_target(600_000, Some(5), 200), CommonEvent(0));
    assert_eq!(event_target(600_150, Some(190), 200), CommonEvent(199));
    // Outside a common event the running one is -1.
    assert_eq!(event_target(600_101, None, 200), CommonEvent(0));
    assert_eq!(event_target(600_103, None, 200), CommonEvent(2));
    // No common events: the clamp gives -1, and `% 500000` 499999.
    assert_eq!(event_target(600_101, None, 0), CommonEvent(499_999));
    assert_eq!(event_target(i32::MAX, Some(1), 3), CommonEvent(2));
}

#[test]
fn a_loaded_save_resumes_its_music_at_the_levels_it_held() {
    let databases = Databases::new(None, None, None);
    let mut data = SaveData {
        bgm_file: "BGM/Town.mid".into(),
        ..SaveData::default()
    };
    let play = |volume, pitch, pan| BgmChange::Play {
        file: "BGM/Town.mid".into(),
        volume,
        pitch,
        // Game.exe restarts it with a fade of 20 frames.
        fade: 20,
        start: 0,
        loop_start: 0,
        pan,
    };
    // An engine save holds no levels: the file plays at 100 %.
    assert_eq!(load_music(&data, &databases), play(100, 100, 0));
    // A Game.exe save holds the volume, the pitch and the pan.
    data.bgm_levels = Some(crate::save::BgmLevels {
        volume: 80,
        pitch: 120,
        pan: -30,
    });
    assert_eq!(load_music(&data, &databases), play(80, 120, -30));
    // A pitch of 0, as the Sample and v3 saves hold, plays at 100 %.
    data.bgm_levels = Some(crate::save::BgmLevels {
        volume: 100,
        pitch: 0,
        pan: 0,
    });
    assert_eq!(load_music(&data, &databases), play(100, 100, 0));
    data.bgm_file.clear();
    assert_eq!(load_music(&data, &databases), BgmChange::Stop { fade: 20 });
}

#[test]
fn a_load_without_saved_pictures_clears_the_shown_ones() {
    let mut pictures = Pictures::new();
    pictures.replace([crate::picture::RestoredPicture {
        auto_pattern: None,
        shift: Default::default(),
        id: 3,
        source: PictureSource::File("Picture/title.png".into()),
        pattern: 0,
        look: crate::picture::PictureLook::default(),
        z_order: 0,
        show_order: 0,
        traits: crate::picture::PictureTraits::default(),
    }]);
    assert!(!pictures.is_empty());
    // A save whose tail does not decode holds no picture table; the
    // title's pictures must not outlive the load.
    let data = SaveData {
        pictures: None,
        ..SaveData::default()
    };
    restore_save(
        data,
        0,
        &mut VariableStore::new(),
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::new(None, None, None),
        &mut pictures,
        &mut ScreenTone::default(),
        &mut MapZoom::default(),
    );
    assert!(pictures.is_empty());
}

#[test]
fn a_load_restores_the_saved_screen_tone_and_keeps_the_shown_one_without() {
    let mut tone = ScreenTone::default();
    tone.change([50, 50, 80], 0);
    tone.tick();
    tone.tick();
    let mut shown = ScreenTone::default();
    let restore = |data: SaveData, shown: &mut ScreenTone| {
        restore_save(
            data,
            0,
            &mut VariableStore::new(),
            &mut CommonSelves::default(),
            &mut Party::default(),
            &mut Databases::new(None, None, None),
            &mut Pictures::new(),
            shown,
            &mut MapZoom::default(),
        );
    };
    let saved = SaveData {
        screen_tone: Some(tone),
        ..SaveData::default()
    };
    restore(saved, &mut shown);
    assert_eq!(shown.offsets(), [-127, -127, -51]);
    restore(SaveData::default(), &mut shown);
    assert_eq!(shown, tone);
}

#[test]
fn a_load_restores_the_saved_map_zoom_and_keeps_the_shown_one_without() {
    let mut zoom = MapZoom::default();
    zoom.change(160, 120, 150, 30);
    zoom.tick();
    let mut shown = MapZoom::default();
    let restore = |data: SaveData, shown: &mut MapZoom| {
        restore_save(
            data,
            0,
            &mut VariableStore::new(),
            &mut CommonSelves::default(),
            &mut Party::default(),
            &mut Databases::new(None, None, None),
            &mut Pictures::new(),
            &mut ScreenTone::default(),
            shown,
        );
    };
    let saved = SaveData {
        map_zoom: Some(zoom),
        ..SaveData::default()
    };
    restore(saved, &mut shown);
    assert_eq!(shown, zoom);
    assert!(!shown.is_neutral());
    restore(SaveData::default(), &mut shown);
    assert_eq!(shown, zoom, "a save without a zoom keeps the shown one");
}

#[test]
fn a_load_keeps_the_system_variables_the_save_does_not_hold() {
    // The v2.0 game's game over: CE 37 set variable 8 (Base Font Size) at start-up and the
    // `0x7D` layout's system record gives no variable back, so CONTINUE's load must not
    // zero it (message and choice windows then draw at size 0).
    let mut data = SaveData::default();
    data.variables.system.insert(0, 5);
    data.variables.system.insert(84, 9);
    // A save made before the date variables were kept holds 0 there.
    data.variables.system.insert(77, 0);
    let mut vars = VariableStore::default();
    for (n, value) in [(0, 1), (8, 20), (23, 6), (77, 2026), (84, 2), (125, 4)] {
        vars.system.insert(n, value);
    }
    restore_save(
        data,
        3,
        &mut vars,
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::default(),
        &mut Pictures::default(),
        &mut ScreenTone::default(),
        &mut MapZoom::default(),
    );
    let system = |n: u32| vars.system.get(&n).copied();
    assert_eq!(system(0), Some(5), "the save's own value wins");
    assert_eq!(system(8), Some(20), "base font size stays");
    assert_eq!(system(23), Some(6), "ruby font size stays");
    assert_eq!(system(125), Some(4), "font thickness stays");
    assert_eq!(system(84), Some(2), "a read-only variable is the host's");
    assert_eq!(
        system(77),
        Some(2026),
        "the date is the clock's, not the save's"
    );
    assert_eq!(system(SYSTEM_SAVE_READ_CHECK), Some(1), "marked as loaded");
    assert_eq!(system(SYSTEM_CURRENT_SAVE), Some(3), "the slot loaded");
}

#[test]
fn a_load_keeps_what_a_written_minus_one_resolves_to() {
    let mut vars = VariableStore::new();
    crate::SystemInfo {
        screen_width: 640,
        screen_height: 480,
        resolution_multiplier: 1,
        legacy_windows: false,
        short_settings: false,
        ..crate::SystemInfo::default()
    }
    .apply_window_defaults(&mut vars);
    restore_save(
        SaveData::default(),
        0,
        &mut vars,
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::default(),
        &mut Pictures::default(),
        &mut ScreenTone::default(),
        &mut MapZoom::default(),
    );
    let scope = EventScope {
        map_id: 0,
        event_id: 0,
    };
    let written = [9_000_001, 9_000_002, 9_000_003, 9_000_004].map(|raw| {
        assert!(vars.set_int(scope, raw, -1));
        vars.get_int(scope, raw)
    });
    assert_eq!(written, [16, 304, 320, 96]);
}

/// Game.exe's "Cut First Character" takes a whole marker of the compiled message text
/// (`01 02 0f` is `\!`) as one character: the game's message window scans its text with it
/// and stops at each pause.
#[test]
fn cut_first_character_takes_a_whole_marker() {
    const TEXT: i32 = 3_000_000;
    const FIRST: i32 = 3_000_001;
    let mut world = EventWorld::default();
    world
        .variables
        .set_string(TEXT, "a\u{1}\u{2}\u{f}\u{3053}b");
    let cut = [command(122, &[FIRST, 0x401, TEXT])];
    let mut seen = Vec::new();
    for _ in 0..4 {
        world = run_to_end(&cut, world);
        seen.push(world.variables.string(1).to_owned());
    }
    assert_eq!(seen, ["a", "\u{1}\u{2}\u{f}", "\u{3053}", "b"]);
    // A lone marker byte at the end of the text is itself.
    world.variables.set_string(TEXT, "\u{1}");
    world = run_to_end(&cut, world);
    assert_eq!(world.variables.string(1), "\u{1}");
}

// --- Command 213 (Jump to Label): the per-frame cache of resolved jumps ---

fn named(opcode: u32, depth: u8, name: &str) -> EventCommand {
    EventCommand {
        branch_depth: depth,
        str_args: vec![WolfString::new(name)],
        ..command(opcode, &[])
    }
}

fn deep(opcode: u32, depth: u8, args: &[i32]) -> EventCommand {
    EventCommand {
        branch_depth: depth,
        ..command(opcode, args)
    }
}

/// A list whose jumps leave loops, enter one, cross none, find no label or find a label twice.
fn jumping_list() -> Vec<EventCommand> {
    vec![
        named(212, 0, "start"),   // 0
        deep(170, 0, &[]),        // 1: forever
        named(212, 1, "inner"),   // 2
        deep(179, 1, &[3]),       // 3: counted
        named(213, 2, "start"),   // 4: leaves both loops
        named(213, 2, "inner"),   // 5: leaves the counted loop only
        named(213, 2, "after"),   // 6: leaves both, forward
        deep(498, 1, &[]),        // 7
        deep(498, 0, &[]),        // 8
        named(212, 0, "after"),   // 9
        named(213, 0, "missing"), // 10: no label
        named(213, 0, "inner"),   // 11: enters the forever loop
        named(213, 0, "start"),   // 12: no loop on either side
        named(212, 0, "after"),   // 13: a second label of the same name
        named(213, 0, "after"),   // 14: the first one wins
    ]
}

/// The loops a frame at `at` is inside, outermost first, as the interpreter had pushed them.
fn loops_around(commands: &CommandList, at: usize) -> Vec<OpenLoop> {
    commands
        .iter()
        .enumerate()
        .filter_map(|(opener, command)| {
            let remaining = match command.command_type {
                OPCODE_LOOP => None,
                OPCODE_LOOP_COUNT => Some(2),
                _ => return None,
            };
            let end = loop_end(commands, opener)?;
            (opener < at && at < end).then_some(OpenLoop {
                opener,
                end,
                remaining,
            })
        })
        .collect()
}

#[test]
fn a_cached_jump_does_what_the_scan_of_the_list_does() {
    let commands = Arc::new(CommandList::from(jumping_list()));
    let mut world = EventWorld::default();
    let mut selves = CommonSelves::default();
    for at in (0..commands.len()).filter(|&at| commands[at].command_type == OPCODE_JUMP_TO_LABEL) {
        let start = |frame: &mut Frame| {
            frame.pc = at + 1;
            frame.loops = loops_around(&commands, at);
        };
        // The way the jump was resolved before the cache: a scan of the list every time.
        let mut expected = Frame::new(Arc::clone(&commands), FrameSource::Synthetic);
        start(&mut expected);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
            party: &mut world.party,
            trace: None,
        };
        if let Some(target) = find_label(&commands[at], &commands, &scope) {
            jump_to_label(&mut expected, at, target);
        }
        // The first run fills the cache, the second reads it.
        let mut frame = Frame::new(Arc::clone(&commands), FrameSource::Synthetic);
        for run in 0..3 {
            start(&mut frame);
            run_jump(&mut frame, at, &commands[at], &scope);
            assert_eq!(frame.pc, expected.pc, "jump {at}, run {run}");
            assert_eq!(frame.loops, expected.loops, "jump {at}, run {run}");
        }
        assert!(
            matches!(frame.jumps.0.get(&at), Some(CachedJump::Static(_))),
            "jump {at} is cached"
        );
    }
}

#[test]
fn jumps_among_plain_labels_are_resolved_once() {
    let commands = Arc::new(CommandList::from(jumping_list()));
    let mut world = EventWorld::default();
    let mut selves = CommonSelves::default();
    let scope = Scope {
        vars: &mut world.variables,
        common_selves: &mut selves,
        current_common_event: None,
        event: SCOPE,
        dbs: &mut world.databases,
        party: &mut world.party,
        trace: None,
    };
    let mut frame = Frame::new(Arc::clone(&commands), FrameSource::Synthetic);
    run_jump(&mut frame, 14, &commands[14], &scope);
    // The first label named "after" (the command after it), not the second.
    assert_eq!(frame.pc, 10);
    assert_eq!(frame.jumps.0.len(), 1);
    // No label: a silent no-op, remembered as such.
    frame.pc = 11;
    run_jump(&mut frame, 10, &commands[10], &scope);
    assert_eq!(frame.pc, 11);
    assert_eq!(frame.jumps.0.get(&10), Some(&CachedJump::Static(None)));
    // Frames are equal whatever they have cached.
    assert_eq!(frame, {
        let mut other = frame.clone();
        other.jumps = JumpCache::default();
        other
    });
}

#[test]
fn a_label_name_with_a_value_code_is_resolved_on_every_jump() {
    let commands = Arc::new(CommandList::from(vec![
        named(212, 0, "Spot 1"),
        named(212, 0, "Spot 2"),
        named(213, 0, "Spot \\v[1]"),
    ]));
    let mut world = EventWorld::default();
    let mut selves = CommonSelves::default();
    let mut frame = Frame::new(Arc::clone(&commands), FrameSource::Synthetic);
    for (value, target) in [(1, 1), (2, 2), (1, 1), (7, 1)] {
        world.variables.globals.insert(1, value);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
            party: &mut world.party,
            trace: None,
        };
        frame.pc = 3;
        run_jump(&mut frame, 2, &commands[2], &scope);
        // "Spot 7" names no label: the jump does nothing.
        let expected = if value == 7 { 3 } else { target };
        assert_eq!(frame.pc, expected, "V[1] = {value}");
    }
    assert_eq!(frame.jumps.0.get(&2), Some(&CachedJump::Dynamic));
}

#[test]
fn a_dynamic_label_anywhere_in_the_list_keeps_every_jump_uncached() {
    // The jump "1" is plain text, but the label before the plain "1" is "\v[1]": it is the first
    // of that name while V[1] is 1, and not otherwise.
    let commands = Arc::new(CommandList::from(vec![
        named(212, 0, "\\v[1]"),
        named(212, 0, "1"),
        named(213, 0, "1"),
    ]));
    let mut world = EventWorld::default();
    let mut selves = CommonSelves::default();
    let mut frame = Frame::new(Arc::clone(&commands), FrameSource::Synthetic);
    // The command after the label that is found.
    for (value, target) in [(1, 1), (2, 2), (1, 1)] {
        world.variables.globals.insert(1, value);
        let scope = Scope {
            vars: &mut world.variables,
            common_selves: &mut selves,
            current_common_event: None,
            event: SCOPE,
            dbs: &mut world.databases,
            party: &mut world.party,
            trace: None,
        };
        frame.pc = 3;
        run_jump(&mut frame, 2, &commands[2], &scope);
        assert_eq!(frame.pc, target, "V[1] = {value}");
    }
    assert_eq!(frame.jumps.0.get(&2), Some(&CachedJump::Dynamic));
}

#[test]
fn cut_operations_treat_an_empty_needle_as_not_found() {
    let cut = |op, current: &str, source: &str, replacement: &str| {
        opcodes_string::string_result(op, current.to_owned(), source.to_owned(), replacement)
    };
    let not_found = (STRING_NOT_FOUND.to_owned(), None);
    assert_eq!(cut(STRING_CUT_UP_TO, "abc", "", ""), not_found);
    assert_eq!(cut(STRING_CUT_AFTER, "abc", "", ""), not_found);
    assert_eq!(cut(STRING_CUT_SOURCE_UP_TO, "", "abc", ""), not_found);
    // A non-empty needle still cuts.
    assert_eq!(
        cut(STRING_CUT_UP_TO, "abc", "b", ""),
        ("a".to_owned(), None)
    );
    assert_eq!(
        cut(STRING_CUT_AFTER, "abc", "b", ""),
        ("c".to_owned(), None)
    );
    assert_eq!(
        cut(STRING_CUT_SOURCE_UP_TO, "", "abc", "b"),
        ("a".to_owned(), Some("c".to_owned()))
    );
}

/// Every image is 64 x 32.
struct BoxMetrics;

impl crate::picture::PictureMetrics for BoxMetrics {
    fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
        Some((64, 32))
    }

    fn text_size(&self, _text: &crate::text_codes::ExpandedText) -> (u32, u32) {
        (0, 0)
    }
}

#[test]
fn info_reads_the_topmost_picture_at_a_screen_pixel() {
    use crate::picture::{NO_PICTURE_AT, PictureAction, PictureChange, PictureCommand};
    use crate::picture_effect::PictureEffect;
    let command_for = |id: i32, action| PictureCommand {
        ids: (id, id),
        delay: 0,
        action,
    };
    let mut world = EventWorld {
        metrics: crate::picture::Metrics::new(Rc::new(BoxMetrics)),
        ..EventWorld::default()
    };
    for id in 1..=2 {
        world.pictures.apply_measured(
            command_for(
                id,
                PictureAction::Show {
                    source: PictureSource::File("Picture/A.png".into()),
                    change: PictureChange {
                        x: Some(100),
                        y: Some(50),
                        ..PictureChange::default()
                    },
                },
            ),
            world.metrics.get(),
        );
    }
    // Picture 1 draws above picture 2.
    world.pictures.apply(command_for(
        1,
        PictureAction::Effect(PictureEffect::ZOrder(3)),
    ));
    // The point is read through two variables.
    world.variables.set_int(SCOPE, 2_000_100, 110);
    world.variables.set_int(SCOPE, 2_000_101, 60);
    let header = |sub_mode: i32, flags: i32| 0x2000 | (sub_mode << 16) | flags;
    let read = |world: &mut EventWorld, sub_mode: i32, flags: i32, x: i32, y: i32| {
        let commands = [command(124, &[2_000_000, header(sub_mode, flags), x, y])];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(&ControlInput::press(InputSnapshot::NONE), world);
        world.variables.get_int(SCOPE, 2_000_000)
    };
    // By Z order: 1; by ID: 2; the half-unit flag does not halve the pixels.
    assert_eq!(read(&mut world, 0x9c, 0, 2_000_100, 2_000_101), 1);
    assert_eq!(read(&mut world, 0x9d, 0, 2_000_100, 2_000_101), 2);
    assert_eq!(read(&mut world, 0x9c, 0x20, 2_000_100, 2_000_101), 1);
    assert_eq!(read(&mut world, 0x9d, 0x20, 2_000_100, 2_000_101), 2);
    // Halved, (110, 60) would be (55, 30): a miss; as pixels it hits.
    assert_eq!(read(&mut world, 0x9d, 0x20, 110, 60), 2);
    assert_eq!(read(&mut world, 0x9c, 0, 0, 0), NO_PICTURE_AT);
    // An erased picture is not hit.
    world
        .pictures
        .apply(command_for(1, PictureAction::Erase { duration: 0 }));
    assert_eq!(read(&mut world, 0x9c, 0, 110, 60), 2);
    world
        .pictures
        .apply(command_for(2, PictureAction::Erase { duration: 0 }));
    assert_eq!(read(&mut world, 0x9d, 0, 110, 60), NO_PICTURE_AT);
}

/// The variable after command 124 reads the topmost picture at pixel (110, 60), by Z order
/// (`0x9c`) and by ID (`0x9d`), in data of version `version` with one picture there.
fn picture_at_pixel_reads(version: i32) -> [i32; 2] {
    let mut world = world_at(version);
    world.metrics = crate::picture::Metrics::new(Rc::new(BoxMetrics));
    // A text picture would measure nothing: show an image.
    world.pictures.apply_measured(
        crate::picture::PictureCommand {
            ids: (3, 3),
            delay: 0,
            action: PictureAction::Show {
                source: PictureSource::File("Picture/A.png".into()),
                change: crate::picture::PictureChange {
                    x: Some(100),
                    y: Some(50),
                    ..Default::default()
                },
            },
        },
        world.metrics.get(),
    );
    [0x9c, 0x9d].map(|sub_mode| {
        world.variables.set_int(SCOPE, 2_000_000, 77);
        let header = 0x2000 | (sub_mode << 16);
        let commands = [command(124, &[2_000_000, header, 110, 60])];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(&ControlInput::press(InputSnapshot::NONE), &mut world);
        world.variables.get_int(SCOPE, 2_000_000)
    })
}

#[test]
fn info_writes_no_picture_at_a_pixel_before_version_350() {
    assert_eq!(picture_at_pixel_reads(334), [77, 77]);
}

#[test]
fn info_reads_the_picture_at_a_pixel_from_version_350() {
    assert_eq!(picture_at_pixel_reads(369), [3, 3]);
}

/// A dropped item: shown linked to the map scroll, then bobbed by a relative Move whose header
/// has no link bit. It stays on the map (a version 329 game, scrolled to (64, 32)).
#[test]
fn a_relative_move_keeps_a_dropped_item_on_the_map() {
    let show = [0x0200_1000, 7, 0, 1, 1, 0, 255, 100, 120, 100, 0];
    let bob = [
        0x0041_0F01,
        7,
        0,
        0,
        0,
        -1_000_000,
        -1_000_000,
        0,
        -2,
        -1_000_000,
        -1_000_000,
    ];
    for (version, linked) in [(329, true), (300, false)] {
        let mut world = EventWorld::default();
        world.map_info.compat = CompatProfile::from_adjusted_version(version, 0xC3);
        world.pictures.set_camera((64, 32));
        let commands = [picture(&show, "drop.png"), picture(&bob, "")];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &commands);
        interpreter.resume(&ControlInput::press(InputSnapshot::NONE), &mut world);
        let shown = world.pictures.get(7).expect("shown");
        assert_eq!(shown.link_to_scroll, linked, "version {version}");
        if linked {
            assert_eq!((shown.look.x, shown.look.y), (164, 150));
        }
    }
}

#[test]
fn a_picture_moves_to_minus_one_million_instead_of_staying() {
    let mut world = EventWorld::default();
    let far = -1_000_000;
    let commands = [
        picture(&[0x20, 1, 0, 0, 0, 1, 255, 40, 30], "x"),
        picture(&[1, 1, 0, 0, 0, 1, 255, far, far], ""),
    ];
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &commands);
    interpreter.resume(&ControlInput::press(InputSnapshot::NONE), &mut world);
    let look = world.pictures.get(1).expect("shown").look;
    assert_eq!((look.x, look.y), (far, far));
}

/// Command 124 writing the hero's screen X (`field` 6) or Y (7) into `dest`.
fn read_hero_screen(dest: i32, field: i32) -> EventCommand {
    command(124, &[dest, 0x1000, -2, field])
}

/// Command 150 showing picture `id` at `(x, y)`.
fn show_at(id: i32, x: i32, y: i32) -> EventCommand {
    picture(&[0, id, 0, 1, 1, 1, 255, x, y, 100, 0], "Picture/A.png")
}

/// Command 150 moving picture `id` to `(x, y)`, or by it with `relative`.
fn move_to(id: i32, x: i32, y: i32, relative: bool) -> EventCommand {
    const SAME: i32 = -1_000_000;
    let header = 1 | if relative { 0x0001_0000 } else { 0 };
    picture(
        &[header, id, 0, SAME, SAME, SAME, SAME, x, y, SAME, SAME],
        "",
    )
}

fn axes(world: &EventWorld, id: i32) -> (i8, i8) {
    world.pictures.get(id).expect("shown").screen_camera_axes
}

#[test]
fn a_screen_coordinate_keeps_its_camera_axis_through_sums_and_differences() {
    const V: i32 = 2_000_000;
    let tile_to_screen = |dest, mode: i32| command(124, &[dest, 0x2000 | (mode << 16), 3, 4]);
    let world = run_to_end(
        &[
            read_hero_screen(V, 6),
            read_hero_screen(V + 1, 7),
            tile_to_screen(V + 2, 0x16),
            tile_to_screen(V + 3, 0x17),
            show_at(1, V, V + 1),
            show_at(2, V + 2, V + 3),
            // V4 = V0 - 34, V5 = V1 + 15.
            command(121, &[V + 4, V, 34, 0x1000]),
            command(121, &[V + 5, V + 1, 15, 0]),
            show_at(3, V + 4, V + 5),
            // V6 = V0 - V2: the camera cancels. V7 = 10, V7 += V1.
            command(121, &[V + 6, V, V + 2, 0x1000]),
            command(121, &[V + 7, 10, 0, 0]),
            command(121, &[V + 7, V + 1, 0, 0x100]),
            show_at(4, V + 6, V + 7),
            // V8 = V0 * 2. V9 = V1, V9 -= V3.
            command(121, &[V + 8, V, 2, 0x2000]),
            command(121, &[V + 9, V + 1, 0, 0]),
            command(121, &[V + 9, V + 3, 0, 0x200]),
            show_at(5, V + 8, V + 9),
            // V11 holds V4's reference; V10 reads through it.
            command(121, &[V + 11, V + 4, 0, 0x04]),
            command(121, &[V + 10, V + 11, 0, 0x20]),
            show_at(6, V + 10, 7),
        ],
        EventWorld::default(),
    );
    assert_eq!(
        [1, 2, 3, 4, 5, 6].map(|id| axes(&world, id)),
        [(1, 1), (1, 1), (1, 1), (0, 1), (0, 0), (1, 0)]
    );
}

#[test]
fn a_variable_written_over_no_longer_follows_the_camera() {
    const V: i32 = 2_000_000;
    let world = run_to_end(
        &[
            read_hero_screen(V, 6),
            read_hero_screen(V + 1, 6),
            read_hero_screen(V + 2, 6),
            // A literal, a tile read and a command that is not arithmetic.
            command(121, &[V, 5, 0, 0]),
            command(124, &[V + 1, 0x1000, -2, 0]),
            command(260, &[0, V + 2]),
            show_at(1, V, 0),
            show_at(2, V + 1, 0),
            show_at(3, V + 2, 0),
        ],
        EventWorld::default(),
    );
    assert_eq!([1, 2, 3].map(|id| axes(&world, id)), [(0, 0); 3]);
}

#[test]
fn a_call_argument_replaces_the_camera_axis_of_a_common_self_variable() {
    const C0: i32 = 1_600_000;
    const C1: i32 = 1_600_001;
    const C10: i32 = 1_600_010;
    // Shows picture C1 at C0 as given, then reads the screen X into C0 and shows
    // picture 10 + C1 there.
    let body = vec![
        show_at(C1, C0, 0),
        read_hero_screen(C0, 6),
        command(121, &[C10, C1, 10, 0]),
        show_at(C10, C0, 0),
    ];
    let world = EventWorld {
        common_events: CommonEvents::new(&[crate::test_support::test_common_event(
            1, "A", 2, 0, None, body,
        )]),
        ..EventWorld::default()
    };
    let world = run_to_end(
        &[
            command(210, &[500_001, 2, 5, 1]),
            command(210, &[500_001, 2, 5, 2]),
        ],
        world,
    );
    assert_eq!(
        [1, 2, 11, 12].map(|id| axes(&world, id)),
        [(0, 0), (0, 0), (1, 0), (1, 0)]
    );
}

#[test]
fn a_move_replaces_or_adds_to_a_pictures_camera_axes() {
    const V: i32 = 2_000_000;
    let world = run_to_end(
        &[
            read_hero_screen(V, 6),
            read_hero_screen(V + 1, 7),
            show_at(1, V, V + 1),
            show_at(2, 10, 20),
            show_at(3, V, V + 1),
            show_at(4, V, V + 1),
            // By a literal offset: still placed from the screen position.
            move_to(1, 10, -5, true),
            // By a screen coordinate: now placed from it.
            move_to(2, V, 0, true),
            // To a literal x.
            move_to(3, 3, V + 1, false),
            // A show over a shown picture places it anew.
            show_at(4, 1, 2),
        ],
        EventWorld::default(),
    );
    assert_eq!(
        [1, 2, 3, 4].map(|id| axes(&world, id)),
        [(1, 1), (1, 0), (0, 1), (0, 0)]
    );
}

#[test]
fn a_game_reset_keeps_the_host_language() {
    let mut world = EventWorld::default();
    world.variables.system_language = crate::SystemLanguage::English;
    world.reset_game();
    assert_eq!(
        world.variables.system_language,
        crate::SystemLanguage::English
    );
}

/// A store on a tape of `[11, 22]` with the first roll drawn.
fn taped_store() -> VariableStore {
    use crate::random::RandomSource as _;
    let vars = VariableStore::new();
    vars.random()
        .replace_tape(crate::random::TapeRandom::new(vec![11, 22], 99));
    assert_eq!(vars.random().share().next_u32(), 11);
    vars
}

fn load_empty_save(vars: &mut VariableStore) {
    load_save_data(SaveData::default(), vars);
}

fn load_save_data(data: SaveData, vars: &mut VariableStore) {
    restore_save(
        data,
        0,
        vars,
        &mut CommonSelves::default(),
        &mut Party::default(),
        &mut Databases::default(),
        &mut Pictures::default(),
        &mut ScreenTone::default(),
        &mut MapZoom::default(),
    );
}

#[test]
fn a_load_keeps_the_rng_tape_and_its_place() {
    use crate::random::RandomSource as _;
    let mut vars = taped_store();
    let held = vars.random().share();
    load_empty_save(&mut vars);
    assert_eq!(vars.random().tape_stats(), Some((1, 2, 0)));
    assert!(vars.random().is_shared_with(&held));
    assert_eq!(vars.random().share().next_u32(), 22);
}

#[test]
fn a_load_of_a_saved_state_moves_a_tape_to_the_entry_after_it() {
    use crate::random::RandomSource as _;
    let next = crate::SeededRandom::at_state(77).next_u32();
    let mut vars = VariableStore::new();
    vars.random()
        .replace_tape(crate::TapeRandom::new(vec![11, 22, next], 5));
    let data = SaveData {
        random_state: Some(77),
        ..SaveData::default()
    };
    load_save_data(data, &mut vars);
    assert_eq!(vars.random().tape_stats(), Some((2, 3, 0)));
    assert_eq!(vars.random().share().next_u32(), next);
}

#[test]
fn a_load_without_a_tape_takes_the_saves_state_or_carries_on() {
    for (random_state, expected) in [(None, 5), (Some(0), 5), (Some(77), 77)] {
        let mut vars = VariableStore::new();
        vars.random().set_seed(5);
        let held = vars.random().share();
        let data = SaveData {
            random_state,
            ..SaveData::default()
        };
        load_save_data(data, &mut vars);
        assert_eq!(vars.random().tape_stats(), None);
        assert!(vars.random().is_shared_with(&held), "{random_state:?}");
        assert_eq!(vars.random().state(), expected, "{random_state:?}");
    }
}

#[test]
fn a_game_reset_keeps_the_rng_tape_and_its_place() {
    use crate::random::RandomSource as _;
    let mut world = EventWorld {
        variables: taped_store(),
        ..EventWorld::default()
    };
    world.reset_game();
    assert_eq!(world.random().tape_stats(), Some((1, 2, 0)));
    assert_eq!(world.random().next_u32(), 22);
}

#[test]
fn a_game_reset_without_a_tape_keeps_the_generator_running() {
    let mut world = EventWorld::default();
    world.random().set_seed(5);
    world.reset_game();
    assert_eq!(world.random().tape_stats(), None);
    assert_eq!(world.random().state(), 5);
}

/// A world on `map_id` whose runtime is `major.minor`, with common event 1
/// moving-then-writing (a wait stands for the move) and common event 2 writing
/// at once. Each writes its number into slot 0 of event 5.
fn world_on(map_id: u32, (major, minor): (u16, u16)) -> EventWorld {
    let write = |value| command(121, &[1_000_050, value, 0, 0]);
    let mut world = EventWorld {
        common_events: CommonEvents::new(&[
            crate::test_support::test_common_event(
                1,
                "move",
                0,
                0,
                None,
                vec![command(180, &[1]), write(1)],
            ),
            crate::test_support::test_common_event(2, "write", 0, 0, None, vec![write(2)]),
        ]),
        ..EventWorld::default()
    };
    world.map_info.map_id = map_id;
    world.map_info.tile_size = 40;
    world.map_info.compat = world
        .map_info
        .compat
        .with_executable(Some(wolf_parsers::ExeVersion { major, minor }));
    world
}

/// Runs `commands` as a page of event 7 of map 1, with map 2 shown after the
/// first wait.
fn run_across_a_move(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
    let mut interpreter = EventInterpreter::new();
    interpreter.start_map_page(SCOPE, Arc::new(CommandList::from(commands)), 0);
    for _ in 0..100 {
        if interpreter.resume(&NONE, &mut world) == Some(InterpreterSignal::Completed) {
            return world;
        }
        world.map_info.map_id = 2;
    }
    panic!("event did not finish");
}

fn self_variable(world: &EventWorld, map_id: u32, event_id: u32, slot: i32) -> i32 {
    let scope = EventScope { map_id, event_id };
    world.variables.get_int(scope, 1_100_000 + slot)
}

/// Slot 0 of event 5 on maps 1 and 2.
fn event_five(world: &EventWorld) -> [i32; 2] {
    [self_variable(world, 1, 5, 0), self_variable(world, 2, 5, 0)]
}

#[test]
fn a_map_events_self_variables_stay_on_its_map_after_a_move() {
    for runtime in [(2, 21), (3, 691)] {
        let world = run_across_a_move(
            &[
                command(180, &[1]),
                command(121, &[1_000_050, 7, 0, 0]),
                command(121, &[1_100_002, 9, 0, 0]),
                command(121, &[1_100_003, 1_100_002, 1, 0]),
            ],
            world_on(1, runtime),
        );
        assert_eq!(event_five(&world), [7, 0], "{runtime:?}");
        assert_eq!(self_variable(&world, 1, SCOPE.event_id, 2), 9);
        assert_eq!(self_variable(&world, 1, SCOPE.event_id, 3), 10, "read too");
    }
}

#[test]
fn a_common_event_that_moved_keeps_its_map_below_ver_3_170() {
    for (runtime, written) in [
        ((2, 21), [1, 0]),
        ((3, 113), [1, 0]),
        ((3, 170), [0, 1]),
        ((3, 691), [0, 1]),
    ] {
        let world = run_across_a_move(&[command(210, &[500_001, 0])], world_on(1, runtime));
        assert_eq!(event_five(&world), written, "{runtime:?}");
    }
}

#[test]
fn a_common_event_entered_after_a_move_writes_the_new_map() {
    for runtime in [(2, 21), (3, 691)] {
        let world = run_across_a_move(
            &[command(180, &[1]), command(210, &[500_002, 0])],
            world_on(1, runtime),
        );
        assert_eq!(event_five(&world), [0, 2], "{runtime:?}");
    }
}

/// Command 1000 with sub-op `op` and the string `arguments`.
fn pro_command(op: i32, arguments: &str) -> EventCommand {
    let mut command = command(1000, &[op]);
    command.str_args = vec![wolf_parsers::WolfString::new(arguments)];
    command
}

#[test]
fn command_1000_sub_op_6_asks_for_a_restart_with_its_arguments() {
    let mut world = EventWorld::default();
    world.variables.set_int(SCOPE, 2_000_000, 7);
    let mut interpreter = EventInterpreter::new();
    interpreter.start(SCOPE, &[pro_command(6, r#"-basic "R\v[0]" -basic2 "B""#)]);
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::RestartGame {
            arguments: r#"-basic "R7" -basic2 "B""#.to_owned()
        })
    );
}

#[test]
fn other_command_1000_sub_ops_do_nothing() {
    let commands = [
        pro_command(0, "-basic x"),
        command(121, &[2_000_000, 1, 0, 0]),
    ];
    let world = run_to_end(&commands, EventWorld::default());
    assert_eq!(v(&world, 0), 1);
}

#[test]
fn system_strings_73_and_76_name_the_basic_folder_and_the_language() {
    let mut world = EventWorld::default();
    world.variables.basic_folder = "R18".to_owned();
    world.variables.system_language = crate::SystemLanguage::English;
    assert_eq!(world.variables.system_string(73), "R18");
    assert_eq!(world.variables.system_string(76), "English");
    world.reset_game();
    assert_eq!(world.variables.system_string(73), "R18");
}

#[test]
fn a_saved_frame_keeps_the_map_it_was_entered_on() {
    use crate::savestate::codec::{Persist, Reader, Writer};
    let commands = Arc::new(CommandList::from(vec![command(0, &[])]));
    let mut frame = Frame::new(Arc::clone(&commands), FrameSource::CommonEvent(1));
    frame.entry_map = Some(3);
    let mut writer = Writer::new();
    frame.save(&mut writer);
    let bytes = writer.into_bytes();
    let mut resolver = |_: FrameSource| Some(Arc::clone(&commands));
    let mut reader = Reader::with_resolver(&bytes, &mut resolver);
    assert_eq!(Frame::load(&mut reader).unwrap().entry_map, Some(3));
    // Version 1 wrote everything but the map (`Some(3)`, five bytes).
    let old = &bytes[..bytes.len() - 5];
    let mut reader = Reader::with_resolver(old, &mut resolver);
    reader.set_version(1);
    assert_eq!(Frame::load(&mut reader).unwrap().entry_map, None);
    reader.finish().unwrap();
}
