//! Where the game's files live on the device: the `Data` folder
//! sideloaded onto the storage or packed into the APK.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use wolf_host::DirFiles;
use wolf_host::GameFiles;
use wolf_host::pack_config::{PACK_CONFIG_FILE, PackConfig, SettingsPolicy, TargetPlatform};
use wolf_parsers::ByteSource;

/// Folders probed for a sideloaded game's `Data` folder, after the app's own
/// external files folder. Both need the user to have granted storage access.
pub const SIDELOAD_DIRS: [&str; 2] = ["/sdcard/EasyWolf/Data", "/storage/emulated/0/EasyWolf/Data"];

/// The name of the file a player can leave the game passphrase of a locked game in:
/// the game passphrase in hexadecimal, as one line of text.
pub const GAME_PASSPHRASE_NAME: &str = "game-passphrase.txt";

/// The file the creator's game passphrase is read from: [`GAME_PASSPHRASE_NAME`] in the app's external files
/// folder (reachable from a computer or a file manager), else in its internal one. `None` when the
/// system gives neither.
pub fn game_passphrase_file(
    external_files: Option<&Path>,
    internal_files: Option<&Path>,
) -> Option<PathBuf> {
    external_files
        .or(internal_files)
        .map(|dir| dir.join(GAME_PASSPHRASE_NAME))
}

/// The game passphrase a player left in `file`; a file that is no hexadecimal game passphrase is logged and skipped.
pub fn read_game_passphrase(file: &Path) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(file).ok()?;
    match wolf_host::parse_game_passphrase(&text) {
        Ok(key) => Some(key),
        Err(why) => {
            log::warn!("ignoring {}: {why}", file.display());
            None
        }
    }
}

/// The name of the optional file a player can leave extra archive parameters in (the `keys.toml` format
/// of `wolf_parsers::ArchiveKeyConfig`). Nothing ships with the app; without the file nothing changes.
pub const KEYS_FILE_NAME: &str = "keys.toml";

/// The file the extra archive parameters are read from: [`KEYS_FILE_NAME`] beside the game passphrase file,
/// in the app's external files folder, else in its internal one. `None` when the system gives neither.
pub fn keys_file(external_files: Option<&Path>, internal_files: Option<&Path>) -> Option<PathBuf> {
    external_files
        .or(internal_files)
        .map(|dir| dir.join(KEYS_FILE_NAME))
}

/// The archive parameters a player left in `file`. A file that is absent is no news; one that cannot be read
/// or does not parse is logged (never what it holds) and skipped, so that start-up goes on.
pub fn read_archive_keys(file: &Path) -> Option<wolf_parsers::ArchiveKeyConfig> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return None,
        Err(why) => {
            log::warn!("cannot read {}: {}", file.display(), why.kind());
            return None;
        }
    };
    match wolf_parsers::ArchiveKeyConfig::from_str(&text) {
        Ok(config) => Some(config),
        Err(why) => {
            log::warn!("ignoring {}: {why}", file.display());
            None
        }
    }
}

/// The folder the app keeps its library under (`Games`, `Soundfonts`): the app's external files
/// folder, or its internal files folder when the system gives no external one. Neither needs a
/// permission and neither has to exist yet. The one place the choice is made.
pub fn library_root<'a>(
    external_files: Option<&'a Path>,
    internal_files: Option<&'a Path>,
) -> Option<&'a Path> {
    external_files.or(internal_files)
}

/// The folders whose games make up the library: `Games` inside [`library_root`]. The first is
/// where an added game is copied to.
pub fn library_dirs(external_files: Option<&Path>, internal_files: Option<&Path>) -> Vec<PathBuf> {
    library_root(external_files, internal_files)
        .map(|dir| dir.join("Games"))
        .into_iter()
        .collect()
}

pub use wolf_host::library::{
    NOMEDIA_NAME, NoMedia, ensure_nomedia_file, font_files_in, hide_from_media_scanner,
};

/// The app's library folders for the external and the internal files folder the system gave
/// ([`library_root`] chooses between them).
pub fn app_folders(
    external_files: Option<&Path>,
    internal_files: Option<&Path>,
) -> wolf_host::library::AppFolders {
    wolf_host::library::AppFolders::new(
        library_root(external_files, internal_files).map(Path::to_path_buf),
    )
}

/// The file the player's settings are kept in, in the app's internal files folder.
pub const SETTINGS_NAME: &str = "settings.ini";

/// The settings file: [`SETTINGS_NAME`] in the app's internal files folder. `None` when the system
/// gives none, and the settings are not kept.
pub fn settings_file(internal_files: Option<&Path>) -> Option<PathBuf> {
    internal_files.map(|dir| dir.join(SETTINGS_NAME))
}

/// The folder the SoundFont the player chose is copied into: `Soundfonts` beside `Games`, in
/// [`library_root`].
pub fn soundfonts_dir(
    external_files: Option<&Path>,
    internal_files: Option<&Path>,
) -> Option<PathBuf> {
    library_root(external_files, internal_files).map(|dir| dir.join("Soundfonts"))
}

/// The folder the patches of the library's games are kept in: `Patches` beside `Games`, in
/// [`library_root`]. A patch lives at `Patches/<game slug>/<patch id>/`.
pub fn patches_dir(
    external_files: Option<&Path>,
    internal_files: Option<&Path>,
) -> Option<PathBuf> {
    library_root(external_files, internal_files).map(|dir| dir.join("Patches"))
}

/// The folder the games' saves are kept in, in the app's internal files folder: a game's are at
/// `Saves/<game slug>/`, where the game finds its `Save` folder. The one place this name is
/// chosen.
pub fn saves_dir(internal_files: &Path) -> PathBuf {
    internal_files.join("Saves")
}

/// The folder the per-game settings are kept in, in the app's internal files folder: a game's
/// overrides of the system settings are at `GameSettings/<game slug>.ini`. They are kept here, not
/// in the game's own folder, as a game may be a `.zip` or lie where the app cannot write; like the
/// saves they stay when the game is removed.
pub fn game_settings_dir(internal_files: &Path) -> PathBuf {
    internal_files.join("GameSettings")
}

/// The folder the games' own title, version and icon the player changed are kept in, in the app's
/// internal files folder: `GameMetadata/<game slug>.ini` and `.icon`. Kept here for the reason the
/// per-game settings are: a game may be a `.zip` or lie where the app cannot write.
pub fn metadata_dir(internal_files: &Path) -> PathBuf {
    internal_files.join("GameMetadata")
}

/// The folder what was found of the controls each game reads is kept in, in the app's internal
/// files folder: `GameControls/<game slug>.controls`. A cache: deleting it only has the games
/// scanned again.
pub fn controls_dir(internal_files: &Path) -> PathBuf {
    internal_files.join("GameControls")
}

/// The folder the backup of a game's saves is kept in before an import changes them: `SavesBackup`,
/// beside [`saves_dir`], at `SavesBackup/<game slug>/`.
pub fn saves_backup_dir(internal_files: &Path) -> PathBuf {
    internal_files.join("SavesBackup")
}

/// The policy of the game packed into the APK: its pack manifest (`assets/easywolf.toml`, beside
/// `Data`), resolved for Android. With no manifest the game is unpackaged and nothing changes.
pub fn bundled_policy(files: &dyn GameFiles) -> SettingsPolicy {
    policy_from_manifest(files.read(PACK_CONFIG_FILE).as_deref())
}

/// The Android policy of the manifest `bytes` (`None`: there is none). Bytes that are not UTF-8
/// are read as far as they make sense; what the parser cannot read is ignored.
pub fn policy_from_manifest(bytes: Option<&[u8]>) -> SettingsPolicy {
    bytes.map_or_else(
        || SettingsPolicy::unpackaged(TargetPlatform::Android),
        |bytes| PackConfig::parse(&String::from_utf8_lossy(bytes)).resolve(TargetPlatform::Android),
    )
}

/// What the app starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot {
    /// The game packed into the APK.
    Bundled,
    /// The single game sideloaded as a `Data` folder ([`find_sideloaded_data`]).
    Legacy(PathBuf),
    /// The library of games, to pick one from.
    Launcher,
}

/// The boot decision: a game bundled in the APK is the app's one game; else
/// the legacy `Data` folder is when the library holds no game; else (several
/// games, one, or none) the launcher lists the library.
pub fn decide_boot(bundled: bool, legacy: Option<PathBuf>, library_games: usize) -> Boot {
    match legacy {
        _ if bundled => Boot::Bundled,
        Some(dir) if library_games == 0 => Boot::Legacy(dir),
        _ => Boot::Launcher,
    }
}

/// True if `dir` looks like a WOLF `Data` folder: it holds `BasicData` or
/// `MapData`, or the folder packed in a `Data.wolf` archive (or split in
/// `BasicData.wolf` and `MapData.wolf`).
pub fn is_data_dir(dir: &Path) -> bool {
    dir.join("BasicData").is_dir()
        || dir.join("MapData").is_dir()
        || dir.join("Data.wolf").is_file()
        || dir.join("data.wolf").is_file()
        || dir.join("BasicData.wolf").is_file()
        || dir.join("basicdata.wolf").is_file()
}

/// The first sideloaded `Data` folder: `Data` inside the app's external files
/// folder (`/sdcard/Android/data/<package>/files`), else [`SIDELOAD_DIRS`].
pub fn find_sideloaded_data(external_files: Option<&Path>) -> Option<PathBuf> {
    external_files
        .map(|dir| dir.join("Data"))
        .into_iter()
        .chain(SIDELOAD_DIRS.iter().map(PathBuf::from))
        .find(|dir| is_data_dir(dir))
}

/// The assets of an APK as the NDK's asset manager serves them: a name is a UTF-8 C string,
/// whatever the characters in it, and a folder lists the files directly inside it. A trait so
/// that [`AssetFiles`] runs, off a device, over a fake.
///
/// A source is `Send + Sync`: the files are shared between threads that read and decode at once.
pub trait AssetSource: Send + Sync {
    /// The bytes of the asset `name`; `None` when there is none.
    fn read_asset(&self, name: &CStr) -> Option<Vec<u8>>;

    /// The asset `name` as a source read by byte range, without holding its bytes (an archive
    /// too big to buffer); `None` when there is no such asset.
    fn open_source(&self, name: &CStr) -> Option<Arc<dyn ByteSource>>;

    /// The names of the files directly inside the asset folder `dir` (no sub-folders, in no
    /// particular order); empty when there is none.
    fn list_assets(&self, dir: &CStr) -> Vec<CString>;
}

/// An open asset (or any seekable reader) as a [`ByteSource`]: each read seeks to its offset and
/// reads into the caller's buffer, so the asset is never mapped or buffered whole and
/// [`ByteSource::resident_bytes`] is 0.
///
/// The reader keeps one position, so reads go one at a time behind a lock. On Android this is the
/// fallback for an asset the APK compresses: the NDK's `Asset` (`AAsset_seek64` and `AAsset_read`)
/// inflates it up to the offset, so archives belong in the APK stored. A stored asset is read by
/// position from the APK's own file instead, with no lock ([`wolf_host::FileSource::from_range`]).
pub struct AssetByteSource<R> {
    reader: Mutex<R>,
    /// The length when the asset was opened.
    len: u64,
}

impl<R> AssetByteSource<R> {
    /// The source of `reader`, `len` bytes long.
    pub fn new(reader: R, len: u64) -> Self {
        Self {
            reader: Mutex::new(reader),
            len,
        }
    }
}

impl<R> std::fmt::Debug for AssetByteSource<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetByteSource")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl<R: Read + Seek + Send> ByteSource for AssetByteSource<R> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        // A range past the end fails before the reader is touched, as for every source.
        let end = u64::try_from(buf.len())
            .ok()
            .and_then(|count| offset.checked_add(count));
        if end.is_none_or(|end| end > self.len) {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let mut reader = self
            .reader
            .lock()
            .map_err(|_| std::io::Error::other("the asset lock was poisoned"))?;
        reader.seek(SeekFrom::Start(offset))?;
        // `read_exact` repeats a read that was cut short or interrupted.
        reader.read_exact(buf)
    }
}

#[cfg(target_os = "android")]
impl AssetSource for ndk::asset::AssetManager {
    fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        self.open(name)?.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    /// A stored asset as a window of the APK's file, read by position from any thread without a
    /// lock; a compressed one through the asset itself, one read at a time.
    fn open_source(&self, name: &CStr) -> Option<Arc<dyn ByteSource>> {
        let asset = self.open(name)?;
        let len = asset.length() as u64;
        if let Ok(opened) = asset.open_file_descriptor() {
            let window = wolf_host::FileSource::from_range(
                std::fs::File::from(opened.fd),
                opened.offset as u64,
                opened.size as u64,
            );
            if let Ok(window) = window {
                return Some(Arc::new(window));
            }
        }
        Some(Arc::new(AssetByteSource::new(LockedAsset(asset), len)))
    }

    fn list_assets(&self, dir: &CStr) -> Vec<CString> {
        self.open_dir(dir).into_iter().flatten().collect()
    }
}

/// An NDK `Asset` that may move to the thread that reads it. The NDK's asset handle is not safe
/// to use from two threads at once, and the `ndk` crate therefore leaves it `!Send`; it is safe
/// to use from any one thread at a time, which the lock of [`AssetByteSource`] guarantees.
#[cfg(target_os = "android")]
struct LockedAsset(ndk::asset::Asset);

// SAFETY: `AAsset` holds no thread-local state; the NDK only forbids concurrent use of one handle.
// The value lives inside the `Mutex` of an `AssetByteSource`, which serializes every use.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
unsafe impl Send for LockedAsset {}

#[cfg(target_os = "android")]
impl Read for LockedAsset {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(target_os = "android")]
impl Seek for LockedAsset {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

/// A `Data` folder packed into the APK, read through the NDK's asset manager.
#[cfg(target_os = "android")]
pub type ApkFiles = AssetFiles<ndk::asset::AssetManager>;

/// The paths of the APK's asset index ([`wolf_host::ASSET_INDEX_FILE`]), which answer a lookup or a
/// listing ignoring case as a folder on a case-insensitive disk does: the NDK matches names
/// exactly and lists no sub-folders.
struct AssetIndex {
    /// The indexed paths, with empty contents, for the case-insensitive listing.
    files: wolf_host::MemoryFiles,
    /// The first spelling in sorted order of each lower-cased path.
    first: HashMap<String, String>,
}

impl AssetIndex {
    /// The index a listing of one path per line describes; `None` when it names no path.
    fn parse(text: &str) -> Option<Self> {
        let mut paths: Vec<String> = text
            .lines()
            .map(|line| {
                wolf_host::files::data_path(line.trim())
                    .trim_matches('/')
                    .to_owned()
            })
            .filter(|path| !path.is_empty())
            .collect();
        paths.sort();
        paths.dedup();
        let mut files = wolf_host::MemoryFiles::new();
        let mut first = HashMap::new();
        for path in paths {
            files.insert(&path, Vec::new());
            first.entry(path.to_lowercase()).or_insert(path);
        }
        (!first.is_empty()).then_some(Self { files, first })
    }

    /// The indexed spelling of `path`, found ignoring case.
    fn canonical(&self, path: &str) -> Option<&str> {
        self.first.get(&path.to_lowercase()).map(String::as_str)
    }
}

/// Root files of an APK that package the game and are no part of its `Data` folder.
fn is_packaging_file(name: &str) -> bool {
    [wolf_host::ASSET_INDEX_FILE, "easywolf.toml", "splash.png"]
        .iter()
        .any(|meta| name.eq_ignore_ascii_case(meta))
}

/// A `Data` folder packed into the assets of an APK, read through an [`AssetSource`].
pub struct AssetFiles<S> {
    source: S,
    /// `"Data"` when the APK keeps the folder's name, else empty.
    prefix: &'static str,
    /// The APK's asset index, when it carries one.
    index: Option<AssetIndex>,
}

impl<S> std::fmt::Debug for AssetFiles<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetFiles")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl<S: AssetSource + 'static> AssetFiles<S> {
    /// The game in the APK's assets: `assets/Data/...`, or the folder's
    /// content at the assets root. `None` when the APK carries no game.
    pub fn open(source: S) -> Option<Self> {
        let index = source
            .read_asset(
                &CString::new(wolf_host::ASSET_INDEX_FILE).expect("the index name has no NUL"),
            )
            .and_then(|bytes| AssetIndex::parse(&String::from_utf8_lossy(&bytes)));
        let mut files = Self {
            source,
            prefix: "Data",
            index,
        };
        if files.has_game() {
            return Some(files);
        }
        files.prefix = "";
        files.has_game().then_some(files)
    }

    fn has_game(&self) -> bool {
        ["BasicData", "MapData"]
            .into_iter()
            .any(|dir| !self.list(dir).is_empty())
            || self
                .list("")
                .iter()
                .any(|name| name.eq_ignore_ascii_case("Data.wolf"))
    }

    /// The assets with each `.wolf` archive among them mounted below the
    /// loose files ([`wolf_host::mount_archives_with`]).
    pub fn mounted(self, registry: &wolf_host::ContainerRegistry) -> Arc<dyn GameFiles> {
        wolf_host::mount_archives_with(Arc::new(self), registry)
    }

    /// The files in the asset folder `asset_dir`, named as inside `dir`.
    fn list_asset_dir(&self, asset_dir: &str, dir: &str) -> Vec<String> {
        let Ok(name) = CString::new(asset_dir) else {
            return Vec::new();
        };
        self.source
            .list_assets(&name)
            .into_iter()
            .map(|file| {
                let file = file.to_string_lossy();
                if dir.is_empty() {
                    file.into_owned()
                } else {
                    format!("{dir}/{file}")
                }
            })
            .collect()
    }

    fn asset_path(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        match (self.prefix.is_empty(), path.is_empty()) {
            (true, _) => path.to_owned(),
            (false, true) => self.prefix.to_owned(),
            (false, false) => format!("{}/{path}", self.prefix),
        }
    }

    /// `open` applied to the asset `path` names: as spelled, else (files bundled beside `Data`,
    /// the SoundFont) at the assets root, else as the asset index spells it, else, in an APK
    /// without an index, as the file's folder lists it ignoring case.
    fn find_asset<T>(&self, path: &str, open: impl Fn(&CStr) -> Option<T>) -> Option<T> {
        let open = |asset_path: &str| open(&CString::new(asset_path).ok()?);
        let normal = wolf_host::files::data_path(path);
        let normal = normal.trim_matches('/');
        let exact = |path: &str| {
            open(&self.asset_path(path))
                .or_else(|| (!self.prefix.is_empty()).then(|| open(path)).flatten())
        };
        exact(normal).or_else(|| match &self.index {
            Some(index) => index
                .canonical(normal)
                .and_then(|path| open(&self.asset_path(path))),
            None => {
                let (dir, file) = normal.rsplit_once('/').unwrap_or(("", normal));
                let file = file.to_lowercase();
                let name = self
                    .list_asset_dir(&self.asset_path(dir), "")
                    .into_iter()
                    .filter(|name| name.to_lowercase() == file)
                    .min()?;
                open(&self.asset_path(&if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                }))
            }
        })
    }
}

impl<S: AssetSource + 'static> GameFiles for AssetFiles<S> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.find_asset(path, |name| self.source.read_asset(name))
    }

    /// The files directly inside `dir`, sorted, one per name ignoring case. The NDK lists no
    /// sub-folders, so the asset index (when the APK has one) supplies them. The game's root
    /// also lists the files at the assets root when the APK keeps the `Data` folder's name,
    /// but not the files that package the game.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = wolf_host::files::data_path(dir);
        let dir = dir.trim_matches('/');
        let mut entries = self.list_asset_dir(&self.asset_path(dir), dir);
        if dir.is_empty() && !self.prefix.is_empty() {
            entries.extend(self.list_asset_dir("", ""));
        }
        if let Some(index) = &self.index {
            entries.extend(index.files.list(dir));
        }
        if dir.is_empty() {
            entries.retain(|name| !is_packaging_file(name));
        }
        entries.sort();
        let mut seen = HashSet::new();
        entries.retain(|name| seen.insert(name.to_lowercase()));
        entries
    }

    /// The asset as a source read by range, found as [`Self::read`] finds it: a `.wolf` archive
    /// of the APK is then mounted without being buffered whole.
    fn open_source(&self, path: &str) -> Option<Arc<dyn ByteSource>> {
        self.find_asset(path, |name| self.source.open_source(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh empty directory under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_game_passphrase_is_read_from_the_file_when_it_holds_one() {
        let temp = TempDir::new();
        let bad = temp.0.join("bad.txt");
        let good = temp.0.join("good.txt");
        std::fs::write(&bad, "not hexadecimal").unwrap();
        std::fs::write(&good, "4A 6f\n").unwrap();
        assert_eq!(read_game_passphrase(&good), Some(vec![0x4A, 0x6F]));
        assert_eq!(read_game_passphrase(&bad), None);
        assert_eq!(read_game_passphrase(&temp.0.join("missing.txt")), None);
    }

    #[test]
    fn the_key_file_is_in_the_apps_external_files_folder_else_the_internal_one() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(
            game_passphrase_file(Some(external), Some(internal)),
            Some(PathBuf::from("/ext/files/game-passphrase.txt"))
        );
        assert_eq!(
            game_passphrase_file(None, Some(internal)),
            Some(PathBuf::from("/int/files/game-passphrase.txt"))
        );
        assert_eq!(game_passphrase_file(None, None), None);
    }

    #[test]
    fn the_keys_file_is_beside_the_passphrase_file() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(
            keys_file(Some(external), Some(internal)),
            Some(PathBuf::from("/ext/files/keys.toml"))
        );
        assert_eq!(
            keys_file(None, Some(internal)),
            Some(PathBuf::from("/int/files/keys.toml"))
        );
        assert_eq!(keys_file(None, None), None);
    }

    #[test]
    fn archive_keys_are_read_from_a_valid_file_and_skipped_otherwise() {
        let temp = TempDir::new();
        let good = temp.0.join("good.toml");
        let bad = temp.0.join("bad.toml");
        std::fs::write(
            &good,
            "v8_350_salts = [\"000102\"]\nv3_v6_candidates = [\"AA AA\"]\n",
        )
        .unwrap();
        std::fs::write(&bad, "v8_350_salts = [\"11 22\"]\n").unwrap();
        let config = read_archive_keys(&good).unwrap();
        assert_eq!(config.len(), 2);
        assert!(
            read_archive_keys(&bad).is_none(),
            "three bytes are needed, two were given"
        );
        assert!(read_archive_keys(&temp.0.join("missing.toml")).is_none());
    }

    #[test]
    fn files_and_folders_are_found_ignoring_case() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.0.join("Systemfile")).unwrap();
        std::fs::write(temp.0.join("Systemfile/Title.PNG"), b"png").unwrap();
        let files = DirFiles::new(&temp.0);
        assert_eq!(files.read("SystemFile/title.png"), Some(b"png".to_vec()));
        assert_eq!(files.list("SystemFile"), ["SystemFile/Title.PNG"]);
        assert_eq!(files.read("SystemFile/other.png"), None);
    }

    #[test]
    fn a_data_folder_has_basic_or_map_data() {
        let temp = TempDir::new();
        assert!(!is_data_dir(&temp.0));
        std::fs::create_dir(temp.0.join("MapData")).unwrap();
        assert!(is_data_dir(&temp.0));
        let other = TempDir::new();
        std::fs::create_dir(other.0.join("BasicData")).unwrap();
        assert!(is_data_dir(&other.0));
    }

    #[test]
    fn a_data_folder_may_hold_only_the_data_archive() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("SE.wolf"), b"x").unwrap();
        assert!(!is_data_dir(&temp.0), "another archive is not the game");
        std::fs::create_dir(temp.0.join("Data.wolf")).unwrap();
        assert!(!is_data_dir(&temp.0), "a folder is not an archive");
        std::fs::remove_dir(temp.0.join("Data.wolf")).unwrap();
        std::fs::write(temp.0.join("Data.wolf"), b"x").unwrap();
        assert!(is_data_dir(&temp.0));
        let lower = TempDir::new();
        std::fs::write(lower.0.join("data.wolf"), b"x").unwrap();
        assert!(is_data_dir(&lower.0));
    }

    #[test]
    fn a_data_folder_may_hold_the_split_basic_data_archive() {
        // A split game ships BasicData.wolf and MapData.wolf, no Data.wolf.
        let temp = TempDir::new();
        std::fs::write(temp.0.join("MapData.wolf"), b"x").unwrap();
        assert!(!is_data_dir(&temp.0), "the map archive alone is not enough");
        std::fs::write(temp.0.join("BasicData.wolf"), b"x").unwrap();
        assert!(is_data_dir(&temp.0));
        let lower = TempDir::new();
        std::fs::write(lower.0.join("basicdata.wolf"), b"x").unwrap();
        assert!(is_data_dir(&lower.0));
    }

    #[test]
    fn a_sideloaded_game_may_be_packed_in_data_wolf() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.0.join("Data")).unwrap();
        std::fs::write(temp.0.join("Data/Data.wolf"), b"x").unwrap();
        assert_eq!(
            find_sideloaded_data(Some(&temp.0)),
            Some(temp.0.join("Data"))
        );
    }

    #[test]
    fn the_apps_external_folder_is_searched_first() {
        let temp = TempDir::new();
        assert_eq!(find_sideloaded_data(Some(&temp.0)), None);
        std::fs::create_dir_all(temp.0.join("Data/BasicData")).unwrap();
        assert_eq!(
            find_sideloaded_data(Some(&temp.0)),
            Some(temp.0.join("Data"))
        );
    }

    #[test]
    fn font_files_are_read_in_path_order() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("b.TTF"), b"b").unwrap();
        std::fs::write(temp.0.join("a.otf"), b"a").unwrap();
        std::fs::write(temp.0.join("c.ttc"), b"c").unwrap();
        std::fs::write(temp.0.join("readme.txt"), b"x").unwrap();
        std::fs::create_dir(temp.0.join("d.ttf")).unwrap();
        assert_eq!(
            font_files_in(&temp.0),
            vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]
        );
        assert!(font_files_in(&temp.0.join("missing")).is_empty());
    }

    #[test]
    fn patches_are_kept_beside_the_games_in_the_library_root() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(
            patches_dir(Some(external), Some(internal)),
            Some(PathBuf::from("/ext/files/Patches"))
        );
        assert_eq!(
            patches_dir(None, Some(internal)),
            Some(PathBuf::from("/int/files/Patches"))
        );
        assert_eq!(patches_dir(None, None), None);
        // Beside `Games`, not inside it, where it would be scanned as a game.
        assert_eq!(
            library_dirs(Some(external), None)[0].parent(),
            patches_dir(Some(external), None)
                .as_deref()
                .and_then(Path::parent)
        );
    }

    #[test]
    fn saves_and_their_backup_are_side_by_side_in_the_internal_folder() {
        let internal = Path::new("/data/files");
        assert_eq!(saves_dir(internal), Path::new("/data/files/Saves"));
        assert_eq!(
            saves_backup_dir(internal),
            Path::new("/data/files/SavesBackup")
        );
    }

    #[test]
    fn the_library_root_is_the_external_files_folder_else_the_internal_one() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(library_root(Some(external), Some(internal)), Some(external));
        assert_eq!(library_root(None, Some(internal)), Some(internal));
        assert_eq!(library_root(None, None), None);
        // Both the games and the SoundFonts live under the one root.
        assert_eq!(
            soundfonts_dir(Some(external), Some(internal)),
            Some(PathBuf::from("/ext/files/Soundfonts"))
        );
    }

    #[test]
    fn the_library_is_the_external_games_folder_else_the_internal_one() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(
            library_dirs(Some(external), Some(internal)),
            vec![PathBuf::from("/ext/files/Games")]
        );
        assert_eq!(
            library_dirs(None, Some(internal)),
            vec![PathBuf::from("/int/files/Games")]
        );
        assert!(library_dirs(None, None).is_empty());
        // No folder outside the app's own: the games are added through the picker.
        assert!(
            library_dirs(Some(external), Some(internal))
                .iter()
                .all(|dir| !dir.starts_with("/sdcard") && !dir.starts_with("/storage"))
        );
    }

    #[test]
    fn the_nomedia_file_is_created_when_missing() {
        let temp = TempDir::new();
        assert_eq!(ensure_nomedia_file(&temp.0).unwrap(), NoMedia::Created);
        let marker = temp.0.join(".nomedia");
        assert!(marker.is_file());
        assert_eq!(std::fs::metadata(&marker).unwrap().len(), 0);
        // It sits in the root, so it covers `Games` and `Soundfonts` below it.
        assert_eq!(ensure_nomedia_file(&temp.0).unwrap(), NoMedia::Present);
    }

    #[test]
    fn the_nomedia_file_is_left_alone_when_present() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join(".nomedia"), b"kept").unwrap();
        assert_eq!(ensure_nomedia_file(&temp.0).unwrap(), NoMedia::Present);
        assert_eq!(std::fs::read(temp.0.join(".nomedia")).unwrap(), b"kept");
        hide_from_media_scanner(Some(&temp.0));
        assert_eq!(std::fs::read(temp.0.join(".nomedia")).unwrap(), b"kept");
    }

    #[test]
    fn a_missing_root_is_an_error_not_a_panic() {
        let temp = TempDir::new();
        let missing = temp.0.join("gone");
        assert!(ensure_nomedia_file(&missing).is_err());
        hide_from_media_scanner(Some(&missing));
        hide_from_media_scanner(None);
        assert!(!missing.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_root_does_not_panic() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new();
        std::fs::set_permissions(&temp.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = ensure_nomedia_file(&temp.0);
        hide_from_media_scanner(Some(&temp.0));
        // A superuser writes anyway; anyone else gets the error and no file.
        if temp.0.join(".nomedia").exists() {
            assert!(result.is_ok());
        } else {
            assert!(result.is_err());
        }
        std::fs::set_permissions(&temp.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_settings_are_kept_in_the_internal_folder_and_the_copies_beside_the_games() {
        let (external, internal) = (Path::new("/ext/files"), Path::new("/int/files"));
        assert_eq!(
            settings_file(Some(internal)),
            Some(PathBuf::from("/int/files/settings.ini"))
        );
        assert_eq!(settings_file(None), None);
        assert_eq!(
            soundfonts_dir(Some(external), Some(internal)),
            Some(PathBuf::from("/ext/files/Soundfonts"))
        );
        assert_eq!(
            soundfonts_dir(None, Some(internal)),
            Some(PathBuf::from("/int/files/Soundfonts"))
        );
        assert_eq!(soundfonts_dir(None, None), None);
        // The same root as the games.
        assert_eq!(
            library_dirs(Some(external), Some(internal))[0].parent(),
            soundfonts_dir(Some(external), Some(internal))
                .as_deref()
                .and_then(Path::parent)
        );
    }

    #[test]
    fn the_boot_decision_follows_the_games_present() {
        let legacy = || Some(PathBuf::from("/sdcard/EasyWolf/Data"));
        // A bundled game is the app, whatever else is on the device.
        assert_eq!(decide_boot(true, legacy(), 3), Boot::Bundled);
        assert_eq!(decide_boot(true, None, 0), Boot::Bundled);
        // The legacy folder boots directly only when the library is empty.
        assert_eq!(
            decide_boot(false, legacy(), 0),
            Boot::Legacy(PathBuf::from("/sdcard/EasyWolf/Data"))
        );
        assert_eq!(decide_boot(false, legacy(), 1), Boot::Launcher);
        // One, several or no games in the library: the launcher.
        assert_eq!(decide_boot(false, None, 0), Boot::Launcher);
        assert_eq!(decide_boot(false, None, 1), Boot::Launcher);
        assert_eq!(decide_boot(false, None, 7), Boot::Launcher);
    }

    #[test]
    fn dir_files_read_and_list_sorted() {
        let temp = TempDir::new();
        std::fs::create_dir(temp.0.join("MapData")).unwrap();
        std::fs::write(temp.0.join("MapData/B.mps"), b"b").unwrap();
        std::fs::write(temp.0.join("MapData/A.mps"), b"a").unwrap();
        std::fs::write(temp.0.join("Font.ttf"), b"f").unwrap();
        let files = DirFiles::new(&temp.0);
        assert_eq!(files.read("MapData/A.mps"), Some(b"a".to_vec()));
        assert_eq!(files.read("MapData/none.mps"), None);
        assert_eq!(
            files.list("MapData"),
            vec!["MapData/A.mps", "MapData/B.mps"]
        );
        assert_eq!(files.list(""), vec!["Font.ttf", "MapData"]);
        assert!(files.list("CharaChip").is_empty());
    }

    /// An asset store with the files at the paths it is given (full asset paths), which lists the
    /// files directly inside a folder as the NDK does. Names are compared as the UTF-8 bytes
    /// the C strings carry.
    struct FakeAssets(Vec<(&'static str, &'static [u8])>);

    impl AssetSource for FakeAssets {
        fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
            let name = name.to_bytes();
            self.0
                .iter()
                .find(|(path, _)| path.as_bytes() == name)
                .map(|(_, bytes)| bytes.to_vec())
        }

        fn open_source(&self, name: &CStr) -> Option<Arc<dyn ByteSource>> {
            let name = name.to_bytes();
            let (_, bytes) = self.0.iter().find(|(path, _)| path.as_bytes() == name)?;
            let bytes = bytes.to_vec();
            let len = bytes.len() as u64;
            Some(Arc::new(AssetByteSource::new(
                std::io::Cursor::new(bytes),
                len,
            )))
        }

        fn list_assets(&self, dir: &CStr) -> Vec<CString> {
            let dir = dir.to_str().unwrap();
            self.0
                .iter()
                .filter_map(|(path, _)| {
                    let rest = if dir.is_empty() {
                        path
                    } else {
                        path.strip_prefix(dir)?.strip_prefix('/')?
                    };
                    (!rest.contains('/')).then(|| CString::new(rest).unwrap())
                })
                .collect()
        }
    }

    #[test]
    fn assets_with_non_ascii_names_are_listed_and_opened() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("Data/BGM/\u{66f2}.ogg", b"ogg"),
            ("Data/BGM/a.ogg", b"a"),
            ("Data/Misc/\u{8aac}\u{660e} [1].dat", b"doc"),
        ]))
        .expect("a game");
        assert_eq!(files.list("BGM"), vec!["BGM/a.ogg", "BGM/\u{66f2}.ogg"]);
        assert_eq!(files.list("Misc"), vec!["Misc/\u{8aac}\u{660e} [1].dat"]);
        assert_eq!(files.read("BGM/\u{66f2}.ogg"), Some(b"ogg".to_vec()));
        assert_eq!(
            files.read("Misc/\u{8aac}\u{660e} [1].dat"),
            Some(b"doc".to_vec())
        );
        assert_eq!(files.read("BGM/\u{4ed6}.ogg"), None);
    }

    #[test]
    fn an_asset_index_finds_and_lists_paths_ignoring_case() {
        let name = "EXb_04\u{592a}\u{53e4}\u{306e}\u{68ee}_at\u{6c34}01.png";
        let index: &'static str =
            Box::leak(format!("MapChip/{name}\nMapData/Map001.mps\n\n").into_boxed_str());
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/MapData/Map001.mps", b"map"),
            (
                "Data/MapChip/EXb_04\u{592a}\u{53e4}\u{306e}\u{68ee}_at\u{6c34}01.png",
                b"png",
            ),
            ("easywolf-asset-index.txt", index.as_bytes()),
            ("easywolf.toml", b"preset = \"full\"\n"),
            ("splash.png", b"splash"),
        ]))
        .expect("a game");
        let asked = format!("Mapchip/{name}");
        assert_eq!(files.read(&asked), Some(b"png".to_vec()));
        let source = files.open_source(&asked).expect("a source");
        assert_eq!(source.len(), 3);
        assert_eq!(files.read("mapdata\\MAP001.mps"), Some(b"map".to_vec()));
        assert_eq!(files.read("MapChip/none.png"), None);
        assert_eq!(files.list(""), vec!["MapChip", "MapData"]);
        assert_eq!(files.list("mapchip"), vec![format!("mapchip/{name}")]);
        // The root files beside `Data` stay readable.
        assert!(files.read("easywolf.toml").is_some());
    }

    #[test]
    fn an_apk_without_an_asset_index_finds_a_file_ignoring_case_in_its_folder() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/MapData/Map001.mps", b"map"),
            ("Data/MapChip/Tile.PNG", b"png"),
            ("easywolf.toml", b"preset = \"full\"\n"),
        ]))
        .expect("a game");
        assert_eq!(files.read("MapChip/tile.png"), Some(b"png".to_vec()));
        assert!(files.open_source("MapChip/TILE.png").is_some());
        assert_eq!(files.read("MapChip/other.png"), None);
        assert_eq!(files.list("MapChip"), vec!["MapChip/Tile.PNG"]);
        // The NDK lists no sub-folders, and the manifest is no game file.
        assert!(files.list("").is_empty());
    }

    #[test]
    fn the_bundled_manifest_beside_data_sets_the_android_policy() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("easywolf.toml", b"preset = \"kiosk\"\n"),
        ]))
        .expect("a game");
        let policy = bundled_policy(&files);
        assert_eq!(policy.platform(), TargetPlatform::Android);
        assert_eq!(policy.preset(), wolf_host::pack_config::PackPreset::Kiosk);
        assert!(!policy.settings_menu_enabled());
        assert!(!policy.quick_bar_enabled());
    }

    #[test]
    fn a_game_at_the_assets_root_reads_its_manifest_there_too() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("MapData/Map001.mps", b"map"),
            (
                "easywolf.toml",
                b"preset = \"full\"\n[platform.android.ui]\nsettings_menu = false\n",
            ),
        ]))
        .expect("a game");
        let policy = bundled_policy(&files);
        assert!(!policy.settings_menu_enabled(), "the Android table applies");
        assert!(policy.dev_hud_enabled(), "the rest stays full");
    }

    #[test]
    fn an_apk_without_a_manifest_is_unpackaged() {
        let files = AssetFiles::open(FakeAssets(vec![("Data/BasicData/Game.dat", b"game")]))
            .expect("a game");
        assert_eq!(
            bundled_policy(&files),
            SettingsPolicy::unpackaged(TargetPlatform::Android)
        );
        // Bytes that are not UTF-8 are no crash: what can be read is.
        let policy = policy_from_manifest(Some(b"preset = \"minimal\"\n\xff\xfe = 1\n"));
        assert_eq!(policy.preset(), wolf_host::pack_config::PackPreset::Minimal);
    }

    #[test]
    fn a_game_at_the_assets_root_keeps_its_non_ascii_names_too() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("MapData/Map001.mps", b"map"),
            ("Pic/\u{7d75}.png", b"png"),
        ]))
        .expect("a game");
        assert_eq!(files.list("Pic"), vec!["Pic/\u{7d75}.png"]);
        assert_eq!(files.read("/Pic/\u{7d75}.png"), Some(b"png".to_vec()));
    }

    const ARCHIVE: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

    fn ranged(source: &dyn ByteSource, offset: u64, count: usize) -> std::io::Result<Vec<u8>> {
        let mut buf = vec![0; count];
        source.read_at(offset, &mut buf)?;
        Ok(buf)
    }

    #[test]
    fn an_asset_is_streamed_by_range_and_matches_a_direct_read() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("Data/SE.wolf", ARCHIVE),
        ]))
        .expect("a game");
        let source = files.open_source("SE.wolf").expect("a source");
        let direct = files.read("SE.wolf").expect("the bytes");
        assert_eq!(source.len(), direct.len() as u64);
        // The source keeps nothing of the asset in memory.
        assert_eq!(source.resident_bytes(), 0);
        // Out of order, overlapping, empty and whole ranges all equal the same range read whole.
        for (offset, count) in [(10, 5), (0, 4), (30, 6), (3, 0), (0, direct.len()), (7, 20)] {
            assert_eq!(
                ranged(&*source, offset as u64, count).unwrap(),
                direct[offset..offset + count],
                "{offset}+{count}"
            );
        }
        assert_eq!(files.open_source("Nothing.wolf").map(|_| ()), None);
    }

    #[test]
    fn a_range_past_the_end_of_the_asset_is_an_error_not_a_short_read() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("Data/SE.wolf", ARCHIVE),
        ]))
        .expect("a game");
        let source = files.open_source("SE.wolf").expect("a source");
        let end = ARCHIVE.len() as u64;
        for (offset, count) in [(end - 1, 2), (end, 1), (end + 10, 1), (u64::MAX, 2)] {
            let error = ranged(&*source, offset, count).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
        }
        // The last byte is still readable, and an empty read at the end is not past it.
        assert_eq!(ranged(&*source, end - 1, 1).unwrap(), b"z");
        assert_eq!(ranged(&*source, end, 0).unwrap(), b"");
    }

    #[test]
    fn a_source_is_found_at_the_assets_root_beside_a_data_folder_too() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("Font.wolf", ARCHIVE),
        ]))
        .expect("a game");
        let source = files.open_source("/Font.wolf").expect("a source");
        assert_eq!(ranged(&*source, 2, 3).unwrap(), b"234");
        // A game at the assets root has no other place to look.
        let bare = AssetFiles::open(FakeAssets(vec![
            ("MapData/Map001.mps", b"map"),
            ("SE.wolf", ARCHIVE),
        ]))
        .expect("a game");
        assert_eq!(
            bare.open_source("SE.wolf").unwrap().len(),
            ARCHIVE.len() as u64
        );
    }

    /// Assets that remember which names were read whole and which were opened as sources.
    struct Recording {
        inner: FakeAssets,
        read_whole: Mutex<Vec<String>>,
        opened: Mutex<Vec<String>>,
    }

    impl AssetSource for Arc<Recording> {
        fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
            self.read_whole
                .lock()
                .unwrap()
                .push(name.to_string_lossy().into_owned());
            self.inner.read_asset(name)
        }

        fn open_source(&self, name: &CStr) -> Option<Arc<dyn ByteSource>> {
            self.opened
                .lock()
                .unwrap()
                .push(name.to_string_lossy().into_owned());
            self.inner.open_source(name)
        }

        fn list_assets(&self, dir: &CStr) -> Vec<CString> {
            self.inner.list_assets(dir)
        }
    }

    #[test]
    fn a_wolf_archive_in_the_assets_is_mounted_from_a_source_not_read_whole() {
        let recording = Arc::new(Recording {
            inner: FakeAssets(vec![
                ("Data/BasicData/Game.dat", b"game"),
                ("Data/SE.wolf", ARCHIVE),
            ]),
            read_whole: Default::default(),
            opened: Default::default(),
        });
        let files = AssetFiles::open(recording.clone()).expect("a game");
        let registry = wolf_host::ContainerRegistry::builtin();
        // The bytes are no archive: what matters is how they were fetched.
        let _mounted = files.mounted(&registry);
        assert_eq!(*recording.opened.lock().unwrap(), ["Data/SE.wolf"]);
        assert!(
            !recording
                .read_whole
                .lock()
                .unwrap()
                .iter()
                .any(|name| name.ends_with(".wolf")),
            "the archive was buffered whole: {:?}",
            recording.read_whole.lock().unwrap()
        );
    }
}
