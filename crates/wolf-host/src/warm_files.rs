//! Reading ahead: [`WarmFiles`] reads the files a scene is about to use (its pictures and sounds,
//! the maps it leads to) on worker threads, archive decryption and decompression included, and
//! keeps their bytes until the engine asks for them.
//!
//! What is read ahead is what the engine would read: the same bytes, from the same files, only
//! sooner. The engine's state does not depend on it (a file not warmed yet is read as it always
//! was), so the game plays the same whether a read finds warm bytes or not. On `wasm32`, which has
//! no threads, nothing is read ahead.
//!
//! The images among them may be decoded ahead too ([`WarmFiles::warm_with_images`]), so that the
//! frame that first shows a picture does not wait for its decoder. A decoded image is kept beside
//! the file bytes it came from and handed over only for those same bytes
//! ([`WarmFiles::take_decoded`]): a file that changed since is decoded again.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use wolf_parsers::ByteSource;
use wolf_render::Texture;

use crate::files::{GameFiles, data_path};
use crate::refusal::Refusal;

/// The most bytes kept warm at once; a file that would go past it is not read ahead.
pub const WARM_BYTES_MAX: usize = 32 * 1024 * 1024;

/// The largest file read ahead; a bigger one (a long music track) is read when it is played.
pub const WARM_FILE_MAX: usize = 8 * 1024 * 1024;

/// The most bytes of images decoded ahead and kept: their pixels and the file bytes they were
/// decoded from. Smaller on phones, whose picture budget is smaller.
#[cfg_attr(
    target_arch = "wasm32",
    allow(dead_code, reason = "wasm32 decodes nothing ahead")
)]
pub(crate) const DECODED_BYTES_MAX: usize = if cfg!(any(target_os = "android", target_os = "ios")) {
    16 * 1024 * 1024
} else {
    32 * 1024 * 1024
};

/// An image decoded ahead.
#[derive(Debug)]
struct Decoded {
    /// The file bytes it was decoded from.
    source: Vec<u8>,
    texture: Texture,
}

/// What keeping the decoded form of a `width` x `height` image from `source` bytes takes.
fn decoded_cost(source: usize, width: u32, height: u32) -> usize {
    (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(size_of::<wolf_render::Color>())
        .saturating_add(source)
}

impl Decoded {
    fn cost(&self) -> usize {
        decoded_cost(self.source.len(), self.texture.width, self.texture.height)
    }
}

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
    /// Images decoded ahead.
    decoded: HashMap<String, Decoded>,
    /// The sum of the costs in [`Self::decoded`].
    decoded_bytes: usize,
    /// A limit under [`DECODED_BYTES_MAX`], set for a small picture budget.
    decoded_limit: Option<usize>,
}

impl Warm {
    fn remove(&mut self, path: &str) -> Option<Vec<u8>> {
        let bytes = self.files.remove(path)?;
        self.bytes = self.bytes.saturating_sub(bytes.len());
        Some(bytes)
    }

    fn remove_decoded(&mut self, path: &str) -> Option<Decoded> {
        let decoded = self.decoded.remove(path)?;
        self.decoded_bytes = self.decoded_bytes.saturating_sub(decoded.cost());
        Some(decoded)
    }

    fn clear_decoded(&mut self) {
        self.decoded.clear();
        self.decoded_bytes = 0;
    }

    /// How many more bytes of decoded images fit.
    #[cfg_attr(
        target_arch = "wasm32",
        allow(dead_code, reason = "wasm32 decodes nothing ahead")
    )]
    fn decoded_room(&self) -> usize {
        self.decoded_limit
            .map_or(DECODED_BYTES_MAX, |limit| limit.min(DECODED_BYTES_MAX))
            .saturating_sub(self.decoded_bytes)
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
        self.warm_with_images(paths, []);
    }

    /// [`Self::warm`] for `paths` and `images`, decoding the images once they are read: one at a
    /// time, on a thread of its own, in the order given, while they fit in the bytes kept for
    /// decoded images. [`Self::take_decoded`] hands one over.
    pub(crate) fn warm_with_images<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
        images: impl IntoIterator<Item = &'a str>,
    ) {
        let images: Vec<String> = images.into_iter().map(data_path).collect();
        let wanted: Vec<String> = images
            .iter()
            .cloned()
            .chain(paths.into_iter().map(data_path))
            .collect();
        let (generation, todo, undecoded) = {
            let mut warm = self.lock();
            warm.generation = warm.generation.wrapping_add(1);
            let keep: HashSet<&String> = wanted.iter().collect();
            let stale: Vec<String> = warm
                .files
                .keys()
                .chain(warm.decoded.keys())
                .filter(|path| !keep.contains(path))
                .cloned()
                .collect();
            for path in stale {
                warm.remove(&path);
                warm.remove_decoded(&path);
            }
            let mut todo = Vec::new();
            for path in wanted {
                if !warm.files.contains_key(&path) && warm.reading.insert(path.clone()) {
                    todo.push(path);
                }
            }
            let undecoded: Vec<String> = images
                .into_iter()
                .filter(|path| !warm.decoded.contains_key(path))
                .collect();
            (warm.generation, todo, undecoded)
        };
        if !todo.is_empty() || !undecoded.is_empty() {
            spawn_reads(
                Arc::clone(&self.inner),
                Arc::clone(&self.warm),
                generation,
                todo,
                undecoded,
            );
        }
    }

    /// The image decoded ahead from the file at `path`, if it was decoded from `bytes`. It is
    /// given up either way.
    pub(crate) fn take_decoded(&self, path: &str, bytes: &[u8]) -> Option<Texture> {
        let decoded = self.lock().remove_decoded(&data_path(path))?;
        (decoded.source == bytes).then_some(decoded.texture)
    }

    /// The bytes held for images decoded ahead.
    #[cfg(any(test, feature = "mem-stats"))]
    pub(crate) fn decoded_bytes(&self) -> usize {
        self.lock().decoded_bytes
    }

    /// Keeps at most `limit` bytes of decoded images (`None`, or more than
    /// [`DECODED_BYTES_MAX`]: that much). Images held past it are dropped.
    pub(crate) fn set_decoded_limit(&self, limit: Option<usize>) {
        let mut warm = self.lock();
        warm.decoded_limit = limit;
        if limit.is_some_and(|limit| warm.decoded_bytes > limit) {
            warm.clear_decoded();
        }
    }

    /// Drops every image decoded ahead and stops the decoding under way.
    pub(crate) fn drop_decoded(&self) {
        let mut warm = self.lock();
        warm.generation = warm.generation.wrapping_add(1);
        warm.clear_decoded();
    }
}

/// The game is going away: what is left to read or decode for it is dropped.
impl Drop for WarmFiles {
    fn drop(&mut self) {
        let mut warm = self.lock();
        warm.generation = warm.generation.wrapping_add(1);
        warm.files.clear();
        warm.bytes = 0;
        warm.clear_decoded();
    }
}

/// Reads `paths` from `inner` into `warm` on the worker threads, then decodes `images`.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_reads(
    inner: Arc<dyn GameFiles>,
    warm: Arc<Mutex<Warm>>,
    generation: u64,
    paths: Vec<String>,
    images: Vec<String>,
) {
    rayon::spawn(move || {
        use rayon::prelude::*;
        paths
            .into_par_iter()
            .for_each(|path| read_ahead(&*inner, &warm, generation, path));
        if !images.is_empty() {
            spawn_decodes(warm, generation, images);
        }
    });
}

/// Decodes `images` one after the other on a thread of its own, which leaves the worker threads to
/// the frame being drawn.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_decodes(warm: Arc<Mutex<Warm>>, generation: u64, images: Vec<String>) {
    let decoder = std::thread::Builder::new().name("wolf-decode-ahead".into());
    let spawned = decoder.spawn(move || {
        for path in images {
            if !decode_ahead(&warm, generation, &path) {
                break;
            }
        }
    });
    if let Err(error) = spawned {
        log::debug!("no image is decoded ahead: {error}");
    }
}

/// Decodes the warm bytes of `path` and keeps the image, if it fits; whether this call of
/// [`WarmFiles::warm_with_images`] is still the latest.
#[cfg(not(target_arch = "wasm32"))]
fn decode_ahead(warm: &Mutex<Warm>, generation: u64, path: &str) -> bool {
    let (source, room) = {
        let warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
        if warm.generation != generation {
            return false;
        }
        match warm.files.get(path) {
            Some(bytes) if !warm.decoded.contains_key(path) => (bytes.clone(), warm.decoded_room()),
            _ => return true,
        }
    };
    // The header says what the pixels will take, before anything is decoded.
    let fits = Texture::image_dimensions(&source)
        .is_some_and(|(width, height)| decoded_cost(source.len(), width, height) <= room);
    // A broken image is left for the load to report.
    let Some(texture) = fits
        .then(|| Texture::from_image_bytes(&source).ok())
        .flatten()
    else {
        return true;
    };
    let mut warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
    if warm.generation != generation {
        return false;
    }
    let decoded = Decoded { source, texture };
    // Bytes gone meanwhile were taken by a load, which decodes them itself.
    if warm.files.contains_key(path) && decoded.cost() <= warm.decoded_room() {
        warm.decoded_bytes += decoded.cost();
        warm.decoded.insert(path.to_owned(), decoded);
    }
    true
}

/// No threads: nothing is read ahead, and the claims are given back.
#[cfg(target_arch = "wasm32")]
fn spawn_reads(
    _inner: Arc<dyn GameFiles>,
    warm: Arc<Mutex<Warm>>,
    _generation: u64,
    paths: Vec<String>,
    _images: Vec<String>,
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
        self.inner.held_bytes() + self.warm_bytes() + self.decoded_bytes()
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

    /// A `width` x `height` PNG of one color.
    fn png(width: u32, height: u32, red: u8) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([red, 2, 3, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// Waits until the decoded images of `files` take `bytes`.
    fn settle_decoded(files: &WarmFiles, bytes: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while files.decoded_bytes() != bytes {
            assert!(Instant::now() < deadline, "the images never were decoded");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn an_image_decoded_ahead_is_the_one_its_bytes_decode_to() {
        let (first, second) = (png(3, 2, 10), png(2, 2, 20));
        let base = counted(&[
            ("Picture/a.png", first.clone()),
            ("Picture/b.png", second.clone()),
            ("Picture/broken.png", b"no image".to_vec()),
        ]);
        let files = WarmFiles::new(base);
        files.warm_with_images(
            [],
            ["Picture\\a.png", "Picture/b.png", "Picture/broken.png"],
        );
        let cost = decoded_cost(first.len(), 3, 2) + decoded_cost(second.len(), 2, 2);
        settle_decoded(&files, cost);

        assert_eq!(
            files.take_decoded("Picture/a.png", &first),
            Some(Texture::from_image_bytes(&first).unwrap())
        );
        assert_eq!(files.take_decoded("Picture/a.png", &first), None, "once");
        // The file changed since it was decoded: the image is not handed over, nor kept.
        assert_eq!(files.take_decoded("Picture/b.png", &first), None);
        assert_eq!(files.decoded_bytes(), 0);
        assert_eq!(files.take_decoded("Picture/broken.png", b"no image"), None);
    }

    #[test]
    fn decoded_images_stay_within_their_limit_and_go_with_their_scene() {
        let (small, large) = (png(2, 2, 1), png(64, 64, 2));
        let base = counted(&[
            ("Picture/large.png", large.clone()),
            ("Picture/small.png", small.clone()),
        ]);
        let files = WarmFiles::new(base);
        let cost = decoded_cost(small.len(), 2, 2);
        files.set_decoded_limit(Some(cost));
        files.warm_with_images([], ["Picture/large.png", "Picture/small.png"]);
        settle_decoded(&files, cost);
        assert_eq!(files.take_decoded("Picture/large.png", &large), None);

        files.set_decoded_limit(None);
        files.warm_with_images([], ["Picture/small.png"]);
        settle_decoded(&files, cost);
        files.warm(["Picture/large.png"]);
        assert_eq!(files.decoded_bytes(), 0, "a new scene");

        settle(&files);
        files.warm_with_images([], ["Picture/small.png"]);
        settle_decoded(&files, cost);
        files.drop_decoded();
        assert_eq!(files.decoded_bytes(), 0, "memory pressure");
    }
}
