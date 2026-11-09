use std::sync::{Arc, Mutex};

use super::*;

/// The ring is process-wide: the tests that use it take turns.
static RING_LOCK: Mutex<()> = Mutex::new(());

fn with_empty_ring() -> std::sync::MutexGuard<'static, ()> {
    let guard = RING_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    clear();
    guard
}

fn homes(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn the_ring_keeps_the_newest_lines_up_to_its_limit() {
    let _ring = with_empty_ring();
    for n in 0..MAX_LINES + 25 {
        record(Level::Warn, "wolf_test", &format!("message {n}"));
    }
    let kept = lines();
    assert_eq!(kept.len(), MAX_LINES);
    assert!(kept[0].ends_with("message 25"), "{}", kept[0]);
    assert!(
        kept[MAX_LINES - 1].ends_with(&format!("message {}", MAX_LINES + 24)),
        "{}",
        kept[MAX_LINES - 1]
    );
}

#[test]
fn the_ring_keeps_no_more_bytes_than_its_budget() {
    let _ring = with_empty_ring();
    let message = "x".repeat(1500);
    for _ in 0..1000 {
        record(Level::Error, "wolf_test", &message);
    }
    let total: usize = lines().iter().map(String::len).sum();
    assert!(total <= MAX_BYTES, "{total} bytes kept");
    assert!(!lines().is_empty());
}

#[test]
fn line_numbers_count_every_line_even_the_dropped_ones() {
    let _ring = with_empty_ring();
    for n in 0..MAX_LINES + 5 {
        record(Level::Warn, "t", &n.to_string());
    }
    let last = lines().pop().expect("a line is kept");
    assert!(last.starts_with(&format!("#{} ", MAX_LINES + 5)), "{last}");
}

#[test]
fn a_line_stays_one_line_and_a_runaway_message_is_cut_on_a_character() {
    assert_eq!(
        format_line(1, Level::Warn, "t", "a\nb\r\nc\rd"),
        "#1 WARN  t: a\\nb\\nc\\nd"
    );
    let long = "あ".repeat(MAX_LINE_BYTES);
    let line = format_line(2, Level::Error, "t", &long);
    assert!(line.len() <= MAX_LINE_BYTES, "{} bytes", line.len());
    assert!(line.ends_with("..."));
    assert!(std::str::from_utf8(line.as_bytes()).is_ok());
}

#[test]
fn recent_lines_are_the_tail_oldest_first() {
    let _ring = with_empty_ring();
    for n in 0..10 {
        record(Level::Warn, "t", &n.to_string());
    }
    let tail = recent_lines(3);
    assert_eq!(tail.len(), 3);
    assert!(
        tail[0].ends_with(": 7") && tail[2].ends_with(": 9"),
        "{tail:?}"
    );
    assert_eq!(recent_lines(100).len(), 10);
}

/// A record at `level` for the logger tests.
fn emit(logger: &SessionLogger, level: Level, message: &str) {
    logger.log(
        &Record::builder()
            .level(level)
            .target("wolf_test")
            .args(format_args!("{message}"))
            .build(),
    );
}

/// An inner logger that remembers what it was handed, and answers `enabled` as told.
struct Recording {
    seen: Arc<Mutex<Vec<String>>>,
    up_to: LevelFilter,
}

impl Log for Recording {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.up_to
    }

    fn log(&self, record: &Record<'_>) {
        self.seen.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

#[test]
fn warnings_and_errors_are_kept_whatever_the_front_end_logger_says() {
    let _ring = with_empty_ring();
    let logger = SessionLogger::new(None);
    emit(&logger, Level::Error, "boom");
    emit(&logger, Level::Warn, "careful");
    emit(&logger, Level::Info, "chatter");
    emit(&logger, Level::Debug, "noise");
    let kept = lines();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept[0].contains("ERROR") && kept[0].ends_with("boom"));
    assert!(kept[1].contains("WARN") && kept[1].ends_with("careful"));
}

#[test]
fn the_front_end_logger_gets_what_its_own_filter_allows() {
    let _ring = with_empty_ring();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let logger = SessionLogger::new(Some(Box::new(Recording {
        seen: Arc::clone(&seen),
        up_to: LevelFilter::Info,
    })));
    emit(&logger, Level::Warn, "w");
    emit(&logger, Level::Info, "i");
    emit(&logger, Level::Debug, "d");
    assert_eq!(*seen.lock().unwrap(), ["w", "i"]);
    // Only the warning is kept: info is the front end's to print, not the ring's.
    assert_eq!(lines().len(), 1);
}

#[test]
fn the_logger_is_enabled_for_a_warning_without_a_front_end_logger_and_not_for_info() {
    let logger = SessionLogger::new(None);
    let at = |level| Metadata::builder().level(level).target("t").build();
    assert!(logger.enabled(&at(Level::Warn)));
    assert!(!logger.enabled(&at(Level::Info)));
    let chatty = SessionLogger::new(Some(Box::new(Recording {
        seen: Arc::default(),
        up_to: LevelFilter::Trace,
    })));
    assert!(chatty.enabled(&at(Level::Trace)));
}

#[test]
fn the_global_level_is_the_more_verbose_of_the_two() {
    assert_eq!(SessionLogger::max_level(LevelFilter::Off), CAPTURE_LEVEL);
    assert_eq!(
        SessionLogger::max_level(LevelFilter::Trace),
        LevelFilter::Trace
    );
    assert_eq!(SessionLogger::max_level(LevelFilter::Error), CAPTURE_LEVEL);
}

#[test]
fn a_home_folder_becomes_a_tilde() {
    let text = "loaded /home/dana/games/Sample/Data and /home/dana/.config/easywolf";
    assert_eq!(
        sanitize(text, &homes(&["/home/dana"])),
        "loaded ~/games/Sample/Data and ~/.config/easywolf"
    );
}

#[test]
fn the_longest_home_goes_first_and_an_empty_one_is_ignored() {
    let text = "/home/dana/work/x";
    assert_eq!(
        sanitize(text, &homes(&["", "/", "/home", "/home/dana/work"])),
        "~/x"
    );
}

#[test]
fn a_user_folder_is_hidden_whoever_the_user_is() {
    assert_eq!(
        sanitize("open /home/alice/a.png failed", &[]),
        "open /home/<user>/a.png failed"
    );
    assert_eq!(
        sanitize("C:\\Users\\Alice Smith\\Documents\\g", &[]),
        "C:\\Users\\<user>\\Documents\\g"
    );
    assert_eq!(
        sanitize("c:\\USERS\\bob\\AppData\\Local", &[]),
        "c:\\USERS\\<user>\\AppData\\Local"
    );
    assert_eq!(
        sanitize("/Users/carol/Library/Logs and C:/Users/dave/x", &[]),
        "/Users/<user>/Library/Logs and C:/Users/<user>/x"
    );
}

#[test]
fn a_path_cut_short_hides_the_name_and_keeps_the_sentence() {
    assert_eq!(
        sanitize("cannot read /home/alice: no such file", &[]),
        "cannot read /home/<user>: no such file"
    );
    assert_eq!(
        sanitize("path \"/home/alice\" is not a folder", &[]),
        "path \"/home/<user>\" is not a folder"
    );
}

#[test]
fn what_is_not_personal_is_left_alone() {
    let text =
        "/storage/emulated/0/Games/Sample /data/user/0/com.easywolf.engine/files C:\\Games\\Sample";
    assert_eq!(sanitize(text, &[]), text);
    // Already hidden stays hidden, and a bare marker has no name to hide.
    assert_eq!(
        sanitize("/home/<user>/x and /home/", &[]),
        "/home/<user>/x and /home/"
    );
}

#[test]
fn sanitizing_twice_changes_nothing_more() {
    let once = sanitize("/home/alice/a C:\\Users\\bob\\b", &homes(&["/home/alice"]));
    assert_eq!(sanitize(&once, &homes(&["/home/alice"])), once);
}

#[test]
fn an_export_has_a_header_the_previous_crash_and_the_log_with_no_personal_path() {
    let _ring = with_empty_ring();
    record(
        Level::Warn,
        "wolf_host::assets",
        "cannot read /home/alice/g/pic.png",
    );
    record(Level::Error, "wolf_core::x", "second");
    let header = ExportHeader {
        app: "EASYWolf 0.1.0".into(),
        platform: "linux x86_64".into(),
        game: Some("Sample Game".into()),
        exported_at: Some("2026-11-09 10:00 UTC".into()),
    };
    let text = export_text(
        &header,
        Some("panic at /home/alice/src/x.rs:1\n"),
        &homes(&["/home/alice"]),
    );
    assert!(text.starts_with("# EASYWolf log\napp: EASYWolf 0.1.0\nplatform: linux x86_64\n"));
    assert!(text.contains("game: Sample Game\nexported: 2026-11-09 10:00 UTC\n"));
    assert!(text.contains("# Crash of the previous run\npanic at ~/src/x.rs:1\n"));
    assert!(text.contains("# Log (2 lines kept)"));
    assert!(text.contains("cannot read ~/g/pic.png"));
    assert!(!text.contains("alice"), "{text}");
}

#[test]
fn an_export_of_an_empty_log_says_so_and_a_blank_crash_is_left_out() {
    let _ring = with_empty_ring();
    let text = export_text(&ExportHeader::default(), Some("  \n"), &[]);
    assert!(text.contains("(nothing was logged)"));
    assert!(!text.contains("previous run"));
}
