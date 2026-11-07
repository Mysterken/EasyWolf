// crates/wolf-host/src/archive_window.rs
//! The decoded-window cache of the solid archive sources ([`crate::sevenz_source`],
//! [`crate::rar_source`]).
//!
//! The files of a solid `.7z` or `.rar` block share one compressed stream: a file is only
//! reachable by decoding everything before it. An import opens the files of a source one after
//! the other, so decoding from the start of the block for each of them would be quadratic. A
//! *pass* decodes the block from its start once and keeps the target file and the files after it,
//! up to a budget of bytes, so the files that follow are served from memory. A file that is
//! not in the window starts a new pass.
//!
//! The first file a pass is asked for is always kept, whatever its size: it is read whole into
//! memory, as every entry of these formats is.

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many decoded bytes a pass keeps besides the file it was asked for.
pub(crate) const DEFAULT_WINDOW_BUDGET: u64 = 64 * 1024 * 1024;

/// The decoded files a pass kept, by their position in the archive.
pub(crate) type Window = HashMap<usize, Vec<u8>>;

/// The window of the last pass, and how many passes ran.
pub(crate) struct WindowCache {
    window: Mutex<Window>,
    passes: AtomicUsize,
    budget: u64,
}

impl WindowCache {
    pub(crate) fn new(budget: u64) -> Self {
        Self {
            window: Mutex::new(Window::new()),
            passes: AtomicUsize::new(0),
            budget,
        }
    }

    /// The decoded bytes of file `key`: from the window when the last pass kept it, else from a new
    /// pass (`decode` is given the budget and returns the window, which holds `key`).
    ///
    /// The file leaves the window as it is served, so memory goes back as the import moves on.
    pub(crate) fn take(
        &self,
        key: usize,
        decode: impl FnOnce(u64) -> io::Result<Window>,
    ) -> io::Result<Vec<u8>> {
        // Held through the pass: a second reader wants the same window.
        let mut window = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(bytes) = window.remove(&key) {
            return Ok(bytes);
        }
        // A failed pass leaves no half window behind.
        window.clear();
        self.passes.fetch_add(1, Ordering::Relaxed);
        *window = decode(self.budget)?;
        window
            .remove(&key)
            .ok_or_else(|| invalid("the entry was not found in its archive"))
    }

    pub(crate) fn passes(&self) -> usize {
        self.passes.load(Ordering::Relaxed)
    }

    pub(crate) fn set_budget(&mut self, budget: u64) {
        self.budget = budget;
    }
}

/// The name of an archive entry as a listing gives it, as [`crate::zip_source::ZipSource`] does:
/// `/` separated and otherwise as stored; `None` for a folder. A name that is not game data
/// (`__MACOSX/...`) or that leaves its folder (`../x`) stays: the importers decide on those with
/// [`crate::sideload::normalize_path`] and refuse the second, which dropping it here would hide.
pub(crate) fn listed_path(name: &str) -> Option<String> {
    let path = name.replace('\\', "/");
    (!path.is_empty() && !path.ends_with('/')).then_some(path)
}

/// An archive that is damaged or does not agree with its own headers. The import puts the
/// path in front of the message.
pub(crate) fn invalid(why: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_served_file_leaves_the_window_and_a_miss_starts_a_pass() {
        let cache = WindowCache::new(10);
        let decode = |keys: &'static [usize]| {
            move |budget: u64| {
                assert_eq!(budget, 10);
                Ok(keys
                    .iter()
                    .map(|&k| (k, vec![u8::try_from(k).unwrap()]))
                    .collect::<Window>())
            }
        };
        assert_eq!(cache.take(1, decode(&[1, 2, 3])).unwrap(), vec![1]);
        // Kept by the first pass: no second pass.
        assert_eq!(cache.take(2, |_| unreachable!()).unwrap(), vec![2]);
        assert_eq!(cache.take(3, |_| unreachable!()).unwrap(), vec![3]);
        assert_eq!(cache.passes(), 1);
        // Gone from the window (served once): a new pass.
        assert_eq!(cache.take(2, decode(&[2])).unwrap(), vec![2]);
        assert_eq!(cache.passes(), 2);
    }

    #[test]
    fn a_pass_that_lacks_the_file_is_an_error() {
        let cache = WindowCache::new(1);
        let error = cache.take(5, |_| Ok(Window::new())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
