//! A minimal stderr logger for the engine's `log` output, switched on by
//! `EASYWOLF_LOG` (or `RUST_LOG` when that is unset).
//!
//! `EASYWOLF_LOG` is a comma-separated list of:
//! - the telemetry shortcuts `vm` (`wolf_vm` at trace), `var` (`wolf_var` at
//!   debug) and `xfer` (`wolf_xfer` at info);
//! - a level (`error`, `warn`, `info`, `debug`, `trace`), or `1` / `true` for
//!   trace: every `wolf_*` target at that level;
//! - `target=level`, for any target.
//!
//! `RUST_LOG` takes the same `target=level` directives, and a bare level there
//! applies to every target, as in `env_logger`. A record is written as
//! `[target] message`.

use log::{LevelFilter, Log, Metadata, Record};

/// The environment variable of the engine's own filter.
pub const ENGINE_VAR: &str = "EASYWOLF_LOG";
/// The conventional filter variable, the fallback.
pub const FALLBACK_VAR: &str = "RUST_LOG";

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
    /// Parses `spec`; a bare level applies to targets starting with
    /// `bare_prefix`. Unknown words are ignored.
    fn parse(spec: &str, bare_prefix: &str) -> Self {
        let mut directives = Vec::new();
        for word in spec.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            let (prefix, level) = match word {
                "vm" => ("wolf_vm", LevelFilter::Trace),
                "var" => ("wolf_var", LevelFilter::Debug),
                "xfer" => ("wolf_xfer", LevelFilter::Info),
                "1" | "true" => (bare_prefix, LevelFilter::Trace),
                _ => match word.split_once('=') {
                    Some((target, level)) => match level.parse() {
                        Ok(level) => (target.trim(), level),
                        Err(_) => continue,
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
    fn from_env(engine: Option<&str>, fallback: Option<&str>) -> Option<Self> {
        let filter = match (engine, fallback) {
            (Some(spec), _) => Self::parse(spec, ENGINE_PREFIX),
            (None, Some(spec)) => Self::parse(spec, ""),
            (None, None) => return None,
        };
        (!filter.directives.is_empty()).then_some(filter)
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

struct StderrLogger {
    filter: Filter,
}

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.filter.level_for(metadata.target())
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

/// Installs the logger if the environment asks for one. Without either
/// variable (or with nothing usable in them) logging stays off and costs
/// nothing.
pub fn init_from_env() {
    let read = |name| std::env::var(name).ok();
    let Some(filter) = Filter::from_env(read(ENGINE_VAR).as_deref(), read(FALLBACK_VAR).as_deref())
    else {
        return;
    };
    let max = filter.max_level();
    if log::set_boxed_logger(Box::new(StderrLogger { filter })).is_ok() {
        log::set_max_level(max);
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
}
