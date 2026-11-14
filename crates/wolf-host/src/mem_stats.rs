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

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

use wolf_render::{FrameBuffer, Texture};

pub use crate::process_memory::ProcessMemory;

/// A global allocator that counts the heap bytes of the process, live now and the peak so far,
/// and forwards every call to the system allocator. A tool installs one:
///
/// ```ignore
/// #[global_allocator]
/// static ALLOCATOR: wolf_host::mem_stats::CountingAlloc = wolf_host::mem_stats::CountingAlloc::new();
/// ```
#[derive(Debug)]
pub struct CountingAlloc {
    live: AtomicUsize,
    peak: AtomicUsize,
}

impl CountingAlloc {
    /// Creates an allocator with nothing counted yet.
    pub const fn new() -> Self {
        Self {
            live: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// The heap bytes allocated and not yet freed.
    pub fn live(&self) -> usize {
        self.live.load(Ordering::Relaxed)
    }

    /// The most heap bytes that were live at any time so far.
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    fn grew(&self, by: usize) {
        let now = self.live.fetch_add(by, Ordering::Relaxed) + by;
        self.peak.fetch_max(now, Ordering::Relaxed);
    }

    fn shrank(&self, by: usize) {
        self.live.fetch_sub(by, Ordering::Relaxed);
    }
}

impl Default for CountingAlloc {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: every call forwards unchanged to `System`, which upholds the `GlobalAlloc` contract; the
// counters are only bookkeeping and never allocate.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `layout` is the caller's, passed on as it came.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            self.grew(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as `alloc`.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            self.grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.shrank(layout.size());
        // SAFETY: `ptr` and `layout` are the pair the caller got from this allocator.
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the arguments are the caller's, passed on as they came.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                self.grew(new_size - layout.size());
            } else {
                self.shrank(layout.size() - new_size);
            }
        }
        moved
    }
}

/// One holder in a [`MemReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemRow {
    /// Who holds the bytes, as `group/name`.
    pub name: String,
    /// How many items (textures, entries, files) the holder has.
    pub count: usize,
    /// The bytes the holder keeps.
    pub bytes: usize,
}

/// The bytes the host's holders keep, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemReport {
    /// The holders, in the order they were added.
    pub rows: Vec<MemRow>,
    /// Lines under the table: what the rows do not say (timings).
    pub notes: Vec<String>,
}

impl MemReport {
    /// Adds a holder `name` of `count` items that keeps `bytes`.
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

    /// Adds the holder `name`, one frame buffer.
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

    /// Returns the bytes of all rows.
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
    #[allow(unsafe_code)]
    fn the_counting_allocator_tracks_live_and_peak_bytes() {
        use std::alloc::{GlobalAlloc, Layout};
        let counting = CountingAlloc::new();
        assert_eq!((counting.live(), counting.peak()), (0, 0));
        let layout = Layout::from_size_align(1000, 8).unwrap();
        // SAFETY: each pointer below comes from `counting` with the layout it is given back with.
        unsafe {
            let first = counting.alloc(layout);
            let zeroed = counting.alloc_zeroed(layout);
            assert_eq!((counting.live(), counting.peak()), (2000, 2000));
            counting.dealloc(first, layout);
            assert_eq!(
                (counting.live(), counting.peak()),
                (1000, 2000),
                "the peak stays"
            );
            let grown = counting.realloc(zeroed, layout, 3000);
            assert_eq!((counting.live(), counting.peak()), (3000, 3000));
            let shrunk = counting.realloc(grown, Layout::from_size_align(3000, 8).unwrap(), 500);
            assert_eq!((counting.live(), counting.peak()), (500, 3000));
            counting.dealloc(shrunk, Layout::from_size_align(500, 8).unwrap());
        }
        assert_eq!((counting.live(), counting.peak()), (0, 3000));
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
