//! Loading a face that stands in for the one a game asks for.

use super::*;

impl FontEngine {
    /// [`Self::load_font_face`] for a face standing in for a fixed-pitch Japanese one, whose
    /// ASCII is half an em wide: the face draws the half-width forms of its `hwid` feature,
    /// and keeps its own letters where it has none. `substitute` loads it as
    /// [`Self::load_substitute_face`] does.
    pub fn load_half_width_face(
        &mut self,
        slot: usize,
        bytes: &[u8],
        index: u32,
        substitute: bool,
    ) -> Result<(), RenderError> {
        if substitute {
            return self.load_substitute(slot, bytes, index, true);
        }
        if slot >= FONT_SLOTS {
            return Err(RenderError::FontSlot(slot));
        }
        let source = FontSource {
            half_width: true,
            ..FontSource::of(bytes, index)
        };
        self.load_source(slot, bytes, source)
    }

    /// [`Self::load_font_face`] for a face Windows substitutes for the one asked for, which
    /// draws at the size asked: its line gap adds no second, taller request.
    pub fn load_substitute_face(
        &mut self,
        slot: usize,
        bytes: &[u8],
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_substitute(slot, bytes, index, false)
    }

    fn load_substitute(
        &mut self,
        slot: usize,
        bytes: &[u8],
        index: u32,
        half_width: bool,
    ) -> Result<(), RenderError> {
        self.load_font_face(slot, bytes, index)?;
        let mut face = FontFace::from_bytes(bytes, index).map_err(|e| RenderError::Font(e.0))?;
        if half_width {
            face = face.with_half_width_latin();
        }
        if let Some(place) = self.fonts.get_mut(slot) {
            *place = Some(Arc::new(face.without_line_gap()));
        }
        // No other slot may share this face, nor may a reload of the same bytes keep it.
        if let Some(source) = self.sources.get_mut(slot) {
            *source = None;
        }
        Ok(())
    }

    /// Loads the face of `source`, parsed from `bytes`, in `place`, sharing what another place
    /// already holds of it.
    pub(super) fn load_source(
        &mut self,
        place: usize,
        bytes: &[u8],
        source: FontSource,
    ) -> Result<(), RenderError> {
        if self.sources[place] == Some(source) {
            // The slot already holds this face, opened from these bytes: the face, the strikes
            // and the glyphs drawn from them stay as they are.
            return Ok(());
        }
        let index = source.index;
        let (face, strikes) = match self.shared(place, source) {
            Some(shared) => shared,
            None => {
                // The same face with its own letters, if a place holds it, lends its bytes.
                let proportional = FontSource {
                    half_width: false,
                    ..source
                };
                let (face, strikes) = match self.shared(place, proportional) {
                    Some(shared) => shared,
                    None => (
                        Arc::new(
                            FontFace::from_bytes(bytes, index)
                                .map_err(|e| RenderError::Font(e.0))?,
                        ),
                        BitmapStrikes::parse(bytes, index).map(Arc::new),
                    ),
                };
                if source.half_width {
                    (Arc::new(face.with_half_width_latin()), strikes)
                } else {
                    (face, strikes)
                }
            }
        };
        self.fonts[place] = Some(face);
        self.strikes[place] = strikes;
        self.sources[place] = Some(source);
        self.lazy[place] = Deferred::default();
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        self.touch();
        Ok(())
    }

    /// The face of another place than `place` parsed from `source`, with its strikes; a deferred
    /// place counts once it is read, and is not read here.
    pub(super) fn shared(&self, place: usize, source: FontSource) -> Option<Shared> {
        (0..TOTAL_SLOTS)
            .find(|&other| other != place && self.source_at(other) == Some(source))
            .and_then(|other| {
                Some((
                    self.held_face(other)?.clone(),
                    self.strikes_at(other).cloned(),
                ))
            })
    }
}
