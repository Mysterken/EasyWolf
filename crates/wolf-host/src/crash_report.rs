//! The crash report: what a panic leaves behind as `crash.log`.
//!
//! A panic hook ([`install_panic_hook`]) builds a short, sanitized text from what is known at the
//! moment of the panic: the message and place, the backtrace, the map the player was on, the last
//! command the event VM started (map, event, common event, opcode index, opcode) and the tail of
//! the session log. The text goes to a *sink* the front end supplies, so the file system, the
//! console or a browser's storage are the front end's to pick; [`write_crash_file`] is the sink of
//! the native front ends.
//!
//! The report is sanitized with [`crate::session_log::sanitize`] before it reaches the sink, and
//! the sink is the only thing that leaves the process: no report is ever sent anywhere.
//!
//! Release builds abort on panic (`panic = "abort"` in the workspace manifest). The hook still
//! runs first, which is why the report is written there and not afterwards.

use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use wolf_core::crash_context::{self, VmPosition};

use crate::session_log::{self, ExportHeader};

/// The name of the report file, beside the logs.
pub const CRASH_LOG_FILE: &str = "crash.log";

/// How many lines of the session log a report quotes.
pub const RECENT_LOG_LINES: usize = 40;

/// The most lines of backtrace a report keeps.
pub const MAX_BACKTRACE_LINES: usize = 80;

/// What a panic said, the way the hook finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanicFacts {
    /// The panic message.
    pub message: String,
    /// `file:line:column`, when the panic knows where it happened.
    pub location: Option<String>,
    /// The panicking thread's name, if it has one.
    pub thread: Option<String>,
    /// The backtrace as text.
    pub backtrace: String,
}

impl PanicFacts {
    /// The facts of `info`, with `backtrace` as captured by the caller.
    pub fn of(info: &PanicHookInfo<'_>, thread: Option<String>, backtrace: String) -> Self {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|message| (*message).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(a panic with no message)".to_owned());
        Self {
            message,
            location: info
                .location()
                .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column())),
            thread,
            backtrace,
        }
    }
}

/// The text of the report. Pure: everything it says is passed in, so a test can compare it.
///
/// `header` names the build and the game, `vm` is the last command the event VM started,
/// `active_map` the map the player was on, `recent_log` the last lines of the session log. The
/// text is sanitized for `home_dirs`.
pub fn build_report(
    header: &ExportHeader,
    facts: &PanicFacts,
    active_map: Option<u32>,
    vm: Option<VmPosition>,
    recent_log: &[String],
    home_dirs: &[String],
) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "# EasyWolf crash report");
    let _ = writeln!(text, "app: {}", header.app);
    let _ = writeln!(text, "platform: {}", header.platform);
    if let Some(game) = &header.game {
        let _ = writeln!(text, "game: {game}");
    }
    let _ = writeln!(text, "\npanic: {}", facts.message.trim_end());
    if let Some(location) = &facts.location {
        let _ = writeln!(text, "location: {location}");
    }
    let _ = writeln!(
        text,
        "thread: {}",
        facts.thread.as_deref().unwrap_or("(unnamed)")
    );

    let _ = writeln!(text, "\n## Game position");
    match active_map {
        Some(map) => {
            let _ = writeln!(text, "active map id: {map}");
        }
        None => {
            let _ = writeln!(text, "active map id: none (no game was running)");
        }
    }
    match vm {
        Some(vm) => {
            let _ = writeln!(text, "event VM, last command started:");
            let _ = writeln!(text, "  map id: {}", vm.map_id);
            let _ = writeln!(text, "  event id: {}", vm.event_id);
            match vm.common_event {
                Some(id) => {
                    let _ = writeln!(text, "  common event id: {id}");
                }
                None => {
                    let _ = writeln!(text, "  common event id: none (a map event)");
                }
            }
            let _ = writeln!(text, "  opcode index: {}", vm.line);
            let _ = writeln!(text, "  opcode: {}", vm.opcode);
            let _ = writeln!(text, "  call depth: {}", vm.depth);
            let _ = writeln!(text, "  commands run: {}", vm.commands_run);
        }
        None => {
            let _ = writeln!(text, "event VM: no command had started");
        }
    }

    let _ = writeln!(text, "\n## Backtrace");
    let backtrace: Vec<&str> = facts.backtrace.lines().collect();
    for line in backtrace.iter().take(MAX_BACKTRACE_LINES) {
        let _ = writeln!(text, "{line}");
    }
    if backtrace.len() > MAX_BACKTRACE_LINES {
        let _ = writeln!(
            text,
            "... {} more lines",
            backtrace.len() - MAX_BACKTRACE_LINES
        );
    }

    let _ = writeln!(text, "\n## Recent log");
    if recent_log.is_empty() {
        let _ = writeln!(text, "(nothing was logged)");
    }
    for line in recent_log {
        let _ = writeln!(text, "{line}");
    }
    session_log::sanitize(&text, home_dirs)
}

/// Where a report goes: the front end's choice. Called with the finished, sanitized text.
pub type CrashSink = dyn Fn(&str) + Send + Sync;

/// The game's name, for the report's header. Set by the front end when a game opens.
static GAME: Mutex<Option<String>> = Mutex::new(None);

/// Tells reports which game is open (`None` for none, such as in a launcher).
pub fn set_game(title: Option<String>) {
    *GAME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = title;
}

/// The game set by [`set_game`].
pub fn game() -> Option<String> {
    GAME.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Installs the panic hook. The previous hook (the default one, which prints the message) still
/// runs afterwards.
///
/// `header` is the build's identity; the game's name is filled in at the time of the panic
/// ([`set_game`]). `home_dirs` are the folders to hide as `~` (see
/// [`crate::session_log::sanitize`]). A report is also kept in the session log, so that
/// "Export Logs" on a platform that survives the panic carries it.
pub fn install_panic_hook(header: ExportHeader, home_dirs: Vec<String>, sink: Arc<CrashSink>) {
    // A panic while a report is being written must not start another report.
    static WRITING: AtomicBool = AtomicBool::new(false);

    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if !WRITING.swap(true, Ordering::SeqCst) {
            // The hook cannot unwind out of a panic that is already under way: a failure in the
            // report is the report's own loss.
            let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                let thread = std::thread::current().name().map(str::to_owned);
                let facts = PanicFacts::of(info, thread, Backtrace::force_capture().to_string());
                let mut header = header.clone();
                header.game = game();
                let text = build_report(
                    &header,
                    &facts,
                    crash_context::active_map(),
                    crash_context::last_position(),
                    &session_log::recent_lines(RECENT_LOG_LINES),
                    &home_dirs,
                );
                session_log::record(
                    log::Level::Error,
                    "wolf_crash",
                    &format!(
                        "panic: {}",
                        facts.message.lines().next().unwrap_or_default()
                    ),
                );
                sink(&text);
            }));
            WRITING.store(false, Ordering::SeqCst);
        }
        previous(info);
    }));
}

/// The sink of the native front ends: writes the report to `path`, replacing the last one. A
/// folder that is missing is made; a write that fails is reported on stderr and given up, since a
/// panic hook has no one to tell.
pub fn write_crash_file(path: PathBuf) -> Arc<CrashSink> {
    Arc::new(move |text: &str| {
        if let Some(folder) = path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Err(error) = std::fs::write(&path, text) {
            eprintln!("could not write {}: {error}", path.display());
        }
    })
}

/// The report the last run left at `path`, if there is one. The file is renamed to
/// `<name>.previous` so that the next run's export does not carry a crash that is already old;
/// the text is returned for [`session_log::export_text`].
pub fn adopt_previous_crash(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut kept = path.as_os_str().to_owned();
    kept.push(".previous");
    // The text is in hand: a rename that fails costs only the copy on disk.
    let _ = std::fs::rename(path, PathBuf::from(kept));
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests;
