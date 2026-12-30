//! Saves that read the game's files and write nowhere but memory: a save the host makes for
//! itself, which touches no slot of the player's.

use super::*;

/// The player's files, with what was written over them kept apart.
struct Scratch {
    real: Option<Rc<dyn SaveFiles>>,
    written: MemorySaves,
}

impl SaveFiles for Scratch {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.written
            .read(file)
            .or_else(|| self.real.as_ref()?.read(file))
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        self.written.write(file, bytes)
    }

    fn list(&self, dir: &str) -> Vec<SaveFileInfo> {
        let written = self.written.list(dir);
        let mut files = self
            .real
            .as_ref()
            .map_or_else(Vec::new, |real| real.list(dir));
        files.retain(|file| {
            !written
                .iter()
                .any(|w| w.name.eq_ignore_ascii_case(&file.name))
        });
        files.extend(written);
        files
    }
}

impl Saves {
    /// The same saves, whose writes stay in memory: the files are read, never changed.
    pub fn scratch(&self) -> Self {
        let mut scratch = self.clone();
        scratch.files = Some(Rc::new(Scratch {
            real: self.files.clone(),
            written: MemorySaves::new(),
        }));
        scratch.last = Rc::default();
        scratch.reads = Rc::default();
        scratch
    }
}
