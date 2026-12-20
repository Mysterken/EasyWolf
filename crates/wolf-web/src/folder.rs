//! The game folder in the browser: save files (commands 220..222) and
//! command 122's text files. Written files are kept in memory and in the
//! browser's `localStorage` ([`LocalStorage`]), so saves outlive the page;
//! without storage (disabled, or full) they last until the page closes.
//! Each game keeps its own keys, named after its title ([`storage_prefix`]),
//! so two games served from one origin never read each other's saves.
//! Reads under `Data/` fall through to the fetched `Data` folder. Command
//! 122's speech is spoken by the browser ([`crate::speech`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use wolf_core::{SaveFiles, SpeechRequest, StringHost};
use wolf_host::GameFiles;

use crate::speech;

/// Prefix of the storage key of a written file when the game has no
/// title to name its keys by; the folder path follows, such as
/// `easywolf:save:Save/SaveData01.sav`.
pub const STORAGE_KEY_PREFIX: &str = "easywolf:save:";

/// The storage key prefix of the game titled `title`:
/// `easywolf:<slug>:save:` ([`title_slug`]), or [`STORAGE_KEY_PREFIX`]
/// when the slug is empty.
pub fn storage_prefix(title: &str) -> String {
    let slug = title_slug(title);
    if slug.is_empty() {
        STORAGE_KEY_PREFIX.to_owned()
    } else {
        format!("easywolf:{slug}:save:")
    }
}

/// `title` as one key segment: letters and digits (any script) in lower
/// case, every other run of characters one `-`, none at either end. It
/// holds no `:`, so it cannot run into the path.
pub fn title_slug(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    if slug.ends_with('-') {
        slug.pop();
    }
    slug
}

/// Where written files persist: string values by key, as `localStorage`
/// holds them.
pub trait SaveStore: fmt::Debug {
    /// Returns the value stored at `key`, if any.
    fn get(&self, key: &str) -> Option<String>;
    /// Stores `value` at `key`; false when the store refuses it (full).
    fn set(&self, key: &str, value: &str) -> bool;
    /// Every key in the store, in no particular order.
    fn keys(&self) -> Vec<String>;
}

/// The page's `localStorage`.
#[derive(Debug)]
pub struct LocalStorage {
    storage: web_sys::Storage,
    /// A refused write was warned of; later ones are not.
    warned: Cell<bool>,
}

impl LocalStorage {
    /// The window's `localStorage`, or `None` when the browser has it off
    /// (the getter throws or returns `null`).
    pub fn open() -> Option<Self> {
        let storage = web_sys::window()?.local_storage().ok().flatten()?;
        Some(Self {
            storage,
            warned: Cell::new(false),
        })
    }
}

impl SaveStore for LocalStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.storage.get_item(key).ok().flatten()
    }

    fn set(&self, key: &str, value: &str) -> bool {
        let stored = self.storage.set_item(key, value).is_ok();
        if !stored && !self.warned.replace(true) {
            web_sys::console::warn_1(
                &format!(
                    "EasyWolf: localStorage refused {key} (full, or private browsing); \
                     saves last until the page closes"
                )
                .into(),
            );
        }
        stored
    }

    fn keys(&self) -> Vec<String> {
        let count = self.storage.length().unwrap_or(0);
        (0..count)
            .filter_map(|index| self.storage.key(index).ok().flatten())
            .collect()
    }
}

/// The folder's files written so far, over the read-only `Data` folder.
#[derive(Debug, Default)]
pub struct WebFolder {
    data: Option<Arc<dyn GameFiles>>,
    /// Written files, and those read back from [`Self::store`].
    written: RefCell<HashMap<String, Vec<u8>>>,
    /// Keeps written files across page loads; `None`: memory only.
    store: Option<Box<dyn SaveStore>>,
    /// The game's storage key prefix ([`storage_prefix`]).
    prefix: String,
}

impl WebFolder {
    /// The folder of the game titled `title`, whose writes last until the
    /// page closes.
    pub fn new(data: Option<Arc<dyn GameFiles>>, title: &str) -> Self {
        Self {
            data,
            written: RefCell::default(),
            store: None,
            prefix: storage_prefix(title),
        }
    }

    /// Keeps written files in `store` too, and reads them back from it.
    #[must_use]
    pub fn with_store(self, store: Box<dyn SaveStore>) -> Self {
        Self {
            store: Some(store),
            ..self
        }
    }

    /// The spelling the file at folder path `path` is kept under, in memory or
    /// in the store, matched ignoring ASCII case; else `path` itself.
    fn kept_name(&self, path: String) -> String {
        let written = self.written.borrow();
        if written.contains_key(&path) {
            return path;
        }
        if let Some(name) = written.keys().find(|name| name.eq_ignore_ascii_case(&path)) {
            return name.clone();
        }
        let Some(store) = &self.store else {
            return path;
        };
        if store.get(&self.storage_key(&path)).is_some() {
            return path;
        }
        store
            .keys()
            .iter()
            .filter_map(|key| key.strip_prefix(&self.prefix))
            .find(|name| name.eq_ignore_ascii_case(&path))
            .map_or(path, str::to_owned)
    }

    fn read_path(&self, file: &str) -> Option<Vec<u8>> {
        let path = self.kept_name(folder_path(file)?);
        if let Some(bytes) = self.written.borrow().get(&path) {
            return Some(bytes.clone());
        }
        if let Some(bytes) = self.stored(&path) {
            self.written.borrow_mut().insert(path, bytes.clone());
            return Some(bytes);
        }
        let (top, rest) = path.split_once('/')?;
        if !top.eq_ignore_ascii_case("Data") {
            return None;
        }
        self.data.as_ref()?.read(rest)
    }

    /// The file at folder path `path` in the store; a value that is not
    /// hex counts as missing.
    fn stored(&self, path: &str) -> Option<Vec<u8>> {
        let hex = self.store.as_ref()?.get(&self.storage_key(path))?;
        decode_hex(&hex)
    }

    /// Writes to memory, then to the store. A store that refuses the file
    /// does not fail the write: it lasts until the page closes.
    fn write_path(&self, file: &str, bytes: &[u8]) -> bool {
        if wolf_host::is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = folder_path(file) else {
            return false;
        };
        let path = self.kept_name(path);
        if let Some(store) = &self.store {
            store.set(&self.storage_key(&path), &encode_hex(bytes));
        }
        self.written.borrow_mut().insert(path, bytes.to_vec());
        true
    }

    /// The storage key of folder path `path`.
    pub fn storage_key(&self, path: &str) -> String {
        format!("{}{path}", self.prefix)
    }
}

/// `bytes` as lowercase hex, two characters a byte.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The bytes of [`encode_hex`]'s `hex` (either case); `None` when it has
/// an odd length or a character that is not a hex digit.
pub fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let digit = |c: u8| char::from(c).to_digit(16);
    pairs
        .iter()
        .map(|&[high, low]| {
            let byte = digit(high)? << 4 | digit(low)?;
            u8::try_from(byte).ok()
        })
        .collect()
}

/// `file` as a key of the folder, `/`-separated; refused like the
/// desktop's save files when it is absolute, names a drive (`:`) or steps
/// up (`..`).
fn folder_path(file: &str) -> Option<String> {
    let file = file.replace('\\', "/");
    if file.contains(':') || file.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = file
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

impl SaveFiles for WebFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.read_path(file)
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        self.write_path(file, bytes)
    }
}

/// Speech goes to the browser's `speechSynthesis` ([`speech::speak`]).
impl StringHost for WebFolder {
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        self.read_path(file)
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        self.write_path(file, bytes)
    }

    /// The entry names of the folder, sorted: the written files, those
    /// persisted in the store and the fetched `Data` folder's, without `.`
    /// and `..`. `None` when nothing is inside it.
    fn list_folder(&self, folder: &str) -> Option<Vec<String>> {
        let dir = listed_dir(folder)?;
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut names: Vec<String> = self
            .written
            .borrow()
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .map(str::to_owned)
            .collect();
        if let Some(store) = &self.store {
            let storage_prefix = format!("{}{prefix}", self.prefix);
            names.extend(
                store
                    .keys()
                    .iter()
                    .filter_map(|key| key.strip_prefix(&storage_prefix))
                    .filter_map(|rest| rest.split('/').next())
                    .map(str::to_owned),
            );
        }
        if let Some(data) = &self.data {
            names.extend(data_entries(&**data, &dir));
        }
        names.retain(|name| !name.is_empty() && name != "." && name != "..");
        names.sort();
        names.dedup();
        (!names.is_empty()).then_some(names)
    }

    fn speak(&self, request: &SpeechRequest<'_>) -> bool {
        speech::speak(request)
    }

    fn game_title(&self) -> Option<(String, String)> {
        wolf_host::game_titles(self.data.as_deref()?)
    }

    fn sound_duration_ms(&self, file: &str) -> Option<u64> {
        wolf_host::audio_length::duration_ms(&self.read_file(file)?)
    }
}

/// The entry names directly inside `dir` of the fetched `Data` folder.
fn data_names(data: &dyn GameFiles, dir: &str) -> Vec<String> {
    data.list(dir)
        .into_iter()
        .filter_map(|path| path.rsplit('/').next().map(str::to_owned))
        .collect()
}

/// The folder a listing of `folder` reads: the root (empty) for a name of only slashes and
/// dots, else its path with `Data` matched ignoring case, as reads do. `None` for a name
/// that is no path.
fn listed_dir(folder: &str) -> Option<String> {
    if folder.trim_matches(['/', '\\', '.']).is_empty() {
        return Some(String::new());
    }
    let path = folder_path(folder)?;
    Some(match path.split_once('/') {
        Some((top, rest)) if top.eq_ignore_ascii_case("Data") => format!("Data/{rest}"),
        None if path.eq_ignore_ascii_case("Data") => "Data".to_owned(),
        _ => path,
    })
}

/// What the fetched `Data` folder adds to the listing of `dir`: the `Data` folder itself at
/// the root, the entries of the folder inside it otherwise.
fn data_entries(data: &dyn GameFiles, dir: &str) -> Vec<String> {
    match dir.split_once('/') {
        _ if dir.is_empty() => vec!["Data".to_owned()],
        None if dir.eq_ignore_ascii_case("Data") => data_names(data, ""),
        Some((top, rest)) if top.eq_ignore_ascii_case("Data") => data_names(data, rest),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::MemoryFiles;

    /// A [`SaveStore`] in memory, shared by its clones; `full` refuses
    /// every write.
    #[derive(Debug, Clone, Default)]
    struct MemoryStore {
        values: std::rc::Rc<RefCell<HashMap<String, String>>>,
        full: bool,
    }

    impl SaveStore for MemoryStore {
        fn get(&self, key: &str) -> Option<String> {
            self.values.borrow().get(key).cloned()
        }

        fn set(&self, key: &str, value: &str) -> bool {
            if self.full {
                return false;
            }
            self.values
                .borrow_mut()
                .insert(key.to_owned(), value.to_owned());
            true
        }

        fn keys(&self) -> Vec<String> {
            self.values.borrow().keys().cloned().collect()
        }
    }

    #[test]
    fn hex_round_trips_every_byte() {
        let bytes: Vec<u8> = (0..=u8::MAX).collect();
        let hex = encode_hex(&bytes);
        assert_eq!(hex.len(), 512);
        assert_eq!(&hex[..8], "00010203");
        assert_eq!(&hex[hex.len() - 4..], "feff");
        assert_eq!(decode_hex(&hex), Some(bytes));
        assert_eq!(encode_hex(b""), "");
        assert_eq!(decode_hex(""), Some(Vec::new()));
        assert_eq!(decode_hex("DEADbeef"), Some(vec![0xde, 0xad, 0xbe, 0xef]));
        for bad in ["0", "abc", "zz", "0g", "+1", " 1", "é0"] {
            assert_eq!(decode_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn saves_persist_across_folders_on_one_store() {
        let store = MemoryStore::default();
        let first = WebFolder::new(None, "").with_store(Box::new(store.clone()));
        assert!(SaveFiles::write(
            &first,
            r"Save\SaveData01.sav",
            &[0x00, 0x7f, 0xff]
        ));
        assert_eq!(
            store.get("easywolf:save:Save/SaveData01.sav").as_deref(),
            Some("007fff")
        );
        // The next page load: a new folder reads the save back and keeps it.
        let second = WebFolder::new(None, "").with_store(Box::new(store.clone()));
        assert_eq!(
            SaveFiles::read(&second, "Save/SaveData01.sav").as_deref(),
            Some(&[0x00, 0x7f, 0xff][..])
        );
        store.values.borrow_mut().clear();
        assert_eq!(
            SaveFiles::read(&second, "Save/SaveData01.sav").as_deref(),
            Some(&[0x00, 0x7f, 0xff][..]),
            "cached in memory"
        );
        // Text files written by command 122 persist the same way.
        assert!(second.write_file("Data/Text/Log.txt", b"hi"));
        assert_eq!(
            store.get("easywolf:save:Data/Text/Log.txt").as_deref(),
            Some("6869")
        );
    }

    #[test]
    fn a_save_name_is_found_ignoring_case() {
        let store = MemoryStore::default();
        let first = WebFolder::new(None, "").with_store(Box::new(store.clone()));
        assert!(SaveFiles::write(&first, "Save/System.sav", b"one"));
        // A new page reads it from the store, then writes over it.
        let second = WebFolder::new(None, "").with_store(Box::new(store.clone()));
        let read = |folder: &WebFolder| SaveFiles::read(folder, "save/system.sav");
        assert_eq!(read(&second).as_deref(), Some(&b"one"[..]));
        assert!(SaveFiles::write(&second, "save/SYSTEM.sav", b"two"));
        assert_eq!(read(&second).as_deref(), Some(&b"two"[..]));
        assert_eq!(store.keys(), ["easywolf:save:Save/System.sav"]);
        assert_eq!(
            second.list_folder("Save"),
            Some(vec!["System.sav".to_owned()])
        );
    }

    #[test]
    fn a_web_folder_refuses_rooted_and_forbidden_write_paths() {
        let store = MemoryStore::default();
        let folder = WebFolder::new(None, "").with_store(Box::new(store.clone()));
        for path in [
            "/etc/x.sav",
            r"\Save\x.sav",
            r"C:\x.sav",
            "../x.sav",
            "Save//x.sav",
            "Save/a*b.sav",
        ] {
            assert!(!SaveFiles::write(&folder, path, b"x"), "{path}");
            assert!(!folder.write_file(path, b"x"), "{path}");
        }
        assert_eq!(store.keys(), Vec::<String>::new(), "nothing was stored");
        assert!(SaveFiles::write(&folder, r"Save\ok.sav", b"x"));
    }

    #[test]
    fn a_full_or_corrupt_store_falls_back_to_memory() {
        let full = MemoryStore {
            full: true,
            ..MemoryStore::default()
        };
        let folder = WebFolder::new(None, "").with_store(Box::new(full.clone()));
        assert!(SaveFiles::write(&folder, "Save/SaveData02.sav", b"x"));
        assert_eq!(
            SaveFiles::read(&folder, "Save/SaveData02.sav").as_deref(),
            Some(&b"x"[..])
        );
        assert!(full.values.borrow().is_empty());
        // A value that is not hex reads as no file.
        let corrupt = MemoryStore::default();
        corrupt.set("easywolf:save:Save/SaveData03.sav", "not hex");
        let folder = WebFolder::new(None, "").with_store(Box::new(corrupt));
        assert_eq!(SaveFiles::read(&folder, "Save/SaveData03.sav"), None);
    }

    #[test]
    fn each_game_keeps_its_own_saves() {
        let store = MemoryStore::default();
        let sample = WebFolder::new(None, "Sample Game").with_store(Box::new(store.clone()));
        let other = WebFolder::new(None, "Other: Game!").with_store(Box::new(store.clone()));
        assert!(SaveFiles::write(&sample, "Save/SaveData01.sav", b"a"));
        assert!(SaveFiles::write(&other, "Save/SaveData01.sav", b"b"));
        assert_eq!(
            store
                .get("easywolf:sample-game:save:Save/SaveData01.sav")
                .as_deref(),
            Some("61")
        );
        assert_eq!(
            store
                .get("easywolf:other-game:save:Save/SaveData01.sav")
                .as_deref(),
            Some("62")
        );
        // A new page load of each game reads its own file back.
        for (title, bytes) in [("Sample Game", b"a"), ("Other: Game!", b"b")] {
            let folder = WebFolder::new(None, title).with_store(Box::new(store.clone()));
            assert_eq!(
                SaveFiles::read(&folder, "Save/SaveData01.sav").as_deref(),
                Some(&bytes[..]),
                "{title}"
            );
        }
        // A game with no title uses the shared prefix; it sees neither.
        let untitled = WebFolder::new(None, " ").with_store(Box::new(store.clone()));
        assert_eq!(SaveFiles::read(&untitled, "Save/SaveData01.sav"), None);
    }

    #[test]
    fn titles_become_key_segments() {
        assert_eq!(title_slug("Sample Game"), "sample-game");
        assert_eq!(
            title_slug("  WOLF RPG: The Game!! v2.0 "),
            "wolf-rpg-the-game-v2-0"
        );
        assert_eq!(title_slug("サンプルゲーム　２"), "サンプルゲーム-２");
        assert_eq!(title_slug(":::"), "");
        assert_eq!(storage_prefix("Sample Game"), "easywolf:sample-game:save:");
        assert_eq!(storage_prefix(""), STORAGE_KEY_PREFIX);
    }

    fn folder() -> WebFolder {
        let mut data = MemoryFiles::new();
        data.insert("Text/Intro.txt", b"hello".to_vec());
        WebFolder::new(Some(Arc::new(data)), "Sample Game")
    }

    #[test]
    fn saves_read_back_under_either_separator() {
        let folder = folder();
        assert_eq!(SaveFiles::read(&folder, "Save/SaveData01.sav"), None);
        assert!(SaveFiles::write(&folder, r"Save\SaveData01.sav", b"bytes"));
        assert_eq!(
            SaveFiles::read(&folder, "Save/./SaveData01.sav").as_deref(),
            Some(&b"bytes"[..])
        );
    }

    #[test]
    fn data_files_read_through_the_data_folder() {
        let folder = folder();
        assert_eq!(
            folder.read_file(r"Data\Text\Intro.txt").as_deref(),
            Some(&b"hello"[..])
        );
        assert_eq!(
            folder.read_file("data/Text/Intro.txt").as_deref(),
            Some(&b"hello"[..])
        );
        assert_eq!(folder.read_file("Text/Intro.txt"), None, "outside Data");
        // A written file shadows the fetched one.
        assert!(folder.write_file("Data/Text/Intro.txt", b"bye"));
        assert_eq!(
            folder.read_file("Data/Text/Intro.txt").as_deref(),
            Some(&b"bye"[..])
        );
        assert_eq!(
            WebFolder::new(None, "").read_file("Data/Text/Intro.txt"),
            None
        );
    }

    #[test]
    fn folders_list_written_and_fetched_entries() {
        let mut data = MemoryFiles::new();
        data.insert("Text/Intro.txt", b"hello".to_vec());
        data.insert("Text/Sub/Deep.txt", b"deep".to_vec());
        data.insert("Map.dat", b"m".to_vec());
        let folder = WebFolder::new(Some(Arc::new(data)), "");
        assert!(SaveFiles::write(&folder, r"Save\SaveData02.sav", b"b"));
        assert!(SaveFiles::write(&folder, "Save/SaveData01.sav", b"a"));
        assert!(folder.write_file("Data/Text/Log.txt", b"x"));

        let names = |dir: &str| folder.list_folder(dir);
        assert_eq!(
            names("Save"),
            Some(vec!["SaveData01.sav".into(), "SaveData02.sav".into()])
        );
        assert_eq!(
            names(r"data\Text"),
            Some(vec!["Intro.txt".into(), "Log.txt".into(), "Sub".into()])
        );
        assert_eq!(names("Data"), Some(vec!["Map.dat".into(), "Text".into()]));
        assert_eq!(names("."), Some(vec!["Data".into(), "Save".into()]));
        assert_eq!(names("Missing"), None);
        assert_eq!(names("../Save"), None);
        assert_eq!(WebFolder::new(None, "").list_folder("Save"), None);
    }

    #[test]
    fn folders_list_entries_persisted_in_store() {
        let store = MemoryStore::default();
        for key in [
            "easywolf:my-game:save:Save/SaveData01.sav",
            "easywolf:my-game:save:Save/SaveData02.sav",
            "easywolf:other-game:save:Save/SaveData99.sav",
            "unrelated:key",
        ] {
            store
                .values
                .borrow_mut()
                .insert(key.to_owned(), "00".into());
        }
        // A new page load: nothing was read or written yet.
        let folder = WebFolder::new(None, "My Game").with_store(Box::new(store.clone()));
        assert_eq!(
            folder.list_folder("Save"),
            Some(vec!["SaveData01.sav".into(), "SaveData02.sav".into()])
        );
        assert_eq!(folder.list_folder(""), Some(vec!["Save".into()]));
        assert_eq!(folder.list_folder("."), Some(vec!["Save".into()]));
        // Another game's namespace holds only its own save.
        assert_eq!(
            WebFolder::new(None, "Other Game")
                .with_store(Box::new(store.clone()))
                .list_folder("Save"),
            Some(vec!["SaveData99.sav".into()])
        );
        assert_eq!(
            WebFolder::new(None, "Other Title")
                .with_store(Box::new(store))
                .list_folder("Save"),
            None
        );
    }

    #[test]
    fn paths_outside_the_folder_are_refused() {
        let folder = folder();
        for outside in [
            "../x.sav",
            "Save/../../x.sav",
            "/tmp/x.sav",
            "C:/x.sav",
            "",
            "./",
        ] {
            assert!(!SaveFiles::write(&folder, outside, b"x"), "{outside:?}");
            assert_eq!(SaveFiles::read(&folder, outside), None, "{outside:?}");
        }
    }
}
