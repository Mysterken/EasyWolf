//! The desktop's side of the diagnostics: where `easywolf.log` and `crash.log` are written, the
//! panic hook that writes the latter, and the "Export Logs" action of the settings.
//!
//! The text itself (the session log, the crash report, the sanitizing) is
//! [`wolf_host::session_log`] and [`wolf_host::crash_report`]; this module only chooses files.
//! Both files go to the game's own folder, so that a player finds them beside the game; when that
//! folder cannot be written (a read-only disc, an archive opened in memory) the next place in
//! [`log_folders`] is tried.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use wolf_host::crash_report::{self, CRASH_LOG_FILE};
use wolf_host::session_log::{self, ExportHeader};

/// The name of the exported log.
pub const LOG_FILE: &str = "easywolf.log";

/// The folder of the game being played; the first place the files are tried in.
static GAME_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Tells the diagnostics which folder holds the game (`None` when it has none, such as an archive
/// read in memory).
pub fn set_game_folder(folder: Option<PathBuf>) {
    *GAME_FOLDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = folder;
}

fn game_folder() -> Option<PathBuf> {
    GAME_FOLDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The folders to try, best first: the game's own, the folder of the program, the working
/// folder, then the system's temporary folder. Absent and repeated ones are left out.
pub fn log_folders(
    game: Option<&Path>,
    exe_folder: Option<&Path>,
    working: Option<&Path>,
    temp: &Path,
) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in [game, exe_folder, working, Some(temp)]
        .into_iter()
        .flatten()
    {
        if !folders.iter().any(|seen| seen == folder) {
            folders.push(folder.to_path_buf());
        }
    }
    folders
}

fn current_folders() -> Vec<PathBuf> {
    let exe = std::env::current_exe().ok();
    let working = std::env::current_dir().ok();
    log_folders(
        game_folder().as_deref(),
        exe.as_deref().and_then(Path::parent),
        working.as_deref(),
        &std::env::temp_dir(),
    )
}

/// Writes `text` as `name` in the first of `folders` that takes it and returns where it went.
///
/// # Errors
///
/// No folder could be written; the message names the last failure.
pub fn write_first(folders: &[PathBuf], name: &str, text: &str) -> Result<PathBuf, String> {
    let mut last = String::from("no folder to write to");
    for folder in folders {
        let path = folder.join(name);
        match std::fs::write(&path, text) {
            Ok(()) => return Ok(path),
            Err(error) => last = format!("{}: {error}", folder.display()),
        }
    }
    Err(last)
}

/// Writes `bytes` as `name` in the first folder of the logs ([`current_folders`]) that takes
/// it: the developer's savestates and bug bundles.
///
/// # Errors
///
/// No folder could be written; the message names the last failure.
pub fn save_debug_file(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let mut last = String::from("no folder to write to");
    for folder in current_folders() {
        let path = folder.join(name);
        match std::fs::write(&path, bytes) {
            Ok(()) => return Ok(path),
            Err(error) => last = format!("{}: {error}", folder.display()),
        }
    }
    Err(last)
}

/// Reads `name` from the first folder of the logs that has it.
///
/// # Errors
///
/// No folder has the file, or it cannot be read.
pub fn read_debug_file(name: &str) -> Result<Vec<u8>, String> {
    let path = current_folders()
        .into_iter()
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
        .ok_or_else(|| format!("no {name} beside the logs"))?;
    std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Puts `text` on the system clipboard.
///
/// # Errors
///
/// There is no clipboard, or it refused the text.
pub fn clip_text(text: &str) -> Result<(), String> {
    set_clipboard_text(text)
}

/// The folders to hide in the log as `~`.
fn home_dirs() -> Vec<String> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .collect()
}

fn header(game: Option<String>) -> ExportHeader {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok());
    ExportHeader {
        app: format!("EasyWolf {}", env!("CARGO_PKG_VERSION")),
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        game,
        exported_at: unix.map(|unix| {
            format!(
                "{} UTC",
                wolf_host::calendar::Civil::from_unix(unix, 0).date_and_minute()
            )
        }),
    }
}

/// Installs the session log in front of `inner` (so that warnings and errors are kept whatever
/// the environment's filter says) and the panic hook that writes `crash.log`.
pub fn install(inner: Option<Box<dyn log::Log>>, inner_max: log::LevelFilter) {
    session_log::SessionLogger::install(inner, inner_max);
    let sink: Arc<crash_report::CrashSink> = Arc::new(|text: &str| {
        // The previous run's report, if it is still there, is replaced: one crash.log.
        if let Err(error) = write_first(&current_folders(), CRASH_LOG_FILE, text) {
            eprintln!("could not write {CRASH_LOG_FILE}: {error}");
        }
    });
    crash_report::install_panic_hook(header(None), home_dirs(), sink);
}

/// What "Export Logs" does: writes `easywolf.log` (with last run's crash report, if one was left)
/// and returns the line the settings show: where the file is, or why it could not be written.
pub fn export_logs(game: Option<String>) -> String {
    let folders = current_folders();
    let previous = folders
        .iter()
        .find_map(|folder| crash_report::adopt_previous_crash(&folder.join(CRASH_LOG_FILE)));
    let text = session_log::export_text(&header(game), previous.as_deref(), &home_dirs());
    match write_first(&folders, LOG_FILE, &text) {
        Ok(path) => format!(
            "Saved to {}",
            session_log::sanitize(&path.display().to_string(), &home_dirs())
        ),
        Err(error) => format!(
            "Could not save the log ({})",
            session_log::sanitize(&error, &home_dirs())
        ),
    }
}

/// The name of the file a copy is saved to when the clipboard cannot be had.
pub const COPY_FILE: &str = "easywolf-hud.txt";
/// The name of the file a copied report is saved to.
pub const REPORT_FILE: &str = "easywolf-hud-report.txt";

/// How a copy of the Developer HUD's panel ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyOutcome {
    /// The text is on the clipboard.
    Copied,
    /// The clipboard refused it and the text was saved to this file instead.
    Saved(PathBuf),
    /// Neither worked.
    Failed,
}

impl CopyOutcome {
    /// The word the chip shows.
    pub fn note(&self) -> &'static str {
        match self {
            Self::Copied => "Copied",
            Self::Saved(_) => "Saved",
            Self::Failed => "Failed",
        }
    }
}

/// Delivers `text`: to the clipboard through `clip`, else to a file through `save`.
pub fn deliver(
    text: &str,
    clip: impl FnOnce(&str) -> Result<(), String>,
    save: impl FnOnce(&str) -> Result<PathBuf, String>,
) -> CopyOutcome {
    match clip(text) {
        Ok(()) => CopyOutcome::Copied,
        Err(why) => match save(text) {
            Ok(path) => {
                log::warn!(
                    "clipboard not available ({why}); the copy was saved to {}",
                    session_log::sanitize(&path.display().to_string(), &home_dirs())
                );
                CopyOutcome::Saved(path)
            }
            Err(error) => {
                log::warn!("clipboard not available ({why}) and the copy not saved ({error})");
                CopyOutcome::Failed
            }
        },
    }
}

/// The system clipboard, kept for the life of the program: on X11 the text is served by the
/// program that set it, so dropping the clipboard would take the text away.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn set_clipboard_text(text: &str) -> Result<(), String> {
    use std::sync::Mutex;
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut held = CLIPBOARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_none() {
        *held = Some(arboard::Clipboard::new().map_err(|error| error.to_string())?);
    }
    let clipboard = held.as_mut().ok_or("no clipboard")?;
    clipboard
        .set_text(text.to_owned())
        .map_err(|error| error.to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn set_clipboard_text(_text: &str) -> Result<(), String> {
    Err("this platform has no clipboard".to_owned())
}

/// What the HUD's copy buttons do: puts `text` on the clipboard, or saves it as `file` beside the
/// logs when the clipboard cannot be had.
pub fn copy_text(text: &str, report: bool) -> CopyOutcome {
    let file = if report { REPORT_FILE } else { COPY_FILE };
    deliver(text, set_clipboard_text, |text| {
        write_first(&current_folders(), file, text)
    })
}

#[cfg(test)]
mod tests;
