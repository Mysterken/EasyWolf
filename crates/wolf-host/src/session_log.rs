//! The session log: the lines the engine logged this run, kept in memory so the player can export
//! them as `easywolf.log` from the settings and attach them to a bug report.
//!
//! The front ends already install a `log` logger of their own (stderr, logcat, the browser
//! console), and it stays off unless the player asks for output. [`SessionLogger`] sits in front
//! of it: it keeps every warning and error of every crate in a bounded ring whatever the filter
//! says, and forwards to the front end's logger what that logger's own filter lets through.
//!
//! Nothing here touches the file system, the clock or the platform: the front end decides where
//! an export goes ([`export_text`] only builds the text), so the module builds for wasm32.
//!
//! The exported text is sanitized ([`sanitize`]): the player's user name inside a path is
//! replaced before anything leaves the machine.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

/// The most lines the ring keeps. The oldest go first.
pub const MAX_LINES: usize = 3000;
/// The most bytes of text the ring keeps, and so the most an export holds of the log.
pub const MAX_BYTES: usize = 192 * 1024;
/// The longest a single line may be; a longer message is cut. A runaway message must not push
/// the rest of the log out.
pub const MAX_LINE_BYTES: usize = 2048;
/// The level the ring keeps whatever the front end's filter is.
pub const CAPTURE_LEVEL: LevelFilter = LevelFilter::Warn;

/// The kept lines, oldest first, and what they weigh.
struct Ring {
    lines: VecDeque<String>,
    bytes: usize,
    /// Lines pushed since the process began, kept ones and dropped ones alike.
    total: u64,
}

impl Ring {
    const fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            total: 0,
        }
    }

    fn push(&mut self, line: String) {
        self.total += 1;
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }
}

static RING: Mutex<Ring> = Mutex::new(Ring::new());

/// Locks the ring, going on with what a thread that panicked while holding it left: a crash
/// report must not be lost to a poisoned lock.
fn ring() -> std::sync::MutexGuard<'static, Ring> {
    RING.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `text` cut to at most `max` bytes on a character boundary, with an ellipsis when it was cut.
fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max.saturating_sub(3);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// One log line, `#<n> LEVEL target: message`, with line breaks inside the message folded to
/// `\n` so that a line stays a line.
fn format_line(number: u64, level: Level, target: &str, message: &str) -> String {
    let folded = message.replace("\r\n", "\\n").replace(['\r', '\n'], "\\n");
    clip(
        &format!("#{number} {level:<5} {target}: {folded}"),
        MAX_LINE_BYTES,
    )
}

/// Keeps one line in the ring. The front ends call it from their own loggers when they do not
/// use [`SessionLogger`].
pub fn record(level: Level, target: &str, message: &str) {
    let mut ring = ring();
    let number = ring.total + 1;
    ring.push(format_line(number, level, target, message));
}

/// Keeps `record` in the ring if it is a warning or an error.
pub fn capture(record: &Record<'_>) {
    if record.level() <= CAPTURE_LEVEL {
        self::record(record.level(), record.target(), &record.args().to_string());
    }
}

/// The kept lines, oldest first.
pub fn lines() -> Vec<String> {
    ring().lines.iter().cloned().collect()
}

/// The last `count` kept lines, oldest first.
pub fn recent_lines(count: usize) -> Vec<String> {
    let ring = ring();
    let skip = ring.lines.len().saturating_sub(count);
    ring.lines.iter().skip(skip).cloned().collect()
}

/// Empties the ring.
pub fn clear() {
    *ring() = Ring::new();
}

/// A `log` logger that keeps warnings and errors in the session ring and hands every record to
/// the front end's own logger, if it has one, when that logger's `enabled` says so.
pub struct SessionLogger {
    inner: Option<Box<dyn Log>>,
}

impl SessionLogger {
    /// A logger in front of `inner`; `None` keeps the ring and prints nothing.
    pub fn new(inner: Option<Box<dyn Log>>) -> Self {
        Self { inner }
    }

    /// The most verbose level the global `log` max level must be set to for this logger to see
    /// what `inner_max` (the front end's own filter) and the ring ask for.
    pub fn max_level(inner_max: LevelFilter) -> LevelFilter {
        inner_max.max(CAPTURE_LEVEL)
    }

    /// Installs this logger as the global one and sets the global max level to
    /// [`Self::max_level`]. Returns false when another logger already owns the slot, which is
    /// left alone.
    pub fn install(inner: Option<Box<dyn Log>>, inner_max: LevelFilter) -> bool {
        if log::set_boxed_logger(Box::new(Self::new(inner))).is_err() {
            return false;
        }
        log::set_max_level(Self::max_level(inner_max));
        true
    }
}

impl Log for SessionLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= CAPTURE_LEVEL
            || self
                .inner
                .as_ref()
                .is_some_and(|inner| inner.enabled(metadata))
    }

    fn log(&self, record: &Record<'_>) {
        capture(record);
        if let Some(inner) = &self.inner
            && inner.enabled(record.metadata())
        {
            inner.log(record);
        }
    }

    fn flush(&self) {
        if let Some(inner) = &self.inner {
            inner.flush();
        }
    }
}

/// Directory markers of a personal path and the character that ends the user's folder name.
const USER_MARKERS: [(&str, char); 3] = [("/home/", '/'), ("/users/", '/'), ("\\users\\", '\\')];

/// What a user name inside a path becomes.
pub const USER_PLACEHOLDER: &str = "<user>";

/// What a home directory becomes.
pub const HOME_PLACEHOLDER: &str = "~";

/// `text` with what identifies the person removed from the paths in it.
///
/// - Each of `home_dirs` (the home folder as the front end knows it) becomes `~`. The longest
///   goes first, and an empty one is ignored.
/// - The user's folder in `/home/<name>/`, `/Users/<name>/` and `C:\Users\<name>\` (any case,
///   either slash) becomes `<user>`, whoever the user is: a path in a message from a library,
///   or one left by another account, is covered too.
///
/// Anything else is left as it was: a game's own folder names are the game's, not the player's.
pub fn sanitize(text: &str, home_dirs: &[String]) -> String {
    let mut homes: Vec<&str> = home_dirs
        .iter()
        .map(String::as_str)
        .filter(|home| !home.trim_matches(['/', '\\']).is_empty())
        .collect();
    homes.sort_by_key(|home| std::cmp::Reverse(home.len()));
    let mut out = text.to_owned();
    for home in homes {
        let trimmed = home.trim_end_matches(['/', '\\']);
        out = out.replace(trimmed, HOME_PLACEHOLDER);
    }
    for (marker, end) in USER_MARKERS {
        out = replace_user_folder(&out, marker, end);
    }
    out
}

/// Replaces the folder name after each `marker` (matched without regard to case) with
/// [`USER_PLACEHOLDER`]. The name ends at `end` when the line has one after it, so a name with
/// a space in it is hidden whole. Otherwise (a path cut short in a message) it ends at the first
/// character that cannot belong to a name in prose.
fn replace_user_folder(text: &str, marker: &str, end: char) -> String {
    // ASCII lowercasing keeps every byte offset of the original.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(found) = lower[from..].find(marker) {
        let name_start = from + found + marker.len();
        out.push_str(&text[from..name_start]);
        let rest = &text[name_start..];
        let line = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
        let name_len = line.find(end).unwrap_or_else(|| {
            line.find(|c: char| c.is_whitespace() || "\"',:;)>".contains(c))
                .unwrap_or(line.len())
        });
        if name_len == 0 || &rest[..name_len] == USER_PLACEHOLDER {
            // Nothing to hide, or already hidden.
            from = name_start;
            continue;
        }
        out.push_str(USER_PLACEHOLDER);
        from = name_start + name_len;
    }
    out.push_str(&text[from..]);
    out
}

/// What the header of an exported log says about the build and the machine. The front end
/// fills it in; nothing here reads the environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportHeader {
    /// `"EASYWolf 0.1.0"`, say.
    pub app: String,
    /// The platform, such as `linux x86_64` or `android aarch64`.
    pub platform: String,
    /// The game being played, when a game is open.
    pub game: Option<String>,
    /// When the export was made, in the front end's words (the host has no clock of its own).
    pub exported_at: Option<String>,
}

/// The text of `easywolf.log`: a header, the crash of the previous run if there was one, and
/// the session's log, sanitized for `home_dirs`.
pub fn export_text(
    header: &ExportHeader,
    previous_crash: Option<&str>,
    home_dirs: &[String],
) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "# EASYWolf log");
    let _ = writeln!(text, "app: {}", header.app);
    let _ = writeln!(text, "platform: {}", header.platform);
    if let Some(game) = &header.game {
        let _ = writeln!(text, "game: {game}");
    }
    if let Some(when) = &header.exported_at {
        let _ = writeln!(text, "exported: {when}");
    }
    if let Some(crash) = previous_crash.filter(|crash| !crash.trim().is_empty()) {
        let _ = writeln!(text, "\n# Crash of the previous run\n{}", crash.trim_end());
    }
    let lines = lines();
    let _ = writeln!(text, "\n# Log ({} lines kept)", lines.len());
    if lines.is_empty() {
        let _ = writeln!(text, "(nothing was logged)");
    }
    for line in lines {
        let _ = writeln!(text, "{line}");
    }
    sanitize(&text, home_dirs)
}

#[cfg(test)]
mod tests;
