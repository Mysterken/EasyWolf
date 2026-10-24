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
}

impl ParserError {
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
