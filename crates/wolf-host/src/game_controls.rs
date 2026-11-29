//! Which controls a game reads, found without playing it: the key input commands (command 123) of
//! its common events and maps ([`wolf_core::scan_key_requirements`]). The touch gamepad shows the
//! buttons the game uses and the library's details sheet lists them.
//!
//! A game has hundreds of maps at most, and reading one is a few milliseconds on a phone, so the
//! scan is done by a [`ControlsScanner`] that a front end steps a file or two a frame: no thread
//! (this crate builds for the browser too) and no hitch. The result is kept by
//! [`ControlsCache`] so a game is scanned once.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wolf_core::{KeyRequirements, KeyboardKeys, scan_key_requirements};
use wolf_parsers::{WolfCommonEventData, WolfMap};

use crate::files::GameFiles;

/// Where a game keeps its common events, in the order they are looked for.
const COMMON_EVENT_FILES: [&str; 2] = ["BasicData/CommonEvent.dat", "CommonEvent.dat"];
/// The folder of the maps.
const MAP_FOLDER: &str = "MapData";

/// What a [`ControlsScanner`] reads next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Job {
    CommonEvents,
    Map(String),
}

/// A scan of one game, done a few files at a time.
pub struct ControlsScanner {
    files: Arc<dyn GameFiles>,
    /// Still to read; the next is the last.
    pending: Vec<Job>,
    found: KeyRequirements,
    /// The files that were not readable or not understood.
    unreadable: usize,
    total: usize,
}

impl std::fmt::Debug for ControlsScanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlsScanner")
            .field("pending", &self.pending.len())
            .field("found", &self.found)
            .finish_non_exhaustive()
    }
}

impl ControlsScanner {
    /// A scan of the game whose files are `files`: its common events and every map.
    pub fn new(files: Arc<dyn GameFiles>) -> Self {
        // In reading order: the common events first (the likeliest to hold the game's key reads),
        // then the maps by name.
        let mut order = vec![Job::CommonEvents];
        order.extend(
            files
                .list(MAP_FOLDER)
                .into_iter()
                .filter(|path| has_extension(path, "mps"))
                .map(Job::Map),
        );
        let total = order.len();
        // The next file is the top of the stack.
        order.reverse();
        Self {
            files,
            pending: order,
            found: KeyRequirements::NONE,
            unreadable: 0,
            total,
        }
    }

    /// Reads up to `files` more files. The result once every file is read: `None` while some
    /// remain, and also when the game has nothing to scan (no common events and no map), whose
    /// controls are unknown.
    pub fn step(&mut self, files: usize) -> Option<KeyRequirements> {
        for _ in 0..files.max(1) {
            let Some(job) = self.pending.pop() else {
                break;
            };
            self.read(&job);
        }
        self.finished()
    }

    /// How much of the scan is done, from 0 to 1.
    #[allow(clippy::cast_precision_loss)]
    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            return 1.0;
        }
        (self.total - self.pending.len()) as f32 / self.total as f32
    }

    /// The result, when every file has been read and the game had something to scan.
    pub fn finished(&self) -> Option<KeyRequirements> {
        (self.pending.is_empty() && self.total > self.unreadable).then_some(self.found)
    }

    fn read(&mut self, job: &Job) {
        let found = match job {
            Job::CommonEvents => COMMON_EVENT_FILES
                .iter()
                .find_map(|path| self.files.read(path))
                .ok_or(())
                .and_then(|bytes| {
                    WolfCommonEventData::from_bytes(&bytes)
                        .map(|events| requirements_of_common(&events))
                        .map_err(|_| ())
                }),
            Job::Map(path) => self.files.read(path).ok_or(()).and_then(|bytes| {
                WolfMap::from_bytes(&bytes)
                    .map(|map| requirements_of_map(&map))
                    .map_err(|_| ())
            }),
        };
        match found {
            Ok(found) => self.found = self.found.union(found),
            Err(()) => self.unreadable += 1,
        }
    }
}

/// What the commands of the common events `data` read.
pub fn requirements_of_common(data: &WolfCommonEventData) -> KeyRequirements {
    data.events
        .iter()
        .fold(KeyRequirements::NONE, |found, event| {
            found.union(scan_key_requirements(&event.commands))
        })
}

/// What the commands of the events of `map` read.
pub fn requirements_of_map(map: &WolfMap) -> KeyRequirements {
    map.events
        .iter()
        .flat_map(|event| &event.pages)
        .fold(KeyRequirements::NONE, |found, page| {
            found.union(scan_key_requirements(&page.commands))
        })
}

fn has_extension(path: &str, extension: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, found)| found.eq_ignore_ascii_case(extension))
}

/// The bits a scan's flags are kept as, in the order of [`KeyRequirements`]'s fields (its extra
/// keys and pad buttons are kept beside them, see [`ControlsCache`]).
fn encode(requirements: KeyRequirements) -> u8 {
    [
        requirements.confirm,
        requirements.cancel,
        requirements.sub,
        requirements.button_4,
        requirements.extended_buttons,
        requirements.mouse,
        requirements.keyboard,
    ]
    .iter()
    .enumerate()
    .fold(0, |bits, (at, &on)| bits | (u8::from(on) << at))
}

fn decode(bits: u8) -> KeyRequirements {
    let on = |at: u32| bits & (1 << at) != 0;
    KeyRequirements {
        confirm: on(0),
        cancel: on(1),
        sub: on(2),
        button_4: on(3),
        extended_buttons: on(4),
        mouse: on(5),
        keyboard: on(6),
        ..KeyRequirements::NONE
    }
}

/// A scan as the text after [`CACHE_TAG`]: the flag bits in decimal, the pad mask in 4 hex digits,
/// then the four 64-key words of the extra keys in 16 hex digits each.
fn to_line(requirements: KeyRequirements) -> String {
    let [a, b, c, d] = requirements.extra_keys.words();
    format!(
        "{} {:04x} {a:016x} {b:016x} {c:016x} {d:016x}",
        encode(requirements),
        requirements.pad_mask
    )
}

/// The scan [`to_line`] wrote; `None` for anything else.
fn from_line(line: &str) -> Option<KeyRequirements> {
    let mut fields = line.split_ascii_whitespace();
    let bits = fields.next()?.parse::<u8>().ok()?;
    let pad_mask = u16::from_str_radix(fields.next()?, 16).ok()?;
    let mut words = [0u64; 4];
    for word in &mut words {
        *word = u64::from_str_radix(fields.next()?, 16).ok()?;
    }
    if fields.next().is_some() {
        return None;
    }
    Some(KeyRequirements {
        extra_keys: KeyboardKeys::from_words(words),
        pad_mask,
        ..decode(bits)
    })
}

/// The controls found for each game, kept in a folder so a game is scanned once. A game that
/// is changed (a new version, a patch) is scanned again when its file is deleted; a stale
/// answer only costs the pad a button or a missing one, never the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlsCache {
    root: PathBuf,
}

/// The extension of a game's file in the cache.
const CACHE_EXTENSION: &str = "controls";
/// What a cache file starts with, so a file of another kind is not taken for one. Version 2 added
/// the extra keys and pad buttons; a version 1 file reads as never scanned, so the game is scanned
/// once more for them.
const CACHE_TAG: &str = "controls-v2 ";

impl ControlsCache {
    /// The cache in the folder `root`, which need not exist yet.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn file(&self, slug: &str) -> Option<PathBuf> {
        let plain = !slug.is_empty()
            && slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        plain.then(|| self.root.join(format!("{slug}.{CACHE_EXTENSION}")))
    }

    /// What was found for the game `slug`; `None` when it was never scanned or the file is not
    /// a cache file.
    pub fn load(&self, slug: &str) -> Option<KeyRequirements> {
        let text = std::fs::read_to_string(self.file(slug)?).ok()?;
        from_line(text.trim().strip_prefix(CACHE_TAG)?)
    }

    /// Keeps what was found for the game `slug`.
    ///
    /// # Errors
    ///
    /// `slug` is not a plain name, or the file cannot be written.
    pub fn save(&self, slug: &str, requirements: KeyRequirements) -> std::io::Result<()> {
        let path = self.file(slug).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a game's name")
        })?;
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(path, format!("{CACHE_TAG}{}\n", to_line(requirements)))
    }

    /// The folder the files are in.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::MemoryFiles;
    use pretty_assertions::assert_eq;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-controls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_game_with_no_files_to_read_has_unknown_controls() {
        let files: Arc<dyn GameFiles> = Arc::new(MemoryFiles::new());
        let mut scanner = ControlsScanner::new(files);
        assert_eq!(scanner.step(10), None);
        assert_eq!(scanner.finished(), None);
        assert!((scanner.progress() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn files_that_are_not_event_data_are_unreadable_and_leave_the_controls_unknown() {
        let mut memory = MemoryFiles::new();
        memory.insert("BasicData/CommonEvent.dat", b"not wolf data".to_vec());
        memory.insert("MapData/Map001.mps", b"nor this".to_vec());
        memory.insert("MapData/readme.txt", b"ignored".to_vec());
        let files = crate::files::open_memory_files(memory);
        let mut scanner = ControlsScanner::new(files);
        assert_eq!(scanner.step(1), None, "one of two files is read");
        assert!(scanner.progress() > 0.0 && scanner.progress() < 1.0);
        assert_eq!(scanner.step(1), None, "all unreadable: unknown");
        assert!((scanner.progress() - 1.0).abs() < f32::EPSILON);
    }

    /// Steps a scan of the game in `data` to its end, a few files at a time.
    fn scan_to_the_end(data: &Path) -> (ControlsScanner, KeyRequirements) {
        let mut scanner = ControlsScanner::new(crate::files::open_dir_files(data));
        let mut steps = 0;
        let found = loop {
            steps += 1;
            assert!(steps < 100_000, "the scan must end");
            if let Some(found) = scanner.step(4) {
                break found;
            }
        };
        assert!((scanner.progress() - 1.0).abs() < f32::EPSILON);
        // Stepping a finished scan changes nothing.
        assert_eq!(scanner.step(4), Some(found));
        (scanner, found)
    }

    #[test]
    fn a_game_is_scanned_to_the_end_and_one_that_reads_no_key_needs_none() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        let (_, found) = scan_to_the_end(&data);
        assert_eq!(found, KeyRequirements::NONE);
    }

    #[test]
    fn the_sample_game_is_scanned_and_reads_the_basic_buttons() {
        let Some(data) = crate::fixtures::path("sample_ja/Data") else {
            return;
        };
        let (_, found) = scan_to_the_end(&data);
        assert!(found.confirm && found.cancel, "{found:?}");
    }

    #[test]
    fn the_file_names_of_maps_are_matched_by_extension_ignoring_case() {
        assert!(has_extension("MapData/Map001.mps", "mps"));
        assert!(has_extension("MapData/MAP001.MPS", "mps"));
        assert!(!has_extension("MapData/Map001.dat", "mps"));
        assert!(!has_extension("MapData/mps", "mps"));
    }

    #[test]
    fn a_found_set_of_controls_is_kept_and_read_back() {
        let dir = scratch("cache");
        let cache = ControlsCache::new(&dir);
        assert_eq!(cache.load("game"), None);
        let found = KeyRequirements {
            confirm: true,
            sub: true,
            button_4: true,
            mouse: true,
            ..KeyRequirements::NONE
        };
        cache.save("game", found).unwrap();
        assert_eq!(cache.load("game"), Some(found));
        // Another kind of file, and a name that is no plain file name, are no cache.
        std::fs::write(dir.join("other.controls"), "hello").unwrap();
        assert_eq!(cache.load("other"), None);
        assert!(cache.save("../escape", found).is_err());
        assert_eq!(cache.load("../escape"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_extra_keys_and_pad_buttons_are_kept_and_read_back() {
        let dir = scratch("cache-v2");
        let cache = ControlsCache::new(&dir);
        let mut extra_keys = KeyboardKeys::NONE;
        for dik in [0x1D, 0x1E, 0x9D, 0xD1] {
            extra_keys.set(dik, true);
        }
        let found = KeyRequirements {
            confirm: true,
            keyboard: true,
            extra_keys,
            pad_mask: 0b0100_0000_0000_1000,
            ..KeyRequirements::NONE
        };
        cache.save("game", found).unwrap();
        let text = std::fs::read_to_string(dir.join("game.controls")).unwrap();
        assert!(text.starts_with("controls-v2 "), "{text}");
        assert_eq!(cache.load("game"), Some(found));
        assert_eq!(
            cache.load("game").unwrap().suggested_quick_keys(),
            found.suggested_quick_keys()
        );
        // A cut or padded line is no cache.
        std::fs::write(dir.join("short.controls"), "controls-v2 7 0008 0 0 0\n").unwrap();
        assert_eq!(cache.load("short"), None);
        std::fs::write(dir.join("long.controls"), "controls-v2 7 0008 0 0 0 0 0\n").unwrap();
        assert_eq!(cache.load("long"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_1_file_reads_as_never_scanned_so_the_game_is_scanned_again() {
        let dir = scratch("cache-v1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("game.controls"), "controls-v1 7\n").unwrap();
        let cache = ControlsCache::new(&dir);
        assert_eq!(cache.load("game"), None);
        // The next save writes version 2 over it.
        cache.save("game", KeyRequirements::default()).unwrap();
        assert_eq!(cache.load("game"), Some(KeyRequirements::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_combination_survives_the_encoding() {
        for bits in 0..128u8 {
            assert_eq!(encode(decode(bits)), bits);
        }
    }
}
