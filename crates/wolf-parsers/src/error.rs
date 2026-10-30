//! Unified error model for every WOLF RPG binary parser in this crate.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParserError {
    #[error("Binary deserialization error: {0}")]
    BinRead(#[from] binrw::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("LZ4 decompression error: {0}")]
    Decompression(#[from] lz4_flex::block::DecompressError),

    #[error("Invalid magic header in {file}: expected {expected}, found {found}")]
    InvalidMagic {
        file: &'static str,
        expected: String,
        found: String,
    },

    #[error("Corrupted structure in {file}: {details}")]
    CorruptedData { file: &'static str, details: String },

    #[error("Unsupported feature in {file}: {details}")]
    Unsupported { file: &'static str, details: String },

    /// A data file with an indicator the free editor never writes: the game
    /// uses the Pro protection ([`crate::protection::PROTECTED_MESSAGE`]).
    #[error("This game uses WOLF RPG Editor Pro protection, which EASYWolf does not support.")]
    Protected { file: &'static str },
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

pub type ParserResult<T> = Result<T, ParserError>;
