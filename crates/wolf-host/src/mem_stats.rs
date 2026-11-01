// crates/wolf-host/src/mem_stats.rs
//! Memory accounting for the host (feature `mem-stats`; not in default builds).
//!
//! [`MemReport`] is a table of named holders (count and bytes) that
//! [`crate::EngineHost::memory_report`] fills with everything the host keeps: the game's files layer,
//! the decoded textures by owner, the framebuffers and the font caches. [`ProcessMemory`] reads the
//! operating system's view (`VmRSS` and `VmHWM` of `/proc/self/status`), and the `mem_report`
//! example adds an exact heap view (a counting global allocator) so that holders the types cannot
//! size (parsed fonts, databases, maps) are attributed by allocator deltas.
//!
//! Textures are counted by capacity, so slack of a grown `Vec` shows.

use std::fmt;

use wolf_render::{FrameBuffer, Texture};

/// The process's memory as the kernel reports it (Linux and Android; zeros elsewhere).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    /// `VmRSS`: resident now, in bytes.
    pub rss: u64,
    /// `VmHWM`: the resident peak so far, in bytes.
    pub hwm: u64,
}

impl ProcessMemory {
    /// Reads `/proc/self/status`.
    pub fn read() -> Self {
        std::fs::read_to_string("/proc/self/status")
            .map(|status| Self::parse(&status))
            .unwrap_or_default()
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

/// One holder in a [`MemReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemRow {
    /// Who holds the bytes, as `group/name`.
    pub name: String,
    /// How many items (textures, entries, files) the holder has.
    pub count: usize,
    pub bytes: usize,
}

/// The bytes the host's holders keep, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemReport {
    pub rows: Vec<MemRow>,
    /// Lines under the table: what the rows do not say (timings).
    pub notes: Vec<String>,
}

impl MemReport {
    pub fn add(&mut self, name: impl Into<String>, count: usize, bytes: usize) {
        self.rows.push(MemRow {
            name: name.into(),
            count,
            bytes,
        });
    }

    /// Adds one optional texture as a row (nothing when `None`).
    pub fn add_texture(&mut self, name: impl Into<String>, texture: Option<&Texture>) {
        if let Some(texture) = texture {
            self.add(name, 1, texture_bytes(texture));
        }
    }

    /// Adds a group of textures as a single row.
    pub fn add_textures<'a>(
        &mut self,
        name: impl Into<String>,
        textures: impl IntoIterator<Item = &'a Texture>,
    ) {
        let (count, bytes) = textures
            .into_iter()
            .fold((0, 0), |(n, b), t| (n + 1, b + texture_bytes(t)));
        self.add(name, count, bytes);
    }

    pub fn add_frame(&mut self, name: impl Into<String>, frame: &FrameBuffer) {
        self.add(name, 1, frame_bytes(frame));
    }

    /// The bytes of the rows whose name starts with `group/`.
    pub fn group_bytes(&self, group: &str) -> usize {
        let prefix = format!("{group}/");
        self.rows
            .iter()
            .filter(|row| row.name.starts_with(&prefix))
            .map(|row| row.bytes)
            .sum()
    }

    pub fn total_bytes(&self) -> usize {
        self.rows.iter().map(|row| row.bytes).sum()
    }
}

impl fmt::Display for MemReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for note in &self.notes {
            writeln!(f, "  {note}")?;
        }
        for row in &self.rows {
            writeln!(
                f,
                "  {:<34} {:>6} {:>12}",
                row.name,
                row.count,
                mib(row.bytes)
            )?;
        }
        write!(
            f,
            "  {:<34} {:>6} {:>12}",
            "total",
            "",
            mib(self.total_bytes())
        )
    }
}

/// `bytes` in MiB with two decimals.
pub fn mib(bytes: impl TryInto<u64>) -> String {
    let bytes = bytes.try_into().unwrap_or(u64::MAX);
    #[allow(clippy::cast_precision_loss)]
    let value = bytes as f64 / (1024.0 * 1024.0);
    format!("{value:.2} MiB")
}

/// The pixel bytes a texture's buffer holds.
pub fn texture_bytes(texture: &Texture) -> usize {
    crate::texture_cache::texture_bytes(texture)
}

/// The pixel bytes a framebuffer's buffer holds.
pub fn frame_bytes(frame: &FrameBuffer) -> usize {
    frame.pixels.capacity() * std::mem::size_of::<wolf_render::Color>()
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

    #[test]
    fn a_report_sums_its_groups() {
        let mut report = MemReport::default();
        report.add("files/zip", 1, 100);
        report.add("files/entries", 2, 50);
        report.add("tex/base", 1, 7);
        assert_eq!(report.group_bytes("files"), 150);
        assert_eq!(report.total_bytes(), 157);
        assert!(report.to_string().contains("tex/base"));
    }

    #[test]
    fn textures_are_counted_by_pixel_capacity() {
        let texture = Texture::from_rgba(4, 2, vec![wolf_render::Color::BLACK; 8]).unwrap();
        assert_eq!(texture_bytes(&texture), 32);
    }
}
