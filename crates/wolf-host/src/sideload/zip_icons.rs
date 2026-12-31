//! The picture of a zipped game: which entry gives it, and the record of it that spares reading
//! the archive again until it changes.

use super::*;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::UNIX_EPOCH;

/// The largest entry a picture is looked for in.
const LARGEST: u64 = 256 * 1024 * 1024;

/// The picture among `entries` of the archive `file`, `paths[i]` being the clean path of entry
/// `i`: in each game folder of `game_dirs` in turn the `icon.png`, else the loose `Game.ico`,
/// else the one inside an executable ([`icon_executable_rank`]), as [`dir_icon`] does for a
/// folder.
pub(super) fn zip_icon(
    file: &mut File,
    entries: &[ZipEntry],
    paths: &[Option<String>],
    game_dirs: &[String],
) -> Option<Vec<u8>> {
    game_dirs.iter().find_map(|dir| {
        let here: Vec<(&str, &ZipEntry)> = paths
            .iter()
            .zip(entries)
            .filter_map(|(path, entry)| {
                let path = path.as_deref()?;
                (dir_of(path) == dir).then(|| (file_name(path), entry))
            })
            .collect();
        let loose = [ICON_PNG, GAME_ICO].into_iter().find_map(|wanted| {
            let (_, entry) = here
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))?;
            read_zip_entry_from(file, entry).ok()
        });
        loose.or_else(|| {
            let mut executables: Vec<(usize, String, &ZipEntry)> = here
                .iter()
                .filter_map(|&(name, entry)| {
                    Some((icon_executable_rank(name)?, name.to_lowercase(), entry))
                })
                .collect();
            executables.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            executables.into_iter().find_map(|(_, _, entry)| {
                extract_pe_icon_from(&mut EntryReader::new(file, entry, LARGEST)?)
            })
        })
    })
}

/// The start of a record; another one is another rule or layout, and the picture is read again.
const MAGIC: &[u8] = b"EasyWolfZipIcon1";

/// The pictures of zipped games as they were last read, one file a game in a folder of their own.
#[derive(Debug, Clone)]
pub(crate) struct ZipIcons {
    dir: PathBuf,
}

impl ZipIcons {
    /// The records kept in `dir` (made with the first one).
    // The web player keeps no library.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// A record that looks for no picture at all, for a listing that shows none.
    // The web player keeps no library.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn none() -> Self {
        Self {
            dir: PathBuf::new(),
        }
    }

    /// The picture of the archive at `archive`: the recorded one while the archive has the length
    /// and the time of writing it had then, else what `read` finds, recorded for next time.
    pub(crate) fn of(
        &self,
        archive: &Path,
        read: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        if self.dir.as_os_str().is_empty() {
            return None;
        }
        let Some(stamp) = stamp_of(archive) else {
            return read();
        };
        let mut hasher = DefaultHasher::new();
        archive.hash(&mut hasher);
        let record = self.dir.join(format!("{:016x}", hasher.finish()));
        if let Some(kept) = std::fs::read(&record)
            .ok()
            .and_then(|bytes| Some(bytes.strip_prefix(stamp.as_slice())?.to_vec()))
        {
            return (!kept.is_empty()).then_some(kept);
        }
        let found = read();
        let mut bytes = stamp;
        bytes.extend_from_slice(found.as_deref().unwrap_or_default());
        // Written aside first, so that a record is whole or not there.
        let aside = record.with_extension("new");
        let written = std::fs::create_dir_all(&self.dir)
            .and_then(|()| std::fs::write(&aside, bytes))
            .and_then(|()| std::fs::rename(&aside, &record));
        if let Err(error) = written {
            log::warn!("the picture of a game was not recorded: {error}");
        }
        found
    }
}

/// What a record of the archive at `archive` starts with: its path, length and time of writing.
fn stamp_of(archive: &Path) -> Option<Vec<u8>> {
    let told = std::fs::metadata(archive).ok()?;
    let written = told.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let path = archive.as_os_str().as_encoded_bytes();
    let mut stamp = MAGIC.to_vec();
    stamp.extend_from_slice(&told.len().to_le_bytes());
    stamp.extend_from_slice(&written.as_nanos().to_le_bytes());
    stamp.extend_from_slice(&(path.len() as u64).to_le_bytes());
    stamp.extend_from_slice(path);
    Some(stamp)
}
