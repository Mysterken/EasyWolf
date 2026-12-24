//! Writing the files of a game folder without losing the old one.

use std::io;
use std::path::{Path, PathBuf};

use crate::settings::write_atomically;

/// Writes a save or a text file of a game so that a crash or a power cut leaves the old file or
/// the new one ([`write_atomically`]). Where the swap cannot do what writing over the file did, the
/// file is written over.
pub(super) fn write_save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_save_with(path, bytes, write_atomically)
}

/// [`write_save`] with `swap` doing the swap.
pub(super) fn write_save_with(
    path: &Path,
    bytes: &[u8],
    swap: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    // A link stays a link: the file it leads to is the one swapped.
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    let target = if is_link {
        match std::fs::canonicalize(path) {
            Ok(target) => target,
            // It leads nowhere yet: writing through it makes the file.
            Err(_) => return std::fs::write(path, bytes),
        }
    } else {
        path.to_path_buf()
    };
    let old = std::fs::metadata(&target).ok();
    // A swap would replace a file the player or the system protects.
    if old
        .as_ref()
        .is_some_and(|old| old.permissions().readonly() || !old.is_file())
    {
        return std::fs::write(&target, bytes);
    }
    // The swap names the file anew, so it takes the spelling the disk has: a disk that ignores
    // case opens `System.sav` as `SYSTEM.sav` too, and writing over it kept its name.
    let target = if old.is_some() {
        match name_on_disk(&target) {
            Some(target) => target,
            // Opened by a name the folder does not list: only writing over it is sure.
            None => return std::fs::write(&target, bytes),
        }
    } else {
        target
    };
    let Err(error) = swap(&target, bytes) else {
        return Ok(());
    };
    // With no room for a second copy, writing over the old file is only safe
    // when the new bytes fit in the room it already has.
    let no_room = matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    );
    if no_room && old.is_none_or(|old| (bytes.len() as u64) > old.len()) {
        return Err(error);
    }
    // For one, another program holding the file open forbids renaming over it.
    std::fs::write(&target, bytes)
}

/// The existing file at `path` under the name its folder lists it by: the same spelling, else one
/// that differs in case only.
fn name_on_disk(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let lower = name.to_string_lossy().to_lowercase();
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let mut alike = None;
    for entry in std::fs::read_dir(folder.unwrap_or(Path::new(".")))
        .ok()?
        .flatten()
    {
        let found = entry.file_name();
        if found == name {
            return Some(path.to_path_buf());
        }
        if found.to_string_lossy().to_lowercase() == lower {
            alike = Some(entry.path());
        }
    }
    alike
}
