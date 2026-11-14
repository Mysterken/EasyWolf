//! Unified error model for every WOLF RPG binary parser in this crate.

use thiserror::Error;

/// Everything that can go wrong while parsing one of the WOLF RPG binary formats.
#[derive(Debug, Error)]
pub enum ParserError {
    /// A `binrw` structure read or assertion failed.
    #[error("Binary deserialization error: {0}")]
    BinRead(#[from] binrw::Error),

    /// The underlying reader failed, or the input ended early.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// An LZ4 block did not decompress.
    #[error("LZ4 decompression error: {0}")]
    Decompression(#[from] lz4_flex::block::DecompressError),

    /// The file does not start with the expected magic bytes, or a marker byte is wrong.
    #[error("Invalid magic header in {file}: expected {expected}, found {found}")]
    InvalidMagic {
        /// Name of the file being parsed.
        file: &'static str,
        /// The magic or marker the format requires.
        expected: String,
        /// What the file holds instead.
        found: String,
    },

    /// The structure is internally inconsistent (a bad count, offset or size).
    #[error("Corrupted structure in {file}: {details}")]
    CorruptedData {
        /// Name of the file being parsed.
        file: &'static str,
        /// What was found wrong.
        details: String,
    },

    /// The file uses a version or feature this parser does not read.
    #[error("Unsupported feature in {file}: {details}")]
    Unsupported {
        /// Name of the file being parsed.
        file: &'static str,
        /// What is not supported.
        details: String,
    },

    /// A data file with an indicator the free editor never writes: the game
    /// uses the Pro protection ([`crate::protection::PROTECTED_MESSAGE`]).
    #[error("This game uses WOLF RPG Editor Pro protection, which EasyWolf does not support.")]
    Protected {
        /// Name of the data file whose indicator byte the free editor never writes.
        file: &'static str,
    },
}

impl ParserError {
    /// Whether the game uses the Pro protection.
    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Protected { .. })
    }

    /// Whether the input ended inside the structure being read, as opposed to
    /// holding a wrong value.
    pub fn is_truncation(&self) -> bool {
        let ends = |error: &std::io::Error| error.kind() == std::io::ErrorKind::UnexpectedEof;
        match self {
            Self::Io(error) | Self::BinRead(binrw::Error::Io(error)) => ends(error),
            _ => false,
        }
    }
}

/// Result type of every parser in this crate.
pub type ParserResult<T> = Result<T, ParserError>;
