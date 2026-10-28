// crates/wolf-android/src/logger.rs
//! Which of the engine's `log` output reaches logcat, and at what level.
//!
//! The filter is asked for in the order of the desktop's (`EASYWOLF_LOG`, then
//! `RUST_LOG`), then in a file a phone user can write without a debugger:
//! `/sdcard/EasyWolf/log.txt` (or its `/storage/emulated/0` spelling). Its words
//! are the desktop's:
//! - the telemetry shortcuts `vm` (`wolf_vm` at trace), `var` (`wolf_var` at
//!   debug) and `xfer` (`wolf_xfer` at info);
//! - a level (`error`, `warn`, `info`, `debug`, `trace`), or `1` / `true` for
//!   trace: every `wolf_*` target at that level;
//! - `target=level`, for any target.
//!
//! A bare level in `RUST_LOG` applies to every target, as in `env_logger`.
//!
//! This module only turns those words into the directive string
//! `android_logger`'s filter parses; installing the logger is the
//! `android_main`'s, since `android_logger` builds only for Android.

use log::LevelFilter;

/// The environment variable of the engine's own filter.
pub const ENGINE_VAR: &str = "EASYWOLF_LOG";
/// The conventional filter variable, the fallback.
pub const FALLBACK_VAR: &str = "RUST_LOG";
/// Where a filter can be left on the device's shared storage, in order.
pub const FILTER_FILES: [&str; 2] = [
    "/sdcard/EasyWolf/log.txt",
    "/storage/emulated/0/EasyWolf/log.txt",
];
/// The logcat tag of every record.
pub const TAG: &str = "EasyWolf";

/// The prefix of every engine crate's log target.
const ENGINE_PREFIX: &str = "wolf_";

/// What `android_main` configures `android_logger` with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    /// The most verbose level any directive asks for.
    pub max_level: LevelFilter,
    /// The directives in `env_filter` syntax; `None` keeps the production
    /// default of [`LogConfig::quiet`], with no filter to apply.
    pub directives: Option<String>,
}

impl LogConfig {
    /// Nothing asked for: `Info` for everything, the production default.
    pub fn quiet() -> Self {
        Self {
            max_level: LevelFilter::Info,
            directives: None,
        }
    }

    /// The configuration `spec` asks for, `None` when it holds nothing usable.
    /// A bare level applies to targets starting with `bare_prefix`, or to
    /// every target when that is empty.
    fn from_spec(spec: &str, bare_prefix: &str) -> Option<Self> {
        let mut parts = Vec::new();
        let mut max_level = LevelFilter::Off;
        let mut has_global = false;
        for word in spec.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            let (prefix, level) = match word {
                "vm" => ("wolf_vm", LevelFilter::Trace),
                "var" => ("wolf_var", LevelFilter::Debug),
                "xfer" => ("wolf_xfer", LevelFilter::Info),
                "1" | "true" => (bare_prefix, LevelFilter::Trace),
                _ => match word.split_once('=') {
                    Some((target, level)) => match level.trim().parse() {
                        Ok(level) if !target.trim().is_empty() => (target.trim(), level),
                        _ => continue,
                    },
                    None => match word.parse() {
                        Ok(level) => (bare_prefix, level),
                        Err(_) => continue,
                    },
                },
            };
            has_global |= prefix.is_empty();
            max_level = max_level.max(level);
            parts.push(if prefix.is_empty() {
                level.to_string()
            } else {
                format!("{prefix}={level}")
            });
        }
        if parts.is_empty() {
            return None;
        }
        // The app's own `Info` records (which game it opened) stay on under a
        // filter that names only engine targets.
        if !has_global {
            parts.insert(0, LevelFilter::Info.to_string());
            max_level = max_level.max(LevelFilter::Info);
        }
        Some(Self {
            max_level,
            directives: Some(parts.join(",")),
        })
    }

    /// The configuration to use given the two variables and the contents of
    /// the filter files found, in order of priority: the first source that
    /// asks for something usable wins; none gives [`LogConfig::quiet`].
    pub fn resolve(engine: Option<&str>, fallback: Option<&str>, files: &[String]) -> Self {
        engine
            .and_then(|spec| Self::from_spec(spec, ENGINE_PREFIX))
            .or_else(|| fallback.and_then(|spec| Self::from_spec(spec, "")))
            .or_else(|| {
                files
                    .iter()
                    .find_map(|contents| Self::from_spec(contents, ENGINE_PREFIX))
            })
            .unwrap_or_else(Self::quiet)
    }

    /// The configuration the process's environment and the device's storage
    /// ask for.
    pub fn discover() -> Self {
        let read = |name| std::env::var(name).ok();
        let files: Vec<String> = FILTER_FILES
            .iter()
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .collect();
        Self::resolve(
            read(ENGINE_VAR).as_deref(),
            read(FALLBACK_VAR).as_deref(),
            &files,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn engine(spec: &str) -> LogConfig {
        LogConfig::resolve(Some(spec), None, &[])
    }

    fn directives(config: &LogConfig) -> &str {
        config.directives.as_deref().expect("directives")
    }

    #[test]
    fn the_shortcuts_expand_to_their_own_levels() {
        assert_eq!(directives(&engine("vm")), "INFO,wolf_vm=TRACE");
        assert_eq!(directives(&engine("var")), "INFO,wolf_var=DEBUG");
        assert_eq!(directives(&engine("xfer")), "INFO,wolf_xfer=INFO");
        let all = engine("vm,var,xfer");
        assert_eq!(
            directives(&all),
            "INFO,wolf_vm=TRACE,wolf_var=DEBUG,wolf_xfer=INFO"
        );
        assert_eq!(all.max_level, LevelFilter::Trace);
        assert_eq!(engine("xfer").max_level, LevelFilter::Info);
    }

    #[test]
    fn a_level_or_a_truthy_word_covers_the_engine_targets() {
        for spec in ["1", "true", "trace"] {
            let config = engine(spec);
            assert_eq!(directives(&config), "INFO,wolf_=TRACE", "{spec}");
            assert_eq!(config.max_level, LevelFilter::Trace);
        }
        assert_eq!(directives(&engine("debug")), "INFO,wolf_=DEBUG");
        assert_eq!(directives(&engine("error")), "INFO,wolf_=ERROR");
    }

    #[test]
    fn target_directives_pass_through() {
        let config = engine("debug, wolf_vm = error ,wgpu=warn");
        assert_eq!(
            directives(&config),
            "INFO,wolf_=DEBUG,wolf_vm=ERROR,wgpu=WARN"
        );
        assert_eq!(config.max_level, LevelFilter::Debug);
    }

    #[test]
    fn rust_log_is_the_fallback_and_a_bare_level_covers_every_target() {
        let config = LogConfig::resolve(None, Some("warn,wolf_vm=trace"), &[]);
        assert_eq!(directives(&config), "WARN,wolf_vm=TRACE");
        assert_eq!(config.max_level, LevelFilter::Trace);
        let both = LogConfig::resolve(Some("var"), Some("trace"), &[]);
        assert_eq!(
            directives(&both),
            "INFO,wolf_var=DEBUG",
            "EASYWOLF_LOG wins"
        );
    }

    #[test]
    fn the_filter_file_comes_after_the_variables_and_is_trimmed() {
        let files = ["  vm,xfer \n".to_owned()];
        let config = LogConfig::resolve(None, None, &files);
        assert_eq!(directives(&config), "INFO,wolf_vm=TRACE,wolf_xfer=INFO");
        let over = LogConfig::resolve(None, Some("error"), &files);
        assert_eq!(directives(&over), "ERROR", "RUST_LOG wins over the file");
        // An empty or unusable first file leaves the next to speak.
        let files = ["\n".to_owned(), "loud".to_owned(), "var".to_owned()];
        let config = LogConfig::resolve(None, None, &files);
        assert_eq!(directives(&config), "INFO,wolf_var=DEBUG");
    }

    #[test]
    fn nothing_usable_keeps_the_quiet_production_default() {
        let quiet = LogConfig::quiet();
        assert_eq!(quiet.max_level, LevelFilter::Info);
        assert_eq!(quiet.directives, None);
        assert_eq!(LogConfig::resolve(None, None, &[]), quiet);
        assert_eq!(engine("loud,=,wolf_vm=very,=trace"), quiet);
        assert_eq!(LogConfig::resolve(Some(" ,"), Some(""), &[]), quiet);
    }
}
