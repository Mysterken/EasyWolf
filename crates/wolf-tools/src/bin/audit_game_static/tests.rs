//! Unit tests of the tool.

use std::collections::{HashMap, HashSet};
use wolf_core::Databases;
use wolf_core::interpreter::OPCODE_WAIT;
use wolf_parsers::{EventCommand, WolfDatabase};
use wolf_tools::verify_support::FileIndex;

use super::*;
use crate::checker::*;
use crate::findings::*;
use wolf_parsers::database::DbValueIndex;
use wolf_parsers::{DbDataEntry, DbFieldSchema, DbType, WolfString};

fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

fn with_text(mut command: EventCommand, text: &str) -> EventCommand {
    command.str_args.push(WolfString::new(text));
    command
}

fn at(depth: u8, mut command: EventCommand) -> EventCommand {
    command.branch_depth = depth;
    command
}

/// A database of one type with two rows and two fields.
fn database() -> WolfDatabase {
    let field = |name: &str, slot| DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value: 0,
        value_index: DbValueIndex::Int(slot),
    };
    let row = |name: &str| DbDataEntry {
        name: WolfString::new(name),
        int_values: vec![0, 0],
        string_values: Vec::new(),
    };
    WolfDatabase {
        is_utf8: false,
        types: vec![DbType {
            name: WolfString::new("Items"),
            description: WolfString::default(),
            fields: vec![field("Price", 0), field("Stock", 1)],
            data: vec![row("Stone"), row("Herb")],
            name_source: 0,
            index_infos: Vec::new(),
        }],
    }
}

/// Findings for `commands` in a game with `files`, the common events 3
/// and "Heal", the map events 1 and 2, map 5 (10 x 8) and the test
/// database as the user and variable databases.
fn run(files: &[&str], commands: &[EventCommand]) -> Vec<Finding> {
    let index = FileIndex::from_paths(files.iter().map(|path| path.to_string()));
    let databases = Databases::new(Some(database()), Some(database()), None);
    let resources = Resources {
        index: &index,
        databases: &databases,
        common_ids: HashSet::from([3]),
        common_names: HashSet::from(["Heal".to_owned()]),
        map_sizes: HashMap::from([(5, (10, 8))]),
    };
    let events = HashSet::from([1, 2]);
    let mut checker = Checker::new(&resources);
    checker.check_list(
        commands,
        &Place {
            map_events: Some(&events),
        },
        &|line| SourceLocation::System {
            file: format!("line {line}"),
        },
    );
    checker.findings
}

fn categories(findings: &[Finding]) -> Vec<(Severity, FindingCategory)> {
    findings
        .iter()
        .map(|finding| (finding.severity, finding.category.clone()))
        .collect()
}

#[test]
fn an_opcode_the_interpreter_lacks_is_an_error() {
    let findings = run(&[], &[command(9999, &[1])]);
    assert_eq!(
        categories(&findings),
        [(Severity::Error, FindingCategory::UnknownOpcode)]
    );
    assert!(run(&[], &[command(OPCODE_WAIT, &[1])]).is_empty());
}

#[test]
fn a_stray_code_below_101_is_not_an_unknown_opcode() {
    let findings = run(
        &[],
        &[command(13, &[]), command(29, &[]), command(49, &[1])],
    );
    assert!(findings.is_empty(), "{:?}", categories(&findings));
}

#[test]
fn the_pro_and_platform_extension_opcodes_are_known() {
    for opcode in [1000, 1002, 10001] {
        assert!(is_known_opcode(opcode), "{opcode}");
        assert!(run(&[], &[command(opcode, &[])]).is_empty(), "{opcode}");
    }
}

#[test]
fn the_picture_color_fields_are_modelled_reads() {
    for field in 27..=29 {
        let found = run(&[], &[command(124, &[2_000_001, 0x4000, 1, field])]);
        assert!(found.is_empty(), "{field}: {found:?}");
    }
    let past = run(&[], &[command(124, &[2_000_001, 0x4000, 1, 36])]);
    assert_eq!(categories(&past), [UNMODELED]);
}

#[test]
fn modelled_picture_and_character_effect_types_raise_no_finding() {
    let effect = |header: i32| command(290, &[header, 10, 1, 1, 0, 0, 0]);
    // Picture types 11..=14, 21..=27 (filters and resets), character opacity (type 4).
    for header in [
        0xB0, 0xC0, 0xD0, 0xE0, 0x150, 0x160, 0x170, 0x180, 0x190, 0x1A0, 0x1B0, 0x41,
    ] {
        assert!(run(&[], &[effect(header)]).is_empty(), "{header:#x}");
    }
    // Picture 17 and 20 stay accepted without being modelled; so does character 5.
    for header in [0x110, 0x140, 0x51] {
        assert_eq!(
            categories(&run(&[], &[effect(header)])),
            [ACCEPTED],
            "{header:#x}"
        );
    }
    // Character opacity needs five arguments.
    let short = command(290, &[0x41, 10, 1, 1]);
    assert_eq!(categories(&run(&[], &[short])), [UNMODELED]);
}

const UNMODELED: (Severity, FindingCategory) =
    (Severity::Warning, FindingCategory::UnmodeledSubMode);
const ACCEPTED: (Severity, FindingCategory) = (Severity::Info, FindingCategory::UnmodeledSubMode);

#[test]
fn string_operations_must_be_ones_the_interpreter_runs() {
    // = from a literal, += from a variable, regex replace, keyboard =, and the
    // remove-special-characters, cut-source-up-to and regex-extract-one forms.
    for flags in [0, 0x101, 0x40400, 0x3, 0x40000, 0x40300, 0x40600] {
        assert!(run(&[], &[command(122, &[3_000_001, flags, 3_000_002])]).is_empty());
    }
    // 0xC00 is no operation at all.
    let found = run(&[], &[command(122, &[3_000_001, 0xC00])]);
    assert_eq!(categories(&found), [UNMODELED]);
    // Keyboard input only opens for = and +=; a bad source is skipped too.
    let keyboard = run(&[], &[command(122, &[3_000_001, 0x303])]);
    assert_eq!(categories(&keyboard), [UNMODELED]);
    let source = run(&[], &[command(122, &[3_000_001, 0x4])]);
    assert_eq!(categories(&source), [UNMODELED]);
    // A variable source needs its number.
    let lacking = run(&[], &[command(122, &[3_000_001, 0x1])]);
    assert_eq!(categories(&lacking), [UNMODELED]);
}

#[test]
fn key_inputs_must_decode() {
    // Basic keys, the keyboard, the mouse wheel, the analog stick's modes 1 and 14, the POV hat.
    for flags in [
        0x11, 0x100, 0x1_0103, 0x303, 0x401, 0x40E, 0x500, 0x50F, 0x581,
    ] {
        assert!(run(&[], &[command(123, &[2_000_001, flags])]).is_empty());
    }
    // Stick modes 0 and 15, the touch device, a read past frames held, a
    // mouse mode past the wheel, an unread bit, a direction mode past the
    // eight, a lone basic key.
    for (args, bit) in [
        (vec![2_000_001, 0x400], "stick mode 0"),
        (vec![2_000_001, 0x40F], "stick mode 15"),
        (vec![2_000_001, 0x600], "device"),
        (vec![2_000_001, 0x5_0000], "read"),
        (vec![2_000_001, 0x304], "mouse"),
        (vec![2_000_001, 0x20_0000], "bits"),
        (vec![2_000_001, 0x9], "direction"),
        (vec![2_000_001, 0x1000, 65], "single"),
    ] {
        let found = run(&[], &[command(123, &args)]);
        assert_eq!(categories(&found), [UNMODELED], "{bit}");
    }
}

#[test]
fn information_reads_must_name_a_modelled_field() {
    // Character, system field 0, tile terrain tag, screen conversion
    // 0x98, picture fields 23, 24, 30 and 35: all modelled.
    for args in [
        vec![2_000_001, 0x1000, 10, 4],
        vec![2_000_001, 0x3000, 0],
        vec![2_000_001, 0x2000, 3, 4],
        vec![2_000_001, 0x98_2000, 3, 4],
        // The picture at a screen pixel, by Z order and by ID.
        vec![2_000_001, 0x9c_2000, 3, 4],
        vec![2_000_001, 0x9d_2000, 3, 4],
        // Header bits Game.exe does not read are ignored.
        vec![2_000_001, 0x100_3000, 0],
        vec![2_000_001, 0x4000, 1, 23],
        vec![2_000_001, 0x4000, 1, 24],
        vec![2_000_001, 0x4000, 1, 30],
        vec![2_000_001, 0x4000, 1, 35],
    ] {
        assert!(run(&[], &[command(124, &args)]).is_empty(), "{args:?}");
    }
    // Map sub-modes 0x40 and 0x9e, picture field 36 and -1, and an assignment
    // operator past the thirteen.
    for args in [
        vec![2_000_001, 0x40_2000, 3, 4],
        vec![2_000_001, 0x9e_2000, 3, 4],
        vec![2_000_001, 0x4000, 1, 36],
        vec![2_000_001, 0x4000, 1, -1],
        vec![2_000_001, 0x0D00 | 0x3000, 0],
    ] {
        let found = run(&[], &[command(124, &args)]);
        assert_eq!(categories(&found), [UNMODELED], "{args:?}");
    }
    // A field that is a variable reference is left to run time.
    let dynamic = command(124, &[2_000_001, 0x4000, 1, 2_000_005]);
    assert!(run(&[], &[dynamic]).is_empty());
}

#[test]
fn a_read_the_engine_answers_with_zero_is_reported() {
    // Command 124: the BGM position and character field 24. Command 121: the first follower's
    // Y position (9180011). The hero's, and a follower's shadow, are kept.
    for unanswered in [
        command(124, &[2_000_001, 0x3000, 3]),
        command(124, &[2_000_001, 0x1000, 10, 24]),
        command(121, &[2_000_001, 9_180_011, 0, 0]),
        command(122, &[3_000_001, 1, 9_900_034]),
    ] {
        let found = run(&[], std::slice::from_ref(&unanswered));
        assert_eq!(categories(&found), [UNMODELED], "{unanswered:?}");
    }
    for answered in [
        command(121, &[2_000_001, 9_180_001, 0, 0]),
        command(121, &[2_000_001, 9_180_015, 0, 0]),
    ] {
        assert!(
            run(&[], std::slice::from_ref(&answered)).is_empty(),
            "{answered:?}"
        );
    }
}

#[test]
fn relaxed_commands_only_need_what_they_read() {
    // 281: return, lock and unlock need the header alone; a scroll needs x and y.
    for header in [1, 2, 3] {
        assert!(run(&[], &[command(281, &[header])]).is_empty());
    }
    assert_eq!(categories(&run(&[], &[command(281, &[0])])), [UNMODELED]);
    assert_eq!(categories(&run(&[], &[command(281, &[4])])), [UNMODELED]);
    // 151 and 141 are known; 256 has no dispatch arm.
    assert!(run(&[], &[command(151, &[0x0064_6464])]).is_empty());
    assert!(run(&[], &[command(141, &[])]).is_empty());
}

#[test]
fn interactions_count_pairs_and_argument_ranges() {
    let mut mined = Interactions::default();
    mined.observe_list(&[
        command(121, &[1, 2]),
        command(124, &[1, 0x4000]),
        command(124, &[1, 0x4000, 7]),
    ]);
    assert_eq!(mined.pairs["121,124"], 1);
    assert_eq!(mined.pairs["124,124"], 1);
    let range = mined.arities["124:0x4000"];
    assert_eq!(
        (range.count, range.min_int_args, range.max_int_args),
        (2, 2, 3)
    );
}

#[test]
fn corpus_profile_counts_triples_schemas_and_submodes() {
    let mut profile = CorpusProfile::default();
    profile.observe_list(&[
        command(121, &[1, 2, 0, 0x100]),
        command(121, &[1, 2, 0, 0x100]),
        command(121, &[1, 2, 0, 0x100]),
        command(122, &[3, 0x40F0F | 0x10, 0, 0]),
        with_text(command(150, &[0x1234_5678, 1]), "t"),
        command(124, &[1, 0x4000, 0, 7]),
        command(250, &[0, 0, 0, 0x1200]),
        command(290, &[0x60, 10]),
    ]);
    // Three 121s in a row make one window of three.
    assert_eq!(profile.triples["121,121,121"], 1);
    assert_eq!(profile.triples["121,121,122"], 1);
    assert_eq!(profile.triples["121,122,150"], 1);
    assert_eq!(profile.triples.len(), 6);
    // The header of 121..=124 is the second argument, of the others the first.
    assert_eq!(profile.schemas["121:0x2:4:0"], 3);
    assert_eq!(profile.schemas["150:0x12345678:2:1"], 1);
    assert_eq!(profile.schemas["290:0x60:2:0"], 1);
    assert_eq!(profile.submodes["121"]["0x100"], 3);
    assert_eq!(profile.submodes["122"]["0x40f0f"], 1);
    assert_eq!(profile.submodes["124"]["0x4000:7"], 1);
    assert_eq!(profile.submodes["150"]["0x2000078"], 1);
    assert_eq!(profile.submodes["250"]["0x1200"], 1);
    assert_eq!(profile.submodes["290"]["0x60"], 1);
}

#[test]
fn corpus_profile_skips_submodes_the_command_lacks_arguments_for() {
    let mut profile = CorpusProfile::default();
    profile.observe_list(&[
        command(121, &[1]),
        command(124, &[1, 0x4000]),
        command(150, &[]),
        command(101, &[0]),
    ]);
    assert!(profile.submodes.is_empty());
    // Every command still has a schema, and a command with no header has "-".
    assert_eq!(profile.schemas["150:-:0:0"], 1);
    assert_eq!(profile.schemas["101:0x0:1:0"], 1);
    // Fewer than three commands make no triple.
    let mut short = CorpusProfile::default();
    short.observe_list(&[command(101, &[]), command(101, &[])]);
    assert!(short.triples.is_empty());
}

#[test]
fn corpus_profile_is_emitted_in_json_only_when_mined() {
    let mut profile = CorpusProfile::default();
    profile.observe_list(&vec![command(121, &[1, 2, 0, 0x100]); 3]);
    let report = StaticAuditReport {
        corpus_profile: Some(profile),
        ..StaticAuditReport::default()
    };
    let json = serde_json::to_value(&report).unwrap();
    let mined = &json["corpus_profile"];
    assert_eq!(mined["triples"]["121,121,121"], 1);
    assert_eq!(mined["schemas"]["121:0x2:4:0"], 3);
    assert_eq!(mined["submodes"]["121"]["0x100"], 3);
    assert!(json.get("interactions").is_none());
    // Without the flag the report keeps its schema.
    let plain = serde_json::to_value(StaticAuditReport::default()).unwrap();
    assert!(plain.get("corpus_profile").is_none());
}

#[test]
fn picture_forms_need_their_arguments() {
    // Show a file (type 0), text (2) and a named window (4 + args).
    let show = |header: i32, len: usize| {
        let mut args = vec![header, 1];
        args.resize(len, 0);
        command(150, &args)
    };
    assert!(
        run(
            &["picture/a.png"],
            &[with_text(show(0x1000, 12), "Picture/A.png")]
        )
        .is_empty()
    );
    assert!(run(&[], &[with_text(show(0x1020, 12), "text")]).is_empty());
    // Show type 5 is none of the four forms: an invalid flag, and not modelled.
    assert_eq!(
        categories(&run(&[], &[show(0x1050, 12)])),
        [(Severity::Error, FindingCategory::InvalidFlag), UNMODELED]
    );
    // A named file with no variable, a free transform with no corners.
    for found in [
        run(&[], &[show(0x1010, 8)]),
        run(
            &["Picture/a.png"],
            &[with_text(show(0x0400_1000, 12), "Picture/a.png")],
        ),
    ] {
        assert_eq!(categories(&found), [UNMODELED]);
    }
}

#[test]
fn database_modes_are_read_write_and_literal_write() {
    // Read (0x1000), write a number (0), write a literal string (2).
    for flags in [0x1200, 0x0200, 0x0202] {
        let found = run(&[], &[command(250, &[0, 0, 0, flags, 5])]);
        assert!(found.is_empty(), "{flags:#x}: {found:?}");
    }
    // Writing through "Use Variable[X]" (form 1) is modelled too.
    let indirect = run(&[], &[command(250, &[0, 0, 0, 0x0201, 5])]);
    assert!(indirect.is_empty(), "{indirect:?}");
    // A mode past read, and a number write of another form.
    for flags in [0x2200, 0x0203] {
        let found = run(&[], &[command(250, &[0, 0, 0, flags, 5])]);
        assert_eq!(categories(&found), [UNMODELED], "{flags:#x}");
    }
    // A reset ends the command before its mode matters.
    assert!(run(&[], &[command(250, &[0, -2, 0, 0x0203, 5])]).is_empty());
    // A read with no destination.
    let lacking = run(&[], &[command(250, &[0, 0, 0, 0x1200])]);
    assert_eq!(categories(&lacking), [UNMODELED]);
}

#[test]
fn effects_need_a_decoded_target_and_type() {
    let effect = |header: i32| command(290, &[header, 10, 1, 1, 0, 0, 0]);
    // Picture flash (0), blink B (6), Z-order (28 << 4), the map zoom,
    // the screen reset and a character shake.
    for header in [0x00, 0x60, 0x1C0, 0x2, 0x3, 0x11] {
        assert!(run(&[], &[effect(header)]).is_empty(), "{header:#x}");
    }
    // A picture type past 28, a target 4 and a short effect.
    for header in [0x1D0, 0x4] {
        assert_eq!(
            categories(&run(&[], &[effect(header)])),
            [UNMODELED],
            "{header:#x}"
        );
    }
    let short = run(&[], &[command(290, &[0x00, 10])]);
    assert_eq!(categories(&short), [UNMODELED]);
    // Accepted but not modelled: an extended picture type (17), a
    // character type 5, and the map types other than the zoom (1, 10, 12, 16).
    for header in [0x110, 0x51, 0x12, 0xA2, 0xC2, 0x102] {
        assert_eq!(
            categories(&run(&[], &[effect(header)])),
            [ACCEPTED],
            "{header:#x}"
        );
    }
}

#[test]
fn variable_operations_tolerate_the_editors_trailing_zeroes() {
    // V1 = 5 (b literal), padded as the editor writes it.
    let padded = command(121, &[2_000_001, 5, 0, 0x08, 0, 0, 0]);
    assert!(run(&[], &[padded]).is_empty());
    // The same padding past the range flag is a count of 0: fine; a
    // negative count is not.
    assert!(run(&[], &[command(121, &[2_000_001, 5, 0, 0x1_0008, 0])]).is_empty());
    let found = run(&[], &[command(121, &[2_000_001, 5, 0, 0x1_0008, -1])]);
    assert_eq!(
        categories(&found),
        [(Severity::Warning, FindingCategory::InvalidFlag)]
    );
}

#[test]
fn the_unary_operators_mark_their_missing_second_operation_with_combine_15() {
    // `flags = 0xF900`: assignment operator 9 (angle), combine 15 (no second operation).
    let none = run(&[], &[command(121, &[2_000_001, 1, 1, 0xF900])]);
    assert!(none.is_empty(), "{none:?}");
    // 10..=14 are still past the ten calculation operators.
    for combine in 10..=14 {
        let found = run(&[], &[command(121, &[2_000_001, 1, 1, combine << 12])]);
        assert_eq!(found.len(), 1, "combine {combine}");
    }
}

#[test]
fn variable_operations_check_operators_and_references() {
    let bad_assign = run(&[], &[command(121, &[2_000_001, 1, 0, 0x0D00])]);
    assert_eq!(bad_assign.len(), 1);
    let bad_combine = run(&[], &[command(121, &[2_000_001, 1, 1, 0xA000])]);
    assert_eq!(bad_combine.len(), 1);
    // A number as the destination, a reference in no range.
    let literal = run(&[], &[command(121, &[7, 1, 1, 0x0C])]);
    assert_eq!(
        categories(&literal),
        [(Severity::Error, FindingCategory::InvalidVariableRef)]
    );
    let stray = run(&[], &[command(121, &[2_000_001, 1_999_999, 0, 0x08])]);
    assert_eq!(
        categories(&stray),
        [(Severity::Error, FindingCategory::InvalidVariableRef)]
    );
    // Self, common self, normal, system and database references are fine;
    // a user database cell past the last row is not.
    let fine = command(121, &[1_600_003, 1_100_002, 2_000_005, 0x00]);
    assert!(run(&[], &[fine]).is_empty());
    let in_range = command(121, &[2_000_001, 1_000_000_000 + 100, 0, 0x08]);
    assert!(run(&[], &[in_range]).is_empty());
    let past_rows = command(121, &[2_000_001, 1_000_000_000 + 2 * 100, 0, 0x08]);
    assert_eq!(
        categories(&run(&[], &[past_rows])),
        [(Severity::Warning, FindingCategory::DatabaseOutOfBounds)]
    );
}

#[test]
fn pictures_must_exist_unless_they_are_drawn() {
    let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
    assert!(run(&["picture/a.png"], &[show("Picture\\A.png")]).is_empty());
    let missing = run(&["picture/a.png"], &[show("Picture/B.png")]);
    assert_eq!(
        categories(&missing),
        [(Severity::Error, FindingCategory::MissingAsset)]
    );
    assert!(run(&[], &[show("<SQUARE>")]).is_empty());
    assert!(run(&[], &[show("Picture/\\cself[3].png")]).is_empty());
    // Text pictures (type 2) hold no file.
    let text = with_text(command(150, &[0x1020, 1, 0]), "Hello");
    assert!(run(&[], &[text]).is_empty());
    // The editor's picture numbers run past 99,999 and below 0: no check.
    let mut high = show("Picture/A.png");
    high.int_args[1] = 900_000;
    assert!(run(&["picture/a.png"], &[high]).is_empty());
    // An unknown anchor skips the command.
    let anchor = with_text(command(150, &[0x9000, 1, 0]), "<SQUARE>");
    assert_eq!(
        categories(&run(&[], &[anchor])),
        [(Severity::Error, FindingCategory::InvalidFlag)]
    );
}

#[test]
fn sounds_are_looked_up_in_their_folder() {
    // Source 2, kind SE (0x20), playing.
    let se = |file: &str| with_text(command(140, &[0x0200_0020]), file);
    assert!(run(&["se/hit.ogg"], &[se("SE/hit.ogg")]).is_empty());
    assert!(run(&["se/hit.ogg"], &[se("hit.ogg")]).is_empty());
    assert_eq!(
        categories(&run(&["se/hit.ogg"], &[se("SE/miss.ogg")])),
        [(Severity::Error, FindingCategory::MissingAsset)]
    );
    // A stop (action 1) and an empty name need no file.
    assert!(run(&[], &[with_text(command(140, &[0x0200_0021]), "SE/x.ogg")]).is_empty());
    assert!(run(&[], &[se("")]).is_empty());
    // A row of a list the game does not have.
    let row = command(140, &[0x0000_0400]);
    assert_eq!(
        categories(&run(&[], &[row])),
        [(Severity::Warning, FindingCategory::DatabaseOutOfBounds)]
    );
}

#[test]
fn calls_name_events_that_exist() {
    assert!(run(&[], &[command(210, &[500_003, 0])]).is_empty());
    assert_eq!(
        categories(&run(&[], &[command(210, &[500_004, 0])])),
        [(Severity::Error, FindingCategory::DanglingCall)]
    );
    // Relative targets and variables are decided at run time.
    assert!(run(&[], &[command(210, &[600_100, 0])]).is_empty());
    assert!(run(&[], &[command(210, &[2_000_001, 0])]).is_empty());
    // A map event of the map, and one it lacks.
    assert!(run(&[], &[command(210, &[2, 0])]).is_empty());
    assert_eq!(run(&[], &[command(210, &[9, 0])]).len(), 1);
    assert!(run(&[], &[with_text(command(300, &[0]), "Heal")]).is_empty());
    assert_eq!(
        categories(&run(&[], &[with_text(command(300, &[0]), "Harm")])),
        [(Severity::Error, FindingCategory::DanglingCall)]
    );
    assert!(run(&[], &[with_text(command(300, &[0]), "\\cself[1]")]).is_empty());
}

#[test]
fn database_cells_stay_inside_the_database() {
    // [type, data, field, flags (user database, read), value].
    let user = |t, d, f| command(250, &[t, d, f, 0x1200, 2_000_001]);
    assert!(run(&[], &[user(0, 1, 1)]).is_empty());
    for bad in [user(1, 0, 0), user(0, 2, 0), user(0, 0, 2)] {
        assert_eq!(
            categories(&run(&[], &[bad])),
            [(Severity::Error, FindingCategory::DatabaseOutOfBounds)]
        );
    }
    // -1 counts, -2 resets, a variable reference is decided at run time.
    assert!(run(&[], &[user(0, -1, -1)]).is_empty());
    assert!(run(&[], &[user(0, -2, -2)]).is_empty());
    assert!(run(&[], &[user(2_000_001, 5, 5)]).is_empty());
    // The variable database holds rows past the stored ones.
    assert!(run(&[], &[command(250, &[0, 5000, 0, 0x1000, 2_000_001])]).is_empty());
    // The system database is not loaded in this game.
    assert_eq!(
        run(&[], &[command(250, &[0, 0, 0, 0x1100, 2_000_001])]).len(),
        1
    );
}

/// `CSelf[slot] = value`.
fn set_cself(slot: i32, value: i32) -> EventCommand {
    command(121, &[1_600_000 + slot, value, 0, 0x0C])
}

/// `CSelf[slot] = "text"`.
fn set_cself_text(slot: i32, text: &str) -> EventCommand {
    with_text(command(122, &[1_600_000 + slot, 0]), text)
}

#[test]
fn a_common_self_set_to_a_file_name_is_checked_where_a_picture_reads_it() {
    let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
    let set = set_cself_text(5, "Picture/Gone.png");
    let reads = show("\\cself[5]");
    let findings = run(&["picture/a.png"], &[set, reads.clone()]);
    assert_eq!(
        categories(&findings),
        [(Severity::Error, FindingCategory::MissingAsset)]
    );
    assert!(findings[0].message.contains("Gone.png"), "{findings:?}");
    // A file the game holds passes; so does a name built around it.
    let set = set_cself_text(5, "A");
    assert!(run(&["picture/a.png"], &[set, show("Picture/\\cself[5].png")]).is_empty());
    // The number in a name is the one the variable was set to.
    let set = set_cself(2, 7);
    let findings = run(&["picture/a.png"], &[set, show("Picture/\\cself[2].png")]);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message.contains("Picture/7.png"));
    // Unknown before: left to run time, as before.
    assert!(run(&[], &[reads]).is_empty());
}

#[test]
fn a_picture_named_by_a_common_self_string_variable_is_checked() {
    // Type 1 (0x10): the string variable is argument 11.
    let mut args = vec![0x1010, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1_600_005];
    args.resize(12, 0);
    let by_variable = command(150, &args);
    let set = set_cself_text(5, "Picture/Gone.png");
    assert_eq!(
        categories(&run(&[], &[set, by_variable.clone()])),
        [(Severity::Error, FindingCategory::MissingAsset)]
    );
    assert!(
        run(
            &["picture/gone.png"],
            &[set_cself_text(5, "Picture/Gone.png"), by_variable.clone()]
        )
        .is_empty()
    );
    assert!(run(&[], &[by_variable]).is_empty());
}

#[test]
fn what_a_join_or_another_writer_may_change_is_forgotten() {
    let show = |file: &str| with_text(command(150, &[0x1000, 1, 0]), file);
    let bad = || set_cself_text(5, "Picture/Gone.png");
    let reads = || show("\\cself[5]");
    let missing = |commands: &[EventCommand]| {
        run(&["picture/a.png"], commands)
            .iter()
            .filter(|finding| finding.category == FindingCategory::MissingAsset)
            .count()
    };
    assert_eq!(missing(&[bad(), reads()]), 1, "straight-line code");
    // A label, a loop, a branch marker and the end of a branch.
    for join in [212, 170, 179, 401, 420, 499] {
        assert_eq!(missing(&[bad(), command(join, &[]), reads()]), 0, "{join}");
    }
    // A command that may write a variable, and a later assignment.
    assert_eq!(
        missing(&[bad(), command(250, &[0, 0, 0, 0x1000, 1_600_005]), reads()]),
        0
    );
    assert_eq!(
        missing(&[bad(), set_cself_text(5, "Picture/A.png"), reads()]),
        0
    );
    assert_eq!(
        missing(&[
            bad(),
            with_text(command(122, &[1_600_005, 0x100]), "x"),
            reads()
        ]),
        0,
        "a string operation is not an assignment"
    );
    // Commands that write nothing keep it.
    assert_eq!(missing(&[bad(), command(180, &[1]), reads()]), 1);
    // Inside a branch it holds until the branch ends.
    let one = vec![
        command(111, &[0]),
        at(1, bad()),
        at(1, reads()),
        command(499, &[]),
        reads(),
    ];
    assert_eq!(missing(&one), 1, "{one:?}");
    // The table does not carry over to the next list.
    assert_eq!(missing(&[bad()]), 0);
}

#[test]
fn a_call_or_database_index_held_by_a_common_self_is_checked() {
    // Call target 500004 does not exist; 500003 does.
    let set = set_cself(1, 500_004);
    let call = command(210, &[1_600_001, 0]);
    assert_eq!(
        categories(&run(&[], &[set, call.clone()])),
        [(Severity::Error, FindingCategory::DanglingCall)]
    );
    assert!(run(&[], &[set_cself(1, 500_003), call.clone()]).is_empty());
    assert!(run(&[], &[call]).is_empty(), "unknown stays open");
    // A row past the user database's two.
    let read = command(250, &[0, 1_600_002, 0, 0x1200, 2_000_001]);
    assert_eq!(
        categories(&run(&[], &[set_cself(2, 9), read.clone()])),
        [(Severity::Error, FindingCategory::DatabaseOutOfBounds)]
    );
    assert!(run(&[], &[set_cself(2, 1), read]).is_empty());
    // The sum of two known numbers, and a copy.
    let sum = command(121, &[1_600_003, 1_600_004, 1, 0x08]);
    let findings = run(
        &[],
        &[
            set_cself(4, 1),
            sum,
            command(250, &[0, 1_600_003, 0, 0x1200, 2_000_001]),
        ],
    );
    assert_eq!(
        categories(&findings),
        [(Severity::Error, FindingCategory::DatabaseOutOfBounds)],
        "1 + 1 is row 2, past the two rows"
    );
}

#[test]
fn transfers_land_on_maps_of_the_game() {
    assert!(run(&[], &[command(130, &[-1, 3, 3, 5, 0])]).is_empty());
    assert_eq!(
        categories(&run(&[], &[command(130, &[-1, 3, 3, 6, 0])])),
        [(Severity::Error, FindingCategory::DanglingCall)]
    );
    assert_eq!(
        categories(&run(&[], &[command(130, &[-1, 10, 3, 5, 0])])),
        [(Severity::Warning, FindingCategory::DanglingCall)]
    );
    // Half tiles: 10 is tile 5. The current map and variables pass.
    assert!(run(&[], &[command(130, &[-1, 10, 6, 5, 1])]).is_empty());
    assert!(run(&[], &[command(130, &[-1, 99, 99, -1, 0])]).is_empty());
    assert!(run(&[], &[command(130, &[-1, 3, 3, 2_000_001, 0])]).is_empty());
}

#[test]
fn branches_and_loops_must_close() {
    let balanced = [
        command(111, &[0]),
        at(0, command(401, &[0])),
        at(1, command(179, &[3])),
        at(1, command(498, &[])),
        at(0, command(420, &[])),
        at(0, command(499, &[])),
        command(0, &[]),
    ];
    // The 179 and 498 sit at the same depth in a real list.
    let mut list = balanced.to_vec();
    list[2].branch_depth = 1;
    list[3].branch_depth = 1;
    assert!(run(&[], &list).is_empty(), "{:?}", run(&[], &list));

    let no_end = [
        command(111, &[0]),
        at(1, command(121, &[2_000_001, 1, 0, 0x04])),
    ];
    assert_eq!(
        categories(&run(&[], &no_end)),
        [(Severity::Error, FindingCategory::UnclosedControlFlow)]
    );
    let no_loop_end = [command(170, &[]), command(499, &[])];
    assert_eq!(run(&[], &no_loop_end).len(), 2);
    let stray = [command(498, &[])];
    assert_eq!(run(&[], &stray).len(), 1);
}

#[test]
fn commands_after_an_abort_are_dead_until_a_label() {
    let dead = [
        at(1, command(172, &[])),
        at(1, command(0, &[])),
        at(1, command(121, &[2_000_001, 1, 0, 0x04])),
    ];
    let findings = run(
        &[],
        &[
            command(111, &[0]),
            dead[0].clone(),
            dead[1].clone(),
            dead[2].clone(),
            at(0, command(499, &[])),
        ],
    );
    assert_eq!(
        categories(&findings),
        [(Severity::Info, FindingCategory::DeadCode)]
    );
    let reachable = run(
        &[],
        &[
            command(111, &[0]),
            at(1, command(172, &[])),
            at(1, with_text(command(212, &[]), "again")),
            at(1, command(121, &[2_000_001, 1, 0, 0x04])),
            at(0, command(499, &[])),
        ],
    );
    assert!(reachable.is_empty());
}

#[test]
fn value_codes_are_found_by_their_brackets() {
    assert!(has_value_code("Picture/\\cself[3].png"));
    assert!(has_value_code("\\v[10]"));
    assert!(!has_value_code("Picture\\Face.png"));
    assert!(!has_value_code("plain"));
}

#[test]
fn the_exit_code_follows_errors_and_strict_warnings() {
    let mut report = StaticAuditReport::default();
    assert_eq!(report.exit_code(true), 0);
    let finding = |severity| Finding {
        severity,
        category: FindingCategory::DeadCode,
        location: SourceLocation::System {
            file: String::new(),
        },
        message: String::new(),
        context: None,
    };
    report.findings.push(finding(Severity::Info));
    assert_eq!(report.exit_code(true), 0);
    report.findings.push(finding(Severity::Warning));
    assert_eq!((report.exit_code(false), report.exit_code(true)), (0, 1));
    report.findings.push(finding(Severity::Error));
    assert_eq!(report.exit_code(false), 1);
}
