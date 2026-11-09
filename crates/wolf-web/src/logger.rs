//! The engine's `log` output in the browser's developer-tools console, switched on by
//! a filter the page asks for.
//!
//! The filter is looked for, in order, in:
//! 1. the page's query string, `?log=...` or `?easywolf_log=...`;
//! 2. `sessionStorage["EASYWOLF_LOG"]`;
//! 3. `localStorage["EASYWOLF_LOG"]`;
//!
//! and [`set_log_filter`] (or [`crate::WebGame::set_log_filter`]) sets it from
//! script at any time, replacing what those found. Its words are the
//! desktop's (`wolf-desktop`'s `logger`):
//! - the telemetry shortcuts `vm` (`wolf_vm` at trace), `var` (`wolf_var` at
//!   debug) and `xfer` (`wolf_xfer` at info);
//! - a level (`error`, `warn`, `info`, `debug`, `trace`), or `1` / `true` for
//!   trace: every `wolf_*` target at that level;
//! - `target=level`, for any target.
//!
//! A record is written as `[target] message`.

use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use log::{Level, LevelFilter, Log, Metadata, Record};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

/// The storage key of the filter.
pub const STORAGE_KEY: &str = "EASYWOLF_LOG";
/// The query parameters of the filter, in order of priority.
pub const QUERY_KEYS: [&str; 2] = ["log", "easywolf_log"];

/// The prefix of every engine crate's log target.
const ENGINE_PREFIX: &str = "wolf_";

/// A level for the targets that start with `prefix`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Directive {
    prefix: String,
    level: LevelFilter,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Filter {
    directives: Vec<Directive>,
}

impl Filter {
    /// Parses `spec`; a bare level applies to the engine's targets. Unknown
    /// words are ignored; `None` when nothing in `spec` is usable.
    fn parse(spec: &str) -> Option<Self> {
        let mut directives = Vec::new();
        for word in spec.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            let (prefix, level) = match word {
                "vm" => ("wolf_vm", LevelFilter::Trace),
                "var" => ("wolf_var", LevelFilter::Debug),
                "xfer" => ("wolf_xfer", LevelFilter::Info),
                "1" | "true" => (ENGINE_PREFIX, LevelFilter::Trace),
                _ => match word.split_once('=') {
                    Some((target, level)) => match level.trim().parse() {
                        Ok(level) => (target.trim(), level),
                        Err(_) => continue,
                    },
                    None => match word.parse() {
                        Ok(level) => (ENGINE_PREFIX, level),
                        Err(_) => continue,
                    },
                },
            };
            directives.push(Directive {
                prefix: prefix.to_owned(),
                level,
            });
        }
        (!directives.is_empty()).then_some(Self { directives })
    }

    /// The level for `target`: the longest matching prefix wins, then the
    /// last directive of that length.
    fn level_for(&self, target: &str) -> LevelFilter {
        self.directives
            .iter()
            .filter(|d| target.starts_with(&d.prefix))
            .max_by_key(|d| d.prefix.len())
            .map_or(LevelFilter::Off, |d| d.level)
    }

    /// The most verbose level any directive asks for.
    fn max_level(&self) -> LevelFilter {
        self.directives
            .iter()
            .map(|d| d.level)
            .max()
            .unwrap_or(LevelFilter::Off)
    }
}

/// The value of the first of `keys` that `search` (a `location.search`, with
/// or without its `?`) holds, percent-decoded.
fn query_value(search: &str, keys: &[&str]) -> Option<String> {
    let pairs: Vec<(&str, &str)> = search
        .trim_start_matches('?')
        .split('&')
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
        .collect();
    keys.iter().find_map(|key| {
        pairs
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| percent_decode(value))
    })
}

/// `value` with its `%XX` escapes and `+` (a space) decoded; a malformed
/// escape stays as written.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = match (bytes[i], bytes.get(i + 1..i + 3)) {
            (b'%', Some(hex)) => std::str::from_utf8(hex)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok()),
            _ => None,
        };
        match (bytes[i], escaped) {
            (_, Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', None) => {
                out.push(b' ');
                i += 1;
            }
            (byte, None) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The filter the page's three places ask for: the first with something
/// usable in it.
fn discover(search: Option<&str>, session: Option<&str>, local: Option<&str>) -> Option<Filter> {
    search
        .and_then(|search| query_value(search, &QUERY_KEYS))
        .iter()
        .map(String::as_str)
        .chain(session)
        .chain(local)
        .find_map(Filter::parse)
}

/// Which `console` method a record of `level` goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsoleMethod {
    Error,
    Warn,
    Info,
    Log,
}

impl ConsoleMethod {
    /// `Debug` and `Trace` go to `console.log`: browsers hide `console.debug`
    /// (the developer tools' "Verbose") by default, which would make a filter that was
    /// asked for look broken.
    fn of(level: Level) -> Self {
        match level {
            Level::Error => Self::Error,
            Level::Warn => Self::Warn,
            Level::Info => Self::Info,
            Level::Debug | Level::Trace => Self::Log,
        }
    }
}

/// The filter in force and whether script set it, which the page's places
/// then no longer replace.
struct State {
    filter: Filter,
    explicit: bool,
}

static STATE: RwLock<State> = RwLock::new(State {
    filter: Filter {
        directives: Vec::new(),
    },
    explicit: false,
});

/// Whether the session logger is the process's logger.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Writes the records of [`STATE`]'s filter to the console. The session log
/// ([`wolf_host::session_log`]) sits in front of it, keeping warnings and errors for the
/// "Export Logs" download whatever the filter says.
struct WebLogger;

impl Log for WebLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        STATE
            .read()
            .is_ok_and(|state| metadata.level() <= state.filter.level_for(metadata.target()))
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = JsValue::from_str(&format!("[{}] {}", record.target(), record.args()));
        match ConsoleMethod::of(record.level()) {
            ConsoleMethod::Error => web_sys::console::error_1(&line),
            ConsoleMethod::Warn => web_sys::console::warn_1(&line),
            ConsoleMethod::Info => web_sys::console::info_1(&line),
            ConsoleMethod::Log => web_sys::console::log_1(&line),
        }
    }

    fn flush(&self) {}
}

/// Puts `filter` in force and installs the logger if nothing else has been.
fn apply(filter: Filter, explicit: bool) {
    let max = filter.max_level();
    if let Ok(mut state) = STATE.write() {
        *state = State { filter, explicit };
    }
    // Another logger may own the global slot; then there is nothing to switch.
    if INSTALLED.load(Ordering::Relaxed)
        || wolf_host::session_log::SessionLogger::install(Some(Box::new(WebLogger)), max)
    {
        INSTALLED.store(true, Ordering::Relaxed);
        log::set_max_level(wolf_host::session_log::SessionLogger::max_level(max));
    }
}

/// Sets the filter from script, such as `set_log_filter("vm,xfer")`, and
/// installs the console logger. A spec with nothing usable in it, such as
/// `""`, turns the output off.
#[wasm_bindgen]
pub fn set_log_filter(filter: &str) {
    apply(Filter::parse(filter).unwrap_or_default(), true);
}

/// Installs the session log and, if the page asks for a filter, the console output it
/// names; does nothing when script has already given a filter.
pub fn init_from_page() {
    if STATE.read().is_ok_and(|state| state.explicit) {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let stored = |storage: Option<web_sys::Storage>| {
        storage.and_then(|storage| storage.get_item(STORAGE_KEY).ok().flatten())
    };
    let search = window.location().search().ok();
    let session = stored(window.session_storage().ok().flatten());
    let local = stored(window.local_storage().ok().flatten());
    let filter = discover(search.as_deref(), session.as_deref(), local.as_deref());
    apply(filter.unwrap_or_default(), false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn filter(spec: &str) -> Filter {
        Filter::parse(spec).expect("a filter")
    }

    #[test]
    fn the_shortcuts_route_each_telemetry_target_at_its_own_level() {
        let filter = filter("vm,var,xfer");
        assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Trace);
        assert_eq!(filter.level_for("wolf_var"), LevelFilter::Debug);
        assert_eq!(filter.level_for("wolf_xfer"), LevelFilter::Info);
        assert_eq!(filter.level_for("wolf_core::event"), LevelFilter::Off);
        assert_eq!(filter.max_level(), LevelFilter::Trace);
        assert_eq!(self::filter("xfer").max_level(), LevelFilter::Info);
    }

    #[test]
    fn a_level_or_a_truthy_word_enables_every_engine_target() {
        for spec in ["trace", "1", "true"] {
            let filter = filter(spec);
            assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Trace, "{spec}");
            assert_eq!(filter.level_for("wolf_core::x"), LevelFilter::Trace);
            assert_eq!(filter.level_for("wgpu_core"), LevelFilter::Off, "{spec}");
        }
        assert_eq!(filter("info").level_for("wolf_vm"), LevelFilter::Info);
    }

    #[test]
    fn the_most_specific_directive_wins() {
        let filter = filter("debug,wolf_vm=error");
        assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Error);
        assert_eq!(filter.level_for("wolf_var"), LevelFilter::Debug);
        let other = self::filter(" wgpu = warn ");
        assert_eq!(other.level_for("wgpu_core"), LevelFilter::Warn);
    }

    #[test]
    fn nothing_usable_is_no_filter() {
        assert_eq!(Filter::parse(""), None);
        assert_eq!(Filter::parse("loud,wolf_vm=very, ,"), None);
    }

    #[test]
    fn the_query_string_is_searched_for_either_key_and_decoded() {
        assert_eq!(query_value("?log=vm", &QUERY_KEYS), Some("vm".into()));
        assert_eq!(
            query_value("?soundfont=a.sf2&easywolf_log=var%2Cxfer", &QUERY_KEYS),
            Some("var,xfer".into())
        );
        assert_eq!(
            query_value("log=wolf_vm=trace+&x=1", &QUERY_KEYS),
            Some("wolf_vm=trace ".into())
        );
        assert_eq!(query_value("?log=100%&x", &QUERY_KEYS), Some("100%".into()));
        assert_eq!(query_value("?logs=vm&x", &QUERY_KEYS), None);
        assert_eq!(query_value("", &QUERY_KEYS), None);
        // `log` is looked for before `easywolf_log`, wherever they stand.
        assert_eq!(
            query_value("?easywolf_log=var&log=vm", &QUERY_KEYS),
            Some("vm".into())
        );
    }

    #[test]
    fn the_places_are_searched_in_order_and_an_unusable_one_is_skipped() {
        let level = |filter: Option<Filter>| filter.map(|f| f.level_for("wolf_vm"));
        assert_eq!(
            level(discover(Some("?log=info"), Some("trace"), Some("debug"))),
            Some(LevelFilter::Info)
        );
        assert_eq!(
            level(discover(
                Some("?log=nonsense"),
                Some("trace"),
                Some("debug")
            )),
            Some(LevelFilter::Trace)
        );
        assert_eq!(
            level(discover(Some("?other=1"), Some(""), Some("debug"))),
            Some(LevelFilter::Debug)
        );
        assert_eq!(level(discover(Some("?other=1"), None, None)), None);
        assert_eq!(level(discover(None, None, None)), None);
    }

    #[test]
    fn each_level_goes_to_its_console_method() {
        assert_eq!(ConsoleMethod::of(Level::Error), ConsoleMethod::Error);
        assert_eq!(ConsoleMethod::of(Level::Warn), ConsoleMethod::Warn);
        assert_eq!(ConsoleMethod::of(Level::Info), ConsoleMethod::Info);
        assert_eq!(ConsoleMethod::of(Level::Debug), ConsoleMethod::Log);
        assert_eq!(ConsoleMethod::of(Level::Trace), ConsoleMethod::Log);
    }
}
