//! Container formats: the files a game is packaged in, read as a folder of
//! its `Data` tree.
//!
//! A [`ContainerProvider`] recognises one format and mounts a container's
//! bytes as [`GameFiles`], in memory. The [`ContainerRegistry`] a front end is
//! started with decides which formats it reads: [`ContainerRegistry::builtin`]
//! holds ZIP and the editor's own `.wolf` archives, and a front end built on
//! this crate may add more after them ([`ContainerRegistry::with`]) or before them
//! ([`ContainerRegistry::prepend`]), and resolvers that find the keys of containers the
//! player gave none for ([`ContainerRegistry::with_key_resolver`], [`crate::container_keys`]).

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use wolf_parsers::{ArchiveKeyConfig, ByteSource, WolfArchive, WolfArchiveError};

use crate::container_keys::{ContainerContext, ContainerKeyResolver, is_key_refusal};
use crate::files::{GameFiles, MemoryFiles, data_path, is_archive_name};
use crate::refusal::{Refusal, is_wrapped_non_font};
#[cfg(any(feature = "archive-7z", feature = "archive-rar"))]
use crate::sideload::ArchiveKind;

/// A container that cannot be mounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerError {
    /// No provider of the registry claims the container.
    Unclaimed(String),
    /// The provider claimed it and could not read it.
    Unreadable(String),
    /// The container is one the player does not play ([`Refusal`]).
    Refused(Refusal),
}

impl fmt::Display for ContainerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unclaimed(name) => write!(f, "{name}: no container format reads it"),
            Self::Unreadable(why) => f.write_str(why),
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

impl std::error::Error for ContainerError {}

impl From<WolfArchiveError> for ContainerError {
    fn from(error: WolfArchiveError) -> Self {
        match error {
            WolfArchiveError::Protected => Self::Refused(Refusal::Protected),
            WolfArchiveError::UnsupportedCryptVersion(_) => {
                Self::Refused(Refusal::UnsupportedVersion)
            }
            WolfArchiveError::NeedsKey => Self::Refused(Refusal::NeedsKey),
            WolfArchiveError::WrongKey => Self::Refused(Refusal::WrongKey),
            other => Self::Unreadable(other.to_string()),
        }
    }
}

/// One container format. A provider is shared between the threads that mount containers
/// ([`RegistrySeed`]), so it holds no state that is not behind a lock.
pub trait ContainerProvider: Send + Sync {
    /// A short stable name of the format (`"wolf"`, `"zip"`).
    fn id(&self) -> &'static str;

    /// Whether this format reads the container called `name` whose first
    /// bytes are `head`. `head` is empty when only the names of the files are
    /// known (the assets of an APK), so a format recognised by its magic
    /// alone does not claim there.
    fn claims(&self, name: &str, head: &[u8]) -> bool;

    /// The files in `bytes`, read in memory. A container named `Data.<ext>`
    /// holds the `Data` folder itself; any other mounts as the folder of its
    /// name (`SE.wolf` is `SE/…`).
    ///
    /// # Errors
    ///
    /// The container cannot be read.
    fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError>;

    /// [`Self::mount`] with the game passphrase the player gave, if any. A format
    /// without keys ignores it.
    ///
    /// # Errors
    ///
    /// As [`Self::mount`].
    fn mount_keyed(
        &self,
        name: &str,
        bytes: Vec<u8>,
        _key: Option<&[u8]>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount(name, bytes)
    }

    /// [`Self::mount_keyed`] with the archive key configuration the registry holds. A
    /// format that has no use for it ignores it.
    ///
    /// # Errors
    ///
    /// As [`Self::mount`].
    fn mount_configured(
        &self,
        name: &str,
        bytes: Vec<u8>,
        key: Option<&[u8]>,
        _config: &ArchiveKeyConfig,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_keyed(name, bytes, key)
    }

    /// [`Self::mount_keyed`] for a container that is read from `src` by byte
    /// ranges, not handed over whole. The default reads the whole source and
    /// mounts the bytes, so a format that has no use for ranges is not
    /// changed; a format that does override it and keeps `src`.
    ///
    /// # Errors
    ///
    /// As [`Self::mount`], and the source cannot be read.
    fn mount_source(
        &self,
        name: &str,
        src: Arc<dyn ByteSource>,
        key: Option<&[u8]>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let bytes =
            read_whole(&*src).map_err(|error| ContainerError::Unreadable(error.to_string()))?;
        self.mount_keyed(name, bytes, key)
    }

    /// [`Self::mount_source`] with the archive key configuration the registry holds. The
    /// default reads the whole source and mounts the bytes
    /// ([`Self::mount_configured`]).
    ///
    /// # Errors
    ///
    /// As [`Self::mount_source`].
    fn mount_source_configured(
        &self,
        name: &str,
        src: Arc<dyn ByteSource>,
        key: Option<&[u8]>,
        config: &ArchiveKeyConfig,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let bytes =
            read_whole(&*src).map_err(|error| ContainerError::Unreadable(error.to_string()))?;
        self.mount_configured(name, bytes, key, config)
    }

    /// Whether containers of this format found among a game's files are
    /// mounted below them. A format that stands for a whole game (a ZIP of
    /// the game folder) says no.
    fn mounts_inside_games(&self) -> bool {
        true
    }
}

/// What another thread needs to build a registry that reads as a [`ContainerRegistry`] does: its
/// providers and resolvers, which are shared, and the game passphrase and archive keys it held
/// when [`ContainerRegistry::seed`] took them. [`Self::registry`] builds the registry.
#[derive(Clone)]
pub struct RegistrySeed {
    formats: Formats,
    game_passphrase: Option<Vec<u8>>,
    archive_keys: ArchiveKeyConfig,
}

impl RegistrySeed {
    /// A registry with the providers, resolvers and settings of the registry this was taken
    /// from.
    pub fn registry(&self) -> ContainerRegistry {
        ContainerRegistry {
            formats: self.formats.clone(),
            game_passphrase: RwLock::new(self.game_passphrase.clone()),
            archive_keys: RwLock::new(self.archive_keys.clone()),
        }
    }
}

/// The ids of the formats only: the settings hold keys.
impl fmt::Debug for RegistrySeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.formats.ids()).finish()
    }
}

/// The providers and resolvers of a registry, fixed once it is built and shared by its seeds.
#[derive(Clone)]
struct Formats {
    /// The providers, in the order they are asked.
    providers: Vec<Arc<dyn ContainerProvider>>,
    /// The provider of the editor's `.wolf` archives among `providers`, whose tables can be read
    /// on their own ([`ContainerRegistry::open_wolf_table`]).
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "tables are read on their own only from a folder on disk"
        )
    )]
    wolf: Arc<dyn ContainerProvider>,
    /// The resolvers asked for keys, in order ([`ContainerRegistry::with_key_resolver`]).
    resolvers: Vec<Arc<dyn ContainerKeyResolver>>,
}

impl Formats {
    fn ids(&self) -> Vec<&'static str> {
        self.providers
            .iter()
            .map(|provider| provider.id())
            .collect()
    }
}

/// Which file names are archives inside a game (`Data.wolf`, `SE.wolf`): the built-in `.wolf`
/// ones, or every name a registry's in-game providers claim ([`ContainerRegistry::is_container_name`]).
///
/// The checks that look at names alone ask it: finding a game's `Data` folder, refusing a
/// protection's renamed archives, choosing the files an import copies. A registry that reads
/// more formats has their games found and not refused; with [`Self::BUILTIN`], or the built-in
/// registry, nothing changes.
#[derive(Clone, Copy, Default)]
pub struct ArchiveNames<'a> {
    registry: Option<&'a ContainerRegistry>,
}

impl<'a> ArchiveNames<'a> {
    /// The `.wolf` archives the player reads without anything added ([`crate::is_archive_name`]).
    pub const BUILTIN: Self = Self { registry: None };

    /// The archive names `registry` reads.
    pub fn of(registry: &'a ContainerRegistry) -> Self {
        Self {
            registry: Some(registry),
        }
    }

    /// Whether `name` (a file name or a path) is an archive inside a game.
    pub fn reads(self, name: &str) -> bool {
        match self.registry {
            Some(registry) => registry.is_container_name(name),
            None => crate::files::is_archive_name(name),
        }
    }
}

impl fmt::Debug for ArchiveNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.registry {
            Some(registry) => f
                .debug_tuple("ArchiveNames")
                .field(&registry.ids())
                .finish(),
            None => f.write_str("ArchiveNames::BUILTIN"),
        }
    }
}

/// The container formats a front end reads, and the keys it reads them with.
///
/// The registry can be shared between threads: its providers and resolvers are fixed when it is
/// built, and its settings are behind locks. [`Self::seed`] hands them to another thread.
pub struct ContainerRegistry {
    formats: Formats,
    /// The game passphrase the player gave ([`Self::with_game_passphrase`]).
    game_passphrase: RwLock<Option<Vec<u8>>>,
    /// The archive key configuration `.wolf` archives are opened with: the
    /// platform default, plus what the player added ([`Self::merge_archive_keys`]).
    archive_keys: RwLock<ArchiveKeyConfig>,
}

/// The value behind `lock` for reading, whether or not a writer panicked while it held it: the
/// settings are replaced whole, so none is ever left half written.
fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

/// The value behind `lock` for writing, as [`read_lock`].
fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

impl ContainerRegistry {
    /// ZIP, 7z and RAR archives of a game, and the editor's `.wolf` archives.
    pub fn builtin() -> Self {
        let wolf: Arc<dyn ContainerProvider> = Arc::new(WolfArchiveProvider);
        Self {
            formats: Formats {
                providers: vec![
                    Arc::new(ZipProvider),
                    #[cfg(feature = "archive-7z")]
                    Arc::new(SevenZProvider),
                    #[cfg(feature = "archive-rar")]
                    Arc::new(RarProvider),
                    Arc::clone(&wolf),
                ],
                wolf,
                resolvers: Vec::new(),
            },
            game_passphrase: RwLock::new(None),
            archive_keys: RwLock::new(ArchiveKeyConfig::platform_default()),
        }
    }

    /// What another thread needs to build a registry that reads as this one does: the
    /// providers and resolvers, and the game passphrase and archive keys it holds now
    /// ([`RegistrySeed::registry`]).
    pub fn seed(&self) -> RegistrySeed {
        RegistrySeed {
            formats: self.formats.clone(),
            game_passphrase: self.game_passphrase(),
            archive_keys: self.archive_keys(),
        }
    }

    /// The registry with `key` as the game passphrase: the password the creator
    /// of a game chose for its archives, for formats that have one. The
    /// player gives it (`--game-passphrase`, `EASYWOLF_GAME_PASSPHRASE`, a prompt);
    /// no key ships with the player.
    #[must_use]
    pub fn with_game_passphrase(self, key: Vec<u8>) -> Self {
        self.set_game_passphrase(Some(key));
        self
    }

    /// Replaces the game passphrase (`None` removes it), for the containers
    /// mounted from now on.
    pub fn set_game_passphrase(&self, key: Option<Vec<u8>>) {
        *write_lock(&self.game_passphrase) = key;
    }

    /// Whether a game passphrase was given.
    pub fn has_game_passphrase(&self) -> bool {
        read_lock(&self.game_passphrase).is_some()
    }

    /// Adds the entries of `overlay` to the archive key configuration, keeping
    /// the ones it already holds, for the containers mounted from now on.
    pub fn merge_archive_keys(&self, overlay: ArchiveKeyConfig) {
        write_lock(&self.archive_keys).merge(overlay);
    }

    /// Replaces the archive key configuration, for the containers mounted from
    /// now on.
    pub fn set_archive_keys(&self, config: ArchiveKeyConfig) {
        *write_lock(&self.archive_keys) = config;
    }

    /// Whether the archive key configuration differs from the platform default.
    pub fn has_custom_archive_keys(&self) -> bool {
        *read_lock(&self.archive_keys) != ArchiveKeyConfig::platform_default()
    }

    /// The game passphrase as it is now.
    fn game_passphrase(&self) -> Option<Vec<u8>> {
        read_lock(&self.game_passphrase).clone()
    }

    /// The archive key configuration as it is now.
    fn archive_keys(&self) -> ArchiveKeyConfig {
        read_lock(&self.archive_keys).clone()
    }

    /// The registry with `provider` added after the ones it holds: of two
    /// that claim a container, the first in the order reads it.
    #[must_use]
    pub fn with(mut self, provider: Box<dyn ContainerProvider>) -> Self {
        self.formats.providers.push(Arc::from(provider));
        self
    }

    /// The registry with `provider` added before the ones it holds, the built-in
    /// ones included, so that it reads every container it claims.
    #[must_use]
    pub fn prepend(mut self, provider: Box<dyn ContainerProvider>) -> Self {
        self.formats.providers.insert(0, Arc::from(provider));
        self
    }

    /// The registry with `resolver` asked for keys after the resolvers it holds, when a
    /// container is refused for want of a key ([`crate::container_keys`]).
    #[must_use]
    pub fn with_key_resolver(mut self, resolver: impl ContainerKeyResolver + 'static) -> Self {
        self.formats.resolvers.push(Arc::new(resolver));
        self
    }

    /// The names of the formats, in the order they are asked.
    pub fn ids(&self) -> Vec<&'static str> {
        self.formats.ids()
    }

    /// The first provider that claims the container `name` starting with `head`.
    pub fn provider_for(&self, name: &str, head: &[u8]) -> Option<&dyn ContainerProvider> {
        self.formats
            .providers
            .iter()
            .map(AsRef::as_ref)
            .find(|provider| provider.claims(name, head))
    }

    /// Whether a file called `name` among a game's files is a container to
    /// mount below them (judged by its name alone).
    pub fn is_container_name(&self, name: &str) -> bool {
        self.formats
            .providers
            .iter()
            .any(|provider| provider.mounts_inside_games() && provider.claims(name, &[]))
    }

    /// The files in the container `name` holding `bytes`, with no game around it
    /// ([`ContainerContext::detached`]).
    ///
    /// # Errors
    ///
    /// No provider claims it, or the provider cannot read it.
    pub fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_in(&ContainerContext::detached(name), bytes)
    }

    /// The files in the container of `context` holding `bytes`. A container refused for want
    /// of a key is mounted again with the keys a resolver gives ([`crate::container_keys`]).
    ///
    /// # Errors
    ///
    /// As [`Self::mount`].
    pub fn mount_in(
        &self,
        context: &ContainerContext,
        bytes: Vec<u8>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        if !self.formats.resolvers.is_empty() {
            // A second mount needs the bytes again: they are shared, not copied.
            return self.mount_source_in(context, Arc::new(bytes));
        }
        let name = context.name();
        let head = &bytes[..bytes.len().min(HEAD_LEN)];
        let provider = self
            .provider_for(name, head)
            .ok_or_else(|| ContainerError::Unclaimed(name.to_owned()))?;
        let passphrase = self.game_passphrase();
        provider.mount_configured(name, bytes, passphrase.as_deref(), &self.archive_keys())
    }

    /// [`Self::mount`] for a container read from `src` by byte ranges: only
    /// its first bytes are read to pick the provider, and a provider that
    /// reads by ranges ([`ContainerProvider::mount_source`]) keeps `src`
    /// instead of the container's bytes.
    ///
    /// # Errors
    ///
    /// As [`Self::mount`], and the source cannot be read.
    pub fn mount_source(
        &self,
        name: &str,
        src: Arc<dyn ByteSource>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_source_in(&ContainerContext::detached(name), src)
    }

    /// [`Self::mount_source`] for the container of `context`, as [`Self::mount_in`] mounts it.
    ///
    /// # Errors
    ///
    /// As [`Self::mount_source`].
    pub fn mount_source_in(
        &self,
        context: &ContainerContext,
        src: Arc<dyn ByteSource>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let name = context.name();
        let head = read_head(&*src)?;
        let provider = self
            .provider_for(name, &head)
            .ok_or_else(|| ContainerError::Unclaimed(name.to_owned()))?;
        self.with_resolved_keys(context, |passphrase, config| {
            provider.mount_source_configured(name, Arc::clone(&src), passphrase, config)
        })
    }

    /// What `attempt` gives with the registry's keys. When it is refused for want of a key,
    /// each resolver is asked in order, and `attempt` runs once more with the keys of each one
    /// that answers, until one succeeds. Otherwise the first refusal stands.
    fn with_resolved_keys<T>(
        &self,
        context: &ContainerContext,
        mut attempt: impl FnMut(Option<&[u8]>, &ArchiveKeyConfig) -> Result<T, ContainerError>,
    ) -> Result<T, ContainerError> {
        let passphrase = self.game_passphrase();
        let config = self.archive_keys();
        let first = attempt(passphrase.as_deref(), &config);
        let refusal = match &first {
            Err(ContainerError::Refused(refusal)) if is_key_refusal(*refusal) => *refusal,
            _ => return first,
        };
        for resolver in &self.formats.resolvers {
            let Some(keys) = resolver.resolve(context, refusal) else {
                continue;
            };
            let passphrase = keys.passphrase.or_else(|| passphrase.clone());
            let mut config = config.clone();
            if let Some(overlay) = keys.archive_keys {
                config.merge(overlay);
            }
            if let Ok(mounted) = attempt(passphrase.as_deref(), &config) {
                return Ok(mounted);
            }
        }
        first
    }
}

impl ContainerRegistry {
    /// The table of the container of `context` read from `src`, when the provider that claims
    /// it is the built-in one of the editor's `.wolf` archives; `None` when another provider
    /// does (or none does). The table is plain data, which can move to another thread and be
    /// mounted there ([`WolfArchiveFiles::from_source`]) over a source opened again, as
    /// [`Self::mount_source_in`] would have mounted it, resolvers included.
    ///
    /// # Errors
    ///
    /// As [`Self::mount_source`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_wolf_table(
        &self,
        context: &ContainerContext,
        src: &dyn ByteSource,
    ) -> Option<Result<WolfArchive, ContainerError>> {
        let head = match read_head(src) {
            Ok(head) => head,
            Err(error) => return Some(Err(error)),
        };
        let provider = self.provider_for(context.name(), &head)?;
        let builtin = std::ptr::addr_eq(provider, Arc::as_ptr(&self.formats.wolf));
        builtin.then(|| {
            self.with_resolved_keys(context, |passphrase, config| {
                WolfArchive::open_source_with_config(src, passphrase, config)
                    .map_err(ContainerError::from)
            })
        })
    }
}

/// The first bytes of `src`, at most [`HEAD_LEN`], which a provider sees in `claims`.
fn read_head(src: &dyn ByteSource) -> Result<Vec<u8>, ContainerError> {
    let have = usize::try_from(src.len()).map_or(HEAD_LEN, |len| len.min(HEAD_LEN));
    let mut head = vec![0u8; have];
    src.read_at(0, &mut head)
        .map_err(|error| ContainerError::Unreadable(error.to_string()))?;
    Ok(head)
}

/// Every byte of `src`.
///
/// # Errors
///
/// `src` cannot be read, or does not fit in memory.
pub fn read_whole(src: &dyn ByteSource) -> std::io::Result<Vec<u8>> {
    let len = usize::try_from(src.len())
        .map_err(|_| std::io::Error::other("the container does not fit in memory"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| std::io::Error::other("the container does not fit in memory"))?;
    bytes.resize(len, 0);
    src.read_at(0, &mut bytes)?;
    Ok(bytes)
}

impl Default for ContainerRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl fmt::Debug for ContainerRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.ids()).finish()
    }
}

/// How many leading bytes of a container a provider sees in `claims`.
const HEAD_LEN: usize = 16;

/// The folder of `name` (`Data.wolf`, `Sub/SE.wolf`) in the `Data` tree:
/// none for a file called `Data.<ext>`, else its stem.
pub(crate) fn prefix_of_container(name: &str) -> Option<String> {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    (!stem.eq_ignore_ascii_case("Data")).then(|| stem.to_owned())
}

/// The editor's `.wolf` archives.
struct WolfArchiveProvider;

impl ContainerProvider for WolfArchiveProvider {
    fn id(&self) -> &'static str {
        "wolf"
    }

    fn claims(&self, name: &str, _head: &[u8]) -> bool {
        is_archive_name(name)
    }

    fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_keyed(name, bytes, None)
    }

    fn mount_keyed(
        &self,
        name: &str,
        bytes: Vec<u8>,
        key: Option<&[u8]>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_configured(name, bytes, key, &ArchiveKeyConfig::platform_default())
    }

    fn mount_configured(
        &self,
        name: &str,
        bytes: Vec<u8>,
        key: Option<&[u8]>,
        config: &ArchiveKeyConfig,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let archive = WolfArchive::open_with_config(&bytes, key, config)?;
        Ok(Arc::new(WolfArchiveFiles::new(
            archive,
            Arc::new(bytes),
            prefix_of_container(name),
        )))
    }

    /// The archive stays in `src`: its table is read now and each file's
    /// bytes when the game reads the file.
    fn mount_source(
        &self,
        name: &str,
        src: Arc<dyn ByteSource>,
        key: Option<&[u8]>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_source_configured(name, src, key, &ArchiveKeyConfig::platform_default())
    }

    fn mount_source_configured(
        &self,
        name: &str,
        src: Arc<dyn ByteSource>,
        key: Option<&[u8]>,
        config: &ArchiveKeyConfig,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let archive = WolfArchive::open_source_with_config(&*src, key, config)?;
        Ok(Arc::new(WolfArchiveFiles::from_source(
            archive,
            src,
            prefix_of_container(name),
        )))
    }
}

/// A ZIP of a game folder: its files, below the folder that holds the `Data`
/// tree ([`crate::sideload::find_data_root`]).
struct ZipProvider;

impl ContainerProvider for ZipProvider {
    fn id(&self) -> &'static str {
        "zip"
    }

    fn claims(&self, name: &str, head: &[u8]) -> bool {
        head.starts_with(b"PK\x03\x04")
            || name
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("zip"))
    }

    fn mount(&self, _name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let loaded = crate::sideload::load_zip(&bytes)
            .map_err(|error| ContainerError::Unreadable(error.to_string()))?;
        let files: MemoryFiles = loaded.files;
        Ok(Arc::new(files))
    }

    fn mounts_inside_games(&self) -> bool {
        false
    }
}

/// A 7z archive of a game folder, read in memory like a ZIP of one.
#[cfg(feature = "archive-7z")]
struct SevenZProvider;

#[cfg(feature = "archive-7z")]
impl ContainerProvider for SevenZProvider {
    fn id(&self) -> &'static str {
        "7z"
    }

    fn claims(&self, name: &str, head: &[u8]) -> bool {
        ArchiveKind::from_magic(head) == Some(ArchiveKind::SevenZ)
            || ArchiveKind::from_name(name) == Some(ArchiveKind::SevenZ)
    }

    fn mount(&self, _name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let loaded = crate::sideload::load_7z(bytes)
            .map_err(|error| ContainerError::Unreadable(error.to_string()))?;
        let files: MemoryFiles = loaded.files;
        Ok(Arc::new(files))
    }

    fn mounts_inside_games(&self) -> bool {
        false
    }
}

/// A RAR archive of a game folder, read in memory like a ZIP of one.
#[cfg(feature = "archive-rar")]
struct RarProvider;

#[cfg(feature = "archive-rar")]
impl ContainerProvider for RarProvider {
    fn id(&self) -> &'static str {
        "rar"
    }

    fn claims(&self, name: &str, head: &[u8]) -> bool {
        ArchiveKind::from_magic(head) == Some(ArchiveKind::Rar)
            || ArchiveKind::from_name(name) == Some(ArchiveKind::Rar)
    }

    fn mount(&self, _name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let loaded = crate::sideload::load_rar(bytes)
            .map_err(|error| ContainerError::Unreadable(error.to_string()))?;
        let files: MemoryFiles = loaded.files;
        Ok(Arc::new(files))
    }

    fn mounts_inside_games(&self) -> bool {
        false
    }
}

/// A `.wolf` archive read as a folder of the `Data` tree. `Data.wolf` mounts
/// at the root (no prefix); another archive such as `SE.wolf` mounts as the
/// folder of its name (`SE/…`).
#[derive(Clone)]
pub struct WolfArchiveFiles {
    archive: WolfArchive,
    source: Arc<dyn ByteSource>,
    mount_prefix: Option<String>,
    /// The archive's entry names in lower case, so that a path the archive does not hold is
    /// told without a scan of its table ([`WolfArchive`] finds an entry by a linear scan).
    names: Arc<HashSet<String>>,
    /// Whether an entry is a per-file protected (`.wolfx`) file that does not wrap a font.
    protected_entry: bool,
}

impl WolfArchiveFiles {
    /// `data` is the archive file `archive` was opened from, held in memory.
    pub fn new(archive: WolfArchive, data: Arc<Vec<u8>>, mount_prefix: Option<String>) -> Self {
        Self::from_source(archive, data, mount_prefix)
    }

    /// `source` is what `archive` was opened from ([`WolfArchive::open_source`]); a file is read
    /// from it when the game asks for it. A read that fails (a file cut short since it was
    /// opened) is a file that is not there.
    pub fn from_source(
        archive: WolfArchive,
        source: Arc<dyn ByteSource>,
        mount_prefix: Option<String>,
    ) -> Self {
        let mut names = HashSet::new();
        let mut protected_entry = false;
        for name in archive.names() {
            protected_entry |= is_wrapped_non_font(name);
            names.insert(name.to_lowercase());
        }
        Self {
            archive,
            source,
            mount_prefix: mount_prefix.map(|prefix| prefix.trim_matches('/').to_owned()),
            names: Arc::new(names),
            protected_entry,
        }
    }

    /// Whether the archive holds an entry called `name` (ignoring case).
    fn holds(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }
}

/// The archive and its size only: the bytes run to megabytes.
impl fmt::Debug for WolfArchiveFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WolfArchiveFiles")
            .field("archive", &self.archive)
            .field("bytes", &self.source.len())
            .field("mount_prefix", &self.mount_prefix)
            .finish()
    }
}

impl GameFiles for WolfArchiveFiles {
    /// The file table, the key material, and the archive's bytes when the source is memory.
    #[cfg(feature = "mem-stats")]
    fn held_bytes(&self) -> usize {
        self.archive.resident_bytes() + self.source.resident_bytes()
    }

    /// The file under the mount prefix, else the file at `path` itself.
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        archive_paths(self.mount_prefix.as_deref(), path)
            .iter()
            .filter(|name| self.holds(name))
            .find_map(|name| self.archive.read_source(&*self.source, name).ok())
    }

    /// One level below `dir`, the archive's entries seen under the mount.
    fn list(&self, dir: &str) -> Vec<String> {
        list_archive(self.archive.names(), self.mount_prefix.as_deref(), dir)
    }

    /// Settled when the archive was opened: its table is not listed again.
    fn has_protected_name(&self) -> Option<bool> {
        Some(self.protected_entry)
    }
}

/// Whether `a` and `b` are the same text ignoring case. ASCII is compared without allocating;
/// any other character is lower-cased, which can change a name's length in bytes.
fn eq_fold(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || (!(a.is_ascii() && b.is_ascii()) && a.to_lowercase() == b.to_lowercase())
}

/// `path` without `folder/` at its start, ignoring case.
fn strip_folder<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    if let Some(head) = path.get(..folder.len())
        && let Some(rest) = path
            .get(folder.len()..)
            .and_then(|tail| tail.strip_prefix('/'))
        && head.eq_ignore_ascii_case(folder)
    {
        return Some(rest);
    }
    if path.is_ascii() && folder.is_ascii() {
        return None;
    }
    path.match_indices('/').find_map(|(slash, _)| {
        let head = path.get(..slash)?;
        let rest = path.get(slash + 1..)?;
        eq_fold(head, folder).then_some(rest)
    })
}

/// The archive paths that may hold `path`, best first: with the mount prefix
/// stripped, then `path` as it is.
fn archive_paths(mount_prefix: Option<&str>, path: &str) -> Vec<String> {
    let path = data_path(path);
    let stripped = mount_prefix
        .filter(|prefix| !prefix.is_empty())
        .and_then(|prefix| strip_folder(&path, prefix));
    stripped
        .map(str::to_owned)
        .into_iter()
        .chain(Some(path.clone()))
        .collect()
}

/// [`GameFiles::list`] over archive entry `names`, mounted at `mount_prefix`.
///
/// Every entry is seen as `{prefix}/{name}` under a mount, so a `dir` that is neither the mount,
/// below it nor above it holds none of them and is answered without a scan; the root of a mount
/// holds its first folder alone, and is answered by the first entry.
fn list_archive<'a>(
    mut names: impl Iterator<Item = &'a str>,
    mount_prefix: Option<&str>,
    dir: &str,
) -> Vec<String> {
    let dir = data_path(dir);
    let dir = dir.trim_matches('/');
    let prefix = mount_prefix.filter(|prefix| !prefix.is_empty());
    if let Some(prefix) = prefix {
        if dir.is_empty() {
            let first = prefix.split('/').next().unwrap_or(prefix);
            return names.next().map(|_| first.to_owned()).into_iter().collect();
        }
        if !within_mount(prefix, dir) {
            return Vec::new();
        }
    }
    let mut entries: Vec<String> = names
        .filter_map(|name| {
            let below = match prefix {
                Some(prefix) => format!("{prefix}/{name}"),
                None => name.to_owned(),
            };
            let rest = if dir.is_empty() {
                &below
            } else {
                strip_folder(&below, dir)?
            };
            let first = rest.split('/').next()?;
            Some(if dir.is_empty() {
                first.to_owned()
            } else {
                format!("{dir}/{first}")
            })
        })
        .collect();
    entries.sort();
    entries.dedup();
    entries
}

/// Whether the folder `dir` can hold an entry seen under the mount `prefix`: it is the mount,
/// below it, or above it (a mount of `A/B` is held by `A`); ignoring case.
fn within_mount(prefix: &str, dir: &str) -> bool {
    strip_folder(dir, prefix).is_some()
        || eq_fold(dir, prefix)
        || strip_folder(prefix, dir).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stub_container;
    use pretty_assertions::assert_eq;

    #[test]
    fn archive_paths_try_the_mount_prefix_first() {
        let mounted = |path| archive_paths(Some("SE"), path);
        assert_eq!(mounted("SE/a.ogg"), ["a.ogg", "SE/a.ogg"]);
        assert_eq!(mounted(r"SE\Sub\a.ogg"), ["Sub/a.ogg", "SE/Sub/a.ogg"]);
        assert_eq!(mounted("se/a.ogg"), ["a.ogg", "se/a.ogg"], "ignoring case");
        assert_eq!(mounted("a.ogg"), ["a.ogg"]);
        assert_eq!(mounted("SEX/a.ogg"), ["SEX/a.ogg"], "whole folder names");
        assert_eq!(archive_paths(None, r"MapData\A.mps"), ["MapData/A.mps"]);
    }

    #[test]
    fn archive_listing_is_one_level_below_the_mount() {
        let names = ["b.ogg", "a.ogg", "Sub/c.ogg", "Sub/Deep/d.ogg"];
        let list = |prefix, dir| list_archive(names.iter().copied(), prefix, dir);
        assert_eq!(
            list(Some("SE"), "SE"),
            ["SE/Sub", "SE/a.ogg", "SE/b.ogg"],
            "the mount folder"
        );
        assert_eq!(list(Some("SE"), "SE/Sub"), ["SE/Sub/Deep", "SE/Sub/c.ogg"]);
        assert_eq!(list(Some("SE"), r"SE\Sub\Deep"), ["SE/Sub/Deep/d.ogg"]);
        assert_eq!(list(Some("SE"), ""), ["SE"], "the root holds the mount");
        assert!(list(Some("SE"), "BGM").is_empty());
        assert_eq!(list(None, ""), ["Sub", "a.ogg", "b.ogg"]);
        assert_eq!(list(None, "sub/"), ["sub/Deep", "sub/c.ogg"]);
    }

    #[test]
    fn folders_and_mounts_are_matched_ignoring_the_case_of_any_letter() {
        assert_eq!(strip_folder("se/a.ogg", "SE"), Some("a.ogg"));
        assert_eq!(strip_folder("SEX/a.ogg", "SE"), None);
        assert_eq!(strip_folder("SE", "SE"), None);
        // Other scripts: a different length in bytes is no obstacle.
        assert_eq!(
            strip_folder("\u{00E9}t\u{00E9}/a.ogg", "\u{00C9}T\u{00C9}"),
            Some("a.ogg")
        );
        assert_eq!(
            strip_folder("\u{0436}/\u{212A}/b.ogg", "\u{0416}/k"),
            Some("b.ogg")
        );
        assert_eq!(strip_folder("\u{0436}x/a.ogg", "\u{0416}"), None);
        assert!(within_mount("\u{00C9}t\u{00E9}", "\u{00E9}T\u{00C9}/Sub"));
        assert!(within_mount("\u{00C9}t\u{00E9}", "\u{00E9}t\u{00E9}"));
        assert!(!within_mount("\u{00C9}t\u{00E9}", "Other"));
    }

    #[test]
    fn a_mounted_listing_ignores_the_case_of_other_letters() {
        let names = ["\u{0416}.ogg", "Sub/c.ogg"];
        let list = |dir| list_archive(names.iter().copied(), Some("\u{00C9}t\u{00E9}"), dir);
        assert_eq!(
            list("\u{00E9}T\u{00C9}"),
            ["\u{00E9}T\u{00C9}/Sub", "\u{00E9}T\u{00C9}/\u{0416}.ogg"]
        );
        assert!(list("\u{00E9}tx").is_empty());
    }

    /// An iterator over names that counts how many it gave.
    struct Counted<'a> {
        names: std::slice::Iter<'a, &'a str>,
        pulled: &'a std::cell::Cell<usize>,
    }

    impl<'a> Iterator for Counted<'a> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            let name = self.names.next()?;
            self.pulled.set(self.pulled.get() + 1);
            Some(name)
        }
    }

    #[test]
    fn a_mounted_listing_is_answered_without_a_scan_where_it_can_be() {
        let names = ["b.ogg", "a.ogg", "Sub/c.ogg"];
        let pulled = std::cell::Cell::new(0);
        let list = |prefix, dir| {
            pulled.set(0);
            let counted = Counted {
                names: names.iter(),
                pulled: &pulled,
            };
            list_archive(counted, prefix, dir)
        };
        // The root of a mount holds the mount alone: the first entry settles it.
        assert_eq!(list(Some("SE"), ""), ["SE"]);
        assert_eq!(pulled.get(), 1);
        assert_eq!(
            list(Some("SE"), "/"),
            ["SE"],
            "a root spelled with a separator"
        );
        assert_eq!(pulled.get(), 1);
        // A folder that is not the mount, below it or above it holds nothing, and no entry is seen.
        for dir in ["BGM", "SEX", "S", "BGM/SE", "SEX/a.ogg"] {
            assert!(list(Some("SE"), dir).is_empty(), "{dir}");
            assert_eq!(pulled.get(), 0, "{dir}");
        }
        // The mount itself and what is below it are scanned, ignoring case.
        assert_eq!(list(Some("SE"), "se"), ["se/Sub", "se/a.ogg", "se/b.ogg"]);
        assert_eq!(pulled.get(), 3);
        assert_eq!(list(Some("SE"), "SE/sub"), ["SE/sub/c.ogg"]);
        // An archive with no entry has nothing at its root either.
        assert!(list_archive(std::iter::empty(), Some("SE"), "").is_empty());
        // Without a mount prefix every folder is scanned.
        assert_eq!(list(None, "Sub"), ["Sub/c.ogg"]);
        assert_eq!(pulled.get(), 3);
        // A mount deeper than one folder is held by each folder above it.
        assert_eq!(list(Some("A/B"), ""), ["A"]);
        assert_eq!(list(Some("A/B"), "a"), ["a/B"]);
        assert_eq!(
            list(Some("A/B"), "A/B"),
            ["A/B/Sub", "A/B/a.ogg", "A/B/b.ogg"]
        );
        assert!(list(Some("A/B"), "A/C").is_empty());
        assert!(list(Some("A/B"), "AB").is_empty());
    }

    /// The archive `Data.wolf`-style: entries as the editor writes them, framed with a
    /// placeholder password the registry is given.
    fn mounted_v3(name: &str, files: &[(&str, &[u8])]) -> Arc<dyn GameFiles> {
        use crate::archive_fixtures::{V3_PLACEHOLDER_PASSWORD, v3_archive};
        let registry =
            ContainerRegistry::builtin().with_game_passphrase(V3_PLACEHOLDER_PASSWORD.to_vec());
        let bytes = v3_archive(&V3_PLACEHOLDER_PASSWORD, files);
        registry.mount(name, bytes).unwrap()
    }

    #[test]
    fn an_archive_reads_what_it_holds_and_misses_what_it_does_not() {
        let files = mounted_v3(
            "SE.wolf",
            &[
                ("Step.ogg", b"step"),
                ("Sub/Deep.ogg", b"deep"),
                ("SE/Own.ogg", b"own"),
            ],
        );
        assert_eq!(files.read("SE/Step.ogg"), Some(b"step".to_vec()));
        assert_eq!(files.read(r"se\sub\DEEP.ogg"), Some(b"deep".to_vec()));
        // An entry the archive holds under a path that already starts with the mount.
        assert_eq!(files.read("SE/Own.ogg"), Some(b"own".to_vec()));
        assert_eq!(
            files.read("Step.ogg"),
            Some(b"step".to_vec()),
            "the path as it is"
        );
        assert_eq!(files.read("SE/Missing.ogg"), None);
        assert_eq!(files.read("Pic/a.png"), None);
        assert_eq!(files.list(""), ["SE"]);
        assert_eq!(files.list("Pic"), Vec::<String>::new());
        // The entry that already starts with the mount is below it twice.
        assert_eq!(files.list("SE"), ["SE/SE", "SE/Step.ogg", "SE/Sub"]);
    }

    #[test]
    fn an_archive_says_whether_a_name_in_it_is_protected_without_being_listed() {
        // Wrapped fonts do not refuse an archive, and an archive that is mounted holds nothing
        // else that is protected: it was refused when it was opened.
        let files = mounted_v3(
            "Data.wolf",
            &[("Fonts/a.ttf.wolfx", b"x"), ("Pic/a.png", b"png")],
        );
        assert_eq!(files.has_protected_name(), Some(false));
        use crate::archive_fixtures::{V3_PLACEHOLDER_PASSWORD, v3_archive};
        let registry =
            ContainerRegistry::builtin().with_game_passphrase(V3_PLACEHOLDER_PASSWORD.to_vec());
        let protected = v3_archive(&V3_PLACEHOLDER_PASSWORD, &[("Pic/a.png.wolfx", b"x")]);
        assert_eq!(
            registry.mount("Data.wolf", protected).err(),
            Some(ContainerError::Refused(Refusal::Protected))
        );
    }

    #[test]
    fn a_pro_crypt_version_is_refused_as_protected_from_its_header() {
        // A crypt version of `0x3E8` and up is the Pro edition's; one the reader does not know
        // below it is only unsupported.
        let header = |crypt_version: u32| {
            let mut header = vec![0u8; 64];
            header[..4].copy_from_slice(b"DX\x08\x00");
            header[44..48].copy_from_slice(&(crypt_version << 16).to_le_bytes());
            header
        };
        let registry = ContainerRegistry::builtin();
        let refused = registry.mount("Data.wolf", header(0x3F2)).err();
        assert_eq!(refused, Some(ContainerError::Refused(Refusal::Protected)));
        assert_eq!(
            refused.map(|error| error.to_string()).as_deref(),
            Some(wolf_parsers::protection::PROTECTED_MESSAGE)
        );
        assert_eq!(
            registry.mount("Data.wolf", header(0x200)).err(),
            Some(ContainerError::Refused(Refusal::UnsupportedVersion))
        );
    }

    #[test]
    fn the_builtin_registry_holds_the_game_archives_and_the_editors_archives() {
        let registry = ContainerRegistry::builtin();
        assert_eq!(registry.ids(), ["zip", "7z", "rar", "wolf"]);
        for name in ["Data.wolf", "SE.WOLF", "Sub/Voice.wolf"] {
            assert!(registry.is_container_name(name), "{name}");
        }
        // A ZIP, 7z or RAR stands for a whole game, not for a folder inside one.
        for name in [
            "Backup.zip",
            "Backup.7z",
            "Backup.RAR",
            "Game.exe",
            "wolf",
            ".wolf",
        ] {
            assert!(!registry.is_container_name(name), "{name}");
        }
        assert_eq!(
            registry.provider_for("x.ZIP", &[]).map(|p| p.id()),
            Some("zip")
        );
        assert_eq!(
            registry
                .provider_for("noname", b"PK\x03\x04rest")
                .map(|p| p.id()),
            Some("zip")
        );
        assert!(registry.provider_for("noname", b"junk").is_none());
        for (name, head, id) in [
            ("x.7Z", &b""[..], "7z"),
            ("x.rar", &b""[..], "rar"),
            (
                "noname",
                &[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c, 0, 4][..],
                "7z",
            ),
            ("noname", &b"Rar!\x1a\x07\x00"[..], "rar"),
            ("noname", &b"Rar!\x1a\x07\x01\x00"[..], "rar"),
        ] {
            assert_eq!(
                registry.provider_for(name, head).map(|p| p.id()),
                Some(id),
                "{name} {head:?}"
            );
        }
    }

    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn a_7z_or_rar_mounts_as_the_game_it_holds() {
        use crate::archive_fixtures::{rar, sevenz};
        let files = [
            ("Game/Data/BasicData/Game.dat", b"packed".to_vec()),
            ("Game/Data/MapData/Map001.mps", vec![5; 3000]),
        ];
        let registry = ContainerRegistry::builtin();
        let archives = [
            ("Game.7z", sevenz(&files, true)),
            ("Game.rar", rar(&files, rars::ArchiveVersion::Rar50, true)),
            ("Game.RAR", rar(&files, rars::ArchiveVersion::Rar29, false)),
        ];
        for (name, bytes) in archives {
            let whole = registry.mount(name, bytes.clone()).unwrap();
            let ranged = registry.mount_source(name, Arc::new(bytes)).unwrap();
            for mounted in [whole, ranged] {
                assert_eq!(
                    mounted.read("BasicData/Game.dat"),
                    Some(b"packed".to_vec()),
                    "{name}"
                );
                assert_eq!(
                    mounted.read("MapData/Map001.mps"),
                    Some(vec![5; 3000]),
                    "{name}"
                );
            }
        }
        for name in ["Broken.7z", "Broken.rar"] {
            let error = registry.mount(name, b"junk".to_vec()).err().unwrap();
            assert!(
                matches!(error, ContainerError::Unreadable(_)),
                "{name}: {error}"
            );
        }
    }

    #[test]
    fn a_container_mounts_as_data_or_as_the_folder_of_its_name() {
        let registry = stub_container::registry();
        let bytes = stub_container::container(&[("Step.ogg", b"OggS"), ("Sub/Deep.ogg", b"deep")]);
        let data = registry.mount("Sub/Data.STUB", bytes.clone()).unwrap();
        assert_eq!(data.read("Step.ogg"), Some(b"OggS".to_vec()));
        let se = registry.mount("SE.stub", bytes).unwrap();
        assert_eq!(se.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
        assert_eq!(se.list("SE"), ["SE/Step.ogg", "SE/Sub"]);
    }

    #[test]
    fn a_container_that_cannot_be_read_or_claimed_says_so() {
        let registry = ContainerRegistry::builtin();
        assert!(matches!(
            registry.mount("Broken.wolf", b"not an archive".to_vec()),
            Err(ContainerError::Unreadable(_))
        ));
        assert!(matches!(
            stub_container::registry().mount("Broken.stub", b"not a container".to_vec()),
            Err(ContainerError::Unreadable(_))
        ));
        assert_eq!(
            registry.mount("Pack.xyz", vec![1, 2, 3]).unwrap_err(),
            ContainerError::Unclaimed("Pack.xyz".to_owned())
        );
    }

    /// The registry starts from the platform's archive keys, adds what the player gives and can
    /// be set back; none of it needs a key file, the values here are placeholders.
    #[test]
    fn archive_keys_start_at_the_platform_default_and_take_additions() {
        let overlay =
            ArchiveKeyConfig::from_str("v3_v6_candidates = [\"AA 11 00 01 02\"]").unwrap();
        let registry = ContainerRegistry::builtin();
        assert!(!registry.has_custom_archive_keys());
        // The builder style keeps the keys as they are.
        let locked = ContainerRegistry::builtin().with_game_passphrase(vec![1, 2, 3]);
        assert!(!locked.has_custom_archive_keys());

        registry.merge_archive_keys(ArchiveKeyConfig::empty());
        assert!(!registry.has_custom_archive_keys(), "nothing was added");
        registry.merge_archive_keys(overlay.clone());
        assert!(registry.has_custom_archive_keys());
        registry.merge_archive_keys(overlay);
        assert!(registry.has_custom_archive_keys());

        registry.set_archive_keys(ArchiveKeyConfig::platform_default());
        assert!(!registry.has_custom_archive_keys());
        registry.set_archive_keys(ArchiveKeyConfig::empty());
        assert_eq!(
            registry.has_custom_archive_keys(),
            ArchiveKeyConfig::empty() != ArchiveKeyConfig::platform_default()
        );
    }

    /// The registry stores the game passphrase and hands it to the provider of every container it
    /// mounts: a locked container is refused without it or with a wrong one, a container that
    /// has no lock never looks at it.
    #[test]
    fn a_locked_container_needs_the_passphrase_the_player_gives() {
        let bytes = stub_container::locked_container(&[("Step.ogg", b"OggS")], b"synthetic");

        let registry = stub_container::registry();
        assert_eq!(
            registry.mount("Data.stub", bytes.clone()).unwrap_err(),
            ContainerError::Refused(Refusal::NeedsKey)
        );
        assert!(!registry.has_game_passphrase());

        let wrong = stub_container::registry().with_game_passphrase(b"other".to_vec());
        assert_eq!(
            wrong.mount("Data.stub", bytes.clone()).unwrap_err(),
            ContainerError::Refused(Refusal::WrongKey)
        );

        registry.set_game_passphrase(Some(b"synthetic".to_vec()));
        assert!(registry.has_game_passphrase());
        let files = registry.mount("Data.stub", bytes.clone()).unwrap();
        assert_eq!(files.read("Step.ogg"), Some(b"OggS".to_vec()));
        let ranged = registry
            .mount_source("Data.stub", Arc::new(bytes.clone()))
            .unwrap();
        assert_eq!(ranged.read("Step.ogg"), Some(b"OggS".to_vec()));

        // The passphrase is only for containers that are locked.
        let plain = stub_container::container(&[("Step.ogg", b"OggS")]);
        assert!(registry.mount("Data.stub", plain).is_ok());

        registry.set_game_passphrase(None);
        assert!(!registry.has_game_passphrase());
        assert_eq!(
            registry.mount("Data.stub", bytes).unwrap_err(),
            ContainerError::Refused(Refusal::NeedsKey)
        );
    }

    #[test]
    fn what_an_archive_reader_refuses_is_what_the_player_is_told() {
        assert_eq!(
            ContainerError::from(WolfArchiveError::Protected),
            ContainerError::Refused(Refusal::Protected)
        );
        assert_eq!(
            ContainerError::from(WolfArchiveError::UnsupportedCryptVersion(0x200)),
            ContainerError::Refused(Refusal::UnsupportedVersion)
        );
        assert_eq!(
            ContainerError::from(WolfArchiveError::NeedsKey),
            ContainerError::Refused(Refusal::NeedsKey)
        );
        assert_eq!(
            ContainerError::from(WolfArchiveError::WrongKey),
            ContainerError::Refused(Refusal::WrongKey)
        );
        assert!(matches!(
            ContainerError::from(WolfArchiveError::InvalidBackreference),
            ContainerError::Unreadable(_)
        ));
    }

    #[test]
    fn a_provider_without_ranges_is_handed_the_whole_source() {
        use crate::sideload::test_support::zip;
        // The ZIP provider keeps the default `mount_source`: it reads the source whole.
        let bytes = zip(&[(b"Game/Data/BasicData/Game.dat", b"zipped", true)]);
        let registry = ContainerRegistry::builtin();
        let files = registry
            .mount_source("Game.zip", Arc::new(bytes.clone()))
            .unwrap();
        let whole = registry.mount("Game.zip", bytes).unwrap();
        assert_eq!(files.list(""), whole.list(""));
        assert_eq!(files.read("BasicData/Game.dat"), Some(b"zipped".to_vec()));
        assert_eq!(
            files.read("BasicData/Game.dat"),
            whole.read("BasicData/Game.dat")
        );
    }

    /// A provider that does not read by ranges mounts what the default hands it.
    #[test]
    fn the_default_mount_source_passes_the_key_and_the_bytes_on() {
        struct Spy;
        impl ContainerProvider for Spy {
            fn id(&self) -> &'static str {
                "spy"
            }
            fn claims(&self, name: &str, _head: &[u8]) -> bool {
                name.ends_with(".spy")
            }
            fn mount(&self, _: &str, _: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
                unreachable!("the key is passed on")
            }
            fn mount_keyed(
                &self,
                name: &str,
                bytes: Vec<u8>,
                key: Option<&[u8]>,
            ) -> Result<Arc<dyn GameFiles>, ContainerError> {
                let mut files = MemoryFiles::new();
                files.insert(&format!("{name}.bytes"), bytes);
                files.insert("key", key.unwrap_or(b"none").to_vec());
                Ok(Arc::new(files))
            }
        }
        let registry = ContainerRegistry::builtin()
            .with(Box::new(Spy))
            .with_game_passphrase(b"k".to_vec());
        let files = registry
            .mount_source("a.spy", Arc::new(b"payload".to_vec()))
            .unwrap();
        assert_eq!(files.read("a.spy.bytes"), Some(b"payload".to_vec()));
        assert_eq!(files.read("key"), Some(b"k".to_vec()));
    }

    /// A format of a third party: `.pak` files holding one file, `pak.txt`.
    struct PakProvider;

    impl ContainerProvider for PakProvider {
        fn id(&self) -> &'static str {
            "pak"
        }

        fn claims(&self, name: &str, _head: &[u8]) -> bool {
            name.ends_with(".pak")
        }

        fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
            let mut files = MemoryFiles::new();
            let folder = prefix_of_container(name).map_or_else(String::new, |p| format!("{p}/"));
            files.insert(&format!("{folder}pak.txt"), bytes);
            Ok(Arc::new(files))
        }
    }

    #[test]
    fn a_provider_added_to_the_registry_layers_below_the_loose_files() {
        let registry = stub_container::registry().with(Box::new(PakProvider));
        assert_eq!(registry.ids(), ["zip", "7z", "rar", "wolf", "stub", "pak"]);

        let mut memory = MemoryFiles::new();
        memory.insert("BasicData/Game.dat", b"loose".to_vec());
        memory.insert("Extra.pak", b"packed".to_vec());
        memory.insert(
            "SE.stub",
            stub_container::container(&[("Step.ogg", b"OggS")]),
        );
        let files = crate::files::open_memory_files_with(memory.clone(), &registry);
        assert_eq!(files.read("Extra/pak.txt"), Some(b"packed".to_vec()));
        assert_eq!(files.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
        assert_eq!(files.read("BasicData/Game.dat"), Some(b"loose".to_vec()));

        // The built-in registry knows nothing of `.pak`: the file stays a file.
        let files = crate::files::open_memory_files(memory);
        assert_eq!(files.read("Extra/pak.txt"), None);
        assert_eq!(files.read("Extra.pak"), Some(b"packed".to_vec()));
        assert_eq!(files.read("SE/Step.ogg"), None);
    }

    #[test]
    fn layering_keeps_the_loose_files_first_and_skips_what_cannot_be_read() {
        let mut memory = MemoryFiles::new();
        memory.insert("SE/Step.ogg", b"loose".to_vec());
        memory.insert(
            "SE.stub",
            stub_container::container(&[("Step.ogg", b"packed"), ("Jump.ogg", b"jump")]),
        );
        memory.insert("Broken.stub", b"not a container".to_vec());
        memory.insert("Broken.wolf", b"not an archive".to_vec());
        let files = crate::files::open_memory_files_with(memory, &stub_container::registry());
        assert_eq!(files.read("SE/Step.ogg"), Some(b"loose".to_vec()));
        assert_eq!(files.read("SE/Jump.ogg"), Some(b"jump".to_vec()));
        assert_eq!(files.read("Broken/anything.ogg"), None);
    }
}
