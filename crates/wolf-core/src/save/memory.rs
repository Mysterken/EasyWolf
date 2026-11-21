//! `MemorySaves`: save slots held in memory, for the tests and the hosts without a file
//! system.

use super::*;

/// A file of [`MemorySaves`] and the write count at which it was last written.
pub(super) type WrittenFile = (Vec<u8>, u64);

/// [`SaveFiles`] in memory, shared between clones: for tests and hosts
/// without storage.
#[derive(Debug, Clone, Default)]
pub struct MemorySaves {
    /// Each file with the count of writes when it was last written.
    pub(super) files: Rc<std::cell::RefCell<HashMap<String, WrittenFile>>>,
    pub(super) writes: Rc<Cell<u64>>,
}

impl MemorySaves {
    /// Creates an empty in-memory save store.
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes of `file`, if written.
    pub fn file(&self, file: &str) -> Option<Vec<u8>> {
        self.files
            .borrow()
            .get(file)
            .map(|(bytes, _)| bytes.clone())
    }
}

impl SaveFiles for MemorySaves {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.file(file)
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        let stamp = self.writes.get().saturating_add(1);
        self.writes.set(stamp);
        self.files
            .borrow_mut()
            .insert(file.to_owned(), (bytes.to_vec(), stamp));
        true
    }

    fn list(&self, dir: &str) -> Vec<SaveFileInfo> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.files
            .borrow()
            .iter()
            .filter(|(name, _)| {
                name.strip_prefix(&prefix)
                    .is_some_and(|rest| !rest.contains('/'))
            })
            .map(|(name, &(_, stamp))| SaveFileInfo {
                name: name.clone(),
                modified: Some(stamp),
            })
            .collect()
    }
}
