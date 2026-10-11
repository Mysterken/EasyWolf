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

pub type ParserResult<T> = Result<T, ParserError>;
