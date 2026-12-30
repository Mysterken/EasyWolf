//! Unit tests of the tool.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wolf_tools::verify_support::Args;

use super::*;
use crate::discover::*;
use crate::markdown::*;
use crate::saves::*;
use serde_json::json;

fn report(name: &str) -> GameReport {
    let game = Game {
        id: name.to_owned(),
        name: name.to_owned(),
        folder: PathBuf::from(format!("games/{name}")),
        data_dir: PathBuf::from(format!("games/{name}/Data")),
        format: Format::DataFolder,
        pro: false,
    };
    let mut report = GameReport::new(&game, name.to_owned());
    report.static_audit = Some(StaticSummary::default());
    report.sweep = Some(SweepSummary {
        maps_swept: 4,
        ..SweepSummary::default()
    });
    report.explore = Some(ExploreSummary {
        maps_visited: 5,
        messages_read: 22,
        ticks: 600,
        stop: "OutOfTicks".to_owned(),
        fps: 480.4,
        ..ExploreSummary::default()
    });
    report.duration_ms = 1500;
    report
}

fn stage_error(stage: &'static str, message: &str, panicked: bool) -> StageError {
    StageError {
        stage,
        message: message.to_owned(),
        panicked,
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("audit_corpus_test_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn games_are_found_by_their_data() {
    let root = scratch("discover");
    let make = |path: &str| std::fs::create_dir_all(root.join(path)).unwrap();
    let touch = |path: &str| std::fs::write(root.join(path), b"x").unwrap();
    make("Loose/Data/BasicData");
    make("Packed");
    touch("Packed/Data.wolf");
    // Fonts in Data/ beside a Data.wolf: the archive is the game.
    make("Both/Data");
    touch("Both/Data/font.ttf");
    touch("Both/Data.wolf");
    make("Split/Data");
    touch("Split/Data/BasicData.wolf");
    make("ProGame");
    touch("ProGame/Data.wolf");
    touch("ProGame/GamePro.exe");
    // A Pro game with loose data is audited from its Data folder.
    make("ProLoose/Data/BasicData");
    touch("ProLoose/GamePro.exe");
    // Per-file protected containers: a game, but one that is not run.
    make("Sealed/Data");
    touch("Sealed/Data/BasicData.data");
    make("NotAGame/renders");

    let games = discover(std::slice::from_ref(&root), None);
    let found: Vec<(&str, Format, bool)> = games
        .iter()
        .map(|g| (g.name.as_str(), g.format, g.pro))
        .collect();
    assert_eq!(
        found,
        [
            ("Both", Format::Archive, false),
            ("Loose", Format::DataFolder, false),
            ("Packed", Format::Archive, false),
            ("ProGame", Format::Archive, true),
            ("ProLoose", Format::DataFolder, true),
            ("Sealed", Format::Locked, false),
            ("Split", Format::SplitArchive, false),
        ]
    );
    let data_dir = |name: &str| {
        let game = games.iter().find(|g| g.name == name).unwrap();
        game.data_dir.strip_prefix(&root).unwrap().to_path_buf()
    };
    assert_eq!(data_dir("Loose"), Path::new("Loose/Data"));
    assert_eq!(data_dir("Both"), Path::new("Both"));
    assert_eq!(data_dir("Split"), Path::new("Split/Data"));
    assert_eq!(data_dir("ProGame"), Path::new("ProGame"));
    assert_eq!(data_dir("ProLoose"), Path::new("ProLoose/Data"));
    assert_eq!(data_dir("Sealed"), Path::new("Sealed/Data"));
    // The filter matches the folder name in any case.
    let only = discover(std::slice::from_ref(&root), Some("pack"));
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].name, "Packed");
    // A game folder given itself, and the same folder met twice.
    let twice = discover(&[root.join("Loose"), root.join("Loose")], None);
    assert_eq!(twice.len(), 1);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn games_are_found_at_any_depth_and_the_search_stops_at_a_game() {
    let root = scratch("nested");
    let make = |path: &str| std::fs::create_dir_all(root.join(path)).unwrap();
    let touch = |path: &str| std::fs::write(root.join(path), b"x").unwrap();
    make("a/b/c/Game One/Data/BasicData");
    make("a/b/Game Two");
    touch("a/b/Game Two/Data.wolf");
    make("shelf/Game Two");
    touch("shelf/Game Two/Data.wolf");
    // A game inside a game's own folder is not looked for.
    make("Outer/Data/BasicData");
    make("Outer/extras/Inner/Data/BasicData");
    make("deep/1/2/3/4/5/6/7/8/9/Too Deep");
    touch("deep/1/2/3/4/5/6/7/8/9/Too Deep/Data.wolf");
    // The upper-case spelling of the folders is a game on every file system.
    make("Caps/DATA/BASICDATA");

    let games = discover(std::slice::from_ref(&root), None);
    let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "a/b/c/Game One",
            "a/b/Game Two",
            "Caps",
            "Outer",
            "shelf/Game Two"
        ]
    );
    // Two games of one name are told apart by their ids; their report files cannot clash.
    let stems: BTreeSet<String> = games.iter().map(|g| file_stem(&g.id)).collect();
    assert_eq!(stems.len(), games.len());
    assert_eq!(file_stem("a/b/Game Two"), "a_b_Game_Two");
    // A game folder given as the root is its own id.
    let alone = discover(&[root.join("Outer")], None);
    assert_eq!(alone.len(), 1);
    assert_eq!(alone[0].id, "Outer");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn one_id_under_two_folders_stays_two_games() {
    let first = scratch("twice_a");
    let second = scratch("twice_b");
    for root in [&first, &second] {
        std::fs::create_dir_all(root.join("G/Data/BasicData")).unwrap();
    }
    let games = discover(&[first.clone(), second.clone()], None);
    let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
    assert_eq!(ids, ["G", "G~2"]);
    std::fs::remove_dir_all(&first).unwrap();
    std::fs::remove_dir_all(&second).unwrap();
}

#[test]
fn the_static_report_is_counted_by_severity_and_category() {
    let finding = |severity, category| json!({"severity": severity, "category": category});
    let summary = summarize_static(&json!({
        "total_commands": 120,
        "findings": [
            finding("Error", "UnknownOpcode"),
            finding("Error", "MissingAsset"),
            finding("Warning", "MissingAsset"),
            finding("Error", "DatabaseOutOfBounds"),
            finding("Warning", "InvalidFlag"),
            finding("Info", "DeadCode"),
        ],
    }));
    assert_eq!(
        (
            summary.commands,
            summary.errors,
            summary.warnings,
            summary.unknown_opcodes,
            summary.missing_assets,
            summary.database_out_of_bounds
        ),
        (120, 3, 2, 1, 1, 1)
    );
    assert_eq!(summarize_static(&json!({})).errors, 0);
}

#[test]
fn the_sweep_report_separates_panics_skips_and_guards() {
    let issue = |kind, message| json!({"kind": kind, "message": message});
    let summary = summarize_sweep(&json!({
        "maps_swept": 3,
        "maps_failed": 2,
        "results": [
            {"issues": [issue("Panic", "boom"), issue("OperationGuard", "loop")]},
            {"issues": [
                issue("EngineFault", "SkippedOpcode: skipped command 9"),
                issue("EngineFault", "MissingPicture: a.png"),
            ]},
            {"issues": []},
        ],
    }));
    assert_eq!(
        (
            summary.maps_swept,
            summary.maps_failed,
            summary.panics,
            summary.operation_guards,
            summary.skipped_opcodes,
            summary.other_faults
        ),
        (3, 2, 1, 1, 1, 1)
    );
}

#[test]
fn a_game_fails_for_a_panic_a_skipped_opcode_or_a_fault() {
    let mut clean = report("Clean");
    judge(&mut clean, false);
    assert_eq!((clean.status, clean.faults()), (Status::Pass, 0));

    let mut panicked = report("Panicked");
    panicked.sweep.as_mut().unwrap().panics = 1;
    panicked.sweep.as_mut().unwrap().maps_failed = 1;
    judge(&mut panicked, false);
    assert_eq!(panicked.status, Status::Fail);
    assert!(panicked.reasons.iter().any(|r| r.contains("panic")));

    let mut skipping = report("Skipping");
    skipping.explore.as_mut().unwrap().skipped_opcodes = 2;
    judge(&mut skipping, false);
    assert_eq!((skipping.status, skipping.faults()), (Status::Fail, 2));

    let mut faulty = report("Faulty");
    faulty.explore.as_mut().unwrap().unique_faults = 1;
    judge(&mut faulty, false);
    assert_eq!(faulty.status, Status::Fail);

    let mut broken = report("Broken");
    broken
        .stage_errors
        .push(stage_error("sweep_maps", "timed out", false));
    judge(&mut broken, false);
    assert_eq!(broken.status, Status::Fail);
    assert_eq!(broken.reasons, ["sweep_maps: timed out"]);
}

#[test]
fn static_errors_fail_a_game_only_when_strict() {
    let mut noisy = report("Noisy");
    noisy.static_audit.as_mut().unwrap().errors = 7;
    judge(&mut noisy, false);
    assert_eq!(noisy.status, Status::Pass);
    judge(&mut noisy, true);
    assert_eq!(noisy.status, Status::Fail);
    // An unknown opcode is the engine's gap, strict or not.
    let mut unknown = report("Unknown");
    unknown.static_audit.as_mut().unwrap().unknown_opcodes = 1;
    judge(&mut unknown, false);
    assert_eq!(unknown.status, Status::Fail);
}

#[test]
fn the_table_and_the_dashboard_list_every_game() {
    let mut failing = report("Bad | Game");
    failing.sweep.as_mut().unwrap().maps_failed = 1;
    failing.sweep.as_mut().unwrap().panics = 1;
    judge(&mut failing, false);
    let mut skipped = report("Seen");
    skipped.status = Status::Skip;
    skipped.static_audit = None;
    skipped.sweep = None;
    skipped.explore = None;
    skipped.reasons = vec!["Pro game".to_owned()];
    let reports = [report("Fine"), failing, skipped];

    let table = render_table(&reports);
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines.len(), 2 + reports.len());
    assert!(lines[0].starts_with("Game"));
    assert!(lines[2].contains("0 err") && lines[2].contains("4/4 PASS"));
    assert!(lines[2].contains("5 maps, 22 msgs, 480 FPS") && lines[2].ends_with("PASS"));
    assert!(lines[3].contains("3/4 FAIL") && lines[3].ends_with("FAIL"));
    assert!(lines[4].ends_with("SKIP"));

    let markdown = render_markdown(&reports, &SaveReport::default());
    assert!(markdown.contains("3 game(s): 1 passed, 1 failed, 1 skipped."));
    assert!(markdown.contains("## Saves"));
    assert!(markdown.contains("| Fine | Data folder | 0 err | 4/4 PASS |"));
    assert!(markdown.contains("Bad \\| Game"), "pipes are escaped");
    assert!(markdown.contains("## Details"));
    assert!(markdown.contains("1 sweep panic(s)"));
}

#[test]
fn the_options_are_known() {
    let parse = |args: &[&str]| {
        let raw: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        Args::parse(
            &raw,
            &["--dir", "--filter", "--explore-ticks", "--jobs"],
            &["--no-build", "--strict-assets"],
            USAGE,
        )
    };
    let args = parse(&["--dir", "x", "--explore-ticks", "9", "--no-build"]).unwrap();
    assert_eq!(args.value("--dir"), Some("x"));
    assert_eq!(args.number("--explore-ticks", 0_u64), Ok(9));
    assert!(args.has("--no-build"));
    assert!(!args.has("--strict-assets"));
    assert!(parse(&["--strict-assets"]).unwrap().has("--strict-assets"));
    assert!(parse(&["--nope"]).is_err());
}

#[test]
fn a_key_or_protection_message_is_locked_not_broken() {
    assert!(looks_locked("exit 2: data is encrypted, key missing"));
    assert!(looks_locked("the Game.dat is protected"));
    assert!(looks_locked("no key"));
    assert!(!looks_locked("unexpected end of file"));
    assert!(!looks_locked("monkey business"));
}

#[test]
fn a_game_with_sealed_data_is_locked_and_not_run() {
    let settings = Settings {
        explore_ticks: 1,
        explore_maps: 1,
        lenient: true,
        sweep_ticks: 1,
        timeout: Duration::from_secs(1),
        strict_static: false,
        tools: PathBuf::from("nowhere"),
        work: PathBuf::from("nowhere"),
        sweep_jobs: 1,
    };
    let root = scratch("sealed");
    std::fs::create_dir_all(root.join("Sealed/Data")).unwrap();
    std::fs::write(root.join("Sealed/Data/BasicData.data"), b"x").unwrap();
    let game = classify(&root.join("Sealed")).unwrap();
    let mut report = GameReport::new(&game, "Sealed".to_owned());
    run_stages(&settings, &game, &mut report);
    report.fill_row();
    assert_eq!(report.status, Status::Locked);
    assert_eq!(
        (report.row.parse.as_str(), report.row.boot.as_str()),
        ("locked", "skipped")
    );
    assert_eq!(report.row.parse_error, "protected .data files");
    assert!(report.static_audit.is_none() && report.sweep.is_none());
    // A folder that vanished is `missing`.
    std::fs::remove_dir_all(&root).unwrap();
    let mut gone = GameReport::new(&game, "Sealed".to_owned());
    run_stages(&settings, &game, &mut gone);
    assert_eq!(gone.status, Status::Missing);
}

#[test]
fn a_boot_failure_fails_the_game_and_fills_the_columns() {
    let mut booted = report("Booted");
    booted.explore.as_mut().unwrap().failure = Some("tick 3: SkippedOpcode".to_owned());
    judge(&mut booted, false);
    booted.fill_row();
    assert_eq!(booted.status, Status::Fail);
    assert_eq!(booted.row.boot, "fail");
    assert_eq!(booted.row.boot_error, "tick 3: SkippedOpcode");
    assert_eq!((booted.row.parse.as_str(), booted.row.ticks), ("ok", 600));
}

#[test]
fn the_flat_columns_come_from_the_stages() {
    let mut busy = report("Busy");
    busy.sweep = Some(SweepSummary {
        maps_swept: 6,
        maps_failed: 2,
        maps_skipped: 3,
        panics: 1,
        skipped_opcodes: 4,
        ..SweepSummary::default()
    });
    busy.explore.as_mut().unwrap().skipped_opcodes = 1;
    busy.explore.as_mut().unwrap().unique_faults = 2;
    busy.stage_errors
        .push(stage_error("audit_game_static", "exit 101: boom", true));
    busy.static_audit = None;
    judge(&mut busy, false);
    busy.fill_row();
    let row = &busy.row;
    assert_eq!(
        (row.parse.as_str(), row.parse_error.as_str()),
        ("fail", "exit 101: boom")
    );
    assert_eq!(
        (row.maps_swept, row.maps_failed, row.maps_skipped),
        (6, 2, 3)
    );
    assert_eq!((row.panics, row.skipped_opcodes, row.faults), (2, 5, 2));
    assert_eq!((row.stop.as_str(), row.seconds), ("OutOfTicks", 1.5));
    // The results file keeps the names the corpus check always wrote.
    let value = serde_json::to_value(&busy).unwrap();
    for key in [
        "id",
        "layout",
        "state",
        "parse",
        "parse_error",
        "boot",
        "boot_error",
        "ticks",
        "stop",
        "maps_swept",
        "maps_failed",
        "maps_skipped",
        "panics",
        "skipped_opcodes",
        "faults",
        "seconds",
        "note",
    ] {
        assert!(value.get(key).is_some(), "{key}");
    }
    assert_eq!(value["state"], "fail");
    assert_eq!(value["layout"], "data-folder");
}

#[test]
fn strict_assets_make_a_stand_in_game_incomplete_not_failing() {
    let mut refused = report("Refused");
    let why = format!("exit 2: the game uses {STAND_IN} a tileset image");
    refused
        .stage_errors
        .push(stage_error("sweep_maps", &why, false));
    refused
        .stage_errors
        .push(stage_error("explore_game", &why, false));
    refused.explore = None;
    refused.sweep = None;
    judge(&mut refused, false);
    refused.fill_row();
    assert_eq!(refused.status, Status::Incomplete);
    assert_eq!(refused.row.note, "stand-in graphic: tileset image missing");
    // A panic on top of it is a failure.
    let mut crashed = report("Crashed");
    crashed
        .stage_errors
        .push(stage_error("sweep_maps", &why, false));
    crashed
        .stage_errors
        .push(stage_error("explore_game", "exit 101: x", true));
    judge(&mut crashed, false);
    assert_eq!(crashed.status, Status::Fail);
}

#[test]
fn saves_are_grouped_by_version_with_one_example_and_a_few_failures() {
    let root = PathBuf::from("corpus");
    let line = |file: &str, ok: bool, container: &str, magic: u64| {
        if ok {
            json!({"file": format!("corpus/{file}"), "ok": true, "size": 10,
                   "container": container, "version_magic": magic})
        } else {
            json!({"file": format!("corpus/{file}"), "ok": false, "container": container,
                   "version_magic": magic, "error": "bad"})
        }
    };
    let lines = [
        line("g/a.sav", true, "V3", 7),
        line("g/b.sav", true, "V3", 7),
        line("h/c.sav", false, "V3", 7),
        line("h/d.sav", false, "V3", 7),
        line("h/e.sav", false, "V3", 7),
        line("h/f.sav", false, "V3", 7),
        line("x.sav", true, "V2", 1),
        json!({"file": "corpus/broken.sav", "ok": false, "error": "short"}),
    ];
    let report = summarize_saves(&lines, std::slice::from_ref(&root));
    assert_eq!(report.files, 8);
    let v3 = &report.versions["V3/7"];
    assert_eq!((v3.count, v3.loaded, v3.failures.len()), (6, 2, 3));
    assert_eq!(v3.example.as_ref().unwrap().path, "g/a.sav");
    assert_eq!(report.versions["V2/1"].example.as_ref().unwrap().size, 10);
    let unreadable = &report.versions["unreadable/-"];
    assert_eq!((unreadable.count, unreadable.loaded), (1, 0));
    assert!(render_saves(&report).starts_with("saves: 8 file(s), V2/1 x1 (1 load)"));
    assert_eq!(
        render_saves(&SaveReport::default()),
        "saves: 0 file(s), none"
    );
}

#[test]
fn saves_are_found_in_nested_folders_and_frozen_once_per_version() {
    let root = scratch("saves");
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    std::fs::write(root.join("a/b/Save01.SAV"), b"one").unwrap();
    std::fs::write(root.join("a/note.txt"), b"x").unwrap();
    std::fs::write(root.join("top.sav"), b"two").unwrap();
    let mut found = Vec::new();
    find_saves(&root, &mut found);
    assert_eq!(found.len(), 2);

    let lines = [
        json!({"file": root.join("top.sav").to_string_lossy(), "ok": true, "size": 3,
               "container": "V2", "version_magic": 5}),
        json!({"file": root.join("a/b/Save01.SAV").to_string_lossy(), "ok": true, "size": 3,
               "container": "V2", "version_magic": 5}),
    ];
    let report = summarize_saves(&lines, std::slice::from_ref(&root));
    let frozen = root.join("frozen");
    assert_eq!(freeze_saves(&report, &frozen).unwrap(), 1);
    assert_eq!(std::fs::read(frozen.join("V2_5.sav")).unwrap(), b"two");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_counts_name_only_the_states_that_occur() {
    let mut locked = report("Sealed");
    locked.status = Status::Locked;
    let reports = [report("Fine"), locked];
    assert_eq!(
        render_counts(&reports),
        "2 game(s): 1 passed, 0 failed, 1 locked"
    );
}
