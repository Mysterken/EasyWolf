//! The one error type of the packer.

use std::io;
use std::path::{Path, PathBuf};

/// Why a game could not be packaged.
#[derive(Debug, thiserror::Error)]
pub enum PackError {
    /// A file or folder could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder the operation was on.
        path: PathBuf,
        /// What the operating system said.
        source: io::Error,
    },
    /// A template or input is not the format it should be (a truncated PE image, a ZIP without
    /// an end record, a manifest that is not binary XML ...).
    #[error("{what}: {detail}")]
    Malformed {
        /// The kind of data that was being read.
        what: &'static str,
        /// What is wrong with it.
        detail: String,
    },
    /// The data is well-formed but uses a feature the packer does not handle (ZIP64, an
    /// encrypted ZIP entry ...).
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The path given is not a WOLF RPG game.
    #[error("{0}")]
    NotAGame(String),
    /// A signing key or certificate could not be read, made or used.
    #[error("signing: {0}")]
    Signing(String),
    /// An image could not be decoded or encoded.
    #[error("image: {0}")]
    Image(String),
}

/// The result type of the packer.
pub type Result<T> = std::result::Result<T, PackError>;

impl PackError {
    /// An [`PackError::Io`] for `path`.
    pub fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    /// A [`PackError::Malformed`].
    pub fn malformed(what: &'static str, detail: impl Into<String>) -> Self {
        Self::Malformed {
            what,
            detail: detail.into(),
        }
    }
}

/// Little-endian reads with a bounds check, for the binary formats parsed here.
pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
    what: &'static str,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8], what: &'static str) -> Self {
        Self { bytes, what }
    }

    fn slice(&self, at: usize, len: usize) -> Result<&'a [u8]> {
        at.checked_add(len)
            .and_then(|end| self.bytes.get(at..end))
            .ok_or_else(|| {
                PackError::malformed(
                    self.what,
                    format!("read of {len} bytes at {at} runs past the end"),
                )
            })
    }

    pub(crate) fn u8(&self, at: usize) -> Result<u8> {
        Ok(self.slice(at, 1)?[0])
    }

    pub(crate) fn u16(&self, at: usize) -> Result<u16> {
        let raw = self.slice(at, 2)?;
        Ok(u16::from_le_bytes([raw[0], raw[1]]))
    }

    pub(crate) fn u32(&self, at: usize) -> Result<u32> {
        let raw = self.slice(at, 4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    pub(crate) fn usize32(&self, at: usize) -> Result<usize> {
        usize::try_from(self.u32(at)?)
            .map_err(|_| PackError::malformed(self.what, "offset too large"))
    }

    pub(crate) fn bytes(&self, at: usize, len: usize) -> Result<&'a [u8]> {
        self.slice(at, len)
    }
}

/// `value` as a `u32`, or a [`PackError::Unsupported`] naming `what`.
pub(crate) fn to_u32(value: usize, what: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| PackError::Unsupported(format!("{what} is larger than 4 GiB")))
}

/// `value` as a `u16`, or a [`PackError::Unsupported`] naming `what`.
pub(crate) fn to_u16(value: usize, what: &str) -> Result<u16> {
    u16::try_from(value).map_err(|_| PackError::Unsupported(format!("{what} does not fit 16 bits")))
}

/// `value` rounded up to a multiple of `align` (a power of two or not; `align > 0`).
pub(crate) fn align_up(value: usize, align: usize) -> usize {
    value.div_ceil(align) * align
}
