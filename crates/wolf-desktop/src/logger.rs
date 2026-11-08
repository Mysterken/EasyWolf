//! A minimal stderr logger for the engine's `log` output, filtered by [`wolf_host::log_filter`].

use log::{Log, Metadata, Record};
use wolf_host::log_filter::{ENGINE_VAR, FALLBACK_VAR, Filter};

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
