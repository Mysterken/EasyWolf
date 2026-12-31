//! A game dropped on the page: a `.zip` archive or an unpacked folder of any
//! shape. The data root is found in the file list ([`find_data_root`]), the
//! files below it become the `Data` folder, and the fonts and the icon around
//! it are harvested, all in memory ([`ingest`]).
//!
//! The ZIP container is read here with `miniz_oxide`'s inflater: only the
//! entries the game needs are inflated ([`load_zip`]).

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::containers::ArchiveNames;
use crate::files::{GameFiles, MemoryFiles};
use crate::game_source::{GameSource, SourceEntry};
#[cfg(feature = "archive-rar")]
use crate::rar_source::RarSource;
use crate::refusal::{
    Refusal, is_protected_payload, is_wrapped_non_font, renamed_data_beside_gamepro_reading,
};
#[cfg(feature = "archive-7z")]
use crate::sevenz_source::SevenZSource;
use crate::zip_source::{ReadAt, ZipSource};
use wolf_core::save::executable_save_magic;
use wolf_parsers::ByteSource;
use wolf_parsers::pe_version::{EXE_VERSION_RECORD, ExeVersion, read_exe_version};
use wolf_parsers::protection::is_font_file_name;
use wolf_parsers::{extract_pe_icon, extract_pe_icon_from};

mod data_root;
pub use self::data_root::*;
mod ingest;
pub use self::ingest::*;
mod zip_loader;
pub use self::zip_loader::*;
mod descriptor;
pub use self::descriptor::*;
mod zip_icons;
pub(crate) use self::zip_icons::ZipIcons;
use self::zip_icons::zip_icon;
mod identity;
pub use self::identity::*;

/// A dropped game that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideloadError(String);

impl SideloadError {
    /// Creates an error with `message`.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SideloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SideloadError {}

/// What a dropped game holds, ready for the engine.
#[derive(Debug, Default)]
pub struct Sideloaded {
    /// The files below the data root, named relative to it.
    pub files: MemoryFiles,
    /// The font files beside the game's `Data` folder (`Game.exe` registers
    /// these too; the `Data` folder's own are in `files`).
    pub fonts: Vec<Vec<u8>>,
    /// The game's icon: an `icon.png`, else the one inside `Game.exe` as an
    /// `.ico` stream.
    pub icon: Option<Vec<u8>>,
}

/// Builds ZIP archives for the tests here and the front ends'.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::{CENTRAL_SIGNATURE, EOCD_SIGNATURE, FLAG_ENCRYPTED, LOCAL_SIGNATURE};

    /// One entry of an archive to build; the defaults are a well-formed one.
    pub struct ZipFile<'a> {
        name: &'a [u8],
        content: &'a [u8],
        deflated: bool,
        flags: u16,
        crc: Option<u32>,
        method: Option<u16>,
    }

    impl<'a> ZipFile<'a> {
        /// An entry named `name` (raw bytes, as the archive holds them) of
        /// `content`, deflated or stored. A name ending in `/` is a folder.
        pub fn new(name: &'a [u8], content: &'a [u8], deflated: bool) -> Self {
            Self {
                name,
                content,
                deflated,
                flags: 0,
                crc: None,
                method: None,
            }
        }

        /// Marks the entry as encrypted (its data is not).
        #[must_use]
        pub fn encrypted(mut self) -> Self {
            self.flags |= FLAG_ENCRYPTED;
            self
        }

        /// Records `crc` in place of the content's.
        #[must_use]
        pub fn with_crc(mut self, crc: u32) -> Self {
            self.crc = Some(crc);
            self
        }

        /// Records the compression method `method` in place of the true one.
        #[must_use]
        pub fn with_method(mut self, method: u16) -> Self {
            self.method = Some(method);
            self
        }
    }

    /// The CRC-32 of `bytes`, bit by bit: slow, and a check of the table-driven one in use.
    pub fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    /// A ZIP archive of `(name bytes, content, deflated)` entries.
    pub fn zip(entries: &[(&[u8], &[u8], bool)]) -> Vec<u8> {
        let files: Vec<ZipFile> = entries
            .iter()
            .map(|(name, content, deflated)| ZipFile::new(name, content, *deflated))
            .collect();
        zip_files(&files)
    }

    /// A ZIP archive of `entries`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn zip_files(entries: &[ZipFile]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for entry in entries {
            let (name, content) = (entry.name, entry.content);
            let packed = if entry.deflated {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            let method = entry.method.unwrap_or(if entry.deflated { 8 } else { 0 });
            let crc = entry.crc.unwrap_or_else(|| crc32(content));
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
            out.extend_from_slice(&[20, 0]);
            out.extend_from_slice(&entry.flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name);
            out.extend_from_slice(&packed);

            central.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0]);
            central.extend_from_slice(&entry.flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let directory = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&directory.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// A provider that claims the archives whose names end in `.<extension>` and reads none of
    /// them: a registry with it reads more archive names than `.wolf` ([`crate::ArchiveNames`]).
    pub struct NamedArchives(pub &'static str);

    impl crate::ContainerProvider for NamedArchives {
        fn id(&self) -> &'static str {
            "named"
        }

        fn claims(&self, name: &str, _head: &[u8]) -> bool {
            name.rsplit_once('.')
                .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case(self.0))
        }

        fn mount(
            &self,
            name: &str,
            _bytes: Vec<u8>,
        ) -> Result<std::sync::Arc<dyn crate::GameFiles>, crate::ContainerError> {
            Err(crate::ContainerError::Unreadable(name.to_owned()))
        }
    }

    /// The built-in registry that also claims the `.<extension>` archives ([`NamedArchives`]).
    pub fn registry_reading(extension: &'static str) -> crate::ContainerRegistry {
        crate::ContainerRegistry::builtin().prepend(Box::new(NamedArchives(extension)))
    }
}

#[cfg(test)]
mod archive_names_tests;
#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod tests;
