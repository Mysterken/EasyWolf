// crates/wolf-host/src/process_memory.rs
//! The operating system's view of the process's memory (`VmRSS` and `VmHWM` of
//! `/proc/self/status`): the diagnostic overlay shows it, and the `mem-stats` tools report it.

/// The process's memory as the kernel reports it (Linux and Android; zeros elsewhere).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    /// `VmRSS`: resident now, in bytes.
    pub rss: u64,
    /// `VmHWM`: the resident peak so far, in bytes.
    pub hwm: u64,
}

impl ProcessMemory {
    /// Reads `/proc/self/status`; zeros where there is none (see [`Self::current`]).
    pub fn read() -> Self {
        Self::current().unwrap_or_default()
    }

    /// The process's memory now, or `None` where the host cannot tell: no `/proc/self/status`
    /// (the browser, Windows, macOS) or none of its lines carry a size.
    pub fn current() -> Option<Self> {
        Self::from_status(&std::fs::read_to_string("/proc/self/status").ok()?)
    }

    /// [`Self::parse`] of a status text, `None` when it has no resident size.
    pub fn from_status(status: &str) -> Option<Self> {
        let memory = Self::parse(status);
        (memory.rss > 0 || memory.hwm > 0).then_some(memory)
    }

    /// The `VmRSS` and `VmHWM` lines of a `/proc/<pid>/status` text.
    pub fn parse(status: &str) -> Self {
        let kib = |key: &str| {
            status
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
                .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
                .map_or(0, |kib| kib * 1024)
        };
        Self {
            rss: kib("VmRSS"),
            hwm: kib("VmHWM"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn process_memory_reads_the_status_lines() {
        let status = "Name:\tx\nVmHWM:\t  2048 kB\nVmRSS:\t   1024 kB\nVmData:\t5 kB\n";
        assert_eq!(
            ProcessMemory::parse(status),
            ProcessMemory {
                rss: 1024 * 1024,
                hwm: 2048 * 1024
            }
        );
        assert_eq!(ProcessMemory::parse("nothing"), ProcessMemory::default());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn the_running_process_has_a_resident_size_and_a_peak_above_it() {
        let memory = ProcessMemory::current().expect("/proc/self/status of this process");
        assert!(memory.rss > 0, "{memory:?}");
        assert!(memory.hwm >= memory.rss, "{memory:?}");
    }

    #[test]
    fn a_status_without_the_figures_is_not_a_reading() {
        assert_eq!(ProcessMemory::from_status("Name:\tx\n"), None);
        assert!(ProcessMemory::from_status("VmRSS:\t10 kB\nVmHWM:\t20 kB\n").is_some());
    }
}
