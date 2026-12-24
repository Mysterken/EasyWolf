//! The Android app's side of the diagnostics: where the crash report is kept, the panic hook that
//! writes it, and the text "Export Logs" hands to the system's share sheet.
//!
//! The text is [`wolf_host::session_log`] and [`wolf_host::crash_report`]. A crash report is kept
//! in the app's private files folder, so no storage permission is needed, and the next export
//! carries it ([`wolf_host::crash_report::adopt_previous_crash`]).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use wolf_host::crash_report::{self, CRASH_LOG_FILE};
use wolf_host::session_log::{self, ExportHeader};

/// The most of the export the share sheet is handed. An intent travels through the binder, whose
/// transactions share about a megabyte; the newest lines are what a report needs, so the oldest
/// are cut.
pub const SHARE_LIMIT: usize = 256 * 1024;

/// The title of the share sheet.
pub const SHARE_SUBJECT: &str = "EasyWolf log";

/// The app's private files folder, where `crash.log` is kept.
static FILES_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Tells the diagnostics the app's private files folder.
pub fn set_files_dir(dir: Option<PathBuf>) {
    *FILES_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
}

fn crash_path() -> Option<PathBuf> {
    FILES_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|dir| dir.join(CRASH_LOG_FILE))
}

fn header(game: Option<String>) -> ExportHeader {
    ExportHeader {
        app: format!("EasyWolf {} (android)", env!("CARGO_PKG_VERSION")),
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        game,
        exported_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
            .map(|unix| {
                format!(
                    "{} UTC",
                    wolf_host::calendar::Civil::from_unix(unix, 0).date_and_minute()
                )
            }),
    }
}

/// `text` cut to at most `limit` bytes, keeping the end and starting on a line.
pub fn keep_tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    let tail = tail.find('\n').map_or(tail, |newline| &tail[newline + 1..]);
    format!("(the start of the log was cut)\n{tail}")
}

/// Installs the session log in front of `inner` (the logcat logger) and the panic hook that
/// keeps `crash.log`. The hook in force before (the one that writes to logcat) still runs after.
pub fn install(inner: Option<Box<dyn log::Log>>, inner_max: log::LevelFilter) {
    session_log::SessionLogger::install(inner, inner_max);
    let sink: Arc<crash_report::CrashSink> = Arc::new(|text: &str| {
        if let Some(path) = crash_path()
            && let Err(error) = std::fs::write(&path, text)
        {
            log::error!("could not write {}: {error}", path.display());
        }
    });
    crash_report::install_panic_hook(header(None), Vec::new(), sink);
}

/// The text "Export Logs" shares: the log, with the last run's crash report on top.
pub fn share_text(game: Option<String>) -> String {
    let previous = crash_path().and_then(|path| crash_report::adopt_previous_crash(&path));
    let text = session_log::export_text(&header(game), previous.as_deref(), &[]);
    keep_tail(&text, SHARE_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_text_is_shared_whole() {
        assert_eq!(keep_tail("a\nb\n", 100), "a\nb\n");
    }

    #[test]
    fn a_long_text_keeps_its_end_from_a_whole_line() {
        let text = "line one\nline two\nline three\n";
        let cut = keep_tail(text, 20);
        assert_eq!(cut, "(the start of the log was cut)\nline three\n");
        assert!(cut.len() <= 20 + "(the start of the log was cut)\n".len());
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        let text = "あいうえお\nかきくけこ\n";
        let cut = keep_tail(text, 20);
        assert!(cut.ends_with("かきくけこ\n"), "{cut}");
    }

    #[test]
    fn a_crash_report_in_the_files_folder_leads_the_next_export_once() {
        let dir =
            std::env::temp_dir().join(format!("easywolf-android-diag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        set_files_dir(Some(dir.clone()));
        std::fs::write(
            dir.join(CRASH_LOG_FILE),
            "# EasyWolf crash report\npanic: boom\n",
        )
        .unwrap();

        let first = share_text(Some("Sample".into()));
        assert!(
            first.contains("# Crash of the previous run\n# EasyWolf crash report"),
            "{first}"
        );
        assert!(first.contains("game: Sample"));
        let second = share_text(None);
        assert!(!second.contains("previous run"), "taken once");

        set_files_dir(None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
