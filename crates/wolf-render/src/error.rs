//! Render error definitions.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("Failed to decode image: {0}")]
    ImageDecode(String),

    #[error("Invalid image dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    #[error("Failed to load font: {0}")]
    Font(String),

    #[error("Font slot {0} is out of range (0..=3)")]
    FontSlot(usize),
}
