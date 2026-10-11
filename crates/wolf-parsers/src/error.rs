//! Unified error model for every WOLF RPG binary parser in this crate.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParserError {
    #[error("Binary I/O or decode error: {0}")]
    BinaryRead(#[from] binrw::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid magic header: expected {expected:?}, found {found:?}")]
    InvalidMagic {
        expected: &'static [u8],
        found: Vec<u8>,
    },

    #[error("Corrupted structure in {file}: {details}")]
    CorruptedData { file: &'static str, details: String },
}

pub type ParserResult<T> = Result<T, ParserError>;
