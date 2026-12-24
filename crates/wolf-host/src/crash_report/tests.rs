use super::*;

fn header() -> ExportHeader {
    ExportHeader {
        app: "EasyWolf 0.1.0".into(),
        platform: "linux x86_64".into(),
        game: Some("Sample Game".into()),
        exported_at: None,
    }
}

fn facts() -> PanicFacts {
    PanicFacts {
        message: "index out of bounds: the len is 3 but the index is 7".into(),
        location: Some("/home/alice/EasyWolf/crates/wolf-core/src/event.rs:120:9".into()),
        thread: Some("main".into()),
        backtrace: "   0: wolf_core::event::run\n             at /home/alice/EasyWolf/x.rs:1\n"
            .into(),
    }
}

fn vm() -> VmPosition {
    VmPosition {
        map_id: 12,
        event_id: 34,
        common_event: Some(7),
        line: 5,
        opcode: 122,
        depth: 2,
        commands_run: 9001,
    }
}

fn homes() -> Vec<String> {
    vec!["/home/alice".into()]
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("easywolf-crash-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_report_names_the_map_event_opcode_index_and_the_panic() {
    let log = vec!["#1 WARN  wolf_host::assets: slow".to_owned()];
    let text = build_report(&header(), &facts(), Some(12), Some(vm()), &log, &homes());
    assert!(
        text.starts_with("# EasyWolf crash report\napp: EasyWolf 0.1.0\n"),
        "{text}"
    );
    for expected in [
        "platform: linux x86_64\n",
        "game: Sample Game\n",
        "panic: index out of bounds: the len is 3 but the index is 7\n",
        "thread: main\n",
        "active map id: 12\n",
        "  map id: 12\n",
        "  event id: 34\n",
        "  common event id: 7\n",
        "  opcode index: 5\n",
        "  opcode: 122\n",
        "  call depth: 2\n",
        "  commands run: 9001\n",
        "#1 WARN  wolf_host::assets: slow\n",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in\n{text}");
    }
}

#[test]
fn a_map_event_has_no_common_event_and_a_cold_start_has_no_position() {
    let mut position = vm();
    position.common_event = None;
    let text = build_report(&header(), &facts(), Some(1), Some(position), &[], &homes());
    assert!(text.contains("common event id: none (a map event)"));
    let cold = build_report(&header(), &facts(), None, None, &[], &homes());
    assert!(cold.contains("active map id: none"));
    assert!(cold.contains("event VM: no command had started"));
    assert!(cold.contains("(nothing was logged)"));
}

#[test]
fn the_report_hides_the_players_name_in_every_path() {
    let log = vec!["#2 ERROR t: opened /home/alice/Games/x".to_owned()];
    let text = build_report(&header(), &facts(), None, None, &log, &homes());
    assert!(!text.contains("alice"), "{text}");
    assert!(text.contains("location: ~/EasyWolf/crates/wolf-core/src/event.rs:120:9"));
    assert!(text.contains("opened ~/Games/x"));
    // Another account's folder is hidden too, home dirs or not.
    let other = build_report(
        &header(),
        &PanicFacts {
            location: Some("/Users/bob/.cargo/registry/src/x.rs:1:1".into()),
            ..facts()
        },
        None,
        None,
        &[],
        &[],
    );
    assert!(other.contains("/Users/<user>/.cargo"), "{other}");
}

#[test]
fn a_long_backtrace_is_cut_and_says_how_much() {
    let backtrace = (0..MAX_BACKTRACE_LINES + 30)
        .map(|n| format!("frame {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let text = build_report(
        &header(),
        &PanicFacts {
            backtrace,
            ..facts()
        },
        None,
        None,
        &[],
        &[],
    );
    assert!(text.contains(&format!("frame {}", MAX_BACKTRACE_LINES - 1)));
    assert!(!text.contains(&format!("frame {MAX_BACKTRACE_LINES}\n")));
    assert!(text.contains("... 30 more lines"));
}

#[test]
fn a_panic_with_no_thread_name_or_place_still_reports() {
    let text = build_report(
        &header(),
        &PanicFacts {
            location: None,
            thread: None,
            ..facts()
        },
        None,
        None,
        &[],
        &[],
    );
    assert!(text.contains("thread: (unnamed)"));
    assert!(!text.contains("location:"));
}

#[test]
fn the_file_sink_writes_and_replaces_the_report_and_makes_the_folder() {
    let dir = scratch("sink");
    let path = dir.join("logs").join(CRASH_LOG_FILE);
    let sink = write_crash_file(path.clone());
    sink("first");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
    sink("second");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_report_from_the_last_run_is_taken_once_and_kept_aside() {
    let dir = scratch("previous");
    let path = dir.join(CRASH_LOG_FILE);
    assert_eq!(adopt_previous_crash(&path), None, "no report, none adopted");

    std::fs::write(&path, "# EasyWolf crash report\npanic: x\n").unwrap();
    assert_eq!(
        adopt_previous_crash(&path).as_deref(),
        Some("# EasyWolf crash report\npanic: x\n")
    );
    assert!(!path.exists(), "moved aside");
    assert!(dir.join("crash.log.previous").exists());
    assert_eq!(adopt_previous_crash(&path), None, "taken once");

    std::fs::write(&path, "  \n").unwrap();
    assert_eq!(
        adopt_previous_crash(&path),
        None,
        "a blank report is nothing"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_game_name_is_set_and_cleared() {
    // Only this test touches the name in this process.
    set_game(Some("Sample Game".into()));
    assert_eq!(game().as_deref(), Some("Sample Game"));
    set_game(None);
    assert_eq!(game(), None);
}
