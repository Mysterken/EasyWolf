//! The engine's `log` filter, switched on by `EASYWOLF_LOG` (or `RUST_LOG` when that is unset),
//! shared by every native front end: the desktop's stderr logger and the phone's logcat filter.
//!
//! `EASYWOLF_LOG` is a comma-separated list of:
//! - the telemetry shortcuts `vm` (`wolf_vm` at trace), `var` (`wolf_var` at
//!   debug) and `xfer` (`wolf_xfer` at info);
//! - a level (`error`, `warn`, `info`, `debug`, `trace`), or `1` / `true` for
//!   trace: every `wolf_*` target at that level;
//! - `target=level`, for any target.
//!
//! `RUST_LOG` takes the same `target=level` directives, and a bare level there
//! applies to every target, as in `env_logger`.

use log::LevelFilter;

/// The environment variable of the engine's own filter.
pub const ENGINE_VAR: &str = "EASYWOLF_LOG";
/// The conventional filter variable, the fallback.
pub const FALLBACK_VAR: &str = "RUST_LOG";

/// The prefix of every engine crate's log target.
pub const ENGINE_PREFIX: &str = "wolf_";

/// A level for the targets that start with `prefix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    /// The target prefix the level applies to.
    pub prefix: String,
    /// The most verbose level let through.
    pub level: LevelFilter,
}

/// A set of level directives, parsed from a filter string such as `vm,var=trace`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// The directives, in the order they were written.
    pub directives: Vec<Directive>,
}

impl Filter {
    /// Parses `spec`; a bare level applies to targets starting with
    /// `bare_prefix`. Unknown words are ignored.
    pub fn parse(spec: &str, bare_prefix: &str) -> Self {
        let mut directives = Vec::new();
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
            directives.push(Directive {
                prefix: prefix.to_owned(),
                level,
            });
        }
        Self { directives }
    }

    /// The filter the environment asks for; `None` when it asks for nothing.
    pub fn from_env(engine: Option<&str>, fallback: Option<&str>) -> Option<Self> {
        let filter = match (engine, fallback) {
            (Some(spec), _) => Self::parse(spec, ENGINE_PREFIX),
            (None, Some(spec)) => Self::parse(spec, ""),
            (None, None) => return None,
        };
        (!filter.directives.is_empty()).then_some(filter)
    }

    /// The level for `target`: the longest matching prefix wins, then the
    /// last directive of that length.
    pub fn level_for(&self, target: &str) -> LevelFilter {
        self.directives
            .iter()
            .filter(|d| target.starts_with(&d.prefix))
            .max_by_key(|d| d.prefix.len())
            .map_or(LevelFilter::Off, |d| d.level)
    }

    /// The most verbose level any directive asks for.
    pub fn max_level(&self) -> LevelFilter {
        self.directives
            .iter()
            .map(|d| d.level)
            .max()
            .unwrap_or(LevelFilter::Off)
    }

    /// The directives in `env_filter` syntax (what `android_logger` parses), and the most verbose
    /// level they ask for. A filter that names only some targets keeps the application's own
    /// `Info` records on, so `Info` leads the list unless a directive covers every target.
    pub fn env_filter(&self) -> (LevelFilter, String) {
        let mut parts: Vec<String> = self
            .directives
            .iter()
            .map(|d| {
                if d.prefix.is_empty() {
                    d.level.to_string()
                } else {
                    format!("{}={}", d.prefix, d.level)
                }
            })
            .collect();
        let mut max = self.max_level();
        if !self.directives.iter().any(|d| d.prefix.is_empty()) {
            parts.insert(0, LevelFilter::Info.to_string());
            max = max.max(LevelFilter::Info);
        }
        (max, parts.join(","))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn engine(spec: &str) -> Filter {
        Filter::from_env(Some(spec), None).expect("a filter")
    }

    #[test]
    fn the_shortcuts_route_each_telemetry_target_at_its_own_level() {
        let filter = engine("vm,var,xfer");
        assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Trace);
        assert_eq!(filter.level_for("wolf_var"), LevelFilter::Debug);
        assert_eq!(filter.level_for("wolf_xfer"), LevelFilter::Info);
        assert_eq!(filter.level_for("wolf_core::event"), LevelFilter::Off);
        assert_eq!(filter.max_level(), LevelFilter::Trace);
        assert_eq!(engine("xfer").max_level(), LevelFilter::Info);
    }

    #[test]
    fn a_level_or_a_truthy_word_enables_every_engine_target() {
        for spec in ["trace", "1", "true"] {
            let filter = engine(spec);
            assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Trace, "{spec}");
            assert_eq!(filter.level_for("wolf_core::x"), LevelFilter::Trace);
            assert_eq!(filter.level_for("wgpu_core"), LevelFilter::Off, "{spec}");
        }
        assert_eq!(engine("info").level_for("wolf_vm"), LevelFilter::Info);
    }

    #[test]
    fn the_most_specific_directive_wins() {
        let filter = engine("debug,wolf_vm=error");
        assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Error);
        assert_eq!(filter.level_for("wolf_var"), LevelFilter::Debug);
    }

    #[test]
    fn rust_log_is_the_fallback_and_a_bare_level_covers_every_target() {
        let filter = Filter::from_env(None, Some("warn,wolf_vm=trace")).expect("a filter");
        assert_eq!(filter.level_for("wgpu_core"), LevelFilter::Warn);
        assert_eq!(filter.level_for("wolf_vm"), LevelFilter::Trace);
        let both = Filter::from_env(Some("var"), Some("trace")).expect("a filter");
        assert_eq!(
            both.level_for("wolf_vm"),
            LevelFilter::Off,
            "EASYWOLF_LOG wins"
        );
    }

    #[test]
    fn nothing_usable_installs_nothing() {
        assert_eq!(Filter::from_env(None, None), None);
        assert_eq!(Filter::from_env(Some("loud,=,wolf_vm=very"), None), None);
        assert_eq!(Filter::from_env(Some(" ,"), Some("debug")), None);
    }

    #[test]
    fn the_env_filter_syntax_leads_with_info_unless_every_target_is_covered() {
        let (max, spec) = engine("vm,var,xfer").env_filter();
        assert_eq!(spec, "INFO,wolf_vm=TRACE,wolf_var=DEBUG,wolf_xfer=INFO");
        assert_eq!(max, LevelFilter::Trace);
        let (max, spec) = Filter::from_env(None, Some("warn,wolf_vm=trace"))
            .expect("a filter")
            .env_filter();
        assert_eq!(spec, "WARN,wolf_vm=TRACE");
        assert_eq!(max, LevelFilter::Trace);
        assert_eq!(engine("debug").env_filter().1, "INFO,wolf_=DEBUG");
    }

    #[test]
    fn a_target_directive_needs_a_target_and_trims_its_level() {
        let filter = engine("debug, wolf_vm = error ,wgpu=warn");
        assert_eq!(
            filter.env_filter().1,
            "INFO,wolf_=DEBUG,wolf_vm=ERROR,wgpu=WARN"
        );
        assert_eq!(Filter::from_env(Some("=trace"), None), None);
    }
}
