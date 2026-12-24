//! The panic hook, end to end: a real panic through the installed hook writes a sanitized
//! `crash.log` that names where the VM was. The hook is process-wide, so this file holds one test
//! and runs in a process of its own.

use std::panic::{AssertUnwindSafe, catch_unwind};

use wolf_core::crash_context;
use wolf_host::crash_report::{self, CRASH_LOG_FILE};
use wolf_host::session_log::{self, ExportHeader};

#[test]
fn a_panic_writes_a_sanitized_crash_log_with_the_vm_position() {
    let dir = std::env::temp_dir().join(format!("easywolf-crash-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(CRASH_LOG_FILE);

    // A user name that shows up in the panic message, as in a path from a library.
    let home = "/home/mallory".to_owned();
    crash_report::install_panic_hook(
        ExportHeader {
            app: "EasyWolf test".into(),
            platform: "test".into(),
            game: None,
            exported_at: None,
        },
        vec![home.clone()],
        crash_report::write_crash_file(path.clone()),
    );
    crash_report::set_game(Some("Hook Game".into()));
    crash_context::set_active_map(12);
    crash_context::record(12, 34, None, 5, 122, 1);
    session_log::clear();
    session_log::record(log::Level::Warn, "wolf_test", "before the crash");

    let result = catch_unwind(AssertUnwindSafe(|| {
        panic!("cannot open {home}/Games/Sample/Data");
    }));
    assert!(result.is_err());

    let report = std::fs::read_to_string(&path).expect("the hook wrote crash.log");
    for expected in [
        "# EasyWolf crash report",
        "game: Hook Game",
        "panic: cannot open ~/Games/Sample/Data",
        "active map id: 12",
        "  event id: 34",
        "  opcode index: 5",
        "  opcode: 122",
        "before the crash",
    ] {
        assert!(
            report.contains(expected),
            "missing {expected:?} in\n{report}"
        );
    }
    assert!(!report.contains("mallory"), "{report}");

    // The panic is in the session log too, for an export on a platform that lives on.
    assert!(
        session_log::lines()
            .iter()
            .any(|line| line.contains("wolf_crash")),
        "{:?}",
        session_log::lines()
    );

    // The next run adopts the report once.
    let adopted = crash_report::adopt_previous_crash(&path).expect("the report is adopted");
    assert!(adopted.contains("opcode index: 5"));
    std::fs::remove_dir_all(dir).unwrap();
}
