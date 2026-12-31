//! Synthetic maps and tilesets for unit tests.

use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::{
    CommonEvent, CommonEventReturnValue, DbDataEntry, DbFieldSchema, DbType, DbValueIndex,
    EventCommand, MovementRoute, RouteCommand, WolfDatabase, WolfMap, WolfString, WolfTileSet,
};

use crate::collision::BASE_TILE_SLOT_OFFSET;

/// Passability slots in a test tileset: 32 autotile slots and 32 base tiles.
const SLOT_COUNT: usize = 64;

/// A tileset whose slots are all passable floor, except `flags` given as
/// `(base tile ID, passability bits)`.
pub fn tileset(flags: &[(u32, u32)]) -> WolfTileSet {
    let mut passability_flags = vec![0; SLOT_COUNT];
    for &(tile_id, bits) in flags {
        passability_flags[BASE_TILE_SLOT_OFFSET + tile_id as usize] = bits;
    }
    WolfTileSet {
        name: WolfString::new("test"),
        base_tileset_file: WolfString::default(),
        auto_tile_files: Vec::new(),
        tag_numbers: vec![0; SLOT_COUNT],
        passability_flags,
        past_end_passes: false,
    }
}

/// A `width` x `height` map whose layers are given bottom to top, row-major.
pub fn map(width: u32, height: u32, layers: &[&[u32]]) -> WolfMap {
    let cells = (width * height) as usize;
    assert!(
        layers.iter().all(|l| l.len() == cells),
        "layer size mismatch"
    );
    WolfMap {
        is_utf8: true,
        version: 0x67,
        name: WolfString::default(),
        tileset_id: 0,
        width,
        height,
        layer_count: u32::try_from(layers.len()).unwrap(),
        tiles: layers.concat(),
        events: Vec::new(),
        footer_byte: 0x66,
    }
}

/// Command `opcode` with `int_args` at branch depth 0.
pub fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// Command 101 showing `text`.
pub fn message(text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(101, &[])
    }
}

/// Command 201 giving `target` the route `commands` (`(id, args)`) with
/// route `flags`, its unknown bytes as in the Sample Game.
pub fn move_route(target: i32, flags: u8, commands: &[(u8, &[i32])]) -> EventCommand {
    let commands = commands
        .iter()
        .map(|&(id, args)| RouteCommand {
            id,
            args: args.to_vec(),
        })
        .collect();
    EventCommand {
        route: Some(MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags,
            commands,
        }),
        ..command(201, &[target])
    }
}

/// Event `id` at tile `(x, y)` with one page of `trigger_type` running
/// `commands`, without a graphic or contact range extension.
pub fn test_event(
    id: u32,
    x: i32,
    y: i32,
    trigger_type: u8,
    commands: Vec<EventCommand>,
) -> WolfMapEvent {
    let page = WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type,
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
    };
    WolfMapEvent {
        id,
        name: WolfString::new("test"),
        x,
        y,
        pages: vec![page],
    }
}

/// Builds a database field schema named `name` with the given default and value index.
pub fn field(name: &str, default_value: u32, value_index: DbValueIndex) -> DbFieldSchema {
    DbFieldSchema {
        name: WolfString::new(name),
        field_type: 0,
        unknown1: WolfString::default(),
        string_args: Vec::new(),
        int_args: Vec::new(),
        default_value,
        value_index,
    }
}

/// Builds a database row holding `int_values` and `strings`.
pub fn row(int_values: Vec<i32>, strings: &[&str]) -> DbDataEntry {
    DbDataEntry {
        name: WolfString::default(),
        int_values,
        string_values: strings.iter().map(|s| WolfString::new(*s)).collect(),
    }
}

/// A database of two types:
/// 0. "Owned Items": int field "Owned Quantity"; rows 0 and 1 hold 0 and 3.
/// 1. "Items": string field "Item Name", int field "Price" (default 5);
///    rows "Stone" / 1 and "Herb" / 8.
pub fn test_database() -> WolfDatabase {
    let owned = DbType {
        name: WolfString::new("Owned Items"),
        description: WolfString::default(),
        fields: vec![field("Owned Quantity", 0, DbValueIndex::Int(0))],
        data: vec![row(vec![0], &[]), row(vec![3], &[])],
        name_source: 0,
        index_infos: Vec::new(),
    };
    let items = DbType {
        name: WolfString::new("Items"),
        description: WolfString::default(),
        fields: vec![
            field("Item Name", 0, DbValueIndex::String(0)),
            field("Price", 5, DbValueIndex::Int(0)),
        ],
        data: vec![row(vec![1], &["Stone"]), row(vec![8], &["Herb"])],
        name_source: 0,
        index_infos: Vec::new(),
    };
    WolfDatabase {
        is_utf8: true,
        types: vec![owned, items],
    }
}

/// Common event `id` named `name` taking `numbers` numeric and `strings`
/// string arguments, returning `C[return_index]` (`None`: no return value).
pub fn test_common_event(
    id: u32,
    name: &str,
    numbers: u8,
    strings: u8,
    return_index: Option<u32>,
    commands: Vec<EventCommand>,
) -> CommonEvent {
    CommonEvent {
        id,
        condition_flags: 0,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: numbers,
        arg_str_count: strings,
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
        return_value: Some(CommonEventReturnValue {
            label: WolfString::default(),
            cself_index: return_index.unwrap_or(u32::MAX),
        }),
    }
}

/// A common event with no arguments started by its trigger: condition flags
/// `flags` (trigger in the low nibble, comparison in the high one) over
/// `variable` and the literal `value`.
pub fn triggered_common_event(
    id: u32,
    flags: u8,
    variable: i32,
    value: i32,
    commands: Vec<EventCommand>,
) -> CommonEvent {
    CommonEvent {
        condition_flags: flags,
        condition_variable: variable,
        condition_value: value,
        ..test_common_event(id, "Triggered", 0, 0, None, commands)
    }
}

/// `command` at branch depth `depth`.
pub fn at(depth: u8, mut command: EventCommand) -> EventCommand {
    command.branch_depth = depth;
    command
}

/// Builds a database type named `name` with the given field schemas and rows.
pub fn db_type(name: &str, fields: Vec<DbFieldSchema>, data: Vec<DbDataEntry>) -> DbType {
    DbType {
        name: WolfString::new(name),
        description: WolfString::default(),
        fields,
        data,
        name_source: 0,
        index_infos: Vec::new(),
    }
}

/// A list type: string "Filename", int "Playback Volume [%]", int
/// "Playback Pitch [%]", one row per `(file, volume, pitch)`.
fn sound_list(name: &str, entries: &[(&str, i32, i32)]) -> DbType {
    let fields = vec![
        field("Filename", 0, DbValueIndex::String(0)),
        field("Playback Volume [%]", 100, DbValueIndex::Int(0)),
        field("Playback Pitch [%]", 100, DbValueIndex::Int(1)),
    ];
    let rows = entries
        .iter()
        .map(|&(file, volume, pitch)| row(vec![volume, pitch], &[file]))
        .collect();
    db_type(name, fields, rows)
}

/// A system database shaped like the Sample Game's:
/// 0. "Map Settings": map 0 plays `BGM/Field01_Juno.mid` by filename (-3),
///    map 1 BGM list row 1, map 2 number -1.
/// 1. "BGM List": `BGM/Town.ogg` 80/100, `BGM/Battle.ogg` 110/90.
/// 2. unused.
/// 3. "SE List": `SystemFile/SE_Enter.ogg` 90/100, `SystemFile/SE_Cursor.ogg` 50/120,
///    `SystemFile/SE_Legacy.ogg` 0/0 (a v2.0x row left at the editor's default).
pub fn test_system_database() -> WolfDatabase {
    let map_fields = vec![
        field("Map Filename", 0, DbValueIndex::String(0)),
        field("BGM Number (From List)", 0, DbValueIndex::Int(0)),
        field("BGS Number (From List)", 0, DbValueIndex::Int(1)),
        field("Loop", 0, DbValueIndex::Int(2)),
        field("Background Number", 0, DbValueIndex::Int(3)),
        field("BGM Filename (Number=-3)", 0, DbValueIndex::String(1)),
    ];
    let map = |number: i32, spec: &str| row(vec![number, -1, 0, -1], &["MapData/x.mps", spec]);
    let maps = db_type(
        "Map Settings",
        map_fields,
        vec![
            map(-3, "BGM/Field01_Juno.mid\r\n100\r\n100\r\n0"),
            map(1, ""),
            map(-1, ""),
        ],
    );
    WolfDatabase {
        is_utf8: true,
        types: vec![
            maps,
            sound_list(
                "BGM List",
                &[("BGM/Town.ogg", 80, 100), ("BGM/Battle.ogg", 110, 90)],
            ),
            db_type("BGS List", Vec::new(), Vec::new()),
            sound_list(
                "SE List",
                &[
                    ("SystemFile/SE_Enter.ogg", 90, 100),
                    ("SystemFile/SE_Cursor.ogg", 50, 120),
                    ("SystemFile/SE_Legacy.ogg", 0, 0),
                ],
            ),
            db_type("Type 4", Vec::new(), Vec::new()),
            db_type("Type 5", Vec::new(), Vec::new()),
            db_type("Type 6", Vec::new(), Vec::new()),
            // The Sample Game's position list: the start, then a row whose
            // map ID is a variable reference (`V[0]`).
            db_type(
                "Position List",
                vec![
                    field("Map ID", 0, DbValueIndex::Int(0)),
                    field("X", 0, DbValueIndex::Int(1)),
                    field("Y", 0, DbValueIndex::Int(2)),
                ],
                vec![row(vec![0, 6, 6], &[]), row(vec![2_000_000, 3, 9], &[])],
            ),
            // "Character Sprites", the list route command 44 reads.
            db_type(
                "Character Sprites",
                vec![field("Filename", 0, DbValueIndex::String(0))],
                vec![
                    row(vec![], &["CharaChip/Hero.png"]),
                    row(vec![], &["CharaChip/Mask.png"]),
                ],
            ),
        ],
    }
}

/// [`test_system_database`] with the background sound settings of its maps and its BGS list:
/// map `n` has the BGS number and the "BGS Filename (Number=-3)" text of `maps[n]`, and the BGS
/// list holds `list` as `(file, volume %, pitch %)` rows. The other maps' BGM settings are the
/// original's.
pub fn test_system_database_with_bgs(
    maps: &[(i32, &str)],
    list: &[(&str, i32, i32)],
) -> WolfDatabase {
    let mut database = test_system_database();
    let fields = vec![
        field("Map Filename", 0, DbValueIndex::String(0)),
        field("BGM Number (From List)", 0, DbValueIndex::Int(0)),
        field("BGS Number (From List)", 0, DbValueIndex::Int(1)),
        field("Loop", 0, DbValueIndex::Int(2)),
        field("Background Number", 0, DbValueIndex::Int(3)),
        field("BGM Filename (Number=-3)", 0, DbValueIndex::String(1)),
        field("BGS Filename (Number=-3)", 0, DbValueIndex::String(2)),
    ];
    let rows = maps
        .iter()
        .map(|&(number, spec)| row(vec![-1, number, 0, -1], &["MapData/x.mps", "", spec]))
        .collect();
    database.types[0] = db_type("Map Settings", fields, rows);
    database.types[2] = sound_list("BGS List", list);
    database
}
