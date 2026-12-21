//! Database opcodes of the event interpreter: cell access, dynamic rows, CSV files and lotteries.

use crate::common::*;
use pretty_assertions::assert_eq;

/// Command 250 on "Owned Items" (type and field by name) row `data`.
fn owned(data: i32, flags: i32, value: i32) -> EventCommand {
    EventCommand {
        str_args: ["", "Owned Items", "", "Owned Quantity"]
            .map(WolfString::new)
            .to_vec(),
        ..command(250, &[4, data, 0, 0x50000 | flags, value])
    }
}

fn quantity(world: &EventWorld, data: i32) -> Option<wolf_core::database::DbCell> {
    let address = wolf_core::database::DbAddress {
        type_name: Some("Owned Items"),
        type_index: 0,
        data_name: None,
        data_index: data,
        field_name: None,
        field_index: 0,
    };
    world
        .databases
        .get(wolf_core::database::DbKind::Variable, &address)
}

/// A string-valued 122 with source `source`: `S[0]` from `int_arg`.
fn assign_string(dest: i32, text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0, 0])
    }
}

#[test]
fn command_250_reads_a_field_name_with_data_minus_3() {
    // A common event reading field names: `[type, -3, field, 0x1000, dest]`.
    let name = db_world()
        .databases
        .field_name(wolf_core::database::DbKind::Variable, 0, 0)
        .expect("field 0 of type 0");
    let into_string = command(250, &[0, -3, 0, 0x1000, 3_000_000]);
    let world = run_to_end(&[into_string], db_world());
    assert_eq!(world.variables.string(0), name);
    // A number takes the field's index instead.
    let into_number = command(250, &[0, -3, 0, 0x1000, 2_000_000]);
    let mut start = db_world();
    start.variables.set_int(SCOPE, 2_000_000, 77);
    let world = run_to_end(&[into_number], start);
    assert_eq!(v(&world, 0), 0);
    let into_number = command(250, &[1, -3, 1, 0x1000, 2_000_000]);
    let world = run_to_end(&[into_number], db_world());
    assert_eq!(v(&world, 0), 1);
}

#[test]
fn database_references_read_as_operands() {
    // CDB "Owned Items" row 1 quantity 3; UDB "Items" row 1 price 8.
    let mut world = db_world();
    for n in 0..5 {
        world.variables.set_int(SCOPE, 2_000_000 + n, 5);
    }
    let commands = [
        command(121, &[2_000_000, 1_100_000_100, 0, 0]),
        command(121, &[2_000_001, 1_001_000_101, 0, 0]),
        // No type 7, no system database, a string field read as a number.
        command(121, &[2_000_002, 1_107_000_000, 0, 0]),
        command(121, &[2_000_003, 1_300_000_000, 0, 0]),
        command(121, &[2_000_004, 1_001_000_100, 0, 0]),
    ];
    let world = run_to_end(&commands, world);
    let read: Vec<i32> = (0..5).map(|n| v(&world, n)).collect();
    assert_eq!(read, [3, 8, 0, 0, 0]);
}

#[test]
fn database_references_are_destinations() {
    use wolf_core::database::DbCell::Int;
    let before = db_world();
    let commands = [
        command(121, &[1_100_000_100, 9, 0, 0]),
        command(121, &[1_001_000_101, 20, 0, 0]),
        // Out of range, and a number into a string field: ignored.
        command(121, &[1_107_000_000, 9, 0, 0]),
        command(121, &[1_300_000_000, 9, 0, 0]),
        command(121, &[1_001_000_100, 9, 0, 0]),
    ];
    let world = run_to_end(&commands, before.clone());
    assert_eq!(quantity(&world, 1), Some(Int(9)));
    let price = |world: &EventWorld| world.databases.user.as_ref().unwrap().types[1].get_int(1, 1);
    assert_eq!(price(&world), Some(20));
    let mut expected = before;
    expected.databases.variable.as_mut().unwrap().types[0].data[1].int_values[0] = 9;
    expected.databases.user.as_mut().unwrap().types[1].data[1].int_values[0] = 20;
    assert_eq!(world.databases, expected.databases, "nothing else changed");
}

#[test]
fn the_first_variable_database_cell_is_a_destination() {
    use wolf_core::database::DbCell::Int;
    let world = run_to_end(&[command(121, &[1_100_000_000, 100, 0, 0])], db_world());
    let cell = wolf_core::database::DbAddress {
        type_name: None,
        type_index: 0,
        data_name: None,
        data_index: 0,
        field_name: None,
        field_index: 0,
    };
    assert_eq!(
        world
            .databases
            .get(wolf_core::database::DbKind::Variable, &cell),
        Some(Int(100))
    );
}

#[test]
fn database_references_compare_in_conditions() {
    let commands = [
        command(111, &[1, 1_100_000_100, 3, 2]),
        command(401, &[1]),
        at(1, message("three")),
        command(499, &[]),
    ];
    assert_eq!(messages_with(&commands, db_world()), ["three"]);
    let commands = [
        command(111, &[0x11, 1_107_000_000, 0, 2]),
        command(401, &[1]),
        at(1, message("out of range reads 0")),
        command(420, &[0]),
        at(1, message("else")),
        command(499, &[]),
    ];
    assert_eq!(
        messages_with(&commands, db_world()),
        ["out of range reads 0"]
    );
}

#[test]
fn database_references_read_and_write_strings() {
    use wolf_core::database::DbCell::Str;
    // S[0] = UDB "Items" row 1 name (source 2, a variable reference);
    // a CDB string reference as destination takes a literal.
    let copy = command(122, &[3_000_000, 2, 1_001_000_100]);
    let world = run_to_end(&[copy], db_world());
    assert_eq!(world.variables.string(0), "Herb");
    // An out-of-range reference reads as the empty string.
    let mut world = db_world();
    world.variables.strings.insert(0, "kept?".into());
    let copy = command(122, &[3_000_000, 2, 1_107_000_000]);
    let world = run_to_end(&[copy], world);
    assert_eq!(world.variables.string(0), "");
    let write = assign_string(1_101_000_100, "Moss");
    let world = run_to_end(&[write], db_world());
    let address = wolf_core::database::DbAddress {
        type_name: None,
        type_index: 1,
        data_name: None,
        data_index: 1,
        field_name: None,
        field_index: 0,
    };
    assert_eq!(
        world
            .databases
            .get(wolf_core::database::DbKind::Variable, &address),
        Some(Str("Moss".into()))
    );
}

#[test]
fn database_operations_write_and_read_cells() {
    use wolf_core::database::DbCell::Int;
    // Sample Game "Change Items": += amount, at least 0, at most max;
    // then read back (bit 12) into V0.
    let commands = [
        owned(17, 0x10, 5),
        owned(17, 0x60, 0),
        owned(17, 0x70, 3),
        owned(17, 0x1000, 2_000_000),
        owned(1, 0x1010, 2_000_000),
    ];
    let world = run_to_end(&commands, db_world());
    assert_eq!(quantity(&world, 17), Some(Int(3)));
    assert_eq!(v(&world, 0), 6, "3 read, then += row 1's 3");
    // A read does not need the low nibble to be 0 (a game's
    // `250 [.., 4609, ..]` reads with 0x1201).
    let world = run_to_end(&[owned(1, 0x1001, 2_000_000)], db_world());
    assert_eq!(v(&world, 0), 3, "row 1's quantity, read with nibble 1");
    // Data indices resolve as references.
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_009, 1);
    let world = run_to_end(&[owned(2_000_009, 0x20, 1)], world);
    assert_eq!(quantity(&world, 1), Some(Int(2)));
}

#[test]
fn database_writes_to_minus_two_reset_to_defaults() {
    use wolf_core::database::DbCell::Int;
    let price = |world: &EventWorld, row| {
        world.databases.variable.as_ref().unwrap().types[1].get_int(row, 1)
    };
    // CE 144 line 11 `[10, C0, -2, 0x10000, ..]`: the field is -2, so
    // the row goes back to its defaults (Price 5); the value is unused.
    let row = command(250, &[1, 1, -2, 0, 999]);
    let world = run_to_end(&[row], db_world());
    assert_eq!((price(&world, 0), price(&world, 1)), (Some(1), Some(5)));
    // CE 82 line 4 `[16, -2, 47, 0x10000, C20]`: data -2 resets the
    // whole type, dropping rows written past the loaded ones, whatever
    // the field and operator (here `+=`).
    let commands = [
        owned(5, 0, 7),
        command(250, &[1, -2, 1, 0x10, 999]),
        EventCommand {
            str_args: ["", "Owned Items"].map(WolfString::new).to_vec(),
            ..command(250, &[4, -2, 0, 0x10000, 0])
        },
    ];
    let world = run_to_end(&commands, db_world());
    assert_eq!((price(&world, 0), price(&world, 1)), (Some(5), Some(5)));
    assert_eq!(quantity(&world, 1), Some(Int(0)));
    let variable = world.databases.variable.as_ref().unwrap();
    assert_eq!(variable.types[0].data.len(), 2);
    // A read of -2 is no reset: it reads nothing.
    let mut world = db_world();
    let read = command(250, &[1, 1, -2, 0x1000, 2_000_000]);
    assert_eq!(skipped_running(&mut world, &[read]), []);
    assert_eq!(price(&world, 1), Some(8));
}

#[test]
fn database_operations_handle_strings_and_names() {
    // Sample Game "Change Items" reads the user database's item name
    // into C[8]; here into S[0], with the data row given by name too.
    let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
    name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let mut world = run_to_end(&[name.clone()], db_world());
    assert_eq!(world.variables.string(0), "Herb");
    // Literal string writes to the user database (low nibble 2): = then
    // += append.
    let mut write = command(250, &[1, 0, 0, 0x50202]);
    write.str_args = ["Bread", "Items", "", "Item Name"]
        .map(WolfString::new)
        .to_vec();
    let mut append = write.clone();
    append.int_args[3] = 0x50212;
    append.str_args[0] = WolfString::new(" Roll");
    let read_row_0 = EventCommand {
        int_args: vec![2, 0, 0, 0x51200, 3_000_001],
        ..name
    };
    world = run_to_end(&[write, append, read_row_0], world);
    assert_eq!(world.variables.string(1), "Bread Roll");
    // Reading with op 1 appends the cell to the variable (Sample Game CE 185
    // appends an ally's title to its name).
    let mut append_read = command(250, &[2, 1, 0, 0x51210, 3_000_001]);
    append_read.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let world = run_to_end(&[append_read], world);
    assert_eq!(world.variables.string(1), "Bread RollHerb");
    // Not loaded (system database) or undecoded flags: nothing happens.
    let mut system = owned(17, 0, 5);
    system.int_args[3] = 0x51100;
    let mut odd = owned(17, 0, 5);
    odd.int_args[3] = 0x90000;
    let world = run_to_end(&[system, odd], db_world());
    assert_eq!(
        quantity(&world, 17),
        Some(wolf_core::database::DbCell::Int(0))
    );
}

#[test]
fn use_variable_writes_the_value_of_the_variable_a_variable_names() {
    use wolf_core::database::DbCell::Int;
    // "Use Variable[X]" (low nibble 1): V9 holds the number of V10, which holds 42.
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_009, 2_000_010);
    world.variables.set_int(SCOPE, 2_000_010, 42);
    let indirect = run_to_end(&[owned(17, 0x01, 2_000_009)], world.clone());
    assert_eq!(quantity(&indirect, 17), Some(Int(42)));
    // The direct form (low nibble 0) writes V9 itself, the reference's value.
    let direct = run_to_end(&[owned(17, 0x00, 2_000_009)], world);
    assert_eq!(quantity(&direct, 17), Some(Int(2_000_010)));
}

#[test]
fn use_variable_writes_a_string_variable_to_a_string_cell() {
    // S3 holds "Loaf"; V9 names S3: the cell takes the string, as a direct write of S3 would.
    let mut world = db_world();
    world.variables.set_string(3_000_003, "Loaf");
    world.variables.set_int(SCOPE, 2_000_009, 3_000_003);
    let mut write = command(250, &[1, 1, 0, 0x50201, 2_000_009]);
    write.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let read = EventCommand {
        str_args: write.str_args.clone(),
        ..command(250, &[1, 1, 0, 0x51200, 3_000_000])
    };
    let world = run_to_end(&[write, read], world);
    assert_eq!(world.variables.string(0), "Loaf");
}

#[test]
fn use_variable_writes_a_made_up_type_through_the_variable_it_names() {
    // The made-up type "Scratch" (kind 3, no database holds it).
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_009, 2_000_010);
    world.variables.set_int(SCOPE, 2_000_010, 42);
    world.variables.set_string(3_000_003, "Loaf");
    world.variables.set_int(SCOPE, 2_000_011, 3_000_003);
    let scratch = |args: &[i32], read: bool| {
        let low = if read { 0 } else { 1 };
        EventCommand {
            str_args: ["", "Scratch", "", ""].map(WolfString::new).to_vec(),
            ..command(
                250,
                &[
                    args[0],
                    args[1],
                    args[2],
                    db_flags(3, read, true) | low,
                    args[3],
                ],
            )
        }
    };
    let program = [
        // A number cell, then a string cell, written through the variables.
        scratch(&[3, 0, 1, 2_000_009], false),
        scratch(&[3, 1, 1, 2_000_011], false),
        scratch(&[3, 0, 1, 2_000_005], true),
        scratch(&[3, 1, 1, 3_000_000], true),
    ];
    let world = run_to_end(&program, world);
    assert_eq!(v(&world, 5), 42);
    assert_eq!(world.variables.string(0), "Loaf");
}

#[test]
fn command_250_read_with_use_variable_stores_through_the_named_variable() {
    // `flags = 0x51201` (mode 1, low nibble 1): `dest` is `\cself[10]`, which holds the
    // reference `\s[11]` (3,000,011); the UDB "Items" name lands there, not in `\cself[10]`.
    let mut read = command(250, &[2, 1, 0, 0x51201, 1_600_010]);
    read.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let body = vec![read];
    let events = vec![test_common_event(86, "read", 0, 0, None, body)];
    let mut world = world_with(events);
    world.databases = db_world().databases;
    assert!(world.common_selves.get_mut(86).set_int(10, 3_000_011));
    let name = world.databases.get(
        wolf_core::database::DbKind::User,
        &wolf_core::database::DbAddress {
            type_name: Some("Items"),
            type_index: 0,
            data_name: None,
            data_index: 1,
            field_name: Some("Item Name"),
            field_index: 0,
        },
    );
    let Some(wolf_core::database::DbCell::Str(name)) = name else {
        panic!("UDB Items row 1 has a name");
    };
    let world = run_to_end(&[command(210, &[500_086, 0])], world);
    assert_eq!(world.variables.string(11), name);
    assert_eq!(
        world.common_selves.get(86).map(|c| c.int(10)),
        Some(3_000_011)
    );
}

#[test]
fn database_string_writes_expand_value_codes_in_the_callers_scope() {
    // Sample Game CE 86 line 39 writes " \cself[7]" into a shop item's
    // string cell: the code is the caller's C[7] ("Gold") at write time,
    // not the common event that later reads the cell.
    let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
    name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let mut literal = command(250, &[1, 1, 0, 0x50202]);
    literal.str_args = [" \\cself[7]", "Items", "", "Item Name"]
        .map(WolfString::new)
        .to_vec();
    let mut copy = command(250, &[1, 0, 0, 0x50200, 3_000_001]);
    copy.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    let set_string = |index: i32, text: &str| EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[index, 0])
    };
    let mut read_copy = name.clone();
    read_copy.int_args[1] = 0;
    read_copy.int_args[4] = 3_000_003;
    let body = vec![
        set_string(1_600_007, "Gold"),
        set_string(3_000_001, "<\\cself[7]>"),
        literal,
        copy,
        name,
        read_copy,
    ];
    let events = vec![test_common_event(86, "shop", 0, 0, None, body)];
    let mut world = world_with(events);
    world.databases = db_world().databases;
    let world = run_to_end(&[command(210, &[500_086, 0])], world);
    assert_eq!(
        world.variables.string(0),
        " Gold",
        "literal write expands \\cself in the caller"
    );
    assert_eq!(
        world.variables.string(3),
        "<Gold>",
        "string variable write expands too"
    );
}

#[test]
fn database_sound_rows_play_at_full_without_settings_byte_39() {
    // SE list row 2 stores volume 0 and pitch 0, which read 100 %
    // whatever `zero_volume_is_full` says (it only governs the literal
    // volume of command 140).
    let row = EventCommand {
        str_args: vec![WolfString::new("")],
        ..command(140, &[0x0100_0020, 0, 2, 0, 0, 0])
    };
    let (mut interpreter, mut world) = run(&[row]);
    world.databases.system = Some(wolf_core::test_support::test_system_database().into());
    assert!(!world.zero_volume_is_full);
    interpreter.resume(&NONE, &mut world);
    let sounds = interpreter.take_sounds();
    assert_eq!(sounds.len(), 1);
    assert_eq!(
        (sounds[0].volume, sounds[0].pitch),
        (1.0, 1.0),
        "{:?}",
        sounds[0]
    );
    assert!(interpreter.take_unsupported().is_empty());
}

fn named_type(name: &str, int_args: &[i32]) -> EventCommand {
    EventCommand {
        str_args: ["", name, "", ""].map(WolfString::new).to_vec(),
        ..command(0, int_args)
    }
}

#[test]
fn db_query_reads_a_cell_into_a_number_or_a_string() {
    // Laid out as command 250, `[type, data, field, flags, dest]`: User
    // database (kind 2) "Items", the type named.
    let flags = db_flags(2, true, true);
    let query = |args: &[i32]| EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", args)
    };
    let price = query(&[1, 1, 1, flags, 2_000_005]);
    let name = query(&[1, 0, 0, flags, 3_000_000]);
    let mut world = db_world();
    assert_eq!(skipped_running(&mut world, &[price, name]), []);
    assert_eq!(v(&world, 5), 8);
    assert_eq!(world.variables.string(0), "Stone");
}

#[test]
fn db_query_writes_a_cell_and_reads_it_back() {
    // The fake-desktop fixture keeps its page state in a database type:
    // flags with the action nibble 0 write the value, 1 read the cell.
    let write = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", &[1, 0, 1, db_flags(2, false, true), 2_000_006])
    };
    let read = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", &[1, 0, 1, db_flags(2, true, true), 2_000_007])
    };
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_006, 77);
    assert_eq!(skipped_running(&mut world, &[write, read]), []);
    assert_eq!(v(&world, 7), 77);
}

#[test]
fn db_query_with_an_unknown_kind_reads_the_user_database() {
    // A 3.3 game's CE 78: flags 70400 hold kind 3, which the spec reads
    // as the user database.
    let query = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Items", &[1, 0, 1, 70_400, 2_000_005])
    };
    let mut world = db_world();
    assert_eq!(skipped_running(&mut world, &[query]), []);
    assert_eq!(v(&world, 5), 1);
}

#[test]
fn db_query_of_a_missing_cell_leaves_the_destination() {
    let query = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type("Nope", &[99, 0, 1, db_flags(2, true, true), 2_000_005])
    };
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_005, 42);
    assert_eq!(skipped_running(&mut world, &[query]), []);
    assert_eq!(v(&world, 5), 42);
}

#[test]
fn kind_3_makes_up_the_types_no_database_has() {
    // The fake-desktop fixture stores window state in types such as
    // "Scratch" that no database file holds: a write makes the cell, a read
    // gets it back, and a reset of the type empties it.
    let op = |args: &[i32], read: bool| EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type(
            "Scratch",
            &[args[0], args[1], args[2], db_flags(3, read, true), args[3]],
        )
    };
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_001, 11);
    world.variables.set_int(SCOPE, 2_000_002, 22);
    let program = [
        op(&[3, 0, 1, 2_000_001], false),
        op(&[3, 4, 2, 2_000_002], false),
        op(&[3, 0, 1, 2_000_005], true),
        op(&[3, 4, 2, 2_000_006], true),
        // A cell never written reads as 0 into a number.
        op(&[3, 9, 9, 2_000_007], true),
    ];
    world.variables.set_int(SCOPE, 2_000_007, 5);
    assert_eq!(skipped_running(&mut world, &program), []);
    assert_eq!((v(&world, 5), v(&world, 6), v(&world, 7)), (11, 22, 0));
    // Resetting the type (data -2) drops it, and nothing else changes.
    let before = world.databases.variable.clone();
    let reset = op(&[3, -2, 0, 0], false);
    assert_eq!(skipped_running(&mut world, &[reset]), []);
    assert_eq!(
        world.databases.variable, before,
        "no database type was reset"
    );
    world.variables.set_int(SCOPE, 2_000_005, 77);
    let read = op(&[3, 0, 1, 2_000_005], true);
    assert_eq!(skipped_running(&mut world, &[read]), []);
    assert_eq!(v(&world, 5), 0, "the cell is gone and reads as 0");
}

#[test]
fn kind_3_finds_a_database_type_by_name_first() {
    // A type the variable database has is that type, as for kind 0.
    let items = db_world()
        .databases
        .variable
        .as_ref()
        .and_then(|db| db.types.first().map(|t| t.name.as_str().to_owned()))
        .expect("a variable type");
    let read = EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type(&items, &[0, 0, 0, db_flags(3, true, true), 2_000_005])
    };
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_005, -1);
    assert_eq!(skipped_running(&mut world, &[read]), []);
    assert!(!world.databases.variable_has_type("Scratch"));
    assert_ne!(v(&world, 5), -1, "read from the variable database");
}

fn rows_of(world: &EventWorld, name: &str) -> Vec<i32> {
    let db = world.databases.variable.as_ref().expect("cdb");
    let ty = db
        .types
        .iter()
        .find(|t| t.name.as_str() == name)
        .expect("type");
    ty.data.iter().map(|row| row.int_values[0]).collect()
}

fn dynamic_row(args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: OPCODE_DB_DYNAMIC_ROW,
        ..named_type("Owned Items", args)
    }
}

/// Command 252's flags: the action in bits 12..16 (0 insert, 1 delete,
/// 2 copy, 3 sort), the type by name in bit 16.
fn rows_flags(action: i32) -> i32 {
    db_flags(0, false, true) | (action << 12)
}

#[test]
fn dynamic_rows_are_inserted_with_defaults_and_deleted() {
    // `[type, row, column, flags, count]`; the type is named.
    let mut world = db_world();
    // "Owned Items" holds rows [0, 3]: insert two blank rows at 1.
    let insert = dynamic_row(&[7, 1, 0, rows_flags(0), 2]);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 0, 0, 3]);
    // Delete two rows from 0: the last two remain.
    let delete = dynamic_row(&[7, 0, 0, rows_flags(1), 2]);
    assert_eq!(skipped_running(&mut world, &[delete]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A count past the end deletes what exists.
    let delete_all = dynamic_row(&[7, 1, 0, rows_flags(1), 100]);
    assert_eq!(skipped_running(&mut world, &[delete_all]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0]);
}

#[test]
fn inserting_or_deleting_no_rows_or_fewer_changes_nothing() {
    let mut world = db_world();
    for action in [0, 1] {
        for count in [0, -3] {
            let none = dynamic_row(&[7, 0, 0, rows_flags(action), count]);
            assert_eq!(skipped_running(&mut world, &[none]), []);
            assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
        }
    }
}

#[test]
fn an_insert_or_delete_count_above_a_hundred_is_taken_whole() {
    let mut world = db_world();
    let insert = dynamic_row(&[7, 2, 0, rows_flags(0), 150]);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(rows_of(&world, "Owned Items").len(), 152);
    let delete = dynamic_row(&[7, 1, 0, rows_flags(1), 150]);
    assert_eq!(skipped_running(&mut world, &[delete]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 0]);
}

#[test]
fn an_insert_stops_at_the_row_limit() {
    use wolf_core::database::VARIABLE_DB_MAX_ROWS;
    let mut world = db_world();
    let insert = dynamic_row(&[7, 0, 0, rows_flags(0), 20_000]);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(rows_of(&world, "Owned Items").len(), VARIABLE_DB_MAX_ROWS);
}

#[test]
fn dynamic_rows_take_the_type_from_the_first_argument_not_the_action() {
    // `252 [1, 0, 0, 0, 1]` without a type name is type 1 (an action of
    // insert from the flags), where the first argument was once read as
    // the action.
    use wolf_core::database::DbKind;
    let mut world = db_world();
    let before = world.databases.row_count(DbKind::Variable, 1).unwrap();
    let by_index = command(
        OPCODE_DB_DYNAMIC_ROW,
        &[1, 0, 0, rows_flags(0) & !(1 << 16), 1],
    );
    assert_eq!(skipped_running(&mut world, &[by_index]), []);
    assert_eq!(
        world.databases.row_count(DbKind::Variable, 1),
        Some(before + 1)
    );
}

#[test]
fn dynamic_rows_copy_a_row_and_expand_the_type() {
    let mut world = db_world();
    // Copy row 1 (quantity 3, the fifth argument) over row 0 (the second).
    let copy = dynamic_row(&[7, 0, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 3]);
    // A destination past the last row grows the type.
    let grow = dynamic_row(&[7, 3, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[grow]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 3, 0, 3]);
}

#[test]
fn a_negative_copy_source_is_row_zero_and_a_negative_target_copies_nothing() {
    let mut world = db_world();
    // A negative target names no row, and is not a skipped command.
    let copy = dynamic_row(&[7, -1, 1, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A negative source (the fifth argument) is row 0.
    let copy = dynamic_row(&[7, 1, 0, rows_flags(2), -1]);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 0]);
}

#[test]
fn copy_row_reads_the_source_from_the_fifth_argument_and_ignores_the_third() {
    // `[type, target, stale, flags, source]`: the third argument is a stale
    // editor value in this action.
    let mut world = db_world();
    // Row 0 (quantity 0) is a valid source, not raised to 1: grow to
    // [0, 3, 3], then copy row 0 over row 1.
    let grow = dynamic_row(&[7, 2, 9, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[grow]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3, 3]);
    let from_zero = dynamic_row(&[7, 1, 9, rows_flags(2), 0]);
    assert_eq!(skipped_running(&mut world, &[from_zero]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 0, 3]);
}

#[test]
fn copy_row_source_is_not_held_to_the_row_count_limit() {
    // Row 150 (grown by a copy of row 1) is a valid source.
    let mut world = db_world();
    let grow = dynamic_row(&[7, 150, 0, rows_flags(2), 1]);
    assert_eq!(skipped_running(&mut world, &[grow]), []);
    let from_far = dynamic_row(&[7, 0, 1, rows_flags(2), 150]);
    assert_eq!(skipped_running(&mut world, &[from_far]), []);
    let rows = rows_of(&world, "Owned Items");
    assert_eq!((rows.len(), rows[0], rows[150]), (151, 3, 3));
}

/// Rows of "Items" as `(name, price)`.
fn items_of(world: &EventWorld) -> Vec<(String, i32)> {
    let db = world.databases.variable.as_ref().expect("cdb");
    db.types[1]
        .data
        .iter()
        .map(|r| (r.string_values[0].as_str().to_owned(), r.int_values[0]))
        .collect()
}

fn sort_items(args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: OPCODE_DB_DYNAMIC_ROW,
        ..named_type("Items", args)
    }
}

fn pair(name: &str, price: i32) -> (String, i32) {
    (name.to_owned(), price)
}

#[test]
fn dynamic_rows_sort_an_integer_column_in_both_orders() {
    // `[type, start, column, flags, count]`; the sort order is bits 20..24.
    let mut world = db_world();
    let descending = rows_flags(3) | (1 << 20);
    let sort = dynamic_row(&[7, 0, 0, descending, 2]);
    assert_eq!(skipped_running(&mut world, &[sort]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
    let ascending = dynamic_row(&[7, 0, 0, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[ascending]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
}

#[test]
fn dynamic_rows_sort_a_string_column_by_the_column_argument() {
    let mut world = db_world();
    assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
    // Column 0 is the item name: "Herb" sorts before "Stone".
    let by_name = sort_items(&[7, 0, 0, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[by_name]), []);
    assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
    // Column 1 is the price: the whole rows move together.
    let by_price_up = sort_items(&[7, 0, 1, rows_flags(3), 2]);
    assert_eq!(skipped_running(&mut world, &[by_price_up]), []);
    assert_eq!(items_of(&world), [pair("Stone", 1), pair("Herb", 8)]);
    let by_price = sort_items(&[7, 0, 1, rows_flags(3) | (1 << 20), 2]);
    assert_eq!(skipped_running(&mut world, &[by_price]), []);
    assert_eq!(items_of(&world), [pair("Herb", 8), pair("Stone", 1)]);
}

#[test]
fn dynamic_rows_sort_reads_start_column_and_count_through_variables() {
    let mut world = db_world();
    world.variables.set_int(SCOPE, 2_000_001, 0);
    world.variables.set_int(SCOPE, 2_000_002, 0);
    world.variables.set_int(SCOPE, 2_000_003, 2);
    let sort = dynamic_row(&[
        7,
        2_000_001,
        2_000_002,
        rows_flags(3) | (1 << 20),
        2_000_003,
    ]);
    assert_eq!(skipped_running(&mut world, &[sort]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [3, 0]);
}

#[test]
fn dynamic_rows_sort_of_one_row_or_a_missing_column_changes_nothing() {
    let mut world = db_world();
    let one = dynamic_row(&[7, 0, 0, rows_flags(3) | (1 << 20), 1]);
    assert_eq!(skipped_running(&mut world, &[one]), []);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
    // A column the type lacks leaves the rows where they are.
    let bad_column = dynamic_row(&[7, 0, 9, rows_flags(3) | (1 << 20), 2]);
    let _ = skipped_running(&mut world, &[bad_column]);
    assert_eq!(rows_of(&world, "Owned Items"), [0, 3]);
}

#[test]
fn db_file_io_names_rows_from_the_dataname_cell() {
    // The export adds the flagged name at the end of each row; a comma in a name is
    // `<<COMMA>>`. A flagged cell in front of the fields moves none of them.
    let csv = "Name,Price,\r\n\
               Axe,10,<<!--DATANAME--!>>Big<<COMMA>> Axe\r\n\
               <<!--DATANAME--!>>Bow Row,Bow,20\r\n";
    let files = Rc::new(MemoryFiles::default());
    files
        .0
        .borrow_mut()
        .insert("Data/Names.csv".to_owned(), csv.as_bytes().to_vec());
    let mut world = csv_world(&files);
    assert_eq!(
        skipped_running(&mut world, &[file_io("Data/Names.csv")]),
        []
    );
    let items = &world.databases.variable.as_ref().expect("cdb").types[1];
    let rows: Vec<_> = items
        .data
        .iter()
        .map(|r| {
            (
                r.name.as_str().to_owned(),
                r.string_values[0].as_str().to_owned(),
                r.int_values[0],
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Big, Axe".into(), "Axe".into(), 10),
            ("Bow Row".into(), "Bow".into(), 20)
        ]
    );
}

#[test]
fn db_file_io_of_a_missing_file_reports_minus_one_and_goes_on() {
    let files = Rc::new(MemoryFiles::default());
    let mut world = csv_world(&files);
    assert_eq!(skipped_running(&mut world, &[file_io("Data/none.csv")]), []);
    assert_eq!(v(&world, 6), -1);
    // No host at all behaves the same.
    let mut bare = db_world();
    assert_eq!(skipped_running(&mut bare, &[file_io("Data/none.csv")]), []);
    assert_eq!(v(&bare, 6), -1);
}

/// Command 257 on the made-up type "Temp": `[type, row, field, flags, count]`
/// with the action in bits 12..16 (0 insert, 1 delete, 2 copy, 3 sort), the
/// order in bits 20..24 and the axis (0 rows, else cells) in bits 24..28.
fn temp_edit(args: [i32; 3], action: i32, order: i32, axis: i32) -> EventCommand {
    let [row, field, count] = args;
    let flags = db_flags(0, false, true) | (action << 12) | (order << 20) | (axis << 24);
    EventCommand {
        command_type: OPCODE_DB_TEMP_EDIT,
        ..named_type("Temp", &[0, row, field, flags, count])
    }
}

fn temp_world(rows: &[&[i32]]) -> EventWorld {
    let mut world = db_world();
    for (r, cells) in rows.iter().enumerate() {
        for (f, &cell) in cells.iter().enumerate() {
            let (r, f) = (i32::try_from(r).unwrap(), i32::try_from(f).unwrap());
            assert!(world.databases.dynamic.set(
                "Temp",
                r,
                f,
                wolf_core::database::DbCell::Int(cell)
            ));
        }
    }
    world
}

/// Field `field` of every row of "Temp" (`None`: not an integer cell).
fn temp_column(world: &EventWorld, field: i32) -> Vec<Option<i32>> {
    let rows = world.databases.dynamic.row_count("Temp").unwrap_or(0);
    (0..rows)
        .map(|r| {
            match world
                .databases
                .dynamic
                .get("Temp", i32::try_from(r).unwrap(), field)
            {
                Some(wolf_core::database::DbCell::Int(n)) => Some(n),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn command_257_inserts_and_deletes_rows_of_a_made_up_type() {
    let mut world = temp_world(&[&[1], &[2], &[3]]);
    let insert = temp_edit([1, 0, 2], 0, 0, 0);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(
        temp_column(&world, 0),
        [Some(1), None, None, Some(2), Some(3)]
    );
    let delete = temp_edit([0, 0, 3], 1, 0, 0);
    assert_eq!(skipped_running(&mut world, &[delete]), []);
    assert_eq!(temp_column(&world, 0), [Some(2), Some(3)]);
    // A delete past the end, a count of 0 and a negative row change nothing.
    for noop in [
        temp_edit([5, 0, 1], 1, 0, 0),
        temp_edit([0, 0, 0], 1, 0, 0),
        temp_edit([-1, 0, 1], 0, 0, 0),
    ] {
        assert_eq!(skipped_running(&mut world, &[noop]), []);
    }
    assert_eq!(temp_column(&world, 0), [Some(2), Some(3)]);
    // An insert makes a type that is not there; a delete does not.
    let mut empty = db_world();
    let commands = [temp_edit([0, 0, 1], 1, 0, 0)];
    assert_eq!(skipped_running(&mut empty, &commands), []);
    assert_eq!(empty.databases.dynamic.row_count("Temp"), None);
    let commands = [temp_edit([0, 0, 2], 0, 0, 0)];
    assert_eq!(skipped_running(&mut empty, &commands), []);
    assert_eq!(empty.databases.dynamic.row_count("Temp"), Some(2));
}

#[test]
fn command_257_caps_inserted_rows_at_ten_thousand() {
    let mut world = temp_world(&[&[1]]);
    let insert = temp_edit([0, 0, 50_000], 0, 0, 0);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    assert_eq!(world.databases.dynamic.row_count("Temp"), Some(10_000));
}

#[test]
fn command_257_copies_a_row_and_grows_the_type() {
    let mut world = temp_world(&[&[10, 11], &[20, 21]]);
    let copy = temp_edit([3, 0, 1], 2, 0, 0);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(temp_column(&world, 0), [Some(10), Some(20), None, Some(20)]);
    assert_eq!(temp_column(&world, 1), [Some(11), Some(21), None, Some(21)]);
    // The source past the end grows the type with empty rows.
    let copy = temp_edit([0, 0, 5], 2, 0, 0);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(world.databases.dynamic.row_count("Temp"), Some(6));
    assert_eq!(temp_column(&world, 0)[0], None);
}

#[test]
fn command_257_sorts_rows_by_a_field_in_both_orders() {
    let mut world = temp_world(&[&[9, 1], &[5, 2], &[7, 3], &[1, 4]]);
    // Rows 1..4 by field 0, ascending; row 0 stays.
    let up = temp_edit([1, 0, 3], 3, 0, 0);
    assert_eq!(skipped_running(&mut world, &[up]), []);
    assert_eq!(temp_column(&world, 1), [Some(1), Some(4), Some(2), Some(3)]);
    let down = temp_edit([0, 0, 4], 3, 1, 0);
    assert_eq!(skipped_running(&mut world, &[down]), []);
    assert_eq!(temp_column(&world, 0), [Some(9), Some(7), Some(5), Some(1)]);
    // One row sorts nothing; a longer span grows the type.
    let one = temp_edit([0, 0, 1], 3, 0, 0);
    assert_eq!(skipped_running(&mut world, &[one]), []);
    assert_eq!(temp_column(&world, 0)[0], Some(9));
    let long = temp_edit([3, 0, 3], 3, 0, 0);
    assert_eq!(skipped_running(&mut world, &[long]), []);
    assert_eq!(world.databases.dynamic.row_count("Temp"), Some(6));
}

#[test]
fn command_257_edits_the_cells_of_a_row_with_axis_bits() {
    let mut world = temp_world(&[&[4, 2, 8], &[100]]);
    // Insert two cells at field 1 of row 0.
    let insert = temp_edit([0, 1, 2], 0, 0, 1);
    assert_eq!(skipped_running(&mut world, &[insert]), []);
    let row0 = |w: &EventWorld| -> Vec<Option<i32>> {
        (0..6)
            .map(|f| match w.databases.dynamic.get("Temp", 0, f) {
                Some(wolf_core::database::DbCell::Int(n)) => Some(n),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        row0(&world),
        [Some(4), Some(0), Some(0), Some(2), Some(8), None]
    );
    // Sort cells 0..5 descending, then delete two from field 3.
    let sort = temp_edit([0, 0, 5], 3, 1, 1);
    assert_eq!(skipped_running(&mut world, &[sort]), []);
    assert_eq!(
        row0(&world),
        [Some(8), Some(4), Some(2), Some(0), Some(0), None]
    );
    let delete = temp_edit([0, 3, 2], 1, 0, 1);
    assert_eq!(skipped_running(&mut world, &[delete]), []);
    assert_eq!(row0(&world), [Some(8), Some(4), Some(2), None, None, None]);
    // Copy cell 2 over field 5; row 1 and a negative field are untouched.
    let copy = temp_edit([0, 5, 2], 2, 0, 1);
    assert_eq!(skipped_running(&mut world, &[copy]), []);
    assert_eq!(row0(&world)[5], Some(2));
    let skipped = temp_edit([0, -1, 1], 0, 0, 1);
    assert_eq!(skipped_running(&mut world, &[skipped]), []);
    assert_eq!(world.databases.dynamic.get("Temp", 1, 0).is_some(), true);
}

#[test]
fn command_257_names_the_type_by_string_variable_or_number() {
    // A string variable names the type; a number names it as text.
    let mut world = temp_world(&[&[1]]);
    world.variables.set_string(3_000_020, "Temp");
    let by_variable = EventCommand {
        command_type: OPCODE_DB_TEMP_EDIT,
        ..command(0, &[3_000_020, 0, 0, 0, 1])
    };
    assert_eq!(skipped_running(&mut world, &[by_variable]), []);
    assert_eq!(world.databases.dynamic.row_count("Temp"), Some(2));
    let by_number = EventCommand {
        command_type: OPCODE_DB_TEMP_EDIT,
        ..command(0, &[7, 0, 0, 0, 1])
    };
    assert_eq!(skipped_running(&mut world, &[by_number]), []);
    assert_eq!(world.databases.dynamic.row_count("7"), Some(1));
}

fn read_name(ids: [i32; 3], names: [&str; 3], flags: i32, dest: i32) -> EventCommand {
    EventCommand {
        str_args: ["", names[0], names[1], names[2]]
            .map(WolfString::new)
            .to_vec(),
        ..command(250, &[ids[0], ids[1], ids[2], 0x1000 | flags, dest])
    }
}

/// Runs `command` with number variable 0 at `number` and string 0 at "stale".
fn read_into(number: i32, command: EventCommand) -> (i32, String) {
    let mut world = db_world();
    for (row, name) in [(0, "Stone"), (1, "Herb")] {
        assert!(
            world
                .databases
                .set_data_name(wolf_core::database::DbKind::Variable, 1, row, name)
        );
    }
    world.variables.set_int(SCOPE, 2_000_000, number);
    world.variables.set_string(3_000_000, "stale");
    let world = run_to_end(&[command], world);
    (v(&world, 0), world.variables.string(0).to_owned())
}

#[test]
fn command_250_minus_3_reads_follow_the_by_name_flags() {
    const NUM: i32 = 2_000_000;
    const STR: i32 = 3_000_000;
    let none = ["", "", ""];
    // Both -3, type by name: the type's index, through the operators.
    let by_type =
        |op: i32, dest| read_name([0, -3, -3], ["Items", "", ""], 0x10000 | op << 4, dest);
    assert_eq!(read_into(9, by_type(0, NUM)).0, 1);
    assert_eq!(read_into(9, by_type(1, NUM)).0, 10);
    assert_eq!(read_into(0, by_type(6, NUM)).0, 1);
    assert_eq!(read_into(5, by_type(7, NUM)).0, 1);
    assert_eq!(read_into(9, by_type(0, STR)), (9, "stale".to_owned()));
    // Both -3, type by index: the type's name into a string.
    let by_index = |op: i32| read_name([1, -3, -3], none, op << 4, STR);
    assert_eq!(read_into(0, by_index(0)).1, "Items");
    assert_eq!(read_into(0, by_index(1)).1, "staleItems");
    // Field -3, data by name: the row's index; a missing row writes -1 (Ver 3.40+).
    let row =
        |name: &str, op: i32, dest| read_name([1, 0, -3], ["", name, ""], 0x20000 | op << 4, dest);
    assert_eq!(read_into(7, row("Herb", 0, NUM)).0, 1);
    assert_eq!(read_into(7, row("Herb", 1, NUM)).0, 8);
    assert_eq!(read_into(7, row("Nope", 0, NUM)).0, -1);
    assert_eq!(read_into(7, row("Herb", 0, STR)).1, "stale");
    // Field -3, data by index: the row's name.
    assert_eq!(read_into(0, read_name([1, 1, -3], none, 0, STR)).1, "Herb");
    assert_eq!(
        read_into(0, read_name([1, 0, -3], none, 0x10, STR)).1,
        "staleStone"
    );
    // Data -3, field by name: the field's index; a missing field writes -1 (Ver 3.40+).
    let field =
        |name: &str, op: i32, dest| read_name([1, -3, 0], ["", "", name], 0x40000 | op << 4, dest);
    assert_eq!(read_into(7, field("Price", 0, NUM)).0, 1);
    assert_eq!(read_into(7, field("Item Name", 1, NUM)).0, 7);
    assert_eq!(read_into(7, field("Nope", 0, NUM)).0, -1);
    // Data -3, field by index: the field's name.
    assert_eq!(read_into(0, read_name([1, -3, 1], none, 0, STR)).1, "Price");
    assert_eq!(
        read_into(0, read_name([1, -3, 0], none, 0x10, STR)).1,
        "staleItem Name"
    );
}

/// Like [`read_into`], with the profile of data adjusted to `adjusted_version`.
fn read_into_era(adjusted_version: i32, number: i32, command: EventCommand) -> (i32, String) {
    let mut world = db_world();
    world.map_info.compat = wolf_core::CompatProfile::from_adjusted_version(adjusted_version, 0xC4);
    world.variables.set_int(SCOPE, 2_000_000, number);
    world.variables.set_string(3_000_000, "stale");
    let world = run_to_end(&[command], world);
    (v(&world, 0), world.variables.string(0).to_owned())
}

#[test]
fn command_250_missing_minus_3_name_reads_minus_one_from_ver_3_40() {
    const NUM: i32 = 2_000_000;
    const STR: i32 = 3_000_000;
    type Build = Box<dyn Fn(i32, i32) -> EventCommand>;
    let builds: [Build; 3] = [
        Box::new(|op, dest| read_name([1, 0, -3], ["", "Nope", ""], 0x20000 | op << 4, dest)),
        Box::new(|op, dest| read_name([1, -3, 0], ["", "", "Nope"], 0x40000 | op << 4, dest)),
        Box::new(|op, dest| read_name([-1, -3, -3], ["Nope", "", ""], 0x10000 | op << 4, dest)),
    ];
    for build in &builds {
        // `=` gives -1; `+=` applies the operator to -1.
        assert_eq!(read_into_era(340, 7, build(0, NUM)).0, -1);
        assert_eq!(read_into_era(340, 7, build(1, NUM)).0, 6);
        assert_eq!(read_into_era(369, 7, build(0, NUM)).0, -1);
        // Below 3.40, and into a string variable, the destination is left.
        assert_eq!(read_into_era(339, 7, build(0, NUM)).0, 7);
        assert_eq!(
            read_into_era(340, 7, build(0, STR)),
            (7, "stale".to_owned())
        );
    }
}

/// Names `Stone` / `Herb` the rows of type 1 ("Items") in both databases.
fn named_rows_world() -> EventWorld {
    let mut world = db_world();
    for kind in [
        wolf_core::database::DbKind::Variable,
        wolf_core::database::DbKind::User,
    ] {
        for (row, name) in [(0, "Stone"), (1, "Herb")] {
            assert!(world.databases.set_data_name(kind, 1, row, name));
        }
    }
    world
}

#[test]
fn command_250_resolves_a_common_self_string_operand_by_name() {
    // `[type, data = cself[5], -3, 0x1000 | kind << 8, V[0]]`: the string
    // variable names the row, the flag 1 << 17 is clear.
    let run = |flags: i32| {
        let read = command(250, &[1, 1_600_005, -3, flags, 2_000_000]);
        let event = test_common_event(
            9,
            "",
            0,
            0,
            None,
            vec![assign_string(1_600_005, "Herb"), read],
        );
        let events = CommonEvents::new(std::slice::from_ref(&event));
        let mut world = EventWorld {
            common_events: events.clone(),
            ..named_rows_world()
        };
        world.variables.set_int(SCOPE, 2_000_000, 77);
        let mut interpreter = EventInterpreter::new();
        interpreter.start_common(SCOPE, events.get(9).unwrap());
        assert_eq!(
            interpreter.resume(&NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        v(&world, 0)
    };
    assert_eq!(run(0x1000), 1, "variable database");
    assert_eq!(run(0x1200), 1, "user database");
}

#[test]
fn command_250_string_operands_resolve_each_slot_and_the_flags_win() {
    const STR: i32 = 3_000_000;
    let read = |world: EventWorld, command: EventCommand| v(&run_to_end(&[command], world), 0);
    let with_text = |text: &str| {
        let mut world = named_rows_world();
        world.variables.set_int(SCOPE, 2_000_000, 77);
        world.variables.set_string(STR, text);
        world
    };
    // Data by S[0]: the row named "Herb", the cell in field 1 (Price = 8).
    let by_data = command(250, &[1, STR, 1, 0x1000, 2_000_000]);
    assert_eq!(read(with_text("Herb"), by_data.clone()), 8);
    // Type by S[0], data and field by index: row 1, Price.
    let by_type = command(250, &[STR, 1, 1, 0x1000, 2_000_000]);
    assert_eq!(read(with_text("Items"), by_type), 8);
    // The set 1 << 17 flag wins over a string variable in the data slot:
    // "Stone" (row 0) is taken from str_args[2], not "Herb".
    let literal = EventCommand {
        str_args: ["", "", "Stone", ""].map(WolfString::new).to_vec(),
        ..command(250, &[1, STR, 1, 0x1000 | 1 << 17, 2_000_000])
    };
    assert_eq!(read(with_text("Herb"), literal), 1);
}

#[test]
fn command_255_expands_value_codes_in_a_literal_type_name() {
    // `\cself[9]` holds the made-up table name; a write through it and a
    // read through the literal name meet in the same cell.
    let on = |type_name: &str, args: &[i32], read: bool| EventCommand {
        command_type: OPCODE_DB_QUERY,
        ..named_type(
            type_name,
            &[args[0], args[1], args[2], db_flags(3, read, true), args[3]],
        )
    };
    let body = vec![
        assign_string(1_600_009, "[common]Scratch"),
        on("\\cself[9]", &[0, 0, 1, 2_000_001], false),
        on("[common]Scratch", &[0, 0, 1, 2_000_005], true),
    ];
    let event = test_common_event(9, "", 0, 0, None, body);
    let events = CommonEvents::new(std::slice::from_ref(&event));
    let mut world = EventWorld {
        common_events: events.clone(),
        ..db_world()
    };
    world.variables.set_int(SCOPE, 2_000_001, 31);
    let mut interpreter = EventInterpreter::new();
    interpreter.start_common(SCOPE, events.get(9).unwrap());
    assert_eq!(
        interpreter.resume(&NONE, &mut world),
        Some(InterpreterSignal::Completed)
    );
    assert_eq!(v(&world, 5), 31);
}

#[test]
fn command_255_reads_a_missing_dynamic_cell_as_zero_into_a_number() {
    let read = |op: i32, start: i32| {
        let mut flags = db_flags(3, true, true);
        flags |= op << 4;
        let query = EventCommand {
            command_type: OPCODE_DB_QUERY,
            ..named_type("Scratch", &[0, 7, 7, flags, 2_000_005])
        };
        let mut world = db_world();
        world.variables.set_int(SCOPE, 2_000_005, start);
        assert_eq!(skipped_running(&mut world, &[query]), []);
        v(&world, 5)
    };
    assert_eq!(read(0, -100_000), 0, "= overwrites with 0");
    assert_eq!(read(1, -100_000), -100_000, "+= adds 0");
}

/// The cell `Items[row][field]` of the variable database.
fn items_cell(world: &EventWorld, row: i32, field: i32) -> Option<wolf_core::database::DbCell> {
    let address = wolf_core::database::DbAddress {
        type_name: None,
        type_index: 1,
        data_name: None,
        data_index: row,
        field_name: None,
        field_index: field,
    };
    world
        .databases
        .get(wolf_core::database::DbKind::Variable, &address)
}

#[test]
fn dest_1_100_000_000_takes_the_cell_from_arguments_4_to_6() {
    use wolf_core::database::DbCell::Int;
    // Items (type 1), row 1, field 1: target 1_101_000_101.
    let world = run_to_end(
        &[command(121, &[1_100_000_000, 55, 0, 0, 1, 1, 1])],
        db_world(),
    );
    assert_eq!(items_cell(&world, 1, 1), Some(Int(55)));
    assert_eq!(items_cell(&world, 0, 1), Some(Int(1)));
}

#[test]
fn dest_1_100_000_000_resolves_variable_references_in_arguments_4_to_6() {
    use wolf_core::database::DbCell::Int;
    let mut world = db_world();
    for (n, v) in [(1, 1), (2, 1), (3, 1)] {
        world.variables.set_int(SCOPE, 2_000_000 + n, v);
    }
    let world = run_to_end(
        &[command(
            121,
            &[1_100_000_000, 66, 0, 0, 2_000_001, 2_000_002, 2_000_003],
        )],
        world,
    );
    assert_eq!(items_cell(&world, 1, 1), Some(Int(66)));
}

#[test]
fn dest_1_100_000_000_without_extra_arguments_is_the_first_cell() {
    use wolf_core::database::DbCell::Int;
    let first = |world: &EventWorld| {
        let address = wolf_core::database::DbAddress {
            type_name: None,
            type_index: 0,
            data_name: None,
            data_index: 0,
            field_name: None,
            field_index: 0,
        };
        world
            .databases
            .get(wolf_core::database::DbKind::Variable, &address)
    };
    let short = run_to_end(&[command(121, &[1_100_000_000, 7, 0, 0, 1, 1])], db_world());
    assert_eq!(first(&short), Some(Int(7)));
    let zeros = run_to_end(
        &[command(121, &[1_100_000_000, 9, 0, 0, 0, 0, 0])],
        db_world(),
    );
    assert_eq!(first(&zeros), Some(Int(9)));
}

/// Command 250 writing `value` to the user database's "Items" row 1, field `field`
/// (0 the name string, 1 the price number): operator `op`, value form `low`.
fn write_item(field: i32, op: i32, low: i32, value: i32) -> EventCommand {
    command(250, &[1, 1, field, 0x200 | (op << 4) | low, value])
}

/// The user database's "Items" row 1, field `field`.
fn item(world: &EventWorld, field: i32) -> Option<wolf_core::database::DbCell> {
    let address = wolf_core::database::DbAddress {
        type_name: None,
        type_index: 1,
        data_name: None,
        data_index: 1,
        field_name: None,
        field_index: field,
    };
    world
        .databases
        .get(wolf_core::database::DbKind::User, &address)
}

#[test]
fn command_250_parses_a_string_source_into_a_number_cell() {
    use wolf_core::database::DbCell::Int;
    for (text, op, expected) in [
        ("-37", 0, -37),
        ("+25", 1, 33),
        ("-37", 2, 45),
        ("\\v[1]", 0, 12),
        ("\\v[1]", 1, 20),
        ("4 apples", 0, 4),
        ("none", 0, 0),
    ] {
        let mut start = db_world();
        start.variables.set_int(SCOPE, 2_000_001, 12);
        start.variables.set_string(3_000_000, text);
        // From `S[0]`, and from slot 6 of common event 0's self variables
        // (command 122 source form 1 copies the string `S[0]`).
        let from_string = [write_item(1, op, 0, 3_000_000)];
        let from_self = [
            command(122, &[15_000_006, 1, 3_000_000]),
            write_item(1, op, 0, 15_000_006),
        ];
        for commands in [&from_string[..], &from_self[..]] {
            let world = run_to_end(commands, start.clone());
            assert_eq!(item(&world, 1), Some(Int(expected)), "{text} {op}");
        }
    }
}

#[test]
fn command_250_parses_a_literal_string_into_a_number_cell() {
    use wolf_core::database::DbCell::Int;
    for (text, op, expected) in [("-37", 0, -37), ("+25", 1, 33), ("3", 2, 5)] {
        let write = EventCommand {
            str_args: vec![WolfString::new(text)],
            ..write_item(1, op, 2, 0)
        };
        let world = run_to_end(&[write], db_world());
        assert_eq!(item(&world, 1), Some(Int(expected)), "{text} {op}");
    }
}

#[test]
fn command_250_formats_a_number_source_into_a_string_cell() {
    use wolf_core::database::DbCell::Str;
    let mut start = db_world();
    start.variables.set_int(SCOPE, 2_000_001, -7);
    let world = run_to_end(&[write_item(0, 0, 0, 42)], start.clone());
    assert_eq!(item(&world, 0), Some(Str("42".to_owned())));
    let commands = [write_item(0, 0, 0, 42), write_item(0, 1, 0, 2_000_001)];
    let world = run_to_end(&commands, start);
    assert_eq!(item(&world, 0), Some(Str("42-7".to_owned())));
}

/// [`db_world`] with a system database too.
fn world_with_every_database() -> EventWorld {
    let database = || Some(test_database());
    EventWorld {
        databases: wolf_core::database::Databases::new(database(), database(), database()),
        ..EventWorld::default()
    }
}

/// Runs command 250 reading row `row`, field `field` of type 0 of database `kind` into
/// `V[0]` with operator `op` (0 `=`, 1 `+=`), from `V[0] = 7`, and returns `V[0]`.
fn read_past_the_end(kind: i32, row: i32, field: i32, op: i32) -> i32 {
    let flags = db_flags(kind, true, false) | (op << 4);
    let read = command(250, &[0, row, field, flags, 2_000_000]);
    let mut world = world_with_every_database();
    world.variables.set_int(SCOPE, 2_000_000, 7);
    assert_eq!(skipped_running(&mut world, &[read]), []);
    v(&world, 0)
}

/// The rows of type 0 of database `kind`.
fn rows_of_type_0(kind: wolf_core::database::DbKind) -> i32 {
    let rows = world_with_every_database()
        .databases
        .row_count(kind, 0)
        .unwrap();
    i32::try_from(rows).unwrap()
}

#[test]
fn a_missing_user_database_row_reads_zero() {
    use wolf_core::database::DbKind;
    for (kind, database) in [(2, DbKind::User), (1, DbKind::System)] {
        let rows = rows_of_type_0(database);
        assert_eq!(read_past_the_end(kind, rows, 0, 0), 0, "row, kind {kind}");
        assert_eq!(read_past_the_end(kind, 0, 99, 0), 0, "field, kind {kind}");
    }
}

#[test]
fn a_missing_row_added_reads_as_zero() {
    use wolf_core::database::DbKind;
    let rows = rows_of_type_0(DbKind::User);
    assert_eq!(read_past_the_end(2, rows, 0, 1), 7);
}

#[test]
fn a_missing_variable_database_row_is_unchanged() {
    use wolf_core::database::DbKind;
    let rows = rows_of_type_0(DbKind::Variable);
    assert_eq!(read_past_the_end(0, rows, 0, 0), 0);
}

/// Command 250 reading row 1 of "Items"' name into `dest` through operator `op`
/// (`0` is `=`, `1` is `+=`).
fn read_item_name(op: i32, dest: i32) -> EventCommand {
    let mut read = command(250, &[1, 1, 0, 0x51200 | (op << 4), dest]);
    read.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
    read
}

/// The database world with row 1 of "Items" holding `name` as typed in the editor,
/// and string variable `S[2]` set to `s2`.
fn item_named(name: &str, s2: &str) -> EventWorld {
    let mut world = db_world();
    let address = wolf_core::database::DbAddress {
        type_name: Some("Items"),
        type_index: 0,
        data_name: None,
        data_index: 1,
        field_name: Some("Item Name"),
        field_index: 0,
    };
    world.databases.set(
        wolf_core::database::DbKind::User,
        &address,
        wolf_core::database::DbCell::Str(name.into()),
    );
    world.variables.set_string(3_000_002, s2);
    world
}

#[test]
fn a_database_string_read_expands_value_codes() {
    // A game's menu table holds "\s[2]" for an optional entry's name.
    for (s2, expected) in [("", ""), ("Quest", "Quest")] {
        let world = run_to_end(&[read_item_name(0, 3_000_000)], item_named(r"\s[2]", s2));
        assert_eq!(world.variables.string(0), expected, "S[2] = {s2:?}");
    }
    let world = run_to_end(&[read_item_name(0, 3_000_000)], item_named("Config", ""));
    assert_eq!(world.variables.string(0), "Config");
}

#[test]
fn a_database_string_read_appends_the_expanded_text() {
    let commands = [assign_string(3_000_000, "A"), read_item_name(1, 3_000_000)];
    let world = run_to_end(&commands, item_named(r"\s[2]", "Quest"));
    assert_eq!(world.variables.string(0), "AQuest");
}

#[test]
fn a_read_name_that_expands_to_nothing_compares_as_empty() {
    let mut condition = command(112, &[0x11, 3_000_000]);
    condition.str_args = vec![WolfString::new("")];
    let commands = [
        read_item_name(0, 3_000_000),
        condition,
        command(401, &[1]),
        at(1, message("empty")),
        command(420, &[0]),
        at(1, message("named")),
        command(499, &[]),
    ];
    assert_eq!(
        messages_with(&commands, item_named(r"\s[2]", "")),
        ["empty"]
    );
}

#[test]
fn a_row_name_read_expands_value_codes() {
    // Row 1 of "Items" is named "\s[2]", as a menu table's optional entry can be.
    let mut database = test_database();
    database.types[1].data[1].name = WolfString::new(r"\s[2]");
    // Field -3: the row's name, stored (`op` 0) or appended (`op` 1).
    let read = |op: i32, dest: i32| {
        // Type by name (bit 16), row and field by number.
        let mut read = command(250, &[1, 1, -3, 0x11200 | (op << 4), dest]);
        read.str_args = ["", "Items", "", ""].map(WolfString::new).to_vec();
        read
    };
    for (s2, expected) in [("", ""), ("Hero", "Hero")] {
        let mut world = db_world();
        world.databases = wolf_core::database::Databases::new(Some(database.clone()), None, None);
        world.variables.set_string(3_000_002, s2);
        let program = [
            read(0, 3_000_000),
            assign_string(3_000_001, "A"),
            read(1, 3_000_001),
        ];
        let world = run_to_end(&program, world);
        assert_eq!(world.variables.string(0), expected, "S[2] = {s2:?}");
        assert_eq!(world.variables.string(1), format!("A{expected}"));
    }
}

#[test]
fn a_made_up_cell_read_expands_value_codes() {
    // The made-up type "Scratch" (kind 3, no database holds it).
    let read = |op: i32, dest: i32| EventCommand {
        str_args: ["", "Scratch", "", ""].map(WolfString::new).to_vec(),
        ..command(250, &[3, 0, 0, db_flags(3, true, true) | (op << 4), dest])
    };
    for (cell, s1, expected) in [
        (r"\s[1]", "", ""),
        (r"\s[1]", "Item", "Item"),
        ("Plain", "Item", "Plain"),
    ] {
        let mut world = db_world();
        assert!(world.databases.dynamic.set(
            "Scratch",
            0,
            0,
            wolf_core::database::DbCell::Str(cell.into()),
        ));
        world.variables.set_string(3_000_001, s1);
        let program = [
            read(0, 3_000_000),
            assign_string(3_000_002, "X:"),
            read(1, 3_000_002),
        ];
        let world = run_to_end(&program, world);
        assert_eq!(
            world.variables.string(0),
            expected,
            "{cell:?} with S[1] = {s1:?}"
        );
        assert_eq!(world.variables.string(2), format!("X:{expected}"));
    }
}
