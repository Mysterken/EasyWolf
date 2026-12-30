//! Measures the tap probe (`wolf_host::probe`, an `EasyWolf` host experiment)
//! on the script screens of the v3.691 Sample Game, headless: for each text
//! picture of a screen, the probe is asked for the key presses that bring the
//! cursor onto the middle of that text, and its result, probes, ticks and time
//! are printed. The probe works on clones, so every target of a screen is
//! probed from the same state.
//!
//! ```text
//! cargo run --release -p wolf-tools --bin probe_taps
//! cargo run --release -p wolf-tools --bin probe_taps -- --keys DC [--pictures] [--effects]
//! cargo run --release -p wolf-tools --bin probe_taps -- --script "28,1,1,1,1" --keys DC
//! cargo run --release -p wolf-tools --bin probe_taps -- --keys DC --trace 15003 1
//! ```
//!
//! The first form prints the table of the screens listed in `SCREENS`: per text, the probe's
//! result, the keys, the probes and ticks it used, and the time. The party is stocked first
//! (items, weapons, armor and a stronger first ally through the cells the game reads).
//! `--keys` plays keys from the start menu (U, D, C Confirm, X Cancel; `--script` starts from a
//! list of common event calls on the map instead) and measures every text of the screen it
//! reaches, `--pictures` lists its pictures instead, `--effects` adds their effects, and `--trace ID
//! TICKS` holds Down for TICKS ticks and prints where picture ID's target is each tick.
//!
//! Skipped with a message when the reference game is absent.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use wolf_core::database::{DbAddress, DbCell};
use wolf_core::{DbKind, InputSnapshot, MapCollision, PictureSource};
use wolf_host::{
    AssetLoader, CursorKind, EngineHost, Explored, Explorer, ProbeBudget, ProbeResult, Swipe,
    open_dir_files, probe_tap_path,
};
use wolf_tools::game_data;

const MAP_A: u32 = 1;
/// Half the height of one line of text, in game pixels.
const FIRST_LINE_MIDDLE: i32 = 6;

fn sample() -> Option<EngineHost> {
    let data =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.targets/wolf_game_v3691_en/Data");
    if !data.is_dir() {
        eprintln!("skipped: {} not found", data.display());
        return None;
    }
    let loaded = AssetLoader::load_from(Some(open_dir_files(&data)));
    if let Err(why) = game_data::require_complete(&loaded, &data) {
        eprintln!("{why}");
        std::process::exit(2);
    }
    let mut host = EngineHost::new(loaded);
    host.touch_navigation = true;
    Some(host)
}

fn run(host: &mut EngineHost, ticks: usize) {
    for _ in 0..ticks {
        host.step();
    }
}

/// A key held for two ticks, then the screen left to settle.
fn press(host: &mut EngineHost, key: Key) {
    host.input = match key {
        Key::Up => InputSnapshot {
            up: true,
            ..InputSnapshot::NONE
        },
        Key::Down => InputSnapshot {
            down: true,
            ..InputSnapshot::NONE
        },
        Key::Confirm => InputSnapshot {
            action: true,
            ..InputSnapshot::NONE
        },
        Key::Cancel => InputSnapshot {
            cancel: true,
            ..InputSnapshot::NONE
        },
    };
    run(host, 2);
    host.input = InputSnapshot::NONE;
    run(host, 30);
}

#[derive(Clone, Copy)]
enum Key {
    Up,
    Down,
    Confirm,
    Cancel,
}

/// Sets one cell of the Sample's variable database: type, row, field (indices of its data).
fn set_cell(host: &mut EngineHost, type_index: i32, row: i32, field: i32, value: i32) {
    let address = DbAddress {
        type_name: None,
        type_index,
        data_name: None,
        data_index: row,
        field_name: None,
        field_index: field,
    };
    host.events
        .world
        .databases
        .set(DbKind::Variable, &address, DbCell::Int(value));
}

/// Items, weapons and armor in the party and a stronger first ally, through the cells the game
/// reads (the variable database's "Owned Items" / "Owned Weapons" / "Owned Armors" types 7, 8 and 9
/// and the first ally's "Level", field 4 of type 0 "Allies").
fn stock_the_party(host: &mut EngineHost) {
    for row in 0..6 {
        set_cell(host, 7, row, 0, 3);
    }
    for row in 1..5 {
        set_cell(host, 8, row, 0, 1);
    }
    set_cell(host, 9, 0, 0, 1);
    set_cell(host, 0, 0, 4, 30);
}

/// The Sample's start menu, opened with the cancel key on the first map.
fn start_menu() -> Option<EngineHost> {
    let mut host = sample()?;
    stock_the_party(&mut host);
    host.transfer(MAP_A, 15, 8).expect("the first map");
    run(&mut host, 30);
    press(&mut host, Key::Cancel);
    run(&mut host, 20);
    Some(host)
}

/// A main event of calls to the common events `script` lists ("33;34,1,1,2;35,3": a common event
/// id and its number arguments, calls separated by `;`), started on the first map.
fn call_script(script: &str) -> Option<EngineHost> {
    let mut host = sample()?;
    stock_the_party(&mut host);
    host.transfer(MAP_A, 15, 8).expect("the first map");
    run(&mut host, 30);
    let commands: Vec<wolf_parsers::EventCommand> = script
        .split(';')
        .map(|call| {
            let numbers: Vec<i32> = call
                .split(',')
                .map(|n| n.parse().expect("a number"))
                .collect();
            let mut int_args = vec![
                500_000 + numbers[0],
                i32::try_from(numbers.len() - 1).unwrap(),
            ];
            int_args.extend(&numbers[1..]);
            wolf_parsers::EventCommand {
                command_type: 210,
                int_args,
                branch_depth: 0,
                str_args: Vec::new(),
                route: None,
            }
        })
        .collect();
    let scope = wolf_core::EventScope {
        map_id: MAP_A,
        event_id: wolf_core::NO_MAP_EVENT,
    };
    host.events.interpreter.start(scope, &commands);
    run(&mut host, 90);
    Some(host)
}

/// Plays `keys` (U, D, C for Confirm, X for Cancel; one press each, the screen
/// left to settle) on `host`.
fn play(host: &mut EngineHost, keys: &str) {
    for letter in keys.chars() {
        let key = match letter {
            'U' => Key::Up,
            'D' => Key::Down,
            'C' => Key::Confirm,
            _ => Key::Cancel,
        };
        press(host, key);
    }
}

/// A text picture: its id, the text and the middle of its rectangle.
struct Target {
    id: i32,
    text: String,
    centre: (i32, i32),
}

fn text_targets(host: &EngineHost) -> Vec<Target> {
    let world = &host.events.world;
    let Some(metrics) = world.metrics.get() else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for (id, picture) in world.pictures.iter() {
        let PictureSource::Text(text) = &picture.source else {
            continue;
        };
        let look = picture.target();
        let Some((w, h)) = picture.base_size(metrics) else {
            continue;
        };
        let (dx, dy) = picture.anchor.top_left_offset(w, h);
        // Where it is drawn: the effects' offset too (the settings and shop rows are placed by it).
        let (shift_x, shift_y) = picture.effects.offset();
        let look = wolf_core::picture::PictureLook {
            x: look.x + shift_x,
            y: look.y + shift_y,
            ..look
        };
        targets.push(Target {
            id,
            text: text.plain().replace('\n', " "),
            // The middle of the first line: item texts carry blank lines for fields the
            // game fills in under them.
            centre: (
                look.x + dx + w / 2,
                look.y + dy + (h / 2).min(FIRST_LINE_MIDDLE),
            ),
        });
    }
    targets
}

fn list_pictures(host: &EngineHost, title: &str) {
    println!("== {title}: {} pictures", host.events.world.pictures.len());
    for (id, picture) in host.events.world.pictures.iter() {
        let look = picture.target();
        let kind = match &picture.source {
            PictureSource::Text(text) => format!("text {:?}", text.plain()),
            PictureSource::File(file) => format!("file {file}"),
            PictureSource::Window { width, height, .. } => format!("window {width}x{height}"),
        };
        println!(
            "  #{id} ({}, {}) {:?} op {} z {} {kind}",
            look.x, look.y, picture.anchor, look.opacity, picture.z_order
        );
        if std::env::args().any(|arg| arg == "--effects") {
            println!(
                "      {:?} pattern {} color {:?}",
                picture.effects, picture.pattern, look.color
            );
        }
    }
}

struct Row {
    screen: String,
    target: String,
    result: String,
    keys: String,
    probes: u32,
    ticks: u32,
    ms: f64,
    found: bool,
    reason: String,
}

fn keys_of(keys: &[Swipe]) -> String {
    keys.iter()
        .map(|key| match key {
            Swipe::Up => 'U',
            Swipe::Down => 'D',
            Swipe::Left => 'L',
            Swipe::Right => 'R',
        })
        .collect()
}

/// Probes every text of the screen `host` shows.
fn measure(host: &EngineHost, screen: &str, rows: &mut Vec<Row>, wanted: &dyn Fn(i32) -> bool) {
    let world = MapCollision::new(&host.map, host.tileset());
    for target in text_targets(host).into_iter().filter(|t| wanted(t.id)) {
        let start = Instant::now();
        let result = probe_tap_path(
            &host.events,
            &host.player,
            &host.map.events,
            &world,
            target.centre,
            ProbeBudget::default(),
        );
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let (verdict, keys, found, reason) = match &result {
            ProbeResult::Found { keys, .. } => ("found", keys_of(keys), true, String::new()),
            ProbeResult::AlreadyThere { .. } => ("there", String::new(), true, String::new()),
            ProbeResult::NotFound { reason, .. } => {
                ("NOT FOUND", String::new(), false, reason.to_string())
            }
        };
        rows.push(Row {
            screen: screen.to_owned(),
            target: format!("#{} {:?}", target.id, target.text),
            result: verdict.to_owned(),
            keys,
            probes: result.probes(),
            ticks: result.ticks(),
            ms,
            found,
            reason,
        });
    }
}

/// One screen's map: what the discovery found and what exploring every position cost.
struct MapRow {
    screen: String,
    cursor: String,
    value_keys: String,
    /// The most pictures one key changed, and the pictures that changed with no key.
    changed: String,
    nodes: String,
    probes: u32,
    ms: f64,
    note: String,
}

/// Explores the whole screen from the cursor's first position, as a drag's map is built.
fn map_row(host: &EngineHost, screen: &str) -> MapRow {
    let world = MapCollision::new(&host.map, host.tileset());
    let start = Instant::now();
    let mut row = MapRow {
        screen: screen.to_owned(),
        cursor: "-".into(),
        value_keys: String::new(),
        changed: String::new(),
        nodes: "-".into(),
        probes: 0,
        ms: 0.0,
        note: String::new(),
    };
    let mut explorer = match Explorer::start(
        &host.events,
        &host.player,
        &host.map.events,
        &world,
        None,
        ProbeBudget::for_map(),
    ) {
        Ok(explorer) => explorer,
        Err(failure) => {
            row.probes = failure.probes;
            row.ms = start.elapsed().as_secs_f64() * 1000.0;
            row.note = failure.reason.to_string();
            return row;
        }
    };
    row.cursor = match explorer.reader().kind() {
        CursorKind::Moved { picture } => format!("moves #{picture}"),
        CursorKind::Selected { members, .. } => format!("one of {} siblings", members.len()),
    };
    row.value_keys = keys_of(
        &[Swipe::Left, Swipe::Right]
            .into_iter()
            .filter(|key| !explorer.keys().contains(key))
            .collect::<Vec<_>>(),
    );
    row.changed = format!(
        "{} / {} anim",
        explorer.changed.most, explorer.changed.animated
    );
    let outcome = explorer.step(&host.map.events, &world, u32::MAX);
    row.ms = start.elapsed().as_secs_f64() * 1000.0;
    row.probes = explorer.spent().0;
    row.nodes = explorer.positions().to_string();
    if std::env::args().any(|arg| arg == "--rects") {
        for index in 0..explorer.positions() {
            let seat = explorer.seat(index);
            println!(
                "    {screen}: node {index} #{} at {:?} rect {:?}",
                seat.cursor.picture, seat.cursor.at, seat.rect
            );
        }
    }
    row.note = match outcome {
        Explored::Complete => "complete".into(),
        _ => "NOT complete (budget)".into(),
    };
    row
}

fn print_map_table(rows: &[MapRow]) {
    println!();
    println!(
        "{:<24} {:<20} {:<6} {:<16} {:>5} {:>6} {:>7}  note",
        "screen", "cursor", "value", "changed/key", "nodes", "probes", "ms"
    );
    for row in rows {
        println!(
            "{:<24} {:<20} {:<6} {:<16} {:>5} {:>6} {:>7.2}  {}",
            row.screen,
            row.cursor,
            row.value_keys,
            row.changed,
            row.nodes,
            row.probes,
            row.ms,
            row.note
        );
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let listing = args.iter().any(|arg| arg == "--pictures");
    let keys = args
        .iter()
        .position(|arg| arg == "--keys")
        .and_then(|at| args.get(at + 1))
        .cloned();
    let script = args
        .iter()
        .position(|arg| arg == "--script")
        .and_then(|at| args.get(at + 1))
        .cloned();
    if keys.is_some() || script.is_some() {
        let keys = keys.unwrap_or_default();
        let host = match &script {
            Some(script) => call_script(script),
            None => start_menu(),
        };
        let Some(mut host) = host else {
            return ExitCode::SUCCESS;
        };
        play(&mut host, &keys);
        run(&mut host, 30);
        if let Some(at) = args.iter().position(|arg| arg == "--trace") {
            let id: i32 = args[at + 1].parse().expect("a picture id");
            let hold: usize = args[at + 2].parse().expect("ticks held");
            for tick in 0..24 {
                host.input = InputSnapshot {
                    down: tick < hold,
                    ..InputSnapshot::NONE
                };
                host.step();
                let look = host.events.world.pictures.get(id).map(|p| p.target());
                println!("tick {tick}: {:?}", look.map(|l| (l.x, l.y)));
            }
            return ExitCode::SUCCESS;
        }
        list_pictures(
            &host,
            &format!("after {keys}: script screen {}", host.script_ui_active()),
        );
        let mut rows = Vec::new();
        measure(&host, &keys, &mut rows, &|_| true);
        print_table(&rows);
        return ExitCode::SUCCESS;
    }
    if listing {
        let Some(host) = start_menu() else {
            return ExitCode::SUCCESS;
        };
        list_pictures(&host, "start menu");
        return ExitCode::SUCCESS;
    }
    let mut rows = Vec::new();
    let mut maps = Vec::new();
    for screen in SCREENS {
        let host = match screen.script {
            Some(script) => call_script(script),
            None => start_menu(),
        };
        let Some(mut host) = host else {
            return ExitCode::SUCCESS;
        };
        play(&mut host, screen.keys);
        run(&mut host, 30);
        if !host.script_ui_active() {
            println!(
                "{}: not a script screen after {:?}; skipped",
                screen.name, screen.keys
            );
            continue;
        }
        measure(&host, screen.name, &mut rows, &|id| {
            screen.ids.contains(&id)
        });
        maps.push(map_row(&host, screen.name));
    }
    print_table(&rows);
    print_map_table(&maps);
    ExitCode::SUCCESS
}

/// A screen of the Sample to measure: how to reach it (a script of common event calls on the
/// map, or the start menu, then keys: U, D, C for Confirm, X for Cancel) and which text pictures
/// are its items (picture ids of the Sample's own data).
struct Screen {
    name: &'static str,
    script: Option<&'static str>,
    keys: &'static str,
    ids: std::ops::RangeInclusive<i32>,
}

/// The shop's merchandise: a few items and weapons (common events 33, 34 and 35).
const SHOP: &str = "33;34,1,1,2,3;34,2,1,2,3;35,3";

const SCREENS: &[Screen] = &[
    Screen {
        name: "start menu",
        script: None,
        keys: "",
        ids: 10003..=10008,
    },
    Screen {
        name: "chooser (Skills)",
        script: None,
        keys: "DDC",
        ids: 10204..=10204,
    },
    Screen {
        name: "skill list",
        script: None,
        keys: "DDCC",
        ids: 15009..=15009,
    },
    Screen {
        name: "item list",
        script: None,
        keys: "DC",
        ids: 15009..=15019,
    },
    Screen {
        name: "equip slots",
        script: None,
        keys: "DDDCC",
        ids: 12030..=12034,
    },
    Screen {
        name: "equip list",
        script: None,
        keys: "DDDCCC",
        ids: 15009..=15013,
    },
    Screen {
        name: "system settings",
        script: None,
        keys: "DDDDC",
        ids: 12030..=12037,
    },
    Screen {
        name: "save slots",
        script: None,
        keys: "DDDDDC",
        ids: 12052..=12112,
    },
    Screen {
        name: "shop: buy / sell",
        script: Some(SHOP),
        keys: "",
        ids: 12004..=12005,
    },
    Screen {
        name: "shop: buy list",
        script: Some(SHOP),
        keys: "C",
        ids: 15009..=15010,
    },
    Screen {
        name: "battle: fight / flee",
        script: Some("28"),
        keys: "",
        ids: 15009..=15010,
    },
    Screen {
        name: "battle: attack / skills",
        script: Some("28,1,1,1,1"),
        keys: "",
        ids: 15009..=15010,
    },
    Screen {
        name: "battle: skill list",
        script: Some("28,1,1,1,1"),
        keys: "DC",
        ids: 15009..=15030,
    },
];

fn print_table(rows: &[Row]) {
    println!(
        "{:<24} {:<26} {:<10} {:<7} {:>6} {:>5} {:>7}  reason",
        "screen", "target", "result", "keys", "probes", "ticks", "ms"
    );
    for row in rows {
        println!(
            "{:<24} {:<26} {:<10} {:<7} {:>6} {:>5} {:>7.2}  {}",
            row.screen,
            row.target.chars().take(26).collect::<String>(),
            row.result,
            row.keys,
            row.probes,
            row.ticks,
            row.ms,
            row.reason
        );
    }
    println!();
    println!(
        "{:<24} {:>9} {:>6} {:>10} {:>9} {:>9}",
        "screen", "found", "rate", "avg probes", "avg ms", "max ms"
    );
    let mut screens: Vec<&str> = Vec::new();
    for row in rows {
        if !screens.contains(&row.screen.as_str()) {
            screens.push(&row.screen);
        }
    }
    for screen in screens {
        let of: Vec<&Row> = rows.iter().filter(|row| row.screen == screen).collect();
        summary(screen, &of);
    }
    summary("overall", &rows.iter().collect::<Vec<_>>());
}

fn summary(name: &str, rows: &[&Row]) {
    let found = rows.iter().filter(|row| row.found).count();
    let count = rows.len().max(1) as f64;
    let probes = rows.iter().map(|row| f64::from(row.probes)).sum::<f64>() / count;
    let ms = rows.iter().map(|row| row.ms).sum::<f64>() / count;
    let slowest = rows.iter().map(|row| row.ms).fold(0.0, f64::max);
    println!(
        "{name:<24} {:>9} {:>5.0}% {probes:>10.1} {ms:>9.2} {slowest:>9.2}",
        format!("{found}/{}", rows.len()),
        100.0 * found as f64 / count
    );
}
