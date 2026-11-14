//! Render error definitions.

use thiserror::Error;

/// Why an image or font could not be loaded.
#[derive(Debug, Error)]
pub enum RenderError {
    /// The image bytes did not decode; carries the decoder's message.
    #[error("Failed to decode image: {0}")]
    ImageDecode(String),

    /// The pixel buffer does not hold exactly `width * height` colors.
    #[error("Invalid image dimensions: {width}x{height}")]
    InvalidDimensions {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },

    /// The font data did not load; carries the reason.
    #[error("Failed to load font: {0}")]
    Font(String),

    /// The font slot index is out of range (`0..=3`).
    #[error("Font slot {0} is out of range (0..=3)")]
    FontSlot(usize),
}
