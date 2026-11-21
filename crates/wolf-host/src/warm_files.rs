//! Reading ahead: [`WarmFiles`] reads the files a scene is about to use (its pictures and sounds,
//! the maps it leads to) on worker threads, archive decryption and decompression included, and
//! keeps their bytes until the engine asks for them.
//!
//! What is read ahead is what the engine would read: the same bytes, from the same files, only
//! sooner. The engine's state does not depend on it (a file not warmed yet is read as it always
//! was), so the game plays the same whether a read finds warm bytes or not. On `wasm32`, which has
//! no threads, nothing is read ahead.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use wolf_parsers::ByteSource;

use crate::files::{GameFiles, data_path};
use crate::refusal::Refusal;

/// The most bytes kept warm at once; a file that would go past it is not read ahead.
pub const WARM_BYTES_MAX: usize = 32 * 1024 * 1024;

/// The largest file read ahead; a bigger one (a long music track) is read when it is played.
pub const WARM_FILE_MAX: usize = 8 * 1024 * 1024;

/// Bytes read ahead, by path in the `/` form.
#[derive(Debug, Default)]
struct Warm {
    files: HashMap<String, Vec<u8>>,
    /// Paths a worker is reading now.
    reading: HashSet<String>,
    /// The sum of the lengths in [`Self::files`].
    bytes: usize,
    /// Bumped by every [`WarmFiles::warm`]: a read for an older call is dropped.
    generation: u64,
}

impl Warm {
    fn remove(&mut self, path: &str) -> Option<Vec<u8>> {
        let bytes = self.files.remove(path)?;
        self.bytes = self.bytes.saturating_sub(bytes.len());
        Some(bytes)
    }
}

/// Game files with a read-ahead cache in front: [`Self::warm`] starts reading a list of paths on
/// worker threads, and the first [`GameFiles::read`] of one of them takes its bytes from the
/// cache instead of the files. Every other call is passed on.
pub struct WarmFiles {
    inner: Arc<dyn GameFiles>,
    warm: Arc<Mutex<Warm>>,
}

impl fmt::Debug for WarmFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WarmFiles")
            .field("inner", &self.inner)
            .field("warm_bytes", &self.warm_bytes())
            .finish()
    }
}

impl WarmFiles {
    /// `inner` with nothing read ahead.
    pub fn new(inner: Arc<dyn GameFiles>) -> Self {
        Self {
            inner,
            warm: Arc::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Warm> {
        self.warm.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many bytes are kept warm now.
    pub fn warm_bytes(&self) -> usize {
        self.lock().bytes
    }

    /// Whether the bytes of `path` are warm.
    pub fn is_warm(&self, path: &str) -> bool {
        self.lock().files.contains_key(&data_path(path))
    }

    /// Starts reading `paths` ahead, in the background, and forgets what was warmed for an earlier
    /// call and not read since: the scene it was for is gone. A path already warm or being read is
    /// not read again; one that is missing, pending or too big ([`WARM_FILE_MAX`]) is skipped, and
    /// so is everything once [`WARM_BYTES_MAX`] bytes are warm.
    pub fn warm<'a>(&self, paths: impl IntoIterator<Item = &'a str>) {
        let wanted: Vec<String> = paths.into_iter().map(data_path).collect();
        let (generation, todo) = {
            let mut warm = self.lock();
            warm.generation = warm.generation.wrapping_add(1);
            let keep: HashSet<&String> = wanted.iter().collect();
            let stale: Vec<String> = warm
                .files
                .keys()
                .filter(|path| !keep.contains(path))
                .cloned()
                .collect();
            for path in stale {
                warm.remove(&path);
            }
            let mut todo = Vec::new();
            for path in wanted {
                if !warm.files.contains_key(&path) && warm.reading.insert(path.clone()) {
                    todo.push(path);
                }
            }
            (warm.generation, todo)
        };
        if !todo.is_empty() {
            spawn_reads(
                Arc::clone(&self.inner),
                Arc::clone(&self.warm),
                generation,
                todo,
            );
        }
    }
}

/// Reads `paths` from `inner` into `warm` on the worker threads.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_reads(
    inner: Arc<dyn GameFiles>,
    warm: Arc<Mutex<Warm>>,
    generation: u64,
    paths: Vec<String>,
) {
    rayon::spawn(move || {
        use rayon::prelude::*;
        paths
            .into_par_iter()
            .for_each(|path| read_ahead(&*inner, &warm, generation, path));
    });
}

/// No threads: nothing is read ahead, and the claims are given back.
#[cfg(target_arch = "wasm32")]
fn spawn_reads(
    _inner: Arc<dyn GameFiles>,
    warm: Arc<Mutex<Warm>>,
    _generation: u64,
    paths: Vec<String>,
) {
    let mut warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
    for path in &paths {
        warm.reading.remove(path);
    }
}

/// Reads one file ahead and keeps it, unless a later [`WarmFiles::warm`] made it stale or the
/// cache is full.
#[cfg(not(target_arch = "wasm32"))]
fn read_ahead(inner: &dyn GameFiles, warm: &Mutex<Warm>, generation: u64, path: String) {
    let current = |warm: &Warm| warm.generation == generation;
    let bytes = {
        let warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
        current(&warm) && warm.bytes < WARM_BYTES_MAX
    }
    .then(|| inner.read(&path))
    .flatten()
    .filter(|bytes| bytes.len() <= WARM_FILE_MAX);
    let mut warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
    warm.reading.remove(&path);
    if let Some(bytes) = bytes
        && current(&warm)
        && warm.bytes.saturating_add(bytes.len()) <= WARM_BYTES_MAX
    {
        warm.bytes = warm.bytes.saturating_add(bytes.len());
        warm.files.insert(path, bytes);
    }
}

impl GameFiles for WarmFiles {
    /// The warm bytes of `path`, taken from the cache, else the file read now.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let warm = self.lock().remove(&data_path(path));
        warm.or_else(|| self.inner.read(path))
    }

    fn list(&self, dir: &str) -> Vec<String> {
        self.inner.list(dir)
    }

    fn is_pending(&self, path: &str) -> bool {
        self.inner.is_pending(path)
    }

    fn refusal(&self) -> Option<Refusal> {
        self.inner.refusal()
    }

    fn open_source(&self, path: &str) -> Option<Arc<dyn ByteSource>> {
        self.inner.open_source(path)
    }

    fn has_protected_name(&self) -> Option<bool> {
        self.inner.has_protected_name()
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.inner.held_bytes() + self.warm_bytes()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::MemoryFiles;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Memory files that count the reads reaching them.
    #[derive(Debug)]
    struct Counted {
        inner: MemoryFiles,
        reads: AtomicUsize,
    }

    impl GameFiles for Counted {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.inner.read(path)
        }

        fn list(&self, dir: &str) -> Vec<String> {
            self.inner.list(dir)
        }
    }

    fn counted(files: &[(&str, Vec<u8>)]) -> Arc<Counted> {
        let mut inner = MemoryFiles::new();
        for (path, bytes) in files {
            inner.insert(path, bytes.clone());
        }
        Arc::new(Counted {
            inner,
            reads: AtomicUsize::new(0),
        })
    }

    /// Waits for the background reads of `files` to settle.
    fn settle(files: &WarmFiles) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !files.lock().reading.is_empty() {
            assert!(Instant::now() < deadline, "the reads never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_warmed_file_is_read_once_and_handed_over_once() {
        let base = counted(&[("Picture/a.png", vec![1, 2, 3]), ("SE/b.ogg", vec![4])]);
        let files = WarmFiles::new(base.clone());
        files.warm(["Picture\\a.png", "SE/b.ogg", "Picture/missing.png"]);
        settle(&files);
        assert!(files.is_warm("Picture/a.png"));
        assert_eq!(files.warm_bytes(), 4);
        let reads = base.reads.load(Ordering::SeqCst);
        assert_eq!(reads, 3, "each path read ahead once");
        // The engine's read takes the warm bytes without reading the files again.
        assert_eq!(files.read("Picture/a.png"), Some(vec![1, 2, 3]));
        assert_eq!(base.reads.load(Ordering::SeqCst), reads);
        // Taken: the next read goes to the files, with the same bytes.
        assert!(!files.is_warm("Picture/a.png"));
        assert_eq!(files.read("Picture/a.png"), Some(vec![1, 2, 3]));
        assert_eq!(base.reads.load(Ordering::SeqCst), reads + 1);
        assert_eq!(files.read("Picture/missing.png"), None);
    }

    #[test]
    fn a_new_scene_drops_what_the_last_one_left_unread() {
        let base = counted(&[
            ("Picture/a.png", vec![1; 10]),
            ("Picture/b.png", vec![2; 20]),
        ]);
        let files = WarmFiles::new(base);
        files.warm(["Picture/a.png"]);
        settle(&files);
        files.warm(["Picture/b.png"]);
        settle(&files);
        assert!(!files.is_warm("Picture/a.png"));
        assert!(files.is_warm("Picture/b.png"));
        assert_eq!(files.warm_bytes(), 20);
    }

    #[test]
    fn a_file_too_big_is_not_read_ahead_and_still_reads() {
        let big = vec![7u8; WARM_FILE_MAX + 1];
        let base = counted(&[("BGM/long.ogg", big.clone())]);
        let files = WarmFiles::new(base);
        files.warm(["BGM/long.ogg"]);
        settle(&files);
        assert!(!files.is_warm("BGM/long.ogg"));
        assert_eq!(files.warm_bytes(), 0);
        assert_eq!(files.read("BGM/long.ogg"), Some(big));
    }

    #[test]
    fn the_layer_passes_everything_else_on() {
        let base = counted(&[("MapData/A.mps", vec![1])]);
        let files = WarmFiles::new(base);
        assert_eq!(files.list("MapData"), ["MapData/A.mps"]);
        assert!(!files.is_pending("MapData/A.mps"));
        assert_eq!(files.refusal(), None);
        assert!(files.open_source("MapData/A.mps").is_none());
    }
}
