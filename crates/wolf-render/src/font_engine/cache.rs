//! The rasterized glyphs kept between draws.

use std::collections::HashMap;
use std::sync::Arc;

use super::raster::Raster;
use super::{CACHE_LIMIT, GlyphKey};

/// The rasterized glyphs kept, in two generations of at most half of [`CACHE_LIMIT`] each: new
/// glyphs go into the current one, and when it is full it becomes the previous one (whose
/// glyphs are dropped). A glyph found in the previous generation moves to the current one, so
/// the glyphs a screen keeps drawing stay while the ones it stopped drawing age out, without the
/// whole cache being dropped (and every glyph of the screen rasterized again) at once.
#[derive(Default)]
pub(super) struct GlyphCache {
    current: HashMap<GlyphKey, Arc<Raster>>,
    previous: HashMap<GlyphKey, Arc<Raster>>,
}

impl GlyphCache {
    /// Glyphs in one generation.
    pub(super) const GENERATION: usize = CACHE_LIMIT / 2;

    /// The glyph of `key`, rasterized by `raster` when it is not kept.
    pub(super) fn get_or_insert_with(
        &mut self,
        key: GlyphKey,
        raster: impl FnOnce() -> Raster,
    ) -> Arc<Raster> {
        if let Some(found) = self.current.get(&key) {
            return Arc::clone(found);
        }
        let glyph = self
            .previous
            .remove(&key)
            .unwrap_or_else(|| Arc::new(raster()));
        if self.current.len() >= Self::GENERATION {
            // The previous generation's map is emptied and reused as the current one.
            std::mem::swap(&mut self.current, &mut self.previous);
            self.current.clear();
        }
        self.current.insert(key, Arc::clone(&glyph));
        glyph
    }

    pub(super) fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.current.is_empty() && self.previous.is_empty()
    }

    #[cfg_attr(not(feature = "mem-stats"), allow(dead_code))]
    pub(super) fn values(&self) -> impl Iterator<Item = &Arc<Raster>> {
        self.current.values().chain(self.previous.values())
    }
}
