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

/// Installs the session log, in front of a stderr logger when the environment asks for one.
/// Without either variable (or with nothing usable in them) nothing is printed, but warnings and
/// errors are still kept for "Export Logs" and a crash report.
pub fn init_from_env() {
    let read = |name| std::env::var(name).ok();
    let filter = Filter::from_env(read(ENGINE_VAR).as_deref(), read(FALLBACK_VAR).as_deref());
    match filter {
        Some(filter) => {
            let max = filter.max_level();
            crate::diagnostics::install(Some(Box::new(StderrLogger { filter })), max);
        }
        None => crate::diagnostics::install(None, log::LevelFilter::Off),
    }
}
