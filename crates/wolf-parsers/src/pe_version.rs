//! The file version in a Windows executable's `VS_FIXEDFILEINFO` resource, read without running
//! or loading the executable, and the one-line record a copy of a game keeps of it.
//!
//! A game's `Game.exe` names its WOLF RPG Editor build this way, and the build decides the
//! version magic of its saves.

use crate::pe_icon::{Resources, u16_at, u32_at};

/// `RT_VERSION` resource type id.
const RT_VERSION: u32 = 16;
/// `VS_FIXEDFILEINFO.dwSignature`.
const FIXED_INFO_SIGNATURE: u32 = 0xFEEF_04BD;
/// The size of `VS_FIXEDFILEINFO`.
const FIXED_INFO_LEN: u16 = 52;
/// The key of the root block, UTF-16LE with its terminator.
const ROOT_KEY: &str = "VS_VERSION_INFO\0";
/// Where the fixed info starts: three words, the key, and padding to a 4-byte boundary.
const FIXED_INFO_AT: usize = 40;

/// The file a copied or packaged game keeps beside its `Data` folder in place of the
/// executable it was read from: the version as [`ExeVersion::to_record`] writes it.
pub const EXE_VERSION_RECORD: &str = "easywolf-exe-version.txt";

/// The first two parts of a file version: `3.202` is major 3, minor 202.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExeVersion {
    /// The major part.
    pub major: u16,
    /// The minor part, an integer: v3.05 is 5.
    pub minor: u16,
}

impl ExeVersion {
    /// The file version of the v2.02a and v2.10 `Game.exe`; the later builds name their own
    /// (`2.20`, `2.24`, … `3.736`).
    pub const PRE_V220_GAME: Self = Self { major: 1, minor: 0 };

    /// Whether this is the version of a WOLF RPG Editor `Game.exe` the engine tells apart: a v3
    /// build, or one before v2.20 ([`Self::PRE_V220_GAME`]). The engine's own executable, beside
    /// a packaged game, is neither.
    #[must_use]
    pub const fn is_known_game_build(self) -> bool {
        self.major == 3 || self.is_pre_v220_game()
    }

    /// Whether this is [`Self::PRE_V220_GAME`].
    #[must_use]
    pub const fn is_pre_v220_game(self) -> bool {
        self.major == Self::PRE_V220_GAME.major && self.minor == Self::PRE_V220_GAME.minor
    }

    /// The text of an [`EXE_VERSION_RECORD`] file.
    #[must_use]
    pub fn to_record(self) -> String {
        format!("{}.{}\n", self.major, self.minor)
    }

    /// The version an [`EXE_VERSION_RECORD`] file holds; `None` for any other text.
    #[must_use]
    pub fn from_record(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?.trim();
        let (major, minor) = text.split_once('.')?;
        let number = |part: &str| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse::<u16>().ok()).flatten()
        };
        Some(Self {
            major: number(major)?,
            minor: number(minor)?,
        })
    }
}

/// The file version of the PE image `bytes`; `None` when it is not a PE image or has no
/// readable version resource.
pub fn read_exe_version(bytes: &[u8]) -> Option<ExeVersion> {
    let info = Resources::parse(bytes)?.payload(RT_VERSION, None)?;
    if u16_at(info, 2)? < FIXED_INFO_LEN {
        return None;
    }
    let key: Vec<u8> = ROOT_KEY.encode_utf16().flat_map(u16::to_le_bytes).collect();
    if info.get(6..6_usize.checked_add(key.len())?)? != key.as_slice() {
        return None;
    }
    if u32_at(info, FIXED_INFO_AT)? != FIXED_INFO_SIGNATURE {
        return None;
    }
    // `dwFileVersionMS`, after the signature and the structure version: minor then major.
    let [minor_low, minor_high, major_low, major_high] =
        u32_at(info, FIXED_INFO_AT + 8)?.to_le_bytes();
    Some(ExeVersion {
        major: u16::from_le_bytes([major_low, major_high]),
        minor: u16::from_le_bytes([minor_low, minor_high]),
    })
}

/// Builds PE images with a version resource for the tests here and the front ends'.
#[cfg(any(test, feature = "test-support"))]
pub mod fixture {
    /// A minimal PE32 image whose only resource is a `VS_VERSIONINFO` of file version
    /// `major.minor`.
    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    pub fn synthetic_version_pe(major: u16, minor: u16) -> Vec<u8> {
        const RSRC_RVA: u32 = 0x2000;
        const RSRC_RAW: u32 = 0x400;
        const SUB: u32 = 0x8000_0000;
        let mut rsrc = Vec::new();
        for (id, target) in [(16u32, SUB | 0x18), (1, SUB | 0x30), (0x411, 0x48)] {
            rsrc.extend_from_slice(&[0; 12]);
            rsrc.extend_from_slice(&0u16.to_le_bytes());
            rsrc.extend_from_slice(&1u16.to_le_bytes());
            rsrc.extend_from_slice(&id.to_le_bytes());
            rsrc.extend_from_slice(&target.to_le_bytes());
        }
        assert_eq!(rsrc.len(), 0x48);
        let mut info = Vec::new();
        for word in [92u16, 52, 0] {
            info.extend_from_slice(&word.to_le_bytes());
        }
        info.extend(super::ROOT_KEY.encode_utf16().flat_map(u16::to_le_bytes));
        info.resize(super::FIXED_INFO_AT, 0);
        let version = (u32::from(major) << 16) | u32::from(minor);
        for word in [super::FIXED_INFO_SIGNATURE, 0x0001_0000, version] {
            info.extend_from_slice(&word.to_le_bytes());
        }
        info.resize(super::FIXED_INFO_AT + 52, 0);
        rsrc.extend_from_slice(&(RSRC_RVA + 0x58).to_le_bytes());
        rsrc.extend_from_slice(&(info.len() as u32).to_le_bytes());
        rsrc.extend_from_slice(&[0; 8]);
        assert_eq!(rsrc.len(), 0x58);
        rsrc.extend_from_slice(&info);

        let mut pe = vec![0u8; 0x40];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x40;
        pe.extend_from_slice(b"PE\0\0");
        let mut coff = [0u8; 20];
        coff[2..4].copy_from_slice(&1u16.to_le_bytes());
        coff[16..18].copy_from_slice(&224u16.to_le_bytes());
        pe.extend_from_slice(&coff);
        let mut opt = [0u8; 224];
        opt[..2].copy_from_slice(&0x10bu16.to_le_bytes());
        opt[96 + 16..96 + 20].copy_from_slice(&RSRC_RVA.to_le_bytes());
        opt[96 + 20..96 + 24].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        pe.extend_from_slice(&opt);
        let mut section = [0u8; 40];
        section[..5].copy_from_slice(b".rsrc");
        section[8..12].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        section[12..16].copy_from_slice(&RSRC_RVA.to_le_bytes());
        section[16..20].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
        section[20..24].copy_from_slice(&RSRC_RAW.to_le_bytes());
        pe.extend_from_slice(&section);
        pe.resize(RSRC_RAW as usize, 0);
        pe.extend_from_slice(&rsrc);
        pe
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::synthetic_version_pe;
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn tells_the_game_builds_from_other_executables() {
        let version = |major, minor| ExeVersion { major, minor };
        assert!(version(1, 0).is_pre_v220_game());
        assert!(version(1, 0).is_known_game_build());
        assert!(version(3, 202).is_known_game_build());
        assert!(!version(3, 202).is_pre_v220_game());
        // v2.20 and later v2 builds, and the engine's own executable (0.x).
        for (major, minor) in [(2, 24), (0, 2), (1, 1)] {
            assert!(
                !version(major, minor).is_known_game_build(),
                "{major}.{minor}"
            );
        }
    }

    #[test]
    fn reads_the_file_version_of_a_synthetic_pe() {
        for (major, minor) in [(3, 5), (3, 202), (2, 24), (1, 0)] {
            assert_eq!(
                read_exe_version(&synthetic_version_pe(major, minor)),
                Some(ExeVersion { major, minor })
            );
        }
    }

    #[test]
    fn an_image_without_a_whole_version_resource_gives_none() {
        assert_eq!(read_exe_version(&[]), None);
        assert_eq!(read_exe_version(b"MZ"), None);
        assert_eq!(read_exe_version(&[0xff; 4096]), None);
        // A PE image with resources but no version among them.
        let icon_only = crate::pe_icon::fixture::synthetic_pe(&[1, 2, 3], 16, 16);
        assert_eq!(read_exe_version(&icon_only), None);
        let pe = synthetic_version_pe(3, 346);
        for len in 0..pe.len() {
            assert_eq!(read_exe_version(&pe[..len]), None, "cut at {len}");
        }
        let mut wrong_signature = pe;
        let at = wrong_signature.len() - 52;
        wrong_signature[at] ^= 1;
        assert_eq!(read_exe_version(&wrong_signature), None);
    }

    #[test]
    fn the_record_of_a_version_reads_back() {
        let version = ExeVersion {
            major: 3,
            minor: 202,
        };
        assert_eq!(version.to_record(), "3.202\n");
        assert_eq!(ExeVersion::from_record(b"3.202\r\n"), Some(version));
        for junk in [
            &b""[..],
            b"3",
            b"3.",
            b".5",
            b"3.+5",
            b"3.70000",
            b"3.2.1",
            b"\xff\xfe",
        ] {
            assert_eq!(ExeVersion::from_record(junk), None, "{junk:?}");
        }
    }
}
