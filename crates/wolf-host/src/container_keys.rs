//! The hooks for containers whose keys the player is not given: where a container was
//! found, with its game's executables and the files beside it ([`ContainerContext`]), and the resolvers a [`ContainerRegistry`] asks for keys
//! ([`ContainerKeyResolver`]).
//!
//! A container that needs a key the registry does not hold is refused for it
//! ([`Refusal::NeedsKey`], [`Refusal::WrongKey`], [`Refusal::Protected`]). Before that refusal
//! stands, the registry shows each of its resolvers the container's context and the refusal,
//! in the order they were added. When a resolver answers with keys, the container is mounted
//! again with them, once. The first mount that succeeds is kept. If none succeeds, the first
//! refusal stands. The player itself registers no resolver: a front end built on this crate
//! adds its own ([`ContainerRegistry::with_key_resolver`]).
//!
//! [`ContainerRegistry`]: crate::ContainerRegistry
//! [`ContainerRegistry::with_key_resolver`]: crate::ContainerRegistry::with_key_resolver

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;

use wolf_parsers::{ArchiveKeyConfig, ByteSource};

#[cfg(not(target_arch = "wasm32"))]
use crate::file_source::FileSource;
use crate::files::GameFiles;
#[cfg(not(target_arch = "wasm32"))]
use crate::files::resolve_ignoring_case;
use crate::refusal::Refusal;
use crate::sideload::GAME_EXECUTABLES;

/// Where a container being mounted was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContainerOrigin {
    /// A file in a folder on disk.
    Folder,
    /// An entry of a game's files that are held elsewhere: a ZIP, 7z or RAR package, files in
    /// memory, the assets of an app package.
    Files,
    /// A container handed to the registry alone, with no game around it
    /// ([`ContainerRegistry::mount`](crate::ContainerRegistry::mount)).
    Detached,
}

/// The executables of a game, opened only when one is asked for.
pub trait GameExecutables: Send + Sync {
    /// The executable called `name` (a plain file name such as `Game.exe`, matched ignoring
    /// case), or `None` when the game does not have it or it cannot be opened.
    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>>;
}

/// The executables a game's files hold ([`GameFiles::open_executable`]).
struct FilesExecutables(Arc<dyn GameFiles>);

impl GameExecutables for FilesExecutables {
    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        self.0.open_executable(name)
    }
}

/// The executables in the first of some folders on disk that holds each one.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub(crate) struct FolderExecutables {
    folders: Vec<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FolderExecutables {
    /// The executables of `folders`, searched in order.
    pub(crate) fn new(folders: Vec<PathBuf>) -> Self {
        Self { folders }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl GameExecutables for FolderExecutables {
    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        if !is_plain_file_name(name) {
            return None;
        }
        self.folders
            .iter()
            .filter_map(|folder| resolve_ignoring_case(folder, name))
            .find_map(|path| FileSource::open(&path).ok())
            .map(|source| Arc::new(source) as Arc<dyn ByteSource>)
    }
}

/// The other files in the folder that holds a container, read only when one is asked for.
pub trait ContainerSiblings: Send + Sync {
    /// The file called `name` (a plain file name, matched ignoring case) in the folder that
    /// holds the container, read whole; `None` when there is none or it cannot be read.
    fn read_sibling(&self, name: &str) -> Option<Vec<u8>>;
}

/// The siblings of a container among a game's files: the entries of the folder `folder` of
/// them (`""` for the root).
struct FilesSiblings {
    files: Arc<dyn GameFiles>,
    folder: String,
}

impl ContainerSiblings for FilesSiblings {
    fn read_sibling(&self, name: &str) -> Option<Vec<u8>> {
        let prefix = if self.folder.is_empty() {
            String::new()
        } else {
            format!("{}/", self.folder)
        };
        let path = self.files.list(&self.folder).into_iter().find(|path| {
            path.strip_prefix(&prefix)
                .is_some_and(|entry| entry.eq_ignore_ascii_case(name))
        })?;
        self.files.read(&path)
    }
}

/// The siblings of a container file in a folder on disk.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub(crate) struct FolderSiblings {
    folder: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FolderSiblings {
    /// The siblings of the container file at `path`: the files of the folder that holds it.
    pub(crate) fn of(path: &std::path::Path) -> Self {
        let folder = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        Self {
            folder: folder.to_path_buf(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ContainerSiblings for FolderSiblings {
    fn read_sibling(&self, name: &str) -> Option<Vec<u8>> {
        let path = resolve_ignoring_case(&self.folder, name)?;
        if !path.is_file() {
            return None;
        }
        std::fs::read(path).ok()
    }
}

/// Whether `name` names a file in a folder, not a path out of it.
fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}

/// What a [`ContainerKeyResolver`] is shown of a container that was refused: its name, where it
/// was found, and the executables of the game it belongs to, opened only when asked for.
#[derive(Clone)]
pub struct ContainerContext {
    name: String,
    location: Option<String>,
    origin: ContainerOrigin,
    executables: Option<Arc<dyn GameExecutables>>,
    siblings: Option<Arc<dyn ContainerSiblings>>,
}

impl ContainerContext {
    /// The context of the container `name` found at `origin`, with no executable or sibling
    /// file to show.
    pub fn new(name: impl Into<String>, origin: ContainerOrigin) -> Self {
        Self {
            name: name.into(),
            location: None,
            origin,
            executables: None,
            siblings: None,
        }
    }

    /// The context of the container `name` handed to the registry alone.
    pub fn detached(name: impl Into<String>) -> Self {
        Self::new(name, ContainerOrigin::Detached)
    }

    /// The context of a container found at `location` (a path on disk) and mounted under
    /// another name: a container given alone as the game's data mounts as `Data.<ext>`.
    #[must_use]
    pub fn located_at(mut self, location: impl Into<String>) -> Self {
        self.location = Some(location.into());
        self
    }

    /// The context with `executables` as the game's executables.
    #[must_use]
    pub fn with_executables(mut self, executables: Arc<dyn GameExecutables>) -> Self {
        self.executables = Some(executables);
        self
    }

    /// The context with the executables that `files` holds ([`GameFiles::open_executable`]).
    #[must_use]
    pub fn with_executables_of(self, files: Arc<dyn GameFiles>) -> Self {
        self.with_executables(Arc::new(FilesExecutables(files)))
    }

    /// The context with `siblings` as the files beside the container.
    #[must_use]
    pub fn with_siblings(mut self, siblings: Arc<dyn ContainerSiblings>) -> Self {
        self.siblings = Some(siblings);
        self
    }

    /// The context with the files beside the container among `files`: the entries of the
    /// folder of `files` that holds [`Self::name`].
    #[must_use]
    pub fn with_siblings_of(self, files: Arc<dyn GameFiles>) -> Self {
        let folder = self
            .name
            .rsplit_once('/')
            .map_or_else(String::new, |(folder, _)| folder.to_owned());
        self.with_siblings(Arc::new(FilesSiblings { files, folder }))
    }

    /// The name the container is mounted under: a path on disk, a path among the game's files,
    /// or `Data.<ext>` for a container given alone as the game's data.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where the container was found: the path it was read from, which is [`Self::name`] unless
    /// it was mounted under another name ([`Self::located_at`]).
    pub fn location(&self) -> &str {
        self.location.as_deref().unwrap_or(&self.name)
    }

    /// Where the container was found.
    pub fn origin(&self) -> ContainerOrigin {
        self.origin
    }

    /// The game's executable called `name` (a plain file name, matched ignoring case). `None`
    /// when the game does not have it, or when the context knows no executable.
    pub fn executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        if !is_plain_file_name(name) {
            return None;
        }
        self.executables.as_ref()?.open_executable(name)
    }

    /// The game's executable, `Game.exe` first, then `GamePro.exe`, with the name it was found
    /// under.
    pub fn game_executable(&self) -> Option<(&'static str, Arc<dyn ByteSource>)> {
        GAME_EXECUTABLES
            .iter()
            .find_map(|&name| Some((name, self.executable(name)?)))
    }

    /// The file called `name` (a plain file name, matched ignoring case) in the folder that
    /// holds the container, read whole: a file the game keeps beside its archives. `None` when
    /// there is none, or when the context knows no folder (a container given alone).
    pub fn read_sibling(&self, name: &str) -> Option<Vec<u8>> {
        if !is_plain_file_name(name) {
            return None;
        }
        self.siblings.as_ref()?.read_sibling(name)
    }
}

/// The name and origin only: the executables are opened when asked for.
impl fmt::Debug for ContainerContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContainerContext")
            .field("name", &self.name)
            .field("location", &self.location())
            .field("origin", &self.origin)
            .field("executables", &self.executables.is_some())
            .field("siblings", &self.siblings.is_some())
            .finish()
    }
}

/// The keys a [`ContainerKeyResolver`] gives for a container, to mount it again with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerKeys {
    /// The passphrase to mount with in place of the registry's game passphrase. `None`
    /// keeps the registry's.
    pub passphrase: Option<Vec<u8>>,
    /// The entries added to the registry's archive key configuration for this mount
    /// ([`ArchiveKeyConfig::merge`]). `None` adds none.
    pub archive_keys: Option<ArchiveKeyConfig>,
}

impl ContainerKeys {
    /// The keys with `passphrase` alone.
    pub fn passphrase(passphrase: impl Into<Vec<u8>>) -> Self {
        Self {
            passphrase: Some(passphrase.into()),
            archive_keys: None,
        }
    }

    /// The keys with the archive key configuration `overlay` alone.
    pub fn archive_keys(overlay: ArchiveKeyConfig) -> Self {
        Self {
            passphrase: None,
            archive_keys: Some(overlay),
        }
    }
}

/// Finds keys for a container that was refused for want of one: a hook of a front end built on
/// this crate ([`ContainerRegistry::with_key_resolver`](crate::ContainerRegistry::with_key_resolver)).
///
/// A resolver may be called from a worker thread and once for each container of a game. One
/// that does costly work (reading an executable) should remember what it found.
pub trait ContainerKeyResolver: Send + Sync {
    /// The keys to mount the container of `context` again with, after it was refused for
    /// `refusal`. `None` leaves it to the next resolver, and then to the refusal.
    fn resolve(&self, context: &ContainerContext, refusal: Refusal) -> Option<ContainerKeys>;
}

impl<F> ContainerKeyResolver for F
where
    F: Fn(&ContainerContext, Refusal) -> Option<ContainerKeys> + Send + Sync,
{
    fn resolve(&self, context: &ContainerContext, refusal: Refusal) -> Option<ContainerKeys> {
        self(context, refusal)
    }
}

/// Whether `refusal` is one that keys can lift, so the resolvers are asked.
pub(crate) fn is_key_refusal(refusal: Refusal) -> bool {
    matches!(
        refusal,
        Refusal::NeedsKey | Refusal::WrongKey | Refusal::Protected
    )
}

#[cfg(test)]
mod tests;
