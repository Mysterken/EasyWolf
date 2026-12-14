//! The files held in memory ([`MemoryFiles`]): each one here, or in a source that keeps its
//! bytes elsewhere.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use wolf_parsers::ByteSource;

use super::{CaseIndex, GameFiles, data_path, list_table};
use crate::containers::read_whole;
use crate::refusal::is_wrapped_non_font;

/// A file of [`MemoryFiles`]: held here, or in a source read when asked for.
#[derive(Clone)]
enum StoredFile {
    Bytes(Vec<u8>),
    Source(Arc<dyn ByteSource>),
}

impl StoredFile {
    /// The whole content; `None` when the source cannot be read.
    fn contents(&self) -> Option<Cow<'_, [u8]>> {
        match self {
            Self::Bytes(bytes) => Some(Cow::Borrowed(bytes)),
            Self::Source(source) => read_whole(&**source).ok().map(Cow::Owned),
        }
    }

    fn len(&self) -> u64 {
        match self {
            Self::Bytes(bytes) => ByteSource::len(bytes),
            Self::Source(source) => source.len(),
        }
    }
}

/// Equal when both have the same content, however each holds it.
impl PartialEq for StoredFile {
    fn eq(&self, other: &Self) -> bool {
        if let (Self::Source(own), Self::Source(their)) = (self, other)
            && Arc::ptr_eq(own, their)
        {
            return true;
        }
        self.len() == other.len()
            && self
                .contents()
                .zip(other.contents())
                .is_some_and(|(own, their)| own == their)
    }
}

/// A `Data` folder held in memory, as the browser fetches it. A path is found ignoring case when
/// the exact spelling is missing, as on the game's own disk (`CaseIndex`).
///
/// A file may instead be held by a [`ByteSource`] ([`Self::insert_source`]) that keeps its bytes
/// elsewhere: they are read when the file is, and an archive among such files is read by ranges.
#[derive(Default, Clone)]
pub struct MemoryFiles {
    files: BTreeMap<String, StoredFile>,
    /// The first of `files` by sorted path for each lower-cased path.
    lower: CaseIndex,
    /// The game's executables by lower-cased name ([`Self::insert_executable`]).
    executables: BTreeMap<String, Arc<dyn ByteSource>>,
}

/// Equal when both hold the same files.
impl PartialEq for MemoryFiles {
    fn eq(&self, other: &Self) -> bool {
        self.files == other.files
    }
}

impl Eq for MemoryFiles {}

impl MemoryFiles {
    /// Creates an empty set of files.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces the file at `path` (`\` or `/` separated; a leading
    /// `./` or `/` is dropped).
    pub fn insert(&mut self, path: &str, bytes: Vec<u8>) {
        self.store(path, StoredFile::Bytes(bytes));
    }

    /// [`Self::insert`] for a file whose bytes stay in `source` until they are read.
    pub fn insert_source(&mut self, path: &str, source: Arc<dyn ByteSource>) {
        self.store(path, StoredFile::Source(source));
    }

    fn store(&mut self, path: &str, file: StoredFile) {
        let path = data_path(path);
        self.lower.insert(&path);
        self.files.insert(path, file);
    }

    /// Adds or replaces the game's executable called `name` (`Game.exe`), which is kept beside
    /// the files rather than among them ([`GameFiles::open_executable`]).
    pub fn insert_executable(&mut self, name: &str, bytes: Vec<u8>) {
        self.insert_executable_source(name, Arc::new(bytes));
    }

    /// [`Self::insert_executable`] for an executable whose bytes stay in `source`.
    pub fn insert_executable_source(&mut self, name: &str, source: Arc<dyn ByteSource>) {
        self.executables.insert(name.to_ascii_lowercase(), source);
    }

    /// Returns the number of files held.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns whether no file is held.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The paths of the files held, sorted.
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        self.files.keys()
    }
}

/// The file names only: the bytes run to megabytes.
impl fmt::Debug for MemoryFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.files.keys()).finish()
    }
}

impl GameFiles for MemoryFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let key = self.lower.canonical(&self.files, path)?;
        self.files.get(key)?.contents().map(Cow::into_owned)
    }

    fn open_source(&self, path: &str) -> Option<Arc<dyn ByteSource>> {
        let key = self.lower.canonical(&self.files, path)?;
        match self.files.get(key)? {
            StoredFile::Source(source) => Some(Arc::clone(source)),
            StoredFile::Bytes(_) => None,
        }
    }

    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.files
            .values()
            .map(|file| match file {
                StoredFile::Bytes(bytes) => bytes.capacity(),
                StoredFile::Source(source) => source.resident_bytes(),
            })
            .sum()
    }

    /// Files directly inside `dir`, and the first level of its folders; `dir` in any case.
    fn list(&self, dir: &str) -> Vec<String> {
        list_table(&self.files, dir)
    }

    fn has_protected_name(&self) -> Option<bool> {
        Some(
            self.files
                .keys()
                .any(|path| path.split('/').any(is_wrapped_non_font)),
        )
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        self.executables.get(&name.to_ascii_lowercase()).cloned()
    }
}
