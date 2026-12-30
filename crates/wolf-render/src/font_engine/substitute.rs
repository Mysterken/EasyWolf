//! Loading a face that stands in for the one a game asks for.

use super::*;

impl FontEngine {
    /// [`Self::load_font_face`] for a face standing in for a fixed-pitch Japanese one, whose
    /// ASCII is half an em wide: the face draws the half-width forms of its `hwid` feature,
    /// and keeps its own letters where it has none. `substitute` loads it as
    /// [`Self::load_substitute_face`] does.
    pub fn load_half_width_face<'a>(
        &mut self,
        slot: usize,
        bytes: impl Into<FontInput<'a>>,
        index: u32,
        substitute: bool,
    ) -> Result<(), RenderError> {
        let input = bytes.into();
        if substitute {
            return self.load_substitute(slot, input, index, true);
        }
        if slot >= FONT_SLOTS {
            return Err(RenderError::FontSlot(slot));
        }
        let source = FontSource {
            half_width: true,
            ..FontSource::of_input(input, index)
        };
        self.load_source(slot, input, source)
    }

    /// [`Self::load_font_face`] for a face Windows substitutes for the one asked for, which
    /// draws at the size asked: its line gap adds no second, taller request.
    pub fn load_substitute_face<'a>(
        &mut self,
        slot: usize,
        bytes: impl Into<FontInput<'a>>,
        index: u32,
    ) -> Result<(), RenderError> {
        self.load_substitute(slot, bytes.into(), index, false)
    }

    fn load_substitute(
        &mut self,
        slot: usize,
        input: FontInput<'_>,
        index: u32,
        half_width: bool,
    ) -> Result<(), RenderError> {
        self.load_font_face(slot, input, index)?;
        // The face just loaded lends its bytes: no second copy of them.
        let mut face = self.fonts[slot]
            .as_ref()
            .map_or_else(
                || input.face(index),
                |loaded| FontFace::from_data(loaded.data(), index),
            )
            .map_err(|e| RenderError::Font(e.0))?;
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

    /// The places a glyph of `slot` is searched in, in order: `slot`, then the slots and the
    /// fallbacks, each with the place beneath it right after.
    pub(super) fn searched(slot: usize) -> impl Iterator<Item = usize> {
        std::iter::once(slot)
            .chain(0..TOTAL_SLOTS)
            .flat_map(|place| std::iter::once(place).chain(beneath(place)))
    }

    /// Puts the face in `bytes` over the font `slot` holds: it draws every character it has,
    /// and the font that was there, now beneath, draws the others. A slot already covered is
    /// left as it is.
    pub fn cover_with_stand_in(&mut self, slot: usize, bytes: &[u8]) -> Result<(), RenderError> {
        if slot >= FONT_SLOTS {
            return Err(RenderError::FontSlot(slot));
        }
        self.cover(slot, bytes)
    }

    /// [`Self::cover_with_stand_in`] for the default font ([`Self::load_default_ui_font_face`]).
    pub fn cover_default_ui_with_stand_in(&mut self, bytes: &[u8]) -> Result<(), RenderError> {
        self.cover(DEFAULT_UI, bytes)
    }

    fn cover(&mut self, place: usize, bytes: &[u8]) -> Result<(), RenderError> {
        let source = FontSource {
            stand_in: true,
            ..FontSource::of(bytes, 0)
        };
        if self.sources[place] == Some(source) {
            return Ok(());
        }
        // Parsed first: a stand-in that does not load leaves the slot as it was.
        let face = FontFace::from_bytes(bytes, 0).map_err(|e| RenderError::Font(e.0))?;
        let held = (
            self.fonts[place].take(),
            self.strikes[place].take(),
            self.sources[place].take(),
        );
        if let Some(under) = beneath(place) {
            (self.fonts[under], self.strikes[under], self.sources[under]) = held;
        }
        self.fonts[place] = Some(Arc::new(face));
        self.sources[place] = Some(source);
        self.lazy[place] = Deferred::default();
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        self.touch();
        Ok(())
    }

    /// Whether the font of `slot` is a stand-in ([`Self::cover_with_stand_in`]).
    pub fn holds_stand_in(&self, slot: usize) -> bool {
        slot < FONT_SLOTS && self.sources[slot].is_some_and(|source| source.stand_in)
    }

    /// Whether `slot` holds a stand-in with no font beneath it: a font still to be given would
    /// go there ([`Self::load_given_font`]).
    pub fn stand_in_is_bare(&self, slot: usize) -> bool {
        self.holds_stand_in(slot) && beneath(slot).is_some_and(|under| self.fonts[under].is_none())
    }

    /// Loads the TrueType or OpenType font in `bytes` that a front end gives for `slot`: in
    /// place of the slot's font, or, where a stand-in holds the slot
    /// ([`Self::cover_with_stand_in`]), beneath it, to draw what the stand-in lacks.
    pub fn load_given_font(&mut self, slot: usize, bytes: &[u8]) -> Result<(), RenderError> {
        match beneath(slot) {
            Some(under) if self.holds_stand_in(slot) => {
                self.load_source(under, bytes.into(), FontSource::of(bytes, 0))
            }
            _ => self.load_font_bytes(slot, bytes),
        }
    }

    pub(super) fn clear_beneath(&mut self, place: usize) {
        if let Some(under) = beneath(place) {
            self.fonts[under] = None;
            self.strikes[under] = None;
            self.sources[under] = None;
        }
    }

    /// Loads the face of `source`, parsed from `bytes`, in `place`, sharing what another place
    /// already holds of it.
    pub(super) fn load_source(
        &mut self,
        place: usize,
        input: FontInput<'_>,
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
                        Arc::new(input.face(index).map_err(|e| RenderError::Font(e.0))?),
                        BitmapStrikes::parse(input.bytes, index).map(Arc::new),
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
        self.clear_beneath(place);
        self.cache.borrow_mut().clear();
        self.strike_cache.borrow_mut().clear();
        self.touch();
        Ok(())
    }

    /// The face of another place than `place` parsed from `source`, with its strikes; a deferred
    /// place counts once it is read, and is not read here.
    pub(super) fn shared(&self, place: usize, source: FontSource) -> Option<Shared> {
        Self::searched(0)
            .find(|&other| other != place && self.source_at(other) == Some(source))
            .and_then(|other| {
                Some((
                    self.held_face(other)?.clone(),
                    self.strikes_at(other).cloned(),
                ))
            })
    }
}
