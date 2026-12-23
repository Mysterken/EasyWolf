//! Loading a face Windows substitutes for the one a game asks for.

use super::*;

impl FontEngine {
    /// [`Self::load_font_face`] for a face Windows substitutes for the one asked for, which
    /// draws at the size asked: its line gap adds no second, taller request.
    pub fn load_substitute_face(
        &mut self,
        slot: usize,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_font_face(slot, bytes, index)?;
        let face = FontFace::from_bytes(bytes, index).map_err(|e| RenderError::Font(e.0))?;
        if let Some(place) = self.fonts.get_mut(slot) {
            *place = Some(Arc::new(face.without_line_gap()));
        }
        // No other slot may share this face, nor may a reload of the same bytes keep it.
        if let Some(source) = self.sources.get_mut(slot) {
            *source = None;
        }
        Ok(())
    }
}
