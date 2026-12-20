//! `MemorySaves`: save slots held in memory, for the tests and the hosts without a file
//! system.

use super::*;

/// A file of [`MemorySaves`] and the write count at which it was last written.
pub(super) type WrittenFile = (Vec<u8>, u64);

/// [`SaveFiles`] in memory, shared between clones: for tests and hosts
/// without storage. Names are matched ignoring ASCII case, as on the Windows
/// disk the games were written for; a file keeps the spelling it was first
/// written with.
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
            .get(&self.stored_name(file))
            .map(|(bytes, _)| bytes.clone())
    }

    /// The spelling `file` is stored under, else `file` itself.
    fn stored_name(&self, file: &str) -> String {
        let files = self.files.borrow();
        if files.contains_key(file) {
            return file.to_owned();
        }
        files
            .keys()
            .find(|name| name.eq_ignore_ascii_case(file))
            .map_or_else(|| file.to_owned(), Clone::clone)
    }
}

impl SaveFiles for MemorySaves {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.file(file)
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        let stamp = self.writes.get().saturating_add(1);
        self.writes.set(stamp);
        let name = self.stored_name(file);
        self.files
            .borrow_mut()
            .insert(name, (bytes.to_vec(), stamp));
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
                name.split_at_checked(prefix.len())
                    .is_some_and(|(start, rest)| {
                        start.eq_ignore_ascii_case(&prefix) && !rest.contains('/')
                    })
            })
            .map(|(name, &(_, stamp))| SaveFileInfo {
                name: name.clone(),
                modified: Some(stamp),
            })
            .collect()
    }
}
