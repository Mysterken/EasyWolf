// crates/wolf-web/src/folder.rs
//! The game folder in the browser: save files (commands 220..222) and
//! command 122's text files, kept in memory for the page's lifetime. Reads
//! under `Data/` fall through to the fetched `Data` folder.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wolf_core::{SaveFiles, StringHost};
use wolf_host::GameFiles;

/// The folder's files written so far, over the read-only `Data` folder.
#[derive(Debug, Default)]
pub struct WebFolder {
    data: Option<Rc<dyn GameFiles>>,
    written: RefCell<HashMap<String, Vec<u8>>>,
}

impl WebFolder {
    pub fn new(data: Option<Rc<dyn GameFiles>>) -> Self {
        Self {
            data,
            written: RefCell::default(),
        }
    }

    fn read_path(&self, file: &str) -> Option<Vec<u8>> {
        let path = folder_path(file)?;
        if let Some(bytes) = self.written.borrow().get(&path) {
            return Some(bytes.clone());
        }
        let (top, rest) = path.split_once('/')?;
        if !top.eq_ignore_ascii_case("Data") {
            return None;
        }
        self.data.as_ref()?.read(rest)
    }

    fn write_path(&self, file: &str, bytes: &[u8]) -> bool {
        let Some(path) = folder_path(file) else {
            return false;
        };
        self.written.borrow_mut().insert(path, bytes.to_vec());
        true
    }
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

/// No speech: the speech command leaves its text.
impl StringHost for WebFolder {
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        self.read_path(file)
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        self.write_path(file, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::MemoryFiles;

    fn folder() -> WebFolder {
        let mut data = MemoryFiles::new();
        data.insert("Text/Intro.txt", b"hello".to_vec());
        WebFolder::new(Some(Rc::new(data)))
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
        assert_eq!(WebFolder::new(None).read_file("Data/Text/Intro.txt"), None);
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
